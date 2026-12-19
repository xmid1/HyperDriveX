use hdp::session::{
    ResponsePayload, ServerAuth, ServerConfig, ServerEvent, ServerOutput, ServerSession,
    SessionLimits, SessionState,
};
use hdp::Frame;
use hyperdrive_storage::{StorageReply, StorageService, BLOCK_SIZE};

use crate::HostError;

#[derive(Debug)]
pub struct ServerHost {
    session: ServerSession,
    service: StorageService,
    config: ServerConfig,
}

impl ServerHost {
    pub fn new(
        service: StorageService,
        config: ServerConfig,
        server_nonce: [u8; 16],
        session_id: u64,
    ) -> Result<Self, HostError> {
        Self::new_with_auth(service, config, server_nonce, session_id, None)
    }

    pub fn new_with_auth(
        service: StorageService,
        config: ServerConfig,
        server_nonce: [u8; 16],
        session_id: u64,
        auth: Option<ServerAuth>,
    ) -> Result<Self, HostError> {
        validate_config(&service, &config)?;
        let mut session = ServerSession::new(config.clone(), server_nonce, session_id)?;
        if let Some(auth) = auth {
            session = session.with_auth(auth);
        }
        session.set_committed_sequence(service.store().last_committed_sequence());
        Ok(Self {
            session,
            service,
            config,
        })
    }

    /// Starts a fresh HDP association while retaining the open storage service.
    pub fn reset_session(
        &mut self,
        server_nonce: [u8; 16],
        session_id: u64,
        auth: Option<ServerAuth>,
    ) -> Result<(), HostError> {
        let mut session = ServerSession::new(self.config.clone(), server_nonce, session_id)?;
        if let Some(auth) = auth {
            session = session.with_auth(auth);
        }
        session.set_committed_sequence(self.service.store().last_committed_sequence());
        self.session = session;
        Ok(())
    }

    pub fn state(&self) -> SessionState {
        self.session.state()
    }

    pub fn session_id(&self) -> u64 {
        self.session.session_id()
    }

    pub fn limits(&self) -> Option<SessionLimits> {
        self.session.limits()
    }

    pub fn pending_len(&self) -> usize {
        self.session.pending_len()
    }

    pub fn committed_sequence(&self) -> u64 {
        self.session.committed_sequence()
    }

    pub fn service(&self) -> &StorageService {
        &self.service
    }

    pub fn config(&self) -> &ServerConfig {
        &self.config
    }

    pub fn on_frame(&mut self, frame: Frame, now_ms: u64) -> Result<ServerOutput, HostError> {
        let mut output = self.session.on_frame(frame, now_ms)?;
        let events = std::mem::take(&mut output.events);
        for event in events {
            if let ServerEvent::Request {
                request_id,
                request,
            } = event
            {
                let reply = self.service.handle_request(&request);
                let response = match reply {
                    StorageReply::Response(response) => {
                        self.respond(request_id, response, now_ms)?
                    }
                    StorageReply::Error(error) => self.session.respond_error(
                        request_id,
                        error.code,
                        error.retry_after_ms,
                        0,
                        error.message,
                        now_ms,
                    )?,
                };
                output.frames.extend(response.frames);
                output.events.extend(response.events);
                output.events.push(ServerEvent::Request {
                    request_id,
                    request,
                });
            } else {
                output.events.push(event);
            }
        }
        Ok(output)
    }

    pub fn poll(&mut self, now_ms: u64) -> Result<ServerOutput, HostError> {
        Ok(self.session.poll(now_ms)?)
    }

    pub fn on_transport_lost(&mut self, now_ms: u64) -> Result<ServerOutput, HostError> {
        Ok(self.session.on_transport_lost(now_ms)?)
    }

    pub fn disconnect(&mut self, reason: u32, now_ms: u64) -> Result<ServerOutput, HostError> {
        Ok(self.session.disconnect(reason, now_ms)?)
    }

    pub fn set_committed_sequence(&mut self, sequence: u64) {
        self.session.set_committed_sequence(sequence);
    }

    fn respond(
        &mut self,
        request_id: u64,
        response: ResponsePayload,
        now_ms: u64,
    ) -> Result<ServerOutput, HostError> {
        let limits = self
            .session
            .limits()
            .ok_or(HostError::InvalidConfiguration("session is not open"))?;
        let response = match response {
            ResponsePayload::DeviceInfo(mut info) => {
                info.max_request_blocks = info.max_request_blocks.min(limits.max_request_blocks);
                ResponsePayload::DeviceInfo(info)
            }
            ResponsePayload::Capacity(mut capacity) => {
                capacity.max_request_blocks =
                    capacity.max_request_blocks.min(limits.max_request_blocks);
                ResponsePayload::Capacity(capacity)
            }
            other => other,
        };
        Ok(self.session.respond(request_id, response, now_ms)?)
    }
}

fn validate_config(service: &StorageService, config: &ServerConfig) -> Result<(), HostError> {
    let info = service.device_info();
    let policy = service.policy();
    if config.block_size != BLOCK_SIZE as u32 {
        return Err(HostError::InvalidConfiguration(
            "server block_size must match the store block size",
        ));
    }
    if config.total_blocks != service.store().capacity_blocks() {
        return Err(HostError::InvalidConfiguration(
            "server total_blocks must match the store capacity",
        ));
    }
    if config.max_request_blocks != info.max_request_blocks {
        return Err(HostError::InvalidConfiguration(
            "server max_request_blocks must match storage device info",
        ));
    }
    if config.force_read_only != policy.read_only {
        return Err(HostError::InvalidConfiguration(
            "server read-only policy must match the storage policy",
        ));
    }
    if config.allow_trim != policy.allow_trim {
        return Err(HostError::InvalidConfiguration(
            "server TRIM policy must match the storage policy",
        ));
    }
    Ok(())
}
