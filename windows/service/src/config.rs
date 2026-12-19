//! Service paths, persistent configuration, and atomic file helpers.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use hyperdrive_control_api::default_data_dir;
use serde::{Deserialize, Serialize};

use crate::error::ServiceError;

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Directory layout used by the HyperDrive Windows service.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServicePaths {
    root: PathBuf,
}

impl ServicePaths {
    #[must_use]
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    /// Uses `HYPERDRIVEX_DATA_DIR` when set, otherwise
    /// `%ProgramData%\HyperDriveX` on Windows.
    #[must_use]
    pub fn default_location() -> Self {
        Self::new(default_data_dir())
    }

    #[must_use]
    pub fn root(&self) -> &Path {
        &self.root
    }

    #[must_use]
    pub fn config_file(&self) -> PathBuf {
        self.root.join("config.json")
    }

    #[must_use]
    pub fn identity_file(&self) -> PathBuf {
        self.root.join("identity.dpapi")
    }

    #[must_use]
    pub fn paired_file(&self) -> PathBuf {
        self.root.join("paired_servers.json")
    }

    #[must_use]
    pub fn control_token_file(&self) -> PathBuf {
        hyperdrive_control_api::control_token_path(&self.root)
    }

    #[must_use]
    pub fn vault_dir(&self) -> PathBuf {
        self.root.join("vault")
    }

    #[must_use]
    pub fn vault_file(&self) -> PathBuf {
        self.vault_dir().join("vault.hdx")
    }

    #[must_use]
    pub fn vault_meta_file(&self) -> PathBuf {
        self.vault_dir().join("vault.meta.json")
    }

    #[must_use]
    pub fn vault_key_file(&self) -> PathBuf {
        self.vault_dir().join("vault.key.dpapi")
    }

    #[must_use]
    pub fn log_file(&self) -> PathBuf {
        self.root.join("service.log")
    }

    /// Creates the root and vault directories.
    pub fn ensure_directories(&self) -> Result<(), ServiceError> {
        fs::create_dir_all(&self.root)?;
        fs::create_dir_all(self.vault_dir())?;
        Ok(())
    }
}

/// Persistent service configuration stored as `config.json`.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct ServiceConfig {
    /// Loopback TCP address for the desktop control API.
    pub bind_addr: String,
    /// Default vault display name suggested by the desktop app.
    pub vault_name: String,
    /// Client-reported HDP device name for this Windows computer.
    pub client_device_name: String,
    /// HDP client application name.
    pub client_name: String,
    /// When true, the service starts the optional kernel driver bridge loop.
    pub driver_bridge: bool,
    /// When true, Gaming Mode is enabled: the driver bridge yields on idle
    /// polls instead of sleeping (lower wake-up latency at the cost of CPU)
    /// and the desktop app highlights game-library guidance. Persisted; see
    /// `ControlCommand::SetGamingMode`.
    pub gaming_mode: bool,
    /// When true, the runtime starts the loopback iSCSI target that exports
    /// the paired phone's HDP block device to Windows' built-in iSCSI
    /// Initiator. Toggled through `ControlCommand::SetIscsi`.
    pub iscsi_enabled: bool,
    /// Loopback TCP address for the iSCSI target listener.
    pub iscsi_bind_addr: String,
    /// IQN exported by the iSCSI target.
    pub iscsi_target_name: String,
    /// When true, the exported disk rejects writes and UNMAP.
    pub iscsi_read_only: bool,
}

impl Default for ServiceConfig {
    fn default() -> Self {
        Self {
            bind_addr: hyperdrive_control_api::DEFAULT_CONTROL_ADDR.to_owned(),
            vault_name: "HyperDrive Vault".to_owned(),
            client_device_name: default_client_device_name(),
            client_name: "HyperDrive Desktop".to_owned(),
            driver_bridge: false,
            gaming_mode: false,
            iscsi_enabled: false,
            iscsi_bind_addr: hyperdrive_control_api::DEFAULT_ISCSI_BIND_ADDR.to_owned(),
            iscsi_target_name: hyperdrive_control_api::DEFAULT_ISCSI_TARGET_NAME.to_owned(),
            iscsi_read_only: false,
        }
    }
}

impl ServiceConfig {
    /// Loads `config.json` or writes the defaults when it does not exist.
    pub fn load_or_create(paths: &ServicePaths) -> Result<Self, ServiceError> {
        let path = paths.config_file();
        if path.exists() {
            let config = Self::load_from(&path)?;
            return Ok(config);
        }
        let config = Self::default();
        config.save_to(&path)?;
        Ok(config)
    }

