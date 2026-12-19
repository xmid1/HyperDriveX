//! Encrypted local block vault managed by the Windows service.
//!
//! The vault is a format-v2 authenticated-encrypted HyperDrive block store
//! (`hyperdrive-storage`). Data blocks and journal records are protected with
//! AES-256-GCM. The vault data key is either derived from a user password
//! (Argon2id) or generated randomly and wrapped with Windows DPAPI.

use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use hyperdrive_control_api::VaultStatus;
use hyperdrive_dpapi::{protect, unprotect};
use hyperdrive_storage::{Durability, Store, StoreConfig, BLOCK_SIZE};
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use crate::config::{atomic_write, ServicePaths};
use crate::error::ServiceError;
use crate::logging::unix_ms;

/// Default journal size for a local vault (4 MiB).
pub const DEFAULT_VAULT_JOURNAL_BYTES: u64 = 4 * 1024 * 1024;
/// Default checkpoint slot size for a local vault (1 MiB per slot).
pub const DEFAULT_VAULT_CHECKPOINT_BYTES: u64 = 1024 * 1024;
/// Maximum blocks accepted in one control-API vault read or write.
pub const MAX_VAULT_IO_BLOCKS: u32 = 1024;
/// Maximum capacity accepted for a local vault (1 TiB).
pub const MAX_VAULT_CAPACITY_BYTES: u64 = 1024 * 1024 * 1024 * 1024;

const VAULT_META_VERSION: u32 = 1;
const VAULT_KEY_ENTROPY: &[u8] = b"HyperDriveX-VaultKey-DPAPI-V1";

/// Key custody mode for the encrypted vault.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum VaultKeyMode {
    Password,
    Dpapi,
}

impl VaultKeyMode {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Password => "password",
            Self::Dpapi => "dpapi",
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct VaultMeta {
    version: u32,
    name: String,
    key_mode: VaultKeyMode,
    disk_uuid: String,
    capacity_blocks: u64,
    journal_bytes: u64,
    checkpoint_bytes: u64,
    created_at_ms: u64,
}

impl VaultMeta {
    fn disk_uuid_bytes(&self) -> Result<[u8; 16], ServiceError> {
        let bytes = hex::decode(&self.disk_uuid).map_err(|_| {
            ServiceError::InvalidRequest("vault metadata has an invalid disk UUID".to_owned())
        })?;
        let uuid: [u8; 16] = bytes.try_into().map_err(|_| {
            ServiceError::InvalidRequest("vault metadata has an invalid disk UUID".to_owned())
        })?;
        if uuid.iter().all(|byte| *byte == 0) {
            return Err(ServiceError::InvalidRequest(
                "vault metadata has a zero disk UUID".to_owned(),
            ));
        }
        Ok(uuid)
    }

    fn store_config(&self) -> Result<StoreConfig, ServiceError> {
        Ok(StoreConfig {
            capacity_blocks: self.capacity_blocks,
            journal_bytes: self.journal_bytes,
            checkpoint_bytes: self.checkpoint_bytes,
            disk_uuid: self.disk_uuid_bytes()?,
        })
    }

    fn validate(&self) -> Result<(), ServiceError> {
        if self.version != VAULT_META_VERSION {
            return Err(ServiceError::InvalidRequest(format!(
                "unsupported vault metadata version {}",
                self.version
            )));
        }
        if self.name.trim().is_empty() || self.name.len() > 128 {
            return Err(ServiceError::InvalidRequest(
                "vault metadata has an invalid name".to_owned(),
            ));
        }
        if self.capacity_blocks == 0
            || self.capacity_blocks > MAX_VAULT_CAPACITY_BYTES / BLOCK_SIZE as u64
        {
            return Err(ServiceError::InvalidRequest(
                "vault metadata has an invalid capacity".to_owned(),
            ));
        }
        let _ = self.store_config()?;
        Ok(())
    }
}

/// Parameters for creating a new vault. The password is never logged or
/// exposed through `Debug`.
pub struct VaultCreateParams {
    pub capacity_bytes: u64,
    pub name: Option<String>,
    pub password: Option<String>,
    pub use_dpapi: bool,
    pub journal_bytes: Option<u64>,
    pub checkpoint_bytes: Option<u64>,
}

impl fmt::Debug for VaultCreateParams {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("VaultCreateParams")
            .field("capacity_bytes", &self.capacity_bytes)
            .field("name", &self.name)
            .field("password", &"<redacted>")
            .field("use_dpapi", &self.use_dpapi)
            .field("journal_bytes", &self.journal_bytes)
            .field("checkpoint_bytes", &self.checkpoint_bytes)
            .finish()
    }
}

