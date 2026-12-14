use axum::{
    Json, Router,
    http::{StatusCode, header},
    response::{IntoResponse, Response},
    routing::get,
};

use crate::{error::HamsError, hams::Hams};

use super::check::HealthCheckResult;

impl IntoResponse for HealthCheckResult {
    fn into_response(self) -> Response {
        let status = if self.valid {
            StatusCode::OK
        } else {
            StatusCode::SERVICE_UNAVAILABLE
        };
        (status, Json(self)).into_response()
    }
}

impl IntoResponse for HamsError {
    fn into_response(self) -> Response {
        let (code, message) = match &self {
            HamsError::Message(msg) => (StatusCode::BAD_REQUEST, msg.clone()),
            HamsError::PoisonError => (
                StatusCode::INTERNAL_SERVER_ERROR,
                "Poison Error".to_string(),
            ),
            HamsError::Unknown => (
                StatusCode::INTERNAL_SERVER_ERROR,
                "Unknown Error".to_string(),
            ),
            HamsError::NotRunning => (StatusCode::INTERNAL_SERVER_ERROR, "Not Running".to_string()),
            HamsError::SendError(_) => {
                (StatusCode::INTERNAL_SERVER_ERROR, "Send Error".to_string())
            }
            HamsError::IoError(_) => (StatusCode::INTERNAL_SERVER_ERROR, "IO Error".to_string()),
            HamsError::AlreadyRunning => (StatusCode::CONFLICT, "Already Running".to_string()),
            HamsError::Cancelled => (
                StatusCode::SERVICE_UNAVAILABLE,
                "Service Cancelled".to_string(),
            ),
            HamsError::CallbackError => (
                StatusCode::INTERNAL_SERVER_ERROR,
                "Callback Error".to_string(),
            ),
            HamsError::JoinError2 => (
                StatusCode::INTERNAL_SERVER_ERROR,
                "Thread Join Error".to_string(),
            ),
            HamsError::JoinError(e) => (
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("Join Error: {e:?}"),
            ),
            HamsError::NoThread => (
                StatusCode::INTERNAL_SERVER_ERROR,
                "No Service Thread".to_string(),
            ),
            HamsError::NulError(e) => {
                (StatusCode::INTERNAL_SERVER_ERROR, format!("Nul Error: {e}"))
            }
            HamsError::ProbeNotGood(probename) => (StatusCode::NOT_ACCEPTABLE, probename.clone()),
            HamsError::PreflightCheck => (
                StatusCode::INTERNAL_SERVER_ERROR,
                "Preflight Check Failed".to_string(),
            ),
            HamsError::ShutdownCheck => (
                StatusCode::INTERNAL_SERVER_ERROR,
                "Shutdown Check Failed".to_string(),
            ),
            HamsError::CStringToString(e) => (
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("CString Conversion Error: {e:?}"),
            ),
            HamsError::TryFromIntError(e) => (
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("Integer Conversion Error: {e}"),
            ),
            HamsError::SystemTimeError(e) => (
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("System Time Error: {e}"),
            ),
            HamsError::FFIError(msg) => (
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("FFI Error: {msg}"),
            ),
            HamsError::Utf8Error(e) => (
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("UTF8 Error: {e}"),
            ),
            HamsError::FFIErrorBufferNotBigEnough => (
                StatusCode::INTERNAL_SERVER_ERROR,
                "FFI Buffer Too Small".to_string(),
            ),
            HamsError::NotError(i) => (
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("Unknown Error Code: {i}"),
            ),
            HamsError::Watcher(e) => (
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("Watcher Error: {e}"),
            ),
            HamsError::Metrics(e) => (
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("Metrics Error: {e}"),
            ),
        };

        (code, Json(message)).into_response()
    }
}

async fn not_found() -> (StatusCode, Json<&'static str>) {
    (StatusCode::NOT_FOUND, Json("Not Found"))
}

/// Build the embedded Axum operational [`Router`] mounted under `/hams`.
pub fn hams_service(hams: Hams) -> Router {
    let hams_routes = Router::new()
        .route("/version", get(handlers::version))
        .route(
            "/shutdown",
            get(handlers::shutdown_handler).post(handlers::shutdown_handler),
        )
        .route("/alive", get(handlers::alive_handler))
        .route("/alive_verbose", get(handlers::alive_verbose_handler))
        .route("/ready", get(handlers::ready_handler))
        .route("/ready_verbose", get(handlers::ready_verbose_handler))
        .route("/startup", get(handlers::startup_handler))
        .route("/startup_verbose", get(handlers::startup_verbose_handler))
        .route("/metrics", get(handlers::metrics))
        .with_state(hams);

    Router::new().nest("/hams", hams_routes).fallback(not_found)
}

mod handlers {
    use super::{Hams, HealthCheckResult, IntoResponse, Json, Response, header};
    use crate::{error::HamsError, probe::HealthProbeResult};
    use axum::extract::State;
    use serde::Serialize;
    use std::time::SystemTime;
    use tracing::info;

