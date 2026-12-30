//! PC-local experimental frame interpolation lab.
//!
//! The lab renders a procedural 320x180 test scene in software, schedules
//! output slots at `source FPS * factor`, computes linear alpha-blended
//! in-between frames on this PC, and uploads each presented frame to an egui
//! texture. It measures the frames the lab actually presents and the
//! intermediate frames it actually generates. It does not capture or inject
//! anything into external games and it does not use the phone for rendering.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use eframe::egui::{self, ColorImage, TextureHandle, TextureOptions, Vec2};

pub(crate) const LAB_WIDTH: usize = 320;
pub(crate) const LAB_HEIGHT: usize = 180;
const RATE_WINDOW: Duration = Duration::from_secs(2);
const MIN_RATE_SAMPLES: usize = 16;
const MIN_RATE_SPAN: Duration = Duration::from_millis(500);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FrameKind {
    Source,
    Generated,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct MeasuredRates {
    pub displayed_fps: f64,
    pub generated_fps: f64,
}

#[derive(Clone, Debug, Default)]
struct RateWindow {
    samples: VecDeque<(Instant, bool)>,
}

impl RateWindow {
    fn clear(&mut self) {
        self.samples.clear();
    }

    fn record(&mut self, now: Instant, kind: FrameKind) {
        self.samples.push_back((now, kind == FrameKind::Generated));
        while let Some((oldest, _)) = self.samples.front() {
            if now.saturating_duration_since(*oldest) > RATE_WINDOW {
                self.samples.pop_front();
            } else {
                break;
            }
        }
    }

    fn rates(&self) -> Option<MeasuredRates> {
        if self.samples.len() < MIN_RATE_SAMPLES {
            return None;
        }
        let first = self.samples.front()?.0;
        let last = self.samples.back()?.0;
        let span = last.saturating_duration_since(first);
        if span < MIN_RATE_SPAN {
            return None;
        }
        let span_seconds = span.as_secs_f64();
        let generated = self
            .samples
            .iter()
            .filter(|(_, is_generated)| *is_generated)
            .count();
        Some(MeasuredRates {
            displayed_fps: self.samples.len().saturating_sub(1) as f64 / span_seconds,
            generated_fps: generated as f64 / span_seconds,
        })
    }
}

/// Maps elapsed time to the latest output slot due at the configured output
/// cadence.
pub(crate) fn slot_at(elapsed_ns: u128, output_fps: u32) -> u64 {
    if output_fps == 0 {
        return 0;
    }
    let slots = elapsed_ns.saturating_mul(u128::from(output_fps)) / 1_000_000_000;
    u64::try_from(slots).unwrap_or(u64::MAX)
}

/// For an output slot and integer interpolation factor, returns the source
/// frame index and the sub-phase in `0..factor`. Sub-phase zero is a real
/// source frame; larger values are generated in-between frames.
pub(crate) fn interpolation_plan(slot: u64, factor: u32) -> (u64, u32) {
    let factor = u64::from(factor.max(1));
    (slot / factor, (slot % factor) as u32)
}

/// Linear alpha-blend interpolation between two equally sized RGBA buffers.
///
/// The same weight is applied to all four channels (including alpha, which is
/// normally opaque in this lab). This is deliberately simple: it has no motion
/// vectors, occlusion handling, or AI model and can ghost on fast motion.
pub(crate) fn interpolate_frames(
    first: &[u8],
    second: &[u8],
    output: &mut [u8],
    numerator: u32,
    denominator: u32,
) -> Result<(), &'static str> {
    if first.len() != second.len() || first.len() != output.len() {
        return Err("frame buffers have different lengths");
    }
    if denominator == 0 || numerator > denominator {
        return Err("invalid interpolation fraction");
    }
    if numerator == 0 {
        output.copy_from_slice(first);
        return Ok(());
    }
    if numerator == denominator {
        output.copy_from_slice(second);
        return Ok(());
    }
    let inverse = denominator - numerator;
    let round = denominator / 2;
    for ((out_pixel, first_pixel), second_pixel) in output
        .chunks_exact_mut(4)
        .zip(first.chunks_exact(4))
        .zip(second.chunks_exact(4))
    {
        for channel in 0..4 {
            let blended = u32::from(first_pixel[channel]) * inverse
                + u32::from(second_pixel[channel]) * numerator
                + round;
            out_pixel[channel] = (blended / denominator) as u8;
        }
    }
    Ok(())
}

