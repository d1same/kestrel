# Kestrel Mandatory Pre-Ship Verification Gate
# Run from repo root before every commit/push: .\scripts\verify.ps1
$ErrorActionPreference = 'Stop'

function Step($num, $title) {
    Write-Host "`n[$num/8] $title" -ForegroundColor Cyan
}

function Fail($msg) {
    Write-Host "FAIL: $msg" -ForegroundColor Red
    exit 1
}

Push-Location (Split-Path -Parent $PSScriptRoot)
try {
    Step 1 "Rust Clippy (workspace, all targets, -D warnings)"
    cargo clippy --workspace --all-targets -- -D warnings
    if ($LASTEXITCODE -ne 0) { Fail "cargo clippy failed (exit $LASTEXITCODE)" }

    Step 2 "Rust Workspace Tests (cargo test --workspace)"
    cargo test --workspace
    if ($LASTEXITCODE -ne 0) { Fail "cargo test failed (exit $LASTEXITCODE)" }

    Step 3 "Web Frontend Production Build (apps/web)"
    Push-Location apps\web
    try {
        npm run build
        if ($LASTEXITCODE -ne 0) { Fail "apps/web npm run build failed (exit $LASTEXITCODE)" }
    } finally {
        Pop-Location
    }

    Step 4 "Windows FreeConsole() Self-Update Swap + Detached Relaunch Smoke Test"
    $tmp = Join-Path $env:TEMP "kestrel_verify_relaunch_$(Get-Random)"
    New-Item -ItemType Directory -Force -Path $tmp | Out-Null
    try {
        $rs = Join-Path $tmp 'probe.rs'
        $exe = Join-Path $tmp 'probe.exe'
        $payload = Join-Path $tmp 'payload.exe'
        $marker = Join-Path $tmp 'child_ok.txt'
        @'
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::windows::process::CommandExt;
use std::process::{Command, Stdio};
extern "system" { fn FreeConsole() -> i32; }
fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--child") {
        let _ = fs::write(&args[2], "OK");
        return;
    }
    unsafe { FreeConsole(); }
    let exe = std::env::current_exe().unwrap();
    let parent = exe.parent().unwrap();
    let staging = parent.join(".probe.new");
    let backup = parent.join("probe.exe.old");
    let bytes = fs::read(&args[1]).unwrap();
    {
        let mut f = OpenOptions::new().write(true).create_new(true).open(&staging).unwrap();
        f.write_all(&bytes).unwrap();
        f.sync_all().unwrap();
    }
    let _ = fs::remove_file(&backup);
    fs::rename(&exe, &backup).unwrap();
    fs::rename(&staging, &exe).unwrap();
    Command::new(&exe)
        .args(["--child", &args[2]])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(0x0800_0000)
        .spawn()
        .expect("detached relaunch after FreeConsole failed");
}
'@ | Set-Content -Path $rs -Encoding UTF8
        rustc $rs -o $exe
        if ($LASTEXITCODE -ne 0) { Fail "rustc failed compiling FreeConsole relaunch probe" }
        $b = [IO.File]::ReadAllBytes($exe) + [byte[]](0x00, 0x4B, (Get-Random -Maximum 255))
        [IO.File]::WriteAllBytes($payload, $b)
        $p = Start-Process -FilePath $exe -ArgumentList $payload, $marker -WindowStyle Hidden -Wait -PassThru
        if ($p.ExitCode -ne 0) { Fail "FreeConsole relaunch probe exited $($p.ExitCode)" }
        $ok = $false
        for ($i = 0; $i -lt 30; $i++) {
            if (Test-Path $marker) { $ok = $true; break }
            Start-Sleep -Milliseconds 150
        }
        if (-not $ok) { Fail "Relaunched child did not write marker after FreeConsole() binary swap" }
        Write-Host "PASS: FreeConsole() swap + detached relaunch succeeded" -ForegroundColor Green
    } finally {
        Remove-Item -Recurse -Force $tmp -ErrorAction SilentlyContinue
    }

    Step 5 "PowerShell Installer Template AST Syntax Check"
    $src = Get-Content -Raw 'crates\kestrel-server\src\main.rs'
    $m = [regex]::Match($src, 'if filename == "kestrel-install-windows\.ps1"[\s\S]*?let ps1 = format!\(\s*"((?:[^"\\]|\\.)*)"')
    if (-not $m.Success) { Fail "Could not locate kestrel-install-windows.ps1 template" }
    $raw = $m.Groups[1].Value -replace '\\r\\n', "`r`n" -replace '\\"', '"' -replace '\\\\', '\' -replace '\{\{', '{' -replace '\}\}', '}' -replace '\{\}', 'https://remote.example.com'
    $tokens = $null; $errs = $null
    [void][System.Management.Automation.Language.Parser]::ParseInput($raw, [ref]$tokens, [ref]$errs)
    if ($errs.Count -gt 0) {
        $errs | ForEach-Object { Write-Host $_.Message -ForegroundColor Red }
        Fail "kestrel-install-windows.ps1 has $($errs.Count) PowerShell syntax error(s)"
    }
    Write-Host "PASS: PowerShell installer AST clean (0 errors)" -ForegroundColor Green

    Step 6 "Binary Build & Agent CLI Smoke Checks"
    cargo build -p kestrel-server -p kestrel-agent -p kestrel-quicksupport
    if ($LASTEXITCODE -ne 0) { Fail "cargo build failed (exit $LASTEXITCODE)" }
    .\target\debug\kestrel-agent.exe --check-permissions
    if ($LASTEXITCODE -ne 0) { Fail "kestrel-agent --check-permissions failed (exit $LASTEXITCODE)" }
    $prevEap = $ErrorActionPreference
    $ErrorActionPreference = 'Continue'
    $svcOut = (.\target\debug\kestrel-agent.exe --service 2>&1) -join ' '
    $svcExit = $LASTEXITCODE
    $ErrorActionPreference = $prevEap
    if ($svcExit -eq 0) { Fail "kestrel-agent --service should reject interactive non-SCM launch" }
    Write-Host "PASS: Agent CLI smoke checks clean ($svcOut)" -ForegroundColor Green

    Step 7 "Live Server-to-Agent Ed25519 Enrollment & RAM Smoke Test"
    $liveDir = Join-Path $env:TEMP ("kestrel-verify-" + [guid]::NewGuid().ToString("N"))
    New-Item -ItemType Directory -Force -Path $liveDir | Out-Null
    $port = 18444
    $env:KESTREL_BIND = "127.0.0.1:$port"
    $env:KESTREL_DATA_DIR = $liveDir
    $env:KESTREL_WEB_DIR = (Resolve-Path "apps\web\dist").Path
    $env:KESTREL_ENROLL_TOKEN = "ksl_test_verify_token_123"
    Copy-Item "target\debug\kestrel-server.exe" (Join-Path $liveDir "kestrel-server.exe")
    Copy-Item "target\debug\kestrel-agent.exe" (Join-Path $liveDir "kestrel-agent.exe")
    $srv = Start-Process -FilePath (Join-Path $liveDir "kestrel-server.exe") -PassThru -NoNewWindow
    $agent = $null
    try {
        Start-Sleep -Seconds 2
        $health = Invoke-RestMethod -Uri "http://127.0.0.1:$port/api/health" -Method Get -TimeoutSec 8
        if ($health.status -ne "ok") { Fail "Health check failed" }
        $agent = Start-Process -FilePath (Join-Path $liveDir "kestrel-agent.exe") -ArgumentList "--server", "ws://127.0.0.1:$port/ws/agent", "--token", "ksl_test_verify_token_123", "--name", "Verify-Host", "--no-tray", "--no-auto-update", "--identity", (Join-Path $liveDir "agent-id.json") -PassThru -NoNewWindow
        Start-Sleep -Seconds 3
        $health2 = Invoke-RestMethod -Uri "http://127.0.0.1:$port/api/health" -Method Get -TimeoutSec 8
        if ($health2.online_agents -lt 1) { Fail "Agent failed to register (online_agents=$($health2.online_agents))" }
        $srvMem = [math]::Round((Get-Process -Id $srv.Id).WorkingSet64 / 1MB, 1)
        $agMem = [math]::Round((Get-Process -Id $agent.Id).WorkingSet64 / 1MB, 1)
        Write-Host "PASS: Agent registered via Ed25519 (online_agents=$($health2.online_agents)) | RAM: server=${srvMem}MB, agent=${agMem}MB" -ForegroundColor Green
    } finally {
        if ($agent -and !$agent.HasExited) { Stop-Process -Id $agent.Id -Force }
        if ($srv -and !$srv.HasExited) { Stop-Process -Id $srv.Id -Force }
        Start-Sleep -Milliseconds 300
        Remove-Item -Recurse -Force $liveDir -ErrorAction SilentlyContinue
    }

    Step 8 "Secret & Real-IP Hygiene Scan (git diff)"
    $prevEap2 = $ErrorActionPreference
    $ErrorActionPreference = 'Continue'
    $diffLines = @(git diff -- . ':!scripts/verify.ps1' ':!packaging/msix/AppxManifest.xml' 2>$null) + @(git diff --cached -- . ':!scripts/verify.ps1' ':!packaging/msix/AppxManifest.xml' 2>$null)
    $ErrorActionPreference = $prevEap2
    $added = $diffLines | Where-Object { $_ -match '^\+[^+]' }
    $hits = ($added | Select-String -Pattern '(?i)(api_key\s*=\s*"[^"]+"|secret_key\s*=\s*"[^"]+"|BEGIN PRIVATE KEY|\b(?!192\.0\.2\.|10\.0\.0\.|127\.0\.0\.|0\.0\.0\.)(?:\d{1,3}\.){3}\d{1,3}\b)')
    if ($hits) {
        $hits | ForEach-Object { Write-Host $_ -ForegroundColor Red }
        Fail "Potential secret or real IP found in git diff"
    }
    Write-Host "PASS: Secret & real-IP scan clean" -ForegroundColor Green

    Write-Host "`nALL 8/8 PRE-SHIP CHECKS PASSED!" -ForegroundColor Green
    exit 0
} finally {
    Pop-Location
}
