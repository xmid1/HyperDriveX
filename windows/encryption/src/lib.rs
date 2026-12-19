//! HyperDrive at-rest block encryption using AES-256-GCM.

mod migration;

pub use migration::{
    EncryptionMigrationAction, EncryptionMigrationController, EncryptionMigrationError,
    EncryptionMigrationPhase, EncryptionMode,
};

use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fmt;
use subtle::ConstantTimeEq;
use zeroize::{Zeroize, ZeroizeOnDrop};

pub const AES_256_KEY_LEN: usize = 32;
pub const GCM_TAG_LEN: usize = 16;
pub const GCM_NONCE_LEN: usize = 12;
/// Stable on-disk algorithm identifier for AES-256-GCM store encryption.
pub const ENCRYPTION_ALGORITHM_AES_256_GCM: u16 = 1;
/// Argon2id salt length used for password-derived store keys.
pub const KDF_SALT_LEN: usize = 32;
/// Domain-separated verifier length stored in encrypted superblocks.
pub const KEY_VERIFIER_LEN: usize = 32;
const KEY_VERIFIER_DOMAIN: &[u8] = b"HDX-KEY-VERIFIER-V1";

/// Metadata used to build the AES-GCM additional authenticated data.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiskIdentity {
    pub disk_uuid: [u8; 16],
    pub lba: u64,
    pub block_len: u32,
    pub key_epoch: u64,
    pub format_version: u32,
}

impl DiskIdentity {
    pub fn new(
        disk_uuid: [u8; 16],
        lba: u64,
        block_len: u32,
        key_epoch: u64,
        format_version: u32,
    ) -> Self {
        Self {
            disk_uuid,
            lba,
            block_len,
            key_epoch,
            format_version,
        }
    }

    pub fn build_aad(&self) -> Vec<u8> {
        let mut aad = Vec::new();
        aad.extend_from_slice(&self.disk_uuid);
        aad.extend_from_slice(&self.lba.to_le_bytes());
        aad.extend_from_slice(&self.block_len.to_le_bytes());
        aad.extend_from_slice(&self.key_epoch.to_le_bytes());
        aad.extend_from_slice(&self.format_version.to_le_bytes());
        aad
    }
}

/// Errors returned by the encryption helpers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EncryptionError {
    InvalidNonce,
    InvalidData,
    DecryptionFailure,
}

impl fmt::Display for EncryptionError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidNonce => formatter.write_str("invalid GCM nonce length"),
            Self::InvalidData => formatter.write_str("invalid data length"),
            Self::DecryptionFailure => {
                formatter.write_str("block decryption failed (wrong key or corrupted data)")
            }
        }
    }
}

impl std::error::Error for EncryptionError {}

/// AES-256-GCM engine for HyperDrive block encryption.
#[derive(Clone, Zeroize, ZeroizeOnDrop)]
pub struct EncryptionEngine {
    key: [u8; AES_256_KEY_LEN],
}

impl fmt::Debug for EncryptionEngine {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("EncryptionEngine")
            .field("key", &"<redacted>")
            .finish()
    }
}

impl EncryptionEngine {
    pub fn new(key: [u8; AES_256_KEY_LEN]) -> Self {
        Self { key }
    }

    pub fn encrypt(
        &self,
        aad: &[u8],
        plaintext: &[u8],
        nonce: &[u8; GCM_NONCE_LEN],
    ) -> Result<Vec<u8>, EncryptionError> {
        use aes_gcm::{
            aead::{Aead, Payload},
            Aes256Gcm, KeyInit, Nonce,
        };

        if nonce.len() != GCM_NONCE_LEN {
            return Err(EncryptionError::InvalidNonce);
        }
        let cipher =
            Aes256Gcm::new_from_slice(&self.key).map_err(|_| EncryptionError::InvalidData)?;
        let nonce = Nonce::from_slice(nonce);
        let payload = Payload {
            msg: plaintext,
            aad,
        };
        cipher
            .encrypt(nonce, payload)
            .map_err(|_| EncryptionError::InvalidData)
    }

