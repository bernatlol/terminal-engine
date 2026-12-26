#!/usr/bin/env bash
# Checks the whole project on Linux, like scripts/check.ps1 does on Windows (which also runs
# diff_python.ps1; here cargo test is what compares with CPython). Keep both in step.
# Usage: bash scripts/check.sh   (docs/DEVELOPMENT.md lists what it needs)
set -euo pipefail
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
command -v cargo >/dev/null 2>&1 || export PATH="$HOME/.cargo/bin:$PATH"
# The Tern tests must really compare with CPython here, never skip.
export TE_REQUIRE_CPYTHON=1
# Nor the tests that build native plugins.
export TE_REQUIRE_CC=1

step() {
    local name="$1"
    shift
    echo "== $name"
    "$@" || { echo "FAILED at: $name" >&2; exit 1; }
}

# The tests that compare Tern with CPython pass without comparing anything when there is no suitable
# Python, and the messages follow 3.14. So refuse to go on with another version.
step 'CPython 3.14 as python' python -I -c 'import sys; sys.exit(sys.version_info[:2] != (3, 14))'

cd "$root/engine"
step 'cargo fmt --check' cargo fmt --all -- --check
step 'cargo clippy (warnings are errors)' cargo clippy --workspace --all-targets -- -D warnings
step 'cargo test' cargo test --workspace --no-fail-fast
step 'cargo build (release of tern)' cargo build --release -p tern-cli
step 'noise example: headless (120 frames)' \
    cargo run -q --release -p te-examples --example noise -- --headless --frames 120 --fps 0
step 'square example: headless (120 frames)' \
    cargo run -q --release -p te-examples --example square -- --headless
step 'cube example: headless (120 frames)' \
    cargo run -q --release -p te-examples --example cube -- --headless --frames 120 --snapshot out/cube.png
step 'walk example: headless (120 frames)' \
    cargo run -q --release -p te-examples --example walk -- --headless --frames 120 --snapshot out/walk.png
step 'maze example: headless (120 frames)' \
    cargo run -q --release -p te-examples --example maze -- --headless --frames 120 --snapshot out/maze.png
step 'jukebox example: headless (120 frames)' \
    cargo run -q --release -p te-examples --example jukebox -- --headless --frames 120 --snapshot out/jukebox.png
step 'notes example: headless (120 frames)' \
    cargo run -q --release -p te-examples --example notes -- --headless --frames 120 --snapshot out/notes.png
step 'menu example: headless (120 frames)' \
    cargo run -q --release -p te-examples --example menu -- --headless --frames 120 --snapshot out/menu.png
step 'platformer example: headless (120 frames)' \
    cargo run -q --release -p te-examples --example platformer -- --headless --frames 120 --snapshot out/platformer.png
step 'arena example: headless (120 frames)' \
    cargo run -q --release -p te-examples --example arena -- --headless --frames 120 --snapshot out/arena.png
step 'web example: headless (120 frames)' \
    cargo run -q --release -p te-examples --example web -- --headless --frames 120 --snapshot out/web.png

echo 'OK: everything is green.'
