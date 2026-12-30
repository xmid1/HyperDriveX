//! Service-side real FPS monitor based on Windows ETW present-call cadence.
//!
//! The monitor owns an explicit, user-started ETW real-time session named
//! `HyperDriveXFpsMonitor` and consumes only event-id-filtered
//! `Microsoft-Windows-DXGI` (`Present_Start`, `PresentMultiplaneOverlay_Start`)
//! and `Microsoft-Windows-D3D9` (`Present_Start`) events. It aggregates
//! application Present timestamps per process over a rolling 2-second window
//! and reports present-call cadence (not GPU frame time or display scanout).
//!
//! The ETW backend is Windows-only and requires the service account
//! (LocalSystem) or an elevated administrator. Other platforms return an
//! honest `FpsMonitorUnavailable` error. No fake FPS values, frame generation,
//! process injection, or anti-cheat interaction exists here.

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};

use hyperdrive_control_api::{
    FpsMonitorStatus, ProcessFpsSummary, DEFAULT_FPS_MONITOR_SESSION_NAME,
    DEFAULT_FPS_MONITOR_WINDOW_MS,
};

use crate::error::ServiceError;

/// Maximum number of processes retained in the aggregator.
pub(crate) const MAX_TRACKED_PROCESSES: usize = 256;
/// Maximum number of present timestamps retained per process.
pub(crate) const MAX_SAMPLES_PER_PROCESS: usize = 4096;
/// Processes with no present for this long are pruned before eviction.
pub(crate) const STALE_PRUNE_MS: u64 = 10_000;

/// `Microsoft-Windows-DXGI` provider GUID `{CA11C036-0102-4A2D-A6AD-F03CFED5D3C9}`.
pub(crate) const DXGI_PROVIDER_GUID: u128 = 0xCA11_C036_0102_4A2D_A6AD_F03C_FED5_D3C9;
/// `Microsoft-Windows-D3D9` provider GUID `{783ACA0A-790E-4D7F-8451-AA850511C6B9}`.
pub(crate) const D3D9_PROVIDER_GUID: u128 = 0x783A_CA0A_790E_4D7F_8451_AA85_0511_C6B9;
/// `Microsoft-Windows-DXGI` `Present_Start` event id.
pub(crate) const DXGI_PRESENT_START_ID: u16 = 42;
/// `Microsoft-Windows-DXGI` `PresentMultiplaneOverlay_Start` event id.
pub(crate) const DXGI_PRESENT_MPO_START_ID: u16 = 55;
/// `Microsoft-Windows-D3D9` `Present_Start` event id.
pub(crate) const D3D9_PRESENT_START_ID: u16 = 1;
/// `DXGI_PRESENT_TEST` flag in DXGI present event payloads.
const DXGI_PRESENT_TEST: u32 = 1;
/// Event keyword requested from both monitored providers (Events + Analytic).
pub(crate) const PRESENT_PROVIDER_KEYWORD: u64 = 0x8000_0000_0000_0002;

/// Pure encoder for the ETW `EVENT_FILTER_EVENT_ID` event-id filter.
///
/// Returns little-endian `u16` words laid out as `[FilterIn=1/Reserved=0]`,
/// `Count`, then the event ids. The filter descriptor's byte size must equal
/// `words.len() * 2`.
pub(crate) fn event_id_filter_words(ids: &[u16]) -> Vec<u16> {
    let count = u16::try_from(ids.len()).unwrap_or(u16::MAX);
    let mut words = Vec::with_capacity(ids.len().saturating_add(2));
    words.push(1);
    words.push(count);
    words.extend_from_slice(ids);
    words
}

/// Classification of one ETW event delivered to the consumer callback.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PresentClassification {
    /// A real present event counted toward cadence.
    Present,
    /// A DXGI test present (`DXGI_PRESENT_TEST`) that must not count.
    TestPresent,
    /// A matching provider/event id with a truncated payload.
    Malformed,
    /// An unrelated provider or event id.
    Ignored,
}

/// Classifies one raw ETW event payload without touching Windows APIs.
///
/// DXGI present payloads start with a pointer-sized swap-chain pointer
/// followed by a `u32` flags field; `DXGI_PRESENT_TEST` (`flags & 1`) is
/// ignored. D3D9 present payloads only need at least a pointer-sized field.
pub(crate) fn classify_present_event(
    provider: u128,
    event_id: u16,
    data: &[u8],
) -> PresentClassification {
    let pointer_size = std::mem::size_of::<usize>();
    if provider == DXGI_PROVIDER_GUID {
        if event_id != DXGI_PRESENT_START_ID && event_id != DXGI_PRESENT_MPO_START_ID {
            return PresentClassification::Ignored;
        }
        let flags_offset = pointer_size;
        if data.len() < flags_offset + 4 {
            return PresentClassification::Malformed;
        }
        let flags = u32::from_le_bytes([
            data[flags_offset],
            data[flags_offset + 1],
            data[flags_offset + 2],
            data[flags_offset + 3],
        ]);
        if flags & DXGI_PRESENT_TEST != 0 {
            PresentClassification::TestPresent
        } else {
            PresentClassification::Present
        }
    } else if provider == D3D9_PROVIDER_GUID {
        if event_id != D3D9_PRESENT_START_ID {
            return PresentClassification::Ignored;
        }
        if data.len() < pointer_size {
            PresentClassification::Malformed
        } else {
            PresentClassification::Present
        }
    } else {
        PresentClassification::Ignored
    }
}

fn fallback_process_name(pid: u32) -> String {
    format!("PID {pid}")
}

/// Extracts the executable base name from a full Windows image path.
pub(crate) fn display_name_from_image_path(path: &str) -> String {
    let trimmed = path.trim().trim_end_matches('\0');
    if trimmed.is_empty() {
        return String::new();
    }
    trimmed
        .rsplit(['\\', '/'])
        .find(|part| !part.is_empty())
        .unwrap_or(trimmed)
        .to_owned()
}

fn ticks_for_ms(frequency: i64, ms: u64) -> i64 {
    if frequency <= 0 {
        return 0;
    }
    let ticks = (i128::from(frequency) * i128::from(ms)) / 1000;
    i64::try_from(ticks).unwrap_or(i64::MAX)
}

fn saturated_ticks_to_ms(frequency: i64, ticks: i64) -> Option<u64> {
    if frequency <= 0 {
        return None;
    }
    let nonnegative = i128::from(ticks.max(0));
    let ms = (nonnegative * 1000) / i128::from(frequency);
    Some(u64::try_from(ms).unwrap_or(u64::MAX))
}

fn sanitize_metric(value: Option<f64>) -> Option<f64> {
    value.filter(|value| value.is_finite())
}

fn compare_fps_desc(a: Option<f64>, b: Option<f64>) -> Ordering {
    let a = a.filter(|value| value.is_finite());
    let b = b.filter(|value| value.is_finite());
    match (a, b) {
        (Some(a), Some(b)) => b.partial_cmp(&a).unwrap_or(Ordering::Equal),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => Ordering::Equal,
    }
}

