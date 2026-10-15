.PHONY: all check fmt fmt-check lint test test-fixtures wasm-check web build clean help

all: check

help:
	@echo "Available targets:"
	@echo "  make check          - Run formatting check, clippy, and all tests"
	@echo "  make fmt            - Auto-format code with rustfmt"
	@echo "  make fmt-check      - Check formatting without modifying files"
	@echo "  make lint           - Run clippy with -D warnings"
	@echo "  make test           - Run all workspace tests"
	@echo "  make test-fixtures  - Run wolf-parsers fixture tests"
	@echo "  make wasm-check     - Check wolf-core, wolf-host and wolf-web for wasm32"
	@echo "  make web [DATA=dir] - Build the browser client (crates/wolf-web/pkg)"
	@echo "  make build          - Build workspace in debug mode"
	@echo "  make clean          - Remove cargo build artifacts"

check: fmt-check lint test wasm-check

fmt:
	cargo fmt

fmt-check:
	cargo fmt -- --check

lint:
	cargo clippy --workspace --all-targets -- -D warnings

test:
	cargo test --workspace

test-fixtures:
	cargo test -p wolf-parsers --test fixtures_test

wasm-check:
	cargo check -p wolf-core -p wolf-host -p wolf-web --target wasm32-unknown-unknown
	cargo clippy -p wolf-host -p wolf-web --target wasm32-unknown-unknown -- -D warnings

web:
	crates/wolf-web/build.sh $(DATA)

build:
	cargo build --workspace

setup-hooks:
	git config core.hooksPath .githooks

clean:
	cargo clean

