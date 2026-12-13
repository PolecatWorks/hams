use serde::Deserialize;
use std::net::SocketAddr;

/// Configuration for the HAMS service
#[derive(Deserialize, Clone, Debug)]
#[serde(default)]
pub struct HamsConfig {
    /// Socket address on which to serve the HaMS operational HTTP endpoints.
    pub address: SocketAddr,
    /// Name for the service
    pub name: String,
    /// Version for the service
    pub version: String,
}

impl Default for HamsConfig {
    fn default() -> Self {
        Self {
            address: "0.0.0.0:8079".parse().unwrap(),
            name: "NO_NAME".to_string(),
            version: "0.0.0".to_string(),
        }
    }
}

/// Configuration for startup and shutdown tasks
#[derive(Debug, Clone, Copy, Deserialize)]
pub struct TaskConfig {
    /// Number of retries for the task
    pub retries: u32,
    /// Sleep duration in milliseconds between retries
    pub sleep_ms: u64,
    /// Timeout in milliseconds for the task
    pub timeout_ms: u64,
}

impl Default for TaskConfig {
    fn default() -> Self {
        Self {
            retries: 3,
            sleep_ms: 1000,
            timeout_ms: 5000,
        }
    }
}

/// Resilience policy controlling optional per-probe evaluation timeout and TTL caching in a tier.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ProbePolicy {
    /// Optional per-probe evaluation timeout (`None` disables the tier timeout guard).
    pub timeout: Option<std::time::Duration>,
    /// Optional result cache lifetime (`None` disables TTL caching).
    pub cache_ttl: Option<std::time::Duration>,
}

impl ProbePolicy {
    /// Construct a [`ProbePolicy`] from millisecond values (`0` disables the respective policy).
    pub fn from_millis(timeout_ms: u64, cache_ttl_ms: u64) -> Self {
        Self {
            timeout: (timeout_ms > 0).then(|| std::time::Duration::from_millis(timeout_ms)),
            cache_ttl: (cache_ttl_ms > 0).then(|| std::time::Duration::from_millis(cache_ttl_ms)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_default() {
        let config = HamsConfig::default();
        assert_eq!(
            config.address,
            SocketAddr::new(
                std::net::IpAddr::V4(std::net::Ipv4Addr::new(0, 0, 0, 0)),
                8079
            )
        );
    }

    #[test]
    fn test_probe_policy_from_millis() {
        assert_eq!(ProbePolicy::default(), ProbePolicy::from_millis(0, 0));

        let both = ProbePolicy::from_millis(250, 1500);
        assert_eq!(both.timeout, Some(std::time::Duration::from_millis(250)));
        assert_eq!(both.cache_ttl, Some(std::time::Duration::from_millis(1500)));
    }
}
