#![allow(clippy::unwrap_used)]

use std::fs;
use std::net::{Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, TryRecvError};
use std::thread;
use std::time::{Duration, Instant};

use hyperdrive_android_transport::{TransportConfig, TransportServer};
use hyperdrive_secure_transport::DeviceIdentity;

use super::*;

static NEXT_ID: AtomicU64 = AtomicU64::new(0);

struct TestFile {
    path: PathBuf,
}

impl TestFile {
    fn new(name: &str) -> Self {
        let directory = std::env::temp_dir().join("hyperdrive-jni-unit-tests");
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

fn config() -> NativeOpenConfig {
    NativeOpenConfig {
        create: true,
        capacity_blocks: 16,
        journal_bytes: 256 * 1024,
        checkpoint_bytes: 64 * 1024,
        disk_uuid: *b"hyperdrive-jni-1",
        server_nonce: [0x22; 16],
        session_id: 0x1234_5678_9abc_def0,
        device_name: "Test Phone".to_owned(),
        max_request_blocks: 8,
        read_only: false,
        allow_trim: false,
    }
}

fn wait_until(mut condition: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !condition() {
        assert!(
            Instant::now() < deadline,
            "condition not met before timeout"
        );
        thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn catch_panic_formats_payloads_and_preserves_normal_values() {
    let static_error: Result<(), String> = catch_panic(|| panic!("static boom"));
    assert_eq!(static_error.unwrap_err(), "native panic: static boom");

    let owned = String::from("owned boom");
    let owned_error: Result<(), String> = catch_panic(move || panic!("{owned}"));
    assert_eq!(owned_error.unwrap_err(), "native panic: owned boom");

    let boxed_error: Result<(), String> =
        catch_panic(|| std::panic::panic_any(String::from("boxed boom")));
    assert_eq!(boxed_error.unwrap_err(), "native panic: boxed boom");

    let non_string: Result<(), String> = catch_panic(|| std::panic::panic_any(42_u32));
    assert_eq!(
        non_string.unwrap_err(),
        "native panic: non-string panic payload"
    );

    assert_eq!(catch_panic(|| 7_u32).unwrap(), 7);
}

#[test]
fn encrypted_open_rejects_bad_key_length_before_touching_path() {
    let file = TestFile::new("bad-volume-key");
    for key in [Vec::new(), vec![0xab; 31], vec![0xcd; 33]] {
        let error = NativeHost::open_encrypted(file.path(), config(), &key)
            .expect_err("mis-sized volume key must be rejected");
        let message = error.to_string();
        assert_eq!(message, "invalid argument: volume key must be 32 bytes");
        assert!(!message.contains("171"));
        assert!(!message.contains("205"));
        assert!(matches!(
            error,
            NativeError::InvalidArgument("volume key must be 32 bytes")
        ));
        assert!(!file.path().exists(), "path must not be touched");
    }
}

#[test]
fn close_blocks_on_lifecycle_and_removes_transports_inserted_during_race() {
    let file = TestFile::new("lifecycle-race");
    let host = NativeHost::open(file.path(), config()).unwrap();
    let handle = insert_host(host).unwrap();
    let entry = host_entry(handle).unwrap();

    let lifecycle = entry.lifecycle.lock().unwrap();
    let (sender, receiver) = mpsc::channel();
    let closer = thread::spawn(move || {
        sender
            .send(remove_host(handle).map_err(|error| error.to_string()))
            .unwrap();
    });

    wait_until(
        || matches!(host_entry(handle), Err(NativeError::UnknownHandle(id)) if id == handle),
    );
    assert!(matches!(receiver.try_recv(), Err(TryRecvError::Empty)));

    let identity = DeviceIdentity::generate().unwrap();
    let server_host = entry.host.lock().unwrap().server_host();
    let config = TransportConfig {
        bind_addr: SocketAddr::from((Ipv4Addr::LOCALHOST, 0)),
        require_auth: false,
        paired_clients: Vec::new(),
    };
    let server = TransportServer::start(identity, server_host, config).unwrap();
    let transport_handle = transport::insert_transport(handle, server).unwrap();
    let transport_entry = transport::transport_entry(transport_handle).unwrap();
    assert!(transport_entry.snapshot_for_test().unwrap().running);

    drop(lifecycle);
    let removed = receiver
        .recv_timeout(Duration::from_secs(5))
        .unwrap()
        .unwrap();
    assert!(removed);
    closer.join().unwrap();

    assert!(!transport_entry.snapshot_for_test().unwrap().running);
    assert!(matches!(
        transport::transport_entry(transport_handle),
        Err(NativeError::UnknownHandle(id)) if id == transport_handle
    ));
    assert!(matches!(host_entry(handle), Err(NativeError::UnknownHandle(id)) if id == handle));
    assert!(matches!(
        with_host(handle, |_| Ok(())),
        Err(NativeError::UnknownHandle(id)) if id == handle
    ));

    let bundle = DeviceIdentity::generate().unwrap().to_bundle();
    let host_handle = i64::try_from(handle).unwrap();
    let error = transport::start_transport_inner(host_handle, &bundle, 0, false, &[])
        .expect_err("closed host must reject transport start");
    assert!(
        error.contains(&format!("unknown native handle {handle}")),
        "{error}"
    );
}
