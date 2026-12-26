# Differential tests against CPython. Every tests\lang\compat\*.tern script runs twice:
#   tern run <script>               (the release tern binary)
#   python -I -X utf8 <script>      (CPython 3.14, isolated mode; warnings, which Tern has none of, off)
# and the two runs are compared on stdout, exit code and the error line of stderr.
# Every tests\lang\traceback\*.tern script runs the same way, with -X no_debug_ranges for CPython, and
# there the whole of stderr is compared (docs\decisions\010-classes-exceptions-and-coroutines.md).
# Each difference is printed. Exit code 1 when any script differs, 0 when all match.
# Without CPython 3.14 the script says so and exits 0 (nothing is compared), except when the variable
# CI or TE_REQUIRE_CPYTHON is set: then it exits 1.
# It runs on Windows PowerShell 5.1 and on PowerShell 7, on Windows or Linux.
#
# Usage: powershell -ExecutionPolicy Bypass -File scripts\diff_python.ps1
#        powershell -ExecutionPolicy Bypass -File scripts\diff_python.ps1 -Tern <path to tern.exe>
# Without -Tern, engine\target\release\tern.exe is used, and it is built first when missing.

param(
    [string]$Tern = ''
)

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$compatDir = Join-Path (Join-Path (Join-Path $root 'tests') 'lang') 'compat'
$tracebackDir = Join-Path (Join-Path (Join-Path $root 'tests') 'lang') 'traceback'
$timeoutMs = 30000

# rustup installs cargo in ~\.cargo\bin; if it is not on the PATH of this console, add it.
if ($env:USERPROFILE) {
    $cargoBin = Join-Path $env:USERPROFILE '.cargo\bin'
    if (-not (Get-Command cargo -ErrorAction SilentlyContinue) -and (Test-Path $cargoBin)) {
        $env:PATH = "$cargoBin;$env:PATH"
    }
}

# Runs a program with its own pipes, so stdout and stderr stay separate and UTF-8 is kept as it is.
function Invoke-Captured {
    param([string]$Exe, [string[]]$Arguments, [int]$TimeoutMs)

    $psi = [System.Diagnostics.ProcessStartInfo]::new()
    $psi.FileName = $Exe
    # Windows PowerShell 5.1 has no ArgumentList, so the command line is quoted by hand.
    $psi.Arguments = (@($Arguments | ForEach-Object {
        if ($_ -match '[\s"]' -or $_ -eq '') { '"' + ($_ -replace '(\\*)"', '$1$1\"' -replace '(\\+)$', '$1$1') + '"' }
        else { $_ }
    }) -join ' ')
    $psi.UseShellExecute = $false
    $psi.CreateNoWindow = $true
    $psi.RedirectStandardInput = $true
    $psi.RedirectStandardOutput = $true
    $psi.RedirectStandardError = $true
    $psi.StandardOutputEncoding = [System.Text.UTF8Encoding]::new($false)
    $psi.StandardErrorEncoding = [System.Text.UTF8Encoding]::new($false)

    $proc = [System.Diagnostics.Process]::Start($psi)
    $proc.StandardInput.Close()
    $outTask = $proc.StandardOutput.ReadToEndAsync()
    $errTask = $proc.StandardError.ReadToEndAsync()

    if (-not $proc.WaitForExit($TimeoutMs)) {
        try { $proc.Kill() } catch { }
        $proc.WaitForExit()
        return [pscustomobject]@{ TimedOut = $true; ExitCode = -1; Stdout = ''; Stderr = '' }
    }
    $proc.WaitForExit()
    return [pscustomobject]@{
        TimedOut = $false
        ExitCode = $proc.ExitCode
        Stdout   = $outTask.Result
        Stderr   = $errTask.Result
    }
}

function Get-LastLine {
    param([string]$Text)
    $lines = @($Text -split "`r?`n" | Where-Object { $_.Trim() -ne '' })
    if ($lines.Count -eq 0) { return '' }
    return $lines[-1]
}

# The line of stderr that says what went wrong. It is the last one, except for the errors that tern
# finds before running, which it prints first and follows with the source line and a caret.
function Get-TernErrorLine {
    param([string]$Text)
    if ($Text -match '(?m)^ *--> ') {
        $lines = @($Text -split "`r?`n" | Where-Object { $_.Trim() -ne '' })
        return $lines[0]
    }
    return Get-LastLine $Text
}

