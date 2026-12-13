# Copies the real Tessel log, guard log, journal and config into tessel\run-logs\ (for analysis).
$dst = Join-Path $PSScriptRoot '..\run-logs'
New-Item -ItemType Directory -Force $dst | Out-Null
foreach ($f in @("$env:LOCALAPPDATA\tessel\tessel.log", "$env:LOCALAPPDATA\tessel\tessel.old.log", "$env:LOCALAPPDATA\tessel\tessel-guard.log", "$env:LOCALAPPDATA\tessel\tessel-shell.log", "$env:LOCALAPPDATA\tessel\tessel-shell.old.log", "$env:LOCALAPPDATA\tessel\journal.json", "$env:APPDATA\tessel\config.toml")) {
    if (Test-Path $f) { Copy-Item -Force $f $dst }
}
Get-ChildItem $dst | Format-Table Name, Length, LastWriteTime
