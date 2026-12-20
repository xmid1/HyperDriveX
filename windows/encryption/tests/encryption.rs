#![allow(clippy::unwrap_used)]

use hyperdrive_encryption::legacy::{KeyHierarchy, KeyHierarchyError, Vault};
use hyperdrive_encryption::{
    decrypt_block, derive_journal_nonce, derive_key_verifier, derive_nonce, derive_password_key,
    encrypt_block, verify_key, DiskIdentity, EncryptionEngine, EncryptionError, KDF_SALT_LEN,
    KEY_VERIFIER_LEN,
};

fn identity() -> DiskIdentity {
    DiskIdentity::new([0u8; 16], 0, 4, 1, 1)
}

fn engine() -> EncryptionEngine {
    let mut key = [0u8; 32];
    key[0] = 1;
    EncryptionEngine::new(key)
}

fn nonce() -> [u8; 12] {
    let mut nonce = [0u8; 12];
    nonce[0] = 1;
    nonce
}

#[test]
fn block_encrypts_and_decrypts_with_aad() {
    let engine = engine();
    let identity = identity();
    let block = vec![1u8; 4];
    let nonce = nonce();
    let ciphertext = encrypt_block(&engine, &identity, &block, &nonce).unwrap();
    let decrypted = decrypt_block(&engine, &identity, &ciphertext, &nonce).unwrap();
    assert_eq!(decrypted, block);
}

#[test]
fn rewriting_a_block_uses_a_distinct_nonce_and_ciphertext() {
    let engine = engine();
    let identity = identity();
    let store_prefix = [0x42u8; 16];
    let first = encrypt_block(
        &engine,
        &identity,
        &[1u8; 4],
        &derive_nonce(&store_prefix, 0, 1, 1),
    )
    .unwrap();
    let second = encrypt_block(
        &engine,
        &identity,
        &[1u8; 4],
        &derive_nonce(&store_prefix, 0, 1, 2),
    )
    .unwrap();
    assert_ne!(first, second);
    assert_ne!(
        derive_nonce(&store_prefix, 0, 1, 1),
        derive_nonce(&store_prefix, 0, 1, 2)
    );
}

#[test]
fn tampered_ciphertext_fails_to_decrypt() {
    let engine = engine();
    let identity = identity();
    let block = vec![1u8; 4];
    let nonce = nonce();
    let ciphertext = encrypt_block(&engine, &identity, &block, &nonce).unwrap();
    let mut tampered = ciphertext.clone();
    let last = tampered.len() - 1;
    tampered[last] ^= 0xff;
    assert!(decrypt_block(&engine, &identity, &tampered, &nonce).is_err());
}

#[test]
fn derive_nonce_is_deterministic_and_distinct() {
    let store_prefix = [0x42u8; 16];
    let n1 = derive_nonce(&store_prefix, 0, 1, 1);
    let n2 = derive_nonce(&store_prefix, 0, 1, 1);
    assert_eq!(n1, n2);
    let n3 = derive_nonce(&store_prefix, 1, 1, 1);
    let n4 = derive_nonce(&store_prefix, 0, 2, 1);
    let n5 = derive_nonce(&store_prefix, 0, 1, 2);
    assert_ne!(n1, n3);
    assert_ne!(n1, n4);
    assert_ne!(n1, n5);
}

#[test]
fn journal_nonce_uses_a_distinct_domain() {
    let store_prefix = [0x42u8; 16];
    let data_nonce = derive_nonce(&store_prefix, 0, 1, 1);
    let journal_nonce = derive_journal_nonce(&store_prefix, 0, 1, 1);
    assert_ne!(data_nonce, journal_nonce);
    assert_ne!(journal_nonce, derive_journal_nonce(&store_prefix, 0, 1, 2));
}

#[test]
fn key_hierarchy_provides_epoch_keys() {
    let mut wrapping_key = [0u8; 32];
    wrapping_key[0] = 2;
    let mut hierarchy = KeyHierarchy::new(wrapping_key);
    hierarchy.insert_epoch(2);
    let key1 = hierarchy.data_key(1).unwrap();
    let key2 = hierarchy.data_key(2).unwrap();
    assert_ne!(key1, key2);
    assert!(matches!(
        hierarchy.data_key(3),
        Err(KeyHierarchyError::EpochNotFound)
    ));
}

