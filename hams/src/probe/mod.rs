use crate::error::HamsError;
use async_trait::async_trait;
use serde::Serialize;
use std::fmt;
use std::fmt::Debug;
use std::fmt::Display;
use std::sync::Arc;
use std::time::SystemTime;

/// This module contains the custom host-callback probe
pub mod custom;
/// This module contains the dns probe
pub mod dns;
/// This module contains the http probe
pub mod http;
/// This module contains the kick probe
pub mod kick;
/// This module contains the manual probe
pub mod manual;
/// This module contains the tcp probe
pub mod tcp;

/// Detail structure for replies from ready and alive for a single probe
#[derive(Serialize, PartialEq, Clone)]
pub struct HealthProbeResult {
    /// Name of health Reply
    pub name: String,
    /// Return value of health Reply
    pub valid: bool,
}

impl fmt::Debug for HealthProbeResult {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}/{}", self.name, self.valid)
    }
}

impl Display for HealthProbeResult {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}/{}", self.name, self.valid)
    }
}

/// Asynchronous health probe trait implemented by all built-in and custom probes.
#[async_trait]
pub trait AsyncHealthProbe: Debug + Sync + Send {
    /// Unique name of the probe within a health check tier.
    fn name(&self) -> &str;

    /// Evaluate probe health asynchronously.
    async fn check(&self, time: SystemTime) -> Result<bool, HamsError>;
}

/// Opaque FFI handle wrapping a shared, type-erased [`AsyncHealthProbe`].
#[derive(Debug, Clone)]
pub struct BoxedHealthProbe {
    inner: Arc<dyn AsyncHealthProbe>,
}

impl BoxedHealthProbe {
    /// Wrap a concrete [`AsyncHealthProbe`] into an opaque FFI handle.
    pub fn new<P: AsyncHealthProbe + 'static>(probe: P) -> Self {
        Self {
            inner: Arc::new(probe),
        }
    }

    /// Construct a [`BoxedHealthProbe`] from an existing [`Arc`] handle.
    pub fn from_arc(inner: Arc<dyn AsyncHealthProbe>) -> Self {
        Self { inner }
    }

    /// Consume this handle and return its underlying shared [`Arc`] probe.
    pub fn into_arc(self) -> Arc<dyn AsyncHealthProbe> {
        self.inner
    }

    /// Return the probe's unique name.
    pub fn name(&self) -> &str {
        self.inner.name()
    }

    /// Convert this handle into a heap-allocated raw pointer for C-API transfer.
    pub fn into_raw(self) -> *mut Self {
        Box::into_raw(Box::new(self))
    }

    /// Reconstruct a [`BoxedHealthProbe`] from a raw pointer previously returned by
    /// [`BoxedHealthProbe::into_raw`].
    ///
    /// # Safety
    /// `ptr` must be non-null, properly aligned, and exclusively owned by the caller.
    pub unsafe fn from_raw(ptr: *mut Self) -> Self {
        unsafe { *Box::from_raw(ptr) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug)]
    struct AsyncProbe0 {
        name: String,
        check: bool,
    }

    #[async_trait]
    impl AsyncHealthProbe for AsyncProbe0 {
        fn name(&self) -> &str {
            &self.name
        }

        async fn check(&self, _time: SystemTime) -> Result<bool, HamsError> {
            Ok(self.check)
        }
    }

    #[derive(Debug)]
    struct AsyncProbe1 {
        name: String,
        check: bool,
    }

    #[async_trait]
    impl AsyncHealthProbe for AsyncProbe1 {
        fn name(&self) -> &str {
            &self.name
        }

        async fn check(&self, _time: SystemTime) -> Result<bool, HamsError> {
            Ok(self.check)
        }
    }

    fn assert_send_sync<T: Send + Sync>() {}

    #[test]
    fn boxed_health_probe_is_send_sync() {
        assert_send_sync::<BoxedHealthProbe>();
        assert_send_sync::<Arc<dyn AsyncHealthProbe>>();
    }

    #[tokio::test]
    #[cfg_attr(miri, ignore)]
    async fn test_async_health_probe() {
        let probe = AsyncProbe0 {
            name: "test".to_string(),
            check: true,
        };
        assert_eq!(probe.name(), "test");
        assert!(probe.check(SystemTime::now()).await.unwrap());
    }

    #[tokio::test]
    #[cfg_attr(miri, ignore)]
    async fn test_async_health_probe_vec() {
        let probe0 = AsyncProbe0 {
            name: "test0".to_string(),
            check: true,
        };
        let probe1 = AsyncProbe1 {
            name: "test1".to_string(),
            check: false,
        };

        let probes: Vec<Arc<dyn AsyncHealthProbe>> = vec![Arc::new(probe0), Arc::new(probe1)];
        let mut results = Vec::new();

        for probe in probes {
            results.push(probe.check(SystemTime::now()).await.unwrap());
        }
        assert_eq!(results, vec![true, false]);
    }

    #[test]
    fn test_health_probe_result() {
        let hpr = HealthProbeResult {
            name: "test".to_owned(),
            valid: true,
        };
        assert_eq!(hpr.name, "test");
        assert!(hpr.valid);
    }

    #[tokio::test]
    #[cfg_attr(miri, ignore)]
    async fn test_boxed_health_probe_roundtrip() {
        let probe = AsyncProbe0 {
            name: "boxed_test".to_string(),
            check: true,
        };

        let raw = BoxedHealthProbe::new(probe).into_raw();
        assert!(!raw.is_null());

        let boxed = unsafe { BoxedHealthProbe::from_raw(raw) };
        assert_eq!(boxed.name(), "boxed_test");

        let arc = boxed.into_arc();
        assert_eq!(arc.name(), "boxed_test");
        assert!(arc.check(SystemTime::now()).await.unwrap());
    }
}
