//! Test-only virtual HyperDrive phone CLI.

#![forbid(unsafe_code)]

use std::env;
use std::ffi::OsString;
use std::io;
use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use hyperdrive_control_api::DEFAULT_CONTROL_ADDR;
use hyperdrive_virtual_phone::{
    auto_pair_and_connect, default_control_token_path, fetch_control_status, read_control_token,
    verify_remote_io, AutoPairOutcome, VerifyIoReport, VirtualPhone, VirtualPhoneConfig,
    VirtualPhonePaths, DEFAULT_ADVERTISE_HOST, DEFAULT_CHECKPOINT_BYTES, DEFAULT_DEVICE_NAME,
    DEFAULT_JOURNAL_BYTES, DEFAULT_PAIR_NAME,
};
use zeroize::Zeroizing;

const BANNER: &str = "HyperDrive X Virtual Phone (TEST ONLY)";
const MAX_AUTO_PAIR_WAIT_SECS: u64 = 3600;

struct CliOptions {
    data_dir: PathBuf,
    bind_addr: SocketAddr,
    advertise_host: String,
    capacity_blocks: u64,
    journal_bytes: u64,
    checkpoint_bytes: u64,
    plaintext: bool,
    read_only: bool,
    no_trim: bool,
    device_name: String,
    pair_name: String,
    no_auto_pair: bool,
    control_addr: String,
    service_data_dir: Option<PathBuf>,
    control_token_file: Option<PathBuf>,
    auto_pair_wait_secs: u64,
    verify_io: bool,
    run_seconds: Option<u64>,
    help: bool,
    version: bool,
}

impl CliOptions {
    fn defaults() -> Self {
        Self {
            data_dir: default_virtual_phone_dir(),
            bind_addr: SocketAddr::from(([0, 0, 0, 0], 0)),
            advertise_host: DEFAULT_ADVERTISE_HOST.to_owned(),
            capacity_blocks: VirtualPhoneConfig::capacity_blocks_from_mib(
                hyperdrive_virtual_phone::DEFAULT_CAPACITY_MIB,
            )
            .unwrap_or(1 << 20),
            journal_bytes: DEFAULT_JOURNAL_BYTES,
            checkpoint_bytes: DEFAULT_CHECKPOINT_BYTES,
            plaintext: false,
            read_only: false,
            no_trim: false,
            device_name: DEFAULT_DEVICE_NAME.to_owned(),
            pair_name: DEFAULT_PAIR_NAME.to_owned(),
            no_auto_pair: false,
            control_addr: DEFAULT_CONTROL_ADDR.to_owned(),
            service_data_dir: None,
            control_token_file: None,
            auto_pair_wait_secs: 5,
            verify_io: false,
            run_seconds: None,
            help: false,
            version: false,
        }
    }
}

fn main() {
    let exit_code = run();
    std::process::exit(exit_code);
}

