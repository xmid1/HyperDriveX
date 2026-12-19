use std::collections::BTreeMap;

use crate::TransportError;

const PPM: u32 = 1_000_000;

/// Supported bearer classes. Bluetooth is control-only and never selected for
/// bulk storage I/O.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum TransportKind {
    Ethernet,
    WifiLan,
    UsbTethering,
    AdbForward,
    BluetoothControl,
}

impl TransportKind {
    #[must_use]
    pub const fn is_bulk_data(self) -> bool {
        !matches!(self, Self::BluetoothControl)
    }

    #[must_use]
    pub const fn is_control_only(self) -> bool {
        matches!(self, Self::BluetoothControl)
    }
}

/// Latest measured behavior for one bearer. Ratios are parts per million
/// (0..=1_000_000) to keep scoring deterministic and platform-independent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TransportMetrics {
    pub throughput_bytes_per_sec: u64,
    pub rtt_us: u32,
    pub loss_ppm: u32,
    pub reliability_ppm: u32,
    pub stability_ppm: u32,
    pub observed_at_ms: u64,
}

impl TransportMetrics {
    pub fn validate(&self) -> Result<(), TransportError> {
        if self.loss_ppm > PPM {
            return Err(TransportError::InvalidMetrics(
                "loss_ppm must be in 0..=1_000_000",
            ));
        }
        if self.reliability_ppm > PPM {
            return Err(TransportError::InvalidMetrics(
                "reliability_ppm must be in 0..=1_000_000",
            ));
        }
        if self.stability_ppm > PPM {
            return Err(TransportError::InvalidMetrics(
                "stability_ppm must be in 0..=1_000_000",
            ));
        }
        Ok(())
    }
}

/// Eligibility gates, scoring target, hysteresis, and per-bearer policy.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SelectionPolicy {
    pub min_throughput_bytes_per_sec: u64,
    pub target_throughput_bytes_per_sec: u64,
    pub max_rtt_us: u32,
    pub max_loss_ppm: u32,
    pub min_reliability_ppm: u32,
    pub min_stability_ppm: u32,
    pub max_metric_age_ms: u64,
    pub min_dwell_ms: u64,
    pub switch_score_margin: u32,
    pub allow_wifi_lan: bool,
    pub allow_ethernet: bool,
    pub allow_usb_tethering: bool,
    pub allow_adb_forward: bool,
}

impl Default for SelectionPolicy {
    fn default() -> Self {
        Self {
            min_throughput_bytes_per_sec: 1_000_000,
            target_throughput_bytes_per_sec: 50_000_000,
            max_rtt_us: 250_000,
            max_loss_ppm: 100_000,
            min_reliability_ppm: 900_000,
            min_stability_ppm: 850_000,
            max_metric_age_ms: 5_000,
            min_dwell_ms: 10_000,
            switch_score_margin: 50_000,
            allow_wifi_lan: true,
            allow_ethernet: true,
            allow_usb_tethering: true,
            allow_adb_forward: true,
        }
    }
}

impl SelectionPolicy {
    pub fn validate(&self) -> Result<(), TransportError> {
        if self.min_throughput_bytes_per_sec == 0 {
            return Err(TransportError::InvalidConfiguration(
                "min_throughput_bytes_per_sec must be nonzero",
            ));
        }
        if self.target_throughput_bytes_per_sec == 0 {
            return Err(TransportError::InvalidConfiguration(
                "target_throughput_bytes_per_sec must be nonzero",
            ));
        }
        if self.max_rtt_us == 0 {
            return Err(TransportError::InvalidConfiguration(
                "max_rtt_us must be nonzero",
            ));
        }
        if self.max_loss_ppm > PPM {
            return Err(TransportError::InvalidConfiguration(
                "max_loss_ppm must be in 0..=1_000_000",
            ));
        }
        if self.min_reliability_ppm > PPM {
            return Err(TransportError::InvalidConfiguration(
                "min_reliability_ppm must be in 0..=1_000_000",
            ));
        }
        if self.min_stability_ppm > PPM {
            return Err(TransportError::InvalidConfiguration(
                "min_stability_ppm must be in 0..=1_000_000",
            ));
        }
        if self.max_metric_age_ms == 0 {
            return Err(TransportError::InvalidConfiguration(
                "max_metric_age_ms must be nonzero",
            ));
        }
        if self.switch_score_margin > PPM {
            return Err(TransportError::InvalidConfiguration(
                "switch_score_margin must be in 0..=1_000_000",
            ));
        }
        if !(self.allow_wifi_lan
            || self.allow_ethernet
            || self.allow_usb_tethering
            || self.allow_adb_forward)
        {
            return Err(TransportError::InvalidConfiguration(
                "at least one bulk transport must be allowed",
            ));
        }
        Ok(())
    }

