//! Original synthetic service combining the Windows cache core with the
//! legacy in-memory encryption vault.
//!
//! Kept only for API compatibility and tests; the production runtime lives in
//! the top-level `runtime`, `vault`, `iscsi`, and control-server modules.

use hyperdrive_cache::{Cache, CacheError};
use hyperdrive_encryption::legacy::{KeyHierarchyError, Vault};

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
