//! Core service runtime: identity, paired-server registry, remote HDP
//! connection management, encrypted vault, logger, and control-command
//! execution.

use std::fmt;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine as _;
use hdp::payload::SESSION_FLAG_ALLOW_TRIM;
use hdp::session::{ClientConfig, SessionState, Timeouts};
use hyperdrive_control_api::{
    ConnectResult, ConnectionSummary, ControlCommand, DisconnectResult, DriverBridgeStatus,
    FpsMonitorStatus, GamingModeResult, IscsiStatus, IscsiToggleResult, PairResult,
    PairedServerSummary, PingResult, RemoteFlushResult, RemoteReadResult, RemoteUnmapResult,
    RemoteWriteResult, StatusReport, VaultFlushResult, VaultReadResult, VaultTrimResult,
    VaultWriteResult,
};
use hyperdrive_iscsi::{
    BlockBackend, IscsiServer, ServerConfig as IscsiServerConfig, ServerError as IscsiServerError,
};
use hyperdrive_secure_transport::DeviceIdentity;
use hyperdrive_storage::Durability;
use hyperdrive_translator::TranslatorError;
use hyperdrive_windows_abi::{
    AbiError, HdxDeviceConfig, HdxDeviceState, HdxVersionInfo, HDX_ABI_VERSION, HDX_PRODUCT_ID,
    HDX_VENDOR_ID,
};
use hyperdrive_windows_connection::{
    ConnectionConfig, ConnectionError, MaintenanceOutcome, PinnedConnection,
};
use serde_json::Value;
use zeroize::Zeroizing;

use crate::config::{atomic_write, ServiceConfig, ServicePaths};
use crate::driver_bridge::{process_request_packet, BridgeGeometry, RemoteBackend};
use crate::error::ServiceError;
use crate::identity::load_or_create_identity;
use crate::iscsi::{metrics_to_control, ServiceIscsiBackend};
use crate::logging::{unix_ms, Logger};
use crate::paired::{
    load_paired, normalize_server_name, save_paired, upsert_pairing, PairedServerRecord,
};
use crate::pairing::pair_with_offer;
use crate::present_monitor::PresentMonitor;
use crate::vault::{VaultCreateParams, VaultKeyMode, VaultManager};

/// Maximum number of blocks accepted in a single remote or vault I/O request.
pub const MAX_REMOTE_IO_BLOCKS: u32 = 1024;
/// HDP client identifier reported by the service.
const HDP_CLIENT_ID: u64 = 1;
/// Name reported in `PingResult`.
const SERVICE_NAME: &str = "hyperdrive-service";

pub(crate) struct ActiveConnection {
    server_id: String,
    endpoint: String,
    pub(crate) connection: PinnedConnection,
    /// Whether the last maintenance pass left this connection suspended and
    /// has already been reported in the service log.
    suspended_logged: bool,
}

impl fmt::Debug for ActiveConnection {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ActiveConnection")
            .field("server_id", &self.server_id)
            .field("endpoint", &self.endpoint)
            .finish()
    }
}

#[derive(Clone, Debug, Default)]
struct DriverBridgeState {
    active: bool,
    driver_version: Option<String>,
    abi_version: Option<u32>,
    max_inflight: u32,
    queue_depth: u32,
    in_flight: u32,
    completed_requests: u64,
    failed_requests: u64,
    last_error: Option<String>,
    last_error_unix_ms: Option<u64>,
}

#[derive(Debug)]
struct IscsiRuntimeState {
    /// Persisted/desired enabled flag. May be true while `server` is `None`
    /// when startup failed (for example a port conflict) until the next
    /// successful enable attempt or explicit disable.
    enabled: bool,
    server: Option<IscsiServer>,
    /// Last start/bind or persistence failure, cleared on success.
    error: Option<String>,
}

/// Shared service state used by the control server, driver bridge, and tests.
pub struct Runtime {
    paths: ServicePaths,
    config: ServiceConfig,
    identity: Arc<DeviceIdentity>,
    identity_created: bool,
    paired: Mutex<Vec<PairedServerRecord>>,
    connection: Arc<Mutex<Option<ActiveConnection>>>,
    vault: VaultManager,
    logger: Logger,
    control_token: Zeroizing<String>,
    control_addr: Mutex<String>,
    next_transaction_id: Arc<AtomicU64>,
    driver_bridge: Mutex<DriverBridgeState>,
    gaming_mode: AtomicBool,
    iscsi_backend: Arc<ServiceIscsiBackend>,
    iscsi: Mutex<IscsiRuntimeState>,
    fps_monitor: PresentMonitor,
}

impl fmt::Debug for Runtime {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Runtime")
            .field("paths", &self.paths)
            .field("config", &self.config)
            .field(
                "identity_fingerprint",
                &hex::encode(self.identity.fingerprint()),
            )
            .field("identity_created", &self.identity_created)
            .field("paired_count", &self.paired_count())
            .field("connected", &self.is_connected())
            .field("vault", &self.vault)
            .finish_non_exhaustive()
    }
}