/// Sorts process summaries by presented FPS descending (`None` last), then by
/// case-insensitive name, exact name, and pid.
pub(crate) fn sort_process_summaries(processes: &mut [ProcessFpsSummary]) {
    processes.sort_by(|a, b| {
        compare_fps_desc(a.presented_fps, b.presented_fps)
            .then_with(|| {
                a.name
                    .to_ascii_lowercase()
                    .cmp(&b.name.to_ascii_lowercase())
                    .then_with(|| a.name.cmp(&b.name))
            })
            .then_with(|| a.pid.cmp(&b.pid))
    });
}

#[derive(Debug)]
struct ProcessSamples {
    /// Present timestamps (QPC ticks), kept sorted ascending.
    timestamps: Vec<i64>,
    presents_total: u64,
    last_present: i64,
}

impl ProcessSamples {
    fn new(timestamp: i64) -> Self {
        Self {
            timestamps: vec![timestamp],
            presents_total: 1,
            last_present: timestamp,
        }
    }

    fn record(&mut self, timestamp: i64) {
        if self.timestamps.last().is_none_or(|last| *last <= timestamp) {
            self.timestamps.push(timestamp);
        } else {
            let index = self.timestamps.partition_point(|&value| value <= timestamp);
            self.timestamps.insert(index, timestamp);
        }
        if self.timestamps.len() > MAX_SAMPLES_PER_PROCESS {
            let excess = self.timestamps.len() - MAX_SAMPLES_PER_PROCESS;
            self.timestamps.drain(..excess);
        }
        self.presents_total = self.presents_total.saturating_add(1);
        self.last_present = self.last_present.max(timestamp);
    }
}

/// Snapshot produced from the aggregator under its lock.
#[derive(Debug)]
pub(crate) struct AggregatorSnapshot {
    pub(crate) events_seen: u64,
    pub(crate) presents_seen: u64,
    pub(crate) test_presents_ignored: u64,
    pub(crate) malformed_events: u64,
    pub(crate) tracked_processes: u32,
    pub(crate) active_processes: u32,
    pub(crate) processes: Vec<ProcessFpsSummary>,
}

/// Rolling present-cadence aggregator, platform independent for unit tests.
#[derive(Debug)]
pub(crate) struct PresentAggregator {
    frequency: i64,
    processes: HashMap<u32, ProcessSamples>,
    events_seen: u64,
    presents_seen: u64,
    test_presents_ignored: u64,
    malformed_events: u64,
    latest_tick: i64,
}

impl PresentAggregator {
    pub(crate) fn new(frequency: i64) -> Self {
        Self {
            frequency: frequency.max(0),
            processes: HashMap::new(),
            events_seen: 0,
            presents_seen: 0,
            test_presents_ignored: 0,
            malformed_events: 0,
            latest_tick: 0,
        }
    }

    pub(crate) fn latest_tick(&self) -> i64 {
        self.latest_tick
    }

    /// Records one ETW event from a monitored provider.
    pub(crate) fn record_event(
        &mut self,
        provider: u128,
        event_id: u16,
        pid: u32,
        timestamp: i64,
        data: &[u8],
    ) {
        self.events_seen = self.events_seen.saturating_add(1);
        match classify_present_event(provider, event_id, data) {
            PresentClassification::Present => {
                self.presents_seen = self.presents_seen.saturating_add(1);
                self.record_present(pid, timestamp);
            }
            PresentClassification::TestPresent => {
                self.test_presents_ignored = self.test_presents_ignored.saturating_add(1);
            }
            PresentClassification::Malformed => {
                self.malformed_events = self.malformed_events.saturating_add(1);
            }
            PresentClassification::Ignored => {}
        }
    }

    fn record_present(&mut self, pid: u32, timestamp: i64) {
        self.latest_tick = self.latest_tick.max(timestamp);
        self.prune_stale_processes();
        if let Some(samples) = self.processes.get_mut(&pid) {
            samples.record(timestamp);
            return;
        }
        if self.processes.len() >= MAX_TRACKED_PROCESSES {
            if let Some((&victim, _)) = self
                .processes
                .iter()
                .min_by_key(|(&pid, samples)| (samples.last_present, pid))
            {
                self.processes.remove(&victim);
            }
        }
        self.processes.insert(pid, ProcessSamples::new(timestamp));
    }

    fn prune_stale_processes(&mut self) {
        if self.frequency <= 0 {
            return;
        }
        let stale_ticks = ticks_for_ms(self.frequency, STALE_PRUNE_MS);
        let cutoff = self.latest_tick.saturating_sub(stale_ticks);
        self.processes
            .retain(|_, samples| samples.last_present >= cutoff);
    }

    pub(crate) fn snapshot(&self, now_ticks: i64) -> AggregatorSnapshot {
        let window_ticks = ticks_for_ms(self.frequency, DEFAULT_FPS_MONITOR_WINDOW_MS);
        let cutoff = now_ticks.saturating_sub(window_ticks);
        let mut processes = Vec::with_capacity(self.processes.len());
        let mut active_processes = 0_u32;
        for (&pid, samples) in &self.processes {
            let in_window_start = if self.frequency > 0 {
                samples.timestamps.partition_point(|&value| value < cutoff)
            } else {
                0
            };
            let in_window = &samples.timestamps[in_window_start..];
            let samples_in_window = in_window.len();
            if samples_in_window > 0 {
                active_processes = active_processes.saturating_add(1);
            }
            let (presented_fps, avg_frame_time_ms, low_1pct_fps) =
                if self.frequency > 0 && samples_in_window >= 2 {
                    compute_metrics(in_window, self.frequency)
                } else {
                    (None, None, None)
                };
            let last_present_age_ms = if self.frequency > 0 {
                saturated_ticks_to_ms(
                    self.frequency,
                    now_ticks.saturating_sub(samples.last_present),
                )
            } else {
                None
            };
            processes.push(ProcessFpsSummary {
                pid,
                name: fallback_process_name(pid),
                presented_fps,
                avg_frame_time_ms,
                low_1pct_fps,
                samples_in_window: u32::try_from(samples_in_window).unwrap_or(u32::MAX),
                presents_total: samples.presents_total,
                last_present_age_ms,
            });
        }
        sort_process_summaries(&mut processes);
        AggregatorSnapshot {
            events_seen: self.events_seen,
            presents_seen: self.presents_seen,
            test_presents_ignored: self.test_presents_ignored,
            malformed_events: self.malformed_events,
            tracked_processes: u32::try_from(processes.len()).unwrap_or(u32::MAX),
            active_processes,
            processes,
        }
    }
}

