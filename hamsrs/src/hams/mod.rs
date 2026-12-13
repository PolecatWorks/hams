pub mod config;

use std::ffi::CString;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Mutex;

use config::HamsConfig;
pub use config::ProbeOptions;
use libc::c_void;
use log::{error, info};
use tokio_util::sync::CancellationToken;

use crate::{
    ffi,
    hamserror::{FFIEnum, HamsError, last_ffi_error},
    probes::Probe,
};

type PrometheusCallback = Box<dyn Fn() -> String + Send + Sync + 'static>;

/// Hams is an FFI struct to opaquely handle the object that was created by the Hams API.
///
/// This allows the developer to use the Hams C API using safe rust.
/// Following this example of wrapping the pointer: https://medium.com/dwelo-r-d/wrapping-unsafe-c-libraries-in-rust-d75aeb283c65
pub struct Hams {
    // This pointer must never be allowed to leave the struct
    c: *mut ffi::Hams,
    // Heap-allocated cancellation token pointer registered with HaMS shutdown callback and reclaimed on Drop
    ct_ptr: *mut CancellationToken,
    // Heap-allocated Prometheus closure pointer registered with HaMS and reclaimed on re-register, deregister, or Drop
    prometheus_cb: Mutex<Option<*mut PrometheusCallback>>,
    // This is a cancellation token that is updated by HaMS to signal that it is time to stop
    #[allow(dead_code)]
    ct: CancellationToken,
}

unsafe impl Send for Hams {}
unsafe impl Sync for Hams {}

impl Hams {
    /// Construct the new Hams.
    /// The return of this call will have created an object via FFI to handle and manage
    /// your alive and readyness checks.
    /// It also manages your monitoring via prometheus exports
    ///
    /// # Examples
    ///
    /// ```
    /// use hamsrs::hams::{Hams, config::HamsConfigBuilder};
    /// use tokio_util::sync::CancellationToken;
    ///
    /// let ct = CancellationToken::new();
    /// let config = HamsConfigBuilder::default()
    ///     .name("my-service".to_string())
    ///     .build()
    ///     .unwrap();
    ///
    /// let hams = Hams::new(ct, &config);
    /// assert!(hams.is_ok());
    /// ```
    pub fn new(ct: CancellationToken, config: &HamsConfig) -> Result<Hams, HamsError> {
        info!("Registering HaMS: {} @{}", config.name, config.address);
        let c_name = CString::new(config.name.clone())?;
        let c_version = CString::new(config.version.clone())?;
        let c_address = CString::new(config.address.to_string())?;

        // SAFETY: The C strings are created from Rust strings and are valid for the duration of the call.
        let c = unsafe { ffi::hams_new(c_name.as_ptr(), c_version.as_ptr(), c_address.as_ptr()) };
        if c.is_null() {
            return Err(last_ffi_error("Failed to create Hams object"));
        }

        let ct_ptr = Box::into_raw(Box::new(ct.clone()));

        // SAFETY: `c` is checked for null above. `ct_ptr` stays valid until `Drop` deregisters the shutdown callback and frees it.
        let ct_retval = unsafe {
            ffi::hams_register_shutdown(c, Hams::c_cancel_ct, ct_ptr as *mut libc::c_void)
        };

        if ct_retval != FFIEnum::Success as i32 {
            let err = last_ffi_error("Failed to register cancellation token");
            // SAFETY: Registration failed; reclaim both `ct_ptr` and `c` to prevent leaks.
            unsafe {
                drop(Box::from_raw(ct_ptr));
                let _ = ffi::hams_free(c);
            }
            return Err(err);
        }

        Ok(Hams {
            c,
            ct_ptr,
            prometheus_cb: Mutex::new(None),
            ct,
        })
    }

    /// This is a callback function that is called by the C API when it is time to stop
    /// We cancel the cancellation token here
    extern "C" fn c_cancel_ct(state: *mut libc::c_void) {
        // SAFETY: `state` is cast back to the original type `CancellationToken`. We assume the FFI passes back the correct pointer.
        let ct = unsafe { &mut *(state as *mut CancellationToken) };

        ct.cancel();
        info!("Cancellation token cancelled")
    }