fn run() -> i32 {
    let options = match parse_args(env::args_os().skip(1)) {
        Ok(options) => options,
        Err(error) => {
            eprintln!("error: {error}");
            eprintln!();
            eprintln!("Run with --help for usage.");
            return 2;
        }
    };
    if options.help {
        print!("{}", usage_text());
        return 0;
    }
    if options.version {
        println!("hyperdrive-virtual-phone {}", env!("CARGO_PKG_VERSION"));
        return 0;
    }

    let config = VirtualPhoneConfig {
        data_dir: options.data_dir.clone(),
        bind_addr: options.bind_addr,
        advertise_host: options.advertise_host.clone(),
        capacity_blocks: options.capacity_blocks,
        journal_bytes: options.journal_bytes,
        checkpoint_bytes: options.checkpoint_bytes,
        plaintext: options.plaintext,
        read_only: options.read_only,
        allow_trim: !options.no_trim,
        device_name: options.device_name.clone(),
        pair_name: options.pair_name.clone(),
    };
    if options.verify_io && !config.effective_allow_trim() {
        eprintln!("error: --verify-io requires TRIM; remove --read-only and/or --no-trim");
        return 2;
    }

    print_banner();
    let mut phone = match VirtualPhone::start(config) {
        Ok(phone) => phone,
        Err(error) => {
            eprintln!("error: {error}");
            return 1;
        }
    };
    print_info(&phone);

    let mut offer = match phone.issue_pairing_offer() {
        Ok(offer) => offer,
        Err(error) => {
            eprintln!("error: could not create pairing offer: {error}");
            let _ = phone.shutdown();
            return 1;
        }
    };
    println!();
    println!("Pairing offer (valid for about 120 s; refreshed automatically before expiry):");
    println!("  {}", offer.code());
    println!(
        "  saved to: {}",
        phone.paths().pairing_offer_file().display()
    );
    println!("  endpoint: {}", offer.endpoint);

    let mut baseline_pairings = phone.snapshot().total_pairings;
    let mut offer_active = true;
    let mut exit_code = 0;

    let stop = Arc::new(AtomicBool::new(false));
    spawn_stdin_watcher(Arc::clone(&stop));

    let token_path = match options.control_token_file.as_ref() {
        Some(path) => path.clone(),
        None => default_control_token_path(options.service_data_dir.as_deref()),
    };
    let token: Option<Zeroizing<String>> = if !options.no_auto_pair || options.verify_io {
        match read_control_token(&token_path) {
            Ok(token) => Some(token),
            Err(error) => {
                println!();
                println!("Control token unavailable: {error}");
                print_token_hint(&token_path);
                if options.verify_io {
                    println!("--verify-io will be skipped unless a token is available.");
                }
                None
            }
        }
    } else {
        None
    };

    let mut pending_verify = options.verify_io;
    if !options.no_auto_pair {
        match token.as_ref() {
            Some(token_value) => {
                println!();
                println!(
                    "Auto-pairing with the Windows service at {} ...",
                    options.control_addr
                );
                let wait = Duration::from_secs(options.auto_pair_wait_secs);
                match auto_pair_and_connect(
                    &options.control_addr,
                    token_value,
                    offer.code(),
                    &options.pair_name,
                    wait,
                ) {
                    Ok(outcome) => {
                        println!("Pairing and connection established.");
                        print_auto_outcome(&outcome);
                        sync_and_report(&mut phone, &mut exit_code);
                        if let Err(error) = phone.clear_pairing_offer() {
                            eprintln!("warning: could not clear pairing offer: {error}");
                        }
                        offer_active = false;
                        baseline_pairings = phone.snapshot().total_pairings;
                        if pending_verify {
                            pending_verify = false;
                            run_verify(&options.control_addr, token_value, &mut exit_code);
                        }
                    }
                    Err(error) => {
                        println!("Auto-pair failed: {error}");
                        let newly = match phone.sync_paired_clients() {
                            Ok(newly) => newly,
                            Err(sync_error) => {
                                eprintln!("error: could not persist paired clients: {sync_error}");
                                exit_code = 1;
                                Vec::new()
                            }
                        };
                        if !newly.is_empty() {
                            print_synced_fingerprints(&newly);
                        }
                        let snapshot = phone.snapshot();
                        if !newly.is_empty() || snapshot.total_pairings > baseline_pairings {
                            baseline_pairings = snapshot.total_pairings;
                            if let Err(clear_error) = phone.clear_pairing_offer() {
                                eprintln!("warning: could not clear pairing offer: {clear_error}");
                            }
                            offer_active = false;
                            println!("The phone was paired, but auto-connect did not complete.");
                            println!(
                                "Click \"Connect\" in the desktop app's \"Pair & Connect\" page."
                            );
                        } else {
                            println!("Falling back to manual pairing.");
                            print_manual_steps(phone.paths(), &token_path);
                        }
                    }
                }
            }
            None => {
                println!();
                println!("Auto-pair unavailable without a control token.");
                print_manual_steps(phone.paths(), &token_path);
            }
        }
    } else {
        println!();
        println!("Auto-pair disabled (--no-auto-pair).");
        print_manual_steps(phone.paths(), &token_path);
    }

    let started = Instant::now();
    let run_duration = options.run_seconds.map(Duration::from_secs);
    let mut last_status_poll: Option<Instant> = None;
    loop {
        if stop.load(Ordering::Acquire) {
            break;
        }
        if let Some(limit) = run_duration {
            if started.elapsed() >= limit {
                break;
            }
        }

        let newly = match phone.sync_paired_clients() {
            Ok(newly) => newly,
            Err(error) => {
                eprintln!("error: could not persist paired clients: {error}");
                exit_code = 1;
                Vec::new()
            }
        };
        if !newly.is_empty() {
            print_synced_fingerprints(&newly);
        }

        let snapshot = phone.snapshot();
        let pairing_accepted = !newly.is_empty() || snapshot.total_pairings > baseline_pairings;
        if pairing_accepted {
            baseline_pairings = snapshot.total_pairings;
            if offer_active {
                if let Err(error) = phone.clear_pairing_offer() {
                    eprintln!("warning: could not clear pairing offer: {error}");
                }
                offer_active = false;
                if newly.is_empty() {
                    println!("Pairing accepted: already-known client fingerprint.");
                }
                println!(
                    "Click \"Connect\" in the desktop app's \"Pair & Connect\" page if it is not connected yet."
                );
            }
        }

        if offer_active {
            match phone.offer_needs_refresh_now() {
                Ok(true) => match phone.issue_pairing_offer() {
                    Ok(refreshed) => {
                        offer = refreshed;
                        println!();
                        println!("Pairing offer refreshed (previous code is now invalid):");
                        println!("  {}", offer.code());
                        println!(
                            "  saved to: {} (endpoint {})",
                            phone.paths().pairing_offer_file().display(),
                            offer.endpoint
                        );
                    }
                    Err(error) => {
                        eprintln!("error: could not refresh pairing offer: {error}");
                        exit_code = 1;
                    }
                },
                Ok(false) => {}
                Err(error) => {
                    eprintln!("error: could not read the system clock: {error}");
                    exit_code = 1;
                }
            }
        }

        if pending_verify
            && last_status_poll.is_none_or(|instant| instant.elapsed() >= Duration::from_secs(1))
        {
            if let Some(token_value) = token.as_ref() {
                last_status_poll = Some(Instant::now());
                if let Ok(status) = fetch_control_status(&options.control_addr, token_value) {
                    if status.connection.is_some() {
                        pending_verify = false;
                        run_verify(&options.control_addr, token_value, &mut exit_code);
                    }
                }
            }
        }

        thread::sleep(Duration::from_millis(250));
    }

    if options.verify_io && pending_verify && exit_code == 0 {
        eprintln!("error: --verify-io was requested but no active connection was observed; verification did not run.");
        exit_code = 1;
    }
    if let Err(error) = phone.sync_paired_clients() {
        eprintln!("error: could not persist paired clients at shutdown: {error}");
        exit_code = 1;
    }
    if let Err(error) = phone.shutdown() {
        eprintln!("error during shutdown: {error}");
        exit_code = 1;
    }
    println!("Virtual phone stopped.");
    exit_code
}

