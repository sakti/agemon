# AgeMon

A lightweight agent that collects system metrics and pushes them to Prometheus via remote write.

## Metrics

### CPU

| Metric | Type | Labels | Description |
|--------|------|--------|-------------|
| `agemon_cpu_usage_percent` | gauge | - | Global CPU usage percentage (0-100) |
| `agemon_cpu_count` | gauge | - | Number of logical CPU cores |
| `agemon_cpu_core_usage_percent` | gauge | `cpu` | Per-core CPU usage percentage |
| `agemon_cpu_seconds_total` | counter | `mode` | CPU time of all cores together, by mode (`user`, `nice`, `system`, `idle`, `iowait`, `irq`, `softirq`, `steal`), from `/proc/stat` (Linux only) |

### Memory

| Metric | Type | Labels | Description |
|--------|------|--------|-------------|
| `agemon_memory_total_bytes` | gauge | - | Total physical memory in bytes |
| `agemon_memory_used_bytes` | gauge | - | Used physical memory in bytes |
| `agemon_memory_free_bytes` | gauge | - | Free physical memory in bytes |
| `agemon_memory_available_bytes` | gauge | - | Available memory (includes cached/buffered) |
| `agemon_memory_usage_ratio` | gauge | - | Memory usage ratio (0.0-1.0) |
| `agemon_memory_buffers_bytes` | gauge | - | Memory used for block device buffers (`/proc/meminfo`, Linux only) |
| `agemon_memory_cached_bytes` | gauge | - | Page cache memory (`/proc/meminfo`, Linux only) |
| `agemon_memory_slab_bytes` | gauge | - | Kernel slab allocator memory (`/proc/meminfo`, Linux only) |
| `agemon_memory_slab_reclaimable_bytes` | gauge | - | Reclaimable kernel slab memory (`/proc/meminfo`, Linux only) |
| `agemon_memory_dirty_bytes` | gauge | - | Memory waiting to be written back to disk (`/proc/meminfo`, Linux only) |
| `agemon_memory_writeback_bytes` | gauge | - | Memory actively being written back to disk (`/proc/meminfo`, Linux only) |
| `agemon_swap_total_bytes` | gauge | - | Total swap space in bytes |
| `agemon_swap_used_bytes` | gauge | - | Used swap space in bytes |
| `agemon_swap_free_bytes` | gauge | - | Free swap space in bytes |
| `agemon_swap_usage_ratio` | gauge | - | Swap usage ratio (0.0-1.0) |

### Disk

| Metric | Type | Labels | Description |
|--------|------|--------|-------------|
| `agemon_disk_total_bytes` | gauge | `mount_point`, `device`, `fs_type` | Total disk space in bytes |
| `agemon_disk_available_bytes` | gauge | `mount_point`, `device`, `fs_type` | Available disk space in bytes |
| `agemon_disk_used_bytes` | gauge | `mount_point`, `device`, `fs_type` | Total minus available bytes, including blocks reserved for privileged users |
| `agemon_disk_usage_ratio` | gauge | `mount_point`, `device`, `fs_type` | Disk usage ratio (0.0-1.0) |
| `agemon_disk_is_removable` | gauge | `mount_point`, `device`, `fs_type` | Whether disk is removable (1=yes, 0=no) |
| `agemon_disk_is_read_only` | gauge | `mount_point`, `device`, `fs_type` | Whether the filesystem is mounted read-only (1=yes, 0=no) |
| `agemon_disk_inodes_total` | gauge | `mount_point`, `device`, `fs_type` | Total inodes of the filesystem (not emitted for filesystems that report 0, for example btrfs and vfat) |
| `agemon_disk_inodes_free` | gauge | `mount_point`, `device`, `fs_type` | Free inodes of the filesystem |

On Linux, `tmpfs` mounts such as `/tmp` and `/dev/shm` are included. Network filesystems (NFS, CIFS) are not.

### Disk I/O

