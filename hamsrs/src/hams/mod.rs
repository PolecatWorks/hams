pub mod config;

use config::HamsConfig;
use libc::c_void;
use log::info;
use tokio_util::sync::CancellationToken;

use crate::{
    ffi::{self, ffitraits::BoxedHealthProbe},
    hamserror::FFIEnum,
    probes::Probe,
};

/// Hams is an FFI struct to opaquely handle the object that was created by the Hams API.
///
/// This allows the developer to use the Hams C API using safe rust.
/// Following this example of wrapping the pointer: https://medium.com/dwelo-r-d/wrapping-unsafe-c-libraries-in-rust-d75aeb283c65
pub struct Hams {
    // This pointer must never be allowed to leave the struct
    c: *mut ffi::Hams,
    // Heap-allocated cancellation token pointer registered with HaMS shutdown callback and reclaimed on Drop
    ct_ptr: *mut CancellationToken,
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
    pub fn new(
        ct: CancellationToken,
        config: &HamsConfig,
    ) -> Result<Hams, crate::hamserror::HamsError> {
        info!("Registering HaMS: {} @{}", config.name, config.address);
        let c_name = std::ffi::CString::new(config.name.clone())?;
        let c_version = std::ffi::CString::new(config.version.clone())?;
        let c_address = std::ffi::CString::new(config.address.to_string())?;
        let c_logging = config.logging;

        // SAFETY: The C strings are created from Rust strings and are valid for the duration of the call.
        let c = unsafe {
            ffi::hams_new(
                c_name.as_ptr(),
                c_version.as_ptr(),
                c_address.as_ptr(),
                c_logging,
            )
        };
        if c.is_null() {
            return Err(crate::hamserror::HamsError::Message(
                "Failed to create Hams object".to_string(),
            ));
        }

        let ct_ptr = Box::into_raw(Box::new(ct.clone()));

        // SAFETY: `c` is checked for null above. `ct_ptr` stays valid until `Drop` deregisters the shutdown callback and frees it.
        let ct_retval = unsafe {
            ffi::hams_register_shutdown(c, Hams::c_cancel_ct, ct_ptr as *mut libc::c_void)
        };

        if ct_retval != FFIEnum::Success as i32 {
            // SAFETY: Registration failed; reclaim both `ct_ptr` and `c` to prevent leaks.
            unsafe {
                drop(Box::from_raw(ct_ptr));
                let _ = ffi::hams_free(c);
            }
            return Err(crate::hamserror::HamsError::Message(
                "Failed to register cancellation token".to_string(),
            ));
        }

        Ok(Hams { c, ct_ptr, ct })
    }

    /// This is a callback function that is called by the C API when it is time to stop
    /// We cancel the cancellation token here
    extern "C" fn c_cancel_ct(state: *mut libc::c_void) {
        // SAFETY: `state` is cast back to the original type `CancellationToken`. We assume the FFI passes back the correct pointer.
        let ct = unsafe { &mut *(state as *mut CancellationToken) };

        ct.cancel();
        info!("Cancellation token cancelled")
    }

    /// Start the HaMS
    ///
    /// This will start the HaMS and begin serving the readyness and liveness checks
    /// as well as the prometheus metrics
    ///
    pub fn start(&self) -> Result<(), crate::hamserror::HamsError> {
        // SAFETY: `self.c` is a valid pointer managed by Hams struct.
        let retval = unsafe { ffi::hams_start(self.c) };
        if retval == FFIEnum::AlreadyRunning as i32 {
            return Err(crate::hamserror::HamsError::AlreadyRunning);
        }
        if retval != FFIEnum::Success as i32 {
            return Err(crate::hamserror::HamsError::Message(
                "Failed to start HaMS".to_string(),
            ));
        }
        Ok(())
    }

    /// Stop the HaMS
    ///
    /// This will stop the HaMS and stop serving the readyness and liveness checks
    /// as well as the prometheus metrics
    pub fn stop(&self) -> Result<(), crate::hamserror::HamsError> {
        // SAFETY: `self.c` is a valid pointer managed by Hams struct.
        let retval = unsafe { ffi::hams_stop(self.c) };
        if retval == FFIEnum::NotRunning as i32 {
            return Err(crate::hamserror::HamsError::NotRunning);
        }
        if retval != FFIEnum::Success as i32 {
            return Err(crate::hamserror::HamsError::Message(
                "Failed to stop HaMS".to_string(),
            ));
        }
        Ok(())
    }

