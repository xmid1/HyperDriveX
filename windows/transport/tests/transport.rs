#![allow(clippy::unwrap_used)]

use hyperdrive_transport::{
    AdaptiveTransport, ChunkSizer, ChunkSizingPolicy, MigrationAction, MigrationController,
    MigrationPhase, MigrationTimeouts, ScoreWeights, SelectionPolicy, SelectionReason,
    TransportError, TransportKind, TransportMetrics,
};

fn metrics(
    throughput: u64,
    rtt_us: u32,
    loss_ppm: u32,
    reliability_ppm: u32,
    stability_ppm: u32,
    observed_at_ms: u64,
) -> TransportMetrics {
    TransportMetrics {
        throughput_bytes_per_sec: throughput,
        rtt_us,
        loss_ppm,
        reliability_ppm,
        stability_ppm,
        observed_at_ms,
    }
}

fn perfect(at_ms: u64) -> TransportMetrics {
    metrics(100_000_000, 0, 0, 1_000_000, 1_000_000, at_ms)
}

fn policy() -> SelectionPolicy {
    SelectionPolicy {
        min_throughput_bytes_per_sec: 1_000_000,
        target_throughput_bytes_per_sec: 100_000_000,
        max_rtt_us: 100_000,
        max_loss_ppm: 100_000,
        min_reliability_ppm: 900_000,
        min_stability_ppm: 800_000,
        max_metric_age_ms: 60_000,
        min_dwell_ms: 5_000,
        switch_score_margin: 50_000,
        allow_wifi_lan: true,
        allow_ethernet: true,
        allow_usb_tethering: true,
        allow_adb_forward: true,
    }
}

#[test]
fn scores_and_selects_best_eligible_bearer() {
    let mut engine = AdaptiveTransport::new(policy(), ScoreWeights::default()).unwrap();
    let ethernet = metrics(50_000_000, 10_000, 0, 1_000_000, 1_000_000, 100);
    engine
        .report_metrics(TransportKind::Ethernet, ethernet)
        .unwrap();
    assert_eq!(
        engine
            .score(100, TransportKind::Ethernet, &ethernet)
            .unwrap(),
        hyperdrive_transport::TransportScore {
            total_ppm: 780_000,
            throughput_ppm: 500_000,
            latency_ppm: 900_000,
            loss_ppm: 1_000_000,
            reliability_ppm: 1_000_000,
            stability_ppm: 1_000_000,
        }
    );

    engine
        .report_metrics(TransportKind::WifiLan, perfect(100))
        .unwrap();
    let decision = engine.select(100);
    assert_eq!(decision.previous, None);
    assert_eq!(decision.selected, Some(TransportKind::WifiLan));
    assert_eq!(decision.reason, SelectionReason::Initial);
    assert!(decision.changed);
    assert_eq!(decision.score.unwrap().total_ppm, 1_000_000);
    assert_eq!(engine.current(), Some(TransportKind::WifiLan));
    assert_eq!(engine.current_since_ms(), Some(100));

    assert_eq!(
        engine
            .report_metrics(TransportKind::BluetoothControl, perfect(100))
            .unwrap_err(),
        TransportError::UnsupportedTransport(TransportKind::BluetoothControl)
    );
    assert!(TransportKind::BluetoothControl.is_control_only());
    assert!(!TransportKind::BluetoothControl.is_bulk_data());
    assert!(TransportKind::AdbForward.is_bulk_data());

    engine.mark_unavailable(TransportKind::WifiLan);
    let decision = engine.select(200);
    assert_eq!(decision.previous, Some(TransportKind::WifiLan));
    assert_eq!(decision.selected, Some(TransportKind::Ethernet));
    assert_eq!(decision.reason, SelectionReason::Switched);
    assert!(decision.changed);
    assert_eq!(engine.current_since_ms(), Some(200));

    engine.mark_unavailable(TransportKind::Ethernet);
    let decision = engine.select(300);
    assert_eq!(decision.previous, Some(TransportKind::Ethernet));
    assert_eq!(decision.selected, None);
    assert_eq!(decision.reason, SelectionReason::NoEligibleTransport);
    assert!(decision.changed);
    assert!(engine.current().is_none());

    let mut invalid = perfect(300);
    invalid.loss_ppm = 1_000_001;
    assert_eq!(
        engine
            .report_metrics(TransportKind::UsbTethering, invalid)
            .unwrap_err(),
        TransportError::InvalidMetrics("loss_ppm must be in 0..=1_000_000")
    );
}

