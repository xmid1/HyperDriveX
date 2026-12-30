//! Service-wide error type and mapping to public control API errors.

use std::fmt;
use std::io;

use hyperdrive_control_api::ApiError;
use hyperdrive_dpapi::DpapiError;
use hyperdrive_storage::StoreError;

/// Internal service error. `Display` text is safe to return to the local
/// desktop client; secrets are never embedded in these variants.
#[derive(Debug)]
pub enum ServiceError {
    Io(io::Error),
    Config(String),
    Identity(String),
    Dpapi(DpapiError),
    Pairing(String),
    Connection(String),
    NotConnected,
    NotFound(String),
    AlreadyExists(String),
    InvalidRequest(String),
    VaultLocked,
    WrongCredentials(String),
    Store(StoreError),
    Internal(String),
    Unsupported(String),
    FpsMonitorUnavailable(String),
}

impl ServiceError {
    /// Stable machine-readable error code for the control API.
    #[must_use]
    pub fn code(&self) -> &'static str {
        match self {
            Self::Io(_) => "io_error",
            Self::Config(_) => "config_error",
            Self::Identity(_) => "identity_error",
            Self::Dpapi(_) => "dpapi_error",
            Self::Pairing(_) => "pairing_failed",
            Self::Connection(_) => "connection_error",
            Self::NotConnected => "not_connected",
            Self::NotFound(_) => "not_found",
            Self::AlreadyExists(_) => "already_exists",
            Self::InvalidRequest(_) => "invalid_request",
            Self::VaultLocked => "vault_locked",
            Self::WrongCredentials(_) => "wrong_credentials",
            Self::Store(error) => match error {
                StoreError::WrongKey => "wrong_credentials",
                StoreError::InvalidRequest(_) => "invalid_request",
                StoreError::Locked => "store_locked",
                _ => "storage_error",
            },
            Self::Internal(_) => "internal",
            Self::Unsupported(_) => "unsupported",
            Self::FpsMonitorUnavailable(_) => "fps_monitor_unavailable",
        }
    }

    /// Converts to the public control API error.
    #[must_use]
    pub fn to_api_error(&self) -> ApiError {
        ApiError::new(self.code(), self.to_string())
    }
}

impl fmt::Display for ServiceError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(formatter, "I/O error: {error}"),
            Self::Config(message) => write!(formatter, "configuration error: {message}"),
            Self::Identity(message) => write!(formatter, "identity error: {message}"),
            Self::Dpapi(error) => write!(formatter, "DPAPI error: {error}"),
            Self::Pairing(message) => write!(formatter, "pairing error: {message}"),
            Self::Connection(message) => write!(formatter, "connection error: {message}"),
            Self::NotConnected => formatter.write_str("no HyperDrive phone is connected"),
            Self::NotFound(message) => write!(formatter, "not found: {message}"),
            Self::AlreadyExists(message) => write!(formatter, "already exists: {message}"),
            Self::InvalidRequest(message) => write!(formatter, "invalid request: {message}"),
            Self::VaultLocked => formatter.write_str("encrypted vault is locked"),
            Self::WrongCredentials(message) => write!(formatter, "wrong credentials: {message}"),
            Self::Store(error) => write!(formatter, "storage error: {error}"),
            Self::Internal(message) => write!(formatter, "internal error: {message}"),
            Self::Unsupported(message) => write!(formatter, "unsupported: {message}"),
            Self::FpsMonitorUnavailable(message) => {
                write!(formatter, "FPS monitor unavailable: {message}")
            }
        }
    }
}

impl std::error::Error for ServiceError {}

impl From<io::Error> for ServiceError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<DpapiError> for ServiceError {
    fn from(error: DpapiError) -> Self {
        Self::Dpapi(error)
    }
}

impl From<StoreError> for ServiceError {
    fn from(error: StoreError) -> Self {
        match error {
            StoreError::WrongKey => {
                Self::WrongCredentials("wrong password or key for encrypted vault".to_owned())
            }
            other => Self::Store(other),
        }
    }
}
