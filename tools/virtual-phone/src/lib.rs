//! Test-only host-side virtual HyperDrive phone.
//!
//! This crate runs the same pinned TLS transport, HDP server host, and
//! journaled block store as the Android app, backed by a local data directory
//! instead of Android Keystore/SharedPreferences. It is intended for local
//! development and automated integration tests without an Android phone or
//! emulator.
//!
//! **Test-only custody:** `identity.bundle` and `volume.key` are plain files in
//! the data directory. They are not protected by Android Keystore, Windows
//! DPAPI, or CNG and must never be used as production key custody. This tool
//! does not replace real-phone/APK/Keystore verification.

#![forbid(unsafe_code)]

use std::fmt;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine as _;
use hdp::session::ServerConfig;
use hdp::{CAPABILITY_FLUSH, CAPABILITY_JOURNALING, CAPABILITY_READ_ONLY, CAPABILITY_TRIM};
use hyperdrive_android_transport::{
    PairedClient, TransportConfig, TransportError, TransportServer, TransportSnapshot,
};
use hyperdrive_control_api::{
    control_token_path, default_data_dir, ConnectResult, ConnectionSummary, ControlClient,
    ControlClientError, ControlCommand, PairResult, PairedServerSummary, StatusReport,
};
use hyperdrive_secure_transport::{DeviceIdentity, IdentityError, PairingOffer};
use hyperdrive_server::{HostError, ServerHost};
use hyperdrive_storage::{
    RecoveryReport, StorageDeviceInfo, StoragePolicy, StorageService, Store, StoreConfig,
    StoreError, BLOCK_SIZE,
};
use zeroize::Zeroizing;

/// Default virtual disk capacity mirroring the Android app (10 GiB).
pub const DEFAULT_CAPACITY_MIB: u64 = 10 * 1024;
/// Default journal size mirroring the Android app (4 MiB).
pub const DEFAULT_JOURNAL_BYTES: u64 = 4 * 1024 * 1024;
/// Default checkpoint slot size mirroring the Android app (4 MiB).
pub const DEFAULT_CHECKPOINT_BYTES: u64 = 4 * 1024 * 1024;
/// Default maximum blocks per HDP request mirroring the Android app.
pub const DEFAULT_MAX_REQUEST_BLOCKS: u32 = 256;
/// Default HDP device name mirroring the Android app.
pub const DEFAULT_DEVICE_NAME: &str = "HyperDrive Mobile";
/// Default name used when auto-pairing with the Windows service.
pub const DEFAULT_PAIR_NAME: &str = "HyperDrive Virtual Phone";
/// Default host advertised in pairing offers.
pub const DEFAULT_ADVERTISE_HOST: &str = "127.0.0.1";
/// Default listener address (wildcard, ephemeral port).
pub const DEFAULT_BIND_ADDR: &str = "0.0.0.0:0";
/// Offers are refreshed this long before their 120 second expiry.
pub const OFFER_REFRESH_MARGIN_MS: u64 = 15_000;

const MIN_JOURNAL_BYTES: u64 = 64 * 1024;
const MIN_CHECKPOINT_BYTES: u64 = 4096;
const MAX_CAPACITY_BLOCKS: u64 = 1 << 32;
const MAX_NAME_LEN: usize = 256;
const BLOCKS_PER_MIB: u64 = (1024 * 1024) / BLOCK_SIZE as u64;
const GEOMETRY_ALIGNMENT: u64 = 4096;
const CONTROL_RETRY_INTERVAL: Duration = Duration::from_millis(200);
const MAX_VERIFY_BLOCK_SIZE: u32 = 1024 * 1024;

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Errors returned by the virtual phone library and CLI helpers.
#[derive(Debug)]
pub enum VirtualPhoneError {
    Config(String),
    PairedClients(String),
    Store(StoreError),
    Host(HostError),
    Transport(TransportError),
    Identity(IdentityError),
    Control(ControlClientError),
    Random,
    Pairing(String),
    VerifyIo(String),
    Clock(String),
    Io(io::Error),
}

impl fmt::Display for VirtualPhoneError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Config(message) => write!(formatter, "configuration error: {message}"),
            Self::PairedClients(message) => {
                write!(formatter, "invalid paired clients file: {message}")
            }
            Self::Store(error) => write!(formatter, "block store error: {error}"),
            Self::Host(error) => write!(formatter, "server host error: {error}"),
            Self::Transport(error) => write!(formatter, "transport error: {error}"),
            Self::Identity(error) => write!(formatter, "identity error: {error}"),
            Self::Control(error) => write!(formatter, "control API error: {error}"),
            Self::Random => formatter.write_str("system randomness unavailable"),
            Self::Pairing(message) => write!(formatter, "pairing error: {message}"),
            Self::VerifyIo(message) => {
                write!(formatter, "remote I/O verification failed: {message}")
            }
            Self::Clock(message) => write!(formatter, "system clock error: {message}"),
            Self::Io(error) => write!(formatter, "I/O error: {error}"),
        }
    }
}

