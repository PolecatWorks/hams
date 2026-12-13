use std::sync::Arc;

use crate::ffi;
use crate::hamserror::HamsError;
use log::info;

use super::{BoxedProbe, Probe};

/// Inner struct for the Manual Probe to manage lifecycle against the FFI
#[derive(Debug)]
pub struct ProbeManualInner {
    pub c: *mut ffi::ManualProbe,
}

unsafe impl Send for ProbeManualInner {}
unsafe impl Sync for ProbeManualInner {}

impl Drop for ProbeManualInner {
    /// Releases the HaMS FFI handle on drop
    fn drop(&mut self) {
        // SAFETY: `self.c` is a valid pointer that this struct owns.
        let retval = unsafe { ffi::probe_manual_free(self.c) };
        if retval == 0 {
            panic!("FAILED to free Probe");
        }

        info!("Manual Probe freed")
    }
}

impl ProbeManualInner {
    pub fn new<S>(name: S, valid: bool) -> Result<ProbeManualInner, HamsError>
    where
        S: std::fmt::Display + Into<String>,
    {
        info!("New ManualHealthProbe: {name}");

        let c_name = std::ffi::CString::new(name.into())?;
        // SAFETY: `c_name` string is valid.
        let c = unsafe { ffi::probe_manual_new(c_name.as_ptr(), valid) };

        if c.is_null() {
            return Err(crate::hamserror::last_ffi_error(
                "Failed to create Probe object",
            ));
        }
        Ok(ProbeManualInner { c })
    }

    /// Enable the probe
    pub fn enable(&self) -> Result<(), HamsError> {
        // SAFETY: `self.c` is a valid pointer.
        let retval = unsafe { ffi::probe_manual_enable(self.c) };
        if retval != crate::hamserror::FFIEnum::Success as i32 {
            return Err(crate::hamserror::last_ffi_error("Failed to enable Probe"));
        }
        Ok(())
    }

    /// Disable the probe
    pub fn disable(&self) -> Result<(), HamsError> {
        // SAFETY: `self.c` is a valid pointer.
        let retval = unsafe { ffi::probe_manual_disable(self.c) };
        if retval != crate::hamserror::FFIEnum::Success as i32 {
            return Err(crate::hamserror::last_ffi_error("Failed to disable Probe"));
        }
        Ok(())
    }

    /// Toggle the probe
    pub fn toggle(&self) -> Result<(), HamsError> {
        // SAFETY: `self.c` is a valid pointer.
        let retval = unsafe { ffi::probe_manual_toggle(self.c) };
        if retval != crate::hamserror::FFIEnum::Success as i32 {
            return Err(crate::hamserror::last_ffi_error("Failed to toggle Probe"));
        }
        Ok(())
    }

    /// Check the probe
    pub fn check(&self) -> Result<bool, HamsError> {
        // SAFETY: `self.c` is a valid pointer.
        let retval = unsafe { ffi::probe_manual_check(self.c) };
        if retval == -1 {
            return Err(crate::hamserror::last_ffi_error("Failed to check Probe"));
        }
        Ok(retval == 1)
    }

    fn boxed(&self) -> Result<BoxedProbe, HamsError> {
        // SAFETY: `self.c` is a valid pointer.
        let c = unsafe { ffi::probe_manual_boxed(self.c) };
        // SAFETY: `BoxedProbe::from_raw` validates non-null and takes ownership until transferred.
        unsafe { BoxedProbe::from_raw(c) }
    }
}

/// A probe that can be manually toggled between healthy and unhealthy states.
///
/// This is useful for manually controlling the health status of an application,
/// typically via an admin interface or for testing purposes.
#[derive(Clone, Debug)]
pub struct ProbeManual {
    pub inner: Arc<ProbeManualInner>,
}

impl Probe for ProbeManual {
    fn boxed(&self) -> Result<BoxedProbe, HamsError> {
        self.inner.boxed()
    }
}

impl ProbeManual {
    /// Construct a new manual probe
    pub fn new<S>(name: S, valid: bool) -> Result<ProbeManual, HamsError>
    where
        S: Into<String> + std::fmt::Display,
    {
        Ok(ProbeManual {
            inner: Arc::new(ProbeManualInner::new(name, valid)?),
        })
    }

    /// Enable the probe (set status to healthy)
    pub fn enable(&self) -> Result<(), HamsError> {
        self.inner.enable()
    }

    /// Disable the probe (set status to unhealthy)
    pub fn disable(&self) -> Result<(), HamsError> {
        self.inner.disable()
    }

    /// Toggle the probe's status between healthy and unhealthy
    pub fn toggle(&self) -> Result<(), HamsError> {
        self.inner.toggle()
    }

    /// Check the current status of the probe
    pub fn check(&self) -> Result<bool, HamsError> {
        self.inner.check()
    }
}

#[cfg(test)]
mod tests {
    use tokio_util::sync::CancellationToken;

    use crate::hams::config::HamsConfig;

    use super::*;

    #[test]
    fn test_manual_probe() {
        let probe_manual = ProbeManual::new("test_probe", true).unwrap();

        assert!(probe_manual.check().unwrap());
        probe_manual.disable().unwrap();
        assert!(!probe_manual.check().unwrap());

        probe_manual.enable().unwrap();
        assert!(probe_manual.check().unwrap());

        probe_manual.toggle().unwrap();
        assert!(!probe_manual.check().unwrap());
        probe_manual.toggle().unwrap();
        assert!(probe_manual.check().unwrap());

        drop(probe_manual);
    }

    #[test]
    fn add_manual_probe_to_hams() {
        let hams =
            crate::hams::Hams::new(CancellationToken::new(), &HamsConfig::default()).unwrap();
        let probe_manual = ProbeManual::new("test_probe", true).unwrap();

        hams.alive_insert(probe_manual.clone()).unwrap();
        hams.alive_remove(&probe_manual).unwrap();
    }
}
