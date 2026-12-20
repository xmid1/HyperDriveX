use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr, TcpListener, TcpStream};
use std::thread;

use hdp::{decode_frame, Flags, Frame, MessageType};
use hyperdrive_secure_transport::{
    accept_pairing_connection, accept_server, certificate_fingerprint, connect_client,
    decode_pairing_request, decode_pairing_response, encode_pairing_request, pair_as_client,
    DeviceIdentity, IdentityError, PairingAcceptance, PairingError, PairingOffer, PairingRequest,
    PairingServer, PairingStatus, TlsClient, TlsServer, PAIRING_TTL_MS,
};

fn loopback_listener() -> (TcpListener, u16) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let port = listener.local_addr().expect("local addr").port();
    (listener, port)
}

fn exact_frame() -> Vec<u8> {
    Frame::new(MessageType::DeviceInfo, Flags::REQUEST, 7, 0, 1, Vec::new())
        .expect("frame")
        .encode()
        .expect("encode frame")
}

fn transfer_frame(stream: &mut (impl Read + Write), expected: &[u8]) {
    stream.write_all(expected).expect("write frame");
    stream.flush().expect("flush frame");
    let mut response = vec![0_u8; expected.len()];
    stream.read_exact(&mut response).expect("read frame");
    assert_eq!(response, expected);
    let decoded = decode_frame(&response).expect("decode frame");
    assert_eq!(decoded.header.message_type, MessageType::DeviceInfo);
}

#[test]
fn identity_generation_and_fingerprint() {
    let identity = DeviceIdentity::generate().expect("identity");
    assert!(identity.device_id().iter().any(|byte| *byte != 0));
    assert_eq!(
        identity.fingerprint(),
        &certificate_fingerprint(identity.certificate_der())
    );
    let same_id = *identity.device_id();
    let second = DeviceIdentity::generate_with_device_id(same_id).expect("second identity");
    assert_eq!(second.device_id(), identity.device_id());
    assert_ne!(second.fingerprint(), identity.fingerprint());
    assert!(DeviceIdentity::generate_with_device_id([0_u8; 16]).is_err());
}

#[test]
fn tls13_mutual_pin_loopback_transfers_hdp_frames() {
    let server_identity = DeviceIdentity::generate().expect("server identity");
    let client_identity = DeviceIdentity::generate().expect("client identity");
    let server_fingerprint = *server_identity.fingerprint();
    let client_fingerprint = *client_identity.fingerprint();
    let tls_server =
        TlsServer::new_pinned(&server_identity, client_fingerprint).expect("server config");
    let tls_client =
        TlsClient::new_pinned(&client_identity, server_fingerprint).expect("client config");
    let frame = exact_frame();

    let (listener, port) = loopback_listener();
    let server_frame = frame.clone();
    let server_thread = thread::spawn(move || {
        let (tcp, _) = listener.accept().expect("accept");
        let mut stream = accept_server(&tls_server, tcp).expect("tls accept");
        assert!(stream.negotiated_tls13());
        assert_eq!(stream.peer_fingerprint(), &client_fingerprint);
        transfer_frame(&mut stream, &server_frame);
    });

    let tcp = TcpStream::connect(("127.0.0.1", port)).expect("connect");
    let mut stream = connect_client(&tls_client, tcp).expect("tls connect");
    assert!(stream.negotiated_tls13());
    assert_eq!(stream.peer_fingerprint(), &server_fingerprint);
    transfer_frame(&mut stream, &frame);
    server_thread.join().expect("server join");
}

