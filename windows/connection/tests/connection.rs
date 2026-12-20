#![allow(clippy::unwrap_used)]

use std::fs;
use std::net::TcpStream;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use hdp::session::{ClientConfig, Timeouts};
use hdp::{MAX_PAYLOAD_LEN, SESSION_FLAG_ALLOW_TRIM};
use hyperdrive_android_transport::{TransportConfig, TransportServer};
use hyperdrive_secure_transport::{
    connect_client, pair_as_client, DeviceIdentity, PairingOffer, PairingStatus, TlsClient,
};
use hyperdrive_server::ServerHost;
use hyperdrive_storage::{
    StorageDeviceInfo, StoragePolicy, StorageService, Store, StoreConfig, BLOCK_SIZE,
};
use hyperdrive_windows_connection::{ConnectionConfig, ConnectionError, PinnedConnection};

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
        host,
        TransportConfig {
            bind_addr: "127.0.0.1:0".parse().expect("bind address"),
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
    assert_eq!(connection.ready_info().block_size, BLOCK_SIZE as u32);
    assert_eq!(connection.ready_info().total_blocks, 8);
    assert_eq!(connection.ready_info().server_name, "Test Phone");
    assert!(!connection.ready_info().read_only);
    assert!(connection.ready_info().trim_allowed);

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
