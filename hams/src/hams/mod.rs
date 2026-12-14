mod check;
/// Configuration structures and defaults for HaMS and probe policies
pub mod config;
pub(crate) mod metrics;
mod webservice;

use std::{
    net::SocketAddr,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread::{self, JoinHandle},
    time::SystemTime,
};

use crate::{
    error::HamsError, hams::check::HealthCheck, probe::AsyncHealthProbe, tokio_tools::run_in_tokio,
};

pub use config::ProbePolicy;
use config::{HamsConfig, TaskConfig};
use futures_util::future::join_all;
use libc::c_void;
use log::{error, info, warn};
use tokio::signal::unix::signal;

use std::ffi::CStr;
use std::fmt;
use tokio::signal::unix::SignalKind;
use tokio_util::sync::CancellationToken;

/// Shared list of lifecycle probe tasks paired with retry and timeout configuration.
pub type LifecycleTaskList = Arc<Mutex<Vec<(Arc<dyn AsyncHealthProbe>, TaskConfig)>>>;
type WorkerThreadHandle = Arc<Mutex<Option<JoinHandle<Result<(), HamsError>>>>>;

pub(crate) struct CallbackFn(pub Box<dyn Fn() + Send>);

impl fmt::Debug for CallbackFn {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "CallbackFn")
    }
}

pub(crate) struct PrometheusFn(pub Box<dyn Fn() -> String + Send>);

impl fmt::Debug for PrometheusFn {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "PrometheusFn")
    }
}

/// Main struct for the Health and Monitoring System
#[derive(Debug, Clone)]
pub struct Hams {
    /// Name of the application this HaMS is for
    pub(crate) name: String,
    /// Provide the version of the application
    pub version: String,
    /// Provide the version of the release of HaMS
    pub hams_version: String,
    /// Provide the name of the package
    pub hams_name: String,

    /// Provide the address on which to serve the HaMS readyness and liveness
    address: SocketAddr,
    /// Actual bound socket address once the operational listener has started
    bound_address: Arc<Mutex<Option<SocketAddr>>>,

    /// preflights run successfully before the service starts
    pub preflights: HealthCheck,
    /// shutdowns run after the service has been requested to stop
    pub shutdowns: HealthCheck,

    /// Liveness checks
    pub alive: HealthCheck,
    /// Readiness checks
    pub ready: HealthCheck,
    /// Startup checks
    pub startup: HealthCheck,

    /// Configurable startup tasks
    pub startup_tasks: LifecycleTaskList,
    /// Configurable shutdown tasks
    pub shutdown_tasks: LifecycleTaskList,

    /// Token to stop the background operational service
    cancellation_token: CancellationToken,
    /// Whether HaMS is in graceful traffic-drain state (readiness -> 503, liveness remains active)
    draining: Arc<AtomicBool>,
    /// Ensures the registered host shutdown callback fires at most once per start/stop lifecycle
    shutdown_triggered: Arc<AtomicBool>,

    /// Callback to be called on shutdown
    pub(crate) shutdown_cb: Arc<Mutex<Option<CallbackFn>>>,
    /// joinhandle to wait when shutting down service
    thread_jh: WorkerThreadHandle,

    /// Callback to be called on prometheus
    pub(crate) prometheus_cb: Arc<Mutex<Option<PrometheusFn>>>,

    /// Registered secret directory watchers supervised by HaMS
    pub(crate) secret_watchers: Arc<Mutex<Vec<crate::watcher::SecretWatcher>>>,
}

