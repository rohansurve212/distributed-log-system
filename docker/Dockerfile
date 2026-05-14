# Stage 1: Build
FROM rust:1.77-slim-bookworm AS builder

WORKDIR /app

# Copy workspace manifests first for layer caching
COPY Cargo.toml ./
COPY crates/common/Cargo.toml crates/common/
COPY crates/log-generator/Cargo.toml crates/log-generator/

# Create dummy source files so cargo can resolve dependencies
RUN mkdir -p crates/common/src && echo "pub fn dummy() {}" > crates/common/src/lib.rs && \
    mkdir -p crates/log-generator/src && echo "fn main() {}" > crates/log-generator/src/main.rs && \
    echo "" > crates/log-generator/src/lib.rs

# Build dependencies (this layer is cached unless Cargo.toml changes)
RUN cargo build --release -p dls-log-generator 2>/dev/null || true

# Now copy actual source code
COPY crates/common/src crates/common/src
COPY crates/log-generator/src crates/log-generator/src

# Build the real binary
RUN cargo build --release -p dls-log-generator

# Stage 2: Runtime
FROM debian:bookworm-slim

RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates && \
    rm -rf /var/lib/apt/lists/*

COPY --from=builder /app/target/release/log-generator /usr/local/bin/log-generator

ENTRYPOINT ["log-generator"]
CMD ["--rate", "100", "--count", "50"]