fn compute_metrics(samples: &[i64], frequency: i64) -> (Option<f64>, Option<f64>, Option<f64>) {
    if samples.len() < 2 || frequency <= 0 {
        return (None, None, None);
    }
    let first = samples[0];
    let last = samples[samples.len() - 1];
    let span_ticks = last.saturating_sub(first);
    if span_ticks <= 0 {
        return (None, None, None);
    }
    let freq = frequency as f64;
    let intervals_count = samples.len() - 1;
    let presented_fps = intervals_count as f64 * freq / span_ticks as f64;
    let avg_frame_time_ms = (span_ticks as f64 / intervals_count as f64) * 1000.0 / freq;

    let mut intervals: Vec<i64> = samples
        .windows(2)
        .map(|pair| pair[1].saturating_sub(pair[0]))
        .collect();
    intervals.sort_unstable();
    let slowest_count = intervals.len().div_ceil(100).max(1);
    let start = intervals.len() - slowest_count.min(intervals.len());
    let slow = &intervals[start..];
    let slow_sum: i128 = slow.iter().map(|&value| i128::from(value.max(0))).sum();
    let mean_slow = slow_sum as f64 / slow.len() as f64;
    let low_1pct_fps = if mean_slow > 0.0 {
        Some(freq / mean_slow)
    } else {
        None
    };
    (
        sanitize_metric(Some(presented_fps)),
        sanitize_metric(Some(avg_frame_time_ms)),
        sanitize_metric(low_1pct_fps),
    )
}

fn now_unix_ms() -> u64 {
    u64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_millis())
            .unwrap_or(0),
    )
    .unwrap_or(0)
}

#[derive(Debug)]
struct MonitorShared {
    aggregator: PresentAggregator,
    running: bool,
    started_unix_ms: Option<u64>,
    last_error: Option<String>,
}

fn lock_shared(shared: &Mutex<MonitorShared>) -> MutexGuard<'_, MonitorShared> {
    match shared.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    }
}

/// Service-owned ETW present-cadence monitor. Starts only on explicit request.
#[derive(Debug)]
pub struct PresentMonitor {
    shared: Arc<Mutex<MonitorShared>>,
    names: Mutex<HashMap<u32, String>>,
    #[cfg(windows)]
    session: Mutex<Option<backend::RunningSession>>,
}

impl Default for PresentMonitor {
    fn default() -> Self {
        Self::new()
    }
}

impl PresentMonitor {
    /// Creates a stopped monitor with no ETW session.
    #[must_use]
    pub fn new() -> Self {
        Self {
            shared: Arc::new(Mutex::new(MonitorShared {
                aggregator: PresentAggregator::new(0),
                running: false,
                started_unix_ms: None,
                last_error: None,
            })),
            names: Mutex::new(HashMap::new()),
            #[cfg(windows)]
            session: Mutex::new(None),
        }
    }

    /// Returns whether the monitor believes its ETW session is running.
    #[must_use]
    pub fn is_running(&self) -> bool {
        lock_shared(&self.shared).running
    }

    /// Starts the ETW monitor. Idempotent while already running; cleans a
    /// stale stopped backend session and resets aggregation before a fresh
    /// start.
    pub fn start(&self) -> Result<FpsMonitorStatus, ServiceError> {
        #[cfg(windows)]
        {
            self.start_windows()
        }
        #[cfg(not(windows))]
        {
            self.start_platform()
        }
    }

    #[cfg(windows)]
    fn start_windows(&self) -> Result<FpsMonitorStatus, ServiceError> {
        let mut guard = match self.session.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        if self.is_running() {
            drop(guard);
            return Ok(self.status());
        }
        if let Some(stale) = guard.take() {
            stale.stop();
        }
        match self.names.lock() {
            Ok(mut names) => names.clear(),
            Err(poisoned) => poisoned.into_inner().clear(),
        }
        {
            let mut shared = lock_shared(&self.shared);
            shared.aggregator = PresentAggregator::new(0);
            shared.running = false;
            shared.started_unix_ms = None;
            shared.last_error = None;
        }
        match backend::start(Arc::clone(&self.shared)) {
            Ok(session) => {
                *guard = Some(session);
                drop(guard);
                Ok(self.status())
            }
            Err(message) => {
                {
                    let mut shared = lock_shared(&self.shared);
                    shared.running = false;
                    shared.last_error = Some(message.clone());
                }
                drop(guard);
                Err(ServiceError::FpsMonitorUnavailable(message))
            }
        }
    }

    #[cfg(not(windows))]
    fn start_platform(&self) -> Result<FpsMonitorStatus, ServiceError> {
        let message = backend::unsupported_message();
        {
            let mut shared = lock_shared(&self.shared);
            shared.running = false;
            shared.last_error = Some(message.clone());
        }
        Err(ServiceError::FpsMonitorUnavailable(message))
    }

    /// Stops the monitor if running and returns the resulting status. Safe to
    /// call repeatedly.
    pub fn stop(&self) -> FpsMonitorStatus {
        #[cfg(windows)]
        {
            let session = match self.session.lock() {
                Ok(mut guard) => guard.take(),
                Err(poisoned) => poisoned.into_inner().take(),
            };
            if let Some(session) = session {
                session.stop();
            } else {
                let mut shared = lock_shared(&self.shared);
                shared.running = false;
            }
        }
        #[cfg(not(windows))]
        {
            let mut shared = lock_shared(&self.shared);
            shared.running = false;
        }
        self.status()
    }

    /// Stops the monitor during service shutdown.
    pub fn shutdown(&self) {
        self.stop();
    }

    /// Builds a status snapshot, resolving process names outside the shared
    /// aggregation lock via a small bounded cache.
    #[must_use]
    pub fn status(&self) -> FpsMonitorStatus {
        let now_ticks = backend::current_qpc_ticks();
        let mut status = {
            let shared = lock_shared(&self.shared);
            let now = now_ticks.unwrap_or_else(|| shared.aggregator.latest_tick());
            let snapshot = shared.aggregator.snapshot(now);
            FpsMonitorStatus {
                running: shared.running,
                supported: backend::supported(),
                session_name: DEFAULT_FPS_MONITOR_SESSION_NAME.to_owned(),
                window_ms: DEFAULT_FPS_MONITOR_WINDOW_MS,
                events_seen: snapshot.events_seen,
                presents_seen: snapshot.presents_seen,
                test_presents_ignored: snapshot.test_presents_ignored,
                malformed_events: snapshot.malformed_events,
                tracked_processes: snapshot.tracked_processes,
                active_processes: snapshot.active_processes,
                started_unix_ms: shared.started_unix_ms,
                last_error: shared.last_error.clone(),
                processes: snapshot.processes,
            }
        };

        let tracked: HashSet<u32> = status.processes.iter().map(|process| process.pid).collect();
        let mut names = match self.names.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        names.retain(|pid, _| tracked.contains(pid));
        for process in &mut status.processes {
            if let Some(name) = names.get(&process.pid) {
                process.name.clone_from(name);
            } else {
                let name = backend::process_name(process.pid);
                names.insert(process.pid, name.clone());
                process.name = name;
            }
        }
        drop(names);
        sort_process_summaries(&mut status.processes);
        status
    }
}