impl std::error::Error for VirtualPhoneError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Store(error) => Some(error),
            Self::Host(error) => Some(error),
            Self::Transport(error) => Some(error),
            Self::Identity(error) => Some(error),
            Self::Control(error) => Some(error),
            Self::Io(error) => Some(error),
            _ => None,
        }
    }
}

impl From<io::Error> for VirtualPhoneError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<StoreError> for VirtualPhoneError {
    fn from(error: StoreError) -> Self {
        Self::Store(error)
    }
}

impl From<HostError> for VirtualPhoneError {
    fn from(error: HostError) -> Self {
        Self::Host(error)
    }
}

impl From<TransportError> for VirtualPhoneError {
    fn from(error: TransportError) -> Self {
        Self::Transport(error)
    }
}

impl From<IdentityError> for VirtualPhoneError {
    fn from(error: IdentityError) -> Self {
        Self::Identity(error)
    }
}

impl From<ControlClientError> for VirtualPhoneError {
    fn from(error: ControlClientError) -> Self {
        Self::Control(error)
    }
}

/// Paths inside a virtual-phone data directory.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VirtualPhonePaths {
    root: PathBuf,
}

impl VirtualPhonePaths {
    #[must_use]
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    #[must_use]
    pub fn root(&self) -> &Path {
        &self.root
    }

    #[must_use]
    pub fn storage_dir(&self) -> PathBuf {
        self.root.join("storage")
    }

    #[must_use]
    pub fn store_file(&self) -> PathBuf {
        self.storage_dir().join("hyperdrive.hdx")
    }

    #[must_use]
    pub fn identity_file(&self) -> PathBuf {
        self.root.join("identity.bundle")
    }

    #[must_use]
    pub fn disk_uuid_file(&self) -> PathBuf {
        self.root.join("disk.uuid")
    }

    #[must_use]
    pub fn volume_key_file(&self) -> PathBuf {
        self.root.join("volume.key")
    }

    #[must_use]
    pub fn paired_clients_file(&self) -> PathBuf {
        self.root.join("paired_clients.txt")
    }

    #[must_use]
    pub fn pairing_offer_file(&self) -> PathBuf {
        self.root.join("pairing_offer.txt")
    }
}

/// Configuration for a virtual phone instance.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VirtualPhoneConfig {
    pub data_dir: PathBuf,
    pub bind_addr: SocketAddr,
    pub advertise_host: String,
    pub capacity_blocks: u64,
    pub journal_bytes: u64,
    pub checkpoint_bytes: u64,
    pub plaintext: bool,
    pub read_only: bool,
    pub allow_trim: bool,
    pub device_name: String,
    pub pair_name: String,
}

impl VirtualPhoneConfig {
    #[must_use]
    pub fn new(data_dir: impl Into<PathBuf>) -> Self {
        Self {
            data_dir: data_dir.into(),
            bind_addr: DEFAULT_BIND_ADDR
                .parse()
                .unwrap_or_else(|_| SocketAddr::from(([0, 0, 0, 0], 0))),
            advertise_host: DEFAULT_ADVERTISE_HOST.to_owned(),
            capacity_blocks: DEFAULT_CAPACITY_MIB * BLOCKS_PER_MIB,
            journal_bytes: DEFAULT_JOURNAL_BYTES,
            checkpoint_bytes: DEFAULT_CHECKPOINT_BYTES,
            plaintext: false,
            read_only: false,
            allow_trim: true,
            device_name: DEFAULT_DEVICE_NAME.to_owned(),
            pair_name: DEFAULT_PAIR_NAME.to_owned(),
        }
    }

    /// Converts a capacity in MiB to 4 KiB blocks.
    pub fn capacity_blocks_from_mib(mib: u64) -> Result<u64, VirtualPhoneError> {
        let blocks = mib
            .checked_mul(BLOCKS_PER_MIB)
            .ok_or_else(|| VirtualPhoneError::Config("capacity in MiB is too large".to_owned()))?;
        if blocks == 0 || blocks > MAX_CAPACITY_BLOCKS {
            return Err(VirtualPhoneError::Config(format!(
                "capacity must be between 1 MiB and {} MiB in 1 MiB steps",
                MAX_CAPACITY_BLOCKS / BLOCKS_PER_MIB
            )));
        }
        Ok(blocks)
    }

    /// Effective TRIM policy mirroring Android: `allow_trim && !read_only`.
    #[must_use]
    pub fn effective_allow_trim(&self) -> bool {
        self.allow_trim && !self.read_only
    }
}

/// Static information about a running virtual phone.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VirtualPhoneInfo {
    pub data_dir: PathBuf,
    pub store_path: PathBuf,
    pub store_encrypted: bool,
    pub store_format_version: u16,
    pub key_epoch: Option<u64>,
    pub device_id: String,
    pub server_fingerprint: String,
    pub device_name: String,
    pub model: String,
    pub serial: String,
    pub port: u16,
    pub endpoint: String,
    pub capacity_blocks: u64,
    pub capacity_bytes: u64,
    pub journal_bytes: u64,
    pub checkpoint_bytes: u64,
    pub max_request_blocks: u32,
    pub read_only: bool,
    pub trim_allowed: bool,
    pub recovery: RecoveryReport,
}

