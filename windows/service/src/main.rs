//! `hyperdrive-service` binary: Windows Service host with console mode.

#![cfg_attr(windows, allow(unsafe_code))]

use std::ffi::OsString;
use std::io::Write as _;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use hyperdrive_service::{ControlServer, Runtime, ServiceConfig, ServicePaths};

const SERVICE_NAME: &str = "HyperDriveXService";
const WAIT_POLL_INTERVAL: Duration = Duration::from_millis(50);

#[derive(Clone, Debug, Default)]
struct Options {
    console: bool,
    data_dir: Option<PathBuf>,
    driver_bridge: bool,
    bind_addr: Option<String>,
    iscsi: bool,
    iscsi_bind_addr: Option<String>,
    run_seconds: Option<u64>,
    help: bool,
    version: bool,
}

impl Options {
    fn parse(arguments: impl IntoIterator<Item = OsString>) -> Result<Self, String> {
        let mut options = Self::default();
        options.apply_arguments(arguments)?;
        Ok(options)
    }

    /// Applies CLI options to the current values. Options already set from
    /// the process command line (such as `--data-dir` in the SCM `binPath`)
    /// stay in effect unless a later argument overrides them.
    fn apply_arguments(
        &mut self,
        arguments: impl IntoIterator<Item = OsString>,
    ) -> Result<(), String> {
        let mut iter = arguments.into_iter();
        while let Some(argument) = iter.next() {
            let text = argument.to_string_lossy();
            match text.as_ref() {
                "--console" => self.console = true,
                "--driver-bridge" => self.driver_bridge = true,
                "--help" | "-h" => self.help = true,
                "--version" | "-V" => self.version = true,
                "--data-dir" => {
                    let value = iter
                        .next()
                        .ok_or_else(|| "--data-dir requires a path".to_owned())?;
                    self.data_dir = Some(PathBuf::from(value));
                }
                "--bind-addr" => {
                    let value = iter
                        .next()
                        .ok_or_else(|| "--bind-addr requires an address".to_owned())?;
                    self.bind_addr = Some(value.to_string_lossy().into_owned());
                }
                "--iscsi" => self.iscsi = true,
                "--iscsi-bind" => {
                    let value = iter
                        .next()
                        .ok_or_else(|| "--iscsi-bind requires an address".to_owned())?;
                    self.iscsi_bind_addr = Some(value.to_string_lossy().into_owned());
                }
                "--run-seconds" => {
                    let value = iter
                        .next()
                        .ok_or_else(|| "--run-seconds requires a number".to_owned())?;
                    let seconds = value
                        .to_string_lossy()
                        .parse::<u64>()
                        .map_err(|_| "--run-seconds must be a nonnegative integer".to_owned())?;
                    self.run_seconds = Some(seconds);
                }
                other => return Err(format!("unknown argument: {other}")),
            }
        }
        Ok(())
    }
}

/// Removes the service name that the SCM always passes as `lpServiceArgVectors[0]`
/// (`ServiceMain` argument zero), leaving only optional service arguments for the
/// regular CLI parser. An empty argument list is also accepted.
fn scm_cli_arguments(arguments: Vec<OsString>) -> impl Iterator<Item = OsString> {
    arguments.into_iter().skip(1)
}

/// Builds service-mode options from process command-line options (for example
/// `--data-dir` placed in the SCM `binPath`) and then applies optional
/// `StartService` arguments after stripping the SCM-supplied service name.
fn parse_service_options(
    process_options: Option<&Options>,
    arguments: Vec<OsString>,
) -> Result<Options, String> {
    let mut options = process_options.cloned().unwrap_or_default();
    options.apply_arguments(scm_cli_arguments(arguments))?;
    Ok(options)
}

