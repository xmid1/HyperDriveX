//! HDP server host that serves the Android block-store service.

use std::fmt;

use hdp::session::SessionError;

mod host;

pub use host::ServerHost;

#[derive(Debug)]
pub enum HostError {
    Session(SessionError),
    InvalidConfiguration(&'static str),
}

impl fmt::Display for HostError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Session(error) => write!(f, "session error: {error}"),
            Self::InvalidConfiguration(message) => {
                write!(f, "invalid host configuration: {message}")
            }
        }
    }
}

impl std::error::Error for HostError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Session(error) => Some(error),
            Self::InvalidConfiguration(_) => None,
        }
    }
}

impl From<SessionError> for HostError {
    fn from(error: SessionError) -> Self {
        Self::Session(error)
    }
}