/// A one-time pairing offer. The code itself is redacted from `Debug`.
pub struct PairingOfferCode {
    code: Zeroizing<String>,
    pub endpoint: String,
    pub expires_at_ms: u64,
}

impl PairingOfferCode {
    #[must_use]
    pub fn code(&self) -> &str {
        &self.code
    }
}

impl fmt::Debug for PairingOfferCode {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PairingOfferCode")
            .field("code", &"<redacted>")
            .field("endpoint", &self.endpoint)
            .field("expires_at_ms", &self.expires_at_ms)
            .finish()
    }
}

/// Result of pairing and connecting the Windows service to this phone.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AutoPairOutcome {
    pub server: PairedServerSummary,
    pub connection: ConnectionSummary,
}

/// Result of the end-to-end remote I/O verification.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VerifyIoReport {
    pub lba: u64,
    pub block_size: u32,
    pub block_count: u32,
    pub write_committed_sequence: u64,
    pub unmapped_blocks: u64,
}

/// A running file-backed virtual phone.
#[derive(Debug)]
pub struct VirtualPhone {
    config: VirtualPhoneConfig,
    paths: VirtualPhonePaths,
    info: VirtualPhoneInfo,
    transport: TransportServer,
    persisted_paired: Vec<[u8; 32]>,
    offer_expires_at_ms: Option<u64>,
}

impl VirtualPhone {
    /// Starts the virtual phone, reusing or creating persistent state in
    /// `config.data_dir`.
    pub fn start(mut config: VirtualPhoneConfig) -> Result<Self, VirtualPhoneError> {
        config.advertise_host = config.advertise_host.trim().to_owned();
        config.pair_name = config.pair_name.trim().to_owned();
        validate_config(&config)?;

        let paths = VirtualPhonePaths::new(&config.data_dir);

        // Validate the paired-client pin file before creating any files or
        // directories so a malformed file never mutates the data directory.
        let persisted_paired = match fs::read_to_string(paths.paired_clients_file()) {
            Ok(text) => parse_paired_clients(&text)?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => Vec::new(),
            Err(error) => return Err(VirtualPhoneError::Io(error)),
        };

        let store_exists = paths.store_file().exists();
        let identity_exists = paths.identity_file().exists();
        let disk_uuid_exists = paths.disk_uuid_file().exists();
        let volume_key_exists = paths.volume_key_file().exists();

        if store_exists {
            if !identity_exists {
                return Err(VirtualPhoneError::Config(format!(
                    "existing block store {} is missing {}; refusing to generate a replacement identity. Move the data directory aside to start fresh.",
                    paths.store_file().display(),
                    paths.identity_file().display()
                )));
            }
            if !disk_uuid_exists {
                return Err(VirtualPhoneError::Config(format!(
                    "existing block store {} is missing {}; refusing to generate a replacement disk UUID. Move the data directory aside to start fresh.",
                    paths.store_file().display(),
                    paths.disk_uuid_file().display()
                )));
            }
            if !config.plaintext && !volume_key_exists {
                return Err(VirtualPhoneError::Config(format!(
                    "existing block store {} requires {} but the key file is missing; refusing to generate a replacement key. If this store was created with --plaintext, re-run with --plaintext.",
                    paths.store_file().display(),
                    paths.volume_key_file().display()
                )));
            }
        }

        fs::create_dir_all(paths.storage_dir())?;

        let identity = if identity_exists {
            let bytes = fs::read(paths.identity_file())?;
            DeviceIdentity::from_bundle(&bytes).map_err(|error| {
                VirtualPhoneError::Config(format!(
                    "invalid identity bundle {}: {error}",
                    paths.identity_file().display()
                ))
            })?
        } else {
            let identity = DeviceIdentity::generate()?;
            let bundle = identity.to_bundle();
            atomic_write(&paths.identity_file(), &bundle)?;
            identity
        };
        let device_id = hex::encode(identity.device_id());
        let server_fingerprint = hex::encode(identity.fingerprint());

        let disk_uuid = if disk_uuid_exists {
            read_disk_uuid(&paths.disk_uuid_file())?
        } else {
            let uuid = random_nonzero_array::<16>()?;
            let mut text = hex::encode(uuid);
            text.push('\n');
            atomic_write(&paths.disk_uuid_file(), text.as_bytes())?;
            uuid
        };

        let volume_key = if config.plaintext {
            None
        } else if volume_key_exists {
            Some(read_volume_key(&paths.volume_key_file())?)
        } else {
            let key = random_nonzero_array::<32>()?;
            atomic_write(&paths.volume_key_file(), &key)?;
            Some(Zeroizing::new(key))
        };

        let store_config = StoreConfig {
            capacity_blocks: config.capacity_blocks,
            journal_bytes: config.journal_bytes,
            checkpoint_bytes: config.checkpoint_bytes,
            disk_uuid,
        };
        let (store, recovery) = if store_exists {
            if let Some(key) = volume_key.as_ref() {
                Store::open_encrypted_with_key(&paths.store_file(), &key[..])
                    .map_err(|error| map_encrypted_open_error(error, &paths))?
            } else {
                Store::open(&paths.store_file())
                    .map_err(|error| map_plaintext_open_error(error, &paths))?
            }
        } else if let Some(key) = volume_key.as_ref() {
            Store::create_encrypted_with_key(&paths.store_file(), &store_config, &key[..])?
        } else {
            Store::create(&paths.store_file(), &store_config)?
        };

        let effective_allow_trim = config.effective_allow_trim();
        let mut capabilities = CAPABILITY_FLUSH | CAPABILITY_JOURNALING;
        if effective_allow_trim {
            capabilities |= CAPABILITY_TRIM;
        }
        if config.read_only {
            capabilities |= CAPABILITY_READ_ONLY;
        }
        let serial = hex::encode(disk_uuid);
        let device_info = StorageDeviceInfo {
            vendor: "HyperDrive".to_owned(),
            model: "HyperDrive Mobile".to_owned(),
            serial: serial.clone(),
            firmware: env!("CARGO_PKG_VERSION").to_owned(),
            max_request_blocks: DEFAULT_MAX_REQUEST_BLOCKS,
            capabilities,
        };
        let policy = StoragePolicy {
            read_only: config.read_only,
            allow_trim: effective_allow_trim,
        };
        let store_encrypted = store.is_encrypted();
        let store_format_version = store.store_format_version();
        let key_epoch = store.key_epoch();
        let capacity_blocks = store.capacity_blocks();
        let capacity_bytes = store.capacity_bytes();
        let service = StorageService::new(store, recovery.clone(), device_info, policy)?;
        let server_config = ServerConfig {
            device_name: config.device_name.clone(),
            total_blocks: capacity_blocks,
            block_size: BLOCK_SIZE as u32,
            max_request_blocks: DEFAULT_MAX_REQUEST_BLOCKS,
            allow_trim: effective_allow_trim,
            force_read_only: config.read_only,
            ..ServerConfig::default()
        };
        let server_nonce = random_nonzero_array::<16>()?;
        let session_id = random_nonzero_u64()?;
        let host = ServerHost::new(service, server_config, server_nonce, session_id)?;
        let paired_clients: Vec<PairedClient> = persisted_paired
            .iter()
            .map(|fingerprint| PairedClient {
                fingerprint: *fingerprint,
                paired_at_ms: 0,
            })
            .collect();
        let transport = TransportServer::start(
            identity,
            Arc::new(Mutex::new(host)),
            TransportConfig {
                bind_addr: config.bind_addr,
                require_auth: true,
                paired_clients,
            },
        )?;
        let port = transport.port();
        let endpoint = format_endpoint(&config.advertise_host, port);
        let info = VirtualPhoneInfo {
            data_dir: config.data_dir.clone(),
            store_path: paths.store_file(),
            store_encrypted,
            store_format_version,
            key_epoch,
            device_id,
            server_fingerprint,
            device_name: config.device_name.clone(),
            model: "HyperDrive Mobile".to_owned(),
            serial,
            port,
            endpoint,
            capacity_blocks,
            capacity_bytes,
            journal_bytes: config.journal_bytes,
            checkpoint_bytes: config.checkpoint_bytes,
            max_request_blocks: DEFAULT_MAX_REQUEST_BLOCKS,
            read_only: config.read_only,
            trim_allowed: effective_allow_trim,
            recovery,
        };
        // A pairing offer from a previous process is not valid for this
        // listener, so remove any stale file after startup succeeds.
        let _ = remove_file_if_exists(&paths.pairing_offer_file());
        Ok(Self {
            config,
            paths,
            info,
            transport,
            persisted_paired,
            offer_expires_at_ms: None,
        })
    }