    /// Computes a domain-separated HMAC-SHA256 using the engine's secret key.
    ///
    /// Used to authenticate public store metadata (for example superblocks)
    /// without exposing or duplicating the encryption key.
    #[must_use]
    pub fn keyed_mac(&self, domain: &[u8], data: &[u8]) -> [u8; 32] {
        use hmac::{Hmac, Mac};
        let Ok(mut mac) = <Hmac<Sha256> as Mac>::new_from_slice(&self.key) else {
            return [0u8; 32];
        };
        mac.update(domain);
        mac.update(data);
        mac.finalize().into_bytes().into()
    }

    /// Constant-time verification of [`EncryptionEngine::keyed_mac`].
    #[must_use]
    pub fn verify_keyed_mac(&self, domain: &[u8], data: &[u8], expected: &[u8; 32]) -> bool {
        use hmac::{Hmac, Mac};
        let Ok(mut mac) = <Hmac<Sha256> as Mac>::new_from_slice(&self.key) else {
            return false;
        };
        mac.update(domain);
        mac.update(data);
        mac.verify_slice(expected).is_ok()
    }

    pub fn decrypt(
        &self,
        aad: &[u8],
        ciphertext: &[u8],
        nonce: &[u8; GCM_NONCE_LEN],
    ) -> Result<Vec<u8>, EncryptionError> {
        use aes_gcm::{
            aead::{Aead, Payload},
            Aes256Gcm, KeyInit, Nonce,
        };

        if nonce.len() != GCM_NONCE_LEN {
            return Err(EncryptionError::InvalidNonce);
        }
        let cipher =
            Aes256Gcm::new_from_slice(&self.key).map_err(|_| EncryptionError::InvalidData)?;
        let nonce = Nonce::from_slice(nonce);
        let payload = Payload {
            msg: ciphertext,
            aad,
        };
        cipher
            .decrypt(nonce, payload)
            .map_err(|_| EncryptionError::DecryptionFailure)
    }
}

/// Derive a unique GCM nonce for a data-block write.
///
/// The nonce is derived from a per-store prefix, the block index (LBA), the key
/// epoch, and a caller-supplied write sequence that must be unique for every
/// encryption under the same key epoch. Reusing a write sequence for different
/// plaintext at the same LBA and epoch would reuse the nonce.
pub fn derive_nonce(
    store_prefix: &[u8],
    block_index: u64,
    key_epoch: u64,
    write_sequence: u64,
) -> [u8; GCM_NONCE_LEN] {
    const BLOCK_DOMAIN: &[u8] = b"HDX-BLOCK-NONCE-V1";
    let mut input = Vec::new();
    input.extend_from_slice(BLOCK_DOMAIN);
    input.extend_from_slice(&(store_prefix.len() as u64).to_le_bytes());
    input.extend_from_slice(store_prefix);
    input.extend_from_slice(&block_index.to_le_bytes());
    input.extend_from_slice(&key_epoch.to_le_bytes());
    input.extend_from_slice(&write_sequence.to_le_bytes());
    let hash = Sha256::digest(&input);
    let mut nonce = [0u8; GCM_NONCE_LEN];
    nonce.copy_from_slice(&hash[..GCM_NONCE_LEN]);
    nonce
}

