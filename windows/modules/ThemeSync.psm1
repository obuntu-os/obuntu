# Obuntu for Windows — Live 27-Theme Sync Engine
# Reads windows/themes/themes.json (generated directly from overlay/usr/share/obuntu/themes/*/colors.toml)
# and applies the active palette to the native Rust Obuntu shell/WM (shell.json), Windows DWM/Dark mode,
# Windows Terminal, WezTerm, Flea (%APPDATA%\flea\colors.toml), and optional VS Code.

Set-StrictMode -Version Latest

function Get-ObuntuWindowsThemes {
    param([Parameter(Mandatory = $true)][string]$WindowsRoot)
    $themesPath = Join-Path $WindowsRoot "themes\themes.json"
    if (-not (Test-Path $themesPath)) {
        throw "Themes catalogue not found at $themesPath"
    }
    return (Get-Content $themesPath -Raw | ConvertFrom-Json)
}

function Convert-HexToDwordBgr {
    param([string]$HexColor)
    $h = $HexColor.TrimStart('#')
    $r = [Convert]::ToInt32($h.Substring(0, 2), 16)
    $g = [Convert]::ToInt32($h.Substring(2, 2), 16)
    $b = [Convert]::ToInt32($h.Substring(4, 2), 16)
    # Windows DWM AccentColor uses 0xAABBGGRR
    return ([int]0xFF000000 -bor ($b -shl 16) -bor ($g -shl 8) -bor $r)
}

