mod custom;
mod dns;
mod http;
mod kick;
mod manual;
mod tcp;

pub use custom::ProbeCustom;
pub use dns::ProbeDns;
pub use http::ProbeHttp;
pub use kick::ProbeKick;
pub use manual::ProbeManual;
pub use tcp::ProbeTcp;

use crate::{ffi, hamserror::HamsError};

/// RAII wrapper around a heap-allocated FFI boxed probe pointer (`*mut ffi::BProbe`).
///
/// Automatically frees the boxed probe via [`ffi::probe_free`] if dropped without
/// transferring ownership to a HaMS tier or task list via [`BoxedProbe::into_raw`].
pub struct BoxedProbe {
    ptr: *mut ffi::BProbe,
}

impl BoxedProbe {
    /// Wrap a non-null `*mut ffi::BProbe` returned by `libhams`.
    ///
    /// # Safety
    /// `ptr` must be a valid heap-allocated pointer returned by `probe_*_boxed`.
    pub(crate) unsafe fn from_raw(ptr: *mut ffi::BProbe) -> Result<Self, HamsError> {
        if ptr.is_null() {
            return Err(crate::hamserror::last_ffi_error("Could not box probe"));
        }
        Ok(Self { ptr })
    }

    /// Transfer ownership of the raw pointer to `libhams`, bypassing RAII cleanup.
    pub(crate) fn into_raw(self) -> *mut ffi::BProbe {
        let ptr = self.ptr;
        std::mem::forget(self);
        ptr
    }
}

impl Drop for BoxedProbe {
    fn drop(&mut self) {
        if !self.ptr.is_null() {
            // SAFETY: `self.ptr` was returned by `probe_*_boxed` and has not been transferred.
            unsafe { ffi::probe_free(self.ptr) };
        }
    }
}

pub trait Probe {
    /// Get the RAII [`BoxedProbe`] for the probe.
    ///
    /// Used internally to transfer an owned boxed handle across the C-API.
    ///
    /// # Errors
    /// Returns a [`HamsError`] if the probe cannot be boxed.
    fn boxed(&self) -> Result<BoxedProbe, HamsError>;
}
