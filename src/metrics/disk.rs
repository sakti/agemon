use std::time::Duration;

use sysinfo::Disks;
#[cfg(not(target_os = "linux"))]
use sysinfo::System;

use super::MetricSink;

pub fn collect(disks: &Disks, sink: &mut MetricSink) {
    for disk in disks {
        let mount_point = disk.mount_point().to_string_lossy().into_owned();
        let device = disk.name().to_string_lossy().into_owned();
        let fs_type = disk.file_system().to_string_lossy().into_owned();

        let labels = [
            ("mount_point", mount_point.as_str()),
            ("device", device.as_str()),
            ("fs_type", fs_type.as_str()),
        ];

        sink.record_with(
            "agemon_disk_total_bytes",
            disk.total_space() as f64,
            &labels,
        );
        sink.record_with(
            "agemon_disk_available_bytes",
            disk.available_space() as f64,
            &labels,
        );

        let used = disk.total_space().saturating_sub(disk.available_space());
        sink.record_with("agemon_disk_used_bytes", used as f64, &labels);

        let usage_ratio = if disk.total_space() > 0 {
            used as f64 / disk.total_space() as f64
        } else {
            0.0
        };
        sink.record_with("agemon_disk_usage_ratio", usage_ratio, &labels);

        sink.record_with(
            "agemon_disk_is_removable",
            if disk.is_removable() { 1.0 } else { 0.0 },
            &labels,
        );
        sink.record_with(
            "agemon_disk_is_read_only",
            if disk.is_read_only() { 1.0 } else { 0.0 },
            &labels,
        );

        #[cfg(unix)]
        if let Some((total, free)) = inode_counts(disk.mount_point()) {
            sink.record_with("agemon_disk_inodes_total", total as f64, &labels);
            sink.record_with("agemon_disk_inodes_free", free as f64, &labels);
        }
    }
}

/// Total and free inodes of the filesystem at `mount_point`.
///
/// Returns `None` when `statvfs` fails or when the filesystem has no fixed inode
/// table and reports a total of 0 (for example btrfs and vfat).
#[cfg(unix)]
fn inode_counts(mount_point: &std::path::Path) -> Option<(u64, u64)> {
    use std::{ffi::CString, mem::MaybeUninit, os::unix::ffi::OsStrExt};

    let path = CString::new(mount_point.as_os_str().as_bytes()).ok()?;
    let mut stat = MaybeUninit::<libc::statvfs>::uninit();
    // SAFETY: `path` is a valid NUL-terminated string and `stat` points to writable
    // memory of the right size. `statvfs` fills it completely when it returns 0.
    let stat = unsafe {
        if libc::statvfs(path.as_ptr(), stat.as_mut_ptr()) != 0 {
            return None;
        }
        stat.assume_init()
    };

    // The field types differ between platforms.
    #[allow(clippy::unnecessary_cast)]
    let (total, free) = (stat.f_files as u64, stat.f_ffree as u64);
    (total > 0).then_some((total, free))
}

/// Per-second disk I/O rates, summed over all processes.
///
/// sysinfo reports per-process `read_bytes`/`written_bytes` as the delta since the
/// previous refresh, so the sum is divided by the measured time between refreshes.
#[cfg(not(target_os = "linux"))]
pub fn collect_io(sys: &System, elapsed: Duration, sink: &mut MetricSink) {
    let (read, written) = sys
        .processes()
        .values()
        .filter(|p| p.thread_kind().is_none())
        .map(|p| p.disk_usage())
        .fold((0u64, 0u64), |(r, w), u| {
            (
                r.saturating_add(u.read_bytes),
                w.saturating_add(u.written_bytes),
            )
        });

    record_rates(read, written, elapsed, sink);
}

fn record_rates(read: u64, written: u64, elapsed: Duration, sink: &mut MetricSink) {
    let secs = elapsed.as_secs_f64();
    let (read_rate, written_rate) = if secs > 0.0 {
        (read as f64 / secs, written as f64 / secs)
    } else {
        (0.0, 0.0)
    };

    sink.record("agemon_disk_io_read_bytes_per_sec", read_rate);
    sink.record("agemon_disk_io_written_bytes_per_sec", written_rate);
}

