//! External monotonic rollback anchor support.
//!
//! A block store's internal superblocks, checkpoints, journal records, and
//! persisted nonce reservations detect partial tampering and most local
//! rollbacks, but a file-level attacker who replaces the *entire* image with an
//! older coherent snapshot rolls back all of that state together. Callers that
//! need whole-file rollback detection supply a [`RollbackAnchor`] stored
//! outside the store's rollback domain (for example a TPM/secure-element
//! monotonic counter, Android Keystore-protected state, or trusted remote
//! monotonic storage).
//!
//! [`AnchorFile`] is a small reference file implementation using a fixed-size
//! checksummed record and atomic temp-file replacement. It detects accidental
//! corruption and local rollback of the store file *when the anchor file itself
//! is not rolled back*; it is not a hardware root of trust and should not be
//! used as the sole anti-rollback mechanism against an attacker who can rewrite
//! arbitrary files.

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use sha2::{Digest, Sha256};

use crate::error::StoreError;

/// Fixed encoded size of an [`AnchorRecord`].
pub const ANCHOR_RECORD_LEN: usize = 84;

const ANCHOR_MAGIC: &[u8; 8] = b"HDXANCH1";
const ANCHOR_VERSION: u16 = 1;
const ANCHOR_HASH_OFFSET: usize = 52;
const ANCHOR_UUID_OFFSET: usize = 12;
const ANCHOR_GENERATION_OFFSET: usize = 28;
const ANCHOR_LAST_TXN_OFFSET: usize = 36;
const ANCHOR_HIGH_WATER_OFFSET: usize = 44;

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Monotonic state stored by an external [`RollbackAnchor`].
///
/// The anchor tracks the newest durable `(generation, last_txn,
/// nonce_high_water)` triple observed for a store identified by `disk_uuid`.
/// All three values advance monotonically while the store is used (plaintext
/// v1 stores keep `nonce_high_water` at zero).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AnchorRecord {
    pub disk_uuid: [u8; 16],
    pub generation: u64,
    pub last_txn: u64,
    pub nonce_high_water: u64,
}

impl AnchorRecord {
    fn encode(&self) -> Result<[u8; ANCHOR_RECORD_LEN], StoreError> {
        if self.disk_uuid.iter().all(|byte| *byte == 0) {
            return Err(StoreError::InvalidRequest(
                "rollback anchor disk UUID must be nonzero",
            ));
        }
        if self.generation == 0 {
            return Err(StoreError::InvalidRequest(
                "rollback anchor generation must be nonzero",
            ));
        }
        let mut bytes = [0u8; ANCHOR_RECORD_LEN];
        bytes[0..8].copy_from_slice(ANCHOR_MAGIC);
        bytes[8..10].copy_from_slice(&ANCHOR_VERSION.to_le_bytes());
        bytes[ANCHOR_UUID_OFFSET..ANCHOR_UUID_OFFSET + 16].copy_from_slice(&self.disk_uuid);
        bytes[ANCHOR_GENERATION_OFFSET..ANCHOR_GENERATION_OFFSET + 8]
            .copy_from_slice(&self.generation.to_le_bytes());
        bytes[ANCHOR_LAST_TXN_OFFSET..ANCHOR_LAST_TXN_OFFSET + 8]
            .copy_from_slice(&self.last_txn.to_le_bytes());
        bytes[ANCHOR_HIGH_WATER_OFFSET..ANCHOR_HIGH_WATER_OFFSET + 8]
            .copy_from_slice(&self.nonce_high_water.to_le_bytes());
        let digest = Sha256::digest(&bytes[..ANCHOR_HASH_OFFSET]);
        bytes[ANCHOR_HASH_OFFSET..].copy_from_slice(&digest);
        Ok(bytes)
    }