# Returns the first line where the two outputs differ, as a short readable message.
function Get-FirstStdoutDifference {
    param([string]$TernText, [string]$PythonText)
    $a = @($TernText -split "`n")
    $b = @($PythonText -split "`n")
    $max = [Math]::Max($a.Count, $b.Count)
    for ($i = 0; $i -lt $max; $i++) {
        $left = if ($i -lt $a.Count) { $a[$i] } else { '<no line>' }
        $right = if ($i -lt $b.Count) { $b[$i] } else { '<no line>' }
        if ($left -cne $right) {
            return "first difference at line $($i + 1): tern '$left' / python '$right'"
        }
    }
    return 'outputs differ'
}

# 1. CPython 3.14 must be installed: Tern follows that version. The Windows Store alias fails the
# probe too, so each candidate is run once.
$probeCode = 'import sys; sys.exit(sys.version_info[:2] != (3, 14))'
$pythonExe = $null
$pythonSelector = @()
foreach ($candidate in @(@('python'), @('python3'), @('py', '-3.14'))) {
    $found = Get-Command $candidate[0] -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1
    if (-not $found) { continue }
    $selector = @($candidate | Select-Object -Skip 1)
    $probe = Invoke-Captured $found.Source ($selector + @('-I', '-c', $probeCode)) 10000
    if (-not $probe.TimedOut -and $probe.ExitCode -eq 0) {
        $pythonExe = $found.Source
        $pythonSelector = $selector
        break
    }
}
if (-not $pythonExe) {
    if ($env:CI -or $env:TE_REQUIRE_CPYTHON) {
        Write-Host 'FAILED: CPython 3.14 is not available, and CI or TE_REQUIRE_CPYTHON asks for the comparison.' -ForegroundColor Red
        exit 1
    }
    Write-Host 'SKIPPED: CPython 3.14 is not installed. Nothing was compared.' -ForegroundColor Yellow
    exit 0
}

# 2. The tern binary: use -Tern if given, otherwise build the release binary when it is missing.
if ($Tern -ne '') {
    if (-not (Test-Path $Tern)) { throw "The tern binary given with -Tern does not exist: $Tern" }
    $ternExe = (Resolve-Path $Tern).Path
}
else {
    $binary = if ($env:OS -eq 'Windows_NT') { 'tern.exe' } else { 'tern' }
    $ternExe = Join-Path (Join-Path (Join-Path (Join-Path $root 'engine') 'target') 'release') $binary
    if (-not (Test-Path $ternExe)) {
        Write-Host '== tern not found: building the release binary (cargo build --release -p tern-cli)' -ForegroundColor Cyan
        Push-Location (Join-Path $root 'engine')
        try {
            cargo build --release -p tern-cli
            if ($LASTEXITCODE -ne 0) { throw "FAILED: cargo build (exit code $LASTEXITCODE)" }
        }
        finally {
            Pop-Location
        }
    }
}

# 3. Run and compare every compat script.
$scripts = @(Get-ChildItem -Path $compatDir -Filter '*.tern' -File | Sort-Object Name)
if ($scripts.Count -eq 0) { throw "No .tern scripts found in $compatDir" }

Write-Host "== Tern against CPython: $($scripts.Count) scripts" -ForegroundColor Cyan
Write-Host "   tern:   $ternExe"
Write-Host "   python: $pythonExe"