    /// Reply structure for Version response
    #[derive(Serialize)]
    pub(super) struct VersionReply {
        name: String,
        version: String,
        hams_name: String,
        hams_version: String,
    }

    /// Handler for version endpoint
    pub async fn version(State(hams): State<Hams>) -> Json<VersionReply> {
        Json(VersionReply {
            name: hams.name,
            version: hams.version,
            hams_version: hams.hams_version,
            hams_name: hams.hams_name,
        })
    }

    /// Handler for shutdown endpoint (transitions HaMS into Draining and fires shutdown callback once)
    pub async fn shutdown_handler(
        State(hams): State<Hams>,
    ) -> Result<Json<VersionReply>, HamsError> {
        hams.trigger_drain()?;
        Ok(version(State(hams)).await)
    }

    /// Handler for ready endpoint (forces 503 when draining)
    pub async fn ready_handler(State(hams): State<Hams>) -> HealthCheckResult {
        let mut health_check = hams.ready.check(SystemTime::now()).await;
        if hams.is_draining() {
            health_check.valid = false;
        }
        health_check
    }

    /// Handler for ready_verbose endpoint (forces 503 and appends draining detail when draining)
    pub async fn ready_verbose_handler(State(hams): State<Hams>) -> HealthCheckResult {
        let mut health_check = hams.ready.check_verbose(SystemTime::now()).await;
        if hams.is_draining() {
            health_check.valid = false;
            health_check
                .details
                .get_or_insert_with(Vec::new)
                .push(HealthProbeResult {
                    name: "draining".to_string(),
                    valid: false,
                    duration_ms: 0.0,
                    error: Some("service is draining".to_string()),
                    cached: None,
                });
        }
        health_check
    }

    /// Handler for alive endpoint
    pub async fn alive_handler(State(hams): State<Hams>) -> HealthCheckResult {
        hams.alive.check(SystemTime::now()).await
    }

    /// Handler for verbose alive endpoint
    pub async fn alive_verbose_handler(State(hams): State<Hams>) -> HealthCheckResult {
        hams.alive.check_verbose(SystemTime::now()).await
    }

    /// Handler for startup endpoint
    pub async fn startup_handler(State(hams): State<Hams>) -> HealthCheckResult {
        hams.startup.check(SystemTime::now()).await
    }

    /// Handler for verbose startup endpoint
    pub async fn startup_verbose_handler(State(hams): State<Hams>) -> HealthCheckResult {
        hams.startup.check_verbose(SystemTime::now()).await
    }

    /// Handler for metrics endpoint
    pub async fn metrics(State(hams): State<Hams>) -> Result<Response, HamsError> {
        let host_metrics = {
            let guard = hams
                .prometheus_cb
                .lock()
                .map_err(|_e| HamsError::PoisonError)?;

            match *guard {
                Some(ref cb) => {
                    info!("Metrics are here");
                    let text = (cb.0)();
                    if text.is_empty() { None } else { Some(text) }
                }
                None => {
                    info!("Metrics are NOT here");
                    None
                }
            }
        };

        let body = hams.merge_metrics(host_metrics.as_deref())?;
        Ok(([(header::CONTENT_TYPE, prometheus::TEXT_FORMAT)], body).into_response())
    }

    #[cfg(test)]
    mod tests {
        use std::sync::Arc;

        use axum::{
            Router,
            body::Body,
            http::{Method, Request, StatusCode, header},
        };
        use http_body_util::BodyExt;
        use serde_json::Value;
        use tower::ServiceExt;

        use crate::{
            hams::{config::HamsConfig, webservice::hams_service},
            probe::manual::Manual,
        };

        use super::*;

