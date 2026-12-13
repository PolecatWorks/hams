//! Built-in Prometheus 0.0.4 metrics tracking and exposition formatting for HaMS probes and drain state.

use std::fmt::Write;
use std::time::Duration;

/// Histogram upper bounds (seconds) matching standard Prometheus HTTP/probe latency buckets.
pub(crate) const PROBE_DURATION_BUCKETS: [f64; 11] = [
    0.001, 0.005, 0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 1.0, 2.5, 5.0,
];

/// Canonical Prometheus `le` label strings aligned 1:1 with [`PROBE_DURATION_BUCKETS`].
pub(crate) const PROBE_DURATION_BUCKET_LABELS: [&str; 11] = [
    "0.001", "0.005", "0.01", "0.025", "0.05", "0.1", "0.25", "0.5", "1", "2.5", "5",
];

/// Classification of a single live probe evaluation outcome.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ProbeOutcome {
    Pass,
    Fail,
    Error,
    Timeout,
}

/// Per-probe telemetry accumulated on each live check and cache hit.
#[derive(Debug, Default, Clone)]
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
    bucket_counts: [u64; 11],
    duration_sum_secs: f64,
    duration_count: u64,
}

impl ProbeMetrics {
    pub(crate) fn new(cache_enabled: bool) -> Self {
        Self {
            cache_enabled,
            ..Self::default()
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

        for (i, &le) in PROBE_DURATION_BUCKETS.iter().enumerate() {
            if secs <= le {
                self.bucket_counts[i] += 1;
            }
        }
        self.duration_sum_secs += secs;
        self.duration_count += 1;
    }

    pub(crate) fn record_cache_hit(&mut self) {
        self.cache_hits += 1;
    }

    pub(crate) fn snapshot(&self, tier: &str, probe: &str) -> Option<ProbeMetricSnapshot> {
        if !self.evaluated {
            return None;
        }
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
            bucket_counts: self.bucket_counts,
            duration_sum_secs: self.duration_sum_secs,
            duration_count: self.duration_count,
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
    pub bucket_counts: [u64; 11],
    pub duration_sum_secs: f64,
    pub duration_count: u64,
}

/// Escape a Prometheus label value per the text exposition format specification.
pub(crate) fn escape_label_value(raw: &str) -> String {
    let mut escaped = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '\\' => escaped.push_str("\\\\"),
            '"' => escaped.push_str("\\\""),
            '\n' => escaped.push_str("\\n"),
            other => escaped.push(other),
        }
    }
    escaped
}

/// Format HaMS built-in drain and probe metrics in Prometheus 0.0.4 text exposition format.
pub(crate) fn format_prometheus_metrics(
    draining: bool,
    snapshots: &[ProbeMetricSnapshot],
) -> String {
    let mut out = String::with_capacity(512 + snapshots.len() * 512);

    let _ = writeln!(
        out,
        "# HELP hams_draining Whether HaMS is currently in graceful traffic-drain state (1 = draining, 0 = active)"
    );
    let _ = writeln!(out, "# TYPE hams_draining gauge");
    let _ = writeln!(out, "hams_draining {}", u8::from(draining));

    if snapshots.is_empty() {
        return out;
    }

    let mut sorted: Vec<&ProbeMetricSnapshot> = snapshots.iter().collect();
    sorted.sort_by(|a, b| (&a.tier, &a.probe).cmp(&(&b.tier, &b.probe)));

    let _ = writeln!(
        out,
        "# HELP hams_probe_status Latest health check status per probe (1 = healthy, 0 = unhealthy)"
    );
    let _ = writeln!(out, "# TYPE hams_probe_status gauge");
    for snap in &sorted {
        let tier = escape_label_value(&snap.tier);
        let probe = escape_label_value(&snap.probe);
        let _ = writeln!(
            out,
            "hams_probe_status{{tier=\"{tier}\",probe=\"{probe}\"}} {}",
            u8::from(snap.last_valid)
        );
    }

    let _ = writeln!(
        out,
        "# HELP hams_probe_checks_total Total live probe evaluations by tier, probe, and outcome"
    );
    let _ = writeln!(out, "# TYPE hams_probe_checks_total counter");
    for snap in &sorted {
        let tier = escape_label_value(&snap.tier);
        let probe = escape_label_value(&snap.probe);
        for (result_label, count) in [
            ("pass", snap.checks_pass),
            ("fail", snap.checks_fail),
            ("error", snap.checks_error),
            ("timeout", snap.checks_timeout),
        ] {
            if count > 0 {
                let _ = writeln!(
                    out,
                    "hams_probe_checks_total{{tier=\"{tier}\",probe=\"{probe}\",result=\"{result_label}\"}} {count}"
                );
            }
        }
    }

    if sorted.iter().any(|s| s.cache_enabled || s.cache_hits > 0) {
        let _ = writeln!(
            out,
            "# HELP hams_probe_cache_hits_total Total probe checks served from TTL cache without invoking the probe"
        );
        let _ = writeln!(out, "# TYPE hams_probe_cache_hits_total counter");
        for snap in &sorted {
            if snap.cache_enabled || snap.cache_hits > 0 {
                let tier = escape_label_value(&snap.tier);
                let probe = escape_label_value(&snap.probe);
                let _ = writeln!(
                    out,
                    "hams_probe_cache_hits_total{{tier=\"{tier}\",probe=\"{probe}\"}} {}",
                    snap.cache_hits
                );
            }
        }
    }

    let _ = writeln!(
        out,
        "# HELP hams_probe_duration_seconds Histogram of live probe evaluation latency in seconds"
    );
    let _ = writeln!(out, "# TYPE hams_probe_duration_seconds histogram");
    for snap in &sorted {
        let tier = escape_label_value(&snap.tier);
        let probe = escape_label_value(&snap.probe);
        for (idx, le_label) in PROBE_DURATION_BUCKET_LABELS.iter().enumerate() {
            let _ = writeln!(
                out,
                "hams_probe_duration_seconds_bucket{{tier=\"{tier}\",probe=\"{probe}\",le=\"{le_label}\"}} {}",
                snap.bucket_counts[idx]
            );
        }
        let _ = writeln!(
            out,
            "hams_probe_duration_seconds_bucket{{tier=\"{tier}\",probe=\"{probe}\",le=\"+Inf\"}} {}",
            snap.duration_count
        );
        let _ = writeln!(
            out,
            "hams_probe_duration_seconds_sum{{tier=\"{tier}\",probe=\"{probe}\"}} {:.9}",
            snap.duration_sum_secs
        );
        let _ = writeln!(
            out,
            "hams_probe_duration_seconds_count{{tier=\"{tier}\",probe=\"{probe}\"}} {}",
            snap.duration_count
        );
    }

    let _ = writeln!(
        out,
        "# HELP hams_probe_last_duration_seconds Duration in seconds of the most recent live probe evaluation"
    );
    let _ = writeln!(out, "# TYPE hams_probe_last_duration_seconds gauge");
    for snap in &sorted {
        let tier = escape_label_value(&snap.tier);
        let probe = escape_label_value(&snap.probe);
        let _ = writeln!(
            out,
            "hams_probe_last_duration_seconds{{tier=\"{tier}\",probe=\"{probe}\"}} {:.9}",
            snap.last_duration_secs
        );
    }

    out
}