impl Runtime {
    /// Loads or initializes all persistent service state.
    pub fn new(paths: ServicePaths, config: ServiceConfig) -> Result<Self, ServiceError> {
        config.validate()?;
        paths.ensure_directories()?;
        let (identity, identity_created) = load_or_create_identity(&paths.identity_file())?;
        let paired = load_paired(&paths.paired_file())?;
        let logger = Logger::with_file(&paths.log_file());
        logger.info(format!(
            "service runtime starting (version {}, data dir {})",
            env!("CARGO_PKG_VERSION"),
            paths.root().display()
        ));
        if identity_created {
            logger.info(format!(
                "generated and DPAPI-protected new service identity {}",
                hex::encode(identity.device_id())
            ));
        }
        let token_path = paths.control_token_file();
        let control_token = load_or_create_control_token(&token_path)?;
        let vault = VaultManager::new(&paths, &config.vault_name);
        let control_addr = config.bind_addr.clone();
        let gaming_mode = config.gaming_mode;
        let iscsi_enabled = config.iscsi_enabled;
        let connection = Arc::new(Mutex::new(None));
        let next_transaction_id = Arc::new(AtomicU64::new(1));
        let iscsi_backend = Arc::new(ServiceIscsiBackend::new(
            Arc::clone(&connection),
            Arc::clone(&next_transaction_id),
            config.iscsi_read_only,
        ));
        let runtime = Self {
            paths,
            config,
            identity: Arc::new(identity),
            identity_created,
            paired: Mutex::new(paired),
            connection,
            vault,
            logger,
            control_token,
            control_addr: Mutex::new(control_addr),
            next_transaction_id,
            driver_bridge: Mutex::new(DriverBridgeState::default()),
            gaming_mode: AtomicBool::new(gaming_mode),
            iscsi_backend,
            iscsi: Mutex::new(IscsiRuntimeState {
                enabled: iscsi_enabled,
                server: None,
                error: None,
            }),
            fps_monitor: PresentMonitor::new(),
        };
        if iscsi_enabled {
            runtime.start_iscsi_at_boot();
        }
        Ok(runtime)
    }

    /// Attempts to start the iSCSI listener configured at boot. A failure is
    /// logged and exposed through [`Self::iscsi_status`] (and therefore
    /// `Status`) instead of failing service startup, so the control API stays
    /// reachable to retry or disable the target.
    fn start_iscsi_at_boot(&self) {
        let mut state = match self.iscsi.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        match self.spawn_iscsi_server() {
            Ok(server) => {
                let listen_addr = server.local_addr();
                state.server = Some(server);
                state.error = None;
                self.logger.info(format!(
                    "iSCSI target listening on {listen_addr} (target {})",
                    self.config.iscsi_target_name
                ));
            }
            Err(error) => {
                let message = format!("iSCSI target failed to start: {error}");
                state.error = Some(message.clone());
                self.logger.warn(message);
            }
        }
    }

    fn spawn_iscsi_server(&self) -> Result<IscsiServer, IscsiServerError> {
        let bind_addr = self.config.iscsi_bind_addr.parse().map_err(|_| {
            IscsiServerError::InvalidConfig(format!(
                "iscsi_bind_addr {:?} is not a socket address",
                self.config.iscsi_bind_addr
            ))
        })?;
        let config = IscsiServerConfig {
            bind_addr,
            target_name: self.config.iscsi_target_name.clone(),
            ..IscsiServerConfig::default()
        };
        let backend: Arc<dyn BlockBackend> = self.iscsi_backend.clone();
        IscsiServer::start(config, backend)
    }

    #[must_use]
    pub fn paths(&self) -> &ServicePaths {
        &self.paths
    }

    /// Returns the configuration loaded at startup. For settings that can
    /// change at runtime (Gaming Mode), use [`Self::gaming_mode`].
    #[must_use]
    pub fn config(&self) -> &ServiceConfig {
        &self.config
    }

    #[must_use]
    pub fn identity(&self) -> &Arc<DeviceIdentity> {
        &self.identity
    }

    #[must_use]
    pub fn identity_created(&self) -> bool {
        self.identity_created
    }

    #[must_use]
    pub fn logger(&self) -> &Logger {
        &self.logger
    }

    #[must_use]
    pub fn vault(&self) -> &VaultManager {
        &self.vault
    }

    #[must_use]
    pub fn control_token(&self) -> &str {
        &self.control_token
    }

    /// Updates the reported control listener address (the actual bound port
    /// may differ from the configured port when port 0 was requested).
    pub fn set_control_addr(&self, address: String) {
        if let Ok(mut guard) = self.control_addr.lock() {
            *guard = address;
        }
    }

    /// Returns whether the driver bridge loop has been marked active.
    #[must_use]
    pub fn driver_bridge_configured(&self) -> bool {
        self.config.driver_bridge
    }

    /// Returns whether the driver bridge loop has been marked active.
    #[must_use]
    pub fn driver_bridge_active(&self) -> bool {
        self.driver_bridge
            .lock()
            .map(|guard| guard.active)
            .unwrap_or(false)
    }

    /// Marks the driver bridge thread active or inactive.
    pub fn set_driver_bridge_active(&self, active: bool) {
        if let Ok(mut guard) = self.driver_bridge.lock() {
            guard.active = active;
        }
    }

    /// Records a successful driver open and version query.
    pub fn record_driver_bridge_opened(&self, version: &HdxVersionInfo) {
        if let Ok(mut guard) = self.driver_bridge.lock() {
            guard.active = true;
            guard.driver_version = Some(format!(
                "{}.{}.{}",
                version.driver_version_major,
                version.driver_version_minor,
                version.driver_version_patch
            ));
            guard.abi_version = Some(version.abi_version);
            guard.max_inflight = version.max_inflight;
            guard.queue_depth = version.max_inflight;
            guard.last_error = None;
            guard.last_error_unix_ms = None;
        }
    }

    /// Records the latest device-state counters sampled from the driver.
    pub fn record_driver_bridge_state(&self, state: &HdxDeviceState) {
        if let Ok(mut guard) = self.driver_bridge.lock() {
            guard.queue_depth = state.queue_depth;
            guard.in_flight = state.in_flight;
            guard.completed_requests = state.completed_requests;
            guard.failed_requests = state.failed_requests;
        }
    }

    /// Records a driver bridge failure message and timestamp. Callers also
    /// call [`Self::set_driver_bridge_active`] when the bridge closes.
    pub fn record_driver_bridge_error(&self, message: impl Into<String>) {
        if let Ok(mut guard) = self.driver_bridge.lock() {
            guard.last_error = Some(message.into());
            guard.last_error_unix_ms = Some(unix_ms());
        }
    }