/// Derive a unique GCM nonce for a journal-record write.
///
/// Journal records use a distinct nonce domain from data blocks. The record
/// sequence must be unique for every encryption under the same key epoch.
pub fn derive_journal_nonce(
    store_prefix: &[u8],
    record_index: u64,
    key_epoch: u64,
    record_sequence: u64,
) -> [u8; GCM_NONCE_LEN] {
    const JOURNAL_DOMAIN: &[u8] = b"HDX-JOURNAL-NONCE-V1";
    let mut input = Vec::new();
    input.extend_from_slice(JOURNAL_DOMAIN);
    input.extend_from_slice(&(store_prefix.len() as u64).to_le_bytes());
    input.extend_from_slice(store_prefix);
    input.extend_from_slice(&record_index.to_le_bytes());
    input.extend_from_slice(&key_epoch.to_le_bytes());
    input.extend_from_slice(&record_sequence.to_le_bytes());
    let hash = Sha256::digest(&input);
    let mut nonce = [0u8; GCM_NONCE_LEN];
    nonce.copy_from_slice(&hash[..GCM_NONCE_LEN]);
    nonce
}

/// Derive a unique GCM nonce for an encrypted checkpoint (v2 stores).
///
/// Checkpoints use a nonce domain distinct from data slots and journal
/// records. The `checkpoint_sequence` must come from the store's monotonic
/// persisted nonce allocator and must never repeat for the same key epoch.
pub fn derive_checkpoint_nonce(
    store_prefix: &[u8],
    key_epoch: u64,
    checkpoint_sequence: u64,
) -> [u8; GCM_NONCE_LEN] {
    const CHECKPOINT_DOMAIN: &[u8] = b"HDX-CHECKPOINT-NONCE-V1";
    let mut input = Vec::new();
    input.extend_from_slice(CHECKPOINT_DOMAIN);
    input.extend_from_slice(&(store_prefix.len() as u64).to_le_bytes());
    input.extend_from_slice(store_prefix);
    input.extend_from_slice(&key_epoch.to_le_bytes());
    input.extend_from_slice(&checkpoint_sequence.to_le_bytes());
    let hash = Sha256::digest(&input);
    let mut nonce = [0u8; GCM_NONCE_LEN];
    nonce.copy_from_slice(&hash[..GCM_NONCE_LEN]);
    nonce
}

/// Derive a per-epoch data encryption key from a wrapping key.
pub fn derive_data_key(wrapping_key: &[u8; AES_256_KEY_LEN], epoch: u64) -> [u8; AES_256_KEY_LEN] {
    let mut input = Vec::new();
    input.extend_from_slice(wrapping_key);
    input.extend_from_slice(&epoch.to_le_bytes());
    let hash = Sha256::digest(&input);
    let mut key = [0u8; AES_256_KEY_LEN];
    key.copy_from_slice(&hash[..AES_256_KEY_LEN]);
    key
}

/// Key hierarchy: a wrapping key protects per-epoch data keys.
pub struct KeyHierarchy {
    wrapping_key: [u8; AES_256_KEY_LEN],
    epoch_keys: HashMap<u64, [u8; AES_256_KEY_LEN]>,
}

impl fmt::Debug for KeyHierarchy {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("KeyHierarchy")
            .field("wrapping_key", &"[REDACTED]")
            .field("epochs", &self.epoch_keys.keys().collect::<Vec<_>>())
            .finish()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum KeyHierarchyError {
    EpochNotFound,
}

impl KeyHierarchy {
    pub fn new(wrapping_key: [u8; AES_256_KEY_LEN]) -> Self {
        let mut hierarchy = Self {
            wrapping_key,
            epoch_keys: HashMap::new(),
        };
        hierarchy.insert_epoch(1);
        hierarchy
    }

    pub fn from_password(password: &str, salt: &[u8]) -> Result<Self, EncryptionError> {
        let kek = derive_password_key(password, salt)?;
        Ok(Self::new(kek))
    }

    pub fn insert_epoch(&mut self, epoch: u64) {
        if !self.epoch_keys.contains_key(&epoch) {
            let key = derive_data_key(&self.wrapping_key, epoch);
            self.epoch_keys.insert(epoch, key);
        }
    }

    pub fn rotate(&mut self) {
        let next = self.epoch_keys.keys().copied().max().unwrap_or(0) + 1;
        self.insert_epoch(next);
    }