impl Hams {
    /// Returns a HaMS instance with the name given
    ///
    /// # Arguments
    ///
    /// * 'name' - A string slice that holds the name of the HaMS
    pub fn new(config: HamsConfig) -> Hams {
        // Create a new CancellationToken and then cancel it so it cannot be used further until start()
        let ct = CancellationToken::new();
        ct.cancel();
        Hams {
            name: config.name,
            version: config.version,
            hams_version: env!("CARGO_PKG_VERSION").to_string(),
            hams_name: env!("CARGO_PKG_NAME").to_string(),

            thread_jh: Arc::new(Mutex::new(None)),

            cancellation_token: ct,
            draining: Arc::new(AtomicBool::new(false)),
            shutdown_triggered: Arc::new(AtomicBool::new(false)),
            address: config.address,
            bound_address: Arc::new(Mutex::new(None)),

            preflights: HealthCheck::new("preflights"),
            shutdowns: HealthCheck::new("shutdowns"),

            alive: HealthCheck::new("alive"),
            ready: HealthCheck::new("ready"),
            startup: HealthCheck::new("startup"),

            startup_tasks: Arc::new(Mutex::new(Vec::new())),
            shutdown_tasks: Arc::new(Mutex::new(Vec::new())),

            shutdown_cb: Arc::new(Mutex::new(None)),
            prometheus_cb: Arc::new(Mutex::new(None)),
            secret_watchers: Arc::new(Mutex::new(Vec::new())),
        }
    }

    /// Register a C-ABI shutdown callback invoked when HaMS begins draining or stopping.
    pub fn register_shutdown(
        &self,
        cb: unsafe extern "C" fn(*mut c_void),
        user_data: *mut c_void,
    ) -> Result<(), HamsError> {
        info!("Add shutdown to {}", self.name);

        let user_data_addr = user_data as usize;

        let closure = move || {
            unsafe { cb(user_data_addr as *mut c_void) };
        };

        *self.shutdown_cb.lock()? = Some(CallbackFn(Box::new(closure)));
        Ok(())
    }

    /// Register a native Rust closure invoked when HaMS begins draining or stopping.
    pub fn register_shutdown_closure<F>(&self, cb: F) -> Result<(), HamsError>
    where
        F: Fn() + Send + 'static,
    {
        info!("Add shutdown closure to {}", self.name);
        *self.shutdown_cb.lock()? = Some(CallbackFn(Box::new(cb)));
        Ok(())
    }

    /// Deregister any active shutdown callback.
    pub fn deregister_shutdown(&self) -> Result<(), HamsError> {
        info!("Remove shutdown from {}", self.name);

        *self.shutdown_cb.lock()? = None;
        Ok(())
    }

    /// Register C-ABI Prometheus scrape and free callbacks.
    pub fn register_prometheus(
        &mut self,
        my_cb: extern "C" fn(ptr: *const c_void) -> *mut libc::c_char,
        my_cb_free: extern "C" fn(*mut libc::c_char),
        state: *const c_void,
    ) -> Result<(), HamsError> {
        info!("Add prometheus to {}", self.name);

        let state_addr = state as usize;

        let closure = move || -> String {
            unsafe {
                let ptr = my_cb(state_addr as *const c_void);
                if ptr.is_null() {
                    return String::new();
                }
                let c_str = CStr::from_ptr(ptr);
                let result = c_str.to_string_lossy().to_string();
                my_cb_free(ptr);
                result
            }
        };

        *self.prometheus_cb.lock()? = Some(PrometheusFn(Box::new(closure)));
        Ok(())
    }

    /// Register a native Rust closure returning additional Prometheus exposition text.
    pub fn register_prometheus_closure<F>(&self, cb: F) -> Result<(), HamsError>
    where
        F: Fn() -> String + Send + 'static,
    {
        info!("Add prometheus closure to {}", self.name);
        *self.prometheus_cb.lock()? = Some(PrometheusFn(Box::new(cb)));
        Ok(())
    }

    /// Deregister Prometheus
    pub fn deregister_prometheus(&mut self) -> Result<(), HamsError> {
        info!("Remove prometheus from {}", self.name);

        *self.prometheus_cb.lock()? = None;
        Ok(())
    }

    /// Register a [`crate::watcher::SecretWatcher`] to run under HaMS lifecycle supervision and
    /// automatically export `hams_secret_watcher_*` Prometheus metrics on `/hams/metrics`.
    ///
    /// Must be called before [`Hams::start`].
    pub fn register_secret_watcher(
        &mut self,
        watcher: crate::watcher::SecretWatcher,
    ) -> Result<crate::watcher::SecretWatcherHandle, HamsError> {
        if !self.cancellation_token.is_cancelled() {
            return Err(HamsError::AlreadyRunning);
        }
        let handle = watcher.handle();
        self.secret_watchers.lock()?.push(watcher);
        Ok(handle)
    }

