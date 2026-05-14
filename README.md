# Distributed Log Processing System

A distributed log processing system built in Rust, following a phased learning plan that goes deep on distributed systems fundamentals.

## Project Structure

```
distributed-log-system/
├── Cargo.toml              # Workspace root
├── Makefile                # Common commands
├── docker/
│   └── Dockerfile          # Multi-stage build
└── crates/
    ├── common/             # Shared types (LogEntry, errors)
    └── log-generator/      # Realistic log line generator
```

## Quick Start

```bash
# Build everything
cargo build

# Run tests
cargo test --workspace

# Generate 100 Apache-format logs at 50 lines/sec
cargo run -p dls-log-generator -- --rate 50 --count 100

# Generate JSON logs to a file as fast as possible
cargo run -p dls-log-generator --release -- --format json --rate 0 --count 100000 --output /tmp/logs.log

# See all options
cargo run -p dls-log-generator -- --help
```

## Log Generator

Generates realistic web server access logs with:

- **Configurable rate**: 0 (unlimited) to 100K+ lines/sec
- **Output formats**: Apache Combined Log Format or JSON
- **Realistic distributions**: Weighted HTTP methods, status codes, paths, user agents
- **Reproducible output**: Optional seed for deterministic generation
- **File or stdout**: Write to file for benchmarking, stdout for piping

### Example Output (Apache Combined)

```
192.168.45.12 - - [15/Jan/2024:10:30:00 +0000] "GET /api/v1/users HTTP/1.1" 200 3847 "https://example.com/" "Mozilla/5.0 ..."
```

## Development

```bash
make help          # Show all available commands
make test          # Run all tests
make lint          # Run clippy
make fmt           # Format code
make bench-throughput  # Benchmark max generation speed
```

## Phases

| Phase | Focus | Weeks |
|-------|-------|-------|
| 1 | Single-Machine Log Pipeline | 1–3 |
| 2 | Networking & Multi-Node Communication | 4–6 |
| 3 | Distributed Storage & Replication | 7–10 |
| 4 | Stream Processing & Real-Time Analytics | 11–13 |
| 5 | Production Hardening | 14–16 |
| 6 | Advanced Topics (Pick Your Path) | 17–20 |