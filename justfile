# Run these recipes inside `nix develop`.
default:
    @just --list

# Fast feedback; does not link an executable.
check:
    cargo check --locked --workspace --all-targets

# UI-independent tests: no iced/wgpu compilation required.
test-core:
    cargo test --locked -p orbit-core

test *args:
    ./scripts/test-renderer.sh cargo test --locked --workspace {{args}}

# Memory safety and leaked module references, not just successful process exit.
test-quickjs-memory:
    CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUNNER="./scripts/check-quickjs-memory.sh" cargo test --locked --workspace --test quickjs_lifetime -- --test-threads=1
    nix build --no-link .#quickjs-check

fmt:
    cargo fmt --all

# Check source comments against the ratchet.
lint-comments base="HEAD":
    python3 -B scripts/test_lint_comments.py
    python3 scripts/lint_comments.py "{{base}}"

lint: lint-comments
    cargo fmt --all --check
    cargo clippy --locked --workspace --all-targets -- -D warnings

run:
    cargo run --locked -p orbit

# Wgpu/Vulkan window check using the pinned CPU driver; no desktop/GPU required.
smoke:
    cargo build --locked -p orbit --features staged-capture
    ./scripts/smoke-wayland.sh

# Save a staged Orbit window on a private Wayland display.
marketing-shot $output="target/orbit-marketing.png":
    cargo build --locked -p orbit --features staged-capture
    ./scripts/smoke-wayland.sh ./target/debug/orbit "$output"

# Compose the README banner from an existing staged capture.
marketing-banner $screenshot="target/orbit-marketing.png" $output="assets/marketing/orbit-banner.png":
    ./scripts/marketing-banner.sh "$screenshot" "$output"

# Requires a running Wayland desktop and a working graphics driver; no fallback.
smoke-gpu:
    cargo build --locked -p orbit --features staged-capture
    env -u DISPLAY ICED_BACKEND=wgpu timeout 60s ./target/debug/orbit --smoke-test

# Pre-commit checks. Not the edit/compile inner loop.
verify: lint test test-quickjs-memory smoke

# Generate a Cargo timing report without cleaning incremental artifacts.
timings:
    cargo build --locked --timings

# Real sandboxed CEF, disposable cookies and loopback-only HTTP fixture.
browser-smoke:
    timeout --kill-after=5s 10m cargo test --locked --workspace native_browser_ -- --ignored --nocapture --test-threads=1
