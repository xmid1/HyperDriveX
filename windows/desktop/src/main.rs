//! HyperDrive X desktop control application.
//!
//! The desktop app talks to the local Windows service over the loopback
//! control API (`hyperdrive-control-api`): status, pairing, pinned HDP
//! connection management, remote block I/O, the encrypted local vault, Gaming
//! Mode, the loopback iSCSI target, driver-bridge diagnostics, and service
//! logs. Network and vault operations run on a background worker thread so the
//! UI never blocks on I/O or Argon2id key derivation.
//!
//! The app also hosts explicit Phone Resources tasks (copy, gzip
//! compression/decompression, browsing, and an app-managed cache folder on a
//! mounted phone drive), a PC-local experimental frame-interpolation lab, and
//! a view over the service's ETW present-cadence FPS monitor. They keep
//! running on background/local resources without claiming transparent Windows
//! caching, phone computation, or external-game injection.

#![forbid(unsafe_code)]
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod fps_monitor;
mod frame_lab;
mod phone_resources;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::{Duration, Instant};

use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine as _;
use eframe::egui::{self, Align, Color32, CornerRadius, RichText, Stroke, Vec2};
use hyperdrive_control_api::{
    control_token_path, default_data_dir, ApiError, ConnectResult, ConnectionSummary,
    ControlClient, ControlClientError, ControlCommand, DisconnectResult, DriverBridgeStatus,
    FpsMonitorStatus, GamingModeResult, IscsiMetrics, IscsiStatus, IscsiToggleResult, LogEntry,
    PairResult, PairedServerSummary, PingResult, RemoteFlushResult, RemoteReadResult,
    RemoteUnmapResult, RemoteWriteResult, StatusReport, VaultFlushResult, VaultReadResult,
    VaultStatus, VaultTrimResult, VaultWriteResult, DEFAULT_CONTROL_ADDR,
};
use serde::de::DeserializeOwned;
use serde_json::Value;
use zeroize::Zeroize;

use fps_monitor::{FpsMonitorAction, FpsMonitorView};
use frame_lab::FrameLab;
use phone_resources::{
    parse_quota_mib, validate_relative, CacheStats, DirListing, PhoneTaskEvent, PhoneTaskRequest,
    PhoneTaskRunner, DEFAULT_CACHE_SUBDIR,
};

const VAULT_BLOCK_SIZE: usize = 4096;
const MAX_VAULT_IO_BLOCKS: u32 = 1024;
const MAX_REMOTE_IO_BYTES: u64 = 16 * 1024 * 1024;
const PREVIEW_BYTES: usize = 512;
const AUTO_REFRESH_INTERVAL: Duration = Duration::from_millis(1500);
const MAX_VAULT_MIB: u64 = 1024 * 1024; // 1 TiB in MiB

const GAMING_CHECKLIST: &str = "\
HyperDrive X — honest Gaming Mode checklist\n\
1. Pair the phone and connect it; verify the Dashboard shows an ACTIVE session.\n\
2. Install HyperDriveVmd only in a disposable test VM after a real WDK build and test-signing; \
the driver package is not yet verified on a real Windows storage stack.\n\
3. When the bridge is active, initialize the virtual disk in Disk Management (GPT), create an \
NTFS volume, and assign a drive letter. Windows then writes game files through to the phone.\n\
4. In Steam/Epic/Xbox, add a library folder on that drive and install the game there.\n\
5. Prefer 5 GHz Wi-Fi or USB tethering, keep the phone charging, and avoid interrupting writes.\n\
6. Benchmark before relying on it: a remote virtual disk is slower than local NVMe. Kernel \
anti-cheat/DRM may reject remote or virtual disks; no bypass is offered or promised.\n\
7. For real FPS readings, open Game Optimizer, press Start FPS monitor, and read the per-process \
ETW present-call cadence; it measures DXGI/D3D9 Present calls, not GPU frame time or scanout.\n";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tab {
    Dashboard,
    Pair,
    Remote,
    Vault,
    PhoneResources,
    Gaming,
    Iscsi,
    Logs,
}

impl Tab {
    const ALL: [Self; 8] = [
        Self::Dashboard,
        Self::Pair,
        Self::Remote,
        Self::Vault,
        Self::PhoneResources,
        Self::Gaming,
        Self::Iscsi,
        Self::Logs,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::Dashboard => "Dashboard",
            Self::Pair => "Pair & Connect",
            Self::Remote => "Remote Disk",
            Self::Vault => "Encrypted Vault",
            Self::PhoneResources => "Phone Resources",
            Self::Gaming => "Game Optimizer",
            Self::Iscsi => "iSCSI Target",
            Self::Logs => "Logs",
        }
    }

    fn title(self) -> &'static str {
        self.label()
    }

    fn subtitle(self) -> &'static str {
        match self {
            Self::Dashboard => "Service, phone connection, driver bridge, and vault at a glance.",
            Self::Pair => {
                "Pair with a single-use code from HyperDrive Mobile and manage trusted phones."
            }
            Self::Remote => {
                "Inspect and exercise the connected phone's block store through the service."
            }
            Self::Vault => {
                "Create, unlock, and exercise the local encrypted format-v2 block store."
            }
            Self::PhoneResources => {
                "Copy, compress, browse, and cache files on a mounted phone drive with explicit tasks."
            }
            Self::Gaming => {
                "ETW present-cadence FPS monitor, PC-local frame-interpolation lab, latency preset, and honest game-library checklist."
            }
            Self::Iscsi => {
                "Expose the paired phone's block store to Windows' built-in iSCSI Initiator."
            }
            Self::Logs => "Recent service log entries from the local ring buffer.",
        }
    }

    fn nav_label(self) -> &'static str {
        self.label()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ResponseKind {
    Status,
    Logs,
    Pair,
    ListPaired,
    ForgetPaired,
    Connect,
    Disconnect,
    RemoteRead,
    RemoteWrite,
    RemoteFlush,
    RemoteUnmap,
    VaultCreate,
    VaultUnlock,
    VaultLock,
    VaultRead,
    VaultWrite,
    VaultFlush,
    VaultTrim,
    SetGamingMode,
    SetIscsi,
    StartFpsMonitor,
    StopFpsMonitor,
    FpsMonitorStatus,
}

impl ResponseKind {
    fn label(self) -> &'static str {
        match self {
            Self::Status => "Status",
            Self::Logs => "Logs",
            Self::Pair => "Pair",
            Self::ListPaired => "List paired servers",
            Self::ForgetPaired => "Forget paired server",
            Self::Connect => "Connect",
            Self::Disconnect => "Disconnect",
            Self::RemoteRead => "Remote read",
            Self::RemoteWrite => "Remote write",
            Self::RemoteFlush => "Remote flush",
            Self::RemoteUnmap => "Remote unmap",
            Self::VaultCreate => "Vault create",
            Self::VaultUnlock => "Vault unlock",
            Self::VaultLock => "Vault lock",
            Self::VaultRead => "Vault read",
            Self::VaultWrite => "Vault write",
            Self::VaultFlush => "Vault flush",
            Self::VaultTrim => "Vault trim",
            Self::SetGamingMode => "Set Gaming Mode",
            Self::SetIscsi => "Set iSCSI target",
            Self::StartFpsMonitor => "Start FPS monitor",
            Self::StopFpsMonitor => "Stop FPS monitor",
            Self::FpsMonitorStatus => "FPS monitor status",
        }
    }
}

#[derive(Clone, Debug)]
enum ConfirmAction {
    ForgetServer {
        server_id: String,
        name: String,
    },
    RemoteUnmap {
        lba: u64,
        block_count: u32,
    },
    VaultTrim {
        lba: u64,
        block_count: u32,
    },
    PhoneDelete {
        phone_root: PathBuf,
        relative: PathBuf,
    },
}

impl ConfirmAction {
    fn title(&self) -> &'static str {
        match self {
            Self::ForgetServer { .. } => "Forget paired phone?",
            Self::RemoteUnmap { .. } => "Unmap remote blocks?",
            Self::VaultTrim { .. } => "Trim vault blocks?",
            Self::PhoneDelete { .. } => "Delete phone file?",
        }
    }

    fn message(&self) -> String {
        match self {
            Self::ForgetServer { server_id, name } => format!(
                "This removes the saved pairing with {name} ({}) from this service. If it is the active phone it will be disconnected, and it must be paired again with a new one-time code from HyperDrive Mobile. The phone may still list this computer until you forget it there.",
                short_id(server_id)
            ),
            Self::RemoteUnmap { lba, block_count } => format!(
                "TRIM/UNMAP will discard and zero logical blocks {lba}..{} on the connected phone's block store. This cannot be undone. Confirm that no needed data lives in this range.",
                lba.saturating_add(u64::from(*block_count))
            ),
            Self::VaultTrim { lba, block_count } => format!(
                "Trimming discards the encrypted data for vault blocks {lba}..{} and makes them read back as zeros. This cannot be undone.",
                lba.saturating_add(u64::from(*block_count))
            ),
            Self::PhoneDelete {
                phone_root,
                relative,
            } => format!(
                "This permanently deletes {} from the mounted phone storage at {}. It cannot be undone; folders and symbolic links are never deleted here.",
                relative.display(),
                phone_root.display()
            ),
        }
    }

    fn confirm_label(&self) -> &'static str {
        match self {
            Self::ForgetServer { .. } => "Forget phone",
            Self::RemoteUnmap { .. } => "Unmap blocks",
            Self::VaultTrim { .. } => "Trim blocks",
            Self::PhoneDelete { .. } => "Delete file",
        }
    }
}

enum WorkerCommand {
    Call {
        kind: ResponseKind,
        command: ControlCommand,
    },
    Shutdown {
        /// Best-effort final command run before the worker exits, used to
        /// stop the service-side ETW FPS monitor when the UI disconnects or
        /// closes.
        final_command: Option<ControlCommand>,
        done: Option<Sender<()>>,
    },
}

enum WorkerEvent {
    Connected {
        addr: String,
        ping: PingResult,
    },
    ConnectFailed {
        addr: String,
        message: String,
    },
    Response {
        kind: ResponseKind,
        result: Result<Value, ApiError>,
    },
    Disconnected {
        message: String,
    },
}

#[derive(Clone, Debug)]
struct Notice {
    text: String,
    error: bool,
}

impl Notice {
    fn info(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            error: false,
        }
    }

    fn error(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            error: true,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum PhoneTaskState {
    Queued,
    Running { done: u64, total: Option<u64> },
    Finished(String),
    Failed(String),
}

#[derive(Clone, Debug)]
struct PhoneTaskView {
    id: u64,
    label: String,
    state: PhoneTaskState,
}

struct Preview {
    summary: String,
    hexdump: String,
}

impl Preview {
    fn from_bytes(label: &str, bytes: &[u8]) -> Self {
        let limit = bytes.len().min(PREVIEW_BYTES);
        let mut hexdump = String::new();
        for (index, chunk) in bytes[..limit].chunks(16).enumerate() {
            let mut line = format!("{:08x}  ", index * 16);
            for byte in chunk {
                line.push_str(&format!("{byte:02x} "));
            }
            for _ in chunk.len()..16 {
                line.push_str("   ");
            }
            line.push(' ');
            for byte in chunk {
                let ch = *byte;
                line.push(if (0x20..=0x7e).contains(&ch) {
                    char::from(ch)
                } else {
                    '.'
                });
            }
            hexdump.push_str(&line);
            hexdump.push('\n');
        }
        if bytes.len() > limit {
            hexdump.push_str(&format!(
                "... {} more bytes not shown\n",
                bytes.len() - limit
            ));
        }
        Self {
            summary: format!("{label}: {} bytes", bytes.len()),
            hexdump,
        }
    }
}

#[derive(Clone, Copy)]
struct Palette {
    bg: Color32,
    panel: Color32,
    card: Color32,
    card_border: Color32,
    input: Color32,
    text: Color32,
    muted: Color32,
    accent: Color32,
    accent_soft: Color32,
    success: Color32,
    warning: Color32,
    danger: Color32,
}

fn palette(dark: bool) -> Palette {
    if dark {
        Palette {
            bg: Color32::from_rgb(10, 16, 28),
            panel: Color32::from_rgb(15, 23, 38),
            card: Color32::from_rgb(18, 29, 48),
            card_border: Color32::from_rgb(42, 59, 86),
            input: Color32::from_rgb(9, 15, 26),
            text: Color32::from_rgb(231, 238, 248),
            muted: Color32::from_rgb(164, 181, 204),
            accent: Color32::from_rgb(86, 214, 199),
            accent_soft: Color32::from_rgb(19, 62, 62),
            success: Color32::from_rgb(92, 224, 142),
            warning: Color32::from_rgb(250, 190, 92),
            danger: Color32::from_rgb(255, 132, 148),
        }
    } else {
        Palette {
            bg: Color32::from_rgb(241, 245, 249),
            panel: Color32::from_rgb(255, 255, 255),
            card: Color32::from_rgb(255, 255, 255),
            card_border: Color32::from_rgb(203, 213, 225),
            input: Color32::from_rgb(248, 250, 252),
            text: Color32::from_rgb(15, 23, 42),
            muted: Color32::from_rgb(78, 94, 118),
            accent: Color32::from_rgb(13, 122, 114),
            accent_soft: Color32::from_rgb(204, 251, 241),
            success: Color32::from_rgb(21, 128, 61),
            warning: Color32::from_rgb(180, 83, 9),
            danger: Color32::from_rgb(190, 18, 60),
        }
    }
}

fn app_visuals(dark: bool) -> egui::Visuals {
    let p = palette(dark);
    let mut visuals = if dark {
        egui::Visuals::dark()
    } else {
        egui::Visuals::light()
    };
    visuals.panel_fill = p.bg;
    visuals.window_fill = p.panel;
    visuals.extreme_bg_color = p.input;
    visuals.faint_bg_color = p.card;
    visuals.override_text_color = Some(p.text);
    visuals.hyperlink_color = p.accent;
    visuals.warn_fg_color = p.warning;
    visuals.error_fg_color = p.danger;
    visuals.selection.bg_fill = soft_color(p.accent);
    visuals.selection.stroke = Stroke::new(1.0, p.accent);
    visuals.window_stroke = Stroke::new(1.0, p.card_border);
    visuals.window_corner_radius = CornerRadius::same(10);
    visuals.widgets.noninteractive.bg_fill = p.card;
    visuals.widgets.noninteractive.weak_bg_fill = p.card;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, p.card_border);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0, p.text);
    visuals.widgets.inactive.bg_fill = if dark {
        Color32::from_rgb(31, 47, 72)
    } else {
        Color32::from_rgb(226, 232, 240)
    };
    visuals.widgets.inactive.weak_bg_fill = visuals.widgets.inactive.bg_fill;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0, p.card_border);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0, p.text);
    visuals.widgets.hovered.bg_fill = if dark {
        Color32::from_rgb(42, 64, 96)
    } else {
        Color32::from_rgb(214, 226, 238)
    };
    visuals.widgets.hovered.weak_bg_fill = visuals.widgets.hovered.bg_fill;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0, p.accent);
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0, p.text);
    visuals.widgets.active.bg_fill = p.accent_soft;
    visuals.widgets.active.weak_bg_fill = p.accent_soft;
    visuals.widgets.active.bg_stroke = Stroke::new(1.0, p.accent);
    visuals.widgets.active.fg_stroke = Stroke::new(1.0, p.text);
    visuals
}

/// Installs the app palette for both egui theme slots and pins the active
/// theme to the app's explicit choice. egui keeps separate dark/light styles,
/// and a `set_visuals` call only changes whichever theme happens to be active
/// (the OS light theme on Windows by default), so standard widgets would fall
/// back to default light visuals whenever the system theme changed.
fn apply_theme(ctx: &egui::Context, dark: bool) {
    ctx.set_visuals_of(egui::Theme::Dark, app_visuals(true));
    ctx.set_visuals_of(egui::Theme::Light, app_visuals(false));
    ctx.set_theme(if dark {
        egui::Theme::Dark
    } else {
        egui::Theme::Light
    });
}

fn soft_color(color: Color32) -> Color32 {
    Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), 48)
}

struct HyperDriveApp {
    // Connection controls.
    addr: String,
    token_path: String,
    token_override: String,
    connected: bool,
    connecting: bool,
    connected_addr: Option<String>,
    service_version: Option<String>,
    events_tx: Sender<WorkerEvent>,
    events_rx: Receiver<WorkerEvent>,
    commands_tx: Option<Sender<WorkerCommand>>,
    in_flight: usize,
    repaint_ctx: egui::Context,
    // Shared state.
    theme_dark: bool,
    tab: Tab,
    status: Option<StatusReport>,
    vault: Option<VaultStatus>,
    paired: Vec<PairedServerSummary>,
    logs: Vec<LogEntry>,
    auto_refresh: bool,
    last_refresh: Instant,
    notice: Option<Notice>,
    confirm: Option<ConfirmAction>,
    // Pair tab.
    pairing_offer: String,
    pairing_name: String,
    // Remote disk tab.
    remote_lba: String,
    remote_blocks: String,
    remote_pattern: String,
    remote_fua: bool,
    remote_preview: Option<Preview>,
    // Vault tab.
    vault_capacity_mib: String,
    vault_name: String,
    vault_use_dpapi: bool,
    vault_password: String,
    vault_unlock_password: String,
    vault_lba: String,
    vault_blocks: String,
    vault_pattern: String,
    vault_durability_index: usize,
    vault_fua: bool,
    vault_preview: Option<Preview>,
    // Phone Resources tab.
    phone_runner: Option<PhoneTaskRunner>,
    phone_tasks: Vec<PhoneTaskView>,
    next_phone_task_id: u64,
    phone_root: String,
    phone_remote_dir: String,
    phone_new_folder: String,
    phone_listing: Option<DirListing>,
    phone_listing_root: String,
    phone_listing_error: Option<String>,
    phone_browse_request_id: u64,
    phone_browse_pending: bool,
    phone_cache_subdir: String,
    phone_cache_quota_mib: String,
    phone_cache_stats: Option<CacheStats>,
    phone_cache_error: Option<String>,
    phone_cache_request_id: u64,
    phone_cache_pending: bool,
    phone_upload_path: String,
    phone_dest_relative: String,
    phone_download_relative: String,
    phone_local_dir: String,
    // Game Optimizer FPS monitor view and frame lab.
    fps_monitor: FpsMonitorView,
    frame_lab: FrameLab,
    // Logs tab.
    log_limit: String,
}

