use hdp::payload::{
    codes, severity, BlockReadResponse, BlockWriteResponse, Capacity, DeviceInfoResponse,
    SESSION_FLAG_ALLOW_TRIM,
};
use hdp::session::{
    ClientAuth, ClientConfig, ClientEvent, ClientSession, ResponsePayload, ServerAuth,
    ServerConfig, ServerEvent, ServerRequest, ServerSession, SessionError, SessionState,
    SuspendReason, Timeouts, FEATURE_AUTH_PAIRING_HMAC_SHA256, FEATURE_AUTH_TLS_EXPORTER,
    FRAGMENT_TIMEOUT_MS,
};
use hdp::{
    Disconnect, ErrorPayload, Flags, Frame, MessageType, ProtocolError, SessionReset,
    MAX_PAYLOAD_LEN,
};

const SESSION_ID: u64 = 0x1234_5678_9abc_def0;

fn client_config() -> ClientConfig {
    ClientConfig {
        device_name: "Test Phone".to_owned(),
        client_name: "Test Host".to_owned(),
        client_id: 7,
        requested_flags: SESSION_FLAG_ALLOW_TRIM,
        offered_max_payload: MAX_PAYLOAD_LEN,
        features: 0,
        timeouts: Timeouts {
            heartbeat_interval_ms: 0,
            heartbeat_timeout_ms: 0,
            retry_base_ms: 10,
            ..Timeouts::default()
        },
        duplicate_window_ms: 30_000,
        duplicate_capacity: 1024,
    }
}

fn open_pair(
    client_config: ClientConfig,
    server_config: ServerConfig,
) -> (ClientSession, ServerSession) {
    let mut client = ClientSession::new(client_config).expect("client config");
    let mut server =
        ServerSession::new(server_config, [0x22; 16], SESSION_ID).expect("server config");
    let hello = client.start([0x11; 16], 0).expect("start");
    assert_eq!(hello.frames.len(), 1);
    let hello_ack = server.on_frame(hello.frames[0].clone(), 0).expect("hello");
    assert!(hello_ack
        .events
        .iter()
        .any(|event| matches!(event, ServerEvent::HelloReceived { .. })));
    let open = client
        .on_frame(hello_ack.frames[0].clone(), 0)
        .expect("hello ack");
    assert_eq!(open.frames.len(), 1);
    let open_ack = server
        .on_frame(open.frames[0].clone(), 0)
        .expect("session open");
    assert!(open_ack
        .events
        .iter()
        .any(|event| matches!(event, ServerEvent::Opened { .. })));
    let opened = client
        .on_frame(open_ack.frames[0].clone(), 0)
        .expect("session open ack");
    assert!(opened
        .events
        .iter()
        .any(|event| matches!(event, ClientEvent::Opened { .. })));
    assert_eq!(client.state(), SessionState::Active);
    assert_eq!(server.state(), SessionState::Active);
    assert_eq!(client.session_id(), SESSION_ID);
    (client, server)
}

fn default_pair() -> (ClientSession, ServerSession) {
    open_pair(client_config(), ServerConfig::default())
}

fn open_pair_with_auth(
    client_auth: ClientAuth,
    server_auth: ServerAuth,
) -> (ClientSession, ServerSession) {
    let client_feature = client_auth_feature(&client_auth);
    let server_feature = server_auth_feature(&server_auth);
    let mut client = ClientSession::new(client_config())
        .expect("client config")
        .with_auth(client_auth);
    let mut server = ServerSession::new(ServerConfig::default(), [0x22; 16], SESSION_ID)
        .expect("server config")
        .with_auth(server_auth);
    let hello = client.start([0x11; 16], 0).expect("start");
    let hello_features = hdp::payload::Hello::decode(&hello.frames[0].payload)
        .expect("hello payload")
        .features;
    assert_ne!(
        hello_features & client_feature,
        0,
        "client HELLO must advertise its AUTH method"
    );
    let hello_out = server.on_frame(hello.frames[0].clone(), 0).expect("hello");
    assert!(hello_out
        .events
        .iter()
        .any(|event| matches!(event, ServerEvent::HelloReceived { .. })));
    assert_eq!(hello_out.frames.len(), 2);
    let hello_ack = hello_out.frames[0].clone();
    let challenge = hello_out.frames[1].clone();
    assert_eq!(hello_ack.header.message_type, MessageType::HelloAck);
    assert_eq!(challenge.header.message_type, MessageType::AuthChallenge);
    let ack = hdp::payload::HelloAck::decode(&hello_ack.payload).expect("hello ack payload");
    assert_ne!(
        ack.server_features & server_feature,
        0,
        "HELLO_ACK must advertise the server AUTH method"
    );

    let client_wait = client.on_frame(hello_ack, 0).expect("hello ack");
    assert!(client_wait.frames.is_empty());
    assert_eq!(client.state(), SessionState::AuthPending);
    let auth_open = client.on_frame(challenge, 0).expect("auth challenge");
    assert_eq!(auth_open.frames.len(), 2);
    assert_eq!(
        auth_open.frames[0].header.message_type,
        MessageType::AuthResponse
    );
    assert_eq!(
        auth_open.frames[1].header.message_type,
        MessageType::SessionOpen
    );

    let auth_out = server
        .on_frame(auth_open.frames[0].clone(), 0)
        .expect("auth response");
    assert!(auth_out
        .events
        .iter()
        .any(|event| matches!(event, ServerEvent::Authenticated { .. })));
    assert!(auth_out.frames.is_empty());
    let open_out = server
        .on_frame(auth_open.frames[1].clone(), 0)
        .expect("session open");
    assert!(open_out
        .events
        .iter()
        .any(|event| matches!(event, ServerEvent::Opened { .. })));
    assert_eq!(open_out.frames.len(), 1);
    let opened = client
        .on_frame(open_out.frames[0].clone(), 0)
        .expect("session open ack");
    assert!(opened
        .events
        .iter()
        .any(|event| matches!(event, ClientEvent::Opened { .. })));
    assert_eq!(client.state(), SessionState::Active);
    assert_eq!(server.state(), SessionState::Active);
    (client, server)
}

fn client_auth_feature(auth: &ClientAuth) -> u32 {
    match auth.method() {
        hdp::payload::AUTH_METHOD_PAIRING_HMAC_SHA256 => FEATURE_AUTH_PAIRING_HMAC_SHA256,
        hdp::payload::AUTH_METHOD_TLS_EXPORTER => FEATURE_AUTH_TLS_EXPORTER,
        _ => 0,
    }
}

fn server_auth_feature(auth: &ServerAuth) -> u32 {
    match auth.method() {
        hdp::payload::AUTH_METHOD_PAIRING_HMAC_SHA256 => FEATURE_AUTH_PAIRING_HMAC_SHA256,
        hdp::payload::AUTH_METHOD_TLS_EXPORTER => FEATURE_AUTH_TLS_EXPORTER,
        _ => 0,
    }
}

fn request_event(output: &hdp::session::ServerOutput) -> (u64, ServerRequest) {
    output
        .events
        .iter()
        .find_map(|event| match event {
            ServerEvent::Request {
                request_id,
                request,
            } => Some((*request_id, request.clone())),
            _ => None,
        })
        .expect("server request event")
}

fn device_info(total_blocks: u64) -> DeviceInfoResponse {
    DeviceInfoResponse {
        info_version: 1,
        block_size: 4096,
        total_blocks,
        max_request_blocks: 128,
        capabilities: 0,
        read_only: false,
        vendor: "HyperDrive".to_owned(),
        model: "Test".to_owned(),
        serial: "0001".to_owned(),
        firmware: "1.0".to_owned(),
    }
}

fn capacity(total_blocks: u64) -> Capacity {
    Capacity {
        total_blocks,
        allocated_blocks: 0,
        block_size: 4096,
        max_request_blocks: 128,
        capabilities: 0,
    }
}

#[test]
fn handshake_and_device_info_round_trip() {
    let (mut client, mut server) = default_pair();
    let request = client.query_device_info(10).expect("query");
    let server_output = server.on_frame(request.frame, 10).expect("device info");
    let (request_id, parsed) = request_event(&server_output);
    assert_eq!(parsed, ServerRequest::DeviceInfo);
    let response = server
        .respond(
            request_id,
            ResponsePayload::DeviceInfo(device_info(1 << 20)),
            11,
        )
        .expect("respond");
    let client_output = client
        .on_frame(response.frames[0].clone(), 11)
        .expect("device info response");
    assert!(client_output.events.iter().any(|event| matches!(
        event,
        ClientEvent::Response {
            request_id: id,
            response: ResponsePayload::DeviceInfo(_)
        } if *id == request_id
    )));
    assert_eq!(client.capacity_blocks(), Some(1 << 20));
}

#[test]
fn backpressure_is_enforced_by_negotiated_inflight_limit() {
    let server_config = ServerConfig {
        max_inflight: 1,
        ..ServerConfig::default()
    };
    let (mut client, mut server) = open_pair(client_config(), server_config);
    let request = client.begin_read(0, 1, 0, 20).expect("read");
    server.on_frame(request.frame, 20).expect("server read");
    assert!(matches!(
        client.begin_read(1, 1, 0, 21),
        Err(hdp::session::SessionError::Backpressure)
    ));
}

