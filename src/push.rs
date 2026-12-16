use std::{
    collections::VecDeque,
    hash::{BuildHasher, RandomState},
    io::Read,
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

use base64::{Engine, engine::general_purpose::STANDARD};
use miette::{IntoDiagnostic, Result, miette};
use prometheus_remote_write::{
    CONTENT_TYPE, HEADER_NAME_REMOTE_WRITE_VERSION, REMOTE_WRITE_VERSION_01, TimeSeries,
    WriteRequest,
};
use reqwest::{
    StatusCode, Url,
    blocking::Client,
    header::{self, HeaderValue},
};
use tracing::{debug, info, warn};

use crate::{
    USER_AGENT,
    metrics::{MetricSink, unix_timestamp},
};

/// First delay before a failed block is sent again. The delay doubles on each
/// consecutive failure, up to `RETRY_MAX_INTERVAL` (same defaults as vmagent).
const RETRY_MIN_INTERVAL: Duration = Duration::from_secs(1);
const RETRY_MAX_INTERVAL: Duration = Duration::from_secs(60);
/// Upper limit for a `Retry-After` value from the remote storage.
const RETRY_AFTER_MAX: Duration = Duration::from_secs(3600);
/// Maximum number of response body characters to put in a log message.
const BODY_LOG_LIMIT: usize = 512;
/// Maximum number of queued blocks processed in a single flush cycle so
/// draining a large backlog does not starve subsequent metric collections.
const MAX_BLOCKS_PER_FLUSH: usize = 32;
/// How often an in-flight push polls for a shutdown signal.
const SHUTDOWN_POLL_INTERVAL: Duration = Duration::from_millis(200);
/// Maximum total time spent waiting on an in-flight push and flushing queued
/// blocks after a shutdown signal arrives (well below systemd's 90s and
/// Docker's 10s default stop timeouts).
pub const SHUTDOWN_BUDGET: Duration = Duration::from_secs(5);

/// Credentials for HTTP Basic authentication.
pub struct BasicAuth<'a> {
    pub username: &'a str,
    pub password: &'a str,
}

/// Result of one attempt to send a block.
#[derive(Debug)]
enum SendOutcome {
    /// The remote storage accepted the block.
    Accepted,
    /// The remote storage refused the block and a retry cannot succeed.
    Rejected(String),
    /// The attempt failed, but a later attempt can succeed.
    Retry {
        reason: String,
        retry_after: Option<Duration>,
    },
    /// The attempt was cut short because shutdown was requested and its grace
    /// budget expired. The block stays queued without updating retry backoff.
    Aborted,
}

/// FIFO queue of encoded blocks that the remote storage has not accepted yet.
///
/// The queue is in memory only and has a byte limit. When it is over the limit,
/// the oldest blocks are dropped. The newest block is always kept.
struct PushQueue {
    blocks: VecDeque<Vec<u8>>,
    bytes: usize,
    max_bytes: usize,
    retry_delay: Duration,
    next_attempt: Option<Instant>,
    dropped_blocks: u64,
    failed_pushes: u64,
    last_success_timestamp_secs: Option<f64>,
    backlog_active: bool,
    backlog_drained: usize,
}

impl PushQueue {
    fn new(max_bytes: usize) -> Self {
        Self {
            blocks: VecDeque::new(),
            bytes: 0,
            max_bytes,
            retry_delay: RETRY_MIN_INTERVAL,
            next_attempt: None,
            dropped_blocks: 0,
            failed_pushes: 0,
            last_success_timestamp_secs: None,
            backlog_active: false,
            backlog_drained: 0,
        }
    }

    fn enqueue(&mut self, block: Vec<u8>) {
        self.bytes += block.len();
        self.blocks.push_back(block);

        let mut dropped = 0u64;
        while self.bytes > self.max_bytes && self.blocks.len() > 1 {
            if let Some(oldest) = self.blocks.pop_front() {
                self.bytes -= oldest.len();
                dropped += 1;
            }
        }
        if dropped > 0 {
            self.dropped_blocks += dropped;
            warn!(
                "push queue is full ({} bytes max); dropped the {dropped} oldest block(s)",
                self.max_bytes
            );
        }
    }

    fn pop_front(&mut self) {
        if let Some(block) = self.blocks.pop_front() {
            self.bytes -= block.len();
        }
    }

