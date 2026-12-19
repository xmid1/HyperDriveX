use std::collections::{BTreeMap, BTreeSet};
use std::fs::{File, OpenOptions};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use hyperdrive_encryption::{
    derive_key_verifier, derive_password_key, verify_key, ENCRYPTION_ALGORITHM_AES_256_GCM,
    KDF_SALT_LEN, KEY_VERIFIER_LEN,
};

use crate::crypto::{
    checkpoint_slot_header, journal_payload_sequence, random_nonzero_bytes, CryptoContext,
    DATA_SLOT_SIZE, JOURNAL_ENCRYPTED_OVERHEAD,
};
use crate::error::StoreError;
use crate::file_io::{read_exact_at, write_all_at};
use crate::format::{
    align_up, decode_commit, decode_header, decode_txn, encode_commit, encode_record, encode_txn,
    hash, Checkpoint, EncryptionHeader, RecordHeader, RecordKind, Run, Superblock, TxnOp, TxnOpRef,
    CHECKPOINT_HEADER_SIZE, CHECKPOINT_RUNS_PREFIX_LEN, CHECKPOINT_TAG_LEN,
    ENCRYPTED_FORMAT_VERSION, ENCRYPTION_SALT_LEN, ENCRYPTION_VERIFIER_LEN, HASH_SIZE,
    JOURNAL_HEADER_SIZE, JOURNAL_OFFSET, RUN_SIZE, SUPERBLOCK_A_OFFSET, SUPERBLOCK_B_OFFSET,
    SUPERBLOCK_MAC_COVERED_LEN, SUPERBLOCK_SIZE,
};

pub const BLOCK_SIZE: usize = 4096;
pub const DEFAULT_JOURNAL_BYTES: u64 = 64 * 1024 * 1024;
pub const DEFAULT_CHECKPOINT_BYTES: u64 = 64 * 1024 * 1024;
pub use crate::format::FORMAT_VERSION;

const MIN_JOURNAL_BYTES: u64 = 64 * 1024;
const MIN_CHECKPOINT_BYTES: u64 = 4096;
const MAX_CAPACITY_BLOCKS: u64 = 1 << 32;
const COMMIT_PAYLOAD_LEN: usize = 48;
const INITIAL_KEY_EPOCH: u64 = 1;
/// Nonce sequences are reserved in durable batches so that the reservation
/// high-water mark can be persisted once per batch instead of on every write.
const NONCE_RESERVATION_BATCH: u64 = 65_536;
const INITIAL_NONCE_RESERVATION: u64 = NONCE_RESERVATION_BATCH;
const _: () = assert!(ENCRYPTION_SALT_LEN == KDF_SALT_LEN);
const _: () = assert!(ENCRYPTION_VERIFIER_LEN == KEY_VERIFIER_LEN);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoreConfig {
    pub capacity_blocks: u64,
    pub journal_bytes: u64,
    pub checkpoint_bytes: u64,
    pub disk_uuid: [u8; 16],
}