struct OpenVault {
    store: Store,
    meta: VaultMeta,
}

/// Result of a vault write operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VaultWriteOutcome {
    pub transaction_id: u64,
    pub flushed_sequence: Option<u64>,
}

/// Manages the single encrypted local vault.
pub struct VaultManager {
    file: PathBuf,
    meta_file: PathBuf,
    key_file: PathBuf,
    default_name: String,
    active: Mutex<Option<OpenVault>>,
}

impl fmt::Debug for VaultManager {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("VaultManager")
            .field("file", &self.file)
            .field("unlocked", &self.is_unlocked())
            .finish()
    }
}

impl VaultManager {
    /// Creates a manager rooted at the service vault paths.
    #[must_use]
    pub fn new(paths: &ServicePaths, default_name: &str) -> Self {
        Self {
            file: paths.vault_file(),
            meta_file: paths.vault_meta_file(),
            key_file: paths.vault_key_file(),
            default_name: default_name.to_owned(),
            active: Mutex::new(None),
        }
    }

    /// Returns whether the vault is currently unlocked.
    #[must_use]
    pub fn is_unlocked(&self) -> bool {
        self.active
            .lock()
            .map(|guard| guard.is_some())
            .unwrap_or(false)
    }

    /// Returns the current vault status.
    pub fn status(&self) -> Result<VaultStatus, ServiceError> {
        {
            let active = self
                .active
                .lock()
                .map_err(|_| ServiceError::Internal("vault lock is poisoned".to_owned()))?;
            if let Some(open) = active.as_ref() {
                return Ok(self.open_status(open));
            }
        }
        self.locked_status()
    }