#[test]
fn pin_mismatch_rejects_handshake() {
    let server_identity = DeviceIdentity::generate().expect("server identity");
    let client_identity = DeviceIdentity::generate().expect("client identity");
    let other_identity = DeviceIdentity::generate().expect("other identity");
    let server_fingerprint = *server_identity.fingerprint();
    let tls_server = TlsServer::new_pinned(&server_identity, *other_identity.fingerprint())
        .expect("server config");
    let tls_client =
        TlsClient::new_pinned(&client_identity, server_fingerprint).expect("client config");

    let (listener, port) = loopback_listener();
    let server_thread = thread::spawn(move || {
        let (tcp, _) = listener.accept().expect("accept");
        match accept_server(&tls_server, tcp) {
            Ok(mut stream) => {
                let mut buffer = [0_u8; 1];
                let _ = stream.read(&mut buffer);
                Err("handshake unexpectedly succeeded")
            }
            Err(error) => Ok(error.to_string()),
        }
    });
    let tcp = TcpStream::connect(("127.0.0.1", port)).expect("connect");
    let client_rejected = match connect_client(&tls_client, tcp) {
        Err(_) => true,
        Ok(mut stream) => {
            let _ = stream.write_all(b"x");
            let mut byte = [0_u8; 1];
            match stream.read(&mut byte) {
                Ok(0) | Err(_) => true,
                Ok(_) => false,
            }
        }
    };
    assert!(client_rejected);
    let server_result = server_thread.join().expect("server join");
    assert!(
        server_result.is_ok(),
        "pinned mismatch must fail: {server_result:?}"
    );
}

#[test]
fn wrong_server_pin_rejects_handshake() {
    let server_identity = DeviceIdentity::generate().expect("server identity");
    let client_identity = DeviceIdentity::generate().expect("client identity");
    let wrong_server = DeviceIdentity::generate().expect("wrong server");
    let server_fingerprint = *server_identity.fingerprint();
    let client_fingerprint = *client_identity.fingerprint();
    let tls_server =
        TlsServer::new_pinned(&server_identity, client_fingerprint).expect("server config");
    let tls_client =
        TlsClient::new_pinned(&client_identity, *wrong_server.fingerprint()).expect("client");

    let (listener, port) = loopback_listener();
    let server_thread = thread::spawn(move || {
        let (tcp, _) = listener.accept().expect("accept");
        accept_server(&tls_server, tcp).is_err()
    });
    let tcp = TcpStream::connect(("127.0.0.1", port)).expect("connect");
    assert!(connect_client(&tls_client, tcp).is_err());
    assert!(server_thread.join().expect("server join"));
    assert_ne!(server_fingerprint, *wrong_server.fingerprint());
}

#[test]
fn pairing_offer_roundtrip_expiry_and_tamper() {
    let now = 1_000_000;
    let fingerprint = [0x5a_u8; 32];
    let offer = PairingOffer::new("127.0.0.1:4242", fingerprint, now).expect("offer");
    assert!(offer.token().iter().any(|byte| *byte != 0));
    let encoded = offer.encode();
    assert!(encoded.starts_with("HDX1:"));
    let decoded = PairingOffer::decode(&encoded).expect("decode");
    assert_eq!(decoded.endpoint(), offer.endpoint());
    assert_eq!(decoded.server_fingerprint(), &fingerprint);
    assert_eq!(decoded.token(), offer.token());
    assert_eq!(decoded.expires_at_ms(), now + PAIRING_TTL_MS);
    assert!(decoded.ensure_active(now + PAIRING_TTL_MS).is_ok());
    assert_eq!(
        decoded.ensure_active(now + PAIRING_TTL_MS + 1),
        Err(PairingError::Expired)
    );
    assert_eq!(
        PairingOffer::with_ttl("endpoint", fingerprint, now, PAIRING_TTL_MS + 1).err(),
        Some(PairingError::TtlTooLong)
    );
    assert_eq!(
        PairingOffer::new("bad\nendpoint", fingerprint, now).err(),
        Some(PairingError::InvalidEndpoint)
    );
    assert!(PairingOffer::decode("HDX1:not-base64").is_err());
    let mut tampered = encoded.into_bytes();
    let last = tampered.len() - 1;
    tampered[last] = if tampered[last] == b'A' { b'B' } else { b'A' };
    let tampered = String::from_utf8(tampered).expect("utf8");
    assert!(PairingOffer::decode(&tampered).is_err());
}