    fn driver_bridge_status(&self) -> DriverBridgeStatus {
        match self.driver_bridge.lock() {
            Ok(guard) => DriverBridgeStatus {
                active: guard.active,
                driver_version: guard.driver_version.clone(),
                abi_version: guard.abi_version,
                max_inflight: guard.max_inflight,
                queue_depth: guard.queue_depth,
                in_flight: guard.in_flight,
                completed_requests: guard.completed_requests,
                failed_requests: guard.failed_requests,
                last_error: guard.last_error.clone(),
                last_error_unix_ms: guard.last_error_unix_ms,
            },
            Err(_) => DriverBridgeStatus::default(),
        }
    }

    /// Returns whether Gaming Mode is enabled.
    #[must_use]
    pub fn gaming_mode(&self) -> bool {
        self.gaming_mode.load(Ordering::SeqCst)
    }

    /// Enables or disables Gaming Mode and persists the choice in
    /// `config.json`.
    pub fn set_gaming_mode(&self, enabled: bool) -> Result<GamingModeResult, ServiceError> {
        let mut updated = self.config.clone();
        updated.gaming_mode = enabled;
        updated.save_to(&self.paths.config_file())?;
        self.gaming_mode.store(enabled, Ordering::SeqCst);
        self.logger.info(if enabled {
            "gaming mode enabled (driver bridge idle polls request a 1 ms sleep instead of the normal 5 ms sleep while connected)"
        } else {
            "gaming mode disabled"
        });
        Ok(GamingModeResult { enabled })
    }

    /// Returns the FPS monitor state without starting it.
    #[must_use]
    pub fn fps_monitor_status(&self) -> FpsMonitorStatus {
        self.fps_monitor.status()
    }

    /// Starts the service-side ETW FPS monitor on explicit request. Idempotent
    /// while already running; cleans a stale session before a fresh start.
    pub fn start_fps_monitor(&self) -> Result<FpsMonitorStatus, ServiceError> {
        let status = self.fps_monitor.start()?;
        self.logger.info(format!(
            "fps monitor started (ETW session `{}`, {}-window present-call cadence)",
            status.session_name, status.window_ms
        ));
        Ok(status)
    }

    /// Stops the FPS monitor if running and returns its final status snapshot.
    pub fn stop_fps_monitor(&self) -> FpsMonitorStatus {
        let was_running = self.fps_monitor.is_running();
        let status = self.fps_monitor.stop();
        if was_running {
            self.logger.info("fps monitor stopped");
        }
        status
    }

    /// Stops the FPS monitor during service shutdown without logging a stop
    /// when no session was running.
    pub fn shutdown_fps_monitor(&self) {
        let was_running = self.fps_monitor.is_running();
        self.fps_monitor.shutdown();
        if was_running {
            self.logger
                .info("fps monitor stopped during service shutdown");
        }
    }

    /// Returns whether the iSCSI target is enabled in runtime state.
    #[must_use]
    pub fn iscsi_enabled(&self) -> bool {
        match self.iscsi.lock() {
            Ok(guard) => guard.enabled,
            Err(poisoned) => poisoned.into_inner().enabled,
        }
    }

    /// Returns the iSCSI target state, listener address, and live metrics.
    #[must_use]
    pub fn iscsi_status(&self) -> IscsiStatus {
        let state = match self.iscsi.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        let metrics = state
            .server
            .as_ref()
            .map(|server| metrics_to_control(&server.metrics()))
            .unwrap_or_default();
        IscsiStatus {
            enabled: state.enabled,
            running: state.server.is_some(),
            bind_addr: self.config.iscsi_bind_addr.clone(),
            listen_addr: state
                .server
                .as_ref()
                .map(|server| server.local_addr().to_string()),
            target_name: self.config.iscsi_target_name.clone(),
            read_only: self.config.iscsi_read_only,
            metrics,
            error: state.error.clone(),
        }
    }

    /// Stops the iSCSI listener if it is running without changing the
    /// persisted `iscsi_enabled` setting. Called during service shutdown.
    pub fn shutdown_iscsi(&self) {
        let server = match self.iscsi.lock() {
            Ok(mut guard) => guard.server.take(),
            Err(poisoned) => {
                let mut guard = poisoned.into_inner();
                guard.server.take()
            }
        };
        if let Some(server) = server {
            server.shutdown();
            self.logger.info("iSCSI target listener stopped");
        }
    }

    /// Enables or disables the loopback iSCSI target. Persists
    /// `iscsi_enabled` in `config.json` only after the listener starts or
    /// stops successfully. Enabling when already running is idempotent;
    /// enabling after a failed boot start retries the listener.
    pub fn set_iscsi(&self, enabled: bool) -> Result<IscsiToggleResult, ServiceError> {
        let mut state = self
            .iscsi
            .lock()
            .map_err(|_| ServiceError::Internal("iSCSI state lock is poisoned".to_owned()))?;
        if enabled {
            if state.server.is_none() {
                let server = match self.spawn_iscsi_server() {
                    Ok(server) => server,
                    Err(error) => {
                        let message = format!("iSCSI target failed to start: {error}");
                        state.error = Some(message.clone());
                        self.logger.warn(message.clone());
                        return Err(match error {
                            IscsiServerError::InvalidConfig(_) => ServiceError::Config(message),
                            IscsiServerError::Bind { .. } | IscsiServerError::Io(_) => {
                                ServiceError::Internal(message)
                            }
                        });
                    }
                };
                let mut updated = self.config.clone();
                updated.iscsi_enabled = true;
                if let Err(error) = updated.save_to(&self.paths.config_file()) {
                    server.shutdown();
                    let message = format!("could not persist iscsi_enabled: {error}");
                    state.error = Some(message);
                    return Err(error);
                }
                let listen_addr = server.local_addr();
                state.server = Some(server);
                self.logger.info(format!(
                    "iSCSI target enabled and listening on {listen_addr} (target {})",
                    self.config.iscsi_target_name
                ));
            }
            state.enabled = true;
            state.error = None;
        } else {
            let was_enabled = state.enabled;
            let was_running = state.server.is_some();
            if let Some(server) = state.server.take() {
                server.shutdown();
            }
            let mut updated = self.config.clone();
            updated.iscsi_enabled = false;
            if let Err(error) = updated.save_to(&self.paths.config_file()) {
                let message = format!("could not persist iscsi_enabled: {error}");
                state.error = Some(message);
                return Err(error);
            }
            state.enabled = false;
            state.error = None;
            if was_running || was_enabled {
                self.logger.info("iSCSI target disabled");
            }
        }
        Ok(IscsiToggleResult {
            enabled: state.enabled,
        })
    }

