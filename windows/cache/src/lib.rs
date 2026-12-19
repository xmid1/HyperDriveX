//! Windows read cache and write-back cache semantics.

#![forbid(unsafe_code)]

use std::collections::BTreeMap;
use std::fmt;

/// Configuration for the Windows cache.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CacheConfig {
    pub max_read_entries: usize,
    pub max_write_back_entries: usize,
    pub block_size: u32,
}

impl CacheConfig {
    pub fn validate(&self) -> Result<(), CacheError> {
        if self.max_read_entries == 0 {
            return Err(CacheError::InvalidConfiguration(
                "max_read_entries must be nonzero",
            ));
        }
        if self.max_write_back_entries == 0 {
            return Err(CacheError::InvalidConfiguration(
                "max_write_back_entries must be nonzero",
            ));
        }
        if self.block_size == 0 {
            return Err(CacheError::InvalidConfiguration(
                "block_size must be nonzero",
            ));
        }
        Ok(())
    }
}

/// A cached read result.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReadEntry {
    pub lba: u64,
    pub block_count: u64,
    pub data: Vec<u8>,
}

/// A write-back cache entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WriteEntry {
    pub id: u64,
    pub lba: u64,
    pub block_count: u64,
    pub data: Vec<u8>,
    pub durable: bool,
}

/// Cache errors.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CacheError {
    InvalidConfiguration(&'static str),
    InvalidRequest(&'static str),
    DuplicateWrite(u64),
    WriteBackFull,
}

impl fmt::Display for CacheError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidConfiguration(reason) => {
                write!(formatter, "invalid cache configuration: {reason}")
            }
            Self::InvalidRequest(reason) => {
                write!(formatter, "invalid cache request: {reason}")
            }
            Self::DuplicateWrite(id) => {
                write!(formatter, "duplicate write id {id}")
            }
            Self::WriteBackFull => {
                formatter.write_str("write-back cache is full of unflushed writes")
            }
        }
    }
}

impl std::error::Error for CacheError {}

/// Sans-I/O Windows read cache and write-back cache.
#[derive(Debug)]
pub struct Cache {
    config: CacheConfig,
    read: BTreeMap<(u64, u64), ReadEntry>,
    write_back: BTreeMap<u64, WriteEntry>,
}

impl Cache {
    pub fn new(config: CacheConfig) -> Result<Self, CacheError> {
        config.validate()?;
        Ok(Self {
            config,
            read: BTreeMap::new(),
            write_back: BTreeMap::new(),
        })
    }

    fn validate_block_data(
        config: &CacheConfig,
        lba: u64,
        block_count: u64,
        data: &[u8],
    ) -> Result<(), CacheError> {
        if block_count == 0 {
            return Err(CacheError::InvalidRequest("block_count must be nonzero"));
        }
        if lba.checked_add(block_count).is_none() {
            return Err(CacheError::InvalidRequest("LBA range overflow"));
        }
        let expected = block_count
            .checked_mul(u64::from(config.block_size))
            .ok_or(CacheError::InvalidRequest("block count overflow"))?;
        let actual =
            u64::try_from(data.len()).map_err(|_| CacheError::InvalidRequest("data too large"))?;
        if actual != expected {
            return Err(CacheError::InvalidRequest(
                "data length does not match block count",
            ));
        }
        Ok(())
    }

    pub fn get_read(&self, lba: u64, block_count: u64) -> Option<Vec<u8>> {
        self.read
            .get(&(lba, block_count))
            .map(|entry| entry.data.clone())
    }

    pub fn put_read(
        &mut self,
        lba: u64,
        block_count: u64,
        data: Vec<u8>,
    ) -> Result<(), CacheError> {
        Self::validate_block_data(&self.config, lba, block_count, &data)?;
        let key = (lba, block_count);
        if !self.read.contains_key(&key) && self.read.len() >= self.config.max_read_entries {
            if let Some(oldest) = self.read.keys().next().copied() {
                self.read.remove(&oldest);
            }
        }
        self.read.insert(
            key,
            ReadEntry {
                lba,
                block_count,
                data,
            },
        );
        Ok(())
    }

    /// Removes cached reads whose LBA ranges overlap a newly written range.
    fn invalidate_reads(&mut self, lba: u64, block_count: u64) {
        let write_end = lba.saturating_add(block_count);
        self.read.retain(|_, entry| {
            let read_end = entry.lba.saturating_add(entry.block_count);
            read_end <= lba || write_end <= entry.lba
        });
    }

    pub fn insert_write(
        &mut self,
        id: u64,
        lba: u64,
        block_count: u64,
        data: Vec<u8>,
        durable: bool,
    ) -> Result<(), CacheError> {
        if self.write_back.contains_key(&id) {
            return Err(CacheError::DuplicateWrite(id));
        }
        Self::validate_block_data(&self.config, lba, block_count, &data)?;
        if self.write_back.len() >= self.config.max_write_back_entries {
            // Only entries already persisted to the backing store may be
            // evicted. Silently dropping an unflushed write would lose data.
            let evictable = self
                .write_back
                .iter()
                .find_map(|(entry_id, entry)| entry.durable.then_some(*entry_id));
            match evictable {
                Some(oldest_durable) => {
                    self.write_back.remove(&oldest_durable);
                }
                None => return Err(CacheError::WriteBackFull),
            }
        }
        self.write_back.insert(
            id,
            WriteEntry {
                id,
                lba,
                block_count,
                data,
                durable,
            },
        );
        self.invalidate_reads(lba, block_count);
        Ok(())
    }

    pub fn get_write(&self, id: u64) -> Option<WriteEntry> {
        self.write_back.get(&id).cloned()
    }

    pub fn flush(&mut self) -> Vec<u64> {
        let mut ids = Vec::new();
        for entry in self.write_back.values_mut() {
            if !entry.durable {
                entry.durable = true;
                ids.push(entry.id);
            }
        }
        ids.sort_unstable();
        ids
    }

    pub fn pending_write_ids(&self) -> Vec<u64> {
        self.write_back
            .values()
            .filter(|entry| !entry.durable)
            .map(|entry| entry.id)
            .collect()
    }

    pub fn durable_write_ids(&self) -> Vec<u64> {
        self.write_back
            .values()
            .filter(|entry| entry.durable)
            .map(|entry| entry.id)
            .collect()
    }
}
