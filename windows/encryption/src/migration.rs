use std::fmt;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EncryptionMode {
    Plaintext,
    Encrypted { epoch: u64 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EncryptionMigrationPhase {
    Active,
    Suspending,
    Preparing,
    Rewriting,
    Verifying,
    Activating,
    RollingBack,
    Failed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EncryptionMigrationAction {
    StopNewIo,
    CreateEpoch { epoch: u64 },
    RewriteBlocks { target: EncryptionMode },
    VerifyBlocks { target: EncryptionMode },
    ActivateMode { mode: EncryptionMode },
    ResumeIo,
    RollbackTo { mode: EncryptionMode },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EncryptionMigrationError {
    InvalidTransition(&'static str),
    InvalidTarget(&'static str),
}

impl fmt::Display for EncryptionMigrationError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidTransition(reason) => {
                write!(formatter, "invalid migration transition: {reason}")
            }
            Self::InvalidTarget(reason) => write!(formatter, "invalid encryption target: {reason}"),
        }
    }
}

impl std::error::Error for EncryptionMigrationError {}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EncryptionMigrationController {
    mode: EncryptionMode,
    phase: EncryptionMigrationPhase,
    target: Option<EncryptionMode>,
}

impl EncryptionMigrationController {
    pub fn new(initial_mode: EncryptionMode) -> Result<Self, EncryptionMigrationError> {
        validate_mode(initial_mode)?;
        Ok(Self {
            mode: initial_mode,
            phase: EncryptionMigrationPhase::Active,
            target: None,
        })
    }

    #[must_use]
    pub fn mode(&self) -> EncryptionMode {
        self.mode
    }

    #[must_use]
    pub fn phase(&self) -> EncryptionMigrationPhase {
        self.phase
    }

    #[must_use]
    pub fn target(&self) -> Option<EncryptionMode> {
        self.target
    }

    #[must_use]
    pub fn io_allowed(&self) -> bool {
        self.phase == EncryptionMigrationPhase::Active
    }

    pub fn start_toggle(
        &mut self,
        target: EncryptionMode,
    ) -> Result<Vec<EncryptionMigrationAction>, EncryptionMigrationError> {
        if self.phase != EncryptionMigrationPhase::Active {
            return Err(EncryptionMigrationError::InvalidTransition(
                "start_toggle requires an active controller",
            ));
        }
        validate_mode(target)?;
        if target == self.mode {
            return Err(EncryptionMigrationError::InvalidTarget(
                "target encryption mode is already active",
            ));
        }
        if let (
            EncryptionMode::Encrypted { epoch: current },
            EncryptionMode::Encrypted { epoch: next },
        ) = (self.mode, target)
        {
            if next <= current {
                return Err(EncryptionMigrationError::InvalidTarget(
                    "target epoch must be greater than current epoch",
                ));
            }
        }
        self.target = Some(target);
        self.phase = EncryptionMigrationPhase::Suspending;
        Ok(vec![EncryptionMigrationAction::StopNewIo])
    }

    pub fn on_io_drained(
        &mut self,
    ) -> Result<Vec<EncryptionMigrationAction>, EncryptionMigrationError> {
        if self.phase != EncryptionMigrationPhase::Suspending {
            return Err(EncryptionMigrationError::InvalidTransition(
                "on_io_drained requires suspending state",
            ));
        }
        let target = self
            .target
            .ok_or(EncryptionMigrationError::InvalidTransition(
                "migration target is missing",
            ))?;
        match target {
            EncryptionMode::Encrypted { epoch } => {
                self.phase = EncryptionMigrationPhase::Preparing;
                Ok(vec![EncryptionMigrationAction::CreateEpoch { epoch }])
            }
            EncryptionMode::Plaintext => {
                self.phase = EncryptionMigrationPhase::Rewriting;
                Ok(vec![EncryptionMigrationAction::RewriteBlocks { target }])
            }
        }
    }

    pub fn on_epoch_ready(
        &mut self,
    ) -> Result<Vec<EncryptionMigrationAction>, EncryptionMigrationError> {
        if self.phase != EncryptionMigrationPhase::Preparing {
            return Err(EncryptionMigrationError::InvalidTransition(
                "on_epoch_ready requires preparing state",
            ));
        }
        let target = self
            .target
            .ok_or(EncryptionMigrationError::InvalidTransition(
                "migration target is missing",
            ))?;
        self.phase = EncryptionMigrationPhase::Rewriting;
        Ok(vec![EncryptionMigrationAction::RewriteBlocks { target }])
    }

    pub fn on_rewrite_complete(
        &mut self,
    ) -> Result<Vec<EncryptionMigrationAction>, EncryptionMigrationError> {
        if self.phase != EncryptionMigrationPhase::Rewriting {
            return Err(EncryptionMigrationError::InvalidTransition(
                "on_rewrite_complete requires rewriting state",
            ));
        }
        let target = self
            .target
            .ok_or(EncryptionMigrationError::InvalidTransition(
                "migration target is missing",
            ))?;
        self.phase = EncryptionMigrationPhase::Verifying;
        Ok(vec![EncryptionMigrationAction::VerifyBlocks { target }])
    }

    pub fn on_verified(
        &mut self,
    ) -> Result<Vec<EncryptionMigrationAction>, EncryptionMigrationError> {
        if self.phase != EncryptionMigrationPhase::Verifying {
            return Err(EncryptionMigrationError::InvalidTransition(
                "on_verified requires verifying state",
            ));
        }
        let target = self
            .target
            .ok_or(EncryptionMigrationError::InvalidTransition(
                "migration target is missing",
            ))?;
        self.phase = EncryptionMigrationPhase::Activating;
        Ok(vec![EncryptionMigrationAction::ActivateMode {
            mode: target,
        }])
    }

    pub fn on_activated(
        &mut self,
    ) -> Result<Vec<EncryptionMigrationAction>, EncryptionMigrationError> {
        if self.phase != EncryptionMigrationPhase::Activating {
            return Err(EncryptionMigrationError::InvalidTransition(
                "on_activated requires activating state",
            ));
        }
        let target = self
            .target
            .ok_or(EncryptionMigrationError::InvalidTransition(
                "migration target is missing",
            ))?;
        self.mode = target;
        self.target = None;
        self.phase = EncryptionMigrationPhase::Active;
        Ok(vec![EncryptionMigrationAction::ResumeIo])
    }

    pub fn on_failed(
        &mut self,
    ) -> Result<Vec<EncryptionMigrationAction>, EncryptionMigrationError> {
        match self.phase {
            EncryptionMigrationPhase::Suspending
            | EncryptionMigrationPhase::Preparing
            | EncryptionMigrationPhase::Rewriting
            | EncryptionMigrationPhase::Verifying
            | EncryptionMigrationPhase::Activating => {
                self.phase = EncryptionMigrationPhase::RollingBack;
                Ok(vec![EncryptionMigrationAction::RollbackTo {
                    mode: self.mode,
                }])
            }
            _ => Err(EncryptionMigrationError::InvalidTransition(
                "failure handling requires an in-progress migration",
            )),
        }
    }

    pub fn on_rollback_complete(
        &mut self,
    ) -> Result<Vec<EncryptionMigrationAction>, EncryptionMigrationError> {
        if self.phase != EncryptionMigrationPhase::RollingBack {
            return Err(EncryptionMigrationError::InvalidTransition(
                "on_rollback_complete requires rolling back state",
            ));
        }
        self.target = None;
        self.phase = EncryptionMigrationPhase::Active;
        Ok(vec![EncryptionMigrationAction::ResumeIo])
    }
}

fn validate_mode(mode: EncryptionMode) -> Result<(), EncryptionMigrationError> {
    if let EncryptionMode::Encrypted { epoch } = mode {
        if epoch == 0 {
            return Err(EncryptionMigrationError::InvalidTarget(
                "encryption key epoch must be nonzero",
            ));
        }
    }
    Ok(())
}