    #[must_use]
    pub fn config(&self) -> &VirtualPhoneConfig {
        &self.config
    }

    #[must_use]
    pub fn paths(&self) -> &VirtualPhonePaths {
        &self.paths
    }

    #[must_use]
    pub fn info(&self) -> &VirtualPhoneInfo {
        &self.info
    }

    #[must_use]
    pub fn port(&self) -> u16 {
        self.info.port
    }

    #[must_use]
    pub fn snapshot(&self) -> TransportSnapshot {
        self.transport.snapshot()
    }

    /// Fingerprints already persisted to `paired_clients.txt`.
    #[must_use]
    pub fn paired_fingerprints(&self) -> Vec<[u8; 32]> {
        self.persisted_paired.clone()
    }

    /// Creates a fresh single-use pairing offer, writes it to
    /// `pairing_offer.txt`, and returns the code for display or auto-pairing.
    pub fn issue_pairing_offer(&mut self) -> Result<PairingOfferCode, VirtualPhoneError> {
        let now_ms = unix_ms()?;
        let code = self
            .transport
            .create_pairing_offer(&self.config.advertise_host, now_ms)?;
        let offer = PairingOffer::decode(&code)
            .map_err(|error| VirtualPhoneError::Pairing(error.to_string()))?;
        let endpoint = offer.endpoint().to_owned();
        let expires_at_ms = offer.expires_at_ms();

        let mut file_text = String::with_capacity(code.len() + 1);
        file_text.push_str(&code);
        file_text.push('\n');
        atomic_write(&self.paths.pairing_offer_file(), file_text.as_bytes())?;
        self.offer_expires_at_ms = Some(expires_at_ms);
        Ok(PairingOfferCode {
            code: Zeroizing::new(code),
            endpoint,
            expires_at_ms,
        })
    }

