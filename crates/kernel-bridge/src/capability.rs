//! Capability negotiation.
//!
//! A capability is a namespaced string (`agent.plan`, `memory.search`,
//! `section.media`) so new capabilities never need an enum change on
//! either side. Negotiation is fail-closed: a missing *required*
//! capability or an incompatible API major is an error, never a silent
//! downgrade. Missing *optional* capabilities are reported so the
//! caller can disable the corresponding feature honestly.

use crate::error::{BridgeError, BridgeResult};
use crate::version::ApiVersion;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Capability(pub String);

impl Capability {
    pub fn new(name: impl Into<String>) -> BridgeResult<Self> {
        let name = name.into();
        if Self::is_valid_name(&name) {
            Ok(Self(name))
        } else {
            Err(BridgeError::invalid_input(format!(
                "capability must be lowercase namespaced (domain.action): {name:?}"
            )))
        }
    }

    pub fn is_valid_name(name: &str) -> bool {
        let mut parts = name.split('.');
        let mut count = 0;
        for part in &mut parts {
            count += 1;
            if part.is_empty()
                || !part.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
            {
                return false;
            }
        }
        (2..=4).contains(&count)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}
impl fmt::Display for Capability {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}
impl From<&str> for Capability {
    /// Infallible convenience for known-good literals; use
    /// [`Capability::new`] for untrusted input.
    fn from(s: &str) -> Self {
        Self(s.to_string())
    }
}

/// Well-known capabilities. Sections/plugins may add their own
/// namespaced names without touching this list.
pub mod caps {
    use super::Capability;
    pub fn agent_plan() -> Capability { "agent.plan".into() }
    pub fn agent_execute() -> Capability { "agent.execute".into() }
    pub fn tools_call() -> Capability { "tools.call".into() }
    pub fn tools_list() -> Capability { "tools.list".into() }
    pub fn memory_read() -> Capability { "memory.read".into() }
    pub fn memory_write() -> Capability { "memory.write".into() }
    pub fn memory_search() -> Capability { "memory.search".into() }
    pub fn monitor_report() -> Capability { "monitor.report".into() }
    pub fn events_publish() -> Capability { "events.publish".into() }
    pub fn events_subscribe() -> Capability { "events.subscribe".into() }
    pub fn section(id: &str) -> Capability { Capability(format!("section.{id}")) }
}

/// What a host offers during negotiation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CapabilityOffer {
    pub api: ApiVersion,
    #[serde(default)]
    pub capabilities: BTreeSet<Capability>,
}

/// What a peer (kernel, plugin, section) needs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CapabilityRequest {
    /// Oldest API the peer was built against.
    pub api: ApiVersion,
    #[serde(default)]
    pub required: BTreeSet<Capability>,
    #[serde(default)]
    pub optional: BTreeSet<Capability>,
}

/// Successful negotiation outcome.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Negotiated {
    /// API version both sides will speak (the peer's, since the host
    /// can serve it; the host must not use newer additions).
    pub api: ApiVersion,
    pub granted: BTreeSet<Capability>,
    /// Optional capabilities the host does not offer. The caller must
    /// disable those features, not pretend they work.
    pub missing_optional: BTreeSet<Capability>,
}

pub fn negotiate(offer: &CapabilityOffer, request: &CapabilityRequest) -> BridgeResult<Negotiated> {
    if !offer.api.can_serve(request.api) {
        return Err(BridgeError::incompatible_api(format!(
            "host api {} cannot serve peer built against {}",
            offer.api, request.api
        )));
    }
    for cap in &request.required {
        if !offer.capabilities.contains(cap) {
            return Err(BridgeError::missing_capability(cap.as_str()));
        }
    }
    let granted: BTreeSet<_> = request
        .required
        .union(&request.optional)
        .filter(|c| offer.capabilities.contains(*c))
        .cloned()
        .collect();
    let missing_optional: BTreeSet<_> =
        request.optional.difference(&offer.capabilities).cloned().collect();
    Ok(Negotiated { api: request.api, granted, missing_optional })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn offer() -> CapabilityOffer {
        CapabilityOffer {
            api: ApiVersion::new(1, 1),
            capabilities: [caps::tools_call(), caps::memory_read()].into_iter().collect(),
        }
    }

    #[test]
    fn names_are_validated() {
        assert!(Capability::new("agent.plan").is_ok());
        assert!(Capability::new("section.media-tools").is_ok());
        assert!(Capability::new("AgentPlan").is_err());
        assert!(Capability::new("nodot").is_err());
        assert!(Capability::new("a..b").is_err());
        assert!(Capability::new("a.b.c.d.e").is_err());
    }

    #[test]
    fn negotiation_grants_and_reports_optional() {
        let req = CapabilityRequest {
            api: ApiVersion::new(1, 0),
            required: [caps::tools_call()].into_iter().collect(),
            optional: [caps::memory_search()].into_iter().collect(),
        };
        let n = negotiate(&offer(), &req).unwrap();
        assert_eq!(n.api, ApiVersion::new(1, 0));
        assert!(n.granted.contains(&caps::tools_call()));
        assert!(n.missing_optional.contains(&caps::memory_search()));
    }

    #[test]
    fn negotiation_fails_closed() {
        let req = CapabilityRequest {
            api: ApiVersion::new(2, 0),
            required: Default::default(),
            optional: Default::default(),
        };
        assert_eq!(negotiate(&offer(), &req).unwrap_err().code, "KERNEL_INCOMPATIBLE_API");
        let req = CapabilityRequest {
            api: ApiVersion::new(1, 0),
            required: [caps::agent_plan()].into_iter().collect(),
            optional: Default::default(),
        };
        assert_eq!(negotiate(&offer(), &req).unwrap_err().code, "KERNEL_MISSING_CAPABILITY");
    }
}
