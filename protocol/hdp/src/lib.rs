//! HyperDrive Protocol (HDP) v1.
//!
//! This crate is the normative Rust implementation of the HDP v1 wire format and
//! a sans-I/O session state machine. It intentionally contains no transport or
//! storage logic. The session module includes an optional proposed AUTH
//! transcript (HMAC-SHA-256 over caller-supplied key/challenge material), while
//! TLS, pairing, and key custody live in separate crates.
//!
//! Design rules enforced here:
//! - Every field is length checked before use.
//! - No unsafe code.
//! - Decoding is fallible and never allocates based on an unchecked length.
//! - CRC32C detects accidental corruption; it is not authentication.
//! - Unknown versions, message types, flags, and reserved bits are rejected.
//! - Session engines take monotonic timestamps and never read a system clock.
//! - Session IDs and nonces are supplied by the platform, not generated here.

#![forbid(unsafe_code)]

pub mod codec;
pub mod error;
pub mod header;
pub mod message;
pub mod payload;
pub mod session;

pub use codec::{decode_frame, encode_frame, Frame, FrameDecoder, MAX_FRAME_LEN};
pub use error::ProtocolError;
pub use header::{Header, HEADER_LEN};
pub use message::{Direction, Flags, MessageType};
pub use payload::*;

/// Frame magic: ASCII "HDPX".
pub const MAGIC: [u8; 4] = *b"HDPX";

/// The only protocol major version described by this crate.
pub const PROTOCOL_VERSION: u8 = 1;

/// Largest permitted payload in a single frame (4 MiB).
///
/// Transports may negotiate a smaller limit during HELLO. Payloads larger
/// than the negotiated limit must be split into multiple HDP operations.
pub const MAX_PAYLOAD_LEN: u32 = 4 * 1024 * 1024;

/// Smallest payload limit a peer may advertise.
pub const MIN_NEGOTIATED_PAYLOAD: u32 = 512;

/// Default logical block size exposed to Windows.
pub const DEFAULT_BLOCK_SIZE: u32 = 4096;

/// Smallest supported logical block size.
pub const MIN_BLOCK_SIZE: u32 = 512;

/// Largest supported logical block size.
pub const MAX_BLOCK_SIZE: u32 = 64 * 1024;

/// Maximum number of blocks in one BLOCK_READ or BLOCK_WRITE operation.
pub const MAX_REQUEST_BLOCKS: u32 = 8192;