    #[must_use]
    pub fn offer_expires_at_ms(&self) -> Option<u64> {
        self.offer_expires_at_ms
    }

    /// Returns true when the active offer should be replaced before expiry.
    pub fn offer_needs_refresh_now(&self) -> Result<bool, VirtualPhoneError> {
        let now_ms = unix_ms()?;
        Ok(self
            .offer_expires_at_ms
            .is_some_and(|expires| now_ms.saturating_add(OFFER_REFRESH_MARGIN_MS) >= expires))
    }

    /// Cancels the active offer and removes `pairing_offer.txt`.
    pub fn clear_pairing_offer(&mut self) -> Result<(), VirtualPhoneError> {
        self.transport.cancel_pairing_offer()?;
        self.offer_expires_at_ms = None;
        remove_file_if_exists(&self.paths.pairing_offer_file())
    }

    /// Persists newly paired client fingerprints learned from the transport.
    /// Returns the fingerprints added since the last sync.
    pub fn sync_paired_clients(&mut self) -> Result<Vec<[u8; 32]>, VirtualPhoneError> {
        let live = self.transport.paired_clients();
        let mut newly = Vec::new();
        let mut merged = self.persisted_paired.clone();
        for client in live {
            if !merged.contains(&client.fingerprint) {
                merged.push(client.fingerprint);
                newly.push(client.fingerprint);
            }
        }
        if !newly.is_empty() {
            atomic_write(
                &self.paths.paired_clients_file(),
                format_paired_clients(&merged).as_bytes(),
            )?;
            self.persisted_paired = merged;
        }
        Ok(newly)
    }

    /// Stops the listener and removes transient pairing state. Identity,
    /// store, key, and paired-client files are left intact.
    pub fn shutdown(mut self) -> Result<(), VirtualPhoneError> {
        let _ = self.sync_paired_clients();
        let _ = self.transport.cancel_pairing_offer();
        let _ = remove_file_if_exists(&self.paths.pairing_offer_file());
        self.transport.shutdown()?;
        Ok(())
    }
}

/// Validates a 64-character hexadecimal control token.
#[must_use]
pub fn is_valid_control_token(token: &str) -> bool {
    token.len() == 64 && token.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// Returns the control token path for an optional service data directory.
#[must_use]
pub fn default_control_token_path(service_data_dir: Option<&Path>) -> PathBuf {
    match service_data_dir {
        Some(directory) => control_token_path(directory),
        None => control_token_path(&default_data_dir()),
    }
}

/// Reads and validates a control token file.
pub fn read_control_token(path: &Path) -> Result<Zeroizing<String>, VirtualPhoneError> {
    let stored = fs::read_to_string(path).map_err(|error| {
        VirtualPhoneError::Config(format!(
            "cannot read control token {}: {error}",
            path.display()
        ))
    })?;
    let token = stored.trim();
    if !is_valid_control_token(token) {
        return Err(VirtualPhoneError::Config(format!(
            "control token {} must contain exactly 64 hexadecimal characters",
            path.display()
        )));
    }
    Ok(Zeroizing::new(token.to_owned()))
}

/// Parses `paired_clients.txt`: one 64-character lowercase hex fingerprint per
/// line. Malformed or all-zero entries are rejected; duplicates are collapsed.
pub fn parse_paired_clients(text: &str) -> Result<Vec<[u8; 32]>, VirtualPhoneError> {
    let mut clients = Vec::new();
    for (index, raw_line) in text.lines().enumerate() {
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        let line_number = index + 1;
        if line.len() != 64
            || !line
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        {
            return Err(VirtualPhoneError::PairedClients(format!(
                "paired_clients.txt line {line_number} must be exactly 64 lowercase hexadecimal characters"
            )));
        }
        let mut fingerprint = [0_u8; 32];
        hex::decode_to_slice(line, &mut fingerprint).map_err(|error| {
            VirtualPhoneError::PairedClients(format!(
                "paired_clients.txt line {line_number} is not valid hex: {error}"
            ))
        })?;
        if fingerprint.iter().all(|byte| *byte == 0) {
            return Err(VirtualPhoneError::PairedClients(format!(
                "paired_clients.txt line {line_number} must not be all zero"
            )));
        }
        if !clients.contains(&fingerprint) {
            clients.push(fingerprint);
        }
    }
    Ok(clients)
}

/// Formats fingerprints as lowercase hex lines for `paired_clients.txt`.
#[must_use]
pub fn format_paired_clients(fingerprints: &[[u8; 32]]) -> String {
    let mut output = String::new();
    for fingerprint in fingerprints {
        output.push_str(&hex::encode(fingerprint));
        output.push('\n');
    }
    output
}

/// Loads `paired_clients.txt`, returning `Ok(None)` when the file does not
/// exist and `Ok(Some(list))` when it does. Malformed entries are rejected.
pub fn load_paired_clients_file(path: &Path) -> Result<Option<Vec<[u8; 32]>>, VirtualPhoneError> {
    match fs::read_to_string(path) {
        Ok(text) => parse_paired_clients(&text).map(Some),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(VirtualPhoneError::Io(error)),
    }
}

/// Pairs `offer_code` through the local service control API and connects to the
/// newly paired server. Connection-refused errors are retried until `wait`
/// elapses; a successful pair followed by connect errors is retried the same
/// way (the offer is never re-submitted after pairing succeeds).
pub fn auto_pair_and_connect(
    control_addr: &str,
    token: &str,
    offer_code: &str,
    pair_name: &str,
    wait: Duration,
) -> Result<AutoPairOutcome, VirtualPhoneError> {
    let offer_code = offer_code.trim();
    if offer_code.is_empty() {
        return Err(VirtualPhoneError::Config(
            "pairing offer code must not be empty".to_owned(),
        ));
    }
    let pair_name = pair_name.trim();
    if pair_name.is_empty() {
        return Err(VirtualPhoneError::Config(
            "pair name must not be empty".to_owned(),
        ));
    }
    let deadline = Instant::now()
        .checked_add(wait)
        .ok_or_else(|| VirtualPhoneError::Config("auto-pair wait is too large".to_owned()))?;

    let mut client = connect_control_with_retry(control_addr, token, deadline)?;
    let pair_result: PairResult = client.call(ControlCommand::Pair {
        offer: offer_code.to_owned(),
        name: Some(pair_name.to_owned()),
    })?;
    let server_id = pair_result.server.server_id.clone();
    loop {
        match client.call::<ConnectResult>(ControlCommand::Connect {
            server_id: server_id.clone(),
        }) {
            Ok(result) => {
                return Ok(AutoPairOutcome {
                    server: pair_result.server,
                    connection: result.connection,
                });
            }
            Err(error) => {
                let retryable = matches!(
                    &error,
                    ControlClientError::Io(_)
                        | ControlClientError::Framing(_)
                        | ControlClientError::Remote(_)
                );
                if !retryable || Instant::now() >= deadline {
                    return Err(VirtualPhoneError::Control(error));
                }
                if matches!(
                    &error,
                    ControlClientError::Io(_) | ControlClientError::Framing(_)
                ) {
                    client = connect_control_with_retry(control_addr, token, deadline)?;
                }
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    return Err(VirtualPhoneError::Control(error));
                }
                thread::sleep(CONTROL_RETRY_INTERVAL.min(remaining));
            }
        }
    }
}

