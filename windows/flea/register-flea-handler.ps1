<#
.SYNOPSIS
    Creates %LOCALAPPDATA%\Obuntu\bin\obuntu-files.cmd (Flea -> Yazi -> Explorer fallback)
    and optionally registers it as the per-user folder handler (HKCU\Software\Classes\Directory\shell).
#>
[CmdletBinding()]
param(
    [ValidateSet("flea", "yazi", "explorer")]
    [string]$Preferred = "flea",
    [switch]$RegisterShellVerb,
    [switch]$Restore,
    [switch]$DryRun
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"

$BinDir   = Join-Path $env:LOCALAPPDATA "Obuntu\bin"
$Wrapper  = Join-Path $BinDir "obuntu-files.cmd"
$VerbPath = "HKCU:\Software\Classes\Directory\shell\open\command"

if ($Restore) {
    if ($DryRun) {
        Write-Host "[dry-run] Would remove $VerbPath (restoring Windows Explorer folder open verb)" -ForegroundColor DarkGray
        return
    }
    if (Test-Path $VerbPath) {
        Remove-Item -Path $VerbPath -Recurse -Force -ErrorAction SilentlyContinue
    }
    Write-Host "[files] Restored default Windows Explorer directory handler." -ForegroundColor Green
    return
}

$wrapperContent = @"
@echo off
setlocal
set "TARGET=%~1"
if "%TARGET%"=="" set "TARGET=%USERPROFILE%"
set "FLEA_BIN=%LOCALAPPDATA%\Obuntu\bin\flea.exe"

if /I "$Preferred"=="flea" (
  if exist "%FLEA_BIN%" (
    start "" "%FLEA_BIN%" "%TARGET%"
    exit /b 0
  )
)

where yazi >nul 2>&1
if %ERRORLEVEL%==0 (
  where wt.exe >nul 2>&1
  if %ERRORLEVEL%==0 (
    start "" wt.exe -d "%TARGET%" yazi "%TARGET%"
    exit /b 0
  )
  start "" yazi "%TARGET%"
  exit /b 0
)

start "" explorer.exe "%TARGET%"
"@

if ($DryRun) {
    Write-Host "[dry-run] Would write file manager wrapper -> $Wrapper (preferred: $Preferred)" -ForegroundColor DarkGray
    if ($RegisterShellVerb) {
        Write-Host "[dry-run] Would register HKCU Directory\shell\open\command -> `"$Wrapper`" `"%1`"" -ForegroundColor DarkGray
    }
    return
}

New-Item -ItemType Directory -Force -Path $BinDir | Out-Null
Set-Content -Path $Wrapper -Value $wrapperContent -Encoding ASCII

if ($RegisterShellVerb) {
    if (-not (Test-Path $VerbPath)) {
        New-Item -Path $VerbPath -Force | Out-Null
    }
    Set-ItemProperty -Path $VerbPath -Name "(Default)" -Value "`"$Wrapper`" `"%1`""
    Write-Host "[files] Registered per-user folder open handler -> $Wrapper" -ForegroundColor Green
} else {
    Write-Host "[files] Installed file manager launcher -> $Wrapper (bound to Alt+E in GlazeWM)" -ForegroundColor Green
}
