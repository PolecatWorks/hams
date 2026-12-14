use hams::hams::Hams;
use hams::hams::config::HamsConfig;
use hams::probe::http::HttpProbe;
use hams::probe::{AsyncHealthProbe, manual::Manual};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};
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
    // Verify built-in Prometheus output is merged cleanly with mock host metric
    assert!(body.contains("hams_draining 0\n"), "body: {body}");
    assert!(body.contains("mock_metric 42\n"), "body: {body}");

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

    let config = HamsConfig {
        name: "startup_fail_test".to_string(),
        version: "0.1.0".to_string(),
        address: "127.0.0.1:0".parse().unwrap(),
    };

    let mut hams = Hams::new(config);
    let failing = Manual::new("always_fail", false);
    hams.startup_task_insert(
        Arc::new(failing),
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
    use std::sync::atomic::{AtomicUsize, Ordering};

    let config = HamsConfig {
        name: "drain_http_test".to_string(),
        version: "0.1.0".to_string(),
        address: "127.0.0.1:0".parse().unwrap(),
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
        let h = hams::hams_new(name.as_ptr(), version.as_ptr(), addr.as_ptr());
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
        let h2 = hams::hams_new(name.as_ptr(), version.as_ptr(), occupied.as_ptr());
        assert!(!h2.is_null());
        assert_ne!(hams::hams_start(h2), hams::error::FFIEnum::Success as i32);
        assert!(hams::hams_last_error_length() > 0);
        hams::hams_clear_last_error();
        assert_eq!(hams::hams_free(h2), hams::error::FFIEnum::Success as i32);
    }
}