impl Drop for PresentMonitor {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(windows)]
mod backend {
    #![allow(unsafe_code)]

    use std::ffi::c_void;
    use std::fmt;
    use std::mem::size_of;
    use std::panic::{catch_unwind, AssertUnwindSafe};
    use std::ptr;
    use std::sync::{Arc, Mutex};
    use std::thread::{self, JoinHandle};

    use windows_sys::core::GUID;
    use windows_sys::Win32::Foundation::{
        CloseHandle, GetLastError, ERROR_ACCESS_DENIED, ERROR_ALREADY_EXISTS, ERROR_CANCELLED,
        ERROR_SUCCESS, HANDLE, WIN32_ERROR,
    };
    use windows_sys::Win32::System::Diagnostics::Etw::{
        CloseTrace, ControlTraceW, EnableTraceEx2, OpenTraceW, ProcessTrace, StartTraceW,
        CONTROLTRACE_HANDLE, ENABLE_TRACE_PARAMETERS, ENABLE_TRACE_PARAMETERS_VERSION_2,
        EVENT_CONTROL_CODE_DISABLE_PROVIDER, EVENT_CONTROL_CODE_ENABLE_PROVIDER,
        EVENT_ENABLE_PROPERTY_IGNORE_KEYWORD_0, EVENT_FILTER_DESCRIPTOR,
        EVENT_FILTER_TYPE_EVENT_ID, EVENT_RECORD, EVENT_TRACE_CONTROL_STOP, EVENT_TRACE_LOGFILEW,
        EVENT_TRACE_PROPERTIES, EVENT_TRACE_REAL_TIME_MODE, PROCESSTRACE_HANDLE,
        PROCESS_TRACE_MODE_EVENT_RECORD, PROCESS_TRACE_MODE_RAW_TIMESTAMP,
        PROCESS_TRACE_MODE_REAL_TIME, WNODE_FLAG_TRACED_GUID,
    };
    use windows_sys::Win32::System::Performance::{
        QueryPerformanceCounter, QueryPerformanceFrequency,
    };
    use windows_sys::Win32::System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, PROCESS_QUERY_LIMITED_INFORMATION,
    };

    use super::{
        display_name_from_image_path, event_id_filter_words, fallback_process_name, lock_shared,
        MonitorShared, PresentAggregator, D3D9_PRESENT_START_ID, D3D9_PROVIDER_GUID,
        DXGI_PRESENT_MPO_START_ID, DXGI_PRESENT_START_ID, DXGI_PROVIDER_GUID,
        PRESENT_PROVIDER_KEYWORD,
    };
    use hyperdrive_control_api::DEFAULT_FPS_MONITOR_SESSION_NAME;

    const FPS_SESSION_NAME: &str = DEFAULT_FPS_MONITOR_SESSION_NAME;
    const INVALID_PROCESSTRACE_VALUE: u64 = u64::MAX;
    const MAX_PROCESS_NAME_CHARS: usize = 1024;

    pub(crate) fn supported() -> bool {
        true
    }

    pub(crate) fn current_qpc_ticks() -> Option<i64> {
        let mut ticks: i64 = 0;
        // SAFETY: QueryPerformanceCounter writes one i64 on success.
        let ok = unsafe { QueryPerformanceCounter(&mut ticks) };
        if ok != 0 {
            Some(ticks)
        } else {
            None
        }
    }

    fn wide_null(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn guid_from_u128(value: u128) -> GUID {
        GUID {
            data1: (value >> 96) as u32,
            data2: (value >> 80) as u16,
            data3: (value >> 64) as u16,
            data4: (value as u64).to_be_bytes(),
        }
    }

    fn guid_to_u128(guid: GUID) -> u128 {
        (u128::from(guid.data1) << 96)
            | (u128::from(guid.data2) << 80)
            | (u128::from(guid.data3) << 64)
            | u128::from(u64::from_be_bytes(guid.data4))
    }

    fn format_windows_error(code: WIN32_ERROR) -> String {
        match code {
            ERROR_ACCESS_DENIED => {
                "access denied (error 5): ETW real-time sessions require the LocalSystem service account or an elevated administrator".to_owned()
            }
            ERROR_ALREADY_EXISTS => "error 183: ETW session already exists".to_owned(),
            other => format!("Windows error {other}"),
        }
    }

    /// Builds a `Vec<u64>`-backed `EVENT_TRACE_PROPERTIES` plus trailing
    /// NUL-terminated session name and keeps it 8-byte aligned for ETW calls.
    #[derive(Debug)]
    struct PropsBuffer {
        words: Vec<u64>,
    }

    impl PropsBuffer {
        fn new(session_name_wide: &[u16]) -> Self {
            let props_size = size_of::<EVENT_TRACE_PROPERTIES>();
            let total_bytes = props_size.saturating_add(session_name_wide.len().saturating_mul(2));
            let mut buffer = Self {
                words: vec![0_u64; total_bytes.div_ceil(8)],
            };
            buffer.reset(session_name_wide);
            buffer
        }

        fn reset(&mut self, session_name_wide: &[u16]) {
            self.words.fill(0);
            let props_size = size_of::<EVENT_TRACE_PROPERTIES>();
            let total_bytes = self.words.len().saturating_mul(8);
            // SAFETY: `words` is zeroed and aligned for EVENT_TRACE_PROPERTIES
            // and large enough for the struct plus the copied wide name.
            unsafe {
                let props_ptr = self.words.as_mut_ptr().cast::<EVENT_TRACE_PROPERTIES>();
                (*props_ptr).Wnode.BufferSize = u32::try_from(total_bytes).unwrap_or(u32::MAX);
                (*props_ptr).Wnode.ClientContext = 1;
                (*props_ptr).Wnode.Flags = WNODE_FLAG_TRACED_GUID;
                (*props_ptr).LogFileMode = EVENT_TRACE_REAL_TIME_MODE;
                (*props_ptr).BufferSize = 64;
                (*props_ptr).MinimumBuffers = 32;
                (*props_ptr).MaximumBuffers = 1024;
                (*props_ptr).FlushTimer = 1;
                (*props_ptr).LoggerNameOffset = u32::try_from(props_size).unwrap_or(0);
                let name_ptr = props_ptr.cast::<u8>().add(props_size).cast::<u16>();
                ptr::copy_nonoverlapping(
                    session_name_wide.as_ptr(),
                    name_ptr,
                    session_name_wide.len(),
                );
            }
        }

        fn ptr(&mut self) -> *mut EVENT_TRACE_PROPERTIES {
            self.words.as_mut_ptr().cast::<EVENT_TRACE_PROPERTIES>()
        }
    }

    fn disable_provider(session_handle: CONTROLTRACE_HANDLE, provider_value: u128) {
        let provider_guid = guid_from_u128(provider_value);
        // SAFETY: session_handle/props are owned by the caller; pointers are
        // valid for the duration of the call.
        unsafe {
            let _ = EnableTraceEx2(
                session_handle,
                &provider_guid,
                EVENT_CONTROL_CODE_DISABLE_PROVIDER,
                0,
                0,
                0,
                0,
                ptr::null(),
            );
        }
    }

    fn stop_session(session_handle: CONTROLTRACE_HANDLE, props: &mut PropsBuffer) {
        // SAFETY: session_handle comes from StartTraceW and props is a valid
        // EVENT_TRACE_PROPERTIES buffer.
        unsafe {
            let _ = ControlTraceW(
                session_handle,
                ptr::null(),
                props.ptr(),
                EVENT_TRACE_CONTROL_STOP,
            );
        }
    }

    fn enable_provider(
        session_handle: CONTROLTRACE_HANDLE,
        session_guid: GUID,
        provider_value: u128,
        provider_name: &str,
        event_ids: &[u16],
    ) -> Result<(), String> {
        let provider_guid = guid_from_u128(provider_value);
        let mut filter_words = event_id_filter_words(event_ids);
        let mut filter = EVENT_FILTER_DESCRIPTOR {
            Ptr: filter_words.as_mut_ptr() as u64,
            Size: u32::try_from(filter_words.len().saturating_mul(2)).unwrap_or(0),
            Type: EVENT_FILTER_TYPE_EVENT_ID,
        };
        let params = ENABLE_TRACE_PARAMETERS {
            Version: ENABLE_TRACE_PARAMETERS_VERSION_2,
            EnableProperty: EVENT_ENABLE_PROPERTY_IGNORE_KEYWORD_0,
            ControlFlags: 0,
            SourceId: session_guid,
            EnableFilterDesc: &mut filter,
            FilterDescCount: 1,
        };
        // SAFETY: all pointers reference live stack locals for this call.
        let status = unsafe {
            EnableTraceEx2(
                session_handle,
                &provider_guid,
                EVENT_CONTROL_CODE_ENABLE_PROVIDER,
                0,
                PRESENT_PROVIDER_KEYWORD,
                0,
                0,
                &params,
            )
        };
        if status == ERROR_SUCCESS {
            Ok(())
        } else {
            Err(format!(
                "enable {provider_name} ETW provider failed ({})",
                format_windows_error(status)
            ))
        }
    }

    pub(crate) struct RunningSession {
        shared: Arc<Mutex<MonitorShared>>,
        session_handle: CONTROLTRACE_HANDLE,
        props: PropsBuffer,
        trace_handle: PROCESSTRACE_HANDLE,
        thread: Option<JoinHandle<()>>,
        stopped: bool,
    }

    impl fmt::Debug for RunningSession {
        fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter
                .debug_struct("RunningSession")
                .field("stopped", &self.stopped)
                .finish_non_exhaustive()
        }
    }

    impl RunningSession {
        pub(crate) fn stop(mut self) {
            self.stop_inner();
        }

        fn stop_inner(&mut self) {
            if self.stopped {
                return;
            }
            self.stopped = true;
            disable_provider(self.session_handle, DXGI_PROVIDER_GUID);
            disable_provider(self.session_handle, D3D9_PROVIDER_GUID);
            stop_session(self.session_handle, &mut self.props);
            // SAFETY: trace_handle came from OpenTraceW and is closed once.
            // CloseTrace unblocks ProcessTrace so the consumer thread can join.
            unsafe {
                let _ = CloseTrace(self.trace_handle);
            }
            if let Some(thread) = self.thread.take() {
                let _ = thread.join();
            }
            let mut shared = lock_shared(&self.shared);
            shared.running = false;
        }
    }

    impl Drop for RunningSession {
        fn drop(&mut self) {
            self.stop_inner();
        }
    }

    unsafe extern "system" fn event_record_callback(record: *mut EVENT_RECORD) {
        let _ = catch_unwind(AssertUnwindSafe(|| {
            if record.is_null() {
                return;
            }
            // SAFETY: ETW owns `record` for the duration of this callback. The
            // UserContext points at the Arc-held MonitorShared behind the
            // consumer closure and RunningSession.
            let record = unsafe { &*record };
            let context = record.UserContext;
            if context.is_null() {
                return;
            }
            let shared = unsafe { &*context.cast::<Mutex<MonitorShared>>() };
            let provider = guid_to_u128(record.EventHeader.ProviderId);
            let event_id = record.EventHeader.EventDescriptor.Id;
            let pid = record.EventHeader.ProcessId;
            let timestamp = record.EventHeader.TimeStamp;
            let data = if record.UserData.is_null() || record.UserDataLength == 0 {
                &[][..]
            } else {
                // SAFETY: ETW guarantees UserDataLength bytes at UserData.
                unsafe {
                    std::slice::from_raw_parts(
                        record.UserData.cast::<u8>(),
                        usize::from(record.UserDataLength),
                    )
                }
            };
            let mut guard = lock_shared(shared);
            guard
                .aggregator
                .record_event(provider, event_id, pid, timestamp, data);
        }));
    }

    pub(crate) fn start(shared: Arc<Mutex<MonitorShared>>) -> Result<RunningSession, String> {
        let name_wide = wide_null(FPS_SESSION_NAME);
        let mut props = PropsBuffer::new(&name_wide);
        let mut session_handle = CONTROLTRACE_HANDLE { Value: 0 };
        // SAFETY: name_wide and props are valid buffers for the call.
        let mut status =
            unsafe { StartTraceW(&mut session_handle, name_wide.as_ptr(), props.ptr()) };
        if status == ERROR_ALREADY_EXISTS {
            // Stop a stale same-named session left by an earlier crash and retry once.
            // SAFETY: stopping by session name uses null handle and live buffers.
            unsafe {
                let _ = ControlTraceW(
                    CONTROLTRACE_HANDLE { Value: 0 },
                    name_wide.as_ptr(),
                    props.ptr(),
                    EVENT_TRACE_CONTROL_STOP,
                );
            }
            props.reset(&name_wide);
            // SAFETY: buffers were rebuilt above.
            status = unsafe { StartTraceW(&mut session_handle, name_wide.as_ptr(), props.ptr()) };
        }
        if status != ERROR_SUCCESS {
            return Err(format!(
                "could not start ETW session `{FPS_SESSION_NAME}` ({})",
                format_windows_error(status)
            ));
        }

        // SAFETY: StartTraceW succeeded and filled Wnode.Guid.
        let session_guid = unsafe { (*props.ptr()).Wnode.Guid };

        if let Err(message) = enable_provider(
            session_handle,
            session_guid,
            DXGI_PROVIDER_GUID,
            "Microsoft-Windows-DXGI",
            &[DXGI_PRESENT_START_ID, DXGI_PRESENT_MPO_START_ID],
        ) {
            disable_provider(session_handle, DXGI_PROVIDER_GUID);
            disable_provider(session_handle, D3D9_PROVIDER_GUID);
            stop_session(session_handle, &mut props);
            return Err(message);
        }
        if let Err(message) = enable_provider(
            session_handle,
            session_guid,
            D3D9_PROVIDER_GUID,
            "Microsoft-Windows-D3D9",
            &[D3D9_PRESENT_START_ID],
        ) {
            disable_provider(session_handle, DXGI_PROVIDER_GUID);
            disable_provider(session_handle, D3D9_PROVIDER_GUID);
            stop_session(session_handle, &mut props);
            return Err(message);
        }

        let mut frequency: i64 = 0;
        // SAFETY: QueryPerformanceFrequency writes one i64 on success.
        let qpc_ok = unsafe { QueryPerformanceFrequency(&mut frequency) };
        if qpc_ok == 0 || frequency <= 0 {
            // SAFETY: GetLastError has no preconditions.
            let code = unsafe { GetLastError() };
            disable_provider(session_handle, DXGI_PROVIDER_GUID);
            disable_provider(session_handle, D3D9_PROVIDER_GUID);
            stop_session(session_handle, &mut props);
            return Err(format!(
                "query performance counter frequency failed ({})",
                format_windows_error(code)
            ));
        }

        {
            let mut guard = lock_shared(&shared);
            guard.aggregator = PresentAggregator::new(frequency);
            guard.running = true;
            guard.started_unix_ms = Some(super::now_unix_ms());
            guard.last_error = None;
        }

        // SAFETY: zeroed EVENT_TRACE_LOGFILEW is the documented initialization
        // pattern for OpenTraceW; all set pointers remain live through the
        // ProcessTrace call (name_wide owned by caller, shared owned by Arc).
        let mut logfile: EVENT_TRACE_LOGFILEW = unsafe { std::mem::zeroed() };
        logfile.LoggerName = name_wide.as_ptr() as *mut u16;
        logfile.Anonymous1.ProcessTraceMode = PROCESS_TRACE_MODE_EVENT_RECORD
            | PROCESS_TRACE_MODE_RAW_TIMESTAMP
            | PROCESS_TRACE_MODE_REAL_TIME;
        logfile.Anonymous2.EventRecordCallback = Some(event_record_callback);
        logfile.Context = Arc::as_ptr(&shared) as *mut c_void;
        // SAFETY: logfile is initialized and valid for the call.
        let trace_handle = unsafe { OpenTraceW(&mut logfile) };
        if trace_handle.Value == INVALID_PROCESSTRACE_VALUE || trace_handle.Value == 0 {
            // SAFETY: GetLastError has no preconditions; call it immediately.
            let code = unsafe { GetLastError() };
            disable_provider(session_handle, DXGI_PROVIDER_GUID);
            disable_provider(session_handle, D3D9_PROVIDER_GUID);
            stop_session(session_handle, &mut props);
            let message = format!(
                "could not open ETW session `{FPS_SESSION_NAME}` ({})",
                format_windows_error(code)
            );
            let mut guard = lock_shared(&shared);
            guard.running = false;
            guard.last_error = Some(message.clone());
            return Err(message);
        }

        let thread_handle = PROCESSTRACE_HANDLE {
            Value: trace_handle.Value,
        };
        let thread_shared = Arc::clone(&shared);
        let spawn_result = thread::Builder::new()
            .name("hyperdrive-fps-etw".to_owned())
            .spawn(move || {
                // SAFETY: process a single real-time trace handle as configured
                // in EVENT_TRACE_LOGFILEW; RunningSession keeps it open until
                // CloseTrace after this thread is joined/stopped.
                let result = unsafe { ProcessTrace(&thread_handle, 1, ptr::null(), ptr::null()) };
                if result != ERROR_SUCCESS && result != ERROR_CANCELLED {
                    let mut guard = lock_shared(&thread_shared);
                    if guard.running {
                        guard.last_error = Some(format!(
                            "ETW ProcessTrace stopped unexpectedly ({})",
                            format_windows_error(result)
                        ));
                    }
                }
                let mut guard = lock_shared(&thread_shared);
                guard.running = false;
            });
        match spawn_result {
            Ok(thread) => Ok(RunningSession {
                shared,
                session_handle,
                props,
                trace_handle,
                thread: Some(thread),
                stopped: false,
            }),
            Err(error) => {
                // SAFETY: trace handle was opened above and not consumed by a
                // thread; close it and tear down the ETW session.
                unsafe {
                    let _ = CloseTrace(trace_handle);
                }
                disable_provider(session_handle, DXGI_PROVIDER_GUID);
                disable_provider(session_handle, D3D9_PROVIDER_GUID);
                stop_session(session_handle, &mut props);
                let message = format!("could not spawn FPS ETW consumer thread: {error}");
                let mut guard = lock_shared(&shared);
                guard.running = false;
                guard.last_error = Some(message.clone());
                Err(message)
            }
        }
    }

    pub(crate) fn process_name(pid: u32) -> String {
        let fallback = fallback_process_name(pid);
        // SAFETY: OpenProcess has no pointer arguments; null means failure.
        let handle: HANDLE = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        if handle.is_null() {
            return fallback;
        }
        let mut buffer = [0_u16; MAX_PROCESS_NAME_CHARS];
        let mut size = u32::try_from(MAX_PROCESS_NAME_CHARS).unwrap_or(1024);
        // SAFETY: buffer and size are valid for the call while handle is open.
        let ok = unsafe { QueryFullProcessImageNameW(handle, 0, buffer.as_mut_ptr(), &mut size) };
        // SAFETY: handle came from OpenProcess and is closed once.
        unsafe {
            let _ = CloseHandle(handle);
        }
        if ok == 0 {
            return fallback;
        }
        let len = usize::try_from(size)
            .unwrap_or(0)
            .min(MAX_PROCESS_NAME_CHARS);
        let path = String::from_utf16_lossy(&buffer[..len]);
        let name = display_name_from_image_path(&path);
        if name.is_empty() {
            fallback
        } else {
            name
        }
    }

    impl fmt::Display for RunningSession {
        fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            write!(formatter, "RunningSession {{ stopped: {} }}", self.stopped)
        }
    }
}

