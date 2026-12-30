//! Windows user-mode bridge to the HyperDrive Storport virtual miniport.
//!
//! HyperDriveVmd is a root-enumerated Storport virtual miniport: it has no
//! custom control device, and Storport forwards
//! `IOCTL_MINIPORT_PROCESS_SERVICE_IRP` to the miniport's service callback.
//! The bridge locates the device through SetupAPI by matching
//! [`HDX_HARDWARE_ID`] in `SPDRP_HARDWAREID`, opens its
//! `\\?\GLOBALROOT\Device\...` path, configures the virtual disk from the
//! active HDP connection, and repeatedly pulls `HDX_CMD_GET_PENDING_REQUEST`
//! packets, executes them through [`Runtime::execute_driver_packet`], and
//! completes them with `HDX_CMD_COMPLETE_REQUEST`.
//!
//! This module is only compiled on Windows. It requires the driver to be
//! installed and running; discovery or open failures are reported as ordinary
//! errors (a missing device maps to `ERROR_FILE_NOT_FOUND`).

#![allow(unsafe_code)]

use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use hyperdrive_windows_abi::{
    decode_ioctl_response, encode_ioctl_request, AbiError, HdxDeviceConfig, HdxDeviceState,
    HdxVersionInfo, HDX_CMD_COMPLETE_REQUEST, HDX_CMD_CONFIGURE_DEVICE,
    HDX_CMD_GET_PENDING_REQUEST, HDX_CMD_GET_VERSION, HDX_CMD_QUERY_DEVICE_STATE,
    HDX_GET_REQUEST_BUFFER_SIZE, HDX_GLOBALROOT_PREFIX, HDX_HARDWARE_ID, HDX_IOCTL_ENVELOPE_SIZE,
    HDX_PACKET_HEADER_SIZE, HDX_SERVICE_IOCTL,
};
use windows_sys::core::GUID;
use windows_sys::Win32::Devices::DeviceAndDriverInstallation::{
    SetupDiDestroyDeviceInfoList, SetupDiEnumDeviceInfo, SetupDiGetClassDevsW,
    SetupDiGetDeviceRegistryPropertyW, DIGCF_ALLCLASSES, DIGCF_PRESENT, HDEVINFO, SPDRP_HARDWAREID,
    SPDRP_PHYSICAL_DEVICE_OBJECT_NAME, SP_DEVINFO_DATA,
};
use windows_sys::Win32::Foundation::{
    CloseHandle, GetLastError, ERROR_FILE_NOT_FOUND, ERROR_INSUFFICIENT_BUFFER, ERROR_INVALID_DATA,
    ERROR_NOT_FOUND, ERROR_NO_MORE_ITEMS, GENERIC_READ, GENERIC_WRITE, HANDLE,
    INVALID_HANDLE_VALUE,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
};
use windows_sys::Win32::System::IO::DeviceIoControl;

use crate::runtime::Runtime;

/// `SetupDiGetClassDevsW` returns `INVALID_HANDLE_VALUE` (`-1`) on failure.
const INVALID_DEVICE_INFO_SET: HDEVINFO = -1;
/// Upper bound for a single device registry property buffer.
const MAX_DEVICE_PROPERTY_BYTES: usize = 65_536;
/// Normal idle poll interval when Gaming Mode is off or no phone is connected.
const IDLE_POLL_INTERVAL: Duration = Duration::from_millis(5);
/// Requested idle poll interval when Gaming Mode is on and a phone is
/// connected. This is a cooperative sleep, not a busy spin; the actual wake
/// granularity still depends on Windows timer resolution.
const GAMING_IDLE_POLL_INTERVAL: Duration = Duration::from_millis(1);
const STATE_POLL_INTERVAL: Duration = Duration::from_millis(250);
const OPEN_RETRY_INTERVAL: Duration = Duration::from_millis(1000);

/// Chooses the idle poll sleep interval for the current Gaming Mode and
/// connection state. Gaming Mode only shortens the requested sleep from 5 ms
/// to 1 ms while a phone is connected; it never busy-spins a CPU core.
fn idle_poll_interval(gaming_mode: bool, connected: bool) -> Duration {
    if gaming_mode && connected {
        GAMING_IDLE_POLL_INTERVAL
    } else {
        IDLE_POLL_INTERVAL
    }
}

/// Errors from the kernel driver IOCTL bridge.
#[derive(Debug)]
pub enum DriverIoctlError {
    Windows(u32),
    Protocol(String),
    InvalidHandle,
}