fn parse_args(args: impl Iterator<Item = OsString>) -> Result<CliOptions, String> {
    let args: Vec<OsString> = args.collect();
    let mut options = CliOptions::defaults();
    let mut index = 0;
    let mut bind_addr_text = "0.0.0.0:0".to_owned();
    let mut port_override: Option<u16> = None;
    let mut capacity_mib: Option<u64> = None;

    while index < args.len() {
        let raw = args[index].clone();
        let flag = raw
            .to_str()
            .ok_or_else(|| format!("argument is not valid UTF-8: {}", raw.to_string_lossy()))?
            .to_owned();
        index += 1;
        match flag.as_str() {
            "-h" | "--help" => options.help = true,
            "-V" | "--version" => options.version = true,
            "--plaintext" => options.plaintext = true,
            "--read-only" => options.read_only = true,
            "--no-trim" => options.no_trim = true,
            "--no-auto-pair" => options.no_auto_pair = true,
            "--verify-io" => options.verify_io = true,
            "--data-dir" => {
                options.data_dir = PathBuf::from(next_value(&args, &mut index, &flag)?);
            }
            "--bind-addr" => {
                bind_addr_text = value_str(next_value(&args, &mut index, &flag)?, &flag)?;
            }
            "--port" => {
                let value = next_value(&args, &mut index, &flag)?;
                port_override = Some(parse_u16_value(value, &flag)?);
            }
            "--advertise-host" => {
                options.advertise_host = value_str(next_value(&args, &mut index, &flag)?, &flag)?;
            }
            "--capacity-mib" => {
                let value = next_value(&args, &mut index, &flag)?;
                capacity_mib = Some(parse_u64_value(value, &flag)?);
            }
            "--journal-bytes" => {
                let value = next_value(&args, &mut index, &flag)?;
                options.journal_bytes = parse_u64_value(value, &flag)?;
            }
            "--checkpoint-bytes" => {
                let value = next_value(&args, &mut index, &flag)?;
                options.checkpoint_bytes = parse_u64_value(value, &flag)?;
            }
            "--device-name" => {
                options.device_name = value_str(next_value(&args, &mut index, &flag)?, &flag)?;
            }
            "--pair-name" => {
                options.pair_name = value_str(next_value(&args, &mut index, &flag)?, &flag)?;
            }
            "--control-addr" => {
                options.control_addr = value_str(next_value(&args, &mut index, &flag)?, &flag)?;
            }
            "--service-data-dir" => {
                options.service_data_dir =
                    Some(PathBuf::from(next_value(&args, &mut index, &flag)?));
            }
            "--control-token-file" => {
                options.control_token_file =
                    Some(PathBuf::from(next_value(&args, &mut index, &flag)?));
            }
            "--auto-pair-wait-secs" => {
                let value = next_value(&args, &mut index, &flag)?;
                let seconds = parse_u64_value(value, &flag)?;
                if seconds > MAX_AUTO_PAIR_WAIT_SECS {
                    return Err(format!(
                        "{flag} must be at most {MAX_AUTO_PAIR_WAIT_SECS} seconds"
                    ));
                }
                options.auto_pair_wait_secs = seconds;
            }
            "--run-seconds" => {
                let value = next_value(&args, &mut index, &flag)?;
                options.run_seconds = Some(parse_u64_value(value, &flag)?);
            }
            other => {
                if other.starts_with('-') {
                    return Err(format!("unknown option: {other}"));
                }
                return Err(format!("unexpected positional argument: {other}"));
            }
        }
    }

    options.bind_addr = parse_bind_addr(&bind_addr_text, port_override)?;
    let mib = capacity_mib.unwrap_or(hyperdrive_virtual_phone::DEFAULT_CAPACITY_MIB);
    options.capacity_blocks =
        VirtualPhoneConfig::capacity_blocks_from_mib(mib).map_err(|error| error.to_string())?;
    Ok(options)
}

