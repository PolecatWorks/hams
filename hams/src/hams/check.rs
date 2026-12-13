use std::{
    collections::{HashMap, hash_map::Entry},
    sync::{Arc, RwLock},
    time::{Duration, Instant, SystemTime},
};

use futures::future::join_all;
use serde::Serialize;

use crate::{
    hams::{
        config::ProbePolicy,
        metrics::{ProbeMetricSnapshot, ProbeMetrics, ProbeOutcome},
    },
    probe::{AsyncHealthProbe, HealthProbeResult},
};

/// Reply structure to return from a health check
#[derive(Debug, Serialize)]
pub struct HealthCheckResult {
    pub(crate) name: String,
    pub(crate) valid: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) details: Option<Vec<HealthProbeResult>>,
}

impl warp::Reply for HealthCheckResult {
    fn into_response(self) -> warp::reply::Response {
        warp::reply::with_status(
            warp::reply::json(&self),
            if self.valid {
                warp::http::StatusCode::OK
            } else {
                warp::http::StatusCode::SERVICE_UNAVAILABLE
            },
        )
        .into_response()
    }
}

#[derive(Debug, Clone)]
struct CachedEvaluation {
    valid: bool,
    error: Option<String>,
    evaluated_at: Instant,
}

#[derive(Debug)]
pub(crate) struct ProbeEntry {
    tier: String,
    probe: Arc<dyn AsyncHealthProbe>,
    policy: ProbePolicy,
    cache: tokio::sync::Mutex<Option<CachedEvaluation>>,
    metrics: std::sync::Mutex<ProbeMetrics>,
}

impl ProbeEntry {
    fn new(tier: String, probe: Arc<dyn AsyncHealthProbe>, policy: ProbePolicy) -> Self {
        let cache_enabled = policy.cache_ttl.is_some();
        Self {
            tier,
            probe,
            policy,
            cache: tokio::sync::Mutex::new(None),
            metrics: std::sync::Mutex::new(ProbeMetrics::new(cache_enabled)),
        }
    }

    async fn evaluate(&self, time: SystemTime) -> HealthProbeResult {
        if let Some(ttl) = self.policy.cache_ttl {
            let mut cache_guard = self.cache.lock().await;
            if let Some(cached) = cache_guard.as_ref()
                && cached.evaluated_at.elapsed() < ttl
            {
                let valid = cached.valid;
                let error = cached.error.clone();
                drop(cache_guard);
                self.metrics
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .record_cache_hit();
                return HealthProbeResult {
                    name: self.probe.name().to_string(),
                    valid,
                    duration_ms: 0.0,
                    error,
                    cached: Some(true),
                };
            }

            let (valid, outcome, error, elapsed) = self.evaluate_live(time).await;
            *cache_guard = Some(CachedEvaluation {
                valid,
                error: error.clone(),
                evaluated_at: Instant::now(),
            });
            drop(cache_guard);

            self.metrics
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .record_live(valid, outcome, elapsed);

            return HealthProbeResult {
                name: self.probe.name().to_string(),
                valid,
                duration_ms: elapsed.as_secs_f64() * 1000.0,
                error,
                cached: Some(false),
            };
        }

        let (valid, outcome, error, elapsed) = self.evaluate_live(time).await;
        self.metrics
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .record_live(valid, outcome, elapsed);

        HealthProbeResult {
            name: self.probe.name().to_string(),
            valid,
            duration_ms: elapsed.as_secs_f64() * 1000.0,
            error,
            cached: None,
        }
    }