impl DriverIoctlError {
    fn last_error() -> Self {
        Self::Windows(last_error_code())
    }

    #[must_use]
    pub fn windows_code(&self) -> Option<u32> {
        match self {
            Self::Windows(code) => Some(*code),
            _ => None,
        }
    }
}

impl fmt::Display for DriverIoctlError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Windows(code) => write!(formatter, "Windows IOCTL error {code}"),
            Self::Protocol(message) => write!(formatter, "driver protocol error: {message}"),
            Self::InvalidHandle => formatter.write_str("invalid driver device handle"),
        }
    }
}

impl std::error::Error for DriverIoctlError {}

fn last_error_code() -> u32 {
    // SAFETY: GetLastError has no preconditions.
    unsafe { GetLastError() }
}

fn protocol_error(error: AbiError) -> DriverIoctlError {
    DriverIoctlError::Protocol(error.to_string())
}

fn zero_guid() -> GUID {
    GUID {
        data1: 0,
        data2: 0,
        data3: 0,
        data4: [0; 8],
    }
}

fn zeroed_device_info() -> SP_DEVINFO_DATA {
    SP_DEVINFO_DATA {
        cbSize: std::mem::size_of::<SP_DEVINFO_DATA>() as u32,
        ClassGuid: zero_guid(),
        DevInst: 0,
        Reserved: 0,
    }
}

/// Reads a device registry property into a zero-padded byte buffer.
///
/// The returned buffer may contain trailing zeros past the property data;
/// callers parse NUL-terminated UTF-16 data out of it.
fn read_device_property(
    set: HDEVINFO,
    info: &SP_DEVINFO_DATA,
    property: u32,
) -> Result<Vec<u8>, DriverIoctlError> {
    let mut buffer = vec![0_u8; 512];
    loop {
        let mut required = 0_u32;
        let buffer_len = u32::try_from(buffer.len())
            .map_err(|_| DriverIoctlError::Protocol("device property too large".to_owned()))?;
        // SAFETY: `set` and `info` are valid; `buffer` is writable for
        // `buffer_len` bytes; `required` is a valid out parameter and the
        // registry data type output is optional.
        let ok = unsafe {
            SetupDiGetDeviceRegistryPropertyW(
                set,
                info,
                property,
                std::ptr::null_mut(),
                buffer.as_mut_ptr(),
                buffer_len,
                &mut required,
            )
        };
        if ok != 0 {
            return Ok(buffer);
        }
        let code = last_error_code();
        if code == ERROR_INSUFFICIENT_BUFFER {
            let needed = usize::try_from(required).unwrap_or(usize::MAX);
            if needed <= buffer.len() || needed > MAX_DEVICE_PROPERTY_BYTES {
                return Err(DriverIoctlError::Protocol(format!(
                    "device property {property} has unusable size {required}"
                )));
            }
            buffer.resize(needed, 0);
            continue;
        }
        return Err(DriverIoctlError::Windows(code));
    }
}

fn utf16_units(buffer: &[u8]) -> impl Iterator<Item = u16> + '_ {
    buffer
        .chunks_exact(2)
        .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
}

fn nul_terminated_utf16(buffer: &[u8]) -> Vec<u16> {
    utf16_units(buffer).take_while(|unit| *unit != 0).collect()
}

fn fold_ascii(unit: u16) -> u16 {
    if (u16::from(b'a')..=u16::from(b'z')).contains(&unit) {
        unit - 32
    } else {
        unit
    }
}

fn eq_ignore_ascii_case(left: &[u16], right: &[u16]) -> bool {
    left.len() == right.len()
        && left
            .iter()
            .zip(right)
            .all(|(a, b)| fold_ascii(*a) == fold_ascii(*b))
}

fn multi_sz_contains(buffer: &[u8], expected: &[u16]) -> bool {
    let units: Vec<u16> = utf16_units(buffer).collect();
    units
        .split(|unit| *unit == 0)
        .any(|entry| !entry.is_empty() && eq_ignore_ascii_case(entry, expected))
}

