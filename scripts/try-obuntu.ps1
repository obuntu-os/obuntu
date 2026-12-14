# Try Obuntu on Windows 10/11 (x64) — Hardware-Accelerated WHPX + QEMU Runner & Native WSL2 Installer
# Usage:
#   Full Desktop VM:  irm https://raw.githubusercontent.com/Jordan-Hall/obuntu/master/scripts/try-obuntu.ps1 | iex
#   Native WSL2:      & ([scriptblock]::Create((irm https://raw.githubusercontent.com/Jordan-Hall/obuntu/master/scripts/try-obuntu.ps1))) -WSL
#   Remove WSL2:      & ([scriptblock]::Create((irm https://raw.githubusercontent.com/Jordan-Hall/obuntu/master/scripts/try-obuntu.ps1))) -UninstallWSL
param(
    [int]$RamMB = 4096,
    [int]$Cpus = [Math]::Max(2, [Math]::Min([int]($env:NUMBER_OF_PROCESSORS / 2), 6)),
    [switch]$ResetDisk,
    [switch]$WSL,
    [switch]$UninstallWSL
)
$ErrorActionPreference = "Stop"

if ($UninstallWSL) {
    Write-Host "[obuntu-wsl] Unregistering Obuntu WSL2 distribution..." -ForegroundColor Yellow
    wsl.exe --unregister Obuntu
    Write-Host "[obuntu-wsl] Done." -ForegroundColor Green
    return
}

if ($WSL) {
    $WslDir      = Join-Path $env:LOCALAPPDATA "ObuntuWSL"
    $DistroDir   = Join-Path $WslDir "distro"
    $RootfsName  = "ubuntu-26.04.1-wsl-amd64.wsl"
    $RootfsPath  = Join-Path $WslDir $RootfsName
    $RootfsUrl   = "https://releases.ubuntu.com/26.04/$RootfsName"
    $WslSumsUrl  = "https://releases.ubuntu.com/26.04/SHA256SUMS"
    $ProvUrl     = "https://raw.githubusercontent.com/Jordan-Hall/obuntu/master/scripts/install-obuntu-wsl.sh"

    New-Item -ItemType Directory -Force -Path $DistroDir | Out-Null

    wsl.exe --status *> $null
    if ($LASTEXITCODE -ne 0) {
        Write-Host "[obuntu-wsl] Enabling WSL2 (requires Administrator approval)..." -ForegroundColor Cyan
        Start-Process wsl.exe -ArgumentList "--install --no-distribution" -Verb RunAs -Wait
        wsl.exe --status *> $null
        if ($LASTEXITCODE -ne 0) {
            Write-Host "[obuntu-wsl] WSL2 enabled. Reboot Windows once, then re-run this command." -ForegroundColor Yellow
            return
        }
    }

    $existing = (wsl.exe --list --quiet 2>$null) -replace "`0", "" | ForEach-Object { $_.Trim() }
    if ($existing -contains "Obuntu") {
        Write-Host "[obuntu-wsl] Launching existing Obuntu WSL2 distro..." -ForegroundColor Green
        wsl.exe -d Obuntu
        return
    }

    if (-not (Test-Path $RootfsPath)) {
        Write-Host "[obuntu-wsl] Downloading official Ubuntu 26.04.1 LTS WSL2 rootfs (~399 MB)..." -ForegroundColor Cyan
        Start-BitsTransfer -Source $RootfsUrl -Destination "$RootfsPath.part" -Description "Downloading Ubuntu 26.04.1 LTS WSL2 rootfs"
        Write-Host "[obuntu-wsl] Verifying Canonical SHA-256 checksum..." -ForegroundColor Cyan
        try {
            $sums = (Invoke-WebRequest -UseBasicParsing $WslSumsUrl).Content
            $line = ($sums -split "`n") | Where-Object { $_ -match [regex]::Escape($RootfsName) } | Select-Object -First 1
            if ($line) {
                $expected = ($line.Trim() -split "\s+")[0].ToLower()
                $actual = (Get-FileHash -Algorithm SHA256 "$RootfsPath.part").Hash.ToLower()
                if ($expected.Length -eq 64 -and $actual -ne $expected) {
                    Remove-Item "$RootfsPath.part" -Force
                    throw "SHA-256 mismatch! Expected $expected, got $actual"
                }
                Write-Host "[obuntu-wsl] SHA-256 verified OK." -ForegroundColor Green
            }
        } catch { Write-Warning "Checksum check skipped: $_" }
        Move-Item "$RootfsPath.part" $RootfsPath -Force
    }

    Write-Host "[obuntu-wsl] Importing Obuntu into WSL2..." -ForegroundColor Cyan
    wsl.exe --import Obuntu $DistroDir $RootfsPath --version 2
    if ($LASTEXITCODE -ne 0) { throw "wsl --import failed with exit code $LASTEXITCODE" }

    $SafeUser = ($env:USERNAME.ToLower() -replace '[^a-z0-9_-]', '')
    if (-not $SafeUser -or $SafeUser -notmatch '^[a-z]') { $SafeUser = "obuntu" }

    Write-Host "[obuntu-wsl] Provisioning Obuntu CLI, AI, LLM & Security tools (user: $SafeUser)..." -ForegroundColor Cyan
    wsl.exe -d Obuntu -u root -- bash -c "curl -fsSL $ProvUrl | bash -s -- $SafeUser"
    wsl.exe --terminate Obuntu

    Write-Host "[obuntu-wsl] Obuntu WSL2 is ready! Opening shell..." -ForegroundColor Green
    wsl.exe -d Obuntu
    return
}