impl HyperDriveApp {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        apply_theme(&cc.egui_ctx, true);
        let (events_tx, events_rx) = mpsc::channel();
        let mut app = Self {
            addr: DEFAULT_CONTROL_ADDR.to_owned(),
            token_path: control_token_path(&default_data_dir())
                .display()
                .to_string(),
            token_override: String::new(),
            connected: false,
            connecting: false,
            connected_addr: None,
            service_version: None,
            events_tx,
            events_rx,
            commands_tx: None,
            in_flight: 0,
            repaint_ctx: cc.egui_ctx.clone(),
            theme_dark: true,
            tab: Tab::Dashboard,
            status: None,
            vault: None,
            paired: Vec::new(),
            logs: Vec::new(),
            auto_refresh: true,
            last_refresh: Instant::now(),
            notice: None,
            confirm: None,
            pairing_offer: String::new(),
            pairing_name: String::new(),
            remote_lba: "0".to_owned(),
            remote_blocks: "1".to_owned(),
            remote_pattern: "HyperDrive X remote block pattern\n".to_owned(),
            remote_fua: false,
            remote_preview: None,
            vault_capacity_mib: "64".to_owned(),
            vault_name: String::new(),
            vault_use_dpapi: false,
            vault_password: String::new(),
            vault_unlock_password: String::new(),
            vault_lba: "0".to_owned(),
            vault_blocks: "1".to_owned(),
            vault_pattern: "HyperDrive X vault block pattern\n".to_owned(),
            vault_durability_index: 0,
            vault_fua: false,
            vault_preview: None,
            phone_runner: None,
            phone_tasks: Vec::new(),
            next_phone_task_id: 0,
            phone_root: String::new(),
            phone_remote_dir: String::new(),
            phone_new_folder: String::new(),
            phone_listing: None,
            phone_listing_root: String::new(),
            phone_listing_error: None,
            phone_browse_request_id: 0,
            phone_browse_pending: false,
            phone_cache_subdir: DEFAULT_CACHE_SUBDIR.to_owned(),
            phone_cache_quota_mib: "1024".to_owned(),
            phone_cache_stats: None,
            phone_cache_error: None,
            phone_cache_request_id: 0,
            phone_cache_pending: false,
            phone_upload_path: String::new(),
            phone_dest_relative: String::new(),
            phone_download_relative: String::new(),
            phone_local_dir: String::new(),
            fps_monitor: FpsMonitorView::new(),
            frame_lab: FrameLab::new(),
            log_limit: "200".to_owned(),
        };
        match PhoneTaskRunner::spawn(cc.egui_ctx.clone()) {
            Ok(runner) => app.phone_runner = Some(runner),
            Err(message) => app.set_error(message),
        }
        app
    }

    fn palette(&self) -> Palette {
        palette(self.theme_dark)
    }

    fn set_info(&mut self, text: impl Into<String>) {
        self.notice = Some(Notice::info(text));
    }

    fn set_error(&mut self, text: impl Into<String>) {
        self.notice = Some(Notice::error(text));
    }

    fn send(&mut self, kind: ResponseKind, command: ControlCommand) {
        let Some(tx) = self.commands_tx.as_ref() else {
            self.set_error("Not connected to the service");
            return;
        };
        match tx.send(WorkerCommand::Call { kind, command }) {
            Ok(()) => self.in_flight = self.in_flight.saturating_add(1),
            Err(_) => {
                self.commands_tx = None;
                self.connected = false;
                self.in_flight = 0;
                self.set_error("Control worker stopped unexpectedly");
            }
        }
    }

    fn refresh_status(&mut self) {
        self.last_refresh = Instant::now();
        self.send(ResponseKind::Status, ControlCommand::Status);
    }

    fn refresh_paired(&mut self) {
        self.send(ResponseKind::ListPaired, ControlCommand::ListPaired);
    }

    fn refresh_logs(&mut self) {
        let limit = self.log_limit.trim().parse::<usize>().ok();
        self.send(ResponseKind::Logs, ControlCommand::Logs { limit });
    }

    fn refresh_all(&mut self) {
        self.last_refresh = Instant::now();
        self.refresh_status();
        self.refresh_paired();
        self.refresh_logs();
    }

    fn clear_service_state(&mut self) {
        self.status = None;
        self.vault = None;
        self.paired.clear();
        self.logs.clear();
        self.remote_preview = None;
        self.vault_preview = None;
        self.confirm = None;
        self.fps_monitor.clear();
    }

    fn shutdown_worker(&mut self, final_command: Option<ControlCommand>) {
        let Some(tx) = self.commands_tx.take() else {
            return;
        };
        let (done_tx, done_rx) = mpsc::channel();
        if tx
            .send(WorkerCommand::Shutdown {
                final_command,
                done: Some(done_tx),
            })
            .is_ok()
        {
            // Best-effort wait so window close/disconnect can deliver the
            // final StopFpsMonitor before the process exits.
            let _ = done_rx.recv_timeout(Duration::from_millis(500));
        }
    }

    fn start_fps_monitor(&mut self) {
        if !self.connected {
            self.set_error("Connect to the service before starting the FPS monitor");
            return;
        }
        if self.in_flight > 0 {
            return;
        }
        self.fps_monitor.mark_start_requested();
        self.set_info("Starting FPS monitor (ETW present cadence)...");
        self.send(
            ResponseKind::StartFpsMonitor,
            ControlCommand::StartFpsMonitor,
        );
    }

    fn stop_fps_monitor(&mut self) {
        if !self.connected {
            self.fps_monitor.clear();
            return;
        }
        if self.in_flight > 0 {
            return;
        }
        self.set_info("Stopping FPS monitor...");
        self.send(ResponseKind::StopFpsMonitor, ControlCommand::StopFpsMonitor);
    }

    fn stop_fps_monitor_on_leave(&mut self) {
        self.fps_monitor.clear();
        if self.connected {
            // Idempotent in the service; always sent when leaving the tab so
            // a monitor left running by an abrupt earlier client is stopped
            // even before its status was loaded here.
            self.send(ResponseKind::StopFpsMonitor, ControlCommand::StopFpsMonitor);
        }
    }

    fn toggle_gaming_mode(&mut self, enabled: bool) {
        if !self.connected {
            self.set_error("Connect to the service before changing Gaming Mode");
            return;
        }
        self.set_info(if enabled {
            "Enabling Gaming Mode..."
        } else {
            "Disabling Gaming Mode..."
        });
        self.send(
            ResponseKind::SetGamingMode,
            ControlCommand::SetGamingMode { enabled },
        );
    }

    fn toggle_iscsi(&mut self, enabled: bool) {
        if !self.connected {
            self.set_error("Connect to the service before changing the iSCSI target");
            return;
        }
        self.set_info(if enabled {
            "Enabling the loopback iSCSI target..."
        } else {
            "Disabling the loopback iSCSI target..."
        });
        self.send(ResponseKind::SetIscsi, ControlCommand::SetIscsi { enabled });
    }

    fn start_connect(&mut self) {
        if self.connecting || self.connected {
            return;
        }
        let addr = self.addr.trim().to_owned();
        if addr.is_empty() {
            self.set_error("Control address is empty");
            return;
        }
        let token = if self.token_override.trim().is_empty() {
            let path = self.token_path.trim().to_owned();
            match fs::read_to_string(&path) {
                Ok(text) => text.trim().to_owned(),
                Err(error) => {
                    self.set_error(format!("Cannot read control token file {path}: {error}"));
                    return;
                }
            }
        } else {
            self.token_override.trim().to_owned()
        };
        if token.is_empty() {
            self.set_error("Control token is empty");
            return;
        }
        self.connecting = true;
        self.notice = Some(Notice::info(format!("Connecting to {addr}...")));
        let (command_tx, command_rx) = mpsc::channel();
        self.commands_tx = Some(command_tx);
        if let Err(message) = spawn_connection(
            addr,
            token,
            self.events_tx.clone(),
            command_rx,
            self.repaint_ctx.clone(),
        ) {
            self.connecting = false;
            self.commands_tx = None;
            self.in_flight = 0;
            self.set_error(message);
        }
    }

    fn disconnect(&mut self) {
        let final_command = if self.connected {
            Some(ControlCommand::StopFpsMonitor)
        } else {
            None
        };
        self.shutdown_worker(final_command);
        self.connected = false;
        self.connecting = false;
        self.in_flight = 0;
        self.connected_addr = None;
        self.clear_service_state();
        self.set_info("Disconnected from the service control API");
    }

    fn poll_events(&mut self) {
        while let Ok(event) = self.events_rx.try_recv() {
            self.handle_event(event);
        }
    }

    fn poll_phone_events(&mut self) {
        let mut events = Vec::new();
        if let Some(runner) = self.phone_runner.as_ref() {
            while let Some(event) = runner.try_recv() {
                events.push(event);
            }
        }
        for event in events {
            self.handle_phone_event(event);
        }
    }

    fn handle_phone_event(&mut self, event: PhoneTaskEvent) {
        match event {
            PhoneTaskEvent::Started { id, label } => {
                if let Some(task) = self.phone_tasks.iter_mut().find(|task| task.id == id) {
                    task.label = label;
                    task.state = PhoneTaskState::Running {
                        done: 0,
                        total: None,
                    };
                }
            }
            PhoneTaskEvent::Progress { id, done, total } => {
                if let Some(task) = self.phone_tasks.iter_mut().find(|task| task.id == id) {
                    if matches!(task.state, PhoneTaskState::Running { .. }) {
                        task.state = PhoneTaskState::Running { done, total };
                    }
                }
            }
            PhoneTaskEvent::Finished { id, summary } => {
                if let Some(task) = self.phone_tasks.iter_mut().find(|task| task.id == id) {
                    task.state = PhoneTaskState::Finished(summary);
                }
                self.refresh_after_phone_task();
            }
            PhoneTaskEvent::Failed { id, message } => {
                if let Some(task) = self.phone_tasks.iter_mut().find(|task| task.id == id) {
                    task.state = PhoneTaskState::Failed(message.clone());
                }
                self.set_error(format!("Phone task failed: {message}"));
                self.refresh_after_phone_task();
            }
            PhoneTaskEvent::Listing { request_id, result } => {
                if request_id != self.phone_browse_request_id {
                    return;
                }
                self.phone_browse_pending = false;
                match result {
                    Ok(listing) => {
                        self.phone_listing = Some(listing);
                        self.phone_listing_error = None;
                    }
                    Err(message) => {
                        self.phone_listing = None;
                        self.phone_listing_error = Some(message);
                    }
                }
            }
            PhoneTaskEvent::CacheStats { request_id, result } => {
                if request_id != self.phone_cache_request_id {
                    return;
                }
                self.phone_cache_pending = false;
                match result {
                    Ok(stats) => {
                        self.phone_cache_stats = Some(stats);
                        self.phone_cache_error = None;
                    }
                    Err(message) => {
                        self.phone_cache_stats = None;
                        self.phone_cache_error = Some(message);
                    }
                }
            }
        }
    }

    fn refresh_after_phone_task(&mut self) {
        if self.phone_root.trim().is_empty() {
            return;
        }
        self.refresh_phone_browse();
        self.refresh_phone_cache();
    }

    fn refresh_phone_browse(&mut self) {
        let root_text = self.phone_root.trim().to_owned();
        if root_text.is_empty() {
            self.phone_listing = None;
            self.phone_listing_error =
                Some("Enter the mounted phone drive or folder path first.".to_owned());
            return;
        }
        let relative_text = self.phone_remote_dir.trim().to_owned();
        let relative = if relative_text.is_empty() {
            PathBuf::new()
        } else {
            PathBuf::from(relative_text)
        };
        self.phone_browse_request_id = self.phone_browse_request_id.wrapping_add(1);
        let request_id = self.phone_browse_request_id;
        self.phone_listing_root = root_text.clone();
        self.phone_browse_pending = true;
        self.phone_listing_error = None;
        let result = match self.phone_runner.as_ref() {
            Some(runner) => runner.submit_browse(request_id, PathBuf::from(root_text), relative),
            None => Err("Phone resource worker is not available".to_owned()),
        };
        if let Err(message) = result {
            self.phone_browse_pending = false;
            self.phone_listing_error = Some(message);
        }
    }

    fn refresh_phone_cache(&mut self) {
        let root_text = self.phone_root.trim().to_owned();
        if root_text.is_empty() {
            self.phone_cache_stats = None;
            self.phone_cache_error =
                Some("Enter the mounted phone drive or folder path first.".to_owned());
            return;
        }
        let subdir = PathBuf::from(self.phone_cache_subdir.trim());
        self.phone_cache_request_id = self.phone_cache_request_id.wrapping_add(1);
        let request_id = self.phone_cache_request_id;
        self.phone_cache_pending = true;
        self.phone_cache_error = None;
        let result = match self.phone_runner.as_ref() {
            Some(runner) => runner.submit_cache_stats(request_id, PathBuf::from(root_text), subdir),
            None => Err("Phone resource worker is not available".to_owned()),
        };
        if let Err(message) = result {
            self.phone_cache_pending = false;
            self.phone_cache_error = Some(message);
        }
    }

    fn phone_root_path(&mut self) -> Option<PathBuf> {
        let trimmed = self.phone_root.trim();
        if trimmed.is_empty() {
            self.set_error("Enter the mounted phone drive or folder path first");
            None
        } else {
            Some(PathBuf::from(trimmed))
        }
    }

    fn submit_phone_task(&mut self, request: PhoneTaskRequest) -> bool {
        let label = request.label();
        self.next_phone_task_id = self.next_phone_task_id.wrapping_add(1).max(1);
        let id = self.next_phone_task_id;
        let result = match self.phone_runner.as_ref() {
            Some(runner) => runner.submit(id, request),
            None => Err("Phone resource worker is not available".to_owned()),
        };
        match result {
            Ok(()) => {
                if self.phone_tasks.len() >= 30 {
                    if let Some(index) = self.phone_tasks.iter().rposition(|task| {
                        matches!(
                            task.state,
                            PhoneTaskState::Finished(_) | PhoneTaskState::Failed(_)
                        )
                    }) {
                        self.phone_tasks.remove(index);
                    }
                }
                self.phone_tasks.insert(
                    0,
                    PhoneTaskView {
                        id,
                        label: label.clone(),
                        state: PhoneTaskState::Queued,
                    },
                );
                self.set_info(format!("Queued phone task: {label}"));
                true
            }
            Err(message) => {
                self.set_error(format!("Cannot start phone task: {message}"));
                false
            }
        }
    }

    fn submit_upload_destination(&mut self) -> Option<(PathBuf, PathBuf, PathBuf)> {
        let phone_root = self.phone_root_path()?;
        let local_text = self.phone_upload_path.trim().to_owned();
        if local_text.is_empty() {
            self.set_error("Choose a local file path first");
            return None;
        }
        let destination = match phone_destination(
            &self.phone_remote_dir,
            &self.phone_dest_relative,
            &local_text,
        ) {
            Ok(destination) => destination,
            Err(message) => {
                self.set_error(message);
                return None;
            }
        };
        let relative_dest = match validate_relative(&destination) {
            Ok(relative) => relative,
            Err(message) => {
                self.set_error(message);
                return None;
            }
        };
        Some((PathBuf::from(local_text), phone_root, relative_dest))
    }

    fn queue_copy_to_phone(&mut self) {
        if let Some((local_file, phone_root, relative_dest)) = self.submit_upload_destination() {
            self.submit_phone_task(PhoneTaskRequest::CopyToPhone {
                local_file,
                phone_root,
                relative_dest,
            });
        }
    }

    fn queue_compress_to_phone(&mut self) {
        if let Some((local_file, phone_root, relative_dest)) = self.submit_upload_destination() {
            self.submit_phone_task(PhoneTaskRequest::CompressToPhone {
                local_file,
                phone_root,
                relative_dest,
            });
        }
    }

    fn queue_cache_put(&mut self) {
        let Some(phone_root) = self.phone_root_path() else {
            return;
        };
        let local_text = self.phone_upload_path.trim().to_owned();
        if local_text.is_empty() {
            self.set_error("Choose a local file path first");
            return;
        }
        let cache_subdir = match validate_relative(Path::new(self.phone_cache_subdir.trim())) {
            Ok(relative) => relative,
            Err(message) => {
                self.set_error(format!("Cache subfolder: {message}"));
                return;
            }
        };
        let quota_bytes = match parse_quota_mib(&self.phone_cache_quota_mib) {
            Ok(bytes) => bytes,
            Err(message) => {
                self.set_error(message);
                return;
            }
        };
        self.submit_phone_task(PhoneTaskRequest::CachePut {
            local_file: PathBuf::from(local_text),
            phone_root,
            cache_subdir,
            quota_bytes,
        });
    }

    fn queue_copy_from_phone(&mut self) {
        let Some(phone_root) = self.phone_root_path() else {
            return;
        };
        let relative_text = self.phone_download_relative.trim().to_owned();
        if relative_text.is_empty() {
            self.set_error(
                "Choose a phone file to copy (pick one in the browser or type its relative path)",
            );
            return;
        }
        let relative_src = match validate_relative(Path::new(&relative_text)) {
            Ok(relative) => relative,
            Err(message) => {
                self.set_error(message);
                return;
            }
        };
        let local_text = self.phone_local_dir.trim().to_owned();
        if local_text.is_empty() {
            self.set_error("Enter a local destination folder first");
            return;
        }
        self.submit_phone_task(PhoneTaskRequest::CopyFromPhone {
            phone_root,
            relative_src,
            local_dir: PathBuf::from(local_text),
        });
    }

    fn queue_decompress_from_phone(&mut self) {
        let Some(phone_root) = self.phone_root_path() else {
            return;
        };
        let relative_text = self.phone_download_relative.trim().to_owned();
        if relative_text.is_empty() {
            self.set_error("Choose a .gz phone file to decompress");
            return;
        }
        let relative_src = match validate_relative(Path::new(&relative_text)) {
            Ok(relative) => relative,
            Err(message) => {
                self.set_error(message);
                return;
            }
        };
        let local_text = self.phone_local_dir.trim().to_owned();
        if local_text.is_empty() {
            self.set_error("Enter a local destination folder first");
            return;
        }
        self.submit_phone_task(PhoneTaskRequest::DecompressFromPhone {
            phone_root,
            relative_src,
            local_dir: PathBuf::from(local_text),
        });
    }

    fn queue_create_folder(&mut self) {
        let Some(phone_root) = self.phone_root_path() else {
            return;
        };
        let new_text = self.phone_new_folder.trim().to_owned();
        if new_text.is_empty() {
            self.set_error("Enter a relative folder name to create");
            return;
        }
        let new_relative = match validate_relative(Path::new(&new_text)) {
            Ok(relative) => relative,
            Err(message) => {
                self.set_error(message);
                return;
            }
        };
        let current_text = self.phone_remote_dir.trim();
        let relative_dir = if current_text.is_empty() {
            new_relative
        } else {
            let current = match validate_relative(Path::new(current_text)) {
                Ok(relative) => relative,
                Err(message) => {
                    self.set_error(message);
                    return;
                }
            };
            current.join(new_relative)
        };
        if self.submit_phone_task(PhoneTaskRequest::CreateFolder {
            phone_root,
            relative_dir,
        }) {
            self.phone_new_folder.clear();
        }
    }

    fn handle_event(&mut self, event: WorkerEvent) {
        match event {
            WorkerEvent::Connected { addr, ping } => {
                self.connected = true;
                self.connecting = false;
                self.in_flight = 0;
                self.connected_addr = Some(addr.clone());
                self.service_version = Some(ping.version.clone());
                self.set_info(format!(
                    "Connected to {} v{} at {addr}",
                    ping.service, ping.version
                ));
                self.refresh_all();
            }
            WorkerEvent::ConnectFailed { addr, message } => {
                self.connected = false;
                self.connecting = false;
                self.commands_tx = None;
                self.in_flight = 0;
                self.clear_service_state();
                self.set_error(format!("Connection to {addr} failed: {message}"));
            }
            WorkerEvent::Response { kind, result } => {
                self.in_flight = self.in_flight.saturating_sub(1);
                self.handle_response(kind, result);
            }
            WorkerEvent::Disconnected { message } => {
                self.connected = false;
                self.connecting = false;
                self.commands_tx = None;
                self.in_flight = 0;
                self.connected_addr = None;
                self.clear_service_state();
                self.set_error(format!("Lost connection to the service: {message}"));
            }
        }
    }

    fn handle_response(&mut self, kind: ResponseKind, result: Result<Value, ApiError>) {
        let value = match result {
            Ok(value) => value,
            Err(api) => {
                if api.code == "not_connected" {
                    self.refresh_status();
                }
                if kind == ResponseKind::StartFpsMonitor {
                    self.fps_monitor.start_failed();
                }
                self.set_error(format!(
                    "{} failed: {} ({})",
                    kind.label(),
                    api.message,
                    api.code
                ));
                if kind == ResponseKind::StartFpsMonitor && self.connected {
                    // Refresh status so the card shows the service's
                    // honest `last_error` and support state.
                    self.send(
                        ResponseKind::FpsMonitorStatus,
                        ControlCommand::FpsMonitorStatus,
                    );
                }
                return;
            }
        };
        match kind {
            ResponseKind::Status => match parse_value::<StatusReport>(value) {
                Ok(report) => {
                    self.vault = Some(report.vault.clone());
                    self.paired = report.paired_servers.clone();
                    self.status = Some(report);
                }
                Err(message) => self.set_error(message),
            },
            ResponseKind::Logs => match parse_value::<Vec<LogEntry>>(value) {
                Ok(logs) => self.logs = logs,
                Err(message) => self.set_error(message),
            },
            ResponseKind::Pair => match parse_value::<PairResult>(value) {
                Ok(pair) => {
                    self.pairing_offer.zeroize();
                    self.pairing_offer.clear();
                    self.set_info(format!(
                        "Paired with {} at {}. You can connect from the paired list.",
                        pair.server.name, pair.server.endpoint
                    ));
                    self.refresh_status();
                    self.refresh_paired();
                    self.refresh_logs();
                }
                Err(message) => self.set_error(message),
            },
            ResponseKind::ListPaired => match parse_value::<Vec<PairedServerSummary>>(value) {
                Ok(servers) => self.paired = servers,
                Err(message) => self.set_error(message),
            },
            ResponseKind::ForgetPaired => match parse_value::<Vec<PairedServerSummary>>(value) {
                Ok(servers) => {
                    self.paired = servers;
                    self.set_info("Removed paired phone from this service");
                    self.refresh_status();
                    self.refresh_logs();
                }
                Err(message) => self.set_error(message),
            },
            ResponseKind::Connect => match parse_value::<ConnectResult>(value) {
                Ok(result) => {
                    let conn = &result.connection;
                    self.set_info(format!(
                        "Connected to {} (session {}, {} blocks of {} bytes, read_only={})",
                        conn.server_name,
                        conn.session_id,
                        conn.total_blocks,
                        conn.block_size,
                        conn.read_only
                    ));
                    self.refresh_status();
                    self.refresh_paired();
                    self.refresh_logs();
                }
                Err(message) => self.set_error(message),
            },
            ResponseKind::Disconnect => match parse_value::<DisconnectResult>(value) {
                Ok(result) => {
                    if result.was_connected {
                        self.set_info("Disconnected from phone");
                    } else {
                        self.set_info("There was no active phone connection");
                    }
                    self.refresh_status();
                    self.refresh_logs();
                }
                Err(message) => self.set_error(message),
            },
            ResponseKind::RemoteRead => match parse_value::<RemoteReadResult>(value) {
                Ok(result) => match BASE64.decode(&result.data) {
                    Ok(bytes) => {
                        self.set_info(format!(
                            "Remote read: LBA {} x {} blocks ({} bytes)",
                            result.lba, result.block_count, result.byte_len
                        ));
                        self.remote_preview = Some(Preview::from_bytes("Remote read", &bytes));
                    }
                    Err(error) => {
                        self.set_error(format!("Invalid base64 in read response: {error}"))
                    }
                },
                Err(message) => self.set_error(message),
            },
            ResponseKind::RemoteWrite => match parse_value::<RemoteWriteResult>(value) {
                Ok(result) => {
                    self.set_info(format!(
                        "Remote write: LBA {} x {} blocks (fua={})",
                        result.lba, result.block_count, result.fua
                    ));
                    self.refresh_status();
                }
                Err(message) => self.set_error(message),
            },
            ResponseKind::RemoteFlush => match parse_value::<RemoteFlushResult>(value) {
                Ok(result) => self.set_info(format!(
                    "Remote flush committed at sequence {}",
                    result.committed_sequence
                )),
                Err(message) => self.set_error(message),
            },
            ResponseKind::RemoteUnmap => match parse_value::<RemoteUnmapResult>(value) {
                Ok(result) => {
                    self.set_info(format!(
                        "Remote unmap: LBA {} x {} blocks ({} blocks unmapped)",
                        result.lba, result.block_count, result.unmapped_blocks
                    ));
                    self.refresh_status();
                }
                Err(message) => self.set_error(message),
            },
            ResponseKind::VaultCreate => match parse_value::<VaultStatus>(value) {
                Ok(status) => {
                    self.vault_password.zeroize();
                    self.vault_password.clear();
                    self.vault_unlock_password.zeroize();
                    self.vault_unlock_password.clear();
                    self.set_info(format!(
                        "Created encrypted vault {:?} (mode {})",
                        status.name,
                        status.key_mode.as_deref().unwrap_or("?")
                    ));
                    self.vault = Some(status);
                    self.refresh_status();
                    self.refresh_logs();
                }
                Err(message) => self.set_error(message),
            },
            ResponseKind::VaultUnlock => match parse_value::<VaultStatus>(value) {
                Ok(status) => {
                    self.vault_unlock_password.zeroize();
                    self.vault_unlock_password.clear();
                    self.set_info("Encrypted vault unlocked");
                    self.vault = Some(status);
                    self.refresh_status();
                    self.refresh_logs();
                }
                Err(message) => self.set_error(message),
            },
            ResponseKind::VaultLock => match parse_value::<VaultStatus>(value) {
                Ok(status) => {
                    self.vault_unlock_password.zeroize();
                    self.vault_unlock_password.clear();
                    self.set_info("Encrypted vault locked");
                    self.vault = Some(status);
                    self.refresh_status();
                    self.refresh_logs();
                }
                Err(message) => self.set_error(message),
            },
            ResponseKind::VaultRead => match parse_value::<VaultReadResult>(value) {
                Ok(result) => match BASE64.decode(&result.data) {
                    Ok(bytes) => {
                        self.set_info(format!(
                            "Vault read: LBA {} x {} blocks ({} bytes)",
                            result.lba, result.block_count, result.byte_len
                        ));
                        self.vault_preview = Some(Preview::from_bytes("Vault read", &bytes));
                    }
                    Err(error) => {
                        self.set_error(format!("Invalid base64 in read response: {error}"))
                    }
                },
                Err(message) => self.set_error(message),
            },
            ResponseKind::VaultWrite => match parse_value::<VaultWriteResult>(value) {
                Ok(result) => {
                    let flushed = result
                        .flushed_sequence
                        .map(|sequence| format!(", flushed sequence {sequence}"))
                        .unwrap_or_default();
                    self.set_info(format!(
                        "Vault write: LBA {} x {} blocks, txn {}{} ({})",
                        result.lba,
                        result.block_count,
                        result.transaction_id,
                        flushed,
                        result.durability
                    ));
                    self.refresh_status();
                }
                Err(message) => self.set_error(message),
            },
            ResponseKind::VaultFlush => match parse_value::<VaultFlushResult>(value) {
                Ok(result) => {
                    self.set_info(format!(
                        "Vault flushed: sequence {}, generation {}",
                        result.committed_sequence, result.generation
                    ));
                    self.refresh_status();
                }
                Err(message) => self.set_error(message),
            },
            ResponseKind::VaultTrim => match parse_value::<VaultTrimResult>(value) {
                Ok(result) => {
                    self.set_info(format!(
                        "Vault trim: LBA {} x {} blocks, txn {}",
                        result.lba, result.block_count, result.transaction_id
                    ));
                    self.refresh_status();
                }
                Err(message) => self.set_error(message),
            },
            ResponseKind::SetGamingMode => match parse_value::<GamingModeResult>(value) {
                Ok(result) => {
                    self.set_info(if result.enabled {
                        "Gaming Mode enabled. The driver bridge requests a 1 ms idle sleep while a phone is connected (no busy CPU core; actual timer granularity depends on Windows timer resolution)."
                    } else {
                        "Gaming Mode disabled. The driver bridge requests its normal 5 ms idle sleep."
                    });
                    self.refresh_status();
                    self.refresh_logs();
                }
                Err(message) => self.set_error(message),
            },
            ResponseKind::SetIscsi => match parse_value::<IscsiToggleResult>(value) {
                Ok(result) => {
                    self.set_info(if result.enabled {
                        "iSCSI target enabled on loopback. Add the portal and target in Windows iSCSI Initiator, then initialize the disk (GPT) and create an NTFS volume in Disk Management."
                    } else {
                        "iSCSI target disabled. Any Windows iSCSI session using this target loses its disk until you re-enable it and log in again."
                    });
                    self.refresh_status();
                    self.refresh_logs();
                }
                Err(message) => self.set_error(message),
            },
            ResponseKind::StartFpsMonitor => match parse_value::<FpsMonitorStatus>(value) {
                Ok(status) => {
                    if self.connected && self.tab == Tab::Gaming {
                        let message = format!(
                            "FPS monitor started: ETW session `{}` capturing DXGI/D3D9 Present-call cadence over a {}-ms rolling window.",
                            status.session_name, status.window_ms
                        );
                        self.fps_monitor.apply_status(status);
                        self.set_info(message);
                    } else {
                        self.fps_monitor.clear();
                    }
                }
                Err(message) => self.set_error(message),
            },
            ResponseKind::StopFpsMonitor => match parse_value::<FpsMonitorStatus>(value) {
                Ok(status) => {
                    if self.connected && self.tab == Tab::Gaming {
                        self.fps_monitor.apply_status(status);
                        self.set_info("FPS monitor stopped.");
                    } else {
                        self.fps_monitor.clear();
                    }
                }
                Err(message) => self.set_error(message),
            },
            ResponseKind::FpsMonitorStatus => match parse_value::<FpsMonitorStatus>(value) {
                Ok(status) => {
                    if self.connected && self.tab == Tab::Gaming {
                        self.fps_monitor.apply_status(status);
                    } else {
                        self.fps_monitor.clear();
                    }
                }
                Err(message) => self.set_error(message),
            },
        }
    }

    fn connection_bar(&mut self, ui: &mut egui::Ui) {
        let p = self.palette();
        ui.horizontal(|ui| {
            egui::Frame::new()
                .fill(soft_color(p.accent))
                .stroke(Stroke::new(1.0, p.accent))
                .corner_radius(CornerRadius::same(8))
                .inner_margin(egui::Margin::symmetric(9, 5))
                .show(ui, |ui| {
                    ui.label(RichText::new("HD").strong().color(p.accent));
                });
            ui.label(
                RichText::new("HyperDrive X")
                    .heading()
                    .strong()
                    .color(p.text),
            );
            ui.label(RichText::new("Desktop control console").color(p.muted));
            ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                if self.connected {
                    badge(ui, p, "Connected", p.success);
                } else if self.connecting {
                    ui.spinner();
                    badge(ui, p, "Connecting", p.warning);
                } else {
                    badge(ui, p, "Disconnected", p.muted);
                }
                if let Some(version) = &self.service_version {
                    ui.label(RichText::new(format!("service v{version}")).color(p.muted));
                }
                if let Some(addr) = &self.connected_addr {
                    ui.monospace(RichText::new(addr).color(p.muted));
                }
            });
        });
        ui.add_space(8.0);
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("Address").color(p.muted));
            ui.add_enabled(
                !self.connected && !self.connecting,
                egui::TextEdit::singleline(&mut self.addr)
                    .desired_width(130.0)
                    .text_color(p.text)
                    .background_color(p.input),
            );
            ui.label(RichText::new("Token file").color(p.muted));
            ui.add_enabled(
                !self.connected && !self.connecting,
                egui::TextEdit::singleline(&mut self.token_path)
                    .desired_width(250.0)
                    .text_color(p.text)
                    .background_color(p.input),
            );
            ui.label(RichText::new("Token override").color(p.muted));
            ui.add_enabled(
                !self.connected && !self.connecting,
                egui::TextEdit::singleline(&mut self.token_override)
                    .password(true)
                    .desired_width(130.0)
                    .text_color(p.text)
                    .background_color(p.input),
            );
            if self.connected {
                if ui
                    .add(secondary_button("Disconnect", p))
                    .on_hover_text("Close the loopback control connection")
                    .clicked()
                {
                    self.disconnect();
                }
                if ui.add(primary_button("Refresh now", p)).clicked() {
                    self.refresh_all();
                }
            } else if self.connecting {
                ui.spinner();
                ui.label(RichText::new("Authenticating...").color(p.muted));
            } else if ui.add(primary_button("Connect", p)).clicked() {
                self.start_connect();
            }
            if self.connected && self.in_flight > 0 {
                ui.spinner();
                ui.label(
                    RichText::new(format!("{} request(s) in flight", self.in_flight))
                        .color(p.muted),
                );
            }
        });
    }

    fn nav_panel(&mut self, ui: &mut egui::Ui) {
        let p = self.palette();
        ui.add_space(4.0);
        ui.label(RichText::new("WORKSPACE").small().strong().color(p.muted));
        ui.add_space(4.0);
        for tab in Tab::ALL {
            let selected = self.tab == tab;
            let text_color = if selected { p.accent } else { p.text };
            let button = egui::Button::new(RichText::new(tab.nav_label()).color(text_color))
                .fill(if selected {
                    p.accent_soft
                } else {
                    Color32::TRANSPARENT
                })
                .stroke(if selected {
                    Stroke::new(1.0, p.accent)
                } else {
                    Stroke::NONE
                })
                .min_size(Vec2::new(ui.available_width(), 34.0));
            if ui.add(button).clicked() {
                let previous = self.tab;
                self.tab = tab;
                if tab != Tab::Gaming {
                    self.frame_lab.stop();
                    if previous == Tab::Gaming {
                        self.stop_fps_monitor_on_leave();
                    }
                }
                if tab == Tab::PhoneResources && !self.phone_root.trim().is_empty() {
                    self.refresh_phone_browse();
                    self.refresh_phone_cache();
                }
                if tab == Tab::Logs && self.connected {
                    self.refresh_logs();
                }
            }
            ui.add_space(2.0);
        }
        ui.add_space(10.0);
        ui.separator();
        ui.add_space(8.0);
        ui.label(RichText::new("AT A GLANCE").small().strong().color(p.muted));
        ui.add_space(4.0);
        if self.connected {
            let connection = self
                .status
                .as_ref()
                .and_then(|status| status.connection.as_ref());
            if let Some(conn) = connection {
                status_line(ui, p, p.success, "Phone", &conn.server_name);
                status_line(
                    ui,
                    p,
                    p.muted,
                    "Session",
                    &format!("{} · {} blocks", conn.session_state, conn.total_blocks),
                );
            } else {
                status_line(ui, p, p.muted, "Phone", "Not connected");
            }
            if let Some(status) = &self.status {
                let bridge = &status.driver_bridge;
                if bridge.active {
                    status_line(
                        ui,
                        p,
                        p.success,
                        "Driver",
                        bridge.driver_version.as_deref().unwrap_or("active"),
                    );
                } else if status.driver_bridge_configured {
                    status_line(ui, p, p.warning, "Driver", "Waiting");
                } else {
                    status_line(ui, p, p.muted, "Driver", "Not configured");
                }
                status_line(
                    ui,
                    p,
                    if status.gaming_mode {
                        p.accent
                    } else {
                        p.muted
                    },
                    "Gaming",
                    if status.gaming_mode { "On" } else { "Off" },
                );
                let (iscsi_color, iscsi_text) = if status.iscsi.running {
                    (p.success, "Listening")
                } else if status.iscsi.enabled {
                    (p.warning, "Not running")
                } else {
                    (p.muted, "Off")
                };
                status_line(ui, p, iscsi_color, "iSCSI", iscsi_text);
                let vault_text = if !status.vault.exists {
                    "Not created"
                } else if status.vault.unlocked {
                    "Unlocked"
                } else {
                    "Locked"
                };
                status_line(ui, p, p.muted, "Vault", vault_text);
            }
        } else {
            ui.label(
                RichText::new("Connect to the local service to see live status.")
                    .small()
                    .color(p.muted),
            );
        }
        ui.add_space(12.0);
        ui.separator();
        ui.add_space(6.0);
        ui.checkbox(&mut self.auto_refresh, "Auto refresh status");
        let theme_label = if self.theme_dark {
            "Switch to light theme"
        } else {
            "Switch to dark theme"
        };
        if ui
            .add(secondary_button(theme_label, p).min_size(Vec2::new(ui.available_width(), 30.0)))
            .clicked()
        {
            self.theme_dark = !self.theme_dark;
            apply_theme(ui.ctx(), self.theme_dark);
        }
        ui.add_space(4.0);
        ui.label(
            RichText::new(format!("HyperDrive Desktop v{}", env!("CARGO_PKG_VERSION")))
                .small()
                .color(p.muted),
        );
    }

    fn page_header(&self, ui: &mut egui::Ui) {
        let p = self.palette();
        let tab = self.tab;
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.label(RichText::new(tab.title()).size(24.0).strong().color(p.text));
                ui.label(RichText::new(tab.subtitle()).color(p.muted));
            });
        });
        ui.add_space(10.0);
    }

    fn notice_bar(&mut self, ui: &mut egui::Ui) {
        let p = self.palette();
        let Some(notice) = self.notice.clone() else {
            return;
        };
        let (color, label) = if notice.error {
            (p.danger, "Error")
        } else {
            (p.success, "Status")
        };
        let mut dismiss = false;
        egui::Frame::new()
            .fill(soft_color(color))
            .stroke(Stroke::new(1.0, color))
            .corner_radius(CornerRadius::same(8))
            .inner_margin(egui::Margin::symmetric(12, 8))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(label).strong().color(color));
                    ui.label(RichText::new(&notice.text).color(p.text));
                    ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                        if ui.small_button("Dismiss").clicked() {
                            dismiss = true;
                        }
                    });
                });
            });
        if dismiss {
            self.notice = None;
        }
        ui.add_space(8.0);
    }

    fn status_tab(&mut self, ui: &mut egui::Ui) {
        let p = self.palette();
        let Some(status) = self.status.clone() else {
            card(ui, p, |ui| {
                ui.label(
                    RichText::new(if self.connected {
                        "Loading service status..."
                    } else {
                        "Connect to the service to load status."
                    })
                    .color(p.muted),
                );
            });
            return;
        };
        egui::ScrollArea::vertical()
            .id_salt("dashboard_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    if ui.add(primary_button("Refresh status", p)).clicked() {
                        self.refresh_status();
                    }
                    if ui
                        .add(secondary_button("Copy diagnostics", p))
                        .on_hover_text("Copy a text report of the current service and bridge state")
                        .clicked()
                    {
                        ui.ctx().copy_text(build_diagnostics(&status));
                        self.set_info("Diagnostics copied to clipboard");
                    }
                    if ui
                        .add(secondary_button("Open Game Optimizer", p))
                        .clicked()
                    {
                        self.tab = Tab::Gaming;
                    }
                });
                ui.add_space(10.0);

                let connection = status.connection.as_ref();
                let phone_value = if connection.is_some() {
                    "Connected"
                } else {
                    "Not connected"
                };
                let phone_color = if connection.is_some() {
                    p.success
                } else {
                    p.muted
                };
                let mut phone_lines = Vec::new();
                if let Some(conn) = connection {
                    phone_lines.push(format!("{} · {}", conn.server_name, conn.endpoint));
                    phone_lines.push(format!("Session {} · {} block size", conn.session_state, conn.block_size));
                    phone_lines.push(format!(
                        "{} of {} blocks allocated",
                        conn.allocated_blocks, conn.total_blocks
                    ));
                } else {
                    phone_lines.push("Pair and connect a phone to start remote I/O.".to_owned());
                }

                let bridge = &status.driver_bridge;
                let bridge_value = if bridge.active {
                    "Active"
                } else if status.driver_bridge_configured {
                    "Waiting for driver"
                } else {
                    "Not configured"
                };
                let bridge_color = if bridge.active {
                    p.success
                } else if status.driver_bridge_configured {
                    p.warning
                } else {
                    p.muted
                };
                let mut bridge_lines = Vec::new();
                bridge_lines.push(format!(
                    "Driver {} · ABI {}",
                    bridge.driver_version.as_deref().unwrap_or("-"),
                    bridge
                        .abi_version
                        .map_or_else(|| "-".to_owned(), |value| value.to_string())
                ));
                bridge_lines.push(format!(
                    "Queue {} · in flight {} · {} ok-or-failed / {} failed",
                    bridge.queue_depth, bridge.in_flight, bridge.completed_requests,
                    bridge.failed_requests
                ));
                if let Some(error) = &bridge.last_error {
                    bridge_lines.push(format!("Last error: {}", truncate(error, 58)));
                } else {
                    bridge_lines.push("No bridge error recorded.".to_owned());
                }

                let vault = &status.vault;
                let vault_value = if !vault.exists {
                    "Not created"
                } else if vault.unlocked {
                    "Unlocked"
                } else {
                    "Locked"
                };
                let vault_color = if vault.unlocked {
                    p.success
                } else if vault.exists {
                    p.warning
                } else {
                    p.muted
                };
                let mut vault_lines = Vec::new();
                vault_lines.push(format!(
                    "{} · {}",
                    vault.name.as_deref().unwrap_or("HyperDrive Vault"),
                    vault.key_mode.as_deref().unwrap_or("-")
                ));
                vault_lines.push(format!(
                    "Format v{} · epoch {} · {} blocks",
                    opt_u64(vault.format_version),
                    opt_u64(vault.key_epoch),
                    opt_u64(vault.capacity_blocks)
                ));
                vault_lines.push(format!(
                    "{} of {} blocks allocated",
                    opt_u64(vault.allocated_blocks),
                    opt_u64(vault.capacity_blocks)
                ));

                ui.columns(3, |columns| {
                    summary_card(
                        &mut columns[0],
                        p,
                        "PHONE CONNECTION",
                        phone_value,
                        phone_color,
                        if connection.is_some() {
                            "Remote disk active"
                        } else {
                            "Idle"
                        },
                        &phone_lines,
                    );
                    summary_card(
                        &mut columns[1],
                        p,
                        "DRIVER BRIDGE",
                        bridge_value,
                        bridge_color,
                        if bridge.active {
                            "Kernel virtual disk exposed"
                        } else {
                            "Driver status below"
                        },
                        &bridge_lines,
                    );
                    summary_card(
                        &mut columns[2],
                        p,
                        "ENCRYPTED VAULT",
                        vault_value,
                        vault_color,
                        "Local format-v2 store",
                        &vault_lines,
                    );
                });
                ui.add_space(12.0);

                card(ui, p, |ui| {
                    ui.horizontal(|ui| {
                        section_title(ui, p, "Gaming Mode");
                        badge(
                            ui,
                            p,
                            if status.gaming_mode { "ON" } else { "OFF" },
                            if status.gaming_mode {
                                p.accent
                            } else {
                                p.muted
                            },
                        );
                    });
                    ui.label(
                        RichText::new(if status.gaming_mode {
                            "Idle driver-bridge polls request a 1 ms sleep while a phone is connected instead of the normal 5 ms sleep. No busy CPU core; actual timer granularity depends on Windows timer resolution."
                        } else {
                            "Standard polling: the driver bridge requests a 5 ms sleep between idle polls. No link throughput, GPU, or anti-cheat effects are claimed."
                        })
                        .color(p.muted),
                    );
                    if ui.add(secondary_button("Open Game Optimizer", p)).clicked() {
                        self.tab = Tab::Gaming;
                    }
                });
                ui.add_space(12.0);

                card(ui, p, |ui| {
                    ui.horizontal(|ui| {
                        section_title(ui, p, "iSCSI target");
                        let (label, color) = if status.iscsi.running {
                            ("LISTENING", p.success)
                        } else if status.iscsi.enabled {
                            ("NOT RUNNING", p.warning)
                        } else {
                            ("OFF", p.muted)
                        };
                        badge(ui, p, label, color);
                    });
                    let summary = if let Some(addr) = &status.iscsi.listen_addr {
                        format!(
                            "Exporting {} on {addr}{}.",
                            status.iscsi.target_name,
                            if status.iscsi.read_only { " (read-only)" } else { "" }
                        )
                    } else if let Some(error) = &status.iscsi.error {
                        format!("The iSCSI listener is not running: {error}")
                    } else {
                        "Disabled. Enable the loopback target to attach the paired phone's block store as a Windows disk without a kernel driver.".to_owned()
                    };
                    ui.label(RichText::new(summary).color(p.muted));
                    if ui.add(secondary_button("Open iSCSI Target", p)).clicked() {
                        self.tab = Tab::Iscsi;
                    }
                });
                ui.add_space(12.0);

                card(ui, p, |ui| {
                    section_title(ui, p, "Service diagnostics");
                    egui::Grid::new("service_status_grid")
                        .num_columns(2)
                        .striped(true)
                        .spacing([16.0, 6.0])
                        .show(ui, |ui| {
                            kv(ui, p, "Service version", &status.service_version);
                            kv(ui, p, "Control protocol ABI", status.abi_version.to_string());
                            kv(ui, p, "Data directory", &status.data_dir);
                            kv(ui, p, "Control address", &status.control_addr);
                            kv(
                                ui,
                                p,
                                "Driver bridge configured",
                                status.driver_bridge_configured.to_string(),
                            );
                            kv(
                                ui,
                                p,
                                "Driver bridge active",
                                status.driver_bridge_active.to_string(),
                            );
                            kv(ui, p, "Gaming Mode", status.gaming_mode.to_string());
                            kv(ui, p, "iSCSI enabled", status.iscsi.enabled.to_string());
                            kv(ui, p, "iSCSI running", status.iscsi.running.to_string());
                            kv(ui, p, "iSCSI target", &status.iscsi.target_name);
                            kv(ui, p, "Identity fingerprint", &status.identity_fingerprint);
                            kv(ui, p, "Identity device id", &status.identity_device_id);
                        });
                });
                ui.add_space(12.0);

                card(ui, p, |ui| {
                    section_title(ui, p, "Remote connection");
                    if let Some(conn) = &status.connection {
                        connection_details(ui, p, "dashboard_connection_grid", conn);
                    } else {
                        ui.label(
                            RichText::new("No phone is connected. Pair and connect on the Pair & Connect page.")
                                .color(p.muted),
                        );
                    }
                });
                ui.add_space(12.0);

                card(ui, p, |ui| {
                    ui.horizontal(|ui| {
                        section_title(ui, p, &format!("Paired phones ({})", status.paired_servers.len()));
                        if ui.add(secondary_button("Manage", p)).clicked() {
                            self.tab = Tab::Pair;
                        }
                    });
                    if status.paired_servers.is_empty() {
                        ui.label(
                            RichText::new("No paired phones yet.")
                                .color(p.muted),
                        );
                    } else {
                        paired_table(ui, p, &status.paired_servers, None);
                    }
                });
            });
    }

    fn pair_tab(&mut self, ui: &mut egui::Ui) {
        let p = self.palette();
        egui::ScrollArea::vertical()
            .id_salt("pair_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                card(ui, p, |ui| {
                    section_title(ui, p, "Pair a phone");
                    ui.label(
                        RichText::new("Paste a single-use pairing offer produced by HyperDrive Mobile. The offer grants one pairing attempt and expires on the phone's clock; this client does not second-guess that clock.")
                            .color(p.muted),
                    );
                    ui.add_space(4.0);
                    ui.add(
                        egui::TextEdit::multiline(&mut self.pairing_offer)
                            .hint_text("HDX1:...")
                            .desired_width(f32::INFINITY)
                            .desired_rows(3)
                            .text_color(p.text)
                            .background_color(p.input),
                    );
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Display name").color(p.muted));
                        ui.add(
                            egui::TextEdit::singleline(&mut self.pairing_name)
                                .hint_text("Kitchen Phone")
                                .desired_width(240.0)
                                .text_color(p.text)
                                .background_color(p.input),
                        );
                        let pair_enabled = self.connected && !self.pairing_offer.trim().is_empty();
                        if ui
                            .add_enabled(pair_enabled, primary_button("Pair phone", p))
                            .clicked()
                        {
                            let offer = self.pairing_offer.trim().to_owned();
                            let name = self.pairing_name.trim();
                            let name = if name.is_empty() {
                                None
                            } else {
                                Some(name.to_owned())
                            };
                            self.set_info("Pairing with one-time offer...");
                            self.send(ResponseKind::Pair, ControlCommand::Pair { offer, name });
                        }
                        if ui.add(secondary_button("Clear offer", p)).clicked() {
                            self.pairing_offer.zeroize();
                            self.pairing_offer.clear();
                            self.set_info("Cleared the pairing offer field");
                        }
                    });
                    if !self.connected {
                        ui.label(
                            RichText::new("Connect to the service first.")
                                .color(p.warning),
                        );
                    }
                });
                ui.add_space(12.0);

                card(ui, p, |ui| {
                    ui.horizontal(|ui| {
                        section_title(ui, p, &format!("Paired phones ({})", self.paired.len()));
                        if ui.add(secondary_button("Refresh list", p)).clicked() {
                            self.refresh_paired();
                            self.refresh_status();
                        }
                        let has_connection = self
                            .status
                            .as_ref()
                            .is_some_and(|status| status.connection.is_some());
                        if ui
                            .add_enabled(
                                self.connected && has_connection && self.in_flight == 0,
                                secondary_button("Disconnect phone", p),
                            )
                            .clicked()
                        {
                            self.send(ResponseKind::Disconnect, ControlCommand::Disconnect);
                        }
                    });
                    if self.paired.is_empty() {
                        ui.label(
                            RichText::new("No paired phones. Create a pairing code in HyperDrive Mobile and paste it above.")
                                .color(p.muted),
                        );
                    } else {
                        let active_server_id = self
                            .status
                            .as_ref()
                            .and_then(|status| status.connection.as_ref())
                            .map(|conn| conn.server_id.clone());
                        let mut connect_id: Option<String> = None;
                        let mut forget: Option<(String, String)> = None;
                        egui::Grid::new("paired_actions_grid")
                            .num_columns(6)
                            .striped(true)
                            .spacing([14.0, 8.0])
                            .show(ui, |ui| {
                                for label in [
                                    "Name",
                                    "Endpoint",
                                    "Server id",
                                    "Paired (UTC)",
                                    "Last connected (UTC)",
                                    "Actions",
                                ] {
                                    ui.label(RichText::new(label).strong().color(p.muted));
                                }
                                ui.end_row();
                                for server in &self.paired {
                                    ui.label(RichText::new(&server.name).strong());
                                    ui.monospace(&server.endpoint);
                                    ui.monospace(short_id(&server.server_id));
                                    ui.monospace(format_unix_ms(server.paired_at_ms));
                                    ui.monospace(opt_timestamp(server.last_connected_ms));
                                    ui.horizontal(|ui| {
                                        let is_active = active_server_id
                                            .as_deref()
                                            .is_some_and(|id| id == server.server_id);
                                        let button_text = if is_active {
                                            "Reconnect"
                                        } else {
                                            "Connect"
                                        };
                                        if ui
                                            .add_enabled(
                                                self.connected
                                                    && self.in_flight == 0
                                                    && !is_active,
                                                primary_button(button_text, p),
                                            )
                                            .clicked()
                                        {
                                            connect_id = Some(server.server_id.clone());
                                        }
                                        if ui
                                            .add_enabled(
                                                self.connected && self.in_flight == 0,
                                                danger_button("Forget", p),
                                            )
                                            .clicked()
                                        {
                                            forget = Some((
                                                server.server_id.clone(),
                                                server.name.clone(),
                                            ));
                                        }
                                    });
                                    ui.end_row();
                                }
                            });
                        if let Some(server_id) = connect_id {
                            self.set_info("Connecting to phone...");
                            self.send(ResponseKind::Connect, ControlCommand::Connect { server_id });
                        }
                        if let Some((server_id, name)) = forget {
                            self.confirm = Some(ConfirmAction::ForgetServer { server_id, name });
                        }
                    }
                });
            });
    }

    fn remote_tab(&mut self, ui: &mut egui::Ui) {
        let p = self.palette();
        let connection = self
            .status
            .as_ref()
            .and_then(|status| status.connection.clone());
        egui::ScrollArea::vertical()
            .id_salt("remote_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let Some(conn) = connection else {
                    card(ui, p, |ui| {
                        section_title(ui, p, "No phone connected");
                        ui.label(
                            RichText::new("Pair and connect a phone before using the remote disk controls.")
                                .color(p.muted),
                        );
                        if ui.add(primary_button("Go to Pair & Connect", p)).clicked() {
                            self.tab = Tab::Pair;
                        }
                    });
                    return;
                };

                card(ui, p, |ui| {
                    ui.horizontal(|ui| {
                        section_title(ui, p, "Session geometry");
                        badge(ui, p, &conn.session_state, p.success);
                    });
                    egui::Grid::new("remote_geometry_grid")
                        .num_columns(2)
                        .striped(true)
                        .spacing([16.0, 6.0])
                        .show(ui, |ui| {
                            kv(ui, p, "Phone", &conn.server_name);
                            kv(ui, p, "Endpoint", &conn.endpoint);
                            kv(ui, p, "Session id", conn.session_id.to_string());
                            kv(ui, p, "Block size", format!("{} bytes", conn.block_size));
                            kv(
                                ui,
                                p,
                                "Capacity",
                                format!(
                                    "{} blocks ({}, {})",
                                    conn.total_blocks,
                                    format_size(conn.total_blocks.saturating_mul(u64::from(conn.block_size))),
                                    format_size(conn.allocated_blocks.saturating_mul(u64::from(conn.block_size)))
                                ),
                            );
                            kv(ui, p, "Allocated blocks", conn.allocated_blocks.to_string());
                            kv(
                                ui,
                                p,
                                "Max request",
                                format!(
                                    "{} blocks ({} in flight advertised)",
                                    conn.max_request_blocks, conn.max_inflight
                                ),
                            );
                            kv(
                                ui,
                                p,
                                "Policy",
                                format!(
                                    "{} · {}",
                                    if conn.read_only { "Read-only" } else { "Read/write" },
                                    if conn.trim_allowed { "TRIM allowed" } else { "TRIM disabled" }
                                ),
                            );
                        });
                    if conn.read_only {
                        ui.add_space(6.0);
                        ui.label(
                            RichText::new("The phone advertises this store as read-only. Writes and UNMAP are disabled.")
                                .color(p.warning),
                        );
                    } else if !conn.trim_allowed {
                        ui.add_space(6.0);
                        ui.label(
                            RichText::new("TRIM/UNMAP is disabled by the phone's storage policy.")
                                .color(p.warning),
                        );
                    }
                });
                ui.add_space(12.0);

                card(ui, p, |ui| {
                    section_title(ui, p, "Block I/O");
                    ui.label(
                        RichText::new("Inputs are validated against this session's block size, capacity, and maximum request blocks. The phone serves its block store as currently implemented (format-v1 plaintext); TLS protects the link, not data at rest on the phone.")
                            .color(p.muted),
                    );
                    ui.add_space(4.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new("LBA").color(p.muted));
                        ui.add(
                            egui::TextEdit::singleline(&mut self.remote_lba)
                                .desired_width(100.0)
                                .text_color(p.text)
                                .background_color(p.input),
                        );
                        ui.label(RichText::new("Block count").color(p.muted));
                        ui.add(
                            egui::TextEdit::singleline(&mut self.remote_blocks)
                                .desired_width(70.0)
                                .text_color(p.text)
                                .background_color(p.input),
                        );
                        ui.label(
                            RichText::new(format!(
                                "1..={}",
                                conn.max_request_blocks.min(1_000_000)
                            ))
                            .color(p.muted),
                        );
                        ui.add_enabled(
                            !conn.read_only,
                            egui::Checkbox::new(&mut self.remote_fua, "FUA (flush through after write)"),
                        );
                    });
                    ui.label(RichText::new("Write pattern (repeated to fill requested blocks)").color(p.muted));
                    ui.add(
                        egui::TextEdit::multiline(&mut self.remote_pattern)
                            .desired_width(f32::INFINITY)
                            .desired_rows(2)
                            .text_color(p.text)
                            .background_color(p.input),
                    );
                    ui.add_space(4.0);
                    let can_io = self.connected && self.in_flight == 0;
                    let can_write = can_io && !conn.read_only;
                    let can_trim = can_write && conn.trim_allowed;
                    let mut write_clicked = false;
                    let mut read_clicked = false;
                    let mut flush_clicked = false;
                    let mut unmap_clicked = false;
                    ui.horizontal_wrapped(|ui| {
                        write_clicked = ui
                            .add_enabled(can_write, primary_button("Write pattern", p))
                            .clicked();
                        read_clicked = ui
                            .add_enabled(can_io, primary_button("Read", p))
                            .clicked();
                        flush_clicked = ui
                            .add_enabled(can_io, secondary_button("Flush", p))
                            .clicked();
                        unmap_clicked = ui
                            .add_enabled(can_trim, danger_button("Unmap (TRIM)...", p))
                            .clicked();
                    });
                    if write_clicked {
                        match parse_remote_io(&self.remote_lba, &self.remote_blocks, &conn)
                            .and_then(|(lba, block_count)| {
                                pattern_data_with_block_size(
                                    &self.remote_pattern,
                                    block_count,
                                    conn.block_size as usize,
                                )
                                .map(|data| (lba, block_count, data))
                            }) {
                            Ok((lba, _block_count, data)) => {
                                self.send(
                                    ResponseKind::RemoteWrite,
                                    ControlCommand::RemoteWrite {
                                        lba,
                                        data: BASE64.encode(&data),
                                        fua: self.remote_fua,
                                    },
                                );
                            }
                            Err(message) => self.set_error(message),
                        }
                    } else if read_clicked {
                        match parse_remote_io(&self.remote_lba, &self.remote_blocks, &conn) {
                            Ok((lba, block_count)) => self.send(
                                ResponseKind::RemoteRead,
                                ControlCommand::RemoteRead { lba, block_count },
                            ),
                            Err(message) => self.set_error(message),
                        }
                    } else if flush_clicked {
                        self.send(
                            ResponseKind::RemoteFlush,
                            ControlCommand::RemoteFlush {
                                transaction_id: None,
                            },
                        );
                    } else if unmap_clicked {
                        match parse_remote_io(&self.remote_lba, &self.remote_blocks, &conn) {
                            Ok((lba, block_count)) => {
                                self.confirm =
                                    Some(ConfirmAction::RemoteUnmap { lba, block_count });
                            }
                            Err(message) => self.set_error(message),
                        }
                    }
                });
                ui.add_space(12.0);

                card(ui, p, |ui| {
                    section_title(ui, p, "Read preview");
                    if let Some(preview) = &self.remote_preview {
                        ui.label(RichText::new(&preview.summary).strong());
                        egui::ScrollArea::vertical()
                            .id_salt("remote_preview")
                            .max_height(280.0)
                            .show(ui, |ui| {
                                ui.monospace(&preview.hexdump);
                            });
                    } else {
                        ui.label(
                            RichText::new("Read results appear here as a hex preview (first 512 bytes).")
                                .color(p.muted),
                        );
                    }
                });
            });
    }

    fn vault_tab(&mut self, ui: &mut egui::Ui) {
        let p = self.palette();
        let Some(vault) = self.vault.clone() else {
            card(ui, p, |ui| {
                ui.label(
                    RichText::new("Connect to the service to inspect the encrypted vault.")
                        .color(p.muted),
                );
            });
            return;
        };
        egui::ScrollArea::vertical()
            .id_salt("vault_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                card(ui, p, |ui| {
                    section_title(ui, p, "Vault status");
                    vault_summary_grid(ui, p, "vault_tab_grid", &vault);
                    if let Some(status) = &self.vault {
                        if status.unlocked != vault.unlocked || status.exists != vault.exists {
                            ui.label(
                                RichText::new("Vault state changed; refresh status.")
                                    .color(p.warning),
                            );
                        }
                    }
                });
                ui.add_space(12.0);
                card(ui, p, |ui| {
                    if !vault.exists {
                        self.vault_create_ui(ui);
                    } else if !vault.unlocked {
                        self.vault_unlock_ui(ui, &vault);
                    } else {
                        self.vault_io_ui(ui, &vault);
                    }
                });
            });
    }

    fn vault_create_ui(&mut self, ui: &mut egui::Ui) {
        let p = self.palette();
        section_title(ui, p, "Create encrypted vault");
        ui.label(
            RichText::new("Creates a format-v2 block store whose data blocks and journal records are protected with AES-256-GCM. Password mode derives the data key with Argon2id; DPAPI mode generates a random key and wraps it with Windows DPAPI for the service account.")
                .color(p.muted),
        );
        ui.add_space(4.0);
        egui::Grid::new("vault_create_grid")
            .num_columns(2)
            .spacing([14.0, 8.0])
            .show(ui, |ui| {
                ui.label(RichText::new("Capacity (MiB)").color(p.muted));
                ui.add(
                    egui::TextEdit::singleline(&mut self.vault_capacity_mib)
                        .desired_width(130.0)
                        .text_color(p.text)
                        .background_color(p.input),
                );
                ui.end_row();
                ui.label(RichText::new("Display name").color(p.muted));
                ui.add(
                    egui::TextEdit::singleline(&mut self.vault_name)
                        .hint_text("HyperDrive Vault")
                        .desired_width(280.0)
                        .text_color(p.text)
                        .background_color(p.input),
                );
                ui.end_row();
                ui.label(RichText::new("Key custody").color(p.muted));
                ui.horizontal(|ui| {
                    ui.radio_value(&mut self.vault_use_dpapi, false, "Password (Argon2id)");
                    ui.radio_value(
                        &mut self.vault_use_dpapi,
                        true,
                        "DPAPI (current Windows user)",
                    );
                });
                ui.end_row();
                if !self.vault_use_dpapi {
                    ui.label(RichText::new("Password").color(p.muted));
                    ui.add(
                        egui::TextEdit::singleline(&mut self.vault_password)
                            .password(true)
                            .desired_width(280.0)
                            .text_color(p.text)
                            .background_color(p.input),
                    );
                    ui.end_row();
                }
            });
        ui.add_space(6.0);
        let create_clicked = ui
            .add_enabled(
                self.connected && self.in_flight == 0,
                primary_button("Create encrypted vault", p),
            )
            .clicked();
        if create_clicked {
            match parse_capacity_mib(&self.vault_capacity_mib) {
                Ok(capacity_bytes) => {
                    let use_dpapi = self.vault_use_dpapi;
                    let password = if use_dpapi {
                        None
                    } else if self.vault_password.is_empty() {
                        self.set_error("Enter a vault password");
                        return;
                    } else {
                        Some(std::mem::take(&mut self.vault_password))
                    };
                    let name = self.vault_name.trim();
                    let name = if name.is_empty() {
                        None
                    } else {
                        Some(name.to_owned())
                    };
                    self.set_info("Creating encrypted vault (key derivation may take a moment)...");
                    self.send(
                        ResponseKind::VaultCreate,
                        ControlCommand::VaultCreate {
                            capacity_bytes,
                            name,
                            password,
                            use_dpapi,
                            journal_bytes: None,
                            checkpoint_bytes: None,
                        },
                    );
                }
                Err(message) => self.set_error(message),
            }
        }
    }

    fn vault_unlock_ui(&mut self, ui: &mut egui::Ui, vault: &VaultStatus) {
        let p = self.palette();
        section_title(ui, p, "Vault is locked");
        let key_mode = vault.key_mode.as_deref().unwrap_or("password");
        if key_mode == "dpapi" {
            ui.label(
                RichText::new("The vault data key is wrapped with Windows DPAPI for the service account. Unlocking requires the same Windows account context as creation.")
                    .color(p.muted),
            );
            if ui
                .add_enabled(
                    self.connected && self.in_flight == 0,
                    primary_button("Unlock with DPAPI", p),
                )
                .clicked()
            {
                self.send(
                    ResponseKind::VaultUnlock,
                    ControlCommand::VaultUnlock { password: None },
                );
            }
        } else {
            ui.label(
                RichText::new(
                    "Enter the vault password to derive the data key and unlock the store.",
                )
                .color(p.muted),
            );
            ui.horizontal(|ui| {
                ui.label(RichText::new("Password").color(p.muted));
                ui.add(
                    egui::TextEdit::singleline(&mut self.vault_unlock_password)
                        .password(true)
                        .desired_width(280.0)
                        .text_color(p.text)
                        .background_color(p.input),
                );
                if ui
                    .add_enabled(
                        self.connected && self.in_flight == 0,
                        primary_button("Unlock", p),
                    )
                    .clicked()
                {
                    let password = std::mem::take(&mut self.vault_unlock_password);
                    if password.is_empty() {
                        self.set_error("Enter the vault password");
                    } else {
                        self.set_info("Unlocking vault (Argon2id derivation)...");
                        self.send(
                            ResponseKind::VaultUnlock,
                            ControlCommand::VaultUnlock {
                                password: Some(password),
                            },
                        );
                    }
                }
            });
        }
    }

    fn vault_io_ui(&mut self, ui: &mut egui::Ui, vault: &VaultStatus) {
        let p = self.palette();
        section_title(ui, p, "Vault block I/O");
        let capacity_blocks = vault.capacity_blocks;
        ui.label(
            RichText::new(format!(
                "Unlocked vault {:?} ({}) — {} blocks of {} bytes",
                vault.name.as_deref().unwrap_or("?"),
                vault.key_mode.as_deref().unwrap_or("?"),
                capacity_blocks.unwrap_or(0),
                VAULT_BLOCK_SIZE
            ))
            .color(p.muted),
        );
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("LBA").color(p.muted));
            ui.add(
                egui::TextEdit::singleline(&mut self.vault_lba)
                    .desired_width(100.0)
                    .text_color(p.text)
                    .background_color(p.input),
            );
            ui.label(RichText::new("Block count").color(p.muted));
            ui.add(
                egui::TextEdit::singleline(&mut self.vault_blocks)
                    .desired_width(70.0)
                    .text_color(p.text)
                    .background_color(p.input),
            );
            ui.label(RichText::new(format!("1..={MAX_VAULT_IO_BLOCKS}")).color(p.muted));
            ui.checkbox(&mut self.vault_fua, "FUA");
            ui.label(RichText::new("Durability").color(p.muted));
            egui::ComboBox::from_id_salt("vault_durability")
                .selected_text(if self.vault_durability_index == 0 {
                    "journal"
                } else {
                    "data"
                })
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.vault_durability_index, 0, "journal");
                    ui.selectable_value(&mut self.vault_durability_index, 1, "data");
                });
        });
        ui.label(RichText::new("Write pattern (repeated to fill requested blocks)").color(p.muted));
        ui.add(
            egui::TextEdit::multiline(&mut self.vault_pattern)
                .desired_width(f32::INFINITY)
                .desired_rows(2)
                .text_color(p.text)
                .background_color(p.input),
        );
        ui.add_space(4.0);
        let can_io = self.connected && self.in_flight == 0;
        let mut write_clicked = false;
        let mut read_clicked = false;
        let mut flush_clicked = false;
        let mut trim_clicked = false;
        let mut lock_clicked = false;
        ui.horizontal_wrapped(|ui| {
            write_clicked = ui
                .add_enabled(can_io, primary_button("Write pattern", p))
                .clicked();
            read_clicked = ui.add_enabled(can_io, primary_button("Read", p)).clicked();
            flush_clicked = ui
                .add_enabled(can_io, secondary_button("Flush", p))
                .clicked();
            trim_clicked = ui
                .add_enabled(can_io, danger_button("Trim...", p))
                .clicked();
            ui.separator();
            lock_clicked = ui
                .add_enabled(can_io, secondary_button("Lock vault", p))
                .clicked();
        });
        if write_clicked {
            match parse_vault_io(&self.vault_lba, &self.vault_blocks, capacity_blocks).and_then(
                |(lba, block_count)| {
                    pattern_data_with_block_size(&self.vault_pattern, block_count, VAULT_BLOCK_SIZE)
                        .map(|data| (lba, block_count, data))
                },
            ) {
                Ok((lba, _block_count, data)) => {
                    let durability = if self.vault_durability_index == 0 {
                        "journal".to_owned()
                    } else {
                        "data".to_owned()
                    };
                    self.send(
                        ResponseKind::VaultWrite,
                        ControlCommand::VaultWrite {
                            lba,
                            data: BASE64.encode(&data),
                            durability: Some(durability),
                            fua: self.vault_fua,
                        },
                    );
                }
                Err(message) => self.set_error(message),
            }
        } else if read_clicked {
            match parse_vault_io(&self.vault_lba, &self.vault_blocks, capacity_blocks) {
                Ok((lba, block_count)) => self.send(
                    ResponseKind::VaultRead,
                    ControlCommand::VaultRead { lba, block_count },
                ),
                Err(message) => self.set_error(message),
            }
        } else if flush_clicked {
            self.send(ResponseKind::VaultFlush, ControlCommand::VaultFlush);
        } else if trim_clicked {
            match parse_vault_io(&self.vault_lba, &self.vault_blocks, capacity_blocks) {
                Ok((lba, block_count)) => {
                    self.confirm = Some(ConfirmAction::VaultTrim { lba, block_count });
                }
                Err(message) => self.set_error(message),
            }
        } else if lock_clicked {
            self.send(ResponseKind::VaultLock, ControlCommand::VaultLock);
        }
        ui.add_space(8.0);
        ui.separator();
        ui.add_space(6.0);
        if let Some(preview) = &self.vault_preview {
            ui.label(RichText::new(&preview.summary).strong());
            egui::ScrollArea::vertical()
                .id_salt("vault_preview")
                .max_height(240.0)
                .show(ui, |ui| {
                    ui.monospace(&preview.hexdump);
                });
        } else {
            ui.label(
                RichText::new("Vault read results appear here as a hex preview (first 512 bytes).")
                    .color(p.muted),
            );
        }
    }

    fn phone_tab(&mut self, ui: &mut egui::Ui) {
        let p = self.palette();
        egui::ScrollArea::vertical()
            .id_salt("phone_resources_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                card(ui, p, |ui| {
                    section_title(ui, p, "Phone mount & cache folder");
                    ui.label(
                        RichText::new("Phone Resources treats a mounted HyperDrive phone disk (or any folder you choose) as ordinary Windows storage. Copy, gzip compression/decompression, browsing, and cache eviction run as explicit PC-side tasks against that path. It is not a transparent Windows cache, does not run code on the phone, and gzip work runs on this PC's CPU.")
                            .color(p.text),
                    );
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new("If the phone is exposed through the iSCSI target or the test driver, assign it a drive letter in Disk Management first; this page does not create partitions or volumes.")
                            .color(p.muted),
                    );
                    ui.add_space(6.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new("Phone mount / folder").color(p.muted));
                        ui.add(
                            egui::TextEdit::singleline(&mut self.phone_root)
                                .hint_text(r"e.g. E:\ or D:\PhoneMount")
                                .desired_width(260.0)
                                .text_color(p.text)
                                .background_color(p.input),
                        );
                        if ui.add(primary_button("Browse phone", p)).clicked() {
                            self.refresh_phone_browse();
                            self.refresh_phone_cache();
                        }
                        ui.label(RichText::new("Cache quota").color(p.muted));
                        ui.add(
                            egui::TextEdit::singleline(&mut self.phone_cache_quota_mib)
                                .desired_width(70.0)
                                .text_color(p.text)
                                .background_color(p.input),
                        );
                        ui.label(RichText::new("MiB").color(p.muted));
                    });
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new("Cache subfolder (relative)").color(p.muted));
                        ui.add(
                            egui::TextEdit::singleline(&mut self.phone_cache_subdir)
                                .desired_width(200.0)
                                .text_color(p.text)
                                .background_color(p.input),
                        );
                        if ui.add(secondary_button("Refresh cache", p)).clicked() {
                            self.refresh_phone_cache();
                        }
                        if ui
                            .add(secondary_button("Open cache folder", p))
                            .on_hover_text("Browse the cache subfolder on the phone mount")
                            .clicked()
                        {
                            self.phone_remote_dir = self.phone_cache_subdir.trim().to_owned();
                            self.refresh_phone_browse();
                        }
                    });
                    ui.add_space(4.0);
                    if let Some(error) = &self.phone_cache_error {
                        ui.colored_label(p.danger, error);
                    } else if self.phone_cache_pending {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label(RichText::new("Checking cache folder...").color(p.muted));
                        });
                    } else if let Some(stats) = self.phone_cache_stats {
                        if stats.exists {
                            ui.label(
                                RichText::new(format!(
                                    "Cache usage: {} file(s), {} (quota {} MiB). Oldest cache files are evicted only when a new cache file would exceed the quota.",
                                    stats.files,
                                    format_size(stats.bytes),
                                    self.phone_cache_quota_mib.trim()
                                ))
                                .color(p.muted),
                            );
                        } else {
                            ui.label(
                                RichText::new("Cache folder does not exist yet; it is created automatically by the first Put in cache task.")
                                    .color(p.muted),
                            );
                        }
                    } else {
                        ui.label(
                            RichText::new("Enter the phone mount path and click Browse phone to check the cache folder.")
                                .color(p.muted),
                        );
                    }
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new("Each cached file is copied to a .hdx-part staging name, flushed, then renamed. Same-named cache entries are replaced; existing files elsewhere are never overwritten.")
                            .small()
                            .color(p.muted),
                    );
                });
                ui.add_space(12.0);

                card(ui, p, |ui| {
                    section_title(ui, p, "Transfer, compress, and cache");
                    ui.label(RichText::new("Local file -> phone").strong().color(p.text));
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new("Local file").color(p.muted));
                        ui.add(
                            egui::TextEdit::singleline(&mut self.phone_upload_path)
                                .hint_text(r"C:\Users\me\Downloads\file.bin")
                                .desired_width(420.0)
                                .text_color(p.text)
                                .background_color(p.input),
                        );
                    });
                    ui.horizontal_wrapped(|ui| {
                        ui.label(
                            RichText::new("Destination on phone (relative; blank = current browser folder + file name)")
                                .color(p.muted),
                        );
                        ui.add(
                            egui::TextEdit::singleline(&mut self.phone_dest_relative)
                                .hint_text("Inbox/file.bin")
                                .desired_width(240.0)
                                .text_color(p.text)
                                .background_color(p.input),
                        );
                    });
                    ui.horizontal_wrapped(|ui| {
                        if ui.add(primary_button("Copy to phone", p)).clicked() {
                            self.queue_copy_to_phone();
                        }
                        if ui
                            .add(primary_button("Compress to phone (.gz)", p))
                            .clicked()
                        {
                            self.queue_compress_to_phone();
                        }
                        if ui.add(secondary_button("Put in cache", p)).clicked() {
                            self.queue_cache_put();
                        }
                    });
                    ui.label(
                        RichText::new("Compression uses gzip on this PC and appends .gz when missing. Put in cache copies the local file into the cache subfolder above and evicts the oldest cached files only if needed to stay within the quota.")
                            .small()
                            .color(p.muted),
                    );
                    ui.add_space(6.0);
                    ui.separator();
                    ui.add_space(6.0);
                    ui.label(RichText::new("Phone file -> local PC").strong().color(p.text));
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new("Phone file (relative)").color(p.muted));
                        ui.add(
                            egui::TextEdit::singleline(&mut self.phone_download_relative)
                                .hint_text("Inbox/file.bin.gz (or Select a file in the browser)")
                                .desired_width(380.0)
                                .text_color(p.text)
                                .background_color(p.input),
                        );
                    });
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new("Local folder").color(p.muted));
                        ui.add(
                            egui::TextEdit::singleline(&mut self.phone_local_dir)
                                .hint_text(r"C:\Users\me\Downloads\HyperDriveFromPhone")
                                .desired_width(380.0)
                                .text_color(p.text)
                                .background_color(p.input),
                        );
                    });
                    ui.horizontal_wrapped(|ui| {
                        if ui.add(primary_button("Copy from phone", p)).clicked() {
                            self.queue_copy_from_phone();
                        }
                        if ui
                            .add(secondary_button("Decompress from phone (.gz)", p))
                            .clicked()
                        {
                            self.queue_decompress_from_phone();
                        }
                    });
                    ui.label(
                        RichText::new("Decompression only accepts a .gz phone file and writes the original name into the local folder; gunzip runs on this PC. Existing local or phone files are never overwritten.")
                            .small()
                            .color(p.muted),
                    );
                });
                ui.add_space(12.0);

                card(ui, p, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        section_title(ui, p, "Phone browser");
                        if self.phone_browse_pending {
                            ui.spinner();
                            ui.label(RichText::new("Loading...").color(p.muted));
                        }
                        let at_root = self.phone_remote_dir.trim().is_empty();
                        if ui
                            .add_enabled(!at_root, secondary_button("Up", p))
                            .clicked()
                        {
                            let current = PathBuf::from(self.phone_remote_dir.trim());
                            self.phone_remote_dir = current
                                .parent()
                                .map(|path| path.to_string_lossy().into_owned())
                                .unwrap_or_default();
                            self.refresh_phone_browse();
                        }
                        if ui.add(secondary_button("Refresh folder", p)).clicked() {
                            self.refresh_phone_browse();
                        }
                    });
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new("Current folder").color(p.muted));
                        if self.phone_remote_dir.trim().is_empty() {
                            ui.monospace("(phone root)");
                        } else {
                            ui.monospace(self.phone_remote_dir.trim());
                        }
                    });
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new("New folder").color(p.muted));
                        ui.add(
                            egui::TextEdit::singleline(&mut self.phone_new_folder)
                                .hint_text("Inbox or Archive/2026")
                                .desired_width(220.0)
                                .text_color(p.text)
                                .background_color(p.input),
                        );
                        if ui.add(secondary_button("Create folder", p)).clicked() {
                            self.queue_create_folder();
                        }
                    });
                    if let Some(error) = &self.phone_listing_error {
                        ui.colored_label(p.danger, error);
                    }
                    let mut open_dir: Option<PathBuf> = None;
                    let mut select_file: Option<PathBuf> = None;
                    let mut delete_file: Option<PathBuf> = None;
                    if let Some(listing) = &self.phone_listing {
                        let root = if self.phone_listing_root.trim().is_empty() {
                            "(phone root)"
                        } else {
                            self.phone_listing_root.trim()
                        };
                        let relative = if listing.relative.as_os_str().is_empty() {
                            "(root)".to_owned()
                        } else {
                            listing.relative.display().to_string()
                        };
                        ui.label(
                            RichText::new(format!("Location: {root} / {relative}"))
                                .color(p.muted),
                        );
                        if listing.truncated {
                            ui.colored_label(
                                p.warning,
                                "Showing the first 500 entries only; open a subfolder to narrow the listing.",
                            );
                        }
                        if listing.entries.is_empty() {
                            ui.label(RichText::new("This folder is empty.").color(p.muted));
                        } else {
                            egui::ScrollArea::vertical()
                                .id_salt("phone_listing_scroll")
                                .max_height(380.0)
                                .show(ui, |ui| {
                                    egui::Grid::new("phone_listing_grid")
                                        .num_columns(4)
                                        .striped(true)
                                        .spacing([14.0, 5.0])
                                        .show(ui, |ui| {
                                            for label in ["Name", "Type", "Size", "Actions"] {
                                                ui.label(RichText::new(label).strong().color(p.muted));
                                            }
                                            ui.end_row();
                                            for entry in &listing.entries {
                                                ui.label(RichText::new(&entry.name).strong());
                                                ui.label(if entry.is_dir { "Folder" } else { "File" });
                                                if entry.is_dir {
                                                    ui.label("-");
                                                } else {
                                                    ui.label(format_size(entry.size));
                                                }
                                                ui.horizontal(|ui| {
                                                    if entry.is_dir {
                                                        if ui.small_button("Open").clicked() {
                                                            open_dir =
                                                                Some(entry.relative.clone());
                                                        }
                                                    } else {
                                                        if ui.small_button("Select").clicked() {
                                                            select_file =
                                                                Some(entry.relative.clone());
                                                        }
                                                        if ui
                                                            .add(
                                                                danger_button("Delete...", p)
                                                                    .small(),
                                                            )
                                                            .clicked()
                                                        {
                                                            delete_file =
                                                                Some(entry.relative.clone());
                                                        }
                                                    }
                                                });
                                                ui.end_row();
                                            }
                                        });
                                });
                        }
                    } else if !self.phone_browse_pending && self.phone_listing_error.is_none() {
                        ui.label(
                            RichText::new("No folder listing loaded yet. Enter the phone mount path above and click Browse phone.")
                                .color(p.muted),
                        );
                    }

                    if let Some(relative) = open_dir {
                        self.phone_remote_dir = relative.to_string_lossy().into_owned();
                        self.refresh_phone_browse();
                    }
                    if let Some(relative) = select_file {
                        self.phone_download_relative = relative.to_string_lossy().into_owned();
                        self.set_info(format!("Selected phone file: {}", relative.display()));
                    }
                    if let Some(relative) = delete_file {
                        let root_text = self.phone_listing_root.trim().to_owned();
                        if root_text.is_empty() {
                            self.set_error("Browse the phone mount before deleting a file");
                        } else {
                            self.confirm = Some(ConfirmAction::PhoneDelete {
                                phone_root: PathBuf::from(root_text),
                                relative,
                            });
                        }
                    }
                });
                ui.add_space(12.0);

                card(ui, p, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        section_title(ui, p, "Phone tasks");
                        let has_finished = self.phone_tasks.iter().any(|task| {
                            matches!(
                                task.state,
                                PhoneTaskState::Finished(_) | PhoneTaskState::Failed(_)
                            )
                        });
                        if ui
                            .add_enabled(has_finished, secondary_button("Clear finished", p))
                            .clicked()
                        {
                            self.phone_tasks.retain(|task| {
                                !matches!(
                                    task.state,
                                    PhoneTaskState::Finished(_) | PhoneTaskState::Failed(_)
                                )
                            });
                        }
                        ui.label(
                            RichText::new("Tasks run one at a time on a background worker.")
                                .color(p.muted),
                        );
                    });
                    if self.phone_tasks.is_empty() {
                        ui.label(RichText::new("No phone tasks yet.").color(p.muted));
                    } else {
                        for task in &self.phone_tasks {
                            ui.horizontal_wrapped(|ui| {
                                ui.label(RichText::new(&task.label).strong().color(p.text));
                                match &task.state {
                                    PhoneTaskState::Queued => {
                                        badge(ui, p, "QUEUED", p.muted);
                                    }
                                    PhoneTaskState::Running { done, total } => {
                                        ui.spinner();
                                        if let Some(total) = total.filter(|value| *value > 0) {
                                            let fraction =
                                                (*done as f32 / total as f32).clamp(0.0, 1.0);
                                            ui.add(
                                                egui::ProgressBar::new(fraction)
                                                    .desired_width(160.0)
                                                    .show_percentage(),
                                            );
                                            ui.label(
                                                RichText::new(format!(
                                                    "{} / {}",
                                                    format_size(*done),
                                                    format_size(total)
                                                ))
                                                .color(p.muted),
                                            );
                                        } else {
                                            ui.label(
                                                RichText::new(format!(
                                                    "{} processed",
                                                    format_size(*done)
                                                ))
                                                .color(p.muted),
                                            );
                                        }
                                    }
                                    PhoneTaskState::Finished(summary) => {
                                        badge(ui, p, "DONE", p.success);
                                        ui.label(RichText::new(summary).color(p.success));
                                    }
                                    PhoneTaskState::Failed(message) => {
                                        badge(ui, p, "FAILED", p.danger);
                                        ui.label(RichText::new(message).color(p.danger));
                                    }
                                }
                            });
                        }
                    }
                });
            });
    }

    fn gaming_tab(&mut self, ui: &mut egui::Ui) {
        let p = self.palette();
        let status = self.status.clone();
        egui::ScrollArea::vertical()
            .id_salt("gaming_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                card(ui, p, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        section_title(ui, p, "Frame Generation Lab (experimental, PC-local)");
                        let (state_label, state_color) = if self.frame_lab.is_running() {
                            ("RUNNING", p.accent)
                        } else {
                            ("IDLE", p.muted)
                        };
                        badge(ui, p, state_label, state_color);
                    });
                    ui.add_space(4.0);
                    self.frame_lab.ui(ui);
                });
                ui.add_space(12.0);
                let mut fps_action = FpsMonitorAction::None;
                card(ui, p, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        section_title(ui, p, "Game FPS Monitor (ETW present cadence)");
                        let (state_label, state_color) = self.fps_monitor.state_badge(p);
                        badge(ui, p, state_label, state_color);
                    });
                    ui.add_space(4.0);
                    fps_action = self.fps_monitor.ui(ui, p, self.connected, self.in_flight);
                });
                match fps_action {
                    FpsMonitorAction::Start => self.start_fps_monitor(),
                    FpsMonitorAction::Stop => self.stop_fps_monitor(),
                    FpsMonitorAction::None => {}
                }
                ui.add_space(12.0);
                let Some(status) = status.as_ref() else {
                    card(ui, p, |ui| {
                        ui.label(
                            RichText::new(
                                "Connect to the service to inspect the FPS monitor, Game Optimizer latency presets, the driver bridge, and the game-library checklist. The frame lab above works without a service connection.",
                            )
                            .color(p.muted),
                        );
                    });
                    return;
                };
                card(ui, p, |ui| {
                    ui.horizontal(|ui| {
                        section_title(ui, p, "Gaming Mode latency preset");
                        badge(
                            ui,
                            p,
                            if status.gaming_mode { "ENABLED" } else { "DISABLED" },
                            if status.gaming_mode {
                                p.accent
                            } else {
                                p.muted
                            },
                        );
                    });
                    ui.label(
                        RichText::new("Gaming Mode is a small, honest latency preset. When enabled, the service's driver bridge thread requests a 1 ms idle sleep instead of the normal 5 ms sleep, but only while a phone is connected and the driver bridge is running.")
                            .color(p.text),
                    );
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new("No busy CPU core: this is still a cooperative sleep, so the thread yields between polls. Shorter sleeps can slightly improve wake-up responsiveness, but actual granularity depends on Windows timer resolution. It is persisted in the service config.json.")
                            .color(p.muted),
                    );
                    ui.add_space(6.0);
                    let toggle_enabled = self.connected && self.in_flight == 0;
                    if ui
                        .add_enabled(
                            toggle_enabled,
                            if status.gaming_mode {
                                secondary_button("Turn Gaming Mode off", p)
                            } else {
                                primary_button("Turn Gaming Mode on", p)
                            },
                        )
                        .clicked()
                    {
                        self.toggle_gaming_mode(!status.gaming_mode);
                    }
                    if !self.connected {
                        ui.label(RichText::new("Connect to the service to change this setting.").color(p.warning));
                    }
                });
                ui.add_space(12.0);

                card(ui, p, |ui| {
                    section_title(ui, p, "What Gaming Mode does and does not do");
                    bullet(ui, p, p.success, "Does: requests a 1 ms sleep on idle bridge polls (instead of 5 ms) for potentially lower wake-up latency when connected; it does not busy-spin a CPU core.");
                    bullet(ui, p, p.success, "Does: persists across service restarts and is reported in diagnostics.");
                    bullet(ui, p, p.warning, "Does not: add bandwidth, network parallelism, encryption, or a larger driver queue.");
                    bullet(ui, p, p.warning, "Does not: alter GPU/CPU/network priorities, bypass Windows caching/flush rules, or defeat anti-cheat/DRM.");
                    bullet(ui, p, p.warning, "Does not: guarantee higher FPS, lower ping, or stability on a Wi-Fi/USB-tethered remote disk.");
                    bullet(ui, p, p.warning, "Does not: start the FPS monitor, keep an ETW session running, or keep a CPU core spinning.");
                });
                ui.add_space(12.0);

                card(ui, p, |ui| {
                    section_title(ui, p, "Driver bridge status");
                    if !status.driver_bridge_configured {
                        ui.label(
                            RichText::new("The bridge is not configured for this service instance. The kernel driver package must be built with a real WDK and installed on a disposable test VM; enable the bridge with the driver-bridge service option or installer flag.")
                                .color(p.warning),
                        );
                        ui.add_space(4.0);
                    } else if !status.driver_bridge_active {
                        ui.label(
                            RichText::new("The bridge is configured but is not currently attached to a driver device. It retries periodically; see the last error and service logs.")
                                .color(p.warning),
                        );
                        ui.add_space(4.0);
                    }
                    driver_bridge_grid(ui, p, "gaming_bridge_grid", &status.driver_bridge, status.driver_bridge_configured);
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new("Driver package status: SOURCE WRITTEN; REAL WDK BUILD, SIGNING, INSTALL, AND VM TESTS ARE UNVERIFIED. The 64-slot driver queue state machine has only passed a host-side stub harness.")
                            .color(p.muted),
                    );
                });
                ui.add_space(12.0);

                card(ui, p, |ui| {
                    ui.horizontal(|ui| {
                        section_title(ui, p, "Install and play games — honest checklist");
                        if ui
                            .add(secondary_button("Copy checklist", p))
                            .on_hover_text("Copy this checklist to the clipboard")
                            .clicked()
                        {
                            ui.ctx().copy_text(GAMING_CHECKLIST.to_owned());
                            self.set_info("Gaming checklist copied to clipboard");
                        }
                    });
                    step(ui, p, "1", "Connect the phone and confirm an ACTIVE session on the Dashboard. The service reconfigures the virtual disk geometry when the session changes.");
                    step(ui, p, "2", "Build and install HyperDriveVmd only in a disposable Windows test VM until a signed, VM-tested package exists. In Disk Management, initialize the virtual disk (GPT), create an NTFS volume, and assign a drive letter.");
                    step(ui, p, "3", "In Steam, Epic, or Xbox, add a library folder on that drive and install the game there. Windows performs the writes; the service forwards them to the phone through the bridge.");
                    step(ui, p, "4", "Keep HyperDrive Mobile running with its foreground notification, keep the phone charging, and prefer 5 GHz Wi-Fi or USB tethering over congested 2.4 GHz links.");
                    step(ui, p, "5", "Benchmark first. A tethered remote block store is slower than local NVMe; expect longer loads and possible stutter. Kernel anti-cheat or DRM may reject virtual/remote disks — no bypass is offered or promised.");
                    step(ui, p, "6", "Do not interrupt writes or disconnect the phone during updates/installs. Link loss surfaces as I/O errors to Windows; keep backups of important game saves.");
                    step(ui, p, "7", "For FPS readings, press Start FPS monitor above and read the per-process ETW present-call cadence. It measures DXGI/D3D9 Present calls, not GPU frame time or display scanout.");
                });
            });
    }

    fn iscsi_tab(&mut self, ui: &mut egui::Ui) {
        let p = self.palette();
        let Some(status) = self.status.clone() else {
            card(ui, p, |ui| {
                ui.label(
                    RichText::new(
                        "Connect to the service to inspect or toggle the loopback iSCSI target.",
                    )
                    .color(p.muted),
                );
            });
            return;
        };
        let iscsi = status.iscsi.clone();
        egui::ScrollArea::vertical()
            .id_salt("iscsi_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                card(ui, p, |ui| {
                    ui.horizontal(|ui| {
                        section_title(ui, p, "Loopback iSCSI target");
                        let (label, color) = if iscsi.running {
                            ("LISTENING", p.success)
                        } else if iscsi.enabled {
                            ("NOT RUNNING", p.warning)
                        } else {
                            ("DISABLED", p.muted)
                        };
                        badge(ui, p, label, color);
                    });
                    ui.label(
                        RichText::new("Exports the paired phone's HDP block device as a standard iSCSI SCSI disk on loopback, so Windows' built-in iSCSI Initiator can attach it as a normal disk without installing an unsigned kernel driver or test-signing. iSCSI traffic stays on 127.0.0.1; the service still talks to the phone over its pinned TLS HDP connection.")
                            .color(p.text),
                    );
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new("Scope: one loopback connection/session, optional CRC32C digests, sequential SCSI command execution, and R2T writes. No multipath, iSER, persistent reservations, or iSCSI boot.")
                            .color(p.muted),
                    );
                    if let Some(error) = &iscsi.error {
                        ui.add_space(4.0);
                        ui.colored_label(p.danger, format!("Last iSCSI error: {error}"));
                    }
                    ui.add_space(6.0);
                    let toggle_enabled = self.connected && self.in_flight == 0;
                    if ui
                        .add_enabled(
                            toggle_enabled,
                            if iscsi.enabled || iscsi.running {
                                secondary_button("Turn iSCSI target off", p)
                            } else {
                                primary_button("Turn iSCSI target on", p)
                            },
                        )
                        .clicked()
                    {
                        self.toggle_iscsi(!(iscsi.enabled || iscsi.running));
                    }
                    if !self.connected {
                        ui.label(
                            RichText::new("Connect to the service to change this setting.")
                                .color(p.warning),
                        );
                    }
                    if iscsi.running && status.connection.is_none() {
                        ui.label(
                            RichText::new("No phone is connected. Windows can log in to the target, but SCSI commands report NOT READY until a phone connects.")
                                .color(p.warning),
                        );
                    }
                });
                ui.add_space(12.0);

                card(ui, p, |ui| {
                    section_title(ui, p, "Target");
                    egui::Grid::new("iscsi_target_grid")
                        .num_columns(2)
                        .striped(true)
                        .spacing([16.0, 6.0])
                        .show(ui, |ui| {
                            kv(ui, p, "Enabled", iscsi.enabled.to_string());
                            kv(ui, p, "Listening", iscsi.running.to_string());
                            kv(ui, p, "Configured address", &iscsi.bind_addr);
                            kv(
                                ui,
                                p,
                                "Listen address",
                                iscsi.listen_addr.as_deref().unwrap_or("-"),
                            );
                            kv(ui, p, "Target IQN", &iscsi.target_name);
                            kv(ui, p, "Exported read-only", iscsi.read_only.to_string());
                        });
                });
                ui.add_space(12.0);

                card(ui, p, |ui| {
                    section_title(ui, p, "Target metrics");
                    let m = &iscsi.metrics;
                    egui::Grid::new("iscsi_metrics_grid")
                        .num_columns(2)
                        .striped(true)
                        .spacing([16.0, 6.0])
                        .show(ui, |ui| {
                            kv(
                                ui,
                                p,
                                "Connections / sessions",
                                format!(
                                    "{} / {} ({} normal, {} discovery)",
                                    m.active_connections,
                                    m.active_sessions,
                                    m.normal_sessions,
                                    m.discovery_sessions
                                ),
                            );
                            kv(
                                ui,
                                p,
                                "Commands",
                                format!("{} total, {} SCSI", m.commands_total, m.scsi_commands),
                            );
                            kv(
                                ui,
                                p,
                                "Reads",
                                format!("{} ({})", m.reads, format_size(m.bytes_read)),
                            );
                            kv(
                                ui,
                                p,
                                "Writes",
                                format!("{} ({})", m.writes, format_size(m.bytes_written)),
                            );
                            kv(ui, p, "Flushes / unmaps", format!("{} / {}", m.flushes, m.unmaps));
                            kv(ui, p, "Logins / logouts", format!("{} / {}", m.logins, m.logouts));
                            kv(
                                ui,
                                p,
                                "Rejected logins / protocol errors",
                                format!("{} / {}", m.rejected_logins, m.protocol_errors),
                            );
                        });
                    if let Some(error) = &m.last_error {
                        ui.add_space(4.0);
                        ui.colored_label(
                            p.danger,
                            format!(
                                "Last target error: {error} (at {})",
                                opt_timestamp(m.last_error_unix_ms)
                            ),
                        );
                    }
                });
                ui.add_space(12.0);

                card(ui, p, |ui| {
                    ui.horizontal(|ui| {
                        section_title(ui, p, "Attach in Windows (elevated)");
                        if ui
                            .add(secondary_button("Copy commands", p))
                            .on_hover_text("Copy the elevated iSCSI Initiator commands")
                            .clicked()
                        {
                            ui.ctx().copy_text(iscsi_setup_commands(&iscsi));
                            self.set_info("iSCSI setup commands copied to clipboard");
                        }
                    });
                    step(ui, p, "1", "Make sure the target is LISTENING and a phone session is ACTIVE on the Dashboard.");
                    step(ui, p, "2", "Open an elevated Command Prompt and add the loopback portal and target, then log in (commands below).");
                    step(ui, p, "3", "Open Disk Management (diskmgmt.msc). Bring the new disk online, initialize it as GPT, create an NTFS volume, and assign a drive letter.");
                    step(ui, p, "4", "Use the drive normally. Keep HyperDrive Mobile running; if the phone disconnects, Windows I/O fails with NOT READY until the phone reconnects.");
                    step(ui, p, "5", "To detach, log out of the target with iscsicli or Disk Management before turning the iSCSI target off.");
                    ui.add_space(6.0);
                    let commands = iscsi_setup_commands(&iscsi);
                    egui::Frame::new()
                        .fill(p.input)
                        .stroke(Stroke::new(1.0, p.card_border))
                        .corner_radius(CornerRadius::same(8))
                        .inner_margin(10)
                        .show(ui, |ui| {
                            ui.monospace(RichText::new(commands).color(p.text));
                        });
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new("Verification status: the iSCSI target crate, the service backend, and the control API pass local loopback tests. Logging in from the real Windows iSCSI Initiator and formatting NTFS has NOT been verified by this build environment — treat that end-to-end step as experimental until you confirm it on your PC.")
                            .color(p.warning),
                    );
                });
            });
    }

    fn logs_tab(&mut self, ui: &mut egui::Ui) {
        let p = self.palette();
        egui::ScrollArea::vertical()
            .id_salt("logs_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new("Entries").color(p.muted));
                    ui.add(
                        egui::TextEdit::singleline(&mut self.log_limit)
                            .desired_width(64.0)
                            .text_color(p.text)
                            .background_color(p.input),
                    );
                    ui.label(RichText::new("1..=1000").color(p.muted));
                    if ui.add(primary_button("Refresh logs", p)).clicked() {
                        self.refresh_logs();
                    }
                    if ui.add(secondary_button("Copy visible logs", p)).clicked() {
                        ui.ctx().copy_text(format_logs_for_clipboard(&self.logs));
                        self.set_info("Visible log entries copied to clipboard");
                    }
                    ui.label(
                        RichText::new(format!("{} entries loaded", self.logs.len())).color(p.muted),
                    );
                });
                ui.add_space(8.0);
                card(ui, p, |ui| {
                    if self.logs.is_empty() {
                        ui.label(RichText::new("No log entries loaded.").color(p.muted));
                        return;
                    }
                    egui::Grid::new("logs_grid")
                        .num_columns(4)
                        .striped(true)
                        .spacing([12.0, 5.0])
                        .show(ui, |ui| {
                            for label in ["Seq", "Timestamp (UTC)", "Level", "Message"] {
                                ui.label(RichText::new(label).strong().color(p.muted));
                            }
                            ui.end_row();
                            for entry in &self.logs {
                                ui.monospace(entry.seq.to_string());
                                ui.monospace(format_unix_ms(entry.timestamp_ms));
                                let color = match entry.level.as_str() {
                                    "error" => p.danger,
                                    "warn" => p.warning,
                                    _ => p.accent,
                                };
                                ui.colored_label(color, RichText::new(&entry.level).strong());
                                ui.label(&entry.message);
                                ui.end_row();
                            }
                        });
                });
            });
    }

    fn show_confirm_modal(&mut self, ctx: &egui::Context) {
        let Some(action) = self.confirm.clone() else {
            return;
        };
        let p = self.palette();
        let mut decision: Option<bool> = None;
        let modal = egui::Modal::new(egui::Id::unique("confirm_modal")).show(ctx, |ui| {
            ui.set_max_width(480.0);
            ui.label(
                RichText::new(action.title())
                    .size(19.0)
                    .strong()
                    .color(p.text),
            );
            ui.add_space(8.0);
            ui.label(RichText::new(action.message()).color(p.text));
            ui.add_space(14.0);
            ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                if ui.add(danger_button(action.confirm_label(), p)).clicked() {
                    decision = Some(true);
                }
                if ui.add(secondary_button("Cancel", p)).clicked() {
                    decision = Some(false);
                }
            });
        });
        if modal.should_close() && decision.is_none() {
            decision = Some(false);
        }
        match decision {
            Some(true) => {
                self.confirm = None;
                match action {
                    ConfirmAction::ForgetServer { server_id, .. } => {
                        self.set_info("Forgetting paired phone...");
                        self.send(
                            ResponseKind::ForgetPaired,
                            ControlCommand::ForgetPaired { server_id },
                        );
                    }
                    ConfirmAction::RemoteUnmap { lba, block_count } => {
                        self.set_info(format!("Unmapping LBA {lba} x {block_count} block(s)..."));
                        self.send(
                            ResponseKind::RemoteUnmap,
                            ControlCommand::RemoteUnmap { lba, block_count },
                        );
                    }
                    ConfirmAction::VaultTrim { lba, block_count } => {
                        self.set_info(format!(
                            "Trimming vault LBA {lba} x {block_count} block(s)..."
                        ));
                        self.send(
                            ResponseKind::VaultTrim,
                            ControlCommand::VaultTrim { lba, block_count },
                        );
                    }
                    ConfirmAction::PhoneDelete {
                        phone_root,
                        relative,
                    } => {
                        self.set_info(format!("Deleting {} from the phone...", relative.display()));
                        let _ = self.submit_phone_task(PhoneTaskRequest::DeleteFile {
                            phone_root,
                            relative_file: relative,
                        });
                    }
                }
            }
            Some(false) => self.confirm = None,
            None => {}
        }
    }
}