    /// Returns whether the service currently holds an active, bootstrapped
    /// HDP connection.
    #[must_use]
    pub fn is_connected(&self) -> bool {
        self.connection
            .lock()
            .map(|guard| {
                guard.as_ref().is_some_and(|active| {
                    active.connection.session_state() == SessionState::Active
                        && active.connection.ready_info().is_some()
                })
            })
            .unwrap_or(false)
    }

    /// Runs one non-blocking maintenance pass over the active connection.
    ///
    /// The main service loop calls this regularly so idle heartbeat timers
    /// advance and transport loss or heartbeat timeouts are detected while no
    /// request is pending. Suspended connections stay registered so the next
    /// operation can lazily reconnect with `SESSION_RESET`. Terminal failures
    /// are reported once and the connection is dropped.
    pub fn maintain_connection(&self) {
        let mut guard = match self.connection.try_lock() {
            Ok(guard) => guard,
            // An in-flight operation holds the connection and is already
            // driving its timers/reads; never stall the service loop on it.
            Err(std::sync::TryLockError::WouldBlock) => return,
            Err(std::sync::TryLockError::Poisoned(poisoned)) => poisoned.into_inner(),
        };
        let Some(active) = guard.as_mut() else {
            return;
        };
        match active.connection.maintain() {
            MaintenanceOutcome::Active => {
                if active.suspended_logged {
                    active.suspended_logged = false;
                    let session = active
                        .connection
                        .ready_info()
                        .map(|ready| ready.session_id.to_string())
                        .unwrap_or_else(|| "unknown".to_owned());
                    self.logger.info(format!(
                        "connection to {} recovered (session {session})",
                        active.endpoint
                    ));
                }
            }
            MaintenanceOutcome::Suspended => {
                if !active.suspended_logged {
                    active.suspended_logged = true;
                    self.logger.warn(format!(
                        "connection to {} suspended; will reconnect on next operation",
                        active.endpoint
                    ));
                }
            }
            MaintenanceOutcome::Terminal => {
                let endpoint = active.endpoint.clone();
                let state = active.connection.session_state();
                let _ = guard.take();
                self.logger.warn(format!(
                    "connection to {endpoint} failed terminally (state {state}); disconnected"
                ));
            }
        }
    }

    /// Lazily reconnects or refreshes a connection before new I/O and logs
    /// recovery once after a suspended period.
    fn prepare_active(&self, active: &mut ActiveConnection) -> Result<(), ConnectionError> {
        active.connection.ensure_ready()?;
        if active.suspended_logged {
            active.suspended_logged = false;
            let session = active
                .connection
                .ready_info()
                .map(|ready| ready.session_id.to_string())
                .unwrap_or_else(|| "unknown".to_owned());
            self.logger.info(format!(
                "reconnected to {} (session {session})",
                active.endpoint
            ));
        }
        Ok(())
    }

    fn paired_count(&self) -> usize {
        self.paired.lock().map(|guard| guard.len()).unwrap_or(0)
    }

    /// Generates the next nonzero transaction/request identifier.
    pub fn next_transaction_id(&self) -> u64 {
        loop {
            let value = self.next_transaction_id.fetch_add(1, Ordering::Relaxed);
            if value != 0 {
                return value;
            }
        }
    }

    /// Returns the geometry of the active connection, if any.
    #[must_use]
    pub fn bridge_geometry(&self) -> Option<BridgeGeometry> {
        let guard = self.connection.lock().ok()?;
        let active = guard.as_ref()?;
        if active.connection.session_state() != SessionState::Active {
            return None;
        }
        let ready = active.connection.ready_info()?;
        Some(BridgeGeometry {
            block_size: ready.block_size,
            total_blocks: ready.total_blocks,
            read_only: ready.read_only,
            trim_allowed: ready.trim_allowed,
        })
    }

    /// Builds the ABI device configuration for the active connection.
    pub fn driver_config(&self) -> Option<HdxDeviceConfig> {
        let guard = self.connection.lock().ok()?;
        let active = guard.as_ref()?;
        if active.connection.session_state() != SessionState::Active {
            return None;
        }
        let ready = active.connection.ready_info()?;
        let mut serial = String::from("HDX-");
        let id = &active.server_id;
        serial.push_str(&id[..id.len().min(12)]);
        let config = HdxDeviceConfig::new(
            ready.total_blocks.max(1),
            ready.read_only,
            HDX_VENDOR_ID,
            HDX_PRODUCT_ID,
            serial.as_bytes(),
        )
        .ok()?;
        Some(config)
    }

