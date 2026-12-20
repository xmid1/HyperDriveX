//! Server side of the HDP v1 session state machine.

use std::collections::{BTreeMap, VecDeque};

use crate::payload::{
    codes, AuthChallenge, AuthResponse, BlockDeallocate, BlockRead, BlockWrite, Cancel, CancelAck,
    Disconnect, ErrorPayload, Flush, Heartbeat, HeartbeatAck, Hello, HelloAck, SessionClose,
    SessionCloseAck, SessionOpen, SessionOpenAck, SessionReset, SessionResetAck,
    SESSION_FLAG_ALLOW_TRIM, SESSION_FLAG_READ_ONLY, SESSION_FLAG_RECOVERY, STATUS_OK,
};
use crate::session::auth::{
    auth_feature, auth_transcript, server_auth_key, verify_proof, AuthTranscript, AUTH_FEATURE_MASK,
};
use crate::session::fragment::{FragmentOutcome, FragmentReassembler};
use crate::session::{
    add_ms, error_payload, expected_response, observe_sequence, payload_fingerprint,
    validate_session_flags, ResponsePayload, SequenceAnomaly, ServerAuth, ServerRequest,
    SessionError, SessionLimits, SessionState, Timeouts, HELLO_STATUS_OK,
    HELLO_STATUS_PAYLOAD_TOO_SMALL, HELLO_STATUS_UNSUPPORTED_VERSION, MAX_NEGOTIATED_INFLIGHT,
    REASON_IDLE_TIMEOUT, REASON_PROTOCOL_ERROR,
};
use crate::{
    Flags, Frame, MessageType, DEFAULT_BLOCK_SIZE, MAX_BLOCK_SIZE, MAX_NAME_LEN, MAX_PAYLOAD_LEN,
    MAX_REQUEST_BLOCKS, MIN_BLOCK_SIZE, MIN_NEGOTIATED_PAYLOAD,
};

const READ_RESPONSE_OVERHEAD: u32 = 28;

/// Server configuration. A fresh `ServerSession` should be created for each
/// transport association, with a fresh server nonce.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServerConfig {
    pub device_name: String,
    pub server_features: u32,
    pub offered_max_payload: u32,
    pub block_size: u32,
    pub total_blocks: u64,
    pub max_request_blocks: u32,
    pub max_inflight: u32,
    pub allow_trim: bool,
    pub force_read_only: bool,
    pub allow_recovery: bool,
    pub timeouts: Timeouts,
    pub duplicate_window_ms: u64,
    pub duplicate_capacity: usize,
    pub duplicate_cache_bytes: usize,
    pub max_cached_response_bytes: usize,
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            device_name: "HyperDrive Device".to_owned(),
            server_features: 0,
            offered_max_payload: MAX_PAYLOAD_LEN,
            block_size: DEFAULT_BLOCK_SIZE,
            total_blocks: 1 << 20,
            max_request_blocks: 128,
            max_inflight: 16,
            allow_trim: true,
            force_read_only: false,
            allow_recovery: true,
            timeouts: Timeouts::default(),
            duplicate_window_ms: 30_000,
            duplicate_capacity: 4096,
            duplicate_cache_bytes: 16 * 1024 * 1024,
            max_cached_response_bytes: 1024 * 1024,
        }
    }
}

impl ServerConfig {
    fn validate(&self) -> Result<(), SessionError> {
        if self.device_name.len() > MAX_NAME_LEN {
            return Err(SessionError::InvalidConfiguration(
                "device_name must not exceed MAX_NAME_LEN UTF-8 bytes",
            ));
        }
        if !(MIN_NEGOTIATED_PAYLOAD..=MAX_PAYLOAD_LEN).contains(&self.offered_max_payload) {
            return Err(SessionError::InvalidConfiguration(
                "offered_max_payload is outside 512..=4 MiB",
            ));
        }
        if !(MIN_BLOCK_SIZE..=MAX_BLOCK_SIZE).contains(&self.block_size)
            || !self.block_size.is_power_of_two()
        {
            return Err(SessionError::InvalidConfiguration(
                "block_size must be a power of two in 512..=65536",
            ));
        }
        if self.offered_max_payload < self.block_size.saturating_add(READ_RESPONSE_OVERHEAD) {
            return Err(SessionError::InvalidConfiguration(
                "offered_max_payload must carry at least one read response",
            ));
        }
        if self.total_blocks == 0 {
            return Err(SessionError::InvalidConfiguration(
                "total_blocks must be nonzero",
            ));
        }
        if self.max_request_blocks == 0 || self.max_request_blocks > MAX_REQUEST_BLOCKS {
            return Err(SessionError::InvalidConfiguration(
                "max_request_blocks must be in 1..=MAX_REQUEST_BLOCKS",
            ));
        }
        if self.max_inflight == 0 || self.max_inflight > MAX_NEGOTIATED_INFLIGHT {
            return Err(SessionError::InvalidConfiguration(
                "max_inflight must be in 1..=4096",
            ));
        }
        if self.allow_trim && self.force_read_only {
            return Err(SessionError::InvalidConfiguration(
                "a read-only session cannot allow TRIM",
            ));
        }
        if self.server_features & AUTH_FEATURE_MASK != 0 {
            return Err(SessionError::InvalidConfiguration(
                "server_features must not set AUTH bits; enable AUTH with with_auth",
            ));
        }
        self.timeouts.validate()?;
        if self.duplicate_window_ms == 0 {
            return Err(SessionError::InvalidConfiguration(
                "duplicate_window_ms must be nonzero",
            ));
        }
        if self.duplicate_capacity == 0 || self.duplicate_capacity > 65_536 {
            return Err(SessionError::InvalidConfiguration(
                "duplicate_capacity must be in 1..=65536",
            ));
        }
        if self.duplicate_cache_bytes == 0 {
            return Err(SessionError::InvalidConfiguration(
                "duplicate_cache_bytes must be nonzero",
            ));
        }
        if self.max_cached_response_bytes == 0
            || self.max_cached_response_bytes > self.duplicate_cache_bytes
        {
            return Err(SessionError::InvalidConfiguration(
                "max_cached_response_bytes must be in 1..=duplicate_cache_bytes",
            ));
        }
        Ok(())
    }
}

/// Server-facing observable event.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ServerEvent {
    HelloReceived {
        client_nonce: [u8; 16],
        device_name: String,
        features: u32,
        offered_max_payload: u32,
    },
    Opened {
        client_id: u64,
        client_name: String,
        requested_flags: u32,
        limits: SessionLimits,
    },
    Request {
        request_id: u64,
        request: ServerRequest,
    },
    DuplicateRequest {
        request_id: u64,
        message_type: MessageType,
        replayed: bool,
    },
    RequestCancelled {
        target_request_id: u64,
        reason: u32,
    },
    Heartbeat {
        request_id: u64,
        heartbeat: Heartbeat,
    },
    SequenceAnomaly(SequenceAnomaly),
    RequestAbandoned {
        request_id: u64,
    },
    RequestRejected {
        request_id: u64,
        code: u32,
    },
    Closed {
        reason: u32,
    },
    ResetComplete {
        last_committed_sequence: u64,
    },
    ResetRejected {
        client_sequence: u64,
        server_sequence: u64,
    },
    IdleTimedOut,
    HandshakeTimedOut,
    HandshakeRejected {
        status: u16,
    },
    OpenRejected {
        status: u32,
    },
    TransportLost,
    ClientError {
        error: ErrorPayload,
    },
    Disconnected {
        reason: u32,
    },
    FragmentTimedOut {
        request_id: u64,
    },
    Authenticated {
        method: u8,
    },
    AuthFailed {
        reason: &'static str,
    },
    AuthTimedOut,
}

/// Result of a server state-machine operation.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ServerOutput {
    pub frames: Vec<Frame>,
    pub events: Vec<ServerEvent>,
}

/// Worst-case cache footprint reserved per in-flight pinning request
/// (`BlockWrite`). Payloads larger than the remaining budget are still
/// remembered as outcome-only entries (not replayable), so count and byte
/// limits can never be exceeded by pinned duplicates.
const PINNED_WRITE_RESERVE_BYTES: usize = 64;

impl ServerOutput {
    fn push_event(&mut self, event: ServerEvent) {
        self.events.push(event);
    }
}

#[derive(Clone, Debug)]
struct HandshakeRecord {
    request_id: u64,
    fingerprint: [u8; 32],
    frame: Frame,
}

#[derive(Clone, Debug)]
struct PendingRequest {
    request: ServerRequest,
    fingerprint: [u8; 32],
}

