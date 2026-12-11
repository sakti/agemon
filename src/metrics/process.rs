use std::{collections::HashMap, path::Path};

use sysinfo::System;

use super::MetricSink;

pub fn collect(sys: &System, top_n: usize, sink: &mut MetricSink) {
    let mut cpu_by_name: HashMap<String, f64> = HashMap::new();
    let mut mem_by_name: HashMap<String, u64> = HashMap::new();

    let mut process_count: u64 = 0;

    // On Linux, sysinfo also lists each thread as its own task entry. Skip those:
    // a process's CPU time already includes its threads, and threads share the
    // parent's address space so they report the same RSS.
    for process in sys
        .processes()
        .values()
        .filter(|p| p.thread_kind().is_none())
    {
        process_count += 1;
        let name = label_name(&process.name().to_string_lossy(), process.exe());
        *cpu_by_name.entry(name.clone()).or_default() += process.cpu_usage() as f64;
        *mem_by_name.entry(name).or_default() += process.memory();
    }

    sink.record("agemon_process_count", process_count as f64);

    record_top_n(
        "agemon_process_cpu_usage_percent",
        cpu_by_name.into_iter().collect(),
        top_n,
        sink,
    );
    record_top_n(
        "agemon_process_memory_bytes",
        mem_by_name
            .into_iter()
            .map(|(name, mem)| (name, mem as f64))
            .collect(),
        top_n,
        sink,
    );
}

fn record_top_n(
    metric: &str,
    mut entries: Vec<(String, f64)>,
    top_n: usize,
    sink: &mut MetricSink,
) {
    entries.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));

    let has_tail = entries.len() > top_n;
    let tail_sum: f64 = if has_tail {
        entries[top_n..].iter().map(|(_, v)| *v).sum()
    } else {
        0.0
    };

    let mut folded_into_existing_other = false;
    for (name, value) in entries.iter().take(top_n) {
        let value = if has_tail && name == "other" {
            folded_into_existing_other = true;
            *value + tail_sum
        } else {
            *value
        };
        sink.record_with(metric, value, &[("process", name.as_str())]);
    }
    if has_tail && !folded_into_existing_other {
        sink.record_with(metric, tail_sum, &[("process", "other")]);
    }
}

/// Names that runtimes give to the main thread. On Linux the main thread's name
/// is the process name, so a runtime that renames it hides the program behind a
/// name that many unrelated processes share.
const GENERIC_THREAD_NAMES: &[&str] = &["MainThread"];

/// Returns the `process` label: the kernel's process name, or the executable's
/// file name when the process name is a generic thread name.
fn label_name(name: &str, exe: Option<&Path>) -> String {
    if GENERIC_THREAD_NAMES.contains(&name)
        && let Some(file_name) = exe.and_then(Path::file_name)
    {
        return file_name.to_string_lossy().into_owned();
    }
    name.to_owned()
}

#[cfg(test)]
mod tests {
    use sysinfo::{ProcessRefreshKind, System};

    use super::*;
    use crate::metrics::{find_metric, get_label_value};

    fn make_sys() -> System {
        let mut sys = System::new_all().unwrap();
        sys.refresh_processes_specifics(
            sysinfo::ProcessesToUpdate::All,
            true,
            ProcessRefreshKind::nothing().with_cpu().with_memory(),
        );
        sys
    }

    #[test]
    fn test_label_name_keeps_process_name() {
        let exe = Path::new("/usr/bin/python3.14");
        assert_eq!(label_name("firewalld", Some(exe)), "firewalld");
    }

    #[test]
    fn test_label_name_replaces_generic_thread_name_with_exe() {
        let exe = Path::new("/usr/bin/python3.14");
        assert_eq!(label_name("MainThread", Some(exe)), "python3.14");
    }

    #[test]
    fn test_label_name_keeps_generic_thread_name_without_exe() {
        assert_eq!(label_name("MainThread", None), "MainThread");
    }

    #[test]
    fn test_collect_produces_process_count() {
        let sys = make_sys();
        let mut sink = MetricSink::new(1000, "testhost");
        collect(&sys, 5, &mut sink);
        let timeseries = sink.into_series();

        let count = find_metric(&timeseries, "agemon_process_count");
        assert_eq!(count.len(), 1);
        assert!(count[0].samples[0].value > 0.0);
    }

    #[test]
    fn test_top_n_limits_cpu_metrics() {
        let sys = make_sys();
        let mut sink = MetricSink::new(1000, "testhost");
        collect(&sys, 3, &mut sink);
        let timeseries = sink.into_series();

        let cpu_metrics = find_metric(&timeseries, "agemon_process_cpu_usage_percent");
        // At most top_n + 1 (the "other" bucket)
        assert!(
            cpu_metrics.len() <= 4,
            "got {} cpu metrics",
            cpu_metrics.len()
        );
    }

    #[test]
    fn test_top_n_limits_memory_metrics() {
        let sys = make_sys();
        let mut sink = MetricSink::new(1000, "testhost");
        collect(&sys, 3, &mut sink);
        let timeseries = sink.into_series();

        let mem_metrics = find_metric(&timeseries, "agemon_process_memory_bytes");
        assert!(
            mem_metrics.len() <= 4,
            "got {} mem metrics",
            mem_metrics.len()
        );
    }

    #[test]
    fn test_process_metrics_have_process_label() {
        let sys = make_sys();
        let mut sink = MetricSink::new(1000, "testhost");
        collect(&sys, 5, &mut sink);
        let timeseries = sink.into_series();

        let cpu_metrics = find_metric(&timeseries, "agemon_process_cpu_usage_percent");
        for ts in cpu_metrics {
            assert!(get_label_value(ts, "process").is_some());
        }
    }

    #[test]
    fn test_record_top_n_folds_tail_into_existing_other_process() {
        let mut sink = MetricSink::new(1000, "testhost");
        record_top_n(
            "agemon_process_cpu_usage_percent",
            vec![
                ("other".to_string(), 50.0),
                ("a".to_string(), 30.0),
                ("b".to_string(), 10.0),
                ("c".to_string(), 5.0),
            ],
            2,
            &mut sink,
        );
        let series = sink.into_series();
        let others: Vec<_> = series
            .iter()
            .filter(|ts| get_label_value(ts, "process") == Some("other"))
            .collect();
        assert_eq!(others.len(), 1);
        assert_eq!(others[0].samples[0].value, 65.0);
        assert_eq!(series.len(), 2);
    }
}
