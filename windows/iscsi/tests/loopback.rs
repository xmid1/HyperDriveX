//! Loopback integration tests: an in-house initiator harness drives
//! [`IscsiServer`] over real TCP sockets against a mock block backend.
//!
//! These tests exercise the complete on-the-wire behaviour (login, digests,
//! SCSI command/response flows, R2T writes, deferral, text, NOP, TMF, logout
//! and failure paths). They do not replace testing against Microsoft's
//! iSCSI Initiator on an elevated Windows machine.

#![allow(clippy::unwrap_used, clippy::too_many_arguments)]
#![allow(dead_code)]

use std::io::{ErrorKind, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpStream};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use hyperdrive_iscsi::pdu::*;
use hyperdrive_iscsi::text::{find_last, parse_text_pairs, TextPair};
use hyperdrive_iscsi::{
    BackendError, BlockBackend, Geometry, IscsiServer, ServerConfig, ServerError,
};

const BLOCK_SIZE: u32 = 4096;
const TARGET: &str = "iqn.2026-01.local.hyperdrive:disk0";
const INITIATOR: &str = "iqn.1991-05.com.microsoft:hyperdrive-test";
const ISID: [u8; 6] = [0x00, 0x02, 0x3D, 0x00, 0x00, 0x01];
const LOGIN_ITT: u32 = 0x100;
const TARGET_MRDSL: u32 = 65_536;
const CMD_WINDOW: u32 = 128;

// ---------------------------------------------------------------------------
// Mock backend
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Default)]
struct BackendLog {
    reads: Vec<(u64, u32)>,
    writes: Vec<(u64, u32, bool, usize)>,
    flushes: u32,
    unmaps: Vec<(u64, u32)>,
}

#[derive(Debug)]
struct BackendState {
    geometry: Geometry,
    data: Vec<u8>,
    log: BackendLog,
    fail: Option<BackendError>,
}

struct MockBackend {
    state: Mutex<BackendState>,
}

fn pattern_byte(index: usize) -> u8 {
    ((index % 251) ^ ((index / 251) & 0x1F)) as u8
}

impl MockBackend {
    fn new(total_blocks: u64) -> Arc<Self> {
        Arc::new(Self::with_geometry(Geometry {
            block_size: BLOCK_SIZE,
            total_blocks,
            read_only: false,
            trim_allowed: true,
            connected: true,
        }))
    }

    fn with_geometry(geometry: Geometry) -> Self {
        let len = usize::try_from(u64::from(geometry.block_size) * geometry.total_blocks)
            .unwrap_or_default();
        let mut data = vec![0_u8; len];
        for (index, byte) in data.iter_mut().enumerate() {
            *byte = pattern_byte(index);
        }
        Self {
            state: Mutex::new(BackendState {
                geometry,
                data,
                log: BackendLog::default(),
                fail: None,
            }),
        }
    }

    fn set_geometry(&self, geometry: Geometry) {
        self.state.lock().unwrap().geometry = geometry;
    }

    fn set_fail(&self, fail: Option<BackendError>) {
        self.state.lock().unwrap().fail = fail;
    }

    fn log(&self) -> BackendLog {
        self.state.lock().unwrap().log.clone()
    }

    fn data_range(&self, lba: u64, blocks: u32) -> Vec<u8> {
        let state = self.state.lock().unwrap();
        let size = state.geometry.block_size as usize;
        let start = lba as usize * size;
        let end = start + blocks as usize * size;
        state.data[start..end].to_vec()
    }

    fn block_range(&self, state: &BackendState, lba: u64, blocks: u32) -> Option<(usize, usize)> {
        let size = state.geometry.block_size as usize;
        let start = usize::try_from(lba).ok()?.checked_mul(size)?;
        let len = usize::try_from(blocks).ok()?.checked_mul(size)?;
        let end = start.checked_add(len)?;
        if end > state.data.len() {
            return None;
        }
        Some((start, end))
    }
}

impl BlockBackend for MockBackend {
    fn geometry(&self) -> Geometry {
        self.state.lock().unwrap().geometry
    }

    fn read(&self, lba: u64, blocks: u32, out: &mut [u8]) -> Result<(), BackendError> {
        let mut state = self.state.lock().unwrap();
        if let Some(error) = state.fail.take() {
            return Err(error);
        }
        if !state.geometry.connected {
            return Err(BackendError::NotConnected);
        }
        let Some((start, end)) = self.block_range(&state, lba, blocks) else {
            return Err(BackendError::OutOfRange);
        };
        if out.len() != end - start {
            return Err(BackendError::Internal);
        }
        state.log.reads.push((lba, blocks));
        out.copy_from_slice(&state.data[start..end]);
        Ok(())
    }

    fn write(&self, lba: u64, blocks: u32, data: &[u8], fua: bool) -> Result<(), BackendError> {
        let mut state = self.state.lock().unwrap();
        if let Some(error) = state.fail.take() {
            return Err(error);
        }
        if !state.geometry.connected {
            return Err(BackendError::NotConnected);
        }
        if state.geometry.read_only {
            return Err(BackendError::ReadOnly);
        }
        let Some((start, end)) = self.block_range(&state, lba, blocks) else {
            return Err(BackendError::OutOfRange);
        };
        if data.len() != end - start {
            return Err(BackendError::Internal);
        }
        state.log.writes.push((lba, blocks, fua, data.len()));
        state.data[start..end].copy_from_slice(data);
        Ok(())
    }

    fn flush(&self) -> Result<(), BackendError> {
        let mut state = self.state.lock().unwrap();
        if let Some(error) = state.fail.take() {
            return Err(error);
        }
        state.log.flushes += 1;
        Ok(())
    }

