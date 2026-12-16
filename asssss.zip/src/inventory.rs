use crate::database::DatabaseState;
use chacha20poly1305::{
    aead::{Aead, Payload},
    ChaCha20Poly1305, KeyInit, Nonce,
};
use hkdf::Hkdf;
use rand::{rngs::OsRng, RngCore};
use rusqlite::{params, Connection, OptionalExtension, Transaction};
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use std::{
    collections::{BTreeMap, HashMap},
    io::{ErrorKind, Read},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{self, RecvTimeoutError, Sender},
        Arc, Mutex,
    },
    thread::{self, JoinHandle},
    time::Duration,
};
use subtle::ConstantTimeEq;
use thiserror::Error;
use uuid::Uuid;
use zeroize::Zeroizing;

pub const INVENTORY_SCALE: i64 = 1_000_000;
const DEFAULT_SERVICE_LEVEL: f64 = 0.99;
const MAX_FORECAST_HISTORY: usize = 10_000;

#[derive(Debug, Error)]
pub enum InventoryError {
    #[error("inventory input is invalid")]
    InvalidInput,
    #[error("inventory record was not found")]
    NotFound,
    #[error("insufficient released and unexpired stock is available")]
    InsufficientStock,
    #[error("the inventory ledger failed cryptographic or balance verification")]
    IntegrityViolation,
    #[error("inventory operations are locked after an integrity failure")]
    LockedDown,
    #[error("the local database operation failed")]
    Database,
    #[error("the inventory integrity worker could not be started")]
    WorkerStart,
    #[error("the scale connection or reading failed: {0}")]
    Scale(String),
}

impl From<rusqlite::Error> for InventoryError {
    fn from(_: rusqlite::Error) -> Self {
        Self::Database
    }
}

