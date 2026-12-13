//! Manual probe providing an explicitly toggled liveness or readiness check.

use async_trait::async_trait;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::SystemTime;

use crate::error::HamsError;

use super::AsyncHealthProbe;

/// A health check that is manually controlled, allowing the developer to
/// enable, disable, or toggle it atomically.
#[derive(Debug, Clone)]
pub struct Manual {
    name: String,
    enabled: Arc<AtomicBool>,
}

impl Manual {
    /// Create a new [`Manual`] probe with the given name and initial enabled state.
    pub fn new<S: Into<String>>(name: S, enabled: bool) -> Self {
        Self {
            name: name.into(),
            enabled: Arc::new(AtomicBool::new(enabled)),
        }
    }

    /// Return the probe name.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Enable the probe.
    pub fn enable(&self) {
        self.enabled.store(true, Ordering::SeqCst);
    }

    /// Disable the probe.
    pub fn disable(&self) {
        self.enabled.store(false, Ordering::SeqCst);
    }

    /// Toggle the probe and return its previous value implicitly via atomic XOR.
    pub fn toggle(&self) {
        self.enabled.fetch_xor(true, Ordering::SeqCst);
    }

    /// Return whether the probe is currently enabled.
    pub fn is_enabled(&self) -> bool {
        self.enabled.load(Ordering::SeqCst)
    }
}

#[async_trait]
impl AsyncHealthProbe for Manual {
    fn name(&self) -> &str {
        &self.name
    }

    async fn check(&self, _time: SystemTime) -> Result<bool, HamsError> {
        Ok(self.is_enabled())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    #[cfg_attr(miri, ignore)]
    async fn test_manual() {
        let probe = Manual::new("test", true);

        assert_eq!(probe.name(), "test");
        assert!(probe.is_enabled());
        assert!(probe.check(SystemTime::now()).await.unwrap());

        probe.disable();
        assert!(!probe.is_enabled());
        assert!(!probe.check(SystemTime::now()).await.unwrap());

        probe.enable();
        assert!(probe.is_enabled());
        assert!(probe.check(SystemTime::now()).await.unwrap());

        probe.toggle();
        assert!(!probe.is_enabled());
        probe.toggle();
        assert!(probe.is_enabled());
    }

    #[test]
    fn test_manual_clone_shares_atomic_state() {
        let probe = Manual::new("test", true);
        let probe2 = probe.clone();

        assert!(probe.is_enabled());
        assert!(probe2.is_enabled());
        probe.disable();

        assert!(!probe.is_enabled());
        assert!(!probe2.is_enabled());
    }
}
