use std::collections::{BTreeMap, VecDeque};
use std::fmt;

use hdp::session::{
    ClientAuth, ClientConfig, ClientEvent, ClientSession, ResponsePayload, SessionError,
    SessionLimits, SessionState,
};
use hdp::{
    Capacity, DeviceInfoResponse, Frame, SESSION_FLAG_ALLOW_TRIM, SESSION_FLAG_READ_ONLY,
    STATUS_OK, WRITE_FLAG_FUA,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TranslatorConfig {
    pub client: ClientConfig,
    pub max_queued_operations: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReadyInfo {
    pub session_id: u64,
    pub server_name: String,
    pub block_size: u32,
    pub total_blocks: u64,
    pub allocated_blocks: u64,
    pub max_request_blocks: u32,
    pub max_inflight: u32,
    pub read_only: bool,
    pub trim_allowed: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WindowsOperation {
    Read {
        lba: u64,
        block_count: u64,
    },
    Write {
        lba: u64,
        block_count: u64,
        fua: bool,
        data: Vec<u8>,
    },
    Flush {
        transaction_id: u64,
    },
    Unmap {
        lba: u64,
        block_count: u64,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OperationResult {
    Read(Vec<u8>),
    Write { block_count: u64 },
    Flush { committed_sequence: u64 },
    Unmap { block_count: u64 },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OperationCompletion {
    pub operation_id: u64,
    pub result: Result<OperationResult, TranslatorError>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TranslatorEvent {
    Ready(ReadyInfo),
    Completed(OperationCompletion),
    BootstrapFailed(TranslatorError),
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TranslatorOutput {
    pub frames: Vec<Frame>,
    pub events: Vec<TranslatorEvent>,
    pub client_events: Vec<ClientEvent>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SubmittedOperation {
    pub operation_id: u64,
    pub output: TranslatorOutput,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TranslatorError {
    InvalidConfiguration(&'static str),
    NotReady,
    QueueFull,
    InvalidRequest(&'static str),
    OutOfRange,
    ReadOnly,
    TrimNotAllowed,
    OperationIdExhausted,
    InvalidServerResponse(&'static str),
    SessionUnavailable,
    RequestTimedOut,
    RequestAbandoned,
    Remote {
        code: u32,
        retry_after_ms: u32,
        message: String,
    },
    Session(SessionError),
}

impl fmt::Display for TranslatorError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidConfiguration(reason) => {
                write!(formatter, "invalid configuration: {reason}")
            }
            Self::NotReady => formatter.write_str("translator is not ready"),
            Self::QueueFull => formatter.write_str("operation queue is full"),
            Self::InvalidRequest(reason) => write!(formatter, "invalid request: {reason}"),
            Self::OutOfRange => formatter.write_str("block range exceeds device capacity"),
            Self::ReadOnly => formatter.write_str("session is read-only"),
            Self::TrimNotAllowed => formatter.write_str("TRIM is not allowed in this session"),
            Self::OperationIdExhausted => formatter.write_str("operation IDs are exhausted"),
            Self::InvalidServerResponse(reason) => {
                write!(formatter, "invalid server response: {reason}")
            }
            Self::SessionUnavailable => formatter.write_str("session is unavailable"),
            Self::RequestTimedOut => formatter.write_str("request timed out"),
            Self::RequestAbandoned => formatter.write_str("request was abandoned"),
            Self::Remote { code, message, .. } => {
                write!(formatter, "remote HDP error {code}: {message}")
            }
            Self::Session(error) => write!(formatter, "session error: {error}"),
        }
    }
}

impl std::error::Error for TranslatorError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Session(error) => Some(error),
            _ => None,
        }
    }
}

impl From<SessionError> for TranslatorError {
    fn from(value: SessionError) -> Self {
        Self::Session(value)
    }
}

#[derive(Debug, Default)]
struct BootstrapState {
    device_info_request: Option<u64>,
    capacity_request: Option<u64>,
    device_info: Option<DeviceInfoResponse>,
    capacity: Option<Capacity>,
}

#[derive(Debug)]
struct QueuedOperation {
    operation_id: u64,
    operation: WindowsOperation,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ChildKind {
    Read { chunk: u64 },
    Write,
    Unmap,
    Flush,
}

#[derive(Debug)]
enum ActiveSpec {
    Read {
        lba: u64,
        total_blocks: u64,
        max_blocks: u64,
        chunk_count: u64,
        chunks_sent: u64,
        parts: BTreeMap<u64, Vec<u8>>,
    },
    Write {
        lba: u64,
        total_blocks: u64,
        max_blocks: u64,
        chunk_count: u64,
        chunks_sent: u64,
        data: Vec<u8>,
        fua: bool,
    },
    Unmap {
        lba: u64,
        block_count: u64,
        sent: bool,
    },
    Flush {
        transaction_id: u64,
        sent: bool,
        committed_sequence: Option<u64>,
    },
}

#[derive(Debug)]
struct ActiveOperation {
    operation_id: u64,
    block_size: u32,
    spec: ActiveSpec,
    inflight: BTreeMap<u64, ChildKind>,
    error: Option<TranslatorError>,
}

impl ActiveOperation {
    fn new(operation_id: u64, operation: WindowsOperation, limits: SessionLimits) -> Self {
        let max_blocks = u64::from(limits.max_request_blocks);
        let spec = match operation {
            WindowsOperation::Read { lba, block_count } => ActiveSpec::Read {
                lba,
                total_blocks: block_count,
                max_blocks,
                chunk_count: block_count.div_ceil(max_blocks),
                chunks_sent: 0,
                parts: BTreeMap::new(),
            },
            WindowsOperation::Write {
                lba,
                block_count,
                fua,
                data,
            } => ActiveSpec::Write {
                lba,
                total_blocks: block_count,
                max_blocks,
                chunk_count: block_count.div_ceil(max_blocks),
                chunks_sent: 0,
                data,
                fua,
            },
            WindowsOperation::Unmap { lba, block_count } => ActiveSpec::Unmap {
                lba,
                block_count,
                sent: false,
            },
            WindowsOperation::Flush { transaction_id } => ActiveSpec::Flush {
                transaction_id,
                sent: false,
                committed_sequence: None,
            },
        };
        Self {
            operation_id,
            block_size: limits.block_size,
            spec,
            inflight: BTreeMap::new(),
            error: None,
        }
    }

    fn all_chunks_sent(&self) -> bool {
        match &self.spec {
            ActiveSpec::Read {
                chunk_count,
                chunks_sent,
                ..
            }
            | ActiveSpec::Write {
                chunk_count,
                chunks_sent,
                ..
            } => chunks_sent >= chunk_count,
            ActiveSpec::Unmap { sent, .. } | ActiveSpec::Flush { sent, .. } => *sent,
        }
    }

    fn is_finished(&self) -> bool {
        self.inflight.is_empty() && (self.error.is_some() || self.all_chunks_sent())
    }
}

enum NextAction {
    Read {
        chunk: u64,
        lba: u64,
        block_count: u32,
    },
    Write {
        lba: u64,
        block_count: u32,
        data: Vec<u8>,
        fua: bool,
    },
    Unmap {
        lba: u64,
        block_count: u64,
    },
    Flush {
        transaction_id: u64,
    },
}

#[derive(Debug)]
pub struct Translator {
    config: TranslatorConfig,
    session: ClientSession,
    server_name: String,
    limits: Option<SessionLimits>,
    ready: Option<ReadyInfo>,
    bootstrap: Option<BootstrapState>,
    queue: VecDeque<QueuedOperation>,
    active: Option<ActiveOperation>,
    next_operation_id: u64,
}

impl Translator {
    pub fn new(config: TranslatorConfig) -> Result<Self, TranslatorError> {
        Self::new_with_auth(config, None)
    }

    pub fn new_with_auth(
        config: TranslatorConfig,
        auth: Option<ClientAuth>,
    ) -> Result<Self, TranslatorError> {
        if config.max_queued_operations == 0 {
            return Err(TranslatorError::InvalidConfiguration(
                "max_queued_operations must be nonzero",
            ));
        }
        let mut session = ClientSession::new(config.client.clone())?;
        if let Some(auth) = auth {
            session = session.with_auth(auth);
        }
        Ok(Self {
            config,
            session,
            server_name: String::new(),
            limits: None,
            ready: None,
            bootstrap: None,
            queue: VecDeque::new(),
            active: None,
            next_operation_id: 1,
        })
    }

    pub fn session(&self) -> &ClientSession {
        &self.session
    }

    pub fn session_state(&self) -> SessionState {
        self.session.state()
    }

    pub fn ready_info(&self) -> Option<&ReadyInfo> {
        self.ready.as_ref()
    }

    pub fn outstanding_operations(&self) -> usize {
        usize::from(self.active.is_some()) + self.queue.len()
    }

    pub fn start(
        &mut self,
        client_nonce: [u8; 16],
        now_ms: u64,
    ) -> Result<TranslatorOutput, TranslatorError> {
        let client_output = self.session.start(client_nonce, now_ms)?;
        let mut output = TranslatorOutput {
            frames: client_output.frames,
            events: Vec::new(),
            client_events: client_output.events,
        };
        self.advance(now_ms, &mut output)?;
        Ok(output)
    }

    pub fn on_frame(
        &mut self,
        frame: Frame,
        now_ms: u64,
    ) -> Result<TranslatorOutput, TranslatorError> {
        let client_output = self.session.on_frame(frame, now_ms)?;
        self.process_client_output(client_output, now_ms)
    }

    pub fn poll(&mut self, now_ms: u64) -> Result<TranslatorOutput, TranslatorError> {
        let client_output = self.session.poll(now_ms)?;
        self.process_client_output(client_output, now_ms)
    }

    pub fn on_transport_lost(&mut self, now_ms: u64) -> Result<TranslatorOutput, TranslatorError> {
        let client_output = self.session.on_transport_lost(now_ms)?;
        self.process_client_output(client_output, now_ms)
    }

    pub fn begin_reset(&mut self, now_ms: u64) -> Result<TranslatorOutput, TranslatorError> {
        let last_committed_sequence = self.session.last_committed_sequence();
        let request = self.session.begin_reset(last_committed_sequence, now_ms)?;
        self.ready = None;
        self.bootstrap = None;
        Ok(TranslatorOutput {
            frames: vec![request.frame],
            events: Vec::new(),
            client_events: Vec::new(),
        })
    }

    pub fn begin_close(
        &mut self,
        reason: u32,
        now_ms: u64,
    ) -> Result<TranslatorOutput, TranslatorError> {
        if self.outstanding_operations() != 0 {
            return Err(TranslatorError::InvalidRequest(
                "cannot close with outstanding operations",
            ));
        }
        let request = self.session.begin_close(reason, now_ms)?;
        self.ready = None;
        self.bootstrap = None;
        Ok(TranslatorOutput {
            frames: vec![request.frame],
            events: Vec::new(),
            client_events: Vec::new(),
        })
    }

    pub fn disconnect(
        &mut self,
        reason: u32,
        now_ms: u64,
    ) -> Result<TranslatorOutput, TranslatorError> {
        let client_output = self.session.disconnect(reason, now_ms)?;
        let mut output = TranslatorOutput {
            frames: client_output.frames,
            events: Vec::new(),
            client_events: client_output.events,
        };
        self.fail_all(TranslatorError::SessionUnavailable, &mut output);
        Ok(output)
    }

    pub fn submit(
        &mut self,
        operation: WindowsOperation,
        now_ms: u64,
    ) -> Result<SubmittedOperation, TranslatorError> {
        let ready = self.ready.as_ref().ok_or(TranslatorError::NotReady)?;
        Self::validate_operation(&operation, ready)?;
        if self.queue.len() >= self.config.max_queued_operations {
            return Err(TranslatorError::QueueFull);
        }
        let operation_id = self.next_operation_id;
        self.next_operation_id = self
            .next_operation_id
            .checked_add(1)
            .ok_or(TranslatorError::OperationIdExhausted)?;
        self.queue.push_back(QueuedOperation {
            operation_id,
            operation,
        });
        let mut output = TranslatorOutput::default();
        self.advance(now_ms, &mut output)?;
        Ok(SubmittedOperation {
            operation_id,
            output,
        })
    }

    fn validate_operation(
        operation: &WindowsOperation,
        ready: &ReadyInfo,
    ) -> Result<(), TranslatorError> {
        match operation {
            WindowsOperation::Read { lba, block_count } => {
                Self::validate_range(*lba, *block_count, ready.total_blocks)?;
                let bytes = block_count
                    .checked_mul(u64::from(ready.block_size))
                    .ok_or(TranslatorError::InvalidRequest("read length overflow"))?;
                usize::try_from(bytes)
                    .map_err(|_| TranslatorError::InvalidRequest("read length overflow"))?;
            }
            WindowsOperation::Write {
                lba,
                block_count,
                data,
                ..
            } => {
                if ready.read_only {
                    return Err(TranslatorError::ReadOnly);
                }
                Self::validate_range(*lba, *block_count, ready.total_blocks)?;
                let expected = block_count
                    .checked_mul(u64::from(ready.block_size))
                    .ok_or(TranslatorError::InvalidRequest("write length overflow"))?;
                let actual = u64::try_from(data.len())
                    .map_err(|_| TranslatorError::InvalidRequest("write data too large"))?;
                if expected != actual {
                    return Err(TranslatorError::InvalidRequest(
                        "write data length does not match block count",
                    ));
                }
            }
            WindowsOperation::Unmap { lba, block_count } => {
                if ready.read_only {
                    return Err(TranslatorError::ReadOnly);
                }
                if !ready.trim_allowed {
                    return Err(TranslatorError::TrimNotAllowed);
                }
                Self::validate_range(*lba, *block_count, ready.total_blocks)?;
            }
            WindowsOperation::Flush { .. } => {}
        }
        Ok(())
    }

    fn validate_range(lba: u64, count: u64, total_blocks: u64) -> Result<(), TranslatorError> {
        if count == 0 {
            return Err(TranslatorError::InvalidRequest(
                "block_count must be nonzero",
            ));
        }
        let end = lba.checked_add(count).ok_or(TranslatorError::OutOfRange)?;
        if end > total_blocks {
            return Err(TranslatorError::OutOfRange);
        }
        Ok(())
    }

    fn process_client_output(
        &mut self,
        client_output: hdp::session::ClientOutput,
        now_ms: u64,
    ) -> Result<TranslatorOutput, TranslatorError> {
        let mut output = TranslatorOutput {
            frames: client_output.frames,
            events: Vec::new(),
            client_events: client_output.events,
        };
        let client_events = output.client_events.clone();
        for event in &client_events {
            self.handle_client_event(event, now_ms, &mut output)?;
        }
        self.advance(now_ms, &mut output)?;
        Ok(output)
    }

    fn handle_client_event(
        &mut self,
        event: &ClientEvent,
        now_ms: u64,
        output: &mut TranslatorOutput,
    ) -> Result<(), TranslatorError> {
        match event {
            ClientEvent::Opened {
                limits,
                server_name,
                ..
            } => {
                self.server_name = server_name.clone();
                self.limits = Some(*limits);
                self.ready = None;
                self.bootstrap = None;
                self.begin_bootstrap(now_ms, &mut output.frames)?;
            }
            ClientEvent::ResetComplete { .. } => {
                self.ready = None;
                self.bootstrap = None;
                self.begin_bootstrap(now_ms, &mut output.frames)?;
            }
            ClientEvent::Response {
                request_id,
                response,
            } => {
                self.handle_response(*request_id, response, now_ms, output)?;
            }
            ClientEvent::ErrorResponse { request_id, error } => {
                let failure = TranslatorError::Remote {
                    code: error.code,
                    retry_after_ms: error.retry_after_ms,
                    message: error.message.clone(),
                };
                if self.handle_bootstrap_error(*request_id, failure.clone(), output) {
                    return Ok(());
                }
                self.handle_child_error(*request_id, failure);
            }
            ClientEvent::TimedOut { request_id } => {
                if !self.handle_bootstrap_error(
                    *request_id,
                    TranslatorError::RequestTimedOut,
                    output,
                ) {
                    self.handle_child_error(*request_id, TranslatorError::RequestTimedOut);
                }
            }
            ClientEvent::Abandoned { request_id } => {
                if !self.handle_bootstrap_error(
                    *request_id,
                    TranslatorError::RequestAbandoned,
                    output,
                ) {
                    self.handle_child_error(*request_id, TranslatorError::RequestAbandoned);
                }
            }
            ClientEvent::Cancelled {
                target_request_id, ..
            } => {
                if !self.handle_bootstrap_error(
                    *target_request_id,
                    TranslatorError::RequestAbandoned,
                    output,
                ) {
                    self.handle_child_error(*target_request_id, TranslatorError::RequestAbandoned);
                }
            }
            ClientEvent::Suspended { .. } | ClientEvent::TransportLost { .. } => {
                self.fail_all(TranslatorError::SessionUnavailable, output);
            }
            ClientEvent::Closed { .. }
            | ClientEvent::Disconnected { .. }
            | ClientEvent::HandshakeFailed { .. }
            | ClientEvent::HandshakeTimedOut
            | ClientEvent::HandshakeRejected { .. }
            | ClientEvent::OpenRejected { .. }
            | ClientEvent::ResetRejected { .. } => {
                self.fail_all(TranslatorError::SessionUnavailable, output);
            }
            _ => {}
        }
        Ok(())
    }

    fn begin_bootstrap(
        &mut self,
        now_ms: u64,
        frames: &mut Vec<Frame>,
    ) -> Result<(), TranslatorError> {
        let device_info = self.session.query_device_info(now_ms)?;
        self.bootstrap = Some(BootstrapState {
            device_info_request: Some(device_info.request_id),
            capacity_request: None,
            device_info: None,
            capacity: None,
        });
        frames.push(device_info.frame);
        Ok(())
    }

    fn handle_response(
        &mut self,
        request_id: u64,
        response: &ResponsePayload,
        now_ms: u64,
        output: &mut TranslatorOutput,
    ) -> Result<(), TranslatorError> {
        if self.bootstrap.is_some() {
            let mut bootstrap = self.bootstrap.take().ok_or(TranslatorError::NotReady)?;
            if bootstrap.device_info_request == Some(request_id) {
                bootstrap.device_info_request = None;
                match response {
                    ResponsePayload::DeviceInfo(info) => {
                        bootstrap.device_info = Some(info.clone());
                    }
                    _ => {
                        self.emit_bootstrap_failure(
                            TranslatorError::InvalidServerResponse(
                                "unexpected device info response",
                            ),
                            output,
                        );
                        return Ok(());
                    }
                }
                match self.session.query_capacity(now_ms) {
                    Ok(request) => {
                        bootstrap.capacity_request = Some(request.request_id);
                        output.frames.push(request.frame);
                    }
                    Err(error) => {
                        self.emit_bootstrap_failure(TranslatorError::Session(error), output);
                        return Ok(());
                    }
                }
            } else if bootstrap.capacity_request == Some(request_id) {
                bootstrap.capacity_request = None;
                match response {
                    ResponsePayload::Capacity(capacity) => {
                        bootstrap.capacity = Some(capacity.clone());
                    }
                    _ => {
                        self.emit_bootstrap_failure(
                            TranslatorError::InvalidServerResponse("unexpected capacity response"),
                            output,
                        );
                        return Ok(());
                    }
                }
                if bootstrap.device_info.is_some() && bootstrap.capacity.is_some() {
                    self.finish_bootstrap(bootstrap, output);
                    return Ok(());
                }
            }
            if bootstrap.device_info_request.is_some() || bootstrap.capacity_request.is_some() {
                self.bootstrap = Some(bootstrap);
            }
            return Ok(());
        }
        self.handle_child_response(request_id, response);
        Ok(())
    }

    fn handle_bootstrap_error(
        &mut self,
        request_id: u64,
        error: TranslatorError,
        output: &mut TranslatorOutput,
    ) -> bool {
        let is_bootstrap = self.bootstrap.as_ref().is_some_and(|bootstrap| {
            bootstrap.device_info_request == Some(request_id)
                || bootstrap.capacity_request == Some(request_id)
        });
        if is_bootstrap {
            self.bootstrap = None;
            self.emit_bootstrap_failure(error, output);
        }
        is_bootstrap
    }

    fn finish_bootstrap(&mut self, bootstrap: BootstrapState, output: &mut TranslatorOutput) {
        let Some(limits) = self.limits else {
            self.emit_bootstrap_failure(TranslatorError::NotReady, output);
            return;
        };
        let Some(info) = bootstrap.device_info else {
            self.emit_bootstrap_failure(
                TranslatorError::InvalidServerResponse("missing device info"),
                output,
            );
            return;
        };
        let Some(capacity) = bootstrap.capacity else {
            self.emit_bootstrap_failure(
                TranslatorError::InvalidServerResponse("missing capacity"),
                output,
            );
            return;
        };
        if info.block_size != limits.block_size
            || capacity.block_size != limits.block_size
            || info.total_blocks != capacity.total_blocks
            || capacity.allocated_blocks > capacity.total_blocks
        {
            self.emit_bootstrap_failure(
                TranslatorError::InvalidServerResponse("device geometry mismatch"),
                output,
            );
            return;
        }
        let read_only = info.read_only || limits.session_flags & SESSION_FLAG_READ_ONLY != 0;
        let trim_allowed = !read_only && limits.session_flags & SESSION_FLAG_ALLOW_TRIM != 0;
        let ready = ReadyInfo {
            session_id: self.session.session_id(),
            server_name: self.server_name.clone(),
            block_size: limits.block_size,
            total_blocks: capacity.total_blocks,
            allocated_blocks: capacity.allocated_blocks,
            max_request_blocks: limits.max_request_blocks,
            max_inflight: limits.max_inflight,
            read_only,
            trim_allowed,
        };
        self.ready = Some(ready.clone());
        output.events.push(TranslatorEvent::Ready(ready));
    }

    fn emit_bootstrap_failure(&mut self, error: TranslatorError, output: &mut TranslatorOutput) {
        self.ready = None;
        output.events.push(TranslatorEvent::BootstrapFailed(error));
    }

    fn handle_child_response(&mut self, request_id: u64, response: &ResponsePayload) {
        let Some(active) = self.active.as_mut() else {
            return;
        };
        let Some(kind) = active.inflight.remove(&request_id) else {
            return;
        };
        let mut failure = None;
        match (kind, response) {
            (ChildKind::Read { chunk }, ResponsePayload::BlockRead(read)) => {
                if read.status != STATUS_OK {
                    failure = Some(TranslatorError::InvalidServerResponse(
                        "non-success block read status",
                    ));
                } else if let ActiveSpec::Read { parts, .. } = &mut active.spec {
                    parts.insert(chunk, read.data.clone());
                }
            }
            (ChildKind::Write, ResponsePayload::BlockWrite(write)) => {
                if write.status != STATUS_OK {
                    failure = Some(TranslatorError::InvalidServerResponse(
                        "non-success block write status",
                    ));
                }
            }
            (ChildKind::Unmap, ResponsePayload::BlockDeallocate(response)) => {
                if response.status != STATUS_OK {
                    failure = Some(TranslatorError::InvalidServerResponse(
                        "non-success block deallocate status",
                    ));
                }
            }
            (ChildKind::Flush, ResponsePayload::Flush(response)) => {
                if response.status != STATUS_OK {
                    failure = Some(TranslatorError::InvalidServerResponse(
                        "non-success flush status",
                    ));
                } else if let ActiveSpec::Flush {
                    committed_sequence, ..
                } = &mut active.spec
                {
                    *committed_sequence = Some(response.committed_sequence);
                }
            }
            _ => {
                failure = Some(TranslatorError::InvalidServerResponse(
                    "response does not match request",
                ));
            }
        }
        if let Some(error) = failure {
            if active.error.is_none() {
                active.error = Some(error);
            }
        }
    }

    fn handle_child_error(&mut self, request_id: u64, error: TranslatorError) {
        let Some(active) = self.active.as_mut() else {
            return;
        };
        if active.inflight.remove(&request_id).is_some() && active.error.is_none() {
            active.error = Some(error);
        }
    }

    fn fail_all(&mut self, error: TranslatorError, output: &mut TranslatorOutput) {
        self.ready = None;
        self.bootstrap = None;
        if let Some(active) = self.active.take() {
            output
                .events
                .push(TranslatorEvent::Completed(OperationCompletion {
                    operation_id: active.operation_id,
                    result: Err(error.clone()),
                }));
        }
        while let Some(queued) = self.queue.pop_front() {
            output
                .events
                .push(TranslatorEvent::Completed(OperationCompletion {
                    operation_id: queued.operation_id,
                    result: Err(error.clone()),
                }));
        }
    }

    fn advance(
        &mut self,
        now_ms: u64,
        output: &mut TranslatorOutput,
    ) -> Result<(), TranslatorError> {
        loop {
            if self.active.is_none() {
                let Some(limits) = self.limits else {
                    return Ok(());
                };
                if self.ready.is_none() {
                    return Ok(());
                }
                let Some(queued) = self.queue.pop_front() else {
                    return Ok(());
                };
                self.active = Some(ActiveOperation::new(
                    queued.operation_id,
                    queued.operation,
                    limits,
                ));
            }
            let Some(limits) = self.limits else {
                return Ok(());
            };
            loop {
                let action = match self.active.as_mut() {
                    Some(active) if active.error.is_none() => {
                        match Self::next_action(active, limits) {
                            Ok(Some(action)) => action,
                            Ok(None) => break,
                            Err(error) => {
                                active.error = Some(error);
                                break;
                            }
                        }
                    }
                    _ => break,
                };
                let result = match action {
                    NextAction::Read {
                        chunk,
                        lba,
                        block_count,
                    } => self
                        .session
                        .begin_read(lba, block_count, 0, now_ms)
                        .map(|request| (request, ChildKind::Read { chunk })),
                    NextAction::Write {
                        lba,
                        block_count,
                        data,
                        fua,
                    } => {
                        let flags = if fua { WRITE_FLAG_FUA } else { 0 };
                        self.session
                            .begin_write(lba, block_count, flags, data, now_ms)
                            .map(|request| (request, ChildKind::Write))
                    }
                    NextAction::Unmap { lba, block_count } => self
                        .session
                        .begin_deallocate(lba, block_count, now_ms)
                        .map(|request| (request, ChildKind::Unmap)),
                    NextAction::Flush { transaction_id } => self
                        .session
                        .begin_flush(transaction_id, now_ms)
                        .map(|request| (request, ChildKind::Flush)),
                };
                match result {
                    Ok((request, kind)) => {
                        if let Some(active) = self.active.as_mut() {
                            active.inflight.insert(request.request_id, kind);
                            match &mut active.spec {
                                ActiveSpec::Read { chunks_sent, .. }
                                | ActiveSpec::Write { chunks_sent, .. } => {
                                    *chunks_sent += 1;
                                }
                                ActiveSpec::Unmap { sent, .. } => *sent = true,
                                ActiveSpec::Flush { sent, .. } => *sent = true,
                            }
                        }
                        output.frames.push(request.frame);
                    }
                    Err(SessionError::Backpressure) => break,
                    Err(error) => {
                        if let Some(active) = self.active.as_mut() {
                            if active.error.is_none() {
                                active.error = Some(TranslatorError::Session(error));
                            }
                        }
                        break;
                    }
                }
            }
            let finished = self
                .active
                .as_ref()
                .is_some_and(ActiveOperation::is_finished);
            if !finished {
                return Ok(());
            }
            let Some(active) = self.active.take() else {
                return Ok(());
            };
            let operation_id = active.operation_id;
            let result = Self::complete_active(active);
            output
                .events
                .push(TranslatorEvent::Completed(OperationCompletion {
                    operation_id,
                    result,
                }));
        }
    }

    fn next_action(
        active: &ActiveOperation,
        limits: SessionLimits,
    ) -> Result<Option<NextAction>, TranslatorError> {
        match &active.spec {
            ActiveSpec::Read {
                lba,
                total_blocks,
                max_blocks,
                chunk_count,
                chunks_sent,
                ..
            } => {
                if chunks_sent >= chunk_count {
                    return Ok(None);
                }
                let offset = chunks_sent
                    .checked_mul(*max_blocks)
                    .ok_or(TranslatorError::InvalidRequest("read chunk overflow"))?;
                let remaining = total_blocks
                    .checked_sub(offset)
                    .ok_or(TranslatorError::InvalidRequest("read chunk overflow"))?;
                let count = remaining.min(*max_blocks);
                let block_count = u32::try_from(count)
                    .map_err(|_| TranslatorError::InvalidRequest("read chunk too large"))?;
                let chunk_lba = lba.checked_add(offset).ok_or(TranslatorError::OutOfRange)?;
                Ok(Some(NextAction::Read {
                    chunk: *chunks_sent,
                    lba: chunk_lba,
                    block_count,
                }))
            }
            ActiveSpec::Write {
                lba,
                total_blocks,
                max_blocks,
                chunk_count,
                chunks_sent,
                data,
                fua,
            } => {
                if chunks_sent >= chunk_count {
                    return Ok(None);
                }
                let offset = chunks_sent
                    .checked_mul(*max_blocks)
                    .ok_or(TranslatorError::InvalidRequest("write chunk overflow"))?;
                let remaining = total_blocks
                    .checked_sub(offset)
                    .ok_or(TranslatorError::InvalidRequest("write chunk overflow"))?;
                let count = remaining.min(*max_blocks);
                let block_count = u32::try_from(count)
                    .map_err(|_| TranslatorError::InvalidRequest("write chunk too large"))?;
                let chunk_lba = lba.checked_add(offset).ok_or(TranslatorError::OutOfRange)?;
                let start = offset
                    .checked_mul(u64::from(limits.block_size))
                    .ok_or(TranslatorError::InvalidRequest("write offset overflow"))?;
                let length = count
                    .checked_mul(u64::from(limits.block_size))
                    .ok_or(TranslatorError::InvalidRequest("write length overflow"))?;
                let start = usize::try_from(start)
                    .map_err(|_| TranslatorError::InvalidRequest("write offset overflow"))?;
                let length = usize::try_from(length)
                    .map_err(|_| TranslatorError::InvalidRequest("write length overflow"))?;
                let end = start
                    .checked_add(length)
                    .ok_or(TranslatorError::InvalidRequest("write offset overflow"))?;
                let chunk_data = data
                    .get(start..end)
                    .ok_or(TranslatorError::InvalidRequest("write data range"))?
                    .to_vec();
                Ok(Some(NextAction::Write {
                    lba: chunk_lba,
                    block_count,
                    data: chunk_data,
                    fua: *fua,
                }))
            }
            ActiveSpec::Unmap {
                lba,
                block_count,
                sent,
            } => {
                if *sent {
                    return Ok(None);
                }
                Ok(Some(NextAction::Unmap {
                    lba: *lba,
                    block_count: *block_count,
                }))
            }
            ActiveSpec::Flush {
                transaction_id,
                sent,
                ..
            } => {
                if *sent {
                    return Ok(None);
                }
                Ok(Some(NextAction::Flush {
                    transaction_id: *transaction_id,
                }))
            }
        }
    }

    fn complete_active(active: ActiveOperation) -> Result<OperationResult, TranslatorError> {
        let block_size = u64::from(active.block_size);
        if let Some(error) = active.error {
            return Err(error);
        }
        match active.spec {
            ActiveSpec::Read {
                total_blocks,
                chunk_count,
                parts,
                ..
            } => {
                let expected_len = total_blocks
                    .checked_mul(block_size)
                    .ok_or(TranslatorError::InvalidRequest("read length overflow"))?;
                let expected_len = usize::try_from(expected_len)
                    .map_err(|_| TranslatorError::InvalidRequest("read length overflow"))?;
                let mut data = Vec::with_capacity(expected_len);
                let mut parts = parts;
                for chunk in 0..chunk_count {
                    let part =
                        parts
                            .remove(&chunk)
                            .ok_or(TranslatorError::InvalidServerResponse(
                                "missing read chunk response",
                            ))?;
                    data.extend_from_slice(&part);
                }
                if data.len() != expected_len {
                    return Err(TranslatorError::InvalidServerResponse(
                        "read response length mismatch",
                    ));
                }
                Ok(OperationResult::Read(data))
            }
            ActiveSpec::Write { total_blocks, .. } => Ok(OperationResult::Write {
                block_count: total_blocks,
            }),
            ActiveSpec::Unmap { block_count, .. } => Ok(OperationResult::Unmap { block_count }),
            ActiveSpec::Flush {
                committed_sequence, ..
            } => Ok(OperationResult::Flush {
                committed_sequence: committed_sequence.ok_or(
                    TranslatorError::InvalidServerResponse("missing flush response"),
                )?,
            }),
        }
    }
}
