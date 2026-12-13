use hams::hams::Hams;
use hams::hams::config::HamsConfig;
use std::time::Duration;
use tokio::time::sleep;

#[tokio::test]
async fn test_http_alive_endpoint() {
    // Setup: Start HaMS on a random port (let OS decide, but hams config strictly types address)
    // For simplicity in this test environment, we'll try a likely free port, e.g., 8081.
    // Ideally, we'd bind to port 0 and get the assigned port back, but Hams structure takes config first.
    let port = 8081;
    let address = format!("127.0.0.1:{}", port).parse().unwrap();
    let config = HamsConfig {
        name: "test_service".to_string(),
        version: "0.1.0".to_string(),
        address,
        logging: true,
    };

    let mut hams = Hams::new(config);
    hams.start().expect("Failed to start HaMS");

    // Give it a moment to bind
    sleep(Duration::from_millis(100)).await;

    let client = reqwest::Client::new();
    let url = format!("http://127.0.0.1:{}/hams/alive", port);

    // Test: Valid Request
    let resp = client
        .get(&url)
        .send()
        .await
        .expect("Failed to send request");
    assert_eq!(resp.status(), reqwest::StatusCode::OK);

    let body: serde_json::Value = resp.json().await.expect("Failed to parse JSON");
    assert_eq!(body["name"], "alive");
    assert_eq!(body["valid"], true);

    // Teardown
    hams.stop().expect("Failed to stop HaMS");
}

#[tokio::test]
async fn test_http_ready_endpoint() {
    let port = 8082;
    let address = format!("127.0.0.1:{}", port).parse().unwrap();
    let config = HamsConfig {
        name: "test_service_ready".to_string(),
        version: "0.1.0".to_string(),
        address,
        logging: true,
    };

    let mut hams = Hams::new(config);
    hams.start().expect("Failed to start HaMS");
    sleep(Duration::from_millis(100)).await;

    let client = reqwest::Client::new();
    let url = format!("http://127.0.0.1:{}/hams/ready", port);

    let resp = client
        .get(&url)
        .send()
        .await
        .expect("Failed to send request");
    assert_eq!(resp.status(), reqwest::StatusCode::OK);

    let body: serde_json::Value = resp.json().await.expect("Failed to parse JSON");
    assert_eq!(body["name"], "ready");
    assert_eq!(body["valid"], true);

    hams.stop().expect("Failed to stop HaMS");
}

#[tokio::test]
async fn test_http_version_endpoint() {
    let port = 8083;
    let address = format!("127.0.0.1:{}", port).parse().unwrap();
    let config = HamsConfig {
        name: "version_test".to_string(),
        version: "1.2.3".to_string(),
        address,
        logging: true,
    };

    let mut hams = Hams::new(config);
    hams.start().expect("Failed to start HaMS");
    sleep(Duration::from_millis(100)).await;

    let client = reqwest::Client::new();
    let url = format!("http://127.0.0.1:{}/hams/version", port);

    let resp = client
        .get(&url)
        .send()
        .await
        .expect("Failed to send request");
    assert_eq!(resp.status(), reqwest::StatusCode::OK);

    let body: serde_json::Value = resp.json().await.expect("Failed to parse JSON");
    assert_eq!(body["name"], "version_test");
    assert_eq!(body["version"], "1.2.3");
    // hams_name and hams_version are dynamic from build env, just check existence
    assert!(body["hams_name"].is_string());
    assert!(body["hams_version"].is_string());

    hams.stop().expect("Failed to stop HaMS");
}

