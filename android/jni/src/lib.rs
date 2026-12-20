use std::any::Any;
use std::collections::HashMap;
use std::fmt;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use hdp::session::SessionState;
use hdp::{
    Frame, FrameDecoder, ProtocolError, CAPABILITY_FLUSH, CAPABILITY_JOURNALING,
    CAPABILITY_READ_ONLY, CAPABILITY_TRIM,
};
use hyperdrive_server::{HostError, ServerHost};
use hyperdrive_storage::{
    StorageDeviceInfo, StoragePolicy, StorageService, Store, StoreConfig, StoreError, BLOCK_SIZE,
};
use jni::objects::{JByteArray, JClass, JString};
use jni::sys::{jboolean, jbyteArray, jint, jlong, jstring, JNI_FALSE, JNI_TRUE};
use jni::JNIEnv;
use zeroize::Zeroizing;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NativeOpenConfig {
    pub create: bool,
    pub capacity_blocks: u64,
    pub journal_bytes: u64,
    pub checkpoint_bytes: u64,
    pub disk_uuid: [u8; 16],
    pub server_nonce: [u8; 16],
    pub session_id: u64,
    pub device_name: String,
    pub max_request_blocks: u32,
    pub read_only: bool,
    pub allow_trim: bool,
}

#[derive(Debug)]
pub enum NativeError {
    InvalidArgument(&'static str),
    Store(StoreError),
    Host(HostError),
    Protocol(ProtocolError),
    RegistryPoisoned,
    HostLockPoisoned,
    TransportLockPoisoned,
    UnknownHandle(u64),
}

impl fmt::Display for NativeError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidArgument(reason) => write!(formatter, "invalid argument: {reason}"),
            Self::Store(error) => write!(formatter, "storage error: {error}"),
            Self::Host(error) => write!(formatter, "server host error: {error}"),
            Self::Protocol(error) => write!(formatter, "protocol error: {error}"),
            Self::RegistryPoisoned => formatter.write_str("native handle registry is poisoned"),
            Self::HostLockPoisoned => formatter.write_str("native server host lock is poisoned"),
            Self::TransportLockPoisoned => formatter.write_str("native transport lock is poisoned"),
            Self::UnknownHandle(handle) => write!(formatter, "unknown native handle {handle}"),
        }
    }
}

impl std::error::Error for NativeError {}

impl From<StoreError> for NativeError {
    fn from(error: StoreError) -> Self {
        Self::Store(error)
    }
}

impl From<HostError> for NativeError {
    fn from(error: HostError) -> Self {
        Self::Host(error)
    }
}

impl From<ProtocolError> for NativeError {
    fn from(error: ProtocolError) -> Self {
        Self::Protocol(error)
    }
}

#[derive(Debug)]
pub struct NativeHost {
    host: Arc<Mutex<ServerHost>>,
    decoder: FrameDecoder,
}

impl NativeHost {
    pub fn open(path: &Path, config: NativeOpenConfig) -> Result<Self, NativeError> {
        Self::open_with(path, config, None)
    }

    /// Opens or creates a format-v2 encrypted store using a caller-supplied
    /// 256-bit volume key. The key length is validated before the path is
    /// touched; key bytes never appear in errors.
    pub fn open_encrypted(
        path: &Path,
        config: NativeOpenConfig,
        key: impl AsRef<[u8]>,
    ) -> Result<Self, NativeError> {
        let key: &[u8; 32] = key
            .as_ref()
            .try_into()
            .map_err(|_| NativeError::InvalidArgument("volume key must be 32 bytes"))?;
        Self::open_with(path, config, Some(key))
    }

