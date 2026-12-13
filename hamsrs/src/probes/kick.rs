use std::{sync::Arc, time::Duration};

use log::{error, info};

use super::{BoxedProbe, Probe};

use crate::{ffi, hamserror::HamsError};

#[derive(Debug)]
pub struct ProbeKickInner {
    pub c: *mut ffi::KickProbe,
}

unsafe impl Send for ProbeKickInner {}
unsafe impl Sync for ProbeKickInner {}

impl Drop for ProbeKickInner {
    fn drop(&mut self) {
        // SAFETY: `self.c` is a valid pointer managed by us.
        let retval = unsafe { ffi::probe_kick_free(self.c) };

        if retval == 0 {
            error!("Failed to free Probe object");
        }

        info!("Kick Probe freed")
    }
}

impl ProbeKickInner {
    pub fn new<S>(name: S, margin: Duration) -> Result<ProbeKickInner, HamsError>
    where
        S: Into<String> + std::fmt::Display,
    {
        info!("New KickHealthProbe: {name}");
        let c_name = std::ffi::CString::new(name.into())?;
        let margin_ms: u64 = margin.as_millis().try_into()?;
        // SAFETY: `c_name` is valid.
        let c = unsafe { ffi::probe_kick_new(c_name.as_ptr(), margin_ms) };

        if c.is_null() {
            return Err(crate::hamserror::last_ffi_error(
                "Failed to create Probe object",
            ));
        }
        Ok(ProbeKickInner { c })
    }

    pub fn kick(&self) -> Result<(), HamsError> {
        // SAFETY: `self.c` is valid.
        let retval = unsafe { ffi::probe_kick_kick(self.c) };

        if retval != crate::hamserror::FFIEnum::Success as i32 {
            return Err(crate::hamserror::last_ffi_error("Failed to kick Probe"));
        }
        Ok(())
    }

    fn boxed(&self) -> Result<BoxedProbe, HamsError> {
        // SAFETY: `self.c` is valid.
        let c = unsafe { ffi::probe_kick_boxed(self.c) };
        unsafe { BoxedProbe::from_raw(c) }
    }
}

/// A probe that requires periodic "kicking" to remain healthy.
#[derive(Clone, Debug)]
pub struct ProbeKick {
    inner: Arc<ProbeKickInner>,
}

impl Probe for ProbeKick {
    fn boxed(&self) -> Result<BoxedProbe, HamsError> {
        self.inner.boxed()
    }
}

impl ProbeKick {
    /// Construct a new kick probe
    pub fn new<S>(name: S, margin: Duration) -> Result<ProbeKick, HamsError>
    where
        S: Into<String> + std::fmt::Display,
    {
        Ok(ProbeKick {
            inner: Arc::new(ProbeKickInner::new(name, margin)?),
        })
    }

    /// Update the last kicked time to now, resetting the watchdog timer.
    pub fn kick(&self) -> Result<(), HamsError> {
        self.inner.kick()
    }
}

#[cfg(test)]
mod tests {
    use tokio_util::sync::CancellationToken;

    use crate::hams::config::HamsConfig;

    use super::*;

    #[test]
    fn test_probe_kick() {
        let probe = ProbeKick::new("test_probe_kick", Duration::from_secs(1)).unwrap();
        probe.kick().unwrap();
        drop(probe);
    }

    #[test]
    fn add_kick_probe_to_hams() {
        let hams =
            crate::hams::Hams::new(CancellationToken::new(), &HamsConfig::default()).unwrap();
        let probe_kick = ProbeKick::new("test", Duration::from_secs(1)).unwrap();

        hams.alive_insert(probe_kick.clone()).unwrap();
        hams.alive_remove(&probe_kick).unwrap();
    }

    #[test]
    fn test_probe_kick_expires_in_ms() {
        use std::io::{Read, Write};
        use std::net::TcpStream;

        let config = crate::hams::config::HamsConfig {
            address: "127.0.0.1:0".parse().unwrap(),
            name: "kick_expiry_test".to_string(),
            version: "0.1.0".to_string(),
        };
        let hams = crate::hams::Hams::new(CancellationToken::new(), &config).unwrap();
        let probe_kick = ProbeKick::new("kick_200ms", Duration::from_millis(200)).unwrap();

        hams.alive_insert(probe_kick.clone()).unwrap();
        hams.start().unwrap();
        let port = hams.bound_port().unwrap().unwrap();

        let get_alive_status = || -> String {
            let mut stream = TcpStream::connect(format!("127.0.0.1:{port}")).unwrap();
            stream
                .write_all(
                    b"GET /hams/alive HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
                )
                .unwrap();
            let mut buf = String::new();
            stream.read_to_string(&mut buf).unwrap();
            buf.lines().next().unwrap_or_default().to_string()
        };

        probe_kick.kick().unwrap();
        assert!(
            get_alive_status().contains("200 OK"),
            "Expected 200 OK immediately after kick"
        );

        std::thread::sleep(Duration::from_millis(350));
        assert!(
            get_alive_status().contains("503"),
            "Expected 503 Service Unavailable after 200ms margin elapsed"
        );

        probe_kick.kick().unwrap();
        assert!(
            get_alive_status().contains("200 OK"),
            "Expected 200 OK again after kicking probe"
        );

        hams.stop().unwrap();
    }
}