    async fn evaluate_live(
        &self,
        time: SystemTime,
    ) -> (bool, ProbeOutcome, Option<String>, Duration) {
        let started = Instant::now();
        let raw_result = match self.policy.timeout {
            Some(limit) => match tokio::time::timeout(limit, self.probe.check(time)).await {
                Ok(res) => res,
                Err(_) => {
                    let elapsed = started.elapsed();
                    let msg = format!(
                        "Probe '{}' timed out after {}ms",
                        self.probe.name(),
                        limit.as_millis()
                    );
                    return (false, ProbeOutcome::Timeout, Some(msg), elapsed);
                }
            },
            None => self.probe.check(time).await,
        };

        let elapsed = started.elapsed();
        match raw_result {
            Ok(true) => (true, ProbeOutcome::Pass, None, elapsed),
            Ok(false) => (false, ProbeOutcome::Fail, None, elapsed),
            Err(e) => {
                let detail = match &e {
                    crate::error::HamsError::Message(msg) => msg.clone(),
                    other => other.to_string(),
                };
                (false, ProbeOutcome::Error, Some(detail), elapsed)
            }
        }
    }

    fn metric_snapshot(&self) -> Option<ProbeMetricSnapshot> {
        self.metrics
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .snapshot(&self.tier, self.probe.name())
    }
}

/// Represent a health check tier (`alive`, `ready`, `startup`, `preflights`, or `shutdowns`)
/// collecting [`ProbeEntry`] entries keyed by unique probe name.
#[derive(Debug, Clone)]
pub struct HealthCheck {
    /// Tier name reported in HTTP health replies and Prometheus labels
    pub name: String,
    pub(crate) probes: Arc<RwLock<HashMap<String, Arc<ProbeEntry>>>>,
}

impl HealthCheck {
    /// Create a new [`HealthCheck`] tier with a name.
    pub fn new<S: Into<String>>(name: S) -> Self {
        Self {
            name: name.into(),
            probes: Arc::new(RwLock::new(HashMap::new())),
        }
    }

    fn snapshot_entries(&self) -> Vec<Arc<ProbeEntry>> {
        let guard = self.probes.read().unwrap_or_else(|e| e.into_inner());
        guard.values().cloned().collect()
    }

    /// Insert a probe into the [`HealthCheck`] with default policy (`timeout: None`, `cache_ttl: None`).
    /// Rejects duplicate probe names without overwriting.
    pub(crate) fn insert(&self, probe: Arc<dyn AsyncHealthProbe>) -> bool {
        self.insert_with_policy(probe, ProbePolicy::default())
    }

    /// Insert a probe into the [`HealthCheck`] with an explicit [`ProbePolicy`].
    /// Rejects duplicate probe names without overwriting.
    pub(crate) fn insert_with_policy(
        &self,
        probe: Arc<dyn AsyncHealthProbe>,
        policy: ProbePolicy,
    ) -> bool {
        let mut guard = self.probes.write().unwrap_or_else(|e| e.into_inner());
        match guard.entry(probe.name().to_string()) {
            Entry::Vacant(entry) => {
                entry.insert(Arc::new(ProbeEntry::new(self.name.clone(), probe, policy)));
                true
            }
            Entry::Occupied(_) => false,
        }
    }

    /// Remove a probe from the [`HealthCheck`] by name.
    pub(crate) fn remove_by_name(&self, name: &str) -> bool {
        let mut guard = self.probes.write().unwrap_or_else(|e| e.into_inner());
        guard.remove(name).is_some()
    }

    /// Remove a probe from the [`HealthCheck`].
    pub(crate) fn remove(&self, probe: &dyn AsyncHealthProbe) -> bool {
        self.remove_by_name(probe.name())
    }

    /// Check the health of the [`HealthCheck`] without holding any registry lock across `.await`.
    pub async fn check(&self, time: SystemTime) -> HealthCheckResult {
        let snapshot = self.snapshot_entries();
        let futures = snapshot
            .into_iter()
            .map(|entry| async move { entry.evaluate(time).await.valid });

        let valids = join_all(futures).await;
        let valid = valids.into_iter().all(|ok| ok);

        HealthCheckResult {
            name: self.name.clone(),
            valid,
            details: None,
        }
    }