impl Drop for HyperDriveApp {
    fn drop(&mut self) {
        if self.commands_tx.is_some() && (self.connected || self.fps_monitor.should_stop()) {
            self.shutdown_worker(Some(ControlCommand::StopFpsMonitor));
        }
        self.token_override.zeroize();
        self.pairing_offer.zeroize();
        self.vault_password.zeroize();
        self.vault_unlock_password.zeroize();
    }
}

impl eframe::App for HyperDriveApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.poll_events();
        self.poll_phone_events();
        if self.tab != Tab::Gaming {
            self.frame_lab.stop();
        }

        if self.connected && self.in_flight == 0 && self.tab == Tab::Gaming {
            let now = Instant::now();
            let poll = if self.fps_monitor.status().is_none() {
                self.fps_monitor.initial_poll_due(now)
            } else {
                self.fps_monitor.poll_due(now)
            };
            if poll {
                self.fps_monitor.mark_polled(now);
                self.send(
                    ResponseKind::FpsMonitorStatus,
                    ControlCommand::FpsMonitorStatus,
                );
            }
        }

        if self.connected
            && self.auto_refresh
            && self.in_flight == 0
            && self.last_refresh.elapsed() >= AUTO_REFRESH_INTERVAL
        {
            self.last_refresh = Instant::now();
            self.refresh_status();
            if self.tab == Tab::Logs {
                self.refresh_logs();
            }
        }

        let p = self.palette();
        let ctx = ui.ctx().clone();
        egui::Panel::top("hyperdrive_top")
            .frame(
                egui::Frame::new()
                    .fill(p.panel)
                    .inner_margin(egui::Margin::symmetric(16, 10)),
            )
            .show(ui, |ui| {
                self.connection_bar(ui);
            });
        egui::Panel::left("hyperdrive_nav")
            .resizable(false)
            .exact_size(198.0)
            .frame(
                egui::Frame::new()
                    .fill(p.panel)
                    .inner_margin(egui::Margin::symmetric(12, 12)),
            )
            .show(ui, |ui| {
                self.nav_panel(ui);
            });
        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(p.bg)
                    .inner_margin(egui::Margin::symmetric(22, 16)),
            )
            .show(ui, |ui| {
                self.page_header(ui);
                self.notice_bar(ui);
                match self.tab {
                    Tab::Dashboard => self.status_tab(ui),
                    Tab::Pair => self.pair_tab(ui),
                    Tab::Remote => self.remote_tab(ui),
                    Tab::Vault => self.vault_tab(ui),
                    Tab::PhoneResources => self.phone_tab(ui),
                    Tab::Gaming => self.gaming_tab(ui),
                    Tab::Iscsi => self.iscsi_tab(ui),
                    Tab::Logs => self.logs_tab(ui),
                }
            });
        self.show_confirm_modal(&ctx);

        // No unconditional UI repaint loop: wake only when the next
        // auto-refresh or FPS status poll is actually due. The frame lab
        // schedules its own repaint while running, and worker events request
        // a repaint when responses arrive.
        let mut wake: Option<Duration> = None;
        if self.connected && self.in_flight == 0 {
            let now = Instant::now();
            if self.auto_refresh {
                let remaining = AUTO_REFRESH_INTERVAL.saturating_sub(self.last_refresh.elapsed());
                wake = Some(wake.map_or(remaining, |current: Duration| current.min(remaining)));
            }
            if self.tab == Tab::Gaming {
                if let Some(delay) = self.fps_monitor.next_wake(now) {
                    wake = Some(wake.map_or(delay, |current: Duration| current.min(delay)));
                }
            }
        }
        if let Some(delay) = wake {
            ctx.request_repaint_after(delay);
        }
    }
}

