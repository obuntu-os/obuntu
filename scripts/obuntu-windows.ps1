<#
.SYNOPSIS
    Obuntu for Windows — Native Lightweight Windows 10/11 Customizer (Zero ISO Redistribution)

.DESCRIPTION
    Turns an existing genuine Windows 10/11 machine into a lightweight, zero-telemetry,
    Hyprland-style tiling workstation matching Obuntu Linux — without distributing any
    modified Windows ISO and while keeping official Windows Update, Defender, Firewall,
    Secure Boot, BitLocker, and Cyber Essentials Plus compliance intact.

    Creates a full reversible rollback snapshot before changing anything.

.EXAMPLE
    # Preview every change safely with zero modifications:
    .\scripts\obuntu-windows.ps1 -Defaults -DryRun

.EXAMPLE
    # Interactive checklist (defaults pre-selected):
    .\scripts\obuntu-windows.ps1

.EXAMPLE
    # Unattended workstation apply with Obuntu Obsidian theme (Overlay mode):
    .\scripts\obuntu-windows.ps1 -Defaults -Profile workstation -Theme obuntu-obsidian

.EXAMPLE
    # Explorer-free shell replacement mode (boots directly into native Rust obuntu-win-wm + obuntu-win-shell + obuntu-win-files):
    .\scripts\obuntu-windows.ps1 -Defaults -ShellMode replace

.EXAMPLE
    # Read-only footprint & Cyber Essentials Plus health audit:
    .\scripts\obuntu-windows.ps1 -Audit

.EXAMPLE
    # Instant rollback to stock Windows shell or full pre-change snapshot:
    .\scripts\obuntu-windows.ps1 -RestoreShell
    .\scripts\obuntu-windows.ps1 -Restore latest
