use std::ffi::CString;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;

use libc::c_void;
use log::{error, info};

use crate::ffi;
use crate::hamserror::{HamsError, last_ffi_error};

use super::{BoxedProbe, Probe};

type CustomCheckCallback = Box<dyn Fn() -> bool + Send + Sync + 'static>;

#[derive(Debug)]
pub struct ProbeCustomInner {
    pub c: *mut ffi::CustomProbe,
}

unsafe impl Send for ProbeCustomInner {}
unsafe impl Sync for ProbeCustomInner {}

impl Drop for ProbeCustomInner {
    fn drop(&mut self) {
        // SAFETY: `self.c` is a valid pointer returned by `ffi::probe_custom_new`.
        let retval = unsafe { ffi::probe_custom_free(self.c) };
        if retval == 0 {
            error!("Failed to free Custom Probe object");
        } else {
            info!("Custom Probe handle freed");
        }
    }
}

extern "C" fn c_custom_check_cb(state: *const c_void) -> i32 {
    if state.is_null() {
        return -1;
    }
    let result = catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: `state` points to a live `CustomCheckCallback` kept alive by `libhams`'s `Arc`.
        let cb = unsafe { &*(state as *const CustomCheckCallback) };
        cb()
    }));
    match result {
        Ok(true) => 1,
        Ok(false) => 0,
        Err(_) => {
            error!("Custom probe closure panicked");
            -1
        }
    }
}

extern "C" fn c_custom_free_cb(state: *mut c_void) {
    if !state.is_null() {
        // SAFETY: `state` was created by `Box::into_raw(Box::new(boxed))` in `ProbeCustom::new`
        // and is invoked once by `libhams` when the final `Arc` reference drops.
        unsafe { drop(Box::from_raw(state as *mut CustomCheckCallback)) };
    }
}

/// Safe closure-backed custom health probe backed by `libhams`'s custom-probe C-API.
#[derive(Clone, Debug)]
pub struct ProbeCustom {
    inner: Arc<ProbeCustomInner>,
}

impl Probe for ProbeCustom {
    fn boxed(&self) -> Result<BoxedProbe, HamsError> {
        // SAFETY: `self.inner.c` is valid while `self.inner` is alive.
        let c = unsafe { ffi::probe_custom_boxed(self.inner.c) };
        unsafe { BoxedProbe::from_raw(c) }
    }
}

impl ProbeCustom {
    /// Construct a new custom probe driven by a thread-safe Rust closure.
    ///
    /// Panics inside `check_fn` are caught safely before crossing the FFI boundary and treated as
    /// unhealthy (`503`). `check_fn` stays alive inside `libhams` even if the returned [`ProbeCustom`]
    /// handle is dropped while registered, and drops automatically once HaMS removes or stops it.
    pub fn new<S, F>(name: S, check_fn: F) -> Result<ProbeCustom, HamsError>
    where
        S: Into<String>,
        F: Fn() -> bool + Send + Sync + 'static,
    {
        let c_name = CString::new(name.into())?;

        let boxed: CustomCheckCallback = Box::new(check_fn);
        let raw = Box::into_raw(Box::new(boxed));

        // SAFETY: `c_name` is valid UTF-8 NUL-terminated. On null return, `libhams` does not
        // take ownership of `raw` or invoke `c_custom_free_cb`, so we reclaim `raw` immediately.
        let c = unsafe {
            ffi::probe_custom_new(
                c_name.as_ptr(),
                Some(c_custom_check_cb),
                Some(c_custom_free_cb),
                raw as *mut c_void,
            )
        };
        if c.is_null() {
            unsafe { drop(Box::from_raw(raw)) };
            return Err(last_ffi_error("Failed to create Custom Probe object"));
        }

        Ok(ProbeCustom {
            inner: Arc::new(ProbeCustomInner { c }),
        })
    }
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::net::TcpStream;
    use std::sync::atomic::{AtomicBool, Ordering};
    use tokio_util::sync::CancellationToken;

    use crate::{Hams, hams::config::HamsConfig};

    use super::*;

    struct DropFlag(Arc<AtomicBool>);
    impl Drop for DropFlag {
        fn drop(&mut self) {
            self.0.store(true, Ordering::SeqCst);
        }
    }

    #[test]
    fn test_custom_probe_interior_nul_drops_closure_cleanly() {
        let dropped = Arc::new(AtomicBool::new(false));
        let flag = DropFlag(dropped.clone());
        let err = ProbeCustom::new("bad\0name", move || {
            let _keep = &flag;
            true
        })
        .unwrap_err();
        assert!(matches!(err, HamsError::NulError(_)), "got {err:?}");
        assert!(
            dropped.load(Ordering::SeqCst),
            "closure must be dropped cleanly on CString NulError"
        );
    }

    #[test]
    fn test_custom_probe_live_toggle_early_drop_and_panic_safety() {
        let healthy = Arc::new(AtomicBool::new(true));
        let dropped = Arc::new(AtomicBool::new(false));
        let flag = DropFlag(dropped.clone());
        let healthy_clone = healthy.clone();

        let probe = ProbeCustom::new("closure_custom", move || {
            let _keep = &flag;
            healthy_clone.load(Ordering::SeqCst)
        })
        .unwrap();

        let config = HamsConfig {
            address: "127.0.0.1:0".parse().unwrap(),
            name: "custom_closure_http".to_string(),
            version: "0.1.0".to_string(),
        };
        let hams = Hams::new(CancellationToken::new(), &config).unwrap();
        hams.alive_insert(probe.clone()).unwrap();

        // Dropping the Rust handle early while registered keeps the closure alive in libhams.
        drop(probe);
        assert!(
            !dropped.load(Ordering::SeqCst),
            "closure should stay alive while registered in Hams"
        );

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

        assert!(http_get("/hams/alive").contains("200 OK"));
        let verbose = http_get("/hams/alive_verbose");
        assert!(verbose.contains("closure_custom"), "got {verbose}");

        healthy.store(false, Ordering::SeqCst);
        assert!(http_get("/hams/alive").contains("503 Service Unavailable"));

        healthy.store(true, Ordering::SeqCst);
        assert!(http_get("/hams/alive").contains("200 OK"));

        // Panicking closure returns 503 without crashing the server
        let panic_probe = ProbeCustom::new("panicky", || panic!("boom inside closure")).unwrap();
        hams.ready_insert(panic_probe).unwrap();
        let ready_resp = http_get("/hams/ready");
        assert!(
            ready_resp.contains("503 Service Unavailable"),
            "panicking custom probe must report 503, got {ready_resp}"
        );
        assert!(
            http_get("/hams/alive").contains("200 OK"),
            "server must remain healthy after panicking custom probe"
        );

        hams.stop().unwrap();
        drop(hams);
        assert!(
            dropped.load(Ordering::SeqCst),
            "closure must drop once Hams frees its final Arc reference"
        );
    }
}
