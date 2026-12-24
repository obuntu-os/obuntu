# Obuntu for Windows — Zero-Telemetry Privacy & Cyber Essentials Plus Hardening Module
# Mirrors Obuntu Linux's obuntu-privacy and obuntu-security baseline.

Set-StrictMode -Version Latest

function Set-ObuntuRegistryValue {
    param(
        [string]$Path,
        [string]$Name,
        [string]$Type,
        [object]$Value,
        [string]$Description,
        [switch]$DryRun
    )
    if ($DryRun) {
        Write-Host ("[dry-run] reg {0}\{1} = {2} ({3})" -f $Path, $Name, $Value, $Description) -ForegroundColor DarkGray
        return
    }
    if (-not (Test-Path $Path)) {
        New-Item -Path $Path -Force | Out-Null
    }
    New-ItemProperty -Path $Path -Name $Name -PropertyType $Type -Value $Value -Force | Out-Null
}

function Invoke-ObuntuPrivacyAndSecurity {
    [CmdletBinding()]
    param(
        [Parameter(Mandatory = $true)][string]$ManifestsDir,
        [switch]$SkipHardening,
        [switch]$DryRun
    )

    $privacy = Get-Content (Join-Path $ManifestsDir "privacy-policies.json") -Raw | ConvertFrom-Json
    $ceplus  = Get-Content (Join-Path $ManifestsDir "ceplus-hardening.json") -Raw | ConvertFrom-Json

    Write-Host "[privacy] Applying zero-telemetry, Copilot/Recall block & managed browser policies..." -ForegroundColor Cyan
    $appliedReg = 0
    foreach ($p in $privacy.registry_policies) {
        try {
            Set-ObuntuRegistryValue -Path $p.path -Name $p.name -Type $p.type -Value $p.value -Description $p.description -DryRun:$DryRun
            $appliedReg++
        } catch {
            Write-Warning ("[privacy] Skipped {0}\{1} (may require Admin): {2}" -f $p.path, $p.name, $_)
        }
    }

    Write-Host "[privacy] Setting 17 CLI/SDK telemetry opt-out environment variables (matching Obuntu Linux)..." -ForegroundColor Cyan
    $appliedEnv = 0
    foreach ($prop in $privacy.cli_env_optouts.PSObject.Properties) {
        if ($DryRun) {
            Write-Host ("[dry-run] env (User): {0}={1}" -f $prop.Name, $prop.Value) -ForegroundColor DarkGray
        } else {
            [Environment]::SetEnvironmentVariable($prop.Name, [string]$prop.Value, "User")
            Set-Item -Path ("Env:{0}" -f $prop.Name) -Value ([string]$prop.Value)
        }
        $appliedEnv++
    }

    $appliedSec = 0
    if (-not $SkipHardening) {
        Write-Host "[security] Applying Cyber Essentials Plus v3.3.1 baseline hardening..." -ForegroundColor Cyan
        foreach ($h in $ceplus.registry_hardening) {
            try {
                Set-ObuntuRegistryValue -Path $h.path -Name $h.name -Type $h.type -Value $h.value -Description $h.description -DryRun:$DryRun
                $appliedSec++
            } catch {
                Write-Warning ("[security] Skipped {0} (requires Admin): {1}" -f $h.id, $_)
            }
        }

        # Ensure Windows Firewall is enabled on all three profiles
        if ($DryRun) {
            Write-Host "[dry-run] Would ensure Windows Firewall is enabled on Domain, Private & Public profiles" -ForegroundColor DarkGray
        } else {
            try {
                Set-NetFirewallProfile -Profile Domain, Private, Public -Enabled True -ErrorAction Stop
            } catch {
                Write-Warning "[security] Could not enforce firewall profiles (requires Admin): $_"
            }
        }
    }

    return [PSCustomObject]@{
        privacy_policies = $appliedReg
        cli_env_optouts  = $appliedEnv
        security_rules   = $appliedSec
    }
}