    /// C-ABI trampoline invoking the boxed Rust Prometheus metrics closure.
    /// Catches panics and handles interior NUL bytes so unwinding never crosses FFI.
    extern "C" fn c_prometheus_cb(state: *const c_void) -> *mut libc::c_char {
        if state.is_null() {
            return std::ptr::null_mut();
        }
        let result = catch_unwind(AssertUnwindSafe(|| {
            // SAFETY: `state` points to a live `PrometheusCallback` owned by `Hams::prometheus_cb`.
            let cb = unsafe { &*(state as *const PrometheusCallback) };
            cb()
        }));
        match result {
            Ok(metrics) => match CString::new(metrics) {
                Ok(c_str) => c_str.into_raw(),
                Err(e) => {
                    error!("Prometheus metrics output contained an interior NUL byte: {e}");
                    std::ptr::null_mut()
                }
            },
            Err(_) => {
                error!("Prometheus metrics callback panicked");
                std::ptr::null_mut()
            }
        }
    }

    /// C-ABI deallocator paired with `c_prometheus_cb`.
    extern "C" fn c_prometheus_cb_free(ptr: *mut libc::c_char) {
        if !ptr.is_null() {
            // SAFETY: `ptr` was created by `CString::into_raw` in `c_prometheus_cb`.
            unsafe { drop(CString::from_raw(ptr)) };
        }
    }

    /// Start the HaMS
    ///
    /// This will start the HaMS and begin serving the readyness and liveness checks
    /// as well as the prometheus metrics
    ///
    pub fn start(&self) -> Result<(), HamsError> {
        // SAFETY: `self.c` is a valid pointer managed by Hams struct.
        let retval = unsafe { ffi::hams_start(self.c) };
        if retval == FFIEnum::AlreadyRunning as i32 {
            unsafe { ffi::hams_clear_last_error() };
            return Err(HamsError::AlreadyRunning);
        }
        if retval != FFIEnum::Success as i32 {
            return Err(last_ffi_error("Failed to start HaMS"));
        }
        Ok(())
    }

    /// Stop the HaMS
    ///
    /// This will stop the HaMS and stop serving the readyness and liveness checks
    /// as well as the prometheus metrics
    pub fn stop(&self) -> Result<(), HamsError> {
        // SAFETY: `self.c` is a valid pointer managed by Hams struct.
        let retval = unsafe { ffi::hams_stop(self.c) };
        if retval == FFIEnum::NotRunning as i32 {
            unsafe { ffi::hams_clear_last_error() };
            return Err(HamsError::NotRunning);
        }
        if retval != FFIEnum::Success as i32 {
            return Err(last_ffi_error("Failed to stop HaMS"));
        }
        Ok(())
    }

    /// Transition a running HaMS instance into `Draining` (readiness returns `503`, liveness
    /// remains active, and the registered shutdown callback/cancellation token fires at most once).
    pub fn drain(&self) -> Result<(), HamsError> {
        // SAFETY: `self.c` is a valid pointer managed by Hams struct.
        let retval = unsafe { ffi::hams_drain(self.c) };
        if retval == FFIEnum::NotRunning as i32 {
            unsafe { ffi::hams_clear_last_error() };
            return Err(HamsError::NotRunning);
        }
        if retval != FFIEnum::Success as i32 {
            return Err(last_ffi_error("Failed to drain HaMS"));
        }
        Ok(())
    }

    /// Return `true` if HaMS is currently in the graceful traffic-drain state.
    pub fn is_draining(&self) -> Result<bool, HamsError> {
        // SAFETY: `self.c` is a valid pointer managed by Hams struct.
        let retval = unsafe { ffi::hams_is_draining(self.c) };
        if retval < 0 {
            return Err(last_ffi_error("Failed to query draining state"));
        }
        Ok(retval == 1)
    }

    /// Return the actual bound TCP port while running or draining (`Some(port)`), or `None` when stopped.
    pub fn bound_port(&self) -> Result<Option<u16>, HamsError> {
        // SAFETY: `self.c` is a valid pointer managed by Hams struct.
        let retval = unsafe { ffi::hams_bound_port(self.c) };
        if retval < 0 {
            return Err(last_ffi_error("Failed to query bound port"));
        }
        if retval == 0 {
            return Ok(None);
        }
        u16::try_from(retval)
            .map(Some)
            .map_err(|_| HamsError::Message(format!("Invalid bound port from FFI: {retval}")))
    }

