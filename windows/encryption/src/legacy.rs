//! Legacy in-memory key-hierarchy and vault helpers.
//!
//! These types are retained for API compatibility and unit tests only. They
//! are not used by the production format-v2 block store or encrypted local
//! vault, which use [`crate::EncryptionEngine`], explicit persisted key epochs,
//! and authenticated metadata directly. The epoch-key derivation here uses
//! RFC 5869 HKDF-SHA-256, so derived epoch keys changed from earlier SHA-256
//! builds; there is no persisted derivation format to remain compatible with.

use hmac::{Hmac, Mac};
use sha2::Sha256;
use std::collections::HashMap;
use std::fmt;
use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};

use crate::{derive_password_key, EncryptionError, AES_256_KEY_LEN};

type HmacSha256 = Hmac<Sha256>;

const DATA_KEY_SALT: &[u8] = b"HDX-DATA-KEY-SALT-V1";
const DATA_KEY_INFO: &[u8] = b"HDX-DATA-KEY-V1";

fn hkdf_sha256_extract(salt: &[u8], ikm: &[u8]) -> [u8; 32] {
    let Ok(mut mac) = HmacSha256::new_from_slice(salt) else {
        return [0_u8; 32];
    };
    mac.update(ikm);
    mac.finalize().into_bytes().into()
}

fn hkdf_sha256_expand(prk: &[u8; 32], info: &[u8], out: &mut [u8]) {
    let mut previous: Option<Zeroizing<[u8; 32]>> = None;
    let mut counter: u8 = 1;
    let mut offset = 0_usize;
    while offset < out.len() {
        let Ok(mut mac) = HmacSha256::new_from_slice(prk) else {
            return;
        };
        if let Some(block) = previous.as_ref() {
            mac.update(&block[..]);
        }
        mac.update(info);
        mac.update(&[counter]);
        let block = Zeroizing::new(<[u8; 32]>::from(mac.finalize().into_bytes()));
        let take = (out.len() - offset).min(block.len());
        out[offset..offset + take].copy_from_slice(&block[..take]);
        offset += take;
        previous = Some(block);
        counter = counter.wrapping_add(1);
    }
}

/// Derive a per-epoch data encryption key from a wrapping key using
/// HKDF-SHA-256 (RFC 5869) with a fixed domain salt and epoch-bound info.
///
/// This changes derived epoch keys compared with earlier SHA-256 builds.
/// `KeyHierarchy`/`Vault` are in-memory legacy helpers with no persisted key
/// derivation compatibility requirement.
pub fn derive_data_key(wrapping_key: &[u8; AES_256_KEY_LEN], epoch: u64) -> [u8; AES_256_KEY_LEN] {
    let mut info = Vec::with_capacity(DATA_KEY_INFO.len() + 8);
    info.extend_from_slice(DATA_KEY_INFO);
    info.extend_from_slice(&epoch.to_le_bytes());
    let prk = Zeroizing::new(hkdf_sha256_extract(DATA_KEY_SALT, wrapping_key));
    let mut key = [0u8; AES_256_KEY_LEN];
    hkdf_sha256_expand(&prk, &info, &mut key);
    key
}

/// Key hierarchy: a wrapping key protects per-epoch data keys.
///
/// Legacy in-memory helper; not used by the format-v2 block store.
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

impl Zeroize for KeyHierarchy {
    fn zeroize(&mut self) {
        self.wrapping_key.zeroize();
        for key in self.epoch_keys.values_mut() {
            key.zeroize();
        }
        self.epoch_keys.clear();
    }
}

impl Drop for KeyHierarchy {
    fn drop(&mut self) {
        self.zeroize();
    }
}

impl ZeroizeOnDrop for KeyHierarchy {}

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
        let kek = Zeroizing::new(derive_password_key(password, salt)?);
        Ok(Self::new(*kek))
    }

    pub fn insert_epoch(&mut self, epoch: u64) {
        if !self.epoch_keys.contains_key(&epoch) {
            let key = Zeroizing::new(derive_data_key(&self.wrapping_key, epoch));
            self.epoch_keys.insert(epoch, *key);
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
///
/// Legacy in-memory helper; not used by the production encrypted vault.
#[derive(Debug)]
pub struct Vault {
    hierarchy: KeyHierarchy,
    vault_id: [u8; 16],
}

impl Zeroize for Vault {
    fn zeroize(&mut self) {
        self.hierarchy.zeroize();
        self.vault_id.zeroize();
    }
}

impl Drop for Vault {
    fn drop(&mut self) {
        self.zeroize();
    }
}

impl ZeroizeOnDrop for Vault {}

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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::EncryptionEngine;
    use std::fmt::Write as _;

    fn hex(bytes: &[u8]) -> String {
        let mut output = String::with_capacity(bytes.len() * 2);
        for byte in bytes {
            let _ = write!(&mut output, "{byte:02x}");
        }
        output
    }

    #[test]
    fn hkdf_sha256_matches_rfc5869_test_case_1() {
        let ikm = [0x0b_u8; 22];
        let salt: Vec<u8> = (0x00_u8..=0x0c).collect();
        let info: Vec<u8> = (0xf0_u8..=0xf9).collect();
        let prk = hkdf_sha256_extract(&salt, &ikm);
        assert_eq!(
            hex(&prk),
            "077709362c2e32df0ddc3f0dc47bba6390b6c73bb50f9c3122ec844ad7c2b3e5"
        );
        let mut okm = [0_u8; 42];
        hkdf_sha256_expand(&prk, &info, &mut okm);
        assert_eq!(
            hex(&okm),
            "3cb25f25faacd57a90434f64d0362f2a2d2d0a90cf1a5a4c5db02d56ecc4c5bf34007208d5b887185865"
        );
    }

    #[test]
    fn derive_data_key_uses_hkdf_sha256_and_epoch_info() {
        assert_eq!(
            hex(&derive_data_key(&[0x11_u8; 32], 1)),
            "9da4aa25a996dc9e0776cc831fa6a6e4095e7515eec1d5516e254073c4a27a8f"
        );
        assert_eq!(
            hex(&derive_data_key(&[0x11_u8; 32], 2)),
            "851398a1d6b429796a2de10a627b44168b5fe57dbcf6046a0d922fb11e0244e6"
        );
        assert_ne!(
            derive_data_key(&[0x11_u8; 32], 1),
            derive_data_key(&[0x11_u8; 32], 2)
        );
    }

    #[test]
    fn secret_types_zeroize_on_drop() {
        fn assert_zeroize_on_drop<T: ZeroizeOnDrop>() {}
        assert_zeroize_on_drop::<EncryptionEngine>();
        assert_zeroize_on_drop::<KeyHierarchy>();
        assert_zeroize_on_drop::<Vault>();
    }

    #[test]
    fn key_hierarchy_debug_redacts_key_material() {
        let hierarchy = KeyHierarchy::new([0xcd_u8; 32]);
        let debug = format!("{hierarchy:?}");
        assert!(debug.contains("REDACTED"));
        assert!(!debug.to_lowercase().contains("cdcd"));
        assert!(!debug.contains("9da4"));
    }
}
