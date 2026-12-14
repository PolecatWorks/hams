//! Built-in Prometheus 0.0.4 metrics tracking and exposition formatting for HaMS probes,
//! drain state, and secret watchers backed by the [`prometheus`] crate.

use std::time::Duration;

use prometheus::{
    GaugeVec, Histogram, HistogramOpts, IntCounterVec, IntGauge, IntGaugeVec, Opts, Registry,
    TextEncoder,
    core::{Collector, Desc, Metric},
    proto::{LabelPair, MetricFamily, MetricType},
};

use crate::{error::HamsError, watcher::WatcherMetricsSnapshot};

/// Histogram upper bounds (seconds) matching standard Prometheus HTTP/probe latency buckets.
pub(crate) const PROBE_DURATION_BUCKETS: [f64; 11] = [
    0.001, 0.005, 0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 1.0, 2.5, 5.0,
];

const PROBE_DURATION_NAME: &str = "hams_probe_duration_seconds";
const PROBE_DURATION_HELP: &str = "Histogram of live probe evaluation latency in seconds";

/// Classification of a single live probe evaluation outcome.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ProbeOutcome {
    Pass,
    Fail,
    Error,
    Timeout,
}

/// Per-probe telemetry accumulated on each live check and cache hit.
#[derive(Debug, Clone)]
pub(crate) struct ProbeMetrics {
    evaluated: bool,
    last_valid: bool,
    last_duration_secs: f64,
    checks_pass: u64,
    checks_fail: u64,
    checks_error: u64,
    checks_timeout: u64,
    cache_enabled: bool,
    cache_hits: u64,
    duration_histogram: Histogram,
}

impl ProbeMetrics {
    pub(crate) fn new(cache_enabled: bool) -> Self {
        let duration_histogram = Histogram::with_opts(
            HistogramOpts::new(PROBE_DURATION_NAME, PROBE_DURATION_HELP)
                .buckets(PROBE_DURATION_BUCKETS.to_vec()),
        )
        .expect("static hams_probe_duration_seconds histogram options must be valid");
        Self {
            evaluated: false,
            last_valid: false,
            last_duration_secs: 0.0,
            checks_pass: 0,
            checks_fail: 0,
            checks_error: 0,
            checks_timeout: 0,
            cache_enabled,
            cache_hits: 0,
            duration_histogram,
        }
    }

    pub(crate) fn record_live(&mut self, valid: bool, outcome: ProbeOutcome, duration: Duration) {
        self.evaluated = true;
        self.last_valid = valid;
        let secs = duration.as_secs_f64();
        self.last_duration_secs = secs;

        match outcome {
            ProbeOutcome::Pass => self.checks_pass += 1,
            ProbeOutcome::Fail => self.checks_fail += 1,
            ProbeOutcome::Error => self.checks_error += 1,
            ProbeOutcome::Timeout => self.checks_timeout += 1,
        }

        self.duration_histogram.observe(secs);
    }

    pub(crate) fn record_cache_hit(&mut self) {
        self.cache_hits += 1;
    }

    pub(crate) fn snapshot(&self, tier: &str, probe: &str) -> Option<ProbeMetricSnapshot> {
        if !self.evaluated {
            return None;
        }
        let mut histogram_metric = self.duration_histogram.metric();
        let mut probe_label = LabelPair::default();
        probe_label.set_name("probe".to_string());
        probe_label.set_value(probe.to_string());

        let mut tier_label = LabelPair::default();
        tier_label.set_name("tier".to_string());
        tier_label.set_value(tier.to_string());

        let mut labels = vec![probe_label, tier_label];
        labels.sort();
        histogram_metric.set_label(labels);

        Some(ProbeMetricSnapshot {
            tier: tier.to_string(),
            probe: probe.to_string(),
            last_valid: self.last_valid,
            last_duration_secs: self.last_duration_secs,
            checks_pass: self.checks_pass,
            checks_fail: self.checks_fail,
            checks_error: self.checks_error,
            checks_timeout: self.checks_timeout,
            cache_enabled: self.cache_enabled,
            cache_hits: self.cache_hits,
            histogram_metric,
        })
    }
}

/// Point-in-time snapshot of a single evaluated probe's telemetry.
#[derive(Debug, Clone)]
pub(crate) struct ProbeMetricSnapshot {
    pub tier: String,
    pub probe: String,
    pub last_valid: bool,
    pub last_duration_secs: f64,
    pub checks_pass: u64,
    pub checks_fail: u64,
    pub checks_error: u64,
    pub checks_timeout: u64,
    pub cache_enabled: bool,
    pub cache_hits: u64,
    pub histogram_metric: prometheus::proto::Metric,
}

