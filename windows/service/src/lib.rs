//! HyperDrive X Windows service.
//!
//! This crate contains two layers:
//!
//! * the original synthetic [`Service`] combining the Windows cache core with
//!   the in-memory encryption vault (kept for API compatibility and tests),
//!   and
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
pub mod logging;
pub mod paired;
pub mod pairing;
pub mod runtime;
pub mod vault;

use hyperdrive_cache::{Cache, CacheError};
use hyperdrive_encryption::{KeyHierarchyError, Vault};

pub use config::{ServiceConfig, ServicePaths};
pub use control_server::{ControlServer, ControlServerConfig};
pub use error::ServiceError;
pub use iscsi::ServiceIscsiBackend;
pub use runtime::Runtime;
pub use vault::{VaultCreateParams, VaultKeyMode, VaultManager, VaultWriteOutcome};

/// A service that combines the Windows read/write-back cache with a vault.
#[derive(Debug)]
pub struct Service {
    cache: Cache,
    vault: Vault,
}

impl Service {
    pub fn new(cache: Cache, vault: Vault) -> Self {
        Self { cache, vault }
    }

    pub fn get_read(&self, lba: u64, block_count: u64) -> Option<Vec<u8>> {
        self.cache.get_read(lba, block_count)
    }

    pub fn put_read(
        &mut self,
        lba: u64,
        block_count: u64,
        data: Vec<u8>,
    ) -> Result<(), CacheError> {
        self.cache.put_read(lba, block_count, data)
    }

    pub fn insert_write(
        &mut self,
        id: u64,
        lba: u64,
        block_count: u64,
        data: Vec<u8>,
        durable: bool,
    ) -> Result<(), CacheError> {
        self.cache.insert_write(id, lba, block_count, data, durable)
    }

    pub fn flush(&mut self) -> Vec<u64> {
        self.cache.flush()
    }

    pub fn vault_data_key(&self, epoch: u64) -> Result<&[u8; 32], KeyHierarchyError> {
        self.vault.data_key(epoch)
    }
}
