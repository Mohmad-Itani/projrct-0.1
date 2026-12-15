use crate::AppError;
use argon2::{Algorithm, Argon2, Params, Version};
use rusqlite::Connection;
use std::{
    path::Path,
    sync::{Arc, Mutex},
};
use zeroize::Zeroizing;

const ARGON_MEMORY_KIB: u32 = 65_536;
const ARGON_ITERATIONS: u32 = 4;
const ARGON_LANES: u32 = 4;
const ARGON_OUTPUT_BYTES: usize = 32;

#[derive(Clone)]
pub struct DatabaseState {
    pub(crate) connection: Arc<Mutex<Connection>>,
}

pub fn derive_database_key(
    master_password: &[u8],
    hwid: &[u8; 64],
    persistent_salt: &[u8; 16],
) -> Result<Zeroizing<[u8; ARGON_OUTPUT_BYTES]>, AppError> {
    let mut password_and_hwid =
        Zeroizing::new(Vec::with_capacity(23 + master_password.len() + hwid.len()));
    password_and_hwid.extend_from_slice(b"Wabi DB key v1\0");
    password_and_hwid.extend_from_slice(&(master_password.len() as u64).to_be_bytes());
    password_and_hwid.extend_from_slice(master_password);
    password_and_hwid.extend_from_slice(hwid);

    let params = Params::new(
        ARGON_MEMORY_KIB,
        ARGON_ITERATIONS,
        ARGON_LANES,
        Some(ARGON_OUTPUT_BYTES),
    )
    .map_err(|_| AppError::Internal)?;
    let argon2 = Argon2::new(Algorithm::Argon2id, Version::V0x13, params);
    let mut key = Zeroizing::new([0_u8; ARGON_OUTPUT_BYTES]);
    argon2
        .hash_password_into(&password_and_hwid, persistent_salt, &mut *key)
        .map_err(|_| AppError::Internal)?;
    Ok(key)
}

pub fn open_encrypted_database(
    path: impl AsRef<Path>,
    master_password: &[u8],
    hwid: &[u8; 64],
    persistent_salt: &[u8; 16],
) -> Result<DatabaseState, AppError> {
    let key = derive_database_key(master_password, hwid, persistent_salt)?;
    open_encrypted_database_with_key(path, &key)
}

pub(crate) fn open_encrypted_database_with_key(
    path: impl AsRef<Path>,
    key: &[u8; ARGON_OUTPUT_BYTES],
) -> Result<DatabaseState, AppError> {
    let key_hex = Zeroizing::new(hex::encode(&*key));
    let mut key_pragma = Zeroizing::new(String::with_capacity(key_hex.len() + 19));
    key_pragma.push_str("PRAGMA key = \"x'");
    key_pragma.push_str(key_hex.as_str());
    key_pragma.push_str("'\";");
    let connection = Connection::open(path)?;

    connection
        .execute_batch(key_pragma.as_str())
        .map_err(|_| AppError::DatabaseUnavailable)?;
    connection.execute_batch(
        "PRAGMA cipher_page_size = 4096;
         PRAGMA kdf_iter = 256000;
         PRAGMA cipher_hmac_algorithm = HMAC_SHA512;
         PRAGMA cipher_kdf_algorithm = PBKDF2_HMAC_SHA512;
         PRAGMA journal_mode = WAL;
         PRAGMA synchronous = NORMAL;
         PRAGMA foreign_keys = ON;
         PRAGMA secure_delete = ON;",
    )?;

    connection
        .query_row("SELECT count(*) FROM sqlite_master", [], |_| Ok(()))
        .map_err(|_| AppError::DatabaseUnavailable)?;

    migrate_cash_flow_account_categories(&connection)?;
    migrate_procurement_columns(&connection)?;
    let schema = include_str!("../sql/init.sql");
    connection.execute_batch(schema)?;

    Ok(DatabaseState {
        connection: Arc::new(Mutex::new(connection)),
    })
}

