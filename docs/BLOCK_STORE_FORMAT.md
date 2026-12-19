# HyperDrive Block Store — On-Disk Format (v1 plaintext, v2 encrypted)

Status: **IMPLEMENTED and TESTED in `android/storage-engine` Rust tests (v1 and
v2).** Format v2 is used by the Windows service local vault
(`windows/service/src/vault.rs`). It is **not yet wired into** `android/jni`,
`android/server`, or the Android app, and no Android device/power-cut test has
been run. Power-cut tests in this environment use process exit and on-disk
corruption simulation.

Date: 2026-12-18

## 1. Scope and versions

The block store is a single sparse image file. It provides:

- fixed 4 KiB allocation and journal units;
- sparse logical-to-physical block mapping;
- a bounded write-ahead journal;
- checksummed superblocks, checkpoints, records, and transactions;
- dual superblocks and alternating checkpoint slots;
- recovery from incomplete or torn journal tails;
- idempotent TRIM/deallocate;
- exclusive open/create semantics;
- **format v2:** AES-256-GCM encryption of data blocks, journal payloads, and
  checkpoints, with Argon2id password-derived keys or caller-supplied raw
  32-byte keys;
- **format v2:** a persisted, keyed-MAC-authenticated monotonic nonce allocator
  and a keyed-MAC-authenticated superblock.

| Version | Creation | Open | At rest |
| --- | --- | --- | --- |
| 1 | `Store::create` | `Store::open` | plaintext |
| 2 | `Store::create_encrypted(password, ...)` or `Store::create_encrypted_with_key(key, ...)` | `Store::open_encrypted(password, ...)` or `Store::open_encrypted_with_key(key, ...)` | AES-256-GCM |

`Store::open` rejects a v2 file with `StoreError::Encrypted`;
`Store::open_encrypted*` rejects a v1 file with `StoreError::NotEncrypted`.
A wrong password/key fails the constant-time key-verifier check and returns
`StoreError::WrongKey` before journal, checkpoint, or data decryption is
attempted.

Neither version provides key epoch rotation at runtime, online capacity growth,
snapshots, SAF picker support, or multi-store aggregation. Version 1 layout is
unchanged and remains readable.

All integers are little-endian. All checksums are SHA-256 unless stated
otherwise. Offsets and sizes are in bytes.

## 2. Geometry

```text
0                               Superblock A (4096 bytes)
4096                            Superblock B (4096 bytes)
8192                            Journal (J bytes)
align_4k(8192 + J)              Checkpoint slot A (C bytes)
checkpoint_a + C                Checkpoint slot B (C bytes)
align_4k(checkpoint_b + C)      Data region (N * stride bytes)
```

`N` is the logical and physical block count. Virtual capacity is `N * 4096`.
Physical block IDs are `0..N-1`; logical block addresses (LBAs) are `0..N-1`.

| Version | Data slot stride | Image length |
| --- | --- | --- |
| 1 | 4096 bytes | `data_offset + N * 4096` |
| 2 | **4120 bytes** (`8-byte sequence + 4096 ciphertext + 16-byte GCM tag`) | `data_offset + N * 4120` |

The file is sparse: logical file length is the value above, but only written
data slots and metadata occupy physical storage. The backing filesystem must
support sparse files for the intended space savings.

`J` and `C` are format-time values. Minimum `J` is 64 KiB; minimum `C` is 4 KiB;
both must be 4 KiB multiples. Library defaults are 64 MiB each; the Windows
service vault uses a 4 MiB journal and 1 MiB checkpoint slots. `J` bounds the
largest transaction plus both journal headers; v2 journal payloads additionally
carry 8 bytes of sequence and 16 bytes of GCM tag per record. `C` bounds the
serialized checkpoint (v1: header + runs + trailing hash; v2: 128-byte header +
16-byte runs prefix + runs + 16-byte GCM tag). Exceeding `C` returns
`MetadataFull`; uncheckpointed journal data remains valid.

