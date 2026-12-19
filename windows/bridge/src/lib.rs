//! Platform-neutral driver/user-mode bridge contract.
//!
//! This crate defines the version 1 bridge request/result model and a
//! sans-I/O controller that enforces request validation, in-flight limits,
//! job state transitions, and response/result matching. It does not define
//! the Windows IOCTL ABI and does not perform any I/O.

#![forbid(unsafe_code)]

mod adapter;
mod bridge;
mod controller;

pub use adapter::{bridge_request_to_translator, translator_result_to_bridge};
pub use bridge::{BridgeConfig, BridgeError, BridgeJobState, BridgeRequest, BridgeResult};
pub use controller::BridgeController;