#[tokio::test]
async fn test_http_metrics_endpoint() {
    let port = 8084;
    let address = format!("127.0.0.1:{}", port).parse().unwrap();
    let config = HamsConfig {
        name: "metrics_test".to_string(),
        version: "1.0.0".to_string(),
        address,
        logging: true,
    };

    let mut hams = Hams::new(config);

    // Mock callback for metrics
    extern "C" fn mock_metrics_cb(_ptr: *const libc::c_void) -> *mut libc::c_char {
        let metrics = "mock_metric 42\n".to_string();
        std::ffi::CString::new(metrics).unwrap().into_raw()
    }

    extern "C" fn mock_metrics_free(ptr: *mut libc::c_char) {
        unsafe {
            if !ptr.is_null() {
                drop(std::ffi::CString::from_raw(ptr));
            }
        }
    }

    hams.register_prometheus(mock_metrics_cb, mock_metrics_free, std::ptr::null())
        .expect("Failed to register_prometheus");

    hams.start().expect("Failed to start HaMS");
    sleep(Duration::from_millis(100)).await;

    let client = reqwest::Client::new();
    let url = format!("http://127.0.0.1:{}/hams/metrics", port);

    let resp = client
        .get(&url)
        .send()
        .await
        .expect("Failed to request metrics");
    assert_eq!(resp.status(), reqwest::StatusCode::OK);

    let body = resp.text().await.expect("Failed to get body");
    // Verify content from our mock
    assert_eq!(body, "mock_metric 42\n");

    hams.stop().expect("Failed to stop HaMS");
}

#[tokio::test]
async fn test_concurrent_requests() {
    let port = 8085;
    let address = format!("127.0.0.1:{}", port).parse().unwrap();
    let config = HamsConfig {
        name: "concurrent_test".to_string(),
        version: "1.0.0".to_string(),
        address,
        logging: true,
    };

    let mut hams = Hams::new(config);
    hams.start().expect("Failed to start HaMS");
    sleep(Duration::from_millis(100)).await;

    let client = reqwest::Client::new();
    let url_alive = format!("http://127.0.0.1:{}/hams/alive", port);
    let url_ready = format!("http://127.0.0.1:{}/hams/ready", port);

    let mut handles = vec![];

    for _ in 0..50 {
        let client = client.clone();
        let url_alive = url_alive.clone();
        let url_ready = url_ready.clone();

        handles.push(tokio::spawn(async move {
            for _ in 0..10 {
                let resp = client.get(&url_alive).send().await.expect("Failed check");
                assert_eq!(resp.status(), reqwest::StatusCode::OK);

                let resp = client.get(&url_ready).send().await.expect("Failed check");
                assert_eq!(resp.status(), reqwest::StatusCode::OK);
            }
        }));
    }

    for handle in handles {
        handle.await.expect("Task failed");
    }

    hams.stop().expect("Failed to stop HaMS");
}

#[tokio::test]
async fn test_synchronous_bind_and_ephemeral_port() {
    let config = HamsConfig {
        name: "ephemeral_test".to_string(),
        version: "0.1.0".to_string(),
        address: "127.0.0.1:0".parse().unwrap(),
        logging: false,
    };

    let mut hams = Hams::new(config);
    assert_eq!(hams.bound_port(), None);
    assert!(!hams.is_draining());

    hams.start()
        .expect("Failed to start HaMS on ephemeral port");
    let port = hams
        .bound_port()
        .expect("bound_port must be populated immediately after start()");
    assert!(port > 0);

    // No sleep: listener must already be bound when start() returns
    let client = reqwest::Client::new();
    let resp = client
        .get(format!("http://127.0.0.1:{port}/hams/alive"))
        .send()
        .await
        .expect("Immediate request after start() should succeed");
    assert_eq!(resp.status(), reqwest::StatusCode::OK);

    hams.stop().expect("Failed to stop HaMS");
    assert_eq!(hams.bound_port(), None);
    assert!(!hams.is_draining());
}

#[tokio::test]
async fn test_synchronous_bind_failure_on_occupied_port() {
    let blocker = std::net::TcpListener::bind("127.0.0.1:0").expect("bind blocker");
    let occupied_addr = blocker.local_addr().expect("blocker local_addr");

    let config = HamsConfig {
        name: "bind_fail_test".to_string(),
        version: "0.1.0".to_string(),
        address: occupied_addr,
        logging: false,
    };

    let mut hams = Hams::new(config);
    let err = hams
        .start()
        .expect_err("start() must fail synchronously when port is already occupied");
    assert!(
        matches!(err, hams::error::HamsError::IoError(_)),
        "expected IoError on bind failure, got: {err:?}"
    );
    assert_eq!(hams.bound_port(), None);
    assert!(matches!(
        hams.stop(),
        Err(hams::error::HamsError::NotRunning)
    ));

    drop(blocker);
}

