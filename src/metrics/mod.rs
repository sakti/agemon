mod cpu;
mod disk;
mod memory;
mod network;
mod process;
#[cfg(target_os = "linux")]
mod procfs;
mod system;
mod temperature;

use std::time::{Duration, Instant};

use prometheus_remote_write::{LABEL_NAME, Label, Sample, TimeSeries};
use sysinfo::{
    Components, Disks, MINIMUM_CPU_UPDATE_INTERVAL, MemoryRefreshKind, Networks,
    ProcessRefreshKind, System, UpdateKind,
};

/// Accumulates timeseries for one collection cycle, stamping every metric
/// with the shared timestamp and hostname labels.
pub struct MetricSink<'a> {
    timestamp: i64,
    hostname: &'a str,
    series: Vec<TimeSeries>,
}

impl<'a> MetricSink<'a> {
    pub fn new(timestamp: i64, hostname: &'a str) -> Self {
        Self {
            timestamp,
            hostname,
            series: Vec::new(),
        }
    }

    pub fn record(&mut self, name: &str, value: f64) {
        self.record_with(name, value, &[]);
    }

    pub fn record_with(&mut self, name: &str, value: f64, extra: &[(&str, &str)]) {
        let mut labels = Vec::with_capacity(2 + extra.len());
        labels.push(Label {
            name: LABEL_NAME.to_string(),
            value: name.to_string(),
        });
        labels.push(Label {
            name: "hostname".to_string(),
            value: self.hostname.to_string(),
        });
        for (k, v) in extra {
            labels.push(Label {
                name: (*k).to_string(),
                value: (*v).to_string(),
            });
        }
        // Prometheus Remote Write requires label names to be sorted lexicographically
        // with no duplicates.
        labels.sort_unstable_by(|a, b| a.name.cmp(&b.name));
        labels.dedup_by(|a, b| a.name == b.name);
        self.series.push(TimeSeries {
            labels,
            samples: vec![Sample {
                value,
                timestamp: self.timestamp,
            }],
        });
    }

    /// Unwraps the read of a metric source and records whether it succeeded in
    /// `agemon_source_success{source}`, so a failing source is visible without the logs.
    #[cfg(target_os = "linux")]
    pub fn record_source<T, E: std::fmt::Display>(
        &mut self,
        source: &str,
        result: Result<T, E>,
    ) -> Option<T> {
        let value = result
            .inspect_err(|err| tracing::debug!("failed to read {source}: {err}"))
            .ok();
        self.record_with(
            "agemon_source_success",
            if value.is_some() { 1.0 } else { 0.0 },
            &[("source", source)],
        );
        value
    }

    pub fn into_series(self) -> Vec<TimeSeries> {
        self.series
    }
}

/// Collects host metrics, retaining the source handles and refresh timing across samples.
pub struct MetricsCollector {
    sys: System,
    disks: Disks,
    networks: Networks,
    components: Components,
    last_refresh: Instant,
}

impl MetricsCollector {
    /// Creates the handles and performs the initial refresh. Blocks for
    /// `MINIMUM_CPU_UPDATE_INTERVAL` so the first collection's CPU usage is
    /// computed over a valid window instead of reading as 0.
    pub fn new() -> Result<Self, sysinfo::Error> {
        let mut sys = System::new()?;
        sys.refresh_memory_specifics(MemoryRefreshKind::everything());
        sys.refresh_cpu_usage();
        sys.refresh_processes_specifics(
            sysinfo::ProcessesToUpdate::All,
            true,
            ProcessRefreshKind::nothing().with_disk_usage().with_cpu(),
        );
        let last_refresh = Instant::now();
        let sources = Self {
            sys,
            disks: Disks::new_with_refreshed_list()?,
            networks: Networks::new_with_refreshed_list()?,
            components: Components::new_with_refreshed_list()?,
            last_refresh,
        };
        std::thread::sleep(MINIMUM_CPU_UPDATE_INTERVAL.saturating_sub(last_refresh.elapsed()));
        Ok(sources)
    }

    /// Refreshes all handles and returns the time elapsed since the previous refresh.
    fn refresh(&mut self, top_processes: usize) -> Duration {
        self.sys
            .refresh_memory_specifics(MemoryRefreshKind::everything());
        self.sys.refresh_cpu_usage();
        let mut proc_kind = ProcessRefreshKind::nothing().with_disk_usage();
        if top_processes > 0 {
            proc_kind = proc_kind
                .with_cpu()
                .with_memory()
                // Read once per process: names the process when its name is a
                // generic thread name (see `process::label_name`).
                .with_exe(UpdateKind::OnlyIfNotSet);
        }
        self.sys
            .refresh_processes_specifics(sysinfo::ProcessesToUpdate::All, true, proc_kind);
        self.disks.refresh(true);
        self.networks.refresh(true);
        self.components.refresh(true);

        let now = Instant::now();
        let elapsed = now.duration_since(self.last_refresh);
        self.last_refresh = now;
        elapsed
    }

    pub fn collect_into(&mut self, top_processes: usize, sink: &mut MetricSink) {
        let elapsed = self.refresh(top_processes);

        cpu::collect(&self.sys, sink);
        memory::collect(&self.sys, sink);
        disk::collect(&self.disks, sink);
        disk::collect_io(&self.sys, elapsed, sink);
        #[cfg(target_os = "linux")]
        disk::collect_diskstats(sink);
        network::collect(&self.networks, sink);
        temperature::collect(&self.components, sink);
        system::collect(sink);
        #[cfg(target_os = "linux")]
        procfs::collect(sink);

        if top_processes > 0 {
            process::collect(&self.sys, top_processes, sink);
        }
    }