impl StoreConfig {
    pub fn new(capacity_bytes: u64, disk_uuid: [u8; 16]) -> Result<Self, StoreError> {
        if capacity_bytes == 0 || !capacity_bytes.is_multiple_of(BLOCK_SIZE as u64) {
            return Err(StoreError::InvalidGeometry(
                "capacity must be a nonzero 4 KiB multiple",
            ));
        }
        Ok(Self {
            capacity_blocks: capacity_bytes / BLOCK_SIZE as u64,
            journal_bytes: DEFAULT_JOURNAL_BYTES,
            checkpoint_bytes: DEFAULT_CHECKPOINT_BYTES,
            disk_uuid,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Durability {
    Journal,
    Data,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecoveryReport {
    pub generation: u64,
    pub recovered_transactions: u64,
    pub replayed_journal_bytes: u64,
    pub journal_tail_discarded: bool,
}

/// Optional active crypto context and persisted encryption header returned
/// when a store is successfully unlocked.
type UnlockedCrypto = (Option<CryptoContext>, Option<EncryptionHeader>);

enum UnlockOutcome {
    Unlocked(UnlockedCrypto),
    WrongKey,
    Unauthenticated,
}

#[derive(Clone, Debug)]
struct Geometry {
    capacity_blocks: u64,
    journal_offset: u64,
    journal_bytes: u64,
    checkpoint_offsets: [u64; 2],
    checkpoint_bytes: u64,
    data_offset: u64,
    disk_uuid: [u8; 16],
    encrypted: bool,
}

impl Geometry {
    fn from_config(config: &StoreConfig, encrypted: bool) -> Result<Self, StoreError> {
        if config.capacity_blocks == 0 || config.capacity_blocks > MAX_CAPACITY_BLOCKS {
            return Err(StoreError::CapacityExceeded);
        }
        if config.journal_bytes < MIN_JOURNAL_BYTES || !config.journal_bytes.is_multiple_of(4096) {
            return Err(StoreError::InvalidGeometry("journal size"));
        }
        if config.checkpoint_bytes < MIN_CHECKPOINT_BYTES
            || !config.checkpoint_bytes.is_multiple_of(4096)
        {
            return Err(StoreError::InvalidGeometry("checkpoint size"));
        }
        if config.disk_uuid.iter().all(|byte| *byte == 0) {
            return Err(StoreError::InvalidGeometry("zero disk UUID"));
        }
        let checkpoint_a = align_up(
            JOURNAL_OFFSET
                .checked_add(config.journal_bytes)
                .ok_or(StoreError::ArithmeticOverflow)?,
            4096,
        )?;
        let checkpoint_b = checkpoint_a
            .checked_add(config.checkpoint_bytes)
            .ok_or(StoreError::ArithmeticOverflow)?;
        let data_offset = align_up(
            checkpoint_b
                .checked_add(config.checkpoint_bytes)
                .ok_or(StoreError::ArithmeticOverflow)?,
            4096,
        )?;
        let geometry = Self {
            capacity_blocks: config.capacity_blocks,
            journal_offset: JOURNAL_OFFSET,
            journal_bytes: config.journal_bytes,
            checkpoint_offsets: [checkpoint_a, checkpoint_b],
            checkpoint_bytes: config.checkpoint_bytes,
            data_offset,
            disk_uuid: config.disk_uuid,
            encrypted,
        };
        geometry.image_len()?;
        Ok(geometry)
    }

    fn from_superblock(superblock: &Superblock) -> Self {
        Self {
            capacity_blocks: superblock.capacity_blocks,
            journal_offset: superblock.journal_offset,
            journal_bytes: superblock.journal_bytes,
            checkpoint_offsets: superblock.checkpoint_offsets,
            checkpoint_bytes: superblock.checkpoint_bytes,
            data_offset: superblock.data_offset,
            disk_uuid: superblock.disk_uuid,
            encrypted: superblock.version == ENCRYPTED_FORMAT_VERSION,
        }
    }

    fn data_stride(&self) -> u64 {
        if self.encrypted {
            DATA_SLOT_SIZE as u64
        } else {
            BLOCK_SIZE as u64
        }
    }

    fn image_len(&self) -> Result<u64, StoreError> {
        self.data_offset
            .checked_add(
                self.capacity_blocks
                    .checked_mul(self.data_stride())
                    .ok_or(StoreError::ArithmeticOverflow)?,
            )
            .ok_or(StoreError::ArithmeticOverflow)
    }

    fn data_offset_for_physical(&self, physical: u64) -> Result<u64, StoreError> {
        physical
            .checked_mul(self.data_stride())
            .and_then(|offset| self.data_offset.checked_add(offset))
            .ok_or(StoreError::ArithmeticOverflow)
    }

    fn superblock(
        &self,
        generation: u64,
        last_txn: u64,
        checkpoint_slot: u8,
        checkpoint_bytes: &[u8],
        encryption: Option<EncryptionHeader>,
        nonce_high_water: u64,
    ) -> Result<Superblock, StoreError> {
        let checkpoint_len =
            u32::try_from(checkpoint_bytes.len()).map_err(|_| StoreError::ArithmeticOverflow)?;
        let mut checkpoint_hash = [0u8; HASH_SIZE];
        if self.encrypted {
            // v2 commits to the complete authenticated checkpoint image
            // (header, ciphertext, and GCM tag) rather than a trailing hash.
            checkpoint_hash = hash(checkpoint_bytes);
        } else {
            checkpoint_hash.copy_from_slice(
                checkpoint_bytes
                    .get(checkpoint_bytes.len().saturating_sub(HASH_SIZE)..)
                    .ok_or(StoreError::Corrupt("checkpoint hash"))?,
            );
        }
        if self.encrypted && encryption.is_none() {
            return Err(StoreError::Encryption(
                "missing superblock encryption metadata",
            ));
        }
        Ok(Superblock {
            version: if self.encrypted {
                ENCRYPTED_FORMAT_VERSION
            } else {
                FORMAT_VERSION
            },
            encryption: if self.encrypted { encryption } else { None },
            generation,
            last_txn,
            checkpoint_slot,
            block_size: BLOCK_SIZE as u32,
            capacity_blocks: self.capacity_blocks,
            journal_offset: self.journal_offset,
            journal_bytes: self.journal_bytes,
            checkpoint_offsets: self.checkpoint_offsets,
            checkpoint_bytes: self.checkpoint_bytes,
            checkpoint_len,
            checkpoint_hash,
            disk_uuid: self.disk_uuid,
            data_offset: self.data_offset,
            nonce_high_water: if self.encrypted { nonce_high_water } else { 0 },
            superblock_mac: [0u8; HASH_SIZE],
        })
    }
}

/// Fills in the keyed superblock MAC (v2 stores only). The MAC covers the
/// superblock prefix `0..SUPERBLOCK_MAC_COVERED_LEN`, including the persisted
/// nonce high-water mark.
fn sign_superblock(superblock: &mut Superblock, crypto: Option<&CryptoContext>) {
    if let Some(crypto) = crypto {
        superblock.superblock_mac = [0u8; HASH_SIZE];
        let encoded = superblock.encode();
        superblock.superblock_mac = crypto.superblock_mac(&encoded[..SUPERBLOCK_MAC_COVERED_LEN]);
    }
}

static OPEN_STORES: OnceLock<Mutex<BTreeSet<PathBuf>>> = OnceLock::new();

#[derive(Debug)]
struct ProcessLock {
    key: PathBuf,
}

impl ProcessLock {
    fn acquire(path: &Path) -> Result<Self, StoreError> {
        let key = std::fs::canonicalize(path)?;
        let mut open = OPEN_STORES
            .get_or_init(|| Mutex::new(BTreeSet::new()))
            .lock()
            .map_err(|_| StoreError::Locked)?;
        if !open.insert(key.clone()) {
            return Err(StoreError::Locked);
        }
        Ok(Self { key })
    }
}

impl Drop for ProcessLock {
    fn drop(&mut self) {
        if let Ok(mut open) = OPEN_STORES
            .get_or_init(|| Mutex::new(BTreeSet::new()))
            .lock()
        {
            open.remove(&self.key);
        }
    }
}

#[derive(Debug)]
pub struct Store {
    file: File,
    _process_lock: ProcessLock,
    geometry: Geometry,
    generation: u64,
    last_txn: u64,
    active_slot: u8,
    mapping: BTreeMap<u64, u64>,
    overlay: BTreeMap<u64, Vec<u8>>,
    journal_used: u64,
    dirty: bool,
    crypto: Option<CryptoContext>,
    encryption_header: Option<EncryptionHeader>,
    /// Last superblock durably written for this store; keeps the persisted
    /// nonce high-water mark and checkpoint metadata for the next update.
    superblock: Superblock,
}

enum OpenCredentials<'a> {
    Password(&'a str),
    Key([u8; 32]),
}

impl Store {
    /// Creates a new plaintext format-v1 store.
    pub fn create(path: &Path, config: &StoreConfig) -> Result<(Self, RecoveryReport), StoreError> {
        Self::create_internal(path, config, None)
    }

    /// Creates a new encrypted format-v2 store with a password-derived key.
    pub fn create_encrypted(
        path: &Path,
        config: &StoreConfig,
        password: &str,
    ) -> Result<(Self, RecoveryReport), StoreError> {
        let salt = random_nonzero_bytes::<ENCRYPTION_SALT_LEN>()?;
        let key = derive_password_key(password, &salt).map_err(|_| {
            StoreError::Encryption("password key derivation failed (use a non-empty password)")
        })?;
        Self::create_encrypted_internal(path, config, key, salt)
    }

    /// Creates a new encrypted format-v2 store with a caller-supplied 256-bit
    /// key (for example a key protected by Windows DPAPI/CNG).
    pub fn create_encrypted_with_key(
        path: &Path,
        config: &StoreConfig,
        key: impl AsRef<[u8]>,
    ) -> Result<(Self, RecoveryReport), StoreError> {
        let key = key_from_bytes(key.as_ref())?;
        let salt = random_nonzero_bytes::<ENCRYPTION_SALT_LEN>()?;
        Self::create_encrypted_internal(path, config, key, salt)
    }

    fn create_encrypted_internal(
        path: &Path,
        config: &StoreConfig,
        key: [u8; 32],
        salt: [u8; KDF_SALT_LEN],
    ) -> Result<(Self, RecoveryReport), StoreError> {
        let verifier = derive_key_verifier(&key, &config.disk_uuid, &salt, INITIAL_KEY_EPOCH);
        let header = EncryptionHeader {
            algorithm: ENCRYPTION_ALGORITHM_AES_256_GCM,
            key_epoch: INITIAL_KEY_EPOCH,
            salt,
            verifier,
        };
        Self::create_internal(path, config, Some((key, header)))
    }

    fn create_internal(
        path: &Path,
        config: &StoreConfig,
        encrypted: Option<([u8; 32], EncryptionHeader)>,
    ) -> Result<(Self, RecoveryReport), StoreError> {
        let geometry = Geometry::from_config(config, encrypted.is_some())?;
        let image_len = geometry.image_len()?;
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(path)?;
        match file.try_lock() {
            Ok(()) => {}
            Err(std::fs::TryLockError::WouldBlock) => return Err(StoreError::Locked),
            Err(std::fs::TryLockError::Error(error)) => return Err(StoreError::Io(error)),
        }
        let process_lock = ProcessLock::acquire(path)?;
        file.set_len(image_len)?;
        let checkpoint = Checkpoint {
            generation: 1,
            last_txn: 0,
            capacity_blocks: geometry.capacity_blocks,
            disk_uuid: geometry.disk_uuid,
            runs: Vec::new(),
        };
        let (crypto, encryption_header, superblock) = match encrypted {
            Some((key, header)) => {
                let mut context = CryptoContext::new(key, header.key_epoch, geometry.disk_uuid);
                // The reservation is persisted (and signed) into both
                // superblocks before the seed checkpoint ciphertext is written
                // to disk, so the first sequence can never be reused after a
                // crash even if creation is interrupted.
                context.raise_reserved_high(INITIAL_NONCE_RESERVATION)?;
                let checkpoint_bytes = context.encrypt_checkpoint(&checkpoint)?;
                if checkpoint_bytes.len() as u64 > geometry.checkpoint_bytes {
                    return Err(StoreError::MetadataFull {
                        needed: checkpoint_bytes.len() as u64,
                        max: geometry.checkpoint_bytes,
                    });
                }
                let mut superblock = geometry.superblock(
                    1,
                    0,
                    0,
                    &checkpoint_bytes,
                    Some(header.clone()),
                    INITIAL_NONCE_RESERVATION,
                )?;
                sign_superblock(&mut superblock, Some(&context));
                let encoded = superblock.encode();
                write_all_at(&file, &encoded, SUPERBLOCK_A_OFFSET)?;
                write_all_at(&file, &encoded, SUPERBLOCK_B_OFFSET)?;
                file.sync_data()?;
                write_all_at(&file, &checkpoint_bytes, geometry.checkpoint_offsets[0])?;
                file.sync_all()?;
                (Some(context), Some(header), superblock)
            }
            None => {
                let checkpoint_bytes = checkpoint.encode()?;
                if checkpoint_bytes.len() as u64 > geometry.checkpoint_bytes {
                    return Err(StoreError::MetadataFull {
                        needed: checkpoint_bytes.len() as u64,
                        max: geometry.checkpoint_bytes,
                    });
                }
                write_all_at(&file, &checkpoint_bytes, geometry.checkpoint_offsets[0])?;
                let superblock = geometry.superblock(1, 0, 0, &checkpoint_bytes, None, 0)?;
                let encoded = superblock.encode();
                write_all_at(&file, &encoded, SUPERBLOCK_A_OFFSET)?;
                write_all_at(&file, &encoded, SUPERBLOCK_B_OFFSET)?;
                file.sync_all()?;
                (None, None, superblock)
            }
        };
        let store = Self {
            file,
            _process_lock: process_lock,
            geometry,
            generation: 1,
            last_txn: 0,
            active_slot: 0,
            mapping: BTreeMap::new(),
            overlay: BTreeMap::new(),
            journal_used: 0,
            dirty: false,
            crypto,
            encryption_header,
            superblock,
        };
        Ok((
            store,
            RecoveryReport {
                generation: 1,
                recovered_transactions: 0,
                replayed_journal_bytes: 0,
                journal_tail_discarded: false,
            },
        ))
    }

    /// Opens a plaintext format-v1 store. Encrypted stores are rejected with
    /// [`StoreError::Encrypted`].
    pub fn open(path: &Path) -> Result<(Self, RecoveryReport), StoreError> {
        Self::open_internal(path, None)
    }

    /// Opens an encrypted format-v2 store with a password-derived key.
    pub fn open_encrypted(
        path: &Path,
        password: &str,
    ) -> Result<(Self, RecoveryReport), StoreError> {
        Self::open_internal(path, Some(OpenCredentials::Password(password)))
    }

    /// Opens an encrypted format-v2 store with a caller-supplied 256-bit key.
    pub fn open_encrypted_with_key(
        path: &Path,
        key: impl AsRef<[u8]>,
    ) -> Result<(Self, RecoveryReport), StoreError> {
        let key = key_from_bytes(key.as_ref())?;
        Self::open_internal(path, Some(OpenCredentials::Key(key)))
    }

    fn open_internal(
        path: &Path,
        credentials: Option<OpenCredentials<'_>>,
    ) -> Result<(Self, RecoveryReport), StoreError> {
        let file = OpenOptions::new().read(true).write(true).open(path)?;
        match file.try_lock() {
            Ok(()) => {}
            Err(std::fs::TryLockError::WouldBlock) => return Err(StoreError::Locked),
            Err(std::fs::TryLockError::Error(error)) => return Err(StoreError::Io(error)),
        }
        let process_lock = ProcessLock::acquire(path)?;
        let file_len = file.metadata()?.len();
        if file_len < SUPERBLOCK_B_OFFSET + SUPERBLOCK_SIZE as u64 {
            return Err(StoreError::Corrupt("file too small"));
        }
        let mut decoded: Vec<([u8; SUPERBLOCK_SIZE], Superblock)> = Vec::new();
        let mut saw_plaintext = false;
        let mut saw_encrypted = false;
        for offset in [SUPERBLOCK_A_OFFSET, SUPERBLOCK_B_OFFSET] {
            let mut bytes = [0u8; SUPERBLOCK_SIZE];
            read_exact_at(&file, &mut bytes, offset)?;
            if let Ok(superblock) = Superblock::decode(&bytes) {
                if superblock.capacity_blocks <= MAX_CAPACITY_BLOCKS {
                    if superblock.version == ENCRYPTED_FORMAT_VERSION {
                        saw_encrypted = true;
                    } else {
                        saw_plaintext = true;
                    }
                    decoded.push((bytes, superblock));
                }
            }
        }
        let want_encrypted = credentials.is_some();
        let mut candidates = decoded
            .iter()
            .filter(|(_, superblock)| {
                (superblock.version == ENCRYPTED_FORMAT_VERSION) == want_encrypted
            })
            .collect::<Vec<_>>();
        if candidates.is_empty() {
            if want_encrypted && saw_plaintext {
                return Err(StoreError::NotEncrypted);
            }
            if !want_encrypted && saw_encrypted {
                return Err(StoreError::Encrypted);
            }
            return Err(StoreError::Corrupt("no valid superblock"));
        }
        candidates.sort_by_key(|(_, superblock)| {
            (
                std::cmp::Reverse(superblock.generation),
                std::cmp::Reverse(superblock.nonce_high_water),
            )
        });
        let mut checkpoint_error = StoreError::Corrupt("no valid checkpoint");
        let mut wrong_key_seen = false;
        let mut verified_key_seen = false;
        for (raw, superblock) in candidates {
            let geometry = Geometry::from_superblock(superblock);
            if geometry.image_len()? != file_len {
                checkpoint_error = StoreError::InvalidGeometry("file length");
                continue;
            }
            let (crypto, encryption_header) = match Self::unlock(
                superblock,
                raw,
                &geometry,
                credentials.as_ref(),
                &mut wrong_key_seen,
                &mut verified_key_seen,
            )? {
                UnlockOutcome::Unlocked(pair) => pair,
                UnlockOutcome::WrongKey => continue,
                UnlockOutcome::Unauthenticated => {
                    checkpoint_error = StoreError::Corrupt("superblock authentication failed");
                    continue;
                }
            };
            let mut superblock = superblock.clone();
            let mut crypto = crypto;
            let mut high_water = superblock.nonce_high_water;
            if let Some(context) = crypto.as_mut() {
                // Recovery takes the maximum nonce high-water mark from every
                // authenticated superblock, every authenticated checkpoint
                // slot, and every successfully decrypted journal record, so a
                // rolled-back or partially written superblock cannot cause a
                // sequence to be reused.
                for (other_raw, other) in &decoded {
                    if other.version == ENCRYPTED_FORMAT_VERSION
                        && context.verify_superblock_mac(
                            &other_raw[..SUPERBLOCK_MAC_COVERED_LEN],
                            &other.superblock_mac,
                        )
                    {
                        high_water = high_water.max(other.nonce_high_water);
                    }
                }
                high_water = high_water.max(max_checkpoint_sequence(&file, &geometry, context)?);
                context.resume_after_high_water(high_water)?;
            }
            let checkpoint =
                match Self::load_checkpoint(&file, &geometry, &superblock, crypto.as_ref()) {
                    Ok(checkpoint) => checkpoint,
                    Err(StoreError::Io(error)) => return Err(StoreError::Io(error)),
                    Err(error) => {
                        checkpoint_error = error;
                        continue;
                    }
                };
            let mut mapping = BTreeMap::new();
            if let Err(error) = load_mapping(&checkpoint, &mut mapping) {
                checkpoint_error = error;
                continue;
            }
            let replay = match replay_journal(
                &file,
                &geometry,
                &superblock,
                &mut mapping,
                crypto.as_ref(),
            ) {
                Ok(replay) => replay,
                Err(StoreError::Io(error)) => return Err(StoreError::Io(error)),
                Err(error) => {
                    checkpoint_error = error;
                    continue;
                }
            };
            if let Some(context) = crypto.as_mut() {
                let replayed_high = high_water.max(replay.max_sequence);
                if replayed_high != high_water {
                    context.resume_after_high_water(replayed_high)?;
                    high_water = replayed_high;
                }
            }
            superblock.nonce_high_water = high_water;
            let last_txn = superblock
                .last_txn
                .checked_add(replay.transactions)
                .ok_or(StoreError::ArithmeticOverflow)?;
            let report = RecoveryReport {
                generation: superblock.generation,
                recovered_transactions: replay.transactions,
                replayed_journal_bytes: replay.bytes,
                journal_tail_discarded: replay.tail_discarded,
            };
            let store = Self {
                file,
                _process_lock: process_lock,
                geometry,
                generation: superblock.generation,
                last_txn,
                active_slot: superblock.checkpoint_slot,
                mapping,
                overlay: replay.overlay,
                journal_used: replay.bytes,
                dirty: replay.transactions > 0,
                crypto,
                encryption_header,
                superblock,
            };
            return Ok((store, report));
        }
        if want_encrypted && wrong_key_seen && !verified_key_seen {
            return Err(StoreError::WrongKey);
        }
        Err(checkpoint_error)
    }

    fn unlock(
        superblock: &Superblock,
        raw: &[u8; SUPERBLOCK_SIZE],
        geometry: &Geometry,
        credentials: Option<&OpenCredentials<'_>>,
        wrong_key_seen: &mut bool,
        verified_key_seen: &mut bool,
    ) -> Result<UnlockOutcome, StoreError> {
        let Some(credentials) = credentials else {
            return Ok(UnlockOutcome::Unlocked((None, None)));
        };
        let Some(header) = superblock.encryption.as_ref() else {
            return Err(StoreError::Corrupt("missing encryption metadata"));
        };
        let key = match credentials {
            OpenCredentials::Password(password) => derive_password_key(password, &header.salt)
                .map_err(|_| StoreError::Encryption("password key derivation failed"))?,
            OpenCredentials::Key(key) => *key,
        };
        if !verify_key(
            &key,
            &geometry.disk_uuid,
            &header.salt,
            header.key_epoch,
            &header.verifier,
        ) {
            *wrong_key_seen = true;
            return Ok(UnlockOutcome::WrongKey);
        }
        *verified_key_seen = true;
        let context = CryptoContext::new(key, header.key_epoch, geometry.disk_uuid);
        if !context.verify_superblock_mac(
            &raw[..SUPERBLOCK_MAC_COVERED_LEN],
            &superblock.superblock_mac,
        ) {
            return Ok(UnlockOutcome::Unauthenticated);
        }
        Ok(UnlockOutcome::Unlocked((
            Some(context),
            Some(header.clone()),
        )))
    }

    fn load_checkpoint(
        file: &File,
        geometry: &Geometry,
        superblock: &Superblock,
        crypto: Option<&CryptoContext>,
    ) -> Result<Checkpoint, StoreError> {
        let checkpoint_len = superblock.checkpoint_len as usize;
        if checkpoint_len < CHECKPOINT_HEADER_SIZE + HASH_SIZE
            || checkpoint_len as u64 > geometry.checkpoint_bytes
        {
            return Err(StoreError::Corrupt("checkpoint length"));
        }
        let mut bytes = vec![0u8; checkpoint_len];
        read_exact_at(
            file,
            &mut bytes,
            geometry.checkpoint_offsets[superblock.checkpoint_slot as usize],
        )?;
        let checkpoint = if geometry.encrypted {
            let Some(context) = crypto else {
                return Err(StoreError::Encryption("missing checkpoint crypto context"));
            };
            let (checkpoint, _sequence) = context.decrypt_checkpoint(&bytes)?;
            if hash(&bytes) != superblock.checkpoint_hash {
                return Err(StoreError::Corrupt("checkpoint hash mismatch"));
            }
            checkpoint
        } else {
            let checkpoint = Checkpoint::decode(&bytes)?;
            if bytes[bytes.len() - HASH_SIZE..] != superblock.checkpoint_hash {
                return Err(StoreError::Corrupt("checkpoint hash mismatch"));
            }
            checkpoint
        };
        if checkpoint.generation != superblock.generation
            || checkpoint.last_txn != superblock.last_txn
            || checkpoint.capacity_blocks != geometry.capacity_blocks
            || checkpoint.disk_uuid != geometry.disk_uuid
        {
            return Err(StoreError::Corrupt("checkpoint metadata mismatch"));
        }
        Ok(checkpoint)
    }

    pub fn read_blocks(&self, lba: u64, count: u32) -> Result<Vec<u8>, StoreError> {
        let byte_len = checked_byte_len(count)?;
        let mut bytes = vec![0u8; byte_len];
        self.read_into(lba, count, &mut bytes)?;
        Ok(bytes)
    }

    pub fn read_into(&self, lba: u64, count: u32, bytes: &mut [u8]) -> Result<(), StoreError> {
        validate_range(lba, count, self.geometry.capacity_blocks)?;
        if bytes.len() != checked_byte_len(count)? {
            return Err(StoreError::InvalidRequest("read buffer length"));
        }
        for index in 0..u64::from(count) {
            let offset = index as usize * BLOCK_SIZE;
            let output = &mut bytes[offset..offset + BLOCK_SIZE];
            let block = lba + index;
            if let Some(data) = self.overlay.get(&block) {
                output.copy_from_slice(data);
            } else if let Some(physical) = self.mapping.get(&block) {
                let slot_offset = self.geometry.data_offset_for_physical(*physical)?;
                if let Some(crypto) = &self.crypto {
                    let mut slot = vec![0u8; DATA_SLOT_SIZE];
                    read_exact_at(&self.file, &mut slot, slot_offset)?;
                    let plaintext = crypto.decrypt_data_slot(block, &slot)?;
                    output.copy_from_slice(&plaintext);
                } else {
                    read_exact_at(&self.file, output, slot_offset)?;
                }
            } else {
                output.fill(0);
            }
        }
        Ok(())
    }

    pub fn write_blocks(
        &mut self,
        lba: u64,
        data: &[u8],
        durability: Durability,
    ) -> Result<u64, StoreError> {
        if data.is_empty() || !data.len().is_multiple_of(BLOCK_SIZE) {
            return Err(StoreError::InvalidRequest("write is not 4 KiB aligned"));
        }
        let count =
            u32::try_from(data.len() / BLOCK_SIZE).map_err(|_| StoreError::ArithmeticOverflow)?;
        validate_range(lba, count, self.geometry.capacity_blocks)?;
        let ops = [TxnOp::Write {
            lba,
            data: data.to_vec(),
        }];
        let sequence = self.commit_ops(&ops)?;
        if durability == Durability::Data {
            self.flush()?;
        }
        Ok(sequence)
    }

    pub fn trim_blocks(&mut self, lba: u64, count: u32) -> Result<u64, StoreError> {
        validate_range(lba, count, self.geometry.capacity_blocks)?;
        let ops = [TxnOp::Trim { lba, count }];
        self.commit_ops(&ops)
    }

    pub fn flush(&mut self) -> Result<u64, StoreError> {
        if self.dirty {
            self.checkpoint()?;
        } else {
            self.file.sync_data()?;
        }
        Ok(self.last_txn)
    }

    pub fn checkpoint(&mut self) -> Result<(), StoreError> {
        if !self.dirty {
            self.file.sync_data()?;
            return Ok(());
        }
        let mut new_mapping = self.mapping.clone();
        let mut used = new_mapping.values().copied().collect::<BTreeSet<_>>();
        let mut next_free = 0u64;
        for lba in self.overlay.keys() {
            if !new_mapping.contains_key(lba) {
                let physical =
                    allocate_physical(&mut used, &mut next_free, self.geometry.capacity_blocks)
                        .ok_or(StoreError::OutOfPhysicalSpace)?;
                new_mapping.insert(*lba, physical);
            }
        }
        let runs = serialize_runs(&new_mapping, self.geometry.capacity_blocks)?;
        let new_generation = self
            .generation
            .checked_add(1)
            .ok_or(StoreError::ArithmeticOverflow)?;
        let checkpoint = Checkpoint {
            generation: new_generation,
            last_txn: self.last_txn,
            capacity_blocks: self.geometry.capacity_blocks,
            disk_uuid: self.geometry.disk_uuid,
            runs,
        };
        // Reserve one sequence per re-encrypted overlay block plus one for the
        // checkpoint. The reservation is persisted and synced before any of
        // these sequences are used for encryption.
        let overlay_len =
            u64::try_from(self.overlay.len()).map_err(|_| StoreError::ArithmeticOverflow)?;
        let plaintext_checkpoint = if self.geometry.encrypted {
            let runs_len = checkpoint
                .runs
                .len()
                .checked_mul(RUN_SIZE)
                .ok_or(StoreError::ArithmeticOverflow)?;
            let projected_len = CHECKPOINT_HEADER_SIZE
                .checked_add(CHECKPOINT_RUNS_PREFIX_LEN)
                .and_then(|value| value.checked_add(runs_len))
                .and_then(|value| value.checked_add(CHECKPOINT_TAG_LEN))
                .ok_or(StoreError::ArithmeticOverflow)?;
            if projected_len as u64 > self.geometry.checkpoint_bytes {
                return Err(StoreError::MetadataFull {
                    needed: projected_len as u64,
                    max: self.geometry.checkpoint_bytes,
                });
            }
            None
        } else {
            let encoded = checkpoint.encode()?;
            if encoded.len() as u64 > self.geometry.checkpoint_bytes {
                return Err(StoreError::MetadataFull {
                    needed: encoded.len() as u64,
                    max: self.geometry.checkpoint_bytes,
                });
            }
            Some(encoded)
        };
        self.reserve_nonces(
            overlay_len
                .checked_add(1)
                .ok_or(StoreError::ArithmeticOverflow)?,
        )?;
        // Data slots consume the first sequences of the reservation. The
        // checkpoint is encrypted last so an authenticated checkpoint slot
        // always carries the highest sequence of its generation.
        for (lba, data) in &self.overlay {
            let physical = new_mapping
                .get(lba)
                .copied()
                .ok_or(StoreError::Corrupt("missing checkpoint mapping"))?;
            let slot_offset = self.geometry.data_offset_for_physical(physical)?;
            if let Some(crypto) = self.crypto.as_mut() {
                let slot = crypto.encrypt_data_slot(*lba, data)?;
                write_all_at(&self.file, &slot, slot_offset)?;
            } else {
                write_all_at(&self.file, data, slot_offset)?;
            }
        }
        self.file.sync_data()?;
        let checkpoint_bytes = if let Some(crypto) = self.crypto.as_mut() {
            crypto.encrypt_checkpoint(&checkpoint)?
        } else {
            plaintext_checkpoint.ok_or(StoreError::Corrupt("missing plaintext checkpoint"))?
        };
        if checkpoint_bytes.len() as u64 > self.geometry.checkpoint_bytes {
            return Err(StoreError::MetadataFull {
                needed: checkpoint_bytes.len() as u64,
                max: self.geometry.checkpoint_bytes,
            });
        }
        let new_slot = 1 - self.active_slot;
        write_all_at(
            &self.file,
            &checkpoint_bytes,
            self.geometry.checkpoint_offsets[new_slot as usize],
        )?;
        self.file.sync_data()?;
        let nonce_high_water = self
            .crypto
            .as_ref()
            .map_or(0, |crypto| crypto.reserved_high());
        let mut superblock = self.geometry.superblock(
            new_generation,
            self.last_txn,
            new_slot,
            &checkpoint_bytes,
            self.encryption_header.clone(),
            nonce_high_water,
        )?;
        sign_superblock(&mut superblock, self.crypto.as_ref());
        let encoded = superblock.encode();
        write_all_at(&self.file, &encoded, SUPERBLOCK_A_OFFSET)?;
        write_all_at(&self.file, &encoded, SUPERBLOCK_B_OFFSET)?;
        self.file.sync_data()?;
        self.mapping = new_mapping;
        self.overlay.clear();
        self.active_slot = new_slot;
        self.generation = new_generation;
        self.journal_used = 0;
        self.dirty = false;
        self.superblock = superblock;
        Ok(())
    }

    /// Ensures at least `count` nonce sequences beyond the current position are
    /// durably reserved. The new high-water mark is signed into both
    /// superblocks and synced before the in-memory reservation is raised, so
    /// ciphertext can only ever use sequences covered by a synced, keyed
    /// superblock.
    fn reserve_nonces(&mut self, count: u64) -> Result<(), StoreError> {
        if count == 0 {
            return Ok(());
        }
        let Some(crypto) = self.crypto.as_ref() else {
            return Ok(());
        };
        let used_high = crypto
            .next_sequence()
            .checked_sub(1)
            .ok_or(StoreError::ArithmeticOverflow)?;
        let needed_high = used_high
            .checked_add(count)
            .ok_or(StoreError::ArithmeticOverflow)?;
        if needed_high <= crypto.reserved_high() {
            return Ok(());
        }
        let new_high = needed_high
            .checked_next_multiple_of(NONCE_RESERVATION_BATCH)
            .unwrap_or(needed_high)
            .max(needed_high)
            .max(self.superblock.nonce_high_water);
        let mut reserved = self.superblock.clone();
        reserved.nonce_high_water = new_high;
        sign_superblock(&mut reserved, Some(crypto));
        let encoded = reserved.encode();
        write_all_at(&self.file, &encoded, SUPERBLOCK_A_OFFSET)?;
        self.file.sync_data()?;
        write_all_at(&self.file, &encoded, SUPERBLOCK_B_OFFSET)?;
        self.file.sync_data()?;
        if let Some(crypto) = self.crypto.as_mut() {
            crypto.raise_reserved_high(new_high)?;
        }
        self.superblock = reserved;
        Ok(())
    }

    fn commit_ops(&mut self, ops: &[TxnOp]) -> Result<u64, StoreError> {
        if ops.is_empty() {
            return Err(StoreError::InvalidRequest("empty transaction"));
        }
        for op in ops {
            match op {
                TxnOp::Write { lba, data } => {
                    if data.is_empty() || !data.len().is_multiple_of(BLOCK_SIZE) {
                        return Err(StoreError::InvalidRequest("write is not 4 KiB aligned"));
                    }
                    let count = u32::try_from(data.len() / BLOCK_SIZE)
                        .map_err(|_| StoreError::ArithmeticOverflow)?;
                    validate_range(*lba, count, self.geometry.capacity_blocks)?;
                }
                TxnOp::Trim { lba, count } => {
                    validate_range(*lba, *count, self.geometry.capacity_blocks)?;
                }
            }
        }
        let refs = ops
            .iter()
            .map(|op| match op {
                TxnOp::Write { lba, data } => TxnOpRef::Write { lba: *lba, data },
                TxnOp::Trim { lba, count } => TxnOpRef::Trim {
                    lba: *lba,
                    count: *count,
                },
            })
            .collect::<Vec<_>>();
        let payload = encode_txn(&refs)?;
        let encrypted = self.crypto.is_some();
        let data_payload_len = if encrypted {
            payload
                .len()
                .checked_add(JOURNAL_ENCRYPTED_OVERHEAD)
                .ok_or(StoreError::ArithmeticOverflow)?
        } else {
            payload.len()
        };
        let commit_payload_len = if encrypted {
            COMMIT_PAYLOAD_LEN
                .checked_add(JOURNAL_ENCRYPTED_OVERHEAD)
                .ok_or(StoreError::ArithmeticOverflow)?
        } else {
            COMMIT_PAYLOAD_LEN
        };
        let data_record_len = JOURNAL_HEADER_SIZE
            .checked_add(data_payload_len)
            .ok_or(StoreError::ArithmeticOverflow)?;
        let commit_record_len = JOURNAL_HEADER_SIZE
            .checked_add(commit_payload_len)
            .ok_or(StoreError::ArithmeticOverflow)?;
        let total_len = data_record_len
            .checked_add(commit_record_len)
            .ok_or(StoreError::ArithmeticOverflow)?;
        if total_len as u64 > self.geometry.journal_bytes {
            return Err(StoreError::TransactionTooLarge {
                size: total_len as u64,
                max: self.geometry.journal_bytes,
            });
        }
        if self.journal_used + total_len as u64 > self.geometry.journal_bytes {
            self.checkpoint()?;
        }
        if self.journal_used + total_len as u64 > self.geometry.journal_bytes {
            return Err(StoreError::JournalFull);
        }
        let txn_id = self
            .last_txn
            .checked_add(1)
            .ok_or(StoreError::ArithmeticOverflow)?;
        // One sequence for the data record, one for the commit record. The
        // reservation is synced before the journal records are encrypted or
        // written.
        self.reserve_nonces(2)?;
        let op_count = u32::try_from(ops.len()).map_err(|_| StoreError::ArithmeticOverflow)?;
        let (data_record, commit_record) = if let Some(crypto) = self.crypto.as_mut() {
            let encrypted_data = crypto.encrypt_journal_payload(
                RecordKind::Data,
                self.generation,
                txn_id,
                &payload,
            )?;
            let data_record = encode_record(
                RecordKind::Data,
                true,
                self.generation,
                txn_id,
                &encrypted_data,
            )?;
            let mut data_checksum = [0u8; HASH_SIZE];
            data_checksum.copy_from_slice(
                data_record
                    .get(32..64)
                    .ok_or(StoreError::Corrupt("journal checksum"))?,
            );
            let commit_payload = encode_commit(txn_id, op_count, &data_checksum);
            let encrypted_commit = crypto.encrypt_journal_payload(
                RecordKind::Commit,
                self.generation,
                txn_id,
                &commit_payload,
            )?;
            let commit_record = encode_record(
                RecordKind::Commit,
                true,
                self.generation,
                txn_id,
                &encrypted_commit,
            )?;
            (data_record, commit_record)
        } else {
            let data_record =
                encode_record(RecordKind::Data, false, self.generation, txn_id, &payload)?;
            let mut data_checksum = [0u8; HASH_SIZE];
            data_checksum.copy_from_slice(
                data_record
                    .get(32..64)
                    .ok_or(StoreError::Corrupt("journal checksum"))?,
            );
            let commit_payload = encode_commit(txn_id, op_count, &data_checksum);
            let commit_record = encode_record(
                RecordKind::Commit,
                false,
                self.generation,
                txn_id,
                &commit_payload,
            )?;
            (data_record, commit_record)
        };
        let actual_total = data_record
            .len()
            .checked_add(commit_record.len())
            .ok_or(StoreError::ArithmeticOverflow)?;
        if actual_total != total_len {
            return Err(StoreError::Encryption("journal record length mismatch"));
        }
        let journal_offset = self.geometry.journal_offset + self.journal_used;
        write_all_at(&self.file, &data_record, journal_offset)?;
        write_all_at(
            &self.file,
            &commit_record,
            journal_offset + data_record.len() as u64,
        )?;
        self.file.sync_data()?;
        for op in ops {
            apply_op(
                op,
                &mut self.mapping,
                &mut self.overlay,
                self.geometry.capacity_blocks,
            )?;
        }
        self.journal_used += total_len as u64;
        self.last_txn = txn_id;
        self.dirty = true;
        Ok(txn_id)
    }

    pub fn capacity_blocks(&self) -> u64 {
        self.geometry.capacity_blocks
    }

    pub fn capacity_bytes(&self) -> u64 {
        self.geometry.capacity_blocks * BLOCK_SIZE as u64
    }

    pub fn allocated_blocks(&self) -> u64 {
        let unmapped_overlay = self
            .overlay
            .keys()
            .filter(|lba| !self.mapping.contains_key(lba))
            .count() as u64;
        self.mapping.len() as u64 + unmapped_overlay
    }

    pub fn image_len(&self) -> u64 {
        self.geometry
            .image_len()
            .unwrap_or(self.geometry.data_offset)
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn last_committed_sequence(&self) -> u64 {
        self.last_txn
    }

    pub fn journal_bytes_used(&self) -> u64 {
        self.journal_used
    }

    pub fn mapped_blocks(&self) -> usize {
        self.mapping.len()
            + self
                .overlay
                .keys()
                .filter(|lba| !self.mapping.contains_key(lba))
                .count()
    }

    /// Returns true when this store uses format version 2 authenticated
    /// encryption for data blocks and journal records.
    pub fn is_encrypted(&self) -> bool {
        self.geometry.encrypted
    }

    /// Returns the active key epoch for an encrypted store.
    pub fn key_epoch(&self) -> Option<u64> {
        self.crypto.as_ref().map(CryptoContext::key_epoch)
    }

    /// Returns the persisted nonce sequence high-water mark (`0` for plaintext
    /// format-v1 stores).
    pub fn nonce_high_water(&self) -> u64 {
        self.superblock.nonce_high_water
    }

    /// Returns the on-disk format version of this store (1 or 2).
    pub fn store_format_version(&self) -> u16 {
        if self.geometry.encrypted {
            ENCRYPTED_FORMAT_VERSION
        } else {
            FORMAT_VERSION
        }
    }
}

/// Maximum nonce sequence found in any authenticated v2 checkpoint slot.
/// Unreadable or unauthenticated slots are ignored; only a checkpoint that
/// authenticates under the store key can raise the recovered high-water mark.
fn max_checkpoint_sequence(
    file: &File,
    geometry: &Geometry,
    crypto: &CryptoContext,
) -> Result<u64, StoreError> {
    if !geometry.encrypted {
        return Ok(0);
    }
    let mut max_sequence = 0u64;
    for offset in geometry.checkpoint_offsets {
        let mut header = [0u8; CHECKPOINT_HEADER_SIZE];
        read_exact_at(file, &mut header, offset)?;
        let Some((total_len, _sequence)) = checkpoint_slot_header(
            &header,
            geometry.checkpoint_bytes,
            &geometry.disk_uuid,
            crypto.key_epoch(),
        ) else {
            continue;
        };
        let mut bytes = vec![0u8; total_len];
        read_exact_at(file, &mut bytes, offset)?;
        if let Ok((_checkpoint, sequence)) = crypto.decrypt_checkpoint(&bytes) {
            max_sequence = max_sequence.max(sequence);
        }
    }
    Ok(max_sequence)
}

fn key_from_bytes(bytes: &[u8]) -> Result<[u8; 32], StoreError> {
    bytes
        .try_into()
        .map_err(|_| StoreError::Encryption("raw key must be exactly 32 bytes"))
}

fn validate_range(lba: u64, count: u32, capacity: u64) -> Result<(), StoreError> {
    if count == 0 {
        return Err(StoreError::InvalidRequest("zero block count"));
    }
    lba.checked_add(u64::from(count))
        .filter(|end| *end <= capacity)
        .ok_or(StoreError::InvalidRequest("block range outside capacity"))?;
    Ok(())
}

fn checked_byte_len(count: u32) -> Result<usize, StoreError> {
    usize::try_from(count)
        .ok()
        .and_then(|value| value.checked_mul(BLOCK_SIZE))
        .ok_or(StoreError::ArithmeticOverflow)
}

fn load_mapping(
    checkpoint: &Checkpoint,
    mapping: &mut BTreeMap<u64, u64>,
) -> Result<(), StoreError> {
    let mut physical = BTreeSet::new();
    for run in &checkpoint.runs {
        run.physical
            .checked_add(u64::from(run.count))
            .filter(|end| *end <= checkpoint.capacity_blocks)
            .ok_or(StoreError::Corrupt("run physical range"))?;
        if run
            .lba
            .checked_add(u64::from(run.count))
            .filter(|end| *end <= checkpoint.capacity_blocks)
            .is_none()
        {
            return Err(StoreError::Corrupt("run LBA range"));
        }
        for index in 0..u64::from(run.count) {
            if !physical.insert(run.physical + index) {
                return Err(StoreError::Corrupt("duplicate physical mapping"));
            }
            mapping.insert(run.lba + index, run.physical + index);
        }
    }
    Ok(())
}

struct Replay {
    transactions: u64,
    bytes: u64,
    tail_discarded: bool,
    overlay: BTreeMap<u64, Vec<u8>>,
    /// Highest nonce sequence observed in successfully authenticated journal
    /// payloads, including records whose commit was missing or invalid.
    max_sequence: u64,
}

fn replay_journal(
    file: &File,
    geometry: &Geometry,
    superblock: &Superblock,
    mapping: &mut BTreeMap<u64, u64>,
    crypto: Option<&CryptoContext>,
) -> Result<Replay, StoreError> {
    let mut overlay = BTreeMap::new();
    let mut offset = 0u64;
    let mut expected_txn = superblock
        .last_txn
        .checked_add(1)
        .ok_or(StoreError::ArithmeticOverflow)?;
    let mut transactions = 0u64;
    let mut tail_discarded = false;
    let mut max_sequence = 0u64;
    let encrypted_store = geometry.encrypted;
    loop {
        let remaining = geometry.journal_bytes - offset;
        if remaining < JOURNAL_HEADER_SIZE as u64 {
            break;
        }
        let header = match read_journal_header(file, geometry, offset) {
            Ok(Some(header)) => header,
            Ok(None) => {
                tail_discarded = !record_is_zero(file, geometry, offset)?;
                break;
            }
            Err(StoreError::Io(error)) => return Err(StoreError::Io(error)),
            Err(_) => {
                tail_discarded = true;
                break;
            }
        };
        if header.generation != superblock.generation {
            break;
        }
        if header.txn_id != expected_txn
            || header.kind != RecordKind::Data
            || header.encrypted != encrypted_store
        {
            tail_discarded = true;
            break;
        }
        let data_end = offset
            .checked_add(JOURNAL_HEADER_SIZE as u64)
            .and_then(|value| value.checked_add(u64::from(header.payload_len)))
            .ok_or(StoreError::ArithmeticOverflow)?;
        if data_end > geometry.journal_bytes {
            tail_discarded = true;
            break;
        }
        let mut data_payload = vec![0u8; header.payload_len as usize];
        read_exact_at(
            file,
            &mut data_payload,
            geometry.journal_offset + offset + JOURNAL_HEADER_SIZE as u64,
        )?;
        if !crate::format::verify_record(&header, &data_payload) {
            tail_discarded = true;
            break;
        }
        let plaintext_payload = if encrypted_store {
            let Some(context) = crypto else {
                return Err(StoreError::Encryption("missing journal crypto context"));
            };
            let sequence = journal_payload_sequence(&data_payload);
            match context.decrypt_journal_payload(
                RecordKind::Data,
                header.generation,
                header.txn_id,
                &data_payload,
            ) {
                Ok(payload) => {
                    // Authenticated payloads carry a valid sequence even if the
                    // matching commit record is missing or discarded.
                    if let Some(sequence) = sequence {
                        max_sequence = max_sequence.max(sequence);
                    }
                    payload
                }
                Err(StoreError::Encryption(_)) => {
                    tail_discarded = true;
                    break;
                }
                Err(error) => return Err(error),
            }
        } else {
            data_payload
        };
        let ops = match decode_txn(&plaintext_payload) {
            Ok(ops) => ops,
            Err(_) => {
                tail_discarded = true;
                break;
            }
        };
        let commit_offset = data_end;
        let expected_commit_payload_len = if encrypted_store {
            COMMIT_PAYLOAD_LEN + JOURNAL_ENCRYPTED_OVERHEAD
        } else {
            COMMIT_PAYLOAD_LEN
        };
        let commit_end = commit_offset
            .checked_add(JOURNAL_HEADER_SIZE as u64)
            .and_then(|value| value.checked_add(expected_commit_payload_len as u64))
            .ok_or(StoreError::ArithmeticOverflow)?;
        if commit_end > geometry.journal_bytes {
            tail_discarded = true;
            break;
        }
        let commit_header = match read_journal_header(file, geometry, commit_offset) {
            Ok(Some(header)) => header,
            Ok(None) => {
                tail_discarded = true;
                break;
            }
            Err(StoreError::Io(error)) => return Err(StoreError::Io(error)),
            Err(_) => {
                tail_discarded = true;
                break;
            }
        };
        if commit_header.kind != RecordKind::Commit
            || commit_header.generation != superblock.generation
            || commit_header.txn_id != expected_txn
            || commit_header.encrypted != encrypted_store
            || commit_header.payload_len as usize != expected_commit_payload_len
        {
            tail_discarded = true;
            break;
        }
        let mut commit_payload = vec![0u8; expected_commit_payload_len];
        read_exact_at(
            file,
            &mut commit_payload,
            geometry.journal_offset + commit_offset + JOURNAL_HEADER_SIZE as u64,
        )?;
        if !crate::format::verify_record(&commit_header, &commit_payload) {
            tail_discarded = true;
            break;
        }
        let plaintext_commit = if encrypted_store {
            let Some(context) = crypto else {
                return Err(StoreError::Encryption("missing journal crypto context"));
            };
            let sequence = journal_payload_sequence(&commit_payload);
            match context.decrypt_journal_payload(
                RecordKind::Commit,
                commit_header.generation,
                commit_header.txn_id,
                &commit_payload,
            ) {
                Ok(payload) => {
                    if let Some(sequence) = sequence {
                        max_sequence = max_sequence.max(sequence);
                    }
                    payload
                }
                Err(StoreError::Encryption(_)) => {
                    tail_discarded = true;
                    break;
                }
                Err(error) => return Err(error),
            }
        } else {
            commit_payload
        };
        if plaintext_commit.len() != COMMIT_PAYLOAD_LEN {
            tail_discarded = true;
            break;
        }
        let Some((data_txn, op_count, data_checksum)) = decode_commit(&plaintext_commit) else {
            tail_discarded = true;
            break;
        };
        if data_txn != expected_txn
            || op_count as usize != ops.len()
            || data_checksum != header.checksum
        {
            tail_discarded = true;
            break;
        }
        if validate_ops(&ops, geometry.capacity_blocks).is_err() {
            tail_discarded = true;
            break;
        }
        for op in &ops {
            apply_op(op, mapping, &mut overlay, geometry.capacity_blocks)?;
        }
        expected_txn = expected_txn
            .checked_add(1)
            .ok_or(StoreError::ArithmeticOverflow)?;
        transactions += 1;
        offset = commit_end;
    }
    Ok(Replay {
        transactions,
        bytes: offset,
        tail_discarded,
        overlay,
        max_sequence,
    })
}

fn read_journal_header(
    file: &File,
    geometry: &Geometry,
    offset: u64,
) -> Result<Option<RecordHeader>, StoreError> {
    let mut bytes = [0u8; JOURNAL_HEADER_SIZE];
    read_exact_at(file, &mut bytes, geometry.journal_offset + offset)?;
    if bytes == [0u8; JOURNAL_HEADER_SIZE] {
        return Ok(None);
    }
    match decode_header(&bytes) {
        Ok(header) => Ok(Some(header)),
        Err(StoreError::UnsupportedVersion(version)) => {
            Err(StoreError::UnsupportedVersion(version))
        }
        Err(_) => Ok(None),
    }
}

fn record_is_zero(file: &File, geometry: &Geometry, offset: u64) -> Result<bool, StoreError> {
    if geometry.journal_bytes - offset < JOURNAL_HEADER_SIZE as u64 {
        return Ok(true);
    }
    let mut bytes = [0u8; JOURNAL_HEADER_SIZE];
    read_exact_at(file, &mut bytes, geometry.journal_offset + offset)?;
    Ok(bytes == [0u8; JOURNAL_HEADER_SIZE])
}

fn validate_ops(ops: &[TxnOp], capacity: u64) -> Result<(), StoreError> {
    for op in ops {
        match op {
            TxnOp::Write { lba, data } => {
                if data.is_empty() || !data.len().is_multiple_of(BLOCK_SIZE) {
                    return Err(StoreError::Corrupt("write alignment"));
                }
                let count = u32::try_from(data.len() / BLOCK_SIZE)
                    .map_err(|_| StoreError::ArithmeticOverflow)?;
                validate_range(*lba, count, capacity)?;
            }
            TxnOp::Trim { lba, count } => validate_range(*lba, *count, capacity)?,
        }
    }
    Ok(())
}

fn apply_op(
    op: &TxnOp,
    mapping: &mut BTreeMap<u64, u64>,
    overlay: &mut BTreeMap<u64, Vec<u8>>,
    capacity: u64,
) -> Result<(), StoreError> {
    match op {
        TxnOp::Write { lba, data } => {
            if data.is_empty() || !data.len().is_multiple_of(BLOCK_SIZE) {
                return Err(StoreError::Corrupt("write alignment"));
            }
            let count = u32::try_from(data.len() / BLOCK_SIZE)
                .map_err(|_| StoreError::ArithmeticOverflow)?;
            validate_range(*lba, count, capacity)?;
            for (index, chunk) in data.as_chunks::<BLOCK_SIZE>().0.iter().enumerate() {
                overlay.insert(*lba + index as u64, chunk.to_vec());
            }
        }
        TxnOp::Trim { lba, count } => {
            validate_range(*lba, *count, capacity)?;
            for index in 0..u64::from(*count) {
                overlay.remove(&(*lba + index));
                mapping.remove(&(*lba + index));
            }
        }
    }
    Ok(())
}

fn allocate_physical(used: &mut BTreeSet<u64>, next_free: &mut u64, capacity: u64) -> Option<u64> {
    while *next_free < capacity {
        let candidate = *next_free;
        *next_free += 1;
        if used.insert(candidate) {
            return Some(candidate);
        }
    }
    None
}

fn serialize_runs(mapping: &BTreeMap<u64, u64>, capacity: u64) -> Result<Vec<Run>, StoreError> {
    let mut runs: Vec<Run> = Vec::new();
    for (lba, physical) in mapping {
        if *lba >= capacity {
            return Err(StoreError::Corrupt("mapping outside capacity"));
        }
        if let Some(last) = runs.last_mut() {
            let lba_contiguous = last
                .lba
                .checked_add(u64::from(last.count))
                .is_some_and(|end| end == *lba);
            let physical_contiguous = last
                .physical
                .checked_add(u64::from(last.count))
                .is_some_and(|end| end == *physical);
            if lba_contiguous && physical_contiguous && last.count < u32::MAX {
                last.count += 1;
                continue;
            }
        }
        runs.push(Run {
            lba: *lba,
            physical: *physical,
            count: 1,
        });
    }
    let body_len = runs
        .len()
        .checked_mul(RUN_SIZE)
        .ok_or(StoreError::ArithmeticOverflow)?;
    body_len
        .checked_add(CHECKPOINT_HEADER_SIZE + HASH_SIZE)
        .ok_or(StoreError::ArithmeticOverflow)?;
    Ok(runs)
}
