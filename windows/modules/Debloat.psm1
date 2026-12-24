# Obuntu for Windows — Safe Debloat & Service/Task Lightweighting Module
# Strictly honors protected_never_remove and protected_never_touch guards so
# Windows Update, Defender, Firewall, BitLocker, and WinUI runtimes stay intact.

Set-StrictMode -Version Latest

function Test-ObuntuIsProtectedAppx {
    param(
        [string]$PackageName,
        [string[]]$ProtectedList
    )
    foreach ($p in $ProtectedList) {
        if ($PackageName -like "*$p*") {
            return $true
        }
    }
    return $false
}

function Invoke-ObuntuDebloat {
    [CmdletBinding()]
    param(
        [Parameter(Mandatory = $true)][string]$ManifestsDir,
        [ValidateSet("minimal", "workstation", "enterprise")][string]$Profile = "workstation",
        [switch]$KeepXbox,
        [switch]$KeepOneDrive,
        [switch]$DisableSearchIndexer,
        [switch]$DryRun
    )

    $appxManifest = Get-Content (Join-Path $ManifestsDir "bloat-appx.json") -Raw | ConvertFrom-Json
    $svcManifest  = Get-Content (Join-Path $ManifestsDir "services.json") -Raw | ConvertFrom-Json

    $protectedAppx = @($appxManifest.protected_never_remove)
    $protectedSvcs = @($svcManifest.protected_never_touch | ForEach-Object { $_.ToLowerInvariant() })

    $removedAppx = New-Object System.Collections.Generic.List[string]
    $tunedSvcs   = New-Object System.Collections.Generic.List[string]
    $disabledTasks = New-Object System.Collections.Generic.List[string]

    Write-Host "[debloat] Scanning removable inbox AppX packages (profile: $Profile)..." -ForegroundColor Cyan

    foreach ($catProp in $appxManifest.categories.PSObject.Properties) {
        $catName = $catProp.Name
        $cat = $catProp.Value

        if ($catName -eq "xbox_gaming" -and $KeepXbox -and $Profile -ne "enterprise") {
            Write-Host "[debloat] Keeping category '$catName' (-KeepXbox requested)." -ForegroundColor DarkGray
            continue
        }

        foreach ($pkgPattern in $cat.packages) {
            if (Test-ObuntuIsProtectedAppx -PackageName $pkgPattern -ProtectedList $protectedAppx) {
                Write-Warning "[debloat] REFUSED protected AppX pattern: $pkgPattern"
                continue
            }

            $installed = @(Get-AppxPackage -AllUsers -Name $pkgPattern -ErrorAction SilentlyContinue)
            if (-not $installed) {
                $installed = @(Get-AppxPackage -Name $pkgPattern -ErrorAction SilentlyContinue)
            }
            foreach ($pkg in $installed) {
                if (Test-ObuntuIsProtectedAppx -PackageName $pkg.Name -ProtectedList $protectedAppx) {
                    Write-Warning "[debloat] REFUSED protected installed AppX: $($pkg.Name)"
                    continue
                }
                if ($DryRun) {
                    Write-Host "[dry-run] Would remove AppX: $($pkg.Name)" -ForegroundColor DarkGray
                } else {
                    try {
                        Remove-AppxPackage -Package $pkg.PackageFullName -ErrorAction Stop
                        Write-Host "  - removed AppX: $($pkg.Name)" -ForegroundColor Yellow
                    } catch {
                        Write-Warning "  ! could not remove $($pkg.Name): $_"
                    }
                }
                $removedAppx.Add($pkg.Name)
            }

            # Also deprovision from the OS image so new user profiles stay clean
            $prov = @(Get-AppxProvisionedPackage -Online -ErrorAction SilentlyContinue |
                Where-Object { $_.DisplayName -eq $pkgPattern })
            foreach ($p in $prov) {
                if (Test-ObuntuIsProtectedAppx -PackageName $p.DisplayName -ProtectedList $protectedAppx) {
                    continue
                }
                if ($DryRun) {
                    Write-Host "[dry-run] Would deprovision AppX: $($p.DisplayName)" -ForegroundColor DarkGray
                } else {
                    Remove-AppxProvisionedPackage -Online -PackageName $p.PackageName -ErrorAction SilentlyContinue | Out-Null
                }
            }
        }
    }

    # Optional consumer OneDrive removal (preserves user files)
    if (-not $KeepOneDrive) {
        $odSetup64 = Join-Path $env:SystemRoot "SysWOW64\OneDriveSetup.exe"
        $odSetup32 = Join-Path $env:SystemRoot "System32\OneDriveSetup.exe"
        $odBin = if (Test-Path $odSetup64) { $odSetup64 } elseif (Test-Path $odSetup32) { $odSetup32 } else { $null }
        if ($odBin) {
            if ($DryRun) {
                Write-Host "[dry-run] Would uninstall consumer OneDrive via $odBin /uninstall" -ForegroundColor DarkGray
            } else {
                Get-Process -Name "OneDrive" -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue
                Start-Process -FilePath $odBin -ArgumentList "/uninstall" -Wait -WindowStyle Hidden -ErrorAction SilentlyContinue
                Write-Host "  - uninstalled consumer OneDrive client (existing files untouched)" -ForegroundColor Yellow
            }
        }
    }

    # Tune safe background services
    Write-Host "[debloat] Tuning safe background services (Windows Update, Defender & Firewall protected)..." -ForegroundColor Cyan
    foreach ($svc in $svcManifest.services) {
        if ($protectedSvcs -contains $svc.name.ToLowerInvariant()) {
            Write-Warning "[debloat] REFUSED protected service: $($svc.name)"
            continue
        }
        if ($svc.category -eq "xbox_gaming" -and $KeepXbox -and $Profile -ne "enterprise") {
            continue
        }
        if ($svc.name -eq "WSearch" -and -not $DisableSearchIndexer) {
            continue
        }

        $existing = Get-Service -Name $svc.name -ErrorAction SilentlyContinue
        if (-not $existing) { continue }

        if ($DryRun) {
            Write-Host ("[dry-run] Would set service {0} -> {1} (stop={2})" -f $svc.name, $svc.target_startup, $svc.stop_now) -ForegroundColor DarkGray
        } else {
            try {
                if ($svc.stop_now -and $existing.Status -eq "Running") {
                    Stop-Service -Name $svc.name -Force -ErrorAction SilentlyContinue
                }
                Set-Service -Name $svc.name -StartupType $svc.target_startup -ErrorAction Stop
                Write-Host ("  - service {0} -> {1}" -f $svc.name, $svc.target_startup) -ForegroundColor Yellow
            } catch {
                Write-Warning ("  ! service {0} skipped: {1}" -f $svc.name, $_)
            }
        }
        $tunedSvcs.Add($svc.name)
    }

    # Disable telemetry scheduled tasks
    Write-Host "[debloat] Disabling telemetry & bloat scheduled tasks..." -ForegroundColor Cyan
    foreach ($fullTask in $svcManifest.scheduled_tasks_disable) {
        $lastSlash = $fullTask.LastIndexOf('\')
        $taskPath  = $fullTask.Substring(0, $lastSlash + 1)
        $taskName  = $fullTask.Substring($lastSlash + 1)

        $task = Get-ScheduledTask -TaskPath $taskPath -TaskName $taskName -ErrorAction SilentlyContinue
        if (-not $task) { continue }
        if ($task.State -eq "Disabled") { continue }

        if ($DryRun) {
            Write-Host "[dry-run] Would disable scheduled task: $fullTask" -ForegroundColor DarkGray
        } else {
            Disable-ScheduledTask -TaskPath $taskPath -TaskName $taskName -ErrorAction SilentlyContinue | Out-Null
            Write-Host "  - disabled task: $fullTask" -ForegroundColor Yellow
        }
        $disabledTasks.Add($fullTask)
    }

    return [PSCustomObject]@{
        removed_appx   = $removedAppx.Count
        tuned_services = $tunedSvcs.Count
        disabled_tasks = $disabledTasks.Count
    }
}

Export-ModuleMember -Function Test-ObuntuIsProtectedAppx, Invoke-ObuntuDebloat