#[tokio::test]
async fn test_synchronous_startup_task_failure() {
    use hams::hams::config::TaskConfig;
    use hams::probe::{FFIProbe, manual::Manual};
    use std::sync::Arc;

    let config = HamsConfig {
        name: "startup_fail_test".to_string(),
        version: "0.1.0".to_string(),
        address: "127.0.0.1:0".parse().unwrap(),
        logging: false,
    };

    let mut hams = Hams::new(config);
    let failing = Manual::new("always_fail", false);
    hams.startup_task_insert(
        Arc::new(FFIProbe::from(failing)),
        TaskConfig {
            retries: 1,
            sleep_ms: 10,
            timeout_ms: 200,
        },
    );

    let err = hams
        .start()
        .expect_err("start() must fail synchronously when startup task fails");
    assert!(
        err.to_string().contains("always_fail"),
        "unexpected error: {err}"
    );
    assert_eq!(hams.bound_port(), None);
    assert!(matches!(
        hams.stop(),
        Err(hams::error::HamsError::NotRunning)
    ));
}

#[tokio::test]
async fn test_graceful_drain_via_http_shutdown_endpoint() {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    let config = HamsConfig {
        name: "drain_http_test".to_string(),
        version: "0.1.0".to_string(),
        address: "127.0.0.1:0".parse().unwrap(),
        logging: false,
    };

    let mut hams = Hams::new(config);
    let cb_calls = Arc::new(AtomicUsize::new(0));
    let cb_calls_clone = cb_calls.clone();
    hams.register_shutdown_closure(move || {
        cb_calls_clone.fetch_add(1, Ordering::SeqCst);
    })
    .expect("register shutdown closure");

    hams.start().expect("start HaMS");
    let port = hams.bound_port().expect("bound port");
    let client = reqwest::Client::new();

    // Steady state: ready=200, alive=200, draining=false
    assert!(!hams.is_draining());
    let ready_before = client
        .get(format!("http://127.0.0.1:{port}/hams/ready"))
        .send()
        .await
        .expect("GET /hams/ready");
    assert_eq!(ready_before.status(), reqwest::StatusCode::OK);

    // Kubernetes preStop (GET /hams/shutdown) enters draining and triggers callback once
    let shutdown1 = client
        .get(format!("http://127.0.0.1:{port}/hams/shutdown"))
        .send()
        .await
        .expect("GET /hams/shutdown #1");
    assert_eq!(shutdown1.status(), reqwest::StatusCode::OK);
    assert!(hams.is_draining());
    assert_eq!(cb_calls.load(Ordering::SeqCst), 1);

    // Duplicate shutdown call is idempotent and does not re-fire callback
    let shutdown2 = client
        .post(format!("http://127.0.0.1:{port}/hams/shutdown"))
        .send()
        .await
        .expect("POST /hams/shutdown #2");
    assert_eq!(shutdown2.status(), reqwest::StatusCode::OK);
    assert_eq!(cb_calls.load(Ordering::SeqCst), 1);

    // While draining: /hams/ready and /hams/ready_verbose -> 503, /hams/alive -> 200, /hams/metrics -> 200
    let ready_draining = client
        .get(format!("http://127.0.0.1:{port}/hams/ready"))
        .send()
        .await
        .expect("GET /hams/ready during drain");
    assert_eq!(
        ready_draining.status(),
        reqwest::StatusCode::SERVICE_UNAVAILABLE
    );
    let ready_json: serde_json::Value = ready_draining.json().await.expect("parse ready JSON");
    assert_eq!(ready_json["valid"], false);

    let ready_verbose = client
        .get(format!("http://127.0.0.1:{port}/hams/ready_verbose"))
        .send()
        .await
        .expect("GET /hams/ready_verbose during drain");
    assert_eq!(
        ready_verbose.status(),
        reqwest::StatusCode::SERVICE_UNAVAILABLE
    );
    let verbose_json: serde_json::Value = ready_verbose.json().await.expect("parse verbose JSON");
    assert_eq!(verbose_json["valid"], false);
    let details = verbose_json["details"].as_array().expect("details array");
    assert!(
        details
            .iter()
            .any(|d| d["name"] == "draining" && d["valid"] == false),
        "expected draining detail in {verbose_json}"
    );

    let alive_draining = client
        .get(format!("http://127.0.0.1:{port}/hams/alive"))
        .send()
        .await
        .expect("GET /hams/alive during drain");
    assert_eq!(alive_draining.status(), reqwest::StatusCode::OK);

    let metrics_draining = client
        .get(format!("http://127.0.0.1:{port}/hams/metrics"))
        .send()
        .await
        .expect("GET /hams/metrics during drain");
    assert_eq!(metrics_draining.status(), reqwest::StatusCode::OK);

    // Host stop() must succeed cleanly from Draining without re-firing shutdown callback
    hams.stop().expect("stop() from Draining must succeed");
    assert_eq!(cb_calls.load(Ordering::SeqCst), 1);
    assert!(!hams.is_draining());
    assert_eq!(hams.bound_port(), None);
}

