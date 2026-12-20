#![allow(clippy::unwrap_used)]

use hyperdrive_cache::{Cache, CacheConfig};
use hyperdrive_encryption::legacy::{KeyHierarchy, Vault};
use hyperdrive_service::legacy::Service;

fn cache() -> Cache {
    let config = CacheConfig {
        max_read_entries: 10,
        max_write_back_entries: 10,
        block_size: 4,
    };
    Cache::new(config).unwrap()
}

fn vault() -> Vault {
    let wrapping_key = [0u8; 32];
    let hierarchy = KeyHierarchy::new(wrapping_key);
    let vault_id = [0u8; 16];
    Vault::new(hierarchy, vault_id)
}

#[test]
fn service_combines_cache_and_vault() {
    let mut service = Service::new(cache(), vault());
    let block = vec![1u8; 4];
    service.put_read(0, 1, block.clone()).unwrap();
    assert_eq!(service.get_read(0, 1), Some(block));
    service.insert_write(1, 0, 1, vec![2u8; 4], false).unwrap();
    assert_eq!(service.flush(), vec![1]);
    assert!(service.vault_data_key(1).is_ok());
}