    /// Executes one versioned IOCTL request packet through the current
    /// connection (or reports `NOT_CONNECTED` when idle).
    pub fn execute_driver_packet(&self, packet: &[u8]) -> Result<Vec<u8>, AbiError> {
        let mut guard = match self.connection.lock() {
            Ok(guard) => guard,
            Err(_) => {
                return process_request_packet(None, &BridgeGeometry::disconnected(), packet);
            }
        };
        if let Some(active) = guard.as_mut() {
            let ready = match self.prepare_active(active) {
                Ok(()) => active.connection.ready_info().cloned(),
                Err(_) => None,
            };
            if let Some(ready) = ready {
                let geometry = BridgeGeometry {
                    block_size: ready.block_size,
                    total_blocks: ready.total_blocks,
                    read_only: ready.read_only,
                    trim_allowed: ready.trim_allowed,
                };
                let transaction_id = self.next_transaction_id();
                let mut backend = RemoteBackend::new(&mut active.connection, transaction_id);
                return process_request_packet(Some(&mut backend), &geometry, packet);
            }
            if active.connection.session_state().is_terminal() {
                let _ = guard.take();
            }
        }
        process_request_packet(None, &BridgeGeometry::disconnected(), packet)
    }

    /// Executes one authenticated control command.
    pub fn execute_command(&self, command: ControlCommand) -> Result<Value, ServiceError> {
        match command {
            ControlCommand::Ping => to_value(PingResult {
                service: SERVICE_NAME.to_owned(),
                version: env!("CARGO_PKG_VERSION").to_owned(),
            }),
            ControlCommand::Status => to_value(self.status()?),
            ControlCommand::Logs { limit } => {
                let limit = limit.unwrap_or(200).clamp(1, 1000);
                to_value(self.logger.entries(limit))
            }
            ControlCommand::Pair { offer, name } => {
                let result = self.pair(&offer, name.as_deref())?;
                to_value(result)
            }
            ControlCommand::ListPaired => to_value(self.list_paired()?),
            ControlCommand::ForgetPaired { server_id } => {
                let remaining = self.forget_paired(&server_id)?;
                to_value(remaining)
            }
            ControlCommand::Connect { server_id } => to_value(self.connect(&server_id)?),
            ControlCommand::Disconnect => to_value(self.disconnect()),
            ControlCommand::RemoteRead { lba, block_count } => {
                to_value(self.remote_read(lba, block_count)?)
            }
            ControlCommand::RemoteWrite { lba, data, fua } => {
                to_value(self.remote_write(lba, &data, fua)?)
            }
            ControlCommand::RemoteFlush { transaction_id } => {
                to_value(self.remote_flush(transaction_id)?)
            }
            ControlCommand::RemoteUnmap { lba, block_count } => {
                to_value(self.remote_unmap(lba, block_count)?)
            }
            ControlCommand::VaultCreate {
                capacity_bytes,
                name,
                password,
                use_dpapi,
                journal_bytes,
                checkpoint_bytes,
            } => {
                let params = VaultCreateParams {
                    capacity_bytes,
                    name,
                    password,
                    use_dpapi,
                    journal_bytes,
                    checkpoint_bytes,
                };
                let mode = if params.password.is_some() && !params.use_dpapi {
                    VaultKeyMode::Password
                } else {
                    VaultKeyMode::Dpapi
                };
                let status = self.vault.create(params)?;
                self.logger
                    .info(format!("created encrypted vault (mode {})", mode.as_str()));
                to_value(status)
            }
            ControlCommand::VaultUnlock { password } => {
                let status = self.vault.unlock(password)?;
                self.logger.info("unlocked encrypted vault");
                to_value(status)
            }
            ControlCommand::VaultLock => {
                let status = self.vault.lock()?;
                self.logger.info("locked encrypted vault");
                to_value(status)
            }
            ControlCommand::VaultStatus => to_value(self.vault.status()?),
            ControlCommand::VaultRead { lba, block_count } => {
                let data = self.vault.read(lba, block_count)?;
                let byte_len = data.len();
                let mut encoded = BASE64.encode(&data);
                let result = VaultReadResult {
                    lba,
                    block_count,
                    data: std::mem::take(&mut encoded),
                    byte_len,
                };
                to_value(result)
            }
            ControlCommand::VaultWrite {
                lba,
                data,
                durability,
                fua,
            } => {
                let bytes = decode_base64(&data, "vault write data")?;
                let durability = parse_durability(durability.as_deref())?;
                let outcome = self.vault.write(lba, &bytes, durability, fua)?;
                let block_size = hyperdrive_storage::BLOCK_SIZE;
                let block_count = u32::try_from(bytes.len() / block_size).unwrap_or(0);
                let durability_name = match durability {
                    Durability::Journal => "journal",
                    Durability::Data => "data",
                };
                to_value(VaultWriteResult {
                    lba,
                    block_count,
                    transaction_id: outcome.transaction_id,
                    durability: if fua {
                        "fua".to_owned()
                    } else {
                        durability_name.to_owned()
                    },
                    flushed_sequence: outcome.flushed_sequence,
                })
            }
            ControlCommand::VaultFlush => {
                let (committed_sequence, generation) = self.vault.flush()?;
                to_value(VaultFlushResult {
                    committed_sequence,
                    generation,
                })
            }
            ControlCommand::VaultTrim { lba, block_count } => {
                let transaction_id = self.vault.trim(lba, block_count)?;
                to_value(VaultTrimResult {
                    lba,
                    block_count,
                    transaction_id,
                })
            }
            ControlCommand::SetGamingMode { enabled } => to_value(self.set_gaming_mode(enabled)?),
            ControlCommand::SetIscsi { enabled } => to_value(self.set_iscsi(enabled)?),
            ControlCommand::StartFpsMonitor => to_value(self.start_fps_monitor()?),
            ControlCommand::StopFpsMonitor => to_value(self.stop_fps_monitor()),
            ControlCommand::FpsMonitorStatus => to_value(self.fps_monitor_status()),
        }
    }