    /// Creates a new encrypted vault and leaves it unlocked.
    pub fn create(&self, params: VaultCreateParams) -> Result<VaultStatus, ServiceError> {
        let mut active = self
            .active
            .lock()
            .map_err(|_| ServiceError::Internal("vault lock is poisoned".to_owned()))?;
        if active.is_some() {
            return Err(ServiceError::AlreadyExists(
                "vault is already unlocked".to_owned(),
            ));
        }
        if self.file.exists() || self.meta_file.exists() || self.key_file.exists() {
            return Err(ServiceError::AlreadyExists(
                "an encrypted vault already exists".to_owned(),
            ));
        }
        let VaultCreateParams {
            capacity_bytes,
            name,
            password,
            use_dpapi,
            journal_bytes,
            checkpoint_bytes,
        } = params;
        if capacity_bytes == 0 || !capacity_bytes.is_multiple_of(BLOCK_SIZE as u64) {
            return Err(ServiceError::InvalidRequest(
                "vault capacity must be a nonzero 4 KiB multiple".to_owned(),
            ));
        }
        if capacity_bytes > MAX_VAULT_CAPACITY_BYTES {
            return Err(ServiceError::InvalidRequest(format!(
                "vault capacity exceeds {MAX_VAULT_CAPACITY_BYTES} bytes"
            )));
        }
        let capacity_blocks = capacity_bytes / BLOCK_SIZE as u64;
        let name = name.unwrap_or_else(|| self.default_name.clone());
        let name = name.trim().to_owned();
        if name.is_empty() || name.len() > 128 {
            return Err(ServiceError::InvalidRequest(
                "vault name must be 1..=128 bytes".to_owned(),
            ));
        }
        let journal_bytes = journal_bytes.unwrap_or(DEFAULT_VAULT_JOURNAL_BYTES);
        let checkpoint_bytes = checkpoint_bytes.unwrap_or(DEFAULT_VAULT_CHECKPOINT_BYTES);

        let (key_mode, password) = match (password, use_dpapi) {
            (Some(_), true) => {
                return Err(ServiceError::InvalidRequest(
                    "choose either a password or DPAPI key custody, not both".to_owned(),
                ));
            }
            (Some(password), false) => {
                if password.is_empty() {
                    return Err(ServiceError::InvalidRequest(
                        "vault password must not be empty".to_owned(),
                    ));
                }
                (VaultKeyMode::Password, Some(Zeroizing::new(password)))
            }
            (None, _) => (VaultKeyMode::Dpapi, None),
        };

        let disk_uuid = random_nonzero_uuid()?;
        let config = StoreConfig {
            capacity_blocks,
            journal_bytes,
            checkpoint_bytes,
            disk_uuid,
        };
        fs::create_dir_all(
            self.file
                .parent()
                .ok_or_else(|| ServiceError::Internal("vault path has no parent".to_owned()))?,
        )?;

        let created = match key_mode {
            VaultKeyMode::Password => {
                let password = password.as_deref().map(String::as_str).ok_or_else(|| {
                    ServiceError::InvalidRequest("vault password is required".to_owned())
                })?;
                Store::create_encrypted(&self.file, &config, password)
            }
            VaultKeyMode::Dpapi => {
                let key = random_nonzero_key()?;
                let protected = Zeroizing::new(protect(&key, Some(VAULT_KEY_ENTROPY))?);
                let created =
                    Store::create_encrypted_with_key(&self.file, &config, key.as_slice())?;
                if let Err(error) = atomic_write(&self.key_file, &protected) {
                    drop(created);
                    cleanup_vault_files(&self.file, &self.meta_file, &self.key_file);
                    return Err(error);
                }
                Ok(created)
            }
        };
        let (store, _report) = match created {
            Ok(pair) => pair,
            Err(error) => {
                cleanup_vault_files(&self.file, &self.meta_file, &self.key_file);
                return Err(error.into());
            }
        };

        let meta = VaultMeta {
            version: VAULT_META_VERSION,
            name,
            key_mode,
            disk_uuid: hex::encode(disk_uuid),
            capacity_blocks,
            journal_bytes,
            checkpoint_bytes,
            created_at_ms: unix_ms(),
        };
        let meta_bytes = match serde_json::to_vec_pretty(&meta) {
            Ok(bytes) => bytes,
            Err(error) => {
                drop(store);
                cleanup_vault_files(&self.file, &self.meta_file, &self.key_file);
                return Err(ServiceError::Internal(format!(
                    "serialize vault metadata: {error}"
                )));
            }
        };
        if let Err(error) = atomic_write(&self.meta_file, &meta_bytes) {
            drop(store);
            cleanup_vault_files(&self.file, &self.meta_file, &self.key_file);
            return Err(error);
        }
        let open = OpenVault { store, meta };
        let status = self.open_status(&open);
        *active = Some(open);
        Ok(status)
    }