The current implementation supports at most `2^32` blocks (16 TiB logical).
The physical map is held in memory and the checkpoint stores contiguous runs.
Because v2 data slots are 4120 bytes, a v2 image uses about 0.6 % more file
length than v1 for the same block count. The 4120-byte stride is not aligned to
4 KiB pages.

## 3. Superblock (v1 and v2)

Superblock A and B are 4096-byte structures at offsets 0 and 4096. Every
checkpoint and nonce-reservation update writes both copies. Each copy carries
its own generation; on open, every decodable superblock of the requested format
is considered (see section 8).

| Offset | Size | Field |
| ---: | ---: | --- |
| 0 | 4 | magic `HDB1` |
| 4 | 2 | format version (`1` or `2`) |
| 6 | 2 | superblock length (`4096`) |
| 8 | 8 | generation (nonzero, increases per checkpoint) |
| 16 | 8 | last committed transaction ID |
| 24 | 1 | active checkpoint slot (`0` or `1`) |
| 25 | 1 | flags (zero) |
| 26 | 2 | reserved (zero) |
| 28 | 4 | internal block size (`4096`) |
| 32 | 8 | capacity blocks `N` |
| 40 | 8 | journal offset (`8192`) |
| 48 | 8 | journal size `J` |
| 56 | 8 | checkpoint slot A offset |
| 64 | 8 | checkpoint slot B offset |
| 72 | 8 | checkpoint slot size `C` |
| 80 | 4 | checkpoint length (bytes actually used in the active slot) |
| 84 | 4 | reserved (zero) |
| 88 | 32 | active checkpoint hash (v1: trailing SHA-256; v2: SHA-256 of full encrypted checkpoint image) |
| 120 | 16 | nonzero disk UUID |
| 136 | 8 | data offset |
| 144 | 3920 (v1) / 76 (v2) + zeros | v1: reserved (zero); v2: encryption header, see below |
| 4064 | 32 | superblock SHA-256 over bytes `0..4064` |

**v2 encryption header:**

| Offset | Size | Field |
| ---: | ---: | --- |
| 144 | 8 | key epoch (nonzero; initial epoch is `1`) |
| 152 | 2 | algorithm ID (`ENCRYPTION_ALGORITHM_AES_256_GCM`, value `1`) |
| 154 | 2 | reserved (zero) |
| 156 | 32 | Argon2id salt (nonzero; random per store, 32 bytes) |
| 188 | 32 | key verifier (SHA-256 based, see section 6) |
| 220 | 8 | `nonce_high_water` (nonzero; highest durably reserved nonce sequence) |
| 228 | 32 | `superblock_mac` (keyed HMAC-SHA256, see below) |
| 260 | 3804 | reserved (zero) |
| 4064 | 32 | unkeyed superblock SHA-256 over bytes `0..4064` |

The v2 keyed MAC is:

```text
superblock_mac = HMAC-SHA256(store_key,
    "HDX-SUPERBLOCK-MAC-V1" || superblock_bytes[0..228])
```

It authenticates the whole header prefix, including the geometry, checkpoint
hash, key epoch, encryption fields, and `nonce_high_water`. It is verified in
constant time only after the key verifier has accepted the key. The trailing
unkeyed SHA-256 remains as an accidental-corruption check and for v1
compatibility.

Decoding rules:

- v1 requires bytes `144..4064` to be all zero.
- v2 requires bytes `154..156` and `260..4064` to be all zero, a supported
  algorithm ID, a nonzero key epoch, a nonzero salt, a nonzero verifier, a
  nonzero `nonce_high_water`, and a keyed MAC that verifies under the store key.
- Any magic, checksum, geometry, reserved-field, or file-length mismatch rejects
  that superblock. A v2 superblock whose key verifier passes but whose keyed MAC
  fails is rejected as unauthenticated; open falls back to the other superblock
  candidate, and if none authenticates the error is
  `Corrupt("superblock authentication failed")`.
- A v2 superblock cannot be opened with a plaintext call and vice versa.