    /// Returns a full service status report.
    pub fn status(&self) -> Result<StatusReport, ServiceError> {
        let paired = self.list_paired()?;
        let connection = self.connection_summary();
        let vault = self.vault.status()?;
        let control_addr = self
            .control_addr
            .lock()
            .map(|guard| guard.clone())
            .unwrap_or_else(|_| self.config.bind_addr.clone());
        Ok(StatusReport {
            service_version: env!("CARGO_PKG_VERSION").to_owned(),
            abi_version: HDX_ABI_VERSION,
            data_dir: self.paths.root().display().to_string(),
            control_addr,
            identity_fingerprint: hex::encode(self.identity.fingerprint()),
            identity_device_id: hex::encode(self.identity.device_id()),
            paired_servers: paired,
            connection,
            vault,
            driver_bridge_configured: self.config.driver_bridge,
            driver_bridge_active: self.driver_bridge_active(),
            driver_bridge: self.driver_bridge_status(),
            gaming_mode: self.gaming_mode(),
            iscsi: self.iscsi_status(),
        })
    }

    /// Lists paired servers.
    pub fn list_paired(&self) -> Result<Vec<PairedServerSummary>, ServiceError> {
        let guard = self
            .paired
            .lock()
            .map_err(|_| ServiceError::Internal("paired-server lock is poisoned".to_owned()))?;
        Ok(guard.iter().map(PairedServerRecord::summary).collect())
    }

    fn connection_summary(&self) -> Option<ConnectionSummary> {
        let guard = self.connection.lock().ok()?;
        let active = guard.as_ref()?;
        if active.connection.session_state() != SessionState::Active {
            return None;
        }
        let ready = active.connection.ready_info()?;
        Some(ConnectionSummary {
            server_id: active.server_id.clone(),
            endpoint: active.endpoint.clone(),
            session_id: ready.session_id,
            server_name: ready.server_name.clone(),
            block_size: ready.block_size,
            total_blocks: ready.total_blocks,
            allocated_blocks: ready.allocated_blocks,
            max_request_blocks: ready.max_request_blocks,
            max_inflight: ready.max_inflight,
            read_only: ready.read_only,
            trim_allowed: ready.trim_allowed,
            session_state: active.connection.session_state().to_string(),
        })
    }

    /// Pairs with the server named by a one-time `HDX1:` offer and records it
    /// in the paired-server list.
    pub fn pair(&self, offer_text: &str, name: Option<&str>) -> Result<PairResult, ServiceError> {
        // Validate the optional name before performing network I/O.
        let validated_name = match name {
            Some(raw) => Some(normalize_server_name(Some(raw))?),
            None => None,
        };
        self.logger.info("pairing with offer");
        let outcome = pair_with_offer(&self.identity, offer_text).map_err(|error| {
            self.logger.warn(format!("pairing failed: {error}"));
            error
        })?;
        let paired_at_ms = unix_ms();
        let record = {
            let mut guard = self
                .paired
                .lock()
                .map_err(|_| ServiceError::Internal("paired-server lock is poisoned".to_owned()))?;
            let record = upsert_pairing(
                &self.paths.paired_file(),
                &mut guard,
                outcome.fingerprint,
                &outcome.endpoint,
                validated_name.as_deref(),
                paired_at_ms,
            )?;
            record
        };
        self.logger.info(format!(
            "paired with server {} at {}",
            record.name, record.endpoint
        ));
        Ok(PairResult {
            server: record.summary(),
        })
    }

    /// Removes a paired server, disconnecting first if it is active.
    pub fn forget_paired(&self, server_id: &str) -> Result<Vec<PairedServerSummary>, ServiceError> {
        let is_active = {
            let guard = self
                .connection
                .lock()
                .map_err(|_| ServiceError::Internal("connection lock is poisoned".to_owned()))?;
            guard
                .as_ref()
                .map(|active| active.server_id == server_id)
                .unwrap_or(false)
        };
        if is_active {
            self.disconnect();
        }
        let mut guard = self
            .paired
            .lock()
            .map_err(|_| ServiceError::Internal("paired-server lock is poisoned".to_owned()))?;
        let before = guard.len();
        guard.retain(|record| record.server_id != server_id);
        if guard.len() == before {
            return Err(ServiceError::NotFound(format!(
                "paired server {server_id} does not exist"
            )));
        }
        save_paired(&self.paths.paired_file(), &guard)?;
        let summaries = guard.iter().map(PairedServerRecord::summary).collect();
        drop(guard);
        self.logger
            .info(format!("forgot paired server {server_id}"));
        Ok(summaries)
    }

