use crate::{database::DatabaseState, AppError};
use ed25519_dalek::{Signature, Signer, SigningKey, Verifier, VerifyingKey};
use hmac::{Hmac, Mac};
use rand::{rngs::OsRng, Rng, RngCore, SeedableRng};
use rand_chacha::ChaCha20Rng as ChaChaRng;
use rayon::prelude::*;
use rusqlite::{params, OptionalExtension, TransactionBehavior};
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use subtle::ConstantTimeEq;
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Mutex, RwLock};
use std::time::{Duration, Instant};
use thiserror::Error;
use uuid::Uuid;
use zeroize::Zeroizing;

const AHP_TOLERANCE: f64 = 1.0e-9;
const DLP_WINDOW: Duration = Duration::from_secs(15 * 60);
const DLP_PHONE_LIMIT: usize = 45;

#[derive(Debug, Error)]
pub enum AnalyticsError {
    #[error("The analytical input is invalid.")]
    InvalidInput,
    #[error("The AHP pairwise matrix is inconsistent or did not converge.")]
    InconsistentJudgments,
    #[error("The stochastic model covariance matrix is not positive definite.")]
    InvalidCovariance,
    #[error("The customer-state transition system is singular.")]
    SingularMarkovSystem,
    #[error("The requested record was not found.")]
    NotFound,
    #[error("The analytical calculation exceeded a safe numeric range.")]
    NumericRange,
    #[error("The analytical database operation failed.")]
    Database,
    #[error("A signed OLAP rollup failed integrity verification.")]
    Integrity,
}