#[tokio::test]
async fn test_programmatic_drain_and_double_start() {
    let config = HamsConfig {
        name: "prog_drain_test".to_string(),
        version: "0.1.0".to_string(),
        address: "127.0.0.1:0".parse().unwrap(),
        logging: false,
    };

    let mut hams = Hams::new(config);
    assert!(matches!(
        hams.drain(),
        Err(hams::error::HamsError::NotRunning)
    ));

    hams.start().expect("first start");
    assert!(matches!(
        hams.start(),
        Err(hams::error::HamsError::AlreadyRunning)
    ));

    let port = hams.bound_port().expect("bound port");
    hams.drain().expect("drain while running");
    assert!(hams.is_draining());

    let client = reqwest::Client::new();
    let ready = client
        .get(format!("http://127.0.0.1:{port}/hams/ready"))
        .send()
        .await
        .expect("GET /hams/ready");
    assert_eq!(ready.status(), reqwest::StatusCode::SERVICE_UNAVAILABLE);

    let alive = client
        .get(format!("http://127.0.0.1:{port}/hams/alive"))
        .send()
        .await
        .expect("GET /hams/alive");
    assert_eq!(alive.status(), reqwest::StatusCode::OK);

    hams.stop().expect("stop after programmatic drain");
}

#[test]
fn test_ffi_bound_port_drain_and_bind_error() {
    use std::ffi::CString;

    let name = CString::new("ffi_drain_test").unwrap();
    let version = CString::new("0.1.0").unwrap();
    let addr = CString::new("127.0.0.1:0").unwrap();

    unsafe {
        let h = hams::hams_new(name.as_ptr(), version.as_ptr(), addr.as_ptr(), false);
        assert!(!h.is_null());

        assert_eq!(hams::hams_bound_port(h), 0);
        assert_eq!(hams::hams_is_draining(h), 0);
        assert_eq!(hams::hams_drain(h), hams::error::FFIEnum::NotRunning as i32);

        assert_eq!(hams::hams_start(h), hams::error::FFIEnum::Success as i32);
        let port = hams::hams_bound_port(h);
        assert!(port > 0 && port <= 65535);
        assert_eq!(
            hams::hams_start(h),
            hams::error::FFIEnum::AlreadyRunning as i32
        );

        assert_eq!(hams::hams_drain(h), hams::error::FFIEnum::Success as i32);
        assert_eq!(hams::hams_is_draining(h), 1);
        assert_eq!(hams::hams_stop(h), hams::error::FFIEnum::Success as i32);
        assert_eq!(hams::hams_bound_port(h), 0);
        assert_eq!(hams::hams_is_draining(h), 0);
        assert_eq!(hams::hams_free(h), hams::error::FFIEnum::Success as i32);

        // Null pointer guards
        assert!(hams::hams_bound_port(std::ptr::null_mut()) < 0);
        assert!(hams::hams_is_draining(std::ptr::null_mut()) < 0);
        assert_eq!(
            hams::hams_drain(std::ptr::null_mut()),
            hams::error::FFIEnum::NullError as i32
        );

        // Bind conflict populates last_error
        let blocker = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let occupied = CString::new(blocker.local_addr().unwrap().to_string()).unwrap();
        let h2 = hams::hams_new(name.as_ptr(), version.as_ptr(), occupied.as_ptr(), false);
        assert!(!h2.is_null());
        assert_ne!(hams::hams_start(h2), hams::error::FFIEnum::Success as i32);
        assert!(hams::hams_last_error_length() > 0);
        hams::hams_clear_last_error();
        assert_eq!(hams::hams_free(h2), hams::error::FFIEnum::Success as i32);
    }
}