#[derive(Clone, Debug)]
struct CompletedRequest {
    response_type: MessageType,
    fingerprint: [u8; 32],
    payload: Option<Vec<u8>>,
    payload_bytes: usize,
    replayable: bool,
    pinned: bool,
    expires_at: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CachePolicy {
    Skip,
    Budget,
    Store,
}

#[derive(Clone, Copy, Debug)]
struct ResponseContext {
    request_id: u64,
    request_type: MessageType,
    fingerprint: [u8; 32],
}

/// Server HDP v1 session engine.
#[derive(Debug)]
pub struct ServerSession {
    state: SessionState,
    config: ServerConfig,
    session_id: u64,
    server_nonce: [u8; 16],
    next_request_id: u64,
    next_sequence: u64,
    expected_sequence: u64,
    limits: Option<SessionLimits>,
    negotiated_max_payload: u32,
    client_nonce: [u8; 16],
    client_device_name: String,
    client_features: u32,
    client_offered_max_payload: u32,
    auth: Option<ServerAuth>,
    hello_record: Option<HandshakeRecord>,
    open_record: Option<HandshakeRecord>,
    pending: BTreeMap<u64, PendingRequest>,
    completed: BTreeMap<u64, CompletedRequest>,
    completed_order: VecDeque<u64>,
    completed_bytes: usize,
    highest_request_id: u64,
    /// Request IDs of `BlockWrite` requests that were refused before execution
    /// with a transient `BUSY`/`NOT_READY` (never cached because their outcome
    /// is "not executed"). Retrying these IDs is safe and must not be treated
    /// as an expired duplicate write. Maps request_id -> retry expiry (ms).
    retryable_writes: BTreeMap<u64, u64>,
    last_activity_ms: Option<u64>,
    handshake_deadline: Option<u64>,
    committed_sequence: u64,
    fragments: FragmentReassembler,
}

impl ServerSession {
    /// Creates an unopened server session. `server_nonce` and `session_id` must
    /// come from cryptographic randomness supplied by the platform.
    pub fn new(
        config: ServerConfig,
        server_nonce: [u8; 16],
        session_id: u64,
    ) -> Result<Self, SessionError> {
        config.validate()?;
        if session_id == 0 {
            return Err(SessionError::InvalidConfiguration(
                "session_id must be nonzero",
            ));
        }
        Ok(Self {
            state: SessionState::New,
            config,
            session_id,
            server_nonce,
            next_request_id: 1,
            next_sequence: 1,
            expected_sequence: 1,
            limits: None,
            negotiated_max_payload: 0,
            client_nonce: [0; 16],
            client_device_name: String::new(),
            client_features: 0,
            client_offered_max_payload: 0,
            auth: None,
            hello_record: None,
            open_record: None,
            pending: BTreeMap::new(),
            completed: BTreeMap::new(),
            completed_order: VecDeque::new(),
            completed_bytes: 0,
            highest_request_id: 0,
            retryable_writes: BTreeMap::new(),
            last_activity_ms: None,
            handshake_deadline: None,
            committed_sequence: 0,
            fragments: FragmentReassembler::default(),
        })
    }

    /// Enables the proposed HDP AUTH profile. Call before the first frame.
    #[must_use]
    pub fn with_auth(mut self, auth: ServerAuth) -> Self {
        self.auth = Some(auth);
        self
    }

    fn advertised_features(&self) -> u32 {
        self.config.server_features
            | self
                .auth
                .as_ref()
                .map_or(0, |auth| auth_feature(auth.method()))
    }

    #[must_use]
    pub fn state(&self) -> SessionState {
        self.state
    }

    #[must_use]
    pub fn session_id(&self) -> u64 {
        self.session_id
    }

    #[must_use]
    pub fn limits(&self) -> Option<SessionLimits> {
        self.limits
    }

    #[must_use]
    pub fn pending_len(&self) -> usize {
        self.pending.len()
    }

    #[must_use]
    pub fn committed_sequence(&self) -> u64 {
        self.committed_sequence
    }

    /// Number of completed-response entries currently held by the dedup cache.
    #[must_use]
    pub fn dedup_cache_len(&self) -> usize {
        self.completed.len()
    }

    /// Total payload bytes currently held by the completed-response dedup cache.
    #[must_use]
    pub fn dedup_cache_bytes(&self) -> usize {
        self.completed_bytes
    }

    /// Sets the authoritative committed sequence used by SESSION_RESET.
    pub fn set_committed_sequence(&mut self, sequence: u64) {
        self.committed_sequence = sequence;
    }

    /// Handles one validated inbound frame.
    ///
    /// Frame decoding/CRC validation happens before this call.
    pub fn on_frame(&mut self, frame: Frame, now_ms: u64) -> Result<ServerOutput, SessionError> {
        let mut output = ServerOutput::default();
        if self.state.is_terminal() {
            if self.state == SessionState::Closed
                && self.try_replay_closed(&frame, now_ms, &mut output)?
            {
                return Ok(output);
            }
            return Err(self.invalid_state("accept a frame"));
        }
        if let Err(error) = self.validate_frame_payload(&frame) {
            self.fail();
            return Err(error);
        }
        if let Err(error) = self.require_frame_session_id(&frame) {
            self.fail();
            return Err(error);
        }
        match observe_sequence(&mut self.expected_sequence, frame.header.sequence) {
            Ok(Some(anomaly)) => output.push_event(ServerEvent::SequenceAnomaly(anomaly)),
            Ok(None) => {}
            Err(error) => {
                self.fail();
                return Err(error);
            }
        }
        for request_id in self.fragments.take_expired(now_ms) {
            output.push_event(ServerEvent::FragmentTimedOut { request_id });
        }
        let (frame, reassembled) = match self.fragments.push(frame, now_ms) {
            Ok(FragmentOutcome::Incomplete) => return Ok(output),
            Ok(FragmentOutcome::Complete { frame, reassembled }) => (frame, reassembled),
            Err(error) => {
                self.fail();
                return Err(error);
            }
        };
        let result = self
            .validate_logical_payload(&frame, reassembled)
            .and_then(|()| self.dispatch(frame, now_ms, &mut output));
        if result.is_err() {
            self.fail();
        }
        result.map(|()| output)
    }

    /// Processes handshake and idle timers.
    pub fn poll(&mut self, now_ms: u64) -> Result<ServerOutput, SessionError> {
        let mut output = ServerOutput::default();
        if self.state.is_terminal() {
            return Ok(output);
        }
        for request_id in self.fragments.take_expired(now_ms) {
            output.push_event(ServerEvent::FragmentTimedOut { request_id });
        }
        if matches!(
            self.state,
            SessionState::HelloReceived | SessionState::AuthSent
        ) {
            if let Some(deadline) = self.handshake_deadline {
                if now_ms >= deadline {
                    let auth_timed_out = self.state == SessionState::AuthSent;
                    self.handshake_deadline = None;
                    self.abandon_pending(&mut output);
                    self.send_disconnect(REASON_PROTOCOL_ERROR, &mut output)?;
                    self.state = SessionState::Closed;
                    output.push_event(if auth_timed_out {
                        ServerEvent::AuthTimedOut
                    } else {
                        ServerEvent::HandshakeTimedOut
                    });
                    return Ok(output);
                }
            }
        }
        if self.state == SessionState::Active {
            if let Some(last_activity) = self.last_activity_ms {
                let idle = self.config.timeouts.idle_session_ms;
                if idle != 0 && now_ms.saturating_sub(last_activity) >= idle {
                    self.abandon_pending(&mut output);
                    self.send_disconnect(REASON_IDLE_TIMEOUT, &mut output)?;
                    self.state = SessionState::Closed;
                    output.push_event(ServerEvent::IdleTimedOut);
                }
            }
        }
        Ok(output)
    }

    /// Reports transport loss. An active session waits for SESSION_RESET.
    pub fn on_transport_lost(&mut self, now_ms: u64) -> Result<ServerOutput, SessionError> {
        let mut output = ServerOutput::default();
        self.fragments.clear();
        match self.state {
            SessionState::Active => {
                self.abandon_pending(&mut output);
                self.state = SessionState::Suspended;
                output.push_event(ServerEvent::TransportLost);
            }
            SessionState::HelloReceived | SessionState::AuthSent | SessionState::New => {
                self.fail();
                output.push_event(ServerEvent::TransportLost);
            }
            SessionState::Closed
            | SessionState::Failed
            | SessionState::Suspended
            | SessionState::HelloSent
            | SessionState::AuthPending
            | SessionState::OpenSent
            | SessionState::ResetSent
            | SessionState::CloseSent => {}
        }
        self.last_activity_ms = Some(now_ms);
        Ok(output)
    }

