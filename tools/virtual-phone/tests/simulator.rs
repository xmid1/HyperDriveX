#![allow(clippy::unwrap_used)]

use std::fs;
use std::io::BufReader;
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine as _;
use hyperdrive_control_api::{
    read_json_message, write_json_line, AuthRequest, AuthResponse, ConnectResult,
    ConnectionSummary, ControlCommand, ControlRequest, ControlResponse, PairResult,
    PairedServerSummary, RemoteFlushResult, RemoteReadResult, RemoteUnmapResult, RemoteWriteResult,
    StatusReport, MAX_AUTH_LINE_BYTES, MAX_CONTROL_LINE_BYTES,
};
use hyperdrive_secure_transport::{
    connect_client, pair_as_client, DeviceIdentity, PairingOffer, PairingStatus, TlsClient,
};
use hyperdrive_virtual_phone::{
    auto_pair_and_connect, default_control_token_path, format_paired_clients,
    is_valid_control_token, parse_paired_clients, read_control_token, verify_remote_io,
    VirtualPhone, VirtualPhoneConfig,
};

static NEXT_ID: AtomicU64 = AtomicU64::new(0);

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(name: &str) -> Self {
        let base = std::env::temp_dir().join("hyperdrive-virtual-phone-tests");
        fs::create_dir_all(&base).unwrap();
        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        let path = base.join(format!("{name}-{}-{id}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn test_config(dir: &Path) -> VirtualPhoneConfig {
    let mut config = VirtualPhoneConfig::new(dir);
    config.bind_addr = "127.0.0.1:0".parse().unwrap();
    config.capacity_blocks = VirtualPhoneConfig::capacity_blocks_from_mib(2).unwrap();
    config.journal_bytes = 256 * 1024;
    config.checkpoint_bytes = 64 * 1024;
    config
}

fn connect_tls(
    identity: &DeviceIdentity,
    server_fingerprint: [u8; 32],
    endpoint: &str,
) -> hyperdrive_secure_transport::ClientStream {
    let tls_client = TlsClient::new_pinned(identity, server_fingerprint).unwrap();
    let tcp = TcpStream::connect(endpoint).unwrap();
    tcp.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    tcp.set_write_timeout(Some(Duration::from_secs(5))).unwrap();
    connect_client(&tls_client, tcp).unwrap()
}

fn wait_for(timeout: Duration, mut condition: impl FnMut() -> bool) {
    let start = Instant::now();
    while !condition() {
        assert!(start.elapsed() < timeout, "condition timed out");
        thread::sleep(Duration::from_millis(10));
    }
}

fn sample_connection() -> ConnectionSummary {
    ConnectionSummary {
        server_id: "server-123".to_owned(),
        endpoint: "127.0.0.1:5000".to_owned(),
        session_id: 7,
        server_name: "Virtual Phone".to_owned(),
        block_size: 4096,
        total_blocks: 16,
        allocated_blocks: 0,
        max_request_blocks: 256,
        max_inflight: 16,
        read_only: false,
        trim_allowed: true,
        session_state: "active".to_owned(),
    }
}

fn spawn_fake_pair_server(expected_token: String) -> (String, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap().to_string();
    let handle = thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        let mut writer = stream;

        let auth: AuthRequest = read_json_message(&mut reader, MAX_AUTH_LINE_BYTES).unwrap();
        assert_eq!(auth.token, expected_token);
        write_json_line(
            &mut writer,
            &AuthResponse {
                ok: true,
                service: Some("hyperdrive-service".to_owned()),
                version: Some("0.1.0".to_owned()),
                error: None,
            },
        )
        .unwrap();

        let pair_request: ControlRequest =
            read_json_message(&mut reader, MAX_CONTROL_LINE_BYTES).unwrap();
        assert_eq!(pair_request.id, 1);
        assert_eq!(
            pair_request.command,
            ControlCommand::Pair {
                offer: "HDX1:test-offer".to_owned(),
                name: Some("Virtual Phone".to_owned()),
            }
        );
        let pair_result = PairResult {
            server: PairedServerSummary {
                server_id: "server-123".to_owned(),
                name: "Virtual Phone".to_owned(),
                endpoint: "127.0.0.1:5000".to_owned(),
                fingerprint: "ab".repeat(32),
                paired_at_ms: 1_000,
                last_connected_ms: None,
            },
        };
        write_json_line(
            &mut writer,
            &ControlResponse {
                id: pair_request.id,
                ok: true,
                result: Some(serde_json::to_value(pair_result).unwrap()),
                error: None,
            },
        )
        .unwrap();

        let connect_request: ControlRequest =
            read_json_message(&mut reader, MAX_CONTROL_LINE_BYTES).unwrap();
        assert_eq!(connect_request.id, 2);
        assert_eq!(
            connect_request.command,
            ControlCommand::Connect {
                server_id: "server-123".to_owned(),
            }
        );
        let connect_result = ConnectResult {
            connection: sample_connection(),
        };
        write_json_line(
            &mut writer,
            &ControlResponse {
                id: connect_request.id,
                ok: true,
                result: Some(serde_json::to_value(connect_result).unwrap()),
                error: None,
            },
        )
        .unwrap();
    });
    (addr, handle)
}