The unkeyed trailing SHA-256 is not a security boundary; authenticity comes
from `superblock_mac`. A file-level attacker who cannot produce a valid MAC
cannot raise `nonce_high_water`, change the checkpoint pointer/hash, or forge a
newer generation. Whole-file rollback to an older coherent snapshot is still
possible; see section 6.4 and section 10.

## 4. Checkpoint

A checkpoint is a complete mapping snapshot written to the inactive slot. The
active slot is named by the superblock. Slot A/B alternating prevents a
partially written checkpoint from replacing the previous valid checkpoint. The
checkpoint is always identified by the superblock's `checkpoint_len` and
`checkpoint_hash`.

### 4.1 Version 1 checkpoint (plaintext stores only)

| Offset | Size | Field |
| ---: | ---: | --- |
| 0 | 8 | magic `HDB1CPK\0` |
| 8 | 2 | format version (`1`) |
| 10 | 2 | header length (`128`) |
| 12 | 4 | reserved (zero) |
| 16 | 8 | generation |
| 24 | 8 | last committed transaction ID |
| 32 | 16 | disk UUID |
| 48 | 8 | capacity blocks |
| 56 | 8 | run count |
| 64 | 8 | body length (`run_count * 24`) |
| 72 | 56 | reserved (zero) |
| 128 | variable | runs |
| end - 32 | 32 | SHA-256 over all preceding bytes |

A checkpoint with no runs is 160 bytes. `superblock.checkpoint_hash` equals the
trailing SHA-256.

### 4.2 Version 2 checkpoint (encrypted and authenticated)

The version-2 checkpoint is a 128-byte header followed by the AES-256-GCM
ciphertext of the runs body and its 16-byte tag:

| Offset | Size | Field |
| ---: | ---: | --- |
| 0 | 8 | magic `HDB1CPK\0` |
| 8 | 2 | format version (`2`) |
| 10 | 2 | header length (`128`) |
| 12 | 4 | reserved (zero) |
| 16 | 8 | generation |
| 24 | 8 | last committed transaction ID |
| 32 | 16 | disk UUID |
| 48 | 8 | capacity blocks |
| 56 | 8 | key epoch |
| 64 | 8 | plaintext body length (`16 + run_count * 24`) |
| 72 | 8 | checkpoint nonce sequence (nonzero) |
| 80 | 8 | ciphertext length (`plaintext body length + 16`) |
| 88 | 40 | reserved (zero) |
| 128 | variable | AES-256-GCM ciphertext of body || 16-byte tag |

The plaintext body is:

| Offset | Size | Field |
| ---: | ---: | --- |
| 0 | 8 | run count |
| 8 | 8 | runs byte length (`run_count * 24`) |
| 16 | variable | runs |

Run entries are 24 bytes each, identical in both versions:

| Offset | Size | Field |
| ---: | ---: | --- |
| 0 | 8 | first LBA |
| 8 | 8 | first physical block |
| 16 | 4 | block count (nonzero) |
| 20 | 4 | reserved (zero) |

Runs are sorted by LBA, non-overlapping, in range, and map distinct physical
blocks. The decoder merges adjacent LBA/physical pairs only during serialization.

The v2 checkpoint's GCM nonce and AAD are in section 6.2. The full encrypted
image (header + ciphertext + tag) is hashed with unkeyed SHA-256 and that hash
is stored in `superblock.checkpoint_hash`; on load the header identity fields
(UUID, key epoch) are checked first, the ciphertext/tag is authenticated with
the key, and the full-image hash is compared afterwards. Header metadata
(generation, last txn, capacity, plaintext length, sequence) is bound through
the AAD, so tampering with it fails authentication. The run list is never
stored in plaintext on disk.

## 5. Journal

The journal is a sequence of committed transactions starting at `journal_offset`.
Runtime writes append at the current used offset. There is no wrap within a
generation: if the next transaction does not fit, the store checkpoints first.
After checkpoint the append offset returns to zero; stale bytes beyond the new
records belong to older generations and are ignored by recovery.