    /// Register a prometheus callback
    ///
    /// # Safety
    /// This function acts on a raw pointer to FFI.
    pub unsafe fn register_prometheus(
        &self,
        my_cb: extern "C" fn(state: *const c_void) -> *mut libc::c_char,
        my_cb_free: extern "C" fn(*mut libc::c_char),
        state: *const c_void,
    ) -> Result<(), crate::hamserror::HamsError> {
        // SAFETY: The caller must ensure that the callback functions and state are valid.
        let retval = unsafe { ffi::hams_register_prometheus(self.c, my_cb, my_cb_free, state) };
        if retval != FFIEnum::Success as i32 {
            return Err(crate::hamserror::HamsError::Message(
                "Failed to register prometheus".to_string(),
            ));
        }
        Ok(())
    }

    /// De-register the prometheus
    /// This will stop the prometheus metrics from being served
    pub fn deregister_prometheus(&self) -> Result<(), crate::hamserror::HamsError> {
        // SAFETY: `self.c` is a valid pointer managed by Hams struct.
        let retval = unsafe { ffi::hams_deregister_prometheus(self.c) };
        if retval != FFIEnum::Success as i32 {
            return Err(crate::hamserror::HamsError::Message(
                "Failed to deregister prometheus".to_string(),
            ));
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
    pub fn alive_insert<T: Probe>(&self, probe: T) -> Result<(), crate::hamserror::HamsError> {
        let probe_c = BoxedHealthProbe::into_raw(probe.boxed()?)
            as *mut ffi::ffitraits::BoxedHealthProbe<'static>;

        // SAFETY: `self.c` is a valid pointer. `probe_c` is transferred to FFI which takes ownership.
        let retval = unsafe { ffi::hams_alive_insert(self.c, probe_c) };

        if retval != FFIEnum::Success as i32 {
            return Err(crate::hamserror::HamsError::Message(
                "Failed to insert probe into alive checks".to_string(),
            ));
        }
        Ok(())
    }

    pub fn alive_remove<T: Probe + Clone>(
        &self,
        probe: &T,
    ) -> Result<(), crate::hamserror::HamsError> {
        // get a boxed version of the probe (via cloning inside boxed)
        let b_probe = probe.boxed()?;
        // probe_c is a reference to b_probe (with ownership)
        let probe_c =
            BoxedHealthProbe::into_raw(b_probe) as *mut ffi::ffitraits::BoxedHealthProbe<'static>;

        // SAFETY: `self.c` is a valid pointer. `probe_c` is passed to FFI.
        let retval = unsafe { ffi::hams_alive_remove(self.c, probe_c) };
        if retval != FFIEnum::Success as i32 {
            return Err(crate::hamserror::HamsError::Message(
                "Failed to remove probe from alive checks".to_string(),
            ));
        }
        // b_probe is dropped here
        Ok(())
    }

    /// Insert a probe into the alive checks
    ///
    /// This will insert a probe into the alive checks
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
    /// let probe = ProbeManual::new("ready-probe", true).unwrap();
    /// hams.ready_insert(probe);
    /// ```
    pub fn ready_insert<T: Probe>(&self, probe: T) -> Result<(), crate::hamserror::HamsError> {
        let probe_c = BoxedHealthProbe::into_raw(probe.boxed()?)
            as *mut ffi::ffitraits::BoxedHealthProbe<'static>;

        // SAFETY: `self.c` is a valid pointer. `probe_c` is passed to FFI.
        let retval = unsafe { ffi::hams_ready_insert(self.c, probe_c) };

        if retval != FFIEnum::Success as i32 {
            return Err(crate::hamserror::HamsError::Message(
                "Failed to insert probe into ready checks".to_string(),
            ));
        }

        Ok(())
    }

    pub fn ready_remove(
        &self,
        probe: &dyn crate::probes::Probe,
    ) -> Result<(), crate::hamserror::HamsError> {
        let probe_c = BoxedHealthProbe::into_raw(probe.boxed()?) as *mut ffi::BProbe;

        // SAFETY: `self.c` is a valid pointer. `probe_c` is passed to FFI.
        let retval = unsafe { ffi::hams_ready_remove(self.c, probe_c) };

        if retval != FFIEnum::Success as i32 {
            return Err(crate::hamserror::HamsError::Message(
                "Failed to remove probe from ready checks".to_string(),
            ));
        }
        Ok(())
    }

    /// Insert a task into the startup tasks
    ///
    /// This will insert a task into the startup tasks
    pub fn startup_task_insert<T: Probe>(
        &self,
        probe: T,
        retries: u32,
        sleep_ms: u64,
        timeout_ms: u64,
    ) -> Result<(), crate::hamserror::HamsError> {
        let probe_c = BoxedHealthProbe::into_raw(probe.boxed()?)
            as *mut ffi::ffitraits::BoxedHealthProbe<'static>;

        let retval = unsafe {
            ffi::hams_startup_task_insert(self.c, probe_c, retries, sleep_ms, timeout_ms)
        };

        if retval != FFIEnum::Success as i32 {
            return Err(crate::hamserror::HamsError::Message(
                "Failed to insert task into startup tasks".to_string(),
            ));
        }
        Ok(())
    }

    /// Insert a task into the shutdown tasks
    ///
    /// This will insert a task into the shutdown tasks
    pub fn shutdown_task_insert<T: Probe>(
        &self,
        probe: T,
        retries: u32,
        sleep_ms: u64,
        timeout_ms: u64,
    ) -> Result<(), crate::hamserror::HamsError> {
        let probe_c = BoxedHealthProbe::into_raw(probe.boxed()?)
            as *mut ffi::ffitraits::BoxedHealthProbe<'static>;

        let retval = unsafe {
            ffi::hams_shutdown_task_insert(self.c, probe_c, retries, sleep_ms, timeout_ms)
        };

        if retval != FFIEnum::Success as i32 {
            return Err(crate::hamserror::HamsError::Message(
                "Failed to insert task into shutdown tasks".to_string(),
            ));
        }
        Ok(())
    }

    /// Insert a probe into the startup checks
    ///
    /// This will insert a probe into the startup checks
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
    /// let probe = ProbeManual::new("startup-probe", true).unwrap();
    /// hams.startup_insert(probe);
    /// ```
    pub fn startup_insert<T: Probe>(&self, probe: T) -> Result<(), crate::hamserror::HamsError> {
        let probe_c = BoxedHealthProbe::into_raw(probe.boxed()?)
            as *mut ffi::ffitraits::BoxedHealthProbe<'static>;

        // SAFETY: `self.c` is a valid pointer. `probe_c` is passed to FFI.
        let retval = unsafe { ffi::hams_startup_insert(self.c, probe_c) };

        if retval != FFIEnum::Success as i32 {
            return Err(crate::hamserror::HamsError::Message(
                "Failed to insert probe into startup checks".to_string(),
            ));
        }

        Ok(())
    }

    pub fn startup_remove(
        &self,
        probe: &dyn crate::probes::Probe,
    ) -> Result<(), crate::hamserror::HamsError> {
        let probe_c = BoxedHealthProbe::into_raw(probe.boxed()?) as *mut ffi::BProbe;

        // SAFETY: `self.c` is a valid pointer. `probe_c` is passed to FFI.
        let retval = unsafe { ffi::hams_startup_remove(self.c, probe_c) };

        if retval != FFIEnum::Success as i32 {
            return Err(crate::hamserror::HamsError::Message(
                "Failed to remove probe from startup checks".to_string(),
            ));
        }
        Ok(())
    }
}

/// This trait automatically handles the deallocation of the hams api when the Hams object
/// goes out of scope
impl Drop for Hams {
    /// Releases the HaMS ffi on drop
    fn drop(&mut self) {
        // SAFETY: `self.c` and `self.ct_ptr` are valid pointers owned by `Hams`.
        // Deregister the shutdown callback first (synchronized by HaMS's mutex) so `ct_ptr`
        // cannot be dereferenced after we free it.
        let _ = unsafe { ffi::hams_deregister_shutdown(self.c) };

        let retval = unsafe { ffi::hams_free(self.c) };
        unsafe { drop(Box::from_raw(self.ct_ptr)) };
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
}
