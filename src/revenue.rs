use crate::{
    accounting::{
        AccountingEngine, AccountingError, JournalInput, JournalLineInput, JournalSource,
        JournalSummary,
    },
    database::DatabaseState,
    AppError,
};
use chacha20poly1305::{
    aead::{Aead, Payload},
    KeyInit, XChaCha20Poly1305, XNonce,
};
use hkdf::Hkdf;
use hmac::{Hmac, Mac as HmacTrait};
use rand::{rngs::OsRng, RngCore};
use rusqlite::{params, Connection, OptionalExtension, Transaction, TransactionBehavior};
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use sha3::{Digest, Sha3_256};
use subtle::ConstantTimeEq;
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    sync::Arc,
};
use thiserror::Error;
use uuid::Uuid;
use zeroize::Zeroizing;

pub const REVENUE_SCALE: i64 = 1_000_000;
const VOUCHER_ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
const MAX_PROMOTIONS: usize = 48;
const MAX_MARKET_BASKET_ITEMS: usize = 8;

#[derive(Debug, Error)]
pub enum RevenueError {
    #[error("revenue-program input is invalid")]
    InvalidInput,
    #[error("revenue-program record was not found")]
    NotFound,
    #[error("revenue-program state conflicts with the requested operation")]
    Conflict,
    #[error("the package or voucher has expired")]
    Expired,
    #[error("the package or voucher balance is insufficient")]
    InsufficientBalance,
    #[error("revenue-program integrity verification failed")]
    Integrity,
    #[error("revenue-program database operation failed")]
    Database,
    #[error("accounting journal operation failed")]
    Accounting,
}

impl From<rusqlite::Error> for RevenueError {
    fn from(_: rusqlite::Error) -> Self {
        Self::Database
    }
}

impl From<AccountingError> for RevenueError {
    fn from(_: AccountingError) -> Self {
        Self::Accounting
    }
}