Each record has a 64-byte header (the header version field remains `1` in both
store versions):

| Offset | Size | Field |
| ---: | ---: | --- |
| 0 | 4 | magic `HDJ1` |
| 4 | 2 | format version (`1`) |
| 6 | 1 | kind: `1` data, `2` commit |
| 7 | 1 | flags: `0` plaintext payload, `0x01` encrypted payload (`JOURNAL_FLAG_ENCRYPTED`) |
| 8 | 8 | generation |
| 16 | 8 | transaction ID |
| 24 | 4 | payload length |
| 28 | 4 | reserved (zero) |
| 32 | 32 | SHA-256 over header bytes `0..32` and the on-disk payload |
| 64 | variable | payload |

A transaction is two adjacent records: **DATA** followed by **COMMIT**. A
transaction is committed only after both records are written and the journal is
synced. Recovery applies a transaction only if both headers, both checksums, the
generation, transaction ID, operation count, and data-record checksum agree.

### 5.1 Plaintext transaction payload (v1, and v2 before encryption)

DATA payload plaintext:

| Offset | Size | Field |
| ---: | ---: | --- |
| 0 | 4 | operation count (nonzero) |
| 4 | variable | operations |

Each operation starts with a 20-byte header and may be followed by data:

| Offset | Size | Field |
| ---: | ---: | --- |
| 0 | 1 | kind: `1` write, `2` trim |
| 1 | 1 | flags (zero) |
| 2 | 2 | reserved (zero) |
| 4 | 8 | first LBA |
| 12 | 4 | block count (nonzero) |
| 16 | 4 | data length; writes exactly `count * 4096`, trims `0` |
| 20 | variable | write data |

COMMIT payload plaintext (48 bytes): `data_txn_id u64`, `op_count u32`,
reserved `u32`, and the DATA record's 32-byte SHA-256 (over the plaintext DATA
payload in the logical transaction encoding).

`decode_txn` validates the operation count against the remaining payload
(`op_count <= remaining / 20`) before allocating its operation vector.

### 5.2 Encrypted journal payload (v2)

For a format-v2 store, both the DATA record payload and the COMMIT record
payload are encrypted before the journal record is built. On disk each record's
payload is:

```text
[ record_sequence: u64 LE (nonzero monotonic store sequence) ]
[ AES-256-GCM ciphertext of plaintext payload || 16-byte tag ]
```

- `header.flags = 0x01` (`JOURNAL_FLAG_ENCRYPTED`), `payload_len` is the
  encrypted length (plaintext length + 8 + 16).
- The header SHA-256 covers the header prefix and the encrypted payload.
- DATA plaintext is the encoded operation list (section 5.1).
- COMMIT plaintext is the 48-byte commit payload referencing the DATA
  transaction's ID, op count, and SHA-256 of the DATA plaintext.
- A v2 store requires the encrypted flag on every record it accepts; a v1 store
  requires plaintext payloads.
- Two new sequences (one for DATA, one for COMMIT) are reserved and persisted
  before either payload is encrypted or written.

Journal nonce and AAD for v2 are defined in section 6.2.

### 5.3 Transaction ordering and recovery

Transaction IDs are strictly increasing. Recovery expects
`checkpoint.last_txn + 1`. Records with a different generation are stale and
stop the scan. A torn DATA/COMMIT, bad checksum, invalid range, or unexpected ID
after one or more valid transactions is treated as an incomplete tail: it is
not applied, later bytes are ignored, and `journal_tail_discarded` is reported.
For v2, any successfully authenticated DATA or COMMIT payload whose sequence is
read raises the recovery nonce high-water mark even if the transaction is later
discarded because its partner/commit is missing or invalid.

## 6. Format v2 encryption

Primitive: AES-256-GCM via the `hyperdrive-encryption` core (`aes-gcm` 0.10
with `argon2` 0.5, `hmac` 0.12 + `sha2` for keyed MACs, and `subtle` for
constant-time comparison). No custom cipher is used.