/// Whether a `/proc/diskstats` entry is a real whole device.
///
/// Partitions are skipped because their parent disk already counts their I/O, so a
/// sum across `device` would double-count. `loop`, `ram` and `zram` devices are not
/// physical storage. A whole device has a directory in `/sys/block` (where a `/` in
/// the name is written as `!`); a partition does not.
#[cfg(any(target_os = "linux", test))]
fn is_whole_disk(sys_block: &std::path::Path, name: &str) -> bool {
    if ["loop", "ram", "zram"]
        .iter()
        .any(|prefix| name.starts_with(prefix))
    {
        return false;
    }
    block_path(sys_block, name).exists()
}

#[cfg(any(target_os = "linux", test))]
fn block_path(sys_block: &std::path::Path, name: &str) -> std::path::PathBuf {
    sys_block.join(name.replace('/', "!"))
}

// Only count the bottom layer of a storage stack. Keep exporting counters
// for all layers, even when sysfs cannot tell us which ones are stacked.
#[cfg(any(target_os = "linux", test))]
fn is_leaf_disk(path: &std::path::Path) -> bool {
    std::fs::read_dir(path.join("slaves")).is_ok_and(|mut entries| entries.next().is_none())
}

#[cfg(any(target_os = "linux", test))]
pub type Counters = std::collections::HashMap<String, (u64, u64)>;

#[cfg(any(target_os = "linux", test))]
struct DiskSample {
    name: String,
    reads: u64,
    sectors_read: u64,
    time_reading: u64,
    writes: u64,
    sectors_written: u64,
    time_writing: u64,
    time_in_progress: u64,
    weighted_time_in_progress: u64,
}

#[cfg(target_os = "linux")]
impl From<procfs::DiskStat> for DiskSample {
    fn from(stat: procfs::DiskStat) -> Self {
        Self {
            name: stat.name,
            reads: stat.reads,
            sectors_read: stat.sectors_read,
            time_reading: stat.time_reading,
            writes: stat.writes,
            sectors_written: stat.sectors_written,
            time_writing: stat.time_writing,
            time_in_progress: stat.time_in_progress,
            weighted_time_in_progress: stat.weighted_time_in_progress,
        }
    }
}

#[cfg(any(target_os = "linux", test))]
fn initial_counters_from(
    sys_block: &std::path::Path,
    stats: impl IntoIterator<Item = DiskSample>,
) -> Counters {
    stats
        .into_iter()
        .filter(|stat| {
            is_whole_disk(sys_block, &stat.name) && is_leaf_disk(&block_path(sys_block, &stat.name))
        })
        .map(|stat| (stat.name, (stat.sectors_read, stat.sectors_written)))
        .collect()
}

#[cfg(target_os = "linux")]
pub fn initial_counters() -> Counters {
    initial_counters_from(
        std::path::Path::new("/sys/block"),
        procfs::diskstats()
            .unwrap_or_default()
            .into_iter()
            .map(DiskSample::from),
    )
}

#[cfg(any(target_os = "linux", test))]
const SECTOR_SIZE: u64 = 512;

#[cfg(any(target_os = "linux", test))]
fn record_disk_rates(
    previous: &Counters,
    current: &Counters,
    elapsed: Duration,
    sink: &mut MetricSink,
) {
    let mut read = 0u64;
    let mut written = 0u64;
    for (name, &(r, w)) in current {
        // A new device has no baseline. A reset must not cancel another disk's I/O.
        if let Some(&(old_r, old_w)) = previous.get(name) {
            read = read.saturating_add(r.saturating_sub(old_r));
            written = written.saturating_add(w.saturating_sub(old_w));
        }
    }
    record_rates(
        read.saturating_mul(SECTOR_SIZE),
        written.saturating_mul(SECTOR_SIZE),
        elapsed,
        sink,
    );
}