    /// Sends a policy-driven DISCONNECT and terminates the session.
    pub fn disconnect(&mut self, reason: u32, now_ms: u64) -> Result<ServerOutput, SessionError> {
        if self.state.is_terminal() {
            return Err(self.invalid_state("disconnect"));
        }
        let mut output = ServerOutput::default();
        self.abandon_pending(&mut output);
        self.send_disconnect(reason, &mut output)?;
        self.fragments.clear();
        self.state = SessionState::Closed;
        self.last_activity_ms = Some(now_ms);
        output.push_event(ServerEvent::Disconnected { reason });
        Ok(output)
    }

    /// Completes a pending storage request.
    pub fn respond(
        &mut self,
        request_id: u64,
        response: ResponsePayload,
        now_ms: u64,
    ) -> Result<ServerOutput, SessionError> {
        if self.state != SessionState::Active {
            return Err(self.invalid_state("respond to a request"));
        }
        let pending = self
            .pending
            .get(&request_id)
            .cloned()
            .ok_or(SessionError::UnknownRequest { request_id })?;
        let expected = expected_response(pending.request.message_type());
        if response.message_type() != MessageType::Error
            && Some(response.message_type()) != expected
        {
            return Err(SessionError::ResponseTypeMismatch {
                request_id,
                expected: expected.unwrap_or(MessageType::Error),
                actual: response.message_type(),
            });
        }
        self.validate_response(&pending.request, &response)?;
        let limits = self
            .limits
            .ok_or_else(|| self.invalid_state("respond to a request"))?;
        let payload = response.encode()?;
        let context = ResponseContext {
            request_id,
            request_type: pending.request.message_type(),
            fingerprint: pending.fingerprint,
        };
        let response_type = response.message_type();
        let frames = self.next_frames(
            response_type,
            Flags::RESPONSE,
            request_id,
            self.session_id,
            payload.clone(),
            limits.max_payload,
        )?;
        self.pending.remove(&request_id);
        let policy = if pending.request.message_type() == MessageType::BlockWrite {
            CachePolicy::Store
        } else {
            CachePolicy::Budget
        };
        self.remember_completed(context, response_type, payload, policy, now_ms);
        if let ResponsePayload::Flush(flush) = &response {
            if flush.status == 0 {
                self.committed_sequence = self.committed_sequence.max(flush.committed_sequence);
            }
        }
        let mut output = ServerOutput::default();
        output.frames.extend(frames);
        Ok(output)
    }

    /// Completes a pending storage request with an ERROR response.
    pub fn respond_error(
        &mut self,
        request_id: u64,
        code: u32,
        retry_after_ms: u32,
        detail: u32,
        message: impl Into<String>,
        now_ms: u64,
    ) -> Result<ServerOutput, SessionError> {
        if self.state != SessionState::Active {
            return Err(self.invalid_state("respond to a request"));
        }
        let pending = self
            .pending
            .get(&request_id)
            .cloned()
            .ok_or(SessionError::UnknownRequest { request_id })?;
        let error = ErrorPayload {
            code,
            severity: crate::session::severity_for(code),
            retry_after_ms,
            detail,
            message: message.into(),
        };
        let payload = ResponsePayload::Error(error).encode()?;
        let limits = self
            .limits
            .ok_or_else(|| self.invalid_state("respond to a request"))?;
        let frames = self.next_frames(
            MessageType::Error,
            Flags::RESPONSE,
            request_id,
            self.session_id,
            payload.clone(),
            limits.max_payload,
        )?;
        let context = ResponseContext {
            request_id,
            request_type: pending.request.message_type(),
            fingerprint: pending.fingerprint,
        };
        self.pending.remove(&request_id);
        let policy = if crate::payload::is_transient_error(code) {
            CachePolicy::Skip
        } else if pending.request.message_type() == MessageType::BlockWrite {
            CachePolicy::Store
        } else {
            CachePolicy::Budget
        };
        if policy == CachePolicy::Skip && pending.request.message_type() == MessageType::BlockWrite
        {
            self.remember_retryable_write(request_id, now_ms);
        }
        self.remember_completed(context, MessageType::Error, payload, policy, now_ms);
        let mut output = ServerOutput::default();
        output.frames.extend(frames);
        Ok(output)
    }

    fn effective_max_payload(&self) -> u32 {
        if let Some(limits) = self.limits {
            limits.max_payload
        } else if self.negotiated_max_payload != 0 {
            self.negotiated_max_payload
        } else {
            self.config.offered_max_payload
        }
    }

    fn validate_frame_payload(&self, frame: &Frame) -> Result<(), SessionError> {
        let max = self.effective_max_payload();
        if frame.payload.len() > max as usize {
            return Err(SessionError::LimitExceeded {
                field: "frame payload",
                value: frame.payload.len() as u64,
                max: u64::from(max),
            });
        }
        Ok(())
    }

    fn validate_logical_payload(
        &self,
        frame: &Frame,
        reassembled: bool,
    ) -> Result<(), SessionError> {
        if !reassembled {
            return Ok(());
        }
        let max = self.effective_max_payload();
        if frame.payload.len() > max as usize {
            return Err(SessionError::LimitExceeded {
                field: "logical payload",
                value: frame.payload.len() as u64,
                max: u64::from(max),
            });
        }
        Ok(())
    }

    fn dispatch(
        &mut self,
        frame: Frame,
        now_ms: u64,
        output: &mut ServerOutput,
    ) -> Result<(), SessionError> {
        let message = frame.header.message_type;
        match message {
            MessageType::Hello => self.handle_hello(frame, now_ms, output),
            MessageType::AuthResponse => self.handle_auth_response(frame, now_ms, output),
            MessageType::SessionOpen => self.handle_session_open(frame, now_ms, output),
            _ if frame.header.flags.is_response() => Err(SessionError::UnexpectedMessage {
                expected: MessageType::Heartbeat,
                actual: message,
            }),
            MessageType::Disconnect => self.handle_disconnect(frame, output),
            MessageType::Error => self.handle_client_error(frame, output),
            _ if self.state == SessionState::Suspended => {
                if message != MessageType::SessionReset {
                    return Err(self.invalid_state("accept a request"));
                }
                self.require_frame_session_id(&frame)?;
                self.handle_request(frame, now_ms, output)
            }
            _ => {
                self.require_active("accept a request")?;
                self.require_frame_session_id(&frame)?;
                if message == MessageType::SessionReset {
                    return Err(self.invalid_state("accept SESSION_RESET outside SUSPENDED"));
                }
                self.handle_request(frame, now_ms, output)
            }
        }
    }

    fn handle_hello(
        &mut self,
        frame: Frame,
        now_ms: u64,
        output: &mut ServerOutput,
    ) -> Result<(), SessionError> {
        if frame.header.session_id != 0 {
            return Err(SessionError::UnexpectedSessionId {
                expected: 0,
                actual: frame.header.session_id,
            });
        }
        let request_id = frame.header.request_id;
        if request_id == 0 {
            return Err(SessionError::ZeroRequestId);
        }
        let fingerprint = payload_fingerprint(MessageType::Hello, &frame.payload);
        if self.state != SessionState::New {
            let Some(record) = &self.hello_record else {
                return Err(self.invalid_state("accept HELLO"));
            };
            if record.request_id != request_id {
                return Err(self.invalid_state("accept HELLO"));
            }
            if record.fingerprint != fingerprint {
                return Err(SessionError::RequestIdConflict { request_id });
            }
            output.frames.push(record.frame.clone());
            if self.state == SessionState::AuthSent {
                self.send_auth_challenge(request_id, output)?;
            }
            output.push_event(ServerEvent::DuplicateRequest {
                request_id,
                message_type: MessageType::Hello,
                replayed: true,
            });
            self.last_activity_ms = Some(now_ms);
            return Ok(());
        }

        let hello = Hello::decode(&frame.payload)?;
        self.highest_request_id = self.highest_request_id.max(request_id);
        self.client_nonce = hello.client_nonce;
        self.client_device_name = hello.device_name.clone();
        self.client_features = hello.features;
        self.client_offered_max_payload = hello.max_payload;
        self.negotiated_max_payload = hello.max_payload.min(self.config.offered_max_payload);
        self.last_activity_ms = Some(now_ms);
        output.push_event(ServerEvent::HelloReceived {
            client_nonce: hello.client_nonce,
            device_name: hello.device_name,
            features: hello.features,
            offered_max_payload: hello.max_payload,
        });
        if let Some(auth_method) = self.auth.as_ref().map(ServerAuth::method) {
            if self.client_features & auth_feature(auth_method) == 0 {
                let error = error_payload(
                    codes::UNAUTHENTICATED,
                    0,
                    0,
                    "client did not advertise the configured AUTH method",
                );
                let payload = error.encode()?;
                let frame =
                    self.next_frame(MessageType::Error, Flags::RESPONSE, request_id, 0, payload)?;
                output.frames.push(frame);
                self.fail();
                output.push_event(ServerEvent::AuthFailed {
                    reason: "client did not advertise the configured AUTH method",
                });
                return Ok(());
            }
        }

        let status = if hello.max_version < 1 || hello.min_version > 1 {
            HELLO_STATUS_UNSUPPORTED_VERSION
        } else if self.negotiated_max_payload
            < self
                .config
                .block_size
                .saturating_add(READ_RESPONSE_OVERHEAD)
        {
            HELLO_STATUS_PAYLOAD_TOO_SMALL
        } else {
            HELLO_STATUS_OK
        };
        let ack = HelloAck {
            selected_version: 1,
            status,
            server_features: self.advertised_features(),
            max_payload: self.negotiated_max_payload,
            server_nonce: self.server_nonce,
            device_name: self.config.device_name.clone(),
        };
        let payload = ack.encode()?;
        let frame = self.next_frame(
            MessageType::HelloAck,
            Flags::RESPONSE,
            request_id,
            0,
            payload,
        )?;
        if status != HELLO_STATUS_OK {
            self.state = SessionState::Failed;
            output.push_event(ServerEvent::HandshakeRejected { status });
        } else {
            self.hello_record = Some(HandshakeRecord {
                request_id,
                fingerprint,
                frame: frame.clone(),
            });
            if self.auth.is_some() {
                self.state = SessionState::AuthSent;
                self.handshake_deadline = Some(add_ms(now_ms, self.config.timeouts.auth_ms));
                output.frames.push(frame);
                self.send_auth_challenge(request_id, output)?;
                return Ok(());
            }
            self.state = SessionState::HelloReceived;
            self.handshake_deadline = Some(add_ms(now_ms, self.config.timeouts.handshake_ms));
        }
        output.frames.push(frame);
        Ok(())
    }