| Metric | Type | Labels | Description |
|--------|------|--------|-------------|
| `agemon_disk_io_read_bytes_total` | counter | `device` | Bytes read from the block device since boot |
| `agemon_disk_io_written_bytes_total` | counter | `device` | Bytes written to the block device since boot |
| `agemon_disk_io_reads_completed_total` | counter | `device` | Read operations completed |
| `agemon_disk_io_writes_completed_total` | counter | `device` | Write operations completed |
| `agemon_disk_io_read_time_seconds_total` | counter | `device` | Time spent on read operations |
| `agemon_disk_io_write_time_seconds_total` | counter | `device` | Time spent on write operations |
| `agemon_disk_io_time_seconds_total` | counter | `device` | Time during which the device had I/O in progress (the rate is the device utilisation) |
| `agemon_disk_io_time_weighted_seconds_total` | counter | `device` | Weighted I/O time (the rate is the average queue length) |
| `agemon_disk_io_read_bytes_per_sec` | gauge | - | Bytes read per second, averaged over the last collection interval |
| `agemon_disk_io_written_bytes_per_sec` | gauge | - | Bytes written per second, averaged over the last collection interval |

The metrics with a `device` label come from `/proc/diskstats` (Linux only). Only whole devices are reported: partitions and `loop`, `ram` and `zram` devices are skipped.

On Linux, both disk I/O rates sum the changes in the corresponding per-device byte counters over the collection interval. Newly detected devices contribute zero until the next sample. Rates include only devices with an empty `/sys/block/<device>/slaves` directory. Stacked devices such as LVM volumes and software RAID arrays still expose counters, but only their underlying disks contribute to host rates. Devices with unreadable dependency information are excluded from rates. On other platforms, rates sum I/O from visible processes and can miss processes that exit between samples.

### Network

| Metric | Type | Labels | Description |
|--------|------|--------|-------------|
| `agemon_network_received_bytes_total` | counter | `interface` | Total bytes received on interface |
| `agemon_network_transmitted_bytes_total` | counter | `interface` | Total bytes transmitted on interface |
| `agemon_network_received_packets_total` | counter | `interface` | Total packets received on interface |
| `agemon_network_transmitted_packets_total` | counter | `interface` | Total packets transmitted on interface |
| `agemon_network_received_errors_total` | counter | `interface` | Total receive errors on interface |
| `agemon_network_transmitted_errors_total` | counter | `interface` | Total transmit errors on interface |
| `agemon_network_received_dropped_total` | counter | `interface` | Received packets dropped (Linux only) |
| `agemon_network_transmitted_dropped_total` | counter | `interface` | Transmitted packets dropped (Linux only) |
| `agemon_network_up` | gauge | `interface` | 1 when the operational state of the interface is `up` (Linux only; loopback and tunnel interfaces usually report `unknown`, which gives 0) |
| `agemon_network_carrier` | gauge | `interface` | 1 when the interface has a link (Linux only; not emitted when the interface is administratively down) |
| `agemon_network_speed_bytes` | gauge | `interface` | Link speed in bytes per second (Linux only; not emitted when the interface reports no speed) |

### Temperature

| Metric | Type | Labels | Description |
|--------|------|--------|-------------|
| `agemon_temperature_celsius` | gauge | `sensor` | Current temperature of the sensor |
| `agemon_temperature_highest_celsius` | gauge | `sensor` | Highest temperature that was measured on the sensor (this is not a limit of the sensor) |
| `agemon_temperature_critical_celsius` | gauge | `sensor` | Critical threshold temperature (only emitted if available) |

### System

| Metric | Type | Labels | Description |
|--------|------|--------|-------------|
| `agemon_system_uptime_seconds` | gauge | - | System uptime in seconds |
| `agemon_system_boot_time_seconds` | gauge | - | System boot time as Unix timestamp |
| `agemon_load_average_1m` | gauge | - | 1-minute load average |
| `agemon_load_average_5m` | gauge | - | 5-minute load average |
| `agemon_load_average_15m` | gauge | - | 15-minute load average |
| `agemon_info` | gauge | `os_name`, `os_version`, `kernel_version`, `arch`, `version` | System information (always 1). `version` is the AgeMon version. |

### Agent

| Metric | Type | Labels | Description |
|--------|------|--------|-------------|
| `agemon_collection_duration_seconds` | gauge | - | Duration of the metric collection cycle in seconds |
| `agemon_push_queue_bytes` | gauge | - | Current size of the in-memory failed-push queue in bytes |
| `agemon_push_queue_blocks` | gauge | - | Current number of blocks queued for retry |
| `agemon_push_dropped_blocks_total` | counter | - | Blocks dropped due to queue overflow or permanent HTTP rejection |
| `agemon_push_failures_total` | counter | - | Failed push attempts that triggered a retry |
| `agemon_push_last_success_timestamp_seconds` | gauge | - | Unix timestamp of the last accepted push (emitted once at least one push succeeds) |

