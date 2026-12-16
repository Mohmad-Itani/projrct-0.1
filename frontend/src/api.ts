import { invoke as tauriInvoke } from "@tauri-apps/api/core";
import type {
  BusinessMode,
  DeductStockInput,
  ForecastRequest,
  InventoryBatchSummary,
  InventoryForecast,
  AppointmentStatus,
  AppointmentSummary,
  AnomalyAlert,
  BookedAppointment,
  BookingRequest,
  ClientEvent,
  ClientProfileInput,
  ClientSearchHit,
  ClientSummary,
  LoginSession,
  NewClientInput,
  NewProductInput,
  NewServiceBomInput,
  NewSupplierInput,
  NewWarehouseInput,
  QueueStage,
  QueueTicket,
  QueueWaitEstimate,
  ProductSummary,
  ReceiveStockInput,
  ResourceSummary,
  RfmWorkerMessage,
  ScalePortInfo,
  ScaleStatus,
  ServiceConsumptionInput,
  ServiceBlueprintSummary,
  SlotRecommendation,
  StockMovementSummary,
  StocktakeLine,
  WarehouseSummary,
  CreatePosInvoiceRequest,
  DenominationCount,
  InstallmentScheduleLine,
  InvoicePrintResult,
  InsuranceAdjudication,
  OpenPosSessionInput,
  ParkedCartSummary,
  PosInvoiceCreated,
  PosProductSummary,
  PosPrinterTransport,
  PosRegisterSummary,
  PosSessionCloseResult,
  PosSessionSummary,
  PosWarehouseSummary,
  SellerFiscalConfig,
  AccountSummary,
  CashFlowReport,
  ExpenseVoucherInput,
  ExpenseVoucherSummary,
  FinancialSummary,
  FixedAssetInput,
  FixedAssetSummary,
  JournalSummary,
  BankCandidate,
  BankSubsetMatch,
  BenfordReport,
  MerkleSeal,
  CostCenterProfitabilitySummary,
  PackageBlueprintInput,
  PackageBlueprintSummary,
  PackageWalletSummary,
  PackageRedemptionInput,
  PackageRedemptionResult,
  IssueRevenueVoucherInput,
  IssuedRevenueVoucher,
  PromotionCartLine,
  PromotionCandidate,
  PromotionSolution,
  AssociationRule,
  LoyaltyWalletSummary,
  LoyaltyEventInput,
  LoyaltyEventResult,
  RevenuePromotionRuleInput,
  RevenuePromotionRuleSummary,
  ExecutiveAnalyticsSnapshot,
  CashFlowSimulationInput,
  CashFlowSimulationResult,
  ThreeWayMatchInput,
  ThreeWayMatchResult,
  ThreeWayMatchRequest,
  PersistedThreeWayMatch,
  AhpResult,
  SupplierAlternative,
  DailyRollup,
  CohortObservation,
  SurvivalPoint,
  DemandItem,
  DemandClassification,
} from "./types";

async function invoke<T>(
  command: string,
  args?: Record<string, unknown>,
): Promise<T> {
  if (typeof window !== "undefined" && "__TAURI_INTERNALS__" in window) {
    return tauriInvoke<T>(command, args);
  }

  const response = await fetch("/api/invoke", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ command, args: args ?? {} }),
  });
  if (!response.ok) {
    const error = await response.json().catch(() => null) as { error?: string } | null;
    throw new Error(error?.error ?? `Web API request failed (${response.status})`);
  }
  return await response.json() as T;
}

