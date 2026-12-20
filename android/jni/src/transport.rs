use std::collections::HashMap;
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use hyperdrive_android_transport::{
    PairedClient, TransportConfig, TransportServer, TransportSnapshot,
};
use hyperdrive_secure_transport::DeviceIdentity;
use jni::objects::{JByteArray, JClass, JString};
use jni::sys::{jboolean, jbyteArray, jint, jlong, jstring, JNI_FALSE};
use jni::JNIEnv;

use super::{bool_to_jboolean, host_arc, NativeError};

#[derive(Debug)]
struct TransportEntry {
    host_handle: u64,
    server: Mutex<TransportServer>,
}

static NEXT_TRANSPORT_HANDLE: AtomicU64 = AtomicU64::new(1);
static TRANSPORTS: OnceLock<Mutex<HashMap<u64, Arc<TransportEntry>>>> = OnceLock::new();

fn transports() -> &'static Mutex<HashMap<u64, Arc<TransportEntry>>> {
    TRANSPORTS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn insert_transport(host_handle: u64, server: TransportServer) -> Result<u64, NativeError> {
    let handle = NEXT_TRANSPORT_HANDLE.fetch_add(1, Ordering::Relaxed);
    let mut registry = transports()
        .lock()
        .map_err(|_| NativeError::RegistryPoisoned)?;
    registry.insert(
        handle,
        Arc::new(TransportEntry {
            host_handle,
            server: Mutex::new(server),
        }),
    );
    Ok(handle)
}

fn transport_entry(handle: u64) -> Result<Arc<TransportEntry>, NativeError> {
    let registry = transports()
        .lock()
        .map_err(|_| NativeError::RegistryPoisoned)?;
    registry
        .get(&handle)
        .cloned()
        .ok_or(NativeError::UnknownHandle(handle))
}

fn with_transport<T>(
    handle: u64,
    action: impl FnOnce(&TransportServer) -> T,
) -> Result<T, NativeError> {
    let entry = transport_entry(handle)?;
    let server = entry
        .server
        .lock()
        .map_err(|_| NativeError::TransportLockPoisoned)?;
    Ok(action(&server))
}

fn remove_transport(handle: u64) -> Result<Option<Arc<TransportEntry>>, NativeError> {
    let mut registry = transports()
        .lock()
        .map_err(|_| NativeError::RegistryPoisoned)?;
    Ok(registry.remove(&handle))
}

/// Stops and removes every transport that shares a host handle.
pub(crate) fn stop_for_host(host_handle: u64) {
    let entries: Vec<Arc<TransportEntry>> = match transports().lock() {
        Ok(mut registry) => {
            let handles: Vec<u64> = registry
                .iter()
                .filter(|(_, entry)| entry.host_handle == host_handle)
                .map(|(handle, _)| *handle)
                .collect();
            handles
                .into_iter()
                .filter_map(|handle| registry.remove(&handle))
                .collect()
        }
        Err(_) => Vec::new(),
    };
    for entry in entries {
        if let Ok(mut server) = entry.server.lock() {
            let _ = server.shutdown();
        }
    }
}

fn parse_paired_fingerprints(bytes: &[u8]) -> Result<Vec<PairedClient>, String> {
    let (records, remainder) = bytes.as_chunks::<32>();
    if !remainder.is_empty() {
        return Err("paired fingerprint list must contain whole 32-byte records".to_owned());
    }
    let mut clients = Vec::with_capacity(records.len());
    for fingerprint in records {
        if fingerprint.iter().all(|byte| *byte == 0) {
            return Err("paired fingerprint must be nonzero".to_owned());
        }
        clients.push(PairedClient {
            fingerprint: *fingerprint,
            paired_at_ms: 0,
        });
    }
    Ok(clients)
}

fn jlong_to_u64(value: jlong, field: &'static str) -> Result<u64, String> {
    u64::try_from(value).map_err(|_| format!("invalid {field}"))
}

fn jint_to_u16(value: jint, field: &'static str) -> Result<u16, String> {
    u16::try_from(value).map_err(|_| format!("invalid {field}"))
}

fn throw_error(env: &mut JNIEnv<'_>, message: impl std::fmt::Display) {
    let _ = env.throw_new("java/lang/IllegalStateException", message.to_string());
}

