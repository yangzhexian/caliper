<#
.SYNOPSIS
    Builds and packages Caliper release artifacts (portable ZIP, optional NSIS installer, SHA256SUMS.txt).

.DESCRIPTION
    Compatible with Windows PowerShell 5.1+ and PowerShell 7+.
    Assembles a clean release staging directory containing caliper-desktop.exe, caliper-cli.exe,
    bilingual quick-start README.txt, LICENSE-MIT, LICENSE-APACHE, THIRD-PARTY-NOTICES.md, and
    licenses/PawnIO-COPYING, then creates:
      - Caliper-<version>-windows-x86_64-portable.zip
      - Caliper-<version>-windows-x86_64-setup.exe (when makensis is available and -ZipOnly is not set)
      - SHA256SUMS.txt

.PARAMETER Version
    Release version string (defaults to [workspace.package] version in root Cargo.toml).

.PARAMETER OutDir
    Output directory for packaged artifacts (defaults to <repo_root>\dist).

.PARAMETER SkipBuild
    Reuse existing target\release\caliper-desktop.exe and target\release\caliper-cli.exe without running cargo build.

.PARAMETER ZipOnly
    Only build the portable ZIP and SHA256SUMS.txt; skip NSIS installer compilation.

.PARAMETER RequireInstaller
    Fail with a non-zero exit code if makensis cannot be found or installer compilation fails.
#>
[CmdletBinding()]
param(
    [string]$Version,
    [string]$OutDir,
    [switch]$SkipBuild,
    [switch]$ZipOnly,
    [switch]$RequireInstaller
)

$ErrorActionPreference = 'Stop'
$repoRoot = Split-Path -Parent $PSScriptRoot

function Get-WorkspaceVersion {
    param([string]$CargoTomlPath)
    $lines = Get-Content -LiteralPath $CargoTomlPath -Encoding UTF8
    $inWorkspacePackage = $false
    foreach ($line in $lines) {
        $trimmed = $line.Trim()
        if ($trimmed -match '^\[workspace\.package\]\s*$') {
            $inWorkspacePackage = $true
            continue
        }
        if ($inWorkspacePackage -and $trimmed -match '^\[') {
            break
        }
        if ($inWorkspacePackage -and $trimmed -match '^version\s*=\s*"([^"]+)"') {
            return $Matches[1]
        }
    }
    throw "Could not parse [workspace.package] version from $CargoTomlPath"
}

function ConvertTo-VersionQuad {
    param([string]$SemVer)
    $core = ($SemVer -split '-')[0]
    $parts = $core -split '\.'
    if ($parts.Count -lt 3) {
        throw "Invalid SemVer '$SemVer'; expected major.minor.patch (e.g. 0.1.0)."
    }
    $maj = [int]$parts[0]
    $min = [int]$parts[1]
    $pat = [int]$parts[2]
    $bld = 0
    if ($parts.Count -ge 4) {
        $bld = [int]$parts[3]
    }
    return "$maj.$min.$pat.$bld"
}

function Get-PeSubsystem {
    param([string]$ExePath)
    $fs = [System.IO.File]::OpenRead($ExePath)
    try {
        $br = New-Object System.IO.BinaryReader($fs)
        $fs.Seek(0x3C, [System.IO.SeekOrigin]::Begin) | Out-Null
        $peOffset = $br.ReadInt32()
        $fs.Seek($peOffset + 24 + 68, [System.IO.SeekOrigin]::Begin) | Out-Null
        return $br.ReadUInt16()
    }
    finally {
        $fs.Dispose()
    }
}

function Find-MakeNsis {
    $cmd = Get-Command makensis.exe -ErrorAction SilentlyContinue
    if ($cmd -and (Test-Path -LiteralPath $cmd.Source)) {
        return $cmd.Source
    }
    $candidates = @()
    if (${env:ProgramFiles(x86)}) {
        $candidates += (Join-Path ${env:ProgramFiles(x86)} 'NSIS\makensis.exe')
    }
    if ($env:ProgramFiles) {
        $candidates += (Join-Path $env:ProgramFiles 'NSIS\makensis.exe')
    }
    $candidates += 'C:\ProgramData\chocolatey\bin\makensis.exe'
    if ($env:SCOOP) {
        $candidates += (Join-Path $env:SCOOP 'shims\makensis.exe')
    }
    if ($env:USERPROFILE) {
        $candidates += (Join-Path $env:USERPROFILE 'scoop\shims\makensis.exe')
    }
    foreach ($p in $candidates) {
        if ($p -and (Test-Path -LiteralPath $p)) {
            return $p
        }
    }
    return $null
}

