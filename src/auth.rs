use crate::{database::DatabaseState, AppError};
use argon2::{
    password_hash::{
        rand_core::OsRng, PasswordHash, PasswordHasher, PasswordVerifier, SaltString,
    },
    Algorithm, Argon2, Params, Version,
};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use rand::{rngs::OsRng, RngCore};
use rusqlite::OptionalExtension;
use serde::Serialize;
use std::time::{SystemTime, UNIX_EPOCH};
use uuid::Uuid;
use zeroize::Zeroizing;

const PASSWORD_MEMORY_KIB: u32 = 65_536;
const PASSWORD_ITERATIONS: u32 = 4;
const PASSWORD_LANES: u32 = 4;
const MAX_LOCK_SECONDS: u64 = 86_400;

#[derive(Debug, Clone, Copy)]
#[repr(u64)]
pub enum Permission {
    ViewFinance = 1_u64 << 0,
    ModifyInventory = 1_u64 << 1,
    ManageAppointments = 1_u64 << 2,
    ExportData = 1_u64 << 3,
    ViewClients = 1_u64 << 4,
    ManageClients = 1_u64 << 5,
    ViewClinicalRecords = 1_u64 << 6,
    ManageClinicalRecords = 1_u64 << 7,
    ManageSalonProfiles = 1_u64 << 8,
    ManageStoreProfiles = 1_u64 << 9,
    ViewSalonProfiles = 1_u64 << 10,
    ViewStoreProfiles = 1_u64 << 11,
    ViewAppointments = 1_u64 << 12,
    ViewInventory = 1_u64 << 13,
    ManageInventory = 1_u64 << 14,
    ManageStocktakes = 1_u64 << 15,
    ProcessSales = 1_u64 << 16,
    ManageRegister = 1_u64 << 17,
    ManageFiscalization = 1_u64 << 18,
    ViewAccounting = 1_u64 << 19,
    ManageAccounting = 1_u64 << 20,
    ApproveExpenses = 1_u64 << 21,
    PostJournals = 1_u64 << 22,
    SealAccountingPeriods = 1_u64 << 23,
    ManageFixedAssets = 1_u64 << 24,
    ViewRevenuePrograms = 1_u64 << 25,
    ManagePackages = 1_u64 << 26,
    RedeemPackages = 1_u64 << 27,
    ManageVouchers = 1_u64 << 28,
    ManagePromotions = 1_u64 << 29,
    ViewRecommendations = 1_u64 << 30,
    ManageLoyalty = 1_u64 << 31,
    ViewAnalytics = 1_u64 << 32,
    ManageProcurement = 1_u64 << 33,
}

impl Permission {
    pub const fn mask(self) -> u64 {
        self as u64
    }
}

#[derive(Debug, Serialize)]
pub struct AuthSession {
    pub user_id: String,
    pub username: String,
    pub permissions_bitmask: u64,
    pub session_token: String,
}

pub fn has_permission(user_mask: u64, required_mask: u64) -> bool {
    user_mask & required_mask == required_mask
}

fn password_hasher() -> Result<Argon2<'static>, AppError> {
    let params = Params::new(
        PASSWORD_MEMORY_KIB,
        PASSWORD_ITERATIONS,
        PASSWORD_LANES,
        None,
    )
    .map_err(|_| AppError::Internal)?;
    Ok(Argon2::new(Algorithm::Argon2id, Version::V0x13, params))
}

pub fn hash_password(password: &[u8]) -> Result<String, AppError> {
    let salt = SaltString::generate(&mut OsRng);
    let hash = password_hasher()?
        .hash_password(password, &salt)
        .map_err(|_| AppError::Internal)?;
    Ok(hash.to_string())
}

pub fn create_user(
    database: &DatabaseState,
    username: &str,
    password: &[u8],
    role_id: i64,
) -> Result<String, AppError> {
    if username.is_empty() || username.len() > 128 || password.is_empty() {
        return Err(AppError::InvalidInput);
    }

    let user_id = Uuid::new_v4().to_string();
    let password_hash = hash_password(password)?;
    let connection = database
        .connection
        .lock()
        .map_err(|_| AppError::DatabaseUnavailable)?;
    connection.execute(
        "INSERT INTO wabi_users (user_id, username, password_hash, role_id)
         VALUES (?1, ?2, ?3, ?4)",
        rusqlite::params![user_id, username, password_hash, role_id],
    )?;
    Ok(user_id)
}

pub fn bootstrap_owner(
    database: &DatabaseState,
    username: &str,
    password: &[u8],
) -> Result<String, AppError> {
    if username.is_empty() || username.len() > 128 || password.is_empty() {
        return Err(AppError::InvalidInput);
    }
    let user_id = Uuid::new_v4().to_string();
    let password_hash = hash_password(password)?;
    let mut connection = database
        .connection
        .lock()
        .map_err(|_| AppError::DatabaseUnavailable)?;
    let transaction =
        connection.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let user_count: i64 =
        transaction.query_row("SELECT count(*) FROM wabi_users", [], |row| row.get(0))?;
    if user_count != 0 {
        return Err(AppError::Forbidden);
    }
    transaction.execute(
        "INSERT INTO wabi_users (user_id, username, password_hash, role_id)
         VALUES (?1, ?2, ?3, 1)",
        rusqlite::params![user_id, username, password_hash],
    )?;
    transaction.commit()?;
    Ok(user_id)
}

