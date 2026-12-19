//! DPAPI-protected Windows service identity custody.

use std::fs;
use std::path::Path;

use hyperdrive_dpapi::{protect, unprotect};
use hyperdrive_secure_transport::DeviceIdentity;
use zeroize::Zeroizing;

use crate::config::atomic_write;
use crate::error::ServiceError;

const IDENTITY_FILE_MAGIC: &[u8; 8] = b"HDXID001";
const IDENTITY_ENTROPY: &[u8] = b"HyperDriveX-Identity-DPAPI-V1";

/// Loads the service's TLS identity from `path`, or generates and DPAPI-protects
/// a new identity when the file does not exist.
///
/// The returned boolean is true when a new identity was created.
pub fn load_or_create_identity(path: &Path) -> Result<(DeviceIdentity, bool), ServiceError> {
    if path.exists() {
        return load_identity(path).map(|identity| (identity, false));
    }
    let identity = DeviceIdentity::generate()
        .map_err(|error| ServiceError::Identity(format!("generate identity: {error}")))?;
    save_identity(path, &identity)?;
    Ok((identity, true))
}

/// Loads and unprotects an existing identity file.
pub fn load_identity(path: &Path) -> Result<DeviceIdentity, ServiceError> {
    let stored = fs::read(path)?;
    let blob = stored
        .strip_prefix(IDENTITY_FILE_MAGIC.as_slice())
        .ok_or_else(|| ServiceError::Identity("identity file has an invalid header".to_owned()))?;
    let bundle = Zeroizing::new(unprotect(blob, Some(IDENTITY_ENTROPY))?);
    DeviceIdentity::from_bundle(&bundle)
        .map_err(|error| ServiceError::Identity(format!("decode identity bundle: {error}")))
}

/// DPAPI-protects and atomically writes an identity file.
pub fn save_identity(path: &Path, identity: &DeviceIdentity) -> Result<(), ServiceError> {
    let bundle = Zeroizing::new(identity.to_bundle());
    let blob = Zeroizing::new(protect(&bundle, Some(IDENTITY_ENTROPY))?);
    let mut file = Vec::with_capacity(IDENTITY_FILE_MAGIC.len() + blob.len());
    file.extend_from_slice(IDENTITY_FILE_MAGIC);
    file.extend_from_slice(&blob);
    atomic_write(path, &file)
}