fn usage() -> String {
    format!(
        "HyperDrive X service {}\n\
         \n\
         USAGE:\n\
         \x20 hyperdrive-service [OPTIONS]\n\
         \n\
         OPTIONS:\n\
         \x20 --console             Run in the foreground instead of as a Windows service\n\
         \x20 --data-dir <PATH>     Override the data directory (default: %ProgramData%\\HyperDriveX)\n\
         \x20 --bind-addr <ADDR>    Override the loopback control API address\n\
         \x20 --driver-bridge       Enable the optional kernel driver IOCTL bridge loop\n\
         \x20 --iscsi               Enable the loopback iSCSI target for this run\n\
         \x20 --iscsi-bind <ADDR>   Override the loopback iSCSI listen address (default 127.0.0.1:3260)\n\
         \x20 --run-seconds <N>     Diagnostic: stop automatically after N seconds\n\
         \x20 --version             Print version\n\
         \x20 --help                Print this help\n",
        env!("CARGO_PKG_VERSION")
    )
}

fn main() {
    let options = match Options::parse(std::env::args_os().skip(1)) {
        Ok(options) => options,
        Err(message) => {
            eprintln!("error: {message}");
            eprintln!("{}", usage());
            std::process::exit(2);
        }
    };
    if options.help {
        print!("{}", usage());
        return;
    }
    if options.version {
        println!("hyperdrive-service {}", env!("CARGO_PKG_VERSION"));
        return;
    }

    #[cfg(windows)]
    {
        if !options.console {
            match windows_host::run_dispatcher(options.clone()) {
                Ok(()) => return,
                Err(error) if windows_host::is_not_started_by_scm(&error) => {
                    eprintln!(
                        "hyperdrive-service is not running under the Service Control Manager; \
                         starting in console mode (pass --console to silence this message)."
                    );
                }
                Err(error) => {
                    eprintln!("service dispatcher error: {error}");
                    std::process::exit(1);
                }
            }
        }
    }

    if let Err(error) = run_console(options) {
        eprintln!("hyperdrive-service failed: {error}");
        std::process::exit(1);
    }
}

fn run_console(options: Options) -> Result<(), String> {
    let stop = Arc::new(AtomicBool::new(false));
    let stdin_stop = Arc::clone(&stop);
    // Allow an operator to type `stop`/`quit`/`exit` on stdin in console mode.
    let _ = thread::Builder::new()
        .name("hyperdrive-console-stdin".to_owned())
        .spawn(move || {
            let mut line = String::new();
            loop {
                line.clear();
                match std::io::stdin().read_line(&mut line) {
                    Ok(0) => return,
                    Ok(_) => {
                        let command = line.trim();
                        if matches!(command, "stop" | "quit" | "exit") {
                            stdin_stop.store(true, Ordering::SeqCst);
                            return;
                        }
                    }
                    Err(_) => return,
                }
            }
        });
    run_until_stopped(&options, stop, None, true)
}

struct Running {
    runtime: Arc<Runtime>,
    server: ControlServer,
    stop: Arc<AtomicBool>,
    #[cfg(windows)]
    bridge_thread: Option<thread::JoinHandle<()>>,
}

