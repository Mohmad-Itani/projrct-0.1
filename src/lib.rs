#![forbid(unsafe_code)]

mod auth;
mod accounting;
mod analytics;
mod crm;
mod database;
mod error;
mod intelligence;
mod inventory;
mod license;
mod pos;
mod revenue;
mod search;
mod scheduling;
mod sync;
mod verticals;

use accounting::AccountingIntegrityWorker;

pub use auth::{
    bootstrap_owner, create_user, hash_password, has_permission, login, AuthSession, Permission,
};
pub use accounting::{
    analyze_benford, calculate_depreciation_micros, match_bank_subset,
    solve_reciprocal_cost_allocation, validate_journal_lines, AccountClass, AccountSummary,
    AccountingEngine, AccountingError, BankCandidate, BankSubsetMatch, BenfordReport,
    CashFlowCategory, CashFlowCategorySummary, CashFlowReport,
    CostCenterDimension, CostCenterProfitabilitySummary, CostCenterSummary, DepreciationMethod,
    DepreciationResult, ExpenseVoucherInput, ExpenseVoucherSummary, FinancialSummary, FixedAssetInput,
    FixedAssetSummary, JournalInput, JournalLineInput, JournalSource, JournalSummary,
    MerkleProof, MerkleSeal, MerkleSibling, NewAccount, NewCostCenter, NormalBalance,
    ACCOUNTING_SCALE,
};
pub use analytics::{
    classify_abc_xyz, compute_kaplan_meier, markov_customer_lifetime_value,
    calculate_and_store_daily_rollup, load_executive_snapshot, optimize_suppliers_ahp, run_cash_flow_simulation,
    sign_report_watermark, three_way_match, verify_report_watermark, AbcXyzClass,
    AhpResult, AnalyticsError, CashFlowSimulationInput, CashFlowSimulationResult,
    CommissionAccrualInput,
    CohortObservation, DemandClassification, DemandItem, DlpDecision, DlpEvent,
    DailyRollup, DailyRollupInput, DlpEventNature, DlpGuard, ExecutiveAnalyticsSnapshot, FanBandPoint, MatchInput, MatchResult, MonteCarloDriver,
    PersistedThreeWayMatch, ProcurementMatchStatus, ReportWatermark, SupplierAlternative,
    SurvivalPoint, ThreeWayMatchRequest,
};
pub use crm::{
    create_client, find_clients_by_email, find_clients_by_national_id, find_clients_by_phone,
    get_client_profile, get_client_summary, get_business_mode, list_client_events, list_clients,
    load_client_attachment, record_client_event, save_client_profile,
    set_business_mode, store_client_attachment, ClientAttachmentMetadata, ClientEvent, ClientEventKind,
    ClientEventStatus, ClientProfile, ClientProfileInput, ClientSummary, ClinicProfile,
    ClinicProfileInput, CrmError, DentalChartEntry, DentalStatus, EncryptedField,
    FieldCrypto, HairPorosity, InsurancePolicyDetails, NewClient, NewClientEvent,
    PaymentTerms, Prescription, SalonColorFormula, SalonProfile, SalonProfileInput,
    ShippingAddress, StoreProfile, StoreProfileInput, ClientTier,
};
pub use database::{derive_database_key, open_encrypted_database, DatabaseState};
pub use error::AppError;
pub use intelligence::{
    calculate_rfm, refresh_rfm_segments, ActivityKind, ClientActivityHistory,
    ClientRfmMetrics, CompletedActivity, IntelligenceError, RfmSegment, RfmWorker,
    RfmWorkerMessage,
};
pub use inventory::{
    calculate_reorder_metrics, holt_winters_forecast, inverse_normal_cdf, AnomalyAlert,
    DeductStock, ForecastParameters, ForecastRequest, InventoryBatchSummary, InventoryEngine,
    InventoryError, InventoryForecast, InventoryIntegrityWorker, NewProduct, NewServiceBom,
    NewStocktake, NewSupplier, NewWarehouse, ProductNature, ProductSummary, ReceiveStock,
    ReorderMetrics, ScalePortInfo, ScaleReading, ScaleStatus, StockMovementSummary,
    ServiceConsumption, StockMovementType, StocktakeLine, UnitConversion, UnitOfMeasure,
    WarehouseSummary, INVENTORY_SCALE,
};
pub use license::{
    derive_hwid, Edition, HardwareIdentifiers, LicenseError, LicensePayload, LicenseVerifier,
};
pub use pos::{
    allocate_largest_remainder, build_equal_payment_schedule, calculate_insurance_copay,
    raster_image_command, CreatePosInvoiceRequest, DenominationCount, FiscalSigner,
    InstallmentPlanInput, InstallmentScheduleLine, InsuranceAdjudication,
    InsuranceParameters, InvoiceLineNature, InvoicePrintResult, InvoiceType,
    OpenPosSessionInput, ParkedCartSummary, PosEngine, PosError, PosInvoiceCreated,
    PosInvoiceLineInput, PosInvoiceLineSummary, PosPaymentInput, PosRegisterInput,
    PosProductSummary, PosRegisterSummary, PosSessionCloseResult, PosSessionSummary,
    PosWarehouseSummary, PrintInvoiceRequest, PrinterTransport, SellerFiscalConfig, TenderType,
};
pub use revenue::{
    allocate_package_ssp, calculate_dynamic_yield_price_micros,
    early_termination_refund_micros, solve_promotion_set_packing,
    AssociationRule, IssueVoucherInput, IssuedVoucher, LoyaltyEventResult,
    LoyaltyWalletSummary, PackageBalanceSummary, PackageBlueprintInput,
    PackageBlueprintSummary, PackageDomainType, PackageItemInput, PackageItemSummary,
    PackageRedemptionInput, PackageRedemptionResult, PackageRefundResult,
    PackageWalletSummary, PromotionCandidate, PromotionCartLine, PromotionSolution,
    PromotionNature, PromotionRuleInput, PromotionRuleSummary,
    RevenueError, VoucherRedemptionResult, VoucherSummary, VoucherType,
    LoyaltyEventInput, mine_association_rules,
};
pub use search::{
    jaro_winkler, normalize_name, ClientSearchError, ClientSearchHit, ClientSearchIndex,
};
pub use scheduling::{
    calculate_queue_waits, little_law_wait_ms, verify_appointment_receipt, ActiveService,
    AppointmentEngine, AppointmentSegment, AppointmentStatus, AppointmentSummary,
    BookedAppointment, BookingRequest, NewResource, NewServiceBlueprint, NoShowFeatures,
    NoShowModel, QueueStage, QueueTicket, QueueWaitEstimate, ResourceSummary, ResourceType,
    SchedulingError, ServiceBlueprintSummary, ServiceDag, ServiceStage, SlotRecommendation,
    StageConstraint, StageResources, WorkingHours,
};
pub use sync::{HlcClock, HlcError, HlcTimestamp};
pub use verticals::{
    barycentric_point, body_surface_area_m2, cie76_delta_e,
    cockcroft_gault_crcl_ml_min, gmroi, parse_variable_measure_ean13,
    patch_test_eligible, quantity_micros_from_embedded_price, revenue_per_shelf_cm,
    validate_dental_surface_mask, valid_fdi_tooth_number, EmbeddedMeasure,
    VariableMeasureBarcode, VerticalMathError,
};

use std::path::{Path, PathBuf};
use std::{
    collections::HashMap,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex, RwLock,
    },
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

use crate::crm;

const SESSION_LIFETIME: Duration = Duration::from_secs(30 * 60);

struct ActiveSession {
    user_id: String,
    permissions_bitmask: u64,
    expires_at: Instant,
}

pub struct AppState {
    pub database: DatabaseState,
    pub(crate) field_crypto: FieldCrypto,
    search_index: RwLock<ClientSearchIndex>,
    sessions: Mutex<HashMap<String, ActiveSession>>,
    _rfm_worker: Mutex<RfmWorker>,
    rfm_messages: Mutex<std::sync::mpsc::Receiver<RfmWorkerMessage>>,
    pub(crate) inventory: InventoryEngine,
    _inventory_worker: Mutex<InventoryIntegrityWorker>,
    pos_engine: Mutex<Option<PosEngine>>,
    pos_integrity_key: Zeroizing<[u8; 32]>,
    accounting_database_key: Zeroizing<[u8; 32]>,
    dlp_guard: DlpGuard,
    accounting_engine: Mutex<Option<AccountingEngine>>,
    revenue_engine: Mutex<Option<revenue::RevenueEngine>>,
    _accounting_worker: Mutex<Option<AccountingIntegrityWorker>>,
    integrity_lockdown: Arc<AtomicBool>,
    license_verifier: LicenseVerifier,
    license_path: PathBuf,
    hwid: [u8; 64],
    edition: Edition,
}

impl AppState {
    pub fn initialize(
        license_verifier: LicenseVerifier,
        license_path: impl AsRef<Path>,
        identifiers: &HardwareIdentifiers,
        database_path: impl AsRef<Path>,
        master_password: &[u8],
        database_salt: &[u8; 16],
    ) -> Result<Self, AppError> {
        let hwid = derive_hwid(identifiers);
        let license = license_verifier
            .verify_file(license_path.as_ref(), &hwid)
            .map_err(|_| AppError::LicenseRejected)?;
        let edition = license.edition;

        let database_key = derive_database_key(master_password, &hwid, database_salt)?;
        let pos_integrity_key = pos::derive_pos_integrity_key(&database_key)
            .map_err(pos::app_error)?;
        let field_crypto = FieldCrypto::from_database_key(&database_key)
            .map_err(crate::crm::app_error)?;
        let dlp_key = *blake3::keyed_hash(&*database_key, b"Wabi DLP audit key v1").as_bytes();
        let dlp_guard = DlpGuard::new(dlp_key);
        let database = crate::database::open_encrypted_database_with_key(
            database_path,
            &database_key,
        )?;
        analytics::load_canary_clients(&database, &dlp_guard).map_err(|error| {
            if matches!(&error, AnalyticsError::Integrity) {
                AppError::IntegrityViolation
            } else {
                analytics::app_error(error)
            }
        })?;
        let business_mode = match edition {
            Edition::Store => "retail",
            Edition::Clinic => "clinic",
            Edition::Salon => "salon",
        };
        crm::set_business_mode(&database, business_mode).map_err(crm::app_error)?;
        let client_names = crm::client_names(&database).map_err(crm::app_error)?;
        let search_index = ClientSearchIndex::from_clients(client_names)
            .map_err(|_| AppError::Internal)?;
        let (rfm_worker, rfm_messages) = RfmWorker::start(
            database.clone(),
            Duration::from_secs(60 * 60),
            30.0,
        )
        .map_err(crate::intelligence::app_error)?;
        let integrity_lockdown = Arc::new(AtomicBool::new(false));
        let inventory = InventoryEngine::new(
            database.clone(),
            &database_key,
            Arc::clone(&integrity_lockdown),
        )
        .map_err(crate::inventory::app_error)?;
        let inventory_worker = inventory
            .start_integrity_worker(Duration::from_secs(30))
            .map_err(crate::inventory::app_error)?;

        Ok(Self {
            database,
            field_crypto,
            search_index: RwLock::new(search_index),
            sessions: Mutex::new(HashMap::new()),
            _rfm_worker: Mutex::new(rfm_worker),
            rfm_messages: Mutex::new(rfm_messages),
            inventory,
            _inventory_worker: Mutex::new(inventory_worker),
            pos_engine: Mutex::new(None),
            pos_integrity_key,
            accounting_database_key: Zeroizing::new(*database_key),
            dlp_guard,
            accounting_engine: Mutex::new(None),
            revenue_engine: Mutex::new(None),
            _accounting_worker: Mutex::new(None),
            integrity_lockdown,
            license_verifier,
            license_path: license_path.as_ref().to_path_buf(),
            hwid,
            edition,
        })
    }