#[test]
fn rejects_stale_future_and_below_threshold_metrics() {
    let mut strict_policy = policy();
    strict_policy.max_metric_age_ms = 1_000;
    let engine = AdaptiveTransport::new(strict_policy, ScoreWeights::default()).unwrap();
    let good = metrics(1_000_000, 100_000, 100_000, 900_000, 800_000, 100);
    assert!(engine.score(1_100, TransportKind::WifiLan, &good).is_some());
    assert!(engine.score(1_101, TransportKind::WifiLan, &good).is_none());
    assert!(engine.score(99, TransportKind::WifiLan, &good).is_none());

    let mut low_throughput = good;
    low_throughput.throughput_bytes_per_sec = 999_999;
    assert!(engine
        .score(100, TransportKind::WifiLan, &low_throughput)
        .is_none());

    let mut high_latency = good;
    high_latency.rtt_us = 100_001;
    assert!(engine
        .score(100, TransportKind::WifiLan, &high_latency)
        .is_none());

    let mut high_loss = good;
    high_loss.loss_ppm = 100_001;
    assert!(engine
        .score(100, TransportKind::WifiLan, &high_loss)
        .is_none());

    let mut low_reliability = good;
    low_reliability.reliability_ppm = 899_999;
    assert!(engine
        .score(100, TransportKind::WifiLan, &low_reliability)
        .is_none());

    let mut low_stability = good;
    low_stability.stability_ppm = 799_999;
    assert!(engine
        .score(100, TransportKind::WifiLan, &low_stability)
        .is_none());

    let mut invalid = good;
    invalid.stability_ppm = 1_000_001;
    assert!(engine
        .score(100, TransportKind::WifiLan, &invalid)
        .is_none());
}

#[test]
fn hysteresis_requires_dwell_and_score_margin() {
    let mut engine = AdaptiveTransport::new(policy(), ScoreWeights::default()).unwrap();
    engine
        .report_metrics(
            TransportKind::Ethernet,
            metrics(100_000_000, 10_000, 0, 1_000_000, 1_000_000, 0),
        )
        .unwrap();
    let initial = engine.select(0);
    assert_eq!(initial.selected, Some(TransportKind::Ethernet));
    assert_eq!(initial.reason, SelectionReason::Initial);

    engine
        .report_metrics(TransportKind::WifiLan, perfect(100))
        .unwrap();

    let early = engine.select(100);
    assert_eq!(early.selected, Some(TransportKind::Ethernet));
    assert_eq!(early.reason, SelectionReason::KeptCurrent);
    assert!(!early.changed);

    let margin_blocked = engine.select(5_000);
    assert_eq!(margin_blocked.selected, Some(TransportKind::Ethernet));
    assert_eq!(margin_blocked.reason, SelectionReason::KeptCurrent);

    engine
        .report_metrics(
            TransportKind::Ethernet,
            metrics(100_000_000, 100_000, 0, 1_000_000, 1_000_000, 5_000),
        )
        .unwrap();
    let switched = engine.select(5_001);
    assert_eq!(switched.previous, Some(TransportKind::Ethernet));
    assert_eq!(switched.selected, Some(TransportKind::WifiLan));
    assert_eq!(switched.reason, SelectionReason::Switched);
    assert!(switched.changed);
    assert_eq!(engine.current_since_ms(), Some(5_001));

    engine
        .report_metrics(
            TransportKind::Ethernet,
            metrics(100_000_000, 10_000, 0, 1_000_000, 1_000_000, 6_000),
        )
        .unwrap();
    let kept_for_dwell = engine.select(6_000);
    assert_eq!(kept_for_dwell.selected, Some(TransportKind::WifiLan));
    assert_eq!(kept_for_dwell.reason, SelectionReason::KeptCurrent);

    let kept_for_margin = engine.select(10_001);
    assert_eq!(kept_for_margin.selected, Some(TransportKind::WifiLan));
    assert_eq!(kept_for_margin.reason, SelectionReason::KeptCurrent);
}

