# Obuntu for Windows — Snapshot, Footprint Measurement & Full Rollback Module
# Compatible with Windows PowerShell 5.1+ and PowerShell 7+

Set-StrictMode -Version Latest

function Get-ObuntuWinStateRoot {
    $root = Join-Path $env:LOCALAPPDATA "Obuntu"
    if (-not (Test-Path $root)) {
        New-Item -ItemType Directory -Force -Path $root | Out-Null
    }
    return $root
}

function Get-ObuntuSystemFootprint {
    [CmdletBinding()]
    param()

    $os = Get-CimInstance -ClassName Win32_OperatingSystem
    $totalMemMB = [Math]::Round($os.TotalVisibleMemorySize / 1024, 1)
    $freeMemMB  = [Math]::Round($os.FreePhysicalMemory / 1024, 1)
    $usedMemMB  = [Math]::Round($totalMemMB - $freeMemMB, 1)

    $procs = @(Get-Process -ErrorAction SilentlyContinue)
    $runningSvcs = @(Get-Service -ErrorAction SilentlyContinue | Where-Object { $_.Status -eq 'Running' })

    $sysDrive = Get-CimInstance -ClassName Win32_LogicalDisk -Filter "DeviceID='C:'" -ErrorAction SilentlyContinue
    $freeDiskGB = if ($sysDrive) { [Math]::Round($sysDrive.FreeSpace / 1GB, 2) } else { 0 }

    $explorerProcs = @($procs | Where-Object { $_.ProcessName -eq 'explorer' })
    $explorerMemMB = [Math]::Round((($explorerProcs | Measure-Object -Property WorkingSet64 -Sum).Sum) / 1MB, 1)

    $shellKey = Get-ItemProperty -Path "HKCU:\SOFTWARE\Microsoft\Windows NT\CurrentVersion\Winlogon" -Name "Shell" -ErrorAction SilentlyContinue
    $activeShell = if ($shellKey -and $shellKey.Shell) { $shellKey.Shell } else { "explorer.exe (default)" }

    return [PSCustomObject]@{
        timestamp_utc   = (Get-Date).ToUniversalTime().ToString("yyyy-MM-ddTHH:mm:ssZ")
        os_caption      = $os.Caption
        os_version      = $os.Version
        os_build        = $os.BuildNumber
        total_ram_mb    = $totalMemMB
        used_ram_mb     = $usedMemMB
        free_ram_mb     = $freeMemMB
        process_count   = $procs.Count
        running_services = $runningSvcs.Count
        explorer_ram_mb = $explorerMemMB
        c_free_gb       = $freeDiskGB
        user_shell      = $activeShell
    }
}