fn find_device_path_in_set(set: HDEVINFO) -> Result<Vec<u16>, DriverIoctlError> {
    let expected_id: Vec<u16> = HDX_HARDWARE_ID.encode_utf16().collect();
    let mut index = 0_u32;
    loop {
        let mut info = zeroed_device_info();
        // SAFETY: `set` is a valid device information set and `info` is a
        // properly sized SP_DEVINFO_DATA initialized for this call.
        let ok = unsafe { SetupDiEnumDeviceInfo(set, index, &mut info) };
        if ok == 0 {
            let code = last_error_code();
            if code == ERROR_NO_MORE_ITEMS {
                // Match WinSpd: a missing device is reported as file-not-found.
                return Err(DriverIoctlError::Windows(ERROR_FILE_NOT_FOUND));
            }
            return Err(DriverIoctlError::Windows(code));
        }
        index = index.saturating_add(1);

        let hardware_id = match read_device_property(set, &info, SPDRP_HARDWAREID) {
            Ok(value) => value,
            // Some devices do not expose a hardware ID list; skip them.
            Err(DriverIoctlError::Windows(code))
                if code == ERROR_INVALID_DATA || code == ERROR_NOT_FOUND =>
            {
                continue;
            }
            Err(error) => return Err(error),
        };
        if !multi_sz_contains(&hardware_id, &expected_id) {
            continue;
        }

        let object_name = read_device_property(set, &info, SPDRP_PHYSICAL_DEVICE_OBJECT_NAME)?;
        let name = nul_terminated_utf16(&object_name);
        if name.is_empty() {
            return Err(DriverIoctlError::Protocol(format!(
                "device {HDX_HARDWARE_ID} has an empty physical device object name"
            )));
        }
        let mut path: Vec<u16> = HDX_GLOBALROOT_PREFIX.encode_utf16().collect();
        path.extend_from_slice(&name);
        path.push(0);
        return Ok(path);
    }
}

/// Locates the `ROOT\HYPERDRIVEVMD` adapter device and returns a
/// NUL-terminated `\\?\GLOBALROOT\Device\...` path for `CreateFileW`.
fn find_device_path() -> Result<Vec<u16>, DriverIoctlError> {
    // SAFETY: SetupDiGetClassDevsW accepts NULL class GUID, enumerator, and
    // parent window when DIGCF_ALLCLASSES | DIGCF_PRESENT are specified.
    let set = unsafe {
        SetupDiGetClassDevsW(
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null_mut(),
            DIGCF_ALLCLASSES | DIGCF_PRESENT,
        )
    };
    if set == INVALID_DEVICE_INFO_SET {
        return Err(DriverIoctlError::last_error());
    }
    let result = find_device_path_in_set(set);
    // SAFETY: `set` was returned by SetupDiGetClassDevsW and is destroyed once.
    unsafe {
        SetupDiDestroyDeviceInfoList(set);
    }
    result
}

/// Open handle to the HyperDriveVmd root-enumerated adapter device.
#[derive(Debug)]
pub struct DriverBridge {
    handle: HANDLE,
}

// The handle is an owned kernel handle and is only used from one thread at a
// time by the bridge loop.
unsafe impl Send for DriverBridge {}

impl DriverBridge {
    /// Locates `ROOT\HYPERDRIVEVMD` and opens its GLOBALROOT device path for
    /// synchronous IOCTLs.
    pub fn open() -> Result<Self, DriverIoctlError> {
        let path = find_device_path()?;
        // SAFETY: `path` is a NUL-terminated UTF-16 string that outlives the
        // call; the security attributes and template handle are null.
        let handle = unsafe {
            CreateFileW(
                path.as_ptr(),
                GENERIC_READ | GENERIC_WRITE,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                std::ptr::null(),
                OPEN_EXISTING,
                0,
                std::ptr::null_mut(),
            )
        };
        if handle == INVALID_HANDLE_VALUE || handle.is_null() {
            return Err(DriverIoctlError::last_error());
        }
        Ok(Self { handle })
    }

    fn ioctl(&self, code: u32, input: &[u8], output: &mut [u8]) -> Result<usize, DriverIoctlError> {
        if self.handle == INVALID_HANDLE_VALUE || self.handle.is_null() {
            return Err(DriverIoctlError::InvalidHandle);
        }
        let input_len = u32::try_from(input.len())
            .map_err(|_| DriverIoctlError::Protocol("input buffer too large".to_owned()))?;
        let output_len = u32::try_from(output.len())
            .map_err(|_| DriverIoctlError::Protocol("output buffer too large".to_owned()))?;
        let input_ptr = if input.is_empty() {
            std::ptr::null()
        } else {
            input.as_ptr().cast()
        };
        let output_ptr = if output.is_empty() {
            std::ptr::null_mut()
        } else {
            output.as_mut_ptr().cast()
        };
        let mut returned = 0_u32;
        // SAFETY: the input and output buffers are valid for the duration of
        // the synchronous DeviceIoControl call and their lengths are passed
        // accurately; `returned` is a valid out pointer.
        let result = unsafe {
            DeviceIoControl(
                self.handle,
                code,
                input_ptr,
                input_len,
                output_ptr,
                output_len,
                &mut returned,
                std::ptr::null_mut(),
            )
        };
        if result == 0 {
            return Err(DriverIoctlError::last_error());
        }
        Ok(returned as usize)
    }

