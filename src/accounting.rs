use crate::{
    database::DatabaseState,
    pos::FiscalSigner,
    AppError,
};
use chacha20poly1305::{
    aead::{Aead, Payload},
    KeyInit, XChaCha20Poly1305, XNonce,
};
use chrono::Datelike;
use hkdf::Hkdf;
use image::{imageops::FilterType, Limits, ImageReader};
use p256::ecdsa::{signature::hazmat::PrehashVerifier, Signature, VerifyingKey};
use rand::{rngs::OsRng, RngCore};
use rusqlite::{params, Connection, OptionalExtension, Transaction, TransactionBehavior};
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use sha3::{Digest, Sha3_256};
use std::{
    collections::{HashMap, HashSet},
    io::Cursor,
    sync::{mpsc, Arc},
    thread::{self, JoinHandle},
    time::Duration,
};
use thiserror::Error;
use unicode_normalization::UnicodeNormalization;
use uuid::Uuid;
use zeroize::Zeroizing;

pub const ACCOUNTING_SCALE: i64 = 1_000_000;
const MAX_RECEIPT_BYTES: usize = 15 * 1024 * 1024;
const MAX_IMAGE_DIMENSION: u32 = 4096;
const MAX_IMAGE_ALLOCATION: u64 = 64 * 1024 * 1024;
const MAX_BANK_MATCH_CANDIDATES: usize = 40;
const MAX_BANK_MATCH_NODES: usize = 1_000_000;
const BENFORD_CHI_SQUARE_LIMIT: f64 = 20.090;

#[derive(Debug, Error)]
pub enum AccountingError {
    #[error("accounting input is invalid")]
    InvalidInput,
    #[error("accounting record was not found")]
    NotFound,
    #[error("journal is unbalanced or violates the debit/credit invariant")]
    Unbalanced,
    #[error("the accounting period is closed or sealed")]
    PeriodClosed,
    #[error("accounting integrity verification failed")]
    Integrity,
    #[error("a duplicate expense or vendor invoice was detected")]
    Duplicate,
    #[error("database operation failed")]
    Database,
    #[error("receipt image could not be decoded or encrypted")]
    Receipt,
    #[error("fiscal signer is unavailable or invalid")]
    Signer,
}

impl From<rusqlite::Error> for AccountingError {
    fn from(_: rusqlite::Error) -> Self {
        Self::Database
    }
}

pub(crate) fn app_error(error: AccountingError) -> AppError {
    match error {
        AccountingError::InvalidInput | AccountingError::Unbalanced => {
            AppError::InvalidAccountingEntry
        }
        AccountingError::NotFound => AppError::AccountingRecordNotFound,
        AccountingError::PeriodClosed => AppError::AccountingPeriodClosed,
        AccountingError::Integrity | AccountingError::Signer => {
            AppError::AccountingIntegrityFailure
        }
        AccountingError::Duplicate => AppError::DuplicateExpenseDetected,
        AccountingError::Database | AccountingError::Receipt => AppError::DatabaseUnavailable,
    }
}