#[test]
fn policy_validation_and_disabled_bearers() {
    let mut invalid = policy();
    invalid.min_throughput_bytes_per_sec = 0;
    assert!(matches!(
        AdaptiveTransport::new(invalid, ScoreWeights::default()),
        Err(TransportError::InvalidConfiguration(_))
    ));

    let mut invalid = policy();
    invalid.target_throughput_bytes_per_sec = 0;
    assert!(matches!(
        AdaptiveTransport::new(invalid, ScoreWeights::default()),
        Err(TransportError::InvalidConfiguration(_))
    ));

    let mut invalid = policy();
    invalid.max_rtt_us = 0;
    assert!(matches!(
        AdaptiveTransport::new(invalid, ScoreWeights::default()),
        Err(TransportError::InvalidConfiguration(_))
    ));

    let mut invalid = policy();
    invalid.max_metric_age_ms = 0;
    assert!(matches!(
        AdaptiveTransport::new(invalid, ScoreWeights::default()),
        Err(TransportError::InvalidConfiguration(_))
    ));

    let mut invalid = policy();
    invalid.switch_score_margin = 1_000_001;
    assert!(matches!(
        AdaptiveTransport::new(invalid, ScoreWeights::default()),
        Err(TransportError::InvalidConfiguration(_))
    ));

    let mut invalid = policy();
    invalid.allow_wifi_lan = false;
    invalid.allow_ethernet = false;
    invalid.allow_usb_tethering = false;
    invalid.allow_adb_forward = false;
    assert!(matches!(
        AdaptiveTransport::new(invalid, ScoreWeights::default()),
        Err(TransportError::InvalidConfiguration(_))
    ));

    let zero_weights = ScoreWeights {
        throughput: 0,
        latency: 0,
        loss: 0,
        reliability: 0,
        stability: 0,
    };
    assert!(matches!(
        AdaptiveTransport::new(policy(), zero_weights),
        Err(TransportError::InvalidConfiguration(_))
    ));

    let mut no_adb = policy();
    no_adb.allow_adb_forward = false;
    let mut engine = AdaptiveTransport::new(no_adb, ScoreWeights::default()).unwrap();
    engine
        .report_metrics(TransportKind::AdbForward, perfect(100))
        .unwrap();
    let decision = engine.select(100);
    assert_eq!(decision.selected, None);
    assert_eq!(decision.reason, SelectionReason::NoEligibleTransport);

    engine
        .report_metrics(TransportKind::UsbTethering, perfect(100))
        .unwrap();
    assert_eq!(
        engine.select(101).selected,
        Some(TransportKind::UsbTethering)
    );
}