    fn allows(&self, kind: TransportKind) -> bool {
        match kind {
            TransportKind::Ethernet => self.allow_ethernet,
            TransportKind::WifiLan => self.allow_wifi_lan,
            TransportKind::UsbTethering => self.allow_usb_tethering,
            TransportKind::AdbForward => self.allow_adb_forward,
            TransportKind::BluetoothControl => false,
        }
    }
}

/// Relative weights for the five score components. At least one weight must be
/// nonzero.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScoreWeights {
    pub throughput: u32,
    pub latency: u32,
    pub loss: u32,
    pub reliability: u32,
    pub stability: u32,
}

impl Default for ScoreWeights {
    fn default() -> Self {
        Self {
            throughput: 40,
            latency: 20,
            loss: 15,
            reliability: 15,
            stability: 10,
        }
    }
}

impl ScoreWeights {
    fn validate(&self) -> Result<(), TransportError> {
        if self.total_weight() == 0 {
            return Err(TransportError::InvalidConfiguration(
                "score weight sum must be nonzero",
            ));
        }
        Ok(())
    }

    fn total_weight(&self) -> u64 {
        u64::from(self.throughput)
            + u64::from(self.latency)
            + u64::from(self.loss)
            + u64::from(self.reliability)
            + u64::from(self.stability)
    }
}

