param(
    [switch]$CoreOnly,
    [switch]$Smoke
)

$ErrorActionPreference = 'Stop'
$repoRoot = Split-Path -Parent $PSScriptRoot
Push-Location $repoRoot

function Invoke-Step {
    param([string]$Title, [scriptblock]$Action)
    Write-Host "`n==> $Title" -ForegroundColor Cyan
    & $Action
    if ($LASTEXITCODE -ne 0) {
        throw "Verification failed at step: $Title (exit code $LASTEXITCODE)"
    }
}

try {
    Invoke-Step "1/3 Checking Rust formatting (cargo fmt)" {
        cargo fmt --all -- --check
    }

    if ($CoreOnly) {
        $pkgs = @('-p', 'caliper-core', '-p', 'caliper-workloads', '-p', 'caliper-telemetry', '-p', 'caliper-view-logic', '-p', 'caliper-cli')
        Invoke-Step "2/3 Running Clippy on core crates (-D warnings)" {
            cargo clippy @pkgs --all-targets -- -D warnings
        }
        Invoke-Step "3/3 Running tests on core crates" {
            cargo test @pkgs
        }
    }
    else {
        Invoke-Step "2/3 Running Clippy across workspace (-D warnings)" {
            cargo clippy --workspace --all-targets -- -D warnings
        }
        Invoke-Step "3/3 Running tests across workspace" {
            cargo test --workspace
        }
    }

    if ($Smoke) {
        $tmpDir = Join-Path $env:TEMP "caliper-smoke-$(Get-Random)"
        Invoke-Step "Smoke: Running CLI overclock_tuning quick pass" {
            cargo run -p caliper-cli -- run --scenario overclock_tuning --label "smoke-check" --quick --data-dir $tmpDir
        }
        Remove-Item -Recurse -Force $tmpDir -ErrorAction SilentlyContinue
    }

    Write-Host "`nALL VERIFICATION GATES PASSED." -ForegroundColor Green
}
finally {
    Pop-Location
}
