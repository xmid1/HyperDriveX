//! Authenticated-encryption integration for block-store format version 2.
//!
//! Data blocks are stored as `[write_sequence: 8][AES-256-GCM ciphertext+tag: 4112]`
//! (4120 bytes per physical slot). Journal record payloads are stored as
//! `[record_sequence: 8][AES-256-GCM ciphertext+tag: plaintext + 16]`.
//! Checkpoints are stored as a 128-byte metadata header followed by the
//! AES-256-GCM ciphertext+tag of the serialized run list.
//!
//! Every nonce is derived with `hyperdrive-encryption` from the disk UUID,
//! distinct data/journal/checkpoint domains, the key epoch, and a **monotonic
//! sequence**. Sequences come from one store-wide allocator whose high-water
//! mark is persisted (and MAC-protected) in the superblocks *before* any
//! sequence in the reserved range is used. Crash recovery resumes above the
//! persisted high-water mark, so nonces are never reused after a crash.

use std::fmt;

use hyperdrive_encryption::{
    derive_checkpoint_nonce, derive_journal_nonce, derive_nonce, DiskIdentity, EncryptionEngine,
    GCM_TAG_LEN,
};

use crate::error::StoreError;
use crate::format::{
    decode_checkpoint_runs_block, encode_checkpoint_runs_block, Checkpoint, RecordKind,
    CHECKPOINT_HEADER_SIZE, CHECKPOINT_RUNS_PREFIX_LEN, CHECKPOINT_TAG_LEN,
    ENCRYPTED_CHECKPOINT_VERSION, ENCRYPTED_FORMAT_VERSION, HASH_SIZE,
};
use crate::store::BLOCK_SIZE;

pub(crate) const DATA_SLOT_HEADER_LEN: usize = 8;
pub(crate) const DATA_SLOT_SIZE: usize = DATA_SLOT_HEADER_LEN + BLOCK_SIZE + GCM_TAG_LEN;
pub(crate) const JOURNAL_SEQUENCE_LEN: usize = 8;
pub(crate) const JOURNAL_ENCRYPTED_OVERHEAD: usize = JOURNAL_SEQUENCE_LEN + GCM_TAG_LEN;

const DATA_AAD_DOMAIN: &[u8] = b"HDX-BLOCK-AAD-V1";
const JOURNAL_AAD_DOMAIN: &[u8] = b"HDX-JOURNAL-AAD-V1";
const CHECKPOINT_AAD_DOMAIN: &[u8] = b"HDX-CHECKPOINT-AAD-V1";
const SUPERBLOCK_MAC_DOMAIN: &[u8] = b"HDX-SUPERBLOCK-MAC-V1";
const CHECKPOINT_MAGIC: &[u8; 8] = b"HDB1CPK\0";

const CHECKPOINT_GENERATION_OFFSET: usize = 16;
const CHECKPOINT_TXN_OFFSET: usize = 24;
const CHECKPOINT_UUID_OFFSET: usize = 32;
const CHECKPOINT_CAPACITY_OFFSET: usize = 48;
const CHECKPOINT_EPOCH_OFFSET: usize = 56;
const CHECKPOINT_PLAINTEXT_LEN_OFFSET: usize = 64;
const CHECKPOINT_SEQUENCE_OFFSET: usize = 72;
const CHECKPOINT_CIPHERTEXT_LEN_OFFSET: usize = 80;
const CHECKPOINT_RESERVED_START: usize = 88;
const CHECKPOINT_HEADER_RESERVED_START: usize = 12;

/// Runtime encryption context held only while an encrypted store is open.
pub(crate) struct CryptoContext {
    engine: EncryptionEngine,
    key_epoch: u64,
    disk_uuid: [u8; 16],
    next_sequence: u64,
    reserved_high: u64,
}

