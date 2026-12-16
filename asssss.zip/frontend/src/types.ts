export type BusinessMode = "retail" | "clinic" | "salon";

export interface DailyRollup {
  rollup_date_int: number;
  business_dimension: string;
  revenue_gross_micros: number;
  revenue_net_micros: number;
  cogs_product_micros: number;
  cogs_backbar_bom_micros: number;
  direct_commission_micros: number;
  allocated_overhead_micros: number;
  net_operating_income_micros: number;
  active_client_count: number;
  new_client_count: number;
}

export interface ExecutiveAnalyticsSnapshot {
  daily_rollups: DailyRollup[];
  quarantined_match_count: number;
  open_match_count: number;
  security_event_count_30d: number;
}

export interface CashFlowSimulationInput {
  initial_cash_micros: number;
  base_daily_revenue_micros: number;
  base_daily_product_cost_micros: number;
  deterministic_outflows_micros: number[];
  horizon_days: number;
  trajectory_count: number;
  driver: {
    mean_shock: [number, number, number, number];
    covariance: [
      [number, number, number, number],
      [number, number, number, number],
      [number, number, number, number],
      [number, number, number, number],
    ];
  };
}

export interface CashFlowFanBandPoint {
  day: number;
  p05_micros: number;
  p50_micros: number;
  p95_micros: number;
}

export interface CashFlowSimulationResult {
  trajectories: number;
  horizon_days: number;
  terminal_p05_micros: number;
  terminal_p50_micros: number;
  terminal_p95_micros: number;
  liquidity_crunch_probability_micros: number;
  cash_var_95_micros: number;
  cash_var_99_micros: number;
  cash_cvar_95_micros: number;
  cash_cvar_99_micros: number;
  fan_band: CashFlowFanBandPoint[];
}

export interface ThreeWayMatchInput {
  po_unit_price_micros: number;
  invoice_unit_price_micros: number;
  ordered_quantity_micros: number;
  received_quantity_micros: number;
  invoiced_quantity_micros: number;
  price_tolerance: number;
  quantity_tolerance: number;
}

export interface ThreeWayMatchResult {
  price_variance_micros: number;
  quantity_variance_micros: number;
  price_divergence: number;
  quantity_divergence: number;
  payable_quarantined: boolean;
  status: "exact_match" | "within_tolerance_auto_approved" | "exception_quarantined";
}

export interface ThreeWayMatchRequest extends Omit<ThreeWayMatchInput, "po_unit_price_micros" | "invoice_unit_price_micros" | "ordered_quantity_micros" | "received_quantity_micros" | "invoiced_quantity_micros"> {
  po_uuid: string;
  product_uuid: string;
  goods_receipt_movement_uuid: string;
  vendor_bill_expense_uuid: string;
  billed_unit_price_micros: number;
  billed_quantity_micros: number;
}

export interface PersistedThreeWayMatch {
  match_uuid: string;
  result: ThreeWayMatchResult;
}

export interface SupplierAlternative {
  supplier_uuid: string;
  cost_micros: number;
  lead_time_variance_days_micros: number;
  freshness_score_micros: number;
  quality_score_micros: number;
}

export interface AhpResult {
  criterion_weights: [number, number, number, number];
  consistency_ratio: number;
  supplier_scores: [string, number][];
}

export interface CohortObservation {
  duration_days: number;
  event_observed: boolean;
}

export interface SurvivalPoint {
  duration_days: number;
  at_risk: number;
  events: number;
  censored: number;
  survival_probability: number;
  standard_error: number;
  lower_95: number;
  upper_95: number;
}

export interface DemandItem {
  item_uuid: string;
  revenue_micros: number;
  demand_history: number[];
}

export interface DemandClassification {
  item_uuid: string;
  revenue_share_cumulative: number;
  coefficient_of_variation: number;
  classification: { abc: "A" | "B" | "C"; xyz: "X" | "Y" | "Z" };
}

export interface LoginSession {
  user_id: string;
  username: string;
  permissions_bitmask: number;
  session_token: string;
}

export type PackageDomainType =
  | "clinic_treatment_course"
  | "salon_bridal_bundle"
  | "store_subscription_box";

export type RevenueVoucherType =
  | "gift_card"
  | "store_credit_note"
  | "promotional_coupon";

export interface PackageItemInput {
  target_service_or_product_uuid: string;
  total_units: number;
  standalone_unit_price_micros: number;
}