    fn send_auth_challenge(
        &mut self,
        request_id: u64,
        output: &mut ServerOutput,
    ) -> Result<(), SessionError> {
        let Some(auth) = self.auth.as_ref() else {
            return Ok(());
        };
        let payload = AuthChallenge {
            method: auth.method(),
            challenge: auth.challenge(),
        }
        .encode()?;
        let frame = self.next_frame(
            MessageType::AuthChallenge,
            Flags::RESPONSE,
            request_id,
            0,
            payload,
        )?;
        output.frames.push(frame);
        Ok(())
    }

    fn handle_auth_response(
        &mut self,
        frame: Frame,
        now_ms: u64,
        output: &mut ServerOutput,
    ) -> Result<(), SessionError> {
        if frame.header.session_id != 0 {
            return Err(SessionError::UnexpectedSessionId {
                expected: 0,
                actual: frame.header.session_id,
            });
        }
        if self.state != SessionState::AuthSent {
            return Err(self.invalid_state("accept AUTH_RESPONSE"));
        }
        let request_id = frame.header.request_id;
        if request_id == 0 {
            return Err(SessionError::ZeroRequestId);
        }
        let Some(auth_method) = self.auth.as_ref().map(ServerAuth::method) else {
            return Err(self.invalid_state("accept AUTH_RESPONSE"));
        };
        let response = AuthResponse::decode(&frame.payload)?;
        if self.client_features & auth_feature(auth_method) == 0 {
            return self.reject_auth(
                request_id,
                "client did not advertise the configured AUTH method",
                output,
            );
        }
        if response.method != auth_method {
            return self.reject_auth(request_id, "AUTH method mismatch", output);
        }
        let hello_request_id = self
            .hello_record
            .as_ref()
            .map(|record| record.request_id)
            .ok_or(SessionError::AuthenticationFailed("missing HELLO record"))?;
        let transcript = auth_transcript(&AuthTranscript {
            method: auth_method,
            hello_request_id,
            auth_request_id: request_id,
            client_nonce: self.client_nonce,
            server_nonce: self.server_nonce,
            negotiated_max_payload: self.negotiated_max_payload,
            client_features: self.client_features,
            server_features: self.advertised_features(),
            client_device_name: &self.client_device_name,
            server_name: &self.config.device_name,
        })?;
        let proof_valid = match self.auth.as_ref() {
            Some(auth) => verify_proof(
                server_auth_key(auth),
                &transcript,
                &auth.challenge(),
                &response.proof,
            ),
            None => return Err(self.invalid_state("accept AUTH_RESPONSE")),
        };
        if proof_valid {
            self.state = SessionState::HelloReceived;
            self.handshake_deadline = Some(add_ms(now_ms, self.config.timeouts.handshake_ms));
            output.push_event(ServerEvent::Authenticated {
                method: auth_method,
            });
            Ok(())
        } else {
            self.reject_auth(request_id, "invalid AUTH proof", output)
        }
    }

    fn reject_auth(
        &mut self,
        request_id: u64,
        reason: &'static str,
        output: &mut ServerOutput,
    ) -> Result<(), SessionError> {
        let error = error_payload(codes::UNAUTHENTICATED, 0, 0, reason);
        let payload = error.encode()?;
        let frame = self.next_frame(MessageType::Error, Flags::RESPONSE, request_id, 0, payload)?;
        output.frames.push(frame);
        self.fail();
        output.push_event(ServerEvent::AuthFailed { reason });
        Ok(())
    }

    fn handle_session_open(
        &mut self,
        frame: Frame,
        now_ms: u64,
        output: &mut ServerOutput,
    ) -> Result<(), SessionError> {
        if frame.header.session_id != 0 {
            return Err(SessionError::UnexpectedSessionId {
                expected: 0,
                actual: frame.header.session_id,
            });
        }
        let request_id = frame.header.request_id;
        if request_id == 0 {
            return Err(SessionError::ZeroRequestId);
        }
        let fingerprint = payload_fingerprint(MessageType::SessionOpen, &frame.payload);
        if self.state == SessionState::AuthSent {
            let hello_request_id = self
                .hello_record
                .as_ref()
                .map(|record| record.request_id)
                .ok_or_else(|| self.invalid_state("accept SESSION_OPEN"))?;
            self.send_auth_challenge(hello_request_id, output)?;
            self.last_activity_ms = Some(now_ms);
            return Ok(());
        }
        if self.state == SessionState::Active {
            let Some(record) = &self.open_record else {
                return Err(self.invalid_state("accept SESSION_OPEN"));
            };
            if record.request_id != request_id {
                return Err(self.invalid_state("accept SESSION_OPEN"));
            }
            if record.fingerprint != fingerprint {
                return Err(SessionError::RequestIdConflict { request_id });
            }
            output.frames.push(record.frame.clone());
            output.push_event(ServerEvent::DuplicateRequest {
                request_id,
                message_type: MessageType::SessionOpen,
                replayed: true,
            });
            self.last_activity_ms = Some(now_ms);
            return Ok(());
        }
        if self.state != SessionState::HelloReceived {
            return Err(self.invalid_state("accept SESSION_OPEN"));
        }

        let open = SessionOpen::decode(&frame.payload)?;
        self.highest_request_id = self.highest_request_id.max(request_id);
        self.last_activity_ms = Some(now_ms);
        let mut session_flags = 0;
        let read_only = self.config.force_read_only || open.flags & SESSION_FLAG_READ_ONLY != 0;
        if read_only {
            session_flags |= SESSION_FLAG_READ_ONLY;
        }
        if !read_only && self.config.allow_trim && open.flags & SESSION_FLAG_ALLOW_TRIM != 0 {
            session_flags |= SESSION_FLAG_ALLOW_TRIM;
        }
        if self.config.allow_recovery && open.flags & SESSION_FLAG_RECOVERY != 0 {
            session_flags |= SESSION_FLAG_RECOVERY;
        }
        validate_session_flags(session_flags)?;

        let max_blocks_by_payload = self
            .negotiated_max_payload
            .saturating_sub(READ_RESPONSE_OVERHEAD)
            / self.config.block_size;
        let max_request_blocks = self.config.max_request_blocks.min(max_blocks_by_payload);
        if max_request_blocks == 0 {
            let ack = SessionOpenAck {
                status: codes::INVALID_REQUEST,
                session_flags,
                assigned_session_id: self.session_id,
                max_payload: self.negotiated_max_payload,
                max_inflight: self.config.max_inflight,
                max_request_blocks: self.config.max_request_blocks,
                block_size: self.config.block_size,
            };
            let payload = ack.encode()?;
            let frame = self.next_frame(
                MessageType::SessionOpenAck,
                Flags::RESPONSE,
                request_id,
                0,
                payload,
            )?;
            self.state = SessionState::Failed;
            output.frames.push(frame);
            output.push_event(ServerEvent::OpenRejected {
                status: codes::INVALID_REQUEST,
            });
            return Ok(());
        }
        let limits = SessionLimits {
            max_payload: self.negotiated_max_payload,
            max_inflight: self.config.max_inflight,
            max_request_blocks,
            block_size: self.config.block_size,
            session_flags,
        };
        limits.validate()?;
        let ack = SessionOpenAck {
            status: STATUS_OK,
            session_flags,
            assigned_session_id: self.session_id,
            max_payload: limits.max_payload,
            max_inflight: limits.max_inflight,
            max_request_blocks: limits.max_request_blocks,
            block_size: limits.block_size,
        };
        let payload = ack.encode()?;
        let frame = self.next_frame(
            MessageType::SessionOpenAck,
            Flags::RESPONSE,
            request_id,
            0,
            payload,
        )?;
        self.limits = Some(limits);
        self.state = SessionState::Active;
        self.handshake_deadline = None;
        self.open_record = Some(HandshakeRecord {
            request_id,
            fingerprint,
            frame: frame.clone(),
        });
        output.frames.push(frame);
        output.push_event(ServerEvent::Opened {
            client_id: open.client_id,
            client_name: open.client_name,
            requested_flags: open.flags,
            limits,
        });
        Ok(())
    }