#[test]
fn chunk_sizer_grows_slowly_and_caps_at_max() {
    let mut sizer = ChunkSizer::new(ChunkSizingPolicy {
        min_blocks: 1,
        initial_blocks: 1,
        max_blocks: 10,
        successes_before_growth: 3,
        failures_before_shrink: 2,
        growth_step_blocks: 2,
    })
    .unwrap();
    assert_eq!(sizer.current_blocks(), 1);
    assert_eq!(sizer.record_success(), 1);
    assert_eq!(sizer.record_success(), 1);
    assert_eq!(sizer.record_success(), 3);
    assert_eq!(sizer.record_success(), 3);
    assert_eq!(sizer.record_success(), 3);
    assert_eq!(sizer.record_success(), 5);
    assert_eq!(sizer.record_success(), 5);
    assert_eq!(sizer.record_success(), 5);
    assert_eq!(sizer.record_success(), 7);
    assert_eq!(sizer.record_success(), 7);
    assert_eq!(sizer.record_success(), 7);
    assert_eq!(sizer.record_success(), 9);
    assert_eq!(sizer.record_success(), 9);
    assert_eq!(sizer.record_success(), 9);
    assert_eq!(sizer.record_success(), 10);
    assert_eq!(sizer.record_success(), 10);
    assert_eq!(sizer.record_success(), 10);
    assert_eq!(sizer.record_success(), 10);
}

#[test]
fn chunk_sizer_shrinks_after_failures_and_has_floor() {
    let mut sizer = ChunkSizer::new(ChunkSizingPolicy {
        min_blocks: 1,
        initial_blocks: 8,
        max_blocks: 16,
        successes_before_growth: 2,
        failures_before_shrink: 2,
        growth_step_blocks: 4,
    })
    .unwrap();
    assert_eq!(sizer.record_failure(), 8);
    assert_eq!(sizer.record_success(), 8);
    assert_eq!(sizer.record_failure(), 8);
    assert_eq!(sizer.record_failure(), 4);
    assert_eq!(sizer.record_failure(), 4);
    assert_eq!(sizer.record_failure(), 2);
    assert_eq!(sizer.record_failure(), 2);
    assert_eq!(sizer.record_failure(), 1);
    assert_eq!(sizer.record_failure(), 1);
    assert_eq!(sizer.record_failure(), 1);
    assert_eq!(sizer.current_blocks(), 1);
}

#[test]
fn chunk_policy_validation_rejects_bad_bounds() {
    let good = ChunkSizingPolicy {
        min_blocks: 1,
        initial_blocks: 2,
        max_blocks: 4,
        successes_before_growth: 2,
        failures_before_shrink: 2,
        growth_step_blocks: 1,
    };
    assert!(ChunkSizer::new(good).is_ok());
    for bad in [
        ChunkSizingPolicy {
            min_blocks: 0,
            ..good
        },
        ChunkSizingPolicy {
            max_blocks: 0,
            initial_blocks: 0,
            ..good
        },
        ChunkSizingPolicy {
            initial_blocks: 3,
            max_blocks: 2,
            ..good
        },
        ChunkSizingPolicy {
            initial_blocks: 0,
            ..good
        },
        ChunkSizingPolicy {
            successes_before_growth: 0,
            ..good
        },
        ChunkSizingPolicy {
            failures_before_shrink: 0,
            ..good
        },
        ChunkSizingPolicy {
            growth_step_blocks: 0,
            ..good
        },
    ] {
        assert!(matches!(
            ChunkSizer::new(bad),
            Err(TransportError::InvalidConfiguration(_))
        ));
    }
}

fn timeouts() -> MigrationTimeouts {
    MigrationTimeouts {
        connect_timeout_ms: 1_000,
        verify_timeout_ms: 2_000,
    }
}