    /// Loads and validates a configuration file.
    pub fn load_from(path: &Path) -> Result<Self, ServiceError> {
        let bytes = fs::read(path)?;
        let config: Self = serde_json::from_slice(&bytes)
            .map_err(|error| ServiceError::Config(format!("invalid config.json: {error}")))?;
        config.validate()?;
        Ok(config)
    }

    /// Validates and atomically writes the configuration file.
    pub fn save_to(&self, path: &Path) -> Result<(), ServiceError> {
        self.validate()?;
        let bytes = serde_json::to_vec_pretty(self)
            .map_err(|error| ServiceError::Config(format!("serialize config: {error}")))?;
        atomic_write(path, &bytes)
    }

    /// Validates addresses and display names.
    pub fn validate(&self) -> Result<(), ServiceError> {
        let address: SocketAddr = self
            .bind_addr
            .parse()
            .map_err(|_| ServiceError::Config("bind_addr is not a socket address".to_owned()))?;
        if !address.ip().is_loopback() {
            return Err(ServiceError::Config(
                "bind_addr must be a loopback address".to_owned(),
            ));
        }
        if self.vault_name.trim().is_empty() || self.vault_name.len() > 128 {
            return Err(ServiceError::Config(
                "vault_name must be 1..=128 bytes".to_owned(),
            ));
        }
        if self.client_device_name.trim().is_empty() || self.client_device_name.len() > 64 {
            return Err(ServiceError::Config(
                "client_device_name must be 1..=64 bytes".to_owned(),
            ));
        }
        if self.client_name.trim().is_empty() || self.client_name.len() > 64 {
            return Err(ServiceError::Config(
                "client_name must be 1..=64 bytes".to_owned(),
            ));
        }
        let iscsi_address: SocketAddr = self.iscsi_bind_addr.parse().map_err(|_| {
            ServiceError::Config("iscsi_bind_addr is not a socket address".to_owned())
        })?;
        if !iscsi_address.ip().is_loopback() {
            return Err(ServiceError::Config(
                "iscsi_bind_addr must be a loopback address".to_owned(),
            ));
        }
        if address.port() != 0 && address == iscsi_address {
            return Err(ServiceError::Config(
                "iscsi_bind_addr must not conflict with bind_addr".to_owned(),
            ));
        }
        let target = &self.iscsi_target_name;
        let valid_target = (5..=223).contains(&target.len())
            && target.starts_with("iqn.")
            && target.bytes().all(|byte| byte.is_ascii_graphic());
        if !valid_target {
            return Err(ServiceError::Config(
                "iscsi_target_name must be an ASCII IQN of 5..=223 characters starting with \"iqn.\""
                    .to_owned(),
            ));
        }
        Ok(())
    }
}

/// Atomically replaces `path` with `bytes` via a same-directory temp file.
pub(crate) fn atomic_write(path: &Path, bytes: &[u8]) -> Result<(), ServiceError> {
    let parent = path
        .parent()
        .ok_or_else(|| ServiceError::Config("target path has no parent directory".to_owned()))?;
    fs::create_dir_all(parent)?;
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| ServiceError::Config("target path has no file name".to_owned()))?;
    let counter = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let temp = parent.join(format!(".{file_name}.tmp-{}-{counter}", std::process::id()));
    let result = (|| -> Result<(), ServiceError> {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temp, path)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}