    fn require_license(&self) -> Result<(), AppError> {
        if self.integrity_lockdown.load(Ordering::Acquire) {
            return Err(AppError::IntegrityViolation);
        }
        let license = self.license_verifier
            .verify_file(&self.license_path, &self.hwid)
            .map_err(|_| AppError::LicenseRejected)?;
        if license.edition != self.edition {
            return Err(AppError::LicenseRejected);
        }
        Ok(())
    }

    pub fn configure_pos_fiscal_signer(
        &mut self,
        signer: Arc<dyn FiscalSigner>,
    ) -> Result<(), AppError> {
        let accounting_engine = AccountingEngine::new(
            self.database.clone(),
            &self.accounting_database_key,
            Arc::clone(&signer),
            Arc::clone(&self.integrity_lockdown),
        )
        .map_err(accounting::app_error)?;
        let accounting_worker = accounting_engine
            .start_integrity_worker(Duration::from_secs(30))
            .map_err(accounting::app_error)?;
        let revenue_engine = revenue::RevenueEngine::new(
            self.database.clone(),
            &self.accounting_database_key,
            accounting_engine.clone(),
        )
        .map_err(revenue::app_error)?;
        let engine = PosEngine::new(
            self.database.clone(),
            self.inventory.clone(),
            Zeroizing::new(*self.pos_integrity_key),
            signer,
        )
        .map_err(pos::app_error)?;
        let mut current = self.pos_engine.lock().map_err(|_| AppError::Internal)?;
        *current = Some(engine);
        *self
            .accounting_engine
            .lock()
            .map_err(|_| AppError::Internal)? = Some(accounting_engine);
        *self
            .revenue_engine
            .lock()
            .map_err(|_| AppError::Internal)? = Some(revenue_engine);
        *self
            ._accounting_worker
            .lock()
            .map_err(|_| AppError::Internal)? = Some(accounting_worker);
        Ok(())
    }

    fn get_accounting_engine(&self) -> Result<AccountingEngine, AppError> {
        self.accounting_engine
            .lock()
            .map_err(|_| AppError::Internal)?
            .as_ref()
            .cloned()
            .ok_or(AppError::PosFiscalKeyUnavailable)
    }

    fn get_revenue_engine(&self) -> Result<revenue::RevenueEngine, AppError> {
        self.revenue_engine
            .lock()
            .map_err(|_| AppError::Internal)?
            .as_ref()
            .cloned()
            .ok_or(AppError::PosFiscalKeyUnavailable)
    }

    fn map_revenue_error(&self, error: RevenueError) -> AppError {
        if matches!(&error, RevenueError::Integrity) {
            self.integrity_lockdown.store(true, Ordering::Release);
        }
        revenue::app_error(error)
    }

    fn map_accounting_error(&self, error: AccountingError) -> AppError {
        if matches!(&error, AccountingError::Integrity) {
            self.integrity_lockdown.store(true, Ordering::Release);
        }
        accounting::app_error(error)
    }

    fn get_pos_engine(&self) -> Result<PosEngine, AppError> {
        self.pos_engine
            .lock()
            .map_err(|_| AppError::Internal)?
            .as_ref()
            .cloned()
            .ok_or(AppError::PosFiscalKeyUnavailable)
    }

    fn map_pos_error(&self, error: PosError) -> AppError {
        if matches!(&error, PosError::IntegrityViolation) {
            self.integrity_lockdown.store(true, Ordering::Release);
        }
        pos::app_error(error)
    }

    pub(crate) fn session_has_permission(
        &self,
        session_token: &str,
        permission: Permission,
    ) -> Result<bool, AppError> {
        self.require_license()?;
        let mut sessions = self.sessions.lock().map_err(|_| AppError::Internal)?;
        let now = Instant::now();
        sessions.retain(|_, session| session.expires_at > now);
        let session = sessions
            .get_mut(session_token)
            .ok_or(AppError::InvalidCredentials)?;
        let allowed = has_permission(session.permissions_bitmask, permission.mask());
        session.expires_at = now + SESSION_LIFETIME;
        Ok(allowed)
    }

    pub(crate) fn require_permission(
        &self,
        session_token: &str,
        permission: Permission,
    ) -> Result<(), AppError> {
        if self.session_has_permission(session_token, permission)? {
            Ok(())
        } else {
            Err(AppError::Forbidden)
        }
    }

    fn current_session_user(&self, session_token: &str) -> Result<(String, bool), AppError> {
        let mut sessions = self.sessions.lock().map_err(|_| AppError::Internal)?;
        let now = Instant::now();
        sessions.retain(|_, session| session.expires_at > now);
        let session = sessions.get_mut(session_token).ok_or(AppError::InvalidCredentials)?;
        session.expires_at = now + SESSION_LIFETIME;
        Ok((session.user_id.clone(), session.permissions_bitmask == u64::MAX))
    }

    fn enforce_client_access(&self, session_token: &str, client_id: &str) -> Result<(), AppError> {
        let (user_id, _) = self.current_session_user(session_token)?;
        let decision = self.dlp_guard.check_client_access(client_id).map_err(analytics::app_error)?;
        if decision != DlpDecision::BlockedCanary {
            return Ok(());
        }
        let event = self.dlp_guard.create_event(
            &user_id,
            DlpEventNature::CanaryHoneytokenTriggered,
            1_000_000,
            client_id.as_bytes(),
            epoch_millis()?,
        ).map_err(analytics::app_error)?;
        analytics::persist_dlp_event(&self.database, &event).map_err(analytics::app_error)?;
        self.database.connection.lock().map_err(|_| AppError::DatabaseUnavailable)?
            .execute("UPDATE wabi_users SET is_active = 0 WHERE user_id = ?1", [&user_id])?;
        self.sessions.lock().map_err(|_| AppError::Internal)?
            .retain(|_, session| session.user_id != user_id);
        Err(AppError::Forbidden)
    }

    fn check_phone_decryption_rate(
        &self,
        session_token: &str,
        phone_number: &str,
    ) -> Result<(), AppError> {
        let (user_id, owner_session) = self.current_session_user(session_token)?;
        let decision = self.dlp_guard.check_phone_decryption(
            &user_id,
            phone_number,
            owner_session,
            Instant::now(),
        ).map_err(analytics::app_error)?;
        if decision == DlpDecision::BlockedRateLimit {
            let event = self.dlp_guard.create_event(
                &user_id,
                DlpEventNature::BulkPiiDecryptionSpike,
                900_000,
                phone_number.as_bytes(),
                epoch_millis()?,
            ).map_err(analytics::app_error)?;
            analytics::persist_dlp_event(&self.database, &event).map_err(analytics::app_error)?;
            return Err(AppError::Forbidden);
        }
        Ok(())
    }
}

fn epoch_millis() -> Result<i64, AppError> {
    let value = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|_| AppError::Internal)?
        .as_millis();
    i64::try_from(value).map_err(|_| AppError::Internal)
}

#[tauri::command]
pub fn login_user(
    state: tauri::State<'_, AppState>,
    username: String,
    password: String,
) -> Result<AuthSession, AppError> {
    state.require_license()?;
    let password = Zeroizing::new(password);
    let session = login(&state.database, &username, password.as_bytes())?;
    state
        .sessions
        .lock()
        .map_err(|_| AppError::Internal)?
        .insert(
            session.session_token.clone(),
            ActiveSession {
                user_id: session.user_id.clone(),
                permissions_bitmask: session.permissions_bitmask,
                expires_at: Instant::now() + SESSION_LIFETIME,
            },
        );
    Ok(session)
}

#[tauri::command]
pub fn bootstrap_owner_user(
    state: tauri::State<'_, AppState>,
    username: String,
    password: String,
) -> Result<String, AppError> {
    state.require_license()?;
    let password = Zeroizing::new(password);
    bootstrap_owner(&state.database, &username, password.as_bytes())
}

#[tauri::command]
pub fn logout_user(
    state: tauri::State<'_, AppState>,
    session_token: String,
) -> Result<(), AppError> {
    state.require_license()?;
    state
        .sessions
        .lock()
        .map_err(|_| AppError::Internal)?
        .remove(&session_token);
    Ok(())
}

#[tauri::command]
pub fn list_clients_page(
    state: tauri::State<'_, AppState>,
    session_token: String,
    limit: u32,
    offset: u32,
) -> Result<Vec<ClientSummary>, AppError> {
    state.require_permission(&session_token, Permission::ViewClients)?;
    let mut clients =
        crm::list_clients(&state.database, limit, offset).map_err(crm::app_error)?;
    enforce_client_batch(&state, &session_token, &clients)?;
    if !state.session_has_permission(&session_token, Permission::ViewFinance)? {
        redact_financial_fields(&mut clients);
    }
    Ok(clients)
}

#[tauri::command]
pub fn get_business_mode_record(
    state: tauri::State<'_, AppState>,
    session_token: String,
) -> Result<String, AppError> {
    state.require_permission(&session_token, Permission::ViewClients)?;
    crm::get_business_mode(&state.database).map_err(crm::app_error)
}

#[tauri::command]
pub fn get_client_summary_record(
    state: tauri::State<'_, AppState>,
    session_token: String,
    client_id: String,
) -> Result<Option<ClientSummary>, AppError> {
    state.require_permission(&session_token, Permission::ViewClients)?;
    let mut client = crm::get_client_summary(&state.database, &client_id)
        .map_err(crm::app_error)?;
    state.enforce_client_access(&session_token, &client_id)?;
    if !state.session_has_permission(&session_token, Permission::ViewFinance)? {
        if let Some(client) = client.as_mut() {
            redact_financial_fields(std::slice::from_mut(client));
        }
    }
    Ok(client)
}

fn redact_financial_fields(clients: &mut [ClientSummary]) {
    for client in clients {
        client.credit_limit_minor_units = None;
        client.current_debt_minor_units = None;
    }
}

fn enforce_client_batch(
    state: &AppState,
    session_token: &str,
    clients: &[ClientSummary],
) -> Result<(), AppError> {
    for client in clients {
        state.enforce_client_access(session_token, &client.client_id)?;
    }
    Ok(())
}

