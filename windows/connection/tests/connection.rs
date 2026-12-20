#![allow(clippy::unwrap_used)]

use std::fs;
use std::io::{self, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use hdp::payload::codes;
use hdp::session::{ClientConfig, SessionState, Timeouts};
use hdp::{MAX_PAYLOAD_LEN, SESSION_FLAG_ALLOW_TRIM};
use hyperdrive_android_transport::{TransportConfig, TransportServer};
use hyperdrive_secure_transport::{
    connect_client, pair_as_client, DeviceIdentity, PairingOffer, PairingStatus, TlsClient,
};
use hyperdrive_server::ServerHost;
use hyperdrive_storage::{
    StorageDeviceInfo, StoragePolicy, StorageService, Store, StoreConfig, BLOCK_SIZE,
};
use hyperdrive_windows_connection::{
    ConnectionConfig, ConnectionError, MaintenanceOutcome, PinnedConnection,
};

static NEXT_ID: AtomicU64 = AtomicU64::new(0);

struct TestFile {
    path: PathBuf,
}

impl TestFile {
    fn new(name: &str) -> Self {
        let directory = std::env::temp_dir().join("hyperdrive-windows-connection-tests");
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

struct RunningServer {
    transport: TransportServer,
    host: Arc<Mutex<ServerHost>>,
    identity: DeviceIdentity,
    _file: TestFile,
}

fn start_server() -> RunningServer {
    let file = TestFile::new("server");
    let store_config = StoreConfig {
        capacity_blocks: 8,
        journal_bytes: 256 * 1024,
        checkpoint_bytes: 64 * 1024,
        disk_uuid: *b"hyperdrive-con-t",
    };
    let (store, report) = Store::create(&file.path, &store_config).expect("create store");
    let info = StorageDeviceInfo {
        vendor: "HyperDrive".to_owned(),
        model: "Test Store".to_owned(),
        serial: "CONNECTION-001".to_owned(),
        firmware: "0.1".to_owned(),
        max_request_blocks: 4,
        capabilities: 0,
    };
    let service =
        StorageService::new(store, report, info, StoragePolicy::default()).expect("create service");
    let server_config = hdp::session::ServerConfig {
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
        ..hdp::session::ServerConfig::default()
    };
    let host = ServerHost::new(service, server_config, [0; 16], 1).expect("create host");
    let host = Arc::new(Mutex::new(host));
    let identity = DeviceIdentity::generate().expect("server identity");
    let transport_identity =
        DeviceIdentity::from_bundle(&identity.to_bundle()).expect("copy identity");
    let transport = TransportServer::start(
        transport_identity,
        Arc::clone(&host),
        TransportConfig {
            bind_addr: "127.0.0.1:0".parse().expect("bind address"),
            require_auth: true,
            paired_clients: Vec::new(),
        },
    )
    .expect("start transport");
    RunningServer {
        transport,
        host,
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

fn wait_for(timeout: Duration, mut condition: impl FnMut() -> bool) {
    let start = Instant::now();
    while !condition() {
        assert!(start.elapsed() < timeout, "condition timed out");
        thread::sleep(Duration::from_millis(10));
    }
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

fn make_offer(server: &TransportServer) -> PairingOffer {
    let encoded = server
        .create_pairing_offer("127.0.0.1", unix_ms())
        .expect("pairing offer");
    PairingOffer::decode(&encoded).expect("decode offer")
}

fn pair(server: &TransportServer, client: &DeviceIdentity) -> PairingOffer {
    let offer = make_offer(server);
    let mut stream = connect_tls(client, *offer.server_fingerprint(), offer.endpoint());
    assert_eq!(
        pair_as_client(&mut stream, offer.token()).expect("pairing response"),
        PairingStatus::Accepted
    );
    drop(stream);
    wait_for(Duration::from_secs(3), || {
        server.snapshot().paired_clients == 1
    });
    offer
}

fn client_config() -> ClientConfig {
    ClientConfig {
        device_name: "Test Phone".to_owned(),
        client_name: "Test Desktop".to_owned(),
        client_id: 5,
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

fn client_config_with_heartbeat(interval_ms: u64, timeout_ms: u64) -> ClientConfig {
    ClientConfig {
        timeouts: Timeouts {
            heartbeat_interval_ms: interval_ms,
            heartbeat_timeout_ms: timeout_ms,
            retry_base_ms: 10,
            ..client_config().timeouts
        },
        ..client_config()
    }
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
fn connects_with_auth_reads_writes_flushes_unmaps_and_reconnects() {
    let running = start_server();
    let client_identity = DeviceIdentity::generate().expect("client identity");
    let offer = pair(&running.transport, &client_identity);
    let config = ConnectionConfig::new(client_config());
    let block_size = BLOCK_SIZE;
    let data: Vec<u8> = (0..block_size)
        .map(|index| (index as u8).wrapping_mul(5).wrapping_add(11))
        .collect();

    let mut connection = PinnedConnection::connect(
        &client_identity,
        *offer.server_fingerprint(),
        offer.endpoint(),
        config.clone(),
    )
    .expect("connect");
    let ready = connection.ready_info().expect("ready");
    assert_eq!(ready.block_size, BLOCK_SIZE as u32);
    assert_eq!(ready.total_blocks, 8);
    assert_eq!(ready.server_name, "Test Phone");
    assert!(!ready.read_only);
    assert!(ready.trim_allowed);

    assert_eq!(connection.write(2, data.clone(), true).expect("write"), 1);
    let actual = connection.read(2, 1).expect("read");
    assert_eq!(actual, data);
    let committed = connection.flush(42).expect("flush");
    assert!(committed >= 1);
    assert_eq!(connection.unmap(3, 1).expect("unmap"), 1);

    drop(connection);
    wait_for(Duration::from_secs(3), || {
        running.transport.snapshot().active_sessions == 0
    });

    let mut reconnected = PinnedConnection::connect(
        &client_identity,
        *offer.server_fingerprint(),
        offer.endpoint(),
        config,
    )
    .expect("reconnect");
    assert_eq!(reconnected.read(2, 1).expect("read after reconnect"), data);
    drop(reconnected);
    wait_for(Duration::from_secs(3), || {
        running.transport.snapshot().active_sessions == 0
    });
    let snapshot = running.transport.snapshot();
    assert_eq!(snapshot.total_sessions, 2);
    assert_eq!(snapshot.paired_clients, 1);
    assert_eq!(snapshot.total_pairings, 1);
}

#[test]
fn connect_fails_when_server_pin_is_wrong() {
    let running = start_server();
    let client_identity = DeviceIdentity::generate().expect("client identity");
    let offer = make_offer(&running.transport);
    let wrong_fingerprint = if *running.identity.fingerprint() == [0xAA; 32] {
        [0xBB; 32]
    } else {
        [0xAA; 32]
    };
    let result = PinnedConnection::connect(
        &client_identity,
        wrong_fingerprint,
        offer.endpoint(),
        ConnectionConfig::new(client_config()),
    );
    assert!(matches!(result, Err(ConnectionError::Tls(_))));
    assert_eq!(running.transport.snapshot().paired_clients, 0);
}

#[test]
fn heartbeat_maintenance_detects_timeout_and_resumes_with_session_reset() {
    let running = start_server();
    let client_identity = DeviceIdentity::generate().expect("client identity");
    let offer = pair(&running.transport, &client_identity);
    let config = ConnectionConfig::new(client_config_with_heartbeat(50, 150));
    let mut connection = PinnedConnection::connect(
        &client_identity,
        *offer.server_fingerprint(),
        offer.endpoint(),
        config,
    )
    .expect("connect");
    let original_session = connection.ready_info().expect("ready").session_id;

    // A responsive server accepts heartbeats; maintenance keeps the session
    // active across several heartbeat intervals.
    let responsive_until = Instant::now() + Duration::from_millis(300);
    while Instant::now() < responsive_until {
        thread::sleep(Duration::from_millis(15));
        assert_eq!(connection.maintain(), MaintenanceOutcome::Active);
    }
    assert_eq!(connection.session_state(), SessionState::Active);

    let data: Vec<u8> = (0..BLOCK_SIZE)
        .map(|index| (index as u8).wrapping_mul(7).wrapping_add(3))
        .collect();
    assert_eq!(connection.write(1, data.clone(), true).expect("write"), 1);

    // Block the phone host while the HDP heartbeat timer runs: the phone
    // cannot acknowledge heartbeats, so maintenance times the session out.
    let host_guard = running.host.lock().expect("host lock");
    let mut outcome = MaintenanceOutcome::Active;
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        thread::sleep(Duration::from_millis(10));
        outcome = connection.maintain();
        if outcome != MaintenanceOutcome::Active {
            break;
        }
    }
    assert_eq!(outcome, MaintenanceOutcome::Suspended);
    assert_eq!(connection.session_state(), SessionState::Suspended);
    assert!(connection.ready_info().is_none());
    drop(host_guard);

    // The phone's old transport association observes the loss and becomes
    // resumable; the next operation reconnects lazily with SESSION_RESET.
    wait_for(Duration::from_secs(3), || {
        running.host.lock().expect("host lock").state() == SessionState::Suspended
    });
    let actual = connection.read(1, 1).expect("read after reconnect");
    assert_eq!(actual, data);
    let resumed = connection.ready_info().expect("ready after reconnect");
    assert_eq!(resumed.session_id, original_session);
    assert_eq!(resumed.total_blocks, 8);
    assert_eq!(connection.session_state(), SessionState::Active);
    wait_for(Duration::from_secs(3), || {
        running.transport.snapshot().active_sessions == 1
    });
    let snapshot = running.transport.snapshot();
    assert_eq!(snapshot.total_sessions, 1);
    assert_eq!(snapshot.paired_clients, 1);
    assert_eq!(snapshot.total_pairings, 1);

    drop(connection);
    wait_for(Duration::from_secs(3), || {
        running.transport.snapshot().active_sessions == 0
    });
}

#[test]
fn in_flight_failure_is_honest_and_next_read_reconnects() {
    let running = start_server();
    let client_identity = DeviceIdentity::generate().expect("client identity");
    let offer = pair(&running.transport, &client_identity);
    let proxy = Arc::new(TcpProxy::start(offer.endpoint().to_owned()));
    let mut connection = PinnedConnection::connect(
        &client_identity,
        *offer.server_fingerprint(),
        proxy.addr(),
        ConnectionConfig::new(client_config()),
    )
    .expect("connect through proxy");
    let original_session = connection.ready_info().expect("ready").session_id;
    let known: Vec<u8> = (0..BLOCK_SIZE)
        .map(|index| (index as u8).wrapping_mul(3).wrapping_add(1))
        .collect();
    assert_eq!(
        connection
            .write(0, known.clone(), true)
            .expect("initial write"),
        1
    );
    assert_eq!(connection.read(0, 1).expect("initial read"), known);

    // Keep the phone from answering while an in-flight write is cut at the
    // TCP proxy. The write must fail rather than being silently resubmitted.
    let host_guard = running.host.lock().expect("host lock");
    let proxy_cut = Arc::clone(&proxy);
    let cutter = thread::spawn(move || {
        thread::sleep(Duration::from_millis(80));
        proxy_cut.cut();
    });
    let uncertain = vec![0xCC_u8; BLOCK_SIZE];
    let result = connection.write(1, uncertain, true);
    let _ = cutter.join();
    assert!(result.is_err(), "in-flight write must fail, got {result:?}");
    assert_eq!(connection.session_state(), SessionState::Suspended);
    assert!(connection.ready_info().is_none());
    drop(host_guard);

    wait_for(Duration::from_secs(3), || {
        running.host.lock().expect("host lock").state() == SessionState::Suspended
    });
    // The next operation may reconnect; it resumes the same HDP session.
    let read = connection.read(0, 1).expect("read after reconnect");
    assert_eq!(read, known);
    let ready = connection.ready_info().expect("ready after reconnect");
    assert_eq!(ready.session_id, original_session);
    assert_eq!(connection.session_state(), SessionState::Active);
    let snapshot = running.transport.snapshot();
    assert_eq!(snapshot.total_sessions, 1);

    drop(connection);
    wait_for(Duration::from_secs(3), || {
        running.transport.snapshot().active_sessions == 0
    });
}

#[test]
fn rejected_session_reset_is_terminal_and_reported() {
    let running = start_server();
    let client_identity = DeviceIdentity::generate().expect("client identity");
    let offer = pair(&running.transport, &client_identity);
    let proxy = Arc::new(TcpProxy::start(offer.endpoint().to_owned()));
    let mut connection = PinnedConnection::connect(
        &client_identity,
        *offer.server_fingerprint(),
        proxy.addr(),
        ConnectionConfig::new(client_config()),
    )
    .expect("connect through proxy");
    let data = vec![0x5A_u8; BLOCK_SIZE];
    assert_eq!(connection.write(0, data, true).expect("write"), 1);
    let committed = connection.flush(7).expect("flush");
    assert!(committed >= 1);

    proxy.cut();
    wait_for(Duration::from_secs(3), || {
        connection.maintain() == MaintenanceOutcome::Suspended
    });
    wait_for(Duration::from_secs(3), || {
        running.host.lock().expect("host lock").state() == SessionState::Suspended
    });
    // The client legitimately flushed a higher sequence than the server now
    // claims, so SESSION_RESET is rejected as an integrity failure.
    running
        .host
        .lock()
        .expect("host lock")
        .set_committed_sequence(0);

    match connection.read(0, 1) {
        Err(ConnectionError::ResetRejected(status)) => {
            assert_eq!(status, codes::INTEGRITY_ERROR);
        }
        other => panic!("expected ResetRejected, got {other:?}"),
    }
    assert_eq!(connection.session_state(), SessionState::Failed);
    assert!(connection.ready_info().is_none());
    // The terminal failure is sticky and not retried on later operations.
    match connection.read(0, 1) {
        Err(ConnectionError::ResetRejected(status)) => {
            assert_eq!(status, codes::INTEGRITY_ERROR);
        }
        other => panic!("expected sticky ResetRejected, got {other:?}"),
    }
    assert_eq!(
        running.host.lock().expect("host lock").state(),
        SessionState::Failed
    );
    let snapshot = running.transport.snapshot();
    assert_eq!(snapshot.total_sessions, 1);
}
