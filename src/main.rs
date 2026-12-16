mod metrics;
mod push;

use std::{
    fs,
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};

use clap::Parser;
use miette::{IntoDiagnostic, Result, WrapErr};
use sysinfo::System;
use tracing::{error, info};
use tracing_subscriber::{EnvFilter, layer::SubscriberExt, util::SubscriberInitExt};

use metrics::{MetricSink, MetricsCollector, current_timestamp_millis};
use push::{BasicAuth, PushClient, SHUTDOWN_BUDGET};

const USER_AGENT: &str = concat!(env!("CARGO_PKG_NAME"), "/", env!("CARGO_PKG_VERSION"));
const SHUTDOWN_POLL_INTERVAL: Duration = Duration::from_millis(200);

#[cfg(unix)]
mod shutdown {
    use std::{
        io,
        sync::atomic::{AtomicBool, Ordering},
    };

    use tracing::warn;

    static SHUTDOWN_REQUESTED: AtomicBool = AtomicBool::new(false);

    extern "C" fn handle_signal(_sig: libc::c_int) {
        SHUTDOWN_REQUESTED.store(true, Ordering::Relaxed);
    }

    pub fn install() {
        // SAFETY: `handle_signal` only performs an atomic store, which is async-signal-safe.
        unsafe {
            let mut action: libc::sigaction = std::mem::zeroed();
            action.sa_sigaction = handle_signal as *const () as libc::sighandler_t;
            libc::sigemptyset(&mut action.sa_mask);
            action.sa_flags = libc::SA_RESTART;
            for (name, sig) in [("SIGTERM", libc::SIGTERM), ("SIGINT", libc::SIGINT)] {
                if libc::sigaction(sig, &action, std::ptr::null_mut()) != 0 {
                    warn!(
                        "failed to install {name} handler: {}",
                        io::Error::last_os_error()
                    );
                }
            }
        }
    }

    pub fn requested() -> bool {
        SHUTDOWN_REQUESTED.load(Ordering::Relaxed)
    }
}

#[cfg(not(unix))]
mod shutdown {
    pub fn install() {}
    pub fn requested() -> bool {
        false
    }
}

#[derive(Parser)]
#[command(
    version,
    about = "Agent monitoring - push system metrics to Prometheus remote write"
)]
struct Args {
    /// Interval between metric collections in seconds (minimum 1)
    #[arg(
        short,
        long,
        env = "AGEMON_INTERVAL",
        default_value_t = 15,
        value_parser = clap::value_parser!(u64).range(1..)
    )]
    interval: u64,

    /// Prometheus remote write endpoint URL
    #[arg(short, long, env = "AGEMON_REMOTE_WRITE_URL", default_value_t = String::from("http://localhost:9090/api/v1/write"))]
    remote_write_url: String,

    /// Username for Basic authentication (optional)
    #[arg(
        short,
        long,
        env = "AGEMON_REMOTE_WRITE_USERNAME",
        requires = "password_source"
    )]
    username: Option<String>,

    /// Password for Basic authentication (optional)
    #[arg(
        short,
        long,
        env = "AGEMON_REMOTE_WRITE_PASSWORD",
        hide_env_values = true,
        group = "password_source",
        requires = "username"
    )]
    password: Option<String>,

    /// File containing the password for Basic authentication (raw value, trailing newline ignored)
    #[arg(
        long,
        env = "AGEMON_REMOTE_WRITE_PASSWORD_FILE",
        group = "password_source",
        requires = "username"
    )]
    password_file: Option<PathBuf>,

    /// Number of top processes to report by CPU and memory (0 to disable)
    #[arg(short = 't', long, env = "AGEMON_TOP_PROCESSES", default_value_t = 10)]
    top_processes: usize,

    /// Value of the `hostname` label (default: the system hostname, read on each collection)
    #[arg(long, env = "AGEMON_HOSTNAME")]
    hostname: Option<String>,

    /// Maximum size in bytes of the in-memory queue of blocks that the remote storage has not
    /// accepted yet (the oldest blocks are dropped first; 0 keeps only the newest block)
    #[arg(long, env = "AGEMON_MAX_QUEUE_BYTES", default_value_t = 8 * 1024 * 1024)]
    max_queue_bytes: usize,

    /// HTTP request timeout for pushing metrics in seconds (minimum 1)
    #[arg(
        long,
        env = "AGEMON_PUSH_TIMEOUT",
        default_value_t = 30,
        value_parser = clap::value_parser!(u64).range(1..)
    )]
    push_timeout: u64,
}

fn execute_at_interval<F>(mut task: F, interval: Duration, mut should_stop: impl FnMut() -> bool)
where
    F: FnMut() -> Result<()>,
{
    while !should_stop() {
        let start = Instant::now();

        if let Err(err) = task() {
            error!("task failed: {}", err);
        }

        while !should_stop() {
            let elapsed = start.elapsed();
            if elapsed >= interval {
                break;
            }
            thread::sleep((interval - elapsed).min(SHUTDOWN_POLL_INTERVAL));
        }
    }
}

