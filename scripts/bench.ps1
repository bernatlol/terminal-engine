# Speed checks, always in release. Usage: powershell -ExecutionPolicy Bypass -File scripts\bench.ps1

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$cargoBin = Join-Path $env:USERPROFILE '.cargo\bin'
if (-not (Get-Command cargo -ErrorAction SilentlyContinue) -and (Test-Path $cargoBin)) {
    $env:PATH = "$cargoBin;$env:PATH"
}

Push-Location (Join-Path $root 'engine')
try {
    Write-Host '== Encoders at 200 x 60 cells' -ForegroundColor Cyan
    cargo test --release -q -p te-gfx --test speed -- --ignored --nocapture
    if ($LASTEXITCODE -ne 0) { throw "FAILED: encoder speed (exit code $LASTEXITCODE)" }

    Write-Host '== 3D: 20,000 triangles at 240 x 136, raycaster at 320 x 180' -ForegroundColor Cyan
    cargo test --release -q -p te-3d --test speed -- --ignored --nocapture --test-threads=1
    if ($LASTEXITCODE -ne 0) { throw "FAILED: 3D speed (exit code $LASTEXITCODE)" }

    Write-Host '== Tern: fib(30)' -ForegroundColor Cyan
    cargo test --release -q -p tern-lang --test speed -- --ignored --nocapture
    if ($LASTEXITCODE -ne 0) { throw "FAILED: Tern speed (exit code $LASTEXITCODE)" }
}
finally {
    Pop-Location
}
