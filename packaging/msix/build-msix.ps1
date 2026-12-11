param(
    [string]$OutPath = "dist\KestrelDesktop.msix"
)
$ErrorActionPreference = "Stop"

Write-Host "==> Building release kestrel-desktop.exe..." -ForegroundColor Cyan
cargo build --release -p kestrel-desktop
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

$stage = Join-Path $env:TEMP ("kestrel-msix-" + [guid]::NewGuid().ToString("N"))
New-Item -ItemType Directory -Force -Path (Join-Path $stage "Assets") | Out-Null
Copy-Item "target\release\kestrel-desktop.exe" (Join-Path $stage "kestrel-desktop.exe")
Copy-Item "packaging\msix\AppxManifest.xml" (Join-Path $stage "AppxManifest.xml")

$makeappx = Get-Command makeappx.exe -ErrorAction SilentlyContinue
if (-not $makeappx) {
    Write-Warning "Windows SDK makeappx.exe not in PATH. Staged MSIX layout ready at: $stage"
    Write-Host "Install Windows 11 SDK and re-run to pack $OutPath for Microsoft Store submission." -ForegroundColor Yellow
    exit 0
}

New-Item -ItemType Directory -Force -Path (Split-Path $OutPath) | Out-Null
& $makeappx.Source pack /d $stage /p $OutPath /o
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
Remove-Item -Recurse -Force $stage -ErrorAction SilentlyContinue
Write-Host "==> MSIX package ready: $OutPath" -ForegroundColor Green