    /// Unlocks the existing vault and leaves it unlocked.
    pub fn unlock(&self, password: Option<String>) -> Result<VaultStatus, ServiceError> {
        let mut active = self
            .active
            .lock()
            .map_err(|_| ServiceError::Internal("vault lock is poisoned".to_owned()))?;
        if active.is_some() {
            return Err(ServiceError::AlreadyExists(
                "vault is already unlocked".to_owned(),
            ));
        }
        let meta = self.load_meta()?;
        let (store, _report) = match meta.key_mode {
            VaultKeyMode::Password => {
                let password = password.ok_or_else(|| {
                    ServiceError::InvalidRequest("vault password is required".to_owned())
                })?;
                if password.is_empty() {
                    return Err(ServiceError::InvalidRequest(
                        "vault password must not be empty".to_owned(),
                    ));
                }
                let password = Zeroizing::new(password);
                Store::open_encrypted(&self.file, password.as_str())?
            }
            VaultKeyMode::Dpapi => {
                let blob = match fs::read(&self.key_file) {
                    Ok(blob) => blob,
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                        return Err(ServiceError::NotFound(
                            "vault DPAPI key file is missing".to_owned(),
                        ));
                    }
                    Err(error) => return Err(error.into()),
                };
                let key = Zeroizing::new(unprotect(&blob, Some(VAULT_KEY_ENTROPY))?);
                if key.len() != 32 {
                    return Err(ServiceError::Store(
                        hyperdrive_storage::StoreError::Encryption(
                            "DPAPI vault key has an invalid length",
                        ),
                    ));
                }
                Store::open_encrypted_with_key(&self.file, key.as_slice())?
            }
        };
        if !store.is_encrypted() || store.store_format_version() != 2 {
            return Err(ServiceError::Store(
                hyperdrive_storage::StoreError::Corrupt("vault is not a format-v2 encrypted store"),
            ));
        }
        let open = OpenVault { store, meta };
        let status = self.open_status(&open);
        *active = Some(open);
        Ok(status)
    }

    /// Locks the vault and releases the store file lock.
    pub fn lock(&self) -> Result<VaultStatus, ServiceError> {
        {
            let mut active = self
                .active
                .lock()
                .map_err(|_| ServiceError::Internal("vault lock is poisoned".to_owned()))?;
            let _ = active.take();
        }
        self.locked_status()
    }

    /// Reads `block_count` blocks at `lba` from the unlocked vault.
    pub fn read(&self, lba: u64, block_count: u32) -> Result<Vec<u8>, ServiceError> {
        validate_io_blocks(block_count)?;
        let active = self
            .active
            .lock()
            .map_err(|_| ServiceError::Internal("vault lock is poisoned".to_owned()))?;
        let open = active.as_ref().ok_or(ServiceError::VaultLocked)?;
        Ok(open.store.read_blocks(lba, block_count)?)
    }

    /// Writes whole 4 KiB blocks to the unlocked vault.
    pub fn write(
        &self,
        lba: u64,
        data: &[u8],
        durability: Durability,
        fua: bool,
    ) -> Result<VaultWriteOutcome, ServiceError> {
        let _ = validate_write_data(data)?;
        let mut active = self
            .active
            .lock()
            .map_err(|_| ServiceError::Internal("vault lock is poisoned".to_owned()))?;
        let open = active.as_mut().ok_or(ServiceError::VaultLocked)?;
        if fua {
            let transaction_id = open.store.write_blocks(lba, data, Durability::Journal)?;
            let flushed = open.store.flush()?;
            return Ok(VaultWriteOutcome {
                transaction_id,
                flushed_sequence: Some(flushed),
            });
        }
        let transaction_id = open.store.write_blocks(lba, data, durability)?;
        let flushed_sequence = if durability == Durability::Data {
            Some(transaction_id)
        } else {
            None
        };
        Ok(VaultWriteOutcome {
            transaction_id,
            flushed_sequence,
        })
    }

    /// Flushes the unlocked vault and returns the committed sequence and
    /// checkpoint generation.
    pub fn flush(&self) -> Result<(u64, u64), ServiceError> {
        let mut active = self
            .active
            .lock()
            .map_err(|_| ServiceError::Internal("vault lock is poisoned".to_owned()))?;
        let open = active.as_mut().ok_or(ServiceError::VaultLocked)?;
        let sequence = open.store.flush()?;
        Ok((sequence, open.store.generation()))
    }

    /// Trims (deallocates) blocks in the unlocked vault.
    pub fn trim(&self, lba: u64, block_count: u32) -> Result<u64, ServiceError> {
        validate_io_blocks(block_count)?;
        let mut active = self
            .active
            .lock()
            .map_err(|_| ServiceError::Internal("vault lock is poisoned".to_owned()))?;
        let open = active.as_mut().ok_or(ServiceError::VaultLocked)?;
        Ok(open.store.trim_blocks(lba, block_count)?)
    }

    fn locked_status(&self) -> Result<VaultStatus, ServiceError> {
        let exists = self.file.exists();
        if !self.meta_file.exists() {
            return Ok(VaultStatus {
                exists,
                unlocked: false,
                vault_path: Some(self.file.display().to_string()),
                ..VaultStatus::default()
            });
        }
        let meta = self.load_meta()?;
        let capacity_bytes = meta.capacity_blocks.saturating_mul(BLOCK_SIZE as u64);
        Ok(VaultStatus {
            exists,
            unlocked: false,
            name: Some(meta.name),
            key_mode: Some(meta.key_mode.as_str().to_owned()),
            capacity_blocks: Some(meta.capacity_blocks),
            capacity_bytes: Some(capacity_bytes),
            vault_path: Some(self.file.display().to_string()),
            ..VaultStatus::default()
        })
    }

    fn open_status(&self, open: &OpenVault) -> VaultStatus {
        VaultStatus {
            exists: true,
            unlocked: true,
            name: Some(open.meta.name.clone()),
            key_mode: Some(open.meta.key_mode.as_str().to_owned()),
            capacity_blocks: Some(open.store.capacity_blocks()),
            capacity_bytes: Some(open.store.capacity_bytes()),
            allocated_blocks: Some(open.store.allocated_blocks()),
            mapped_blocks: Some(open.store.mapped_blocks() as u64),
            format_version: Some(open.store.store_format_version()),
            key_epoch: open.store.key_epoch(),
            generation: Some(open.store.generation()),
            last_committed_sequence: Some(open.store.last_committed_sequence()),
            journal_bytes_used: Some(open.store.journal_bytes_used()),
            image_bytes: Some(open.store.image_len()),
            vault_path: Some(self.file.display().to_string()),
        }
    }

    fn load_meta(&self) -> Result<VaultMeta, ServiceError> {
        let bytes = match fs::read(&self.meta_file) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Err(ServiceError::NotFound(
                    "vault metadata file is missing".to_owned(),
                ));
            }
            Err(error) => return Err(error.into()),
        };
        let meta: VaultMeta = serde_json::from_slice(&bytes)
            .map_err(|_| ServiceError::InvalidRequest("vault metadata is corrupt".to_owned()))?;
        meta.validate()?;
        Ok(meta)
    }
}

