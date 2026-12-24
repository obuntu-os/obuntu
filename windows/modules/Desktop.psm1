# Obuntu for Windows — Hyprland-Parity Desktop, Package Install & Optional Explorer-Free Shell Module

Set-StrictMode -Version Latest

function Install-ObuntuWindowsPackages {
    [CmdletBinding()]
    param(
        [Parameter(Mandatory = $true)][string]$ManifestsDir,
        [ValidateSet("minimal", "workstation", "enterprise")][string]$Profile = "workstation",
        [string[]]$ExtraPackages = @(),
        [switch]$DryRun
    )

    $catalog = Get-Content (Join-Path $ManifestsDir "packages.json") -Raw | ConvertFrom-Json
    $winget = Get-Command winget.exe -ErrorAction SilentlyContinue
    if (-not $winget -and -not $DryRun) {
        Write-Warning "[desktop] winget.exe not found. Install 'App Installer' from Microsoft Store or run on Windows 11."
        return 0
    }

    $installedCount = 0
    foreach ($prop in $catalog.packages.PSObject.Properties) {
        $key = $prop.Name
        $pkg = $prop.Value
        $inProfile = ($pkg.profiles -contains $Profile)
        $isExtra   = ($ExtraPackages -contains $key)
        if (-not $inProfile -and -not $isExtra) { continue }

        if ($DryRun) {
            Write-Host ("[dry-run] winget install --id {0} --exact --source winget" -f $pkg.winget_id) -ForegroundColor DarkGray
            $installedCount++
            continue
        }

        Write-Host ("[desktop] Installing {0} ({1})..." -f $key, $pkg.winget_id) -ForegroundColor Cyan
        & winget.exe install --id $pkg.winget_id --exact --source winget --silent --accept-package-agreements --accept-source-agreements
        if ($LASTEXITCODE -eq 0 -or $LASTEXITCODE -eq -1978335189) {
            # -1978335189 = already installed and up to date
            $installedCount++
        } else {
            Write-Warning ("[desktop] winget exited {0} for {1}" -f $LASTEXITCODE, $pkg.winget_id)
        }
    }
    return $installedCount
}

function Install-ObuntuDesktopConfigs {
    [CmdletBinding()]
    param(
        [Parameter(Mandatory = $true)][string]$WindowsRoot,
        [ValidateSet("overlay", "replace")][string]$ShellMode = "overlay",
        [switch]$DryRun
    )

    $glazeDst = Join-Path $env:USERPROFILE ".glzr\glazewm"
    $zebarDst = Join-Path $env:USERPROFILE ".glzr\zebar\obuntu"
    $shellDst = Join-Path $env:LOCALAPPDATA "Obuntu\shell"

    if ($DryRun) {
        Write-Host "[dry-run] Would copy GlazeWM Hyprland-parity config -> $glazeDst\config.yaml" -ForegroundColor DarkGray
        Write-Host "[dry-run] Would copy Zebar Obuntu 24px top bar -> $zebarDst" -ForegroundColor DarkGray
        Write-Host "[dry-run] Would configure shell mode: $ShellMode" -ForegroundColor DarkGray
        return
    }

    New-Item -ItemType Directory -Force -Path $glazeDst, $zebarDst, $shellDst | Out-Null

    Copy-Item -Path (Join-Path $WindowsRoot "desktop\glazewm\config.yaml") -Destination (Join-Path $glazeDst "config.yaml") -Force
    Copy-Item -Path (Join-Path $WindowsRoot "desktop\zebar\*") -Destination $zebarDst -Recurse -Force
    Copy-Item -Path (Join-Path $WindowsRoot "desktop\shell\obuntu-win-shell.ps1") -Destination (Join-Path $shellDst "obuntu-win-shell.ps1") -Force

    # Configure GlazeWM + Zebar startup based on ShellMode
    $runKey = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Run"
    $winlogon = "HKCU:\SOFTWARE\Microsoft\Windows NT\CurrentVersion\Winlogon"

    if ($ShellMode -eq "overlay") {
        # Safe default: keep explorer.exe alive for Win32 tray/dialogs, auto-hide taskbar & launch GlazeWM + Zebar
        if (Test-Path $winlogon) {
            Remove-ItemProperty -Path $winlogon -Name "Shell" -ErrorAction SilentlyContinue
        }
        $glazeExe = (Get-Command glazewm.exe -ErrorAction SilentlyContinue).Source
        if (-not $glazeExe) {
            $candidate = Join-Path $env:ProgramFiles "glzr.io\GlazeWM\glazewm.exe"
            if (Test-Path $candidate) { $glazeExe = $candidate }
        }
        if ($glazeExe) {
            Set-ItemProperty -Path $runKey -Name "ObuntuGlazeWM" -Value "`"$glazeExe`""
        }
        Write-Host "[desktop] Configured Overlay mode (minimal Windows taskbar + GlazeWM + Zebar)." -ForegroundColor Green
    } else {
        # Explorer-free desktop mode: per-user Winlogon\Shell launches Obuntu supervisor directly!
        # System HKLM Winlogon\Shell remains explorer.exe so Safe Mode & other accounts are never affected.
        $shellCmd = "powershell.exe -NoProfile -ExecutionPolicy Bypass -WindowStyle Hidden -File `"$shellDst\obuntu-win-shell.ps1`""
        if (-not (Test-Path $winlogon)) { New-Item -Path $winlogon -Force | Out-Null }
        Set-ItemProperty -Path $winlogon -Name "Shell" -Value $shellCmd
        Remove-ItemProperty -Path $runKey -Name "ObuntuGlazeWM" -ErrorAction SilentlyContinue
        Write-Host "[desktop] Configured Explorer-Free Shell mode (HKCU Winlogon\Shell -> obuntu-win-shell.ps1)." -ForegroundColor Yellow
        Write-Host "          Instant rollback anytime: .\scripts\obuntu-windows.ps1 -RestoreShell" -ForegroundColor Yellow
    }
}

Export-ModuleMember -Function Install-ObuntuWindowsPackages, Install-ObuntuDesktopConfigs