fn next_value(args: &[OsString], index: &mut usize, flag: &str) -> Result<OsString, String> {
    if *index >= args.len() {
        return Err(format!("{flag} requires a value"));
    }
    let value = args[*index].clone();
    *index += 1;
    Ok(value)
}

fn value_str(value: OsString, flag: &str) -> Result<String, String> {
    value
        .into_string()
        .map_err(|bad| format!("{flag} value is not valid UTF-8: {}", bad.to_string_lossy()))
}

fn parse_u64_value(value: OsString, flag: &str) -> Result<u64, String> {
    let text = value_str(value, flag)?;
    text.parse::<u64>()
        .map_err(|_| format!("{flag} expects a non-negative integer, got {text:?}"))
}

fn parse_u16_value(value: OsString, flag: &str) -> Result<u16, String> {
    let text = value_str(value, flag)?;
    text.parse::<u16>()
        .map_err(|_| format!("{flag} expects a port number 0..=65535, got {text:?}"))
}

fn parse_bind_addr(text: &str, port_override: Option<u16>) -> Result<SocketAddr, String> {
    if let Ok(address) = text.parse::<SocketAddr>() {
        return Ok(match port_override {
            Some(port) => SocketAddr::new(address.ip(), port),
            None => address,
        });
    }
    if let Ok(ip) = text.parse::<IpAddr>() {
        return Ok(SocketAddr::new(ip, port_override.unwrap_or(0)));
    }
    Err(format!(
        "--bind-addr must be an IP address or IP:port, got {text:?}"
    ))
}

fn default_virtual_phone_dir() -> PathBuf {
    if cfg!(windows) {
        if let Some(local) = env::var_os("LOCALAPPDATA") {
            if !local.is_empty() {
                return PathBuf::from(local).join("HyperDriveX-VirtualPhone");
            }
        }
    }
    env::temp_dir().join("HyperDriveX-VirtualPhone")
}

fn print_banner() {
    println!("{BANNER} v{}", env!("CARGO_PKG_VERSION"));
    println!("WARNING: file-backed identity/volume key are test-only custody, not Android Keystore/DPAPI.");
    println!("         Use this tool for local development/tests only; it does not replace real-phone/APK verification.");
}

