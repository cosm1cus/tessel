# Копіює справжній конфіг Tessel у теку проєкту і назад (Claude бачить лише віртуальну копію AppData).
#   config-sync.ps1 pull — %APPDATA%\tessel\config.toml → out\user-config.toml
#   config-sync.ps1 push — out\user-config.merged.toml → %APPDATA%\tessel\config.toml (стару копію — у .bak)
param([Parameter(Mandatory)][ValidateSet('pull', 'push')] [string]$Mode)

$real = Join-Path $env:APPDATA 'tessel\config.toml'
$out = Join-Path $PSScriptRoot '..\out'
New-Item -ItemType Directory -Force $out | Out-Null

if ($Mode -eq 'pull') {
    if (Test-Path $real) {
        Copy-Item -LiteralPath $real -Destination (Join-Path $out 'user-config.toml') -Force
        Write-Host "Скопійовано: $real"
    } else {
        Write-Host "Конфігу немає: $real"
    }
} else {
    $merged = Join-Path $out 'user-config.merged.toml'
    if (-not (Test-Path $merged)) { Write-Host "Немає $merged"; exit 1 }
    $stamp = Get-Date -Format 'yyyyMMdd-HHmmss'
    if (Test-Path $real) { Copy-Item -LiteralPath $real -Destination "$real.$stamp.bak" -Force; Write-Host "Резервна копія: $real.$stamp.bak" }
    Copy-Item -LiteralPath $merged -Destination $real -Force
    Write-Host "Записано: $real"
}