fn start_runtime(options: &Options) -> Result<Running, String> {
    let paths = match &options.data_dir {
        Some(dir) => ServicePaths::new(dir.clone()),
        None => ServicePaths::default_location(),
    };
    paths
        .ensure_directories()
        .map_err(|error| format!("create data directory {}: {error}", paths.root().display()))?;
    let mut config = ServiceConfig::load_or_create(&paths)
        .map_err(|error| format!("load configuration: {error}"))?;
    if let Some(bind_addr) = &options.bind_addr {
        let parsed: SocketAddr = bind_addr
            .parse()
            .map_err(|_| format!("invalid --bind-addr {bind_addr}"))?;
        if !parsed.ip().is_loopback() {
            return Err("--bind-addr must be a loopback address".to_owned());
        }
        config.bind_addr = parsed.to_string();
    }
    if options.driver_bridge {
        config.driver_bridge = true;
    }
    if options.iscsi {
        config.iscsi_enabled = true;
    }
    if let Some(bind_addr) = &options.iscsi_bind_addr {
        let parsed: SocketAddr = bind_addr
            .parse()
            .map_err(|_| format!("invalid --iscsi-bind {bind_addr}"))?;
        if !parsed.ip().is_loopback() {
            return Err("--iscsi-bind must be a loopback address".to_owned());
        }
        config.iscsi_bind_addr = parsed.to_string();
    }
    config
        .validate()
        .map_err(|error| format!("invalid configuration: {error}"))?;
    let bind_addr: SocketAddr = config
        .bind_addr
        .parse()
        .map_err(|_| format!("invalid bind address {}", config.bind_addr))?;
    let runtime = Arc::new(
        Runtime::new(paths, config).map_err(|error| format!("initialize runtime: {error}"))?,
    );
    let stop = Arc::new(AtomicBool::new(false));
    let server = ControlServer::start(Arc::clone(&runtime), bind_addr, Arc::clone(&stop))
        .map_err(|error| format!("start control server: {error}"))?;

    #[cfg(windows)]
    let bridge_thread = if runtime.driver_bridge_configured() {
        match hyperdrive_service::driver_ioctl::spawn_bridge_loop(
            Arc::clone(&runtime),
            Arc::clone(&stop),
        ) {
            Ok(handle) => Some(handle),
            Err(error) => {
                runtime
                    .logger()
                    .warn(format!("could not spawn driver bridge thread: {error}"));
                None
            }
        }
    } else {
        None
    };
    #[cfg(not(windows))]
    let _ = &stop;

    if runtime.driver_bridge_configured() && !cfg!(windows) {
        runtime
            .logger()
            .warn("driver bridge is only supported on Windows");
    }

    Ok(Running {
        runtime,
        server,
        stop,
        #[cfg(windows)]
        bridge_thread,
    })
}

fn run_until_stopped(
    options: &Options,
    stop: Arc<AtomicBool>,
    #[cfg_attr(not(windows), allow(unused_variables))] scm_shutdown: Option<
        std::sync::mpsc::Receiver<()>,
    >,
    console: bool,
) -> Result<(), String> {
    let running = start_runtime(options)?;
    // The caller-provided stop flag and the control server share the same
    // AtomicBool in console mode; in service mode we use the runtime-created
    // flag and bridge the SCM shutdown channel into it.
    let active_stop = Arc::clone(&running.stop);
    let banner = format!(
        "HyperDrive X service {} ready (control API {}, data dir {})",
        env!("CARGO_PKG_VERSION"),
        running.server.bound_addr(),
        running.runtime.paths().root().display()
    );
    if console {
        println!("{banner}");
        let iscsi = running.runtime.iscsi_status();
        if let Some(listen_addr) = &iscsi.listen_addr {
            println!(
                "iSCSI target listening on {listen_addr} (target {})",
                iscsi.target_name
            );
        } else if let Some(error) = &iscsi.error {
            println!("iSCSI target not running: {error}");
        }
        println!("Type `stop` and press Enter, or press Ctrl+C, to exit.");
        let _ = std::io::stdout().flush();
    }

    let started = Instant::now();
    loop {
        if stop.load(Ordering::SeqCst) || active_stop.load(Ordering::SeqCst) {
            break;
        }
        if let Some(receiver) = scm_shutdown.as_ref() {
            if receiver.try_recv().is_ok() {
                break;
            }
        }
        if let Some(limit) = options.run_seconds {
            if started.elapsed() >= Duration::from_secs(limit) {
                break;
            }
        }
        running.runtime.maintain_connection();
        thread::sleep(WAIT_POLL_INTERVAL);
    }

    active_stop.store(true, Ordering::SeqCst);
    stop.store(true, Ordering::SeqCst);
    running.runtime.logger().info("service stopping");
    running.runtime.disconnect();
    running.server.shutdown();
    running.runtime.shutdown_iscsi();
    running.runtime.shutdown_fps_monitor();
    #[cfg(windows)]
    if let Some(handle) = running.bridge_thread {
        let _ = handle.join();
    }
    running.runtime.logger().info("service stopped");
    let _ = console;
    Ok(())
}

#[cfg(windows)]
mod windows_host {
    use super::*;
    use std::sync::mpsc;
    use std::sync::OnceLock;
    use std::time::{SystemTime, UNIX_EPOCH};

