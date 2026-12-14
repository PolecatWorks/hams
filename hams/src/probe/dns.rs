//! Asynchronous DNS resolution probe.

use async_trait::async_trait;
use ffi_helpers::catch_panic;
use libc::c_char;
use std::ffi::CStr;
use std::time::SystemTime;
use tracing::info;

use super::{AsyncHealthProbe, BoxedHealthProbe};
use crate::error::HamsError;

/// Probe that verifies DNS resolution of a target hostname via Tokio's async resolver.
#[derive(Debug, Clone)]
pub struct DnsProbe {
    name: String,
    host: String,
}

impl DnsProbe {
    /// Construct a new [`DnsProbe`] for the given probe name and hostname.
    pub fn new<S: Into<String>>(name: S, host: &str) -> Result<Self, HamsError> {
        Ok(Self {
            name: name.into(),
            host: host.to_string(),
        })
    }

    /// Return the probe name.
    pub fn name(&self) -> &str {
        &self.name
    }
}

#[async_trait]
impl AsyncHealthProbe for DnsProbe {
    fn name(&self) -> &str {
        &self.name
    }

    async fn check(&self, _time: SystemTime) -> Result<bool, HamsError> {
        let addr_str = format!("{}:80", self.host);
        let mut iter = tokio::net::lookup_host(addr_str).await.map_err(|e| {
            HamsError::Message(format!(
                "DNS probe '{}' failed resolving '{}': {e}",
                self.name, self.host
            ))
        })?;
        if iter.next().is_some() {
            Ok(true)
        } else {
            Err(HamsError::Message(format!(
                "DNS probe '{}' returned no addresses for '{}'",
                self.name, self.host
            )))
        }
    }
}

/// Create a new [`DnsProbe`] over the C-API.
///
/// # Safety
/// `name` and `host` must be non-null NUL-terminated UTF-8 strings.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn probe_dns_new(name: *const c_char, host: *const c_char) -> *mut DnsProbe {
    ffi_helpers::null_pointer_check!(name);
    ffi_helpers::null_pointer_check!(host);

    catch_panic!(
        let name_str = unsafe { CStr::from_ptr(name) }
            .to_str()
            .map_err(HamsError::from)?;
        let host_str = unsafe { CStr::from_ptr(host) }
            .to_str()
            .map_err(HamsError::from)?;

        let probe = DnsProbe::new(name_str, host_str)?;
        Ok(Box::into_raw(Box::new(probe)))
    )
}

/// Free a [`DnsProbe`] previously returned by [`probe_dns_new`].
///
/// # Safety
/// `ptr` must be null or a valid pointer allocated by [`probe_dns_new`] and not yet freed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn probe_dns_free(ptr: *mut DnsProbe) -> i32 {
    ffi_helpers::null_pointer_check!(ptr);
    catch_panic!(
        let probe = unsafe { Box::from_raw(ptr) };
        info!("Releasing DnsProbe: {}", probe.name());
        drop(probe);
        Ok(1)
    )
}

/// Box a cloned [`DnsProbe`] handle into an opaque [`BoxedHealthProbe`] pointer.
///
/// # Safety
/// `ptr` must be a valid pointer allocated by [`probe_dns_new`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn probe_dns_boxed(ptr: *mut DnsProbe) -> *mut BoxedHealthProbe {
    ffi_helpers::null_pointer_check!(ptr);
    catch_panic!(
        let probe = unsafe { (*ptr).clone() };
        Ok(BoxedHealthProbe::new(probe).into_raw())
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn test_dns_probe_localhost() {
        let probe = DnsProbe::new("dns_local", "localhost").unwrap();
        assert_eq!(probe.name(), "dns_local");
        assert!(probe.check(SystemTime::now()).await.unwrap());
    }

    #[tokio::test]
    async fn test_dns_probe_invalid_host_returns_error() {
        let probe = DnsProbe::new("dns_bad", "nonexistent.invalid").unwrap();
        let err = probe
            .check(SystemTime::now())
            .await
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("DNS probe 'dns_bad'"),
            "unexpected dns error: {err}"
        );
    }
}
