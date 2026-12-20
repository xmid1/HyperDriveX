# HyperDrive Block Store — On-Disk Format (v1 plaintext, v2 encrypted)

Status: **IMPLEMENTED and TESTED in `android/storage-engine` Rust tests (v1 and
v2).** Format v2 is used by the Windows service local vault
(`windows/service/src/vault.rs`) and, for new stores, wired through
`android/jni` and the Android app's Keystore-wrapped volume-key flow (Kotlin/Java
uncompiled and device-untested here); existing legacy plaintext-v1 stores still
open unencrypted with no automatic migration. No Android device/power-cut test
has been run. The storage core also provides optional external monotonic rollback
anchor constructors (`RollbackAnchor` / `AnchorFile` reference), whole-store
key-epoch rekey for format v2 (`rekey_with_key` / `rekey_with_password`),
RAII cleanup of failed creation/rekey temp files, and test-only write/sync
fault injection. Power-cut tests in this environment use process exit,
fault-injection hooks, and on-disk corruption simulation; they are not device
power-cut tests.

Date: 2026-12-20 (earlier format notes dated 2026-12-18)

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
  and a keyed-MAC-authenticated superblock;
- optional external monotonic rollback anchor integration (`RollbackAnchor`
  trait, `AnchorFile` reference, and anchored create/open variants);
- **format v2:** whole-store rekey to a new key epoch with a fresh salt/verifier
  and a new nonce reservation, written to a same-directory temp file and
  atomically renamed over the store file;
- RAII cleanup of failed creation/rekey temporary files and test-only
  write/sync fault injection.

| Version | Creation | Open | At rest |
| --- | --- | --- | --- |
| 1 | `Store::create` or `create_with_anchor` | `Store::open` or `open_with_anchor` | plaintext |
| 2 | `Store::create_encrypted(password, ...)` / `create_encrypted_with_key(key, ...)` and `create_encrypted_with_anchor` / `create_encrypted_with_key_and_anchor` | `Store::open_encrypted(password, ...)` / `open_encrypted_with_key(key, ...)` and `open_encrypted_with_anchor` / `open_encrypted_with_key_and_anchor` | AES-256-GCM |

`Store::open` rejects a v2 file with `StoreError::Encrypted`;
`Store::open_encrypted*` rejects a v1 file with `StoreError::NotEncrypted`.
A wrong password/key fails the constant-time key-verifier check and returns
`StoreError::WrongKey` before journal, checkpoint, or data decryption is
attempted. Encrypted stores expose `rekey_with_key` and `rekey_with_password`
to advance the key epoch atomically (section 7.4).

Neither version provides online capacity growth, snapshots, SAF picker support,
format migration, or multi-store aggregation. Version 1 layout is unchanged and
remains readable. The legacy in-memory `KeyHierarchy`/`Vault` helpers in
`windows/encryption::legacy` use an unrelated HKDF-SHA256 epoch derivation for
tests and are not part of this on-disk format.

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
| 144 | 8 | key epoch (nonzero; initial epoch is `1`, advances on rekey) |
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
- Rekey: `rekey_with_key` / `rekey_with_password` choose a fresh random 32-byte
  salt, set `key_epoch = old_epoch + 1`, derive the new key (raw key, or
  Argon2id from the new password and fresh salt), and compute a new verifier
  bound to the disk UUID, fresh salt, and new epoch. Old-key opens of the
  renamed store fail with `WrongKey`. The nonce sequence allocator continues
  above the old persisted reservation high-water mark rather than resetting, so
  the new epoch's key never reuses a `(epoch, sequence)` pair from the old key.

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
- **External rollback anchor (implemented as an optional API):** callers that
  need whole-file rollback detection can pass a `RollbackAnchor` to the
  `*_with_anchor` create/open constructors. The anchor stores an
  `AnchorRecord { disk_uuid, generation, last_txn, nonce_high_water }` outside
  the store file; on open, a missing anchor, a different disk UUID, or any
  recovered field lower than the anchored field returns `AnchorMismatch` or
  `RollbackDetected` (section 8), and forward progress updates the anchor to the
  recovered tuple. `AnchorFile` is a reference file implementation (84-byte
  `HDXANCH1` record with a SHA-256 checksum, temp-file write + `sync_all` +
  rename), not a hardware root of trust: it only helps when the anchor file
  itself is outside the attacker's rollback domain. Rolling back the store and
  its anchor together remains undetected, and the Windows vault does not use an
  anchor by default. TPM/secure-element/remote monotonic storage would be
  required for a real hardware-rooted guarantee.