export interface PackageBlueprintInput {
  code: string;
  name: string;
  domain_type: PackageDomainType;
  bundle_selling_price_micros: number;
  validity_duration_days: number;
  allow_partial_refund: boolean;
  forfeiture_breakage_account_uuid: string | null;
  items: PackageItemInput[];
}

export interface PackageItemSummary {
  item_uuid: string;
  target_service_or_product_uuid: string;
  total_units: number;
  standalone_unit_price_micros: number;
  allocated_total_value_micros: number;
  allocated_unit_value_micros: number;
}

export interface PackageBlueprintSummary {
  package_uuid: string;
  code: string;
  name: string;
  domain_type: PackageDomainType;
  standalone_gross_total_micros: number;
  bundle_selling_price_micros: number;
  validity_duration_days: number;
  allow_partial_refund: boolean;
  forfeiture_breakage_account_uuid: string | null;
  items: PackageItemSummary[];
}

export interface PackageBalanceSummary {
  balance_uuid: string;
  target_service_or_product_uuid: string;
  initial_units: number;
  consumed_units: number;
  remaining_units: number;
  allocated_total_value_micros: number;
  allocated_recognition_per_unit_micros: number;
}

export interface PackageWalletSummary {
  wallet_uuid: string;
  client_uuid: string;
  package_uuid: string;
  source_invoice_uuid: string;
  purchase_epoch_ms: number;
  expiry_epoch_ms: number;
  initial_deferred_liability_micros: number;
  remaining_deferred_liability_micros: number;
  status: string;
  state_ratchet_counter: number;
  balances: PackageBalanceSummary[];
}

export interface PackageRedemptionInput {
  wallet_uuid: string;
  target_service_or_product_uuid: string;
  units: number;
  appointment_uuid: string | null;
  pos_invoice_uuid: string | null;
  client_totp_or_signature_proof: string;
}

export interface PackageRedemptionResult {
  redemption_uuid: string;
  recognized_revenue_micros: number;
  remaining_deferred_liability_micros: number;
  remaining_units: number;
  posted_gl_journal_uuid: string | null;
}

export interface IssueRevenueVoucherInput {
  voucher_type: RevenueVoucherType;
  initial_value_micros: number;
  expiry_epoch_ms: number | null;
  issued_by_invoice_uuid: string | null;
}

export interface IssuedRevenueVoucher {
  voucher_uuid: string;
  serial: string;
  voucher_type: RevenueVoucherType;
  initial_value_micros: number;
  remaining_balance_micros: number;
  expiry_epoch_ms: number | null;
  journal_uuid: string | null;
}

export interface PromotionCartLine {
  item_uuid: string;
  quantity: number;
  unit_price_micros: number;
  moving_average_cost_micros: number;
  bom_cost_micros: number;
  minimum_margin_micros: number;
}

export interface PromotionCandidate {
  promo_uuid: string;
  total_savings_micros: number;
  quantities_by_cart_line: number[];
  discounts_by_cart_line_micros: number[];
  exclusivity_group_id: string | null;
}

export interface PromotionSolution {
  selected_promo_uuids: string[];
  total_savings_micros: number;
  resulting_line_totals_micros: number[];
}

export type RevenuePromotionNature =
  | "bogo_free"
  | "mix_and_match_bundle"
  | "tiered_volume_bracket"
  | "off_peak_yield_multiplier"
  | "client_rfm_tier_exclusive";

export interface RevenuePromotionRuleInput {
  name: string;
  promo_nature: RevenuePromotionNature;
  conditions_ast: Record<string, unknown>;
  reward_formula: Record<string, unknown>;
  priority_weight: number;
  exclusivity_group_id: string | null;
  enforce_margin_floor: boolean;
}

export interface RevenuePromotionRuleSummary extends RevenuePromotionRuleInput {
  promo_uuid: string;
}

export interface AssociationRule {
  antecedent_uuids: string[];
  consequent_uuids: string[];
  support_ratio: number;
  confidence_ratio: number;
  lift_score: number;
  conviction_score: number;
}

export interface LoyaltyWalletSummary {
  client_uuid: string;
  points_balance: number;
  state_ratchet_counter: number;
}

export interface LoyaltyEventInput {
  client_uuid: string;
  points_delta: number;
  value_micros: number;
  invoice_uuid: string | null;
}

export interface LoyaltyEventResult {
  client_uuid: string;
  points_delta: number;
  points_balance: number;
  value_micros: number;
  journal_uuid: string | null;
}