impl fmt::Debug for CryptoContext {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("CryptoContext")
            .field("engine", &self.engine)
            .field("key_epoch", &self.key_epoch)
            .field("disk_uuid", &self.disk_uuid)
            .field("next_sequence", &self.next_sequence)
            .field("reserved_high", &self.reserved_high)
            .finish()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct CheckpointHeader {
    generation: u64,
    last_txn: u64,
    disk_uuid: [u8; 16],
    capacity_blocks: u64,
    key_epoch: u64,
    plaintext_len: usize,
    sequence: u64,
    total_len: usize,
}

impl CryptoContext {
    /// Creates a context with no nonce sequences reserved yet.
    pub(crate) fn new(key: [u8; 32], key_epoch: u64, disk_uuid: [u8; 16]) -> Self {
        Self {
            engine: EncryptionEngine::new(key),
            key_epoch,
            disk_uuid,
            next_sequence: 1,
            reserved_high: 0,
        }
    }

    /// Resumes the nonce allocator after the given persisted high-water mark.
    pub(crate) fn resume_after_high_water(&mut self, high_water: u64) -> Result<(), StoreError> {
        let next = high_water
            .checked_add(1)
            .ok_or(StoreError::ArithmeticOverflow)?;
        self.next_sequence = next;
        self.reserved_high = high_water;
        Ok(())
    }

    /// Records that sequences up to `new_high` have been durably reserved.
    pub(crate) fn raise_reserved_high(&mut self, new_high: u64) -> Result<(), StoreError> {
        if new_high < self.reserved_high || new_high < self.next_sequence {
            return Err(StoreError::Encryption("invalid nonce reservation"));
        }
        self.reserved_high = new_high;
        Ok(())
    }

    pub(crate) fn key_epoch(&self) -> u64 {
        self.key_epoch
    }

    pub(crate) fn reserved_high(&self) -> u64 {
        self.reserved_high
    }

    pub(crate) fn next_sequence(&self) -> u64 {
        self.next_sequence
    }

    /// Returns the next nonce sequence. Fails closed if no durable reservation
    /// covers it, so an encryption can never happen before its sequence range
    /// has been persisted to both superblocks.
    fn allocate_sequence(&mut self) -> Result<u64, StoreError> {
        if self.next_sequence == 0 || self.next_sequence > self.reserved_high {
            return Err(StoreError::Encryption(
                "nonce sequence reservation exhausted",
            ));
        }
        let sequence = self.next_sequence;
        self.next_sequence = sequence
            .checked_add(1)
            .ok_or(StoreError::ArithmeticOverflow)?;
        Ok(sequence)
    }

    /// Keyed MAC over a v2 superblock prefix (everything before the MAC field).
    pub(crate) fn superblock_mac(&self, prefix: &[u8]) -> [u8; HASH_SIZE] {
        self.engine.keyed_mac(SUPERBLOCK_MAC_DOMAIN, prefix)
    }

    /// Verifies a keyed superblock MAC in constant time.
    pub(crate) fn verify_superblock_mac(&self, prefix: &[u8], expected: &[u8; HASH_SIZE]) -> bool {
        self.engine
            .verify_keyed_mac(SUPERBLOCK_MAC_DOMAIN, prefix, expected)
    }

    fn data_aad(&self, lba: u64, sequence: u64) -> Vec<u8> {
        let identity = DiskIdentity::new(
            self.disk_uuid,
            lba,
            u32::try_from(BLOCK_SIZE).unwrap_or(u32::MAX),
            self.key_epoch,
            u32::from(ENCRYPTED_FORMAT_VERSION),
        );
        let mut aad = Vec::with_capacity(DATA_AAD_DOMAIN.len() + 64);
        aad.extend_from_slice(DATA_AAD_DOMAIN);
        aad.extend_from_slice(&identity.build_aad());
        aad.extend_from_slice(&sequence.to_le_bytes());
        aad
    }

    fn journal_aad(
        &self,
        kind: RecordKind,
        generation: u64,
        txn_id: u64,
        sequence: u64,
    ) -> Vec<u8> {
        let mut aad = Vec::with_capacity(JOURNAL_AAD_DOMAIN.len() + 16 + 1 + 8 + 8 + 8 + 8);
        aad.extend_from_slice(JOURNAL_AAD_DOMAIN);
        aad.extend_from_slice(&self.disk_uuid);
        aad.push(kind as u8);
        aad.extend_from_slice(&generation.to_le_bytes());
        aad.extend_from_slice(&txn_id.to_le_bytes());
        aad.extend_from_slice(&self.key_epoch.to_le_bytes());
        aad.extend_from_slice(&sequence.to_le_bytes());
        aad
    }

