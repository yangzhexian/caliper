<#
.SYNOPSIS
    Automated benchmark repeatability (CV < 2%) and desktop stability regression runner for Caliper.

.DESCRIPTION
    Compatible with Windows PowerShell 5.1+ and PowerShell 7+.
    Builds (unless -SkipBuild) release binaries, runs multiple isolated batches of core workloads
    with cooldown intervals, optionally probes caliper-desktop.exe (--smoke-compare, idle WorkingSet,
    idle CPU%, zero child processes, graceful WM_CLOSE exit), and delegates final pass/fail judgment
    and Markdown/JSON report generation to `caliper-cli verify-regression`.

.PARAMETER Profile
    Workload profile to run:
      - core  : 8 representative CPU + Memory workloads (default, 3 runs)
      - full  : core + representative GPU and Storage workloads (3 runs)
      - quick : core workloads with --quick flag (2 runs) for fast smoke validation

.PARAMETER Runs
    Number of sequential batches to execute (defaults to 3 for core/full, 2 for quick).

.PARAMETER Iterations
    Iterations per workload inside each batch (default: 3).

.PARAMETER CooldownSecs
    Seconds to pause between sequential batches for thermal/boost stabilization (default: 2).

.PARAMETER IncludeGpu
    Append representative GPU workloads to the active profile.

.PARAMETER IncludeStorage
    Append representative Storage Direct I/O workloads to the active profile.

.PARAMETER NoTelemetry
    Pass --no-telemetry to caliper-cli run.

.PARAMETER Baseline
    Optional path to a previous Schema v1 regression report JSON for regression delta checking.

.PARAMETER ReportDir
    Output directory for JSON and Markdown regression reports (default: target/regression-reports).

.PARAMETER SkipBuild
    Reuse existing target\release\caliper-cli.exe (and caliper-desktop.exe) without running cargo build.

.PARAMETER SkipDesktopProbe
    Skip launching caliper-desktop.exe stability and resource-budget probes.

.PARAMETER KeepDataDir
    Keep the temporary benchmark batch data directory instead of deleting it on exit.
#>
[CmdletBinding()]
param(
    [ValidateSet('core', 'full', 'quick')]
    [string]$Profile = 'core',
    [int]$Runs = 0,
    [int]$Iterations = 3,
    [int]$CooldownSecs = 2,
    [switch]$IncludeGpu,
    [switch]$IncludeStorage,
    [switch]$NoTelemetry,
    [string]$Baseline,
    [string]$ReportDir,
    [switch]$SkipBuild,
    [switch]$SkipDesktopProbe,
    [switch]$KeepDataDir
)

$ErrorActionPreference = 'Stop'
$repoRoot = Split-Path -Parent $PSScriptRoot

function Write-Utf8NoBom {
    param(
        [string]$Path,
        [string]$Content
    )
    $parent = Split-Path -Parent $Path
    if ($parent -and -not (Test-Path -LiteralPath $parent)) {
        New-Item -ItemType Directory -Force -Path $parent | Out-Null
    }
    $utf8NoBom = New-Object System.Text.UTF8Encoding($false)
    [System.IO.File]::WriteAllText($Path, $Content, $utf8NoBom)
}

function Add-UniqueWorkloads {
    param(
        [System.Collections.ArrayList]$List,
        [string[]]$Items
    )
    foreach ($item in $Items) {
        if (-not $List.Contains($item)) {
            [void]$List.Add($item)
        }
    }
}

function Get-ChildProcessCount {
    param([int]$ParentPid)
    try {
        $children = @(Get-CimInstance -ClassName Win32_Process -Filter ("ParentProcessId = {0}" -f $ParentPid) -ErrorAction Stop)
        return $children.Count
    }
    catch {
        return 0
    }
}