- **Rekey updates the whole store image:** `rekey_with_key` /
  `rekey_with_password` rewrite every mapped block and the checkpoint into a
  fresh temp file under a new epoch/key/salt/verifier, sync it, and atomically
  rename it over the store file (section 7.4). This is a whole-file operation
  requiring free space in the same directory and exclusive ownership of the
  store; it is not an in-place key-rotation record log, and it is not wired to
  the Windows vault, Android JNI, server, or app (unanchored v2 create/open is
  wired on Android; anchors/rekey are not). Format migration remains
  unimplemented.
- Leftover older-generation journal bytes after a superblock rollback remain
  bounded by what is present on disk and by generation-tag checks: a rolled-back
  generation-`G` superblock can replay leftover generation-`G` journal records
  present on disk, and only changes to data expose that replay. There is no
  hardware monotonic counter in the default deployment.
- Failed creation and failed rekey cleanup: creation/rekey use a `PendingFile`
  RAII guard that closes its file handle (required on Windows) and removes the
  partial/temp file when an error occurs before the durable commit point; the
  guard is disarmed only after durable creation writes (and anchor storage for
  anchored creation) or after the rekey rename. Creation writes and syncs are
  individually ordered (section 7). This is process-level cleanup, not an
  on-disk recovery protocol for a power loss during creation.
- `android/jni` and `android/app` wire unanchored v2 create/open/status for new
  stores (with a Keystore-wrapped random volume key; no anchor or rekey calls),
  while existing legacy v1 stores still open unencrypted with no automatic
  migration; `android/server` does not pass keys or choose store mode itself.
  Anchors and rekey are exercised by storage-engine tests (and v2 by the
  Windows service vault) and remain unwired in Android.

## 7. Write and checkpoint ordering

Normal journal-durable write:

0. Before any encryption, `reserve_nonces(2)` ensures the next two sequences are
   covered by a durable reservation. If not, both signed superblocks are written
   and synced (`A` + `sync_data`, then `B` + `sync_data`) before any ciphertext
   is produced; the in-memory reservation is raised only after both writes, and
   an optional rollback anchor is updated. On a freshly opened store, the
   allocator fails closed until this first post-open reservation is persisted.
1. Validate alignment, range, and transaction size.
2. If needed, checkpoint to make room.
3. Build DATA/COMMIT payloads (encrypting each payload in v2 with its reserved
   sequence). Write DATA, write COMMIT, `sync_data` the journal.
4. Apply the operations, expose the write through the in-memory overlay, and
   update the optional external rollback anchor to the new transaction ID.

FUA/data-durable write performs the same steps and then a checkpoint before
returning. Anchor storage errors are propagated to the caller; the store's
journal/superblock update is already durable at that point, and the anchor stays
behind only in the sense that a later operation or open forward-updates it.

Create of a plaintext/v1 or v2 store (all under a `PendingFile` cleanup guard):

1. For anchored creation, load the anchor first and reject an already-present
   record with `AnchorMismatch` before creating the store file.
2. Open the target with `create_new`, acquire file and process locks, and set
   the final image length. For v2, reserve 65,536 sequences in memory and
   encrypt the seed checkpoint (consuming sequence 1).
3. Write the seed checkpoint to slot 0, then `sync_data`.
4. Write the signed superblock to A, then `sync_data`.
5. Write the signed superblock to B, then `sync_all`.
6. For anchored creation, store the initial anchor record `(generation=1,
   last_txn=0, nonce_high_water)` and only then disarm the `PendingFile` guard.
   Any earlier error closes the handle and removes the partial store file
   (subject to OS/filesystem behavior; not a power-loss recovery protocol).