    fn open_with(
        path: &Path,
        config: NativeOpenConfig,
        volume_key: Option<&[u8; 32]>,
    ) -> Result<Self, NativeError> {
        if config.disk_uuid.iter().all(|byte| *byte == 0) {
            return Err(NativeError::InvalidArgument("disk UUID must be nonzero"));
        }
        let store_config = StoreConfig {
            capacity_blocks: config.capacity_blocks,
            journal_bytes: config.journal_bytes,
            checkpoint_bytes: config.checkpoint_bytes,
            disk_uuid: config.disk_uuid,
        };
        let (store, report) = match (config.create, volume_key) {
            (true, Some(key)) => {
                Store::create_encrypted_with_key(path, &store_config, key.as_slice())?
            }
            (true, None) => Store::create(path, &store_config)?,
            (false, Some(key)) => Store::open_encrypted_with_key(path, key.as_slice())?,
            (false, None) => Store::open(path)?,
        };
        let capacity_blocks = store.capacity_blocks();
        let mut capabilities = CAPABILITY_FLUSH | CAPABILITY_JOURNALING;
        if config.allow_trim {
            capabilities |= CAPABILITY_TRIM;
        }
        if config.read_only {
            capabilities |= CAPABILITY_READ_ONLY;
        }
        let device_info = StorageDeviceInfo {
            vendor: "HyperDrive".to_owned(),
            model: "HyperDrive Mobile".to_owned(),
            serial: format_serial(&config.disk_uuid),
            firmware: env!("CARGO_PKG_VERSION").to_owned(),
            max_request_blocks: config.max_request_blocks,
            capabilities,
        };
        let policy = StoragePolicy {
            read_only: config.read_only,
            allow_trim: config.allow_trim,
        };
        let service = StorageService::new(store, report, device_info, policy)?;
        let server_config = hdp::session::ServerConfig {
            device_name: config.device_name,
            total_blocks: capacity_blocks,
            block_size: BLOCK_SIZE as u32,
            max_request_blocks: config.max_request_blocks,
            allow_trim: config.allow_trim,
            force_read_only: config.read_only,
            ..hdp::session::ServerConfig::default()
        };
        let host = ServerHost::new(
            service,
            server_config,
            config.server_nonce,
            config.session_id,
        )?;
        Ok(Self {
            host: Arc::new(Mutex::new(host)),
            decoder: FrameDecoder::new(),
        })
    }

    fn host_guard(&self) -> Result<std::sync::MutexGuard<'_, ServerHost>, NativeError> {
        self.host.lock().map_err(|_| NativeError::HostLockPoisoned)
    }

    pub(crate) fn server_host(&self) -> Arc<Mutex<ServerHost>> {
        Arc::clone(&self.host)
    }

    pub fn feed(&mut self, chunk: &[u8], now_ms: u64) -> Result<Vec<u8>, NativeError> {
        let frames = self.decoder.push(chunk)?;
        let mut host = self.host_guard()?;
        let mut output = Vec::new();
        for frame in frames {
            let produced = host.on_frame(frame, now_ms)?;
            append_frames(&mut output, produced.frames)?;
        }
        Ok(output)
    }

    pub fn poll(&mut self, now_ms: u64) -> Result<Vec<u8>, NativeError> {
        let output = self.host_guard()?.poll(now_ms)?;
        let mut bytes = Vec::new();
        append_frames(&mut bytes, output.frames)?;
        Ok(bytes)
    }

    pub fn transport_lost(&mut self, now_ms: u64) -> Result<Vec<u8>, NativeError> {
        let output = self.host_guard()?.on_transport_lost(now_ms)?;
        let mut bytes = Vec::new();
        append_frames(&mut bytes, output.frames)?;
        Ok(bytes)
    }

    pub fn disconnect(&mut self, reason: u32, now_ms: u64) -> Result<Vec<u8>, NativeError> {
        let output = self.host_guard()?.disconnect(reason, now_ms)?;
        let mut bytes = Vec::new();
        append_frames(&mut bytes, output.frames)?;
        Ok(bytes)
    }

    #[must_use]
    pub fn state(&self) -> SessionState {
        self.host_guard()
            .map(|host| host.state())
            .unwrap_or(SessionState::Failed)
    }

    #[must_use]
    pub fn committed_sequence(&self) -> u64 {
        self.host_guard()
            .map(|host| host.committed_sequence())
            .unwrap_or(0)
    }

    #[must_use]
    pub fn pending_requests(&self) -> usize {
        self.host_guard()
            .map(|host| host.pending_len())
            .unwrap_or(0)
    }

    #[must_use]
    pub fn capacity_blocks(&self) -> u64 {
        self.host_guard()
            .map(|host| host.service().store().capacity_blocks())
            .unwrap_or(0)
    }

    #[must_use]
    pub fn allocated_blocks(&self) -> u64 {
        self.host_guard()
            .map(|host| host.service().store().allocated_blocks())
            .unwrap_or(0)
    }

    #[must_use]
    pub fn recovery_transactions(&self) -> u64 {
        self.host_guard()
            .map(|host| host.service().recovery_report().recovered_transactions)
            .unwrap_or(0)
    }

    #[must_use]
    pub fn recovery_tail_discarded(&self) -> bool {
        self.host_guard()
            .map(|host| host.service().recovery_report().journal_tail_discarded)
            .unwrap_or(true)
    }

    #[must_use]
    pub fn store_generation(&self) -> u64 {
        self.host_guard()
            .map(|host| host.service().store().generation())
            .unwrap_or(0)
    }

    #[must_use]
    pub fn journal_bytes_used(&self) -> u64 {
        self.host_guard()
            .map(|host| host.service().store().journal_bytes_used())
            .unwrap_or(0)
    }

    #[must_use]
    pub fn policy(&self) -> StoragePolicy {
        self.host_guard()
            .map(|host| host.service().policy())
            .unwrap_or(StoragePolicy {
                read_only: true,
                allow_trim: false,
            })
    }

    #[must_use]
    pub fn is_encrypted(&self) -> bool {
        self.host_guard()
            .map(|host| host.service().store().is_encrypted())
            .unwrap_or(false)
    }

    #[must_use]
    pub fn key_epoch(&self) -> u64 {
        self.host_guard()
            .map(|host| host.service().store().key_epoch().unwrap_or(0))
            .unwrap_or(0)
    }

    #[must_use]
    pub fn format_version(&self) -> u16 {
        self.host_guard()
            .map(|host| host.service().store().store_format_version())
            .unwrap_or(0)
    }
}