pub(crate) fn derive_accounting_keys(
    database_key: &[u8; 32],
) -> Result<(Zeroizing<[u8; 32]>, Zeroizing<[u8; 32]>), AccountingError> {
    let hkdf = Hkdf::<Sha256>::new(Some(b"Wabi accounting key derivation v1"), database_key);
    let mut ledger_key = Zeroizing::new([0_u8; 32]);
    let mut receipt_key = Zeroizing::new([0_u8; 32]);
    hkdf.expand(b"wabi/accounting/ledger/v1", &mut *ledger_key)
        .map_err(|_| AccountingError::InvalidInput)?;
    hkdf.expand(b"wabi/accounting/receipts/v1", &mut *receipt_key)
        .map_err(|_| AccountingError::InvalidInput)?;
    Ok((ledger_key, receipt_key))
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AccountClass {
    Asset,
    Liability,
    Equity,
    Revenue,
    CostOfGoodsSold,
    OperatingExpense,
    OtherIncomeExpense,
}

impl AccountClass {
    fn as_db(self) -> &'static str {
        match self {
            Self::Asset => "asset",
            Self::Liability => "liability",
            Self::Equity => "equity",
            Self::Revenue => "revenue",
            Self::CostOfGoodsSold => "cost_of_goods_sold",
            Self::OperatingExpense => "operating_expense",
            Self::OtherIncomeExpense => "other_income_expense",
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum NormalBalance {
    Debit,
    Credit,
}

impl NormalBalance {
    fn as_db(self) -> &'static str {
        match self {
            Self::Debit => "debit",
            Self::Credit => "credit",
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum JournalSource {
    PosSettlement,
    InventoryCogsBackflush,
    ExpenseVoucher,
    VendorBill,
    InsuranceReimbursement,
    AssetDepreciation,
    PayrollAccrual,
    ReversalEntry,
    ManualAdjustment,
    PackageDeferredRevenue,
    PackageRevenueRecognition,
    PackageRefund,
    VoucherIssue,
    LoyaltyAccrual,
}

impl JournalSource {
    fn as_db(self) -> &'static str {
        match self {
            Self::PosSettlement => "pos_settlement",
            Self::InventoryCogsBackflush => "inventory_cogs_backflush",
            Self::ExpenseVoucher => "expense_voucher",
            Self::VendorBill => "vendor_bill",
            Self::InsuranceReimbursement => "insurance_reimbursement",
            Self::AssetDepreciation => "asset_depreciation",
            Self::PayrollAccrual => "payroll_accrual",
            Self::ReversalEntry => "reversal_entry",
            Self::ManualAdjustment => "manual_adjustment",
            Self::PackageDeferredRevenue => "package_deferred_revenue",
            Self::PackageRevenueRecognition => "package_revenue_recognition",
            Self::PackageRefund => "package_refund",
            Self::VoucherIssue => "voucher_issue",
            Self::LoyaltyAccrual => "loyalty_accrual",
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum DepreciationMethod {
    StraightLine,
    DoubleDecliningBalance,
    SumOfYearsDigits,
    UnitsOfProduction,
}

impl DepreciationMethod {
    fn as_db(self) -> &'static str {
        match self {
            Self::StraightLine => "straight_line",
            Self::DoubleDecliningBalance => "double_declining_balance",
            Self::SumOfYearsDigits => "sum_of_years_digits",
            Self::UnitsOfProduction => "units_of_production",
        }
    }

    fn from_db(value: &str) -> Result<Self, AccountingError> {
        match value {
            "straight_line" => Ok(Self::StraightLine),
            "double_declining_balance" => Ok(Self::DoubleDecliningBalance),
            "sum_of_years_digits" => Ok(Self::SumOfYearsDigits),
            "units_of_production" => Ok(Self::UnitsOfProduction),
            _ => Err(AccountingError::Integrity),
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum CashFlowCategory {
    Cash,
    Operating,
    Investing,
    Financing,
    #[default]
    Unclassified,
}

impl CashFlowCategory {
    fn as_db(self) -> &'static str {
        match self {
            Self::Cash => "cash",
            Self::Operating => "operating",
            Self::Investing => "investing",
            Self::Financing => "financing",
            Self::Unclassified => "unclassified",
        }
    }

    fn from_db(value: &str) -> Result<Self, AccountingError> {
        match value {
            "cash" => Ok(Self::Cash),
            "operating" => Ok(Self::Operating),
            "investing" => Ok(Self::Investing),
            "financing" => Ok(Self::Financing),
            "unclassified" => Ok(Self::Unclassified),
            _ => Err(AccountingError::Integrity),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewAccount {
    pub account_code: String,
    pub parent_uuid: Option<String>,
    pub name: String,
    pub account_class: AccountClass,
    pub normal_balance: NormalBalance,
    #[serde(default)]
    pub cash_flow_category: CashFlowCategory,
    pub is_system_control_account: bool,
    pub allow_manual_journals: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct AccountSummary {
    pub account_uuid: String,
    pub account_code: String,
    pub parent_uuid: Option<String>,
    pub name: String,
    pub account_class: AccountClass,
    pub normal_balance: NormalBalance,
    pub cash_flow_category: CashFlowCategory,
    pub nested_set_left: i32,
    pub nested_set_right: i32,
    pub depth_level: i32,
    pub is_system_control_account: bool,
    pub allow_manual_journals: bool,
    pub cached_balance_micros: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CostCenterDimension {
    StoreDepartment,
    ClinicSpecialtyWing,
    SalonChairZone,
    SharedOverhead,
}

impl CostCenterDimension {
    fn as_db(&self) -> &'static str {
        match self {
            Self::StoreDepartment => "store_department",
            Self::ClinicSpecialtyWing => "clinic_specialty_wing",
            Self::SalonChairZone => "salon_chair_zone",
            Self::SharedOverhead => "shared_overhead",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewCostCenter {
    pub code: String,
    pub name: String,
    pub domain_dimension: CostCenterDimension,
    pub floor_area_sqm_micros: i64,
    pub headcount: u32,
}

#[derive(Debug, Clone, Serialize)]
pub struct CostCenterSummary {
    pub cost_center_uuid: String,
    pub code: String,
    pub name: String,
    pub domain_dimension: String,
    pub floor_area_sqm_micros: i64,
    pub headcount: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JournalLineInput {
    pub account_uuid: String,
    pub cost_center_uuid: Option<String>,
    pub party_uuid: Option<String>,
    pub debit_micros: i64,
    pub credit_micros: i64,
    pub tax_jurisdiction_code: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JournalInput {
    pub transaction_date_epoch: i64,
    pub source_module: JournalSource,
    pub source_document_uuid: String,
    pub narration: String,
    pub lines: Vec<JournalLineInput>,
    pub reversed_journal_uuid: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct JournalSummary {
    pub journal_uuid: String,
    pub monotonic_entry_number: i64,
    pub accounting_period_id: String,
    pub transaction_date_epoch: i64,
    pub source_module: String,
    pub narration: String,
    pub debit_total_micros: i64,
    pub credit_total_micros: i64,
    pub merkle_leaf_hash: String,
    pub merkle_root_snapshot: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExpenseVoucherInput {
    pub vendor_uuid: String,
    pub vendor_tax_id: Option<String>,
    pub external_invoice_number: String,
    pub expense_category_account_uuid: String,
    pub cost_center_uuid: Option<String>,
    pub transaction_date_epoch: i64,
    pub due_date_epoch: i64,
    pub net_amount_micros: i64,
    pub tax_amount_micros: i64,
    pub withholding_tax_micros: i64,
    pub payment_method: String,
    pub recurrence_cron_expression: Option<String>,
    pub receipt_image_bytes: Vec<u8>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ExpenseVoucherSummary {
    pub expense_uuid: String,
    pub vendor_uuid: String,
    pub normalized_invoice_number: String,
    pub transaction_date_epoch: i64,
    pub due_date_epoch: i64,
    pub total_amount_micros: i64,
    pub paid_amount_micros: i64,
    pub status: String,
    pub sha3_receipt_hash: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FixedAssetInput {
    pub asset_tag: String,
    pub name: String,
    pub serial_number: Option<String>,
    pub assigned_resource_uuid: Option<String>,
    pub acquisition_date_epoch: i64,
    pub acquisition_cost_micros: i64,
    pub salvage_value_micros: i64,
    pub useful_life_months: u32,
    pub depreciation_method: DepreciationMethod,
    pub total_capacity_units: Option<i64>,
    pub depreciation_expense_account_uuid: String,
    pub accumulated_depreciation_account_uuid: String,
    pub cost_center_uuid: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct FixedAssetSummary {
    pub asset_uuid: String,
    pub asset_tag: String,
    pub name: String,
    pub acquisition_cost_micros: i64,
    pub accumulated_depreciation_micros: i64,
    pub net_book_value_micros: i64,
    pub useful_life_months: u32,
    pub depreciation_method: DepreciationMethod,
    pub status: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct DepreciationResult {
    pub asset_uuid: String,
    pub period_id: String,
    pub units_produced: i64,
    pub depreciation_micros: i64,
    pub net_book_value_micros: i64,
    pub journal_uuid: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BankCandidate {
    pub line_uuid: String,
    pub amount_micros: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct BankSubsetMatch {
    pub matched_line_uuids: Vec<String>,
    pub matched_net_micros: i64,
    pub difference_micros: i64,
    pub nodes_examined: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct BenfordReport {
    pub sample_size: usize,
    pub first_digit_counts: [u64; 9],
    pub chi_square: f64,
    pub ks_distance: f64,
    pub near_approval_threshold_count: usize,
    pub flagged: bool,
    pub insufficient_sample: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct FinancialSummary {
    pub assets_micros: i64,
    pub liabilities_micros: i64,
    pub equity_micros: i64,
    pub cash_change_micros: i64,
    pub revenue_micros: i64,
    pub other_income_micros: i64,
    pub cost_of_goods_sold_micros: i64,
    pub operating_expense_micros: i64,
    pub net_income_micros: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct CashFlowCategorySummary {
    pub category: CashFlowCategory,
    pub inflows_micros: i64,
    pub outflows_micros: i64,
    pub net_micros: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct CashFlowReport {
    pub period_start_epoch: i64,
    pub period_end_epoch: i64,
    pub opening_cash_micros: i64,
    pub closing_cash_micros: i64,
    pub net_income_micros: i64,
    pub depreciation_addbacks_micros: i64,
    pub working_capital_adjustment_micros: i64,
    pub indirect_operating_cash_flow_micros: i64,
    pub direct_categories: Vec<CashFlowCategorySummary>,
    pub direct_operating_cash_flow_micros: i64,
    pub investing_cash_flow_micros: i64,
    pub financing_cash_flow_micros: i64,
    pub unclassified_cash_flow_micros: i64,
    pub reconciliation_difference_micros: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct CostCenterProfitabilitySummary {
    pub cost_center_uuid: String,
    pub code: String,
    pub name: String,
    pub revenue_micros: i64,
    pub cost_of_goods_sold_micros: i64,
    pub operating_expense_micros: i64,
    pub net_income_micros: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct MerkleSeal {
    pub accounting_period_id: String,
    pub root_sha3_256: String,
    pub signature_der_hex: String,
    pub journal_count: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct MerkleProof {
    pub journal_uuid: String,
    pub leaf_hash: String,
    pub root_hash: String,
    pub siblings: Vec<MerkleSibling>,
}

#[derive(Debug, Clone, Serialize)]
pub struct MerkleSibling {
    pub hash: String,
    pub is_left: bool,
}

#[derive(Serialize)]
struct CanonicalJournal<'a> {
    journal_uuid: &'a str,
    entry_number: i64,
    period_id: &'a str,
    transaction_date_epoch: i64,
    posted_timestamp_ms: i64,
    source_module: &'a str,
    source_document_uuid: &'a str,
    narration: &'a str,
    created_by_user_uuid: &'a str,
    reversed_journal_uuid: Option<&'a str>,
    lines: &'a [JournalLineInput],
}

#[derive(Debug)]
struct JournalLineStored {
    line_uuid: String,
    account_uuid: String,
    cost_center_uuid: Option<String>,
    party_uuid: Option<String>,
    debit_micros: i64,
    credit_micros: i64,
    tax_jurisdiction_code: Option<String>,
}

pub fn validate_journal_lines(lines: &[JournalLineInput]) -> Result<(i64, i64), AccountingError> {
    if lines.len() < 2 || lines.len() > 500 {
        return Err(AccountingError::InvalidInput);
    }
    let mut debit_total = 0_i128;
    let mut credit_total = 0_i128;
    for line in lines {
        if line.debit_micros < 0
            || line.credit_micros < 0
            || (line.debit_micros == 0) == (line.credit_micros == 0)
        {
            return Err(AccountingError::Unbalanced);
        }
        debit_total = debit_total
            .checked_add(i128::from(line.debit_micros))
            .ok_or(AccountingError::InvalidInput)?;
        credit_total = credit_total
            .checked_add(i128::from(line.credit_micros))
            .ok_or(AccountingError::InvalidInput)?;
    }
    if debit_total != credit_total {
        return Err(AccountingError::Unbalanced);
    }
    Ok((
        i64::try_from(debit_total).map_err(|_| AccountingError::InvalidInput)?,
        i64::try_from(credit_total).map_err(|_| AccountingError::InvalidInput)?,
    ))
}

pub fn solve_reciprocal_cost_allocation(
    direct_costs_micros: &[i64],
    interaction_matrix_micros: &[Vec<i64>],
) -> Result<Vec<i64>, AccountingError> {
    let count = direct_costs_micros.len();
    if count == 0
        || count > 128
        || interaction_matrix_micros.len() != count
        || direct_costs_micros.iter().any(|amount| *amount < 0)
        || interaction_matrix_micros
            .iter()
            .any(|row| row.len() != count || row.iter().any(|value| !(0..ACCOUNTING_SCALE).contains(value)))
    {
        return Err(AccountingError::InvalidInput);
    }
    let mut matrix = vec![vec![0.0_f64; count + 1]; count];
    for row in 0..count {
        for column in 0..count {
            matrix[row][column] = if row == column { 1.0 } else { 0.0 }
                - interaction_matrix_micros[row][column] as f64 / ACCOUNTING_SCALE as f64;
        }
        matrix[row][count] = direct_costs_micros[row] as f64;
    }
    for pivot in 0..count {
        let best_row = (pivot..count)
            .max_by(|left, right| {
                matrix[*left][pivot]
                    .abs()
                    .total_cmp(&matrix[*right][pivot].abs())
            })
            .ok_or(AccountingError::InvalidInput)?;
        if matrix[best_row][pivot].abs() < 1e-12 {
            return Err(AccountingError::InvalidInput);
        }
        matrix.swap(pivot, best_row);
        let divisor = matrix[pivot][pivot];
        for column in pivot..=count {
            matrix[pivot][column] /= divisor;
        }
        for row in 0..count {
            if row == pivot {
                continue;
            }
            let factor = matrix[row][pivot];
            for column in pivot..=count {
                matrix[row][column] -= factor * matrix[pivot][column];
            }
        }
    }
    matrix
        .iter()
        .map(|row| {
            let value = row[count];
            if !value.is_finite() || value < 0.0 || value > i64::MAX as f64 {
                return Err(AccountingError::InvalidInput);
            }
            Ok(value.floor() as i64)
        })
        .collect()
}

pub fn calculate_depreciation_micros(
    method: DepreciationMethod,
    acquisition_cost_micros: i64,
    salvage_value_micros: i64,
    useful_life_months: u32,
    elapsed_months: u32,
    accumulated_depreciation_micros: i64,
    units_produced: i64,
    total_capacity_units: Option<i64>,
) -> Result<i64, AccountingError> {
    if acquisition_cost_micros < 0
        || salvage_value_micros < 0
        || salvage_value_micros > acquisition_cost_micros
        || useful_life_months == 0
        || elapsed_months == 0
        || elapsed_months > useful_life_months
        || accumulated_depreciation_micros < 0
        || units_produced < 0
    {
        return Err(AccountingError::InvalidInput);
    }
    let depreciable = acquisition_cost_micros - salvage_value_micros;
    let remaining_depreciable = depreciable
        .checked_sub(accumulated_depreciation_micros)
        .ok_or(AccountingError::InvalidInput)?;
    if remaining_depreciable <= 0 {
        return Ok(0);
    }
    let amount = match method {
        DepreciationMethod::StraightLine => {
            i128::from(depreciable) / i128::from(useful_life_months)
        }
        DepreciationMethod::DoubleDecliningBalance => {
            i128::from(acquisition_cost_micros - accumulated_depreciation_micros)
                .checked_mul(2)
                .ok_or(AccountingError::InvalidInput)?
                / i128::from(useful_life_months)
        }
        DepreciationMethod::SumOfYearsDigits => {
            let remaining_months = useful_life_months - elapsed_months + 1;
            let denominator = i128::from(useful_life_months)
                .checked_mul(i128::from(useful_life_months + 1))
                .ok_or(AccountingError::InvalidInput)?
                / 2;
            i128::from(depreciable)
                .checked_mul(i128::from(remaining_months))
                .ok_or(AccountingError::InvalidInput)?
                / denominator
        }
        DepreciationMethod::UnitsOfProduction => {
            let capacity = total_capacity_units.ok_or(AccountingError::InvalidInput)?;
            if capacity <= 0 || units_produced > capacity {
                return Err(AccountingError::InvalidInput);
            }
            i128::from(depreciable)
                .checked_mul(i128::from(units_produced))
                .ok_or(AccountingError::InvalidInput)?
                / i128::from(capacity)
        }
    };
    Ok(i64::try_from(amount)
        .map_err(|_| AccountingError::InvalidInput)?
        .min(remaining_depreciable))
}

pub fn match_bank_subset(
    candidates: &[BankCandidate],
    bank_net_micros: i64,
    fee_rate_micros: i64,
    tolerance_micros: i64,
) -> Result<Option<BankSubsetMatch>, AccountingError> {
    if candidates.is_empty()
        || candidates.len() > MAX_BANK_MATCH_CANDIDATES
        || bank_net_micros < 0
        || tolerance_micros < 0
        || !(0..ACCOUNTING_SCALE).contains(&fee_rate_micros)
        || candidates.iter().any(|candidate| candidate.amount_micros <= 0)
    {
        return Err(AccountingError::InvalidInput);
    }
    let mut sorted = candidates
        .iter()
        .enumerate()
        .map(|(index, candidate)| (index, candidate.amount_micros))
        .collect::<Vec<_>>();
    sorted.sort_by(|left, right| right.1.cmp(&left.1).then(left.0.cmp(&right.0)));
    let mut suffix = vec![0_i128; sorted.len() + 1];
    for index in (0..sorted.len()).rev() {
        suffix[index] = suffix[index + 1] + i128::from(sorted[index].1);
    }
    let tolerance = i128::from(tolerance_micros);
    let scale = i128::from(ACCOUNTING_SCALE);
    let retained = scale - i128::from(fee_rate_micros);
    let target = i128::from(bank_net_micros);
    let mut selected = Vec::new();
    let mut best: Option<(i128, Vec<usize>, i64)> = None;
    let mut nodes_examined = 0_usize;

    fn search(
        index: usize,
        gross: i128,
        sorted: &[(usize, i64)],
        suffix: &[i128],
        target: i128,
        tolerance: i128,
        retained: i128,
        scale: i128,
        selected: &mut Vec<usize>,
        best: &mut Option<(i128, Vec<usize>, i64)>,
        nodes: &mut usize,
    ) {
        if *nodes >= MAX_BANK_MATCH_NODES {
            return;
        }
        *nodes += 1;
        if !selected.is_empty() {
            let net = gross * retained / scale;
            let difference = (net - target).abs();
            if difference <= tolerance
                && best
                    .as_ref()
                    .map_or(true, |(best_diff, _, _)| difference < *best_diff)
            {
                if let Ok(net_i64) = i64::try_from(net) {
                    *best = Some((difference, selected.clone(), net_i64));
                }
            }
        }
        if index == sorted.len() {
            return;
        }
        let minimum_possible = gross * retained / scale;
        let maximum_possible = (gross + suffix[index]) * retained / scale;
        if minimum_possible > target + tolerance || maximum_possible < target - tolerance {
            return;
        }
        selected.push(sorted[index].0);
        search(
            index + 1,
            gross + i128::from(sorted[index].1),
            sorted,
            suffix,
            target,
            tolerance,
            retained,
            scale,
            selected,
            best,
            nodes,
        );
        selected.pop();
        search(
            index + 1,
            gross,
            sorted,
            suffix,
            target,
            tolerance,
            retained,
            scale,
            selected,
            best,
            nodes,
        );
    }

    search(
        0,
        0,
        &sorted,
        &suffix,
        target,
        tolerance,
        retained,
        scale,
        &mut selected,
        &mut best,
        &mut nodes_examined,
    );
    Ok(best.map(|(difference_micros, indexes, matched_net_micros)| {
        BankSubsetMatch {
            matched_line_uuids: indexes
                .into_iter()
                .map(|index| candidates[index].line_uuid.clone())
                .collect(),
            matched_net_micros,
            difference_micros: difference_micros as i64,
            nodes_examined,
        }
    }))
}

pub fn analyze_benford(
    amounts_micros: &[i64],
    approval_thresholds_micros: &[i64],
) -> Result<BenfordReport, AccountingError> {
    if amounts_micros.len() > 1_000_000
        || amounts_micros.iter().any(|amount| *amount < 0)
        || approval_thresholds_micros.iter().any(|value| *value <= 0)
    {
        return Err(AccountingError::InvalidInput);
    }
    let mut counts = [0_u64; 9];
    let mut near_threshold_count = 0_usize;
    let positive_amounts = amounts_micros
        .iter()
        .copied()
        .filter(|value| *value > 0)
        .collect::<Vec<_>>();
    for amount in &positive_amounts {
        let mut leading = *amount;
        while leading >= 10 {
            leading /= 10;
        }
        counts[(leading - 1) as usize] += 1;
        if approval_thresholds_micros.iter().any(|threshold| {
            i128::from(*amount) * 100 >= i128::from(*threshold) * 95
                && *amount < *threshold
        }) {
            near_threshold_count += 1;
        }
    }
    let sample_size = positive_amounts.len();
    let mut chi_square = 0.0_f64;
    let mut observed_cumulative = 0.0_f64;
    let mut expected_cumulative = 0.0_f64;
    let mut ks_distance = 0.0_f64;
    if sample_size > 0 {
        for digit in 1..=9 {
            let expected = (1.0 + 1.0 / f64::from(digit)).log10();
            let observed = counts[(digit - 1) as usize] as f64 / sample_size as f64;
            chi_square +=
                sample_size as f64 * (observed - expected).powi(2) / expected;
            observed_cumulative += observed;
            expected_cumulative += expected;
            ks_distance = ks_distance.max((observed_cumulative - expected_cumulative).abs());
        }
    }
    let insufficient_sample = sample_size < 100;
    Ok(BenfordReport {
        sample_size,
        first_digit_counts: counts,
        chi_square,
        ks_distance,
        near_approval_threshold_count: near_threshold_count,
        flagged: !insufficient_sample
            && (chi_square > BENFORD_CHI_SQUARE_LIMIT
                || near_threshold_count >= 5
                    && near_threshold_count as f64 / sample_size as f64 > 0.10),
        insufficient_sample,
    })
}

fn calculate_perceptual_hash(image_bytes: &[u8]) -> Result<[u8; 8], AccountingError> {
    if image_bytes.is_empty() || image_bytes.len() > MAX_RECEIPT_BYTES {
        return Err(AccountingError::Receipt);
    }
    let mut reader = ImageReader::new(Cursor::new(image_bytes))
        .with_guessed_format()
        .map_err(|_| AccountingError::Receipt)?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_IMAGE_DIMENSION);
    limits.max_image_height = Some(MAX_IMAGE_DIMENSION);
    limits.max_alloc = Some(MAX_IMAGE_ALLOCATION);
    reader.limits(limits);
    let image = reader
        .decode()
        .map_err(|_| AccountingError::Receipt)?
        .resize_exact(32, 32, FilterType::Triangle)
        .to_luma8();
    let mut coefficients = [[0.0_f64; 8]; 8];
    for (u, coefficient_row) in coefficients.iter_mut().enumerate() {
        for (v, coefficient) in coefficient_row.iter_mut().enumerate() {
            let mut sum = 0.0;
            for y in 0..32 {
                for x in 0..32 {
                    let pixel = f64::from(image.get_pixel(x, y).0[0]);
                    let cosine_x =
                        ((2 * x + 1) as f64 * u as f64 * std::f64::consts::PI / 64.0).cos();
                    let cosine_y =
                        ((2 * y + 1) as f64 * v as f64 * std::f64::consts::PI / 64.0).cos();
                    sum += pixel * cosine_x * cosine_y;
                }
            }
            *coefficient = sum;
        }
    }
    let mut ac = coefficients
        .iter()
        .flatten()
        .skip(1)
        .copied()
        .collect::<Vec<_>>();
    ac.sort_by(f64::total_cmp);
    let median = ac[ac.len() / 2];
    let mut hash = 0_u64;
    for (index, value) in coefficients.iter().flatten().enumerate() {
        if *value >= median {
            hash |= 1_u64 << index;
        }
    }
    Ok(hash.to_be_bytes())
}

fn merkle_root(leaves: &[[u8; 32]]) -> [u8; 32] {
    if leaves.is_empty() {
        return Sha3_256::digest(b"WABI_ACCOUNTING_EMPTY_PERIOD_V1").into();
    }
    let mut level = leaves.to_vec();
    while level.len() > 1 {
        let mut next = Vec::with_capacity(level.len().div_ceil(2));
        for pair in level.chunks(2) {
            let right = pair.get(1).unwrap_or(&pair[0]);
            next.push(merkle_parent(&pair[0], right));
        }
        level = next;
    }
    level[0]
}

fn merkle_parent(left: &[u8; 32], right: &[u8; 32]) -> [u8; 32] {
    let mut hasher = Sha3_256::new();
    hasher.update(left);
    hasher.update(right);
    hasher.finalize().into()
}

#[derive(Default, Serialize, Deserialize)]
struct MerkleAccumulator {
    frontier: Vec<Option<[u8; 32]>>,
}

impl MerkleAccumulator {
    fn push(&mut self, leaf: [u8; 32]) {
        let mut node = leaf;
        let mut level = 0;
        loop {
            if level == self.frontier.len() {
                self.frontier.push(Some(node));
                return;
            }
            match self.frontier[level].take() {
                Some(left) => {
                    node = merkle_parent(&left, &node);
                    level += 1;
                }
                None => {
                    self.frontier[level] = Some(node);
                    return;
                }
            }
        }
    }

    fn root(&self) -> Option<[u8; 32]> {
        let mut root: Option<[u8; 32]> = None;
        let mut root_level = 0;
        for (level, node) in self.frontier.iter().enumerate() {
            let Some(node) = node else {
                continue;
            };
            if let Some(mut right) = root {
                while root_level < level {
                    right = merkle_parent(&right, &right);
                    root_level += 1;
                }
                root = Some(merkle_parent(node, &right));
                root_level = level + 1;
            } else {
                root = Some(*node);
                root_level = level;
            }
        }
        root
    }

    fn leaf_count(&self) -> Option<usize> {
        self.frontier
            .iter()
            .enumerate()
            .try_fold(0_usize, |count, (level, node)| {
                if node.is_some() {
                    count.checked_add(1_usize.checked_shl(level as u32)?)
                } else {
                    Some(count)
                }
            })
    }
}

fn verify_merkle_state(
    connection: &Connection,
    period_id: &str,
    leaves: &[[u8; 32]],
) -> Result<(), AccountingError> {
    let mut statement = connection.prepare(
        "SELECT merkle_root_snapshot FROM wabi_journal_headers
         WHERE accounting_period_id = ?1 ORDER BY monotonic_entry_number",
    )?;
    let rows = statement.query_map([period_id], |row| row.get::<_, Vec<u8>>(0))?;
    let snapshots = rows.collect::<Result<Vec<_>, _>>()?;
    if snapshots.len() != leaves.len() {
        return Err(AccountingError::Integrity);
    }
    let mut accumulator = MerkleAccumulator::default();
    for (leaf, stored_snapshot) in leaves.iter().zip(snapshots) {
        accumulator.push(*leaf);
        let expected = accumulator.root().ok_or(AccountingError::Integrity)?;
        if stored_snapshot.as_slice() != expected.as_slice() {
            return Err(AccountingError::Integrity);
        }
    }
    let stored_frontier: Vec<u8> = connection.query_row(
        "SELECT merkle_frontier FROM wabi_accounting_periods
         WHERE accounting_period_id = ?1",
        [period_id],
        |row| row.get(0),
    )?;
    let calculated_frontier =
        serde_json::to_vec(&accumulator).map_err(|_| AccountingError::Integrity)?;
    if stored_frontier != calculated_frontier {
        return Err(AccountingError::Integrity);
    }
    Ok(())
}

fn period_id_for_epoch(epoch_seconds: i64) -> Result<String, AccountingError> {
    if epoch_seconds < 0 {
        return Err(AccountingError::InvalidInput);
    }
    let date = chrono::DateTime::from_timestamp(epoch_seconds, 0)
        .ok_or(AccountingError::InvalidInput)?;
    Ok(date.format("%Y-%m").to_string())
}

fn period_bounds(period_id: &str) -> Result<(i64, i64), AccountingError> {
    let mut pieces = period_id.split('-');
    let year = pieces
        .next()
        .and_then(|part| part.parse::<i32>().ok())
        .ok_or(AccountingError::InvalidInput)?;
    let month = pieces
        .next()
        .and_then(|part| part.parse::<u32>().ok())
        .ok_or(AccountingError::InvalidInput)?;
    if pieces.next().is_some() || !(1..=12).contains(&month) || !(1..=9998).contains(&year) {
        return Err(AccountingError::InvalidInput);
    }
    let start = chrono::NaiveDate::from_ymd_opt(year, month, 1)
        .and_then(|day| day.and_hms_opt(0, 0, 0))
        .ok_or(AccountingError::InvalidInput)?
        .and_utc()
        .timestamp();
    let (next_year, next_month) = if month == 12 {
        (year + 1, 1)
    } else {
        (year, month + 1)
    };
    let end = chrono::NaiveDate::from_ymd_opt(next_year, next_month, 1)
        .and_then(|day| day.and_hms_opt(0, 0, 0))
        .ok_or(AccountingError::InvalidInput)?
        .and_utc()
        .timestamp()
        - 1;
    Ok((start, end))
}

#[derive(Clone)]
pub struct AccountingEngine {
    database: DatabaseState,
    ledger_key: Arc<Zeroizing<[u8; 32]>>,
    receipt_key: Arc<Zeroizing<[u8; 32]>>,
    signer: Arc<dyn FiscalSigner>,
    lockdown: Arc<std::sync::atomic::AtomicBool>,
}

impl AccountingEngine {
    pub(crate) fn new(
        database: DatabaseState,
        database_key: &[u8; 32],
        signer: Arc<dyn FiscalSigner>,
        lockdown: Arc<std::sync::atomic::AtomicBool>,
    ) -> Result<Self, AccountingError> {
        let (ledger_key, receipt_key) = derive_accounting_keys(database_key)?;
        let public_key = signer
            .public_key_sec1()
            .map_err(|_| AccountingError::Signer)?;
        parse_verifying_key(&public_key)?;
        let engine = Self {
            database,
            ledger_key: Arc::new(ledger_key),
            receipt_key: Arc::new(receipt_key),
            signer,
            lockdown,
        };
        engine.verify_all_integrity()?;
        Ok(engine)
    }

    pub(crate) fn start_integrity_worker(
        &self,
        interval: Duration,
    ) -> Result<AccountingIntegrityWorker, AccountingError> {
        if interval.is_zero() {
            return Err(AccountingError::InvalidInput);
        }
        let engine = self.clone();
        let lockdown = Arc::clone(&self.lockdown);
        let (stop_sender, stop_receiver) = mpsc::channel();
        let handle = thread::Builder::new()
            .name("wabi-accounting-integrity".to_owned())
            .spawn(move || loop {
                match stop_receiver.recv_timeout(interval) {
                    Ok(()) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
                    Err(mpsc::RecvTimeoutError::Timeout) => {
                        if engine.verify_all_integrity().is_err() {
                            lockdown.store(true, std::sync::atomic::Ordering::Release);
                            break;
                        }
                    }
                }
            })
            .map_err(|_| AccountingError::Database)?;
        Ok(AccountingIntegrityWorker {
            stop_sender: Some(stop_sender),
            handle: Some(handle),
        })
    }

    pub fn is_locked_down(&self) -> bool {
        self.lockdown.load(std::sync::atomic::Ordering::Acquire)
    }

    pub fn verify_all_integrity(&self) -> Result<(), AccountingError> {
        let connection = self.connection()?;
        let mut statement = connection.prepare(
            "SELECT accounting_period_id, status
             FROM wabi_accounting_periods
             ORDER BY accounting_period_id",
        )?;
        let rows = statement.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        let periods = rows.collect::<Result<Vec<_>, _>>()?;
        drop(statement);
        for (period_id, status) in periods {
            self.verify_period_journal_leaves_connection(&connection, &period_id)?;
            let leaves = self.period_leaves_connection(&connection, &period_id)?;
            let root = merkle_root(&leaves);
            if status == "sealed" {
                let (stored_root, signature, fingerprint): (Vec<u8>, Vec<u8>, String) =
                    connection.query_row(
                        "SELECT signed_merkle_root, merkle_root_signature,
                                public_key_fingerprint
                         FROM wabi_accounting_periods WHERE accounting_period_id = ?1",
                        [&period_id],
                        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                    )?;
                if stored_root.as_slice() != root.as_slice() {
                    return Err(AccountingError::Integrity);
                }
                let public_key: Vec<u8> = connection.query_row(
                    "SELECT public_key_sec1 FROM wabi_accounting_signing_keys
                     WHERE public_key_fingerprint = ?1",
                    [&fingerprint],
                    |row| row.get(0),
                )?;
                verify_prehash(&public_key, &root, &signature)?;
            } else if status != "open" {
                return Err(AccountingError::Integrity);
            }
        }
        let mut approvals = connection.prepare(
            "SELECT expense_uuid, vendor_uuid, normalized_invoice_number,
                    total_amount_micros, receipt_sha3_256, approved_by_user_uuid,
                    approval_cryptographic_sig, approval_public_key_fingerprint
             FROM wabi_expense_vouchers
             WHERE approval_cryptographic_sig IS NOT NULL",
        )?;
        let rows = approvals.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, i64>(3)?,
                row.get::<_, Vec<u8>>(4)?,
                row.get::<_, Option<String>>(5)?,
                row.get::<_, Vec<u8>>(6)?,
                row.get::<_, Option<String>>(7)?,
            ))
        })?;
        let records = rows.collect::<Result<Vec<_>, _>>()?;
        drop(approvals);
        for (expense_uuid, vendor_uuid, invoice, total, receipt_hash, approved_by, signature, fingerprint) in records {
            let approved_by = approved_by.ok_or(AccountingError::Integrity)?;
            let fingerprint = fingerprint.ok_or(AccountingError::Integrity)?;
            let public_key: Vec<u8> = connection.query_row(
                "SELECT public_key_sec1 FROM wabi_accounting_signing_keys
                 WHERE public_key_fingerprint = ?1",
                [&fingerprint],
                |row| row.get(0),
            )?;
            let payload = serde_json::to_vec(&(
                "wabi/expense-approval/v1",
                expense_uuid,
                vendor_uuid,
                invoice,
                total,
                receipt_hash,
                approved_by,
            ))
            .map_err(|_| AccountingError::Integrity)?;
            let digest: [u8; 32] = Sha3_256::digest(payload).into();
            verify_prehash(&public_key, &digest, &signature)?;
        }
        let mut events = connection.prepare(
            "SELECT event_uuid, expense_uuid, actor_user_uuid, action,
                    timestamp_epoch_ms, signature_blob, event_mac
             FROM wabi_expense_events ORDER BY timestamp_epoch_ms, event_uuid",
        )?;
        let rows = events.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, i64>(4)?,
                row.get::<_, Option<Vec<u8>>>(5)?,
                row.get::<_, Vec<u8>>(6)?,
            ))
        })?;
        let records = rows.collect::<Result<Vec<_>, _>>()?;
        for (event_uuid, expense_uuid, actor, action, timestamp, signature, stored_mac) in records {
            let payload = serde_json::to_vec(&(
                event_uuid,
                expense_uuid,
                actor,
                action,
                timestamp,
                signature.as_deref(),
            ))
            .map_err(|_| AccountingError::Integrity)?;
            let calculated = blake3::keyed_hash(&**self.ledger_key, &payload);
            if stored_mac.as_slice() != calculated.as_bytes() {
                return Err(AccountingError::Integrity);
            }
        }
        let invalid_account_balances: bool = connection.query_row(
            "SELECT EXISTS(
                SELECT 1 FROM wabi_chart_of_accounts a
                WHERE a.cached_balance_micros != (
                    SELECT COALESCE(SUM(l.debit_micros - l.credit_micros), 0)
                    FROM wabi_journal_lines l
                    WHERE l.account_uuid = a.account_uuid
                )
             )",
            [],
            |row| row.get(0),
        )?;
        if invalid_account_balances {
            return Err(AccountingError::Integrity);
        }
        Ok(())
    }

    pub fn create_account(
        &self,
        input: NewAccount,
        actor_user_uuid: &str,
    ) -> Result<String, AccountingError> {
        parse_uuid(actor_user_uuid)?;
        validate_account_text(&input.account_code, 32)?;
        validate_account_text(&input.name, 160)?;
        if input.account_code.chars().any(char::is_whitespace) {
            return Err(AccountingError::InvalidInput);
        }
        if input.cash_flow_category == CashFlowCategory::Cash
            && (input.account_class != AccountClass::Asset
                || input.normal_balance != NormalBalance::Debit)
        {
            return Err(AccountingError::InvalidInput);
        }
        if let Some(parent) = &input.parent_uuid {
            parse_uuid(parent)?;
        }
        let mut connection = self.connection()?;
        let transaction =
            connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (left, depth) = if let Some(parent_uuid) = input.parent_uuid.as_deref() {
            let (right, parent_depth): (i32, i32) = transaction
                .query_row(
                    "SELECT nested_set_right, depth_level FROM wabi_chart_of_accounts
                     WHERE account_uuid = ?1",
                    [parent_uuid],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?
                .ok_or(AccountingError::NotFound)?;
            transaction.execute(
                "UPDATE wabi_chart_of_accounts SET nested_set_right = nested_set_right + 2
                 WHERE nested_set_right >= ?1",
                [right],
            )?;
            transaction.execute(
                "UPDATE wabi_chart_of_accounts SET nested_set_left = nested_set_left + 2
                 WHERE nested_set_left > ?1",
                [right],
            )?;
            (right, parent_depth + 1)
        } else {
            let right: i32 = transaction.query_row(
                "SELECT COALESCE(MAX(nested_set_right), 0) + 1 FROM wabi_chart_of_accounts",
                [],
                |row| row.get(0),
            )?;
            (right, 0)
        };
        let account_uuid = Uuid::new_v4().to_string();
        transaction.execute(
            "INSERT INTO wabi_chart_of_accounts (
                account_uuid, account_code, parent_uuid, name, account_class,
                normal_balance, cash_flow_category, nested_set_left, nested_set_right, depth_level,
                is_system_control_account, allow_manual_journals, cached_balance_micros
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, 0)",
            params![
                account_uuid,
                input.account_code.trim(),
                input.parent_uuid,
                input.name.trim(),
                input.account_class.as_db(),
                input.normal_balance.as_db(),
                input.cash_flow_category.as_db(),
                left,
                left + 1,
                depth,
                if input.is_system_control_account { 1_i64 } else { 0_i64 },
                if input.allow_manual_journals { 1_i64 } else { 0_i64 }
            ],
        )?;
        transaction.commit()?;
        Ok(account_uuid)
    }

    pub fn list_accounts(&self) -> Result<Vec<AccountSummary>, AccountingError> {
        let connection = self.connection()?;
        let mut statement = connection.prepare(
            "SELECT account_uuid, account_code, parent_uuid, name, account_class,
                    normal_balance, cash_flow_category, nested_set_left, nested_set_right, depth_level,
                    is_system_control_account, allow_manual_journals, cached_balance_micros
             FROM wabi_chart_of_accounts ORDER BY nested_set_left",
        )?;
        let rows = statement.query_map([], |row| {
            let account_class: String = row.get(4)?;
            let normal_balance: String = row.get(5)?;
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, Option<String>>(2)?,
                row.get::<_, String>(3)?,
                account_class,
                normal_balance,
                row.get::<_, String>(6)?,
                row.get::<_, i32>(7)?,
                row.get::<_, i32>(8)?,
                row.get::<_, i32>(9)?,
                row.get::<_, bool>(10)?,
                row.get::<_, bool>(11)?,
                row.get::<_, i64>(12)?,
            ))
        })?;
        let mut accounts = Vec::new();
        for row in rows {
            let (
                account_uuid,
                account_code,
                parent_uuid,
                name,
                account_class,
                normal_balance,
                cash_flow_category,
                nested_set_left,
                nested_set_right,
                depth_level,
                is_system_control_account,
                allow_manual_journals,
                cached_balance_micros,
            ) = row?;
            accounts.push(AccountSummary {
                account_uuid,
                account_code,
                parent_uuid,
                name,
                account_class: parse_account_class(&account_class)?,
                normal_balance: parse_normal_balance(&normal_balance)?,
                cash_flow_category: CashFlowCategory::from_db(&cash_flow_category)?,
                nested_set_left,
                nested_set_right,
                depth_level,
                is_system_control_account,
                allow_manual_journals,
                cached_balance_micros,
            });
        }
        Ok(accounts)
    }

    pub fn account_rollup(
        &self,
        account_uuid: &str,
        period_start_epoch: Option<i64>,
        period_end_epoch: Option<i64>,
    ) -> Result<i64, AccountingError> {
        parse_uuid(account_uuid)?;
        if period_start_epoch.is_some_and(|value| value < 0)
            || period_end_epoch.is_some_and(|value| value < 0)
            || matches!((period_start_epoch, period_end_epoch), (Some(start), Some(end)) if start > end)
        {
            return Err(AccountingError::InvalidInput);
        }
        let connection = self.connection()?;
        let balance: i64 = connection.query_row(
            "SELECT COALESCE(SUM(l.debit_micros - l.credit_micros), 0)
             FROM wabi_journal_lines l
             JOIN wabi_chart_of_accounts child ON child.account_uuid = l.account_uuid
             JOIN wabi_chart_of_accounts parent ON parent.account_uuid = ?1
             JOIN wabi_journal_headers h ON h.journal_uuid = l.journal_uuid
             WHERE child.nested_set_left BETWEEN parent.nested_set_left AND parent.nested_set_right
               AND (?2 IS NULL OR h.transaction_date_epoch >= ?2)
               AND (?3 IS NULL OR h.transaction_date_epoch <= ?3)",
            params![account_uuid, period_start_epoch, period_end_epoch],
            |row| row.get(0),
        )?;
        Ok(balance)
    }

    pub fn create_cost_center(
        &self,
        input: NewCostCenter,
        actor_user_uuid: &str,
    ) -> Result<String, AccountingError> {
        parse_uuid(actor_user_uuid)?;
        validate_account_text(&input.code, 32)?;
        validate_account_text(&input.name, 160)?;
        if input.floor_area_sqm_micros < 0 {
            return Err(AccountingError::InvalidInput);
        }
        let cost_center_uuid = Uuid::new_v4().to_string();
        let connection = self.connection()?;
        connection.execute(
            "INSERT INTO wabi_cost_centers (
                cost_center_uuid, code, name, domain_dimension,
                floor_area_sqm_micros, headcount, created_by_user_uuid
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                cost_center_uuid,
                input.code.trim(),
                input.name.trim(),
                input.domain_dimension.as_db(),
                input.floor_area_sqm_micros,
                input.headcount,
                actor_user_uuid
            ],
        )?;
        Ok(cost_center_uuid)
    }

    pub fn list_cost_centers(&self) -> Result<Vec<CostCenterSummary>, AccountingError> {
        let connection = self.connection()?;
        let mut statement = connection.prepare(
            "SELECT cost_center_uuid, code, name, domain_dimension,
                    floor_area_sqm_micros, headcount
             FROM wabi_cost_centers ORDER BY code",
        )?;
        let rows = statement.query_map([], |row| {
            Ok(CostCenterSummary {
                cost_center_uuid: row.get(0)?,
                code: row.get(1)?,
                name: row.get(2)?,
                domain_dimension: row.get(3)?,
                floor_area_sqm_micros: row.get(4)?,
                headcount: row.get(5)?,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(AccountingError::from)
    }

    pub fn post_journal(
        &self,
        input: JournalInput,
        actor_user_uuid: &str,
    ) -> Result<JournalSummary, AccountingError> {
        let mut connection = self.connection()?;
        let transaction =
            connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let journal = self.post_journal_tx(&transaction, input, actor_user_uuid)?;
        transaction.commit()?;
        Ok(journal)
    }

    pub(crate) fn post_journal_tx(
        &self,
        transaction: &Transaction<'_>,
        input: JournalInput,
        actor_user_uuid: &str,
    ) -> Result<JournalSummary, AccountingError> {
        parse_uuid(actor_user_uuid)?;
        parse_uuid(&input.source_document_uuid)?;
        if input.transaction_date_epoch < 0
            || input.narration.trim().is_empty()
            || input.narration.trim().len() > 512
        {
            return Err(AccountingError::InvalidInput);
        }
        let (debit_total, credit_total) = validate_journal_lines(&input.lines)?;
        let period_id = period_id_for_epoch(input.transaction_date_epoch)?;
        self.ensure_open_period_tx(transaction, &period_id)?;
        if input.source_module == JournalSource::ManualAdjustment {
            for line in &input.lines {
                let permitted: bool = transaction.query_row(
                    "SELECT allow_manual_journals FROM wabi_chart_of_accounts
                     WHERE account_uuid = ?1",
                    [&line.account_uuid],
                    |row| row.get(0),
                ).optional()?.ok_or(AccountingError::NotFound)?;
                if !permitted {
                    return Err(AccountingError::InvalidInput);
                }
            }
        }
        if let Some(reversed_uuid) = &input.reversed_journal_uuid {
            parse_uuid(reversed_uuid)?;
        }
        if (input.source_module == JournalSource::ReversalEntry)
            != input.reversed_journal_uuid.is_some()
        {
            return Err(AccountingError::InvalidInput);
        }
        let journal_uuid = Uuid::new_v4().to_string();
        let entry_number: i64 = transaction.query_row(
            "SELECT COALESCE(MAX(monotonic_entry_number), 0) + 1
             FROM wabi_journal_headers",
            [],
            |row| row.get(0),
        )?;
        let source_module = input.source_module.as_db();
        let posted_at = now_epoch_ms();
        let canonical = serde_json::to_vec(&CanonicalJournal {
            journal_uuid: &journal_uuid,
            entry_number,
            period_id: &period_id,
            transaction_date_epoch: input.transaction_date_epoch,
            posted_timestamp_ms: posted_at,
            source_module,
            source_document_uuid: &input.source_document_uuid,
            narration: input.narration.trim(),
            created_by_user_uuid: actor_user_uuid,
            reversed_journal_uuid: input.reversed_journal_uuid.as_deref(),
            lines: &input.lines,
        }).map_err(|_| AccountingError::InvalidInput)?;
        let leaf: [u8; 32] = Sha3_256::digest(&canonical).into();
        let (stored_frontier, existing_count, latest_snapshot): (Vec<u8>, i64, Option<Vec<u8>>) =
            transaction.query_row(
            "SELECT merkle_frontier,
                    (SELECT COUNT(*) FROM wabi_journal_headers
                     WHERE accounting_period_id = ?1),
                    (SELECT merkle_root_snapshot FROM wabi_journal_headers
                     WHERE accounting_period_id = ?1
                     ORDER BY monotonic_entry_number DESC LIMIT 1)
             FROM wabi_accounting_periods
             WHERE accounting_period_id = ?1 AND status = 'open'",
            [&period_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )?;
        let mut accumulator: MerkleAccumulator = serde_json::from_slice(&stored_frontier)
            .map_err(|_| AccountingError::Integrity)?;
        let expected_existing_count =
            usize::try_from(existing_count).map_err(|_| AccountingError::Integrity)?;
        let snapshot_matches = match (latest_snapshot.as_deref(), accumulator.root()) {
            (None, None) => true,
            (Some(stored), Some(calculated)) => stored == calculated.as_slice(),
            _ => false,
        };
        if accumulator.leaf_count() != Some(expected_existing_count)
            || !snapshot_matches
        {
            return Err(AccountingError::Integrity);
        }
        accumulator.push(leaf);
        let root = accumulator.root().ok_or(AccountingError::Integrity)?;
        let encoded_frontier =
            serde_json::to_vec(&accumulator).map_err(|_| AccountingError::Integrity)?;
        transaction.execute(
            "UPDATE wabi_accounting_periods SET merkle_frontier = ?1
             WHERE accounting_period_id = ?2 AND status = 'open'",
            params![encoded_frontier, period_id],
        )?;

        for (index, line) in input.lines.iter().enumerate() {
            parse_uuid(&line.account_uuid)?;
            if let Some(cost_center) = &line.cost_center_uuid {
                parse_uuid(cost_center)?;
            }
            if let Some(party) = &line.party_uuid {
                parse_uuid(party)?;
            }
            transaction.execute(
                "INSERT INTO wabi_journal_lines (
                    line_uuid, journal_uuid, line_number, account_uuid, cost_center_uuid,
                    party_uuid, debit_micros, credit_micros, tax_jurisdiction_code
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![
                    Uuid::new_v4().to_string(),
                    journal_uuid,
                    i64::try_from(index + 1).map_err(|_| AccountingError::InvalidInput)?,
                    line.account_uuid,
                    line.cost_center_uuid,
                    line.party_uuid,
                    line.debit_micros,
                    line.credit_micros,
                    line.tax_jurisdiction_code
                ],
            )?;
        }
        transaction.execute(
            "INSERT INTO wabi_journal_headers (
                journal_uuid, monotonic_entry_number, accounting_period_id,
                transaction_date_epoch, posted_timestamp_ms, source_module,
                source_document_uuid, narration, is_reversal, reversed_journal_uuid,
                created_by_user_uuid, merkle_leaf_hash, merkle_root_snapshot
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
            params![
                journal_uuid,
                entry_number,
                period_id,
                input.transaction_date_epoch,
                posted_at,
                source_module,
                input.source_document_uuid,
                input.narration.trim(),
                if input.source_module == JournalSource::ReversalEntry { 1_i64 } else { 0_i64 },
                input.reversed_journal_uuid,
                actor_user_uuid,
                leaf.as_slice(),
                root.as_slice()
            ],
        )?;
        for line in &input.lines {
            transaction.execute(
                "UPDATE wabi_chart_of_accounts
                 SET cached_balance_micros = cached_balance_micros + ?1 - ?2
                 WHERE account_uuid = ?3",
                params![line.debit_micros, line.credit_micros, line.account_uuid],
            )?;
        }
        Ok(JournalSummary {
            journal_uuid,
            monotonic_entry_number: entry_number,
            accounting_period_id: period_id,
            transaction_date_epoch: input.transaction_date_epoch,
            source_module: source_module.to_owned(),
            narration: input.narration.trim().to_owned(),
            debit_total_micros: debit_total,
            credit_total_micros: credit_total,
            merkle_leaf_hash: hex::encode(leaf),
            merkle_root_snapshot: hex::encode(root),
        })
    }

    fn ensure_open_period_tx(
        &self,
        transaction: &Transaction<'_>,
        period_id: &str,
    ) -> Result<(), AccountingError> {
        let (start_epoch, end_epoch) = period_bounds(period_id)?;
        transaction.execute(
            "INSERT OR IGNORE INTO wabi_accounting_periods (
                accounting_period_id, start_epoch, end_epoch, status
             ) VALUES (?1, ?2, ?3, 'open')",
            params![period_id, start_epoch, end_epoch],
        )?;
        let status: String = transaction.query_row(
            "SELECT status FROM wabi_accounting_periods WHERE accounting_period_id = ?1",
            [period_id],
            |row| row.get(0),
        )?;
        if status != "open" {
            return Err(AccountingError::PeriodClosed);
        }
        Ok(())
    }

    fn period_leaves_tx(
        &self,
        transaction: &Transaction<'_>,
        period_id: &str,
    ) -> Result<Vec<[u8; 32]>, AccountingError> {
        let mut statement = transaction.prepare(
            "SELECT merkle_leaf_hash FROM wabi_journal_headers
             WHERE accounting_period_id = ?1 ORDER BY monotonic_entry_number",
        )?;
        let rows = statement.query_map([period_id], |row| row.get::<_, Vec<u8>>(0))?;
        let mut leaves = Vec::new();
        for row in rows {
            leaves.push(
                row?.try_into()
                    .map_err(|_| AccountingError::Integrity)?,
            );
        }
        Ok(leaves)
    }

    pub fn list_journals(&self, limit: u32) -> Result<Vec<JournalSummary>, AccountingError> {
        if !(1..=500).contains(&limit) {
            return Err(AccountingError::InvalidInput);
        }
        let connection = self.connection()?;
        let mut statement = connection.prepare(
            "SELECT h.journal_uuid, h.monotonic_entry_number, h.accounting_period_id,
                    h.transaction_date_epoch, h.source_module, h.narration,
                    COALESCE(SUM(l.debit_micros), 0), COALESCE(SUM(l.credit_micros), 0),
                    h.merkle_leaf_hash, h.merkle_root_snapshot
             FROM wabi_journal_headers h
             JOIN wabi_journal_lines l ON l.journal_uuid = h.journal_uuid
             GROUP BY h.journal_uuid
             ORDER BY h.monotonic_entry_number DESC LIMIT ?1",
        )?;
        let rows = statement.query_map([limit], |row| {
            Ok(JournalSummary {
                journal_uuid: row.get(0)?,
                monotonic_entry_number: row.get(1)?,
                accounting_period_id: row.get(2)?,
                transaction_date_epoch: row.get(3)?,
                source_module: row.get(4)?,
                narration: row.get(5)?,
                debit_total_micros: row.get(6)?,
                credit_total_micros: row.get(7)?,
                merkle_leaf_hash: hex::encode(row.get::<_, Vec<u8>>(8)?),
                merkle_root_snapshot: hex::encode(row.get::<_, Vec<u8>>(9)?),
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(AccountingError::from)
    }

    pub fn financial_summary(
        &self,
        start_epoch: i64,
        end_epoch: i64,
    ) -> Result<FinancialSummary, AccountingError> {
        if start_epoch < 0 || start_epoch > end_epoch {
            return Err(AccountingError::InvalidInput);
        }
        let connection = self.connection()?;
        let mut statement = connection.prepare(
            "SELECT a.account_class,
                    COALESCE(SUM(CASE WHEN h.transaction_date_epoch <= ?2
                        THEN l.debit_micros ELSE 0 END), 0),
                    COALESCE(SUM(CASE WHEN h.transaction_date_epoch <= ?2
                        THEN l.credit_micros ELSE 0 END), 0),
                    COALESCE(SUM(CASE WHEN h.transaction_date_epoch BETWEEN ?1 AND ?2
                        THEN l.debit_micros ELSE 0 END), 0),
                    COALESCE(SUM(CASE WHEN h.transaction_date_epoch BETWEEN ?1 AND ?2
                        THEN l.credit_micros ELSE 0 END), 0)
             FROM wabi_chart_of_accounts a
             LEFT JOIN wabi_journal_lines l ON l.account_uuid = a.account_uuid
             LEFT JOIN wabi_journal_headers h ON h.journal_uuid = l.journal_uuid
             GROUP BY a.account_class",
        )?;
        let rows = statement.query_map(params![start_epoch, end_epoch], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, i64>(2)?,
                row.get::<_, i64>(3)?,
                row.get::<_, i64>(4)?,
            ))
        })?;
        let mut raw = HashMap::new();
        for row in rows {
            let (class, balance_debit, balance_credit, period_debit, period_credit) = row?;
            raw.insert(
                class,
                (balance_debit, balance_credit, period_debit, period_credit),
            );
        }
        let net = |class: &str, normal_credit: bool, as_of_balance: bool| -> i128 {
            let (balance_debit, balance_credit, period_debit, period_credit) =
                raw.get(class).copied().unwrap_or_default();
            let (debit, credit) = if as_of_balance {
                (balance_debit, balance_credit)
            } else {
                (period_debit, period_credit)
            };
            if normal_credit {
                i128::from(credit) - i128::from(debit)
            } else {
                i128::from(debit) - i128::from(credit)
            }
        };
        let revenue = net("revenue", true, false);
        let other_income = net("other_income_expense", true, false);
        let cogs = net("cost_of_goods_sold", false, false);
        let operating_expense = net("operating_expense", false, false);
        let cash_change: i64 = connection.query_row(
            "SELECT COALESCE(SUM(l.debit_micros - l.credit_micros), 0)
             FROM wabi_journal_lines l
             JOIN wabi_chart_of_accounts a ON a.account_uuid = l.account_uuid
             JOIN wabi_journal_headers h ON h.journal_uuid = l.journal_uuid
             WHERE a.cash_flow_category = 'cash'
               AND h.transaction_date_epoch BETWEEN ?1 AND ?2",
            params![start_epoch, end_epoch],
            |row| row.get(0),
        )?;
        Ok(FinancialSummary {
            assets_micros: i64::try_from(net("asset", false, true)).map_err(|_| AccountingError::Integrity)?,
            liabilities_micros: i64::try_from(net("liability", true, true)).map_err(|_| AccountingError::Integrity)?,
            equity_micros: i64::try_from(net("equity", true, true)).map_err(|_| AccountingError::Integrity)?,
            cash_change_micros: cash_change,
            revenue_micros: i64::try_from(revenue).map_err(|_| AccountingError::Integrity)?,
            other_income_micros: i64::try_from(other_income).map_err(|_| AccountingError::Integrity)?,
            cost_of_goods_sold_micros: i64::try_from(cogs).map_err(|_| AccountingError::Integrity)?,
            operating_expense_micros: i64::try_from(operating_expense).map_err(|_| AccountingError::Integrity)?,
            net_income_micros: i64::try_from(revenue + other_income - cogs - operating_expense)
                .map_err(|_| AccountingError::Integrity)?,
        })
    }

    pub fn cash_flow_report(
        &self,
        start_epoch: i64,
        end_epoch: i64,
    ) -> Result<CashFlowReport, AccountingError> {
        if start_epoch < 0 || start_epoch > end_epoch {
            return Err(AccountingError::InvalidInput);
        }

        let financials = self.financial_summary(start_epoch, end_epoch)?;
        let connection = self.connection()?;
        let opening_cash: i64 = connection.query_row(
            "SELECT COALESCE(SUM(l.debit_micros - l.credit_micros), 0)
             FROM wabi_journal_lines l
             JOIN wabi_chart_of_accounts a ON a.account_uuid = l.account_uuid
             JOIN wabi_journal_headers h ON h.journal_uuid = l.journal_uuid
             WHERE a.cash_flow_category = 'cash'
               AND h.transaction_date_epoch < ?1",
            [start_epoch],
            |row| row.get(0),
        )?;
        let closing_cash: i64 = connection.query_row(
            "SELECT COALESCE(SUM(l.debit_micros - l.credit_micros), 0)
             FROM wabi_journal_lines l
             JOIN wabi_chart_of_accounts a ON a.account_uuid = l.account_uuid
             JOIN wabi_journal_headers h ON h.journal_uuid = l.journal_uuid
             WHERE a.cash_flow_category = 'cash'
               AND h.transaction_date_epoch <= ?1",
            [end_epoch],
            |row| row.get(0),
        )?;

        let mut statement = connection.prepare(
            "WITH cash_journals AS (
                 SELECT h.journal_uuid,
                        SUM(l.debit_micros - l.credit_micros) AS cash_delta
                 FROM wabi_journal_headers h
                 JOIN wabi_journal_lines l ON l.journal_uuid = h.journal_uuid
                 JOIN wabi_chart_of_accounts a ON a.account_uuid = l.account_uuid
                 WHERE a.cash_flow_category = 'cash'
                   AND h.transaction_date_epoch BETWEEN ?1 AND ?2
                 GROUP BY h.journal_uuid
                 HAVING cash_delta != 0
             )
             SELECT cj.journal_uuid, cj.cash_delta, a.cash_flow_category,
                    SUM(l.credit_micros - l.debit_micros)
             FROM cash_journals cj
             JOIN wabi_journal_lines l ON l.journal_uuid = cj.journal_uuid
             JOIN wabi_chart_of_accounts a ON a.account_uuid = l.account_uuid
             WHERE a.cash_flow_category != 'cash'
             GROUP BY cj.journal_uuid, cj.cash_delta, a.cash_flow_category
             ORDER BY cj.journal_uuid, a.cash_flow_category",
        )?;
        let rows = statement.query_map(params![start_epoch, end_epoch], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, i64>(3)?,
            ))
        })?;
        let mut journal_categories: HashMap<String, (i64, HashMap<String, i128>)> =
            HashMap::new();
        for row in rows {
            let (journal_uuid, cash_delta, category, amount) = row?;
            let entry = journal_categories
                .entry(journal_uuid)
                .or_insert_with(|| (cash_delta, HashMap::new()));
            if entry.0 != cash_delta {
                return Err(AccountingError::Integrity);
            }
            *entry.1.entry(category).or_default() += i128::from(amount);
        }
        drop(statement);

        let direct_categories = summarize_direct_cash_flows(journal_categories)?;

        let depreciation_addbacks: i64 = connection.query_row(
            "SELECT COALESCE(SUM(l.debit_micros - l.credit_micros), 0)
             FROM wabi_journal_lines l
             JOIN wabi_chart_of_accounts a ON a.account_uuid = l.account_uuid
             JOIN wabi_journal_headers h ON h.journal_uuid = l.journal_uuid
             WHERE h.source_module = 'asset_depreciation'
               AND a.account_class = 'operating_expense'
               AND h.transaction_date_epoch BETWEEN ?1 AND ?2",
            params![start_epoch, end_epoch],
            |row| row.get(0),
        )?;
        let working_capital: i64 = connection.query_row(
            "SELECT COALESCE(SUM(CASE
                 WHEN a.account_class = 'asset'
                     THEN -(l.debit_micros - l.credit_micros)
                 WHEN a.account_class = 'liability'
                     THEN l.credit_micros - l.debit_micros
                 ELSE 0
             END), 0)
             FROM wabi_journal_lines l
             JOIN wabi_chart_of_accounts a ON a.account_uuid = l.account_uuid
             JOIN wabi_journal_headers h ON h.journal_uuid = l.journal_uuid
             WHERE a.cash_flow_category = 'operating'
               AND a.account_class IN ('asset', 'liability')
               AND h.transaction_date_epoch BETWEEN ?1 AND ?2",
            params![start_epoch, end_epoch],
            |row| row.get(0),
        )?;

        let direct_net = |category: CashFlowCategory| -> i64 {
            direct_categories
                .iter()
                .find(|row| row.category == category)
                .map_or(0, |row| row.net_micros)
        };
        let indirect_operating = i64::try_from(
            i128::from(financials.net_income_micros)
                + i128::from(depreciation_addbacks)
                + i128::from(working_capital),
        )
        .map_err(|_| AccountingError::Integrity)?;
        let classified_net = i128::from(indirect_operating)
            + i128::from(direct_net(CashFlowCategory::Investing))
            + i128::from(direct_net(CashFlowCategory::Financing))
            + i128::from(direct_net(CashFlowCategory::Unclassified));
        let actual_cash_change = i128::from(closing_cash) - i128::from(opening_cash);
        let reconciliation_difference = i64::try_from(actual_cash_change - classified_net)
            .map_err(|_| AccountingError::Integrity)?;

        Ok(CashFlowReport {
            period_start_epoch: start_epoch,
            period_end_epoch: end_epoch,
            opening_cash_micros: opening_cash,
            closing_cash_micros: closing_cash,
            net_income_micros: financials.net_income_micros,
            depreciation_addbacks_micros: depreciation_addbacks,
            working_capital_adjustment_micros: working_capital,
            indirect_operating_cash_flow_micros: indirect_operating,
            direct_operating_cash_flow_micros: direct_net(CashFlowCategory::Operating),
            investing_cash_flow_micros: direct_net(CashFlowCategory::Investing),
            financing_cash_flow_micros: direct_net(CashFlowCategory::Financing),
            unclassified_cash_flow_micros: direct_net(CashFlowCategory::Unclassified),
            reconciliation_difference_micros: reconciliation_difference,
            direct_categories,
        })
    }

    pub fn cost_center_profitability(
        &self,
        start_epoch: i64,
        end_epoch: i64,
    ) -> Result<Vec<CostCenterProfitabilitySummary>, AccountingError> {
        if start_epoch < 0 || start_epoch > end_epoch {
            return Err(AccountingError::InvalidInput);
        }
        let connection = self.connection()?;
        let mut statement = connection.prepare(
            "SELECT cc.cost_center_uuid, cc.code, cc.name,
                    COALESCE(SUM(CASE WHEN h.journal_uuid IS NOT NULL
                        AND a.account_class = 'revenue'
                        THEN l.credit_micros - l.debit_micros ELSE 0 END), 0),
                    COALESCE(SUM(CASE WHEN h.journal_uuid IS NOT NULL
                        AND a.account_class = 'cost_of_goods_sold'
                        THEN l.debit_micros - l.credit_micros ELSE 0 END), 0),
                    COALESCE(SUM(CASE WHEN h.journal_uuid IS NOT NULL
                        AND a.account_class = 'operating_expense'
                        THEN l.debit_micros - l.credit_micros ELSE 0 END), 0)
             FROM wabi_cost_centers cc
             LEFT JOIN wabi_journal_lines l ON l.cost_center_uuid = cc.cost_center_uuid
             LEFT JOIN wabi_chart_of_accounts a ON a.account_uuid = l.account_uuid
             LEFT JOIN wabi_journal_headers h ON h.journal_uuid = l.journal_uuid
                 AND h.transaction_date_epoch BETWEEN ?1 AND ?2
             GROUP BY cc.cost_center_uuid, cc.code, cc.name
             ORDER BY cc.code",
        )?;
        let rows = statement.query_map(params![start_epoch, end_epoch], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, i64>(3)?,
                row.get::<_, i64>(4)?,
                row.get::<_, i64>(5)?,
            ))
        })?;
        let records = rows.collect::<Result<Vec<_>, _>>()?;
        records
            .into_iter()
            .map(|(uuid, code, name, revenue, cogs, expenses)| {
                let net = i64::try_from(
                    i128::from(revenue) - i128::from(cogs) - i128::from(expenses),
                )
                .map_err(|_| AccountingError::Integrity)?;
                Ok(CostCenterProfitabilitySummary {
                    cost_center_uuid: uuid,
                    code,
                    name,
                    revenue_micros: revenue,
                    cost_of_goods_sold_micros: cogs,
                    operating_expense_micros: expenses,
                    net_income_micros: net,
                })
            })
            .collect()
    }

    pub fn submit_expense(
        &self,
        input: ExpenseVoucherInput,
        actor_user_uuid: &str,
    ) -> Result<ExpenseVoucherSummary, AccountingError> {
        parse_uuid(actor_user_uuid)?;
        parse_uuid(&input.vendor_uuid)?;
        parse_uuid(&input.expense_category_account_uuid)?;
        if let Some(cost_center) = &input.cost_center_uuid {
            parse_uuid(cost_center)?;
        }
        let normalized_invoice_number = normalize_invoice_number(&input.external_invoice_number)?;
        if input.transaction_date_epoch < 0
            || input.due_date_epoch < input.transaction_date_epoch
            || input.net_amount_micros < 0
            || input.tax_amount_micros < 0
            || input.withholding_tax_micros < 0
            || input.receipt_image_bytes.len() > MAX_RECEIPT_BYTES
            || input.payment_method.trim().is_empty()
            || input.payment_method.len() > 32
            || input
                .recurrence_cron_expression
                .as_ref()
                .is_some_and(|cron| cron.len() > 120)
        {
            return Err(AccountingError::InvalidInput);
        }
        let total_amount_micros = input
            .net_amount_micros
            .checked_add(input.tax_amount_micros)
            .and_then(|total| total.checked_sub(input.withholding_tax_micros))
            .ok_or(AccountingError::InvalidInput)?;
        if total_amount_micros <= 0 {
            return Err(AccountingError::InvalidInput);
        }
        let hash: [u8; 32] = Sha3_256::digest(&input.receipt_image_bytes).into();
        let perceptual_hash = calculate_perceptual_hash(&input.receipt_image_bytes)?;
        let mut connection = self.connection()?;
        let transaction =
            connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let account_class: String = transaction.query_row(
            "SELECT account_class FROM wabi_chart_of_accounts WHERE account_uuid = ?1",
            [&input.expense_category_account_uuid],
            |row| row.get(0),
        ).optional()?.ok_or(AccountingError::NotFound)?;
        if !matches!(
            parse_account_class(&account_class)?,
            AccountClass::OperatingExpense | AccountClass::CostOfGoodsSold
        ) {
            return Err(AccountingError::InvalidInput);
        }
        let lower_date = input.transaction_date_epoch.saturating_sub(86_400);
        let upper_date = input.transaction_date_epoch.saturating_add(86_400);
        let mut candidates = transaction.prepare(
            "SELECT normalized_invoice_number, total_amount_micros,
                    transaction_date_epoch, receipt_sha3_256, receipt_perceptual_hash
             FROM wabi_expense_vouchers
             WHERE vendor_uuid = ?1 AND total_amount_micros = ?2
               AND transaction_date_epoch BETWEEN ?3 AND ?4
               AND status != 'rejected'",
        )?;
        let rows = candidates.query_map(
            params![
                input.vendor_uuid,
                total_amount_micros,
                lower_date,
                upper_date
            ],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, i64>(2)?,
                    row.get::<_, Vec<u8>>(3)?,
                    row.get::<_, Vec<u8>>(4)?,
                ))
            },
        )?;
        for row in rows {
            let (existing_number, _, _, existing_sha3, existing_phash) = row?;
            let same_digest = existing_sha3.as_slice() == hash.as_slice();
            let same_number = existing_number == normalized_invoice_number;
            let near_image = hamming_distance(&existing_phash, &perceptual_hash)
                .is_some_and(|distance| distance <= 5);
            if same_digest || same_number || near_image {
                return Err(AccountingError::Duplicate);
            }
        }
        drop(candidates);
        let expense_uuid = Uuid::new_v4().to_string();
        let mut nonce = [0_u8; 24];
        OsRng.fill_bytes(&mut nonce);
        let associated_data = receipt_aad(
            &expense_uuid,
            &input.vendor_uuid,
            &normalized_invoice_number,
        );
        let cipher = XChaCha20Poly1305::new_from_slice(&**self.receipt_key)
            .map_err(|_| AccountingError::Receipt)?;
        let ciphertext = cipher
            .encrypt(
                XNonce::from_slice(&nonce),
                Payload {
                    msg: &input.receipt_image_bytes,
                    aad: &associated_data,
                },
            )
            .map_err(|_| AccountingError::Receipt)?;
        let mut encrypted_receipt = Vec::with_capacity(nonce.len() + ciphertext.len());
        encrypted_receipt.extend_from_slice(&nonce);
        encrypted_receipt.extend_from_slice(&ciphertext);
        let created_at = now_epoch_ms();
        transaction.execute(
            "INSERT INTO wabi_expense_vouchers (
                expense_uuid, vendor_uuid, vendor_tax_id, external_invoice_number,
                normalized_invoice_number, expense_category_account_uuid,
                cost_center_uuid, transaction_date_epoch, net_amount_micros,
                tax_amount_micros, withholding_tax_micros, total_amount_micros,
                payment_method, due_date_epoch, recurrence_cron_expression,
                encrypted_receipt_blob, receipt_sha3_256, receipt_perceptual_hash,
                status, submitted_by_user_uuid, created_at_epoch_ms
             ) VALUES (
                ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13,
                ?14, ?15, ?16, ?17, ?18, 'pending_approval', ?19, ?20
             )",
            params![
                expense_uuid,
                input.vendor_uuid,
                input.vendor_tax_id,
                input.external_invoice_number.trim(),
                normalized_invoice_number,
                input.expense_category_account_uuid,
                input.cost_center_uuid,
                input.transaction_date_epoch,
                input.net_amount_micros,
                input.tax_amount_micros,
                input.withholding_tax_micros,
                total_amount_micros,
                input.payment_method.trim(),
                input.due_date_epoch,
                input.recurrence_cron_expression,
                encrypted_receipt,
                hash.as_slice(),
                perceptual_hash.as_slice(),
                actor_user_uuid,
                created_at
            ],
        )?;
        self.append_expense_event_tx(
            &transaction,
            &expense_uuid,
            actor_user_uuid,
            "submitted",
            None,
            created_at,
        )?;
        transaction.commit()?;
        Ok(ExpenseVoucherSummary {
            expense_uuid,
            vendor_uuid: input.vendor_uuid,
            normalized_invoice_number,
            transaction_date_epoch: input.transaction_date_epoch,
            due_date_epoch: input.due_date_epoch,
            total_amount_micros,
            paid_amount_micros: 0,
            status: "pending_approval".to_owned(),
            sha3_receipt_hash: hex::encode(hash),
        })
    }

    pub fn list_expenses(&self, limit: u32) -> Result<Vec<ExpenseVoucherSummary>, AccountingError> {
        if !(1..=500).contains(&limit) {
            return Err(AccountingError::InvalidInput);
        }
        let connection = self.connection()?;
        let mut statement = connection.prepare(
            "SELECT expense_uuid, vendor_uuid, normalized_invoice_number,
                    transaction_date_epoch, due_date_epoch, total_amount_micros,
                    COALESCE((SELECT SUM(p.amount_micros) FROM wabi_expense_payments p
                        WHERE p.expense_uuid = e.expense_uuid), 0),
                    status, receipt_sha3_256
             FROM wabi_expense_vouchers e
             ORDER BY transaction_date_epoch DESC, created_at_epoch_ms DESC LIMIT ?1",
        )?;
        let rows = statement.query_map([limit], |row| {
            Ok(ExpenseVoucherSummary {
                expense_uuid: row.get(0)?,
                vendor_uuid: row.get(1)?,
                normalized_invoice_number: row.get(2)?,
                transaction_date_epoch: row.get(3)?,
                due_date_epoch: row.get(4)?,
                total_amount_micros: row.get(5)?,
                paid_amount_micros: row.get(6)?,
                status: row.get(7)?,
                sha3_receipt_hash: hex::encode(row.get::<_, Vec<u8>>(8)?),
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(AccountingError::from)
    }

    pub fn approve_expense(
        &self,
        expense_uuid: &str,
        actor_user_uuid: &str,
    ) -> Result<(), AccountingError> {
        parse_uuid(expense_uuid)?;
        parse_uuid(actor_user_uuid)?;
        let mut connection = self.connection()?;
        let transaction =
            connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (status, total, vendor, invoice, hash): (String, i64, String, String, Vec<u8>) =
            transaction.query_row(
                "SELECT status, total_amount_micros, vendor_uuid,
                        normalized_invoice_number, receipt_sha3_256
                 FROM wabi_expense_vouchers WHERE expense_uuid = ?1",
                [expense_uuid],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?)),
            ).optional()?.ok_or(AccountingError::NotFound)?;
        if status != "pending_approval" {
            return Err(AccountingError::InvalidInput);
        }
        let signed_payload = serde_json::to_vec(&(
            "wabi/expense-approval/v1",
            expense_uuid,
            &vendor,
            &invoice,
            total,
            &hash,
            actor_user_uuid,
        )).map_err(|_| AccountingError::InvalidInput)?;
        let approval_digest: [u8; 32] = Sha3_256::digest(signed_payload).into();
        let public_key = self
            .signer
            .public_key_sec1()
            .map_err(|_| AccountingError::Signer)?;
        let fingerprint = hex::encode(Sha256::digest(&public_key));
        transaction.execute(
            "INSERT OR IGNORE INTO wabi_accounting_signing_keys (
                public_key_fingerprint, public_key_sec1, registered_at_epoch_ms,
                registered_by_user_uuid
             ) VALUES (?1, ?2, ?3, ?4)",
            params![fingerprint, public_key, now_epoch_ms(), actor_user_uuid],
        )?;
        let registered_key: Vec<u8> = transaction.query_row(
            "SELECT public_key_sec1 FROM wabi_accounting_signing_keys
             WHERE public_key_fingerprint = ?1",
            [&fingerprint],
            |row| row.get(0),
        )?;
        if registered_key != public_key {
            return Err(AccountingError::Integrity);
        }
        let approval_signature = self
            .signer
            .sign_digest(&approval_digest)
            .map_err(|_| AccountingError::Signer)?;
        transaction.execute(
            "UPDATE wabi_expense_vouchers SET status = 'approved',
                approved_by_user_uuid = ?1, approval_cryptographic_sig = ?2,
                approval_public_key_fingerprint = ?3, approved_at_epoch_ms = ?4
             WHERE expense_uuid = ?5 AND status = 'pending_approval'",
            params![
                actor_user_uuid,
                approval_signature,
                fingerprint,
                now_epoch_ms(),
                expense_uuid
            ],
        )?;
        self.append_expense_event_tx(
            &transaction,
            expense_uuid,
            actor_user_uuid,
            "approved",
            Some(&approval_signature),
            now_epoch_ms(),
        )?;
        transaction.commit()?;
        Ok(())
    }

    pub fn post_expense(
        &self,
        expense_uuid: &str,
        actor_user_uuid: &str,
    ) -> Result<JournalSummary, AccountingError> {
        parse_uuid(expense_uuid)?;
        let mut connection = self.connection()?;
        let transaction =
            connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (
            status,
            category_account,
            cost_center,
            transaction_date,
            net,
            tax,
            withholding,
            total,
        ): (String, String, Option<String>, i64, i64, i64, i64, i64) = transaction
            .query_row(
                "SELECT status, expense_category_account_uuid, cost_center_uuid,
                        transaction_date_epoch, net_amount_micros, tax_amount_micros,
                        withholding_tax_micros, total_amount_micros
                 FROM wabi_expense_vouchers WHERE expense_uuid = ?1",
                [expense_uuid],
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
                    ))
                },
            )
            .optional()?
            .ok_or(AccountingError::NotFound)?;
        if status != "approved" {
            return Err(AccountingError::InvalidInput);
        }
        let ap_account = self.account_uuid_by_code_tx(&transaction, "2100")?;
        let input_tax_account = self.account_uuid_by_code_tx(&transaction, "1210")?;
        let withholding_account = self.account_uuid_by_code_tx(&transaction, "2120")?;
        let mut lines = Vec::new();
        if net > 0 {
            lines.push(debit_line(&category_account, cost_center.as_deref(), net));
        }
        if tax > 0 {
            lines.push(debit_line(&input_tax_account, cost_center.as_deref(), tax));
        }
        if total > 0 {
            lines.push(credit_line(&ap_account, cost_center.as_deref(), total));
        }
        if withholding > 0 {
            lines.push(credit_line(&withholding_account, cost_center.as_deref(), withholding));
        }
        let journal = self.post_journal_tx(
            &transaction,
            JournalInput {
                transaction_date_epoch: transaction_date,
                source_module: JournalSource::ExpenseVoucher,
                source_document_uuid: expense_uuid.to_owned(),
                narration: format!("Expense voucher {expense_uuid}"),
                lines,
                reversed_journal_uuid: None,
            },
            actor_user_uuid,
        )?;
        transaction.execute(
            "UPDATE wabi_expense_vouchers SET status = 'posted', journal_uuid = ?1
             WHERE expense_uuid = ?2 AND status = 'approved'",
            params![journal.journal_uuid, expense_uuid],
        )?;
        self.append_expense_event_tx(
            &transaction,
            expense_uuid,
            actor_user_uuid,
            "posted",
            None,
            now_epoch_ms(),
        )?;
        transaction.commit()?;
        Ok(journal)
    }

    pub fn pay_expense(
        &self,
        expense_uuid: &str,
        cash_account_uuid: &str,
        amount_micros: i64,
        payment_epoch: i64,
        actor_user_uuid: &str,
    ) -> Result<JournalSummary, AccountingError> {
        parse_uuid(expense_uuid)?;
        parse_uuid(cash_account_uuid)?;
        parse_uuid(actor_user_uuid)?;
        if amount_micros <= 0 || payment_epoch < 0 {
            return Err(AccountingError::InvalidInput);
        }
        let payment_uuid = Uuid::new_v4().to_string();
        let mut connection = self.connection()?;
        let transaction =
            connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (status, vendor_uuid, outstanding): (String, String, i64) = transaction
            .query_row(
                "SELECT e.status, e.vendor_uuid,
                        e.total_amount_micros - COALESCE(SUM(p.amount_micros), 0)
                 FROM wabi_expense_vouchers e
                 LEFT JOIN wabi_expense_payments p ON p.expense_uuid = e.expense_uuid
                 WHERE e.expense_uuid = ?1 GROUP BY e.expense_uuid",
                [expense_uuid],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?
            .ok_or(AccountingError::NotFound)?;
        let procurement_quarantine: bool = transaction.query_row(
            "SELECT EXISTS(
                SELECT 1 FROM wabi_three_way_match_records
                WHERE vendor_bill_expense_uuid = ?1
                  AND match_status = 'Exception_Quarantined'
             )",
            [expense_uuid],
            |row| row.get(0),
        )?;
        if !matches!(status.as_str(), "posted" | "partially_paid")
            || amount_micros > outstanding
            || procurement_quarantine
        {
            return Err(AccountingError::InvalidInput);
        }
        let cash_account_class: String = transaction.query_row(
            "SELECT account_class FROM wabi_chart_of_accounts WHERE account_uuid = ?1",
            [cash_account_uuid],
            |row| row.get(0),
        ).optional()?.ok_or(AccountingError::NotFound)?;
        if cash_account_class != "asset" {
            return Err(AccountingError::InvalidInput);
        }
        let ap_account = self.account_uuid_by_code_tx(&transaction, "2100")?;
        let lines = vec![
            debit_line(&ap_account, None, amount_micros),
            credit_line(cash_account_uuid, None, amount_micros),
        ];
        let journal = self.post_journal_tx(
            &transaction,
            JournalInput {
                transaction_date_epoch: payment_epoch,
                source_module: JournalSource::ExpenseVoucher,
                source_document_uuid: payment_uuid.clone(),
                narration: format!("Payment for expense {expense_uuid}"),
                lines,
                reversed_journal_uuid: None,
            },
            actor_user_uuid,
        )?;
        transaction.execute(
            "INSERT INTO wabi_expense_payments (
                payment_uuid, expense_uuid, vendor_uuid, amount_micros,
                payment_epoch, journal_uuid, recorded_by_user_uuid
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                payment_uuid,
                expense_uuid,
                vendor_uuid,
                amount_micros,
                payment_epoch,
                journal.journal_uuid,
                actor_user_uuid
            ],
        )?;
        let paid: i64 = transaction.query_row(
            "SELECT COALESCE(SUM(amount_micros), 0) FROM wabi_expense_payments
             WHERE expense_uuid = ?1",
            [expense_uuid],
            |row| row.get(0),
        )?;
        let total: i64 = transaction.query_row(
            "SELECT total_amount_micros FROM wabi_expense_vouchers WHERE expense_uuid = ?1",
            [expense_uuid],
            |row| row.get(0),
        )?;
        let next_status = if paid == total { "paid" } else { "partially_paid" };
        transaction.execute(
            "UPDATE wabi_expense_vouchers SET status = ?1 WHERE expense_uuid = ?2",
            params![next_status, expense_uuid],
        )?;
        self.append_expense_event_tx(
            &transaction,
            expense_uuid,
            actor_user_uuid,
            "payment_recorded",
            None,
            now_epoch_ms(),
        )?;
        transaction.commit()?;
        Ok(journal)
    }

    fn append_expense_event_tx(
        &self,
        transaction: &Transaction<'_>,
        expense_uuid: &str,
        actor_user_uuid: &str,
        action: &str,
        signature: Option<&[u8]>,
        timestamp: i64,
    ) -> Result<(), AccountingError> {
        let event_uuid = Uuid::new_v4().to_string();
        let payload = serde_json::to_vec(&(
            &event_uuid,
            expense_uuid,
            actor_user_uuid,
            action,
            timestamp,
            signature,
        )).map_err(|_| AccountingError::InvalidInput)?;
        let event_mac = *blake3::keyed_hash(&**self.ledger_key, &payload).as_bytes();
        transaction.execute(
            "INSERT INTO wabi_expense_events (
                event_uuid, expense_uuid, actor_user_uuid, action,
                timestamp_epoch_ms, signature_blob, event_mac
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                event_uuid,
                expense_uuid,
                actor_user_uuid,
                action,
                timestamp,
                signature,
                event_mac.as_slice()
            ],
        )?;
        Ok(())
    }

    fn account_uuid_by_code_tx(
        &self,
        transaction: &Transaction<'_>,
        account_code: &str,
    ) -> Result<String, AccountingError> {
        transaction
            .query_row(
                "SELECT account_uuid FROM wabi_chart_of_accounts WHERE account_code = ?1",
                [account_code],
                |row| row.get(0),
            )
            .optional()?
            .ok_or(AccountingError::Integrity)
    }

    pub fn post_pos_invoice(
        &self,
        invoice_uuid: &str,
        actor_user_uuid: &str,
    ) -> Result<JournalSummary, AccountingError> {
        let mut connection = self.connection()?;
        let transaction =
            connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let journal = self.post_pos_invoice_tx(&transaction, invoice_uuid, actor_user_uuid)?;
        transaction.commit()?;
        Ok(journal)
    }

    pub(crate) fn post_pos_invoice_tx(
        &self,
        transaction: &Transaction<'_>,
        invoice_uuid: &str,
        actor_user_uuid: &str,
    ) -> Result<JournalSummary, AccountingError> {
        parse_uuid(invoice_uuid)?;
        if let Some(existing) = self.existing_source_journal_tx(
            transaction,
            JournalSource::PosSettlement,
            invoice_uuid,
        )? {
            return Ok(existing);
        }
        let (invoice_type, date, taxable, tax, balance): (String, i64, i64, i64, i64) =
            transaction
                .query_row(
                    "SELECT invoice_type, created_at_epoch_ms / 1000,
                            net_taxable_micros, total_tax_micros, balance_due_micros
                     FROM wabi_invoices WHERE invoice_uuid = ?1",
                    [invoice_uuid],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?)),
                )
                .optional()?
                .ok_or(AccountingError::NotFound)?;
        let mut payment_stmt = transaction.prepare(
            "SELECT tender_type, payment_direction, SUM(amount_in_base_currency_micros)
             FROM wabi_payments WHERE invoice_uuid = ?1
             GROUP BY tender_type, payment_direction",
        )?;
        let payment_rows = payment_stmt.query_map([invoice_uuid], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)?,
            ))
        })?;
        let mut cash = 0_i128;
        let mut clearing = 0_i128;
        let mut gift_card = 0_i128;
        let mut loyalty = 0_i128;
        for row in payment_rows {
            let (tender, direction, amount) = row?;
            if direction == "claim" {
                continue;
            }
            let signed = if direction == "refund" { -i128::from(amount) } else { i128::from(amount) };
            if tender == "cash" {
                cash += signed;
            } else if tender == "store_credit" {
                gift_card += signed;
            } else if tender == "loyalty_redemption" {
                loyalty += signed;
            } else {
                clearing += signed;
            }
        }
        drop(payment_stmt);
        let cash_account = self.account_uuid_by_code_tx(transaction, "1110")?;
        let clearing_account = self.account_uuid_by_code_tx(transaction, "1120")?;
        let gift_liability_account = self.account_uuid_by_code_tx(transaction, "2160")?;
        let loyalty_liability_account = self.account_uuid_by_code_tx(transaction, "2170")?;
        let receivable_account = self.account_uuid_by_code_tx(transaction, "1130")?;
        let revenue_account = self.account_uuid_by_code_tx(transaction, "4100")?;
        let tax_account = self.account_uuid_by_code_tx(transaction, "2110")?;
        let refund_payable_account = self.account_uuid_by_code_tx(transaction, "2230")?;
        let mut lines = Vec::new();
        let is_credit_note = invoice_type == "credit_note_return";
        if is_credit_note {
            push_signed_line(&mut lines, &revenue_account, None, i128::from(taxable))?;
            push_signed_line(&mut lines, &tax_account, None, i128::from(tax))?;
            push_signed_line(&mut lines, &cash_account, None, cash)?;
            push_signed_line(&mut lines, &clearing_account, None, clearing)?;
            push_signed_line(&mut lines, &gift_liability_account, None, gift_card)?;
            push_signed_line(&mut lines, &loyalty_liability_account, None, loyalty)?;
            push_signed_line(
                &mut lines,
                &refund_payable_account,
                None,
                -i128::from(balance),
            )?;
        } else {
            push_signed_line(&mut lines, &cash_account, None, cash)?;
            push_signed_line(&mut lines, &clearing_account, None, clearing)?;
            push_signed_line(&mut lines, &gift_liability_account, None, gift_card)?;
            push_signed_line(&mut lines, &loyalty_liability_account, None, loyalty)?;
            push_signed_line(&mut lines, &receivable_account, None, i128::from(balance))?;
            push_signed_line(&mut lines, &revenue_account, None, -i128::from(taxable))?;
            push_signed_line(&mut lines, &tax_account, None, -i128::from(tax))?;
        }
        let cogs: i64 = transaction.query_row(
            "SELECT COALESCE(SUM(historical_cogs_micros), 0)
             FROM wabi_invoice_lines WHERE invoice_uuid = ?1",
            [invoice_uuid],
            |row| row.get(0),
        )?;
        if cogs > 0 && !is_credit_note {
            let cogs_account = self.account_uuid_by_code_tx(transaction, "5100")?;
            let inventory_account = self.account_uuid_by_code_tx(transaction, "1200")?;
            lines.push(debit_line(&cogs_account, None, cogs));
            lines.push(credit_line(&inventory_account, None, cogs));
        }
        let journal = self.post_journal_tx(
            transaction,
            JournalInput {
                transaction_date_epoch: date,
                source_module: JournalSource::PosSettlement,
                source_document_uuid: invoice_uuid.to_owned(),
                narration: format!("POS invoice {invoice_uuid}"),
                lines,
                reversed_journal_uuid: None,
            },
            actor_user_uuid,
        )?;
        Ok(journal)
    }

    pub fn post_inventory_movement(
        &self,
        movement_uuid: &str,
        actor_user_uuid: &str,
    ) -> Result<JournalSummary, AccountingError> {
        parse_uuid(movement_uuid)?;
        let mut connection = self.connection()?;
        let transaction =
            connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some(existing) = self.existing_source_journal_tx(
            &transaction,
            JournalSource::InventoryCogsBackflush,
            movement_uuid,
        )? {
            transaction.commit()?;
            return Ok(existing);
        }
        let (kind, delta, cost, date): (String, i64, i64, i64) = transaction
            .query_row(
                "SELECT movement_type, delta_qty_micros,
                        moving_average_cost_snapshot_micros, timestamp_epoch_ms / 1000
                 FROM wabi_stock_movements WHERE movement_uuid = ?1",
                [movement_uuid],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .optional()?
            .ok_or(AccountingError::NotFound)?;
        if !matches!(
            kind.as_str(),
            "purchase_receipt"
                | "sale_deduction"
                | "service_backbar_consumption"
                | "shrinkage_adjustment"
                | "return_in"
        ) {
            return Err(AccountingError::InvalidInput);
        }
        let amount = i64::try_from(
            i128::from(delta.unsigned_abs())
                .checked_mul(i128::from(cost))
                .ok_or(AccountingError::InvalidInput)?
                / i128::from(ACCOUNTING_SCALE),
        )
        .map_err(|_| AccountingError::InvalidInput)?;
        let inventory_account = self.account_uuid_by_code_tx(&transaction, "1200")?;
        let lines = if kind == "purchase_receipt" {
            let ap_account = self.account_uuid_by_code_tx(&transaction, "2100")?;
            vec![
                debit_line(&inventory_account, None, amount),
                credit_line(&ap_account, None, amount),
            ]
        } else {
            let cogs_account = self.account_uuid_by_code_tx(&transaction, "5100")?;
            if kind == "return_in" || delta > 0 {
            vec![
                debit_line(&inventory_account, None, amount),
                credit_line(&cogs_account, None, amount),
            ]
            } else {
                vec![
                    debit_line(&cogs_account, None, amount),
                    credit_line(&inventory_account, None, amount),
                ]
            }
        };
        let journal = self.post_journal_tx(
            &transaction,
            JournalInput {
                transaction_date_epoch: date,
                source_module: JournalSource::InventoryCogsBackflush,
                source_document_uuid: movement_uuid.to_owned(),
                narration: format!("Inventory movement {movement_uuid}: {kind}"),
                lines,
                reversed_journal_uuid: None,
            },
            actor_user_uuid,
        )?;
        transaction.commit()?;
        Ok(journal)
    }

    pub fn record_ar_receipt(
        &self,
        source_document_uuid: &str,
        receivable_account_uuid: &str,
        bank_account_uuid: &str,
        amount_micros: i64,
        transaction_date_epoch: i64,
        actor_user_uuid: &str,
    ) -> Result<JournalSummary, AccountingError> {
        parse_uuid(source_document_uuid)?;
        parse_uuid(receivable_account_uuid)?;
        parse_uuid(bank_account_uuid)?;
        if amount_micros <= 0 {
            return Err(AccountingError::InvalidInput);
        }
        self.post_journal(
            JournalInput {
                transaction_date_epoch,
                source_module: JournalSource::InsuranceReimbursement,
                source_document_uuid: source_document_uuid.to_owned(),
                narration: "Accounts receivable reimbursement".to_owned(),
                lines: vec![
                    debit_line(bank_account_uuid, None, amount_micros),
                    credit_line(receivable_account_uuid, None, amount_micros),
                ],
                reversed_journal_uuid: None,
            },
            actor_user_uuid,
        )
    }

    pub fn reverse_journal(
        &self,
        journal_uuid: &str,
        transaction_date_epoch: i64,
        actor_user_uuid: &str,
    ) -> Result<JournalSummary, AccountingError> {
        parse_uuid(journal_uuid)?;
        let connection = self.connection()?;
        let already_reversed: bool = connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM wabi_journal_headers
             WHERE reversed_journal_uuid = ?1)",
            [journal_uuid],
            |row| row.get(0),
        )?;
        if already_reversed {
            return Err(AccountingError::Duplicate);
        }
        let mut statement = connection.prepare(
            "SELECT l.account_uuid, l.cost_center_uuid, l.party_uuid,
                    l.credit_micros, l.debit_micros, l.tax_jurisdiction_code
             FROM wabi_journal_lines l
             WHERE l.journal_uuid = ?1 ORDER BY l.line_number",
        )?;
        let rows = statement.query_map([journal_uuid], |row| {
            Ok(JournalLineInput {
                account_uuid: row.get(0)?,
                cost_center_uuid: row.get(1)?,
                party_uuid: row.get(2)?,
                debit_micros: row.get(3)?,
                credit_micros: row.get(4)?,
                tax_jurisdiction_code: row.get(5)?,
            })
        })?;
        let lines = rows.collect::<Result<Vec<_>, _>>()?;
        drop(statement);
        drop(connection);
        if lines.is_empty() {
            return Err(AccountingError::NotFound);
        }
        let reversal_doc_uuid = Uuid::new_v4().to_string();
        self.post_journal(
            JournalInput {
                transaction_date_epoch,
                source_module: JournalSource::ReversalEntry,
                source_document_uuid: reversal_doc_uuid,
                narration: format!("Reversal of journal {journal_uuid}"),
                lines,
                reversed_journal_uuid: Some(journal_uuid.to_owned()),
            },
            actor_user_uuid,
        )
    }

    fn existing_source_journal_tx(
        &self,
        transaction: &Transaction<'_>,
        source: JournalSource,
        document_uuid: &str,
    ) -> Result<Option<JournalSummary>, AccountingError> {
        let journal_uuid: Option<String> = transaction
            .query_row(
                "SELECT journal_uuid FROM wabi_journal_headers
                 WHERE source_module = ?1 AND source_document_uuid = ?2",
                params![source.as_db(), document_uuid],
                |row| row.get(0),
            )
            .optional()?;
        match journal_uuid {
            Some(journal_uuid) => {
                let summary = transaction.query_row(
                    "SELECT h.journal_uuid, h.monotonic_entry_number, h.accounting_period_id,
                            h.transaction_date_epoch, h.source_module, h.narration,
                            SUM(l.debit_micros), SUM(l.credit_micros),
                            h.merkle_leaf_hash, h.merkle_root_snapshot
                     FROM wabi_journal_headers h
                     JOIN wabi_journal_lines l ON l.journal_uuid = h.journal_uuid
                     WHERE h.journal_uuid = ?1 GROUP BY h.journal_uuid",
                    [&journal_uuid],
                    |row| {
                        Ok(JournalSummary {
                            journal_uuid: row.get(0)?,
                            monotonic_entry_number: row.get(1)?,
                            accounting_period_id: row.get(2)?,
                            transaction_date_epoch: row.get(3)?,
                            source_module: row.get(4)?,
                            narration: row.get(5)?,
                            debit_total_micros: row.get(6)?,
                            credit_total_micros: row.get(7)?,
                            merkle_leaf_hash: hex::encode(row.get::<_, Vec<u8>>(8)?),
                            merkle_root_snapshot: hex::encode(row.get::<_, Vec<u8>>(9)?),
                        })
                    },
                )?;
                Ok(Some(summary))
            }
            None => Ok(None),
        }
    }

    pub fn create_fixed_asset(
        &self,
        input: FixedAssetInput,
        actor_user_uuid: &str,
    ) -> Result<FixedAssetSummary, AccountingError> {
        parse_uuid(actor_user_uuid)?;
        validate_account_text(&input.asset_tag, 80)?;
        validate_account_text(&input.name, 200)?;
        parse_uuid(&input.depreciation_expense_account_uuid)?;
        parse_uuid(&input.accumulated_depreciation_account_uuid)?;
        if let Some(resource_uuid) = &input.assigned_resource_uuid {
            parse_uuid(resource_uuid)?;
        }
        if let Some(cost_center_uuid) = &input.cost_center_uuid {
            parse_uuid(cost_center_uuid)?;
        }
        if input.acquisition_date_epoch < 0
            || input.acquisition_cost_micros <= 0
            || input.salvage_value_micros < 0
            || input.salvage_value_micros > input.acquisition_cost_micros
            || input.useful_life_months == 0
            || input.useful_life_months > 1200
            || (input.depreciation_method == DepreciationMethod::UnitsOfProduction
                && input.total_capacity_units.map_or(true, |capacity| capacity <= 0))
            || input.total_capacity_units.is_some_and(|capacity| capacity <= 0)
        {
            return Err(AccountingError::InvalidInput);
        }
        let asset_uuid = Uuid::new_v4().to_string();
        let acquisition_cost = input.acquisition_cost_micros;
        let mut connection = self.connection()?;
        let transaction =
            connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        transaction.execute(
            "INSERT INTO wabi_fixed_assets (
                asset_uuid, asset_tag, name, serial_number, assigned_resource_uuid,
                acquisition_date_epoch, acquisition_cost_micros, salvage_value_micros,
                useful_life_months, depreciation_method, total_capacity_units,
                accumulated_units_produced, accumulated_depreciation_micros,
                net_book_value_micros, depreciation_expense_account_uuid,
                accumulated_depreciation_account_uuid, cost_center_uuid, status_enum
             ) VALUES (
                ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, 0, 0, ?7, ?12, ?13, ?14, 'active'
             )",
            params![
                asset_uuid,
                input.asset_tag.trim(),
                input.name.trim(),
                input.serial_number,
                input.assigned_resource_uuid,
                input.acquisition_date_epoch,
                acquisition_cost,
                input.salvage_value_micros,
                input.useful_life_months,
                input.depreciation_method.as_db(),
                input.total_capacity_units,
                input.depreciation_expense_account_uuid,
                input.accumulated_depreciation_account_uuid,
                input.cost_center_uuid
            ],
        )?;
        let fixed_asset_account = self.account_uuid_by_code_tx(&transaction, "1500")?;
        let ap_account = self.account_uuid_by_code_tx(&transaction, "2100")?;
        let acquisition_date = input.acquisition_date_epoch;
        let journal = self.post_journal_tx(
            &transaction,
            JournalInput {
                transaction_date_epoch: acquisition_date,
                source_module: JournalSource::VendorBill,
                source_document_uuid: asset_uuid.clone(),
                narration: format!("Fixed asset acquisition {}", input.asset_tag),
                lines: vec![
                    debit_line(
                        &fixed_asset_account,
                        input.cost_center_uuid.as_deref(),
                        acquisition_cost,
                    ),
                    credit_line(
                        &ap_account,
                        input.cost_center_uuid.as_deref(),
                        acquisition_cost,
                    ),
                ],
                reversed_journal_uuid: None,
            },
            actor_user_uuid,
        )?;
        transaction.execute(
            "UPDATE wabi_fixed_assets SET acquisition_journal_uuid = ?1
             WHERE asset_uuid = ?2",
            params![journal.journal_uuid, asset_uuid],
        )?;
        transaction.commit()?;
        Ok(FixedAssetSummary {
            asset_uuid,
            asset_tag: input.asset_tag,
            name: input.name,
            acquisition_cost_micros: acquisition_cost,
            accumulated_depreciation_micros: 0,
            net_book_value_micros: acquisition_cost,
            useful_life_months: input.useful_life_months,
            depreciation_method: input.depreciation_method,
            status: "active".to_owned(),
        })
    }

    pub fn list_fixed_assets(&self) -> Result<Vec<FixedAssetSummary>, AccountingError> {
        let connection = self.connection()?;
        let mut statement = connection.prepare(
            "SELECT asset_uuid, asset_tag, name, acquisition_cost_micros,
                    accumulated_depreciation_micros, net_book_value_micros,
                    useful_life_months, depreciation_method, status_enum
             FROM wabi_fixed_assets ORDER BY acquisition_date_epoch DESC",
        )?;
        let rows = statement.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, i64>(3)?,
                row.get::<_, i64>(4)?,
                row.get::<_, i64>(5)?,
                row.get::<_, u32>(6)?,
                row.get::<_, String>(7)?,
                row.get::<_, String>(8)?,
            ))
        })?;
        let mut assets = Vec::new();
        for row in rows {
            let (asset_uuid, asset_tag, name, cost, accumulated, book, life, method, status) = row?;
            assets.push(FixedAssetSummary {
                asset_uuid,
                asset_tag,
                name,
                acquisition_cost_micros: cost,
                accumulated_depreciation_micros: accumulated,
                net_book_value_micros: book,
                useful_life_months: life,
                depreciation_method: DepreciationMethod::from_db(&method)?,
                status,
            });
        }
        Ok(assets)
    }

    pub fn run_monthly_depreciation(
        &self,
        accounting_period_id: &str,
        usage_units_by_asset: HashMap<String, i64>,
        actor_user_uuid: &str,
    ) -> Result<Vec<DepreciationResult>, AccountingError> {
        parse_uuid(actor_user_uuid)?;
        let (period_start, period_end) = period_bounds(accounting_period_id)?;
        let period_epoch = period_end;
        let mut connection = self.connection()?;
        let transaction =
            connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        self.ensure_open_period_tx(&transaction, accounting_period_id)?;
        let mut statement = transaction.prepare(
            "SELECT asset_uuid, acquisition_date_epoch, acquisition_cost_micros,
                    salvage_value_micros, useful_life_months, depreciation_method,
                    accumulated_depreciation_micros, net_book_value_micros,
                    total_capacity_units, accumulated_units_produced,
                    depreciation_expense_account_uuid,
                    accumulated_depreciation_account_uuid, cost_center_uuid, asset_tag
             FROM wabi_fixed_assets WHERE status_enum = 'active'
               AND acquisition_date_epoch <= ?1",
        )?;
        let rows = statement.query_map([period_end], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, i64>(2)?,
                row.get::<_, i64>(3)?,
                row.get::<_, u32>(4)?,
                row.get::<_, String>(5)?,
                row.get::<_, i64>(6)?,
                row.get::<_, i64>(7)?,
                row.get::<_, Option<i64>>(8)?,
                row.get::<_, i64>(9)?,
                row.get::<_, String>(10)?,
                row.get::<_, String>(11)?,
                row.get::<_, Option<String>>(12)?,
                row.get::<_, String>(13)?,
            ))
        })?;
        let assets = rows.collect::<Result<Vec<_>, _>>()?;
        drop(statement);
        let mut results = Vec::new();
        for (
            asset_uuid,
            acquired,
            cost,
            salvage,
            life,
            method_string,
            accumulated,
            book,
            capacity,
            accumulated_units,
            expense_account,
            contra_account,
            cost_center,
            asset_tag,
        ) in assets
        {
            let already_posted: bool = transaction.query_row(
                "SELECT EXISTS(SELECT 1 FROM wabi_asset_depreciation
                 WHERE asset_uuid = ?1 AND accounting_period_id = ?2)",
                params![asset_uuid, accounting_period_id],
                |row| row.get(0),
            )?;
            if already_posted {
                continue;
            }
            let acquisition_date = chrono::DateTime::from_timestamp(acquired, 0)
                .ok_or(AccountingError::Integrity)?;
            let period_date = chrono::DateTime::from_timestamp(period_start, 0)
                .ok_or(AccountingError::Integrity)?;
            let elapsed = (period_date.year() - acquisition_date.year()) * 12
                + (period_date.month() as i32 - acquisition_date.month() as i32)
                + 1;
            if elapsed <= 0 || elapsed > life as i32 {
                continue;
            }
            let method = DepreciationMethod::from_db(&method_string)?;
            let units = usage_units_by_asset.get(&asset_uuid).copied().unwrap_or(0);
            let new_accumulated_units = accumulated_units
                .checked_add(units)
                .ok_or(AccountingError::InvalidInput)?;
            if method == DepreciationMethod::UnitsOfProduction
                && capacity.is_some_and(|maximum| new_accumulated_units > maximum)
            {
                return Err(AccountingError::InvalidInput);
            }
            let amount = calculate_depreciation_micros(
                method,
                cost,
                salvage,
                life,
                elapsed as u32,
                accumulated,
                units,
                capacity,
            )?;
            if amount == 0 {
                continue;
            }
            let depreciation_uuid = Uuid::new_v4().to_string();
            let journal = self.post_journal_tx(
                &transaction,
                JournalInput {
                    transaction_date_epoch: period_epoch,
                    source_module: JournalSource::AssetDepreciation,
                    source_document_uuid: depreciation_uuid.clone(),
                    narration: format!("Monthly depreciation: {asset_tag}"),
                    lines: vec![
                        debit_line(&expense_account, cost_center.as_deref(), amount),
                        credit_line(&contra_account, cost_center.as_deref(), amount),
                    ],
                    reversed_journal_uuid: None,
                },
                actor_user_uuid,
            )?;
            let new_accumulated = accumulated
                .checked_add(amount)
                .ok_or(AccountingError::InvalidInput)?;
            let new_book = cost
                .checked_sub(new_accumulated)
                .ok_or(AccountingError::Integrity)?;
            transaction.execute(
                "INSERT INTO wabi_asset_depreciation (
                    depreciation_uuid, asset_uuid, accounting_period_id,
                    units_produced, depreciation_micros, journal_uuid,
                    posted_by_user_uuid, posted_at_epoch_ms
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![
                    depreciation_uuid,
                    asset_uuid,
                    accounting_period_id,
                    units,
                    amount,
                    journal.journal_uuid,
                    actor_user_uuid,
                    now_epoch_ms()
                ],
            )?;
            transaction.execute(
                "UPDATE wabi_fixed_assets SET
                    accumulated_depreciation_micros = ?1,
                    net_book_value_micros = ?2,
                    accumulated_units_produced = ?3,
                    status_enum = CASE WHEN ?2 <= salvage_value_micros
                        THEN 'fully_depreciated' ELSE status_enum END
                 WHERE asset_uuid = ?4",
                params![new_accumulated, new_book, new_accumulated_units, asset_uuid],
            )?;
            results.push(DepreciationResult {
                asset_uuid,
                period_id: accounting_period_id.to_owned(),
                units_produced: units,
                depreciation_micros: amount,
                net_book_value_micros: new_book,
                journal_uuid: journal.journal_uuid,
            });
        }
        transaction.commit()?;
        Ok(results)
    }

    pub fn seal_period(
        &self,
        accounting_period_id: &str,
        actor_user_uuid: &str,
    ) -> Result<MerkleSeal, AccountingError> {
        parse_uuid(actor_user_uuid)?;
        let mut connection = self.connection()?;
        let transaction =
            connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let status: String = transaction.query_row(
            "SELECT status FROM wabi_accounting_periods WHERE accounting_period_id = ?1",
            [accounting_period_id],
            |row| row.get(0),
        ).optional()?.ok_or(AccountingError::NotFound)?;
        if status != "open" {
            return Err(AccountingError::PeriodClosed);
        }
        self.verify_period_journal_leaves_tx(&transaction, accounting_period_id)?;
        let leaves = self.period_leaves_tx(&transaction, accounting_period_id)?;
        let root = merkle_root(&leaves);
        let signature = self.signer.sign_digest(&root).map_err(|_| AccountingError::Signer)?;
        let public_key = self.signer.public_key_sec1().map_err(|_| AccountingError::Signer)?;
        let fingerprint = hex::encode(Sha256::digest(&public_key));
        transaction.execute(
            "INSERT OR IGNORE INTO wabi_accounting_signing_keys (
                public_key_fingerprint, public_key_sec1, registered_at_epoch_ms,
                registered_by_user_uuid
             ) VALUES (?1, ?2, ?3, ?4)",
            params![fingerprint, public_key, now_epoch_ms(), actor_user_uuid],
        )?;
        let existing_key: Vec<u8> = transaction.query_row(
            "SELECT public_key_sec1 FROM wabi_accounting_signing_keys
             WHERE public_key_fingerprint = ?1",
            [&fingerprint],
            |row| row.get(0),
        )?;
        if existing_key != public_key {
            return Err(AccountingError::Integrity);
        }
        transaction.execute(
            "UPDATE wabi_accounting_periods SET status = 'sealed',
                signed_merkle_root = ?1, merkle_root_signature = ?2,
                public_key_fingerprint = ?3, sealed_by_user_uuid = ?4,
                sealed_at_epoch_ms = ?5
             WHERE accounting_period_id = ?6 AND status = 'open'",
            params![
                root.as_slice(),
                signature,
                fingerprint,
                actor_user_uuid,
                now_epoch_ms(),
                accounting_period_id
            ],
        )?;
        transaction.commit()?;
        Ok(MerkleSeal {
            accounting_period_id: accounting_period_id.to_owned(),
            root_sha3_256: hex::encode(root),
            signature_der_hex: hex::encode(signature),
            journal_count: leaves.len(),
        })
    }

    pub fn verify_period(&self, accounting_period_id: &str) -> Result<MerkleSeal, AccountingError> {
        let connection = self.connection()?;
        let (stored_root, signature, fingerprint, status): (Vec<u8>, Vec<u8>, String, String) =
            connection.query_row(
                "SELECT signed_merkle_root, merkle_root_signature,
                        public_key_fingerprint, status
                 FROM wabi_accounting_periods WHERE accounting_period_id = ?1",
                [accounting_period_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            ).optional()?.ok_or(AccountingError::NotFound)?;
        if status != "sealed" {
            return Err(AccountingError::PeriodClosed);
        }
        let leaves = self.period_leaves_connection(&connection, accounting_period_id)?;
        let root = merkle_root(&leaves);
        if stored_root.as_slice() != root.as_slice() {
            return Err(AccountingError::Integrity);
        }
        self.verify_period_journal_leaves_connection(&connection, accounting_period_id)?;
        let public_key: Vec<u8> = connection.query_row(
            "SELECT public_key_sec1 FROM wabi_accounting_signing_keys
             WHERE public_key_fingerprint = ?1",
            [&fingerprint],
            |row| row.get(0),
        )?;
        verify_prehash(&public_key, &root, &signature)?;
        Ok(MerkleSeal {
            accounting_period_id: accounting_period_id.to_owned(),
            root_sha3_256: hex::encode(root),
            signature_der_hex: hex::encode(signature),
            journal_count: leaves.len(),
        })
    }

    pub fn merkle_proof(
        &self,
        accounting_period_id: &str,
        journal_uuid: &str,
    ) -> Result<MerkleProof, AccountingError> {
        parse_uuid(journal_uuid)?;
        let connection = self.connection()?;
        let leaves = self.period_leaves_connection(&connection, accounting_period_id)?;
        let index: usize = connection
            .query_row(
                "SELECT (
                    SELECT COUNT(*) FROM wabi_journal_headers prior
                    WHERE prior.accounting_period_id = h.accounting_period_id
                      AND prior.monotonic_entry_number < h.monotonic_entry_number
                 )
                 FROM wabi_journal_headers h
                 WHERE h.journal_uuid = ?2 AND h.accounting_period_id = ?1",
                params![accounting_period_id, journal_uuid],
                |row| row.get::<_, i64>(0).map(|value| value as usize),
            )
            .optional()?
            .ok_or(AccountingError::NotFound)?;
        let leaf = *leaves.get(index).ok_or(AccountingError::NotFound)?;
        let mut siblings = Vec::new();
        let mut level = leaves;
        let mut position = index;
        while level.len() > 1 {
            let sibling_index = if position % 2 == 0 {
                (position + 1).min(level.len() - 1)
            } else {
                position - 1
            };
            siblings.push(MerkleSibling {
                hash: hex::encode(level[sibling_index]),
                is_left: sibling_index < position,
            });
            let mut next = Vec::with_capacity(level.len().div_ceil(2));
            for pair in level.chunks(2) {
                let right = pair.get(1).unwrap_or(&pair[0]);
                let mut hasher = Sha3_256::new();
                hasher.update(pair[0]);
                hasher.update(right);
                next.push(hasher.finalize().into());
            }
            position /= 2;
            level = next;
        }
        Ok(MerkleProof {
            journal_uuid: journal_uuid.to_owned(),
            leaf_hash: hex::encode(leaf),
            root_hash: hex::encode(level[0]),
            siblings,
        })
    }

    fn verify_period_journal_leaves_tx(
        &self,
        transaction: &Transaction<'_>,
        period_id: &str,
    ) -> Result<(), AccountingError> {
        let mut headers = transaction.prepare(
            "SELECT journal_uuid, monotonic_entry_number, transaction_date_epoch,
                    posted_timestamp_ms, source_module, source_document_uuid,
                    narration, created_by_user_uuid, reversed_journal_uuid, merkle_leaf_hash
             FROM wabi_journal_headers WHERE accounting_period_id = ?1
             ORDER BY monotonic_entry_number",
        )?;
        let rows = headers.query_map([period_id], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, i64>(2)?,
                row.get::<_, i64>(3)?,
                row.get::<_, String>(4)?,
                row.get::<_, String>(5)?,
                row.get::<_, String>(6)?,
                row.get::<_, String>(7)?,
                row.get::<_, Option<String>>(8)?,
                row.get::<_, Vec<u8>>(9)?,
            ))
        })?;
        let records = rows.collect::<Result<Vec<_>, _>>()?;
        drop(headers);
        for (uuid, sequence, date, posted, source, source_doc, narration, created_by, reversed, leaf) in records {
            let lines = load_journal_lines_tx(transaction, &uuid)?;
            let canonical_lines = lines
                .iter()
                .map(|line| JournalLineInput {
                    account_uuid: line.account_uuid.clone(),
                    cost_center_uuid: line.cost_center_uuid.clone(),
                    party_uuid: line.party_uuid.clone(),
                    debit_micros: line.debit_micros,
                    credit_micros: line.credit_micros,
                    tax_jurisdiction_code: line.tax_jurisdiction_code.clone(),
                })
                .collect::<Vec<_>>();
            let canonical = serde_json::to_vec(&CanonicalJournal {
                journal_uuid: &uuid,
                entry_number: sequence,
                period_id,
                transaction_date_epoch: date,
                posted_timestamp_ms: posted,
                source_module: &source,
                source_document_uuid: &source_doc,
                narration: &narration,
                created_by_user_uuid: &created_by,
                reversed_journal_uuid: reversed.as_deref(),
                lines: &canonical_lines,
            }).map_err(|_| AccountingError::Integrity)?;
            let recalculated: [u8; 32] = Sha3_256::digest(canonical).into();
            if leaf.as_slice() != recalculated.as_slice() {
                return Err(AccountingError::Integrity);
            }
        }
        let leaves = self.period_leaves_tx(transaction, period_id)?;
        verify_merkle_state(transaction, period_id, &leaves)
    }

    fn verify_period_journal_leaves_connection(
        &self,
        connection: &Connection,
        period_id: &str,
    ) -> Result<(), AccountingError> {
        let mut headers = connection.prepare(
            "SELECT journal_uuid, monotonic_entry_number, transaction_date_epoch,
                    posted_timestamp_ms, source_module, source_document_uuid,
                    narration, created_by_user_uuid, reversed_journal_uuid, merkle_leaf_hash
             FROM wabi_journal_headers WHERE accounting_period_id = ?1
             ORDER BY monotonic_entry_number",
        )?;
        let rows = headers.query_map([period_id], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, i64>(2)?,
                row.get::<_, i64>(3)?,
                row.get::<_, String>(4)?,
                row.get::<_, String>(5)?,
                row.get::<_, String>(6)?,
                row.get::<_, String>(7)?,
                row.get::<_, Option<String>>(8)?,
                row.get::<_, Vec<u8>>(9)?,
            ))
        })?;
        let records = rows.collect::<Result<Vec<_>, _>>()?;
        drop(headers);
        for (uuid, sequence, date, posted, source, source_doc, narration, created_by, reversed, leaf) in records {
            let lines = load_journal_lines_connection(connection, &uuid)?;
            let canonical_lines = lines
                .iter()
                .map(|line| JournalLineInput {
                    account_uuid: line.account_uuid.clone(),
                    cost_center_uuid: line.cost_center_uuid.clone(),
                    party_uuid: line.party_uuid.clone(),
                    debit_micros: line.debit_micros,
                    credit_micros: line.credit_micros,
                    tax_jurisdiction_code: line.tax_jurisdiction_code.clone(),
                })
                .collect::<Vec<_>>();
            let canonical = serde_json::to_vec(&CanonicalJournal {
                journal_uuid: &uuid,
                entry_number: sequence,
                period_id,
                transaction_date_epoch: date,
                posted_timestamp_ms: posted,
                source_module: &source,
                source_document_uuid: &source_doc,
                narration: &narration,
                created_by_user_uuid: &created_by,
                reversed_journal_uuid: reversed.as_deref(),
                lines: &canonical_lines,
            }).map_err(|_| AccountingError::Integrity)?;
            let recalculated: [u8; 32] = Sha3_256::digest(canonical).into();
            if leaf.as_slice() != recalculated.as_slice() {
                return Err(AccountingError::Integrity);
            }
        }
        let leaves = self.period_leaves_connection(connection, period_id)?;
        verify_merkle_state(connection, period_id, &leaves)
    }

    fn period_leaves_connection(
        &self,
        connection: &Connection,
        period_id: &str,
    ) -> Result<Vec<[u8; 32]>, AccountingError> {
        let mut statement = connection.prepare(
            "SELECT merkle_leaf_hash FROM wabi_journal_headers
             WHERE accounting_period_id = ?1 ORDER BY monotonic_entry_number",
        )?;
        let rows = statement.query_map([period_id], |row| row.get::<_, Vec<u8>>(0))?;
        rows.map(|row| {
            row?.try_into().map_err(|_| AccountingError::Integrity)
        })
        .collect()
    }

    pub fn reconcile_bank_subset(
        &self,
        bank_account_uuid: &str,
        statement_reference: &str,
        bank_net_micros: i64,
        fee_rate_micros: i64,
        tolerance_micros: i64,
        candidates: Vec<BankCandidate>,
        actor_user_uuid: &str,
    ) -> Result<(String, BankSubsetMatch), AccountingError> {
        parse_uuid(bank_account_uuid)?;
        parse_uuid(actor_user_uuid)?;
        validate_account_text(statement_reference, 128)?;
        if candidates.is_empty()
            || candidates.len() > MAX_BANK_MATCH_CANDIDATES
            || candidates.iter().any(|candidate| candidate.amount_micros <= 0)
        {
            return Err(AccountingError::InvalidInput);
        }
        let mut connection = self.connection()?;
        let transaction =
            connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let account_class: String = transaction.query_row(
            "SELECT account_class FROM wabi_chart_of_accounts WHERE account_uuid = ?1",
            [bank_account_uuid],
            |row| row.get(0),
        ).optional()?.ok_or(AccountingError::NotFound)?;
        if account_class != "asset" {
            return Err(AccountingError::InvalidInput);
        }
        let mut candidate_ids = HashSet::with_capacity(candidates.len());
        let mut validated_candidates = Vec::with_capacity(candidates.len());
        for candidate in candidates {
            parse_uuid(&candidate.line_uuid)?;
            if !candidate_ids.insert(candidate.line_uuid.clone()) {
                return Err(AccountingError::InvalidInput);
            }
            let stored_amount: Option<i64> = transaction
                .query_row(
                    "SELECT l.debit_micros - l.credit_micros
                     FROM wabi_journal_lines l
                     LEFT JOIN wabi_bank_reconciliation_matches m ON m.line_uuid = l.line_uuid
                     WHERE l.line_uuid = ?1 AND l.account_uuid = ?2
                       AND l.debit_micros > l.credit_micros AND m.line_uuid IS NULL",
                    params![candidate.line_uuid, bank_account_uuid],
                    |row| row.get(0),
                )
                .optional()?;
            if stored_amount != Some(candidate.amount_micros) {
                return Err(AccountingError::InvalidInput);
            }
            validated_candidates.push(candidate);
        }
        let matched = match_bank_subset(
            &validated_candidates,
            bank_net_micros,
            fee_rate_micros,
            tolerance_micros,
        )?
        .ok_or(AccountingError::NotFound)?;
        let batch_uuid = Uuid::new_v4().to_string();
        transaction.execute(
            "INSERT INTO wabi_bank_reconciliation_batches (
                batch_uuid, bank_account_uuid, statement_reference,
                statement_net_micros, fee_rate_micros, tolerance_micros,
                created_by_user_uuid, created_at_epoch_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                batch_uuid,
                bank_account_uuid,
                statement_reference.trim(),
                bank_net_micros,
                fee_rate_micros,
                tolerance_micros,
                actor_user_uuid,
                now_epoch_ms()
            ],
        )?;
        for line_uuid in &matched.matched_line_uuids {
            let amount: i64 = transaction.query_row(
                "SELECT debit_micros - credit_micros
                 FROM wabi_journal_lines WHERE line_uuid = ?1 AND account_uuid = ?2",
                params![line_uuid, bank_account_uuid],
                |row| row.get(0),
            ).optional()?.ok_or(AccountingError::NotFound)?;
            if amount <= 0 {
                return Err(AccountingError::InvalidInput);
            }
            let already_reconciled: bool = transaction.query_row(
                "SELECT EXISTS(SELECT 1 FROM wabi_bank_reconciliation_matches
                 WHERE line_uuid = ?1)",
                [line_uuid],
                |row| row.get(0),
            )?;
            if already_reconciled {
                return Err(AccountingError::Duplicate);
            }
            transaction.execute(
                "INSERT INTO wabi_bank_reconciliation_matches (
                    batch_uuid, line_uuid, matched_amount_micros
                 ) VALUES (?1, ?2, ?3)",
                params![batch_uuid, line_uuid, amount],
            )?;
        }
        transaction.commit()?;
        Ok((batch_uuid, matched))
    }

    pub fn list_unreconciled_bank_candidates(
        &self,
        bank_account_uuid: &str,
        start_epoch: i64,
        end_epoch: i64,
        limit: u32,
    ) -> Result<Vec<BankCandidate>, AccountingError> {
        parse_uuid(bank_account_uuid)?;
        if start_epoch < 0 || start_epoch > end_epoch || !(1..=1000).contains(&limit) {
            return Err(AccountingError::InvalidInput);
        }
        let connection = self.connection()?;
        let mut statement = connection.prepare(
            "SELECT l.line_uuid, l.debit_micros - l.credit_micros
             FROM wabi_journal_lines l
             JOIN wabi_journal_headers h ON h.journal_uuid = l.journal_uuid
             LEFT JOIN wabi_bank_reconciliation_matches m ON m.line_uuid = l.line_uuid
             WHERE l.account_uuid = ?1 AND l.debit_micros > l.credit_micros
               AND h.transaction_date_epoch BETWEEN ?2 AND ?3
               AND m.line_uuid IS NULL
             ORDER BY h.transaction_date_epoch, h.monotonic_entry_number LIMIT ?4",
        )?;
        let rows = statement.query_map(
            params![bank_account_uuid, start_epoch, end_epoch, limit],
            |row| {
                Ok(BankCandidate {
                    line_uuid: row.get(0)?,
                    amount_micros: row.get(1)?,
                })
            },
        )?;
        rows.collect::<Result<Vec<_>, _>>().map_err(AccountingError::from)
    }

    pub fn benford_report(
        &self,
        approval_threshold_micros: i64,
    ) -> Result<BenfordReport, AccountingError> {
        if approval_threshold_micros <= 0 {
            return Err(AccountingError::InvalidInput);
        }
        let connection = self.connection()?;
        let mut statement = connection.prepare(
            "SELECT total_amount_micros FROM wabi_expense_vouchers
             WHERE status != 'rejected'
             UNION ALL
             SELECT CASE WHEN debit_micros > credit_micros
                    THEN debit_micros - credit_micros ELSE credit_micros - debit_micros END
             FROM wabi_journal_lines l
             JOIN wabi_journal_headers h ON h.journal_uuid = l.journal_uuid
             WHERE h.source_module = 'manual_adjustment'",
        )?;
        let rows = statement.query_map([], |row| row.get::<_, i64>(0))?;
        let amounts = rows.collect::<Result<Vec<_>, _>>()?;
        analyze_benford(&amounts, &[approval_threshold_micros])
    }

    fn connection(&self) -> Result<std::sync::MutexGuard<'_, Connection>, AccountingError> {
        self.database
            .connection
            .lock()
            .map_err(|_| AccountingError::Database)
    }
}