fn peer_ip(last_octet: u8) -> IpAddr {
    IpAddr::V4(Ipv4Addr::new(192, 0, 2, last_octet))
}

#[test]
fn pairing_server_is_single_use_and_rate_limited_per_ip() {
    let fingerprint = [0x11_u8; 32];
    let offer = PairingOffer::new("127.0.0.1:4242", fingerprint, 100).expect("offer");
    let token = *offer.token();
    let mut server = PairingServer::new();
    server.register_offer(&offer);
    assert!(server.has_active_offer(100));
    let wrong = [0x99_u8; 32];
    let attacker = peer_ip(10);
    for _ in 0..4 {
        assert_eq!(
            server.accept(attacker, &wrong, [0x22_u8; 32], 101),
            Err(PairingError::InvalidToken)
        );
    }
    assert_eq!(
        server.accept(attacker, &wrong, [0x22_u8; 32], 101),
        Err(PairingError::TooManyAttempts)
    );
    // The blocked address cannot consume the offer, which stays active for
    // other peer addresses.
    assert!(server.has_active_offer(101));
    assert_eq!(
        server.accept(attacker, &token, [0x22_u8; 32], 101),
        Err(PairingError::TooManyAttempts)
    );
    let paired = server
        .accept(peer_ip(20), &token, [0x22_u8; 32], 101)
        .expect("pair accepted");
    assert_eq!(paired.computer_fingerprint, [0x22_u8; 32]);
    assert_eq!(
        server.accept(peer_ip(20), &token, [0x22_u8; 32], 101),
        Err(PairingError::NoActiveOffer)
    );

    // Failures from five distinct addresses still invalidate the offer.
    server.register_offer(&offer);
    for last_octet in 1..=4 {
        assert_eq!(
            server.accept(peer_ip(last_octet), &wrong, [0x22_u8; 32], 101),
            Err(PairingError::InvalidToken)
        );
    }
    assert_eq!(
        server.accept(peer_ip(5), &wrong, [0x22_u8; 32], 101),
        Err(PairingError::TooManyAttempts)
    );
    assert!(!server.has_active_offer(101));
    assert_eq!(
        server.accept(peer_ip(6), &token, [0x22_u8; 32], 101),
        Err(PairingError::NoActiveOffer)
    );

    // Self-pairing and invalid fingerprints count as failures.
    server.register_offer(&offer);
    assert_eq!(
        server.accept(peer_ip(10), &token, [0x11_u8; 32], 101),
        Err(PairingError::SelfPairing)
    );
    assert_eq!(
        server.accept(peer_ip(10), &token, [0x00_u8; 32], 101),
        Err(PairingError::InvalidFingerprint)
    );
    assert!(server.has_active_offer(101));
    assert_eq!(
        server
            .accept(peer_ip(11), &token, [0x22_u8; 32], 101)
            .map(|_| ()),
        Ok(())
    );

    let expired_offer =
        PairingOffer::with_ttl("127.0.0.1:4242", fingerprint, 100, 10).expect("expired offer");
    let expired_token = *expired_offer.token();
    server.register_offer(&expired_offer);
    assert_eq!(
        server.accept(peer_ip(10), &expired_token, [0x22_u8; 32], 111),
        Err(PairingError::Expired)
    );
}