    /// Register a safe Rust closure producing Prometheus text-format metrics.
    ///
    /// Calling this method again safely replaces and drops any previously registered closure.
    /// Any registered closure is also dropped automatically on `deregister_prometheus()` or `Drop`.
    pub fn register_prometheus<F>(&self, cb: F) -> Result<(), HamsError>
    where
        F: Fn() -> String + Send + Sync + 'static,
    {
        let mut guard = self
            .prometheus_cb
            .lock()
            .map_err(|_| HamsError::PoisonError)?;

        let boxed: PrometheusCallback = Box::new(cb);
        let raw = Box::into_raw(Box::new(boxed));

        // SAFETY: `self.c` is valid. `libhams` swaps callbacks under its own mutex, so once
        // `hams_register_prometheus` returns Success no thread can still invoke the old callback.
        let retval = unsafe {
            ffi::hams_register_prometheus(
                self.c,
                Self::c_prometheus_cb,
                Self::c_prometheus_cb_free,
                raw as *const c_void,
            )
        };
        if retval != FFIEnum::Success as i32 {
            let err = last_ffi_error("Failed to register prometheus");
            // SAFETY: Registration failed; reclaim `raw` and preserve any prior closure.
            unsafe { drop(Box::from_raw(raw)) };
            return Err(err);
        }

        if let Some(old_raw) = guard.replace(raw) {
            // SAFETY: `libhams` has already swapped in `raw` under lock; `old_raw` is unreachable.
            unsafe { drop(Box::from_raw(old_raw)) };
        }
        Ok(())
    }

    /// De-register the prometheus
    /// This will stop the prometheus metrics from being served
    pub fn deregister_prometheus(&self) -> Result<(), HamsError> {
        let mut guard = self
            .prometheus_cb
            .lock()
            .map_err(|_| HamsError::PoisonError)?;

        // SAFETY: `self.c` is a valid pointer managed by Hams struct.
        let retval = unsafe { ffi::hams_deregister_prometheus(self.c) };
        if retval != FFIEnum::Success as i32 {
            return Err(last_ffi_error("Failed to deregister prometheus"));
        }

        if let Some(old_raw) = guard.take() {
            // SAFETY: `libhams` cleared the callback under its mutex; `old_raw` is unreachable.
            unsafe { drop(Box::from_raw(old_raw)) };
        }
        Ok(())
    }

    /// Insert a probe into the alive checks
    ///
    /// This will insert a probe into the alive checks AND will pass ownership of the probe to the HaMS
    ///
    /// # Examples
    ///
    /// ```
    /// use hamsrs::hams::{Hams, config::HamsConfigBuilder};
    /// use hamsrs::probes::ProbeManual;
    /// use tokio_util::sync::CancellationToken;
    ///
    /// let ct = CancellationToken::new();
    /// let config = HamsConfigBuilder::default().build().unwrap();
    /// let mut hams = Hams::new(ct, &config).unwrap();
    ///
    /// let probe = ProbeManual::new("test-probe", true).unwrap();
    /// hams.alive_insert(probe);
    /// ```
    pub fn alive_insert<T: Probe>(&self, probe: T) -> Result<(), HamsError> {
        self.alive_insert_with_options(probe, ProbeOptions::default())
    }

    /// Insert a probe into the alive checks with optional per-probe timeout and TTL caching.
    pub fn alive_insert_with_options<T: Probe>(
        &self,
        probe: T,
        options: ProbeOptions,
    ) -> Result<(), HamsError> {
        let probe_c = probe.boxed()?.into_raw();
        let (timeout_ms, cache_ttl_ms) = options.into_millis_pair();

        // SAFETY: `self.c` is a valid pointer. `probe_c` is transferred to FFI which takes ownership.
        unsafe { ffi::hams_clear_last_error() };
        let retval = unsafe {
            ffi::hams_alive_insert_with_options(self.c, probe_c, timeout_ms, cache_ttl_ms)
        };

        if retval != FFIEnum::Success as i32 {
            return Err(last_ffi_error("Failed to insert probe into alive checks"));
        }
        Ok(())
    }

    pub fn alive_remove<T: Probe>(&self, probe: &T) -> Result<(), HamsError> {
        let probe_c = probe.boxed()?.into_raw();

        // SAFETY: `self.c` is a valid pointer. `probe_c` is passed to FFI which takes ownership.
        unsafe { ffi::hams_clear_last_error() };
        let retval = unsafe { ffi::hams_alive_remove(self.c, probe_c) };
        if retval != FFIEnum::Success as i32 {
            return Err(last_ffi_error("Failed to remove probe from alive checks"));
        }
        Ok(())
    }

