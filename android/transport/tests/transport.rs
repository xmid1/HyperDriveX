#![allow(clippy::unwrap_used)]

use std::fs;
use std::io::{Read, Write};
use std::net::{Ipv6Addr, SocketAddr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use hdp::session::{
    ClientAuth, ClientConfig, ClientEvent, ClientSession, ResponsePayload, ServerConfig,
    SessionState, Timeouts, AUTH_TLS_EXPORTER_LABEL,
};
use hdp::{
    BlockReadResponse, BlockWriteResponse, Flags, Frame, MessageType, SessionReset,
    MAX_PAYLOAD_LEN, SESSION_FLAG_ALLOW_TRIM, WRITE_FLAG_FUA,
};
use hyperdrive_android_transport::{TransportConfig, TransportServer, MAX_CONCURRENT_CONNECTIONS};
use hyperdrive_hdp_io::{write_frame, FrameReader};
use hyperdrive_secure_transport::{
    connect_client, pair_as_client, DeviceIdentity, PairingOffer, PairingStatus, TlsClient,
};
use hyperdrive_server::ServerHost;
use hyperdrive_storage::{
    StorageDeviceInfo, StoragePolicy, StorageService, Store, StoreConfig, BLOCK_SIZE,
};

static NEXT_ID: AtomicU64 = AtomicU64::new(0);

struct TestFile {
    path: PathBuf,
}

impl TestFile {
    fn new(name: &str) -> Self {
        let directory = std::env::temp_dir().join("hyperdrive-android-transport-tests");
        fs::create_dir_all(&directory).expect("create test directory");
        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        let path = directory.join(format!("{name}-{}-{id}", std::process::id()));
        let _ = fs::remove_file(&path);
        Self { path }
    }
}

impl Drop for TestFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

fn store_config() -> StoreConfig {
    StoreConfig {
        capacity_blocks: 8,
        journal_bytes: 256 * 1024,
        checkpoint_bytes: 64 * 1024,
        disk_uuid: *b"hyperdrive-trn-t",
    }
}

fn device_info() -> StorageDeviceInfo {
    StorageDeviceInfo {
        vendor: "HyperDrive".to_owned(),
        model: "Test Store".to_owned(),
        serial: "TRANSPORT-001".to_owned(),
        firmware: "0.1".to_owned(),
        max_request_blocks: 4,
        capabilities: 0,
    }
}

fn server_config() -> ServerConfig {
    ServerConfig {
        device_name: "Test Phone".to_owned(),
        block_size: BLOCK_SIZE as u32,
        total_blocks: 8,
        max_request_blocks: 4,
        max_inflight: 4,
        allow_trim: true,
        force_read_only: false,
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
        client_id: 3,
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

struct RunningServer {
    transport: TransportServer,
    identity: DeviceIdentity,
    _file: TestFile,
}

fn start_server() -> RunningServer {
    start_server_with_bind("127.0.0.1:0")
}

fn start_server_with_bind(bind_addr: &str) -> RunningServer {
    let file = TestFile::new("server");
    let (store, report) = Store::create(&file.path, &store_config()).expect("create store");
    let service = StorageService::new(store, report, device_info(), StoragePolicy::default())
        .expect("create service");
    let host = ServerHost::new(service, server_config(), [0; 16], 1).expect("create host");
    let host = Arc::new(Mutex::new(host));
    let identity = DeviceIdentity::generate().expect("server identity");
    let transport_identity =
        DeviceIdentity::from_bundle(&identity.to_bundle()).expect("copy identity");
    let transport = TransportServer::start(
        transport_identity,
        host,
        TransportConfig {
            bind_addr: bind_addr.parse().expect("bind address"),
            require_auth: true,
            paired_clients: Vec::new(),
        },
    )
    .expect("start transport");
    RunningServer {
        transport,
        identity,
        _file: file,
    }
}

fn unix_ms() -> u64 {
    u64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock")
            .as_millis(),
    )
    .unwrap()
}

fn connect_tls(
    identity: &DeviceIdentity,
    server_fingerprint: [u8; 32],
    endpoint: &str,
) -> hyperdrive_secure_transport::ClientStream {
    let tls_client = TlsClient::new_pinned(identity, server_fingerprint).expect("client config");
    let tcp = TcpStream::connect(endpoint).expect("connect");
    tcp.set_read_timeout(Some(Duration::from_secs(5)))
        .expect("read timeout");
    tcp.set_write_timeout(Some(Duration::from_secs(5)))
        .expect("write timeout");
    connect_client(&tls_client, tcp).expect("connect TLS")
}

fn wait_for(timeout: Duration, mut condition: impl FnMut() -> bool) {
    let start = Instant::now();
    while !condition() {
        assert!(start.elapsed() < timeout, "condition timed out");
        thread::sleep(Duration::from_millis(10));
    }
}

fn establish_pairing(server: &TransportServer, client_identity: &DeviceIdentity) -> PairingOffer {
    let encoded = server
        .create_pairing_offer("127.0.0.1", unix_ms())
        .expect("pairing offer");
    let offer = PairingOffer::decode(&encoded).expect("decode offer");
    assert_eq!(offer.endpoint(), format!("127.0.0.1:{}", server.port()));

    let mut wrong_stream = connect_tls(
        client_identity,
        *offer.server_fingerprint(),
        offer.endpoint(),
    );
    let wrong_status =
        pair_as_client(&mut wrong_stream, &[0x99; 32]).expect("wrong pairing response");
    assert_eq!(wrong_status, PairingStatus::InvalidToken);
    drop(wrong_stream);
    assert_eq!(server.snapshot().paired_clients, 0);

    let mut pairing_stream = connect_tls(
        client_identity,
        *offer.server_fingerprint(),
        offer.endpoint(),
    );
    let status = pair_as_client(&mut pairing_stream, offer.token()).expect("pairing");
    assert_eq!(status, PairingStatus::Accepted);
    drop(pairing_stream);
    wait_for(Duration::from_secs(3), || {
        server.snapshot().paired_clients == 1
    });
    let snapshot = server.snapshot();
    assert_eq!(snapshot.total_pairings, 1);
    assert!(!snapshot.pairing_active);
    offer
}

fn pump_handshake(
    stream: &mut hyperdrive_secure_transport::ClientStream,
    reader: &mut FrameReader,
    session: &mut ClientSession,
) -> Vec<ClientEvent> {
    let mut pending: Vec<Frame> = session
        .start([0x11; 16], 1_000_000)
        .expect("start session")
        .frames;
    let mut events = Vec::new();
    for now in 1_000_000_u64..1_000_032 {
        for frame in &pending {
            write_frame(stream, frame).expect("write handshake frame");
        }
        pending.clear();
        if matches!(session.state(), SessionState::Active | SessionState::Failed) {
            break;
        }
        stream.flush().expect("flush handshake");
        let frame = reader
            .read_frame(stream)
            .expect("read handshake frame")
            .expect("handshake frame present");
        let output = session
            .on_frame(frame, now)
            .expect("process handshake frame");
        events.extend(output.events);
        pending.extend(output.frames);
    }
    events
}

#[test]
fn pairs_rejects_bad_token_then_serves_authenticated_storage_and_session_reset() {
    let running = start_server();
    let client_identity = DeviceIdentity::generate().expect("client identity");
    let offer = establish_pairing(&running.transport, &client_identity);

    let mut stream = connect_tls(
        &client_identity,
        *offer.server_fingerprint(),
        offer.endpoint(),
    );
    let mut exporter = [0_u8; 32];
    stream
        .export_keying_material(&mut exporter, AUTH_TLS_EXPORTER_LABEL, None)
        .expect("TLS exporter");
    let mut session = ClientSession::new(client_config())
        .expect("client session")
        .with_auth(ClientAuth::tls_exporter(exporter));
    let mut reader = FrameReader::new();
    let events = pump_handshake(&mut stream, &mut reader, &mut session);
    assert_eq!(session.state(), SessionState::Active);
    assert!(events
        .iter()
        .any(|event| matches!(event, ClientEvent::Opened { .. })));

    let data: Vec<u8> = (0..BLOCK_SIZE)
        .map(|index| (index as u8).wrapping_mul(3).wrapping_add(7))
        .collect();
    let write = session
        .begin_write(0, 1, WRITE_FLAG_FUA, data.clone(), 2_000_000)
        .expect("write request");
    write_frame(&mut stream, &write.frame).expect("write request frame");
    stream.flush().expect("flush write");
    let response = reader
        .read_frame(&mut stream)
        .expect("read write response")
        .expect("write response present");
    let output = session
        .on_frame(response, 2_000_001)
        .expect("write response on frame");
    assert!(output.events.iter().any(|event| matches!(
        event,
        ClientEvent::Response {
            response: ResponsePayload::BlockWrite(BlockWriteResponse {
                lba: 0,
                block_count: 1,
                status: 0,
                ..
            }),
            ..
        }
    )));

    let read = session
        .begin_read(0, 1, 0, 2_000_002)
        .expect("read request");
    write_frame(&mut stream, &read.frame).expect("read request frame");
    stream.flush().expect("flush read");
    let response = reader
        .read_frame(&mut stream)
        .expect("read read response")
        .expect("read response present");
    let output = session
        .on_frame(response, 2_000_003)
        .expect("read response on frame");
    assert!(output.events.iter().any(|event| matches!(
        event,
        ClientEvent::Response {
            response: ResponsePayload::BlockRead(BlockReadResponse {
                lba: 0,
                block_count: 1,
                status: 0,
                data: actual,
            }),
            ..
        } if actual == &data
    )));

    drop(stream);
    wait_for(Duration::from_secs(3), || {
        running.transport.snapshot().active_sessions == 0
    });
    let first = running.transport.snapshot();
    assert_eq!(first.total_sessions, 1);

    let mut second_stream = connect_tls(
        &client_identity,
        *offer.server_fingerprint(),
        offer.endpoint(),
    );
    let mut second_exporter = [0_u8; 32];
    second_stream
        .export_keying_material(&mut second_exporter, AUTH_TLS_EXPORTER_LABEL, None)
        .expect("second TLS exporter");
    assert_ne!(exporter, second_exporter);
    let mut second_session = ClientSession::new(client_config())
        .expect("second client session")
        .with_auth(ClientAuth::tls_exporter(second_exporter));
    let mut second_reader = FrameReader::new();
    pump_handshake(&mut second_stream, &mut second_reader, &mut second_session);
    assert_eq!(second_session.state(), SessionState::Active);

    let read = second_session
        .begin_read(0, 1, 0, 3_000_000)
        .expect("read after reconnect");
    write_frame(&mut second_stream, &read.frame).expect("write read frame");
    second_stream.flush().expect("flush read frame");
    let response = second_reader
        .read_frame(&mut second_stream)
        .expect("read response")
        .expect("response present");
    let output = second_session
        .on_frame(response, 3_000_001)
        .expect("process read response");
    assert!(output.events.iter().any(|event| matches!(
        event,
        ClientEvent::Response {
            response: ResponsePayload::BlockRead(BlockReadResponse {
                lba: 0,
                block_count: 1,
                status: 0,
                data: actual,
            }),
            ..
        } if actual == &data
    )));

    drop(second_stream);
    wait_for(Duration::from_secs(3), || {
        running.transport.snapshot().active_sessions == 0
    });
    let snapshot = running.transport.snapshot();
    assert_eq!(snapshot.total_sessions, 2);
    assert_eq!(snapshot.paired_clients, 1);
    assert_eq!(snapshot.total_pairings, 1);
    assert_eq!(snapshot.failed_connections, 1);
}

#[test]
fn session_reset_resumes_suspended_hdp_session_without_new_session_id() {
    let running = start_server();
    let client_identity = DeviceIdentity::generate().expect("client identity");
    let offer = establish_pairing(&running.transport, &client_identity);

    let mut stream = connect_tls(
        &client_identity,
        *offer.server_fingerprint(),
        offer.endpoint(),
    );
    let mut exporter = [0_u8; 32];
    stream
        .export_keying_material(&mut exporter, AUTH_TLS_EXPORTER_LABEL, None)
        .expect("TLS exporter");
    let mut session = ClientSession::new(client_config())
        .expect("client session")
        .with_auth(ClientAuth::tls_exporter(exporter));
    let mut reader = FrameReader::new();
    pump_handshake(&mut stream, &mut reader, &mut session);
    assert_eq!(session.state(), SessionState::Active);
    let original_session_id = session.session_id();
    assert_ne!(original_session_id, 0);

    let data: Vec<u8> = (0..BLOCK_SIZE)
        .map(|index| (index as u8).wrapping_mul(9).wrapping_add(1))
        .collect();
    let write = session
        .begin_write(0, 1, WRITE_FLAG_FUA, data.clone(), 2_000_000)
        .expect("write request");
    write_frame(&mut stream, &write.frame).expect("write request frame");
    stream.flush().expect("flush write");
    let response = reader
        .read_frame(&mut stream)
        .expect("read write response")
        .expect("write response present");
    let output = session
        .on_frame(response, 2_000_001)
        .expect("write response on frame");
    assert!(output.events.iter().any(|event| matches!(
        event,
        ClientEvent::Response {
            response: ResponsePayload::BlockWrite(BlockWriteResponse {
                lba: 0,
                block_count: 1,
                status: 0,
                ..
            }),
            ..
        }
    )));

    // Losing the TLS connection suspends the Android-side HDP session without
    // discarding its state or counting a new session.
    drop(stream);
    wait_for(Duration::from_secs(3), || {
        running.transport.snapshot().active_sessions == 0
    });
    let before = running.transport.snapshot();
    assert_eq!(before.total_sessions, 1);
    assert_eq!(before.active_sessions, 0);

    // The same ClientSession reconnects with SESSION_RESET instead of a fresh
    // HELLO/AUTH handshake.
    let lost = session
        .on_transport_lost(2_000_002)
        .expect("client transport lost");
    assert_eq!(session.state(), SessionState::Suspended);
    assert!(lost
        .events
        .iter()
        .any(|event| matches!(event, ClientEvent::Suspended { .. })));

    let mut resumed_stream = connect_tls(
        &client_identity,
        *offer.server_fingerprint(),
        offer.endpoint(),
    );
    let last_committed_sequence = session.last_committed_sequence();
    let reset = session
        .begin_reset(last_committed_sequence, 2_000_003)
        .expect("begin SESSION_RESET");
    assert_eq!(session.state(), SessionState::ResetSent);
    write_frame(&mut resumed_stream, &reset.frame).expect("write SESSION_RESET");
    resumed_stream.flush().expect("flush SESSION_RESET");
    let mut resumed_reader = FrameReader::new();
    let response = resumed_reader
        .read_frame(&mut resumed_stream)
        .expect("read SESSION_RESET_ACK")
        .expect("SESSION_RESET_ACK present");
    let output = session
        .on_frame(response, 2_000_004)
        .expect("process SESSION_RESET_ACK");
    assert_eq!(session.state(), SessionState::Active);
    assert_eq!(session.session_id(), original_session_id);
    assert!(output
        .events
        .iter()
        .any(|event| matches!(event, ClientEvent::ResetComplete { .. })));

    // The resumed association can use the negotiated limits again and sees the
    // data written before the transport loss.
    let read = session
        .begin_read(0, 1, 0, 2_000_005)
        .expect("read after reset");
    write_frame(&mut resumed_stream, &read.frame).expect("write read frame");
    resumed_stream.flush().expect("flush read");
    let response = resumed_reader
        .read_frame(&mut resumed_stream)
        .expect("read response")
        .expect("read response present");
    let output = session
        .on_frame(response, 2_000_006)
        .expect("process read response");
    assert!(output.events.iter().any(|event| matches!(
        event,
        ClientEvent::Response {
            response: ResponsePayload::BlockRead(BlockReadResponse {
                lba: 0,
                block_count: 1,
                status: 0,
                data: actual,
            }),
            ..
        } if actual == &data
    )));

    drop(resumed_stream);
    wait_for(Duration::from_secs(3), || {
        running.transport.snapshot().active_sessions == 0
    });
    let snapshot = running.transport.snapshot();
    assert_eq!(snapshot.total_sessions, 1);
    assert_eq!(snapshot.paired_clients, 1);
    assert_eq!(snapshot.total_pairings, 1);
}

#[test]
fn stray_session_reset_without_suspended_session_is_rejected() {
    let running = start_server();
    let client_identity = DeviceIdentity::generate().expect("client identity");
    let offer = establish_pairing(&running.transport, &client_identity);
    let mut stream = connect_tls(
        &client_identity,
        *offer.server_fingerprint(),
        offer.endpoint(),
    );
    let payload = SessionReset {
        last_committed_sequence: 0,
    }
    .encode()
    .expect("reset payload");
    let frame = Frame::new(
        MessageType::SessionReset,
        Flags::REQUEST,
        11,
        0xDEAD_BEEF,
        1,
        payload,
    )
    .expect("reset frame");
    write_frame(&mut stream, &frame).expect("write stray SESSION_RESET");
    stream.flush().expect("flush stray SESSION_RESET");
    let mut reader = FrameReader::new();
    assert!(
        !matches!(reader.read_frame(&mut stream), Ok(Some(_))),
        "server must not answer a stray SESSION_RESET"
    );
    drop(stream);
    wait_for(Duration::from_secs(3), || {
        running.transport.snapshot().active_sessions == 0
    });
    let snapshot = running.transport.snapshot();
    assert_eq!(snapshot.total_sessions, 0);
    assert!(snapshot
        .last_error
        .as_deref()
        .unwrap_or_default()
        .contains("SESSION_RESET rejected"));
}

#[test]
fn wrong_tls_exporter_proof_is_rejected() {
    let running = start_server();
    let client_identity = DeviceIdentity::generate().expect("client identity");
    let offer = establish_pairing(&running.transport, &client_identity);

    let mut stream = connect_tls(
        &client_identity,
        *offer.server_fingerprint(),
        offer.endpoint(),
    );
    let mut session = ClientSession::new(client_config())
        .expect("client session")
        .with_auth(ClientAuth::tls_exporter([0xAA; 32]));
    let mut reader = FrameReader::new();
    let events = pump_handshake(&mut stream, &mut reader, &mut session);
    assert_eq!(session.state(), SessionState::Failed);
    assert!(events
        .iter()
        .any(|event| matches!(event, ClientEvent::AuthFailed { .. })));
    wait_for(Duration::from_secs(3), || {
        running.transport.snapshot().active_sessions == 0
    });
    let snapshot = running.transport.snapshot();
    assert_eq!(snapshot.total_sessions, 1);
    assert!(snapshot.last_error.is_some());
}

#[test]
fn rejects_unpaired_connection_when_no_pairing_offer_is_active() {
    let running = start_server();
    let client_identity = DeviceIdentity::generate().expect("client identity");
    let tls_client = TlsClient::new_pinned(&client_identity, *running.identity.fingerprint())
        .expect("client config");
    let tcp = TcpStream::connect(("127.0.0.1", running.transport.port())).expect("connect");
    tcp.set_read_timeout(Some(Duration::from_secs(2)))
        .expect("timeout");
    let result = connect_client(&tls_client, tcp);
    assert!(result.is_err());
    wait_for(Duration::from_secs(3), || {
        running.transport.snapshot().failed_connections >= 1
    });
    let snapshot = running.transport.snapshot();
    assert_eq!(snapshot.paired_clients, 0);
    assert_eq!(snapshot.total_sessions, 0);
}

#[test]
fn stalled_tls_handshake_does_not_block_pairing_or_shutdown() {
    let mut running = start_server();
    let client_identity = DeviceIdentity::generate().expect("client identity");
    let encoded = running
        .transport
        .create_pairing_offer("127.0.0.1", unix_ms())
        .expect("pairing offer");
    let offer = PairingOffer::decode(&encoded).expect("decode offer");

    let stalled = TcpStream::connect(offer.endpoint()).expect("stalled TCP connection");
    wait_for(Duration::from_secs(3), || {
        running.transport.snapshot().active_connections == 1
    });

    let mut pairing_stream = connect_tls(
        &client_identity,
        *offer.server_fingerprint(),
        offer.endpoint(),
    );
    let status = pair_as_client(&mut pairing_stream, offer.token()).expect("pairing");
    assert_eq!(status, PairingStatus::Accepted);
    wait_for(Duration::from_secs(3), || {
        running.transport.snapshot().paired_clients == 1
    });

    let started = Instant::now();
    running.transport.shutdown().expect("shutdown");
    let elapsed = started.elapsed();
    assert!(
        elapsed < Duration::from_secs(3),
        "shutdown waited on stalled TLS handshake: {elapsed:?}"
    );
    let snapshot = running.transport.snapshot();
    assert!(!snapshot.running);
    assert_eq!(snapshot.active_connections, 0);
    drop(stalled);
    drop(pairing_stream);
}

#[test]
fn stalled_pairing_request_does_not_block_concurrent_pairing() {
    let mut running = start_server();
    let stalled_identity = DeviceIdentity::generate().expect("stalled identity");
    let pairing_identity = DeviceIdentity::generate().expect("pairing identity");
    let encoded = running
        .transport
        .create_pairing_offer("127.0.0.1", unix_ms())
        .expect("pairing offer");
    let offer = PairingOffer::decode(&encoded).expect("decode offer");

    let stalled = connect_tls(
        &stalled_identity,
        *offer.server_fingerprint(),
        offer.endpoint(),
    );
    wait_for(Duration::from_secs(3), || {
        running.transport.snapshot().active_connections == 1
    });
    // Let the stalled worker enter the pairing request read before the second
    // client connects.
    thread::sleep(Duration::from_millis(100));

    let mut pairing_stream = connect_tls(
        &pairing_identity,
        *offer.server_fingerprint(),
        offer.endpoint(),
    );
    let status = pair_as_client(&mut pairing_stream, offer.token()).expect("pairing");
    assert_eq!(status, PairingStatus::Accepted);
    wait_for(Duration::from_secs(3), || {
        running.transport.snapshot().paired_clients == 1
    });
    let snapshot = running.transport.snapshot();
    assert_eq!(snapshot.total_pairings, 1);
    assert_eq!(snapshot.paired_clients, 1);

    let started = Instant::now();
    running.transport.shutdown().expect("shutdown");
    let elapsed = started.elapsed();
    assert!(
        elapsed < Duration::from_secs(3),
        "shutdown waited on stalled pairing request: {elapsed:?}"
    );
    let snapshot = running.transport.snapshot();
    assert!(!snapshot.running);
    assert_eq!(snapshot.active_connections, 0);
    drop(pairing_stream);
    drop(stalled);
}

#[test]
fn active_hdp_session_does_not_block_another_client_pairing() {
    let running = start_server();
    let active_identity = DeviceIdentity::generate().expect("active client identity");
    let first_offer = establish_pairing(&running.transport, &active_identity);

    let mut stream = connect_tls(
        &active_identity,
        *first_offer.server_fingerprint(),
        first_offer.endpoint(),
    );
    let mut exporter = [0_u8; 32];
    stream
        .export_keying_material(&mut exporter, AUTH_TLS_EXPORTER_LABEL, None)
        .expect("TLS exporter");
    let mut session = ClientSession::new(client_config())
        .expect("client session")
        .with_auth(ClientAuth::tls_exporter(exporter));
    let mut reader = FrameReader::new();
    pump_handshake(&mut stream, &mut reader, &mut session);
    assert_eq!(session.state(), SessionState::Active);
    wait_for(Duration::from_secs(3), || {
        running.transport.snapshot().active_sessions == 1
    });

    let other_identity = DeviceIdentity::generate().expect("other client identity");
    let encoded = running
        .transport
        .create_pairing_offer("127.0.0.1", unix_ms())
        .expect("second pairing offer");
    let second_offer = PairingOffer::decode(&encoded).expect("decode second offer");
    let mut second_stream = connect_tls(
        &other_identity,
        *second_offer.server_fingerprint(),
        second_offer.endpoint(),
    );
    let status = pair_as_client(&mut second_stream, second_offer.token()).expect("second pairing");
    assert_eq!(status, PairingStatus::Accepted);
    wait_for(Duration::from_secs(3), || {
        running.transport.snapshot().paired_clients == 2
    });
    let snapshot = running.transport.snapshot();
    assert_eq!(snapshot.total_pairings, 2);
    assert_eq!(snapshot.total_sessions, 1);
    assert_eq!(snapshot.active_sessions, 1);
    assert!(!snapshot.pairing_active);

    let read = session
        .begin_read(0, 1, 0, 2_000_000)
        .expect("read during active session");
    write_frame(&mut stream, &read.frame).expect("write read frame");
    stream.flush().expect("flush read frame");
    let response = reader
        .read_frame(&mut stream)
        .expect("read response")
        .expect("response present");
    let output = session
        .on_frame(response, 2_000_001)
        .expect("process read response");
    assert!(output.events.iter().any(|event| matches!(
        event,
        ClientEvent::Response {
            response: ResponsePayload::BlockRead(BlockReadResponse {
                lba: 0,
                block_count: 1,
                status: 0,
                ..
            }),
            ..
        }
    )));
    assert_eq!(session.state(), SessionState::Active);

    drop(second_stream);
    drop(stream);
    wait_for(Duration::from_secs(3), || {
        running.transport.snapshot().active_sessions == 0
    });
}

#[test]
fn paired_client_can_pair_again_while_offer_is_active() {
    let running = start_server();
    let client_identity = DeviceIdentity::generate().expect("client identity");
    let _first_offer = establish_pairing(&running.transport, &client_identity);

    let encoded = running
        .transport
        .create_pairing_offer("127.0.0.1", unix_ms())
        .expect("second pairing offer");
    let offer = PairingOffer::decode(&encoded).expect("decode second offer");
    let mut pairing_stream = connect_tls(
        &client_identity,
        *offer.server_fingerprint(),
        offer.endpoint(),
    );
    let status = pair_as_client(&mut pairing_stream, offer.token()).expect("re-pairing");
    assert_eq!(status, PairingStatus::Accepted);
    drop(pairing_stream);

    wait_for(Duration::from_secs(3), || {
        let snapshot = running.transport.snapshot();
        !snapshot.pairing_active && snapshot.active_connections == 0
    });
    let snapshot = running.transport.snapshot();
    assert_eq!(snapshot.paired_clients, 1);
    assert_eq!(snapshot.total_pairings, 2);
    assert_eq!(snapshot.total_sessions, 0);
}

#[test]
fn paired_client_hdp_session_opens_during_active_pairing_offer() {
    let running = start_server();
    let client_identity = DeviceIdentity::generate().expect("client identity");
    let _first_offer = establish_pairing(&running.transport, &client_identity);

    let encoded = running
        .transport
        .create_pairing_offer("127.0.0.1", unix_ms())
        .expect("second pairing offer");
    let active_offer = PairingOffer::decode(&encoded).expect("decode second offer");
    assert!(running.transport.snapshot().pairing_active);

    let mut stream = connect_tls(
        &client_identity,
        *active_offer.server_fingerprint(),
        active_offer.endpoint(),
    );
    let mut exporter = [0_u8; 32];
    stream
        .export_keying_material(&mut exporter, AUTH_TLS_EXPORTER_LABEL, None)
        .expect("TLS exporter");
    let mut session = ClientSession::new(client_config())
        .expect("client session")
        .with_auth(ClientAuth::tls_exporter(exporter));
    let mut reader = FrameReader::new();
    let events = pump_handshake(&mut stream, &mut reader, &mut session);
    assert_eq!(session.state(), SessionState::Active);
    assert!(events
        .iter()
        .any(|event| matches!(event, ClientEvent::Opened { .. })));
    assert!(running.transport.snapshot().pairing_active);

    drop(stream);
    wait_for(Duration::from_secs(3), || {
        running.transport.snapshot().active_sessions == 0
    });
}

fn ipv6_loopback_available() -> bool {
    TcpListener::bind(SocketAddr::from((Ipv6Addr::LOCALHOST, 0))).is_ok()
}

#[test]
fn unspecified_bind_serves_ipv4_and_ipv6_pairing() {
    let ipv6 = ipv6_loopback_available();
    for bind_addr in ["0.0.0.0:0", "[::]:0"] {
        let running = start_server_with_bind(bind_addr);
        let port = running.transport.port();
        assert_ne!(port, 0, "assigned port for {bind_addr}");

        let v4_identity = DeviceIdentity::generate().expect("IPv4 client identity");
        let encoded = running
            .transport
            .create_pairing_offer("127.0.0.1", unix_ms())
            .expect("IPv4 offer");
        let v4_offer = PairingOffer::decode(&encoded).expect("decode IPv4 offer");
        assert_eq!(v4_offer.endpoint(), format!("127.0.0.1:{port}"));
        let mut v4_stream = connect_tls(
            &v4_identity,
            *v4_offer.server_fingerprint(),
            v4_offer.endpoint(),
        );
        let status = pair_as_client(&mut v4_stream, v4_offer.token()).expect("IPv4 pairing");
        assert_eq!(status, PairingStatus::Accepted, "IPv4 pair for {bind_addr}");
        wait_for(Duration::from_secs(3), || {
            running.transport.snapshot().paired_clients == 1
        });
        drop(v4_stream);

        let expected_pairs = if ipv6 {
            let v6_identity = DeviceIdentity::generate().expect("IPv6 client identity");
            let encoded = running
                .transport
                .create_pairing_offer("::1", unix_ms())
                .expect("IPv6 offer");
            let v6_offer = PairingOffer::decode(&encoded).expect("decode IPv6 offer");
            assert_eq!(v6_offer.endpoint(), format!("[::1]:{port}"));
            let mut v6_stream = connect_tls(
                &v6_identity,
                *v6_offer.server_fingerprint(),
                v6_offer.endpoint(),
            );
            let status = pair_as_client(&mut v6_stream, v6_offer.token()).expect("IPv6 pairing");
            assert_eq!(status, PairingStatus::Accepted, "IPv6 pair for {bind_addr}");
            wait_for(Duration::from_secs(3), || {
                running.transport.snapshot().paired_clients == 2
            });
            drop(v6_stream);
            2
        } else {
            1
        };
        let snapshot = running.transport.snapshot();
        assert_eq!(snapshot.paired_clients, expected_pairs);
        assert_eq!(
            snapshot.total_pairings,
            u64::try_from(expected_pairs).unwrap()
        );
        assert!(!snapshot.pairing_active);
    }
}

#[test]
fn connection_cap_rejects_cleanly_and_recovers_after_stalled_clients_close() {
    let running = start_server();
    let client_identity = DeviceIdentity::generate().expect("client identity");
    let encoded = running
        .transport
        .create_pairing_offer("127.0.0.1", unix_ms())
        .expect("pairing offer");
    let offer = PairingOffer::decode(&encoded).expect("decode offer");
    let cap = usize::try_from(MAX_CONCURRENT_CONNECTIONS).unwrap();

    let mut stalled = Vec::with_capacity(cap);
    for _ in 0..cap {
        stalled.push(TcpStream::connect(offer.endpoint()).expect("stalled TCP connection"));
    }
    wait_for(Duration::from_secs(5), || {
        running.transport.snapshot().active_connections == MAX_CONCURRENT_CONNECTIONS
    });

    let mut rejected = TcpStream::connect(offer.endpoint()).expect("extra TCP connection");
    rejected
        .set_read_timeout(Some(Duration::from_secs(2)))
        .expect("rejected read timeout");
    wait_for(Duration::from_secs(3), || {
        let snapshot = running.transport.snapshot();
        snapshot.failed_connections >= 1
            && snapshot
                .last_error
                .as_deref()
                .is_some_and(|error| error.contains("connection limit reached"))
    });
    let mut byte = [0_u8; 1];
    match rejected.read(&mut byte) {
        Ok(0) => {}
        Err(error)
            if matches!(
                error.kind(),
                std::io::ErrorKind::ConnectionReset
                    | std::io::ErrorKind::ConnectionAborted
                    | std::io::ErrorKind::UnexpectedEof
            ) => {}
        other => panic!("expected rejected connection to close cleanly, got {other:?}"),
    }
    let saturated = running.transport.snapshot();
    assert_eq!(saturated.active_connections, MAX_CONCURRENT_CONNECTIONS);
    assert!(saturated.total_connections >= (cap + 1) as u64);

    drop(rejected);
    drop(stalled);
    wait_for(Duration::from_secs(5), || {
        running.transport.snapshot().active_connections == 0
    });

    let mut pairing_stream = connect_tls(
        &client_identity,
        *offer.server_fingerprint(),
        offer.endpoint(),
    );
    let status =
        pair_as_client(&mut pairing_stream, offer.token()).expect("pairing after recovery");
    assert_eq!(status, PairingStatus::Accepted);
    wait_for(Duration::from_secs(3), || {
        running.transport.snapshot().paired_clients == 1
    });
    let recovered = running.transport.snapshot();
    assert_eq!(recovered.total_pairings, 1);
    assert!(!recovered.pairing_active);
    drop(pairing_stream);
}