    fn handle_request(
        &mut self,
        frame: Frame,
        now_ms: u64,
        output: &mut ServerOutput,
    ) -> Result<(), SessionError> {
        let request_id = frame.header.request_id;
        if request_id == 0 {
            return Err(SessionError::ZeroRequestId);
        }
        let limits = self
            .limits
            .ok_or_else(|| self.invalid_state("accept a request"))?;
        self.last_activity_ms = Some(now_ms);
        let request_type = frame.header.message_type;
        let fingerprint = payload_fingerprint(request_type, &frame.payload);

        if let Some(pending) = self.pending.get(&request_id) {
            if pending.fingerprint != fingerprint {
                self.reject_request(
                    request_id,
                    request_type,
                    fingerprint,
                    codes::INVALID_REQUEST,
                    0,
                    "request ID reused with different content",
                    CachePolicy::Skip,
                    now_ms,
                    output,
                )?;
                return Ok(());
            }
            output.push_event(ServerEvent::DuplicateRequest {
                request_id,
                message_type: request_type,
                replayed: false,
            });
            return Ok(());
        }

        self.prune_completed(now_ms);
        if let Some(entry) = self.completed.get(&request_id).cloned() {
            if entry.fingerprint != fingerprint {
                self.reject_request(
                    request_id,
                    request_type,
                    fingerprint,
                    codes::INVALID_REQUEST,
                    0,
                    "request ID reused with different content",
                    CachePolicy::Skip,
                    now_ms,
                    output,
                )?;
                return Ok(());
            }
            if let Some(payload) = entry.payload.clone() {
                let frames = self.next_frames(
                    entry.response_type,
                    Flags::RESPONSE,
                    request_id,
                    self.session_id,
                    payload,
                    limits.max_payload,
                )?;
                output.frames.extend(frames);
                output.push_event(ServerEvent::DuplicateRequest {
                    request_id,
                    message_type: request_type,
                    replayed: true,
                });
                return Ok(());
            }
            if entry.replayable {
                output.push_event(ServerEvent::DuplicateRequest {
                    request_id,
                    message_type: request_type,
                    replayed: false,
                });
                return self.execute_new_request(frame, now_ms, output);
            }
            self.reject_request(
                request_id,
                request_type,
                fingerprint,
                codes::INVALID_REQUEST,
                0,
                "duplicate window expired; outcome is unknown",
                CachePolicy::Store,
                now_ms,
                output,
            )?;
            return Ok(());
        }

        if request_id <= self.highest_request_id {
            if request_type == MessageType::BlockWrite {
                if !self.take_retryable_write(request_id, now_ms) {
                    self.reject_request(
                        request_id,
                        request_type,
                        fingerprint,
                        codes::INVALID_REQUEST,
                        0,
                        "duplicate window expired; write outcome is unknown",
                        CachePolicy::Store,
                        now_ms,
                        output,
                    )?;
                    return Ok(());
                }
            } else {
                output.push_event(ServerEvent::DuplicateRequest {
                    request_id,
                    message_type: request_type,
                    replayed: false,
                });
            }
        }
        if request_type == MessageType::BlockWrite && !self.pinned_cache_has_room(now_ms) {
            // Backpressure: refuse before executing so the pinned duplicate
            // cache can never grow past its count/byte limits. The request is
            // recorded as retryable so the client's BUSY retry is not mistaken
            // for an expired duplicate of an executed write.
            self.reject_request(
                request_id,
                request_type,
                fingerprint,
                codes::BUSY,
                100,
                "duplicate-response cache is full; retry later",
                CachePolicy::Skip,
                now_ms,
                output,
            )?;
            return Ok(());
        }
        self.retryable_writes.remove(&request_id);
        self.execute_new_request(frame, now_ms, output)
    }

    fn execute_new_request(
        &mut self,
        frame: Frame,
        now_ms: u64,
        output: &mut ServerOutput,
    ) -> Result<(), SessionError> {
        let request_id = frame.header.request_id;
        let request_type = frame.header.message_type;
        let fingerprint = payload_fingerprint(request_type, &frame.payload);
        let context = ResponseContext {
            request_id,
            request_type,
            fingerprint,
        };
        match request_type {
            MessageType::SessionClose => self.handle_close(frame, context, now_ms, output),
            MessageType::SessionReset => self.handle_reset(frame, context, now_ms, output),
            MessageType::Heartbeat => self.handle_heartbeat(frame, context, now_ms, output),
            MessageType::Cancel => self.handle_cancel(frame, context, now_ms, output),
            MessageType::DeviceInfo
            | MessageType::GetCapacity
            | MessageType::BlockRead
            | MessageType::BlockWrite
            | MessageType::BlockDeallocate
            | MessageType::Flush
            | MessageType::RecoveryQuery => {
                let request = decode_server_request(request_type, &frame.payload)?;
                self.accept_storage_request(request_id, request, context, now_ms, output)
            }
            _ => Err(SessionError::UnexpectedMessage {
                expected: MessageType::BlockRead,
                actual: request_type,
            }),
        }
    }

    fn accept_storage_request(
        &mut self,
        request_id: u64,
        request: ServerRequest,
        context: ResponseContext,
        now_ms: u64,
        output: &mut ServerOutput,
    ) -> Result<(), SessionError> {
        let limits = self
            .limits
            .ok_or_else(|| self.invalid_state("accept a request"))?;
        if self.pending.len() >= limits.max_inflight as usize {
            self.reject_request(
                request_id,
                context.request_type,
                context.fingerprint,
                codes::BUSY,
                100,
                "in-flight request limit reached",
                CachePolicy::Skip,
                now_ms,
                output,
            )?;
            return Ok(());
        }

        match &request {
            ServerRequest::BlockRead(read) => {
                if read.block_count > limits.max_request_blocks {
                    self.reject_request(
                        request_id,
                        context.request_type,
                        context.fingerprint,
                        codes::INVALID_REQUEST,
                        0,
                        "read block count exceeds the negotiated limit",
                        CachePolicy::Budget,
                        now_ms,
                        output,
                    )?;
                    return Ok(());
                }
                if !self.range_valid(read.lba, u64::from(read.block_count)) {
                    self.reject_request(
                        request_id,
                        context.request_type,
                        context.fingerprint,
                        codes::OUT_OF_RANGE,
                        0,
                        "read range exceeds device capacity",
                        CachePolicy::Budget,
                        now_ms,
                        output,
                    )?;
                    return Ok(());
                }
            }
            ServerRequest::BlockWrite(write) => {
                if limits.session_flags & SESSION_FLAG_READ_ONLY != 0 {
                    self.reject_request(
                        request_id,
                        context.request_type,
                        context.fingerprint,
                        codes::READ_ONLY,
                        0,
                        "session is read-only",
                        CachePolicy::Store,
                        now_ms,
                        output,
                    )?;
                    return Ok(());
                }
                if write.block_count > limits.max_request_blocks {
                    self.reject_request(
                        request_id,
                        context.request_type,
                        context.fingerprint,
                        codes::INVALID_REQUEST,
                        0,
                        "write block count exceeds the negotiated limit",
                        CachePolicy::Store,
                        now_ms,
                        output,
                    )?;
                    return Ok(());
                }
                let expected =
                    limits
                        .byte_len(write.block_count)
                        .ok_or(SessionError::LimitExceeded {
                            field: "write data length",
                            value: u64::from(write.block_count),
                            max: u64::from(limits.max_request_blocks),
                        })?;
                if write.data.len() != expected {
                    self.reject_request(
                        request_id,
                        context.request_type,
                        context.fingerprint,
                        codes::MALFORMED_PAYLOAD,
                        0,
                        "write data length does not match block count",
                        CachePolicy::Store,
                        now_ms,
                        output,
                    )?;
                    return Ok(());
                }
                if !self.range_valid(write.lba, u64::from(write.block_count)) {
                    self.reject_request(
                        request_id,
                        context.request_type,
                        context.fingerprint,
                        codes::OUT_OF_RANGE,
                        0,
                        "write range exceeds device capacity",
                        CachePolicy::Store,
                        now_ms,
                        output,
                    )?;
                    return Ok(());
                }
            }
            ServerRequest::BlockDeallocate(deallocate) => {
                if limits.session_flags & SESSION_FLAG_READ_ONLY != 0 {
                    self.reject_request(
                        request_id,
                        context.request_type,
                        context.fingerprint,
                        codes::READ_ONLY,
                        0,
                        "session is read-only",
                        CachePolicy::Budget,
                        now_ms,
                        output,
                    )?;
                    return Ok(());
                }
                if limits.session_flags & SESSION_FLAG_ALLOW_TRIM == 0 {
                    self.reject_request(
                        request_id,
                        context.request_type,
                        context.fingerprint,
                        codes::FORBIDDEN,
                        0,
                        "TRIM is not allowed in this session",
                        CachePolicy::Budget,
                        now_ms,
                        output,
                    )?;
                    return Ok(());
                }
                if !self.range_valid(deallocate.lba, deallocate.block_count) {
                    self.reject_request(
                        request_id,
                        context.request_type,
                        context.fingerprint,
                        codes::OUT_OF_RANGE,
                        0,
                        "deallocate range exceeds device capacity",
                        CachePolicy::Budget,
                        now_ms,
                        output,
                    )?;
                    return Ok(());
                }
            }
            ServerRequest::DeviceInfo
            | ServerRequest::GetCapacity
            | ServerRequest::Flush(_)
            | ServerRequest::RecoveryQuery => {}
        }

        self.pending.insert(
            request_id,
            PendingRequest {
                request: request.clone(),
                fingerprint: context.fingerprint,
            },
        );
        self.mark_request_seen(request_id);
        output.push_event(ServerEvent::Request {
            request_id,
            request,
        });
        Ok(())
    }