impl From<rusqlite::Error> for AnalyticsError {
    fn from(_: rusqlite::Error) -> Self {
        Self::Database
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProcurementMatchStatus {
    ExactMatch,
    WithinToleranceAutoApproved,
    ExceptionQuarantined,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct MatchInput {
    pub po_unit_price_micros: i64,
    pub invoice_unit_price_micros: i64,
    pub ordered_quantity_micros: i64,
    pub received_quantity_micros: i64,
    pub invoiced_quantity_micros: i64,
    pub price_tolerance: f64,
    pub quantity_tolerance: f64,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct MatchResult {
    pub price_variance_micros: i64,
    pub quantity_variance_micros: i64,
    pub price_divergence: f64,
    pub quantity_divergence: f64,
    pub payable_quarantined: bool,
    pub status: ProcurementMatchStatus,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ThreeWayMatchRequest {
    pub po_uuid: String,
    pub product_uuid: String,
    pub goods_receipt_movement_uuid: String,
    pub vendor_bill_expense_uuid: String,
    pub billed_unit_price_micros: i64,
    pub billed_quantity_micros: i64,
    pub price_tolerance: f64,
    pub quantity_tolerance: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PersistedThreeWayMatch {
    pub match_uuid: String,
    pub result: MatchResult,
}

pub fn three_way_match(input: MatchInput) -> Result<MatchResult, AnalyticsError> {
    if input.po_unit_price_micros <= 0
        || input.invoice_unit_price_micros < 0
        || input.ordered_quantity_micros <= 0
        || input.received_quantity_micros < 0
        || input.invoiced_quantity_micros < 0
        || !valid_tolerance(input.price_tolerance)
        || !valid_tolerance(input.quantity_tolerance)
    {
        return Err(AnalyticsError::InvalidInput);
    }
    let price_delta = i128::from(input.invoice_unit_price_micros)
        - i128::from(input.po_unit_price_micros);
    let expected_invoice_quantity = input
        .ordered_quantity_micros
        .min(input.received_quantity_micros);
    let quantity_delta = i128::from(input.invoiced_quantity_micros)
        - i128::from(expected_invoice_quantity);
    let price_divergence = price_delta.unsigned_abs() as f64
        / input.po_unit_price_micros as f64;
    let quantity_divergence = if input.received_quantity_micros == 0 {
        if input.invoiced_quantity_micros == 0 { 0.0 } else { f64::MAX }
    } else {
        quantity_delta.unsigned_abs() as f64 / input.received_quantity_micros as f64
    };
    let price_variance_micros = i64::try_from(price_delta).map_err(|_| AnalyticsError::NumericRange)?;
    let quantity_variance_micros =
        i64::try_from(quantity_delta).map_err(|_| AnalyticsError::NumericRange)?;
    let exact = input.received_quantity_micros > 0
        && price_delta == 0
        && input.invoiced_quantity_micros == expected_invoice_quantity
        && input.received_quantity_micros == input.ordered_quantity_micros;
    let within_tolerance = input.received_quantity_micros > 0
        && price_divergence <= input.price_tolerance
        && quantity_divergence <= input.quantity_tolerance;
    let status = if exact {
        ProcurementMatchStatus::ExactMatch
    } else if within_tolerance {
        ProcurementMatchStatus::WithinToleranceAutoApproved
    } else {
        ProcurementMatchStatus::ExceptionQuarantined
    };
    Ok(MatchResult {
        price_variance_micros,
        quantity_variance_micros,
        price_divergence,
        quantity_divergence,
        payable_quarantined: status == ProcurementMatchStatus::ExceptionQuarantined,
        status,
    })
}

pub fn record_three_way_match(
    database: &DatabaseState,
    request: &ThreeWayMatchRequest,
    created_at_epoch_ms: i64,
) -> Result<PersistedThreeWayMatch, AnalyticsError> {
    if created_at_epoch_ms < 0
        || Uuid::parse_str(&request.po_uuid).is_err()
        || Uuid::parse_str(&request.product_uuid).is_err()
        || Uuid::parse_str(&request.goods_receipt_movement_uuid).is_err()
        || Uuid::parse_str(&request.vendor_bill_expense_uuid).is_err()
        || request.billed_unit_price_micros < 0
        || request.billed_quantity_micros < 0
    {
        return Err(AnalyticsError::InvalidInput);
    }
    let mut connection = database.connection.lock().map_err(|_| AnalyticsError::Database)?;
    let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let (supplier_uuid, order_status): (String, String) = transaction.query_row(
        "SELECT supplier_uuid, status_fsm FROM wabi_purchase_orders WHERE purchase_order_uuid=?1",
        [&request.po_uuid],
        |row| Ok((row.get(0)?, row.get(1)?)),
    ).optional()?.ok_or(AnalyticsError::NotFound)?;
    if !matches!(order_status.as_str(), "Approved_Sent" | "Partially_Received" | "Disputed_Hold") {
        return Err(AnalyticsError::InvalidInput);
    }
    let (ordered_quantity, po_unit_price): (i64, i64) = transaction.query_row(
        "SELECT suggested_qty_micros, unit_price_micros
         FROM wabi_purchase_order_lines
         WHERE purchase_order_uuid=?1 AND product_uuid=?2",
        params![request.po_uuid, request.product_uuid],
        |row| Ok((row.get(0)?, row.get(1)?)),
    ).optional()?.ok_or(AnalyticsError::NotFound)?;
    let receipt_is_linked: bool = transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM wabi_stock_movements
         WHERE movement_uuid=?1 AND product_uuid=?2 AND movement_type='purchase_receipt'
           AND reference_document_uuid=?3 AND delta_qty_micros > 0)",
        params![request.goods_receipt_movement_uuid, request.product_uuid, request.po_uuid],
        |row| row.get(0),
    )?;
    if !receipt_is_linked {
        return Err(AnalyticsError::InvalidInput);
    }
    let received_quantity: i64 = transaction.query_row(
        "SELECT COALESCE(SUM(delta_qty_micros), 0) FROM wabi_stock_movements
         WHERE reference_document_uuid=?1 AND product_uuid=?2
           AND movement_type='purchase_receipt' AND delta_qty_micros > 0",
        params![request.po_uuid, request.product_uuid],
        |row| row.get(0),
    )?;
    let (vendor_uuid, invoice_net_micros): (String, i64) = transaction.query_row(
        "SELECT vendor_uuid, net_amount_micros FROM wabi_expense_vouchers
         WHERE expense_uuid=?1 AND status IN ('approved','posted','partially_paid')",
        [&request.vendor_bill_expense_uuid],
        |row| Ok((row.get(0)?, row.get(1)?)),
    ).optional()?.ok_or(AnalyticsError::NotFound)?;
    let expected_invoice_net = i128::from(request.billed_unit_price_micros)
        .checked_mul(i128::from(request.billed_quantity_micros))
        .ok_or(AnalyticsError::NumericRange)?;
    if vendor_uuid != supplier_uuid || expected_invoice_net != i128::from(invoice_net_micros) {
        return Err(AnalyticsError::InvalidInput);
    }
    let result = three_way_match(MatchInput {
        po_unit_price_micros: po_unit_price,
        invoice_unit_price_micros: request.billed_unit_price_micros,
        ordered_quantity_micros: ordered_quantity,
        received_quantity_micros: received_quantity,
        invoiced_quantity_micros: request.billed_quantity_micros,
        price_tolerance: request.price_tolerance,
        quantity_tolerance: request.quantity_tolerance,
    })?;
    let match_uuid = Uuid::new_v4().to_string();
    let match_status = match result.status {
        ProcurementMatchStatus::ExactMatch => "Exact_Match",
        ProcurementMatchStatus::WithinToleranceAutoApproved => "Within_Tolerance_Auto_Approved",
        ProcurementMatchStatus::ExceptionQuarantined => "Exception_Quarantined",
    };
    transaction.execute(
        "INSERT INTO wabi_three_way_match_records (
            match_uuid, po_uuid, goods_receipt_movement_uuid, vendor_bill_expense_uuid,
            po_unit_price_micros, billed_unit_price_micros, price_variance_micros,
            ordered_qty_micros, received_qty_micros, billed_qty_micros,
            qty_variance_micros, match_status, created_at_epoch_ms
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
        params![match_uuid, request.po_uuid, request.goods_receipt_movement_uuid,
            request.vendor_bill_expense_uuid, po_unit_price, request.billed_unit_price_micros,
            result.price_variance_micros, ordered_quantity, received_quantity,
            request.billed_quantity_micros, result.quantity_variance_micros,
            match_status, created_at_epoch_ms],
    )?;
    if result.payable_quarantined {
        transaction.execute(
            "UPDATE wabi_purchase_orders SET status_fsm='Disputed_Hold'
             WHERE purchase_order_uuid=?1",
            [&request.po_uuid],
        )?;
    } else if received_quantity >= ordered_quantity {
        transaction.execute(
            "UPDATE wabi_purchase_orders SET status_fsm='Closed_Matched'
             WHERE purchase_order_uuid=?1",
            [&request.po_uuid],
        )?;
    } else {
        transaction.execute(
            "UPDATE wabi_purchase_orders SET status_fsm='Partially_Received'
             WHERE purchase_order_uuid=?1",
            [&request.po_uuid],
        )?;
    }
    transaction.commit()?;
    Ok(PersistedThreeWayMatch { match_uuid, result })
}

fn valid_tolerance(value: f64) -> bool {
    value.is_finite() && (0.0..=1.0).contains(&value)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DailyRollup {
    pub rollup_date_int: i64,
    pub business_dimension: String,
    pub revenue_gross_micros: i64,
    pub revenue_net_micros: i64,
    pub cogs_product_micros: i64,
    pub cogs_backbar_bom_micros: i64,
    pub direct_commission_micros: i64,
    pub allocated_overhead_micros: i64,
    pub net_operating_income_micros: i64,
    pub active_client_count: i64,
    pub new_client_count: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DailyRollupInput {
    pub rollup_date_int: i64,
    pub business_dimension: String,
    pub revenue_gross_micros: i64,
    pub revenue_net_micros: i64,
    pub cogs_product_micros: i64,
    pub cogs_backbar_bom_micros: i64,
    pub direct_commission_micros: i64,
    pub allocated_overhead_micros: i64,
    pub net_operating_income_micros: i64,
    pub active_client_count: i64,
    pub new_client_count: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CommissionAccrualInput {
    pub invoice_uuid: String,
    pub invoice_line_uuid: String,
    pub staff_user_uuid: String,
    pub amount_micros: i64,
    pub accrued_at_epoch_ms: i64,
    pub reverses_accrual_uuid: Option<String>,
}

fn commission_accrual_bytes(accrual_uuid: &str, input: &CommissionAccrualInput) -> Vec<u8> {
    let mut bytes = Vec::new();
    bytes.extend_from_slice(b"WABI-COMMISSION-ACCRUAL-V1\0");
    bytes.extend_from_slice(accrual_uuid.as_bytes());
    bytes.extend_from_slice(input.invoice_uuid.as_bytes());
    bytes.extend_from_slice(input.invoice_line_uuid.as_bytes());
    bytes.extend_from_slice(input.staff_user_uuid.as_bytes());
    bytes.extend_from_slice(&input.amount_micros.to_be_bytes());
    bytes.extend_from_slice(&input.accrued_at_epoch_ms.to_be_bytes());
    match &input.reverses_accrual_uuid {
        Some(reversal_uuid) => {
            bytes.push(1);
            bytes.extend_from_slice(reversal_uuid.as_bytes());
        }
        None => bytes.push(0),
    }
    bytes
}

pub fn record_commission_accrual(
    database: &DatabaseState,
    integrity_key: &[u8; 32],
    input: &CommissionAccrualInput,
) -> Result<String, AnalyticsError> {
    if Uuid::parse_str(&input.invoice_uuid).is_err()
        || Uuid::parse_str(&input.invoice_line_uuid).is_err()
        || Uuid::parse_str(&input.staff_user_uuid).is_err()
        || input.amount_micros == 0
        || input.accrued_at_epoch_ms < 0
        || input.reverses_accrual_uuid.as_ref().is_some_and(|value| Uuid::parse_str(value).is_err())
    {
        return Err(AnalyticsError::InvalidInput);
    }
    let accrual_uuid = Uuid::new_v4().to_string();
    let mut connection = database.connection.lock().map_err(|_| AnalyticsError::Database)?;
    let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let attribution_is_valid: bool = transaction.query_row(
        "SELECT EXISTS(
            SELECT 1 FROM wabi_invoice_lines
            WHERE line_uuid=?1 AND invoice_uuid=?2
              AND (primary_staff_uuid=?3 OR assistant_staff_uuid=?3)
         )",
        params![input.invoice_line_uuid, input.invoice_uuid, input.staff_user_uuid],
        |row| row.get(0),
    )?;
    if !attribution_is_valid {
        return Err(AnalyticsError::InvalidInput);
    }
    if let Some(reversal_uuid) = &input.reverses_accrual_uuid {
        let (original_amount, original_invoice, original_line, original_staff, original_reversal): (i64, String, String, String, Option<String>) = transaction.query_row(
            "SELECT amount_micros, invoice_uuid, invoice_line_uuid, staff_user_uuid, reverses_accrual_uuid
             FROM wabi_staff_commission_accruals WHERE accrual_uuid=?1",
            [reversal_uuid],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?)),
        ).optional()?.ok_or(AnalyticsError::NotFound)?;
        if input.amount_micros != original_amount.saturating_neg()
            || input.invoice_uuid != original_invoice
            || input.invoice_line_uuid != original_line
            || input.staff_user_uuid != original_staff
            || original_reversal.is_some()
        {
            return Err(AnalyticsError::InvalidInput);
        }
    }
    let bytes = commission_accrual_bytes(&accrual_uuid, input);
    let row_mac = blake3::keyed_hash(integrity_key, &bytes);
    transaction.execute(
        "INSERT INTO wabi_staff_commission_accruals (
            accrual_uuid, invoice_uuid, invoice_line_uuid, staff_user_uuid,
            amount_micros, accrued_at_epoch_ms, reverses_accrual_uuid, row_mac
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![accrual_uuid, input.invoice_uuid, input.invoice_line_uuid,
            input.staff_user_uuid, input.amount_micros, input.accrued_at_epoch_ms,
            input.reverses_accrual_uuid, row_mac.as_bytes()],
    )?;
    transaction.commit()?;
    Ok(accrual_uuid)
}

pub fn store_daily_rollup(
    database: &DatabaseState,
    integrity_key: &[u8; 32],
    input: &DailyRollupInput,
) -> Result<(), AnalyticsError> {
    validate_rollup(input)?;
    let mac = calculate_rollup_mac(integrity_key, input);
    let connection = database.connection.lock().map_err(|_| AnalyticsError::Database)?;
    connection.execute(
        "INSERT INTO wabi_olap_daily_rollups (
            rollup_date_int, business_dimension, revenue_gross_micros, revenue_net_micros,
            cogs_product_micros, cogs_backbar_bom_micros, direct_commission_micros,
            allocated_overhead_micros, net_operating_income_micros, active_client_count,
            new_client_count, rollup_blake3_mac
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)
         ON CONFLICT(rollup_date_int, business_dimension) DO UPDATE SET
            revenue_gross_micros=excluded.revenue_gross_micros,
            revenue_net_micros=excluded.revenue_net_micros,
            cogs_product_micros=excluded.cogs_product_micros,
            cogs_backbar_bom_micros=excluded.cogs_backbar_bom_micros,
            direct_commission_micros=excluded.direct_commission_micros,
            allocated_overhead_micros=excluded.allocated_overhead_micros,
            net_operating_income_micros=excluded.net_operating_income_micros,
            active_client_count=excluded.active_client_count,
            new_client_count=excluded.new_client_count,
            rollup_blake3_mac=excluded.rollup_blake3_mac",
        params![input.rollup_date_int, input.business_dimension, input.revenue_gross_micros,
            input.revenue_net_micros, input.cogs_product_micros, input.cogs_backbar_bom_micros,
            input.direct_commission_micros, input.allocated_overhead_micros,
            input.net_operating_income_micros, input.active_client_count,
            input.new_client_count, mac.as_slice()],
    )?;
    Ok(())
}

pub fn calculate_and_store_daily_rollup(
    database: &DatabaseState,
    integrity_key: &[u8; 32],
    rollup_date_int: i64,
) -> Result<DailyRollupInput, AnalyticsError> {
    let date = chrono::NaiveDate::parse_from_str(&rollup_date_int.to_string(), "%Y%m%d")
        .map_err(|_| AnalyticsError::InvalidInput)?;
    let start_epoch = date.and_hms_opt(0, 0, 0)
        .ok_or(AnalyticsError::InvalidInput)?
        .and_utc()
        .timestamp();
    let end_epoch = start_epoch.checked_add(24 * 60 * 60)
        .ok_or(AnalyticsError::NumericRange)?;
    let start_epoch_ms = start_epoch.checked_mul(1000).ok_or(AnalyticsError::NumericRange)?;
    let end_epoch_ms = end_epoch.checked_mul(1000).ok_or(AnalyticsError::NumericRange)?;
    let connection = database.connection.lock().map_err(|_| AnalyticsError::Database)?;
    let business_mode: String = connection.query_row(
        "SELECT business_mode FROM wabi_system_config WHERE singleton_id=1",
        [], |row| row.get(0),
    )?;
    let business_dimension = match business_mode.as_str() {
        "retail" => "Store_Retail",
        "clinic" => "Clinic_Medical",
        "salon" => "Salon_Beauty",
        _ => return Err(AnalyticsError::InvalidInput),
    };
    let (revenue_gross_micros, revenue_net_micros): (i64, i64) = connection.query_row(
        "SELECT
            COALESCE(SUM(CASE WHEN invoice_type='credit_note_return'
                THEN -gross_subtotal_micros ELSE gross_subtotal_micros END), 0),
            COALESCE(SUM(CASE WHEN invoice_type='credit_note_return'
                THEN -net_taxable_micros ELSE net_taxable_micros END), 0)
         FROM wabi_invoices WHERE created_at_epoch_ms >= ?1 AND created_at_epoch_ms < ?2",
        params![start_epoch_ms, end_epoch_ms],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    let (cogs_product_micros, cogs_backbar_bom_micros): (i64, i64) = connection.query_row(
        "SELECT
            COALESCE(SUM(CASE WHEN l.item_nature='retail_product'
                THEN CASE WHEN i.invoice_type='credit_note_return'
                    THEN -l.historical_cogs_micros ELSE l.historical_cogs_micros END ELSE 0 END), 0),
            COALESCE(SUM(CASE WHEN l.item_nature IN ('clinical_procedure','salon_service')
                THEN CASE WHEN i.invoice_type='credit_note_return'
                    THEN -l.historical_cogs_micros ELSE l.historical_cogs_micros END ELSE 0 END), 0)
         FROM wabi_invoice_lines l JOIN wabi_invoices i ON i.invoice_uuid=l.invoice_uuid
         WHERE i.created_at_epoch_ms >= ?1 AND i.created_at_epoch_ms < ?2",
        params![start_epoch_ms, end_epoch_ms],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    let allocated_overhead_micros: i64 = connection.query_row(
        "SELECT COALESCE(SUM(l.debit_micros - l.credit_micros), 0)
         FROM wabi_journal_lines l
         JOIN wabi_journal_headers h ON h.journal_uuid=l.journal_uuid
         JOIN wabi_chart_of_accounts a ON a.account_uuid=l.account_uuid
         WHERE a.account_code='6100' AND h.transaction_date_epoch >= ?1
           AND h.transaction_date_epoch < ?2",
        params![start_epoch, end_epoch],
        |row| row.get(0),
    )?;
    let commission_rows = {
        let mut statement = connection.prepare(
        "SELECT accrual_uuid, invoice_uuid, invoice_line_uuid, staff_user_uuid,
                amount_micros, accrued_at_epoch_ms, reverses_accrual_uuid, row_mac
         FROM wabi_staff_commission_accruals
         WHERE accrued_at_epoch_ms >= ?1 AND accrued_at_epoch_ms < ?2",
        )?;
        let rows = statement.query_map(params![start_epoch_ms, end_epoch_ms], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?,
                row.get::<_, String>(2)?, row.get::<_, String>(3)?,
                row.get::<_, i64>(4)?, row.get::<_, i64>(5)?,
                row.get::<_, Option<String>>(6)?, row.get::<_, Vec<u8>>(7)?))
        })?;
        rows.collect::<Result<Vec<_>, _>>()?
    };
    let mut commission_total = 0_i128;
    for (accrual_uuid, invoice_uuid, invoice_line_uuid, staff_user_uuid,
        amount_micros, accrued_at_epoch_ms, reverses_accrual_uuid, stored_mac) in commission_rows {
        let input = CommissionAccrualInput {
            invoice_uuid,
            invoice_line_uuid,
            staff_user_uuid,
            amount_micros,
            accrued_at_epoch_ms,
            reverses_accrual_uuid,
        };
        let expected = blake3::keyed_hash(integrity_key, &commission_accrual_bytes(&accrual_uuid, &input));
        if stored_mac.len() != expected.as_bytes().len()
            || stored_mac.as_slice().ct_eq(expected.as_bytes()).unwrap_u8() != 1
        {
            return Err(AnalyticsError::Integrity);
        }
        commission_total = commission_total.checked_add(i128::from(amount_micros))
            .ok_or(AnalyticsError::NumericRange)?;
    }
    let direct_commission_micros = i64::try_from(commission_total)
        .map_err(|_| AnalyticsError::NumericRange)?;
    let (active_client_count, new_client_count): (i64, i64) = connection.query_row(
        "SELECT
            (SELECT count(DISTINCT client_id) FROM wabi_client_transactions
             WHERE status='completed' AND occurred_at >= ?1 AND occurred_at < ?2),
            (SELECT count(*) FROM wabi_clients
             WHERE strftime('%Y%m%d', created_at)=?3 AND client_code NOT LIKE 'WABI-DLP-%')",
        params![start_epoch, end_epoch, rollup_date_int.to_string()],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    let net_operating_income_micros = i64::try_from(
        i128::from(revenue_net_micros)
            - i128::from(cogs_product_micros)
            - i128::from(cogs_backbar_bom_micros)
            - i128::from(allocated_overhead_micros)
            - i128::from(direct_commission_micros),
    ).map_err(|_| AnalyticsError::NumericRange)?;
    let input = DailyRollupInput {
        rollup_date_int,
        business_dimension: business_dimension.to_owned(),
        revenue_gross_micros,
        revenue_net_micros,
        cogs_product_micros,
        cogs_backbar_bom_micros,
        direct_commission_micros,
        allocated_overhead_micros,
        net_operating_income_micros,
        active_client_count,
        new_client_count,
    };
    validate_rollup(&input)?;
    drop(connection);
    store_daily_rollup(database, integrity_key, &input)?;
    Ok(input)
}

fn validate_rollup(input: &DailyRollupInput) -> Result<(), AnalyticsError> {
    let date = input.rollup_date_int.to_string();
    if chrono::NaiveDate::parse_from_str(&date, "%Y%m%d").is_err()
        || !matches!(input.business_dimension.as_str(), "Store_Retail" | "Clinic_Medical" | "Salon_Beauty")
        || input.active_client_count < 0
        || input.new_client_count < 0
    {
        return Err(AnalyticsError::InvalidInput);
    }
    let expected_noi = i128::from(input.revenue_net_micros)
        - i128::from(input.cogs_product_micros)
        - i128::from(input.cogs_backbar_bom_micros)
        - i128::from(input.direct_commission_micros)
        - i128::from(input.allocated_overhead_micros);
    if expected_noi != i128::from(input.net_operating_income_micros) {
        return Err(AnalyticsError::InvalidInput);
    }
    Ok(())
}

fn rollup_bytes(input: &DailyRollupInput) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(128);
    bytes.extend_from_slice(b"WABI-OLAP-ROLLUP-V1\0");
    bytes.extend_from_slice(&input.rollup_date_int.to_be_bytes());
    bytes.extend_from_slice(&(input.business_dimension.len() as u64).to_be_bytes());
    bytes.extend_from_slice(input.business_dimension.as_bytes());
    for value in [input.revenue_gross_micros, input.revenue_net_micros,
        input.cogs_product_micros, input.cogs_backbar_bom_micros,
        input.direct_commission_micros, input.allocated_overhead_micros,
        input.net_operating_income_micros, input.active_client_count, input.new_client_count] {
        bytes.extend_from_slice(&value.to_be_bytes());
    }
    bytes
}

fn calculate_rollup_mac(key: &[u8; 32], input: &DailyRollupInput) -> [u8; 32] {
    *blake3::keyed_hash(key, &rollup_bytes(input)).as_bytes()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExecutiveAnalyticsSnapshot {
    pub daily_rollups: Vec<DailyRollup>,
    pub quarantined_match_count: i64,
    pub open_match_count: i64,
    pub security_event_count_30d: i64,
}

pub fn load_executive_snapshot(
    database: &DatabaseState,
    integrity_key: &[u8; 32],
    current_epoch_ms: i64,
) -> Result<ExecutiveAnalyticsSnapshot, AnalyticsError> {
    if current_epoch_ms < 0 {
        return Err(AnalyticsError::InvalidInput);
    }
    let connection = database.connection.lock().map_err(|_| AnalyticsError::Database)?;
    let daily_rollups = {
        let mut statement = connection.prepare(
            "SELECT rollup_date_int, business_dimension, revenue_gross_micros,
                    revenue_net_micros, cogs_product_micros, cogs_backbar_bom_micros,
                    direct_commission_micros, allocated_overhead_micros,
                    net_operating_income_micros, active_client_count, new_client_count,
                    rollup_blake3_mac
             FROM wabi_olap_daily_rollups
             ORDER BY rollup_date_int DESC LIMIT 90",
        )?;
        let rows = statement.query_map([], |row| Ok((DailyRollup {
            rollup_date_int: row.get(0)?,
            business_dimension: row.get(1)?,
            revenue_gross_micros: row.get(2)?,
            revenue_net_micros: row.get(3)?,
            cogs_product_micros: row.get(4)?,
            cogs_backbar_bom_micros: row.get(5)?,
            direct_commission_micros: row.get(6)?,
            allocated_overhead_micros: row.get(7)?,
            net_operating_income_micros: row.get(8)?,
            active_client_count: row.get(9)?,
            new_client_count: row.get(10)?,
        }, row.get::<_, Vec<u8>>(11)?))?;
        let signed_rows = rows.collect::<Result<Vec<_>, _>>()?;
        signed_rows.into_iter().map(|(row, mac)| {
            let input = DailyRollupInput {
                rollup_date_int: row.rollup_date_int,
                business_dimension: row.business_dimension.clone(),
                revenue_gross_micros: row.revenue_gross_micros,
                revenue_net_micros: row.revenue_net_micros,
                cogs_product_micros: row.cogs_product_micros,
                cogs_backbar_bom_micros: row.cogs_backbar_bom_micros,
                direct_commission_micros: row.direct_commission_micros,
                allocated_overhead_micros: row.allocated_overhead_micros,
                net_operating_income_micros: row.net_operating_income_micros,
                active_client_count: row.active_client_count,
                new_client_count: row.new_client_count,
            };
            validate_rollup(&input)?;
            let expected = calculate_rollup_mac(integrity_key, &input);
            if mac.as_slice().ct_eq(&expected).unwrap_u8() != 1 {
                return Err(AnalyticsError::Integrity);
            }
            Ok(row)
        }).collect::<Result<Vec<_>, AnalyticsError>>()?
    };
    let quarantined_match_count: i64 = connection.query_row(
        "SELECT count(*) FROM wabi_three_way_match_records WHERE match_status='Exception_Quarantined'",
        [], |row| row.get(0),
    )?;
    let open_match_count: i64 = connection.query_row(
        "SELECT count(*) FROM wabi_three_way_match_records WHERE match_status!='Exact_Match'",
        [], |row| row.get(0),
    )?;
    let event_since = current_epoch_ms.saturating_sub(30 * 24 * 60 * 60 * 1000);
    let security_event_count_30d: i64 = connection.query_row(
        "SELECT count(*) FROM wabi_dlp_security_events WHERE timestamp_epoch_ms >= ?1",
        [event_since], |row| row.get(0),
    )?;
    Ok(ExecutiveAnalyticsSnapshot {
        daily_rollups,
        quarantined_match_count,
        open_match_count,
        security_event_count_30d,
    })
}
pub struct SupplierAlternative {
    pub supplier_uuid: String,
    /// Lower-is-better criteria: cost and lead-time variance.
    pub cost_micros: i64,
    pub lead_time_variance_days_micros: i64,
    /// Higher-is-better criteria: remaining shelf-life ratio and defect-free ratio.
    pub freshness_score_micros: i64,
    pub quality_score_micros: i64,
}
                greenwood_sum += events as f64
                    / (at_risk as f64 * (at_risk - events) as f64);
#[derive(Debug, Clone, Serialize, Deserialize)]
            matrix[row][column] = if row == column { 1.0 } else { 0.0 }
                - discount * transition_probabilities[row][column];
    pub criterion_weights: [f64; 4],
    pub consistency_ratio: f64,
    pub supplier_scores: Vec<(String, f64)>,
}

/// Ranks suppliers using a reciprocal 4x4 Saaty criteria matrix and normalized
/// benefit scores. Cost and lead-time variance are converted to inverse-cost utility.
pub fn optimize_suppliers_ahp(
    criteria_matrix: [[f64; 4]; 4],
    suppliers: &[SupplierAlternative],
) -> Result<AhpResult, AnalyticsError> {
    if suppliers.is_empty()
        || suppliers.iter().any(|supplier| {
            supplier.supplier_uuid.is_empty()
                || supplier.cost_micros < 0
                || supplier.lead_time_variance_days_micros < 0
                || !(0..=1_000_000).contains(&supplier.freshness_score_micros)
                || !(0..=1_000_000).contains(&supplier.quality_score_micros)
        })
    {
        return Err(AnalyticsError::InvalidInput);
    }
    let weights = ahp_principal_weights(criteria_matrix)?;
    let min_cost = suppliers.iter().map(|s| s.cost_micros).min().ok_or(AnalyticsError::InvalidInput)?;
    let min_lead = suppliers
        .iter()
        .map(|s| s.lead_time_variance_days_micros)
        .min()
        .ok_or(AnalyticsError::InvalidInput)?;
    let scored: Vec<(String, f64)> = suppliers
        .par_iter()
        .map(|supplier| {
            let cost_utility = inverse_cost_utility(min_cost, supplier.cost_micros);
            let lead_utility = inverse_cost_utility(min_lead, supplier.lead_time_variance_days_micros);
            let freshness = supplier.freshness_score_micros as f64 / 1_000_000.0;
            let quality = supplier.quality_score_micros as f64 / 1_000_000.0;
            let score = weights[0] * cost_utility
                + weights[1] * lead_utility
                + weights[2] * freshness
                + weights[3] * quality;
            (supplier.supplier_uuid.clone(), score)
        })
        .collect();
    let mut supplier_scores = scored;
    supplier_scores.sort_by(|left, right| {
        right.1.total_cmp(&left.1).then_with(|| left.0.cmp(&right.0))
    });
    Ok(AhpResult {
        criterion_weights: weights,
        consistency_ratio: ahp_consistency_ratio(criteria_matrix, weights)?,
        supplier_scores,
    })
}

fn inverse_cost_utility(minimum: i64, value: i64) -> f64 {
    if value == 0 {
        1.0
    } else if minimum == 0 {
        0.0
    } else {
        minimum as f64 / value as f64
    }
}

fn ahp_principal_weights(matrix: [[f64; 4]; 4]) -> Result<[f64; 4], AnalyticsError> {
    validate_reciprocal_matrix(&matrix)?;
    let mut weights = [0.25; 4];
    for _ in 0..10_000 {
        let mut next = [0.0; 4];
        for row in 0..4 {
            next[row] = (0..4).map(|column| matrix[row][column] * weights[column]).sum();
        }
        let norm: f64 = next.iter().sum();
        if !norm.is_finite() || norm <= 0.0 {
            return Err(AnalyticsError::InconsistentJudgments);
        }
        next.iter_mut().for_each(|weight| *weight /= norm);
        let difference = next
            .iter()
            .zip(weights.iter())
            .map(|(a, b)| (a - b).abs())
            .fold(0.0_f64, f64::max);
        weights = next;
        if difference < AHP_TOLERANCE {
            let consistency = ahp_consistency_ratio(matrix, weights)?;
            if consistency >= 0.10 {
                return Err(AnalyticsError::InconsistentJudgments);
            }
            return Ok(weights);
        }
    }
    Err(AnalyticsError::InconsistentJudgments)
}

fn validate_reciprocal_matrix(matrix: &[[f64; 4]; 4]) -> Result<(), AnalyticsError> {
    for row in 0..4 {
        for column in 0..4 {
            let value = matrix[row][column];
            if !value.is_finite() || value <= 0.0 {
                return Err(AnalyticsError::InvalidInput);
            }
            if row == column && (value - 1.0).abs() > 1.0e-9 {
                return Err(AnalyticsError::InvalidInput);
            }
            if (value * matrix[column][row] - 1.0).abs() > 1.0e-8 {
                return Err(AnalyticsError::InvalidInput);
            }
            if !(1.0 / 9.0..=9.0).contains(&value) {
                return Err(AnalyticsError::InvalidInput);
            }
        }
    }
    Ok(())
}

fn ahp_consistency_ratio(matrix: [[f64; 4]; 4], weights: [f64; 4]) -> Result<f64, AnalyticsError> {
    let lambda_max = (0..4)
        .map(|row| {
            let weighted_sum: f64 = (0..4).map(|column| matrix[row][column] * weights[column]).sum();
            weighted_sum / weights[row]
        })
        .sum::<f64>()
        / 4.0;
    let consistency_index = (lambda_max - 4.0) / 3.0;
    let ratio = consistency_index / 0.90;
    if !ratio.is_finite() {
        return Err(AnalyticsError::InconsistentJudgments);
    }
    Ok(ratio.max(0.0))
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct MonteCarloDriver {
    pub mean_shock: [f64; 4],
    /// Daily covariance of footfall, ticket, BOM inflation, and collection-delay shocks.
    pub covariance: [[f64; 4]; 4],
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CashFlowSimulationInput {
    pub initial_cash_micros: i64,
    pub base_daily_revenue_micros: i64,
    pub base_daily_product_cost_micros: i64,
    pub deterministic_outflows_micros: Vec<i64>,
    pub horizon_days: usize,
    pub trajectory_count: usize,
    pub driver: MonteCarloDriver,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct FanBandPoint {
    pub day: usize,
    pub p05_micros: i64,
    pub p50_micros: i64,
    pub p95_micros: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CashFlowSimulationResult {
    pub trajectories: usize,
    pub horizon_days: usize,
    pub terminal_p05_micros: i64,
    pub terminal_p50_micros: i64,
    pub terminal_p95_micros: i64,
    pub liquidity_crunch_probability_micros: i64,
    pub cash_var_95_micros: i64,
    pub cash_var_99_micros: i64,
    pub cash_cvar_95_micros: i64,
    pub cash_cvar_99_micros: i64,
    pub fan_band: Vec<FanBandPoint>,
}

pub fn run_cash_flow_simulation(
    input: &CashFlowSimulationInput,
) -> Result<CashFlowSimulationResult, AnalyticsError> {
    let mut operating_system_rng = OsRng;
    let mut root_seed = [0_u8; 32];
    operating_system_rng.fill_bytes(&mut root_seed);
    let mut seed_source = ChaChaRng::from_seed(root_seed);
    run_cash_flow_simulation_seeded(input, &mut seed_source)
}

fn run_cash_flow_simulation_seeded<R: Rng + ?Sized>(
    input: &CashFlowSimulationInput,
    seed_source: &mut R,
) -> Result<CashFlowSimulationResult, AnalyticsError> {
    validate_simulation(input)?;
    let cholesky = cholesky_decomposition(input.driver.covariance)?;
    let seeds: Vec<[u8; 32]> = (0..input.trajectory_count)
        .map(|_| {
            let mut seed = [0_u8; 32];
            seed_source.fill(&mut seed);
            seed
        })
        .collect();
    let paths: Vec<Vec<i64>> = seeds
        .par_iter()
        .map(|seed| simulate_path(input, cholesky, seed))
        .collect::<Result<Vec<_>, _>>()?;
    let mut fan_band = Vec::with_capacity(input.horizon_days);
    for day in 0..input.horizon_days {
        let values = paths.iter().map(|path| path[day]).collect::<Vec<_>>();
        fan_band.push(FanBandPoint {
            day: day + 1,
            p05_micros: quantile(&values, 0.05),
            p50_micros: quantile(&values, 0.50),
            p95_micros: quantile(&values, 0.95),
        });
    }
    let terminal: Vec<i64> = paths.iter().map(|path| path[input.horizon_days - 1]).collect();
    let terminal_p05 = quantile(&terminal, 0.05);
    let terminal_p50 = quantile(&terminal, 0.50);
    let terminal_p95 = quantile(&terminal, 0.95);
    let cash_var_95 = quantile(&terminal, 0.05);
    let cash_var_99 = quantile(&terminal, 0.01);
    let cash_cvar_95 = expected_shortfall(&terminal, 0.05);
    let cash_cvar_99 = expected_shortfall(&terminal, 0.01);
    let crunches = terminal.iter().filter(|cash| **cash < 0).count();
    Ok(CashFlowSimulationResult {
        trajectories: input.trajectory_count,
        horizon_days: input.horizon_days,
        terminal_p05_micros: terminal_p05,
        terminal_p50_micros: terminal_p50,
        terminal_p95_micros: terminal_p95,
        liquidity_crunch_probability_micros: ((crunches as i128 * 1_000_000)
            / input.trajectory_count as i128) as i64,
        cash_var_95_micros: cash_var_95,
        cash_var_99_micros: cash_var_99,
        cash_cvar_95_micros: cash_cvar_95,
        cash_cvar_99_micros: cash_cvar_99,
        fan_band,
    })
}

fn validate_simulation(input: &CashFlowSimulationInput) -> Result<(), AnalyticsError> {
    if input.horizon_days == 0
        || input.horizon_days > 3650
        || input.trajectory_count < 100
        || input.trajectory_count > 100_000
        || input.deterministic_outflows_micros.len() != input.horizon_days
        || input.initial_cash_micros < 0
        || input.base_daily_revenue_micros < 0
        || input.base_daily_product_cost_micros < 0
        || input.deterministic_outflows_micros.iter().any(|value| *value < 0)
        || input.horizon_days.saturating_mul(input.trajectory_count) > 5_000_000
        || input.driver.mean_shock.iter().any(|value| !value.is_finite())
    {
        return Err(AnalyticsError::InvalidInput);
    }
    Ok(())
}

fn cholesky_decomposition(matrix: [[f64; 4]; 4]) -> Result<[[f64; 4]; 4], AnalyticsError> {
    let mut lower = [[0.0; 4]; 4];
    for row in 0..4 {
        for column in 0..4 {
            if !matrix[row][column].is_finite()
                || (matrix[row][column] - matrix[column][row]).abs() > 1.0e-9
            {
                return Err(AnalyticsError::InvalidCovariance);
            }
        }
        for column in 0..=row {
            let residual = matrix[row][column]
                - (0..column)
                    .map(|index| lower[row][index] * lower[column][index])
                    .sum::<f64>();
            if row == column {
                if residual <= 0.0 || !residual.is_finite() {
                    return Err(AnalyticsError::InvalidCovariance);
                }
                lower[row][column] = residual.sqrt();
            } else {
                lower[row][column] = residual / lower[column][column];
            }
        }
    }
    Ok(lower)
}

fn simulate_path(
    input: &CashFlowSimulationInput,
    cholesky: [[f64; 4]; 4],
    seed: &[u8; 32],
) -> Result<Vec<i64>, AnalyticsError> {
    let mut rng = ChaChaRng::from_seed(*seed);
    let mut cash = input.initial_cash_micros as f64;
    let mut trajectory = Vec::with_capacity(input.horizon_days);
    for outflow in &input.deterministic_outflows_micros {
        let independent = box_muller(&mut rng);
        let mut correlated = input.driver.mean_shock;
        for row in 0..4 {
            for column in 0..=row {
                correlated[row] += cholesky[row][column] * independent[column];
            }
        }
        let footfall = (1.0 + correlated[0]).max(0.0);
        let ticket = (1.0 + correlated[1]).max(0.0);
        let cost_inflation = (1.0 + correlated[2]).max(0.0);
        let collection_drag = correlated[3].max(0.0).min(1.0);
        let inflow = input.base_daily_revenue_micros as f64 * footfall * ticket;
        let costs = input.base_daily_product_cost_micros as f64 * cost_inflation;
        let delayed_receivables = inflow * collection_drag;
        cash += inflow - costs - delayed_receivables - *outflow as f64;
        if !cash.is_finite() || cash.abs() > i64::MAX as f64 {
            return Err(AnalyticsError::NumericRange);
        }
        trajectory.push(cash.round() as i64);
    }
    Ok(trajectory)
}

fn box_muller<R: Rng + ?Sized>(rng: &mut R) -> [f64; 4] {
    let mut output = [0.0; 4];
    for pair in 0..2 {
        let u1 = rng.gen_range(f64::MIN_POSITIVE..1.0);
        let u2 = rng.gen_range(0.0..1.0);
        let radius = (-2.0 * u1.ln()).sqrt();
        let angle = std::f64::consts::TAU * u2;
        output[pair * 2] = radius * angle.cos();
        output[pair * 2 + 1] = radius * angle.sin();
    }
    output
}

fn quantile(values: &[i64], probability: f64) -> i64 {
    let mut sorted = values.to_vec();
    sorted.sort_unstable();
    let order = (sorted.len() as f64 * probability).ceil() as usize;
    let index = order.saturating_sub(1).min(sorted.len() - 1);
    sorted[index]
}

fn expected_shortfall(values: &[i64], tail_probability: f64) -> i64 {
    let mut sorted = values.to_vec();
    sorted.sort_unstable();
    let count = ((sorted.len() as f64 * tail_probability).ceil() as usize).max(1);
    let tail_mean = sorted.iter().take(count).map(|value| *value as i128).sum::<i128>()
        / count as i128;
    i64::try_from(tail_mean).unwrap_or(if tail_mean.is_negative() { i64::MIN } else { i64::MAX })
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct CohortObservation {
    pub duration_days: u32,
    pub event_observed: bool,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct SurvivalPoint {
    pub duration_days: u32,
    pub at_risk: usize,
    pub events: usize,
    pub censored: usize,
    pub survival_probability: f64,
    pub standard_error: f64,
    pub lower_95: f64,
    pub upper_95: f64,
}

pub fn compute_kaplan_meier(
    observations: &[CohortObservation],
) -> Result<Vec<SurvivalPoint>, AnalyticsError> {
    if observations.is_empty() {
        return Err(AnalyticsError::InvalidInput);
    }
    let mut times: Vec<u32> = observations.iter().map(|observation| observation.duration_days).collect();
    times.sort_unstable();
    times.dedup();
    let mut survival = 1.0;
    let mut greenwood_sum = 0.0;
    let mut points = Vec::with_capacity(times.len());
    for time in times {
        let at_risk = observations.iter().filter(|item| item.duration_days >= time).count();
        let events = observations.iter().filter(|item| item.duration_days == time && item.event_observed).count();
        let censored = observations.iter().filter(|item| item.duration_days == time && !item.event_observed).count();
        if events > at_risk || at_risk == 0 {
            return Err(AnalyticsError::InvalidInput);
        }
        if events > 0 {
            survival *= 1.0 - events as f64 / at_risk as f64;
            if at_risk > events {
                greenwood_sum += events as f64 / (at_risk * (at_risk - events)) as f64;
            }
        }
        let standard_error = survival * greenwood_sum.sqrt();
        points.push(SurvivalPoint {
            duration_days: time,
            at_risk,
            events,
            censored,
            survival_probability: survival,
            standard_error,
            lower_95: (survival - 1.96 * standard_error).max(0.0),
            upper_95: (survival + 1.96 * standard_error).min(1.0),
        });
    }
    Ok(points)
}

pub fn markov_customer_lifetime_value(
    transition_probabilities: &[Vec<f64>],
    state_net_margins_micros: &[f64],
    discount_rate: f64,
) -> Result<Vec<f64>, AnalyticsError> {
    let size = state_net_margins_micros.len();
    if size == 0
        || transition_probabilities.len() != size
        || transition_probabilities.iter().any(|row| {
            row.len() != size
                || row.iter().any(|value| !value.is_finite() || *value < 0.0)
                || (row.iter().sum::<f64>() - 1.0).abs() > 1.0e-9
        })
        || state_net_margins_micros.iter().any(|value| !value.is_finite())
        || !discount_rate.is_finite()
        || discount_rate <= 0.0
    {
        return Err(AnalyticsError::InvalidInput);
    }
    let discount = 1.0 / (1.0 + discount_rate);
    let mut matrix = vec![vec![0.0; size + 1]; size];
    for row in 0..size {
        for column in 0..size {
            matrix[row][column] = f64::from(row == column) - discount * transition_probabilities[row][column];
        }
        matrix[row][size] = state_net_margins_micros[row];
    }
    solve_linear_system(&mut matrix).map_err(|_| AnalyticsError::SingularMarkovSystem)
}

fn solve_linear_system(matrix: &mut [Vec<f64>]) -> Result<Vec<f64>, AnalyticsError> {
    let size = matrix.len();
    for pivot in 0..size {
        let best = (pivot..size)
            .max_by(|left, right| matrix[*left][pivot].abs().total_cmp(&matrix[*right][pivot].abs()))
            .ok_or(AnalyticsError::SingularMarkovSystem)?;
        if matrix[best][pivot].abs() < 1.0e-12 {
            return Err(AnalyticsError::SingularMarkovSystem);
        }
        matrix.swap(pivot, best);
        let divisor = matrix[pivot][pivot];
        for column in pivot..=size {
            matrix[pivot][column] /= divisor;
        }
        for row in 0..size {
            if row == pivot { continue; }
            let factor = matrix[row][pivot];
            for column in pivot..=size {
                matrix[row][column] -= factor * matrix[pivot][column];
            }
        }
    }
    Ok(matrix.iter().map(|row| row[size]).collect())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct AbcXyzClass {
    pub abc: char,
    pub xyz: char,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DemandItem {
    pub item_uuid: String,
    pub revenue_micros: i64,
    pub demand_history: Vec<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DemandClassification {
    pub item_uuid: String,
    pub revenue_share_cumulative: f64,
    pub coefficient_of_variation: f64,
    pub classification: AbcXyzClass,
}

pub fn classify_abc_xyz(items: &[DemandItem]) -> Result<Vec<DemandClassification>, AnalyticsError> {
    if items.is_empty() || items.iter().any(|item| {
        item.item_uuid.is_empty() || item.revenue_micros < 0 || item.demand_history.is_empty()
            || item.demand_history.iter().any(|value| !value.is_finite() || *value < 0.0)
    }) {
        return Err(AnalyticsError::InvalidInput);
    }
    let total_revenue = items.iter().map(|item| i128::from(item.revenue_micros)).sum::<i128>();
    let mut sorted = items.to_vec();
    sorted.sort_by(|a, b| b.revenue_micros.cmp(&a.revenue_micros).then_with(|| a.item_uuid.cmp(&b.item_uuid)));
    let mut cumulative = 0_i128;
    sorted.into_iter().map(|item| {
        cumulative += i128::from(item.revenue_micros);
        let share = if total_revenue == 0 { 0.0 } else { cumulative as f64 / total_revenue as f64 };
        let mean = item.demand_history.iter().sum::<f64>() / item.demand_history.len() as f64;
        let variance = item.demand_history.iter().map(|value| (value - mean).powi(2)).sum::<f64>()
            / item.demand_history.len() as f64;
        let cv = if mean == 0.0 { if variance == 0.0 { 0.0 } else { f64::INFINITY } } else { variance.sqrt() / mean };
        let abc = if share <= 0.80 { 'A' } else if share <= 0.95 { 'B' } else { 'C' };
        let xyz = if cv <= 0.5 { 'X' } else if cv <= 1.0 { 'Y' } else { 'Z' };
        Ok(DemandClassification { item_uuid: item.item_uuid, revenue_share_cumulative: share, coefficient_of_variation: cv, classification: AbcXyzClass { abc, xyz } })
    }).collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DlpEventNature {
    BulkPiiDecryptionSpike,
    CanaryHoneytokenTriggered,
    WatermarkedExportGenerated,
    UnauthorizedQueryBlocked,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DlpEvent {
    pub event_uuid: String,
    pub user_uuid: String,
    pub nature: DlpEventNature,
    pub risk_score_micros: i64,
    pub query_fingerprint_hash: Vec<u8>,
    pub timestamp_epoch_ms: i64,
    pub event_mac: Vec<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DlpDecision {
    Allowed,
    BlockedRateLimit,
    BlockedCanary,
}

pub struct DlpGuard {
    canary_client_uuids: RwLock<HashSet<[u8; 32]>>,
    phone_queries: Mutex<HashMap<String, VecDeque<(Instant, [u8; 32])>>>,
    audit_key: Zeroizing<[u8; 32]>,
}

impl DlpGuard {
    pub fn new(audit_key: [u8; 32]) -> Self {
        Self {
            canary_client_uuids: RwLock::new(HashSet::new()),
            phone_queries: Mutex::new(HashMap::new()),
            audit_key: Zeroizing::new(audit_key),
        }
    }

    pub fn register_canary(&self, client_uuid: String) -> Result<(), AnalyticsError> {
        if Uuid::parse_str(&client_uuid).is_err() {
            return Err(AnalyticsError::InvalidInput);
        }
        let digest = self.identifier_digest(client_uuid.as_bytes())?;
        self.canary_client_uuids.write().map_err(|_| AnalyticsError::Database)?.insert(digest);
        Ok(())
    }

    pub fn check_client_access(&self, client_uuid: &str) -> Result<DlpDecision, AnalyticsError> {
        let digest = self.identifier_digest(client_uuid.as_bytes())?;
        let canary = self.canary_client_uuids.read().map_err(|_| AnalyticsError::Database)?;
        Ok(if canary.contains(&digest) { DlpDecision::BlockedCanary } else { DlpDecision::Allowed })
    }

    fn identifier_digest(&self, value: &[u8]) -> Result<[u8; 32], AnalyticsError> {
        let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(&self.audit_key)
            .map_err(|_| AnalyticsError::InvalidInput)?;
        mac.update(value);
        Ok(mac.finalize().into_bytes().into())
    }

    fn register_canary_digest(&self, digest: [u8; 32]) -> Result<(), AnalyticsError> {
        self.canary_client_uuids.write().map_err(|_| AnalyticsError::Database)?.insert(digest);
        Ok(())
    }

    /// Records a keyed digest of the phone number, never the plaintext value.
    pub fn check_phone_decryption(
        &self,
        user_uuid: &str,
        phone_number: &str,
        owner_session: bool,
        now: Instant,
    ) -> Result<DlpDecision, AnalyticsError> {
        if Uuid::parse_str(user_uuid).is_err() || phone_number.trim().is_empty() {
            return Err(AnalyticsError::InvalidInput);
        }
        if owner_session {
            return Ok(DlpDecision::Allowed);
        }
        let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(&self.audit_key)
            .map_err(|_| AnalyticsError::InvalidInput)?;
        mac.update(phone_number.trim().as_bytes());
        let phone_digest: [u8; 32] = mac.finalize().into_bytes().into();
        let mut queries = self.phone_queries.lock().map_err(|_| AnalyticsError::Database)?;
        queries.retain(|_, recent| {
            while recent.front().is_some_and(|(time, _)| now.saturating_duration_since(*time) >= DLP_WINDOW) {
                recent.pop_front();
            }
            !recent.is_empty()
        });
        let user_queries = queries.entry(user_uuid.to_owned()).or_default();
        if !user_queries.iter().any(|(_, digest)| digest == &phone_digest) {
            if user_queries.len() >= DLP_PHONE_LIMIT {
                return Ok(DlpDecision::BlockedRateLimit);
            }
            user_queries.push_back((now, phone_digest));
        }
        Ok(DlpDecision::Allowed)
    }

    pub fn create_event(
        &self,
        user_uuid: &str,
        nature: DlpEventNature,
        risk_score_micros: i64,
        query_fingerprint: &[u8],
        timestamp_epoch_ms: i64,
    ) -> Result<DlpEvent, AnalyticsError> {
        if Uuid::parse_str(user_uuid).is_err()
            || !(0..=1_000_000).contains(&risk_score_micros)
            || timestamp_epoch_ms < 0
        {
            return Err(AnalyticsError::InvalidInput);
        }
        let mut fingerprint_mac = <Hmac<Sha256> as Mac>::new_from_slice(&self.audit_key)
            .map_err(|_| AnalyticsError::InvalidInput)?;
        fingerprint_mac.update(query_fingerprint);
        let fingerprint = fingerprint_mac.finalize().into_bytes();
        let event_uuid = Uuid::new_v4().to_string();
        let nature_text = format!("{nature:?}");
        let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(&self.audit_key)
            .map_err(|_| AnalyticsError::InvalidInput)?;
        mac.update(event_uuid.as_bytes());
        mac.update(user_uuid.as_bytes());
        mac.update(nature_text.as_bytes());
        mac.update(&risk_score_micros.to_be_bytes());
        mac.update(&fingerprint);
        mac.update(&timestamp_epoch_ms.to_be_bytes());
        Ok(DlpEvent {
            event_uuid,
            user_uuid: user_uuid.to_owned(),
            nature,
            risk_score_micros,
            query_fingerprint_hash: fingerprint.to_vec(),
            timestamp_epoch_ms,
            event_mac: mac.finalize().into_bytes().to_vec(),
        })
    }
}

pub fn create_canary_client(
    database: &DatabaseState,
    guard: &DlpGuard,
    registered_at_epoch_ms: i64,
) -> Result<(String, String), AnalyticsError> {
    if registered_at_epoch_ms < 0 {
        return Err(AnalyticsError::InvalidInput);
    }
    let client_uuid = Uuid::new_v4().to_string();
    let client_code = format!("WABI-DLP-{client_uuid}");
    let display_name = format!("Confidential VIP {client_uuid}");
    let digest = guard.identifier_digest(client_uuid.as_bytes())?;
    let mut row_bytes = Vec::with_capacity(64);
    row_bytes.extend_from_slice(b"WABI-DLP-CANARY-V1\0");
    row_bytes.extend_from_slice(&digest);
    row_bytes.extend_from_slice(&registered_at_epoch_ms.to_be_bytes());
    let row_mac = blake3::keyed_hash(&guard.audit_key, &row_bytes);
    let mut connection = database.connection.lock().map_err(|_| AnalyticsError::Database)?;
    let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    transaction.execute(
        "INSERT INTO wabi_clients (client_id, client_code, full_name)
         VALUES (?1, ?2, ?3)",
        params![client_uuid, client_code, display_name],
    )?;
    transaction.execute(
        "INSERT INTO wabi_dlp_canary_clients
         (client_uuid_hmac, registered_at_epoch_ms, row_mac) VALUES (?1, ?2, ?3)",
        params![digest.as_slice(), registered_at_epoch_ms, row_mac.as_bytes()],
    )?;
    transaction.commit()?;
    guard.register_canary_digest(digest)?;
    Ok((client_uuid, display_name))
}

pub fn load_canary_clients(
    database: &DatabaseState,
    guard: &DlpGuard,
) -> Result<(), AnalyticsError> {
    let connection = database.connection.lock().map_err(|_| AnalyticsError::Database)?;
    let mut statement = connection.prepare(
        "SELECT client_uuid_hmac, registered_at_epoch_ms, row_mac
         FROM wabi_dlp_canary_clients",
    )?;
    let rows = statement.query_map([], |row| {
        Ok((row.get::<_, Vec<u8>>(0)?, row.get::<_, i64>(1)?, row.get::<_, Vec<u8>>(2)?))
    })?;
    let rows = rows.collect::<Result<Vec<_>, _>>()?;
    drop(statement);
    drop(connection);
    for (digest, registered_at_epoch_ms, stored_mac) in rows {
        let digest: [u8; 32] = digest.try_into().map_err(|_| AnalyticsError::Integrity)?;
        if registered_at_epoch_ms < 0 {
            return Err(AnalyticsError::Integrity);
        }
        let mut row_bytes = Vec::with_capacity(64);
        row_bytes.extend_from_slice(b"WABI-DLP-CANARY-V1\0");
        row_bytes.extend_from_slice(&digest);
        row_bytes.extend_from_slice(&registered_at_epoch_ms.to_be_bytes());
        let expected = blake3::keyed_hash(&guard.audit_key, &row_bytes);
        if stored_mac.len() != expected.as_bytes().len()
            || stored_mac.as_slice().ct_eq(expected.as_bytes()).unwrap_u8() != 1
        {
            return Err(AnalyticsError::Integrity);
        }
        guard.register_canary_digest(digest)?;
    }
    Ok(())
}

pub(crate) fn persist_dlp_event(database: &DatabaseState, event: &DlpEvent) -> Result<(), AnalyticsError> {
    if Uuid::parse_str(&event.event_uuid).is_err()
        || Uuid::parse_str(&event.user_uuid).is_err()
        || !(0..=1_000_000).contains(&event.risk_score_micros)
        || event.timestamp_epoch_ms < 0
        || event.query_fingerprint_hash.len() != 32
        || event.event_mac.len() != 32
    {
        return Err(AnalyticsError::InvalidInput);
    }
    let nature = match event.nature {
        DlpEventNature::BulkPiiDecryptionSpike => "Bulk_PII_Decryption_Spike",
        DlpEventNature::CanaryHoneytokenTriggered => "Canary_Honeytoken_Triggered",
        DlpEventNature::WatermarkedExportGenerated => "Watermarked_Export_Generated",
        DlpEventNature::UnauthorizedQueryBlocked => "Unauthorized_Query_Blocked",
    };
    let connection = database.connection.lock().map_err(|_| AnalyticsError::Database)?;
    connection.execute(
        "INSERT INTO wabi_dlp_security_events
         (event_uuid, user_uuid, event_nature, risk_score_micros, query_fingerprint_hash,
          timestamp_epoch_ms, event_mac) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![event.event_uuid, event.user_uuid, nature, event.risk_score_micros,
            event.query_fingerprint_hash, event.timestamp_epoch_ms, event.event_mac],
    )?;
    Ok(())
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReportWatermark {
    pub exporter_user_uuid: String,
    pub issued_at_epoch_ms: i64,
    pub document_digest_hex: String,
    pub signature_hex: String,
}

/// Creates a verifiable, visible-provenance token for the report manifest. This
/// deliberately avoids covert text or pixel tracking and does not claim screenshot attribution.
pub fn sign_report_watermark(
    signing_key: &SigningKey,
    exporter_user_uuid: &str,
    issued_at_epoch_ms: i64,
    document_bytes: &[u8],
) -> Result<ReportWatermark, AnalyticsError> {
    if Uuid::parse_str(exporter_user_uuid).is_err() || issued_at_epoch_ms < 0 {
        return Err(AnalyticsError::InvalidInput);
    }
    let digest = blake3::hash(document_bytes);
    let payload = watermark_payload(exporter_user_uuid, issued_at_epoch_ms, digest.as_bytes());
    let signature = signing_key.sign(&payload);
    Ok(ReportWatermark {
        exporter_user_uuid: exporter_user_uuid.to_owned(),
        issued_at_epoch_ms,
        document_digest_hex: digest.to_hex().to_string(),
        signature_hex: hex::encode(signature.to_bytes()),
    })
}

pub fn verify_report_watermark(
    verifying_key: &VerifyingKey,
    watermark: &ReportWatermark,
    document_bytes: &[u8],
) -> Result<bool, AnalyticsError> {
    if Uuid::parse_str(&watermark.exporter_user_uuid).is_err() || watermark.issued_at_epoch_ms < 0 {
        return Err(AnalyticsError::InvalidInput);
    }
    let digest = blake3::hash(document_bytes);
    if watermark.document_digest_hex != digest.to_hex().to_string() {
        return Ok(false);
    }
    let signature_bytes = hex::decode(&watermark.signature_hex).map_err(|_| AnalyticsError::InvalidInput)?;
    let signature = Signature::from_slice(&signature_bytes).map_err(|_| AnalyticsError::InvalidInput)?;
    let payload = watermark_payload(&watermark.exporter_user_uuid, watermark.issued_at_epoch_ms, digest.as_bytes());
    Ok(verifying_key.verify(&payload, &signature).is_ok())
}

fn watermark_payload(user_uuid: &str, timestamp: i64, digest: &[u8]) -> Vec<u8> {
    let mut payload = Vec::with_capacity(16 + user_uuid.len() + digest.len());
    payload.extend_from_slice(b"WABI-REPORT-V1\0");
    payload.extend_from_slice(user_uuid.as_bytes());
    payload.extend_from_slice(&timestamp.to_be_bytes());
    payload.extend_from_slice(digest);
    payload
}

pub fn app_error(error: AnalyticsError) -> AppError {
    match error {
        AnalyticsError::InvalidInput => AppError::InvalidInput,
        AnalyticsError::InconsistentJudgments | AnalyticsError::InvalidCovariance
        | AnalyticsError::SingularMarkovSystem | AnalyticsError::NumericRange => AppError::InvalidInput,
        AnalyticsError::NotFound => AppError::AccountingRecordNotFound,
        AnalyticsError::Database => AppError::DatabaseUnavailable,
        AnalyticsError::Integrity => AppError::IntegrityViolation,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn three_way_match_quarantines_overbilling() {
        let result = three_way_match(MatchInput {
            po_unit_price_micros: 1_000_000,
            invoice_unit_price_micros: 1_200_000,
            ordered_quantity_micros: 5_000_000,
            received_quantity_micros: 5_000_000,
            invoiced_quantity_micros: 5_000_000,
            price_tolerance: 0.02,
            quantity_tolerance: 0.01,
        }).expect("valid match input");
        assert_eq!(result.status, ProcurementMatchStatus::ExceptionQuarantined);
        assert!(result.payable_quarantined);
    }

    #[test]
    fn ahp_accepts_consistent_identity_matrix_and_ranks_suppliers() {
        let result = optimize_suppliers_ahp(
            [[1.0; 4]; 4].map(|row| row.map(|_| 1.0)),
            &[
                SupplierAlternative { supplier_uuid: "supplier-a".into(), cost_micros: 100, lead_time_variance_days_micros: 2, freshness_score_micros: 900_000, quality_score_micros: 900_000 },
                SupplierAlternative { supplier_uuid: "supplier-b".into(), cost_micros: 200, lead_time_variance_days_micros: 4, freshness_score_micros: 800_000, quality_score_micros: 800_000 },
            ],
        ).expect("consistent AHP input");
        assert!(result.consistency_ratio < 0.10);
        assert_eq!(result.supplier_scores[0].0, "supplier-a");
    }

    #[test]
    fn simulation_is_reproducible_and_returns_fan_points() {
        let input = CashFlowSimulationInput {
            initial_cash_micros: 10_000_000,
            base_daily_revenue_micros: 1_000_000,
            base_daily_product_cost_micros: 200_000,
            deterministic_outflows_micros: vec![500_000; 5],
            horizon_days: 5,
            trajectory_count: 100,
            driver: MonteCarloDriver { mean_shock: [0.0; 4], covariance: [[0.0001, 0.0, 0.0, 0.0], [0.0, 0.0001, 0.0, 0.0], [0.0, 0.0, 0.0001, 0.0], [0.0, 0.0, 0.0, 0.0001]] },
        };
        let mut first_rng = ChaChaRng::seed_from_u64(42);
        let mut second_rng = ChaChaRng::seed_from_u64(42);
        let first = run_cash_flow_simulation_seeded(&input, &mut first_rng).expect("simulation succeeds");
        let second = run_cash_flow_simulation_seeded(&input, &mut second_rng).expect("simulation succeeds");
        assert_eq!(first.terminal_p50_micros, second.terminal_p50_micros);
        assert_eq!(first.fan_band.len(), 5);
        assert!(first.cash_cvar_99_micros >= 0);
    }

    #[test]
    fn kaplan_meier_handles_right_censoring() {
        let points = compute_kaplan_meier(&[
            CohortObservation { duration_days: 1, event_observed: true },
            CohortObservation { duration_days: 2, event_observed: false },
            CohortObservation { duration_days: 3, event_observed: true },
        ]).expect("observations valid");
        assert!((points[0].survival_probability - 2.0 / 3.0).abs() < 1.0e-12);
        assert_eq!(points[1].censored, 1);
        assert_eq!(points[2].survival_probability, 0.0);
    }

    #[test]
    fn markov_clv_solves_discounted_value_equation() {
        let values = markov_customer_lifetime_value(&[vec![1.0]], &[100.0], 0.10)
            .expect("discounted system solvable");
        assert!((values[0] - 1100.0).abs() < 1.0e-8);
    }

    #[test]
    fn abc_xyz_uses_cumulative_share_and_demand_cv() {
        let classes = classify_abc_xyz(&[
            DemandItem { item_uuid: "a".into(), revenue_micros: 80, demand_history: vec![10.0, 10.0] },
            DemandItem { item_uuid: "b".into(), revenue_micros: 20, demand_history: vec![0.0, 0.0, 30.0] },
        ]).expect("items valid");
        assert_eq!(classes[0].classification, AbcXyzClass { abc: 'A', xyz: 'X' });
        assert_eq!(classes[1].classification.xyz, 'Z');
    }

    #[test]
    fn dlp_blocks_the_46th_distinct_phone_within_window() {
        let guard = DlpGuard::new([7; 32]);
        let user = Uuid::new_v4().to_string();
        let now = Instant::now();
        for index in 0..DLP_PHONE_LIMIT {
            assert_eq!(guard.check_phone_decryption(&user, &format!("+155500{index:05}"), false, now).unwrap(), DlpDecision::Allowed);
        }
        assert_eq!(guard.check_phone_decryption(&user, "+15559999999", false, now).unwrap(), DlpDecision::BlockedRateLimit);
    }

    #[test]
    fn canary_registry_detects_access_without_storing_the_identifier() {
        let guard = DlpGuard::new([9; 32]);
        let client_id = Uuid::new_v4().to_string();
        guard.register_canary(client_id.clone()).expect("valid client identifier");
        assert_eq!(guard.check_client_access(&client_id).unwrap(), DlpDecision::BlockedCanary);
        assert!(guard.canary_client_uuids.read().unwrap().iter().all(|digest| digest.len() == 32));
    }

    #[test]
    fn zero_received_quantity_is_quarantined_even_for_zero_billed_quantity() {
        let result = three_way_match(MatchInput {
            po_unit_price_micros: 10,
            invoice_unit_price_micros: 10,
            ordered_quantity_micros: 1_000_000,
            received_quantity_micros: 0,
            invoiced_quantity_micros: 0,
            price_tolerance: 0.02,
            quantity_tolerance: 0.01,
        }).expect("zero receipts are a valid match state");
        assert!(result.payable_quarantined);
    }

    #[test]
    fn report_watermark_detects_changed_document_bytes() {
        let signing_key = SigningKey::from_bytes(&[42; 32]);
        let user = Uuid::new_v4().to_string();
        let proof = sign_report_watermark(&signing_key, &user, 1, b"financial report")
            .expect("valid watermark request");
        assert!(verify_report_watermark(signing_key.verifying_key(), &proof, b"financial report")
            .expect("verification input is valid"));
        assert!(!verify_report_watermark(signing_key.verifying_key(), &proof, b"altered report")
            .expect("changed document is valid input"));
    }
}
