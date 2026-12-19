use crate::{TransportError, TransportKind};

/// Action sequence the Windows service must perform around transport migration.
/// `SuspendSession` corresponds to reporting transport loss to the translator
/// (which fails outstanding work without inventing completion), `BeginReset`
/// starts `SESSION_RESET` on the new association, and `ResumeIo` permits new
/// submissions only after the translator reports ready.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MigrationAction {
    StopNewIo,
    SuspendSession,
    Connect { transport: TransportKind },
    BeginReset,
    ResumeIo { transport: TransportKind },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MigrationPhase {
    Active {
        transport: TransportKind,
    },
    Draining {
        from: TransportKind,
        target: TransportKind,
    },
    Disconnected {
        target: Option<TransportKind>,
    },
    Connecting {
        target: TransportKind,
    },
    Verifying {
        target: TransportKind,
    },
    Failed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MigrationTimeouts {
    pub connect_timeout_ms: u64,
    pub verify_timeout_ms: u64,
}

impl Default for MigrationTimeouts {
    fn default() -> Self {
        Self {
            connect_timeout_ms: 5_000,
            verify_timeout_ms: 5_000,
        }
    }
}

impl MigrationTimeouts {
    pub fn validate(&self) -> Result<(), TransportError> {
        if self.connect_timeout_ms == 0 {
            return Err(TransportError::InvalidConfiguration(
                "connect_timeout_ms must be nonzero",
            ));
        }
        if self.verify_timeout_ms == 0 {
            return Err(TransportError::InvalidConfiguration(
                "verify_timeout_ms must be nonzero",
            ));
        }
        Ok(())
    }
}

/// Sans-I/O migration/failover controller. Planned migration stops new I/O,
/// waits for the caller to drain outstanding work, suspends the logical
/// session, connects the target bearer, sends `SESSION_RESET`, waits for
/// bootstrap readiness, then resumes I/O. Unplanned loss fails outstanding work
/// immediately via `SuspendSession` and follows the same reconnect path.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MigrationController {
    timeouts: MigrationTimeouts,
    phase: MigrationPhase,
    deadline_ms: Option<u64>,
}

impl MigrationController {
    pub fn new(
        initial_transport: TransportKind,
        timeouts: MigrationTimeouts,
    ) -> Result<Self, TransportError> {
        validate_bulk(initial_transport)?;
        timeouts.validate()?;
        Ok(Self {
            timeouts,
            phase: MigrationPhase::Active {
                transport: initial_transport,
            },
            deadline_ms: None,
        })
    }

    #[must_use]
    pub fn phase(&self) -> MigrationPhase {
        self.phase
    }

    #[must_use]
    pub fn deadline_ms(&self) -> Option<u64> {
        self.deadline_ms
    }

    #[must_use]
    pub fn io_allowed(&self) -> bool {
        matches!(self.phase, MigrationPhase::Active { .. })
    }

    #[must_use]
    pub fn active_transport(&self) -> Option<TransportKind> {
        match self.phase {
            MigrationPhase::Active { transport } => Some(transport),
            _ => None,
        }
    }

    pub fn start_planned_migration(
        &mut self,
        target: TransportKind,
        _now_ms: u64,
    ) -> Result<Vec<MigrationAction>, TransportError> {
        let MigrationPhase::Active { transport } = self.phase else {
            return Err(TransportError::InvalidTransition(
                "planned migration requires an active transport",
            ));
        };
        validate_bulk(target)?;
        if target == transport {
            return Err(TransportError::InvalidTransition(
                "target transport is already active",
            ));
        }
        self.phase = MigrationPhase::Draining {
            from: transport,
            target,
        };
        self.deadline_ms = None;
        Ok(vec![MigrationAction::StopNewIo])
    }

    pub fn on_drained(&mut self, now_ms: u64) -> Result<Vec<MigrationAction>, TransportError> {
        let MigrationPhase::Draining { target, .. } = self.phase else {
            return Err(TransportError::InvalidTransition(
                "on_drained requires draining state",
            ));
        };
        self.phase = MigrationPhase::Connecting { target };
        self.deadline_ms = Some(now_ms.saturating_add(self.timeouts.connect_timeout_ms));
        Ok(vec![
            MigrationAction::SuspendSession,
            MigrationAction::Connect { transport: target },
        ])
    }