#[tauri::command]
pub fn find_clients_by_phone_record(
    state: tauri::State<'_, AppState>,
    session_token: String,
    phone: String,
) -> Result<Vec<ClientSummary>, AppError> {
    state.require_permission(&session_token, Permission::ViewClients)?;
    state.check_phone_decryption_rate(&session_token, &phone)?;
    let mut clients = crm::find_clients_by_phone(&state.database, &state.field_crypto, &phone)
        .map_err(crm::app_error)?;
    enforce_client_batch(&state, &session_token, &clients)?;
    if !state.session_has_permission(&session_token, Permission::ViewFinance)? {
        redact_financial_fields(&mut clients);
    }
    Ok(clients)
}

#[tauri::command]
pub fn find_clients_by_national_id_record(
    state: tauri::State<'_, AppState>,
    session_token: String,
    national_id: String,
) -> Result<Vec<ClientSummary>, AppError> {
    state.require_permission(&session_token, Permission::ViewClients)?;
    let mut clients =
        crm::find_clients_by_national_id(&state.database, &state.field_crypto, &national_id)
            .map_err(crm::app_error)?;
    enforce_client_batch(&state, &session_token, &clients)?;
    if !state.session_has_permission(&session_token, Permission::ViewFinance)? {
        redact_financial_fields(&mut clients);
    }
    Ok(clients)
}

#[tauri::command]
pub fn find_clients_by_email_record(
    state: tauri::State<'_, AppState>,
    session_token: String,
    email: String,
) -> Result<Vec<ClientSummary>, AppError> {
    state.require_permission(&session_token, Permission::ViewClients)?;
    let mut clients = crm::find_clients_by_email(&state.database, &state.field_crypto, &email)
        .map_err(crm::app_error)?;
    enforce_client_batch(&state, &session_token, &clients)?;
    if !state.session_has_permission(&session_token, Permission::ViewFinance)? {
        redact_financial_fields(&mut clients);
    }
    Ok(clients)
}

#[tauri::command]
pub fn search_clients(
    state: tauri::State<'_, AppState>,
    session_token: String,
    query: String,
    threshold: f64,
    limit: usize,
) -> Result<Vec<ClientSearchHit>, AppError> {
    state.require_permission(&session_token, Permission::ViewClients)?;
    let index = state
        .search_index
        .read()
        .map_err(|_| AppError::Internal)?;
    let hits = index.search(&query, threshold, limit);
    for hit in &hits {
        state.enforce_client_access(&session_token, &hit.client_id)?;
    }
    Ok(hits)
}

#[tauri::command]
pub fn take_rfm_worker_messages(
    state: tauri::State<'_, AppState>,
    session_token: String,
) -> Result<Vec<RfmWorkerMessage>, AppError> {
    state.require_permission(&session_token, Permission::ViewClients)?;
    let receiver = state
        .rfm_messages
        .lock()
        .map_err(|_| AppError::Internal)?;
    Ok(receiver.try_iter().collect())
}

#[tauri::command]
pub fn get_client_activity_record(
    state: tauri::State<'_, AppState>,
    session_token: String,
    client_id: String,
    limit: u32,
) -> Result<Vec<ClientEvent>, AppError> {
    state.require_license()?;
    let profile_kind = crm::get_client_profile_kind(&state.database, &client_id)
        .map_err(crm::app_error)?;
    let mode = match profile_kind.as_deref() {
        Some(kind) => kind.to_owned(),
        None => crm::get_business_mode(&state.database).map_err(crm::app_error)?,
    };
    let permission = match mode.as_str() {
        "clinic" => Permission::ViewClinicalRecords,
        "salon" => Permission::ViewSalonProfiles,
        "store" => Permission::ViewStoreProfiles,
        _ => return Err(AppError::Internal),
    };
    state.require_permission(&session_token, permission)?;
    state.enforce_client_access(&session_token, &client_id)?;
    crm::list_client_events(&state.database, &client_id, limit).map_err(crm::app_error)
}

#[tauri::command]
pub fn record_client_activity(
    state: tauri::State<'_, AppState>,
    session_token: String,
    client_id: String,
    event: NewClientEvent,
) -> Result<String, AppError> {
    state.require_license()?;
    let mode = crm::get_business_mode(&state.database).map_err(crm::app_error)?;
    let permission = match mode.as_str() {
        "clinic" => Permission::ManageClinicalRecords,
        "salon" => Permission::ManageSalonProfiles,
        "store" => Permission::ManageStoreProfiles,
        _ => return Err(AppError::Internal),
    };
    state.require_permission(&session_token, permission)?;
    crm::record_client_event(&state.database, &client_id, event).map_err(crm::app_error)
}

#[tauri::command]
pub fn create_client_record(
    state: tauri::State<'_, AppState>,
    session_token: String,
    input: crm::NewClient,
) -> Result<String, AppError> {
    state.require_permission(&session_token, Permission::ManageClients)?;
    let full_name = input.full_name.clone();
    let client_id = crm::create_client(&state.database, &state.field_crypto, input)
        .map_err(crm::app_error)?;
    state
        .search_index
        .write()
        .map_err(|_| AppError::Internal)?
        .insert(&client_id, full_name)
        .map_err(|_| AppError::Internal)?;
    Ok(client_id)
}

#[tauri::command]
pub fn save_client_profile_record(
    state: tauri::State<'_, AppState>,
    session_token: String,
    client_id: String,
    profile: ClientProfileInput,
) -> Result<(), AppError> {
    let (profile_kind, permission) = match &profile {
        ClientProfileInput::Clinic(_) => ("clinic", Permission::ManageClinicalRecords),
        ClientProfileInput::Salon(_) => ("salon", Permission::ManageSalonProfiles),
        ClientProfileInput::Store(_) => ("store", Permission::ManageStoreProfiles),
    };
    state.require_permission(&session_token, permission)?;
    let existing_kind = crm::get_client_profile_kind(&state.database, &client_id)
        .map_err(crm::app_error)?;
    if existing_kind
        .as_deref()
        .is_some_and(|existing| existing != profile_kind)
    {
        return Err(AppError::Forbidden);
    }
    let business_mode = crm::get_business_mode(&state.database).map_err(crm::app_error)?;
    if business_mode != profile_kind {
        return Err(AppError::Forbidden);
    }
    let encrypted = profile
        .encrypt(&state.field_crypto, &client_id)
        .map_err(crm::app_error)?;
    crm::save_client_profile(&state.database, &client_id, &encrypted)
        .map_err(crm::app_error)
}

#[tauri::command]
pub fn get_client_profile_record(
    state: tauri::State<'_, AppState>,
    session_token: String,
    client_id: String,
) -> Result<Option<ClientProfileInput>, AppError> {
    state.require_license()?;
    let profile_kind = crm::get_client_profile_kind(&state.database, &client_id)
        .map_err(crm::app_error)?;
    let permission = match profile_kind.as_deref() {
        Some("clinic") => Permission::ViewClinicalRecords,
        Some("salon") => Permission::ViewSalonProfiles,
        Some("store") => Permission::ViewStoreProfiles,
        None => Permission::ViewClients,
        Some(_) => return Err(AppError::Internal),
    };
    state.require_permission(&session_token, permission)?;
    state.enforce_client_access(&session_token, &client_id)?;
    crm::get_client_profile(
        &state.database,
        &state.field_crypto,
        &client_id,
        profile_kind.as_deref(),
    )
    .map_err(crm::app_error)
}

#[tauri::command]
pub fn register_dlp_canary(
    state: tauri::State<'_, AppState>,
    session_token: String,
) -> Result<String, AppError> {
    state.require_permission(&session_token, Permission::ManageClients)?;
    let (_, owner_session) = state.current_session_user(&session_token)?;
    if !owner_session {
        return Err(AppError::Forbidden);
    }
    let (client_id, display_name) = analytics::create_canary_client(
        &state.database,
        &state.dlp_guard,
        epoch_millis()?,
    ).map_err(analytics::app_error)?;
    state.search_index.write().map_err(|_| AppError::Internal)?
        .insert(&client_id, display_name).map_err(|_| AppError::Internal)?;
    Ok(client_id)
}

#[tauri::command]
pub fn create_scheduling_resource(
    app: tauri::State<'_, AppState>,
    scheduler: tauri::State<'_, AppointmentEngine>,
    session_token: String,
    input: NewResource,
) -> Result<String, AppError> {
    app.require_permission(&session_token, Permission::ManageAppointments)?;
    scheduler
        .create_resource(input)
        .map_err(scheduling::app_error)
}

#[tauri::command]
pub fn create_service_blueprint(
    app: tauri::State<'_, AppState>,
    scheduler: tauri::State<'_, AppointmentEngine>,
    session_token: String,
    input: NewServiceBlueprint,
) -> Result<String, AppError> {
    app.require_permission(&session_token, Permission::ManageAppointments)?;
    scheduler
        .create_service_blueprint(input)
        .map_err(scheduling::app_error)
}

#[tauri::command]
pub fn list_scheduling_resources(
    app: tauri::State<'_, AppState>,
    scheduler: tauri::State<'_, AppointmentEngine>,
    session_token: String,
) -> Result<Vec<ResourceSummary>, AppError> {
    app.require_permission(&session_token, Permission::ViewAppointments)?;
    scheduler.list_resources().map_err(scheduling::app_error)
}

#[tauri::command]
pub fn list_service_blueprints(
    app: tauri::State<'_, AppState>,
    scheduler: tauri::State<'_, AppointmentEngine>,
    session_token: String,
) -> Result<Vec<ServiceBlueprintSummary>, AppError> {
    app.require_permission(&session_token, Permission::ViewAppointments)?;
    scheduler
        .list_service_blueprints()
        .map_err(scheduling::app_error)
}

#[tauri::command]
pub fn find_optimal_appointment_slots(
    app: tauri::State<'_, AppState>,
    scheduler: tauri::State<'_, AppointmentEngine>,
    session_token: String,
    service_uuid: String,
    window_start_ms: i64,
    window_end_ms: i64,
    minimum_service_gap_ms: i64,
    limit: usize,
) -> Result<Vec<SlotRecommendation>, AppError> {
    app.require_permission(&session_token, Permission::ViewAppointments)?;
    scheduler
        .find_optimal_slots(
            &service_uuid,
            window_start_ms,
            window_end_ms,
            minimum_service_gap_ms,
            limit,
        )
        .map_err(scheduling::app_error)
}

#[tauri::command]
pub fn book_scheduled_appointment(
    app: tauri::State<'_, AppState>,
    scheduler: tauri::State<'_, AppointmentEngine>,
    session_token: String,
    request: BookingRequest,
) -> Result<BookedAppointment, AppError> {
    app.require_permission(&session_token, Permission::ManageAppointments)?;
    if request.creator_user_uuid != current_session_user_id(&app, &session_token)? {
        return Err(AppError::Forbidden);
    }
    scheduler
        .book_appointment(request, NoShowModel::default())
        .map_err(scheduling::app_error)
}

