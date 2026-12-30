//! HyperDrive X Windows service.
//!
//! This crate contains two layers:
//!
//! * the legacy [`legacy::Service`] combining the Windows cache core with the
//!   in-memory encryption vault (kept for API compatibility and tests), and
//! * the production service runtime: DPAPI-protected identity, paired-server
//!   registry, pinned TLS HDP connection management, local loopback control
//!   API, encrypted format-v2 local vault, and the versioned IOCTL driver
//!   bridge.
//!
//! The `hyperdrive-service` binary hosts the runtime as a Windows Service (or
//! in `--console` mode for development and diagnostics).

pub mod config;
pub mod control_server;
pub mod driver_bridge;
#[cfg(windows)]
pub mod driver_ioctl;
pub mod error;
pub mod identity;
pub mod iscsi;
pub mod legacy;
pub mod logging;
pub mod paired;
pub mod pairing;
pub mod present_monitor;
pub mod runtime;
pub mod vault;

pub use config::{ServiceConfig, ServicePaths};
pub use control_server::{ControlServer, ControlServerConfig};
pub use error::ServiceError;
pub use iscsi::ServiceIscsiBackend;
pub use runtime::Runtime;
pub use vault::{VaultCreateParams, VaultKeyMode, VaultManager, VaultWriteOutcome};
