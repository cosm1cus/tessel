<#
.SYNOPSIS
  Install Tessel into Program Files and start it at logon with admin rights (no UAC prompt), or -Uninstall.

.DESCRIPTION
  1. Stops a running Tessel cleanly (it puts the windows and the taskbar back) and closes tessel-files.
  2. Copies the programs to C:\Program Files\Tessel: from the folder this script is in (a release zip),
     else from target\release (build first: cargo build --release).
  3. Registers the scheduled task "Tessel": at your logon, run with highest privileges, normal priority,
     no time limit. tessel.exe started any other way (the Start menu, a terminal) asks the task to start
     it, so there is no UAC prompt either.
  4. Start menu shortcuts "Tessel" and "Tessel Files".
  5. Starts Tessel (unless -NoStart).
  Run it again after a build to update. Your config (%APPDATA%\tessel) is not touched.
  Asks for admin rights itself (one UAC prompt).
  The setup program (Tessel-<version>-setup.exe) runs this script too, with -Quiet: the files are already
  in place there (-Source is the install folder), and its uninstaller calls -Uninstall -KeepFiles.

.EXAMPLE
  .\tools\install.ps1
  .\tools\install.ps1 -Uninstall
#>
param(
    [switch]$Uninstall,
    [switch]$NoStart,
    [string]$Dir = (Join-Path $env:ProgramFiles 'Tessel'),
    # where tessel.exe and the other programs are (default: next to this script, else target\release)
    [string]$Source,
    # leave the install folder in place on -Uninstall (the setup's uninstaller deletes its own files)
    [switch]$KeepFiles,
    # no prompts: errors end the script with exit code 1 (the log says why)
    [switch]$Quiet
)
$ErrorActionPreference = 'Stop'