export const api = {
  executiveAnalytics: (sessionToken: string) =>
    invoke<ExecutiveAnalyticsSnapshot>("get_executive_analytics_snapshot", { sessionToken }),
  refreshExecutiveRollup: (sessionToken: string, rollupDateInt: number) =>
    invoke<DailyRollup>("refresh_executive_daily_rollup", { sessionToken, rollupDateInt }),
  simulateCashFlow: (sessionToken: string, input: CashFlowSimulationInput) =>
    invoke<CashFlowSimulationResult>("simulate_executive_cash_flow", { sessionToken, input }),
  evaluateThreeWayMatch: (sessionToken: string, input: ThreeWayMatchInput) =>
    invoke<ThreeWayMatchResult>("evaluate_three_way_match", { sessionToken, input }),
  createThreeWayMatch: (sessionToken: string, request: ThreeWayMatchRequest) =>
    invoke<PersistedThreeWayMatch>("create_three_way_match", { sessionToken, request }),
  rankProcurementSuppliers: (sessionToken: string, criteriaMatrix: number[][], suppliers: SupplierAlternative[]) =>
    invoke<AhpResult>("rank_procurement_suppliers", { sessionToken, criteriaMatrix, suppliers }),
  calculateClientCohortSurvival: (sessionToken: string, observations: CohortObservation[]) =>
    invoke<SurvivalPoint[]>("calculate_client_cohort_survival", { sessionToken, observations }),
  calculateMarkovClientLifetimeValue: (sessionToken: string, transitionProbabilities: number[][], stateNetMarginsMicros: number[], discountRate: number) =>
    invoke<number[]>("calculate_markov_client_lifetime_value", { sessionToken, transitionProbabilities, stateNetMarginsMicros, discountRate }),
  classifyInventoryServiceDemand: (sessionToken: string, items: DemandItem[]) =>
    invoke<DemandClassification[]>("classify_inventory_service_demand", { sessionToken, items }),
  login: (username: string, password: string) =>
    invoke<LoginSession>("login_user", { username, password }),
  bootstrapOwner: (username: string, password: string) =>
    invoke<string>("bootstrap_owner_user", { username, password }),
  logout: (sessionToken: string) =>
    invoke<void>("logout_user", { sessionToken }),
  businessMode: (sessionToken: string) =>
    invoke<BusinessMode>("get_business_mode_record", { sessionToken }),
  clients: (sessionToken: string, limit: number, offset: number) =>
    invoke<ClientSummary[]>("list_clients_page", {
      sessionToken,
      limit,
      offset,
    }),
  search: (sessionToken: string, query: string, limit = 12) =>
    invoke<ClientSearchHit[]>("search_clients", {
      sessionToken,
      query,
      threshold: 0.82,
      limit,
    }),
  client: (sessionToken: string, clientId: string) =>
    invoke<ClientSummary | null>("get_client_summary_record", {
      sessionToken,
      clientId,
    }),
  createClient: (sessionToken: string, input: NewClientInput) =>
    invoke<string>("create_client_record", { sessionToken, input }),
  profile: (sessionToken: string, clientId: string) =>
    invoke<ClientProfileInput | null>("get_client_profile_record", {
      sessionToken,
      clientId,
    }),
  saveProfile: (
    sessionToken: string,
    clientId: string,
    profile: ClientProfileInput,
  ) =>
    invoke<void>("save_client_profile_record", {
      sessionToken,
      clientId,
      profile,
    }),
  activities: (sessionToken: string, clientId: string, limit = 100) =>
    invoke<ClientEvent[]>("get_client_activity_record", {
      sessionToken,
      clientId,
      limit,
    }),
  recordActivity: (
    sessionToken: string,
    clientId: string,
    event: Omit<ClientEvent, "transaction_id">,
  ) =>
    invoke<string>("record_client_activity", {
      sessionToken,
      clientId,
      event,
    }),
  rfmMessages: (sessionToken: string) =>
    invoke<RfmWorkerMessage[]>("take_rfm_worker_messages", { sessionToken }),
  resources: (sessionToken: string) =>
    invoke<ResourceSummary[]>("list_scheduling_resources", { sessionToken }),
  services: (sessionToken: string) =>
    invoke<ServiceBlueprintSummary[]>("list_service_blueprints", { sessionToken }),
  appointments: (sessionToken: string, startEpochMs: number, endEpochMs: number) =>
    invoke<AppointmentSummary[]>("list_scheduled_appointments", {
      sessionToken,
      startEpochMs,
      endEpochMs,
    }),
  optimalSlots: (
    sessionToken: string,
    serviceUuid: string,
    windowStartMs: number,
    windowEndMs: number,
    limit = 5,
  ) =>
    invoke<SlotRecommendation[]>("find_optimal_appointment_slots", {
      sessionToken,
      serviceUuid,
      windowStartMs,
      windowEndMs,
      minimumServiceGapMs: 15 * 60_000,
      limit,
    }),
  bookAppointment: (sessionToken: string, request: BookingRequest) =>
    invoke<BookedAppointment>("book_scheduled_appointment", {
      sessionToken,
      request,
    }),
  rescheduleAppointment: (
    sessionToken: string,
    appointmentUuid: string,
    requestedStartEpochMs: number,
  ) =>
    invoke<AppointmentSummary>("reschedule_appointment", {
      sessionToken,
      appointmentUuid,
      requestedStartEpochMs,
    }),
  transitionAppointment: (
    sessionToken: string,
    appointmentUuid: string,
    nextStatus: AppointmentStatus,
    paymentAmountMinorUnits = 0,
  ) =>
    invoke<AppointmentStatus>("transition_scheduled_appointment", {
      sessionToken,
      appointmentUuid,
      nextStatus,
      paymentAmountMinorUnits,
    }),
  receiveAppointmentDeposit: (
    sessionToken: string,
    appointmentUuid: string,
    amountMinorUnits: number,
  ) =>
    invoke<number>("record_appointment_deposit", {
      sessionToken,
      appointmentUuid,
      amountMinorUnits,
    }),
  queue: (sessionToken: string) =>
    invoke<QueueTicket[]>("list_waiting_room_queue", { sessionToken }),
  enqueueWalkin: (
    sessionToken: string,
    clientUuid: string,
    estimatedServiceDurationMs: number,
    priorityScore = 0,
    serviceResourceUuid: string | null = null,
  ) =>
    invoke<number>("enqueue_walkin_client", {
      sessionToken,
      clientUuid,
      estimatedServiceDurationMs,
      priorityScore,
      serviceResourceUuid,
    }),
  setQueueStage: (
    sessionToken: string,
    ticketNumber: number,
    nextStage: QueueStage,
    serviceResourceUuid: string | null = null,
  ) =>
    invoke<void>("set_walkin_queue_stage", {
      sessionToken,
      ticketNumber,
      nextStage,
      serviceResourceUuid,
    }),
  queueWaits: (
    sessionToken: string,
    arrivalRatePerHour: number,
    serviceRatePerServerHour: number,
    serverCount: number,
  ) =>
    invoke<QueueWaitEstimate[]>("estimate_waiting_room_times", {
      sessionToken,
      arrivalRatePerHour,
      serviceRatePerServerHour,
      serverCount,
    }),
  verifyAppointmentReceipt: (
    sessionToken: string,
    appointmentUuid: string,
    clientUuid: string,
    startEpochMs: number,
    depositMinorUnits: number,
    signatureBase64: string,
  ) =>
    invoke<boolean>("verify_appointment_receipt_record", {
      sessionToken,
      appointmentUuid,
      clientUuid,
      startEpochMs,
      depositMinorUnits,
      signatureBase64,
    }),
  inventoryProducts: (sessionToken: string, limit = 500, offset = 0) =>
    invoke<ProductSummary[]>("list_inventory_products", {
      sessionToken,
      limit,
      offset,
    }),
  inventoryWarehouses: (sessionToken: string) =>
    invoke<WarehouseSummary[]>("list_inventory_warehouses", { sessionToken }),
  inventoryBatches: (
    sessionToken: string,
    productUuid: string,
    warehouseUuid: string | null = null,
  ) =>
    invoke<InventoryBatchSummary[]>("list_inventory_batches", {
      sessionToken,
      productUuid,
      warehouseUuid,
    }),
  inventoryMovements: (sessionToken: string, productUuid: string, limit = 100) =>
    invoke<StockMovementSummary[]>("list_inventory_movements", {
      sessionToken,
      productUuid,
      limit,
    }),
  createInventoryWarehouse: (sessionToken: string, input: NewWarehouseInput) =>
    invoke<string>("create_inventory_warehouse", { sessionToken, input }),
  createInventorySupplier: (sessionToken: string, input: NewSupplierInput) =>
    invoke<string>("create_inventory_supplier", { sessionToken, input }),
  createInventoryProduct: (sessionToken: string, input: NewProductInput) =>
    invoke<string>("create_inventory_product", { sessionToken, input }),
  addServiceConsumableBom: (sessionToken: string, input: NewServiceBomInput) =>
    invoke<string>("add_service_consumable_bom", { sessionToken, input }),
  receiveInventoryStock: (sessionToken: string, input: ReceiveStockInput) =>
    invoke<string>("receive_inventory_stock", { sessionToken, input }),
  deductInventoryStock: (sessionToken: string, input: DeductStockInput) =>
    invoke<string[]>("deduct_inventory_stock", { sessionToken, input }),
  recordAppointmentConsumableUsage: (
    sessionToken: string,
    input: ServiceConsumptionInput,
  ) =>
    invoke<string[]>("record_appointment_consumable_usage", {
      sessionToken,
      input,
    }),
  returnInventoryToBatch: (
    sessionToken: string,
    batchUuid: string,
    quantityMicros: number,
    referenceDocumentUuid: string | null,
  ) =>
    invoke<void>("return_inventory_to_batch", {
      sessionToken,
      batchUuid,
      quantityMicros,
      referenceDocumentUuid,
    }),
  transferInventoryBatch: (
    sessionToken: string,
    batchUuid: string,
    destinationWarehouseUuid: string,
    quantityMicros: number,
    referenceDocumentUuid: string | null,
  ) =>
    invoke<string>("transfer_inventory_batch", {
      sessionToken,
      batchUuid,
      destinationWarehouseUuid,
      quantityMicros,
      referenceDocumentUuid,
    }),
  forecastInventory: (sessionToken: string, request: ForecastRequest) =>
    invoke<InventoryForecast>("forecast_inventory_replenishment", {
      sessionToken,
      request,
    }),
  startBlindStocktake: (sessionToken: string, warehouseUuid: string) =>
    invoke<string>("start_blind_inventory_stocktake", {
      sessionToken,
      warehouseUuid,
    }),
  blindStocktakeLines: (sessionToken: string, stocktakeUuid: string) =>
    invoke<StocktakeLine[]>("list_blind_inventory_stocktake_lines", {
      sessionToken,
      stocktakeUuid,
    }),
  recordBlindStocktakeCount: (
    sessionToken: string,
    stocktakeUuid: string,
    batchUuid: string,
    countedQtyMicros: number,
  ) =>
    invoke<void>("record_blind_inventory_stocktake_count", {
      sessionToken,
      stocktakeUuid,
      batchUuid,
      countedQtyMicros,
    }),
  finalizeBlindStocktake: (sessionToken: string, stocktakeUuid: string) =>
    invoke<number>("finalize_blind_inventory_stocktake", {
      sessionToken,
      stocktakeUuid,
    }),
  scanInventoryAnomalies: (sessionToken: string) =>
    invoke<number>("scan_inventory_consumption_anomalies", { sessionToken }),
  inventoryAlerts: (sessionToken: string, limit = 100) =>
    invoke<AnomalyAlert[]>("list_inventory_forensic_alerts", {
      sessionToken,
      limit,
    }),
  scalePorts: (sessionToken: string) =>
    invoke<ScalePortInfo[]>("list_inventory_scale_ports", { sessionToken }),
  startScale: (sessionToken: string, portName: string, baudRate = 9600) =>
    invoke<void>("start_inventory_scale_reader", {
      sessionToken,
      portName,
      baudRate,
    }),
  scaleStatus: (sessionToken: string) =>
    invoke<ScaleStatus>("get_inventory_scale_status", { sessionToken }),
  stopScale: (sessionToken: string) =>
    invoke<void>("stop_inventory_scale_reader", { sessionToken }),
  posRegisters: (sessionToken: string) =>
    invoke<PosRegisterSummary[]>("list_pos_registers", { sessionToken }),
  posProducts: (sessionToken: string) =>
    invoke<PosProductSummary[]>("list_pos_products", { sessionToken }),
  posWarehouses: (sessionToken: string) =>
    invoke<PosWarehouseSummary[]>("list_pos_warehouses", { sessionToken }),
  createPosRegister: (sessionToken: string, registerName: string) =>
    invoke<string>("create_pos_register", {
      sessionToken,
      input: { register_name: registerName },
    }),
  configurePosSeller: (sessionToken: string, input: SellerFiscalConfig) =>
    invoke<void>("configure_pos_seller", { sessionToken, input }),
  openPosSession: (
    sessionToken: string,
    input: OpenPosSessionInput,
  ) => invoke<PosSessionSummary>("open_pos_session", { sessionToken, input }),
  openPosSessions: (sessionToken: string) =>
    invoke<PosSessionSummary[]>("list_open_pos_sessions", { sessionToken }),
  closePosSession: (
    sessionToken: string,
    sessionUuid: string,
    denominations: DenominationCount[],
  ) =>
    invoke<PosSessionCloseResult>("close_pos_session", {
      sessionToken,
      sessionUuid,
      denominations,
    }),
  createPosInvoice: (sessionToken: string, request: CreatePosInvoiceRequest) =>
    invoke<PosInvoiceCreated>("create_pos_invoice", { sessionToken, request }),
  parkPosCart: (
    sessionToken: string,
    sessionUuid: string,
    cart: Record<string, unknown>,
  ) =>
    invoke<string>("park_pos_cart", { sessionToken, sessionUuid, cart }),
  parkedPosCarts: (sessionToken: string, sessionUuid: string) =>
    invoke<ParkedCartSummary[]>("list_parked_pos_carts", {
      sessionToken,
      sessionUuid,
    }),
  recallPosCart: (
    sessionToken: string,
    sessionUuid: string,
    cartUuid: string,
  ) =>
    invoke<Record<string, unknown>>("recall_parked_pos_cart", {
      sessionToken,
      sessionUuid,
      cartUuid,
    }),
  discardParkedPosCart: (
    sessionToken: string,
    sessionUuid: string,
    cartUuid: string,
  ) =>
    invoke<void>("discard_parked_pos_cart", {
      sessionToken,
      sessionUuid,
      cartUuid,
    }),
  verifyPosInvoiceChain: (sessionToken: string) =>
    invoke<void>("verify_pos_invoice_chain", { sessionToken }),
  printPosInvoice: (
    sessionToken: string,
    invoiceUuid: string,
    transport: PosPrinterTransport,
  ) =>
    invoke<InvoicePrintResult>("print_pos_invoice", {
      sessionToken,
      request: { invoice_uuid: invoiceUuid, transport },
    }),
  calculatePosInsuranceCopay: (
    sessionToken: string,
    grossFeeMicros: number,
    deductibleRemainingMicros: number,
    coinsuranceRateMicros: number,
    coverageCeilingMicros: number,
  ) =>
    invoke<InsuranceAdjudication>("calculate_pos_insurance_copay", {
      sessionToken,
      grossFeeMicros,
      deductibleRemainingMicros,
      coinsuranceRateMicros,
      coverageCeilingMicros,
    }),
  calculatePosInstallments: (
    sessionToken: string,
    principalMicros: number,
    periodCount: number,
    periodicRateMicros: number,
    firstDueEpochMs: number,
    intervalDays: number,
  ) =>
    invoke<InstallmentScheduleLine[]>("calculate_pos_installments", {
      sessionToken,
      principalMicros,
      periodCount,
      periodicRateMicros,
      firstDueEpochMs,
      intervalDays,
    }),
  accountingAccounts: (sessionToken: string) =>
    invoke<AccountSummary[]>("list_accounting_accounts", { sessionToken }),
  accountingRollup: (
    sessionToken: string,
    accountUuid: string,
    periodStartEpoch: number | null,
    periodEndEpoch: number | null,
  ) =>
    invoke<number>("get_accounting_rollup", {
      sessionToken,
      accountUuid,
      periodStartEpoch,
      periodEndEpoch,
    }),
  accountingSummary: (
    sessionToken: string,
    startEpoch: number,
    endEpoch: number,
  ) =>
    invoke<FinancialSummary>("get_accounting_financial_summary", {
      sessionToken,
      startEpoch,
      endEpoch,
    }),
  accountingCashFlow: (
    sessionToken: string,
    startEpoch: number,
    endEpoch: number,
  ) =>
    invoke<CashFlowReport>("get_accounting_cash_flow_report", {
      sessionToken,
      startEpoch,
      endEpoch,
    }),
  costCenterProfitability: (
    sessionToken: string,
    startEpoch: number,
    endEpoch: number,
  ) =>
    invoke<CostCenterProfitabilitySummary[]>("get_cost_center_profitability", {
      sessionToken,
      startEpoch,
      endEpoch,
    }),
  allocateSharedCosts: (
    sessionToken: string,
    directCostsMicros: number[],
    interactionMatrixMicros: number[][],
  ) =>
    invoke<number[]>("solve_reciprocal_cost_center_allocation", {
      sessionToken,
      directCostsMicros,
      interactionMatrixMicros,
    }),
  recordArReceipt: (
    sessionToken: string,
    sourceDocumentUuid: string,
    receivableAccountUuid: string,
    bankAccountUuid: string,
    amountMicros: number,
    transactionDateEpoch: number,
  ) =>
    invoke<JournalSummary>("record_accounting_ar_receipt", {
      sessionToken,
      sourceDocumentUuid,
      receivableAccountUuid,
      bankAccountUuid,
      amountMicros,
      transactionDateEpoch,
    }),
  accountingJournals: (sessionToken: string, limit = 100) =>
    invoke<JournalSummary[]>("list_accounting_journals", { sessionToken, limit }),
  expenseVouchers: (sessionToken: string, limit = 100) =>
    invoke<ExpenseVoucherSummary[]>("list_expense_vouchers", {
      sessionToken,
      limit,
    }),
  submitExpense: (sessionToken: string, input: ExpenseVoucherInput) =>
    invoke<ExpenseVoucherSummary>("submit_expense_voucher", {
      sessionToken,
      input,
    }),
  approveExpense: (sessionToken: string, expenseUuid: string) =>
    invoke<void>("approve_expense_voucher", { sessionToken, expenseUuid }),
  postExpense: (sessionToken: string, expenseUuid: string) =>
    invoke<JournalSummary>("post_expense_voucher", { sessionToken, expenseUuid }),
  payExpense: (
    sessionToken: string,
    expenseUuid: string,
    cashAccountUuid: string,
    paymentAmountMicros: number,
    paymentEpoch: number,
  ) =>
    invoke<JournalSummary>("pay_expense_voucher", {
      sessionToken,
      expenseUuid,
      cashAccountUuid,
      paymentAmountMicros,
      paymentEpoch,
    }),
  fixedAssets: (sessionToken: string) =>
    invoke<FixedAssetSummary[]>("list_fixed_assets", { sessionToken }),
  createFixedAsset: (sessionToken: string, input: FixedAssetInput) =>
    invoke<FixedAssetSummary>("create_fixed_asset", { sessionToken, input }),
  accountingDepreciation: (
    sessionToken: string,
    accountingPeriodId: string,
    usageUnitsByAsset: Record<string, number>,
  ) =>
    invoke<unknown[]>("run_fixed_asset_depreciation", {
      sessionToken,
      accountingPeriodId,
      usageUnitsByAsset,
    }),
  sealAccountingPeriod: (sessionToken: string, accountingPeriodId: string) =>
    invoke<MerkleSeal>("seal_accounting_period", {
      sessionToken,
      accountingPeriodId,
    }),
  verifyAccountingPeriod: (sessionToken: string, accountingPeriodId: string) =>
    invoke<MerkleSeal>("verify_accounting_period", {
      sessionToken,
      accountingPeriodId,
    }),
  bankCandidates: (
    sessionToken: string,
    bankAccountUuid: string,
    startEpoch: number,
    endEpoch: number,
    limit = 40,
  ) =>
    invoke<BankCandidate[]>("list_unreconciled_bank_candidates", {
      sessionToken,
      bankAccountUuid,
      startEpoch,
      endEpoch,
      limit,
    }),
  reconcileBankSubset: (
    sessionToken: string,
    bankAccountUuid: string,
    statementReference: string,
    bankNetMicros: number,
    feeRateMicros: number,
    toleranceMicros: number,
    candidates: BankCandidate[],
  ) =>
    invoke<[string, BankSubsetMatch]>("reconcile_bank_statement_subset", {
      sessionToken,
      bankAccountUuid,
      statementReference,
      bankNetMicros,
      feeRateMicros,
      toleranceMicros,
      candidates,
    }),
  benfordReport: (sessionToken: string, approvalThresholdMicros: number) =>
    invoke<BenfordReport>("get_accounting_benford_report", {
      sessionToken,
      approvalThresholdMicros,
    }),
  revenuePackages: (sessionToken: string) =>
    invoke<PackageBlueprintSummary[]>("list_revenue_package_blueprints", { sessionToken }),
  createRevenuePackage: (sessionToken: string, input: PackageBlueprintInput) =>
    invoke<PackageBlueprintSummary>("create_revenue_package_blueprint", { sessionToken, input }),
  clientPackageWallets: (sessionToken: string, clientUuid: string) =>
    invoke<PackageWalletSummary[]>("list_client_package_wallets", { sessionToken, clientUuid }),
  revenueLoyaltyWallet: (sessionToken: string, clientUuid: string) =>
    invoke<LoyaltyWalletSummary>("get_revenue_loyalty_wallet", { sessionToken, clientUuid }),
  applyRevenueLoyaltyEvent: (sessionToken: string, input: LoyaltyEventInput) =>
    invoke<LoyaltyEventResult>("apply_revenue_loyalty_event", { sessionToken, input }),
  redeemRevenuePackage: (sessionToken: string, input: PackageRedemptionInput) =>
    invoke<PackageRedemptionResult>("redeem_revenue_package_units", { sessionToken, input }),
  issueRevenueVoucher: (sessionToken: string, input: IssueRevenueVoucherInput) =>
    invoke<IssuedRevenueVoucher>("issue_revenue_voucher", { sessionToken, input }),
  solveRevenuePromotions: (
    sessionToken: string,
    cart: PromotionCartLine[],
    candidates: PromotionCandidate[],
  ) => invoke<PromotionSolution>("solve_revenue_promotions", { sessionToken, cart, candidates }),
  revenuePromotionRules: (sessionToken: string) =>
    invoke<RevenuePromotionRuleSummary[]>("list_revenue_promotion_rules", { sessionToken }),
  createRevenuePromotionRule: (sessionToken: string, input: RevenuePromotionRuleInput) =>
    invoke<RevenuePromotionRuleSummary>("create_revenue_promotion_rule", { sessionToken, input }),
  revenueYieldPrice: (
    sessionToken: string,
    basePriceMicros: number,
    occupancyMicros: number,
    targetOccupancyMicros: number,
    gammaMicros: number,
    minimumMultiplierMicros: number,
    maximumMultiplierMicros: number,
  ) => invoke<number>("calculate_revenue_yield_price", {
    sessionToken,
    basePriceMicros,
    occupancyMicros,
    targetOccupancyMicros,
    gammaMicros,
    minimumMultiplierMicros,
    maximumMultiplierMicros,
  }),
  refreshRevenueAssociationRules: (
    sessionToken: string,
    minimumSupport: number,
    minimumConfidence: number,
  ) => invoke<AssociationRule[]>("refresh_revenue_association_rules", {
    sessionToken,
    minimumSupport,
    minimumConfidence,
  }),
  recommendRevenueItems: (sessionToken: string, antecedentUuids: string[]) =>
    invoke<AssociationRule[]>("recommend_revenue_associated_items", { sessionToken, antecedentUuids }),
};

export function sanitizeText(value: string, maxLength: number): string {
  return value
    .replace(/[\u0000-\u0008\u000B\u000C\u000E-\u001F\u007F]/g, "")
    .slice(0, maxLength);
}
