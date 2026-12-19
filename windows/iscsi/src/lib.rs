//! In-house, zero-dependency iSCSI target for HyperDrive X.
//!
//! The target speaks the RFC 7143 protocol over TCP (loopback by default in
//! the service) so Windows' built-in iSCSI Initiator can attach a paired
//! Android phone's HDP block device as an ordinary SCSI disk without any
//! kernel driver or test-signing.
//!
//! The crate is deliberately independent of the service runtime: callers
//! implement [`BlockBackend`] and start an [`IscsiServer`]. Both Normal and
//! Discovery sessions, Login, SendTargets, SCSI command execution, R2T write
//! flows, CRC32C digests, task management, logout, and graceful shutdown are
//! implemented here.

#![forbid(unsafe_code)]

pub mod crc32c;
pub mod pdu;
pub mod scsi;
pub mod server;
pub mod text;

mod login;

pub use crc32c::crc32c;
pub use scsi::{BackendError, BlockBackend, Geometry};
pub use server::{IscsiServer, MetricsSnapshot, ServerConfig, ServerError};
