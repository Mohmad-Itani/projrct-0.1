use serde::Serialize;
use thiserror::Error;

#[derive(Debug, Error, Serialize)]
#[serde(tag = "code", content = "details", rename_all = "snake_case")]
pub enum AppError {
    #[error("The license is missing, invalid, or for another device.")]
    LicenseRejected,
    #[error("The username or password is invalid.")]
    InvalidCredentials,
    #[error("The account is temporarily locked.")]
    AccountLocked { retry_after_seconds: u64 },
    #[error("The requested input is invalid.")]
    InvalidInput,
    #[error("The active user is not authorized for this operation.")]
    Forbidden,
    #[error("No conflict-free appointment slot is available.")]
    NoAvailability,
    #[error("The requested appointment state transition is invalid.")]
    InvalidTransition,
    #[error("The local accounting or signature integrity check failed.")]
    IntegrityViolation,
    #[error("The requested scheduling record was not found.")]
    SchedulingRecordNotFound,
    #[error("The requested inventory record was not found.")]
    InventoryRecordNotFound,
    #[error("The requested POS record was not found.")]
    PosRecordNotFound,
    #[error("The POS session or invoice state is invalid.")]
    InvalidPosState,
    #[error("POS fiscal signing is not configured by the host.")]
    PosFiscalKeyUnavailable,
    #[error("The POS peripheral operation failed.")]
    PosPeripheralFailure,
    #[error("The requested accounting record was not found.")]
    AccountingRecordNotFound,
    #[error("The accounting entry is invalid or unbalanced.")]
    InvalidAccountingEntry,
    #[error("The accounting period is closed or sealed.")]
    AccountingPeriodClosed,
    #[error("The accounting integrity or signature check failed.")]
    AccountingIntegrityFailure,
    #[error("A likely duplicate expense or vendor invoice was detected.")]
    DuplicateExpenseDetected,
    #[error("Insufficient unexpired inventory is available.")]
    InsufficientInventory,
    #[error("The local database is unavailable.")]
    DatabaseUnavailable,
    #[error("The operation could not be completed.")]
    Internal,
}

impl From<rusqlite::Error> for AppError {
    fn from(_: rusqlite::Error) -> Self {
        Self::DatabaseUnavailable
    }
}

impl From<argon2::password_hash::Error> for AppError {
    fn from(_: argon2::password_hash::Error) -> Self {
        Self::Internal
    }
}