/// Collector bridging snapshotted per-probe [`prometheus::Histogram`] metrics into a [`Registry`].
struct ProbeDurationCollector {
    desc: Desc,
    metrics: Vec<prometheus::proto::Metric>,
}

impl ProbeDurationCollector {
    fn new(snapshots: &[ProbeMetricSnapshot]) -> Result<Self, prometheus::Error> {
        let desc = Desc::new(
            PROBE_DURATION_NAME.to_string(),
            PROBE_DURATION_HELP.to_string(),
            vec!["tier".to_string(), "probe".to_string()],
            std::collections::HashMap::new(),
        )?;
        let metrics = snapshots
            .iter()
            .map(|snap| snap.histogram_metric.clone())
            .collect();
        Ok(Self { desc, metrics })
    }
}

impl Collector for ProbeDurationCollector {
    fn desc(&self) -> Vec<&Desc> {
        vec![&self.desc]
    }

    fn collect(&self) -> Vec<MetricFamily> {
        let mut family = MetricFamily::default();
        family.set_name(PROBE_DURATION_NAME.to_string());
        family.set_help(PROBE_DURATION_HELP.to_string());
        family.set_field_type(MetricType::HISTOGRAM);
        family.set_metric(self.metrics.clone());
        vec![family]
    }
}

/// Format HaMS built-in drain, probe, and secret watcher metrics in Prometheus 0.0.4 text
/// exposition format using [`prometheus::Registry`] and [`prometheus::TextEncoder`].
pub(crate) fn format_prometheus_metrics(
    draining: bool,
    snapshots: &[ProbeMetricSnapshot],
    watcher_snapshots: &[WatcherMetricsSnapshot],
) -> Result<String, HamsError> {
    let registry = Registry::new();

    let draining_gauge = IntGauge::new(
        "hams_draining",
        "Whether HaMS is currently in graceful traffic-drain state (1 = draining, 0 = active)",
    )?;
    draining_gauge.set(i64::from(draining));
    registry.register(Box::new(draining_gauge))?;

    if !snapshots.is_empty() {
        let probe_status = IntGaugeVec::new(
            Opts::new(
                "hams_probe_status",
                "Latest health check status per probe (1 = healthy, 0 = unhealthy)",
            ),
            &["tier", "probe"],
        )?;
        let probe_checks = IntCounterVec::new(
            Opts::new(
                "hams_probe_checks_total",
                "Total live probe evaluations by tier, probe, and outcome",
            ),
            &["tier", "probe", "result"],
        )?;
        let probe_cache_hits = IntCounterVec::new(
            Opts::new(
                "hams_probe_cache_hits_total",
                "Total probe checks served from TTL cache without invoking the probe",
            ),
            &["tier", "probe"],
        )?;
        let probe_last_duration = GaugeVec::new(
            Opts::new(
                "hams_probe_last_duration_seconds",
                "Duration in seconds of the most recent live probe evaluation",
            ),
            &["tier", "probe"],
        )?;

        for snap in snapshots {
            probe_status
                .get_metric_with_label_values(&[snap.tier.as_str(), snap.probe.as_str()])?
                .set(i64::from(snap.last_valid));

            for (result_label, count) in [
                ("pass", snap.checks_pass),
                ("fail", snap.checks_fail),
                ("error", snap.checks_error),
                ("timeout", snap.checks_timeout),
            ] {
                if count > 0 {
                    probe_checks
                        .get_metric_with_label_values(&[
                            snap.tier.as_str(),
                            snap.probe.as_str(),
                            result_label,
                        ])?
                        .inc_by(count);
                }
            }

            if snap.cache_enabled || snap.cache_hits > 0 {
                probe_cache_hits
                    .get_metric_with_label_values(&[snap.tier.as_str(), snap.probe.as_str()])?
                    .inc_by(snap.cache_hits);
            }

            probe_last_duration
                .get_metric_with_label_values(&[snap.tier.as_str(), snap.probe.as_str()])?
                .set(snap.last_duration_secs);
        }

        registry.register(Box::new(probe_status))?;
        registry.register(Box::new(probe_checks))?;
        registry.register(Box::new(probe_cache_hits))?;
        registry.register(Box::new(probe_last_duration))?;
        registry.register(Box::new(ProbeDurationCollector::new(snapshots)?))?;
    }

    if !watcher_snapshots.is_empty() {
        crate::watcher::register_watcher_metrics(&registry, watcher_snapshots)?;
    }

    let families = registry.gather();
    Ok(TextEncoder::new().encode_to_string(&families)?)
}