pub(crate) fn app_error(error: RevenueError) -> AppError {
    match error {
        RevenueError::InvalidInput => AppError::InvalidInput,
        RevenueError::NotFound => AppError::AccountingRecordNotFound,
        RevenueError::Conflict | RevenueError::Expired | RevenueError::InsufficientBalance => {
            AppError::InvalidTransition
        }
        RevenueError::Integrity => AppError::IntegrityViolation,
        RevenueError::Database => AppError::DatabaseUnavailable,
        RevenueError::Accounting => AppError::InvalidAccountingEntry,
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PackageDomainType {
    ClinicTreatmentCourse,
    SalonBridalBundle,
    StoreSubscriptionBox,
}

impl PackageDomainType {
    fn as_db(self) -> &'static str {
        match self {
            Self::ClinicTreatmentCourse => "clinic_treatment_course",
            Self::SalonBridalBundle => "salon_bridal_bundle",
            Self::StoreSubscriptionBox => "store_subscription_box",
        }
    }

    fn from_db(value: &str) -> Result<Self, RevenueError> {
        match value {
            "clinic_treatment_course" => Ok(Self::ClinicTreatmentCourse),
            "salon_bridal_bundle" => Ok(Self::SalonBridalBundle),
            "store_subscription_box" => Ok(Self::StoreSubscriptionBox),
            _ => Err(RevenueError::Integrity),
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum VoucherType {
    GiftCard,
    StoreCreditNote,
    PromotionalCoupon,
}

impl VoucherType {
    fn as_db(self) -> &'static str {
        match self {
            Self::GiftCard => "gift_card",
            Self::StoreCreditNote => "store_credit_note",
            Self::PromotionalCoupon => "promotional_coupon",
        }
    }

    fn from_db(value: &str) -> Result<Self, RevenueError> {
        match value {
            "gift_card" => Ok(Self::GiftCard),
            "store_credit_note" => Ok(Self::StoreCreditNote),
            "promotional_coupon" => Ok(Self::PromotionalCoupon),
            _ => Err(RevenueError::Integrity),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PackageItemInput {
    pub target_service_or_product_uuid: String,
    pub total_units: u32,
    pub standalone_unit_price_micros: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PackageBlueprintInput {
    pub code: String,
    pub name: String,
    pub domain_type: PackageDomainType,
    pub bundle_selling_price_micros: i64,
    pub validity_duration_days: u32,
    pub allow_partial_refund: bool,
    pub forfeiture_breakage_account_uuid: Option<String>,
    pub items: Vec<PackageItemInput>,
}

#[derive(Debug, Clone, Serialize)]
pub struct PackageItemSummary {
    pub item_uuid: String,
    pub target_service_or_product_uuid: String,
    pub total_units: u32,
    pub standalone_unit_price_micros: i64,
    pub allocated_total_value_micros: i64,
    pub allocated_unit_value_micros: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct PackageBlueprintSummary {
    pub package_uuid: String,
    pub code: String,
    pub name: String,
    pub domain_type: PackageDomainType,
    pub standalone_gross_total_micros: i64,
    pub bundle_selling_price_micros: i64,
    pub validity_duration_days: u32,
    pub allow_partial_refund: bool,
    pub forfeiture_breakage_account_uuid: Option<String>,
    pub items: Vec<PackageItemSummary>,
}

#[derive(Debug, Clone, Serialize)]
pub struct PackageWalletSummary {
    pub wallet_uuid: String,
    pub client_uuid: String,
    pub package_uuid: String,
    pub source_invoice_uuid: String,
    pub purchase_epoch_ms: i64,
    pub expiry_epoch_ms: i64,
    pub initial_deferred_liability_micros: i64,
    pub remaining_deferred_liability_micros: i64,
    pub status: String,
    pub state_ratchet_counter: u64,
    pub balances: Vec<PackageBalanceSummary>,
}

#[derive(Debug, Clone, Serialize)]
pub struct PackageBalanceSummary {
    pub balance_uuid: String,
    pub target_service_or_product_uuid: String,
    pub initial_units: u32,
    pub consumed_units: u32,
    pub remaining_units: u32,
    pub allocated_total_value_micros: i64,
    pub allocated_recognition_per_unit_micros: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PackageRedemptionInput {
    pub wallet_uuid: String,
    pub target_service_or_product_uuid: String,
    pub units: u32,
    pub appointment_uuid: Option<String>,
    pub pos_invoice_uuid: Option<String>,
    pub client_totp_or_signature_proof: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct PackageRedemptionResult {
    pub redemption_uuid: String,
    pub recognized_revenue_micros: i64,
    pub remaining_deferred_liability_micros: i64,
    pub remaining_units: u32,
    pub posted_gl_journal_uuid: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct PackageRefundResult {
    pub wallet_uuid: String,
    pub refund_micros: i64,
    pub forfeited_breakage_micros: i64,
    pub journal_uuid: Option<String>,
    pub status: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IssueVoucherInput {
    pub voucher_type: VoucherType,
    pub initial_value_micros: i64,
    pub expiry_epoch_ms: Option<i64>,
    pub issued_by_invoice_uuid: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct IssuedVoucher {
    pub voucher_uuid: String,
    pub serial: String,
    pub voucher_type: VoucherType,
    pub initial_value_micros: i64,
    pub remaining_balance_micros: i64,
    pub expiry_epoch_ms: Option<i64>,
    pub journal_uuid: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct VoucherSummary {
    pub voucher_uuid: String,
    pub voucher_type: VoucherType,
    pub initial_value_micros: i64,
    pub remaining_balance_micros: i64,
    pub issue_epoch_ms: i64,
    pub expiry_epoch_ms: Option<i64>,
    pub status: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct VoucherRedemptionResult {
    pub voucher_uuid: String,
    pub amount_redeemed_micros: i64,
    pub remaining_balance_micros: i64,
    pub invoice_journal_uuid: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PromotionCartLine {
    pub item_uuid: String,
    pub quantity: u32,
    pub unit_price_micros: i64,
    pub moving_average_cost_micros: i64,
    pub bom_cost_micros: i64,
    pub minimum_margin_micros: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PromotionCandidate {
    pub promo_uuid: String,
    pub total_savings_micros: i64,
    pub quantities_by_cart_line: Vec<u32>,
    pub discounts_by_cart_line_micros: Vec<i64>,
    pub exclusivity_group_id: Option<String>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PromotionNature {
    BogoFree,
    MixAndMatchBundle,
    TieredVolumeBracket,
    OffPeakYieldMultiplier,
    ClientRfmTierExclusive,
}

impl PromotionNature {
    fn as_db(self) -> &'static str {
        match self {
            Self::BogoFree => "bogo_free",
            Self::MixAndMatchBundle => "mix_and_match_bundle",
            Self::TieredVolumeBracket => "tiered_volume_bracket",
            Self::OffPeakYieldMultiplier => "off_peak_yield_multiplier",
            Self::ClientRfmTierExclusive => "client_rfm_tier_exclusive",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PromotionRuleInput {
    pub name: String,
    pub promo_nature: PromotionNature,
    pub conditions_ast: serde_json::Value,
    pub reward_formula: serde_json::Value,
    pub priority_weight: i32,
    pub exclusivity_group_id: Option<String>,
    pub enforce_margin_floor: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct PromotionRuleSummary {
    pub promo_uuid: String,
    pub name: String,
    pub promo_nature: PromotionNature,
    pub conditions_ast: serde_json::Value,
    pub reward_formula: serde_json::Value,
    pub priority_weight: i32,
    pub exclusivity_group_id: Option<String>,
    pub enforce_margin_floor: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct PromotionSolution {
    pub selected_promo_uuids: Vec<String>,
    pub total_savings_micros: i64,
    pub resulting_line_totals_micros: Vec<i64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct AssociationRule {
    pub antecedent_uuids: Vec<String>,
    pub consequent_uuids: Vec<String>,
    pub support_ratio: f64,
    pub confidence_ratio: f64,
    pub lift_score: f64,
    pub conviction_score: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct LoyaltyWalletSummary {
    pub client_uuid: String,
    pub points_balance: i64,
    pub state_ratchet_counter: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct LoyaltyEventResult {
    pub client_uuid: String,
    pub points_delta: i64,
    pub points_balance: i64,
    pub value_micros: i64,
    pub journal_uuid: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LoyaltyEventInput {
    pub client_uuid: String,
    pub points_delta: i64,
    pub value_micros: i64,
    pub invoice_uuid: Option<String>,
}

pub fn allocate_package_ssp(
    bundle_selling_price_micros: i64,
    items: &[PackageItemInput],
) -> Result<Vec<i64>, RevenueError> {
    if bundle_selling_price_micros < 0 || items.is_empty() {
        return Err(RevenueError::InvalidInput);
    }
    let mut weights = Vec::with_capacity(items.len());
    let mut total_weight = 0_i128;
    for item in items {
        if item.total_units == 0 || item.standalone_unit_price_micros < 0 {
            return Err(RevenueError::InvalidInput);
        }
        let weight = i128::from(item.total_units)
            .checked_mul(i128::from(item.standalone_unit_price_micros))
            .ok_or(RevenueError::InvalidInput)?;
        total_weight = total_weight
            .checked_add(weight)
            .ok_or(RevenueError::InvalidInput)?;
        weights.push(weight);
    }
    if total_weight <= 0 {
        return Err(RevenueError::InvalidInput);
    }

    let mut allocated = Vec::with_capacity(items.len());
    let mut remainders = Vec::with_capacity(items.len());
    let mut allocated_total = 0_i128;
    for (index, weight) in weights.iter().enumerate() {
        let numerator = i128::from(bundle_selling_price_micros)
            .checked_mul(*weight)
            .ok_or(RevenueError::InvalidInput)?;
        let quotient = numerator / total_weight;
        let remainder = numerator % total_weight;
        allocated.push(i64::try_from(quotient).map_err(|_| RevenueError::InvalidInput)?);
        remainders.push((index, remainder));
        allocated_total = allocated_total
            .checked_add(quotient)
            .ok_or(RevenueError::InvalidInput)?;
    }
    let remainder_units = i128::from(bundle_selling_price_micros)
        .checked_sub(allocated_total)
        .ok_or(RevenueError::Integrity)?;
    if remainder_units < 0 || remainder_units as usize >= items.len() {
        return Err(RevenueError::Integrity);
    }
    remainders.sort_by(|(left_index, left), (right_index, right)| {
        right.cmp(left).then_with(|| left_index.cmp(right_index))
    });
    for (index, _) in remainders.into_iter().take(remainder_units as usize) {
        allocated[index] = allocated[index]
            .checked_add(1)
            .ok_or(RevenueError::InvalidInput)?;
    }
    if allocated.iter().map(|value| i128::from(*value)).sum::<i128>()
        != i128::from(bundle_selling_price_micros)
    {
        return Err(RevenueError::Integrity);
    }
    Ok(allocated)
}

pub fn early_termination_refund_micros(
    bundle_selling_price_micros: i64,
    consumed_units_and_ssp: &[(u32, i64)],
    admin_fee_micros: i64,
) -> Result<i64, RevenueError> {
    if bundle_selling_price_micros < 0
        || admin_fee_micros < 0
        || consumed_units_and_ssp
            .iter()
            .any(|(_, price)| *price < 0)
    {
        return Err(RevenueError::InvalidInput);
    }
    let standalone_consumption = consumed_units_and_ssp.iter().try_fold(
        0_i128,
        |sum, (units, standalone_price)| {
            let value = i128::from(*units)
                .checked_mul(i128::from(*standalone_price))
                .ok_or(RevenueError::InvalidInput)?;
            sum.checked_add(value).ok_or(RevenueError::InvalidInput)
        },
    )?;
    let refund = i128::from(bundle_selling_price_micros)
        .checked_sub(standalone_consumption)
        .and_then(|value| value.checked_sub(i128::from(admin_fee_micros)))
        .ok_or(RevenueError::InvalidInput)?
        .max(0);
    i64::try_from(refund).map_err(|_| RevenueError::InvalidInput)
}

pub fn calculate_dynamic_yield_price_micros(
    base_price_micros: i64,
    occupancy_micros: i64,
    target_occupancy_micros: i64,
    gamma_micros: i64,
    minimum_multiplier_micros: i64,
    maximum_multiplier_micros: i64,
) -> Result<i64, RevenueError> {
    if base_price_micros < 0
        || !(0..=REVENUE_SCALE).contains(&occupancy_micros)
        || !(0..REVENUE_SCALE).contains(&target_occupancy_micros)
        || gamma_micros < 0
        || minimum_multiplier_micros <= 0
        || maximum_multiplier_micros < minimum_multiplier_micros
    {
        return Err(RevenueError::InvalidInput);
    }
    let occupancy_delta = i128::from(occupancy_micros - target_occupancy_micros);
    let denominator = i128::from(REVENUE_SCALE - target_occupancy_micros);
    let elasticity = i128::from(gamma_micros)
        .checked_mul(occupancy_delta)
        .ok_or(RevenueError::InvalidInput)?
        / denominator;
    let multiplier = (i128::from(REVENUE_SCALE) + elasticity)
        .clamp(i128::from(minimum_multiplier_micros), i128::from(maximum_multiplier_micros));
    let price = i128::from(base_price_micros)
        .checked_mul(multiplier)
        .ok_or(RevenueError::InvalidInput)?
        / i128::from(REVENUE_SCALE);
    i64::try_from(price).map_err(|_| RevenueError::InvalidInput)
}

pub fn solve_promotion_set_packing(
    cart: &[PromotionCartLine],
    candidates: &[PromotionCandidate],
) -> Result<PromotionSolution, RevenueError> {
    if cart.is_empty() || cart.len() > 128 || candidates.len() > MAX_PROMOTIONS {
        return Err(RevenueError::InvalidInput);
    }
    let mut allowable_discount = Vec::with_capacity(cart.len());
    let mut unit_margin_headroom = Vec::with_capacity(cart.len());
    let mut line_totals = Vec::with_capacity(cart.len());
    for line in cart {
        if line.quantity == 0
            || line.unit_price_micros < 0
            || line.moving_average_cost_micros < 0
            || line.bom_cost_micros < 0
            || line.minimum_margin_micros < 0
        {
            return Err(RevenueError::InvalidInput);
        }
        let floor = i128::from(line.moving_average_cost_micros)
            + i128::from(line.bom_cost_micros)
            + i128::from(line.minimum_margin_micros);
        let unit_headroom = i128::from(line.unit_price_micros)
            .checked_sub(floor)
            .ok_or(RevenueError::InvalidInput)?;
        if unit_headroom < 0 {
            return Err(RevenueError::InvalidInput);
        }
        let total_headroom = unit_headroom
            .checked_mul(i128::from(line.quantity))
            .ok_or(RevenueError::InvalidInput)?;
        allowable_discount.push(i64::try_from(total_headroom).map_err(|_| RevenueError::InvalidInput)?);
        unit_margin_headroom.push(i64::try_from(unit_headroom).map_err(|_| RevenueError::InvalidInput)?);
        line_totals.push(
            i64::try_from(
                i128::from(line.unit_price_micros)
                    .checked_mul(i128::from(line.quantity))
                    .ok_or(RevenueError::InvalidInput)?,
            )
            .map_err(|_| RevenueError::InvalidInput)?,
        );
    }
    for candidate in candidates {
        if candidate.total_savings_micros <= 0
            || candidate.quantities_by_cart_line.len() != cart.len()
            || candidate.discounts_by_cart_line_micros.len() != cart.len()
            || candidate.quantities_by_cart_line.iter().zip(cart)
                .any(|(required, line)| *required > line.quantity)
            || candidate.discounts_by_cart_line_micros.iter().any(|value| *value < 0)
            || candidate.discounts_by_cart_line_micros.iter().map(|value| i128::from(*value)).sum::<i128>()
                != i128::from(candidate.total_savings_micros)
            || candidate.discounts_by_cart_line_micros.iter().enumerate().any(|(index, discount)| {
                i128::from(*discount)
                    > i128::from(candidate.quantities_by_cart_line[index])
                        * i128::from(unit_margin_headroom[index])
            })
        {
            return Err(RevenueError::InvalidInput);
        }
    }

    let mut order = (0..candidates.len()).collect::<Vec<_>>();
    order.sort_by(|left, right| {
        candidates[*right]
            .total_savings_micros
            .cmp(&candidates[*left].total_savings_micros)
            .then_with(|| candidates[*left].promo_uuid.cmp(&candidates[*right].promo_uuid))
    });
    let mut best = PromotionSearchBest {
        savings: 0,
        selected: Vec::new(),
        discounts: vec![0_i64; cart.len()],
    };
    let mut selected = Vec::new();
    let mut discounts = vec![0_i64; cart.len()];
    let mut used_quantities = vec![0_u32; cart.len()];
    let cart_capacities = cart.iter().map(|line| line.quantity).collect::<Vec<_>>();
    let mut used_groups = HashSet::new();
    let mut nodes = 0_usize;
    search_promotions(
        0,
        0,
        &order,
        candidates,
        &allowable_discount,
        &cart_capacities,
        &mut selected,
        &mut discounts,
        &mut used_quantities,
        &mut used_groups,
        &mut best,
        &mut nodes,
    )?;
    for (index, discount) in best.discounts.iter().enumerate() {
        line_totals[index] = line_totals[index]
            .checked_sub(*discount)
            .ok_or(RevenueError::Integrity)?;
    }
    Ok(PromotionSolution {
        selected_promo_uuids: best
            .selected
            .iter()
            .map(|index| candidates[*index].promo_uuid.clone())
            .collect(),
        total_savings_micros: best.savings,
        resulting_line_totals_micros: line_totals,
    })
}

struct PromotionSearchBest {
    savings: i64,
    selected: Vec<usize>,
    discounts: Vec<i64>,
}

#[allow(clippy::too_many_arguments)]
fn search_promotions(
    position: usize,
    savings: i64,
    order: &[usize],
    candidates: &[PromotionCandidate],
    allowable_discount: &[i64],
    cart_capacities: &[u32],
    selected: &mut Vec<usize>,
    discounts: &mut [i64],
    used_quantities: &mut [u32],
    used_groups: &mut HashSet<String>,
    best: &mut PromotionSearchBest,
    nodes: &mut usize,
) -> Result<(), RevenueError> {
    *nodes += 1;
    if *nodes > 1_000_000 {
        return Err(RevenueError::InvalidInput);
    }
    if position == order.len() {
        if savings > best.savings {
            best.savings = savings;
            best.selected.clone_from(selected);
            best.discounts.copy_from_slice(discounts);
        }
        return Ok(());
    }
    let upper_bound = order[position..].iter().try_fold(
        i128::from(savings),
        |sum, index| sum.checked_add(i128::from(candidates[*index].total_savings_micros))
            .ok_or(RevenueError::InvalidInput),
    )?;
    if upper_bound <= i128::from(best.savings) {
        return Ok(());
    }

    let candidate_index = order[position];
    let candidate = &candidates[candidate_index];
    let group_available = candidate
        .exclusivity_group_id
        .as_ref()
        .map_or(true, |group| !used_groups.contains(group));
    let capacity_available = candidate
        .discounts_by_cart_line_micros
        .iter()
        .enumerate()
        .all(|(index, discount)| {
            discounts[index]
                .checked_add(*discount)
                .is_some_and(|next| next <= allowable_discount[index])
        })
        && candidate
            .quantities_by_cart_line
            .iter()
            .enumerate()
            .all(|(index, quantity)| {
                used_quantities[index]
                    .checked_add(*quantity)
                    .is_some_and(|next| next <= cart_capacities[index])
            });
    if group_available && capacity_available {
        for (index, discount) in candidate.discounts_by_cart_line_micros.iter().enumerate() {
            discounts[index] += *discount;
            used_quantities[index] += candidate.quantities_by_cart_line[index];
        }
        selected.push(candidate_index);
        if let Some(group) = &candidate.exclusivity_group_id {
            used_groups.insert(group.clone());
        }
        let next_savings = savings
            .checked_add(candidate.total_savings_micros)
            .ok_or(RevenueError::InvalidInput)?;
        search_promotions(
            position + 1,
            next_savings,
            order,
            candidates,
            allowable_discount,
            cart_capacities,
            selected,
            discounts,
            used_quantities,
            used_groups,
            best,
            nodes,
        )?;
        if let Some(group) = &candidate.exclusivity_group_id {
            used_groups.remove(group);
        }
        selected.pop();
        for (index, discount) in candidate.discounts_by_cart_line_micros.iter().enumerate() {
            discounts[index] -= *discount;
            used_quantities[index] -= candidate.quantities_by_cart_line[index];
        }
    }
    search_promotions(
        position + 1,
        savings,
        order,
        candidates,
        allowable_discount,
        cart_capacities,
        selected,
        discounts,
        used_quantities,
        used_groups,
        best,
        nodes,
    )
}

#[derive(Clone)]
pub struct RevenueEngine {
    database: DatabaseState,
    accounting: AccountingEngine,
    wallet_key: Arc<Zeroizing<[u8; 32]>>,
    voucher_key: Arc<Zeroizing<[u8; 32]>>,
}

impl RevenueEngine {
    pub(crate) fn new(
        database: DatabaseState,
        database_key: &[u8; 32],
        accounting: AccountingEngine,
    ) -> Result<Self, RevenueError> {
        let hkdf = Hkdf::<Sha256>::new(Some(b"Wabi revenue program keys v1"), database_key);
        let mut wallet_key = Zeroizing::new([0_u8; 32]);
        let mut voucher_key = Zeroizing::new([0_u8; 32]);
        hkdf.expand(b"wabi/revenue/wallet-ratchet/v1", &mut *wallet_key)
            .map_err(|_| RevenueError::InvalidInput)?;
        hkdf.expand(b"wabi/revenue/voucher-token/v1", &mut *voucher_key)
            .map_err(|_| RevenueError::InvalidInput)?;
        Ok(Self {
            database,
            accounting,
            wallet_key: Arc::new(wallet_key),
            voucher_key: Arc::new(voucher_key),
        })
    }

    pub fn create_package_blueprint(
        &self,
        input: PackageBlueprintInput,
    ) -> Result<PackageBlueprintSummary, RevenueError> {
        validate_text(&input.code, 32)?;
        validate_text(&input.name, 160)?;
        if input.bundle_selling_price_micros <= 0
            || input.validity_duration_days == 0
            || input.items.is_empty()
            || input.items.len() > 64
        {
            return Err(RevenueError::InvalidInput);
        }
        let mut targets = HashSet::new();
        for item in &input.items {
            parse_uuid(&item.target_service_or_product_uuid)?;
            if !targets.insert(item.target_service_or_product_uuid.as_str()) {
                return Err(RevenueError::InvalidInput);
            }
        }
        if let Some(account_uuid) = &input.forfeiture_breakage_account_uuid {
            parse_uuid(account_uuid)?;
        }
        let allocations = allocate_package_ssp(input.bundle_selling_price_micros, &input.items)?;
        let standalone_total = input.items.iter().try_fold(0_i128, |sum, item| {
            let total = i128::from(item.total_units)
                .checked_mul(i128::from(item.standalone_unit_price_micros))
                .ok_or(RevenueError::InvalidInput)?;
            sum.checked_add(total).ok_or(RevenueError::InvalidInput)
        })?;
        if i128::from(input.bundle_selling_price_micros) > standalone_total {
            return Err(RevenueError::InvalidInput);
        }

        let package_uuid = Uuid::new_v4().to_string();
        let mut connection = self.connection()?;
        let transaction =
            connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        for item in &input.items {
            let target_exists: bool = transaction.query_row(
                "SELECT EXISTS(
                    SELECT 1 FROM wabi_products WHERE product_uuid = ?1
                    UNION ALL
                    SELECT 1 FROM wabi_service_blueprints WHERE service_uuid = ?1
                 )",
                [&item.target_service_or_product_uuid],
                |row| row.get(0),
            )?;
            if !target_exists {
                return Err(RevenueError::NotFound);
            }
        }
        if let Some(account_uuid) = &input.forfeiture_breakage_account_uuid {
            let account_class: String = transaction
                .query_row(
                    "SELECT account_class FROM wabi_chart_of_accounts WHERE account_uuid = ?1",
                    [account_uuid],
                    |row| row.get(0),
                )
                .optional()?
                .ok_or(RevenueError::NotFound)?;
            if account_class != "revenue" {
                return Err(RevenueError::InvalidInput);
            }
        }
        transaction.execute(
            "INSERT INTO wabi_package_blueprints (
                package_uuid, code, name, domain_type, standalone_gross_total_micros,
                bundle_selling_price_micros, validity_duration_days,
                allow_partial_refund, forfeiture_breakage_account_uuid, is_active
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 1)",
            params![
                package_uuid,
                input.code.trim(),
                input.name.trim(),
                input.domain_type.as_db(),
                i64::try_from(standalone_total).map_err(|_| RevenueError::InvalidInput)?,
                input.bundle_selling_price_micros,
                input.validity_duration_days,
                input.allow_partial_refund,
                input.forfeiture_breakage_account_uuid
            ],
        )?;
        let mut item_summaries = Vec::with_capacity(input.items.len());
        for (index, item) in input.items.iter().enumerate() {
            let item_uuid = Uuid::new_v4().to_string();
            let unit_value = allocations[index] / i64::from(item.total_units);
            transaction.execute(
                "INSERT INTO wabi_package_blueprint_items (
                    item_uuid, package_uuid, target_service_or_product_uuid,
                    total_sessions_or_units_qty, standalone_unit_price_micros,
                    allocated_total_value_micros, proportional_allocated_unit_value_micros
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    item_uuid,
                    package_uuid,
                    item.target_service_or_product_uuid,
                    i64::from(item.total_units),
                    item.standalone_unit_price_micros,
                    allocations[index],
                    unit_value
                ],
            )?;
            item_summaries.push(PackageItemSummary {
                item_uuid,
                target_service_or_product_uuid: item.target_service_or_product_uuid.clone(),
                total_units: item.total_units,
                standalone_unit_price_micros: item.standalone_unit_price_micros,
                allocated_total_value_micros: allocations[index],
                allocated_unit_value_micros: unit_value,
            });
        }
        transaction.commit()?;
        Ok(PackageBlueprintSummary {
            package_uuid,
            code: input.code.trim().to_owned(),
            name: input.name.trim().to_owned(),
            domain_type: input.domain_type,
            standalone_gross_total_micros: i64::try_from(standalone_total)
                .map_err(|_| RevenueError::InvalidInput)?,
            bundle_selling_price_micros: input.bundle_selling_price_micros,
            validity_duration_days: input.validity_duration_days,
            allow_partial_refund: input.allow_partial_refund,
            forfeiture_breakage_account_uuid: input.forfeiture_breakage_account_uuid,
            items: item_summaries,
        })
    }

    pub fn create_promotion_rule(
        &self,
        input: PromotionRuleInput,
    ) -> Result<PromotionRuleSummary, RevenueError> {
        validate_text(&input.name, 160)?;
        if !(-1_000_000..=1_000_000).contains(&input.priority_weight)
            || input.exclusivity_group_id.as_ref().is_some_and(|group| {
                group.trim().is_empty()
                    || group.len() > 80
                    || group.chars().any(char::is_control)
            })
        {
            return Err(RevenueError::InvalidInput);
        }
        validate_promotion_ast(&input.conditions_ast)?;
        validate_promotion_reward(&input.reward_formula)?;
        let conditions = serde_json::to_string(&input.conditions_ast)
            .map_err(|_| RevenueError::InvalidInput)?;
        let reward = serde_json::to_string(&input.reward_formula)
            .map_err(|_| RevenueError::InvalidInput)?;
        let promo_uuid = Uuid::new_v4().to_string();
        let connection = self.connection()?;
        connection.execute(
            "INSERT INTO wabi_promotion_rules (
                promo_uuid, name, promo_nature, conditions_ast_json,
                reward_formula_json, priority_weight, exclusivity_group_id,
                enforce_margin_floor, is_active, created_at_epoch_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 1, ?9)",
            params![
                promo_uuid,
                input.name.trim(),
                input.promo_nature.as_db(),
                conditions,
                reward,
                input.priority_weight,
                input.exclusivity_group_id,
                input.enforce_margin_floor,
                now_epoch_ms()
            ],
        )?;
        Ok(PromotionRuleSummary {
            promo_uuid,
            name: input.name.trim().to_owned(),
            promo_nature: input.promo_nature,
            conditions_ast: input.conditions_ast,
            reward_formula: input.reward_formula,
            priority_weight: input.priority_weight,
            exclusivity_group_id: input.exclusivity_group_id,
            enforce_margin_floor: input.enforce_margin_floor,
        })
    }

    pub fn list_promotion_rules(&self) -> Result<Vec<PromotionRuleSummary>, RevenueError> {
        let connection = self.connection()?;
        let mut statement = connection.prepare(
            "SELECT promo_uuid, name, promo_nature, conditions_ast_json,
                    reward_formula_json, priority_weight, exclusivity_group_id,
                    enforce_margin_floor
             FROM wabi_promotion_rules WHERE is_active = 1
             ORDER BY priority_weight DESC, name COLLATE NOCASE",
        )?;
        let rows = statement.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
                row.get::<_, i32>(5)?,
                row.get::<_, Option<String>>(6)?,
                row.get::<_, bool>(7)?,
            ))
        })?;
        rows.map(|row| {
            let (promo_uuid, name, nature, conditions, reward, priority, group, margin) = row?;
            let promo_nature = match nature.as_str() {
                "bogo_free" => PromotionNature::BogoFree,
                "mix_and_match_bundle" => PromotionNature::MixAndMatchBundle,
                "tiered_volume_bracket" => PromotionNature::TieredVolumeBracket,
                "off_peak_yield_multiplier" => PromotionNature::OffPeakYieldMultiplier,
                "client_rfm_tier_exclusive" => PromotionNature::ClientRfmTierExclusive,
                _ => return Err(RevenueError::Integrity),
            };
            let conditions_ast: serde_json::Value = serde_json::from_str(&conditions)
                .map_err(|_| RevenueError::Integrity)?;
            let reward_formula: serde_json::Value = serde_json::from_str(&reward)
                .map_err(|_| RevenueError::Integrity)?;
            validate_promotion_ast(&conditions_ast).map_err(|_| RevenueError::Integrity)?;
            validate_promotion_reward(&reward_formula).map_err(|_| RevenueError::Integrity)?;
            Ok(PromotionRuleSummary {
                promo_uuid,
                name,
                promo_nature,
                conditions_ast,
                reward_formula,
                priority_weight: priority,
                exclusivity_group_id: group,
                enforce_margin_floor: margin,
            })
        }).collect()
    }

    pub fn list_package_blueprints(&self) -> Result<Vec<PackageBlueprintSummary>, RevenueError> {
        let connection = self.connection()?;
        let mut statement = connection.prepare(
            "SELECT package_uuid, code, name, domain_type, standalone_gross_total_micros,
                    bundle_selling_price_micros, validity_duration_days,
                    allow_partial_refund, forfeiture_breakage_account_uuid
             FROM wabi_package_blueprints WHERE is_active = 1 ORDER BY code",
        )?;
        let rows = statement.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, i64>(4)?,
                row.get::<_, i64>(5)?,
                row.get::<_, u32>(6)?,
                row.get::<_, bool>(7)?,
                row.get::<_, Option<String>>(8)?,
            ))
        })?;
        let packages = rows.collect::<Result<Vec<_>, _>>()?;
        drop(statement);
        packages
            .into_iter()
            .map(|(package_uuid, code, name, domain, standalone, selling, days, partial, breakage)| {
                let mut item_statement = connection.prepare(
                    "SELECT item_uuid, target_service_or_product_uuid,
                            total_sessions_or_units_qty, standalone_unit_price_micros,
                            allocated_total_value_micros,
                            proportional_allocated_unit_value_micros
                     FROM wabi_package_blueprint_items
                     WHERE package_uuid = ?1 ORDER BY item_uuid",
                )?;
                let item_rows = item_statement.query_map([&package_uuid], |row| {
                    Ok(PackageItemSummary {
                        item_uuid: row.get(0)?,
                        target_service_or_product_uuid: row.get(1)?,
                        total_units: row.get(2)?,
                        standalone_unit_price_micros: row.get(3)?,
                        allocated_total_value_micros: row.get(4)?,
                        allocated_unit_value_micros: row.get(5)?,
                    })
                })?;
                let items = item_rows.collect::<Result<Vec<_>, _>>()?;
                Ok(PackageBlueprintSummary {
                    package_uuid,
                    code,
                    name,
                    domain_type: PackageDomainType::from_db(&domain)?,
                    standalone_gross_total_micros: standalone,
                    bundle_selling_price_micros: selling,
                    validity_duration_days: days,
                    allow_partial_refund: partial,
                    forfeiture_breakage_account_uuid: breakage,
                    items,
                })
            })
            .collect()
    }

    pub fn issue_package_wallet(
        &self,
        package_uuid: &str,
        source_invoice_uuid: &str,
        actor_user_uuid: &str,
    ) -> Result<PackageWalletSummary, RevenueError> {
        parse_uuid(package_uuid)?;
        parse_uuid(source_invoice_uuid)?;
        parse_uuid(actor_user_uuid)?;
        let wallet_uuid = Uuid::new_v4().to_string();
        let mut connection = self.connection()?;
        let transaction =
            connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (bundle_price, validity_days): (i64, u32) = transaction
            .query_row(
                "SELECT bundle_selling_price_micros, validity_duration_days
                 FROM wabi_package_blueprints WHERE package_uuid = ?1 AND is_active = 1",
                [package_uuid],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?
            .ok_or(RevenueError::NotFound)?;
        let (client_uuid, purchase_epoch_ms): (Option<String>, i64) = transaction
            .query_row(
                "SELECT client_uuid, created_at_epoch_ms FROM wabi_invoices
                 WHERE invoice_uuid = ?1",
                [source_invoice_uuid],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?
            .ok_or(RevenueError::NotFound)?;
        let client_uuid = client_uuid.ok_or(RevenueError::InvalidInput)?;
        let package_line_total: i64 = transaction.query_row(
            "SELECT COALESCE(SUM(line_net_total_micros), 0)
             FROM wabi_invoice_lines
             WHERE invoice_uuid = ?1 AND item_nature = 'prepaid_package'
               AND reference_item_uuid = ?2",
            params![source_invoice_uuid, package_uuid],
            |row| row.get(0),
        )?;
        if package_line_total != bundle_price {
            return Err(RevenueError::Conflict);
        }
        let source_reference: bool = transaction.query_row(
            "SELECT EXISTS(SELECT 1 FROM wabi_client_package_wallets
             WHERE source_invoice_uuid = ?1 AND package_uuid = ?2)",
            params![source_invoice_uuid, package_uuid],
            |row| row.get(0),
        )?;
        if source_reference {
            return Err(RevenueError::Conflict);
        }
        let mut item_statement = transaction.prepare(
            "SELECT target_service_or_product_uuid, total_sessions_or_units_qty,
                    standalone_unit_price_micros
             FROM wabi_package_blueprint_items
             WHERE package_uuid = ?1 ORDER BY item_uuid",
        )?;
        let item_rows = item_statement.query_map([package_uuid], |row| {
            Ok(PackageItemInput {
                target_service_or_product_uuid: row.get(0)?,
                total_units: row.get(1)?,
                standalone_unit_price_micros: row.get(2)?,
            })
        })?;
        let items = item_rows.collect::<Result<Vec<_>, _>>()?;
        drop(item_statement);
        if items.is_empty() {
            return Err(RevenueError::Integrity);
        }
        let allocations = allocate_package_ssp(bundle_price, &items)?;
        self.accounting.post_pos_invoice_tx(&transaction, source_invoice_uuid, actor_user_uuid)?;
        let revenue_account = account_uuid_by_code(&transaction, "4100")?;
        let deferred_account = account_uuid_by_code(&transaction, "2150")?;
        self.accounting.post_journal_tx(
            &transaction,
            JournalInput {
                transaction_date_epoch: purchase_epoch_ms / 1000,
                source_module: JournalSource::PackageDeferredRevenue,
                source_document_uuid: wallet_uuid.clone(),
                narration: format!("Defer prepaid package revenue {package_uuid}"),
                lines: vec![
                    debit_line(&revenue_account, bundle_price),
                    credit_line(&deferred_account, bundle_price),
                ],
                reversed_journal_uuid: None,
            },
            actor_user_uuid,
        )?;
        let expiry_epoch_ms = purchase_epoch_ms
            .checked_add(
                i64::from(validity_days)
                    .checked_mul(86_400_000)
                    .ok_or(RevenueError::InvalidInput)?,
            )
            .ok_or(RevenueError::InvalidInput)?;
        transaction.execute(
            "INSERT INTO wabi_client_package_wallets (
                wallet_uuid, client_uuid, package_uuid, source_invoice_uuid,
                purchase_epoch_ms, expiry_epoch_ms, initial_deferred_liability_micros,
                remaining_deferred_liability_micros, status, state_ratchet_counter,
                wallet_blake3_state_mac
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7, 'active', 0, zeroblob(32))",
            params![
                wallet_uuid,
                client_uuid,
                package_uuid,
                source_invoice_uuid,
                purchase_epoch_ms,
                expiry_epoch_ms,
                bundle_price
            ],
        )?;
        for (index, item) in items.iter().enumerate() {
            transaction.execute(
                "INSERT INTO wabi_client_package_balances (
                    balance_uuid, wallet_uuid, target_service_or_product_uuid,
                    initial_units, consumed_units, remaining_units,
                    allocated_total_value_micros, allocated_recognition_per_unit_micros,
                    standalone_unit_price_micros
                 ) VALUES (?1, ?2, ?3, ?4, 0, ?4, ?5, ?6, ?7)",
                params![
                    Uuid::new_v4().to_string(),
                    wallet_uuid,
                    item.target_service_or_product_uuid,
                    item.total_units,
                    allocations[index],
                    allocations[index] / i64::from(item.total_units),
                    item.standalone_unit_price_micros
                ],
            )?;
        }
        let initial_mac = [0_u8; 32];
        append_wallet_state_event(&transaction, &self.wallet_key, &wallet_uuid, &initial_mac)?;
        transaction.commit()?;
        self.get_wallet(&wallet_uuid)
    }

    pub fn list_client_package_wallets(
        &self,
        client_uuid: &str,
    ) -> Result<Vec<PackageWalletSummary>, RevenueError> {
        parse_uuid(client_uuid)?;
        let connection = self.connection()?;
        let mut statement = connection.prepare(
            "SELECT wallet_uuid FROM wabi_client_package_wallets
             WHERE client_uuid = ?1 ORDER BY purchase_epoch_ms DESC",
        )?;
        let rows = statement.query_map([client_uuid], |row| row.get::<_, String>(0))?;
        let wallets = rows.collect::<Result<Vec<_>, _>>()?;
        drop(statement);
        wallets.iter().map(|wallet_uuid| self.get_wallet(wallet_uuid)).collect()
    }

    pub fn redeem_package_units(
        &self,
        input: PackageRedemptionInput,
        actor_user_uuid: &str,
    ) -> Result<PackageRedemptionResult, RevenueError> {
        parse_uuid(&input.wallet_uuid)?;
        parse_uuid(&input.target_service_or_product_uuid)?;
        parse_uuid(actor_user_uuid)?;
        if input.units == 0 || input.client_totp_or_signature_proof.trim().is_empty()
            || input.client_totp_or_signature_proof.len() > 2048
        {
            return Err(RevenueError::InvalidInput);
        }
        if let Some(appointment_uuid) = &input.appointment_uuid {
            parse_uuid(appointment_uuid)?;
        }
        if let Some(invoice_uuid) = &input.pos_invoice_uuid {
            parse_uuid(invoice_uuid)?;
        }
        let redemption_uuid = Uuid::new_v4().to_string();
        let timestamp_epoch_ms = now_epoch_ms();
        let mut connection = self.connection()?;
        let transaction =
            connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        verify_wallet_state_tx(&transaction, &self.wallet_key, &input.wallet_uuid)?;
        let (client_uuid, status, expiry, remaining_liability, previous_mac): (
            String,
            String,
            i64,
            i64,
            Vec<u8>,
        ) = transaction.query_row(
            "SELECT client_uuid, status, expiry_epoch_ms,
                    remaining_deferred_liability_micros, wallet_blake3_state_mac
             FROM wabi_client_package_wallets WHERE wallet_uuid = ?1",
            [&input.wallet_uuid],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?)),
        )?;
        if status != "active" {
            return Err(RevenueError::Conflict);
        }
        if timestamp_epoch_ms >= expiry {
            return Err(RevenueError::Expired);
        }
        let is_service: bool = transaction.query_row(
            "SELECT EXISTS(SELECT 1 FROM wabi_service_blueprints WHERE service_uuid = ?1)",
            [&input.target_service_or_product_uuid],
            |row| row.get(0),
        )?;
        let is_product: bool = transaction.query_row(
            "SELECT EXISTS(SELECT 1 FROM wabi_products WHERE product_uuid = ?1)",
            [&input.target_service_or_product_uuid],
            |row| row.get(0),
        )?;
        if is_service == is_product {
            return Err(RevenueError::Integrity);
        }
        if is_service {
            let appointment_uuid = input.appointment_uuid.as_deref()
                .ok_or(RevenueError::Conflict)?;
            let valid_appointment: bool = transaction.query_row(
                "SELECT EXISTS(SELECT 1 FROM wabi_appointments
                 WHERE appointment_uuid = ?1 AND client_uuid = ?2 AND service_uuid = ?3
                   AND status_state_machine IN ('completed_pending_payment', 'settled'))",
                params![appointment_uuid, client_uuid, input.target_service_or_product_uuid],
                |row| row.get(0),
            )?;
            if !valid_appointment || input.pos_invoice_uuid.is_some() {
                return Err(RevenueError::Conflict);
            }
        } else {
            let invoice_uuid = input.pos_invoice_uuid.as_deref()
                .ok_or(RevenueError::Conflict)?;
            let valid_invoice_line: bool = transaction.query_row(
                "SELECT EXISTS(
                    SELECT 1 FROM wabi_invoices AS invoice
                    JOIN wabi_invoice_lines AS line USING (invoice_uuid)
                    WHERE invoice.invoice_uuid = ?1 AND invoice.client_uuid = ?2
                      AND line.reference_item_uuid = ?3
                      AND line.item_nature = 'retail_product'
                 )",
                params![invoice_uuid, client_uuid, input.target_service_or_product_uuid],
                |row| row.get(0),
            )?;
            if !valid_invoice_line || input.appointment_uuid.is_some() {
                return Err(RevenueError::Conflict);
            }
        }
        let (balance_uuid, initial_units, consumed, remaining, total_allocated, _standalone_unit): (
            String,
            u32,
            u32,
            u32,
            i64,
            i64,
        ) = transaction
            .query_row(
                "SELECT balance_uuid, initial_units, consumed_units, remaining_units,
                        allocated_total_value_micros, standalone_unit_price_micros
                 FROM wabi_client_package_balances
                 WHERE wallet_uuid = ?1 AND target_service_or_product_uuid = ?2",
                params![input.wallet_uuid, input.target_service_or_product_uuid],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?, row.get(5)?)),
            )
            .optional()?
            .ok_or(RevenueError::NotFound)?;
        if input.units > remaining || initial_units == 0 {
            return Err(RevenueError::InsufficientBalance);
        }
        let new_consumed = consumed.checked_add(input.units).ok_or(RevenueError::InvalidInput)?;
        let cumulative_before = i128::from(total_allocated)
            .checked_mul(i128::from(consumed))
            .ok_or(RevenueError::InvalidInput)?
            / i128::from(initial_units);
        let cumulative_after = i128::from(total_allocated)
            .checked_mul(i128::from(new_consumed))
            .ok_or(RevenueError::InvalidInput)?
            / i128::from(initial_units);
        let recognized = i64::try_from(cumulative_after - cumulative_before)
            .map_err(|_| RevenueError::InvalidInput)?;
        if recognized > remaining_liability {
            return Err(RevenueError::Integrity);
        }
        let new_remaining_liability = remaining_liability
            .checked_sub(recognized)
            .ok_or(RevenueError::Integrity)?;
        let new_remaining_units = remaining - input.units;
        transaction.execute(
            "UPDATE wabi_client_package_balances
             SET consumed_units = ?1, remaining_units = ?2
             WHERE balance_uuid = ?3 AND remaining_units >= ?4",
            params![new_consumed, new_remaining_units, balance_uuid, input.units],
        )?;
        let all_units_remaining: i64 = transaction.query_row(
            "SELECT COALESCE(SUM(remaining_units), 0)
             FROM wabi_client_package_balances WHERE wallet_uuid = ?1",
            [&input.wallet_uuid],
            |row| row.get(0),
        )?;
        let new_status = if all_units_remaining == 0 { "redeemed" } else { "active" };
        transaction.execute(
            "UPDATE wabi_client_package_wallets
             SET remaining_deferred_liability_micros = ?1, status = ?2
             WHERE wallet_uuid = ?3 AND status = 'active'",
            params![new_remaining_liability, new_status, input.wallet_uuid],
        )?;

        let journal = if recognized > 0 {
            let deferred_account = account_uuid_by_code(&transaction, "2150")?;
            let earned_account = account_uuid_by_code(&transaction, "4150")?;
            Some(self.accounting.post_journal_tx(
                &transaction,
                JournalInput {
                    transaction_date_epoch: timestamp_epoch_ms / 1000,
                    source_module: JournalSource::PackageRevenueRecognition,
                    source_document_uuid: redemption_uuid.clone(),
                    narration: format!("Recognize package wallet {}", input.wallet_uuid),
                    lines: vec![
                        debit_line(&deferred_account, recognized),
                        credit_line(&earned_account, recognized),
                    ],
                    reversed_journal_uuid: None,
                },
                actor_user_uuid,
            )?)
        } else {
            None
        };
        let previous_state_mac: [u8; 32] = previous_mac
            .as_slice()
            .try_into()
            .map_err(|_| RevenueError::Integrity)?;
        append_wallet_state_event(
            &transaction,
            &self.wallet_key,
            &input.wallet_uuid,
            &previous_state_mac,
        )?;
        let previous_redemption_hash: Vec<u8> = transaction
            .query_row(
                "SELECT redemption_hash FROM wabi_package_redemption_log
                 WHERE wallet_uuid = ?1 ORDER BY timestamp_epoch_ms DESC LIMIT 1",
                [&input.wallet_uuid],
                |row| row.get(0),
            )
            .optional()?
            .unwrap_or_else(|| vec![0_u8; 32]);
        let previous_hash: [u8; 32] = previous_redemption_hash
            .as_slice()
            .try_into()
            .map_err(|_| RevenueError::Integrity)?;
        let proof = input.client_totp_or_signature_proof.trim();
        let serialized = serde_json::to_vec(&(
            redemption_uuid.as_str(),
            input.wallet_uuid.as_str(),
            balance_uuid.as_str(),
            input.appointment_uuid.as_deref(),
            input.pos_invoice_uuid.as_deref(),
            actor_user_uuid,
            input.units,
            recognized,
            timestamp_epoch_ms,
            proof,
        ))
        .map_err(|_| RevenueError::InvalidInput)?;
        let mut hash_input = Vec::with_capacity(32 + serialized.len());
        hash_input.extend_from_slice(&previous_hash);
        hash_input.extend_from_slice(&serialized);
        let redemption_hash: [u8; 32] = Sha3_256::digest(hash_input).into();
        transaction.execute(
            "INSERT INTO wabi_package_redemption_log (
                redemption_uuid, wallet_uuid, balance_uuid, appointment_uuid,
                pos_invoice_uuid, redeemed_by_staff_uuid, units_burned,
                recognized_revenue_micros, posted_gl_journal_uuid,
                client_totp_or_signature_proof, timestamp_epoch_ms,
                previous_redemption_hash, redemption_hash
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
            params![
                redemption_uuid,
                input.wallet_uuid,
                balance_uuid,
                input.appointment_uuid,
                input.pos_invoice_uuid,
                actor_user_uuid,
                input.units,
                recognized,
                journal.as_ref().map(|value| value.journal_uuid.as_str()),
                proof,
                timestamp_epoch_ms,
                previous_hash.as_slice(),
                redemption_hash.as_slice()
            ],
        )?;
        if recognized > 0 {
            if let Some(appointment_uuid) = input.appointment_uuid.as_deref() {
                let provider_staff_uuid: Option<String> = transaction.query_row(
                    "SELECT assigned_staff_uuid FROM wabi_appointment_segments
                     WHERE appointment_uuid = ?1 AND assigned_staff_uuid IS NOT NULL
                     ORDER BY stage_index LIMIT 1",
                    [appointment_uuid],
                    |row| row.get(0),
                ).optional()?;
                if let Some(provider_staff_uuid) = provider_staff_uuid {
                    transaction.execute(
                        "INSERT INTO wabi_package_commission_accrual_outbox (
                            redemption_uuid, appointment_uuid, provider_staff_uuid,
                            recognized_revenue_basis_micros, created_at_epoch_ms
                         ) VALUES (?1, ?2, ?3, ?4, ?5)",
                        params![
                            redemption_uuid,
                            appointment_uuid,
                            provider_staff_uuid,
                            recognized,
                            timestamp_epoch_ms
                        ],
                    )?;
                }
            }
        }
        transaction.commit()?;
        Ok(PackageRedemptionResult {
            redemption_uuid,
            recognized_revenue_micros: recognized,
            remaining_deferred_liability_micros: new_remaining_liability,
            remaining_units: new_remaining_units,
            posted_gl_journal_uuid: journal.map(|value| value.journal_uuid),
        })
    }

    pub fn refund_package_wallet(
        &self,
        wallet_uuid: &str,
        refund_cash_account_uuid: &str,
        admin_fee_micros: i64,
        actor_user_uuid: &str,
    ) -> Result<PackageRefundResult, RevenueError> {
        parse_uuid(wallet_uuid)?;
        parse_uuid(refund_cash_account_uuid)?;
        parse_uuid(actor_user_uuid)?;
        if admin_fee_micros < 0 {
            return Err(RevenueError::InvalidInput);
        }
        let mut connection = self.connection()?;
        let transaction =
            connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        verify_wallet_state_tx(&transaction, &self.wallet_key, wallet_uuid)?;
        let (package_uuid, source_invoice, status, remaining_liability, previous_mac): (
            String,
            String,
            String,
            i64,
            Vec<u8>,
        ) = transaction.query_row(
            "SELECT package_uuid, source_invoice_uuid, status,
                    remaining_deferred_liability_micros, wallet_blake3_state_mac
             FROM wabi_client_package_wallets WHERE wallet_uuid = ?1",
            [wallet_uuid],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?)),
        )?;
        if status != "active" {
            return Err(RevenueError::Conflict);
        }
        let (bundle_price, breakage_account, allow_partial_refund): (i64, Option<String>, bool) = transaction.query_row(
            "SELECT bundle_selling_price_micros, forfeiture_breakage_account_uuid,
                    allow_partial_refund
             FROM wabi_package_blueprints WHERE package_uuid = ?1",
            [&package_uuid],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )?;
        if !allow_partial_refund {
            return Err(RevenueError::Conflict);
        }
        let mut usage_statement = transaction.prepare(
            "SELECT consumed_units, standalone_unit_price_micros
             FROM wabi_client_package_balances WHERE wallet_uuid = ?1",
        )?;
        let usage_rows = usage_statement.query_map([wallet_uuid], |row| {
            Ok((row.get::<_, u32>(0)?, row.get::<_, i64>(1)?))
        })?;
        let consumed_usage = usage_rows.collect::<Result<Vec<_>, _>>()?;
        drop(usage_statement);
        let refund = early_termination_refund_micros(
            bundle_price,
            &consumed_usage,
            admin_fee_micros,
        )?;
        if refund > remaining_liability {
            return Err(RevenueError::Conflict);
        }
        let cash_category: String = transaction
            .query_row(
                "SELECT cash_flow_category FROM wabi_chart_of_accounts
                 WHERE account_uuid = ?1 AND account_class = 'asset'",
                [refund_cash_account_uuid],
                |row| row.get(0),
            )
            .optional()?
            .ok_or(RevenueError::NotFound)?;
        if cash_category != "cash" {
            return Err(RevenueError::InvalidInput);
        }
        let forfeiture = remaining_liability
            .checked_sub(refund)
            .ok_or(RevenueError::Integrity)?;
        let liability_account = account_uuid_by_code(&transaction, "2150")?;
        let breakage_account = breakage_account
            .unwrap_or(account_uuid_by_code(&transaction, "4150")?);
        let mut lines = Vec::new();
        if remaining_liability > 0 {
            lines.push(debit_line(&liability_account, remaining_liability));
        }
        if refund > 0 {
            lines.push(credit_line(refund_cash_account_uuid, refund));
        }
        if forfeiture > 0 {
            lines.push(credit_line(&breakage_account, forfeiture));
        }
        let cancellation_uuid = Uuid::new_v4().to_string();
        let journal = if lines.is_empty() {
            None
        } else {
            Some(self.accounting.post_journal_tx(
                &transaction,
                JournalInput {
                    transaction_date_epoch: now_epoch_ms() / 1000,
                    source_module: JournalSource::PackageRefund,
                    source_document_uuid: cancellation_uuid.clone(),
                    narration: format!("Refund/cancel prepaid package {wallet_uuid}"),
                    lines,
                    reversed_journal_uuid: None,
                },
                actor_user_uuid,
            )?)
        };
        transaction.execute(
            "UPDATE wabi_client_package_wallets
             SET remaining_deferred_liability_micros = 0, status = 'cancelled'
             WHERE wallet_uuid = ?1 AND status = 'active'",
            [wallet_uuid],
        )?;
        let previous_state_mac: [u8; 32] = previous_mac
            .as_slice()
            .try_into()
            .map_err(|_| RevenueError::Integrity)?;
        append_wallet_state_event(
            &transaction,
            &self.wallet_key,
            wallet_uuid,
            &previous_state_mac,
        )?;
        transaction.execute(
            "INSERT INTO wabi_package_cancellations (
                cancellation_uuid, wallet_uuid, source_invoice_uuid,
                refund_micros, forfeited_breakage_micros, admin_fee_micros,
                posted_gl_journal_uuid, actor_user_uuid, created_at_epoch_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                cancellation_uuid,
                wallet_uuid,
                source_invoice,
                refund,
                forfeiture,
                admin_fee_micros,
                journal.as_ref().map(|value| value.journal_uuid.as_str()),
                actor_user_uuid,
                now_epoch_ms()
            ],
        )?;
        transaction.commit()?;
        Ok(PackageRefundResult {
            wallet_uuid: wallet_uuid.to_owned(),
            refund_micros: refund,
            forfeited_breakage_micros: forfeiture,
            journal_uuid: journal.map(|value| value.journal_uuid),
            status: "cancelled".to_owned(),
        })
    }

    pub fn get_wallet(&self, wallet_uuid: &str) -> Result<PackageWalletSummary, RevenueError> {
        parse_uuid(wallet_uuid)?;
        let connection = self.connection()?;
        get_wallet_connection(&connection, wallet_uuid)
    }

    pub fn issue_voucher(
        &self,
        input: IssueVoucherInput,
        actor_user_uuid: &str,
    ) -> Result<IssuedVoucher, RevenueError> {
        parse_uuid(actor_user_uuid)?;
        if input.initial_value_micros <= 0 {
            return Err(RevenueError::InvalidInput);
        }
        if let Some(expiry) = input.expiry_epoch_ms {
            if expiry <= now_epoch_ms() {
                return Err(RevenueError::InvalidInput);
            }
        }
        if let Some(invoice_uuid) = &input.issued_by_invoice_uuid {
            parse_uuid(invoice_uuid)?;
        }
        if input.voucher_type == VoucherType::GiftCard && input.issued_by_invoice_uuid.is_none() {
            return Err(RevenueError::InvalidInput);
        }
        let voucher_uuid = Uuid::new_v4().to_string();
        let mut connection = self.connection()?;
        let transaction =
            connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let issue_epoch_ms = now_epoch_ms();
        let mut journal = None;
        if let Some(invoice_uuid) = &input.issued_by_invoice_uuid {
            if input.voucher_type == VoucherType::GiftCard {
                let sold_amount: i64 = transaction.query_row(
                    "SELECT COALESCE(SUM(line_net_total_micros), 0)
                     FROM wabi_invoice_lines
                     WHERE invoice_uuid = ?1 AND item_nature = 'gift_card_issue'",
                    [invoice_uuid],
                    |row| row.get(0),
                )?;
                if sold_amount != input.initial_value_micros {
                    return Err(RevenueError::Conflict);
                }
                self.accounting.post_pos_invoice_tx(
                    &transaction,
                    invoice_uuid,
                    actor_user_uuid,
                )?;
                let revenue_account = account_uuid_by_code(&transaction, "4100")?;
                let liability_account = account_uuid_by_code(&transaction, "2160")?;
                journal = Some(self.accounting.post_journal_tx(
                    &transaction,
                    JournalInput {
                        transaction_date_epoch: issue_epoch_ms / 1000,
                        source_module: JournalSource::VoucherIssue,
                        source_document_uuid: voucher_uuid.clone(),
                        narration: format!("Defer gift card value {voucher_uuid}"),
                        lines: vec![
                            debit_line(&revenue_account, input.initial_value_micros),
                            credit_line(&liability_account, input.initial_value_micros),
                        ],
                        reversed_journal_uuid: None,
                    },
                    actor_user_uuid,
                )?);
            }
        }

        let code = generate_voucher_code();
        let serial_blind_index = voucher_blind_index(&self.voucher_key, &code)?;
        let mut nonce = [0_u8; 24];
        OsRng.fill_bytes(&mut nonce);
        let cipher = XChaCha20Poly1305::new_from_slice(self.voucher_key.as_ref().as_slice())
            .map_err(|_| RevenueError::Integrity)?;
        let ciphertext = cipher
            .encrypt(
                XNonce::from_slice(&nonce),
                Payload {
                    msg: code.as_bytes(),
                    aad: voucher_uuid.as_bytes(),
                },
            )
            .map_err(|_| RevenueError::Integrity)?;
        let mut serial_encrypted = Vec::with_capacity(nonce.len() + ciphertext.len());
        serial_encrypted.extend_from_slice(&nonce);
        serial_encrypted.extend_from_slice(&ciphertext);
        let row_mac = voucher_row_mac(
            &self.voucher_key,
            &voucher_uuid,
            input.voucher_type,
            &serial_blind_index,
            &serial_encrypted,
            input.initial_value_micros,
            input.initial_value_micros,
            issue_epoch_ms,
            input.expiry_epoch_ms,
            input.issued_by_invoice_uuid.as_deref(),
            "active",
        )?;
        transaction.execute(
            "INSERT INTO wabi_cryptographic_vouchers (
                voucher_uuid, voucher_type, serial_blind_index, serial_encrypted,
                initial_value_micros, remaining_balance_micros, issue_epoch_ms,
                expiry_epoch_ms, issued_by_invoice_uuid, row_mac, status
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?5, ?6, ?7, ?8, ?9, 'active')",
            params![
                voucher_uuid,
                input.voucher_type.as_db(),
                serial_blind_index.as_slice(),
                serial_encrypted,
                input.initial_value_micros,
                issue_epoch_ms,
                input.expiry_epoch_ms,
                input.issued_by_invoice_uuid,
                row_mac.as_slice()
            ],
        )?;
        let previous_event_mac = [0_u8; 32];
        let event_mac = voucher_event_mac(
            &self.voucher_key,
            &voucher_uuid,
            &previous_event_mac,
            0,
            input.initial_value_micros,
            None,
            issue_epoch_ms,
        )?;
        transaction.execute(
            "INSERT INTO wabi_voucher_state_events (
                event_uuid, voucher_uuid, event_counter, previous_balance_micros,
                new_balance_micros, invoice_uuid, actor_user_uuid,
                previous_event_mac,
                created_at_epoch_ms, event_mac
             ) VALUES (?1, ?2, 1, 0, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                Uuid::new_v4().to_string(),
                voucher_uuid,
                input.initial_value_micros,
                input.issued_by_invoice_uuid,
                actor_user_uuid,
                previous_event_mac.as_slice(),
                issue_epoch_ms,
                event_mac.as_slice()
            ],
        )?;
        transaction.commit()?;
        Ok(IssuedVoucher {
            voucher_uuid,
            serial: code,
            voucher_type: input.voucher_type,
            initial_value_micros: input.initial_value_micros,
            remaining_balance_micros: input.initial_value_micros,
            expiry_epoch_ms: input.expiry_epoch_ms,
            journal_uuid: journal.map(|entry| entry.journal_uuid),
        })
    }

    pub fn redeem_voucher(
        &self,
        serial: &str,
        invoice_uuid: &str,
        amount_micros: i64,
        actor_user_uuid: &str,
    ) -> Result<VoucherRedemptionResult, RevenueError> {
        parse_uuid(invoice_uuid)?;
        parse_uuid(actor_user_uuid)?;
        if amount_micros <= 0 {
            return Err(RevenueError::InvalidInput);
        }
        let serial = canonical_voucher_code(serial)?;
        let blind_index = voucher_blind_index(&self.voucher_key, &serial)?;
        let mut connection = self.connection()?;
        let transaction =
            connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (
            voucher_uuid,
            voucher_type,
            encrypted,
            initial_value,
            previous_balance,
            issue_epoch_ms,
            expiry_epoch_ms,
            issued_by_invoice_uuid,
            stored_mac,
            status,
        ): (String, String, Vec<u8>, i64, i64, i64, Option<i64>, Option<String>, Vec<u8>, String) =
            transaction
                .query_row(
                    "SELECT voucher_uuid, voucher_type, serial_encrypted,
                            initial_value_micros, remaining_balance_micros, issue_epoch_ms,
                            expiry_epoch_ms, issued_by_invoice_uuid, row_mac, status
                     FROM wabi_cryptographic_vouchers WHERE serial_blind_index = ?1",
                    [blind_index.as_slice()],
                    |row| Ok((
                        row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?,
                        row.get(5)?, row.get(6)?, row.get(7)?, row.get(8)?, row.get(9)?,
                    )),
                )
                .optional()?
                .ok_or(RevenueError::NotFound)?;
        let voucher_type = VoucherType::from_db(&voucher_type)?;
        let expiry = expiry_epoch_ms;
        let computed_mac = voucher_row_mac(
            &self.voucher_key,
            &voucher_uuid,
            voucher_type,
            &blind_index,
            &encrypted,
            initial_value,
            previous_balance,
            issue_epoch_ms,
            expiry,
            issued_by_invoice_uuid.as_deref(),
            &status,
        )?;
        if stored_mac.as_slice().ct_eq(computed_mac.as_slice()).unwrap_u8() != 1 {
            return Err(RevenueError::Integrity);
        }
        if encrypted.len() < 24 {
            return Err(RevenueError::Integrity);
        }
        let cipher = XChaCha20Poly1305::new_from_slice(self.voucher_key.as_ref().as_slice())
            .map_err(|_| RevenueError::Integrity)?;
        let decrypted = cipher
            .decrypt(
                XNonce::from_slice(&encrypted[..24]),
                Payload {
                    msg: &encrypted[24..],
                    aad: voucher_uuid.as_bytes(),
                },
            )
            .map_err(|_| RevenueError::Integrity)?;
        if decrypted.as_slice().ct_eq(serial.as_bytes()).unwrap_u8() != 1 {
            return Err(RevenueError::Integrity);
        }
        if status != "active" {
            return Err(RevenueError::Conflict);
        }
        if expiry.is_some_and(|value| now_epoch_ms() >= value) {
            return Err(RevenueError::Expired);
        }
        if amount_micros > previous_balance {
            return Err(RevenueError::InsufficientBalance);
        }
        verify_voucher_event_chain(&transaction, &self.voucher_key, &voucher_uuid, previous_balance)?;
        let invoice_tender_total: i64 = transaction.query_row(
            "SELECT COALESCE(SUM(amount_in_base_currency_micros), 0)
             FROM wabi_payments WHERE invoice_uuid = ?1
               AND tender_type = 'store_credit' AND payment_direction = 'capture'",
            [invoice_uuid],
            |row| row.get(0),
        )?;
        if invoice_tender_total != amount_micros {
            return Err(RevenueError::Conflict);
        }
        let posted_journal = self.accounting.post_pos_invoice_tx(
            &transaction,
            invoice_uuid,
            actor_user_uuid,
        )?;
        let new_balance = previous_balance
            .checked_sub(amount_micros)
            .ok_or(RevenueError::Integrity)?;
        let new_status = if new_balance == 0 { "redeemed" } else { "active" };
        let new_mac = voucher_row_mac(
            &self.voucher_key,
            &voucher_uuid,
            voucher_type,
            &blind_index,
            &encrypted,
            initial_value,
            new_balance,
            issue_epoch_ms,
            expiry,
            issued_by_invoice_uuid.as_deref(),
            new_status,
        )?;
        let updated_rows = transaction.execute(
            "UPDATE wabi_cryptographic_vouchers
             SET remaining_balance_micros = ?1, status = ?2, row_mac = ?3
             WHERE voucher_uuid = ?4 AND remaining_balance_micros = ?5 AND status = 'active'",
            params![new_balance, new_status, new_mac.as_slice(), voucher_uuid, previous_balance],
        )?;
        if updated_rows != 1 {
            return Err(RevenueError::Conflict);
        }
        let previous_event_mac: Vec<u8> = transaction.query_row(
            "SELECT event_mac FROM wabi_voucher_state_events
             WHERE voucher_uuid = ?1 ORDER BY event_counter DESC LIMIT 1",
            [&voucher_uuid],
            |row| row.get(0),
        )?;
        let previous_event_mac: [u8; 32] = previous_event_mac
            .as_slice()
            .try_into()
            .map_err(|_| RevenueError::Integrity)?;
        let next_event_counter: i64 = transaction.query_row(
            "SELECT COALESCE(MAX(event_counter), 0) + 1
             FROM wabi_voucher_state_events WHERE voucher_uuid = ?1",
            [&voucher_uuid],
            |row| row.get(0),
        )?;
        let event_timestamp = now_epoch_ms();
        let event_mac = voucher_event_mac(
            &self.voucher_key,
            &voucher_uuid,
            &previous_event_mac,
            previous_balance,
            new_balance,
            Some(invoice_uuid),
            event_timestamp,
        )?;
        transaction.execute(
            "INSERT INTO wabi_voucher_state_events (
                event_uuid, voucher_uuid, event_counter, previous_balance_micros,
                new_balance_micros, invoice_uuid, actor_user_uuid,
                previous_event_mac, created_at_epoch_ms, event_mac
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                Uuid::new_v4().to_string(),
                voucher_uuid,
                next_event_counter,
                previous_balance,
                new_balance,
                invoice_uuid,
                actor_user_uuid,
                previous_event_mac.as_slice(),
                event_timestamp,
                event_mac.as_slice()
            ],
        )?;
        transaction.commit()?;
        Ok(VoucherRedemptionResult {
            voucher_uuid,
            amount_redeemed_micros: amount_micros,
            remaining_balance_micros: new_balance,
            invoice_journal_uuid: posted_journal.journal_uuid,
        })
    }

    pub fn apply_loyalty_event(
        &self,
        input: LoyaltyEventInput,
        actor_user_uuid: &str,
    ) -> Result<LoyaltyEventResult, RevenueError> {
        parse_uuid(&input.client_uuid)?;
        parse_uuid(actor_user_uuid)?;
        if input.points_delta == 0 || input.value_micros <= 0 {
            return Err(RevenueError::InvalidInput);
        }
        if let Some(invoice_uuid) = &input.invoice_uuid {
            parse_uuid(invoice_uuid)?;
        }
        if input.points_delta < 0 && input.invoice_uuid.is_none() {
            return Err(RevenueError::InvalidInput);
        }
        let event_uuid = Uuid::new_v4().to_string();
        let timestamp_epoch_ms = now_epoch_ms();
        let mut connection = self.connection()?;
        let transaction =
            connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        transaction.execute(
            "INSERT OR IGNORE INTO wabi_loyalty_wallets (
                client_uuid, points_balance, state_ratchet_counter,
                wallet_blake3_state_mac, updated_at_epoch_ms
             ) VALUES (?1, 0, 0, zeroblob(32), ?2)",
            params![input.client_uuid, timestamp_epoch_ms],
        )?;
        verify_loyalty_wallet(&transaction, &self.wallet_key, &input.client_uuid)?;
        let (old_balance, old_counter, previous_mac): (i64, i64, Vec<u8>) =
            transaction.query_row(
                "SELECT points_balance, state_ratchet_counter, wallet_blake3_state_mac
                 FROM wabi_loyalty_wallets WHERE client_uuid = ?1",
                [&input.client_uuid],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )?;
        let new_balance = old_balance
            .checked_add(input.points_delta)
            .filter(|value| *value >= 0)
            .ok_or(RevenueError::InsufficientBalance)?;
        let event_counter = old_counter
            .checked_add(1)
            .ok_or(RevenueError::Integrity)?;
        let previous_mac: [u8; 32] = previous_mac
            .as_slice()
            .try_into()
            .map_err(|_| RevenueError::Integrity)?;
        let mut journal = None;
        if input.points_delta > 0 {
            let expense_account = account_uuid_by_code(&transaction, "6100")?;
            let liability_account = account_uuid_by_code(&transaction, "2170")?;
            journal = Some(self.accounting.post_journal_tx(
                &transaction,
                JournalInput {
                    transaction_date_epoch: timestamp_epoch_ms / 1000,
                    source_module: JournalSource::LoyaltyAccrual,
                    source_document_uuid: event_uuid.clone(),
                    narration: format!("Accrue loyalty rewards for {}", input.client_uuid),
                    lines: vec![
                        debit_line(&expense_account, input.value_micros),
                        credit_line(&liability_account, input.value_micros),
                    ],
                    reversed_journal_uuid: None,
                },
                actor_user_uuid,
            )?);
        } else {
            let invoice_uuid = input.invoice_uuid.as_deref().ok_or(RevenueError::InvalidInput)?;
            let invoice_redemption: i64 = transaction.query_row(
                "SELECT COALESCE(SUM(amount_in_base_currency_micros), 0)
                 FROM wabi_payments WHERE invoice_uuid = ?1
                   AND tender_type = 'loyalty_redemption'
                   AND payment_direction = 'capture'",
                [invoice_uuid],
                |row| row.get(0),
            )?;
            if invoice_redemption != input.value_micros {
                return Err(RevenueError::Conflict);
            }
            journal = Some(self.accounting.post_pos_invoice_tx(
                &transaction,
                invoice_uuid,
                actor_user_uuid,
            )?);
        }
        let event_mac = loyalty_event_mac(
            &self.wallet_key,
            &previous_mac,
            &input.client_uuid,
            event_counter,
            input.points_delta,
            new_balance,
            input.value_micros,
            input.invoice_uuid.as_deref(),
            actor_user_uuid,
            timestamp_epoch_ms,
        )?;
        transaction.execute(
            "INSERT INTO wabi_loyalty_events (
                event_uuid, client_uuid, event_counter, points_delta,
                points_balance_after, value_micros, invoice_uuid, actor_user_uuid,
                previous_event_mac, event_mac, created_at_epoch_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            params![
                event_uuid,
                input.client_uuid,
                event_counter,
                input.points_delta,
                new_balance,
                input.value_micros,
                input.invoice_uuid,
                actor_user_uuid,
                previous_mac.as_slice(),
                event_mac.as_slice(),
                timestamp_epoch_ms
            ],
        )?;
        let updated_rows = transaction.execute(
            "UPDATE wabi_loyalty_wallets
             SET points_balance = ?1, state_ratchet_counter = ?2,
                 wallet_blake3_state_mac = ?3, updated_at_epoch_ms = ?4
             WHERE client_uuid = ?5 AND points_balance = ?6
               AND state_ratchet_counter = ?7 AND wallet_blake3_state_mac = ?8",
            params![
                new_balance,
                event_counter,
                event_mac.as_slice(),
                timestamp_epoch_ms,
                input.client_uuid,
                old_balance,
                old_counter,
                previous_mac.as_slice()
            ],
        )?;
        if updated_rows != 1 {
            return Err(RevenueError::Integrity);
        }
        transaction.commit()?;
        Ok(LoyaltyEventResult {
            client_uuid: input.client_uuid,
            points_delta: input.points_delta,
            points_balance: new_balance,
            value_micros: input.value_micros,
            journal_uuid: journal.map(|entry| entry.journal_uuid),
        })
    }

    pub fn get_loyalty_wallet(
        &self,
        client_uuid: &str,
    ) -> Result<LoyaltyWalletSummary, RevenueError> {
        parse_uuid(client_uuid)?;
        let connection = self.connection()?;
        let wallet: Option<(i64, i64)> = connection
            .query_row(
                "SELECT points_balance, state_ratchet_counter
                 FROM wabi_loyalty_wallets WHERE client_uuid = ?1",
                [client_uuid],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        match wallet {
            Some((points_balance, counter)) => Ok(LoyaltyWalletSummary {
                client_uuid: client_uuid.to_owned(),
                points_balance,
                state_ratchet_counter: u64::try_from(counter)
                    .map_err(|_| RevenueError::Integrity)?,
            }),
            None => Ok(LoyaltyWalletSummary {
                client_uuid: client_uuid.to_owned(),
                points_balance: 0,
                state_ratchet_counter: 0,
            }),
        }
    }

    pub fn refresh_association_rules(
        &self,
        minimum_support: f64,
        minimum_confidence: f64,
    ) -> Result<Vec<AssociationRule>, RevenueError> {
        let connection = self.connection()?;
        let mut statement = connection.prepare(
            "SELECT invoice_uuid, reference_item_uuid
             FROM wabi_invoice_lines
             WHERE reference_item_uuid IS NOT NULL
               AND item_nature IN ('retail_product', 'clinical_procedure', 'salon_service')
             ORDER BY invoice_uuid, reference_item_uuid",
        )?;
        let rows = statement.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        let mut grouped: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for row in rows {
            let (invoice_uuid, item_uuid) = row?;
            grouped.entry(invoice_uuid).or_default().push(item_uuid);
        }
        drop(statement);
        drop(connection);
        let transactions = grouped.into_values().collect::<Vec<_>>();
        let rules = mine_association_rules(&transactions, minimum_support, minimum_confidence)?;
        let mut connection = self.connection()?;
        let transaction =
            connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        transaction.execute("DELETE FROM wabi_association_rules_cache", [])?;
        let trained_at = now_epoch_ms();
        for rule in &rules {
            transaction.execute(
                "INSERT INTO wabi_association_rules_cache (
                    rule_uuid, antecedent_uuids_json, consequent_uuids_json,
                    support_ratio, confidence_ratio, lift_score, conviction_score,
                    last_trained_epoch_ms
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![
                    Uuid::new_v4().to_string(),
                    serde_json::to_string(&rule.antecedent_uuids)
                        .map_err(|_| RevenueError::Integrity)?,
                    serde_json::to_string(&rule.consequent_uuids)
                        .map_err(|_| RevenueError::Integrity)?,
                    rule.support_ratio,
                    rule.confidence_ratio,
                    rule.lift_score,
                    rule.conviction_score,
                    trained_at
                ],
            )?;
        }
        transaction.commit()?;
        Ok(rules)
    }

    pub fn recommend_associated_items(
        &self,
        antecedent_uuids: &[String],
    ) -> Result<Vec<AssociationRule>, RevenueError> {
        if antecedent_uuids.is_empty() || antecedent_uuids.len() > MAX_MARKET_BASKET_ITEMS {
            return Err(RevenueError::InvalidInput);
        }
        for item_uuid in antecedent_uuids {
            parse_uuid(item_uuid)?;
        }
        let requested = antecedent_uuids.iter().cloned().collect::<HashSet<_>>();
        let connection = self.connection()?;
        let mut statement = connection.prepare(
            "SELECT antecedent_uuids_json, consequent_uuids_json, support_ratio,
                    confidence_ratio, lift_score, conviction_score
             FROM wabi_association_rules_cache
             WHERE lift_score > 1.0
             ORDER BY confidence_ratio DESC, lift_score DESC",
        )?;
        let rows = statement.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, f64>(2)?,
                row.get::<_, f64>(3)?,
                row.get::<_, f64>(4)?,
                row.get::<_, f64>(5)?,
            ))
        })?;
        let mut matches = Vec::new();
        for row in rows {
            let (antecedents, consequents, support, confidence, lift, conviction) = row?;
            let antecedents: Vec<String> =
                serde_json::from_str(&antecedents).map_err(|_| RevenueError::Integrity)?;
            if antecedents.iter().all(|item| requested.contains(item))
                && antecedents.len() == requested.len()
            {
                matches.push(AssociationRule {
                    antecedent_uuids: antecedents,
                    consequent_uuids: serde_json::from_str(&consequents)
                        .map_err(|_| RevenueError::Integrity)?,
                    support_ratio: support,
                    confidence_ratio: confidence,
                    lift_score: lift,
                    conviction_score: conviction,
                });
            }
        }
        Ok(matches)
    }

    fn connection(&self) -> Result<std::sync::MutexGuard<'_, Connection>, RevenueError> {
        self.database
            .connection
            .lock()
            .map_err(|_| RevenueError::Database)
    }
}

