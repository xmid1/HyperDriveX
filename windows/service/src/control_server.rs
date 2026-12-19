//! Loopback TCP control server for the desktop app and diagnostics.
//!
//! Each connection authenticates with the 64-character hex token stored in
//! `control.token` (constant-time comparison) before exchanging bounded
//! newline-delimited JSON [`ControlRequest`] / [`ControlResponse`] messages.

use std::fmt;
use std::io::{BufReader, BufWriter, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::Duration;

use hyperdrive_control_api::{
    read_json_line, read_json_message, write_json_line, ApiError, AuthRequest, AuthResponse,
    ControlRequest, ControlResponse, FramingError, MAX_AUTH_LINE_BYTES, MAX_CONTROL_LINE_BYTES,
};
use subtle::ConstantTimeEq;

use crate::error::ServiceError;
use crate::runtime::Runtime;

const ACCEPT_POLL_INTERVAL: Duration = Duration::from_millis(40);
const AUTH_TIMEOUT: Duration = Duration::from_secs(10);
const CONNECTION_TIMEOUT: Duration = Duration::from_secs(120);
const SERVICE_NAME: &str = "hyperdrive-service";

/// Running control listener.
pub struct ControlServer {
    bound_addr: SocketAddr,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl fmt::Debug for ControlServer {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ControlServer")
            .field("bound_addr", &self.bound_addr)
            .finish_non_exhaustive()
    }
}

impl ControlServer {
    /// Binds `addr` and starts the accept loop.
    ///
    /// The `stop` flag is shared with the caller; setting it to `true` makes
    /// the server stop accepting within about one poll interval.
    pub fn start(
        runtime: Arc<Runtime>,
        addr: SocketAddr,
        stop: Arc<AtomicBool>,
    ) -> Result<Self, ServiceError> {
        let listener = TcpListener::bind(addr)?;
        listener.set_nonblocking(true)?;
        let bound_addr = listener.local_addr()?;
        runtime.set_control_addr(bound_addr.to_string());
        let thread_stop = Arc::clone(&stop);
        let thread_runtime = Arc::clone(&runtime);
        let thread = thread::Builder::new()
            .name("hyperdrive-control".to_owned())
            .spawn(move || accept_loop(listener, thread_runtime, thread_stop))
            .map_err(|error| ServiceError::Internal(format!("spawn control thread: {error}")))?;
        runtime
            .logger()
            .info(format!("control API listening on {bound_addr}"));
        Ok(Self {
            bound_addr,
            stop,
            thread: Some(thread),
        })
    }

    #[must_use]
    pub fn bound_addr(&self) -> SocketAddr {
        self.bound_addr
    }

    /// Signals the accept loop to stop and waits for it to finish. Active
    /// client handler threads exit on their next read timeout or request.
    pub fn shutdown(mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for ControlServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn accept_loop(listener: TcpListener, runtime: Arc<Runtime>, stop: Arc<AtomicBool>) {
    while !stop.load(Ordering::SeqCst) {
        match listener.accept() {
            Ok((stream, peer)) => {
                // On Windows, sockets accepted from a non-blocking listener
                // inherit non-blocking mode; each client handler uses blocking
                // I/O with explicit timeouts.
                if let Err(error) = stream.set_nonblocking(false) {
                    runtime
                        .logger()
                        .warn(format!("control client {peer} setup failed: {error}"));
                    continue;
                }
                let client_runtime = Arc::clone(&runtime);
                let client_stop = Arc::clone(&stop);
                let spawned = thread::Builder::new()
                    .name("hyperdrive-control-client".to_owned())
                    .spawn(move || handle_connection(stream, client_runtime, client_stop));
                if let Err(error) = spawned {
                    runtime.logger().warn(format!(
                        "could not spawn handler for control client {peer}: {error}"
                    ));
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                thread::sleep(ACCEPT_POLL_INTERVAL);
            }
            Err(error) => {
                runtime
                    .logger()
                    .warn(format!("control accept error: {error}"));
                thread::sleep(ACCEPT_POLL_INTERVAL);
            }
        }
    }
}

fn handle_connection(stream: TcpStream, runtime: Arc<Runtime>, stop: Arc<AtomicBool>) {
    if let Err(error) = serve_connection(stream, &runtime, &stop) {
        match error {
            FramingError::ConnectionClosed => {}
            other => runtime
                .logger()
                .warn(format!("control client error: {other}")),
        }
    }
}

fn serve_connection(
    stream: TcpStream,
    runtime: &Runtime,
    stop: &AtomicBool,
) -> Result<(), FramingError> {
    let _ = stream.set_nodelay(true);
    let _ = stream.set_read_timeout(Some(AUTH_TIMEOUT));
    let _ = stream.set_write_timeout(Some(AUTH_TIMEOUT));
    let mut writer = BufWriter::new(stream.try_clone()?);
    let mut reader = BufReader::new(stream);

    let auth_bytes = read_json_line(&mut reader, MAX_AUTH_LINE_BYTES)?;
    let auth: AuthRequest = match serde_json::from_slice(&auth_bytes) {
        Ok(auth) => auth,
        Err(_) => {
            let response = AuthResponse {
                ok: false,
                service: None,
                version: None,
                error: Some("malformed authentication request".to_owned()),
            };
            let _ = write_json_line(&mut writer, &response);
            return Ok(());
        }
    };
    if !tokens_match(&auth.token, runtime.control_token()) {
        runtime.logger().warn("control authentication rejected");
        let response = AuthResponse {
            ok: false,
            service: None,
            version: None,
            error: Some("invalid control token".to_owned()),
        };
        let _ = write_json_line(&mut writer, &response);
        return Ok(());
    }
    let accepted = AuthResponse {
        ok: true,
        service: Some(SERVICE_NAME.to_owned()),
        version: Some(env!("CARGO_PKG_VERSION").to_owned()),
        error: None,
    };
    write_json_line(&mut writer, &accepted)?;

    let _ = reader.get_ref().set_read_timeout(Some(CONNECTION_TIMEOUT));
    let _ = writer.get_ref().set_write_timeout(Some(CONNECTION_TIMEOUT));

    while !stop.load(Ordering::SeqCst) {
        let line = match read_json_line(&mut reader, MAX_CONTROL_LINE_BYTES) {
            Ok(line) => line,
            Err(FramingError::ConnectionClosed) => return Ok(()),
            Err(FramingError::LineTooLarge(limit)) => {
                let response = ControlResponse {
                    id: 0,
                    ok: false,
                    result: None,
                    error: Some(ApiError::new(
                        "invalid_request",
                        format!("control request exceeds {limit} bytes"),
                    )),
                };
                let _ = write_json_line(&mut writer, &response);
                return Ok(());
            }
            Err(other) => return Err(other),
        };
        let request: ControlRequest = match serde_json::from_slice(&line) {
            Ok(request) => request,
            Err(error) => {
                let response = ControlResponse {
                    id: 0,
                    ok: false,
                    result: None,
                    error: Some(ApiError::new(
                        "invalid_request",
                        format!("malformed control request: {error}"),
                    )),
                };
                write_json_line(&mut writer, &response)?;
                continue;
            }
        };
        let response = match runtime.execute_command(request.command) {
            Ok(result) => ControlResponse {
                id: request.id,
                ok: true,
                result: Some(result),
                error: None,
            },
            Err(error) => {
                if error.code() != "wrong_credentials" && error.code() != "invalid_request" {
                    runtime
                        .logger()
                        .warn(format!("control command failed: {}", error.code()));
                }
                ControlResponse {
                    id: request.id,
                    ok: false,
                    result: None,
                    error: Some(error.to_api_error()),
                }
            }
        };
        write_json_line(&mut writer, &response)?;
        writer.flush()?;
    }
    Ok(())
}

fn tokens_match(provided: &str, expected: &str) -> bool {
    let provided = provided.trim().as_bytes();
    let expected = expected.as_bytes();
    if provided.len() != expected.len() {
        return false;
    }
    bool::from(provided.ct_eq(expected))
}

// Keep `read_json_message` referenced for typed framing in tests/diagnostics.
#[allow(dead_code)]
fn _assert_typed_reader<R: std::io::BufRead, T: serde::de::DeserializeOwned>(
    reader: &mut R,
) -> Result<T, FramingError> {
    read_json_message(reader, MAX_AUTH_LINE_BYTES)
}
