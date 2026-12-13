use std::{
    collections::{HashMap, hash_map::Entry},
    sync::{Arc, RwLock},
    time::SystemTime,
};

use futures::future::join_all;
use serde::Serialize;

use crate::probe::{AsyncHealthProbe, HealthProbeResult};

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

/// Represent a health check tier (`alive`, `ready`, `startup`, `preflights`, or `shutdowns`)
/// collecting [`AsyncHealthProbe`] entries keyed by unique probe name.
#[derive(Debug, Clone)]
pub struct HealthCheck {
    /// Tier name reported in HTTP health replies
    pub name: String,
    pub(crate) probes: Arc<RwLock<HashMap<String, Arc<dyn AsyncHealthProbe>>>>,
}

impl HealthCheck {
    /// Create a new [`HealthCheck`] tier with a name.
    pub fn new<S: Into<String>>(name: S) -> Self {
        Self {
            name: name.into(),
            probes: Arc::new(RwLock::new(HashMap::new())),
        }
    }

    /// Insert a probe into the [`HealthCheck`]. Rejects duplicate probe names without overwriting.
    pub(crate) fn insert(&self, probe: Arc<dyn AsyncHealthProbe>) -> bool {
        let mut guard = self.probes.write().unwrap_or_else(|e| e.into_inner());
        match guard.entry(probe.name().to_string()) {
            Entry::Vacant(entry) => {
                entry.insert(probe);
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
        let snapshot: Vec<Arc<dyn AsyncHealthProbe>> = {
            let guard = self.probes.read().unwrap_or_else(|e| e.into_inner());
            guard.values().cloned().collect()
        };

        let futures = snapshot
            .iter()
            .map(|probe| async move { probe.check(time).await.unwrap_or(false) });

        let valids = join_all(futures).await;
        let valid = valids.into_iter().all(|ok| ok);

        HealthCheckResult {
            name: self.name.clone(),
            valid,
            details: None,
        }
    }

    /// Check the health of the [`HealthCheck`] and return per-probe [`HealthProbeResult`] details.
    pub async fn check_verbose(&self, time: SystemTime) -> HealthCheckResult {
        let snapshot: Vec<Arc<dyn AsyncHealthProbe>> = {
            let guard = self.probes.read().unwrap_or_else(|e| e.into_inner());
            guard.values().cloned().collect()
        };

        let futures = snapshot.iter().map(|probe| async move {
            HealthProbeResult {
                name: probe.name().to_string(),
                valid: probe.check(time).await.unwrap_or(false),
            }
        });

        let checks = join_all(futures).await;

        HealthCheckResult {
            name: self.name.clone(),
            valid: checks.iter().all(|check| check.valid),
            details: Some(checks),
        }
    }

    #[cfg(test)]
    pub(super) fn len(&self) -> usize {
        self.probes.read().unwrap_or_else(|e| e.into_inner()).len()
    }
}

#[cfg(test)]
mod tests {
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

        assert!(check.insert(Arc::new(manual0)));
        assert!(check.insert(Arc::new(manual1)));

        let replies = check.check_verbose(SystemTime::now()).await;
        assert_eq!(replies.details.as_ref().unwrap().len(), 2);
        let names = replies
            .details
            .as_ref()
            .unwrap()
            .iter()
            .map(|probe| probe.name.clone())
            .collect::<Vec<String>>();
        assert!(names.contains(&"test_probe0".to_string()));
        assert!(names.contains(&"test_probe1".to_string()));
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
}
