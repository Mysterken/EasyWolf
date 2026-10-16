# EasyWolf Development Recipes
# Run `just` to see available recipes, or `just check` to run all quality gates.

# The game `desktop` and `web` run without DATA: EASYWOLF_DATA_DIR, else the Sample Game when present
game := env_var_or_default("EASYWOLF_DATA_DIR", if path_exists(".targets/wolf_game/Data") == "true" { ".targets/wolf_game/Data" } else { "" })

# Default recipe lists all available commands
default:
    @just --list

# Run all quality checks: formatting, linting, and tests
check: fmt-check lint test wasm-check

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

# Check the platform-agnostic crates and the browser client for wasm32
wasm-check:
    cargo check -p wolf-core -p wolf-host -p wolf-web --target wasm32-unknown-unknown
    cargo clippy -p wolf-host -p wolf-web --target wasm32-unknown-unknown -- -D warnings

# Build the browser client into crates/wolf-web/pkg, linking DATA (default: the Sample Game) as its game
web *DATA:
    crates/wolf-web/build.sh {{ if DATA == "" { game } else { DATA } }}

# Build the browser client and serve it on http://127.0.0.1:PORT/ (DATA as in `web`)
web-serve PORT="8080" *DATA: (web DATA)
    @echo "Serving the browser client on http://127.0.0.1:{{PORT}}/ (Ctrl+C stops)"
    python3 -m http.server --directory crates/wolf-web --bind 127.0.0.1 {{PORT}}

# Launch the desktop window (release build) on DATA, else EASYWOLF_DATA_DIR or the Sample Game
desktop *DATA:
    cargo run -p wolf-desktop --release -- {{ if DATA == "" { game } else { DATA } }}

# Launch the desktop window in dev mode (debug build: debug assertions, overflow checks, faster to compile) on DATA as in `desktop`
desktop-dev *DATA:
    cargo run -p wolf-desktop -- {{ if DATA == "" { game } else { DATA } }}

# Build the desktop executable in debug mode
build:
    cargo build --workspace

# Configure git to use project hooks (.githooks)
setup-hooks:
    git config core.hooksPath .githooks

# Clean build artifacts
clean:
    cargo clean

