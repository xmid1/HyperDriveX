use sha2::{Digest, Sha256};

use crate::error::StoreError;

pub(crate) const SUPERBLOCK_SIZE: usize = 4096;
pub(crate) const SUPERBLOCK_A_OFFSET: u64 = 0;
pub(crate) const SUPERBLOCK_B_OFFSET: u64 = 4096;
pub(crate) const JOURNAL_OFFSET: u64 = 8192;
pub(crate) const JOURNAL_HEADER_SIZE: usize = 64;
pub(crate) const CHECKPOINT_HEADER_SIZE: usize = 128;
pub(crate) const HASH_SIZE: usize = 32;
pub(crate) const RUN_SIZE: usize = 24;
/// Legacy plaintext store format version.
pub const FORMAT_VERSION: u16 = 1;
/// Authenticated-encryption store format version.
pub const ENCRYPTED_FORMAT_VERSION: u16 = 2;
pub const ENCRYPTION_SALT_LEN: usize = 32;
pub const ENCRYPTION_VERIFIER_LEN: usize = 32;

const SUPERBLOCK_MAGIC: &[u8; 4] = b"HDB1";
const CHECKPOINT_MAGIC: &[u8; 8] = b"HDB1CPK\0";
const JOURNAL_MAGIC: &[u8; 4] = b"HDJ1";
const SUPERBLOCK_HASH_OFFSET: usize = SUPERBLOCK_SIZE - HASH_SIZE;
const ENCRYPTION_HEADER_OFFSET: usize = 144;
const ENCRYPTION_SALT_OFFSET: usize = 156;
const ENCRYPTION_VERIFIER_OFFSET: usize = 188;
/// Persisted nonce high-water mark (u64 LE) in v2 superblocks.
pub(crate) const SUPERBLOCK_NONCE_HIGH_WATER_OFFSET: usize = 220;
/// Keyed superblock MAC (HMAC-SHA256) in v2 superblocks.
pub(crate) const SUPERBLOCK_MAC_OFFSET: usize = 228;
/// Number of leading superblock bytes covered by the keyed MAC. The MAC bytes
/// themselves and the trailing unkeyed checksum are excluded.
pub(crate) const SUPERBLOCK_MAC_COVERED_LEN: usize = SUPERBLOCK_MAC_OFFSET;
const SUPERBLOCK_RESERVED_START: usize = SUPERBLOCK_MAC_OFFSET + HASH_SIZE;
const JOURNAL_FLAG_ENCRYPTED: u8 = 0x01;
/// Encrypted checkpoint format version (v2 stores).
pub(crate) const ENCRYPTED_CHECKPOINT_VERSION: u16 = 2;
/// Plaintext length prefix of a v2 checkpoint body: `run_count: u64 ||
/// runs_bytes_len: u64`, followed by the run entries.
pub(crate) const CHECKPOINT_RUNS_PREFIX_LEN: usize = 16;
pub(crate) const CHECKPOINT_TAG_LEN: usize = 16;

/// Encryption metadata stored in a version-2 superblock.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct EncryptionHeader {
    pub algorithm: u16,
    pub key_epoch: u64,
    pub salt: [u8; ENCRYPTION_SALT_LEN],
    pub verifier: [u8; ENCRYPTION_VERIFIER_LEN],
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Superblock {
    pub version: u16,
    pub encryption: Option<EncryptionHeader>,
    pub generation: u64,
    pub last_txn: u64,
    pub checkpoint_slot: u8,
    pub block_size: u32,
    pub capacity_blocks: u64,
    pub journal_offset: u64,
    pub journal_bytes: u64,
    pub checkpoint_offsets: [u64; 2],
    pub checkpoint_bytes: u64,
    pub checkpoint_len: u32,
    pub checkpoint_hash: [u8; HASH_SIZE],
    pub disk_uuid: [u8; 16],
    pub data_offset: u64,
    /// Reserved nonce sequence high-water mark (v2 only, `0` for v1).
    pub nonce_high_water: u64,
    /// Keyed MAC over `encode()[..SUPERBLOCK_MAC_COVERED_LEN]` (v2 only).
    pub superblock_mac: [u8; HASH_SIZE],
}