#[test]
fn pairing_server_blocked_address_recovers_after_failure_window() {
    let fingerprint = [0x11_u8; 32];
    let offer = PairingOffer::new("127.0.0.1:4242", fingerprint, 100).expect("offer");
    let token = *offer.token();
    let wrong = [0x99_u8; 32];
    let mut server = PairingServer::new();
    server.register_offer(&offer);
    for _ in 0..5 {
        let _ = server.accept(peer_ip(10), &wrong, [0x22_u8; 32], 101);
    }
    assert_eq!(
        server.accept(peer_ip(10), &token, [0x22_u8; 32], 30_101),
        Err(PairingError::TooManyAttempts)
    );
    // Repeating the failure cycle after the window must not let one address
    // consume the offer globally.
    for _ in 0..5 {
        let _ = server.accept(peer_ip(10), &wrong, [0x22_u8; 32], 30_102);
    }
    assert!(server.has_active_offer(30_102));
    let paired = server
        .accept(peer_ip(10), &token, [0x22_u8; 32], 60_103)
        .expect("blocked address recovers after the failure window");
    assert_eq!(paired.computer_fingerprint, [0x22_u8; 32]);
}

#[test]
fn pairing_request_roundtrip_and_debug_redaction() {
    let offer = PairingOffer::new("127.0.0.1:4242", [0x5a_u8; 32], 1_000).expect("offer");
    let token = *offer.token();
    let request = PairingRequest::new(token).expect("request");
    assert_eq!(request.protocol_version(), 1);
    assert_eq!(request.token(), &token);
    let encoded = encode_pairing_request(&request);
    assert_eq!(decode_pairing_request(&encoded).expect("decode"), request);

    let token_debug = format!("{token:?}");
    for debug in [format!("{offer:?}"), format!("{request:?}")] {
        assert!(debug.contains("<redacted>"));
        assert!(!debug.contains(&token_debug));
    }
}

fn raw_pairing_exchange(client: &TlsClient, port: u16, request: &[u8; 37]) -> PairingStatus {
    let tcp = TcpStream::connect(("127.0.0.1", port)).expect("connect");
    let mut stream = connect_client(client, tcp).expect("connect tls");
    stream.write_all(request).expect("write pairing request");
    stream.flush().expect("flush pairing request");
    let mut response = [0_u8; 6];
    stream
        .read_exact(&mut response)
        .expect("read pairing response");
    decode_pairing_response(&response)
        .expect("decode pairing response")
        .status
}

#[test]
fn pairing_malformed_requests_are_rate_limited_over_tls() {
    let server_identity = DeviceIdentity::generate().expect("server identity");
    let client_identity = DeviceIdentity::generate().expect("client identity");
    let server_fingerprint = *server_identity.fingerprint();
    let (listener, port) = loopback_listener();
    let offer =
        PairingOffer::new(format!("127.0.0.1:{port}"), server_fingerprint, 1_000).expect("offer");
    let mut state = PairingServer::new();
    state.register_offer(&offer);
    let server = TlsServer::new_pairing(&server_identity).expect("server");
    let server_thread = thread::spawn(move || {
        let mut acceptances = Vec::new();
        for _ in 0..6 {
            let (tcp, _) = listener.accept().expect("accept");
            let mut stream = accept_server(&server, tcp).expect("accept tls");
            acceptances.push(
                accept_pairing_connection(&mut stream, &mut state, 1_001)
                    .expect("pairing exchange"),
            );
        }
        (acceptances, state.has_active_offer(1_001))
    });

    let client = TlsClient::new_pinned(&client_identity, server_fingerprint).expect("client");
    let malformed = [0_u8; 37];
    let statuses: Vec<_> = (0..6)
        .map(|_| raw_pairing_exchange(&client, port, &malformed))
        .collect();
    assert_eq!(
        statuses,
        vec![
            PairingStatus::InvalidToken,
            PairingStatus::InvalidToken,
            PairingStatus::InvalidToken,
            PairingStatus::InvalidToken,
            PairingStatus::TooManyAttempts,
            PairingStatus::TooManyAttempts,
        ]
    );
    let (acceptances, has_active_offer) = server_thread.join().expect("server join");
    assert!(has_active_offer);
    assert_eq!(
        acceptances,
        statuses
            .into_iter()
            .map(PairingAcceptance::Rejected)
            .collect::<Vec<_>>()
    );
}

