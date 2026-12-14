//! Asynchronous HTTP dependency probe backed by a shared connection-pooling `reqwest::Client`.

use async_trait::async_trait;
use ffi_helpers::catch_panic;
use libc::c_char;
use reqwest::{Client, StatusCode};
use std::ffi::CStr;
use std::sync::LazyLock;
use std::time::{Duration, SystemTime};
use tracing::info;
use url::Url;

use crate::error::HamsError;

use super::{AsyncHealthProbe, BoxedHealthProbe};

/// Process-wide connection-pooling HTTP client shared across all [`HttpProbe`] instances.
static SHARED_HTTP_CLIENT: LazyLock<Client> = LazyLock::new(Client::new);

/// Probe that issues an asynchronous HTTP GET request and validates the status code.
#[derive(Debug, Clone)]
pub struct HttpProbe {
    name: String,
    url: Url,
    expected_codes: Vec<StatusCode>,
    timeout: Duration,
    client: Client,
}

impl HttpProbe {
    /// Construct a new [`HttpProbe`] targeting `url` with expected status codes (defaults to `[200]`)
    /// and a default 5-second request timeout.
    pub fn new<S: Into<String>>(
        name: S,
        url: &str,
        expected_codes: Option<Vec<u16>>,
    ) -> Result<Self, HamsError> {
        let name_str = name.into();
        let url = Url::parse(url).map_err(|e| HamsError::Message(format!("Invalid URL: {e}")))?;

        let codes = match expected_codes {
            Some(codes) => codes
                .iter()
                .filter_map(|&c| StatusCode::from_u16(c).ok())
                .collect(),
            None => vec![StatusCode::OK],
        };

        Ok(Self {
            name: name_str,
            url,
            expected_codes: codes,
            timeout: Duration::from_secs(5),
            client: SHARED_HTTP_CLIENT.clone(),
        })
    }

    /// Override the per-request timeout for this probe.
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// Return the probe name.
    pub fn name(&self) -> &str {
        &self.name
    }
}

#[async_trait]
impl AsyncHealthProbe for HttpProbe {
    fn name(&self) -> &str {
        &self.name
    }

    async fn check(&self, _time: SystemTime) -> Result<bool, HamsError> {
        let response = self
            .client
            .get(self.url.clone())
            .timeout(self.timeout)
            .send()
            .await
            .map_err(|e| {
                HamsError::Message(format!("HTTP probe '{}' request failed: {e}", self.name))
            })?;

        let status = response.status();
        if self.expected_codes.contains(&status) {
            Ok(true)
        } else {
            Err(HamsError::Message(format!(
                "HTTP probe '{}' received unexpected status {status}",
                self.name
            )))
        }
    }
}

/// Create a new [`HttpProbe`] over the C-API.
///
/// # Safety
/// `name` and `url` must be non-null NUL-terminated UTF-8 strings. If `codes` is non-null
/// and `codes_len > 0`, `codes` must point to a valid array of `codes_len` `u16` values.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn probe_http_new(
    name: *const c_char,
    url: *const c_char,
    codes: *const u16,
    codes_len: usize,
) -> *mut HttpProbe {
    ffi_helpers::null_pointer_check!(name);
    ffi_helpers::null_pointer_check!(url);

    catch_panic!(
        let name_str = unsafe { CStr::from_ptr(name) }
            .to_str()
            .map_err(HamsError::from)?;
        let url_str = unsafe { CStr::from_ptr(url) }
            .to_str()
            .map_err(HamsError::from)?;

        let expected_codes = if !codes.is_null() && codes_len > 0 {
            Some(unsafe { std::slice::from_raw_parts(codes, codes_len).to_vec() })
        } else {
            None
        };

        let probe = HttpProbe::new(name_str, url_str, expected_codes)?;
        Ok(Box::into_raw(Box::new(probe)))
    )
}

/// Free an [`HttpProbe`] previously returned by [`probe_http_new`].
///
/// # Safety
/// `ptr` must be null or a valid pointer allocated by [`probe_http_new`] and not yet freed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn probe_http_free(ptr: *mut HttpProbe) -> i32 {
    ffi_helpers::null_pointer_check!(ptr);
    let ptr = std::panic::AssertUnwindSafe(ptr);
    catch_panic!(
        let probe = unsafe { Box::from_raw(*ptr) };
        info!("Releasing HttpProbe: {}", probe.name());
        drop(probe);
        Ok(1)
    )
}

/// Box a cloned [`HttpProbe`] handle into an opaque [`BoxedHealthProbe`] pointer.
///
/// # Safety
/// `ptr` must be a valid pointer allocated by [`probe_http_new`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn probe_http_boxed(ptr: *mut HttpProbe) -> *mut BoxedHealthProbe {
    ffi_helpers::null_pointer_check!(ptr);
    let ptr = std::panic::AssertUnwindSafe(ptr);
    catch_panic!(
        let probe = unsafe { (*(*ptr)).clone() };
        Ok(BoxedHealthProbe::new(probe).into_raw())
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    async fn spawn_http_responder(status_line: &'static str, delay: Duration) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let mut buf = [0u8; 512];
                let _ = stream.read(&mut buf).await;
                if !delay.is_zero() {
                    tokio::time::sleep(delay).await;
                }
                let resp = format!(
                    "HTTP/1.1 {status_line}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                );
                let _ = stream.write_all(resp.as_bytes()).await;
                let _ = stream.shutdown().await;
            }
        });
        format!("http://{addr}/health")
    }

    #[tokio::test]
    async fn test_http_probe_status_codes_and_timeout() {
        let ok_url = spawn_http_responder("200 OK", Duration::ZERO).await;
        let probe_ok = HttpProbe::new("http_ok", &ok_url, None).unwrap();
        assert!(probe_ok.check(SystemTime::now()).await.unwrap());

        let err_url = spawn_http_responder("500 Internal Server Error", Duration::ZERO).await;
        let probe_fail = HttpProbe::new("http_500", &err_url, None).unwrap();
        let err_500 = probe_fail
            .check(SystemTime::now())
            .await
            .unwrap_err()
            .to_string();
        assert!(err_500.contains("500"), "unexpected 500 error: {err_500}");

        let custom_url = spawn_http_responder("204 No Content", Duration::ZERO).await;
        let probe_custom = HttpProbe::new("http_204", &custom_url, Some(vec![204])).unwrap();
        assert!(probe_custom.check(SystemTime::now()).await.unwrap());

        let slow_url = spawn_http_responder("200 OK", Duration::from_millis(250)).await;
        let probe_timeout = HttpProbe::new("http_timeout", &slow_url, None)
            .unwrap()
            .with_timeout(Duration::from_millis(40));
        let err_timeout = probe_timeout
            .check(SystemTime::now())
            .await
            .unwrap_err()
            .to_string();
        assert!(
            err_timeout.contains("request failed"),
            "unexpected timeout error: {err_timeout}"
        );
    }
}