/// Renders a deterministic procedural RGBA test frame. The animation is driven
/// by the integer source frame index, so source frames are cheap to regenerate
/// and repeat identically in tests.
pub(crate) fn render_source_frame(index: u64, width: usize, height: usize, output: &mut Vec<u8>) {
    if width == 0 || height == 0 {
        output.clear();
        return;
    }
    let pixels = width.saturating_mul(height);
    output.resize(pixels.saturating_mul(4), 0);
    let width_f = width as f32;
    let height_f = height as f32;

    // Background: dark vertical/diagonal gradient with a static 32 px grid.
    for y in 0..height {
        let fy = y as f32 / height_f.max(1.0);
        for x in 0..width {
            let fx = x as f32 / width_f.max(1.0);
            let mix = (fx * 0.35 + fy * 0.65).clamp(0.0, 1.0);
            let mut red = 10.0 + 14.0 * mix;
            let mut green = 16.0 + 24.0 * mix;
            let mut blue = 28.0 + 40.0 * mix;
            if x % 32 == 0 || y % 32 == 0 {
                red += 18.0;
                green += 24.0;
                blue += 30.0;
            }
            let offset = (y * width + x) * 4;
            output[offset] = red.clamp(0.0, 255.0) as u8;
            output[offset + 1] = green.clamp(0.0, 255.0) as u8;
            output[offset + 2] = blue.clamp(0.0, 255.0) as u8;
            output[offset + 3] = 255;
        }
    }

    // Primary orb sweeps horizontally across the frame.
    let horizontal_cycle = (index % 96) as f32;
    let horizontal_phase = if horizontal_cycle < 48.0 {
        horizontal_cycle / 48.0
    } else {
        (96.0 - horizontal_cycle) / 48.0
    };
    let primary_x = width_f * (0.12 + 0.76 * horizontal_phase);
    let primary_y = height_f * (0.50 + 0.22 * ((index as f32) * 0.21).sin());
    draw_orb(
        output,
        width,
        height,
        primary_x,
        primary_y,
        height_f * 0.105,
        [86.0, 214.0, 199.0],
    );

    // Secondary orb moves in the opposite horizontal direction with a
    // different vertical phase, giving interpolation two moving objects.
    let secondary_cycle = ((index + 24) % 72) as f32;
    let secondary_phase = if secondary_cycle < 36.0 {
        secondary_cycle / 36.0
    } else {
        (72.0 - secondary_cycle) / 36.0
    };
    let secondary_x = width_f * (0.88 - 0.76 * secondary_phase);
    let secondary_y = height_f * (0.50 + 0.30 * ((index as f32) * 0.16).cos());
    draw_orb(
        output,
        width,
        height,
        secondary_x,
        secondary_y,
        height_f * 0.065,
        [250.0, 170.0, 92.0],
    );
}