fn append_frames(output: &mut Vec<u8>, frames: Vec<Frame>) -> Result<(), ProtocolError> {
    for frame in frames {
        output.extend_from_slice(&frame.encode()?);
    }
    Ok(())
}

fn format_serial(uuid: &[u8; 16]) -> String {
    let mut serial = String::with_capacity(32);
    for byte in uuid {
        use std::fmt::Write as _;
        let _ = write!(&mut serial, "{byte:02x}");
    }
    serial
}

static NEXT_HANDLE: AtomicU64 = AtomicU64::new(1);
static HOSTS: OnceLock<Mutex<HashMap<u64, Arc<HostEntry>>>> = OnceLock::new();

#[derive(Debug)]
pub(crate) struct HostEntry {
    pub(crate) host: Mutex<NativeHost>,
    pub(crate) lifecycle: Mutex<HostLifecycle>,
}

#[derive(Debug, Default)]
pub(crate) struct HostLifecycle {
    pub(crate) closed: bool,
}

impl HostEntry {
    fn new(host: NativeHost) -> Self {
        Self {
            host: Mutex::new(host),
            lifecycle: Mutex::new(HostLifecycle::default()),
        }
    }
}

mod transport;

#[cfg(test)]
mod tests;

fn hosts() -> &'static Mutex<HashMap<u64, Arc<HostEntry>>> {
    HOSTS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn insert_host(host: NativeHost) -> Result<u64, NativeError> {
    let handle = NEXT_HANDLE.fetch_add(1, Ordering::Relaxed);
    let mut registry = hosts().lock().map_err(|_| NativeError::RegistryPoisoned)?;
    registry.insert(handle, Arc::new(HostEntry::new(host)));
    Ok(handle)
}

pub(crate) fn host_entry(handle: u64) -> Result<Arc<HostEntry>, NativeError> {
    let registry = hosts().lock().map_err(|_| NativeError::RegistryPoisoned)?;
    registry
        .get(&handle)
        .cloned()
        .ok_or(NativeError::UnknownHandle(handle))
}

fn with_host<T>(
    handle: u64,
    action: impl FnOnce(&mut NativeHost) -> Result<T, NativeError>,
) -> Result<T, NativeError> {
    let entry = host_entry(handle)?;
    let lifecycle = entry
        .lifecycle
        .lock()
        .map_err(|_| NativeError::HostLockPoisoned)?;
    if lifecycle.closed {
        return Err(NativeError::UnknownHandle(handle));
    }
    let mut host = entry
        .host
        .lock()
        .map_err(|_| NativeError::HostLockPoisoned)?;
    action(&mut host)
}