    /// Connects to a previously paired server.
    pub fn connect(&self, server_id: &str) -> Result<ConnectResult, ServiceError> {
        let record = {
            let guard = self
                .paired
                .lock()
                .map_err(|_| ServiceError::Internal("paired-server lock is poisoned".to_owned()))?;
            guard
                .iter()
                .find(|record| record.server_id == server_id)
                .cloned()
                .ok_or_else(|| {
                    ServiceError::NotFound(format!("paired server {server_id} does not exist"))
                })?
        };
        let fingerprint = record.fingerprint_bytes()?;
        // Drop any existing connection before establishing a new one.
        {
            let mut guard = self
                .connection
                .lock()
                .map_err(|_| ServiceError::Internal("connection lock is poisoned".to_owned()))?;
            let _ = guard.take();
        }
        self.logger.info(format!(
            "connecting to {} ({})",
            record.name, record.endpoint
        ));
        let client_config = ClientConfig {
            device_name: self.config.client_device_name.clone(),
            client_name: self.config.client_name.clone(),
            client_id: HDP_CLIENT_ID,
            requested_flags: SESSION_FLAG_ALLOW_TRIM,
            offered_max_payload: hdp::MAX_PAYLOAD_LEN,
            features: 0,
            timeouts: Timeouts::default(),
            duplicate_window_ms: 30_000,
            duplicate_capacity: 1024,
        };
        let connection = PinnedConnection::connect(
            &self.identity,
            fingerprint,
            &record.endpoint,
            ConnectionConfig::new(client_config),
        )
        .map_err(|error| {
            let mapped = map_connect_error(error);
            self.logger
                .warn(format!("connect to {} failed: {mapped}", record.endpoint));
            mapped
        })?;
        let Some(ready) = connection.ready_info().cloned() else {
            return Err(ServiceError::Connection(
                "connection bootstrap produced no ready geometry".to_owned(),
            ));
        };
        {
            let mut guard = self
                .connection
                .lock()
                .map_err(|_| ServiceError::Internal("connection lock is poisoned".to_owned()))?;
            *guard = Some(ActiveConnection {
                server_id: record.server_id.clone(),
                endpoint: record.endpoint.clone(),
                connection,
                suspended_logged: false,
            });
        }
        let summary = ConnectionSummary {
            server_id: record.server_id.clone(),
            endpoint: record.endpoint.clone(),
            session_id: ready.session_id,
            server_name: ready.server_name.clone(),
            block_size: ready.block_size,
            total_blocks: ready.total_blocks,
            allocated_blocks: ready.allocated_blocks,
            max_request_blocks: ready.max_request_blocks,
            max_inflight: ready.max_inflight,
            read_only: ready.read_only,
            trim_allowed: ready.trim_allowed,
            session_state: SessionState::Active.to_string(),
        };
        // Persist last-connected timestamp; failure to update metadata does
        // not fail the live connection.
        if let Ok(mut guard) = self.paired.lock() {
            if let Some(stored) = guard.iter_mut().find(|s| s.server_id == record.server_id) {
                stored.last_connected_ms = Some(unix_ms());
                let _ = save_paired(&self.paths.paired_file(), &guard);
            }
        }
        self.logger.info(format!(
            "connected to {} (session {}, {} blocks, block size {})",
            ready.server_name, ready.session_id, ready.total_blocks, ready.block_size
        ));
        Ok(ConnectResult {
            connection: summary,
        })
    }

    /// Drops the active connection, if any.
    pub fn disconnect(&self) -> DisconnectResult {
        let was_connected = match self.connection.lock() {
            Ok(mut guard) => guard.take().is_some(),
            Err(_) => false,
        };
        if was_connected {
            self.logger.info("disconnected from phone");
        }
        DisconnectResult { was_connected }
    }

    fn with_active_connection<T>(
        &self,
        operation: impl FnOnce(
            &mut PinnedConnection,
            &mut dyn FnMut() -> u64,
        ) -> Result<T, ConnectionError>,
    ) -> Result<T, ServiceError> {
        let mut guard = self
            .connection
            .lock()
            .map_err(|_| ServiceError::Internal("connection lock is poisoned".to_owned()))?;
        let active = match guard.as_mut() {
            Some(active) => active,
            None => return Err(ServiceError::NotConnected),
        };
        if let Err(error) = self.prepare_active(active) {
            if active.connection.session_state().is_terminal() {
                let _ = guard.take();
            }
            return Err(map_connection_error(error));
        }
        let result = {
            let mut next_tx = || self.next_transaction_id();
            operation(&mut active.connection, &mut next_tx)
        };
        match result {
            Ok(value) => Ok(value),
            Err(error) => {
                if active.connection.session_state().is_terminal() {
                    let _ = guard.take();
                }
                Err(map_connection_error(error))
            }
        }
    }

    /// Reads remote blocks through the active HDP connection.
    pub fn remote_read(
        &self,
        lba: u64,
        block_count: u32,
    ) -> Result<RemoteReadResult, ServiceError> {
        validate_io_block_count(block_count)?;
        let data = self.with_active_connection(|connection, _| {
            let expected = connection
                .ready_info()
                .ok_or(ConnectionError::ConnectionClosed)?
                .block_size;
            let bytes = connection.read(lba, u64::from(block_count))?;
            let expected_len = usize::try_from(block_count)
                .ok()
                .and_then(|count| count.checked_mul(expected as usize))
                .ok_or(ConnectionError::InvalidResponse("read size overflow"))?;
            if bytes.len() != expected_len {
                return Err(ConnectionError::InvalidResponse("read length mismatch"));
            }
            Ok(bytes)
        })?;
        let byte_len = data.len();
        Ok(RemoteReadResult {
            lba,
            block_count,
            data: BASE64.encode(&data),
            byte_len,
        })
    }

    /// Writes remote blocks through the active HDP connection.
    pub fn remote_write(
        &self,
        lba: u64,
        data: &str,
        fua: bool,
    ) -> Result<RemoteWriteResult, ServiceError> {
        let bytes = decode_base64(data, "remote write data")?;
        if bytes.is_empty() {
            return Err(ServiceError::InvalidRequest(
                "remote write data must not be empty".to_owned(),
            ));
        }
        let block_count = self.with_active_connection(|connection, _| {
            let block_size = connection
                .ready_info()
                .ok_or(ConnectionError::ConnectionClosed)?
                .block_size as usize;
            if block_size == 0 || !bytes.len().is_multiple_of(block_size) {
                return Err(ConnectionError::InvalidRequest(
                    "write data must contain whole blocks",
                ));
            }
            let block_count = u32::try_from(bytes.len() / block_size)
                .map_err(|_| ConnectionError::InvalidRequest("write data is too large"))?;
            if block_count == 0 || block_count > MAX_REMOTE_IO_BLOCKS {
                return Err(ConnectionError::InvalidRequest(
                    "write block count is out of range",
                ));
            }
            let written = connection.write(lba, bytes.clone(), fua)?;
            if written != u64::from(block_count) {
                return Err(ConnectionError::InvalidResponse(
                    "write block count mismatch",
                ));
            }
            Ok(block_count)
        })?;
        Ok(RemoteWriteResult {
            lba,
            block_count,
            fua,
        })
    }