#[test]
fn retransmitted_write_replays_cached_response() {
    let (mut client, mut server) = default_pair();
    let request = client
        .begin_write(0, 1, 0, vec![0xa5; 4096], 100)
        .expect("write");
    let server_output = server.on_frame(request.frame, 100).expect("server write");
    let (request_id, parsed) = request_event(&server_output);
    assert!(matches!(parsed, ServerRequest::BlockWrite(_)));
    let response = server
        .respond(
            request_id,
            ResponsePayload::BlockWrite(BlockWriteResponse {
                lba: 0,
                block_count: 1,
                status: 0,
                journal_sequence: 9,
            }),
            101,
        )
        .expect("respond");
    drop(response);

    let retry = client.poll(200).expect("retry poll");
    assert!(retry.events.iter().any(|event| matches!(
        event,
        ClientEvent::Retrying { request_id: id, .. } if *id == request_id
    )));
    assert_eq!(retry.frames.len(), 1);
    assert!(retry.frames[0].header.flags.contains(Flags::RETRANSMIT));
    let replayed = server
        .on_frame(retry.frames[0].clone(), 200)
        .expect("duplicate write");
    assert!(replayed.events.iter().any(|event| matches!(
        event,
        ServerEvent::DuplicateRequest {
            request_id: id,
            replayed: true,
            ..
        } if *id == request_id
    )));
    assert!(!replayed
        .events
        .iter()
        .any(|event| matches!(event, ServerEvent::Request { .. })));
    let client_output = client
        .on_frame(replayed.frames[0].clone(), 201)
        .expect("write response");
    assert!(client_output.events.iter().any(|event| matches!(
        event,
        ClientEvent::Response {
            request_id: id,
            response: ResponsePayload::BlockWrite(_)
        } if *id == request_id
    )));
}

#[test]
fn large_read_is_reexecuted_when_response_was_not_cached() {
    let server_config = ServerConfig {
        max_cached_response_bytes: 100,
        ..ServerConfig::default()
    };
    let (mut client, mut server) = open_pair(client_config(), server_config);
    let request = client.begin_read(0, 1, 0, 300).expect("read");
    let server_output = server.on_frame(request.frame, 300).expect("server read");
    let (request_id, parsed) = request_event(&server_output);
    assert!(matches!(parsed, ServerRequest::BlockRead(_)));
    let response = server
        .respond(
            request_id,
            ResponsePayload::BlockRead(BlockReadResponse {
                lba: 0,
                block_count: 1,
                status: 0,
                data: vec![0x5a; 4096],
            }),
            301,
        )
        .expect("respond");
    drop(response);

    let retry = client.poll(400).expect("retry poll");
    assert_eq!(retry.frames.len(), 1);
    let repeated = server
        .on_frame(retry.frames[0].clone(), 400)
        .expect("duplicate read");
    assert!(repeated.events.iter().any(|event| matches!(
        event,
        ServerEvent::DuplicateRequest {
            request_id: id,
            replayed: false,
            ..
        } if *id == request_id
    )));
    let (second_id, second_request) = request_event(&repeated);
    assert_eq!(second_id, request_id);
    assert_eq!(second_request, parsed);
    let response = server
        .respond(
            second_id,
            ResponsePayload::BlockRead(BlockReadResponse {
                lba: 0,
                block_count: 1,
                status: 0,
                data: vec![0x5a; 4096],
            }),
            401,
        )
        .expect("respond again");
    let client_output = client
        .on_frame(response.frames[0].clone(), 401)
        .expect("read response");
    assert!(client_output.events.iter().any(|event| matches!(
        event,
        ClientEvent::Response {
            request_id: id,
            response: ResponsePayload::BlockRead(BlockReadResponse { data, .. })
        } if *id == request_id && data.len() == 4096
    )));
}

#[test]
fn conflicting_request_id_is_rejected_without_losing_cached_result() {
    let (mut client, mut server) = default_pair();
    let request = client
        .begin_write(0, 1, 0, vec![0x11; 4096], 500)
        .expect("write");
    let original_frame = request.frame.clone();
    let server_output = server.on_frame(request.frame, 500).expect("server write");
    let (request_id, _) = request_event(&server_output);
    server
        .respond(
            request_id,
            ResponsePayload::BlockWrite(BlockWriteResponse {
                lba: 0,
                block_count: 1,
                status: 0,
                journal_sequence: 1,
            }),
            501,
        )
        .expect("respond");

    let payload = hdp::payload::BlockWrite {
        lba: 0,
        block_count: 1,
        flags: 0,
        data: vec![0x12; 4096],
    }
    .encode()
    .expect("encode");
    let frame = Frame::new(
        MessageType::BlockWrite,
        Flags::REQUEST | Flags::RETRANSMIT,
        request_id,
        client.session_id(),
        original_frame.header.sequence + 1,
        payload,
    )
    .expect("conflict frame");
    let rejected = server.on_frame(frame, 502).expect("reject conflict");
    assert!(rejected.events.iter().any(|event| matches!(
        event,
        ServerEvent::RequestRejected { request_id: id, code }
            if *id == request_id && *code == codes::INVALID_REQUEST
    )));
    assert_eq!(server.state(), SessionState::Active);
}

#[test]
fn cancel_removes_pending_request_and_notifies_client() {
    let (mut client, mut server) = default_pair();
    let request = client.begin_read(2, 2, 0, 600).expect("read");
    let server_output = server.on_frame(request.frame, 600).expect("server read");
    let (target_request_id, _) = request_event(&server_output);
    let cancel = client
        .begin_cancel(target_request_id, 7, 601)
        .expect("cancel");
    let server_output = server.on_frame(cancel.frame, 601).expect("server cancel");
    assert!(server_output.events.iter().any(|event| matches!(
        event,
        ServerEvent::RequestCancelled {
            target_request_id: id,
            reason: 7
        } if *id == target_request_id
    )));
    let client_output = client
        .on_frame(server_output.frames[0].clone(), 602)
        .expect("cancel ack");
    assert!(client_output.events.iter().any(|event| matches!(
        event,
        ClientEvent::Cancelled {
            target_request_id: id,
            status: 0
        } if *id == target_request_id
    )));
    assert_eq!(client.pending_len(), 0);
    assert_eq!(server.pending_len(), 0);
}

#[test]
fn close_handshake_terminates_both_sides() {
    let (mut client, mut server) = default_pair();
    let close = client.begin_close(3, 700).expect("close");
    let server_output = server.on_frame(close.frame, 700).expect("server close");
    assert!(server_output
        .events
        .iter()
        .any(|event| matches!(event, ServerEvent::Closed { reason: 3 })));
    let client_output = client
        .on_frame(server_output.frames[0].clone(), 701)
        .expect("close ack");
    assert!(client_output
        .events
        .iter()
        .any(|event| matches!(event, ClientEvent::Closed { status: 0 })));
    assert_eq!(client.state(), SessionState::Closed);
    assert_eq!(server.state(), SessionState::Closed);
}

#[test]
fn close_timeout_terminates_client_session() {
    let (mut client, _server) = default_pair();
    let close = client.begin_close(3, 1000).expect("close");
    assert_eq!(close.request_id, 3);
    let timed_out = client.poll(6001).expect("close poll");
    assert!(timed_out.events.iter().any(|event| matches!(
        event,
        ClientEvent::TimedOut { request_id } if *request_id == close.request_id
    )));
    assert_eq!(client.state(), SessionState::Closed);
    assert_eq!(client.pending_len(), 0);
}

#[test]
fn closed_session_rejects_replay_with_foreign_session_id() {
    let (mut client, mut server) = default_pair();
    let close = client.begin_close(3, 700).expect("close");
    let server_output = server.on_frame(close.frame.clone(), 700).expect("close");
    client
        .on_frame(server_output.frames[0].clone(), 701)
        .expect("close ack");
    let duplicate = Frame::new(
        MessageType::SessionClose,
        Flags::REQUEST | Flags::RETRANSMIT,
        close.request_id,
        SESSION_ID + 1,
        close.frame.header.sequence + 1,
        close.frame.payload.clone(),
    )
    .expect("duplicate close");
    assert!(matches!(
        server.on_frame(duplicate, 702),
        Err(hdp::session::SessionError::UnexpectedSessionId { .. })
    ));
    assert_eq!(server.state(), SessionState::Closed);
}

#[test]
fn reset_rejected_for_unsatisfied_committed_sequence() {
    let (mut client, mut server) = default_pair();
    client.on_transport_lost(800).expect("client loss");
    server.on_transport_lost(800).expect("server loss");
    let reset = client.begin_reset(5, 801).expect("reset");
    let server_output = server.on_frame(reset.frame, 801).expect("server reset");
    assert!(server_output.events.iter().any(|event| matches!(
        event,
        ServerEvent::ResetRejected {
            client_sequence: 5,
            server_sequence: 0
        }
    )));
    let client_output = client
        .on_frame(server_output.frames[0].clone(), 802)
        .expect("reset rejection");
    assert!(client_output.events.iter().any(|event| matches!(
        event,
        ClientEvent::ResetRejected { status } if *status == codes::INTEGRITY_ERROR
    )));
    assert_eq!(client.state(), SessionState::Failed);
    assert_eq!(server.state(), SessionState::Failed);
}

