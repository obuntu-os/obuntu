<#
.SYNOPSIS
    Builds or installs native Windows Flea (thisisgm/flea) into %LOCALAPPDATA%\Obuntu\bin\flea.exe
    and syncs Obuntu's active colors.toml theme.

.DESCRIPTION
    Supports two clean paths:
      1. -BinaryZip + -ExpectedSha256: verifies a prebuilt Windows release archive by SHA-256
         and installs flea.exe (matches scripts/build-flea-deb.sh checksum discipline).
      2. -FromSource: clones a Windows-enabled Flea fork/branch and builds with Rust + MSVC.
#>
[CmdletBinding()]
param(
    [string]$SourceRepo = "https://github.com/thisisgm/flea.git",
    [string]$GitRef = "v0.5.1",
    [string]$BinaryZip = "",
    [string]$ExpectedSha256 = "",
    [switch]$FromSource,
    [switch]$DryRun
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"

$InstallDir = Join-Path $env:LOCALAPPDATA "Obuntu\bin"
$FleaExe    = Join-Path $InstallDir "flea.exe"

if ($DryRun) {
    Write-Host "[dry-run] Flea Windows target path: $FleaExe" -ForegroundColor DarkGray
    if ($BinaryZip) {
        Write-Host "[dry-run] Would verify SHA-256 and extract $BinaryZip -> $InstallDir" -ForegroundColor DarkGray
    } elseif ($FromSource) {
        Write-Host "[dry-run] Would clone $SourceRepo ($GitRef) and run cargo build --release" -ForegroundColor DarkGray
    } else {
        Write-Host "[dry-run] No prebuilt Windows Flea release pinned yet; obuntu-files.cmd will use Yazi/Explorer fallback." -ForegroundColor DarkGray
    }
    return
}

New-Item -ItemType Directory -Force -Path $InstallDir | Out-Null

if ($BinaryZip) {
    if (-not (Test-Path $BinaryZip)) { throw "Flea archive not found: $BinaryZip" }
    if (-not $ExpectedSha256) { throw "Refusing to install unverified binary: pass -ExpectedSha256." }
    $actual = (Get-FileHash -Algorithm SHA256 -Path $BinaryZip).Hash.ToLowerInvariant()
    if ($actual -ne $ExpectedSha256.ToLowerInvariant()) {
        throw "SHA-256 mismatch for $BinaryZip! Expected $ExpectedSha256, got $actual"
    }
    $tmp = Join-Path $env:TEMP ("obuntu-flea-" + [guid]::NewGuid().ToString("N"))
    New-Item -ItemType Directory -Force -Path $tmp | Out-Null
    try {
        Expand-Archive -Path $BinaryZip -DestinationPath $tmp -Force
        $bin = Get-ChildItem -Path $tmp -Recurse -Filter "flea*.exe" | Select-Object -First 1
        if (-not $bin) { throw "No flea*.exe binary found inside $BinaryZip" }
        Copy-Item -Path $bin.FullName -Destination $FleaExe -Force
        Write-Host "[flea-win] Installed verified Flea binary -> $FleaExe" -ForegroundColor Green
    } finally {
        Remove-Item -Recurse -Force $tmp -ErrorAction SilentlyContinue
    }
    return
}

if ($FromSource) {
    foreach ($tool in @("git", "cargo")) {
        if (-not (Get-Command $tool -ErrorAction SilentlyContinue)) {
            throw "Required build tool '$tool' not found on PATH (install Git and Rust MSVC toolchain)."
        }
    }
    $buildRoot = Join-Path $env:LOCALAPPDATA "Obuntu\build\flea-src"
    if (Test-Path $buildRoot) { Remove-Item -Recurse -Force $buildRoot }
    & git clone --depth 1 --branch $GitRef $SourceRepo $buildRoot
    if ($LASTEXITCODE -ne 0) { throw "git clone failed for $SourceRepo ($GitRef)" }
    Push-Location $buildRoot
    try {
        & cargo build --release
        if ($LASTEXITCODE -ne 0) {
            throw "cargo build failed (upstream $GitRef may still require the Windows GPUI/Win32 shims documented in windows/flea/PORTING-PLAN.md)."
        }
        $built = Get-ChildItem -Path (Join-Path $buildRoot "target\release") -Filter "flea*.exe" | Select-Object -First 1
        if (-not $built) { throw "Build succeeded but no flea*.exe produced in target\release" }
        Copy-Item -Path $built.FullName -Destination $FleaExe -Force
        Write-Host "[flea-win] Built and installed Flea -> $FleaExe" -ForegroundColor Green
    } finally {
        Pop-Location
    }
    return
}

Write-Host "[flea-win] Upstream Windows Flea release is not yet pinned. See windows\flea\PORTING-PLAN.md or pass -FromSource / -BinaryZip." -ForegroundColor Yellow
