<#
.SYNOPSIS
    Static anti-regression audit for hidden shell/system subprocesses in Rust production code.

.DESCRIPTION
    Guards the WP-406 zero-false-positive milestone by scanning non-test Rust production sources
    under crates/ and apps/ to ensure forbidden shell/CLI tools (powershell, pwsh, cmd.exe,
    Command::new("cmd"), wmic, systeminfo) are never reintroduced.
    Also enforces zero Command::new / std::process::Command in caliper-telemetry production code.
    Compatible with Windows PowerShell 5.1 and PowerShell 7+.
#>
[CmdletBinding()]
param(
    [string]$RepoRoot,
    [switch]$SelfTest
)

$ErrorActionPreference = 'Stop'

if (-not $RepoRoot) {
    $RepoRoot = Split-Path -Parent $PSScriptRoot
}

$script:GlobalRules = @(
    @{ Name = 'powershell'; Pattern = '(?i)\bpowershell(\.exe)?\b' },
    @{ Name = 'pwsh';       Pattern = '(?i)\bpwsh(\.exe)?\b' },
    @{ Name = 'cmd.exe';    Pattern = '(?i)\bcmd\.exe\b' },
    @{ Name = 'cmd-spawn';  Pattern = '(?i)Command::new\(\s*"(cmd|powershell|pwsh|wmic|systeminfo)(\.exe)?"' },
    @{ Name = 'wmic';       Pattern = '(?i)\bwmic(\.exe)?\b' },
    @{ Name = 'systeminfo'; Pattern = '(?i)\bsysteminfo(\.exe)?\b' }
)

$script:TelemetryRules = @(
    @{ Name = 'telemetry-command-new'; Pattern = '\bCommand::new\b' },
    @{ Name = 'telemetry-std-command'; Pattern = '\bstd::process::Command\b' }
)

function Remove-LineCommentAndStringsForBraces {
    param([string]$Line)
    $noStrings = [regex]::Replace($Line, '"([^"\\]|\\.)*"', '""')
    $noChars = [regex]::Replace($noStrings, "'([^'\\]|\\.)'", "''")
    return [regex]::Replace($noChars, '//.*$', '')
}

function Strip-LineComment {
    param([string]$Line)
    if ($Line -match '^\s*//') {
        return ''
    }
    return [regex]::Replace($Line, '(?<!:)//.*$', '')
}

function Find-SubprocessViolationsInText {
    param(
        [Parameter(Mandatory = $true)]
        [string]$Content,
        [Parameter(Mandatory = $true)]
        [string]$DisplayPath,
        [switch]$IsTelemetryCrate
    )

    $violations = @()
    $lines = $Content -split "`r?`n"

    $pendingTestItem = $false
    $inTestBlock = $false
    $braceDepth = 0

    for ($idx = 0; $idx -lt $lines.Count; $idx++) {
        $lineNo = $idx + 1
        $rawLine = $lines[$idx]
        $codeLine = Strip-LineComment -Line $rawLine

        if (-not $inTestBlock -and -not $pendingTestItem) {
            if ($codeLine -match '^\s*#\[cfg\(test\)\]') {
                $pendingTestItem = $true
                $braceScan = Remove-LineCommentAndStringsForBraces -Line $rawLine
                $opens = ([regex]::Matches($braceScan, '\{')).Count
                $closes = ([regex]::Matches($braceScan, '\}')).Count
                if ($opens -gt 0) {
                    $braceDepth = $opens - $closes
                    $pendingTestItem = $false
                    if ($braceDepth -gt 0) {
                        $inTestBlock = $true
                    }
                }
                elseif ($braceScan.TrimEnd().EndsWith(';')) {
                    $pendingTestItem = $false
                }
                continue
            }
        }
        elseif ($pendingTestItem) {
            $braceScan = Remove-LineCommentAndStringsForBraces -Line $rawLine
            $opens = ([regex]::Matches($braceScan, '\{')).Count
            $closes = ([regex]::Matches($braceScan, '\}')).Count
            if ($opens -gt 0) {
                $braceDepth = $opens - $closes
                $pendingTestItem = $false
                if ($braceDepth -gt 0) {
                    $inTestBlock = $true
                }
            }
            elseif ($braceScan.TrimEnd().EndsWith(';')) {
                $pendingTestItem = $false
            }
            continue
        }
        elseif ($inTestBlock) {
            $braceScan = Remove-LineCommentAndStringsForBraces -Line $rawLine
            $opens = ([regex]::Matches($braceScan, '\{')).Count
            $closes = ([regex]::Matches($braceScan, '\}')).Count
            $braceDepth += ($opens - $closes)
            if ($braceDepth -le 0) {
                $inTestBlock = $false
                $braceDepth = 0
            }
            continue
        }

        if ($codeLine.Trim().Length -eq 0) {
            continue
        }

        $rulesToApply = @($script:GlobalRules)
        if ($IsTelemetryCrate) {
            $rulesToApply += $script:TelemetryRules
        }

        foreach ($rule in $rulesToApply) {
            if ($codeLine -match $rule.Pattern) {
                $violations += [pscustomobject]@{
                    Path    = $DisplayPath
                    Line    = $lineNo
                    Rule    = $rule.Name
                    Snippet = $rawLine.Trim()
                }
            }
        }
    }

    return $violations
}