    fn handle_close(
        &mut self,
        frame: Frame,
        context: ResponseContext,
        now_ms: u64,
        output: &mut ServerOutput,
    ) -> Result<(), SessionError> {
        let close = SessionClose::decode(&frame.payload)?;
        if !self.pending.is_empty() {
            self.reject_request(
                context.request_id,
                context.request_type,
                context.fingerprint,
                codes::BUSY,
                0,
                "cannot close while storage requests are outstanding",
                CachePolicy::Skip,
                now_ms,
                output,
            )?;
            return Ok(());
        }
        let response = ResponsePayload::SessionClose(SessionCloseAck { status: STATUS_OK });
        self.send_response(context, response, CachePolicy::Store, now_ms, output)?;
        self.mark_request_seen(context.request_id);
        self.state = SessionState::Closed;
        self.handshake_deadline = None;
        output.push_event(ServerEvent::Closed {
            reason: close.reason,
        });
        Ok(())
    }

    fn handle_reset(
        &mut self,
        frame: Frame,
        context: ResponseContext,
        now_ms: u64,
        output: &mut ServerOutput,
    ) -> Result<(), SessionError> {
        if self.state != SessionState::Suspended {
            return Err(self.invalid_state("accept SESSION_RESET outside SUSPENDED"));
        }
        let reset = SessionReset::decode(&frame.payload)?;
        if !self.pending.is_empty() {
            self.abandon_pending(output);
        }
        if reset.last_committed_sequence > self.committed_sequence {
            let response = ResponsePayload::SessionReset(SessionResetAck {
                status: codes::INTEGRITY_ERROR,
                last_committed_sequence: self.committed_sequence,
            });
            self.send_response(context, response, CachePolicy::Store, now_ms, output)?;
            self.mark_request_seen(context.request_id);
            self.state = SessionState::Failed;
            output.push_event(ServerEvent::ResetRejected {
                client_sequence: reset.last_committed_sequence,
                server_sequence: self.committed_sequence,
            });
            return Ok(());
        }
        let response = ResponsePayload::SessionReset(SessionResetAck {
            status: STATUS_OK,
            last_committed_sequence: self.committed_sequence,
        });
        self.send_response(context, response, CachePolicy::Store, now_ms, output)?;
        self.mark_request_seen(context.request_id);
        self.fragments.clear();
        self.state = SessionState::Active;
        self.next_sequence = 1;
        self.expected_sequence = 1;
        self.handshake_deadline = None;
        self.last_activity_ms = Some(now_ms);
        output.push_event(ServerEvent::ResetComplete {
            last_committed_sequence: self.committed_sequence,
        });
        Ok(())
    }

    fn handle_heartbeat(
        &mut self,
        frame: Frame,
        context: ResponseContext,
        now_ms: u64,
        output: &mut ServerOutput,
    ) -> Result<(), SessionError> {
        let heartbeat = Heartbeat::decode(&frame.payload)?;
        let ack = HeartbeatAck {
            echoed_ms: heartbeat.monotonic_ms,
            server_queue_depth: u32::try_from(self.pending.len()).unwrap_or(u32::MAX),
            health_flags: 0,
            server_monotonic_ms: now_ms,
        };
        self.send_response(
            context,
            ResponsePayload::Heartbeat(ack),
            CachePolicy::Skip,
            now_ms,
            output,
        )?;
        self.mark_request_seen(context.request_id);
        output.push_event(ServerEvent::Heartbeat {
            request_id: context.request_id,
            heartbeat,
        });
        Ok(())
    }

    fn handle_cancel(
        &mut self,
        frame: Frame,
        context: ResponseContext,
        now_ms: u64,
        output: &mut ServerOutput,
    ) -> Result<(), SessionError> {
        let cancel = Cancel::decode(&frame.payload)?;
        let status = if let Some(target) = self.pending.remove(&cancel.target_request_id) {
            let error = error_payload(codes::CANCELLED, 0, 0, "request cancelled by the client");
            let target_context = ResponseContext {
                request_id: cancel.target_request_id,
                request_type: target.request.message_type(),
                fingerprint: target.fingerprint,
            };
            let payload = ResponsePayload::Error(error).encode()?;
            let policy = if target.request.message_type() == MessageType::BlockWrite {
                CachePolicy::Store
            } else {
                CachePolicy::Budget
            };
            self.remember_completed(target_context, MessageType::Error, payload, policy, now_ms);
            output.push_event(ServerEvent::RequestCancelled {
                target_request_id: cancel.target_request_id,
                reason: cancel.reason,
            });
            STATUS_OK
        } else {
            codes::INVALID_REQUEST
        };
        let ack = CancelAck {
            target_request_id: cancel.target_request_id,
            status,
        };
        self.send_response(
            context,
            ResponsePayload::Cancel(ack),
            CachePolicy::Store,
            now_ms,
            output,
        )?;
        self.mark_request_seen(context.request_id);
        Ok(())
    }

    fn handle_disconnect(
        &mut self,
        frame: Frame,
        output: &mut ServerOutput,
    ) -> Result<(), SessionError> {
        self.require_frame_session_id(&frame)?;
        let disconnect = Disconnect::decode(&frame.payload)?;
        self.abandon_pending(output);
        self.state = SessionState::Closed;
        self.handshake_deadline = None;
        output.push_event(ServerEvent::Disconnected {
            reason: disconnect.reason,
        });
        Ok(())
    }

    fn handle_client_error(
        &mut self,
        frame: Frame,
        output: &mut ServerOutput,
    ) -> Result<(), SessionError> {
        self.require_frame_session_id(&frame)?;
        let error = ErrorPayload::decode(&frame.payload)?;
        output.push_event(ServerEvent::ClientError { error });
        Ok(())
    }