#[derive(Serialize)]
#[derive(Deserialize)]
struct WalletRatchetSnapshot<'a> {
    wallet_uuid: &'a str,
    remaining_deferred_liability_micros: i64,
    balances: Vec<(String, u32)>,
}

fn validate_promotion_ast(value: &serde_json::Value) -> Result<(), RevenueError> {
    let encoded = serde_json::to_vec(value).map_err(|_| RevenueError::InvalidInput)?;
    if encoded.len() > 16_384 {
        return Err(RevenueError::InvalidInput);
    }
    let mut node_count = 0_usize;
    validate_promotion_ast_node(value, 0, &mut node_count)
}

fn validate_promotion_ast_node(
    value: &serde_json::Value,
    depth: usize,
    node_count: &mut usize,
) -> Result<(), RevenueError> {
    *node_count = node_count.checked_add(1).ok_or(RevenueError::InvalidInput)?;
    if depth > 12 || *node_count > 128 {
        return Err(RevenueError::InvalidInput);
    }
    let object = value.as_object().ok_or(RevenueError::InvalidInput)?;
    let node = object.get("node").and_then(serde_json::Value::as_str)
        .ok_or(RevenueError::InvalidInput)?;
    match node {
        "all" | "any" => {
            if object.len() != 2 {
                return Err(RevenueError::InvalidInput);
            }
            let children = object.get("children").and_then(serde_json::Value::as_array)
                .filter(|children| !children.is_empty() && children.len() <= 32)
                .ok_or(RevenueError::InvalidInput)?;
            for child in children {
                validate_promotion_ast_node(child, depth + 1, node_count)?;
            }
        }
        "not" => {
            if object.len() != 2 {
                return Err(RevenueError::InvalidInput);
            }
            validate_promotion_ast_node(
                object.get("child").ok_or(RevenueError::InvalidInput)?,
                depth + 1,
                node_count,
            )?;
        }
        "comparison" => {
            if object.len() != 4 {
                return Err(RevenueError::InvalidInput);
            }
            let field = object.get("field").and_then(serde_json::Value::as_str)
                .ok_or(RevenueError::InvalidInput)?;
            let operator = object.get("operator").and_then(serde_json::Value::as_str)
                .ok_or(RevenueError::InvalidInput)?;
            if !matches!(field, "minimum_quantity" | "client_rfm_tier" | "weekday_local" | "occupancy_ratio")
                || !matches!(operator, "eq" | "neq" | "gt" | "gte" | "lt" | "lte" | "in")
            {
                return Err(RevenueError::InvalidInput);
            }
            let comparison_value = object.get("value").ok_or(RevenueError::InvalidInput)?;
            let scalar = comparison_value.is_string() || comparison_value.is_boolean()
                || comparison_value.as_i64().is_some() || comparison_value.as_u64().is_some()
                || comparison_value.as_f64().is_some_and(f64::is_finite);
            let list = comparison_value.as_array().is_some_and(|values| {
                !values.is_empty() && values.len() <= 16 && values.iter().all(|item| {
                    item.is_string() || item.is_boolean() || item.as_i64().is_some()
                        || item.as_u64().is_some() || item.as_f64().is_some_and(f64::is_finite)
                })
            });
            if (operator == "in" && !list) || (operator != "in" && !scalar) {
                return Err(RevenueError::InvalidInput);
            }
        }
        _ => return Err(RevenueError::InvalidInput),
    }
    Ok(())
}

