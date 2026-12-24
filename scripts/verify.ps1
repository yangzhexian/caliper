<#
.SYNOPSIS
    Local quality verification gate for Caliper (Windows PowerShell 5.1+ compatible).

.DESCRIPTION
    Preserves existing default, -CoreOnly, and -Smoke behavior while providing optional
    CI-parity switches (-CiParity, -CheckNoDefaultFeatures, -AuditSubprocess, -BuildDesktop,
    -CommitRange) so a single local command matches .github/workflows/ci.yml.
#>
[CmdletBinding()]
param(
    [switch]$CoreOnly,
    [switch]$Smoke,
    [switch]$CiParity,
    [switch]$CheckNoDefaultFeatures,
    [switch]$AuditSubprocess,
    [switch]$BuildDesktop,
    [string]$CommitRange
)

$ErrorActionPreference = 'Stop'
$repoRoot = Split-Path -Parent $PSScriptRoot
Push-Location $repoRoot

function Invoke-Step {
    param(
        [string]$Title,
        [scriptblock]$Action
    )
    Write-Host "`n==> $Title" -ForegroundColor Cyan
    & $Action
    if ($LASTEXITCODE -ne 0) {
        throw "Verification failed at step: $Title (exit code $LASTEXITCODE)"
    }
}

function Invoke-CliSmoke {
    $tmpDir = Join-Path $env:TEMP ("caliper-smoke-" + [System.Guid]::NewGuid().ToString('N'))
    New-Item -ItemType Directory -Force -Path $tmpDir | Out-Null

    $commands = @(
        @{ Label = 'scenarios';                  Args = @('scenarios') },
        @{ Label = 'baselines';                  Args = @('baselines') },
        @{ Label = 'run overclock_tuning quick'; Args = @('run', '--scenario', 'overclock_tuning', '--label', 'smoke-check', '--quick', '--data-dir', $tmpDir) },
        @{ Label = 'list';                       Args = @('list', '--data-dir', $tmpDir) },
        @{ Label = 'compare --all';              Args = @('compare', '--all', '--data-dir', $tmpDir) },
        @{ Label = 'export --format markdown';   Args = @('export', '--all', '--format', 'markdown', '--out', (Join-Path $tmpDir 'smoke-report.md'), '--data-dir', $tmpDir) }
    )

    try {
        foreach ($cmd in $commands) {
            Write-Host ("  -> caliper-cli {0}" -f $cmd.Label) -ForegroundColor DarkCyan
            & cargo run -p caliper-cli -- @($cmd.Args)
            if ($LASTEXITCODE -ne 0) {
                throw "CLI smoke subcommand '$($cmd.Label)' failed (exit code $LASTEXITCODE)"
            }
        }

        $reportPath = Join-Path $tmpDir 'smoke-report.md'
        if (-not (Test-Path -LiteralPath $reportPath) -or ((Get-Item -LiteralPath $reportPath).Length -le 0)) {
            throw "Expected non-empty Markdown report at $reportPath"
        }
        Write-Host ("  OK: Verified exported Markdown report ({0} bytes)." -f (Get-Item -LiteralPath $reportPath).Length) -ForegroundColor Green
    }
    finally {
        Remove-Item -Recurse -Force -LiteralPath $tmpDir -ErrorAction SilentlyContinue
    }
}

try {
    if ($CiParity -and $CoreOnly) {
        throw "Cannot combine -CiParity with -CoreOnly; -CiParity verifies the full workspace including caliper-desktop."
    }

    $runNoDefaultFeatures = $CheckNoDefaultFeatures -or $CiParity
    $runAuditSubprocess = $AuditSubprocess -or $CiParity
    $runSmoke = $Smoke -or $CiParity
    $runBuildDesktop = $BuildDesktop -or $CiParity
    $effectiveCommitRange = $CommitRange
    if ($CiParity -and [string]::IsNullOrWhiteSpace($effectiveCommitRange)) {
        $effectiveCommitRange = 'HEAD'
    }

    $checkCommitScript = Join-Path $PSScriptRoot 'check-commit-msg.ps1'
    $auditScript = Join-Path $PSScriptRoot 'audit-subprocess.ps1'
    $steps = New-Object System.Collections.ArrayList

    if (-not [string]::IsNullOrWhiteSpace($effectiveCommitRange)) {
        $rangeValue = $effectiveCommitRange
        [void]$steps.Add([pscustomobject]@{
            Title  = "Checking Conventional Commits ($rangeValue)"
            Action = {
                & powershell -NoProfile -ExecutionPolicy Bypass -File $checkCommitScript -CommitRange $rangeValue
            }.GetNewClosure()
        })
    }

    [void]$steps.Add([pscustomobject]@{
        Title  = 'Checking Rust formatting (cargo fmt)'
        Action = {
            & cargo fmt --all -- --check
        }
    })

    if ($runNoDefaultFeatures) {
        [void]$steps.Add([pscustomobject]@{
            Title  = 'Checking caliper-view-logic (--no-default-features)'
            Action = {
                & cargo check -p caliper-view-logic --no-default-features
            }
        })
    }

    if ($CoreOnly) {
        $pkgs = @('-p', 'caliper-core', '-p', 'caliper-workloads', '-p', 'caliper-telemetry', '-p', 'caliper-view-logic', '-p', 'caliper-cli')
        [void]$steps.Add([pscustomobject]@{
            Title  = 'Running Clippy on core crates (-D warnings)'
            Action = {
                & cargo clippy @pkgs --all-targets -- -D warnings
            }.GetNewClosure()
        })
        [void]$steps.Add([pscustomobject]@{
            Title  = 'Running tests on core crates'
            Action = {
                & cargo test @pkgs
            }.GetNewClosure()
        })
    }
    else {
        [void]$steps.Add([pscustomobject]@{
            Title  = 'Running Clippy across workspace (-D warnings)'
            Action = {
                & cargo clippy --workspace --all-targets -- -D warnings
            }
        })
        [void]$steps.Add([pscustomobject]@{
            Title  = 'Running tests across workspace'
            Action = {
                & cargo test --workspace
            }
        })
    }

    if ($runAuditSubprocess) {
        [void]$steps.Add([pscustomobject]@{
            Title  = 'Auditing production source for hidden shell subprocesses'
            Action = {
                & powershell -NoProfile -ExecutionPolicy Bypass -File $auditScript
            }.GetNewClosure()
        })
    }

    if ($runSmoke) {
        [void]$steps.Add([pscustomobject]@{
            Title  = 'Running headless caliper-cli end-to-end smoke test'
            Action = {
                Invoke-CliSmoke
            }
        })
    }

    if ($runBuildDesktop) {
        [void]$steps.Add([pscustomobject]@{
            Title  = 'Building caliper-desktop (--profile quick)'
            Action = {
                & cargo build --profile quick -p caliper-desktop
            }
        })
    }

    $total = $steps.Count
    for ($i = 0; $i -lt $total; $i++) {
        $s = $steps[$i]
        Invoke-Step ("{0}/{1} {2}" -f ($i + 1), $total, $s.Title) $s.Action
    }

    Write-Host "`nALL VERIFICATION GATES PASSED ($total/$total)." -ForegroundColor Green
}
finally {
    Pop-Location
}