    /// Insert a probe task executed with retries/timeouts during startup.
    pub fn startup_task_insert(&mut self, probe: Arc<dyn AsyncHealthProbe>, config: TaskConfig) {
        self.startup_tasks.lock().unwrap().push((probe, config));
    }

    /// Insert a probe task executed with retries/timeouts during shutdown.
    pub fn shutdown_task_insert(&mut self, probe: Arc<dyn AsyncHealthProbe>, config: TaskConfig) {
        self.shutdown_tasks.lock().unwrap().push((probe, config));
    }

    /// Return the actual bound socket address while running or draining, or `None` when stopped.
    pub fn bound_address(&self) -> Option<SocketAddr> {
        self.bound_address.lock().ok().and_then(|guard| *guard)
    }

    /// Return the actual bound TCP port while running or draining, or `None` when stopped.
    pub fn bound_port(&self) -> Option<u16> {
        self.bound_address().map(|addr| addr.port())
    }

    /// Return `true` if HaMS is currently in the graceful traffic-drain state.
    pub fn is_draining(&self) -> bool {
        self.draining.load(Ordering::SeqCst)
    }

    /// Programmatically transition a running HaMS instance into the `Draining` state.
    ///
    /// Readiness endpoints immediately return `503 Service Unavailable`, liveness remains active,
    /// and the registered host shutdown callback is invoked at most once per start/stop lifecycle.
    pub fn drain(&self) -> Result<(), HamsError> {
        if self.thread_jh.lock()?.is_none() {
            return Err(HamsError::NotRunning);
        }
        self.trigger_drain()
    }

    /// Enter `Draining` and invoke the registered host shutdown callback at most once per lifecycle.
    pub(crate) fn trigger_drain(&self) -> Result<(), HamsError> {
        self.draining.store(true, Ordering::SeqCst);
        if self
            .shutdown_triggered
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_ok()
        {
            let cb_lock = self.shutdown_cb.lock()?;
            Hams::call_shutdown_callback(cb_lock.as_ref())?;
        }
        Ok(())
    }

    /// Start HaMS synchronously: runs preflights, startup tasks, and binds the HTTP listener
    /// before returning `Ok(())`. On failure, joins the worker thread and leaves state `Stopped`.
    pub fn start(&mut self) -> Result<(), HamsError> {
        info!("Starting HaMS {}", self.name);

        if self.thread_jh.lock()?.is_some() {
            return Err(HamsError::AlreadyRunning);
        }

        self.draining.store(false, Ordering::SeqCst);
        self.shutdown_triggered.store(false, Ordering::SeqCst);
        *self.bound_address.lock()? = None;
        self.cancellation_token = CancellationToken::new();

        let (startup_tx, startup_rx) = mpsc::sync_channel::<Result<SocketAddr, HamsError>>(1);

        // Create a clone of self to be owned by the background thread
        let mut self_thread = self.clone();
        info!("Original thread: {:?}", thread::current().id());

        // Spawn dedicated background thread hosting HaMS's isolated Tokio runtime
        let thread_hams = thread::spawn(move || {
            info!("HaMS thread: {:?}", thread::current().id());

            run_in_tokio(
                self_thread.start_async(self_thread.cancellation_token.clone(), startup_tx),
            )
        });

        match startup_rx.recv() {
            Ok(Ok(_bound_addr)) => {
                *self.thread_jh.lock()? = Some(thread_hams);
                Ok(())
            }
            Ok(Err(e)) => {
                self.cancellation_token.cancel();
                let _ = thread_hams.join();
                *self.bound_address.lock()? = None;
                self.draining.store(false, Ordering::SeqCst);
                self.shutdown_triggered.store(false, Ordering::SeqCst);
                Err(e)
            }
            Err(_) => {
                self.cancellation_token.cancel();
                let _ = thread_hams.join();
                *self.bound_address.lock()? = None;
                self.draining.store(false, Ordering::SeqCst);
                self.shutdown_triggered.store(false, Ordering::SeqCst);
                Err(HamsError::JoinError2)
            }
        }
    }

