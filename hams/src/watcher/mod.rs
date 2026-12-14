//! Kubernetes-aware secret directory watcher with atomic `..data` symlink swap detection,
//! debounced filesystem notifications, periodic fallback polling, SHA-256 content diffing,
//! and HaMS Prometheus telemetry backed by [`prometheus`] and [`tracing`].

mod snapshot;

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use notify::{RecursiveMode, Watcher};
use prometheus::{IntCounterVec, IntGaugeVec, Opts, Registry, TextEncoder};
use serde::Deserialize;
use thiserror::Error;
use tokio::sync::{mpsc, watch};
use tokio_util::sync::CancellationToken;
use tracing::{debug, info, warn};

use self::snapshot::{compute_directory_digest, format_digest_prefix};

/// Typed errors returned by [`SecretWatcher`] configuration validation, scanning, telemetry
/// recording/encoding, or OS watch setup.
#[derive(Debug, Error)]
pub enum WatcherError {
    /// Watcher name was empty or whitespace-only.
    #[error("watcher name must not be empty")]
    EmptyName,
    /// Configured `watch_dir` does not exist or is not a directory.
    #[error("watch_dir does not exist or is not a directory: {path}")]
    InvalidWatchDir {
        /// The invalid directory path.
        path: PathBuf,
    },
    /// Configured debounce duration was zero.
    #[error("watcher debounce duration must be greater than zero")]
    ZeroDebounce,
    /// Configured fallback poll interval was zero.
    #[error("watcher poll_interval duration must be greater than zero")]
    ZeroPollInterval,
    /// Configured maximum directory walk depth was zero.
    #[error("watcher max_walk_depth must be greater than zero")]
    ZeroMaxWalkDepth,
    /// Configured transient retry delay was zero.
    #[error("watcher transient_retry_delay duration must be greater than zero")]
    ZeroTransientRetryDelay,
    /// Failed to walk or read files in the secret directory.
    #[error("failed to scan secret directory {path}: {source}")]
    ScanFailed {
        /// The directory path that failed to scan.
        path: PathBuf,
        /// Underlying I/O error.
        #[source]
        source: std::io::Error,
    },
    /// Failed to initialize or attach the OS filesystem watcher (`notify`).
    #[error("failed to initialize filesystem watcher for {path}: {source}")]
    NotifyInit {
        /// The directory path that could not be watched.
        path: PathBuf,
        /// Underlying `notify` error.
        #[source]
        source: notify::Error,
    },
    /// System clock error when computing Unix reload timestamps.
    #[error("system clock error computing reload timestamp: {0}")]
    SystemTime(#[from] std::time::SystemTimeError),
    /// Prometheus metric registration or encoding error.
    #[error("failed to encode watcher Prometheus metrics: {0}")]
    Metrics(#[from] prometheus::Error),
    /// Integer range conversion error when exporting counter/gauge values.
    #[error("integer conversion error exporting watcher metrics: {0}")]
    IntegerConversion(#[from] std::num::TryFromIntError),
    /// Blocking directory scan task panicked or was cancelled unexpectedly.
    #[error("secret watcher scan task join error: {0}")]
    TaskJoin(#[from] tokio::task::JoinError),
}

/// Configuration for a [`SecretWatcher`] instance.
///
/// All operational fields must be explicitly provided by the parent application; no implicit
/// runtime defaults are applied.
#[derive(Debug, Clone, Deserialize)]
pub struct SecretWatcherConfig {
    /// Logical watcher name (used in logs and Prometheus `watcher="<name>"` labels).
    pub name: String,
    /// Directory containing mounted secrets (e.g. `/etc/app/secrets`).
    pub watch_dir: PathBuf,
    /// Debounce window to coalesce bursts of filesystem events before rescanning.
    pub debounce: Duration,
    /// Periodic fallback polling interval to guarantee convergence if OS events are missed.
    pub poll_interval: Duration,
    /// Maximum directory recursion depth when walking the secret mount tree.
    pub max_walk_depth: usize,
    /// Retry delay when a transient `NotFound` occurs mid-swap during kubelet's atomic rename.
    pub transient_retry_delay: Duration,
}

impl SecretWatcherConfig {
    /// Validates all fields fail-fast before starting the watcher or HaMS.
    pub fn validate(&self) -> Result<(), WatcherError> {
        if self.name.trim().is_empty() {
            return Err(WatcherError::EmptyName);
        }
        if !self.watch_dir.exists() || !self.watch_dir.is_dir() {
            return Err(WatcherError::InvalidWatchDir {
                path: self.watch_dir.clone(),
            });
        }
        if self.debounce.is_zero() {
            return Err(WatcherError::ZeroDebounce);
        }
        if self.poll_interval.is_zero() {
            return Err(WatcherError::ZeroPollInterval);
        }
        if self.max_walk_depth == 0 {
            return Err(WatcherError::ZeroMaxWalkDepth);
        }
        if self.transient_retry_delay.is_zero() {
            return Err(WatcherError::ZeroTransientRetryDelay);
        }
        Ok(())
    }
}

/// Content-addressed snapshot of a watched secret directory.
///
/// Deliberately contains only metadata and a SHA-256 digest — never raw secret bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SecretSnapshot {
    /// Monotonically increasing generation counter (`0` for the initial baseline snapshot).
    pub generation: u64,
    /// Deterministic SHA-256 digest across sorted `(relative_path, trimmed_bytes)` entries.
    pub digest_sha256: [u8; 32],
    /// Number of logical secret files included in the digest.
    pub file_count: usize,
    /// Wall-clock time when this snapshot was observed.
    pub observed_at: SystemTime,
}

impl SecretSnapshot {
    /// Returns the first 8 lowercase hex characters of `digest_sha256` (safe for structured logs).
    pub fn digest_prefix(&self) -> String {
        format_digest_prefix(&self.digest_sha256)
    }
}

/// Point-in-time metrics snapshot for a [`SecretWatcher`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WatcherMetricsSnapshot {
    /// Logical watcher name.
    pub name: String,
    /// Latest observed snapshot generation.
    pub generation: u64,
    /// Total number of distinct content changes detected since startup.
    pub changes_total: u64,
    /// Total number of successful consumer reloads reported via [`SecretWatcherHandle::record_reload_result`].
    pub reloads_succeeded_total: u64,
    /// Total number of failed consumer reloads reported via [`SecretWatcherHandle::record_reload_result`].
    pub reloads_failed_total: u64,
    /// Whether the most recent reload attempt succeeded (`true` initially at startup).
    pub last_reload_ok: bool,
    /// Unix timestamp (seconds) of the last reported reload attempt (`0` if none yet).
    pub last_reload_unix_secs: u64,
}

#[derive(Debug)]
struct WatcherState {
    name: String,
    generation: AtomicU64,
    changes_total: AtomicU64,
    reloads_succeeded_total: AtomicU64,
    reloads_failed_total: AtomicU64,
    last_reload_ok: AtomicBool,
    last_reload_unix_secs: AtomicU64,
}

/// Cloneable handle for subscribing to [`SecretSnapshot`] updates, reporting consumer reload
/// outcomes, and rendering Prometheus telemetry.
#[derive(Clone, Debug)]
pub struct SecretWatcherHandle {
    state: Arc<WatcherState>,
    tx: watch::Sender<SecretSnapshot>,
}

impl SecretWatcherHandle {
    /// Subscribes to content-change notifications from this watcher.
    ///
    /// The returned [`watch::Receiver`] starts marked as seen on the current snapshot;
    /// calling `rx.changed().await` resolves only when a new distinct digest is detected.
    pub fn subscribe(&self) -> watch::Receiver<SecretSnapshot> {
        self.tx.subscribe()
    }

    /// Returns a clone of the most recently observed [`SecretSnapshot`].
    pub fn latest(&self) -> SecretSnapshot {
        self.tx.borrow().clone()
    }

    /// Records the outcome of a consumer application's credential reload attempt using a typed
    /// [`std::error::Error`] implementation (owned or borrowed `&E`).
    ///
    /// Updates Prometheus counters and emits structured [`tracing`] events without logging any
    /// secret values.
    pub fn record_reload_result<E>(&self, result: Result<(), E>) -> Result<(), WatcherError>
    where
        E: std::error::Error,
    {
        let now_secs = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs();
        self.state
            .last_reload_unix_secs
            .store(now_secs, Ordering::Relaxed);
        let generation = self.state.generation.load(Ordering::Relaxed);

        match result {
            Ok(()) => {
                self.state
                    .reloads_succeeded_total
                    .fetch_add(1, Ordering::Relaxed);
                self.state.last_reload_ok.store(true, Ordering::Release);
                info!(
                    watcher = %self.state.name,
                    generation,
                    "secret watcher consumer reload succeeded"
                );
            }
            Err(err) => {
                self.state
                    .reloads_failed_total
                    .fetch_add(1, Ordering::Relaxed);
                self.state.last_reload_ok.store(false, Ordering::Release);
                warn!(
                    watcher = %self.state.name,
                    generation,
                    error = %err,
                    "secret watcher consumer reload failed"
                );
            }
        }

        Ok(())
    }

    /// Returns a point-in-time snapshot of all watcher telemetry counters.
    pub fn metrics(&self) -> WatcherMetricsSnapshot {
        WatcherMetricsSnapshot {
            name: self.state.name.clone(),
            generation: self.state.generation.load(Ordering::Relaxed),
            changes_total: self.state.changes_total.load(Ordering::Relaxed),
            reloads_succeeded_total: self.state.reloads_succeeded_total.load(Ordering::Relaxed),
            reloads_failed_total: self.state.reloads_failed_total.load(Ordering::Relaxed),
            last_reload_ok: self.state.last_reload_ok.load(Ordering::Acquire),
            last_reload_unix_secs: self.state.last_reload_unix_secs.load(Ordering::Relaxed),
        }
    }

    /// Renders watcher metrics in Prometheus text exposition format (`0.0.4`) via [`prometheus`].
    pub fn render_prometheus(&self) -> Result<String, WatcherError> {
        format_watcher_metrics(&[self.metrics()])
    }
}

/// Registers Prometheus metric families for one or more [`WatcherMetricsSnapshot`] records into
/// the supplied [`prometheus::Registry`].
pub(crate) fn register_watcher_metrics(
    registry: &Registry,
    snapshots: &[WatcherMetricsSnapshot],
) -> Result<(), WatcherError> {
    if snapshots.is_empty() {
        return Ok(());
    }

    let generation = IntGaugeVec::new(
        Opts::new(
            "hams_secret_watcher_generation",
            "Latest observed secret snapshot generation",
        ),
        &["watcher"],
    )?;
    let changes_total = IntCounterVec::new(
        Opts::new(
            "hams_secret_watcher_changes_total",
            "Total distinct secret directory changes detected",
        ),
        &["watcher"],
    )?;
    let reloads_total = IntCounterVec::new(
        Opts::new(
            "hams_secret_watcher_reloads_total",
            "Total consumer secret reload attempts by status",
        ),
        &["watcher", "status"],
    )?;
    let last_reload_ok = IntGaugeVec::new(
        Opts::new(
            "hams_secret_watcher_last_reload_ok",
            "Whether the last consumer secret reload succeeded (1=ok, 0=failed)",
        ),
        &["watcher"],
    )?;
    let last_reload_timestamp = IntGaugeVec::new(
        Opts::new(
            "hams_secret_watcher_last_reload_timestamp_seconds",
            "Unix timestamp of the last consumer secret reload attempt",
        ),
        &["watcher"],
    )?;

    for snap in snapshots {
        let name = snap.name.as_str();
        generation
            .get_metric_with_label_values(&[name])?
            .set(i64::try_from(snap.generation)?);
        changes_total
            .get_metric_with_label_values(&[name])?
            .inc_by(snap.changes_total);
        reloads_total
            .get_metric_with_label_values(&[name, "success"])?
            .inc_by(snap.reloads_succeeded_total);
        reloads_total
            .get_metric_with_label_values(&[name, "failure"])?
            .inc_by(snap.reloads_failed_total);
        last_reload_ok
            .get_metric_with_label_values(&[name])?
            .set(i64::from(snap.last_reload_ok));
        last_reload_timestamp
            .get_metric_with_label_values(&[name])?
            .set(i64::try_from(snap.last_reload_unix_secs)?);
    }

    registry.register(Box::new(generation))?;
    registry.register(Box::new(changes_total))?;
    registry.register(Box::new(reloads_total))?;
    registry.register(Box::new(last_reload_ok))?;
    registry.register(Box::new(last_reload_timestamp))?;

    Ok(())
}

/// Formats one or more [`WatcherMetricsSnapshot`] records in Prometheus 0.0.4 text exposition
/// format using [`prometheus::Registry`] and [`prometheus::TextEncoder`].
pub(crate) fn format_watcher_metrics(
    snapshots: &[WatcherMetricsSnapshot],
) -> Result<String, WatcherError> {
    if snapshots.is_empty() {
        return Ok(String::new());
    }

    let registry = Registry::new();
    register_watcher_metrics(&registry, snapshots)?;
    let families = registry.gather();
    Ok(TextEncoder::new().encode_to_string(&families)?)
}

/// Kubernetes-aware secret directory watcher.
///
/// Construct fail-fast during boot via [`SecretWatcher::new`], then either register it with
/// [`crate::hams::Hams::register_secret_watcher`] or drive [`SecretWatcher::run`] directly on a
/// Tokio task.
#[derive(Clone, Debug)]
pub struct SecretWatcher {
    config: SecretWatcherConfig,
    handle: SecretWatcherHandle,
}

impl SecretWatcher {
    /// Validates `config` and computes the initial baseline [`SecretSnapshot`] synchronously.
    ///
    /// Fails fast if `watch_dir` does not exist, is not a directory, or cannot be scanned.
    pub fn new(config: SecretWatcherConfig) -> Result<Self, WatcherError> {
        config.validate()?;
        let (digest_sha256, file_count) = compute_directory_digest(
            &config.watch_dir,
            config.max_walk_depth,
            config.transient_retry_delay,
        )?;
        let initial = SecretSnapshot {
            generation: 0,
            digest_sha256,
            file_count,
            observed_at: SystemTime::now(),
        };

        info!(
            watcher = %config.name,
            watch_dir = %config.watch_dir.display(),
            files = initial.file_count,
            digest = %initial.digest_prefix(),
            "secret watcher initialized"
        );

        let tx = watch::Sender::new(initial);
        let state = Arc::new(WatcherState {
            name: config.name.clone(),
            generation: AtomicU64::new(0),
            changes_total: AtomicU64::new(0),
            reloads_succeeded_total: AtomicU64::new(0),
            reloads_failed_total: AtomicU64::new(0),
            last_reload_ok: AtomicBool::new(true),
            last_reload_unix_secs: AtomicU64::new(0),
        });

        Ok(Self {
            config,
            handle: SecretWatcherHandle { state, tx },
        })
    }

    /// Returns a cloneable [`SecretWatcherHandle`] for subscribing and reporting reload metrics.
    pub fn handle(&self) -> SecretWatcherHandle {
        self.handle.clone()
    }

    /// Convenience wrapper for [`SecretWatcherHandle::subscribe`].
    pub fn subscribe(&self) -> watch::Receiver<SecretSnapshot> {
        self.handle.subscribe()
    }

    /// Runs the OS filesystem watcher + debouncer + periodic fallback poll loop until `ct` is cancelled.
    ///
    /// Performs only local filesystem scanning and sends notifications on `tokio::sync::watch`,
    /// never performing network I/O on the calling runtime.
    pub async fn run(&self, ct: CancellationToken) -> Result<(), WatcherError> {
        let (event_tx, mut event_rx) = mpsc::channel::<()>(64);
        let name_for_cb = self.config.name.clone();

        let mut fs_watcher =
            notify::recommended_watcher(move |res: notify::Result<notify::Event>| match res {
                Ok(_event) => match event_tx.try_send(()) {
                    Ok(()) | Err(mpsc::error::TrySendError::Full(())) => {}
                    Err(mpsc::error::TrySendError::Closed(())) => {
                        debug!(
                            watcher = %name_for_cb,
                            "secret watcher event channel closed before notification delivery"
                        );
                    }
                },
                Err(err) => {
                    warn!(
                        watcher = %name_for_cb,
                        error = %err,
                        "secret watcher notify error"
                    );
                }
            })
            .map_err(|source| WatcherError::NotifyInit {
                path: self.config.watch_dir.clone(),
                source,
            })?;

        fs_watcher
            .watch(&self.config.watch_dir, RecursiveMode::Recursive)
            .map_err(|source| WatcherError::NotifyInit {
                path: self.config.watch_dir.clone(),
                source,
            })?;

        info!(
            watcher = %self.config.name,
            watch_dir = %self.config.watch_dir.display(),
            debounce_ms = self.config.debounce.as_millis() as u64,
            poll_interval_ms = self.config.poll_interval.as_millis() as u64,
            max_walk_depth = self.config.max_walk_depth,
            transient_retry_delay_ms = self.config.transient_retry_delay.as_millis() as u64,
            "secret watcher started"
        );

        let mut poll_ticker = tokio::time::interval(self.config.poll_interval);
        poll_ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        // Consume the immediate tick at t=0 since the baseline snapshot was already computed.
        poll_ticker.tick().await;

        loop {
            tokio::select! {
                biased;
                _ = ct.cancelled() => {
                    info!(watcher = %self.config.name, "secret watcher shutting down");
                    break;
                }
                maybe_ev = event_rx.recv() => {
                    match maybe_ev {
                        Some(()) => {
                            let debounce_sleep = tokio::time::sleep(self.config.debounce);
                            tokio::pin!(debounce_sleep);
                            loop {
                                tokio::select! {
                                    biased;
                                    _ = ct.cancelled() => {
                                        info!(
                                            watcher = %self.config.name,
                                            "secret watcher cancelled during debounce"
                                        );
                                        return Ok(());
                                    }
                                    _ = &mut debounce_sleep => break,
                                    ev = event_rx.recv() => {
                                        if ev.is_none() {
                                            break;
                                        }
                                    }
                                }
                            }
                            self.handle_rescan_cycle().await?;
                        }
                        None => break,
                    }
                }
                _ = poll_ticker.tick() => {
                    self.handle_rescan_cycle().await?;
                }
            }
        }

        drop(fs_watcher);
        Ok(())
    }

    async fn handle_rescan_cycle(&self) -> Result<(), WatcherError> {
        match self.rescan_and_publish().await {
            Ok(()) => Ok(()),
            Err(err @ WatcherError::ScanFailed { .. }) => {
                warn!(
                    watcher = %self.config.name,
                    error = %err,
                    "secret watcher scan failed; retaining previous snapshot"
                );
                Ok(())
            }
            Err(fatal) => Err(fatal),
        }
    }

    async fn rescan_and_publish(&self) -> Result<(), WatcherError> {
        let watch_dir = self.config.watch_dir.clone();
        let max_walk_depth = self.config.max_walk_depth;
        let transient_retry_delay = self.config.transient_retry_delay;
        let (new_digest, file_count) = tokio::task::spawn_blocking(move || {
            compute_directory_digest(&watch_dir, max_walk_depth, transient_retry_delay)
        })
        .await??;

        let current = self.handle.latest();
        if new_digest == current.digest_sha256 {
            return Ok(());
        }

        let next_gen = current.generation.saturating_add(1);
        let next_snapshot = SecretSnapshot {
            generation: next_gen,
            digest_sha256: new_digest,
            file_count,
            observed_at: SystemTime::now(),
        };

        self.handle
            .state
            .generation
            .store(next_gen, Ordering::Relaxed);
        self.handle
            .state
            .changes_total
            .fetch_add(1, Ordering::Relaxed);

        info!(
            watcher = %self.config.name,
            generation = next_snapshot.generation,
            files = next_snapshot.file_count,
            digest = %next_snapshot.digest_prefix(),
            "secret watcher detected directory change"
        );

        self.handle.tx.send_replace(next_snapshot);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    #[cfg(unix)]
    use std::os::unix::fs::symlink;
    use tempfile::tempdir;

    #[derive(Debug, Error)]
    enum TestReloadError {
        #[error("database probe timed out")]
        ProbeTimeout,
    }

    fn test_config(name: &str, watch_dir: impl Into<PathBuf>) -> SecretWatcherConfig {
        SecretWatcherConfig {
            name: name.to_string(),
            watch_dir: watch_dir.into(),
            debounce: Duration::from_millis(50),
            poll_interval: Duration::from_secs(30),
            max_walk_depth: 8,
            transient_retry_delay: Duration::from_millis(50),
        }
    }

    #[test]
    fn test_config_validation_fails_fast() {
        let dir = tempdir().unwrap();

        let empty_name = test_config("   ", dir.path());
        assert!(matches!(
            empty_name.validate(),
            Err(WatcherError::EmptyName)
        ));

        let missing_dir = test_config("secrets", dir.path().join("does-not-exist"));
        assert!(matches!(
            missing_dir.validate(),
            Err(WatcherError::InvalidWatchDir { .. })
        ));

        let regular_file = dir.path().join("not-a-dir");
        fs::write(&regular_file, "hello").unwrap();
        let file_cfg = test_config("secrets", &regular_file);
        assert!(matches!(
            file_cfg.validate(),
            Err(WatcherError::InvalidWatchDir { .. })
        ));

        let mut zero_debounce = test_config("secrets", dir.path());
        zero_debounce.debounce = Duration::ZERO;
        assert!(matches!(
            zero_debounce.validate(),
            Err(WatcherError::ZeroDebounce)
        ));

        let mut zero_poll = test_config("secrets", dir.path());
        zero_poll.poll_interval = Duration::ZERO;
        assert!(matches!(
            zero_poll.validate(),
            Err(WatcherError::ZeroPollInterval)
        ));

        let mut zero_depth = test_config("secrets", dir.path());
        zero_depth.max_walk_depth = 0;
        assert!(matches!(
            zero_depth.validate(),
            Err(WatcherError::ZeroMaxWalkDepth)
        ));

        let mut zero_retry = test_config("secrets", dir.path());
        zero_retry.transient_retry_delay = Duration::ZERO;
        assert!(matches!(
            zero_retry.validate(),
            Err(WatcherError::ZeroTransientRetryDelay)
        ));
    }

    #[test]
    fn test_configured_max_walk_depth_bounds_traversal() {
        let dir = tempdir().unwrap();
        let nested = dir.path().join("a/b/c");
        fs::create_dir_all(&nested).unwrap();
        fs::write(dir.path().join("top"), "v0").unwrap();
        fs::write(dir.path().join("a/level1"), "v1").unwrap();
        fs::write(nested.join("deep"), "v3").unwrap();

        let (_d1, count_depth_1) =
            compute_directory_digest(dir.path(), 1, Duration::from_millis(10)).unwrap();
        assert_eq!(count_depth_1, 2);

        let (_d3, count_depth_3) =
            compute_directory_digest(dir.path(), 3, Duration::from_millis(10)).unwrap();
        assert_eq!(count_depth_3, 3);
    }

    #[test]
    fn test_snapshot_hashing_trims_newlines_and_ignores_dotdot_entries() {
        let dir_a = tempdir().unwrap();
        let dir_b = tempdir().unwrap();

        fs::create_dir_all(dir_a.path().join("persistence/db/connection")).unwrap();
        fs::write(
            dir_a.path().join("persistence/db/connection/username"),
            "db_user\n",
        )
        .unwrap();
        fs::write(
            dir_a.path().join("persistence/db/connection/password"),
            "super-secret\r\n",
        )
        .unwrap();

        // dir_b uses Kubernetes `..data` symlink layout + extra `..2026_*` dir and no trailing newline
        #[cfg(unix)]
        {
            fs::create_dir_all(
                dir_b
                    .path()
                    .join("..2026_12_12_01/persistence/db/connection"),
            )
            .unwrap();
            fs::write(
                dir_b
                    .path()
                    .join("..2026_12_12_01/persistence/db/connection/username"),
                "db_user",
            )
            .unwrap();
            fs::write(
                dir_b
                    .path()
                    .join("..2026_12_12_01/persistence/db/connection/password"),
                "super-secret",
            )
            .unwrap();
            symlink("..2026_12_12_01", dir_b.path().join("..data")).unwrap();
            symlink("..data/persistence", dir_b.path().join("persistence")).unwrap();

            let (digest_a, count_a) =
                compute_directory_digest(dir_a.path(), 8, Duration::from_millis(50)).unwrap();
            let (digest_b, count_b) =
                compute_directory_digest(dir_b.path(), 8, Duration::from_millis(50)).unwrap();
            assert_eq!(count_a, 2);
            assert_eq!(count_b, 2);
            assert_eq!(digest_a, digest_b);
        }
    }

    #[cfg(unix)]
    #[test]
    fn test_snapshot_handles_symlink_cycles_safely() {
        let dir = tempdir().unwrap();
        let sub = dir.path().join("sub");
        fs::create_dir_all(&sub).unwrap();
        fs::write(sub.join("token"), "abc").unwrap();
        symlink(dir.path(), sub.join("loop_back")).unwrap();

        let (_digest, count) =
            compute_directory_digest(dir.path(), 8, Duration::from_millis(50)).unwrap();
        assert_eq!(count, 1);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn test_detects_kubernetes_dotdot_data_atomic_symlink_swap() {
        let dir = tempdir().unwrap();
        let v1 = dir.path().join("..2026_12_12_v1");
        fs::create_dir_all(v1.join("persistence/db/connection")).unwrap();
        fs::write(v1.join("persistence/db/connection/username"), "db0_user").unwrap();
        fs::write(v1.join("persistence/db/connection/password"), "old-pass").unwrap();

        symlink("..2026_12_12_v1", dir.path().join("..data")).unwrap();
        symlink("..data/persistence", dir.path().join("persistence")).unwrap();

        let cfg = SecretWatcherConfig {
            name: "k8s-secrets".to_string(),
            watch_dir: dir.path().to_path_buf(),
            debounce: Duration::from_millis(50),
            poll_interval: Duration::from_secs(60),
            max_walk_depth: 8,
            transient_retry_delay: Duration::from_millis(50),
        };
        let watcher = SecretWatcher::new(cfg).unwrap();
        let handle = watcher.handle();
        let mut rx = handle.subscribe();
        assert_eq!(handle.latest().generation, 0);

        let ct = CancellationToken::new();
        let watcher_clone = watcher.clone();
        let ct_clone = ct.clone();
        let task = tokio::spawn(async move { watcher_clone.run(ct_clone).await });

        tokio::time::sleep(Duration::from_millis(100)).await;

        // Perform kubelet-style atomic swap: create ..v2, create ..data_tmp -> ..v2, rename onto ..data
        let v2 = dir.path().join("..2026_12_12_v2");
        fs::create_dir_all(v2.join("persistence/db/connection")).unwrap();
        fs::write(v2.join("persistence/db/connection/username"), "db0_user").unwrap();
        fs::write(v2.join("persistence/db/connection/password"), "new-pass").unwrap();

        let tmp_link = dir.path().join("..data_tmp");
        symlink("..2026_12_12_v2", &tmp_link).unwrap();
        fs::rename(&tmp_link, dir.path().join("..data")).unwrap();

        tokio::time::timeout(Duration::from_secs(2), rx.changed())
            .await
            .expect("watcher should detect atomic ..data symlink swap")
            .expect("watch channel should remain open");

        let snap = rx.borrow().clone();
        assert_eq!(snap.generation, 1);
        assert_eq!(snap.file_count, 2);
        assert_eq!(handle.metrics().changes_total, 1);

        ct.cancel();
        tokio::time::timeout(Duration::from_millis(500), task)
            .await
            .expect("watcher should exit promptly on cancel")
            .expect("task join ok")
            .expect("watcher run ok");
    }

    #[tokio::test]
    async fn test_detects_direct_edit_and_suppresses_noop_rewrite() {
        let dir = tempdir().unwrap();
        let file = dir.path().join("api_key");
        fs::write(&file, "initial-key").unwrap();

        let cfg = SecretWatcherConfig {
            name: "local-dev".to_string(),
            watch_dir: dir.path().to_path_buf(),
            debounce: Duration::from_millis(50),
            poll_interval: Duration::from_millis(100),
            max_walk_depth: 8,
            transient_retry_delay: Duration::from_millis(50),
        };
        let watcher = SecretWatcher::new(cfg).unwrap();
        let handle = watcher.handle();
        let mut rx = handle.subscribe();

        let ct = CancellationToken::new();
        let watcher_clone = watcher.clone();
        let ct_clone = ct.clone();
        let task = tokio::spawn(async move { watcher_clone.run(ct_clone).await });

        tokio::time::sleep(Duration::from_millis(80)).await;

        // No-op rewrite (same content with trailing newline) must NOT fire a change
        fs::write(&file, "initial-key\n").unwrap();
        let noop_res = tokio::time::timeout(Duration::from_millis(250), rx.changed()).await;
        assert!(
            noop_res.is_err(),
            "identical content rewrite must not trigger change"
        );
        assert_eq!(handle.latest().generation, 0);

        // Actual content change MUST fire
        fs::write(&file, "rotated-key").unwrap();
        tokio::time::timeout(Duration::from_secs(2), rx.changed())
            .await
            .expect("watcher should detect rotated content")
            .expect("watch channel open");
        assert_eq!(rx.borrow().generation, 1);

        ct.cancel();
        task.await.unwrap().unwrap();
    }

    #[test]
    fn test_metrics_and_prometheus_output_never_leak_secrets() {
        let dir = tempdir().unwrap();
        fs::write(dir.path().join("password"), "TOP_SECRET_VALUE_999").unwrap();

        let watcher = SecretWatcher::new(test_config("db-secrets", dir.path())).unwrap();
        let handle = watcher.handle();

        handle
            .record_reload_result(Ok::<(), TestReloadError>(()))
            .unwrap();
        handle
            .record_reload_result(Err(TestReloadError::ProbeTimeout))
            .unwrap();

        let snap = handle.metrics();
        assert_eq!(snap.reloads_succeeded_total, 1);
        assert_eq!(snap.reloads_failed_total, 1);
        assert!(!snap.last_reload_ok);
        assert!(snap.last_reload_unix_secs > 0);

        let prom = handle.render_prometheus().unwrap();
        assert!(prom.contains(
            "hams_secret_watcher_reloads_total{status=\"success\",watcher=\"db-secrets\"} 1"
        ));
        assert!(prom.contains(
            "hams_secret_watcher_reloads_total{status=\"failure\",watcher=\"db-secrets\"} 1"
        ));
        assert!(prom.contains("hams_secret_watcher_last_reload_ok{watcher=\"db-secrets\"} 0"));
        assert!(!prom.contains("TOP_SECRET_VALUE_999"));
    }

    #[test]
    fn test_format_watcher_metrics_groups_families_and_sorts_deterministically() {
        assert_eq!(format_watcher_metrics(&[]).unwrap(), "");

        let snaps = vec![
            WatcherMetricsSnapshot {
                name: "llm-secrets".to_string(),
                generation: 2,
                changes_total: 2,
                reloads_succeeded_total: 2,
                reloads_failed_total: 0,
                last_reload_ok: true,
                last_reload_unix_secs: 200,
            },
            WatcherMetricsSnapshot {
                name: "db-secrets".to_string(),
                generation: 1,
                changes_total: 1,
                reloads_succeeded_total: 1,
                reloads_failed_total: 1,
                last_reload_ok: false,
                last_reload_unix_secs: 100,
            },
        ];

        let text = format_watcher_metrics(&snaps).unwrap();
        assert_eq!(
            text.matches("# HELP hams_secret_watcher_generation")
                .count(),
            1
        );
        assert_eq!(
            text.matches("# TYPE hams_secret_watcher_generation")
                .count(),
            1
        );
        assert_eq!(
            text.matches("# HELP hams_secret_watcher_reloads_total")
                .count(),
            1
        );
        let db_pos = text
            .find("hams_secret_watcher_generation{watcher=\"db-secrets\"} 1")
            .expect("db-secrets generation sample");
        let llm_pos = text
            .find("hams_secret_watcher_generation{watcher=\"llm-secrets\"} 2")
            .expect("llm-secrets generation sample");
        assert!(db_pos < llm_pos, "watcher samples must be sorted by name");
    }
}
