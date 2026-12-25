# Runs the live-desktop e2e suites one after another and sums them up.
#   .\tools\e2e-all.ps1                       all suites: core, shell, custom, files, clipboard, groups
#   .\tools\e2e-all.ps1 -Suites shell,files   only these
#   .\tools\e2e-all.ps1 -Suites look           screenshots of every element in -FilesTheme (nocturne)
#   .\tools\e2e-all.ps1 -Suites showcase       the README screenshots (docs\images): a made-up demo project,
#                                              one desktop per theme in -ShowcaseThemes
#   .\tools\e2e-all.ps1 -Build                cargo build --release once Tessel has stopped
# A running Tessel is asked to quit first (like Alt+Ctrl+Backspace) and started again at the end through
# its scheduled task. Do not touch the keyboard or mouse while it runs (~6 min for all of them).
# Every suite keeps its own report (out\e2e, out\shell, out\e2e-custom, out\files, out\clipboard, out\groups); the summary
# goes to out\e2e-summary.md. The exit code is 1 if anything failed.
param(
    [ValidateSet('core', 'shell', 'custom', 'files', 'clipboard', 'groups', 'look', 'showcase')]
    [string[]]$Suites = @('core', 'shell', 'custom', 'files', 'clipboard', 'groups'),
    [switch]$Build,
    [string]$FilesTheme = 'nocturne',
    [string[]]$ShowcaseThemes = @('nocturne', 'neon', 'nord', 'paper'),
    # showcase, groups: only the first screenshot, to check the setup (~15 s)
    [switch]$One
)
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot
$rel = Join-Path $root 'target\release'
$e2e = Join-Path $rel 'tessel-e2e.exe'
$msg = Join-Path $rel 'tessel-msg.exe'
$summary = Join-Path $root 'out\e2e-summary.md'
$folders = @{ core = 'e2e'; shell = 'shell'; custom = 'e2e-custom'; files = 'files'; clipboard = 'clipboard'; groups = 'groups'; look = 'look'; showcase = "showcase\$($ShowcaseThemes[0])" }

if (-not $Build -and -not (Test-Path $e2e)) { throw "$e2e is missing: run cargo build --release (or pass -Build)" }

New-Item (Split-Path $summary) -ItemType Directory -Force | Out-Null
"# e2e $(Get-Date -Format 'yyyy-MM-dd HH:mm')`n" | Out-File $summary -Encoding utf8
function Add-Summary($t) { $t | Out-File $summary -Append -Encoding utf8; Write-Host $t }

function Stop-AllTessel {
    # the installed core runs elevated: taskkill from a normal terminal is refused, IPC quit is not
    if (Get-Process tessel -ErrorAction SilentlyContinue) { & $msg quit 2>&1 | Out-Null }
    $deadline = (Get-Date).AddSeconds(15)
    while ((Get-Process tessel, tessel-shell, tessel-guard -ErrorAction SilentlyContinue) -and (Get-Date) -lt $deadline) {
        Start-Sleep -Milliseconds 300
    }
    -not (Get-Process tessel, tessel-shell, tessel-guard -ErrorAction SilentlyContinue)
}

# an elevated window in the foreground swallows the keys the (non-elevated) test injects
$elevated = Get-Process | Where-Object { $_.MainWindowHandle -ne 0 -and $_.MainWindowTitle -and -not $_.Path -and $_.Name -notlike 'tessel*' }
if ($elevated) {
    Add-Summary ("Warning: windows of elevated apps are open; keep them out of the foreground: " +
        (($elevated | ForEach-Object { "$($_.Name) '$($_.MainWindowTitle)'" }) -join ', '))
}

$wasRunning = [bool](Get-Process tessel -ErrorAction SilentlyContinue)
if (-not (Stop-AllTessel)) {
    Add-Summary 'Tessel did not stop: no tests were run.'
    # it was told to quit and may do so later: do not leave the user without it
    if ($wasRunning) { & schtasks.exe /run /tn Tessel | Out-Null }
    exit 1
}
# build after Tessel stopped: a Tessel running from target\release holds its exes
if ($Build) {
    Push-Location $root
    try { cargo build --release } finally { Pop-Location }
    if ($LASTEXITCODE) {
        Add-Summary 'cargo build failed: no tests were run.'
        if ($wasRunning) { & schtasks.exe /run /tn Tessel | Out-Null }
        exit 1
    }
}

Write-Host 'Do not touch the keyboard or mouse until the tests finish.' -ForegroundColor Yellow
Start-Sleep -Seconds 3
$failed = 0
foreach ($suite in $Suites) {
    $started = Get-Date
    Write-Host "== $suite" -ForegroundColor Cyan
    $suiteArgs = switch ($suite) { 'core' { @() } 'files' { @('--files', $FilesTheme) } 'look' { @('--look', $FilesTheme) } 'groups' { @('--groups') + $(if ($One) { @('--one') } else { @() }) } 'showcase' { @('--showcase') + $ShowcaseThemes + $(if ($One) { @('--one') } else { @() }) } default { @("--$suite") } }
    # WaitForExit waits for the test only, not for the cores it starts (Start-Process -Wait would)
    $p = if ($suiteArgs) { Start-Process $e2e -ArgumentList $suiteArgs -WorkingDirectory $root -PassThru -NoNewWindow }
         else { Start-Process $e2e -WorkingDirectory $root -PassThru -NoNewWindow }
    if (-not $p.WaitForExit(15 * 60 * 1000)) { $p.Kill(); Add-Summary "- ${suite}: timed out after 15 min"; $failed++ }
    $report = Join-Path $root "out\$($folders[$suite])\report.md"
    $secs = [int]((Get-Date) - $started).TotalSeconds
    if (Test-Path $report) {
        $ok = (Select-String -Path $report -Pattern '✅').Count
        $bad = (Select-String -Path $report -Pattern '❌').Count
        $failed += $bad
        Add-Summary ("- {0}: {1} ok, {2} failed, {3} s — out\{4}\report.md" -f $suite, $ok, $bad, $secs, $folders[$suite])
        if ($bad) {
            Select-String -Path $report -Pattern '❌' | ForEach-Object { Add-Summary "  - $($_.Line.Trim())" }
        }
    } else {
        Add-Summary "- ${suite}: no report (the test did not finish)"
        $failed++
    }
    if (-not (Stop-AllTessel)) { Add-Summary '  a test core is still running' }
}

if ($wasRunning) {
    & schtasks.exe /run /tn Tessel | Out-Null
    Add-Summary "`nTessel started again."
}
if ($failed) {
    Write-Host "$failed failed: see $summary" -ForegroundColor Red
    exit 1
}
Write-Host "All passed. Summary: $summary" -ForegroundColor Green
