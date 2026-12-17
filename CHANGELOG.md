# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.1.6](https://github.com/sakti/agemon/compare/v0.1.5...v0.1.6) - 2026-12-17

### Added

- *(nix)* add agemon-bin for prebuilt Linux releases

## [0.1.5](https://github.com/sakti/agemon/compare/v0.1.4...v0.1.5) - 2026-12-16

### Fixed

- harden CLI validation, Linux metrics accuracy, and push pipeline
- use Grafana rate intervals for network and CPU steal queries
- derive Linux disk I/O rates from device counters

## [0.1.4](https://github.com/sakti/agemon/compare/v0.1.3...v0.1.4) - 2026-12-15

### Fixed

- parse /proc/pressure/cpu without a full line

## [0.1.3](https://github.com/sakti/agemon/compare/v0.1.2...v0.1.3) - 2026-12-15

### Added

- build and publish RPM packages for Linux

## [0.1.2](https://github.com/sakti/agemon/compare/v0.1.1...v0.1.2) - 2026-12-11

### Fixed

- bound in-flight push and shutdown flush to a 5s shutdown budget
- address code review findings across metrics, push, shutdown, and Nix modules
- harden push retries, add AGEMON_INTERVAL, self-metrics, and graceful shutdown
- sort remote write labels, deduplicate series, and optimize collectors

### Other

- encapsulate shutdown flush logic inside PushQueue
- add Apache-2.0 license
- harden packaging, add NixOS/macOS modules, release profile, and CI checks

## [0.1.1](https://github.com/sakti/agemon/compare/v0.1.0...v0.1.1) - 2026-12-07

### Added

- package Linux releases for Debian and Ubuntu

### Other

- Use host build tools and a dedicated musl target compiler
- Compile native Rust dependencies in the musl build environment
- Build Debian packages with the Nix flake

## [0.1.0](https://github.com/sakti/agemon/releases/tag/v0.1.0) - 2026-12-07

### Added

- add cpu throttling signals row to grafana dashboard
- add conntrack and tcp listen queue metrics
- [**breaking**] add cpu modes, disk io, inodes, link state and clock sync metrics
- queue failed pushes and retry them like vmagent
- add --hostname option, document docker usage
- add collect_procfs_metrics
- collect process metrics
- add temperature metrics
- log error if not 204 http status
- add disk io metric
- add code formatting
- add more metric
- add nix flake build
- implement basic metric push
- replace whoami with sysinfo

### Fixed

- label processes named MainThread by their executable
- address codebase audit findings
- address code review findings
- fix linux build(2)
- fix linux build
- split sys.refresh_all()
- skip threads
- use system sh in flake execstartpre
- use ExecStartPre and EnvironmentFile for systemd service

### Other

- Automate Linux binary releases with release-plz
- Encapsulate system sampling in MetricsCollector
- update rust-overlay to Rust 1.100.0
- update cargo and nix dependencies
- nix flake update
- add MetricSink and PushClient, add docker image
- pin github action
- use rustc 1.95
- restructure code
- update crates features
- remove unnecessary dependency
- nix flake update
- test build in linux
- update grafana dashboard
- add temperature panels
- use password file for env file
- reuse connection pool
- add grafana dashboard
- reset dependency
- initial commit