    /// Check the health of the [`HealthCheck`] and return deterministic, sorted per-probe [`HealthProbeResult`] details.
    pub async fn check_verbose(&self, time: SystemTime) -> HealthCheckResult {
        let snapshot = self.snapshot_entries();
        let futures = snapshot
            .into_iter()
            .map(|entry| async move { entry.evaluate(time).await });

        let mut checks = join_all(futures).await;
        checks.sort_by(|a, b| a.name.cmp(&b.name));

        HealthCheckResult {
            name: self.name.clone(),
            valid: checks.iter().all(|check| check.valid),
            details: Some(checks),
        }
    }

    /// Collect Prometheus metric snapshots for all evaluated probes currently registered in this tier.
    pub(crate) fn metric_snapshots(&self) -> Vec<ProbeMetricSnapshot> {
        let snapshot = self.snapshot_entries();
        snapshot
            .into_iter()
            .filter_map(|entry| entry.metric_snapshot())
            .collect()
    }

    #[cfg(test)]
    pub(super) fn len(&self) -> usize {
        self.probes.read().unwrap_or_else(|e| e.into_inner()).len()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::time::{Duration, Instant};

    use async_trait::async_trait;

    use super::*;
    use crate::error::HamsError;
    use crate::probe::{kick::Kick, manual::Manual};

    fn assert_send_sync<T: Send + Sync>() {}

    #[test]
    fn health_check_is_send_sync() {
        assert_send_sync::<HealthCheck>();
    }

    /// Test insert and duplicate-name rejection without overwrite
    #[test]
    fn test_health_check_insert() {
        let check = HealthCheck::new("test");
        let manual0 = Manual::new("test_probe0", true);
        let manual0_dup = Manual::new("test_probe0", false);
        let manual1 = Manual::new("test_probe1", true);

        assert_eq!(check.len(), 0);
        assert!(check.insert(Arc::new(manual0)));
        assert_eq!(check.len(), 1);
        assert!(!check.insert(Arc::new(manual0_dup)));
        assert_eq!(check.len(), 1);

        assert!(check.insert(Arc::new(manual1)));
        assert_eq!(check.len(), 2);
    }

    #[tokio::test]
    #[cfg_attr(miri, ignore)]
    async fn test_duplicate_insert_does_not_overwrite() {
        let check = HealthCheck::new("test");
        let healthy = Manual::new("dup_name", true);
        let unhealthy = Manual::new("dup_name", false);

        assert!(check.insert(Arc::new(healthy)));
        assert!(!check.insert(Arc::new(unhealthy)));

        let result = check.check(SystemTime::now()).await;
        assert!(
            result.valid,
            "original healthy probe must not be overwritten"
        );
    }

    /// Test we can insert different types of probes into the health check
    #[test]
    fn test_health_check_insert_different_types() {
        let check = HealthCheck::new("test");
        let manual0 = Manual::new("test_probe0", true);
        let kick0 = Kick::new("test_probe1", Duration::from_secs(1));

        assert_eq!(check.len(), 0);
        assert!(check.insert(Arc::new(manual0.clone())));
        assert_eq!(check.len(), 1);
        assert!(!check.insert(Arc::new(manual0)));
        assert_eq!(check.len(), 1);

        assert!(check.insert(Arc::new(kick0)));
        assert_eq!(check.len(), 2);
    }

    /// Test remove and remove_by_name on a health check
    #[test]
    fn test_health_check_remove() {
        let check = HealthCheck::new("test");
        let manual0 = Manual::new("test_probe0", true);
        let manual1 = Manual::new("test_probe1", true);

        assert_eq!(check.len(), 0);
        assert!(!check.remove(&manual0));
        assert_eq!(check.len(), 0);

        check.insert(Arc::new(manual0.clone()));
        check.insert(Arc::new(manual1.clone()));
        assert_eq!(check.len(), 2);

        assert!(check.remove(&manual0));
        assert_eq!(check.len(), 1);
        assert!(!check.remove(&manual0));
        assert_eq!(check.len(), 1);

        assert!(check.remove_by_name("test_probe1"));
        assert_eq!(check.len(), 0);
    }

    #[cfg_attr(miri, ignore)]
    #[tokio::test]
    async fn test_health_check_check() {
        let check = HealthCheck::new("test");
        let manual0 = Manual::new("test_probe0", true);
        let manual1 = Manual::new("test_probe1", true);

        let replies = check.check(SystemTime::now()).await;
        assert!(replies.valid);
        assert!(replies.details.is_none());

        let replies = check.check_verbose(SystemTime::now()).await;
        assert!(replies.valid);
        assert_eq!(replies.details.unwrap().len(), 0);

        assert!(check.insert(Arc::new(manual0.clone())));
        assert!(check.insert(Arc::new(manual1.clone())));

        let replies = check.check(SystemTime::now()).await;
        assert!(replies.valid);
        assert!(replies.details.is_none());

        let replies = check.check_verbose(SystemTime::now()).await;
        assert!(replies.valid);
        assert_eq!(replies.details.unwrap().len(), 2);

        manual0.disable();
        let replies = check.check(SystemTime::now()).await;
        assert!(!replies.valid);
    }

    #[tokio::test]
    #[cfg_attr(miri, ignore)]
    async fn test_health_check_check_verbose() {
        let check = HealthCheck::new("test");
        let manual0 = Manual::new("test_probe0", true);
        let manual1 = Manual::new("test_probe1", true);

        assert!(check.insert(Arc::new(manual1)));
        assert!(check.insert(Arc::new(manual0)));

        let replies = check.check_verbose(SystemTime::now()).await;
        let details = replies.details.as_ref().unwrap();
        assert_eq!(details.len(), 2);
        assert_eq!(details[0].name, "test_probe0");
        assert_eq!(details[1].name, "test_probe1");
        assert!(details[0].error.is_none());
        assert!(details[0].cached.is_none());
    }

    #[derive(Debug)]
    struct SlowProbe {
        name: String,
        delay: Duration,
    }

    #[async_trait]
    impl AsyncHealthProbe for SlowProbe {
        fn name(&self) -> &str {
            &self.name
        }

        async fn check(&self, _time: SystemTime) -> Result<bool, HamsError> {
            tokio::time::sleep(self.delay).await;
            Ok(true)
        }
    }

    /// Prove that check() snapshots and drops the registry lock before awaiting slow probes,
    /// so concurrent insert/remove_by_name calls do not block behind in-flight probe I/O.
    #[tokio::test]
    #[cfg_attr(miri, ignore)]
    async fn test_check_releases_lock_before_await() {
        let check = HealthCheck::new("concurrent");
        check.insert(Arc::new(SlowProbe {
            name: "slow".to_string(),
            delay: Duration::from_millis(150),
        }));

        let check_bg = check.clone();
        let handle = tokio::spawn(async move { check_bg.check(SystemTime::now()).await });

        // Yield once so check() has entered the slow sleep
        tokio::time::sleep(Duration::from_millis(20)).await;

        let op_start = Instant::now();
        assert!(check.insert(Arc::new(Manual::new("fast", true))));
        assert!(check.remove_by_name("fast"));
        let op_elapsed = op_start.elapsed();
        assert!(
            op_elapsed < Duration::from_millis(50),
            "insert/remove blocked behind in-flight check(): {op_elapsed:?}"
        );

        let res = handle.await.unwrap();
        assert!(res.valid);
    }

    #[tokio::test]
    #[cfg_attr(miri, ignore)]
    async fn test_per_probe_timeout_records_timeout_outcome_and_error() {
        let check = HealthCheck::new("ready");
        assert!(check.insert_with_policy(
            Arc::new(SlowProbe {
                name: "slow_dep".to_string(),
                delay: Duration::from_millis(200),
            }),
            ProbePolicy::from_millis(30, 0),
        ));

        let res = check.check_verbose(SystemTime::now()).await;
        assert!(!res.valid);
        let details = res.details.unwrap();
        assert_eq!(details.len(), 1);
        assert_eq!(details[0].name, "slow_dep");
        assert!(!details[0].valid);
        assert!(details[0].duration_ms >= 20.0);
        assert!(
            details[0]
                .error
                .as_deref()
                .unwrap_or("")
                .contains("timed out after 30ms"),
            "unexpected timeout detail: {:?}",
            details[0].error
        );
        assert_eq!(details[0].cached, None);

        let snaps = check.metric_snapshots();
        assert_eq!(snaps.len(), 1);
        assert_eq!(snaps[0].checks_timeout, 1);
        assert!(!snaps[0].last_valid);
    }

    #[derive(Debug)]
    struct CountingProbe {
        name: String,
        calls: AtomicUsize,
        healthy: AtomicBool,
        delay: Duration,
    }

    #[async_trait]
    impl AsyncHealthProbe for CountingProbe {
        fn name(&self) -> &str {
            &self.name
        }

        async fn check(&self, _time: SystemTime) -> Result<bool, HamsError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            if !self.delay.is_zero() {
                tokio::time::sleep(self.delay).await;
            }
            if self.healthy.load(Ordering::SeqCst) {
                Ok(true)
            } else {
                Err(HamsError::Message("upstream down".to_string()))
            }
        }
    }

