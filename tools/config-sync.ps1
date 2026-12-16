# Copies the real Tessel config into the project folder and back (for tools that run in a sandbox and only see a virtual copy of AppData).
#   config-sync.ps1 pull: %APPDATA%\tessel\config.toml -> out\user-config.toml
#   config-sync.ps1 push: out\user-config.merged.toml -> %APPDATA%\tessel\config.toml (the old copy goes to .bak)
param([Parameter(Mandatory)][ValidateSet('pull', 'push')] [string]$Mode)

$real = Join-Path $env:APPDATA 'tessel\config.toml'
$out = Join-Path $PSScriptRoot '..\out'
New-Item -ItemType Directory -Force $out | Out-Null

if ($Mode -eq 'pull') {
    if (Test-Path $real) {
        Copy-Item -LiteralPath $real -Destination (Join-Path $out 'user-config.toml') -Force
        Write-Host "Copied: $real"
    } else {
        Write-Host "No config found: $real"
    }
} else {
    $merged = Join-Path $out 'user-config.merged.toml'
    if (-not (Test-Path $merged)) { Write-Host "Missing: $merged"; exit 1 }
    $stamp = Get-Date -Format 'yyyyMMdd-HHmmss'
    if (Test-Path $real) { Copy-Item -LiteralPath $real -Destination "$real.$stamp.bak" -Force; Write-Host "Backup: $real.$stamp.bak" }
    Copy-Item -LiteralPath $merged -Destination $real -Force
    Write-Host "Written: $real"
}