    fn unmap(&self, lba: u64, blocks: u32) -> Result<(), BackendError> {
        let mut state = self.state.lock().unwrap();
        if let Some(error) = state.fail.take() {
            return Err(error);
        }
        if !state.geometry.connected {
            return Err(BackendError::NotConnected);
        }
        if state.geometry.read_only {
            return Err(BackendError::ReadOnly);
        }
        if !state.geometry.trim_allowed {
            return Err(BackendError::TrimNotAllowed);
        }
        if self.block_range(&state, lba, blocks).is_none() {
            return Err(BackendError::OutOfRange);
        }
        state.log.unmaps.push((lba, blocks));
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// Server helpers
// ---------------------------------------------------------------------------

fn start_server(backend: Arc<dyn BlockBackend>) -> IscsiServer {
    let config = ServerConfig::default().with_bind_addr("127.0.0.1:0".parse().unwrap());
    IscsiServer::start(config, backend).unwrap()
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

fn wait_active_connections(server: &IscsiServer, expected: usize) {
    assert!(
        wait_until(Duration::from_secs(3), || {
            server.metrics().active_connections == expected
        }),
        "active_connections did not reach {expected}: {:?}",
        server.metrics()
    );
}

fn wait_logins(server: &IscsiServer, expected: u64) {
    assert!(
        wait_until(Duration::from_secs(3), || {
            server.metrics().logins == expected
        }),
        "logins did not reach {expected}: {:?}",
        server.metrics()
    );
}

// ---------------------------------------------------------------------------
// In-house initiator harness
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
struct ClientOptions {
    discovery: bool,
    header_digest: bool,
    data_digest: bool,
    immediate_data: bool,
    max_burst: u32,
    first_burst: u32,
    initiator_mrdsl: u32,
    cmd_sn: u32,
    two_stage: bool,
}

impl Default for ClientOptions {
    fn default() -> Self {
        Self {
            discovery: false,
            header_digest: false,
            data_digest: false,
            immediate_data: true,
            max_burst: 262_144,
            first_burst: 65_536,
            initiator_mrdsl: 8192,
            cmd_sn: 1,
            two_stage: false,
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

#[derive(Debug)]
struct TextReply {
    itt: u32,
    ttt: u32,
    stat_sn: u32,
    exp_cmd_sn: u32,
    max_cmd_sn: u32,
    byte1: u8,
    data: Vec<u8>,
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

fn security_text(target: &str, opts: &ClientOptions) -> String {
    let mut text = format!("InitiatorName={INITIATOR}\0");
    if !opts.discovery {
        text.push_str(&format!("TargetName={target}\0"));
    }
    text.push_str(&format!(
        "SessionType={}\0AuthMethod=None\0HeaderDigest={}\0DataDigest={}\0",
        if opts.discovery {
            "Discovery"
        } else {
            "Normal"
        },
        if opts.header_digest { "CRC32C" } else { "None" },
        if opts.data_digest { "CRC32C" } else { "None" },
    ));
    text
}

fn operational_text(opts: &ClientOptions) -> String {
    format!(
        "MaxRecvDataSegmentLength={}\0MaxBurstLength={}\0FirstBurstLength={}\0\
         ImmediateData={}\0InitialR2T=Yes\0MaxOutstandingR2T=1\0DataPDUInOrder=Yes\0\
         DataSequenceInOrder=Yes\0DefaultTime2Wait=2\0DefaultTime2Retain=20\0\
         ErrorRecoveryLevel=0\0MaxConnections=1\0TaskReporting=RFC3720\0\
         iSCSIProtocolLevel=1\0",
        opts.initiator_mrdsl,
        opts.max_burst,
        opts.first_burst,
        if opts.immediate_data { "Yes" } else { "No" },
    )
}

fn read_login_response(stream: &mut TcpStream) -> Pdu {
    let reply = read_pdu(stream, false, false, 1024 * 1024).unwrap();
    assert_eq!(reply.opcode(), OP_LOGIN_RESPONSE);
    reply
}

fn assert_login_status_success(reply: &Pdu) {
    assert_eq!(reply.bhs[36], 0, "login status class");
    assert_eq!(reply.bhs[37], 0, "login status detail");
    assert_eq!(reply.bhs[1] & FLAG_TRANSIT, FLAG_TRANSIT);
}

fn raw_login(
    addr: SocketAddr,
    itt: u32,
    tsih: u16,
    version_max: u8,
    version_min: u8,
    csg: u8,
    nsg: u8,
    transit: bool,
    cmd_sn: u32,
    text: &str,
) -> (TcpStream, Pdu) {
    let mut stream = TcpStream::connect(addr).unwrap();
    stream.set_nodelay(true).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let request = login_request(
        itt,
        ISID,
        tsih,
        0,
        cmd_sn,
        0,
        version_max,
        version_min,
        csg,
        nsg,
        transit,
        false,
        text.as_bytes(),
    );
    stream.write_all(&request.encode(false, false)).unwrap();
    let reply = read_login_response(&mut stream);
    (stream, reply)
}

/// Asserts that the server closed the TCP connection (EOF or reset).
fn assert_stream_closed(stream: &mut TcpStream) {
    let mut buffer = [0_u8; 256];
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        match stream.read(&mut buffer) {
            Ok(0) => return,
            Ok(count) => panic!("expected closed connection, received {count} bytes"),
            Err(error)
                if matches!(
                    error.kind(),
                    ErrorKind::ConnectionReset
                        | ErrorKind::ConnectionAborted
                        | ErrorKind::BrokenPipe
                ) =>
            {
                return;
            }
            Err(error) if error.kind() == ErrorKind::Interrupted => {}
            Err(error) if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
                panic!("timed out waiting for the server to close the connection");
            }
            Err(error) => panic!("unexpected error waiting for close: {error:?}"),
        }
        assert!(
            Instant::now() < deadline,
            "connection close deadline elapsed"
        );
    }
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

    let mut all_pairs: Vec<TextPair> = Vec::new();
    let mut login_stat_sn;

    if opts.two_stage {
        let security = security_text(target, &opts);
        let first = login_request(
            LOGIN_ITT,
            ISID,
            0,
            0,
            opts.cmd_sn,
            0,
            0,
            0,
            STAGE_SECURITY,
            STAGE_OPERATIONAL,
            true,
            false,
            security.as_bytes(),
        );
        stream.write_all(&first.encode(false, false)).unwrap();
        let first_reply = read_login_response(&mut stream);
        assert_login_status_success(&first_reply);
        assert_eq!(first_reply.bhs[1], FLAG_TRANSIT | STAGE_OPERATIONAL);
        assert_eq!(get_u16(&first_reply.bhs, 14), 0);
        assert_eq!(get_u32(&first_reply.bhs, 24), 0);
        all_pairs.extend(parse_text_pairs(&first_reply.data, true).unwrap());
        login_stat_sn = 1;

        let operational = operational_text(&opts);
        let second = login_request(
            LOGIN_ITT,
            ISID,
            0,
            0,
            opts.cmd_sn,
            login_stat_sn,
            0,
            0,
            STAGE_OPERATIONAL,
            STAGE_FULL_FEATURE,
            true,
            false,
            operational.as_bytes(),
        );
        stream.write_all(&second.encode(false, false)).unwrap();
        let second_reply = read_login_response(&mut stream);
        assert_login_status_success(&second_reply);
        assert_eq!(
            second_reply.bhs[1],
            FLAG_TRANSIT | (STAGE_OPERATIONAL << 2) | STAGE_FULL_FEATURE
        );
        assert_eq!(get_u32(&second_reply.bhs, 24), 1);
        login_stat_sn = 2;
        all_pairs.extend(parse_text_pairs(&second_reply.data, true).unwrap());
        assert_eq!(get_u16(&second_reply.bhs, 14), 1);
        assert_eq!(get_u32(&second_reply.bhs, 28), opts.cmd_sn);
        assert_eq!(
            get_u32(&second_reply.bhs, 32),
            opts.cmd_sn.wrapping_add(CMD_WINDOW - 1)
        );
    } else {
        let text = format!(
            "{}{}",
            security_text(target, &opts),
            operational_text(&opts)
        );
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
        let reply = read_login_response(&mut stream);
        assert_login_status_success(&reply);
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
        login_stat_sn = 1;
        all_pairs.extend(parse_text_pairs(&reply.data, true).unwrap());
    }

    let value = |key: &str| find_last(&all_pairs, key).map(str::to_owned);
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
        next_itt: 0x1000,
        exp_stat_sn: login_stat_sn,
    }
}

impl TestClient {
    fn send(&mut self, pdu: &Pdu) {
        let bytes = pdu.encode(self.header_digest, self.data_digest);
        self.stream.write_all(&bytes).unwrap();
        self.stream.flush().unwrap();
    }

    fn send_bytes(&mut self, bytes: &[u8]) {
        self.stream.write_all(bytes).unwrap();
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

    fn expect_silence(&mut self) {
        let previous = self.stream.read_timeout().unwrap();
        self.stream
            .set_read_timeout(Some(Duration::from_millis(200)))
            .unwrap();
        let mut byte = [0_u8; 1];
        let outcome = self.stream.peek(&mut byte);
        self.stream.set_read_timeout(previous).unwrap();
        match outcome {
            Err(error) if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {}
            Err(error) => panic!("expected silence, got I/O error {error:?}"),
            Ok(count) => panic!("expected silence, but {count} bytes were available"),
        }
    }

    fn expect_closed(&mut self) {
        let previous = self.stream.read_timeout().unwrap();
        self.stream
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let mut first_byte = None;
        loop {
            let mut buffer = [0_u8; 256];
            match self.stream.read(&mut buffer) {
                Ok(0) => break,
                Ok(count) => {
                    first_byte = Some((count, buffer[..count].to_vec()));
                    break;
                }
                Err(error)
                    if matches!(
                        error.kind(),
                        ErrorKind::ConnectionReset
                            | ErrorKind::ConnectionAborted
                            | ErrorKind::BrokenPipe
                    ) =>
                {
                    break;
                }
                Err(error) if error.kind() == ErrorKind::Interrupted => {}
                Err(error) => panic!("expected connection close, got {error:?}"),
            }
        }
        self.stream.set_read_timeout(previous).unwrap();
        if let Some((count, bytes)) = first_byte {
            panic!("expected connection close, received {count} bytes: {bytes:02x?}");
        }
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
        self.scsi_no_data_flags(cdb, 0, CMD_F)
    }

    fn scsi_no_data_flags(&mut self, cdb: &[u8; 16], edtl: u32, byte1: u8) -> ScsiDone {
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

    fn nop_ping(&mut self, data: &[u8], immediate: bool) -> Pdu {
        let itt = self.alloc_itt();
        let cmd_sn = if immediate {
            self.cmd_sn
        } else {
            self.take_cmd_sn()
        };
        let pdu = nop_out(
            itt,
            RESERVED_TAG,
            cmd_sn,
            self.exp_stat_sn,
            0,
            immediate,
            data,
        );
        self.send(&pdu);
        let reply = self.read_pdu();
        assert_eq!(reply.opcode(), OP_NOP_IN);
        assert_eq!(get_u32(&reply.bhs, 16), itt);
        assert_eq!(get_u32(&reply.bhs, 20), RESERVED_TAG);
        assert_eq!(get_u64(&reply.bhs, 8), 0);
        assert_eq!(
            reply.bhs[0] & BHS_IMMEDIATE,
            0,
            "NOP-In must not be immediate"
        );
        reply
    }

    fn send_text_raw(
        &mut self,
        itt: u32,
        ttt: u32,
        final_flag: bool,
        continue_flag: bool,
        immediate: bool,
        data: &[u8],
    ) -> u32 {
        let cmd_sn = if immediate {
            self.cmd_sn
        } else {
            self.take_cmd_sn()
        };
        let pdu = text_request(
            itt,
            ttt,
            cmd_sn,
            self.exp_stat_sn,
            0,
            final_flag,
            continue_flag,
            immediate,
            data,
        );
        self.send(&pdu);
        cmd_sn
    }

    fn read_text_reply(&mut self) -> TextReply {
        let pdu = self.read_pdu();
        assert_eq!(pdu.opcode(), OP_TEXT_RESPONSE);
        TextReply {
            itt: get_u32(&pdu.bhs, 16),
            ttt: get_u32(&pdu.bhs, 20),
            stat_sn: get_u32(&pdu.bhs, 24),
            exp_cmd_sn: get_u32(&pdu.bhs, 28),
            max_cmd_sn: get_u32(&pdu.bhs, 32),
            byte1: pdu.bhs[1],
            data: pdu.data,
        }
    }

    fn text_request_pairs(&mut self, data: &[u8]) -> Vec<TextPair> {
        let itt = self.alloc_itt();
        self.send_text_raw(itt, RESERVED_TAG, true, false, false, data);
        let mut body = Vec::new();
        loop {
            let reply = self.read_text_reply();
            assert_eq!(reply.itt, itt);
            assert_eq!(
                reply.byte1 & !(FLAG_FINAL | FLAG_CONTINUE),
                0,
                "reserved Text Response flag bits"
            );
            body.extend_from_slice(&reply.data);
            if reply.byte1 & FLAG_FINAL != 0 {
                assert_eq!(reply.ttt, RESERVED_TAG);
                assert_eq!(reply.byte1 & FLAG_CONTINUE, 0);
                break;
            }
            assert_ne!(reply.ttt, RESERVED_TAG);
            assert_eq!(reply.byte1 & FLAG_CONTINUE, 0);
            assert!(reply.data.len() <= self.mrdsl as usize);
            let ttt = reply.ttt;
            self.send_text_raw(itt, ttt, true, false, true, &[]);
        }
        parse_text_pairs(&body, true).unwrap()
    }

    fn tmf(
        &mut self,
        function: u8,
        referenced_task_tag: u32,
        ref_cmd_sn: u32,
        lun: u64,
        immediate: bool,
    ) -> Pdu {
        let itt = self.alloc_itt();
        let cmd_sn = if immediate {
            self.cmd_sn
        } else {
            self.take_cmd_sn()
        };
        let pdu = tmf_request(
            itt,
            function,
            referenced_task_tag,
            cmd_sn,
            self.exp_stat_sn,
            ref_cmd_sn,
            lun,
            immediate,
        );
        self.send(&pdu);
        let reply = self.read_pdu();
        assert_eq!(reply.opcode(), OP_TMF_RESPONSE);
        assert_eq!(get_u32(&reply.bhs, 16), itt);
        reply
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

    fn send_expect_reject(&mut self, pdu: &Pdu, reason: u8) -> Pdu {
        self.send(pdu);
        let reply = self.read_pdu();
        assert_eq!(
            reply.opcode(),
            OP_REJECT,
            "expected Reject, got opcode 0x{:02x}",
            reply.opcode()
        );
        assert_eq!(reply.bhs[1] & 0x80, 0x80, "Reject F bit");
        assert_eq!(reply.bhs[2], reason, "Reject reason");
        assert_eq!(get_u32(&reply.bhs, 16), RESERVED_TAG);
        assert_eq!(reply.data.len(), 48);
        let mut expected_bhs = pdu.bhs;
        set_u24(&mut expected_bhs, 5, pdu.data.len());
        assert_eq!(reply.data.as_slice(), &expected_bhs[..]);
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

fn cdb_inquiry_vpd(page: u8, allocation: u8) -> [u8; 16] {
    let mut cdb = [0_u8; 16];
    cdb[0] = 0x12;
    cdb[1] = 0x01;
    cdb[2] = page;
    cdb[4] = allocation;
    cdb
}

fn cdb_request_sense(allocation: u8) -> [u8; 16] {
    let mut cdb = [0_u8; 16];
    cdb[0] = 0x03;
    cdb[4] = allocation;
    cdb
}

fn cdb_report_luns(allocation: u32) -> [u8; 16] {
    let mut cdb = [0_u8; 16];
    cdb[0] = 0xA0;
    cdb[6..10].copy_from_slice(&allocation.to_be_bytes());
    cdb
}

fn cdb_read_capacity_10() -> [u8; 16] {
    let mut cdb = [0_u8; 16];
    cdb[0] = 0x25;
    cdb
}

fn cdb_read_capacity_16(allocation: u32) -> [u8; 16] {
    let mut cdb = [0_u8; 16];
    cdb[0] = 0x9E;
    cdb[1] = 0x10;
    cdb[10..14].copy_from_slice(&allocation.to_be_bytes());
    cdb
}

fn cdb_mode_sense_6(page: u8, allocation: u8) -> [u8; 16] {
    let mut cdb = [0_u8; 16];
    cdb[0] = 0x1A;
    cdb[2] = page;
    cdb[4] = allocation;
    cdb
}

fn cdb_mode_sense_10(page: u8, allocation: u16) -> [u8; 16] {
    let mut cdb = [0_u8; 16];
    cdb[0] = 0x5A;
    cdb[2] = page;
    cdb[7..9].copy_from_slice(&allocation.to_be_bytes());
    cdb
}

fn cdb_read_10(lba: u32, blocks: u16) -> [u8; 16] {
    let mut cdb = [0_u8; 16];
    cdb[0] = 0x28;
    cdb[2..6].copy_from_slice(&lba.to_be_bytes());
    cdb[7..9].copy_from_slice(&blocks.to_be_bytes());
    cdb
}

fn cdb_read_16(lba: u64, blocks: u32) -> [u8; 16] {
    let mut cdb = [0_u8; 16];
    cdb[0] = 0x88;
    cdb[2..10].copy_from_slice(&lba.to_be_bytes());
    cdb[10..14].copy_from_slice(&blocks.to_be_bytes());
    cdb
}

fn cdb_read_6(lba: u32, blocks: u8) -> [u8; 16] {
    let mut cdb = [0_u8; 16];
    cdb[0] = 0x08;
    cdb[1] = ((lba >> 16) & 0x1F) as u8;
    cdb[2] = (lba >> 8) as u8;
    cdb[3] = lba as u8;
    cdb[4] = blocks;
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

fn cdb_write_16(lba: u64, blocks: u32, fua: bool) -> [u8; 16] {
    let mut cdb = [0_u8; 16];
    cdb[0] = 0x8A;
    cdb[1] = if fua { 0x08 } else { 0 };
    cdb[2..10].copy_from_slice(&lba.to_be_bytes());
    cdb[10..14].copy_from_slice(&blocks.to_be_bytes());
    cdb
}

fn cdb_sync_cache_10() -> [u8; 16] {
    let mut cdb = [0_u8; 16];
    cdb[0] = 0x35;
    cdb
}

fn cdb_sync_cache_16() -> [u8; 16] {
    let mut cdb = [0_u8; 16];
    cdb[0] = 0x91;
    cdb
}

fn cdb_unmap(param_len: u16) -> [u8; 16] {
    let mut cdb = [0_u8; 16];
    cdb[0] = 0x42;
    cdb[7..9].copy_from_slice(&param_len.to_be_bytes());
    cdb
}

fn cdb_write_same_10(flags: u8, lba: u32, blocks: u16) -> [u8; 16] {
    let mut cdb = [0_u8; 16];
    cdb[0] = 0x41;
    cdb[1] = flags;
    cdb[2..6].copy_from_slice(&lba.to_be_bytes());
    cdb[7..9].copy_from_slice(&blocks.to_be_bytes());
    cdb
}

fn cdb_write_same_16(flags: u8, lba: u64, blocks: u32) -> [u8; 16] {
    let mut cdb = [0_u8; 16];
    cdb[0] = 0x93;
    cdb[1] = flags;
    cdb[2..10].copy_from_slice(&lba.to_be_bytes());
    cdb[10..14].copy_from_slice(&blocks.to_be_bytes());
    cdb
}

fn cdb_verify_10(flags: u8, lba: u32, blocks: u16) -> [u8; 16] {
    let mut cdb = [0_u8; 16];
    cdb[0] = 0x2F;
    cdb[1] = flags;
    cdb[2..6].copy_from_slice(&lba.to_be_bytes());
    cdb[7..9].copy_from_slice(&blocks.to_be_bytes());
    cdb
}

fn cdb_mode_select_10(param_len: u16) -> [u8; 16] {
    let mut cdb = [0_u8; 16];
    cdb[0] = 0x55;
    cdb[7..9].copy_from_slice(&param_len.to_be_bytes());
    cdb
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[test]
fn config_validation_and_bind_errors() {
    let backend: Arc<dyn BlockBackend> = MockBackend::new(16);

    let non_loopback = ServerConfig::default().with_bind_addr("0.0.0.0:3260".parse().unwrap());
    match IscsiServer::start(non_loopback, Arc::clone(&backend)) {
        Err(ServerError::InvalidConfig(message)) => {
            assert!(message.contains("loopback"), "message: {message}");
        }
        other => panic!("expected InvalidConfig, got {other:?}"),
    }

    let zero_connections = ServerConfig::default()
        .with_bind_addr("127.0.0.1:0".parse().unwrap())
        .with_max_connections(0);
    match IscsiServer::start(zero_connections, Arc::clone(&backend)) {
        Err(ServerError::InvalidConfig(message)) => {
            assert!(message.contains("max_connections"), "message: {message}");
        }
        other => panic!("expected InvalidConfig, got {other:?}"),
    }

    let long_name = format!("iqn.{}", "a".repeat(220));
    for bad_name in [
        "not-an-iqn:disk",
        "iqn.",
        "iqn.bad name",
        long_name.as_str(),
    ] {
        let config = ServerConfig::default().with_bind_addr("127.0.0.1:0".parse().unwrap());
        let mut config = config;
        config.target_name = bad_name.to_owned();
        match IscsiServer::start(config, Arc::clone(&backend)) {
            Err(ServerError::InvalidConfig(message)) => {
                assert!(message.contains("target name"), "message: {message}");
            }
            other => panic!("expected InvalidConfig for {bad_name:?}, got {other:?}"),
        }
    }

    // Minimal valid IQN of exactly 5 characters.
    let minimal = ServerConfig {
        bind_addr: "127.0.0.1:0".parse().unwrap(),
        target_name: "iqn.x".to_owned(),
        max_connections: 1,
    };
    let server = IscsiServer::start(minimal, Arc::clone(&backend)).unwrap();
    assert_ne!(server.local_addr().port(), 0);
    assert!(server.local_addr().ip().is_loopback());
    let debug = format!("{server:?}");
    assert!(debug.contains("IscsiServer"), "debug: {debug}");
    let zero_metrics = server.metrics();
    assert_eq!(zero_metrics.active_connections, 0);
    assert_eq!(zero_metrics.commands_total, 0);

    // Binding the same loopback address twice must fail with ServerError::Bind.
    let conflict_config = ServerConfig::default().with_bind_addr(server.local_addr());
    match IscsiServer::start(conflict_config, Arc::clone(&backend)) {
        Err(ServerError::Bind { addr, source }) => {
            assert_eq!(addr, server.local_addr());
            let error = ServerError::Bind { addr, source };
            let message = error.to_string();
            assert!(message.contains("failed to bind"), "message: {message}");
            assert!(std::error::Error::source(&error).is_some());
        }
        other => panic!("expected Bind error, got {other:?}"),
    }

    let invalid = ServerError::InvalidConfig("bad".to_owned());
    assert!(invalid.to_string().contains("bad"));
    assert!(std::error::Error::source(&invalid).is_none());
    server.shutdown();
    server.shutdown();
}

#[test]
fn discovery_send_targets_metrics_and_logout() {
    let backend = MockBackend::new(64);
    let server = start_server(backend);
    let addr = server.local_addr();

    // --- Discovery session ---
    let mut discovery = connect_client(
        addr,
        TARGET,
        ClientOptions {
            discovery: true,
            ..ClientOptions::default()
        },
    );
    wait_logins(&server, 1);
    let metrics = server.metrics();
    assert_eq!(metrics.logins, 1);
    assert_eq!(metrics.active_sessions, 1);
    assert_eq!(metrics.discovery_sessions, 1);
    assert_eq!(metrics.normal_sessions, 0);
    assert_eq!(metrics.active_connections, 1);

    let pairs = discovery.text_request_pairs(b"SendTargets=All\0");
    assert_eq!(
        find_last(&pairs, "TargetName"),
        Some(TARGET),
        "pairs: {pairs:?}"
    );
    assert_eq!(
        find_last(&pairs, "TargetAddress").map(str::to_owned),
        Some(format!("127.0.0.1:{},1", addr.port()))
    );

    // SCSI commands are rejected in discovery sessions after CmdSN handling.
    let command_itt = discovery.alloc_itt();
    let command_sn = discovery.take_cmd_sn();
    let scsi = scsi_command(
        command_itt,
        0,
        0,
        command_sn,
        discovery.exp_stat_sn,
        &cdb_test_unit_ready(),
        CMD_F,
        false,
        &[],
    );
    let reply = discovery.send_expect_reject(&scsi, REJECT_COMMAND_NOT_SUPPORTED);
    assert_eq!(get_u32(&reply.bhs, 28), command_sn + 1);

    let metrics = server.metrics();
    assert_eq!(metrics.commands_total, 2, "1 text request + 1 SCSI command");
    assert_eq!(metrics.scsi_commands, 0);
    assert_eq!(metrics.protocol_errors, 1);
    assert!(
        metrics
            .last_error
            .as_deref()
            .is_some_and(|message| message.contains("reject 0x05")),
        "last_error: {:?}",
        metrics.last_error
    );
    assert!(metrics.last_error_unix_ms.is_some());

    let logout = discovery.logout(0, false);
    assert_eq!(logout.bhs[2], 0, "logout response code");
    assert_eq!(get_u16(&logout.bhs, 40), 0);
    assert_eq!(get_u16(&logout.bhs, 42), 0);
    discovery.expect_closed();

    wait_active_connections(&server, 0);
    let metrics = server.metrics();
    assert_eq!(metrics.logins, 1);
    assert_eq!(metrics.logouts, 1);
    assert_eq!(metrics.active_sessions, 0);
    assert_eq!(metrics.discovery_sessions, 0);
    assert_eq!(metrics.normal_sessions, 0);
    assert_eq!(metrics.commands_total, 3);

    // --- Normal session: SendTargets semantics ---
    let mut normal = connect_client(addr, TARGET, ClientOptions::default());
    wait_logins(&server, 2);
    let pairs = normal.text_request_pairs(b"SendTargets=All\0");
    assert_eq!(
        pairs,
        vec![TextPair {
            key: "SendTargets".to_owned(),
            value: "Reject".to_owned()
        }]
    );

    let pairs = normal.text_request_pairs(b"SendTargets=\0");
    assert_eq!(find_last(&pairs, "TargetName"), Some(TARGET));
    assert_eq!(
        find_last(&pairs, "TargetAddress").map(str::to_owned),
        Some(format!("127.0.0.1:{},1", addr.port()))
    );

    let upper = TARGET.to_ascii_uppercase();
    let pairs = normal.text_request_pairs(format!("SendTargets={upper}\0").as_bytes());
    assert_eq!(find_last(&pairs, "TargetName"), Some(TARGET));
    assert_eq!(find_last(&pairs, "SendTargets"), None);

    let pairs = normal.text_request_pairs(b"SendTargets=iqn.other:target\0");
    assert!(pairs.is_empty(), "non-matching SendTargets: {pairs:?}");

    let pairs = normal.text_request_pairs(b"SomeKey=value\0");
    assert_eq!(
        pairs,
        vec![TextPair {
            key: "SomeKey".to_owned(),
            value: "NotUnderstood".to_owned()
        }]
    );

    let metrics = server.metrics();
    assert_eq!(metrics.logins, 2);
    assert_eq!(metrics.normal_sessions, 1);
    assert_eq!(metrics.active_sessions, 1);

    drop(normal);
    wait_active_connections(&server, 0);
    assert_eq!(server.metrics().active_sessions, 0);
    assert_eq!(
        server.metrics().logouts,
        1,
        "dropping a socket is not a logout"
    );
}

#[test]
fn two_stage_login_identity_capacity_and_ua() {
    let backend = MockBackend::new(64);
    let server = start_server(backend);
    let addr = server.local_addr();
    let mut client = connect_client(
        addr,
        TARGET,
        ClientOptions {
            two_stage: true,
            ..ClientOptions::default()
        },
    );
    // INQUIRY standard data.
    wait_logins(&server, 1);
    assert_eq!(server.metrics().logins, 1);
    let inquiry = client.scsi_read(&cdb_inquiry(36), 36);
    assert_eq!(inquiry.status, 0);
    assert_eq!(inquiry.data.len(), 36);
    assert_eq!(&inquiry.data[8..16], b"HYPERDRV");
    assert_eq!(&inquiry.data[16..32], b"X Mobile Disk   ");
    assert_eq!(&inquiry.data[32..36], b"0100");
    assert_eq!(inquiry.data_in_pdus.len(), 1);
    let pdu = &inquiry.data_in_pdus[0];
    assert_eq!(pdu.data_sn, 0);
    assert_eq!(pdu.buffer_offset, 0);
    assert_eq!(
        pdu.byte1 & (DATA_IN_F | DATA_IN_STATUS),
        DATA_IN_F | DATA_IN_STATUS
    );
    assert_eq!(pdu.residual_flags, 0);
    assert_eq!(pdu.stat_sn, 2);
    assert_eq!(pdu.exp_cmd_sn, 2);
    assert_eq!(pdu.max_cmd_sn, 129);

    // Power-on unit attention on the first non-exempt command.
    let tur = client.scsi_no_data(&cdb_test_unit_ready());
    assert_eq!(tur.status, SCSI_STATUS_CHECK_CONDITION);
    assert_eq!(tur.sense, Some((0x06, 0x29, 0x00)));
    assert_eq!(tur.stat_sn, 3);
    assert_eq!(tur.exp_cmd_sn, 3);
    assert_eq!(tur.exp_data_sn, 0);

    let sense = client.scsi_read(&cdb_request_sense(18), 18);
    assert_eq!(sense.status, 0);
    assert_eq!(sense.data.len(), 18);
    assert_eq!(sense.data[0], 0x70);
    assert_eq!(sense.data[2], 0x06);
    assert_eq!(sense.data[7], 0x0A);
    assert_eq!(sense.data[12], 0x29);
    assert_eq!(sense.data[13], 0x00);
    assert_eq!(sense.residual_flags, 0);

    // REQUEST SENSE clears the stored sense.
    let cleared = client.scsi_read(&cdb_request_sense(18), 18);
    assert_eq!(cleared.status, 0);
    assert_eq!(cleared.data[2], 0);
    assert_eq!(cleared.data[12], 0);

    let tur = client.scsi_no_data(&cdb_test_unit_ready());
    assert_eq!(tur.status, 0);
    assert!(tur.sense.is_none());
    assert_eq!(tur.stat_sn, 6);
    assert_eq!(tur.residual_flags, 0);

    // REPORT LUNS.
    let luns = client.scsi_read(&cdb_report_luns(16), 16);
    assert_eq!(luns.status, 0);
    assert_eq!(luns.data.len(), 16);
    assert_eq!(&luns.data[0..4], &8_u32.to_be_bytes());
    assert_eq!(&luns.data[8..16], &[0_u8; 8]);

    // READ CAPACITY(10) with EDTL larger than the 8-byte payload.
    let cap10 = client.scsi_read(&cdb_read_capacity_10(), 16);
    assert_eq!(cap10.status, 0);
    assert_eq!(cap10.data.len(), 8);
    assert_eq!(&cap10.data[0..4], &63_u32.to_be_bytes());
    assert_eq!(&cap10.data[4..8], &BLOCK_SIZE.to_be_bytes());
    assert_eq!(cap10.residual_flags, DATA_IN_UNDERFLOW);
    assert_eq!(cap10.residual_count, 8);
    assert_eq!(cap10.data_in_pdus.last().unwrap().residual_count, 8);

    let cap16 = client.scsi_read(&cdb_read_capacity_16(32), 32);
    assert_eq!(cap16.status, 0);
    assert_eq!(cap16.data.len(), 32);
    assert_eq!(&cap16.data[0..8], &63_u64.to_be_bytes());
    assert_eq!(&cap16.data[8..12], &BLOCK_SIZE.to_be_bytes());
    assert_eq!(cap16.residual_flags, 0);

    // MODE SENSE(6)/(10) page 0x08: write-through (WCE=0), DPOFUA, not WP.
    let ms6 = client.scsi_read(&cdb_mode_sense_6(0x08, 24), 24);
    assert_eq!(ms6.status, 0);
    assert_eq!(ms6.data.len(), 24);
    assert_eq!(ms6.data[0], 23);
    assert_eq!(ms6.data[1] & 0x80, 0);
    assert_eq!(ms6.data[2] & 0x10, 0x10);
    assert_eq!(ms6.data[2] & 0x80, 0);
    assert_eq!(ms6.data[4], 0x08);
    assert_eq!(ms6.data[5], 0x12);
    assert_eq!(ms6.data[6] & 0x01, 0, "WCE must be disabled");

    let ms10 = client.scsi_read(&cdb_mode_sense_10(0x08, 64), 64);
    assert_eq!(ms10.status, 0);
    assert_eq!(ms10.data.len(), 28);
    assert_eq!(
        usize::from(u16::from_be_bytes([ms10.data[0], ms10.data[1]])),
        ms10.data.len() - 2
    );
    assert_eq!(ms10.data[3] & 0x10, 0x10);
    assert_eq!(ms10.data[8], 0x08);
    assert_eq!(ms10.residual_flags, DATA_IN_UNDERFLOW);
    assert_eq!(ms10.residual_count, 36);

    // Overflow residual: EDTL smaller than the inquiry payload.
    let truncated = client.scsi_read(&cdb_inquiry(36), 16);
    assert_eq!(truncated.status, 0);
    assert_eq!(truncated.data.len(), 16);
    assert_eq!(truncated.residual_flags, DATA_IN_OVERFLOW);
    assert_eq!(truncated.residual_count, 20);

    // VPD pages.
    let vpd80 = client.scsi_read(&cdb_inquiry_vpd(0x80, 64), 64);
    assert_eq!(vpd80.status, 0);
    assert_eq!(&vpd80.data[4..], b"HYPERDRV-ISCSI-0001");
    let bad_vpd = client.scsi_read(&cdb_inquiry_vpd(0x99, 64), 64);
    assert_eq!(bad_vpd.status, SCSI_STATUS_CHECK_CONDITION);
    assert_eq!(bad_vpd.sense, Some((0x05, 0x24, 0x00)));

    let metrics = server.metrics();
    assert_eq!(metrics.scsi_commands, 13);
    assert_eq!(metrics.commands_total, 13);
    assert_eq!(metrics.reads, 0);
    assert_eq!(metrics.bytes_read, 0);
    assert_eq!(metrics.protocol_errors, 0);
    assert!(metrics.last_error.is_none());

    let logout = client.logout(0, false);
    assert_eq!(logout.bhs[2], 0);
    client.expect_closed();
    wait_active_connections(&server, 0);
    assert_eq!(server.metrics().logouts, 1);
}

#[test]
fn read_fragmentation_and_residuals() {
    let backend = MockBackend::new(128);
    let server = start_server(Arc::clone(&backend) as Arc<dyn BlockBackend>);
    let addr = server.local_addr();
    let mut client = connect_client(
        addr,
        TARGET,
        ClientOptions {
            initiator_mrdsl: 4096,
            max_burst: 8192,
            first_burst: 4096,
            immediate_data: false,
            ..ClientOptions::default()
        },
    );
    assert_eq!(client.max_burst, 8192);
    assert_eq!(client.first_burst, 4096);
    assert!(!client.immediate_data);

    // Consume the power-on unit attention so the READ commands execute.
    let ua = client.scsi_no_data(&cdb_test_unit_ready());
    assert_eq!(ua.status, SCSI_STATUS_CHECK_CONDITION);
    assert_eq!(ua.sense, Some((0x06, 0x29, 0x00)));
    assert_eq!(ua.stat_sn, 1);

    // 8 blocks = 32768 bytes. MaxBurstLength 8192 with initiator MRDSL 4096
    // yields 4 sequences of 2 PDUs each.
    let done = client.scsi_read(&cdb_read_10(0, 8), 32_768);
    assert_eq!(done.status, 0);
    assert_eq!(done.data.len(), 32_768);
    assert_eq!(done.data, backend.data_range(0, 8));
    assert_eq!(done.data_in_pdus.len(), 8);
    for (index, info) in done.data_in_pdus.iter().enumerate() {
        assert_eq!(info.ttt, RESERVED_TAG);
        assert_eq!(info.data_sn, index as u32);
        assert_eq!(info.buffer_offset, (index * 4096) as u32);
        assert_eq!(info.data_len, 4096);
        assert_eq!(info.exp_cmd_sn, 3);
        assert_eq!(info.max_cmd_sn, 130);
        assert_eq!(info.residual_flags, 0);
        assert_eq!(info.residual_count, 0);
        let expected_f = index % 2 == 1;
        assert_eq!(
            info.byte1 & DATA_IN_F != 0,
            expected_f,
            "F bit on Data-In PDU {index}"
        );
        if index < 7 {
            assert_eq!(info.stat_sn, 0);
            assert_eq!(info.status, 0);
            assert_eq!(info.byte1 & DATA_IN_STATUS, 0);
        } else {
            assert_eq!(info.stat_sn, 2);
            assert_eq!(info.status, 0);
            assert_eq!(info.byte1 & DATA_IN_STATUS, DATA_IN_STATUS);
            assert_eq!(info.byte1 & !(DATA_IN_F | DATA_IN_STATUS), 0);
        }
    }
    assert_eq!(done.stat_sn, 2);
    assert_eq!(done.exp_cmd_sn, 3);
    assert_eq!(done.max_cmd_sn, 130);

    // READ(10) underflow: EDTL 8192, one block returned.
    let under = client.scsi_read(&cdb_read_10(4, 1), 8192);
    assert_eq!(under.status, 0);
    assert_eq!(under.data, backend.data_range(4, 1));
    assert_eq!(under.data_in_pdus.len(), 1);
    assert_eq!(under.residual_flags, DATA_IN_UNDERFLOW);
    assert_eq!(under.residual_count, 4096);
    assert_eq!(
        under.data_in_pdus[0].byte1 & (DATA_IN_F | DATA_IN_STATUS | DATA_IN_UNDERFLOW),
        DATA_IN_F | DATA_IN_STATUS | DATA_IN_UNDERFLOW
    );
    assert_eq!(under.stat_sn, 3);
    assert_eq!(under.exp_cmd_sn, 4);

    // READ(10) overflow: EDTL 4096, two blocks requested => truncated to 4096.
    let over = client.scsi_read(&cdb_read_10(0, 2), 4096);
    assert_eq!(over.status, 0);
    assert_eq!(over.data.len(), 4096);
    assert_eq!(over.data, backend.data_range(0, 1));
    assert_eq!(over.residual_flags, DATA_IN_OVERFLOW);
    assert_eq!(over.residual_count, 4096);
    assert_eq!(
        over.data_in_pdus[0].byte1 & (DATA_IN_F | DATA_IN_STATUS | DATA_IN_OVERFLOW),
        DATA_IN_F | DATA_IN_STATUS | DATA_IN_OVERFLOW
    );
    assert_eq!(over.stat_sn, 4);

    // READ(6) and READ(16) paths.
    let read6 = client.scsi_read(&cdb_read_6(2, 3), 3 * 4096);
    assert_eq!(read6.status, 0);
    assert_eq!(read6.data, backend.data_range(2, 3));
    // 3 blocks = 12288 bytes = sequence of 8192 (2 PDUs) + sequence of 4096 (1 PDU).
    assert_eq!(read6.data_in_pdus.len(), 3);
    assert_eq!(read6.data_in_pdus[0].byte1 & DATA_IN_F, 0);
    assert_eq!(read6.data_in_pdus[1].byte1 & DATA_IN_F, DATA_IN_F);
    assert_eq!(read6.data_in_pdus[1].byte1 & DATA_IN_STATUS, 0);
    assert_eq!(read6.data_in_pdus[2].byte1 & DATA_IN_F, DATA_IN_F);
    assert_eq!(read6.data_in_pdus[2].byte1 & DATA_IN_STATUS, DATA_IN_STATUS);

    let read16 = client.scsi_read(&cdb_read_16(127, 1), 4096);
    assert_eq!(read16.status, 0);
    assert_eq!(read16.data, backend.data_range(127, 1));

    // Out-of-range LBA => CHECK CONDITION / 05/21/00 and no backend read.
    let before = backend.log().reads.len();
    let oor = client.scsi_read(&cdb_read_10(127, 2), 8192);
    assert_eq!(oor.status, SCSI_STATUS_CHECK_CONDITION);
    assert_eq!(oor.sense, Some((0x05, 0x21, 0x00)));
    assert!(oor.data_in_pdus.is_empty());
    assert_eq!(oor.exp_data_sn, 0);
    assert_eq!(backend.log().reads.len(), before);

    // REQUEST SENSE surfaces the stored sense and then clears it.
    let sense = client.scsi_read(&cdb_request_sense(18), 18);
    assert_eq!(sense.status, 0);
    assert_eq!(
        (sense.data[2], sense.data[12], sense.data[13]),
        (0x05, 0x21, 0x00)
    );
    let cleared = client.scsi_read(&cdb_request_sense(18), 18);
    assert_eq!((cleared.data[2], cleared.data[12]), (0, 0));

    let metrics = server.metrics();
    assert_eq!(metrics.reads, 6, "5 successful + 1 out-of-range READ");
    assert_eq!(metrics.bytes_read, 32_768 + 4096 + 4096 + 12_288 + 4096);
    assert_eq!(metrics.scsi_commands, 9);
    assert_eq!(metrics.commands_total, 9);
    assert_eq!(metrics.protocol_errors, 0);

    let logout = client.logout(0, false);
    assert_eq!(logout.bhs[2], 0);
    client.expect_closed();
    wait_active_connections(&server, 0);
}

// ---------------------------------------------------------------------------
// Additional protocol helpers
// ---------------------------------------------------------------------------

fn assert_tmf_response(reply: &Pdu, response: u8, stat_sn: u32, exp_cmd_sn: u32, max_cmd_sn: u32) {
    assert_eq!(reply.opcode(), OP_TMF_RESPONSE);
    assert_eq!(reply.bhs[2], response, "TMF response code");
    assert_eq!(get_u32(&reply.bhs, 24), stat_sn, "TMF StatSN");
    assert_eq!(get_u32(&reply.bhs, 28), exp_cmd_sn, "TMF ExpCmdSN");
    assert_eq!(get_u32(&reply.bhs, 32), max_cmd_sn, "TMF MaxCmdSN");
    assert!(reply.data.is_empty(), "TMF response data must be empty");
}

fn assert_logout_response(
    reply: &Pdu,
    response: u8,
    time2wait: u16,
    time2retain: u16,
    stat_sn: u32,
    exp_cmd_sn: u32,
    max_cmd_sn: u32,
) {
    assert_eq!(reply.opcode(), OP_LOGOUT_RESPONSE);
    assert_eq!(reply.bhs[2], response, "logout response code");
    assert_eq!(get_u16(&reply.bhs, 40), time2wait, "Time2Wait");
    assert_eq!(get_u16(&reply.bhs, 42), time2retain, "Time2Retain");
    assert_eq!(get_u32(&reply.bhs, 24), stat_sn, "logout StatSN");
    assert_eq!(get_u32(&reply.bhs, 28), exp_cmd_sn, "logout ExpCmdSN");
    assert_eq!(get_u32(&reply.bhs, 32), max_cmd_sn, "logout MaxCmdSN");
    assert!(reply.data.is_empty(), "logout response data must be empty");
}

fn assert_login_rejection(stream: &mut TcpStream, reply: &Pdu, detail: u8) {
    assert_eq!(reply.opcode(), OP_LOGIN_RESPONSE);
    assert_eq!(reply.bhs[36], 0x02, "login status class");
    assert_eq!(reply.bhs[37], detail, "login status detail");
    assert_eq!(
        reply.bhs[1] & FLAG_TRANSIT,
        0,
        "transit bit must be clear on login rejection"
    );
    assert_eq!(get_u16(&reply.bhs, 14), 0, "TSIH must be zero on rejection");
    assert!(reply.data.is_empty(), "login rejection data must be empty");
    assert_stream_closed(stream);
}

// ---------------------------------------------------------------------------
// Tests: writes, deferral, digests, NOP, text, logout, TMF, login errors,
// malformed PDUs, full SCSI command coverage, connection limits.
// ---------------------------------------------------------------------------

#[test]
fn write_r2t_immediate_fua_flush_and_metrics() {
    let backend = MockBackend::new(64);
    let server = start_server(Arc::clone(&backend) as Arc<dyn BlockBackend>);
    let addr = server.local_addr();
    let mut client = connect_client(
        addr,
        TARGET,
        ClientOptions {
            max_burst: 8192,
            first_burst: 4096,
            ..ClientOptions::default()
        },
    );
    assert_eq!(client.max_burst, 8192);
    assert_eq!(client.first_burst, 4096);
    assert!(client.immediate_data);
    wait_logins(&server, 1);

    // Consume the power-on unit attention.
    let ua = client.scsi_no_data(&cdb_test_unit_ready());
    assert_eq!(ua.status, SCSI_STATUS_CHECK_CONDITION);
    assert_eq!(ua.sense, Some((0x06, 0x29, 0x00)));
    assert_eq!(ua.stat_sn, 1);
    assert_eq!(ua.exp_cmd_sn, 2);
    assert_eq!(ua.max_cmd_sn, 129);

    // Immediate NOP-Out does not advance CmdSN.
    let nop = client.nop_ping(b"hi", true);
    assert_eq!(nop.data, b"hi");
    assert_eq!(get_u32(&nop.bhs, 24), 2);
    assert_eq!(get_u32(&nop.bhs, 28), 2);
    assert_eq!(get_u32(&nop.bhs, 32), 129);

    // 4-block FUA write: 4096 immediate bytes followed by two R2Ts.
    let write_data: Vec<u8> = (0..16_384).map(|i| ((i * 7 + 3) % 251) as u8).collect();
    let write = client.scsi_write(&cdb_write_10(2, 4, true), 16_384, &write_data);
    assert_eq!(write.status, SCSI_STATUS_GOOD);
    assert!(write.sense.is_none());
    assert_eq!(write.stat_sn, 3);
    assert_eq!(write.exp_cmd_sn, 2);
    assert_eq!(write.max_cmd_sn, 129);
    assert_eq!(write.exp_data_sn, 0);
    assert_eq!(write.residual_flags, 0);
    assert_eq!(write.residual_count, 0);
    assert_eq!(write.r2ts.len(), 2);
    assert_eq!(write.r2ts[0].itt, 0x1002);
    assert_eq!(write.r2ts[0].lun, 0);
    assert_eq!(write.r2ts[0].ttt, 1);
    assert_eq!(write.r2ts[0].r2tsn, 0);
    assert_eq!(write.r2ts[0].offset, 4096);
    assert_eq!(write.r2ts[0].length, 8192);
    assert_eq!(write.r2ts[0].stat_sn, 3);
    assert_eq!(write.r2ts[0].exp_cmd_sn, 2);
    assert_eq!(write.r2ts[0].max_cmd_sn, 129);
    assert_eq!(write.r2ts[1].itt, 0x1002);
    assert_eq!(write.r2ts[1].lun, 0);
    assert_eq!(write.r2ts[1].ttt, 2);
    assert_eq!(write.r2ts[1].r2tsn, 1);
    assert_eq!(write.r2ts[1].offset, 12_288);
    assert_eq!(write.r2ts[1].length, 4096);
    assert_eq!(write.r2ts[1].stat_sn, 3);
    assert_eq!(write.r2ts[1].exp_cmd_sn, 2);
    assert_eq!(write.r2ts[1].max_cmd_sn, 129);
    assert_eq!(backend.data_range(2, 4), write_data);

    // READ(10) of the same 4 blocks: 2 Data-In PDUs of 8192 bytes.
    let read = client.scsi_read(&cdb_read_10(2, 4), 16_384);
    assert_eq!(read.status, SCSI_STATUS_GOOD);
    assert_eq!(read.data, write_data);
    assert_eq!(read.stat_sn, 4);
    assert_eq!(read.exp_cmd_sn, 3);
    assert_eq!(read.max_cmd_sn, 130);
    assert_eq!(read.data_in_pdus.len(), 2);
    for (index, info) in read.data_in_pdus.iter().enumerate() {
        assert_eq!(info.itt, 0x1003);
        assert_eq!(info.data_sn, index as u32);
        assert_eq!(info.buffer_offset, (index * 8192) as u32);
        assert_eq!(info.data_len, 8192);
        assert_eq!(info.exp_cmd_sn, 3);
        assert_eq!(info.max_cmd_sn, 130);
        assert_eq!(info.residual_flags, 0);
        assert_eq!(info.residual_count, 0);
        assert_eq!(info.byte1 & DATA_IN_F, DATA_IN_F);
    }
    assert_eq!(read.data_in_pdus[0].stat_sn, 0);
    assert_eq!(read.data_in_pdus[0].status, 0);
    assert_eq!(read.data_in_pdus[0].byte1 & DATA_IN_STATUS, 0);
    assert_eq!(read.data_in_pdus[1].stat_sn, 4);
    assert_eq!(read.data_in_pdus[1].status, 0);
    assert_eq!(
        read.data_in_pdus[1].byte1,
        DATA_IN_F | DATA_IN_STATUS,
        "final Data-In flags"
    );

    let sync10 = client.scsi_no_data(&cdb_sync_cache_10());
    assert_eq!(sync10.status, SCSI_STATUS_GOOD);
    assert_eq!(sync10.stat_sn, 5);
    assert_eq!(sync10.exp_cmd_sn, 4);
    assert_eq!(sync10.max_cmd_sn, 131);

    let sync16 = client.scsi_no_data(&cdb_sync_cache_16());
    assert_eq!(sync16.status, SCSI_STATUS_GOOD);
    assert_eq!(sync16.stat_sn, 6);
    assert_eq!(sync16.exp_cmd_sn, 5);
    assert_eq!(sync16.max_cmd_sn, 132);

    // Full immediate 1-block WRITE with I=0 advances CmdSN and needs no R2T.
    let block = vec![0x3C_u8; 4096];
    let itt_full = client.alloc_itt();
    let cmd_sn = client.take_cmd_sn();
    assert_eq!(cmd_sn, 5);
    let full_pdu = scsi_command(
        itt_full,
        0,
        4096,
        cmd_sn,
        client.exp_stat_sn,
        &cdb_write_10(10, 1, false),
        CMD_F | CMD_W,
        false,
        &block,
    );
    client.send(&full_pdu);
    let full = client.collect_scsi(itt_full, Vec::new());
    assert_eq!(full.status, SCSI_STATUS_GOOD);
    assert_eq!(full.stat_sn, 7);
    assert_eq!(full.exp_cmd_sn, 6);
    assert_eq!(full.max_cmd_sn, 133);
    assert_eq!(full.exp_data_sn, 0);
    assert_eq!(full.residual_flags, 0);
    assert_eq!(full.residual_count, 0);
    assert_eq!(backend.data_range(10, 1), block);

    // Oversized immediate data (> FirstBurstLength) is rejected without
    // advancing CmdSN.
    let itt_over = client.alloc_itt();
    assert_eq!(client.cmd_sn, 6);
    assert_eq!(client.exp_stat_sn, 8);
    let oversized = vec![0xEE_u8; 4097];
    let over_pdu = scsi_command(
        itt_over,
        0,
        8192,
        client.cmd_sn,
        client.exp_stat_sn,
        &cdb_write_10(12, 2, false),
        CMD_F | CMD_W,
        true,
        &oversized,
    );
    let reject = client.send_expect_reject(&over_pdu, REJECT_PROTOCOL_ERROR);
    assert_eq!(get_u32(&reject.bhs, 24), 8);
    assert_eq!(get_u32(&reject.bhs, 28), 6);
    assert_eq!(get_u32(&reject.bhs, 32), 133);
    assert_eq!(
        backend.log().writes.len(),
        2,
        "rejected write must not write"
    );

    let metrics = server.metrics();
    assert_eq!(metrics.logins, 1);
    assert_eq!(metrics.active_connections, 1);
    assert_eq!(metrics.active_sessions, 1);
    assert_eq!(metrics.normal_sessions, 1);
    assert_eq!(metrics.discovery_sessions, 0);
    assert_eq!(metrics.commands_total, 10);
    assert_eq!(metrics.scsi_commands, 7);
    assert_eq!(metrics.reads, 1);
    assert_eq!(metrics.bytes_read, 16_384);
    assert_eq!(metrics.writes, 2);
    assert_eq!(metrics.bytes_written, 20_480);
    assert_eq!(metrics.flushes, 2);
    assert_eq!(metrics.unmaps, 0);
    assert_eq!(metrics.protocol_errors, 1);
    assert!(
        metrics
            .last_error
            .as_deref()
            .is_some_and(|message| message.contains("reject 0x04")),
        "last_error: {:?}",
        metrics.last_error
    );

    let log = backend.log();
    assert_eq!(log.writes, vec![(2, 4, true, 16_384), (10, 1, false, 4096)]);
    assert_eq!(log.reads, vec![(2, 4)]);
    assert_eq!(log.flushes, 2);
    assert!(log.unmaps.is_empty());

    // --- Second initiator with ImmediateData=No ---
    let mut client_b = connect_client(
        addr,
        TARGET,
        ClientOptions {
            immediate_data: false,
            ..ClientOptions::default()
        },
    );
    assert!(!client_b.immediate_data);
    wait_logins(&server, 2);

    // The power-on unit attention is consumed when the command is planned;
    // non-empty immediate data on the resulting Complete plan is rejected.
    let block_b = vec![0x77_u8; 4096];
    let itt_b = client_b.alloc_itt();
    let rejected_pdu = scsi_command(
        itt_b,
        0,
        4096,
        client_b.cmd_sn,
        client_b.exp_stat_sn,
        &cdb_write_10(20, 1, false),
        CMD_F | CMD_W,
        true,
        &block_b,
    );
    let reject = client_b.send_expect_reject(&rejected_pdu, REJECT_PROTOCOL_ERROR);
    assert_eq!(get_u32(&reject.bhs, 24), 1);
    assert_eq!(get_u32(&reject.bhs, 28), 1);
    assert_eq!(get_u32(&reject.bhs, 32), 128);
    assert_eq!(
        backend.log().writes.len(),
        2,
        "rejected immediate write must not reach the backend"
    );

    let write_b = client_b.scsi_write(&cdb_write_10(20, 1, false), 4096, &block_b);
    assert_eq!(write_b.status, SCSI_STATUS_GOOD);
    assert_eq!(write_b.stat_sn, 2);
    assert_eq!(write_b.exp_cmd_sn, 2);
    assert_eq!(write_b.max_cmd_sn, 129);
    assert_eq!(write_b.exp_data_sn, 0);
    assert_eq!(write_b.r2ts.len(), 1);
    assert_eq!(write_b.r2ts[0].ttt, 1);
    assert_eq!(write_b.r2ts[0].r2tsn, 0);
    assert_eq!(write_b.r2ts[0].offset, 0);
    assert_eq!(write_b.r2ts[0].length, 4096);
    assert_eq!(write_b.r2ts[0].stat_sn, 2);
    assert_eq!(write_b.r2ts[0].exp_cmd_sn, 2);
    assert_eq!(write_b.r2ts[0].max_cmd_sn, 129);
    assert_eq!(backend.data_range(20, 1), block_b);

    let metrics = server.metrics();
    assert_eq!(metrics.logins, 2);
    assert_eq!(metrics.active_connections, 2);
    assert_eq!(metrics.active_sessions, 2);
    assert_eq!(metrics.normal_sessions, 2);
    assert_eq!(metrics.commands_total, 13);
    assert_eq!(metrics.scsi_commands, 9);
    assert_eq!(metrics.reads, 1);
    assert_eq!(metrics.bytes_read, 16_384);
    assert_eq!(metrics.writes, 3);
    assert_eq!(metrics.bytes_written, 24_576);
    assert_eq!(metrics.flushes, 2);
    assert_eq!(metrics.unmaps, 0);
    assert_eq!(metrics.protocol_errors, 2);

    let log = backend.log();
    assert_eq!(
        log.writes,
        vec![
            (2, 4, true, 16_384),
            (10, 1, false, 4096),
            (20, 1, false, 4096)
        ]
    );
    assert_eq!(log.reads, vec![(2, 4)]);
    assert_eq!(log.flushes, 2);
    assert!(log.unmaps.is_empty());

    let logout_a = client.logout(0, false);
    assert_eq!(logout_a.bhs[2], LOGOUT_RESP_SUCCESS);
    client.expect_closed();
    let logout_b = client_b.logout(0, false);
    assert_eq!(logout_b.bhs[2], LOGOUT_RESP_SUCCESS);
    client_b.expect_closed();
    assert!(
        wait_until(Duration::from_secs(3), || {
            let current = server.metrics();
            current.logouts == 2 && current.active_connections == 0 && current.active_sessions == 0
        }),
        "metrics: {:?}",
        server.metrics()
    );
    assert_eq!(server.metrics().logins, 2);
    assert_eq!(server.metrics().normal_sessions, 0);
    assert_eq!(backend.log().flushes, 4, "each logout flushes best-effort");
}

#[test]
fn pipelined_defer_nop_duplicate_itt_and_abort_task() {
    let backend = MockBackend::new(64);
    let server = start_server(Arc::clone(&backend) as Arc<dyn BlockBackend>);
    let addr = server.local_addr();
    let mut client = connect_client(
        addr,
        TARGET,
        ClientOptions {
            max_burst: 8192,
            first_burst: 4096,
            ..ClientOptions::default()
        },
    );
    wait_logins(&server, 1);

    // Consume the power-on unit attention.
    let ua = client.scsi_no_data(&cdb_test_unit_ready());
    assert_eq!(ua.status, SCSI_STATUS_CHECK_CONDITION);
    assert_eq!(ua.sense, Some((0x06, 0x29, 0x00)));
    assert_eq!(ua.stat_sn, 1);

    // --- Scenario 1: active write, deferred READ, NOP, duplicate ITT, abort ---
    let write_data: Vec<u8> = (0..16_384).map(|i| ((i * 5 + 1) % 251) as u8).collect();
    let itt_w = client.alloc_itt();
    assert_eq!(itt_w, 0x1001);
    let cmd_sn = client.take_cmd_sn();
    assert_eq!(cmd_sn, 2);
    let write_pdu = scsi_command(
        itt_w,
        0,
        16_384,
        cmd_sn,
        client.exp_stat_sn,
        &cdb_write_10(0, 4, false),
        CMD_F | CMD_W,
        false,
        &write_data[..4096],
    );
    client.send(&write_pdu);
    let r2t_pdu = client.read_pdu();
    let r2t1 = client.parse_r2t(&r2t_pdu);
    assert_eq!(r2t1.itt, itt_w);
    assert_eq!(r2t1.lun, 0);
    assert_eq!(r2t1.ttt, 1);
    assert_eq!(r2t1.r2tsn, 0);
    assert_eq!(r2t1.offset, 4096);
    assert_eq!(r2t1.length, 8192);
    assert_eq!(r2t1.stat_sn, 2);
    assert_eq!(r2t1.exp_cmd_sn, 3);
    assert_eq!(r2t1.max_cmd_sn, 130);
    assert_eq!(client.exp_stat_sn, 2, "R2T must not advance StatSN");

    // A READ arriving while the write awaits data is deferred silently.
    let itt_r = client.alloc_itt();
    assert_eq!(itt_r, 0x1002);
    let deferred_sn = client.take_cmd_sn();
    assert_eq!(deferred_sn, 3);
    let read_pdu = scsi_command(
        itt_r,
        0,
        4096,
        deferred_sn,
        client.exp_stat_sn,
        &cdb_read_10(0, 1),
        CMD_F | CMD_R,
        false,
        &[],
    );
    client.send(&read_pdu);
    client.expect_silence();

    // Immediate NOP-Out is answered while the write is still pending.
    let nop = client.nop_ping(b"deferred-check", true);
    assert_eq!(nop.data, b"deferred-check");
    assert_eq!(get_u32(&nop.bhs, 24), 2);
    assert_eq!(get_u32(&nop.bhs, 28), 4);
    assert_eq!(get_u32(&nop.bhs, 32), 131);
    assert_eq!(client.exp_stat_sn, 3);

    // Reusing the active ITT is rejected, and the reject consumes a StatSN.
    let duplicate = scsi_command(
        itt_w,
        0,
        0,
        client.cmd_sn,
        client.exp_stat_sn,
        &cdb_test_unit_ready(),
        CMD_F,
        true,
        &[],
    );
    let reject = client.send_expect_reject(&duplicate, REJECT_TASK_IN_PROGRESS);
    assert_eq!(get_u32(&reject.bhs, 24), 3);
    assert_eq!(get_u32(&reject.bhs, 28), 4);
    assert_eq!(get_u32(&reject.bhs, 32), 131);
    assert_eq!(client.exp_stat_sn, 4);

    // Complete the second R2T chunk; a third R2T asks for the final chunk.
    client.send_data_out_for_r2t(itt_w, &r2t1, &write_data);
    let r2t_pdu = client.read_pdu();
    let r2t2 = client.parse_r2t(&r2t_pdu);
    assert_eq!(r2t2.itt, itt_w);
    assert_eq!(r2t2.ttt, 2);
    assert_eq!(r2t2.r2tsn, 1);
    assert_eq!(r2t2.offset, 12_288);
    assert_eq!(r2t2.length, 4096);
    assert_eq!(r2t2.stat_sn, 4);
    assert_eq!(r2t2.exp_cmd_sn, 4);
    assert_eq!(r2t2.max_cmd_sn, 131);
    assert_eq!(client.exp_stat_sn, 4);

    // Aborting the active write responds to the TMF first, then replays the
    // deferred READ.
    let tmf = client.tmf(TMF_ABORT_TASK, itt_w, 0, 0, true);
    assert_tmf_response(&tmf, TMF_RESP_COMPLETE, 4, 4, 131);
    assert_eq!(client.exp_stat_sn, 5);
    let done = client.collect_scsi(itt_r, Vec::new());
    assert_eq!(done.status, SCSI_STATUS_GOOD);
    assert_eq!(done.data, backend.data_range(0, 1));
    assert_eq!(done.stat_sn, 5);
    assert_eq!(done.exp_cmd_sn, 4);
    assert_eq!(done.max_cmd_sn, 131);
    assert_eq!(client.exp_stat_sn, 6);
    assert!(
        backend.log().writes.is_empty(),
        "aborted write must not reach the backend"
    );

    // --- Scenario 2: deferred task aborted before completion ---
    let write2_data: Vec<u8> = (0..8192).map(|i| ((i * 11 + 5) % 253) as u8).collect();
    let itt_w2 = client.alloc_itt();
    assert_eq!(itt_w2, 0x1005);
    let cmd_sn = client.take_cmd_sn();
    assert_eq!(cmd_sn, 4);
    let write2_pdu = scsi_command(
        itt_w2,
        0,
        8192,
        cmd_sn,
        client.exp_stat_sn,
        &cdb_write_10(4, 2, false),
        CMD_F | CMD_W,
        false,
        &write2_data[..4096],
    );
    client.send(&write2_pdu);
    let r2t_pdu = client.read_pdu();
    let r2t3 = client.parse_r2t(&r2t_pdu);
    assert_eq!(r2t3.itt, itt_w2);
    assert_eq!(r2t3.ttt, 3);
    assert_eq!(r2t3.r2tsn, 0);
    assert_eq!(r2t3.offset, 4096);
    assert_eq!(r2t3.length, 4096);
    assert_eq!(r2t3.stat_sn, 6);
    assert_eq!(r2t3.exp_cmd_sn, 5);
    assert_eq!(r2t3.max_cmd_sn, 132);
    assert!(backend.log().writes.is_empty());

    let itt_t = client.alloc_itt();
    assert_eq!(itt_t, 0x1006);
    let deferred_sn = client.take_cmd_sn();
    assert_eq!(deferred_sn, 5);
    let tur_pdu = scsi_command(
        itt_t,
        0,
        0,
        deferred_sn,
        client.exp_stat_sn,
        &cdb_test_unit_ready(),
        CMD_F,
        false,
        &[],
    );
    client.send(&tur_pdu);
    client.expect_silence();

    // Abort the deferred task by ITT (lag = ExpCmdSN - RefCmdSN = 1).
    let tmf2 = client.tmf(TMF_ABORT_TASK, itt_t, deferred_sn, 0, true);
    assert_tmf_response(&tmf2, TMF_RESP_COMPLETE, 6, 6, 133);
    assert_eq!(client.exp_stat_sn, 7);

    client.send_data_out_for_r2t(itt_w2, &r2t3, &write2_data);
    let done2 = client.collect_scsi(itt_w2, Vec::new());
    assert_eq!(done2.status, SCSI_STATUS_GOOD);
    assert_eq!(done2.stat_sn, 7);
    assert_eq!(done2.exp_cmd_sn, 6);
    assert_eq!(done2.max_cmd_sn, 133);
    assert_eq!(done2.exp_data_sn, 0);
    assert_eq!(client.exp_stat_sn, 8);
    assert_eq!(backend.data_range(4, 2), write2_data);
    // The aborted deferred TUR must not produce a response.
    client.expect_silence();

    let metrics = server.metrics();
    assert_eq!(metrics.logins, 1);
    assert_eq!(metrics.commands_total, 11);
    assert_eq!(metrics.scsi_commands, 4);
    assert_eq!(metrics.reads, 1);
    assert_eq!(metrics.bytes_read, 4096);
    assert_eq!(metrics.writes, 1);
    assert_eq!(metrics.bytes_written, 8192);
    assert_eq!(metrics.flushes, 0);
    assert_eq!(metrics.unmaps, 0);
    assert_eq!(metrics.protocol_errors, 1);

    let log = backend.log();
    assert_eq!(log.reads, vec![(0, 1)]);
    assert_eq!(log.writes, vec![(4, 2, false, 8192)]);
    assert!(log.unmaps.is_empty());

    let logout = client.logout(0, false);
    assert_eq!(logout.bhs[2], LOGOUT_RESP_SUCCESS);
    client.expect_closed();
    assert!(
        wait_until(Duration::from_secs(3), || {
            let current = server.metrics();
            current.logouts == 1 && current.active_connections == 0 && current.active_sessions == 0
        }),
        "metrics: {:?}",
        server.metrics()
    );
}

#[test]
fn deferred_queue_limit_and_tmf_clear() {
    let backend = MockBackend::new(64);
    let server = start_server(Arc::clone(&backend) as Arc<dyn BlockBackend>);
    let addr = server.local_addr();
    let mut client = connect_client(addr, TARGET, ClientOptions::default());
    wait_logins(&server, 1);

    let ua = client.scsi_no_data(&cdb_test_unit_ready());
    assert_eq!(ua.status, SCSI_STATUS_CHECK_CONDITION);
    assert_eq!(ua.sense, Some((0x06, 0x29, 0x00)));
    assert_eq!(ua.stat_sn, 1);

    // Start a 17-block write with 64 KiB immediate data; one 4 KiB R2T remains.
    let large_data = vec![0x5A_u8; 70_000];
    let itt_w = client.alloc_itt();
    assert_eq!(itt_w, 0x1001);
    let cmd_sn = client.take_cmd_sn();
    assert_eq!(cmd_sn, 2);
    let write_pdu = scsi_command(
        itt_w,
        0,
        69_632,
        cmd_sn,
        client.exp_stat_sn,
        &cdb_write_10(0, 17, false),
        CMD_F | CMD_W,
        false,
        &large_data[..65_536],
    );
    client.send(&write_pdu);
    let r2t_pdu = client.read_pdu();
    let r2t = client.parse_r2t(&r2t_pdu);
    assert_eq!(r2t.itt, itt_w);
    assert_eq!(r2t.ttt, 1);
    assert_eq!(r2t.r2tsn, 0);
    assert_eq!(r2t.offset, 65_536);
    assert_eq!(r2t.length, 4096);
    assert_eq!(r2t.stat_sn, 2);
    assert_eq!(r2t.exp_cmd_sn, 3);
    assert_eq!(r2t.max_cmd_sn, 130);
    assert_eq!(client.exp_stat_sn, 2);

    // Fill the deferred queue with 255 x ~64 KiB commands (~15.95 MiB).
    let fill = vec![0xA5_u8; 65_536];
    for _ in 0..255 {
        let itt = client.alloc_itt();
        let cmd_sn = client.take_cmd_sn();
        assert!((3..=257).contains(&cmd_sn));
        let pdu = scsi_command(
            itt,
            0,
            65_536,
            cmd_sn,
            client.exp_stat_sn,
            &cdb_write_10(0, 16, false),
            CMD_F | CMD_W,
            false,
            &fill,
        );
        client.send(&pdu);
    }
    assert_eq!(client.cmd_sn, 258);
    client.expect_silence();

    // The 256th deferred command overflows the 16 MiB queue limit.
    let overflow_itt = client.alloc_itt();
    let overflow_sn = client.take_cmd_sn();
    assert_eq!(overflow_sn, 258);
    let overflow_pdu = scsi_command(
        overflow_itt,
        0,
        65_536,
        overflow_sn,
        client.exp_stat_sn,
        &cdb_write_10(0, 16, false),
        CMD_F | CMD_W,
        false,
        &fill,
    );
    let reject = client.send_expect_reject(&overflow_pdu, REJECT_PROTOCOL_ERROR);
    assert_eq!(get_u32(&reject.bhs, 24), 2);
    assert_eq!(get_u32(&reject.bhs, 28), 259);
    assert_eq!(get_u32(&reject.bhs, 32), 386);
    assert_eq!(client.exp_stat_sn, 3);

    // ABORT TASK SET clears the active write and the whole deferred queue.
    let tmf = client.tmf(TMF_ABORT_TASK_SET, 0, 0, 0, true);
    assert_tmf_response(&tmf, TMF_RESP_COMPLETE, 3, 259, 386);
    assert_eq!(client.exp_stat_sn, 4);

    // The session remains usable for fresh commands.
    let read = client.scsi_read(&cdb_read_10(0, 1), 4096);
    assert_eq!(read.status, SCSI_STATUS_GOOD);
    assert_eq!(read.data, backend.data_range(0, 1));
    assert_eq!(read.stat_sn, 4);
    assert_eq!(read.exp_cmd_sn, 260);
    assert_eq!(read.max_cmd_sn, 387);
    assert_eq!(client.exp_stat_sn, 5);

    let metrics = server.metrics();
    assert_eq!(metrics.logins, 1);
    assert_eq!(metrics.commands_total, 260);
    assert_eq!(metrics.scsi_commands, 3);
    assert_eq!(metrics.reads, 1);
    assert_eq!(metrics.bytes_read, 4096);
    assert_eq!(metrics.writes, 0);
    assert_eq!(metrics.bytes_written, 0);
    assert_eq!(metrics.flushes, 0);
    assert_eq!(metrics.unmaps, 0);
    assert_eq!(metrics.protocol_errors, 1);
    assert!(
        metrics
            .last_error
            .as_deref()
            .is_some_and(|message| message.contains("deferred command queue limit")),
        "last_error: {:?}",
        metrics.last_error
    );

    let log = backend.log();
    assert_eq!(log.reads, vec![(0, 1)]);
    assert!(log.writes.is_empty());
    assert!(log.unmaps.is_empty());

    let logout = client.logout(0, false);
    assert_eq!(logout.bhs[2], LOGOUT_RESP_SUCCESS);
    client.expect_closed();
    wait_active_connections(&server, 0);
}

#[test]
fn digest_recovery_and_header_digest_close() {
    let backend = MockBackend::new(64);
    let server = start_server(Arc::clone(&backend) as Arc<dyn BlockBackend>);
    let addr = server.local_addr();
    let mut client = connect_client(
        addr,
        TARGET,
        ClientOptions {
            header_digest: true,
            data_digest: true,
            first_burst: 512,
            max_burst: 8192,
            ..ClientOptions::default()
        },
    );
    assert!(client.header_digest);
    assert!(client.data_digest);
    assert_eq!(client.first_burst, 512);
    assert_eq!(client.max_burst, 8192);
    wait_logins(&server, 1);

    let ua = client.scsi_no_data(&cdb_test_unit_ready());
    assert_eq!(ua.status, SCSI_STATUS_CHECK_CONDITION);
    assert_eq!(ua.stat_sn, 1);
    assert_eq!(ua.exp_cmd_sn, 2);
    assert_eq!(ua.max_cmd_sn, 129);

    // 2-block write with 512 immediate bytes; R2T asks for the remaining 7680.
    let write_data: Vec<u8> = (0..8192).map(|i| ((i * 13 + 7) % 251) as u8).collect();
    let itt_w = client.alloc_itt();
    assert_eq!(itt_w, 0x1001);
    let write_pdu = scsi_command(
        itt_w,
        0,
        8192,
        client.cmd_sn,
        client.exp_stat_sn,
        &cdb_write_10(0, 2, false),
        CMD_F | CMD_W,
        true,
        &write_data[..512],
    );
    client.send(&write_pdu);
    let r2t_pdu = client.read_pdu();
    let r2t1 = client.parse_r2t(&r2t_pdu);
    assert_eq!(r2t1.itt, itt_w);
    assert_eq!(r2t1.ttt, 1);
    assert_eq!(r2t1.r2tsn, 0);
    assert_eq!(r2t1.offset, 512);
    assert_eq!(r2t1.length, 7680);
    assert_eq!(r2t1.stat_sn, 2);
    assert_eq!(r2t1.exp_cmd_sn, 2);
    assert_eq!(r2t1.max_cmd_sn, 129);
    assert_eq!(client.exp_stat_sn, 2);

    // A Data-Out with a corrupted data digest is rejected; the target then
    // issues a recovery R2T for the same range with a fresh TTT and R2TSN.
    let bad = scsi_data_out(
        itt_w,
        1,
        client.exp_stat_sn,
        0,
        512,
        0,
        false,
        &write_data[512..512 + 4096],
    );
    let mut encoded = bad.encode(true, true);
    let last = encoded.len() - 1;
    encoded[last] ^= 0xFF;
    client.send_bytes(&encoded);
    let reject_pdu = client.read_pdu();
    assert_eq!(reject_pdu.opcode(), OP_REJECT);
    assert_eq!(reject_pdu.bhs[1] & 0x80, 0x80, "Reject F bit");
    assert_eq!(reject_pdu.bhs[2], REJECT_DATA_DIGEST_ERROR);
    assert_eq!(get_u32(&reject_pdu.bhs, 16), RESERVED_TAG);
    assert_eq!(get_u32(&reject_pdu.bhs, 24), 2);
    assert_eq!(get_u32(&reject_pdu.bhs, 28), 2);
    assert_eq!(get_u32(&reject_pdu.bhs, 32), 129);
    assert_eq!(reject_pdu.data.len(), 48);
    let mut expected_bhs = bad.bhs;
    set_u24(&mut expected_bhs, 5, 4096);
    assert_eq!(reject_pdu.data.as_slice(), &expected_bhs[..]);
    assert_eq!(client.exp_stat_sn, 3);

    let recovery_pdu = client.read_pdu();
    let r2t2 = client.parse_r2t(&recovery_pdu);
    assert_eq!(r2t2.itt, itt_w);
    assert_eq!(r2t2.ttt, 2);
    assert_eq!(r2t2.r2tsn, 1);
    assert_eq!(r2t2.offset, 512);
    assert_eq!(r2t2.length, 7680);
    assert_eq!(r2t2.stat_sn, 3);
    assert_eq!(r2t2.exp_cmd_sn, 2);
    assert_eq!(r2t2.max_cmd_sn, 129);
    assert_eq!(
        client.exp_stat_sn, 3,
        "recovery R2T must not advance StatSN"
    );

    client.send_data_out_for_r2t(itt_w, &r2t2, &write_data);
    let done = client.collect_scsi(itt_w, Vec::new());
    assert_eq!(done.status, SCSI_STATUS_GOOD);
    assert_eq!(done.stat_sn, 3);
    assert_eq!(done.exp_cmd_sn, 2);
    assert_eq!(done.max_cmd_sn, 129);
    assert_eq!(done.exp_data_sn, 0);
    assert_eq!(client.exp_stat_sn, 4);
    assert_eq!(backend.data_range(0, 2), write_data);

    let metrics = server.metrics();
    assert_eq!(metrics.logins, 1);
    assert_eq!(metrics.active_connections, 1);
    assert_eq!(metrics.active_sessions, 1);
    assert_eq!(metrics.commands_total, 3);
    assert_eq!(metrics.scsi_commands, 2);
    assert_eq!(metrics.reads, 0);
    assert_eq!(metrics.writes, 1);
    assert_eq!(metrics.bytes_written, 8192);
    assert_eq!(metrics.unmaps, 0);
    assert_eq!(metrics.protocol_errors, 1);
    assert!(
        metrics
            .last_error
            .as_deref()
            .is_some_and(|message| message.contains("reject 0x02")),
        "last_error: {:?}",
        metrics.last_error
    );

    // Corrupting a header digest makes the target close the TCP connection.
    let mut corrupt = nop_out(
        client.alloc_itt(),
        RESERVED_TAG,
        client.cmd_sn,
        client.exp_stat_sn,
        0,
        true,
        &[],
    )
    .encode(true, true);
    assert_eq!(corrupt.len(), 52);
    corrupt[48] ^= 0xFF;
    client.send_bytes(&corrupt);
    client.expect_closed();
    assert!(
        wait_until(Duration::from_secs(3), || {
            let current = server.metrics();
            current.active_connections == 0 && current.active_sessions == 0
        }),
        "metrics: {:?}",
        server.metrics()
    );
    let metrics = server.metrics();
    assert_eq!(metrics.protocol_errors, 2);
    assert_eq!(metrics.logins, 1);
    assert_eq!(metrics.logouts, 0);
    assert_eq!(metrics.commands_total, 3);
    assert!(
        metrics
            .last_error
            .as_deref()
            .is_some_and(|message| message.contains("header digest")),
        "last_error: {:?}",
        metrics.last_error
    );
}

#[test]
fn nop_variants_immediate_and_cmd_sn_window() {
    let backend = MockBackend::new(16);
    let server = start_server(Arc::clone(&backend) as Arc<dyn BlockBackend>);
    let addr = server.local_addr();
    let mut client = connect_client(
        addr,
        TARGET,
        ClientOptions {
            initiator_mrdsl: 512,
            ..ClientOptions::default()
        },
    );
    assert_eq!(client.mrdsl, 512);
    wait_logins(&server, 1);

    // 1. Ordinary non-immediate NOP-Out consumes one CmdSN.
    let reply = client.nop_ping(b"hello-nop", false);
    assert_eq!(reply.data, b"hello-nop");
    assert_eq!(get_u32(&reply.bhs, 24), 1);
    assert_eq!(get_u32(&reply.bhs, 28), 2);
    assert_eq!(get_u32(&reply.bhs, 32), 129);
    assert_eq!(client.exp_stat_sn, 2);
    assert_eq!(client.cmd_sn, 2);

    // 2. Stale CmdSN (< ExpCmdSN) is silently ignored and counted.
    let stale_pdu = nop_out(
        client.alloc_itt(),
        RESERVED_TAG,
        1,
        client.exp_stat_sn,
        0,
        false,
        b"stale",
    );
    client.send(&stale_pdu);
    client.expect_silence();

    // 3. Immediate NOP-Out bypasses the CmdSN window.
    let immediate = client.nop_ping(b"imm", true);
    assert_eq!(immediate.data, b"imm");
    assert_eq!(get_u32(&immediate.bhs, 24), 2);
    assert_eq!(get_u32(&immediate.bhs, 28), 2);
    assert_eq!(get_u32(&immediate.bhs, 32), 129);
    assert_eq!(client.exp_stat_sn, 3);

    // 4. Reserved ITT with Immediate=1 is a target ping reply: silent, and
    // neither CmdSN nor StatSN changes.
    let ping_reply = nop_out(
        RESERVED_TAG,
        RESERVED_TAG,
        client.cmd_sn,
        client.exp_stat_sn,
        0,
        true,
        b"ignored",
    );
    client.send(&ping_reply);
    client.expect_silence();

    // 5. NOP-Out with a non-reserved TTT is silent but still subject to the
    // CmdSN window.
    let ping_itt = client.alloc_itt();
    let ping_sn = client.take_cmd_sn();
    assert_eq!(ping_sn, 2);
    let target_ping = nop_out(
        ping_itt,
        0x1234,
        ping_sn,
        client.exp_stat_sn,
        0,
        false,
        b"target-ping",
    );
    client.send(&target_ping);
    client.expect_silence();
    assert_eq!(client.cmd_sn, 3);

    // 6. Reserved ITT on a non-immediate NOP-Out is rejected before CmdSN
    // handling: CmdSN 3 is not consumed and can still be used afterwards.
    let bad = nop_out(
        RESERVED_TAG,
        RESERVED_TAG,
        client.cmd_sn,
        client.exp_stat_sn,
        0,
        false,
        b"bad",
    );
    let reject = client.send_expect_reject(&bad, REJECT_INVALID_PDU_FIELD);
    assert_eq!(get_u32(&reject.bhs, 24), 3);
    assert_eq!(get_u32(&reject.bhs, 28), 3);
    assert_eq!(get_u32(&reject.bhs, 32), 130);
    assert_eq!(client.exp_stat_sn, 4);
    assert_eq!(client.cmd_sn, 3);

    // 7. Echo data is truncated to the initiator's MaxRecvDataSegmentLength.
    let echo_source = vec![0x42_u8; 600];
    let echo = client.nop_ping(&echo_source, false);
    assert_eq!(echo.data, vec![0x42_u8; 512]);
    assert_eq!(get_u32(&echo.bhs, 24), 4);
    assert_eq!(get_u32(&echo.bhs, 28), 4);
    assert_eq!(get_u32(&echo.bhs, 32), 131);
    assert_eq!(client.exp_stat_sn, 5);
    assert_eq!(client.cmd_sn, 4);

    // 8. CmdSN window edges: ExpCmdSN=4, MaxCmdSN=131.
    let beyond = nop_out(
        client.alloc_itt(),
        RESERVED_TAG,
        132,
        client.exp_stat_sn,
        0,
        false,
        b"too-far",
    );
    client.send(&beyond);
    client.expect_silence();
    let at_max = nop_out(
        client.alloc_itt(),
        RESERVED_TAG,
        131,
        client.exp_stat_sn,
        0,
        false,
        b"win",
    );
    client.send(&at_max);
    let window_reply = client.read_pdu();
    assert_eq!(window_reply.opcode(), OP_NOP_IN);
    assert_eq!(window_reply.data, b"win");
    assert_eq!(get_u32(&window_reply.bhs, 24), 5);
    assert_eq!(get_u32(&window_reply.bhs, 28), 132);
    assert_eq!(get_u32(&window_reply.bhs, 32), 259);
    assert_eq!(client.exp_stat_sn, 6);
    let stale_again = nop_out(
        client.alloc_itt(),
        RESERVED_TAG,
        131,
        client.exp_stat_sn,
        0,
        false,
        b"stale-again",
    );
    client.send(&stale_again);
    client.expect_silence();

    let metrics = server.metrics();
    assert_eq!(metrics.logins, 1);
    assert_eq!(metrics.commands_total, 10);
    assert_eq!(metrics.scsi_commands, 0);
    assert_eq!(metrics.protocol_errors, 4);
    assert!(
        metrics
            .last_error
            .as_deref()
            .is_some_and(|message| message.contains("outside window")),
        "last_error: {:?}",
        metrics.last_error
    );
}

#[test]
fn text_requests_send_targets_unknown_and_continuation() {
    let backend = MockBackend::new(16);
    let server = start_server(backend);
    let addr = server.local_addr();
    let mut client = connect_client(
        addr,
        TARGET,
        ClientOptions {
            initiator_mrdsl: 512,
            ..ClientOptions::default()
        },
    );
    assert_eq!(client.mrdsl, 512);
    wait_logins(&server, 1);

    let unknown_keys: Vec<String> = (0..24)
        .map(|index| format!("VeryLongVendorSpecificKeyName{index:02}"))
        .collect();
    let mut unknown_payload = Vec::new();
    for key in &unknown_keys {
        unknown_payload.extend_from_slice(format!("{key}=x\0").as_bytes());
    }
    let expected_address = format!("127.0.0.1:{},1", addr.port());
    let target_name_pair_len = "TargetName=".len() + TARGET.len() + 1;
    let target_address_pair_len = "TargetAddress=".len() + expected_address.len() + 1;
    let unknown_pairs_len = 24 * 46;

    // --- Manual chunked response: 24 unknown keys -> 3 chunks (512/512/80) ---
    let itt = client.alloc_itt();
    let cmd_sn = client.send_text_raw(itt, RESERVED_TAG, true, false, false, &unknown_payload);
    assert_eq!(cmd_sn, 1);
    assert_eq!(client.cmd_sn, 2);
    let first = client.read_text_reply();
    assert_eq!(first.itt, itt);
    assert_eq!(first.byte1, 0, "non-final Text Response flags");
    assert_ne!(first.ttt, RESERVED_TAG);
    assert_eq!(first.stat_sn, 1);
    assert_eq!(first.exp_cmd_sn, 2);
    assert_eq!(first.max_cmd_sn, 129);
    assert_eq!(first.data.len(), 512);
    let tag = first.ttt;
    let mut body = first.data.clone();

    client.send_text_raw(itt, tag, true, false, true, &[]);
    let second = client.read_text_reply();
    assert_eq!(second.itt, itt);
    assert_eq!(second.byte1, 0);
    assert_eq!(second.ttt, tag);
    assert_eq!(second.stat_sn, 2);
    assert_eq!(second.exp_cmd_sn, 2);
    assert_eq!(second.max_cmd_sn, 129);
    assert_eq!(second.data.len(), 512);
    body.extend_from_slice(&second.data);

    client.send_text_raw(itt, tag, true, false, true, &[]);
    let third = client.read_text_reply();
    assert_eq!(third.itt, itt);
    assert_eq!(third.byte1, FLAG_FINAL);
    assert_eq!(third.ttt, RESERVED_TAG);
    assert_eq!(third.stat_sn, 3);
    assert_eq!(third.exp_cmd_sn, 2);
    assert_eq!(third.max_cmd_sn, 129);
    assert_eq!(third.data.len(), 80);
    body.extend_from_slice(&third.data);
    assert_eq!(client.exp_stat_sn, 4);
    assert_eq!(client.cmd_sn, 2, "immediate pulls must not consume CmdSN");

    let pairs = parse_text_pairs(&body, true).unwrap();
    assert_eq!(pairs.len(), 24);
    for (pair, key) in pairs.iter().zip(unknown_keys.iter()) {
        assert_eq!(pair.key, *key);
        assert_eq!(pair.value, "NotUnderstood");
    }

    // --- Combined SendTargets + 24 unknown keys (non-immediate) ---
    let mut combined_payload = b"SendTargets=\0".to_vec();
    combined_payload.extend_from_slice(&unknown_payload);
    let itt = client.alloc_itt();
    let cmd_sn = client.send_text_raw(itt, RESERVED_TAG, true, false, false, &combined_payload);
    assert_eq!(cmd_sn, 2);
    assert_eq!(client.cmd_sn, 3);
    let first = client.read_text_reply();
    assert_eq!(first.itt, itt);
    assert_eq!(first.byte1, 0);
    assert_ne!(first.ttt, RESERVED_TAG);
    assert_eq!(first.stat_sn, 4);
    assert_eq!(first.exp_cmd_sn, 3);
    assert_eq!(first.max_cmd_sn, 130);
    assert_eq!(first.data.len(), 512);
    let tag = first.ttt;
    let mut combined_body = first.data.clone();

    client.send_text_raw(itt, tag, true, false, true, &[]);
    let second = client.read_text_reply();
    assert_eq!(second.itt, itt);
    assert_eq!(second.byte1, 0);
    assert_eq!(second.ttt, tag);
    assert_eq!(second.stat_sn, 5);
    assert_eq!(second.exp_cmd_sn, 3);
    assert_eq!(second.max_cmd_sn, 130);
    assert_eq!(second.data.len(), 512);
    combined_body.extend_from_slice(&second.data);

    client.send_text_raw(itt, tag, true, false, true, &[]);
    let third = client.read_text_reply();
    assert_eq!(third.itt, itt);
    assert_eq!(third.byte1, FLAG_FINAL);
    assert_eq!(third.ttt, RESERVED_TAG);
    assert_eq!(third.stat_sn, 6);
    assert_eq!(third.exp_cmd_sn, 3);
    assert_eq!(third.max_cmd_sn, 130);
    assert!(!third.data.is_empty());
    assert!(third.data.len() < 512);
    combined_body.extend_from_slice(&third.data);
    let expected_total = target_name_pair_len + target_address_pair_len + unknown_pairs_len;
    assert_eq!(combined_body.len(), expected_total);
    assert_eq!(client.exp_stat_sn, 7);

    let combined = parse_text_pairs(&combined_body, true).unwrap();
    assert_eq!(combined.len(), 26);
    assert_eq!(
        combined[0],
        TextPair {
            key: "TargetName".to_owned(),
            value: TARGET.to_owned()
        }
    );
    assert_eq!(
        combined[1],
        TextPair {
            key: "TargetAddress".to_owned(),
            value: expected_address.clone()
        }
    );
    for (pair, key) in combined[2..].iter().zip(unknown_keys.iter()) {
        assert_eq!(pair.key, *key);
        assert_eq!(pair.value, "NotUnderstood");
    }

    // --- Text Request continuation: F=0 C=1, then final F=1 with same TTT ---
    let itt_a = client.alloc_itt();
    let cmd_sn = client.send_text_raw(itt_a, RESERVED_TAG, false, true, false, b"SendTar");
    assert_eq!(cmd_sn, 3);
    assert_eq!(client.cmd_sn, 4);
    let pending = client.read_text_reply();
    assert_eq!(pending.itt, itt_a);
    assert_eq!(pending.byte1, 0);
    assert_ne!(pending.ttt, RESERVED_TAG);
    assert_eq!(pending.stat_sn, 7);
    assert_eq!(pending.exp_cmd_sn, 4);
    assert_eq!(pending.max_cmd_sn, 131);
    assert!(pending.data.is_empty());
    let input_tag = pending.ttt;

    client.send_text_raw(itt_a, input_tag, true, false, true, b"gets=\0");
    let final_reply = client.read_text_reply();
    assert_eq!(final_reply.itt, itt_a);
    assert_eq!(final_reply.byte1, FLAG_FINAL);
    assert_eq!(final_reply.ttt, RESERVED_TAG);
    assert_eq!(final_reply.stat_sn, 8);
    assert_eq!(final_reply.exp_cmd_sn, 4);
    assert_eq!(final_reply.max_cmd_sn, 131);
    assert_eq!(client.exp_stat_sn, 9);
    let pairs = parse_text_pairs(&final_reply.data, true).unwrap();
    assert_eq!(
        pairs,
        vec![
            TextPair {
                key: "TargetName".to_owned(),
                value: TARGET.to_owned()
            },
            TextPair {
                key: "TargetAddress".to_owned(),
                value: expected_address.clone()
            }
        ]
    );

    // --- Continuation with a mismatched ITT is rejected ---
    let itt_b = client.alloc_itt();
    let cmd_sn = client.send_text_raw(itt_b, RESERVED_TAG, false, true, false, b"SendTar");
    assert_eq!(cmd_sn, 4);
    let pending2 = client.read_text_reply();
    assert_eq!(pending2.itt, itt_b);
    assert_eq!(pending2.byte1, 0);
    assert_ne!(pending2.ttt, RESERVED_TAG);
    assert_eq!(pending2.stat_sn, 9);
    assert_eq!(pending2.exp_cmd_sn, 5);
    assert_eq!(pending2.max_cmd_sn, 132);
    assert!(pending2.data.is_empty());
    assert_eq!(client.exp_stat_sn, 10);
    let input_tag2 = pending2.ttt;

    let itt_other = client.alloc_itt();
    assert_ne!(itt_other, itt_b);
    let mismatch = text_request(
        itt_other,
        input_tag2,
        client.cmd_sn,
        client.exp_stat_sn,
        0,
        true,
        false,
        true,
        b"gets=\0",
    );
    let reject = client.send_expect_reject(&mismatch, REJECT_INVALID_PDU_FIELD);
    assert_eq!(get_u32(&reject.bhs, 24), 10);
    assert_eq!(get_u32(&reject.bhs, 28), 5);
    assert_eq!(get_u32(&reject.bhs, 32), 132);
    assert_eq!(client.exp_stat_sn, 11);

    // --- Six invalid Text Requests, all immediate ---
    let mut rejects: Vec<Pdu> = Vec::new();
    // (a) non-zero LUN
    rejects.push(text_request(
        client.alloc_itt(),
        RESERVED_TAG,
        client.cmd_sn,
        client.exp_stat_sn,
        1,
        true,
        false,
        true,
        b"SendTargets=\0",
    ));
    // (b) reserved flag bit
    let mut reserved_flags = text_request(
        client.alloc_itt(),
        RESERVED_TAG,
        client.cmd_sn,
        client.exp_stat_sn,
        0,
        true,
        false,
        true,
        b"SendTargets=\0",
    );
    reserved_flags.bhs[1] |= 0x20;
    rejects.push(reserved_flags);
    // (c) F=1 and C=1 together
    rejects.push(text_request(
        client.alloc_itt(),
        RESERVED_TAG,
        client.cmd_sn,
        client.exp_stat_sn,
        0,
        true,
        true,
        true,
        b"SendTargets=\0",
    ));
    // (d) malformed key (space in key)
    rejects.push(text_request(
        client.alloc_itt(),
        RESERVED_TAG,
        client.cmd_sn,
        client.exp_stat_sn,
        0,
        true,
        false,
        true,
        b"bad key=value\0",
    ));
    // (e) pair without '='
    rejects.push(text_request(
        client.alloc_itt(),
        RESERVED_TAG,
        client.cmd_sn,
        client.exp_stat_sn,
        0,
        true,
        false,
        true,
        b"NoEquals\0",
    ));
    // (f) unknown, non-reserved TTT
    rejects.push(text_request(
        client.alloc_itt(),
        0x1234,
        client.cmd_sn,
        client.exp_stat_sn,
        0,
        true,
        false,
        true,
        &[],
    ));
    for (index, pdu) in rejects.iter().enumerate() {
        let expected_stat = 11 + index as u32;
        let reject = client.send_expect_reject(pdu, REJECT_INVALID_PDU_FIELD);
        assert_eq!(
            get_u32(&reject.bhs, 24),
            expected_stat,
            "reject {index} StatSN"
        );
        assert_eq!(get_u32(&reject.bhs, 28), 5, "reject {index} ExpCmdSN");
        assert_eq!(get_u32(&reject.bhs, 32), 132, "reject {index} MaxCmdSN");
    }
    assert_eq!(client.exp_stat_sn, 17);
    assert_eq!(client.cmd_sn, 5, "immediate rejects must not consume CmdSN");

    // --- Accumulated Text Request data is capped at 64 KiB ---
    let itt_big = client.alloc_itt();
    let big_payload = vec![b'K'; 65_536];
    let cmd_sn = client.send_text_raw(itt_big, RESERVED_TAG, false, true, false, &big_payload);
    assert_eq!(cmd_sn, 5);
    assert_eq!(client.cmd_sn, 6);
    let pending_big = client.read_text_reply();
    assert_eq!(pending_big.itt, itt_big);
    assert_eq!(pending_big.byte1, 0);
    assert_ne!(pending_big.ttt, RESERVED_TAG);
    assert_eq!(pending_big.stat_sn, 17);
    assert_eq!(pending_big.exp_cmd_sn, 6);
    assert_eq!(pending_big.max_cmd_sn, 133);
    assert!(pending_big.data.is_empty());
    let big_tag = pending_big.ttt;
    assert_eq!(client.exp_stat_sn, 18);

    let overflow = text_request(
        itt_big,
        big_tag,
        client.cmd_sn,
        client.exp_stat_sn,
        0,
        false,
        true,
        true,
        b"x",
    );
    let reject = client.send_expect_reject(&overflow, REJECT_PROTOCOL_ERROR);
    assert_eq!(get_u32(&reject.bhs, 24), 18);
    assert_eq!(get_u32(&reject.bhs, 28), 6);
    assert_eq!(get_u32(&reject.bhs, 32), 133);
    assert_eq!(client.exp_stat_sn, 19);

    // A fresh final Text Request with reserved TTT resets pending input.
    let pairs = client.text_request_pairs(b"SendTargets=\0");
    assert_eq!(
        pairs,
        vec![
            TextPair {
                key: "TargetName".to_owned(),
                value: TARGET.to_owned()
            },
            TextPair {
                key: "TargetAddress".to_owned(),
                value: expected_address.clone()
            }
        ]
    );
    assert_eq!(client.exp_stat_sn, 20);
    assert_eq!(client.cmd_sn, 7);

    let metrics = server.metrics();
    assert_eq!(metrics.logins, 1);
    assert_eq!(metrics.active_connections, 1);
    assert_eq!(metrics.commands_total, 19);
    assert_eq!(metrics.scsi_commands, 0);
    assert_eq!(metrics.reads, 0);
    assert_eq!(metrics.writes, 0);
    assert_eq!(metrics.protocol_errors, 8);
    assert!(
        metrics
            .last_error
            .as_deref()
            .is_some_and(|message| message
                .contains("accumulated Text Request data exceeds 64 KiB")),
        "last_error: {:?}",
        metrics.last_error
    );

    let logout = client.logout(0, false);
    assert_eq!(logout.bhs[2], LOGOUT_RESP_SUCCESS);
    client.expect_closed();
    wait_active_connections(&server, 0);
}

#[test]
fn logout_reasons_and_data_rejection() {
    let backend = MockBackend::new(16);
    let server = start_server(Arc::clone(&backend) as Arc<dyn BlockBackend>);
    let addr = server.local_addr();
    let mut client = connect_client(addr, TARGET, ClientOptions::default());
    wait_logins(&server, 1);

    // (a) A Logout Request with a data segment is rejected before CmdSN
    // handling and leaves the connection open.
    let mut bad = logout_request(
        client.alloc_itt(),
        0,
        client.cmd_sn,
        client.exp_stat_sn,
        0,
        true,
    );
    bad.data = b"extra".to_vec();
    let reject = client.send_expect_reject(&bad, REJECT_INVALID_PDU_FIELD);
    assert_eq!(get_u32(&reject.bhs, 24), 1);
    assert_eq!(get_u32(&reject.bhs, 28), 1);
    assert_eq!(get_u32(&reject.bhs, 32), 128);
    assert_eq!(client.cmd_sn, 1, "rejected logout must not consume CmdSN");
    assert_eq!(client.exp_stat_sn, 2);

    // (b) Remove-for-recovery is not supported at ERL=0: Response 2 with the
    // negotiated Time2Wait/Time2Retain and the connection stays open.
    let reply = client.logout(LOGOUT_REMOVE_FOR_RECOVERY, false);
    assert_logout_response(&reply, LOGOUT_RESP_RECOVERY_NOT_SUPPORTED, 2, 20, 2, 2, 129);
    assert_eq!(client.exp_stat_sn, 3);

    // (c) An invalid reason code yields Response 3 and keeps the connection.
    let reply = client.logout(5, false);
    assert_logout_response(&reply, LOGOUT_RESP_CLEANUP_FAILED, 0, 0, 3, 3, 130);
    assert_eq!(client.exp_stat_sn, 4);

    // (d) Close-connection succeeds, flushes best-effort and closes TCP.
    let reply = client.logout(LOGOUT_CLOSE_CONNECTION, false);
    assert_logout_response(&reply, LOGOUT_RESP_SUCCESS, 0, 0, 4, 4, 131);
    client.expect_closed();
    assert!(
        wait_until(Duration::from_secs(3), || {
            let current = server.metrics();
            current.logouts == 1 && current.active_connections == 0 && current.active_sessions == 0
        }),
        "metrics: {:?}",
        server.metrics()
    );
    assert_eq!(backend.log().flushes, 1);

    // (e) Close-session behaves the same way on a fresh connection.
    let mut client2 = connect_client(addr, TARGET, ClientOptions::default());
    wait_logins(&server, 2);
    let reply = client2.logout(LOGOUT_CLOSE_SESSION, false);
    assert_logout_response(&reply, LOGOUT_RESP_SUCCESS, 0, 0, 1, 2, 129);
    client2.expect_closed();
    assert!(
        wait_until(Duration::from_secs(3), || {
            let current = server.metrics();
            current.logouts == 2 && current.active_connections == 0 && current.active_sessions == 0
        }),
        "metrics: {:?}",
        server.metrics()
    );

    let metrics = server.metrics();
    assert_eq!(metrics.logins, 2);
    assert_eq!(metrics.logouts, 2);
    assert_eq!(metrics.commands_total, 5);
    assert_eq!(metrics.scsi_commands, 0);
    assert_eq!(metrics.protocol_errors, 1);
    assert_eq!(metrics.active_connections, 0);
    assert_eq!(metrics.active_sessions, 0);
    assert_eq!(metrics.normal_sessions, 0);

    let log = backend.log();
    assert_eq!(log.flushes, 2);
    assert!(log.reads.is_empty());
    assert!(log.writes.is_empty());
    assert!(log.unmaps.is_empty());
}

#[test]
fn tmf_functions_and_lag() {
    let backend = MockBackend::new(16);
    let server = start_server(backend);
    let addr = server.local_addr();
    let mut client = connect_client(addr, TARGET, ClientOptions::default());
    wait_logins(&server, 1);
    assert_eq!(client.exp_stat_sn, 1);
    assert_eq!(client.cmd_sn, 1);

    // (a) Immediate TMF bypasses the CmdSN window (ExpCmdSN stays 1).
    let itt = client.alloc_itt();
    let first = tmf_request(
        itt,
        TMF_ABORT_TASK_SET,
        0,
        client.cmd_sn,
        client.exp_stat_sn,
        0,
        0,
        true,
    );
    client.send(&first);
    let reply = client.read_pdu();
    assert_eq!(get_u32(&reply.bhs, 16), itt);
    assert_tmf_response(&reply, TMF_RESP_COMPLETE, 1, 1, 128);
    assert_eq!(client.exp_stat_sn, 2);

    // (b) Functions 1..=7 are supported with LUN 0.
    for (offset, function) in (1_u8..=7).enumerate() {
        let reply = client.tmf(function, 0xDEAD, 0, 0, true);
        let expected_stat = 2 + offset as u32;
        assert_tmf_response(&reply, TMF_RESP_COMPLETE, expected_stat, 1, 128);
    }
    assert_eq!(client.exp_stat_sn, 9);

    // (c) TASK REASSIGN, reserved function 0 and unknown functions are not
    // supported.
    for (offset, function) in [TMF_TASK_REASSIGN, 0_u8, 9_u8].into_iter().enumerate() {
        let reply = client.tmf(function, 0, 0, 0, true);
        let expected_stat = 9 + offset as u32;
        assert_tmf_response(&reply, TMF_RESP_NOT_SUPPORTED, expected_stat, 1, 128);
    }
    assert_eq!(client.exp_stat_sn, 12);

    // (d) Functions 1..=5 require LUN 0.
    for (offset, function) in (1_u8..=5).enumerate() {
        let reply = client.tmf(function, 0, 0, 1, true);
        let expected_stat = 12 + offset as u32;
        assert_tmf_response(&reply, TMF_RESP_LUN_NOT_FOUND, expected_stat, 1, 128);
    }
    assert_eq!(client.exp_stat_sn, 17);

    // (e) Target resets ignore the LUN field.
    for (offset, function) in [TMF_TARGET_WARM_RESET, TMF_TARGET_COLD_RESET]
        .into_iter()
        .enumerate()
    {
        let reply = client.tmf(function, 0, 0, 1, true);
        let expected_stat = 17 + offset as u32;
        assert_tmf_response(&reply, TMF_RESP_COMPLETE, expected_stat, 1, 128);
    }
    assert_eq!(client.exp_stat_sn, 19);

    // (f) ABORT TASK of an unknown task succeeds when the referenced CmdSN is
    // within the 128-command window [ExpCmdSN-127, ExpCmdSN] and reports
    // TASK NOT FOUND otherwise.
    let cases: [(u32, u8); 4] = [
        (0, TMF_RESP_COMPLETE),                 // lag = 1
        (0xFFFF_FF81, TMF_RESP_COMPLETE),       // lag = 128
        (1, TMF_RESP_TASK_NOT_FOUND),           // lag = 0
        (0xFFFF_FF80, TMF_RESP_TASK_NOT_FOUND), // lag = 129
    ];
    for (offset, (ref_cmd_sn, expected)) in cases.into_iter().enumerate() {
        let reply = client.tmf(TMF_ABORT_TASK, 0xDEAD, ref_cmd_sn, 0, true);
        let expected_stat = 19 + offset as u32;
        assert_tmf_response(&reply, expected, expected_stat, 1, 128);
    }
    assert_eq!(client.exp_stat_sn, 23);

    // (g) Reserved ITT is rejected.
    let reserved = tmf_request(
        RESERVED_TAG,
        TMF_CLEAR_ACA,
        0,
        client.cmd_sn,
        client.exp_stat_sn,
        0,
        0,
        true,
    );
    let reject = client.send_expect_reject(&reserved, REJECT_INVALID_PDU_FIELD);
    assert_eq!(get_u32(&reject.bhs, 24), 23);
    assert_eq!(get_u32(&reject.bhs, 28), 1);
    assert_eq!(get_u32(&reject.bhs, 32), 128);
    assert_eq!(client.exp_stat_sn, 24);

    // (h) A non-empty data segment is rejected before CmdSN handling.
    let itt = client.alloc_itt();
    let mut with_data = tmf_request(
        itt,
        TMF_CLEAR_ACA,
        0,
        client.cmd_sn,
        client.exp_stat_sn,
        0,
        0,
        true,
    );
    with_data.data = vec![0xAB, 0xCD];
    let reject = client.send_expect_reject(&with_data, REJECT_INVALID_PDU_FIELD);
    assert_eq!(get_u32(&reject.bhs, 24), 24);
    assert_eq!(get_u32(&reject.bhs, 28), 1);
    assert_eq!(get_u32(&reject.bhs, 32), 128);
    assert_eq!(client.exp_stat_sn, 25);

    // (i) A non-immediate TMF consumes one CmdSN.
    let reply = client.tmf(TMF_CLEAR_ACA, 0, 0, 0, false);
    assert_tmf_response(&reply, TMF_RESP_COMPLETE, 25, 2, 129);
    assert_eq!(client.exp_stat_sn, 26);
    assert_eq!(client.cmd_sn, 2);

    let metrics = server.metrics();
    assert_eq!(metrics.logins, 1);
    assert_eq!(metrics.active_connections, 1);
    assert_eq!(metrics.active_sessions, 1);
    assert_eq!(metrics.commands_total, 25);
    assert_eq!(metrics.scsi_commands, 0);
    assert_eq!(metrics.protocol_errors, 2);
}

#[test]
fn login_rejections_and_metrics() {
    let backend = MockBackend::new(16);
    let server = start_server(backend);
    let addr = server.local_addr();

    let base = format!(
        "InitiatorName={INITIATOR}\0TargetName={TARGET}\0SessionType=Normal\0\
         AuthMethod=None\0HeaderDigest=None\0DataDigest=None\0"
    );
    let without_initiator = format!(
        "TargetName={TARGET}\0SessionType=Normal\0\
         AuthMethod=None\0HeaderDigest=None\0DataDigest=None\0"
    );
    let empty_initiator = format!(
        "InitiatorName=\0TargetName={TARGET}\0SessionType=Normal\0\
         AuthMethod=None\0HeaderDigest=None\0DataDigest=None\0"
    );
    let bad_initiator = format!(
        "InitiatorName=iqn.1991-05.com.microsoft:bad name\0TargetName={TARGET}\0\
         SessionType=Normal\0AuthMethod=None\0HeaderDigest=None\0DataDigest=None\0"
    );
    let wrong_target = format!(
        "InitiatorName={INITIATOR}\0TargetName=iqn.other:target\0SessionType=Normal\0\
         AuthMethod=None\0HeaderDigest=None\0DataDigest=None\0"
    );
    let without_target = format!(
        "InitiatorName={INITIATOR}\0SessionType=Normal\0\
         AuthMethod=None\0HeaderDigest=None\0DataDigest=None\0"
    );
    let chap_only = format!(
        "InitiatorName={INITIATOR}\0TargetName={TARGET}\0SessionType=Normal\0\
         AuthMethod=CHAP\0HeaderDigest=None\0DataDigest=None\0"
    );
    let bogus_type = format!(
        "InitiatorName={INITIATOR}\0TargetName={TARGET}\0SessionType=Bogus\0\
         AuthMethod=None\0HeaderDigest=None\0DataDigest=None\0"
    );
    let header_reject = format!(
        "InitiatorName={INITIATOR}\0TargetName={TARGET}\0SessionType=Normal\0\
         AuthMethod=None\0HeaderDigest=Reject\0DataDigest=None\0"
    );

    let single_cases: [(&str, u16, u8, u8, &str, u8); 10] = [
        (without_initiator.as_str(), 0, 0, 0, "", 0x07),
        (empty_initiator.as_str(), 0, 0, 0, "", 0x07),
        (bad_initiator.as_str(), 0, 0, 0, "", 0x00),
        (wrong_target.as_str(), 0, 0, 0, "", 0x03),
        (without_target.as_str(), 0, 0, 0, "", 0x07),
        (chap_only.as_str(), 0, 0, 0, "", 0x01),
        (bogus_type.as_str(), 0, 0, 0, "", 0x09),
        (base.as_str(), 1, 0, 0, "", 0x0a),
        (base.as_str(), 0, 1, 1, "", 0x05),
        (header_reject.as_str(), 0, 0, 0, "", 0x00),
    ];
    for (text, tsih, version_max, version_min, _label, detail) in single_cases {
        let (mut stream, reply) = raw_login(
            addr,
            LOGIN_ITT,
            tsih,
            version_max,
            version_min,
            STAGE_OPERATIONAL,
            STAGE_FULL_FEATURE,
            true,
            1,
            text,
        );
        assert_login_rejection(&mut stream, &reply, detail);
    }

    // --- Multi-request stream: changing ISID mid-login is rejected (0x020b) ---
    let security = security_text(TARGET, &ClientOptions::default());
    let mut stream_a = TcpStream::connect(addr).unwrap();
    stream_a
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let first = login_request(
        LOGIN_ITT,
        ISID,
        0,
        0,
        1,
        0,
        0,
        0,
        STAGE_SECURITY,
        STAGE_OPERATIONAL,
        true,
        false,
        security.as_bytes(),
    );
    stream_a.write_all(&first.encode(false, false)).unwrap();
    let reply = read_login_response(&mut stream_a);
    assert_login_status_success(&reply);
    assert_eq!(
        get_u16(&reply.bhs, 14),
        0,
        "TSIH must be zero before the final login response"
    );
    assert_eq!(get_u32(&reply.bhs, 24), 0);
    let pairs = parse_text_pairs(&reply.data, true).unwrap();
    assert_eq!(find_last(&pairs, "TargetPortalGroupTag"), Some("1"));

    let mut other_isid = ISID;
    other_isid[5] ^= 0x01;
    let operational = operational_text(&ClientOptions::default());
    let second = login_request(
        LOGIN_ITT,
        other_isid,
        0,
        0,
        1,
        1,
        0,
        0,
        STAGE_OPERATIONAL,
        STAGE_FULL_FEATURE,
        true,
        false,
        operational.as_bytes(),
    );
    stream_a.write_all(&second.encode(false, false)).unwrap();
    let reply = read_login_response(&mut stream_a);
    assert_login_rejection(&mut stream_a, &reply, 0x0b);

    // --- Multi-request stream: changing SessionType mid-login is rejected ---
    let mut stream_b = TcpStream::connect(addr).unwrap();
    stream_b
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    stream_b.write_all(&first.encode(false, false)).unwrap();
    let reply = read_login_response(&mut stream_b);
    assert_login_status_success(&reply);
    assert_eq!(get_u32(&reply.bhs, 24), 0);

    let discovery_change = format!(
        "InitiatorName={INITIATOR}\0TargetName={TARGET}\0SessionType=Discovery\0\
         AuthMethod=None\0HeaderDigest=None\0DataDigest=None\0"
    );
    let second = login_request(
        LOGIN_ITT,
        ISID,
        0,
        0,
        1,
        1,
        0,
        0,
        STAGE_OPERATIONAL,
        STAGE_FULL_FEATURE,
        true,
        false,
        discovery_change.as_bytes(),
    );
    stream_b.write_all(&second.encode(false, false)).unwrap();
    let reply = read_login_response(&mut stream_b);
    assert_login_rejection(&mut stream_b, &reply, 0x0b);

    assert!(
        wait_until(Duration::from_secs(3), || {
            let current = server.metrics();
            current.rejected_logins == 12
                && current.active_connections == 0
                && current.active_sessions == 0
        }),
        "metrics: {:?}",
        server.metrics()
    );
    let metrics = server.metrics();
    assert_eq!(metrics.logins, 0);
    assert_eq!(metrics.logouts, 0);
    assert_eq!(metrics.rejected_logins, 12);
    assert_eq!(metrics.commands_total, 0);
    assert_eq!(
        metrics.last_error.as_deref(),
        Some("login rejected: 0x020b")
    );
    assert!(metrics.last_error_unix_ms.is_some());

    // A valid login still succeeds afterwards, and the rejection counters and
    // last error survive the successful session.
    let mut client = connect_client(addr, TARGET, ClientOptions::default());
    wait_logins(&server, 1);
    let logout = client.logout(0, false);
    assert_eq!(logout.bhs[2], LOGOUT_RESP_SUCCESS);
    client.expect_closed();
    assert!(
        wait_until(Duration::from_secs(3), || {
            let current = server.metrics();
            current.logins == 1
                && current.logouts == 1
                && current.active_connections == 0
                && current.active_sessions == 0
        }),
        "metrics: {:?}",
        server.metrics()
    );
    let metrics = server.metrics();
    assert_eq!(metrics.rejected_logins, 12);
    assert_eq!(
        metrics.last_error.as_deref(),
        Some("login rejected: 0x020b")
    );
}

#[test]
fn malformed_pdus_rejects_and_oversized_close() {
    let backend = MockBackend::new(16);
    let server = start_server(backend);
    let addr = server.local_addr();
    let mut client = connect_client(addr, TARGET, ClientOptions::default());
    wait_logins(&server, 1);
    assert_eq!(client.exp_stat_sn, 1);
    assert_eq!(client.cmd_sn, 1);

    // Nine invalid SCSI Command PDUs, all immediate (CmdSN must stay 1).
    let invalid: Vec<(Pdu, u8)> = vec![
        // (1) reserved flag bit 0x08
        (
            scsi_command(
                client.alloc_itt(),
                0,
                0,
                client.cmd_sn,
                client.exp_stat_sn,
                &cdb_test_unit_ready(),
                CMD_F | 0x08,
                true,
                &[],
            ),
            REJECT_INVALID_PDU_FIELD,
        ),
        // (2) task attribute 7 is invalid
        (
            scsi_command(
                client.alloc_itt(),
                0,
                0,
                client.cmd_sn,
                client.exp_stat_sn,
                &cdb_test_unit_ready(),
                CMD_F | 7,
                true,
                &[],
            ),
            REJECT_INVALID_PDU_FIELD,
        ),
        // (3) reserved ITT
        (
            scsi_command(
                RESERVED_TAG,
                0,
                0,
                client.cmd_sn,
                client.exp_stat_sn,
                &cdb_test_unit_ready(),
                CMD_F,
                true,
                &[],
            ),
            REJECT_INVALID_PDU_FIELD,
        ),
        // (4) neither F nor W set
        (
            scsi_command(
                client.alloc_itt(),
                0,
                0,
                client.cmd_sn,
                client.exp_stat_sn,
                &cdb_test_unit_ready(),
                0,
                true,
                &[],
            ),
            REJECT_INVALID_PDU_FIELD,
        ),
        // (5) bidirectional (R and W) command
        (
            scsi_command(
                client.alloc_itt(),
                0,
                0,
                client.cmd_sn,
                client.exp_stat_sn,
                &cdb_test_unit_ready(),
                CMD_F | CMD_R | CMD_W,
                true,
                &[],
            ),
            REJECT_INVALID_PDU_FIELD,
        ),
        // (6) EDTL without R or W
        (
            scsi_command(
                client.alloc_itt(),
                0,
                512,
                client.cmd_sn,
                client.exp_stat_sn,
                &cdb_test_unit_ready(),
                CMD_F,
                true,
                &[],
            ),
            REJECT_INVALID_PDU_FIELD,
        ),
        // (7) W without F (unsolicited Data-Out with InitialR2T=Yes)
        (
            scsi_command(
                client.alloc_itt(),
                0,
                4096,
                client.cmd_sn,
                client.exp_stat_sn,
                &cdb_write_10(0, 1, false),
                CMD_W,
                true,
                &[],
            ),
            REJECT_PROTOCOL_ERROR,
        ),
        // (8) immediate data on a non-write command
        (
            scsi_command(
                client.alloc_itt(),
                0,
                512,
                client.cmd_sn,
                client.exp_stat_sn,
                &cdb_read_10(0, 1),
                CMD_F | CMD_R,
                true,
                &[0xAA; 16],
            ),
            REJECT_PROTOCOL_ERROR,
        ),
        // (9) zero-block WRITE plans a Complete completion (consuming the power-on
        // unit attention) and rejects its unexpected immediate data.
        (
            scsi_command(
                client.alloc_itt(),
                0,
                0,
                client.cmd_sn,
                client.exp_stat_sn,
                &cdb_write_10(0, 0, false),
                CMD_F | CMD_W,
                true,
                &[1, 2, 3, 4],
            ),
            REJECT_PROTOCOL_ERROR,
        ),
    ];
    for (index, (pdu, reason)) in invalid.iter().enumerate() {
        let reject = client.send_expect_reject(pdu, *reason);
        assert_eq!(
            get_u32(&reject.bhs, 24),
            1 + index as u32,
            "reject {index} StatSN"
        );
        assert_eq!(get_u32(&reject.bhs, 28), 1, "reject {index} ExpCmdSN");
        assert_eq!(get_u32(&reject.bhs, 32), 128, "reject {index} MaxCmdSN");
    }
    assert_eq!(client.exp_stat_sn, 10);

    // (10) SCSI Data-Out without an active write.
    let stray_data_out = scsi_data_out(
        client.alloc_itt(),
        0x1234,
        client.exp_stat_sn,
        0,
        0,
        0,
        true,
        &[0x11; 16],
    );
    let reject = client.send_expect_reject(&stray_data_out, REJECT_PROTOCOL_ERROR);
    assert_eq!(get_u32(&reject.bhs, 24), 10);
    assert_eq!(get_u32(&reject.bhs, 28), 1);
    assert_eq!(get_u32(&reject.bhs, 32), 128);

    // (11) Unknown opcode.
    let mut unknown_bhs = [0_u8; 48];
    unknown_bhs[0] = 0x07;
    let unknown = Pdu::new(unknown_bhs, Vec::new());
    let reject = client.send_expect_reject(&unknown, REJECT_COMMAND_NOT_SUPPORTED);
    assert_eq!(get_u32(&reject.bhs, 24), 11);
    assert_eq!(get_u32(&reject.bhs, 28), 1);
    assert_eq!(get_u32(&reject.bhs, 32), 128);

    // (12) SNACK is rejected.
    let mut snack_bhs = [0_u8; 48];
    snack_bhs[0] = OP_SNACK;
    let snack = Pdu::new(snack_bhs, Vec::new());
    let reject = client.send_expect_reject(&snack, REJECT_SNACK_REJECT);
    assert_eq!(get_u32(&reject.bhs, 24), 12);
    assert_eq!(get_u32(&reject.bhs, 28), 1);
    assert_eq!(get_u32(&reject.bhs, 32), 128);

    // (13) Login Request during the full feature phase.
    let login_in_ffp = login_request(
        LOGIN_ITT,
        ISID,
        0,
        0,
        1,
        0,
        0,
        0,
        STAGE_OPERATIONAL,
        STAGE_FULL_FEATURE,
        true,
        false,
        &[],
    );
    let reject = client.send_expect_reject(&login_in_ffp, REJECT_PROTOCOL_ERROR);
    assert_eq!(get_u32(&reject.bhs, 24), 13);
    assert_eq!(get_u32(&reject.bhs, 28), 1);
    assert_eq!(get_u32(&reject.bhs, 32), 128);
    assert_eq!(client.exp_stat_sn, 14);
    assert_eq!(client.cmd_sn, 1);

    let metrics = server.metrics();
    assert_eq!(metrics.logins, 1);
    assert_eq!(metrics.commands_total, 10, "9 SCSI commands + 1 Data-Out");
    assert_eq!(metrics.scsi_commands, 1);
    assert_eq!(metrics.protocol_errors, 13);

    // A header claiming an oversized data segment closes the TCP connection
    // without dispatching the PDU.
    let mut oversized = [0_u8; 48];
    oversized[0] = OP_NOP_OUT;
    oversized[1] = 0x80;
    set_u24(&mut oversized, 5, 70_000);
    client.send_bytes(&oversized);
    client.expect_closed();
    assert!(
        wait_until(Duration::from_secs(3), || {
            let current = server.metrics();
            current.active_connections == 0 && current.active_sessions == 0
        }),
        "metrics: {:?}",
        server.metrics()
    );
    let metrics = server.metrics();
    assert_eq!(metrics.logins, 1);
    assert_eq!(metrics.protocol_errors, 14);
    assert_eq!(metrics.commands_total, 10);
    assert_eq!(metrics.scsi_commands, 1);
    assert!(
        metrics
            .last_error
            .as_deref()
            .is_some_and(|message| message.contains("exceeds limit")),
        "last_error: {:?}",
        metrics.last_error
    );
    let last_error_after_overflow = metrics.last_error.clone();

    // A truncated PDU followed by a half-close ends the session silently.
    let mut client2 = connect_client(addr, TARGET, ClientOptions::default());
    wait_logins(&server, 2);
    let partial = nop_out(
        client2.alloc_itt(),
        RESERVED_TAG,
        client2.cmd_sn,
        client2.exp_stat_sn,
        0,
        false,
        b"partial",
    )
    .encode(false, false);
    client2.send_bytes(&partial[..20]);
    client2.stream.shutdown(Shutdown::Write).unwrap();
    client2.expect_closed();
    assert!(
        wait_until(Duration::from_secs(3), || {
            let current = server.metrics();
            current.active_connections == 0 && current.active_sessions == 0
        }),
        "metrics: {:?}",
        server.metrics()
    );
    let metrics = server.metrics();
    assert_eq!(metrics.logins, 2);
    assert_eq!(metrics.protocol_errors, 14);
    assert_eq!(metrics.commands_total, 10);
    assert_eq!(metrics.scsi_commands, 1);
    assert_eq!(metrics.last_error, last_error_after_overflow);
}

#[test]
fn full_scsi_flow_unmap_write_same_verify_and_sense() {
    let backend = MockBackend::new(2048);
    let server = start_server(Arc::clone(&backend) as Arc<dyn BlockBackend>);
    let addr = server.local_addr();
    let mut client = connect_client(addr, TARGET, ClientOptions::default());
    wait_logins(&server, 1);

    // Consume the power-on unit attention.
    let ua = client.scsi_no_data(&cdb_test_unit_ready());
    assert_eq!(ua.status, SCSI_STATUS_CHECK_CONDITION);
    assert_eq!(ua.sense, Some((0x06, 0x29, 0x00)));
    assert_eq!(ua.stat_sn, 1);
    assert_eq!(ua.exp_cmd_sn, 2);
    assert_eq!(ua.max_cmd_sn, 129);

    // UNMAP with one descriptor (LBA 2, 10 blocks) and a 24-byte data segment.
    let mut body = vec![0_u8; 24];
    body[0..2].copy_from_slice(&22_u16.to_be_bytes());
    body[2..4].copy_from_slice(&16_u16.to_be_bytes());
    body[8..16].copy_from_slice(&2_u64.to_be_bytes());
    body[16..20].copy_from_slice(&10_u32.to_be_bytes());
    let unmap = client.scsi_write(&cdb_unmap(24), 24, &body);
    assert_eq!(unmap.status, SCSI_STATUS_GOOD);
    assert!(unmap.sense.is_none());
    assert_eq!(unmap.stat_sn, 2);
    assert_eq!(unmap.exp_cmd_sn, 2);
    assert_eq!(unmap.max_cmd_sn, 129);
    assert_eq!(unmap.exp_data_sn, 0);
    assert_eq!(unmap.residual_flags, 0);
    assert_eq!(unmap.residual_count, 0);
    assert_eq!(backend.log().unmaps, vec![(2, 10)]);
    assert_eq!(server.metrics().unmaps, 1);

    // UNMAP with an empty parameter list succeeds without a backend call.
    let unmap_empty = client.scsi_no_data(&cdb_unmap(0));
    assert_eq!(unmap_empty.status, SCSI_STATUS_GOOD);
    assert_eq!(unmap_empty.stat_sn, 3);
    assert_eq!(unmap_empty.exp_cmd_sn, 3);
    assert_eq!(unmap_empty.max_cmd_sn, 130);
    assert_eq!(server.metrics().unmaps, 2);
    assert_eq!(backend.log().unmaps, vec![(2, 10)]);

    // WRITE SAME(10): replicate one block across two blocks.
    let pattern = vec![0x9A_u8; 4096];
    let write_same = client.scsi_write(&cdb_write_same_10(0, 3, 2), 4096, &pattern);
    assert_eq!(write_same.status, SCSI_STATUS_GOOD);
    assert_eq!(write_same.stat_sn, 4);
    assert_eq!(write_same.exp_cmd_sn, 3);
    assert_eq!(write_same.max_cmd_sn, 130);
    assert_eq!(write_same.exp_data_sn, 0);
    assert!(write_same.r2ts.is_empty());
    assert_eq!(backend.log().writes, vec![(3, 2, false, 8192)]);

    // Read both blocks back.
    let readback = client.scsi_read(&cdb_read_10(3, 2), 8192);
    assert_eq!(readback.status, SCSI_STATUS_GOOD);
    assert_eq!(readback.data, vec![0x9A_u8; 8192]);
    assert_eq!(readback.stat_sn, 5);
    assert_eq!(readback.exp_cmd_sn, 4);
    assert_eq!(readback.max_cmd_sn, 131);

    // WRITE SAME(16) with NDOB and UNMAP unmaps 1300 blocks in 1024-block cuts.
    let write_same_unmap = client.scsi_no_data(&cdb_write_same_16(0x09, 0, 1300));
    assert_eq!(write_same_unmap.status, SCSI_STATUS_GOOD);
    assert_eq!(write_same_unmap.stat_sn, 6);
    assert_eq!(write_same_unmap.exp_cmd_sn, 5);
    assert_eq!(write_same_unmap.max_cmd_sn, 132);
    assert_eq!(backend.log().unmaps, vec![(2, 10), (0, 1024), (1024, 276)]);
    assert_eq!(
        server.metrics().unmaps,
        2,
        "WRITE SAME UNMAP must not count as an UNMAP command"
    );

    // VERIFY(10) without BYTCHK reads and discards three blocks.
    let verify = client.scsi_no_data(&cdb_verify_10(0, 1, 3));
    assert_eq!(verify.status, SCSI_STATUS_GOOD);
    assert_eq!(verify.stat_sn, 7);
    assert_eq!(verify.exp_cmd_sn, 6);
    assert_eq!(verify.max_cmd_sn, 133);
    assert_eq!(backend.log().reads, vec![(3, 2), (1, 3)]);

    // VERIFY(10) with BYTCHK compares the supplied data.
    let expected = backend.data_range(1, 2);
    let verify_ok = client.scsi_write(&cdb_verify_10(0x02, 1, 2), 8192, &expected);
    assert_eq!(verify_ok.status, SCSI_STATUS_GOOD);
    assert!(verify_ok.sense.is_none());
    assert_eq!(verify_ok.stat_sn, 8);
    assert_eq!(verify_ok.exp_cmd_sn, 6);
    assert_eq!(verify_ok.max_cmd_sn, 133);

    // A mismatch yields CHECK CONDITION / MISCOMPARE.
    let mut wrong = expected.clone();
    wrong[0] ^= 0xFF;
    let verify_bad = client.scsi_write(&cdb_verify_10(0x02, 1, 2), 8192, &wrong);
    assert_eq!(verify_bad.status, SCSI_STATUS_CHECK_CONDITION);
    assert_eq!(verify_bad.sense, Some((0x0E, 0x1D, 0x00)));
    assert_eq!(verify_bad.stat_sn, 9);
    assert_eq!(verify_bad.exp_cmd_sn, 6);
    assert_eq!(verify_bad.max_cmd_sn, 133);
    assert_eq!(backend.log().reads, vec![(3, 2), (1, 3), (1, 2), (1, 2)]);

    // REQUEST SENSE reports the stored MISCOMPARE sense data and clears it.
    let sense_reply = client.scsi_read(&cdb_request_sense(18), 18);
    assert_eq!(sense_reply.status, SCSI_STATUS_GOOD);
    assert_eq!(sense_reply.data.len(), 18);
    assert_eq!(sense_reply.data[0], 0x70);
    assert_eq!(sense_reply.data[2], 0x0E);
    assert_eq!(sense_reply.data[7], 0x0A);
    assert_eq!(sense_reply.data[12], 0x1D);
    assert_eq!(sense_reply.data[13], 0x00);
    assert_eq!(sense_reply.stat_sn, 10);
    assert_eq!(sense_reply.exp_cmd_sn, 7);
    assert_eq!(sense_reply.max_cmd_sn, 134);

    // MODE SELECT(10) consumes its parameter data and succeeds.
    let mode_select = client.scsi_write(&cdb_mode_select_10(12), 12, &[0_u8; 12]);
    assert_eq!(mode_select.status, SCSI_STATUS_GOOD);
    assert_eq!(mode_select.stat_sn, 11);
    assert_eq!(mode_select.exp_cmd_sn, 7);
    assert_eq!(mode_select.max_cmd_sn, 134);

    // SYNCHRONIZE CACHE(10) flushes the backend.
    let sync = client.scsi_no_data(&cdb_sync_cache_10());
    assert_eq!(sync.status, SCSI_STATUS_GOOD);
    assert_eq!(sync.stat_sn, 12);
    assert_eq!(sync.exp_cmd_sn, 8);
    assert_eq!(sync.max_cmd_sn, 135);

    let metrics = server.metrics();
    assert_eq!(metrics.logins, 1);
    assert_eq!(metrics.commands_total, 12);
    assert_eq!(metrics.scsi_commands, 12);
    assert_eq!(metrics.reads, 1);
    assert_eq!(metrics.bytes_read, 8192);
    assert_eq!(metrics.writes, 2);
    assert_eq!(metrics.bytes_written, 4096);
    assert_eq!(metrics.flushes, 1);
    assert_eq!(metrics.unmaps, 2);
    assert_eq!(metrics.protocol_errors, 0);
    assert_eq!(metrics.last_error, None);

    let log = backend.log();
    assert_eq!(log.reads, vec![(3, 2), (1, 3), (1, 2), (1, 2)]);
    assert_eq!(log.writes, vec![(3, 2, false, 8192)]);
    assert_eq!(log.flushes, 1);
    assert_eq!(log.unmaps, vec![(2, 10), (0, 1024), (1024, 276)]);
}

#[test]
fn max_connections_and_shutdown() {
    let server = IscsiServer::start(
        ServerConfig {
            bind_addr: "127.0.0.1:0".parse().unwrap(),
            target_name: TARGET.to_owned(),
            max_connections: 1,
        },
        MockBackend::new(16),
    )
    .unwrap();
    let addr = server.local_addr();

    let mut first = connect_client(addr, TARGET, ClientOptions::default());
    wait_logins(&server, 1);
    let metrics = server.metrics();
    assert_eq!(metrics.logins, 1);
    assert_eq!(metrics.active_connections, 1);
    assert_eq!(metrics.active_sessions, 1);
    assert_eq!(metrics.normal_sessions, 1);

    // A second connection over the limit is closed immediately and logged.
    let mut second = TcpStream::connect(addr).unwrap();
    second
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    assert_stream_closed(&mut second);
    assert!(
        wait_until(Duration::from_secs(3), || {
            server
                .metrics()
                .last_error
                .as_deref()
                .is_some_and(|message| message.contains("connection limit 1 reached"))
        }),
        "last_error: {:?}",
        server.metrics().last_error
    );
    assert_eq!(
        server.metrics().logins,
        1,
        "rejected connection must not log in"
    );
    assert_eq!(server.metrics().active_connections, 1);

    // Releasing the first connection frees the slot for a new one.
    let logout = first.logout(0, false);
    assert_eq!(logout.bhs[2], LOGOUT_RESP_SUCCESS);
    first.expect_closed();
    assert!(
        wait_until(Duration::from_secs(3), || {
            let current = server.metrics();
            current.logouts == 1 && current.active_connections == 0 && current.active_sessions == 0
        }),
        "metrics: {:?}",
        server.metrics()
    );
    // Allow the accept loop to prune the finished connection handle.
    thread::sleep(Duration::from_millis(150));

    let mut third = connect_client(addr, TARGET, ClientOptions::default());
    wait_logins(&server, 2);
    let pong = third.nop_ping(b"after-reconnect", false);
    assert_eq!(pong.data, b"after-reconnect");
    assert_eq!(get_u32(&pong.bhs, 24), 1);
    assert_eq!(get_u32(&pong.bhs, 28), 2);
    assert_eq!(get_u32(&pong.bhs, 32), 129);

    // Shutdown terminates the accept thread and every active session.
    server.shutdown();
    third.expect_closed();
    let metrics = server.metrics();
    assert_eq!(metrics.active_connections, 0);
    assert_eq!(metrics.active_sessions, 0);
    assert_eq!(metrics.normal_sessions, 0);
    assert_eq!(metrics.logins, 2);
    assert_eq!(metrics.logouts, 1);
    // Shutdown is idempotent.
    server.shutdown();
    server.shutdown();
}
