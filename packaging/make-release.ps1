<#
.SYNOPSIS
  Build the release files into dist\: the setup, a portable zip and their SHA-256 sums.

.DESCRIPTION
  dist\Tessel-<version>-setup.exe   Inno Setup 6 installer (skipped with a warning if ISCC.exe is missing)
  dist\Tessel-<version>-x64.zip     the programs, install.ps1 with Install.cmd / Uninstall.cmd, config, docs
  dist\SHA256SUMS.txt
  dist\notes.md                     this version's section of CHANGELOG.md (the release text)
  The version is the one in Cargo.toml. Changes nothing outside dist\ and target\.

.EXAMPLE
  .\packaging\make-release.ps1
  .\packaging\make-release.ps1 -NoBuild
#>
param(
    [switch]$NoBuild,
    [string]$Iscc
)
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot
$version = (Select-String -Path (Join-Path $root 'Cargo.toml') -Pattern '^version = "(.+)"').Matches[0].Groups[1].Value
$bin = Join-Path $root 'target\release'
$dist = Join-Path $root 'dist'
$programs = 'tessel', 'tessel-shell', 'tessel-guard', 'tessel-files', 'tessel-msg', 'tessel-dmenu'

if (-not $NoBuild) {
    Push-Location $root
    try { cargo build --release --locked } finally { Pop-Location }
    if ($LASTEXITCODE) { throw 'cargo build failed' }
}
$missing = $programs | Where-Object { -not (Test-Path (Join-Path $bin "$_.exe")) }
if ($missing) { throw "not built: $($missing -join ', ')" }

if (Test-Path $dist) { Remove-Item $dist -Recurse -Force }
$name = "Tessel-$version-x64"
$stage = Join-Path $dist $name
New-Item $stage, "$stage\config\themes", "$stage\licenses" -ItemType Directory -Force | Out-Null
foreach ($p in $programs) { Copy-Item (Join-Path $bin "$p.exe") $stage }
Copy-Item (Join-Path $root 'tools\install.ps1'), (Join-Path $root 'tools\set-default-files.ps1') $stage
Copy-Item (Join-Path $PSScriptRoot 'Install.cmd'), (Join-Path $PSScriptRoot 'Uninstall.cmd') $stage
Copy-Item (Join-Path $root 'config\default.toml') "$stage\config"
Copy-Item (Join-Path $root 'config\themes\*.toml') "$stage\config\themes"
Copy-Item (Join-Path $root 'docs') $stage -Recurse
Remove-Item "$stage\docs\images" -Recurse -Force -ErrorAction SilentlyContinue   # README screenshots: on GitHub
Copy-Item (Join-Path $root 'README.md'), (Join-Path $root 'LICENSE'), (Join-Path $root 'CHANGELOG.md') $stage
Copy-Item (Join-Path $root 'assets\fonts\OFL-*.txt') "$stage\licenses"
Compress-Archive -Path $stage -DestinationPath (Join-Path $dist "$name.zip") -CompressionLevel Optimal
Write-Host "zip:   dist\$name.zip"

if (-not $Iscc) {
    $Iscc = @((Get-Command iscc.exe -ErrorAction SilentlyContinue).Source,
        (Join-Path ${env:ProgramFiles(x86)} 'Inno Setup 6\ISCC.exe'),
        (Join-Path $env:ProgramFiles 'Inno Setup 6\ISCC.exe'),
        (Join-Path $env:LOCALAPPDATA 'Programs\Inno Setup 6\ISCC.exe')) | Where-Object { $_ -and (Test-Path $_) } | Select-Object -First 1
}
if ($Iscc) {
    & $Iscc /Qp "/DVersion=$version" "/DBin=$bin" (Join-Path $PSScriptRoot 'tessel.iss')
    if ($LASTEXITCODE) { throw 'ISCC failed' }
    Write-Host "setup: dist\Tessel-$version-setup.exe"
} else {
    Write-Warning 'Inno Setup 6 (ISCC.exe) not found: no setup.exe, only the zip'
}
Remove-Item $stage -Recurse -Force

# the release text: the CHANGELOG section of this version
$log = Get-Content (Join-Path $root 'CHANGELOG.md') -Encoding utf8
$start = [Array]::FindIndex([string[]]$log, [Predicate[string]] { param($l) $l -match "^## \[?$([regex]::Escape($version))\]?" })
if ($start -lt 0) { throw "CHANGELOG.md has no section for $version" }
$end = [Array]::FindIndex([string[]]$log, $start + 1, [Predicate[string]] { param($l) $l -match '^## ' })
if ($end -lt 0) { $end = $log.Count }
$log[($start + 1)..($end - 1)] -join "`n" | Set-Content (Join-Path $dist 'notes.md') -Encoding utf8

Get-ChildItem $dist -File | Where-Object Extension -in '.zip', '.exe' | ForEach-Object {
    "$((Get-FileHash $_.FullName -Algorithm SHA256).Hash.ToLower())  $($_.Name)"
} | Set-Content (Join-Path $dist 'SHA256SUMS.txt') -Encoding ascii
Get-Content (Join-Path $dist 'SHA256SUMS.txt')