    fn record_stats(&self, sink: &mut MetricSink) {
        sink.record("agemon_push_queue_bytes", self.bytes as f64);
        sink.record("agemon_push_queue_blocks", self.blocks.len() as f64);
        sink.record(
            "agemon_push_dropped_blocks_total",
            self.dropped_blocks as f64,
        );
        sink.record("agemon_push_failures_total", self.failed_pushes as f64);
        if let Some(ts) = self.last_success_timestamp_secs {
            sink.record("agemon_push_last_success_timestamp_seconds", ts);
        }
    }

    fn is_backed_off(&self, now: Instant) -> bool {
        self.next_attempt.is_some_and(|next| now < next)
    }

    /// Sends queued blocks, oldest first, up to `MAX_BLOCKS_PER_FLUSH` per call,
    /// until the queue is empty or an attempt fails. A failed block stays in the
    /// queue for the next call.
    fn flush(
        &mut self,
        mut now: impl FnMut() -> Instant,
        mut jitter: impl FnMut(Duration) -> Duration,
        mut send: impl FnMut(&[u8]) -> SendOutcome,
    ) -> Result<()> {
        if self.is_backed_off(now()) {
            debug!(
                "retry backoff is active; {} block(s) stay in the queue",
                self.blocks.len()
            );
            return Ok(());
        }

        if self.blocks.len() > 1 {
            self.backlog_active = true;
        }
        let mut processed = 0usize;

        while processed < MAX_BLOCKS_PER_FLUSH
            && let Some(block) = self.blocks.front()
        {
            match send(block) {
                SendOutcome::Accepted => {
                    self.last_success_timestamp_secs = Some(unix_timestamp().as_secs_f64());
                    self.pop_front();
                }
                SendOutcome::Rejected(reason) => {
                    self.dropped_blocks += 1;
                    warn!("remote storage rejected a block; dropped it: {reason}");
                    self.pop_front();
                }
                SendOutcome::Retry {
                    reason,
                    retry_after,
                } => {
                    self.failed_pushes += 1;
                    self.backlog_active = true;
                    let delay = match retry_after {
                        Some(d) => d.min(RETRY_AFTER_MAX),
                        None => jitter(self.retry_delay),
                    };
                    // Measure backoff from after the failed request finished so slow
                    // timeouts do not consume the backoff window.
                    self.next_attempt = Some(now() + delay);
                    self.retry_delay = (self.retry_delay * 2).min(RETRY_MAX_INTERVAL);
                    return Err(miette!(
                        "push failed: {reason}; {} block(s) queued ({} bytes), next attempt in {}s or later",
                        self.blocks.len(),
                        self.bytes,
                        delay.as_secs()
                    ));
                }
                SendOutcome::Aborted => {
                    warn!(
                        "push aborted on shutdown; {} block(s) ({} bytes) remain queued",
                        self.blocks.len(),
                        self.bytes
                    );
                    return Ok(());
                }
            }
            processed += 1;
            if self.backlog_active {
                self.backlog_drained += 1;
            }
            // The remote storage gave a final answer, thus it is reachable again.
            self.retry_delay = RETRY_MIN_INTERVAL;
            self.next_attempt = None;
        }

        if self.blocks.is_empty() {
            if self.backlog_active {
                info!(
                    "push queue is empty again; drained {} block(s)",
                    self.backlog_drained
                );
                self.backlog_active = false;
                self.backlog_drained = 0;
            }
        } else {
            debug!(
                "flushed {processed} block(s); {} block(s) remain in the queue",
                self.blocks.len()
            );
        }
        Ok(())
    }

    /// Attempts a best-effort flush of remaining queued blocks before process exit,
    /// strictly bounded by `deadline`.
    fn flush_on_shutdown(
        &mut self,
        deadline: Instant,
        mut now: impl FnMut() -> Instant,
        jitter: impl FnMut(Duration) -> Duration,
        send: impl FnMut(&[u8]) -> SendOutcome,
    ) {
        if self.blocks.is_empty() {
            return;
        }
        let current = now();
        if current >= deadline {
            warn!(
                "shutdown budget exhausted; exiting with {} queued block(s) ({} bytes)",
                self.blocks.len(),
                self.bytes
            );
            return;
        }
        if self.is_backed_off(current) {
            warn!(
                "exiting with {} queued block(s) ({} bytes); remote storage is in retry backoff",
                self.blocks.len(),
                self.bytes
            );
            return;
        }

        if let Err(err) = self.flush(now, jitter, send) {
            warn!("shutdown flush failed: {err}");
        } else if !self.blocks.is_empty() {
            warn!(
                "exiting with {} queued block(s) ({} bytes) still remaining",
                self.blocks.len(),
                self.bytes
            );
        }
    }
}