    fn validate_response(
        &self,
        request: &ServerRequest,
        response: &ResponsePayload,
    ) -> Result<(), SessionError> {
        let limits = self
            .limits
            .ok_or_else(|| self.invalid_state("validate a response"))?;
        if matches!(response, ResponsePayload::Error(_)) {
            return Ok(());
        }
        match (request, response) {
            (ServerRequest::DeviceInfo, ResponsePayload::DeviceInfo(info)) => {
                if info.block_size != limits.block_size {
                    return Err(SessionError::PayloadMismatch(
                        "device block size differs from the session block size",
                    ));
                }
                if info.total_blocks != self.config.total_blocks {
                    return Err(SessionError::PayloadMismatch(
                        "device total_blocks differs from server configuration",
                    ));
                }
                if info.max_request_blocks > limits.max_request_blocks {
                    return Err(SessionError::PayloadMismatch(
                        "device max_request_blocks exceeds the negotiated limit",
                    ));
                }
            }
            (ServerRequest::GetCapacity, ResponsePayload::Capacity(capacity)) => {
                if capacity.block_size != limits.block_size {
                    return Err(SessionError::PayloadMismatch(
                        "capacity block size differs from the session block size",
                    ));
                }
                if capacity.total_blocks != self.config.total_blocks {
                    return Err(SessionError::PayloadMismatch(
                        "capacity total_blocks differs from server configuration",
                    ));
                }
                if capacity.max_request_blocks > limits.max_request_blocks {
                    return Err(SessionError::PayloadMismatch(
                        "capacity max_request_blocks exceeds the negotiated limit",
                    ));
                }
            }
            (ServerRequest::BlockRead(read), ResponsePayload::BlockRead(result)) => {
                if result.lba != read.lba || result.block_count != read.block_count {
                    return Err(SessionError::PayloadMismatch(
                        "BLOCK_READ_RESPONSE identity does not match the request",
                    ));
                }
                if result.status == 0 {
                    let expected =
                        limits
                            .byte_len(result.block_count)
                            .ok_or(SessionError::LimitExceeded {
                                field: "read data length",
                                value: u64::from(result.block_count),
                                max: u64::from(limits.max_request_blocks),
                            })?;
                    if result.data.len() != expected {
                        return Err(SessionError::PayloadMismatch(
                            "read data length must equal block_count * block_size",
                        ));
                    }
                }
            }
            (ServerRequest::BlockWrite(write), ResponsePayload::BlockWrite(result)) => {
                if result.lba != write.lba || result.block_count != write.block_count {
                    return Err(SessionError::PayloadMismatch(
                        "BLOCK_WRITE_RESPONSE identity does not match the request",
                    ));
                }
            }
            (
                ServerRequest::BlockDeallocate(deallocate),
                ResponsePayload::BlockDeallocate(result),
            ) => {
                if result.lba != deallocate.lba || result.block_count != deallocate.block_count {
                    return Err(SessionError::PayloadMismatch(
                        "BLOCK_DEALLOCATE_RESPONSE identity does not match the request",
                    ));
                }
            }
            (ServerRequest::Flush(flush), ResponsePayload::Flush(result)) => {
                if result.transaction_id != flush.transaction_id {
                    return Err(SessionError::PayloadMismatch(
                        "FLUSH_RESPONSE transaction does not match the request",
                    ));
                }
            }
            (ServerRequest::RecoveryQuery, ResponsePayload::RecoveryStatus(_)) => {}
            _ => {
                return Err(SessionError::PayloadMismatch(
                    "response payload type does not match the request",
                ));
            }
        }
        Ok(())
    }