    use windows_service::service::{
        ServiceControl, ServiceControlAccept, ServiceExitCode, ServiceState, ServiceStatus,
        ServiceType,
    };
    use windows_service::service_control_handler::{self, ServiceControlHandlerResult};
    use windows_service::{define_windows_service, service_dispatcher};
    use windows_sys::Win32::System::EventLog::{
        DeregisterEventSource, RegisterEventSourceW, ReportEventW, EVENTLOG_ERROR_TYPE,
    };

    define_windows_service!(ffi_service_main, service_main);

    static PROCESS_OPTIONS: OnceLock<Options> = OnceLock::new();

    pub fn run_dispatcher(process_options: Options) -> Result<(), windows_service::Error> {
        let _ = PROCESS_OPTIONS.set(process_options);
        service_dispatcher::start(SERVICE_NAME, ffi_service_main)
    }

    pub fn is_not_started_by_scm(error: &windows_service::Error) -> bool {
        match error {
            windows_service::Error::Winapi(io_error) => io_error.raw_os_error() == Some(1063),
            _ => false,
        }
    }

    fn service_main(arguments: Vec<OsString>) {
        if let Err(error) = run_service(arguments) {
            report_service_error(&error);
        }
    }

    /// Records a service startup/runtime error where an operator can find it
    /// even when the process has no console attached: an append-only file under
    /// the data directory (or TEMP as a fallback) and the Application event log.
    fn report_service_error(error: &str) {
        let timestamp_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_millis())
            .unwrap_or(0);
        let context = format!(
            "ProgramData={:?} HYPERDRIVEX_DATA_DIR={:?} cwd={:?}",
            std::env::var_os("ProgramData"),
            std::env::var_os("HYPERDRIVEX_DATA_DIR"),
            std::env::current_dir().ok()
        );