    /// Stop HaMS cleanly from either `Running` or `Draining`.
    pub fn stop(&mut self) -> Result<(), HamsError> {
        info!("Stopping hams {}", self.name);

        // Extract join handle atomically; None means already Stopped.
        let thread = self.thread_jh.lock()?.take().ok_or(HamsError::NotRunning)?;

        info!("Got thread to wait on");

        self.draining.store(true, Ordering::SeqCst);
        self.cancellation_token.cancel();
        info!("Sent CT");

        let join_res = thread.join().map_err(|_e| {
            info!("Thread join error");
            HamsError::JoinError2
        });

        *self.bound_address.lock()? = None;
        self.draining.store(false, Ordering::SeqCst);
        self.shutdown_triggered.store(false, Ordering::SeqCst);

        join_res?
    }

    /// Insert probe to alive checks.
    pub fn alive_insert(&mut self, probe: Arc<dyn AsyncHealthProbe>) -> bool {
        self.alive.insert(probe)
    }

    /// Insert probe to alive checks with an explicit resilience policy.
    pub fn alive_insert_with_policy(
        &mut self,
        probe: Arc<dyn AsyncHealthProbe>,
        policy: ProbePolicy,
    ) -> bool {
        self.alive.insert_with_policy(probe, policy)
    }

    /// Remove probe from alive checks.
    pub fn alive_remove(&mut self, probe: &dyn AsyncHealthProbe) -> bool {
        self.alive.remove(probe)
    }

    /// Remove probe from alive checks by name.
    pub fn alive_remove_by_name(&mut self, name: &str) -> bool {
        self.alive.remove_by_name(name)
    }

    /// Insert probe to ready checks.
    pub fn ready_insert(&mut self, probe: Arc<dyn AsyncHealthProbe>) -> bool {
        self.ready.insert(probe)
    }

    /// Insert probe to ready checks with an explicit resilience policy.
    pub fn ready_insert_with_policy(
        &mut self,
        probe: Arc<dyn AsyncHealthProbe>,
        policy: ProbePolicy,
    ) -> bool {
        self.ready.insert_with_policy(probe, policy)
    }

    /// Remove probe from ready checks.
    pub fn ready_remove(&mut self, probe: &dyn AsyncHealthProbe) -> bool {
        self.ready.remove(probe)
    }

    /// Remove probe from ready checks by name.
    pub fn ready_remove_by_name(&mut self, name: &str) -> bool {
        self.ready.remove_by_name(name)
    }

    /// Insert probe to startup checks.
    pub fn startup_insert(&mut self, probe: Arc<dyn AsyncHealthProbe>) -> bool {
        self.startup.insert(probe)
    }

    /// Insert probe to startup checks with an explicit resilience policy.
    pub fn startup_insert_with_policy(
        &mut self,
        probe: Arc<dyn AsyncHealthProbe>,
        policy: ProbePolicy,
    ) -> bool {
        self.startup.insert_with_policy(probe, policy)
    }

    /// Remove probe from startup checks.
    pub fn startup_remove(&mut self, probe: &dyn AsyncHealthProbe) -> bool {
        self.startup.remove(probe)
    }

    /// Remove probe from startup checks by name.
    pub fn startup_remove_by_name(&mut self, name: &str) -> bool {
        self.startup.remove_by_name(name)
    }

    /// Render built-in Prometheus 0.0.4 metrics across `alive`, `ready`, and `startup` tiers,
    /// `hams_draining`, and any registered [`crate::watcher::SecretWatcher`] instances.
    pub fn render_builtin_metrics(&self) -> String {
        let mut snapshots = self.alive.metric_snapshots();
        snapshots.extend(self.ready.metric_snapshots());
        snapshots.extend(self.startup.metric_snapshots());
        let mut out = metrics::format_prometheus_metrics(self.is_draining(), &snapshots);
        if let Ok(watchers) = self.secret_watchers.lock() {
            let watcher_snapshots: Vec<_> = watchers
                .iter()
                .map(|watcher| watcher.handle().metrics())
                .collect();
            out.push_str(&crate::watcher::format_watcher_metrics(&watcher_snapshots));
        }
        out
    }