fn remove_host(handle: u64) -> Result<bool, NativeError> {
    let entry = {
        let mut registry = hosts().lock().map_err(|_| NativeError::RegistryPoisoned)?;
        match registry.remove(&handle) {
            Some(entry) => entry,
            None => return Ok(false),
        }
    };
    let transports = {
        let mut lifecycle = entry
            .lifecycle
            .lock()
            .map_err(|_| NativeError::HostLockPoisoned)?;
        lifecycle.closed = true;
        transport::remove_for_host(handle)
    };
    transport::shutdown_transports(transports);
    Ok(true)
}

fn panic_payload_message(payload: &(dyn Any + Send)) -> String {
    if let Some(message) = payload.downcast_ref::<&'static str>() {
        (*message).to_owned()
    } else if let Some(message) = payload.downcast_ref::<String>() {
        message.clone()
    } else {
        "non-string panic payload".to_owned()
    }
}

fn catch_panic<T>(action: impl FnOnce() -> T) -> Result<T, String> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(action))
        .map_err(|payload| format!("native panic: {}", panic_payload_message(payload.as_ref())))
}

pub(crate) fn guard_jni<'local, T>(
    mut env: JNIEnv<'local>,
    default: T,
    action: impl FnOnce(&mut JNIEnv<'local>) -> T,
) -> T {
    match catch_panic(|| action(&mut env)) {
        Ok(value) => value,
        Err(message) => {
            throw_error(&mut env, message);
            default
        }
    }
}

fn jlong_to_u64(value: jlong, field: &'static str) -> Result<u64, NativeError> {
    u64::try_from(value).map_err(|_| NativeError::InvalidArgument(field))
}

fn jint_to_u32(value: jint, field: &'static str) -> Result<u32, NativeError> {
    u32::try_from(value).map_err(|_| NativeError::InvalidArgument(field))
}

fn array_16<const N: usize>(bytes: Vec<u8>, field: &'static str) -> Result<[u8; N], NativeError> {
    bytes
        .try_into()
        .map_err(|_| NativeError::InvalidArgument(field))
}

fn throw_error(env: &mut JNIEnv<'_>, error: impl fmt::Display) {
    let _ = env.throw_new("java/lang/IllegalStateException", error.to_string());
}

#[allow(clippy::too_many_arguments)]
fn open_inner(
    env: &mut JNIEnv<'_>,
    path: JString<'_>,
    create: jboolean,
    capacity_blocks: jlong,
    journal_bytes: jlong,
    checkpoint_bytes: jlong,
    disk_uuid: JByteArray<'_>,
    server_nonce: JByteArray<'_>,
    session_id: jlong,
    device_name: JString<'_>,
    max_request_blocks: jint,
    read_only: jboolean,
    allow_trim: jboolean,
    volume_key: Option<JByteArray<'_>>,
) -> Result<jlong, String> {
    let path: String = env
        .get_string(&path)
        .map_err(|error| error.to_string())?
        .into();
    let device_name: String = env
        .get_string(&device_name)
        .map_err(|error| error.to_string())?
        .into();
    let disk_uuid = env
        .convert_byte_array(&disk_uuid)
        .map_err(|error| error.to_string())?;
    let server_nonce = env
        .convert_byte_array(&server_nonce)
        .map_err(|error| error.to_string())?;
    let volume_key = volume_key
        .map(|volume_key| {
            env.convert_byte_array(&volume_key)
                .map(Zeroizing::new)
                .map_err(|error| error.to_string())
        })
        .transpose()?;
    let config = NativeOpenConfig {
        create: create != JNI_FALSE,
        capacity_blocks: jlong_to_u64(capacity_blocks, "capacity_blocks")
            .map_err(|e| e.to_string())?,
        journal_bytes: jlong_to_u64(journal_bytes, "journal_bytes").map_err(|e| e.to_string())?,
        checkpoint_bytes: jlong_to_u64(checkpoint_bytes, "checkpoint_bytes")
            .map_err(|e| e.to_string())?,
        disk_uuid: array_16::<16>(disk_uuid, "disk_uuid must be 16 bytes")
            .map_err(|e| e.to_string())?,
        server_nonce: array_16::<16>(server_nonce, "server_nonce must be 16 bytes")
            .map_err(|e| e.to_string())?,
        session_id: jlong_to_u64(session_id, "session_id").map_err(|e| e.to_string())?,
        device_name,
        max_request_blocks: jint_to_u32(max_request_blocks, "max_request_blocks")
            .map_err(|e| e.to_string())?,
        read_only: read_only != JNI_FALSE,
        allow_trim: allow_trim != JNI_FALSE,
    };
    let host = match volume_key {
        Some(key) => NativeHost::open_encrypted(Path::new(&path), config, key.as_slice()),
        None => NativeHost::open(Path::new(&path), config),
    }
    .map_err(|e| e.to_string())?;
    let handle = insert_host(host).map_err(|e| e.to_string())?;
    jlong::try_from(handle).map_err(|_| "native handle overflow".to_owned())
}