#[test]
fn pairing_unsupported_version_is_reported_over_tls() {
    let server_identity = DeviceIdentity::generate().expect("server identity");
    let client_identity = DeviceIdentity::generate().expect("client identity");
    let server_fingerprint = *server_identity.fingerprint();
    let (listener, port) = loopback_listener();
    let offer =
        PairingOffer::new(format!("127.0.0.1:{port}"), server_fingerprint, 1_000).expect("offer");
    let mut state = PairingServer::new();
    state.register_offer(&offer);
    let server = TlsServer::new_pairing(&server_identity).expect("server");
    let server_thread = thread::spawn(move || {
        let (tcp, _) = listener.accept().expect("accept");
        let mut stream = accept_server(&server, tcp).expect("accept tls");
        accept_pairing_connection(&mut stream, &mut state, 1_001).expect("pairing exchange")
    });
    let client = TlsClient::new_pinned(&client_identity, server_fingerprint).expect("client");
    let mut unsupported = [0x11_u8; 37];
    unsupported[..4].copy_from_slice(b"HDXP");
    unsupported[4] = 2;
    assert_eq!(
        raw_pairing_exchange(&client, port, &unsupported),
        PairingStatus::UnsupportedVersion
    );
    assert_eq!(
        server_thread.join().expect("server join"),
        PairingAcceptance::Rejected(PairingStatus::UnsupportedVersion)
    );
}

#[test]
fn pairing_over_tls_then_pinned_reconnect() {
    let server_identity = DeviceIdentity::generate().expect("server identity");
    let client_identity = DeviceIdentity::generate().expect("client identity");
    let server_fingerprint = *server_identity.fingerprint();
    let client_fingerprint = *client_identity.fingerprint();
    let (listener, port) = loopback_listener();
    let endpoint = format!("127.0.0.1:{port}");
    let offer = PairingOffer::new(endpoint, server_fingerprint, 1_000).expect("offer");
    let token = *offer.token();
    let mut state = PairingServer::new();
    state.register_offer(&offer);

    let pairing_server = TlsServer::new_pairing(&server_identity).expect("pairing server");
    let pairing_thread = thread::spawn(move || {
        let (tcp, _) = listener.accept().expect("accept");
        let mut stream = accept_server(&pairing_server, tcp).expect("pairing tls accept");
        assert_eq!(stream.peer_fingerprint(), &client_fingerprint);
        accept_pairing_connection(&mut stream, &mut state, 1_500).expect("pair exchange")
    });

    let pairing_client =
        TlsClient::new_pinned(&client_identity, server_fingerprint).expect("pairing client");
    let tcp = TcpStream::connect(("127.0.0.1", port)).expect("connect");
    let mut stream = connect_client(&pairing_client, tcp).expect("pairing connect");
    assert_eq!(stream.peer_fingerprint(), &server_fingerprint);
    let status = pair_as_client(&mut stream, &token).expect("pair request");
    assert_eq!(status, PairingStatus::Accepted);
    let acceptance = pairing_thread.join().expect("pairing join");
    let PairingAcceptance::Accepted(device) = acceptance else {
        panic!("pairing was not accepted: {acceptance:?}");
    };
    assert_eq!(device.computer_fingerprint, client_fingerprint);

    let pinned_server = TlsServer::new_pinned(&server_identity, device.computer_fingerprint)
        .expect("pinned server");
    let pinned_client =
        TlsClient::new_pinned(&client_identity, server_fingerprint).expect("pinned client");
    let frame = exact_frame();
    let (listener, port) = loopback_listener();
    let server_frame = frame.clone();
    let reconnect_thread = thread::spawn(move || {
        let (tcp, _) = listener.accept().expect("accept reconnect");
        let mut stream = accept_server(&pinned_server, tcp).expect("pinned accept");
        transfer_frame(&mut stream, &server_frame);
    });
    let tcp = TcpStream::connect(("127.0.0.1", port)).expect("reconnect");
    let mut stream = connect_client(&pinned_client, tcp).expect("pinned reconnect");
    transfer_frame(&mut stream, &frame);
    reconnect_thread.join().expect("reconnect join");
}

