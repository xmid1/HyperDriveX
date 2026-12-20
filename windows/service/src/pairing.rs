//! Pairing client for one-time `HDX1:` offers.
//!
//! The client only validates offer framing. Expiry is enforced by the Android
//! server using its own clock; the Windows computer's clock is never consulted
//! for offer validity.

use std::io;
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::time::Duration;

use hyperdrive_secure_transport::{
    pair_as_client, DeviceIdentity, PairingOffer, PairingStatus, TlsClient,
};

use crate::error::ServiceError;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);

/// Successful pairing result.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PairOutcome {
    pub endpoint: String,
    pub fingerprint: [u8; 32],
}

/// Decodes an offer string without checking its expiry.
pub fn decode_offer(offer_text: &str) -> Result<PairingOffer, ServiceError> {
    PairingOffer::decode(offer_text.trim())
        .map_err(|error| ServiceError::Pairing(format!("invalid pairing offer: {error}")))
}

/// Pairs with the server named by `offer_text` using the service identity.
///
/// The offer's expiry timestamp is intentionally not checked locally.
pub fn pair_with_offer(
    identity: &DeviceIdentity,
    offer_text: &str,
) -> Result<PairOutcome, ServiceError> {
    let offer = decode_offer(offer_text)?;
    let tcp = connect_endpoint(offer.endpoint())
        .map_err(|error| ServiceError::Pairing(format!("connect {}: {error}", offer.endpoint())))?;
    tcp.set_nodelay(true)
        .map_err(|error| ServiceError::Pairing(format!("socket option: {error}")))?;
    tcp.set_read_timeout(Some(CONNECT_TIMEOUT))
        .map_err(|error| ServiceError::Pairing(format!("socket option: {error}")))?;
    tcp.set_write_timeout(Some(CONNECT_TIMEOUT))
        .map_err(|error| ServiceError::Pairing(format!("socket option: {error}")))?;

    let tls_client = TlsClient::new_pinned(identity, *offer.server_fingerprint())
        .map_err(|error| ServiceError::Pairing(format!("TLS setup: {error}")))?;
    let mut stream = tls_client
        .connect(tcp)
        .map_err(|error| ServiceError::Pairing(format!("TLS pairing connection: {error}")))?;
    if !stream.negotiated_tls13() {
        return Err(ServiceError::Pairing(
            "pairing connection did not negotiate TLS 1.3".to_owned(),
        ));
    }
    if stream.peer_fingerprint() != offer.server_fingerprint() {
        return Err(ServiceError::Pairing(
            "pairing peer fingerprint mismatch".to_owned(),
        ));
    }

    // Deliberately no `offer.ensure_active(...)` call here: the Android server
    // owns expiry validation with its own clock.
    let status = pair_as_client(&mut stream, offer.token())
        .map_err(|error| ServiceError::Pairing(format!("pairing exchange: {error}")))?;
    match status {
        PairingStatus::Accepted => Ok(PairOutcome {
            endpoint: offer.endpoint().to_owned(),
            fingerprint: *offer.server_fingerprint(),
        }),
        other => Err(ServiceError::Pairing(format!(
            "server rejected pairing: {other:?}"
        ))),
    }
}

fn connect_endpoint(endpoint: &str) -> io::Result<TcpStream> {
    let addresses: Vec<SocketAddr> = endpoint.to_socket_addrs()?.collect();
    if addresses.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "endpoint did not resolve",
        ));
    }
    let mut last_error = None;
    for address in addresses {
        match TcpStream::connect_timeout(&address, CONNECT_TIMEOUT) {
            Ok(stream) => return Ok(stream),
            Err(error) => last_error = Some(error),
        }
    }
    Err(last_error
        .unwrap_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no endpoint address")))
}