fn feed_inner(
    env: &mut JNIEnv<'_>,
    handle: jlong,
    chunk: JByteArray<'_>,
    now_ms: jlong,
) -> Result<Vec<u8>, String> {
    let handle = jlong_to_u64(handle, "handle").map_err(|e| e.to_string())?;
    let now_ms = jlong_to_u64(now_ms, "now_ms").map_err(|e| e.to_string())?;
    let chunk = env
        .convert_byte_array(&chunk)
        .map_err(|error| error.to_string())?;
    with_host(handle, |host| host.feed(&chunk, now_ms)).map_err(|e| e.to_string())
}

fn poll_inner(env: &mut JNIEnv<'_>, handle: jlong, now_ms: jlong) -> Result<Vec<u8>, String> {
    let _ = env;
    let handle = jlong_to_u64(handle, "handle").map_err(|e| e.to_string())?;
    let now_ms = jlong_to_u64(now_ms, "now_ms").map_err(|e| e.to_string())?;
    with_host(handle, |host| host.poll(now_ms)).map_err(|e| e.to_string())
}

fn transport_lost_inner(
    env: &mut JNIEnv<'_>,
    handle: jlong,
    now_ms: jlong,
) -> Result<Vec<u8>, String> {
    let _ = env;
    let handle = jlong_to_u64(handle, "handle").map_err(|e| e.to_string())?;
    let now_ms = jlong_to_u64(now_ms, "now_ms").map_err(|e| e.to_string())?;
    with_host(handle, |host| host.transport_lost(now_ms)).map_err(|e| e.to_string())
}

fn disconnect_inner(
    env: &mut JNIEnv<'_>,
    handle: jlong,
    reason: jint,
    now_ms: jlong,
) -> Result<Vec<u8>, String> {
    let _ = env;
    let handle = jlong_to_u64(handle, "handle").map_err(|e| e.to_string())?;
    let reason = jint_to_u32(reason, "reason").map_err(|e| e.to_string())?;
    let now_ms = jlong_to_u64(now_ms, "now_ms").map_err(|e| e.to_string())?;
    with_host(handle, |host| host.disconnect(reason, now_ms)).map_err(|e| e.to_string())
}

fn scalar_host<T>(
    env: &mut JNIEnv<'_>,
    handle: jlong,
    action: impl FnOnce(&NativeHost) -> T,
) -> Result<T, String> {
    let _ = env;
    let handle = jlong_to_u64(handle, "handle").map_err(|e| e.to_string())?;
    with_host(handle, |host| Ok(action(host))).map_err(|e| e.to_string())
}

fn byte_array_or_throw(env: &mut JNIEnv<'_>, result: Result<Vec<u8>, String>) -> jbyteArray {
    match result {
        Ok(bytes) => match env.byte_array_from_slice(&bytes) {
            Ok(array) => array.into_raw(),
            Err(error) => {
                throw_error(env, error);
                std::ptr::null_mut()
            }
        },
        Err(message) => {
            throw_error(env, message);
            std::ptr::null_mut()
        }
    }
}