fn burn_unknown_user_verification(password: &[u8]) -> Result<(), AppError> {
    let salt = SaltString::generate(&mut OsRng);
    password_hasher()?
        .hash_password(password, &salt)
        .map_err(|_| AppError::Internal)?;
    Ok(())
}

fn now_unix_seconds() -> Result<i64, AppError> {
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| AppError::Internal)?
        .as_secs();
    i64::try_from(seconds).map_err(|_| AppError::Internal)
}

fn lock_duration_seconds(failed_attempts: u32) -> u64 {
    if failed_attempts < 3 {
        return 0;
    }
    60_u64
        .saturating_mul(1_u64.checked_shl(failed_attempts - 3).unwrap_or(u64::MAX))
        .min(MAX_LOCK_SECONDS)
}

pub fn login(
    database: &DatabaseState,
    username: &str,
    password: &[u8],
) -> Result<AuthSession, AppError> {
    if username.is_empty() || username.len() > 128 || password.is_empty() {
        return Err(AppError::InvalidCredentials);
    }
    let now = now_unix_seconds()?;
    let mut connection = database
        .connection
        .lock()
        .map_err(|_| AppError::DatabaseUnavailable)?;
    let transaction = connection.transaction()?;

    let user = transaction
        .query_row(
            "SELECT u.user_id, u.username, u.password_hash,
                    u.failed_login_attempts, u.lockout_until_timestamp,
                    r.permissions_bitmask, u.is_active
             FROM wabi_users AS u
             JOIN wabi_roles AS r ON r.role_id = u.role_id
             WHERE u.username = ?1 COLLATE NOCASE",
            [username],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, u32>(3)?,
                    row.get::<_, Option<i64>>(4)?,
                    row.get::<_, i64>(5)? as u64,
                    row.get::<_, bool>(6)?,
                ))
            },
        )
        .optional()?;

    let Some((user_id, stored_username, stored_hash, failed_attempts, lockout, mask, active)) =
        user
    else {
        burn_unknown_user_verification(password)?;
        return Err(AppError::InvalidCredentials);
    };

    if !active {
        return Err(AppError::InvalidCredentials);
    }
    if let Some(until) = lockout.filter(|until| *until > now) {
        transaction.commit()?;
        return Err(AppError::AccountLocked {
            retry_after_seconds: (until - now) as u64,
        });
    }

    let parsed_hash = PasswordHash::new(&stored_hash).map_err(|_| AppError::Internal)?;
    if password_hasher()?
        .verify_password(password, &parsed_hash)
        .is_err()
    {
        let updated_attempts = failed_attempts.saturating_add(1);
        let lock_seconds = lock_duration_seconds(updated_attempts);
        let lock_until = if lock_seconds == 0 {
            None
        } else {
            Some(now.saturating_add(lock_seconds as i64))
        };
        transaction.execute(
            "UPDATE wabi_users
             SET failed_login_attempts = ?1, lockout_until_timestamp = ?2
             WHERE user_id = ?3",
            rusqlite::params![updated_attempts, lock_until, user_id],
        )?;
        transaction.commit()?;
        if let Some(until) = lock_until {
            return Err(AppError::AccountLocked {
                retry_after_seconds: (until - now) as u64,
            });
        }
        return Err(AppError::InvalidCredentials);
    }

    transaction.execute(
        "UPDATE wabi_users
         SET failed_login_attempts = 0, lockout_until_timestamp = NULL
         WHERE user_id = ?1",
        [&user_id],
    )?;
    transaction.commit()?;

    let mut session_token_bytes = Zeroizing::new([0_u8; 32]);
    OsRng.fill_bytes(&mut *session_token_bytes);
    Ok(AuthSession {
        user_id,
        username: stored_username,
        permissions_bitmask: mask,
        session_token: URL_SAFE_NO_PAD.encode(&*session_token_bytes),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lockout_uses_exponential_delay_and_a_one_day_ceiling() {
        assert_eq!(lock_duration_seconds(2), 0);
        assert_eq!(lock_duration_seconds(3), 60);
        assert_eq!(lock_duration_seconds(4), 120);
        assert_eq!(lock_duration_seconds(5), 240);
        assert_eq!(lock_duration_seconds(20), MAX_LOCK_SECONDS);
    }

    #[test]
    fn permission_check_requires_every_requested_bit() {
        assert!(has_permission(0b1011, 0b0011));
        assert!(!has_permission(0b0001, 0b0011));
        assert!(has_permission(u64::MAX, 1_u64 << 63));
    }
}