#[cfg(any(target_os = "linux", test))]
fn collect_diskstats_from(
    sys_block: &std::path::Path,
    stats: impl IntoIterator<Item = DiskSample>,
    previous: &mut Counters,
    elapsed: Duration,
    sink: &mut MetricSink,
) {
    const MILLIS_PER_SEC: f64 = 1e3;

    let mut current = Counters::new();
    for stat in stats {
        if !is_whole_disk(sys_block, &stat.name) {
            continue;
        }
        let labels = [("device", stat.name.as_str())];
        sink.record_with(
            "agemon_disk_io_read_bytes_total",
            stat.sectors_read as f64 * SECTOR_SIZE as f64,
            &labels,
        );
        sink.record_with(
            "agemon_disk_io_written_bytes_total",
            stat.sectors_written as f64 * SECTOR_SIZE as f64,
            &labels,
        );
        sink.record_with(
            "agemon_disk_io_reads_completed_total",
            stat.reads as f64,
            &labels,
        );
        sink.record_with(
            "agemon_disk_io_writes_completed_total",
            stat.writes as f64,
            &labels,
        );
        sink.record_with(
            "agemon_disk_io_read_time_seconds_total",
            stat.time_reading as f64 / MILLIS_PER_SEC,
            &labels,
        );
        sink.record_with(
            "agemon_disk_io_write_time_seconds_total",
            stat.time_writing as f64 / MILLIS_PER_SEC,
            &labels,
        );
        sink.record_with(
            "agemon_disk_io_time_seconds_total",
            stat.time_in_progress as f64 / MILLIS_PER_SEC,
            &labels,
        );
        sink.record_with(
            "agemon_disk_io_time_weighted_seconds_total",
            stat.weighted_time_in_progress as f64 / MILLIS_PER_SEC,
            &labels,
        );
        if is_leaf_disk(&block_path(sys_block, &stat.name)) {
            current.insert(stat.name, (stat.sectors_read, stat.sectors_written));
        }
    }
    record_disk_rates(previous, &current, elapsed, sink);
    *previous = current;
}

/// Monotonic per-device counters from `/proc/diskstats`.
///
/// The kernel always reports sectors in 512-byte units, regardless of the device's
/// physical sector size, and times in milliseconds.
#[cfg(target_os = "linux")]
pub fn collect_diskstats(previous: &mut Counters, elapsed: Duration, sink: &mut MetricSink) {
    let Some(stats) = sink.record_source("/proc/diskstats", procfs::diskstats()) else {
        previous.clear();
        return;
    };

    collect_diskstats_from(
        std::path::Path::new("/sys/block"),
        stats.into_iter().map(DiskSample::from),
        previous,
        elapsed,
        sink,
    );
}

#[cfg(test)]
mod tests {
    #[cfg(not(target_os = "linux"))]
    use sysinfo::ProcessRefreshKind;

    use super::*;
    use crate::metrics::{find_metric, get_label_value};

    #[test]
    fn test_disk_metrics_have_required_labels() {
        let disks = Disks::new_with_refreshed_list().unwrap();
        let mut sink = MetricSink::new(1000, "testhost");
        collect(&disks, &mut sink);
        let timeseries = sink.into_series();

        for ts in &timeseries {
            assert!(get_label_value(ts, "mount_point").is_some());
            assert!(get_label_value(ts, "device").is_some());
            assert!(get_label_value(ts, "fs_type").is_some());
        }
    }

    #[test]
    fn test_one_series_per_disk_for_each_space_metric() {
        let disks = Disks::new_with_refreshed_list().unwrap();
        let mut sink = MetricSink::new(1000, "testhost");
        collect(&disks, &mut sink);
        let timeseries = sink.into_series();

        for name in [
            "agemon_disk_total_bytes",
            "agemon_disk_available_bytes",
            "agemon_disk_used_bytes",
            "agemon_disk_usage_ratio",
            "agemon_disk_is_removable",
            "agemon_disk_is_read_only",
        ] {
            assert_eq!(find_metric(&timeseries, name).len(), disks.len(), "{name}");
        }
    }

