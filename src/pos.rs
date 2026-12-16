use crate::{
    database::DatabaseState,
    inventory::{InventoryEngine, InventoryError, INVENTORY_SCALE},
    AppError,
};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use blake3;
use chrono::{DateTime, Utc};
use fontdue::{Font, FontSettings};
use hkdf::Hkdf;
use num_bigint::BigUint;
use num_traits::ToPrimitive;
use p256::ecdsa::{signature::hazmat::PrehashVerifier, Signature, VerifyingKey};
use rusqlite::{params, Connection, OptionalExtension};
use rustybuzz::{shape, Face, UnicodeBuffer};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use std::{
    io::Write,
    net::{SocketAddr, TcpStream},
    str::FromStr,
    sync::Arc,
    time::Duration,
};
use thiserror::Error;
use uuid::Uuid;
use zeroize::Zeroizing;

#[derive(Debug)]
struct ReceiptLine {
    description: String,
    quantity_micros: i64,
    unit_price_micros: i64,
    discount_micros: i64,
    tax_micros: i64,
    net_micros: i64,
}

#[derive(Debug)]
struct ReceiptData {
    invoice_uuid: String,
    invoice_number: String,
    invoice_type: String,
    currency_code: String,
    seller_name: String,
    tax_registration_number: String,
    tlv_qr_base64: String,
    gross_subtotal_micros: i64,
    total_discount_micros: i64,
    net_taxable_micros: i64,
    tax_micros: i64,
    grand_total_micros: i64,
    created_at_epoch_ms: i64,
    signature_fingerprint: String,
    lines: Vec<ReceiptLine>,
    has_cash_transaction: bool,
}

const GENESIS_BLOCK: &[u8] = b"WABI_GENESIS_BLOCK";
const MAX_INVOICE_LINES: usize = 200;
const MAX_PAYMENT_LINES: usize = 32;
const MAX_PARKED_CART_BYTES: usize = 512 * 1024;
const RECEIPT_WIDTH_PIXELS: usize = 576;
const CASH_DRAWER_PULSE: [u8; 5] = [0x1b, 0x70, 0x00, 0x19, 0xfa];

#[derive(Debug, Error)]
pub enum PosError {
    #[error("POS input is invalid")]
    InvalidInput,
    #[error("POS record was not found")]
    NotFound,
    #[error("POS session is closed or invoice state is invalid")]
    InvalidState,
    #[error("the fiscal signing key or seller configuration is unavailable")]
    FiscalKeyUnavailable,
    #[error("the local fiscal chain or cryptographic record failed verification")]
    IntegrityViolation,
    #[error("the local database operation failed")]
    Database,
    #[error("the printer or scale peripheral operation failed")]
    Peripheral,
}

impl From<rusqlite::Error> for PosError {
    fn from(_: rusqlite::Error) -> Self {
        Self::Database
    }
}

#[cfg(test)]
mod tests {
    use super::{
        allocate_largest_remainder, build_equal_payment_schedule, calculate_insurance_copay,
    };

    #[test]
    fn largest_remainder_allocates_every_micro_unit_deterministically() {
        assert_eq!(
            allocate_largest_remainder(2, &[1, 1, 1]).expect("allocation"),
            vec![1, 1, 0]
        );
    }

    #[test]
    fn insurance_copay_applies_deductible_coinsurance_and_ceiling() {
        let result =
            calculate_insurance_copay(1_000_000, 100_000, 200_000, 500_000)
                .expect("adjudication");
        assert_eq!(result.insurer_receivable_micros, 500_000);
        assert_eq!(result.patient_copay_micros, 500_000);
    }

    #[test]
    fn equal_installments_reconcile_the_final_micro_unit() {
        let schedule =
            build_equal_payment_schedule(1_000_000, 3, 0, 0, 30).expect("schedule");
        assert_eq!(
            schedule
                .iter()
                .map(|line| line.principal_micros)
                .collect::<Vec<_>>(),
            vec![333_333, 333_333, 333_334]
        );
        assert!(schedule.iter().all(|line| line.markup_fee_micros == 0));
    }
}

impl From<InventoryError> for PosError {
    fn from(error: InventoryError) -> Self {
        match error {
            InventoryError::InvalidInput => Self::InvalidInput,
            InventoryError::NotFound => Self::NotFound,
            InventoryError::InsufficientStock => Self::InvalidState,
            InventoryError::IntegrityViolation | InventoryError::LockedDown => {
                Self::IntegrityViolation
            }
            InventoryError::Database | InventoryError::WorkerStart | InventoryError::Scale(_) => {
                Self::Database
            }
        }
    }
}

pub(crate) fn app_error(error: PosError) -> AppError {
    match error {
        PosError::InvalidInput => AppError::InvalidInput,
        PosError::NotFound => AppError::PosRecordNotFound,
        PosError::InvalidState => AppError::InvalidPosState,
        PosError::FiscalKeyUnavailable => AppError::PosFiscalKeyUnavailable,
        PosError::IntegrityViolation => AppError::IntegrityViolation,
        PosError::Database => AppError::DatabaseUnavailable,
        PosError::Peripheral => AppError::PosPeripheralFailure,
    }
}

pub trait FiscalSigner: Send + Sync {
    fn public_key_sec1(&self) -> Result<Vec<u8>, PosError>;
    fn sign_digest(&self, digest: &[u8; 32]) -> Result<Vec<u8>, PosError>;
}