### 6.1 Key and verifier

- Key length: 32 bytes (AES-256).
- Password mode: `derive_password_key(password, salt)` runs Argon2id (default
  `argon2` parameters) with the 32-byte per-store salt from the superblock.
  The derived key is used directly as the AES-256-GCM store key (epoch 1).
- Raw-key mode: `create_encrypted_with_key`/`open_encrypted_with_key` take a
  32-byte key and a caller-supplied nonzero salt.
- Verifier: `derive_key_verifier(key, disk_uuid, salt, key_epoch)` =
  `SHA-256("HDX-KEY-VERIFIER-V1" || key || disk_uuid || salt || key_epoch_le)`.
  It is compared in constant time; mismatch returns `WrongKey`. It detects a
  wrong key early; it is not a substitute for GCM/MAC authentication.

### 6.2 Nonces and AAD

Nonces are 12 bytes produced by `derive_nonce`, `derive_journal_nonce`, and
`derive_checkpoint_nonce` in the `hyperdrive-encryption` core: SHA-256 over a
domain string, the length-prefixed 16-byte disk UUID, an index field, key
epoch, and the monotonic 64-bit sequence, truncated to 12 bytes.

- **Store-wide sequence allocator:** all v2 encryption records (data slots,
  journal DATA/COMMIT payloads, checkpoints) draw a nonzero sequence from one
  store-wide counter starting at 1. Sequences are reserved in durable batches of
  65,536; allocation fails closed if the next sequence is not covered by the
  persisted reservation (section 7).
- **Data slot:** domain `HDX-BLOCK-NONCE-V1`, prefix = 16-byte disk UUID,
  index = LBA, key epoch, `write_sequence`.
  AAD = `"HDX-BLOCK-AAD-V1"` || disk UUID (16) || LBA (u64 LE) || block length
  (4096, u32 LE) || key epoch (u64 LE) || format version (2, u32 LE) || sequence
  (u64 LE).
- **Journal:** domain `HDX-JOURNAL-NONCE-V1`, prefix = disk UUID, `record_index`
  (`1` for DATA, `2` for COMMIT), key epoch, `record_sequence`.
  AAD = `"HDX-JOURNAL-AAD-V1"` || disk UUID (16) || kind (1 DATA, 2 COMMIT) ||
  generation (u64 LE) || txn_id (u64 LE) || key epoch (u64 LE) || sequence
  (u64 LE).
- **Checkpoint:** domain `HDX-CHECKPOINT-NONCE-V1`, prefix = disk UUID, key
  epoch, `checkpoint_sequence`.
  AAD = `"HDX-CHECKPOINT-AAD-V1"` || disk UUID (16) || key epoch (u64 LE) ||
  generation (u64 LE) || last_txn (u64 LE) || capacity blocks (u64 LE) ||
  plaintext length (u64 LE) || sequence (u64 LE).
- **Superblock:** keyed HMAC-SHA256 (not a GCM nonce), domain
  `"HDX-SUPERBLOCK-MAC-V1"`, over bytes `0..228` (section 3).

### 6.3 Data slot (4120 bytes)

```text
offset 0   [ write_sequence: u64 LE, nonzero monotonic store sequence ]
offset 8   [ AES-256-GCM ciphertext of 4096-byte plaintext block || 16-byte tag ]
```

Decryption reads the sequence, derives the data nonce/AAD for the logical LBA
being read, and rejects any authentication failure with
`StoreError::Encryption`. A decrypted block that is not 4096 bytes is rejected.
Unwritten LBAs still read as all-zero bytes without touching the data region.

### 6.4 Security properties and residual limitations

- Confidentiality and integrity of written data blocks, journal payloads, and
  checkpoint run lists at rest rely on AES-256-GCM. A wrong password/key or
  corrupted ciphertext is rejected, never silently zero-filled.
- Superblock metadata, including `nonce_high_water`, the active checkpoint
  pointer/hash, geometry, and encryption fields, is authenticated with a keyed
  HMAC-SHA256. A file-level attacker without the key cannot forge a newer
  superblock or raise/lower the persisted reservation.