fn spawn_connection(
    addr: String,
    token: String,
    events: Sender<WorkerEvent>,
    commands: Receiver<WorkerCommand>,
    ctx: egui::Context,
) -> Result<(), String> {
    thread::Builder::new()
        .name("hyperdrive-control-worker".to_owned())
        .spawn(move || {
            let mut token = token;
            let connect_result = ControlClient::connect(&addr, &token);
            token.zeroize();
            let mut client = match connect_result {
                Ok(client) => client,
                Err(error) => {
                    let _ = events.send(WorkerEvent::ConnectFailed {
                        addr,
                        message: error.to_string(),
                    });
                    ctx.request_repaint();
                    return;
                }
            };
            let ping = match client.ping() {
                Ok(ping) => ping,
                Err(error) => {
                    let _ = events.send(WorkerEvent::ConnectFailed {
                        addr,
                        message: error.to_string(),
                    });
                    ctx.request_repaint();
                    return;
                }
            };
            let _ = events.send(WorkerEvent::Connected { addr, ping });
            ctx.request_repaint();
            loop {
                match commands.recv() {
                    Ok(WorkerCommand::Call { kind, command }) => match client.call_value(command) {
                        Ok(value) => {
                            let _ = events.send(WorkerEvent::Response {
                                kind,
                                result: Ok(value),
                            });
                        }
                        Err(ControlClientError::Remote(api)) => {
                            let _ = events.send(WorkerEvent::Response {
                                kind,
                                result: Err(api),
                            });
                        }
                        Err(other) => {
                            let _ = events.send(WorkerEvent::Disconnected {
                                message: other.to_string(),
                            });
                            ctx.request_repaint();
                            return;
                        }
                    },
                    Ok(WorkerCommand::Shutdown {
                        final_command,
                        done,
                    }) => {
                        if let Some(command) = final_command {
                            let _ = client.call_value(command);
                        }
                        if let Some(done) = done {
                            let _ = done.send(());
                        }
                        return;
                    }
                    Err(_) => return,
                }
                ctx.request_repaint();
            }
        })
        .map(|_handle| ())
        .map_err(|error| format!("Could not start the control worker thread: {error}"))
}