    pub fn on_transport_lost(
        &mut self,
        target: Option<TransportKind>,
        now_ms: u64,
    ) -> Result<Vec<MigrationAction>, TransportError> {
        let draining_target = match self.phase {
            MigrationPhase::Draining { target, .. } => Some(target),
            MigrationPhase::Active { .. } => None,
            _ => {
                return Err(TransportError::InvalidTransition(
                    "transport loss requires active or draining state",
                ));
            }
        };
        let target = target.or(draining_target);
        match target {
            Some(target) => {
                validate_bulk(target)?;
                self.phase = MigrationPhase::Connecting { target };
                self.deadline_ms = Some(now_ms.saturating_add(self.timeouts.connect_timeout_ms));
                Ok(vec![
                    MigrationAction::StopNewIo,
                    MigrationAction::SuspendSession,
                    MigrationAction::Connect { transport: target },
                ])
            }
            None => {
                self.phase = MigrationPhase::Disconnected { target: None };
                self.deadline_ms = None;
                Ok(vec![
                    MigrationAction::StopNewIo,
                    MigrationAction::SuspendSession,
                ])
            }
        }
    }

    pub fn select_target(
        &mut self,
        target: TransportKind,
        now_ms: u64,
    ) -> Result<Vec<MigrationAction>, TransportError> {
        if !matches!(self.phase, MigrationPhase::Disconnected { .. }) {
            return Err(TransportError::InvalidTransition(
                "target selection requires disconnected state",
            ));
        }
        validate_bulk(target)?;
        self.phase = MigrationPhase::Connecting { target };
        self.deadline_ms = Some(now_ms.saturating_add(self.timeouts.connect_timeout_ms));
        Ok(vec![MigrationAction::Connect { transport: target }])
    }

    pub fn on_transport_connected(
        &mut self,
        now_ms: u64,
    ) -> Result<Vec<MigrationAction>, TransportError> {
        let MigrationPhase::Connecting { target } = self.phase else {
            return Err(TransportError::InvalidTransition(
                "transport connection requires connecting state",
            ));
        };
        self.phase = MigrationPhase::Verifying { target };
        self.deadline_ms = Some(now_ms.saturating_add(self.timeouts.verify_timeout_ms));
        Ok(vec![MigrationAction::BeginReset])
    }

    pub fn on_connect_failed(&mut self) -> Result<Vec<MigrationAction>, TransportError> {
        if !matches!(self.phase, MigrationPhase::Connecting { .. }) {
            return Err(TransportError::InvalidTransition(
                "connect failure requires connecting state",
            ));
        }
        self.phase = MigrationPhase::Disconnected { target: None };
        self.deadline_ms = None;
        Ok(Vec::new())
    }

    pub fn on_session_ready(
        &mut self,
        _now_ms: u64,
    ) -> Result<Vec<MigrationAction>, TransportError> {
        let MigrationPhase::Verifying { target } = self.phase else {
            return Err(TransportError::InvalidTransition(
                "session readiness requires verifying state",
            ));
        };
        self.phase = MigrationPhase::Active { transport: target };
        self.deadline_ms = None;
        Ok(vec![MigrationAction::ResumeIo { transport: target }])
    }

    pub fn on_migration_failed(&mut self) -> Result<Vec<MigrationAction>, TransportError> {
        if matches!(
            self.phase,
            MigrationPhase::Active { .. } | MigrationPhase::Failed
        ) {
            return Err(TransportError::InvalidTransition(
                "migration failure requires a non-active migration state",
            ));
        }
        self.phase = MigrationPhase::Failed;
        self.deadline_ms = None;
        Ok(vec![MigrationAction::StopNewIo])
    }

    /// Checks connect/verify deadlines. Returns `StopNewIo` and enters `Failed`
    /// when a deadline expires.
    pub fn tick(&mut self, now_ms: u64) -> Result<Vec<MigrationAction>, TransportError> {
        let timed_phase = matches!(
            self.phase,
            MigrationPhase::Connecting { .. } | MigrationPhase::Verifying { .. }
        );
        if timed_phase {
            if let Some(deadline) = self.deadline_ms {
                if now_ms >= deadline {
                    self.phase = MigrationPhase::Failed;
                    self.deadline_ms = None;
                    return Ok(vec![MigrationAction::StopNewIo]);
                }
            }
        }
        Ok(Vec::new())
    }
}

fn validate_bulk(kind: TransportKind) -> Result<(), TransportError> {
    if kind.is_bulk_data() {
        Ok(())
    } else {
        Err(TransportError::UnsupportedTransport(kind))
    }
}
