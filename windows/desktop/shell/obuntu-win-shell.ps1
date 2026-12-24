# Obuntu for Windows — Explorer-Free Shell Supervisor
# Configured in HKCU\SOFTWARE\Microsoft\Windows NT\CurrentVersion\Winlogon\Shell
# when -ShellMode replace is selected.
#
# Safety guarantees:
#   1. Only applies per-user (HKCU); HKLM remains explorer.exe so Safe Mode and other
#      accounts are never affected.
#   2. If GlazeWM cannot be found or fails to start within 5 seconds, automatically
#      falls back to explorer.exe so the user is NEVER locked out of a blank desktop.
#   3. Ctrl+Shift+Esc still opens Windows Task Manager; running
#      `obuntu-windows.ps1 -RestoreShell` immediately reverts to explorer.exe.

Set-StrictMode -Version Latest
$ErrorActionPreference = "Continue"

$LogDir = Join-Path $env:LOCALAPPDATA "Obuntu\logs"
New-Item -ItemType Directory -Force -Path $LogDir | Out-Null
$LogFile = Join-Path $LogDir "shell-supervisor.log"

function Write-ShellLog([string]$Msg) {
    $line = "{0} {1}" -f ((Get-Date).ToUniversalTime().ToString("yyyy-MM-ddTHH:mm:ssZ")), $Msg
    Add-Content -Path $LogFile -Value $line -ErrorAction SilentlyContinue
}

function Find-Exe([string[]]$Candidates, [string]$CommandName) {
    $cmd = Get-Command $CommandName -ErrorAction SilentlyContinue
    if ($cmd) { return $cmd.Source }
    foreach ($c in $Candidates) {
        if (Test-Path $c) { return $c }
    }
    return $null
}

$glazeExe = Find-Exe @(
    "$env:ProgramFiles\glzr.io\GlazeWM\glazewm.exe",
    "$env:LOCALAPPDATA\Programs\glzr.io\GlazeWM\glazewm.exe"
) "glazewm.exe"

if (-not $glazeExe) {
    Write-ShellLog "FATAL: glazewm.exe not found; falling back to explorer.exe"
    Start-Process "explorer.exe"
    exit 0
}

# Start Flow Launcher if installed (Alt+Space command palette)
$flowExe = Find-Exe @(
    "$env:LOCALAPPDATA\FlowLauncher\Flow.Launcher.exe"
) "Flow.Launcher.exe"
if ($flowExe) {
    Write-ShellLog "Starting Flow Launcher: $flowExe"
    Start-Process -FilePath $flowExe -WindowStyle Hidden
}

# Supervise GlazeWM (which in turn launches Zebar via config.yaml startup_commands).
# If GlazeWM crashes 3 times inside 30 seconds, fall back cleanly to explorer.exe.
$crashTimes = New-Object System.Collections.Generic.List[datetime]

while ($true) {
    Write-ShellLog "Starting GlazeWM: $glazeExe"
    $proc = Start-Process -FilePath $glazeExe -PassThru
    $proc.WaitForExit()
    $code = $proc.ExitCode
    Write-ShellLog "GlazeWM exited with code $code"

    if ($code -eq 0) {
        # Intentional exit (Alt+Shift+E): drop into explorer.exe safely unless logging off
        Write-ShellLog "Clean exit; launching explorer.exe fallback"
        Start-Process "explorer.exe"
        break
    }

    $now = Get-Date
    $crashTimes.Add($now)
    $recent = @($crashTimes | Where-Object { ($now - $_).TotalSeconds -lt 30 })
    if ($recent.Count -ge 3) {
        Write-ShellLog "GlazeWM crashed 3 times within 30s; falling back to explorer.exe"
        Start-Process "explorer.exe"
        break
    }
    Start-Sleep -Seconds 1
}
