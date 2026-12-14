//! Asynchronous TCP socket connectivity probe.

use async_trait::async_trait;
use ffi_helpers::catch_panic;
use libc::c_char;
use std::ffi::CStr;
use std::net::SocketAddr;
use std::time::{Duration, SystemTime};
use tracing::info;

use crate::error::HamsError;

use super::{AsyncHealthProbe, BoxedHealthProbe};

/// Validate `host:port` or socket-address syntax without performing blocking DNS I/O.
fn is_valid_host_port(addr: &str) -> bool {
    if let Ok(sock) = addr.parse::<SocketAddr>() {
        return sock.port() > 0;
    }
    let Some((host, port_str)) = addr.rsplit_once(':') else {
        return false;
    };
    if host.is_empty() || host.chars().any(char::is_whitespace) || host.contains(':') {
        return false;
    }
    matches!(port_str.parse::<u16>(), Ok(port) if port > 0)
}

/// Probe that verifies async TCP connectivity to a target `host:port` within a timeout.
#[derive(Debug, Clone)]
pub struct TcpProbe {
    name: String,
    addr: String,
    timeout: Duration,
}

impl TcpProbe {
    /// Construct a new [`TcpProbe`] validating the `addr` syntax without blocking on DNS.
    pub fn new<S: Into<String>>(name: S, addr: &str, timeout_ms: u64) -> Result<Self, HamsError> {
        if !is_valid_host_port(addr) {
            return Err(HamsError::Message(format!("Invalid address: {addr}")));
        }

        Ok(Self {
            name: name.into(),
            addr: addr.to_string(),
            timeout: Duration::from_millis(timeout_ms),
        })
    }

    /// Return the probe name.
    pub fn name(&self) -> &str {
        &self.name
    }
}

#[async_trait]
impl AsyncHealthProbe for TcpProbe {
    fn name(&self) -> &str {
        &self.name
    }

    async fn check(&self, _time: SystemTime) -> Result<bool, HamsError> {
        match tokio::time::timeout(self.timeout, tokio::net::TcpStream::connect(&self.addr)).await {
            Ok(Ok(_stream)) => Ok(true),
            Ok(Err(e)) => Err(HamsError::Message(format!(
                "TCP probe '{}' failed connecting to '{}': {e}",
                self.name, self.addr
            ))),
            Err(_) => Err(HamsError::Message(format!(
                "TCP probe '{}' timed out connecting to '{}' after {}ms",
                self.name,
                self.addr,
                self.timeout.as_millis()
            ))),
        }
    }
}

/// Create a new [`TcpProbe`] over the C-API.
///
/// # Safety
/// `name` and `addr` must be non-null NUL-terminated UTF-8 strings.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn probe_tcp_new(
    name: *const c_char,
    addr: *const c_char,
    timeout_ms: u64,
) -> *mut TcpProbe {
    ffi_helpers::null_pointer_check!(name);
    ffi_helpers::null_pointer_check!(addr);

    catch_panic!(
        let name_str = unsafe { CStr::from_ptr(name) }
            .to_str()
            .map_err(HamsError::from)?;
        let addr_str = unsafe { CStr::from_ptr(addr) }
            .to_str()
            .map_err(HamsError::from)?;

        let probe = TcpProbe::new(name_str, addr_str, timeout_ms)?;
        Ok(Box::into_raw(Box::new(probe)))
    )
}

/// Free a [`TcpProbe`] previously returned by [`probe_tcp_new`].
///
/// # Safety
/// `ptr` must be null or a valid pointer allocated by [`probe_tcp_new`] and not yet freed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn probe_tcp_free(ptr: *mut TcpProbe) -> i32 {
    ffi_helpers::null_pointer_check!(ptr);
    catch_panic!(
        let probe = unsafe { Box::from_raw(ptr) };
        info!("Releasing TcpProbe: {}", probe.name());
        drop(probe);
        Ok(1)
    )
}

/// Box a cloned [`TcpProbe`] handle into an opaque [`BoxedHealthProbe`] pointer.
///
/// # Safety
/// `ptr` must be a valid pointer allocated by [`probe_tcp_new`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn probe_tcp_boxed(ptr: *mut TcpProbe) -> *mut BoxedHealthProbe {
    ffi_helpers::null_pointer_check!(ptr);
    catch_panic!(
        let probe = unsafe { (*ptr).clone() };
        Ok(BoxedHealthProbe::new(probe).into_raw())
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::TcpListener;

    #[test]
    fn test_tcp_probe_syntactic_validation() {
        assert!(TcpProbe::new("v4", "127.0.0.1:80", 100).is_ok());
        assert!(TcpProbe::new("v6", "[::1]:8080", 100).is_ok());
        assert!(TcpProbe::new("dns", "db.svc:5432", 100).is_ok());

        assert!(TcpProbe::new("bad1", "invalid_addr", 100).is_err());
        assert!(TcpProbe::new("bad2", ":80", 100).is_err());
        assert!(TcpProbe::new("bad3", "host:0", 100).is_err());
        assert!(TcpProbe::new("bad4", "127.0.0.1:0", 100).is_err());
        assert!(TcpProbe::new("bad5", "host name:80", 100).is_err());
    }

    #[tokio::test]
    async fn test_tcp_probe_async_connect() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let probe = TcpProbe::new("live_tcp", &addr.to_string(), 500).unwrap();
        assert!(probe.check(SystemTime::now()).await.unwrap());

        drop(listener);
        let err = probe
            .check(SystemTime::now())
            .await
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("TCP probe 'live_tcp' failed connecting"),
            "unexpected tcp error: {err}"
        );
    }
}
