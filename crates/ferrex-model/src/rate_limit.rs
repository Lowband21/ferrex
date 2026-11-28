//! Rate-limit configuration and runtime policy DTOs.
//!
//! These types bridge configuration loading, server enforcement, and API/admin
//! reporting for per-endpoint limits and trusted source handling.

use std::net::IpAddr;
use std::time::Duration;

use uuid::Uuid;

#[cfg(feature = "serde")]
use serde::{Deserialize, Serialize};

/// Rate limiting algorithm type.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub enum RateLimitAlgorithm {
    /// Sliding window log algorithm (most accurate).
    SlidingWindowLog,
    /// Token bucket algorithm (allows bursts).
    TokenBucket,
    /// Fixed window counter (simplest).
    FixedWindow,
    /// Leaky bucket algorithm (smooth rate).
    LeakyBucket,
}

/// Identifier for rate limiting (IP, user_id, device_id, etc.).
#[derive(Debug, Clone, Hash, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub enum RateLimitKey {
    /// IP address based limiting.
    IpAddress(String),
    /// User ID based limiting.
    UserId(Uuid),
    /// Device ID based limiting.
    DeviceId(Uuid),
    /// Combined key for more granular control.
    Combined {
        ip: Option<String>,
        user_id: Option<Uuid>,
        device_id: Option<Uuid>,
    },
    /// Custom key for flexibility.
    Custom(String),
}

impl RateLimitKey {
    /// Create a cache key for Redis.
    pub fn to_cache_key(&self, namespace: &str) -> String {
        match self {
            Self::IpAddress(ip) => format!("{}:ip:{}", namespace, ip),
            Self::UserId(id) => format!("{}:user:{}", namespace, id),
            Self::DeviceId(id) => format!("{}:device:{}", namespace, id),
            Self::Combined {
                ip,
                user_id,
                device_id,
            } => {
                let parts: Vec<String> = vec![
                    ip.as_ref().map(|i| format!("ip:{}", i)),
                    user_id.map(|u| format!("user:{}", u)),
                    device_id.map(|d| format!("device:{}", d)),
                ]
                .into_iter()
                .flatten()
                .collect();
                format!("{}:combined:{}", namespace, parts.join(":"))
            }
            Self::Custom(key) => format!("{}:custom:{}", namespace, key),
        }
    }
}

/// Configuration for a single rate limiting rule.
#[derive(Debug, Clone)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
pub struct RateLimitRule {
    /// Name of the rule for identification.
    pub name: String,
    /// Algorithm to use.
    pub algorithm: RateLimitAlgorithm,
    /// Maximum number of requests allowed.
    pub limit: u32,
    /// Time window for the limit.
    pub window: Duration,
    /// Whether to apply exponential backoff on violations.
    pub exponential_backoff: bool,
    /// Base duration for backoff calculation.
    pub backoff_base: Duration,
    /// Maximum backoff duration.
    pub max_backoff: Duration,
    /// Number of violations before applying stricter measures.
    pub violation_threshold: u32,
}

impl Default for RateLimitRule {
    fn default() -> Self {
        Self {
            name: "default".to_string(),
            algorithm: RateLimitAlgorithm::SlidingWindowLog,
            limit: 10,
            window: Duration::from_secs(60),
            exponential_backoff: true,
            backoff_base: Duration::from_secs(60),
            max_backoff: Duration::from_secs(3600),
            violation_threshold: 3,
        }
    }
}

/// Endpoint-specific rate limit configuration.
#[derive(Debug, Clone)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
pub struct EndpointLimits {
    /// Login endpoint limits.
    pub login: RateLimitRule,
    /// Registration endpoint limits.
    pub register: RateLimitRule,
    /// Password reset limits.
    pub password_reset: RateLimitRule,
    /// PIN authentication limits.
    pub pin_auth: RateLimitRule,
    /// Device registration limits.
    pub device_register: RateLimitRule,
    /// Token refresh limits.
    pub token_refresh: RateLimitRule,
    /// Setup claim start limits (LAN-only endpoint).
    pub setup_start: RateLimitRule,
    /// Setup claim confirm limits (LAN-only endpoint).
    pub setup_confirm: RateLimitRule,
    /// Setup create admin limits.
    pub setup_create_admin: RateLimitRule,
}

impl Default for EndpointLimits {
    fn default() -> Self {
        Self {
            login: RateLimitRule {
                name: "login".to_string(),
                limit: 5,
                window: Duration::from_secs(300),
                violation_threshold: 3,
                ..Default::default()
            },
            register: RateLimitRule {
                name: "register".to_string(),
                limit: 3,
                window: Duration::from_secs(3600),
                violation_threshold: 2,
                ..Default::default()
            },
            password_reset: RateLimitRule {
                name: "password_reset".to_string(),
                limit: 3,
                window: Duration::from_secs(3600),
                violation_threshold: 2,
                ..Default::default()
            },
            pin_auth: RateLimitRule {
                name: "pin_auth".to_string(),
                limit: 10,
                window: Duration::from_secs(300),
                violation_threshold: 5,
                ..Default::default()
            },
            device_register: RateLimitRule {
                name: "device_register".to_string(),
                limit: 5,
                window: Duration::from_secs(86400),
                violation_threshold: 2,
                ..Default::default()
            },
            token_refresh: RateLimitRule {
                name: "token_refresh".to_string(),
                limit: 100,
                window: Duration::from_secs(3600),
                exponential_backoff: false,
                ..Default::default()
            },
            setup_start: RateLimitRule {
                name: "setup_start".to_string(),
                limit: 5,
                window: Duration::from_secs(120),
                violation_threshold: 3,
                ..Default::default()
            },
            setup_confirm: RateLimitRule {
                name: "setup_confirm".to_string(),
                limit: 5,
                window: Duration::from_secs(120),
                violation_threshold: 3,
                ..Default::default()
            },
            setup_create_admin: RateLimitRule {
                name: "setup_create_admin".to_string(),
                limit: 2,
                window: Duration::from_secs(3600),
                violation_threshold: 1,
                ..Default::default()
            },
        }
    }
}

