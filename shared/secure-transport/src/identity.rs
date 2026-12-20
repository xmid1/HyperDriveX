//! Device identity generation and certificate fingerprints.
//!
//! The in-memory private key representation here is for host-side core tests
//! and callers that already obtained a protected key handle. Production Android
//! and Windows integrations must keep the signing key in Keystore or DPAPI/CNG;
//! this crate never persists private keys to disk.

use std::fmt;

use rcgen::{CertificateParams, DnType, KeyPair};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

pub const DEVICE_ID_LEN: usize = 16;
pub const FINGERPRINT_LEN: usize = 32;
const CERTIFICATE_SAN: &str = "hyperdrive.local";
const BUNDLE_MAGIC: &[u8; 8] = b"HDXIDV1\0";
const MAX_BUNDLE_FIELD_LEN: usize = 64 * 1024;

/// Errors creating or importing a device identity.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum IdentityError {
    RandomFailure,
    CertificateGeneration(String),
    InvalidCertificate,
    InvalidPrivateKey,
    InvalidDeviceId,
    InvalidBundle,
}

impl fmt::Display for IdentityError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::RandomFailure => formatter.write_str("system randomness unavailable"),
            Self::CertificateGeneration(reason) => {
                write!(formatter, "certificate generation failed: {reason}")
            }
            Self::InvalidCertificate => formatter.write_str("certificate DER is empty"),
            Self::InvalidPrivateKey => formatter.write_str("private key is invalid"),
            Self::InvalidDeviceId => formatter.write_str("device ID must be nonzero"),
            Self::InvalidBundle => formatter.write_str("identity bundle is invalid"),
        }
    }
}

impl std::error::Error for IdentityError {}

/// Returns the SHA-256 fingerprint of a DER-encoded X.509 certificate.
#[must_use]
pub fn certificate_fingerprint(certificate_der: &[u8]) -> [u8; FINGERPRINT_LEN] {
    let digest = Sha256::digest(certificate_der);
    let mut fingerprint = [0_u8; FINGERPRINT_LEN];
    fingerprint.copy_from_slice(&digest);
    fingerprint
}

/// A self-signed device identity used for mutual TLS 1.3.
pub struct DeviceIdentity {
    device_id: [u8; DEVICE_ID_LEN],
    certificate_der: Vec<u8>,
    private_key_der: Zeroizing<Vec<u8>>,
    fingerprint: [u8; FINGERPRINT_LEN],
}

impl fmt::Debug for DeviceIdentity {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("DeviceIdentity")
            .field("device_id", &hex_bytes(&self.device_id))
            .field("fingerprint", &hex_bytes(&self.fingerprint))
            .field("certificate_der_len", &self.certificate_der.len())
            .field("private_key", &"<redacted>")
            .finish()
    }
}

impl DeviceIdentity {
    /// Generates an ECDSA P-256 device identity with a random nonzero 16-byte
    /// device ID and a self-signed certificate bound to that ID.
    pub fn generate() -> Result<Self, IdentityError> {
        let mut device_id = [0_u8; DEVICE_ID_LEN];
        loop {
            getrandom::fill(&mut device_id).map_err(|_| IdentityError::RandomFailure)?;
            if device_id.iter().any(|byte| *byte != 0) {
                break;
            }
        }
        Self::generate_with_device_id(device_id)
    }

    /// Generates an identity for a caller-supplied nonzero device ID.
    pub fn generate_with_device_id(device_id: [u8; DEVICE_ID_LEN]) -> Result<Self, IdentityError> {
        if device_id.iter().all(|byte| *byte == 0) {
            return Err(IdentityError::InvalidDeviceId);
        }
        let key_pair = KeyPair::generate()
            .map_err(|error| IdentityError::CertificateGeneration(error.to_string()))?;
        let mut params = CertificateParams::new(vec![CERTIFICATE_SAN.to_owned()])
            .map_err(|error| IdentityError::CertificateGeneration(error.to_string()))?;
        params.distinguished_name.push(
            DnType::CommonName,
            format!("HyperDrive {}", hex_bytes(&device_id)),
        );
        let certificate = params
            .self_signed(&key_pair)
            .map_err(|error| IdentityError::CertificateGeneration(error.to_string()))?;
        let certificate_der = certificate.der().to_vec();
        let private_key_der = Zeroizing::new(key_pair.serialize_der());
        let fingerprint = certificate_fingerprint(&certificate_der);
        Ok(Self {
            device_id,
            certificate_der,
            private_key_der,
            fingerprint,
        })
    }

    /// Imports a DER certificate and PKCS#8 private key. Key custody is the
    /// caller's responsibility.
    ///
    /// The private key must parse and its public key must match the
    /// certificate's SubjectPublicKeyInfo; otherwise import fails.
    pub fn from_der(
        device_id: [u8; DEVICE_ID_LEN],
        certificate_der: Vec<u8>,
        private_key_der: Vec<u8>,
    ) -> Result<Self, IdentityError> {
        Self::from_der_parts(device_id, certificate_der, Zeroizing::new(private_key_der))
    }