    pub fn data_key(&self, epoch: u64) -> Result<&[u8; AES_256_KEY_LEN], KeyHierarchyError> {
        self.epoch_keys
            .get(&epoch)
            .ok_or(KeyHierarchyError::EpochNotFound)
    }
}

/// A distinct encrypted area with its own access policy.
#[derive(Debug)]
pub struct Vault {
    hierarchy: KeyHierarchy,
    vault_id: [u8; 16],
}

impl Vault {
    pub fn new(hierarchy: KeyHierarchy, vault_id: [u8; 16]) -> Self {
        Self {
            hierarchy,
            vault_id,
        }
    }

    pub fn vault_id(&self) -> [u8; 16] {
        self.vault_id
    }

    pub fn hierarchy(&self) -> &KeyHierarchy {
        &self.hierarchy
    }

    pub fn data_key(&self, epoch: u64) -> Result<&[u8; AES_256_KEY_LEN], KeyHierarchyError> {
        self.hierarchy.data_key(epoch)
    }
}

/// Derive a wrapping/data key from a password using Argon2id.
///
/// The salt must contain at least 8 bytes; store encryption uses
/// [`KDF_SALT_LEN`] random bytes. Callers must persist the salt alongside the
/// encrypted data and use a unique salt per store.
pub fn derive_password_key(
    password: &str,
    salt: &[u8],
) -> Result<[u8; AES_256_KEY_LEN], EncryptionError> {
    if password.is_empty() || salt.len() < 8 {
        return Err(EncryptionError::InvalidData);
    }
    use argon2::Argon2;
    let mut kek = [0u8; AES_256_KEY_LEN];
    Argon2::default()
        .hash_password_into(password.as_bytes(), salt, &mut kek)
        .map_err(|_| EncryptionError::InvalidData)?;
    Ok(kek)
}

/// Computes the stored key verifier for an encrypted store.
///
/// The verifier is a domain-separated hash of the key and public store
/// metadata. It lets an opener reject an incorrect password/key before
/// touching journal or data slots. It does not replace the AES-GCM
/// authentication of every encrypted data block and journal record.
#[must_use]
pub fn derive_key_verifier(
    key: &[u8; AES_256_KEY_LEN],
    disk_uuid: &[u8; 16],
    salt: &[u8],
    key_epoch: u64,
) -> [u8; KEY_VERIFIER_LEN] {
    let mut hasher = Sha256::new();
    hasher.update(KEY_VERIFIER_DOMAIN);
    hasher.update(key);
    hasher.update(disk_uuid);
    hasher.update(salt);
    hasher.update(key_epoch.to_le_bytes());
    hasher.finalize().into()
}

/// Constant-time comparison against a stored key verifier.
#[must_use]
pub fn verify_key(
    key: &[u8; AES_256_KEY_LEN],
    disk_uuid: &[u8; 16],
    salt: &[u8],
    key_epoch: u64,
    expected: &[u8; KEY_VERIFIER_LEN],
) -> bool {
    let actual = derive_key_verifier(key, disk_uuid, salt, key_epoch);
    bool::from(actual.ct_eq(expected))
}

/// Encrypt one block with the given identity, nonce, and engine.
pub fn encrypt_block(
    engine: &EncryptionEngine,
    identity: &DiskIdentity,
    block: &[u8],
    nonce: &[u8; GCM_NONCE_LEN],
) -> Result<Vec<u8>, EncryptionError> {
    let aad = identity.build_aad();
    engine.encrypt(&aad, block, nonce)
}

/// Decrypt one block with the given identity, nonce, and engine.
pub fn decrypt_block(
    engine: &EncryptionEngine,
    identity: &DiskIdentity,
    block: &[u8],
    nonce: &[u8; GCM_NONCE_LEN],
) -> Result<Vec<u8>, EncryptionError> {
    let aad = identity.build_aad();
    engine.decrypt(&aad, block, nonce)
}