    pub(crate) fn merge_metrics(&self, host: Option<&str>) -> String {
        let builtin = self.render_builtin_metrics();
        metrics::merge_prometheus_metrics(&builtin, host)
    }

    /// Insert probe to preflight checks.
    pub fn preflight_insert(&mut self, probe: Arc<dyn AsyncHealthProbe>) -> bool {
        self.preflights.insert(probe)
    }

    /// Insert probe to shutdown checks.
    pub fn shutdown_insert(&mut self, probe: Arc<dyn AsyncHealthProbe>) -> bool {
        self.shutdowns.insert(probe)
    }

    async fn run_tasks(
        &self,
        tasks_mutex: &LifecycleTaskList,
        phase: &str,
    ) -> Result<(), HamsError> {
        let futures = {
            let tasks = tasks_mutex.lock().unwrap();

            if tasks.is_empty() {
                return Ok(());
            }

            info!("Running {} {} tasks", tasks.len(), phase);

            let mut futures = Vec::with_capacity(tasks.len());

            for (probe, config) in tasks.iter() {
                let probe = probe.clone();
                let config = *config;
                let phase = phase.to_string();

                futures.push(tokio::spawn(async move {
                    let mut attempts = 0;
                    let timeout_duration = std::time::Duration::from_millis(config.timeout_ms);

                    loop {
                        attempts += 1;

                        let check_future = probe.check(SystemTime::now());
                        let result = tokio::time::timeout(timeout_duration, check_future).await;

                        let success = match result {
                            Ok(Ok(true)) => true,
                            Ok(Ok(false)) => false,
                            Ok(Err(_)) => false,
                            Err(_) => false, // Timeout
                        };

                        if success {
                            info!("Task {}/{} succeeded", phase, probe.name());
                            return Ok(());
                        } else {
                            if attempts >= config.retries {
                                error!(
                                    "Task {}/{} failed after {} attempts",
                                    phase,
                                    probe.name(),
                                    attempts
                                );
                                return Err(HamsError::Message(format!(
                                    "Task {} failed",
                                    probe.name()
                                )));
                            }
                            tokio::time::sleep(std::time::Duration::from_millis(config.sleep_ms))
                                .await;
                        }
                    }
                }));
            }

            futures
        };

        let results = join_all(futures).await;

        for res in results {
            match res {
                Ok(Ok(())) => continue,
                Ok(Err(e)) => return Err(e),
                Err(e) => return Err(HamsError::JoinError(e)),
            }
        }

        info!("All {} tasks completed successfully", phase);
        Ok(())
    }