#[tauri::command]
pub fn list_scheduled_appointments(
    app: tauri::State<'_, AppState>,
    scheduler: tauri::State<'_, AppointmentEngine>,
    session_token: String,
    start_epoch_ms: i64,
    end_epoch_ms: i64,
) -> Result<Vec<AppointmentSummary>, AppError> {
    app.require_permission(&session_token, Permission::ViewAppointments)?;
    scheduler
        .list_appointments(start_epoch_ms, end_epoch_ms)
        .map_err(scheduling::app_error)
}

#[tauri::command]
pub fn transition_scheduled_appointment(
    app: tauri::State<'_, AppState>,
    scheduler: tauri::State<'_, AppointmentEngine>,
    session_token: String,
    appointment_uuid: String,
    next_status: AppointmentStatus,
    payment_amount_minor_units: i64,
) -> Result<AppointmentStatus, AppError> {
    app.require_permission(&session_token, Permission::ManageAppointments)?;
    let actor_user_uuid = current_session_user_id(&app, &session_token)?;
    scheduler
        .transition_appointment(
            &appointment_uuid,
            next_status,
            &actor_user_uuid,
            payment_amount_minor_units,
            &app.inventory,
        )
        .map_err(scheduling::app_error)
}

#[tauri::command]
pub fn record_appointment_deposit(
    app: tauri::State<'_, AppState>,
    scheduler: tauri::State<'_, AppointmentEngine>,
    session_token: String,
    appointment_uuid: String,
    amount_minor_units: i64,
) -> Result<i64, AppError> {
    app.require_permission(&session_token, Permission::ManageAppointments)?;
    let actor_user_uuid = current_session_user_id(&app, &session_token)?;
    scheduler
        .receive_deposit(&appointment_uuid, &actor_user_uuid, amount_minor_units)
        .map_err(scheduling::app_error)
}

#[tauri::command]
pub fn reschedule_appointment(
    app: tauri::State<'_, AppState>,
    scheduler: tauri::State<'_, AppointmentEngine>,
    session_token: String,
    appointment_uuid: String,
    requested_start_epoch_ms: i64,
) -> Result<AppointmentSummary, AppError> {
    app.require_permission(&session_token, Permission::ManageAppointments)?;
    let actor_user_uuid = current_session_user_id(&app, &session_token)?;
    scheduler
        .reschedule_appointment(
            &appointment_uuid,
            requested_start_epoch_ms,
            &actor_user_uuid,
        )
        .map_err(scheduling::app_error)
}

#[tauri::command]
pub fn enqueue_walkin_client(
    app: tauri::State<'_, AppState>,
    scheduler: tauri::State<'_, AppointmentEngine>,
    session_token: String,
    client_uuid: String,
    estimated_service_duration_ms: i64,
    priority_score: f64,
    service_resource_uuid: Option<String>,
) -> Result<i64, AppError> {
    app.require_permission(&session_token, Permission::ManageAppointments)?;
    scheduler
        .enqueue_walkin(
            &client_uuid,
            estimated_service_duration_ms,
            priority_score,
            service_resource_uuid.as_deref(),
        )
        .map_err(scheduling::app_error)
}

#[tauri::command]
pub fn list_waiting_room_queue(
    app: tauri::State<'_, AppState>,
    scheduler: tauri::State<'_, AppointmentEngine>,
    session_token: String,
) -> Result<Vec<QueueTicket>, AppError> {
    app.require_permission(&session_token, Permission::ViewAppointments)?;
    scheduler
        .list_walkin_queue()
        .map_err(scheduling::app_error)
}

#[tauri::command]
pub fn set_walkin_queue_stage(
    app: tauri::State<'_, AppState>,
    scheduler: tauri::State<'_, AppointmentEngine>,
    session_token: String,
    ticket_number: i64,
    next_stage: QueueStage,
    service_resource_uuid: Option<String>,
) -> Result<(), AppError> {
    app.require_permission(&session_token, Permission::ManageAppointments)?;
    scheduler
        .update_queue_stage(
            ticket_number,
            next_stage,
            service_resource_uuid.as_deref(),
        )
        .map_err(scheduling::app_error)
}

#[tauri::command]
pub fn estimate_waiting_room_times(
    app: tauri::State<'_, AppState>,
    scheduler: tauri::State<'_, AppointmentEngine>,
    session_token: String,
    arrival_rate_per_hour: f64,
    service_rate_per_server_hour: f64,
    server_count: usize,
) -> Result<Vec<QueueWaitEstimate>, AppError> {
    app.require_permission(&session_token, Permission::ViewAppointments)?;
    scheduler
        .queue_wait_estimates(
            arrival_rate_per_hour,
            service_rate_per_server_hour,
            server_count,
            &[],
            chrono::Utc::now().timestamp_millis(),
        )
        .map_err(scheduling::app_error)
}

#[tauri::command]
pub fn verify_appointment_receipt_record(
    app: tauri::State<'_, AppState>,
    scheduler: tauri::State<'_, AppointmentEngine>,
    session_token: String,
    appointment_uuid: String,
    client_uuid: String,
    start_epoch_ms: i64,
    deposit_minor_units: i64,
    signature_base64: String,
) -> Result<bool, AppError> {
    app.require_permission(&session_token, Permission::ViewAppointments)?;
    match verify_appointment_receipt(
        &scheduler.verifying_key_bytes(),
        &appointment_uuid,
        &client_uuid,
        start_epoch_ms,
        deposit_minor_units,
        &signature_base64,
    ) {
        Ok(()) => Ok(true),
        Err(SchedulingError::InvalidSignature) => Ok(false),
        Err(error) => Err(scheduling::app_error(error)),
    }
}

#[tauri::command]
pub fn create_inventory_warehouse(
    app: tauri::State<'_, AppState>,
    session_token: String,
    input: NewWarehouse,
) -> Result<String, AppError> {
    app.require_permission(&session_token, Permission::ManageInventory)?;
    app.inventory
        .create_warehouse(input)
        .map_err(inventory::app_error)
}

#[tauri::command]
pub fn create_inventory_supplier(
    app: tauri::State<'_, AppState>,
    session_token: String,
    input: NewSupplier,
) -> Result<String, AppError> {
    app.require_permission(&session_token, Permission::ManageInventory)?;
    app.inventory
        .create_supplier(input)
        .map_err(inventory::app_error)
}

#[tauri::command]
pub fn list_inventory_warehouses(
    app: tauri::State<'_, AppState>,
    session_token: String,
) -> Result<Vec<WarehouseSummary>, AppError> {
    app.require_permission(&session_token, Permission::ViewInventory)?;
    app.inventory
        .list_warehouses()
        .map_err(inventory::app_error)
}

#[tauri::command]
pub fn create_inventory_product(
    app: tauri::State<'_, AppState>,
    session_token: String,
    input: NewProduct,
) -> Result<String, AppError> {
    app.require_permission(&session_token, Permission::ManageInventory)?;
    app.inventory
        .create_product(input)
        .map_err(inventory::app_error)
}

#[tauri::command]
pub fn list_inventory_products(
    app: tauri::State<'_, AppState>,
    session_token: String,
    limit: u32,
    offset: u32,
) -> Result<Vec<ProductSummary>, AppError> {
    app.require_permission(&session_token, Permission::ViewInventory)?;
    app.inventory
        .list_products(limit, offset)
        .map_err(inventory::app_error)
}

#[tauri::command]
pub fn add_service_consumable_bom(
    app: tauri::State<'_, AppState>,
    session_token: String,
    input: NewServiceBom,
) -> Result<String, AppError> {
    app.require_permission(&session_token, Permission::ManageInventory)?;
    app.inventory
        .add_service_bom(input)
        .map_err(inventory::app_error)
}

#[tauri::command]
pub fn receive_inventory_stock(
    app: tauri::State<'_, AppState>,
    session_token: String,
    mut input: ReceiveStock,
) -> Result<String, AppError> {
    app.require_permission(&session_token, Permission::ManageInventory)?;
    input.performed_by_user_uuid = current_session_user_id(&app, &session_token)?;
    app.inventory
        .receive_stock(input)
        .map_err(inventory::app_error)
}

#[tauri::command]
pub fn deduct_inventory_stock(
    app: tauri::State<'_, AppState>,
    session_token: String,
    mut input: DeductStock,
) -> Result<Vec<String>, AppError> {
    app.require_permission(&session_token, Permission::ManageInventory)?;
    input.performed_by_user_uuid = current_session_user_id(&app, &session_token)?;
    app.inventory
        .deduct_stock(input)
        .map_err(inventory::app_error)
}

#[tauri::command]
pub fn record_appointment_consumable_usage(
    app: tauri::State<'_, AppState>,
    session_token: String,
    input: ServiceConsumption,
) -> Result<Vec<String>, AppError> {
    app.require_permission(&session_token, Permission::ManageInventory)?;
    let actor = current_session_user_id(&app, &session_token)?;
    app.inventory
        .record_service_consumption(
            &input.appointment_uuid,
            &input.product_uuid,
            input.quantity_micros,
            &actor,
        )
        .map_err(inventory::app_error)
}

#[tauri::command]
pub fn return_inventory_to_batch(
    app: tauri::State<'_, AppState>,
    session_token: String,
    batch_uuid: String,
    quantity_micros: i64,
    reference_document_uuid: Option<String>,
) -> Result<(), AppError> {
    app.require_permission(&session_token, Permission::ManageInventory)?;
    let actor = current_session_user_id(&app, &session_token)?;
    app.inventory
        .return_to_batch(
            &batch_uuid,
            quantity_micros,
            &actor,
            reference_document_uuid.as_deref(),
        )
        .map_err(inventory::app_error)
}

#[tauri::command]
pub fn transfer_inventory_batch(
    app: tauri::State<'_, AppState>,
    session_token: String,
    batch_uuid: String,
    destination_warehouse_uuid: String,
    quantity_micros: i64,
    reference_document_uuid: Option<String>,
) -> Result<String, AppError> {
    app.require_permission(&session_token, Permission::ManageInventory)?;
    let actor = current_session_user_id(&app, &session_token)?;
    app.inventory
        .transfer_batch(
            &batch_uuid,
            &destination_warehouse_uuid,
            quantity_micros,
            &actor,
            reference_document_uuid.as_deref(),
        )
        .map_err(inventory::app_error)
}

#[tauri::command]
pub fn list_inventory_batches(
    app: tauri::State<'_, AppState>,
    session_token: String,
    product_uuid: String,
    warehouse_uuid: Option<String>,
) -> Result<Vec<InventoryBatchSummary>, AppError> {
    app.require_permission(&session_token, Permission::ViewInventory)?;
    app.inventory
        .list_batches(&product_uuid, warehouse_uuid.as_deref())
        .map_err(inventory::app_error)
}