#[test]
fn transport_loss_and_reset_resume_session() {
    let (mut client, mut server) = default_pair();
    let request = client.begin_read(0, 1, 0, 800).expect("read");
    server.on_frame(request.frame, 800).expect("server read");
    let client_loss = client.on_transport_lost(900).expect("client loss");
    assert!(client_loss.events.iter().any(|event| matches!(
        event,
        ClientEvent::Suspended {
            reason: SuspendReason::TransportLost
        }
    )));
    let server_loss = server.on_transport_lost(900).expect("server loss");
    assert!(server_loss
        .events
        .iter()
        .any(|event| matches!(event, ServerEvent::TransportLost)));
    assert_eq!(client.state(), SessionState::Suspended);
    assert_eq!(server.state(), SessionState::Suspended);
    assert_eq!(server.pending_len(), 0);

    let reset = client.begin_reset(0, 901).expect("reset");
    let server_output = server.on_frame(reset.frame, 901).expect("server reset");
    assert!(server_output.events.iter().any(|event| matches!(
        event,
        ServerEvent::ResetComplete {
            last_committed_sequence: 0
        }
    )));
    let client_output = client
        .on_frame(server_output.frames[0].clone(), 902)
        .expect("reset ack");
    assert!(client_output.events.iter().any(|event| matches!(
        event,
        ClientEvent::ResetComplete {
            last_committed_sequence: 0
        }
    )));
    assert_eq!(client.state(), SessionState::Active);
    assert_eq!(server.state(), SessionState::Active);

    let request = client.query_capacity(903).expect("capacity");
    let server_output = server
        .on_frame(request.frame, 903)
        .expect("server capacity");
    let (request_id, parsed) = request_event(&server_output);
    assert_eq!(parsed, ServerRequest::GetCapacity);
    let response = server
        .respond(
            request_id,
            ResponsePayload::Capacity(capacity(1 << 20)),
            904,
        )
        .expect("respond");
    let client_output = client
        .on_frame(response.frames[0].clone(), 904)
        .expect("capacity response");
    assert!(client_output.events.iter().any(|event| matches!(
        event,
        ClientEvent::Response {
            response: ResponsePayload::Capacity(_),
            ..
        }
    )));
}

#[test]
fn idle_timeout_disconnects_client() {
    let server_config = ServerConfig {
        timeouts: Timeouts {
            idle_session_ms: 100,
            ..Timeouts::default()
        },
        ..ServerConfig::default()
    };
    let (mut client, mut server) = open_pair(client_config(), server_config);
    assert!(server.poll(99).expect("early poll").frames.is_empty());
    let server_output = server.poll(100).expect("idle poll");
    assert!(server_output
        .events
        .iter()
        .any(|event| matches!(event, ServerEvent::IdleTimedOut)));
    let client_output = client
        .on_frame(server_output.frames[0].clone(), 100)
        .expect("disconnect");
    assert!(client_output.events.iter().any(|event| matches!(
        event,
        ClientEvent::Disconnected { reason }
            if *reason == hdp::session::REASON_IDLE_TIMEOUT
    )));
    assert_eq!(client.state(), SessionState::Closed);
    assert_eq!(server.state(), SessionState::Closed);
}

#[test]
fn out_of_range_read_returns_error_and_keeps_session_active() {
    let server_config = ServerConfig {
        total_blocks: 1024,
        ..ServerConfig::default()
    };
    let (mut client, mut server) = open_pair(client_config(), server_config);
    let request = client.begin_read(1024, 1, 0, 1000).expect("read");
    let server_output = server.on_frame(request.frame, 1000).expect("server read");
    assert!(server_output.events.iter().any(|event| matches!(
        event,
        ServerEvent::RequestRejected { code, .. } if *code == codes::OUT_OF_RANGE
    )));
    let client_output = client
        .on_frame(server_output.frames[0].clone(), 1001)
        .expect("read error");
    assert!(client_output.events.iter().any(|event| matches!(
        event,
        ClientEvent::ErrorResponse { error, .. } if error.code == codes::OUT_OF_RANGE
    )));
    assert_eq!(client.state(), SessionState::Active);
    assert_eq!(server.state(), SessionState::Active);

    let request = client.query_capacity(1002).expect("capacity");
    let server_output = server.on_frame(request.frame, 1002).expect("capacity");
    let (request_id, _) = request_event(&server_output);
    let response = server
        .respond(request_id, ResponsePayload::Capacity(capacity(1024)), 1003)
        .expect("respond");
    client
        .on_frame(response.frames[0].clone(), 1003)
        .expect("capacity response");
    assert_eq!(client.capacity_blocks(), Some(1024));
}

#[test]
fn transient_error_is_retried_and_reaches_storage_again() {
    let (mut client, mut server) = default_pair();
    let request = client.begin_read(0, 1, 0, 1200).expect("read");
    let server_output = server.on_frame(request.frame, 1200).expect("server read");
    let (request_id, _) = request_event(&server_output);
    let busy = server
        .respond_error(request_id, codes::BUSY, 50, 0, "busy", 1201)
        .expect("busy response");
    let client_output = client.on_frame(busy.frames[0].clone(), 1201).expect("busy");
    assert!(client_output.events.iter().any(|event| matches!(
        event,
        ClientEvent::Retrying { request_id: id, .. } if *id == request_id
    )));
    assert_eq!(client.pending_len(), 1);
    let retry = client.poll(1251).expect("retry poll");
    assert_eq!(retry.frames.len(), 1);
    let repeated = server
        .on_frame(retry.frames[0].clone(), 1251)
        .expect("server retry");
    let (repeated_id, _) = request_event(&repeated);
    assert_eq!(repeated_id, request_id);
}

#[test]
fn unanswered_heartbeat_suspends_client() {
    let mut config = client_config();
    config.timeouts = Timeouts {
        heartbeat_interval_ms: 100,
        heartbeat_timeout_ms: 200,
        ..config.timeouts
    };
    let (mut client, _server) = open_pair(config, ServerConfig::default());
    let heartbeat = client.poll(100).expect("heartbeat poll");
    assert_eq!(heartbeat.frames.len(), 1);
    let timed_out = client.poll(300).expect("heartbeat timeout");
    assert!(timed_out.events.iter().any(|event| matches!(
        event,
        ClientEvent::Suspended {
            reason: SuspendReason::HeartbeatTimeout
        }
    )));
    assert_eq!(client.state(), SessionState::Suspended);
    assert_eq!(client.pending_len(), 0);
}

#[test]
fn heartbeat_round_trip() {
    let mut config = client_config();
    config.timeouts = Timeouts {
        heartbeat_interval_ms: 1000,
        heartbeat_timeout_ms: 3000,
        ..config.timeouts
    };
    let (mut client, mut server) = open_pair(config, ServerConfig::default());
    assert!(client.poll(999).expect("early poll").frames.is_empty());
    let heartbeat = client.poll(1000).expect("heartbeat poll");
    assert_eq!(heartbeat.frames.len(), 1);
    assert_eq!(
        heartbeat.frames[0].header.message_type,
        MessageType::Heartbeat
    );
    let server_output = server
        .on_frame(heartbeat.frames[0].clone(), 1000)
        .expect("server heartbeat");
    let client_output = client
        .on_frame(server_output.frames[0].clone(), 1001)
        .expect("heartbeat ack");
    assert!(client_output
        .events
        .iter()
        .any(|event| matches!(event, ClientEvent::HeartbeatAck { .. })));
    assert_eq!(client.pending_len(), 0);
}

#[test]
fn fragmented_request_is_reassembled_before_execution() {
    let (mut client, mut server) = default_pair();
    let request = client
        .begin_write(0, 1, 0, vec![0xa5; 4096], 1000)
        .expect("write");
    let request_id = request.request_id;
    let payload = request.frame.payload;
    let first_sequence = request.frame.header.sequence;
    assert!(payload.len() > 4096);
    let splits = [(0, 1000), (1000, 3000), (3000, payload.len())];

    for (index, (start, end)) in splits.into_iter().enumerate() {
        let is_last = index + 1 == splits.len();
        let flags = if is_last {
            Flags::REQUEST
        } else {
            Flags::REQUEST | Flags::PARTIAL
        };
        let fragment = Frame::new(
            MessageType::BlockWrite,
            flags,
            request_id,
            client.session_id(),
            first_sequence + index as u64,
            payload[start..end].to_vec(),
        )
        .expect("fragment");
        let output = server
            .on_frame(fragment, 1001 + index as u64)
            .expect("fragment accepted");
        if is_last {
            let (parsed_id, parsed) = request_event(&output);
            assert_eq!(parsed_id, request_id);
            let ServerRequest::BlockWrite(write) = parsed else {
                panic!("expected BlockWrite request");
            };
            assert_eq!(write.data, vec![0xa5; 4096]);
        } else {
            assert!(output.events.is_empty());
            assert!(output.frames.is_empty());
            assert_eq!(server.pending_len(), 0);
        }
    }
    assert_eq!(server.state(), SessionState::Active);
    assert_eq!(server.pending_len(), 1);

    let response = server
        .respond(
            request_id,
            ResponsePayload::BlockWrite(BlockWriteResponse {
                lba: 0,
                block_count: 1,
                status: 0,
                journal_sequence: 4,
            }),
            1010,
        )
        .expect("respond");
    assert_eq!(response.frames.len(), 1);
    let client_output = client
        .on_frame(response.frames[0].clone(), 1011)
        .expect("write response");
    assert!(client_output.events.iter().any(|event| matches!(
        event,
        ClientEvent::Response {
            request_id: id,
            response: ResponsePayload::BlockWrite(_)
        } if *id == request_id
    )));
}