    async fn start_async(
        &mut self,
        ct: CancellationToken,
        startup_tx: mpsc::SyncSender<Result<SocketAddr, HamsError>>,
    ) -> Result<(), HamsError> {
        info!("Starting ASYNC");

        // Run preflight checks. These must all pass before we bind the listener.
        let preflight_results = self.preflights.check(SystemTime::now()).await;
        if !preflight_results.valid {
            error!("Preflight checks failed: {:?}", preflight_results);
            let _ = startup_tx.send(Err(HamsError::PreflightCheck));
            return Err(HamsError::PreflightCheck);
        }

        if let Err(e) = self.run_tasks(&self.startup_tasks, "Startup").await {
            let msg = e.to_string();
            let _ = startup_tx.send(Err(e));
            return Err(HamsError::Message(msg));
        }

        let (bound_addr, mut hams_webservice) = match webservice(self.clone(), ct.clone()).await {
            Ok(pair) => pair,
            Err(e) => {
                let msg = e.to_string();
                let _ = startup_tx.send(Err(e));
                return Err(HamsError::Message(msg));
            }
        };

        if let Ok(mut guard) = self.bound_address.lock() {
            *guard = Some(bound_addr);
        }

        let mut sig_interrupt = match signal(SignalKind::interrupt()) {
            Ok(s) => s,
            Err(e) => {
                ct.cancel();
                let _ = hams_webservice.await;
                let msg = e.to_string();
                let _ = startup_tx.send(Err(HamsError::IoError(e)));
                return Err(HamsError::Message(msg));
            }
        };
        let mut sig_terminate = match signal(SignalKind::terminate()) {
            Ok(s) => s,
            Err(e) => {
                ct.cancel();
                let _ = hams_webservice.await;
                let msg = e.to_string();
                let _ = startup_tx.send(Err(HamsError::IoError(e)));
                return Err(HamsError::Message(msg));
            }
        };
        let mut sig_quit = match signal(SignalKind::quit()) {
            Ok(s) => s,
            Err(e) => {
                ct.cancel();
                let _ = hams_webservice.await;
                let msg = e.to_string();
                let _ = startup_tx.send(Err(HamsError::IoError(e)));
                return Err(HamsError::Message(msg));
            }
        };
        let mut sig_hup = match signal(SignalKind::hangup()) {
            Ok(s) => s,
            Err(e) => {
                ct.cancel();
                let _ = hams_webservice.await;
                let msg = e.to_string();
                let _ = startup_tx.send(Err(HamsError::IoError(e)));
                return Err(HamsError::Message(msg));
            }
        };
        info!("registered signal handlers: INT, TERM, QUIT, HUP");

        let watcher_handles: Vec<tokio::task::JoinHandle<()>> = {
            let watchers = self.secret_watchers.lock()?.clone();
            watchers
                .into_iter()
                .map(|watcher| {
                    let watcher_ct = ct.clone();
                    tokio::spawn(async move {
                        if let Err(err) = watcher.run(watcher_ct).await {
                            error!("SecretWatcher exited with error: {err}");
                        }
                    })
                })
                .collect()
        };

        // Unblock Hams::start() now that startup gates passed, listener is bound, and signals are armed.
        let _ = startup_tx.send(Ok(bound_addr));

        info!("Waiting on signal handlers");
        let mut webservice_completed = false;
        loop {
            tokio::select! {
                ws = &mut hams_webservice => {
                    info!("Hams webservice completed");
                    webservice_completed = true;
                    ws?;
                    break;
                },
                _ = ct.cancelled() => {
                    info!("Cancellation Token cancelled");
                    break;
                },
                Some(_) = sig_interrupt.recv() => {
                    info!("Received SIGINT -> entering draining state");
                    if let Err(e) = self.trigger_drain() {
                        warn!("Shutdown callback error during SIGINT drain: {e}");
                    }
                },
                Some(_) = sig_terminate.recv() => {
                    info!("Received SIGTERM -> entering draining state");
                    if let Err(e) = self.trigger_drain() {
                        warn!("Shutdown callback error during SIGTERM drain: {e}");
                    }
                },
                Some(_) = sig_quit.recv() => {
                    info!("Received SIGQUIT -> entering draining state");
                    if let Err(e) = self.trigger_drain() {
                        warn!("Shutdown callback error during SIGQUIT drain: {e}");
                    }
                },
                Some(_) = sig_hup.recv() => {
                    info!("Received SIGHUP -> entering draining state");
                    if let Err(e) = self.trigger_drain() {
                        warn!("Shutdown callback error during SIGHUP drain: {e}");
                    }
                },
            }
        }
        info!("Signal handlers completed");
        ct.cancel();

        if !webservice_completed {
            let _ = hams_webservice.await;
        }

        for handle in watcher_handles {
            if let Err(err) = handle.await {
                error!("SecretWatcher task join error during shutdown: {err}");
            }
        }

        // Ensure host shutdown callback has fired at most once even on direct stop().
        self.trigger_drain()?;

        self.run_tasks(&self.shutdown_tasks, "Shutdown").await?;

        // Run final shutdown checks.
        let shutdown_results = self.shutdowns.check(SystemTime::now()).await;
        if !shutdown_results.valid {
            error!("Shutdown checks failed: {:?}", shutdown_results);
            // We don't return error here because we're already shutting down,
            // but we log it.
        }

        info!("start_async is now complete for HaMS {}", self.name);
        Ok(())
    }

