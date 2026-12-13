use std::convert::Infallible;

use warp::{
    Filter,
    hyper::StatusCode,
    reject::{Reject, Rejection},
    reply::{Reply, json},
};

use crate::{error::HamsError, hams::Hams};

use super::check::HealthCheck;

impl Reject for HamsError {}

async fn handle_rejection(err: Rejection) -> std::result::Result<impl Reply, Infallible> {
    let (code, json_message) = if err.is_not_found() {
        (StatusCode::NOT_FOUND, json(&"Not Found".to_string()))
    } else if let Some(e) = err.find::<HamsError>() {
        match e {
            HamsError::Message(msg) => (StatusCode::BAD_REQUEST, json(&msg)),
            HamsError::PoisonError => (
                StatusCode::INTERNAL_SERVER_ERROR,
                json(&"Poison Error".to_string()),
            ),
            HamsError::Unknown => (
                StatusCode::INTERNAL_SERVER_ERROR,
                json(&"Unknown Error".to_string()),
            ),
            HamsError::NotRunning => (
                StatusCode::INTERNAL_SERVER_ERROR,
                json(&"Not Running".to_string()),
            ),
            HamsError::SendError(_) => (
                StatusCode::INTERNAL_SERVER_ERROR,
                json(&"Send Error".to_string()),
            ),
            HamsError::IoError(_) => (
                StatusCode::INTERNAL_SERVER_ERROR,
                json(&"IO Error".to_string()),
            ),
            HamsError::AlreadyRunning => {
                (StatusCode::CONFLICT, json(&"Already Running".to_string()))
            }
            HamsError::Cancelled => (
                StatusCode::SERVICE_UNAVAILABLE,
                json(&"Service Cancelled".to_string()),
            ),
            HamsError::CallbackError => (
                StatusCode::INTERNAL_SERVER_ERROR,
                json(&"Callback Error".to_string()),
            ),
            HamsError::JoinError2 => (
                StatusCode::INTERNAL_SERVER_ERROR,
                json(&"Thread Join Error".to_string()),
            ),
            HamsError::JoinError(e) => (
                StatusCode::INTERNAL_SERVER_ERROR,
                json(&format!("Join Error: {e:?}")),
            ),
            HamsError::NoThread => (
                StatusCode::INTERNAL_SERVER_ERROR,
                json(&"No Service Thread".to_string()),
            ),
            HamsError::NulError(e) => (
                StatusCode::INTERNAL_SERVER_ERROR,
                json(&format!("Nul Error: {e}")),
            ),
            HamsError::ProbeNotGood(probename) => (StatusCode::NOT_ACCEPTABLE, json(probename)),
            HamsError::PreflightCheck => (
                StatusCode::INTERNAL_SERVER_ERROR,
                json(&"Preflight Check Failed".to_string()),
            ),
            HamsError::ShutdownCheck => (
                StatusCode::INTERNAL_SERVER_ERROR,
                json(&"Shutdown Check Failed".to_string()),
            ),
            HamsError::CStringToString(e) => (
                StatusCode::INTERNAL_SERVER_ERROR,
                json(&format!("CString Conversion Error: {e:?}")),
            ),
            HamsError::TryFromIntError(e) => (
                StatusCode::INTERNAL_SERVER_ERROR,
                json(&format!("Integer Conversion Error: {e}")),
            ),
            HamsError::SystemTimeError(e) => (
                StatusCode::INTERNAL_SERVER_ERROR,
                json(&format!("System Time Error: {e}")),
            ),
            HamsError::FFIError(msg) => (
                StatusCode::INTERNAL_SERVER_ERROR,
                json(&format!("FFI Error: {msg}")),
            ),
            HamsError::Utf8Error(e) => (
                StatusCode::INTERNAL_SERVER_ERROR,
                json(&format!("UTF8 Error: {e}")),
            ),
            HamsError::FFIErrorBufferNotBigEnough => (
                StatusCode::INTERNAL_SERVER_ERROR,
                json(&"FFI Buffer Too Small".to_string()),
            ),
            HamsError::NotError(i) => (
                StatusCode::INTERNAL_SERVER_ERROR,
                json(&format!("Unknown Error Code: {i}")),
            ),
        }
    } else {
        eprintln!("unhandled error: {err:?}");
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            json(&"Internal Server Error".to_string()),
        )
    };

    Ok(warp::reply::with_status(json_message, code))
}