    /// Insert a probe into the ready checks
    ///
    /// # Examples
    ///
    /// ```
    /// use hamsrs::hams::{Hams, config::HamsConfigBuilder};
    /// use hamsrs::probes::ProbeManual;
    /// use tokio_util::sync::CancellationToken;
    ///
    /// let ct = CancellationToken::new();
    /// let config = HamsConfigBuilder::default().build().unwrap();
    /// let hams = Hams::new(ct, &config).unwrap();
    ///
    /// let probe = ProbeManual::new("ready-probe", true).unwrap();
    /// hams.ready_insert(probe);
    /// ```
    pub fn ready_insert<T: Probe>(&self, probe: T) -> Result<(), HamsError> {
        self.ready_insert_with_options(probe, ProbeOptions::default())
    }

    /// Insert a probe into the ready checks with optional per-probe timeout and TTL caching.
    pub fn ready_insert_with_options<T: Probe>(
        &self,
        probe: T,
        options: ProbeOptions,
    ) -> Result<(), HamsError> {
        let probe_c = probe.boxed()?.into_raw();
        let (timeout_ms, cache_ttl_ms) = options.into_millis_pair();

        // SAFETY: `self.c` is a valid pointer. `probe_c` is passed to FFI which takes ownership.
        unsafe { ffi::hams_clear_last_error() };
        let retval = unsafe {
            ffi::hams_ready_insert_with_options(self.c, probe_c, timeout_ms, cache_ttl_ms)
        };

        if retval != FFIEnum::Success as i32 {
            return Err(last_ffi_error("Failed to insert probe into ready checks"));
        }

        Ok(())
    }

    pub fn ready_remove(&self, probe: &dyn crate::probes::Probe) -> Result<(), HamsError> {
        let probe_c = probe.boxed()?.into_raw();

        // SAFETY: `self.c` is a valid pointer. `probe_c` is passed to FFI which takes ownership.
        unsafe { ffi::hams_clear_last_error() };
        let retval = unsafe { ffi::hams_ready_remove(self.c, probe_c) };

        if retval != FFIEnum::Success as i32 {
            return Err(last_ffi_error("Failed to remove probe from ready checks"));
        }
        Ok(())
    }

    /// Insert a task into the startup tasks
    pub fn startup_task_insert<T: Probe>(
        &self,
        probe: T,
        retries: u32,
        sleep_ms: u64,
        timeout_ms: u64,
    ) -> Result<(), HamsError> {
        let probe_c = probe.boxed()?.into_raw();

        unsafe { ffi::hams_clear_last_error() };
        let retval = unsafe {
            ffi::hams_startup_task_insert(self.c, probe_c, retries, sleep_ms, timeout_ms)
        };

        if retval != FFIEnum::Success as i32 {
            return Err(last_ffi_error("Failed to insert task into startup tasks"));
        }
        Ok(())
    }

    /// Insert a task into the shutdown tasks
    pub fn shutdown_task_insert<T: Probe>(
        &self,
        probe: T,
        retries: u32,
        sleep_ms: u64,
        timeout_ms: u64,
    ) -> Result<(), HamsError> {
        let probe_c = probe.boxed()?.into_raw();

        unsafe { ffi::hams_clear_last_error() };
        let retval = unsafe {
            ffi::hams_shutdown_task_insert(self.c, probe_c, retries, sleep_ms, timeout_ms)
        };

        if retval != FFIEnum::Success as i32 {
            return Err(last_ffi_error("Failed to insert task into shutdown tasks"));
        }
        Ok(())
    }

    /// Insert a probe into the startup checks
    ///
    /// # Examples
    ///
    /// ```
    /// use hamsrs::hams::{Hams, config::HamsConfigBuilder};
    /// use hamsrs::probes::ProbeManual;
    /// use tokio_util::sync::CancellationToken;
    ///
    /// let ct = CancellationToken::new();
    /// let config = HamsConfigBuilder::default().build().unwrap();
    /// let hams = Hams::new(ct, &config).unwrap();
    ///
    /// let probe = ProbeManual::new("startup-probe", true).unwrap();
    /// hams.startup_insert(probe);
    /// ```
    pub fn startup_insert<T: Probe>(&self, probe: T) -> Result<(), HamsError> {
        self.startup_insert_with_options(probe, ProbeOptions::default())
    }