#[test]
fn concurrent_fragmented_requests_are_reassembled() {
    let (mut client, mut server) = default_pair();
    let first_request = client
        .begin_write(0, 1, 0, vec![0xa5; 4096], 1500)
        .expect("first write");
    let second_request = client
        .begin_write(1, 1, 0, vec![0x3c; 4096], 1510)
        .expect("second write");
    assert_eq!(
        second_request.frame.header.sequence,
        first_request.frame.header.sequence + 1
    );

    let first_payload = first_request.frame.payload.clone();
    let second_payload = second_request.frame.payload.clone();
    let first_first = Frame::new(
        MessageType::BlockWrite,
        Flags::REQUEST | Flags::PARTIAL,
        first_request.request_id,
        client.session_id(),
        first_request.frame.header.sequence,
        first_payload[..1000].to_vec(),
    )
    .expect("first first fragment");
    let second_first = Frame::new(
        MessageType::BlockWrite,
        Flags::REQUEST | Flags::PARTIAL,
        second_request.request_id,
        client.session_id(),
        second_request.frame.header.sequence,
        second_payload[..1000].to_vec(),
    )
    .expect("second first fragment");
    let first_final = Frame::new(
        MessageType::BlockWrite,
        Flags::REQUEST,
        first_request.request_id,
        client.session_id(),
        first_request.frame.header.sequence + 2,
        first_payload[1000..].to_vec(),
    )
    .expect("first final fragment");
    let second_final = Frame::new(
        MessageType::BlockWrite,
        Flags::REQUEST,
        second_request.request_id,
        client.session_id(),
        second_request.frame.header.sequence + 2,
        second_payload[1000..].to_vec(),
    )
    .expect("second final fragment");

    assert!(server
        .on_frame(first_first, 1501)
        .expect("first first fragment")
        .events
        .is_empty());
    assert!(server
        .on_frame(second_first, 1511)
        .expect("second first fragment")
        .events
        .is_empty());
    assert_eq!(server.pending_len(), 0);

    let first_output = server
        .on_frame(first_final, 1502)
        .expect("first final fragment");
    let (first_parsed_id, first_parsed) = request_event(&first_output);
    assert_eq!(first_parsed_id, first_request.request_id);
    assert!(matches!(first_parsed, ServerRequest::BlockWrite(_)));
    assert_eq!(server.pending_len(), 1);

    let second_output = server
        .on_frame(second_final, 1512)
        .expect("second final fragment");
    let (second_parsed_id, second_parsed) = request_event(&second_output);
    assert_eq!(second_parsed_id, second_request.request_id);
    assert!(matches!(second_parsed, ServerRequest::BlockWrite(_)));
    assert_eq!(server.pending_len(), 2);
}

#[test]
fn fragmented_response_is_reassembled_by_client() {
    let client_config = ClientConfig {
        offered_max_payload: 540,
        ..client_config()
    };
    let server_config = ServerConfig {
        block_size: 512,
        offered_max_payload: 540,
        total_blocks: 1024,
        max_request_blocks: 1,
        ..ServerConfig::default()
    };
    let (mut client, mut server) = open_pair(client_config, server_config);
    assert_eq!(client.limits().expect("limits").max_payload, 540);

    let query = client.query_device_info(1100).expect("query");
    let server_output = server.on_frame(query.frame, 1100).expect("query accepted");
    let (request_id, parsed) = request_event(&server_output);
    assert_eq!(parsed, ServerRequest::DeviceInfo);

    let long = "x".repeat(128);
    let oversized = server
        .respond(
            request_id,
            ResponsePayload::DeviceInfo(DeviceInfoResponse {
                info_version: 1,
                block_size: 512,
                total_blocks: 1024,
                max_request_blocks: 1,
                capabilities: 0,
                read_only: false,
                vendor: long.clone(),
                model: long.clone(),
                serial: long.clone(),
                firmware: long,
            }),
            1101,
        )
        .expect_err("server must not fragment oversized responses");
    assert!(matches!(
        oversized,
        hdp::session::SessionError::LimitExceeded {
            field: "logical payload",
            max: 540,
            ..
        }
    ));
    assert_eq!(server.pending_len(), 1);

    let encoded = DeviceInfoResponse {
        info_version: 1,
        block_size: 512,
        total_blocks: 1024,
        max_request_blocks: 1,
        capabilities: 0,
        read_only: false,
        vendor: "HyperDrive".to_owned(),
        model: "Test".to_owned(),
        serial: "0001".to_owned(),
        firmware: "1.0".to_owned(),
    }
    .encode()
    .expect("device info payload");
    assert!(encoded.len() <= 540);
    let split = encoded.len() / 2;
    let first_fragment = Frame::new(
        MessageType::DeviceInfoResponse,
        Flags::RESPONSE | Flags::PARTIAL,
        request_id,
        SESSION_ID,
        3,
        encoded[..split].to_vec(),
    )
    .expect("first fragment");
    let final_fragment = Frame::new(
        MessageType::DeviceInfoResponse,
        Flags::RESPONSE,
        request_id,
        SESSION_ID,
        4,
        encoded[split..].to_vec(),
    )
    .expect("final fragment");

    let first = client
        .on_frame(first_fragment, 1102)
        .expect("first fragment");
    assert!(first.events.is_empty());
    let second = client
        .on_frame(final_fragment, 1103)
        .expect("final fragment");
    assert!(second.events.iter().any(|event| matches!(
        event,
        ClientEvent::Response {
            request_id: id,
            response: ResponsePayload::DeviceInfo(_)
        } if *id == request_id
    )));
    assert_eq!(client.capacity_blocks(), Some(1024));
}

#[test]
fn fragment_payload_above_negotiated_max_is_rejected() {
    let client_config = ClientConfig {
        offered_max_payload: 540,
        ..client_config()
    };
    let server_config = ServerConfig {
        block_size: 512,
        offered_max_payload: 540,
        total_blocks: 1024,
        max_request_blocks: 1,
        ..ServerConfig::default()
    };
    let (client, mut server) = open_pair(client_config, server_config);
    let frame = Frame::new(
        MessageType::BlockWrite,
        Flags::REQUEST | Flags::PARTIAL,
        999,
        client.session_id(),
        1,
        vec![0; 541],
    )
    .expect("oversized frame");
    assert!(matches!(
        server.on_frame(frame, 0),
        Err(hdp::session::SessionError::LimitExceeded { .. })
    ));
    assert_eq!(server.state(), SessionState::Failed);
}

#[test]
fn mismatched_fragment_metadata_fails_the_session() {
    let (mut client, mut server) = default_pair();
    let request = client
        .begin_write(0, 1, 0, vec![0x5a; 4096], 1200)
        .expect("write");
    let payload = request.frame.payload;
    let first_sequence = request.frame.header.sequence;
    let first = Frame::new(
        MessageType::BlockWrite,
        Flags::REQUEST | Flags::PARTIAL,
        request.request_id,
        client.session_id(),
        first_sequence,
        payload[..100].to_vec(),
    )
    .expect("first fragment");
    assert!(server.on_frame(first, 1201).is_ok());

    let mismatched = Frame::new(
        MessageType::BlockRead,
        Flags::REQUEST,
        request.request_id,
        client.session_id(),
        first_sequence + 1,
        payload[100..].to_vec(),
    )
    .expect("mismatched final fragment");
    assert!(matches!(
        server.on_frame(mismatched, 1202),
        Err(hdp::session::SessionError::FragmentMismatch(_))
    ));
    assert_eq!(server.state(), SessionState::Failed);
    assert_eq!(server.pending_len(), 0);
}

#[test]
fn incomplete_fragment_times_out_without_failing_session() {
    let (mut client, mut server) = default_pair();
    let request = client
        .begin_write(0, 1, 0, vec![0x24; 4096], 1300)
        .expect("write");
    let request_id = request.request_id;
    let first_sequence = request.frame.header.sequence;
    let first = Frame::new(
        MessageType::BlockWrite,
        Flags::REQUEST | Flags::PARTIAL,
        request_id,
        client.session_id(),
        first_sequence,
        request.frame.payload[..256].to_vec(),
    )
    .expect("first fragment");
    let output = server.on_frame(first, 1300).expect("fragment accepted");
    assert!(output.events.is_empty());

    let early = server
        .poll(1300 + FRAGMENT_TIMEOUT_MS - 1)
        .expect("early poll");
    assert!(!early
        .events
        .iter()
        .any(|event| matches!(event, ServerEvent::FragmentTimedOut { .. })));
    let expired = server
        .poll(1300 + FRAGMENT_TIMEOUT_MS)
        .expect("expiry poll");
    assert!(expired.events.iter().any(|event| matches!(
        event,
        ServerEvent::FragmentTimedOut { request_id: id } if *id == request_id
    )));
    assert_eq!(server.state(), SessionState::Active);
    assert_eq!(server.pending_len(), 0);

    let next = client
        .begin_write(1, 1, 0, vec![0x42; 4096], 14_000)
        .expect("next write");
    let output = server
        .on_frame(next.frame, 14_000)
        .expect("fresh unfragmented request after timeout");
    let (parsed_id, parsed) = request_event(&output);
    assert_eq!(parsed_id, next.request_id);
    assert!(matches!(parsed, ServerRequest::BlockWrite(_)));
}

#[test]
fn auth_pairing_hmac_round_trip() {
    let (client, server) = open_pair_with_auth(
        ClientAuth::pairing_hmac([0x33; 32]),
        ServerAuth::pairing_hmac([0x33; 32], [0x44; 32]),
    );
    assert_eq!(client.state(), SessionState::Active);
    assert_eq!(server.state(), SessionState::Active);
}