    fn checkpoint_aad(
        &self,
        generation: u64,
        last_txn: u64,
        capacity_blocks: u64,
        plaintext_len: u64,
        sequence: u64,
    ) -> Vec<u8> {
        let mut aad = Vec::with_capacity(CHECKPOINT_AAD_DOMAIN.len() + 16 + 8 * 6);
        aad.extend_from_slice(CHECKPOINT_AAD_DOMAIN);
        aad.extend_from_slice(&self.disk_uuid);
        aad.extend_from_slice(&self.key_epoch.to_le_bytes());
        aad.extend_from_slice(&generation.to_le_bytes());
        aad.extend_from_slice(&last_txn.to_le_bytes());
        aad.extend_from_slice(&capacity_blocks.to_le_bytes());
        aad.extend_from_slice(&plaintext_len.to_le_bytes());
        aad.extend_from_slice(&sequence.to_le_bytes());
        aad
    }

    pub(crate) fn encrypt_data_slot(
        &mut self,
        lba: u64,
        plaintext: &[u8],
    ) -> Result<Vec<u8>, StoreError> {
        if plaintext.len() != BLOCK_SIZE {
            return Err(StoreError::InvalidRequest(
                "encrypted write is not 4 KiB aligned",
            ));
        }
        let sequence = self.allocate_sequence()?;
        let nonce = derive_nonce(&self.disk_uuid, lba, self.key_epoch, sequence);
        let aad = self.data_aad(lba, sequence);
        let ciphertext = self
            .engine
            .encrypt(&aad, plaintext, &nonce)
            .map_err(|_| StoreError::Encryption("data block encryption failed"))?;
        if ciphertext.len() != BLOCK_SIZE + GCM_TAG_LEN {
            return Err(StoreError::Encryption("unexpected ciphertext length"));
        }
        let mut slot = Vec::with_capacity(DATA_SLOT_SIZE);
        slot.extend_from_slice(&sequence.to_le_bytes());
        slot.extend_from_slice(&ciphertext);
        Ok(slot)
    }

    pub(crate) fn decrypt_data_slot(&self, lba: u64, slot: &[u8]) -> Result<Vec<u8>, StoreError> {
        if slot.len() != DATA_SLOT_SIZE {
            return Err(StoreError::Encryption("invalid encrypted data slot length"));
        }
        let sequence = read_sequence(slot)
            .filter(|sequence| *sequence != 0)
            .ok_or(StoreError::Encryption(
                "invalid encrypted data slot sequence",
            ))?;
        let ciphertext = slot
            .get(DATA_SLOT_HEADER_LEN..)
            .ok_or(StoreError::Encryption("invalid encrypted data slot"))?;
        let nonce = derive_nonce(&self.disk_uuid, lba, self.key_epoch, sequence);
        let aad = self.data_aad(lba, sequence);
        let plaintext = self
            .engine
            .decrypt(&aad, ciphertext, &nonce)
            .map_err(|_| StoreError::Encryption("data block authentication failed"))?;
        if plaintext.len() != BLOCK_SIZE {
            return Err(StoreError::Encryption("unexpected decrypted block length"));
        }
        Ok(plaintext)
    }

    pub(crate) fn encrypt_journal_payload(
        &mut self,
        kind: RecordKind,
        generation: u64,
        txn_id: u64,
        plaintext: &[u8],
    ) -> Result<Vec<u8>, StoreError> {
        let sequence = self.allocate_sequence()?;
        let nonce = derive_journal_nonce(
            &self.disk_uuid,
            record_index(kind),
            self.key_epoch,
            sequence,
        );
        let aad = self.journal_aad(kind, generation, txn_id, sequence);
        let ciphertext = self
            .engine
            .encrypt(&aad, plaintext, &nonce)
            .map_err(|_| StoreError::Encryption("journal payload encryption failed"))?;
        let mut payload = Vec::with_capacity(JOURNAL_SEQUENCE_LEN + ciphertext.len());
        payload.extend_from_slice(&sequence.to_le_bytes());
        payload.extend_from_slice(&ciphertext);
        Ok(payload)
    }