fn validate_promotion_reward(value: &serde_json::Value) -> Result<(), RevenueError> {
    let object = value.as_object().ok_or(RevenueError::InvalidInput)?;
    let kind = object.get("kind").and_then(serde_json::Value::as_str)
        .ok_or(RevenueError::InvalidInput)?;
    let (field, minimum, maximum) = match kind {
        "fixed_discount" => ("value_micros", 1_i64, i64::MAX),
        "percentage_discount" => ("rate_micros", 1_i64, REVENUE_SCALE),
        "unit_price_multiplier" => ("multiplier_micros", 1_i64, 2 * REVENUE_SCALE),
        _ => return Err(RevenueError::InvalidInput),
    };
    if object.len() != 2 {
        return Err(RevenueError::InvalidInput);
    }
    let value = object.get(field).and_then(serde_json::Value::as_i64)
        .filter(|number| (minimum..=maximum).contains(number))
        .ok_or(RevenueError::InvalidInput)?;
    let _ = value;
    Ok(())
}

fn validate_text(value: &str, max_bytes: usize) -> Result<(), RevenueError> {
    let trimmed = value.trim();
    if trimmed.is_empty() || trimmed.len() > max_bytes || trimmed.chars().any(char::is_control) {
        return Err(RevenueError::InvalidInput);
    }
    Ok(())
}