/// Normalized component and total scores on a 0..=1_000_000 scale.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TransportScore {
    pub total_ppm: u32,
    pub throughput_ppm: u32,
    pub latency_ppm: u32,
    pub loss_ppm: u32,
    pub reliability_ppm: u32,
    pub stability_ppm: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SelectionReason {
    Initial,
    KeptCurrent,
    Switched,
    NoEligibleTransport,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SelectionDecision {
    pub at_ms: u64,
    pub previous: Option<TransportKind>,
    pub selected: Option<TransportKind>,
    pub score: Option<TransportScore>,
    pub changed: bool,
    pub reason: SelectionReason,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct SelectedTransport {
    kind: TransportKind,
    since_ms: u64,
    score: TransportScore,
}

/// Measured-bearer selector with eligibility gates, weighted scoring, dwell time,
/// and a score margin before switching away from a healthy current bearer.
#[derive(Debug)]
pub struct AdaptiveTransport {
    policy: SelectionPolicy,
    weights: ScoreWeights,
    candidates: BTreeMap<TransportKind, TransportMetrics>,
    current: Option<SelectedTransport>,
    last_decision: Option<SelectionDecision>,
}

impl AdaptiveTransport {
    pub fn new(policy: SelectionPolicy, weights: ScoreWeights) -> Result<Self, TransportError> {
        policy.validate()?;
        weights.validate()?;
        Ok(Self {
            policy,
            weights,
            candidates: BTreeMap::new(),
            current: None,
            last_decision: None,
        })
    }

    #[must_use]
    pub fn policy(&self) -> &SelectionPolicy {
        &self.policy
    }

    #[must_use]
    pub fn weights(&self) -> &ScoreWeights {
        &self.weights
    }

    #[must_use]
    pub fn current(&self) -> Option<TransportKind> {
        self.current.map(|selected| selected.kind)
    }

    #[must_use]
    pub fn current_since_ms(&self) -> Option<u64> {
        self.current.map(|selected| selected.since_ms)
    }

    #[must_use]
    pub fn last_decision(&self) -> Option<&SelectionDecision> {
        self.last_decision.as_ref()
    }

    #[must_use]
    pub fn metrics(&self, kind: TransportKind) -> Option<&TransportMetrics> {
        self.candidates.get(&kind)
    }

    pub fn report_metrics(
        &mut self,
        kind: TransportKind,
        metrics: TransportMetrics,
    ) -> Result<(), TransportError> {
        if !kind.is_bulk_data() {
            return Err(TransportError::UnsupportedTransport(kind));
        }
        metrics.validate()?;
        self.candidates.insert(kind, metrics);
        Ok(())
    }

    pub fn mark_unavailable(&mut self, kind: TransportKind) -> Option<TransportMetrics> {
        self.candidates.remove(&kind)
    }

    /// Returns a score only when the bearer is allowed, bulk-capable, fresh, and
    /// meets every configured threshold.
    #[must_use]
    pub fn score(
        &self,
        now_ms: u64,
        kind: TransportKind,
        metrics: &TransportMetrics,
    ) -> Option<TransportScore> {
        if !kind.is_bulk_data() || !self.policy.allows(kind) {
            return None;
        }
        if metrics.validate().is_err() {
            return None;
        }
        let age_ms = now_ms.checked_sub(metrics.observed_at_ms)?;
        if age_ms > self.policy.max_metric_age_ms {
            return None;
        }
        if metrics.throughput_bytes_per_sec < self.policy.min_throughput_bytes_per_sec
            || metrics.rtt_us > self.policy.max_rtt_us
            || metrics.loss_ppm > self.policy.max_loss_ppm
            || metrics.reliability_ppm < self.policy.min_reliability_ppm
            || metrics.stability_ppm < self.policy.min_stability_ppm
        {
            return None;
        }

        let throughput_ppm = scaled_ppm(
            metrics.throughput_bytes_per_sec,
            self.policy.target_throughput_bytes_per_sec,
        );
        let latency_ppm = if metrics.rtt_us == 0 {
            PPM
        } else {
            PPM - scaled_ppm(u64::from(metrics.rtt_us), u64::from(self.policy.max_rtt_us))
        };
        let loss_ppm = PPM - metrics.loss_ppm;
        let reliability_ppm = metrics.reliability_ppm;
        let stability_ppm = metrics.stability_ppm;
        let weighted = u64::from(throughput_ppm) * u64::from(self.weights.throughput)
            + u64::from(latency_ppm) * u64::from(self.weights.latency)
            + u64::from(loss_ppm) * u64::from(self.weights.loss)
            + u64::from(reliability_ppm) * u64::from(self.weights.reliability)
            + u64::from(stability_ppm) * u64::from(self.weights.stability);
        let total_ppm = u32::try_from(weighted / self.weights.total_weight())
            .unwrap_or(PPM)
            .min(PPM);
        Some(TransportScore {
            total_ppm,
            throughput_ppm,
            latency_ppm,
            loss_ppm,
            reliability_ppm,
            stability_ppm,
        })
    }

    /// Evaluates all measured bearers and applies dwell/margin hysteresis.
    pub fn select(&mut self, now_ms: u64) -> SelectionDecision {
        let previous = self.current.map(|selected| selected.kind);
        let current_info = self.current.and_then(|current| {
            self.candidates
                .get(&current.kind)
                .and_then(|metrics| self.score(now_ms, current.kind, metrics))
                .map(|score| (current.kind, current.since_ms, score))
        });

        let mut best: Option<(TransportKind, TransportScore)> = None;
        for (kind, metrics) in &self.candidates {
            let Some(candidate_score) = self.score(now_ms, *kind, metrics) else {
                continue;
            };
            let replace = match best {
                None => true,
                Some((best_kind, best_score)) => {
                    candidate_score.total_ppm > best_score.total_ppm
                        || (candidate_score.total_ppm == best_score.total_ppm && *kind < best_kind)
                }
            };
            if replace {
                best = Some((*kind, candidate_score));
            }
        }

        let (selected, score, reason) = match (current_info, best) {
            (Some((current_kind, since_ms, current_score)), Some((best_kind, best_score))) => {
                if best_kind == current_kind {
                    self.current = Some(SelectedTransport {
                        kind: current_kind,
                        since_ms,
                        score: current_score,
                    });
                    (
                        Some(current_kind),
                        Some(current_score),
                        SelectionReason::KeptCurrent,
                    )
                } else {
                    let dwell_met = now_ms.saturating_sub(since_ms) >= self.policy.min_dwell_ms;
                    let margin_met = best_score.total_ppm
                        >= current_score
                            .total_ppm
                            .saturating_add(self.policy.switch_score_margin);
                    if dwell_met && margin_met {
                        self.current = Some(SelectedTransport {
                            kind: best_kind,
                            since_ms: now_ms,
                            score: best_score,
                        });
                        (Some(best_kind), Some(best_score), SelectionReason::Switched)
                    } else {
                        self.current = Some(SelectedTransport {
                            kind: current_kind,
                            since_ms,
                            score: current_score,
                        });
                        (
                            Some(current_kind),
                            Some(current_score),
                            SelectionReason::KeptCurrent,
                        )
                    }
                }
            }
            (Some((current_kind, since_ms, current_score)), None) => {
                self.current = Some(SelectedTransport {
                    kind: current_kind,
                    since_ms,
                    score: current_score,
                });
                (
                    Some(current_kind),
                    Some(current_score),
                    SelectionReason::KeptCurrent,
                )
            }
            (None, Some((best_kind, best_score))) => {
                self.current = Some(SelectedTransport {
                    kind: best_kind,
                    since_ms: now_ms,
                    score: best_score,
                });
                let reason = if previous.is_some() {
                    SelectionReason::Switched
                } else {
                    SelectionReason::Initial
                };
                (Some(best_kind), Some(best_score), reason)
            }
            (None, None) => {
                self.current = None;
                (None, None, SelectionReason::NoEligibleTransport)
            }
        };

        let decision = SelectionDecision {
            at_ms: now_ms,
            previous,
            selected,
            score,
            changed: selected != previous,
            reason,
        };
        self.last_decision = Some(decision.clone());
        decision
    }
}

fn scaled_ppm(numerator: u64, denominator: u64) -> u32 {
    debug_assert!(denominator != 0);
    let scaled = u128::from(numerator) * u128::from(PPM) / u128::from(denominator);
    u32::try_from(scaled.min(u128::from(PPM))).unwrap_or(PPM)
}