impl Superblock {
    pub fn encode(&self) -> [u8; SUPERBLOCK_SIZE] {
        let mut bytes = [0u8; SUPERBLOCK_SIZE];
        bytes[0..4].copy_from_slice(SUPERBLOCK_MAGIC);
        put_u16(&mut bytes, 4, self.version);
        put_u16(&mut bytes, 6, SUPERBLOCK_SIZE as u16);
        put_u64(&mut bytes, 8, self.generation);
        put_u64(&mut bytes, 16, self.last_txn);
        bytes[24] = self.checkpoint_slot;
        put_u32(&mut bytes, 28, self.block_size);
        put_u64(&mut bytes, 32, self.capacity_blocks);
        put_u64(&mut bytes, 40, self.journal_offset);
        put_u64(&mut bytes, 48, self.journal_bytes);
        put_u64(&mut bytes, 56, self.checkpoint_offsets[0]);
        put_u64(&mut bytes, 64, self.checkpoint_offsets[1]);
        put_u64(&mut bytes, 72, self.checkpoint_bytes);
        put_u32(&mut bytes, 80, self.checkpoint_len);
        bytes[88..120].copy_from_slice(&self.checkpoint_hash);
        bytes[120..136].copy_from_slice(&self.disk_uuid);
        put_u64(&mut bytes, 136, self.data_offset);
        if let Some(encryption) = &self.encryption {
            put_u64(&mut bytes, ENCRYPTION_HEADER_OFFSET, encryption.key_epoch);
            put_u16(&mut bytes, 152, encryption.algorithm);
            bytes[ENCRYPTION_SALT_OFFSET..ENCRYPTION_SALT_OFFSET + ENCRYPTION_SALT_LEN]
                .copy_from_slice(&encryption.salt);
            bytes[ENCRYPTION_VERIFIER_OFFSET..ENCRYPTION_VERIFIER_OFFSET + ENCRYPTION_VERIFIER_LEN]
                .copy_from_slice(&encryption.verifier);
            put_u64(
                &mut bytes,
                SUPERBLOCK_NONCE_HIGH_WATER_OFFSET,
                self.nonce_high_water,
            );
            bytes[SUPERBLOCK_MAC_OFFSET..SUPERBLOCK_MAC_OFFSET + HASH_SIZE]
                .copy_from_slice(&self.superblock_mac);
        }
        let hash = hash(&bytes[..SUPERBLOCK_HASH_OFFSET]);
        bytes[SUPERBLOCK_HASH_OFFSET..].copy_from_slice(&hash);
        bytes
    }