/// Fetches the service status report over the loopback control API.
pub fn fetch_control_status(
    control_addr: &str,
    token: &str,
) -> Result<StatusReport, VirtualPhoneError> {
    let mut client = ControlClient::connect(control_addr, token)?;
    Ok(client.status()?)
}

/// Writes, flushes, reads back, unmaps, and re-reads the last block of the
/// connected remote disk through the service control API.
pub fn verify_remote_io(
    control_addr: &str,
    token: &str,
) -> Result<VerifyIoReport, VirtualPhoneError> {
    let mut client = ControlClient::connect(control_addr, token)?;
    let status = client.status()?;
    let connection = status.connection.ok_or_else(|| {
        VirtualPhoneError::VerifyIo(
            "service has no active connection; pair and connect first".to_owned(),
        )
    })?;
    if connection.read_only {
        return Err(VirtualPhoneError::VerifyIo(
            "connected volume is read-only".to_owned(),
        ));
    }
    if !connection.trim_allowed {
        return Err(VirtualPhoneError::VerifyIo(
            "connected volume has TRIM disabled; UNMAP verification requires TRIM".to_owned(),
        ));
    }
    if connection.block_size == 0
        || connection.block_size > MAX_VERIFY_BLOCK_SIZE
        || !connection.block_size.is_power_of_two()
    {
        return Err(VirtualPhoneError::VerifyIo(format!(
            "unsupported block size {}",
            connection.block_size
        )));
    }
    if connection.total_blocks == 0 {
        return Err(VirtualPhoneError::VerifyIo(
            "connected volume has zero blocks".to_owned(),
        ));
    }
    let lba = connection.total_blocks - 1;
    let block_size = connection.block_size;
    let block_count = 1_u32;
    let pattern = verify_pattern(block_size);
    let encoded = BASE64.encode(&pattern);

    let write_result =
        client.call::<hyperdrive_control_api::RemoteWriteResult>(ControlCommand::RemoteWrite {
            lba,
            data: encoded,
            fua: true,
        })?;
    if write_result.lba != lba || write_result.block_count != block_count || !write_result.fua {
        return Err(VirtualPhoneError::VerifyIo(format!(
            "unexpected write result (lba={}, block_count={}, fua={})",
            write_result.lba, write_result.block_count, write_result.fua
        )));
    }

    let flush_result =
        client.call::<hyperdrive_control_api::RemoteFlushResult>(ControlCommand::RemoteFlush {
            transaction_id: Some(1),
        })?;

    let read_result =
        client.call::<hyperdrive_control_api::RemoteReadResult>(ControlCommand::RemoteRead {
            lba,
            block_count,
        })?;
    let read_bytes = decode_remote_read(&read_result, lba, block_count, pattern.len())?;
    if read_bytes != pattern {
        let first_mismatch = read_bytes
            .iter()
            .zip(pattern.iter())
            .position(|(actual, expected)| actual != expected)
            .unwrap_or(0);
        return Err(VirtualPhoneError::VerifyIo(format!(
            "readback mismatch at offset {first_mismatch}"
        )));
    }

    let unmap_result =
        client.call::<hyperdrive_control_api::RemoteUnmapResult>(ControlCommand::RemoteUnmap {
            lba,
            block_count,
        })?;
    if unmap_result.lba != lba
        || unmap_result.block_count != block_count
        || unmap_result.unmapped_blocks != u64::from(block_count)
    {
        return Err(VirtualPhoneError::VerifyIo(format!(
            "unexpected unmap result (lba={}, block_count={}, unmapped_blocks={})",
            unmap_result.lba, unmap_result.block_count, unmap_result.unmapped_blocks
        )));
    }

    let after_unmap =
        client.call::<hyperdrive_control_api::RemoteReadResult>(ControlCommand::RemoteRead {
            lba,
            block_count,
        })?;
    let zero_bytes = decode_remote_read(&after_unmap, lba, block_count, pattern.len())?;
    if let Some(offset) = zero_bytes.iter().position(|byte| *byte != 0) {
        return Err(VirtualPhoneError::VerifyIo(format!(
            "unmapped block is not zero at offset {offset}"
        )));
    }

    Ok(VerifyIoReport {
        lba,
        block_size,
        block_count,
        write_committed_sequence: flush_result.committed_sequence,
        unmapped_blocks: unmap_result.unmapped_blocks,
    })
}