function New-ObuntuSnapshot {
    [CmdletBinding()]
    param(
        [string]$Label = "pre-apply",
        [switch]$DryRun,
        [switch]$CreateRestorePoint
    )

    $stamp = (Get-Date).ToUniversalTime().ToString("yyyyMMdd-HHmmss")
    $safeLabel = ($Label -replace '[^a-zA-Z0-9_-]', '-')
    $snapRoot = Join-Path (Get-ObuntuWinStateRoot) "snapshots"
    $snapDir  = Join-Path $snapRoot ("{0}-{1}" -f $stamp, $safeLabel)

    if ($DryRun) {
        Write-Host "[dry-run] Would create rollback snapshot at $snapDir" -ForegroundColor DarkGray
        return $snapDir
    }

    $regDir = Join-Path $snapDir "registry"
    New-Item -ItemType Directory -Force -Path $regDir | Out-Null

    # 1. Capture pre-change system footprint
    $footprint = Get-ObuntuSystemFootprint
    $footprint | ConvertTo-Json -Depth 4 | Set-Content -Path (Join-Path $snapDir "footprint.json") -Encoding UTF8

    # 2. Export critical registry subtrees (non-fatal if a policy subtree does not exist yet)
    $regExports = @{
        "hkcu-winlogon.reg"        = "HKCU\SOFTWARE\Microsoft\Windows NT\CurrentVersion\Winlogon"
        "hkcu-explorer-adv.reg"    = "HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced"
        "hkcu-personalize.reg"     = "HKCU\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize"
        "hkcu-classes-dir.reg"     = "HKCU\Software\Classes\Directory\shell"
        "hklm-policies-win.reg"    = "HKLM\SOFTWARE\Policies\Microsoft\Windows"
        "hklm-policies-edge.reg"   = "HKLM\SOFTWARE\Policies\Microsoft\Edge"
    }
    foreach ($file in $regExports.Keys) {
        $keyPath = $regExports[$file]
        $outFile = Join-Path $regDir $file
        & reg.exe export $keyPath $outFile /y *> $null
    }

    # 3. Record service startup types
    $svcState = @(Get-CimInstance -ClassName Win32_Service -ErrorAction SilentlyContinue |
        Select-Object Name, StartMode, State)
    $svcState | ConvertTo-Json -Depth 3 | Set-Content -Path (Join-Path $snapDir "services.json") -Encoding UTF8

    # 4. Record scheduled tasks under \Microsoft\Windows
    $taskState = @(Get-ScheduledTask -TaskPath "\Microsoft\Windows\*" -ErrorAction SilentlyContinue |
        Select-Object TaskPath, TaskName, State)
    $taskState | ConvertTo-Json -Depth 3 | Set-Content -Path (Join-Path $snapDir "tasks.json") -Encoding UTF8

    # 5. Record installed AppX package names (for audit/reinstall reference)
    $appx = @(Get-AppxPackage -ErrorAction SilentlyContinue | Select-Object Name, PackageFullName)
    $appx | ConvertTo-Json -Depth 3 | Set-Content -Path (Join-Path $snapDir "appx.json") -Encoding UTF8

    # 6. Record user Winlogon Shell value explicitly
    $shellVal = (Get-ItemProperty -Path "HKCU:\SOFTWARE\Microsoft\Windows NT\CurrentVersion\Winlogon" -Name "Shell" -ErrorAction SilentlyContinue).Shell
    @{ user_shell = $shellVal } | ConvertTo-Json | Set-Content -Path (Join-Path $snapDir "shell.json") -Encoding UTF8

    # 7. Optional Windows System Restore Point (requires Admin + System Protection enabled)
    if ($CreateRestorePoint) {
        try {
            Checkpoint-Computer -Description "Obuntu for Windows ($Label)" -RestorePointType "MODIFY_SETTINGS" -ErrorAction Stop
            Write-Host "[snapshot] Created Windows System Restore Point." -ForegroundColor Green
        } catch {
            Write-Warning "[snapshot] System Restore Point skipped (requires Admin + System Protection enabled): $_"
        }
    }

    Write-Host "[snapshot] Saved rollback snapshot: $snapDir" -ForegroundColor Green
    return $snapDir
}

function Restore-ObuntuShellOnly {
    [CmdletBinding()]
    param([switch]$DryRun)

    $winlogon = "HKCU:\SOFTWARE\Microsoft\Windows NT\CurrentVersion\Winlogon"
    $dirOpen  = "HKCU:\Software\Classes\Directory\shell\open\command"

    if ($DryRun) {
        Write-Host "[dry-run] Would remove custom HKCU Winlogon\Shell override (restoring explorer.exe)" -ForegroundColor DarkGray
        Write-Host "[dry-run] Would remove custom HKCU Directory\shell\open\command override" -ForegroundColor DarkGray
        return
    }

    if (Test-Path $winlogon) {
        Remove-ItemProperty -Path $winlogon -Name "Shell" -ErrorAction SilentlyContinue
    }
    if (Test-Path $dirOpen) {
        Remove-Item -Path $dirOpen -Recurse -Force -ErrorAction SilentlyContinue
    }

    # Stop custom Obuntu shell/WM if running and ensure explorer.exe is up
    Get-Process -Name "obuntu-win-wm", "obuntu-win-shell" -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue
    if (-not (Get-Process -Name "explorer" -ErrorAction SilentlyContinue)) {
        Start-Process "explorer.exe"
    }
    Write-Host "[restore] Restored default Windows shell (explorer.exe) and default folder handler." -ForegroundColor Green
}