fn spawn_fake_io_server(token: String) -> (String, thread::JoinHandle<Vec<ControlCommand>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap().to_string();
    let status_addr = addr.clone();
    let handle = thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        let mut writer = stream;

        let auth: AuthRequest = read_json_message(&mut reader, MAX_AUTH_LINE_BYTES).unwrap();
        assert_eq!(auth.token, token);
        write_json_line(
            &mut writer,
            &AuthResponse {
                ok: true,
                service: Some("hyperdrive-service".to_owned()),
                version: Some("0.1.0".to_owned()),
                error: None,
            },
        )
        .unwrap();

        let mut stored = vec![0_u8; 4096];
        let mut seen = Vec::new();
        while let Ok(request) =
            read_json_message::<_, ControlRequest>(&mut reader, MAX_CONTROL_LINE_BYTES)
        {
            seen.push(request.command.clone());
            let result = match &request.command {
                ControlCommand::Status => {
                    let report = StatusReport {
                        service_version: "0.1.0".to_owned(),
                        abi_version: 1,
                        data_dir: "test-data".to_owned(),
                        control_addr: status_addr.clone(),
                        identity_fingerprint: "ab".repeat(32),
                        identity_device_id: "cd".repeat(16),
                        paired_servers: Vec::new(),
                        connection: Some(sample_connection()),
                        ..StatusReport::default()
                    };
                    serde_json::to_value(report).unwrap()
                }
                ControlCommand::RemoteWrite { lba, data, fua } => {
                    assert_eq!(*lba, 15);
                    assert!(*fua);
                    let bytes = BASE64.decode(data.as_bytes()).unwrap();
                    assert_eq!(bytes.len(), 4096);
                    assert!(bytes.iter().any(|byte| *byte != 0));
                    let block_count = u32::try_from(bytes.len() / 4096).unwrap();
                    stored = bytes;
                    serde_json::to_value(RemoteWriteResult {
                        lba: *lba,
                        block_count,
                        fua: *fua,
                    })
                    .unwrap()
                }
                ControlCommand::RemoteFlush { transaction_id } => {
                    assert_eq!(*transaction_id, Some(1));
                    serde_json::to_value(RemoteFlushResult {
                        committed_sequence: 42,
                    })
                    .unwrap()
                }
                ControlCommand::RemoteRead { lba, block_count } => {
                    assert_eq!(*lba, 15);
                    assert_eq!(*block_count, 1);
                    serde_json::to_value(RemoteReadResult {
                        lba: *lba,
                        block_count: *block_count,
                        data: BASE64.encode(&stored),
                        byte_len: stored.len(),
                    })
                    .unwrap()
                }
                ControlCommand::RemoteUnmap { lba, block_count } => {
                    assert_eq!(*lba, 15);
                    assert_eq!(*block_count, 1);
                    stored.fill(0);
                    serde_json::to_value(RemoteUnmapResult {
                        lba: *lba,
                        block_count: *block_count,
                        unmapped_blocks: u64::from(*block_count),
                    })
                    .unwrap()
                }
                other => panic!("unexpected control command: {other:?}"),
            };
            write_json_line(
                &mut writer,
                &ControlResponse {
                    id: request.id,
                    ok: true,
                    result: Some(result),
                    error: None,
                },
            )
            .unwrap();
        }
        seen
    });
    (addr, handle)
}

