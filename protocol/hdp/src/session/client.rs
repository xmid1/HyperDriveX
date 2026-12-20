//! Client side of the HDP v1 session state machine.

use std::collections::{BTreeMap, VecDeque};

use crate::payload::{
    codes, AuthChallenge, AuthResponse, BlockDeallocate, BlockDeallocateResponse, BlockRead,
    BlockReadResponse, BlockWrite, BlockWriteResponse, CancelAck, Capacity, DeviceInfoResponse,
    Disconnect, ErrorPayload, Flush, FlushResponse, Heartbeat, HeartbeatAck, Hello, HelloAck,
    RecoveryComplete, RecoveryStatus, SessionClose, SessionCloseAck, SessionOpen, SessionOpenAck,
    SessionReset, SessionResetAck, SESSION_FLAG_ALLOW_TRIM, SESSION_FLAG_READ_ONLY,
};
use crate::session::auth::{
    auth_feature, auth_transcript, client_auth_key, compute_proof, AuthTranscript,
    AUTH_FEATURE_MASK,
};
use crate::session::fragment::{FragmentOutcome, FragmentReassembler};
use crate::session::{
    add_ms, error_payload, expected_response, observe_sequence, payload_fingerprint,
    request_timeout, retry_delay_ms, validate_session_flags, ClientAuth, ResponsePayload,
    SequenceAnomaly, SessionError, SessionLimits, SessionState, SuspendReason, Timeouts,
    HELLO_STATUS_OK,
};
use crate::{Flags, Frame, MessageType, MAX_NAME_LEN, MAX_PAYLOAD_LEN, MIN_NEGOTIATED_PAYLOAD};

/// Client configuration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClientConfig {
    pub device_name: String,
    pub client_name: String,
    pub client_id: u64,
    pub requested_flags: u32,
    pub offered_max_payload: u32,
    pub features: u32,
    pub timeouts: Timeouts,
    pub duplicate_window_ms: u64,
    pub duplicate_capacity: usize,
}

impl ClientConfig {
    fn validate(&self) -> Result<(), SessionError> {
        if self.device_name.len() > MAX_NAME_LEN || self.client_name.len() > MAX_NAME_LEN {
            return Err(SessionError::InvalidConfiguration(
                "names must not exceed MAX_NAME_LEN UTF-8 bytes",
            ));
        }
        validate_session_flags(self.requested_flags).map_err(|_| {
            SessionError::InvalidConfiguration("requested_flags contains unknown bits")
        })?;
        if !(MIN_NEGOTIATED_PAYLOAD..=MAX_PAYLOAD_LEN).contains(&self.offered_max_payload) {
            return Err(SessionError::InvalidConfiguration(
                "offered_max_payload is outside 512..=4 MiB",
            ));
        }
        if self.features & AUTH_FEATURE_MASK != 0 {
            return Err(SessionError::InvalidConfiguration(
                "features must not set AUTH bits; enable AUTH with with_auth",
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
        Ok(())
    }
}

/// One validated outbound request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClientRequest {
    pub request_id: u64,
    pub frame: Frame,
}

/// Client-facing observable event.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ClientEvent {
    Opened {
        session_id: u64,
        limits: SessionLimits,
        server_name: String,
        server_features: u32,
        server_nonce: [u8; 16],
    },
    Response {
        request_id: u64,
        response: ResponsePayload,
    },
    ErrorResponse {
        request_id: u64,
        error: ErrorPayload,
    },
    HeartbeatAck {
        request_id: u64,
        ack: HeartbeatAck,
    },
    Cancelled {
        target_request_id: u64,
        status: u32,
    },
    Retrying {
        request_id: u64,
        attempt: u8,
        delay_ms: u64,
    },
    TimedOut {
        request_id: u64,
    },
    Abandoned {
        request_id: u64,
    },
    LateResponse {
        request_id: u64,
    },
    DuplicateResponse {
        request_id: u64,
    },
    SequenceAnomaly(SequenceAnomaly),
    Suspended {
        reason: SuspendReason,
    },
    TransportLost {
        recoverable: bool,
    },
    HandshakeFailed {
        status: u16,
    },
    HandshakeTimedOut,
    HandshakeRejected {
        error: ErrorPayload,
    },
    OpenRejected {
        status: u32,
    },
    ResetRejected {
        status: u32,
    },
    ResetComplete {
        last_committed_sequence: u64,
    },
    Closed {
        status: u32,
    },
    Disconnected {
        reason: u32,
    },
    ServerError {
        error: ErrorPayload,
    },
    RecoveryComplete {
        notification: RecoveryComplete,
    },
    FragmentTimedOut {
        request_id: u64,
    },
    AuthFailed {
        error: ErrorPayload,
    },
    AuthTimedOut,
}

/// Result of a client state-machine operation.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ClientOutput {
    pub frames: Vec<Frame>,
    pub events: Vec<ClientEvent>,
}

impl ClientOutput {
    fn push_frame(&mut self, frame: Frame) {
        self.frames.push(frame);
    }

    fn push_event(&mut self, event: ClientEvent) {
        self.events.push(event);
    }
}

#[derive(Clone, Debug)]
struct HandshakeAttempt {
    request_type: MessageType,
    expected_response: MessageType,
    request_id: u64,
    payload: Vec<u8>,
    timeout_at: u64,
    next_retry_at: u64,
    attempts: u8,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum RequestParams {
    None,
    BlockRead { lba: u64, block_count: u32 },
    BlockWrite { lba: u64, block_count: u32 },
    BlockDeallocate { lba: u64, block_count: u64 },
    Flush { transaction_id: u64 },
    Heartbeat { monotonic_ms: u64 },
    Cancel { target_request_id: u64 },
    Reset { client_sequence: u64 },
}

#[derive(Clone, Debug)]
struct PendingRequest {
    request_type: MessageType,
    expected_response: MessageType,
    payload: Vec<u8>,
    params: RequestParams,
    timeout_at: u64,
    next_retry_at: u64,
    attempts: u8,
    retryable: bool,
}

#[derive(Clone, Debug)]
struct CompletedResponse {
    fingerprint: Option<[u8; 32]>,
    expires_at: u64,
}

/// Client HDP v1 session engine.
#[derive(Debug)]
pub struct ClientSession {
    state: SessionState,
    config: ClientConfig,
    next_request_id: u64,
    next_sequence: u64,
    expected_sequence: u64,
    session_id: u64,
    limits: Option<SessionLimits>,
    negotiated_max_payload: u32,
    client_nonce: [u8; 16],
    server_name: String,
    server_features: u32,
    server_nonce: [u8; 16],
    auth: Option<ClientAuth>,
    auth_challenge: Option<[u8; 32]>,
    auth_deadline: Option<u64>,
    handshake: Option<HandshakeAttempt>,
    hello_request_id: Option<u64>,
    auth_request_id: Option<u64>,
    open_request_id: Option<u64>,
    pending: BTreeMap<u64, PendingRequest>,
    completed: BTreeMap<u64, CompletedResponse>,
    completed_order: VecDeque<u64>,
    heartbeat_request_id: Option<u64>,
    next_heartbeat_at: Option<u64>,
    last_committed_sequence: u64,
    capacity_blocks: Option<u64>,
    fragments: FragmentReassembler,
}

impl ClientSession {
    /// Creates a client. The transport must already be authenticated before
    /// frames from this session are delivered or sent.
    pub fn new(config: ClientConfig) -> Result<Self, SessionError> {
        config.validate()?;
        Ok(Self {
            state: SessionState::New,
            config,
            next_request_id: 1,
            next_sequence: 1,
            expected_sequence: 1,
            session_id: 0,
            limits: None,
            negotiated_max_payload: 0,
            client_nonce: [0; 16],
            server_name: String::new(),
            server_features: 0,
            server_nonce: [0; 16],
            auth: None,
            auth_challenge: None,
            auth_deadline: None,
            handshake: None,
            hello_request_id: None,
            auth_request_id: None,
            open_request_id: None,
            pending: BTreeMap::new(),
            completed: BTreeMap::new(),
            completed_order: VecDeque::new(),
            heartbeat_request_id: None,
            next_heartbeat_at: None,
            last_committed_sequence: 0,
            capacity_blocks: None,
            fragments: FragmentReassembler::default(),
        })
    }