fn parse_value<T: DeserializeOwned>(value: Value) -> Result<T, String> {
    serde_json::from_value(value).map_err(|error| format!("Unexpected response payload: {error}"))
}

fn parse_remote_io(
    lba_text: &str,
    blocks_text: &str,
    conn: &ConnectionSummary,
) -> Result<(u64, u32), String> {
    if conn.block_size == 0 {
        return Err("Session did not advertise a usable block size".to_owned());
    }
    if conn.max_request_blocks == 0 {
        return Err("Session did not advertise a usable request limit".to_owned());
    }
    let lba = lba_text
        .trim()
        .parse::<u64>()
        .map_err(|_| "LBA must be a nonnegative integer".to_owned())?;
    let block_count = blocks_text
        .trim()
        .parse::<u32>()
        .map_err(|_| "Block count must be a positive integer".to_owned())?;
    if block_count == 0 || block_count > conn.max_request_blocks {
        return Err(format!(
            "Block count must be in 1..={} for this session",
            conn.max_request_blocks
        ));
    }
    let end = lba
        .checked_add(u64::from(block_count))
        .ok_or_else(|| "LBA range overflows".to_owned())?;
    if end > conn.total_blocks {
        return Err(format!(
            "Range ends at block {end}, past the session capacity of {} blocks",
            conn.total_blocks
        ));
    }
    let bytes = u64::from(block_count)
        .checked_mul(u64::from(conn.block_size))
        .ok_or_else(|| "Request size overflows".to_owned())?;
    if bytes > MAX_REMOTE_IO_BYTES {
        return Err(format!(
            "Request would be {} bytes; the desktop limits one request to {} MiB",
            bytes,
            MAX_REMOTE_IO_BYTES / (1024 * 1024)
        ));
    }
    Ok((lba, block_count))
}

