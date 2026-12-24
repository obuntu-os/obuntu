<#
.SYNOPSIS
    Obuntu for Windows — Local BYO-ISO Slimmer (Zero Redistribution)

.DESCRIPTION
    Takes a user-supplied official Microsoft Windows 11 ISO, mounts the chosen edition
    locally with Microsoft's official DISM tool, removes only safe consumer AppX bloat
    from windows/manifests/bloat-appx.json (strictly honoring protected_never_remove),
    cleans superseded WinSxS components via /StartComponentCleanup /ResetBase, injects
    an unattended autounattend.xml that skips forced cloud/telemetry OOBE prompts and
    stages Obuntu for Windows for first logon, recompresses install.wim to LZMS
    install.esd, and builds a bootable UEFI ISO locally.

    Obuntu NEVER hosts or distributes Microsoft Windows images, product keys, or
    activation tools. Windows Update, Windows Defender, BitLocker, and Secure Boot
    remain 100% intact for Cyber Essentials Plus and Qualys compliance.

.EXAMPLE
    .\windows\scripts\build-slim-iso.ps1 -SourceIso C:\ISOs\Win11_24H2_English_x64.iso -OutputIso C:\ISOs\Win11-Obuntu-Slim.iso -EditionIndex 6 -DryRun
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)]
    [string]$SourceIso,

    [Parameter(Mandatory = $true)]
    [string]$OutputIso,

    [int]$EditionIndex = 1,
    [ValidateSet("minimal", "workstation", "enterprise")]
    [string]$Profile = "workstation",
    [ValidateSet("overlay", "replace")]
    [string]$ShellMode = "overlay",
    [string]$Theme = "obuntu-obsidian",
    [string]$WorkDir = "$env:TEMP\obuntu-win-iso-work",
    [switch]$KeepXbox,
    [switch]$DryRun
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"

$WindowsRoot  = Split-Path -Parent $PSScriptRoot
$RepoRoot     = Split-Path -Parent $WindowsRoot
$ManifestPath = Join-Path $WindowsRoot "manifests\bloat-appx.json"
$AppxManifest = Get-Content $ManifestPath -Raw | ConvertFrom-Json
$Protected    = @($AppxManifest.protected_never_remove)

function Test-IsProtected($Name) {
    foreach ($p in $Protected) {
        if ($Name -like "*$p*") { return $true }
    }
    return $false
}

# Build target removal list from manifest
$RemovePatterns = New-Object System.Collections.Generic.List[string]
foreach ($prop in $AppxManifest.categories.PSObject.Properties) {
    if ($prop.Name -eq "xbox_gaming" -and $KeepXbox -and $Profile -ne "enterprise") { continue }
    foreach ($pkg in $prop.Value.packages) {
        if (-not (Test-IsProtected $pkg)) {
            $RemovePatterns.Add($pkg)
        }
    }
}

# Generate minimal unattended OOBE + FirstLogon Obuntu staging XML
$AutounattendXml = @"
<?xml version="1.0" encoding="utf-8"?>
<unattend xmlns="urn:schemas-microsoft-com:unattend">
  <settings pass="oobeSystem">
    <component name="Microsoft-Windows-Shell-Setup" processorArchitecture="amd64" publicKeyToken="31bf3856ad364e35" language="neutral" versionScope="nonSxS">
      <OOBE>
        <HideEULAPage>false</HideEULAPage>
        <HideOEMRegistrationScreen>true</HideOEMRegistrationScreen>
        <HideOnlineAccountScreens>true</HideOnlineAccountScreens>
        <HideWirelessSetupInOOBE>false</HideWirelessSetupInOOBE>
        <ProtectYourPC>3</ProtectYourPC>
      </OOBE>
      <FirstLogonCommands>
        <SynchronousCommand wcm:action="add" xmlns:wcm="http://schemas.microsoft.com/WMIConfig/2002/State">
          <Order>1</Order>
          <Description>Apply Obuntu for Windows ($Profile / $ShellMode / $Theme)</Description>
          <CommandLine>powershell.exe -NoProfile -ExecutionPolicy Bypass -File C:\Obuntu\scripts\obuntu-windows.ps1 -Defaults -Profile $Profile -ShellMode $ShellMode -Theme $Theme</CommandLine>
        </SynchronousCommand>
      </FirstLogonCommands>
    </component>
  </settings>