    #[test]
    fn test_inode_metrics_are_paired_and_consistent() {
        let disks = Disks::new_with_refreshed_list().unwrap();
        let mut sink = MetricSink::new(1000, "testhost");
        collect(&disks, &mut sink);
        let timeseries = sink.into_series();

        let total = find_metric(&timeseries, "agemon_disk_inodes_total");
        let free = find_metric(&timeseries, "agemon_disk_inodes_free");
        assert_eq!(total.len(), free.len());
        for (total, free) in total.iter().zip(free.iter()) {
            assert!(total.samples[0].value > 0.0);
            assert!(free.samples[0].value <= total.samples[0].value);
        }
    }

    #[cfg(unix)]
    #[test]
    fn test_inode_counts_missing_path_is_none() {
        assert!(inode_counts(std::path::Path::new("/nonexistent/agemon-mount")).is_none());
    }

    #[test]
    fn only_leaf_devices_contribute_to_rates() {
        fn sample(name: &str, sectors_read: u64, sectors_written: u64) -> DiskSample {
            DiskSample {
                name: name.into(),
                reads: 1,
                sectors_read,
                time_reading: 10,
                writes: 2,
                sectors_written,
                time_writing: 20,
                time_in_progress: 30,
                weighted_time_in_progress: 40,
            }
        }

        struct TempDir(std::path::PathBuf);
        impl Drop for TempDir {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }

        let sys_block =
            TempDir(std::env::temp_dir().join(format!("agemon-stack-{}", std::process::id())));
        let _ = std::fs::remove_dir_all(&sys_block.0);
        std::fs::create_dir_all(sys_block.0.join("sda/slaves")).unwrap();
        std::fs::create_dir_all(sys_block.0.join("dm-0/slaves/sda1")).unwrap();
        std::fs::create_dir_all(sys_block.0.join("md0/slaves/sda")).unwrap();
        std::fs::create_dir_all(sys_block.0.join("loop0/slaves")).unwrap();
        // Whole disk with missing `slaves` directory (unreadable dependency info).
        std::fs::create_dir_all(sys_block.0.join("nvme0n1")).unwrap();

        assert!(is_leaf_disk(&sys_block.0.join("sda")));
        assert!(!is_leaf_disk(&sys_block.0.join("dm-0")));
        assert!(!is_leaf_disk(&sys_block.0.join("nvme0n1")));
        assert!(!is_leaf_disk(&sys_block.0.join("missing")));

        let initial = vec![
            sample("sda", 100, 200),
            sample("sda1", 100, 200),
            sample("dm-0", 100, 200),
            sample("md0", 100, 200),
            sample("loop0", 50, 50),
            sample("nvme0n1", 300, 400),
        ];
        let mut previous = initial_counters_from(&sys_block.0, initial);
        assert_eq!(previous.len(), 1);
        assert_eq!(previous.get("sda"), Some(&(100, 200)));

        // Every layer advances, but only the leaf disk (`sda`: +4 read, +8 write sectors)
        // should contribute to host aggregate rates.
        let next = vec![
            sample("sda", 104, 208),
            sample("sda1", 104, 208),
            sample("dm-0", 104, 208),
            sample("md0", 104, 208),
            sample("loop0", 90, 90),
            sample("nvme0n1", 320, 440),
        ];
        let mut sink = MetricSink::new(1000, "testhost");
        collect_diskstats_from(
            &sys_block.0,
            next,
            &mut previous,
            Duration::from_secs(2),
            &mut sink,
        );
        let series = sink.into_series();

        // All whole non-virtual disks expose per-device counters; partitions and loop devices do not.
        let mut exported_devices: Vec<&str> =
            find_metric(&series, "agemon_disk_io_read_bytes_total")
                .into_iter()
                .filter_map(|ts| get_label_value(ts, "device"))
                .collect();
        exported_devices.sort_unstable();
        assert_eq!(exported_devices, vec!["dm-0", "md0", "nvme0n1", "sda"]);

        // Host rates reflect only `sda`: 4 * 512 / 2s = 1024 B/s read, 8 * 512 / 2s = 2048 B/s write.
        assert_eq!(
            find_metric(&series, "agemon_disk_io_read_bytes_per_sec")[0].samples[0].value,
            1024.0
        );
        assert_eq!(
            find_metric(&series, "agemon_disk_io_written_bytes_per_sec")[0].samples[0].value,
            2048.0
        );
        assert_eq!(previous.len(), 1);
        assert_eq!(previous.get("sda"), Some(&(104, 208)));
    }