#[test]
fn auth_tls_exporter_round_trip() {
    let (client, server) = open_pair_with_auth(
        ClientAuth::tls_exporter([0x55; 32]),
        ServerAuth::tls_exporter([0x55; 32], [0x66; 32]),
    );
    assert_eq!(client.state(), SessionState::Active);
    assert_eq!(server.state(), SessionState::Active);
}

#[test]
fn auth_wrong_key_is_rejected() {
    let mut client = ClientSession::new(client_config())
        .expect("client config")
        .with_auth(ClientAuth::pairing_hmac([0x33; 32]));
    let mut server = ServerSession::new(ServerConfig::default(), [0x22; 16], SESSION_ID)
        .expect("server config")
        .with_auth(ServerAuth::pairing_hmac([0x34; 32], [0x44; 32]));
    let hello = client.start([0x11; 16], 0).expect("start");
    let hello_out = server.on_frame(hello.frames[0].clone(), 0).expect("hello");
    let _ = client
        .on_frame(hello_out.frames[0].clone(), 0)
        .expect("hello ack");
    let auth_open = client
        .on_frame(hello_out.frames[1].clone(), 0)
        .expect("auth challenge");
    let auth_out = server
        .on_frame(auth_open.frames[0].clone(), 0)
        .expect("auth failure");
    assert!(auth_out
        .events
        .iter()
        .any(|event| matches!(event, ServerEvent::AuthFailed { .. })));
    assert_eq!(server.state(), SessionState::Failed);
    assert_eq!(auth_out.frames.len(), 1);
    assert_eq!(auth_out.frames[0].header.message_type, MessageType::Error);
    let client_out = client
        .on_frame(auth_out.frames[0].clone(), 0)
        .expect("auth error");
    assert!(client_out
        .events
        .iter()
        .any(|event| matches!(event, ClientEvent::AuthFailed { .. })));
    assert_eq!(client.state(), SessionState::Failed);
}

#[test]
fn auth_required_by_server_fails_client_without_auth() {
    let mut client = ClientSession::new(client_config()).expect("client config");
    let mut server = ServerSession::new(ServerConfig::default(), [0x22; 16], SESSION_ID)
        .expect("server config")
        .with_auth(ServerAuth::pairing_hmac([0x33; 32], [0x44; 32]));
    let hello = client.start([0x11; 16], 0).expect("start");
    let hello_out = server.on_frame(hello.frames[0].clone(), 0).expect("hello");
    assert_eq!(hello_out.frames.len(), 1);
    assert_eq!(hello_out.frames[0].header.message_type, MessageType::Error);
    assert_eq!(hello_out.frames[0].header.session_id, 0);
    assert!(hello_out
        .events
        .iter()
        .any(|event| matches!(event, ServerEvent::HelloReceived { .. })));
    assert!(hello_out
        .events
        .iter()
        .any(|event| matches!(event, ServerEvent::AuthFailed { .. })));
    assert_eq!(server.state(), SessionState::Failed);
    let client_out = client
        .on_frame(hello_out.frames[0].clone(), 0)
        .expect("hello error");
    assert!(client_out.events.iter().any(|event| matches!(
        event,
        ClientEvent::HandshakeRejected { error } if error.code == codes::UNAUTHENTICATED
    )));
    assert_eq!(client.state(), SessionState::Failed);
    assert!(client_out.frames.is_empty());
}

#[test]
fn auth_method_mismatch_is_rejected() {
    let mut client = ClientSession::new(client_config())
        .expect("client config")
        .with_auth(ClientAuth::pairing_hmac([0x33; 32]));
    let mut server = ServerSession::new(ServerConfig::default(), [0x22; 16], SESSION_ID)
        .expect("server config")
        .with_auth(ServerAuth::tls_exporter([0x33; 32], [0x44; 32]));
    let hello = client.start([0x11; 16], 0).expect("start");
    let hello_out = server.on_frame(hello.frames[0].clone(), 0).expect("hello");
    assert_eq!(hello_out.frames.len(), 1);
    assert_eq!(hello_out.frames[0].header.message_type, MessageType::Error);
    assert!(hello_out
        .events
        .iter()
        .any(|event| matches!(event, ServerEvent::AuthFailed { .. })));
    assert_eq!(server.state(), SessionState::Failed);
    let client_out = client
        .on_frame(hello_out.frames[0].clone(), 0)
        .expect("hello error");
    assert!(client_out.events.iter().any(|event| matches!(
        event,
        ClientEvent::HandshakeRejected { error } if error.code == codes::UNAUTHENTICATED
    )));
    assert_eq!(client.state(), SessionState::Failed);
}

#[test]
fn auth_challenge_replay_resends_proof_and_session_open() {
    let mut client = ClientSession::new(client_config())
        .expect("client config")
        .with_auth(ClientAuth::pairing_hmac([0x33; 32]));
    let mut server = ServerSession::new(ServerConfig::default(), [0x22; 16], SESSION_ID)
        .expect("server config")
        .with_auth(ServerAuth::pairing_hmac([0x33; 32], [0x44; 32]));
    let hello = client.start([0x11; 16], 0).expect("start");
    let hello_out = server.on_frame(hello.frames[0].clone(), 0).expect("hello");
    let challenge = hello_out.frames[1].clone();
    let _ = client
        .on_frame(hello_out.frames[0].clone(), 0)
        .expect("hello ack");
    let first = client
        .on_frame(challenge.clone(), 0)
        .expect("first challenge");
    assert_eq!(first.frames.len(), 2);
    assert_eq!(first.frames[0].header.flags, Flags::REQUEST);
    assert_eq!(first.frames[1].header.flags, Flags::REQUEST);
    let auth_request_id = first.frames[0].header.request_id;
    let open_request_id = first.frames[1].header.request_id;
    let replay = client.on_frame(challenge, 0).expect("replayed challenge");
    assert_eq!(replay.frames.len(), 2);
    assert_eq!(
        replay.frames[0].header.message_type,
        MessageType::AuthResponse
    );
    assert_eq!(
        replay.frames[1].header.message_type,
        MessageType::SessionOpen
    );
    assert_eq!(replay.frames[0].header.request_id, auth_request_id);
    assert_eq!(replay.frames[1].header.request_id, open_request_id);
    assert_eq!(
        replay.frames[0].header.flags,
        Flags::REQUEST | Flags::RETRANSMIT
    );
    assert_eq!(
        replay.frames[1].header.flags,
        Flags::REQUEST | Flags::RETRANSMIT
    );
    assert_eq!(replay.frames[0].payload, first.frames[0].payload);
    assert_eq!(replay.frames[1].payload, first.frames[1].payload);
    assert!(replay.frames[0].header.sequence > first.frames[1].header.sequence);
    let auth_out = server
        .on_frame(replay.frames[0].clone(), 0)
        .expect("replayed auth response");
    assert!(auth_out
        .events
        .iter()
        .any(|event| matches!(event, ServerEvent::Authenticated { .. })));
    let open_out = server
        .on_frame(replay.frames[1].clone(), 0)
        .expect("replayed session open");
    assert!(open_out
        .events
        .iter()
        .any(|event| matches!(event, ServerEvent::Opened { .. })));
    assert_eq!(server.state(), SessionState::Active);
}

#[test]
fn auth_challenge_timeout_fails_client() {
    let mut config = client_config();
    config.timeouts.auth_ms = 100;
    let mut client = ClientSession::new(config)
        .expect("client config")
        .with_auth(ClientAuth::pairing_hmac([0x33; 32]));
    let mut server = ServerSession::new(ServerConfig::default(), [0x22; 16], SESSION_ID)
        .expect("server config")
        .with_auth(ServerAuth::pairing_hmac([0x33; 32], [0x44; 32]));
    let hello = client.start([0x11; 16], 0).expect("start");
    let hello_out = server.on_frame(hello.frames[0].clone(), 0).expect("hello");
    let _ = client
        .on_frame(hello_out.frames[0].clone(), 0)
        .expect("hello ack");
    assert_eq!(client.state(), SessionState::AuthPending);
    let timed_out = client.poll(100).expect("auth timeout");
    assert!(timed_out
        .events
        .iter()
        .any(|event| matches!(event, ClientEvent::AuthTimedOut)));
    assert_eq!(client.state(), SessionState::Failed);
}

#[test]
fn busy_write_response_retry_is_accepted_not_rejected_as_expired() {
    let (mut client, mut server) = default_pair();
    let write = client
        .begin_write(0, 1, 0, vec![0x5a; 4096], 100)
        .expect("write");
    let request_id = write.request_id;
    let output = server.on_frame(write.frame, 100).expect("server write");
    assert!(output.events.iter().any(|event| matches!(
        event,
        ServerEvent::Request { request_id: id, .. } if *id == request_id
    )));

    let busy = server
        .respond_error(request_id, codes::BUSY, 50, 0, "busy", 101)
        .expect("busy response");
    let client_output = client.on_frame(busy.frames[0].clone(), 101).expect("busy");
    assert!(client_output.events.iter().any(|event| matches!(
        event,
        ClientEvent::Retrying { request_id: id, .. } if *id == request_id
    )));

    let retry = client.poll(151).expect("retry poll");
    assert_eq!(retry.frames.len(), 1);
    let retried = server
        .on_frame(retry.frames[0].clone(), 151)
        .expect("retried write");
    assert!(retried.events.iter().any(|event| matches!(
        event,
        ServerEvent::Request { request_id: id, .. } if *id == request_id
    )));
    assert!(!retried.events.iter().any(|event| matches!(
        event,
        ServerEvent::RequestRejected { request_id: id, .. } if *id == request_id
    )));

    server
        .respond(
            request_id,
            ResponsePayload::BlockWrite(BlockWriteResponse {
                lba: 0,
                block_count: 1,
                status: 0,
                journal_sequence: 1,
            }),
            152,
        )
        .expect("write completion");
    assert_eq!(server.dedup_cache_len(), 1);
}