#[test]
fn encrypted_store_persists_identity_key_uuid_and_refuses_regeneration() {
    let temp = TempDir::new("encrypted");
    let dir = temp.path();
    let phone = VirtualPhone::start(test_config(dir)).unwrap();
    let first = phone.info().clone();
    assert!(first.store_encrypted);
    assert_eq!(first.store_format_version, 2);
    assert!(first.key_epoch.is_some());
    assert_eq!(first.capacity_blocks, 512);
    assert_eq!(first.capacity_bytes, 512 * 4096);
    assert_eq!(first.device_name, "HyperDrive Mobile");
    assert!(first.trim_allowed);
    let paths = phone.paths().clone();
    assert!(paths.identity_file().is_file());
    assert!(paths.disk_uuid_file().is_file());
    assert_eq!(fs::read(paths.volume_key_file()).unwrap().len(), 32);
    assert!(paths.store_file().is_file());
    let disk_uuid_before = fs::read(paths.disk_uuid_file()).unwrap();
    let volume_key_before = fs::read(paths.volume_key_file()).unwrap();
    phone.shutdown().unwrap();

    let reopened = VirtualPhone::start(test_config(dir)).unwrap();
    assert_eq!(reopened.info().device_id, first.device_id);
    assert_eq!(reopened.info().server_fingerprint, first.server_fingerprint);
    assert_eq!(reopened.info().serial, first.serial);
    assert_eq!(reopened.info().key_epoch, first.key_epoch);
    assert_eq!(reopened.info().store_format_version, 2);
    assert_eq!(fs::read(paths.disk_uuid_file()).unwrap(), disk_uuid_before);
    assert_eq!(
        fs::read(paths.volume_key_file()).unwrap(),
        volume_key_before
    );
    reopened.shutdown().unwrap();

    let mut wrong_mode = test_config(dir);
    wrong_mode.plaintext = true;
    let error = VirtualPhone::start(wrong_mode).err().unwrap().to_string();
    assert!(error.contains("--plaintext"), "{error}");

    for (name, path) in [
        ("identity.bundle", paths.identity_file()),
        ("disk.uuid", paths.disk_uuid_file()),
        ("volume.key", paths.volume_key_file()),
    ] {
        let saved = fs::read(&path).unwrap();
        fs::remove_file(&path).unwrap();
        let error = VirtualPhone::start(test_config(dir))
            .err()
            .unwrap()
            .to_string();
        assert!(error.contains("refusing to generate"), "{name}: {error}");
        if name == "volume.key" {
            assert!(error.contains("--plaintext"), "{name}: {error}");
        }
        assert!(!path.exists(), "{name} must not be regenerated");
        fs::write(&path, saved).unwrap();
    }

    let final_phone = VirtualPhone::start(test_config(dir)).unwrap();
    assert_eq!(final_phone.info().device_id, first.device_id);
    final_phone.shutdown().unwrap();
}

#[test]
fn plaintext_store_uses_format_v1_without_volume_key() {
    let temp = TempDir::new("plaintext");
    let dir = temp.path();
    let mut config = test_config(dir);
    config.plaintext = true;
    let phone = VirtualPhone::start(config.clone()).unwrap();
    let first = phone.info().clone();
    assert!(!first.store_encrypted);
    assert_eq!(first.store_format_version, 1);
    assert_eq!(first.key_epoch, None);
    let paths = phone.paths().clone();
    assert!(!paths.volume_key_file().exists());
    assert!(paths.identity_file().is_file());
    assert!(paths.disk_uuid_file().is_file());
    phone.shutdown().unwrap();

    let reopened = VirtualPhone::start(config.clone()).unwrap();
    assert_eq!(reopened.info().device_id, first.device_id);
    assert_eq!(reopened.info().server_fingerprint, first.server_fingerprint);
    assert_eq!(reopened.info().store_format_version, 1);
    reopened.shutdown().unwrap();

    let error = VirtualPhone::start(test_config(dir))
        .err()
        .unwrap()
        .to_string();
    assert!(error.contains("--plaintext"), "{error}");

    fs::write(paths.volume_key_file(), [0x42_u8; 32]).unwrap();
    let error = VirtualPhone::start(test_config(dir))
        .err()
        .unwrap()
        .to_string();
    assert!(error.contains("plaintext block store"), "{error}");
    assert!(error.contains("--plaintext"), "{error}");
    fs::remove_file(paths.volume_key_file()).unwrap();

    let final_phone = VirtualPhone::start(config).unwrap();
    assert_eq!(final_phone.info().device_id, first.device_id);
    final_phone.shutdown().unwrap();
}

