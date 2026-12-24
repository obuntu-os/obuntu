# Obuntu for Windows — Native Rust Desktop Wiring & Optional Dev Package Installer
# Uses native Rust binaries (obuntu-win-wm.exe, obuntu-win-shell.exe, obuntu-win-files.exe)
# with zero third-party WebView2/Zebar/.NET desktop dependencies.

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
        Write-Warning "[desktop] winget.exe not found. Skipping optional winget packages."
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

        Write-Host ("[desktop] Installing optional tool {0} ({1})..." -f $key, $pkg.winget_id) -ForegroundColor Cyan
        & winget.exe install --id $pkg.winget_id --exact --source winget --silent --accept-package-agreements --accept-source-agreements
        if ($LASTEXITCODE -eq 0 -or $LASTEXITCODE -eq -1978335189) {
            $installedCount++
        }
    }
    return $installedCount
}

function Install-ObuntuDesktopConfigs {
    [CmdletBinding()]
    param(
        [Parameter(Mandatory = $true)][string]$WindowsRoot,
        [ValidateSet("replace", "overlay")][string]$ShellMode = "replace",
        [switch]$DryRun
    )

    $binDir   = Join-Path $env:LOCALAPPDATA "Obuntu\bin"
    $shellExe = Join-Path $binDir "obuntu-win-shell.exe"
    $filesExe = Join-Path $binDir "obuntu-win-files.exe"

    if ($DryRun) {
        Write-Host "[dry-run] Would configure native Rust Obuntu desktop ($ShellMode) using $shellExe & $filesExe" -ForegroundColor DarkGray
        return
    }

    $runKey   = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Run"
    $winlogon = "HKCU:\SOFTWARE\Microsoft\Windows NT\CurrentVersion\Winlogon"
    $dirVerb  = "HKCU:\Software\Classes\Directory\shell\open\command"

    if ($ShellMode -eq "replace") {
        if (-not (Test-Path $winlogon)) { New-Item -Path $winlogon -Force | Out-Null }
        Set-ItemProperty -Path $winlogon -Name "Shell" -Value "`"$shellExe`" --supervisor"
        if (-not (Test-Path $dirVerb)) { New-Item -Path $dirVerb -Force | Out-Null }
        Set-ItemProperty -Path $dirVerb -Name "(Default)" -Value "`"$filesExe`" `"%1`""
        Remove-ItemProperty -Path $runKey -Name "ObuntuWinShell" -ErrorAction SilentlyContinue
        Write-Host "[desktop] Configured Explorer-Free native Rust shell ($shellExe --supervisor)." -ForegroundColor Green
    } else {
        if (Test-Path $winlogon) {
            Remove-ItemProperty -Path $winlogon -Name "Shell" -ErrorAction SilentlyContinue
        }
        Set-ItemProperty -Path $runKey -Name "ObuntuWinShell" -Value "`"$shellExe`" --supervisor"
        Write-Host "[desktop] Configured Overlay native Rust shell mode." -ForegroundColor Green
    }
}

Export-ModuleMember -Function Install-ObuntuWindowsPackages, Install-ObuntuDesktopConfigs
