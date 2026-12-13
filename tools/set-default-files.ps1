<#
.SYNOPSIS
  Make tessel-files the program that opens folders (and Win+E), or put Explorer back with -Undo.

.DESCRIPTION
  Writes only under HKCU\Software\Classes: your account, no admin rights needed.
    Directory\shell, Drive\shell  default verb "tesselfiles" -> "tessel-files.exe" "%1"
    CLSID {52205fd8-5dfb-447d-801a-d0b52f2e83e1}\shell\opennewwindow  -> Win+E opens tessel-files
  The previous default verbs are kept in HKCU\Software\Tessel and restored by -Undo.
  The taskbar, the desktop and the Start menu stay Explorer's; virtual folders (Control Panel, Recycle Bin)
  keep opening in Explorer.

.PARAMETER Exe
  tessel-files.exe to use. Default: the installed one (Program Files\Tessel), else target\release.

.EXAMPLE
  .\tools\set-default-files.ps1
  .\tools\set-default-files.ps1 -Undo
#>
param(
    [string]$Exe,
    [switch]$Undo
)
$ErrorActionPreference = 'Stop'

$classes = 'HKCU:\Software\Classes'
$saved = 'HKCU:\Software\Tessel\DefaultFiles'
$verb = 'tesselfiles'
$winE = "$classes\CLSID\{52205fd8-5dfb-447d-801a-d0b52f2e83e1}"

function Get-Default([string]$key) {
    if (Test-Path $key) { (Get-Item $key).GetValue('') } else { $null }
}

if ($Undo) {
    foreach ($kind in 'Directory', 'Drive') {
        $shell = "$classes\$kind\shell"
        if (Test-Path "$shell\$verb") { Remove-Item "$shell\$verb" -Recurse -Force }
        $prev = if (Test-Path $saved) { (Get-Item $saved).GetValue($kind) } else { $null }
        if (Test-Path $shell) {
            if ($prev) { Set-Item $shell -Value $prev }
            elseif ((Get-Default $shell) -eq $verb) { Remove-ItemProperty $shell -Name '(default)' -ErrorAction SilentlyContinue }
        }
    }
    if (Test-Path $winE) { Remove-Item $winE -Recurse -Force }
    if (Test-Path $saved) { Remove-Item $saved -Recurse -Force }
    Write-Host 'Explorer opens folders again.' -ForegroundColor Green
    exit 0
}

if (-not $Exe) {
    $installed = Join-Path $env:ProgramFiles 'Tessel\tessel-files.exe'
    $built = Join-Path $PSScriptRoot '..\target\release\tessel-files.exe'
    $Exe = if (Test-Path $installed) { $installed } else { $built }
}
if (-not (Test-Path $Exe)) { throw "tessel-files.exe not found: $Exe (build it or pass -Exe)" }
$Exe = (Resolve-Path $Exe).Path
$command = "`"$Exe`" `"%1`""

if (-not (Test-Path $saved)) { New-Item $saved -Force | Out-Null }
foreach ($kind in 'Directory', 'Drive') {
    $shell = "$classes\$kind\shell"
    if (-not (Test-Path $shell)) { New-Item $shell -Force | Out-Null }
    $prev = Get-Default $shell
    if ($prev -and $prev -ne $verb) { Set-ItemProperty $saved -Name $kind -Value $prev }
    Set-Item $shell -Value $verb
    New-Item "$shell\$verb" -Force -Value 'Open in tessel-files' | Out-Null
    Set-ItemProperty "$shell\$verb" -Name 'Icon' -Value "`"$Exe`""
    New-Item "$shell\$verb\command" -Force -Value $command | Out-Null
}
# Win+E: an empty DelegateExecute makes Explorer run the command instead of its own window
New-Item "$winE\shell\opennewwindow\command" -Force -Value "`"$Exe`"" | Out-Null
Set-ItemProperty "$winE\shell\opennewwindow\command" -Name 'DelegateExecute' -Value ''

Write-Host "Folders and Win+E now open in $Exe" -ForegroundColor Green
Write-Host 'Undo: .\tools\set-default-files.ps1 -Undo'