fn print_info(phone: &VirtualPhone) {
    let info = phone.info();
    let snapshot = phone.snapshot();
    let format_description = if info.store_encrypted {
        format!(
            "format v{} (encrypted, key epoch {})",
            info.store_format_version,
            info.key_epoch
                .map_or_else(|| "unknown".to_owned(), |epoch| epoch.to_string())
        )
    } else {
        format!(
            "format v{} (plaintext, test-only)",
            info.store_format_version
        )
    };
    println!();
    println!("Data directory : {}", info.data_dir.display());
    println!(
        "Block store    : {} ({format_description})",
        info.store_path.display()
    );
    println!(
        "Device         : {} (model {}, serial {})",
        info.device_name, info.model, info.serial
    );
    println!(
        "Capacity       : {} blocks ({} MiB of 4096 byte blocks)",
        info.capacity_blocks,
        info.capacity_bytes / (1024 * 1024)
    );
    println!(
        "Geometry       : journal {} bytes, checkpoint {} bytes, max request {} blocks (geometry flags apply when creating a new store)",
        info.journal_bytes, info.checkpoint_bytes, info.max_request_blocks
    );
    println!(
        "Identity       : device id {}, fingerprint {}",
        info.device_id, info.server_fingerprint
    );
    println!(
        "Listener       : {} (advertised as {})",
        phone.config().bind_addr,
        info.endpoint
    );
    println!(
        "Policy         : {}, TRIM {}",
        if info.read_only {
            "read-only"
        } else {
            "read-write"
        },
        if info.trim_allowed {
            "enabled"
        } else {
            "disabled"
        }
    );
    println!(
        "Paired clients : {} loaded ({} persisted)",
        snapshot.paired_clients,
        phone.paired_fingerprints().len()
    );
    println!(
        "Recovery       : generation {}, recovered transactions {}, replayed {} bytes, tail discarded {}",
        info.recovery.generation,
        info.recovery.recovered_transactions,
        info.recovery.replayed_journal_bytes,
        info.recovery.journal_tail_discarded
    );
}

fn spawn_stdin_watcher(stop: Arc<AtomicBool>) {
    let _ = thread::Builder::new()
        .name("virtual-phone-stdin".to_owned())
        .spawn(move || {
            let stdin = io::stdin();
            let mut line = String::new();
            loop {
                line.clear();
                match stdin.read_line(&mut line) {
                    Ok(0) => break,
                    Ok(_) => {
                        let command = line.trim().to_ascii_lowercase();
                        if matches!(command.as_str(), "stop" | "quit" | "exit") {
                            stop.store(true, Ordering::Release);
                            break;
                        }
                    }
                    Err(_) => break,
                }
            }
        });
}

fn print_token_hint(token_path: &Path) {
    println!("  Control token looked up at: {}", token_path.display());
    println!("  Start hyperdrive-service in console mode with a loopback control address,");
    println!("  or pass --service-data-dir <SERVICE_DATA_DIR> / --control-token-file <PATH>.");
}

fn print_manual_steps(paths: &VirtualPhonePaths, token_path: &Path) {
    println!();
    println!("Manual pairing:");
    println!("  1. Open the HyperDrive X desktop app on Windows and go to \"Pair & Connect\".");
    println!(
        "  2. Under \"Pair a phone\", paste the pairing offer code shown above (also in {}).",
        paths.pairing_offer_file().display()
    );
    println!("  3. Click \"Pair phone\", then click \"Connect\" next to the paired virtual phone.");
    println!("The offer refreshes automatically before expiry while waiting for pairing.");
    println!(
        "For same-machine auto-pair, make sure the service token at {} is readable.",
        token_path.display()
    );
}

fn print_auto_outcome(outcome: &AutoPairOutcome) {
    println!(
        "  paired server : {} ({})",
        outcome.server.name, outcome.server.server_id
    );
    println!("  endpoint      : {}", outcome.server.endpoint);
    println!(
        "  connection    : session {}, state {}, endpoint {}",
        outcome.connection.session_id,
        outcome.connection.session_state,
        outcome.connection.endpoint
    );
    println!(
        "  remote disk   : {} blocks of {} bytes ({} allocated), max request {} blocks",
        outcome.connection.total_blocks,
        outcome.connection.block_size,
        outcome.connection.allocated_blocks,
        outcome.connection.max_request_blocks
    );
    println!(
        "  policy        : {}, TRIM {}",
        if outcome.connection.read_only {
            "read-only"
        } else {
            "read-write"
        },
        if outcome.connection.trim_allowed {
            "enabled"
        } else {
            "disabled"
        }
    );
    if let Some(last_connected) = outcome.server.last_connected_ms {
        println!("  last connected: Unix ms {last_connected}");
    }
}