/// Configuration for trusted sources that bypass rate limiting.
#[derive(Debug, Clone)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct TrustedSources {
    /// Trusted IP addresses or CIDR blocks.
    pub ip_addresses: Vec<String>,
    /// Trusted user IDs.
    pub user_ids: Vec<Uuid>,
    /// Trusted device IDs.
    pub device_ids: Vec<Uuid>,
}

impl TrustedSources {
    /// Check if a key is from a trusted source.
    pub fn is_trusted(&self, key: &RateLimitKey) -> bool {
        match key {
            RateLimitKey::IpAddress(ip) => ip_trusted(&self.ip_addresses, ip),
            RateLimitKey::UserId(id) => self.user_ids.contains(id),
            RateLimitKey::DeviceId(id) => self.device_ids.contains(id),
            RateLimitKey::Combined {
                ip,
                user_id,
                device_id,
            } => {
                ip.as_ref()
                    .map(|i| ip_trusted(&self.ip_addresses, i))
                    .unwrap_or(false)
                    || user_id
                        .map(|u| self.user_ids.contains(&u))
                        .unwrap_or(false)
                    || device_id
                        .map(|d| self.device_ids.contains(&d))
                        .unwrap_or(false)
            }
            RateLimitKey::Custom(_) => false,
        }
    }
}

/// Whether the peer address `ip` matches any trusted entry, each a single
/// address or a CIDR block.
///
/// The peer is compared in canonical form, so an IPv4-mapped IPv6 peer such
/// as `::ffff:10.0.0.1` matches `10.0.0.1` and `10.0.0.0/8`. An IPv6 block
/// is matched against the peer's IPv6 form, so `::ffff:0:0/96`, and any
/// shorter IPv6 prefix that covers it such as `::/0`, also trusts IPv4 peers.
/// A peer or entry that does not parse matches nothing.
fn ip_trusted(entries: &[String], ip: &str) -> bool {
    let Ok(ip) = ip.parse::<IpAddr>() else {
        return false;
    };
    let ip = ip.to_canonical();
    entries.iter().any(|entry| ip_matches(entry.trim(), ip))
}

/// Whether the canonical peer address `ip` matches one trusted entry.
fn ip_matches(entry: &str, ip: IpAddr) -> bool {
    let (network, prefix) = match entry.split_once('/') {
        Some((network, prefix)) => (network, Some(prefix)),
        None => (entry, None),
    };
    let Ok(network) = network.parse::<IpAddr>() else {
        return false;
    };
    let Some(prefix) = prefix else {
        return network.to_canonical() == ip;
    };
    let Ok(prefix) = prefix.parse::<u32>() else {
        return false;
    };
    match (network, ip) {
        (IpAddr::V4(network), IpAddr::V4(ip)) if prefix <= 32 => {
            // A shift by the full width (prefix 0) yields None: match all.
            let mask = u32::MAX.checked_shl(32 - prefix).unwrap_or(0);
            (u32::from(network) & mask) == (u32::from(ip) & mask)
        }
        (IpAddr::V6(network), ip) if prefix <= 128 => {
            let ip = match ip {
                IpAddr::V4(ip) => ip.to_ipv6_mapped(),
                IpAddr::V6(ip) => ip,
            };
            let mask = u128::MAX.checked_shl(128 - prefix).unwrap_or(0);
            (u128::from(network) & mask) == (u128::from(ip) & mask)
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Whether `entry` trusts `peer`, checked through both key kinds that
    /// carry an IP address.
    fn trusts(entry: &str, peer: &str) -> bool {
        let sources = TrustedSources {
            ip_addresses: vec![entry.to_string()],
            user_ids: Vec::new(),
            device_ids: Vec::new(),
        };
        let by_ip =
            sources.is_trusted(&RateLimitKey::IpAddress(peer.to_string()));
        let combined = sources.is_trusted(&RateLimitKey::Combined {
            ip: Some(peer.to_string()),
            user_id: None,
            device_id: None,
        });
        assert_eq!(by_ip, combined, "{entry} vs {peer}: key kinds disagree");
        by_ip
    }

    #[test]
    fn cidr_blocks_trust_addresses_inside_them() {
        assert!(trusts("10.0.0.0/8", "10.1.2.3"));
        assert!(!trusts("10.0.0.0/8", "11.0.0.1"));
        assert!(trusts("fd00::/8", "fd12::1"));
        assert!(!trusts("fd00::/8", "fe80::1"));
        assert!(trusts("0.0.0.0/0", "203.0.113.9"));
        assert!(!trusts("0.0.0.0/0", "fd12::1"));
        assert!(trusts("::ffff:0:0/96", "10.1.2.3"));
    }

    #[test]
    fn single_addresses_trust_their_ipv4_mapped_form() {
        assert!(trusts("192.168.1.20", "192.168.1.20"));
        assert!(trusts("192.168.1.20", "::ffff:192.168.1.20"));
        assert!(trusts("::ffff:192.168.1.20", "192.168.1.20"));
        assert!(!trusts("192.168.1.20", "192.168.1.21"));
    }

    #[test]
    fn malformed_entries_and_peers_trust_nothing() {
        for entry in ["10.0.0.0/40", "not-an-ip", "10.0.0.0/x"] {
            assert!(!trusts(entry, "10.0.0.1"), "{entry}");
        }
        assert!(!trusts("0.0.0.0/0", "unknown"));
    }
}