/// Use a randomized hash seed to decorrelate hosts with synchronized clocks.
fn apply_jitter(base: Duration) -> Duration {
    add_jitter(base, RandomState::new().hash_one(unix_timestamp()) as u32)
}

fn add_jitter(base: Duration, entropy: u32) -> Duration {
    let max_extra_ms = (base.as_millis() / 4) as u64;
    if max_extra_ms == 0 {
        return base;
    }
    let extra_ms = u64::from(entropy) % (max_extra_ms + 1);
    base + Duration::from_millis(extra_ms)
}

pub struct PushClient {
    client: Client,
    url: Url,
    auth_header: Option<HeaderValue>,
    timeout: Duration,
    queue: PushQueue,
}

impl PushClient {
    pub fn new(
        url: &str,
        auth: Option<BasicAuth<'_>>,
        max_queue_bytes: usize,
        timeout: Duration,
    ) -> Result<Self> {
        let url = url.parse::<Url>().into_diagnostic()?;
        if !matches!(url.scheme(), "http" | "https") {
            return Err(miette!("Remote write URL must use http or https"));
        }

        let client = Client::builder()
            .timeout(timeout)
            .build()
            .into_diagnostic()?;

        let auth_header = match auth {
            Some(BasicAuth { username, password }) => {
                if url.scheme() != "https" {
                    warn!(
                        "sending Basic authentication credentials over non-HTTPS scheme ({})",
                        url.scheme()
                    );
                }
                let credentials = STANDARD.encode(format!("{username}:{password}"));
                let mut value: HeaderValue =
                    format!("Basic {credentials}").parse().into_diagnostic()?;
                value.set_sensitive(true);
                Some(value)
            }
            None => None,
        };

        Ok(Self {
            client,
            url,
            auth_header,
            timeout,
            queue: PushQueue::new(max_queue_bytes),
        })
    }

    /// Records self-observability metrics for the push queue into `sink`.
    pub fn record_stats(&self, sink: &mut MetricSink) {
        self.queue.record_stats(sink);
    }

    /// Adds the timeseries to the queue as one block, then sends the queue.
    ///
    /// Blocks that the remote storage could not receive stay in the queue and
    /// are sent again, oldest first, on a subsequent call. If `shutdown_deadline`
    /// returns `Some(deadline)` (shutdown was requested), any in-flight request is
    /// bounded by `deadline` and no further blocks are started in this call.
    pub fn push(
        &mut self,
        timeseries: Vec<TimeSeries>,
        mut shutdown_deadline: impl FnMut() -> Option<Instant>,
    ) -> Result<()> {
        let block = WriteRequest { timeseries }
            .encode_compressed()
            .map_err(|err| miette!("failed to encode write request: {}", err))?;
        self.queue.enqueue(block);

        let Self {
            client,
            url,
            auth_header,
            timeout,
            queue,
        } = self;
        queue.flush(Instant::now, apply_jitter, |block| {
            if shutdown_deadline().is_some() {
                return SendOutcome::Aborted;
            }
            send_block_interruptible(
                client,
                url,
                auth_header.as_ref(),
                block,
                *timeout,
                &mut shutdown_deadline,
            )
        })
    }

    /// Attempts a best-effort flush of remaining queued blocks before process exit,
    /// strictly bounded by `deadline`.
    ///
    /// Skips network I/O if retry backoff is currently active or `deadline` has
    /// already passed so shutdown never stalls past the stop timeout.
    pub fn flush_on_shutdown(&mut self, deadline: Instant) {
        let Self {
            client,
            url,
            auth_header,
            timeout,
            queue,
        } = self;
        queue.flush_on_shutdown(deadline, Instant::now, apply_jitter, |block| {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return SendOutcome::Aborted;
            }
            send_block_interruptible(
                client,
                url,
                auth_header.as_ref(),
                block,
                (*timeout).min(remaining),
                &mut || Some(deadline),
            )
        });
    }
}

fn read_body_snippet(mut reader: impl Read) -> String {
    let mut buf = Vec::new();
    let max_bytes = (BODY_LOG_LIMIT * 4) as u64;
    let _ = reader.by_ref().take(max_bytes).read_to_end(&mut buf);
    String::from_utf8_lossy(&buf)
        .trim()
        .chars()
        .take(BODY_LOG_LIMIT)
        .collect()
}

