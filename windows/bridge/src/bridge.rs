//! Bridge request, result, configuration, and validation helpers.

use std::fmt;

/// Errors returned by bridge configuration, request validation, transitions,
/// and result matching.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BridgeError {
    InvalidConfiguration(&'static str),
    InvalidRequest(&'static str),
    InvalidTransition(&'static str),
    DuplicateRequest(u64),
    UnknownRequest(u64),
}

impl fmt::Display for BridgeError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidConfiguration(reason) => {
                write!(formatter, "invalid bridge configuration: {reason}")
            }
            Self::InvalidRequest(reason) => {
                write!(formatter, "invalid bridge request: {reason}")
            }
            Self::InvalidTransition(reason) => {
                write!(formatter, "invalid bridge transition: {reason}")
            }
            Self::DuplicateRequest(id) => {
                write!(formatter, "duplicate bridge request id {id}")
            }
            Self::UnknownRequest(id) => {
                write!(formatter, "unknown bridge request id {id}")
            }
        }
    }
}

impl std::error::Error for BridgeError {}

/// Configuration for the platform-neutral bridge controller.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BridgeConfig {
    pub max_inflight: usize,
    pub total_blocks: u64,
    pub block_size: u32,
}

impl BridgeConfig {
    pub fn validate(&self) -> Result<(), BridgeError> {
        if self.max_inflight == 0 {
            return Err(BridgeError::InvalidConfiguration(
                "max_inflight must be nonzero",
            ));
        }
        if self.total_blocks == 0 {
            return Err(BridgeError::InvalidConfiguration(
                "total_blocks must be nonzero",
            ));
        }
        if self.block_size == 0 {
            return Err(BridgeError::InvalidConfiguration(
                "block_size must be nonzero",
            ));
        }
        Ok(())
    }
}

/// A request sent from the kernel/driver side to the user-mode bridge.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BridgeRequest {
    Read {
        id: u64,
        lba: u64,
        block_count: u64,
    },
    Write {
        id: u64,
        lba: u64,
        block_count: u64,
        data: Vec<u8>,
        fua: bool,
    },
    Unmap {
        id: u64,
        lba: u64,
        block_count: u64,
    },
    Flush {
        id: u64,
    },
}

impl BridgeRequest {
    pub fn id(&self) -> u64 {
        match self {
            Self::Read { id, .. }
            | Self::Write { id, .. }
            | Self::Unmap { id, .. }
            | Self::Flush { id } => *id,
        }
    }
}

/// A successful result returned for a claimed request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BridgeResult {
    Read { data: Vec<u8> },
    Write,
    Unmap,
    Flush { committed_sequence: u64 },
}

/// Lifecycle state of a bridge job.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BridgeJobState {
    Pending,
    InProgress,
    Completed,
    Failed,
    Cancelled,
}

fn validate_id(id: u64) -> Result<(), BridgeError> {
    if id == 0 {
        return Err(BridgeError::InvalidRequest("request id must be nonzero"));
    }
    Ok(())
}

fn validate_block_range(
    lba: u64,
    block_count: u64,
    config: &BridgeConfig,
) -> Result<(), BridgeError> {
    if block_count == 0 {
        return Err(BridgeError::InvalidRequest("block_count must be nonzero"));
    }
    let end = lba
        .checked_add(block_count)
        .ok_or(BridgeError::InvalidRequest("block range overflow"))?;
    if end > config.total_blocks {
        return Err(BridgeError::InvalidRequest(
            "block range exceeds device capacity",
        ));
    }
    Ok(())
}

pub(crate) fn validate_request(
    request: &BridgeRequest,
    config: &BridgeConfig,
) -> Result<(), BridgeError> {
    match request {
        BridgeRequest::Read {
            id,
            lba,
            block_count,
        } => {
            validate_id(*id)?;
            validate_block_range(*lba, *block_count, config)?;
        }
        BridgeRequest::Write {
            id,
            lba,
            block_count,
            data,
            fua: _,
        } => {
            validate_id(*id)?;
            validate_block_range(*lba, *block_count, config)?;
            let expected = block_count
                .checked_mul(u64::from(config.block_size))
                .ok_or(BridgeError::InvalidRequest("block count overflow"))?;
            let actual = u64::try_from(data.len())
                .map_err(|_| BridgeError::InvalidRequest("write data too large"))?;
            if actual != expected {
                return Err(BridgeError::InvalidRequest(
                    "write data length does not match block count",
                ));
            }
        }
        BridgeRequest::Unmap {
            id,
            lba,
            block_count,
        } => {
            validate_id(*id)?;
            validate_block_range(*lba, *block_count, config)?;
        }
        BridgeRequest::Flush { id } => validate_id(*id)?,
    }
    Ok(())
}

pub(crate) fn validate_result(
    request: &BridgeRequest,
    result: &BridgeResult,
    config: &BridgeConfig,
) -> Result<(), BridgeError> {
    match (request, result) {
        (BridgeRequest::Read { block_count, .. }, BridgeResult::Read { data }) => {
            let expected = block_count
                .checked_mul(u64::from(config.block_size))
                .ok_or(BridgeError::InvalidRequest("block count overflow"))?;
            let actual = u64::try_from(data.len())
                .map_err(|_| BridgeError::InvalidRequest("read data too large"))?;
            if actual != expected {
                return Err(BridgeError::InvalidRequest(
                    "read data length does not match block count",
                ));
            }
        }
        (BridgeRequest::Write { .. }, BridgeResult::Write) => {}
        (BridgeRequest::Unmap { .. }, BridgeResult::Unmap) => {}
        (BridgeRequest::Flush { .. }, BridgeResult::Flush { committed_sequence }) => {
            if *committed_sequence == 0 {
                return Err(BridgeError::InvalidRequest(
                    "committed_sequence must be nonzero",
                ));
            }
        }
        _ => {
            return Err(BridgeError::InvalidTransition(
                "result does not match request",
            ))
        }
    }
    Ok(())
}
