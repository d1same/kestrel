$ErrorActionPreference = "Stop"

Write-Host "==> 1/3 Running Rust workspace tests & building binaries..." -ForegroundColor Cyan
cargo test --workspace
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
cargo build -p kestrel-server -p kestrel-agent -p kestrel-quicksupport
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

Write-Host "==> 2/3 Building Web & Android PWA (TypeScript strict check + Vite bundle)..." -ForegroundColor Cyan
Push-Location apps\web
npm.cmd run build
$webExit = $LASTEXITCODE
Pop-Location
if ($webExit -ne 0) { exit $webExit }

Write-Host "==> 3/3 Running Rust-to-Server-to-Agent live smoke test..." -ForegroundColor Cyan
$tmpDir = Join-Path $env:TEMP ("kestrel-verify-" + [guid]::NewGuid().ToString("N"))
New-Item -ItemType Directory -Force -Path $tmpDir | Out-Null
$port = 18444
$env:KESTREL_BIND = "127.0.0.1:$port"
$env:KESTREL_DATA_DIR = $tmpDir
$env:KESTREL_WEB_DIR = (Resolve-Path "apps\web\dist").Path
$env:KESTREL_ENROLL_TOKEN = "ksl_test_verify_token_123"

Copy-Item "target\debug\kestrel-server.exe" (Join-Path $tmpDir "kestrel-server.exe")
Copy-Item "target\debug\kestrel-agent.exe" (Join-Path $tmpDir "kestrel-agent.exe")

$srv = Start-Process -FilePath (Join-Path $tmpDir "kestrel-server.exe") -PassThru -NoNewWindow
$agent = $null
try {
    Start-Sleep -Seconds 2
    $health = Invoke-RestMethod -Uri "http://127.0.0.1:$port/api/health" -Method Get -TimeoutSec 8
    if ($health.status -ne "ok") { throw "Health check failed" }
    Write-Host "    Server healthy (zero_port_mode=$($health.zero_port_mode))" -ForegroundColor Green

    $agent = Start-Process -FilePath (Join-Path $tmpDir "kestrel-agent.exe") -ArgumentList "--server", "ws://127.0.0.1:$port/ws/agent", "--token", "ksl_test_verify_token_123", "--name", "Verify-Host", "--identity", (Join-Path $tmpDir "agent-id.json") -PassThru -NoNewWindow
    Start-Sleep -Seconds 3

    $health2 = Invoke-RestMethod -Uri "http://127.0.0.1:$port/api/health" -Method Get -TimeoutSec 8
    if ($health2.online_agents -lt 1) { throw "Agent failed to register (online_agents=$($health2.online_agents))" }
    $srvMem = [math]::Round((Get-Process -Id $srv.Id).WorkingSet64 / 1MB, 1)
    $agMem = [math]::Round((Get-Process -Id $agent.Id).WorkingSet64 / 1MB, 1)
    Write-Host "    Agent registered via Ed25519 proof (online_agents=$($health2.online_agents)) | RAM: server=${srvMem}MB, agent=${agMem}MB" -ForegroundColor Green
}
finally {
    if ($agent -and !$agent.HasExited) { Stop-Process -Id $agent.Id -Force }
    if ($srv -and !$srv.HasExited) { Stop-Process -Id $srv.Id -Force }
    Start-Sleep -Milliseconds 300
    Remove-Item -Recurse -Force $tmpDir -ErrorAction SilentlyContinue
}

Write-Host "==> ALL VERIFICATION CHECKS PASSED!" -ForegroundColor Green
