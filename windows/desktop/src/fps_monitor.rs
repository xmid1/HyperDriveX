//! Desktop view for the service-side ETW present-cadence FPS monitor.
//!
//! The desktop never calls ETW itself and never estimates FPS. It starts,
//! polls, and stops the service monitor over the loopback control API and
//! renders the measured per-process DXGI/D3D9 Present-call cadence, clearly
//! labelled with its measurement limits.

use std::cmp::Ordering;
use std::time::{Duration, Instant};

use eframe::egui::{self, RichText};
use hyperdrive_control_api::{FpsMonitorStatus, ProcessFpsSummary};

use crate::{primary_button, secondary_button, Color32, Palette};

/// Polling cadence for live FPS status while the monitor is running and the
/// Game Optimizer tab is visible. Polling is paused while another control
/// request is in flight, when the tab is left, or when disconnected.
pub(crate) const FPS_POLL_INTERVAL: Duration = Duration::from_millis(1000);
/// Maximum number of process rows drawn in the table. The service still
/// returns all tracked processes in the status payload.
pub(crate) const MAX_DISPLAY_PROCESSES: usize = 12;

const EXPLANATION: &str = "Service-side ETW monitor. It counts real DirectX Present calls per process over a rolling 2 s window and reports the application's present-call cadence, average interval between Present calls, and 1% low FPS from the slowest 1% of Present intervals.";
const LIMITATIONS: &str = "Limits: this is Present-call cadence, not GPU frame time, rendering throughput, or monitor scanout. Only applications that present through DXGI (D3D10/11/12) or D3D9 are visible; Vulkan, OpenGL, captured/overlay content, some exclusive or protected paths can be missing or undercounted. The ETW session starts only when you click Start FPS monitor, stops when you click Stop FPS monitor, leave this tab, disconnect, close the app, or stop the service, and uses no injection, hooking, frame generation, or anti-cheat bypass.";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum FpsMonitorAction {
    #[default]
    None,
    Start,
    Stop,
}

/// Formats an optional FPS value. Missing or non-finite values are shown as
/// `measuring` instead of inventing a number.
pub(crate) fn format_fps(value: Option<f64>) -> String {
    match value {
        Some(value) if value.is_finite() => format!("{value:.1} FPS"),
        _ => "measuring".to_owned(),
    }
}

/// Formats an optional average frame interval in milliseconds.
pub(crate) fn format_frame_time_ms(value: Option<f64>) -> String {
    match value {
        Some(value) if value.is_finite() => format!("{value:.2} ms"),
        _ => "measuring".to_owned(),
    }
}

/// Formats the age of the most recent counted Present for a process.
pub(crate) fn format_age_ms(value: Option<u64>) -> String {
    match value {
        Some(0) => "just now".to_owned(),
        Some(ms) => format!("{ms} ms ago"),
        None => "-".to_owned(),
    }
}

fn sanitize_fps(value: Option<f64>) -> Option<f64> {
    value.filter(|value| value.is_finite())
}

fn compare_fps_desc(a: Option<f64>, b: Option<f64>) -> Ordering {
    match (sanitize_fps(a), sanitize_fps(b)) {
        (Some(a), Some(b)) => b.partial_cmp(&a).unwrap_or(Ordering::Equal),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => Ordering::Equal,
    }
}

