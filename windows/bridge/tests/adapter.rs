#![allow(clippy::unwrap_used)]

use hyperdrive_bridge::{
    bridge_request_to_translator, translator_result_to_bridge, BridgeRequest, BridgeResult,
};
use hyperdrive_translator::{OperationResult, WindowsOperation};

#[test]
fn bridge_read_request_maps_to_translator_read_operation() {
    let request = BridgeRequest::Read {
        id: 1,
        lba: 10,
        block_count: 2,
    };
    let operation = bridge_request_to_translator(&request).unwrap();
    assert_eq!(
        operation,
        WindowsOperation::Read {
            lba: 10,
            block_count: 2
        }
    );
}

#[test]
fn bridge_write_request_maps_to_translator_write_operation_with_fua_preserved() {
    let request = BridgeRequest::Write {
        id: 1,
        lba: 0,
        block_count: 1,
        data: vec![0u8; 4],
        fua: true,
    };
    let operation = bridge_request_to_translator(&request).unwrap();
    assert_eq!(
        operation,
        WindowsOperation::Write {
            lba: 0,
            block_count: 1,
            fua: true,
            data: vec![0u8; 4]
        }
    );
}

#[test]
fn bridge_unmap_request_maps_to_translator_unmap_operation() {
    let request = BridgeRequest::Unmap {
        id: 1,
        lba: 5,
        block_count: 1,
    };
    let operation = bridge_request_to_translator(&request).unwrap();
    assert_eq!(
        operation,
        WindowsOperation::Unmap {
            lba: 5,
            block_count: 1
        }
    );
}

#[test]
fn bridge_flush_request_maps_to_translator_flush_operation_with_id_as_transaction_id() {
    let request = BridgeRequest::Flush { id: 42 };
    let operation = bridge_request_to_translator(&request).unwrap();
    assert_eq!(operation, WindowsOperation::Flush { transaction_id: 42 });
}

#[test]
fn translator_read_result_maps_to_bridge_read_result() {
    let result = OperationResult::Read(vec![0u8; 8]);
    let bridge_result = translator_result_to_bridge(&result);
    assert_eq!(bridge_result, BridgeResult::Read { data: vec![0u8; 8] });
}

#[test]
fn translator_write_result_maps_to_bridge_write_result() {
    let result = OperationResult::Write { block_count: 1 };
    assert_eq!(translator_result_to_bridge(&result), BridgeResult::Write);
}

#[test]
fn translator_unmap_result_maps_to_bridge_unmap_result() {
    let result = OperationResult::Unmap { block_count: 1 };
    assert_eq!(translator_result_to_bridge(&result), BridgeResult::Unmap);
}

#[test]
fn translator_flush_result_maps_to_bridge_flush_result() {
    let result = OperationResult::Flush {
        committed_sequence: 7,
    };
    assert_eq!(
        translator_result_to_bridge(&result),
        BridgeResult::Flush {
            committed_sequence: 7
        }
    );
}