pub fn hams_service(
    hams: Hams,
) -> impl Filter<Extract = impl warp::Reply, Error = warp::Rejection> + Clone {
    let shutdown = warp::path("shutdown")
        .and(with_hams(hams.clone()))
        .and_then(handlers::shutdown_handler);

    let alive = warp::path("alive")
        .and(with_healthcheck(hams.alive.clone()))
        .and_then(handlers::check_handler);

    let alive_verbose = warp::path("alive_verbose")
        .and(with_healthcheck(hams.alive.clone()))
        .and_then(handlers::check_verbose_handler);

    let ready = warp::path("ready")
        .and(with_hams(hams.clone()))
        .and_then(handlers::ready_handler);

    let ready_verbose = warp::path("ready_verbose")
        .and(with_hams(hams.clone()))
        .and_then(handlers::ready_verbose_handler);

    let startup = warp::path("startup")
        .and(with_healthcheck(hams.startup.clone()))
        .and_then(handlers::check_handler);

    let startup_verbose = warp::path("startup_verbose")
        .and(with_healthcheck(hams.startup.clone()))
        .and_then(handlers::check_verbose_handler);

    let version = warp::path("version")
        .and(warp::get())
        .and(with_hams(hams.clone()))
        .and_then(handlers::version);

    let metrics = warp::path("metrics")
        .and(warp::get())
        .and(with_hams(hams.clone()))
        .and_then(handlers::metrics);

    warp::path("hams").and(
        version
            .or(shutdown)
            .or(alive)
            .or(ready)
            .or(alive_verbose)
            .or(ready_verbose)
            .or(startup)
            .or(startup_verbose)
            .or(metrics)
            .recover(handle_rejection),
    )
}

fn with_healthcheck(
    check: HealthCheck,
) -> impl Filter<Extract = (HealthCheck,), Error = std::convert::Infallible> + Clone {
    warp::any().map(move || check.clone())
}

fn with_hams(
    hams: Hams,
) -> impl Filter<Extract = (Hams,), Error = std::convert::Infallible> + Clone {
    warp::any().map(move || hams.clone())
}

mod handlers {
    use super::Hams;
    use crate::{error::HamsError, hams::check::HealthCheck, probe::HealthProbeResult};
    use log::{error, info};
    use serde::Serialize;
    use std::time::SystemTime;
    use warp::{http::Response, reject::Rejection};

    /// Reply structure for Version response
    #[derive(Serialize)]
    struct VersionReply {
        name: String,
        version: String,
        hams_name: String,
        hams_version: String,
    }

    /// Handler for version endpoint
    pub async fn version(hams: Hams) -> Result<impl warp::Reply, Rejection> {
        let version_reply = VersionReply {
            name: hams.name,
            version: hams.version,
            hams_version: hams.hams_version,
            hams_name: hams.hams_name,
        };
        Ok(warp::reply::json(&version_reply))
    }

    /// Handler for shutdown endpoint (transitions HaMS into Draining and fires shutdown callback once)
    pub async fn shutdown_handler(hams: Hams) -> Result<impl warp::Reply, Rejection> {
        hams.trigger_drain().map_err(warp::reject::custom)?;
        version(hams).await
    }

    /// Handler for ready endpoint (forces 503 when draining)
    pub async fn ready_handler(hams: Hams) -> Result<impl warp::Reply, Rejection> {
        let mut health_check = hams.ready.check(SystemTime::now()).await;
        if hams.is_draining() {
            health_check.valid = false;
        }
        let valid = health_check.valid;
        Ok(warp::reply::with_status(
            health_check,
            if valid {
                warp::http::StatusCode::OK
            } else {
                warp::http::StatusCode::SERVICE_UNAVAILABLE
            },
        ))
    }

    /// Handler for ready_verbose endpoint (forces 503 and appends draining detail when draining)
    pub async fn ready_verbose_handler(hams: Hams) -> Result<impl warp::Reply, Rejection> {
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
        let valid = health_check.valid;
        Ok(warp::reply::with_status(
            health_check,
            if valid {
                warp::http::StatusCode::OK
            } else {
                warp::http::StatusCode::SERVICE_UNAVAILABLE
            },
        ))
    }