#[tauri::command]
pub fn list_inventory_movements(
    app: tauri::State<'_, AppState>,
    session_token: String,
    product_uuid: String,
    limit: u32,
) -> Result<Vec<StockMovementSummary>, AppError> {
    app.require_permission(&session_token, Permission::ViewInventory)?;
    app.inventory
        .list_movements(&product_uuid, limit)
        .map_err(inventory::app_error)
}

#[tauri::command]
pub fn forecast_inventory_replenishment(
    app: tauri::State<'_, AppState>,
    session_token: String,
    mut request: ForecastRequest,
) -> Result<InventoryForecast, AppError> {
    app.require_permission(&session_token, Permission::ManageInventory)?;
    request.created_by_user_uuid = current_session_user_id(&app, &session_token)?;
    app.inventory
        .forecast_and_create_draft_order(request)
        .map_err(inventory::app_error)
}

#[tauri::command]
pub fn start_blind_inventory_stocktake(
    app: tauri::State<'_, AppState>,
    session_token: String,
    warehouse_uuid: String,
) -> Result<String, AppError> {
    app.require_permission(&session_token, Permission::ManageStocktakes)?;
    let created_by_user_uuid = current_session_user_id(&app, &session_token)?;
    app.inventory
        .start_blind_stocktake(NewStocktake {
            warehouse_uuid,
            created_by_user_uuid,
        })
        .map_err(inventory::app_error)
}

#[tauri::command]
pub fn list_blind_inventory_stocktake_lines(
    app: tauri::State<'_, AppState>,
    session_token: String,
    stocktake_uuid: String,
) -> Result<Vec<StocktakeLine>, AppError> {
    app.require_permission(&session_token, Permission::ManageStocktakes)?;
    app.inventory
        .list_blind_stocktake_lines(&stocktake_uuid)
        .map_err(inventory::app_error)
}

#[tauri::command]
pub fn record_blind_inventory_stocktake_count(
    app: tauri::State<'_, AppState>,
    session_token: String,
    stocktake_uuid: String,
    batch_uuid: String,
    counted_qty_micros: i64,
) -> Result<(), AppError> {
    app.require_permission(&session_token, Permission::ManageStocktakes)?;
    app.inventory
        .record_blind_stocktake_count(
            &stocktake_uuid,
            &batch_uuid,
            counted_qty_micros,
        )
        .map_err(inventory::app_error)
}

#[tauri::command]
pub fn finalize_blind_inventory_stocktake(
    app: tauri::State<'_, AppState>,
    session_token: String,
    stocktake_uuid: String,
) -> Result<u32, AppError> {
    app.require_permission(&session_token, Permission::ManageStocktakes)?;
    let actor = current_session_user_id(&app, &session_token)?;
    app.inventory
        .finalize_blind_stocktake(&stocktake_uuid, &actor)
        .map_err(inventory::app_error)
}

#[tauri::command]
pub fn scan_inventory_consumption_anomalies(
    app: tauri::State<'_, AppState>,
    session_token: String,
) -> Result<u32, AppError> {
    app.require_permission(&session_token, Permission::ManageInventory)?;
    app.inventory
        .scan_service_consumption_anomalies()
        .map_err(inventory::app_error)
}

#[tauri::command]
pub fn list_inventory_forensic_alerts(
    app: tauri::State<'_, AppState>,
    session_token: String,
    limit: u32,
) -> Result<Vec<AnomalyAlert>, AppError> {
    app.require_permission(&session_token, Permission::ManageInventory)?;
    app.inventory
        .list_forensic_alerts(limit)
        .map_err(inventory::app_error)
}

#[tauri::command]
pub fn list_inventory_scale_ports(
    app: tauri::State<'_, AppState>,
    session_token: String,
) -> Result<Vec<ScalePortInfo>, AppError> {
    app.require_permission(&session_token, Permission::ManageInventory)?;
    app.inventory
        .list_scale_ports()
        .map_err(inventory::app_error)
}

#[tauri::command]
pub fn start_inventory_scale_reader(
    app: tauri::State<'_, AppState>,
    session_token: String,
    port_name: String,
    baud_rate: u32,
) -> Result<(), AppError> {
    app.require_permission(&session_token, Permission::ManageInventory)?;
    app.inventory
        .start_scale_reader(&port_name, baud_rate)
        .map_err(inventory::app_error)
}

#[tauri::command]
pub fn get_inventory_scale_status(
    app: tauri::State<'_, AppState>,
    session_token: String,
) -> Result<ScaleStatus, AppError> {
    app.require_permission(&session_token, Permission::ManageInventory)?;
    app.inventory
        .get_scale_status()
        .map_err(inventory::app_error)
}

#[tauri::command]
pub fn stop_inventory_scale_reader(
    app: tauri::State<'_, AppState>,
    session_token: String,
) -> Result<(), AppError> {
    app.require_permission(&session_token, Permission::ManageInventory)?;
    app.inventory
        .stop_scale_reader()
        .map_err(inventory::app_error)
}

#[tauri::command]
pub fn create_pos_register(
    app: tauri::State<'_, AppState>,
    session_token: String,
    input: PosRegisterInput,
) -> Result<String, AppError> {
    app.require_permission(&session_token, Permission::ManageRegister)?;
    app.get_pos_engine()?
        .create_register(input)
        .map_err(|error| app.map_pos_error(error))
}

#[tauri::command]
pub fn list_pos_registers(
    app: tauri::State<'_, AppState>,
    session_token: String,
) -> Result<Vec<PosRegisterSummary>, AppError> {
    app.require_permission(&session_token, Permission::ProcessSales)?;
    app.get_pos_engine()?
        .list_registers()
        .map_err(|error| app.map_pos_error(error))
}

#[tauri::command]
pub fn list_pos_products(
    app: tauri::State<'_, AppState>,
    session_token: String,
) -> Result<Vec<PosProductSummary>, AppError> {
    app.require_permission(&session_token, Permission::ProcessSales)?;
    app.get_pos_engine()?
        .list_products()
        .map_err(|error| app.map_pos_error(error))
}

#[tauri::command]
pub fn list_pos_warehouses(
    app: tauri::State<'_, AppState>,
    session_token: String,
) -> Result<Vec<PosWarehouseSummary>, AppError> {
    app.require_permission(&session_token, Permission::ProcessSales)?;
    app.get_pos_engine()?
        .list_warehouses()
        .map_err(|error| app.map_pos_error(error))
}

#[tauri::command]
pub fn configure_pos_seller(
    app: tauri::State<'_, AppState>,
    session_token: String,
    input: SellerFiscalConfig,
) -> Result<(), AppError> {
    app.require_permission(&session_token, Permission::ManageFiscalization)?;
    let actor = current_session_user_id(&app, &session_token)?;
    app.get_pos_engine()?
        .configure_seller(input, &actor)
        .map_err(|error| app.map_pos_error(error))
}

#[tauri::command]
pub fn open_pos_session(
    app: tauri::State<'_, AppState>,
    session_token: String,
    input: OpenPosSessionInput,
) -> Result<PosSessionSummary, AppError> {
    app.require_permission(&session_token, Permission::ManageRegister)?;
    let actor = current_session_user_id(&app, &session_token)?;
    app.get_pos_engine()?
        .open_session(input, &actor)
        .map_err(|error| app.map_pos_error(error))
}

#[tauri::command]
pub fn list_open_pos_sessions(
    app: tauri::State<'_, AppState>,
    session_token: String,
) -> Result<Vec<PosSessionSummary>, AppError> {
    app.require_permission(&session_token, Permission::ProcessSales)?;
    app.get_pos_engine()?
        .list_open_sessions()
        .map_err(|error| app.map_pos_error(error))
}

#[tauri::command]
pub fn close_pos_session(
    app: tauri::State<'_, AppState>,
    session_token: String,
    session_uuid: String,
    denominations: Vec<DenominationCount>,
) -> Result<PosSessionCloseResult, AppError> {
    app.require_permission(&session_token, Permission::ManageRegister)?;
    let actor = current_session_user_id(&app, &session_token)?;
    app.get_pos_engine()?
        .close_session(&session_uuid, denominations, &actor)
        .map_err(|error| app.map_pos_error(error))
}

#[tauri::command]
pub fn create_pos_invoice(
    app: tauri::State<'_, AppState>,
    session_token: String,
    request: CreatePosInvoiceRequest,
) -> Result<PosInvoiceCreated, AppError> {
    app.require_permission(&session_token, Permission::ProcessSales)?;
    let actor = current_session_user_id(&app, &session_token)?;
    app.get_pos_engine()?
        .create_invoice(request, &actor)
        .map_err(|error| app.map_pos_error(error))
}

#[tauri::command]
pub fn park_pos_cart(
    app: tauri::State<'_, AppState>,
    session_token: String,
    session_uuid: String,
    cart: serde_json::Value,
) -> Result<String, AppError> {
    app.require_permission(&session_token, Permission::ProcessSales)?;
    let actor = current_session_user_id(&app, &session_token)?;
    app.get_pos_engine()?
        .park_cart(&session_uuid, cart, &actor)
        .map_err(|error| app.map_pos_error(error))
}

#[tauri::command]
pub fn list_parked_pos_carts(
    app: tauri::State<'_, AppState>,
    session_token: String,
    session_uuid: String,
) -> Result<Vec<ParkedCartSummary>, AppError> {
    app.require_permission(&session_token, Permission::ProcessSales)?;
    app.get_pos_engine()?
        .list_parked_carts(&session_uuid)
        .map_err(|error| app.map_pos_error(error))
}

#[tauri::command]
pub fn recall_parked_pos_cart(
    app: tauri::State<'_, AppState>,
    session_token: String,
    session_uuid: String,
    cart_uuid: String,
) -> Result<serde_json::Value, AppError> {
    app.require_permission(&session_token, Permission::ProcessSales)?;
    app.get_pos_engine()?
        .recall_parked_cart(&session_uuid, &cart_uuid)
        .map_err(|error| app.map_pos_error(error))
}

#[tauri::command]
pub fn discard_parked_pos_cart(
    app: tauri::State<'_, AppState>,
    session_token: String,
    session_uuid: String,
    cart_uuid: String,
) -> Result<(), AppError> {
    app.require_permission(&session_token, Permission::ProcessSales)?;
    app.get_pos_engine()?
        .discard_parked_cart(&session_uuid, &cart_uuid)
        .map_err(|error| app.map_pos_error(error))
}

#[tauri::command]
pub fn verify_pos_invoice_chain(
    app: tauri::State<'_, AppState>,
    session_token: String,
) -> Result<(), AppError> {
    app.require_permission(&session_token, Permission::ProcessSales)?;
    app.get_pos_engine()?
        .verify_invoice_chain()
        .map_err(|error| app.map_pos_error(error))
}

#[tauri::command]
pub fn print_pos_invoice(
    app: tauri::State<'_, AppState>,
    session_token: String,
    request: PrintInvoiceRequest,
) -> Result<InvoicePrintResult, AppError> {
    app.require_permission(&session_token, Permission::ProcessSales)?;
    app.get_pos_engine()?
        .print_invoice(request)
        .map_err(|error| app.map_pos_error(error))
}

