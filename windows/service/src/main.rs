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
        let mut iter = arguments.into_iter();
        while let Some(argument) = iter.next() {
            let text = argument.to_string_lossy();
            match text.as_ref() {
                "--console" => options.console = true,
                "--driver-bridge" => options.driver_bridge = true,
                "--help" | "-h" => options.help = true,
                "--version" | "-V" => options.version = true,
                "--data-dir" => {
                    let value = iter
                        .next()
                        .ok_or_else(|| "--data-dir requires a path".to_owned())?;
                    options.data_dir = Some(PathBuf::from(value));
                }
                "--bind-addr" => {
                    let value = iter
                        .next()
                        .ok_or_else(|| "--bind-addr requires an address".to_owned())?;
                    options.bind_addr = Some(value.to_string_lossy().into_owned());
                }
                "--iscsi" => options.iscsi = true,
                "--iscsi-bind" => {
                    let value = iter
                        .next()
                        .ok_or_else(|| "--iscsi-bind requires an address".to_owned())?;
                    options.iscsi_bind_addr = Some(value.to_string_lossy().into_owned());
                }
                "--run-seconds" => {
                    let value = iter
                        .next()
                        .ok_or_else(|| "--run-seconds requires a number".to_owned())?;
                    let seconds = value
                        .to_string_lossy()
                        .parse::<u64>()
                        .map_err(|_| "--run-seconds must be a nonnegative integer".to_owned())?;
                    options.run_seconds = Some(seconds);
                }
                other => return Err(format!("unknown argument: {other}")),
            }
        }
        Ok(options)
    }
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
            match windows_host::run_dispatcher() {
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
        .map_err(|error| format!("create data directory: {error}"))?;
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
    use windows_service::service::{
        ServiceControl, ServiceControlAccept, ServiceExitCode, ServiceState, ServiceStatus,
        ServiceType,
    };
    use windows_service::service_control_handler::{self, ServiceControlHandlerResult};
    use windows_service::{define_windows_service, service_dispatcher};

    define_windows_service!(ffi_service_main, service_main);

    pub fn run_dispatcher() -> Result<(), windows_service::Error> {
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
            // Best-effort diagnostic; the SCM status update below records the
            // failure exit code.
            eprintln!("hyperdrive-service error: {error}");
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

        let outcome = Options::parse(arguments).and_then(|options| {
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