fn parse_uuid(value: &str) -> Result<(), RevenueError> {
    Uuid::parse_str(value)
        .map(|_| ())
        .map_err(|_| RevenueError::InvalidInput)
}

fn now_epoch_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis().min(i64::MAX as u128) as i64)
        .unwrap_or(0)
}

fn account_uuid_by_code(
    transaction: &Transaction<'_>,
    account_code: &str,
) -> Result<String, RevenueError> {
    transaction
        .query_row(
            "SELECT account_uuid FROM wabi_chart_of_accounts WHERE account_code = ?1",
            [account_code],
            |row| row.get(0),
        )
        .optional()?
        .ok_or(RevenueError::NotFound)
}

fn debit_line(account_uuid: &str, amount_micros: i64) -> JournalLineInput {
    JournalLineInput {
        account_uuid: account_uuid.to_owned(),
        cost_center_uuid: None,
        party_uuid: None,
        debit_micros: amount_micros,
        credit_micros: 0,
        tax_jurisdiction_code: None,
    }
}

fn credit_line(account_uuid: &str, amount_micros: i64) -> JournalLineInput {
    JournalLineInput {
        account_uuid: account_uuid.to_owned(),
        cost_center_uuid: None,
        party_uuid: None,
        debit_micros: 0,
        credit_micros: amount_micros,
        tax_jurisdiction_code: None,
    }
}