        let mut log_candidates = Vec::new();
        if let Some(program_data) = std::env::var_os("ProgramData") {
            if !program_data.is_empty() {
                log_candidates.push(
                    PathBuf::from(program_data)
                        .join("HyperDriveX")
                        .join("service-error.log"),
                );
            }
        }
        log_candidates.push(std::env::temp_dir().join("HyperDriveX-service-error.log"));
        for path in log_candidates {
            if let Some(parent) = path.parent() {
                if std::fs::create_dir_all(parent).is_err() {
                    continue;
                }
            }
            let Ok(mut file) = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&path)
            else {
                continue;
            };
            let _ = writeln!(file, "{timestamp_ms} error {error}");
            let _ = writeln!(file, "{timestamp_ms} context {context}");
            let _ = file.flush();
            break;
        }

        // SAFETY: both strings are NUL-terminated UTF-16 buffers that stay
        // alive for the duration of the calls. RegisterEventSourceW may return
        // NULL, in which case no event is reported; the file log above is
        // still attempted.
        unsafe {
            let source: Vec<u16> = "HyperDriveXService\0".encode_utf16().collect();
            let handle = RegisterEventSourceW(std::ptr::null(), source.as_ptr());
            if !handle.is_null() {
                let message = format!("HyperDriveXService error: {error}\0");
                let message_wide: Vec<u16> = message.encode_utf16().collect();
                let strings: [*const u16; 1] = [message_wide.as_ptr()];
                ReportEventW(
                    handle,
                    EVENTLOG_ERROR_TYPE,
                    0,
                    1001,
                    std::ptr::null_mut(),
                    1,
                    0,
                    strings.as_ptr(),
                    std::ptr::null_mut(),
                );
                DeregisterEventSource(handle);
            }
        }
    }

    fn run_service(arguments: Vec<OsString>) -> Result<(), String> {
        let (shutdown_tx, shutdown_rx) = mpsc::channel::<()>();
        let event_handler = move |control_event| -> ServiceControlHandlerResult {
            match control_event {
                ServiceControl::Stop | ServiceControl::Shutdown => {
                    let _ = shutdown_tx.send(());
                    ServiceControlHandlerResult::NoError
                }
                ServiceControl::Interrogate => ServiceControlHandlerResult::NoError,
                _ => ServiceControlHandlerResult::NotImplemented,
            }
        };
        let status_handle = service_control_handler::register(SERVICE_NAME, event_handler)
            .map_err(|error| format!("register service control handler: {error}"))?;
        let running_status = ServiceStatus {
            service_type: ServiceType::OWN_PROCESS,
            current_state: ServiceState::Running,
            controls_accepted: ServiceControlAccept::STOP | ServiceControlAccept::SHUTDOWN,
            exit_code: ServiceExitCode::Win32(0),
            checkpoint: 0,
            wait_hint: Duration::default(),
            process_id: None,
        };
        status_handle
            .set_service_status(running_status.clone())
            .map_err(|error| format!("report running status: {error}"))?;

        let outcome = parse_service_options(PROCESS_OPTIONS.get(), arguments).and_then(|options| {
            // Ensure the service always uses the SCM stop path even if the
            // CLI did not include --console.
            let stop = Arc::new(AtomicBool::new(false));
            run_until_stopped(&options, stop, Some(shutdown_rx), false)
        });

        let exit_code = match &outcome {
            Ok(()) => ServiceExitCode::Win32(0),
            Err(_) => ServiceExitCode::ServiceSpecific(1),
        };
        let stopped_status = ServiceStatus {
            current_state: ServiceState::Stopped,
            controls_accepted: ServiceControlAccept::empty(),
            exit_code,
            ..running_status
        };
        let _ = status_handle.set_service_status(stopped_status);
        outcome
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn args(values: &[&str]) -> Vec<OsString> {
        values.iter().map(OsString::from).collect()
    }

    #[test]
    fn scm_service_name_is_not_parsed_as_a_cli_option() {
        let options = Options::parse(scm_cli_arguments(args(&[SERVICE_NAME]))).unwrap();
        assert!(!options.console);
        assert!(!options.driver_bridge);
        assert!(options.data_dir.is_none());
        assert!(options.bind_addr.is_none());
    }

    #[test]
    fn scm_args_after_service_name_reach_cli_parser() {
        let options = Options::parse(scm_cli_arguments(args(&[
            SERVICE_NAME,
            "--driver-bridge",
            "--data-dir",
            "C:\\ProgramData\\HyperDriveX",
            "--bind-addr",
            "127.0.0.1:47610",
        ])))
        .unwrap();
        assert!(options.driver_bridge);
        assert_eq!(
            options.data_dir,
            Some(PathBuf::from("C:\\ProgramData\\HyperDriveX"))
        );
        assert_eq!(options.bind_addr.as_deref(), Some("127.0.0.1:47610"));
    }

    #[test]
    fn empty_service_arguments_keep_defaults() {
        let options = Options::parse(scm_cli_arguments(Vec::new())).unwrap();
        assert!(!options.console);
        assert!(!options.driver_bridge);
    }

    #[test]
    fn unknown_service_argument_is_still_rejected() {
        let error =
            Options::parse(scm_cli_arguments(args(&[SERVICE_NAME, "--bogus"]))).unwrap_err();
        assert_eq!(error, "unknown argument: --bogus");
    }

    #[test]
    fn service_mode_keeps_bin_path_options() {
        let process_options = Options {
            data_dir: Some(PathBuf::from("C:\\HyperDriveXData")),
            ..Options::default()
        };
        let options = parse_service_options(
            Some(&process_options),
            args(&[SERVICE_NAME, "--bind-addr", "127.0.0.1:55555"]),
        )
        .unwrap();
        assert_eq!(options.data_dir, Some(PathBuf::from("C:\\HyperDriveXData")));
        assert_eq!(options.bind_addr.as_deref(), Some("127.0.0.1:55555"));
    }

    #[test]
    fn start_service_argument_overrides_bin_path_option() {
        let process_options = Options {
            data_dir: Some(PathBuf::from("C:\\OldData")),
            ..Options::default()
        };
        let options = parse_service_options(
            Some(&process_options),
            args(&[SERVICE_NAME, "--data-dir", "C:\\NewData"]),
        )
        .unwrap();
        assert_eq!(options.data_dir, Some(PathBuf::from("C:\\NewData")));
    }
}