fn migrate_procurement_columns(connection: &Connection) -> Result<(), rusqlite::Error> {
    let additions = [
        ("wabi_suppliers", "legal_name", "TEXT NOT NULL DEFAULT ''"),
        ("wabi_suppliers", "tax_registration_number", "BLOB"),
        ("wabi_suppliers", "domain_category", "TEXT NOT NULL DEFAULT 'Retail_Wholesaler'"),
        ("wabi_suppliers", "payment_terms_days", "INTEGER NOT NULL DEFAULT 0"),
        ("wabi_suppliers", "credit_limit_micros", "INTEGER NOT NULL DEFAULT 0"),
        ("wabi_suppliers", "lead_time_mean_days_micros", "INTEGER NOT NULL DEFAULT 0"),
        ("wabi_suppliers", "lead_time_std_dev_days_micros", "INTEGER NOT NULL DEFAULT 0"),
        ("wabi_suppliers", "ahp_composite_score_micros", "INTEGER NOT NULL DEFAULT 0"),
        ("wabi_suppliers", "bank_details_encrypted", "BLOB"),
        ("wabi_purchase_orders", "po_number", "TEXT NOT NULL DEFAULT ''"),
        ("wabi_purchase_orders", "status_fsm", "TEXT NOT NULL DEFAULT 'Draft'"),
        ("wabi_purchase_orders", "expected_delivery_epoch", "INTEGER"),
        ("wabi_purchase_orders", "subtotal_micros", "INTEGER NOT NULL DEFAULT 0"),
        ("wabi_purchase_orders", "tax_micros", "INTEGER NOT NULL DEFAULT 0"),
        ("wabi_purchase_orders", "shipping_landed_estimate_micros", "INTEGER NOT NULL DEFAULT 0"),
        ("wabi_purchase_orders", "total_micros", "INTEGER NOT NULL DEFAULT 0"),
        ("wabi_purchase_orders", "approval_ed25519_sig", "BLOB"),
        ("wabi_purchase_order_lines", "unit_price_micros", "INTEGER NOT NULL DEFAULT 0"),
    ];
    for (table, column, declaration) in additions {
        let exists: bool = connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1)",
            [table],
            |row| row.get(0),
        )?;
        if !exists {
            continue;
        }
        let mut statement = connection.prepare(&format!("PRAGMA table_info({table})"))?;
        let columns = statement
            .query_map([], |row| row.get::<_, String>(1))?
            .collect::<Result<Vec<_>, _>>()?;
        if !columns.iter().any(|existing| existing == column) {
            connection.execute_batch(&format!(
                "ALTER TABLE {table} ADD COLUMN {column} {declaration};"
            ))?;
        }
    }
    let has_suppliers: bool = connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='wabi_suppliers')",
        [],
        |row| row.get(0),
    )?;
    if has_suppliers {
        connection.execute(
            "UPDATE wabi_suppliers SET legal_name = name WHERE legal_name = ''",
            [],
        )?;
    }
    let has_purchase_orders: bool = connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='wabi_purchase_orders')",
        [],
        |row| row.get(0),
    )?;
    if has_purchase_orders {
        connection.execute(
            "UPDATE wabi_purchase_orders
             SET po_number = purchase_order_uuid
             WHERE po_number = '' AND purchase_order_uuid IS NOT NULL",
            [],
        )?;
    }
    Ok(())
}

fn migrate_cash_flow_account_categories(connection: &Connection) -> Result<(), rusqlite::Error> {
    let chart_exists: bool = connection.query_row(
        "SELECT EXISTS(
            SELECT 1 FROM sqlite_master
            WHERE type = 'table' AND name = 'wabi_chart_of_accounts'
        )",
        [],
        |row| row.get(0),
    )?;
    if !chart_exists {
        return Ok(());
    }

    let has_category = {
        let mut statement = connection.prepare("PRAGMA table_info(wabi_chart_of_accounts)")?;
        let rows = statement.query_map([], |row| row.get::<_, String>(1))?;
        rows.collect::<Result<Vec<_>, _>>()?
            .iter()
            .any(|column| column == "cash_flow_category")
    };
    if !has_category {
        connection.execute_batch(
            "ALTER TABLE wabi_chart_of_accounts
                ADD COLUMN cash_flow_category TEXT NOT NULL DEFAULT 'unclassified'
                CHECK (cash_flow_category IN (
                    'cash', 'operating', 'investing', 'financing', 'unclassified'
                ));
             UPDATE wabi_chart_of_accounts SET cash_flow_category = 'cash'
                WHERE account_code IN ('1110', '1120');
             UPDATE wabi_chart_of_accounts SET cash_flow_category = 'operating'
                WHERE account_code IN (
                    '1130', '1200', '1210', '2100', '2110', '2120', '2230', '2400',
                    '4100', '5100', '6100', '7000'
                );
             UPDATE wabi_chart_of_accounts SET cash_flow_category = 'investing'
                WHERE account_code IN ('1500', '1590');
             UPDATE wabi_chart_of_accounts SET cash_flow_category = 'financing'
                WHERE account_code = '3000';",
        )?;
    }
    Ok(())
}