/// Merge HaMS built-in Prometheus text with optional host callback output using clean newline separation.
pub(crate) fn merge_prometheus_metrics(builtin: &str, host: Option<&str>) -> String {
    let mut out = String::from(builtin);
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
    if let Some(host_metrics) = host
        && !host_metrics.is_empty()
    {
        out.push_str(host_metrics);
        if !host_metrics.ends_with('\n') {
            out.push('\n');
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_format_empty_snapshots_only_emits_draining() {
        let active = format_prometheus_metrics(false, &[], &[]).unwrap();
        assert!(active.contains("# TYPE hams_draining gauge\nhams_draining 0\n"));
        assert!(!active.contains("hams_probe_status"));

        let draining = format_prometheus_metrics(true, &[], &[]).unwrap();
        assert!(draining.contains("hams_draining 1\n"));
    }

    #[test]
    fn test_probe_metrics_histogram_buckets_and_sorted_output() {
        let mut m_ready = ProbeMetrics::new(true);
        m_ready.record_live(true, ProbeOutcome::Pass, Duration::from_millis(2));
        m_ready.record_live(false, ProbeOutcome::Timeout, Duration::from_millis(75));
        m_ready.record_cache_hit();
        m_ready.record_cache_hit();

        let mut m_alive = ProbeMetrics::new(false);
        m_alive.record_live(true, ProbeOutcome::Pass, Duration::from_micros(200));

        let snap_ready = m_ready.snapshot("ready", "db\"1").unwrap();
        let snap_alive = m_alive.snapshot("alive", "mem\\check").unwrap();

        let text = format_prometheus_metrics(false, &[snap_ready, snap_alive], &[]).unwrap();

        assert!(text.contains("hams_probe_status{probe=\"mem\\\\check\",tier=\"alive\"} 1\n"));
        assert!(text.contains("hams_probe_status{probe=\"db\\\"1\",tier=\"ready\"} 0\n"));

        assert!(text.contains(
            "hams_probe_checks_total{probe=\"db\\\"1\",result=\"pass\",tier=\"ready\"} 1\n"
        ));
        assert!(text.contains(
            "hams_probe_checks_total{probe=\"db\\\"1\",result=\"timeout\",tier=\"ready\"} 1\n"
        ));
        assert!(!text.contains("result=\"fail\""));
        assert!(text.contains("hams_probe_cache_hits_total{probe=\"db\\\"1\",tier=\"ready\"} 2\n"));

        // 2ms fits in >=0.005; 75ms fits in >=0.1 -> cumulative buckets: 0.001=0, 0.005=1, 0.05=1, 0.1=2, +Inf=2
        assert!(text.contains(
            "hams_probe_duration_seconds_bucket{probe=\"db\\\"1\",tier=\"ready\",le=\"0.001\"} 0\n"
        ));
        assert!(text.contains(
            "hams_probe_duration_seconds_bucket{probe=\"db\\\"1\",tier=\"ready\",le=\"0.005\"} 1\n"
        ));
        assert!(text.contains(
            "hams_probe_duration_seconds_bucket{probe=\"db\\\"1\",tier=\"ready\",le=\"0.05\"} 1\n"
        ));
        assert!(text.contains(
            "hams_probe_duration_seconds_bucket{probe=\"db\\\"1\",tier=\"ready\",le=\"0.1\"} 2\n"
        ));
        assert!(text.contains(
            "hams_probe_duration_seconds_bucket{probe=\"db\\\"1\",tier=\"ready\",le=\"+Inf\"} 2\n"
        ));
        assert!(
            text.contains(
                "hams_probe_duration_seconds_count{probe=\"db\\\"1\",tier=\"ready\"} 2\n"
            )
        );
        assert!(text.ends_with('\n'));
    }

    #[test]
    fn test_merge_prometheus_metrics_cases() {
        let builtin = "# TYPE hams_draining gauge\nhams_draining 0\n";
        assert_eq!(merge_prometheus_metrics(builtin, None), builtin);
        assert_eq!(merge_prometheus_metrics(builtin, Some("")), builtin);
        assert_eq!(
            merge_prometheus_metrics(builtin, Some("host_up 1")),
            format!("{builtin}host_up 1\n")
        );
        assert_eq!(
            merge_prometheus_metrics(builtin, Some("host_up 1\n")),
            format!("{builtin}host_up 1\n")
        );
    }
}