    fn transact(
        &self,
        command: u32,
        payload: &[u8],
        output: &mut [u8],
    ) -> Result<usize, DriverIoctlError> {
        let input = encode_ioctl_request(command, payload);
        self.ioctl(HDX_SERVICE_IOCTL, &input, output)
    }

    /// Queries the driver ABI version descriptor.
    pub fn get_version(&self) -> Result<HdxVersionInfo, DriverIoctlError> {
        let mut output = [0_u8; HDX_IOCTL_ENVELOPE_SIZE + 40];
        let returned = self.transact(HDX_CMD_GET_VERSION, &[], &mut output)?;
        let payload = decode_response(HDX_CMD_GET_VERSION, &output, returned)?;
        HdxVersionInfo::decode(payload)
            .map_err(|error| DriverIoctlError::Protocol(format!("decode version: {error}")))
    }

    /// Queries current device state and counters.
    pub fn query_state(&self) -> Result<HdxDeviceState, DriverIoctlError> {
        let mut output = [0_u8; HDX_IOCTL_ENVELOPE_SIZE + 64];
        let returned = self.transact(HDX_CMD_QUERY_DEVICE_STATE, &[], &mut output)?;
        let payload = decode_response(HDX_CMD_QUERY_DEVICE_STATE, &output, returned)?;
        HdxDeviceState::decode(payload)
            .map_err(|error| DriverIoctlError::Protocol(format!("decode state: {error}")))
    }

    /// Sends geometry and identity configuration to the driver.
    pub fn configure(&self, config: &HdxDeviceConfig) -> Result<(), DriverIoctlError> {
        config
            .validate()
            .map_err(|error| DriverIoctlError::Protocol(format!("invalid config: {error}")))?;
        let payload = config.encode();
        let mut output = [0_u8; HDX_IOCTL_ENVELOPE_SIZE];
        let returned = self.transact(HDX_CMD_CONFIGURE_DEVICE, &payload, &mut output)?;
        decode_response(HDX_CMD_CONFIGURE_DEVICE, &output, returned)?;
        Ok(())
    }

    /// Fetches the next pending request packet into `output`, or `None` when
    /// the queue is empty.
    ///
    /// The returned slice borrows `output`; callers reuse one buffer instead
    /// of allocating a 1 MiB vector on every poll.
    pub fn get_pending_into<'a>(
        &self,
        output: &'a mut [u8],
    ) -> Result<Option<&'a [u8]>, DriverIoctlError> {
        match self.transact(HDX_CMD_GET_PENDING_REQUEST, &[], output) {
            Ok(0) => Ok(None),
            Ok(returned) => {
                let payload = decode_response(HDX_CMD_GET_PENDING_REQUEST, output, returned)?;
                if payload.is_empty() {
                    Ok(None)
                } else {
                    Ok(Some(payload))
                }
            }
            Err(DriverIoctlError::Windows(ERROR_NO_MORE_ITEMS)) => Ok(None),
            Err(other) => Err(other),
        }
    }

    /// Fetches the next pending request packet, or `None` when the queue is
    /// empty. Convenience wrapper that allocates a fresh output buffer; the
    /// bridge loop uses [`Self::get_pending_into`] with a reused buffer.
    pub fn get_pending_request(&self) -> Result<Option<Vec<u8>>, DriverIoctlError> {
        let mut output = vec![0_u8; HDX_GET_REQUEST_BUFFER_SIZE];
        Ok(self.get_pending_into(&mut output)?.map(<[u8]>::to_vec))
    }

    /// Completes a previously fetched request with a completion packet.
    pub fn complete_request(&self, packet: &[u8]) -> Result<(), DriverIoctlError> {
        if packet.len() < HDX_PACKET_HEADER_SIZE {
            return Err(DriverIoctlError::Protocol(
                "completion packet is shorter than the ABI header".to_owned(),
            ));
        }
        let mut output = [0_u8; HDX_IOCTL_ENVELOPE_SIZE];
        let returned = self.transact(HDX_CMD_COMPLETE_REQUEST, packet, &mut output)?;
        decode_response(HDX_CMD_COMPLETE_REQUEST, &output, returned)?;
        Ok(())
    }
}