fn wallet_snapshot(
    connection: &Connection,
    wallet_uuid: &str,
) -> Result<(i64, Vec<(String, u32)>), RevenueError> {
    let liability = connection
        .query_row(
            "SELECT remaining_deferred_liability_micros
             FROM wabi_client_package_wallets WHERE wallet_uuid = ?1",
            [wallet_uuid],
            |row| row.get::<_, i64>(0),
        )
        .optional()?
        .ok_or(RevenueError::NotFound)?;
    let mut statement = connection.prepare(
        "SELECT balance_uuid, remaining_units FROM wabi_client_package_balances
         WHERE wallet_uuid = ?1 ORDER BY balance_uuid",
    )?;
    let rows = statement.query_map([wallet_uuid], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, u32>(1)?))
    })?;
    Ok((liability, rows.collect::<Result<Vec<_>, _>>()?))
}

fn wallet_state_mac(
    key: &[u8; 32],
    previous_mac: &[u8; 32],
    counter: u64,
    snapshot: &WalletRatchetSnapshot<'_>,
) -> Result<[u8; 32], RevenueError> {
    let serialized = serde_json::to_vec(snapshot).map_err(|_| RevenueError::Integrity)?;
    let mut hasher = blake3::Hasher::new_keyed(key);
    hasher.update(b"Wabi package wallet ratchet v1\0");
    hasher.update(previous_mac);
    hasher.update(&counter.to_be_bytes());
    hasher.update(&serialized);
    Ok(*hasher.finalize().as_bytes())
}

