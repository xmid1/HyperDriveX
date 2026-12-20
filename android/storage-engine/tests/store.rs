#![allow(clippy::unwrap_used)]

use std::fs::{self, OpenOptions};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use hyperdrive_storage::{
    read_exact_at, write_all_at, AnchorFile, AnchorRecord, Durability, RollbackAnchor, Store,
    StoreConfig, StoreError, BLOCK_SIZE, ENCRYPTED_STORE_FORMAT_VERSION, FORMAT_VERSION,
};
use sha2::{Digest, Sha256};

static NEXT_ID: AtomicU64 = AtomicU64::new(0);

struct TestFile {
    path: PathBuf,
}

impl TestFile {
    fn new(name: &str) -> Self {
        let directory = std::env::temp_dir().join("hyperdrive-storage-tests");
        fs::create_dir_all(&directory).expect("create test directory");
        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        let path = directory.join(format!("{name}-{}-{id}", std::process::id()));
        let _ = fs::remove_file(&path);
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TestFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

fn config(capacity_blocks: u64) -> StoreConfig {
    StoreConfig {
        capacity_blocks,
        journal_bytes: 256 * 1024,
        checkpoint_bytes: 64 * 1024,
        disk_uuid: *b"hyperdrive-tests",
    }
}

fn block(seed: u8) -> Vec<u8> {
    (0..BLOCK_SIZE)
        .map(|index| seed.wrapping_add(index as u8))
        .collect()
}

#[test]
fn create_reads_unwritten_blocks_as_zero() {
    let file = TestFile::new("zero");
    let (store, report) = Store::create(file.path(), &config(64)).expect("create");
    assert_eq!(report.generation, 1);
    assert_eq!(store.capacity_bytes(), 64 * BLOCK_SIZE as u64);
    assert_eq!(
        fs::metadata(file.path()).expect("metadata").len(),
        store.image_len()
    );
    assert_eq!(
        store.read_blocks(0, 64).expect("read"),
        vec![0u8; 64 * BLOCK_SIZE]
    );
}

#[test]
fn journal_write_survives_reopen_and_flush_clears_journal() {
    let file = TestFile::new("journal-recovery");
    let (mut store, _) = Store::create(file.path(), &config(64)).expect("create");
    let first = block(0x11);
    let second = block(0x22);
    assert_eq!(
        store
            .write_blocks(0, &first, Durability::Journal)
            .expect("write first"),
        1
    );
    assert_eq!(
        store
            .write_blocks(1, &second, Durability::Journal)
            .expect("write second"),
        2
    );
    assert!(store.journal_bytes_used() > 0);
    drop(store);

    let (mut store, report) = Store::open(file.path()).expect("reopen");
    assert_eq!(report.recovered_transactions, 2);
    assert!(report.replayed_journal_bytes > 0);
    assert_eq!(store.last_committed_sequence(), 2);
    assert_eq!(store.read_blocks(0, 1).expect("read first"), first);
    assert_eq!(store.read_blocks(1, 1).expect("read second"), second);

    assert_eq!(store.flush().expect("flush"), 2);
    assert_eq!(store.journal_bytes_used(), 0);
    assert!(store.generation() > report.generation);
    drop(store);

    let (store, report) = Store::open(file.path()).expect("reopen clean");
    assert_eq!(report.recovered_transactions, 0);
    assert_eq!(
        store.read_blocks(0, 2).expect("read"),
        [first, second].concat()
    );
}

#[test]
fn data_durability_checkpoints_before_returning() {
    let file = TestFile::new("data-durability");
    let (mut store, _) = Store::create(file.path(), &config(8)).expect("create");
    let data = block(0x33);
    store
        .write_blocks(3, &data, Durability::Data)
        .expect("write");
    assert_eq!(store.journal_bytes_used(), 0);
    assert!(store.generation() > 1);
    drop(store);

    let (store, report) = Store::open(file.path()).expect("reopen");
    assert_eq!(report.recovered_transactions, 0);
    assert_eq!(store.read_blocks(3, 1).expect("read"), data);
}

#[test]
fn trim_is_idempotent_and_recovered_from_journal() {
    let file = TestFile::new("trim");
    let (mut store, _) = Store::create(file.path(), &config(16)).expect("create");
    let payload = block(0x44);
    store
        .write_blocks(0, &payload.repeat(3), Durability::Data)
        .expect("write");
    store.trim_blocks(1, 2).expect("trim");
    assert_eq!(store.read_blocks(0, 1).expect("read first"), payload);
    assert_eq!(
        store.read_blocks(1, 2).expect("read trimmed"),
        vec![0; 2 * BLOCK_SIZE]
    );
    store.trim_blocks(1, 2).expect("trim again");
    assert_eq!(
        store.read_blocks(1, 2).expect("read trimmed"),
        vec![0; 2 * BLOCK_SIZE]
    );
    drop(store);

    let (store, report) = Store::open(file.path()).expect("reopen");
    assert_eq!(report.recovered_transactions, 2);
    assert_eq!(store.read_blocks(0, 1).expect("read first"), payload);
    assert_eq!(
        store.read_blocks(1, 2).expect("read trimmed"),
        vec![0; 2 * BLOCK_SIZE]
    );
}

#[test]
fn trim_after_checkpoint_persists() {
    let file = TestFile::new("trim-checkpoint");
    let (mut store, _) = Store::create(file.path(), &config(16)).expect("create");
    store
        .write_blocks(0, &block(0x55).repeat(4), Durability::Data)
        .expect("write");
    store.trim_blocks(1, 3).expect("trim");
    store.flush().expect("flush");
    drop(store);

    let (store, report) = Store::open(file.path()).expect("reopen");
    assert_eq!(report.recovered_transactions, 0);
    assert_eq!(store.read_blocks(0, 1).expect("read"), block(0x55));
    assert_eq!(
        store.read_blocks(1, 3).expect("read"),
        vec![0; 3 * BLOCK_SIZE]
    );
}

#[test]
fn overwriting_a_full_store_works() {
    let file = TestFile::new("full-overwrite");
    let (mut store, _) = Store::create(file.path(), &config(2)).expect("create");
    let first = [block(1), block(2)].concat();
    store
        .write_blocks(0, &first, Durability::Data)
        .expect("write full store");
    let second = [block(3), block(4)].concat();
    store
        .write_blocks(0, &second, Durability::Data)
        .expect("overwrite full store");
    assert_eq!(store.read_blocks(0, 2).expect("read"), second);
    drop(store);

    let (store, _) = Store::open(file.path()).expect("reopen");
    assert_eq!(store.read_blocks(0, 2).expect("read"), second);
}

#[test]
fn journal_full_automatically_checkpoints() {
    let file = TestFile::new("auto-checkpoint");
    let mut config = config(64);
    config.journal_bytes = 64 * 1024;
    let (mut store, _) = Store::create(file.path(), &config).expect("create");
    let mut expected = Vec::new();
    for index in 0..20u8 {
        let payload = block(index);
        store
            .write_blocks(u64::from(index), &payload, Durability::Journal)
            .expect("write");
        expected.push(payload);
    }
    assert!(store.generation() > 1);
    assert_eq!(store.read_blocks(0, 20).expect("read"), expected.concat());
    drop(store);

    let (store, report) = Store::open(file.path()).expect("reopen");
    assert!(report.recovered_transactions < 20);
    assert_eq!(store.read_blocks(0, 20).expect("read"), expected.concat());
}

#[test]
fn checkpoint_slot_full_is_reported_without_losing_journal_data() {
    let file = TestFile::new("metadata-full");
    let mut config = config(512);
    config.journal_bytes = 1024 * 1024;
    config.checkpoint_bytes = 4096;
    let (mut store, _) = Store::create(file.path(), &config).expect("create");
    for index in 0..200u64 {
        store
            .write_blocks(index * 2, &block(index as u8), Durability::Journal)
            .expect("write");
    }
    let error = store.flush().expect_err("checkpoint should not fit");
    assert!(matches!(error, StoreError::MetadataFull { .. }));
    assert_eq!(store.read_blocks(0, 1).expect("read"), block(0));
    drop(store);

    let (store, report) = Store::open(file.path()).expect("reopen");
    assert_eq!(report.recovered_transactions, 200);
    assert_eq!(store.read_blocks(0, 1).expect("read"), block(0));
    assert_eq!(store.read_blocks(398, 1).expect("read"), block(199));
}

#[test]
fn first_commit_missing_is_discarded() {
    let file = TestFile::new("torn-commit");
    let (mut store, _) = Store::create(file.path(), &config(8)).expect("create");
    let data = block(0x66);
    store
        .write_blocks(0, &data, Durability::Journal)
        .expect("write");
    drop(store);

    let handle = OpenOptions::new()
        .write(true)
        .open(file.path())
        .expect("open raw");
    let commit_header_offset = 8192 + 64 + (4 + 20 + BLOCK_SIZE) as u64;
    write_all_at(&handle, &[0u8; 64], commit_header_offset).expect("corrupt commit");
    drop(handle);

    let (store, report) = Store::open(file.path()).expect("reopen");
    assert_eq!(report.recovered_transactions, 0);
    assert!(report.journal_tail_discarded);
    assert_eq!(store.read_blocks(0, 1).expect("read"), vec![0; BLOCK_SIZE]);
    assert_eq!(store.last_committed_sequence(), 0);
}

#[test]
fn crash_before_superblock_switch_replays_journal() {
    let file = TestFile::new("pre-superblock");
    let (store, _) = Store::create(file.path(), &config(8)).expect("create");
    drop(store);
    // Read before journal writes; Windows byte-range locks block reads from a
    // second handle while the store is open.
    let old_superblock = read_exact(file.path(), 0, 4096);
    let (mut store, _) = Store::open(file.path()).expect("reopen for journal write");
    let data = block(0x77);
    store
        .write_blocks(0, &data, Durability::Journal)
        .expect("write");
    store.flush().expect("checkpoint");
    drop(store);

    let handle = OpenOptions::new()
        .write(true)
        .open(file.path())
        .expect("open raw");
    write_all_at(&handle, &old_superblock, 0).expect("restore superblock A");
    write_all_at(&handle, &old_superblock, 4096).expect("restore superblock B");
    drop(handle);

    let (store, report) = Store::open(file.path()).expect("reopen");
    assert_eq!(report.generation, 1);
    assert_eq!(report.recovered_transactions, 1);
    assert_eq!(store.read_blocks(0, 1).expect("read"), data);
}

#[test]
fn overwritten_block_survives_old_superblock_recovery() {
    let file = TestFile::new("overwrite-fallback");
    let (mut store, _) = Store::create(file.path(), &config(8)).expect("create");
    let original = block(0x10);
    let replacement = block(0x20);
    store
        .write_blocks(0, &original, Durability::Data)
        .expect("write original");
    drop(store);
    let old_superblock = read_exact(file.path(), 0, 4096);
    let (mut store, _) = Store::open(file.path()).expect("reopen");
    store
        .write_blocks(0, &replacement, Durability::Journal)
        .expect("overwrite");
    store.flush().expect("checkpoint overwrite");
    drop(store);

    let handle = OpenOptions::new()
        .write(true)
        .open(file.path())
        .expect("open raw");
    write_all_at(&handle, &old_superblock, 0).expect("restore superblock A");
    write_all_at(&handle, &old_superblock, 4096).expect("restore superblock B");
    drop(handle);

    let (store, report) = Store::open(file.path()).expect("reopen");
    assert_eq!(report.recovered_transactions, 1);
    assert_eq!(store.read_blocks(0, 1).expect("read"), replacement);
}

#[test]
fn corrupt_journal_data_is_not_replayed() {
    let file = TestFile::new("bad-journal-data");
    let (mut store, _) = Store::create(file.path(), &config(8)).expect("create");
    store
        .write_blocks(0, &block(0x99), Durability::Journal)
        .expect("write");
    drop(store);

    let handle = OpenOptions::new()
        .write(true)
        .open(file.path())
        .expect("open raw");
    let payload_offset = 8192 + 64 + 24;
    write_all_at(&handle, &[0xff; 16], payload_offset).expect("corrupt payload");
    drop(handle);

    let (store, report) = Store::open(file.path()).expect("reopen");
    assert_eq!(report.recovered_transactions, 0);
    assert!(report.journal_tail_discarded);
    assert_eq!(store.read_blocks(0, 1).expect("read"), vec![0; BLOCK_SIZE]);
}

#[test]
fn corrupt_primary_superblock_uses_backup() {
    let file = TestFile::new("backup-superblock");
    let (mut store, _) = Store::create(file.path(), &config(8)).expect("create");
    let data = block(0x88);
    store
        .write_blocks(0, &data, Durability::Data)
        .expect("write");
    drop(store);

    let handle = OpenOptions::new()
        .write(true)
        .open(file.path())
        .expect("open raw");
    write_all_at(&handle, &[0u8; 16], 0).expect("corrupt A");
    drop(handle);

    let (store, report) = Store::open(file.path()).expect("open with backup");
    assert_eq!(report.recovered_transactions, 0);
    assert_eq!(store.read_blocks(0, 1).expect("read"), data);
}

#[test]
fn both_superblocks_invalid_are_rejected() {
    let file = TestFile::new("bad-superblocks");
    let (store, _) = Store::create(file.path(), &config(8)).expect("create");
    drop(store);
    let handle = OpenOptions::new()
        .write(true)
        .open(file.path())
        .expect("open raw");
    write_all_at(&handle, &[0u8; 16], 0).expect("corrupt A");
    write_all_at(&handle, &[0u8; 16], 4096).expect("corrupt B");
    drop(handle);

    let error = Store::open(file.path()).expect_err("open should fail");
    assert!(matches!(error, StoreError::Corrupt("no valid superblock")));
}

#[test]
fn exclusive_create_and_lock_are_enforced() {
    let file = TestFile::new("lock");
    let (store, _) = Store::create(file.path(), &config(8)).expect("create");
    let error = Store::create(file.path(), &config(8)).expect_err("create must not overwrite");
    assert!(
        matches!(error, StoreError::Io(error) if error.kind() == std::io::ErrorKind::AlreadyExists)
    );
    let error = Store::open(file.path()).expect_err("second open must not lock");
    assert!(matches!(error, StoreError::Locked));
    drop(store);
    let _ = Store::open(file.path()).expect("lock releases on drop");
}

#[test]
fn invalid_requests_are_rejected() {
    let file = TestFile::new("invalid");
    let (mut store, _) = Store::create(file.path(), &config(8)).expect("create");
    assert!(matches!(
        store.read_blocks(8, 1),
        Err(StoreError::InvalidRequest(_))
    ));
    assert!(matches!(
        store.write_blocks(7, &block(1).repeat(2), Durability::Journal),
        Err(StoreError::InvalidRequest(_))
    ));
    assert!(matches!(
        store.write_blocks(0, &[0u8; 10], Durability::Journal),
        Err(StoreError::InvalidRequest(_))
    ));
    assert!(matches!(
        store.trim_blocks(0, 0),
        Err(StoreError::InvalidRequest(_))
    ));
    assert!(matches!(
        store.read_blocks(0, 0),
        Err(StoreError::InvalidRequest(_))
    ));
}

#[test]
fn random_operations_match_memory_model_across_reopens() {
    let file = TestFile::new("model");
    let capacity = 32u64;
    let (mut store, _) = Store::create(file.path(), &config(capacity)).expect("create");
    let mut model = vec![0u8; capacity as usize * BLOCK_SIZE];
    let mut state = 0x1234_5678_9abc_def0u64;
    for step in 0..2_000u64 {
        state = state
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        let lba = state % capacity;
        let max_count = (capacity - lba).min(4) as u32;
        let count = ((state >> 17) % u64::from(max_count)) as u32 + 1;
        match state % 5 {
            0 | 1 => {
                let mut data = vec![0u8; count as usize * BLOCK_SIZE];
                for (index, byte) in data.iter_mut().enumerate() {
                    *byte = (step as u8).wrapping_add(index as u8);
                }
                let durability = if state.is_multiple_of(23) {
                    Durability::Data
                } else {
                    Durability::Journal
                };
                store
                    .write_blocks(lba, &data, durability)
                    .expect("random write");
                let start = lba as usize * BLOCK_SIZE;
                model[start..start + data.len()].copy_from_slice(&data);
            }
            2 => {
                store.trim_blocks(lba, count).expect("random trim");
                let start = lba as usize * BLOCK_SIZE;
                model[start..start + count as usize * BLOCK_SIZE].fill(0);
            }
            3 => {
                store.flush().expect("random flush");
            }
            _ => {
                drop(store);
                let (reopened, _) = Store::open(file.path()).expect("random reopen");
                store = reopened;
            }
        }
        assert_eq!(
            store.read_blocks(0, capacity as u32).expect("read model"),
            model
        );
    }
    store.flush().expect("final flush");
    drop(store);
    let (store, _) = Store::open(file.path()).expect("final reopen");
    assert_eq!(store.read_blocks(0, capacity as u32).expect("read"), model);
}

#[test]
fn foreign_file_is_not_accepted() {
    let file = TestFile::new("foreign");
    fs::write(file.path(), b"this is not a HyperDrive store").expect("write foreign file");
    let error = Store::open(file.path()).expect_err("foreign file must fail");
    assert!(matches!(error, StoreError::Corrupt("file too small")));
}

fn read_exact(path: &Path, offset: u64, length: usize) -> Vec<u8> {
    let handle = OpenOptions::new().read(true).open(path).expect("open raw");
    let mut bytes = vec![0u8; length];
    read_exact_at(&handle, &mut bytes, offset).expect("read raw");
    bytes
}

// ---- Authenticated-encryption store (format version 2) tests ----

/// Data-region offset for [`config`]: 8192 + 256 KiB journal + 2 * 64 KiB
/// checkpoints, aligned to 4 KiB.
const TEST_DATA_OFFSET: u64 = 401_408;
const ENC_DATA_SLOT_SIZE: usize = 8 + BLOCK_SIZE + 16;
/// Encrypted data record for one 4 KiB write: 64-byte header + 8-byte
/// sequence + 4120-byte plaintext transaction + 16-byte GCM tag.
const ENC_ONE_BLOCK_DATA_RECORD: usize = 64 + 8 + (4 + 20 + BLOCK_SIZE) + 16;
/// Encrypted commit record: 64-byte header + 8-byte sequence + 48-byte
/// commit payload + 16-byte GCM tag.
const ENC_COMMIT_RECORD: usize = 64 + 8 + 48 + 16;
const TEST_KEY: [u8; 32] = [0x5a; 32];
const SECRET_MARKER: &[u8] = b"HDX-ENCRYPTED-PLAINTEXT-MARKER-0123456789";

fn marker_block() -> Vec<u8> {
    SECRET_MARKER
        .iter()
        .copied()
        .cycle()
        .take(BLOCK_SIZE)
        .collect()
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack
        .windows(needle.len())
        .any(|window| window == needle)
}

fn u16_at(bytes: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes(bytes[offset..offset + 2].try_into().expect("u16"))
}

fn u32_at(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(bytes[offset..offset + 4].try_into().expect("u32"))
}

fn u64_at(bytes: &[u8], offset: usize) -> u64 {
    u64::from_le_bytes(bytes[offset..offset + 8].try_into().expect("u64"))
}

/// Recomputes the unkeyed outer journal record checksum after tampering with
/// the on-disk payload, so recovery reaches the AES-GCM authentication check.
fn refresh_record_checksum(path: &Path, record_offset: u64, payload_len: usize) {
    let handle = OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)
        .expect("open raw");
    let mut record = vec![0u8; 64 + payload_len];
    read_exact_at(&handle, &mut record, record_offset).expect("read record");
    let mut hasher = Sha256::new();
    hasher.update(&record[..32]);
    hasher.update(&record[64..]);
    let checksum: [u8; 32] = hasher.finalize().into();
    record[32..64].copy_from_slice(&checksum);
    write_all_at(&handle, &record, record_offset).expect("write record");
}

#[test]
fn encrypted_password_roundtrip_rejects_wrong_credentials_and_hides_plaintext() {
    let file = TestFile::new("enc-password");
    let (mut store, report) =
        Store::create_encrypted(file.path(), &config(64), "correct horse battery staple")
            .expect("create encrypted");
    assert_eq!(report.generation, 1);
    assert!(store.is_encrypted());
    assert_eq!(store.store_format_version(), ENCRYPTED_STORE_FORMAT_VERSION);
    assert_eq!(store.key_epoch(), Some(1));
    assert_eq!(
        store.image_len(),
        TEST_DATA_OFFSET + 64 * ENC_DATA_SLOT_SIZE as u64
    );
    assert_eq!(
        fs::metadata(file.path()).expect("metadata").len(),
        store.image_len()
    );

    let secret = marker_block();
    let other = block(0x3c);
    let first_txn = store
        .write_blocks(0, &secret, Durability::Journal)
        .expect("journal write");
    assert_eq!(first_txn, 1);
    assert_eq!(store.read_blocks(0, 1).expect("read overlay"), secret);
    drop(store);

    // The plaintext appears nowhere on disk while it is only in the journal.
    let bytes = fs::read(file.path()).expect("read file");
    assert!(!contains(&bytes, SECRET_MARKER));

    let error = Store::open(file.path()).expect_err("plaintext open must reject v2");
    assert!(matches!(error, StoreError::Encrypted));

    let error = Store::open_encrypted(file.path(), "wrong password").expect_err("wrong password");
    assert!(matches!(error, StoreError::WrongKey));

    let error = Store::open_encrypted_with_key(file.path(), [0u8; 32]).expect_err("wrong raw key");
    assert!(matches!(error, StoreError::WrongKey));

    let (mut store, report) = Store::open_encrypted(file.path(), "correct horse battery staple")
        .expect("reopen with password");
    assert!(store.is_encrypted());
    assert_eq!(store.key_epoch(), Some(1));
    assert_eq!(report.generation, 1);
    assert_eq!(report.recovered_transactions, 1);
    assert_eq!(store.last_committed_sequence(), 1);
    assert_eq!(store.read_blocks(0, 1).expect("read replayed"), secret);

    store
        .write_blocks(1, &other, Durability::Data)
        .expect("checkpoint write");
    assert_eq!(
        store.read_blocks(0, 2).expect("read both"),
        [secret.clone(), other.clone()].concat()
    );
    assert_eq!(store.journal_bytes_used(), 0);
    assert!(store.generation() > report.generation);
    drop(store);

    let bytes = fs::read(file.path()).expect("read file");
    assert!(!contains(&bytes, SECRET_MARKER));
    assert!(!contains(&bytes, &other));

    let (store, report) =
        Store::open_encrypted(file.path(), "correct horse battery staple").expect("reopen");
    assert_eq!(report.recovered_transactions, 0);
    assert_eq!(
        store.read_blocks(0, 2).expect("read"),
        [secret, other].concat()
    );
}

#[test]
fn encrypted_store_raw_key_layout_and_ciphertext_freshness() {
    let file = TestFile::new("enc-layout");
    let (mut store, _) = Store::create_encrypted_with_key(file.path(), &config(8), TEST_KEY)
        .expect("create encrypted");
    let plaintext = marker_block();
    store
        .write_blocks(0, &plaintext, Durability::Data)
        .expect("write");
    drop(store);

    let superblock = read_exact(file.path(), 0, 4096);
    assert_eq!(&superblock[0..4], b"HDB1");
    assert_eq!(u16_at(&superblock, 4), ENCRYPTED_STORE_FORMAT_VERSION);
    assert_eq!(u64_at(&superblock, 144), 1, "key epoch");
    assert_eq!(u16_at(&superblock, 152), 1, "AES-256-GCM algorithm id");
    assert!(superblock[156..188].iter().any(|byte| *byte != 0), "salt");
    assert!(
        superblock[188..220].iter().any(|byte| *byte != 0),
        "verifier"
    );
    assert_ne!(
        u64_at(&superblock, 220),
        0,
        "persisted nonce high-water mark"
    );
    assert!(
        superblock[228..260].iter().any(|byte| *byte != 0),
        "keyed superblock MAC"
    );
    assert!(superblock[260..4064].iter().all(|byte| *byte == 0));
    assert_eq!(superblock, read_exact(file.path(), 4096, 4096));

    let slot = read_exact(file.path(), TEST_DATA_OFFSET, ENC_DATA_SLOT_SIZE);
    let sequence_a = u64_at(&slot, 0);
    assert_ne!(sequence_a, 0);
    assert!(!contains(&slot, SECRET_MARKER));

    // Rewriting the same plaintext to the same LBA must use a fresh sequence
    // and produce different ciphertext.
    let (mut store, _) =
        Store::open_encrypted_with_key(file.path(), TEST_KEY).expect("reopen with key");
    assert!(store.is_encrypted());
    assert_eq!(store.key_epoch(), Some(1));
    assert_eq!(store.read_blocks(0, 1).expect("read"), plaintext);
    store
        .write_blocks(0, &plaintext, Durability::Data)
        .expect("rewrite");
    drop(store);

    let slot2 = read_exact(file.path(), TEST_DATA_OFFSET, ENC_DATA_SLOT_SIZE);
    let sequence_b = u64_at(&slot2, 0);
    assert_ne!(sequence_b, 0);
    assert_ne!(sequence_a, sequence_b);
    assert_ne!(slot[8..], slot2[8..]);
}

#[test]
fn encrypted_journal_records_are_flag_marked_and_hide_plaintext() {
    let file = TestFile::new("enc-journal-layout");
    let (mut store, _) = Store::create_encrypted_with_key(file.path(), &config(8), TEST_KEY)
        .expect("create encrypted");
    let plaintext = marker_block();
    store
        .write_blocks(0, &plaintext, Durability::Journal)
        .expect("journal write");
    drop(store);

    let journal = read_exact(file.path(), 8192, 256 * 1024);
    assert!(!contains(&journal, SECRET_MARKER));
    let data = &journal[..ENC_ONE_BLOCK_DATA_RECORD];
    assert_eq!(&data[0..4], b"HDJ1");
    assert_eq!(u16_at(data, 4), FORMAT_VERSION);
    assert_eq!(data[6], 1, "data record kind");
    assert_eq!(data[7], 1, "encrypted flag");
    assert_eq!(u64_at(data, 8), 1, "generation");
    assert_eq!(u64_at(data, 16), 1, "txn id");
    assert_eq!(
        u32_at(data, 24) as usize,
        ENC_ONE_BLOCK_DATA_RECORD - 64,
        "on-disk payload length includes sequence and GCM tag"
    );
    assert_ne!(u64_at(data, 64), 0, "data record sequence");
    let commit = &journal[ENC_ONE_BLOCK_DATA_RECORD..ENC_ONE_BLOCK_DATA_RECORD + ENC_COMMIT_RECORD];
    assert_eq!(&commit[0..4], b"HDJ1");
    assert_eq!(commit[6], 2, "commit kind");
    assert_eq!(commit[7], 1, "encrypted flag");
    assert_eq!(u64_at(commit, 16), 1);
    assert_eq!(u32_at(commit, 24) as usize, ENC_COMMIT_RECORD - 64);
    assert_ne!(u64_at(commit, 64), 0, "commit record sequence");
    assert_ne!(u64_at(data, 64), u64_at(commit, 64));
    assert!(journal[ENC_ONE_BLOCK_DATA_RECORD + ENC_COMMIT_RECORD..]
        .iter()
        .all(|byte| *byte == 0));

    let (mut store, report) =
        Store::open_encrypted_with_key(file.path(), TEST_KEY).expect("reopen");
    assert_eq!(report.recovered_transactions, 1);
    assert_eq!(
        report.replayed_journal_bytes as usize,
        ENC_ONE_BLOCK_DATA_RECORD + ENC_COMMIT_RECORD
    );
    assert!(!report.journal_tail_discarded);
    assert_eq!(store.read_blocks(0, 1).expect("read"), plaintext);
    assert!(store.journal_bytes_used() > 0);
    store.flush().expect("flush");
    assert_eq!(store.journal_bytes_used(), 0);
}

#[test]
fn encrypted_data_tamper_and_slot_relocation_are_detected() {
    // Ciphertext bit flip.
    let file = TestFile::new("enc-tamper-data");
    let (mut store, _) = Store::create_encrypted_with_key(file.path(), &config(8), TEST_KEY)
        .expect("create encrypted");
    let first = block(0x11);
    let second = block(0x22);
    store
        .write_blocks(
            0,
            &[first.clone(), second.clone()].concat(),
            Durability::Data,
        )
        .expect("write two blocks");
    drop(store);

    let tamper_offset = TEST_DATA_OFFSET + ENC_DATA_SLOT_SIZE as u64 + 8 + 100;
    let handle = OpenOptions::new()
        .read(true)
        .write(true)
        .open(file.path())
        .expect("open raw");
    let mut byte = [0u8; 1];
    read_exact_at(&handle, &mut byte, tamper_offset).expect("read ciphertext byte");
    byte[0] ^= 0x01;
    write_all_at(&handle, &byte, tamper_offset).expect("tamper ciphertext");
    drop(handle);

    let (store, _) =
        Store::open_encrypted_with_key(file.path(), TEST_KEY).expect("open with damaged slot");
    assert_eq!(store.read_blocks(0, 1).expect("untampered block"), first);
    let error = store
        .read_blocks(1, 1)
        .expect_err("tampered block must fail");
    assert!(matches!(error, StoreError::Encryption(_)));

    // Relocating a valid ciphertext to another LBA must fail AAD binding.
    let file = TestFile::new("enc-relocate-data");
    let (mut store, _) = Store::create_encrypted_with_key(file.path(), &config(8), TEST_KEY)
        .expect("create encrypted");
    store
        .write_blocks(
            0,
            &[first.clone(), second.clone()].concat(),
            Durability::Data,
        )
        .expect("write two blocks");
    drop(store);
    let slot0 = read_exact(file.path(), TEST_DATA_OFFSET, ENC_DATA_SLOT_SIZE);
    let handle = OpenOptions::new()
        .write(true)
        .open(file.path())
        .expect("open raw");
    write_all_at(
        &handle,
        &slot0,
        TEST_DATA_OFFSET + ENC_DATA_SLOT_SIZE as u64,
    )
    .expect("relocate slot");
    drop(handle);

    let (store, _) = Store::open_encrypted_with_key(file.path(), TEST_KEY).expect("open");
    assert_eq!(store.read_blocks(0, 1).expect("original LBA"), first);
    let error = store
        .read_blocks(1, 1)
        .expect_err("relocated ciphertext must not authenticate at another LBA");
    assert!(matches!(error, StoreError::Encryption(_)));

    // Reusing a slot sequence with modified ciphertext must also fail.
    let file = TestFile::new("enc-sequence-tamper");
    let (mut store, _) = Store::create_encrypted_with_key(file.path(), &config(8), TEST_KEY)
        .expect("create encrypted");
    store
        .write_blocks(0, &first, Durability::Data)
        .expect("write");
    drop(store);
    let handle = OpenOptions::new()
        .read(true)
        .write(true)
        .open(file.path())
        .expect("open raw");
    let mut slot = read_exact(file.path(), TEST_DATA_OFFSET, ENC_DATA_SLOT_SIZE);
    slot[0] ^= 0x80;
    write_all_at(&handle, &slot, TEST_DATA_OFFSET).expect("tamper sequence");
    drop(handle);
    let (store, _) = Store::open_encrypted_with_key(file.path(), TEST_KEY).expect("open");
    let error = store.read_blocks(0, 1).expect_err("sequence tamper");
    assert!(matches!(error, StoreError::Encryption(_)));
}

#[test]
fn encrypted_journal_authentication_failure_discards_tail_and_store_recovers() {
    // Tamper the encrypted data payload while keeping the unkeyed outer
    // record checksum valid so recovery must rely on AES-GCM.
    let file = TestFile::new("enc-journal-data-tamper");
    let (mut store, _) = Store::create_encrypted_with_key(file.path(), &config(8), TEST_KEY)
        .expect("create encrypted");
    store
        .write_blocks(0, &marker_block(), Durability::Journal)
        .expect("journal write");
    drop(store);

    let handle = OpenOptions::new()
        .read(true)
        .write(true)
        .open(file.path())
        .expect("open raw");
    let ciphertext_offset = 8192 + 64 + 8 + 100;
    let mut byte = [0u8; 1];
    read_exact_at(&handle, &mut byte, ciphertext_offset).expect("read byte");
    byte[0] ^= 0x40;
    write_all_at(&handle, &byte, ciphertext_offset).expect("tamper data ciphertext");
    drop(handle);
    refresh_record_checksum(file.path(), 8192, ENC_ONE_BLOCK_DATA_RECORD - 64);

    let (mut store, report) =
        Store::open_encrypted_with_key(file.path(), TEST_KEY).expect("open after tamper");
    assert_eq!(report.recovered_transactions, 0);
    assert!(report.journal_tail_discarded);
    assert_eq!(store.last_committed_sequence(), 0);
    assert_eq!(
        store.read_blocks(0, 1).expect("zero block"),
        vec![0u8; BLOCK_SIZE]
    );
    assert_eq!(store.journal_bytes_used(), 0);

    // The store remains usable; new writes overwrite the discarded tail.
    let replacement = block(0x6b);
    store
        .write_blocks(0, &replacement, Durability::Journal)
        .expect("write after tamper");
    store.flush().expect("flush");
    drop(store);
    let (store, _) = Store::open_encrypted_with_key(file.path(), TEST_KEY).expect("reopen");
    assert_eq!(
        store.read_blocks(0, 1).expect("read replacement"),
        replacement
    );

    // Tamper the encrypted commit payload with a valid outer checksum.
    let file = TestFile::new("enc-journal-commit-tamper");
    let (mut store, _) = Store::create_encrypted_with_key(file.path(), &config(8), TEST_KEY)
        .expect("create encrypted");
    store
        .write_blocks(0, &marker_block(), Durability::Journal)
        .expect("journal write");
    drop(store);
    let commit_offset = 8192 + ENC_ONE_BLOCK_DATA_RECORD as u64 + 64 + 8 + 8;
    let handle = OpenOptions::new()
        .read(true)
        .write(true)
        .open(file.path())
        .expect("open raw");
    let mut byte = [0u8; 1];
    read_exact_at(&handle, &mut byte, commit_offset).expect("read commit byte");
    byte[0] ^= 0x20;
    write_all_at(&handle, &byte, commit_offset).expect("tamper commit ciphertext");
    drop(handle);
    refresh_record_checksum(
        file.path(),
        8192 + ENC_ONE_BLOCK_DATA_RECORD as u64,
        ENC_COMMIT_RECORD - 64,
    );

    let (store, report) =
        Store::open_encrypted_with_key(file.path(), TEST_KEY).expect("open after commit tamper");
    assert_eq!(report.recovered_transactions, 0);
    assert!(report.journal_tail_discarded);
    assert_eq!(
        store.read_blocks(0, 1).expect("zero block"),
        vec![0u8; BLOCK_SIZE]
    );

    // Clearing the encrypted flag (downgrade attempt) discards the record.
    let file = TestFile::new("enc-journal-flag-downgrade");
    let (mut store, _) = Store::create_encrypted_with_key(file.path(), &config(8), TEST_KEY)
        .expect("create encrypted");
    store
        .write_blocks(0, &marker_block(), Durability::Journal)
        .expect("journal write");
    drop(store);
    let handle = OpenOptions::new()
        .write(true)
        .open(file.path())
        .expect("open raw");
    write_all_at(&handle, &[0u8], 8192 + 7).expect("clear encrypted flag");
    drop(handle);
    let (store, report) =
        Store::open_encrypted_with_key(file.path(), TEST_KEY).expect("open after flag tamper");
    assert_eq!(report.recovered_transactions, 0);
    assert!(report.journal_tail_discarded);
    assert_eq!(
        store.read_blocks(0, 1).expect("zero block"),
        vec![0u8; BLOCK_SIZE]
    );
}

#[test]
fn encrypted_store_uses_backup_superblock_and_replays_after_rollback() {
    let file = TestFile::new("enc-fallback");
    let (mut store, _) = Store::create_encrypted_with_key(file.path(), &config(8), TEST_KEY)
        .expect("create encrypted");
    let original = block(0x10);
    let replacement = block(0x20);
    store
        .write_blocks(0, &original, Durability::Data)
        .expect("write original");
    drop(store);
    let old_superblock = read_exact(file.path(), 0, 4096);
    assert_eq!(u16_at(&old_superblock, 4), ENCRYPTED_STORE_FORMAT_VERSION);
    assert_eq!(old_superblock, read_exact(file.path(), 4096, 4096));

    let (mut store, report) =
        Store::open_encrypted_with_key(file.path(), TEST_KEY).expect("reopen");
    assert_eq!(report.generation, 2);
    assert_eq!(store.read_blocks(0, 1).expect("read"), original);
    store
        .write_blocks(0, &replacement, Durability::Journal)
        .expect("journal overwrite");
    store.flush().expect("checkpoint overwrite");
    drop(store);

    // Corrupt primary superblock; backup must be used, still requiring the key.
    let handle = OpenOptions::new()
        .write(true)
        .open(file.path())
        .expect("open raw");
    write_all_at(&handle, &[0u8; 16], 0).expect("corrupt primary");
    drop(handle);
    let error = Store::open_encrypted_with_key(file.path(), [0u8; 32])
        .expect_err("wrong key must fail with backup only");
    assert!(matches!(error, StoreError::WrongKey));
    let (store, report) =
        Store::open_encrypted_with_key(file.path(), TEST_KEY).expect("open with backup");
    assert_eq!(report.generation, 3);
    assert_eq!(store.read_blocks(0, 1).expect("read"), replacement);
    drop(store);

    // Roll back both superblocks to generation 2; the still-present encrypted
    // journal record must be replayed and overwrite the old ciphertext.
    let handle = OpenOptions::new()
        .write(true)
        .open(file.path())
        .expect("open raw");
    write_all_at(&handle, &old_superblock, 0).expect("restore A");
    write_all_at(&handle, &old_superblock, 4096).expect("restore B");
    drop(handle);
    let (mut store, report) =
        Store::open_encrypted_with_key(file.path(), TEST_KEY).expect("open rolled back");
    assert_eq!(report.generation, 2);
    assert_eq!(report.recovered_transactions, 1);
    assert_eq!(store.read_blocks(0, 1).expect("replayed"), replacement);
    store.flush().expect("flush replayed overlay");
    drop(store);

    let (store, report) =
        Store::open_encrypted_with_key(file.path(), TEST_KEY).expect("final reopen");
    assert_eq!(report.generation, 3);
    assert_eq!(
        store.read_blocks(0, 1).expect("read persisted"),
        replacement
    );
}

#[test]
fn plaintext_v1_and_encrypted_v2_are_incompatible_and_credentials_validated() {
    let plaintext = TestFile::new("v1-rejects-encrypted-open");
    let (mut store, _) = Store::create(plaintext.path(), &config(8)).expect("create plaintext");
    assert!(!store.is_encrypted());
    assert_eq!(store.store_format_version(), FORMAT_VERSION);
    assert_eq!(store.key_epoch(), None);
    let payload = block(0x71);
    store
        .write_blocks(0, &payload, Durability::Data)
        .expect("write plaintext");
    drop(store);

    let error = Store::open_encrypted(plaintext.path(), "password").expect_err("v1 with password");
    assert!(matches!(error, StoreError::NotEncrypted));
    let error =
        Store::open_encrypted_with_key(plaintext.path(), TEST_KEY).expect_err("v1 with key");
    assert!(matches!(error, StoreError::NotEncrypted));
    let (store, _) = Store::open(plaintext.path()).expect("plaintext reopen");
    assert_eq!(store.read_blocks(0, 1).expect("read"), payload);

    let encrypted = TestFile::new("enc-invalid-create");
    let error = Store::create_encrypted(encrypted.path(), &config(8), "")
        .expect_err("empty password must be rejected");
    assert!(matches!(error, StoreError::Encryption(_)));
    assert!(
        !encrypted.path().exists(),
        "failed create must not leave a file"
    );

    let (store, _) = Store::create_encrypted(encrypted.path(), &config(8), "passphrase")
        .expect("create encrypted");
    drop(store);
    let error = Store::create_encrypted(encrypted.path(), &config(8), "passphrase")
        .expect_err("existing path must not be overwritten");
    assert!(
        matches!(error, StoreError::Io(error) if error.kind() == std::io::ErrorKind::AlreadyExists)
    );
    let error = Store::open_encrypted(encrypted.path(), "").expect_err("empty password open");
    assert!(matches!(error, StoreError::Encryption(_)));
    let error = Store::open(encrypted.path()).expect_err("plaintext open on v2");
    assert!(matches!(error, StoreError::Encrypted));
}

#[test]
fn encrypted_random_operations_match_memory_model_across_reopens() {
    let file = TestFile::new("enc-model");
    let capacity = 16u64;
    let (mut store, _) = Store::create_encrypted_with_key(file.path(), &config(capacity), TEST_KEY)
        .expect("create encrypted");
    let mut model = vec![0u8; capacity as usize * BLOCK_SIZE];
    let mut state = 0xfeed_face_cafe_beefu64;
    for step in 0..600u64 {
        state = state
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        let lba = state % capacity;
        let max_count = (capacity - lba).min(4) as u32;
        let count = ((state >> 17) % u64::from(max_count)) as u32 + 1;
        match state % 5 {
            0 | 1 => {
                let mut data = vec![0u8; count as usize * BLOCK_SIZE];
                for (index, byte) in data.iter_mut().enumerate() {
                    *byte = (step as u8).wrapping_add(index as u8);
                }
                let durability = if state.is_multiple_of(19) {
                    Durability::Data
                } else {
                    Durability::Journal
                };
                store
                    .write_blocks(lba, &data, durability)
                    .expect("random encrypted write");
                let start = lba as usize * BLOCK_SIZE;
                model[start..start + data.len()].copy_from_slice(&data);
            }
            2 => {
                store
                    .trim_blocks(lba, count)
                    .expect("random encrypted trim");
                let start = lba as usize * BLOCK_SIZE;
                model[start..start + count as usize * BLOCK_SIZE].fill(0);
            }
            3 => {
                store.flush().expect("random encrypted flush");
            }
            _ => {
                drop(store);
                let (reopened, _) = Store::open_encrypted_with_key(file.path(), TEST_KEY)
                    .expect("random encrypted reopen");
                assert!(reopened.is_encrypted());
                store = reopened;
            }
        }
        assert_eq!(
            store
                .read_blocks(0, capacity as u32)
                .expect("read encrypted model"),
            model
        );
    }
    store.flush().expect("final encrypted flush");
    drop(store);
    let (store, _) = Store::open_encrypted_with_key(file.path(), TEST_KEY).expect("final reopen");
    assert_eq!(store.read_blocks(0, capacity as u32).expect("read"), model);
    drop(store);
    let bytes = fs::read(file.path()).expect("read file");
    assert!(!contains(&bytes, SECRET_MARKER));
}

// ---- Storage audit hardening: superblock MAC, encrypted checkpoints, and
// ---- persisted monotonic nonce reservations (format version 2).

const CHECKPOINT_A_OFFSET: u64 = 8192 + 256 * 1024;
const CHECKPOINT_B_OFFSET: u64 = CHECKPOINT_A_OFFSET + 64 * 1024;
const ENC_CHECKPOINT_HEADER: usize = 128;
const NONCE_BATCH: u64 = 65_536;

fn write_raw(path: &Path, offset: u64, bytes: &[u8]) {
    let handle = OpenOptions::new().write(true).open(path).expect("open raw");
    write_all_at(&handle, bytes, offset).expect("raw write");
}

fn read_superblock(path: &Path, index: u64) -> Vec<u8> {
    read_exact(path, index * 4096, 4096)
}

fn read_u64(path: &Path, offset: u64) -> u64 {
    u64_at(&read_exact(path, offset, 8), 0)
}

/// Recomputes the unkeyed outer superblock checksum after tampering with the
/// superblock body, so decoding reaches the keyed superblock MAC check.
fn refresh_outer_hash(superblock: &mut [u8]) {
    let mut hasher = Sha256::new();
    hasher.update(&superblock[..4064]);
    let digest: [u8; 32] = hasher.finalize().into();
    superblock[4064..4096].copy_from_slice(&digest);
}

/// Returns `(data_record_sequence, commit_record_sequence)` for the journal
/// transaction at `txn_index`.
fn journal_sequences(path: &Path, txn_index: u64) -> (u64, u64) {
    let txn_size = (ENC_ONE_BLOCK_DATA_RECORD + ENC_COMMIT_RECORD) as u64;
    let base = 8192 + txn_index * txn_size;
    let data = read_u64(path, base + 64);
    let commit = read_u64(path, base + ENC_ONE_BLOCK_DATA_RECORD as u64 + 64);
    (data, commit)
}

#[test]
fn encrypted_superblock_mac_rejects_forgery_and_falls_back_to_backup() {
    let file = TestFile::new("enc-superblock-mac");
    let (mut store, _) = Store::create_encrypted_with_key(file.path(), &config(8), TEST_KEY)
        .expect("create encrypted");
    let payload = block(0x44);
    store
        .write_blocks(0, &payload, Durability::Data)
        .expect("write");
    drop(store);

    let authentic = read_superblock(file.path(), 0);
    assert_eq!(authentic, read_superblock(file.path(), 1));
    assert_ne!(u64_at(&authentic, 220), 0, "nonce high-water mark");
    assert!(
        authentic[228..260].iter().any(|byte| *byte != 0),
        "keyed MAC"
    );
    assert!(authentic[260..4064].iter().all(|byte| *byte == 0));

    // Forge a MAC-covered field and refresh only the unkeyed outer checksum.
    // The keyed superblock MAC must detect the forgery.
    let mut forged = authentic.clone();
    let inflated = u64_at(&forged, 220) + 1;
    forged[220..228].copy_from_slice(&inflated.to_le_bytes());
    refresh_outer_hash(&mut forged);
    write_raw(file.path(), 0, &forged);

    // The untouched backup superblock still opens the store, and the forged
    // high-water mark is ignored.
    let (mut store, report) =
        Store::open_encrypted_with_key(file.path(), TEST_KEY).expect("backup must open");
    assert_eq!(report.generation, 2);
    assert_eq!(store.read_blocks(0, 1).expect("read"), payload);
    assert_eq!(store.nonce_high_water(), NONCE_BATCH);
    // The next reservation rewrites signed superblocks over the forged copy.
    store
        .write_blocks(1, &block(0x55), Durability::Journal)
        .expect("write");
    drop(store);
    assert_eq!(
        read_superblock(file.path(), 0),
        read_superblock(file.path(), 1)
    );
    assert_eq!(read_u64(file.path(), 220), 2 * NONCE_BATCH);

    // With both superblocks forged, opening must fail authentication.
    for index in [0u64, 1] {
        let mut forged = read_superblock(file.path(), index);
        let inflated = u64_at(&forged, 220) + 7;
        forged[220..228].copy_from_slice(&inflated.to_le_bytes());
        refresh_outer_hash(&mut forged);
        write_raw(file.path(), index * 4096, &forged);
    }
    let error = Store::open_encrypted_with_key(file.path(), TEST_KEY)
        .expect_err("forged superblocks must fail");
    assert!(matches!(
        error,
        StoreError::Corrupt("superblock authentication failed")
    ));
}

#[test]
fn encrypted_checkpoints_are_authenticated_and_hide_mapping() {
    let file = TestFile::new("enc-checkpoint-auth");
    let (mut store, _) = Store::create_encrypted_with_key(file.path(), &config(8), TEST_KEY)
        .expect("create encrypted");
    store
        .write_blocks(0, &marker_block(), Durability::Data)
        .expect("write");
    drop(store);

    let slot_a = read_exact(file.path(), CHECKPOINT_A_OFFSET, ENC_CHECKPOINT_HEADER);
    let slot_b = read_exact(file.path(), CHECKPOINT_B_OFFSET, ENC_CHECKPOINT_HEADER);
    assert_eq!(&slot_a[0..8], b"HDB1CPK\0");
    assert_eq!(u16_at(&slot_a, 8), 2);
    assert_eq!(u64_at(&slot_a, 16), 1, "generation 1 in slot A");
    assert_eq!(u64_at(&slot_a, 72), 1, "seed checkpoint sequence");

    assert_eq!(&slot_b[0..8], b"HDB1CPK\0");
    assert_eq!(u16_at(&slot_b, 8), 2, "encrypted checkpoint version");
    assert_eq!(u16_at(&slot_b, 10), 128, "checkpoint header size");
    assert_eq!(u64_at(&slot_b, 16), 2, "generation");
    assert_eq!(u64_at(&slot_b, 24), 1, "last txn");
    assert_eq!(&slot_b[32..48], b"hyperdrive-tests");
    assert_eq!(u64_at(&slot_b, 48), 8, "capacity blocks");
    assert_eq!(u64_at(&slot_b, 56), 1, "key epoch");
    assert_eq!(u64_at(&slot_b, 64), 40, "runs prefix + one run");
    assert_eq!(u64_at(&slot_b, 72), 5, "checkpoint sequence");
    assert_eq!(u64_at(&slot_b, 80), 56, "ciphertext + tag");
    let checkpoint = read_exact(file.path(), CHECKPOINT_B_OFFSET, 128 + 56);
    assert!(!contains(&checkpoint, SECRET_MARKER));

    // The plaintext run list (count=1, body_len=24, lba=0, physical=0, count=1)
    // must not appear anywhere in the checkpoint slot bytes.
    let mut plaintext_body = vec![0u8; 40];
    plaintext_body[0..8].copy_from_slice(&1u64.to_le_bytes());
    plaintext_body[8..16].copy_from_slice(&24u64.to_le_bytes());
    plaintext_body[32..36].copy_from_slice(&1u32.to_le_bytes());
    assert!(!contains(
        &checkpoint[ENC_CHECKPOINT_HEADER..],
        &plaintext_body
    ));

    // Flipping a byte in the checkpoint ciphertext breaks authentication.
    let mut tampered = checkpoint.clone();
    tampered[ENC_CHECKPOINT_HEADER + 10] ^= 0x01;
    write_raw(file.path(), CHECKPOINT_B_OFFSET, &tampered);
    let error =
        Store::open_encrypted_with_key(file.path(), TEST_KEY).expect_err("tampered checkpoint");
    assert!(matches!(error, StoreError::Corrupt(_)));
}

#[test]
fn encrypted_checkpoint_header_tamper_and_relocation_are_rejected() {
    // Header metadata tamper (generation field) must fail authentication.
    let file = TestFile::new("enc-checkpoint-header-tamper");
    let (mut store, _) = Store::create_encrypted_with_key(file.path(), &config(8), TEST_KEY)
        .expect("create encrypted");
    store
        .write_blocks(0, &block(0x31), Durability::Data)
        .expect("write");
    drop(store);
    let mut header = read_exact(file.path(), CHECKPOINT_B_OFFSET, ENC_CHECKPOINT_HEADER);
    header[16] ^= 0x01;
    write_raw(file.path(), CHECKPOINT_B_OFFSET, &header);
    let error = Store::open_encrypted_with_key(file.path(), TEST_KEY).expect_err("header tamper");
    assert!(matches!(error, StoreError::Corrupt(_)));

    // Copying the older authentic checkpoint over the active slot must be
    // rejected because the superblock commits to the newer checkpoint image.
    let file = TestFile::new("enc-checkpoint-relocated");
    let (mut store, _) = Store::create_encrypted_with_key(file.path(), &config(8), TEST_KEY)
        .expect("create encrypted");
    store
        .write_blocks(0, &block(0x32), Durability::Data)
        .expect("write");
    drop(store);
    let old_header = read_exact(file.path(), CHECKPOINT_A_OFFSET, ENC_CHECKPOINT_HEADER);
    let old_total = 128 + u64_at(&old_header, 80) as usize;
    assert_eq!(old_total, 160);
    let old_checkpoint = read_exact(file.path(), CHECKPOINT_A_OFFSET, old_total);
    write_raw(file.path(), CHECKPOINT_B_OFFSET, &old_checkpoint);
    let error = Store::open_encrypted_with_key(file.path(), TEST_KEY)
        .expect_err("old checkpoint relocation");
    assert!(matches!(error, StoreError::Corrupt(_)));
}

#[test]
fn forged_checkpoint_header_cannot_raise_recovered_high_water() {
    let file = TestFile::new("enc-forged-checkpoint-header");
    let (mut store, _) = Store::create_encrypted_with_key(file.path(), &config(8), TEST_KEY)
        .expect("create encrypted");
    let first = block(0x51);
    store
        .write_blocks(0, &first, Durability::Data)
        .expect("write");
    drop(store);

    // Forge a structurally valid v2 checkpoint header in the inactive slot
    // with a maximal sequence number and an undecryptable body.
    let mut forged = vec![0u8; 184];
    forged[0..8].copy_from_slice(b"HDB1CPK\0");
    forged[8..10].copy_from_slice(&2u16.to_le_bytes());
    forged[10..12].copy_from_slice(&128u16.to_le_bytes());
    forged[16..24].copy_from_slice(&77u64.to_le_bytes());
    forged[32..48].copy_from_slice(b"hyperdrive-tests");
    forged[48..56].copy_from_slice(&8u64.to_le_bytes());
    forged[56..64].copy_from_slice(&1u64.to_le_bytes());
    forged[64..72].copy_from_slice(&40u64.to_le_bytes());
    forged[72..80].copy_from_slice(&u64::MAX.to_le_bytes());
    forged[80..88].copy_from_slice(&56u64.to_le_bytes());
    write_raw(file.path(), CHECKPOINT_A_OFFSET, &forged);

    let (mut store, report) = Store::open_encrypted_with_key(file.path(), TEST_KEY)
        .expect("open ignores forged checkpoint slot");
    assert_eq!(report.generation, 2);
    assert_eq!(
        store.nonce_high_water(),
        NONCE_BATCH,
        "unauthenticated checkpoint header must not raise the high-water mark"
    );
    assert_eq!(store.read_blocks(0, 1).expect("read"), first);

    // Writes continue from the genuine watermark and overwrite the forgery.
    let second = block(0x52);
    store
        .write_blocks(1, &second, Durability::Journal)
        .expect("write after forgery");
    assert_eq!(
        store.read_blocks(0, 2).expect("read overlay"),
        [first.clone(), second.clone()].concat()
    );
    drop(store);
    assert_eq!(journal_sequences(file.path(), 0), (65_537, 65_538));

    // Recovery replays the transaction, and flushing replaces the forged slot.
    let (mut store, report) =
        Store::open_encrypted_with_key(file.path(), TEST_KEY).expect("recover");
    assert_eq!(report.recovered_transactions, 1);
    store.flush().expect("flush");
    assert_eq!(store.generation(), 3);
    drop(store);
    assert_eq!(
        &read_exact(file.path(), CHECKPOINT_A_OFFSET, 8),
        b"HDB1CPK\0"
    );
    assert_eq!(read_u64(file.path(), CHECKPOINT_A_OFFSET + 16), 3);
    let (store, report) =
        Store::open_encrypted_with_key(file.path(), TEST_KEY).expect("final reopen");
    assert_eq!(report.recovered_transactions, 0);
    assert_eq!(
        store.read_blocks(0, 2).expect("read both"),
        [first, second].concat()
    );
}

#[test]
fn encrypted_nonce_sequences_are_monotonic_across_reopens_crashes_and_checkpoints() {
    let file = TestFile::new("enc-nonce-monotonic");
    let (store, _) = Store::create_encrypted_with_key(file.path(), &config(8), TEST_KEY)
        .expect("create encrypted");
    drop(store);
    assert_eq!(read_u64(file.path(), 220), NONCE_BATCH);

    let first = block(0x61);
    let (mut store, _) = Store::open_encrypted_with_key(file.path(), TEST_KEY).expect("reopen");
    assert_eq!(store.nonce_high_water(), NONCE_BATCH);
    store
        .write_blocks(0, &first, Durability::Journal)
        .expect("journal write");
    drop(store); // crash without checkpoint

    let (data_a, commit_a) = journal_sequences(file.path(), 0);
    assert_eq!((data_a, commit_a), (65_537, 65_538));
    // The reservation covering these sequences was persisted (to both
    // superblocks) before any ciphertext used it.
    assert_eq!(
        u64_at(&read_superblock(file.path(), 0), 220),
        2 * NONCE_BATCH
    );
    assert_eq!(
        u64_at(&read_superblock(file.path(), 1), 220),
        2 * NONCE_BATCH
    );

    let (mut store, report) =
        Store::open_encrypted_with_key(file.path(), TEST_KEY).expect("recover after crash");
    assert_eq!(report.recovered_transactions, 1);
    assert_eq!(store.nonce_high_water(), 2 * NONCE_BATCH);
    assert_eq!(store.read_blocks(0, 1).expect("replayed"), first);

    let second = block(0x62);
    store
        .write_blocks(1, &second, Durability::Journal)
        .expect("second write");
    drop(store);

    let (data_b, commit_b) = journal_sequences(file.path(), 1);
    assert_eq!((data_b, commit_b), (131_073, 131_074));
    assert_eq!(read_u64(file.path(), 220), 3 * NONCE_BATCH);

    let (mut store, report) =
        Store::open_encrypted_with_key(file.path(), TEST_KEY).expect("recover two txns");
    assert_eq!(report.recovered_transactions, 2);
    assert_eq!(store.nonce_high_water(), 3 * NONCE_BATCH);
    store.flush().expect("checkpoint");
    assert_eq!(store.generation(), 2);
    drop(store);

    // The checkpoint consumes the final sequence of its generation, after the
    // re-encrypted data slots, and persists a fresh reservation batch beyond
    // the recovered high-water mark before using it.
    assert_eq!(read_u64(file.path(), CHECKPOINT_B_OFFSET + 72), 196_611);
    let slot0 = read_exact(file.path(), TEST_DATA_OFFSET, ENC_DATA_SLOT_SIZE);
    let slot1 = read_exact(
        file.path(),
        TEST_DATA_OFFSET + ENC_DATA_SLOT_SIZE as u64,
        ENC_DATA_SLOT_SIZE,
    );
    assert_eq!(u64_at(&slot0, 0), 196_609);
    assert_eq!(u64_at(&slot1, 0), 196_610);
    assert_eq!(read_u64(file.path(), 220), 4 * NONCE_BATCH);

    let (mut store, _) =
        Store::open_encrypted_with_key(file.path(), TEST_KEY).expect("reopen after flush");
    assert_eq!(store.nonce_high_water(), 4 * NONCE_BATCH);
    assert_eq!(
        store.read_blocks(0, 2).expect("read both"),
        [first, second].concat()
    );
    let third = block(0x63);
    store
        .write_blocks(2, &third, Durability::Journal)
        .expect("third write");
    drop(store);
    let (data_c, commit_c) = journal_sequences(file.path(), 0);
    assert_eq!((data_c, commit_c), (262_145, 262_146));
    assert_eq!(read_u64(file.path(), 220), 5 * NONCE_BATCH);

    let allocated = [
        1, data_a, commit_a, data_b, commit_b, 196_609, 196_610, 196_611, data_c, commit_c,
    ];
    assert!(allocated.windows(2).all(|pair| pair[0] < pair[1]));
}

#[test]
fn encrypted_rollback_recovery_advances_watermark_from_journal_and_checkpoint_slots() {
    // Journal rollback: superblocks are rolled back while newer encrypted
    // journal records remain; replay must advance the watermark past them.
    let file = TestFile::new("enc-rollback-journal");
    let (store, _) = Store::create_encrypted_with_key(file.path(), &config(8), TEST_KEY)
        .expect("create encrypted");
    drop(store);
    let initial = read_superblock(file.path(), 0);
    assert_eq!(u64_at(&initial, 220), NONCE_BATCH);

    let first = block(0x71);
    let (mut store, _) = Store::open_encrypted_with_key(file.path(), TEST_KEY).expect("reopen");
    store
        .write_blocks(0, &first, Durability::Journal)
        .expect("journal write");
    drop(store);
    let (data_a, commit_a) = journal_sequences(file.path(), 0);
    assert_eq!((data_a, commit_a), (65_537, 65_538));

    write_raw(file.path(), 0, &initial);
    write_raw(file.path(), 4096, &initial);
    let (mut store, report) = Store::open_encrypted_with_key(file.path(), TEST_KEY)
        .expect("open after superblock rollback");
    assert_eq!(report.generation, 1);
    assert_eq!(report.recovered_transactions, 1);
    assert_eq!(
        store.nonce_high_water(),
        65_538,
        "watermark must include replayed journal sequences"
    );
    assert_eq!(store.read_blocks(0, 1).expect("replayed"), first);

    let second = block(0x72);
    store
        .write_blocks(1, &second, Durability::Journal)
        .expect("write after rollback");
    assert_eq!(
        store.read_blocks(0, 2).expect("read both"),
        [first, second].concat()
    );
    drop(store);
    let (data_b, commit_b) = journal_sequences(file.path(), 1);
    assert_eq!((data_b, commit_b), (65_539, 65_540));
    assert_eq!(read_u64(file.path(), 220), 2 * NONCE_BATCH);

    // Checkpoint-slot rollback: restore a generation-2 superblock pair while
    // the generation-3 checkpoint remains in the other slot. The authenticated
    // slot must raise the watermark above every sequence it consumed.
    let file = TestFile::new("enc-rollback-checkpoint-slot");
    let (store, _) = Store::create_encrypted_with_key(file.path(), &config(8), TEST_KEY)
        .expect("create encrypted");
    drop(store);
    let zero = block(0x73);
    let (mut store, _) =
        Store::open_encrypted_with_key(file.path(), TEST_KEY).expect("reopen before gen2");
    store
        .write_blocks(0, &zero, Durability::Data)
        .expect("gen2 write");
    assert_eq!(store.generation(), 2);
    drop(store);
    let gen2_a = read_superblock(file.path(), 0);
    let gen2_b = read_superblock(file.path(), 1);
    assert_eq!(gen2_a, gen2_b);
    assert_eq!(u64_at(&gen2_a, 220), 2 * NONCE_BATCH);
    assert_eq!(read_u64(file.path(), CHECKPOINT_B_OFFSET + 72), 65_540);

    let one = block(0x74);
    let (mut store, _) = Store::open_encrypted_with_key(file.path(), TEST_KEY).expect("reopen");
    store
        .write_blocks(1, &one, Durability::Data)
        .expect("gen3 write");
    assert_eq!(store.generation(), 3);
    drop(store);
    assert_eq!(read_u64(file.path(), CHECKPOINT_A_OFFSET + 72), 131_076);

    // Restore generation-2 superblocks (slot B) and the empty generation-2
    // journal region, leaving the generation-3 checkpoint (slot A, sequence
    // 131076) in place.
    write_raw(
        file.path(),
        8192,
        &vec![0u8; ENC_ONE_BLOCK_DATA_RECORD + ENC_COMMIT_RECORD],
    );
    write_raw(file.path(), 0, &gen2_a);
    write_raw(file.path(), 4096, &gen2_b);
    let (mut store, report) = Store::open_encrypted_with_key(file.path(), TEST_KEY)
        .expect("open after checkpoint-slot rollback");
    assert_eq!(report.generation, 2);
    assert_eq!(report.recovered_transactions, 0);
    assert_eq!(store.nonce_high_water(), 131_076);
    assert_eq!(store.read_blocks(0, 1).expect("gen2 block"), zero);
    assert_eq!(
        store.read_blocks(1, 1).expect("unmapped after rollback"),
        vec![0u8; BLOCK_SIZE]
    );

    let replacement = block(0x75);
    store
        .write_blocks(1, &replacement, Durability::Journal)
        .expect("write after slot rollback");
    assert_eq!(
        store.read_blocks(0, 2).expect("read both"),
        [zero, replacement].concat()
    );
    drop(store);
    let (data_c, commit_c) = journal_sequences(file.path(), 0);
    assert_eq!((data_c, commit_c), (131_077, 131_078));
    assert_eq!(read_u64(file.path(), 220), 3 * NONCE_BATCH);
}

// ---- External rollback anchor and rekey tests ----

fn assert_no_rekey_temp_files(store_path: &Path) {
    let file_name = store_path
        .file_name()
        .expect("store file name")
        .to_string_lossy()
        .into_owned();
    let directory = store_path.parent().expect("store parent");
    let prefix = format!(".{file_name}.rekey-");
    for entry in fs::read_dir(directory).expect("read temp directory") {
        let entry = entry.expect("directory entry");
        let name = entry.file_name().to_string_lossy().into_owned();
        assert!(
            !name.starts_with(&prefix),
            "leftover rekey temp file: {name}"
        );
    }
}

#[test]
fn anchored_plaintext_store_advances_anchor_and_detects_rollback() {
    let file = TestFile::new("anchor-plain");
    let anchor_file = TestFile::new("anchor-plain-state");
    let config = config(8);
    let anchor = || AnchorFile::new(anchor_file.path());

    let (mut store, report) = Store::create_with_anchor(file.path(), &config, Box::new(anchor()))
        .expect("anchored create");
    assert_eq!(report.generation, 1);
    assert_eq!(
        anchor().load().expect("load anchor"),
        Some(AnchorRecord {
            disk_uuid: config.disk_uuid,
            generation: 1,
            last_txn: 0,
            nonce_high_water: 0,
        })
    );

    let first = block(0x21);
    store
        .write_blocks(0, &first, Durability::Journal)
        .expect("write first");
    let record = anchor()
        .load()
        .expect("load anchor")
        .expect("anchor present");
    assert_eq!(
        (record.generation, record.last_txn, record.nonce_high_water),
        (1, 1, 0)
    );
    store.flush().expect("checkpoint");
    assert_eq!(store.generation(), 2);
    let record = anchor()
        .load()
        .expect("load anchor")
        .expect("anchor present");
    assert_eq!(
        (record.generation, record.last_txn, record.nonce_high_water),
        (2, 1, 0)
    );
    drop(store);

    let snapshot = fs::read(file.path()).expect("snapshot generation 2");
    let (mut store, report) =
        Store::open_with_anchor(file.path(), Box::new(anchor())).expect("anchored reopen");
    assert_eq!(report.recovered_transactions, 0);
    assert_eq!(store.read_blocks(0, 1).expect("read first"), first);
    let second = block(0x22);
    store
        .write_blocks(1, &second, Durability::Data)
        .expect("write second with checkpoint");
    assert_eq!(store.generation(), 3);
    let record = anchor()
        .load()
        .expect("load anchor")
        .expect("anchor present");
    assert_eq!(
        (record.generation, record.last_txn, record.nonce_high_water),
        (3, 2, 0)
    );
    let third = block(0x23);
    store
        .write_blocks(2, &third, Durability::Journal)
        .expect("dirty journal write");
    assert_eq!(
        anchor()
            .load()
            .expect("load anchor")
            .expect("anchor present")
            .last_txn,
        3
    );
    drop(store);

    // Replace the entire image with the older coherent generation-2 snapshot.
    fs::write(file.path(), &snapshot).expect("restore old snapshot");
    let error = Store::open_with_anchor(file.path(), Box::new(anchor()))
        .expect_err("whole-file rollback must be rejected");
    assert!(matches!(error, StoreError::RollbackDetected));
    let record = anchor()
        .load()
        .expect("load anchor")
        .expect("anchor present");
    assert_eq!((record.generation, record.last_txn), (3, 3));

    // The same snapshot still opens without an anchor, proving the detection is
    // driven by the external monotonic record rather than internal checks.
    let (store, _) = Store::open(file.path()).expect("unanchored open of old snapshot");
    assert_eq!(store.generation(), 2);
    assert_eq!(store.read_blocks(0, 1).expect("read first"), first);
    assert_eq!(
        store.read_blocks(1, 1).expect("read second"),
        vec![0u8; BLOCK_SIZE]
    );
}

#[test]
fn anchored_encrypted_store_tracks_high_water_and_detects_rollback() {
    let file = TestFile::new("anchor-enc");
    let anchor_file = TestFile::new("anchor-enc-state");
    let config = config(8);
    let anchor = || AnchorFile::new(anchor_file.path());

    let (mut store, _) = Store::create_encrypted_with_anchor(
        file.path(),
        &config,
        "anchor password",
        Box::new(anchor()),
    )
    .expect("anchored encrypted create");
    let initial = anchor()
        .load()
        .expect("load anchor")
        .expect("anchor present");
    assert_eq!(initial.disk_uuid, config.disk_uuid);
    assert_eq!(initial.generation, 1);
    assert_eq!(initial.last_txn, 0);
    assert_eq!(initial.nonce_high_water, store.nonce_high_water());
    assert_eq!(initial.nonce_high_water, NONCE_BATCH);

    let first = marker_block();
    store
        .write_blocks(0, &first, Durability::Journal)
        .expect("write first");
    let record = anchor()
        .load()
        .expect("load anchor")
        .expect("anchor present");
    assert_eq!(record.last_txn, 1);
    assert_eq!(record.nonce_high_water, store.nonce_high_water());
    drop(store);

    let snapshot = fs::read(file.path()).expect("snapshot generation 1");
    let (mut store, report) =
        Store::open_encrypted_with_anchor(file.path(), "anchor password", Box::new(anchor()))
            .expect("anchored encrypted reopen");
    assert_eq!(report.recovered_transactions, 1);
    assert_eq!(
        anchor()
            .load()
            .expect("load anchor")
            .expect("anchor present")
            .last_txn,
        1
    );
    let second = block(0x42);
    store
        .write_blocks(1, &second, Durability::Data)
        .expect("write second with checkpoint");
    assert_eq!(store.generation(), 2);
    let record = anchor()
        .load()
        .expect("load anchor")
        .expect("anchor present");
    assert_eq!(record.generation, 2);
    assert_eq!(record.last_txn, 2);
    assert_eq!(record.nonce_high_water, store.nonce_high_water());
    drop(store);

    fs::write(file.path(), &snapshot).expect("restore old encrypted snapshot");
    let error =
        Store::open_encrypted_with_anchor(file.path(), "anchor password", Box::new(anchor()))
            .expect_err("encrypted rollback must be rejected");
    assert!(matches!(error, StoreError::RollbackDetected));
}

#[test]
fn anchored_open_rejects_missing_or_foreign_anchor_and_updates_stale_anchor_forward() {
    let file = TestFile::new("anchor-mismatch");
    let config = config(8);
    let (store, _) = Store::create(file.path(), &config).expect("create plaintext");
    drop(store);

    let missing_anchor = TestFile::new("anchor-mismatch-missing");
    let error = Store::open_with_anchor(
        file.path(),
        Box::new(AnchorFile::new(missing_anchor.path())),
    )
    .expect_err("missing anchor");
    assert!(matches!(error, StoreError::AnchorMismatch));
    assert!(!missing_anchor.path().exists());

    let existing_anchor = TestFile::new("anchor-mismatch-existing");
    let existing = AnchorFile::new(existing_anchor.path());
    existing
        .store(&AnchorRecord {
            disk_uuid: *b"foreign-uuid-123",
            generation: 1,
            last_txn: 0,
            nonce_high_water: 0,
        })
        .expect("seed anchor");
    let new_store = TestFile::new("anchor-mismatch-new");
    let error = Store::create_with_anchor(
        new_store.path(),
        &config,
        Box::new(AnchorFile::new(existing_anchor.path())),
    )
    .expect_err("existing anchor blocks creation");
    assert!(matches!(error, StoreError::AnchorMismatch));
    assert!(!new_store.path().exists());

    let error = Store::open_with_anchor(file.path(), Box::new(existing))
        .expect_err("foreign disk UUID anchor");
    assert!(matches!(error, StoreError::AnchorMismatch));

    let file2 = TestFile::new("anchor-stale");
    let anchor2 = TestFile::new("anchor-stale-state");
    let uuid = *b"hyperdrive-uuid!";
    let stale_config = StoreConfig {
        capacity_blocks: 8,
        journal_bytes: 256 * 1024,
        checkpoint_bytes: 64 * 1024,
        disk_uuid: uuid,
    };
    let (mut store, _) = Store::create_with_anchor(
        file2.path(),
        &stale_config,
        Box::new(AnchorFile::new(anchor2.path())),
    )
    .expect("anchored create");
    store
        .write_blocks(0, &block(9), Durability::Data)
        .expect("write with checkpoint");
    assert_eq!(store.generation(), 2);
    drop(store);

    // Simulate a stale/crashed anchor write that left an older record behind.
    AnchorFile::new(anchor2.path())
        .store(&AnchorRecord {
            disk_uuid: uuid,
            generation: 1,
            last_txn: 0,
            nonce_high_water: 0,
        })
        .expect("write stale anchor");
    let (store, report) =
        Store::open_with_anchor(file2.path(), Box::new(AnchorFile::new(anchor2.path())))
            .expect("stale anchor advances forward");
    assert_eq!(report.generation, 2);
    assert_eq!(store.last_committed_sequence(), 1);
    let updated = AnchorFile::new(anchor2.path())
        .load()
        .expect("load anchor")
        .expect("anchor present");
    assert_eq!(updated.disk_uuid, uuid);
    assert_eq!(updated.generation, 2);
    assert_eq!(updated.last_txn, 1);
    assert_eq!(updated.nonce_high_water, 0);
}

#[test]
fn rekey_with_key_rotates_epoch_rewrites_dirty_overlay_and_rejects_old_key() {
    let file = TestFile::new("rekey-key");
    let old_key = [0x11u8; 32];
    let new_key = [0x22u8; 32];
    let (mut store, _) =
        Store::create_encrypted_with_key(file.path(), &config(8), old_key).expect("create");
    let first = marker_block();
    let second = block(0x32);
    store
        .write_blocks(0, &first, Durability::Data)
        .expect("checkpointed write");
    assert_eq!(store.generation(), 2);
    drop(store);
    assert!(!contains(
        &fs::read(file.path()).expect("read ciphertext"),
        SECRET_MARKER
    ));

    let (mut store, _) =
        Store::open_encrypted_with_key(file.path(), old_key).expect("reopen before rekey");
    store
        .write_blocks(1, &second, Durability::Journal)
        .expect("dirty overlay write");
    assert!(store.journal_bytes_used() > 0);

    let error = store
        .rekey_with_key([0x33u8; 16])
        .expect_err("short key rejected");
    assert!(matches!(error, StoreError::Encryption(_)));
    assert_eq!(store.key_epoch(), Some(1));

    store.rekey_with_key(new_key).expect("rekey with key");
    assert_eq!(store.key_epoch(), Some(2));
    assert_eq!(store.store_format_version(), ENCRYPTED_STORE_FORMAT_VERSION);
    assert_eq!(store.generation(), 3);
    assert_eq!(store.last_committed_sequence(), 2);
    assert_eq!(store.nonce_high_water(), 3 * NONCE_BATCH);
    assert_eq!(
        store.read_blocks(0, 2).expect("read rewritten blocks"),
        [first.clone(), second.clone()].concat()
    );
    drop(store);
    assert_no_rekey_temp_files(file.path());
    let ciphertext = fs::read(file.path()).expect("read rekeyed ciphertext");
    assert!(!contains(&ciphertext, SECRET_MARKER));

    assert!(matches!(
        Store::open_encrypted_with_key(file.path(), old_key),
        Err(StoreError::WrongKey)
    ));
    let (mut store, report) =
        Store::open_encrypted_with_key(file.path(), new_key).expect("open with new key");
    assert_eq!(report.generation, 3);
    assert_eq!(report.recovered_transactions, 0);
    assert_eq!(store.key_epoch(), Some(2));
    assert_eq!(
        store.read_blocks(0, 2).expect("read both"),
        [first, second].concat()
    );
    let third = block(0x33);
    store
        .write_blocks(2, &third, Durability::Data)
        .expect("write after rekey");
    assert_eq!(store.generation(), 4);
    assert_eq!(
        store.read_blocks(0, 3).expect("read all"),
        [marker_block(), block(0x32), third].concat()
    );
}

#[test]
fn rekey_with_password_rotates_credentials_preserves_trims_and_updates_anchor() {
    let file = TestFile::new("rekey-password");
    let anchor_file = TestFile::new("rekey-password-anchor");
    let anchor = || AnchorFile::new(anchor_file.path());
    let (mut store, _) = Store::create_encrypted_with_anchor(
        file.path(),
        &config(8),
        "old password",
        Box::new(anchor()),
    )
    .expect("anchored create");
    let blocks = [block(0x41), block(0x42), block(0x43), block(0x44)];
    store
        .write_blocks(0, &blocks.concat(), Durability::Data)
        .expect("checkpointed write");
    let overwrite = block(0x45);
    store
        .write_blocks(1, &overwrite, Durability::Journal)
        .expect("overlay overwrite");
    store.trim_blocks(2, 1).expect("trim");
    let overlay_only = block(0x46);
    store
        .write_blocks(5, &overlay_only, Durability::Journal)
        .expect("overlay-only write");
    let old_anchor = anchor()
        .load()
        .expect("load anchor")
        .expect("anchor present");
    assert_eq!(old_anchor.generation, 2);
    assert_eq!(old_anchor.last_txn, 4);

    store
        .rekey_with_password("new password")
        .expect("rekey with password");
    assert_eq!(store.key_epoch(), Some(2));
    assert_eq!(store.generation(), 3);
    assert_eq!(store.last_committed_sequence(), 4);
    assert_eq!(store.read_blocks(0, 1).expect("first"), blocks[0]);
    assert_eq!(store.read_blocks(1, 1).expect("overwrite"), overwrite);
    assert_eq!(
        store.read_blocks(2, 1).expect("trimmed"),
        vec![0u8; BLOCK_SIZE]
    );
    assert_eq!(store.read_blocks(3, 1).expect("third"), blocks[3]);
    assert_eq!(store.read_blocks(5, 1).expect("overlay-only"), overlay_only);
    let new_anchor = anchor()
        .load()
        .expect("load anchor")
        .expect("anchor present");
    assert_eq!(new_anchor.disk_uuid, config(8).disk_uuid);
    assert_eq!(new_anchor.generation, 3);
    assert_eq!(new_anchor.last_txn, 4);
    assert_eq!(new_anchor.nonce_high_water, store.nonce_high_water());
    drop(store);
    assert_no_rekey_temp_files(file.path());

    assert!(matches!(
        Store::open_encrypted(file.path(), "old password"),
        Err(StoreError::WrongKey)
    ));
    let (store, _) =
        Store::open_encrypted_with_anchor(file.path(), "new password", Box::new(anchor()))
            .expect("open with new password and anchor");
    assert_eq!(store.key_epoch(), Some(2));
    assert_eq!(store.read_blocks(0, 1).expect("first"), blocks[0]);
    assert_eq!(store.read_blocks(1, 1).expect("overwrite"), overwrite);
    assert_eq!(
        store.read_blocks(2, 1).expect("trimmed"),
        vec![0u8; BLOCK_SIZE]
    );
    assert_eq!(store.read_blocks(3, 1).expect("third"), blocks[3]);
    assert_eq!(store.read_blocks(5, 1).expect("overlay-only"), overlay_only);
}

#[test]
fn rekey_rejects_plaintext_and_invalid_keys_without_corrupting_store() {
    let file = TestFile::new("rekey-plain");
    let (mut store, _) = Store::create(file.path(), &config(8)).expect("create plaintext");
    let data = block(0x51);
    store
        .write_blocks(0, &data, Durability::Journal)
        .expect("plaintext write");
    assert!(matches!(
        store.rekey_with_key([0x11u8; 32]),
        Err(StoreError::NotEncrypted)
    ));
    assert!(matches!(
        store.rekey_with_password("new password"),
        Err(StoreError::NotEncrypted)
    ));
    assert_eq!(store.read_blocks(0, 1).expect("read"), data);
    drop(store);
    let (store, report) = Store::open(file.path()).expect("reopen plaintext");
    assert_eq!(report.recovered_transactions, 1);
    assert_eq!(store.read_blocks(0, 1).expect("read"), data);

    let enc_file = TestFile::new("rekey-invalid-key");
    let (mut encrypted, _) =
        Store::create_encrypted_with_key(enc_file.path(), &config(8), [0x44u8; 32])
            .expect("create encrypted");
    assert!(matches!(
        encrypted.rekey_with_key([0x55u8; 16]),
        Err(StoreError::Encryption(_))
    ));
    let payload = block(0x52);
    encrypted
        .write_blocks(0, &payload, Durability::Data)
        .expect("write after rejected rekey");
    assert_eq!(encrypted.read_blocks(0, 1).expect("read"), payload);
}
