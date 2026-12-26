//! Lifecycle: `init -> start -> stop`, plus health.
//!
//! The state machine is explicit and fail-closed: starting before init
//! or stopping twice is an error with a stable code, so embedders find
//! wiring bugs immediately instead of at first tool call.

use crate::error::{BridgeError, BridgeResult};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum LifecycleState {
    Uninitialized,
    Initialized,
    Running,
    Stopped,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum HealthStatus {
    Healthy,
    Degraded,
    Unhealthy,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Health {
    pub status: HealthStatus,
    pub state: LifecycleState,
    #[serde(default)]
    pub detail: String,
}

impl Health {
    pub fn healthy(state: LifecycleState) -> Self {
        Self { status: HealthStatus::Healthy, state, detail: String::new() }
    }
    /// Worst-of aggregation for a host reporting many components.
    pub fn worst<'a>(items: impl IntoIterator<Item = &'a Health>, state: LifecycleState) -> Health {
        // Empty aggregation must still reflect the state itself: an
        // unstarted/failed component with no children is not Healthy.
        let mut status = match state {
            LifecycleState::Running | LifecycleState::Initialized => HealthStatus::Healthy,
            LifecycleState::Uninitialized | LifecycleState::Stopped => HealthStatus::Degraded,
            LifecycleState::Failed => HealthStatus::Unhealthy,
        };
        let mut details = Vec::new();
        for h in items {
            if h.status > status {
                status = h.status;
            }
            if h.status != HealthStatus::Healthy && !h.detail.is_empty() {
                details.push(h.detail.clone());
            }
        }
        Health { status, state, detail: details.join("; ") }
    }
}

/// Configuration handed to `init`. Plain JSON so each section/kernel
/// can define its own keys without a bridge release.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct InitConfig {
    #[serde(default)]
    pub values: serde_json::Value,
}

pub trait Lifecycle {
    fn state(&self) -> LifecycleState;
    fn init(&mut self, config: &InitConfig) -> BridgeResult<()>;
    fn start(&mut self) -> BridgeResult<()>;
    fn stop(&mut self) -> BridgeResult<()>;
    fn health(&self) -> Health {
        let state = self.state();
        let status = match state {
            LifecycleState::Running | LifecycleState::Initialized => HealthStatus::Healthy,
            LifecycleState::Uninitialized | LifecycleState::Stopped => HealthStatus::Degraded,
            LifecycleState::Failed => HealthStatus::Unhealthy,
        };
        Health { status, state, detail: String::new() }
    }
}

/// Reusable state guard: embed in a component and call `transition`
/// at the top of each lifecycle method.
#[derive(Debug, Clone, Copy)]
pub struct LifecycleGuard {
    state: LifecycleState,
}

impl Default for LifecycleGuard {
    fn default() -> Self {
        Self::new()
    }
}

impl LifecycleGuard {
    pub fn new() -> Self {
        Self { state: LifecycleState::Uninitialized }
    }
    pub fn state(&self) -> LifecycleState {
        self.state
    }
    pub fn init(&mut self) -> BridgeResult<()> {
        match self.state {
            LifecycleState::Uninitialized | LifecycleState::Stopped => {
                self.state = LifecycleState::Initialized;
                Ok(())
            }
            s => Err(BridgeError::invalid_state(format!("init not allowed from {s:?}"))),
        }
    }
    pub fn start(&mut self) -> BridgeResult<()> {
        match self.state {
            LifecycleState::Initialized => {
                self.state = LifecycleState::Running;
                Ok(())
            }
            s => Err(BridgeError::invalid_state(format!("start requires init first (state {s:?})"))),
        }
    }
    pub fn stop(&mut self) -> BridgeResult<()> {
        match self.state {
            LifecycleState::Running | LifecycleState::Initialized => {
                self.state = LifecycleState::Stopped;
                Ok(())
            }
            s => Err(BridgeError::invalid_state(format!("stop not allowed from {s:?}"))),
        }
    }
    pub fn fail(&mut self) {
        self.state = LifecycleState::Failed;
    }
    /// Host-only bookkeeping: `KernelHost` drives many sections and
    /// must land in the state the sections actually reached after a
    /// rollback / partial stop, which the single-component transitions
    /// above cannot express. Not public API.
    pub(crate) fn force_state(&mut self, state: LifecycleState) {
        self.state = state;
    }
    pub fn require_running(&self, what: &str) -> BridgeResult<()> {
        if self.state == LifecycleState::Running {
            Ok(())
        } else {
            Err(BridgeError::invalid_state(format!("{what} requires Running, state is {:?}", self.state)))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guard_enforces_order_and_restart() {
        let mut g = LifecycleGuard::new();
        assert!(g.start().is_err());
        assert!(g.stop().is_err());
        g.init().unwrap();
        assert!(g.init().is_err());
        g.start().unwrap();
        g.require_running("call").unwrap();
        g.stop().unwrap();
        assert!(g.stop().is_err());
        // Restart after a clean stop is allowed.
        g.init().unwrap();
        g.start().unwrap();
    }

    #[test]
    fn health_worst_of() {
        let ok = Health::healthy(LifecycleState::Running);
        let bad = Health {
            status: HealthStatus::Degraded,
            state: LifecycleState::Running,
            detail: "slow".into(),
        };
        let agg = Health::worst([&ok, &bad], LifecycleState::Running);
        assert_eq!(agg.status, HealthStatus::Degraded);
        assert_eq!(agg.detail, "slow");
        let empty: [&Health; 0] = [];
        assert_eq!(Health::worst(empty, LifecycleState::Failed).status, HealthStatus::Unhealthy);
        assert_eq!(Health::worst(empty, LifecycleState::Stopped).status, HealthStatus::Degraded);
        assert_eq!(Health::worst(empty, LifecycleState::Running).status, HealthStatus::Healthy);
    }
}