fn draw_orb(
    output: &mut [u8],
    width: usize,
    height: usize,
    center_x: f32,
    center_y: f32,
    radius: f32,
    color: [f32; 3],
) {
    if radius <= 0.0 {
        return;
    }
    let min_x = ((center_x - radius - 1.0).floor().max(0.0)) as usize;
    let max_x = ((center_x + radius + 1.0).ceil().min(width as f32 - 1.0)) as usize;
    let min_y = ((center_y - radius - 1.0).floor().max(0.0)) as usize;
    let max_y = ((center_y + radius + 1.0).ceil().min(height as f32 - 1.0)) as usize;
    if min_x > max_x || min_y > max_y {
        return;
    }
    for y in min_y..=max_y {
        for x in min_x..=max_x {
            let dx = x as f32 + 0.5 - center_x;
            let dy = y as f32 + 0.5 - center_y;
            let distance = (dx * dx + dy * dy).sqrt();
            if distance > radius + 1.0 {
                continue;
            }
            let coverage = ((radius + 0.5 - distance) / 1.5).clamp(0.0, 1.0);
            let lift = (1.0 - (distance / radius).min(1.0)).powf(1.4) * 95.0;
            let orb_red = (color[0] + lift).min(255.0);
            let orb_green = (color[1] + lift * 0.35).min(255.0);
            let orb_blue = (color[2] + lift * 0.20).min(255.0);
            let offset = (y * width + x) * 4;
            let base_red = f32::from(output[offset]);
            let base_green = f32::from(output[offset + 1]);
            let base_blue = f32::from(output[offset + 2]);
            output[offset] = (base_red * (1.0 - coverage) + orb_red * coverage) as u8;
            output[offset + 1] = (base_green * (1.0 - coverage) + orb_green * coverage) as u8;
            output[offset + 2] = (base_blue * (1.0 - coverage) + orb_blue * coverage) as u8;
            output[offset + 3] = 255;
        }
    }
}

pub(crate) struct FrameLab {
    texture: Option<TextureHandle>,
    source_fps: u32,
    multiplier: u32,
    running: bool,
    run_started: Option<Instant>,
    next_slot: u64,
    source_a: Vec<u8>,
    source_b: Vec<u8>,
    source_a_index: Option<u64>,
    source_b_index: Option<u64>,
    ready: Vec<u8>,
    total_displayed: u64,
    total_generated: u64,
    total_source: u64,
    skipped_slots: u64,
    interpolation_time_us: u128,
    last_kind: Option<FrameKind>,
    window: RateWindow,
    last_rates: Option<MeasuredRates>,
}

impl FrameLab {
    pub(crate) fn new() -> Self {
        Self {
            texture: None,
            source_fps: 30,
            multiplier: 2,
            running: false,
            run_started: None,
            next_slot: 0,
            source_a: Vec::new(),
            source_b: Vec::new(),
            source_a_index: None,
            source_b_index: None,
            ready: Vec::new(),
            total_displayed: 0,
            total_generated: 0,
            total_source: 0,
            skipped_slots: 0,
            interpolation_time_us: 0,
            last_kind: None,
            window: RateWindow::default(),
            last_rates: None,
        }
    }

    pub(crate) fn is_running(&self) -> bool {
        self.running
    }

    pub(crate) fn stop(&mut self) {
        self.running = false;
        self.run_started = None;
    }

    fn reset(&mut self) {
        self.stop();
        self.texture = None;
        self.reset_run_state();
    }

    fn reset_run_state(&mut self) {
        self.next_slot = 0;
        self.source_a.clear();
        self.source_b.clear();
        self.source_a_index = None;
        self.source_b_index = None;
        self.total_displayed = 0;
        self.total_generated = 0;
        self.total_source = 0;
        self.skipped_slots = 0;
        self.interpolation_time_us = 0;
        self.last_kind = None;
        self.window.clear();
        self.last_rates = None;
    }

    fn begin_at(&mut self, now: Instant) {
        self.reset_run_state();
        self.running = true;
        self.run_started = Some(now);
    }

    fn start(&mut self) {
        self.begin_at(Instant::now());
    }

    fn ensure_source_pair(&mut self, first_index: u64, second_index: Option<u64>) {
        if self.source_a_index != Some(first_index) {
            if self.source_b_index == Some(first_index) {
                std::mem::swap(&mut self.source_a, &mut self.source_b);
                self.source_a_index = Some(first_index);
                self.source_b_index = None;
            } else {
                render_source_frame(first_index, LAB_WIDTH, LAB_HEIGHT, &mut self.source_a);
                self.source_a_index = Some(first_index);
                self.source_b_index = None;
            }
        }
        if let Some(second_index) = second_index {
            if self.source_b_index != Some(second_index) {
                render_source_frame(second_index, LAB_WIDTH, LAB_HEIGHT, &mut self.source_b);
                self.source_b_index = Some(second_index);
            }
        }
    }