/// Sorts process rows by presented FPS descending (unmeasured rows last),
/// then case-insensitive name, exact name, and PID. This mirrors the
/// service ordering so the table stays stable even if an older service build
/// returns unsorted rows.
pub(crate) fn sort_processes(processes: &mut [ProcessFpsSummary]) {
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

/// Client-side FPS monitor state. No ETW access or measurement happens here.
#[derive(Debug, Default)]
pub(crate) struct FpsMonitorView {
    status: Option<FpsMonitorStatus>,
    selected_pid: Option<u32>,
    last_poll: Option<Instant>,
    start_requested: bool,
}

impl FpsMonitorView {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    pub(crate) fn status(&self) -> Option<&FpsMonitorStatus> {
        self.status.as_ref()
    }

    /// True when the last known service status says the monitor is running.
    pub(crate) fn is_running(&self) -> bool {
        self.status.as_ref().is_some_and(|status| status.running)
    }

    /// True when a Start request was sent and its response has not arrived.
    pub(crate) fn start_requested(&self) -> bool {
        self.start_requested
    }

    /// True when stopping the monitor is warranted, including a Start request
    /// still in flight (the queued Stop runs after Start on the worker).
    pub(crate) fn should_stop(&self) -> bool {
        self.is_running() || self.start_requested
    }

    pub(crate) fn mark_start_requested(&mut self) {
        self.start_requested = true;
    }

    pub(crate) fn start_failed(&mut self) {
        self.start_requested = false;
    }

    /// Clears all local view state. Called on disconnect, leaving the tab,
    /// and when the worker is shut down. Does not send any command itself.
    pub(crate) fn clear(&mut self) {
        self.status = None;
        self.selected_pid = None;
        self.last_poll = None;
        self.start_requested = false;
    }

    /// Applies a status snapshot received from the service.
    pub(crate) fn apply_status(&mut self, status: FpsMonitorStatus) {
        self.apply_status_at(status, Instant::now());
    }

    fn apply_status_at(&mut self, mut status: FpsMonitorStatus, now: Instant) {
        sort_processes(&mut status.processes);
        self.start_requested = false;
        let selected_still_measured = self.selected_pid.is_some_and(|pid| {
            status
                .processes
                .iter()
                .any(|process| process.pid == pid && sanitize_fps(process.presented_fps).is_some())
        });
        let has_measured = status
            .processes
            .iter()
            .any(|process| sanitize_fps(process.presented_fps).is_some());
        if !selected_still_measured && has_measured {
            self.selected_pid = status
                .processes
                .iter()
                .find(|process| sanitize_fps(process.presented_fps).is_some())
                .map(|process| process.pid);
        } else {
            let selection_present = self
                .selected_pid
                .is_some_and(|pid| status.processes.iter().any(|process| process.pid == pid));
            if !selection_present {
                self.selected_pid = status.processes.first().map(|process| process.pid);
            }
        }
        self.status = Some(status);
        self.last_poll = Some(now);
    }

    /// Records that a status poll was just sent.
    pub(crate) fn mark_polled(&mut self, now: Instant) {
        self.last_poll = Some(now);
    }

    /// Returns how long until the next status poll should be sent, or `None`
    /// when the monitor is not running (or its status is not loaded yet).
    pub(crate) fn poll_delay(&self, now: Instant) -> Option<Duration> {
        if !self.is_running() {
            return None;
        }
        let last = self.last_poll?;
        let elapsed = now.saturating_duration_since(last);
        Some(FPS_POLL_INTERVAL.saturating_sub(elapsed))
    }

    /// True when a status poll is due now.
    pub(crate) fn poll_due(&self, now: Instant) -> bool {
        self.poll_delay(now) == Some(Duration::ZERO)
    }

    /// True when no status has been loaded yet and an initial status request
    /// is due (or a previous one failed and the one-second retry elapsed).
    pub(crate) fn initial_poll_due(&self, now: Instant) -> bool {
        self.status.is_none()
            && self
                .last_poll
                .is_none_or(|last| now.saturating_duration_since(last) >= FPS_POLL_INTERVAL)
    }

    /// Returns the delay until the next status request or retry, or `None`
    /// when no status polling is wanted.
    pub(crate) fn next_wake(&self, now: Instant) -> Option<Duration> {
        if self.status.is_none() {
            let last = self.last_poll?;
            return Some(FPS_POLL_INTERVAL.saturating_sub(now.saturating_duration_since(last)));
        }
        self.poll_delay(now)
    }

    pub(crate) fn selected_process(&self) -> Option<&ProcessFpsSummary> {
        let pid = self.selected_pid?;
        self.status
            .as_ref()?
            .processes
            .iter()
            .find(|process| process.pid == pid)
    }

    /// Badge text and color for the card header.
    pub(crate) fn state_badge(&self, p: Palette) -> (&'static str, Color32) {
        if self.start_requested && !self.is_running() {
            ("STARTING", p.warning)
        } else if self.is_running() {
            ("RUNNING", p.accent)
        } else if self.status.as_ref().is_some_and(|status| !status.supported) {
            ("UNSUPPORTED", p.warning)
        } else {
            ("IDLE", p.muted)
        }
    }

    /// Renders the monitor controls, counters, and per-process table. Callers
    /// translate the returned action into a `StartFpsMonitor` or
    /// `StopFpsMonitor` control command.
    pub(crate) fn ui(
        &mut self,
        ui: &mut egui::Ui,
        p: Palette,
        connected: bool,
        in_flight: usize,
    ) -> FpsMonitorAction {
        let mut action = FpsMonitorAction::None;
        let running = self.is_running();
        let starting = self.start_requested() && !running;
        let supported = self.status.as_ref().is_none_or(|status| status.supported);
        let busy = in_flight > 0;

        ui.label(RichText::new(EXPLANATION).color(p.text));
        ui.add_space(2.0);
        ui.label(RichText::new(LIMITATIONS).small().color(p.warning));
        ui.add_space(8.0);

        let can_start = connected && !busy && !running && !starting && supported;
        let can_stop = connected && !busy && (running || starting);
        ui.horizontal_wrapped(|ui| {
            if running || starting {
                if ui
                    .add_enabled(can_stop, secondary_button("Stop FPS monitor", p))
                    .clicked()
                {
                    action = FpsMonitorAction::Stop;
                }
            } else if ui
                .add_enabled(can_start, primary_button("Start FPS monitor", p))
                .clicked()
            {
                action = FpsMonitorAction::Start;
            }
            if starting {
                ui.spinner();
                ui.label(RichText::new("Starting ETW session...").color(p.muted));
            } else if !connected {
                ui.label(
                    RichText::new("Connect to the service to start the ETW FPS monitor.")
                        .color(p.warning),
                );
            } else if !supported {
                ui.label(
                    RichText::new("This service platform does not support Windows ETW monitoring.")
                        .color(p.warning),
                );
            }
        });

        let Some(status) = self.status.as_ref() else {
            ui.add_space(4.0);
            ui.label(
                RichText::new(
                    "No status loaded yet. Open this tab while connected to read the service monitor state.",
                )
                .small()
                .color(p.muted),
            );
            return action;
        };

        if let Some(error) = &status.last_error {
            ui.add_space(4.0);
            ui.colored_label(p.danger, format!("Last FPS monitor error: {error}"));
        }

        ui.add_space(8.0);
        egui::Grid::new("fps_monitor_status_grid")
            .num_columns(2)
            .striped(true)
            .spacing([18.0, 5.0])
            .show(ui, |ui| {
                ui.label(RichText::new("Monitor state").strong());
                ui.label(if status.running {
                    "Running (ETW real-time session)"
                } else {
                    "Stopped"
                });
                ui.end_row();
                ui.label("ETW session");
                ui.label(&status.session_name);
                ui.end_row();
                ui.label("Rolling window");
                ui.label(format!("{} ms", status.window_ms));
                ui.end_row();
                ui.label("Events seen");
                ui.label(status.events_seen.to_string());
                ui.end_row();
                ui.label("Present calls counted");
                ui.label(status.presents_seen.to_string());
                ui.end_row();
                ui.label("DXGI test presents ignored");
                ui.label(status.test_presents_ignored.to_string());
                ui.end_row();
                ui.label("Malformed events ignored");
                ui.label(status.malformed_events.to_string());
                ui.end_row();
                ui.label("Processes (tracked / active in window)");
                ui.label(format!(
                    "{} / {}",
                    status.tracked_processes, status.active_processes
                ));
                ui.end_row();
            });

        if !status.running {
            ui.add_space(6.0);
            ui.label(
                RichText::new(
                    "The monitor is stopped and no ETW session is owned by the service. Press Start FPS monitor to begin measuring; leaving this tab or disconnecting stops it again.",
                )
                .small()
                .color(p.muted),
            );
            return action;
        }

        ui.add_space(8.0);
        if status.processes.is_empty() {
            ui.label(
                RichText::new(
                    "No DXGI/D3D9 Present events observed yet. Start a game or application that presents through DirectX and wait a couple of seconds. Metrics appear after at least two Present samples fall inside the rolling window.",
                )
                .color(p.muted),
            );
            return action;
        }

        let mut clicked_pid = None;
        egui::Grid::new("fps_process_table")
            .num_columns(6)
            .striped(true)
            .spacing([14.0, 5.0])
            .show(ui, |ui| {
                for header in [
                    "Process",
                    "PID",
                    "Presented FPS",
                    "Avg frame time",
                    "1% low FPS",
                    "Presents (window / total)",
                ] {
                    ui.label(RichText::new(header).strong());
                }
                ui.end_row();
                for process in status.processes.iter().take(MAX_DISPLAY_PROCESSES) {
                    let selected = self.selected_pid == Some(process.pid);
                    let clicked = ui
                        .push_id(("fps_process", process.pid), |ui| {
                            ui.selectable_label(selected, &process.name)
                        })
                        .inner
                        .clicked();
                    if clicked {
                        clicked_pid = Some(process.pid);
                    }
                    ui.label(process.pid.to_string());
                    ui.label(format_fps(process.presented_fps));
                    ui.label(format_frame_time_ms(process.avg_frame_time_ms));
                    ui.label(format_fps(process.low_1pct_fps));
                    ui.label(format!(
                        "{} / {}",
                        process.samples_in_window, process.presents_total
                    ));
                    ui.end_row();
                }
            });
        if let Some(pid) = clicked_pid {
            self.selected_pid = Some(pid);
        }

        if status.processes.len() > MAX_DISPLAY_PROCESSES {
            ui.add_space(4.0);
            ui.label(
                RichText::new(format!(
                    "Showing the top {} of {} processes with activity in the rolling window.",
                    MAX_DISPLAY_PROCESSES,
                    status.active_processes.max(MAX_DISPLAY_PROCESSES as u32)
                ))
                .small()
                .color(p.muted),
            );
        }

        if let Some(selected) = self.selected_process() {
            ui.add_space(6.0);
            ui.label(
                RichText::new(format!(
                    "Selected: {} (PID {}) - {}, {}, last counted Present {} ({} samples in the {} ms window).",
                    selected.name,
                    selected.pid,
                    format_fps(selected.presented_fps),
                    format_frame_time_ms(selected.avg_frame_time_ms),
                    format_age_ms(selected.last_present_age_ms),
                    selected.samples_in_window,
                    status.window_ms
                ))
                .small()
                .color(p.muted),
            );
        }
        ui.add_space(4.0);
        ui.label(
            RichText::new(
                "Rows with fewer than two Present samples in the rolling window show `measuring`. `1% low FPS` is computed from the slowest 1% of Present intervals in the window, not from GPU completion timestamps.",
            )
            .small()
            .color(p.muted),
        );
        action
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn process(pid: u32, name: &str, fps: Option<f64>) -> ProcessFpsSummary {
        ProcessFpsSummary {
            pid,
            name: name.to_owned(),
            presented_fps: fps,
            avg_frame_time_ms: fps.map(|value| 1000.0 / value),
            low_1pct_fps: fps.map(|value| value * 0.9),
            samples_in_window: if fps.is_some() { 120 } else { 1 },
            presents_total: 1000,
            last_present_age_ms: Some(16),
        }
    }

    fn status(running: bool, processes: Vec<ProcessFpsSummary>) -> FpsMonitorStatus {
        FpsMonitorStatus {
            running,
            supported: true,
            session_name: "HyperDriveXFpsMonitor".to_owned(),
            window_ms: 2000,
            events_seen: 500,
            presents_seen: 490,
            test_presents_ignored: 5,
            malformed_events: 5,
            tracked_processes: u32::try_from(processes.len()).unwrap_or(u32::MAX),
            active_processes: u32::try_from(processes.len()).unwrap_or(u32::MAX),
            started_unix_ms: Some(1_700_000_000_000),
            last_error: None,
            processes,
        }
    }

    #[test]
    fn formatting_helpers_never_invent_numbers() {
        assert_eq!(format_fps(Some(59.94)), "59.9 FPS");
        assert_eq!(format_fps(None), "measuring");
        assert_eq!(format_fps(Some(f64::NAN)), "measuring");
        assert_eq!(format_fps(Some(f64::INFINITY)), "measuring");
        assert_eq!(format_frame_time_ms(Some(16.666)), "16.67 ms");
        assert_eq!(format_frame_time_ms(None), "measuring");
        assert_eq!(format_age_ms(Some(0)), "just now");
        assert_eq!(format_age_ms(Some(42)), "42 ms ago");
        assert_eq!(format_age_ms(None), "-");
    }

    #[test]
    fn process_sorting_is_fps_desc_then_name_and_pid() {
        let mut rows = vec![
            process(3, "b.exe", None),
            process(2, "z.exe", Some(60.0)),
            process(1, "a.exe", Some(60.0)),
            process(4, "a.exe", None),
            process(5, "c.exe", Some(144.0)),
            process(6, "bad.exe", Some(f64::NAN)),
        ];
        sort_processes(&mut rows);
        let order: Vec<u32> = rows.iter().map(|row| row.pid).collect();
        assert_eq!(order, vec![5, 1, 2, 4, 3, 6]);
    }

    #[test]
    fn applying_status_selects_top_measured_process_and_prunes_stale_selection() {
        let base = Instant::now();
        let mut view = FpsMonitorView::new();
        assert!(!view.is_running());
        assert!(!view.should_stop());
        assert_eq!(view.poll_delay(base), None);
        assert!(!view.poll_due(base));

        view.apply_status_at(status(true, vec![process(9, "idle.exe", None)]), base);
        assert!(view.is_running());
        assert!(view.should_stop());
        assert_eq!(view.selected_pid, Some(9));
        assert_eq!(
            view.poll_delay(base + Duration::from_millis(250)),
            Some(Duration::from_millis(750))
        );
        assert!(!view.poll_due(base + Duration::from_millis(999)));
        assert!(view.poll_due(base + Duration::from_millis(1000)));
        assert_eq!(
            view.poll_delay(base + Duration::from_millis(5000)),
            Some(Duration::ZERO)
        );

        view.apply_status_at(
            status(
                true,
                vec![
                    process(2, "game.exe", Some(120.0)),
                    process(1, "slow.exe", Some(30.0)),
                    process(9, "idle.exe", None),
                ],
            ),
            base,
        );
        assert_eq!(view.selected_process().map(|p| p.pid), Some(2));
        view.selected_pid = Some(1);
        view.apply_status_at(
            status(
                true,
                vec![
                    process(2, "game.exe", Some(120.0)),
                    process(1, "slow.exe", Some(30.0)),
                ],
            ),
            base,
        );
        assert_eq!(view.selected_process().map(|p| p.pid), Some(1));

        view.apply_status_at(
            status(true, vec![process(2, "game.exe", Some(120.0))]),
            base,
        );
        assert_eq!(view.selected_process().map(|p| p.pid), Some(2));

        view.mark_start_requested();
        assert!(view.should_stop());
        view.apply_status_at(status(false, Vec::new()), base);
        assert!(!view.is_running());
        assert!(!view.should_stop());
        assert!(!view.start_requested());
        assert_eq!(view.poll_delay(base), None);
        assert_eq!(view.selected_process(), None);

        view.apply_status_at(
            status(true, vec![process(2, "game.exe", Some(120.0))]),
            base,
        );
        view.mark_polled(base + Duration::from_millis(400));
        assert_eq!(
            view.poll_delay(base + Duration::from_millis(400)),
            Some(Duration::from_millis(1000))
        );
        view.clear();
        assert!(view.status().is_none());
        assert!(!view.should_stop());
    }

    #[test]
    fn start_request_and_failure_flags_are_tracked() {
        let mut view = FpsMonitorView::new();
        view.mark_start_requested();
        assert!(view.start_requested());
        assert!(view.should_stop());
        view.start_failed();
        assert!(!view.start_requested());
        assert!(!view.should_stop());
        view.mark_start_requested();
        view.clear();
        assert!(!view.should_stop());
    }
}