export interface ClientSummary {
  client_id: string;
  client_code: string;
  full_name: string;
  loyalty_points_balance: number;
  credit_limit_minor_units: number | null;
  current_debt_minor_units: number | null;
  rfm_segment: RfmSegment | null;
  churn_probability: number | null;
}

export type RfmSegment =
  | "diamond_vip"
  | "loyal_regular"
  | "promising"
  | "at_risk"
  | "hibernating";

export interface ClientSearchHit {
  client_id: string;
  full_name: string;
  similarity: number;
}

export type DentalStatus =
  | "healthy"
  | "monitor"
  | "needs_treatment"
  | "missing"
  | "crown"
  | "implant";

export interface DentalChartEntry {
  tooth_number: number;
  status: DentalStatus;
  notes: string | null;
}

export interface Prescription {
  medication: string;
  dosage: string;
  frequency: string;
  started_at: string;
  ended_at: string | null;
}

export interface InsurancePolicyDetails {
  provider: string;
  policy_number: string;
  group_number: string | null;
  member_id: string;
}

export interface ClinicProfile {
  kind: "clinic";
  blood_type: string | null;
  chronic_diseases: string[];
  drug_allergies: string[];
  surgical_history: string[];
  insurance_policy_details: InsurancePolicyDetails | null;
  clinical_notes: string | null;
  dental_chart: DentalChartEntry[];
  prescriptions: Prescription[];
}

export type HairPorosity = "low" | "medium" | "high";

export interface SalonColorFormula {
  name: string;
  formula: string;
  color_hex: string;
  oxidizer: string;
  processing_minutes: number;
}

export interface SalonProfile {
  kind: "salon";
  skin_phototype: number;
  hair_porosity: HairPorosity;
  chemical_formulas: SalonColorFormula[];
  preferred_stylist_id: string | null;
  allergy_patch_test_date: string | null;
}

export type ClientTier = "retail" | "wholesale";
export type PaymentTerms = "due_on_receipt" | "net15" | "net30" | "net60";

export interface ShippingAddress {
  label: string;
  recipient: string;
  address_line_1: string;
  address_line_2: string | null;
  city: string;
  region: string | null;
  postal_code: string;
  country_code: string;
}

export interface StoreProfile {
  kind: "store";
  tax_identification_number: string | null;
  tier: ClientTier;
  preferred_payment_terms: PaymentTerms;
  shipping_addresses: ShippingAddress[];
}

export type ClientProfileInput = ClinicProfile | SalonProfile | StoreProfile;

export type ClientEventKind = "visit" | "invoice";
export type ClientEventStatus = "completed" | "voided" | "refunded";

export interface ClientEvent {
  transaction_id: string;
  event_kind: ClientEventKind;
  occurred_at_unix_seconds: number;
  status: ClientEventStatus;
  net_amount_minor_units: number;
  currency_code: string;
}

export interface NewClientInput {
  client_code: string;
  full_name: string;
  phone: string | null;
  national_id: string | null;
  email: string | null;
  gender: string | null;
  birth_date: string | null;
}

export type RfmWorkerMessage =
  | { Refreshed: { updated_clients: number } }
  | { Failed: { reason: string } };

export interface AppError {
  code: string;
  details?: unknown;
}

export type ResourceType =
  | "doctor"
  | "stylist"
  | "technician"
  | "consultation_room"
  | "surgery_room"
  | "salon_chair"
  | "medical_device"
  | "rental_item";

export interface WorkingHours {
  weekday: number;
  open_minute: number;
  close_minute: number;
}

export interface ResourceSummary {
  resource_uuid: string;
  name: string;
  resource_type: ResourceType;
  working_hours: WorkingHours[];
  hourly_cost_rate_minor_units: number;
  currency_code: string;
}

export interface StageResources {
  staff_candidates: string[];
  room_candidates: string[];
  equipment_candidates: string[];
}

export interface ServiceStage {
  stage_id: string;
  duration_ms: number;
  cleanup_buffer_ms: number;
  resources: StageResources;
}

export interface StageConstraint {
  from_stage: string;
  to_stage: string;
  min_gap_ms: number;
  max_gap_ms: number | null;
}

export interface ServiceDag {
  stages: ServiceStage[];
  constraints: StageConstraint[];
}