#[allow(unsafe_code)]
#[no_mangle]
pub extern "system" fn Java_com_hyperdrive_mobile_NativeBridge_nativeOpenServer<'local>(
    env: JNIEnv<'local>,
    _class: JClass<'local>,
    path: JString<'local>,
    create: jboolean,
    capacity_blocks: jlong,
    journal_bytes: jlong,
    checkpoint_bytes: jlong,
    disk_uuid: JByteArray<'local>,
    server_nonce: JByteArray<'local>,
    session_id: jlong,
    device_name: JString<'local>,
    max_request_blocks: jint,
    read_only: jboolean,
    allow_trim: jboolean,
) -> jlong {
    guard_jni(env, 0, |env| {
        match open_inner(
            env,
            path,
            create,
            capacity_blocks,
            journal_bytes,
            checkpoint_bytes,
            disk_uuid,
            server_nonce,
            session_id,
            device_name,
            max_request_blocks,
            read_only,
            allow_trim,
            None,
        ) {
            Ok(handle) => handle,
            Err(message) => {
                throw_error(env, message);
                0
            }
        }
    })
}

#[allow(unsafe_code)]
#[no_mangle]
pub extern "system" fn Java_com_hyperdrive_mobile_NativeBridge_nativeOpenServerEncrypted<'local>(
    env: JNIEnv<'local>,
    _class: JClass<'local>,
    path: JString<'local>,
    create: jboolean,
    capacity_blocks: jlong,
    journal_bytes: jlong,
    checkpoint_bytes: jlong,
    disk_uuid: JByteArray<'local>,
    server_nonce: JByteArray<'local>,
    session_id: jlong,
    device_name: JString<'local>,
    max_request_blocks: jint,
    read_only: jboolean,
    allow_trim: jboolean,
    volume_key: JByteArray<'local>,
) -> jlong {
    guard_jni(env, 0, |env| {
        match open_inner(
            env,
            path,
            create,
            capacity_blocks,
            journal_bytes,
            checkpoint_bytes,
            disk_uuid,
            server_nonce,
            session_id,
            device_name,
            max_request_blocks,
            read_only,
            allow_trim,
            Some(volume_key),
        ) {
            Ok(handle) => handle,
            Err(message) => {
                throw_error(env, message);
                0
            }
        }
    })
}

#[allow(unsafe_code)]
#[no_mangle]
pub extern "system" fn Java_com_hyperdrive_mobile_NativeBridge_nativeCloseServer<'local>(
    env: JNIEnv<'local>,
    _class: JClass<'local>,
    handle: jlong,
) -> jboolean {
    guard_jni(env, JNI_FALSE, |env| {
        let result = jlong_to_u64(handle, "handle")
            .map_err(|error| error.to_string())
            .and_then(|handle| remove_host(handle).map_err(|error| error.to_string()));
        match result {
            Ok(removed) => removed as jboolean,
            Err(message) => {
                throw_error(env, message);
                JNI_FALSE
            }
        }
    })
}

#[allow(unsafe_code)]
#[no_mangle]
pub extern "system" fn Java_com_hyperdrive_mobile_NativeBridge_nativeFeed<'local>(
    env: JNIEnv<'local>,
    _class: JClass<'local>,
    handle: jlong,
    chunk: JByteArray<'local>,
    now_ms: jlong,
) -> jbyteArray {
    guard_jni(env, std::ptr::null_mut(), |env| {
        let result = feed_inner(env, handle, chunk, now_ms);
        byte_array_or_throw(env, result)
    })
}

#[allow(unsafe_code)]
#[no_mangle]
pub extern "system" fn Java_com_hyperdrive_mobile_NativeBridge_nativePoll<'local>(
    env: JNIEnv<'local>,
    _class: JClass<'local>,
    handle: jlong,
    now_ms: jlong,
) -> jbyteArray {
    guard_jni(env, std::ptr::null_mut(), |env| {
        let result = poll_inner(env, handle, now_ms);
        byte_array_or_throw(env, result)
    })
}

#[allow(unsafe_code)]
#[no_mangle]
pub extern "system" fn Java_com_hyperdrive_mobile_NativeBridge_nativeTransportLost<'local>(
    env: JNIEnv<'local>,
    _class: JClass<'local>,
    handle: jlong,
    now_ms: jlong,
) -> jbyteArray {
    guard_jni(env, std::ptr::null_mut(), |env| {
        let result = transport_lost_inner(env, handle, now_ms);
        byte_array_or_throw(env, result)
    })
}

#[allow(unsafe_code)]
#[no_mangle]
pub extern "system" fn Java_com_hyperdrive_mobile_NativeBridge_nativeDisconnect<'local>(
    env: JNIEnv<'local>,
    _class: JClass<'local>,
    handle: jlong,
    reason: jint,
    now_ms: jlong,
) -> jbyteArray {
    guard_jni(env, std::ptr::null_mut(), |env| {
        let result = disconnect_inner(env, handle, reason, now_ms);
        byte_array_or_throw(env, result)
    })
}