#[test]
fn pairing_rejects_wrong_token_over_tls() {
    let server_identity = DeviceIdentity::generate().expect("server identity");
    let client_identity = DeviceIdentity::generate().expect("client identity");
    let server_fingerprint = *server_identity.fingerprint();
    let (listener, port) = loopback_listener();
    let offer =
        PairingOffer::new(format!("127.0.0.1:{port}"), server_fingerprint, 1_000).expect("offer");
    let mut state = PairingServer::new();
    state.register_offer(&offer);
    let server = TlsServer::new_pairing(&server_identity).expect("server");
    let server_thread = thread::spawn(move || {
        let (tcp, _) = listener.accept().expect("accept");
        let mut stream = accept_server(&server, tcp).expect("accept tls");
        accept_pairing_connection(&mut stream, &mut state, 1_001).expect("pairing exchange")
    });
    let client = TlsClient::new_pinned(&client_identity, server_fingerprint).expect("client");
    let tcp = TcpStream::connect(("127.0.0.1", port)).expect("connect");
    let mut stream = connect_client(&client, tcp).expect("connect tls");
    let wrong_token = [0x77_u8; 32];
    let status = pair_as_client(&mut stream, &wrong_token).expect("pairing request");
    assert_eq!(status, PairingStatus::InvalidToken);
    let acceptance = server_thread.join().expect("server join");
    assert_eq!(
        acceptance,
        PairingAcceptance::Rejected(PairingStatus::InvalidToken)
    );
}

#[test]
fn identity_bundle_roundtrip_and_tamper_rejection() {
    let identity = DeviceIdentity::generate().expect("identity");
    let bundle = identity.to_bundle();
    let restored = DeviceIdentity::from_bundle(&bundle).expect("restore identity");
    assert_eq!(restored.device_id(), identity.device_id());
    assert_eq!(restored.certificate_der(), identity.certificate_der());
    assert_eq!(restored.fingerprint(), identity.fingerprint());
    assert!(DeviceIdentity::from_bundle(&bundle[..bundle.len() - 1]).is_err());
    let mut wrong_magic = bundle.to_vec();
    wrong_magic[0] ^= 0xff;
    assert!(DeviceIdentity::from_bundle(&wrong_magic).is_err());
    assert!(DeviceIdentity::from_bundle(&[]).is_err());
}

fn bundle_private_key(bundle: &[u8]) -> Vec<u8> {
    let cert_len = usize::try_from(u32::from_be_bytes(
        bundle[24..28].try_into().expect("certificate length"),
    ))
    .expect("certificate length usize");
    let key_len_offset = 28 + cert_len;
    let key_len = usize::try_from(u32::from_be_bytes(
        bundle[key_len_offset..key_len_offset + 4]
            .try_into()
            .expect("private key length"),
    ))
    .expect("private key length usize");
    bundle[key_len_offset + 4..key_len_offset + 4 + key_len].to_vec()
}

#[test]
fn identity_import_rejects_mismatched_private_key() {
    let first = DeviceIdentity::generate().expect("first identity");
    let second = DeviceIdentity::generate().expect("second identity");
    let first_bundle = first.to_bundle();
    let second_bundle = second.to_bundle();
    let mismatched = DeviceIdentity::from_der(
        *first.device_id(),
        first.certificate_der().to_vec(),
        bundle_private_key(&second_bundle),
    );
    assert_eq!(mismatched.err(), Some(IdentityError::InvalidPrivateKey));

    let imported = DeviceIdentity::from_der(
        *first.device_id(),
        first.certificate_der().to_vec(),
        bundle_private_key(&first_bundle),
    )
    .expect("matching key imports");
    assert_eq!(imported.fingerprint(), first.fingerprint());
    assert_eq!(
        DeviceIdentity::from_der(
            *first.device_id(),
            b"not a certificate".to_vec(),
            bundle_private_key(&first_bundle),
        )
        .err(),
        Some(IdentityError::InvalidCertificate)
    );
    assert_eq!(
        DeviceIdentity::from_der(
            *first.device_id(),
            first.certificate_der().to_vec(),
            b"not a private key".to_vec(),
        )
        .err(),
        Some(IdentityError::InvalidPrivateKey)
    );
}

