#![allow(clippy::unwrap_used)]

use hyperdrive_bridge::{
    BridgeConfig, BridgeController, BridgeError, BridgeJobState, BridgeRequest, BridgeResult,
};

fn config() -> BridgeConfig {
    BridgeConfig {
        max_inflight: 2,
        total_blocks: 100,
        block_size: 4,
    }
}

#[test]
fn config_validation_rejects_bad_values() {
    assert!(BridgeConfig {
        max_inflight: 0,
        total_blocks: 100,
        block_size: 4,
    }
    .validate()
    .is_err());
    assert!(BridgeConfig {
        max_inflight: 1,
        total_blocks: 0,
        block_size: 4,
    }
    .validate()
    .is_err());
    assert!(BridgeConfig {
        max_inflight: 1,
        total_blocks: 100,
        block_size: 0,
    }
    .validate()
    .is_err());
}

#[test]
fn read_request_can_be_claimed_and_completed_with_matching_data() {
    let mut controller = BridgeController::new(config()).unwrap();
    let request = BridgeRequest::Read {
        id: 1,
        lba: 0,
        block_count: 2,
    };
    controller.submit(request).unwrap();
    assert_eq!(controller.state(1).unwrap(), BridgeJobState::Pending);
    controller.claim(1).unwrap();
    assert_eq!(controller.state(1).unwrap(), BridgeJobState::InProgress);
    let result = BridgeResult::Read { data: vec![0u8; 8] };
    controller.complete(1, result).unwrap();
    assert_eq!(controller.state(1).unwrap(), BridgeJobState::Completed);
}

#[test]
fn write_request_rejects_data_length_mismatch() {
    let mut controller = BridgeController::new(config()).unwrap();
    let request = BridgeRequest::Write {
        id: 1,
        lba: 0,
        block_count: 1,
        data: vec![0u8; 3],
        fua: false,
    };
    assert!(matches!(
        controller.submit(request),
        Err(BridgeError::InvalidRequest(_))
    ));
}

#[test]
fn unmap_request_rejects_range_beyond_capacity() {
    let mut controller = BridgeController::new(config()).unwrap();
    let request = BridgeRequest::Unmap {
        id: 1,
        lba: 100,
        block_count: 1,
    };
    assert!(matches!(
        controller.submit(request),
        Err(BridgeError::InvalidRequest(_))
    ));
}

#[test]
fn flush_result_requires_nonzero_committed_sequence() {
    let mut controller = BridgeController::new(config()).unwrap();
    let request = BridgeRequest::Flush { id: 1 };
    controller.submit(request).unwrap();
    controller.claim(1).unwrap();
    let result = BridgeResult::Flush {
        committed_sequence: 0,
    };
    assert!(matches!(
        controller.complete(1, result),
        Err(BridgeError::InvalidRequest(_))
    ));
}

#[test]
fn complete_rejects_result_that_does_not_match_request() {
    let mut controller = BridgeController::new(config()).unwrap();
    let request = BridgeRequest::Read {
        id: 1,
        lba: 0,
        block_count: 1,
    };
    controller.submit(request).unwrap();
    controller.claim(1).unwrap();
    let result = BridgeResult::Write;
    assert!(matches!(
        controller.complete(1, result),
        Err(BridgeError::InvalidTransition(_))
    ));
}

#[test]
fn transition_rules_are_enforced() {
    let mut controller = BridgeController::new(config()).unwrap();
    let request = BridgeRequest::Flush { id: 1 };
    controller.submit(request).unwrap();
    assert!(matches!(
        controller.complete(1, BridgeResult::Write),
        Err(BridgeError::InvalidTransition(_))
    ));
    controller.claim(1).unwrap();
    assert!(matches!(
        controller.complete(1, BridgeResult::Write),
        Err(BridgeError::InvalidTransition(_))
    ));
    controller.cancel(1).unwrap();
    assert_eq!(controller.state(1).unwrap(), BridgeJobState::Cancelled);
    assert!(matches!(
        controller.cancel(1),
        Err(BridgeError::InvalidTransition(_))
    ));
}

#[test]
fn fail_transitions_job_to_failed_and_stores_error() {
    let mut controller = BridgeController::new(config()).unwrap();
    let request = BridgeRequest::Flush { id: 1 };
    controller.submit(request).unwrap();
    controller.claim(1).unwrap();
    let error = BridgeError::InvalidConfiguration("injected failure");
    controller.fail(1, error).unwrap();
    assert_eq!(controller.state(1).unwrap(), BridgeJobState::Failed);
}

#[test]
fn duplicate_request_ids_are_rejected() {
    let mut controller = BridgeController::new(config()).unwrap();
    let request = BridgeRequest::Flush { id: 1 };
    controller.submit(request).unwrap();
    let duplicate = BridgeRequest::Flush { id: 1 };
    assert_eq!(
        controller.submit(duplicate),
        Err(BridgeError::DuplicateRequest(1))
    );
}

#[test]
fn max_inflight_is_enforced() {
    let mut config = config();
    config.max_inflight = 1;
    let mut controller = BridgeController::new(config).unwrap();
    let first = BridgeRequest::Flush { id: 1 };
    controller.submit(first).unwrap();
    let second = BridgeRequest::Flush { id: 2 };
    assert!(matches!(
        controller.submit(second),
        Err(BridgeError::InvalidConfiguration(_))
    ));
}

#[test]
fn drain_cancels_active_jobs() {
    let mut controller = BridgeController::new(config()).unwrap();
    let first = BridgeRequest::Flush { id: 1 };
    let second = BridgeRequest::Flush { id: 2 };
    controller.submit(first).unwrap();
    controller.submit(second).unwrap();
    let ids = controller.drain();
    assert_eq!(ids, vec![1, 2]);
    assert_eq!(controller.state(1).unwrap(), BridgeJobState::Cancelled);
    assert_eq!(controller.state(2).unwrap(), BridgeJobState::Cancelled);
}