fn parse_vault_io(
    lba_text: &str,
    blocks_text: &str,
    capacity_blocks: Option<u64>,
) -> Result<(u64, u32), String> {
    let lba = lba_text
        .trim()
        .parse::<u64>()
        .map_err(|_| "LBA must be a nonnegative integer".to_owned())?;
    let block_count = blocks_text
        .trim()
        .parse::<u32>()
        .map_err(|_| "Block count must be a positive integer".to_owned())?;
    if block_count == 0 || block_count > MAX_VAULT_IO_BLOCKS {
        return Err(format!("Block count must be in 1..={MAX_VAULT_IO_BLOCKS}"));
    }
    let end = lba
        .checked_add(u64::from(block_count))
        .ok_or_else(|| "LBA range overflows".to_owned())?;
    if let Some(capacity) = capacity_blocks {
        if end > capacity {
            return Err(format!(
                "Range ends at block {end}, past the vault capacity of {capacity} blocks"
            ));
        }
    }
    Ok((lba, block_count))
}

fn parse_capacity_mib(text: &str) -> Result<u64, String> {
    let mib = text
        .trim()
        .parse::<u64>()
        .map_err(|_| "Capacity must be a positive whole number of MiB".to_owned())?;
    if mib == 0 || mib > MAX_VAULT_MIB {
        return Err(format!("Capacity must be in 1..={MAX_VAULT_MIB} MiB"));
    }
    mib.checked_mul(1024 * 1024)
        .ok_or_else(|| "Capacity is too large".to_owned())
}

