#![allow(clippy::unwrap_used)]

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use hdp::session::{ResponsePayload, ServerRequest};
use hdp::{
    codes, BlockDeallocate, BlockRead, BlockWrite, Flush, RECOVERY_STATE_CLEAN,
    RECOVERY_STATE_COMPLETE, WRITE_FLAG_FUA,
};
use hyperdrive_storage::{
    StorageDeviceInfo, StorageErrorReply, StoragePolicy, StorageReply, StorageService, Store,
    StoreConfig, StoreError, BLOCK_SIZE,
};

static NEXT_ID: AtomicU64 = AtomicU64::new(0);

struct TestFile {
    path: PathBuf,
}

impl TestFile {
    fn new(name: &str) -> Self {
        let directory = std::env::temp_dir().join("hyperdrive-storage-service-tests");
        fs::create_dir_all(&directory).expect("create test directory");
        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        let path = directory.join(format!("{name}-{}-{id}", std::process::id()));
        let _ = fs::remove_file(&path);
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TestFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

fn config() -> StoreConfig {
    StoreConfig {
        capacity_blocks: 16,
        journal_bytes: 256 * 1024,
        checkpoint_bytes: 64 * 1024,
        disk_uuid: *b"hyperdrive-svc-t",
    }
}

fn identity() -> StorageDeviceInfo {
    StorageDeviceInfo {
        vendor: "HyperDrive".to_owned(),
        model: "Test Store".to_owned(),
        serial: "SVC-001".to_owned(),
        firmware: "0.1".to_owned(),
        max_request_blocks: 8,
        capabilities: 0,
    }
}

fn service(path: &Path, policy: StoragePolicy) -> StorageService {
    let (store, report) = Store::create(path, &config()).expect("create");
    StorageService::new(store, report, identity(), policy).expect("service")
}

fn block(seed: u8) -> Vec<u8> {
    (0..BLOCK_SIZE)
        .map(|index| seed.wrapping_add(index as u8))
        .collect()
}

fn response(reply: StorageReply) -> ResponsePayload {
    match reply {
        StorageReply::Response(response) => response,
        StorageReply::Error(error) => panic!("unexpected error: {error:?}"),
    }
}

fn error(reply: StorageReply) -> StorageErrorReply {
    match reply {
        StorageReply::Response(response) => panic!("unexpected response: {response:?}"),
        StorageReply::Error(error) => error,
    }
}

#[test]
fn device_info_and_capacity_are_reported() {
    let file = TestFile::new("info");
    let mut service = service(file.path(), StoragePolicy::default());

    let ResponsePayload::DeviceInfo(info) =
        response(service.handle_request(&ServerRequest::DeviceInfo))
    else {
        panic!("expected device info");
    };
    assert_eq!(info.block_size, BLOCK_SIZE as u32);
    assert_eq!(info.total_blocks, 16);
    assert_eq!(info.max_request_blocks, 8);
    assert!(!info.read_only);
    assert_eq!(info.vendor, "HyperDrive");
    assert_eq!(info.serial, "SVC-001");

    let ResponsePayload::Capacity(capacity) =
        response(service.handle_request(&ServerRequest::GetCapacity))
    else {
        panic!("expected capacity");
    };
    assert_eq!(capacity.total_blocks, 16);
    assert_eq!(capacity.allocated_blocks, 0);

    let ResponsePayload::RecoveryStatus(status) =
        response(service.handle_request(&ServerRequest::RecoveryQuery))
    else {
        panic!("expected recovery status");
    };
    assert_eq!(status.state, RECOVERY_STATE_CLEAN);
    assert_eq!(status.last_committed_sequence, 0);
}

#[test]
fn writes_reads_trim_and_flush_through_hdp_requests() {
    let file = TestFile::new("ops");
    let mut service = service(file.path(), StoragePolicy::default());
    let first = block(0x11);
    let second = block(0x22);
    let mut two_blocks = first.clone();
    two_blocks.extend_from_slice(&second);

    let ResponsePayload::BlockWrite(write) = response(service.handle_request(
        &ServerRequest::BlockWrite(BlockWrite {
            lba: 2,
            block_count: 2,
            flags: 0,
            data: two_blocks,
        }),
    )) else {
        panic!("expected write response");
    };
    assert_eq!(write.lba, 2);
    assert_eq!(write.block_count, 2);
    assert_eq!(write.journal_sequence, 1);

    let ResponsePayload::BlockRead(read) =
        response(service.handle_request(&ServerRequest::BlockRead(BlockRead {
            lba: 2,
            block_count: 2,
            flags: 0,
        })))
    else {
        panic!("expected read response");
    };
    assert_eq!(read.lba, 2);
    assert_eq!(read.block_count, 2);
    assert_eq!(read.data, {
        let mut expected = first.clone();
        expected.extend_from_slice(&second);
        expected
    });

    let ResponsePayload::Capacity(capacity) =
        response(service.handle_request(&ServerRequest::GetCapacity))
    else {
        panic!("expected capacity");
    };
    assert_eq!(capacity.allocated_blocks, 2);

    let ResponsePayload::BlockWrite(write) = response(service.handle_request(
        &ServerRequest::BlockWrite(BlockWrite {
            lba: 3,
            block_count: 1,
            flags: WRITE_FLAG_FUA,
            data: block(0x33),
        }),
    )) else {
        panic!("expected write response");
    };
    assert_eq!(write.journal_sequence, 2);

    let ResponsePayload::Flush(flush) =
        response(service.handle_request(&ServerRequest::Flush(Flush { transaction_id: 99 })))
    else {
        panic!("expected flush response");
    };
    assert_eq!(flush.transaction_id, 99);
    assert_eq!(flush.committed_sequence, 2);
    assert_eq!(service.store().journal_bytes_used(), 0);

    let ResponsePayload::BlockDeallocate(trim) = response(service.handle_request(
        &ServerRequest::BlockDeallocate(BlockDeallocate {
            lba: 3,
            block_count: 1,
        }),
    )) else {
        panic!("expected trim response");
    };
    assert_eq!(trim.lba, 3);
    assert_eq!(trim.block_count, 1);

    let ResponsePayload::BlockRead(read) =
        response(service.handle_request(&ServerRequest::BlockRead(BlockRead {
            lba: 3,
            block_count: 1,
            flags: 0,
        })))
    else {
        panic!("expected read response");
    };
    assert_eq!(read.data, vec![0u8; BLOCK_SIZE]);

    let ResponsePayload::Capacity(capacity) =
        response(service.handle_request(&ServerRequest::GetCapacity))
    else {
        panic!("expected capacity");
    };
    assert_eq!(capacity.allocated_blocks, 1);

    assert!(matches!(
        response(
            service.handle_request(&ServerRequest::BlockDeallocate(BlockDeallocate {
                lba: 3,
                block_count: 1,
            }))
        ),
        ResponsePayload::BlockDeallocate(_)
    ));
}

#[test]
fn fua_and_journal_writes_recover_through_service() {
    let file = TestFile::new("recovery");
    let (store, report) = Store::create(file.path(), &config()).expect("create");
    let mut service =
        StorageService::new(store, report, identity(), StoragePolicy::default()).expect("service");

    response(
        service.handle_request(&ServerRequest::BlockWrite(BlockWrite {
            lba: 4,
            block_count: 1,
            flags: WRITE_FLAG_FUA,
            data: block(0x44),
        })),
    );
    response(
        service.handle_request(&ServerRequest::BlockWrite(BlockWrite {
            lba: 5,
            block_count: 1,
            flags: 0,
            data: block(0x55),
        })),
    );
    drop(service);

    let (store, report) = Store::open(file.path()).expect("reopen");
    assert_eq!(report.recovered_transactions, 1);
    let mut service =
        StorageService::new(store, report.clone(), identity(), StoragePolicy::default())
            .expect("service");

    let ResponsePayload::RecoveryStatus(status) =
        response(service.handle_request(&ServerRequest::RecoveryQuery))
    else {
        panic!("expected recovery status");
    };
    assert_eq!(status.state, RECOVERY_STATE_COMPLETE);
    assert_eq!(status.journal_entries, 1);
    assert_eq!(status.last_committed_sequence, 2);

    for (lba, seed) in [(4, 0x44), (5, 0x55)] {
        let ResponsePayload::BlockRead(read) =
            response(service.handle_request(&ServerRequest::BlockRead(BlockRead {
                lba,
                block_count: 1,
                flags: 0,
            })))
        else {
            panic!("expected read response");
        };
        assert_eq!(read.data, block(seed));
    }
}

#[test]
fn policy_and_invalid_requests_return_hdp_errors() {
    let file = TestFile::new("policy");
    let (store, report) = Store::create(file.path(), &config()).expect("create");
    assert!(matches!(
        StorageService::new(
            store,
            report,
            identity(),
            StoragePolicy {
                read_only: true,
                allow_trim: true,
            }
        ),
        Err(StoreError::InvalidRequest(_))
    ));

    let (store, report) = Store::open(file.path()).expect("reopen");
    let mut service = StorageService::new(
        store,
        report,
        identity(),
        StoragePolicy {
            read_only: false,
            allow_trim: false,
        },
    )
    .expect("service");
    let reply = error(
        service.handle_request(&ServerRequest::BlockDeallocate(BlockDeallocate {
            lba: 0,
            block_count: 1,
        })),
    );
    assert_eq!(reply.code, codes::FORBIDDEN);

    let reply = error(service.handle_request(&ServerRequest::BlockRead(BlockRead {
        lba: 16,
        block_count: 1,
        flags: 0,
    })));
    assert_eq!(reply.code, codes::OUT_OF_RANGE);

    let reply = error(
        service.handle_request(&ServerRequest::BlockWrite(BlockWrite {
            lba: 0,
            block_count: 2,
            flags: 0,
            data: block(1),
        })),
    );
    assert_eq!(reply.code, codes::MALFORMED_PAYLOAD);
    drop(service);

    let (store, report) = Store::open(file.path()).expect("open");
    let mut read_only = StorageService::new(
        store,
        report,
        identity(),
        StoragePolicy {
            read_only: true,
            allow_trim: false,
        },
    )
    .expect("service");
    let ResponsePayload::DeviceInfo(info) =
        response(read_only.handle_request(&ServerRequest::DeviceInfo))
    else {
        panic!("expected device info");
    };
    assert!(info.read_only);
    let reply = error(
        read_only.handle_request(&ServerRequest::BlockWrite(BlockWrite {
            lba: 0,
            block_count: 1,
            flags: 0,
            data: block(1),
        })),
    );
    assert_eq!(reply.code, codes::READ_ONLY);
}
