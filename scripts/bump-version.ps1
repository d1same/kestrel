<#
.SYNOPSIS
  Synchronizes Kestrel's semantic version across Rust workspace, Web, Android APK,
  Windows Inno Setup installers, macOS DMG/plist, Linux .deb, MSIX, and CI workflows.

.EXAMPLE
  powershell -ExecutionPolicy Bypass -File .\scripts\bump-version.ps1 -Version 0.2.0
#>
param(
    [Parameter(Mandatory = $true)]
    [ValidatePattern('^\d+\.\d+\.\d+$')]
    [string]$Version
)

$ErrorActionPreference = 'Stop'
$Root = Resolve-Path (Join-Path $PSScriptRoot "..")
Push-Location $Root

try {
    $parts = $Version.Split('.') | ForEach-Object { [int]$_ }
    $androidCode = ($parts[0] * 10000) + ($parts[1] * 100) + $parts[2]
    if ($androidCode -lt 2) { $androidCode = 2 }

    function Replace-InFile([string]$RelPath, [string]$Pattern, [string]$Replacement) {
        $full = Join-Path $Root $RelPath
        if (-not (Test-Path $full)) {
            throw "Missing expected file: $RelPath"
        }
        $orig = [System.IO.File]::ReadAllText($full)
        $next = [regex]::Replace($orig, $Pattern, $Replacement)
        if ($next -eq $orig) {
            Write-Host "  (unchanged) $RelPath" -ForegroundColor DarkGray
        } else {
            $utf8NoBom = New-Object System.Text.UTF8Encoding($false)
            [System.IO.File]::WriteAllText($full, $next, $utf8NoBom)
            Write-Host "  updated $RelPath -> $Version" -ForegroundColor Green
        }
    }

    Write-Host "Bumping Kestrel to v$Version (Android versionCode=$androidCode)..." -ForegroundColor Cyan

    Replace-InFile "Cargo.toml" '(?m)^version = "\d+\.\d+\.\d+"$' "version = `"$Version`""
    Replace-InFile "apps\web\package.json" '"version":\s*"\d+\.\d+\.\d+"' "`"version`": `"$Version`""
    Replace-InFile "apps\android\app\build.gradle.kts" 'versionCode = \d+' "versionCode = $androidCode"
    Replace-InFile "apps\android\app\build.gradle.kts" 'versionName = "\d+\.\d+\.\d+"' "versionName = `"$Version`""

    foreach ($iss in @(
        "packaging\windows\kestrel-full-setup.iss",
        "packaging\windows\kestrel-agent-setup.iss",
        "packaging\windows\kestrel-console-setup.iss",
        "packaging\windows\kestrel-setup.iss"
    )) {
        Replace-InFile $iss '#define MyAppVersion "\d+\.\d+\.\d+"' "#define MyAppVersion `"$Version`""
    }

    Replace-InFile "packaging\linux\build-deb.sh" 'KESTREL_VERSION:-\d+\.\d+\.\d+' "KESTREL_VERSION:-$Version"
    Replace-InFile "packaging\macos\build-dmg.sh" 'KESTREL_VERSION:-\d+\.\d+\.\d+' "KESTREL_VERSION:-$Version"
    Replace-InFile "packaging\msix\AppxManifest.xml" '(?<=\s)Version="\d+\.\d+\.\d+\.0"' "Version=`"$Version.0`""
    Replace-InFile "deploy\umbrel\d1same-kestrel\umbrel-app.yml" '(?m)^version:\s*"\d+\.\d+\.\d+"$' "version: `"$Version`""

    Replace-InFile ".github\workflows\ci.yml" 'kestrel-agent_\d+\.\d+\.\d+_amd64\.deb' "kestrel-agent_${Version}_amd64.deb"
    Replace-InFile ".github\workflows\release-apps.yml" 'kestrel-agent_\d+\.\d+\.\d+_amd64\.deb' "kestrel-agent_${Version}_amd64.deb"
    Replace-InFile "crates\kestrel-server\src\main.rs" 'kestrel-agent_\d+\.\d+\.\d+_amd64\.deb' "kestrel-agent_${Version}_amd64.deb"
    Replace-InFile "crates\kestrel-server\src\main.rs" '<key>CFBundleVersion</key><string>\d+\.\d+\.\d+</string>' "<key>CFBundleVersion</key><string>$Version</string>"
    Replace-InFile "crates\kestrel-server\src\main.rs" '<key>CFBundleShortVersionString</key><string>\d+\.\d+\.\d+</string>' "<key>CFBundleShortVersionString</key><string>$Version</string>"

    Write-Host "`nDone! All version references synced to v$Version." -ForegroundColor Green
} finally {
    Pop-Location
}