fn append_wallet_state_event(
    transaction: &Transaction<'_>,
    key: &[u8; 32],
    wallet_uuid: &str,
    expected_previous_mac: &[u8; 32],
) -> Result<(), RevenueError> {
    let (current_counter, current_mac): (i64, Vec<u8>) = transaction.query_row(
        "SELECT state_ratchet_counter, wallet_blake3_state_mac
         FROM wabi_client_package_wallets WHERE wallet_uuid = ?1",
        [wallet_uuid],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    let current_mac: [u8; 32] = current_mac
        .as_slice()
        .try_into()
        .map_err(|_| RevenueError::Integrity)?;
    if &current_mac != expected_previous_mac || current_counter < 0 {
        return Err(RevenueError::Integrity);
    }
    let next_counter = u64::try_from(current_counter)
        .map_err(|_| RevenueError::Integrity)?
        .checked_add(1)
        .ok_or(RevenueError::Integrity)?;
    let (liability, balances) = wallet_snapshot(transaction, wallet_uuid)?;
    let snapshot = WalletRatchetSnapshot {
        wallet_uuid,
        remaining_deferred_liability_micros: liability,
        balances,
    };
    let serialized = serde_json::to_vec(&snapshot).map_err(|_| RevenueError::Integrity)?;
    let state_mac = wallet_state_mac(key, expected_previous_mac, next_counter, &snapshot)?;
    transaction.execute(
        "INSERT INTO wabi_client_package_wallet_state_events (
            wallet_uuid, ratchet_counter, previous_state_mac, remaining_liability_micros,
            remaining_units_json, state_mac, created_at_epoch_ms
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![
            wallet_uuid,
            i64::try_from(next_counter).map_err(|_| RevenueError::Integrity)?,
            expected_previous_mac.as_slice(),
            liability,
            serialized,
            state_mac.as_slice(),
            now_epoch_ms()
        ],
    )?;
    let updated_rows = transaction.execute(
        "UPDATE wabi_client_package_wallets
         SET state_ratchet_counter = ?1, wallet_blake3_state_mac = ?2
         WHERE wallet_uuid = ?3 AND state_ratchet_counter = ?4
           AND wallet_blake3_state_mac = ?5",
        params![
            i64::try_from(next_counter).map_err(|_| RevenueError::Integrity)?,
            state_mac.as_slice(),
            wallet_uuid,
            current_counter,
            current_mac.as_slice()
        ],
    )?;
    if updated_rows != 1 {
        return Err(RevenueError::Integrity);
    }
    Ok(())
}

fn verify_wallet_state_tx(
    transaction: &Transaction<'_>,
    key: &[u8; 32],
    wallet_uuid: &str,
) -> Result<(), RevenueError> {
    let (counter, current_mac): (i64, Vec<u8>) = transaction
        .query_row(
            "SELECT state_ratchet_counter, wallet_blake3_state_mac
             FROM wabi_client_package_wallets WHERE wallet_uuid = ?1",
            [wallet_uuid],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?
        .ok_or(RevenueError::NotFound)?;
    if counter <= 0 {
        return Err(RevenueError::Integrity);
    }
    let mut statement = transaction.prepare(
        "SELECT ratchet_counter, previous_state_mac, remaining_liability_micros,
                remaining_units_json, state_mac
         FROM wabi_client_package_wallet_state_events
         WHERE wallet_uuid = ?1 ORDER BY ratchet_counter",
    )?;
    let rows = statement.query_map([wallet_uuid], |row| {
        Ok((
            row.get::<_, i64>(0)?,
            row.get::<_, Vec<u8>>(1)?,
            row.get::<_, i64>(2)?,
            row.get::<_, Vec<u8>>(3)?,
            row.get::<_, Vec<u8>>(4)?,
        ))
    })?;
    let events = rows.collect::<Result<Vec<_>, _>>()?;
    if i64::try_from(events.len()).map_err(|_| RevenueError::Integrity)? != counter {
        return Err(RevenueError::Integrity);
    }
    let mut previous_mac = [0_u8; 32];
    let mut latest_snapshot: Option<(i64, Vec<(String, u32)>)> = None;
    for (index, (stored_counter, previous, liability, serialized, stored_mac)) in
        events.into_iter().enumerate()
    {
        let expected_counter = i64::try_from(index + 1).map_err(|_| RevenueError::Integrity)?;
        if stored_counter != expected_counter || previous.as_slice() != previous_mac {
            return Err(RevenueError::Integrity);
        }
        let snapshot: WalletRatchetSnapshot<'_> =
            serde_json::from_slice(&serialized).map_err(|_| RevenueError::Integrity)?;
        if snapshot.wallet_uuid != wallet_uuid
            || snapshot.remaining_deferred_liability_micros != liability
        {
            return Err(RevenueError::Integrity);
        }
        let calculated = wallet_state_mac(key, &previous_mac, index as u64 + 1, &snapshot)?;
        if stored_mac.as_slice() != calculated {
            return Err(RevenueError::Integrity);
        }
        previous_mac = calculated;
        latest_snapshot = Some((liability, snapshot.balances));
    }
    let current_mac: [u8; 32] = current_mac
        .as_slice()
        .try_into()
        .map_err(|_| RevenueError::Integrity)?;
    let current_snapshot = wallet_snapshot(transaction, wallet_uuid)?;
    if current_mac != previous_mac || latest_snapshot.as_ref() != Some(&current_snapshot) {
        return Err(RevenueError::Integrity);
    }
    Ok(())
}

fn get_wallet_connection(
    connection: &Connection,
    wallet_uuid: &str,
) -> Result<PackageWalletSummary, RevenueError> {
    let (client_uuid, package_uuid, source_invoice_uuid, purchase_epoch_ms, expiry_epoch_ms,
        initial_deferred_liability_micros, remaining_deferred_liability_micros, status,
        state_ratchet_counter): (String, String, String, i64, i64, i64, i64, String, i64) =
        connection.query_row(
            "SELECT client_uuid, package_uuid, source_invoice_uuid, purchase_epoch_ms,
                    expiry_epoch_ms, initial_deferred_liability_micros,
                    remaining_deferred_liability_micros, status, state_ratchet_counter
             FROM wabi_client_package_wallets WHERE wallet_uuid = ?1",
            [wallet_uuid],
            |row| Ok((
                row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?,
                row.get(5)?, row.get(6)?, row.get(7)?, row.get(8)?,
            )),
        ).optional()?.ok_or(RevenueError::NotFound)?;
    let mut statement = connection.prepare(
        "SELECT balance_uuid, target_service_or_product_uuid, initial_units, consumed_units,
                remaining_units, allocated_total_value_micros,
                allocated_recognition_per_unit_micros
         FROM wabi_client_package_balances WHERE wallet_uuid = ?1 ORDER BY balance_uuid",
    )?;
    let rows = statement.query_map([wallet_uuid], |row| {
        Ok(PackageBalanceSummary {
            balance_uuid: row.get(0)?,
            target_service_or_product_uuid: row.get(1)?,
            initial_units: row.get(2)?,
            consumed_units: row.get(3)?,
            remaining_units: row.get(4)?,
            allocated_total_value_micros: row.get(5)?,
            allocated_recognition_per_unit_micros: row.get(6)?,
        })
    })?;
    let balances = rows.collect::<Result<Vec<_>, _>>()?;
    Ok(PackageWalletSummary {
        wallet_uuid: wallet_uuid.to_owned(),
        client_uuid,
        package_uuid,
        source_invoice_uuid,
        purchase_epoch_ms,
        expiry_epoch_ms,
        initial_deferred_liability_micros,
        remaining_deferred_liability_micros,
        status,
        state_ratchet_counter: u64::try_from(state_ratchet_counter)
            .map_err(|_| RevenueError::Integrity)?,
        balances,
    })
}

#[derive(Serialize)]
struct VoucherAuthPayload<'a> {
    domain: &'static str,
    voucher_uuid: &'a str,
    voucher_type: &'a str,
    blind_index: &'a [u8],
    encrypted_serial: &'a [u8],
    initial_value_micros: i64,
    remaining_balance_micros: i64,
    issue_epoch_ms: i64,
    expiry_epoch_ms: Option<i64>,
    issued_by_invoice_uuid: Option<&'a str>,
    status: &'a str,
}

fn generate_voucher_code() -> String {
    let mut random = [0_u8; 12];
    OsRng.fill_bytes(&mut random);
    let raw = random
        .iter()
        .map(|byte| VOUCHER_ALPHABET[(byte & 31) as usize] as char)
        .collect::<String>();
    format!(
        "WABI-{}-{}-{}",
        &raw[0..4],
        &raw[4..8],
        &raw[8..12]
    )
}

fn canonical_voucher_code(value: &str) -> Result<String, RevenueError> {
    let compact = value
        .trim()
        .chars()
        .filter(|character| *character != '-')
        .collect::<String>()
        .to_ascii_uppercase();
    if compact.len() != 16
        || !compact.starts_with("WABI")
        || !compact[4..]
            .bytes()
            .all(|byte| VOUCHER_ALPHABET.contains(&byte))
    {
        return Err(RevenueError::InvalidInput);
    }
    let raw = &compact[4..];
    Ok(format!(
        "WABI-{}-{}-{}",
        &raw[0..4],
        &raw[4..8],
        &raw[8..12]
    ))
}

fn voucher_blind_index(key: &[u8; 32], serial: &str) -> Result<[u8; 32], RevenueError> {
    let mut mac = <Hmac<Sha3_256> as HmacTrait>::new_from_slice(key).map_err(|_| RevenueError::Integrity)?;
    mac.update(b"Wabi voucher blind index v1\0");
    mac.update(serial.as_bytes());
    Ok(mac.finalize().into_bytes().into())
}

fn voucher_row_mac(
    key: &[u8; 32],
    voucher_uuid: &str,
    voucher_type: VoucherType,
    blind_index: &[u8; 32],
    encrypted_serial: &[u8],
    initial_value_micros: i64,
    remaining_balance_micros: i64,
    issue_epoch_ms: i64,
    expiry_epoch_ms: Option<i64>,
    issued_by_invoice_uuid: Option<&str>,
    status: &str,
) -> Result<[u8; 32], RevenueError> {
    let type_value = voucher_type.as_db();
    let payload = VoucherAuthPayload {
        domain: "Wabi voucher record v1",
        voucher_uuid,
        voucher_type: type_value,
        blind_index,
        encrypted_serial,
        initial_value_micros,
        remaining_balance_micros,
        issue_epoch_ms,
        expiry_epoch_ms,
        issued_by_invoice_uuid,
        status,
    };
    let encoded = serde_json::to_vec(&payload).map_err(|_| RevenueError::Integrity)?;
    let mut mac = <Hmac<Sha3_256> as HmacTrait>::new_from_slice(key).map_err(|_| RevenueError::Integrity)?;
    mac.update(&encoded);
    Ok(mac.finalize().into_bytes().into())
}

fn voucher_event_mac(
    key: &[u8; 32],
    voucher_uuid: &str,
    previous_event_mac: &[u8; 32],
    previous_balance_micros: i64,
    new_balance_micros: i64,
    invoice_uuid: Option<&str>,
    timestamp_epoch_ms: i64,
) -> Result<[u8; 32], RevenueError> {
    let payload = serde_json::to_vec(&(
        "Wabi voucher event v1",
        voucher_uuid,
        previous_event_mac,
        previous_balance_micros,
        new_balance_micros,
        invoice_uuid,
        timestamp_epoch_ms,
    ))
    .map_err(|_| RevenueError::Integrity)?;
    let mut mac = <Hmac<Sha3_256> as HmacTrait>::new_from_slice(key).map_err(|_| RevenueError::Integrity)?;
    mac.update(&payload);
    Ok(mac.finalize().into_bytes().into())
}

fn verify_voucher_event_chain(
    transaction: &Transaction<'_>,
    key: &[u8; 32],
    voucher_uuid: &str,
    current_balance_micros: i64,
) -> Result<(), RevenueError> {
    let mut statement = transaction.prepare(
        "SELECT event_counter, previous_balance_micros, new_balance_micros, invoice_uuid,
                previous_event_mac, created_at_epoch_ms, event_mac
         FROM wabi_voucher_state_events
         WHERE voucher_uuid = ?1 ORDER BY event_counter",
    )?;
    let rows = statement.query_map([voucher_uuid], |row| {
        Ok((
            row.get::<_, i64>(0)?,
            row.get::<_, i64>(1)?,
            row.get::<_, i64>(2)?,
            row.get::<_, Option<String>>(3)?,
            row.get::<_, Vec<u8>>(4)?,
            row.get::<_, i64>(5)?,
            row.get::<_, Vec<u8>>(6)?,
        ))
    })?;
    let events = rows.collect::<Result<Vec<_>, _>>()?;
    if events.is_empty() {
        return Err(RevenueError::Integrity);
    }
    let mut previous_mac = [0_u8; 32];
    let mut last_balance = 0_i64;
    for (index, (counter, previous_balance, new_balance, invoice_uuid, recorded_previous, timestamp, recorded_mac))
        in events.into_iter().enumerate()
    {
        if counter != i64::try_from(index + 1).map_err(|_| RevenueError::Integrity)?
            || recorded_previous.as_slice().ct_eq(previous_mac.as_slice()).unwrap_u8() != 1
            || previous_balance != last_balance
        {
            return Err(RevenueError::Integrity);
        }
        let calculated = voucher_event_mac(
            key,
            voucher_uuid,
            &previous_mac,
            previous_balance,
            new_balance,
            invoice_uuid.as_deref(),
            timestamp,
        )?;
        if recorded_mac.as_slice().ct_eq(calculated.as_slice()).unwrap_u8() != 1 {
            return Err(RevenueError::Integrity);
        }
        previous_mac = calculated;
        last_balance = new_balance;
    }
    if last_balance != current_balance_micros {
        return Err(RevenueError::Integrity);
    }
    Ok(())
}

fn loyalty_event_mac(
    key: &[u8; 32],
    previous_mac: &[u8; 32],
    client_uuid: &str,
    counter: i64,
    points_delta: i64,
    balance_after: i64,
    value_micros: i64,
    invoice_uuid: Option<&str>,
    actor_user_uuid: &str,
    timestamp_epoch_ms: i64,
) -> Result<[u8; 32], RevenueError> {
    let payload = serde_json::to_vec(&(
        "Wabi loyalty ratchet v1",
        previous_mac,
        client_uuid,
        counter,
        points_delta,
        balance_after,
        value_micros,
        invoice_uuid,
        actor_user_uuid,
        timestamp_epoch_ms,
    ))
    .map_err(|_| RevenueError::Integrity)?;
    let mut hasher = blake3::Hasher::new_keyed(key);
    hasher.update(&payload);
    Ok(*hasher.finalize().as_bytes())
}

fn verify_loyalty_wallet(
    transaction: &Transaction<'_>,
    key: &[u8; 32],
    client_uuid: &str,
) -> Result<(), RevenueError> {
    let (balance, counter, stored_mac): (i64, i64, Vec<u8>) = transaction.query_row(
        "SELECT points_balance, state_ratchet_counter, wallet_blake3_state_mac
         FROM wabi_loyalty_wallets WHERE client_uuid = ?1",
        [client_uuid],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
    )?;
    if balance < 0 || counter < 0 {
        return Err(RevenueError::Integrity);
    }
    let stored_mac: [u8; 32] = stored_mac
        .as_slice()
        .try_into()
        .map_err(|_| RevenueError::Integrity)?;
    let mut statement = transaction.prepare(
        "SELECT event_counter, points_delta, points_balance_after, value_micros,
                invoice_uuid, actor_user_uuid, previous_event_mac, event_mac,
                created_at_epoch_ms
         FROM wabi_loyalty_events WHERE client_uuid = ?1 ORDER BY event_counter",
    )?;
    let rows = statement.query_map([client_uuid], |row| {
        Ok((
            row.get::<_, i64>(0)?,
            row.get::<_, i64>(1)?,
            row.get::<_, i64>(2)?,
            row.get::<_, i64>(3)?,
            row.get::<_, Option<String>>(4)?,
            row.get::<_, String>(5)?,
            row.get::<_, Vec<u8>>(6)?,
            row.get::<_, Vec<u8>>(7)?,
            row.get::<_, i64>(8)?,
        ))
    })?;
    let events = rows.collect::<Result<Vec<_>, _>>()?;
    if i64::try_from(events.len()).map_err(|_| RevenueError::Integrity)? != counter {
        return Err(RevenueError::Integrity);
    }
    let mut previous_mac = [0_u8; 32];
    let mut expected_balance = 0_i64;
    for (index, (
        event_counter,
        points_delta,
        points_balance_after,
        value_micros,
        invoice_uuid,
        actor_user_uuid,
        recorded_previous_mac,
        recorded_mac,
        timestamp_epoch_ms,
    )) in events.into_iter().enumerate()
    {
        let expected_counter = i64::try_from(index + 1).map_err(|_| RevenueError::Integrity)?;
        expected_balance = expected_balance
            .checked_add(points_delta)
            .filter(|value| *value >= 0)
            .ok_or(RevenueError::Integrity)?;
        if event_counter != expected_counter
            || points_balance_after != expected_balance
            || recorded_previous_mac
                .as_slice()
                .ct_eq(previous_mac.as_slice())
                .unwrap_u8()
                != 1
        {
            return Err(RevenueError::Integrity);
        }
        let calculated = loyalty_event_mac(
            key,
            &previous_mac,
            client_uuid,
            event_counter,
            points_delta,
            points_balance_after,
            value_micros,
            invoice_uuid.as_deref(),
            &actor_user_uuid,
            timestamp_epoch_ms,
        )?;
        if recorded_mac
            .as_slice()
            .ct_eq(calculated.as_slice())
            .unwrap_u8()
            != 1
        {
            return Err(RevenueError::Integrity);
        }
        previous_mac = calculated;
    }
    if expected_balance != balance || previous_mac != stored_mac {
        return Err(RevenueError::Integrity);
    }
    Ok(())
}

#[derive(Default)]
struct FpNode {
    item: Option<String>,
    count: u64,
    parent: Option<usize>,
    children: BTreeMap<String, usize>,
    next: Option<usize>,
}

#[derive(Default)]
struct FpHeader {
    support: u64,
    first: Option<usize>,
    last: Option<usize>,
}

struct FpTree {
    nodes: Vec<FpNode>,
    header: BTreeMap<String, FpHeader>,
}

impl FpTree {
    fn from_weighted_paths(
        paths: &[(Vec<String>, u64)],
        minimum_count: u64,
    ) -> Result<Option<Self>, RevenueError> {
        let mut frequencies = BTreeMap::<String, u64>::new();
        for (path, count) in paths {
            for item in path {
                let entry = frequencies.entry(item.clone()).or_default();
                *entry = entry.checked_add(*count).ok_or(RevenueError::InvalidInput)?;
            }
        }
        frequencies.retain(|_, count| *count >= minimum_count);
        if frequencies.is_empty() {
            return Ok(None);
        }
        let mut ordering = frequencies
            .iter()
            .map(|(item, count)| (item.clone(), *count))
            .collect::<Vec<_>>();
        ordering.sort_by(|left, right| right.1.cmp(&left.1).then_with(|| left.0.cmp(&right.0)));
        let ranks = ordering
            .iter()
            .enumerate()
            .map(|(index, (item, _))| (item.clone(), index))
            .collect::<HashMap<_, _>>();
        let mut tree = Self {
            nodes: vec![FpNode::default()],
            header: frequencies
                .into_iter()
                .map(|(item, support)| (item, FpHeader {
                    support,
                    first: None,
                    last: None,
                }))
                .collect(),
        };
        for (path, count) in paths {
            if *count == 0 {
                continue;
            }
            let mut filtered = path
                .iter()
                .filter(|item| tree.header.contains_key(*item))
                .cloned()
                .collect::<Vec<_>>();
            filtered.sort_by_key(|item| ranks.get(item).copied().unwrap_or(usize::MAX));
            let mut parent = 0_usize;
            for item in filtered {
                let child = match tree.nodes[parent].children.get(&item).copied() {
                    Some(index) => index,
                    None => {
                        let index = tree.nodes.len();
                        tree.nodes.push(FpNode {
                            item: Some(item.clone()),
                            count: 0,
                            parent: Some(parent),
                            children: BTreeMap::new(),
                            next: None,
                        });
                        tree.nodes[parent].children.insert(item.clone(), index);
                        let header = tree.header.get_mut(&item).ok_or(RevenueError::Integrity)?;
                        if let Some(last) = header.last {
                            tree.nodes[last].next = Some(index);
                        } else {
                            header.first = Some(index);
                        }
                        header.last = Some(index);
                        index
                    }
                };
                tree.nodes[child].count = tree.nodes[child]
                    .count
                    .checked_add(*count)
                    .ok_or(RevenueError::InvalidInput)?;
                parent = child;
            }
        }
        Ok(Some(tree))
    }

    fn mine(
        &self,
        suffix: &[String],
        minimum_count: u64,
        frequent_itemsets: &mut BTreeMap<Vec<String>, u64>,
    ) -> Result<(), RevenueError> {
        let mut items = self
            .header
            .iter()
            .map(|(item, entry)| (item.clone(), entry.support))
            .collect::<Vec<_>>();
        items.sort_by(|left, right| left.1.cmp(&right.1).then_with(|| left.0.cmp(&right.0)));
        for (item, support) in items {
            if support < minimum_count {
                continue;
            }
            let mut new_suffix = suffix.to_vec();
            new_suffix.push(item.clone());
            new_suffix.sort();
            frequent_itemsets.insert(new_suffix.clone(), support);
            let header = self.header.get(&item).ok_or(RevenueError::Integrity)?;
            let mut conditional_paths = Vec::new();
            let mut node_index = header.first;
            while let Some(index) = node_index {
                let node = self.nodes.get(index).ok_or(RevenueError::Integrity)?;
                let mut path = Vec::new();
                let mut parent = node.parent;
                while let Some(parent_index) = parent {
                    let parent_node = self.nodes.get(parent_index).ok_or(RevenueError::Integrity)?;
                    if let Some(parent_item) = &parent_node.item {
                        path.push(parent_item.clone());
                    }
                    parent = parent_node.parent;
                }
                if !path.is_empty() {
                    conditional_paths.push((path, node.count));
                }
                node_index = node.next;
            }
            if let Some(conditional_tree) =
                FpTree::from_weighted_paths(&conditional_paths, minimum_count)?
            {
                conditional_tree.mine(&new_suffix, minimum_count, frequent_itemsets)?;
            }
        }
        Ok(())
    }
}

pub fn mine_association_rules(
    transactions: &[Vec<String>],
    minimum_support: f64,
    minimum_confidence: f64,
) -> Result<Vec<AssociationRule>, RevenueError> {
    if transactions.is_empty()
        || transactions.len() > 100_000
        || !minimum_support.is_finite()
        || !(0.0..=1.0).contains(&minimum_support)
        || !minimum_confidence.is_finite()
        || !(0.0..=1.0).contains(&minimum_confidence)
        || transactions
            .iter()
            .any(|items| items.len() > MAX_MARKET_BASKET_ITEMS)
    {
        return Err(RevenueError::InvalidInput);
    }
    let mut normalized = Vec::with_capacity(transactions.len());
    for transaction in transactions {
        let mut unique = transaction.iter().cloned().collect::<HashSet<_>>();
        for item in &unique {
            if item.is_empty() || item.len() > 64 {
                return Err(RevenueError::InvalidInput);
            }
        }
        let mut items = unique.drain().collect::<Vec<_>>();
        items.sort();
        normalized.push(items);
    }
    let minimum_count = (minimum_support * normalized.len() as f64).ceil().max(1.0) as u64;
    let weighted_paths = normalized
        .into_iter()
        .map(|items| (items, 1_u64))
        .collect::<Vec<_>>();
    let mut frequent_itemsets = BTreeMap::new();
    if let Some(tree) = FpTree::from_weighted_paths(&weighted_paths, minimum_count)? {
        tree.mine(&[], minimum_count, &mut frequent_itemsets)?;
    }
    let total_transactions = transactions.len() as f64;
    let mut rules = Vec::new();
    for (itemset, count) in &frequent_itemsets {
        if itemset.len() < 2 {
            continue;
        }
        let subset_count = 1_usize << itemset.len();
        for mask in 1..subset_count - 1 {
            let mut antecedent = Vec::new();
            let mut consequent = Vec::new();
            for (index, item) in itemset.iter().enumerate() {
                if mask & (1 << index) != 0 {
                    antecedent.push(item.clone());
                } else {
                    consequent.push(item.clone());
                }
            }
            let antecedent_support = *frequent_itemsets
                .get(&antecedent)
                .ok_or(RevenueError::Integrity)? as f64;
            let consequent_support = *frequent_itemsets
                .get(&consequent)
                .ok_or(RevenueError::Integrity)? as f64;
            let support_ratio = *count as f64 / total_transactions;
            let confidence_ratio = *count as f64 / antecedent_support;
            let consequent_ratio = consequent_support / total_transactions;
            let lift_score = confidence_ratio / consequent_ratio;
            if support_ratio < minimum_support
                || confidence_ratio < minimum_confidence
                || lift_score <= 1.25
            {
                continue;
            }
            let conviction_score = if confidence_ratio >= 1.0 {
                f64::MAX
            } else {
                (1.0 - consequent_ratio) / (1.0 - confidence_ratio)
            };
            rules.push(AssociationRule {
                antecedent_uuids: antecedent,
                consequent_uuids: consequent,
                support_ratio,
                confidence_ratio,
                lift_score,
                conviction_score,
            });
        }
    }
    rules.sort_by(|left, right| {
        right
            .confidence_ratio
            .total_cmp(&left.confidence_ratio)
            .then_with(|| right.lift_score.total_cmp(&left.lift_score))
            .then_with(|| left.antecedent_uuids.cmp(&right.antecedent_uuids))
    });
    Ok(rules)
}