fn sync_and_report(phone: &mut VirtualPhone, exit_code: &mut i32) {
    match phone.sync_paired_clients() {
        Ok(newly) => print_synced_fingerprints(&newly),
        Err(error) => {
            eprintln!("error: could not persist paired clients: {error}");
            *exit_code = 1;
        }
    }
}

fn print_synced_fingerprints(newly: &[[u8; 32]]) {
    for fingerprint in newly {
        println!(
            "Paired client fingerprint saved: {}",
            hex::encode(fingerprint)
        );
    }
}

fn run_verify(control_addr: &str, token: &str, exit_code: &mut i32) {
    match verify_remote_io(control_addr, token) {
        Ok(report) => print_verify_report(&report),
        Err(error) => {
            eprintln!("error: {error}");
            *exit_code = 1;
        }
    }
}

fn print_verify_report(report: &VerifyIoReport) {
    println!("Remote I/O verification passed:");
    println!("  LBA              : {}", report.lba);
    println!("  Block size       : {} bytes", report.block_size);
    println!(
        "  Write/readback   : {} block(s) matched after FUA write + flush (committed sequence {})",
        report.block_count, report.write_committed_sequence
    );
    println!(
        "  UNMAP            : {} block(s) unmapped; readback returned all zeros",
        report.unmapped_blocks
    );
}

fn usage_text() -> String {
    format!(
        "\
HyperDrive X Virtual Phone (TEST ONLY) v{version}

Usage: hyperdrive-virtual-phone [OPTIONS]

Runs a host-side, file-backed HyperDrive phone (pinned TLS 1.3, HDP server
host, journaled block store) for local tests without an Android phone.
File-backed identity/volume key are test-only custody, not Android
Keystore/DPAPI, and do not replace real-phone/APK verification.

Options:
  --data-dir <DIR>              Persistent state directory
                                (default: LOCALAPPDATA\\HyperDriveX-VirtualPhone
                                on Windows, otherwise a temp directory)
  --bind-addr <IP|IP:PORT>      Listener bind address (default: 0.0.0.0:0)
  --port <PORT>                 Listener port; overrides the port in --bind-addr
  --advertise-host <HOST>       Host placed in pairing offers (default: {advertise})
  --capacity-mib <N>            New-store capacity in MiB (default: {capacity_mib})
  --journal-bytes <N>           New-store journal bytes (default: {journal})
  --checkpoint-bytes <N>        New-store checkpoint bytes (default: {checkpoint})
  --plaintext                   Use a plaintext format-v1 store instead of the
                                default encrypted format-v2 store
  --read-only                   Advertise/serve the store read-only
  --no-trim                     Disable TRIM/UNMAP
  --device-name <NAME>          HDP device name (default: {device})
  --pair-name <NAME>            Name used for auto-pairing (default: {pair})
  --no-auto-pair                Skip control-API auto-pair; use desktop pairing
  --control-addr <ADDR>         Service control address (default: {control})
  --service-data-dir <DIR>      Service data directory for control.token lookup
  --control-token-file <PATH>   Explicit control.token file path
  --auto-pair-wait-secs <N>     Seconds to wait/retry service connect (default: 5)
  --verify-io                   After connecting, write/flush/read/unmap the last
                                block through the service control API
  --run-seconds <N>             Exit automatically after N seconds
  -h, --help                    Print this help
  -V, --version                 Print version

Interactive commands: type stop, quit, or exit and press Enter.
",
        version = env!("CARGO_PKG_VERSION"),
        advertise = DEFAULT_ADVERTISE_HOST,
        capacity_mib = hyperdrive_virtual_phone::DEFAULT_CAPACITY_MIB,
        journal = DEFAULT_JOURNAL_BYTES,
        checkpoint = DEFAULT_CHECKPOINT_BYTES,
        device = DEFAULT_DEVICE_NAME,
        pair = DEFAULT_PAIR_NAME,
        control = DEFAULT_CONTROL_ADDR,
    )
}