function Set-ObuntuWindowsTheme {
    [CmdletBinding()]
    param(
        [Parameter(Mandatory = $true)][string]$WindowsRoot,
        [string]$ThemeId = "obuntu-obsidian",
        [switch]$IncludeVsCode,
        [switch]$DryRun
    )

    $catalog = Get-ObuntuWindowsThemes -WindowsRoot $WindowsRoot
    $theme = $catalog.themes.PSObject.Properties[$ThemeId].Value
    if (-not $theme) {
        $valid = ($catalog.themes.PSObject.Properties.Name | Sort-Object) -join ", "
        throw "Unknown Obuntu theme '$ThemeId'. Available: $valid"
    }

    $c = $theme.colors
    $isLight = ($theme.mode -eq "light")
    $stateDir = Join-Path $env:LOCALAPPDATA "Obuntu\current"

    Write-Host ("[theme] Applying '{0}' ({1}, {2})..." -f $theme.name, $ThemeId, $theme.mode) -ForegroundColor Cyan

    if ($DryRun) {
        Write-Host ("[dry-run] Would write shell.json + flea colors.toml + Windows DWM accent for {0}" -f $ThemeId) -ForegroundColor DarkGray
        return $theme
    }

    New-Item -ItemType Directory -Force -Path $stateDir | Out-Null

    # 1. Write Obuntu live shell.json token file (same shape as Linux ~/.config/obuntu/current/shell.json)
    $shellJson = [PSCustomObject]@{
        id      = $ThemeId
        name    = $theme.name
        mode    = $theme.mode
        colors  = $c
    }
    $shellJson | ConvertTo-Json -Depth 4 | Set-Content -Path (Join-Path $stateDir "shell.json") -Encoding UTF8
    Set-Content -Path (Join-Path $stateDir "theme-id") -Value $ThemeId -Encoding UTF8

    # 2. Sync Flea colors.toml (%APPDATA%\flea\colors.toml)
    $fleaDir = Join-Path $env:APPDATA "flea"
    New-Item -ItemType Directory -Force -Path $fleaDir | Out-Null
    $fleaToml = @"
# Synced by Obuntu for Windows ($ThemeId)
[colors]
bg = "$($c.bg)"
surface = "$($c.surface)"
fg = "$($c.fg)"
muted = "$($c.muted)"
accent = "$($c.accent)"
accent2 = "$($c.accent2)"
border = "$($c.border)"
red = "$($c.red)"
green = "$($c.green)"
yellow = "$($c.yellow)"
cyan = "$($c.cyan)"
"@
    Set-Content -Path (Join-Path $fleaDir "colors.toml") -Value $fleaToml -Encoding UTF8

    # 5. Sync Windows Light/Dark mode + DWM accent color
    $persPath = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize"
    if (-not (Test-Path $persPath)) { New-Item -Path $persPath -Force | Out-Null }
    $lightVal = if ($isLight) { 1 } else { 0 }
    Set-ItemProperty -Path $persPath -Name "AppsUseLightTheme" -Type DWord -Value $lightVal -ErrorAction SilentlyContinue
    Set-ItemProperty -Path $persPath -Name "SystemUsesLightTheme" -Type DWord -Value $lightVal -ErrorAction SilentlyContinue
    Set-ItemProperty -Path $persPath -Name "EnableTransparency" -Type DWord -Value 0 -ErrorAction SilentlyContinue

    $dwmPath = "HKCU:\Software\Microsoft\Windows\DWM"
    if (Test-Path $dwmPath) {
        $abgr = Convert-HexToDwordBgr -HexColor $c.accent
        Set-ItemProperty -Path $dwmPath -Name "AccentColor" -Type DWord -Value $abgr -ErrorAction SilentlyContinue
        Set-ItemProperty -Path $dwmPath -Name "ColorPrevalence" -Type DWord -Value 1 -ErrorAction SilentlyContinue
    }

    # 6. Inject Obuntu scheme into Windows Terminal settings.json (if installed)
    $wtCandidates = @(
        (Join-Path $env:LOCALAPPDATA "Packages\Microsoft.WindowsTerminal_8wekyb3d8bbwe\LocalState\settings.json"),
        (Join-Path $env:LOCALAPPDATA "Microsoft\Windows Terminal\settings.json")
    )
    foreach ($wtPath in $wtCandidates) {
        if (-not (Test-Path $wtPath)) { continue }
        try {
            $wt = Get-Content $wtPath -Raw | ConvertFrom-Json
            $scheme = [PSCustomObject]@{
                name                = "Obuntu Current"
                background          = $c.bg
                foreground          = $c.fg
                cursorColor         = $c.accent
                selectionBackground = $c.surface
                black               = $c.bg
                brightBlack         = $c.muted
                red                 = $c.red
                brightRed           = $c.red
                green               = $c.green
                brightGreen         = $c.accent2
                yellow              = $c.yellow
                brightYellow        = $c.yellow
                blue                = $c.accent
                brightBlue          = $c.accent
                purple              = $c.accent2
                brightPurple        = $c.accent2
                cyan                = $c.cyan
                brightCyan          = $c.cyan
                white               = $c.fg
                brightWhite         = $c.fg
            }
            $others = @($wt.schemes | Where-Object { $_.name -ne "Obuntu Current" })
            $wt.schemes = @($others + $scheme)
            if (-not $wt.profiles.defaults) {
                $wt.profiles | Add-Member -NotePropertyName defaults -NotePropertyValue ([PSCustomObject]@{}) -Force
            }
            $wt.profiles.defaults | Add-Member -NotePropertyName colorScheme -NotePropertyValue "Obuntu Current" -Force
            $wt | ConvertTo-Json -Depth 12 | Set-Content -Path $wtPath -Encoding UTF8
        } catch {
            Write-Warning "[theme] Could not update Windows Terminal settings: $_"
        }
    }

    # 7. Opt-in VS Code colorCustomizations (matches obuntu-theme-set --extra)
    if ($IncludeVsCode) {
        $vsPath = Join-Path $env:APPDATA "Code\User\settings.json"
        if (Test-Path $vsPath) {
            try {
                $vs = Get-Content $vsPath -Raw | ConvertFrom-Json
                $custom = [PSCustomObject]@{
                    "editor.background"         = $c.bg
                    "editor.foreground"         = $c.fg
                    "sideBar.background"        = $c.surface
                    "activityBar.background"    = $c.bg
                    "statusBar.background"      = $c.surface
                    "statusBar.foreground"      = $c.fg
                    "panel.background"          = $c.bg
                    "panel.border"              = $c.border
                    "focusBorder"               = $c.accent
                }
                $vs | Add-Member -NotePropertyName "workbench.colorCustomizations" -NotePropertyValue $custom -Force
                $vs | ConvertTo-Json -Depth 12 | Set-Content -Path $vsPath -Encoding UTF8
            } catch {
                Write-Warning "[theme] Could not update VS Code settings: $_"
            }
        }
    }

    Write-Host ("[theme] Active Windows theme set to '{0}'." -f $ThemeId) -ForegroundColor Green
    return $theme
}

Export-ModuleMember -Function Get-ObuntuWindowsThemes, Set-ObuntuWindowsTheme