#[tokio::test]
async fn test_ffi_custom_probe_http_ready_and_cleanup() {
    use hams::probe::custom::{probe_custom_boxed, probe_custom_free, probe_custom_new};
    use std::ffi::CString;
    use std::sync::atomic::{AtomicI32, AtomicUsize, Ordering};

    struct ProbeState {
        status: AtomicI32,
        freed: Arc<AtomicUsize>,
    }

    extern "C" fn custom_check(state: *const libc::c_void) -> i32 {
        let st = unsafe { &*(state as *const ProbeState) };
        st.status.load(Ordering::SeqCst)
    }

    extern "C" fn custom_free(state: *mut libc::c_void) {
        if !state.is_null() {
            let st = unsafe { Box::from_raw(state as *mut ProbeState) };
            st.freed.fetch_add(1, Ordering::SeqCst);
            drop(st);
        }
    }

    let freed_count = Arc::new(AtomicUsize::new(0));
    let state_ptr = Box::into_raw(Box::new(ProbeState {
        status: AtomicI32::new(1),
        freed: freed_count.clone(),
    }));

    let h_name = CString::new("ffi_custom_http").unwrap();
    let h_ver = CString::new("0.1.0").unwrap();
    let h_addr = CString::new("127.0.0.1:0").unwrap();
    let p_name = CString::new("custom_dep").unwrap();

    unsafe {
        let h = hams::hams_new(h_name.as_ptr(), h_ver.as_ptr(), h_addr.as_ptr());
        assert!(!h.is_null());

        let custom = probe_custom_new(
            p_name.as_ptr(),
            Some(custom_check),
            Some(custom_free),
            state_ptr as *mut libc::c_void,
        );
        assert!(!custom.is_null());

        let boxed = probe_custom_boxed(custom);
        assert_eq!(hams::hams_ready_insert(h, boxed), 1);

        // Early free of handle keeps shared Arc alive inside HaMS
        assert_eq!(probe_custom_free(custom), 1);
        assert_eq!(freed_count.load(Ordering::SeqCst), 0);

        assert_eq!(hams::hams_start(h), 1);
        let port = hams::hams_bound_port(h);
        assert!(port > 0);

        let client = reqwest::Client::new();
        let ready_url = format!("http://127.0.0.1:{port}/hams/ready");

        assert_eq!(
            client.get(&ready_url).send().await.unwrap().status(),
            reqwest::StatusCode::OK
        );

        // Unhealthy (0) -> 503
        (&*state_ptr).status.store(0, Ordering::SeqCst);
        assert_eq!(
            client.get(&ready_url).send().await.unwrap().status(),
            reqwest::StatusCode::SERVICE_UNAVAILABLE
        );

        // Negative error code (-5) -> 503 (no crash)
        (&*state_ptr).status.store(-5, Ordering::SeqCst);
        assert_eq!(
            client.get(&ready_url).send().await.unwrap().status(),
            reqwest::StatusCode::SERVICE_UNAVAILABLE
        );

        // Recover (1) -> 200
        (&*state_ptr).status.store(1, Ordering::SeqCst);
        assert_eq!(
            client.get(&ready_url).send().await.unwrap().status(),
            reqwest::StatusCode::OK
        );

        assert_eq!(hams::hams_stop(h), 1);
        assert_eq!(hams::hams_free(h), 1);
    }

    assert_eq!(freed_count.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn test_custom_probe_blocking_callback_does_not_stall_reactor() {
    use hams::probe::custom::{probe_custom_boxed, probe_custom_free, probe_custom_new};
    use std::ffi::CString;

    extern "C" fn slow_blocking_cb(_state: *const libc::c_void) -> i32 {
        std::thread::sleep(Duration::from_millis(120));
        1
    }

    let h_name = CString::new("blocking_iso_test").unwrap();
    let h_ver = CString::new("0.1.0").unwrap();
    let h_addr = CString::new("127.0.0.1:0").unwrap();
    let p_name = CString::new("slow_custom").unwrap();

    let (port, h_addr_num) = unsafe {
        let h = hams::hams_new(h_name.as_ptr(), h_ver.as_ptr(), h_addr.as_ptr());
        let custom = probe_custom_new(
            p_name.as_ptr(),
            Some(slow_blocking_cb),
            None,
            std::ptr::null_mut(),
        );
        assert!(!custom.is_null());
        assert_eq!(hams::hams_ready_insert(h, probe_custom_boxed(custom)), 1);
        assert_eq!(probe_custom_free(custom), 1);
        assert_eq!(hams::hams_start(h), 1);
        (hams::hams_bound_port(h), h as usize)
    };

    let client = reqwest::Client::new();
    let ready_url = format!("http://127.0.0.1:{port}/hams/ready");
    let version_url = format!("http://127.0.0.1:{port}/hams/version");

    let ready_task = tokio::spawn({
        let client = client.clone();
        async move { client.get(&ready_url).send().await.unwrap().status() }
    });

    tokio::time::sleep(Duration::from_millis(15)).await;
    let t0 = Instant::now();
    let ver_resp = client.get(&version_url).send().await.unwrap();
    let ver_elapsed = t0.elapsed();
    assert_eq!(ver_resp.status(), reqwest::StatusCode::OK);
    assert!(
        ver_elapsed < Duration::from_millis(75),
        "/hams/version stalled behind blocking custom probe: {ver_elapsed:?}"
    );
    assert_eq!(ready_task.await.unwrap(), reqwest::StatusCode::OK);

    unsafe {
        let h = h_addr_num as *mut hams::hams::Hams;
        assert_eq!(hams::hams_stop(h), 1);
        assert_eq!(hams::hams_free(h), 1);
    }
}

#[tokio::test]
async fn test_consolidated_async_http_probe_against_live_hams() {
    let config = HamsConfig {
        name: "http_target".to_string(),
        version: "0.1.0".to_string(),
        address: "127.0.0.1:0".parse().unwrap(),
    };
    let mut hams = Hams::new(config);
    hams.start().expect("start target hams");
    let port = hams.bound_port().expect("bound port");

    let probe = HttpProbe::new(
        "version_http",
        &format!("http://127.0.0.1:{port}/hams/version"),
        None,
    )
    .expect("construct HttpProbe");
    assert!(probe.check(SystemTime::now()).await.unwrap());

    hams.stop().expect("stop target hams");
    assert!(probe.check(SystemTime::now()).await.is_err());
}

#[tokio::test]
async fn test_probe_timeout_verbose_error_and_metrics() {
    use async_trait::async_trait;
    use hams::error::HamsError;
    use hams::hams::ProbePolicy;
    use hams::probe::AsyncHealthProbe;

    #[derive(Debug)]
    struct SlowProbe;

    #[async_trait]
    impl AsyncHealthProbe for SlowProbe {
        fn name(&self) -> &str {
            "hung_dep"
        }

        async fn check(&self, _time: std::time::SystemTime) -> Result<bool, HamsError> {
            tokio::time::sleep(Duration::from_millis(250)).await;
            Ok(true)
        }
    }

    let config = HamsConfig {
        name: "timeout_test".to_string(),
        version: "0.1.0".to_string(),
        address: "127.0.0.1:0".parse().unwrap(),
    };
    let mut hams = Hams::new(config);
    assert!(hams.ready_insert_with_policy(Arc::new(SlowProbe), ProbePolicy::from_millis(35, 0)));
    hams.start().expect("start hams");
    let port = hams.bound_port().expect("bound port");

    let client = reqwest::Client::new();
    let verbose = client
        .get(format!("http://127.0.0.1:{port}/hams/ready_verbose"))
        .send()
        .await
        .unwrap();
    assert_eq!(verbose.status(), reqwest::StatusCode::SERVICE_UNAVAILABLE);
    let body: serde_json::Value = verbose.json().await.unwrap();
    assert_eq!(body["valid"], false);
    let detail = &body["details"][0];
    assert_eq!(detail["name"], "hung_dep");
    assert_eq!(detail["valid"], false);
    assert!(detail["duration_ms"].as_f64().unwrap() >= 25.0);
    assert!(
        detail["error"]
            .as_str()
            .unwrap()
            .contains("timed out after 35ms"),
        "detail: {detail}"
    );
    assert!(detail.get("cached").is_none());

    let metrics_body = client
        .get(format!("http://127.0.0.1:{port}/hams/metrics"))
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(
        metrics_body.contains(
            "hams_probe_checks_total{probe=\"hung_dep\",result=\"timeout\",tier=\"ready\"} 1\n"
        ),
        "metrics_body: {metrics_body}"
    );
    assert!(
        metrics_body.contains("hams_probe_status{probe=\"hung_dep\",tier=\"ready\"} 0\n"),
        "metrics_body: {metrics_body}"
    );

    hams.stop().expect("stop hams");
}

#[tokio::test]
async fn test_probe_ttl_cache_single_flight_and_negative_caching() {
    use async_trait::async_trait;
    use hams::error::HamsError;
    use hams::hams::ProbePolicy;
    use hams::probe::AsyncHealthProbe;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    #[derive(Debug)]
    struct SharedProbe {
        calls: AtomicUsize,
        healthy: AtomicBool,
    }

    #[async_trait]
    impl AsyncHealthProbe for SharedProbe {
        fn name(&self) -> &str {
            "shared_dep"
        }

        async fn check(&self, _time: std::time::SystemTime) -> Result<bool, HamsError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            tokio::time::sleep(Duration::from_millis(45)).await;
            if self.healthy.load(Ordering::SeqCst) {
                Ok(true)
            } else {
                Err(HamsError::Message("upstream unavailable".to_string()))
            }
        }
    }

    let probe = Arc::new(SharedProbe {
        calls: AtomicUsize::new(0),
        healthy: AtomicBool::new(true),
    });

    let config = HamsConfig {
        name: "cache_test".to_string(),
        version: "0.1.0".to_string(),
        address: "127.0.0.1:0".parse().unwrap(),
    };
    let mut hams = Hams::new(config);
    assert!(hams.ready_insert_with_policy(probe.clone(), ProbePolicy::from_millis(0, 180)));
    hams.start().expect("start hams");
    let port = hams.bound_port().expect("bound port");

    let client = reqwest::Client::new();
    let url = format!("http://127.0.0.1:{port}/hams/ready_verbose");

    let mut tasks = Vec::new();
    for _ in 0..8 {
        let c = client.clone();
        let u = url.clone();
        tasks.push(tokio::spawn(async move {
            let r = c.get(&u).send().await.unwrap();
            assert_eq!(r.status(), reqwest::StatusCode::OK);
            r.json::<serde_json::Value>().await.unwrap()
        }));
    }

    let mut misses = 0;
    let mut hits = 0;
    for t in tasks {
        let json = t.await.unwrap();
        match json["details"][0]["cached"].as_bool() {
            Some(false) => misses += 1,
            Some(true) => hits += 1,
            other => panic!("expected boolean cached field, got {other:?}: {json}"),
        }
    }
    assert_eq!(probe.calls.load(Ordering::SeqCst), 1);
    assert_eq!(misses, 1);
    assert_eq!(hits, 7);

    // Expire TTL and fail upstream -> negative cache serves error immediately without re-invoking probe
    tokio::time::sleep(Duration::from_millis(210)).await;
    probe.healthy.store(false, Ordering::SeqCst);

    let miss_fail: serde_json::Value = client.get(&url).send().await.unwrap().json().await.unwrap();
    assert_eq!(miss_fail["valid"], false);
    assert_eq!(miss_fail["details"][0]["cached"], false);
    assert_eq!(miss_fail["details"][0]["error"], "upstream unavailable");
    assert_eq!(probe.calls.load(Ordering::SeqCst), 2);

    let hit_fail: serde_json::Value = client.get(&url).send().await.unwrap().json().await.unwrap();
    assert_eq!(hit_fail["valid"], false);
    assert_eq!(hit_fail["details"][0]["cached"], true);
    assert_eq!(hit_fail["details"][0]["error"], "upstream unavailable");
    assert_eq!(probe.calls.load(Ordering::SeqCst), 2);

    let metrics_body = client
        .get(format!("http://127.0.0.1:{port}/hams/metrics"))
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(
        metrics_body
            .contains("hams_probe_cache_hits_total{probe=\"shared_dep\",tier=\"ready\"} 8\n"),
        "metrics_body: {metrics_body}"
    );
    assert!(
        metrics_body.contains(
            "hams_probe_checks_total{probe=\"shared_dep\",result=\"pass\",tier=\"ready\"} 1\n"
        ),
        "metrics_body: {metrics_body}"
    );
    assert!(
        metrics_body.contains(
            "hams_probe_checks_total{probe=\"shared_dep\",result=\"error\",tier=\"ready\"} 1\n"
        ),
        "metrics_body: {metrics_body}"
    );

    hams.stop().expect("stop hams");
}

#[tokio::test]
async fn test_builtin_prometheus_metrics_merge_drain_and_removal_cleanup() {
    let config = HamsConfig {
        name: "metrics_lifecycle".to_string(),
        version: "0.1.0".to_string(),
        address: "127.0.0.1:0".parse().unwrap(),
    };
    let mut hams = Hams::new(config);
    let m_alive = Manual::new("mem_alive", true);
    let m_temp = Manual::new("temp_ready", true);
    assert!(hams.alive_insert(Arc::new(m_alive.clone())));
    assert!(hams.ready_insert(Arc::new(m_temp.clone())));

    // Deliberately omit trailing newline on host metric to verify newline normalization
    hams.register_prometheus_closure(|| "app_custom_gauge 7".to_string())
        .unwrap();

    hams.start().expect("start hams");
    let port = hams.bound_port().expect("bound port");
    let client = reqwest::Client::new();

    // Evaluate both alive and ready so their metrics populate
    assert_eq!(
        client
            .get(format!("http://127.0.0.1:{port}/hams/alive"))
            .send()
            .await
            .unwrap()
            .status(),
        reqwest::StatusCode::OK
    );
    assert_eq!(
        client
            .get(format!("http://127.0.0.1:{port}/hams/ready"))
            .send()
            .await
            .unwrap()
            .status(),
        reqwest::StatusCode::OK
    );

    let metrics_1 = client
        .get(format!("http://127.0.0.1:{port}/hams/metrics"))
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(metrics_1.contains("hams_draining 0\n"), "{metrics_1}");
    assert!(
        metrics_1.contains("hams_probe_status{probe=\"mem_alive\",tier=\"alive\"} 1\n"),
        "{metrics_1}"
    );
    assert!(
        metrics_1.contains("hams_probe_status{probe=\"temp_ready\",tier=\"ready\"} 1\n"),
        "{metrics_1}"
    );
    assert!(
        metrics_1.ends_with("\napp_custom_gauge 7\n"),
        "expected newline-separated merged metric: {metrics_1}"
    );

    // Removing temp_ready drops its Prometheus series immediately; drain flips hams_draining to 1
    assert!(hams.ready_remove_by_name("temp_ready"));
    hams.drain().expect("enter drain");

    let metrics_2 = client
        .get(format!("http://127.0.0.1:{port}/hams/metrics"))
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(metrics_2.contains("hams_draining 1\n"), "{metrics_2}");
    assert!(
        !metrics_2.contains("temp_ready"),
        "removed probe must not emit stale series: {metrics_2}"
    );

    hams.stop().expect("stop hams");
}

#[tokio::test]
async fn test_network_probe_verbose_error_diagnostics() {
    use hams::probe::tcp::TcpProbe;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    // Spin up a failing HTTP responder (500) and obtain an unbound closed port for TCP
    let http_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let http_addr = http_listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((mut s, _)) = http_listener.accept().await {
            let mut buf = [0u8; 256];
            let _ = s.read(&mut buf).await;
            let _ = s
                .write_all(b"HTTP/1.1 500 Internal Server Error\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                .await;
            let _ = s.shutdown().await;
        }
    });

    let closed_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let closed_addr = closed_listener.local_addr().unwrap();
    drop(closed_listener);

    let http_probe =
        HttpProbe::new("http_err", &format!("http://{http_addr}/status"), None).unwrap();
    let tcp_probe = TcpProbe::new("tcp_err", &closed_addr.to_string(), 200).unwrap();

    let config = HamsConfig {
        name: "net_diag_test".to_string(),
        version: "0.1.0".to_string(),
        address: "127.0.0.1:0".parse().unwrap(),
    };
    let mut hams = Hams::new(config);
    assert!(hams.ready_insert(Arc::new(http_probe)));
    assert!(hams.ready_insert(Arc::new(tcp_probe)));
    hams.start().expect("start hams");
    let port = hams.bound_port().expect("bound port");

    let client = reqwest::Client::new();
    let resp = client
        .get(format!("http://127.0.0.1:{port}/hams/ready_verbose"))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), reqwest::StatusCode::SERVICE_UNAVAILABLE);
    let json: serde_json::Value = resp.json().await.unwrap();
    let details = json["details"].as_array().unwrap();
    assert_eq!(details.len(), 2);
    assert_eq!(details[0]["name"], "http_err");
    assert!(
        details[0]["error"].as_str().unwrap().contains("500"),
        "expected HTTP 500 error detail: {}",
        details[0]
    );
    assert_eq!(details[1]["name"], "tcp_err");
    assert!(
        details[1]["error"]
            .as_str()
            .unwrap()
            .contains("failed connecting"),
        "expected TCP error detail: {}",
        details[1]
    );

    hams.stop().expect("stop hams");
}