fn decode_remote_read(
    result: &hyperdrive_control_api::RemoteReadResult,
    expected_lba: u64,
    expected_blocks: u32,
    expected_len: usize,
) -> Result<Vec<u8>, VirtualPhoneError> {
    if result.lba != expected_lba || result.block_count != expected_blocks {
        return Err(VirtualPhoneError::VerifyIo(format!(
            "unexpected read result (lba={}, block_count={})",
            result.lba, result.block_count
        )));
    }
    let bytes = BASE64.decode(result.data.as_bytes()).map_err(|error| {
        VirtualPhoneError::VerifyIo(format!("read data is not valid base64: {error}"))
    })?;
    if bytes.len() != expected_len || result.byte_len != expected_len {
        return Err(VirtualPhoneError::VerifyIo(format!(
            "read length mismatch (decoded {}, reported {}, expected {expected_len})",
            bytes.len(),
            result.byte_len
        )));
    }
    Ok(bytes)
}

fn verify_pattern(block_size: u32) -> Vec<u8> {
    let length = block_size as usize;
    let mut pattern = Vec::with_capacity(length);
    for index in 0..length {
        // Deterministic nonzero pattern cycling through 1..=251.
        let value = (index % 251) + 1;
        pattern.push(u8::try_from(value).unwrap_or(1));
    }
    pattern
}

fn connect_control_with_retry(
    control_addr: &str,
    token: &str,
    deadline: Instant,
) -> Result<ControlClient, VirtualPhoneError> {
    loop {
        match ControlClient::connect(control_addr, token) {
            Ok(client) => return Ok(client),
            Err(error) => {
                let retryable = matches!(
                    &error,
                    ControlClientError::Io(_) | ControlClientError::Framing(_)
                );
                if !retryable || Instant::now() >= deadline {
                    return Err(VirtualPhoneError::Control(error));
                }
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    return Err(VirtualPhoneError::Control(error));
                }
                thread::sleep(CONTROL_RETRY_INTERVAL.min(remaining));
            }
        }
    }
}

fn validate_config(config: &VirtualPhoneConfig) -> Result<(), VirtualPhoneError> {
    if config.data_dir.as_os_str().is_empty() {
        return Err(VirtualPhoneError::Config(
            "data directory must not be empty".to_owned(),
        ));
    }
    if config.advertise_host.is_empty() {
        return Err(VirtualPhoneError::Config(
            "advertised host must not be empty".to_owned(),
        ));
    }
    if config.advertise_host.chars().any(char::is_whitespace) {
        return Err(VirtualPhoneError::Config(
            "advertised host must not contain whitespace".to_owned(),
        ));
    }
    if config.device_name.is_empty() {
        return Err(VirtualPhoneError::Config(
            "device name must not be empty".to_owned(),
        ));
    }
    if config.device_name.len() > MAX_NAME_LEN {
        return Err(VirtualPhoneError::Config(format!(
            "device name must not exceed {MAX_NAME_LEN} UTF-8 bytes"
        )));
    }
    if config.pair_name.is_empty() {
        return Err(VirtualPhoneError::Config(
            "pair name must not be empty".to_owned(),
        ));
    }
    if config.capacity_blocks == 0 || config.capacity_blocks > MAX_CAPACITY_BLOCKS {
        return Err(VirtualPhoneError::Config(format!(
            "capacity must be between 1 and {MAX_CAPACITY_BLOCKS} 4 KiB blocks"
        )));
    }
    if config.journal_bytes < MIN_JOURNAL_BYTES
        || !config.journal_bytes.is_multiple_of(GEOMETRY_ALIGNMENT)
    {
        return Err(VirtualPhoneError::Config(format!(
            "journal size must be at least {MIN_JOURNAL_BYTES} bytes and a multiple of {GEOMETRY_ALIGNMENT} bytes"
        )));
    }
    if config.checkpoint_bytes < MIN_CHECKPOINT_BYTES
        || !config.checkpoint_bytes.is_multiple_of(GEOMETRY_ALIGNMENT)
    {
        return Err(VirtualPhoneError::Config(format!(
            "checkpoint size must be at least {MIN_CHECKPOINT_BYTES} bytes and a multiple of {GEOMETRY_ALIGNMENT} bytes"
        )));
    }
    Ok(())
}