export interface ServiceBlueprintSummary {
  service_uuid: string;
  name: string;
  base_price_minor_units: number;
  tax_category: string;
  currency_code: string;
  dag: ServiceDag;
}

export type AppointmentStatus =
  | "booked"
  | "confirmed"
  | "arrived"
  | "in_progress"
  | "completed_pending_payment"
  | "settled"
  | "cancelled"
  | "no_show";

export interface AppointmentSegment {
  segment_uuid: string;
  stage_id: string;
  stage_index: number;
  start_epoch_ms: number;
  end_epoch_ms: number;
  cleanup_buffer_ms: number;
  assigned_staff_uuid: string | null;
  assigned_room_uuid: string | null;
  assigned_equipment_uuid: string | null;
}

export interface AppointmentSummary {
  appointment_uuid: string;
  client_uuid: string;
  service_uuid: string;
  booking_reference: string;
  status_state_machine: AppointmentStatus;
  deposit_required_minor_units: number;
  deposit_paid_minor_units: number;
  no_show_probability: number;
  start_epoch_ms: number;
  end_epoch_ms: number;
  segments: AppointmentSegment[];
}

export interface BookingRequest {
  client_uuid: string;
  service_uuid: string;
  requested_start_epoch_ms: number;
  creator_user_uuid: string;
  deposit_paid_minor_units: number;
  deposit_required_minor_units: number;
}

export interface BookedAppointment {
  appointment: AppointmentSummary;
  receipt_signature_base64: string;
  high_no_show_risk: boolean;
}

export interface SlotRecommendation {
  start_epoch_ms: number;
  end_epoch_ms: number;
  penalty_cost: number;
  assigned_resource_ids: string[];
}

export type QueueStage =
  | "waiting"
  | "called"
  | "in_service"
  | "completed"
  | "left";

export interface QueueTicket {
  ticket_number: number;
  priority_score: number;
  arrival_epoch_ms: number;
  estimated_service_duration_ms: number;
  current_stage: QueueStage;
}

export interface QueueWaitEstimate {
  ticket_number: number;
  estimated_wait_ms: number;
}

export type ProductNature =
  | "retail_good"
  | "service_consumable"
  | "dual_use"
  | "medical_controlled"
  | "kit_bundle";

export type UnitOfMeasure =
  | "piece"
  | "gram"
  | "milliliter"
  | "milligram"
  | "international_unit";

export interface UnitConversion {
  unit: UnitOfMeasure;
  to_base_factor_micros: number;
}

export interface ProductSummary {
  product_uuid: string;
  sku: string;
  gs1_gtin: string | null;
  name: string;
  item_nature: ProductNature;
  base_unit_of_measure: UnitOfMeasure;
  on_hand_qty_micros: number;
  moving_average_cost_micros: number;
}

export interface NewProductInput {
  sku: string;
  gs1_gtin: string | null;
  name: string;
  category_uuid: string | null;
  item_nature: ProductNature;
  base_unit_of_measure: UnitOfMeasure;
  conversion_matrix: UnitConversion[];
  tax_rate_micros: number;
  minimum_margin_micros: number;
}

export interface WarehouseSummary {
  warehouse_uuid: string;
  warehouse_code: string;
  name: string;
}

export interface NewWarehouseInput {
  warehouse_code: string;
  name: string;
}

export interface NewSupplierInput {
  supplier_code: string;
  name: string;
}

export interface InventoryBatchSummary {
  batch_uuid: string;
  product_uuid: string;
  warehouse_uuid: string;
  lot_number: string;
  manufacture_epoch: number | null;
  expiry_epoch: number | null;
  remaining_qty_micros: number;
  unit_acquisition_cost_micros: number;
  quarantine_status: "released" | "quarantined" | "recalled";
}

export interface ReceiveStockInput {
  product_uuid: string;
  warehouse_uuid: string;
  supplier_uuid: string | null;
  lot_number: string;
  manufacture_epoch: number | null;
  expiry_epoch: number | null;
  quantity_micros: number;
  unit_invoice_cost_micros: number;
  landed_cost_allocation_micros: number;
  reference_document_uuid: string | null;
}

export type StockMovementType =
  | "purchase_receipt"
  | "sale_deduction"
  | "service_backbar_consumption"
  | "return_in"
  | "return_out"
  | "shrinkage_adjustment"
  | "transfer";

export interface DeductStockInput {
  product_uuid: string;
  warehouse_uuid: string;
  quantity_micros: number;
  movement_type: "sale_deduction" | "return_out" | "shrinkage_adjustment";
  reference_document_uuid: string | null;
}