#[test]
fn tls13_exporter_key_material_matches_both_endpoints() {
    let server_identity = DeviceIdentity::generate().expect("server identity");
    let client_identity = DeviceIdentity::generate().expect("client identity");
    let server_fingerprint = *server_identity.fingerprint();
    let client_fingerprint = *client_identity.fingerprint();
    let tls_server =
        TlsServer::new_pinned(&server_identity, client_fingerprint).expect("server config");
    let tls_client =
        TlsClient::new_pinned(&client_identity, server_fingerprint).expect("client config");
    let label = b"HDX-HDP-AUTH-TLS-EXPORTER-V1";

    let (listener, port) = loopback_listener();
    let server_thread = thread::spawn(move || {
        let (tcp, _) = listener.accept().expect("accept");
        let stream = accept_server(&tls_server, tcp).expect("tls accept");
        let mut key = [0_u8; 32];
        stream
            .export_keying_material(&mut key, label, None)
            .expect("server exporter");
        key
    });

    let tcp = TcpStream::connect(("127.0.0.1", port)).expect("connect");
    let stream = connect_client(&tls_client, tcp).expect("tls connect");
    let mut client_key = [0_u8; 32];
    stream
        .export_keying_material(&mut client_key, label, None)
        .expect("client exporter");
    let server_key = server_thread.join().expect("server join");
    assert_eq!(client_key, server_key);
    assert!(client_key.iter().any(|byte| *byte != 0));
}

#[test]
fn multi_pin_accepts_registered_client_and_rejects_unregistered_client() {
    let server_identity = DeviceIdentity::generate().expect("server identity");
    let allowed = DeviceIdentity::generate().expect("allowed client");
    let unlisted = DeviceIdentity::generate().expect("unlisted client");
    let server_fingerprint = *server_identity.fingerprint();
    let tls_server =
        TlsServer::new_pinned_many(&server_identity, &[*allowed.fingerprint(), [0x44_u8; 32]])
            .expect("multi-pin server");
    let allowed_client =
        TlsClient::new_pinned(&allowed, server_fingerprint).expect("allowed client config");
    let unlisted_client =
        TlsClient::new_pinned(&unlisted, server_fingerprint).expect("unlisted client config");

    let (listener, port) = loopback_listener();
    let server_thread = thread::spawn(move || {
        let (allowed_tcp, _) = listener.accept().expect("accept allowed");
        let mut allowed_stream = accept_server(&tls_server, allowed_tcp).expect("allowed tls");
        let mut byte = [0_u8; 1];
        allowed_stream.read_exact(&mut byte).expect("read marker");
        assert_eq!(byte, [0x7a]);

        let (unlisted_tcp, _) = listener.accept().expect("accept unlisted");
        accept_server(&tls_server, unlisted_tcp).is_err()
    });

    let tcp = TcpStream::connect(("127.0.0.1", port)).expect("connect allowed");
    let mut stream = connect_client(&allowed_client, tcp).expect("allowed tls connect");
    stream.write_all(&[0x7a]).expect("write marker");
    stream.flush().expect("flush");

    let tcp = TcpStream::connect(("127.0.0.1", port)).expect("connect unlisted");
    let rejected = match connect_client(&unlisted_client, tcp) {
        Err(_) => true,
        Ok(mut stream) => {
            let _ = stream.write_all(&[0x7a]);
            let mut byte = [0_u8; 1];
            matches!(stream.read(&mut byte), Ok(0) | Err(_))
        }
    };
    assert!(rejected);
    assert!(server_thread.join().expect("server join"));
}
