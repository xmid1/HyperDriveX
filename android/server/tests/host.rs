#![allow(clippy::unwrap_used)]

use std::collections::VecDeque;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use hdp::session::{
    ClientConfig, ClientEvent, ClientSession, ResponsePayload, ServerConfig, ServerEvent,
    SessionError, SessionState, Timeouts,
};
use hdp::{
    codes, BlockReadResponse, BlockWriteResponse, Capacity, Frame, MAX_PAYLOAD_LEN,
    SESSION_FLAG_ALLOW_TRIM, SESSION_FLAG_READ_ONLY, WRITE_FLAG_FUA,
};
use hyperdrive_server::{HostError, ServerHost};
use hyperdrive_storage::{
    StorageDeviceInfo, StoragePolicy, StorageService, Store, StoreConfig, BLOCK_SIZE,
};

static NEXT_ID: AtomicU64 = AtomicU64::new(0);

struct TestFile {
    path: PathBuf,
}

impl TestFile {
    fn new(name: &str) -> Self {
        let directory = std::env::temp_dir().join("hyperdrive-server-host-tests");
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

fn store_config() -> StoreConfig {
    StoreConfig {
        capacity_blocks: 16,
        journal_bytes: 256 * 1024,
        checkpoint_bytes: 64 * 1024,
        disk_uuid: *b"hyperdrive-srv-t",
    }
}

fn identity() -> StorageDeviceInfo {
    StorageDeviceInfo {
        vendor: "HyperDrive".to_owned(),
        model: "Test Store".to_owned(),
        serial: "HOST-001".to_owned(),
        firmware: "0.1".to_owned(),
        max_request_blocks: 8,
        capabilities: 0,
    }
}

fn server_config(policy: StoragePolicy) -> ServerConfig {
    ServerConfig {
        device_name: "Test Phone".to_owned(),
        block_size: BLOCK_SIZE as u32,
        total_blocks: 16,
        max_request_blocks: 8,
        max_inflight: 4,
        allow_trim: policy.allow_trim,
        force_read_only: policy.read_only,
        timeouts: Timeouts {
            heartbeat_interval_ms: 0,
            heartbeat_timeout_ms: 0,
            ..Timeouts::default()
        },
        ..ServerConfig::default()
    }
}

fn client_config() -> ClientConfig {
    ClientConfig {
        device_name: "Test Phone".to_owned(),
        client_name: "Test Desktop".to_owned(),
        client_id: 9,
        requested_flags: SESSION_FLAG_ALLOW_TRIM,
        offered_max_payload: MAX_PAYLOAD_LEN,
        features: 0,
        timeouts: Timeouts {
            heartbeat_interval_ms: 0,
            heartbeat_timeout_ms: 0,
            retry_base_ms: 10,
            ..Timeouts::default()
        },
        duplicate_window_ms: 30_000,
        duplicate_capacity: 1024,
    }
}

fn block(seed: u8) -> Vec<u8> {
    (0..BLOCK_SIZE)
        .map(|index| seed.wrapping_add(index as u8))
        .collect()
}

struct Harness {
    host: ServerHost,
    client: ClientSession,
    _file: TestFile,
    now: u64,
}

fn open_harness(policy: StoragePolicy) -> (Harness, Vec<ClientEvent>, Vec<ServerEvent>) {
    let file = TestFile::new("open");
    let (store, report) = Store::create(file.path(), &store_config()).expect("create store");
    let service =
        StorageService::new(store, report, identity(), policy).expect("create storage service");
    let host = ServerHost::new(
        service,
        server_config(policy),
        [0x22; 16],
        0x1234_5678_9abc_def0,
    )
    .expect("create host");
    let mut client = ClientSession::new(client_config()).expect("create client");
    let started = client.start([0x11; 16], 0).expect("start client");
    let mut harness = Harness {
        host,
        client,
        _file: file,
        now: 1,
    };
    let started_events = harness.exchange(started.frames);
    (harness, started_events.0, started_events.1)
}

impl Harness {
    fn exchange(&mut self, initial_frames: Vec<Frame>) -> (Vec<ClientEvent>, Vec<ServerEvent>) {
        let mut to_host: VecDeque<Frame> = initial_frames.into();
        let mut to_client = VecDeque::new();
        let mut client_events = Vec::new();
        let mut host_events = Vec::new();
        let mut now = self.now;
        let mut iterations = 0;
        while !to_host.is_empty() || !to_client.is_empty() {
            iterations += 1;
            assert!(iterations < 10_000, "exchange did not quiesce");
            if let Some(frame) = to_host.pop_front() {
                let output = self.host.on_frame(frame, now).unwrap();
                host_events.extend(output.events);
                to_client.extend(output.frames);
            } else if let Some(frame) = to_client.pop_front() {
                let output = self.client.on_frame(frame, now).unwrap();
                client_events.extend(output.events);
                to_host.extend(output.frames);
            }
            now += 1;
        }
        self.now = now;
        (client_events, host_events)
    }

    fn request(&mut self, frame: Frame) -> (Vec<ClientEvent>, Vec<ServerEvent>) {
        self.exchange(vec![frame])
    }
}

fn response(events: &[ClientEvent]) -> &ResponsePayload {
    events
        .iter()
        .find_map(|event| match event {
            ClientEvent::Response { response, .. } => Some(response),
            _ => None,
        })
        .expect("response event")
}

fn error_response(events: &[ClientEvent]) -> &hdp::ErrorPayload {
    events
        .iter()
        .find_map(|event| match event {
            ClientEvent::ErrorResponse { error, .. } => Some(error),
            _ => None,
        })
        .expect("error response event")
}

#[test]
fn handshake_serves_device_info_capacity_and_recovery_status() {
    let (mut harness, client_events, host_events) = open_harness(StoragePolicy::default());
    assert_eq!(harness.client.state(), SessionState::Active);
    assert_eq!(harness.host.state(), SessionState::Active);
    assert_eq!(harness.host.session_id(), 0x1234_5678_9abc_def0);
    assert!(host_events
        .iter()
        .any(|event| matches!(event, ServerEvent::Opened { .. })));
    assert!(client_events
        .iter()
        .any(|event| matches!(event, ClientEvent::Opened { .. })));
    let limits = harness.client.limits().expect("negotiated limits");
    assert_eq!(limits.block_size, BLOCK_SIZE as u32);
    assert_eq!(limits.max_request_blocks, 8);
    assert_eq!(limits.max_inflight, 4);
    assert_eq!(limits.session_flags, SESSION_FLAG_ALLOW_TRIM);

    let info = harness.client.query_device_info(harness.now).unwrap();
    let (events, host_events) = harness.request(info.frame);
    let ResponsePayload::DeviceInfo(info) = response(&events) else {
        panic!("expected device info");
    };
    assert_eq!(info.info_version, 1);
    assert_eq!(info.block_size, BLOCK_SIZE as u32);
    assert_eq!(info.total_blocks, 16);
    assert_eq!(info.max_request_blocks, 8);
    assert_eq!(info.vendor, "HyperDrive");
    assert_eq!(info.serial, "HOST-001");
    assert!(!info.read_only);
    assert!(host_events
        .iter()
        .any(|event| matches!(event, ServerEvent::Request { .. })));

    let capacity = harness.client.query_capacity(harness.now).unwrap();
    let (events, _) = harness.request(capacity.frame);
    let ResponsePayload::Capacity(capacity) = response(&events) else {
        panic!("expected capacity");
    };
    assert_eq!(
        capacity,
        &Capacity {
            total_blocks: 16,
            allocated_blocks: 0,
            block_size: BLOCK_SIZE as u32,
            max_request_blocks: 8,
            capabilities: 0,
        }
    );

    let recovery = harness.client.query_recovery(harness.now).unwrap();
    let (events, _) = harness.request(recovery.frame);
    let ResponsePayload::RecoveryStatus(status) = response(&events) else {
        panic!("expected recovery status");
    };
    assert_eq!(status.state, hdp::RECOVERY_STATE_CLEAN);
    assert_eq!(status.last_committed_sequence, 0);
}

#[test]
fn writes_reads_flush_and_duplicate_write_replay_through_host() {
    let (mut harness, _, _) = open_harness(StoragePolicy::default());
    let data = [block(1), block(2)].concat();
    let write = harness
        .client
        .begin_write(3, 2, WRITE_FLAG_FUA, data.clone(), harness.now)
        .unwrap();
    let write_frame = write.frame.clone();
    let (events, _) = harness.request(write.frame);
    let ResponsePayload::BlockWrite(written) = response(&events) else {
        panic!("expected write response");
    };
    assert_eq!(
        written,
        &BlockWriteResponse {
            lba: 3,
            block_count: 2,
            status: 0,
            journal_sequence: written.journal_sequence,
        }
    );

    let read = harness.client.begin_read(3, 2, 0, harness.now).unwrap();
    let (events, _) = harness.request(read.frame);
    let ResponsePayload::BlockRead(read) = response(&events) else {
        panic!("expected read response");
    };
    assert_eq!(
        read,
        &BlockReadResponse {
            lba: 3,
            block_count: 2,
            status: 0,
            data: data.clone(),
        }
    );
    assert_eq!(harness.host.service().store().allocated_blocks(), 2);

    let flush = harness.client.begin_flush(7, harness.now).unwrap();
    let (events, _) = harness.request(flush.frame);
    let ResponsePayload::Flush(flush) = response(&events) else {
        panic!("expected flush response");
    };
    assert_eq!(flush.transaction_id, 7);
    assert_eq!(flush.status, 0);
    assert_eq!(
        flush.committed_sequence,
        harness.host.service().store().last_committed_sequence()
    );

    let duplicate = harness
        .host
        .on_frame(write_frame, harness.now)
        .expect("replay write response");
    assert_eq!(duplicate.frames.len(), 1);
    assert!(duplicate
        .events
        .iter()
        .any(|event| matches!(event, ServerEvent::DuplicateRequest { replayed: true, .. })));
    assert_eq!(harness.host.service().store().allocated_blocks(), 2);
}

#[test]
fn read_only_policy_blocks_mutations_and_rejects_mismatched_config() {
    let policy = StoragePolicy {
        read_only: true,
        allow_trim: false,
    };
    let (mut harness, _, _) = open_harness(policy);
    let limits = harness.client.limits().expect("negotiated limits");
    assert_eq!(
        limits.session_flags & SESSION_FLAG_READ_ONLY,
        SESSION_FLAG_READ_ONLY
    );
    assert_eq!(limits.session_flags & SESSION_FLAG_ALLOW_TRIM, 0);
    assert!(matches!(
        harness.client.begin_write(0, 1, 0, block(1), harness.now,),
        Err(SessionError::ReadOnly)
    ));
    let read = harness.client.begin_read(0, 1, 0, harness.now).unwrap();
    let (events, _) = harness.request(read.frame);
    let ResponsePayload::BlockRead(read) = response(&events) else {
        panic!("expected read response");
    };
    assert_eq!(read.data, vec![0u8; BLOCK_SIZE]);

    let file = TestFile::new("mismatch");
    let (store, report) = Store::create(file.path(), &store_config()).expect("create store");
    let service = StorageService::new(store, report, identity(), StoragePolicy::default()).unwrap();
    let bad = ServerConfig {
        total_blocks: 17,
        ..server_config(StoragePolicy::default())
    };
    assert!(matches!(
        ServerHost::new(service, bad, [0x22; 16], 77),
        Err(HostError::InvalidConfiguration(_))
    ));
}

#[test]
fn transport_loss_reset_reconciles_and_keeps_data() {
    let (mut harness, _, _) = open_harness(StoragePolicy::default());
    let data = block(9);
    let write = harness
        .client
        .begin_write(4, 1, WRITE_FLAG_FUA, data.clone(), harness.now)
        .unwrap();
    let (events, _) = harness.request(write.frame);
    assert!(matches!(response(&events), ResponsePayload::BlockWrite(_)));
    let committed = harness.client.last_committed_sequence();

    let client_lost = harness.client.on_transport_lost(harness.now).unwrap();
    assert!(client_lost.frames.is_empty());
    let host_lost = harness.host.on_transport_lost(harness.now).unwrap();
    assert!(host_lost
        .events
        .iter()
        .any(|event| matches!(event, ServerEvent::TransportLost)));
    assert_eq!(harness.client.state(), SessionState::Suspended);
    assert_eq!(harness.host.state(), SessionState::Suspended);

    let reset = harness.client.begin_reset(committed, harness.now).unwrap();
    let (events, _) = harness.request(reset.frame);
    assert!(events
        .iter()
        .any(|event| matches!(event, ClientEvent::ResetComplete { .. })));
    assert_eq!(harness.client.state(), SessionState::Active);
    assert_eq!(harness.host.state(), SessionState::Active);

    let read = harness.client.begin_read(4, 1, 0, harness.now).unwrap();
    let (events, _) = harness.request(read.frame);
    let ResponsePayload::BlockRead(read) = response(&events) else {
        panic!("expected read response");
    };
    assert_eq!(read.data, data);
}

#[test]
fn service_errors_and_out_of_range_requests_are_reported() {
    let (mut harness, _, _) = open_harness(StoragePolicy::default());
    let bad = harness.client.begin_read(15, 2, 0, harness.now).unwrap();
    let (events, _) = harness.request(bad.frame);
    assert_eq!(error_response(&events).code, codes::OUT_OF_RANGE);

    let write_out_of_range = harness
        .client
        .begin_write(15, 2, 0, [block(1), block(2)].concat(), harness.now)
        .unwrap();
    let (events, _) = harness.request(write_out_of_range.frame);
    assert_eq!(error_response(&events).code, codes::OUT_OF_RANGE);

    let trim = harness.client.begin_deallocate(0, 16, harness.now).unwrap();
    let (events, _) = harness.request(trim.frame);
    let ResponsePayload::BlockDeallocate(trim) = response(&events) else {
        panic!("expected trim response");
    };
    assert_eq!(trim.status, 0);
    assert_eq!(trim.lba, 0);
    assert_eq!(trim.block_count, 16);
}
