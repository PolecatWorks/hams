//! Custom host-callback probe with shared-ownership cleanup over the C-API.

use async_trait::async_trait;
use ffi_helpers::catch_panic;
use libc::{c_char, c_void};
use std::ffi::CStr;
use std::fmt;
use std::sync::Arc;
use std::time::SystemTime;
use tracing::info;

use crate::error::HamsError;

use super::{AsyncHealthProbe, BoxedHealthProbe};

struct CustomProbeInner {
    name: String,
    check_cb: extern "C" fn(*const c_void) -> i32,
    free_state_cb: Option<extern "C" fn(*mut c_void)>,
    state: *mut c_void,
}

// SAFETY: Host callbacks and state pointers passed to `probe_custom_new` must be thread-safe
// (`Send + Sync`) so HaMS can invoke `check_cb` on its blocking pool and run `free_state_cb`
// once the final `Arc` reference drops.
unsafe impl Send for CustomProbeInner {}
unsafe impl Sync for CustomProbeInner {}

impl fmt::Debug for CustomProbeInner {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CustomProbeInner")
            .field("name", &self.name)
            .finish()
    }
}

impl Drop for CustomProbeInner {
    fn drop(&mut self) {
        if let Some(free_cb) = self.free_state_cb {
            free_cb(self.state);
        }
    }
}

/// Probe backed by a host-supplied C callback executed on Tokio's blocking worker pool.
#[derive(Debug, Clone)]
pub struct CustomProbe {
    inner: Arc<CustomProbeInner>,
}

impl CustomProbe {
    /// Construct a new [`CustomProbe`] wrapping a check callback, optional destructor, and state.
    pub fn new<S: Into<String>>(
        name: S,
        check_cb: extern "C" fn(*const c_void) -> i32,
        free_state_cb: Option<extern "C" fn(*mut c_void)>,
        state: *mut c_void,
    ) -> Self {
        Self {
            inner: Arc::new(CustomProbeInner {
                name: name.into(),
                check_cb,
                free_state_cb,
                state,
            }),
        }
    }

    /// Return the probe name.
    pub fn name(&self) -> &str {
        &self.inner.name
    }
}

#[async_trait]
impl AsyncHealthProbe for CustomProbe {
    fn name(&self) -> &str {
        &self.inner.name
    }

    async fn check(&self, _time: SystemTime) -> Result<bool, HamsError> {
        let inner = Arc::clone(&self.inner);
        let status =
            tokio::task::spawn_blocking(move || (inner.check_cb)(inner.state as *const c_void))
                .await?;

        match status {
            1 => Ok(true),
            0 => Ok(false),
            other => Err(HamsError::Message(format!(
                "Custom probe '{}' returned error code {other}",
                self.inner.name
            ))),
        }
    }
}

/// Create a new [`CustomProbe`] backed by a host check callback and optional state destructor.
///
/// If this function returns `NULL` (null `name`, null `check_cb`, or invalid UTF-8 in `name`),
/// it does **not** take ownership of `state` and does **not** invoke `free_state_cb`.
///
/// # Safety
/// `name` must be a non-null NUL-terminated UTF-8 string. `check_cb` and `state` must remain
/// valid and thread-safe until all references (including registered tiers/tasks) drop and
/// `free_state_cb` (if supplied) is invoked.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn probe_custom_new(
    name: *const c_char,
    check_cb: Option<extern "C" fn(*const c_void) -> i32>,
    free_state_cb: Option<extern "C" fn(*mut c_void)>,
    state: *mut c_void,
) -> *mut CustomProbe {
    ffi_helpers::null_pointer_check!(name);

    let Some(check_cb) = check_cb else {
        ffi_helpers::update_last_error(HamsError::Message(
            "Null check callback passed to probe_custom_new".to_string(),
        ));
        return std::ptr::null_mut();
    };

    catch_panic!(
        let name_str = unsafe { CStr::from_ptr(name) }
            .to_str()
            .map_err(HamsError::from)?;

        let probe = CustomProbe::new(name_str, check_cb, free_state_cb, state);
        Ok(Box::into_raw(Box::new(probe)))
    )
}

/// Free a [`CustomProbe`] handle previously returned by [`probe_custom_new`].
///
/// Because [`CustomProbe`] shares ownership via `Arc`, freeing the handle drops only this handle's
/// reference; `free_state_cb` runs once all registered/boxed references also drop.
///
/// # Safety
/// `ptr` must be null or a valid pointer allocated by [`probe_custom_new`] and not yet freed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn probe_custom_free(ptr: *mut CustomProbe) -> i32 {
    ffi_helpers::null_pointer_check!(ptr);
    catch_panic!(
        let probe = unsafe { Box::from_raw(ptr) };
        info!("Releasing CustomProbe: {}", probe.name());
        drop(probe);
        Ok(1)
    )
}