#[cfg(not(windows))]
mod backend {
    use super::fallback_process_name;

    pub(crate) fn supported() -> bool {
        false
    }

    pub(crate) fn current_qpc_ticks() -> Option<i64> {
        None
    }

    pub(crate) fn process_name(pid: u32) -> String {
        fallback_process_name(pid)
    }

    pub(crate) fn unsupported_message() -> String {
        "FPS monitor requires Windows ETW (Microsoft-Windows-DXGI / Microsoft-Windows-D3D9)"
            .to_owned()
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    const FREQ: i64 = 10_000_000;

    fn present_payload(flags: u32) -> Vec<u8> {
        let mut data = vec![0_u8; std::mem::size_of::<usize>() + 8];
        let offset = std::mem::size_of::<usize>();
        data[offset..offset + 4].copy_from_slice(&flags.to_le_bytes());
        data
    }

    fn d3d9_payload() -> Vec<u8> {
        vec![0_u8; std::mem::size_of::<usize>()]
    }

    fn ticks_ms(ms: f64) -> i64 {
        (ms * FREQ as f64 / 1000.0).round() as i64
    }

    fn record_at(aggregator: &mut PresentAggregator, pid: u32, ms: f64) {
        let payload = present_payload(0);
        aggregator.record_event(
            DXGI_PROVIDER_GUID,
            DXGI_PRESENT_START_ID,
            pid,
            ticks_ms(ms),
            &payload,
        );
    }

    #[test]
    fn filter_words_match_event_filter_event_id_layout() {
        let words = event_id_filter_words(&[DXGI_PRESENT_START_ID, DXGI_PRESENT_MPO_START_ID]);
        assert_eq!(words, vec![1, 2, 42, 55]);
        assert_eq!(words.len() * 2, 4 + 2 * 2);

        let d3d9 = event_id_filter_words(&[D3D9_PRESENT_START_ID]);
        assert_eq!(d3d9, vec![1, 1, 1]);
        assert_eq!(d3d9.len() * 2, 4 + 2);

        let empty = event_id_filter_words(&[]);
        assert_eq!(empty, vec![1, 0]);
        assert_eq!(empty.len() * 2, 4);
    }

    #[test]
    fn classification_handles_test_presents_malformed_and_unrelated_events() {
        assert_eq!(
            classify_present_event(DXGI_PROVIDER_GUID, 42, &present_payload(0)),
            PresentClassification::Present
        );
        assert_eq!(
            classify_present_event(DXGI_PROVIDER_GUID, 55, &present_payload(0)),
            PresentClassification::Present
        );
        assert_eq!(
            classify_present_event(DXGI_PROVIDER_GUID, 42, &present_payload(1)),
            PresentClassification::TestPresent
        );
        assert_eq!(
            classify_present_event(DXGI_PROVIDER_GUID, 42, &[0_u8; 4]),
            PresentClassification::Malformed
        );
        assert_eq!(
            classify_present_event(DXGI_PROVIDER_GUID, 7, &present_payload(0)),
            PresentClassification::Ignored
        );
        assert_eq!(
            classify_present_event(D3D9_PROVIDER_GUID, 1, &d3d9_payload()),
            PresentClassification::Present
        );
        assert_eq!(
            classify_present_event(D3D9_PROVIDER_GUID, 1, &[0_u8; 2]),
            PresentClassification::Malformed
        );
        assert_eq!(
            classify_present_event(0x1234, 1, &d3d9_payload()),
            PresentClassification::Ignored
        );
    }

    #[test]
    fn aggregator_measures_cadence_and_one_percent_low() {
        let mut aggregator = PresentAggregator::new(FREQ);
        for index in 0..=120 {
            record_at(&mut aggregator, 100, index as f64 * 1000.0 / 60.0);
        }
        assert_eq!(aggregator.events_seen, 121);
        assert_eq!(aggregator.presents_seen, 121);
        let now = ticks_ms(120.0 * 1000.0 / 60.0);
        let snapshot = aggregator.snapshot(now);
        assert_eq!(snapshot.tracked_processes, 1);
        assert_eq!(snapshot.active_processes, 1);
        let process = &snapshot.processes[0];
        assert_eq!(process.pid, 100);
        assert_eq!(process.name, "PID 100");
        assert_eq!(process.samples_in_window, 121);
        assert_eq!(process.presents_total, 121);
        let fps = process.presented_fps.unwrap();
        assert!((fps - 60.0).abs() < 0.05, "{fps}");
        let frame_ms = process.avg_frame_time_ms.unwrap();
        assert!((frame_ms - 16.6667).abs() < 0.05, "{frame_ms}");
        let low = process.low_1pct_fps.unwrap();
        assert!((low - 60.0).abs() < 0.05, "{low}");
        assert_eq!(process.last_present_age_ms, Some(0));
    }

    #[test]
    fn aggregator_computes_one_percent_low_from_slowest_intervals() {
        let mut aggregator = PresentAggregator::new(FREQ);
        // 100 samples => 99 intervals: 98 intervals at 10 ms and one at 100 ms.
        let mut time_ms = 0.0;
        record_at(&mut aggregator, 5, time_ms);
        for index in 0..99 {
            time_ms += if index == 50 { 100.0 } else { 10.0 };
            record_at(&mut aggregator, 5, time_ms);
        }
        let snapshot = aggregator.snapshot(ticks_ms(time_ms));
        let process = &snapshot.processes[0];
        assert_eq!(process.samples_in_window, 100);
        let low = process.low_1pct_fps.unwrap();
        assert!(
            (low - 10.0).abs() < 0.05,
            "expected 10 FPS 1% low, got {low}"
        );
        let fps = process.presented_fps.unwrap();
        let expected_fps = 99.0 * 1000.0 / time_ms;
        assert!(
            (fps - expected_fps).abs() < 0.05,
            "unexpected average FPS {fps}, expected {expected_fps}"
        );
        assert!(process.avg_frame_time_ms.unwrap() > 10.0);
    }

    #[test]
    fn aggregator_prunes_rolling_window_and_tolerates_out_of_order_events() {
        let mut aggregator = PresentAggregator::new(FREQ);
        // Insert out of order: 0 ms, 100 ms, 50 ms, 150 ms, 200 ms.
        for ms in [0.0, 100.0, 50.0, 150.0, 200.0] {
            record_at(&mut aggregator, 7, ms);
        }
        let snapshot = aggregator.snapshot(ticks_ms(200.0));
        let process = &snapshot.processes[0];
        assert_eq!(process.samples_in_window, 5);
        assert!((process.presented_fps.unwrap() - 20.0).abs() < 0.1);

        // At t=2150 ms only samples >= 150 ms remain in the 2000 ms window.
        let snapshot = aggregator.snapshot(ticks_ms(2150.0));
        let process = &snapshot.processes[0];
        assert_eq!(process.samples_in_window, 2);
        assert_eq!(process.last_present_age_ms, Some(1950));
        assert!(process.presented_fps.is_some());

        // At t=4500 ms no samples remain in the window.
        let snapshot = aggregator.snapshot(ticks_ms(4500.0));
        let process = &snapshot.processes[0];
        assert_eq!(snapshot.active_processes, 0);
        assert_eq!(process.samples_in_window, 0);
        assert_eq!(process.presented_fps, None);
        assert_eq!(process.avg_frame_time_ms, None);
        assert_eq!(process.low_1pct_fps, None);
        assert_eq!(process.presents_total, 5);
    }

    #[test]
    fn aggregator_counts_test_malformed_and_requires_two_samples() {
        let mut aggregator = PresentAggregator::new(FREQ);
        let payload = present_payload(0);
        aggregator.record_event(DXGI_PROVIDER_GUID, 42, 1, ticks_ms(0.0), &payload);
        aggregator.record_event(
            DXGI_PROVIDER_GUID,
            42,
            1,
            ticks_ms(10.0),
            &present_payload(1),
        );
        aggregator.record_event(DXGI_PROVIDER_GUID, 42, 1, ticks_ms(20.0), &[1, 2]);
        aggregator.record_event(0x9999, 42, 1, ticks_ms(30.0), &payload);
        aggregator.record_event(D3D9_PROVIDER_GUID, 1, 2, ticks_ms(40.0), &d3d9_payload());

        let snapshot = aggregator.snapshot(ticks_ms(50.0));
        assert_eq!(snapshot.events_seen, 5);
        assert_eq!(snapshot.presents_seen, 2);
        assert_eq!(snapshot.test_presents_ignored, 1);
        assert_eq!(snapshot.malformed_events, 1);
        assert_eq!(snapshot.tracked_processes, 2);

        let single = snapshot.processes.iter().find(|p| p.pid == 1).unwrap();
        assert_eq!(single.samples_in_window, 1);
        assert_eq!(single.presented_fps, None);
        assert_eq!(single.avg_frame_time_ms, None);
        assert_eq!(single.low_1pct_fps, None);
        assert_eq!(single.presents_total, 1);

        let d3d9 = snapshot.processes.iter().find(|p| p.pid == 2).unwrap();
        assert_eq!(d3d9.samples_in_window, 1);
        assert_eq!(d3d9.presents_total, 1);
    }

    #[test]
    fn aggregator_bounds_processes_samples_and_prunes_stale_entries() {
        let mut aggregator = PresentAggregator::new(FREQ);
        let payload = present_payload(0);
        for pid in 1..=u32::try_from(MAX_TRACKED_PROCESSES + 5).unwrap() {
            aggregator.record_event(DXGI_PROVIDER_GUID, DXGI_PRESENT_START_ID, pid, 1, &payload);
        }
        assert_eq!(aggregator.processes.len(), MAX_TRACKED_PROCESSES);
        // The oldest inserted pids were evicted; the newest remain.
        assert!(!aggregator.processes.contains_key(&1));
        assert!(aggregator
            .processes
            .contains_key(&(MAX_TRACKED_PROCESSES as u32 + 5)));

        // Advance past the stale-prune threshold: old processes vanish before
        // the new process is inserted.
        let later = ticks_ms(STALE_PRUNE_MS as f64 + 1000.0);
        aggregator.record_event(
            DXGI_PROVIDER_GUID,
            DXGI_PRESENT_START_ID,
            9999,
            later,
            &payload,
        );
        assert!(aggregator.processes.contains_key(&9999));
        assert_eq!(aggregator.processes.len(), 1);

        // Per-process timestamp deque is bounded.
        let mut samples = PresentAggregator::new(FREQ);
        for index in 0..(MAX_SAMPLES_PER_PROCESS + 10) {
            samples.record_event(
                DXGI_PROVIDER_GUID,
                DXGI_PRESENT_START_ID,
                42,
                index as i64,
                &payload,
            );
        }
        let stored = &samples.processes.get(&42).unwrap().timestamps;
        assert_eq!(stored.len(), MAX_SAMPLES_PER_PROCESS);
        assert_eq!(*stored.first().unwrap(), 10);
        assert_eq!(
            samples.processes.get(&42).unwrap().presents_total,
            (MAX_SAMPLES_PER_PROCESS + 10) as u64
        );
    }

    #[test]
    fn snapshots_sort_by_fps_desc_then_name_and_pid() {
        let mut processes = vec![
            ProcessFpsSummary {
                pid: 3,
                name: "b.exe".to_owned(),
                presented_fps: None,
                ..ProcessFpsSummary::default()
            },
            ProcessFpsSummary {
                pid: 2,
                name: "z.exe".to_owned(),
                presented_fps: Some(60.0),
                ..ProcessFpsSummary::default()
            },
            ProcessFpsSummary {
                pid: 1,
                name: "a.exe".to_owned(),
                presented_fps: Some(60.0),
                ..ProcessFpsSummary::default()
            },
            ProcessFpsSummary {
                pid: 4,
                name: "a.exe".to_owned(),
                presented_fps: None,
                ..ProcessFpsSummary::default()
            },
            ProcessFpsSummary {
                pid: 5,
                name: "c.exe".to_owned(),
                presented_fps: Some(144.0),
                ..ProcessFpsSummary::default()
            },
        ];
        sort_process_summaries(&mut processes);
        let order: Vec<u32> = processes.iter().map(|process| process.pid).collect();
        assert_eq!(order, vec![5, 1, 2, 4, 3]);
    }

    #[test]
    fn image_path_display_name_extracts_basename() {
        assert_eq!(
            display_name_from_image_path(r"C:\Games\My Game\game.exe"),
            "game.exe"
        );
        assert_eq!(display_name_from_image_path("/opt/app/run"), "run");
        assert_eq!(display_name_from_image_path("game.exe"), "game.exe");
        assert_eq!(display_name_from_image_path("  "), "");
        assert_eq!(display_name_from_image_path("C:\\"), "C:");
        assert_eq!(display_name_from_image_path("game.exe\0"), "game.exe");
    }

    #[test]
    fn initial_status_is_stopped_and_stop_is_idempotent() {
        let monitor = PresentMonitor::new();
        let status = monitor.status();
        assert!(!status.running);
        assert_eq!(status.supported, cfg!(windows));
        assert_eq!(
            status.session_name,
            DEFAULT_FPS_MONITOR_SESSION_NAME.to_owned()
        );
        assert_eq!(status.window_ms, DEFAULT_FPS_MONITOR_WINDOW_MS);
        assert_eq!(status.events_seen, 0);
        assert!(status.processes.is_empty());
        assert_eq!(status.last_error, None);
        assert!(!monitor.is_running());

        let stopped = monitor.stop();
        assert!(!stopped.running);
        let stopped_again = monitor.stop();
        assert!(!stopped_again.running);
    }

    #[cfg(not(windows))]
    #[test]
    fn non_windows_start_reports_honest_unavailable_error() {
        let monitor = PresentMonitor::new();
        let error = monitor.start().unwrap_err();
        assert!(matches!(
            error,
            ServiceError::FpsMonitorUnavailable(ref message) if message.contains("Windows ETW")
        ));
        assert_eq!(error.code(), "fps_monitor_unavailable");
        let status = monitor.status();
        assert!(!status.running);
        assert!(!status.supported);
        assert!(status.last_error.is_some());
    }
}