#[tokio::test]
async fn test_ffi_insert_with_options_timeout_and_cache() {
    use hams::probe::custom::{probe_custom_boxed, probe_custom_free, probe_custom_new};
    use std::ffi::CString;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct State {
        calls: AtomicUsize,
        sleep_ms: std::sync::atomic::AtomicU64,
    }

    extern "C" fn custom_check(ptr: *const libc::c_void) -> i32 {
        let st = unsafe { &*(ptr as *const State) };
        st.calls.fetch_add(1, Ordering::SeqCst);
        let delay = st.sleep_ms.load(Ordering::SeqCst);
        if delay > 0 {
            std::thread::sleep(Duration::from_millis(delay));
        }
        1
    }

    extern "C" fn custom_free(ptr: *mut libc::c_void) {
        unsafe {
            drop(Box::from_raw(ptr as *mut State));
        }
    }

    let cached_state = Box::into_raw(Box::new(State {
        calls: AtomicUsize::new(0),
        sleep_ms: std::sync::atomic::AtomicU64::new(0),
    }));
    let slow_state = Box::into_raw(Box::new(State {
        calls: AtomicUsize::new(0),
        sleep_ms: std::sync::atomic::AtomicU64::new(120),
    }));

    let h_name = CString::new("ffi_opts").unwrap();
    let h_ver = CString::new("0.1.0").unwrap();
    let h_addr = CString::new("127.0.0.1:0").unwrap();
    let p_cached = CString::new("ffi_cached").unwrap();
    let p_timeout = CString::new("ffi_slow").unwrap();

    let (port, h_num) = unsafe {
        let h = hams::hams_new(h_name.as_ptr(), h_ver.as_ptr(), h_addr.as_ptr());
        let cached = probe_custom_new(
            p_cached.as_ptr(),
            Some(custom_check),
            Some(custom_free),
            cached_state as *mut libc::c_void,
        );
        assert_eq!(
            hams::hams_ready_insert_with_options(h, probe_custom_boxed(cached), 0, 250),
            1
        );
        assert_eq!(probe_custom_free(cached), 1);

        let slow = probe_custom_new(
            p_timeout.as_ptr(),
            Some(custom_check),
            Some(custom_free),
            slow_state as *mut libc::c_void,
        );
        assert_eq!(
            hams::hams_alive_insert_with_options(h, probe_custom_boxed(slow), 25, 0),
            1
        );
        assert_eq!(probe_custom_free(slow), 1);

        assert_eq!(hams::hams_start(h), 1);
        (hams::hams_bound_port(h), h as usize)
    };

    let client = reqwest::Client::new();
    let r1: serde_json::Value = client
        .get(format!("http://127.0.0.1:{port}/hams/ready_verbose"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(r1["details"][0]["cached"], false);

    let r2: serde_json::Value = client
        .get(format!("http://127.0.0.1:{port}/hams/ready_verbose"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(r2["details"][0]["cached"], true);

    let alive_resp = client
        .get(format!("http://127.0.0.1:{port}/hams/alive_verbose"))
        .send()
        .await
        .unwrap();
    assert_eq!(
        alive_resp.status(),
        reqwest::StatusCode::SERVICE_UNAVAILABLE
    );
    let alive_json: serde_json::Value = alive_resp.json().await.unwrap();
    assert!(
        alive_json["details"][0]["error"]
            .as_str()
            .unwrap()
            .contains("timed out after 25ms"),
        "alive_json: {alive_json}"
    );

    let metrics = client
        .get(format!("http://127.0.0.1:{port}/hams/metrics"))
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(
        metrics.contains("hams_probe_cache_hits_total{probe=\"ffi_cached\",tier=\"ready\"} 1\n"),
        "metrics: {metrics}"
    );
    assert!(
        metrics.contains(
            "hams_probe_checks_total{probe=\"ffi_slow\",result=\"timeout\",tier=\"alive\"} 1\n"
        ),
        "metrics: {metrics}"
    );

    unsafe {
        let h = h_num as *mut hams::hams::Hams;
        assert_eq!(hams::hams_stop(h), 1);
        assert_eq!(hams::hams_free(h), 1);
    }
}

#[cfg(unix)]
#[tokio::test]
async fn test_secret_watcher_integrated_with_hams_and_metrics() {
    use hams::error::HamsError;
    use hams::watcher::{SecretWatcher, SecretWatcherConfig};
    use std::fs;
    use std::os::unix::fs::symlink;
    use tempfile::tempdir;

    let secrets_dir = tempdir().expect("create temp secrets dir");
    let v1 = secrets_dir.path().join("..2026_12_12_v1");
    fs::create_dir_all(v1.join("persistence/db/connection")).unwrap();
    fs::write(
        v1.join("persistence/db/connection/password"),
        "SUPER_SECRET_OLD",
    )
    .unwrap();
    symlink("..2026_12_12_v1", secrets_dir.path().join("..data")).unwrap();
    symlink("..data/persistence", secrets_dir.path().join("persistence")).unwrap();

    let config = HamsConfig {
        name: "watcher_integration_test".to_string(),
        version: "0.3.0".to_string(),
        address: "127.0.0.1:0".parse().unwrap(),
    };

    let watcher = SecretWatcher::new(SecretWatcherConfig {
        name: "db-secrets".to_string(),
        watch_dir: secrets_dir.path().to_path_buf(),
        debounce: Duration::from_millis(50),
        poll_interval: Duration::from_secs(30),
        max_walk_depth: 8,
        transient_retry_delay: Duration::from_millis(50),
    })
    .expect("SecretWatcher::new should succeed");

    let mut hams = Hams::new(config);
    hams.register_prometheus_closure(|| "custom_app_metric 7\n".to_string())
        .expect("register prometheus closure");
    let handle = hams
        .register_secret_watcher(watcher.clone())
        .expect("register_secret_watcher before start");
    let mut rx = handle.subscribe();

    hams.start().expect("Failed to start HaMS");
    let port = hams.bound_port().expect("HaMS should report bound port");

    // Registering a watcher while HaMS is already running must fail with AlreadyRunning
    assert!(matches!(
        hams.register_secret_watcher(watcher),
        Err(HamsError::AlreadyRunning)
    ));

    // Give the OS notify watch a brief moment to arm before triggering atomic swap
    sleep(Duration::from_millis(80)).await;

    // Simulate kubelet atomic `..data` symlink swap
    let v2 = secrets_dir.path().join("..2026_12_12_v2");
    fs::create_dir_all(v2.join("persistence/db/connection")).unwrap();
    fs::write(
        v2.join("persistence/db/connection/password"),
        "SUPER_SECRET_NEW",
    )
    .unwrap();
    let tmp_link = secrets_dir.path().join("..data_tmp");
    symlink("..2026_12_12_v2", &tmp_link).unwrap();
    fs::rename(&tmp_link, secrets_dir.path().join("..data")).unwrap();

    tokio::time::timeout(Duration::from_secs(2), rx.changed())
        .await
        .expect("HaMS-supervised watcher should detect ..data swap")
        .expect("watch channel open");
    assert_eq!(rx.borrow().generation, 1);

    handle
        .record_reload_result(Ok::<(), std::io::Error>(()))
        .expect("record reload result");

    let client = reqwest::Client::new();
    let resp = client
        .get(format!("http://127.0.0.1:{port}/hams/metrics"))
        .send()
        .await
        .expect("GET /hams/metrics");
    assert_eq!(resp.status(), reqwest::StatusCode::OK);
    let body = resp.text().await.expect("metrics body");

    assert!(body.contains("hams_draining 0"));
    assert!(body.contains("custom_app_metric 7"));
    assert!(body.contains("hams_secret_watcher_generation{watcher=\"db-secrets\"} 1"));
    assert!(body.contains("hams_secret_watcher_changes_total{watcher=\"db-secrets\"} 1"));
    assert!(body.contains(
        "hams_secret_watcher_reloads_total{status=\"success\",watcher=\"db-secrets\"} 1"
    ));
    assert!(body.contains("hams_secret_watcher_last_reload_ok{watcher=\"db-secrets\"} 1"));
    assert!(!body.contains("SUPER_SECRET_OLD"));
    assert!(!body.contains("SUPER_SECRET_NEW"));

    hams.stop().expect("Failed to stop HaMS cleanly");
}

#[tokio::test]
async fn test_secret_watcher_metrics_without_custom_prometheus_callback() {
    use hams::watcher::{SecretWatcher, SecretWatcherConfig};
    use std::fs;
    use tempfile::tempdir;

    let secrets_dir = tempdir().expect("create temp dir");
    fs::write(secrets_dir.path().join("token"), "abc").unwrap();

    let config = HamsConfig {
        name: "watcher_only_metrics".to_string(),
        version: "0.3.0".to_string(),
        address: "127.0.0.1:0".parse().unwrap(),
    };

    let watcher = SecretWatcher::new(SecretWatcherConfig {
        name: "only-watcher".to_string(),
        watch_dir: secrets_dir.path().to_path_buf(),
        debounce: Duration::from_millis(50),
        poll_interval: Duration::from_secs(30),
        max_walk_depth: 8,
        transient_retry_delay: Duration::from_millis(50),
    })
    .unwrap();
    let mut hams = Hams::new(config);
    hams.register_secret_watcher(watcher).unwrap();

    hams.start().expect("start HaMS");
    let port = hams.bound_port().expect("HaMS bound port");

    let body = reqwest::Client::new()
        .get(format!("http://127.0.0.1:{port}/hams/metrics"))
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();

    assert!(body.contains("hams_draining 0"));
    assert!(body.contains("hams_secret_watcher_generation{watcher=\"only-watcher\"} 0"));

    hams.stop().expect("stop HaMS");
}