pub fn derive_pos_integrity_key(
    database_key: &[u8; 32],
) -> Result<Zeroizing<[u8; 32]>, PosError> {
    let hkdf = Hkdf::<Sha256>::new(Some(b"Wabi POS integrity derivation v1"), database_key);
    let mut key = Zeroizing::new([0_u8; 32]);
    hkdf.expand(b"wabi/pos/session-payment-mac/v1", &mut *key)
        .map_err(|_| PosError::InvalidInput)?;
    Ok(key)
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum InvoiceType {
    StandardTax,
    SimplifiedReceipt,
    CreditNoteReturn,
    DebitNote,
    ProformaTreatmentPlan,
}

impl InvoiceType {
    fn as_db(self) -> &'static str {
        match self {
            Self::StandardTax => "standard_tax",
            Self::SimplifiedReceipt => "simplified_receipt",
            Self::CreditNoteReturn => "credit_note_return",
            Self::DebitNote => "debit_note",
            Self::ProformaTreatmentPlan => "proforma_treatment_plan",
        }
    }

    fn is_refund(self) -> bool {
        matches!(self, Self::CreditNoteReturn)
    }

    fn is_proforma(self) -> bool {
        matches!(self, Self::ProformaTreatmentPlan)
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum InvoiceLineNature {
    RetailProduct,
    ClinicalProcedure,
    SalonService,
    PrepaidPackage,
    GiftCardIssue,
}

impl InvoiceLineNature {
    fn as_db(self) -> &'static str {
        match self {
            Self::RetailProduct => "retail_product",
            Self::ClinicalProcedure => "clinical_procedure",
            Self::SalonService => "salon_service",
            Self::PrepaidPackage => "prepaid_package",
            Self::GiftCardIssue => "gift_card_issue",
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TenderType {
    Cash,
    EmvCard,
    InstantTransfer,
    LoyaltyRedemption,
    StoreCredit,
    InsuranceClaim,
    SplitInstallment,
}

impl TenderType {
    fn as_db(self) -> &'static str {
        match self {
            Self::Cash => "cash",
            Self::EmvCard => "emv_card",
            Self::InstantTransfer => "instant_transfer",
            Self::LoyaltyRedemption => "loyalty_redemption",
            Self::StoreCredit => "store_credit",
            Self::InsuranceClaim => "insurance_claim",
            Self::SplitInstallment => "split_installment",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InsuranceParameters {
    pub deductible_remaining_micros: i64,
    pub coinsurance_rate_micros: i64,
    pub coverage_ceiling_micros: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InsuranceAdjudication {
    pub insurer_receivable_micros: i64,
    pub patient_copay_micros: i64,
}

pub fn calculate_insurance_copay(
    gross_fee_micros: i64,
    deductible_remaining_micros: i64,
    coinsurance_rate_micros: i64,
    coverage_ceiling_micros: i64,
) -> Result<InsuranceAdjudication, PosError> {
    if gross_fee_micros < 0
        || deductible_remaining_micros < 0
        || !(0..=INVENTORY_SCALE).contains(&coinsurance_rate_micros)
        || coverage_ceiling_micros < 0
    {
        return Err(PosError::InvalidInput);
    }
    let eligible = gross_fee_micros.saturating_sub(deductible_remaining_micros);
    let insurer_share = i128::from(eligible)
        .checked_mul(i128::from(INVENTORY_SCALE - coinsurance_rate_micros))
        .ok_or(PosError::InvalidInput)?
        / i128::from(INVENTORY_SCALE);
    let insurer_receivable_micros = i64::try_from(insurer_share)
        .map_err(|_| PosError::InvalidInput)?
        .min(coverage_ceiling_micros);
    let patient_copay_micros = gross_fee_micros
        .checked_sub(insurer_receivable_micros)
        .ok_or(PosError::InvalidInput)?;
    Ok(InsuranceAdjudication {
        insurer_receivable_micros,
        patient_copay_micros,
    })
}

pub fn allocate_largest_remainder(
    total_micros: i64,
    weights_micros: &[i64],
) -> Result<Vec<i64>, PosError> {
    if total_micros < 0 || weights_micros.is_empty() || weights_micros.iter().any(|w| *w < 0) {
        return Err(PosError::InvalidInput);
    }
    let total_weight = weights_micros
        .iter()
        .try_fold(0_i128, |sum, weight| sum.checked_add(i128::from(*weight)))
        .ok_or(PosError::InvalidInput)?;
    if total_micros == 0 {
        return Ok(vec![0; weights_micros.len()]);
    }
    if total_weight <= 0 {
        return Err(PosError::InvalidInput);
    }

    let mut allocations = Vec::with_capacity(weights_micros.len());
    let mut remainders = Vec::with_capacity(weights_micros.len());
    let mut allocated = 0_i128;
    for (index, weight) in weights_micros.iter().enumerate() {
        let numerator = i128::from(total_micros)
            .checked_mul(i128::from(*weight))
            .ok_or(PosError::InvalidInput)?;
        let quotient = numerator / total_weight;
        let remainder = numerator % total_weight;
        allocations.push(i64::try_from(quotient).map_err(|_| PosError::InvalidInput)?);
        remainders.push((index, remainder));
        allocated = allocated
            .checked_add(quotient)
            .ok_or(PosError::InvalidInput)?;
    }
    let remaining = i128::from(total_micros)
        .checked_sub(allocated)
        .ok_or(PosError::InvalidInput)?;
    if remaining < 0 || remaining as usize >= weights_micros.len() {
        return Err(PosError::IntegrityViolation);
    }
    remainders.sort_by(|(index_a, remainder_a), (index_b, remainder_b)| {
        remainder_b
            .cmp(remainder_a)
            .then_with(|| index_a.cmp(index_b))
    });
    for (index, _) in remainders.into_iter().take(remaining as usize) {
        allocations[index] = allocations[index]
            .checked_add(1)
            .ok_or(PosError::InvalidInput)?;
    }
    if allocations.iter().map(|value| i128::from(*value)).sum::<i128>()
        != i128::from(total_micros)
    {
        return Err(PosError::IntegrityViolation);
    }
    Ok(allocations)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InstallmentPlanInput {
    pub period_count: u32,
    pub periodic_rate_micros: i64,
    pub first_due_epoch_ms: i64,
    pub interval_days: u32,
}

#[derive(Debug, Clone, Serialize)]
pub struct InstallmentScheduleLine {
    pub installment_number: u32,
    pub due_epoch_ms: i64,
    pub principal_micros: i64,
    pub markup_fee_micros: i64,
    pub payment_due_micros: i64,
}

pub fn build_equal_payment_schedule(
    principal_micros: i64,
    period_count: u32,
    periodic_rate_micros: i64,
    first_due_epoch_ms: i64,
    interval_days: u32,
) -> Result<Vec<InstallmentScheduleLine>, PosError> {
    if principal_micros <= 0
        || !(1..=120).contains(&period_count)
        || !(0..=INVENTORY_SCALE).contains(&periodic_rate_micros)
        || first_due_epoch_ms < 0
        || !(1..=366).contains(&interval_days)
    {
        return Err(PosError::InvalidInput);
    }

    let payment_micros = if periodic_rate_micros == 0 {
        principal_micros / i64::from(period_count)
    } else {
        let scale = BigUint::from(INVENTORY_SCALE as u64);
        let rate_plus_scale = BigUint::from((INVENTORY_SCALE + periodic_rate_micros) as u64);
        let growth = rate_plus_scale.pow(period_count);
        let scale_growth = scale.pow(period_count);
        let denominator = BigUint::from(INVENTORY_SCALE as u64) * (&growth - &scale_growth);
        let numerator = BigUint::from(principal_micros as u64)
            * BigUint::from(periodic_rate_micros as u64)
            * growth;
        (numerator / denominator)
            .to_i64()
            .ok_or(PosError::InvalidInput)?
    };
    if payment_micros < 0 {
        return Err(PosError::InvalidInput);
    }

    let mut balance = principal_micros;
    let mut schedule = Vec::with_capacity(period_count as usize);
    for installment in 1..=period_count {
        let fee = i64::try_from(
            i128::from(balance)
                .checked_mul(i128::from(periodic_rate_micros))
                .ok_or(PosError::InvalidInput)?
                / i128::from(INVENTORY_SCALE),
        )
        .map_err(|_| PosError::InvalidInput)?;
        let principal = if installment == period_count {
            balance
        } else {
            payment_micros
                .checked_sub(fee)
                .ok_or(PosError::InvalidInput)?
                .max(0)
                .min(balance)
        };
        let payment_due_micros = principal
            .checked_add(fee)
            .ok_or(PosError::InvalidInput)?;
        let due_offset = i64::from(installment - 1)
            .checked_mul(i64::from(interval_days))
            .and_then(|days| days.checked_mul(86_400_000))
            .ok_or(PosError::InvalidInput)?;
        let due_epoch_ms = first_due_epoch_ms
            .checked_add(due_offset)
            .ok_or(PosError::InvalidInput)?;
        schedule.push(InstallmentScheduleLine {
            installment_number: installment,
            due_epoch_ms,
            principal_micros: principal,
            markup_fee_micros: fee,
            payment_due_micros,
        });
        balance = balance
            .checked_sub(principal)
            .ok_or(PosError::IntegrityViolation)?;
    }
    if balance != 0
        || schedule
            .iter()
            .map(|line| i128::from(line.principal_micros))
            .sum::<i128>()
            != i128::from(principal_micros)
    {
        return Err(PosError::IntegrityViolation);
    }
    Ok(schedule)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PosRegisterInput {
    pub register_name: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct PosRegisterSummary {
    pub register_id: String,
    pub register_name: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct PosProductSummary {
    pub product_uuid: String,
    pub sku: String,
    pub gs1_gtin: Option<String>,
    pub name: String,
    pub item_nature: String,
    pub tax_rate_micros: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct PosWarehouseSummary {
    pub warehouse_uuid: String,
    pub name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SellerFiscalConfig {
    pub seller_name: String,
    pub tax_registration_number: String,
    pub currency_code: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OpenPosSessionInput {
    pub register_id: String,
    pub opening_float_micros: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct PosSessionSummary {
    pub session_uuid: String,
    pub register_id: String,
    pub opened_by_user_uuid: String,
    pub open_epoch_ms: i64,
    pub opening_float_micros: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DenominationCount {
    pub denomination_micros: i64,
    pub quantity: u32,
}

#[derive(Debug, Clone, Serialize)]
pub struct PosSessionCloseResult {
    pub session_uuid: String,
    pub declared_blind_cash_micros: i64,
    pub variance_micros: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PosInvoiceLineInput {
    pub item_nature: InvoiceLineNature,
    pub reference_item_uuid: Option<String>,
    pub warehouse_uuid: Option<String>,
    pub description: String,
    pub primary_staff_uuid: Option<String>,
    pub assistant_staff_uuid: Option<String>,
    pub staff_split_ratio_micros: i64,
    pub quantity_micros: i64,
    pub unit_price_micros: i64,
    pub line_discount_micros: i64,
    pub tax_rate_micros: i64,
    pub insurance: Option<InsuranceParameters>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PosPaymentInput {
    pub tender_type: TenderType,
    pub amount_in_base_currency_micros: i64,
    pub cash_change_micros: i64,
    pub foreign_currency_code: Option<String>,
    pub foreign_amount_micros: Option<i64>,
    pub exchange_rate_micros: Option<i64>,
    pub external_terminal_rrn: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreatePosInvoiceRequest {
    pub session_uuid: String,
    pub invoice_type: InvoiceType,
    pub client_uuid: Option<String>,
    pub appointment_uuid: Option<String>,
    pub header_discount_micros: i64,
    pub lines: Vec<PosInvoiceLineInput>,
    pub payments: Vec<PosPaymentInput>,
    pub installment_plan: Option<InstallmentPlanInput>,
}

#[derive(Debug, Clone, Serialize)]
pub struct PosInvoiceLineSummary {
    pub line_uuid: String,
    pub line_index: u32,
    pub item_nature: InvoiceLineNature,
    pub reference_item_uuid: Option<String>,
    pub description: String,
    pub quantity_micros: i64,
    pub unit_price_micros: i64,
    pub line_discount_micros: i64,
    pub allocated_header_discount_micros: i64,
    pub tax_rate_micros: i64,
    pub tax_amount_micros: i64,
    pub line_net_total_micros: i64,
    pub historical_cogs_micros: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct PosInvoiceCreated {
    pub invoice_uuid: String,
    pub invoice_number_formatted: String,
    pub invoice_type: InvoiceType,
    pub gross_subtotal_micros: i64,
    pub total_discount_micros: i64,
    pub net_taxable_micros: i64,
    pub total_tax_micros: i64,
    pub grand_total_micros: i64,
    pub amount_paid_micros: i64,
    pub balance_due_micros: i64,
    pub insurer_receivable_micros: i64,
    pub patient_copay_micros: i64,
    pub tlv_qr_base64: String,
    pub line_items: Vec<PosInvoiceLineSummary>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ParkedCartSummary {
    pub cart_uuid: String,
    pub updated_at_epoch_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum PrinterTransport {
    Tcp {
        address: String,
    },
    Serial {
        port_name: String,
        baud_rate: u32,
    },
    Usb {
        vendor_id: u16,
        product_id: u16,
        interface: u8,
        endpoint_out: u8,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PrintInvoiceRequest {
    pub invoice_uuid: String,
    pub transport: PrinterTransport,
}

#[derive(Debug, Clone, Serialize)]
pub struct InvoicePrintResult {
    pub printed: bool,
    pub cash_drawer_pulse_dispatched: bool,
}

#[derive(Debug, Clone)]
struct CalculatedLine {
    gross_micros: i64,
    net_before_header_micros: i64,
    allocated_header_discount_micros: i64,
    net_micros: i64,
    tax_micros: i64,
}

#[derive(Debug)]
struct InvoiceCalculation {
    gross_subtotal_micros: i64,
    total_discount_micros: i64,
    net_taxable_micros: i64,
    total_tax_micros: i64,
    grand_total_micros: i64,
    lines: Vec<CalculatedLine>,
}

#[derive(Debug, Clone)]
struct PersistedLine {
    line_uuid: String,
    line_index: u32,
    input: PosInvoiceLineInput,
    calculation: CalculatedLine,
    depleted_batch_uuid: Option<String>,
    batch_allocations: Vec<(String, i64, i64)>,
    historical_cogs_micros: i64,
}

#[derive(Debug, Clone)]
struct PersistedPayment {
    payment_uuid: String,
    input: PosPaymentInput,
    direction: &'static str,
    timestamp_epoch_ms: i64,
    payment_mac: [u8; 32],
}

#[derive(Debug, Clone)]
struct SessionState {
    session_uuid: String,
    register_id: String,
    opened_by: String,
    closed_by: Option<String>,
    open_epoch_ms: i64,
    close_epoch_ms: Option<i64>,
    opening_float_micros: i64,
    expected_cash_micros: i64,
    declared_cash_micros: Option<i64>,
    variance_micros: Option<i64>,
    denomination_json: Option<String>,
    mac: Vec<u8>,
}

#[derive(Serialize)]
struct SessionMacPayload<'a> {
    session_uuid: &'a str,
    register_id: &'a str,
    opened_by: &'a str,
    closed_by: &'a Option<String>,
    open_epoch_ms: i64,
    close_epoch_ms: Option<i64>,
    opening_float_micros: i64,
    expected_cash_micros: i64,
    declared_cash_micros: Option<i64>,
    variance_micros: Option<i64>,
    denomination_json: &'a Option<String>,
}

#[derive(Serialize)]
struct PaymentMacPayload<'a> {
    payment_uuid: &'a str,
    invoice_uuid: &'a str,
    session_uuid: &'a str,
    tender_type: TenderType,
    direction: &'a str,
    amount_micros: i64,
    cash_change_micros: i64,
    foreign_currency_code: &'a Option<String>,
    foreign_amount_micros: Option<i64>,
    exchange_rate_micros: Option<i64>,
    external_terminal_rrn: &'a Option<String>,
    timestamp_epoch_ms: i64,
}

#[derive(Serialize)]
struct CanonicalBatchAllocation<'a> {
    batch_uuid: &'a str,
    quantity_micros: i64,
    historical_cogs_micros: i64,
}

#[derive(Serialize)]
struct CanonicalInvoiceLine<'a> {
    line_uuid: &'a str,
    line_index: u32,
    item_nature: InvoiceLineNature,
    reference_item_uuid: &'a Option<String>,
    warehouse_uuid: &'a Option<String>,
    depleted_batch_uuid: &'a Option<String>,
    description: &'a str,
    primary_staff_uuid: &'a Option<String>,
    assistant_staff_uuid: &'a Option<String>,
    staff_split_ratio_micros: i64,
    quantity_micros: i64,
    unit_price_micros: i64,
    gross_micros: i64,
    line_discount_micros: i64,
    allocated_header_discount_micros: i64,
    tax_rate_micros: i64,
    tax_amount_micros: i64,
    line_net_total_micros: i64,
    historical_cogs_micros: i64,
    batches: Vec<CanonicalBatchAllocation<'a>>,
}

#[derive(Serialize)]
struct CanonicalPayment<'a> {
    payment_uuid: &'a str,
    tender_type: TenderType,
    direction: &'a str,
    amount_in_base_currency_micros: i64,
    cash_change_micros: i64,
    foreign_currency_code: &'a Option<String>,
    foreign_amount_micros: Option<i64>,
    exchange_rate_micros: Option<i64>,
    external_terminal_rrn: &'a Option<String>,
    timestamp_epoch_ms: i64,
}

#[derive(Clone, Serialize)]
struct CanonicalParty<'a> {
    party_index: u32,
    party_kind: &'a str,
    party_uuid: &'a Option<String>,
    responsibility_micros: i64,
}

#[derive(Serialize)]
struct CanonicalInvoice<'a> {
    monotonic_sequence_number: i64,
    invoice_number_formatted: &'a str,
    invoice_type: InvoiceType,
    currency_code: &'a str,
    seller_name: &'a str,
    tax_registration_number: &'a str,
    client_uuid: &'a Option<String>,
    appointment_uuid: &'a Option<String>,
    session_uuid: &'a str,
    gross_subtotal_micros: i64,
    total_discount_micros: i64,
    net_taxable_micros: i64,
    total_tax_micros: i64,
    grand_total_micros: i64,
    amount_paid_micros: i64,
    balance_due_micros: i64,
    previous_invoice_hash: &'a [u8; 32],
    created_at_epoch_ms: i64,
    lines: Vec<CanonicalInvoiceLine<'a>>,
    payments: Vec<CanonicalPayment<'a>>,
    parties: Vec<CanonicalParty<'a>>,
}

#[derive(Clone)]
pub struct PosEngine {
    database: DatabaseState,
    inventory: InventoryEngine,
    integrity_key: Arc<Zeroizing<[u8; 32]>>,
    signer: Arc<dyn FiscalSigner>,
}

impl PosEngine {
    pub(crate) fn new(
        database: DatabaseState,
        inventory: InventoryEngine,
        integrity_key: Zeroizing<[u8; 32]>,
        signer: Arc<dyn FiscalSigner>,
    ) -> Result<Self, PosError> {
        let public_key = signer.public_key_sec1()?;
        parse_public_key(&public_key)?;
        Ok(Self {
            database,
            inventory,
            integrity_key: Arc::new(integrity_key),
            signer,
        })
    }

    pub fn create_register(
        &self,
        input: PosRegisterInput,
    ) -> Result<String, PosError> {
        if input.register_name.trim().is_empty() || input.register_name.trim().len() > 120 {
            return Err(PosError::InvalidInput);
        }
        let register_id = Uuid::new_v4().to_string();
        let connection = self.connection()?;
        connection.execute(
            "INSERT INTO wabi_pos_registers (
                register_id, register_name, created_at_epoch_ms
             ) VALUES (?1, ?2, ?3)",
            params![register_id, input.register_name.trim(), now_epoch_ms()],
        )?;
        Ok(register_id)
    }

    pub fn list_registers(&self) -> Result<Vec<PosRegisterSummary>, PosError> {
        let connection = self.connection()?;
        let mut statement = connection.prepare(
            "SELECT register_id, register_name FROM wabi_pos_registers
             WHERE is_active = 1 ORDER BY register_name COLLATE NOCASE",
        )?;
        let rows = statement.query_map([], |row| {
            Ok(PosRegisterSummary {
                register_id: row.get(0)?,
                register_name: row.get(1)?,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(PosError::from)
    }

    pub fn list_products(&self) -> Result<Vec<PosProductSummary>, PosError> {
        let connection = self.connection()?;
        let mut statement = connection.prepare(
            "SELECT product_uuid, sku, gs1_gtin, name, item_nature, tax_rate_micros
             FROM wabi_products WHERE is_active = 1
             ORDER BY name COLLATE NOCASE LIMIT 1000",
        )?;
        let rows = statement.query_map([], |row| {
            Ok(PosProductSummary {
                product_uuid: row.get(0)?,
                sku: row.get(1)?,
                gs1_gtin: row.get(2)?,
                name: row.get(3)?,
                item_nature: row.get(4)?,
                tax_rate_micros: row.get(5)?,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(PosError::from)
    }

    pub fn list_warehouses(&self) -> Result<Vec<PosWarehouseSummary>, PosError> {
        let connection = self.connection()?;
        let mut statement = connection.prepare(
            "SELECT warehouse_uuid, name FROM wabi_warehouses
             WHERE is_active = 1 ORDER BY name COLLATE NOCASE",
        )?;
        let rows = statement.query_map([], |row| {
            Ok(PosWarehouseSummary {
                warehouse_uuid: row.get(0)?,
                name: row.get(1)?,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(PosError::from)
    }

    pub fn configure_seller(
        &self,
        input: SellerFiscalConfig,
        actor_user_uuid: &str,
    ) -> Result<(), PosError> {
        parse_uuid(actor_user_uuid)?;
        if input.seller_name.trim().is_empty()
            || input.seller_name.trim().len() > 160
            || input.tax_registration_number.trim().is_empty()
            || input.tax_registration_number.trim().len() > 80
            || input.currency_code.len() != 3
            || !input.currency_code.bytes().all(|byte| byte.is_ascii_uppercase())
        {
            return Err(PosError::InvalidInput);
        }
        let connection = self.connection()?;
        connection.execute(
            "INSERT INTO wabi_pos_fiscal_config (
                singleton_id, seller_name, tax_registration_number, currency_code,
                updated_at_epoch_ms, updated_by_user_uuid
             ) VALUES (1, ?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(singleton_id) DO UPDATE SET
                seller_name = excluded.seller_name,
                tax_registration_number = excluded.tax_registration_number,
                currency_code = excluded.currency_code,
                updated_at_epoch_ms = excluded.updated_at_epoch_ms,
                updated_by_user_uuid = excluded.updated_by_user_uuid",
            params![
                input.seller_name.trim(),
                input.tax_registration_number.trim(),
                input.currency_code,
                now_epoch_ms(),
                actor_user_uuid
            ],
        )?;
        Ok(())
    }

    pub fn open_session(
        &self,
        input: OpenPosSessionInput,
        actor_user_uuid: &str,
    ) -> Result<PosSessionSummary, PosError> {
        parse_uuid(&input.register_id)?;
        parse_uuid(actor_user_uuid)?;
        if input.opening_float_micros < 0 {
            return Err(PosError::InvalidInput);
        }
        let mut connection = self.connection_mut()?;
        let transaction =
            connection.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let register_active: bool = transaction.query_row(
            "SELECT EXISTS(SELECT 1 FROM wabi_pos_registers
             WHERE register_id = ?1 AND is_active = 1)",
            [&input.register_id],
            |row| row.get(0),
        )?;
        if !register_active {
            return Err(PosError::NotFound);
        }
        let session_uuid = Uuid::new_v4().to_string();
        let opened_at = now_epoch_ms();
        let session = SessionState {
            session_uuid: session_uuid.clone(),
            register_id: input.register_id,
            opened_by: actor_user_uuid.to_owned(),
            closed_by: None,
            open_epoch_ms: opened_at,
            close_epoch_ms: None,
            opening_float_micros: input.opening_float_micros,
            expected_cash_micros: input.opening_float_micros,
            declared_cash_micros: None,
            variance_micros: None,
            denomination_json: None,
            mac: Vec::new(),
        };
        let mac = self.calculate_session_mac(&session)?;
        transaction.execute(
            "INSERT INTO wabi_pos_sessions (
                session_uuid, register_id, opened_by_user_uuid, open_epoch_ms,
                opening_float_micros, expected_cash_micros, session_mac
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?5, ?6)",
            params![
                session_uuid,
                session.register_id,
                actor_user_uuid,
                opened_at,
                input.opening_float_micros,
                mac.as_slice()
            ],
        )?;
        transaction.commit()?;
        Ok(PosSessionSummary {
            session_uuid,
            register_id: session.register_id,
            opened_by_user_uuid: actor_user_uuid.to_owned(),
            open_epoch_ms: opened_at,
            opening_float_micros: input.opening_float_micros,
        })
    }

    pub fn list_open_sessions(&self) -> Result<Vec<PosSessionSummary>, PosError> {
        let connection = self.connection()?;
        let mut statement = connection.prepare(
            "SELECT session_uuid, register_id, opened_by_user_uuid,
                    open_epoch_ms, opening_float_micros
             FROM wabi_pos_sessions WHERE close_epoch_ms IS NULL
             ORDER BY open_epoch_ms DESC",
        )?;
        let rows = statement.query_map([], |row| {
            Ok(PosSessionSummary {
                session_uuid: row.get(0)?,
                register_id: row.get(1)?,
                opened_by_user_uuid: row.get(2)?,
                open_epoch_ms: row.get(3)?,
                opening_float_micros: row.get(4)?,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(PosError::from)
    }

    pub fn close_session(
        &self,
        session_uuid: &str,
        denominations: Vec<DenominationCount>,
        actor_user_uuid: &str,
    ) -> Result<PosSessionCloseResult, PosError> {
        parse_uuid(session_uuid)?;
        parse_uuid(actor_user_uuid)?;
        if denominations.len() > 100
            || denominations
                .iter()
                .any(|item| item.denomination_micros <= 0)
        {
            return Err(PosError::InvalidInput);
        }
        let mut seen = std::collections::BTreeSet::new();
        if denominations
            .iter()
            .any(|item| !seen.insert(item.denomination_micros))
        {
            return Err(PosError::InvalidInput);
        }
        let declared = denominations.iter().try_fold(0_i128, |sum, item| {
            sum.checked_add(
                i128::from(item.denomination_micros) * i128::from(item.quantity),
            )
        }).ok_or(PosError::InvalidInput)?;
        let declared = i64::try_from(declared).map_err(|_| PosError::InvalidInput)?;
        let mut connection = self.connection_mut()?;
        let transaction =
            connection.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let mut state = self.load_session(&transaction, session_uuid)?;
        self.verify_session_mac(&state)?;
        if state.close_epoch_ms.is_some() {
            return Err(PosError::InvalidState);
        }
        let variance = declared
            .checked_sub(state.expected_cash_micros)
            .ok_or(PosError::InvalidInput)?;
        let breakdown = serde_json::to_string(&denominations).map_err(|_| PosError::InvalidInput)?;
        state.closed_by = Some(actor_user_uuid.to_owned());
        state.close_epoch_ms = Some(now_epoch_ms());
        state.declared_cash_micros = Some(declared);
        state.variance_micros = Some(variance);
        state.denomination_json = Some(breakdown.clone());
        let mac = self.calculate_session_mac(&state)?;
        transaction.execute(
            "UPDATE wabi_pos_sessions SET closed_by_user_uuid = ?1,
                close_epoch_ms = ?2, declared_blind_cash_micros = ?3,
                variance_micros = ?4, denomination_breakdown_json = ?5,
                session_mac = ?6
             WHERE session_uuid = ?7 AND close_epoch_ms IS NULL",
            params![
                actor_user_uuid,
                state.close_epoch_ms,
                declared,
                variance,
                breakdown,
                mac.as_slice(),
                session_uuid
            ],
        )?;
        if transaction.changes() != 1 {
            return Err(PosError::InvalidState);
        }
        transaction.commit()?;
        Ok(PosSessionCloseResult {
            session_uuid: session_uuid.to_owned(),
            declared_blind_cash_micros: declared,
            variance_micros: variance,
        })
    }

    pub fn park_cart(
        &self,
        session_uuid: &str,
        cart: serde_json::Value,
        actor_user_uuid: &str,
    ) -> Result<String, PosError> {
        parse_uuid(session_uuid)?;
        parse_uuid(actor_user_uuid)?;
        let payload = serde_json::to_vec(&cart).map_err(|_| PosError::InvalidInput)?;
        if payload.len() > MAX_PARKED_CART_BYTES || !cart.is_object() {
            return Err(PosError::InvalidInput);
        }
        let mut connection = self.connection_mut()?;
        let transaction =
            connection.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let state = self.load_session(&transaction, session_uuid)?;
        self.verify_session_mac(&state)?;
        if state.close_epoch_ms.is_some() {
            return Err(PosError::InvalidState);
        }
        let cart_uuid = Uuid::new_v4().to_string();
        let now = now_epoch_ms();
        transaction.execute(
            "INSERT INTO wabi_pos_parked_carts (
                cart_uuid, session_uuid, parked_by_user_uuid, cart_json,
                created_at_epoch_ms, updated_at_epoch_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?5)",
            params![
                cart_uuid,
                session_uuid,
                actor_user_uuid,
                String::from_utf8(payload).map_err(|_| PosError::InvalidInput)?,
                now
            ],
        )?;
        transaction.commit()?;
        Ok(cart_uuid)
    }

    pub fn list_parked_carts(
        &self,
        session_uuid: &str,
    ) -> Result<Vec<ParkedCartSummary>, PosError> {
        parse_uuid(session_uuid)?;
        let connection = self.connection()?;
        let mut statement = connection.prepare(
            "SELECT cart_uuid, updated_at_epoch_ms FROM wabi_pos_parked_carts
             WHERE session_uuid = ?1 AND is_active = 1
             ORDER BY updated_at_epoch_ms DESC LIMIT 100",
        )?;
        let rows = statement.query_map([session_uuid], |row| {
            Ok(ParkedCartSummary {
                cart_uuid: row.get(0)?,
                updated_at_epoch_ms: row.get(1)?,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(PosError::from)
    }

    pub fn recall_parked_cart(
        &self,
        session_uuid: &str,
        cart_uuid: &str,
    ) -> Result<serde_json::Value, PosError> {
        parse_uuid(session_uuid)?;
        parse_uuid(cart_uuid)?;
        let connection = self.connection()?;
        let payload: String = connection
            .query_row(
                "SELECT cart_json FROM wabi_pos_parked_carts
                 WHERE session_uuid = ?1 AND cart_uuid = ?2 AND is_active = 1",
                params![session_uuid, cart_uuid],
                |row| row.get(0),
            )
            .optional()?
            .ok_or(PosError::NotFound)?;
        serde_json::from_str(&payload).map_err(|_| PosError::IntegrityViolation)
    }

    pub fn discard_parked_cart(
        &self,
        session_uuid: &str,
        cart_uuid: &str,
    ) -> Result<(), PosError> {
        parse_uuid(session_uuid)?;
        parse_uuid(cart_uuid)?;
        let connection = self.connection()?;
        let changed = connection.execute(
            "UPDATE wabi_pos_parked_carts SET is_active = 0, updated_at_epoch_ms = ?1
             WHERE session_uuid = ?2 AND cart_uuid = ?3 AND is_active = 1",
            params![now_epoch_ms(), session_uuid, cart_uuid],
        )?;
        if changed != 1 {
            return Err(PosError::NotFound);
        }
        Ok(())
    }

    pub fn create_invoice(
        &self,
        request: CreatePosInvoiceRequest,
        actor_user_uuid: &str,
    ) -> Result<PosInvoiceCreated, PosError> {
        parse_uuid(&request.session_uuid)?;
        parse_uuid(actor_user_uuid)?;
        if let Some(client_uuid) = &request.client_uuid {
            parse_uuid(client_uuid)?;
        }
        if let Some(appointment_uuid) = &request.appointment_uuid {
            parse_uuid(appointment_uuid)?;
        }
        if request.lines.is_empty()
            || request.lines.len() > MAX_INVOICE_LINES
            || request.payments.len() > MAX_PAYMENT_LINES
            || request.header_discount_micros < 0
        {
            return Err(PosError::InvalidInput);
        }
        let calculations = Self::calculate_invoice_lines(
            &request.lines,
            request.header_discount_micros,
        )?;
        if request.invoice_type.is_proforma() && !request.payments.is_empty() {
            return Err(PosError::InvalidInput);
        }
        if request.invoice_type.is_refund() && request.installment_plan.is_some() {
            return Err(PosError::InvalidInput);
        }

        let mut connection = self.connection_mut()?;
        let transaction =
            connection.transaction_with_behavior(rusqlite::TransactionBehavior::Exclusive)?;
        let mut session = self.load_session(&transaction, &request.session_uuid)?;
        self.verify_session_mac(&session)?;
        if session.close_epoch_ms.is_some() {
            return Err(PosError::InvalidState);
        }
        let (seller_name, tax_registration_number, currency_code): (String, String, String) =
            transaction
                .query_row(
                    "SELECT seller_name, tax_registration_number, currency_code
                     FROM wabi_pos_fiscal_config WHERE singleton_id = 1",
                    [],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                )
                .optional()?
                .ok_or(PosError::FiscalKeyUnavailable)?;

        let public_key = self.signer.public_key_sec1()?;
        let verifying_key = parse_public_key(&public_key)?;
        let fingerprint = hex::encode(Sha256::digest(&public_key));
        transaction.execute(
            "INSERT OR IGNORE INTO wabi_fiscal_public_keys (
                public_key_fingerprint, public_key_sec1,
                registered_at_epoch_ms, registered_by_user_uuid
             ) VALUES (?1, ?2, ?3, ?4)",
            params![fingerprint, public_key, now_epoch_ms(), actor_user_uuid],
        )?;
        let stored_public_key: Vec<u8> = transaction.query_row(
            "SELECT public_key_sec1 FROM wabi_fiscal_public_keys
             WHERE public_key_fingerprint = ?1",
            [&fingerprint],
            |row| row.get(0),
        )?;
        if stored_public_key != public_key {
            return Err(PosError::IntegrityViolation);
        }

        let sequence: i64 = transaction.query_row(
            "SELECT COALESCE(MAX(monotonic_sequence_number), 0) + 1
             FROM wabi_invoices",
            [],
            |row| row.get(0),
        )?;
        let previous_hash: Option<Vec<u8>> = transaction
            .query_row(
                "SELECT fiscal_hash FROM wabi_invoices
                 ORDER BY monotonic_sequence_number DESC LIMIT 1",
                [],
                |row| row.get(0),
            )
            .optional()?;
        let previous_hash: [u8; 32] = match previous_hash {
            Some(bytes) => bytes
                .try_into()
                .map_err(|_| PosError::IntegrityViolation)?,
            None => Sha256::digest(GENESIS_BLOCK).into(),
        };
        let invoice_uuid = Uuid::new_v4().to_string();
        let invoice_number_formatted = format!("WABI-{sequence:012}");
        let created_at_epoch_ms = now_epoch_ms();
        let gross_subtotal = calculations.gross_subtotal_micros;
        let total_discount = calculations.total_discount_micros;
        let net_taxable = calculations.net_taxable_micros;
        let total_tax = calculations.total_tax_micros;
        let grand_total = calculations.grand_total_micros;

        let mut persisted_lines = Vec::with_capacity(request.lines.len());
        for (index, (input, calculation)) in request
            .lines
            .iter()
            .cloned()
            .zip(calculations.lines.iter().cloned())
            .enumerate()
        {
            validate_invoice_line(&input)?;
            let line_uuid = Uuid::new_v4().to_string();
            let mut batch_allocations = Vec::new();
            let mut cogs = 0_i128;
            if input.item_nature == InvoiceLineNature::RetailProduct
                && !request.invoice_type.is_proforma()
                && !request.invoice_type.is_refund()
            {
                let product_uuid = input
                    .reference_item_uuid
                    .as_deref()
                    .ok_or(PosError::InvalidInput)?;
                let warehouse_uuid = input
                    .warehouse_uuid
                    .as_deref()
                    .ok_or(PosError::InvalidInput)?;
                parse_uuid(product_uuid)?;
                parse_uuid(warehouse_uuid)?;
                let allocations = self.inventory.deduct_product_allocations_tx(
                    &transaction,
                    product_uuid,
                    Some(warehouse_uuid),
                    input.quantity_micros,
                    "sale_deduction",
                    Some(&invoice_uuid),
                    actor_user_uuid,
                    created_at_epoch_ms,
                )?;
                for (batch_uuid, quantity_micros) in allocations {
                    let acquisition_cost: i64 = transaction.query_row(
                        "SELECT unit_acquisition_cost_micros
                         FROM wabi_inventory_batches WHERE batch_uuid = ?1",
                        [&batch_uuid],
                        |row| row.get(0),
                    )?;
                    let batch_cogs = i128::from(quantity_micros)
                        .checked_mul(i128::from(acquisition_cost))
                        .ok_or(PosError::InvalidInput)?
                        / i128::from(INVENTORY_SCALE);
                    let batch_cogs =
                        i64::try_from(batch_cogs).map_err(|_| PosError::InvalidInput)?;
                    cogs = cogs
                        .checked_add(i128::from(batch_cogs))
                        .ok_or(PosError::InvalidInput)?;
                    batch_allocations.push((batch_uuid, quantity_micros, batch_cogs));
                }
            }
            let depleted_batch_uuid = batch_allocations
                .first()
                .map(|(batch_uuid, _, _)| batch_uuid.clone());
            persisted_lines.push(PersistedLine {
                line_uuid,
                line_index: u32::try_from(index).map_err(|_| PosError::InvalidInput)?,
                input,
                calculation,
                depleted_batch_uuid,
                batch_allocations,
                historical_cogs_micros: i64::try_from(cogs)
                    .map_err(|_| PosError::InvalidInput)?,
            });
        }

        let mut insurer_receivable_micros = 0_i128;
        for line in &persisted_lines {
            if let Some(insurance) = &line.input.insurance {
                let adjudication = calculate_insurance_copay(
                    line.calculation.net_micros,
                    insurance.deductible_remaining_micros,
                    insurance.coinsurance_rate_micros,
                    insurance.coverage_ceiling_micros,
                )?;
                insurer_receivable_micros = insurer_receivable_micros
                    .checked_add(i128::from(adjudication.insurer_receivable_micros))
                    .ok_or(PosError::InvalidInput)?;
            }
        }
        let insurer_receivable_micros = i64::try_from(insurer_receivable_micros)
            .map_err(|_| PosError::InvalidInput)?;
        if insurer_receivable_micros > grand_total {
            return Err(PosError::IntegrityViolation);
        }
        let patient_copay_micros = grand_total
            .checked_sub(insurer_receivable_micros)
            .ok_or(PosError::IntegrityViolation)?;

        let mut persisted_payments = Vec::with_capacity(request.payments.len());
        let mut paid_total = 0_i128;
        let mut insurance_claim_total = 0_i128;
        let mut patient_tender_total = 0_i128;
        let mut session_cash_delta = 0_i128;
        for input in request.payments.iter().cloned() {
            validate_payment(&input, request.invoice_type)?;
            let direction = if input.tender_type == TenderType::InsuranceClaim {
                "claim"
            } else if request.invoice_type.is_refund() {
                "refund"
            } else {
                "incoming"
            };
            if direction == "claim" {
                insurance_claim_total = insurance_claim_total
                    .checked_add(i128::from(input.amount_in_base_currency_micros))
                    .ok_or(PosError::InvalidInput)?;
            } else {
                paid_total = paid_total
                    .checked_add(i128::from(input.amount_in_base_currency_micros))
                    .ok_or(PosError::InvalidInput)?;
                if direction == "incoming" {
                    patient_tender_total = patient_tender_total
                        .checked_add(i128::from(input.amount_in_base_currency_micros))
                        .ok_or(PosError::InvalidInput)?;
                }
                if input.tender_type == TenderType::Cash {
                    let cash = i128::from(input.amount_in_base_currency_micros);
                    session_cash_delta = session_cash_delta
                        .checked_add(if direction == "refund" { -cash } else { cash })
                        .ok_or(PosError::InvalidInput)?;
                }
            }
            let payment_uuid = Uuid::new_v4().to_string();
            let timestamp_epoch_ms = now_epoch_ms();
            let mac_payload = PaymentMacPayload {
                payment_uuid: &payment_uuid,
                invoice_uuid: &invoice_uuid,
                session_uuid: &request.session_uuid,
                tender_type: input.tender_type,
                direction,
                amount_micros: input.amount_in_base_currency_micros,
                cash_change_micros: input.cash_change_micros,
                foreign_currency_code: &input.foreign_currency_code,
                foreign_amount_micros: input.foreign_amount_micros,
                exchange_rate_micros: input.exchange_rate_micros,
                external_terminal_rrn: &input.external_terminal_rrn,
                timestamp_epoch_ms,
            };
            let bytes = serde_json::to_vec(&mac_payload).map_err(|_| PosError::InvalidInput)?;
            let payment_mac = *blake3::keyed_hash(&**self.integrity_key, &bytes).as_bytes();
            persisted_payments.push(PersistedPayment {
                payment_uuid,
                input,
                direction,
                timestamp_epoch_ms,
                payment_mac,
            });
        }
        let paid_total = i64::try_from(paid_total).map_err(|_| PosError::InvalidInput)?;
        let balance_due_micros = grand_total
            .checked_sub(paid_total)
            .ok_or(PosError::InvalidInput)?;
        if paid_total > grand_total
            || insurance_claim_total > i128::from(insurer_receivable_micros)
            || patient_tender_total > i128::from(patient_copay_micros)
            || (insurance_claim_total > 0 && insurer_receivable_micros == 0)
            || (request.invoice_type.is_refund() && insurer_receivable_micros != 0)
        {
            return Err(PosError::InvalidInput);
        }
        if request.invoice_type.is_proforma()
            && (paid_total != 0 || request.installment_plan.is_some())
        {
            return Err(PosError::InvalidInput);
        }
        if request.installment_plan.is_some()
            && (request.client_uuid.is_none()
                || insurer_receivable_micros > 0
                || balance_due_micros == 0)
        {
            return Err(PosError::InvalidInput);
        }

        let session_cash_delta =
            i64::try_from(session_cash_delta).map_err(|_| PosError::InvalidInput)?;
        let expected_cash = i128::from(session.expected_cash_micros)
            .checked_add(i128::from(session_cash_delta))
            .ok_or(PosError::InvalidInput)?;
        if expected_cash < 0 || expected_cash > i128::from(i64::MAX) {
            return Err(PosError::InvalidInput);
        }
        session.expected_cash_micros =
            i64::try_from(expected_cash).map_err(|_| PosError::InvalidInput)?;

        let no_party_uuid = None;
        let mut parties = Vec::new();
        if insurer_receivable_micros > 0 {
            parties.push(CanonicalParty {
                party_index: 0,
                party_kind: "insurer",
                party_uuid: &no_party_uuid,
                responsibility_micros: insurer_receivable_micros,
            });
        }
        let patient_party_index = u32::try_from(parties.len()).map_err(|_| PosError::InvalidInput)?;
        parties.push(CanonicalParty {
            party_index: patient_party_index,
            party_kind: if request.client_uuid.is_some() {
                "client"
            } else {
                "third_party"
            },
            party_uuid: &request.client_uuid,
            responsibility_micros: patient_copay_micros,
        });
        let canonical_lines = persisted_lines
            .iter()
            .map(|line| CanonicalInvoiceLine {
                line_uuid: &line.line_uuid,
                line_index: line.line_index,
                item_nature: line.input.item_nature,
                reference_item_uuid: &line.input.reference_item_uuid,
                warehouse_uuid: &line.input.warehouse_uuid,
                depleted_batch_uuid: &line.depleted_batch_uuid,
                description: &line.input.description,
                primary_staff_uuid: &line.input.primary_staff_uuid,
                assistant_staff_uuid: &line.input.assistant_staff_uuid,
                staff_split_ratio_micros: line.input.staff_split_ratio_micros,
                quantity_micros: line.input.quantity_micros,
                unit_price_micros: line.input.unit_price_micros,
                gross_micros: line.calculation.gross_micros,
                line_discount_micros: line.input.line_discount_micros,
                allocated_header_discount_micros: line
                    .calculation
                    .allocated_header_discount_micros,
                tax_rate_micros: line.input.tax_rate_micros,
                tax_amount_micros: line.calculation.tax_micros,
                line_net_total_micros: line.calculation.net_micros,
                historical_cogs_micros: line.historical_cogs_micros,
                batches: line
                    .batch_allocations
                    .iter()
                    .map(|(batch_uuid, quantity, cogs)| CanonicalBatchAllocation {
                        batch_uuid,
                        quantity_micros: *quantity,
                        historical_cogs_micros: *cogs,
                    })
                    .collect(),
            })
            .collect();
        let canonical_payments = persisted_payments
            .iter()
            .map(|payment| CanonicalPayment {
                payment_uuid: &payment.payment_uuid,
                tender_type: payment.input.tender_type,
                direction: payment.direction,
                amount_in_base_currency_micros: payment.input.amount_in_base_currency_micros,
                cash_change_micros: payment.input.cash_change_micros,
                foreign_currency_code: &payment.input.foreign_currency_code,
                foreign_amount_micros: payment.input.foreign_amount_micros,
                exchange_rate_micros: payment.input.exchange_rate_micros,
                external_terminal_rrn: &payment.input.external_terminal_rrn,
                timestamp_epoch_ms: payment.timestamp_epoch_ms,
            })
            .collect();
        let canonical = CanonicalInvoice {
            monotonic_sequence_number: sequence,
            invoice_number_formatted: &invoice_number_formatted,
            invoice_type: request.invoice_type,
            currency_code: &currency_code,
            seller_name: &seller_name,
            tax_registration_number: &tax_registration_number,
            client_uuid: &request.client_uuid,
            appointment_uuid: &request.appointment_uuid,
            session_uuid: &request.session_uuid,
            gross_subtotal_micros: gross_subtotal,
            total_discount_micros: total_discount,
            net_taxable_micros: net_taxable,
            total_tax_micros: total_tax,
            grand_total_micros: grand_total,
            amount_paid_micros: paid_total,
            balance_due_micros,
            previous_invoice_hash: &previous_hash,
            created_at_epoch_ms,
            lines: canonical_lines,
            payments: canonical_payments,
            parties: parties.clone(),
        };
        let canonical_payload =
            serde_json::to_vec(&canonical).map_err(|_| PosError::InvalidInput)?;
        let mut hasher = Sha256::new();
        hasher.update(&canonical_payload);
        hasher.update(previous_hash);
        let fiscal_hash: [u8; 32] = hasher.finalize().into();
        let signature = self.signer.sign_digest(&fiscal_hash)?;
        verify_signature(&verifying_key, &fiscal_hash, &signature)?;
        let timestamp = Self::iso8601(created_at_epoch_ms)?;
        let tlv_qr_base64 = encode_fiscal_tlv(
            &seller_name,
            &tax_registration_number,
            &timestamp,
            grand_total,
            total_tax,
            &fiscal_hash,
            &signature,
            &public_key,
        )?;

        transaction.execute(
            "INSERT INTO wabi_invoices (
                invoice_uuid, monotonic_sequence_number, invoice_number_formatted,
                invoice_type, currency_code, seller_name, tax_registration_number,
                client_uuid, appointment_uuid, session_uuid,
                gross_subtotal_micros, total_discount_micros, net_taxable_micros,
                total_tax_micros, grand_total_micros, amount_paid_micros,
                balance_due_micros, previous_invoice_hash, fiscal_hash,
                canonical_payload, ecdsa_cryptographic_stamp, public_key_fingerprint,
                tlv_qr_base64, created_at_epoch_ms
             ) VALUES (
                ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14,
                ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23, ?24
             )",
            params![
                invoice_uuid,
                sequence,
                invoice_number_formatted,
                request.invoice_type.as_db(),
                currency_code,
                seller_name,
                tax_registration_number,
                request.client_uuid,
                request.appointment_uuid,
                request.session_uuid,
                gross_subtotal,
                total_discount,
                net_taxable,
                total_tax,
                grand_total,
                paid_total,
                balance_due_micros,
                previous_hash.as_slice(),
                fiscal_hash.as_slice(),
                canonical_payload,
                signature,
                fingerprint,
                tlv_qr_base64,
                created_at_epoch_ms
            ],
        )?;
        for line in &persisted_lines {
            transaction.execute(
                "INSERT INTO wabi_invoice_lines (
                    line_uuid, invoice_uuid, line_index, item_nature,
                    reference_item_uuid, warehouse_uuid, depleted_batch_uuid,
                    primary_staff_uuid, assistant_staff_uuid, staff_split_ratio_micros,
                    quantity_micros, unit_price_micros, line_discount_micros,
                    allocated_header_discount_micros, tax_rate_micros,
                    tax_amount_micros, line_net_total_micros, historical_cogs_micros
                 ) VALUES (
                    ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10,
                    ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18
                 )",
                params![
                    line.line_uuid,
                    invoice_uuid,
                    line.line_index,
                    line.input.item_nature.as_db(),
                    line.input.reference_item_uuid,
                    line.input.warehouse_uuid,
                    line.depleted_batch_uuid,
                    line.input.primary_staff_uuid,
                    line.input.assistant_staff_uuid,
                    line.input.staff_split_ratio_micros,
                    line.input.quantity_micros,
                    line.input.unit_price_micros,
                    line.input.line_discount_micros,
                    line.calculation.allocated_header_discount_micros,
                    line.input.tax_rate_micros,
                    line.calculation.tax_micros,
                    line.calculation.net_micros,
                    line.historical_cogs_micros
                ],
            )?;
            for (batch_uuid, quantity_micros, historical_cogs_micros) in &line.batch_allocations {
                transaction.execute(
                    "INSERT INTO wabi_invoice_line_batches (
                        line_uuid, batch_uuid, quantity_micros, historical_cogs_micros
                     ) VALUES (?1, ?2, ?3, ?4)",
                    params![
                        line.line_uuid,
                        batch_uuid,
                        quantity_micros,
                        historical_cogs_micros
                    ],
                )?;
            }
        }
        for party in &parties {
            transaction.execute(
                "INSERT INTO wabi_invoice_parties (
                    invoice_uuid, party_index, party_kind, party_uuid, responsibility_micros
                 ) VALUES (?1, ?2, ?3, ?4, ?5)",
                params![
                    invoice_uuid,
                    party.party_index,
                    party.party_kind,
                    party.party_uuid,
                    party.responsibility_micros
                ],
            )?;
        }
        for payment in &persisted_payments {
            transaction.execute(
                "INSERT INTO wabi_payments (
                    payment_uuid, invoice_uuid, session_uuid, tender_type, payment_direction,
                    amount_in_base_currency_micros, cash_change_micros, foreign_currency_code,
                    foreign_amount_micros, exchange_rate_micros, external_terminal_rrn,
                    timestamp_epoch_ms, payment_mac
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
                params![
                    payment.payment_uuid,
                    invoice_uuid,
                    request.session_uuid,
                    payment.input.tender_type.as_db(),
                    payment.direction,
                    payment.input.amount_in_base_currency_micros,
                    payment.input.cash_change_micros,
                    payment.input.foreign_currency_code,
                    payment.input.foreign_amount_micros,
                    payment.input.exchange_rate_micros,
                    payment.input.external_terminal_rrn,
                    payment.timestamp_epoch_ms,
                    payment.payment_mac.as_slice()
                ],
            )?;
        }
        if let Some(plan) = &request.installment_plan {
            let schedule = build_equal_payment_schedule(
                balance_due_micros,
                plan.period_count,
                plan.periodic_rate_micros,
                plan.first_due_epoch_ms,
                plan.interval_days,
            )?;
            let client_uuid = request.client_uuid.as_deref().ok_or(PosError::InvalidInput)?;
            for line in schedule {
                transaction.execute(
                    "INSERT INTO wabi_installment_schedules (
                        schedule_uuid, invoice_uuid, client_uuid, installment_number,
                        due_epoch_ms, principal_micros, markup_fee_micros
                     ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                    params![
                        Uuid::new_v4().to_string(),
                        invoice_uuid,
                        client_uuid,
                        line.installment_number,
                        line.due_epoch_ms,
                        line.principal_micros,
                        line.markup_fee_micros
                    ],
                )?;
            }
        }
        let new_session_mac = self.calculate_session_mac(&session)?;
        transaction.execute(
            "UPDATE wabi_pos_sessions SET expected_cash_micros = ?1, session_mac = ?2
             WHERE session_uuid = ?3 AND close_epoch_ms IS NULL",
            params![
                session.expected_cash_micros,
                new_session_mac.as_slice(),
                request.session_uuid
            ],
        )?;
        if transaction.changes() != 1 {
            return Err(PosError::InvalidState);
        }
        transaction.commit()?;

        Ok(PosInvoiceCreated {
            invoice_uuid,
            invoice_number_formatted,
            invoice_type: request.invoice_type,
            gross_subtotal_micros: gross_subtotal,
            total_discount_micros: total_discount,
            net_taxable_micros: net_taxable,
            total_tax_micros: total_tax,
            grand_total_micros: grand_total,
            amount_paid_micros: paid_total,
            balance_due_micros,
            insurer_receivable_micros,
            patient_copay_micros,
            tlv_qr_base64,
            line_items: persisted_lines
                .into_iter()
                .map(|line| PosInvoiceLineSummary {
                    line_uuid: line.line_uuid,
                    line_index: line.line_index,
                    item_nature: line.input.item_nature,
                    reference_item_uuid: line.input.reference_item_uuid,
                    description: line.input.description,
                    quantity_micros: line.input.quantity_micros,
                    unit_price_micros: line.input.unit_price_micros,
                    line_discount_micros: line.input.line_discount_micros,
                    allocated_header_discount_micros: line
                        .calculation
                        .allocated_header_discount_micros,
                    tax_rate_micros: line.input.tax_rate_micros,
                    tax_amount_micros: line.calculation.tax_micros,
                    line_net_total_micros: line.calculation.net_micros,
                    historical_cogs_micros: line.historical_cogs_micros,
                })
                .collect(),
        })
    }

    pub fn verify_invoice_chain(&self) -> Result<(), PosError> {
        let connection = self.connection()?;
        let mut statement = connection.prepare(
            "SELECT monotonic_sequence_number, previous_invoice_hash, fiscal_hash,
                    canonical_payload, ecdsa_cryptographic_stamp,
                    public_key_fingerprint
             FROM wabi_invoices ORDER BY monotonic_sequence_number",
        )?;
        let rows = statement
            .query_map([], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, Vec<u8>>(1)?,
                    row.get::<_, Vec<u8>>(2)?,
                    row.get::<_, Vec<u8>>(3)?,
                    row.get::<_, Vec<u8>>(4)?,
                    row.get::<_, String>(5)?,
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        drop(statement);
        let mut previous_hash: [u8; 32] = Sha256::digest(GENESIS_BLOCK).into();
        let mut expected_sequence = 1_i64;
        for (sequence, previous, fiscal_hash, payload, signature, fingerprint) in rows {
            if sequence != expected_sequence
                || previous.as_slice() != previous_hash.as_slice()
            {
                return Err(PosError::IntegrityViolation);
            }
            let fiscal_hash: [u8; 32] = fiscal_hash
                .try_into()
                .map_err(|_| PosError::IntegrityViolation)?;
            let mut hasher = Sha256::new();
            hasher.update(payload);
            hasher.update(previous_hash);
            let calculated: [u8; 32] = hasher.finalize().into();
            if calculated != fiscal_hash {
                return Err(PosError::IntegrityViolation);
            }
            let public_key: Vec<u8> = connection.query_row(
                "SELECT public_key_sec1 FROM wabi_fiscal_public_keys
                 WHERE public_key_fingerprint = ?1",
                [&fingerprint],
                |row| row.get(0),
            )?;
            let verifying_key = parse_public_key(&public_key)?;
            verify_signature(&verifying_key, &fiscal_hash, &signature)?;
            previous_hash = fiscal_hash;
            expected_sequence = expected_sequence
                .checked_add(1)
                .ok_or(PosError::IntegrityViolation)?;
        }
        Ok(())
    }

    pub fn print_invoice(
        &self,
        request: PrintInvoiceRequest,
    ) -> Result<InvoicePrintResult, PosError> {
        parse_uuid(&request.invoice_uuid)?;
        self.verify_invoice_chain()?;
        let receipt = self.load_receipt_data(&request.invoice_uuid)?;
        self.verify_payment_macs(&request.invoice_uuid)?;
        let font = load_receipt_font()?;
        let mut bytes = compile_escpos_receipt(&receipt, &font)?;
        let cash_drawer_pulse_dispatched = if receipt.has_cash_transaction {
            let claimed = self.claim_cash_drawer_pulse(&receipt.invoice_uuid)?;
            if claimed {
                bytes.extend_from_slice(&CASH_DRAWER_PULSE);
            }
            claimed
        } else {
            false
        };
        send_to_printer(&request.transport, &bytes)?;
        Ok(InvoicePrintResult {
            printed: true,
            cash_drawer_pulse_dispatched,
        })
    }

    fn load_receipt_data(&self, invoice_uuid: &str) -> Result<ReceiptData, PosError> {
        let connection = self.connection()?;
        let row: (
            String,
            String,
            String,
            String,
            String,
            String,
            i64,
            i64,
            i64,
            i64,
            i64,
            i64,
            String,
        ) = connection.query_row(
            "SELECT invoice_number_formatted, invoice_type, currency_code,
                    seller_name, tax_registration_number, tlv_qr_base64,
                    gross_subtotal_micros, total_discount_micros, net_taxable_micros,
                    total_tax_micros, grand_total_micros, created_at_epoch_ms,
                    ecdsa_cryptographic_stamp
             FROM wabi_invoices WHERE invoice_uuid = ?1",
            [invoice_uuid],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                    row.get(6)?,
                    row.get(7)?,
                    row.get(8)?,
                    row.get(9)?,
                    row.get(10)?,
                    row.get(11)?,
                    hex::encode(row.get::<_, Vec<u8>>(12)?),
                ))
            },
        ).optional()?.ok_or(PosError::NotFound)?;
        let mut line_statement = connection.prepare(
            "SELECT description, quantity_micros, unit_price_micros,
                    line_discount_micros, tax_amount_micros, line_net_total_micros
             FROM wabi_invoice_lines WHERE invoice_uuid = ?1 ORDER BY line_index",
        )?;
        let lines = line_statement
            .query_map([invoice_uuid], |row| {
                Ok(ReceiptLine {
                    description: row.get(0)?,
                    quantity_micros: row.get(1)?,
                    unit_price_micros: row.get(2)?,
                    discount_micros: row.get(3)?,
                    tax_micros: row.get(4)?,
                    net_micros: row.get(5)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        let has_cash_transaction: bool = connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM wabi_payments
             WHERE invoice_uuid = ?1 AND tender_type = 'cash'
               AND payment_direction IN ('incoming', 'refund'))",
            [invoice_uuid],
            |row| row.get(0),
        )?;
        Ok(ReceiptData {
            invoice_uuid: invoice_uuid.to_owned(),
            invoice_number: row.0,
            invoice_type: row.1,
            currency_code: row.2,
            seller_name: row.3,
            tax_registration_number: row.4,
            tlv_qr_base64: row.5,
            gross_subtotal_micros: row.6,
            total_discount_micros: row.7,
            net_taxable_micros: row.8,
            tax_micros: row.9,
            grand_total_micros: row.10,
            created_at_epoch_ms: row.11,
            signature_fingerprint: row.12,
            lines,
            has_cash_transaction,
        })
    }

    fn verify_payment_macs(&self, invoice_uuid: &str) -> Result<(), PosError> {
        let connection = self.connection()?;
        self.verify_payment_macs_tx(&connection, invoice_uuid)
    }

    fn verify_payment_macs_tx(
        &self,
        connection: &Connection,
        invoice_uuid: &str,
    ) -> Result<(), PosError> {
        let mut statement = connection.prepare(
            "SELECT payment_uuid, session_uuid, tender_type, payment_direction,
                    amount_in_base_currency_micros, cash_change_micros,
                    foreign_currency_code, foreign_amount_micros, exchange_rate_micros,
                    external_terminal_rrn, timestamp_epoch_ms, payment_mac
             FROM wabi_payments WHERE invoice_uuid = ?1 ORDER BY rowid",
        )?;
        let rows = statement
            .query_map([invoice_uuid], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, i64>(4)?,
                    row.get::<_, i64>(5)?,
                    row.get::<_, Option<String>>(6)?,
                    row.get::<_, Option<i64>>(7)?,
                    row.get::<_, Option<i64>>(8)?,
                    row.get::<_, Option<String>>(9)?,
                    row.get::<_, i64>(10)?,
                    row.get::<_, Vec<u8>>(11)?,
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        drop(statement);
        for (
            payment_uuid,
            session_uuid,
            tender_type,
            direction,
            amount,
            cash_change,
            foreign_currency,
            foreign_amount,
            exchange_rate,
            rrn,
            timestamp,
            actual_mac,
        ) in rows
        {
            let tender_type = parse_tender_type(&tender_type)?;
            let payload = serde_json::to_vec(&PaymentMacPayload {
                payment_uuid: &payment_uuid,
                invoice_uuid,
                session_uuid: &session_uuid,
                tender_type,
                direction: &direction,
                amount_micros: amount,
                cash_change_micros: cash_change,
                foreign_currency_code: &foreign_currency,
                foreign_amount_micros: foreign_amount,
                exchange_rate_micros: exchange_rate,
                external_terminal_rrn: &rrn,
                timestamp_epoch_ms: timestamp,
            })
            .map_err(|_| PosError::InvalidInput)?;
            let expected = *blake3::keyed_hash(&**self.integrity_key, &payload).as_bytes();
            let actual: [u8; 32] = actual_mac
                .as_slice()
                .try_into()
                .map_err(|_| PosError::IntegrityViolation)?;
            if !bool::from(expected.ct_eq(&actual)) {
                return Err(PosError::IntegrityViolation);
            }
        }
        Ok(())
    }

    fn claim_cash_drawer_pulse(&self, invoice_uuid: &str) -> Result<bool, PosError> {
        let mut connection = self.connection_mut()?;
        let transaction =
            connection.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        self.verify_payment_macs_tx(&transaction, invoice_uuid)?;
        let session_uuid: String = transaction.query_row(
            "SELECT session_uuid FROM wabi_invoices WHERE invoice_uuid = ?1",
            [invoice_uuid],
            |row| row.get(0),
        )?;
        let session = self.load_session(&transaction, &session_uuid)?;
        self.verify_session_mac(&session)?;
        let cash_exists: bool = transaction.query_row(
            "SELECT EXISTS(SELECT 1 FROM wabi_payments
             WHERE invoice_uuid = ?1 AND tender_type = 'cash'
               AND payment_direction IN ('incoming', 'refund'))",
            [invoice_uuid],
            |row| row.get(0),
        )?;
        if !cash_exists {
            return Err(PosError::InvalidState);
        }
        let already_claimed: bool = transaction.query_row(
            "SELECT EXISTS(SELECT 1 FROM wabi_cash_drawer_pulses WHERE invoice_uuid = ?1)",
            [invoice_uuid],
            |row| row.get(0),
        )?;
        if already_claimed {
            return Ok(false);
        }
        let now = now_epoch_ms();
        let payload = serde_json::to_vec(&(invoice_uuid, &session.register_id, now))
            .map_err(|_| PosError::InvalidInput)?;
        let pulse_mac = *blake3::keyed_hash(&**self.integrity_key, &payload).as_bytes();
        transaction.execute(
            "INSERT INTO wabi_cash_drawer_pulses (
                invoice_uuid, register_id, claimed_at_epoch_ms, pulse_mac
             ) VALUES (?1, ?2, ?3, ?4)",
            params![
                invoice_uuid,
                session.register_id,
                now,
                pulse_mac.as_slice()
            ],
        )?;
        transaction.commit()?;
        Ok(true)
    }

    fn connection(&self) -> Result<std::sync::MutexGuard<'_, Connection>, PosError> {
        self.database
            .connection
            .lock()
            .map_err(|_| PosError::Database)
    }

    fn connection_mut(&self) -> Result<std::sync::MutexGuard<'_, Connection>, PosError> {
        self.connection()
    }

    fn load_session(
        &self,
        connection: &Connection,
        session_uuid: &str,
    ) -> Result<SessionState, PosError> {
        connection
            .query_row(
                "SELECT session_uuid, register_id, opened_by_user_uuid,
                        closed_by_user_uuid, open_epoch_ms, close_epoch_ms,
                        opening_float_micros, expected_cash_micros,
                        declared_blind_cash_micros, variance_micros,
                        denomination_breakdown_json, session_mac
                 FROM wabi_pos_sessions WHERE session_uuid = ?1",
                [session_uuid],
                |row| {
                    Ok(SessionState {
                        session_uuid: row.get(0)?,
                        register_id: row.get(1)?,
                        opened_by: row.get(2)?,
                        closed_by: row.get(3)?,
                        open_epoch_ms: row.get(4)?,
                        close_epoch_ms: row.get(5)?,
                        opening_float_micros: row.get(6)?,
                        expected_cash_micros: row.get(7)?,
                        declared_cash_micros: row.get(8)?,
                        variance_micros: row.get(9)?,
                        denomination_json: row.get(10)?,
                        mac: row.get(11)?,
                    })
                },
            )
            .optional()?
            .ok_or(PosError::NotFound)
    }

    fn calculate_session_mac(&self, session: &SessionState) -> Result<[u8; 32], PosError> {
        let payload = serde_json::to_vec(&SessionMacPayload {
            session_uuid: &session.session_uuid,
            register_id: &session.register_id,
            opened_by: &session.opened_by,
            closed_by: &session.closed_by,
            open_epoch_ms: session.open_epoch_ms,
            close_epoch_ms: session.close_epoch_ms,
            opening_float_micros: session.opening_float_micros,
            expected_cash_micros: session.expected_cash_micros,
            declared_cash_micros: session.declared_cash_micros,
            variance_micros: session.variance_micros,
            denomination_json: &session.denomination_json,
        })
        .map_err(|_| PosError::InvalidInput)?;
        Ok(*blake3::keyed_hash(&**self.integrity_key, &payload).as_bytes())
    }

    fn verify_session_mac(&self, session: &SessionState) -> Result<(), PosError> {
        let expected = self.calculate_session_mac(session)?;
        let actual: [u8; 32] = session
            .mac
            .as_slice()
            .try_into()
            .map_err(|_| PosError::IntegrityViolation)?;
        if bool::from(expected.ct_eq(&actual)) {
            Ok(())
        } else {
            Err(PosError::IntegrityViolation)
        }
    }

    fn calculate_invoice_lines(
        lines: &[PosInvoiceLineInput],
        header_discount_micros: i64,
    ) -> Result<InvoiceCalculation, PosError> {
        if lines.is_empty() || header_discount_micros < 0 {
            return Err(PosError::InvalidInput);
        }
        let mut gross_subtotal = 0_i128;
        let mut line_discount_total = 0_i128;
        let mut net_weights = Vec::with_capacity(lines.len());
        let mut gross_values = Vec::with_capacity(lines.len());
        for line in lines {
            validate_invoice_line(line)?;
            let gross = i128::from(line.quantity_micros)
                .checked_mul(i128::from(line.unit_price_micros))
                .ok_or(PosError::InvalidInput)?
                / i128::from(INVENTORY_SCALE);
            let gross = i64::try_from(gross).map_err(|_| PosError::InvalidInput)?;
            if line.line_discount_micros > gross {
                return Err(PosError::InvalidInput);
            }
            let weight = gross
                .checked_sub(line.line_discount_micros)
                .ok_or(PosError::InvalidInput)?;
            gross_subtotal = gross_subtotal
                .checked_add(i128::from(gross))
                .ok_or(PosError::InvalidInput)?;
            line_discount_total = line_discount_total
                .checked_add(i128::from(line.line_discount_micros))
                .ok_or(PosError::InvalidInput)?;
            gross_values.push(gross);
            net_weights.push(weight);
        }
        let gross_subtotal_micros =
            i64::try_from(gross_subtotal).map_err(|_| PosError::InvalidInput)?;
        let net_before_header = net_weights.iter().try_fold(0_i128, |sum, value| {
            sum.checked_add(i128::from(*value))
        }).ok_or(PosError::InvalidInput)?;
        if i128::from(header_discount_micros) > net_before_header {
            return Err(PosError::InvalidInput);
        }
        let allocations = allocate_largest_remainder(header_discount_micros, &net_weights)?;
        let mut calculated = Vec::with_capacity(lines.len());
        let mut net_total = 0_i128;
        let mut tax_total = 0_i128;
        for (index, line) in lines.iter().enumerate() {
            let net = net_weights[index]
                .checked_sub(allocations[index])
                .ok_or(PosError::IntegrityViolation)?;
            let tax = i128::from(net)
                .checked_mul(i128::from(line.tax_rate_micros))
                .ok_or(PosError::InvalidInput)?
                / i128::from(INVENTORY_SCALE);
            let tax = i64::try_from(tax).map_err(|_| PosError::InvalidInput)?;
            net_total = net_total
                .checked_add(i128::from(net))
                .ok_or(PosError::InvalidInput)?;
            tax_total = tax_total
                .checked_add(i128::from(tax))
                .ok_or(PosError::InvalidInput)?;
            calculated.push(CalculatedLine {
                gross_micros: gross_values[index],
                net_before_header_micros: net_weights[index],
                allocated_header_discount_micros: allocations[index],
                net_micros: net,
                tax_micros: tax,
            });
        }
        let total_discount = line_discount_total
            .checked_add(i128::from(header_discount_micros))
            .ok_or(PosError::InvalidInput)?;
        let net_taxable_micros = i64::try_from(net_total).map_err(|_| PosError::InvalidInput)?;
        let total_tax_micros = i64::try_from(tax_total).map_err(|_| PosError::InvalidInput)?;
        let total_discount_micros =
            i64::try_from(total_discount).map_err(|_| PosError::InvalidInput)?;
        let grand_total_micros = net_taxable_micros
            .checked_add(total_tax_micros)
            .ok_or(PosError::InvalidInput)?;
        Ok(InvoiceCalculation {
            gross_subtotal_micros,
            total_discount_micros,
            net_taxable_micros,
            total_tax_micros,
            grand_total_micros,
            lines: calculated,
        })
    }

    fn validate_invoice_line(line: &PosInvoiceLineInput) -> Result<(), PosError> {
        if line.quantity_micros <= 0
            || line.unit_price_micros < 0
            || line.line_discount_micros < 0
            || !(0..=INVENTORY_SCALE).contains(&line.tax_rate_micros)
            || !(0..=INVENTORY_SCALE).contains(&line.staff_split_ratio_micros)
            || line.description.trim().is_empty()
            || line.description.trim().len() > 240
        {
            return Err(PosError::InvalidInput);
        }
        for value in [
            line.reference_item_uuid.as_deref(),
            line.warehouse_uuid.as_deref(),
            line.primary_staff_uuid.as_deref(),
            line.assistant_staff_uuid.as_deref(),
        ]
        .into_iter()
        .flatten()
        {
            parse_uuid(value)?;
        }
        if line.item_nature == InvoiceLineNature::RetailProduct
            && (line.reference_item_uuid.is_none() || line.warehouse_uuid.is_none())
        {
            return Err(PosError::InvalidInput);
        }
        if let Some(insurance) = &line.insurance {
            if insurance.deductible_remaining_micros < 0
                || insurance.coverage_ceiling_micros < 0
                || !(0..=INVENTORY_SCALE).contains(&insurance.coinsurance_rate_micros)
                || line.item_nature != InvoiceLineNature::ClinicalProcedure
            {
                return Err(PosError::InvalidInput);
            }
        }
        Ok(())
    }

    fn validate_payment(input: &PosPaymentInput, invoice_type: InvoiceType) -> Result<(), PosError> {
        if input.amount_in_base_currency_micros <= 0
            || input.cash_change_micros < 0
            || (input.cash_change_micros > 0
                && (input.tender_type != TenderType::Cash || invoice_type.is_refund()))
            || (invoice_type.is_refund() && input.tender_type == TenderType::InsuranceClaim)
        {
            return Err(PosError::InvalidInput);
        }
        match (
            input.foreign_currency_code.as_deref(),
            input.foreign_amount_micros,
            input.exchange_rate_micros,
        ) {
            (None, None, None) => {}
            (Some(code), Some(foreign), Some(rate))
                if code.len() == 3
                    && code.bytes().all(|byte| byte.is_ascii_uppercase())
                    && foreign > 0
                    && rate > 0 =>
            {
                let converted = i128::from(foreign)
                    .checked_mul(i128::from(rate))
                    .ok_or(PosError::InvalidInput)?
                    / i128::from(INVENTORY_SCALE);
                if converted != i128::from(input.amount_in_base_currency_micros) {
                    return Err(PosError::InvalidInput);
                }
            }
            _ => return Err(PosError::InvalidInput),
        }
        if input
            .external_terminal_rrn
            .as_ref()
            .is_some_and(|rrn| rrn.len() > 120 || rrn.chars().any(char::is_control))
        {
            return Err(PosError::InvalidInput);
        }
        Ok(())
    }

    fn parse_tender_type(value: &str) -> Result<TenderType, PosError> {
        match value {
            "cash" => Ok(TenderType::Cash),
            "emv_card" => Ok(TenderType::EmvCard),
            "instant_transfer" => Ok(TenderType::InstantTransfer),
            "loyalty_redemption" => Ok(TenderType::LoyaltyRedemption),
            "store_credit" => Ok(TenderType::StoreCredit),
            "insurance_claim" => Ok(TenderType::InsuranceClaim),
            "split_installment" => Ok(TenderType::SplitInstallment),
            _ => Err(PosError::IntegrityViolation),
        }
    }

    fn parse_uuid(value: &str) -> Result<(), PosError> {
        Uuid::parse_str(value)
            .map(|_| ())
            .map_err(|_| PosError::InvalidInput)
    }

    fn now_epoch_ms() -> i64 {
        Utc::now().timestamp_millis().max(0)
    }

    fn parse_public_key(bytes: &[u8]) -> Result<VerifyingKey, PosError> {
        if bytes.len() != 65 || bytes.first() != Some(&4) {
            return Err(PosError::FiscalKeyUnavailable);
        }
        VerifyingKey::from_sec1_bytes(bytes).map_err(|_| PosError::FiscalKeyUnavailable)
    }

    fn verify_signature(
        verifying_key: &VerifyingKey,
        digest: &[u8; 32],
        signature_der: &[u8],
    ) -> Result<(), PosError> {
        let signature = Signature::from_der(signature_der).map_err(|_| PosError::IntegrityViolation)?;
        verifying_key
            .verify_prehash(digest, &signature)
            .map_err(|_| PosError::IntegrityViolation)
    }

    fn encode_fiscal_tlv(
        seller_name: &str,
        tax_registration_number: &str,
        timestamp: &str,
        total_micros: i64,
        tax_micros: i64,
        invoice_hash: &[u8; 32],
        signature: &[u8],
        public_key: &[u8],
    ) -> Result<String, PosError> {
        let total_text = Self::format_micros(total_micros);
        let tax_text = Self::format_micros(tax_micros);
        let fields = [
            (1_u8, seller_name.as_bytes()),
            (2, tax_registration_number.as_bytes()),
            (3, timestamp.as_bytes()),
            (4, total_text.as_bytes()),
            (5, tax_text.as_bytes()),
            (6, invoice_hash.as_slice()),
            (7, signature),
            (8, public_key),
        ];
        let mut tlv = Vec::new();
        for (tag, value) in fields {
            let length = u8::try_from(value.len()).map_err(|_| PosError::InvalidInput)?;
            tlv.extend_from_slice(&[tag, length]);
            tlv.extend_from_slice(value);
        }
        Ok(STANDARD.encode(tlv))
    }

    fn iso8601(epoch_ms: i64) -> Result<String, PosError> {
        DateTime::<Utc>::from_timestamp_millis(epoch_ms)
            .map(|time| time.to_rfc3339_opts(chrono::SecondsFormat::Millis, true))
            .ok_or(PosError::InvalidInput)
    }

    fn format_micros(value: i64) -> String {
        let negative = value < 0;
        let magnitude = i128::from(value).abs();
        let whole = magnitude / i128::from(INVENTORY_SCALE);
        let fraction = magnitude % i128::from(INVENTORY_SCALE);
        let sign = if negative { "-" } else { "" };
        format!("{sign}{whole}.{fraction:06}")
    }

    fn compile_escpos_receipt(
        receipt: &ReceiptData,
        font_data: &[u8],
    ) -> Result<Vec<u8>, PosError> {
        let mut output = vec![0x1b, b'@'];
        let timestamp = Self::iso8601(receipt.created_at_epoch_ms)?;
        let label = match receipt.invoice_type.as_str() {
            "standard_tax" => "Tax invoice",
            "simplified_receipt" => "Receipt",
            "credit_note_return" => "Credit note",
            "debit_note" => "Debit note",
            "proforma_treatment_plan" => "Treatment plan",
            _ => return Err(PosError::IntegrityViolation),
        };
        let mut lines = vec![
            receipt.seller_name.clone(),
            format!("Tax ID: {}", receipt.tax_registration_number),
            format!("{label}  {}", receipt.invoice_number),
            timestamp,
            "--------------------------------".to_owned(),
        ];
        for line in &receipt.lines {
            lines.push(line.description.clone());
            lines.push(format!(
                "{} x {}  disc {}  tax {}",
                Self::format_micros(line.quantity_micros),
                Self::format_micros(line.unit_price_micros),
                Self::format_micros(line.discount_micros),
                Self::format_micros(line.tax_micros),
            ));
            lines.push(format!(
                "Line total: {} {}",
                receipt.currency_code,
                Self::format_micros(line.net_micros)
            ));
        }

        lines.extend([
            "--------------------------------".to_owned(),
            format!("Gross: {}", Self::format_micros(receipt.gross_subtotal_micros)),
            format!("Discount: {}", Self::format_micros(receipt.total_discount_micros)),
            format!("Taxable: {}", Self::format_micros(receipt.net_taxable_micros)),
            format!("Tax: {}", Self::format_micros(receipt.tax_micros)),
            format!(
                "TOTAL {} {}",
                receipt.currency_code,
                Self::format_micros(receipt.grand_total_micros)
            ),
            format!("Fiscal signature: {}", receipt.signature_fingerprint),
        ]);
        for text in lines {
            let (width, height, grayscale) = Self::rasterize_text(&text, font_data)?;
            output.extend_from_slice(&Self::raster_image_command(width, height, &grayscale)?);
            output.extend_from_slice(&[0x0a]);
        }
        output.extend_from_slice(&Self::native_qr_command(receipt.tlv_qr_base64.as_bytes())?);
        output.extend_from_slice(&[0x1b, b'd', 3]);
        output.extend_from_slice(&[0x1d, b'V', 0x00]);
        Ok(output)
    }

    fn rasterize_text(text: &str, font_data: &[u8]) -> Result<(usize, usize, Vec<u8>), PosError> {
        let face = Face::from_slice(font_data, 0).ok_or(PosError::Peripheral)?;
        let font = Font::from_bytes(font_data, FontSettings::default())
            .map_err(|_| PosError::Peripheral)?;
        const FONT_SIZE: f32 = 26.0;
        const HEIGHT: usize = 44;
        const BASELINE: i32 = 34;
        let mut canvas = vec![255_u8; RECEIPT_WIDTH_PIXELS * HEIGHT];
        let mut buffer = UnicodeBuffer::new();
        buffer.push_str(text);
        buffer.guess_segment_properties();
        let glyph_buffer = shape(&face, &[], buffer);
        let infos = glyph_buffer.glyph_infos();
        let positions = glyph_buffer.glyph_positions();
        let scale = FONT_SIZE / face.units_per_em().max(1) as f32;
        let mut pen_x = 5.0_f32;
        for (info, position) in infos.iter().zip(positions.iter()) {
            let glyph_id = u16::try_from(info.glyph_id).map_err(|_| PosError::Peripheral)?;
            let (metrics, bitmap) = font.rasterize_indexed(glyph_id, FONT_SIZE);
            let origin_x = pen_x + position.x_offset as f32 * scale;
            let origin_y = BASELINE - (position.y_offset as f32 * scale).round() as i32;
            let left = origin_x.round() as i32 + metrics.xmin;
            let top = origin_y - metrics.ymin - metrics.height as i32;
            for glyph_y in 0..metrics.height {
                for glyph_x in 0..metrics.width {
                    let destination_x = left + glyph_x as i32;
                    let destination_y = top + glyph_y as i32;
                    if destination_x < 0
                        || destination_x >= RECEIPT_WIDTH_PIXELS as i32
                        || destination_y < 0
                        || destination_y >= HEIGHT as i32
                    {
                        continue;
                    }
                    let alpha = bitmap[glyph_y * metrics.width + glyph_x];
                    let index = destination_y as usize * RECEIPT_WIDTH_PIXELS
                        + destination_x as usize;
                    canvas[index] = canvas[index].min(255_u8.saturating_sub(alpha));
                }
            }
            pen_x += position.x_advance as f32 * scale;
            if pen_x >= RECEIPT_WIDTH_PIXELS as f32 - 12.0 {
                break;
            }
        }
        Ok((RECEIPT_WIDTH_PIXELS, HEIGHT, canvas))
    }

    pub fn raster_image_command(
        width: usize,
        height: usize,
        grayscale: &[u8],
    ) -> Result<Vec<u8>, PosError> {
        if width == 0
            || height == 0
            || width > 576
            || height > 4096
            || grayscale.len() != width.checked_mul(height).ok_or(PosError::InvalidInput)?
        {
            return Err(PosError::InvalidInput);
        }
        let bytes_per_row = width.div_ceil(8);
        let mut pixels = grayscale.iter().map(|value| f32::from(*value)).collect::<Vec<_>>();
        let mut packed = vec![0_u8; bytes_per_row * height];
        for y in 0..height {
            for x in 0..width {
                let index = y * width + x;
                let old = pixels[index].clamp(0.0, 255.0);
                let new = if old < 128.0 { 0.0 } else { 255.0 };
                let quantization_error = old - new;
                pixels[index] = new;
                if new == 0.0 {
                    packed[y * bytes_per_row + x / 8] |= 0x80 >> (x % 8);
                }
                if x + 1 < width {
                    pixels[index + 1] += quantization_error * (7.0 / 16.0);
                }
                if y + 1 < height {
                    if x > 0 {
                        pixels[index + width - 1] += quantization_error * (3.0 / 16.0);
                    }
                    pixels[index + width] += quantization_error * (5.0 / 16.0);
                    if x + 1 < width {
                        pixels[index + width + 1] += quantization_error * (1.0 / 16.0);
                    }
                }
            }
        }
        let x_bytes = u16::try_from(bytes_per_row).map_err(|_| PosError::InvalidInput)?;
        let y_pixels = u16::try_from(height).map_err(|_| PosError::InvalidInput)?;
        let mut command = vec![
            0x1d,
            b'v',
            b'0',
            0,
            (x_bytes & 0xff) as u8,
            (x_bytes >> 8) as u8,
            (y_pixels & 0xff) as u8,
            (y_pixels >> 8) as u8,
        ];
        command.extend_from_slice(&packed);
        Ok(command)
    }

    fn native_qr_command(data: &[u8]) -> Result<Vec<u8>, PosError> {
        if data.is_empty() || data.len() > u16::MAX as usize - 3 {
            return Err(PosError::InvalidInput);
        }
        let mut command = vec![
            0x1d, b'(', b'k', 4, 0, 49, 65, 50, 0, // model 2
            0x1d, b'(', b'k', 3, 0, 49, 67, 6, // module size
            0x1d, b'(', b'k', 3, 0, 49, 69, 49, // error correction level M
        ];
        let store_length = u16::try_from(data.len() + 3).map_err(|_| PosError::InvalidInput)?;
        command.extend_from_slice(&[
            0x1d,
            b'(',
            b'k',
            (store_length & 0xff) as u8,
            (store_length >> 8) as u8,
            49,
            80,
            48,
        ]);
        command.extend_from_slice(data);
        command.extend_from_slice(&[0x1d, b'(', b'k', 3, 0, 49, 81, 48]);
        Ok(command)
    }

    fn load_receipt_font() -> Result<Vec<u8>, PosError> {
        #[cfg(target_os = "linux")]
        const CANDIDATES: &[&str] = &[
            "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
            "/usr/share/fonts/truetype/noto/NotoSansArabic-Regular.ttf",
            "/usr/share/fonts/truetype/freefont/FreeSans.ttf",
        ];
        #[cfg(target_os = "macos")]
        const CANDIDATES: &[&str] = &[
            "/System/Library/Fonts/Supplemental/Arial Unicode.ttf",
            "/System/Library/Fonts/Supplemental/Arial.ttf",
            "/System/Library/Fonts/Apple Symbols.ttf",
        ];
        #[cfg(target_os = "windows")]
        const CANDIDATES: &[&str] = &[
            "C:\\Windows\\Fonts\\arial.ttf",
            "C:\\Windows\\Fonts\\segoeui.ttf",
        ];
        for candidate in CANDIDATES {
            if let Ok(bytes) = std::fs::read(candidate) {
                if Face::from_slice(&bytes, 0).is_some() {
                    return Ok(bytes);
                }
            }
        }
        Err(PosError::Peripheral)
    }

    fn send_to_printer(transport: &PrinterTransport, bytes: &[u8]) -> Result<(), PosError> {
        match transport {
            PrinterTransport::Tcp { address } => {
                let address = SocketAddr::from_str(address).map_err(|_| PosError::InvalidInput)?;
                if address.port() != 9100 {
                    return Err(PosError::InvalidInput);
                }
                let mut stream = TcpStream::connect_timeout(&address, Duration::from_secs(5))
                    .map_err(|_| PosError::Peripheral)?;
                stream
                    .set_write_timeout(Some(Duration::from_secs(5)))
                    .map_err(|_| PosError::Peripheral)?;
                stream.write_all(bytes).map_err(|_| PosError::Peripheral)?;
                stream.flush().map_err(|_| PosError::Peripheral)
            }
            PrinterTransport::Serial {
                port_name,
                baud_rate,
            } => {
                if port_name.trim().is_empty()
                    || !matches!(*baud_rate, 1200 | 2400 | 4800 | 9600 | 19200 | 38400 | 57600 | 115200)
                {
                    return Err(PosError::InvalidInput);
                }
                let mut port = serialport::new(port_name, *baud_rate)
                    .timeout(Duration::from_secs(5))
                    .open()
                    .map_err(|_| PosError::Peripheral)?;
                port.write_all(bytes).map_err(|_| PosError::Peripheral)?;
                port.flush().map_err(|_| PosError::Peripheral)
            }
            PrinterTransport::Usb {
                vendor_id,
                product_id,
                interface,
                endpoint_out,
            } => {
                if endpoint_out & 0x80 != 0 || endpoint_out & 0x0f == 0 {
                    return Err(PosError::InvalidInput);
                }
                let devices = rusb::devices().map_err(|_| PosError::Peripheral)?;
                for device in devices.iter() {
                    let descriptor = device.device_descriptor().map_err(|_| PosError::Peripheral)?;
                    if descriptor.vendor_id() != *vendor_id || descriptor.product_id() != *product_id {
                        continue;
                    }
                    let mut handle = device.open().map_err(|_| PosError::Peripheral)?;
                    handle
                        .claim_interface(*interface)
                        .map_err(|_| PosError::Peripheral)?;
                    let written = handle
                        .write_bulk(*endpoint_out, bytes, Duration::from_secs(5))
                        .map_err(|_| PosError::Peripheral)?;
                    let release = handle.release_interface(*interface);
                    release.map_err(|_| PosError::Peripheral)?;
                    return if written == bytes.len() {
                        Ok(())
                    } else {
                        Err(PosError::Peripheral)
                    };
                }
                Err(PosError::Peripheral)
            }
        }
    }
}

fn parse_uuid(value: &str) -> Result<(), PosError> {
    PosEngine::parse_uuid(value)
}

fn now_epoch_ms() -> i64 {
    PosEngine::now_epoch_ms()
}

fn parse_public_key(bytes: &[u8]) -> Result<VerifyingKey, PosError> {
    PosEngine::parse_public_key(bytes)
}

fn validate_invoice_line(line: &PosInvoiceLineInput) -> Result<(), PosError> {
    PosEngine::validate_invoice_line(line)
}

fn validate_payment(input: &PosPaymentInput, invoice_type: InvoiceType) -> Result<(), PosError> {
    PosEngine::validate_payment(input, invoice_type)
}

fn parse_tender_type(value: &str) -> Result<TenderType, PosError> {
    PosEngine::parse_tender_type(value)
}

fn verify_signature(
    verifying_key: &VerifyingKey,
    digest: &[u8; 32],
    signature_der: &[u8],
) -> Result<(), PosError> {
    PosEngine::verify_signature(verifying_key, digest, signature_der)
}

fn encode_fiscal_tlv(
    seller_name: &str,
    tax_registration_number: &str,
    timestamp: &str,
    total_micros: i64,
    tax_micros: i64,
    invoice_hash: &[u8; 32],
    signature: &[u8],
    public_key: &[u8],
) -> Result<String, PosError> {
    PosEngine::encode_fiscal_tlv(
        seller_name,
        tax_registration_number,
        timestamp,
        total_micros,
        tax_micros,
        invoice_hash,
        signature,
        public_key,
    )
}

fn compile_escpos_receipt(
    receipt: &ReceiptData,
    font_data: &[u8],
) -> Result<Vec<u8>, PosError> {
    PosEngine::compile_escpos_receipt(receipt, font_data)
}

fn load_receipt_font() -> Result<Vec<u8>, PosError> {
    PosEngine::load_receipt_font()
}

fn send_to_printer(transport: &PrinterTransport, bytes: &[u8]) -> Result<(), PosError> {
    PosEngine::send_to_printer(transport, bytes)
}

pub fn raster_image_command(
    width: usize,
    height: usize,
    grayscale: &[u8],
) -> Result<Vec<u8>, PosError> {
    PosEngine::raster_image_command(width, height, grayscale)
}
