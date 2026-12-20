use std::fmt;
use std::io;

#[derive(Debug)]
pub enum StoreError {
    Io(io::Error),
    Locked,
    UnsupportedVersion(u16),
    Corrupt(&'static str),
    InvalidGeometry(&'static str),
    InvalidRequest(&'static str),
    CapacityExceeded,
    JournalFull,
    TransactionTooLarge {
        size: u64,
        max: u64,
    },
    MetadataFull {
        needed: u64,
        max: u64,
    },
    OutOfPhysicalSpace,
    ArithmeticOverflow,
    /// Encryption configuration, key derivation, or authenticated-encryption
    /// operation failed.
    Encryption(&'static str),
    /// The supplied password or raw key did not match the encrypted store.
    WrongKey,
    /// An encrypted open was attempted on a plaintext store.
    NotEncrypted,
    /// A plaintext open was attempted on an encrypted store.
    Encrypted,
    /// Recovered store state is older than the external rollback anchor.
    RollbackDetected,
    /// The external rollback anchor is missing, already present on creation,
    /// or belongs to a different disk.
    AnchorMismatch,
}

impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(f, "I/O error: {error}"),
            Self::Locked => f.write_str("block store is locked by another process"),
            Self::UnsupportedVersion(version) => {
                write!(f, "unsupported block store format version {version}")
            }
            Self::Corrupt(reason) => write!(f, "corrupt block store: {reason}"),
            Self::InvalidGeometry(reason) => write!(f, "invalid block store geometry: {reason}"),
            Self::InvalidRequest(reason) => write!(f, "invalid request: {reason}"),
            Self::CapacityExceeded => f.write_str("logical capacity exceeds the supported limit"),
            Self::JournalFull => f.write_str("journal is full and cannot be checkpointed"),
            Self::TransactionTooLarge { size, max } => {
                write!(f, "transaction needs {size} bytes, journal limit is {max}")
            }
            Self::MetadataFull { needed, max } => {
                write!(f, "checkpoint needs {needed} bytes, slot limit is {max}")
            }
            Self::OutOfPhysicalSpace => f.write_str("no free physical blocks remain"),
            Self::ArithmeticOverflow => f.write_str("block store arithmetic overflow"),
            Self::Encryption(reason) => write!(f, "block store encryption error: {reason}"),
            Self::WrongKey => f.write_str("wrong password or key for encrypted block store"),
            Self::NotEncrypted => f.write_str("block store is not encrypted"),
            Self::Encrypted => f.write_str("block store is encrypted and requires a key"),
            Self::RollbackDetected => {
                f.write_str("block store rollback detected against external anchor")
            }
            Self::AnchorMismatch => {
                f.write_str("block store does not match the external rollback anchor")
            }
        }
    }
}

impl std::error::Error for StoreError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            _ => None,
        }
    }
}

impl From<io::Error> for StoreError {
    fn from(value: io::Error) -> Self {
        Self::Io(value)
    }
}