    pub(crate) fn decrypt_journal_payload(
        &self,
        kind: RecordKind,
        generation: u64,
        txn_id: u64,
        payload: &[u8],
    ) -> Result<Vec<u8>, StoreError> {
        if payload.len() < JOURNAL_ENCRYPTED_OVERHEAD {
            return Err(StoreError::Encryption("short encrypted journal payload"));
        }
        let sequence = read_sequence(payload)
            .filter(|sequence| *sequence != 0)
            .ok_or(StoreError::Encryption("invalid journal sequence"))?;
        let ciphertext = payload
            .get(JOURNAL_SEQUENCE_LEN..)
            .ok_or(StoreError::Encryption("invalid journal ciphertext"))?;
        let nonce = derive_journal_nonce(
            &self.disk_uuid,
            record_index(kind),
            self.key_epoch,
            sequence,
        );
        let aad = self.journal_aad(kind, generation, txn_id, sequence);
        self.engine
            .decrypt(&aad, ciphertext, &nonce)
            .map_err(|_| StoreError::Encryption("journal record authentication failed"))
    }

    /// Encrypts and authenticates a checkpoint for a v2 store. The returned
    /// buffer is `[128-byte header][ciphertext + GCM tag]`.
    pub(crate) fn encrypt_checkpoint(
        &mut self,
        checkpoint: &Checkpoint,
    ) -> Result<Vec<u8>, StoreError> {
        if checkpoint.disk_uuid != self.disk_uuid {
            return Err(StoreError::Encryption("checkpoint disk identity mismatch"));
        }
        let plaintext = encode_checkpoint_runs_block(&checkpoint.runs)?;
        let plaintext_len =
            u64::try_from(plaintext.len()).map_err(|_| StoreError::ArithmeticOverflow)?;
        let sequence = self.allocate_sequence()?;
        let nonce = derive_checkpoint_nonce(&self.disk_uuid, self.key_epoch, sequence);
        let aad = self.checkpoint_aad(
            checkpoint.generation,
            checkpoint.last_txn,
            checkpoint.capacity_blocks,
            plaintext_len,
            sequence,
        );
        let ciphertext = self
            .engine
            .encrypt(&aad, &plaintext, &nonce)
            .map_err(|_| StoreError::Encryption("checkpoint encryption failed"))?;
        if ciphertext.len() != plaintext.len() + GCM_TAG_LEN {
            return Err(StoreError::Encryption(
                "unexpected checkpoint ciphertext length",
            ));
        }
        let ciphertext_len =
            u64::try_from(ciphertext.len()).map_err(|_| StoreError::ArithmeticOverflow)?;
        let total_len = CHECKPOINT_HEADER_SIZE
            .checked_add(ciphertext.len())
            .ok_or(StoreError::ArithmeticOverflow)?;
        let mut bytes = vec![0u8; total_len];
        bytes[0..8].copy_from_slice(CHECKPOINT_MAGIC);
        put_u16(&mut bytes, 8, ENCRYPTED_CHECKPOINT_VERSION);
        put_u16(&mut bytes, 10, CHECKPOINT_HEADER_SIZE as u16);
        put_u64(
            &mut bytes,
            CHECKPOINT_GENERATION_OFFSET,
            checkpoint.generation,
        );
        put_u64(&mut bytes, CHECKPOINT_TXN_OFFSET, checkpoint.last_txn);
        bytes[CHECKPOINT_UUID_OFFSET..CHECKPOINT_UUID_OFFSET + 16]
            .copy_from_slice(&checkpoint.disk_uuid);
        put_u64(
            &mut bytes,
            CHECKPOINT_CAPACITY_OFFSET,
            checkpoint.capacity_blocks,
        );
        put_u64(&mut bytes, CHECKPOINT_EPOCH_OFFSET, self.key_epoch);
        put_u64(&mut bytes, CHECKPOINT_PLAINTEXT_LEN_OFFSET, plaintext_len);
        put_u64(&mut bytes, CHECKPOINT_SEQUENCE_OFFSET, sequence);
        put_u64(&mut bytes, CHECKPOINT_CIPHERTEXT_LEN_OFFSET, ciphertext_len);
        bytes[CHECKPOINT_HEADER_SIZE..].copy_from_slice(&ciphertext);
        Ok(bytes)
    }