    /// Handler for alive/startup endpoints
    pub async fn check_handler(check: HealthCheck) -> Result<impl warp::Reply, Rejection> {
        let health_check = check.check(SystemTime::now()).await;

        let valid = health_check.valid;
        Ok(warp::reply::with_status(
            health_check,
            if valid {
                warp::http::StatusCode::OK
            } else {
                warp::http::StatusCode::SERVICE_UNAVAILABLE
            },
        ))
    }

    /// Handler for verbose alive/startup endpoints
    pub async fn check_verbose_handler(check: HealthCheck) -> Result<impl warp::Reply, Rejection> {
        let health_check = check.check_verbose(SystemTime::now()).await;

        let valid = health_check.valid;

        Ok(warp::reply::with_status(
            health_check,
            if valid {
                warp::http::StatusCode::OK
            } else {
                warp::http::StatusCode::SERVICE_UNAVAILABLE
            },
        ))
    }

    /// Handler for metrics endpoint
    pub async fn metrics(hams: Hams) -> Result<impl warp::Reply, Rejection> {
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

        let metrics = hams.merge_metrics(host_metrics.as_deref());

        Response::builder()
            .header("Content-Type", "text/plain; version=0.0.4")
            .body(metrics)
            .map_err(|e| {
                error!("Error building response: {}", e);
                warp::reject::reject()
            })
    }

    #[cfg(test)]
    mod tests {

        use crate::hams::{config::HamsConfig, webservice::hams_service};

        use super::*;
        use warp::http::StatusCode;

        /// Test metrics returns valid built-in Prometheus output even with no host callback registered
        #[tokio::test]
        #[cfg_attr(miri, ignore)]
        async fn test_metrics() {
            let hams = Hams::new(HamsConfig::default());
            let api = hams_service(hams);

            let reply = warp::test::request()
                .method("GET")
                .path("/hams/metrics")
                .reply(&api)
                .await;

            assert_eq!(reply.status(), StatusCode::OK);
            let body = std::str::from_utf8(reply.body()).unwrap();
            assert!(body.contains("hams_draining 0"));
            assert!(!body.contains("No metrics registered"));
        }

        #[tokio::test]
        #[cfg_attr(miri, ignore)]
        async fn test_version() {
            let hams = Hams::new(HamsConfig::default());
            let api = hams_service(hams);

            let reply = warp::test::request()
                .method("GET")
                .path("/hams/version")
                .reply(&api)
                .await;

            assert_eq!(reply.status(), StatusCode::OK);
        }

        #[tokio::test]
        #[cfg_attr(miri, ignore)]
        async fn test_shutdown() {
            let hams = Hams::new(HamsConfig::default());
            let api = hams_service(hams);

            let reply = warp::test::request()
                .method("POST")
                .path("/hams/shutdown")
                .reply(&api)
                .await;

            assert_eq!(reply.status(), StatusCode::OK);
        }

        #[tokio::test]
        #[cfg_attr(miri, ignore)]
        async fn test_alive() {
            let hams = Hams::new(HamsConfig::default());
            let api = hams_service(hams);

            let reply = warp::test::request()
                .method("GET")
                .path("/hams/alive")
                .reply(&api)
                .await;

            assert_eq!(reply.status(), StatusCode::OK);
        }

        #[tokio::test]
        #[cfg_attr(miri, ignore)]
        async fn test_ready() {
            let hams = Hams::new(HamsConfig::default());
            let api = hams_service(hams);

            let reply = warp::test::request()
                .method("GET")
                .path("/hams/ready")
                .reply(&api)
                .await;

            assert_eq!(reply.status(), StatusCode::OK);
        }

        #[tokio::test]
        #[cfg_attr(miri, ignore)]
        async fn test_startup() {
            let hams = Hams::new(HamsConfig::default());
            let api = hams_service(hams);

            let reply = warp::test::request()
                .method("GET")
                .path("/hams/startup")
                .reply(&api)
                .await;

            assert_eq!(reply.status(), StatusCode::OK);
        }
    }
}