fn byte_array_or_throw<T: AsRef<[u8]>>(
    env: &mut JNIEnv<'_>,
    result: Result<T, String>,
) -> jbyteArray {
    match result {
        Ok(bytes) => match env.byte_array_from_slice(bytes.as_ref()) {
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

fn snapshot(handle: jlong) -> Result<TransportSnapshot, String> {
    let handle = jlong_to_u64(handle, "transport handle")?;
    with_transport(handle, TransportServer::snapshot).map_err(|error| error.to_string())
}

fn start_transport_inner(
    host_handle: jlong,
    identity_bundle: &[u8],
    bind_port: jint,
    require_auth: bool,
    paired_fingerprints: &[u8],
) -> Result<jlong, String> {
    let host_handle = jlong_to_u64(host_handle, "host handle")?;
    let port = jint_to_u16(bind_port, "bind port")?;
    let identity = DeviceIdentity::from_bundle(identity_bundle)
        .map_err(|error| format!("identity bundle rejected: {error}"))?;
    let paired_clients = parse_paired_fingerprints(paired_fingerprints)?;
    let host = host_arc(host_handle).map_err(|error| error.to_string())?;
    let server_host = {
        let host = host
            .lock()
            .map_err(|_| "native server host lock is poisoned".to_owned())?;
        host.server_host()
    };
    let config = TransportConfig {
        bind_addr: SocketAddr::from((Ipv4Addr::UNSPECIFIED, port)),
        require_auth,
        paired_clients,
    };
    let server = TransportServer::start(identity, server_host, config)
        .map_err(|error| format!("transport start failed: {error}"))?;
    let handle = insert_transport(host_handle, server).map_err(|error| error.to_string())?;
    jlong::try_from(handle).map_err(|_| "transport handle overflow".to_owned())
}

#[no_mangle]
pub extern "system" fn Java_com_hyperdrive_mobile_NativeBridge_nativeGenerateIdentity<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
) -> jbyteArray {
    let result = DeviceIdentity::generate()
        .map(|identity| identity.to_bundle())
        .map_err(|error| error.to_string());
    byte_array_or_throw(&mut env, result)
}

#[no_mangle]
pub extern "system" fn Java_com_hyperdrive_mobile_NativeBridge_nativeStartTransport<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    host_handle: jlong,
    identity_bundle: JByteArray<'local>,
    bind_port: jint,
    require_auth: jboolean,
    paired_fingerprints: JByteArray<'local>,
) -> jlong {
    let result = (|| -> Result<jlong, String> {
        let identity_bundle = env
            .convert_byte_array(&identity_bundle)
            .map_err(|error| error.to_string())?;
        let paired_fingerprints = env
            .convert_byte_array(&paired_fingerprints)
            .map_err(|error| error.to_string())?;
        start_transport_inner(
            host_handle,
            &identity_bundle,
            bind_port,
            require_auth != JNI_FALSE,
            &paired_fingerprints,
        )
    })();
    match result {
        Ok(handle) => handle,
        Err(message) => {
            throw_error(&mut env, message);
            0
        }
    }
}

#[no_mangle]
pub extern "system" fn Java_com_hyperdrive_mobile_NativeBridge_nativeStopTransport<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    handle: jlong,
) -> jboolean {
    let result = (|| -> Result<bool, String> {
        let handle = jlong_to_u64(handle, "transport handle")?;
        let entry = remove_transport(handle).map_err(|error| error.to_string())?;
        let Some(entry) = entry else {
            return Ok(false);
        };
        let mut server = entry
            .server
            .lock()
            .map_err(|_| "transport lock is poisoned".to_owned())?;
        server
            .shutdown()
            .map_err(|error| format!("transport stop failed: {error}"))?;
        Ok(true)
    })();
    match result {
        Ok(true) => bool_to_jboolean(true),
        Ok(false) => JNI_FALSE,
        Err(message) => {
            throw_error(&mut env, message);
            JNI_FALSE
        }
    }
}

#[no_mangle]
pub extern "system" fn Java_com_hyperdrive_mobile_NativeBridge_nativeTransportPort<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    handle: jlong,
) -> jint {
    match snapshot(handle) {
        Ok(snapshot) => jint::from(snapshot.port),
        Err(message) => {
            throw_error(&mut env, message);
            0
        }
    }
}

#[no_mangle]
pub extern "system" fn Java_com_hyperdrive_mobile_NativeBridge_nativeCreatePairingOffer<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    handle: jlong,
    advertised_host: JString<'local>,
    now_ms: jlong,
) -> jstring {
    let result = (|| -> Result<String, String> {
        let handle = jlong_to_u64(handle, "transport handle")?;
        let now_ms = jlong_to_u64(now_ms, "now_ms")?;
        let advertised_host: String = env
            .get_string(&advertised_host)
            .map_err(|error| error.to_string())?
            .into();
        with_transport(handle, |server| {
            server.create_pairing_offer(&advertised_host, now_ms)
        })
        .map_err(|error| error.to_string())?
        .map_err(|error| error.to_string())
    })();
    match result {
        Ok(code) => match env.new_string(code) {
            Ok(value) => value.into_raw(),
            Err(error) => {
                throw_error(&mut env, error);
                std::ptr::null_mut()
            }
        },
        Err(message) => {
            throw_error(&mut env, message);
            std::ptr::null_mut()
        }
    }
}

#[no_mangle]
pub extern "system" fn Java_com_hyperdrive_mobile_NativeBridge_nativeCancelPairingOffer<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    handle: jlong,
) {
    let result = (|| -> Result<(), String> {
        let handle = jlong_to_u64(handle, "transport handle")?;
        with_transport(handle, TransportServer::cancel_pairing_offer)
            .map_err(|error| error.to_string())?
            .map_err(|error| error.to_string())
    })();
    if let Err(message) = result {
        throw_error(&mut env, message);
    }
}