    #[test]
    fn disk_rates_use_only_matching_device_deltas() {
        let before = Counters::from([
            ("sda".into(), (10, 20)),
            ("sdb".into(), (100, 100)),
            ("gone".into(), (500, 500)),
        ]);
        let after = Counters::from([
            ("sda".into(), (14, 28)),
            ("sdb".into(), (1, 2)),
            ("new".into(), (900, 900)),
        ]);
        let mut sink = MetricSink::new(1000, "testhost");
        record_disk_rates(&before, &after, Duration::from_secs(2), &mut sink);
        let series = sink.into_series();
        assert_eq!(
            find_metric(&series, "agemon_disk_io_read_bytes_per_sec")[0].samples[0].value,
            1024.0
        );
        assert_eq!(
            find_metric(&series, "agemon_disk_io_written_bytes_per_sec")[0].samples[0].value,
            2048.0
        );
    }

    #[cfg(not(target_os = "linux"))]
    #[test]
    fn test_disk_io_rate_metrics() {
        let mut sys = System::new().unwrap();
        sys.refresh_processes_specifics(
            sysinfo::ProcessesToUpdate::All,
            true,
            ProcessRefreshKind::nothing().with_disk_usage(),
        );
        let mut sink = MetricSink::new(1000, "testhost");
        collect_io(&sys, Duration::from_secs(15), &mut sink);
        let timeseries = sink.into_series();

        for name in [
            "agemon_disk_io_read_bytes_per_sec",
            "agemon_disk_io_written_bytes_per_sec",
        ] {
            let found = find_metric(&timeseries, name);
            assert_eq!(found.len(), 1, "expected exactly one {name}");
        }
    }

    #[test]
    fn test_disk_io_rate_zero_elapsed_is_zero() {
        let mut sink = MetricSink::new(1000, "testhost");
        record_rates(100, 200, Duration::ZERO, &mut sink);
        for ts in sink.into_series() {
            assert_eq!(ts.samples[0].value, 0.0);
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn test_diskstats_metrics_have_device_label() {
        let mut sink = MetricSink::new(1000, "testhost");
        collect_diskstats(&mut Counters::new(), Duration::from_secs(1), &mut sink);
        let timeseries = sink.into_series();

        let read = find_metric(&timeseries, "agemon_disk_io_read_bytes_total");
        let written = find_metric(&timeseries, "agemon_disk_io_written_bytes_total");
        assert_eq!(read.len(), written.len());
        for ts in read.iter().chain(written.iter()) {
            let device = get_label_value(ts, "device").expect("device label");
            assert!(
                is_whole_disk(std::path::Path::new("/sys/block"), device),
                "{device} is not a whole disk"
            );
        }

        for name in [
            "agemon_disk_io_reads_completed_total",
            "agemon_disk_io_writes_completed_total",
            "agemon_disk_io_read_time_seconds_total",
            "agemon_disk_io_write_time_seconds_total",
            "agemon_disk_io_time_seconds_total",
            "agemon_disk_io_time_weighted_seconds_total",
        ] {
            assert_eq!(find_metric(&timeseries, name).len(), read.len(), "{name}");
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn test_virtual_devices_are_not_whole_disks() {
        let sys_block = std::path::Path::new("/sys/block");
        for name in ["loop0", "ram0", "zram0", "agemon-no-such-device"] {
            assert!(!is_whole_disk(sys_block, name), "{name}");
        }
    }
}