The `agemon_push_*` metrics reflect the push queue state just before the current cycle's push, and the `*_total` counters reset to `0` on process restart.

### Processes

Emitted only when `--top-processes` is greater than `0`. Processes are grouped by name.

| Metric | Type | Labels | Description |
|--------|------|--------|-------------|
| `agemon_process_count` | gauge | - | Number of processes (threads are not counted) |
| `agemon_process_cpu_usage_percent` | gauge | `process` | CPU usage of the top N process names (100 = one full core). The remaining processes are summed in `process="other"` |
| `agemon_process_memory_bytes` | gauge | `process` | Summed RSS for each of the top N process names. Shared pages can count once per process. The remaining processes are summed in `process="other"` |

### Linux only (`/proc`)

A metric is skipped when its source is not available (for example, PSI on old kernels). In that case `agemon_source_success` for the source is `0`.

| Metric | Type | Labels | Description |
|--------|------|--------|-------------|
| `agemon_source_success` | gauge | `source` | 1 when the last read of the source was successful, 0 when it failed. `source` is the path of the file (for example `/proc/stat`) or `adjtimex`. |
| `agemon_tcp_connections` | gauge | `state` | IPv4 TCP sockets by state (`established`, `listen`, `time_wait`, `close_wait`, `other`) |
| `agemon_tcp6_connections` | gauge | `state` | IPv6 TCP sockets by state |
| `agemon_file_descriptors_allocated` | gauge | - | Allocated file handles (`/proc/sys/fs/file-nr`) |
| `agemon_file_descriptors_max` | gauge | - | Maximum number of file handles |
| `agemon_context_switches_total` | counter | - | Context switches since boot |
| `agemon_processes_forked_total` | counter | - | Processes and threads created since boot |
| `agemon_procs_running` | gauge | - | Runnable processes |
| `agemon_procs_blocked` | gauge | - | Processes blocked on I/O |
| `agemon_psi_cpu_some_avg10`, `_avg60`, `_avg300` | gauge | - | CPU pressure stall averages (percent) |
| `agemon_psi_cpu_some_seconds_total` | counter | - | Total CPU stall time in seconds |
| `agemon_psi_memory_{some,full}_avg10`, `_avg60`, `_avg300` | gauge | - | Memory pressure stall averages (percent) |
| `agemon_psi_memory_{some,full}_seconds_total` | counter | - | Total memory stall time in seconds |
| `agemon_psi_io_{some,full}_avg10`, `_avg60`, `_avg300` | gauge | - | I/O pressure stall averages (percent) |
| `agemon_psi_io_{some,full}_seconds_total` | counter | - | Total I/O stall time in seconds |
| `agemon_vmstat_pgfault_total`, `agemon_vmstat_pgmajfault_total` | counter | - | Page faults and major page faults |
| `agemon_vmstat_pgpgin_total`, `agemon_vmstat_pgpgout_total` | counter | - | Data paged in and out (KiB) |
| `agemon_vmstat_pswpin_total`, `agemon_vmstat_pswpout_total` | counter | - | Pages swapped in and out |
| `agemon_vmstat_oom_kill_total` | counter | - | OOM kills |
| `agemon_tcp_retrans_segs_total` | counter | - | TCP segments retransmitted |
| `agemon_tcp_in_segs_total`, `agemon_tcp_out_segs_total` | counter | - | TCP segments received and sent |
| `agemon_tcp_active_opens_total`, `agemon_tcp_passive_opens_total` | counter | - | TCP connections opened actively and passively |
| `agemon_tcp_curr_estab` | gauge | - | Currently established TCP connections |
| `agemon_udp_in_datagrams_total`, `agemon_udp_out_datagrams_total` | counter | - | UDP datagrams received and sent |
| `agemon_udp_in_errors_total` | counter | - | UDP receive errors |
| `agemon_tcp_listen_overflows_total` | counter | - | Connections dropped because the accept queue of a listening socket was full (`TcpExt:ListenOverflows` in `/proc/net/netstat`) |
| `agemon_tcp_listen_drops_total` | counter | - | Connections dropped by a listening socket for any reason, overflows included (`TcpExt:ListenDrops`) |
| `agemon_conntrack_entries` | gauge | - | Entries in the connection tracking table (`/proc/sys/net/netfilter/nf_conntrack_count`). Only when the `nf_conntrack` module is loaded. |
| `agemon_conntrack_entries_limit` | gauge | - | Size limit of the connection tracking table (`nf_conntrack_max`). New connections are dropped when the table is full. |
| `agemon_entropy_available` | gauge | - | Available entropy in bits |
| `agemon_timex_sync_status` | gauge | - | 1 when the kernel reports that the clock is synchronised (by NTP, chrony or systemd-timesyncd), 0 when it is not |
| `agemon_timex_offset_seconds` | gauge | - | Offset between the local clock and the time source |
| `agemon_timex_maxerror_seconds` | gauge | - | Maximum error of the clock. It increases continuously when the clock is not synchronised. |