#[test]
fn key_hierarchy_from_password_uses_argon2id_kek() {
    let salt = [0u8; 16];
    let hierarchy = KeyHierarchy::from_password("correct horse battery staple", &salt).unwrap();
    assert!(hierarchy.data_key(1).is_ok());
}

#[test]
fn key_hierarchy_rotate_inserts_next_epoch() {
    let wrapping_key = [0u8; 32];
    let mut hierarchy = KeyHierarchy::new(wrapping_key);
    hierarchy.rotate();
    assert!(hierarchy.data_key(1).is_ok());
    assert!(hierarchy.data_key(2).is_ok());
}

#[test]
fn vault_exposes_hierarchy_and_epoch_keys() {
    let wrapping_key = [0u8; 32];
    let hierarchy = KeyHierarchy::new(wrapping_key);
    let vault_id = [0u8; 16];
    let vault = Vault::new(hierarchy, vault_id);
    assert!(vault.data_key(1).is_ok());
    assert!(matches!(
        vault.data_key(2),
        Err(KeyHierarchyError::EpochNotFound)
    ));
}

#[test]
fn password_kdf_is_deterministic_and_bound_to_salt_and_password() {
    assert_eq!(
        derive_password_key("", &[1u8; KDF_SALT_LEN]),
        Err(EncryptionError::InvalidData)
    );
    assert_eq!(
        derive_password_key("password", &[1u8; 7]),
        Err(EncryptionError::InvalidData)
    );
    let salt_a = [0x11u8; KDF_SALT_LEN];
    let salt_b = [0x22u8; KDF_SALT_LEN];
    let first = derive_password_key("correct horse battery staple", &salt_a).unwrap();
    let second = derive_password_key("correct horse battery staple", &salt_a).unwrap();
    assert_eq!(first, second);
    let other_salt = derive_password_key("correct horse battery staple", &salt_b).unwrap();
    assert_ne!(first, other_salt);
    let other_password = derive_password_key("Correct horse battery staple", &salt_a).unwrap();
    assert_ne!(first, other_password);
}

#[test]
fn key_verifier_binds_key_and_store_metadata() {
    let key = [7u8; 32];
    let disk_uuid = *b"0123456789abcdef";
    let salt = [3u8; KDF_SALT_LEN];
    let verifier = derive_key_verifier(&key, &disk_uuid, &salt, 1);
    assert_eq!(verifier.len(), KEY_VERIFIER_LEN);
    assert!(verify_key(&key, &disk_uuid, &salt, 1, &verifier));

    let mut wrong_key = key;
    wrong_key[31] ^= 0x01;
    assert!(!verify_key(&wrong_key, &disk_uuid, &salt, 1, &verifier));

    let mut wrong_uuid = disk_uuid;
    wrong_uuid[0] ^= 0x01;
    assert!(!verify_key(&key, &wrong_uuid, &salt, 1, &verifier));

    let mut wrong_salt = salt;
    wrong_salt[0] ^= 0x01;
    assert!(!verify_key(&key, &disk_uuid, &wrong_salt, 1, &verifier));

    assert!(!verify_key(&key, &disk_uuid, &salt, 2, &verifier));

    let mut tampered = verifier;
    tampered[0] ^= 0x01;
    assert!(!verify_key(&key, &disk_uuid, &salt, 1, &tampered));
}

#[test]
fn engine_and_hierarchy_debug_output_redact_key_material() {
    let engine = EncryptionEngine::new([0xab; 32]);
    let debug = format!("{engine:?}");
    assert!(!debug.contains("ab"));
    assert!(debug.contains("redacted"));

    let hierarchy = KeyHierarchy::new([0xcd; 32]);
    let debug = format!("{hierarchy:?}");
    assert!(!debug.to_lowercase().contains("cdcd"));
    assert!(debug.contains("REDACTED"));
}