#[test]
fn pinned_duplicate_cache_enforces_count_limit_and_backpressures_writes() {
    let server_config = ServerConfig {
        duplicate_capacity: 1,
        duplicate_window_ms: 200,
        ..ServerConfig::default()
    };
    let mut cconfig = client_config();
    cconfig.timeouts.max_retries = 10;
    let (mut client, mut server) = open_pair(cconfig, server_config);

    let first = client
        .begin_write(0, 1, 0, vec![0x11; 4096], 100)
        .expect("first write");
    let first_id = first.request_id;
    server
        .on_frame(first.frame, 100)
        .expect("first write accepted");

    let second = client
        .begin_write(1, 1, 0, vec![0x22; 4096], 101)
        .expect("second write");
    let second_id = second.request_id;
    let rejected = server
        .on_frame(second.frame, 101)
        .expect("second write rejected");
    assert!(rejected.events.iter().any(|event| matches!(
        event,
        ServerEvent::RequestRejected { request_id: id, code: codes::BUSY } if *id == second_id
    )));
    assert_eq!(server.dedup_cache_len(), 0);
    client
        .on_frame(rejected.frames[0].clone(), 101)
        .expect("busy response");

    let first_response = server
        .respond(
            first_id,
            ResponsePayload::BlockWrite(BlockWriteResponse {
                lba: 0,
                block_count: 1,
                status: 0,
                journal_sequence: 1,
            }),
            102,
        )
        .expect("first completion");
    client
        .on_frame(first_response.frames[0].clone(), 102)
        .expect("first response at client");
    assert_eq!(server.dedup_cache_len(), 1);

    // The single cache slot is pinned by the completed write, so a retry is
    // still refused with BUSY instead of exceeding duplicate_capacity.
    let retry = client.poll(201).expect("retry poll");
    assert_eq!(retry.frames.len(), 1);
    let rejected = server
        .on_frame(retry.frames[0].clone(), 201)
        .expect("retry rejected");
    assert!(rejected.events.iter().any(|event| matches!(
        event,
        ServerEvent::RequestRejected { request_id: id, code: codes::BUSY } if *id == second_id
    )));
    client
        .on_frame(rejected.frames[0].clone(), 201)
        .expect("busy response");
    assert_eq!(server.dedup_cache_len(), 1);

    // Once the pinned entry expires, the same write retry is accepted: BUSY
    // backpressure must never poison the request ID as an expired duplicate.
    let retry = client.poll(305).expect("late retry poll");
    assert_eq!(retry.frames.len(), 1);
    let accepted = server
        .on_frame(retry.frames[0].clone(), 305)
        .expect("late retry");
    assert!(accepted.events.iter().any(|event| matches!(
        event,
        ServerEvent::Request { request_id: id, .. } if *id == second_id
    )));
    assert_eq!(server.dedup_cache_len(), 0);

    server
        .respond(
            second_id,
            ResponsePayload::BlockWrite(BlockWriteResponse {
                lba: 1,
                block_count: 1,
                status: 0,
                journal_sequence: 2,
            }),
            306,
        )
        .expect("second completion");
    assert_eq!(server.dedup_cache_len(), 1);
    assert!(server.dedup_cache_len() <= 1);
}

#[test]
fn pinned_duplicate_cache_enforces_byte_limit() {
    let server_config = ServerConfig {
        duplicate_capacity: 64,
        duplicate_cache_bytes: 128,
        max_cached_response_bytes: 128,
        ..ServerConfig::default()
    };
    let (mut client, mut server) = open_pair(client_config(), server_config);

    let first = client
        .begin_write(0, 1, 0, vec![0x11; 4096], 100)
        .expect("first write");
    let first_id = first.request_id;
    server
        .on_frame(first.frame, 100)
        .expect("first write accepted");
    let second = client
        .begin_write(1, 1, 0, vec![0x22; 4096], 101)
        .expect("second write");
    let second_id = second.request_id;
    server
        .on_frame(second.frame, 101)
        .expect("second write accepted");
    let third = client
        .begin_write(2, 1, 0, vec![0x33; 4096], 102)
        .expect("third write");
    let third_id = third.request_id;
    let rejected = server
        .on_frame(third.frame, 102)
        .expect("third write rejected");
    assert!(rejected.events.iter().any(|event| matches!(
        event,
        ServerEvent::RequestRejected { request_id: id, code: codes::BUSY } if *id == third_id
    )));
    client
        .on_frame(rejected.frames[0].clone(), 102)
        .expect("busy response");
    assert!(server.dedup_cache_bytes() <= 128);

    for (id, lba, now_ms) in [(first_id, 0, 103), (second_id, 1, 104)] {
        let response = server
            .respond(
                id,
                ResponsePayload::BlockWrite(BlockWriteResponse {
                    lba,
                    block_count: 1,
                    status: 0,
                    journal_sequence: id,
                }),
                now_ms,
            )
            .expect("write completion");
        client
            .on_frame(response.frames[0].clone(), now_ms)
            .expect("write response at client");
        assert!(server.dedup_cache_bytes() <= 128);
    }
    assert_eq!(server.dedup_cache_len(), 2);

    // Two cached responses plus the reservation for one more write fit in
    // 128 bytes, so the retry is accepted without waiting for expiry.
    let retry = client.poll(202).expect("retry poll");
    assert_eq!(retry.frames.len(), 1);
    let accepted = server
        .on_frame(retry.frames[0].clone(), 202)
        .expect("retried write");
    assert!(accepted.events.iter().any(|event| matches!(
        event,
        ServerEvent::Request { request_id: id, .. } if *id == third_id
    )));
    server
        .respond(
            third_id,
            ResponsePayload::BlockWrite(BlockWriteResponse {
                lba: 2,
                block_count: 1,
                status: 0,
                journal_sequence: 3,
            }),
            203,
        )
        .expect("third completion");
    assert!(server.dedup_cache_bytes() <= 128);
    assert!(server.dedup_cache_len() <= 64);
}

#[test]
fn auth_response_timeout_closes_server() {
    let mut config = ServerConfig::default();
    config.timeouts.auth_ms = 100;
    let mut server = ServerSession::new(config, [0x22; 16], SESSION_ID)
        .expect("server config")
        .with_auth(ServerAuth::pairing_hmac([0x33; 32], [0x44; 32]));
    let mut client = ClientSession::new(client_config())
        .expect("client config")
        .with_auth(ClientAuth::pairing_hmac([0x33; 32]));
    let hello = client.start([0x11; 16], 0).expect("start");
    let _ = server.on_frame(hello.frames[0].clone(), 0).expect("hello");
    assert_eq!(server.state(), SessionState::AuthSent);
    let timed_out = server.poll(100).expect("auth timeout");
    assert!(timed_out
        .events
        .iter()
        .any(|event| matches!(event, ServerEvent::AuthTimedOut)));
    assert_eq!(server.state(), SessionState::Closed);
    assert_eq!(timed_out.frames.len(), 1);
    assert_eq!(
        timed_out.frames[0].header.message_type,
        MessageType::Disconnect
    );
}

fn error_payload_for_test(code: u32) -> ErrorPayload {
    ErrorPayload {
        code,
        severity: severity::RECOVERABLE,
        retry_after_ms: 0,
        detail: 0,
        message: "handshake failed".to_owned(),
    }
}

#[test]
fn handshake_error_in_hello_sent_emits_handshake_rejected() {
    let mut client = ClientSession::new(client_config()).expect("client config");
    let hello = client.start([0x11; 16], 0).expect("start");
    let hello_request_id = hello.frames[0].header.request_id;
    let error = error_payload_for_test(codes::INVALID_REQUEST);
    let frame = Frame::new(
        MessageType::Error,
        Flags::RESPONSE,
        hello_request_id,
        0,
        1,
        error.encode().expect("error payload"),
    )
    .expect("error frame");
    let output = client.on_frame(frame, 1).expect("handshake error");
    assert!(output.events.iter().any(|event| matches!(
        event,
        ClientEvent::HandshakeRejected { error } if error.code == codes::INVALID_REQUEST
    )));
    assert!(output.frames.is_empty());
    assert_eq!(client.state(), SessionState::Failed);
}

#[test]
fn handshake_error_with_wrong_request_id_fails_client() {
    let mut client = ClientSession::new(client_config()).expect("client config");
    let hello = client.start([0x11; 16], 0).expect("start");
    let hello_request_id = hello.frames[0].header.request_id;
    let error = error_payload_for_test(codes::INVALID_REQUEST);
    let frame = Frame::new(
        MessageType::Error,
        Flags::RESPONSE,
        hello_request_id + 1,
        0,
        1,
        error.encode().expect("error payload"),
    )
    .expect("error frame");
    let err = client
        .on_frame(frame, 1)
        .expect_err("mismatched handshake error request ID");
    assert!(matches!(
        err,
        SessionError::UnexpectedRequestId { expected, actual }
            if expected == hello_request_id && actual == hello_request_id + 1
    ));
    assert_eq!(client.state(), SessionState::Failed);
}