#[tauri::command]
pub fn calculate_pos_insurance_copay(
    app: tauri::State<'_, AppState>,
    session_token: String,
    gross_fee_micros: i64,
    deductible_remaining_micros: i64,
    coinsurance_rate_micros: i64,
    coverage_ceiling_micros: i64,
) -> Result<InsuranceAdjudication, AppError> {
    app.require_permission(&session_token, Permission::ProcessSales)?;
    calculate_insurance_copay(
        gross_fee_micros,
        deductible_remaining_micros,
        coinsurance_rate_micros,
        coverage_ceiling_micros,
    )
    .map_err(pos::app_error)
}

#[tauri::command]
pub fn calculate_pos_installments(
    app: tauri::State<'_, AppState>,
    session_token: String,
    principal_micros: i64,
    period_count: u32,
    periodic_rate_micros: i64,
    first_due_epoch_ms: i64,
    interval_days: u32,
) -> Result<Vec<InstallmentScheduleLine>, AppError> {
    app.require_permission(&session_token, Permission::ProcessSales)?;
    build_equal_payment_schedule(
        principal_micros,
        period_count,
        periodic_rate_micros,
        first_due_epoch_ms,
        interval_days,
    )
    .map_err(pos::app_error)
}

#[tauri::command]
pub fn get_executive_analytics_snapshot(
    state: tauri::State<'_, AppState>,
    session_token: String,
) -> Result<ExecutiveAnalyticsSnapshot, AppError> {
    state.require_permission(&session_token, Permission::ViewAnalytics)?;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|_| AppError::Internal)?
        .as_millis();
    let now = i64::try_from(now).map_err(|_| AppError::Internal)?;
    analytics::load_executive_snapshot(&state.database, &state.accounting_database_key, now)
        .map_err(|error| {
            if matches!(&error, AnalyticsError::Integrity) {
                state.integrity_lockdown.store(true, Ordering::Release);
            }
            analytics::app_error(error)
        })
}

#[tauri::command]
pub fn refresh_executive_daily_rollup(
    state: tauri::State<'_, AppState>,
    session_token: String,
    rollup_date_int: i64,
) -> Result<DailyRollupInput, AppError> {
    state.require_permission(&session_token, Permission::ManageAccounting)?;
    analytics::calculate_and_store_daily_rollup(
        &state.database,
        &state.accounting_database_key,
        rollup_date_int,
    ).map_err(|error| {
        if matches!(&error, AnalyticsError::Integrity) {
            state.integrity_lockdown.store(true, Ordering::Release);
        }
        analytics::app_error(error)
    })
}

#[tauri::command]
pub fn record_staff_commission_accrual(
    state: tauri::State<'_, AppState>,
    session_token: String,
    input: CommissionAccrualInput,
) -> Result<String, AppError> {
    state.require_permission(&session_token, Permission::ManageAccounting)?;
    analytics::record_commission_accrual(
        &state.database,
        &state.accounting_database_key,
        &input,
    ).map_err(analytics::app_error)
}

#[tauri::command]
pub fn simulate_executive_cash_flow(
    state: tauri::State<'_, AppState>,
    session_token: String,
    input: CashFlowSimulationInput,
) -> Result<CashFlowSimulationResult, AppError> {
    state.require_permission(&session_token, Permission::ViewAnalytics)?;
    analytics::run_cash_flow_simulation(&input).map_err(analytics::app_error)
}

#[tauri::command]
pub fn evaluate_three_way_match(
    state: tauri::State<'_, AppState>,
    session_token: String,
    input: MatchInput,
) -> Result<MatchResult, AppError> {
    state.require_permission(&session_token, Permission::ManageProcurement)?;
    analytics::three_way_match(input).map_err(analytics::app_error)
}

#[tauri::command]
pub fn create_three_way_match(
    state: tauri::State<'_, AppState>,
    session_token: String,
    request: ThreeWayMatchRequest,
) -> Result<PersistedThreeWayMatch, AppError> {
    state.require_permission(&session_token, Permission::ManageProcurement)?;
    let timestamp = epoch_millis()?;
    analytics::record_three_way_match(&state.database, &request, timestamp)
        .map_err(analytics::app_error)
}

#[tauri::command]
pub fn rank_procurement_suppliers(
    state: tauri::State<'_, AppState>,
    session_token: String,
    criteria_matrix: [[f64; 4]; 4],
    suppliers: Vec<SupplierAlternative>,
) -> Result<AhpResult, AppError> {
    state.require_permission(&session_token, Permission::ManageProcurement)?;
    analytics::optimize_suppliers_ahp(criteria_matrix, &suppliers).map_err(analytics::app_error)
}

#[tauri::command]
pub fn calculate_client_cohort_survival(
    state: tauri::State<'_, AppState>,
    session_token: String,
    observations: Vec<CohortObservation>,
) -> Result<Vec<SurvivalPoint>, AppError> {
    state.require_permission(&session_token, Permission::ViewAnalytics)?;
    analytics::compute_kaplan_meier(&observations).map_err(analytics::app_error)
}

#[tauri::command]
pub fn calculate_markov_client_lifetime_value(
    state: tauri::State<'_, AppState>,
    session_token: String,
    transition_probabilities: Vec<Vec<f64>>,
    state_net_margins_micros: Vec<f64>,
    discount_rate: f64,
) -> Result<Vec<f64>, AppError> {
    state.require_permission(&session_token, Permission::ViewAnalytics)?;
    analytics::markov_customer_lifetime_value(
        &transition_probabilities,
        &state_net_margins_micros,
        discount_rate,
    ).map_err(analytics::app_error)
}

#[tauri::command]
pub fn classify_inventory_service_demand(
    state: tauri::State<'_, AppState>,
    session_token: String,
    items: Vec<DemandItem>,
) -> Result<Vec<DemandClassification>, AppError> {
    state.require_permission(&session_token, Permission::ViewAnalytics)?;
    analytics::classify_abc_xyz(&items).map_err(analytics::app_error)
}

#[tauri::command]
pub fn list_accounting_accounts(
    app: tauri::State<'_, AppState>,
    session_token: String,
) -> Result<Vec<AccountSummary>, AppError> {
    app.require_permission(&session_token, Permission::ViewAccounting)?;
    app.get_accounting_engine()?
        .list_accounts()
        .map_err(|error| app.map_accounting_error(error))
}

#[tauri::command]
pub fn create_accounting_account(
    app: tauri::State<'_, AppState>,
    session_token: String,
    input: NewAccount,
) -> Result<String, AppError> {
    app.require_permission(&session_token, Permission::ManageAccounting)?;
    let actor = current_session_user_id(&app, &session_token)?;
    app.get_accounting_engine()?
        .create_account(input, &actor)
        .map_err(|error| app.map_accounting_error(error))
}

#[tauri::command]
pub fn get_accounting_rollup(
    app: tauri::State<'_, AppState>,
    session_token: String,
    account_uuid: String,
    period_start_epoch: Option<i64>,
    period_end_epoch: Option<i64>,
) -> Result<i64, AppError> {
    app.require_permission(&session_token, Permission::ViewAccounting)?;
    app.get_accounting_engine()?
        .account_rollup(&account_uuid, period_start_epoch, period_end_epoch)
        .map_err(|error| app.map_accounting_error(error))
}

#[tauri::command]
pub fn create_accounting_cost_center(
    app: tauri::State<'_, AppState>,
    session_token: String,
    input: NewCostCenter,
) -> Result<String, AppError> {
    app.require_permission(&session_token, Permission::ManageAccounting)?;
    let actor = current_session_user_id(&app, &session_token)?;
    app.get_accounting_engine()?
        .create_cost_center(input, &actor)
        .map_err(|error| app.map_accounting_error(error))
}

#[tauri::command]
pub fn list_accounting_cost_centers(
    app: tauri::State<'_, AppState>,
    session_token: String,
) -> Result<Vec<CostCenterSummary>, AppError> {
    app.require_permission(&session_token, Permission::ViewAccounting)?;
    app.get_accounting_engine()?
        .list_cost_centers()
        .map_err(|error| app.map_accounting_error(error))
}

#[tauri::command]
pub fn post_accounting_journal(
    app: tauri::State<'_, AppState>,
    session_token: String,
    input: JournalInput,
) -> Result<JournalSummary, AppError> {
    app.require_permission(&session_token, Permission::PostJournals)?;
    let actor = current_session_user_id(&app, &session_token)?;
    app.get_accounting_engine()?
        .post_journal(input, &actor)
        .map_err(|error| app.map_accounting_error(error))
}

#[tauri::command]
pub fn get_accounting_financial_summary(
    app: tauri::State<'_, AppState>,
    session_token: String,
    start_epoch: i64,
    end_epoch: i64,
) -> Result<FinancialSummary, AppError> {
    app.require_permission(&session_token, Permission::ViewAccounting)?;
    app.get_accounting_engine()?
        .financial_summary(start_epoch, end_epoch)
        .map_err(|error| app.map_accounting_error(error))
}

#[tauri::command]
pub fn get_accounting_cash_flow_report(
    app: tauri::State<'_, AppState>,
    session_token: String,
    start_epoch: i64,
    end_epoch: i64,
) -> Result<CashFlowReport, AppError> {
    app.require_permission(&session_token, Permission::ViewAccounting)?;
    app.get_accounting_engine()?
        .cash_flow_report(start_epoch, end_epoch)
        .map_err(|error| app.map_accounting_error(error))
}

#[tauri::command]
pub fn get_cost_center_profitability(
    app: tauri::State<'_, AppState>,
    session_token: String,
    start_epoch: i64,
    end_epoch: i64,
) -> Result<Vec<CostCenterProfitabilitySummary>, AppError> {
    app.require_permission(&session_token, Permission::ViewAccounting)?;
    app.get_accounting_engine()?
        .cost_center_profitability(start_epoch, end_epoch)
        .map_err(|error| app.map_accounting_error(error))
}

#[tauri::command]
pub fn solve_reciprocal_cost_center_allocation(
    app: tauri::State<'_, AppState>,
    session_token: String,
    direct_costs_micros: Vec<i64>,
    interaction_matrix_micros: Vec<Vec<i64>>,
) -> Result<Vec<i64>, AppError> {
    app.require_permission(&session_token, Permission::ViewAccounting)?;
    accounting::solve_reciprocal_cost_allocation(
        &direct_costs_micros,
        &interaction_matrix_micros,
    )
    .map_err(accounting::app_error)
}

#[tauri::command]
pub fn list_accounting_journals(
    app: tauri::State<'_, AppState>,
    session_token: String,
    limit: u32,
) -> Result<Vec<JournalSummary>, AppError> {
    app.require_permission(&session_token, Permission::ViewAccounting)?;
    app.get_accounting_engine()?
        .list_journals(limit)
        .map_err(|error| app.map_accounting_error(error))
}