- Nonce uniqueness no longer relies on birthday-bound random values: the same
  store key sees strictly increasing sequences from one monotonic allocator, and
  a reservation is persisted and synced in both superblocks before any sequence
  in it encrypts data. Recovery resumes above the highest sequence observed in
  any authenticated superblock, either authenticated checkpoint slot, or any
  successfully decrypted journal payload (including discarded tails).
- **Residual rollback limitation:** there is no trusted external monotonic
  state. An attacker who can replace the *entire* file (both superblocks,
  checkpoints, and journal) with an older coherent snapshot can roll the store
  back to that snapshot, including its nonce state. Likewise, rolling back the
  superblocks to generation `G` while an older generation-`G` journal is still
  present can replay leftover journal records from that generation (existing
  generation-tag behavior); this is bounded by what is present on disk and is
  detected only insofar as it changes data. Full protection would require an
  external anti-rollback anchor (TPM/secure storage or remote monotonic state).
- No online rekeying, key rotation, or format migration path is implemented for
  existing v2 files; all sequences advance monotonically under the initial key
  epoch. Key rotation would require a new epoch, a new key, and a migration
  path.
- `create_internal` does not remove a partial file if creation fails midway;
  some creation write steps are not individually `sync_data()`-separated.
- `android/jni`, `android/server`, and `android/app` still open v1 stores; the
  v2 path is exercised by storage-engine tests and the Windows service vault.

## 7. Write and checkpoint ordering

Normal journal-durable write:

0. Before any encryption, `reserve_nonces(2)` ensures the next two sequences are
   covered by a durable reservation. If not, the superblocks are re-signed with
   the new high-water mark and synced (A then B) before any ciphertext is
   produced. On a freshly opened store, the allocator fails closed until this
   first post-open reservation is persisted.
1. Validate alignment, range, and transaction size.
2. If needed, checkpoint to make room.
3. Build DATA/COMMIT payloads (encrypting each payload in v2 with its reserved
   sequence). Write DATA, write COMMIT, `fsync` the journal.
4. Acknowledge the transaction and expose the write through the in-memory
   overlay.

FUA/data-durable write performs the same steps and then a checkpoint before
returning.

Create of a v2 store:

1. Reserve 65,536 sequences in memory and persist both signed superblocks with
   `nonce_high_water = 65536` (A then B), then `sync_data`.
2. Encrypt the seed checkpoint (consuming sequence 1) and write it to slot 0,
   then `sync_all`.

Checkpoint ordering:

1. Build the new mapping, allocating physical blocks for new overlay LBAs.
   Overwrites of already-mapped LBAs reuse their established physical block.
2. Serialize the runs, compute the projected checkpoint size, and verify it fits
   `C` (v2: `128 + 16 + runs * 24 + 16`).
3. For v2, reserve `overlay.len() + 1` sequences. The reservation high-water is
   persisted and synced in both signed superblocks before any sequence is used.
4. Write overlay data to the data region (plaintext 4096-byte slots in v1;
   encrypted 4120-byte slots in v2, consuming the first sequences of the
   reservation) and `fsync`.
5. Encrypt the checkpoint last (so it consumes the highest sequence of the
   reservation/generation), then write it to the inactive slot and `fsync`.
6. Build both superblocks with generation `G+1`, the new `checkpoint_len`, the
   new `checkpoint_hash` (v2: SHA-256 of the full encrypted checkpoint image),
   and the reservation high-water mark; sign both superblocks (v2 HMAC), write
   A then B, and `fsync`.
7. Clear the in-memory overlay and reset the journal append offset to zero.

Until step 6 is durable, the old superblock pair (with its lower high-water
mark), old checkpoint, and journal remain sufficient to recover. Data overwritten
in place during step 4 is still present in the committed journal. After step 6,
older-generation journal bytes are ignored. A crash between the nonce-reservation
write and the checkpoint leaves the high-water mark advanced, which only burns
sequences and is safe.