function Invoke-DesktopStabilityProbe {
    param(
        [string]$DesktopExe,
        [string]$ProbeDataDir
    )

    Write-Host "`n==> Running desktop stability probe (isolated data-dir, --no-auto-elevate)" -ForegroundColor Cyan

    # 1. Headless-style UI walkthrough (--smoke-compare)
    Write-Host "  -> Step 1/2: caliper-desktop.exe --smoke-compare --no-auto-elevate" -ForegroundColor DarkCyan
    $smokeArgs = @('--smoke-compare', '--no-auto-elevate', '--data-dir', $ProbeDataDir)
    $smokeProc = Start-Process -FilePath $DesktopExe -ArgumentList $smokeArgs -PassThru
    $null = $smokeProc.Handle
    $smokeFinished = $smokeProc.WaitForExit(120000)
    if (-not $smokeFinished) {
        Write-Warning "caliper-desktop --smoke-compare timed out after 120s; terminating."
        try { $smokeProc.Kill() } catch {}
        $smokeExit = -1
    }
    else {
        $smokeProc.Refresh()
        $smokeExit = [int]$smokeProc.ExitCode
    }
    Write-Host ("     --smoke-compare exit code: {0}" -f $smokeExit) -ForegroundColor Gray

    # 2. Normal launch -> settle -> 4s idle sampling -> graceful CloseMainWindow
    Write-Host "  -> Step 2/2: caliper-desktop.exe idle resource & graceful close probe (4s sample)" -ForegroundColor DarkCyan
    $idleArgs = @('--no-auto-elevate', '--data-dir', $ProbeDataDir)
    $idleProc = Start-Process -FilePath $DesktopExe -ArgumentList $idleArgs -PassThru
    $null = $idleProc.Handle

    $windowTitle = ''
    $maxWorkingSetBytes = 0L
    $maxChildCount = 0
    $idleCpuPct = 100.0
    $gracefulExit = -1

    try {
        # Wait up to 15 seconds for main window creation
        $waitSw = [System.Diagnostics.Stopwatch]::StartNew()
        while ($waitSw.Elapsed.TotalSeconds -lt 15.0) {
            if ($idleProc.HasExited) {
                throw ("caliper-desktop exited prematurely during startup (exit code {0})." -f $idleProc.ExitCode)
            }
            $idleProc.Refresh()
            if ($idleProc.MainWindowHandle -ne [IntPtr]::Zero) {
                $windowTitle = $idleProc.MainWindowTitle
                break
            }
            Start-Sleep -Milliseconds 200
        }

        # Allow initial render, font loading, and hardware fingerprint collection to settle
        Start-Sleep -Seconds 3

        $idleProc.Refresh()
        if ($idleProc.HasExited) {
            throw ("caliper-desktop exited prematurely during settle window (exit code {0})." -f $idleProc.ExitCode)
        }
        if ([string]::IsNullOrWhiteSpace($windowTitle)) {
            $windowTitle = $idleProc.MainWindowTitle
        }

        $cpuStart = $idleProc.TotalProcessorTime.TotalSeconds
        $sampleSw = [System.Diagnostics.Stopwatch]::StartNew()
        $maxWorkingSetBytes = [int64]$idleProc.WorkingSet64
        $maxChildCount = Get-ChildProcessCount -ParentPid $idleProc.Id

        for ($sec = 1; $sec -le 4; $sec++) {
            Start-Sleep -Seconds 1
            if ($idleProc.HasExited) {
                throw ("caliper-desktop exited prematurely during idle sampling (exit code {0})." -f $idleProc.ExitCode)
            }
            $idleProc.Refresh()
            $ws = [int64]$idleProc.WorkingSet64
            if ($ws -gt $maxWorkingSetBytes) {
                $maxWorkingSetBytes = $ws
            }
            $children = Get-ChildProcessCount -ParentPid $idleProc.Id
            if ($children -gt $maxChildCount) {
                $maxChildCount = $children
            }
            if ([string]::IsNullOrWhiteSpace($windowTitle) -and -not [string]::IsNullOrWhiteSpace($idleProc.MainWindowTitle)) {
                $windowTitle = $idleProc.MainWindowTitle
            }
        }

        $idleProc.Refresh()
        $cpuEnd = $idleProc.TotalProcessorTime.TotalSeconds
        $wallSecs = [Math]::Max($sampleSw.Elapsed.TotalSeconds, 0.001)
        $logicalProcs = [Math]::Max([Environment]::ProcessorCount, 1)
        $cpuDelta = [Math]::Max(0.0, $cpuEnd - $cpuStart)
        $idleCpuPct = ($cpuDelta / ($wallSecs * $logicalProcs)) * 100.0

        # Request graceful close via WM_CLOSE
        $null = $idleProc.CloseMainWindow()
        $closedCleanly = $idleProc.WaitForExit(10000)
        if ($closedCleanly) {
            $idleProc.Refresh()
            $gracefulExit = [int]$idleProc.ExitCode
        }
        else {
            Write-Warning "caliper-desktop did not exit within 10s of CloseMainWindow; terminating."
            try { $idleProc.Kill() } catch {}
            $gracefulExit = -1
        }
    }
    finally {
        if (-not $idleProc.HasExited) {
            try { $idleProc.Kill() } catch {}
        }
    }

    $workingSetMib = [Math]::Round($maxWorkingSetBytes / 1MB, 2)
    $idleCpuRounded = [Math]::Round($idleCpuPct, 3)

    Write-Host ("     Idle WorkingSet={0:N2} MiB | Idle CPU={1:N2}% | ChildProcs={2} | GracefulExit={3} | Title='{4}'" -f `
        $workingSetMib, $idleCpuRounded, $maxChildCount, $gracefulExit, $windowTitle) -ForegroundColor Gray

    return [ordered]@{
        smoke_compare_exit_code = $smokeExit
        idle_working_set_mib    = $workingSetMib
        idle_cpu_pct            = $idleCpuRounded
        child_process_count     = $maxChildCount
        graceful_exit_code      = $gracefulExit
        window_title            = [string]$windowTitle
    }
}

Push-Location $repoRoot
$tmpDataDir = $null
$probeDataDir = $null
$probeJsonPath = $null

try {
    if ($Runs -eq 0) {
        if ($Profile -eq 'quick') {
            $Runs = 2
        }
        else {
            $Runs = 3
        }
    }
    if ($Runs -lt 1) {
        throw "Parameter -Runs must be >= 1 (got $Runs)."
    }
    if ($Iterations -lt 1) {
        throw "Parameter -Iterations must be >= 1 (got $Iterations)."
    }
    if ($CooldownSecs -lt 0) {
        throw "Parameter -CooldownSecs must be >= 0 (got $CooldownSecs)."
    }

    if ([string]::IsNullOrWhiteSpace($ReportDir)) {
        $ReportDir = Join-Path $repoRoot 'target\regression-reports'
    }
    elseif (-not [System.IO.Path]::IsPathRooted($ReportDir)) {
        $ReportDir = Join-Path $repoRoot $ReportDir
    }
    New-Item -ItemType Directory -Force -Path $ReportDir | Out-Null

    if (-not [string]::IsNullOrWhiteSpace($Baseline)) {
        if (-not (Test-Path -LiteralPath $Baseline)) {
            throw "Baseline report file not found: $Baseline"
        }
    }

    # Assemble workload list
    $workloads = New-Object System.Collections.ArrayList
    Add-UniqueWorkloads -List $workloads -Items @(
        'cpu.fp64_gemm_mt.v2',
        'cpu.fft_fp64_mt.v1',
        'cpu.scalar_boost.v1',
        'cpu.thread_scaling.v1',
        'cpu.compression_mix.v1',
        'mem.stream_triad.v1',
        'mem.cache_latency_ladder.v1',
        'llm.decode_q4_cpu.v1'
    )

    if ($Profile -eq 'full' -or $IncludeGpu) {
        Add-UniqueWorkloads -List $workloads -Items @(
            'gpu.fp32_compute.v1',
            'gpu.vram_bandwidth.v1',
            'gpu.frame_pacing_sim.v1',
            'llm.decode_q4_gpu.v1'
        )
    }

    if ($Profile -eq 'full' -or $IncludeStorage) {
        Add-UniqueWorkloads -List $workloads -Items @(
            'storage.seq1m_q8t1.v1',
            'storage.rnd4k_q1t1.v1',
            'storage.rnd4k_q32t16.v1',
            'storage.mixed_70r30w_4k.v1'
        )
    }

    $workloadCsv = ($workloads.ToArray() -join ',')
    Write-Host ("==> Caliper Regression Suite (profile={0}, runs={1}, iterations={2}, cooldown={3}s, workloads={4})" -f `
        $Profile, $Runs, $Iterations, $CooldownSecs, $workloads.Count) -ForegroundColor Cyan

    if (-not $SkipBuild) {
        Write-Host "`n==> Building release binaries" -ForegroundColor Cyan
        $buildArgs = @('build', '--release', '-p', 'caliper-cli')
        if (-not $SkipDesktopProbe) {
            $buildArgs += @('-p', 'caliper-desktop')
        }
        & cargo @buildArgs
        if ($LASTEXITCODE -ne 0) {
            throw "cargo build --release failed with exit code $LASTEXITCODE"
        }
    }
    else {
        Write-Host "`n==> Skipping cargo build (-SkipBuild)" -ForegroundColor Yellow
    }

    $releaseDir = Join-Path $repoRoot 'target\release'
    $cliExe = Join-Path $releaseDir 'caliper-cli.exe'
    $desktopExe = Join-Path $releaseDir 'caliper-desktop.exe'
    if (-not (Test-Path -LiteralPath $cliExe)) {
        throw "Release CLI binary not found: $cliExe"
    }
    if (-not $SkipDesktopProbe -and -not (Test-Path -LiteralPath $desktopExe)) {
        throw "Release desktop binary not found: $desktopExe"
    }

    $guid = [System.Guid]::NewGuid().ToString('N').Substring(0, 12)
    $tmpDataDir = Join-Path $env:TEMP ("caliper-regression-data-" + $guid)
    New-Item -ItemType Directory -Force -Path $tmpDataDir | Out-Null

    Write-Host ("`n==> Executing {0} isolated benchmark batch(es) in {1}" -f $Runs, $tmpDataDir) -ForegroundColor Cyan
    for ($runIdx = 1; $runIdx -le $Runs; $runIdx++) {
        $label = "regression-$Profile-run-$runIdx"
        Write-Host ("  -> Batch {0}/{1}: {2}" -f $runIdx, $Runs, $label) -ForegroundColor DarkCyan
        $runArgs = @(
            'run',
            '--workload', $workloadCsv,
            '--label', $label,
            '--iterations', $Iterations.ToString(),
            '--data-dir', $tmpDataDir
        )
        if ($Profile -eq 'quick') {
            $runArgs += '--quick'
        }
        if ($NoTelemetry) {
            $runArgs += '--no-telemetry'
        }
        & $cliExe @runArgs
        if ($LASTEXITCODE -ne 0) {
            throw "caliper-cli run failed on batch $runIdx/$Runs (exit code $LASTEXITCODE)"
        }
        if ($runIdx -lt $Runs -and $CooldownSecs -gt 0) {
            Write-Host ("     Cooldown {0}s..." -f $CooldownSecs) -ForegroundColor DarkGray
            Start-Sleep -Seconds $CooldownSecs
        }
    }

    $stamp = (Get-Date).ToUniversalTime().ToString('yyyyMMdd-HHmmss')
    if (-not $SkipDesktopProbe) {
        $probeDataDir = Join-Path $env:TEMP ("caliper-desktop-probe-" + $guid)
        New-Item -ItemType Directory -Force -Path $probeDataDir | Out-Null
        $probeSummary = Invoke-DesktopStabilityProbe -DesktopExe $desktopExe -ProbeDataDir $probeDataDir
        $probeJsonPath = Join-Path $ReportDir ("desktop-probe-$Profile-$stamp.json")
        Write-Utf8NoBom -Path $probeJsonPath -Content (($probeSummary | ConvertTo-Json -Depth 4) + "`n")
    }

    $jsonOut = Join-Path $ReportDir ("regression-$Profile-$stamp.json")
    $mdOut = Join-Path $ReportDir ("regression-$Profile-$stamp.md")

    Write-Host "`n==> Evaluating regression gate via caliper-cli verify-regression" -ForegroundColor Cyan
    $verifyArgs = @(
        'verify-regression',
        '--data-dir', $tmpDataDir,
        '--min-batches', $Runs.ToString(),
        '--json-out', $jsonOut,
        '--md-out', $mdOut
    )
    if (-not [string]::IsNullOrWhiteSpace($Baseline)) {
        $verifyArgs += @('--baseline', $Baseline)
    }
    if ($probeJsonPath) {
        $verifyArgs += @('--desktop-probe', $probeJsonPath)
    }

    & $cliExe @verifyArgs
    $verifyExit = $LASTEXITCODE

    if (Test-Path -LiteralPath $jsonOut) {
        Copy-Item -LiteralPath $jsonOut -Destination (Join-Path $ReportDir ("latest-$Profile.json")) -Force
    }
    if (Test-Path -LiteralPath $mdOut) {
        Copy-Item -LiteralPath $mdOut -Destination (Join-Path $ReportDir ("latest-$Profile.md")) -Force
    }

    if ($KeepDataDir) {
        Write-Host ("Preserved temporary batch data dir (-KeepDataDir): {0}" -f $tmpDataDir) -ForegroundColor Yellow
    }

    if ($verifyExit -ne 0) {
        Write-Host ("`nREGRESSION GATE FAILED (exit code {0}). See report: {1}" -f $verifyExit, $mdOut) -ForegroundColor Red
        exit $verifyExit
    }

    Write-Host ("`nREGRESSION GATE PASSED. Reports written to {0}" -f $ReportDir) -ForegroundColor Green
    exit 0
}
finally {
    if ($probeDataDir -and (Test-Path -LiteralPath $probeDataDir)) {
        Remove-Item -Recurse -Force -LiteralPath $probeDataDir -ErrorAction SilentlyContinue
    }
    if (-not $KeepDataDir -and $tmpDataDir -and (Test-Path -LiteralPath $tmpDataDir)) {
        Remove-Item -Recurse -Force -LiteralPath $tmpDataDir -ErrorAction SilentlyContinue
    }
    Pop-Location
}