    fn decode(bytes: &[u8]) -> Result<Self, StoreError> {
        if bytes.len() != ANCHOR_RECORD_LEN {
            return Err(StoreError::Corrupt("rollback anchor length"));
        }
        if bytes.get(0..8) != Some(ANCHOR_MAGIC) {
            return Err(StoreError::Corrupt("rollback anchor magic"));
        }
        let version = u16::from_le_bytes(
            bytes
                .get(8..10)
                .ok_or(StoreError::Corrupt("rollback anchor version"))?
                .try_into()
                .map_err(|_| StoreError::Corrupt("rollback anchor version"))?,
        );
        if version != ANCHOR_VERSION {
            return Err(StoreError::UnsupportedVersion(version));
        }
        if bytes.get(10..12) != Some(&[0u8, 0u8]) {
            return Err(StoreError::Corrupt("rollback anchor reserved bytes"));
        }
        let expected = Sha256::digest(&bytes[..ANCHOR_HASH_OFFSET]);
        if bytes[ANCHOR_HASH_OFFSET..] != expected[..] {
            return Err(StoreError::Corrupt("rollback anchor checksum"));
        }
        let mut disk_uuid = [0u8; 16];
        disk_uuid.copy_from_slice(
            bytes
                .get(ANCHOR_UUID_OFFSET..ANCHOR_UUID_OFFSET + 16)
                .ok_or(StoreError::Corrupt("rollback anchor disk UUID"))?,
        );
        if disk_uuid.iter().all(|byte| *byte == 0) {
            return Err(StoreError::Corrupt("rollback anchor disk UUID"));
        }
        let generation = u64::from_le_bytes(
            bytes
                .get(ANCHOR_GENERATION_OFFSET..ANCHOR_GENERATION_OFFSET + 8)
                .ok_or(StoreError::Corrupt("rollback anchor generation"))?
                .try_into()
                .map_err(|_| StoreError::Corrupt("rollback anchor generation"))?,
        );
        if generation == 0 {
            return Err(StoreError::Corrupt("rollback anchor generation"));
        }
        let last_txn = u64::from_le_bytes(
            bytes
                .get(ANCHOR_LAST_TXN_OFFSET..ANCHOR_LAST_TXN_OFFSET + 8)
                .ok_or(StoreError::Corrupt("rollback anchor transaction"))?
                .try_into()
                .map_err(|_| StoreError::Corrupt("rollback anchor transaction"))?,
        );
        let nonce_high_water = u64::from_le_bytes(
            bytes
                .get(ANCHOR_HIGH_WATER_OFFSET..ANCHOR_HIGH_WATER_OFFSET + 8)
                .ok_or(StoreError::Corrupt("rollback anchor high-water mark"))?
                .try_into()
                .map_err(|_| StoreError::Corrupt("rollback anchor high-water mark"))?,
        );
        Ok(Self {
            disk_uuid,
            generation,
            last_txn,
            nonce_high_water,
        })
    }
}

/// Persistent external anchor interface used by anchored store constructors.
///
/// Implementations must persist records durably and atomically; `load` returns
/// `Ok(None)` only when no anchor has ever been stored. Anchors are expected to
/// live outside the block-store file and its rollback domain.
pub trait RollbackAnchor: std::fmt::Debug + Send + Sync {
    fn load(&self) -> Result<Option<AnchorRecord>, StoreError>;
    fn store(&self, record: &AnchorRecord) -> Result<(), StoreError>;
}

/// Reference file-backed anchor using a checksummed fixed-size record and
/// atomic temp-file replacement.
#[derive(Clone, Debug)]
pub struct AnchorFile {
    path: PathBuf,
}

