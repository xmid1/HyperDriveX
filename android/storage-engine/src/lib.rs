//! Journaled sparse block store used by the Android storage authority.

mod anchor;
mod crypto;
mod error;
mod file_io;
mod format;
mod service;
mod store;

pub use anchor::{AnchorFile, AnchorRecord, RollbackAnchor, ANCHOR_RECORD_LEN};
pub use error::StoreError;
pub use file_io::{read_exact_at, write_all_at};
pub use format::ENCRYPTED_FORMAT_VERSION as ENCRYPTED_STORE_FORMAT_VERSION;
pub use service::{
    StorageDeviceInfo, StorageErrorReply, StoragePolicy, StorageReply, StorageService,
};
pub use store::{
    Durability, RecoveryReport, Store, StoreConfig, BLOCK_SIZE, DEFAULT_CHECKPOINT_BYTES,
    DEFAULT_JOURNAL_BYTES, FORMAT_VERSION,
};