Checkpoint ordering:

1. Build the new mapping, allocating physical blocks for new overlay LBAs.
   Overwrites of already-mapped LBAs reuse their established physical block.
2. Serialize the runs, compute the projected checkpoint size, and verify it fits
   `C` (v2: `128 + 16 + runs * 24 + 16`).
3. For v2, reserve `overlay.len() + 1` sequences. Each signed superblock with
   the new reservation high-water mark is written and synced (`A` + `sync_data`,
   `B` + `sync_data`) before any sequence is used; the optional anchor is
   updated.
4. Write overlay data to the data region (plaintext 4096-byte slots in v1;
   encrypted 4120-byte slots in v2, consuming the first sequences of the
   reservation) and `sync_data`.
5. Encrypt the checkpoint last (so it consumes the highest sequence of the
   reservation/generation), then write it to the inactive slot and `sync_data`.
6. Build both superblocks with generation `G+1`, the new `checkpoint_len`, the
   new `checkpoint_hash` (v2: SHA-256 of the full encrypted checkpoint image),
   and the reservation high-water mark; sign both superblocks (v2 HMAC), write
   A + `sync_data`, then B + `sync_data`.
7. Clear the in-memory overlay, reset the journal append offset to zero, and
   update the optional external anchor to the new generation/high-water mark.

Until step 6 is durable, the old superblock pair (with its lower high-water
mark), old checkpoint, and journal remain sufficient to recover. Data overwritten
in place during step 4 is still present in the committed journal. After step 6,
older-generation journal bytes are ignored. A crash between the nonce-reservation
write and the checkpoint leaves the high-water mark advanced, which only burns
sequences and is safe. The test-only fault-injection hooks in `file_io.rs`
(`fault::scope`, `push_write`, `fail_sync_data_after`, `fail_sync_all_after`)
exercise failed/torn writes and failed syncs at these boundaries; they do not
simulate real power loss.

### 7.4 Rekey ordering (format v2)

`rekey_with_key` / `rekey_with_password` rewrite the entire encrypted store
image into a same-directory temp file and atomically rename it over the store:

1. Preconditions: encrypted store (`NotEncrypted` for v1), valid 32-byte key
   (`Encryption` before any state mutation), and a valid new password. Compute a
   fresh 32-byte salt, `new_epoch = old_epoch + 1`, new key, and new verifier.
2. Recompute the complete mapping from `mapping` plus overlay-only LBAs
   (trimmed LBAs stay unmapped). Serialize runs and check the projected
   checkpoint size against `C` (`MetadataFull` before touching disk). Allocate
   any new physical blocks (`OutOfPhysicalSpace` if exhausted). Allocation is
   outside the store file and disappears on failure.
3. Prepare a new nonce context: sequences resume above the old persisted
   reservation high-water mark (never reset), with a new reservation covering
   `old_reserved_high + mapped_count + 1` rounded up to the 65,536-sequence
   batch boundary (`new_high`). New data slots consume the first
   `mapped_count` sequences and the new checkpoint consumes the next one, so
   the checkpoint carries the highest sequence of the new generation.
4. Create a new temp file in the same directory (`create_new`, name derived from
   the store file name plus a temp suffix), acquire its file lock under a
   `PendingFile` guard, and set the final image length.
5. For every mapped LBA, take plaintext from the overlay when present, otherwise
   read and decrypt the old slot with the old key; encrypt with the new key and
   write to the mapped slot in the temp file. Then `sync_data` the temp file.
6. Encrypt the checkpoint (generation `old_generation + 1`, `last_txn`
   preserved, active slot 0) with the new key, check its length against `C`,
   write it to slot 0, then `sync_data`.
7. Build and sign both new superblocks (new header/epoch/salt/verifier,
   `nonce_high_water = new_high`, slot 0), write A + `sync_data`, then B +
   `sync_data`.
