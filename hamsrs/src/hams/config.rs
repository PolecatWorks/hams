use derive_builder::Builder;
use serde::Deserialize;
use std::net::SocketAddr;

#[derive(Deserialize, Builder, Debug, Clone)]
#[serde(default)]
#[builder(default)]
pub struct HamsConfig {
    /// Socket address to start the operational webservice on
    /// This allows changing to localhost for dev and 0.0.0.0 or a specific address for deployment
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

/// Optional per-probe resilience options passed when inserting a probe into a HaMS tier.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ProbeOptions {
    /// Optional per-probe evaluation timeout (`None` disables the tier timeout guard).
    pub timeout: Option<std::time::Duration>,
    /// Optional result cache lifetime (`None` disables TTL caching).
    pub cache_ttl: Option<std::time::Duration>,
}

impl ProbeOptions {
    /// Construct default [`ProbeOptions`] with both timeout and TTL caching disabled.
    pub fn new() -> Self {
        Self::default()
    }

    /// Set a per-probe evaluation timeout (`Duration::ZERO` disables).
    pub fn with_timeout(mut self, timeout: std::time::Duration) -> Self {
        self.timeout = if timeout.is_zero() {
            None
        } else {
            Some(timeout)
        };
        self
    }

    /// Set a single-flight result cache TTL (`Duration::ZERO` disables).
    pub fn with_cache_ttl(mut self, cache_ttl: std::time::Duration) -> Self {
        self.cache_ttl = if cache_ttl.is_zero() {
            None
        } else {
            Some(cache_ttl)
        };
        self
    }

    pub(crate) fn into_millis_pair(self) -> (u64, u64) {
        let timeout_ms = self
            .timeout
            .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX));
        let cache_ttl_ms = self
            .cache_ttl
            .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX));
        (timeout_ms, cache_ttl_ms)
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
    fn test_builder() {
        let config = HamsConfigBuilder::default()
            .address("1.2.3.4:8080".parse().unwrap())
            .build()
            .unwrap();
        assert_eq!(
            config.address,
            SocketAddr::new(
                std::net::IpAddr::V4(std::net::Ipv4Addr::new(1, 2, 3, 4)),
                8080
            )
        );
    }

    #[test]
    fn test_probe_options() {
        use std::time::Duration;

        assert_eq!(ProbeOptions::new().into_millis_pair(), (0, 0));
        assert_eq!(
            ProbeOptions::new()
                .with_timeout(Duration::ZERO)
                .with_cache_ttl(Duration::ZERO)
                .into_millis_pair(),
            (0, 0)
        );

        let opts = ProbeOptions::new()
            .with_timeout(Duration::from_millis(75))
            .with_cache_ttl(Duration::from_millis(250));
        assert_eq!(opts.into_millis_pair(), (75, 250));
    }
}