#[tauri::command]
pub fn submit_expense_voucher(
    app: tauri::State<'_, AppState>,
    session_token: String,
    input: ExpenseVoucherInput,
) -> Result<ExpenseVoucherSummary, AppError> {
    app.require_permission(&session_token, Permission::ManageAccounting)?;
    let actor = current_session_user_id(&app, &session_token)?;
    app.get_accounting_engine()?
        .submit_expense(input, &actor)
        .map_err(|error| app.map_accounting_error(error))
}

#[tauri::command]
pub fn list_expense_vouchers(
    app: tauri::State<'_, AppState>,
    session_token: String,
    limit: u32,
) -> Result<Vec<ExpenseVoucherSummary>, AppError> {
    app.require_permission(&session_token, Permission::ViewAccounting)?;
    app.get_accounting_engine()?
        .list_expenses(limit)
        .map_err(|error| app.map_accounting_error(error))
}

#[tauri::command]
pub fn approve_expense_voucher(
    app: tauri::State<'_, AppState>,
    session_token: String,
    expense_uuid: String,
) -> Result<(), AppError> {
    app.require_permission(&session_token, Permission::ApproveExpenses)?;
    let actor = current_session_user_id(&app, &session_token)?;
    app.get_accounting_engine()?
        .approve_expense(&expense_uuid, &actor)
        .map_err(|error| app.map_accounting_error(error))
}

#[tauri::command]
pub fn post_expense_voucher(
    app: tauri::State<'_, AppState>,
    session_token: String,
    expense_uuid: String,
) -> Result<JournalSummary, AppError> {
    app.require_permission(&session_token, Permission::PostJournals)?;
    let actor = current_session_user_id(&app, &session_token)?;
    app.get_accounting_engine()?
        .post_expense(&expense_uuid, &actor)
        .map_err(|error| app.map_accounting_error(error))
}

#[tauri::command]
pub fn pay_expense_voucher(
    app: tauri::State<'_, AppState>,
    session_token: String,
    expense_uuid: String,
    cash_account_uuid: String,
    payment_amount_micros: i64,
    payment_epoch: i64,
) -> Result<JournalSummary, AppError> {
    app.require_permission(&session_token, Permission::PostJournals)?;
    let actor = current_session_user_id(&app, &session_token)?;
    app.get_accounting_engine()?
        .pay_expense(
            &expense_uuid,
            &cash_account_uuid,
            payment_amount_micros,
            payment_epoch,
            &actor,
        )
        .map_err(|error| app.map_accounting_error(error))
}

#[tauri::command]
pub fn create_fixed_asset(
    app: tauri::State<'_, AppState>,
    session_token: String,
    input: FixedAssetInput,
) -> Result<FixedAssetSummary, AppError> {
    app.require_permission(&session_token, Permission::ManageFixedAssets)?;
    let actor = current_session_user_id(&app, &session_token)?;
    app.get_accounting_engine()?
        .create_fixed_asset(input, &actor)
        .map_err(|error| app.map_accounting_error(error))
}

#[tauri::command]
pub fn list_fixed_assets(
    app: tauri::State<'_, AppState>,
    session_token: String,
) -> Result<Vec<FixedAssetSummary>, AppError> {
    app.require_permission(&session_token, Permission::ViewAccounting)?;
    app.get_accounting_engine()?
        .list_fixed_assets()
        .map_err(|error| app.map_accounting_error(error))
}

#[tauri::command]
pub fn run_fixed_asset_depreciation(
    app: tauri::State<'_, AppState>,
    session_token: String,
    accounting_period_id: String,
    usage_units_by_asset: HashMap<String, i64>,
) -> Result<Vec<DepreciationResult>, AppError> {
    app.require_permission(&session_token, Permission::ManageFixedAssets)?;
    let actor = current_session_user_id(&app, &session_token)?;
    app.get_accounting_engine()?
        .run_monthly_depreciation(&accounting_period_id, usage_units_by_asset, &actor)
        .map_err(|error| app.map_accounting_error(error))
}

#[tauri::command]
pub fn seal_accounting_period(
    app: tauri::State<'_, AppState>,
    session_token: String,
    accounting_period_id: String,
) -> Result<MerkleSeal, AppError> {
    app.require_permission(&session_token, Permission::SealAccountingPeriods)?;
    let actor = current_session_user_id(&app, &session_token)?;
    app.get_accounting_engine()?
        .seal_period(&accounting_period_id, &actor)
        .map_err(|error| app.map_accounting_error(error))
}

#[tauri::command]
pub fn verify_accounting_period(
    app: tauri::State<'_, AppState>,
    session_token: String,
    accounting_period_id: String,
) -> Result<MerkleSeal, AppError> {
    app.require_permission(&session_token, Permission::ViewAccounting)?;
    app.get_accounting_engine()?
        .verify_period(&accounting_period_id)
        .map_err(|error| app.map_accounting_error(error))
}

#[tauri::command]
pub fn get_accounting_merkle_proof(
    app: tauri::State<'_, AppState>,
    session_token: String,
    accounting_period_id: String,
    journal_uuid: String,
) -> Result<MerkleProof, AppError> {
    app.require_permission(&session_token, Permission::ViewAccounting)?;
    app.get_accounting_engine()?
        .merkle_proof(&accounting_period_id, &journal_uuid)
        .map_err(|error| app.map_accounting_error(error))
}

#[tauri::command]
pub fn list_unreconciled_bank_candidates(
    app: tauri::State<'_, AppState>,
    session_token: String,
    bank_account_uuid: String,
    start_epoch: i64,
    end_epoch: i64,
    limit: u32,
) -> Result<Vec<BankCandidate>, AppError> {
    app.require_permission(&session_token, Permission::ViewAccounting)?;
    app.get_accounting_engine()?
        .list_unreconciled_bank_candidates(
            &bank_account_uuid,
            start_epoch,
            end_epoch,
            limit,
        )
        .map_err(|error| app.map_accounting_error(error))
}

#[tauri::command]
pub fn reconcile_bank_statement_subset(
    app: tauri::State<'_, AppState>,
    session_token: String,
    bank_account_uuid: String,
    statement_reference: String,
    bank_net_micros: i64,
    fee_rate_micros: i64,
    tolerance_micros: i64,
    candidates: Vec<BankCandidate>,
) -> Result<(String, BankSubsetMatch), AppError> {
    app.require_permission(&session_token, Permission::ManageAccounting)?;
    let actor = current_session_user_id(&app, &session_token)?;
    app.get_accounting_engine()?
        .reconcile_bank_subset(
            &bank_account_uuid,
            &statement_reference,
            bank_net_micros,
            fee_rate_micros,
            tolerance_micros,
            candidates,
            &actor,
        )
        .map_err(|error| app.map_accounting_error(error))
}

#[tauri::command]
pub fn get_accounting_benford_report(
    app: tauri::State<'_, AppState>,
    session_token: String,
    approval_threshold_micros: i64,
) -> Result<BenfordReport, AppError> {
    app.require_permission(&session_token, Permission::ViewAccounting)?;
    app.get_accounting_engine()?
        .benford_report(approval_threshold_micros)
        .map_err(|error| app.map_accounting_error(error))
}

#[tauri::command]
pub fn post_pos_invoice_to_ledger(
    app: tauri::State<'_, AppState>,
    session_token: String,
    invoice_uuid: String,
) -> Result<JournalSummary, AppError> {
    app.require_permission(&session_token, Permission::PostJournals)?;
    let actor = current_session_user_id(&app, &session_token)?;
    app.get_accounting_engine()?
        .post_pos_invoice(&invoice_uuid, &actor)
        .map_err(|error| app.map_accounting_error(error))
}

#[tauri::command]
pub fn post_inventory_movement_to_ledger(
    app: tauri::State<'_, AppState>,
    session_token: String,
    movement_uuid: String,
) -> Result<JournalSummary, AppError> {
    app.require_permission(&session_token, Permission::PostJournals)?;
    let actor = current_session_user_id(&app, &session_token)?;
    app.get_accounting_engine()?
        .post_inventory_movement(&movement_uuid, &actor)
        .map_err(|error| app.map_accounting_error(error))
}

#[tauri::command]
pub fn record_accounting_ar_receipt(
    app: tauri::State<'_, AppState>,
    session_token: String,
    source_document_uuid: String,
    receivable_account_uuid: String,
    bank_account_uuid: String,
    amount_micros: i64,
    transaction_date_epoch: i64,
) -> Result<JournalSummary, AppError> {
    app.require_permission(&session_token, Permission::PostJournals)?;
    let actor = current_session_user_id(&app, &session_token)?;
    app.get_accounting_engine()?
        .record_ar_receipt(
            &source_document_uuid,
            &receivable_account_uuid,
            &bank_account_uuid,
            amount_micros,
            transaction_date_epoch,
            &actor,
        )
        .map_err(|error| app.map_accounting_error(error))
}

#[tauri::command]
pub fn list_revenue_package_blueprints(
    app: tauri::State<'_, AppState>,
    session_token: String,
) -> Result<Vec<PackageBlueprintSummary>, AppError> {
    app.require_permission(&session_token, Permission::ViewRevenuePrograms)?;
    app.get_revenue_engine()?
        .list_package_blueprints()
        .map_err(|error| app.map_revenue_error(error))
}

#[tauri::command]
pub fn create_revenue_package_blueprint(
    app: tauri::State<'_, AppState>,
    session_token: String,
    input: PackageBlueprintInput,
) -> Result<PackageBlueprintSummary, AppError> {
    app.require_permission(&session_token, Permission::ManagePackages)?;
    app.get_revenue_engine()?
        .create_package_blueprint(input)
        .map_err(|error| app.map_revenue_error(error))
}

#[tauri::command]
pub fn issue_revenue_package_wallet(
    app: tauri::State<'_, AppState>,
    session_token: String,
    package_uuid: String,
    source_invoice_uuid: String,
) -> Result<PackageWalletSummary, AppError> {
    app.require_permission(&session_token, Permission::ManagePackages)?;
    let actor = current_session_user_id(&app, &session_token)?;
    app.get_revenue_engine()?
        .issue_package_wallet(&package_uuid, &source_invoice_uuid, &actor)
        .map_err(|error| app.map_revenue_error(error))
}

#[tauri::command]
pub fn list_client_package_wallets(
    app: tauri::State<'_, AppState>,
    session_token: String,
    client_uuid: String,
) -> Result<Vec<PackageWalletSummary>, AppError> {
    app.require_permission(&session_token, Permission::ViewRevenuePrograms)?;
    app.get_revenue_engine()?
        .list_client_package_wallets(&client_uuid)
        .map_err(|error| app.map_revenue_error(error))
}

#[tauri::command]
pub fn redeem_revenue_package_units(
    app: tauri::State<'_, AppState>,
    session_token: String,
    input: PackageRedemptionInput,
) -> Result<PackageRedemptionResult, AppError> {
    app.require_permission(&session_token, Permission::RedeemPackages)?;
    let actor = current_session_user_id(&app, &session_token)?;
    app.get_revenue_engine()?
        .redeem_package_units(input, &actor)
        .map_err(|error| app.map_revenue_error(error))
}