fn read_password_file(path: &Path) -> Result<String> {
    let contents = fs::read_to_string(path)
        .into_diagnostic()
        .wrap_err_with(|| format!("failed to read password file {}", path.display()))?;
    Ok(contents.trim_end_matches(['\n', '\r']).to_string())
}

fn main() -> Result<()> {
    tracing_subscriber::registry()
        .with(EnvFilter::try_from_default_env().unwrap_or_else(|_| "agemon=info".into()))
        .with(tracing_subscriber::fmt::layer())
        .init();

    let args = Args::parse();
    shutdown::install();

    let password = match &args.password_file {
        Some(path) => Some(read_password_file(path)?),
        None => args.password,
    };
    let auth = args
        .username
        .as_deref()
        .zip(password.as_deref())
        .map(|(username, password)| BasicAuth { username, password });

    let interval = Duration::from_secs(args.interval);
    let push_timeout = Duration::from_secs(args.push_timeout);

    let mut collector = MetricsCollector::new(args.top_processes)
        .into_diagnostic()
        .wrap_err("failed to initialize system metric sources")?;
    let mut client = PushClient::new(
        &args.remote_write_url,
        auth,
        args.max_queue_bytes,
        push_timeout,
    )?;

    info!("starting agemon with interval: {}s", args.interval);

    let mut shutdown_deadline: Option<Instant> = None;
    let mut current_shutdown_deadline = || -> Option<Instant> {
        if shutdown::requested() {
            Some(*shutdown_deadline.get_or_insert_with(|| Instant::now() + SHUTDOWN_BUDGET))
        } else {
            None
        }
    };

    execute_at_interval(
        || {
            let hostname = args
                .hostname
                .clone()
                .or_else(|| System::host_name().ok())
                .unwrap_or_else(|| "unknown".to_string());
            let collect_start = Instant::now();
            let mut sink = MetricSink::new(current_timestamp_millis(), &hostname);
            collector.collect_into(args.top_processes, &mut sink);
            sink.record(
                "agemon_collection_duration_seconds",
                collect_start.elapsed().as_secs_f64(),
            );
            client.record_stats(&mut sink);
            let timeseries = sink.into_series();
            info!("collected {} metrics", timeseries.len());
            client.push(timeseries, &mut current_shutdown_deadline)
        },
        interval,
        shutdown::requested,
    );

    let deadline = shutdown_deadline.unwrap_or_else(|| Instant::now() + SHUTDOWN_BUDGET);
    info!("shutdown signal received; flushing queued blocks before exit");
    client.flush_on_shutdown(deadline);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_interval_zero_rejected() {
        assert!(Args::try_parse_from(["agemon", "--interval", "0"]).is_err());
        assert!(Args::try_parse_from(["agemon", "--interval", "1"]).is_ok());
    }

    #[test]
    fn test_push_timeout_zero_rejected() {
        assert!(Args::try_parse_from(["agemon", "--push-timeout", "0"]).is_err());
        assert!(Args::try_parse_from(["agemon", "--push-timeout", "1"]).is_ok());
    }

    #[test]
    fn basic_auth_requires_both_fields() {
        assert!(Args::try_parse_from(["agemon", "-u", "user"]).is_err());
        for flag in ["-p", "--password-file"] {
            assert!(Args::try_parse_from(["agemon", flag, "x"]).is_err());
            assert!(Args::try_parse_from(["agemon", "-u", "user", flag, "x"]).is_ok());
        }
    }

    #[test]
    fn test_password_and_password_file_conflict() {
        let res = Args::try_parse_from([
            "agemon",
            "-u",
            "user",
            "-p",
            "x",
            "--password-file",
            "/tmp/x",
        ]);
        assert!(res.is_err());
    }

    #[test]
    fn test_read_password_file_strips_trailing_newline() {
        let path = std::env::temp_dir().join(format!("agemon-pw-test-{}", std::process::id()));
        fs::write(&path, "s3cret \r\n").unwrap();
        let pw = read_password_file(&path).unwrap();
        fs::remove_file(&path).unwrap();
        assert_eq!(pw, "s3cret ");
    }

    #[test]
    fn test_read_password_file_missing_errors() {
        assert!(read_password_file(Path::new("/nonexistent/agemon-pw")).is_err());
    }

    #[test]
    fn test_execute_at_interval_stops_when_requested() {
        let runs = std::cell::Cell::new(0usize);
        execute_at_interval(
            || {
                runs.set(runs.get() + 1);
                Ok(())
            },
            Duration::from_secs(60),
            || runs.get() >= 1,
        );
        assert_eq!(runs.get(), 1);
    }
}