#[allow(unsafe_code)]
#[no_mangle]
pub extern "system" fn Java_com_hyperdrive_mobile_NativeBridge_nativeState<'local>(
    env: JNIEnv<'local>,
    _class: JClass<'local>,
    handle: jlong,
) -> jstring {
    guard_jni(env, std::ptr::null_mut(), |env| {
        let result = scalar_host(env, handle, |host| format!("{:?}", host.state()));
        match result {
            Ok(state) => match env.new_string(state) {
                Ok(value) => value.into_raw(),
                Err(error) => {
                    throw_error(env, error);
                    std::ptr::null_mut()
                }
            },
            Err(message) => {
                throw_error(env, message);
                std::ptr::null_mut()
            }
        }
    })
}

#[allow(unsafe_code)]
#[no_mangle]
pub extern "system" fn Java_com_hyperdrive_mobile_NativeBridge_nativeCommittedSequence<'local>(
    env: JNIEnv<'local>,
    _class: JClass<'local>,
    handle: jlong,
) -> jlong {
    guard_jni(env, 0, |env| {
        match scalar_host(env, handle, |host| host.committed_sequence()) {
            Ok(value) => jlong::try_from(value).unwrap_or(jlong::MAX),
            Err(message) => {
                throw_error(env, message);
                0
            }
        }
    })
}

#[allow(unsafe_code)]
#[no_mangle]
pub extern "system" fn Java_com_hyperdrive_mobile_NativeBridge_nativePendingRequests<'local>(
    env: JNIEnv<'local>,
    _class: JClass<'local>,
    handle: jlong,
) -> jlong {
    guard_jni(env, 0, |env| {
        match scalar_host(env, handle, |host| host.pending_requests()) {
            Ok(value) => jlong::try_from(value).unwrap_or(jlong::MAX),
            Err(message) => {
                throw_error(env, message);
                0
            }
        }
    })
}

#[allow(unsafe_code)]
#[no_mangle]
pub extern "system" fn Java_com_hyperdrive_mobile_NativeBridge_nativeCapacityBlocks<'local>(
    env: JNIEnv<'local>,
    _class: JClass<'local>,
    handle: jlong,
) -> jlong {
    guard_jni(env, 0, |env| {
        match scalar_host(env, handle, |host| host.capacity_blocks()) {
            Ok(value) => jlong::try_from(value).unwrap_or(jlong::MAX),
            Err(message) => {
                throw_error(env, message);
                0
            }
        }
    })
}

#[allow(unsafe_code)]
#[no_mangle]
pub extern "system" fn Java_com_hyperdrive_mobile_NativeBridge_nativeAllocatedBlocks<'local>(
    env: JNIEnv<'local>,
    _class: JClass<'local>,
    handle: jlong,
) -> jlong {
    guard_jni(env, 0, |env| {
        match scalar_host(env, handle, |host| host.allocated_blocks()) {
            Ok(value) => jlong::try_from(value).unwrap_or(jlong::MAX),
            Err(message) => {
                throw_error(env, message);
                0
            }
        }
    })
}

#[allow(unsafe_code)]
#[no_mangle]
pub extern "system" fn Java_com_hyperdrive_mobile_NativeBridge_nativeRecoveryTransactions<
    'local,
>(
    env: JNIEnv<'local>,
    _class: JClass<'local>,
    handle: jlong,
) -> jlong {
    guard_jni(env, 0, |env| {
        match scalar_host(env, handle, |host| host.recovery_transactions()) {
            Ok(value) => jlong::try_from(value).unwrap_or(jlong::MAX),
            Err(message) => {
                throw_error(env, message);
                0
            }
        }
    })
}

#[allow(unsafe_code)]
#[no_mangle]
pub extern "system" fn Java_com_hyperdrive_mobile_NativeBridge_nativeRecoveryTailDiscarded<
    'local,
>(
    env: JNIEnv<'local>,
    _class: JClass<'local>,
    handle: jlong,
) -> jboolean {
    guard_jni(env, JNI_FALSE, |env| {
        match scalar_host(env, handle, |host| host.recovery_tail_discarded()) {
            Ok(value) => value as jboolean,
            Err(message) => {
                throw_error(env, message);
                JNI_FALSE
            }
        }
    })
}