fn validate_io_blocks(block_count: u32) -> Result<(), ServiceError> {
    if block_count == 0 || block_count > MAX_VAULT_IO_BLOCKS {
        return Err(ServiceError::InvalidRequest(format!(
            "block_count must be in 1..={MAX_VAULT_IO_BLOCKS}"
        )));
    }
    Ok(())
}

fn validate_write_data(data: &[u8]) -> Result<u32, ServiceError> {
    if data.is_empty() || !data.len().is_multiple_of(BLOCK_SIZE) {
        return Err(ServiceError::InvalidRequest(
            "vault write data must contain whole 4 KiB blocks".to_owned(),
        ));
    }
    let block_count = u32::try_from(data.len() / BLOCK_SIZE)
        .map_err(|_| ServiceError::InvalidRequest("vault write data is too large".to_owned()))?;
    validate_io_blocks(block_count)?;
    Ok(block_count)
}

fn cleanup_vault_files(file: &Path, meta: &Path, key: &Path) {
    let _ = fs::remove_file(file);
    let _ = fs::remove_file(meta);
    let _ = fs::remove_file(key);
}

fn random_nonzero_uuid() -> Result<[u8; 16], ServiceError> {
    let mut bytes = [0_u8; 16];
    loop {
        getrandom::fill(&mut bytes)
            .map_err(|_| ServiceError::Internal("system randomness unavailable".to_owned()))?;
        if bytes.iter().any(|byte| *byte != 0) {
            return Ok(bytes);
        }
    }
}

fn random_nonzero_key() -> Result<Zeroizing<Vec<u8>>, ServiceError> {
    loop {
        let mut key = Zeroizing::new(vec![0_u8; 32]);
        getrandom::fill(&mut key)
            .map_err(|_| ServiceError::Internal("system randomness unavailable".to_owned()))?;
        if key.iter().any(|byte| *byte != 0) {
            return Ok(key);
        }
    }
}