    /// Insert a probe into the startup checks with optional per-probe timeout and TTL caching.
    pub fn startup_insert_with_options<T: Probe>(
        &self,
        probe: T,
        options: ProbeOptions,
    ) -> Result<(), HamsError> {
        let probe_c = probe.boxed()?.into_raw();
        let (timeout_ms, cache_ttl_ms) = options.into_millis_pair();

        // SAFETY: `self.c` is a valid pointer. `probe_c` is passed to FFI which takes ownership.
        unsafe { ffi::hams_clear_last_error() };
        let retval = unsafe {
            ffi::hams_startup_insert_with_options(self.c, probe_c, timeout_ms, cache_ttl_ms)
        };

        if retval != FFIEnum::Success as i32 {
            return Err(last_ffi_error("Failed to insert probe into startup checks"));
        }

        Ok(())
    }

    pub fn startup_remove(&self, probe: &dyn crate::probes::Probe) -> Result<(), HamsError> {
        let probe_c = probe.boxed()?.into_raw();

        // SAFETY: `self.c` is a valid pointer. `probe_c` is passed to FFI which takes ownership.
        unsafe { ffi::hams_clear_last_error() };
        let retval = unsafe { ffi::hams_startup_remove(self.c, probe_c) };

        if retval != FFIEnum::Success as i32 {
            return Err(last_ffi_error("Failed to remove probe from startup checks"));
        }
        Ok(())
    }
}

/// This trait automatically handles the deallocation of the hams api when the Hams object
/// goes out of scope
impl Drop for Hams {
    /// Releases the HaMS ffi on drop
    fn drop(&mut self) {
        // SAFETY: `self.c`, `self.ct_ptr`, and any stored `prometheus_cb` are valid pointers owned by `Hams`.
        // Deregister both callbacks first (synchronized by HaMS's mutexes) so neither pointer
        // can be dereferenced after we free them.
        let _ = unsafe { ffi::hams_deregister_shutdown(self.c) };
        let _ = unsafe { ffi::hams_deregister_prometheus(self.c) };

        let retval = unsafe { ffi::hams_free(self.c) };
        unsafe { drop(Box::from_raw(self.ct_ptr)) };
        if let Ok(mut guard) = self.prometheus_cb.lock()
            && let Some(raw) = guard.take()
        {
            unsafe { drop(Box::from_raw(raw)) };
        }
        if retval != FFIEnum::Success as i32 {
            panic!("FAILED to free HaMS");
        }

        info!("HaMS freed")
    }
}

#[cfg(test)]
mod tests {

    use super::*;

    /// Start and stop HaMS
    #[test]
    fn test_hams_startstop() {
        let ct = CancellationToken::new();
        let hams = Hams::new(ct.clone(), &HamsConfig::default()).unwrap();
        hams.start().unwrap();
        assert!(!ct.is_cancelled());

        hams.stop().unwrap();

        assert!(ct.is_cancelled());
    }

    #[test]
    fn test_hams_stop_when_not_running_returns_err() {
        let ct = CancellationToken::new();
        let config = config::HamsConfig {
            address: "127.0.0.1:18092".parse().unwrap(),
            ..config::HamsConfig::default()
        };
        let hams = Hams::new(ct, &config).unwrap();
        assert!(
            matches!(hams.stop(), Err(crate::hamserror::HamsError::NotRunning)),
            "Stopping a non-running Hams should return Err(HamsError::NotRunning)"
        );
    }

    #[test]
    fn test_hams_double_start_returns_err() {
        let ct = CancellationToken::new();
        let config = config::HamsConfig {
            address: "127.0.0.1:18093".parse().unwrap(),
            ..config::HamsConfig::default()
        };
        let hams = Hams::new(ct, &config).unwrap();
        hams.start().unwrap();
        assert!(
            hams.start().is_err(),
            "Starting an already-running Hams should return Err"
        );
        hams.stop().unwrap();
        assert!(
            matches!(hams.stop(), Err(crate::hamserror::HamsError::NotRunning)),
            "Stopping an already-stopped Hams should return Err(HamsError::NotRunning)"
        );
    }

    /// Add and remove probes from HaMS
    #[test]
    fn add_probes_to_hams_alive() {
        let hams = Hams::new(CancellationToken::new(), &HamsConfig::default()).unwrap();
        let probe0 = crate::probes::ProbeManual::new("probe0", true).unwrap();
        let probe1 = crate::probes::ProbeManual::new("probe1", true).unwrap();

        // todo!("Add the probe to the hams");
        hams.alive_insert(probe0.clone())
            .expect("Should be able to add the probe");
        hams.alive_insert(probe0.clone())
            .expect_err("Should not be able to add the same probe twice");

        hams.alive_insert(probe1.clone())
            .expect("Should be able to add the probe");

        hams.alive_remove(&probe0)
            .expect("Should be able to remove the probe");
        hams.alive_remove(&probe0)
            .expect_err("Should not be able to remove the same probe twice");

        hams.alive_remove(&probe1)
            .expect("Should be able to remove the probe");
    }