</unattend>
"@

if ($DryRun) {
    Write-Host "=== Obuntu for Windows — Local BYO-ISO Slimmer (DRY RUN) ===" -ForegroundColor Cyan
    Write-Host "  Source ISO:       $SourceIso"
    Write-Host "  Output ISO:       $OutputIso"
    Write-Host "  Edition Index:    $EditionIndex"
    Write-Host "  Profile / Shell:  $Profile / $ShellMode (theme: $Theme)"
    Write-Host "  AppX strip list:  $($RemovePatterns.Count) safe bloat patterns (strictly excluding $($Protected.Count) protected system/security packages)"
    Write-Host "  Servicing safety: Windows Update, Defender, BitLocker, Secure Boot & WinSxS servicing PRESERVED"
    Write-Host "  Compression:      Single-edition export + DISM /ResetBase + LZMS install.esd"
    Write-Host "  First-logon hook: C:\Obuntu\scripts\obuntu-windows.ps1 -Defaults -Profile $Profile -ShellMode $ShellMode -Theme $Theme"
    return
}

if (-not (Test-Path $SourceIso)) {
    throw "Source Windows ISO not found: $SourceIso (supply your own official Microsoft Windows 11 ISO)"
}

# Locate Microsoft ADK oscdimg.exe
$oscdimg = @(
    "${env:ProgramFiles(x86)}\Windows Kits\10\Assessment and Deployment Kit\Deployment Tools\amd64\Oscdimg\oscdimg.exe",
    "${env:ProgramFiles(x86)}\Windows Kits\10\Assessment and Deployment Kit\Deployment Tools\arm64\Oscdimg\oscdimg.exe"
) | Where-Object { Test-Path $_ } | Select-Object -First 1
if (-not $oscdimg) {
    $cmd = Get-Command oscdimg.exe -ErrorAction SilentlyContinue
    if ($cmd) { $oscdimg = $cmd.Source }
}
if (-not $oscdimg) {
    throw "oscdimg.exe not found. Install Windows ADK Deployment Tools (winget install Microsoft.WindowsADK)."
}

$IsoExtract = Join-Path $WorkDir "iso"
$MountDir   = Join-Path $WorkDir "mount"
$ExportWim  = Join-Path $WorkDir "install-single.wim"
$OutEsd     = Join-Path $IsoExtract "sources\install.esd"

if (Test-Path $WorkDir) { Remove-Item -Recurse -Force $WorkDir }
New-Item -ItemType Directory -Force -Path $IsoExtract, $MountDir | Out-Null