$failed = 0
foreach ($script in $scripts) {
    # Not named $tern: PowerShell variable names are case-insensitive, so it would overwrite the -Tern parameter.
    $ternRun = Invoke-Captured $ternExe @('run', $script.FullName) $timeoutMs
    $pythonRun = Invoke-Captured $pythonExe ($pythonSelector + @('-I', '-X', 'utf8', '-W', 'ignore', $script.FullName)) $timeoutMs

    $problems = @()
    if ($ternRun.TimedOut) { $problems += "tern timed out after $($timeoutMs / 1000) s" }
    if ($pythonRun.TimedOut) { $problems += "python timed out after $($timeoutMs / 1000) s" }

    if (-not $ternRun.TimedOut -and -not $pythonRun.TimedOut) {
        # Line endings are normalised so that Windows CRLF and LF do not count as differences.
        $ternOut = $ternRun.Stdout -replace "`r`n", "`n"
        $pythonOut = $pythonRun.Stdout -replace "`r`n", "`n"
        if ($ternOut -cne $pythonOut) {
            $problems += 'stdout differs: ' + (Get-FirstStdoutDifference $ternOut $pythonOut)
        }
        if ($ternRun.ExitCode -ne $pythonRun.ExitCode) {
            $problems += "exit code differs: tern $($ternRun.ExitCode), python $($pythonRun.ExitCode)"
        }
        $ternLast = Get-TernErrorLine $ternRun.Stderr
        $pythonLast = Get-LastLine $pythonRun.Stderr
        if ($ternLast -cne $pythonLast) {
            $problems += "error line differs: tern '$ternLast' / python '$pythonLast'"
        }
    }

    if ($problems.Count -eq 0) {
        Write-Host "ok    $($script.Name)" -ForegroundColor Green
    }
    else {
        $failed++
        Write-Host "DIFF  $($script.Name)" -ForegroundColor Red
        foreach ($problem in $problems) { Write-Host "      $problem" -ForegroundColor Red }
    }
}

# 4. The traceback scripts, which fail or exit on purpose: all of stderr counts.
$tracebacks = @(Get-ChildItem -Path $tracebackDir -Filter '*.tern' -File | Sort-Object Name)
if ($tracebacks.Count -eq 0) { throw "No .tern scripts found in $tracebackDir" }

Write-Host "== Tracebacks against CPython: $($tracebacks.Count) scripts" -ForegroundColor Cyan
foreach ($script in $tracebacks) {
    $ternRun = Invoke-Captured $ternExe @('run', $script.FullName) $timeoutMs
    $pythonRun = Invoke-Captured $pythonExe ($pythonSelector + @('-I', '-X', 'utf8', '-X', 'no_debug_ranges', '-W', 'ignore', $script.FullName)) $timeoutMs
    # CPython ends an uncaught KeyboardInterrupt as Ctrl+C would, which on Windows is the status
    # STATUS_CONTROL_C_EXIT: the same ending as the 130 of a shell (as in tests/common of tern-lang).
    if ($env:OS -eq 'Windows_NT' -and $pythonRun.ExitCode -eq -1073741510) { $pythonRun.ExitCode = 130 }

    $problems = @()
    if ($ternRun.TimedOut) { $problems += "tern timed out after $($timeoutMs / 1000) s" }
    if ($pythonRun.TimedOut) { $problems += "python timed out after $($timeoutMs / 1000) s" }

    if (-not $ternRun.TimedOut -and -not $pythonRun.TimedOut) {
        $ternOut = $ternRun.Stdout -replace "`r`n", "`n"
        $pythonOut = $pythonRun.Stdout -replace "`r`n", "`n"
        if ($ternOut -cne $pythonOut) {
            $problems += 'stdout differs: ' + (Get-FirstStdoutDifference $ternOut $pythonOut)
        }
        if ($ternRun.ExitCode -ne $pythonRun.ExitCode) {
            $problems += "exit code differs: tern $($ternRun.ExitCode), python $($pythonRun.ExitCode)"
        }
        $ternErr = $ternRun.Stderr -replace "`r`n", "`n"
        $pythonErr = $pythonRun.Stderr -replace "`r`n", "`n"
        if ($ternErr -cne $pythonErr) {
            $problems += 'stderr differs: ' + (Get-FirstStdoutDifference $ternErr $pythonErr)
        }
    }

    if ($problems.Count -eq 0) {
        Write-Host "ok    $($script.Name)" -ForegroundColor Green
    }
    else {
        $failed++
        Write-Host "DIFF  $($script.Name)" -ForegroundColor Red
        foreach ($problem in $problems) { Write-Host "      $problem" -ForegroundColor Red }
    }
}

$total = $scripts.Count + $tracebacks.Count
if ($failed -gt 0) {
    Write-Host "FAILED: $failed of $total scripts differ from CPython." -ForegroundColor Red
    exit 1
}
Write-Host "OK: all $total scripts match CPython." -ForegroundColor Green
exit 0