    #[cfg(test)]
    pub fn collect(&mut self, hostname: &str, top_processes: usize) -> Vec<TimeSeries> {
        let mut sink = MetricSink::new(current_timestamp_millis(), hostname);
        self.collect_into(top_processes, &mut sink);
        sink.into_series()
    }
}

pub fn current_timestamp_millis() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}

#[cfg(test)]
pub fn find_metric<'a>(timeseries: &'a [TimeSeries], name: &str) -> Vec<&'a TimeSeries> {
    timeseries
        .iter()
        .filter(|ts| {
            ts.labels
                .iter()
                .any(|l| l.name == LABEL_NAME && l.value == name)
        })
        .collect()
}

#[cfg(test)]
pub fn get_label_value<'a>(ts: &'a TimeSeries, label_name: &str) -> Option<&'a str> {
    ts.labels
        .iter()
        .find(|l| l.name == label_name)
        .map(|l| l.value.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_record_adds_name_and_hostname_labels() {
        let mut sink = MetricSink::new(1000, "testhost");
        sink.record("agemon_test_metric", 42.0);
        let series = sink.into_series();

        assert_eq!(series.len(), 1);
        let ts = &series[0];
        assert_eq!(ts.labels.len(), 2);
        assert_eq!(get_label_value(ts, "hostname"), Some("testhost"));
        assert_eq!(get_label_value(ts, LABEL_NAME), Some("agemon_test_metric"));
        assert_eq!(ts.samples.len(), 1);
        assert_eq!(ts.samples[0].value, 42.0);
        assert_eq!(ts.samples[0].timestamp, 1000);
    }

    #[test]
    fn test_record_with_extra_labels() {
        let mut sink = MetricSink::new(2000, "testhost");
        sink.record_with(
            "agemon_test_metric",
            99.5,
            &[("env", "prod"), ("region", "us-east")],
        );
        let series = sink.into_series();

        let ts = &series[0];
        assert_eq!(ts.labels.len(), 4);
        assert_eq!(get_label_value(ts, "hostname"), Some("testhost"));
        assert_eq!(get_label_value(ts, LABEL_NAME), Some("agemon_test_metric"));
        assert_eq!(get_label_value(ts, "env"), Some("prod"));
        assert_eq!(get_label_value(ts, "region"), Some("us-east"));
        assert_eq!(ts.samples[0].value, 99.5);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn test_record_source_reports_success_and_failure() {
        let mut sink = MetricSink::new(1000, "testhost");
        assert_eq!(sink.record_source("/ok", Ok::<_, String>(7)), Some(7));
        assert_eq!(
            sink.record_source("/bad", Err::<u8, _>("boom".to_string())),
            None
        );
        let series = sink.into_series();

        let success = find_metric(&series, "agemon_source_success");
        assert_eq!(success.len(), 2);
        assert_eq!(get_label_value(success[0], "source"), Some("/ok"));
        assert_eq!(success[0].samples[0].value, 1.0);
        assert_eq!(get_label_value(success[1], "source"), Some("/bad"));
        assert_eq!(success[1].samples[0].value, 0.0);
    }

    #[test]
    fn test_record_with_empty_extra_labels() {
        let mut sink = MetricSink::new(1000, "host");
        sink.record_with("agemon_test", 1.0, &[]);
        let series = sink.into_series();
        assert_eq!(series[0].labels.len(), 2);
    }

    #[test]
    fn test_collect_metrics_returns_nonempty() {
        let mut collector = MetricsCollector::new().unwrap();
        let timeseries = collector.collect("testhost", 10);
        assert!(!timeseries.is_empty());
    }

    #[test]
    fn test_collect_metrics_all_have_hostname() {
        let mut collector = MetricsCollector::new().unwrap();
        let timeseries = collector.collect("testhost", 0);
        for ts in &timeseries {
            assert!(
                ts.labels.iter().any(|l| l.name == "hostname"),
                "missing hostname label on metric: {:?}",
                ts.labels
            );
        }
    }

    #[test]
    fn test_collect_metrics_all_have_name() {
        let mut collector = MetricsCollector::new().unwrap();
        let timeseries = collector.collect("testhost", 0);
        for ts in &timeseries {
            assert!(
                ts.labels.iter().any(|l| l.name == LABEL_NAME),
                "missing __name__ label on metric: {:?}",
                ts.labels
            );
        }
    }

    #[test]
    fn test_collect_metrics_with_processes_disabled() {
        let mut collector = MetricsCollector::new().unwrap();
        let timeseries = collector.collect("testhost", 0);
        let process_metrics = find_metric(&timeseries, "agemon_process_cpu_usage_percent");
        assert!(process_metrics.is_empty());
    }

    #[test]
    fn test_record_with_sorts_and_deduplicates_labels() {
        let mut sink = MetricSink::new(1000, "testhost");
        sink.record_with(
            "agemon_test",
            1.0,
            &[("z_label", "1"), ("a_label", "2"), ("a_label", "dup")],
        );
        let series = sink.into_series();
        let names: Vec<_> = series[0].labels.iter().map(|l| l.name.as_str()).collect();
        assert_eq!(names, ["__name__", "a_label", "hostname", "z_label"]);
    }

    #[test]
    fn test_collect_metrics_have_sorted_unique_labels() {
        let mut collector = MetricsCollector::new().unwrap();
        let timeseries = collector.collect("testhost", 5);
        for ts in &timeseries {
            let names: Vec<_> = ts.labels.iter().map(|l| l.name.as_str()).collect();
            for pair in names.windows(2) {
                assert!(pair[0] < pair[1], "labels not strictly sorted: {:?}", names);
            }
        }
    }
}