#[test]
fn session_open_error_emits_open_rejected() {
    let mut client = ClientSession::new(client_config()).expect("client config");
    let hello = client.start([0x11; 16], 0).expect("start");
    let mut server =
        ServerSession::new(ServerConfig::default(), [0x22; 16], SESSION_ID).expect("server config");
    let hello_out = server.on_frame(hello.frames[0].clone(), 0).expect("hello");
    let open = client
        .on_frame(hello_out.frames[0].clone(), 0)
        .expect("hello ack");
    let open_request_id = open.frames[0].header.request_id;
    let error = error_payload_for_test(codes::INVALID_REQUEST);
    let rejected = Frame::new(
        MessageType::Error,
        Flags::RESPONSE,
        open_request_id,
        0,
        2,
        error.encode().expect("error payload"),
    )
    .expect("open error frame");
    let output = client.on_frame(rejected, 1).expect("open rejected");
    assert!(output.events.iter().any(|event| matches!(
        event,
        ClientEvent::OpenRejected { status } if *status == codes::INVALID_REQUEST
    )));
    assert_eq!(client.state(), SessionState::Failed);
}

#[test]
fn auth_challenge_with_wrong_request_id_fails_client() {
    let mut client = ClientSession::new(client_config())
        .expect("client config")
        .with_auth(ClientAuth::pairing_hmac([0x33; 32]));
    let mut server = ServerSession::new(ServerConfig::default(), [0x22; 16], SESSION_ID)
        .expect("server config")
        .with_auth(ServerAuth::pairing_hmac([0x33; 32], [0x44; 32]));
    let hello = client.start([0x11; 16], 0).expect("start");
    let hello_out = server.on_frame(hello.frames[0].clone(), 0).expect("hello");
    let _ = client
        .on_frame(hello_out.frames[0].clone(), 0)
        .expect("hello ack");
    assert_eq!(client.state(), SessionState::AuthPending);
    let challenge = hello_out.frames[1].clone();
    let expected_request_id = challenge.header.request_id;
    let wrong_request_id = expected_request_id + 1;
    let wrong = Frame::new(
        MessageType::AuthChallenge,
        Flags::RESPONSE,
        wrong_request_id,
        0,
        challenge.header.sequence,
        challenge.payload,
    )
    .expect("wrong challenge frame");
    let err = client
        .on_frame(wrong, 0)
        .expect_err("mismatched challenge request ID");
    assert!(matches!(
        err,
        SessionError::UnexpectedRequestId { expected, actual }
            if expected == expected_request_id && actual == wrong_request_id
    ));
    assert_eq!(client.state(), SessionState::Failed);
}

#[test]
fn config_rejects_auth_feature_bits() {
    for bits in [
        FEATURE_AUTH_PAIRING_HMAC_SHA256,
        FEATURE_AUTH_TLS_EXPORTER,
        FEATURE_AUTH_PAIRING_HMAC_SHA256 | FEATURE_AUTH_TLS_EXPORTER,
    ] {
        let err = ClientSession::new(ClientConfig {
            features: bits,
            ..client_config()
        })
        .expect_err("client AUTH bits must be rejected");
        assert!(matches!(err, SessionError::InvalidConfiguration(_)));

        let err = ServerSession::new(
            ServerConfig {
                server_features: bits,
                ..ServerConfig::default()
            },
            [0x22; 16],
            SESSION_ID,
        )
        .expect_err("server AUTH bits must be rejected");
        assert!(matches!(err, SessionError::InvalidConfiguration(_)));
    }

    // Unrelated feature bits remain configurable and AUTH still works via
    // with_auth without setting them in the configuration.
    let client = ClientSession::new(ClientConfig {
        features: 0x8000_0000,
        ..client_config()
    })
    .expect("non-AUTH client feature bits accepted");
    let server = ServerSession::new(
        ServerConfig {
            server_features: 0x8000_0000,
            ..ServerConfig::default()
        },
        [0x22; 16],
        SESSION_ID,
    )
    .expect("non-AUTH server feature bits accepted");
    assert_eq!(client.state(), SessionState::New);
    assert_eq!(server.state(), SessionState::New);
}

#[test]
fn zero_and_overflow_sequences_fail_sessions_and_clear_pending() {
    let (mut client, _server) = default_pair();
    let _pending = client
        .begin_write(0, 1, 0, vec![0x11; 4096], 100)
        .expect("write");
    assert_eq!(client.pending_len(), 1);
    let zero = Frame::new(
        MessageType::Heartbeat,
        Flags::REQUEST,
        1,
        SESSION_ID,
        0,
        Vec::new(),
    )
    .expect("zero sequence frame");
    let err = client.on_frame(zero, 100).expect_err("zero sequence");
    assert!(matches!(err, SessionError::ZeroSequence));
    assert_eq!(client.state(), SessionState::Failed);
    assert_eq!(client.pending_len(), 0);

    let (mut client, _server) = default_pair();
    let _pending = client
        .begin_write(0, 1, 0, vec![0x22; 4096], 100)
        .expect("write");
    let overflow = Frame::new(
        MessageType::Heartbeat,
        Flags::REQUEST,
        1,
        SESSION_ID,
        u64::MAX,
        Vec::new(),
    )
    .expect("overflow sequence frame");
    let err = client
        .on_frame(overflow, 100)
        .expect_err("sequence overflow");
    assert!(matches!(err, SessionError::SequenceOverflow));
    assert_eq!(client.state(), SessionState::Failed);
    assert_eq!(client.pending_len(), 0);

    let (mut client, mut server) = default_pair();
    let read = client.begin_read(0, 1, 0, 100).expect("read");
    server
        .on_frame(read.frame, 100)
        .expect("server read accepted");
    assert_eq!(server.pending_len(), 1);
    let zero = Frame::new(
        MessageType::Heartbeat,
        Flags::REQUEST,
        9,
        SESSION_ID,
        0,
        Vec::new(),
    )
    .expect("zero sequence frame");
    let err = server
        .on_frame(zero, 101)
        .expect_err("server zero sequence");
    assert!(matches!(err, SessionError::ZeroSequence));
    assert_eq!(server.state(), SessionState::Failed);
    assert_eq!(server.pending_len(), 0);

    let (mut client, mut server) = default_pair();
    let read = client.begin_read(0, 1, 0, 100).expect("read");
    server
        .on_frame(read.frame, 100)
        .expect("server read accepted");
    let overflow = Frame::new(
        MessageType::Heartbeat,
        Flags::REQUEST,
        9,
        SESSION_ID,
        u64::MAX,
        Vec::new(),
    )
    .expect("overflow sequence frame");
    let err = server
        .on_frame(overflow, 101)
        .expect_err("server sequence overflow");
    assert!(matches!(err, SessionError::SequenceOverflow));
    assert_eq!(server.state(), SessionState::Failed);
    assert_eq!(server.pending_len(), 0);
}

#[test]
fn wrong_session_id_is_rejected_before_sequence_check() {
    let (mut client, _server) = default_pair();
    let request = client.begin_read(0, 1, 0, 100).expect("read");
    let request_id = request.request_id;
    let forged = Frame::new(
        MessageType::BlockReadResponse,
        Flags::RESPONSE,
        request_id,
        SESSION_ID + 1,
        0,
        Vec::new(),
    )
    .expect("forged response frame");
    let err = client
        .on_frame(forged, 100)
        .expect_err("wrong response session ID");
    assert!(matches!(
        err,
        SessionError::UnexpectedSessionId { expected, actual }
            if expected == SESSION_ID && actual == SESSION_ID + 1
    ));
    assert_eq!(client.state(), SessionState::Failed);
    assert_eq!(client.pending_len(), 0);

    let (_client, mut server) = default_pair();
    let forged = Frame::new(
        MessageType::Heartbeat,
        Flags::REQUEST,
        9,
        SESSION_ID + 1,
        0,
        Vec::new(),
    )
    .expect("forged request frame");
    let err = server
        .on_frame(forged, 100)
        .expect_err("wrong request session ID");
    assert!(matches!(
        err,
        SessionError::UnexpectedSessionId { expected, actual }
            if expected == SESSION_ID && actual == SESSION_ID + 1
    ));
    assert_eq!(server.state(), SessionState::Failed);
}

#[test]
fn terminal_sessions_reject_frames_with_invalid_state() {
    let (mut client, _server) = default_pair();
    client.disconnect(0, 100).expect("disconnect");
    assert_eq!(client.state(), SessionState::Closed);
    let frame = Frame::new(
        MessageType::Heartbeat,
        Flags::REQUEST,
        1,
        SESSION_ID,
        3,
        Vec::new(),
    )
    .expect("heartbeat frame");
    let err = client.on_frame(frame, 101).expect_err("frame after close");
    assert!(matches!(
        err,
        SessionError::InvalidState {
            state: SessionState::Closed,
            ..
        }
    ));

    let (_client, mut server) = default_pair();
    let forged = Frame::new(
        MessageType::Heartbeat,
        Flags::REQUEST,
        9,
        SESSION_ID + 1,
        3,
        Vec::new(),
    )
    .expect("forged request frame");
    let _ = server
        .on_frame(forged, 100)
        .expect_err("wrong session ID fails server");
    assert_eq!(server.state(), SessionState::Failed);
    let frame = Frame::new(
        MessageType::Heartbeat,
        Flags::REQUEST,
        1,
        SESSION_ID,
        3,
        Vec::new(),
    )
    .expect("heartbeat frame");
    let err = server
        .on_frame(frame, 101)
        .expect_err("frame after failure");
    assert!(matches!(
        err,
        SessionError::InvalidState {
            state: SessionState::Failed,
            ..
        }
    ));
}