pub(crate) fn app_error(error: InventoryError) -> crate::AppError {
    match error {
        InventoryError::InvalidInput => crate::AppError::InvalidInput,
        InventoryError::NotFound => crate::AppError::InventoryRecordNotFound,
        InventoryError::InsufficientStock => crate::AppError::InsufficientInventory,
        InventoryError::IntegrityViolation | InventoryError::LockedDown => {
            crate::AppError::IntegrityViolation
        }
        InventoryError::Database => crate::AppError::DatabaseUnavailable,
        InventoryError::WorkerStart | InventoryError::Scale(_) => crate::AppError::Internal,
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ProductNature {
    RetailGood,
    ServiceConsumable,
    DualUse,
    MedicalControlled,
    KitBundle,
}

impl ProductNature {
    fn as_db(self) -> &'static str {
        match self {
            Self::RetailGood => "retail_good",
            Self::ServiceConsumable => "service_consumable",
            Self::DualUse => "dual_use",
            Self::MedicalControlled => "medical_controlled",
            Self::KitBundle => "kit_bundle",
        }
    }

    fn uses_fefo(self) -> bool {
        !matches!(self, Self::RetailGood)
    }

    fn requires_expiry(self) -> bool {
        matches!(self, Self::ServiceConsumable | Self::MedicalControlled)
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum UnitOfMeasure {
    Piece,
    Gram,
    Milliliter,
    Milligram,
    InternationalUnit,
}

impl UnitOfMeasure {
    fn as_db(self) -> &'static str {
        match self {
            Self::Piece => "piece",
            Self::Gram => "gram",
            Self::Milliliter => "milliliter",
            Self::Milligram => "milligram",
            Self::InternationalUnit => "international_unit",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UnitConversion {
    pub unit: UnitOfMeasure,
    pub to_base_factor_micros: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewProduct {
    pub sku: String,
    pub gs1_gtin: Option<String>,
    pub name: String,
    pub category_uuid: Option<String>,
    pub item_nature: ProductNature,
    pub base_unit_of_measure: UnitOfMeasure,
    pub conversion_matrix: Vec<UnitConversion>,
    pub tax_rate_micros: i64,
    pub minimum_margin_micros: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct ProductSummary {
    pub product_uuid: String,
    pub sku: String,
    pub gs1_gtin: Option<String>,
    pub name: String,
    pub item_nature: ProductNature,
    pub base_unit_of_measure: UnitOfMeasure,
    pub on_hand_qty_micros: i64,
    pub moving_average_cost_micros: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewWarehouse {
    pub warehouse_code: String,
    pub name: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct WarehouseSummary {
    pub warehouse_uuid: String,
    pub warehouse_code: String,
    pub name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewSupplier {
    pub supplier_code: String,
    pub name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewServiceBom {
    pub service_uuid: String,
    pub product_uuid: String,
    pub standard_consumption_qty_micros: i64,
    pub waste_tolerance_percentage_micros: i64,
    pub is_mandatory: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReceiveStock {
    pub product_uuid: String,
    pub warehouse_uuid: String,
    pub supplier_uuid: Option<String>,
    pub lot_number: String,
    pub manufacture_epoch: Option<i64>,
    pub expiry_epoch: Option<i64>,
    pub quantity_micros: i64,
    pub unit_invoice_cost_micros: i64,
    pub landed_cost_allocation_micros: i64,
    #[serde(default)]
    pub performed_by_user_uuid: String,
    pub reference_document_uuid: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StockMovementType {
    PurchaseReceipt,
    SaleDeduction,
    ServiceBackbarConsumption,
    ReturnIn,
    ReturnOut,
    ShrinkageAdjustment,
    Transfer,
}

impl StockMovementType {
    fn as_db(&self) -> &'static str {
        match self {
            Self::PurchaseReceipt => "purchase_receipt",
            Self::SaleDeduction => "sale_deduction",
            Self::ServiceBackbarConsumption => "service_backbar_consumption",
            Self::ReturnIn => "return_in",
            Self::ReturnOut => "return_out",
            Self::ShrinkageAdjustment => "shrinkage_adjustment",
            Self::Transfer => "transfer",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeductStock {
    pub product_uuid: String,
    pub warehouse_uuid: String,
    pub quantity_micros: i64,
    pub movement_type: StockMovementType,
    pub reference_document_uuid: Option<String>,
    #[serde(default)]
    pub performed_by_user_uuid: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServiceConsumption {
    pub appointment_uuid: String,
    pub product_uuid: String,
    pub quantity_micros: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct InventoryBatchSummary {
    pub batch_uuid: String,
    pub product_uuid: String,
    pub warehouse_uuid: String,
    pub lot_number: String,
    pub manufacture_epoch: Option<i64>,
    pub expiry_epoch: Option<i64>,
    pub remaining_qty_micros: i64,
    pub unit_acquisition_cost_micros: i64,
    pub quarantine_status: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct StockMovementSummary {
    pub movement_uuid: String,
    pub sequence_id: i64,
    pub product_uuid: String,
    pub batch_uuid: String,
    pub movement_type: String,
    pub delta_qty_micros: i64,
    pub moving_average_cost_snapshot_micros: i64,
    pub reference_document_uuid: Option<String>,
    pub performed_by_user_uuid: String,
    pub timestamp_epoch_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ForecastRequest {
    pub product_uuid: String,
    pub daily_demand_micros: Vec<i64>,
    pub season_length: usize,
    pub alpha: f64,
    pub beta: f64,
    pub gamma: f64,
    pub mean_lead_time_days: f64,
    pub lead_time_std_days: f64,
    pub annual_demand_micros: i64,
    pub order_cost_micros: i64,
    pub annual_holding_cost_per_unit_micros: i64,
    pub supplier_uuid: Option<String>,
    #[serde(default)]
    pub created_by_user_uuid: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct InventoryForecast {
    pub forecast_next_day_micros: i64,
    pub mean_daily_demand_micros: i64,
    pub daily_demand_std_dev_micros: i64,
    pub safety_stock_micros: i64,
    pub reorder_point_micros: i64,
    pub economic_order_qty_micros: i64,
    pub available_qty_micros: i64,
    pub purchase_order_uuid: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ForecastParameters {
    pub alpha: f64,
    pub beta: f64,
    pub gamma: f64,
    pub season_length: usize,
}

#[derive(Debug, Clone, Copy, Serialize)]
pub struct ReorderMetrics {
    pub mean_daily_demand: f64,
    pub daily_demand_std_dev: f64,
    pub safety_stock: f64,
    pub reorder_point: f64,
    pub economic_order_quantity: f64,
    pub z_score: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewStocktake {
    pub warehouse_uuid: String,
    pub created_by_user_uuid: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct StocktakeLine {
    pub batch_uuid: String,
    pub product_uuid: String,
    pub sku: String,
    pub product_name: String,
    pub lot_number: String,
    pub base_unit_of_measure: UnitOfMeasure,
    pub counted_qty_micros: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AnomalyAlert {
    pub alert_uuid: String,
    pub service_uuid: String,
    pub staff_user_uuid: String,
    pub product_uuid: String,
    pub actual_qty_micros: i64,
    pub median_qty_micros: i64,
    pub median_absolute_deviation_micros: i64,
    pub modified_z_score: f64,
    pub latest_sequence_id: i64,
    pub created_at_epoch_ms: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct ScalePortInfo {
    pub port_name: String,
    pub description: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScaleReading {
    pub quantity_micros: i64,
    pub unit: String,
    pub captured_at_epoch_ms: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct ScaleStatus {
    pub connected: bool,
    pub latest_reading: Option<ScaleReading>,
    pub last_error: Option<String>,
}

struct ScaleReader {
    stop: Sender<()>,
    thread: Option<JoinHandle<()>>,
}

impl Drop for ScaleReader {
    fn drop(&mut self) {
        let _ = self.stop.send(());
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

#[derive(Clone)]
pub struct InventoryEngine {
    database: DatabaseState,
    ledger_key: Arc<Zeroizing<[u8; 32]>>,
    alert_key: Arc<Zeroizing<[u8; 32]>>,
    lockdown: Arc<AtomicBool>,
    scale_reader: Arc<Mutex<Option<ScaleReader>>>,
    scale_status: Arc<Mutex<ScaleStatus>>,
}

impl InventoryEngine {
    pub(crate) fn new(
        database: DatabaseState,
        database_key: &[u8; 32],
        lockdown: Arc<AtomicBool>,
    ) -> Result<Self, InventoryError> {
        let hkdf = Hkdf::<Sha256>::new(Some(b"Wabi inventory key derivation v1"), database_key);
        let mut ledger_key = Zeroizing::new([0_u8; 32]);
        let mut alert_key = Zeroizing::new([0_u8; 32]);
        hkdf.expand(b"wabi/stock-ledger/blake3-keyed/v1", &mut *ledger_key)
            .map_err(|_| InventoryError::InvalidInput)?;
        hkdf.expand(b"wabi/forensic-alerts/chacha20poly1305/v1", &mut *alert_key)
            .map_err(|_| InventoryError::InvalidInput)?;

        let engine = Self {
            database,
            ledger_key: Arc::new(ledger_key),
            alert_key: Arc::new(alert_key),
            lockdown,
            scale_reader: Arc::new(Mutex::new(None)),
            scale_status: Arc::new(Mutex::new(ScaleStatus {
                connected: false,
                latest_reading: None,
                last_error: None,
            })),
        };
        match engine.verify_ledger_chain() {
            Ok(()) => {}
            Err(InventoryError::IntegrityViolation) => {
                engine.lockdown.store(true, Ordering::Release);
            }
            Err(error) => return Err(error),
        }
        Ok(engine)
    }

    pub(crate) fn start_integrity_worker(
        &self,
        interval: Duration,
    ) -> Result<InventoryIntegrityWorker, InventoryError> {
        InventoryIntegrityWorker::start(
            self.database.clone(),
            Arc::clone(&self.ledger_key),
            Arc::clone(&self.lockdown),
            interval,
        )
    }

    pub(crate) fn shares_database(&self, database: &DatabaseState) -> bool {
        Arc::ptr_eq(&self.database.connection, &database.connection)
    }

    pub fn is_locked_down(&self) -> bool {
        self.lockdown.load(Ordering::Acquire)
    }

    fn ensure_available(&self) -> Result<(), InventoryError> {
        if self.is_locked_down() {
            return Err(InventoryError::LockedDown);
        }
        Ok(())
    }

    pub fn create_warehouse(&self, input: NewWarehouse) -> Result<String, InventoryError> {
        self.ensure_available()?;
        if input.warehouse_code.trim().is_empty()
            || input.warehouse_code.len() > 80
            || input.name.trim().is_empty()
            || input.name.len() > 160
        {
            return Err(InventoryError::InvalidInput);
        }
        let id = Uuid::new_v4().to_string();
        let connection = self
            .database
            .connection
            .lock()
            .map_err(|_| InventoryError::Database)?;
        connection.execute(
            "INSERT INTO wabi_warehouses (warehouse_uuid, warehouse_code, name)
             VALUES (?1, ?2, ?3)",
            params![id, input.warehouse_code.trim(), input.name.trim()],
        )?;
        Ok(id)
    }

    pub fn list_warehouses(&self) -> Result<Vec<WarehouseSummary>, InventoryError> {
        self.ensure_available()?;
        let connection = self
            .database
            .connection
            .lock()
            .map_err(|_| InventoryError::Database)?;
        let mut statement = connection.prepare(
            "SELECT warehouse_uuid, warehouse_code, name FROM wabi_warehouses
             WHERE is_active = 1 ORDER BY name COLLATE NOCASE",
        )?;
        let rows = statement.query_map([], |row| {
            Ok(WarehouseSummary {
                warehouse_uuid: row.get(0)?,
                warehouse_code: row.get(1)?,
                name: row.get(2)?,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(InventoryError::from)
    }

    pub fn create_supplier(&self, input: NewSupplier) -> Result<String, InventoryError> {
        self.ensure_available()?;
        if input.supplier_code.trim().is_empty()
            || input.supplier_code.len() > 80
            || input.name.trim().is_empty()
            || input.name.len() > 160
        {
            return Err(InventoryError::InvalidInput);
        }
        let id = Uuid::new_v4().to_string();
        let connection = self
            .database
            .connection
            .lock()
            .map_err(|_| InventoryError::Database)?;
        connection.execute(
            "INSERT INTO wabi_suppliers (supplier_uuid, supplier_code, name)
             VALUES (?1, ?2, ?3)",
            params![id, input.supplier_code.trim(), input.name.trim()],
        )?;
        Ok(id)
    }

    pub fn create_product(&self, input: NewProduct) -> Result<String, InventoryError> {
        self.ensure_available()?;
        validate_product(&input)?;
        let id = Uuid::new_v4().to_string();
        let matrix = serde_json::to_string(&input.conversion_matrix)
            .map_err(|_| InventoryError::InvalidInput)?;
        let connection = self
            .database
            .connection
            .lock()
            .map_err(|_| InventoryError::Database)?;
        connection.execute(
            "INSERT INTO wabi_products (
                product_uuid, sku, gs1_gtin, name, category_uuid, item_nature,
                base_unit_of_measure, conversion_matrix_json, tax_rate_micros,
                minimum_margin_micros, created_at_epoch_ms, updated_at_epoch_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?11)",
            params![
                id,
                input.sku.trim(),
                input.gs1_gtin,
                input.name.trim(),
                input.category_uuid,
                input.item_nature.as_db(),
                input.base_unit_of_measure.as_db(),
                matrix,
                input.tax_rate_micros,
                input.minimum_margin_micros,
                now_epoch_ms()
            ],
        )?;
        Ok(id)
    }

    pub fn list_products(&self, limit: u32, offset: u32) -> Result<Vec<ProductSummary>, InventoryError> {
        self.ensure_available()?;
        if !(1..=500).contains(&limit) {
            return Err(InventoryError::InvalidInput);
        }
        let connection = self
            .database
            .connection
            .lock()
            .map_err(|_| InventoryError::Database)?;
        let mut statement = connection.prepare(
            "SELECT product_uuid, sku, gs1_gtin, name, item_nature,
                    base_unit_of_measure, on_hand_qty_micros,
                    moving_average_cost_micros
             FROM wabi_products WHERE is_active = 1
             ORDER BY name COLLATE NOCASE LIMIT ?1 OFFSET ?2",
        )?;
        let rows = statement.query_map(params![limit, offset], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, Option<String>>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
                row.get::<_, String>(5)?,
                row.get::<_, i64>(6)?,
                row.get::<_, i64>(7)?,
            ))
        })?;
        rows.map(|row| {
            let (product_uuid, sku, gs1_gtin, name, nature, unit, quantity, cost) = row?;
            Ok(ProductSummary {
                product_uuid,
                sku,
                gs1_gtin,
                name,
                item_nature: parse_nature(&nature)?,
                base_unit_of_measure: parse_unit(&unit)?,
                on_hand_qty_micros: quantity,
                moving_average_cost_micros: cost,
            })
        })
        .collect()
    }

    pub fn add_service_bom(&self, input: NewServiceBom) -> Result<String, InventoryError> {
        self.ensure_available()?;
        parse_uuid(&input.service_uuid)?;
        parse_uuid(&input.product_uuid)?;
        if input.standard_consumption_qty_micros <= 0
            || !(0..=INVENTORY_SCALE).contains(&input.waste_tolerance_percentage_micros)
        {
            return Err(InventoryError::InvalidInput);
        }
        let id = Uuid::new_v4().to_string();
        let connection = self
            .database
            .connection
            .lock()
            .map_err(|_| InventoryError::Database)?;
        connection.execute(
            "INSERT INTO wabi_service_bom (
                bom_uuid, service_uuid, product_uuid, standard_consumption_qty_micros,
                waste_tolerance_percentage_micros, is_mandatory
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                id,
                input.service_uuid,
                input.product_uuid,
                input.standard_consumption_qty_micros,
                input.waste_tolerance_percentage_micros,
                input.is_mandatory
            ],
        )?;
        Ok(id)
    }

    pub fn receive_stock(&self, input: ReceiveStock) -> Result<String, InventoryError> {
        self.ensure_available()?;
        validate_receipt(&input)?;
        let mut connection = self
            .database
            .connection
            .lock()
            .map_err(|_| InventoryError::Database)?;
        let transaction =
            connection.transaction_with_behavior(rusqlite::TransactionBehavior::Exclusive)?;
        ensure_no_active_stocktake(&transaction, Some(&input.warehouse_uuid))?;
        let (nature, old_qty, old_cost, active): (String, i64, i64, i64) = transaction
            .query_row(
                "SELECT item_nature, on_hand_qty_micros,
                        moving_average_cost_micros, is_active
                 FROM wabi_products WHERE product_uuid = ?1",
                [&input.product_uuid],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .optional()?
            .ok_or(InventoryError::NotFound)?;
        if active != 1
            || (parse_nature(&nature)?.requires_expiry() && input.expiry_epoch.is_none())
        {
            return Err(InventoryError::InvalidInput);
        }
        let landed_per_unit = i128::from(input.landed_cost_allocation_micros)
            .checked_mul(i128::from(INVENTORY_SCALE))
            .ok_or(InventoryError::InvalidInput)?
            / i128::from(input.quantity_micros);
        let unit_cost = i128::from(input.unit_invoice_cost_micros)
            .checked_add(landed_per_unit)
            .ok_or(InventoryError::InvalidInput)?;
        let unit_cost = i64::try_from(unit_cost).map_err(|_| InventoryError::InvalidInput)?;
        let new_qty = old_qty
            .checked_add(input.quantity_micros)
            .ok_or(InventoryError::InvalidInput)?;
        let new_cost = weighted_average_cost(old_qty, old_cost, input.quantity_micros, unit_cost)?;
        let batch_uuid = Uuid::new_v4().to_string();
        let now = now_epoch_ms();
        transaction.execute(
            "INSERT INTO wabi_inventory_batches (
                batch_uuid, product_uuid, warehouse_uuid, supplier_uuid, lot_number,
                manufacture_epoch, expiry_epoch, initial_qty_micros,
                remaining_qty_micros, unit_acquisition_cost_micros,
                landed_cost_allocation_micros, received_at_epoch_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?8, ?9, ?10, ?11)",
            params![
                batch_uuid,
                input.product_uuid,
                input.warehouse_uuid,
                input.supplier_uuid,
                input.lot_number.trim(),
                input.manufacture_epoch,
                input.expiry_epoch,
                input.quantity_micros,
                unit_cost,
                input.landed_cost_allocation_micros,
                now
            ],
        )?;
        transaction.execute(
            "UPDATE wabi_products
             SET on_hand_qty_micros = ?1, moving_average_cost_micros = ?2,
                 updated_at_epoch_ms = ?3
             WHERE product_uuid = ?4",
            params![new_qty, new_cost, now, input.product_uuid],
        )?;
        self.append_movement(
            &transaction,
            MovementInput {
                product_uuid: &input.product_uuid,
                batch_uuid: &batch_uuid,
                movement_type: "purchase_receipt",
                delta_qty_micros: input.quantity_micros,
                cost_snapshot_micros: new_cost,
                reference_document_uuid: input.reference_document_uuid.as_deref(),
                performed_by_user_uuid: &input.performed_by_user_uuid,
                timestamp_epoch_ms: now,
            },
        )?;
        transaction.commit()?;
        Ok(batch_uuid)
    }

    pub fn deduct_stock(&self, input: DeductStock) -> Result<Vec<String>, InventoryError> {
        self.ensure_available()?;
        parse_uuid(&input.product_uuid)?;
        parse_uuid(&input.warehouse_uuid)?;
        parse_uuid(&input.performed_by_user_uuid)?;
        if input.quantity_micros <= 0
            || !matches!(
                input.movement_type,
                StockMovementType::SaleDeduction
                    | StockMovementType::ReturnOut
                    | StockMovementType::ShrinkageAdjustment
            )
        {
            return Err(InventoryError::InvalidInput);
        }
        if let Some(reference) = &input.reference_document_uuid {
            parse_uuid(reference)?;
        }
        let mut connection = self
            .database
            .connection
            .lock()
            .map_err(|_| InventoryError::Database)?;
        let transaction =
            connection.transaction_with_behavior(rusqlite::TransactionBehavior::Exclusive)?;
        let batches = self.deduct_product_tx(
            &transaction,
            &input.product_uuid,
            Some(&input.warehouse_uuid),
            input.quantity_micros,
            input.movement_type.as_db(),
            input.reference_document_uuid.as_deref(),
            &input.performed_by_user_uuid,
            now_epoch_ms(),
        )?;
        transaction.commit()?;
        Ok(batches)
    }

    pub fn return_to_batch(
        &self,
        batch_uuid: &str,
        quantity_micros: i64,
        actor_user_uuid: &str,
        reference_document_uuid: Option<&str>,
    ) -> Result<(), InventoryError> {
        self.ensure_available()?;
        parse_uuid(batch_uuid)?;
        parse_uuid(actor_user_uuid)?;
        if quantity_micros <= 0 {
            return Err(InventoryError::InvalidInput);
        }
        let mut connection = self
            .database
            .connection
            .lock()
            .map_err(|_| InventoryError::Database)?;
        let transaction =
            connection.transaction_with_behavior(rusqlite::TransactionBehavior::Exclusive)?;
        let (product_uuid, warehouse_uuid, remaining, batch_cost, expiry):
            (String, String, i64, i64, Option<i64>) =
            transaction
                .query_row(
                    "SELECT product_uuid, warehouse_uuid, remaining_qty_micros,
                            unit_acquisition_cost_micros, expiry_epoch
                     FROM wabi_inventory_batches
                     WHERE batch_uuid = ?1 AND quarantine_status = 'released'",
                    [batch_uuid],
                    |row| {
                        Ok((
                            row.get(0)?,
                            row.get(1)?,
                            row.get(2)?,
                            row.get(3)?,
                            row.get(4)?,
                        ))
                    },
                )
                .optional()?
                .ok_or(InventoryError::NotFound)?;
        ensure_no_active_stocktake(&transaction, Some(&warehouse_uuid))?;
        if expiry.is_some_and(|timestamp| timestamp <= now_epoch_ms() / 1000) {
            return Err(InventoryError::InvalidInput);
        }
        let (old_qty, old_cost): (i64, i64) = transaction.query_row(
            "SELECT on_hand_qty_micros, moving_average_cost_micros
             FROM wabi_products WHERE product_uuid = ?1",
            [&product_uuid],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        let new_qty = old_qty
            .checked_add(quantity_micros)
            .ok_or(InventoryError::InvalidInput)?;
        let new_cost = weighted_average_cost(old_qty, old_cost, quantity_micros, batch_cost)?;
        let new_batch_qty = remaining
            .checked_add(quantity_micros)
            .ok_or(InventoryError::InvalidInput)?;
        let now = now_epoch_ms();
        transaction.execute(
            "UPDATE wabi_inventory_batches SET remaining_qty_micros = ?1 WHERE batch_uuid = ?2",
            params![new_batch_qty, batch_uuid],
        )?;
        transaction.execute(
            "UPDATE wabi_products
             SET on_hand_qty_micros = ?1, moving_average_cost_micros = ?2,
                 updated_at_epoch_ms = ?3 WHERE product_uuid = ?4",
            params![new_qty, new_cost, now, product_uuid],
        )?;
        self.append_movement(
            &transaction,
            MovementInput {
                product_uuid: &product_uuid,
                batch_uuid,
                movement_type: "return_in",
                delta_qty_micros: quantity_micros,
                cost_snapshot_micros: new_cost,
                reference_document_uuid,
                performed_by_user_uuid: actor_user_uuid,
                timestamp_epoch_ms: now,
            },
        )?;
        transaction.commit()?;
        Ok(())
    }

    pub fn list_batches(
        &self,
        product_uuid: &str,
        warehouse_uuid: Option<&str>,
    ) -> Result<Vec<InventoryBatchSummary>, InventoryError> {
        self.ensure_available()?;
        parse_uuid(product_uuid)?;
        if let Some(warehouse) = warehouse_uuid {
            parse_uuid(warehouse)?;
        }
        let connection = self
            .database
            .connection
            .lock()
            .map_err(|_| InventoryError::Database)?;
        let mut statement = connection.prepare(
            "SELECT batch_uuid, product_uuid, warehouse_uuid, lot_number,
                    manufacture_epoch, expiry_epoch, remaining_qty_micros,
                    unit_acquisition_cost_micros, quarantine_status
             FROM wabi_inventory_batches
             WHERE product_uuid = ?1 AND (?2 IS NULL OR warehouse_uuid = ?2)
             ORDER BY CASE WHEN expiry_epoch IS NULL THEN 1 ELSE 0 END,
                      expiry_epoch, received_at_epoch_ms",
        )?;
        let rows = statement.query_map(params![product_uuid, warehouse_uuid], |row| {
            Ok(InventoryBatchSummary {
                batch_uuid: row.get(0)?,
                product_uuid: row.get(1)?,
                warehouse_uuid: row.get(2)?,
                lot_number: row.get(3)?,
                manufacture_epoch: row.get(4)?,
                expiry_epoch: row.get(5)?,
                remaining_qty_micros: row.get(6)?,
                unit_acquisition_cost_micros: row.get(7)?,
                quarantine_status: row.get(8)?,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(InventoryError::from)
    }

    pub fn list_movements(
        &self,
        product_uuid: &str,
        limit: u32,
    ) -> Result<Vec<StockMovementSummary>, InventoryError> {
        self.ensure_available()?;
        parse_uuid(product_uuid)?;
        if !(1..=1000).contains(&limit) {
            return Err(InventoryError::InvalidInput);
        }
        let connection = self
            .database
            .connection
            .lock()
            .map_err(|_| InventoryError::Database)?;
        let mut statement = connection.prepare(
            "SELECT movement_uuid, sequence_id, product_uuid, batch_uuid, movement_type,
                    delta_qty_micros, moving_average_cost_snapshot_micros,
                    reference_document_uuid, performed_by_user_uuid, timestamp_epoch_ms
             FROM wabi_stock_movements WHERE product_uuid = ?1
             ORDER BY sequence_id DESC LIMIT ?2",
        )?;
        let rows = statement.query_map(params![product_uuid, limit], |row| {
            Ok(StockMovementSummary {
                movement_uuid: row.get(0)?,
                sequence_id: row.get(1)?,
                product_uuid: row.get(2)?,
                batch_uuid: row.get(3)?,
                movement_type: row.get(4)?,
                delta_qty_micros: row.get(5)?,
                moving_average_cost_snapshot_micros: row.get(6)?,
                reference_document_uuid: row.get(7)?,
                performed_by_user_uuid: row.get(8)?,
                timestamp_epoch_ms: row.get(9)?,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(InventoryError::from)
    }

    fn append_movement(
        &self,
        transaction: &Transaction<'_>,
        input: MovementInput<'_>,
    ) -> Result<String, InventoryError> {
        if input.delta_qty_micros == 0 || input.cost_snapshot_micros < 0 {
            return Err(InventoryError::InvalidInput);
        }
        let previous: Option<(i64, Vec<u8>)> = transaction
            .query_row(
                "SELECT sequence_id, cryptographic_row_mac
                 FROM wabi_stock_movements ORDER BY sequence_id DESC LIMIT 1",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let sequence_id = previous
            .as_ref()
            .map_or(Ok(1), |(sequence, _)| sequence.checked_add(1).ok_or(InventoryError::IntegrityViolation))?;
        let previous_hash = previous.map(|(_, hash)| hash);
        let previous_hash_array = previous_hash
            .as_deref()
            .map(|bytes| <[u8; 32]>::try_from(bytes).map_err(|_| InventoryError::IntegrityViolation))
            .transpose()?;
        let movement_uuid = Uuid::new_v4().to_string();
        let payload = movement_payload(
            &movement_uuid,
            sequence_id,
            &input,
            previous_hash_array.as_ref(),
        );
        let mac = blake3::keyed_hash(&**self.ledger_key, &payload);
        transaction.execute(
            "INSERT INTO wabi_stock_movements (
                movement_uuid, sequence_id, product_uuid, batch_uuid, movement_type,
                delta_qty_micros, moving_average_cost_snapshot_micros,
                reference_document_uuid, performed_by_user_uuid, timestamp_epoch_ms,
                previous_movement_hash, cryptographic_row_mac
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
            params![
                movement_uuid,
                sequence_id,
                input.product_uuid,
                input.batch_uuid,
                input.movement_type,
                input.delta_qty_micros,
                input.cost_snapshot_micros,
                input.reference_document_uuid,
                input.performed_by_user_uuid,
                input.timestamp_epoch_ms,
                previous_hash_array.as_ref().map(|hash| hash.as_slice()),
                mac.as_bytes().as_slice()
            ],
        )?;
        Ok(movement_uuid)
    }

    pub(crate) fn deduct_product_tx(
        &self,
        transaction: &Transaction<'_>,
        product_uuid: &str,
        warehouse_uuid: Option<&str>,
        quantity_micros: i64,
        movement_type: &str,
        reference_document_uuid: Option<&str>,
        performed_by_user_uuid: &str,
        timestamp_epoch_ms: i64,
    ) -> Result<Vec<String>, InventoryError> {
        Ok(self
            .deduct_product_allocations_tx(
                transaction,
                product_uuid,
                warehouse_uuid,
                quantity_micros,
                movement_type,
                reference_document_uuid,
                performed_by_user_uuid,
                timestamp_epoch_ms,
            )?
            .into_iter()
            .map(|(batch_uuid, _)| batch_uuid)
            .collect())
    }

    pub(crate) fn deduct_product_allocations_tx(
        &self,
        transaction: &Transaction<'_>,
        product_uuid: &str,
        warehouse_uuid: Option<&str>,
        quantity_micros: i64,
        movement_type: &str,
        reference_document_uuid: Option<&str>,
        performed_by_user_uuid: &str,
        timestamp_epoch_ms: i64,
    ) -> Result<Vec<(String, i64)>, InventoryError> {
        ensure_no_active_stocktake(transaction, warehouse_uuid)?;
        let (nature, on_hand, moving_average_cost, active): (String, i64, i64, i64) =
            transaction
                .query_row(
                    "SELECT item_nature, on_hand_qty_micros,
                            moving_average_cost_micros, is_active
                     FROM wabi_products WHERE product_uuid = ?1",
                    [product_uuid],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
                )
                .optional()?
                .ok_or(InventoryError::NotFound)?;
        if active != 1 || on_hand < quantity_micros {
            return Err(InventoryError::InsufficientStock);
        }
        let fefo = parse_nature(&nature)?.uses_fefo();
        let require_expiry = parse_nature(&nature)?.requires_expiry();
        let mut statement = transaction.prepare(
            "SELECT batch_uuid, remaining_qty_micros
             FROM wabi_inventory_batches
             WHERE product_uuid = ?1
               AND (?2 IS NULL OR warehouse_uuid = ?2)
               AND quarantine_status = 'released'
               AND remaining_qty_micros > 0
               AND (expiry_epoch IS NULL OR expiry_epoch > ?3)
               AND (?4 = 0 OR expiry_epoch IS NOT NULL)
             ORDER BY
               CASE WHEN ?5 = 1 AND expiry_epoch IS NULL THEN 1 ELSE 0 END,
               CASE WHEN ?5 = 1 THEN expiry_epoch ELSE received_at_epoch_ms END,
               received_at_epoch_ms, batch_uuid",
        )?;
        let candidates = statement
            .query_map(
                params![
                    product_uuid,
                    warehouse_uuid,
                    timestamp_epoch_ms / 1000,
                        if require_expiry { 1_i64 } else { 0_i64 },
                        if fefo { 1_i64 } else { 0_i64 }
                ],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?)),
            )?
            .collect::<Result<Vec<_>, _>>()?;
        let available = candidates.iter().try_fold(0_i64, |sum, (_, quantity)| {
            sum.checked_add(*quantity).ok_or(InventoryError::IntegrityViolation)
        })?;
        if available < quantity_micros {
            return Err(InventoryError::InsufficientStock);
        }

        let mut needed = quantity_micros;
        let mut depleted = Vec::new();
        for (batch_uuid, remaining) in candidates {
            if needed == 0 {
                break;
            }
            let taken = needed.min(remaining);
            let updated = remaining
                .checked_sub(taken)
                .ok_or(InventoryError::IntegrityViolation)?;
            transaction.execute(
                "UPDATE wabi_inventory_batches
                 SET remaining_qty_micros = ?1 WHERE batch_uuid = ?2",
                params![updated, batch_uuid],
            )?;
            let signed_delta = taken
                .checked_neg()
                .ok_or(InventoryError::InvalidInput)?;
            self.append_movement(
                transaction,
                MovementInput {
                    product_uuid,
                    batch_uuid: &batch_uuid,
                    movement_type,
                    delta_qty_micros: signed_delta,
                    cost_snapshot_micros: moving_average_cost,
                    reference_document_uuid,
                    performed_by_user_uuid,
                    timestamp_epoch_ms,
                },
            )?;
            needed -= taken;
            depleted.push((batch_uuid, taken));
        }
        if needed != 0 {
            return Err(InventoryError::IntegrityViolation);
        }
        transaction.execute(
            "UPDATE wabi_products
             SET on_hand_qty_micros = on_hand_qty_micros - ?1,
                 updated_at_epoch_ms = ?2
             WHERE product_uuid = ?3 AND on_hand_qty_micros >= ?1",
            params![quantity_micros, timestamp_epoch_ms, product_uuid],
        )?;
        if transaction.changes() != 1 {
            return Err(InventoryError::IntegrityViolation);
        }
        Ok(depleted)
    }

    pub fn record_service_consumption(
        &self,
        appointment_uuid: &str,
        product_uuid: &str,
        quantity_micros: i64,
        actor_user_uuid: &str,
    ) -> Result<Vec<String>, InventoryError> {
        self.ensure_available()?;
        parse_uuid(appointment_uuid)?;
        parse_uuid(product_uuid)?;
        parse_uuid(actor_user_uuid)?;
        if quantity_micros <= 0 {
            return Err(InventoryError::InvalidInput);
        }
        let mut connection = self
            .database
            .connection
            .lock()
            .map_err(|_| InventoryError::Database)?;
        let transaction =
            connection.transaction_with_behavior(rusqlite::TransactionBehavior::Exclusive)?;
        let (service_uuid, status): (String, String) = transaction
            .query_row(
                "SELECT service_uuid, status_state_machine
                 FROM wabi_appointments WHERE appointment_uuid = ?1",
                [appointment_uuid],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?
            .ok_or(InventoryError::NotFound)?;
        if status != "in_progress" {
            return Err(InventoryError::InvalidInput);
        }
        let is_bom_product: bool = transaction.query_row(
            "SELECT EXISTS(SELECT 1 FROM wabi_service_bom
             WHERE service_uuid = ?1 AND product_uuid = ?2)",
            params![service_uuid, product_uuid],
            |row| row.get(0),
        )?;
        if !is_bom_product {
            return Err(InventoryError::NotFound);
        }
        let already_recorded: bool = transaction.query_row(
            "SELECT EXISTS(SELECT 1 FROM wabi_stock_movements
             WHERE movement_type = 'service_backbar_consumption'
               AND reference_document_uuid = ?1 AND product_uuid = ?2)",
            params![appointment_uuid, product_uuid],
            |row| row.get(0),
        )?;
        if already_recorded {
            return Err(InventoryError::InvalidInput);
        }
        let batches = self.deduct_product_tx(
            &transaction,
            product_uuid,
            None,
            quantity_micros,
            "service_backbar_consumption",
            Some(appointment_uuid),
            actor_user_uuid,
            now_epoch_ms(),
        )?;
        transaction.commit()?;
        Ok(batches)
    }

    pub(crate) fn backflush_appointment_tx(
        &self,
        transaction: &Transaction<'_>,
        appointment_uuid: &str,
        actor_user_uuid: &str,
        timestamp_epoch_ms: i64,
    ) -> Result<(), InventoryError> {
        self.ensure_available()?;
        let service_uuid: String = transaction
            .query_row(
                "SELECT service_uuid FROM wabi_appointments WHERE appointment_uuid = ?1",
                [appointment_uuid],
                |row| row.get(0),
            )
            .optional()?
            .ok_or(InventoryError::NotFound)?;
        let mut statement = transaction.prepare(
            "SELECT product_uuid, standard_consumption_qty_micros
             FROM wabi_service_bom
             WHERE service_uuid = ?1 AND is_mandatory = 1
             ORDER BY bom_uuid",
        )?;
        let materials = statement
            .query_map([service_uuid], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        drop(statement);
        for (product_uuid, quantity_micros) in materials {
            let actual_already_recorded: bool = transaction.query_row(
                "SELECT EXISTS(SELECT 1 FROM wabi_stock_movements
                 WHERE movement_type = 'service_backbar_consumption'
                   AND reference_document_uuid = ?1 AND product_uuid = ?2)",
                params![appointment_uuid, product_uuid],
                |row| row.get(0),
            )?;
            if actual_already_recorded {
                continue;
            }
            self.deduct_product_tx(
                transaction,
                &product_uuid,
                None,
                quantity_micros,
                "service_backbar_consumption",
                Some(appointment_uuid),
                actor_user_uuid,
                timestamp_epoch_ms,
            )?;
        }
        Ok(())
    }

    pub fn verify_ledger_chain(&self) -> Result<(), InventoryError> {
        verify_ledger(&self.database, &self.ledger_key)
    }
}

struct MovementInput<'a> {
    product_uuid: &'a str,
    batch_uuid: &'a str,
    movement_type: &'a str,
    delta_qty_micros: i64,
    cost_snapshot_micros: i64,
    reference_document_uuid: Option<&'a str>,
    performed_by_user_uuid: &'a str,
    timestamp_epoch_ms: i64,
}

pub struct InventoryIntegrityWorker {
    stop: Sender<()>,
    thread: Option<JoinHandle<()>>,
}

impl InventoryIntegrityWorker {
    fn start(
        database: DatabaseState,
        ledger_key: Arc<Zeroizing<[u8; 32]>>,
        lockdown: Arc<AtomicBool>,
        interval: Duration,
    ) -> Result<Self, InventoryError> {
        if interval.is_zero() {
            return Err(InventoryError::InvalidInput);
        }
        let (stop, receiver) = mpsc::channel();
        let thread = thread::Builder::new()
            .name("wabi-inventory-integrity".to_owned())
            .spawn(move || {
                loop {
                    match receiver.recv_timeout(interval) {
                        Ok(()) | Err(RecvTimeoutError::Disconnected) => break,
                        Err(RecvTimeoutError::Timeout) => {
                            if matches!(
                                verify_ledger(&database, &ledger_key),
                                Err(InventoryError::IntegrityViolation)
                            ) {
                                lockdown.store(true, Ordering::Release);
                            }
                        }
                    }
                }
            })
            .map_err(|_| InventoryError::WorkerStart)?;
        Ok(Self {
            stop,
            thread: Some(thread),
        })
    }
}

impl Drop for InventoryIntegrityWorker {
    fn drop(&mut self) {
        let _ = self.stop.send(());
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl InventoryEngine {
        pub fn transfer_batch(
            &self,
            batch_uuid: &str,
            destination_warehouse_uuid: &str,
            quantity_micros: i64,
            actor_user_uuid: &str,
            reference_document_uuid: Option<&str>,
        ) -> Result<String, InventoryError> {
            self.ensure_available()?;
            parse_uuid(batch_uuid)?;
            parse_uuid(destination_warehouse_uuid)?;
            parse_uuid(actor_user_uuid)?;
            if quantity_micros <= 0 {
                return Err(InventoryError::InvalidInput);
            }
            let mut connection = self
                .database
                .connection
                .lock()
                .map_err(|_| InventoryError::Database)?;
            let transaction =
                connection.transaction_with_behavior(rusqlite::TransactionBehavior::Exclusive)?;
            let (
                product_uuid,
                source_warehouse_uuid,
                lot_number,
                manufacture_epoch,
                expiry_epoch,
                source_remaining,
                batch_cost,
                landed_cost,
            ): (String, String, String, Option<i64>, Option<i64>, i64, i64, i64) = transaction
                .query_row(
                    "SELECT product_uuid, warehouse_uuid, lot_number, manufacture_epoch,
                            expiry_epoch, remaining_qty_micros, unit_acquisition_cost_micros,
                            landed_cost_allocation_micros
                     FROM wabi_inventory_batches
                     WHERE batch_uuid = ?1 AND quarantine_status = 'released'",
                    [batch_uuid],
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
                .ok_or(InventoryError::NotFound)?;
            if source_warehouse_uuid == destination_warehouse_uuid
                || source_remaining < quantity_micros
                || expiry_epoch.is_some_and(|expiry| expiry <= now_epoch_ms() / 1000)
            {
                return Err(InventoryError::InvalidInput);
            }
            ensure_no_active_stocktake(&transaction, Some(&source_warehouse_uuid))?;
            ensure_no_active_stocktake(&transaction, Some(destination_warehouse_uuid))?;
            let destination_active: bool = transaction.query_row(
                "SELECT EXISTS(SELECT 1 FROM wabi_warehouses
                 WHERE warehouse_uuid = ?1 AND is_active = 1)",
                [destination_warehouse_uuid],
                |row| row.get(0),
            )?;
            if !destination_active {
                return Err(InventoryError::NotFound);
            }
            let (_, moving_average_cost): (i64, i64) = transaction.query_row(
                "SELECT on_hand_qty_micros, moving_average_cost_micros
                 FROM wabi_products WHERE product_uuid = ?1",
                [&product_uuid],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )?;
            let destination_batch_uuid = Uuid::new_v4().to_string();
            let now = now_epoch_ms();
            transaction.execute(
                "INSERT INTO wabi_inventory_batches (
                    batch_uuid, product_uuid, warehouse_uuid, lot_number,
                    manufacture_epoch, expiry_epoch, initial_qty_micros,
                    remaining_qty_micros, unit_acquisition_cost_micros,
                    landed_cost_allocation_micros, quarantine_status, received_at_epoch_ms
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, 0, 0, ?7, ?8, 'released', ?9)",
                params![
                    destination_batch_uuid,
                    product_uuid,
                    destination_warehouse_uuid,
                    lot_number,
                    manufacture_epoch,
                    expiry_epoch,
                    batch_cost,
                    landed_cost,
                    now
                ],
            )?;
            transaction.execute(
                "UPDATE wabi_inventory_batches
                 SET remaining_qty_micros = remaining_qty_micros - ?1
                 WHERE batch_uuid = ?2 AND remaining_qty_micros >= ?1",
                params![quantity_micros, batch_uuid],
            )?;
            transaction.execute(
                "UPDATE wabi_inventory_batches
                 SET remaining_qty_micros = remaining_qty_micros + ?1
                 WHERE batch_uuid = ?2",
                params![quantity_micros, destination_batch_uuid],
            )?;
            self.append_movement(
                &transaction,
                MovementInput {
                    product_uuid: &product_uuid,
                    batch_uuid,
                    movement_type: "transfer",
                    delta_qty_micros: -quantity_micros,
                    cost_snapshot_micros: moving_average_cost,
                    reference_document_uuid,
                    performed_by_user_uuid: actor_user_uuid,
                    timestamp_epoch_ms: now,
                },
            )?;
            self.append_movement(
                &transaction,
                MovementInput {
                    product_uuid: &product_uuid,
                    batch_uuid: &destination_batch_uuid,
                    movement_type: "transfer",
                    delta_qty_micros: quantity_micros,
                    cost_snapshot_micros: moving_average_cost,
                    reference_document_uuid,
                    performed_by_user_uuid: actor_user_uuid,
                    timestamp_epoch_ms: now,
                },
            )?;
            transaction.commit()?;
            Ok(destination_batch_uuid)
        }

        pub fn quarantine_batch(
            &self,
            batch_uuid: &str,
            status: &str,
        ) -> Result<(), InventoryError> {
            self.ensure_available()?;
            parse_uuid(batch_uuid)?;
            if !matches!(status, "released" | "quarantined" | "recalled") {
                return Err(InventoryError::InvalidInput);
            }
            let connection = self
                .database
                .connection
                .lock()
                .map_err(|_| InventoryError::Database)?;
            let changed = connection.execute(
                "UPDATE wabi_inventory_batches
                 SET quarantine_status = ?1 WHERE batch_uuid = ?2",
                params![status, batch_uuid],
            )?;
            if changed != 1 {
                return Err(InventoryError::NotFound);
            }
            Ok(())
        }

        pub fn start_blind_stocktake(
            &self,
            input: NewStocktake,
        ) -> Result<String, InventoryError> {
            self.ensure_available()?;
            parse_uuid(&input.warehouse_uuid)?;
            parse_uuid(&input.created_by_user_uuid)?;
            let mut connection = self
                .database
                .connection
                .lock()
                .map_err(|_| InventoryError::Database)?;
            let transaction =
                connection.transaction_with_behavior(rusqlite::TransactionBehavior::Exclusive)?;
            let warehouse_active: bool = transaction.query_row(
                "SELECT EXISTS(SELECT 1 FROM wabi_warehouses
                 WHERE warehouse_uuid = ?1 AND is_active = 1)",
                [&input.warehouse_uuid],
                |row| row.get(0),
            )?;
            if !warehouse_active {
                return Err(InventoryError::NotFound);
            }
            ensure_no_active_stocktake(&transaction, Some(&input.warehouse_uuid))?;
            let stocktake_uuid = Uuid::new_v4().to_string();
            let now = now_epoch_ms();
            transaction.execute(
                "INSERT INTO wabi_stocktakes (
                    stocktake_uuid, warehouse_uuid, created_by_user_uuid, created_at_epoch_ms
                 ) VALUES (?1, ?2, ?3, ?4)",
                params![
                    stocktake_uuid,
                    input.warehouse_uuid,
                    input.created_by_user_uuid,
                    now
                ],
            )?;
            transaction.execute(
                "INSERT INTO wabi_stocktake_lines (
                    stocktake_uuid, batch_uuid, snapshot_qty_micros
                 )
                 SELECT ?1, batch_uuid, remaining_qty_micros
                 FROM wabi_inventory_batches
                 WHERE warehouse_uuid = ?2 AND remaining_qty_micros > 0",
                params![stocktake_uuid, input.warehouse_uuid],
            )?;
            transaction.commit()?;
            Ok(stocktake_uuid)
        }

        pub fn list_blind_stocktake_lines(
            &self,
            stocktake_uuid: &str,
        ) -> Result<Vec<StocktakeLine>, InventoryError> {
            self.ensure_available()?;
            parse_uuid(stocktake_uuid)?;
            let connection = self
                .database
                .connection
                .lock()
                .map_err(|_| InventoryError::Database)?;
            let exists: bool = connection.query_row(
                "SELECT EXISTS(SELECT 1 FROM wabi_stocktakes WHERE stocktake_uuid = ?1)",
                [stocktake_uuid],
                |row| row.get(0),
            )?;
            if !exists {
                return Err(InventoryError::NotFound);
            }
            let mut statement = connection.prepare(
                "SELECT l.batch_uuid, p.product_uuid, p.sku, p.name, b.lot_number,
                        p.base_unit_of_measure, l.counted_qty_micros
                 FROM wabi_stocktake_lines AS l
                 JOIN wabi_inventory_batches AS b USING (batch_uuid)
                 JOIN wabi_products AS p USING (product_uuid)
                 WHERE l.stocktake_uuid = ?1
                 ORDER BY p.name COLLATE NOCASE, b.lot_number",
            )?;
            let rows = statement.query_map([stocktake_uuid], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, String>(4)?,
                    row.get::<_, String>(5)?,
                    row.get::<_, Option<i64>>(6)?,
                ))
            })?;
            rows.map(|row| {
                let (batch_uuid, product_uuid, sku, product_name, lot_number, unit, counted) = row?;
                Ok(StocktakeLine {
                    batch_uuid,
                    product_uuid,
                    sku,
                    product_name,
                    lot_number,
                    base_unit_of_measure: parse_unit(&unit)?,
                    counted_qty_micros: counted,
                })
            })
            .collect()
        }

        pub fn record_blind_stocktake_count(
            &self,
            stocktake_uuid: &str,
            batch_uuid: &str,
            counted_qty_micros: i64,
        ) -> Result<(), InventoryError> {
            self.ensure_available()?;
            parse_uuid(stocktake_uuid)?;
            parse_uuid(batch_uuid)?;
            if counted_qty_micros < 0 {
                return Err(InventoryError::InvalidInput);
            }
            let connection = self
                .database
                .connection
                .lock()
                .map_err(|_| InventoryError::Database)?;
            let changed = connection.execute(
                "UPDATE wabi_stocktake_lines SET counted_qty_micros = ?1
                 WHERE stocktake_uuid = ?2 AND batch_uuid = ?3
                   AND (SELECT status FROM wabi_stocktakes
                        WHERE stocktake_uuid = ?2) = 'counting'",
                params![counted_qty_micros, stocktake_uuid, batch_uuid],
            )?;
            if changed != 1 {
                return Err(InventoryError::NotFound);
            }
            Ok(())
        }

        pub fn finalize_blind_stocktake(
            &self,
            stocktake_uuid: &str,
            actor_user_uuid: &str,
        ) -> Result<u32, InventoryError> {
            self.ensure_available()?;
            parse_uuid(stocktake_uuid)?;
            parse_uuid(actor_user_uuid)?;
            let mut connection = self
                .database
                .connection
                .lock()
                .map_err(|_| InventoryError::Database)?;
            let transaction =
                connection.transaction_with_behavior(rusqlite::TransactionBehavior::Exclusive)?;
            let status: String = transaction
                .query_row(
                    "SELECT status FROM wabi_stocktakes WHERE stocktake_uuid = ?1",
                    [stocktake_uuid],
                    |row| row.get(0),
                )
                .optional()?
                .ok_or(InventoryError::NotFound)?;
            if status != "counting" {
                return Err(InventoryError::InvalidInput);
            }
            let mut statement = transaction.prepare(
                "SELECT l.batch_uuid, l.counted_qty_micros, b.product_uuid,
                        b.remaining_qty_micros, p.moving_average_cost_micros
                 FROM wabi_stocktake_lines AS l
                 JOIN wabi_inventory_batches AS b USING (batch_uuid)
                 JOIN wabi_products AS p USING (product_uuid)
                 WHERE l.stocktake_uuid = ?1 ORDER BY l.batch_uuid",
            )?;
            let rows = statement
                .query_map([stocktake_uuid], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, Option<i64>>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, i64>(3)?,
                        row.get::<_, i64>(4)?,
                    ))
                })?
                .collect::<Result<Vec<_>, _>>()?;
            drop(statement);
            if rows.iter().any(|(_, count, _, _, _)| count.is_none()) {
                return Err(InventoryError::InvalidInput);
            }
            let mut adjustments = 0_u32;
            let now = now_epoch_ms();
            for (batch_uuid, counted, product_uuid, current, cost) in rows {
                let delta = counted
                    .ok_or(InventoryError::InvalidInput)?
                    .checked_sub(current)
                    .ok_or(InventoryError::InvalidInput)?;
                if delta == 0 {
                    continue;
                }
                transaction.execute(
                    "UPDATE wabi_inventory_batches SET remaining_qty_micros = ?1
                     WHERE batch_uuid = ?2",
                    params![counted, batch_uuid],
                )?;
                transaction.execute(
                    "UPDATE wabi_products SET on_hand_qty_micros = on_hand_qty_micros + ?1,
                        updated_at_epoch_ms = ?2
                     WHERE product_uuid = ?3 AND on_hand_qty_micros + ?1 >= 0",
                    params![delta, now, product_uuid],
                )?;
                if transaction.changes() != 1 {
                    return Err(InventoryError::IntegrityViolation);
                }
                self.append_movement(
                    &transaction,
                    MovementInput {
                        product_uuid: &product_uuid,
                        batch_uuid: &batch_uuid,
                        movement_type: "shrinkage_adjustment",
                        delta_qty_micros: delta,
                        cost_snapshot_micros: cost,
                        reference_document_uuid: Some(stocktake_uuid),
                        performed_by_user_uuid: actor_user_uuid,
                        timestamp_epoch_ms: now,
                    },
                )?;
                adjustments = adjustments
                    .checked_add(1)
                    .ok_or(InventoryError::IntegrityViolation)?;
            }
            transaction.execute(
                "UPDATE wabi_stocktakes
                 SET status = 'finalized', finalized_at_epoch_ms = ?1
                 WHERE stocktake_uuid = ?2 AND status = 'counting'",
                params![now, stocktake_uuid],
            )?;
            if transaction.changes() != 1 {
                return Err(InventoryError::IntegrityViolation);
            }
            transaction.commit()?;
            Ok(adjustments)
    }

    pub fn forecast_and_create_draft_order(
        &self,
        request: ForecastRequest,
    ) -> Result<InventoryForecast, InventoryError> {
        self.ensure_available()?;
        parse_uuid(&request.product_uuid)?;
        parse_uuid(&request.created_by_user_uuid)?;
        if let Some(supplier_uuid) = &request.supplier_uuid {
            parse_uuid(supplier_uuid)?;
        }
        if request.daily_demand_micros.len() > MAX_FORECAST_HISTORY
            || request.daily_demand_micros.iter().any(|value| *value < 0)
            || request.annual_demand_micros <= 0
            || request.order_cost_micros <= 0
            || request.annual_holding_cost_per_unit_micros <= 0
        {
            return Err(InventoryError::InvalidInput);
        }
        let parameters = ForecastParameters {
            alpha: request.alpha,
            beta: request.beta,
            gamma: request.gamma,
            season_length: request.season_length,
        };
        let demand = request
            .daily_demand_micros
            .iter()
            .map(|value| *value as f64)
            .collect::<Vec<_>>();
        let forecast_next = holt_winters_forecast(&demand, &parameters, 1)?
            .into_iter()
            .next()
            .ok_or(InventoryError::InvalidInput)?;
        let demand_std = sample_standard_deviation(&demand);
        let metrics = calculate_reorder_metrics(
            forecast_next,
            demand_std,
            request.mean_lead_time_days,
            request.lead_time_std_days,
            request.annual_demand_micros as f64,
            request.order_cost_micros as f64,
            request.annual_holding_cost_per_unit_micros as f64,
            DEFAULT_SERVICE_LEVEL,
        )?;
        let forecast_micros = ceil_to_i64(forecast_next)?;
        let mean_daily_micros = ceil_to_i64(metrics.mean_daily_demand)?;
        let demand_std_micros = ceil_to_i64(metrics.daily_demand_std_dev)?;
        let safety_stock_micros = ceil_to_i64(metrics.safety_stock)?;
        let reorder_point_micros = ceil_to_i64(metrics.reorder_point)?;
        let eoq_micros = ceil_to_i64(metrics.economic_order_quantity)?;

        let mut connection = self
            .database
            .connection
            .lock()
            .map_err(|_| InventoryError::Database)?;
        let transaction =
            connection.transaction_with_behavior(rusqlite::TransactionBehavior::Exclusive)?;
        let (available, active): (i64, i64) = transaction
            .query_row(
                "SELECT on_hand_qty_micros, is_active FROM wabi_products
                 WHERE product_uuid = ?1",
                [&request.product_uuid],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?
            .ok_or(InventoryError::NotFound)?;
        if active != 1 {
            return Err(InventoryError::NotFound);
        }
        let forecast_uuid = Uuid::new_v4().to_string();
        let now = now_epoch_ms();
        transaction.execute(
            "INSERT INTO wabi_inventory_forecasts (
                forecast_uuid, product_uuid, mean_daily_demand_micros,
                daily_demand_std_dev_micros, safety_stock_micros,
                reorder_point_micros, economic_order_qty_micros, z_score,
                created_by_user_uuid, created_at_epoch_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                forecast_uuid,
                request.product_uuid,
                mean_daily_micros,
                demand_std_micros,
                safety_stock_micros,
                reorder_point_micros,
                eoq_micros,
                metrics.z_score,
                request.created_by_user_uuid,
                now
            ],
        )?;

        let mut purchase_order_uuid = None;
        if available <= reorder_point_micros {
            if let Some(supplier_uuid) = &request.supplier_uuid {
                let active_supplier: bool = transaction.query_row(
                    "SELECT EXISTS(SELECT 1 FROM wabi_suppliers
                     WHERE supplier_uuid = ?1 AND is_active = 1)",
                    [supplier_uuid],
                    |row| row.get(0),
                )?;
                if !active_supplier {
                    return Err(InventoryError::NotFound);
                }
            }
            let existing: Option<String> = transaction
                .query_row(
                    "SELECT po.purchase_order_uuid
                     FROM wabi_purchase_orders AS po
                     JOIN wabi_purchase_order_lines AS line
                       USING (purchase_order_uuid)
                     WHERE line.product_uuid = ?1 AND po.status IN ('draft', 'submitted')
                     ORDER BY po.created_at_epoch_ms DESC LIMIT 1",
                    [&request.product_uuid],
                    |row| row.get(0),
                )
                .optional()?;
            if let Some(existing_id) = existing {
                purchase_order_uuid = Some(existing_id);
            } else {
                let order_id = Uuid::new_v4().to_string();
                let top_up = reorder_point_micros
                    .saturating_add(eoq_micros)
                    .saturating_sub(available)
                    .max(eoq_micros);
                transaction.execute(
                    "INSERT INTO wabi_purchase_orders (
                        purchase_order_uuid, supplier_uuid, created_at_epoch_ms,
                        created_by_user_uuid
                     ) VALUES (?1, ?2, ?3, ?4)",
                    params![
                        order_id,
                        request.supplier_uuid,
                        now,
                        request.created_by_user_uuid
                    ],
                )?;
                transaction.execute(
                    "INSERT INTO wabi_purchase_order_lines (
                        purchase_order_uuid, product_uuid, suggested_qty_micros,
                        reorder_point_qty_micros, forecast_mean_daily_demand_micros,
                        forecast_safety_stock_qty_micros
                     ) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                    params![
                        order_id,
                        request.product_uuid,
                        top_up,
                        reorder_point_micros,
                        mean_daily_micros,
                        safety_stock_micros
                    ],
                )?;
                purchase_order_uuid = Some(order_id);
            }
        }
        transaction.commit()?;
        Ok(InventoryForecast {
            forecast_next_day_micros: forecast_micros,
            mean_daily_demand_micros: mean_daily_micros,
            daily_demand_std_dev_micros: demand_std_micros,
            safety_stock_micros,
            reorder_point_micros,
            economic_order_qty_micros: eoq_micros,
            available_qty_micros: available,
            purchase_order_uuid,
        })
    }

    pub fn scan_service_consumption_anomalies(&self) -> Result<u32, InventoryError> {
        self.ensure_available()?;
        let connection = self
            .database
            .connection
            .lock()
            .map_err(|_| InventoryError::Database)?;
        let mut statement = connection.prepare(
            "SELECT a.service_uuid, m.performed_by_user_uuid, m.product_uuid,
                    m.reference_document_uuid, m.delta_qty_micros, m.sequence_id
             FROM wabi_stock_movements AS m
             JOIN wabi_appointments AS a
               ON a.appointment_uuid = m.reference_document_uuid
             WHERE m.movement_type = 'service_backbar_consumption'
             ORDER BY m.sequence_id",
        )?;
        let rows = statement
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, i64>(4)?,
                    row.get::<_, i64>(5)?,
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        drop(statement);
        drop(connection);
        let mut per_appointment =
            BTreeMap::<(String, String, String, String), (i128, i64)>::new();
        for (service_uuid, staff_uuid, product_uuid, appointment_uuid, delta, sequence) in rows {
            let actual = delta.checked_neg().ok_or(InventoryError::IntegrityViolation)?;
            let entry = per_appointment
                .entry((service_uuid, staff_uuid, product_uuid, appointment_uuid))
                .or_insert((0, sequence));
            entry.0 = entry
                .0
                .checked_add(i128::from(actual))
                .ok_or(InventoryError::IntegrityViolation)?;
            entry.1 = entry.1.max(sequence);
        }
        let mut groups = BTreeMap::<(String, String, String), Vec<(i64, i64)>>::new();
        for ((service_uuid, staff_uuid, product_uuid, _appointment_uuid), (actual, sequence)) in
            per_appointment
        {
            groups
                .entry((service_uuid, staff_uuid, product_uuid))
                .or_default()
                .push((
                    i64::try_from(actual).map_err(|_| InventoryError::IntegrityViolation)?,
                    sequence,
                ));
        }
        let mut created = 0_u32;
        for ((service_uuid, staff_uuid, product_uuid), samples) in groups {
            if samples.len() < 5 {
                continue;
            }
            let quantities = samples.iter().map(|sample| sample.0).collect::<Vec<_>>();
            let median = median_i64(&quantities);
            let deviations = quantities
                .iter()
                .map(|quantity| (i128::from(*quantity) - i128::from(median)).abs())
                .map(|deviation| i64::try_from(deviation).unwrap_or(i64::MAX))
                .collect::<Vec<_>>();
            let mad = median_i64(&deviations);
            for (actual, sequence_id) in samples {
                let detection_key =
                    format!("{service_uuid}:{staff_uuid}:{product_uuid}:{sequence_id}");
                let score = if mad == 0 {
                    if actual == median { 0.0 } else { 1_000_000_000.0 }
                } else {
                    0.6745 * ((i128::from(actual) - i128::from(median)).abs() as f64)
                        / mad as f64
                };
                if score <= 3.5 {
                    continue;
                }
                let alert = AnomalyAlert {
                    alert_uuid: Uuid::new_v4().to_string(),
                    service_uuid: service_uuid.clone(),
                    staff_user_uuid: staff_uuid.clone(),
                    product_uuid: product_uuid.clone(),
                    actual_qty_micros: actual,
                    median_qty_micros: median,
                    median_absolute_deviation_micros: mad,
                    modified_z_score: score,
                    latest_sequence_id: sequence_id,
                    created_at_epoch_ms: now_epoch_ms(),
                };
                if self.store_anomaly_alert(&detection_key, &alert)? {
                    created = created
                        .checked_add(1)
                        .ok_or(InventoryError::IntegrityViolation)?;
                }
            }
        }
        Ok(created)
    }
}

                fn validate_product(input: &NewProduct) -> Result<(), InventoryError> {
                    if input.sku.trim().is_empty()
                        || input.sku.len() > 80
                        || input.name.trim().is_empty()
                        || input.name.len() > 200
                        || input.tax_rate_micros < 0
                        || input.tax_rate_micros > INVENTORY_SCALE
                        || input.minimum_margin_micros < 0
                        || input.minimum_margin_micros > INVENTORY_SCALE
                        || input.conversion_matrix.len() > 32
                        || input
                            .conversion_matrix
                            .iter()
                            .any(|conversion| conversion.to_base_factor_micros <= 0)
                    {
                        return Err(InventoryError::InvalidInput);
                    }
                    if let Some(gtin) = &input.gs1_gtin {
                        if gtin.len() != 14 || !gtin.bytes().all(|byte| byte.is_ascii_digit()) {
                            return Err(InventoryError::InvalidInput);
                        }
                    }
                    if let Some(category_uuid) = &input.category_uuid {
                        parse_uuid(category_uuid)?;
                    }
                    Ok(())
                }

                fn validate_receipt(input: &ReceiveStock) -> Result<(), InventoryError> {
                    parse_uuid(&input.product_uuid)?;
                    parse_uuid(&input.warehouse_uuid)?;
                    parse_uuid(&input.performed_by_user_uuid)?;
                    if let Some(supplier_uuid) = &input.supplier_uuid {
                        parse_uuid(supplier_uuid)?;
                    }
                    if input.lot_number.trim().is_empty()
                        || input.lot_number.len() > 120
                        || input.quantity_micros <= 0
                        || input.unit_invoice_cost_micros < 0
                        || input.landed_cost_allocation_micros < 0
                        || input.manufacture_epoch.is_some_and(|epoch| epoch < 0)
                        || input.expiry_epoch.is_some_and(|epoch| epoch <= now_epoch_ms() / 1000)
                        || matches!(
                            (input.manufacture_epoch, input.expiry_epoch),
                            (Some(manufactured), Some(expiry)) if manufactured > expiry
                        )
                    {
                        return Err(InventoryError::InvalidInput);
                    }
                    if let Some(reference) = &input.reference_document_uuid {
                        parse_uuid(reference)?;
                    }
                    Ok(())
                }

                fn parse_uuid(value: &str) -> Result<(), InventoryError> {
                    Uuid::parse_str(value)
                        .map(|_| ())
                        .map_err(|_| InventoryError::InvalidInput)
                }

                fn ensure_no_active_stocktake(
                    connection: &Connection,
                    warehouse_uuid: Option<&str>,
                ) -> Result<(), InventoryError> {
                    let active: bool = connection.query_row(
                        "SELECT EXISTS(SELECT 1 FROM wabi_stocktakes
                         WHERE status = 'counting'
                           AND (?1 IS NULL OR warehouse_uuid = ?1)",
                        [warehouse_uuid],
                        |row| row.get(0),
                    )?;
                    if active {
                        return Err(InventoryError::InvalidInput);
                    }
                    Ok(())
                }

                fn parse_nature(value: &str) -> Result<ProductNature, InventoryError> {
                    match value {
                        "retail_good" => Ok(ProductNature::RetailGood),
                        "service_consumable" => Ok(ProductNature::ServiceConsumable),
                        "dual_use" => Ok(ProductNature::DualUse),
                        "medical_controlled" => Ok(ProductNature::MedicalControlled),
                        "kit_bundle" => Ok(ProductNature::KitBundle),
                        _ => Err(InventoryError::IntegrityViolation),
                    }
                }

                fn parse_unit(value: &str) -> Result<UnitOfMeasure, InventoryError> {
                    match value {
                        "piece" => Ok(UnitOfMeasure::Piece),
                        "gram" => Ok(UnitOfMeasure::Gram),
                        "milliliter" => Ok(UnitOfMeasure::Milliliter),
                        "milligram" => Ok(UnitOfMeasure::Milligram),
                        "international_unit" => Ok(UnitOfMeasure::InternationalUnit),
                        _ => Err(InventoryError::IntegrityViolation),
                    }
                }

                fn now_epoch_ms() -> i64 {
                    chrono::Utc::now().timestamp_millis().max(0)
                }

                fn weighted_average_cost(
                    old_quantity_micros: i64,
                    old_cost_micros: i64,
                    incoming_quantity_micros: i64,
                    incoming_cost_micros: i64,
                ) -> Result<i64, InventoryError> {
                    if old_quantity_micros < 0
                        || old_cost_micros < 0
                        || incoming_quantity_micros <= 0
                        || incoming_cost_micros < 0
                    {
                        return Err(InventoryError::InvalidInput);
                    }
                    let old_value = i128::from(old_quantity_micros)
                        .checked_mul(i128::from(old_cost_micros))
                        .ok_or(InventoryError::InvalidInput)?;
                    let incoming_value = i128::from(incoming_quantity_micros)
                        .checked_mul(i128::from(incoming_cost_micros))
                        .ok_or(InventoryError::InvalidInput)?;
                    let total_value = old_value
                        .checked_add(incoming_value)
                        .ok_or(InventoryError::InvalidInput)?;
                    let total_quantity = i128::from(old_quantity_micros)
                        .checked_add(i128::from(incoming_quantity_micros))
                        .ok_or(InventoryError::InvalidInput)?;
                    i64::try_from(total_value / total_quantity).map_err(|_| InventoryError::InvalidInput)
                }

                fn movement_payload(
                    movement_uuid: &str,
                    sequence_id: i64,
                    input: &MovementInput<'_>,
                    previous_hash: Option<&[u8; 32]>,
                ) -> Vec<u8> {
                    let mut payload = b"WABI_STOCK_MOVEMENT_V1\0".to_vec();
                    append_string(&mut payload, movement_uuid);
                    payload.extend_from_slice(&sequence_id.to_be_bytes());
                    append_string(&mut payload, input.product_uuid);
                    append_string(&mut payload, input.batch_uuid);
                    append_string(&mut payload, input.movement_type);
                    payload.extend_from_slice(&input.delta_qty_micros.to_be_bytes());
                    payload.extend_from_slice(&input.cost_snapshot_micros.to_be_bytes());
                    append_optional_string(&mut payload, input.reference_document_uuid);
                    append_string(&mut payload, input.performed_by_user_uuid);
                    payload.extend_from_slice(&input.timestamp_epoch_ms.to_be_bytes());
                    match previous_hash {
                        Some(hash) => {
                            payload.push(1);
                            payload.extend_from_slice(hash);
                        }
                        None => payload.push(0),
                    }
                    payload
                }

                fn append_string(payload: &mut Vec<u8>, value: &str) {
                    payload.extend_from_slice(&(value.len() as u64).to_be_bytes());
                    payload.extend_from_slice(value.as_bytes());
                }

                fn append_optional_string(payload: &mut Vec<u8>, value: Option<&str>) {
                    match value {
                        Some(value) => {
                            payload.push(1);
                            append_string(payload, value);
                        }
                        None => payload.push(0),
                    }
                }

                fn verify_ledger(
                    database: &DatabaseState,
                    ledger_key: &Zeroizing<[u8; 32]>,
                ) -> Result<(), InventoryError> {
                    let connection = database
                        .connection
                        .lock()
                        .map_err(|_| InventoryError::Database)?;
                    let mut statement = connection.prepare(
                        "SELECT movement_uuid, sequence_id, product_uuid, batch_uuid, movement_type,
                                delta_qty_micros, moving_average_cost_snapshot_micros,
                                reference_document_uuid, performed_by_user_uuid, timestamp_epoch_ms,
                                previous_movement_hash, cryptographic_row_mac
                         FROM wabi_stock_movements ORDER BY sequence_id",
                    )?;
                    let rows = statement
                        .query_map([], |row| {
                            Ok((
                                row.get::<_, String>(0)?,
                                row.get::<_, i64>(1)?,
                                row.get::<_, String>(2)?,
                                row.get::<_, String>(3)?,
                                row.get::<_, String>(4)?,
                                row.get::<_, i64>(5)?,
                                row.get::<_, i64>(6)?,
                                row.get::<_, Option<String>>(7)?,
                                row.get::<_, String>(8)?,
                                row.get::<_, i64>(9)?,
                                row.get::<_, Option<Vec<u8>>>(10)?,
                                row.get::<_, Vec<u8>>(11)?,
                            ))
                        })?
                        .collect::<Result<Vec<_>, _>>()?;
                    drop(statement);

                    let mut expected_sequence = 1_i64;
                    let mut previous_hash: Option<[u8; 32]> = None;
                    let mut batch_totals = BTreeMap::<String, i128>::new();
                    let mut batch_products = HashMap::<String, String>::new();
                    for (
                        movement_uuid,
                        sequence_id,
                        product_uuid,
                        batch_uuid,
                        movement_type,
                        delta,
                        cost_snapshot,
                        reference,
                        actor,
                        timestamp,
                        stored_previous,
                        stored_mac,
                    ) in rows
                    {
                        if sequence_id != expected_sequence
                            || stored_previous.as_deref() != previous_hash.as_ref().map(|hash| hash.as_slice())
                        {
                            return Err(InventoryError::IntegrityViolation);
                        }
                        let input = MovementInput {
                            product_uuid: &product_uuid,
                            batch_uuid: &batch_uuid,
                            movement_type: &movement_type,
                            delta_qty_micros: delta,
                            cost_snapshot_micros: cost_snapshot,
                            reference_document_uuid: reference.as_deref(),
                            performed_by_user_uuid: &actor,
                            timestamp_epoch_ms: timestamp,
                        };
                        let payload = movement_payload(
                            &movement_uuid,
                            sequence_id,
                            &input,
                            previous_hash.as_ref(),
                        );
                        let calculated = blake3::keyed_hash(&**ledger_key, &payload);
                        let mac: [u8; 32] = stored_mac
                            .as_slice()
                            .try_into()
                            .map_err(|_| InventoryError::IntegrityViolation)?;
                        if !bool::from(calculated.as_bytes().ct_eq(&mac)) {
                            return Err(InventoryError::IntegrityViolation);
                        }
                        let accumulated = batch_totals.entry(batch_uuid.clone()).or_default();
                        *accumulated = accumulated
                            .checked_add(i128::from(delta))
                            .ok_or(InventoryError::IntegrityViolation)?;
                        if let Some(previous_product) = batch_products.insert(batch_uuid, product_uuid.clone()) {
                            if previous_product != product_uuid {
                                return Err(InventoryError::IntegrityViolation);
                            }
                        }
                        previous_hash = Some(mac);
                        expected_sequence = expected_sequence
                            .checked_add(1)
                            .ok_or(InventoryError::IntegrityViolation)?;
                    }

                    let mut batch_statement = connection.prepare(
                        "SELECT batch_uuid, product_uuid, remaining_qty_micros
                         FROM wabi_inventory_batches",
                    )?;
                    let batches = batch_statement
                        .query_map([], |row| {
                            Ok((
                                row.get::<_, String>(0)?,
                                row.get::<_, String>(1)?,
                                row.get::<_, i64>(2)?,
                            ))
                        })?
                        .collect::<Result<Vec<_>, _>>()?;
                    drop(batch_statement);
                    let mut product_totals = BTreeMap::<String, i128>::new();
                    for (batch_uuid, product_uuid, remaining) in batches {
                        let movement_total = batch_totals.remove(&batch_uuid).unwrap_or_default();
                        if movement_total != i128::from(remaining)
                            || batch_products
                                .get(&batch_uuid)
                                .is_some_and(|stored_product| stored_product != &product_uuid)
                        {
                            return Err(InventoryError::IntegrityViolation);
                        }
                        let total = product_totals.entry(product_uuid).or_default();
                        *total = total
                            .checked_add(i128::from(remaining))
                            .ok_or(InventoryError::IntegrityViolation)?;
                    }
                    if !batch_totals.is_empty() {
                        return Err(InventoryError::IntegrityViolation);
                    }
                    let mut product_statement =
                        connection.prepare("SELECT product_uuid, on_hand_qty_micros FROM wabi_products")?;
                    let products = product_statement
                        .query_map([], |row| {
                            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
                        })?
                        .collect::<Result<Vec<_>, _>>()?;
                    for (product_uuid, on_hand) in products {
                        if product_totals.remove(&product_uuid).unwrap_or_default() != i128::from(on_hand) {
                            return Err(InventoryError::IntegrityViolation);
                        }
                    }
                    if !product_totals.is_empty() {
                        return Err(InventoryError::IntegrityViolation);
                    }
                    Ok(())
                }

                pub fn holt_winters_forecast(
                    observations: &[f64],
                    parameters: &ForecastParameters,
                    horizon: usize,
                ) -> Result<Vec<f64>, InventoryError> {
                    let season_length = parameters.season_length;
                    if season_length < 2
                        || season_length > 365
                        || observations.len() < season_length.saturating_mul(2)
                        || observations.len() > MAX_FORECAST_HISTORY
                        || horizon == 0
                        || horizon > 365
                        || ![parameters.alpha, parameters.beta, parameters.gamma]
                            .iter()
                            .all(|value| value.is_finite() && (0.0..=1.0).contains(value))
                        || observations
                            .iter()
                            .any(|value| !value.is_finite() || *value < 0.0)
                    {
                        return Err(InventoryError::InvalidInput);
                    }
                    let overall_mean = observations.iter().sum::<f64>() / observations.len() as f64;
                    let mut seasonal = vec![1.0; season_length];
                    if overall_mean > 0.0 {
                        for season_index in 0..season_length {
                            let values = observations
                                .iter()
                                .skip(season_index)
                                .step_by(season_length)
                                .copied()
                                .collect::<Vec<_>>();
                            let seasonal_mean = values.iter().sum::<f64>() / values.len() as f64;
                            seasonal[season_index] = (seasonal_mean / overall_mean).max(1e-12);
                        }
                    }
                    let first_season_mean =
                        observations[..season_length].iter().sum::<f64>() / season_length as f64;
                    let second_season_mean = observations[season_length..season_length * 2]
                        .iter()
                        .sum::<f64>()
                        / season_length as f64;
                    let mut level = first_season_mean;
                    let mut trend = (second_season_mean - first_season_mean) / season_length as f64;

                    for (time, observed) in observations.iter().copied().enumerate().skip(season_length) {
                        let seasonal_index = seasonal[time % season_length];
                        let previous_level = level;
                        level = parameters.alpha * (observed / seasonal_index)
                            + (1.0 - parameters.alpha) * (level + trend);
                        trend = parameters.beta * (level - previous_level) + (1.0 - parameters.beta) * trend;
                        let ratio = if level.abs() < 1e-12 {
                            1.0
                        } else {
                            (observed / level).max(1e-12)
                        };
                        seasonal[time % season_length] =
                            parameters.gamma * ratio + (1.0 - parameters.gamma) * seasonal_index;
                        if !level.is_finite() || !trend.is_finite() || !seasonal[time % season_length].is_finite()
                        {
                            return Err(InventoryError::InvalidInput);
                        }
                    }
                    (1..=horizon)
                        .map(|step| {
                            let season_index = (observations.len() - season_length + step - 1) % season_length;
                            let forecast = (level + step as f64 * trend) * seasonal[season_index];
                            if !forecast.is_finite() {
                                return Err(InventoryError::InvalidInput);
                            }
                            Ok(forecast.max(0.0))
                        })
                        .collect()
                }

                pub fn calculate_reorder_metrics(
                    mean_daily_demand: f64,
                    daily_demand_std_dev: f64,
                    mean_lead_time_days: f64,
                    lead_time_std_days: f64,
                    annual_demand_micros: f64,
                    order_cost_micros: f64,
                    annual_holding_cost_per_unit_micros: f64,
                    service_level: f64,
                ) -> Result<ReorderMetrics, InventoryError> {
                    let inputs = [
                        mean_daily_demand,
                        daily_demand_std_dev,
                        mean_lead_time_days,
                        lead_time_std_days,
                        annual_demand_micros,
                        order_cost_micros,
                        annual_holding_cost_per_unit_micros,
                        service_level,
                    ];
                    if !inputs.iter().all(|value| value.is_finite())
                        || mean_daily_demand < 0.0
                        || daily_demand_std_dev < 0.0
                        || mean_lead_time_days <= 0.0
                        || lead_time_std_days < 0.0
                        || annual_demand_micros <= 0.0
                        || order_cost_micros <= 0.0
                        || annual_holding_cost_per_unit_micros <= 0.0
                        || !(0.5..1.0).contains(&service_level)
                    {
                        return Err(InventoryError::InvalidInput);
                    }
                    let z_score = inverse_normal_cdf(service_level)?;
                    let demand_lead_time_std = (mean_lead_time_days * daily_demand_std_dev.powi(2)
                        + mean_daily_demand.powi(2) * lead_time_std_days.powi(2))
                    .sqrt();
                    let safety_stock = z_score * demand_lead_time_std;
                    let reorder_point = mean_daily_demand * mean_lead_time_days + safety_stock;
                    let economic_order_quantity =
                        (2.0 * annual_demand_micros * order_cost_micros
                            / annual_holding_cost_per_unit_micros
                            * INVENTORY_SCALE as f64)
                            .sqrt();
                    if ![safety_stock, reorder_point, economic_order_quantity]
                        .iter()
                        .all(|value| value.is_finite() && *value >= 0.0)
                    {
                        return Err(InventoryError::InvalidInput);
                    }
                    Ok(ReorderMetrics {
                        mean_daily_demand,
                        daily_demand_std_dev,
                        safety_stock,
                        reorder_point,
                        economic_order_quantity,
                        z_score,
                    })
                }

                pub fn inverse_normal_cdf(probability: f64) -> Result<f64, InventoryError> {
                    if !probability.is_finite() || !(0.0..1.0).contains(&probability) {
                        return Err(InventoryError::InvalidInput);
                    }
                    const A: [f64; 6] = [
                        -3.969_683_028_665_376e1,
                        2.209_460_984_245_205e2,
                        -2.759_285_104_469_687e2,
                        1.383_577_518_672_69e2,
                        -3.066_479_806_614_716e1,
                        2.506_628_277_459_239,
                    ];
                    const B: [f64; 5] = [
                        -5.447_609_879_822_406e1,
                        1.615_858_368_580_409e2,
                        -1.556_989_798_598_866e2,
                        6.680_131_188_771_972e1,
                        -1.328_068_155_288_572e1,
                    ];
                    const C: [f64; 6] = [
                        -7.784_894_002_430_293e-3,
                        -3.223_964_580_411_365e-1,
                        -2.400_758_277_161_838,
                        -2.549_732_539_343_734,
                        4.374_664_141_464_968,
                        2.938_163_982_698_783,
                    ];
                    const D: [f64; 4] = [
                        7.784_695_709_041_462e-3,
                        3.224_671_290_700_398e-1,
                        2.445_134_137_142_996,
                        3.754_408_661_907_416,
                    ];
                    let low = 0.02425;
                    let high = 1.0 - low;
                    let result = if probability < low {
                        let q = (-2.0 * probability.ln()).sqrt();
                        (((((C[0] * q + C[1]) * q + C[2]) * q + C[3]) * q + C[4]) * q + C[5])
                            / ((((D[0] * q + D[1]) * q + D[2]) * q + D[3]) * q + 1.0)
                    } else if probability <= high {
                        let q = probability - 0.5;
                        let r = q * q;
                        (((((A[0] * r + A[1]) * r + A[2]) * r + A[3]) * r + A[4]) * r + A[5]) * q
                            / (((((B[0] * r + B[1]) * r + B[2]) * r + B[3]) * r + B[4]) * r + 1.0)
                    } else {
                        let q = (-2.0 * (1.0 - probability).ln()).sqrt();
                        -(((((C[0] * q + C[1]) * q + C[2]) * q + C[3]) * q + C[4]) * q + C[5])
                            / ((((D[0] * q + D[1]) * q + D[2]) * q + D[3]) * q + 1.0)
                    };
                    if result.is_finite() {
                        Ok(result)
                    } else {
                        Err(InventoryError::InvalidInput)
                    }
                }

                fn sample_standard_deviation(values: &[f64]) -> f64 {
                    if values.len() < 2 {
                        return 0.0;
                    }
                    let mean = values.iter().sum::<f64>() / values.len() as f64;
                    (values
                        .iter()
                        .map(|value| (value - mean).powi(2))
                        .sum::<f64>()
                        / (values.len() - 1) as f64)
                        .sqrt()
                }

                fn ceil_to_i64(value: f64) -> Result<i64, InventoryError> {
                    if !value.is_finite() || value < 0.0 || value.ceil() > i64::MAX as f64 {
                        return Err(InventoryError::InvalidInput);
                    }
                    Ok(value.ceil() as i64)
                }

                fn median_i64(values: &[i64]) -> i64 {
                    if values.is_empty() {
                        return 0;
                    }
                    let mut sorted = values.to_vec();
                    sorted.sort_unstable();
                    let middle = sorted.len() / 2;
                    if sorted.len() % 2 == 0 {
                        ((i128::from(sorted[middle - 1]) + i128::from(sorted[middle])) / 2) as i64
                    } else {
                        sorted[middle]
                    }
                }

                fn parse_scale_line(line: &[u8]) -> Result<ScaleReading, InventoryError> {
                    let line = std::str::from_utf8(line)
                        .map_err(|_| InventoryError::Scale("Scale emitted non-UTF-8 data".to_owned()))?
                        .trim();
                    let tokens = line.split_whitespace().collect::<Vec<_>>();
                    if tokens.len() < 2 {
                        return Err(InventoryError::Scale("Scale line must include a value and unit".to_owned()));
                    }
                    let unit = tokens
                        .last()
                        .map(|value| value.to_ascii_lowercase())
                        .unwrap_or_default();
                    let mut parsed = None;
                    for token in tokens[..tokens.len() - 1].iter().rev() {
                        if let Ok(value) = parse_decimal_micros(token.trim_matches(|c: char| c == ',' || c == '+')) {
                            parsed = Some(value);
                            break;
                        }
                    }
                    let mut quantity_micros = parsed.ok_or_else(|| {
                        InventoryError::Scale("Scale line did not contain a fixed-point number".to_owned())
                    })?;
                    let output_unit = match unit.as_str() {
                        "g" | "gram" | "grams" => "gram",
                        "kg" => {
                            quantity_micros = quantity_micros
                                .checked_mul(1000)
                                .ok_or(InventoryError::InvalidInput)?;
                            "gram"
                        }
                        "mg" => {
                            quantity_micros /= 1000;
                            "gram"
                        }
                        "ml" | "milliliter" | "milliliters" => "milliliter",
                        "l" | "liter" | "liters" => {
                            quantity_micros = quantity_micros
                                .checked_mul(1000)
                                .ok_or(InventoryError::InvalidInput)?;
                            "milliliter"
                        }
                        _ => return Err(InventoryError::Scale("Unsupported scale unit".to_owned())),
                    };
                    Ok(ScaleReading {
                        quantity_micros,
                        unit: output_unit.to_owned(),
                        captured_at_epoch_ms: now_epoch_ms(),
                    })
                }

                fn parse_decimal_micros(value: &str) -> Result<i64, InventoryError> {
                    let value = value.trim();
                    if value.is_empty() {
                        return Err(InventoryError::InvalidInput);
                    }
                    let (negative, unsigned) = match value.as_bytes()[0] {
                        b'-' => (true, &value[1..]),
                        b'+' => (false, &value[1..]),
                        _ => (false, value),
                    };
                    let mut parts = unsigned.split('.');
                    let whole = parts.next().ok_or(InventoryError::InvalidInput)?;
                    let fraction = parts.next().unwrap_or("");
                    if parts.next().is_some()
                        || whole.is_empty()
                        || !whole.bytes().all(|byte| byte.is_ascii_digit())
                        || fraction.len() > 6
                        || !fraction.bytes().all(|byte| byte.is_ascii_digit())
                    {
                        return Err(InventoryError::InvalidInput);
                    }
                    let whole = whole.parse::<i128>().map_err(|_| InventoryError::InvalidInput)?;
                    let fraction_value = if fraction.is_empty() {
                        0_i128
                    } else {
                        let parsed = fraction
                            .parse::<i128>()
                            .map_err(|_| InventoryError::InvalidInput)?;
                        parsed * 10_i128.pow((6 - fraction.len()) as u32)
                    };
                    let micros = whole
                        .checked_mul(i128::from(INVENTORY_SCALE))
                        .and_then(|total| total.checked_add(fraction_value))
                        .ok_or(InventoryError::InvalidInput)?;
                    let signed = if negative { -micros } else { micros };
                    i64::try_from(signed).map_err(|_| InventoryError::InvalidInput)
                }
impl InventoryEngine {
    fn store_anomaly_alert(
        &self,
        detection_key: &str,
        alert: &AnomalyAlert,
    ) -> Result<bool, InventoryError> {
        let payload = serde_json::to_vec(alert).map_err(|_| InventoryError::InvalidInput)?;
        let mut nonce = [0_u8; 12];
        OsRng.fill_bytes(&mut nonce);
        let cipher = ChaCha20Poly1305::new((&**self.alert_key).into());
        let ciphertext = cipher
            .encrypt(
                Nonce::from_slice(&nonce),
                Payload {
                    msg: &payload,
                    aad: alert.alert_uuid.as_bytes(),
                },
            )
            .map_err(|_| InventoryError::IntegrityViolation)?;
        let connection = self
            .database
            .connection
            .lock()
            .map_err(|_| InventoryError::Database)?;
        let inserted = connection.execute(
            "INSERT OR IGNORE INTO wabi_inventory_forensic_alerts (
                alert_uuid, detection_key, nonce, encrypted_payload, created_at_epoch_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                alert.alert_uuid,
                detection_key,
                nonce.as_slice(),
                ciphertext,
                alert.created_at_epoch_ms
            ],
        )?;
        Ok(inserted == 1)
    }

    pub fn list_forensic_alerts(&self, limit: u32) -> Result<Vec<AnomalyAlert>, InventoryError> {
        self.ensure_available()?;
        if !(1..=500).contains(&limit) {
            return Err(InventoryError::InvalidInput);
        }
        let connection = self
            .database
            .connection
            .lock()
            .map_err(|_| InventoryError::Database)?;
        let mut statement = connection.prepare(
            "SELECT alert_uuid, nonce, encrypted_payload
             FROM wabi_inventory_forensic_alerts
             ORDER BY created_at_epoch_ms DESC LIMIT ?1",
        )?;
        let rows = statement
            .query_map([limit], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, Vec<u8>>(1)?,
                    row.get::<_, Vec<u8>>(2)?,
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        drop(statement);
        rows.into_iter()
            .map(|(alert_uuid, nonce, ciphertext)| {
                let nonce: [u8; 12] = nonce
                    .try_into()
                    .map_err(|_| InventoryError::IntegrityViolation)?;
                let cipher = ChaCha20Poly1305::new((&**self.alert_key).into());
                let payload = cipher
                    .decrypt(
                        Nonce::from_slice(&nonce),
                        Payload {
                            msg: &ciphertext,
                            aad: alert_uuid.as_bytes(),
                        },
                    )
                    .map_err(|_| InventoryError::IntegrityViolation)?;
                let alert: AnomalyAlert =
                    serde_json::from_slice(&payload).map_err(|_| InventoryError::IntegrityViolation)?;
                if alert.alert_uuid != alert_uuid {
                    return Err(InventoryError::IntegrityViolation);
                }
                Ok(alert)
            })
            .collect()
    }

    pub fn list_scale_ports(&self) -> Result<Vec<ScalePortInfo>, InventoryError> {
        self.ensure_available()?;
        let ports = serialport::available_ports()
            .map_err(|error| InventoryError::Scale(error.to_string()))?;
        Ok(ports
            .into_iter()
            .map(|port| ScalePortInfo {
                port_name: port.port_name,
                description: format!("{:?}", port.port_type),
            })
            .collect())
    }

    pub fn start_scale_reader(
        &self,
        port_name: &str,
        baud_rate: u32,
    ) -> Result<(), InventoryError> {
        self.ensure_available()?;
        if port_name.trim().is_empty()
            || !matches!(baud_rate, 1200 | 2400 | 4800 | 9600 | 19200 | 38400 | 57600 | 115200)
        {
            return Err(InventoryError::InvalidInput);
        }
        self.stop_scale_reader()?;
        let mut port = serialport::new(port_name, baud_rate)
            .timeout(Duration::from_millis(250))
            .open()
            .map_err(|error| InventoryError::Scale(error.to_string()))?;
        let status = Arc::clone(&self.scale_status);
        {
            let mut state = status.lock().map_err(|_| InventoryError::Database)?;
            state.connected = true;
            state.latest_reading = None;
            state.last_error = None;
        }
        let (stop, receiver) = mpsc::channel();
        let thread = thread::Builder::new()
            .name("wabi-inventory-scale".to_owned())
            .spawn(move || {
                let mut line = Vec::with_capacity(64);
                loop {
                    if receiver.try_recv().is_ok() {
                        break;
                    }
                    let mut byte = [0_u8; 1];
                    match port.read(&mut byte) {
                        Ok(0) => continue,
                        Ok(_) if byte[0] == b'\n' => {
                            match parse_scale_line(&line) {
                                Ok(reading) => {
                                    if let Ok(mut state) = status.lock() {
                                        state.latest_reading = Some(reading);
                                        state.last_error = None;
                                    }
                                }
                                Err(error) => {
                                    if let Ok(mut state) = status.lock() {
                                        state.last_error = Some(error.to_string());
                                    }
                                }
                            }
                            line.clear();
                        }
                        Ok(_) if line.len() < 256 => line.push(byte[0]),
                        Ok(_) => {
                            line.clear();
                            if let Ok(mut state) = status.lock() {
                                state.last_error = Some("Scale line exceeded 256 bytes".to_owned());
                            }
                        }
                        Err(error) if error.kind() == ErrorKind::TimedOut => continue,
                        Err(error) => {
                            if let Ok(mut state) = status.lock() {
                                state.connected = false;
                                state.last_error = Some(error.to_string());
                            }
                            break;
                        }
                    }
                }
                if let Ok(mut state) = status.lock() {
                    state.connected = false;
                }
            })
            .map_err(|_| InventoryError::WorkerStart)?;
        *self
            .scale_reader
            .lock()
            .map_err(|_| InventoryError::Database)? = Some(ScaleReader {
            stop,
            thread: Some(thread),
        });
        Ok(())
    }

    pub fn get_scale_status(&self) -> Result<ScaleStatus, InventoryError> {
        self.ensure_available()?;
        self.scale_status
            .lock()
            .map(|status| status.clone())
            .map_err(|_| InventoryError::Database)
    }

    pub fn stop_scale_reader(&self) -> Result<(), InventoryError> {
        let reader = self
            .scale_reader
            .lock()
            .map_err(|_| InventoryError::Database)?
            .take();
        drop(reader);
        let mut status = self
            .scale_status
            .lock()
            .map_err(|_| InventoryError::Database)?;
        status.connected = false;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn weighted_average_cost_uses_integer_fixed_point() {
        let cost = weighted_average_cost(
            2 * INVENTORY_SCALE,
            10 * INVENTORY_SCALE,
            INVENTORY_SCALE,
            13 * INVENTORY_SCALE,
        )
        .expect("valid receipt inputs");
        assert_eq!(cost, 11 * INVENTORY_SCALE);
    }

    #[test]
    fn inverse_normal_cdf_matches_ninety_nine_percent_quantile() {
        let quantile = inverse_normal_cdf(0.99).expect("valid probability");
        assert!((quantile - 2.326_347_874).abs() < 1e-8);
    }

    #[test]
    fn seasonal_forecast_returns_nonnegative_horizon() {
        let forecast = holt_winters_forecast(
            &[10.0, 12.0, 10.0, 12.0, 11.0, 13.0],
            &ForecastParameters {
                alpha: 0.3,
                beta: 0.1,
                gamma: 0.2,
                season_length: 2,
            },
            3,
        )
        .expect("two seasonal cycles");
        assert_eq!(forecast.len(), 3);
        assert!(forecast.iter().all(|value| value.is_finite() && *value >= 0.0));
    }

    #[test]
    fn scale_parser_converts_kilograms_to_gram_micro_units() {
        let reading = parse_scale_line(b"ST,GS, 2.500 kg")
            .expect("supported scale line");
        assert_eq!(reading.quantity_micros, 2_500_000_000);
        assert_eq!(reading.unit, "gram");
    }

    #[test]
    fn decimal_parser_rejects_precision_beyond_micro_units() {
        assert_eq!(parse_decimal_micros("1.234567").unwrap(), 1_234_567);
        assert!(parse_decimal_micros("1.2345678").is_err());
    }
}
