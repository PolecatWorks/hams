use crate::probe::HealthProbe;
use libc::time_t;
use std::ffi::{CString, c_char};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use super::BoxedHealthProbe;

/// A liveness check that automatically fails when the timer has not been reset before
/// the duration. Equivalent of a dead mans handle.
#[derive(Debug, Clone)]
pub struct Kick {
    name: String,
    c_name: CString,
    /// Monotonic instant of the last kick
    latest: Arc<Mutex<Instant>>,
    margin: Duration,
}

impl Kick {
    /// Create a new Kick probe with the given name and margin
    pub fn new<S: Into<String>>(name: S, margin: Duration) -> Self {
        let name_str = name.into();
        Self {
            c_name: CString::new(name_str.clone()).expect("CString::new failed"),
            name: name_str,
            latest: Arc::new(Mutex::new(Instant::now())),
            margin,
        }
    }

    /// Reset the timer
    pub fn kick(&self) {
        *self.latest.lock().unwrap() = Instant::now();
    }

    /// Evaluate whether the probe is healthy at the given monotonic instant
    pub(crate) fn check_at(&self, now: Instant) -> bool {
        now.saturating_duration_since(*self.latest.lock().unwrap()) < self.margin
    }

    /// Return a BoxedHealthProbe for the probe
    pub fn boxed_probe(&self) -> BoxedHealthProbe<'static> {
        BoxedHealthProbe::new(self.clone())
    }
}

impl HealthProbe for Kick {
    #[doc = "Name of the probe"]
    fn name(&self) -> *const c_char {
        self.c_name.as_ptr()
    }

    fn check(&self, _time: time_t) -> i32 {
        self.check_at(Instant::now()) as i32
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

    // Test the boxed_probe method
    #[test]
    fn test_boxed_probe() {
        let probe = Kick::new("test", Duration::from_millis(500));
        let boxed_probe = probe.boxed_probe();
        assert_eq!(
            unsafe { std::ffi::CStr::from_ptr(boxed_probe.name()) }
                .to_str()
                .expect("Converted CString"),
            "test"
        );

        assert_eq!(boxed_probe.check(0), 1);
    }
}
