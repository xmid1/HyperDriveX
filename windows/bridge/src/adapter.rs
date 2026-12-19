//! Translation between the platform-neutral bridge contract and the
//! Windows storage translator operation/result model.

use crate::bridge::{BridgeError, BridgeRequest, BridgeResult};
use hyperdrive_translator::{OperationResult, WindowsOperation};

pub fn bridge_request_to_translator(
    request: &BridgeRequest,
) -> Result<WindowsOperation, BridgeError> {
    match request {
        BridgeRequest::Read {
            lba, block_count, ..
        } => Ok(WindowsOperation::Read {
            lba: *lba,
            block_count: *block_count,
        }),
        BridgeRequest::Write {
            lba,
            block_count,
            data,
            fua,
            ..
        } => Ok(WindowsOperation::Write {
            lba: *lba,
            block_count: *block_count,
            fua: *fua,
            data: data.clone(),
        }),
        BridgeRequest::Unmap {
            lba, block_count, ..
        } => Ok(WindowsOperation::Unmap {
            lba: *lba,
            block_count: *block_count,
        }),
        BridgeRequest::Flush { id } => Ok(WindowsOperation::Flush {
            transaction_id: *id,
        }),
    }
}

pub fn translator_result_to_bridge(result: &OperationResult) -> BridgeResult {
    match result {
        OperationResult::Read(data) => BridgeResult::Read { data: data.clone() },
        OperationResult::Write { .. } => BridgeResult::Write,
        OperationResult::Unmap { .. } => BridgeResult::Unmap,
        OperationResult::Flush { committed_sequence } => BridgeResult::Flush {
            committed_sequence: *committed_sequence,
        },
    }
}