export interface StockMovementSummary {
  movement_uuid: string;
  sequence_id: number;
  product_uuid: string;
  batch_uuid: string;
  movement_type: StockMovementType;
  delta_qty_micros: number;
  moving_average_cost_snapshot_micros: number;
  reference_document_uuid: string | null;
  performed_by_user_uuid: string;
  timestamp_epoch_ms: number;
}

export interface NewServiceBomInput {
  service_uuid: string;
  product_uuid: string;
  standard_consumption_qty_micros: number;
  waste_tolerance_percentage_micros: number;
  is_mandatory: boolean;
}

export interface ForecastRequest {
  product_uuid: string;
  daily_demand_micros: number[];
  season_length: number;
  alpha: number;
  beta: number;
  gamma: number;
  mean_lead_time_days: number;
  lead_time_std_days: number;
  annual_demand_micros: number;
  order_cost_micros: number;
  annual_holding_cost_per_unit_micros: number;
  supplier_uuid: string | null;
}

export interface InventoryForecast {
  forecast_next_day_micros: number;
  mean_daily_demand_micros: number;
  daily_demand_std_dev_micros: number;
  safety_stock_micros: number;
  reorder_point_micros: number;
  economic_order_qty_micros: number;
  available_qty_micros: number;
  purchase_order_uuid: string | null;
}

export interface StocktakeLine {
  batch_uuid: string;
  product_uuid: string;
  sku: string;
  product_name: string;
  lot_number: string;
  base_unit_of_measure: UnitOfMeasure;
  counted_qty_micros: number | null;
}

export interface ServiceConsumptionInput {
  appointment_uuid: string;
  product_uuid: string;
  quantity_micros: number;
}

export interface AnomalyAlert {
  alert_uuid: string;
  service_uuid: string;
  staff_user_uuid: string;
  product_uuid: string;
  actual_qty_micros: number;
  median_qty_micros: number;
  median_absolute_deviation_micros: number;
  modified_z_score: number;
  latest_sequence_id: number;
  created_at_epoch_ms: number;
}

export interface ScalePortInfo {
  port_name: string;
  description: string;
}

export interface ScaleReading {
  quantity_micros: number;
  unit: "gram" | "milliliter";
  captured_at_epoch_ms: number;
}

export interface ScaleStatus {
  connected: boolean;
  latest_reading: ScaleReading | null;
  last_error: string | null;
}

export type PosInvoiceType =
  | "standard_tax"
  | "simplified_receipt"
  | "credit_note_return"
  | "debit_note"
  | "proforma_treatment_plan";

export type PosLineNature =
  | "retail_product"
  | "clinical_procedure"
  | "salon_service"
  | "prepaid_package"
  | "gift_card_issue";

export type PosTenderType =
  | "cash"
  | "emv_card"
  | "instant_transfer"
  | "loyalty_redemption"
  | "store_credit"
  | "insurance_claim"
  | "split_installment";

export interface PosRegisterSummary {
  register_id: string;
  register_name: string;
}

export interface PosProductSummary {
  product_uuid: string;
  sku: string;
  gs1_gtin: string | null;
  name: string;
  item_nature: ProductNature;
  tax_rate_micros: number;
}

export interface PosWarehouseSummary {
  warehouse_uuid: string;
  name: string;
}

export interface SellerFiscalConfig {
  seller_name: string;
  tax_registration_number: string;
  currency_code: string;
}

export interface PosSessionSummary {
  session_uuid: string;
  register_id: string;
  opened_by_user_uuid: string;
  open_epoch_ms: number;
  opening_float_micros: number;
}

export interface OpenPosSessionInput {
  register_id: string;
  opening_float_micros: number;
}

export interface DenominationCount {
  denomination_micros: number;
  quantity: number;
}

export interface PosSessionCloseResult {
  session_uuid: string;
  declared_blind_cash_micros: number;
  variance_micros: number;
}

export interface InsuranceParameters {
  deductible_remaining_micros: number;
  coinsurance_rate_micros: number;
  coverage_ceiling_micros: number;
}

export interface InsuranceAdjudication {
  insurer_receivable_micros: number;
  patient_copay_micros: number;
}