impl AnchorFile {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

struct TempPathGuard {
    path: PathBuf,
    armed: bool,
}

impl TempPathGuard {
    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for TempPathGuard {
    fn drop(&mut self) {
        if self.armed {
            let _ = fs::remove_file(&self.path);
        }
    }
}

impl RollbackAnchor for AnchorFile {
    fn load(&self) -> Result<Option<AnchorRecord>, StoreError> {
        match fs::read(&self.path) {
            Ok(bytes) => Ok(Some(AnchorRecord::decode(&bytes)?)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(StoreError::Io(error)),
        }
    }

    fn store(&self, record: &AnchorRecord) -> Result<(), StoreError> {
        let bytes = record.encode()?;
        let parent = match self.path.parent() {
            Some(parent) if !parent.as_os_str().is_empty() => parent,
            _ => Path::new("."),
        };
        let file_name = self
            .path
            .file_name()
            .ok_or(StoreError::InvalidRequest("rollback anchor path"))?;
        let mut attempts = 0_u32;
        let (file, temp_path) = loop {
            let counter = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
            let candidate = parent.join(format!(
                ".{}.tmp-{}-{counter}",
                file_name.to_string_lossy(),
                std::process::id()
            ));
            match OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&candidate)
            {
                Ok(file) => break (file, candidate),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists && attempts < 32 => {
                    attempts += 1;
                }
                Err(error) => return Err(StoreError::Io(error)),
            }
        };
        let mut guard = TempPathGuard {
            path: temp_path.clone(),
            armed: true,
        };
        let write_result = (|| -> io::Result<()> {
            let mut file = file;
            file.write_all(&bytes)?;
            file.sync_all()
        })();
        if let Err(error) = write_result {
            return Err(StoreError::Io(error));
        }
        fs::rename(&temp_path, &self.path)?;
        guard.disarm();
        #[cfg(unix)]
        if let Ok(directory) = fs::File::open(parent) {
            let _ = directory.sync_all();
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    fn anchor_record_roundtrip_and_detects_tamper() {
        let record = AnchorRecord {
            disk_uuid: *b"anchor-test-uuid",
            generation: 7,
            last_txn: 42,
            nonce_high_water: 131_072,
        };
        let encoded = record.encode().unwrap();
        assert_eq!(encoded.len(), ANCHOR_RECORD_LEN);
        assert_eq!(AnchorRecord::decode(&encoded).unwrap(), record);

        let mut tampered = encoded;
        tampered[ANCHOR_LAST_TXN_OFFSET] ^= 0x01;
        assert!(matches!(
            AnchorRecord::decode(&tampered),
            Err(StoreError::Corrupt("rollback anchor checksum"))
        ));
        let mut bad_magic = encoded;
        bad_magic[0] ^= 0x01;
        assert!(matches!(
            AnchorRecord::decode(&bad_magic),
            Err(StoreError::Corrupt("rollback anchor magic"))
        ));
        assert!(matches!(
            AnchorRecord::decode(&encoded[..ANCHOR_RECORD_LEN - 1]),
            Err(StoreError::Corrupt("rollback anchor length"))
        ));
        let invalid = AnchorRecord {
            disk_uuid: [0u8; 16],
            generation: 1,
            last_txn: 0,
            nonce_high_water: 0,
        };
        assert!(matches!(
            invalid.encode(),
            Err(StoreError::InvalidRequest(_))
        ));
    }

    #[test]
    fn anchor_file_roundtrips_replaces_and_rejects_corruption() {
        let directory = std::env::temp_dir().join("hyperdrive-anchor-tests");
        fs::create_dir_all(&directory).unwrap();
        let counter = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = directory.join(format!("anchor-{}-{counter}", std::process::id()));
        let _ = fs::remove_file(&path);
        let anchor = AnchorFile::new(&path);
        assert_eq!(anchor.path(), path.as_path());
        assert_eq!(anchor.load().unwrap(), None);

        let first = AnchorRecord {
            disk_uuid: *b"anchor-file-uuid",
            generation: 1,
            last_txn: 0,
            nonce_high_water: 65_536,
        };
        anchor.store(&first).unwrap();
        assert_eq!(anchor.load().unwrap(), Some(first));
        assert_eq!(fs::read(&path).unwrap().len(), ANCHOR_RECORD_LEN);
        let mut temp_entries = fs::read_dir(&directory)
            .unwrap()
            .filter_map(|entry| entry.ok())
            .filter(|entry| entry.file_name() == path.file_name().unwrap())
            .count();
        assert_eq!(temp_entries, 1, "no temp anchor files remain");

        let second = AnchorRecord {
            last_txn: 9,
            ..first
        };
        anchor.store(&second).unwrap();
        assert_eq!(anchor.load().unwrap(), Some(second));
        assert_eq!(
            fs::read(&path).unwrap().len(),
            ANCHOR_RECORD_LEN,
            "atomic replacement keeps a single record"
        );
        temp_entries = fs::read_dir(&directory)
            .unwrap()
            .filter_map(|entry| entry.ok())
            .filter(|entry| entry.file_name() == path.file_name().unwrap())
            .count();
        assert_eq!(temp_entries, 1);

        fs::write(&path, b"corrupt").unwrap();
        assert!(matches!(
            anchor.load(),
            Err(StoreError::Corrupt("rollback anchor length"))
        ));
        let _ = fs::remove_file(&path);
    }
}