    /// Add and remove probes from HaMS ready and alive
    #[test]
    fn add_probes_to_hams_ready() {
        let hams = Hams::new(CancellationToken::new(), &HamsConfig::default()).unwrap();
        let probe0 = crate::probes::ProbeManual::new("probe0", true).unwrap();
        let probe1 = crate::probes::ProbeManual::new("probe1", true).unwrap();

        hams.ready_insert(probe0.clone())
            .expect("Should be able to add the probe");
        hams.ready_insert(probe0.clone())
            .expect_err("Should not be able to add the same probe twice");

        hams.ready_insert(probe1.clone())
            .expect("Should be able to add the probe");

        hams.ready_remove(&probe0)
            .expect("Should be able to remove the probe");
        hams.ready_remove(&probe0)
            .expect_err("Should not be able to remove the same probe twice");

        hams.ready_remove(&probe1)
            .expect("Should be able to remove the probe");
    }

    /// Add and remove probes from HaMS startup
    #[test]
    fn add_probes_to_hams_startup() {
        let hams = Hams::new(CancellationToken::new(), &HamsConfig::default()).unwrap();
        let probe0 = crate::probes::ProbeManual::new("probe0", true).unwrap();
        let probe1 = crate::probes::ProbeManual::new("probe1", true).unwrap();

        hams.startup_insert(probe0.clone())
            .expect("Should be able to add the probe");
        hams.startup_insert(probe0.clone())
            .expect_err("Should not be able to add the same probe twice");

        hams.startup_insert(probe1.clone())
            .expect("Should be able to add the probe");

        hams.startup_remove(&probe0)
            .expect("Should be able to remove the probe");
        hams.startup_remove(&probe0)
            .expect_err("Should not be able to remove the same probe twice");

        hams.startup_remove(&probe1)
            .expect("Should be able to remove the probe");
    }

    #[test]
    fn test_typed_already_running_on_double_start() {
        let ct = CancellationToken::new();
        let config = config::HamsConfig {
            address: "127.0.0.1:0".parse().unwrap(),
            ..config::HamsConfig::default()
        };
        let hams = Hams::new(ct, &config).unwrap();
        hams.start().unwrap();
        let err = hams.start().unwrap_err();
        assert!(
            matches!(err, crate::hamserror::HamsError::AlreadyRunning),
            "Expected HamsError::AlreadyRunning, got {err:?}"
        );
        hams.stop().unwrap();
    }

    #[test]
    fn test_prometheus_safe_closure_lifecycle() {
        use std::io::{Read, Write};
        use std::net::TcpStream;
        use std::sync::{
            Arc,
            atomic::{AtomicBool, AtomicUsize, Ordering},
        };
        use std::time::Duration;

        struct DropFlag(Arc<AtomicBool>);
        impl Drop for DropFlag {
            fn drop(&mut self) {
                self.0.store(true, Ordering::SeqCst);
            }
        }

        let port = 18095;
        let config = config::HamsConfig {
            address: format!("127.0.0.1:{port}").parse().unwrap(),
            name: "prom_closure_test".to_string(),
            version: "0.1.0".to_string(),
        };
        let hams = Hams::new(CancellationToken::new(), &config).unwrap();

        let calls = Arc::new(AtomicUsize::new(0));
        let calls_clone = calls.clone();
        let dropped_first = Arc::new(AtomicBool::new(false));
        let flag1 = DropFlag(dropped_first.clone());

        hams.register_prometheus(move || {
            let _keep = &flag1;
            let n = calls_clone.fetch_add(1, Ordering::SeqCst) + 1;
            format!("test_counter {n}\n")
        })
        .unwrap();

        hams.start().unwrap();
        std::thread::sleep(Duration::from_millis(100));

        let scrape_metrics = || -> String {
            let mut stream = TcpStream::connect(format!("127.0.0.1:{port}")).unwrap();
            stream
                .write_all(
                    b"GET /hams/metrics HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
                )
                .unwrap();
            let mut buf = String::new();
            stream.read_to_string(&mut buf).unwrap();
            buf
        };

        let resp1 = scrape_metrics();
        assert!(resp1.contains("200 OK"), "Unexpected response: {resp1}");
        assert!(resp1.contains("test_counter 1"), "Unexpected body: {resp1}");
        assert_eq!(calls.load(Ordering::SeqCst), 1);

        // Re-registering replaces and drops the first closure
        let dropped_second = Arc::new(AtomicBool::new(false));
        let flag2 = DropFlag(dropped_second.clone());
        hams.register_prometheus(move || {
            let _keep = &flag2;
            "second_metric 99\n".to_string()
        })
        .unwrap();
        assert!(
            dropped_first.load(Ordering::SeqCst),
            "First closure should be dropped upon re-registration"
        );

        let resp2 = scrape_metrics();
        assert!(
            resp2.contains("second_metric 99"),
            "Unexpected body: {resp2}"
        );

        // Deregistering drops the second closure
        hams.deregister_prometheus().unwrap();
        assert!(
            dropped_second.load(Ordering::SeqCst),
            "Second closure should be dropped upon deregistration"
        );

        let resp3 = scrape_metrics();
        assert!(
            resp3.contains("hams_draining 0") && !resp3.contains("second_metric"),
            "Unexpected body after deregister: {resp3}"
        );

        // Dropping Hams without explicit deregistration drops the third closure
        let dropped_third = Arc::new(AtomicBool::new(false));
        let flag3 = DropFlag(dropped_third.clone());
        hams.register_prometheus(move || {
            let _keep = &flag3;
            "third_metric 1\n".to_string()
        })
        .unwrap();

        hams.stop().unwrap();
        drop(hams);
        assert!(
            dropped_third.load(Ordering::SeqCst),
            "Third closure should be dropped when Hams is dropped"
        );
    }