/// Runs `send_block` on a worker thread so the caller can abort waiting when a
/// shutdown deadline arrives even if `request_timeout` is much longer.
fn send_block_interruptible(
    client: &Client,
    url: &Url,
    auth_header: Option<&HeaderValue>,
    block: &[u8],
    request_timeout: Duration,
    shutdown_deadline: &mut impl FnMut() -> Option<Instant>,
) -> SendOutcome {
    let client = client.clone();
    let url = url.clone();
    let auth_header = auth_header.cloned();
    let block = block.to_vec();
    let (tx, rx) = mpsc::sync_channel(1);

    let handle = thread::spawn(move || {
        let outcome = send_block(&client, &url, auth_header.as_ref(), block, request_timeout);
        let _ = tx.send(outcome);
    });

    loop {
        let wait = match shutdown_deadline() {
            Some(deadline) => {
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    // Detach the stalled worker; process exit will terminate it.
                    return SendOutcome::Aborted;
                }
                remaining.min(SHUTDOWN_POLL_INTERVAL)
            }
            None => SHUTDOWN_POLL_INTERVAL,
        };

        match rx.recv_timeout(wait) {
            Ok(outcome) => {
                let _ = handle.join();
                return outcome;
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                let _ = handle.join();
                return SendOutcome::Retry {
                    reason: "push worker exited unexpectedly".to_string(),
                    retry_after: None,
                };
            }
        }
    }
}

fn send_block(
    client: &Client,
    url: &Url,
    auth_header: Option<&HeaderValue>,
    block: Vec<u8>,
    request_timeout: Duration,
) -> SendOutcome {
    let mut req = client
        .post(url.clone())
        .timeout(request_timeout)
        .header(header::CONTENT_TYPE, CONTENT_TYPE)
        .header(header::CONTENT_ENCODING, "snappy")
        .header(HEADER_NAME_REMOTE_WRITE_VERSION, REMOTE_WRITE_VERSION_01)
        .header(header::USER_AGENT, USER_AGENT)
        .body(block);

    if let Some(auth) = auth_header {
        req = req.header(header::AUTHORIZATION, auth.clone());
    }

    let response = match req.send() {
        Ok(response) => response,
        Err(err) => {
            return SendOutcome::Retry {
                reason: err.to_string(),
                retry_after: None,
            };
        }
    };

    let status = response.status();
    debug!("push response status: {status}");
    if status.is_success() {
        return SendOutcome::Accepted;
    }

    let retry_after = response
        .headers()
        .get(header::RETRY_AFTER)
        .and_then(|value| value.to_str().ok())
        .and_then(parse_retry_after);
    let body = read_body_snippet(response);
    let hint = match status {
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => " (check credentials and permissions)",
        StatusCode::NOT_FOUND => " (check the remote write URL)",
        _ => "",
    };
    let reason = format!("status {status}{hint}; response body: {body:?}");

    if is_rejection(status) {
        SendOutcome::Rejected(reason)
    } else {
        SendOutcome::Retry {
            reason,
            retry_after,
        }
    }
}

/// Status codes for which the block is dropped, because the remote storage will
/// not accept the same block on a retry. All other non-2xx codes (including 401/403/404,
/// matching vmagent so transient proxy/auth glitches do not lose data) are retried.
fn is_rejection(status: StatusCode) -> bool {
    matches!(
        status,
        StatusCode::BAD_REQUEST
            | StatusCode::CONFLICT
            | StatusCode::PAYLOAD_TOO_LARGE
            | StatusCode::UNSUPPORTED_MEDIA_TYPE
            | StatusCode::UNPROCESSABLE_ENTITY
    )
}

/// Parses a `Retry-After` value in seconds. The HTTP-date form is ignored.
fn parse_retry_after(value: &str) -> Option<Duration> {
    value.trim().parse::<u64>().ok().map(Duration::from_secs)
}

#[cfg(test)]
mod tests {
    use std::{
        cell::Cell,
        io::{BufRead, BufReader, Write},
        net::TcpListener,
        thread,
    };

    use prometheus_remote_write::{Label, Sample};

    use super::*;
    use crate::metrics::find_metric;

    const URL: &str = "http://localhost:9090/api/v1/write";
    const TIMEOUT: Duration = Duration::from_secs(30);

    fn no_jitter(d: Duration) -> Duration {
        d
    }