8. Rename the temp file over the canonical store path (Windows rename-over-open
   is exercised by tests), best-effort sync the parent directory on Unix, swap
   the open handle and in-memory state (new mapping, generation, slot 0, empty
   overlay, journal offset 0, clean flag), and update the optional anchor to the
   new generation. If the anchor update fails after rename, the new file is
   already active and the error is returned; a later open/open-with-anchor
   forward-updates the older anchor.
9. On any failure before step 8's rename, the RAII guard closes and removes the
   temp file and the original store file and in-memory state are untouched.
   Temp-file cleanup and atomic directory rename semantics are not yet tested on
   a real Android device or under actual power loss.

## 8. Open and recovery

1. Open the image read-write, acquire the process and OS exclusive lock, and
   verify the minimum size. If an external anchor was supplied, load it after
   acquiring the locks; a missing record returns `AnchorMismatch` (an anchored
   store cannot be opened without its anchor). Decode every superblock (A and B)
   that passes the unkeyed checksum/structure validation and record its format
   version.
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
11. If an external anchor was supplied, validate the recovered state against
    its `AnchorRecord`: disk UUID mismatch returns `AnchorMismatch`; a recovered
    `generation`, `last_txn`, or `nonce_high_water` lower than the anchored value
    returns `RollbackDetected` (all three are checked; any lower field trips it).
    If any field is ahead, store the recovered tuple forward to the anchor
    before returning, so normal progress (including clean reopens after
    journal replay or rekey) advances the anchor. An equal tuple performs no
    anchor write. Anchor store failures are returned as errors.

Recovery does not silently format, truncate the image, or claim uncommitted
writes. A later flush checkpoints recovered journal state. Anchored open
detection only works while the anchor state itself is outside the store's
rollback domain (section 6.4).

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
  counter. Optional anchored APIs and the `AnchorFile` reference exist, but the
  reference is a checksummed file (not a hardware root of trust), the Windows
  vault does not use an anchor by default, and no format migration path exists.
  Key rotation exists as the whole-file atomic rekey in section 7.4; the Windows
  vault's DPAPI or password key remains a single point of loss if forgotten.
- Any incompatible layout change requires a new format version and migration
  plan.

## 11. External rollback anchor reference

`RollbackAnchor` is a `Debug + Send + Sync` trait with:

```text
fn load(&self) -> Result<Option<AnchorRecord>, StoreError>
fn store(&self, record: &AnchorRecord) -> Result<(), StoreError>
```

Implementations must persist records atomically and durably. `load` returns
`Ok(None)` only when no record has ever been stored. `AnchorRecord` carries
`disk_uuid: [u8; 16]` (nonzero), `generation: u64` (nonzero), `last_txn: u64`,
and `nonce_high_water: u64`.

`AnchorFile` is the reference file implementation. Its record is exactly
`ANCHOR_RECORD_LEN = 84` bytes:

| Offset | Size | Field |
| ---: | ---: | --- |
| 0 | 8 | magic `HDXANCH1` |
| 8 | 2 | version (`1`, LE u16) |
| 10 | 2 | reserved (zero) |
| 12 | 16 | disk UUID (nonzero) |
| 28 | 8 | generation (nonzero, LE u64) |
| 36 | 8 | last transaction ID (LE u64) |
| 44 | 8 | `nonce_high_water` (LE u64) |
| 52 | 32 | SHA-256 over bytes `0..52` |

`AnchorFile::store` writes the encoded record to a uniquely named temp file in
the anchor's parent directory (`create_new`), `sync_all`s it, renames it over
the anchor path, and best-effort `sync_all`s the parent directory on Unix; a
temp-path guard removes the temp file if writing fails before rename. Decoding
rejects wrong length, magic, version, nonzero reserved bytes, all-zero disk
UUID, zero generation, and checksum mismatch. Corruption or I/O errors propagate
as `StoreError::Corrupt`/`StoreError::Io`. As noted in section 6.4, this file is
a convenient reference and concurrency/rollback aid, not hardware-backed
anti-rollback.