fn pattern_data_with_block_size(
    pattern: &str,
    block_count: u32,
    block_size: usize,
) -> Result<Vec<u8>, String> {
    let pattern_bytes = pattern.as_bytes();
    if pattern_bytes.is_empty() {
        return Err("Write pattern is empty".to_owned());
    }
    if !(512..=1024 * 1024).contains(&block_size) {
        return Err("Block size is outside the supported 512 B..1 MiB range".to_owned());
    }
    let total = usize::try_from(block_count)
        .ok()
        .and_then(|count| count.checked_mul(block_size))
        .ok_or_else(|| "Request is too large".to_owned())?;
    if total > 16 * 1024 * 1024 {
        return Err("Request exceeds the 16 MiB desktop limit".to_owned());
    }
    let mut data = Vec::with_capacity(total);
    while data.len() < total {
        let remaining = total - data.len();
        let take = remaining.min(pattern_bytes.len());
        data.extend_from_slice(&pattern_bytes[..take]);
    }
    Ok(data)
}

fn short_id(server_id: &str) -> String {
    if server_id.len() > 16 {
        format!("{}...", &server_id[..16])
    } else {
        server_id.to_owned()
    }
}

fn truncate(text: &str, max_chars: usize) -> String {
    if text.chars().count() > max_chars {
        let prefix: String = text.chars().take(max_chars.saturating_sub(1)).collect();
        format!("{prefix}…")
    } else {
        text.to_owned()
    }
}

/// Resolves the destination for a local-file upload. A non-empty destination
/// field is used as the full relative path on the phone; otherwise the local
/// file name is placed in the current phone browser folder.
fn phone_destination(
    remote_dir: &str,
    dest_field: &str,
    local_file: &str,
) -> Result<PathBuf, String> {
    let local = local_file.trim();
    if local.is_empty() {
        return Err("Choose a local file path first".to_owned());
    }
    let trimmed_local = local.trim_end_matches(['/', '\\']);
    let file_name = trimmed_local
        .rsplit(['/', '\\'])
        .next()
        .filter(|name| !name.is_empty())
        .ok_or_else(|| "Local file path has no file name".to_owned())?;
    let dest_text = dest_field.trim();
    if !dest_text.is_empty() {
        return validate_relative(Path::new(dest_text));
    }
    let base_text = remote_dir.trim();
    if base_text.is_empty() {
        return validate_relative(Path::new(file_name));
    }
    let base = validate_relative(Path::new(base_text))?;
    Ok(base.join(file_name))
}

fn format_size(bytes: u64) -> String {
    const KIB: f64 = 1024.0;
    const MIB: f64 = KIB * 1024.0;
    const GIB: f64 = MIB * 1024.0;
    let value = bytes as f64;
    if value >= GIB {
        format!("{:.2} GiB", value / GIB)
    } else if value >= MIB {
        format!("{:.1} MiB", value / MIB)
    } else if value >= KIB {
        format!("{:.1} KiB", value / KIB)
    } else {
        format!("{bytes} B")
    }
}

fn format_unix_ms(ms: u64) -> String {
    let total_seconds = ms / 1000;
    let millis = ms % 1000;
    let days = i64::try_from(total_seconds / 86_400).unwrap_or(i64::MAX);
    let seconds_of_day = total_seconds % 86_400;
    let (year, month, day) = civil_from_days(days);
    let hour = seconds_of_day / 3600;
    let minute = (seconds_of_day % 3600) / 60;
    let second = seconds_of_day % 60;
    format!("{year:04}-{month:02}-{day:02} {hour:02}:{minute:02}:{second:02}.{millis:03} UTC")
}

fn civil_from_days(days_since_epoch: i64) -> (i64, u32, u32) {
    let z = days_since_epoch + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = (if mp < 10 { mp + 3 } else { mp - 9 }) as u32;
    let year = if month <= 2 { year + 1 } else { year };
    (year, month, day)
}

fn opt_timestamp(ms: Option<u64>) -> String {
    ms.map_or_else(|| "never".to_owned(), format_unix_ms)
}

fn iscsi_setup_commands(status: &IscsiStatus) -> String {
    let endpoint = status.listen_addr.as_deref().unwrap_or(&status.bind_addr);
    let (host, port) = split_endpoint(endpoint);
    format!(
        "REM Run these in an elevated Command Prompt on this PC.\n\
         iscsicli QAddTargetPortal {host} {port}\n\
         iscsicli QAddTarget {target}\n\
         iscsicli QLoginTarget {target}\n\
         REM Then open Disk Management (diskmgmt.msc), initialize the disk as GPT,\n\
         REM create an NTFS volume, and assign a drive letter.\n",
        target = status.target_name
    )
}

fn split_endpoint(endpoint: &str) -> (String, String) {
    match endpoint.rsplit_once(':') {
        Some((host, port)) => (
            host.trim_matches(|c| c == '[' || c == ']').to_owned(),
            port.to_owned(),
        ),
        None => (endpoint.to_owned(), "3260".to_owned()),
    }
}

fn build_diagnostics(status: &StatusReport) -> String {
    let mut out = String::new();
    out.push_str("HyperDrive X diagnostics\n");
    out.push_str(&format!("service_version={}\n", status.service_version));
    out.push_str(&format!("control_abi={}\n", status.abi_version));
    out.push_str(&format!("data_dir={}\n", status.data_dir));
    out.push_str(&format!("control_addr={}\n", status.control_addr));
    out.push_str(&format!(
        "identity_fingerprint={}\nidentity_device_id={}\n",
        status.identity_fingerprint, status.identity_device_id
    ));
    out.push_str(&format!(
        "gaming_mode={} driver_bridge_configured={} driver_bridge_active={}\n",
        status.gaming_mode, status.driver_bridge_configured, status.driver_bridge_active
    ));
    let bridge: &DriverBridgeStatus = &status.driver_bridge;
    out.push_str(&format!(
        "bridge.driver_version={} bridge.abi_version={} bridge.max_inflight={} bridge.queue_depth={} bridge.in_flight={} bridge.completed={} bridge.failed={}\n",
        bridge.driver_version.as_deref().unwrap_or("-"),
        bridge.abi_version.map_or_else(|| "-".to_owned(), |value| value.to_string()),
        bridge.max_inflight,
        bridge.queue_depth,
        bridge.in_flight,
        bridge.completed_requests,
        bridge.failed_requests
    ));
    if let Some(error) = &bridge.last_error {
        out.push_str(&format!(
            "bridge.last_error={} (at {})\n",
            error,
            opt_timestamp(bridge.last_error_unix_ms)
        ));
    }
    if let Some(conn) = &status.connection {
        out.push_str(&format!(
            "connection.server={} endpoint={} session={} state={} block_size={} total_blocks={} allocated_blocks={} max_request_blocks={} max_inflight={} read_only={} trim_allowed={}\n",
            conn.server_name,
            conn.endpoint,
            conn.session_id,
            conn.session_state,
            conn.block_size,
            conn.total_blocks,
            conn.allocated_blocks,
            conn.max_request_blocks,
            conn.max_inflight,
            conn.read_only,
            conn.trim_allowed
        ));
    } else {
        out.push_str("connection=none\n");
    }
    let iscsi = &status.iscsi;
    out.push_str(&format!(
        "iscsi.enabled={} iscsi.running={} iscsi.bind_addr={} iscsi.listen_addr={} iscsi.target_name={} iscsi.read_only={}\n",
        iscsi.enabled,
        iscsi.running,
        iscsi.bind_addr,
        iscsi.listen_addr.as_deref().unwrap_or("-"),
        iscsi.target_name,
        iscsi.read_only
    ));
    let metrics: &IscsiMetrics = &iscsi.metrics;
    out.push_str(&format!(
        "iscsi.metrics.active_connections={} iscsi.metrics.active_sessions={} iscsi.metrics.normal_sessions={} iscsi.metrics.discovery_sessions={} iscsi.metrics.commands={} iscsi.metrics.scsi_commands={} iscsi.metrics.reads={} iscsi.metrics.writes={} iscsi.metrics.flushes={} iscsi.metrics.unmaps={} iscsi.metrics.bytes_read={} iscsi.metrics.bytes_written={} iscsi.metrics.logins={} iscsi.metrics.logouts={} iscsi.metrics.rejected_logins={} iscsi.metrics.protocol_errors={}\n",
        metrics.active_connections,
        metrics.active_sessions,
        metrics.normal_sessions,
        metrics.discovery_sessions,
        metrics.commands_total,
        metrics.scsi_commands,
        metrics.reads,
        metrics.writes,
        metrics.flushes,
        metrics.unmaps,
        metrics.bytes_read,
        metrics.bytes_written,
        metrics.logins,
        metrics.logouts,
        metrics.rejected_logins,
        metrics.protocol_errors
    ));
    if let Some(error) = &iscsi.error {
        out.push_str(&format!("iscsi.error={error}\n"));
    }
    if let Some(error) = &metrics.last_error {
        out.push_str(&format!(
            "iscsi.last_error={} (at {})\n",
            error,
            opt_timestamp(metrics.last_error_unix_ms)
        ));
    }
    out.push_str(&format!(
        "vault.exists={} vault.unlocked={} vault.name={} vault.key_mode={} vault.format={} vault.capacity_blocks={} vault.allocated_blocks={}\n",
        status.vault.exists,
        status.vault.unlocked,
        status.vault.name.as_deref().unwrap_or("-"),
        status.vault.key_mode.as_deref().unwrap_or("-"),
        opt_u64(status.vault.format_version),
        opt_u64(status.vault.capacity_blocks),
        opt_u64(status.vault.allocated_blocks)
    ));
    out.push_str(&format!("paired_servers={}\n", status.paired_servers.len()));
    for server in &status.paired_servers {
        out.push_str(&format!(
            "paired.name={} endpoint={} paired_at={} last_connected={}\n",
            server.name,
            server.endpoint,
            format_unix_ms(server.paired_at_ms),
            opt_timestamp(server.last_connected_ms)
        ));
    }
    out
}

fn format_logs_for_clipboard(logs: &[LogEntry]) -> String {
    let mut out = String::new();
    for entry in logs {
        out.push_str(&format!(
            "{} [{}] {}\n",
            format_unix_ms(entry.timestamp_ms),
            entry.level,
            entry.message
        ));
    }
    out
}

fn card<R>(ui: &mut egui::Ui, p: Palette, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    egui::Frame::new()
        .fill(p.card)
        .stroke(Stroke::new(1.0, p.card_border))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(16)
        .show(ui, add)
        .inner
}

fn summary_card(
    ui: &mut egui::Ui,
    p: Palette,
    title: &str,
    value: &str,
    value_color: Color32,
    detail: &str,
    lines: &[String],
) {
    egui::Frame::new()
        .fill(p.card)
        .stroke(Stroke::new(1.0, p.card_border))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(14)
        .show(ui, |ui| {
            ui.set_min_height(148.0);
            ui.label(RichText::new(title).small().strong().color(p.muted));
            ui.add_space(2.0);
            ui.label(RichText::new(value).size(20.0).strong().color(value_color));
            ui.label(RichText::new(detail).small().color(p.muted));
            ui.add_space(6.0);
            for line in lines {
                ui.label(RichText::new(line).small().color(p.text));
            }
        });
}

fn primary_button(text: &str, p: Palette) -> egui::Button<'static> {
    egui::Button::new(RichText::new(text.to_owned()).strong().color(p.bg)).fill(p.accent)
}

fn secondary_button(text: &str, p: Palette) -> egui::Button<'static> {
    egui::Button::new(RichText::new(text.to_owned()).color(p.text))
        .fill(Color32::TRANSPARENT)
        .stroke(Stroke::new(1.0, p.card_border))
}

fn danger_button(text: &str, p: Palette) -> egui::Button<'static> {
    egui::Button::new(RichText::new(text.to_owned()).strong().color(p.danger))
        .fill(soft_color(p.danger))
        .stroke(Stroke::new(1.0, p.danger))
}

fn badge(ui: &mut egui::Ui, p: Palette, text: &str, color: Color32) {
    egui::Frame::new()
        .fill(soft_color(color))
        .stroke(Stroke::new(1.0, color))
        .corner_radius(CornerRadius::same(20))
        .inner_margin(egui::Margin::symmetric(8, 3))
        .show(ui, |ui| {
            ui.label(RichText::new(text).small().strong().color(color));
        });
    let _ = p;
}

fn status_line(ui: &mut egui::Ui, p: Palette, color: Color32, label: &str, value: &str) {
    ui.horizontal(|ui| {
        ui.label(RichText::new("●").color(color));
        ui.label(RichText::new(label).color(p.muted));
        ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
            ui.label(RichText::new(truncate(value, 18)).color(p.text));
        });
    });
}

fn section_title(ui: &mut egui::Ui, p: Palette, text: &str) {
    ui.label(RichText::new(text).size(17.0).strong().color(p.text));
}

fn bullet(ui: &mut egui::Ui, p: Palette, color: Color32, text: &str) {
    ui.horizontal(|ui| {
        ui.label(RichText::new("●").small().color(color));
        ui.label(RichText::new(text).color(p.text));
    });
}

fn step(ui: &mut egui::Ui, p: Palette, number: &str, text: &str) {
    ui.horizontal(|ui| {
        egui::Frame::new()
            .fill(soft_color(p.accent))
            .corner_radius(CornerRadius::same(12))
            .inner_margin(egui::Margin::symmetric(7, 3))
            .show(ui, |ui| {
                ui.label(RichText::new(number).small().strong().color(p.accent));
            });
        ui.label(RichText::new(text).color(p.text));
    });
    ui.add_space(2.0);
}

fn kv(ui: &mut egui::Ui, p: Palette, key: &str, value: impl AsRef<str>) {
    ui.label(RichText::new(key).strong().color(p.muted));
    ui.monospace(RichText::new(value.as_ref()).color(p.text));
    ui.end_row();
}

fn connection_details(ui: &mut egui::Ui, p: Palette, id: &str, conn: &ConnectionSummary) {
    egui::Grid::new(id)
        .num_columns(2)
        .striped(true)
        .spacing([16.0, 6.0])
        .show(ui, |ui| {
            kv(ui, p, "Server", &conn.server_name);
            kv(ui, p, "Server id", short_id(&conn.server_id));
            kv(ui, p, "Endpoint", &conn.endpoint);
            kv(ui, p, "Session id", conn.session_id.to_string());
            kv(ui, p, "Session state", &conn.session_state);
            kv(ui, p, "Block size", format!("{} bytes", conn.block_size));
            kv(ui, p, "Total blocks", conn.total_blocks.to_string());
            kv(
                ui,
                p,
                "Capacity",
                format_size(conn.total_blocks.saturating_mul(u64::from(conn.block_size))),
            );
            kv(ui, p, "Allocated blocks", conn.allocated_blocks.to_string());
            kv(
                ui,
                p,
                "Max request blocks",
                conn.max_request_blocks.to_string(),
            );
            kv(ui, p, "Max in flight", conn.max_inflight.to_string());
            kv(ui, p, "Read only", conn.read_only.to_string());
            kv(ui, p, "TRIM allowed", conn.trim_allowed.to_string());
        });
}