/// Merge HaMS built-in Prometheus text with optional host callback output using clean newline separation.
pub(crate) fn merge_prometheus_metrics(builtin: &str, host: Option<&str>) -> String {
    let mut out = String::from(builtin);
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
    if let Some(host_metrics) = host {
        if !host_metrics.is_empty() {
            out.push_str(host_metrics);
            if !host_metrics.ends_with('\n') {
                out.push('\n');
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_escape_label_value() {
        assert_eq!(escape_label_value("a\\b\"c\nd"), "a\\\\b\\\"c\\nd");
        assert_eq!(escape_label_value("simple_probe-1"), "simple_probe-1");
    }

    #[test]
    fn test_format_empty_snapshots_only_emits_draining() {
        let active = format_prometheus_metrics(false, &[]);
        assert!(active.contains("# TYPE hams_draining gauge\nhams_draining 0\n"));
        assert!(!active.contains("hams_probe_status"));

        let draining = format_prometheus_metrics(true, &[]);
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

        // Pass unsorted slice; formatter must sort deterministically by (tier, probe).
        let text = format_prometheus_metrics(false, &[snap_ready, snap_alive]);

        let alive_pos = text
            .find("hams_probe_status{tier=\"alive\",probe=\"mem\\\\check\"} 1")
            .unwrap();
        let ready_pos = text
            .find("hams_probe_status{tier=\"ready\",probe=\"db\\\"1\"} 0")
            .unwrap();
        assert!(alive_pos < ready_pos);

        assert!(text.contains(
            "hams_probe_checks_total{tier=\"ready\",probe=\"db\\\"1\",result=\"pass\"} 1\n"
        ));
        assert!(text.contains(
            "hams_probe_checks_total{tier=\"ready\",probe=\"db\\\"1\",result=\"timeout\"} 1\n"
        ));
        assert!(!text.contains("result=\"fail\""));
        assert!(text.contains("hams_probe_cache_hits_total{tier=\"ready\",probe=\"db\\\"1\"} 2\n"));

        // 2ms fits in >=0.005; 75ms fits in >=0.1 -> cumulative buckets: 0.001=0, 0.005=1, 0.05=1, 0.1=2, +Inf=2
        assert!(text.contains(
            "hams_probe_duration_seconds_bucket{tier=\"ready\",probe=\"db\\\"1\",le=\"0.001\"} 0\n"
        ));
        assert!(text.contains(
            "hams_probe_duration_seconds_bucket{tier=\"ready\",probe=\"db\\\"1\",le=\"0.005\"} 1\n"
        ));
        assert!(text.contains(
            "hams_probe_duration_seconds_bucket{tier=\"ready\",probe=\"db\\\"1\",le=\"0.05\"} 1\n"
        ));
        assert!(text.contains(
            "hams_probe_duration_seconds_bucket{tier=\"ready\",probe=\"db\\\"1\",le=\"0.1\"} 2\n"
        ));
        assert!(text.contains(
            "hams_probe_duration_seconds_bucket{tier=\"ready\",probe=\"db\\\"1\",le=\"+Inf\"} 2\n"
        ));
        assert!(
            text.contains(
                "hams_probe_duration_seconds_count{tier=\"ready\",probe=\"db\\\"1\"} 2\n"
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
