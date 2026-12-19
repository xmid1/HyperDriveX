//! End-to-end service tests for the loopback iSCSI target.
//!
//! A mock phone runs the real HDP storage stack over the pinned TLS transport.
//! Control API commands pair/connect the phone and toggle the iSCSI listener;
//! an in-house initiator drives the real target over TCP. These tests cover
//! persistence, bind-failure retry, SCSI I/O through the service backend,
//! disconnected/reconnected media handling, and the read-only export setting.
//! They do not replace testing against Microsoft's iSCSI Initiator on an
//! elevated Windows machine.

#![allow(clippy::unwrap_used, clippy::too_many_arguments)]
#![allow(dead_code)]

use std::fs;
use std::io::Write;
use std::net::{SocketAddr, TcpListener, TcpStream};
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
    ApiError, ConnectResult, ControlClient, ControlClientError, ControlCommand, DisconnectResult,
    IscsiMetrics, IscsiToggleResult, PairResult, RemoteReadResult, DEFAULT_ISCSI_TARGET_NAME,
};
use hyperdrive_iscsi::pdu::*;
use hyperdrive_iscsi::text::{find_last, parse_text_pairs};
use hyperdrive_secure_transport::DeviceIdentity;
use hyperdrive_server::ServerHost;
use hyperdrive_service::{ControlServer, Runtime, ServiceConfig, ServicePaths};
use hyperdrive_storage::{StorageDeviceInfo, StoragePolicy, StorageService, Store, StoreConfig};

const TARGET: &str = DEFAULT_ISCSI_TARGET_NAME;
const INITIATOR: &str = "iqn.1991-05.com.microsoft:hyperdrive-service-test";
const ISID: [u8; 6] = [0x00, 0x02, 0x3D, 0x00, 0x00, 0x02];
const LOGIN_ITT: u32 = 0x100;
const TARGET_MRDSL: u32 = 65_536;
const CMD_WINDOW: u32 = 128;
const PHONE_BLOCK_SIZE: u32 = 4096;
const PHONE_BLOCKS: u64 = 8;
const PHONE_MAX_REQUEST_BLOCKS: u32 = 4;
const PHONE_BLOCK_BYTES: usize = PHONE_BLOCK_SIZE as usize;

static NEXT_ID: AtomicU64 = AtomicU64::new(0);

// ---------------------------------------------------------------------------
// Service and phone harnesses
// ---------------------------------------------------------------------------

struct TestDir {
    path: PathBuf,
}