    fn step(&mut self, now: Instant) -> Option<FrameKind> {
        if !self.running {
            return None;
        }
        let started = self.run_started?;
        let factor = self.multiplier.clamp(2, 4);
        let source_fps = self.source_fps.clamp(10, 60);
        let output_fps = source_fps.saturating_mul(factor);
        let elapsed_ns = now.saturating_duration_since(started).as_nanos();
        let due_slot = slot_at(elapsed_ns, output_fps);
        if due_slot < self.next_slot {
            return None;
        }
        let skipped = due_slot.saturating_sub(self.next_slot);
        self.skipped_slots = self.skipped_slots.saturating_add(skipped);
        self.next_slot = due_slot.saturating_add(1);

        let (source_index, subphase) = interpolation_plan(due_slot, factor);
        let needs_next = subphase > 0;
        self.ensure_source_pair(
            source_index,
            if needs_next {
                Some(source_index.saturating_add(1))
            } else {
                None
            },
        );
        let kind = if subphase == 0 {
            self.ready.clear();
            self.ready.extend_from_slice(&self.source_a);
            self.total_source = self.total_source.saturating_add(1);
            FrameKind::Source
        } else {
            if self.ready.len() != self.source_a.len() {
                self.ready.resize(self.source_a.len(), 0);
            }
            let started_compute = Instant::now();
            interpolate_frames(
                &self.source_a,
                &self.source_b,
                &mut self.ready,
                subphase,
                factor,
            )
            .ok()?;
            self.interpolation_time_us = self
                .interpolation_time_us
                .saturating_add(started_compute.elapsed().as_micros());
            self.total_generated = self.total_generated.saturating_add(1);
            FrameKind::Generated
        };
        self.total_displayed = self.total_displayed.saturating_add(1);
        self.window.record(now, kind);
        self.last_rates = self.window.rates();
        self.last_kind = Some(kind);
        Some(kind)
    }

    fn upload_texture(&mut self, ctx: &egui::Context) {
        let image = ColorImage::from_rgba_unmultiplied([LAB_WIDTH, LAB_HEIGHT], &self.ready);
        if let Some(texture) = &mut self.texture {
            texture.set(image, TextureOptions::LINEAR);
        } else {
            self.texture =
                Some(ctx.load_texture("frame_lab_canvas", image, TextureOptions::LINEAR));
        }
    }

    fn advance(&mut self, ctx: &egui::Context, now: Instant) {
        if self.step(now).is_some() {
            self.upload_texture(ctx);
        }
    }

    fn schedule_next_repaint(&self, ctx: &egui::Context, now: Instant) {
        if !self.running {
            return;
        }
        let Some(started) = self.run_started else {
            return;
        };
        let output_fps = self
            .source_fps
            .clamp(10, 60)
            .saturating_mul(self.multiplier.clamp(2, 4));
        let next_due_ns = u128::from(self.next_slot).saturating_mul(1_000_000_000)
            / u128::from(output_fps.max(1));
        let elapsed_ns = now.saturating_duration_since(started).as_nanos();
        if next_due_ns <= elapsed_ns {
            ctx.request_repaint();
        } else {
            let wait_ns = next_due_ns.saturating_sub(elapsed_ns);
            let wait_ns = u64::try_from(wait_ns).unwrap_or(u64::MAX);
            ctx.request_repaint_after(Duration::from_nanos(wait_ns));
        }
    }