#[test]
fn planned_migration_orders_quiesce_suspend_connect_reset_resume() {
    let mut controller = MigrationController::new(TransportKind::Ethernet, timeouts()).unwrap();
    assert!(controller.io_allowed());
    assert_eq!(controller.active_transport(), Some(TransportKind::Ethernet));

    assert_eq!(
        controller
            .start_planned_migration(TransportKind::WifiLan, 100)
            .unwrap(),
        vec![MigrationAction::StopNewIo]
    );
    assert!(!controller.io_allowed());
    assert_eq!(
        controller.phase(),
        MigrationPhase::Draining {
            from: TransportKind::Ethernet,
            target: TransportKind::WifiLan,
        }
    );
    assert_eq!(controller.deadline_ms(), None);

    assert_eq!(
        controller.on_drained(200).unwrap(),
        vec![
            MigrationAction::SuspendSession,
            MigrationAction::Connect {
                transport: TransportKind::WifiLan,
            },
        ]
    );
    assert_eq!(
        controller.phase(),
        MigrationPhase::Connecting {
            target: TransportKind::WifiLan,
        }
    );
    assert_eq!(controller.deadline_ms(), Some(1_200));

    assert_eq!(
        controller.on_transport_connected(300).unwrap(),
        vec![MigrationAction::BeginReset]
    );
    assert_eq!(
        controller.phase(),
        MigrationPhase::Verifying {
            target: TransportKind::WifiLan,
        }
    );
    assert_eq!(controller.deadline_ms(), Some(2_300));

    assert_eq!(
        controller.on_session_ready(400).unwrap(),
        vec![MigrationAction::ResumeIo {
            transport: TransportKind::WifiLan,
        }]
    );
    assert_eq!(
        controller.phase(),
        MigrationPhase::Active {
            transport: TransportKind::WifiLan,
        }
    );
    assert!(controller.io_allowed());
    assert_eq!(controller.deadline_ms(), None);
}

#[test]
fn transport_loss_handles_known_and_unknown_targets() {
    let mut controller = MigrationController::new(TransportKind::Ethernet, timeouts()).unwrap();
    assert_eq!(
        controller
            .on_transport_lost(Some(TransportKind::UsbTethering), 100)
            .unwrap(),
        vec![
            MigrationAction::StopNewIo,
            MigrationAction::SuspendSession,
            MigrationAction::Connect {
                transport: TransportKind::UsbTethering,
            },
        ]
    );
    assert_eq!(controller.deadline_ms(), Some(1_100));
    assert_eq!(
        controller.on_connect_failed().unwrap(),
        Vec::<MigrationAction>::new()
    );
    assert_eq!(
        controller.phase(),
        MigrationPhase::Disconnected { target: None }
    );
    assert_eq!(
        controller
            .select_target(TransportKind::AdbForward, 200)
            .unwrap(),
        vec![MigrationAction::Connect {
            transport: TransportKind::AdbForward,
        }]
    );
    assert_eq!(controller.deadline_ms(), Some(1_200));

    let mut controller = MigrationController::new(TransportKind::Ethernet, timeouts()).unwrap();
    assert_eq!(
        controller.on_transport_lost(None, 100).unwrap(),
        vec![MigrationAction::StopNewIo, MigrationAction::SuspendSession]
    );
    assert_eq!(
        controller.phase(),
        MigrationPhase::Disconnected { target: None }
    );
    assert_eq!(controller.deadline_ms(), None);
    assert_eq!(
        controller
            .select_target(TransportKind::WifiLan, 150)
            .unwrap(),
        vec![MigrationAction::Connect {
            transport: TransportKind::WifiLan,
        }]
    );
    assert_eq!(
        controller.on_transport_connected(200).unwrap(),
        vec![MigrationAction::BeginReset]
    );
    assert_eq!(
        controller.on_session_ready(300).unwrap(),
        vec![MigrationAction::ResumeIo {
            transport: TransportKind::WifiLan,
        }]
    );
}