$me = [Security.Principal.WindowsIdentity]::GetCurrent()
if (-not ([Security.Principal.WindowsPrincipal]$me).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
    $list = @('-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', "`"$PSCommandPath`"", '-Dir', "`"$Dir`"")
    if ($Uninstall) { $list += '-Uninstall' }
    if ($NoStart) { $list += '-NoStart' }
    if ($Source) { $list += '-Source', "`"$Source`"" }
    if ($KeepFiles) { $list += '-KeepFiles' }
    if ($Quiet) { $list += '-Quiet' }
    $p = Start-Process powershell.exe -Verb RunAs -ArgumentList $list -Wait -PassThru
    exit $p.ExitCode
}

# Elevated from here on: keep a log and keep the window open on errors, so a failure is never silent.
$log = Join-Path $env:LOCALAPPDATA 'tessel\install.log'
New-Item (Split-Path $log) -ItemType Directory -Force | Out-Null
Start-Transcript -Path $log -Force | Out-Null
trap {
    Write-Host "Install failed: $_" -ForegroundColor Red
    Write-Host "Log: $log"
    Stop-Transcript | Out-Null
    if (-not $Quiet) { Read-Host 'Press Enter to close' }
    exit 1
}

$task = 'Tessel'
$programs = 'tessel', 'tessel-shell', 'tessel-guard', 'tessel-files', 'tessel-msg', 'tessel-dmenu'
$startMenu = Join-Path ([Environment]::GetFolderPath('Programs')) ''
$links = @{ 'Tessel.lnk' = 'tessel.exe'; 'Tessel Files.lnk' = 'tessel-files.exe' }

function Stop-Tessel {
    # no /f: Tessel and tessel-files close cleanly (windows and the taskbar come back, tabs are saved)
    foreach ($name in 'tessel', 'tessel-files', 'tessel-dmenu') {
        if (Get-Process $name -ErrorAction SilentlyContinue) { & taskkill.exe /im "$name.exe" 2>&1 | Out-Null }
    }
    $deadline = (Get-Date).AddSeconds(15)
    while ((Get-Process $programs -ErrorAction SilentlyContinue) -and (Get-Date) -lt $deadline) { Start-Sleep -Milliseconds 300 }
    $left = Get-Process $programs -ErrorAction SilentlyContinue
    if ($left) {
        throw "still running: $(($left | ForEach-Object Name | Sort-Object -Unique) -join ', '). Quit Tessel (Alt+/ shows its quit key) and run this again."
    }
}

if ($Uninstall) {
    Stop-Tessel
    if (Get-ScheduledTask -TaskName $task -ErrorAction SilentlyContinue) { Unregister-ScheduledTask -TaskName $task -Confirm:$false }
    foreach ($l in $links.Keys) { Remove-Item (Join-Path $startMenu $l) -ErrorAction SilentlyContinue }
    # folders opened by this tessel-files would open nothing once it is gone: give them back to Explorer
    $cmd = (Get-Item 'HKCU:\Software\Classes\Directory\shell\tesselfiles\command' -ErrorAction SilentlyContinue)
    if ($cmd -and $cmd.GetValue('') -like "*$Dir*") {
        $undo = @((Join-Path $PSScriptRoot 'set-default-files.ps1'), (Join-Path $Dir 'set-default-files.ps1')) | Where-Object { Test-Path $_ } | Select-Object -First 1
        if ($undo) { & $undo -Undo }
        else { Write-Host 'Folders still open in tessel-files: run .\tools\set-default-files.ps1 -Undo' -ForegroundColor Yellow }
    }
    if (-not $KeepFiles -and (Test-Path $Dir)) { Remove-Item $Dir -Recurse -Force }
    Write-Host "Tessel is uninstalled. Your config stays in $env:APPDATA\tessel." -ForegroundColor Green
    Stop-Transcript | Out-Null
    exit 0
}

$src = if ($Source) { $Source }
       elseif (Test-Path (Join-Path $PSScriptRoot 'tessel.exe')) { $PSScriptRoot }
       else { Join-Path $PSScriptRoot '..\target\release' }
$missing = $programs | Where-Object { -not (Test-Path (Join-Path $src "$_.exe")) }
if ($missing) { throw "missing in ${src}: $($missing -join ', '). From the repo, run cargo build --release first." }
$same = [IO.Path]::GetFullPath($src).TrimEnd('\') -eq [IO.Path]::GetFullPath($Dir).TrimEnd('\')

if (-not $same) {
    Stop-Tessel
    New-Item $Dir -ItemType Directory -Force | Out-Null
    foreach ($p in $programs) {
        Copy-Item (Join-Path $src "$p.exe") (Join-Path $Dir "$p.exe") -Force
    }
    # the setup and the release zip carry the uninstall script along with the programs
    foreach ($f in 'install.ps1', 'set-default-files.ps1') {
        $from = Join-Path $PSScriptRoot $f
        if ((Test-Path $from) -and [IO.Path]::GetFullPath($PSScriptRoot).TrimEnd('\') -ne [IO.Path]::GetFullPath($Dir).TrimEnd('\')) {
            Copy-Item $from (Join-Path $Dir $f) -Force
        }
    }
    Write-Host "Copied to $Dir"
}

$user = "$env:USERDOMAIN\$env:USERNAME"
$exe = Join-Path $Dir 'tessel.exe'
$action = New-ScheduledTaskAction -Execute $exe -WorkingDirectory $Dir
$trigger = New-ScheduledTaskTrigger -AtLogOn -User $user
$trigger.Delay = 'PT3S'   # let Explorer put up the taskbar first
$principal = New-ScheduledTaskPrincipal -UserId $user -LogonType Interactive -RunLevel Highest
$settings = New-ScheduledTaskSettingsSet -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries -ExecutionTimeLimit ([TimeSpan]::Zero) -MultipleInstances IgnoreNew
$settings.Priority = 4    # tasks run below normal by default: too slow for the keyboard hook
Register-ScheduledTask -TaskName $task -Action $action -Trigger $trigger -Principal $principal -Settings $settings `
    -Description 'Tessel tiling shell: starts at logon with admin rights.' -Force | Out-Null
Write-Host "Autostart: the scheduled task '$task' (at logon, with admin rights)"

$shell = New-Object -ComObject WScript.Shell
foreach ($l in $links.Keys) {
    $s = $shell.CreateShortcut((Join-Path $startMenu $l))
    $s.TargetPath = Join-Path $Dir $links[$l]
    $s.WorkingDirectory = $Dir
    $s.Save()
}
Write-Host 'Start menu: Tessel, Tessel Files'

if (-not $NoStart) {
    Start-ScheduledTask -TaskName $task
    Write-Host 'Tessel started.' -ForegroundColor Green
}
Stop-Transcript | Out-Null
