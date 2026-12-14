# Build Try-Obuntu-Windows-x64.exe AND Microsoft Store MSIX (Try-Obuntu-Windows-x64.msix)
# Uses built-in .NET Framework 4.8 csc.exe + Windows SDK MakeAppx.exe
param(
    [string]$OutDir = "$PSScriptRoot\..\..\dist",
    [string]$StoreIdentity = "Obuntu.TryObuntu",
    [string]$StorePublisher = "CN=Obuntu",
    [string]$StorePublisherDisplayName = "Obuntu",
    [string]$AppVersion = "26.4.1.0"
)
$ErrorActionPreference = "Stop"
New-Item -ItemType Directory -Force -Path $OutDir | Out-Null

$csc = "$env:WINDIR\Microsoft.NET\Framework64\v4.0.30319\csc.exe"
if (-not (Test-Path $csc)) {
    throw "Built-in .NET Framework csc.exe not found at $csc"
}

$outExe = Join-Path $OutDir "Try-Obuntu-Windows-x64.exe"
& $csc /nologo /optimize+ /target:winexe /platform:x64 `
    /out:$outExe `
    /r:System.dll /r:System.Drawing.dll /r:System.Windows.Forms.dll `
    "$PSScriptRoot\TryObuntu.cs"

if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

# Package Microsoft Store upload-ready MSIX (runFullTrust) using Windows SDK MakeAppx.exe
$makeAppx = Get-ChildItem "C:\Program Files (x86)\Windows Kits\10\bin\*\x64\makeappx.exe" -ErrorAction SilentlyContinue |
    Sort-Object FullName | Select-Object -Last 1

if ($makeAppx) {
    $stage = Join-Path $OutDir "msix-stage"
    if (Test-Path $stage) { Remove-Item -Recurse -Force $stage }
    New-Item -ItemType Directory -Force -Path (Join-Path $stage "Assets") | Out-Null

    Copy-Item $outExe (Join-Path $stage "Try-Obuntu-Windows-x64.exe") -Force
    Copy-Item (Join-Path $PSScriptRoot "msix\Assets\*") (Join-Path $stage "Assets\") -Force

    $manifest = Get-Content (Join-Path $PSScriptRoot "msix\AppxManifest.xml") -Raw
    $manifest = $manifest.Replace("__STORE_IDENTITY__", $StoreIdentity)
    $manifest = $manifest.Replace("__STORE_PUBLISHER__", $StorePublisher)
    $manifest = $manifest.Replace("__STORE_PUBLISHER_DISPLAY__", $StorePublisherDisplayName)
    $manifest = $manifest.Replace("__APP_VERSION__", $AppVersion)
    [System.IO.File]::WriteAllText((Join-Path $stage "AppxManifest.xml"), $manifest, (New-Object System.Text.UTF8Encoding $false))

    $outMsix = Join-Path $OutDir "Try-Obuntu-Windows-x64.msix"
    if (Test-Path $outMsix) { Remove-Item $outMsix -Force }
    & $makeAppx.FullName pack /o /d $stage /p $outMsix
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    Remove-Item -Recurse -Force $stage
} else {
    Write-Warning "MakeAppx.exe not found in Windows Kits — skipped MSIX packaging."
}

Get-ChildItem $OutDir -Filter "Try-Obuntu-Windows-x64.*" | Format-Table Name, Length
