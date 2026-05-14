.PHONY: build test run clean fmt lint docker-build docker-run help

# Default target
help: ## Show this help message
	@grep -E '^[a-zA-Z_-]+:.*?## .*$$' $(MAKEFILE_LIST) | sort | \
		awk 'BEGIN {FS = ":.*?## "}; {printf "\033[36m%-20s\033[0m %s\n", $$1, $$2}'

build: ## Build all crates in release mode
	cargo build --release

build-debug: ## Build all crates in debug mode
	cargo build

test: ## Run all tests
	cargo test --workspace

test-verbose: ## Run all tests with output
	cargo test --workspace -- --nocapture

run-generator: ## Run log generator (use ARGS="" to pass arguments)
	cargo run -p dls-log-generator -- $(ARGS)

fmt: ## Format all code
	cargo fmt --all

fmt-check: ## Check formatting without modifying
	cargo fmt --all -- --check

lint: ## Run clippy lints
	cargo clippy --workspace -- -D warnings

clean: ## Clean build artifacts
	cargo clean

# Example commands
demo-stdout: ## Generate 100 logs to stdout at 50/sec
	cargo run -p dls-log-generator -- --rate 50 --count 100

demo-file: ## Generate 10K logs to /tmp/test.log as fast as possible
	cargo run -p dls-log-generator --release -- --rate 0 --count 10000 --output /tmp/test.log

demo-json: ## Generate 20 JSON logs to stdout
	cargo run -p dls-log-generator -- --format json --count 20 --rate 10

bench-throughput: ## Benchmark max throughput (100K lines to file)
	cargo run -p dls-log-generator --release -- --rate 0 --count 100000 --output /tmp/bench.log

# Docker targets
docker-build: ## Build Docker image
	docker build -t dls-log-generator -f docker/Dockerfile .

docker-run: ## Run log generator in Docker
	docker run --rm dls-log-generator $(ARGS) 