    #[test]
    fn test_prometheus_closure_panic_and_nul_safety() {
        use std::io::{Read, Write};
        use std::net::TcpStream;
        use std::time::Duration;

        let port = 18096;
        let config = config::HamsConfig {
            address: format!("127.0.0.1:{port}").parse().unwrap(),
            name: "prom_safety_test".to_string(),
            version: "0.1.0".to_string(),
        };
        let hams = Hams::new(CancellationToken::new(), &config).unwrap();
        hams.start().unwrap();
        std::thread::sleep(Duration::from_millis(100));

        let scrape_metrics = || -> String {
            let mut stream = TcpStream::connect(format!("127.0.0.1:{port}")).unwrap();
            stream
                .write_all(
                    b"GET /hams/metrics HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
                )
                .unwrap();
            let mut buf = String::new();
            stream.read_to_string(&mut buf).unwrap();
            buf
        };

        // Panicking closure must not unwind across FFI or crash the server
        hams.register_prometheus(|| -> String { panic!("boom inside metrics") })
            .unwrap();
        let resp_panic = scrape_metrics();
        assert!(
            resp_panic.contains("200 OK"),
            "Server should remain responsive after closure panic: {resp_panic}"
        );

        // Interior NUL byte must not panic CString::new
        hams.register_prometheus(|| "bad\0metric".to_string())
            .unwrap();
        let resp_nul = scrape_metrics();
        assert!(
            resp_nul.contains("200 OK"),
            "Server should remain responsive after interior NUL: {resp_nul}"
        );

        hams.stop().unwrap();
    }