#[test]
fn paired_client_fingerprints_persist_across_restart() {
    let temp = TempDir::new("paired-persistence");
    let dir = temp.path();
    let mut phone = VirtualPhone::start(test_config(dir)).unwrap();
    let client_identity = DeviceIdentity::generate().unwrap();
    let offer_code = phone.issue_pairing_offer().unwrap();
    let offer = PairingOffer::decode(offer_code.code()).unwrap();
    let mut stream = connect_tls(
        &client_identity,
        *offer.server_fingerprint(),
        offer.endpoint(),
    );
    let status = pair_as_client(&mut stream, offer.token()).unwrap();
    assert_eq!(status, PairingStatus::Accepted);
    drop(stream);
    wait_for(Duration::from_secs(3), || {
        phone.snapshot().total_pairings == 1
    });
    assert_eq!(phone.snapshot().paired_clients, 1);
    let newly = phone.sync_paired_clients().unwrap();
    assert_eq!(newly, vec![*client_identity.fingerprint()]);
    let expected = format!("{}\n", hex::encode(client_identity.fingerprint()));
    assert_eq!(
        fs::read_to_string(phone.paths().paired_clients_file()).unwrap(),
        expected
    );
    assert!(phone.sync_paired_clients().unwrap().is_empty());
    phone.clear_pairing_offer().unwrap();
    assert!(!phone.paths().pairing_offer_file().exists());
    assert!(!phone.snapshot().pairing_active);
    let device_id = phone.info().device_id.clone();
    phone.shutdown().unwrap();

    let mut reopened = VirtualPhone::start(test_config(dir)).unwrap();
    assert_eq!(reopened.info().device_id, device_id);
    assert_eq!(reopened.snapshot().paired_clients, 1);
    assert_eq!(
        reopened.paired_fingerprints(),
        vec![*client_identity.fingerprint()]
    );
    assert_eq!(
        fs::read_to_string(reopened.paths().paired_clients_file()).unwrap(),
        expected
    );
    assert_eq!(
        reopened.sync_paired_clients().unwrap(),
        Vec::<[u8; 32]>::new()
    );
    reopened.shutdown().unwrap();
}

#[test]
fn pairing_offer_file_refreshes_and_clears() {
    let temp = TempDir::new("offer-refresh");
    let dir = temp.path();
    let mut phone = VirtualPhone::start(test_config(dir)).unwrap();
    let client_identity = DeviceIdentity::generate().unwrap();
    let first = phone.issue_pairing_offer().unwrap();
    assert!(first.code().starts_with("HDX1:"));
    assert_eq!(first.endpoint, format!("127.0.0.1:{}", phone.port()));
    assert_eq!(phone.offer_expires_at_ms(), Some(first.expires_at_ms));
    assert!(!phone.offer_needs_refresh_now().unwrap());
    let offer_file = phone.paths().pairing_offer_file();
    assert_eq!(
        fs::read_to_string(&offer_file).unwrap(),
        format!("{}\n", first.code())
    );
    assert!(phone.snapshot().pairing_active);
    let debug = format!("{first:?}");
    assert!(!debug.contains(first.code()));
    assert!(debug.contains("<redacted>"));

    let first_decoded = PairingOffer::decode(first.code()).unwrap();
    let second = phone.issue_pairing_offer().unwrap();
    assert_ne!(first.code(), second.code());
    assert_eq!(
        fs::read_to_string(&offer_file).unwrap(),
        format!("{}\n", second.code())
    );
    assert_eq!(phone.offer_expires_at_ms(), Some(second.expires_at_ms));
    let second_decoded = PairingOffer::decode(second.code()).unwrap();
    assert_eq!(second_decoded.expires_at_ms(), second.expires_at_ms);
    assert_eq!(second.endpoint, format!("127.0.0.1:{}", phone.port()));

    let mut stream = connect_tls(
        &client_identity,
        *first_decoded.server_fingerprint(),
        first_decoded.endpoint(),
    );
    assert_eq!(
        pair_as_client(&mut stream, first_decoded.token()).unwrap(),
        PairingStatus::InvalidToken
    );
    drop(stream);
    wait_for(Duration::from_secs(3), || {
        phone.snapshot().failed_connections >= 1
    });

    phone.clear_pairing_offer().unwrap();
    assert!(!offer_file.exists());
    assert_eq!(phone.offer_expires_at_ms(), None);
    assert!(!phone.offer_needs_refresh_now().unwrap());
    assert!(!phone.snapshot().pairing_active);
    phone.shutdown().unwrap();
}