function Invoke-SelfTest {
    $cleanSample = @'
use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};

// Never invokes powershell.exe or cmd.exe in production code.
pub fn open_folder(dir: &str) {
    let _ = std::process::Command::new("explorer.exe").arg(dir).spawn();
    let cmd = 42;
    let _ = cmd;
}

#[cfg(test)]
mod tests {
    #[test]
    fn forbidden_tokens_in_tests_are_ignored() {
        let brace = "{";
        let _ = (brace, "powershell", "pwsh", "cmd.exe", "wmic", "systeminfo");
    }
}
'@

    $badSamples = @(
        @{ Name = 'powershell in prod';  Code = 'let _ = Command::new("powershell").arg("-NoProfile");'; Telemetry = $false },
        @{ Name = 'pwsh in prod';        Code = 'let _ = Command::new("pwsh.exe");';                     Telemetry = $false },
        @{ Name = 'cmd.exe in prod';     Code = 'let _ = Command::new("cmd.exe").args(["/C", "ver"]);';  Telemetry = $false },
        @{ Name = 'cmd spawn in prod';   Code = 'let _ = Command::new("cmd").args(["/C", "ver"]);';      Telemetry = $false },
        @{ Name = 'wmic in prod';        Code = 'let _ = Command::new("wmic").arg("cpu");';              Telemetry = $false },
        @{ Name = 'systeminfo in prod';  Code = 'let _ = Command::new("systeminfo");';                   Telemetry = $false },
        @{ Name = 'command in telemetry';Code = 'let _ = std::process::Command::new("explorer.exe");';   Telemetry = $true  },
        @{ Name = 'prod after cfg(test)';Code = "#[cfg(test)]`nmod tests { fn ok() {} }`npub fn bad() { let _ = `"powershell`"; }"; Telemetry = $false }
    )

    $failed = 0
    $cleanViolations = @(Find-SubprocessViolationsInText -Content $cleanSample -DisplayPath 'sample_clean.rs')
    if ($cleanViolations.Count -ne 0) {
        $failed++
        Write-Host "SELFTEST FAIL [clean production sample]: unexpected violations found" -ForegroundColor Red
    }
    else {
        Write-Host "SELFTEST PASS [clean production sample]" -ForegroundColor Green
    }

    foreach ($sample in $badSamples) {
        $found = @(Find-SubprocessViolationsInText -Content $sample.Code -DisplayPath 'sample_bad.rs' -IsTelemetryCrate:$sample.Telemetry)
        if ($found.Count -eq 0) {
            $failed++
            Write-Host ("SELFTEST FAIL [{0}]: expected violation, got none" -f $sample.Name) -ForegroundColor Red
        }
        else {
            Write-Host ("SELFTEST PASS [{0}] -> caught [{1}]" -f $sample.Name, $found[0].Rule) -ForegroundColor Green
        }
    }

    if ($failed -gt 0) {
        Write-Error "audit-subprocess.ps1 self-test failed with $failed error(s)."
        return 1
    }

    Write-Host "`nAll subprocess audit self-tests passed." -ForegroundColor Green
    return 0
}

if ($SelfTest) {
    exit (Invoke-SelfTest)
}

$roots = @('crates', 'apps') | ForEach-Object { Join-Path $RepoRoot $_ } | Where-Object { Test-Path -LiteralPath $_ }
$rsFiles = @()
foreach ($r in $roots) {
    $rsFiles += Get-ChildItem -Path $r -Recurse -File -Filter '*.rs' | Where-Object {
        $_.FullName -notmatch '([\\/])(tests|benches|target)\1'
    }
}

$allViolations = @()
foreach ($file in $rsFiles) {
    $relPath = $file.FullName
    if ($relPath.StartsWith($RepoRoot, [System.StringComparison]::OrdinalIgnoreCase)) {
        $relPath = $relPath.Substring($RepoRoot.Length).TrimStart('\', '/')
    }
    $isTelemetry = $relPath -match '^(crates[\\/])caliper-telemetry[\\/]src[\\/]'
    $content = Get-Content -LiteralPath $file.FullName -Raw -Encoding UTF8
    if ($null -eq $content) {
        continue
    }
    $found = @(Find-SubprocessViolationsInText -Content $content -DisplayPath $relPath -IsTelemetryCrate:$isTelemetry)
    if ($found.Count -gt 0) {
        $allViolations += $found
    }
}

if ($allViolations.Count -gt 0) {
    Write-Host "Subprocess audit FAILED ($($allViolations.Count) violation(s) in production source):" -ForegroundColor Red
    foreach ($v in $allViolations) {
        Write-Host ("  {0}:{1}: [{2}] {3}" -f $v.Path, $v.Line, $v.Rule, $v.Snippet) -ForegroundColor Red
    }
    exit 1
}

Write-Host ("OK: Audited {0} production Rust source file(s); zero forbidden shell subprocess calls found." -f $rsFiles.Count) -ForegroundColor Green
exit 0