    /// Enables the proposed HDP AUTH profile. Call before `start`.
    #[must_use]
    pub fn with_auth(mut self, auth: ClientAuth) -> Self {
        self.auth = Some(auth);
        self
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
    pub fn last_committed_sequence(&self) -> u64 {
        self.last_committed_sequence
    }

    #[must_use]
    pub fn capacity_blocks(&self) -> Option<u64> {
        self.capacity_blocks
    }

    #[must_use]
    pub fn pending_len(&self) -> usize {
        self.pending.len()
    }

    /// Begins the handshake by sending HELLO.
    ///
    /// `client_nonce` must come from a cryptographically secure random source and
    /// must not repeat across pairing attempts.
    pub fn start(
        &mut self,
        client_nonce: [u8; 16],
        now_ms: u64,
    ) -> Result<ClientOutput, SessionError> {
        if self.state != SessionState::New {
            return Err(self.invalid_state("start a session"));
        }
        self.client_nonce = client_nonce;
        let payload = Hello {
            min_version: 1,
            max_version: u16::from(crate::PROTOCOL_VERSION),
            max_payload: self.config.offered_max_payload,
            features: self.advertised_features(),
            client_nonce,
            device_name: self.config.device_name.clone(),
        }
        .encode()?;
        let request_id = self.allocate_request_id()?;
        let frame = self.make_frame(
            MessageType::Hello,
            Flags::REQUEST,
            request_id,
            payload.clone(),
        )?;
        self.handshake = Some(HandshakeAttempt {
            request_type: MessageType::Hello,
            expected_response: MessageType::HelloAck,
            request_id,
            payload,
            timeout_at: add_ms(now_ms, self.config.timeouts.handshake_ms),
            next_retry_at: add_ms(
                now_ms,
                retry_delay_ms(request_id, 1, self.config.timeouts.retry_base_ms),
            ),
            attempts: 0,
        });
        self.hello_request_id = Some(request_id);
        self.state = SessionState::HelloSent;
        let mut output = ClientOutput::default();
        output.push_frame(frame);
        Ok(output)
    }

    /// Handles one validated inbound frame.
    ///
    /// Frame decoding/CRC validation happens before this call.
    pub fn on_frame(&mut self, frame: Frame, now_ms: u64) -> Result<ClientOutput, SessionError> {
        if self.state.is_terminal() {
            return Err(self.invalid_state("accept a frame"));
        }
        let mut output = ClientOutput::default();
        if let Err(error) = self.validate_frame_payload(&frame) {
            self.fail();
            return Err(error);
        }
        let expected_session_id = self.expected_frame_session_id();
        if frame.header.session_id != expected_session_id {
            let error = SessionError::UnexpectedSessionId {
                expected: expected_session_id,
                actual: frame.header.session_id,
            };
            self.fail();
            return Err(error);
        }
        match observe_sequence(&mut self.expected_sequence, frame.header.sequence) {
            Ok(Some(anomaly)) => output.push_event(ClientEvent::SequenceAnomaly(anomaly)),
            Ok(None) => {}
            Err(error) => {
                self.fail();
                return Err(error);
            }
        }
        for request_id in self.fragments.take_expired(now_ms) {
            output.push_event(ClientEvent::FragmentTimedOut { request_id });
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
        output: &mut ClientOutput,
    ) -> Result<(), SessionError> {
        let message = frame.header.message_type;
        match message {
            MessageType::HelloAck => self.handle_hello_ack(frame, now_ms, output),
            MessageType::AuthChallenge => self.handle_auth_challenge(frame, now_ms, output),
            MessageType::SessionOpenAck => self.handle_session_open_ack(frame, now_ms, output),
            MessageType::Heartbeat => self.handle_inbound_heartbeat(frame, now_ms, output),
            MessageType::Error => {
                if frame.header.flags.is_response() {
                    if matches!(
                        self.state,
                        SessionState::HelloSent
                            | SessionState::AuthPending
                            | SessionState::OpenSent
                    ) {
                        self.handle_handshake_error(frame, output)
                    } else {
                        self.handle_response(frame, now_ms, output)
                    }
                } else {
                    self.require_session_id(&frame)?;
                    let error = ErrorPayload::decode(&frame.payload)?;
                    output.push_event(ClientEvent::ServerError { error });
                    Ok(())
                }
            }
            MessageType::Disconnect => self.handle_disconnect(frame, now_ms, output),
            MessageType::RecoveryComplete => {
                if !frame.header.flags.is_response() {
                    return Err(SessionError::UnexpectedMessage {
                        expected: MessageType::Error,
                        actual: message,
                    });
                }
                self.require_active_session_id(&frame)?;
                if frame.header.request_id == 0 {
                    return Err(SessionError::ZeroRequestId);
                }
                let notification = RecoveryComplete::decode(&frame.payload)?;
                output.push_event(ClientEvent::RecoveryComplete { notification });
                Ok(())
            }
            _ if frame.header.flags.is_response() => self.handle_response(frame, now_ms, output),
            _ => Err(SessionError::UnexpectedMessage {
                expected: MessageType::Heartbeat,
                actual: message,
            }),
        }
    }

    fn handle_hello_ack(
        &mut self,
        frame: Frame,
        now_ms: u64,
        output: &mut ClientOutput,
    ) -> Result<(), SessionError> {
        if frame.header.session_id != 0 {
            return Err(SessionError::UnexpectedSessionId {
                expected: 0,
                actual: frame.header.session_id,
            });
        }
        if self.state != SessionState::HelloSent {
            if self.hello_request_id == Some(frame.header.request_id) {
                return Ok(());
            }
            return Err(self.invalid_state("accept HELLO_ACK"));
        }
        let attempt = self
            .handshake
            .take()
            .ok_or_else(|| self.invalid_state("accept HELLO_ACK"))?;
        if frame.header.request_id != attempt.request_id {
            return Err(SessionError::UnexpectedRequestId {
                expected: attempt.request_id,
                actual: frame.header.request_id,
            });
        }
        if attempt.expected_response != MessageType::HelloAck {
            return Err(self.invalid_state("accept HELLO_ACK"));
        }
        let ack = HelloAck::decode(&frame.payload)?;
        if ack.status != HELLO_STATUS_OK {
            self.fail();
            output.push_event(ClientEvent::HandshakeFailed { status: ack.status });
            return Ok(());
        }
        if ack.max_payload > self.config.offered_max_payload {
            return Err(SessionError::LimitExceeded {
                field: "server max_payload",
                value: u64::from(ack.max_payload),
                max: u64::from(self.config.offered_max_payload),
            });
        }
        if ack.max_payload < MIN_NEGOTIATED_PAYLOAD {
            return Err(SessionError::Protocol(crate::error::invalid(
                "max_payload",
                "below MIN_NEGOTIATED_PAYLOAD",
            )));
        }
        self.negotiated_max_payload = ack.max_payload;
        self.server_name = ack.device_name;
        self.server_features = ack.server_features;
        self.server_nonce = ack.server_nonce;

        if let Some(auth_method) = self.auth.as_ref().map(ClientAuth::method) {
            if ack.server_features & auth_feature(auth_method) == 0 {
                self.fail_auth(
                    error_payload(
                        codes::UNAUTHENTICATED,
                        0,
                        0,
                        "server did not advertise the configured AUTH method",
                    ),
                    output,
                );
                return Ok(());
            }
            self.auth_deadline = Some(add_ms(now_ms, self.config.timeouts.auth_ms));
            self.state = SessionState::AuthPending;
            return Ok(());
        }
        if ack.server_features & AUTH_FEATURE_MASK != 0 {
            self.fail_auth(
                error_payload(codes::UNAUTHENTICATED, 0, 0, "server requires HDP AUTH"),
                output,
            );
            return Ok(());
        }
        self.send_session_open(now_ms, output)
    }

    fn advertised_features(&self) -> u32 {
        self.config.features
            | self
                .auth
                .as_ref()
                .map_or(0, |auth| auth_feature(auth.method()))
    }

    fn handle_auth_challenge(
        &mut self,
        frame: Frame,
        now_ms: u64,
        output: &mut ClientOutput,
    ) -> Result<(), SessionError> {
        if frame.header.session_id != 0 {
            return Err(SessionError::UnexpectedSessionId {
                expected: 0,
                actual: frame.header.session_id,
            });
        }
        if !matches!(
            self.state,
            SessionState::AuthPending | SessionState::OpenSent
        ) {
            return Err(self.invalid_state("accept AUTH_CHALLENGE"));
        }
        let hello_request_id = self
            .hello_request_id
            .ok_or_else(|| self.invalid_state("accept AUTH_CHALLENGE"))?;
        if frame.header.request_id != hello_request_id {
            return Err(SessionError::UnexpectedRequestId {
                expected: hello_request_id,
                actual: frame.header.request_id,
            });
        }
        let challenge = AuthChallenge::decode(&frame.payload)?;
        let Some(auth) = self.auth.as_ref() else {
            self.fail_auth(
                error_payload(codes::UNAUTHENTICATED, 0, 0, "server requires HDP AUTH"),
                output,
            );
            return Ok(());
        };
        let auth_method = auth.method();
        if challenge.method != auth_method {
            self.fail_auth(
                error_payload(
                    codes::UNAUTHENTICATED,
                    0,
                    0,
                    "server selected a different AUTH method",
                ),
                output,
            );
            return Ok(());
        }
        if self.state == SessionState::OpenSent {
            if self.auth_challenge != Some(challenge.challenge) {
                return Err(SessionError::PayloadMismatch(
                    "AUTH_CHALLENGE changed after AUTH_RESPONSE",
                ));
            }
            let auth_frame = self.build_auth_response_frame(Flags::REQUEST | Flags::RETRANSMIT)?;
            let open_frame = self.build_session_open_frame(Flags::REQUEST | Flags::RETRANSMIT)?;
            output.push_frame(auth_frame);
            output.push_frame(open_frame);
            return Ok(());
        }
        self.auth_challenge = Some(challenge.challenge);
        self.auth_deadline = None;
        if self.auth_request_id.is_none() {
            self.auth_request_id = Some(self.allocate_request_id()?);
        }
        let auth_frame = self.build_auth_response_frame(Flags::REQUEST)?;
        output.push_frame(auth_frame);
        self.send_session_open(now_ms, output)
    }

    fn build_auth_response_frame(&mut self, flags: Flags) -> Result<Frame, SessionError> {
        let auth = self
            .auth
            .as_ref()
            .ok_or(SessionError::AuthenticationRequired)?;
        let challenge = self
            .auth_challenge
            .ok_or(SessionError::AuthenticationFailed("missing AUTH challenge"))?;
        let hello_request_id = self
            .hello_request_id
            .ok_or(SessionError::AuthenticationFailed(
                "missing HELLO request ID",
            ))?;
        let auth_request_id = self
            .auth_request_id
            .ok_or(SessionError::AuthenticationFailed(
                "missing AUTH request ID",
            ))?;
        let transcript = auth_transcript(&AuthTranscript {
            method: auth.method(),
            hello_request_id,
            auth_request_id,
            client_nonce: self.client_nonce,
            server_nonce: self.server_nonce,
            negotiated_max_payload: self.negotiated_max_payload,
            client_features: self.advertised_features(),
            server_features: self.server_features,
            client_device_name: &self.config.device_name,
            server_name: &self.server_name,
        })?;
        let proof = compute_proof(client_auth_key(auth), &transcript, &challenge)?;
        let payload = AuthResponse {
            method: auth.method(),
            proof,
        }
        .encode()?;
        self.make_frame_with_session(
            MessageType::AuthResponse,
            flags,
            auth_request_id,
            0,
            payload,
        )
    }

    fn send_session_open(
        &mut self,
        now_ms: u64,
        output: &mut ClientOutput,
    ) -> Result<(), SessionError> {
        let payload = SessionOpen {
            flags: self.config.requested_flags,
            client_id: self.config.client_id,
            client_name: self.config.client_name.clone(),
        }
        .encode()?;
        let request_id = self.allocate_request_id()?;
        let frame = self.make_frame(
            MessageType::SessionOpen,
            Flags::REQUEST,
            request_id,
            payload.clone(),
        )?;
        self.handshake = Some(HandshakeAttempt {
            request_type: MessageType::SessionOpen,
            expected_response: MessageType::SessionOpenAck,
            request_id,
            payload,
            timeout_at: add_ms(now_ms, self.config.timeouts.handshake_ms),
            next_retry_at: add_ms(
                now_ms,
                retry_delay_ms(request_id, 1, self.config.timeouts.retry_base_ms),
            ),
            attempts: 0,
        });
        self.open_request_id = Some(request_id);
        self.state = SessionState::OpenSent;
        output.push_frame(frame);
        Ok(())
    }

    fn build_session_open_frame(&mut self, flags: Flags) -> Result<Frame, SessionError> {
        let request_id = self
            .open_request_id
            .ok_or_else(|| self.invalid_state("retransmit SESSION_OPEN"))?;
        let payload = match &self.handshake {
            Some(attempt) if attempt.request_type == MessageType::SessionOpen => {
                attempt.payload.clone()
            }
            _ => SessionOpen {
                flags: self.config.requested_flags,
                client_id: self.config.client_id,
                client_name: self.config.client_name.clone(),
            }
            .encode()?,
        };
        self.make_frame(MessageType::SessionOpen, flags, request_id, payload)
    }

    fn handle_handshake_error(
        &mut self,
        frame: Frame,
        output: &mut ClientOutput,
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
        let error = ErrorPayload::decode(&frame.payload)?;
        let event = match self.state {
            SessionState::HelloSent | SessionState::AuthPending => {
                let expected = self
                    .hello_request_id
                    .ok_or_else(|| self.invalid_state("accept a handshake error"))?;
                if request_id != expected {
                    return Err(SessionError::UnexpectedRequestId {
                        expected,
                        actual: request_id,
                    });
                }
                ClientEvent::HandshakeRejected { error }
            }
            SessionState::OpenSent => {
                if self.auth_request_id == Some(request_id) {
                    ClientEvent::AuthFailed { error }
                } else if self.open_request_id == Some(request_id) {
                    ClientEvent::OpenRejected { status: error.code }
                } else {
                    let expected = self
                        .open_request_id
                        .or(self.auth_request_id)
                        .or(self.hello_request_id)
                        .unwrap_or(0);
                    return Err(SessionError::UnexpectedRequestId {
                        expected,
                        actual: request_id,
                    });
                }
            }
            _ => return Err(self.invalid_state("accept a handshake error")),
        };
        self.fail();
        output.push_event(event);
        Ok(())
    }

    fn fail_auth(&mut self, error: ErrorPayload, output: &mut ClientOutput) {
        self.fail();
        output.push_event(ClientEvent::AuthFailed { error });
    }

    fn handle_session_open_ack(
        &mut self,
        frame: Frame,
        now_ms: u64,
        output: &mut ClientOutput,
    ) -> Result<(), SessionError> {
        if frame.header.session_id != 0 {
            return Err(SessionError::UnexpectedSessionId {
                expected: 0,
                actual: frame.header.session_id,
            });
        }
        if self.state != SessionState::OpenSent {
            if self.open_request_id == Some(frame.header.request_id) {
                return Ok(());
            }
            return Err(self.invalid_state("accept SESSION_OPEN_ACK"));
        }
        let attempt = self
            .handshake
            .take()
            .ok_or_else(|| self.invalid_state("accept SESSION_OPEN_ACK"))?;
        if frame.header.request_id != attempt.request_id {
            return Err(SessionError::UnexpectedRequestId {
                expected: attempt.request_id,
                actual: frame.header.request_id,
            });
        }
        let ack = SessionOpenAck::decode(&frame.payload)?;
        if ack.status != 0 {
            self.fail();
            output.push_event(ClientEvent::OpenRejected { status: ack.status });
            return Ok(());
        }
        if ack.max_payload > self.negotiated_max_payload {
            return Err(SessionError::LimitExceeded {
                field: "ack max_payload",
                value: u64::from(ack.max_payload),
                max: u64::from(self.negotiated_max_payload),
            });
        }
        let limits = SessionLimits {
            max_payload: ack.max_payload,
            max_inflight: ack.max_inflight,
            max_request_blocks: ack.max_request_blocks,
            block_size: ack.block_size,
            session_flags: ack.session_flags,
        };
        limits.validate()?;
        self.validate_ack_flags(ack.session_flags)?;
        self.session_id = ack.assigned_session_id;
        self.limits = Some(limits);
        self.state = SessionState::Active;
        self.negotiated_max_payload = ack.max_payload;
        self.auth_challenge = None;
        self.auth_deadline = None;
        self.next_heartbeat_at = self.heartbeat_due(now_ms);
        output.push_event(ClientEvent::Opened {
            session_id: self.session_id,
            limits,
            server_name: self.server_name.clone(),
            server_features: self.server_features,
            server_nonce: self.server_nonce,
        });
        Ok(())
    }

    fn validate_ack_flags(&self, granted: u32) -> Result<(), SessionError> {
        let requested = self.config.requested_flags;
        if requested & SESSION_FLAG_READ_ONLY != 0 && granted & SESSION_FLAG_READ_ONLY == 0 {
            return Err(SessionError::PayloadMismatch(
                "server dropped requested read-only flag",
            ));
        }
        let extra = granted & !requested;
        if extra & !SESSION_FLAG_READ_ONLY != 0 {
            return Err(SessionError::PayloadMismatch(
                "server granted flags that were not requested",
            ));
        }
        Ok(())
    }

    /// Sends DEVICE_INFO.
    pub fn query_device_info(&mut self, now_ms: u64) -> Result<ClientRequest, SessionError> {
        self.begin_request(
            MessageType::DeviceInfo,
            Vec::new(),
            RequestParams::None,
            now_ms,
        )
    }

    /// Sends GET_CAPACITY.
    pub fn query_capacity(&mut self, now_ms: u64) -> Result<ClientRequest, SessionError> {
        self.begin_request(
            MessageType::GetCapacity,
            Vec::new(),
            RequestParams::None,
            now_ms,
        )
    }

    /// Sends RECOVERY_QUERY.
    pub fn query_recovery(&mut self, now_ms: u64) -> Result<ClientRequest, SessionError> {
        self.begin_request(
            MessageType::RecoveryQuery,
            Vec::new(),
            RequestParams::None,
            now_ms,
        )
    }

    /// Sends BLOCK_READ.
    pub fn begin_read(
        &mut self,
        lba: u64,
        block_count: u32,
        flags: u32,
        now_ms: u64,
    ) -> Result<ClientRequest, SessionError> {
        self.require_active("read")?;
        let limits = self.limits.ok_or_else(|| self.invalid_state("read"))?;
        let response_overhead = 28u32;
        let blocks_by_payload =
            limits.max_payload.saturating_sub(response_overhead) / limits.block_size;
        let max_blocks = limits.max_request_blocks.min(blocks_by_payload);
        if block_count == 0 || block_count > max_blocks {
            return Err(SessionError::LimitExceeded {
                field: "block_count",
                value: u64::from(block_count),
                max: u64::from(max_blocks),
            });
        }
        if let Some(total) = self.capacity_blocks {
            let end = lba.saturating_add(u64::from(block_count));
            if end > total {
                return Err(SessionError::LimitExceeded {
                    field: "lba range",
                    value: end,
                    max: total,
                });
            }
        }
        let payload = BlockRead {
            lba,
            block_count,
            flags,
        }
        .encode()?;
        self.begin_request(
            MessageType::BlockRead,
            payload,
            RequestParams::BlockRead { lba, block_count },
            now_ms,
        )
    }

    /// Sends BLOCK_WRITE.
    pub fn begin_write(
        &mut self,
        lba: u64,
        block_count: u32,
        flags: u32,
        data: Vec<u8>,
        now_ms: u64,
    ) -> Result<ClientRequest, SessionError> {
        self.require_active("write")?;
        let limits = self.limits.ok_or_else(|| self.invalid_state("write"))?;
        if limits.session_flags & SESSION_FLAG_READ_ONLY != 0 {
            return Err(SessionError::ReadOnly);
        }
        if block_count == 0 || block_count > limits.max_request_blocks {
            return Err(SessionError::LimitExceeded {
                field: "block_count",
                value: u64::from(block_count),
                max: u64::from(limits.max_request_blocks),
            });
        }
        let expected = limits
            .byte_len(block_count)
            .ok_or(SessionError::LimitExceeded {
                field: "write data length",
                value: u64::from(block_count),
                max: u64::from(limits.max_request_blocks),
            })?;
        if data.len() != expected {
            return Err(SessionError::PayloadMismatch(
                "write data length must equal block_count * block_size",
            ));
        }
        if let Some(total) = self.capacity_blocks {
            let end = lba.saturating_add(u64::from(block_count));
            if end > total {
                return Err(SessionError::LimitExceeded {
                    field: "lba range",
                    value: end,
                    max: total,
                });
            }
        }
        let payload = BlockWrite {
            lba,
            block_count,
            flags,
            data,
        }
        .encode()?;
        self.begin_request(
            MessageType::BlockWrite,
            payload,
            RequestParams::BlockWrite { lba, block_count },
            now_ms,
        )
    }

    /// Sends BLOCK_DEALLOCATE.
    pub fn begin_deallocate(
        &mut self,
        lba: u64,
        block_count: u64,
        now_ms: u64,
    ) -> Result<ClientRequest, SessionError> {
        self.require_active("deallocate")?;
        let limits = self
            .limits
            .ok_or_else(|| self.invalid_state("deallocate"))?;
        if limits.session_flags & SESSION_FLAG_READ_ONLY != 0 {
            return Err(SessionError::ReadOnly);
        }
        if limits.session_flags & SESSION_FLAG_ALLOW_TRIM == 0 {
            return Err(SessionError::TrimNotAllowed);
        }
        if let Some(total) = self.capacity_blocks {
            let end = lba.saturating_add(block_count);
            if end > total {
                return Err(SessionError::LimitExceeded {
                    field: "lba range",
                    value: end,
                    max: total,
                });
            }
        }
        let payload = BlockDeallocate { lba, block_count }.encode()?;
        self.begin_request(
            MessageType::BlockDeallocate,
            payload,
            RequestParams::BlockDeallocate { lba, block_count },
            now_ms,
        )
    }

    /// Sends FLUSH.
    pub fn begin_flush(
        &mut self,
        transaction_id: u64,
        now_ms: u64,
    ) -> Result<ClientRequest, SessionError> {
        self.require_active("flush")?;
        let payload = Flush { transaction_id }.encode()?;
        self.begin_request(
            MessageType::Flush,
            payload,
            RequestParams::Flush { transaction_id },
            now_ms,
        )
    }

    /// Sends CANCEL for another in-flight request.
    pub fn begin_cancel(
        &mut self,
        target_request_id: u64,
        reason: u32,
        now_ms: u64,
    ) -> Result<ClientRequest, SessionError> {
        self.require_active("cancel")?;
        let payload = crate::payload::Cancel {
            target_request_id,
            reason,
        }
        .encode()?;
        self.begin_request(
            MessageType::Cancel,
            payload,
            RequestParams::Cancel { target_request_id },
            now_ms,
        )
    }

    /// Sends SESSION_CLOSE. No non-heartbeat requests may still be pending.
    pub fn begin_close(&mut self, reason: u32, now_ms: u64) -> Result<ClientRequest, SessionError> {
        self.require_active("close")?;
        let outstanding = self
            .pending
            .values()
            .filter(|pending| pending.request_type != MessageType::Heartbeat)
            .count();
        if outstanding > 0 {
            return Err(SessionError::OutstandingRequests { count: outstanding });
        }
        if let Some(id) = self.heartbeat_request_id.take() {
            self.pending.remove(&id);
            self.remember_completed(id, None, true, now_ms);
        }
        self.next_heartbeat_at = None;
        let payload = SessionClose { reason }.encode()?;
        let request = self.begin_request(
            MessageType::SessionClose,
            payload,
            RequestParams::None,
            now_ms,
        )?;
        self.state = SessionState::CloseSent;
        Ok(request)
    }

    /// Sends SESSION_RESET after a transport loss, once the transport is back.
    pub fn begin_reset(
        &mut self,
        last_committed_sequence: u64,
        now_ms: u64,
    ) -> Result<ClientRequest, SessionError> {
        if self.state != SessionState::Suspended {
            return Err(self.invalid_state("reset the session"));
        }
        if self.session_id == 0 {
            return Err(self.invalid_state("reset a session that was never opened"));
        }
        if !self.pending.is_empty() {
            return Err(SessionError::OutstandingRequests {
                count: self.pending.len(),
            });
        }
        let payload = SessionReset {
            last_committed_sequence,
        }
        .encode()?;
        if payload.len() > self.negotiated_max_payload as usize {
            return Err(SessionError::LimitExceeded {
                field: "payload",
                value: payload.len() as u64,
                max: u64::from(self.negotiated_max_payload),
            });
        }
        let request_id = self.allocate_request_id()?;
        let frame = self.make_frame(
            MessageType::SessionReset,
            Flags::REQUEST,
            request_id,
            payload.clone(),
        )?;
        self.pending.insert(
            request_id,
            PendingRequest {
                request_type: MessageType::SessionReset,
                expected_response: MessageType::SessionResetAck,
                payload,
                params: RequestParams::Reset {
                    client_sequence: last_committed_sequence,
                },
                timeout_at: add_ms(now_ms, self.config.timeouts.handshake_ms),
                next_retry_at: add_ms(
                    now_ms,
                    retry_delay_ms(request_id, 1, self.config.timeouts.retry_base_ms),
                ),
                attempts: 0,
                retryable: true,
            },
        );
        self.state = SessionState::ResetSent;
        Ok(ClientRequest { request_id, frame })
    }

    /// Sends DISCONNECT and terminates the session. No acknowledgment is expected.
    pub fn disconnect(&mut self, reason: u32, now_ms: u64) -> Result<ClientOutput, SessionError> {
        if self.state.is_terminal() {
            return Err(self.invalid_state("disconnect"));
        }
        let payload = Disconnect { reason }.encode()?;
        let request_id = self.allocate_request_id()?;
        let session_id = self.session_id;
        let frame = self.make_frame_with_session(
            MessageType::Disconnect,
            Flags::REQUEST,
            request_id,
            session_id,
            payload,
        )?;
        self.abandon_all_pending(now_ms);
        self.handshake = None;
        self.heartbeat_request_id = None;
        self.next_heartbeat_at = None;
        self.fragments.clear();
        self.state = SessionState::Closed;
        let mut output = ClientOutput::default();
        output.push_frame(frame);
        Ok(output)
    }

    /// Reports transport loss. Active sessions become recoverable; incomplete
    /// handshakes fail.
    pub fn on_transport_lost(&mut self, now_ms: u64) -> Result<ClientOutput, SessionError> {
        let mut output = ClientOutput::default();
        self.fragments.clear();
        let recoverable = matches!(self.state, SessionState::Active | SessionState::ResetSent);
        if recoverable {
            self.abandon_pending_events(&mut output, now_ms);
            self.next_heartbeat_at = None;
            self.state = SessionState::Suspended;
            output.push_event(ClientEvent::Suspended {
                reason: SuspendReason::TransportLost,
            });
            return Ok(output);
        }
        match self.state {
            SessionState::HelloSent | SessionState::AuthPending | SessionState::OpenSent => {
                self.fail();
                output.push_event(ClientEvent::TransportLost { recoverable: false });
            }
            SessionState::CloseSent => {
                self.abandon_pending_events(&mut output, now_ms);
                self.state = SessionState::Closed;
                output.push_event(ClientEvent::TransportLost { recoverable: false });
            }
            SessionState::New
            | SessionState::Closed
            | SessionState::Failed
            | SessionState::HelloReceived
            | SessionState::AuthSent
            | SessionState::Active
            | SessionState::Suspended
            | SessionState::ResetSent => {}
        }
        Ok(output)
    }

    /// Processes timers: handshake retries, request retransmission, timeouts, and
    /// heartbeats. Call regularly while the transport is alive.
    pub fn poll(&mut self, now_ms: u64) -> Result<ClientOutput, SessionError> {
        let mut output = ClientOutput::default();
        if self.state.is_terminal() {
            return Ok(output);
        }
        for request_id in self.fragments.take_expired(now_ms) {
            output.push_event(ClientEvent::FragmentTimedOut { request_id });
        }

        if self.state == SessionState::AuthPending
            && self
                .auth_deadline
                .is_some_and(|deadline| now_ms >= deadline)
        {
            self.fail();
            output.push_event(ClientEvent::AuthTimedOut);
            return Ok(output);
        }

        if matches!(self.state, SessionState::HelloSent | SessionState::OpenSent) {
            self.poll_handshake(now_ms, &mut output)?;
        }

        if matches!(
            self.state,
            SessionState::Active | SessionState::ResetSent | SessionState::CloseSent
        ) {
            self.poll_heartbeat(now_ms, &mut output)?;
            if self.state != SessionState::Active
                && self.state != SessionState::ResetSent
                && self.state != SessionState::CloseSent
            {
                return Ok(output);
            }
            self.poll_pending(now_ms, &mut output)?;
        }

        if self.state == SessionState::Active {
            self.maybe_send_heartbeat(now_ms, &mut output)?;
        }
        Ok(output)
    }

    fn poll_handshake(
        &mut self,
        now_ms: u64,
        output: &mut ClientOutput,
    ) -> Result<(), SessionError> {
        let Some(attempt) = self.handshake.as_mut() else {
            return Ok(());
        };
        if now_ms >= attempt.timeout_at {
            let request_type = attempt.request_type;
            let request_id = attempt.request_id;
            self.fail();
            if request_type == MessageType::Hello || request_type == MessageType::SessionOpen {
                output.push_event(ClientEvent::HandshakeTimedOut);
            }
            output.push_event(ClientEvent::TimedOut { request_id });
            return Ok(());
        }
        if attempt.attempts >= self.config.timeouts.max_retries || now_ms < attempt.next_retry_at {
            return Ok(());
        }
        let request_type = attempt.request_type;
        let request_id = attempt.request_id;
        let payload = attempt.payload.clone();
        let sequence = self.next_sequence;
        self.next_sequence = sequence
            .checked_add(1)
            .ok_or(SessionError::SequenceOverflow)?;
        let frame = Frame::new(
            request_type,
            Flags::REQUEST | Flags::RETRANSMIT,
            request_id,
            0,
            sequence,
            payload,
        )?;
        attempt.attempts += 1;
        let delay = retry_delay_ms(
            request_id,
            attempt.attempts,
            self.config.timeouts.retry_base_ms,
        );
        attempt.next_retry_at = add_ms(now_ms, delay);
        output.push_event(ClientEvent::Retrying {
            request_id,
            attempt: attempt.attempts,
            delay_ms: delay,
        });
        output.push_frame(frame);
        Ok(())
    }

    fn poll_heartbeat(
        &mut self,
        now_ms: u64,
        output: &mut ClientOutput,
    ) -> Result<(), SessionError> {
        if self.state != SessionState::Active {
            return Ok(());
        }
        let Some(id) = self.heartbeat_request_id else {
            return Ok(());
        };
        let Some(pending) = self.pending.get(&id) else {
            self.heartbeat_request_id = None;
            return Ok(());
        };
        if now_ms < pending.timeout_at {
            return Ok(());
        }
        self.pending.remove(&id);
        self.heartbeat_request_id = None;
        self.next_heartbeat_at = None;
        self.abandon_pending_events(output, now_ms);
        self.state = SessionState::Suspended;
        output.push_event(ClientEvent::Suspended {
            reason: SuspendReason::HeartbeatTimeout,
        });
        Ok(())
    }

    fn poll_pending(&mut self, now_ms: u64, output: &mut ClientOutput) -> Result<(), SessionError> {
        let ids: Vec<u64> = self.pending.keys().copied().collect();
        for id in ids {
            if self.heartbeat_request_id == Some(id) {
                continue;
            }
            let Some(pending) = self.pending.get(&id) else {
                continue;
            };
            if now_ms >= pending.timeout_at {
                let request_type = pending.request_type;
                self.pending.remove(&id);
                self.remember_completed(id, None, true, now_ms);
                output.push_event(ClientEvent::TimedOut { request_id: id });
                match request_type {
                    MessageType::SessionClose => {
                        self.next_heartbeat_at = None;
                        self.state = SessionState::Closed;
                    }
                    MessageType::SessionReset => {
                        self.state = SessionState::Suspended;
                    }
                    _ => {}
                }
                continue;
            }
            if pending.attempts >= self.config.timeouts.max_retries
                || !pending.retryable
                || now_ms < pending.next_retry_at
            {
                continue;
            }
            let request_type = pending.request_type;
            let payload = pending.payload.clone();
            let sequence = self.next_sequence;
            self.next_sequence = sequence
                .checked_add(1)
                .ok_or(SessionError::SequenceOverflow)?;
            let frame = Frame::new(
                request_type,
                Flags::REQUEST | Flags::RETRANSMIT,
                id,
                self.session_id,
                sequence,
                payload,
            )?;
            let delay = {
                let pending = self
                    .pending
                    .get_mut(&id)
                    .ok_or(SessionError::UnknownRequest { request_id: id })?;
                pending.attempts = pending.attempts.saturating_add(1);
                let delay =
                    retry_delay_ms(id, pending.attempts, self.config.timeouts.retry_base_ms);
                pending.next_retry_at = add_ms(now_ms, delay);
                delay
            };
            output.push_event(ClientEvent::Retrying {
                request_id: id,
                attempt: self.pending.get(&id).map_or(0, |pending| pending.attempts),
                delay_ms: delay,
            });
            output.push_frame(frame);
        }
        Ok(())
    }

    fn maybe_send_heartbeat(
        &mut self,
        now_ms: u64,
        output: &mut ClientOutput,
    ) -> Result<(), SessionError> {
        if self.config.timeouts.heartbeat_interval_ms == 0 || self.heartbeat_request_id.is_some() {
            return Ok(());
        }
        let Some(due) = self.next_heartbeat_at else {
            return Ok(());
        };
        if now_ms < due {
            return Ok(());
        }
        let payload = Heartbeat {
            monotonic_ms: now_ms,
            queue_depth: u32::try_from(self.pending.len()).unwrap_or(u32::MAX),
        }
        .encode()?;
        let request = match self.begin_request(
            MessageType::Heartbeat,
            payload,
            RequestParams::Heartbeat {
                monotonic_ms: now_ms,
            },
            now_ms,
        ) {
            Ok(request) => request,
            Err(SessionError::Backpressure) => {
                self.next_heartbeat_at = self.heartbeat_due(now_ms);
                return Ok(());
            }
            Err(error) => return Err(error),
        };
        if let Some(pending) = self.pending.get_mut(&request.request_id) {
            pending.timeout_at = add_ms(now_ms, self.config.timeouts.heartbeat_timeout_ms);
            pending.next_retry_at = u64::MAX;
            pending.retryable = false;
        }
        self.heartbeat_request_id = Some(request.request_id);
        self.next_heartbeat_at = self.heartbeat_due(now_ms);
        output.push_frame(request.frame);
        Ok(())
    }

    fn begin_request(
        &mut self,
        request_type: MessageType,
        payload: Vec<u8>,
        params: RequestParams,
        now_ms: u64,
    ) -> Result<ClientRequest, SessionError> {
        self.require_active("send a request")?;
        let limits = self
            .limits
            .ok_or_else(|| self.invalid_state("send a request"))?;
        if payload.len() > limits.max_payload as usize {
            return Err(SessionError::LimitExceeded {
                field: "payload",
                value: payload.len() as u64,
                max: u64::from(limits.max_payload),
            });
        }
        if payload.len() > self.negotiated_max_payload as usize {
            return Err(SessionError::LimitExceeded {
                field: "payload",
                value: payload.len() as u64,
                max: u64::from(self.negotiated_max_payload),
            });
        }
        if self.pending.len() >= limits.max_inflight as usize {
            return Err(SessionError::Backpressure);
        }
        if request_type == MessageType::Heartbeat && self.heartbeat_request_id.is_some() {
            return Err(SessionError::Backpressure);
        }
        let expected_response =
            expected_response(request_type).ok_or(SessionError::UnexpectedMessage {
                expected: MessageType::Heartbeat,
                actual: request_type,
            })?;
        let request_id = self.allocate_request_id()?;
        let frame = self.make_frame(request_type, Flags::REQUEST, request_id, payload.clone())?;
        let timeout_at = add_ms(now_ms, request_timeout(request_type, &self.config.timeouts));
        self.pending.insert(
            request_id,
            PendingRequest {
                request_type,
                expected_response,
                payload,
                params,
                timeout_at,
                next_retry_at: add_ms(
                    now_ms,
                    retry_delay_ms(request_id, 1, self.config.timeouts.retry_base_ms),
                ),
                attempts: 0,
                retryable: true,
            },
        );
        Ok(ClientRequest { request_id, frame })
    }

    fn handle_response(
        &mut self,
        frame: Frame,
        now_ms: u64,
        output: &mut ClientOutput,
    ) -> Result<(), SessionError> {
        self.require_established_session_id(&frame)?;
        let request_id = frame.header.request_id;
        if request_id == 0 {
            return Err(SessionError::ZeroRequestId);
        }
        if !self.pending.contains_key(&request_id) {
            self.prune_completed(now_ms);
            if let Some(completed) = self.completed.get(&request_id) {
                if completed.fingerprint.is_none() {
                    output.push_event(ClientEvent::LateResponse { request_id });
                    return Ok(());
                }
                let fingerprint = payload_fingerprint(frame.header.message_type, &frame.payload);
                if completed.fingerprint == Some(fingerprint) {
                    output.push_event(ClientEvent::DuplicateResponse { request_id });
                    return Ok(());
                }
                return Err(SessionError::RequestIdConflict { request_id });
            }
            return Err(SessionError::UnexpectedMessage {
                expected: MessageType::Error,
                actual: frame.header.message_type,
            });
        }
        let expected = {
            let pending = self
                .pending
                .get(&request_id)
                .ok_or(SessionError::UnknownRequest { request_id })?;
            pending.expected_response
        };
        if frame.header.message_type == MessageType::Error {
            return self.handle_error_response(request_id, frame, now_ms, output);
        }
        if frame.header.message_type != expected {
            return Err(SessionError::ResponseTypeMismatch {
                request_id,
                expected,
                actual: frame.header.message_type,
            });
        }

        let fingerprint = payload_fingerprint(frame.header.message_type, &frame.payload);
        let pending = self
            .pending
            .remove(&request_id)
            .ok_or(SessionError::UnknownRequest { request_id })?;
        self.remember_completed(request_id, Some(fingerprint), false, now_ms);
        if self.heartbeat_request_id == Some(request_id) {
            self.heartbeat_request_id = None;
            self.next_heartbeat_at = self.heartbeat_due(now_ms);
        }
        let response = decode_response(expected, &frame.payload)?;
        self.validate_response(&pending.params, &response)?;

        match &response {
            ResponsePayload::Heartbeat(ack) => {
                output.push_event(ClientEvent::HeartbeatAck {
                    request_id,
                    ack: ack.clone(),
                });
            }
            ResponsePayload::SessionClose(ack) => {
                self.state = SessionState::Closed;
                output.push_event(ClientEvent::Closed { status: ack.status });
            }
            ResponsePayload::SessionReset(ack) => {
                self.handle_reset_ack(&pending.params, ack, now_ms, output)?;
            }
            ResponsePayload::Cancel(ack) => {
                output.push_event(ClientEvent::Response {
                    request_id,
                    response: response.clone(),
                });
                self.handle_cancel_ack(&pending.params, ack, now_ms, output)?;
            }
            ResponsePayload::Flush(ack) => {
                if ack.status == 0 {
                    self.last_committed_sequence =
                        self.last_committed_sequence.max(ack.committed_sequence);
                }
                output.push_event(ClientEvent::Response {
                    request_id,
                    response,
                });
            }
            ResponsePayload::DeviceInfo(info) => {
                self.capacity_blocks = Some(info.total_blocks);
                output.push_event(ClientEvent::Response {
                    request_id,
                    response,
                });
            }
            ResponsePayload::Capacity(capacity) => {
                self.capacity_blocks = Some(capacity.total_blocks);
                output.push_event(ClientEvent::Response {
                    request_id,
                    response,
                });
            }
            _ => {
                output.push_event(ClientEvent::Response {
                    request_id,
                    response,
                });
            }
        }
        Ok(())
    }

    fn handle_error_response(
        &mut self,
        request_id: u64,
        frame: Frame,
        now_ms: u64,
        output: &mut ClientOutput,
    ) -> Result<(), SessionError> {
        let error = ErrorPayload::decode(&frame.payload)?;
        let heartbeat = self.heartbeat_request_id == Some(request_id);
        let should_retry = !heartbeat
            && crate::payload::is_transient_error(error.code)
            && self.pending.get(&request_id).is_some_and(|pending| {
                pending.attempts < self.config.timeouts.max_retries
                    && pending.retryable
                    && now_ms < pending.timeout_at
            });
        if should_retry {
            let delay = {
                let pending = self
                    .pending
                    .get_mut(&request_id)
                    .ok_or(SessionError::UnknownRequest { request_id })?;
                pending.attempts = pending.attempts.saturating_add(1);
                let delay = u64::from(error.retry_after_ms).max(retry_delay_ms(
                    request_id,
                    pending.attempts,
                    self.config.timeouts.retry_base_ms,
                ));
                pending.next_retry_at = add_ms(now_ms, delay);
                delay
            };
            output.push_event(ClientEvent::Retrying {
                request_id,
                attempt: self
                    .pending
                    .get(&request_id)
                    .map_or(0, |pending| pending.attempts),
                delay_ms: delay,
            });
            return Ok(());
        }
        let request_type = self
            .pending
            .get(&request_id)
            .map(|pending| pending.request_type);
        self.pending.remove(&request_id);
        if heartbeat {
            self.heartbeat_request_id = None;
            self.next_heartbeat_at = self.heartbeat_due(now_ms);
        }
        let fingerprint = payload_fingerprint(MessageType::Error, &frame.payload);
        self.remember_completed(request_id, Some(fingerprint), false, now_ms);
        output.push_event(ClientEvent::ErrorResponse { request_id, error });
        if request_type == Some(MessageType::SessionClose) {
            self.state = SessionState::Active;
            self.next_heartbeat_at = self.heartbeat_due(now_ms);
        }
        if request_type == Some(MessageType::SessionReset) {
            self.state = SessionState::Suspended;
        }
        Ok(())
    }

    fn handle_reset_ack(
        &mut self,
        params: &RequestParams,
        ack: &SessionResetAck,
        now_ms: u64,
        output: &mut ClientOutput,
    ) -> Result<(), SessionError> {
        let RequestParams::Reset { client_sequence } = params else {
            return Err(SessionError::PayloadMismatch(
                "reset request metadata missing",
            ));
        };
        if ack.status != 0 {
            self.fail();
            output.push_event(ClientEvent::ResetRejected { status: ack.status });
            return Ok(());
        }
        if ack.last_committed_sequence < *client_sequence {
            self.state = SessionState::Failed;
            return Err(SessionError::ResetNotReconcilable {
                client: *client_sequence,
                server: ack.last_committed_sequence,
            });
        }
        self.last_committed_sequence = ack.last_committed_sequence;
        self.next_sequence = 1;
        self.expected_sequence = 1;
        self.fragments.clear();
        self.state = SessionState::Active;
        self.next_heartbeat_at = self.heartbeat_due(now_ms);
        output.push_event(ClientEvent::ResetComplete {
            last_committed_sequence: ack.last_committed_sequence,
        });
        Ok(())
    }

    fn handle_cancel_ack(
        &mut self,
        params: &RequestParams,
        ack: &CancelAck,
        now_ms: u64,
        output: &mut ClientOutput,
    ) -> Result<(), SessionError> {
        let RequestParams::Cancel { target_request_id } = params else {
            return Err(SessionError::PayloadMismatch(
                "cancel request metadata missing",
            ));
        };
        if ack.target_request_id != *target_request_id {
            return Err(SessionError::PayloadMismatch(
                "CANCEL_ACK target does not match request",
            ));
        }
        if (ack.status == crate::payload::STATUS_OK || ack.status == codes::CANCELLED)
            && self.pending.remove(target_request_id).is_some()
        {
            if self.heartbeat_request_id == Some(*target_request_id) {
                self.heartbeat_request_id = None;
            }
            self.remember_completed(*target_request_id, None, true, now_ms);
            output.push_event(ClientEvent::Cancelled {
                target_request_id: *target_request_id,
                status: ack.status,
            });
        }
        Ok(())
    }

    fn validate_response(
        &self,
        params: &RequestParams,
        response: &ResponsePayload,
    ) -> Result<(), SessionError> {
        let limits = self
            .limits
            .ok_or_else(|| self.invalid_state("validate a response"))?;
        match (params, response) {
            (RequestParams::BlockRead { lba, block_count }, ResponsePayload::BlockRead(read)) => {
                if read.lba != *lba || read.block_count != *block_count {
                    return Err(SessionError::PayloadMismatch(
                        "BLOCK_READ_RESPONSE identity does not match request",
                    ));
                }
                if read.status == 0 {
                    let expected =
                        limits
                            .byte_len(read.block_count)
                            .ok_or(SessionError::LimitExceeded {
                                field: "read data length",
                                value: u64::from(read.block_count),
                                max: u64::from(limits.max_request_blocks),
                            })?;
                    if read.data.len() != expected {
                        return Err(SessionError::PayloadMismatch(
                            "read data length must equal block_count * block_size",
                        ));
                    }
                }
            }
            (
                RequestParams::BlockWrite { lba, block_count },
                ResponsePayload::BlockWrite(write),
            ) => {
                if write.lba != *lba || write.block_count != *block_count {
                    return Err(SessionError::PayloadMismatch(
                        "BLOCK_WRITE_RESPONSE identity does not match request",
                    ));
                }
            }
            (
                RequestParams::BlockDeallocate { lba, block_count },
                ResponsePayload::BlockDeallocate(deallocate),
            ) => {
                if deallocate.lba != *lba || deallocate.block_count != *block_count {
                    return Err(SessionError::PayloadMismatch(
                        "BLOCK_DEALLOCATE_RESPONSE identity does not match request",
                    ));
                }
            }
            (RequestParams::Flush { transaction_id }, ResponsePayload::Flush(flush)) => {
                if flush.transaction_id != *transaction_id {
                    return Err(SessionError::PayloadMismatch(
                        "FLUSH_RESPONSE transaction does not match request",
                    ));
                }
            }
            (RequestParams::Heartbeat { monotonic_ms }, ResponsePayload::Heartbeat(ack)) => {
                if ack.echoed_ms != *monotonic_ms {
                    return Err(SessionError::PayloadMismatch(
                        "HEARTBEAT_ACK did not echo the request timestamp",
                    ));
                }
            }
            (RequestParams::Cancel { target_request_id }, ResponsePayload::Cancel(ack)) => {
                if ack.target_request_id != *target_request_id {
                    return Err(SessionError::PayloadMismatch(
                        "CANCEL_ACK target does not match request",
                    ));
                }
            }
            (_, ResponsePayload::DeviceInfo(info)) => {
                if info.block_size != limits.block_size {
                    return Err(SessionError::PayloadMismatch(
                        "device block size differs from negotiated block size",
                    ));
                }
                if info.max_request_blocks > limits.max_request_blocks {
                    return Err(SessionError::PayloadMismatch(
                        "device max_request_blocks exceeds negotiated limit",
                    ));
                }
            }
            (_, ResponsePayload::Capacity(capacity)) => {
                if capacity.block_size != limits.block_size {
                    return Err(SessionError::PayloadMismatch(
                        "capacity block size differs from negotiated block size",
                    ));
                }
                if capacity.max_request_blocks > limits.max_request_blocks {
                    return Err(SessionError::PayloadMismatch(
                        "capacity max_request_blocks exceeds negotiated limit",
                    ));
                }
            }
            (_, ResponsePayload::RecoveryStatus(_)) => {}
            (_, ResponsePayload::SessionReset(_) | ResponsePayload::SessionClose(_)) => {}
            (_, ResponsePayload::Error(_)) => {}
            _ => {
                return Err(SessionError::PayloadMismatch(
                    "response payload type does not match request",
                ));
            }
        }
        Ok(())
    }

    fn handle_inbound_heartbeat(
        &mut self,
        frame: Frame,
        now_ms: u64,
        output: &mut ClientOutput,
    ) -> Result<(), SessionError> {
        self.require_active_session_id(&frame)?;
        if frame.header.request_id == 0 {
            return Err(SessionError::ZeroRequestId);
        }
        let heartbeat = Heartbeat::decode(&frame.payload)?;
        let ack = HeartbeatAck {
            echoed_ms: heartbeat.monotonic_ms,
            server_queue_depth: u32::try_from(self.pending.len()).unwrap_or(u32::MAX),
            health_flags: 0,
            server_monotonic_ms: now_ms,
        };
        let payload = ack.encode()?;
        let response = self.make_frame(
            MessageType::HeartbeatAck,
            Flags::RESPONSE,
            frame.header.request_id,
            payload,
        )?;
        output.push_frame(response);
        Ok(())
    }

    fn handle_disconnect(
        &mut self,
        frame: Frame,
        now_ms: u64,
        output: &mut ClientOutput,
    ) -> Result<(), SessionError> {
        if frame.header.flags.is_response() {
            return Err(SessionError::Protocol(
                crate::error::ProtocolError::InvalidFlags(
                    "DISCONNECT must use the request direction",
                ),
            ));
        }
        if matches!(
            self.state,
            SessionState::HelloSent | SessionState::AuthPending | SessionState::OpenSent
        ) {
            if frame.header.session_id != 0 {
                return Err(SessionError::UnexpectedSessionId {
                    expected: 0,
                    actual: frame.header.session_id,
                });
            }
        } else {
            self.require_session_id(&frame)?;
        }
        let disconnect = Disconnect::decode(&frame.payload)?;
        self.abandon_all_pending(now_ms);
        self.handshake = None;
        self.heartbeat_request_id = None;
        self.next_heartbeat_at = None;
        self.fragments.clear();
        self.state = SessionState::Closed;
        output.push_event(ClientEvent::Disconnected {
            reason: disconnect.reason,
        });
        Ok(())
    }

    fn require_active(&self, action: &'static str) -> Result<(), SessionError> {
        if self.state != SessionState::Active {
            return Err(self.invalid_state(action));
        }
        if self.limits.is_none() {
            return Err(self.invalid_state(action));
        }
        Ok(())
    }

    fn require_session_id(&self, frame: &Frame) -> Result<(), SessionError> {
        if frame.header.session_id != self.session_id {
            return Err(SessionError::UnexpectedSessionId {
                expected: self.session_id,
                actual: frame.header.session_id,
            });
        }
        Ok(())
    }

    fn require_active_session_id(&self, frame: &Frame) -> Result<(), SessionError> {
        self.require_active("accept a frame")?;
        self.require_session_id(frame)
    }

    fn require_established_session_id(&self, frame: &Frame) -> Result<(), SessionError> {
        if !matches!(
            self.state,
            SessionState::Active | SessionState::ResetSent | SessionState::CloseSent
        ) {
            return Err(self.invalid_state("accept a response"));
        }
        self.require_session_id(frame)
    }

    fn expected_frame_session_id(&self) -> u64 {
        if matches!(
            self.state,
            SessionState::New
                | SessionState::HelloSent
                | SessionState::AuthPending
                | SessionState::OpenSent
        ) {
            0
        } else {
            self.session_id
        }
    }

    fn make_frame(
        &mut self,
        message_type: MessageType,
        flags: Flags,
        request_id: u64,
        payload: Vec<u8>,
    ) -> Result<Frame, SessionError> {
        let session_id = self.session_id;
        self.make_frame_with_session(message_type, flags, request_id, session_id, payload)
    }

    fn make_frame_with_session(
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

    fn allocate_request_id(&mut self) -> Result<u64, SessionError> {
        let id = self.next_request_id;
        if id == 0 {
            return Err(SessionError::ZeroRequestId);
        }
        self.next_request_id = id.checked_add(1).ok_or(SessionError::SequenceOverflow)?;
        Ok(id)
    }

    fn heartbeat_due(&self, now_ms: u64) -> Option<u64> {
        if self.config.timeouts.heartbeat_interval_ms == 0 {
            None
        } else {
            Some(add_ms(now_ms, self.config.timeouts.heartbeat_interval_ms))
        }
    }

    fn invalid_state(&self, action: &'static str) -> SessionError {
        SessionError::InvalidState {
            state: self.state,
            action,
        }
    }

    fn fail(&mut self) {
        self.state = SessionState::Failed;
        self.clear_pending();
        self.fragments.clear();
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
            self.completed.remove(&id);
        }
        while self.completed.len() > self.config.duplicate_capacity {
            let Some(id) = self.completed_order.pop_front() else {
                break;
            };
            self.completed.remove(&id);
        }
    }

    fn remember_completed(
        &mut self,
        request_id: u64,
        fingerprint: Option<[u8; 32]>,
        abandoned: bool,
        now_ms: u64,
    ) {
        self.prune_completed(now_ms);
        let entry = CompletedResponse {
            fingerprint: if abandoned { None } else { fingerprint },
            expires_at: add_ms(now_ms, self.config.duplicate_window_ms),
        };
        self.completed.insert(request_id, entry);
        if let Some(position) = self.completed_order.iter().position(|id| *id == request_id) {
            self.completed_order.remove(position);
        }
        self.completed_order.push_back(request_id);
        while self.completed.len() > self.config.duplicate_capacity {
            let Some(id) = self.completed_order.pop_front() else {
                break;
            };
            self.completed.remove(&id);
        }
    }

    fn abandon_all_pending(&mut self, now_ms: u64) {
        let ids: Vec<u64> = self.pending.keys().copied().collect();
        for id in ids {
            self.remember_completed(id, None, true, now_ms);
        }
        self.pending.clear();
        self.heartbeat_request_id = None;
    }

    fn abandon_pending_events(&mut self, output: &mut ClientOutput, now_ms: u64) {
        let ids: Vec<u64> = self.pending.keys().copied().collect();
        for id in ids {
            self.remember_completed(id, None, true, now_ms);
            output.push_event(ClientEvent::Abandoned { request_id: id });
        }
        self.pending.clear();
        self.heartbeat_request_id = None;
    }

    fn clear_pending(&mut self) {
        self.pending.clear();
        self.handshake = None;
        self.heartbeat_request_id = None;
        self.next_heartbeat_at = None;
        self.auth_challenge = None;
        self.auth_deadline = None;
        self.hello_request_id = None;
        self.auth_request_id = None;
        self.open_request_id = None;
    }
}

fn decode_response(message: MessageType, payload: &[u8]) -> Result<ResponsePayload, SessionError> {
    Ok(match message {
        MessageType::DeviceInfoResponse => {
            ResponsePayload::DeviceInfo(DeviceInfoResponse::decode(payload)?)
        }
        MessageType::Capacity => ResponsePayload::Capacity(Capacity::decode(payload)?),
        MessageType::BlockReadResponse => {
            ResponsePayload::BlockRead(BlockReadResponse::decode(payload)?)
        }
        MessageType::BlockWriteResponse => {
            ResponsePayload::BlockWrite(BlockWriteResponse::decode(payload)?)
        }
        MessageType::BlockDeallocateResponse => {
            ResponsePayload::BlockDeallocate(BlockDeallocateResponse::decode(payload)?)
        }
        MessageType::FlushResponse => ResponsePayload::Flush(FlushResponse::decode(payload)?),
        MessageType::HeartbeatAck => ResponsePayload::Heartbeat(HeartbeatAck::decode(payload)?),
        MessageType::CancelAck => ResponsePayload::Cancel(CancelAck::decode(payload)?),
        MessageType::SessionCloseAck => {
            ResponsePayload::SessionClose(SessionCloseAck::decode(payload)?)
        }
        MessageType::SessionResetAck => {
            ResponsePayload::SessionReset(SessionResetAck::decode(payload)?)
        }
        MessageType::RecoveryStatus => {
            ResponsePayload::RecoveryStatus(RecoveryStatus::decode(payload)?)
        }
        _ => {
            return Err(SessionError::UnexpectedMessage {
                expected: MessageType::Error,
                actual: message,
            });
        }
    })
}