        async fn send_request(
            app: Router,
            method: Method,
            uri: &str,
        ) -> (StatusCode, Option<String>, Vec<u8>) {
            let resp = app
                .oneshot(
                    Request::builder()
                        .method(method)
                        .uri(uri)
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            let status = resp.status();
            let content_type = resp
                .headers()
                .get(header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok())
                .map(ToOwned::to_owned);
            let bytes = resp.into_body().collect().await.unwrap().to_bytes();
            (status, content_type, bytes.to_vec())
        }

        /// Test metrics returns valid built-in Prometheus output even with no host callback registered
        #[tokio::test]
        #[cfg_attr(miri, ignore)]
        async fn test_metrics() {
            let hams = Hams::new(HamsConfig::default());
            let app = hams_service(hams);

            let (status, content_type, body) =
                send_request(app, Method::GET, "/hams/metrics").await;

            assert_eq!(status, StatusCode::OK);
            assert_eq!(content_type.as_deref(), Some("text/plain; version=0.0.4"));
            let text = std::str::from_utf8(&body).unwrap();
            assert!(text.contains("hams_draining 0"));
            assert!(!text.contains("No metrics registered"));
        }

        #[tokio::test]
        #[cfg_attr(miri, ignore)]
        async fn test_version() {
            let hams = Hams::new(HamsConfig {
                name: "axum-app".to_string(),
                version: "1.2.3".to_string(),
                ..HamsConfig::default()
            });
            let app = hams_service(hams);

            let (status, content_type, body) =
                send_request(app, Method::GET, "/hams/version").await;

            assert_eq!(status, StatusCode::OK);
            assert_eq!(content_type.as_deref(), Some("application/json"));
            let json: Value = serde_json::from_slice(&body).unwrap();
            assert_eq!(json["name"], "axum-app");
            assert_eq!(json["version"], "1.2.3");
            assert_eq!(json["hams_name"], "hams");
        }

        #[tokio::test]
        #[cfg_attr(miri, ignore)]
        async fn test_shutdown_post_and_get() {
            let hams_post = Hams::new(HamsConfig::default());
            let (status_post, _, _) = send_request(
                hams_service(hams_post.clone()),
                Method::POST,
                "/hams/shutdown",
            )
            .await;
            assert_eq!(status_post, StatusCode::OK);
            assert!(hams_post.is_draining());

            let hams_get = Hams::new(HamsConfig::default());
            let (status_get, _, _) = send_request(
                hams_service(hams_get.clone()),
                Method::GET,
                "/hams/shutdown",
            )
            .await;
            assert_eq!(status_get, StatusCode::OK);
            assert!(hams_get.is_draining());
        }

        #[tokio::test]
        #[cfg_attr(miri, ignore)]
        async fn test_alive_and_alive_verbose() {
            let mut hams = Hams::new(HamsConfig::default());
            let probe = Manual::new("alive_manual", true);
            assert!(hams.alive_insert(Arc::new(probe.clone())));

            let (status, _, body) =
                send_request(hams_service(hams.clone()), Method::GET, "/hams/alive").await;
            assert_eq!(status, StatusCode::OK);
            let json: Value = serde_json::from_slice(&body).unwrap();
            assert_eq!(json["name"], "alive");
            assert_eq!(json["valid"], true);
            assert!(json.get("details").is_none());

            probe.disable();
            let (status, _, body) =
                send_request(hams_service(hams), Method::GET, "/hams/alive_verbose").await;
            assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
            let json: Value = serde_json::from_slice(&body).unwrap();
            assert_eq!(json["name"], "alive");
            assert_eq!(json["valid"], false);
            assert_eq!(json["details"][0]["name"], "alive_manual");
            assert_eq!(json["details"][0]["valid"], false);
        }

        #[tokio::test]
        #[cfg_attr(miri, ignore)]
        async fn test_ready_and_ready_verbose_draining() {
            let mut hams = Hams::new(HamsConfig::default());
            let probe = Manual::new("ready_manual", true);
            assert!(hams.ready_insert(Arc::new(probe.clone())));

            let (status, _, _) =
                send_request(hams_service(hams.clone()), Method::GET, "/hams/ready").await;
            assert_eq!(status, StatusCode::OK);

            hams.trigger_drain().unwrap();
            let (status_drain, _, _) =
                send_request(hams_service(hams.clone()), Method::GET, "/hams/ready").await;
            assert_eq!(status_drain, StatusCode::SERVICE_UNAVAILABLE);

            let (status_verbose, _, body) =
                send_request(hams_service(hams), Method::GET, "/hams/ready_verbose").await;
            assert_eq!(status_verbose, StatusCode::SERVICE_UNAVAILABLE);
            let json: Value = serde_json::from_slice(&body).unwrap();
            let details = json["details"].as_array().unwrap();
            assert!(
                details
                    .iter()
                    .any(|d| d["name"] == "draining" && d["valid"] == false)
            );
        }

        #[tokio::test]
        #[cfg_attr(miri, ignore)]
        async fn test_startup_and_startup_verbose() {
            let mut hams = Hams::new(HamsConfig::default());
            let probe = Manual::new("startup_manual", true);
            assert!(hams.startup_insert(Arc::new(probe.clone())));

            let (status, _, _) =
                send_request(hams_service(hams.clone()), Method::GET, "/hams/startup").await;
            assert_eq!(status, StatusCode::OK);

            probe.disable();
            let (status_v, _, body) =
                send_request(hams_service(hams), Method::GET, "/hams/startup_verbose").await;
            assert_eq!(status_v, StatusCode::SERVICE_UNAVAILABLE);
            let json: Value = serde_json::from_slice(&body).unwrap();
            assert_eq!(json["details"][0]["name"], "startup_manual");
        }

        #[tokio::test]
        #[cfg_attr(miri, ignore)]
        async fn test_not_found_and_method_not_allowed() {
            let hams = Hams::new(HamsConfig::default());

            let (status_nf_root, _, _) =
                send_request(hams_service(hams.clone()), Method::GET, "/unknown").await;
            assert_eq!(status_nf_root, StatusCode::NOT_FOUND);

            let (status_nf_nested, _, _) =
                send_request(hams_service(hams.clone()), Method::GET, "/hams/unknown").await;
            assert_eq!(status_nf_nested, StatusCode::NOT_FOUND);

            let (status_mna, _, _) =
                send_request(hams_service(hams), Method::DELETE, "/hams/version").await;
            assert_eq!(status_mna, StatusCode::METHOD_NOT_ALLOWED);
        }
    }
}
