//! One error type for the whole bridge, with stable machine-readable
//! codes so a monitor (or the kernel) can classify failures without
//! parsing message text.

use serde::{Deserialize, Serialize};
use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BridgeError {
    /// Stable code, e.g. `KERNEL_INCOMPATIBLE_API`. Never rename a
    /// published code; add new ones instead.
    pub code: String,
    pub message: String,
}

impl BridgeError {
    pub fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self { code: code.into(), message: message.into() }
    }
    pub fn incompatible_api(msg: impl Into<String>) -> Self {
        Self::new("KERNEL_INCOMPATIBLE_API", msg)
    }
    pub fn missing_capability(cap: &str) -> Self {
        Self::new("KERNEL_MISSING_CAPABILITY", format!("required capability not offered: {cap}"))
    }
    pub fn invalid_state(msg: impl Into<String>) -> Self {
        Self::new("KERNEL_INVALID_LIFECYCLE_STATE", msg)
    }
    pub fn not_found(what: &str, id: &str) -> Self {
        Self::new("KERNEL_NOT_FOUND", format!("{what} not found: {id}"))
    }
    pub fn invalid_input(msg: impl Into<String>) -> Self {
        Self::new("KERNEL_INVALID_INPUT", msg)
    }
    pub fn tool_failed(msg: impl Into<String>) -> Self {
        Self::new("KERNEL_TOOL_FAILED", msg)
    }
}

impl fmt::Display for BridgeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "[{}] {}", self.code, self.message)
    }
}
impl std::error::Error for BridgeError {}

pub type BridgeResult<T> = Result<T, BridgeError>;