fn summarize_direct_cash_flows(
    journal_categories: HashMap<String, (i64, HashMap<String, i128>)>,
) -> Result<Vec<CashFlowCategorySummary>, AccountingError> {
    let mut category_totals: HashMap<String, (i128, i128)> = HashMap::new();
    for (cash_delta, amounts) in journal_categories.into_values() {
        let classified_delta = amounts.values().try_fold(0_i128, |sum, amount| {
            sum.checked_add(*amount).ok_or(AccountingError::Integrity)
        })?;
        if classified_delta != i128::from(cash_delta) {
            return Err(AccountingError::Integrity);
        }
        for (category, amount) in amounts {
            let category_kind = CashFlowCategory::from_db(&category)?;
            if category_kind == CashFlowCategory::Cash {
                return Err(AccountingError::Integrity);
            }
            let totals = category_totals.entry(category).or_default();
            if amount >= 0 {
                totals.0 = totals.0.checked_add(amount).ok_or(AccountingError::Integrity)?;
            } else {
                let outflow = amount.checked_neg().ok_or(AccountingError::Integrity)?;
                totals.1 = totals.1.checked_add(outflow).ok_or(AccountingError::Integrity)?;
            }
        }
    }

    [
        CashFlowCategory::Operating,
        CashFlowCategory::Investing,
        CashFlowCategory::Financing,
        CashFlowCategory::Unclassified,
    ]
    .into_iter()
    .map(|category| {
        let (inflows, outflows) = category_totals
            .get(category.as_db())
            .copied()
            .unwrap_or_default();
        let net = inflows
            .checked_sub(outflows)
            .ok_or(AccountingError::Integrity)?;
        Ok(CashFlowCategorySummary {
            category,
            inflows_micros: i64::try_from(inflows).map_err(|_| AccountingError::Integrity)?,
            outflows_micros: i64::try_from(outflows).map_err(|_| AccountingError::Integrity)?,
            net_micros: i64::try_from(net).map_err(|_| AccountingError::Integrity)?,
        })
    })
    .collect()
}