    fn send_response(
        &mut self,
        context: ResponseContext,
        response: ResponsePayload,
        policy: CachePolicy,
        now_ms: u64,
        output: &mut ServerOutput,
    ) -> Result<(), SessionError> {
        let payload = response.encode()?;
        let limits = self
            .limits
            .ok_or_else(|| self.invalid_state("send a response"))?;
        let response_type = response.message_type();
        let frames = self.next_frames(
            response_type,
            Flags::RESPONSE,
            context.request_id,
            self.session_id,
            payload.clone(),
            limits.max_payload,
        )?;
        if policy != CachePolicy::Skip {
            self.remember_completed(context, response_type, payload, policy, now_ms);
        }
        output.frames.extend(frames);
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn reject_request(
        &mut self,
        request_id: u64,
        request_type: MessageType,
        fingerprint: [u8; 32],
        code: u32,
        retry_after_ms: u32,
        message: &'static str,
        policy: CachePolicy,
        now_ms: u64,
        output: &mut ServerOutput,
    ) -> Result<(), SessionError> {
        let error = error_payload(code, retry_after_ms, 0, message);
        let context = ResponseContext {
            request_id,
            request_type,
            fingerprint,
        };
        self.send_response(
            context,
            ResponsePayload::Error(error),
            policy,
            now_ms,
            output,
        )?;
        if policy != CachePolicy::Skip {
            // The terminal rejection is durably cached, so this request ID is
            // now consumed like any other executed request.
            self.mark_request_seen(request_id);
        } else if request_type == MessageType::BlockWrite && !self.pending.contains_key(&request_id)
        {
            // Transient backpressure before execution: the write did NOT run,
            // so its retry must remain executable and must not advance the
            // high-water mark.
            self.remember_retryable_write(request_id, now_ms);
        }
        output.push_event(ServerEvent::RequestRejected { request_id, code });
        Ok(())
    }

    fn mark_request_seen(&mut self, request_id: u64) {
        self.highest_request_id = self.highest_request_id.max(request_id);
    }

    fn remember_retryable_write(&mut self, request_id: u64, now_ms: u64) {
        self.prune_retryable_writes(now_ms);
        if !self.retryable_writes.contains_key(&request_id)
            && self.retryable_writes.len() >= self.config.duplicate_capacity
        {
            self.retryable_writes.pop_first();
        }
        self.retryable_writes
            .insert(request_id, add_ms(now_ms, self.config.duplicate_window_ms));
    }

    fn take_retryable_write(&mut self, request_id: u64, now_ms: u64) -> bool {
        self.prune_retryable_writes(now_ms);
        self.retryable_writes.remove(&request_id).is_some()
    }

    fn prune_retryable_writes(&mut self, now_ms: u64) {
        self.retryable_writes
            .retain(|_, expires_at| *expires_at > now_ms);
    }

    fn pinned_cache_has_room(&mut self, now_ms: u64) -> bool {
        self.prune_completed(now_ms);
        let reserve = PINNED_WRITE_RESERVE_BYTES
            .min(self.config.max_cached_response_bytes)
            .max(1);
        let mut pinned_entries = 0usize;
        let mut pinned_bytes = 0usize;
        for entry in self.completed.values().filter(|entry| entry.pinned) {
            pinned_entries = pinned_entries.saturating_add(1);
            pinned_bytes = pinned_bytes.saturating_add(entry.payload_bytes);
        }
        let mut pending_writes = 0usize;
        for pending in self.pending.values() {
            if pending.request.message_type() == MessageType::BlockWrite {
                pending_writes = pending_writes.saturating_add(1);
            }
        }
        let entries_needed = pinned_entries
            .saturating_add(pending_writes)
            .saturating_add(1);
        let bytes_needed = pinned_bytes
            .saturating_add(pending_writes.saturating_mul(reserve))
            .saturating_add(reserve);
        entries_needed <= self.config.duplicate_capacity
            && bytes_needed <= self.config.duplicate_cache_bytes
    }

    fn remember_completed(
        &mut self,
        context: ResponseContext,
        response_type: MessageType,
        payload: Vec<u8>,
        policy: CachePolicy,
        now_ms: u64,
    ) {
        self.prune_completed(now_ms);
        let pinned = matches!(
            context.request_type,
            MessageType::BlockWrite | MessageType::SessionClose | MessageType::SessionReset
        );
        let mut stored = match policy {
            CachePolicy::Skip => return,
            CachePolicy::Store => Some(payload),
            CachePolicy::Budget => {
                if payload.len() <= self.config.max_cached_response_bytes {
                    Some(payload)
                } else {
                    None
                }
            }
        };
        let request_id = context.request_id;
        let replacing = self.completed.contains_key(&request_id);
        if let Some(bytes) = &stored {
            // Evict only non-pinned entries; pinned entries are accounted for
            // by pinned_cache_has_room and must never push the cache over its
            // byte limit.
            while self.completed_bytes.saturating_add(bytes.len())
                > self.config.duplicate_cache_bytes
            {
                if !self.evict_oldest(true) {
                    break;
                }
            }
            if self.completed_bytes.saturating_add(bytes.len()) > self.config.duplicate_cache_bytes
            {
                stored = None;
            }
        }
        if !replacing {
            while self.completed.len() >= self.config.duplicate_capacity {
                if !self.evict_oldest(true) {
                    break;
                }
            }
            if self.completed.len() >= self.config.duplicate_capacity {
                // The cache is full of pinned entries. Skip remembering this
                // outcome rather than exceeding duplicate_capacity.
                return;
            }
        }
        let payload_bytes = stored.as_ref().map_or(0, Vec::len);
        let entry = CompletedRequest {
            response_type,
            fingerprint: context.fingerprint,
            payload: stored,
            payload_bytes,
            replayable: context.request_type != MessageType::BlockWrite,
            pinned,
            expires_at: add_ms(now_ms, self.config.duplicate_window_ms),
        };
        if let Some(old) = self.completed.insert(request_id, entry) {
            self.completed_bytes = self.completed_bytes.saturating_sub(old.payload_bytes);
        }
        if let Some(position) = self.completed_order.iter().position(|id| *id == request_id) {
            self.completed_order.remove(position);
        }
        self.completed_order.push_back(request_id);
        self.completed_bytes = self.completed_bytes.saturating_add(payload_bytes);
    }

    fn prune_completed(&mut self, now_ms: u64) {
        while let Some(id) = self.completed_order.front().copied() {
            let expired = self
                .completed
                .get(&id)
                .is_none_or(|entry| entry.expires_at <= now_ms);
            if !expired {
                break;
            }
            self.completed_order.pop_front();
            if let Some(entry) = self.completed.remove(&id) {
                self.completed_bytes = self.completed_bytes.saturating_sub(entry.payload_bytes);
            }
        }
    }

    fn evict_oldest(&mut self, include_payloadless: bool) -> bool {
        let Some(position) = self.completed_order.iter().position(|id| {
            self.completed.get(id).is_some_and(|entry| {
                !entry.pinned && (include_payloadless || entry.payload.is_some())
            })
        }) else {
            return false;
        };
        let Some(id) = self.completed_order.remove(position) else {
            return false;
        };
        if let Some(entry) = self.completed.remove(&id) {
            self.completed_bytes = self.completed_bytes.saturating_sub(entry.payload_bytes);
        }
        true
    }

    fn try_replay_closed(
        &mut self,
        frame: &Frame,
        now_ms: u64,
        output: &mut ServerOutput,
    ) -> Result<bool, SessionError> {
        self.require_frame_session_id(frame)?;
        let request_id = frame.header.request_id;
        if request_id == 0 {
            return Err(SessionError::ZeroRequestId);
        }
        self.prune_completed(now_ms);
        let Some(entry) = self.completed.get(&request_id).cloned() else {
            return Ok(false);
        };
        let fingerprint = payload_fingerprint(frame.header.message_type, &frame.payload);
        if entry.fingerprint != fingerprint {
            return Ok(false);
        }
        let Some(payload) = entry.payload else {
            return Ok(false);
        };
        let max_payload = self
            .limits
            .map_or(MAX_PAYLOAD_LEN, |limits| limits.max_payload);
        let responses = self.next_frames(
            entry.response_type,
            Flags::RESPONSE,
            request_id,
            self.session_id,
            payload,
            max_payload,
        )?;
        output.frames.extend(responses);
        output.push_event(ServerEvent::DuplicateRequest {
            request_id,
            message_type: frame.header.message_type,
            replayed: true,
        });
        Ok(true)
    }

    fn range_valid(&self, lba: u64, block_count: u64) -> bool {
        lba.checked_add(block_count)
            .is_some_and(|end| end <= self.config.total_blocks)
    }

    fn abandon_pending(&mut self, output: &mut ServerOutput) {
        let ids: Vec<u64> = self.pending.keys().copied().collect();
        for id in ids {
            output.push_event(ServerEvent::RequestAbandoned { request_id: id });
        }
        self.pending.clear();
    }

    fn send_disconnect(
        &mut self,
        reason: u32,
        output: &mut ServerOutput,
    ) -> Result<(), SessionError> {
        let request_id = self.next_request_id;
        self.next_request_id = request_id
            .checked_add(1)
            .ok_or(SessionError::SequenceOverflow)?;
        let session_id = self.expected_frame_session_id();
        let payload = Disconnect { reason }.encode()?;
        let frame = self.next_frame(
            MessageType::Disconnect,
            Flags::REQUEST,
            request_id,
            session_id,
            payload,
        )?;
        output.frames.push(frame);
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn next_frames(
        &mut self,
        message_type: MessageType,
        flags: Flags,
        request_id: u64,
        session_id: u64,
        payload: Vec<u8>,
        max_payload: u32,
    ) -> Result<Vec<Frame>, SessionError> {
        if payload.len() > max_payload as usize {
            return Err(SessionError::LimitExceeded {
                field: "logical payload",
                value: payload.len() as u64,
                max: u64::from(max_payload),
            });
        }
        Ok(vec![self.next_frame(
            message_type,
            flags,
            request_id,
            session_id,
            payload,
        )?])
    }

    fn next_frame(
        &mut self,
        message_type: MessageType,
        flags: Flags,
        request_id: u64,
        session_id: u64,
        payload: Vec<u8>,
    ) -> Result<Frame, SessionError> {
        let sequence = self.next_sequence;
        self.next_sequence = sequence
            .checked_add(1)
            .ok_or(SessionError::SequenceOverflow)?;
        Frame::new(
            message_type,
            flags,
            request_id,
            session_id,
            sequence,
            payload,
        )
        .map_err(SessionError::Protocol)
    }

    fn require_active(&self, action: &'static str) -> Result<(), SessionError> {
        if self.state != SessionState::Active || self.limits.is_none() {
            return Err(self.invalid_state(action));
        }
        Ok(())
    }

    fn expected_frame_session_id(&self) -> u64 {
        if matches!(
            self.state,
            SessionState::Active | SessionState::Suspended | SessionState::Closed
        ) {
            self.session_id
        } else {
            0
        }
    }

    fn require_frame_session_id(&self, frame: &Frame) -> Result<(), SessionError> {
        let expected = self.expected_frame_session_id();
        if frame.header.session_id != expected {
            return Err(SessionError::UnexpectedSessionId {
                expected,
                actual: frame.header.session_id,
            });
        }
        Ok(())
    }

    fn invalid_state(&self, action: &'static str) -> SessionError {
        SessionError::InvalidState {
            state: self.state,
            action,
        }
    }

    fn fail(&mut self) {
        self.state = SessionState::Failed;
        self.handshake_deadline = None;
        self.pending.clear();
        self.fragments.clear();
    }
}

fn decode_server_request(
    message_type: MessageType,
    payload: &[u8],
) -> Result<ServerRequest, SessionError> {
    match message_type {
        MessageType::DeviceInfo => {
            if payload.is_empty() {
                Ok(ServerRequest::DeviceInfo)
            } else {
                Err(SessionError::PayloadMismatch(
                    "DEVICE_INFO request payload must be empty",
                ))
            }
        }
        MessageType::GetCapacity => {
            if payload.is_empty() {
                Ok(ServerRequest::GetCapacity)
            } else {
                Err(SessionError::PayloadMismatch(
                    "GET_CAPACITY request payload must be empty",
                ))
            }
        }
        MessageType::BlockRead => Ok(ServerRequest::BlockRead(BlockRead::decode(payload)?)),
        MessageType::BlockWrite => Ok(ServerRequest::BlockWrite(BlockWrite::decode(payload)?)),
        MessageType::BlockDeallocate => Ok(ServerRequest::BlockDeallocate(
            BlockDeallocate::decode(payload)?,
        )),
        MessageType::Flush => Ok(ServerRequest::Flush(Flush::decode(payload)?)),
        MessageType::RecoveryQuery => {
            if payload.is_empty() {
                Ok(ServerRequest::RecoveryQuery)
            } else {
                Err(SessionError::PayloadMismatch(
                    "RECOVERY_QUERY request payload must be empty",
                ))
            }
        }
        _ => Err(SessionError::UnexpectedMessage {
            expected: MessageType::BlockRead,
            actual: message_type,
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auth_response_without_advertised_auth_feature_is_rejected() {
        let mut session = ServerSession::new(ServerConfig::default(), [0x22; 16], 0x1234)
            .expect("server config")
            .with_auth(ServerAuth::pairing_hmac([0x33; 32], [0x44; 32]));
        // Defense in depth: even if a session reached AUTH_SENT without the
        // client advertising the configured method, AUTH_RESPONSE is rejected.
        session.state = SessionState::AuthSent;
        session.client_features = 0;
        let payload = AuthResponse {
            method: crate::payload::AUTH_METHOD_PAIRING_HMAC_SHA256,
            proof: [0x55; 32],
        }
        .encode()
        .expect("auth response payload");
        let frame =
            Frame::new(MessageType::AuthResponse, Flags::REQUEST, 2, 0, 1, payload).expect("frame");
        let output = session.on_frame(frame, 0).expect("rejected auth");
        assert!(output.frames.iter().any(|frame| {
            frame.header.message_type == MessageType::Error
                && ErrorPayload::decode(&frame.payload)
                    .is_ok_and(|error| error.code == codes::UNAUTHENTICATED)
        }));
        assert!(output
            .events
            .iter()
            .any(|event| matches!(event, ServerEvent::AuthFailed { .. })));
        assert_eq!(session.state(), SessionState::Failed);
    }
}
