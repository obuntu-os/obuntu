# Build Try-Obuntu-Windows-x64.exe on Windows using built-in .NET Framework 4.8 csc.exe
param(
    [string]$OutDir = "$PSScriptRoot\..\..\dist"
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
Get-Item $outExe | Format-Table Name, Length