    pub(crate) fn call_shutdown_callback(
        shutdown_cb: Option<&CallbackFn>,
    ) -> Result<(), HamsError> {
        match shutdown_cb {
            Some(callback) => {
                info!("Triggering shutdown callback");
                (callback.0)();
                info!("Completed shutdown callback")
            }
            None => {
                info!("No shutdown callback to trigger");
            }
        }

        Ok(())
    }
}

/**
Bind the TCP listener and start serving the operational HTTP API on it.
Returns the resolved local socket address alongside the server task handle.
*/
pub async fn webservice(
    hams: Hams,
    ct: CancellationToken,
) -> Result<(SocketAddr, tokio::task::JoinHandle<()>), HamsError> {
    use webservice::hams_service;

    let router = hams_service(hams.clone());

    let listener = tokio::net::TcpListener::bind(hams.address).await?;
    let bound_addr = listener.local_addr()?;

    info!("Serving HaMS ({}) on address {}", hams.name, bound_addr);
    let handle = tokio::task::spawn(async move {
        if let Err(err) = axum::serve(listener, router)
            .with_graceful_shutdown(ct.cancelled_owned())
            .await
        {
            error!("HaMS HTTP server exited with error: {err}");
        }
    });
    Ok((bound_addr, handle))
}

#[cfg(test)]
mod tests {

    use crate::probe::manual::Manual;

    use super::*;
    use std::time::Duration;

    /// Create a hams then assign the prometheus callback
    /// Check that callback is responding correctly
    #[test]
    fn test_prometheus_callback() {
        let mut hams = Hams::new(HamsConfig::default());

        extern "C" fn prometheus(ptr: *const c_void) -> *mut libc::c_char {
            let state = unsafe { &*(ptr as *const String) };

            let prometheus = format!("test {state}");
            let c_str_prometheus = std::ffi::CString::new(prometheus).unwrap();

            c_str_prometheus.into_raw()
        }

        extern "C" fn prometheus_free(ptr: *mut libc::c_char) {
            unsafe {
                if !ptr.is_null() {
                    drop(std::ffi::CString::from_raw(ptr));
                }
            }
        }

        let state = "splat".to_string();

        hams.register_prometheus(
            prometheus,
            prometheus_free,
            &state as *const String as *const c_void,
        )
        .expect("Registered prometheus");

        let prometheus_cb = hams.prometheus_cb.lock().unwrap();
        let prometheus_cb = prometheus_cb.as_ref().unwrap();

        let result = (prometheus_cb.0)();
        assert_eq!(result, "test splat");
    }

    #[test]
    fn test_prometheus_closure() {
        let hams = Hams::new(HamsConfig::default());

        hams.register_prometheus_closure(|| "test closure".to_string())
            .expect("Registered prometheus closure");

        let prometheus_cb = hams.prometheus_cb.lock().unwrap();
        let prometheus_cb = prometheus_cb.as_ref().unwrap();

        let result = (prometheus_cb.0)();
        assert_eq!(result, "test closure");
    }

    /// Create a hams then start and stop it
    #[cfg_attr(miri, ignore)]
    #[test]
    fn obj_hams_start_stop() {
        let config = HamsConfig {
            address: "0.0.0.0:0".parse().unwrap(),
            ..HamsConfig::default()
        };
        let mut hams = Hams::new(config);
        hams.start().expect("Started");
        thread::sleep(Duration::from_secs(1));
        hams.stop().expect("Stopped");

        hams.start().expect("Started");
        hams.stop().expect("Stopped");

        hams.start().expect("Started");
        hams.stop().expect("Stopped");
    }

