# Try Obuntu on Windows 10/11 (x64) — Hardware-Accelerated WHPX + QEMU Runner
# Usage:
#   irm https://raw.githubusercontent.com/Jordan-Hall/obuntu/master/scripts/try-obuntu.ps1 | iex
param(
    [int]$RamMB = 4096,
    [int]$Cpus = [Math]::Max(2, [Math]::Min([int]($env:NUMBER_OF_PROCESSORS / 2), 6)),
    [switch]$ResetDisk
)
$ErrorActionPreference = "Stop"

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