#[test]
fn migration_deadlines_and_failure_stop_io() {
    let mut controller = MigrationController::new(TransportKind::Ethernet, timeouts()).unwrap();
    controller
        .on_transport_lost(Some(TransportKind::WifiLan), 100)
        .unwrap();
    assert_eq!(
        controller.tick(1_099).unwrap(),
        Vec::<MigrationAction>::new()
    );
    assert!(!controller.io_allowed());
    assert_eq!(
        controller.tick(1_100).unwrap(),
        vec![MigrationAction::StopNewIo]
    );
    assert_eq!(controller.phase(), MigrationPhase::Failed);
    assert_eq!(controller.deadline_ms(), None);

    let mut controller = MigrationController::new(TransportKind::Ethernet, timeouts()).unwrap();
    controller
        .on_transport_lost(Some(TransportKind::WifiLan), 100)
        .unwrap();
    controller.on_transport_connected(200).unwrap();
    assert_eq!(
        controller.tick(2_199).unwrap(),
        Vec::<MigrationAction>::new()
    );
    assert_eq!(
        controller.tick(2_200).unwrap(),
        vec![MigrationAction::StopNewIo]
    );
    assert_eq!(controller.phase(), MigrationPhase::Failed);

    let mut controller = MigrationController::new(TransportKind::Ethernet, timeouts()).unwrap();
    controller
        .start_planned_migration(TransportKind::WifiLan, 100)
        .unwrap();
    assert_eq!(
        controller.on_migration_failed().unwrap(),
        vec![MigrationAction::StopNewIo]
    );
    assert_eq!(controller.phase(), MigrationPhase::Failed);
    assert!(!controller.io_allowed());
}

#[test]
fn migration_rejects_invalid_transitions_and_control_transport() {
    assert_eq!(
        MigrationController::new(TransportKind::BluetoothControl, timeouts()).unwrap_err(),
        TransportError::UnsupportedTransport(TransportKind::BluetoothControl)
    );
    let mut bad_timeouts = timeouts();
    bad_timeouts.connect_timeout_ms = 0;
    assert!(matches!(
        MigrationController::new(TransportKind::Ethernet, bad_timeouts),
        Err(TransportError::InvalidConfiguration(_))
    ));
    let mut bad_timeouts = timeouts();
    bad_timeouts.verify_timeout_ms = 0;
    assert!(matches!(
        MigrationController::new(TransportKind::Ethernet, bad_timeouts),
        Err(TransportError::InvalidConfiguration(_))
    ));

    let mut controller = MigrationController::new(TransportKind::Ethernet, timeouts()).unwrap();
    assert!(matches!(
        controller.start_planned_migration(TransportKind::Ethernet, 100),
        Err(TransportError::InvalidTransition(_))
    ));
    assert_eq!(
        controller
            .start_planned_migration(TransportKind::BluetoothControl, 100)
            .unwrap_err(),
        TransportError::UnsupportedTransport(TransportKind::BluetoothControl)
    );
    assert!(matches!(
        controller.on_drained(100),
        Err(TransportError::InvalidTransition(_))
    ));
    assert!(matches!(
        controller.on_transport_connected(100),
        Err(TransportError::InvalidTransition(_))
    ));
    assert!(matches!(
        controller.on_session_ready(100),
        Err(TransportError::InvalidTransition(_))
    ));
    assert!(matches!(
        controller.select_target(TransportKind::WifiLan, 100),
        Err(TransportError::InvalidTransition(_))
    ));
    assert!(matches!(
        controller.on_migration_failed(),
        Err(TransportError::InvalidTransition(_))
    ));

    controller
        .start_planned_migration(TransportKind::WifiLan, 100)
        .unwrap();
    assert_eq!(
        controller.on_transport_lost(None, 150).unwrap(),
        vec![
            MigrationAction::StopNewIo,
            MigrationAction::SuspendSession,
            MigrationAction::Connect {
                transport: TransportKind::WifiLan,
            },
        ]
    );
    assert_eq!(controller.deadline_ms(), Some(1_150));

    let mut failed = MigrationController::new(TransportKind::Ethernet, timeouts()).unwrap();
    failed
        .start_planned_migration(TransportKind::WifiLan, 100)
        .unwrap();
    failed.on_migration_failed().unwrap();
    assert!(matches!(
        failed.on_transport_lost(None, 200),
        Err(TransportError::InvalidTransition(_))
    ));
}