impl TestDir {
    fn new(name: &str) -> Self {
        let root = std::env::temp_dir().join("hyperdrive-service-iscsi-tests");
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

fn wait_until(timeout: Duration, mut predicate: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + timeout;
    loop {
        if predicate() {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        thread::sleep(Duration::from_millis(10));
    }
}

fn iscsi_config() -> ServiceConfig {
    ServiceConfig {
        bind_addr: "127.0.0.1:0".to_owned(),
        driver_bridge: false,
        iscsi_enabled: false,
        iscsi_bind_addr: "127.0.0.1:0".to_owned(),
        ..ServiceConfig::default()
    }
}

fn phone_store_config() -> StoreConfig {
    StoreConfig {
        capacity_blocks: PHONE_BLOCKS,
        journal_bytes: 256 * 1024,
        checkpoint_bytes: 64 * 1024,
        disk_uuid: *b"hyperdrive-svc-t",
    }
}

fn phone_device_info() -> StorageDeviceInfo {
    StorageDeviceInfo {
        vendor: "HyperDrive".to_owned(),
        model: "Test Store".to_owned(),
        serial: "SERVICE-ISCSI-001".to_owned(),
        firmware: "0.1".to_owned(),
        max_request_blocks: PHONE_MAX_REQUEST_BLOCKS,
        capabilities: 0,
    }
}

fn phone_server_config() -> ServerConfig {
    ServerConfig {
        device_name: "Test Phone".to_owned(),
        block_size: PHONE_BLOCK_SIZE,
        total_blocks: PHONE_BLOCKS,
        max_request_blocks: PHONE_MAX_REQUEST_BLOCKS,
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
struct PhoneServer {
    transport: TransportServer,
    _dir: TestDir,
}

impl PhoneServer {
    fn start(name: &str) -> Self {
        let dir = TestDir::new(name);
        let file = dir.path.join("phone.hdx");
        let (store, report) = Store::create(&file, &phone_store_config()).expect("create store");
        let service =
            StorageService::new(store, report, phone_device_info(), StoragePolicy::default())
                .expect("create storage service");
        let host = ServerHost::new(service, phone_server_config(), [0; 16], 1)
            .expect("create server host");
        let host = Arc::new(Mutex::new(host));
        let identity = DeviceIdentity::generate().expect("phone identity");
        let transport = TransportServer::start(
            identity,
            host,
            TransportConfig {
                bind_addr: "127.0.0.1:0".parse().expect("bind address"),
                require_auth: true,
                paired_clients: Vec::new(),
            },
        )
        .expect("start phone transport");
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
    _dir: TestDir,
    runtime: Arc<Runtime>,
    server: Option<ControlServer>,
    stop: Arc<AtomicBool>,
    addr: String,
}

impl ServiceHarness {
    fn start(name: &str, config: ServiceConfig) -> Self {
        let dir = TestDir::new(name);
        let paths = ServicePaths::new(dir.path.clone());
        config.save_to(&paths.config_file()).expect("save config");
        let runtime = Arc::new(Runtime::new(paths, config).expect("runtime"));
        let stop = Arc::new(AtomicBool::new(false));
        let server = ControlServer::start(
            Arc::clone(&runtime),
            "127.0.0.1:0".parse().expect("bind address"),
            Arc::clone(&stop),
        )
        .expect("control server");
        let addr = server.bound_addr().to_string();
        Self {
            _dir: dir,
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
        self.runtime.shutdown_iscsi();
    }
}

fn expect_api_error(result: Result<serde_json::Value, ControlClientError>) -> ApiError {
    match result {
        Err(ControlClientError::Remote(error)) => error,
        other => panic!("expected remote API error, got {other:?}"),
    }
}

fn pair_and_connect(client: &mut ControlClient, phone: &PhoneServer) -> String {
    let paired: PairResult = client
        .call(ControlCommand::Pair {
            offer: phone.offer(),
            name: Some("Test Phone".to_owned()),
        })
        .unwrap();
    assert_eq!(paired.server.endpoint, phone.endpoint());
    let server_id = paired.server.server_id.clone();
    let connected: ConnectResult = client
        .call(ControlCommand::Connect {
            server_id: server_id.clone(),
        })
        .unwrap();
    assert_eq!(connected.connection.session_state, "ACTIVE");
    assert_eq!(connected.connection.block_size, PHONE_BLOCK_SIZE);
    assert_eq!(connected.connection.total_blocks, PHONE_BLOCKS);
    assert_eq!(
        connected.connection.max_request_blocks,
        PHONE_MAX_REQUEST_BLOCKS
    );
    server_id
}

// ---------------------------------------------------------------------------
// In-house initiator harness (single-stage login, normal sessions)
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
struct ClientOptions {
    header_digest: bool,
    data_digest: bool,
    immediate_data: bool,
    max_burst: u32,
    first_burst: u32,
    initiator_mrdsl: u32,
    cmd_sn: u32,
}

impl Default for ClientOptions {
    fn default() -> Self {
        Self {
            header_digest: false,
            data_digest: false,
            immediate_data: true,
            max_burst: 262_144,
            first_burst: 65_536,
            initiator_mrdsl: 8192,
            cmd_sn: 1,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct DataInInfo {
    itt: u32,
    ttt: u32,
    stat_sn: u32,
    data_sn: u32,
    buffer_offset: u32,
    residual_flags: u8,
    residual_count: u32,
    status: u8,
    byte1: u8,
    data_len: usize,
    exp_cmd_sn: u32,
    max_cmd_sn: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct R2tInfo {
    itt: u32,
    lun: u64,
    ttt: u32,
    r2tsn: u32,
    offset: u32,
    length: u32,
    stat_sn: u32,
    exp_cmd_sn: u32,
    max_cmd_sn: u32,
}

#[derive(Debug)]
struct ScsiDone {
    status: u8,
    sense: Option<(u8, u8, u8)>,
    data: Vec<u8>,
    data_in_pdus: Vec<DataInInfo>,
    r2ts: Vec<R2tInfo>,
    stat_sn: u32,
    residual_flags: u8,
    residual_count: u32,
    exp_cmd_sn: u32,
    max_cmd_sn: u32,
    exp_data_sn: u32,
}

struct TestClient {
    stream: TcpStream,
    header_digest: bool,
    data_digest: bool,
    immediate_data: bool,
    max_burst: u32,
    first_burst: u32,
    /// Maximum data segment length the target may send to this initiator.
    mrdsl: u32,
    /// Maximum data segment length this initiator may send to the target.
    target_mrdsl: u32,
    cmd_sn: u32,
    next_itt: u32,
    exp_stat_sn: u32,
}

fn login_text(target: &str, opts: &ClientOptions) -> String {
    format!(
        "InitiatorName={INITIATOR}\0TargetName={target}\0SessionType=Normal\0AuthMethod=None\0\
         HeaderDigest={}\0DataDigest={}\0MaxRecvDataSegmentLength={}\0MaxBurstLength={}\0\
         FirstBurstLength={}\0ImmediateData={}\0InitialR2T=Yes\0MaxOutstandingR2T=1\0\
         DataPDUInOrder=Yes\0DataSequenceInOrder=Yes\0DefaultTime2Wait=2\0\
         DefaultTime2Retain=20\0ErrorRecoveryLevel=0\0MaxConnections=1\0\
         TaskReporting=RFC3720\0iSCSIProtocolLevel=1\0",
        if opts.header_digest { "CRC32C" } else { "None" },
        if opts.data_digest { "CRC32C" } else { "None" },
        opts.initiator_mrdsl,
        opts.max_burst,
        opts.first_burst,
        if opts.immediate_data { "Yes" } else { "No" },
    )
}

fn connect_client(addr: SocketAddr, target: &str, opts: ClientOptions) -> TestClient {
    let mut stream = TcpStream::connect(addr).unwrap();
    stream.set_nodelay(true).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    stream
        .set_write_timeout(Some(Duration::from_secs(5)))
        .unwrap();

    let text = login_text(target, &opts);
    let request = login_request(
        LOGIN_ITT,
        ISID,
        0,
        0,
        opts.cmd_sn,
        0,
        0,
        0,
        STAGE_OPERATIONAL,
        STAGE_FULL_FEATURE,
        true,
        false,
        text.as_bytes(),
    );
    stream.write_all(&request.encode(false, false)).unwrap();
    stream.flush().unwrap();
    let reply = read_pdu(&mut stream, false, false, 1024 * 1024).unwrap();
    assert_eq!(reply.opcode(), OP_LOGIN_RESPONSE);
    assert_eq!(reply.bhs[36], 0, "login status class");
    assert_eq!(reply.bhs[37], 0, "login status detail");
    assert_eq!(
        reply.bhs[1],
        FLAG_TRANSIT | (STAGE_OPERATIONAL << 2) | STAGE_FULL_FEATURE
    );
    assert_eq!(get_u32(&reply.bhs, 24), 0);
    assert_eq!(get_u16(&reply.bhs, 14), 1);
    assert_eq!(get_u32(&reply.bhs, 28), opts.cmd_sn);
    assert_eq!(
        get_u32(&reply.bhs, 32),
        opts.cmd_sn.wrapping_add(CMD_WINDOW - 1)
    );
    let pairs = parse_text_pairs(&reply.data, true).unwrap();
    let value = |key: &str| find_last(&pairs, key).map(str::to_owned);
    assert_eq!(value("TargetPortalGroupTag").as_deref(), Some("1"));
    assert_eq!(value("MaxRecvDataSegmentLength").as_deref(), Some("65536"));
    let expected_hd = if opts.header_digest { "CRC32C" } else { "None" };
    let expected_dd = if opts.data_digest { "CRC32C" } else { "None" };
    assert_eq!(value("HeaderDigest").as_deref(), Some(expected_hd));
    assert_eq!(value("DataDigest").as_deref(), Some(expected_dd));
    let negotiated_immediate = value("ImmediateData").as_deref() == Some("Yes");
    assert_eq!(
        negotiated_immediate, opts.immediate_data,
        "ImmediateData negotiation"
    );
    let max_burst: u32 = value("MaxBurstLength").unwrap().parse().unwrap();
    let first_burst: u32 = value("FirstBurstLength").unwrap().parse().unwrap();
    assert_eq!(max_burst, opts.max_burst.min(262_144));
    assert_eq!(first_burst, opts.first_burst.min(65_536).min(max_burst));

    TestClient {
        stream,
        header_digest: opts.header_digest,
        data_digest: opts.data_digest,
        immediate_data: negotiated_immediate,
        max_burst,
        first_burst,
        mrdsl: opts.initiator_mrdsl,
        target_mrdsl: TARGET_MRDSL,
        cmd_sn: opts.cmd_sn,
        next_itt: 0x2000,
        exp_stat_sn: 1,
    }
}

impl TestClient {
    fn send(&mut self, pdu: &Pdu) {
        let bytes = pdu.encode(self.header_digest, self.data_digest);
        self.stream.write_all(&bytes).unwrap();
        self.stream.flush().unwrap();
    }

    fn read_pdu(&mut self) -> Pdu {
        let pdu = read_pdu(
            &mut self.stream,
            self.header_digest,
            self.data_digest,
            16 * 1024 * 1024,
        )
        .unwrap();
        let advances = match pdu.opcode() {
            OP_SCSI_DATA_IN => pdu.bhs[1] & DATA_IN_STATUS != 0,
            OP_R2T => false,
            _ => true,
        };
        if advances {
            self.exp_stat_sn = get_u32(&pdu.bhs, 24).wrapping_add(1);
        }
        pdu
    }

    fn alloc_itt(&mut self) -> u32 {
        let itt = self.next_itt;
        self.next_itt = self.next_itt.wrapping_add(1);
        itt
    }

    fn take_cmd_sn(&mut self) -> u32 {
        let value = self.cmd_sn;
        self.cmd_sn = self.cmd_sn.wrapping_add(1);
        value
    }

    fn scsi_command_raw(
        &mut self,
        itt: u32,
        lun: u64,
        edtl: u32,
        cdb: &[u8; 16],
        byte1: u8,
        immediate: bool,
        data: &[u8],
    ) -> u32 {
        let cmd_sn = if immediate {
            self.cmd_sn
        } else {
            self.take_cmd_sn()
        };
        let pdu = scsi_command(
            itt,
            lun,
            edtl,
            cmd_sn,
            self.exp_stat_sn,
            cdb,
            byte1,
            immediate,
            data,
        );
        self.send(&pdu);
        cmd_sn
    }

    fn parse_scsi_response(&self, pdu: &Pdu) -> ScsiDone {
        assert_eq!(pdu.opcode(), OP_SCSI_RESPONSE);
        assert_eq!(pdu.bhs[1] & 0x80, 0x80, "SCSI Response F bit");
        assert_eq!(pdu.bhs[2], 0, "SCSI Response code");
        let status = pdu.bhs[3];
        let residual_flags = pdu.bhs[1] & 0x06;
        let sense = if pdu.data.is_empty() {
            assert_ne!(
                status, SCSI_STATUS_CHECK_CONDITION,
                "CHECK CONDITION requires sense data"
            );
            None
        } else {
            assert_eq!(status, SCSI_STATUS_CHECK_CONDITION);
            let length = usize::from(get_u16(&pdu.data, 0));
            assert_eq!(length, 18);
            assert_eq!(pdu.data.len(), 2 + length);
            let fixed = &pdu.data[2..20];
            assert_eq!(fixed[0], 0x70);
            assert_eq!(fixed[7], 0x0A);
            Some((fixed[2], fixed[12], fixed[13]))
        };
        ScsiDone {
            status,
            sense,
            data: Vec::new(),
            data_in_pdus: Vec::new(),
            r2ts: Vec::new(),
            stat_sn: get_u32(&pdu.bhs, 24),
            residual_flags,
            residual_count: get_u32(&pdu.bhs, 44),
            exp_cmd_sn: get_u32(&pdu.bhs, 28),
            max_cmd_sn: get_u32(&pdu.bhs, 32),
            exp_data_sn: get_u32(&pdu.bhs, 36),
        }
    }

    fn collect_scsi(&mut self, itt: u32, r2ts: Vec<R2tInfo>) -> ScsiDone {
        let mut data = Vec::new();
        let mut data_in_pdus = Vec::new();
        loop {
            let pdu = self.read_pdu();
            match pdu.opcode() {
                OP_SCSI_DATA_IN => {
                    let info = DataInInfo {
                        itt: get_u32(&pdu.bhs, 16),
                        ttt: get_u32(&pdu.bhs, 20),
                        stat_sn: get_u32(&pdu.bhs, 24),
                        data_sn: get_u32(&pdu.bhs, 36),
                        buffer_offset: get_u32(&pdu.bhs, 40),
                        residual_flags: pdu.bhs[1] & 0x06,
                        residual_count: get_u32(&pdu.bhs, 44),
                        status: pdu.bhs[3],
                        byte1: pdu.bhs[1],
                        data_len: pdu.data.len(),
                        exp_cmd_sn: get_u32(&pdu.bhs, 28),
                        max_cmd_sn: get_u32(&pdu.bhs, 32),
                    };
                    assert_eq!(info.itt, itt, "Data-In ITT mismatch");
                    assert_eq!(info.ttt, RESERVED_TAG, "Data-In TTT must be reserved");
                    assert_eq!(info.byte1 & DATA_IN_A, 0, "A bit must not be set at ERL=0");
                    assert_eq!(
                        info.byte1
                            & !(DATA_IN_F
                                | DATA_IN_A
                                | DATA_IN_OVERFLOW
                                | DATA_IN_UNDERFLOW
                                | DATA_IN_STATUS),
                        0,
                        "reserved Data-In flag bits set"
                    );
                    let final_pdu = info.byte1 & DATA_IN_STATUS != 0;
                    if final_pdu {
                        assert_ne!(info.byte1 & DATA_IN_F, 0, "final PDU must set F");
                        assert_eq!(info.status, SCSI_STATUS_GOOD);
                    } else {
                        assert_eq!(info.stat_sn, 0, "non-final Data-In StatSN must be 0");
                        assert_eq!(info.status, 0, "non-final Data-In status must be 0");
                        assert_eq!(info.residual_count, 0);
                        assert_eq!(info.residual_flags, 0);
                    }
                    data.extend_from_slice(&pdu.data);
                    data_in_pdus.push(info.clone());
                    if final_pdu {
                        return ScsiDone {
                            status: info.status,
                            sense: None,
                            data,
                            data_in_pdus,
                            r2ts,
                            stat_sn: info.stat_sn,
                            residual_flags: info.residual_flags,
                            residual_count: info.residual_count,
                            exp_cmd_sn: info.exp_cmd_sn,
                            max_cmd_sn: info.max_cmd_sn,
                            exp_data_sn: 0,
                        };
                    }
                }
                OP_SCSI_RESPONSE => {
                    assert_eq!(get_u32(&pdu.bhs, 16), itt, "SCSI Response ITT mismatch");
                    let mut done = self.parse_scsi_response(&pdu);
                    done.r2ts = r2ts;
                    return done;
                }
                other => panic!(
                    "unexpected opcode 0x{other:02x} while awaiting completion of ITT 0x{itt:x}"
                ),
            }
        }
    }

    fn scsi_read(&mut self, cdb: &[u8; 16], edtl: u32) -> ScsiDone {
        let itt = self.alloc_itt();
        self.scsi_command_raw(itt, 0, edtl, cdb, CMD_F | CMD_R, false, &[]);
        self.collect_scsi(itt, Vec::new())
    }

    fn scsi_no_data(&mut self, cdb: &[u8; 16]) -> ScsiDone {
        self.scsi_raw_no_data(cdb, 0, CMD_F)
    }

    fn scsi_raw_no_data(&mut self, cdb: &[u8; 16], edtl: u32, byte1: u8) -> ScsiDone {
        let itt = self.alloc_itt();
        self.scsi_command_raw(itt, 0, edtl, cdb, byte1, false, &[]);
        self.collect_scsi(itt, Vec::new())
    }

    fn immediate_len(&self, edtl: u32, data_len: usize) -> usize {
        if self.immediate_data && data_len > 0 {
            (self.first_burst as usize)
                .min(edtl as usize)
                .min(self.target_mrdsl as usize)
                .min(data_len)
        } else {
            0
        }
    }

    fn send_data_out_for_r2t(&mut self, itt: u32, r2t: &R2tInfo, data: &[u8]) {
        let start = r2t.offset as usize;
        let end = start + r2t.length as usize;
        assert!(end <= data.len(), "R2T exceeds transfer buffer");
        let mut data_sn = 0_u32;
        let mut position = start;
        while position < end {
            let chunk_len = (end - position).min(self.target_mrdsl as usize);
            let last = position + chunk_len == end;
            let pdu = scsi_data_out(
                itt,
                r2t.ttt,
                self.exp_stat_sn,
                data_sn,
                position as u32,
                0,
                last,
                &data[position..position + chunk_len],
            );
            self.send(&pdu);
            data_sn = data_sn.wrapping_add(1);
            position += chunk_len;
        }
    }

    fn parse_r2t(&self, pdu: &Pdu) -> R2tInfo {
        assert_eq!(pdu.opcode(), OP_R2T);
        assert_eq!(pdu.bhs[1] & 0x80, 0x80, "R2T F bit");
        R2tInfo {
            itt: get_u32(&pdu.bhs, 16),
            lun: get_u64(&pdu.bhs, 8),
            ttt: get_u32(&pdu.bhs, 20),
            stat_sn: get_u32(&pdu.bhs, 24),
            exp_cmd_sn: get_u32(&pdu.bhs, 28),
            max_cmd_sn: get_u32(&pdu.bhs, 32),
            r2tsn: get_u32(&pdu.bhs, 36),
            offset: get_u32(&pdu.bhs, 40),
            length: get_u32(&pdu.bhs, 44),
        }
    }

    /// Runs a write-type SCSI command end-to-end, honouring negotiated
    /// immediate-data and burst parameters.
    fn scsi_write(&mut self, cdb: &[u8; 16], edtl: u32, data: &[u8]) -> ScsiDone {
        let itt = self.alloc_itt();
        let immediate_len = self.immediate_len(edtl, data.len());
        self.scsi_command_raw(
            itt,
            0,
            edtl,
            cdb,
            CMD_F | CMD_W,
            immediate_len > 0,
            &data[..immediate_len],
        );
        let mut sent = immediate_len;
        let mut r2ts = Vec::new();
        let mut next_r2tsn = 0_u32;
        let mut last_ttt = 0_u32;
        loop {
            let pdu = self.read_pdu();
            match pdu.opcode() {
                OP_R2T => {
                    let r2t = self.parse_r2t(&pdu);
                    assert_eq!(r2t.itt, itt);
                    assert_eq!(r2t.lun, 0);
                    assert_eq!(r2t.r2tsn, next_r2tsn);
                    next_r2tsn = next_r2tsn.wrapping_add(1);
                    assert_eq!(
                        r2t.offset as usize, sent,
                        "R2T offset must follow data sent"
                    );
                    assert!(r2t.length > 0, "empty R2T");
                    assert_eq!(r2t.stat_sn, self.exp_stat_sn, "R2T StatSN must not advance");
                    assert_ne!(r2t.ttt, RESERVED_TAG);
                    assert_ne!(r2t.ttt, 0);
                    assert_ne!(r2t.ttt, last_ttt, "R2T TTT must be fresh");
                    last_ttt = r2t.ttt;
                    assert!(
                        r2t.offset as usize + r2t.length as usize <= data.len(),
                        "R2T exceeds expected transfer length"
                    );
                    self.send_data_out_for_r2t(itt, &r2t, data);
                    sent = r2t.offset as usize + r2t.length as usize;
                    r2ts.push(r2t);
                }
                OP_SCSI_RESPONSE => {
                    assert_eq!(get_u32(&pdu.bhs, 16), itt);
                    let mut done = self.parse_scsi_response(&pdu);
                    done.r2ts = r2ts;
                    assert_eq!(
                        sent,
                        data.len(),
                        "write completed before all data was transferred"
                    );
                    return done;
                }
                OP_SCSI_DATA_IN => panic!("unexpected Data-In for write command"),
                other => panic!("unexpected opcode 0x{other:02x} during write"),
            }
        }
    }

    fn logout(&mut self, reason: u8, immediate: bool) -> Pdu {
        let itt = self.alloc_itt();
        let cmd_sn = if immediate {
            self.cmd_sn
        } else {
            self.take_cmd_sn()
        };
        let pdu = logout_request(itt, 0, cmd_sn, self.exp_stat_sn, reason, immediate);
        self.send(&pdu);
        let reply = self.read_pdu();
        assert_eq!(reply.opcode(), OP_LOGOUT_RESPONSE);
        assert_eq!(get_u32(&reply.bhs, 16), itt);
        reply
    }
}

// ---------------------------------------------------------------------------
// CDB builders
// ---------------------------------------------------------------------------

fn cdb_test_unit_ready() -> [u8; 16] {
    [0_u8; 16]
}

fn cdb_inquiry(allocation: u8) -> [u8; 16] {
    let mut cdb = [0_u8; 16];
    cdb[0] = 0x12;
    cdb[4] = allocation;
    cdb
}

fn cdb_mode_sense_6(page: u8, allocation: u8) -> [u8; 16] {
    let mut cdb = [0_u8; 16];
    cdb[0] = 0x1A;
    cdb[2] = page;
    cdb[4] = allocation;
    cdb
}

fn cdb_read_capacity_10() -> [u8; 16] {
    let mut cdb = [0_u8; 16];
    cdb[0] = 0x25;
    cdb
}

fn cdb_read_10(lba: u32, blocks: u16) -> [u8; 16] {
    let mut cdb = [0_u8; 16];
    cdb[0] = 0x28;
    cdb[2..6].copy_from_slice(&lba.to_be_bytes());
    cdb[7..9].copy_from_slice(&blocks.to_be_bytes());
    cdb
}

fn cdb_write_10(lba: u32, blocks: u16, fua: bool) -> [u8; 16] {
    let mut cdb = [0_u8; 16];
    cdb[0] = 0x2A;
    cdb[1] = if fua { 0x08 } else { 0 };
    cdb[2..6].copy_from_slice(&lba.to_be_bytes());
    cdb[7..9].copy_from_slice(&blocks.to_be_bytes());
    cdb
}

fn cdb_sync_cache_10() -> [u8; 16] {
    let mut cdb = [0_u8; 16];
    cdb[0] = 0x35;
    cdb
}

fn cdb_unmap(param_len: u16) -> [u8; 16] {
    let mut cdb = [0_u8; 16];
    cdb[0] = 0x42;
    cdb[7..9].copy_from_slice(&param_len.to_be_bytes());
    cdb
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[test]
fn iscsi_toggle_persists_and_listener_starts_and_stops() {
    let harness = ServiceHarness::start("iscsi-toggle", iscsi_config());
    let mut client = harness.client();

    let initial = client.status().unwrap();
    assert!(!initial.iscsi.enabled);
    assert!(!initial.iscsi.running);
    assert_eq!(initial.iscsi.bind_addr, "127.0.0.1:0");
    assert_eq!(initial.iscsi.listen_addr, None);
    assert_eq!(initial.iscsi.target_name, TARGET);
    assert!(!initial.iscsi.read_only);
    assert_eq!(initial.iscsi.error, None);
    assert_eq!(initial.iscsi.metrics, IscsiMetrics::default());

    let enabled: IscsiToggleResult = client
        .call(ControlCommand::SetIscsi { enabled: true })
        .unwrap();
    assert!(enabled.enabled);
    let status = client.status().unwrap().iscsi;
    assert!(status.enabled);
    assert!(status.running);
    assert_eq!(status.error, None);
    let listen_addr = status.listen_addr.clone().expect("listen address");
    assert_ne!(listen_addr, "127.0.0.1:0");
    let socket: SocketAddr = listen_addr.parse().unwrap();
    assert!(socket.ip().is_loopback());
    assert_ne!(socket.port(), 0);
    assert!(harness.runtime.iscsi_enabled());
    let persisted = ServiceConfig::load_from(&harness.runtime.paths().config_file()).unwrap();
    assert!(persisted.iscsi_enabled);
    drop(TcpStream::connect(socket).expect("listener accepts TCP"));

    // Enabling again is idempotent and keeps the same listener.
    let again: IscsiToggleResult = client
        .call(ControlCommand::SetIscsi { enabled: true })
        .unwrap();
    assert!(again.enabled);
    let again_status = client.status().unwrap().iscsi;
    assert!(again_status.running);
    assert_eq!(
        again_status.listen_addr.as_deref(),
        Some(listen_addr.as_str())
    );

    let disabled: IscsiToggleResult = client
        .call(ControlCommand::SetIscsi { enabled: false })
        .unwrap();
    assert!(!disabled.enabled);
    let status = client.status().unwrap().iscsi;
    assert!(!status.enabled);
    assert!(!status.running);
    assert_eq!(status.listen_addr, None);
    assert_eq!(status.error, None);
    assert_eq!(status.metrics, IscsiMetrics::default());
    assert!(!harness.runtime.iscsi_enabled());
    let persisted = ServiceConfig::load_from(&harness.runtime.paths().config_file()).unwrap();
    assert!(!persisted.iscsi_enabled);
    assert!(
        wait_until(Duration::from_secs(3), || {
            TcpStream::connect_timeout(&socket, Duration::from_millis(200)).is_err()
        }),
        "listener socket should stop accepting connections"
    );

    // A restarted runtime reports the persisted disabled state.
    let reloaded = Runtime::new(harness.runtime.paths().clone(), persisted).unwrap();
    let reloaded_status = reloaded.status().unwrap().iscsi;
    assert!(!reloaded_status.enabled);
    assert!(!reloaded_status.running);
    assert_eq!(reloaded_status.listen_addr, None);
    assert_eq!(reloaded_status.error, None);
}

#[test]
fn iscsi_failed_start_does_not_persist_and_can_be_retried() {
    let blocker = TcpListener::bind("127.0.0.1:0").unwrap();
    let blocked_addr = blocker.local_addr().unwrap().to_string();

    // Boot-time startup failure is reported instead of failing service startup.
    let boot_dir = TestDir::new("iscsi-boot-failure");
    let boot_paths = ServicePaths::new(boot_dir.path.clone());
    let boot_config = ServiceConfig {
        iscsi_enabled: true,
        iscsi_bind_addr: blocked_addr.clone(),
        ..iscsi_config()
    };
    let boot = Runtime::new(boot_paths, boot_config).unwrap();
    let boot_status = boot.iscsi_status();
    assert!(boot_status.enabled);
    assert!(!boot_status.running);
    assert_eq!(boot_status.listen_addr, None);
    let boot_error = boot_status.error.as_deref().expect("boot start error");
    assert!(
        boot_error.contains("iSCSI target failed to start"),
        "unexpected boot error: {boot_error}"
    );
    assert!(boot.iscsi_enabled());
    assert_eq!(boot.status().unwrap().iscsi, boot_status);
    drop(boot);

    // Runtime toggle failure returns an API error and stays disabled.
    let harness = ServiceHarness::start(
        "iscsi-retry",
        ServiceConfig {
            iscsi_bind_addr: blocked_addr.clone(),
            ..iscsi_config()
        },
    );
    let mut client = harness.client();
    let api = expect_api_error(client.call_value(ControlCommand::SetIscsi { enabled: true }));
    assert_eq!(api.code, "internal");
    assert!(
        api.message.contains("iSCSI target failed to start"),
        "unexpected API error: {}",
        api.message
    );
    let status = client.status().unwrap().iscsi;
    assert!(!status.enabled);
    assert!(!status.running);
    assert_eq!(status.listen_addr, None);
    let error = status.error.as_deref().expect("status error");
    assert!(
        error.contains("iSCSI target failed to start"),
        "unexpected status error: {error}"
    );
    assert!(!harness.runtime.iscsi_enabled());
    let persisted = ServiceConfig::load_from(&harness.runtime.paths().config_file()).unwrap();
    assert!(!persisted.iscsi_enabled);

    // Releasing the blocked port lets a retry succeed and persist.
    drop(blocker);
    let enabled: IscsiToggleResult = client
        .call(ControlCommand::SetIscsi { enabled: true })
        .unwrap();
    assert!(enabled.enabled);
    let status = client.status().unwrap().iscsi;
    assert!(status.enabled);
    assert!(status.running);
    assert_eq!(status.listen_addr.as_deref(), Some(blocked_addr.as_str()));
    assert_eq!(status.error, None);
    let persisted = ServiceConfig::load_from(&harness.runtime.paths().config_file()).unwrap();
    assert!(persisted.iscsi_enabled);
    drop(
        TcpStream::connect(blocked_addr.parse::<SocketAddr>().unwrap())
            .expect("retried listener accepts TCP"),
    );
}

#[test]
fn iscsi_exposes_paired_phone_disk_for_windows_style_scsi_io() {
    let phone = PhoneServer::start("iscsi-scsi-phone");
    let harness = ServiceHarness::start("iscsi-scsi-io", iscsi_config());
    let mut client = harness.client();
    let _server_id = pair_and_connect(&mut client, &phone);

    let enabled: IscsiToggleResult = client
        .call(ControlCommand::SetIscsi { enabled: true })
        .unwrap();
    assert!(enabled.enabled);
    let status = client.status().unwrap().iscsi;
    assert!(status.running);
    let addr: SocketAddr = status.listen_addr.expect("listen address").parse().unwrap();

    let mut initiator = connect_client(
        addr,
        TARGET,
        ClientOptions {
            header_digest: true,
            data_digest: true,
            max_burst: 8192,
            first_burst: 4096,
            initiator_mrdsl: 4096,
            ..ClientOptions::default()
        },
    );
    assert_eq!(initiator.max_burst, 8192);
    assert_eq!(initiator.first_burst, 4096);
    assert_eq!(initiator.mrdsl, 4096);
    assert!(initiator.immediate_data);

    // INQUIRY is exempt from unit attention and reports the HyperDrive vendor.
    let inquiry = initiator.scsi_read(&cdb_inquiry(36), 36);
    assert_eq!(inquiry.status, SCSI_STATUS_GOOD);
    assert_eq!(inquiry.data.len(), 36);
    assert_eq!(&inquiry.data[8..16], b"HYPERDRV");

    // Power-on unit attention, then healthy TEST UNIT READY.
    let ua = initiator.scsi_no_data(&cdb_test_unit_ready());
    assert_eq!(ua.status, SCSI_STATUS_CHECK_CONDITION);
    assert_eq!(ua.sense, Some((0x06, 0x29, 0x00)));
    let ready = initiator.scsi_no_data(&cdb_test_unit_ready());
    assert_eq!(ready.status, SCSI_STATUS_GOOD);

    // READ CAPACITY(10): 8 blocks of 4096 bytes => last LBA 7.
    let capacity = initiator.scsi_read(&cdb_read_capacity_10(), 8);
    assert_eq!(capacity.status, SCSI_STATUS_GOOD);
    assert_eq!(capacity.data.len(), 8);
    assert_eq!(
        u32::from_be_bytes(capacity.data[0..4].try_into().unwrap()),
        7
    );
    assert_eq!(
        u32::from_be_bytes(capacity.data[4..8].try_into().unwrap()),
        PHONE_BLOCK_SIZE
    );

    // 6-block FUA write at LBA 1 with 4 KiB immediate data and 8 KiB bursts.
    let pattern: Vec<u8> = (0..6 * PHONE_BLOCK_BYTES)
        .map(|index| ((index * 11 + 7) % 251) as u8)
        .collect();
    let write = initiator.scsi_write(&cdb_write_10(1, 6, true), 24_576, &pattern);
    assert_eq!(write.status, SCSI_STATUS_GOOD);
    let r2t_layout: Vec<(u32, u32)> = write
        .r2ts
        .iter()
        .map(|r2t| (r2t.offset, r2t.length))
        .collect();
    assert_eq!(r2t_layout, vec![(4096, 8192), (12288, 8192), (20480, 4096)]);

    // Read back: 6 Data-In PDUs capped by the initiator's 4 KiB MRDSL,
    // two PDUs per 8 KiB burst sequence.
    let read = initiator.scsi_read(&cdb_read_10(1, 6), 24_576);
    assert_eq!(read.status, SCSI_STATUS_GOOD);
    assert_eq!(read.data, pattern);
    assert_eq!(read.data_in_pdus.len(), 6);
    for (index, pdu) in read.data_in_pdus.iter().enumerate() {
        assert_eq!(pdu.data_len, PHONE_BLOCK_BYTES);
        assert_eq!(pdu.data_sn, index as u32);
        assert_eq!(pdu.buffer_offset as usize, index * PHONE_BLOCK_BYTES);
        let sequence_end = index % 2 == 1;
        assert_eq!(
            pdu.byte1 & DATA_IN_F != 0,
            sequence_end,
            "F bit on Data-In PDU {index}"
        );
        let final_pdu = index == 5;
        assert_eq!(
            pdu.byte1 & DATA_IN_STATUS != 0,
            final_pdu,
            "S bit on Data-In PDU {index}"
        );
        if final_pdu {
            assert_eq!(pdu.status, SCSI_STATUS_GOOD);
            assert_eq!(pdu.stat_sn, read.stat_sn);
        } else {
            assert_eq!(pdu.stat_sn, 0);
        }
    }

    let sync = initiator.scsi_no_data(&cdb_sync_cache_10());
    assert_eq!(sync.status, SCSI_STATUS_GOOD);

    // UNMAP 2 blocks at LBA 2 using a 24-byte parameter list sent as
    // immediate data.
    let mut unmap_body = vec![0_u8; 24];
    unmap_body[0..2].copy_from_slice(&22_u16.to_be_bytes());
    unmap_body[2..4].copy_from_slice(&16_u16.to_be_bytes());
    unmap_body[8..16].copy_from_slice(&2_u64.to_be_bytes());
    unmap_body[16..20].copy_from_slice(&2_u32.to_be_bytes());
    let unmap = initiator.scsi_write(&cdb_unmap(24), 24, &unmap_body);
    assert_eq!(unmap.status, SCSI_STATUS_GOOD);
    assert!(unmap.r2ts.is_empty());

    let zeroed = initiator.scsi_read(&cdb_read_10(2, 2), 8192);
    assert_eq!(zeroed.status, SCSI_STATUS_GOOD);
    assert_eq!(zeroed.data, vec![0_u8; 2 * PHONE_BLOCK_BYTES]);
    assert_eq!(zeroed.data_in_pdus.len(), 2);
    assert_eq!(zeroed.data_in_pdus[0].byte1 & DATA_IN_F, 0);
    assert_ne!(zeroed.data_in_pdus[1].byte1 & DATA_IN_F, 0);

    // Metrics cover 9 SCSI commands plus the 3 R2T Data-Out PDUs.
    let metrics = client.status().unwrap().iscsi.metrics;
    assert_eq!(metrics.active_connections, 1);
    assert_eq!(metrics.active_sessions, 1);
    assert_eq!(metrics.normal_sessions, 1);
    assert_eq!(metrics.discovery_sessions, 0);
    assert_eq!(metrics.logins, 1);
    assert_eq!(metrics.logouts, 0);
    assert_eq!(metrics.rejected_logins, 0);
    assert_eq!(metrics.protocol_errors, 0);
    assert_eq!(metrics.commands_total, 12);
    assert_eq!(metrics.scsi_commands, 9);
    assert_eq!(metrics.reads, 2);
    assert_eq!(metrics.bytes_read, 32_768);
    assert_eq!(metrics.writes, 1);
    assert_eq!(metrics.bytes_written, 24_576);
    assert_eq!(metrics.flushes, 1);
    assert_eq!(metrics.unmaps, 1);
    assert_eq!(metrics.last_error, None);

    let logout = initiator.logout(LOGOUT_CLOSE_SESSION, false);
    assert_eq!(logout.bhs[2], LOGOUT_RESP_SUCCESS);
    assert!(
        wait_until(Duration::from_secs(3), || {
            let current = client.status().unwrap().iscsi.metrics;
            current.logouts == 1 && current.active_connections == 0 && current.active_sessions == 0
        }),
        "session did not close after logout: {:?}",
        client.status().unwrap().iscsi
    );

    // The phone's HDP store holds the iSCSI writes and the UNMAP.
    let first_block: RemoteReadResult = client
        .call(ControlCommand::RemoteRead {
            lba: 1,
            block_count: 1,
        })
        .unwrap();
    assert_eq!(
        BASE64.decode(&first_block.data).unwrap(),
        pattern[..PHONE_BLOCK_BYTES]
    );
    let tail_blocks: RemoteReadResult = client
        .call(ControlCommand::RemoteRead {
            lba: 4,
            block_count: 3,
        })
        .unwrap();
    assert_eq!(
        BASE64.decode(&tail_blocks.data).unwrap(),
        pattern[3 * PHONE_BLOCK_BYTES..6 * PHONE_BLOCK_BYTES]
    );
    let unmapped: RemoteReadResult = client
        .call(ControlCommand::RemoteRead {
            lba: 2,
            block_count: 2,
        })
        .unwrap();
    assert_eq!(
        BASE64.decode(&unmapped.data).unwrap(),
        vec![0_u8; 2 * PHONE_BLOCK_BYTES]
    );

    let disabled: IscsiToggleResult = client
        .call(ControlCommand::SetIscsi { enabled: false })
        .unwrap();
    assert!(!disabled.enabled);
    let status = client.status().unwrap().iscsi;
    assert!(!status.enabled);
    assert!(!status.running);
    assert_eq!(status.listen_addr, None);
    assert_eq!(status.metrics, IscsiMetrics::default());
}

#[test]
fn iscsi_without_phone_reports_not_ready_and_recovers_after_connect() {
    let harness = ServiceHarness::start(
        "iscsi-disconnected",
        ServiceConfig {
            iscsi_enabled: true,
            ..iscsi_config()
        },
    );
    let mut client = harness.client();
    let status = client.status().unwrap().iscsi;
    assert!(status.enabled);
    assert!(status.running);
    assert_eq!(status.error, None);
    let addr: SocketAddr = status.listen_addr.expect("listen address").parse().unwrap();

    let mut initiator = connect_client(
        addr,
        TARGET,
        ClientOptions {
            immediate_data: false,
            ..ClientOptions::default()
        },
    );
    assert!(!initiator.immediate_data);

    let ua = initiator.scsi_no_data(&cdb_test_unit_ready());
    assert_eq!(ua.status, SCSI_STATUS_CHECK_CONDITION);
    assert_eq!(ua.sense, Some((0x06, 0x29, 0x00)));
    let not_ready = initiator.scsi_no_data(&cdb_test_unit_ready());
    assert_eq!(not_ready.status, SCSI_STATUS_CHECK_CONDITION);
    assert_eq!(not_ready.sense, Some((0x02, 0x04, 0x02)));
    let capacity = initiator.scsi_read(&cdb_read_capacity_10(), 8);
    assert_eq!(capacity.status, SCSI_STATUS_CHECK_CONDITION);
    assert_eq!(capacity.sense, Some((0x02, 0x04, 0x02)));
    assert!(capacity.data.is_empty());
    let write = initiator.scsi_raw_no_data(&cdb_write_10(0, 2, false), 8192, CMD_F | CMD_W);
    assert_eq!(write.status, SCSI_STATUS_CHECK_CONDITION);
    assert_eq!(write.sense, Some((0x02, 0x04, 0x02)));

    // Connecting the phone makes the medium available with a medium-changed UA.
    let phone = PhoneServer::start("iscsi-disconnected-phone");
    let server_id = pair_and_connect(&mut client, &phone);
    let changed = initiator.scsi_no_data(&cdb_test_unit_ready());
    assert_eq!(changed.status, SCSI_STATUS_CHECK_CONDITION);
    assert_eq!(changed.sense, Some((0x06, 0x28, 0x00)));
    let ready = initiator.scsi_no_data(&cdb_test_unit_ready());
    assert_eq!(ready.status, SCSI_STATUS_GOOD);
    let capacity = initiator.scsi_read(&cdb_read_capacity_10(), 8);
    assert_eq!(capacity.status, SCSI_STATUS_GOOD);

    // With ImmediateData=No, a 2-block write is one 8 KiB R2T.
    let data: Vec<u8> = (0..2 * PHONE_BLOCK_BYTES)
        .map(|index| ((index * 7 + 3) % 251) as u8)
        .collect();
    let write = initiator.scsi_write(&cdb_write_10(0, 2, false), 8192, &data);
    assert_eq!(write.status, SCSI_STATUS_GOOD);
    assert_eq!(write.r2ts.len(), 1);
    assert_eq!(write.r2ts[0].offset, 0);
    assert_eq!(write.r2ts[0].length, 8192);
    let read = initiator.scsi_read(&cdb_read_10(0, 2), 8192);
    assert_eq!(read.status, SCSI_STATUS_GOOD);
    assert_eq!(read.data, data);

    // Disconnecting the phone reports NOT READY without queuing a unit attention.
    let disconnected: DisconnectResult = client.call(ControlCommand::Disconnect).unwrap();
    assert!(disconnected.was_connected);
    let not_ready = initiator.scsi_no_data(&cdb_test_unit_ready());
    assert_eq!(not_ready.status, SCSI_STATUS_CHECK_CONDITION);
    assert_eq!(not_ready.sense, Some((0x02, 0x04, 0x02)));

    // Reconnecting the phone yields a medium-changed UA and restores I/O.
    let reconnected: ConnectResult = client
        .call(ControlCommand::Connect {
            server_id: server_id.clone(),
        })
        .unwrap();
    assert_eq!(reconnected.connection.session_state, "ACTIVE");
    let changed = initiator.scsi_no_data(&cdb_test_unit_ready());
    assert_eq!(changed.status, SCSI_STATUS_CHECK_CONDITION);
    assert_eq!(changed.sense, Some((0x06, 0x28, 0x00)));
    let ready = initiator.scsi_no_data(&cdb_test_unit_ready());
    assert_eq!(ready.status, SCSI_STATUS_GOOD);
    let read = initiator.scsi_read(&cdb_read_10(0, 2), 8192);
    assert_eq!(read.status, SCSI_STATUS_GOOD);
    assert_eq!(read.data, data);

    let logout = initiator.logout(LOGOUT_CLOSE_SESSION, false);
    assert_eq!(logout.bhs[2], LOGOUT_RESP_SUCCESS);
    assert!(wait_until(Duration::from_secs(3), || {
        let current = client.status().unwrap().iscsi.metrics;
        current.logouts == 1 && current.active_connections == 0
    }));
    let disabled: IscsiToggleResult = client
        .call(ControlCommand::SetIscsi { enabled: false })
        .unwrap();
    assert!(!disabled.enabled);
}

#[test]
fn iscsi_read_only_config_blocks_writes_and_unmap() {
    let phone = PhoneServer::start("iscsi-read-only-phone");
    let harness = ServiceHarness::start(
        "iscsi-read-only",
        ServiceConfig {
            iscsi_read_only: true,
            ..iscsi_config()
        },
    );
    let mut client = harness.client();
    let _server_id = pair_and_connect(&mut client, &phone);

    let enabled: IscsiToggleResult = client
        .call(ControlCommand::SetIscsi { enabled: true })
        .unwrap();
    assert!(enabled.enabled);
    let status = client.status().unwrap().iscsi;
    assert!(status.enabled);
    assert!(status.running);
    assert!(status.read_only);
    let addr: SocketAddr = status.listen_addr.expect("listen address").parse().unwrap();

    let mut initiator = connect_client(
        addr,
        TARGET,
        ClientOptions {
            immediate_data: false,
            ..ClientOptions::default()
        },
    );
    let ua = initiator.scsi_no_data(&cdb_test_unit_ready());
    assert_eq!(ua.status, SCSI_STATUS_CHECK_CONDITION);
    assert_eq!(ua.sense, Some((0x06, 0x29, 0x00)));
    let ready = initiator.scsi_no_data(&cdb_test_unit_ready());
    assert_eq!(ready.status, SCSI_STATUS_GOOD);

    // MODE SENSE(6) advertises the write-protect bit in the device-specific byte.
    let mode = initiator.scsi_read(&cdb_mode_sense_6(0x08, 0xFF), 0xFF);
    assert_eq!(mode.status, SCSI_STATUS_GOOD);
    assert!(mode.data.len() >= 3);
    assert_eq!(mode.data[2] & 0x80, 0x80);

    let write = initiator.scsi_raw_no_data(&cdb_write_10(0, 1, false), 4096, CMD_F | CMD_W);
    assert_eq!(write.status, SCSI_STATUS_CHECK_CONDITION);
    assert_eq!(write.sense, Some((0x07, 0x27, 0x00)));
    let unmap = initiator.scsi_raw_no_data(&cdb_unmap(0), 0, CMD_F | CMD_W);
    assert_eq!(unmap.status, SCSI_STATUS_CHECK_CONDITION);
    assert_eq!(unmap.sense, Some((0x07, 0x27, 0x00)));

    let metrics = client.status().unwrap().iscsi.metrics;
    assert_eq!(metrics.scsi_commands, 5);
    assert_eq!(metrics.commands_total, 5);
    assert_eq!(metrics.reads, 0);
    assert_eq!(metrics.writes, 1);
    assert_eq!(metrics.flushes, 0);
    assert_eq!(metrics.unmaps, 0);
    assert_eq!(metrics.bytes_read, 0);
    assert_eq!(metrics.bytes_written, 0);
    assert_eq!(metrics.protocol_errors, 0);
    assert_eq!(metrics.last_error, None);

    // The rejected write did not modify the phone's store.
    let untouched: RemoteReadResult = client
        .call(ControlCommand::RemoteRead {
            lba: 0,
            block_count: 1,
        })
        .unwrap();
    assert_eq!(
        BASE64.decode(&untouched.data).unwrap(),
        vec![0_u8; PHONE_BLOCK_BYTES]
    );

    let logout = initiator.logout(LOGOUT_CLOSE_SESSION, false);
    assert_eq!(logout.bhs[2], LOGOUT_RESP_SUCCESS);
    assert!(wait_until(Duration::from_secs(3), || {
        let current = client.status().unwrap().iscsi.metrics;
        current.logouts == 1 && current.active_connections == 0
    }));
    let disabled: IscsiToggleResult = client
        .call(ControlCommand::SetIscsi { enabled: false })
        .unwrap();
    assert!(!disabled.enabled);
    assert!(!client.status().unwrap().iscsi.running);
}