/// Box a cloned [`CustomProbe`] handle into an opaque [`BoxedHealthProbe`] pointer.
///
/// # Safety
/// `ptr` must be a valid pointer allocated by [`probe_custom_new`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn probe_custom_boxed(ptr: *mut CustomProbe) -> *mut BoxedHealthProbe {
    ffi_helpers::null_pointer_check!(ptr);
    catch_panic!(
        let probe = unsafe { (*ptr).clone() };
        Ok(BoxedHealthProbe::new(probe).into_raw())
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::ffi_error_to_result;
    use std::ffi::CString;
    use std::ptr;
    use std::sync::atomic::{AtomicI32, AtomicUsize, Ordering};

    struct TestState {
        status: AtomicI32,
        freed_count: Arc<AtomicUsize>,
    }

    extern "C" fn test_check_cb(state: *const c_void) -> i32 {
        let st = unsafe { &*(state as *const TestState) };
        st.status.load(Ordering::SeqCst)
    }

    extern "C" fn test_free_cb(state: *mut c_void) {
        if !state.is_null() {
            let st = unsafe { Box::from_raw(state as *mut TestState) };
            st.freed_count.fetch_add(1, Ordering::SeqCst);
            drop(st);
        }
    }

    extern "C" fn panic_if_freed_cb(_state: *mut c_void) {
        panic!("free_state_cb must not be called when probe_custom_new fails");
    }

    #[test]
    fn test_probe_custom_new_failures_do_not_call_free_cb() {
        ffi_helpers::error_handling::clear_last_error();

        let dummy_state = ptr::null_mut();

        // Null name
        let p1 = unsafe {
            probe_custom_new(
                ptr::null(),
                Some(test_check_cb),
                Some(panic_if_freed_cb),
                dummy_state,
            )
        };
        assert!(p1.is_null());
        assert!(ffi_error_to_result().is_err());

        // Null check_cb
        let c_name = CString::new("bad_cb").unwrap();
        let p2 = unsafe {
            probe_custom_new(c_name.as_ptr(), None, Some(panic_if_freed_cb), dummy_state)
        };
        assert!(p2.is_null());
        let err = ffi_error_to_result().unwrap_err().to_string();
        assert!(err.contains("Null check callback"), "unexpected: {err}");

        // Invalid UTF-8 name
        let bad_utf8: [u8; 3] = [0xff, 0xfe, 0x00];
        let p3 = unsafe {
            probe_custom_new(
                bad_utf8.as_ptr() as *const c_char,
                Some(test_check_cb),
                Some(panic_if_freed_cb),
                dummy_state,
            )
        };
        assert!(p3.is_null());
        assert!(ffi_error_to_result().is_err());
    }

    #[tokio::test]
    #[cfg_attr(miri, ignore)]
    async fn test_probe_custom_arc_lifetime_and_return_codes() {
        let freed_count = Arc::new(AtomicUsize::new(0));
        let state = Box::into_raw(Box::new(TestState {
            status: AtomicI32::new(1),
            freed_count: freed_count.clone(),
        }));

        let c_name = CString::new("my_custom").unwrap();
        let custom = unsafe {
            probe_custom_new(
                c_name.as_ptr(),
                Some(test_check_cb),
                Some(test_free_cb),
                state as *mut c_void,
            )
        };
        assert!(!custom.is_null());

        let boxed_ptr = unsafe { probe_custom_boxed(custom) };
        assert!(!boxed_ptr.is_null());

        // Free handle early: boxed clone still holds Arc, so destructor must not run yet.
        assert_eq!(unsafe { probe_custom_free(custom) }, 1);
        assert_eq!(freed_count.load(Ordering::SeqCst), 0);

        let arc = unsafe { BoxedHealthProbe::from_raw(boxed_ptr) }.into_arc();
        assert_eq!(arc.name(), "my_custom");

        // Healthy (1)
        assert!(arc.check(SystemTime::now()).await.unwrap());

        // Unhealthy (0)
        unsafe { &*state }.status.store(0, Ordering::SeqCst);
        assert!(!arc.check(SystemTime::now()).await.unwrap());

        // Error (<0)
        unsafe { &*state }.status.store(-7, Ordering::SeqCst);
        let err = arc.check(SystemTime::now()).await.unwrap_err();
        assert!(err.to_string().contains("-7"), "unexpected error: {err}");

        // Final drop runs free_state_cb once
        drop(arc);
        assert_eq!(freed_count.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    #[cfg_attr(miri, ignore)]
    async fn test_probe_custom_null_free_cb() {
        let val = 1i32;
        extern "C" fn stack_check(state: *const c_void) -> i32 {
            unsafe { *(state as *const i32) }
        }
        let c_name = CString::new("no_free_cb").unwrap();
        let custom = unsafe {
            probe_custom_new(
                c_name.as_ptr(),
                Some(stack_check),
                None,
                &val as *const i32 as *mut c_void,
            )
        };
        assert!(!custom.is_null());
        let boxed = unsafe { probe_custom_boxed(custom) };
        assert_eq!(unsafe { probe_custom_free(custom) }, 1);
        let arc = unsafe { BoxedHealthProbe::from_raw(boxed) }.into_arc();
        assert!(arc.check(SystemTime::now()).await.unwrap());
        drop(arc);
    }
}