#>
[CmdletBinding()]
param(
    [ValidateSet("minimal", "workstation", "enterprise")]
    [string]$Profile = "workstation",

    [ValidateSet("replace", "overlay")]
    [string]$ShellMode = "replace",

    [string]$Theme = "obuntu-obsidian",

    [ValidateSet("auto", "zen", "brave", "firefox", "librewolf", "vivaldi", "chromium", "chrome", "keep-edge")]
    [string]$Browser = "auto",

    [ValidateSet("flea", "yazi", "explorer")]
    [string]$FileManager = "flea",

    [switch]$Defaults,
    [switch]$DryRun,
    [switch]$Audit,
    [switch]$Doctor,
    [switch]$BackupOnly,
    [string]$Restore = "",
    [switch]$RestoreShell,

    [switch]$SkipDebloat,
    [switch]$SkipPrivacy,
    [switch]$SkipHardening,
    [switch]$SkipDesktop,
    [switch]$SkipPackages,
    [switch]$KeepXbox,
    [switch]$KeepOneDrive,
    [switch]$DisableSearchIndexer,
    [switch]$ThemeVsCode,
    [switch]$InstallTailscale,
    [switch]$InstallOllama,
    [switch]$WithObuntuLinux,
    [switch]$PurgeWsl,
    [switch]$CreateRestorePoint,

    [string]$RepoBranch = "master"
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"

function Test-IsAdmin {
    $id = [Security.Principal.WindowsIdentity]::GetCurrent()
    $principal = New-Object Security.Principal.WindowsPrincipal($id)
    return $principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
}

function Resolve-ObuntuWindowsRoot {
    # 1. Local git checkout (scripts\obuntu-windows.ps1 -> ..\windows)
    if ($PSScriptRoot) {
        $localWin = Join-Path (Split-Path -Parent $PSScriptRoot) "windows"
        if (Test-Path (Join-Path $localWin "manifests\bloat-appx.json")) {
            return (Resolve-Path $localWin).Path
        }
    }

    # 2. Remote `irm ... | iex` bootstrap: fetch the Obuntu archive into %LOCALAPPDATA%\Obuntu\src
    $cacheRoot = Join-Path $env:LOCALAPPDATA "Obuntu\src"
    $zipPath   = Join-Path $cacheRoot "obuntu-$RepoBranch.zip"
    $extractTo = Join-Path $cacheRoot "extracted"
    New-Item -ItemType Directory -Force -Path $cacheRoot | Out-Null

    $url = "https://github.com/obuntu-os/obuntu/archive/refs/heads/$RepoBranch.zip"
    Write-Host "[obuntu-win] Downloading Obuntu Windows modules from $url ..." -ForegroundColor Cyan
    Invoke-WebRequest -UseBasicParsing -Uri $url -OutFile $zipPath
    if (Test-Path $extractTo) { Remove-Item -Recurse -Force $extractTo }
    Expand-Archive -Path $zipPath -DestinationPath $extractTo -Force

    $topDir = Get-ChildItem -Path $extractTo -Directory | Select-Object -First 1
    $winDir = Join-Path $topDir.FullName "windows"
    if (-not (Test-Path (Join-Path $winDir "manifests\bloat-appx.json"))) {
        throw "Downloaded archive does not contain windows/ manifests."
    }
    return $winDir
}

function Show-FootprintSummary {
    param($Footprint, [string]$Title = "System Footprint")
    Write-Host ""
    Write-Host "=== $Title ===" -ForegroundColor Cyan
    Write-Host ("  OS:               {0} (build {1})" -f $Footprint.os_caption, $Footprint.os_build)
    Write-Host ("  RAM Used / Total: {0} MB / {1} MB ({2} MB free)" -f $Footprint.used_ram_mb, $Footprint.total_ram_mb, $Footprint.free_ram_mb)
    Write-Host ("  Processes:        {0} (explorer.exe: {1} MB)" -f $Footprint.process_count, $Footprint.explorer_ram_mb)
    Write-Host ("  Running Services: {0}" -f $Footprint.running_services)
    Write-Host ("  C: Free Disk:     {0} GB" -f $Footprint.c_free_gb)
    Write-Host ("  Active Shell:     {0}" -f $Footprint.user_shell)
}

function Find-ObuntuWinRustExe {
    $repoRoot = if ($PSScriptRoot) { Split-Path -Parent $PSScriptRoot } else { $null }
    $candidates = @()
    if ($repoRoot) {
        $candidates += (Join-Path $repoRoot "dist\windows\obuntu-win.exe")
        $candidates += (Join-Path $repoRoot "rust\obuntu-win\target\release\obuntu-win.exe")
        $candidates += (Join-Path $repoRoot "rust\obuntu-win\target\x86_64-pc-windows-msvc\release\obuntu-win.exe")
    }
    $candidates += (Join-Path $env:LOCALAPPDATA "Obuntu\bin\obuntu-win.exe")
    foreach ($c in $candidates) {
        if ($c -and (Test-Path $c)) { return $c }
    }
    return $null
}

$RustExe = Find-ObuntuWinRustExe
if ($RustExe) {
    Write-Host "[obuntu-win] Using native Rust suite: $RustExe" -ForegroundColor Green
    $rArgs = @()
    if ($RestoreShell) {
        $rArgs += @("shell", "restore")
    } elseif (-not [string]::IsNullOrWhiteSpace($Restore)) {
        $rArgs += @("snapshot", "restore", $Restore)
    } elseif ($BackupOnly) {
        $rArgs += @("snapshot", "create", "manual")
    } elseif ($Audit) {
        $rArgs += @("audit")
    } elseif ($Doctor) {
        $rArgs += @("doctor")
    } elseif ($Defaults) {
        $rArgs += @("apply", "--profile", $Profile, "--shell", $ShellMode, "--theme", $Theme, "--browser", $Browser)
        if ($KeepXbox)        { $rArgs += "--keep-xbox" }
        if ($KeepOneDrive)    { $rArgs += "--keep-onedrive" }
        if ($WithObuntuLinux) { $rArgs += "--with-linux" }
        if ($PurgeWsl)        { $rArgs += "--purge-wsl" }
    }
    if ($rArgs.Count -gt 0) {
        if ($DryRun) { $rArgs += "--dry-run" }
        & $RustExe @rArgs
        exit $LASTEXITCODE
    }
}

$WindowsRoot  = Resolve-ObuntuWindowsRoot
$ModulesDir   = Join-Path $WindowsRoot "modules"
$ManifestsDir = Join-Path $WindowsRoot "manifests"

Import-Module (Join-Path $ModulesDir "Snapshot.psm1") -Force
Import-Module (Join-Path $ModulesDir "Debloat.psm1") -Force
Import-Module (Join-Path $ModulesDir "PrivacyAndSecurity.psm1") -Force
Import-Module (Join-Path $ModulesDir "Desktop.psm1") -Force
Import-Module (Join-Path $ModulesDir "ThemeSync.psm1") -Force

# --- Quick standalone modes ---
if ($RestoreShell) {
    Restore-ObuntuShellOnly -DryRun:$DryRun
    return
}

if (-not [string]::IsNullOrWhiteSpace($Restore)) {
    Restore-ObuntuSnapshot -SnapshotPath $Restore -DryRun:$DryRun
    return
}

if ($BackupOnly) {
    New-ObuntuSnapshot -Label "manual-backup" -DryRun:$DryRun -CreateRestorePoint:$CreateRestorePoint | Out-Null
    return
}

if ($Audit) {
    $fp = Get-ObuntuSystemFootprint
    Show-FootprintSummary -Footprint $fp -Title "Obuntu for Windows — Current Footprint"
    Write-Host ""
    Write-Host "=== Security, Privacy & Update Integrity Audit ===" -ForegroundColor Cyan
    $checks = Invoke-ObuntuWindowsAudit -ManifestsDir $ManifestsDir
    foreach ($c in $checks) {
        $color = switch ($c.status) {
            "PASS" { "Green" }
            "WARN" { "Yellow" }
            default { "Red" }
        }
        Write-Host ("  [{0,-4}] {1,-26} {2}" -f $c.status, $c.id, $c.detail) -ForegroundColor $color
    }
    return
}

# --- Interactive checklist (mirrors scripts/obuntu-customize.sh) ---
$optDebloat   = -not $SkipDebloat
$optPrivacy   = -not $SkipPrivacy
$optHardening = -not $SkipHardening
$optDesktop   = -not $SkipDesktop
$optPackages  = -not $SkipPackages
$optTailscale = [bool]$InstallTailscale
$optOllama    = [bool]$InstallOllama
$optObuntuLin = [bool]$WithObuntuLinux
$optPurgeWsl  = [bool]$PurgeWsl

if (-not $Defaults -and [Environment]::UserInteractive) {
    function Mark([bool]$v) { if ($v) { "x" } else { " " } }
    while ($true) {
        Write-Host ""
        Write-Host "========================================================================" -ForegroundColor Cyan
        Write-Host "  Obuntu for Windows — Native Lightweight Workstation Customizer" -ForegroundColor Cyan
        Write-Host "  (Genuine Windows preserved; Windows Update, Defender & BitLocker kept)" -ForegroundColor DarkCyan
        Write-Host "========================================================================" -ForegroundColor Cyan
        Write-Host ("  1) [{0}] Debloat inbox AppX apps, telemetry tasks & safe background services" -f (Mark $optDebloat))
        Write-Host ("  2) [{0}] Zero-telemetry policies, Copilot/Recall block, browser policies & 17 CLI opt-outs" -f (Mark $optPrivacy))
        Write-Host ("  3) [{0}] Cyber Essentials Plus hardening (Firewall, UAC, SMBv1 off, AutoRun off, PUA block)" -f (Mark $optHardening))
        Write-Host ("  4) [{0}] Install optional CLI/browser tools via winget (Terminal, Yazi, etc.)" -f (Mark $optPackages))
        Write-Host ("  5) [{0}] Apply Hyprland-parity desktop configs & live theme ({1}, mode: {2})" -f (Mark $optDesktop), $Theme, $ShellMode)
        Write-Host ("  6) [ ] Toggle shell mode (currently: {0} — overlay=safe default, replace=Explorer-free)" -f $ShellMode)
        Write-Host ("  7) [{0}] Optional: Install Tailscale Mesh VPN" -f (Mark $optTailscale))
        Write-Host ("  8) [{0}] Optional: Install Ollama local LLM engine" -f (Mark $optOllama))
        Write-Host ("  9) [{0}] Optional: Native zero-WSL Obuntu .deb & command layer (apt/dpkg/systemctl/obuntu-*)" -f (Mark $optObuntuLin))
        Write-Host (" 10) [{0}] Optional: Remove WSL2 / VirtualMachinePlatform overhead" -f (Mark $optPurgeWsl))
        Write-Host ""
        $ans = Read-Host "Toggle 1-10, [a] Apply now, [d] Dry-run preview, or [q] Quit"
        switch ($ans.ToLowerInvariant()) {
            "1"  { $optDebloat   = -not $optDebloat }
            "2"  { $optPrivacy   = -not $optPrivacy }
            "3"  { $optHardening = -not $optHardening }
            "4"  { $optPackages  = -not $optPackages }
            "5"  { $optDesktop   = -not $optDesktop }
            "6"  { $ShellMode = if ($ShellMode -eq "overlay") { "replace" } else { "overlay" } }
            "7"  { $optTailscale = -not $optTailscale }
            "8"  { $optOllama    = -not $optOllama }
            "9"  { $optObuntuLin = -not $optObuntuLin }
            "10" { $optPurgeWsl  = -not $optPurgeWsl }
            "d" { $DryRun = $true; break }
            "a" { break }
            ""  { break }
            "q" { Write-Host "Cancelled."; return }
        }
        if ($ans -in @("a", "A", "d", "D", "")) { break }
    }
}

$isAdmin = Test-IsAdmin
if (-not $isAdmin -and -not $DryRun) {
    Write-Warning "[obuntu-win] Not running as Administrator: per-user desktop/theme settings will apply, while system-wide HKLM policies & service tuning will be skipped. Re-run in an elevated PowerShell for full lightweighting."
}

$before = Get-ObuntuSystemFootprint
Show-FootprintSummary -Footprint $before -Title "Before Obuntu for Windows"

# Step 1: Always capture a rollback snapshot first
$snapDir = New-ObuntuSnapshot -Label "pre-$Profile-$ShellMode" -DryRun:$DryRun -CreateRestorePoint:$CreateRestorePoint

# Step 2: Safe debloat & service tuning
if ($optDebloat) {
    $debSummary = Invoke-ObuntuDebloat `
        -ManifestsDir $ManifestsDir `
        -Profile $Profile `
        -KeepXbox:$KeepXbox `
        -KeepOneDrive:$KeepOneDrive `
        -DisableSearchIndexer:$DisableSearchIndexer `
        -DryRun:$DryRun
    Write-Host ("[debloat] Done: {0} AppX, {1} services, {2} scheduled tasks." -f $debSummary.removed_appx, $debSummary.tuned_services, $debSummary.disabled_tasks) -ForegroundColor Green
}

# Step 3: Zero-telemetry + CE+ hardening
if ($optPrivacy -or $optHardening) {
    $secSummary = Invoke-ObuntuPrivacyAndSecurity `
        -ManifestsDir $ManifestsDir `
        -SkipHardening:(-not $optHardening) `
        -DryRun:$DryRun
    Write-Host ("[privacy/security] Done: {0} privacy policies, {1} CLI env opt-outs, {2} CE+ rules." -f $secSummary.privacy_policies, $secSummary.cli_env_optouts, $secSummary.security_rules) -ForegroundColor Green
}

# Step 4: Install native lightweight desktop packages via winget
if ($optPackages) {
    $extras = @()
    if ($optTailscale) { $extras += "tailscale" }
    if ($optOllama)    { $extras += "ollama" }
    $pkgCount = Install-ObuntuWindowsPackages -ManifestsDir $ManifestsDir -Profile $Profile -ExtraPackages $extras -DryRun:$DryRun
    Write-Host ("[desktop] Processed {0} pinned winget packages." -f $pkgCount) -ForegroundColor Green
}

# Step 5: Install native Rust Hyprland-parity WM + AppBar/Dock shell + live Obuntu theme
if ($optDesktop) {
    Install-ObuntuDesktopConfigs -WindowsRoot $WindowsRoot -ShellMode $ShellMode -DryRun:$DryRun
    Set-ObuntuWindowsTheme -WindowsRoot $WindowsRoot -ThemeId $Theme -IncludeVsCode:$ThemeVsCode -DryRun:$DryRun | Out-Null
}

# Step 6: Optional Native Zero-WSL Obuntu .deb & command layer + optional WSL2 removal
if ($optObuntuLin -and $RustExe) {
    $lArgs = @("linux", "install-shims")
    if ($DryRun) { $lArgs += "--dry-run" }
    & $RustExe @lArgs
}
if ($optPurgeWsl -and $RustExe) {
    $wArgs = @("linux", "purge-wsl")
    if ($DryRun) { $wArgs += "--dry-run" }
    & $RustExe @wArgs
}

$after = Get-ObuntuSystemFootprint
Show-FootprintSummary -Footprint $after -Title "After Obuntu for Windows"

$ramDelta  = [Math]::Round($before.used_ram_mb - $after.used_ram_mb, 1)
$procDelta = $before.process_count - $after.process_count
Write-Host ""
Write-Host ("=== Summary ({0}) ===" -f $(if ($DryRun) { "DRY RUN — no changes applied" } else { "Applied" })) -ForegroundColor Green
Write-Host ("  RAM delta:         {0} MB freed immediately (more after reboot)" -f $ramDelta)
Write-Host ("  Process delta:     {0} fewer active processes" -f $procDelta)
Write-Host ("  Rollback snapshot: {0}" -f $snapDir)
Write-Host "  Restore anytime:   .\scripts\obuntu-windows.ps1 -Restore latest"
Write-Host "  Restore shell:     .\scripts\obuntu-windows.ps1 -RestoreShell"