fn decode_response(
    command: u32,
    output: &[u8],
    returned: usize,
) -> Result<&[u8], DriverIoctlError> {
    let bytes = output.get(..returned).ok_or_else(|| {
        DriverIoctlError::Protocol(format!(
            "driver returned {returned} bytes for a {}-byte buffer",
            output.len()
        ))
    })?;
    let (_, payload) = decode_ioctl_response(command, bytes).map_err(protocol_error)?;
    Ok(payload)
}

impl Drop for DriverBridge {
    fn drop(&mut self) {
        if self.handle != INVALID_HANDLE_VALUE && !self.handle.is_null() {
            // SAFETY: the handle is owned by this value and closed once.
            unsafe {
                CloseHandle(self.handle);
            }
        }
    }
}

/// Runs the driver bridge loop until `stop` is set.
///
/// If the driver device is not present, the loop retries periodically and
/// logs at most one warning per open attempt interval. The loop is designed to
/// run on a dedicated background thread of the service.
///
/// The loop reuses one `HDX_GET_REQUEST_BUFFER_SIZE` output buffer for all
/// `GET_PENDING_REQUEST` calls, samples `QUERY_DEVICE_STATE` at most every
/// `STATE_POLL_INTERVAL` while idle, and publishes open/error/counter state to
/// the runtime so the control API can report it.
///
/// When Gaming Mode is enabled and a phone is connected, the idle poll sleeps
/// for the shorter requested `GAMING_IDLE_POLL_INTERVAL` (1 ms) instead of
/// `IDLE_POLL_INTERVAL` (5 ms). The thread stays cooperative and consumes
/// almost no CPU while idle; the actual sleep granularity depends on Windows
/// timer resolution, so no exact latency is promised.
pub fn run_bridge_loop(runtime: &Runtime, stop: &AtomicBool) {
    let mut bridge: Option<DriverBridge> = None;
    let mut last_config: Option<HdxDeviceConfig> = None;
    let mut last_open_error: Option<u32> = None;
    let mut configured = false;
    let mut buffer = vec![0_u8; HDX_GET_REQUEST_BUFFER_SIZE];
    let mut last_state_poll: Option<Instant> = None;

    runtime.logger().info("driver bridge loop starting");

    while !stop.load(Ordering::SeqCst) {
        if bridge.is_none() {
            match DriverBridge::open() {
                Ok(opened) => match opened.get_version() {
                    Ok(version) => {
                        runtime.logger().info(format!(
                            "opened driver {} (ABI v{}, driver {}.{}.{}, max {} blocks, {} in flight, capabilities 0x{:X})",
                            HDX_HARDWARE_ID,
                            version.abi_version,
                            version.driver_version_major,
                            version.driver_version_minor,
                            version.driver_version_patch,
                            version.max_request_blocks,
                            version.max_inflight,
                            version.capabilities
                        ));
                        runtime.record_driver_bridge_opened(&version);
                        bridge = Some(opened);
                        last_config = None;
                        last_state_poll = None;
                        last_open_error = None;
                    }
                    Err(error) => {
                        let message = format!("driver version query failed: {error}");
                        runtime.logger().warn(message.clone());
                        runtime.record_driver_bridge_error(message);
                        runtime.set_driver_bridge_active(false);
                        thread::sleep(OPEN_RETRY_INTERVAL);
                        continue;
                    }
                },
                Err(error) => {
                    let code = error.windows_code();
                    if last_open_error != code {
                        runtime.logger().warn(format!(
                            "driver device {HDX_HARDWARE_ID} unavailable: {error}; will retry"
                        ));
                        last_open_error = code;
                    }
                    runtime.record_driver_bridge_error(format!(
                        "driver device {HDX_HARDWARE_ID} unavailable: {error}"
                    ));
                    runtime.set_driver_bridge_active(false);
                    thread::sleep(OPEN_RETRY_INTERVAL);
                    continue;
                }
            }
        }

        let Some(active_bridge) = bridge.as_ref() else {
            continue;
        };

        // Reconfigure when the active connection geometry changes.
        let desired = runtime.driver_config();
        if desired != last_config {
            if let Some(config) = desired {
                match active_bridge.configure(&config) {
                    Ok(()) => {
                        runtime.logger().info(format!(
                            "configured driver: {} blocks, read_only={}",
                            config.capacity_blocks,
                            config.flags & hyperdrive_windows_abi::HDX_CONFIG_FLAG_READ_ONLY != 0
                        ));
                        last_config = Some(config);
                        configured = true;
                    }
                    Err(error) => {
                        let message = format!("driver configuration failed: {error}; reopening");
                        runtime.logger().warn(message.clone());
                        runtime.record_driver_bridge_error(message);
                        runtime.set_driver_bridge_active(false);
                        bridge = None;
                        configured = false;
                        thread::sleep(OPEN_RETRY_INTERVAL);
                        continue;
                    }
                }
            } else if configured {
                // Disconnected: keep the last geometry (the driver keeps
                // reporting NOT_CONNECTED) but clear the pending config so a
                // reconnect pushes fresh geometry.
                last_config = None;
            }
        }

        match active_bridge.get_pending_into(&mut buffer) {
            Ok(Some(packet)) => {
                let outcome = runtime.execute_driver_packet(packet);
                match outcome {
                    Ok(completion) => {
                        if let Err(error) = active_bridge.complete_request(&completion) {
                            let message = format!("driver completion failed: {error}; reopening");
                            runtime.logger().warn(message.clone());
                            runtime.record_driver_bridge_error(message);
                            runtime.set_driver_bridge_active(false);
                            bridge = None;
                            configured = false;
                            thread::sleep(OPEN_RETRY_INTERVAL);
                        }
                    }
                    Err(error) => {
                        // Packets shorter than 16 bytes or carrying request ID
                        // 0 cannot be matched to a driver slot; truncated
                        // packets that still expose a nonzero ID are already
                        // converted to INVALID_REQUEST completions by the
                        // executor. Our driver never emits unprocessable
                        // packets; log and keep polling.
                        let message =
                            format!("driver request packet could not be processed: {error}");
                        runtime.logger().warn(message.clone());
                        runtime.record_driver_bridge_error(message);
                    }
                }
            }
            Ok(None) => {
                let now = Instant::now();
                let poll_state = last_state_poll
                    .is_none_or(|last| now.duration_since(last) >= STATE_POLL_INTERVAL);
                if poll_state {
                    last_state_poll = Some(now);
                    match active_bridge.query_state() {
                        Ok(state) => {
                            runtime.record_driver_bridge_state(&state);
                            runtime.set_driver_bridge_active(true);
                        }
                        Err(error) => {
                            let message = format!("driver state query failed: {error}; reopening");
                            runtime.logger().warn(message.clone());
                            runtime.record_driver_bridge_error(message);
                            runtime.set_driver_bridge_active(false);
                            bridge = None;
                            configured = false;
                            thread::sleep(OPEN_RETRY_INTERVAL);
                            continue;
                        }
                    }
                }
                let interval = idle_poll_interval(runtime.gaming_mode(), runtime.is_connected());
                thread::sleep(interval);
            }
            Err(error) => {
                let message = format!("driver request fetch failed: {error}; reopening");
                runtime.logger().warn(message.clone());
                runtime.record_driver_bridge_error(message);
                runtime.set_driver_bridge_active(false);
                bridge = None;
                configured = false;
                thread::sleep(OPEN_RETRY_INTERVAL);
            }
        }
    }

    runtime.set_driver_bridge_active(false);
    runtime.logger().info("driver bridge loop stopped");
}

/// Spawns the driver bridge loop on a background thread.
pub fn spawn_bridge_loop(
    runtime: Arc<Runtime>,
    stop: Arc<AtomicBool>,
) -> std::io::Result<thread::JoinHandle<()>> {
    thread::Builder::new()
        .name("hyperdrive-driver-bridge".to_owned())
        .spawn(move || run_bridge_loop(&runtime, &stop))
}

/// Converts an ABI error into a loggable string.
#[must_use]
pub fn describe_abi_error(error: &AbiError) -> String {
    error.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gaming_mode_shortens_idle_sleep_only_when_connected() {
        assert_eq!(idle_poll_interval(false, false), Duration::from_millis(5));
        assert_eq!(idle_poll_interval(false, true), Duration::from_millis(5));
        assert_eq!(idle_poll_interval(true, false), Duration::from_millis(5));
        assert_eq!(idle_poll_interval(true, true), Duration::from_millis(1));
        assert!(GAMING_IDLE_POLL_INTERVAL > Duration::ZERO);
    }
}
