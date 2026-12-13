//! Watchdog (`Kick`) probe that becomes unhealthy when not kicked within its margin.

use async_trait::async_trait;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use crate::error::HamsError;

use super::{AsyncHealthProbe, BoxedHealthProbe};

/// A liveness check that automatically fails when the timer has not been reset before
/// the duration. Equivalent of a dead man's handle.
#[derive(Debug, Clone)]
pub struct Kick {
    name: String,
    /// Monotonic instant of the last kick
    latest: Arc<Mutex<Instant>>,
    margin: Duration,
}

impl Kick {
    /// Create a new [`Kick`] probe with the given name and margin.
    pub fn new<S: Into<String>>(name: S, margin: Duration) -> Self {
        Self {
            name: name.into(),
            latest: Arc::new(Mutex::new(Instant::now())),
            margin,
        }
    }

    /// Return the probe name.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Reset the timer.
    pub fn kick(&self) {
        *self.latest.lock().unwrap() = Instant::now();
    }

    /// Evaluate whether the probe is healthy at the current monotonic instant.
    pub fn is_healthy(&self) -> bool {
        self.check_at(Instant::now())
    }

    /// Evaluate whether the probe is healthy at the given monotonic instant.
    pub(crate) fn check_at(&self, now: Instant) -> bool {
        now.saturating_duration_since(*self.latest.lock().unwrap()) < self.margin
    }

    /// Return a [`BoxedHealthProbe`] for the probe.
    pub fn boxed_probe(&self) -> BoxedHealthProbe {
        BoxedHealthProbe::new(self.clone())
    }
}

#[async_trait]
impl AsyncHealthProbe for Kick {
    fn name(&self) -> &str {
        &self.name
    }

    async fn check(&self, _time: SystemTime) -> Result<bool, HamsError> {
        Ok(self.is_healthy())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_kick_monotonic_ms_fidelity() {
        let probe = Kick::new("test", Duration::from_millis(150));
        let start = *probe.latest.lock().unwrap();

        assert!(probe.check_at(start));
        assert!(probe.check_at(start + Duration::from_millis(149)));
        assert!(!probe.check_at(start + Duration::from_millis(150)));
        assert!(!probe.check_at(start + Duration::from_millis(200)));

        probe.kick();
        assert!(probe.check_at(Instant::now()));
    }

    #[test]
    fn test_kick_zero_margin_unhealthy() {
        let probe = Kick::new("zero", Duration::ZERO);
        assert!(!probe.check_at(Instant::now()));
    }

    #[tokio::test]
    #[cfg_attr(miri, ignore)]
    async fn test_boxed_probe() {
        let probe = Kick::new("test", Duration::from_millis(500));
        let boxed_probe = probe.boxed_probe();
        assert_eq!(boxed_probe.name(), "test");
        assert!(
            boxed_probe
                .into_arc()
                .check(SystemTime::now())
                .await
                .unwrap()
        );
    }
}
