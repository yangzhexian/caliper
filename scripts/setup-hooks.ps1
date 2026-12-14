$ErrorActionPreference = 'Stop'

$repoRoot = Split-Path -Parent $PSScriptRoot
Push-Location $repoRoot
try {
    git config core.hooksPath .githooks
    if ($LASTEXITCODE -ne 0) { throw "Failed to configure core.hooksPath" }

    git config commit.template .gitmessage
    if ($LASTEXITCODE -ne 0) { throw "Failed to configure commit.template" }

    Write-Host "Configured git hooks (.githooks) and commit template (.gitmessage) for Caliper."
}
finally {
    Pop-Location
}