$DataDir  = Join-Path $env:LOCALAPPDATA "ObuntuVM"
$IsoName  = "obuntu-26.04.1-amd64.iso"
$IsoPath  = Join-Path $DataDir $IsoName
$DiskPath = Join-Path $DataDir "obuntu-disk.qcow2"
$IsoUrl   = "https://github.com/Jordan-Hall/obuntu/releases/latest/download/$IsoName"
$SumsUrl  = "https://github.com/Jordan-Hall/obuntu/releases/latest/download/SHA256SUMS"

New-Item -ItemType Directory -Force -Path $DataDir | Out-Null

function Find-QemuDir {
    foreach ($d in @("C:\Program Files\qemu", "C:\Program Files (x86)\qemu", "$env:USERPROFILE\scoop\apps\qemu\current")) {
        if (Test-Path (Join-Path $d "qemu-system-x86_64.exe")) { return $d }
    }
    $cmd = Get-Command qemu-system-x86_64.exe -ErrorAction SilentlyContinue
    if ($cmd) { return Split-Path $cmd.Source }
    return $null
}

$QemuDir = Find-QemuDir
if (-not $QemuDir) {
    Write-Host "[obuntu] Installing QEMU via winget..." -ForegroundColor Cyan
    winget install --id SoftwareFreedomConservancy.QEMU -e --accept-source-agreements --accept-package-agreements
    $QemuDir = Find-QemuDir
    if (-not $QemuDir) { throw "QEMU not found after install. Re-open PowerShell and re-run." }
}

if (-not (Test-Path $IsoPath)) {
    Write-Host "[obuntu] Downloading $IsoName (~1.8 GB)..." -ForegroundColor Cyan
    Start-BitsTransfer -Source $IsoUrl -Destination "$IsoPath.part" -Description "Downloading Obuntu 26.04.1 LTS ISO"
    Write-Host "[obuntu] Verifying SHA-256 checksum..." -ForegroundColor Cyan
    try {
        $sums = (Invoke-WebRequest -UseBasicParsing $SumsUrl).Content
        $line = ($sums -split "`n") | Where-Object { $_ -match [regex]::Escape($IsoName) } | Select-Object -First 1
        if ($line) {
            $expected = ($line.Trim() -split "\s+")[0].ToLower()
            $actual = (Get-FileHash -Algorithm SHA256 "$IsoPath.part").Hash.ToLower()
            if ($expected.Length -eq 64 -and $actual -ne $expected) {
                Remove-Item "$IsoPath.part" -Force
                throw "SHA-256 mismatch! Expected $expected, got $actual"
            }
            Write-Host "[obuntu] SHA-256 verified OK." -ForegroundColor Green
        }
    } catch { Write-Warning "Checksum lookup skipped: $_" }
    Move-Item "$IsoPath.part" $IsoPath -Force
}

if ($ResetDisk -and (Test-Path $DiskPath)) { Remove-Item $DiskPath -Force }
if (-not (Test-Path $DiskPath)) {
    Write-Host "[obuntu] Creating 32 GB thin virtual disk..." -ForegroundColor Cyan
    & (Join-Path $QemuDir "qemu-img.exe") create -f qcow2 $DiskPath 32G
}

$QemuExe = Join-Path $QemuDir "qemu-system-x86_64.exe"
$Ovmf    = Join-Path $QemuDir "share\edk2-x86_64-code.fd"
$ArgsList = @(
    "-name", "Obuntu 26.04.1 LTS",
    "-machine", "q35",
    "-accel", "whpx,kernel-irqchip=off",
    "-accel", "tcg",
    "-cpu", "max",
    "-smp", "$Cpus",
    "-m", "$RamMB",
    "-drive", "file=$DiskPath,if=virtio,format=qcow2",
    "-cdrom", $IsoPath,
    "-boot", "menu=on",
    "-device", "virtio-vga",
    "-display", "sdl,gl=off",
    "-nic", "user,model=virtio-net-pci",
    "-device", "usb-ehci", "-device", "usb-tablet",
    "-audiodev", "dsound,id=snd0", "-device", "ich9-intel-hda", "-device", "hda-duplex,audiodev=snd0"
)
if (Test-Path $Ovmf) { $ArgsList += @("-drive", "if=pflash,format=raw,readonly=on,file=$Ovmf") }

Write-Host "[obuntu] Launching Obuntu VM ($Cpus vCPUs, $RamMB MB RAM, WHPX accelerated)..." -ForegroundColor Green
& $QemuExe @ArgsList