    fn from_der_parts(
        device_id: [u8; DEVICE_ID_LEN],
        certificate_der: Vec<u8>,
        private_key_der: Zeroizing<Vec<u8>>,
    ) -> Result<Self, IdentityError> {
        if device_id.iter().all(|byte| *byte == 0) {
            return Err(IdentityError::InvalidDeviceId);
        }
        if certificate_der.is_empty() {
            return Err(IdentityError::InvalidCertificate);
        }
        if private_key_der.is_empty() {
            return Err(IdentityError::InvalidPrivateKey);
        }
        // Parse the key from a borrowed DER view so no extra plaintext copy of
        // the private key is created here.
        let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(private_key_der.as_slice()));
        let signing_key = rustls::crypto::ring::sign::any_supported_type(&key)
            .map_err(|_| IdentityError::InvalidPrivateKey)?;
        let certified_key = rustls::sign::CertifiedKey::new(
            vec![CertificateDer::from(certificate_der.clone())],
            signing_key,
        );
        match certified_key.keys_match() {
            Ok(()) => {}
            Err(rustls::Error::InvalidCertificate(_)) => {
                return Err(IdentityError::InvalidCertificate)
            }
            Err(_) => return Err(IdentityError::InvalidPrivateKey),
        }
        let fingerprint = certificate_fingerprint(&certificate_der);
        Ok(Self {
            device_id,
            certificate_der,
            private_key_der,
            fingerprint,
        })
    }

    /// Serializes the protected identity material for caller-managed
    /// encryption at rest. Callers must encrypt this bundle before storage and
    /// must not log it; the returned buffer is zeroized on drop.
    #[must_use]
    pub fn to_bundle(&self) -> Zeroizing<Vec<u8>> {
        let mut bundle = Zeroizing::new(Vec::with_capacity(
            BUNDLE_MAGIC.len()
                + DEVICE_ID_LEN
                + 8
                + self.certificate_der.len()
                + self.private_key_der.len(),
        ));
        bundle.extend_from_slice(BUNDLE_MAGIC);
        bundle.extend_from_slice(&self.device_id);
        bundle.extend_from_slice(
            &u32::try_from(self.certificate_der.len())
                .unwrap_or(u32::MAX)
                .to_be_bytes(),
        );
        bundle.extend_from_slice(&self.certificate_der);
        bundle.extend_from_slice(
            &u32::try_from(self.private_key_der.len())
                .unwrap_or(u32::MAX)
                .to_be_bytes(),
        );
        bundle.extend_from_slice(&self.private_key_der);
        bundle
    }

    /// Decodes a bundle previously produced by [`DeviceIdentity::to_bundle`].
    pub fn from_bundle(bundle: &[u8]) -> Result<Self, IdentityError> {
        let header_len = BUNDLE_MAGIC.len() + DEVICE_ID_LEN;
        if bundle.len() < header_len || &bundle[..BUNDLE_MAGIC.len()] != BUNDLE_MAGIC {
            return Err(IdentityError::InvalidBundle);
        }
        let mut device_id = [0_u8; DEVICE_ID_LEN];
        device_id.copy_from_slice(&bundle[BUNDLE_MAGIC.len()..header_len]);
        let mut offset = header_len;
        let certificate_der = read_bundle_field(bundle, &mut offset)?;
        let private_key_der = Zeroizing::new(read_bundle_field(bundle, &mut offset)?);
        if offset != bundle.len() {
            return Err(IdentityError::InvalidBundle);
        }
        Self::from_der_parts(device_id, certificate_der, private_key_der).map_err(|error| {
            match error {
                IdentityError::InvalidDeviceId
                | IdentityError::InvalidCertificate
                | IdentityError::InvalidPrivateKey => IdentityError::InvalidBundle,
                other => other,
            }
        })
    }

    #[must_use]
    pub const fn device_id(&self) -> &[u8; DEVICE_ID_LEN] {
        &self.device_id
    }

    #[must_use]
    pub fn certificate_der(&self) -> &[u8] {
        &self.certificate_der
    }

    #[must_use]
    pub const fn fingerprint(&self) -> &[u8; FINGERPRINT_LEN] {
        &self.fingerprint
    }

    pub(crate) fn certificate_chain(&self) -> Vec<rustls::pki_types::CertificateDer<'static>> {
        vec![self.certificate_der.clone().into()]
    }

    pub(crate) fn private_key(&self) -> Result<PrivateKeyDer<'static>, IdentityError> {
        // rustls requires an owned key. Its ring provider wraps the DER in
        // `Zeroizing` before parsing, so this copy is wiped by rustls.
        Ok(PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(
            self.private_key_der.to_vec(),
        )))
    }
}

fn read_bundle_field(bundle: &[u8], offset: &mut usize) -> Result<Vec<u8>, IdentityError> {
    let length_end = offset.checked_add(4).ok_or(IdentityError::InvalidBundle)?;
    let length_bytes = bundle
        .get(*offset..length_end)
        .ok_or(IdentityError::InvalidBundle)?;
    let mut raw = [0_u8; 4];
    raw.copy_from_slice(length_bytes);
    let length =
        usize::try_from(u32::from_be_bytes(raw)).map_err(|_| IdentityError::InvalidBundle)?;
    if length == 0 || length > MAX_BUNDLE_FIELD_LEN {
        return Err(IdentityError::InvalidBundle);
    }
    let end = length_end
        .checked_add(length)
        .ok_or(IdentityError::InvalidBundle)?;
    let field = bundle
        .get(length_end..end)
        .ok_or(IdentityError::InvalidBundle)?
        .to_vec();
    *offset = end;
    Ok(field)
}

fn hex_bytes(bytes: &[u8]) -> String {
    use std::fmt::Write as _;

    let mut output = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(&mut output, "{byte:02x}");
    }
    output
}