type PairedActionFn<'a> = dyn FnMut(&PairedServerSummary, bool) + 'a;

fn paired_table(
    ui: &mut egui::Ui,
    p: Palette,
    servers: &[PairedServerSummary],
    mut actions: Option<&mut PairedActionFn<'_>>,
) {
    egui::Grid::new("dashboard_paired_grid")
        .num_columns(if actions.is_some() { 6 } else { 5 })
        .striped(true)
        .spacing([14.0, 6.0])
        .show(ui, |ui| {
            let mut headers = vec![
                "Name",
                "Endpoint",
                "Server id",
                "Paired (UTC)",
                "Last connected (UTC)",
            ];
            if actions.is_some() {
                headers.push("Actions");
            }
            for label in headers {
                ui.label(RichText::new(label).strong().color(p.muted));
            }
            ui.end_row();
            for server in servers {
                ui.label(RichText::new(&server.name).strong());
                ui.monospace(&server.endpoint);
                ui.monospace(short_id(&server.server_id));
                ui.monospace(format_unix_ms(server.paired_at_ms));
                ui.monospace(opt_timestamp(server.last_connected_ms));
                if let Some(actions) = actions.as_deref_mut() {
                    ui.horizontal(|_ui| actions(server, true));
                }
                ui.end_row();
            }
        });
}

fn driver_bridge_grid(
    ui: &mut egui::Ui,
    p: Palette,
    id: &str,
    bridge: &DriverBridgeStatus,
    configured: bool,
) {
    egui::Grid::new(id)
        .num_columns(2)
        .striped(true)
        .spacing([16.0, 6.0])
        .show(ui, |ui| {
            kv(ui, p, "Bridge configured", configured.to_string());
            kv(ui, p, "Bridge active", bridge.active.to_string());
            kv(
                ui,
                p,
                "Driver version",
                bridge.driver_version.as_deref().unwrap_or("-"),
            );
            kv(
                ui,
                p,
                "Driver ABI",
                bridge
                    .abi_version
                    .map_or_else(|| "-".to_owned(), |value| value.to_string()),
            );
            kv(ui, p, "Max in flight", bridge.max_inflight.to_string());
            kv(ui, p, "Queue depth", bridge.queue_depth.to_string());
            kv(ui, p, "Requests in flight", bridge.in_flight.to_string());
            kv(
                ui,
                p,
                "Completed requests",
                bridge.completed_requests.to_string(),
            );
            kv(ui, p, "Failed requests", bridge.failed_requests.to_string());
            kv(
                ui,
                p,
                "Last error time (UTC)",
                opt_timestamp(bridge.last_error_unix_ms),
            );
            let error = bridge.last_error.as_deref().unwrap_or("-").to_owned();
            ui.label(RichText::new("Last error").strong().color(p.muted));
            if bridge.last_error.is_some() {
                ui.colored_label(p.danger, error);
            } else {
                ui.monospace("-");
            }
            ui.end_row();
        });
}

fn vault_summary_grid(ui: &mut egui::Ui, p: Palette, id: &str, vault: &VaultStatus) {
    egui::Grid::new(id)
        .num_columns(2)
        .striped(true)
        .spacing([16.0, 6.0])
        .show(ui, |ui| {
            kv(ui, p, "Exists", vault.exists.to_string());
            kv(ui, p, "Unlocked", vault.unlocked.to_string());
            kv(ui, p, "Name", vault.name.as_deref().unwrap_or("-"));
            kv(ui, p, "Key mode", vault.key_mode.as_deref().unwrap_or("-"));
            kv(ui, p, "Format version", opt_u64(vault.format_version));
            kv(ui, p, "Key epoch", opt_u64(vault.key_epoch));
            kv(ui, p, "Capacity blocks", opt_u64(vault.capacity_blocks));
            kv(ui, p, "Capacity bytes", opt_u64(vault.capacity_bytes));
            kv(ui, p, "Allocated blocks", opt_u64(vault.allocated_blocks));
            kv(ui, p, "Mapped blocks", opt_u64(vault.mapped_blocks));
            kv(ui, p, "Generation", opt_u64(vault.generation));
            kv(
                ui,
                p,
                "Last committed sequence",
                opt_u64(vault.last_committed_sequence),
            );
            kv(
                ui,
                p,
                "Journal bytes used",
                opt_u64(vault.journal_bytes_used),
            );
            kv(ui, p, "Image bytes", opt_u64(vault.image_bytes));
            kv(
                ui,
                p,
                "Vault path",
                vault.vault_path.as_deref().unwrap_or("-"),
            );
        });
}

fn opt_u64<T: ToString>(value: Option<T>) -> String {
    value.map_or_else(|| "-".to_owned(), |value| value.to_string())
}

fn native_options() -> eframe::NativeOptions {
    let mut wgpu_options = eframe::egui_wgpu::WgpuConfiguration::default();
    #[cfg(target_os = "windows")]
    if let eframe::egui_wgpu::WgpuSetup::CreateNew(ref mut create_new) = wgpu_options.wgpu_setup {
        // RDP/Hyper-V display adapters expose only OpenGL 1.1, and some Intel
        // Vulkan drivers crash in software/remote sessions. Use DirectX 12,
        // which can also fall back to the Windows software adapter (WARP).
        create_new.instance_descriptor.backends = eframe::wgpu::Backends::DX12;
    }
    eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1220.0, 820.0])
            .with_min_inner_size([1020.0, 660.0])
            .with_title("HyperDrive X"),
        wgpu_options,
        ..Default::default()
    }
}

fn main() -> eframe::Result {
    let options = native_options();
    eframe::run_native(
        "HyperDrive X",
        options,
        Box::new(|cc| Ok(Box::new(HyperDriveApp::new(cc)))),
    )
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn test_connection() -> ConnectionSummary {
        ConnectionSummary {
            server_id: "server-0123456789abcdef".to_owned(),
            endpoint: "192.168.1.20:47500".to_owned(),
            session_id: 7,
            server_name: "Kitchen Phone".to_owned(),
            block_size: 4096,
            total_blocks: 1024,
            allocated_blocks: 12,
            max_request_blocks: 16,
            max_inflight: 1,
            read_only: false,
            trim_allowed: true,
            session_state: "active".to_owned(),
        }
    }

    fn test_iscsi() -> IscsiStatus {
        IscsiStatus {
            enabled: true,
            running: true,
            bind_addr: "127.0.0.1:3260".to_owned(),
            listen_addr: Some("127.0.0.1:3260".to_owned()),
            target_name: "iqn.2026-01.local.hyperdrive:disk0".to_owned(),
            read_only: false,
            metrics: IscsiMetrics {
                active_connections: 1,
                active_sessions: 1,
                normal_sessions: 1,
                discovery_sessions: 0,
                commands_total: 9,
                scsi_commands: 7,
                reads: 2,
                writes: 3,
                flushes: 1,
                unmaps: 1,
                bytes_read: 8192,
                bytes_written: 12288,
                logins: 1,
                logouts: 0,
                rejected_logins: 0,
                protocol_errors: 0,
                last_error: None,
                last_error_unix_ms: None,
            },
            error: None,
        }
    }

    fn test_status() -> StatusReport {
        StatusReport {
            service_version: "0.1.0".to_owned(),
            abi_version: 1,
            data_dir: "C:\\ProgramData\\HyperDriveX".to_owned(),
            control_addr: "127.0.0.1:47610".to_owned(),
            identity_fingerprint: "ab".repeat(32),
            identity_device_id: "cd".repeat(16),
            paired_servers: Vec::new(),
            connection: Some(test_connection()),
            vault: VaultStatus {
                exists: true,
                unlocked: true,
                name: Some("Vault".to_owned()),
                key_mode: Some("password".to_owned()),
                capacity_blocks: Some(128),
                key_epoch: Some(1),
                format_version: Some(2),
                ..VaultStatus::default()
            },
            driver_bridge_configured: true,
            driver_bridge_active: true,
            driver_bridge: DriverBridgeStatus {
                active: true,
                driver_version: Some("0.3.0".to_owned()),
                abi_version: Some(1),
                max_inflight: 64,
                queue_depth: 64,
                in_flight: 2,
                completed_requests: 9,
                failed_requests: 1,
                last_error: Some("simulated drift".to_owned()),
                last_error_unix_ms: Some(1_700_000_000_000),
            },
            gaming_mode: true,
            iscsi: test_iscsi(),
        }
    }

    #[test]
    fn unix_milliseconds_format_as_utc() {
        assert_eq!(format_unix_ms(0), "1970-01-01 00:00:00.000 UTC");
        assert_eq!(
            format_unix_ms(1_700_000_000_000),
            "2023-11-14 22:13:20.000 UTC"
        );
        assert_eq!(
            format_unix_ms(1_700_000_000_123),
            "2023-11-14 22:13:20.123 UTC"
        );
        assert_eq!(
            format_unix_ms(1_709_164_800_000),
            "2024-02-29 00:00:00.000 UTC"
        );
        assert_eq!(opt_timestamp(None), "never");
        assert_eq!(
            opt_timestamp(Some(1_700_000_000_000)),
            "2023-11-14 22:13:20.000 UTC"
        );
    }

    #[test]
    fn civil_dates_handle_leap_years_and_epoch_edges() {
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(-1), (1969, 12, 31));
        assert_eq!(civil_from_days(19_782), (2024, 2, 29));
        assert_eq!(civil_from_days(20_454), (2026, 1, 1));
    }

    #[test]
    fn remote_io_validation_uses_negotiated_geometry() {
        let conn = test_connection();
        assert_eq!(parse_remote_io(" 4 ", " 16 ", &conn).unwrap(), (4, 16));
        assert!(parse_remote_io("4", "0", &conn).is_err());
        assert!(parse_remote_io("-1", "1", &conn).is_err());
        assert!(parse_remote_io("4", "17", &conn).is_err());
        assert!(parse_remote_io("1009", "16", &conn).is_err());
        assert_eq!(parse_remote_io("1008", "16", &conn).unwrap(), (1008, 16));
        assert!(parse_remote_io("18446744073709551615", "2", &conn).is_err());

        let mut zero_block = test_connection();
        zero_block.block_size = 0;
        assert!(parse_remote_io("0", "1", &zero_block).is_err());

        let mut no_requests = test_connection();
        no_requests.max_request_blocks = 0;
        assert!(parse_remote_io("0", "1", &no_requests).is_err());

        let mut huge_blocks = test_connection();
        huge_blocks.block_size = 1024 * 1024;
        huge_blocks.max_request_blocks = 64;
        huge_blocks.total_blocks = 1024;
        assert!(parse_remote_io("0", "17", &huge_blocks).is_err());
        assert_eq!(parse_remote_io("0", "16", &huge_blocks).unwrap(), (0, 16));
    }

    #[test]
    fn vault_io_validation_enforces_block_and_capacity_limits() {
        assert_eq!(parse_vault_io("0", "1", Some(128)).unwrap(), (0, 1));
        assert_eq!(
            parse_vault_io("0", "1024", Some(2048)).unwrap(),
            (0, MAX_VAULT_IO_BLOCKS)
        );
        assert!(parse_vault_io("0", "0", Some(128)).is_err());
        assert!(parse_vault_io("0", "1025", Some(2048)).is_err());
        assert!(parse_vault_io("127", "2", Some(128)).is_err());
        assert_eq!(parse_vault_io("127", "1", Some(128)).unwrap(), (127, 1));
        assert!(parse_vault_io("128", "1", None).is_ok());
        assert!(parse_vault_io("18446744073709551615", "1", None).is_err());
    }

    #[test]
    fn capacity_parsing_bounds_mebibytes_and_bytes() {
        assert_eq!(parse_capacity_mib("1").unwrap(), 1024 * 1024);
        assert_eq!(parse_capacity_mib("64").unwrap(), 64 * 1024 * 1024);
        assert_eq!(
            parse_capacity_mib("1048576").unwrap(),
            MAX_VAULT_MIB * 1024 * 1024
        );
        assert!(parse_capacity_mib("0").is_err());
        assert!(parse_capacity_mib("1048577").is_err());
        assert!(parse_capacity_mib("abc").is_err());
    }

    #[test]
    fn pattern_data_honors_block_size_and_request_cap() {
        let data = pattern_data_with_block_size("abc", 1, 512).unwrap();
        assert_eq!(data.len(), 512);
        assert_eq!(&data[..7], b"abcabca");
        assert_eq!(&data[509..], b"cab");

        let multi = pattern_data_with_block_size("xy", 2, 512).unwrap();
        assert_eq!(multi.len(), 1024);
        assert_eq!(&multi[..6], b"xyxyxy");

        assert!(pattern_data_with_block_size("", 1, 512).is_err());
        assert!(pattern_data_with_block_size("x", 1, 8).is_err());
        assert!(pattern_data_with_block_size("x", 1, 256).is_err());
        assert!(pattern_data_with_block_size("x", 1, 2 * 1024 * 1024).is_err());
        assert!(pattern_data_with_block_size("x", 33, 512 * 1024).is_err());
        assert_eq!(
            pattern_data_with_block_size("x", 32, 512 * 1024)
                .unwrap()
                .len(),
            16 * 1024 * 1024
        );
    }

    #[test]
    fn diagnostics_include_gaming_mode_bridge_and_connection() {
        let report = build_diagnostics(&test_status());
        assert!(report.contains("gaming_mode=true"));
        assert!(report.contains("driver_bridge_active=true"));
        assert!(report.contains("bridge.driver_version=0.3.0"));
        assert!(report.contains("bridge.queue_depth=64"));
        assert!(report.contains("bridge.failed=1"));
        assert!(
            report.contains("bridge.last_error=simulated drift (at 2023-11-14 22:13:20.000 UTC)")
        );
        assert!(report.contains("connection.server=Kitchen Phone"));
        assert!(report.contains("total_blocks=1024"));
        assert!(report.contains("vault.format=2"));
        assert!(report.contains("iscsi.enabled=true iscsi.running=true"));
        assert!(report.contains("iscsi.listen_addr=127.0.0.1:3260"));
        assert!(report.contains("iscsi.target_name=iqn.2026-01.local.hyperdrive:disk0"));
        assert!(report.contains("iscsi.metrics.reads=2 iscsi.metrics.writes=3"));
        assert!(report.contains("iscsi.metrics.bytes_read=8192 iscsi.metrics.bytes_written=12288"));
        assert!(report.contains("iscsi.metrics.protocol_errors=0"));
    }

    #[test]
    fn iscsi_setup_commands_use_listen_endpoint_and_target() {
        let status = test_iscsi();
        let commands = iscsi_setup_commands(&status);
        assert!(commands.contains("iscsicli QAddTargetPortal 127.0.0.1 3260"));
        assert!(commands.contains("iscsicli QAddTarget iqn.2026-01.local.hyperdrive:disk0"));
        assert!(commands.contains("iscsicli QLoginTarget iqn.2026-01.local.hyperdrive:disk0"));
        assert!(commands.contains("diskmgmt.msc"));

        let mut stopped = test_iscsi();
        stopped.listen_addr = None;
        stopped.bind_addr = "127.0.0.1:3261".to_owned();
        let commands = iscsi_setup_commands(&stopped);
        assert!(commands.contains("iscsicli QAddTargetPortal 127.0.0.1 3261"));

        let mut ipv6 = test_iscsi();
        ipv6.listen_addr = Some("[::1]:3262".to_owned());
        let commands = iscsi_setup_commands(&ipv6);
        assert!(commands.contains("iscsicli QAddTargetPortal ::1 3262"));
    }

    #[test]
    fn display_helpers_handle_short_and_long_values() {
        assert_eq!(short_id("short"), "short");
        assert_eq!(short_id("server-0123456789abcdef"), "server-012345678...");
        assert_eq!(truncate("short", 10), "short");
        assert_eq!(truncate("abcdefghij", 5), "abcd…");
        assert_eq!(format_size(512), "512 B");
        assert_eq!(format_size(2048), "2.0 KiB");
        assert_eq!(format_size(3 * 1024 * 1024), "3.0 MiB");
        assert_eq!(format_size(5 * 1024 * 1024 * 1024), "5.00 GiB");
    }

    #[test]
    fn preview_hexdump_is_bounded_to_512_bytes() {
        let payload = vec![0x41u8; 600];
        let preview = Preview::from_bytes("Remote read", &payload);
        assert_eq!(preview.summary, "Remote read: 600 bytes");
        assert!(preview
            .hexdump
            .contains("41 41 41 41 41 41 41 41 41 41 41 41 41 41 41 41"));
        assert!(preview.hexdump.contains("... 88 more bytes not shown"));
    }

    #[test]
    fn confirm_messages_are_explicit_about_irreversible_effects() {
        let forget = ConfirmAction::ForgetServer {
            server_id: "server-0123456789abcdef".to_owned(),
            name: "Phone".to_owned(),
        };
        assert!(forget.message().contains("server-012345678..."));
        assert!(forget.message().contains("pairing"));

        let unmap = ConfirmAction::RemoteUnmap {
            lba: 10,
            block_count: 4,
        };
        assert!(unmap.message().contains("10..14"));
        assert!(unmap.message().contains("cannot be undone"));

        let trim = ConfirmAction::VaultTrim {
            lba: 5,
            block_count: 2,
        };
        assert!(trim.message().contains("5..7"));
        assert_eq!(trim.confirm_label(), "Trim blocks");

        let delete = ConfirmAction::PhoneDelete {
            phone_root: PathBuf::from(r"E:\"),
            relative: PathBuf::from("Inbox").join("file.bin"),
        };
        assert_eq!(delete.title(), "Delete phone file?");
        assert_eq!(delete.confirm_label(), "Delete file");
        assert!(delete.message().contains("Inbox"));
        assert!(delete.message().contains("cannot be undone"));
        assert!(delete.message().contains("never deleted"));
    }

    #[test]
    fn apply_theme_pins_custom_visuals_to_both_theme_slots() {
        let ctx = egui::Context::default();
        apply_theme(&ctx, true);
        assert_eq!(ctx.theme(), egui::Theme::Dark);
        assert_eq!(
            ctx.style_of(egui::Theme::Dark).visuals.extreme_bg_color,
            palette(true).input
        );
        assert_eq!(
            ctx.style_of(egui::Theme::Light).visuals.extreme_bg_color,
            palette(false).input
        );
        assert_eq!(
            ctx.style_of(egui::Theme::Dark)
                .visuals
                .widgets
                .inactive
                .bg_fill,
            Color32::from_rgb(31, 47, 72)
        );

        apply_theme(&ctx, false);
        assert_eq!(ctx.theme(), egui::Theme::Light);
        assert_eq!(
            ctx.style_of(egui::Theme::Light).visuals.panel_fill,
            palette(false).bg
        );
        assert_eq!(
            ctx.style_of(egui::Theme::Dark)
                .visuals
                .widgets
                .inactive
                .bg_fill,
            Color32::from_rgb(31, 47, 72)
        );
    }

    #[test]
    fn phone_destination_uses_explicit_path_or_current_folder() {
        assert_eq!(
            phone_destination("Inbox", "", r"C:\Users\me\file.bin").unwrap(),
            PathBuf::from("Inbox").join("file.bin")
        );
        assert_eq!(
            phone_destination("", "", r"C:\Users\me\file.bin").unwrap(),
            PathBuf::from("file.bin")
        );
        assert_eq!(
            phone_destination("Inbox", "Archive/renamed.bin", r"C:\file.bin").unwrap(),
            PathBuf::from("Archive").join("renamed.bin")
        );
        assert_eq!(
            phone_destination("Inbox", "   ", r"C:\file.bin").unwrap(),
            PathBuf::from("Inbox").join("file.bin")
        );
        assert!(phone_destination("Inbox", "/", r"C:\file.bin").is_err());
        assert!(phone_destination("Inbox", "", "  ").is_err());
        assert!(phone_destination("Inbox", "", "/").is_err());
        assert!(phone_destination("../escape", "", r"C:\file.bin").is_err());
        assert!(phone_destination("Inbox", "../escape.bin", r"C:\file.bin").is_err());
        assert!(phone_destination("Inbox", r"C:\absolute.bin", r"C:\file.bin").is_err());
    }
}