    /// Flushes the remote disk.
    pub fn remote_flush(
        &self,
        transaction_id: Option<u64>,
    ) -> Result<RemoteFlushResult, ServiceError> {
        let committed_sequence = self.with_active_connection(|connection, next_tx| {
            let transaction_id = match transaction_id {
                Some(id) => id,
                None => next_tx(),
            };
            connection.flush(transaction_id)
        })?;
        Ok(RemoteFlushResult { committed_sequence })
    }

    /// Unmaps (trims) remote blocks.
    pub fn remote_unmap(
        &self,
        lba: u64,
        block_count: u32,
    ) -> Result<RemoteUnmapResult, ServiceError> {
        validate_io_block_count(block_count)?;
        let unmapped_blocks = self.with_active_connection(|connection, _| {
            let unmapped = connection.unmap(lba, u64::from(block_count))?;
            if unmapped != u64::from(block_count) {
                return Err(ConnectionError::InvalidResponse(
                    "unmap block count mismatch",
                ));
            }
            Ok(unmapped)
        })?;
        Ok(RemoteUnmapResult {
            lba,
            block_count,
            unmapped_blocks,
        })
    }
}

fn validate_io_block_count(block_count: u32) -> Result<(), ServiceError> {
    if block_count == 0 || block_count > MAX_REMOTE_IO_BLOCKS {
        return Err(ServiceError::InvalidRequest(format!(
            "block_count must be in 1..={MAX_REMOTE_IO_BLOCKS}"
        )));
    }
    Ok(())
}

fn decode_base64(data: &str, what: &str) -> Result<Vec<u8>, ServiceError> {
    // Bound the encoded input before decoding so a hostile local client
    // cannot force an unbounded allocation (MAX_REMOTE_IO_BLOCKS * 4 KiB
    // encodes to about 5.6 MiB).
    let max_encoded =
        ((MAX_REMOTE_IO_BLOCKS as usize) * hyperdrive_storage::BLOCK_SIZE * 4 / 3) + 16;
    if data.len() > max_encoded {
        return Err(ServiceError::InvalidRequest(format!(
            "{what} exceeds the maximum request size"
        )));
    }
    BASE64
        .decode(data.as_bytes())
        .map_err(|_| ServiceError::InvalidRequest(format!("{what} is not valid base64")))
}

fn parse_durability(value: Option<&str>) -> Result<Durability, ServiceError> {
    match value.map(str::trim).map(str::to_ascii_lowercase).as_deref() {
        None | Some("") | Some("journal") => Ok(Durability::Journal),
        Some("data") => Ok(Durability::Data),
        Some(other) => Err(ServiceError::InvalidRequest(format!(
            "unknown vault durability {other:?}; expected \"journal\" or \"data\""
        ))),
    }
}

fn to_value<T: serde::Serialize>(value: T) -> Result<Value, ServiceError> {
    serde_json::to_value(value)
        .map_err(|error| ServiceError::Internal(format!("serialize response: {error}")))
}

fn map_connect_error(error: ConnectionError) -> ServiceError {
    match error {
        ConnectionError::ConnectionClosed => {
            ServiceError::Connection("connection closed during handshake".to_owned())
        }
        other => ServiceError::Connection(other.to_string()),
    }
}

fn map_connection_error(error: ConnectionError) -> ServiceError {
    match error {
        ConnectionError::ConnectionClosed
        | ConnectionError::HandshakeFailed(_)
        | ConnectionError::ResetRejected(_) => ServiceError::NotConnected,
        ConnectionError::Translator(translator) => match translator {
            TranslatorError::OutOfRange => {
                ServiceError::InvalidRequest("block range exceeds device capacity".to_owned())
            }
            TranslatorError::ReadOnly => {
                ServiceError::Unsupported("session is read-only".to_owned())
            }
            TranslatorError::TrimNotAllowed => {
                ServiceError::Unsupported("TRIM is not allowed in this session".to_owned())
            }
            TranslatorError::RequestTimedOut => {
                ServiceError::Connection("request timed out".to_owned())
            }
            TranslatorError::RequestAbandoned => {
                ServiceError::Connection("request was abandoned".to_owned())
            }
            TranslatorError::QueueFull => ServiceError::Connection("queue full".to_owned()),
            TranslatorError::SessionUnavailable | TranslatorError::NotReady => {
                ServiceError::NotConnected
            }
            other => ServiceError::Connection(other.to_string()),
        },
        ConnectionError::InvalidRequest(reason) => ServiceError::InvalidRequest(reason.to_owned()),
        ConnectionError::InvalidResponse(reason) => {
            ServiceError::Connection(format!("invalid server response: {reason}"))
        }
        other => ServiceError::Connection(other.to_string()),
    }
}

fn load_or_create_control_token(path: &std::path::Path) -> Result<Zeroizing<String>, ServiceError> {
    if path.exists() {
        let stored = std::fs::read_to_string(path)?;
        let token = stored.trim();
        if is_valid_control_token(token) {
            return Ok(Zeroizing::new(token.to_owned()));
        }
    }
    let token = generate_control_token()?;
    atomic_write(path, token.as_bytes())?;
    Ok(Zeroizing::new(token))
}

fn generate_control_token() -> Result<String, ServiceError> {
    loop {
        let mut bytes = [0_u8; 32];
        getrandom::fill(&mut bytes)
            .map_err(|_| ServiceError::Internal("system randomness unavailable".to_owned()))?;
        if bytes.iter().any(|byte| *byte != 0) {
            return Ok(hex::encode(bytes));
        }
    }
}

fn is_valid_control_token(token: &str) -> bool {
    token.len() == 64 && token.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// Returns the ABI version descriptor reported by the service.
#[must_use]
pub fn driver_version_info() -> HdxVersionInfo {
    HdxVersionInfo::v1()
}