    #[tokio::test]
    #[cfg_attr(miri, ignore)]
    async fn test_ttl_cache_single_flight_and_negative_caching() {
        let check = HealthCheck::new("ready");
        let probe = Arc::new(CountingProbe {
            name: "cached_dep".to_string(),
            calls: AtomicUsize::new(0),
            healthy: AtomicBool::new(true),
            delay: Duration::from_millis(40),
        });

        assert!(check.insert_with_policy(probe.clone(), ProbePolicy::from_millis(0, 150)));

        // 8 concurrent scrapes coalesce to 1 live evaluation
        let handles: Vec<_> = (0..8)
            .map(|_| {
                let c = check.clone();
                tokio::spawn(async move { c.check_verbose(SystemTime::now()).await })
            })
            .collect();
        let results = join_all(handles).await;

        assert_eq!(probe.calls.load(Ordering::SeqCst), 1);
        let mut misses = 0;
        let mut hits = 0;
        for joined in results {
            let r = joined.unwrap();
            assert!(r.valid);
            let detail = &r.details.unwrap()[0];
            match detail.cached {
                Some(false) => misses += 1,
                Some(true) => hits += 1,
                other => panic!("expected Some(bool), got {other:?}"),
            }
        }
        assert_eq!(misses, 1);
        assert_eq!(hits, 7);

        let snaps = check.metric_snapshots();
        assert_eq!(snaps[0].checks_pass, 1);
        assert_eq!(snaps[0].cache_hits, 7);

        // Wait past TTL and flip probe to failing -> negative result + error cached for TTL window
        tokio::time::sleep(Duration::from_millis(180)).await;
        probe.healthy.store(false, Ordering::SeqCst);

        let fail_miss = check.check_verbose(SystemTime::now()).await;
        assert!(!fail_miss.valid);
        assert_eq!(probe.calls.load(Ordering::SeqCst), 2);
        let d_miss = &fail_miss.details.unwrap()[0];
        assert_eq!(d_miss.cached, Some(false));
        assert_eq!(d_miss.error.as_deref(), Some("upstream down"));

        // Immediate subsequent call must serve negative cache without invoking probe
        let fail_hit = check.check_verbose(SystemTime::now()).await;
        assert!(!fail_hit.valid);
        assert_eq!(probe.calls.load(Ordering::SeqCst), 2);
        let d_hit = &fail_hit.details.unwrap()[0];
        assert_eq!(d_hit.cached, Some(true));
        assert_eq!(d_hit.error.as_deref(), Some("upstream down"));

        // Removing the probe clears its metric snapshots
        assert!(check.remove_by_name("cached_dep"));
        assert!(check.metric_snapshots().is_empty());
    }
}
