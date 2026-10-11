# EasyWolf Development Recipes
# Run `just` to see available recipes, or `just check` to run all quality gates.

# Default recipe lists all available commands
default:
    @just --list

# Run all quality checks: formatting, linting, and tests
check: fmt-check lint test

# Verify code formatting without making changes
fmt-check:
    cargo fmt -- --check

# Format all workspace code in place
fmt:
    cargo fmt

# Run clippy with strict workspace lints (warnings treated as errors)
lint:
    cargo clippy --workspace --all-targets -- -D warnings

# Run all workspace unit, integration, and doc tests
test:
    cargo test --workspace

# Run wolf-parsers test fixtures specifically
test-fixtures:
    cargo test -p wolf-parsers --test fixtures_test

# Build the desktop executable in debug mode
build:
    cargo build --workspace

# Configure git to use project hooks (.githooks)
setup-hooks:
    git config core.hooksPath .githooks

# Clean build artifacts
clean:
    cargo clean

