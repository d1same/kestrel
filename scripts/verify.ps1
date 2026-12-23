# Kestrel Mandatory Pre-Ship Verification Gate
# Run from repo root before every commit/push: .\scripts\verify.ps1
$ErrorActionPreference = 'Stop'

function Step($num, $title) {
    Write-Host "`n[$num/9] $title" -ForegroundColor Cyan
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

    Step 3 "Web Frontend Unit Tests & Production Build (apps/web)"
    Push-Location apps\web
    try {
        node --experimental-strip-types --test tests\crypto.test.ts
        if ($LASTEXITCODE -ne 0) { Fail "apps/web crypto unit tests failed (exit $LASTEXITCODE)" }
        & npm.cmd run build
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
    cargo build -p kestrel-server -p kestrel-agent -p kestrel-quicksupport -p kestrel-mcp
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

        Step 8 "Live RMM Suite E2E Verification (RBAC, Branding, Alerts, Cron, Offline Queue, Software, Logs, Disk, Export)"
        $base = "http://127.0.0.1:$port"
        $setup = Invoke-RestMethod -Uri "$base/api/auth/setup" -Method Post -ContentType "application/json" -Body (@{ username = "admin"; password = "VerifyPassword123!"; ephemeral = $true } | ConvertTo-Json)
        $adminHdr = @{ Authorization = "Bearer $($setup.token)" }
        $devs = Invoke-RestMethod -Uri "$base/api/devices" -Headers $adminHdr
        if ($devs.Count -lt 1) { Fail "No enrolled device returned from /api/devices" }
        $devId = $devs[0].device_id
        # Assign device to group "Lab"
        Invoke-RestMethod -Uri "$base/api/devices/$devId/meta" -Method Put -Headers $adminHdr -ContentType "application/json" -Body (@{ notes = "Verify host"; tags = @("qa"); group = "Lab"; pinned = $true } | ConvertTo-Json) | Out-Null

        # 1. RBAC: create viewer + group-scoped technician
        Invoke-RestMethod -Uri "$base/api/users" -Method Post -Headers $adminHdr -ContentType "application/json" -Body (@{ username = "viewer1"; password = "ViewerPassword123!"; role = "viewer"; allowed_groups = @("Lab") } | ConvertTo-Json) | Out-Null
        Invoke-RestMethod -Uri "$base/api/users" -Method Post -Headers $adminHdr -ContentType "application/json" -Body (@{ username = "techother"; password = "TechPassword123!"; role = "technician"; allowed_groups = @("OtherGroup") } | ConvertTo-Json) | Out-Null
        $vLogin = Invoke-RestMethod -Uri "$base/api/auth/login" -Method Post -ContentType "application/json" -Body (@{ username = "viewer1"; password = "ViewerPassword123!"; ephemeral = $true } | ConvertTo-Json)
        $vHdr = @{ Authorization = "Bearer $($vLogin.token)" }
        $vBlocked = $false
        try {
            Invoke-RestMethod -Uri "$base/api/users" -Headers $vHdr | Out-Null
        } catch {
            if ($_.Exception.Response.StatusCode.value__ -eq 403) { $vBlocked = $true }
        }
        if (-not $vBlocked) { Fail "RBAC failure: viewer was not 403-blocked from /api/users" }
        $tLogin = Invoke-RestMethod -Uri "$base/api/auth/login" -Method Post -ContentType "application/json" -Body (@{ username = "techother"; password = "TechPassword123!"; ephemeral = $true } | ConvertTo-Json)
        $tDevs = Invoke-RestMethod -Uri "$base/api/devices" -Headers @{ Authorization = "Bearer $($tLogin.token)" }
        if ($tDevs.Count -ne 0) { Fail "RBAC group scoping failed: techother saw $($tDevs.Count) device(s) outside OtherGroup" }

        # 2. White-label Branding + SVG XSS rejection
        $svgRejected = $false
        try {
            Invoke-RestMethod -Uri "$base/api/settings/branding" -Method Put -Headers $adminHdr -ContentType "application/json" -Body (@{ brand_name = "Bad"; tagline = "XSS"; accent_color = "#f97316"; logo_data_url = "data:image/svg+xml;base64,PHN2Zz4=" } | ConvertTo-Json) | Out-Null
        } catch {
            if ($_.Exception.Response.StatusCode.value__ -eq 400) { $svgRejected = $true }
        }
        if (-not $svgRejected) { Fail "Branding validator failed to reject SVG data URL" }
        Invoke-RestMethod -Uri "$base/api/settings/branding" -Method Put -Headers $adminHdr -ContentType "application/json" -Body (@{ brand_name = "Acme Remote"; tagline = "Managed IT"; accent_color = "#10b981"; logo_data_url = $null } | ConvertTo-Json) | Out-Null
        $pubBrand = Invoke-RestMethod -Uri "$base/api/public/branding"
        if ($pubBrand.brand_name -ne "Acme Remote") { Fail "Public branding did not return updated brand_name" }

        # 3. Alert Rules + Scheduled Cron Jobs
        $ar = Invoke-RestMethod -Uri "$base/api/rmm/alerts/rules" -Method Post -Headers $adminHdr -ContentType "application/json" -Body (@{ name = "Disk High"; metric = "disk_percent"; operator = "gt"; threshold = 95; duration_secs = 60; cooldown_mins = 15; enabled = $true } | ConvertTo-Json)
        if (-not $ar.id) { Fail "Alert rule creation failed" }
        $sch = Invoke-RestMethod -Uri "$base/api/rmm/schedules" -Method Post -Headers $adminHdr -ContentType "application/json" -Body (@{ name = "Sunday Patch"; cron_expr = "0 3 * * 0"; action = "patch_scan"; target_type = "group"; target_value = "Lab"; queue_if_offline = $true; enabled = $true } | ConvertTo-Json)
        if (-not $sch.next_run_at) { Fail "Cron schedule did not compute next_run_at" }

        # 4. Live Software Inventory, Event Logs, Disk Health, Telemetry Metrics & Asset Export
        $sw = Invoke-RestMethod -Uri "$base/api/devices/$devId/software/scan" -Method Post -Headers $adminHdr -TimeoutSec 45
        if ($null -eq $sw.items) { Fail "Software inventory scan failed" }
        $logs = Invoke-RestMethod -Uri "$base/api/devices/$devId/event-logs?level=error&limit=10" -Headers $adminHdr -TimeoutSec 30
        if (-not $logs.log_source) { Fail "Event logs endpoint failed" }
        $dh = Invoke-RestMethod -Uri "$base/api/devices/$devId/disk-health" -Headers $adminHdr -TimeoutSec 30
        if (-not $dh.encryption_status) { Fail "Disk health endpoint failed" }
        $met = Invoke-RestMethod -Uri "$base/api/devices/$devId/metrics?hours=24" -Headers $adminHdr
        if ($null -eq $met.uptime_percent) { Fail "Metrics endpoint failed" }
        $csvText = Invoke-RestMethod -Uri "$base/api/rmm/export?format=csv" -Headers $adminHdr
        if ($csvText -notmatch "Verify-Host") { Fail "Fleet CSV export missing enrolled host" }

        # 5. Offline Job Queue -> Reconnect Auto-Drain Execution
        Stop-Process -Id $agent.Id -Force
        Start-Sleep -Seconds 2
        $queuedJob = Invoke-RestMethod -Uri "$base/api/rmm/jobs/queue" -Method Post -Headers $adminHdr -ContentType "application/json" -Body (@{ device_id = $devId; action = "run_script"; name = "Offline Wake Script"; payload = @{ shell = "auto"; script = "echo kestrel_offline_queue_ok" } } | ConvertTo-Json)
        if ($queuedJob.status -ne "queued") { Fail "Expected offline job status='queued', got '$($queuedJob.status)'" }
        $agent = Start-Process -FilePath (Join-Path $liveDir "kestrel-agent.exe") -ArgumentList "--server", "ws://127.0.0.1:$port/ws/agent", "--token", "ksl_test_verify_token_123", "--name", "Verify-Host", "--no-tray", "--no-auto-update", "--identity", (Join-Path $liveDir "agent-id.json") -PassThru -NoNewWindow
        $drainedOk = $false
        for ($i = 0; $i -lt 30; $i++) {
            Start-Sleep -Milliseconds 500
            $runs = Invoke-RestMethod -Uri "$base/api/rmm/jobs" -Headers $adminHdr
            $mine = $runs | Where-Object { $_.id -eq $queuedJob.id } | Select-Object -First 1
            if ($mine -and $mine.status -eq "ok" -and $mine.output -match "kestrel_offline_queue_ok") {
                $drainedOk = $true
                break
            }
        }
        if (-not $drainedOk) { Fail "Offline queued job did not auto-execute cleanly after agent reconnect" }

        # 6. Tamper-Evident Audit Hash Chain + Scoped API Tokens + MCP Human-in-the-Loop Approval Execution
        $chain = Invoke-RestMethod -Uri "$base/api/audit/verify" -Headers $adminHdr
        if (-not $chain.valid -or $chain.chained_entries -lt 1) { Fail "Audit hash chain verification failed" }

        $tokResp = Invoke-RestMethod -Uri "$base/api/tokens" -Method Post -Headers $adminHdr -ContentType "application/json" -Body (@{ name = "Verify MCP Bot"; role = "technician"; allowed_groups = @("Lab"); scopes = @("read", "mcp"); expires_in_days = 7 } | ConvertTo-Json)
        if (-not $tokResp.token.StartsWith("ksl_tok_")) { Fail "Scoped API token missing ksl_tok_ prefix" }
        $botHdr = @{ Authorization = "Bearer $($tokResp.token)" }
        $botDevs = Invoke-RestMethod -Uri "$base/api/devices" -Headers $botHdr
        if ($botDevs.Count -lt 1) { Fail "Scoped API token could not list allowed Lab devices" }

        $apr = Invoke-RestMethod -Uri "$base/api/approvals" -Method Post -Headers $botHdr -ContentType "application/json" -Body (@{ action = "run_script"; device_id = $devId; payload_json = (@{ shell = "auto"; script = "echo kestrel_mcp_approval_ok"; timeout_secs = 30 } | ConvertTo-Json -Compress); reason = "Verify MCP human approval flow" } | ConvertTo-Json)
        if ($apr.status -ne "pending") { Fail "Expected approval status='pending', got '$($apr.status)'" }
        $decided = Invoke-RestMethod -Uri "$base/api/approvals/$($apr.id)/decide" -Method Post -Headers $adminHdr -ContentType "application/json" -Body (@{ approve = $true } | ConvertTo-Json)
        if ($decided.status -ne "executed" -or ($decided.result.payload.stdout -notmatch "kestrel_mcp_approval_ok")) {
            Fail "Approved MCP script did not execute cleanly on live agent"
        }
        Invoke-RestMethod -Uri "$base/api/tokens/$($tokResp.record.id)" -Method Delete -Headers $adminHdr | Out-Null
        $tokRevoked = $false
        try {
            Invoke-RestMethod -Uri "$base/api/devices" -Headers $botHdr | Out-Null
        } catch {
            if ($_.Exception.Response.StatusCode.value__ -eq 401) { $tokRevoked = $true }
        }
        if (-not $tokRevoked) { Fail "Revoked API token was still accepted" }

        # 7. Real Live E2EE Remote Session Handshake + E2EE Ping/Pong RTT + StreamStatus + Binary Input
        $env:KESTREL_VERIFY_BASE = $base
        $env:KESTREL_VERIFY_TOKEN = $setup.token
        $env:KESTREL_VERIFY_DEVICE_ID = $devId
        $env:KESTREL_VERIFY_DEVICE_PUB = $devs[0].public_key_b64
        $liveSessOut = node --experimental-strip-types apps\web\tests\live-session-e2e.ts 2>&1
        if ($LASTEXITCODE -ne 0) {
            Write-Host $liveSessOut -ForegroundColor Red
            Fail "Live E2EE remote session E2E probe failed (exit $LASTEXITCODE)"
        }
        Write-Host "PASS: $liveSessOut" -ForegroundColor Green

        Write-Host "PASS: Live RMM + Security E2E verified (RBAC, Branding, Alerts, Cron, Offline Queue, Audit Chain=$($chain.chained_entries), Scoped API Tokens, MCP Human Approval=$($apr.id), Software=$($sw.items.Count), Logs, Disk=$($dh.encryption_status), Export CSV)" -ForegroundColor Green
    } finally {
        if ($agent -and !$agent.HasExited) { Stop-Process -Id $agent.Id -Force }
        if ($srv -and !$srv.HasExited) { Stop-Process -Id $srv.Id -Force }
        Start-Sleep -Milliseconds 300
        Remove-Item -Recurse -Force $liveDir -ErrorAction SilentlyContinue
    }

    Step 9 "Secret & Real-IP Hygiene Scan (git diff)"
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

    Write-Host "`nALL 9/9 PRE-SHIP CHECKS PASSED!" -ForegroundColor Green
    exit 0
} finally {
    Pop-Location
}