#[no_mangle]
pub extern "system" fn Java_com_hyperdrive_mobile_NativeBridge_nativePairedFingerprints<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    handle: jlong,
) -> jbyteArray {
    let result = (|| -> Result<Vec<u8>, String> {
        let handle = jlong_to_u64(handle, "transport handle")?;
        let clients = with_transport(handle, TransportServer::paired_clients)
            .map_err(|error| error.to_string())?;
        let mut bytes = Vec::with_capacity(clients.len() * 32);
        for client in clients {
            bytes.extend_from_slice(&client.fingerprint);
        }
        Ok(bytes)
    })();
    byte_array_or_throw(&mut env, result)
}

#[no_mangle]
pub extern "system" fn Java_com_hyperdrive_mobile_NativeBridge_nativeTransportRunning<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    handle: jlong,
) -> jboolean {
    match snapshot(handle) {
        Ok(snapshot) => bool_to_jboolean(snapshot.running),
        Err(message) => {
            throw_error(&mut env, message);
            JNI_FALSE
        }
    }
}

#[no_mangle]
pub extern "system" fn Java_com_hyperdrive_mobile_NativeBridge_nativeTransportAuthRequired<
    'local,
>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    handle: jlong,
) -> jboolean {
    match snapshot(handle) {
        Ok(snapshot) => bool_to_jboolean(snapshot.auth_required),
        Err(message) => {
            throw_error(&mut env, message);
            JNI_FALSE
        }
    }
}

#[no_mangle]
pub extern "system" fn Java_com_hyperdrive_mobile_NativeBridge_nativeTransportPairingActive<
    'local,
>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    handle: jlong,
) -> jboolean {
    match snapshot(handle) {
        Ok(snapshot) => bool_to_jboolean(snapshot.pairing_active),
        Err(message) => {
            throw_error(&mut env, message);
            JNI_FALSE
        }
    }
}

#[no_mangle]
pub extern "system" fn Java_com_hyperdrive_mobile_NativeBridge_nativeTransportPairedCount<
    'local,
>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    handle: jlong,
) -> jint {
    match snapshot(handle) {
        Ok(snapshot) => jint::try_from(snapshot.paired_clients).unwrap_or(jint::MAX),
        Err(message) => {
            throw_error(&mut env, message);
            0
        }
    }
}

#[no_mangle]
pub extern "system" fn Java_com_hyperdrive_mobile_NativeBridge_nativeTransportActiveSessions<
    'local,
>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    handle: jlong,
) -> jint {
    match snapshot(handle) {
        Ok(snapshot) => jint::try_from(snapshot.active_sessions).unwrap_or(jint::MAX),
        Err(message) => {
            throw_error(&mut env, message);
            0
        }
    }
}

#[no_mangle]
pub extern "system" fn Java_com_hyperdrive_mobile_NativeBridge_nativeTransportTotalConnections<
    'local,
>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    handle: jlong,
) -> jlong {
    match snapshot(handle) {
        Ok(snapshot) => jlong::try_from(snapshot.total_connections).unwrap_or(jlong::MAX),
        Err(message) => {
            throw_error(&mut env, message);
            0
        }
    }
}

#[no_mangle]
pub extern "system" fn Java_com_hyperdrive_mobile_NativeBridge_nativeTransportTotalSessions<
    'local,
>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    handle: jlong,
) -> jlong {
    match snapshot(handle) {
        Ok(snapshot) => jlong::try_from(snapshot.total_sessions).unwrap_or(jlong::MAX),
        Err(message) => {
            throw_error(&mut env, message);
            0
        }
    }
}

#[no_mangle]
pub extern "system" fn Java_com_hyperdrive_mobile_NativeBridge_nativeTransportTotalPairings<
    'local,
>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    handle: jlong,
) -> jlong {
    match snapshot(handle) {
        Ok(snapshot) => jlong::try_from(snapshot.total_pairings).unwrap_or(jlong::MAX),
        Err(message) => {
            throw_error(&mut env, message);
            0
        }
    }
}

#[no_mangle]
pub extern "system" fn Java_com_hyperdrive_mobile_NativeBridge_nativeTransportFailedConnections<
    'local,
>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    handle: jlong,
) -> jlong {
    match snapshot(handle) {
        Ok(snapshot) => jlong::try_from(snapshot.failed_connections).unwrap_or(jlong::MAX),
        Err(message) => {
            throw_error(&mut env, message);
            0
        }
    }
}

#[no_mangle]
pub extern "system" fn Java_com_hyperdrive_mobile_NativeBridge_nativeTransportLastError<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    handle: jlong,
) -> jstring {
    let result = snapshot(handle).map(|snapshot| snapshot.last_error.unwrap_or_default());
    match result {
        Ok(message) => match env.new_string(message) {
            Ok(value) => value.into_raw(),
            Err(error) => {
                throw_error(&mut env, error);
                std::ptr::null_mut()
            }
        },
        Err(message) => {
            throw_error(&mut env, message);
            std::ptr::null_mut()
        }
    }
}
