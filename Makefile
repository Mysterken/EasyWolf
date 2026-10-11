.PHONY: all check fmt fmt-check lint test test-fixtures build clean help

all: check

help:
	@echo "Available targets:"
	@echo "  make check          - Run formatting check, clippy, and all tests"
	@echo "  make fmt            - Auto-format code with rustfmt"
	@echo "  make fmt-check      - Check formatting without modifying files"
	@echo "  make lint           - Run clippy with -D warnings"
	@echo "  make test           - Run all workspace tests"
	@echo "  make test-fixtures  - Run wolf-parsers fixture tests"
	@echo "  make build          - Build workspace in debug mode"
	@echo "  make clean          - Remove cargo build artifacts"

check: fmt-check lint test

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

build:
	cargo build --workspace

setup-hooks:
	git config core.hooksPath .githooks

clean:
	cargo clean