function Restore-ObuntuSnapshot {
    [CmdletBinding()]
    param(
        [string]$SnapshotPath = "latest",
        [switch]$DryRun
    )

    $snapRoot = Join-Path (Get-ObuntuWinStateRoot) "snapshots"
    if ($SnapshotPath -eq "latest") {
        if (-not (Test-Path $snapRoot)) {
            throw "No Obuntu snapshots directory found at $snapRoot"
        }
        $latest = Get-ChildItem -Path $snapRoot -Directory | Sort-Object Name -Descending | Select-Object -First 1
        if (-not $latest) {
            throw "No snapshots available under $snapRoot"
        }
        $SnapshotPath = $latest.FullName
    }

    if (-not (Test-Path $SnapshotPath)) {
        throw "Snapshot directory not found: $SnapshotPath"
    }

    Write-Host "[restore] Restoring from snapshot: $SnapshotPath" -ForegroundColor Cyan

    # 1. Restore shell override first so desktop is always safe
    $shellJson = Join-Path $SnapshotPath "shell.json"
    if (Test-Path $shellJson) {
        $shellInfo = Get-Content $shellJson -Raw | ConvertFrom-Json
        if ([string]::IsNullOrWhiteSpace($shellInfo.user_shell)) {
            Restore-ObuntuShellOnly -DryRun:$DryRun
        } elseif (-not $DryRun) {
            Set-ItemProperty -Path "HKCU:\SOFTWARE\Microsoft\Windows NT\CurrentVersion\Winlogon" -Name "Shell" -Value $shellInfo.user_shell
        }
    } else {
        Restore-ObuntuShellOnly -DryRun:$DryRun
    }

    # 2. Re-import exported registry files
    $regDir = Join-Path $SnapshotPath "registry"
    if (Test-Path $regDir) {
        foreach ($regFile in (Get-ChildItem -Path $regDir -Filter "*.reg")) {
            if ($DryRun) {
                Write-Host "[dry-run] Would import $($regFile.FullName)" -ForegroundColor DarkGray
            } else {
                & reg.exe import $regFile.FullName *> $null
            }
        }
    }

    # 3. Restore service startup types for services listed in services.json
    $svcFile = Join-Path $SnapshotPath "services.json"
    if (Test-Path $svcFile) {
        $savedServices = Get-Content $svcFile -Raw | ConvertFrom-Json
        $modeMap = @{
            "Auto"     = "Automatic"
            "Manual"   = "Manual"
            "Disabled" = "Disabled"
        }
        foreach ($s in $savedServices) {
            if (-not $modeMap.ContainsKey($s.StartMode)) { continue }
            $cur = Get-CimInstance -ClassName Win32_Service -Filter "Name='$($s.Name)'" -ErrorAction SilentlyContinue
            if ($cur -and $cur.StartMode -ne $s.StartMode) {
                if ($DryRun) {
                    Write-Host "[dry-run] Would restore service $($s.Name) StartMode -> $($modeMap[$s.StartMode])" -ForegroundColor DarkGray
                } else {
                    Set-Service -Name $s.Name -StartupType $modeMap[$s.StartMode] -ErrorAction SilentlyContinue
                }
            }
        }
    }

    # 4. Restore disabled scheduled tasks that were previously Ready
    $tasksFile = Join-Path $SnapshotPath "tasks.json"
    if (Test-Path $tasksFile) {
        $savedTasks = Get-Content $tasksFile -Raw | ConvertFrom-Json
        foreach ($t in $savedTasks) {
            if ($t.State -eq "Ready" -or $t.State -eq 3) {
                $cur = Get-ScheduledTask -TaskPath $t.TaskPath -TaskName $t.TaskName -ErrorAction SilentlyContinue
                if ($cur -and ($cur.State -eq "Disabled" -or $cur.State -eq 1)) {
                    if ($DryRun) {
                        Write-Host "[dry-run] Would re-enable scheduled task $($t.TaskPath)$($t.TaskName)" -ForegroundColor DarkGray
                    } else {
                        Enable-ScheduledTask -TaskPath $t.TaskPath -TaskName $t.TaskName -ErrorAction SilentlyContinue | Out-Null
                    }
                }
            }
        }
    }

    Write-Host "[restore] Snapshot restore complete. Log out and back in (or reboot) to apply all changes." -ForegroundColor Green
}

Export-ModuleMember -Function Get-ObuntuWinStateRoot, Get-ObuntuSystemFootprint, New-ObuntuSnapshot, Restore-ObuntuShellOnly, Restore-ObuntuSnapshot
