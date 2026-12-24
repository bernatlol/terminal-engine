# The checks that need your eyes, one after another, with the answers saved to out\screen-check.txt.
# Run it with "play\Check it all.bat" (double click). Nothing here is sent anywhere.

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root

$cargoBin = Join-Path $env:USERPROFILE '.cargo\bin'
if (-not (Get-Command cargo -ErrorAction SilentlyContinue) -and (Test-Path $cargoBin)) {
    $env:PATH = "$cargoBin;$env:PATH"
}

if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) {
    Write-Host 'Rust was not found, and it is needed to build the engine. Install it from' -ForegroundColor Red
    Write-Host 'https://rustup.rs with the Visual Studio 2022 Build Tools and their C++ tools, then' -ForegroundColor Red
    Write-Host 'double-click "Check it all.bat" again.' -ForegroundColor Red
    exit 1
}

New-Item -ItemType Directory -Force -Path out | Out-Null
$report = Join-Path $root 'out\screen-check.txt'
"Screen check, $(Get-Date -Format 'yyyy-MM-dd HH:mm')" | Set-Content -Path $report -Encoding utf8

function Save-Line {
    param([string]$Text)
    $Text | Add-Content -Path $report -Encoding utf8
}

function Show-Step {
    param([string]$Title, [string[]]$Lines)
    Write-Host ''
    Write-Host "== $Title" -ForegroundColor Cyan
    $Lines | ForEach-Object { Write-Host "   $_" }
    Read-Host '   Press Enter to start' | Out-Null
}

function Read-YesNo {
    param([string]$Question)
    while ($true) {
        $answer = (Read-Host "$Question (y/n)").Trim().ToLower()
        if ($answer -in 'y', 'yes') { Save-Line "$Question yes"; return }
        if ($answer -in 'n', 'no') { Save-Line "$Question no"; return }
        Write-Host '   Please type y or n.'
    }
}

Write-Host 'Preparing (the first time this can take a few minutes)...'
cargo build --release -q --manifest-path engine\Cargo.toml -p tern-cli -p te-examples --bins --examples
if ($LASTEXITCODE -ne 0) {
    Write-Host 'It could not be built. Run scripts\check.ps1 to see why.' -ForegroundColor Red
    exit 1
}
$tern = 'engine\target\release\tern.exe'
$examples = 'engine\target\release\examples'

Write-Host ''
Write-Host 'Four short checks. Make this window as big as you can first (maximize it).'
Save-Line "Window at the start: $([Console]::WindowWidth) x $([Console]::WindowHeight) cells"

Show-Step '1 of 4: drawing characters' @(
    'You will see rows of small block drawings.',
    'For each row, answer y if you see drawings, n if you see empty boxes or question marks.')
& $tern doctor --glyphs
& $tern doctor | ForEach-Object { Save-Line "  $_" }

Show-Step '2 of 4: speed and flicker' @(
    'Coloured noise for 20 seconds. Watch whether the screen flickers.',
    'While it runs, hold Ctrl and press - a few times until the top line says 200 x 60.',
    '(Ctrl and 0 puts the letter size back afterwards.)')
& "$examples\noise.exe" --seconds 20
if (Test-Path out\noise-summary.txt) {
    Get-Content out\noise-summary.txt | ForEach-Object { Save-Line "  $_" }
}
Read-YesNo 'Did the noise flicker or show torn lines?'

Show-Step '3 of 4: moving a square' @(
    'Move it with WASD or the arrows, two keys at once to go diagonally.',
    'Click somewhere and it walks there. F3 shows numbers. Q leaves.')
& "$examples\square.exe"
if (Test-Path out\square-summary.txt) {
    Get-Content out\square-summary.txt | ForEach-Object { Save-Line "  $_" }
}
Read-YesNo 'Did the square move smoothly while you held a key?'
Read-YesNo 'Did it stop as soon as you let go?'
Read-YesNo 'Did it walk to where you clicked?'

$picture = Join-Path $env:SystemRoot 'Web\Wallpaper\Windows\img0.jpg'
if (-not (Test-Path $picture)) { $picture = 'tests\golden\mosaic.png' }
Show-Step '4 of 4: a picture' @(
    'The Windows wallpaper drawn in the terminal.',
    'Keys 1 to 7 change how it is drawn, D and C change dithering and colours. Q leaves.')
& $tern view $picture
Read-YesNo 'Did the picture look right in mode 7 (mosaic)?'
Read-YesNo 'Did mode 6 (octant) show drawings, not empty boxes?'

$extra = (Read-Host 'Anything else you noticed? (write it, or just press Enter)').Trim()
if ($extra) { Save-Line "Notes: $extra" }

Write-Host ''
Write-Host "Done. Your answers are in $report" -ForegroundColor Green
Write-Host 'If something looked wrong, open an issue and paste that file into it.'