    /// Test add and remove alive and ready checks
    #[test]
    fn test_hams_health() {
        let mut hams = Hams::new(HamsConfig::default());

        let probe0 = Manual::new("test_probe0", true);
        let probe1 = Manual::new("test_probe1", true);

        assert_eq!(hams.alive.len(), 0);
        assert!(hams.alive_insert(Arc::new(probe0.clone())));
        assert_eq!(hams.alive.len(), 1);

        assert!(hams.alive.insert(Arc::new(probe1.clone())));
        assert_eq!(hams.alive.len(), 2);

        assert_eq!(hams.ready.len(), 0);
        assert!(hams.ready_insert(Arc::new(probe0.clone())));
        assert_eq!(hams.ready.len(), 1);

        assert!(hams.ready.insert(Arc::new(probe1.clone())));
        assert_eq!(hams.ready.len(), 2);

        assert!(hams.alive_remove(&probe0));
        assert_eq!(hams.alive.len(), 1);

        assert!(hams.ready_remove(&probe0));
        assert_eq!(hams.ready.len(), 1);

        assert_eq!(hams.startup.len(), 0);
        assert!(hams.startup_insert(Arc::new(probe0.clone())));
        assert_eq!(hams.startup.len(), 1);

        assert!(hams.startup.insert(Arc::new(probe1.clone())));
        assert_eq!(hams.startup.len(), 2);

        assert!(hams.startup_remove_by_name("test_probe0"));
        assert_eq!(hams.startup.len(), 1);
    }

    /// Test shutdown callback updating the state

    #[test]
    fn test_hams_shutdown_callback_state() {
        let hams = Hams::new(HamsConfig::default());

        let mut state = 0;

        extern "C" fn shutdown_cb(ptr: *mut c_void) {
            let state = unsafe { &mut *(ptr as *mut i32) };
            *state += 1;
        }

        hams.register_shutdown(shutdown_cb, &mut state as *mut i32 as *mut c_void)
            .expect("Registered shutdown");

        Hams::call_shutdown_callback(hams.shutdown_cb.lock().unwrap().as_ref())
            .expect("Called shutdown");

        assert_eq!(state, 1);

        hams.deregister_shutdown().expect("Deregistered shutdown");
        Hams::call_shutdown_callback(hams.shutdown_cb.lock().unwrap().as_ref())
            .expect("Called shutdown");

        assert_eq!(state, 1);
    }

    #[test]
    fn test_hams_shutdown_closure_state() {
        let hams = Hams::new(HamsConfig::default());

        let state = Arc::new(Mutex::new(0));
        let state_clone = state.clone();

        hams.register_shutdown_closure(move || {
            let mut s = state_clone.lock().unwrap();
            *s += 1;
        })
        .expect("Registered shutdown closure");

        Hams::call_shutdown_callback(hams.shutdown_cb.lock().unwrap().as_ref())
            .expect("Called shutdown");

        assert_eq!(*state.lock().unwrap(), 1);
    }

    /// Test that startup and shutdown tasks actually run
    #[test]
    fn test_startup_shutdown_execution() {
        let config = HamsConfig {
            address: "0.0.0.0:0".parse().unwrap(),
            ..HamsConfig::default()
        };
        let mut hams = Hams::new(config);

        // We use a manual probe that starts "true" (healthy)
        let startup_probe = Manual::new("startup_probe", true);
        let shutdown_probe = Manual::new("shutdown_probe", true);

        // Add startup task (should pass immediately)
        hams.startup_task_insert(
            Arc::new(startup_probe),
            TaskConfig {
                // Short timeout, sleep, and 1 retry
                retries: 1,
                sleep_ms: 10,
                timeout_ms: 500,
            },
        );

        // Add shutdown task
        hams.shutdown_task_insert(
            Arc::new(shutdown_probe),
            TaskConfig {
                retries: 1,
                sleep_ms: 10,
                timeout_ms: 500,
            },
        );

        // Start hams (this runs startup tasks in async)
        hams.start().expect("Started");

        // Wait a bit for startup tasks to complete
        thread::sleep(Duration::from_millis(100));

        // Stop hams (this runs shutdown tasks)
        hams.stop().expect("Stopped");
    }
}
