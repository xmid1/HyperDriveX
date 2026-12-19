//! Adaptive transport control logic for HyperDrive X.
//!
//! This crate is deliberately sans-I/O: it selects among measured IP bearers,
//! adapts request chunk sizes slowly, and tracks the migration/failover sequence
//! that the Windows service must apply around `hyperdrive-translator`. It does
//! not implement TLS, sockets, pairing, or platform key storage.

#![forbid(unsafe_code)]

use std::fmt;

mod chunk;
mod migration;
mod selection;

pub use chunk::{ChunkSizer, ChunkSizingPolicy};
pub use migration::{MigrationAction, MigrationController, MigrationPhase, MigrationTimeouts};
pub use selection::{
    AdaptiveTransport, ScoreWeights, SelectionDecision, SelectionPolicy, SelectionReason,
    TransportKind, TransportMetrics, TransportScore,
};

/// Transport-control configuration or state-transition error.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TransportError {
    InvalidConfiguration(&'static str),
    InvalidMetrics(&'static str),
    UnsupportedTransport(TransportKind),
    InvalidTransition(&'static str),
}

impl fmt::Display for TransportError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidConfiguration(reason) => {
                write!(formatter, "invalid transport configuration: {reason}")
            }
            Self::InvalidMetrics(reason) => {
                write!(formatter, "invalid transport metrics: {reason}")
            }
            Self::UnsupportedTransport(kind) => {
                write!(formatter, "transport cannot carry bulk HDP data: {kind:?}")
            }
            Self::InvalidTransition(reason) => {
                write!(formatter, "invalid migration transition: {reason}")
            }
        }
    }
}

impl std::error::Error for TransportError {}