pub(crate) struct AccountingIntegrityWorker {
    stop_sender: Option<mpsc::Sender<()>>,
    handle: Option<JoinHandle<()>>,
}

impl Drop for AccountingIntegrityWorker {
    fn drop(&mut self) {
        if let Some(sender) = self.stop_sender.take() {
            let _ = sender.send(());
        }
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

fn parse_uuid(value: &str) -> Result<(), AccountingError> {
    Uuid::parse_str(value)
        .map(|_| ())
        .map_err(|_| AccountingError::InvalidInput)
}

fn validate_account_text(value: &str, max_chars: usize) -> Result<(), AccountingError> {
    let trimmed = value.trim();
    if trimmed.is_empty()
        || trimmed.chars().count() > max_chars
        || trimmed.chars().any(char::is_control)
    {
        return Err(AccountingError::InvalidInput);
    }
    Ok(())
}

fn parse_account_class(value: &str) -> Result<AccountClass, AccountingError> {
    match value {
        "asset" => Ok(AccountClass::Asset),
        "liability" => Ok(AccountClass::Liability),
        "equity" => Ok(AccountClass::Equity),
        "revenue" => Ok(AccountClass::Revenue),
        "cost_of_goods_sold" => Ok(AccountClass::CostOfGoodsSold),
        "operating_expense" => Ok(AccountClass::OperatingExpense),
        "other_income_expense" => Ok(AccountClass::OtherIncomeExpense),
        _ => Err(AccountingError::Integrity),
    }
}

fn parse_normal_balance(value: &str) -> Result<NormalBalance, AccountingError> {
    match value {
        "debit" => Ok(NormalBalance::Debit),
        "credit" => Ok(NormalBalance::Credit),
        _ => Err(AccountingError::Integrity),
    }
}

fn debit_line(
    account_uuid: &str,
    cost_center_uuid: Option<&str>,
    amount_micros: i64,
) -> JournalLineInput {
    JournalLineInput {
        account_uuid: account_uuid.to_owned(),
        cost_center_uuid: cost_center_uuid.map(str::to_owned),
        party_uuid: None,
        debit_micros: amount_micros,
        credit_micros: 0,
        tax_jurisdiction_code: None,
    }
}

fn credit_line(
    account_uuid: &str,
    cost_center_uuid: Option<&str>,
    amount_micros: i64,
) -> JournalLineInput {
    JournalLineInput {
        account_uuid: account_uuid.to_owned(),
        cost_center_uuid: cost_center_uuid.map(str::to_owned),
        party_uuid: None,
        debit_micros: 0,
        credit_micros: amount_micros,
        tax_jurisdiction_code: None,
    }
}

fn push_signed_line(
    lines: &mut Vec<JournalLineInput>,
    account_uuid: &str,
    cost_center_uuid: Option<&str>,
    signed_debit_micros: i128,
) -> Result<(), AccountingError> {
    if signed_debit_micros == 0 {
        return Ok(());
    }
    let amount = i64::try_from(signed_debit_micros.abs())
        .map_err(|_| AccountingError::InvalidInput)?;
    lines.push(if signed_debit_micros > 0 {
        debit_line(account_uuid, cost_center_uuid, amount)
    } else {
        credit_line(account_uuid, cost_center_uuid, amount)
    });
    Ok(())
}

fn parse_verifying_key(public_key_sec1: &[u8]) -> Result<VerifyingKey, AccountingError> {
    VerifyingKey::from_sec1_bytes(public_key_sec1).map_err(|_| AccountingError::Signer)
}

fn verify_prehash(
    public_key_sec1: &[u8],
    digest: &[u8; 32],
    signature_der: &[u8],
) -> Result<(), AccountingError> {
    let key = parse_verifying_key(public_key_sec1)?;
    let signature =
        Signature::from_der(signature_der).map_err(|_| AccountingError::Integrity)?;
    key.verify_prehash(digest, &signature)
        .map_err(|_| AccountingError::Integrity)
}

fn load_journal_lines_tx(
    transaction: &Transaction<'_>,
    journal_uuid: &str,
) -> Result<Vec<JournalLineStored>, AccountingError> {
    let mut statement = transaction.prepare(
        "SELECT line_uuid, account_uuid, cost_center_uuid, party_uuid,
                debit_micros, credit_micros, tax_jurisdiction_code
         FROM wabi_journal_lines WHERE journal_uuid = ?1 ORDER BY line_number",
    )?;
    let rows = statement.query_map([journal_uuid], |row| {
        Ok(JournalLineStored {
            line_uuid: row.get(0)?,
            account_uuid: row.get(1)?,
            cost_center_uuid: row.get(2)?,
            party_uuid: row.get(3)?,
            debit_micros: row.get(4)?,
            credit_micros: row.get(5)?,
            tax_jurisdiction_code: row.get(6)?,
        })
    })?;
    rows.collect::<Result<Vec<_>, _>>().map_err(AccountingError::from)
}

fn load_journal_lines_connection(
    connection: &Connection,
    journal_uuid: &str,
) -> Result<Vec<JournalLineStored>, AccountingError> {
    let mut statement = connection.prepare(
        "SELECT line_uuid, account_uuid, cost_center_uuid, party_uuid,
                debit_micros, credit_micros, tax_jurisdiction_code
         FROM wabi_journal_lines WHERE journal_uuid = ?1 ORDER BY line_number",
    )?;
    let rows = statement.query_map([journal_uuid], |row| {
        Ok(JournalLineStored {
            line_uuid: row.get(0)?,
            account_uuid: row.get(1)?,
            cost_center_uuid: row.get(2)?,
            party_uuid: row.get(3)?,
            debit_micros: row.get(4)?,
            credit_micros: row.get(5)?,
            tax_jurisdiction_code: row.get(6)?,
        })
    })?;
    rows.collect::<Result<Vec<_>, _>>().map_err(AccountingError::from)
}

fn normalize_invoice_number(value: &str) -> Result<String, AccountingError> {
    let normalized = value
        .nfkc()
        .flat_map(char::to_uppercase)
        .filter(|character| character.is_ascii_alphanumeric())
        .collect::<String>();
    if normalized.is_empty() || normalized.len() > 128 {
        return Err(AccountingError::InvalidInput);
    }
    Ok(normalized)
}

fn receipt_aad(expense_uuid: &str, vendor_uuid: &str, invoice_number: &str) -> Vec<u8> {
    let mut aad = Vec::with_capacity(
        expense_uuid.len() + vendor_uuid.len() + invoice_number.len() + 2,
    );
    aad.extend_from_slice(expense_uuid.as_bytes());
    aad.push(0);
    aad.extend_from_slice(vendor_uuid.as_bytes());
    aad.push(0);
    aad.extend_from_slice(invoice_number.as_bytes());
    aad
}

fn hamming_distance(left: &[u8], right: &[u8]) -> Option<u32> {
    let (left, right): ([u8; 8], [u8; 8]) = (left.try_into().ok()?, right.try_into().ok()?);
    Some((u64::from_be_bytes(right) ^ u64::from_be_bytes(left)).count_ones())
}

fn now_epoch_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |duration| {
            i64::try_from(duration.as_millis()).unwrap_or(i64::MAX)
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(account_uuid: &str, debit: i64, credit: i64) -> JournalLineInput {
        JournalLineInput {
            account_uuid: account_uuid.to_owned(),
            cost_center_uuid: None,
            party_uuid: None,
            debit_micros: debit,
            credit_micros: credit,
            tax_jurisdiction_code: None,
        }
    }
    #[test]
    fn journal_validation_enforces_zero_sum_and_orthogonal_amounts() {
        assert_eq!(
            validate_journal_lines(&[
                line("00000000-0000-4000-8000-000000000001", 7, 0),
                line("00000000-0000-4000-8000-000000000002", 0, 7),
            ])
            .expect("balanced journal"),
            (7, 7)
        );
        assert!(matches!(
            validate_journal_lines(&[
                line("00000000-0000-4000-8000-000000000001", 7, 0),
                line("00000000-0000-4000-8000-000000000002", 0, 6),
            ]),
            Err(AccountingError::Unbalanced)
        ));
        assert!(matches!(
            validate_journal_lines(&[
                line("00000000-0000-4000-8000-000000000001", 7, 1),
                line("00000000-0000-4000-8000-000000000002", 0, 6),
            ]),
            Err(AccountingError::Unbalanced)
        ));
    }

    #[test]
    fn reciprocal_cost_allocation_solves_with_partial_pivoting() {
        let result = solve_reciprocal_cost_allocation(
            &[100, 50],
            &[vec![0, 200_000], vec![100_000, 0]],
        )
        .expect("solvable service matrix");
        assert_eq!(result, vec![112, 61]);
        assert!(solve_reciprocal_cost_allocation(&[1], &[vec![ACCOUNTING_SCALE - 1]]).is_ok());
        assert!(solve_reciprocal_cost_allocation(&[1], &[vec![ACCOUNTING_SCALE]]).is_err());
    }

    #[test]
    fn depreciation_is_capped_at_salvage_value() {
        assert_eq!(
            calculate_depreciation_micros(
                DepreciationMethod::StraightLine,
                1_200,
                200,
                10,
                1,
                0,
                0,
                None,
            )
            .expect("valid straight-line depreciation"),
            100
        );
        assert_eq!(
            calculate_depreciation_micros(
                DepreciationMethod::DoubleDecliningBalance,
                1_200,
                200,
                10,
                10,
                990,
                0,
                None,
            )
            .expect("remaining balance is capped"),
            10
        );
    }

    #[test]
    fn bank_subset_matching_applies_fixed_point_fees() {
        let candidates = vec![
            BankCandidate {
                line_uuid: "one".to_owned(),
                amount_micros: 100,
            },
            BankCandidate {
                line_uuid: "two".to_owned(),
                amount_micros: 200,
            },
            BankCandidate {
                line_uuid: "three".to_owned(),
                amount_micros: 300,
            },
        ];
        let matched = match_bank_subset(&candidates, 294, 20_000, 0)
            .expect("valid subset search")
            .expect("one exact match");
        assert_eq!(matched.matched_line_uuids, vec!["three".to_owned()]);
        assert_eq!(matched.matched_net_micros, 294);
    }

    #[test]
    fn benford_report_skips_zero_values_and_marks_small_samples() {
        let report = analyze_benford(&[0, 1, 2, 20, 30], &[100]).expect("valid sample");
        assert_eq!(report.sample_size, 4);
        assert_eq!(report.first_digit_counts, [1, 2, 1, 0, 0, 0, 0, 0, 0]);
        assert!(report.insufficient_sample);
        assert!(!report.flagged);
    }

    #[test]
    fn invoice_number_normalization_rejects_empty_identifiers() {
        assert_eq!(normalize_invoice_number(" Inv-١٢٣ ").expect("normalized"), "INV");
        assert!(normalize_invoice_number(" -- ").is_err());
    }

    #[test]
    fn incremental_merkle_roots_match_batch_roots_at_each_prefix() {
        let leaves = (0_u8..17)
            .map(|value| {
                let mut leaf = [0_u8; 32];
                leaf[0] = value;
                leaf
            })
            .collect::<Vec<_>>();
        let mut accumulator = MerkleAccumulator::default();
        for (index, leaf) in leaves.iter().enumerate() {
            accumulator.push(*leaf);
            assert_eq!(accumulator.root(), Some(merkle_root(&leaves[..=index])));
        }
    }

    #[test]
    fn cash_flow_categories_reconcile_and_preserve_inflows_and_outflows() {
        let journals = HashMap::from([
            (
                "sale".to_owned(),
                (1_000_i64, HashMap::from([("operating".to_owned(), 1_000_i128)])),
            ),
            (
                "expense".to_owned(),
                (-300_i64, HashMap::from([("operating".to_owned(), -300_i128)])),
            ),
            (
                "capital".to_owned(),
                (500_i64, HashMap::from([("financing".to_owned(), 500_i128)])),
            ),
        ]);
        let report = summarize_direct_cash_flows(journals).expect("balanced cash categories");
        let operating = report
            .iter()
            .find(|row| row.category == CashFlowCategory::Operating)
            .expect("operating row");
        assert_eq!(operating.inflows_micros, 1_000);
        assert_eq!(operating.outflows_micros, 300);
        assert_eq!(operating.net_micros, 700);
        let financing = report
            .iter()
            .find(|row| row.category == CashFlowCategory::Financing)
            .expect("financing row");
        assert_eq!(financing.net_micros, 500);
    }

    #[test]
    fn cash_flow_categories_reject_a_journal_that_does_not_balance_to_cash() {
        let journals = HashMap::from([(
            "mismatched".to_owned(),
            (100_i64, HashMap::from([("operating".to_owned(), 99_i128)])),
        )]);
        assert!(matches!(
            summarize_direct_cash_flows(journals),
            Err(AccountingError::Integrity)
        ));
    }
}