export interface PosInvoiceLineInput {
  item_nature: PosLineNature;
  reference_item_uuid: string | null;
  warehouse_uuid: string | null;
  description: string;
  primary_staff_uuid: string | null;
  assistant_staff_uuid: string | null;
  staff_split_ratio_micros: number;
  quantity_micros: number;
  unit_price_micros: number;
  line_discount_micros: number;
  tax_rate_micros: number;
  insurance: InsuranceParameters | null;
}

export interface PosPaymentInput {
  tender_type: PosTenderType;
  amount_in_base_currency_micros: number;
  cash_change_micros: number;
  foreign_currency_code: string | null;
  foreign_amount_micros: number | null;
  exchange_rate_micros: number | null;
  external_terminal_rrn: string | null;
}

export interface InstallmentPlanInput {
  period_count: number;
  periodic_rate_micros: number;
  first_due_epoch_ms: number;
  interval_days: number;
}

export interface CreatePosInvoiceRequest {
  session_uuid: string;
  invoice_type: PosInvoiceType;
  client_uuid: string | null;
  appointment_uuid: string | null;
  header_discount_micros: number;
  lines: PosInvoiceLineInput[];
  payments: PosPaymentInput[];
  installment_plan: InstallmentPlanInput | null;
}

export interface PosInvoiceLineSummary {
  line_uuid: string;
  line_index: number;
  item_nature: PosLineNature;
  reference_item_uuid: string | null;
  description: string;
  quantity_micros: number;
  unit_price_micros: number;
  line_discount_micros: number;
  allocated_header_discount_micros: number;
  tax_rate_micros: number;
  tax_amount_micros: number;
  line_net_total_micros: number;
  historical_cogs_micros: number;
}

export interface PosInvoiceCreated {
  invoice_uuid: string;
  invoice_number_formatted: string;
  invoice_type: PosInvoiceType;
  gross_subtotal_micros: number;
  total_discount_micros: number;
  net_taxable_micros: number;
  total_tax_micros: number;
  grand_total_micros: number;
  amount_paid_micros: number;
  balance_due_micros: number;
  insurer_receivable_micros: number;
  patient_copay_micros: number;
  tlv_qr_base64: string;
  line_items: PosInvoiceLineSummary[];
}

export interface ParkedCartSummary {
  cart_uuid: string;
  updated_at_epoch_ms: number;
}

export interface InstallmentScheduleLine {
  installment_number: number;
  due_epoch_ms: number;
  principal_micros: number;
  markup_fee_micros: number;
  payment_due_micros: number;
}

export interface PosPrinterTransportTcp {
  kind: "tcp";
  address: string;
}

export interface PosPrinterTransportSerial {
  kind: "serial";
  port_name: string;
  baud_rate: number;
}

export interface PosPrinterTransportUsb {
  kind: "usb";
  vendor_id: number;
  product_id: number;
  interface: number;
  endpoint_out: number;
}

export type PosPrinterTransport =
  | PosPrinterTransportTcp
  | PosPrinterTransportSerial
  | PosPrinterTransportUsb;

export interface PosPrintRequest {
  invoice_uuid: string;
  transport: PosPrinterTransport;
}

export interface PosPrintResult {
  printed: boolean;
  cash_drawer_pulse_dispatched: boolean;
}

export type InvoicePrintResult = PosPrintResult;

export type AccountClass =
  | "asset"
  | "liability"
  | "equity"
  | "revenue"
  | "cost_of_goods_sold"
  | "operating_expense"
  | "other_income_expense";
export type NormalBalance = "debit" | "credit";
export type CashFlowCategory =
  | "cash"
  | "operating"
  | "investing"
  | "financing"
  | "unclassified";

export interface AccountSummary {
  account_uuid: string;
  account_code: string;
  parent_uuid: string | null;
  name: string;
  account_class: AccountClass;
  normal_balance: NormalBalance;
  cash_flow_category: CashFlowCategory;
  nested_set_left: number;
  nested_set_right: number;
  depth_level: number;
  is_system_control_account: boolean;
  allow_manual_journals: boolean;
  cached_balance_micros: number;
}

export interface NewAccountInput {
  account_code: string;
  parent_uuid: string | null;
  name: string;
  account_class: AccountClass;
  normal_balance: NormalBalance;
  cash_flow_category: CashFlowCategory;
  is_system_control_account: boolean;
  allow_manual_journals: boolean;
}

export type CostCenterDimension =
  | "store_department"
  | "clinic_specialty_wing"
  | "salon_chair_zone"
  | "shared_overhead";

