#![allow(clippy::unwrap_used)]

use std::collections::VecDeque;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use hdp::session::{
    ClientConfig, ClientEvent, ClientSession, ResponsePayload, SessionError, SessionState, Timeouts,
};
use hdp::{Frame, FrameDecoder, SESSION_FLAG_ALLOW_TRIM, SESSION_FLAG_READ_ONLY, WRITE_FLAG_FUA};
use hyperdrive_android::{NativeError, NativeHost, NativeOpenConfig};
use hyperdrive_storage::{StoragePolicy, StoreError, BLOCK_SIZE};

static NEXT_ID: AtomicU64 = AtomicU64::new(0);

struct TestFile {
    path: PathBuf,
}

impl TestFile {
    fn new(name: &str) -> Self {
        let directory = std::env::temp_dir().join("hyperdrive-jni-tests");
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

fn config(create: bool, policy: StoragePolicy) -> NativeOpenConfig {
    NativeOpenConfig {
        create,
        capacity_blocks: 16,
        journal_bytes: 256 * 1024,
        checkpoint_bytes: 64 * 1024,
        disk_uuid: *b"hyperdrive-jni-1",
        server_nonce: [0x22; 16],
        session_id: 0x1234_5678_9abc_def0,
        device_name: "Test Phone".to_owned(),
        max_request_blocks: 8,
        read_only: policy.read_only,
        allow_trim: policy.allow_trim,
    }
}

fn client_config() -> ClientConfig {
    ClientConfig {
        device_name: "Test Phone".to_owned(),
        client_name: "Test Desktop".to_owned(),
        client_id: 9,
        requested_flags: SESSION_FLAG_ALLOW_TRIM,
        offered_max_payload: hdp::MAX_PAYLOAD_LEN,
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

fn encode_frame(frame: &Frame) -> Vec<u8> {
    frame.encode().expect("encode frame")
}

fn decode_all(bytes: &[u8]) -> Vec<Frame> {
    let mut decoder = FrameDecoder::new();
    let frames = decoder.push(bytes).expect("decode native output");
    assert_eq!(decoder.buffered_len(), 0);
    frames
}

struct Harness {
    host: NativeHost,
    client: ClientSession,
    now: u64,
}

fn start_harness(host: NativeHost) -> (Harness, Vec<ClientEvent>) {
    let mut client = ClientSession::new(client_config()).expect("create client");
    let started = client.start([0x11; 16], 0).expect("start client");
    let mut harness = Harness {
        host,
        client,
        now: 1,
    };
    let events = harness.exchange(started.frames);
    (harness, events)
}

fn open_at(path: &Path, create: bool, policy: StoragePolicy) -> (Harness, Vec<ClientEvent>) {
    let host = NativeHost::open(path, config(create, policy)).expect("open native host");
    start_harness(host)
}

fn open_encrypted_at(
    path: &Path,
    create: bool,
    policy: StoragePolicy,
    key: [u8; 32],
) -> (Harness, Vec<ClientEvent>) {
    let host = NativeHost::open_encrypted(path, config(create, policy), key)
        .expect("open encrypted native host");
    start_harness(host)
}

impl Harness {
    fn exchange(&mut self, initial_frames: Vec<Frame>) -> Vec<ClientEvent> {
        let mut to_host: VecDeque<Frame> = initial_frames.into();
        let mut to_client = VecDeque::new();
        let mut client_events = Vec::new();
        let mut now = self.now;
        let mut iterations = 0;
        while !to_host.is_empty() || !to_client.is_empty() {
            iterations += 1;
            assert!(iterations < 10_000, "exchange did not quiesce");
            if let Some(frame) = to_host.pop_front() {
                let output = self.host.feed(&encode_frame(&frame), now).unwrap();
                to_client.extend(decode_all(&output));
            } else if let Some(frame) = to_client.pop_front() {
                let output = self.client.on_frame(frame, now).unwrap();
                client_events.extend(output.events);
                to_host.extend(output.frames);
            }
            now += 1;
        }
        self.now = now;
        client_events
    }

    fn request(&mut self, frame: Frame) -> Vec<ClientEvent> {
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

#[test]
fn native_host_handshake_and_device_queries() {
    let file = TestFile::new("queries");
    let (mut harness, client_events) = open_at(file.path(), true, StoragePolicy::default());
    assert_eq!(harness.client.state(), SessionState::Active);
    assert_eq!(harness.host.state(), SessionState::Active);
    assert_eq!(harness.host.capacity_blocks(), 16);
    assert_eq!(harness.host.allocated_blocks(), 0);
    assert_eq!(harness.host.committed_sequence(), 0);
    assert_eq!(harness.host.recovery_transactions(), 0);
    assert!(!harness.host.recovery_tail_discarded());
    assert_eq!(harness.host.store_generation(), 1);
    assert_eq!(harness.host.journal_bytes_used(), 0);
    assert_eq!(harness.host.pending_requests(), 0);
    assert_eq!(
        harness.host.policy(),
        StoragePolicy {
            read_only: false,
            allow_trim: true
        }
    );
    assert!(client_events
        .iter()
        .any(|event| matches!(event, ClientEvent::Opened { .. })));

    let info = harness.client.query_device_info(harness.now).unwrap();
    let events = harness.request(info.frame);
    let ResponsePayload::DeviceInfo(info) = response(&events) else {
        panic!("expected device info");
    };
    assert_eq!(info.vendor, "HyperDrive");
    assert_eq!(info.model, "HyperDrive Mobile");
    assert_eq!(info.serial, "687970657264726976652d6a6e692d31");
    assert_eq!(info.total_blocks, 16);
    assert_eq!(info.max_request_blocks, 8);
    assert_eq!(
        info.capabilities,
        hdp::CAPABILITY_TRIM | hdp::CAPABILITY_FLUSH | hdp::CAPABILITY_JOURNALING
    );

    let capacity = harness.client.query_capacity(harness.now).unwrap();
    let events = harness.request(capacity.frame);
    let ResponsePayload::Capacity(capacity) = response(&events) else {
        panic!("expected capacity");
    };
    assert_eq!(capacity.total_blocks, 16);
    assert_eq!(capacity.allocated_blocks, 0);
    assert_eq!(capacity.block_size, BLOCK_SIZE as u32);

    let recovery = harness.client.query_recovery(harness.now).unwrap();
    let events = harness.request(recovery.frame);
    let ResponsePayload::RecoveryStatus(status) = response(&events) else {
        panic!("expected recovery status");
    };
    assert_eq!(status.state, hdp::RECOVERY_STATE_CLEAN);
    assert_eq!(status.last_committed_sequence, 0);
}

#[test]
fn write_flush_close_reopen_preserves_data() {
    let file = TestFile::new("reopen");
    let data = block(7);
    {
        let (mut harness, _) = open_at(file.path(), true, StoragePolicy::default());
        let write = harness
            .client
            .begin_write(3, 1, WRITE_FLAG_FUA, data.clone(), harness.now)
            .unwrap();
        let events = harness.request(write.frame);
        assert!(matches!(response(&events), ResponsePayload::BlockWrite(_)));
        let flush = harness.client.begin_flush(1, harness.now).unwrap();
        let events = harness.request(flush.frame);
        let ResponsePayload::Flush(flush) = response(&events) else {
            panic!("expected flush response");
        };
        assert_eq!(flush.committed_sequence, harness.host.committed_sequence());
        assert_eq!(harness.host.allocated_blocks(), 1);
    }
    let (mut harness, _) = open_at(file.path(), false, StoragePolicy::default());
    assert_eq!(harness.host.recovery_transactions(), 0);
    assert!(!harness.host.recovery_tail_discarded());
    assert_eq!(harness.host.allocated_blocks(), 1);
    let read = harness.client.begin_read(3, 1, 0, harness.now).unwrap();
    let events = harness.request(read.frame);
    let ResponsePayload::BlockRead(read) = response(&events) else {
        panic!("expected read response");
    };
    assert_eq!(read.data, data);
}

#[test]
fn feed_accepts_fragmented_handshake_chunks() {
    let file = TestFile::new("fragmented");
    let mut host =
        NativeHost::open(file.path(), config(true, StoragePolicy::default())).expect("open host");
    let mut client = ClientSession::new(client_config()).expect("create client");
    let started = client.start([0x11; 16], 0).expect("start client");
    let mut outbound = Vec::new();
    for frame in started.frames {
        outbound.extend_from_slice(&encode_frame(&frame));
    }
    assert!(outbound.len() > 2);
    let split = outbound.len() / 2;
    let first = host.feed(&outbound[..split], 0).unwrap();
    assert!(first.is_empty());
    let second = host.feed(&outbound[split..], 1).unwrap();
    let frames = decode_all(&second);
    assert!(!frames.is_empty());
    let mut to_client = VecDeque::from(frames);
    let mut client_events = Vec::new();
    let mut to_host = VecDeque::new();
    let mut now = 2;
    while !to_host.is_empty() || !to_client.is_empty() {
        if let Some(frame) = to_client.pop_front() {
            let output = client.on_frame(frame, now).unwrap();
            client_events.extend(output.events);
            to_host.extend(output.frames);
        } else if let Some(frame) = to_host.pop_front() {
            let output = host.feed(&encode_frame(&frame), now).unwrap();
            to_client.extend(decode_all(&output));
        }
        now += 1;
    }
    assert!(client_events
        .iter()
        .any(|event| matches!(event, ClientEvent::Opened { .. })));
    assert_eq!(host.state(), SessionState::Active);
}

#[test]
fn encrypted_host_roundtrip_queries_and_mode_errors() {
    let file = TestFile::new("encrypted");
    let key = [0x5a; 32];
    let wrong_key = [0x11; 32];
    let data = block(9);
    {
        let (mut harness, events) =
            open_encrypted_at(file.path(), true, StoragePolicy::default(), key);
        assert_eq!(harness.client.state(), SessionState::Active);
        assert_eq!(harness.host.state(), SessionState::Active);
        assert!(events
            .iter()
            .any(|event| matches!(event, ClientEvent::Opened { .. })));
        assert!(harness.host.is_encrypted());
        assert_eq!(harness.host.key_epoch(), 1);
        assert_eq!(harness.host.format_version(), 2);
        let write = harness
            .client
            .begin_write(5, 1, WRITE_FLAG_FUA, data.clone(), harness.now)
            .unwrap();
        let events = harness.request(write.frame);
        assert!(matches!(response(&events), ResponsePayload::BlockWrite(_)));
        let flush = harness.client.begin_flush(1, harness.now).unwrap();
        let events = harness.request(flush.frame);
        assert!(matches!(response(&events), ResponsePayload::Flush(_)));
        assert_eq!(harness.host.allocated_blocks(), 1);
    }
    {
        let (mut harness, _) = open_encrypted_at(file.path(), false, StoragePolicy::default(), key);
        assert!(harness.host.is_encrypted());
        assert_eq!(harness.host.key_epoch(), 1);
        assert_eq!(harness.host.format_version(), 2);
        let read = harness.client.begin_read(5, 1, 0, harness.now).unwrap();
        let events = harness.request(read.frame);
        let ResponsePayload::BlockRead(read) = response(&events) else {
            panic!("expected read response");
        };
        assert_eq!(read.data, data);
    }
    let error = NativeHost::open_encrypted(
        file.path(),
        config(false, StoragePolicy::default()),
        wrong_key,
    )
    .expect_err("wrong key must be rejected");
    let message = error.to_string();
    assert!(
        matches!(error, NativeError::Store(StoreError::WrongKey)),
        "{message}"
    );
    let error = NativeHost::open(file.path(), config(false, StoragePolicy::default()))
        .expect_err("legacy plaintext open must reject encrypted store");
    let message = error.to_string();
    assert!(
        matches!(error, NativeError::Store(StoreError::Encrypted)),
        "{message}"
    );

    let legacy = TestFile::new("legacy");
    {
        let (harness, _) = open_at(legacy.path(), true, StoragePolicy::default());
        assert!(!harness.host.is_encrypted());
        assert_eq!(harness.host.key_epoch(), 0);
        assert_eq!(harness.host.format_version(), 1);
    }
    let error =
        NativeHost::open_encrypted(legacy.path(), config(false, StoragePolicy::default()), key)
            .expect_err("encrypted open must reject plaintext store");
    let message = error.to_string();
    assert!(
        matches!(error, NativeError::Store(StoreError::NotEncrypted)),
        "{message}"
    );
}

#[test]
fn encrypted_create_refuses_existing_file_without_corrupting_store() {
    let file = TestFile::new("encrypted-create-existing");
    let key = [0x6b; 32];
    let data = block(4);
    {
        let (mut harness, _) = open_encrypted_at(file.path(), true, StoragePolicy::default(), key);
        let write = harness
            .client
            .begin_write(2, 1, WRITE_FLAG_FUA, data.clone(), harness.now)
            .unwrap();
        let events = harness.request(write.frame);
        assert!(matches!(response(&events), ResponsePayload::BlockWrite(_)));
        let flush = harness.client.begin_flush(1, harness.now).unwrap();
        let events = harness.request(flush.frame);
        assert!(matches!(response(&events), ResponsePayload::Flush(_)));
    }
    let before = fs::read(file.path()).expect("read existing store");
    assert!(!before.is_empty());
    let error =
        NativeHost::open_encrypted(file.path(), config(true, StoragePolicy::default()), key)
            .expect_err("create on existing store must fail");
    match error {
        NativeError::Store(StoreError::Io(error)) => {
            assert_eq!(error.kind(), std::io::ErrorKind::AlreadyExists);
        }
        other => panic!("unexpected error: {other}"),
    }
    let after = fs::read(file.path()).expect("read existing store after rejected create");
    assert_eq!(before, after);

    let (mut harness, _) = open_encrypted_at(file.path(), false, StoragePolicy::default(), key);
    let read = harness.client.begin_read(2, 1, 0, harness.now).unwrap();
    let events = harness.request(read.frame);
    let ResponsePayload::BlockRead(read) = response(&events) else {
        panic!("expected read response");
    };
    assert_eq!(read.data, data);
}

#[test]
fn read_only_policy_is_reported_and_blocks_writes() {
    let policy = StoragePolicy {
        read_only: true,
        allow_trim: false,
    };
    let file = TestFile::new("read-only");
    let (mut harness, _) = open_at(file.path(), true, policy);
    let limits = harness.client.limits().expect("negotiated limits");
    assert_eq!(
        limits.session_flags & SESSION_FLAG_READ_ONLY,
        SESSION_FLAG_READ_ONLY
    );
    assert_eq!(limits.session_flags & SESSION_FLAG_ALLOW_TRIM, 0);
    assert!(harness.host.policy().read_only);
    assert!(!harness.host.policy().allow_trim);
    assert!(matches!(
        harness
            .client
            .begin_write(0, 1, WRITE_FLAG_FUA, block(1), harness.now),
        Err(SessionError::ReadOnly)
    ));
    let read = harness.client.begin_read(0, 1, 0, harness.now).unwrap();
    let events = harness.request(read.frame);
    let ResponsePayload::BlockRead(read) = response(&events) else {
        panic!("expected read response");
    };
    assert_eq!(read.data, vec![0u8; BLOCK_SIZE]);
}