All metrics include a `hostname` label.

## Installation

### Debian and Ubuntu

To build the package from source on x86-64 or ARM64 Linux with Nix, run
`nix build .#deb`. The installable package is in `result/*.deb`.

Download the `.deb` matching `dpkg --print-architecture` (`amd64` or
`arm64`) and `SHA256SUMS` from [GitHub Releases](https://github.com/sakti/agemon/releases).
In a directory containing those two files, run:

```sh
sha256sum --check --ignore-missing SHA256SUMS
sudo apt install ./agemon_*.deb
sudoedit /etc/agemon/agemon.env
sudo systemctl enable --now agemon
```

Set the endpoint and any credentials as described below before starting.
Upgrades preserve local configuration and automatically restart the service if
it is already running.

### Fedora and RHEL

Build from source with `nix build .#rpm` on x86-64 or ARM64 Linux. The package
is in `result/*.rpm`.

Or download the RPM matching `uname -m` (`x86_64` or `aarch64`) and `SHA256SUMS`
from [GitHub Releases](https://github.com/sakti/agemon/releases). In a directory
containing those two files, verify the checksum with
`sha256sum --check --ignore-missing SHA256SUMS`.

Use `dnf` to install the package and any missing dependencies.

```sh
sudo dnf install ./agemon-*.rpm
```

If `ca-certificates` and `systemd` are already installed, you can use `rpm`
instead to install or upgrade Agemon.

```sh
sudo rpm -Uvh ./agemon-*.rpm
```

Set the endpoint and any credentials before starting the service.

```sh
sudoedit /etc/agemon/agemon.env
sudo systemctl enable --now agemon
```

Upgrades preserve local configuration and restart the service if it is running.

### Linux release tarball

From [GitHub Releases](https://github.com/sakti/agemon/releases), download
`SHA256SUMS` and the Linux tarball matching `uname -m` (`x86_64` or
`aarch64`). In a directory containing just those downloads, run:

```sh
sha256sum --check --ignore-missing SHA256SUMS
tar -xzf agemon-*.tar.gz
cd agemon-*-unknown-linux-musl
sudo install -m 0755 agemon /usr/local/bin/agemon
```

On a systemd host, install the service and initialize its configuration:

```sh
sudo install -m 0644 agemon.service /etc/systemd/system/agemon.service
sudo install -d /etc/agemon
sudo test -e /etc/agemon/agemon.env || sudo install -m 0600 agemon.env.example /etc/agemon/agemon.env
sudoedit /etc/agemon/agemon.env
```

Set `AGEMON_REMOTE_WRITE_URL` to the receiver's full write URL. For
self-hosted Prometheus, enable `--web.enable-remote-write-receiver` on
the server and use the path `/api/v1/write`.

AgeMon rejects partial Basic authentication settings at startup. For Basic authentication, use HTTPS, set `AGEMON_REMOTE_WRITE_USERNAME`
in the env file, and store the raw password in a root-owned mode-0600
file at `/etc/agemon/password`. On systemd 247 or newer, add this drop-in
with `sudo systemctl edit agemon`:

```ini
[Service]
LoadCredential=remote-write-password:/etc/agemon/password
Environment="AGEMON_REMOTE_WRITE_PASSWORD_FILE=%d/remote-write-password"
```

```sh
sudo systemctl daemon-reload
sudo systemctl enable --now agemon
sudo journalctl -u agemon -n 30
```

Query `agemon_info` on the receiver to verify delivery. Restart the service
after changing credentials, configuration, or the binary. On other init
systems, configure the supervisor to run `/usr/local/bin/agemon` with the
same environment variables.

### Using Cargo

```bash
cargo build --release
```

### Using Nix

On x86-64 and ARM64 Linux, install the prebuilt GitHub release without compiling Rust:

```bash
nix profile install github:sakti/agemon#agemon-bin
```

The release workflow updates the version and SHA-256 hashes in
`packaging/linux/release.json` on main after each stable release. A locked flake input
keeps its pinned binary until you update the input.

The default package builds from source on Linux and macOS:

```bash
nix build
```

Or run directly:

```bash
nix run
```

## Usage

```bash
agemon [OPTIONS]
```

### Options

| Option | Environment Variable | Description | Default |
|--------|---------------------|-------------|---------|
| `-i, --interval` | `AGEMON_INTERVAL` | Interval between metric collections in seconds (minimum `1`) | `15` |
| `-r, --remote-write-url` | `AGEMON_REMOTE_WRITE_URL` | Prometheus remote write endpoint URL | `http://localhost:9090/api/v1/write` |
| `-u, --username` | `AGEMON_REMOTE_WRITE_USERNAME` | Username for Basic authentication (optional) | - |
| `-p, --password` | `AGEMON_REMOTE_WRITE_PASSWORD` | Password for Basic authentication (optional) | - |
| `--password-file` | `AGEMON_REMOTE_WRITE_PASSWORD_FILE` | File containing only the password (trailing newline ignored); conflicts with `--password` | - |
| `-t, --top-processes` | `AGEMON_TOP_PROCESSES` | Number of top processes to report by CPU and memory (`0` disables) | `10` |
| `--hostname` | `AGEMON_HOSTNAME` | Value of the `hostname` label | system hostname |
| `--max-queue-bytes` | `AGEMON_MAX_QUEUE_BYTES` | Maximum size of the in-memory queue for failed pushes, in bytes (`0` keeps only the newest block) | `8388608` |
| `--push-timeout` | `AGEMON_PUSH_TIMEOUT` | HTTP request timeout for pushing metrics in seconds (minimum `1`) | `30` |

### Examples

Push metrics to local Prometheus every 15 seconds (no auth):

```bash
agemon
```

Push metrics with authentication:

```bash
agemon -u myuser -p mypass -r https://prometheus.example.com/api/v1/write
```

Using environment variables:

```bash
export AGEMON_REMOTE_WRITE_URL=https://prometheus.example.com/api/v1/write
export AGEMON_REMOTE_WRITE_USERNAME=myuser
export AGEMON_REMOTE_WRITE_PASSWORD=mypass
agemon -i 30
```

### Failed pushes

Each collection is encoded as one block. AgeMon handles a failed push almost the same as
`vmagent`:

- A block that the remote storage did not receive (network error, timeout, `429`, `5xx` or
  other unexpected status) stays in an in-memory queue. AgeMon sends the queue again on
  a subsequent collection, oldest block first, so the samples arrive in timestamp order.
- After a failure, AgeMon waits before the next attempt. The delay starts at 1 second and
  doubles on each consecutive failure (with up to 25% jitter), to a maximum of 60 seconds.
  A `Retry-After` response header in seconds overrides the delay.
- A block that gets a `400`, `409`, `413`, `415` or `422` response is dropped, because a
  retry cannot succeed. The log shows a truncated snippet of the response body.
- When the queue is larger than `--max-queue-bytes`, AgeMon drops the oldest blocks.
- The queue is not written to disk. On `SIGTERM`/`SIGINT`, AgeMon spends at most 5 seconds
  total waiting for an in-flight push and flushing queued blocks (skipped if retry backoff
  is active) before exiting; any remaining queued blocks are lost on restart.

The remote storage must accept old samples for late blocks to be stored.

### Logging

AgeMon logs at `info` level by default. Set `RUST_LOG` to change the level, for example
`RUST_LOG=agemon=debug` to see skipped `/proc` sources and push response statuses.

## Docker

On Linux, the flake builds a static (musl) Docker image:

```bash
nix build .#docker
docker load < result
```

A container sees only its own namespaces. To monitor the host, share the host namespaces
and set the hostname label:

```bash
docker run -d --name agemon \
  --pid=host --net=host --uts=host \
  -e AGEMON_REMOTE_WRITE_URL=https://prometheus.example.com/api/v1/write \
  -e AGEMON_HOSTNAME="$(hostname)" \
  agemon:latest
```

- `--pid=host` shows the host processes (process metrics).
- `--net=host` shows the host network interfaces, TCP/UDP connections and SNMP counters.
- `--uts=host` gives the host hostname. You can also set `AGEMON_HOSTNAME`.
- Disk metrics show the mounts that the container can see. Bind-mount the host
  filesystems (read-only) if you need them.

## NixOS and Home Manager Modules

Add to your flake inputs:

```nix
{
  inputs.agemon.url = "github:sakti/agemon";
}
```

To use the prebuilt Linux release with either module, set this option:

```nix
services.agemon.package = inputs.agemon.packages.${pkgs.stdenv.hostPlatform.system}.agemon-bin;
```

### NixOS (system service)

```nix
{
  imports = [inputs.agemon.nixosModules.default];

  services.agemon = {
    enable = true;
    interval = 15;
    remoteWriteUrl = "https://prometheus.example.com/api/v1/write";
    username = "myuser";
    passwordFile = "/run/secrets/agemon-password"; # loaded via systemd LoadCredential
    # hostname = "my-host"; # optional, default is the system hostname
    # topProcesses = 10; # optional, 0 disables the process metrics
    # maxQueueBytes = 8388608; # optional, in-memory queue limit for failed pushes
    # pushTimeout = 30; # optional, HTTP timeout in seconds
    # environmentFile = "/run/secrets/agemon-env"; # optional, KEY=value lines
  };
}
```

### Home Manager (Linux systemd user service / macOS launchd agent)

```nix
{
  imports = [inputs.agemon.homeManagerModules.default];

  services.agemon = {
    enable = true;
    interval = 15;
    remoteWriteUrl = "https://prometheus.example.com/api/v1/write";
    username = "myuser";
    passwordFile = "/run/secrets/agemon-password"; # raw secret, e.g. from sops-nix/agenix
    # hostname = "my-host"; # optional, default is the system hostname
    # topProcesses = 10; # optional, 0 disables the process metrics
    # maxQueueBytes = 8388608; # optional, in-memory queue limit for failed pushes
    # pushTimeout = 30; # optional, HTTP timeout in seconds
    # environmentFile = "/run/secrets/agemon-env"; # optional, KEY=value lines (Linux only)
  };
}
```

## Grafana Dashboard

Import `grafana-dashboard.json` into Grafana for a pre-built dashboard with:

- System overview (CPU, memory, swap, uptime, cores, process count)
- CPU usage and per-core breakdown
- Load averages (1m, 5m, 15m)
- Memory and swap usage over time
- Disk usage by mount point
- Disk I/O read/write rates
- Network receive/transmit rates, packets, and errors
- Top processes by CPU and memory
- Temperature sensors

The dashboard includes variables for datasource and hostname filtering.

The network and CPU steal panels use Grafana’s `$__rate_interval`. Set the
Prometheus data source’s **Scrape interval** to match Agemon’s collection
interval (default `15s`). If the data source is shared, you can instead set
**Min step** on those queries to the Agemon interval, for example `60s`
when running with `--interval 60`.

## Releasing

Pushes to `main` let release-plz open or update a release PR with the
Cargo version and changelog. Enable **Allow GitHub Actions to create and
approve pull requests** in the repository's Actions settings. Review and
merge the release PR to create the matching `v<version>` tag. The workflow
then builds Linux tarballs, Debian packages, and RPMs and publishes them with checksums on
GitHub Releases. If packaging fails after tagging, run **Linux release**
manually from Actions with the existing tag.

## Development

Enter the development shell:

```bash
nix develop
```

### Formatting

Format code using rustfmt:

```bash
cargo fmt
```

Check formatting without applying changes:

```bash
cargo fmt --check
```

### Tests and lints

```bash
cargo test
cargo clippy --all-targets -- -D warnings
```

`nix flake check` runs the build, the tests, clippy and the format check together.