fn map_encrypted_open_error(error: StoreError, paths: &VirtualPhonePaths) -> VirtualPhoneError {
    match error {
        StoreError::NotEncrypted => VirtualPhoneError::Config(format!(
            "{} is a plaintext block store; re-run with --plaintext.",
            paths.store_file().display()
        )),
        StoreError::WrongKey => VirtualPhoneError::Config(format!(
            "{} does not match {} (wrong key). If this store was created with --plaintext, re-run with --plaintext.",
            paths.store_file().display(),
            paths.volume_key_file().display()
        )),
        other => VirtualPhoneError::Store(other),
    }
}

fn map_plaintext_open_error(error: StoreError, paths: &VirtualPhonePaths) -> VirtualPhoneError {
    match error {
        StoreError::Encrypted => VirtualPhoneError::Config(format!(
            "{} is an encrypted block store; re-run without --plaintext so volume.key is used.",
            paths.store_file().display()
        )),
        other => VirtualPhoneError::Store(other),
    }
}

fn read_disk_uuid(path: &Path) -> Result<[u8; 16], VirtualPhoneError> {
    let text = fs::read_to_string(path)?;
    let trimmed = text.trim();
    if trimmed.len() != 32
        || !trimmed
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        return Err(VirtualPhoneError::Config(format!(
            "{} must contain exactly 32 lowercase hexadecimal characters",
            path.display()
        )));
    }
    let mut bytes = [0_u8; 16];
    hex::decode_to_slice(trimmed, &mut bytes).map_err(|error| {
        VirtualPhoneError::Config(format!("{} is not valid hex: {error}", path.display()))
    })?;
    if bytes.iter().all(|byte| *byte == 0) {
        return Err(VirtualPhoneError::Config(format!(
            "{} must not be all zero",
            path.display()
        )));
    }
    Ok(bytes)
}

fn read_volume_key(path: &Path) -> Result<Zeroizing<[u8; 32]>, VirtualPhoneError> {
    let bytes = Zeroizing::new(fs::read(path)?);
    if bytes.len() != 32 {
        return Err(VirtualPhoneError::Config(format!(
            "{} must contain exactly 32 raw bytes (found {})",
            path.display(),
            bytes.len()
        )));
    }
    let mut key = [0_u8; 32];
    key.copy_from_slice(&bytes);
    if key.iter().all(|byte| *byte == 0) {
        return Err(VirtualPhoneError::Config(format!(
            "{} must not be an all-zero key",
            path.display()
        )));
    }
    Ok(Zeroizing::new(key))
}

fn random_nonzero_array<const N: usize>() -> Result<[u8; N], VirtualPhoneError> {
    let mut bytes = [0_u8; N];
    loop {
        getrandom::fill(&mut bytes).map_err(|_| VirtualPhoneError::Random)?;
        if bytes.iter().any(|byte| *byte != 0) {
            return Ok(bytes);
        }
    }
}

fn random_nonzero_u64() -> Result<u64, VirtualPhoneError> {
    Ok(u64::from_be_bytes(random_nonzero_array::<8>()?))
}

fn unix_ms() -> Result<u64, VirtualPhoneError> {
    let duration = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|error| {
            VirtualPhoneError::Clock(format!("system clock is before the Unix epoch: {error}"))
        })?;
    u64::try_from(duration.as_millis())
        .map_err(|_| VirtualPhoneError::Clock("system clock is out of range".to_owned()))
}

fn format_endpoint(host: &str, port: u16) -> String {
    if host.contains(':') && !host.starts_with('[') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    }
}

fn atomic_write(path: &Path, bytes: &[u8]) -> Result<(), VirtualPhoneError> {
    let parent = path.parent().ok_or_else(|| {
        VirtualPhoneError::Config(format!(
            "target path {} has no parent directory",
            path.display()
        ))
    })?;
    fs::create_dir_all(parent)?;
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| {
            VirtualPhoneError::Config(format!(
                "target path {} has no valid file name",
                path.display()
            ))
        })?;
    let counter = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let temp = parent.join(format!(".{file_name}.tmp-{}-{counter}", std::process::id()));
    let result = (|| -> Result<(), VirtualPhoneError> {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temp, path)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}

fn remove_file_if_exists(path: &Path) -> Result<(), VirtualPhoneError> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(VirtualPhoneError::Io(error)),
    }
}
