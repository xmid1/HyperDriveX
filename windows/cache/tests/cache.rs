#![allow(clippy::unwrap_used)]

use hyperdrive_cache::{Cache, CacheConfig, CacheError};

fn config() -> CacheConfig {
    CacheConfig {
        max_read_entries: 1,
        max_write_back_entries: 1,
        block_size: 4,
    }
}

#[test]
fn config_validation_rejects_bad_values() {
    assert!(CacheConfig {
        max_read_entries: 0,
        max_write_back_entries: 1,
        block_size: 4,
    }
    .validate()
    .is_err());

    assert!(CacheConfig {
        max_read_entries: 1,
        max_write_back_entries: 0,
        block_size: 4,
    }
    .validate()
    .is_err());

    assert!(CacheConfig {
        max_read_entries: 1,
        max_write_back_entries: 1,
        block_size: 0,
    }
    .validate()
    .is_err());
}

#[test]
fn read_cache_roundtrip_and_eviction() {
    let mut cache = Cache::new(config()).unwrap();
    let data = vec![0u8; 4];
    cache.put_read(0, 1, data).unwrap();
    assert_eq!(cache.get_read(0, 1).unwrap(), vec![0u8; 4]);

    let other = vec![1u8; 4];
    cache.put_read(10, 1, other).unwrap();
    assert!(cache.get_read(0, 1).is_none());
    assert_eq!(cache.get_read(10, 1).unwrap(), vec![1u8; 4]);
}

#[test]
fn read_cache_rejects_data_length_mismatch() {
    let mut cache = Cache::new(config()).unwrap();
    let result = cache.put_read(0, 1, vec![0u8; 3]);
    assert!(matches!(result, Err(CacheError::InvalidRequest(_))));
}

#[test]
fn write_back_cache_tracks_pending_and_durable_entries() {
    let mut cache = Cache::new(config()).unwrap();
    let data = vec![0u8; 4];
    cache.insert_write(1, 0, 1, data.clone(), false).unwrap();
    let entry = cache.get_write(1).unwrap();
    assert!(!entry.durable);
    assert!(cache.pending_write_ids().contains(&1));
    assert!(cache.durable_write_ids().is_empty());

    let flushed = cache.flush();
    assert_eq!(flushed, vec![1]);
    let entry = cache.get_write(1).unwrap();
    assert!(entry.durable);
    assert!(cache.pending_write_ids().is_empty());
    assert!(cache.durable_write_ids().contains(&1));
}

#[test]
fn write_back_cache_rejects_duplicate_id_and_bad_data() {
    let mut cache = Cache::new(config()).unwrap();
    let data = vec![0u8; 4];
    cache.insert_write(1, 0, 1, data.clone(), false).unwrap();
    assert_eq!(
        cache.insert_write(1, 0, 1, data, false),
        Err(CacheError::DuplicateWrite(1))
    );

    let bad = vec![0u8; 3];
    assert!(matches!(
        cache.insert_write(2, 0, 1, bad, false),
        Err(CacheError::InvalidRequest(_))
    ));

    // Wrapping LBA ranges are rejected for reads and writes.
    assert!(matches!(
        cache.put_read(u64::MAX, 2, vec![0u8; 8]),
        Err(CacheError::InvalidRequest(_))
    ));
    assert!(matches!(
        cache.insert_write(9, u64::MAX, 2, vec![0u8; 8], false),
        Err(CacheError::InvalidRequest(_))
    ));
}

#[test]
fn write_back_evicts_only_durable_entries_and_reports_full() {
    let mut cache = Cache::new(config()).unwrap();
    cache.insert_write(1, 0, 1, vec![0u8; 4], false).unwrap();

    // The cache is full of an unflushed write: a new write must be rejected
    // instead of silently dropping the pending entry.
    assert_eq!(
        cache.insert_write(2, 4, 1, vec![1u8; 4], false),
        Err(CacheError::WriteBackFull)
    );
    assert!(cache.get_write(1).is_some());
    assert!(cache.get_write(2).is_none());

    // Once the pending write is durable it can be evicted.
    assert_eq!(cache.flush(), vec![1]);
    cache.insert_write(2, 4, 1, vec![1u8; 4], false).unwrap();
    assert!(cache.get_write(1).is_none());
    assert!(cache.get_write(2).is_some());
}

#[test]
fn write_invalidates_overlapping_cached_reads_only() {
    let mut cache = Cache::new(CacheConfig {
        max_read_entries: 8,
        max_write_back_entries: 8,
        block_size: 4,
    })
    .unwrap();
    cache.put_read(0, 2, vec![0u8; 8]).unwrap();
    cache.put_read(10, 1, vec![1u8; 4]).unwrap();

    // Writing block 1 overlaps the cached read of blocks 0..2 but not 10..11.
    cache.insert_write(1, 1, 1, vec![2u8; 4], false).unwrap();
    assert!(cache.get_read(0, 2).is_none());
    assert_eq!(cache.get_read(10, 1).unwrap(), vec![1u8; 4]);

    // A write beyond the cached range leaves unrelated reads intact.
    cache.insert_write(2, 20, 1, vec![3u8; 4], false).unwrap();
    assert_eq!(cache.get_read(10, 1).unwrap(), vec![1u8; 4]);
}
