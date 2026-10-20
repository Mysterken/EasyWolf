# The game the browser client is built with: the Sample Game when present.
DATA ?= $(wildcard .targets/wolf_game/Data)
# Port of the local web server (bound to 127.0.0.1 only).
WEB_PORT ?= 8080

.PHONY: all check fmt fmt-check lint test test-fixtures wasm-check audit audit-text web web-serve build clean help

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
	@echo "  make audit          - Audit the Sample Game: dialogue typography, a headless"
	@echo "                       walkthrough, scene invariants, audio and speech assets"
	@echo "  make audit-text     - Same as audit (the text report; fails on any finding)"
	@echo "  make web [DATA=dir] - Build the browser client (crates/wolf-web/pkg)"
	@echo "  make web-serve      - Build it and serve it on http://127.0.0.1:$(WEB_PORT)/"
	@echo "                       (DATA=dir, WEB_PORT=port; DATA defaults to the Sample Game)"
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

audit: audit-text

audit-text:
	cargo run -p wolf-host --example inspect_typography -- --audit-game

web:
	crates/wolf-web/build.sh $(DATA)

web-serve: web
	@echo "Serving the browser client on http://127.0.0.1:$(WEB_PORT)/ (Ctrl+C stops)"
	python3 -m http.server --directory crates/wolf-web --bind 127.0.0.1 $(WEB_PORT)

build:
	cargo build --workspace

setup-hooks:
	git config core.hooksPath .githooks

clean:
	cargo clean

