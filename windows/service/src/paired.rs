//! Persistent list of paired HyperDrive servers.

use std::fs;
use std::path::Path;

use hyperdrive_control_api::PairedServerSummary;
use serde::{Deserialize, Serialize};

use crate::config::atomic_write;
use crate::error::ServiceError;

const PAIRED_FILE_VERSION: u32 = 1;
const DEFAULT_SERVER_NAME: &str = "HyperDrive Phone";
const MAX_SERVER_NAME_CHARS: usize = 64;

/// Stored record for one paired server.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct PairedServerRecord {
    pub server_id: String,
    pub name: String,
    pub endpoint: String,
    pub fingerprint: String,
    pub paired_at_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_connected_ms: Option<u64>,
}

impl PairedServerRecord {
    /// Returns the public summary sent over the control API.
    #[must_use]
    pub fn summary(&self) -> PairedServerSummary {
        PairedServerSummary {
            server_id: self.server_id.clone(),
            name: self.name.clone(),
            endpoint: self.endpoint.clone(),
            fingerprint: self.fingerprint.clone(),
            paired_at_ms: self.paired_at_ms,
            last_connected_ms: self.last_connected_ms,
        }
    }

    /// Decodes the pinned server fingerprint.
    pub fn fingerprint_bytes(&self) -> Result<[u8; 32], ServiceError> {
        decode_fingerprint(&self.fingerprint)
    }
}

#[derive(Serialize, Deserialize)]
struct PairedFile {
    version: u32,
    servers: Vec<PairedServerRecord>,
}

/// Returns the stable server identifier for a certificate fingerprint.
#[must_use]
pub fn server_id_for_fingerprint(fingerprint: &[u8; 32]) -> String {
    hex::encode(fingerprint)
}

/// Normalizes a user-supplied server display name.
pub fn normalize_server_name(name: Option<&str>) -> Result<String, ServiceError> {
    match name {
        Some(raw) => {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                return Err(ServiceError::InvalidRequest(
                    "server name must not be empty".to_owned(),
                ));
            }
            if trimmed.chars().count() > MAX_SERVER_NAME_CHARS {
                return Err(ServiceError::InvalidRequest(format!(
                    "server name must be at most {MAX_SERVER_NAME_CHARS} characters"
                )));
            }
            Ok(trimmed.to_owned())
        }
        None => Ok(DEFAULT_SERVER_NAME.to_owned()),
    }
}

/// Loads the paired-server list. A missing file yields an empty list.
pub fn load_paired(path: &Path) -> Result<Vec<PairedServerRecord>, ServiceError> {
    if !path.exists() {
        return Ok(Vec::new());
    }
    let bytes = fs::read(path)?;
    let file: PairedFile = serde_json::from_slice(&bytes).map_err(|error| {
        ServiceError::InvalidRequest(format!("invalid paired_servers.json: {error}"))
    })?;
    if file.version != PAIRED_FILE_VERSION {
        return Err(ServiceError::InvalidRequest(format!(
            "unsupported paired_servers.json version {}",
            file.version
        )));
    }
    for record in &file.servers {
        validate_record(record)?;
    }
    Ok(file.servers)
}

/// Atomically saves the paired-server list.
pub fn save_paired(path: &Path, servers: &[PairedServerRecord]) -> Result<(), ServiceError> {
    for record in servers {
        validate_record(record)?;
    }
    let file = PairedFile {
        version: PAIRED_FILE_VERSION,
        servers: servers.to_vec(),
    };
    let bytes = serde_json::to_vec_pretty(&file)
        .map_err(|error| ServiceError::Internal(format!("serialize paired servers: {error}")))?;
    atomic_write(path, &bytes)
}

/// Inserts or updates a paired server and saves the list.
pub fn upsert_pairing(
    path: &Path,
    servers: &mut Vec<PairedServerRecord>,
    fingerprint: [u8; 32],
    endpoint: &str,
    name: Option<&str>,
    paired_at_ms: u64,
) -> Result<PairedServerRecord, ServiceError> {
    let server_id = server_id_for_fingerprint(&fingerprint);
    let fingerprint_hex = server_id.clone();
    let normalized_name = if let Some(existing) = servers.iter().find(|s| s.server_id == server_id)
    {
        match name {
            Some(raw) => normalize_server_name(Some(raw))?,
            None => existing.name.clone(),
        }
    } else {
        normalize_server_name(name)?
    };
    let record = PairedServerRecord {
        server_id: server_id.clone(),
        name: normalized_name,
        endpoint: endpoint.to_owned(),
        fingerprint: fingerprint_hex,
        paired_at_ms,
        last_connected_ms: servers
            .iter()
            .find(|s| s.server_id == server_id)
            .and_then(|existing| existing.last_connected_ms),
    };
    validate_record(&record)?;
    if let Some(existing) = servers.iter_mut().find(|s| s.server_id == server_id) {
        *existing = record.clone();
    } else {
        servers.push(record.clone());
    }
    save_paired(path, servers)?;
    Ok(record)
}

/// Decodes a 64-character lowercase hex fingerprint and rejects all-zero pins.
pub fn decode_fingerprint(text: &str) -> Result<[u8; 32], ServiceError> {
    if text.len() != 64 {
        return Err(ServiceError::InvalidRequest(
            "fingerprint must be 64 hex characters".to_owned(),
        ));
    }
    let bytes = hex::decode(text)
        .map_err(|_| ServiceError::InvalidRequest("fingerprint is not valid hex".to_owned()))?;
    let fingerprint: [u8; 32] = bytes
        .try_into()
        .map_err(|_| ServiceError::InvalidRequest("fingerprint must be 32 bytes".to_owned()))?;
    if fingerprint.iter().all(|byte| *byte == 0) {
        return Err(ServiceError::InvalidRequest(
            "fingerprint must not be all zero".to_owned(),
        ));
    }
    Ok(fingerprint)
}

fn validate_record(record: &PairedServerRecord) -> Result<(), ServiceError> {
    let fingerprint = decode_fingerprint(&record.fingerprint)?;
    if record.server_id != server_id_for_fingerprint(&fingerprint) {
        return Err(ServiceError::InvalidRequest(
            "paired server id does not match its fingerprint".to_owned(),
        ));
    }
    if record.name.trim().is_empty() || record.name.chars().count() > MAX_SERVER_NAME_CHARS {
        return Err(ServiceError::InvalidRequest(
            "paired server name is invalid".to_owned(),
        ));
    }
    if record.endpoint.is_empty() || record.endpoint.len() > 512 {
        return Err(ServiceError::InvalidRequest(
            "paired server endpoint is invalid".to_owned(),
        ));
    }
    Ok(())
}