#[test]
fn malformed_or_zero_paired_clients_rejected_before_creating_files() {
    let cases = [
        ("short", "abcd\n".to_owned()),
        ("uppercase", format!("{}\n", "A".repeat(64))),
        ("zero", format!("{}\n", "0".repeat(64))),
        ("mixed", format!("{}\nnot-a-fingerprint\n", "ab".repeat(32))),
    ];
    for (name, contents) in cases {
        let temp = TempDir::new(&format!("malformed-paired-{name}"));
        let dir = temp.path();
        let paired_path = dir.join("paired_clients.txt");
        fs::write(&paired_path, &contents).unwrap();
        let error = VirtualPhone::start(test_config(dir))
            .err()
            .unwrap()
            .to_string();
        assert!(error.contains("paired_clients.txt"), "{name}: {error}");
        assert_eq!(fs::read_to_string(&paired_path).unwrap(), contents);
        assert!(!dir.join("identity.bundle").exists(), "{name}: identity");
        assert!(!dir.join("disk.uuid").exists(), "{name}: disk uuid");
        assert!(!dir.join("volume.key").exists(), "{name}: volume key");
        assert!(!dir.join("storage").exists(), "{name}: storage dir");
        assert!(!dir.join("pairing_offer.txt").exists(), "{name}: offer");
    }

    let fingerprint = [0x11_u8; 32];
    let parsed = parse_paired_clients(&format!(
        "{}\n\n{}\n",
        hex::encode(fingerprint),
        hex::encode(fingerprint)
    ))
    .unwrap();
    assert_eq!(parsed, vec![fingerprint]);
    assert_eq!(
        format_paired_clients(&parsed),
        format!("{}\n", hex::encode(fingerprint))
    );
    assert_eq!(
        parse_paired_clients("  \n\n").unwrap(),
        Vec::<[u8; 32]>::new()
    );
}

#[test]
fn auto_pair_and_connect_uses_control_api() {
    let token = "cd".repeat(32);
    let (addr, handle) = spawn_fake_pair_server(token.clone());
    let outcome = auto_pair_and_connect(
        &addr,
        &token,
        "HDX1:test-offer",
        "Virtual Phone",
        Duration::from_secs(2),
    )
    .unwrap();
    assert_eq!(outcome.server.server_id, "server-123");
    assert_eq!(outcome.server.name, "Virtual Phone");
    assert_eq!(outcome.connection.session_id, 7);
    assert_eq!(outcome.connection.total_blocks, 16);
    handle.join().unwrap();
}

#[test]
fn verify_remote_io_roundtrip_uses_control_api() {
    let token = "ef".repeat(32);
    let (addr, handle) = spawn_fake_io_server(token.clone());
    let report = verify_remote_io(&addr, &token).unwrap();
    assert_eq!(report.lba, 15);
    assert_eq!(report.block_size, 4096);
    assert_eq!(report.block_count, 1);
    assert_eq!(report.write_committed_sequence, 42);
    assert_eq!(report.unmapped_blocks, 1);
    let seen = handle.join().unwrap();
    assert_eq!(seen.len(), 6);
    assert_eq!(seen[0], ControlCommand::Status);
    assert!(matches!(
        seen[1],
        ControlCommand::RemoteWrite {
            lba: 15,
            fua: true,
            ..
        }
    ));
    assert_eq!(
        seen[2],
        ControlCommand::RemoteFlush {
            transaction_id: Some(1)
        }
    );
    assert_eq!(
        seen[3],
        ControlCommand::RemoteRead {
            lba: 15,
            block_count: 1
        }
    );
    assert_eq!(
        seen[4],
        ControlCommand::RemoteUnmap {
            lba: 15,
            block_count: 1
        }
    );
    assert_eq!(
        seen[5],
        ControlCommand::RemoteRead {
            lba: 15,
            block_count: 1
        }
    );
}

#[test]
fn control_token_validation_and_resolution() {
    let valid = "ab".repeat(32);
    assert!(is_valid_control_token(&valid));
    assert!(is_valid_control_token(&"AB".repeat(32)));
    assert!(!is_valid_control_token(&"ab".repeat(31)));
    assert!(!is_valid_control_token(&"ag".repeat(32)));
    assert!(!is_valid_control_token(""));

    let temp = TempDir::new("control-token");
    let dir = temp.path();
    let token_path = dir.join("control.token");
    fs::write(&token_path, format!("  {valid}\n")).unwrap();
    let token = read_control_token(&token_path).unwrap();
    assert_eq!(token.as_str(), valid);

    let missing = dir.join("missing.token");
    let error = read_control_token(&missing).err().unwrap().to_string();
    assert!(error.contains("cannot read control token"), "{error}");

    let invalid_path = dir.join("invalid.token");
    fs::write(&invalid_path, "not-a-valid-token").unwrap();
    let error = read_control_token(&invalid_path).err().unwrap().to_string();
    assert!(error.contains("64 hexadecimal characters"), "{error}");

    assert_eq!(
        default_control_token_path(Some(dir)),
        dir.join("control.token")
    );
    let expected_default =
        hyperdrive_control_api::control_token_path(&hyperdrive_control_api::default_data_dir());
    assert_eq!(default_control_token_path(None), expected_default);
}