#[allow(unsafe_code)]
#[no_mangle]
pub extern "system" fn Java_com_hyperdrive_mobile_NativeBridge_nativeStoreGeneration<'local>(
    env: JNIEnv<'local>,
    _class: JClass<'local>,
    handle: jlong,
) -> jlong {
    guard_jni(env, 0, |env| {
        match scalar_host(env, handle, |host| host.store_generation()) {
            Ok(value) => jlong::try_from(value).unwrap_or(jlong::MAX),
            Err(message) => {
                throw_error(env, message);
                0
            }
        }
    })
}

#[allow(unsafe_code)]
#[no_mangle]
pub extern "system" fn Java_com_hyperdrive_mobile_NativeBridge_nativeJournalBytesUsed<'local>(
    env: JNIEnv<'local>,
    _class: JClass<'local>,
    handle: jlong,
) -> jlong {
    guard_jni(env, 0, |env| {
        match scalar_host(env, handle, |host| host.journal_bytes_used()) {
            Ok(value) => jlong::try_from(value).unwrap_or(jlong::MAX),
            Err(message) => {
                throw_error(env, message);
                0
            }
        }
    })
}

#[allow(unsafe_code)]
#[no_mangle]
pub extern "system" fn Java_com_hyperdrive_mobile_NativeBridge_nativeReadOnly<'local>(
    env: JNIEnv<'local>,
    _class: JClass<'local>,
    handle: jlong,
) -> jboolean {
    guard_jni(env, JNI_FALSE, |env| {
        match scalar_host(env, handle, |host| host.policy().read_only) {
            Ok(value) => value as jboolean,
            Err(message) => {
                throw_error(env, message);
                JNI_FALSE
            }
        }
    })
}

#[allow(unsafe_code)]
#[no_mangle]
pub extern "system" fn Java_com_hyperdrive_mobile_NativeBridge_nativeAllowTrim<'local>(
    env: JNIEnv<'local>,
    _class: JClass<'local>,
    handle: jlong,
) -> jboolean {
    guard_jni(env, JNI_FALSE, |env| {
        match scalar_host(env, handle, |host| host.policy().allow_trim) {
            Ok(value) => bool_to_jboolean(value),
            Err(message) => {
                throw_error(env, message);
                JNI_FALSE
            }
        }
    })
}

#[allow(unsafe_code)]
#[no_mangle]
pub extern "system" fn Java_com_hyperdrive_mobile_NativeBridge_nativeEncrypted<'local>(
    env: JNIEnv<'local>,
    _class: JClass<'local>,
    handle: jlong,
) -> jboolean {
    guard_jni(env, JNI_FALSE, |env| {
        match scalar_host(env, handle, NativeHost::is_encrypted) {
            Ok(value) => bool_to_jboolean(value),
            Err(message) => {
                throw_error(env, message);
                JNI_FALSE
            }
        }
    })
}

#[allow(unsafe_code)]
#[no_mangle]
pub extern "system" fn Java_com_hyperdrive_mobile_NativeBridge_nativeKeyEpoch<'local>(
    env: JNIEnv<'local>,
    _class: JClass<'local>,
    handle: jlong,
) -> jlong {
    guard_jni(env, 0, |env| {
        match scalar_host(env, handle, |host| host.key_epoch()) {
            Ok(value) => jlong::try_from(value).unwrap_or(jlong::MAX),
            Err(message) => {
                throw_error(env, message);
                0
            }
        }
    })
}

#[allow(unsafe_code)]
#[no_mangle]
pub extern "system" fn Java_com_hyperdrive_mobile_NativeBridge_nativeStoreFormatVersion<'local>(
    env: JNIEnv<'local>,
    _class: JClass<'local>,
    handle: jlong,
) -> jlong {
    guard_jni(env, 0, |env| {
        match scalar_host(env, handle, |host| host.format_version()) {
            Ok(value) => jlong::from(value),
            Err(message) => {
                throw_error(env, message);
                0
            }
        }
    })
}

pub(crate) fn bool_to_jboolean(value: bool) -> jboolean {
    if value {
        JNI_TRUE
    } else {
        JNI_FALSE
    }
}
