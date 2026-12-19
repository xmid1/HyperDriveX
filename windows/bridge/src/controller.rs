//! Platform-neutral bridge controller.

use std::collections::BTreeMap;

use super::bridge::{
    validate_request, validate_result, BridgeConfig, BridgeError, BridgeJobState, BridgeRequest,
    BridgeResult,
};

#[derive(Debug)]
struct BridgeJob {
    request: BridgeRequest,
    state: BridgeJobState,
    error: Option<BridgeError>,
}

/// Sans-I/O controller for platform-neutral bridge requests.
#[derive(Debug)]
pub struct BridgeController {
    config: BridgeConfig,
    jobs: BTreeMap<u64, BridgeJob>,
}

impl BridgeController {
    pub fn new(config: BridgeConfig) -> Result<Self, BridgeError> {
        config.validate()?;
        Ok(Self {
            config,
            jobs: BTreeMap::new(),
        })
    }

    fn job_mut(&mut self, id: u64) -> Result<&mut BridgeJob, BridgeError> {
        self.jobs
            .get_mut(&id)
            .ok_or(BridgeError::UnknownRequest(id))
    }

    fn active_len(&self) -> usize {
        self.jobs
            .values()
            .filter(|job| {
                matches!(
                    job.state,
                    BridgeJobState::Pending | BridgeJobState::InProgress
                )
            })
            .count()
    }

    pub fn submit(&mut self, request: BridgeRequest) -> Result<(), BridgeError> {
        let id = request.id();
        if self.jobs.contains_key(&id) {
            return Err(BridgeError::DuplicateRequest(id));
        }
        validate_request(&request, &self.config)?;
        if self.active_len() >= self.config.max_inflight {
            return Err(BridgeError::InvalidConfiguration(
                "in-flight limit exceeded",
            ));
        }
        let job = BridgeJob {
            request,
            state: BridgeJobState::Pending,
            error: None,
        };
        self.jobs.insert(id, job);
        Ok(())
    }

    pub fn claim(&mut self, id: u64) -> Result<(), BridgeError> {
        let job = self.job_mut(id)?;
        if job.state != BridgeJobState::Pending {
            return Err(BridgeError::InvalidTransition(
                "claim requires a pending job",
            ));
        }
        job.state = BridgeJobState::InProgress;
        Ok(())
    }

    pub fn complete(&mut self, id: u64, result: BridgeResult) -> Result<(), BridgeError> {
        let request = {
            let job = self.jobs.get(&id).ok_or(BridgeError::UnknownRequest(id))?;
            if job.state != BridgeJobState::InProgress {
                return Err(BridgeError::InvalidTransition(
                    "complete requires an in-progress job",
                ));
            }
            job.request.clone()
        };
        validate_result(&request, &result, &self.config)?;
        let job = self.job_mut(id)?;
        job.state = BridgeJobState::Completed;
        Ok(())
    }

    pub fn fail(&mut self, id: u64, error: BridgeError) -> Result<(), BridgeError> {
        let job = self.job_mut(id)?;
        if job.state != BridgeJobState::InProgress {
            return Err(BridgeError::InvalidTransition(
                "fail requires an in-progress job",
            ));
        }
        job.error = Some(error);
        job.state = BridgeJobState::Failed;
        Ok(())
    }

    pub fn cancel(&mut self, id: u64) -> Result<(), BridgeError> {
        let job = self.job_mut(id)?;
        if !matches!(
            job.state,
            BridgeJobState::Pending | BridgeJobState::InProgress
        ) {
            return Err(BridgeError::InvalidTransition(
                "cancel requires a pending or in-progress job",
            ));
        }
        job.state = BridgeJobState::Cancelled;
        Ok(())
    }

    pub fn drain(&mut self) -> Vec<u64> {
        let ids: Vec<u64> = self
            .jobs
            .iter()
            .filter(|(_, job)| {
                matches!(
                    job.state,
                    BridgeJobState::Pending | BridgeJobState::InProgress
                )
            })
            .map(|(id, _)| *id)
            .collect();
        for id in &ids {
            if let Some(job) = self.jobs.get_mut(id) {
                job.state = BridgeJobState::Cancelled;
            }
        }
        ids
    }

    pub fn state(&self, id: u64) -> Result<BridgeJobState, BridgeError> {
        let job = self.jobs.get(&id).ok_or(BridgeError::UnknownRequest(id))?;
        Ok(job.state.clone())
    }

    pub fn pending_len(&self) -> usize {
        self.jobs
            .values()
            .filter(|job| job.state == BridgeJobState::Pending)
            .count()
    }

    pub fn inflight_len(&self) -> usize {
        self.jobs
            .values()
            .filter(|job| {
                matches!(
                    job.state,
                    BridgeJobState::Pending | BridgeJobState::InProgress
                )
            })
            .count()
    }
}
