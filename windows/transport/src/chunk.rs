use crate::TransportError;

/// Conservative adaptive chunk bounds and adjustment cadence.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChunkSizingPolicy {
    pub min_blocks: u32,
    pub initial_blocks: u32,
    pub max_blocks: u32,
    pub successes_before_growth: u32,
    pub failures_before_shrink: u32,
    pub growth_step_blocks: u32,
}

impl Default for ChunkSizingPolicy {
    fn default() -> Self {
        Self {
            min_blocks: 1,
            initial_blocks: 1,
            max_blocks: 1,
            successes_before_growth: 8,
            failures_before_shrink: 2,
            growth_step_blocks: 1,
        }
    }
}

impl ChunkSizingPolicy {
    pub fn validate(&self) -> Result<(), TransportError> {
        if self.min_blocks == 0 {
            return Err(TransportError::InvalidConfiguration(
                "chunk min_blocks must be nonzero",
            ));
        }
        if self.max_blocks < self.min_blocks {
            return Err(TransportError::InvalidConfiguration(
                "chunk max_blocks must be at least min_blocks",
            ));
        }
        if self.initial_blocks < self.min_blocks || self.initial_blocks > self.max_blocks {
            return Err(TransportError::InvalidConfiguration(
                "chunk initial_blocks must be between min_blocks and max_blocks",
            ));
        }
        if self.successes_before_growth == 0 {
            return Err(TransportError::InvalidConfiguration(
                "successes_before_growth must be nonzero",
            ));
        }
        if self.failures_before_shrink == 0 {
            return Err(TransportError::InvalidConfiguration(
                "failures_before_shrink must be nonzero",
            ));
        }
        if self.growth_step_blocks == 0 {
            return Err(TransportError::InvalidConfiguration(
                "growth_step_blocks must be nonzero",
            ));
        }
        Ok(())
    }
}

/// Adjusts the number of negotiated blocks placed in one I/O chunk. Growth is
/// additive and requires a success streak; failures reset growth and halve the
/// size after a failure streak.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChunkSizer {
    policy: ChunkSizingPolicy,
    current_blocks: u32,
    success_streak: u32,
    failure_streak: u32,
}

impl ChunkSizer {
    pub fn new(policy: ChunkSizingPolicy) -> Result<Self, TransportError> {
        policy.validate()?;
        Ok(Self {
            policy,
            current_blocks: policy.initial_blocks,
            success_streak: 0,
            failure_streak: 0,
        })
    }

    #[must_use]
    pub fn policy(&self) -> &ChunkSizingPolicy {
        &self.policy
    }

    #[must_use]
    pub fn current_blocks(&self) -> u32 {
        self.current_blocks
    }

    pub fn record_success(&mut self) -> u32 {
        self.failure_streak = 0;
        self.success_streak = self.success_streak.saturating_add(1);
        if self.success_streak >= self.policy.successes_before_growth {
            self.current_blocks = self
                .current_blocks
                .saturating_add(self.policy.growth_step_blocks)
                .min(self.policy.max_blocks);
            self.success_streak = 0;
        }
        self.current_blocks
    }

    pub fn record_failure(&mut self) -> u32 {
        self.success_streak = 0;
        self.failure_streak = self.failure_streak.saturating_add(1);
        if self.failure_streak >= self.policy.failures_before_shrink {
            self.current_blocks = (self.current_blocks / 2).max(self.policy.min_blocks);
            self.failure_streak = 0;
        }
        self.current_blocks
    }
}