fn default_client_device_name() -> String {
    std::env::var("COMPUTERNAME")
        .ok()
        .filter(|name| !name.trim().is_empty() && name.len() <= 64)
        .unwrap_or_else(|| "Windows PC".to_owned())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    fn rejects_non_loopback_control_bind() {
        let mut config = ServiceConfig {
            bind_addr: "0.0.0.0:47610".to_owned(),
            ..ServiceConfig::default()
        };
        assert!(config.validate().is_err());
        config.bind_addr = "127.0.0.1:47610".to_owned();
        config.validate().unwrap();
        config.bind_addr = "[::1]:47610".to_owned();
        config.validate().unwrap();
    }

    #[test]
    fn missing_gaming_mode_defaults_to_false_and_roundtrips() {
        let directory = std::env::temp_dir().join(format!(
            "hyperdrive-service-config-gaming-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&directory);
        fs::create_dir_all(&directory).unwrap();
        let path = directory.join("config.json");
        fs::write(
            &path,
            br#"{"bind_addr":"127.0.0.1:47610","vault_name":"HyperDrive Vault",
                "client_device_name":"PC","client_name":"HyperDrive Desktop",
                "driver_bridge":false}"#,
        )
        .unwrap();
        let config = ServiceConfig::load_from(&path).unwrap();
        assert!(!config.gaming_mode);
        assert!(!config.iscsi_enabled);
        assert!(!config.iscsi_read_only);
        assert_eq!(
            config.iscsi_bind_addr,
            hyperdrive_control_api::DEFAULT_ISCSI_BIND_ADDR
        );
        assert_eq!(
            config.iscsi_target_name,
            hyperdrive_control_api::DEFAULT_ISCSI_TARGET_NAME
        );
        let mut updated = config;
        updated.gaming_mode = true;
        updated.save_to(&path).unwrap();
        assert!(ServiceConfig::load_from(&path).unwrap().gaming_mode);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn iscsi_settings_default_and_roundtrip() {
        let directory = std::env::temp_dir().join(format!(
            "hyperdrive-service-config-iscsi-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&directory);
        fs::create_dir_all(&directory).unwrap();
        let path = directory.join("config.json");
        let defaults = ServiceConfig::default();
        assert!(!defaults.iscsi_enabled);
        assert!(!defaults.iscsi_read_only);
        assert_eq!(
            defaults.iscsi_bind_addr,
            hyperdrive_control_api::DEFAULT_ISCSI_BIND_ADDR
        );
        assert_eq!(
            defaults.iscsi_target_name,
            hyperdrive_control_api::DEFAULT_ISCSI_TARGET_NAME
        );
        defaults.save_to(&path).unwrap();
        let loaded = ServiceConfig::load_from(&path).unwrap();
        assert_eq!(loaded, defaults);

        let mut updated = loaded;
        updated.iscsi_enabled = true;
        updated.iscsi_bind_addr = "127.0.0.1:3261".to_owned();
        updated.iscsi_target_name = "iqn.2026-01.local.hyperdrive:phone1".to_owned();
        updated.iscsi_read_only = true;
        updated.save_to(&path).unwrap();
        let loaded = ServiceConfig::load_from(&path).unwrap();
        assert!(loaded.iscsi_enabled);
        assert!(loaded.iscsi_read_only);
        assert_eq!(loaded.iscsi_bind_addr, "127.0.0.1:3261");
        assert_eq!(
            loaded.iscsi_target_name,
            "iqn.2026-01.local.hyperdrive:phone1"
        );
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn rejects_invalid_iscsi_settings() {
        let defaults = ServiceConfig::default();
        defaults.validate().unwrap();

        let mut config = ServiceConfig {
            iscsi_bind_addr: "0.0.0.0:3260".to_owned(),
            ..ServiceConfig::default()
        };
        assert!(config.validate().is_err());
        config.iscsi_bind_addr = "192.168.1.5:3260".to_owned();
        assert!(config.validate().is_err());
        config.iscsi_bind_addr = "not-an-address".to_owned();
        assert!(config.validate().is_err());
        config.iscsi_bind_addr = "[::1]:3260".to_owned();
        config.validate().unwrap();

        let mut config = ServiceConfig {
            iscsi_target_name: "not-an-iqn".to_owned(),
            ..ServiceConfig::default()
        };
        assert!(config.validate().is_err());
        config.iscsi_target_name = "iqn.".to_owned();
        assert!(config.validate().is_err());
        config.iscsi_target_name = format!("iqn.{}", "a".repeat(224));
        assert!(config.validate().is_err());
        config.iscsi_target_name = "iqn.2026-01.local.hyperdrive:bad name".to_owned();
        assert!(config.validate().is_err());
        config.iscsi_target_name = hyperdrive_control_api::DEFAULT_ISCSI_TARGET_NAME.to_owned();
        config.validate().unwrap();

        // The iSCSI listener may not share the control API's exact address.
        let mut config = ServiceConfig {
            bind_addr: "127.0.0.1:3260".to_owned(),
            iscsi_bind_addr: "127.0.0.1:3260".to_owned(),
            ..ServiceConfig::default()
        };
        assert!(config.validate().is_err());
        config.iscsi_bind_addr = "127.0.0.1:3261".to_owned();
        config.validate().unwrap();
        // An ephemeral control port (0) cannot conflict with a fixed one.
        config.bind_addr = "127.0.0.1:0".to_owned();
        config.iscsi_bind_addr = "127.0.0.1:0".to_owned();
        config.validate().unwrap();
    }

    #[test]
    fn atomic_write_replaces_existing_file() {
        let directory = std::env::temp_dir().join(format!(
            "hyperdrive-service-config-test-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&directory);
        fs::create_dir_all(&directory).unwrap();
        let path = directory.join("sample.json");
        atomic_write(&path, b"first").unwrap();
        atomic_write(&path, b"second").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"second");
        let _ = fs::remove_dir_all(&directory);
    }
}