    /// Authenticates and decrypts a v2 checkpoint. Returns the checkpoint and
    /// the nonce sequence it consumed.
    pub(crate) fn decrypt_checkpoint(&self, bytes: &[u8]) -> Result<(Checkpoint, u64), StoreError> {
        let header = parse_checkpoint_header(bytes)?;
        if header.total_len != bytes.len() {
            return Err(StoreError::Corrupt("checkpoint size"));
        }
        if header.disk_uuid != self.disk_uuid || header.key_epoch != self.key_epoch {
            return Err(StoreError::Corrupt("checkpoint identity"));
        }
        let plaintext_len = u64::try_from(header.plaintext_len)
            .map_err(|_| StoreError::Corrupt("checkpoint plaintext length"))?;
        let nonce = derive_checkpoint_nonce(&self.disk_uuid, self.key_epoch, header.sequence);
        let aad = self.checkpoint_aad(
            header.generation,
            header.last_txn,
            header.capacity_blocks,
            plaintext_len,
            header.sequence,
        );
        let ciphertext = bytes
            .get(CHECKPOINT_HEADER_SIZE..)
            .ok_or(StoreError::Corrupt("checkpoint ciphertext"))?;
        let plaintext = self
            .engine
            .decrypt(&aad, ciphertext, &nonce)
            .map_err(|_| StoreError::Corrupt("checkpoint authentication failed"))?;
        if plaintext.len() != header.plaintext_len {
            return Err(StoreError::Corrupt("checkpoint plaintext length"));
        }
        let runs = decode_checkpoint_runs_block(&plaintext, header.capacity_blocks)?;
        Ok((
            Checkpoint {
                generation: header.generation,
                last_txn: header.last_txn,
                capacity_blocks: header.capacity_blocks,
                disk_uuid: self.disk_uuid,
                runs,
            },
            header.sequence,
        ))
    }
}

/// Reads the total checkpoint length and nonce sequence from a v2 checkpoint
/// header without authenticating it. Used only to decide how many bytes to
/// read from a checkpoint slot before calling [`CryptoContext::decrypt_checkpoint`].
pub(crate) fn checkpoint_slot_header(
    header: &[u8],
    checkpoint_capacity: u64,
    disk_uuid: &[u8; 16],
    key_epoch: u64,
) -> Option<(usize, u64)> {
    let min_len = CHECKPOINT_HEADER_SIZE + CHECKPOINT_RUNS_PREFIX_LEN + CHECKPOINT_TAG_LEN;
    if header.len() < CHECKPOINT_HEADER_SIZE || header.get(0..8) != Some(CHECKPOINT_MAGIC) {
        return None;
    }
    if get_u16(header, 8)? != ENCRYPTED_CHECKPOINT_VERSION
        || get_u16(header, 10)? != CHECKPOINT_HEADER_SIZE as u16
        || !all_zero(header.get(CHECKPOINT_HEADER_RESERVED_START..16)?)
        || !all_zero(header.get(CHECKPOINT_RESERVED_START..CHECKPOINT_HEADER_SIZE)?)
    {
        return None;
    }
    if header.get(CHECKPOINT_UUID_OFFSET..CHECKPOINT_UUID_OFFSET + 16)? != disk_uuid {
        return None;
    }
    if get_u64(header, CHECKPOINT_EPOCH_OFFSET)? != key_epoch {
        return None;
    }
    let generation = get_u64(header, CHECKPOINT_GENERATION_OFFSET)?;
    let capacity_blocks = get_u64(header, CHECKPOINT_CAPACITY_OFFSET)?;
    if generation == 0 || capacity_blocks == 0 {
        return None;
    }
    let plaintext_len = get_u64(header, CHECKPOINT_PLAINTEXT_LEN_OFFSET)?;
    let sequence = get_u64(header, CHECKPOINT_SEQUENCE_OFFSET)?;
    let ciphertext_len = get_u64(header, CHECKPOINT_CIPHERTEXT_LEN_OFFSET)?;
    if sequence == 0
        || plaintext_len < CHECKPOINT_RUNS_PREFIX_LEN as u64
        || ciphertext_len != plaintext_len.checked_add(CHECKPOINT_TAG_LEN as u64)?
    {
        return None;
    }
    let total_len = (CHECKPOINT_HEADER_SIZE as u64).checked_add(ciphertext_len)?;
    if total_len < min_len as u64 || total_len > checkpoint_capacity {
        return None;
    }
    Some((usize::try_from(total_len).ok()?, sequence))
}

fn parse_checkpoint_header(bytes: &[u8]) -> Result<CheckpointHeader, StoreError> {
    let min_len = CHECKPOINT_HEADER_SIZE + CHECKPOINT_RUNS_PREFIX_LEN + CHECKPOINT_TAG_LEN;
    if bytes.len() < min_len {
        return Err(StoreError::Corrupt("short encrypted checkpoint"));
    }
    let header = bytes
        .get(..CHECKPOINT_HEADER_SIZE)
        .ok_or(StoreError::Corrupt("checkpoint header"))?;
    if header.get(0..8) != Some(CHECKPOINT_MAGIC) {
        return Err(StoreError::Corrupt("checkpoint magic"));
    }
    let version = get_u16(header, 8).ok_or(StoreError::Corrupt("checkpoint version"))?;
    if version != ENCRYPTED_CHECKPOINT_VERSION {
        return Err(StoreError::UnsupportedVersion(version));
    }
    if get_u16(header, 10) != Some(CHECKPOINT_HEADER_SIZE as u16)
        || !all_zero(&header[CHECKPOINT_HEADER_RESERVED_START..16])
        || !all_zero(&header[CHECKPOINT_RESERVED_START..CHECKPOINT_HEADER_SIZE])
    {
        return Err(StoreError::Corrupt("checkpoint reserved bytes"));
    }
    let generation = get_u64(header, CHECKPOINT_GENERATION_OFFSET)
        .ok_or(StoreError::Corrupt("checkpoint generation"))?;
    let last_txn = get_u64(header, CHECKPOINT_TXN_OFFSET)
        .ok_or(StoreError::Corrupt("checkpoint transaction"))?;
    let mut disk_uuid = [0u8; 16];
    disk_uuid.copy_from_slice(
        header
            .get(CHECKPOINT_UUID_OFFSET..CHECKPOINT_UUID_OFFSET + 16)
            .ok_or(StoreError::Corrupt("checkpoint UUID"))?,
    );
    if disk_uuid.iter().all(|byte| *byte == 0) {
        return Err(StoreError::Corrupt("zero checkpoint UUID"));
    }
    let key_epoch =
        get_u64(header, CHECKPOINT_EPOCH_OFFSET).ok_or(StoreError::Corrupt("checkpoint epoch"))?;
    let capacity_blocks = get_u64(header, CHECKPOINT_CAPACITY_OFFSET)
        .ok_or(StoreError::Corrupt("checkpoint capacity"))?;
    if generation == 0 || capacity_blocks == 0 || key_epoch == 0 {
        return Err(StoreError::Corrupt("checkpoint metadata"));
    }
    let plaintext_len = get_u64(header, CHECKPOINT_PLAINTEXT_LEN_OFFSET)
        .ok_or(StoreError::Corrupt("checkpoint plaintext length"))?;
    let sequence = get_u64(header, CHECKPOINT_SEQUENCE_OFFSET)
        .ok_or(StoreError::Corrupt("checkpoint sequence"))?;
    let ciphertext_len = get_u64(header, CHECKPOINT_CIPHERTEXT_LEN_OFFSET)
        .ok_or(StoreError::Corrupt("checkpoint ciphertext length"))?;
    if sequence == 0
        || plaintext_len < CHECKPOINT_RUNS_PREFIX_LEN as u64
        || ciphertext_len
            != plaintext_len
                .checked_add(CHECKPOINT_TAG_LEN as u64)
                .ok_or(StoreError::Corrupt("checkpoint ciphertext length"))?
    {
        return Err(StoreError::Corrupt("checkpoint lengths"));
    }
    let total_len = (CHECKPOINT_HEADER_SIZE as u64)
        .checked_add(ciphertext_len)
        .ok_or(StoreError::Corrupt("checkpoint size"))?;
    let plaintext_len = usize::try_from(plaintext_len)
        .map_err(|_| StoreError::Corrupt("checkpoint plaintext length"))?;
    let total_len =
        usize::try_from(total_len).map_err(|_| StoreError::Corrupt("checkpoint size"))?;
    Ok(CheckpointHeader {
        generation,
        last_txn,
        disk_uuid,
        capacity_blocks,
        key_epoch,
        plaintext_len,
        sequence,
        total_len,
    })
}

fn read_sequence(bytes: &[u8]) -> Option<u64> {
    Some(u64::from_le_bytes(
        bytes.get(..JOURNAL_SEQUENCE_LEN)?.try_into().ok()?,
    ))
}

/// Extracts the monotonic sequence carried in an encrypted journal payload.
pub(crate) fn journal_payload_sequence(payload: &[u8]) -> Option<u64> {
    read_sequence(payload).filter(|sequence| *sequence != 0)
}

fn record_index(kind: RecordKind) -> u64 {
    match kind {
        RecordKind::Data => 1,
        RecordKind::Commit => 2,
    }
}

pub(crate) fn random_nonzero_bytes<const N: usize>() -> Result<[u8; N], StoreError> {
    let mut bytes = [0u8; N];
    loop {
        getrandom::fill(&mut bytes)
            .map_err(|_| StoreError::Encryption("system randomness unavailable"))?;
        if bytes.iter().any(|byte| *byte != 0) {
            return Ok(bytes);
        }
    }
}

fn all_zero(bytes: &[u8]) -> bool {
    bytes.iter().all(|byte| *byte == 0)
}

fn put_u16(bytes: &mut [u8], offset: usize, value: u16) {
    bytes[offset..offset + 2].copy_from_slice(&value.to_le_bytes());
}

fn put_u64(bytes: &mut [u8], offset: usize, value: u64) {
    bytes[offset..offset + 8].copy_from_slice(&value.to_le_bytes());
}

fn get_u16(bytes: &[u8], offset: usize) -> Option<u16> {
    Some(u16::from_le_bytes(
        bytes.get(offset..offset + 2)?.try_into().ok()?,
    ))
}

fn get_u64(bytes: &[u8], offset: usize) -> Option<u64> {
    Some(u64::from_le_bytes(
        bytes.get(offset..offset + 8)?.try_into().ok()?,
    ))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;
    use crate::format::Run;

    const UUID: [u8; 16] = [0x42; 16];

    fn checkpoint(generation: u64) -> Checkpoint {
        Checkpoint {
            generation,
            last_txn: generation - 1,
            capacity_blocks: 16,
            disk_uuid: UUID,
            runs: vec![Run {
                lba: 0,
                physical: 0,
                count: 1,
            }],
        }
    }

    #[test]
    fn allocator_fails_closed_until_sequences_are_reserved() {
        let mut context = CryptoContext::new([0x11; 32], 1, UUID);
        assert_eq!(context.next_sequence(), 1);
        assert_eq!(context.reserved_high(), 0);
        let error = context.encrypt_checkpoint(&checkpoint(1)).unwrap_err();
        assert!(matches!(
            error,
            StoreError::Encryption("nonce sequence reservation exhausted")
        ));

        context.raise_reserved_high(2).unwrap();
        assert_eq!(context.next_sequence(), 1);
        let _first = context.encrypt_checkpoint(&checkpoint(1)).unwrap();
        let _second = context.encrypt_checkpoint(&checkpoint(2)).unwrap();
        assert_eq!(context.next_sequence(), 3);
        let error = context.encrypt_checkpoint(&checkpoint(3)).unwrap_err();
        assert!(matches!(
            error,
            StoreError::Encryption("nonce sequence reservation exhausted")
        ));

        // The reservation can never move backwards or behind the next sequence.
        assert!(context.raise_reserved_high(1).is_err());
        assert!(context.raise_reserved_high(2).is_err());

        // Resuming after a persisted high-water mark fails closed until a new
        // reservation is persisted.
        context.resume_after_high_water(10).unwrap();
        assert_eq!(context.reserved_high(), 10);
        assert_eq!(context.next_sequence(), 11);
        assert!(context.encrypt_checkpoint(&checkpoint(1)).is_err());
        context.raise_reserved_high(11).unwrap();
        let encrypted = context.encrypt_checkpoint(&checkpoint(1)).unwrap();
        let (_, sequence) =
            checkpoint_slot_header(&encrypted[..CHECKPOINT_HEADER_SIZE], 4096, &UUID, 1).unwrap();
        assert_eq!(sequence, 11);
    }

    #[test]
    fn checkpoint_roundtrip_binds_identity_metadata_and_sequence() {
        let mut context = CryptoContext::new([0x11; 32], 1, UUID);
        context.raise_reserved_high(100).unwrap();
        let original = checkpoint(3);
        let encrypted = context.encrypt_checkpoint(&original).unwrap();
        assert_eq!(&encrypted[0..8], b"HDB1CPK\0");
        let (total_len, sequence) =
            checkpoint_slot_header(&encrypted[..CHECKPOINT_HEADER_SIZE], 4096, &UUID, 1).unwrap();
        assert_eq!(total_len, encrypted.len());
        assert_eq!(sequence, 1);
        let (decrypted, decrypted_sequence) = context.decrypt_checkpoint(&encrypted).unwrap();
        assert_eq!(decrypted_sequence, 1);
        assert_eq!(decrypted, original);
        // The run list is exposed only as ciphertext.
        assert!(!encrypted[CHECKPOINT_HEADER_SIZE..]
            .windows(4)
            .any(|window| window == original.runs[0].count.to_le_bytes()));

        // Ciphertext tamper.
        let mut tampered = encrypted.clone();
        *tampered.last_mut().unwrap() ^= 0x01;
        assert!(matches!(
            context.decrypt_checkpoint(&tampered),
            Err(StoreError::Corrupt("checkpoint authentication failed"))
        ));

        // Header metadata tamper: generation and transaction are bound as AAD.
        let mut tampered = encrypted.clone();
        tampered[CHECKPOINT_GENERATION_OFFSET] ^= 0x01;
        assert!(matches!(
            context.decrypt_checkpoint(&tampered),
            Err(StoreError::Corrupt("checkpoint authentication failed"))
        ));
        let mut tampered = encrypted.clone();
        tampered[CHECKPOINT_TXN_OFFSET] ^= 0x01;
        assert!(matches!(
            context.decrypt_checkpoint(&tampered),
            Err(StoreError::Corrupt("checkpoint authentication failed"))
        ));
        // Sequence tamper changes both the nonce and AAD.
        let mut tampered = encrypted.clone();
        tampered[CHECKPOINT_SEQUENCE_OFFSET] ^= 0x02;
        assert!(matches!(
            context.decrypt_checkpoint(&tampered),
            Err(StoreError::Corrupt("checkpoint authentication failed"))
        ));

        // Identity / epoch mismatch is rejected before decryption.
        let mut tampered = encrypted.clone();
        tampered[CHECKPOINT_UUID_OFFSET] ^= 0x01;
        assert!(matches!(
            context.decrypt_checkpoint(&tampered),
            Err(StoreError::Corrupt("checkpoint identity"))
        ));
        let mut tampered = encrypted.clone();
        tampered[CHECKPOINT_EPOCH_OFFSET] ^= 0x02;
        assert!(matches!(
            context.decrypt_checkpoint(&tampered),
            Err(StoreError::Corrupt("checkpoint identity"))
        ));

        // Another store identity or key cannot authenticate this checkpoint.
        let other_identity = CryptoContext::new([0x11; 32], 1, [0x43; 16]);
        assert!(matches!(
            other_identity.decrypt_checkpoint(&encrypted),
            Err(StoreError::Corrupt("checkpoint identity"))
        ));
        let mut other_key = CryptoContext::new([0x12; 32], 1, UUID);
        other_key.raise_reserved_high(10).unwrap();
        assert!(matches!(
            other_key.decrypt_checkpoint(&encrypted),
            Err(StoreError::Corrupt("checkpoint authentication failed"))
        ));

        // Encryption refuses a checkpoint belonging to another disk identity.
        let mut foreign = original.clone();
        foreign.disk_uuid = [0x99; 16];
        assert!(matches!(
            context.encrypt_checkpoint(&foreign),
            Err(StoreError::Encryption("checkpoint disk identity mismatch"))
        ));
    }
}