#[test]
fn reassembled_request_above_negotiated_max_is_rejected_by_server() {
    let client_config = ClientConfig {
        offered_max_payload: 540,
        ..client_config()
    };
    let server_config = ServerConfig {
        block_size: 512,
        offered_max_payload: 540,
        total_blocks: 1024,
        max_request_blocks: 1,
        ..ServerConfig::default()
    };
    let (_client, mut server) = open_pair(client_config, server_config);
    let payload = vec![0x7a; 600];
    let first = Frame::new(
        MessageType::BlockWrite,
        Flags::REQUEST | Flags::PARTIAL,
        42,
        SESSION_ID,
        3,
        payload[..300].to_vec(),
    )
    .expect("first fragment");
    let final_fragment = Frame::new(
        MessageType::BlockWrite,
        Flags::REQUEST,
        42,
        SESSION_ID,
        4,
        payload[300..].to_vec(),
    )
    .expect("final fragment");
    let out = server
        .on_frame(first, 100)
        .expect("first fragment accepted");
    assert!(out.events.is_empty());
    assert!(out.frames.is_empty());
    let err = server
        .on_frame(final_fragment, 101)
        .expect_err("oversized reassembled request");
    assert!(matches!(
        err,
        SessionError::LimitExceeded {
            field: "logical payload",
            value: 600,
            max: 540
        }
    ));
    assert_eq!(server.state(), SessionState::Failed);
    assert_eq!(server.pending_len(), 0);
}

#[test]
fn reassembled_response_above_negotiated_max_is_rejected_by_client() {
    let client_config = ClientConfig {
        offered_max_payload: 540,
        ..client_config()
    };
    let server_config = ServerConfig {
        block_size: 512,
        offered_max_payload: 540,
        total_blocks: 1024,
        max_request_blocks: 1,
        ..ServerConfig::default()
    };
    let (mut client, _server) = open_pair(client_config, server_config);
    // The same 600-byte logical payload must not be reassembled just because
    // it was split into valid-sized PARTIAL response fragments.
    let payload = vec![0x5c; 600];
    let first = Frame::new(
        MessageType::DeviceInfoResponse,
        Flags::RESPONSE | Flags::PARTIAL,
        7,
        SESSION_ID,
        3,
        payload[..300].to_vec(),
    )
    .expect("first fragment");
    let final_fragment = Frame::new(
        MessageType::DeviceInfoResponse,
        Flags::RESPONSE,
        7,
        SESSION_ID,
        4,
        payload[300..].to_vec(),
    )
    .expect("final fragment");
    let out = client
        .on_frame(first, 100)
        .expect("first fragment accepted");
    assert!(out.events.is_empty());
    assert!(out.frames.is_empty());
    let err = client
        .on_frame(final_fragment, 101)
        .expect_err("oversized reassembled response");
    assert!(matches!(
        err,
        SessionError::LimitExceeded {
            field: "logical payload",
            value: 600,
            max: 540
        }
    ));
    assert_eq!(client.state(), SessionState::Failed);
}

#[test]
fn session_reset_in_active_state_is_rejected() {
    let (_client, mut server) = default_pair();
    let payload = SessionReset {
        last_committed_sequence: 0,
    }
    .encode()
    .expect("reset payload");
    let frame = Frame::new(
        MessageType::SessionReset,
        Flags::REQUEST,
        9,
        SESSION_ID,
        3,
        payload,
    )
    .expect("reset frame");
    let err = server
        .on_frame(frame, 100)
        .expect_err("SESSION_RESET must not be accepted in ACTIVE");
    assert!(matches!(
        err,
        SessionError::InvalidState {
            state: SessionState::Active,
            action
        } if action.contains("SESSION_RESET")
    ));
    assert_eq!(server.state(), SessionState::Failed);
}

#[test]
fn transient_errors_are_not_cached_and_read_retries_execute_again() {
    for code in [codes::TIMEOUT, codes::TRANSPORT_ERROR] {
        let (mut client, mut server) = default_pair();
        let read = client.begin_read(0, 1, 0, 100).expect("read");
        let read_id = read.request_id;
        let accepted = server
            .on_frame(read.frame, 100)
            .expect("server read accepted");
        assert!(accepted.events.iter().any(|event| matches!(
            event,
            ServerEvent::Request { request_id, .. } if *request_id == read_id
        )));
        let error = server
            .respond_error(read_id, code, 50, 0, "transient", 101)
            .expect("transient error response");
        assert_eq!(error.frames.len(), 1);
        assert_eq!(server.dedup_cache_len(), 0);
        assert_eq!(server.dedup_cache_bytes(), 0);

        let client_out = client
            .on_frame(error.frames[0].clone(), 101)
            .expect("client error");
        assert!(client_out.events.iter().any(|event| matches!(
            event,
            ClientEvent::Retrying { request_id, .. } if *request_id == read_id
        )));
        assert_eq!(client.pending_len(), 1);

        let retry = client.poll(151).expect("retry poll");
        assert_eq!(retry.frames.len(), 1);
        let retried = server
            .on_frame(retry.frames[0].clone(), 151)
            .expect("retried read");
        assert!(retried.events.iter().any(|event| matches!(
            event,
            ServerEvent::Request { request_id, .. } if *request_id == read_id
        )));
        assert!(!retried.events.iter().any(|event| matches!(
            event,
            ServerEvent::RequestRejected { request_id, .. } if *request_id == read_id
        )));
    }
}

#[test]
fn transient_write_error_is_not_cached_and_retry_executes_again() {
    let (mut client, mut server) = default_pair();
    let write = client
        .begin_write(0, 1, 0, vec![0x5a; 4096], 100)
        .expect("write");
    let write_id = write.request_id;
    let accepted = server
        .on_frame(write.frame, 100)
        .expect("server write accepted");
    assert!(accepted.events.iter().any(|event| matches!(
        event,
        ServerEvent::Request { request_id, .. } if *request_id == write_id
    )));
    let timeout = server
        .respond_error(write_id, codes::TIMEOUT, 50, 0, "timeout", 101)
        .expect("timeout response");
    assert_eq!(server.dedup_cache_len(), 0);
    let client_out = client
        .on_frame(timeout.frames[0].clone(), 101)
        .expect("client timeout");
    assert!(client_out.events.iter().any(|event| matches!(
        event,
        ClientEvent::Retrying { request_id, .. } if *request_id == write_id
    )));

    let retry = client.poll(151).expect("retry poll");
    assert_eq!(retry.frames.len(), 1);
    let retried = server
        .on_frame(retry.frames[0].clone(), 151)
        .expect("retried write");
    assert!(retried.events.iter().any(|event| matches!(
        event,
        ServerEvent::Request {
            request_id,
            request: ServerRequest::BlockWrite(_)
        } if *request_id == write_id
    )));
    assert!(!retried.events.iter().any(|event| matches!(
        event,
        ServerEvent::RequestRejected { request_id, .. } if *request_id == write_id
    )));

    server
        .respond(
            write_id,
            ResponsePayload::BlockWrite(BlockWriteResponse {
                lba: 0,
                block_count: 1,
                status: 0,
                journal_sequence: 1,
            }),
            152,
        )
        .expect("write completion");
    assert_eq!(server.dedup_cache_len(), 1);
}

#[test]
fn response_flagged_disconnect_and_error_are_rejected_by_server() {
    let (_client, mut server) = default_pair();
    let disconnect = Disconnect { reason: 0 }
        .encode()
        .expect("disconnect payload");
    let frame = Frame::new(
        MessageType::Disconnect,
        Flags::RESPONSE,
        9,
        SESSION_ID,
        3,
        disconnect,
    )
    .expect("response-flagged disconnect");
    let err = server
        .on_frame(frame, 100)
        .expect_err("response-flagged DISCONNECT");
    assert!(matches!(
        err,
        SessionError::UnexpectedMessage {
            expected: MessageType::Heartbeat,
            actual: MessageType::Disconnect
        }
    ));
    assert_eq!(server.state(), SessionState::Failed);

    let (_client, mut server) = default_pair();
    let error = error_payload_for_test(codes::INVALID_REQUEST);
    let frame = Frame::new(
        MessageType::Error,
        Flags::RESPONSE,
        9,
        SESSION_ID,
        3,
        error.encode().expect("error payload"),
    )
    .expect("response-flagged error");
    let err = server
        .on_frame(frame, 100)
        .expect_err("response-flagged client ERROR");
    assert!(matches!(
        err,
        SessionError::UnexpectedMessage {
            expected: MessageType::Heartbeat,
            actual: MessageType::Error
        }
    ));
    assert_eq!(server.state(), SessionState::Failed);
}

#[test]
fn response_flagged_disconnect_is_rejected_by_client() {
    let (mut client, _server) = default_pair();
    let disconnect = Disconnect { reason: 0 }
        .encode()
        .expect("disconnect payload");
    let frame = Frame::new(
        MessageType::Disconnect,
        Flags::RESPONSE,
        9,
        SESSION_ID,
        3,
        disconnect,
    )
    .expect("response-flagged disconnect");
    let err = client
        .on_frame(frame, 100)
        .expect_err("response-flagged DISCONNECT at client");
    assert!(matches!(
        err,
        SessionError::Protocol(ProtocolError::InvalidFlags(_))
    ));
    assert_eq!(client.state(), SessionState::Failed);
}