$mounted = $null
$wimMounted = $false
try {
    Write-Host "[iso 1/6] Mounting official Microsoft Windows ISO..." -ForegroundColor Cyan
    $mounted = Mount-DiskImage -ImagePath (Resolve-Path $SourceIso).Path -PassThru
    $driveLetter = ($mounted | Get-Volume).DriveLetter
    $srcRoot = "${driveLetter}:\"

    Write-Host "[iso 2/6] Copying ISO tree (excluding multi-edition install.wim/esd)..." -ForegroundColor Cyan
    & robocopy.exe $srcRoot $IsoExtract /E /XF "install.wim" "install.esd" /NFL /NDL /NJH /NJS | Out-Null

    $srcImage = Join-Path $srcRoot "sources\install.wim"
    if (-not (Test-Path $srcImage)) { $srcImage = Join-Path $srcRoot "sources\install.esd" }
    if (-not (Test-Path $srcImage)) { throw "Neither install.wim nor install.esd found in $srcRoot\sources" }

    Write-Host "[iso 3/6] Exporting single edition (index $EditionIndex) to editable WIM..." -ForegroundColor Cyan
    & dism.exe /Export-Image /SourceImageFile:"$srcImage" /SourceIndex:$EditionIndex /DestinationImageFile:"$ExportWim" /Compress:max /CheckIntegrity
    if ($LASTEXITCODE -ne 0) { throw "DISM Export-Image failed ($LASTEXITCODE)" }

    Write-Host "[iso 4/6] Mounting WIM, stripping safe consumer AppX bloat & staging C:\Obuntu..." -ForegroundColor Cyan
    & dism.exe /Mount-Image /ImageFile:"$ExportWim" /Index:1 /MountDir:"$MountDir"
    if ($LASTEXITCODE -ne 0) { throw "DISM Mount-Image failed ($LASTEXITCODE)" }
    $wimMounted = $true

    $provPkgs = @(Get-AppxProvisionedPackage -Path $MountDir)
    $removed = 0
    foreach ($p in $provPkgs) {
        if (Test-IsProtected $p.DisplayName) { continue }
        if ($RemovePatterns -contains $p.DisplayName) {
            Remove-AppxProvisionedPackage -Path $MountDir -PackageName $p.PackageName -ErrorAction SilentlyContinue | Out-Null
            $removed++
        }
    }
    Write-Host "  - stripped $removed provisioned consumer AppX packages from offline image" -ForegroundColor Yellow

    # Stage Obuntu Windows scripts + manifests into C:\Obuntu inside the offline image
    $stageObuntu = Join-Path $MountDir "Obuntu"
    New-Item -ItemType Directory -Force -Path (Join-Path $stageObuntu "scripts") | Out-Null
    Copy-Item -Path (Join-Path $RepoRoot "scripts\obuntu-windows.ps1") -Destination (Join-Path $stageObuntu "scripts\obuntu-windows.ps1") -Force
    Copy-Item -Path $WindowsRoot -Destination (Join-Path $stageObuntu "windows") -Recurse -Force

    # Clean superseded components cleanly while keeping Windows Update servicing 100% functional
    Write-Host "[iso 5/6] Running safe DISM /StartComponentCleanup /ResetBase & committing..." -ForegroundColor Cyan
    & dism.exe /Image:"$MountDir" /Cleanup-Image /StartComponentCleanup /ResetBase
    & dism.exe /Unmount-Image /MountDir:"$MountDir" /Commit
    if ($LASTEXITCODE -ne 0) { throw "DISM Unmount-Image failed ($LASTEXITCODE)" }
    $wimMounted = $false

    Write-Host "[iso 6/6] Compressing to LZMS install.esd & building UEFI bootable ISO..." -ForegroundColor Cyan
    & dism.exe /Export-Image /SourceImageFile:"$ExportWim" /SourceIndex:1 /DestinationImageFile:"$OutEsd" /Compress:recovery /CheckIntegrity
    if ($LASTEXITCODE -ne 0) { throw "DISM ESD compression failed ($LASTEXITCODE)" }

    # Place autounattend.xml at ISO root
    Set-Content -Path (Join-Path $IsoExtract "autounattend.xml") -Value $AutounattendXml -Encoding UTF8

    $outParent = Split-Path -Parent $OutputIso
    if ($outParent -and -not (Test-Path $outParent)) { New-Item -ItemType Directory -Force -Path $outParent | Out-Null }

    $etfs = Join-Path $IsoExtract "boot\etfsboot.com"
    $efisys = Join-Path $IsoExtract "efi\microsoft\boot\efisys.bin"
    $bootData = "2#p0,e,b`"$etfs`"#pEF,e,b`"$efisys`""
    & $oscdimg -m -o -u2 -udfver102 "-bootdata:$bootData" -l"OBUNTU_WIN11_SLIM" "$IsoExtract" "$OutputIso"
    if ($LASTEXITCODE -ne 0) { throw "oscdimg failed ($LASTEXITCODE)" }

    $srcSizeGB = [Math]::Round((Get-Item $SourceIso).Length / 1GB, 2)
    $outSizeGB = [Math]::Round((Get-Item $OutputIso).Length / 1GB, 2)
    Write-Host ("[iso] Built local slim ISO: {0} ({1} GB -> {2} GB)" -f $OutputIso, $srcSizeGB, $outSizeGB) -ForegroundColor Green
} finally {
    if ($wimMounted) {
        & dism.exe /Unmount-Image /MountDir:"$MountDir" /Discard *> $null
    }
    if ($mounted) {
        Dismount-DiskImage -ImagePath (Resolve-Path $SourceIso).Path *> $null
    }
}