#[tauri::command]
pub fn refund_revenue_package_wallet(
    app: tauri::State<'_, AppState>,
    session_token: String,
    wallet_uuid: String,
    refund_cash_account_uuid: String,
    admin_fee_micros: i64,
) -> Result<PackageRefundResult, AppError> {
    app.require_permission(&session_token, Permission::ManagePackages)?;
    let actor = current_session_user_id(&app, &session_token)?;
    app.get_revenue_engine()?
        .refund_package_wallet(
            &wallet_uuid,
            &refund_cash_account_uuid,
            admin_fee_micros,
            &actor,
        )
        .map_err(|error| app.map_revenue_error(error))
}

#[tauri::command]
pub fn issue_revenue_voucher(
    app: tauri::State<'_, AppState>,
    session_token: String,
    input: IssueVoucherInput,
) -> Result<IssuedVoucher, AppError> {
    app.require_permission(&session_token, Permission::ManageVouchers)?;
    let actor = current_session_user_id(&app, &session_token)?;
    app.get_revenue_engine()?
        .issue_voucher(input, &actor)
        .map_err(|error| app.map_revenue_error(error))
}

#[tauri::command]
pub fn redeem_revenue_voucher(
    app: tauri::State<'_, AppState>,
    session_token: String,
    serial: String,
    invoice_uuid: String,
    amount_micros: i64,
) -> Result<VoucherRedemptionResult, AppError> {
    app.require_permission(&session_token, Permission::ManageVouchers)?;
    let actor = current_session_user_id(&app, &session_token)?;
    app.get_revenue_engine()?
        .redeem_voucher(&serial, &invoice_uuid, amount_micros, &actor)
        .map_err(|error| app.map_revenue_error(error))
}

#[tauri::command]
pub fn solve_revenue_promotions(
    app: tauri::State<'_, AppState>,
    session_token: String,
    cart: Vec<PromotionCartLine>,
    candidates: Vec<PromotionCandidate>,
) -> Result<PromotionSolution, AppError> {
    app.require_permission(&session_token, Permission::ProcessSales)?;
    solve_promotion_set_packing(&cart, &candidates).map_err(revenue::app_error)
}

#[tauri::command]
pub fn create_revenue_promotion_rule(
    app: tauri::State<'_, AppState>,
    session_token: String,
    input: PromotionRuleInput,
) -> Result<PromotionRuleSummary, AppError> {
    app.require_permission(&session_token, Permission::ManagePromotions)?;
    app.get_revenue_engine()?
        .create_promotion_rule(input)
        .map_err(|error| app.map_revenue_error(error))
}

#[tauri::command]
pub fn list_revenue_promotion_rules(
    app: tauri::State<'_, AppState>,
    session_token: String,
) -> Result<Vec<PromotionRuleSummary>, AppError> {
    app.require_permission(&session_token, Permission::ManagePromotions)?;
    app.get_revenue_engine()?
        .list_promotion_rules()
        .map_err(|error| app.map_revenue_error(error))
}

#[tauri::command]
pub fn calculate_revenue_yield_price(
    app: tauri::State<'_, AppState>,
    session_token: String,
    base_price_micros: i64,
    occupancy_micros: i64,
    target_occupancy_micros: i64,
    gamma_micros: i64,
    minimum_multiplier_micros: i64,
    maximum_multiplier_micros: i64,
) -> Result<i64, AppError> {
    app.require_permission(&session_token, Permission::ProcessSales)?;
    calculate_dynamic_yield_price_micros(
        base_price_micros,
        occupancy_micros,
        target_occupancy_micros,
        gamma_micros,
        minimum_multiplier_micros,
        maximum_multiplier_micros,
    )
    .map_err(revenue::app_error)
}

#[tauri::command]
pub fn apply_revenue_loyalty_event(
    app: tauri::State<'_, AppState>,
    session_token: String,
    input: LoyaltyEventInput,
) -> Result<LoyaltyEventResult, AppError> {
    app.require_permission(&session_token, Permission::ManageLoyalty)?;
    let actor = current_session_user_id(&app, &session_token)?;
    app.get_revenue_engine()?
        .apply_loyalty_event(input, &actor)
        .map_err(|error| app.map_revenue_error(error))
}

#[tauri::command]
pub fn get_revenue_loyalty_wallet(
    app: tauri::State<'_, AppState>,
    session_token: String,
    client_uuid: String,
) -> Result<LoyaltyWalletSummary, AppError> {
    app.require_permission(&session_token, Permission::ViewRevenuePrograms)?;
    app.get_revenue_engine()?
        .get_loyalty_wallet(&client_uuid)
        .map_err(|error| app.map_revenue_error(error))
}

#[tauri::command]
pub fn refresh_revenue_association_rules(
    app: tauri::State<'_, AppState>,
    session_token: String,
    minimum_support: f64,
    minimum_confidence: f64,
) -> Result<Vec<AssociationRule>, AppError> {
    app.require_permission(&session_token, Permission::ManagePromotions)?;
    app.get_revenue_engine()?
        .refresh_association_rules(minimum_support, minimum_confidence)
        .map_err(|error| app.map_revenue_error(error))
}

#[tauri::command]
pub fn recommend_revenue_associated_items(
    app: tauri::State<'_, AppState>,
    session_token: String,
    antecedent_uuids: Vec<String>,
) -> Result<Vec<AssociationRule>, AppError> {
    app.require_permission(&session_token, Permission::ViewRecommendations)?;
    app.get_revenue_engine()?
        .recommend_associated_items(&antecedent_uuids)
        .map_err(|error| app.map_revenue_error(error))
}

fn current_session_user_id(
    state: &AppState,
    session_token: &str,
) -> Result<String, AppError> {
    state.require_license()?;
    let mut sessions = state.sessions.lock().map_err(|_| AppError::Internal)?;
    let now = Instant::now();
    sessions.retain(|_, session| session.expires_at > now);
    let active = sessions
        .get_mut(session_token)
        .ok_or(AppError::InvalidCredentials)?;
    active.expires_at = now + SESSION_LIFETIME;
    Ok(active.user_id.clone())
}

pub fn open_waiting_room_window<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
) -> Result<tauri::WebviewWindow<R>, tauri::Error> {
    use tauri::Manager;

    if let Some(window) = app.get_webview_window("wabi-waiting-room") {
        window.show()?;
        window.set_focus()?;
        return Ok(window);
    }

    tauri::WebviewWindowBuilder::new(
        app,
        "wabi-waiting-room",
        tauri::WebviewUrl::App("index.html?display=waiting-room".into()),
    )
    .title("Wabi Waiting Room")
    .inner_size(1280.0, 720.0)
    .min_inner_size(800.0, 450.0)
    .build()
}

pub fn register_commands<R: tauri::Runtime>(
    builder: tauri::Builder<R>,
) -> tauri::Builder<R> {
    builder.invoke_handler(tauri::generate_handler![
        login_user,
        bootstrap_owner_user,
        logout_user,
        list_clients_page,
        get_business_mode_record,
        get_client_summary_record,
        find_clients_by_phone_record,
        find_clients_by_national_id_record,
        find_clients_by_email_record,
        search_clients,
        take_rfm_worker_messages,
        get_client_activity_record,
        record_client_activity,
        create_client_record,
        save_client_profile_record,
        get_client_profile_record,
        register_dlp_canary,
        create_scheduling_resource,
        create_service_blueprint,
        list_scheduling_resources,
        list_service_blueprints,
        find_optimal_appointment_slots,
        book_scheduled_appointment,
        list_scheduled_appointments,
        transition_scheduled_appointment,
        record_appointment_deposit,
        reschedule_appointment,
        enqueue_walkin_client,
        list_waiting_room_queue,
        set_walkin_queue_stage,
        estimate_waiting_room_times,
        verify_appointment_receipt_record,
        create_inventory_warehouse,
        create_inventory_supplier,
        list_inventory_warehouses,
        create_inventory_product,
        list_inventory_products,
        add_service_consumable_bom,
        receive_inventory_stock,
        deduct_inventory_stock,
        record_appointment_consumable_usage,
        return_inventory_to_batch,
        transfer_inventory_batch,
        list_inventory_batches,
        list_inventory_movements,
        forecast_inventory_replenishment,
        start_blind_inventory_stocktake,
        list_blind_inventory_stocktake_lines,
        record_blind_inventory_stocktake_count,
        finalize_blind_inventory_stocktake,
        scan_inventory_consumption_anomalies,
        list_inventory_forensic_alerts,
        list_inventory_scale_ports,
        start_inventory_scale_reader,
        get_inventory_scale_status,
        stop_inventory_scale_reader,
        create_pos_register,
        list_pos_registers,
        list_pos_products,
        list_pos_warehouses,
        configure_pos_seller,
        open_pos_session,
        list_open_pos_sessions,
        close_pos_session,
        create_pos_invoice,
        park_pos_cart,
        list_parked_pos_carts,
        recall_parked_pos_cart,
        discard_parked_pos_cart,
        verify_pos_invoice_chain,
        print_pos_invoice,
        calculate_pos_insurance_copay,
        calculate_pos_installments,
        list_accounting_accounts,
        create_accounting_account,
        get_accounting_rollup,
        create_accounting_cost_center,
        list_accounting_cost_centers,
        post_accounting_journal,
        get_accounting_financial_summary,
        get_accounting_cash_flow_report,
        get_cost_center_profitability,
        list_accounting_journals,
        submit_expense_voucher,
        list_expense_vouchers,
        approve_expense_voucher,
        post_expense_voucher,
        pay_expense_voucher,
        create_fixed_asset,
        list_fixed_assets,
        run_fixed_asset_depreciation,
        seal_accounting_period,
        verify_accounting_period,
        get_accounting_merkle_proof,
        get_executive_analytics_snapshot,
        refresh_executive_daily_rollup,
        record_staff_commission_accrual,
        simulate_executive_cash_flow,
        evaluate_three_way_match,
        create_three_way_match,
        rank_procurement_suppliers,
        calculate_client_cohort_survival,
        calculate_markov_client_lifetime_value,
        classify_inventory_service_demand,
        list_unreconciled_bank_candidates,
        reconcile_bank_statement_subset,
        get_accounting_benford_report,
        post_pos_invoice_to_ledger,
        post_inventory_movement_to_ledger,
        solve_reciprocal_cost_center_allocation,
        record_accounting_ar_receipt,
        list_revenue_package_blueprints,
        create_revenue_package_blueprint,
        issue_revenue_package_wallet,
        list_client_package_wallets,
        redeem_revenue_package_units,
        refund_revenue_package_wallet,
        issue_revenue_voucher,
        redeem_revenue_voucher,
        solve_revenue_promotions,
        create_revenue_promotion_rule,
        list_revenue_promotion_rules,
        calculate_revenue_yield_price,
        apply_revenue_loyalty_event,
        get_revenue_loyalty_wallet,
        refresh_revenue_association_rules,
        recommend_revenue_associated_items
    ])
}