function Write-Utf8NoBom {
    param(
        [string]$Path,
        [string]$Content
    )
    $utf8NoBom = New-Object System.Text.UTF8Encoding($false)
    [System.IO.File]::WriteAllText($Path, $Content, $utf8NoBom)
}

function New-ReleaseReadmeText {
    param([string]$AppVersion)
    $lines = @(
        "========================================================================",
        "Caliper v$AppVersion - Windows Hardware Benchmark & Multi-Batch Comparison",
        "Caliper v$AppVersion - Windows 全硬件基准测试与多批次调优对比工具",
        "========================================================================",
        "",
        "[English Quick Start]",
        "1. Desktop App: Double-click caliper-desktop.exe (zero UAC prompt by default).",
        "2. Headless CLI: Open PowerShell or Terminal in this folder and run:",
        "     .\caliper-cli.exe scenarios",
        "     .\caliper-cli.exe run --scenario overclock_tuning --label ""baseline"" --quick",
        "     .\caliper-cli.exe stress --target cpu --intensity thermal --minutes 10",
        "     .\caliper-cli.exe compare --all",
        "     .\caliper-cli.exe export --all --format bundle --out .\reports",
        "3. Data Directory (Portable-First):",
        "   - Portable / writable folder: stores batches, presets, and config in .\data",
        "   - Read-only install folder (e.g. Program Files): automatically falls back to",
        "     %LOCALAPPDATA%\dev.caliper.bench",
        "   - Explicit override: set CALIPER_DATA_DIR or pass --data-dir <path>",
        "4. Optional Advanced CPU Sensors (PawnIO):",
        "   - Caliper runs zero-privilege by default (PDH/PCW, NVML, ADL/DXGI).",
        "   - For direct AMD Zen / Intel MSR package temperature and power sensors,",
        "     install the official Microsoft-signed PawnIO driver (https://pawnio.eu/)",
        "     and optionally elevate on demand from Caliper Settings.",
        "",
        "[中文快速上手]",
        "1. 桌面端应用：直接双击运行 caliper-desktop.exe（默认零 UAC 弹窗启动）。",
        "2. 无头命令行（CLI）：在此目录打开 PowerShell 或终端，运行例如：",
        "     .\caliper-cli.exe scenarios",
        "     .\caliper-cli.exe run --scenario overclock_tuning --label ""默认基线"" --quick",
        "     .\caliper-cli.exe stress --target cpu --intensity thermal --minutes 10",
        "     .\caliper-cli.exe compare --all",
        "     .\caliper-cli.exe export --all --format bundle --out .\reports",
        "3. 数据目录策略（便携优先）：",
        "   - 可写目录（便携解压或用户目录安装）：自动保存历史批次与配置至 .\data",
        "   - 只读目录（如 Program Files）：自动回落至 %LOCALAPPDATA%\dev.caliper.bench",
        "   - 自定义目录：设置环境变量 CALIPER_DATA_DIR 或传入 --data-dir <路径>",
        "4. 可选进阶 CPU 传感器（PawnIO）：",
        "   - 默认免管理员权限即可完整运行全部基准与基础遥测；",
        "   - 如需直读 AMD Zen / Intel MSR 封装温度与功耗，可按需安装官方微软签名",
        "     PawnIO 驱动（https://pawnio.eu/），并在设置页按需启用管理员提权。",
        "",
        "[Licenses / 许可声明]",
        "- Caliper: Dual-licensed under MIT OR Apache-2.0 (see LICENSE-MIT & LICENSE-APACHE).",
        "- Third-Party Notices: See THIRD-PARTY-NOTICES.md.",
        "- PawnIO.Modules (v0.2.12, LGPL-2.1-or-later): See licenses\PawnIO-COPYING.",
        ""
    )
    return ($lines -join "`r`n")
}

