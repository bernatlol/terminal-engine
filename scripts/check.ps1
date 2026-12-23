# Checks the whole project. It must pass before a change is merged.
# Usage: powershell -ExecutionPolicy Bypass -File scripts\check.ps1

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot

# rustup installs cargo in ~\.cargo\bin; if it is not on the PATH of this console, add it.
$cargoBin = Join-Path $env:USERPROFILE '.cargo\bin'
if (-not (Get-Command cargo -ErrorAction SilentlyContinue) -and (Test-Path $cargoBin)) {
    $env:PATH = "$cargoBin;$env:PATH"
}

function Invoke-Step {
    param([string]$Name, [scriptblock]$Command)
    Write-Host "== $Name" -ForegroundColor Cyan
    & $Command
    if ($LASTEXITCODE -ne 0) {
        throw "FAILED at: $Name (exit code $LASTEXITCODE)"
    }
}

Push-Location (Join-Path $root 'engine')
try {
    Invoke-Step 'cargo fmt --check' { cargo fmt --all -- --check }
    Invoke-Step 'cargo clippy (warnings are errors)' { cargo clippy --workspace --all-targets -- -D warnings }
    Invoke-Step 'cargo test' { cargo test --workspace --no-fail-fast }
    Invoke-Step 'cargo build (release of tern)' { cargo build --release -p tern-cli }
    Invoke-Step 'Tern against CPython' { powershell -ExecutionPolicy Bypass -File (Join-Path $root 'scripts\diff_python.ps1') }

    # The examples in examples\rust are built as examples of the te-examples crate, so fmt, clippy and
    # test already cover them. Here they also run, without a terminal.
    Invoke-Step 'noise example: headless (120 frames)' { cargo run -q --release -p te-examples --example noise -- --headless --frames 120 --fps 0 }
    Invoke-Step 'square example: headless (120 frames)' { cargo run -q --release -p te-examples --example square -- --headless }
    Invoke-Step 'cube example: headless (120 frames)' { cargo run -q --release -p te-examples --example cube -- --headless --frames 120 --snapshot out\cube.png }
    Invoke-Step 'walk example: headless (120 frames)' { cargo run -q --release -p te-examples --example walk -- --headless --frames 120 --snapshot out\walk.png }
    Invoke-Step 'maze example: headless (120 frames)' { cargo run -q --release -p te-examples --example maze -- --headless --frames 120 --snapshot out\maze.png }
    Invoke-Step 'jukebox example: headless (120 frames)' { cargo run -q --release -p te-examples --example jukebox -- --headless --frames 120 --snapshot out\jukebox.png }
    Invoke-Step 'notes example: headless (120 frames)' { cargo run -q --release -p te-examples --example notes -- --headless --frames 120 --snapshot out\notes.png }
    Invoke-Step 'menu example: headless (120 frames)' { cargo run -q --release -p te-examples --example menu -- --headless --frames 120 --snapshot out\menu.png }
    Invoke-Step 'platformer example: headless (120 frames)' { cargo run -q --release -p te-examples --example platformer -- --headless --frames 120 --snapshot out\platformer.png }
    Invoke-Step 'arena example: headless (120 frames)' { cargo run -q --release -p te-examples --example arena -- --headless --frames 120 --snapshot out\arena.png }
    Invoke-Step 'web example: headless (120 frames)' { cargo run -q --release -p te-examples --example web -- --headless --frames 120 --snapshot out\web.png }
}
finally {
    Pop-Location
}

# Tern examples will run here too, once scripts can use the engine.

Write-Host 'OK: everything is green.' -ForegroundColor Green