export interface CostCenterSummary {
  cost_center_uuid: string;
  code: string;
  name: string;
  domain_dimension: string;
  floor_area_sqm_micros: number;
  headcount: number;
}

export interface JournalSummary {
  journal_uuid: string;
  monotonic_entry_number: number;
  accounting_period_id: string;
  transaction_date_epoch: number;
  source_module: string;
  narration: string;
  debit_total_micros: number;
  credit_total_micros: number;
  merkle_leaf_hash: string;
  merkle_root_snapshot: string;
}

export interface FinancialSummary {
  assets_micros: number;
  liabilities_micros: number;
  equity_micros: number;
  cash_change_micros: number;
  revenue_micros: number;
  other_income_micros: number;
  cost_of_goods_sold_micros: number;
  operating_expense_micros: number;
  net_income_micros: number;
}

export interface CashFlowCategorySummary {
  category: Exclude<CashFlowCategory, "cash">;
  inflows_micros: number;
  outflows_micros: number;
  net_micros: number;
}

export interface CashFlowReport {
  period_start_epoch: number;
  period_end_epoch: number;
  opening_cash_micros: number;
  closing_cash_micros: number;
  net_income_micros: number;
  depreciation_addbacks_micros: number;
  working_capital_adjustment_micros: number;
  indirect_operating_cash_flow_micros: number;
  direct_categories: CashFlowCategorySummary[];
  direct_operating_cash_flow_micros: number;
  investing_cash_flow_micros: number;
  financing_cash_flow_micros: number;
  unclassified_cash_flow_micros: number;
  reconciliation_difference_micros: number;
}

export interface CostCenterProfitabilitySummary {
  cost_center_uuid: string;
  code: string;
  name: string;
  revenue_micros: number;
  cost_of_goods_sold_micros: number;
  operating_expense_micros: number;
  net_income_micros: number;
}

export interface ExpenseVoucherInput {
  vendor_uuid: string;
  vendor_tax_id: string | null;
  external_invoice_number: string;
  expense_category_account_uuid: string;
  cost_center_uuid: string | null;
  transaction_date_epoch: number;
  due_date_epoch: number;
  net_amount_micros: number;
  tax_amount_micros: number;
  withholding_tax_micros: number;
  payment_method: string;
  recurrence_cron_expression: string | null;
  receipt_image_bytes: number[];
}

export interface ExpenseVoucherSummary {
  expense_uuid: string;
  vendor_uuid: string;
  normalized_invoice_number: string;
  transaction_date_epoch: number;
  due_date_epoch: number;
  total_amount_micros: number;
  paid_amount_micros: number;
  status: string;
  sha3_receipt_hash: string;
}

export type DepreciationMethod =
  | "straight_line"
  | "double_declining_balance"
  | "sum_of_years_digits"
  | "units_of_production";

export interface FixedAssetInput {
  asset_tag: string;
  name: string;
  serial_number: string | null;
  assigned_resource_uuid: string | null;
  acquisition_date_epoch: number;
  acquisition_cost_micros: number;
  salvage_value_micros: number;
  useful_life_months: number;
  depreciation_method: DepreciationMethod;
  total_capacity_units: number | null;
  depreciation_expense_account_uuid: string;
  accumulated_depreciation_account_uuid: string;
  cost_center_uuid: string | null;
}

export interface FixedAssetSummary {
  asset_uuid: string;
  asset_tag: string;
  name: string;
  acquisition_cost_micros: number;
  accumulated_depreciation_micros: number;
  net_book_value_micros: number;
  useful_life_months: number;
  depreciation_method: DepreciationMethod;
  status: string;
}

export interface DepreciationResult {
  asset_uuid: string;
  period_id: string;
  units_produced: number;
  depreciation_micros: number;
  net_book_value_micros: number;
  journal_uuid: string;
}

export interface BankCandidate {
  line_uuid: string;
  amount_micros: number;
}

export interface BankSubsetMatch {
  matched_line_uuids: string[];
  matched_net_micros: number;
  difference_micros: number;
  nodes_examined: number;
}

export interface BenfordReport {
  sample_size: number;
  first_digit_counts: number[];
  chi_square: number;
  ks_distance: number;
  near_approval_threshold_count: number;
  flagged: boolean;
  insufficient_sample: boolean;
}

export interface MerkleSeal {
  accounting_period_id: string;
  root_sha3_256: string;
  signature_der_hex: string;
  journal_count: number;
}