Push-Location $repoRoot
try {
    if ($ZipOnly -and $RequireInstaller) {
        throw "Cannot combine -ZipOnly and -RequireInstaller."
    }

    $makensis = $null
    $nsiPath = Join-Path $repoRoot 'installer\windows\caliper.nsi'
    if (-not $ZipOnly) {
        if (-not (Test-Path -LiteralPath $nsiPath)) {
            throw "NSIS installer script not found: $nsiPath"
        }
        $makensis = Find-MakeNsis
        if (-not $makensis -and $RequireInstaller) {
            throw "makensis.exe was not found and -RequireInstaller was specified. Install NSIS (e.g. 'winget install NSIS.NSIS' or 'choco install nsis -y') and retry."
        }
    }

    if ([string]::IsNullOrWhiteSpace($Version)) {
        $Version = Get-WorkspaceVersion -CargoTomlPath (Join-Path $repoRoot 'Cargo.toml')
    }
    $versionQuad = ConvertTo-VersionQuad -SemVer $Version

    if ([string]::IsNullOrWhiteSpace($OutDir)) {
        $OutDir = Join-Path $repoRoot 'dist'
    }
    elseif (-not [System.IO.Path]::IsPathRooted($OutDir)) {
        $OutDir = Join-Path $repoRoot $OutDir
    }

    Write-Host "==> Packaging Caliper v$Version (PE quad: $versionQuad)" -ForegroundColor Cyan

    if (-not $SkipBuild) {
        Write-Host "`n==> 1/4 Building release binaries (caliper-desktop, caliper-cli)" -ForegroundColor Cyan
        & cargo build --release -p caliper-desktop -p caliper-cli
        if ($LASTEXITCODE -ne 0) {
            throw "cargo build --release failed with exit code $LASTEXITCODE"
        }
    }
    else {
        Write-Host "`n==> 1/4 Skipping cargo build (-SkipBuild)" -ForegroundColor Yellow
    }

    $releaseDir = Join-Path $repoRoot 'target\release'
    $desktopExe = Join-Path $releaseDir 'caliper-desktop.exe'
    $cliExe = Join-Path $releaseDir 'caliper-cli.exe'
    foreach ($bin in @($desktopExe, $cliExe)) {
        if (-not (Test-Path -LiteralPath $bin)) {
            throw "Expected release binary not found: $bin"
        }
    }

    $desktopSubsys = Get-PeSubsystem -ExePath $desktopExe
    if ($desktopSubsys -ne 2) {
        throw "caliper-desktop.exe PE subsystem must be WINDOWS_GUI (2), got $desktopSubsys"
    }
    $cliSubsys = Get-PeSubsystem -ExePath $cliExe
    if ($cliSubsys -ne 3) {
        throw "caliper-cli.exe PE subsystem must be WINDOWS_CUI (3), got $cliSubsys"
    }
    Write-Host ("  OK: Verified PE subsystems (desktop={0} WINDOWS_GUI, cli={1} WINDOWS_CUI)." -f $desktopSubsys, $cliSubsys) -ForegroundColor Green

    $requiredFiles = @(
        @{ Src = (Join-Path $repoRoot 'LICENSE-MIT');                                   Dst = 'LICENSE-MIT' },
        @{ Src = (Join-Path $repoRoot 'LICENSE-APACHE');                                Dst = 'LICENSE-APACHE' },
        @{ Src = (Join-Path $repoRoot 'THIRD-PARTY-NOTICES.md');                        Dst = 'THIRD-PARTY-NOTICES.md' },
        @{ Src = (Join-Path $repoRoot 'crates\caliper-telemetry\vendor\pawnio\COPYING'); Dst = 'licenses\PawnIO-COPYING' }
    )
    foreach ($rf in $requiredFiles) {
        if (-not (Test-Path -LiteralPath $rf.Src)) {
            throw "Required compliance file missing: $($rf.Src)"
        }
    }

    Write-Host "`n==> 2/4 Assembling clean release staging directory" -ForegroundColor Cyan
    New-Item -ItemType Directory -Force -Path $OutDir | Out-Null
    $stagingRoot = Join-Path $OutDir 'staging'
    $stagingDir = Join-Path $stagingRoot ("Caliper-$Version-windows-x86_64")
    if (Test-Path -LiteralPath $stagingDir) {
        Remove-Item -Recurse -Force -LiteralPath $stagingDir
    }
    New-Item -ItemType Directory -Force -Path (Join-Path $stagingDir 'licenses') | Out-Null

    Copy-Item -LiteralPath $desktopExe -Destination (Join-Path $stagingDir 'caliper-desktop.exe')
    Copy-Item -LiteralPath $cliExe -Destination (Join-Path $stagingDir 'caliper-cli.exe')
    foreach ($rf in $requiredFiles) {
        Copy-Item -LiteralPath $rf.Src -Destination (Join-Path $stagingDir $rf.Dst)
    }
    $readmeText = New-ReleaseReadmeText -AppVersion $Version
    Write-Utf8NoBom -Path (Join-Path $stagingDir 'README.txt') -Content $readmeText
    Write-Host "  OK: Staged release files in $stagingDir" -ForegroundColor Green

    Write-Host "`n==> 3/4 Generating portable ZIP and optional NSIS installer" -ForegroundColor Cyan
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    $zipName = "Caliper-$Version-windows-x86_64-portable.zip"
    $zipPath = Join-Path $OutDir $zipName
    if (Test-Path -LiteralPath $zipPath) {
        Remove-Item -Force -LiteralPath $zipPath
    }
    [System.IO.Compression.ZipFile]::CreateFromDirectory(
        $stagingDir,
        $zipPath,
        [System.IO.Compression.CompressionLevel]::Optimal,
        $false
    )
    Write-Host ("  OK: Built portable archive: {0} ({1:N2} MiB)" -f $zipName, ((Get-Item -LiteralPath $zipPath).Length / 1MB)) -ForegroundColor Green

    $artifacts = New-Object System.Collections.ArrayList
    [void]$artifacts.Add($zipPath)

    $installerName = "Caliper-$Version-windows-x86_64-setup.exe"
    $installerPath = Join-Path $OutDir $installerName
    if (Test-Path -LiteralPath $installerPath) {
        Remove-Item -Force -LiteralPath $installerPath
    }

    if (-not $ZipOnly) {
        if ($makensis) {
            Write-Host "  -> Compiling NSIS installer using $makensis" -ForegroundColor DarkCyan
            & $makensis '/V3' '/INPUTCHARSET' 'UTF8' `
                "/DAPP_VERSION=$Version" `
                "/DAPP_VERSION_QUAD=$versionQuad" `
                "/DSTAGING_DIR=$stagingDir" `
                "/DREPO_ROOT=$repoRoot" `
                "/DOUT_FILE=$installerPath" `
                $nsiPath
            if ($LASTEXITCODE -ne 0) {
                throw "makensis failed with exit code $LASTEXITCODE"
            }
            if (-not (Test-Path -LiteralPath $installerPath)) {
                throw "makensis exited 0 but expected installer was not created: $installerPath"
            }
            Write-Host ("  OK: Built NSIS installer: {0} ({1:N2} MiB)" -f $installerName, ((Get-Item -LiteralPath $installerPath).Length / 1MB)) -ForegroundColor Green
            [void]$artifacts.Add($installerPath)
        }
        else {
            Write-Warning "makensis.exe not found in PATH or standard NSIS locations; skipped $installerName and generated portable ZIP only. Install NSIS ('winget install NSIS.NSIS') to build the Windows setup installer."
        }
    }
    else {
        Write-Host "  Skipping NSIS installer (-ZipOnly)." -ForegroundColor Yellow
    }

    Write-Host "`n==> 4/4 Writing SHA256SUMS.txt" -ForegroundColor Cyan
    $checksumLines = New-Object System.Collections.ArrayList
    foreach ($art in $artifacts) {
        $hash = (Get-FileHash -LiteralPath $art -Algorithm SHA256).Hash.ToLowerInvariant()
        $leaf = Split-Path -Leaf $art
        [void]$checksumLines.Add("$hash  $leaf")
    }
    $checksumPath = Join-Path $OutDir 'SHA256SUMS.txt'
    Write-Utf8NoBom -Path $checksumPath -Content (($checksumLines -join "`n") + "`n")

    # Clean up temporary staging directory
    Remove-Item -Recurse -Force -LiteralPath $stagingRoot -ErrorAction SilentlyContinue

    Write-Host "`nRelease artifacts ready in $OutDir :" -ForegroundColor Green
    foreach ($art in $artifacts) {
        $item = Get-Item -LiteralPath $art
        $hash = (Get-FileHash -LiteralPath $art -Algorithm SHA256).Hash.ToLowerInvariant()
        Write-Host ("  - {0,-44} {1,10:N0} bytes  SHA256: {2}" -f $item.Name, $item.Length, $hash)
    }
    Write-Host ("  - {0,-44} {1,10:N0} bytes" -f 'SHA256SUMS.txt', (Get-Item -LiteralPath $checksumPath).Length)
}
finally {
    if ($stagingRoot -and (Test-Path -LiteralPath $stagingRoot)) {
        Remove-Item -Recurse -Force -LiteralPath $stagingRoot -ErrorAction SilentlyContinue
    }
    Pop-Location
}