function Invoke-ObuntuWindowsAudit {
    [CmdletBinding()]
    param(
        [Parameter(Mandatory = $true)][string]$ManifestsDir
    )

    $results = New-Object System.Collections.Generic.List[object]

    function Add-Check($Id, $Status, $Detail) {
        $results.Add([PSCustomObject]@{ id = $Id; status = $Status; detail = $Detail })
    }

    # 1. Firewall on all 3 profiles
    try {
        $profiles = Get-NetFirewallProfile -ErrorAction Stop
        $disabled = @($profiles | Where-Object { -not $_.Enabled })
        if ($disabled.Count -eq 0) {
            Add-Check "firewall_all_profiles" "PASS" "Enabled on Domain, Private & Public"
        } else {
            Add-Check "firewall_all_profiles" "FAIL" ("Disabled on: " + (($disabled.Name) -join ", "))
        }
    } catch {
        Add-Check "firewall_all_profiles" "WARN" "Could not query firewall profiles"
    }

    # 2. Windows Defender real-time protection
    try {
        $mp = Get-MpComputerStatus -ErrorAction Stop
        if ($mp.RealTimeProtectionEnabled) {
            Add-Check "defender_realtime" "PASS" "Real-time protection active"
        } else {
            Add-Check "defender_realtime" "FAIL" "Real-time protection disabled"
        }
    } catch {
        Add-Check "defender_realtime" "WARN" "Defender status unavailable (third-party AV or non-admin)"
    }

    # 3. Windows Update service intact (never broken)
    $wu = Get-Service -Name "wuauserv" -ErrorAction SilentlyContinue
    if ($wu -and $wu.StartType -ne "Disabled") {
        Add-Check "windows_update_service" "PASS" ("wuauserv StartType={0}, Status={1}" -f $wu.StartType, $wu.Status)
    } else {
        Add-Check "windows_update_service" "FAIL" "Windows Update service is disabled or missing"
    }

    # 4. Secure Boot
    try {
        $sb = Confirm-SecureBootUEFI -ErrorAction Stop
        if ($sb) { Add-Check "secure_boot" "PASS" "UEFI Secure Boot enabled" }
        else { Add-Check "secure_boot" "WARN" "UEFI Secure Boot disabled" }
    } catch {
        Add-Check "secure_boot" "WARN" "Legacy BIOS or non-admin (cannot confirm Secure Boot)"
    }

    # 5. TPM 2.0
    try {
        $tpm = Get-Tpm -ErrorAction Stop
        if ($tpm.TpmPresent -and $tpm.TpmReady) {
            Add-Check "tpm_present" "PASS" "TPM present and ready"
        } else {
            Add-Check "tpm_present" "WARN" ("TpmPresent={0}, TpmReady={1}" -f $tpm.TpmPresent, $tpm.TpmReady)
        }
    } catch {
        Add-Check "tpm_present" "WARN" "TPM status requires Administrator privileges"
    }

    # 6. BitLocker on C:
    try {
        $bl = Get-BitLockerVolume -MountPoint "C:" -ErrorAction Stop
        if ($bl.ProtectionStatus -eq "On") {
            Add-Check "bitlocker_system_drive" "PASS" ("Encrypted ({0})" -f $bl.EncryptionMethod)
        } else {
            Add-Check "bitlocker_system_drive" "WARN" ("ProtectionStatus={0} (enable BitLocker for CE+)" -f $bl.ProtectionStatus)
        }
    } catch {
        Add-Check "bitlocker_system_drive" "WARN" "BitLocker status unavailable (Home edition or non-admin)"
    }

    # 7. UAC enabled
    $uac = (Get-ItemProperty -Path "HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Policies\System" -Name "EnableLUA" -ErrorAction SilentlyContinue).EnableLUA
    if ($uac -eq 1) {
        Add-Check "uac_enabled" "PASS" "UAC enabled (EnableLUA=1)"
    } else {
        Add-Check "uac_enabled" "FAIL" "UAC disabled"
    }

    # 8. Telemetry minimised
    $tel = (Get-ItemProperty -Path "HKLM:\SOFTWARE\Policies\Microsoft\Windows\DataCollection" -Name "AllowTelemetry" -ErrorAction SilentlyContinue).AllowTelemetry
    if ($tel -eq 0) {
        Add-Check "telemetry_minimised" "PASS" "AllowTelemetry=0"
    } else {
        Add-Check "telemetry_minimised" "WARN" "Telemetry policy not yet set to 0"
    }

    # 9. Copilot & Recall disabled
    $recall = (Get-ItemProperty -Path "HKLM:\SOFTWARE\Policies\Microsoft\Windows\WindowsAI" -Name "DisableAIDataAnalysis" -ErrorAction SilentlyContinue).DisableAIDataAnalysis
    if ($recall -eq 1) {
        Add-Check "recall_disabled" "PASS" "Windows Recall disabled"
    } else {
        Add-Check "recall_disabled" "WARN" "Windows Recall policy not yet disabled"
    }

    return $results
}

Export-ModuleMember -Function Invoke-ObuntuPrivacyAndSecurity, Invoke-ObuntuWindowsAudit