    #[test]
    fn test_bound_port_synchronous_bind_and_drain_lifecycle() {
        use std::io::{Read, Write};
        use std::net::{TcpListener, TcpStream};

        let ct = CancellationToken::new();
        let config = config::HamsConfig {
            address: "127.0.0.1:0".parse().unwrap(),
            name: "hamsrs_drain_test".to_string(),
            version: "0.1.0".to_string(),
        };
        let hams = Hams::new(ct.clone(), &config).unwrap();

        assert_eq!(hams.bound_port().unwrap(), None);
        assert_eq!(hams.is_draining().unwrap(), false);
        assert!(matches!(hams.drain(), Err(HamsError::NotRunning)));

        hams.start().unwrap();
        let port = hams
            .bound_port()
            .unwrap()
            .expect("bound_port must be Some immediately after start()");
        assert!(port > 0);
        assert!(matches!(hams.start(), Err(HamsError::AlreadyRunning)));

        let http_get = |path: &str| -> String {
            let mut stream = TcpStream::connect(format!("127.0.0.1:{port}")).unwrap();
            stream
                .write_all(
                    format!("GET {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
                        .as_bytes(),
                )
                .unwrap();
            let mut buf = String::new();
            stream.read_to_string(&mut buf).unwrap();
            buf
        };

        assert!(http_get("/hams/ready").contains("200 OK"));
        assert!(!ct.is_cancelled());

        // Trigger drain via Kubernetes preStop endpoint
        assert!(http_get("/hams/shutdown").contains("200 OK"));
        assert!(ct.is_cancelled());
        assert_eq!(hams.is_draining().unwrap(), true);
        assert!(http_get("/hams/ready").contains("503 Service Unavailable"));
        assert!(http_get("/hams/alive").contains("200 OK"));

        // Stop cleanly from Draining
        hams.stop().unwrap();
        assert_eq!(hams.bound_port().unwrap(), None);
        assert_eq!(hams.is_draining().unwrap(), false);

        // Synchronous bind failure forwards detailed FFI error
        let blocker = TcpListener::bind("127.0.0.1:0").unwrap();
        let occupied_cfg = config::HamsConfig {
            address: blocker.local_addr().unwrap(),
            name: "hamsrs_bind_fail".to_string(),
            version: "0.1.0".to_string(),
        };
        let hams_fail = Hams::new(CancellationToken::new(), &occupied_cfg).unwrap();
        let err = hams_fail
            .start()
            .expect_err("start() must fail synchronously on occupied port");
        assert!(
            matches!(err, HamsError::FfiError(_)),
            "expected FfiError on bind conflict, got: {err:?}"
        );
        assert_eq!(hams_fail.bound_port().unwrap(), None);
    }

    #[test]
    fn test_probe_options_timeout_cache_and_metrics_end_to_end() {
        use crate::probes::ProbeCustom;
        use std::io::{Read, Write};
        use std::net::TcpStream;
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::time::Duration;

        let config = config::HamsConfig {
            address: "127.0.0.1:0".parse().unwrap(),
            name: "hamsrs_opts_test".to_string(),
            version: "0.1.0".to_string(),
        };
        let hams = Hams::new(CancellationToken::new(), &config).unwrap();

        let ready_calls = Arc::new(AtomicUsize::new(0));
        let ready_calls_cb = ready_calls.clone();
        let ready_probe = ProbeCustom::new("rs_cached", move || {
            ready_calls_cb.fetch_add(1, Ordering::SeqCst);
            true
        })
        .unwrap();

        let slow_probe = ProbeCustom::new("rs_slow", || {
            std::thread::sleep(Duration::from_millis(120));
            true
        })
        .unwrap();

        hams.ready_insert_with_options(
            ready_probe,
            ProbeOptions::new().with_cache_ttl(Duration::from_millis(250)),
        )
        .unwrap();
        hams.alive_insert_with_options(
            slow_probe,
            ProbeOptions::new().with_timeout(Duration::from_millis(25)),
        )
        .unwrap();

        hams.start().unwrap();
        let port = hams.bound_port().unwrap().unwrap();

        let http_get = |path: &str| -> String {
            let mut stream = TcpStream::connect(format!("127.0.0.1:{port}")).unwrap();
            stream
                .write_all(
                    format!("GET {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
                        .as_bytes(),
                )
                .unwrap();
            let mut buf = String::new();
            stream.read_to_string(&mut buf).unwrap();
            buf
        };

        let r1 = http_get("/hams/ready_verbose");
        assert!(r1.contains("200 OK"), "{r1}");
        assert!(r1.contains("\"cached\":false"), "{r1}");
        assert!(r1.contains("\"duration_ms\""), "{r1}");

        let r2 = http_get("/hams/ready_verbose");
        assert!(r2.contains("200 OK"), "{r2}");
        assert!(r2.contains("\"cached\":true"), "{r2}");
        assert_eq!(ready_calls.load(Ordering::SeqCst), 1);

        let a1 = http_get("/hams/alive_verbose");
        assert!(a1.contains("503 Service Unavailable"), "{a1}");
        assert!(a1.contains("timed out after 25ms"), "{a1}");

        let metrics = http_get("/hams/metrics");
        assert!(metrics.contains("200 OK"), "{metrics}");
        assert!(
            metrics.contains("hams_probe_cache_hits_total{tier=\"ready\",probe=\"rs_cached\"} 1\n"),
            "{metrics}"
        );
        assert!(
            metrics.contains(
                "hams_probe_checks_total{tier=\"alive\",probe=\"rs_slow\",result=\"timeout\"} 1\n"
            ),
            "{metrics}"
        );

        hams.stop().unwrap();
    }
}
