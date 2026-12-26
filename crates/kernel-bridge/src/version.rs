//! Versioned API surface.
//!
//! The bridge API is versioned with exactly two numbers (`v1.0`), the
//! same rule the rest of the project uses for user-visible versions.
//! Compatibility contract:
//! - same major => compatible; a host may serve any minor `<=` its own
//!   by simply not using newer additions;
//! - different major => incompatible, negotiation must fail closed
//!   rather than guess.

use serde::{Deserialize, Serialize};
use std::fmt;

/// Version of this bridge API implemented by this build.
pub const API_VERSION: ApiVersion = ApiVersion { major: 1, minor: 0 };

/// Oldest API version this build can still serve.
pub const MIN_SUPPORTED_API: ApiVersion = ApiVersion { major: 1, minor: 0 };

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct ApiVersion {
    pub major: u16,
    pub minor: u16,
}

impl ApiVersion {
    pub const fn new(major: u16, minor: u16) -> Self {
        Self { major, minor }
    }

    /// Can a host implementing `self` serve a peer that requires
    /// `required` (i.e. was built against that version)?
    pub fn can_serve(self, required: ApiVersion) -> bool {
        self.major == required.major && self.minor >= required.minor
    }

    /// Parse `"1.0"` / `"v1.0"`. Three-number forms are rejected on
    /// purpose: versions in this project are exactly two numbers.
    pub fn parse(text: &str) -> Result<Self, String> {
        let t = text.trim().strip_prefix('v').unwrap_or(text.trim());
        // Canonical digits only: u16::from_str accepts "+1", and
        // "01" would give one version two spellings.
        fn part(p: &str) -> Option<u16> {
            if p.is_empty()
                || !p.bytes().all(|b| b.is_ascii_digit())
                || (p.len() > 1 && p.starts_with('0'))
            {
                return None;
            }
            p.parse::<u16>().ok()
        }
        let mut parts = t.split('.');
        let major = parts.next().and_then(part);
        let minor = parts.next().and_then(part);
        match (major, minor, parts.next()) {
            (Some(major), Some(minor), None) => Ok(Self { major, minor }),
            _ => Err(format!("invalid two-number version: {text:?}")),
        }
    }
}

impl fmt::Display for ApiVersion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "v{}.{}", self.major, self.minor)
    }
}

impl Default for ApiVersion {
    fn default() -> Self {
        API_VERSION
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_two_number_only() {
        assert_eq!(ApiVersion::parse("v1.0").unwrap(), API_VERSION);
        assert_eq!(ApiVersion::parse("2.3").unwrap(), ApiVersion::new(2, 3));
        assert!(ApiVersion::parse("1.0.0").is_err());
        assert!(ApiVersion::parse("1").is_err());
        assert!(ApiVersion::parse("x.y").is_err());
        assert!(ApiVersion::parse("+1.0").is_err());
        assert!(ApiVersion::parse("01.0").is_err());
        assert!(ApiVersion::parse("1.00").is_err());
    }

    #[test]
    fn compatibility_rules() {
        let host = ApiVersion::new(1, 2);
        assert!(host.can_serve(ApiVersion::new(1, 0)));
        assert!(host.can_serve(ApiVersion::new(1, 2)));
        assert!(!host.can_serve(ApiVersion::new(1, 3)));
        assert!(!host.can_serve(ApiVersion::new(2, 0)));
        assert!(!host.can_serve(ApiVersion::new(0, 9)));
    }
}
