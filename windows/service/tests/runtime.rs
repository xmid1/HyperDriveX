#![allow(clippy::unwrap_used)]

use std::fs;
use std::io::{self, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine as _;
use hdp::session::ServerConfig;
use hyperdrive_android_transport::{TransportConfig, TransportServer};
use hyperdrive_control_api::{
    read_json_line, write_json_line, ApiError, AuthRequest, AuthResponse, ConnectResult,
    ControlClient, ControlClientError, ControlCommand, DisconnectResult, FpsMonitorStatus,
    GamingModeResult, LogEntry, PairResult, PairedServerSummary, RemoteFlushResult,
    RemoteReadResult, RemoteUnmapResult, RemoteWriteResult, VaultFlushResult, VaultReadResult,
    VaultStatus, VaultTrimResult, VaultWriteResult, DEFAULT_FPS_MONITOR_SESSION_NAME,
    DEFAULT_FPS_MONITOR_WINDOW_MS, MAX_AUTH_LINE_BYTES,
};
use hyperdrive_secure_transport::{
    accept_pairing_connection, DeviceIdentity, PairingAcceptance, PairingOffer, PairingServer,
    TlsServer,
};
use hyperdrive_server::ServerHost;
use hyperdrive_service::driver_bridge::build_request_packet;
use hyperdrive_service::{
    ControlServer, ControlServerConfig, Runtime, ServiceConfig, ServiceError, ServicePaths,
    VaultCreateParams,
};
use hyperdrive_storage::{
    Durability, StorageDeviceInfo, StoragePolicy, StorageService, Store, StoreConfig, BLOCK_SIZE,
};
use hyperdrive_windows_abi::{
    HdxCompletionHeader, HdxDeviceState, HdxVersionInfo, HDX_OP_FLUSH, HDX_OP_READ, HDX_OP_WRITE,
    HDX_REQ_FLAG_FUA, HDX_STATUS_NOT_CONNECTED, HDX_STATUS_SUCCESS,
};
use serde_json::Value;

static NEXT_ID: AtomicU64 = AtomicU64::new(0);

struct TestDir {
    path: PathBuf,
}

impl TestDir {
    fn new(name: &str) -> Self {
        let root = std::env::temp_dir().join("hyperdrive-service-integration-tests");
        fs::create_dir_all(&root).unwrap();
        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        let path = root.join(format!("{name}-{}-{id}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        Self { path }
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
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

fn test_config() -> ServiceConfig {
    ServiceConfig {
        bind_addr: "127.0.0.1:0".to_owned(),
        driver_bridge: false,
        ..ServiceConfig::default()
    }
}

fn store_config() -> StoreConfig {
    StoreConfig {
        capacity_blocks: 8,
        journal_bytes: 256 * 1024,
        checkpoint_bytes: 64 * 1024,
        disk_uuid: *b"hyperdrive-svc-t",
    }
}

fn device_info() -> StorageDeviceInfo {
    StorageDeviceInfo {
        vendor: "HyperDrive".to_owned(),
        model: "Test Store".to_owned(),
        serial: "SERVICE-001".to_owned(),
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
        timeouts: hdp::session::Timeouts {
            heartbeat_interval_ms: 0,
            heartbeat_timeout_ms: 0,
            ..hdp::session::Timeouts::default()
        },
        ..ServerConfig::default()
    }
}

/// Loopback Android-side HDP server used as the remote phone in tests.
struct RunningServer {
    transport: TransportServer,
    _dir: TestDir,
}

impl RunningServer {
    fn start(name: &str) -> Self {
        let dir = TestDir::new(name);
        let file = dir.path.join("phone.hdx");
        let (store, report) = Store::create(&file, &store_config()).expect("create store");
        let service = StorageService::new(store, report, device_info(), StoragePolicy::default())
            .expect("create storage service");
        let host = ServerHost::new(service, server_config(), [0; 16], 1).expect("create host");
        let host = Arc::new(Mutex::new(host));
        let identity = DeviceIdentity::generate().expect("server identity");
        let transport = TransportServer::start(
            identity,
            host,
            TransportConfig {
                bind_addr: "127.0.0.1:0".parse().expect("bind address"),
                require_auth: true,
                paired_clients: Vec::new(),
            },
        )
        .expect("start transport");
        Self {
            transport,
            _dir: dir,
        }
    }

    fn offer(&self) -> String {
        self.transport
            .create_pairing_offer("127.0.0.1", unix_ms())
            .expect("pairing offer")
    }

    fn endpoint(&self) -> String {
        format!("127.0.0.1:{}", self.transport.port())
    }
}

struct ServiceHarness {
    dir: TestDir,
    runtime: Arc<Runtime>,
    server: Option<ControlServer>,
    stop: Arc<AtomicBool>,
    addr: String,
}

impl ServiceHarness {
    fn start(name: &str) -> Self {
        Self::start_with_control_config(name, ControlServerConfig::default())
    }

    fn start_with_control_config(name: &str, control_config: ControlServerConfig) -> Self {
        let dir = TestDir::new(name);
        let paths = ServicePaths::new(dir.path.clone());
        let runtime = Arc::new(Runtime::new(paths, test_config()).expect("runtime"));
        let stop = Arc::new(AtomicBool::new(false));
        let server = ControlServer::start_with_config(
            Arc::clone(&runtime),
            "127.0.0.1:0".parse().expect("bind address"),
            Arc::clone(&stop),
            control_config,
        )
        .expect("control server");
        let addr = server.bound_addr().to_string();
        Self {
            dir,
            runtime,
            server: Some(server),
            stop,
            addr,
        }
    }

    fn client(&self) -> ControlClient {
        ControlClient::connect(&self.addr, self.runtime.control_token()).expect("control client")
    }
}

impl Drop for ServiceHarness {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(server) = self.server.take() {
            server.shutdown();
        }
    }
}

fn expect_api_error(result: Result<Value, ControlClientError>) -> ApiError {
    match result {
        Err(ControlClientError::Remote(error)) => error,
        other => panic!("expected remote API error, got {other:?}"),
    }
}

fn wait_for(timeout: Duration, mut condition: impl FnMut() -> bool) {
    let start = Instant::now();
    while !condition() {
        assert!(start.elapsed() < timeout, "condition timed out");
        thread::sleep(Duration::from_millis(10));
    }
}

fn try_auth_attempt(addr: &str, token: &str) -> Result<AuthResponse, String> {
    let stream = TcpStream::connect(addr).map_err(|error| format!("connect: {error}"))?;
    stream
        .set_read_timeout(Some(Duration::from_secs(3)))
        .map_err(|error| format!("read timeout: {error}"))?;
    stream
        .set_write_timeout(Some(Duration::from_secs(3)))
        .map_err(|error| format!("write timeout: {error}"))?;
    let mut writer = stream
        .try_clone()
        .map_err(|error| format!("clone stream: {error}"))?;
    let mut reader = io::BufReader::new(stream);
    let request = AuthRequest {
        token: token.to_owned(),
    };
    write_json_line(&mut writer, &request).map_err(|error| format!("write auth: {error}"))?;
    let line = read_json_line(&mut reader, MAX_AUTH_LINE_BYTES)
        .map_err(|error| format!("read auth response: {error}"))?;
    serde_json::from_slice(&line).map_err(|error| format!("parse auth response: {error}"))
}

fn auth_attempt(addr: &str, token: &str) -> AuthResponse {
    try_auth_attempt(addr, token).expect("control auth attempt")
}

fn read_auth_response(stream: TcpStream) -> AuthResponse {
    stream
        .set_read_timeout(Some(Duration::from_secs(3)))
        .expect("read timeout");
    let mut reader = io::BufReader::new(stream);
    let line = read_json_line(&mut reader, MAX_AUTH_LINE_BYTES).expect("read auth response");
    serde_json::from_slice(&line).expect("parse auth response")
}

#[derive(Debug)]
struct ProxyInner {
    stop: AtomicBool,
    streams: Mutex<Vec<TcpStream>>,
}

/// Loopback TCP proxy that can cut its current connections while continuing
/// to accept and forward later reconnect attempts.
struct TcpProxy {
    addr: String,
    inner: Arc<ProxyInner>,
}

impl TcpProxy {
    fn start(upstream: String) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind proxy");
        listener.set_nonblocking(true).expect("nonblocking proxy");
        let addr = listener.local_addr().expect("proxy address").to_string();
        let inner = Arc::new(ProxyInner {
            stop: AtomicBool::new(false),
            streams: Mutex::new(Vec::new()),
        });
        let accept_inner = Arc::clone(&inner);
        thread::spawn(move || {
            while !accept_inner.stop.load(Ordering::Acquire) {
                match listener.accept() {
                    Ok((client, _)) => {
                        // Windows inherits non-blocking mode from the listener;
                        // forwarding threads use blocking reads.
                        let _ = client.set_nonblocking(false);
                        let Ok(upstream_stream) = TcpStream::connect(&upstream) else {
                            continue;
                        };
                        let (Ok(client_read), Ok(upstream_read)) =
                            (client.try_clone(), upstream_stream.try_clone())
                        else {
                            continue;
                        };
                        if let (Ok(track_client), Ok(track_upstream)) =
                            (client.try_clone(), upstream_stream.try_clone())
                        {
                            accept_inner
                                .streams
                                .lock()
                                .expect("proxy streams")
                                .extend([track_client, track_upstream]);
                        }
                        let client_to_upstream = client_read;
                        let upstream_to_client = upstream_stream;
                        thread::spawn(move || {
                            forward_stream(client_to_upstream, upstream_to_client);
                        });
                        thread::spawn(move || {
                            forward_stream(upstream_read, client);
                        });
                    }
                    Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        });
        Self { addr, inner }
    }

    fn addr(&self) -> &str {
        &self.addr
    }

    fn cut(&self) {
        let mut streams = self.inner.streams.lock().expect("proxy streams");
        for stream in streams.iter() {
            let _ = stream.shutdown(std::net::Shutdown::Both);
        }
        streams.clear();
    }
}

impl Drop for TcpProxy {
    fn drop(&mut self) {
        self.inner.stop.store(true, Ordering::Release);
        self.cut();
    }
}

fn forward_stream(mut from: TcpStream, mut to: TcpStream) {
    let mut buffer = [0_u8; 16 * 1024];
    loop {
        match from.read(&mut buffer) {
            Ok(0) => break,
            Ok(count) => {
                if to.write_all(&buffer[..count]).is_err() {
                    break;
                }
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }
    let _ = to.shutdown(std::net::Shutdown::Both);
}

#[test]
fn service_suspends_on_transport_loss_and_reconnects_with_session_reset() {
    let phone = RunningServer::start("service-reconnect-phone");
    let dir = TestDir::new("service-reconnect");
    let paths = ServicePaths::new(dir.path.clone());

    // Pair against the real phone endpoint, then repoint the persisted record
    // at a loopback proxy so the test can cut the transport deterministically.
    let runtime = Runtime::new(paths.clone(), test_config()).expect("runtime");
    let paired = runtime
        .pair(&phone.offer(), Some("Reconnect Phone"))
        .expect("pair");
    let server_id = paired.server.server_id.clone();
    drop(runtime);

    let proxy = TcpProxy::start(phone.endpoint());
    let paired_file = paths.paired_file();
    let mut stored: Value =
        serde_json::from_str(&fs::read_to_string(&paired_file).expect("read paired file"))
            .expect("parse paired file");
    stored["servers"][0]["endpoint"] = Value::String(proxy.addr().to_owned());
    fs::write(
        &paired_file,
        serde_json::to_vec_pretty(&stored).expect("encode paired file"),
    )
    .expect("write paired file");

    let runtime = Runtime::new(paths, test_config()).expect("reload runtime");
    let connected = runtime.connect(&server_id).expect("connect");
    let original_session = connected.connection.session_id;
    assert_eq!(connected.connection.endpoint, proxy.addr());

    let block: Vec<u8> = (0..BLOCK_SIZE)
        .map(|index| ((index * 17 + 9) % 251) as u8)
        .collect();
    let write: RemoteWriteResult = runtime
        .remote_write(3, &BASE64.encode(&block), true)
        .expect("write");
    assert_eq!(write.block_count, 1);
    let flush: RemoteFlushResult = runtime.remote_flush(None).expect("flush");
    assert!(flush.committed_sequence >= 1);
    let read: RemoteReadResult = runtime.remote_read(3, 1).expect("read");
    assert_eq!(BASE64.decode(&read.data).expect("decode"), block);

    // Cut the transport; the maintenance pass must mark the connection
    // suspended without dropping it, and the phone's session must remain
    // resumable rather than being replaced.
    proxy.cut();
    let deadline = Instant::now() + Duration::from_secs(3);
    while runtime.is_connected() {
        runtime.maintain_connection();
        assert!(Instant::now() < deadline, "connection did not suspend");
        thread::sleep(Duration::from_millis(5));
    }
    wait_for(Duration::from_secs(3), || {
        phone.transport.snapshot().active_sessions == 0
    });
    let status = runtime.status().expect("status");
    assert!(status.connection.is_none());
    assert!(runtime.bridge_geometry().is_none());
    assert!(runtime.driver_config().is_none());
    assert!(!runtime.is_connected());

    // Next I/O lazily reconnects and resumes the same HDP session with
    // SESSION_RESET (no new session ID, no new AUTH challenge).
    let read_after: RemoteReadResult = runtime.remote_read(3, 1).expect("read after reconnect");
    assert_eq!(BASE64.decode(&read_after.data).expect("decode"), block);
    let status = runtime.status().expect("status after reconnect");
    let connection = status.connection.expect("connection after reconnect");
    assert_eq!(connection.session_id, original_session);
    assert_eq!(connection.session_state, "ACTIVE");
    assert_eq!(connection.total_blocks, 8);
    assert_eq!(connection.block_size, BLOCK_SIZE as u32);
    let snapshot = phone.transport.snapshot();
    assert_eq!(snapshot.total_sessions, 1);
    assert_eq!(snapshot.paired_clients, 1);
    assert_eq!(snapshot.total_pairings, 1);

    // A second cut validates the driver-bridge lazy reconnect path.
    proxy.cut();
    let deadline = Instant::now() + Duration::from_secs(3);
    while runtime.is_connected() {
        runtime.maintain_connection();
        assert!(
            Instant::now() < deadline,
            "connection did not suspend again"
        );
        thread::sleep(Duration::from_millis(5));
    }
    wait_for(Duration::from_secs(3), || {
        phone.transport.snapshot().active_sessions == 0
    });
    let read_packet = build_request_packet(11, HDX_OP_READ, 0, 3, 1, &[]);
    let completion = runtime
        .execute_driver_packet(&read_packet)
        .expect("driver read after reconnect");
    let (header, payload) = HdxCompletionHeader::decode_packet(&completion).expect("completion");
    assert_eq!(header.request_id, 11);
    assert_eq!(header.status, HDX_STATUS_SUCCESS);
    assert_eq!(payload, block);
    let status = runtime.status().expect("status after driver reconnect");
    assert_eq!(
        status.connection.expect("connection").session_id,
        original_session
    );
    assert_eq!(phone.transport.snapshot().total_sessions, 1);
}

#[test]
fn control_api_pairs_connects_and_serves_remote_io_and_driver_packets() {
    let phone = RunningServer::start("remote-io");
    let harness = ServiceHarness::start("remote-io");
    let mut client = harness.client();

    let ping = client.ping().unwrap();
    assert_eq!(ping.service, "hyperdrive-service");
    assert_eq!(ping.version, env!("CARGO_PKG_VERSION"));

    let initial = client.status().unwrap();
    assert_eq!(initial.abi_version, 1);
    assert_eq!(initial.control_addr, harness.addr);
    assert_eq!(initial.data_dir, harness.dir.path.display().to_string());
    assert_eq!(initial.identity_fingerprint.len(), 64);
    assert_eq!(initial.identity_device_id.len(), 32);
    assert!(initial.paired_servers.is_empty());
    assert!(initial.connection.is_none());
    assert!(!initial.vault.exists);
    assert!(!initial.vault.unlocked);
    assert!(!initial.driver_bridge_configured);

    // A wrong control token is rejected.
    let wrong_token = "0".repeat(64);
    assert!(matches!(
        ControlClient::connect(&harness.addr, &wrong_token),
        Err(ControlClientError::Unauthorized(_))
    ));

    // Pairing with a one-time HDX1 offer.
    let offer_text = phone.offer();
    let offer = PairingOffer::decode(&offer_text).unwrap();
    let paired: PairResult = client
        .call(ControlCommand::Pair {
            offer: offer_text,
            name: Some("Kitchen Phone".to_owned()),
        })
        .unwrap();
    assert_eq!(paired.server.name, "Kitchen Phone");
    assert_eq!(paired.server.endpoint, phone.endpoint());
    assert_eq!(
        paired.server.fingerprint,
        hex::encode(offer.server_fingerprint())
    );
    assert_eq!(paired.server.server_id, paired.server.fingerprint);
    let server_id = paired.server.server_id.clone();
    assert_eq!(phone.transport.snapshot().paired_clients, 1);

    let list: Vec<PairedServerSummary> = client.call(ControlCommand::ListPaired).unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].server_id, server_id);

    // Connect through the pinned TLS 1.3 HDP runtime.
    let connected: ConnectResult = client
        .call(ControlCommand::Connect {
            server_id: server_id.clone(),
        })
        .unwrap();
    assert_eq!(connected.connection.server_id, server_id);
    assert_eq!(connected.connection.endpoint, phone.endpoint());
    assert_eq!(connected.connection.block_size, BLOCK_SIZE as u32);
    assert_eq!(connected.connection.total_blocks, 8);
    assert_eq!(connected.connection.max_request_blocks, 4);
    assert_eq!(connected.connection.session_state, "ACTIVE");
    assert_eq!(connected.connection.server_name, "Test Phone");
    assert!(connected.connection.trim_allowed);

    let status = client.status().unwrap();
    let connection = status.connection.expect("connection status");
    assert_eq!(connection.session_id, connected.connection.session_id);
    assert!(status.paired_servers[0].last_connected_ms.is_some());

    // Remote write with FUA, readback, and flush.
    let data: Vec<u8> = (0..(BLOCK_SIZE * 2))
        .map(|index| ((index * 13 + 5) % 251) as u8)
        .collect();
    let write: RemoteWriteResult = client
        .call(ControlCommand::RemoteWrite {
            lba: 1,
            data: BASE64.encode(&data),
            fua: true,
        })
        .unwrap();
    assert_eq!(write.lba, 1);
    assert_eq!(write.block_count, 2);
    assert!(write.fua);

    let read: RemoteReadResult = client
        .call(ControlCommand::RemoteRead {
            lba: 1,
            block_count: 2,
        })
        .unwrap();
    assert_eq!(read.byte_len, data.len());
    assert_eq!(BASE64.decode(&read.data).unwrap(), data);

    let zero_block = vec![0u8; BLOCK_SIZE];
    let read_zero: RemoteReadResult = client
        .call(ControlCommand::RemoteRead {
            lba: 0,
            block_count: 1,
        })
        .unwrap();
    assert_eq!(BASE64.decode(&read_zero.data).unwrap(), zero_block);

    let flush: RemoteFlushResult = client
        .call(ControlCommand::RemoteFlush {
            transaction_id: None,
        })
        .unwrap();
    assert!(flush.committed_sequence > 0);

    // Input validation errors are reported with stable codes.
    let api = expect_api_error(client.call_value(ControlCommand::RemoteRead {
        lba: 7,
        block_count: 4,
    }));
    assert_eq!(api.code, "invalid_request");
    let api = expect_api_error(client.call_value(ControlCommand::RemoteWrite {
        lba: 0,
        data: "not-base64!!".to_owned(),
        fua: false,
    }));
    assert_eq!(api.code, "invalid_request");
    let api = expect_api_error(client.call_value(ControlCommand::RemoteWrite {
        lba: 0,
        data: BASE64.encode([0u8; 100]),
        fua: false,
    }));
    assert_eq!(api.code, "invalid_request");
    let api = expect_api_error(client.call_value(ControlCommand::RemoteRead {
        lba: 0,
        block_count: 0,
    }));
    assert_eq!(api.code, "invalid_request");

    // Driver bridge request packets are executed through the active pinned
    // remote backend.
    let write_packet = build_request_packet(7, HDX_OP_WRITE, HDX_REQ_FLAG_FUA, 4, 2, &data);
    let completion = harness
        .runtime
        .execute_driver_packet(&write_packet)
        .unwrap();
    let (header, payload) = HdxCompletionHeader::decode_packet(&completion).unwrap();
    assert_eq!(header.request_id, 7);
    assert_eq!(header.status, HDX_STATUS_SUCCESS);
    assert_eq!(header.block_count, 2);
    assert!(payload.is_empty());

    let read_packet = build_request_packet(8, HDX_OP_READ, 0, 4, 2, &[]);
    let completion = harness.runtime.execute_driver_packet(&read_packet).unwrap();
    let (header, payload) = HdxCompletionHeader::decode_packet(&completion).unwrap();
    assert_eq!(header.request_id, 8);
    assert_eq!(header.status, HDX_STATUS_SUCCESS);
    assert_eq!(payload, data.as_slice());

    let flush_packet = build_request_packet(9, HDX_OP_FLUSH, 0, 0, 0, &[]);
    let completion = harness
        .runtime
        .execute_driver_packet(&flush_packet)
        .unwrap();
    let (header, _) = HdxCompletionHeader::decode_packet(&completion).unwrap();
    assert_eq!(header.request_id, 9);
    assert_eq!(header.status, HDX_STATUS_SUCCESS);
    assert!(header.committed_sequence > 0);

    // Unmap (TRIM) and verify the unmapped blocks read back as zeros.
    let unmap: RemoteUnmapResult = client
        .call(ControlCommand::RemoteUnmap {
            lba: 1,
            block_count: 2,
        })
        .unwrap();
    assert_eq!(unmap.unmapped_blocks, 2);
    let _: RemoteFlushResult = client
        .call(ControlCommand::RemoteFlush {
            transaction_id: Some(42),
        })
        .unwrap();
    let read_after: RemoteReadResult = client
        .call(ControlCommand::RemoteRead {
            lba: 1,
            block_count: 2,
        })
        .unwrap();
    assert_eq!(
        BASE64.decode(&read_after.data).unwrap(),
        vec![0u8; BLOCK_SIZE * 2]
    );

    // Disconnect, verify NOT_CONNECTED, reconnect, then forget while connected.
    let disconnected: DisconnectResult = client.call(ControlCommand::Disconnect).unwrap();
    assert!(disconnected.was_connected);
    assert!(client.status().unwrap().connection.is_none());
    let api = expect_api_error(client.call_value(ControlCommand::RemoteRead {
        lba: 0,
        block_count: 1,
    }));
    assert_eq!(api.code, "not_connected");
    let completion = harness
        .runtime
        .execute_driver_packet(&build_request_packet(10, HDX_OP_READ, 0, 0, 1, &[]))
        .unwrap();
    assert_eq!(
        HdxCompletionHeader::decode_packet(&completion)
            .unwrap()
            .0
            .status,
        HDX_STATUS_NOT_CONNECTED
    );

    let reconnected: ConnectResult = client
        .call(ControlCommand::Connect {
            server_id: server_id.clone(),
        })
        .unwrap();
    assert_eq!(reconnected.connection.session_state, "ACTIVE");

    let remaining: Vec<PairedServerSummary> = client
        .call(ControlCommand::ForgetPaired {
            server_id: server_id.clone(),
        })
        .unwrap();
    assert!(remaining.is_empty());
    let status = client.status().unwrap();
    assert!(status.connection.is_none());
    assert!(status.paired_servers.is_empty());
    let api = expect_api_error(client.call_value(ControlCommand::ForgetPaired {
        server_id: server_id.clone(),
    }));
    assert_eq!(api.code, "not_found");

    let logs: Vec<LogEntry> = client
        .call(ControlCommand::Logs { limit: Some(5) })
        .unwrap();
    assert!(!logs.is_empty());
    assert!(logs.len() <= 5);
}

#[test]
fn gaming_mode_persists_and_driver_bridge_status_is_reported() {
    let harness = ServiceHarness::start("gaming-mode");
    let mut client = harness.client();

    let initial = client.status().unwrap();
    assert!(!initial.gaming_mode);
    assert!(!initial.driver_bridge_active);
    assert!(!initial.driver_bridge.active);
    assert_eq!(initial.driver_bridge.max_inflight, 0);
    assert_eq!(initial.driver_bridge.last_error, None);

    let enabled: GamingModeResult = client
        .call(ControlCommand::SetGamingMode { enabled: true })
        .unwrap();
    assert!(enabled.enabled);
    let status = client.status().unwrap();
    assert!(status.gaming_mode);
    assert!(harness.runtime.gaming_mode());
    let persisted = ServiceConfig::load_from(&harness.runtime.paths().config_file()).unwrap();
    assert!(persisted.gaming_mode);

    // A restarted runtime loads and reports the persisted setting.
    let reloaded = Runtime::new(harness.runtime.paths().clone(), persisted).unwrap();
    assert!(reloaded.gaming_mode());
    assert!(reloaded.status().unwrap().gaming_mode);

    // Open/version and state-poll telemetry is exposed through StatusReport.
    harness
        .runtime
        .record_driver_bridge_opened(&HdxVersionInfo::v1());
    harness.runtime.record_driver_bridge_state(&HdxDeviceState {
        abi_version: 1,
        header_size: 64,
        block_size: 4096,
        flags: 0,
        capacity_blocks: 128,
        queue_depth: 64,
        in_flight: 3,
        completed_requests: 41,
        failed_requests: 2,
        ..HdxDeviceState::default()
    });
    let status = client.status().unwrap();
    assert!(status.driver_bridge_active);
    assert!(status.driver_bridge.active);
    assert_eq!(
        status.driver_bridge.driver_version.as_deref(),
        Some("0.3.0")
    );
    assert_eq!(status.driver_bridge.abi_version, Some(1));
    assert_eq!(status.driver_bridge.max_inflight, 64);
    assert_eq!(status.driver_bridge.queue_depth, 64);
    assert_eq!(status.driver_bridge.in_flight, 3);
    assert_eq!(status.driver_bridge.completed_requests, 41);
    assert_eq!(status.driver_bridge.failed_requests, 2);
    assert_eq!(status.driver_bridge.last_error, None);

    harness
        .runtime
        .record_driver_bridge_error("simulated bridge failure");
    harness.runtime.set_driver_bridge_active(false);
    let status = client.status().unwrap();
    assert!(!status.driver_bridge_active);
    assert!(!status.driver_bridge.active);
    assert_eq!(
        status.driver_bridge.last_error.as_deref(),
        Some("simulated bridge failure")
    );
    assert!(status.driver_bridge.last_error_unix_ms.is_some());

    let disabled: GamingModeResult = client
        .call(ControlCommand::SetGamingMode { enabled: false })
        .unwrap();
    assert!(!disabled.enabled);
    assert!(!client.status().unwrap().gaming_mode);
    assert!(
        !ServiceConfig::load_from(&harness.runtime.paths().config_file())
            .unwrap()
            .gaming_mode
    );
}

#[test]
fn fps_monitor_is_not_auto_started_and_reports_honest_status() {
    let harness = ServiceHarness::start("fps-monitor");
    let mut client = harness.client();

    let initial: FpsMonitorStatus = client.call(ControlCommand::FpsMonitorStatus).unwrap();
    assert!(!initial.running);
    assert_eq!(initial.supported, cfg!(windows));
    assert_eq!(initial.session_name, DEFAULT_FPS_MONITOR_SESSION_NAME);
    assert_eq!(initial.window_ms, DEFAULT_FPS_MONITOR_WINDOW_MS);
    assert_eq!(initial.events_seen, 0);
    assert_eq!(initial.presents_seen, 0);
    assert_eq!(initial.test_presents_ignored, 0);
    assert_eq!(initial.malformed_events, 0);
    assert_eq!(initial.tracked_processes, 0);
    assert_eq!(initial.active_processes, 0);
    assert_eq!(initial.started_unix_ms, None);
    assert_eq!(initial.last_error, None);
    assert!(initial.processes.is_empty());

    // Stopping while stopped is idempotent and never starts a session.
    let stopped: FpsMonitorStatus = client.call(ControlCommand::StopFpsMonitor).unwrap();
    assert!(!stopped.running);
    assert_eq!(stopped.started_unix_ms, None);
    assert_eq!(stopped.last_error, None);

    // Start either succeeds (elevated/service account with ETW access) or
    // fails honestly with `fps_monitor_unavailable`; it never fabricates data.
    match client.call_value(ControlCommand::StartFpsMonitor) {
        Ok(value) => {
            let started: FpsMonitorStatus =
                serde_json::from_value(value).expect("decode FpsMonitorStatus");
            if !cfg!(windows) {
                panic!("non-Windows must not start the ETW monitor");
            }
            assert!(started.running);
            assert!(started.supported);
            assert_eq!(started.session_name, DEFAULT_FPS_MONITOR_SESSION_NAME);
            assert_eq!(started.window_ms, DEFAULT_FPS_MONITOR_WINDOW_MS);
            assert!(started.started_unix_ms.is_some());

            // Repeated start while running is idempotent.
            let again: FpsMonitorStatus = client.call(ControlCommand::StartFpsMonitor).unwrap();
            assert!(again.running);
            assert_eq!(again.started_unix_ms, started.started_unix_ms);

            let live: FpsMonitorStatus = client.call(ControlCommand::FpsMonitorStatus).unwrap();
            assert!(live.running);
            assert_eq!(live.session_name, DEFAULT_FPS_MONITOR_SESSION_NAME);

            let final_status: FpsMonitorStatus =
                client.call(ControlCommand::StopFpsMonitor).unwrap();
            assert!(!final_status.running);
            let stopped_again: FpsMonitorStatus =
                client.call(ControlCommand::StopFpsMonitor).unwrap();
            assert!(!stopped_again.running);
        }
        Err(error) => {
            let api = expect_api_error(Err(error));
            assert_eq!(api.code, "fps_monitor_unavailable", "{api:?}");
            assert!(api.message.contains("FPS monitor unavailable"), "{api:?}");
            let after: FpsMonitorStatus = client.call(ControlCommand::FpsMonitorStatus).unwrap();
            assert!(!after.running);
            assert!(after.last_error.is_some());
            assert!(after.processes.is_empty());
            let stopped_after: FpsMonitorStatus =
                client.call(ControlCommand::StopFpsMonitor).unwrap();
            assert!(!stopped_after.running);
        }
    }
}

#[test]
fn pairing_ignores_local_clock_and_relies_on_server_expiry_validation() {
    let dir = TestDir::new("expired-offer");
    let paths = ServicePaths::new(dir.path.clone());
    let runtime = Runtime::new(paths, test_config()).unwrap();

    // A pairing-only TLS server using its own synthetic clock: the offer was
    // created at t = 1_000_000 ms with a 120 s TTL and is accepted at
    // t = 1_050_000 ms. Relative to the real system clock the offer is years
    // expired, so a client that validated expiry locally would reject it.
    let server_identity = DeviceIdentity::generate().unwrap();
    let fingerprint = *server_identity.fingerprint();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let endpoint = format!("127.0.0.1:{port}");
    let offer = PairingOffer::with_ttl(endpoint.clone(), fingerprint, 1_000_000, 120_000).unwrap();
    let encoded = offer.encode();
    assert!(offer.expires_at_ms() < unix_ms());
    drop(offer);
    let encoded_for_thread = encoded.clone();

    let accept_thread = thread::spawn(move || {
        let (tcp, _) = listener.accept().unwrap();
        tcp.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        tcp.set_write_timeout(Some(Duration::from_secs(5))).unwrap();
        let tls = TlsServer::new_pairing(&server_identity).unwrap();
        let mut stream = tls.accept(tcp).unwrap();
        let mut state = PairingServer::new();
        let server_offer = PairingOffer::decode(&encoded_for_thread).unwrap();
        state.register_offer(&server_offer);
        accept_pairing_connection(&mut stream, &mut state, 1_050_000).unwrap()
    });

    let outcome = runtime.pair(&encoded, Some("Clock-skewed Phone")).unwrap();
    assert_eq!(outcome.server.fingerprint, hex::encode(fingerprint));
    assert_eq!(outcome.server.endpoint, endpoint);
    assert_eq!(outcome.server.name, "Clock-skewed Phone");

    match accept_thread.join().unwrap() {
        PairingAcceptance::Accepted(device) => {
            assert_eq!(
                device.computer_fingerprint,
                *runtime.identity().fingerprint()
            );
        }
        other => panic!("unexpected pairing acceptance: {other:?}"),
    }
    assert_eq!(runtime.list_paired().unwrap().len(), 1);
}

#[test]
fn service_state_persists_across_restart() {
    let dir = TestDir::new("persistence");
    let paths = ServicePaths::new(dir.path.clone());
    let phone = RunningServer::start("persistence");
    let offer = phone.offer();

    let first = Runtime::new(paths.clone(), test_config()).unwrap();
    assert!(first.identity_created());
    let fingerprint = hex::encode(first.identity().fingerprint());
    let device_id = hex::encode(first.identity().device_id());
    let token = first.control_token().to_owned();
    assert_eq!(token.len(), 64);
    let pair_result = first.pair(&offer, Some("Persisted Phone"));
    assert!(pair_result.is_ok(), "pair failed: {pair_result:?}");
    drop(first);

    // The identity file is DPAPI-wrapped, not a raw bundle.
    let identity_bytes = fs::read(paths.identity_file()).unwrap();
    assert!(identity_bytes.starts_with(b"HDXID001"));
    assert!(identity_bytes.len() > 8 + 32);

    let second = Runtime::new(paths, test_config()).unwrap();
    assert!(!second.identity_created());
    assert_eq!(hex::encode(second.identity().fingerprint()), fingerprint);
    assert_eq!(hex::encode(second.identity().device_id()), device_id);
    assert_eq!(second.control_token(), token);
    let paired = second.list_paired().unwrap();
    assert_eq!(paired.len(), 1);
    assert_eq!(paired[0].name, "Persisted Phone");
    assert_eq!(paired[0].endpoint, phone.endpoint());
}

#[test]
fn encrypted_vault_password_lifecycle_and_ciphertext_at_rest() {
    let harness = ServiceHarness::start("vault-password");
    let mut client = harness.client();
    assert!(!client.status().unwrap().vault.exists);

    let password = "correct horse battery staple".to_owned();
    let capacity = BLOCK_SIZE as u64 * 64;
    let created: VaultStatus = client
        .call(ControlCommand::VaultCreate {
            capacity_bytes: capacity,
            name: Some("Test Vault".to_owned()),
            password: Some(password.clone()),
            use_dpapi: false,
            journal_bytes: None,
            checkpoint_bytes: None,
        })
        .unwrap();
    assert!(created.exists && created.unlocked);
    assert_eq!(created.name.as_deref(), Some("Test Vault"));
    assert_eq!(created.key_mode.as_deref(), Some("password"));
    assert_eq!(created.capacity_blocks, Some(64));
    assert_eq!(created.format_version, Some(2));
    assert_eq!(created.key_epoch, Some(1));
    assert!(created.image_bytes.unwrap() > capacity);

    let marker = b"HDX-SECRET-PLAINTEXT-MARKER-0123456789ABCDEF";
    let mut block_a = vec![0u8; BLOCK_SIZE];
    block_a[..marker.len()].copy_from_slice(marker);
    let block_b: Vec<u8> = (0..BLOCK_SIZE)
        .map(|index| ((index % 251) as u8) ^ 0x5a)
        .collect();
    let mut plaintext = block_a.clone();
    plaintext.extend_from_slice(&block_b);

    let write: VaultWriteResult = client
        .call(ControlCommand::VaultWrite {
            lba: 3,
            data: BASE64.encode(&plaintext),
            durability: None,
            fua: false,
        })
        .unwrap();
    assert_eq!(write.block_count, 2);
    assert_eq!(write.durability, "journal");
    assert_eq!(write.flushed_sequence, None);

    let write_fua: VaultWriteResult = client
        .call(ControlCommand::VaultWrite {
            lba: 5,
            data: BASE64.encode(&block_b),
            durability: Some("data".to_owned()),
            fua: true,
        })
        .unwrap();
    assert_eq!(write_fua.durability, "fua");
    assert!(write_fua.flushed_sequence.is_some());

    let read: VaultReadResult = client
        .call(ControlCommand::VaultRead {
            lba: 3,
            block_count: 2,
        })
        .unwrap();
    assert_eq!(read.byte_len, plaintext.len());
    assert_eq!(BASE64.decode(&read.data).unwrap(), plaintext);
    let read5: VaultReadResult = client
        .call(ControlCommand::VaultRead {
            lba: 5,
            block_count: 1,
        })
        .unwrap();
    assert_eq!(BASE64.decode(&read5.data).unwrap(), block_b);

    let flush: VaultFlushResult = client.call(ControlCommand::VaultFlush).unwrap();
    assert!(flush.committed_sequence >= 1);
    assert!(flush.generation >= 1);

    // Validation errors.
    let api = expect_api_error(client.call_value(ControlCommand::VaultRead {
        lba: 0,
        block_count: 0,
    }));
    assert_eq!(api.code, "invalid_request");
    let api = expect_api_error(client.call_value(ControlCommand::VaultWrite {
        lba: 0,
        data: BASE64.encode([1u8; 100]),
        durability: None,
        fua: false,
    }));
    assert_eq!(api.code, "invalid_request");
    let api = expect_api_error(client.call_value(ControlCommand::VaultWrite {
        lba: 0,
        data: BASE64.encode([1u8; BLOCK_SIZE]),
        durability: Some("bogus".to_owned()),
        fua: false,
    }));
    assert_eq!(api.code, "invalid_request");

    // Lock and verify the locked state rejects reads and writes.
    let locked: VaultStatus = client.call(ControlCommand::VaultLock).unwrap();
    assert!(locked.exists && !locked.unlocked);
    assert_eq!(locked.key_mode.as_deref(), Some("password"));
    let api = expect_api_error(client.call_value(ControlCommand::VaultRead {
        lba: 3,
        block_count: 1,
    }));
    assert_eq!(api.code, "vault_locked");
    let api = expect_api_error(client.call_value(ControlCommand::VaultWrite {
        lba: 3,
        data: BASE64.encode(&block_b),
        durability: None,
        fua: false,
    }));
    assert_eq!(api.code, "vault_locked");

    // Wrong and missing passwords.
    let api = expect_api_error(client.call_value(ControlCommand::VaultUnlock { password: None }));
    assert_eq!(api.code, "invalid_request");
    let api = expect_api_error(client.call_value(ControlCommand::VaultUnlock {
        password: Some("wrong password".to_owned()),
    }));
    assert_eq!(api.code, "wrong_credentials");
    assert!(!client.status().unwrap().vault.unlocked);

    // Ciphertext at rest: the raw vault file must not contain the marker or
    // any full plaintext block.
    let raw = fs::read(harness.runtime.paths().vault_file()).unwrap();
    assert!(raw.starts_with(b"HDB1"));
    assert!(raw.windows(marker.len()).all(|window| window != marker));
    assert!(raw
        .windows(block_b.len())
        .all(|window| window != block_b.as_slice()));
    assert!(raw
        .windows(block_a.len())
        .all(|window| window != block_a.as_slice()));

    // Unlock with the right password and verify data survived.
    let unlocked: VaultStatus = client
        .call(ControlCommand::VaultUnlock {
            password: Some(password),
        })
        .unwrap();
    assert!(unlocked.unlocked);
    let read_again: VaultReadResult = client
        .call(ControlCommand::VaultRead {
            lba: 3,
            block_count: 2,
        })
        .unwrap();
    assert_eq!(BASE64.decode(&read_again.data).unwrap(), plaintext);

    // Duplicate create / unlock are rejected while unlocked.
    let api = expect_api_error(client.call_value(ControlCommand::VaultCreate {
        capacity_bytes: capacity,
        name: None,
        password: Some("x".to_owned()),
        use_dpapi: false,
        journal_bytes: None,
        checkpoint_bytes: None,
    }));
    assert_eq!(api.code, "already_exists");
    let api = expect_api_error(client.call_value(ControlCommand::VaultUnlock {
        password: Some("x".to_owned()),
    }));
    assert_eq!(api.code, "already_exists");

    // Trim and verify zeros after flush.
    let trim: VaultTrimResult = client
        .call(ControlCommand::VaultTrim {
            lba: 5,
            block_count: 1,
        })
        .unwrap();
    assert_eq!(trim.block_count, 1);
    let _: VaultFlushResult = client.call(ControlCommand::VaultFlush).unwrap();
    let read_trimmed: VaultReadResult = client
        .call(ControlCommand::VaultRead {
            lba: 5,
            block_count: 1,
        })
        .unwrap();
    assert_eq!(
        BASE64.decode(&read_trimmed.data).unwrap(),
        vec![0u8; BLOCK_SIZE]
    );

    let _: VaultStatus = client.call(ControlCommand::VaultLock).unwrap();
}

#[test]
fn password_vault_reopens_after_restart() {
    let dir = TestDir::new("vault-reopen");
    let config = test_config();
    let paths = ServicePaths::new(dir.path.clone());
    let password = "reopen-password".to_owned();
    let data = vec![0xABu8; BLOCK_SIZE * 2];

    {
        let runtime = Runtime::new(paths.clone(), config.clone()).unwrap();
        let status = runtime
            .vault()
            .create(VaultCreateParams {
                capacity_bytes: BLOCK_SIZE as u64 * 16,
                name: Some("Reopen".to_owned()),
                password: Some(password.clone()),
                use_dpapi: false,
                journal_bytes: Some(256 * 1024),
                checkpoint_bytes: Some(64 * 1024),
            })
            .unwrap();
        assert!(status.unlocked);
        let outcome = runtime
            .vault()
            .write(2, &data, Durability::Journal, true)
            .unwrap();
        assert!(outcome.flushed_sequence.is_some());
        runtime.vault().lock().unwrap();
    }

    {
        let runtime = Runtime::new(paths, config).unwrap();
        let status = runtime.vault().status().unwrap();
        assert!(status.exists && !status.unlocked);
        assert_eq!(status.key_mode.as_deref(), Some("password"));
        assert_eq!(status.name.as_deref(), Some("Reopen"));
        assert!(runtime.vault().unlock(Some("wrong".to_owned())).is_err());
        assert!(!runtime.vault().is_unlocked());
        let unlocked = runtime.vault().unlock(Some(password)).unwrap();
        assert!(unlocked.unlocked);
        assert_eq!(runtime.vault().read(2, 2).unwrap(), data);
        let (sequence, generation) = runtime.vault().flush().unwrap();
        assert!(sequence > 0);
        assert!(generation >= 1);
    }
}

#[cfg(windows)]
#[test]
fn dpapi_vault_roundtrips_without_password_and_key_is_protected() {
    let harness = ServiceHarness::start("vault-dpapi");
    let mut client = harness.client();
    let created: VaultStatus = client
        .call(ControlCommand::VaultCreate {
            capacity_bytes: BLOCK_SIZE as u64 * 32,
            name: None,
            password: None,
            use_dpapi: true,
            journal_bytes: Some(256 * 1024),
            checkpoint_bytes: Some(64 * 1024),
        })
        .unwrap();
    assert!(created.unlocked);
    assert_eq!(created.key_mode.as_deref(), Some("dpapi"));
    assert_eq!(created.name.as_deref(), Some("HyperDrive Vault"));
    assert_eq!(created.format_version, Some(2));

    let data = vec![0x5Au8; BLOCK_SIZE];
    let _: VaultWriteResult = client
        .call(ControlCommand::VaultWrite {
            lba: 0,
            data: BASE64.encode(&data),
            durability: None,
            fua: true,
        })
        .unwrap();
    let _: VaultStatus = client.call(ControlCommand::VaultLock).unwrap();

    // The DPAPI key blob is opaque and larger than a raw 32-byte key.
    let key_blob = fs::read(harness.runtime.paths().vault_key_file()).unwrap();
    assert!(key_blob.len() > 64);
    let meta = fs::read_to_string(harness.runtime.paths().vault_meta_file()).unwrap();
    assert!(meta.contains("\"dpapi\""));

    let unlocked: VaultStatus = client
        .call(ControlCommand::VaultUnlock { password: None })
        .unwrap();
    assert!(unlocked.unlocked);
    assert_eq!(unlocked.key_mode.as_deref(), Some("dpapi"));
    let read: VaultReadResult = client
        .call(ControlCommand::VaultRead {
            lba: 0,
            block_count: 1,
        })
        .unwrap();
    assert_eq!(BASE64.decode(&read.data).unwrap(), data);
}

#[test]
fn control_server_rejects_non_loopback_bind_address() {
    let dir = TestDir::new("control-non-loopback");
    let paths = ServicePaths::new(dir.path.clone());
    let runtime = Arc::new(Runtime::new(paths, test_config()).expect("runtime"));
    let stop = Arc::new(AtomicBool::new(false));
    let error = ControlServer::start(
        Arc::clone(&runtime),
        "0.0.0.0:0".parse().expect("bind address"),
        stop,
    )
    .expect_err("non-loopback bind must be rejected");
    assert!(matches!(error, ServiceError::Config(_)));
    assert_eq!(error.code(), "config_error");
    assert!(error.to_string().contains("loopback"));
}

#[test]
fn control_server_bounds_concurrent_connections_and_recovers() {
    let harness = ServiceHarness::start_with_control_config(
        "control-connection-cap",
        ControlServerConfig {
            max_connections: 2,
            ..ControlServerConfig::default()
        },
    );
    let first = TcpStream::connect(&harness.addr).expect("first idle connection");
    let second = TcpStream::connect(&harness.addr).expect("second idle connection");
    // Let the accept loop consume both idle connections (one permit each).
    thread::sleep(Duration::from_millis(250));

    let rejected = TcpStream::connect(&harness.addr).expect("third connection");
    let rejected = read_auth_response(rejected);
    assert!(!rejected.ok);
    assert!(
        rejected
            .error
            .as_deref()
            .is_some_and(|message| message.contains("too many concurrent connections")),
        "unexpected response: {rejected:?}"
    );

    // Dropping one idle client releases its permit for a new authenticated
    // connection. Retry through transient rejection/RST while the slot frees.
    drop(first);
    wait_for(Duration::from_secs(3), || {
        matches!(
            try_auth_attempt(&harness.addr, harness.runtime.control_token()),
            Ok(response) if response.ok
        )
    });
    drop(second);
}

#[test]
fn control_server_rate_limits_invalid_tokens_and_recovers() {
    let harness = ServiceHarness::start_with_control_config(
        "control-rate-limit",
        ControlServerConfig {
            max_connections: 4,
            auth_failure_limit: 3,
            global_auth_failure_limit: 100,
            auth_failure_window: Duration::from_millis(250),
            max_tracked_auth_peers: 8,
        },
    );
    let wrong = "0".repeat(64);
    for _ in 0..3 {
        let response = auth_attempt(&harness.addr, &wrong);
        assert!(!response.ok);
        assert_eq!(response.error.as_deref(), Some("invalid control token"));
    }
    let limited = auth_attempt(&harness.addr, &wrong);
    assert!(!limited.ok);
    assert!(
        limited
            .error
            .as_deref()
            .is_some_and(|message| message.contains("too many failed authentication attempts")),
        "unexpected response: {limited:?}"
    );

    // A valid token is not blocked by invalid-token failures from the same
    // peer and does not reset the failure window.
    let accepted = auth_attempt(&harness.addr, harness.runtime.control_token());
    assert!(accepted.ok, "unexpected response: {accepted:?}");
    assert_eq!(accepted.service.as_deref(), Some("hyperdrive-service"));

    let still_limited = auth_attempt(&harness.addr, &wrong);
    assert!(!still_limited.ok);
    assert!(
        still_limited
            .error
            .as_deref()
            .is_some_and(|message| message.contains("too many failed authentication attempts")),
        "unexpected response: {still_limited:?}"
    );

    // Once the fixed window expires, invalid attempts are counted fresh.
    wait_for(Duration::from_secs(3), || {
        matches!(
            try_auth_attempt(&harness.addr, &wrong),
            Ok(response)
                if !response.ok
                    && response.error.as_deref() == Some("invalid control token")
        )
    });
    let client = harness.client();
    drop(client);
}