    fn retry() -> SendOutcome {
        SendOutcome::Retry {
            reason: "down".to_string(),
            retry_after: None,
        }
    }

    fn sample_timeseries() -> Vec<TimeSeries> {
        vec![TimeSeries {
            labels: vec![
                Label {
                    name: "__name__".to_string(),
                    value: "agemon_test".to_string(),
                },
                Label {
                    name: "hostname".to_string(),
                    value: "testhost".to_string(),
                },
            ],
            samples: vec![Sample {
                value: 1.0,
                timestamp: 1000,
            }],
        }]
    }

    /// Starts a one-shot HTTP server on localhost, reads one request (headers + body),
    /// sends `response`, and returns the captured request lines + raw body.
    fn spawn_mock_server(
        response: &'static str,
    ) -> (String, thread::JoinHandle<(String, Vec<u8>)>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut headers = String::new();
            let mut content_length = 0usize;
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                if line == "\r\n" || line.is_empty() {
                    break;
                }
                if let Some((k, v)) = line.split_once(':')
                    && k.eq_ignore_ascii_case("content-length")
                {
                    content_length = v.trim().parse().unwrap_or(0);
                }
                headers.push_str(&line);
            }
            let mut body = vec![0u8; content_length];
            reader.read_exact(&mut body).unwrap();
            stream.write_all(response.as_bytes()).unwrap();
            stream.flush().unwrap();
            (headers, body)
        });
        (format!("http://{addr}/api/v1/write"), handle)
    }

    #[test]
    fn test_new_rejects_invalid_url() {
        for url in ["not a url", "ftp://example.org/write", "file:///tmp/write"] {
            assert!(PushClient::new(url, None, 0, TIMEOUT).is_err());
        }
    }

    #[test]
    fn test_new_builds_basic_auth_header() {
        let auth = Some(BasicAuth {
            username: "user",
            password: "pass",
        });
        let client = PushClient::new(URL, auth, 0, TIMEOUT).unwrap();
        let auth = client.auth_header.expect("auth header should be set");
        assert_eq!(auth.to_str().unwrap(), "Basic dXNlcjpwYXNz");
        assert!(auth.is_sensitive());
    }

    #[test]
    fn test_new_without_auth() {
        let client = PushClient::new(URL, None, 0, TIMEOUT).unwrap();
        assert!(client.auth_header.is_none());
    }

    #[test]
    fn test_flush_sends_oldest_first_and_empties_queue() {
        let mut queue = PushQueue::new(1024);
        queue.enqueue(vec![1]);
        queue.enqueue(vec![2]);
        queue.enqueue(vec![3]);

        let now = Instant::now();
        let mut sent = Vec::new();
        let result = queue.flush(
            || now,
            no_jitter,
            |block| {
                sent.push(block.to_vec());
                SendOutcome::Accepted
            },
        );

        assert!(result.is_ok());
        assert_eq!(sent, [vec![1], vec![2], vec![3]]);
        assert!(queue.blocks.is_empty());
        assert_eq!(queue.bytes, 0);
        assert!(!queue.backlog_active);
        assert_eq!(queue.backlog_drained, 0);
        assert!(queue.last_success_timestamp_secs.is_some());
    }

    #[test]
    fn test_failed_block_stays_queued_and_stops_the_flush() {
        let mut queue = PushQueue::new(1024);
        queue.enqueue(vec![1]);
        queue.enqueue(vec![2]);

        let now = Instant::now();
        let mut attempts = 0;
        let result = queue.flush(
            || now,
            no_jitter,
            |_| {
                attempts += 1;
                retry()
            },
        );

        assert!(result.is_err());
        assert_eq!(attempts, 1);
        assert_eq!(queue.blocks, [vec![1], vec![2]]);
        assert_eq!(queue.failed_pushes, 1);
    }

    #[test]
    fn test_rejected_block_is_dropped_and_flush_continues() {
        let mut queue = PushQueue::new(1024);
        queue.enqueue(vec![1]);
        queue.enqueue(vec![2]);

        let now = Instant::now();
        let mut sent = Vec::new();
        let result = queue.flush(
            || now,
            no_jitter,
            |block| {
                sent.push(block.to_vec());
                if block == [1] {
                    SendOutcome::Rejected("bad".to_string())
                } else {
                    SendOutcome::Accepted
                }
            },
        );

        assert!(result.is_ok());
        assert_eq!(sent, [vec![1], vec![2]]);
        assert!(queue.blocks.is_empty());
        assert!(queue.next_attempt.is_none());
        assert_eq!(queue.dropped_blocks, 1);
    }

    #[test]
    fn test_backoff_doubles_and_skips_attempts_until_due() {
        let mut queue = PushQueue::new(1024);
        queue.enqueue(vec![1]);
        let start = Instant::now();

        assert!(queue.flush(|| start, no_jitter, |_| retry()).is_err());
        assert_eq!(queue.next_attempt, Some(start + RETRY_MIN_INTERVAL));
        assert_eq!(queue.retry_delay, RETRY_MIN_INTERVAL * 2);

        // Not due yet: no attempt.
        let mut attempts = 0;
        let result = queue.flush(
            || start + Duration::from_millis(500),
            no_jitter,
            |_| {
                attempts += 1;
                SendOutcome::Accepted
            },
        );
        assert!(result.is_ok());
        assert_eq!(attempts, 0);
        assert_eq!(queue.blocks.len(), 1);

        // Due: second failure uses the doubled delay.
        let second = start + Duration::from_secs(1);
        assert!(queue.flush(|| second, no_jitter, |_| retry()).is_err());
        assert_eq!(queue.next_attempt, Some(second + RETRY_MIN_INTERVAL * 2));

        // Success sets the backoff to its initial state.
        let third = second + Duration::from_secs(2);
        assert!(
            queue
                .flush(|| third, no_jitter, |_| SendOutcome::Accepted)
                .is_ok()
        );
        assert_eq!(queue.retry_delay, RETRY_MIN_INTERVAL);
        assert!(queue.next_attempt.is_none());
        assert!(queue.blocks.is_empty());
    }

    #[test]
    fn test_backoff_measured_after_slow_request_finishes() {
        let mut queue = PushQueue::new(1024);
        queue.enqueue(vec![1]);
        let start = Instant::now();
        let clock = Cell::new(start);

        let res = queue.flush(
            || clock.get(),
            no_jitter,
            |_| {
                // Simulate a 30s HTTP timeout before returning Retry.
                clock.set(start + Duration::from_secs(30));
                retry()
            },
        );
        assert!(res.is_err());
        assert_eq!(
            queue.next_attempt,
            Some(start + Duration::from_secs(30) + RETRY_MIN_INTERVAL)
        );
    }

    #[test]
    fn test_backoff_does_not_exceed_max_interval() {
        let mut queue = PushQueue::new(1024);
        queue.enqueue(vec![1]);
        let mut now = Instant::now();
        for _ in 0..20 {
            assert!(queue.flush(|| now, no_jitter, |_| retry()).is_err());
            now = queue.next_attempt.unwrap();
        }
        assert_eq!(queue.retry_delay, RETRY_MAX_INTERVAL);
    }

    #[test]
    fn test_retry_after_overrides_backoff_delay_with_a_limit() {
        let mut queue = PushQueue::new(1024);
        queue.enqueue(vec![1]);
        let now = Instant::now();

        let outcome = |secs| SendOutcome::Retry {
            reason: "busy".to_string(),
            retry_after: Some(Duration::from_secs(secs)),
        };

        assert!(queue.flush(|| now, no_jitter, |_| outcome(120)).is_err());
        assert_eq!(queue.next_attempt, Some(now + Duration::from_secs(120)));

        let later = now + Duration::from_secs(120);
        assert!(
            queue
                .flush(|| later, no_jitter, |_| outcome(u64::MAX))
                .is_err()
        );
        assert_eq!(queue.next_attempt, Some(later + RETRY_AFTER_MAX));
    }

    #[test]
    fn test_flush_caps_blocks_per_call_and_tracks_total_drained() {
        let mut queue = PushQueue::new(1024 * 1024);
        for i in 0..(MAX_BLOCKS_PER_FLUSH + 5) {
            queue.enqueue(vec![i as u8]);
        }

        let now = Instant::now();
        let mut sent = 0;
        let result = queue.flush(
            || now,
            no_jitter,
            |_| {
                sent += 1;
                SendOutcome::Accepted
            },
        );
        assert!(result.is_ok());
        assert_eq!(sent, MAX_BLOCKS_PER_FLUSH);
        assert_eq!(queue.blocks.len(), 5);
        assert!(queue.backlog_active);
        assert_eq!(queue.backlog_drained, MAX_BLOCKS_PER_FLUSH);

        // Second flush drains the remaining 5 and resets backlog tracking.
        let result = queue.flush(|| now, no_jitter, |_| SendOutcome::Accepted);
        assert!(result.is_ok());
        assert!(queue.blocks.is_empty());
        assert!(!queue.backlog_active);
        assert_eq!(queue.backlog_drained, 0);
    }

    #[test]
    fn test_record_stats_emits_last_success_only_after_success() {
        let mut queue = PushQueue::new(1024);
        let mut sink = MetricSink::new(1000, "testhost");
        queue.record_stats(&mut sink);
        let before = sink.into_series();
        assert!(find_metric(&before, "agemon_push_last_success_timestamp_seconds").is_empty());

        queue.enqueue(vec![1]);
        queue
            .flush(Instant::now, no_jitter, |_| SendOutcome::Accepted)
            .unwrap();
        let mut sink = MetricSink::new(2000, "testhost");
        queue.record_stats(&mut sink);
        let after = sink.into_series();
        let ts = find_metric(&after, "agemon_push_last_success_timestamp_seconds");
        assert_eq!(ts.len(), 1);
        assert!(ts[0].samples[0].value > 0.0);
    }

    #[test]
    fn test_enqueue_drops_oldest_blocks_over_the_byte_limit() {
        let mut queue = PushQueue::new(5);
        queue.enqueue(vec![1, 1]);
        queue.enqueue(vec![2, 2]);
        queue.enqueue(vec![3, 3]);

        assert_eq!(queue.blocks, [vec![2, 2], vec![3, 3]]);
        assert_eq!(queue.bytes, 4);
        assert_eq!(queue.dropped_blocks, 1);
    }

    #[test]
    fn test_enqueue_always_keeps_the_newest_block() {
        let mut queue = PushQueue::new(0);
        queue.enqueue(vec![1, 1]);
        queue.enqueue(vec![2, 2, 2]);

        assert_eq!(queue.blocks, [vec![2, 2, 2]]);
        assert_eq!(queue.bytes, 3);
        assert_eq!(queue.dropped_blocks, 1);
    }

    #[test]
    fn test_rejection_status_codes() {
        for code in [400, 409, 413, 415, 422] {
            assert!(is_rejection(StatusCode::from_u16(code).unwrap()), "{code}");
        }
        for code in [401, 403, 404, 408, 429, 500, 502, 503] {
            assert!(!is_rejection(StatusCode::from_u16(code).unwrap()), "{code}");
        }
    }

    #[test]
    fn test_parse_retry_after_accepts_seconds_only() {
        assert_eq!(parse_retry_after(" 30 "), Some(Duration::from_secs(30)));
        assert_eq!(parse_retry_after("Wed, 21 Oct 2026 07:28:00 GMT"), None);
        assert_eq!(parse_retry_after("-1"), None);
    }

    #[test]
    fn test_add_jitter_bounded() {
        let base = Duration::from_secs(4);
        for entropy in [0, 1, 500, 999, 1000, u32::MAX] {
            let jittered = add_jitter(base, entropy);
            assert!(jittered >= base);
            assert!(jittered <= Duration::from_secs(5));
        }
    }

    #[test]
    fn test_read_body_snippet_truncates_large_payloads() {
        let huge = "a".repeat(BODY_LOG_LIMIT * 10);
        let snippet = read_body_snippet(huge.as_bytes());
        assert_eq!(snippet.len(), BODY_LOG_LIMIT);
    }

    #[test]
    fn test_push_http_sends_remote_write_headers_and_snappy_body() {
        let (url, server) =
            spawn_mock_server("HTTP/1.1 204 No Content\r\nContent-Length: 0\r\n\r\n");
        let auth = Some(BasicAuth {
            username: "alice",
            password: "secret",
        });
        let mut client = PushClient::new(&url, auth, 1024 * 1024, TIMEOUT).unwrap();

        client.push(sample_timeseries(), || None).unwrap();
        let (headers, body) = server.join().unwrap();
        let lower = headers.to_ascii_lowercase();

        assert!(headers.starts_with("POST /api/v1/write HTTP/1.1\r\n"));
        assert!(lower.contains("content-type: application/x-protobuf\r\n"));
        assert!(lower.contains("content-encoding: snappy\r\n"));
        assert!(lower.contains("x-prometheus-remote-write-version: 0.1.0\r\n"));
        assert!(lower.contains("authorization: basic ywxpy2u6c2vjcmv0\r\n"));
        assert!(!body.is_empty());
        assert!(client.queue.blocks.is_empty());
    }

    #[test]
    fn test_push_http_503_with_retry_after_queues_block() {
        let (url, server) = spawn_mock_server(
            "HTTP/1.1 503 Service Unavailable\r\nRetry-After: 45\r\nContent-Length: 4\r\n\r\nbusy",
        );
        let mut client = PushClient::new(&url, None, 1024 * 1024, TIMEOUT).unwrap();

        assert!(client.push(sample_timeseries(), || None).is_err());
        let _ = server.join().unwrap();
        assert_eq!(client.queue.blocks.len(), 1);
        assert_eq!(client.queue.failed_pushes, 1);
        assert!(client.queue.next_attempt.is_some());
    }

    #[test]
    fn test_push_http_413_drops_block() {
        let (url, server) = spawn_mock_server(
            "HTTP/1.1 413 Payload Too Large\r\nContent-Length: 9\r\n\r\ntoo large",
        );
        let mut client = PushClient::new(&url, None, 1024 * 1024, TIMEOUT).unwrap();

        assert!(client.push(sample_timeseries(), || None).is_ok());
        let _ = server.join().unwrap();
        assert!(client.queue.blocks.is_empty());
        assert_eq!(client.queue.dropped_blocks, 1);
    }

    #[test]
    fn test_flush_on_shutdown_drains_queued_block() {
        let (url, server) =
            spawn_mock_server("HTTP/1.1 204 No Content\r\nContent-Length: 0\r\n\r\n");
        let mut client = PushClient::new(&url, None, 1024 * 1024, TIMEOUT).unwrap();
        let block = WriteRequest {
            timeseries: sample_timeseries(),
        }
        .encode_compressed()
        .unwrap();
        client.queue.enqueue(block);

        client.flush_on_shutdown(Instant::now() + Duration::from_secs(5));
        let _ = server.join().unwrap();
        assert!(client.queue.blocks.is_empty());
    }

    /// Starts a mock server that accepts one connection and never responds until
    /// the returned release sender is dropped.
    fn spawn_hanging_server() -> (String, mpsc::Sender<()>, thread::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let (release_tx, release_rx) = mpsc::channel::<()>();
        let handle = thread::spawn(move || {
            let (_stream, _) = listener.accept().unwrap();
            let _ = release_rx.recv();
        });
        (format!("http://{addr}/api/v1/write"), release_tx, handle)
    }

    #[test]
    fn test_push_aborts_hung_request_at_shutdown_deadline() {
        let (url, release, server) = spawn_hanging_server();
        let mut client = PushClient::new(&url, None, 1024 * 1024, Duration::from_secs(60)).unwrap();

        let start = Instant::now();
        let deadline = start + Duration::from_millis(250);
        let mut calls = 0usize;
        let result = client.push(sample_timeseries(), || {
            calls += 1;
            // First check (before sending) returns None; once in flight, shutdown is active.
            (calls > 1).then_some(deadline)
        });
        let elapsed = start.elapsed();

        drop(release);
        let _ = server.join();

        assert!(result.is_ok());
        assert!(elapsed < Duration::from_secs(2), "took {elapsed:?}");
        assert_eq!(client.queue.blocks.len(), 1);
        assert_eq!(client.queue.failed_pushes, 0);
    }

    #[test]
    fn test_flush_on_shutdown_respects_budget_when_server_hangs() {
        let (url, release, server) = spawn_hanging_server();
        let mut client = PushClient::new(&url, None, 1024 * 1024, Duration::from_secs(60)).unwrap();
        let block = WriteRequest {
            timeseries: sample_timeseries(),
        }
        .encode_compressed()
        .unwrap();
        client.queue.enqueue(block);

        let start = Instant::now();
        client.flush_on_shutdown(start + Duration::from_millis(250));
        let elapsed = start.elapsed();

        drop(release);
        let _ = server.join();

        assert!(elapsed < Duration::from_secs(2), "took {elapsed:?}");
        assert_eq!(client.queue.blocks.len(), 1);
    }

    #[test]
    fn test_flush_on_shutdown_skips_when_budget_exhausted() {
        let mut client = PushClient::new(URL, None, 1024 * 1024, TIMEOUT).unwrap();
        client.queue.enqueue(vec![1, 2, 3]);

        // Already expired deadline must return immediately without touching network.
        client.flush_on_shutdown(Instant::now());
        assert_eq!(client.queue.blocks.len(), 1);
        assert_eq!(client.queue.failed_pushes, 0);
    }
}