    pub fn decode(bytes: &[u8; SUPERBLOCK_SIZE]) -> Result<Self, StoreError> {
        if bytes.get(0..4) != Some(SUPERBLOCK_MAGIC) {
            return Err(StoreError::Corrupt("superblock magic"));
        }
        let expected = hash(&bytes[..SUPERBLOCK_HASH_OFFSET]);
        if bytes[SUPERBLOCK_HASH_OFFSET..] != expected {
            return Err(StoreError::Corrupt("superblock checksum"));
        }
        let version = get_u16(bytes, 4).ok_or(StoreError::Corrupt("superblock version"))?;
        if version != FORMAT_VERSION && version != ENCRYPTED_FORMAT_VERSION {
            return Err(StoreError::UnsupportedVersion(version));
        }
        if get_u16(bytes, 6) != Some(SUPERBLOCK_SIZE as u16) {
            return Err(StoreError::InvalidGeometry("superblock size"));
        }
        if bytes.get(25).copied() != Some(0)
            || !all_zero(&bytes[26..28])
            || !all_zero(&bytes[84..88])
        {
            return Err(StoreError::Corrupt("superblock reserved bytes"));
        }
        let (encryption, nonce_high_water, superblock_mac) = if version == FORMAT_VERSION {
            if !all_zero(&bytes[ENCRYPTION_HEADER_OFFSET..SUPERBLOCK_HASH_OFFSET]) {
                return Err(StoreError::Corrupt("superblock reserved bytes"));
            }
            (None, 0u64, [0u8; HASH_SIZE])
        } else {
            if !all_zero(&bytes[154..156])
                || !all_zero(&bytes[SUPERBLOCK_RESERVED_START..SUPERBLOCK_HASH_OFFSET])
            {
                return Err(StoreError::Corrupt("superblock reserved bytes"));
            }
            let algorithm =
                get_u16(bytes, 152).ok_or(StoreError::Corrupt("encryption algorithm"))?;
            if algorithm != hyperdrive_encryption::ENCRYPTION_ALGORITHM_AES_256_GCM {
                return Err(StoreError::Encryption(
                    "unsupported store encryption algorithm",
                ));
            }
            let key_epoch =
                get_u64(bytes, ENCRYPTION_HEADER_OFFSET).ok_or(StoreError::Corrupt("key epoch"))?;
            if key_epoch == 0 {
                return Err(StoreError::Corrupt("zero key epoch"));
            }
            let mut salt = [0u8; ENCRYPTION_SALT_LEN];
            salt.copy_from_slice(
                bytes
                    .get(ENCRYPTION_SALT_OFFSET..ENCRYPTION_SALT_OFFSET + ENCRYPTION_SALT_LEN)
                    .ok_or(StoreError::Corrupt("encryption salt"))?,
            );
            if salt.iter().all(|byte| *byte == 0) {
                return Err(StoreError::Corrupt("zero encryption salt"));
            }
            let mut verifier = [0u8; ENCRYPTION_VERIFIER_LEN];
            verifier.copy_from_slice(
                bytes
                    .get(
                        ENCRYPTION_VERIFIER_OFFSET
                            ..ENCRYPTION_VERIFIER_OFFSET + ENCRYPTION_VERIFIER_LEN,
                    )
                    .ok_or(StoreError::Corrupt("key verifier"))?,
            );
            if verifier.iter().all(|byte| *byte == 0) {
                return Err(StoreError::Corrupt("zero key verifier"));
            }
            let nonce_high_water = get_u64(bytes, SUPERBLOCK_NONCE_HIGH_WATER_OFFSET)
                .ok_or(StoreError::Corrupt("nonce high-water mark"))?;
            if nonce_high_water == 0 {
                return Err(StoreError::Corrupt("zero nonce high-water mark"));
            }
            let mut superblock_mac = [0u8; HASH_SIZE];
            superblock_mac.copy_from_slice(
                bytes
                    .get(SUPERBLOCK_MAC_OFFSET..SUPERBLOCK_MAC_OFFSET + HASH_SIZE)
                    .ok_or(StoreError::Corrupt("superblock MAC"))?,
            );
            (
                Some(EncryptionHeader {
                    algorithm,
                    key_epoch,
                    salt,
                    verifier,
                }),
                nonce_high_water,
                superblock_mac,
            )
        };
        let checkpoint_slot = *bytes
            .get(24)
            .ok_or(StoreError::Corrupt("checkpoint slot"))?;
        if checkpoint_slot > 1 {
            return Err(StoreError::Corrupt("checkpoint slot"));
        }
        let generation = get_u64(bytes, 8).ok_or(StoreError::Corrupt("generation"))?;
        if generation == 0 {
            return Err(StoreError::Corrupt("zero generation"));
        }
        let block_size = get_u32(bytes, 28).ok_or(StoreError::Corrupt("block size"))?;
        if block_size != 4096 {
            return Err(StoreError::InvalidGeometry("block size"));
        }
        let capacity_blocks = get_u64(bytes, 32).ok_or(StoreError::Corrupt("capacity blocks"))?;
        if capacity_blocks == 0 {
            return Err(StoreError::InvalidGeometry("zero capacity"));
        }
        let journal_offset = get_u64(bytes, 40).ok_or(StoreError::Corrupt("journal offset"))?;
        let journal_bytes = get_u64(bytes, 48).ok_or(StoreError::Corrupt("journal size"))?;
        if journal_offset != JOURNAL_OFFSET
            || journal_bytes < 64 * 1024
            || journal_bytes % 4096 != 0
        {
            return Err(StoreError::InvalidGeometry("journal region"));
        }
        let checkpoint_offsets = [
            get_u64(bytes, 56).ok_or(StoreError::Corrupt("checkpoint A offset"))?,
            get_u64(bytes, 64).ok_or(StoreError::Corrupt("checkpoint B offset"))?,
        ];
        let checkpoint_bytes = get_u64(bytes, 72).ok_or(StoreError::Corrupt("checkpoint size"))?;
        if checkpoint_bytes < 4096 || checkpoint_bytes % 4096 != 0 {
            return Err(StoreError::InvalidGeometry("checkpoint region"));
        }
        let expected_checkpoint_a = align_up(
            journal_offset
                .checked_add(journal_bytes)
                .ok_or(StoreError::ArithmeticOverflow)?,
            4096,
        )?;
        let expected_checkpoint_b = expected_checkpoint_a
            .checked_add(checkpoint_bytes)
            .ok_or(StoreError::ArithmeticOverflow)?;
        if checkpoint_offsets != [expected_checkpoint_a, expected_checkpoint_b] {
            return Err(StoreError::InvalidGeometry("checkpoint offsets"));
        }
        let checkpoint_len = get_u32(bytes, 80).ok_or(StoreError::Corrupt("checkpoint length"))?;
        if checkpoint_len < (CHECKPOINT_HEADER_SIZE + HASH_SIZE) as u32
            || u64::from(checkpoint_len) > checkpoint_bytes
        {
            return Err(StoreError::Corrupt("checkpoint length"));
        }
        let mut checkpoint_hash = [0u8; HASH_SIZE];
        checkpoint_hash.copy_from_slice(
            bytes
                .get(88..120)
                .ok_or(StoreError::Corrupt("checkpoint hash"))?,
        );
        let mut disk_uuid = [0u8; 16];
        disk_uuid.copy_from_slice(
            bytes
                .get(120..136)
                .ok_or(StoreError::Corrupt("disk UUID"))?,
        );
        if disk_uuid.iter().all(|byte| *byte == 0) {
            return Err(StoreError::InvalidGeometry("zero disk UUID"));
        }
        let data_offset = get_u64(bytes, 136).ok_or(StoreError::Corrupt("data offset"))?;
        let expected_data_offset = align_up(
            expected_checkpoint_b
                .checked_add(checkpoint_bytes)
                .ok_or(StoreError::ArithmeticOverflow)?,
            4096,
        )?;
        if data_offset != expected_data_offset {
            return Err(StoreError::InvalidGeometry("data offset"));
        }
        Ok(Self {
            version,
            encryption,
            generation,
            last_txn: get_u64(bytes, 16).ok_or(StoreError::Corrupt("last transaction"))?,
            checkpoint_slot,
            block_size,
            capacity_blocks,
            journal_offset,
            journal_bytes,
            checkpoint_offsets,
            checkpoint_bytes,
            checkpoint_len,
            checkpoint_hash,
            disk_uuid,
            data_offset,
            nonce_high_water,
            superblock_mac,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Run {
    pub lba: u64,
    pub physical: u64,
    pub count: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Checkpoint {
    pub generation: u64,
    pub last_txn: u64,
    pub capacity_blocks: u64,
    pub disk_uuid: [u8; 16],
    pub runs: Vec<Run>,
}

impl Checkpoint {
    pub fn encode(&self) -> Result<Vec<u8>, StoreError> {
        let body_len = self
            .runs
            .len()
            .checked_mul(RUN_SIZE)
            .ok_or(StoreError::ArithmeticOverflow)?;
        let total_len = CHECKPOINT_HEADER_SIZE
            .checked_add(body_len)
            .and_then(|value| value.checked_add(HASH_SIZE))
            .ok_or(StoreError::ArithmeticOverflow)?;
        let mut bytes = vec![0u8; total_len];
        bytes[0..8].copy_from_slice(CHECKPOINT_MAGIC);
        put_u16(&mut bytes, 8, FORMAT_VERSION);
        put_u16(&mut bytes, 10, CHECKPOINT_HEADER_SIZE as u16);
        put_u64(&mut bytes, 16, self.generation);
        put_u64(&mut bytes, 24, self.last_txn);
        bytes[32..48].copy_from_slice(&self.disk_uuid);
        put_u64(&mut bytes, 48, self.capacity_blocks);
        put_u64(
            &mut bytes,
            56,
            u64::try_from(self.runs.len()).map_err(|_| StoreError::ArithmeticOverflow)?,
        );
        put_u64(
            &mut bytes,
            64,
            u64::try_from(body_len).map_err(|_| StoreError::ArithmeticOverflow)?,
        );
        for (index, run) in self.runs.iter().enumerate() {
            let offset = CHECKPOINT_HEADER_SIZE + index * RUN_SIZE;
            put_u64(&mut bytes, offset, run.lba);
            put_u64(&mut bytes, offset + 8, run.physical);
            put_u32(&mut bytes, offset + 16, run.count);
        }
        let hash_offset = total_len - HASH_SIZE;
        let hash = hash(&bytes[..hash_offset]);
        bytes[hash_offset..].copy_from_slice(&hash);
        Ok(bytes)
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, StoreError> {
        if bytes.len() < CHECKPOINT_HEADER_SIZE + HASH_SIZE {
            return Err(StoreError::Corrupt("short checkpoint"));
        }
        if bytes.get(0..8) != Some(CHECKPOINT_MAGIC) {
            return Err(StoreError::Corrupt("checkpoint magic"));
        }
        let hash_offset = bytes.len() - HASH_SIZE;
        let expected = hash(&bytes[..hash_offset]);
        if bytes[hash_offset..] != expected {
            return Err(StoreError::Corrupt("checkpoint checksum"));
        }
        let version = get_u16(bytes, 8).ok_or(StoreError::Corrupt("checkpoint version"))?;
        if version != FORMAT_VERSION {
            return Err(StoreError::UnsupportedVersion(version));
        }
        if get_u16(bytes, 10) != Some(CHECKPOINT_HEADER_SIZE as u16) {
            return Err(StoreError::Corrupt("checkpoint header size"));
        }
        if !all_zero(&bytes[12..16]) || !all_zero(&bytes[72..CHECKPOINT_HEADER_SIZE]) {
            return Err(StoreError::Corrupt("checkpoint reserved bytes"));
        }
        let generation = get_u64(bytes, 16).ok_or(StoreError::Corrupt("checkpoint generation"))?;
        let last_txn = get_u64(bytes, 24).ok_or(StoreError::Corrupt("checkpoint transaction"))?;
        let mut disk_uuid = [0u8; 16];
        disk_uuid.copy_from_slice(
            bytes
                .get(32..48)
                .ok_or(StoreError::Corrupt("checkpoint UUID"))?,
        );
        let capacity_blocks =
            get_u64(bytes, 48).ok_or(StoreError::Corrupt("checkpoint capacity"))?;
        let run_count = get_u64(bytes, 56).ok_or(StoreError::Corrupt("checkpoint runs"))?;
        let body_len = get_u64(bytes, 64).ok_or(StoreError::Corrupt("checkpoint body"))?;
        let expected_body_len = run_count
            .checked_mul(RUN_SIZE as u64)
            .ok_or(StoreError::ArithmeticOverflow)?;
        if body_len != expected_body_len {
            return Err(StoreError::Corrupt("checkpoint body length"));
        }
        if (CHECKPOINT_HEADER_SIZE as u64)
            .checked_add(body_len)
            .and_then(|value| value.checked_add(HASH_SIZE as u64))
            != Some(bytes.len() as u64)
        {
            return Err(StoreError::Corrupt("checkpoint size"));
        }
        let run_count = usize::try_from(run_count).map_err(|_| StoreError::Corrupt("run count"))?;
        let runs = decode_runs_entries(
            &bytes[CHECKPOINT_HEADER_SIZE..hash_offset],
            run_count,
            capacity_blocks,
        )?;
        Ok(Self {
            generation,
            last_txn,
            capacity_blocks,
            disk_uuid,
            runs,
        })
    }
}

/// Encodes the plaintext body of a v2 encrypted checkpoint:
/// `run_count: u64 || runs_bytes_len: u64 || runs[run_count]`.
pub(crate) fn encode_checkpoint_runs_block(runs: &[Run]) -> Result<Vec<u8>, StoreError> {
    let body_len = runs
        .len()
        .checked_mul(RUN_SIZE)
        .ok_or(StoreError::ArithmeticOverflow)?;
    let total_len = CHECKPOINT_RUNS_PREFIX_LEN
        .checked_add(body_len)
        .ok_or(StoreError::ArithmeticOverflow)?;
    let mut bytes = vec![0u8; total_len];
    put_u64(
        &mut bytes,
        0,
        u64::try_from(runs.len()).map_err(|_| StoreError::ArithmeticOverflow)?,
    );
    put_u64(
        &mut bytes,
        8,
        u64::try_from(body_len).map_err(|_| StoreError::ArithmeticOverflow)?,
    );
    for (index, run) in runs.iter().enumerate() {
        let offset = CHECKPOINT_RUNS_PREFIX_LEN + index * RUN_SIZE;
        put_u64(&mut bytes, offset, run.lba);
        put_u64(&mut bytes, offset + 8, run.physical);
        put_u32(&mut bytes, offset + 16, run.count);
    }
    Ok(bytes)
}

/// Decodes and validates the plaintext runs body of a v2 encrypted checkpoint.
pub(crate) fn decode_checkpoint_runs_block(
    bytes: &[u8],
    capacity_blocks: u64,
) -> Result<Vec<Run>, StoreError> {
    if bytes.len() < CHECKPOINT_RUNS_PREFIX_LEN {
        return Err(StoreError::Corrupt("checkpoint runs body"));
    }
    let run_count = get_u64(bytes, 0).ok_or(StoreError::Corrupt("checkpoint runs"))?;
    let body_len = get_u64(bytes, 8).ok_or(StoreError::Corrupt("checkpoint body"))?;
    let expected_body_len = run_count
        .checked_mul(RUN_SIZE as u64)
        .ok_or(StoreError::ArithmeticOverflow)?;
    if body_len != expected_body_len {
        return Err(StoreError::Corrupt("checkpoint body length"));
    }
    if (CHECKPOINT_RUNS_PREFIX_LEN as u64)
        .checked_add(body_len)
        .is_none_or(|total| total != bytes.len() as u64)
    {
        return Err(StoreError::Corrupt("checkpoint size"));
    }
    let run_count = usize::try_from(run_count).map_err(|_| StoreError::Corrupt("run count"))?;
    decode_runs_entries(
        &bytes[CHECKPOINT_RUNS_PREFIX_LEN..],
        run_count,
        capacity_blocks,
    )
}

fn decode_runs_entries(
    entries: &[u8],
    run_count: usize,
    capacity_blocks: u64,
) -> Result<Vec<Run>, StoreError> {
    let needed = run_count
        .checked_mul(RUN_SIZE)
        .ok_or(StoreError::Corrupt("run count"))?;
    if entries.len() != needed {
        return Err(StoreError::Corrupt("checkpoint size"));
    }
    let mut runs = Vec::with_capacity(run_count);
    for index in 0..run_count {
        let offset = index * RUN_SIZE;
        let lba = get_u64(entries, offset).ok_or(StoreError::Corrupt("run LBA"))?;
        let physical = get_u64(entries, offset + 8).ok_or(StoreError::Corrupt("run physical"))?;
        let count = get_u32(entries, offset + 16).ok_or(StoreError::Corrupt("run count"))?;
        if count == 0 {
            return Err(StoreError::Corrupt("zero-length run"));
        }
        if get_u32(entries, offset + 20) != Some(0) {
            return Err(StoreError::Corrupt("run reserved bytes"));
        }
        lba.checked_add(u64::from(count))
            .filter(|end| *end <= capacity_blocks)
            .ok_or(StoreError::Corrupt("run LBA range"))?;
        runs.push(Run {
            lba,
            physical,
            count,
        });
    }
    for pair in runs.windows(2) {
        if pair[0]
            .lba
            .checked_add(u64::from(pair[0].count))
            .is_none_or(|end| end > pair[1].lba)
        {
            return Err(StoreError::Corrupt("overlapping or unsorted runs"));
        }
    }
    Ok(runs)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RecordKind {
    Data,
    Commit,
}

impl RecordKind {
    fn as_u8(self) -> u8 {
        match self {
            Self::Data => 1,
            Self::Commit => 2,
        }
    }

    fn from_u8(value: u8) -> Option<Self> {
        match value {
            1 => Some(Self::Data),
            2 => Some(Self::Commit),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct RecordHeader {
    pub kind: RecordKind,
    pub encrypted: bool,
    pub generation: u64,
    pub txn_id: u64,
    pub payload_len: u32,
    pub checksum: [u8; HASH_SIZE],
}

/// Encodes one journal record. For encrypted stores `payload` is the
/// already-encrypted on-disk payload and `encrypted` sets header flag bit 0.
pub(crate) fn encode_record(
    kind: RecordKind,
    encrypted: bool,
    generation: u64,
    txn_id: u64,
    payload: &[u8],
) -> Result<Vec<u8>, StoreError> {
    let payload_len = u32::try_from(payload.len()).map_err(|_| StoreError::ArithmeticOverflow)?;
    let total_len = JOURNAL_HEADER_SIZE
        .checked_add(payload.len())
        .ok_or(StoreError::ArithmeticOverflow)?;
    let mut bytes = vec![0u8; total_len];
    bytes[0..4].copy_from_slice(JOURNAL_MAGIC);
    put_u16(&mut bytes, 4, FORMAT_VERSION);
    bytes[6] = kind.as_u8();
    bytes[7] = if encrypted { JOURNAL_FLAG_ENCRYPTED } else { 0 };
    put_u64(&mut bytes, 8, generation);
    put_u64(&mut bytes, 16, txn_id);
    put_u32(&mut bytes, 24, payload_len);
    let checksum = hash_record(&bytes[..32], payload);
    bytes[32..64].copy_from_slice(&checksum);
    bytes[JOURNAL_HEADER_SIZE..].copy_from_slice(payload);
    Ok(bytes)
}

pub(crate) fn decode_header(header: &[u8]) -> Result<RecordHeader, StoreError> {
    if header.len() != JOURNAL_HEADER_SIZE {
        return Err(StoreError::Corrupt("journal header size"));
    }
    if header.get(0..4) != Some(JOURNAL_MAGIC) {
        return Err(StoreError::Corrupt("journal magic"));
    }
    let version = get_u16(header, 4).ok_or(StoreError::Corrupt("journal version"))?;
    if version != FORMAT_VERSION {
        return Err(StoreError::UnsupportedVersion(version));
    }
    let kind = header
        .get(6)
        .copied()
        .and_then(RecordKind::from_u8)
        .ok_or(StoreError::Corrupt("journal record kind"))?;
    let flags = header
        .get(7)
        .copied()
        .ok_or(StoreError::Corrupt("journal flags"))?;
    if flags & !JOURNAL_FLAG_ENCRYPTED != 0 || get_u32(header, 28) != Some(0) {
        return Err(StoreError::Corrupt("journal reserved bytes"));
    }
    let mut checksum = [0u8; HASH_SIZE];
    checksum.copy_from_slice(
        header
            .get(32..64)
            .ok_or(StoreError::Corrupt("journal checksum"))?,
    );
    Ok(RecordHeader {
        kind,
        encrypted: flags & JOURNAL_FLAG_ENCRYPTED != 0,
        generation: get_u64(header, 8).ok_or(StoreError::Corrupt("journal generation"))?,
        txn_id: get_u64(header, 16).ok_or(StoreError::Corrupt("journal transaction"))?,
        payload_len: get_u32(header, 24).ok_or(StoreError::Corrupt("journal payload"))?,
        checksum,
    })
}

pub(crate) fn verify_record(header: &RecordHeader, payload: &[u8]) -> bool {
    if header.payload_len as usize != payload.len() {
        return false;
    }
    let mut prefix = [0u8; 32];
    prefix[0..4].copy_from_slice(JOURNAL_MAGIC);
    put_u16(&mut prefix, 4, FORMAT_VERSION);
    prefix[6] = header.kind.as_u8();
    prefix[7] = if header.encrypted {
        JOURNAL_FLAG_ENCRYPTED
    } else {
        0
    };
    put_u64(&mut prefix, 8, header.generation);
    put_u64(&mut prefix, 16, header.txn_id);
    put_u32(&mut prefix, 24, header.payload_len);
    hash_record(&prefix, payload) == header.checksum
}

fn hash_record(prefix: &[u8], payload: &[u8]) -> [u8; HASH_SIZE] {
    let mut hasher = Sha256::new();
    hasher.update(prefix);
    hasher.update(payload);
    hasher.finalize().into()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum TxnOp {
    Write { lba: u64, data: Vec<u8> },
    Trim { lba: u64, count: u32 },
}

pub(crate) enum TxnOpRef<'a> {
    Write { lba: u64, data: &'a [u8] },
    Trim { lba: u64, count: u32 },
}

pub(crate) fn encode_txn(ops: &[TxnOpRef<'_>]) -> Result<Vec<u8>, StoreError> {
    let op_count = u32::try_from(ops.len()).map_err(|_| StoreError::ArithmeticOverflow)?;
    let mut payload = Vec::new();
    payload.extend_from_slice(&op_count.to_le_bytes());
    for op in ops {
        match op {
            TxnOpRef::Write { lba, data } => {
                if data.is_empty() || data.len() % 4096 != 0 {
                    return Err(StoreError::InvalidRequest("write is not block aligned"));
                }
                let count =
                    u32::try_from(data.len() / 4096).map_err(|_| StoreError::ArithmeticOverflow)?;
                if count == 0 {
                    return Err(StoreError::InvalidRequest("zero-block write"));
                }
                payload.push(1);
                payload.push(0);
                payload.extend_from_slice(&0u16.to_le_bytes());
                payload.extend_from_slice(&lba.to_le_bytes());
                payload.extend_from_slice(&count.to_le_bytes());
                let data_len =
                    u32::try_from(data.len()).map_err(|_| StoreError::ArithmeticOverflow)?;
                payload.extend_from_slice(&data_len.to_le_bytes());
                payload.extend_from_slice(data);
            }
            TxnOpRef::Trim { lba, count } => {
                if *count == 0 {
                    return Err(StoreError::InvalidRequest("zero-block trim"));
                }
                payload.push(2);
                payload.push(0);
                payload.extend_from_slice(&0u16.to_le_bytes());
                payload.extend_from_slice(&lba.to_le_bytes());
                payload.extend_from_slice(&count.to_le_bytes());
                payload.extend_from_slice(&0u32.to_le_bytes());
            }
        }
    }
    Ok(payload)
}

pub(crate) fn decode_txn(payload: &[u8]) -> Result<Vec<TxnOp>, StoreError> {
    let mut reader = Reader::new(payload);
    let op_count = reader
        .u32()
        .ok_or(StoreError::Corrupt("transaction op count"))?;
    if op_count == 0 {
        return Err(StoreError::Corrupt("empty transaction"));
    }
    let op_count =
        usize::try_from(op_count).map_err(|_| StoreError::Corrupt("transaction op count"))?;
    // Every transaction op encodes at least 20 bytes (kind, reserved, LBA,
    // count, data length). Reject impossible counts before allocating so a
    // corrupt or hostile op_count cannot trigger a huge allocation.
    const MIN_TXN_OP_BYTES: usize = 1 + 1 + 2 + 8 + 4 + 4;
    if op_count > reader.remaining() / MIN_TXN_OP_BYTES {
        return Err(StoreError::Corrupt("transaction op count"));
    }
    let mut ops = Vec::with_capacity(op_count);
    for _ in 0..op_count {
        let kind = reader
            .u8()
            .ok_or(StoreError::Corrupt("transaction op kind"))?;
        if reader.u8() != Some(0) || reader.u16() != Some(0) {
            return Err(StoreError::Corrupt("transaction op reserved bytes"));
        }
        let lba = reader
            .u64()
            .ok_or(StoreError::Corrupt("transaction op LBA"))?;
        let count = reader
            .u32()
            .ok_or(StoreError::Corrupt("transaction op count"))?;
        let data_len = reader
            .u32()
            .ok_or(StoreError::Corrupt("transaction data length"))?;
        match kind {
            1 => {
                if count == 0 {
                    return Err(StoreError::Corrupt("zero-block write"));
                }
                let expected = count
                    .checked_mul(4096)
                    .ok_or(StoreError::ArithmeticOverflow)?;
                if data_len != expected {
                    return Err(StoreError::Corrupt("write data length"));
                }
                let data_len = usize::try_from(data_len)
                    .map_err(|_| StoreError::Corrupt("write data length"))?;
                let data = reader
                    .bytes(data_len)
                    .ok_or(StoreError::Corrupt("write data"))?
                    .to_vec();
                ops.push(TxnOp::Write { lba, data });
            }
            2 => {
                if count == 0 || data_len != 0 {
                    return Err(StoreError::Corrupt("invalid trim"));
                }
                ops.push(TxnOp::Trim { lba, count });
            }
            _ => return Err(StoreError::Corrupt("unknown transaction op")),
        }
    }
    if !reader.is_empty() {
        return Err(StoreError::Corrupt("transaction trailing bytes"));
    }
    Ok(ops)
}

pub(crate) fn encode_commit(
    data_txn: u64,
    op_count: u32,
    data_checksum: &[u8; HASH_SIZE],
) -> Vec<u8> {
    let mut payload = Vec::with_capacity(48);
    payload.extend_from_slice(&data_txn.to_le_bytes());
    payload.extend_from_slice(&op_count.to_le_bytes());
    payload.extend_from_slice(&0u32.to_le_bytes());
    payload.extend_from_slice(data_checksum);
    payload
}

pub(crate) fn decode_commit(payload: &[u8]) -> Option<(u64, u32, [u8; HASH_SIZE])> {
    if payload.len() != 48 {
        return None;
    }
    let txn = u64::from_le_bytes(payload.get(0..8)?.try_into().ok()?);
    let op_count = u32::from_le_bytes(payload.get(8..12)?.try_into().ok()?);
    if payload.get(12..16)? != [0u8; 4] {
        return None;
    }
    let mut checksum = [0u8; HASH_SIZE];
    checksum.copy_from_slice(payload.get(16..48)?);
    Some((txn, op_count, checksum))
}

pub(crate) fn hash(data: &[u8]) -> [u8; HASH_SIZE] {
    let mut hasher = Sha256::new();
    hasher.update(data);
    hasher.finalize().into()
}

pub(crate) fn align_up(value: u64, alignment: u64) -> Result<u64, StoreError> {
    if alignment == 0 || !alignment.is_power_of_two() {
        return Err(StoreError::ArithmeticOverflow);
    }
    value
        .checked_add(alignment - 1)
        .map(|rounded| rounded & !(alignment - 1))
        .ok_or(StoreError::ArithmeticOverflow)
}

fn all_zero(bytes: &[u8]) -> bool {
    bytes.iter().all(|byte| *byte == 0)
}

fn put_u16(bytes: &mut [u8], offset: usize, value: u16) {
    bytes[offset..offset + 2].copy_from_slice(&value.to_le_bytes());
}

fn put_u32(bytes: &mut [u8], offset: usize, value: u32) {
    bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
}

fn put_u64(bytes: &mut [u8], offset: usize, value: u64) {
    bytes[offset..offset + 8].copy_from_slice(&value.to_le_bytes());
}

fn get_u16(bytes: &[u8], offset: usize) -> Option<u16> {
    Some(u16::from_le_bytes(
        bytes.get(offset..offset + 2)?.try_into().ok()?,
    ))
}

fn get_u32(bytes: &[u8], offset: usize) -> Option<u32> {
    Some(u32::from_le_bytes(
        bytes.get(offset..offset + 4)?.try_into().ok()?,
    ))
}

fn get_u64(bytes: &[u8], offset: usize) -> Option<u64> {
    Some(u64::from_le_bytes(
        bytes.get(offset..offset + 8)?.try_into().ok()?,
    ))
}

struct Reader<'a> {
    bytes: &'a [u8],
    offset: usize,
}

impl<'a> Reader<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, offset: 0 }
    }

    fn bytes(&mut self, len: usize) -> Option<&'a [u8]> {
        let end = self.offset.checked_add(len)?;
        let value = self.bytes.get(self.offset..end)?;
        self.offset = end;
        Some(value)
    }

    fn u8(&mut self) -> Option<u8> {
        Some(*self.bytes(1)?.first()?)
    }

    fn u16(&mut self) -> Option<u16> {
        Some(u16::from_le_bytes(self.bytes(2)?.try_into().ok()?))
    }

    fn u32(&mut self) -> Option<u32> {
        Some(u32::from_le_bytes(self.bytes(4)?.try_into().ok()?))
    }

    fn u64(&mut self) -> Option<u64> {
        Some(u64::from_le_bytes(self.bytes(8)?.try_into().ok()?))
    }

    fn is_empty(&self) -> bool {
        self.offset == self.bytes.len()
    }

    fn remaining(&self) -> usize {
        self.bytes.len().saturating_sub(self.offset)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    fn decode_txn_rejects_impossible_op_counts_before_allocation() {
        // A corrupt op count far larger than the payload must be rejected
        // without trying to allocate that many entries.
        let huge = u32::MAX.to_le_bytes();
        assert!(matches!(
            decode_txn(&huge),
            Err(StoreError::Corrupt("transaction op count"))
        ));
        let truncated = 3u32.to_le_bytes();
        assert!(matches!(
            decode_txn(&truncated),
            Err(StoreError::Corrupt("transaction op count"))
        ));

        // A valid single-op transaction still decodes.
        let encoded = encode_txn(&[TxnOpRef::Trim { lba: 7, count: 2 }]).unwrap();
        assert_eq!(
            decode_txn(&encoded).unwrap(),
            vec![TxnOp::Trim { lba: 7, count: 2 }]
        );
    }
}