## 8. Open and recovery

1. Open the image read-write, acquire the process and OS exclusive lock, and
   verify the minimum size. Decode every superblock (A and B) that passes the
   unkeyed checksum/structure validation and record its format version.
2. Select candidates matching the requested mode (v1 via `open`, v2 via
   `open_encrypted*`) and sort them by `(generation descending,
   nonce_high_water descending)`. If none match, return `Encrypted`,
   `NotEncrypted`, or `Corrupt("no valid superblock")`.
3. For each candidate: verify exact image length for its geometry. For v2,
   derive/verify the key against the constant-time verifier (wrong key is
   remembered and tried on the other candidate; if all valid candidates fail
   the verifier the result is `WrongKey`), then verify the keyed superblock MAC
   (failure rejects the candidate; if no candidate authenticates the final
   error is `Corrupt("superblock authentication failed")`).
4. For v2, compute the recovery high-water mark as the maximum of:
   - `nonce_high_water` of the selected superblock;
   - `nonce_high_water` of every other superblock whose keyed MAC verifies under
     the store key;
   - the checkpoint sequence of every checkpoint slot that authenticates under
     the key;
   - every nonce sequence in successfully decrypted (authenticated) journal
     DATA/COMMIT payloads, including records in a discarded/incomplete tail.
   Resume the in-memory allocator at `high_water + 1` with the reservation set
   to `high_water`, so it fails closed until a new reservation is persisted.
5. Load the active checkpoint named by the superblock: for v2 decrypt/verify the
   checkpoint (AAD-bound identity), check the full-image SHA-256 against
   `checkpoint_hash`, then check generation, last transaction, capacity, and
   disk UUID. For v1 decode the plaintext checkpoint and check its trailing
   hash and the same metadata. A checkpoint failure falls back to the other
   superblock candidate.
6. Build the logical-to-physical map and reject duplicate physical references.
7. Scan the journal from offset zero in transaction-ID order, requiring the
   generation to match; decrypt payloads for v2 (envelope+payload SHA-256 is
   verified first, then GCM/AAD authentication; authentication failures are
   treated as invalid records/tail). Track the maximum sequence from every
   authenticated payload and raise the allocator/resume state accordingly.
8. Apply committed TRIM operations to the map and keep committed writes in an
   overlay backed by the journal.
9. Stop at the first stale, incomplete, or invalid tail; never reconstruct
   uncommitted data.
10. Report generation, recovered transaction count, replayed bytes, and tail
    status.

Recovery does not silently format, truncate the image, or claim uncommitted
writes. A later flush checkpoints recovered journal state.

## 9. TRIM

TRIM is journal-durable and idempotent. It removes the logical mapping and any
pending overlay data immediately after commit. The old extent remains referenced
by the previous checkpoint until a new checkpoint is durable; only then can the
physical block be reused. Recovery replays committed TRIM records. The engine
does not currently hole-punch freed physical slots to return space to the
filesystem.

## 10. Failure limits and current scope

- A store with a valid journal but a full checkpoint slot reports `MetadataFull`
  and keeps accepting reads; the caller must flush after freeing metadata or
  increase capacity in a future format/version.
- The current map is per-block in memory and checkpoint runs are fixed 24 bytes.
  Fragmentation limits are therefore tied to `C`; this is not an unbounded
  production allocator.
- Free-space reserve and Android storage-provider selection are application
  responsibilities; the engine does not query Android free space.
- Sparse-file behaviour and power-cut durability must still be tested on named
  Android devices, filesystems, and fuzzed media.
- v2 protects against tampering with individual metadata pieces (a forged
  superblock, checkpoint, or record is rejected), but cannot detect a complete
  coherent rollback of the whole image without an external trusted monotonic
  counter. There is no key rotation/migration, and the Windows vault's DPAPI or
  password key remains a single point of loss if forgotten.
- Any incompatible layout change requires a new format version and migration
  plan.