    pub(crate) fn ui(&mut self, ui: &mut egui::Ui) {
        let muted = ui.visuals().weak_text_color();
        let text = ui.visuals().text_color();
        let warning = ui.visuals().warn_fg_color;

        ui.label(
            egui::RichText::new(
                "PC-local experimental frame interpolation lab. It renders a procedural test scene on this PC, inserts linearly blended intermediate frames, and measures the presented frames versus the generated intermediate frames in this window.",
            )
            .color(text),
        );
        ui.add_space(2.0);
        ui.label(
            egui::RichText::new(
                "Scope: this is not injected into external games, does not hook DirectX or bypass anti-cheat/DRM, and cannot be used inside Rocket League or other games. It is a test pattern for observing interpolation and real lab-side frame accounting, not a game FPS booster.",
            )
            .color(warning),
        );
        ui.add_space(8.0);

        let mut start_clicked = false;
        let mut stop_clicked = false;
        let mut reset_clicked = false;

        ui.add_enabled_ui(!self.running, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(egui::RichText::new("Source cadence").color(muted));
                ui.add(
                    egui::Slider::new(&mut self.source_fps, 10..=60)
                        .suffix(" FPS")
                        .clamping(egui::SliderClamping::Always),
                );
                ui.separator();
                ui.label(egui::RichText::new("Intermediate factor").color(muted));
                for factor in [2_u32, 3, 4] {
                    ui.selectable_value(
                        &mut self.multiplier,
                        factor,
                        format!("{factor}x"),
                    );
                }
            });
            ui.label(
                egui::RichText::new(
                    "Changing source cadence or factor is disabled while running; stop and start again to apply a new configuration.",
                )
                .small()
                .color(muted),
            );
        });

        ui.horizontal_wrapped(|ui| {
            if self.running {
                if ui.button("Stop frame lab").clicked() {
                    stop_clicked = true;
                }
            } else if ui.button("Start frame lab").clicked() {
                start_clicked = true;
            }
            let has_results = self.texture.is_some() || self.total_displayed > 0;
            if ui
                .add_enabled(
                    !self.running && has_results,
                    egui::Button::new("Reset frame lab"),
                )
                .clicked()
            {
                reset_clicked = true;
            }
            let output_fps = self.source_fps.saturating_mul(self.multiplier);
            ui.label(
                egui::RichText::new(format!(
                    "Target output cadence: {output_fps} FPS ({} source FPS x {}x)",
                    self.source_fps, self.multiplier
                ))
                .color(muted),
            );
        });

        if start_clicked {
            self.start();
        }
        if stop_clicked {
            self.stop();
        }
        if reset_clicked {
            self.reset();
        }

        let now = Instant::now();
        if self.running {
            self.advance(ui.ctx(), now);
        }

        ui.add_space(8.0);
        if let Some(texture) = &self.texture {
            let texture_id = texture.id();
            let available = ui.available_width().max(320.0);
            let display_width = (available - 4.0).clamp(320.0, 720.0);
            let display_height = display_width * (LAB_HEIGHT as f32 / LAB_WIDTH as f32);
            ui.add(egui::Image::new(egui::load::SizedTexture::new(
                texture_id,
                Vec2::new(display_width, display_height),
            )));
        } else {
            let placeholder_width = ui.available_width().clamp(320.0, 720.0);
            let (rect, _) = ui.allocate_exact_size(
                Vec2::new(placeholder_width, placeholder_width * 9.0 / 16.0),
                egui::Sense::hover(),
            );
            ui.painter()
                .rect_filled(rect, 8.0, ui.visuals().extreme_bg_color);
            ui.painter().text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                "Start the frame lab to render PC-local test frames",
                egui::FontId::proportional(16.0),
                muted,
            );
        }

        ui.add_space(6.0);
        let last_frame = match (self.last_kind, self.running) {
            (Some(FrameKind::Source), true) => "running - last new frame was a source frame",
            (Some(FrameKind::Generated), true) => {
                "running - last new frame was a generated intermediate"
            }
            (Some(FrameKind::Source), false) => "stopped - last new frame was a source frame",
            (Some(FrameKind::Generated), false) => {
                "stopped - last new frame was a generated intermediate"
            }
            (None, true) => "running - waiting for the first slot",
            (None, false) => "idle - not running",
        };
        ui.label(
            egui::RichText::new(format!(
                "Last lab frame: {last_frame}. Rates use a rolling {}-second window and are measured only inside this lab.",
                RATE_WINDOW.as_secs()
            ))
            .color(muted),
        );

        ui.add_space(4.0);
        let rates = self.last_rates;
        let displayed_rate = rates.map_or_else(
            || {
                if self.running {
                    "measuring (needs at least 0.5 s of samples)".to_owned()
                } else {
                    "-".to_owned()
                }
            },
            |rates| format!("{:.1} FPS", rates.displayed_fps),
        );
        let generated_rate = rates.map_or_else(
            || {
                if self.running {
                    "measuring (needs at least 0.5 s of samples)".to_owned()
                } else {
                    "-".to_owned()
                }
            },
            |rates| format!("{:.1} FPS", rates.generated_fps),
        );
        let compute_text = if self.total_generated == 0 {
            "-".to_owned()
        } else {
            let average = self.interpolation_time_us as f64 / self.total_generated as f64;
            format!(
                "{:.0} us average over {} generated frame(s)",
                average, self.total_generated
            )
        };

        egui::Grid::new("frame_lab_metrics")
            .num_columns(2)
            .striped(true)
            .spacing([18.0, 5.0])
            .show(ui, |ui| {
                ui.label(egui::RichText::new("Displayed FPS (lab canvas frames shown)").strong());
                ui.label(displayed_rate);
                ui.end_row();
                ui.label(
                    egui::RichText::new("Generated FPS (in-between frames inserted)").strong(),
                );
                ui.label(generated_rate);
                ui.end_row();
                ui.label("Cumulative frames: presented / generated / source");
                ui.label(format!(
                    "{} / {} / {}",
                    self.total_displayed, self.total_generated, self.total_source
                ));
                ui.end_row();
                ui.label("Skipped output slots (UI could not present in time)");
                ui.label(self.skipped_slots.to_string());
                ui.end_row();
                ui.label("Interpolation compute (PC CPU, software blend)");
                ui.label(compute_text);
                ui.end_row();
            });

        if self.skipped_slots > 0 {
            ui.add_space(4.0);
            ui.colored_label(
                warning,
                format!(
                    "{} scheduled output slot(s) were skipped because the UI/renderer did not present them in time; skipped slots are not counted as generated frames.",
                    self.skipped_slots
                ),
            );
        }
        ui.add_space(4.0);
        ui.label(
            egui::RichText::new(
                "Method: linear alpha blending between two neighboring procedural source frames. There is no motion compensation, occlusion reasoning, AI model, GPU frame generation, or phone computation. Ghosting and uneven motion are expected, and display refresh/vsync can cap the presented rate.",
            )
            .small()
            .color(muted),
        );

        if self.running {
            self.schedule_next_repaint(ui.ctx(), Instant::now());
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    fn slot_timing_and_interpolation_plan_are_exact() {
        assert_eq!(slot_at(0, 60), 0);
        assert_eq!(slot_at(999_999_999, 60), 59);
        assert_eq!(slot_at(1_000_000_000, 60), 60);
        assert_eq!(slot_at(123_456_789, 0), 0);
        assert_eq!(interpolation_plan(0, 1), (0, 0));
        assert_eq!(interpolation_plan(0, 2), (0, 0));
        assert_eq!(interpolation_plan(1, 2), (0, 1));
        assert_eq!(interpolation_plan(2, 2), (1, 0));
        assert_eq!(interpolation_plan(3, 2), (1, 1));
        assert_eq!(interpolation_plan(1, 3), (0, 1));
        assert_eq!(interpolation_plan(2, 3), (0, 2));
        assert_eq!(interpolation_plan(3, 3), (1, 0));
        assert_eq!(interpolation_plan(11, 4), (2, 3));
    }

    #[test]
    fn interpolation_handles_endpoints_midpoint_and_errors() {
        let first = [0_u8, 100, 255, 255, 10, 20, 30, 40];
        let second = [100_u8, 200, 0, 255, 50, 60, 70, 80];
        let mut output = [0_u8; 8];

        interpolate_frames(&first, &second, &mut output, 0, 2).unwrap();
        assert_eq!(output, first);
        interpolate_frames(&first, &second, &mut output, 2, 2).unwrap();
        assert_eq!(output, second);
        interpolate_frames(&first, &second, &mut output, 1, 2).unwrap();
        assert_eq!(output, [50, 150, 128, 255, 30, 40, 50, 60]);

        assert!(interpolate_frames(&first, &second, &mut [0_u8; 4], 1, 2).is_err());
        assert!(interpolate_frames(&first, &second, &mut output, 3, 2).is_err());
        assert!(interpolate_frames(&first, &second, &mut output, 1, 0).is_err());
    }

    #[test]
    fn procedural_frames_are_deterministic_opaque_and_moving() {
        let mut first = Vec::new();
        let mut first_again = Vec::new();
        let mut second = Vec::new();
        render_source_frame(0, 64, 36, &mut first);
        render_source_frame(0, 64, 36, &mut first_again);
        render_source_frame(1, 64, 36, &mut second);
        assert_eq!(first.len(), 64 * 36 * 4);
        assert_eq!(first, first_again);
        assert_ne!(first, second);
        assert!(first.chunks_exact(4).all(|pixel| pixel[3] == 255));
        assert!(second.chunks_exact(4).all(|pixel| pixel[3] == 255));

        render_source_frame(0, 0, 10, &mut first);
        assert!(first.is_empty());
    }

    #[test]
    fn rate_window_measures_presented_and_generated_rates() {
        let base = Instant::now();
        let mut window = RateWindow::default();
        for tick in 0..=120_u64 {
            let time = base + Duration::from_nanos(tick * 1_000_000_000 / 60);
            let kind = if tick % 2 == 0 {
                FrameKind::Source
            } else {
                FrameKind::Generated
            };
            window.record(time, kind);
        }
        let rates = window.rates().unwrap();
        assert!((rates.displayed_fps - 60.0).abs() < 0.01, "{rates:?}");
        assert!((rates.generated_fps - 30.0).abs() < 0.01, "{rates:?}");

        // Continuing at 60 FPS for another second should keep the rolling
        // window near 60 displayed / 30 generated FPS while pruning the old
        // end of the 2-second window.
        for tick in 121..=180_u64 {
            let time = base + Duration::from_nanos(tick * 1_000_000_000 / 60);
            let kind = if tick % 2 == 0 {
                FrameKind::Source
            } else {
                FrameKind::Generated
            };
            window.record(time, kind);
        }
        let rates = window.rates().unwrap();
        assert!((rates.displayed_fps - 60.0).abs() < 0.01, "{rates:?}");
        assert!((rates.generated_fps - 30.0).abs() < 0.01, "{rates:?}");
        assert!(window.samples.len() <= 122);
    }

    #[test]
    fn lab_step_generates_intermediates_and_reports_skips() {
        let mut lab = FrameLab::new();
        lab.source_fps = 30;
        lab.multiplier = 2;
        let base = Instant::now();
        lab.begin_at(base);
        assert_eq!(lab.step(base), Some(FrameKind::Source));
        assert_eq!(lab.step(base + Duration::from_millis(16)), None);
        assert_eq!(
            lab.step(base + Duration::from_millis(17)),
            Some(FrameKind::Generated)
        );
        assert_eq!(
            lab.step(base + Duration::from_millis(34)),
            Some(FrameKind::Source)
        );
        assert_eq!(
            lab.step(base + Duration::from_millis(100)),
            Some(FrameKind::Source)
        );
        assert_eq!(lab.total_displayed, 4);
        assert_eq!(lab.total_generated, 1);
        assert_eq!(lab.total_source, 3);
        assert_eq!(lab.skipped_slots, 3);
        assert_eq!(lab.source_a_index, Some(3));
        assert_eq!(lab.ready.len(), LAB_WIDTH * LAB_HEIGHT * 4);

        lab.stop();
        assert_eq!(lab.step(base + Duration::from_millis(200)), None);
        assert!(!lab.is_running());
    }
}
