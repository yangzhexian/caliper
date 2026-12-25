<#
.SYNOPSIS
    Validates commit messages against Caliper's Conventional Commits 1.0.0 rules.

.DESCRIPTION
    Single PowerShell 5.1+ compatible validator aligned with .githooks/commit-msg.
    Supports validating a single commit message (-Message), a commit message file (-File),
    a Git commit range (-CommitRange, e.g. base..head), or running built-in self-tests (-SelfTest).
#>
[CmdletBinding(DefaultParameterSetName = 'Message')]
param(
    [Parameter(Mandatory = $true, Position = 0, ParameterSetName = 'Message')]
    [AllowEmptyString()]
    [string]$Message,

    [Parameter(Mandatory = $true, ParameterSetName = 'File')]
    [string]$File,

    [Parameter(Mandatory = $true, ParameterSetName = 'Range')]
    [string]$CommitRange,

    [Parameter(Mandatory = $true, ParameterSetName = 'SelfTest')]
    [switch]$SelfTest
)

$ErrorActionPreference = 'Stop'

# Kept strictly in sync with .githooks/commit-msg (case-sensitive matching via -cmatch / -cnotmatch).
$script:SkipPattern = '^(Merge |Revert ")'
$script:HeaderPattern = '^(feat|fix|perf|refactor|docs|test|build|ci|chore|style|revert)(\([a-z0-9-]+\))?(!)?: [^ ].{1,98}$'
$script:ZeroSha = '0000000000000000000000000000000000000000'

function Test-CommitHeader {
    param(
        [AllowEmptyString()]
        [string]$RawMessage
    )

    $firstLine = (
        $RawMessage -split "`r?`n" |
        Where-Object { $_ -notmatch '^\s*#' -and $_.Trim().Length -gt 0 } |
        Select-Object -First 1
    )

    if (-not $firstLine) {
        return [pscustomobject]@{
            Valid   = $false
            Skipped = $false
            Header  = ''
            Reason  = 'Commit message is empty.'
        }
    }

    $header = $firstLine.TrimEnd("`r")

    if ($header -cmatch $script:SkipPattern) {
        return [pscustomobject]@{
            Valid   = $true
            Skipped = $true
            Header  = $header
            Reason  = 'Auto-generated merge or revert commit skipped.'
        }
    }

    if ($header -cnotmatch $script:HeaderPattern) {
        return [pscustomobject]@{
            Valid   = $false
            Skipped = $false
            Header  = $header
            Reason  = "Invalid Conventional Commit header: '$header'. Expected '<type>(<scope>): <description>'."
        }
    }

    if ($header.EndsWith('.')) {
        return [pscustomobject]@{
            Valid   = $false
            Skipped = $false
            Header  = $header
            Reason  = "Commit subject must not end with a trailing period: '$header'."
        }
    }

    return [pscustomobject]@{
        Valid   = $true
        Skipped = $false
        Header  = $header
        Reason  = ''
    }
}

function Invoke-CommitRangeCheck {
    param(
        [Parameter(Mandatory = $true)]
        [string]$Range
    )

    $trimmedRange = $Range.Trim()
    if (-not $trimmedRange) {
        Write-Error "CommitRange must not be empty."
        return 1
    }

    $gitArgs = @('log', '--format=%H%x1f%s')
    if ($trimmedRange -like "$($script:ZeroSha)..*") {
        $headRef = $trimmedRange.Substring($script:ZeroSha.Length + 2)
        if (-not $headRef) {
            $headRef = 'HEAD'
        }
        Write-Host "INFO: Base SHA is all-zeros; validating head commit '$headRef'." -ForegroundColor Yellow
        $gitArgs += @('-n', '1', $headRef)
    }
    elseif ($trimmedRange -like '*..*') {
        $gitArgs += $trimmedRange
    }
    else {
        $gitArgs += @('-n', '1', $trimmedRange)
    }

    $rawLines = & git @gitArgs 2>&1
    if ($LASTEXITCODE -ne 0) {
        Write-Error ("Failed to query git log for range '{0}': {1}" -f $trimmedRange, ($rawLines -join "`n"))
        return 1
    }

    $entries = @($rawLines | Where-Object { $_ -and $_.ToString().Trim().Length -gt 0 })
    if ($entries.Count -eq 0) {
        Write-Host "OK: No commits found in range '$trimmedRange'." -ForegroundColor Yellow
        return 0
    }

    $checked = 0
    $skipped = 0
    $failures = @()

    foreach ($entry in $entries) {
        $parts = $entry.ToString().Split([char]0x1F, 2)
        if ($parts.Length -lt 2) {
            continue
        }
        $sha = $parts[0]
        $shortSha = if ($sha.Length -gt 7) { $sha.Substring(0, 7) } else { $sha }
        $subject = $parts[1]

        $result = Test-CommitHeader -RawMessage $subject
        if ($result.Skipped) {
            $skipped++
            Write-Host "SKIP: $shortSha -> $($result.Header)" -ForegroundColor DarkGray
        }
        elseif ($result.Valid) {
            $checked++
            Write-Host "OK:   $shortSha -> $($result.Header)"
        }
        else {
            $checked++
            $failures += [pscustomobject]@{
                Sha    = $shortSha
                Header = $result.Header
                Reason = $result.Reason
            }
            Write-Host "FAIL: $shortSha -> $($result.Reason)" -ForegroundColor Red
        }
    }

    if ($failures.Count -gt 0) {
        Write-Error ("Commitlint failed: {0} of {1} checked commit(s) violated Conventional Commits 1.0.0." -f $failures.Count, $checked)
        return 1
    }

    Write-Host ("OK: Validated {0} commit(s) ({1} merge/revert skipped) in range '{2}'." -f $checked, $skipped, $trimmedRange) -ForegroundColor Green
    return 0
}

function Invoke-SelfTest {
    $cases = @(
        @{ Name = 'valid scoped feat';       Msg = 'feat(workloads): add CPU thread-scaling sweep';             ExpectValid = $true;  ExpectSkipped = $false },
        @{ Name = 'valid unscoped ci';       Msg = 'ci: add GitHub Actions workflow';                           ExpectValid = $true;  ExpectSkipped = $false },
        @{ Name = 'valid breaking change';   Msg = 'feat(core)!: upgrade batch schema to v2';                   ExpectValid = $true;  ExpectSkipped = $false },
        @{ Name = 'valid with comment body'; Msg = "# leading comment`n`nci(workflow): align local verify gate`n`nBody line."; ExpectValid = $true; ExpectSkipped = $false },
        @{ Name = 'skip merge commit';       Msg = "Merge pull request #42 from owner/feature";                 ExpectValid = $true;  ExpectSkipped = $true  },
        @{ Name = 'skip revert commit';      Msg = 'Revert "feat(core): something"';                            ExpectValid = $true;  ExpectSkipped = $true  },
        @{ Name = 'reject empty';            Msg = "   `n# only comments";                                      ExpectValid = $false; ExpectSkipped = $false },
        @{ Name = 'reject missing type';     Msg = 'update code without type';                                  ExpectValid = $false; ExpectSkipped = $false },
        @{ Name = 'reject uppercase type';   Msg = 'Feat(core): uppercase type should fail';                    ExpectValid = $false; ExpectSkipped = $false },
        @{ Name = 'reject uppercase scope';  Msg = 'fix(CORE): uppercase scope should fail';                    ExpectValid = $false; ExpectSkipped = $false },
        @{ Name = 'reject trailing period';  Msg = 'fix(core): trailing period not allowed.';                   ExpectValid = $false; ExpectSkipped = $false },
        @{ Name = 'reject unknown type';     Msg = 'wip(core): temporary commit';                               ExpectValid = $false; ExpectSkipped = $false },
        @{ Name = 'reject empty subject';    Msg = 'fix(core): ';                                               ExpectValid = $false; ExpectSkipped = $false }
    )

    $failed = 0
    foreach ($c in $cases) {
        $res = Test-CommitHeader -RawMessage $c.Msg
        if ($res.Valid -ne $c.ExpectValid -or $res.Skipped -ne $c.ExpectSkipped) {
            $failed++
            Write-Host ("SELFTEST FAIL [{0}]: expected Valid={1}/Skipped={2}, got Valid={3}/Skipped={4} ({5})" -f `
                $c.Name, $c.ExpectValid, $c.ExpectSkipped, $res.Valid, $res.Skipped, $res.Reason) -ForegroundColor Red
        }
        else {
            Write-Host ("SELFTEST PASS [{0}]" -f $c.Name) -ForegroundColor Green
        }
    }

    # Verify range validation on local repository history when available.
    $prevEap = $ErrorActionPreference
    $ErrorActionPreference = 'Continue'
    try {
        $headParent = & git rev-parse --verify --quiet 'HEAD~3' 2>$null
        $hasParent = ($LASTEXITCODE -eq 0 -and $headParent)
    }
    finally {
        $ErrorActionPreference = $prevEap
    }
    if ($hasParent) {
        Write-Host "`nRunning CommitRange self-test on HEAD~3..HEAD..." -ForegroundColor Cyan
        $rangeCode = Invoke-CommitRangeCheck -Range 'HEAD~3..HEAD'
        if ($rangeCode -ne 0) {
            $failed++
            Write-Host "SELFTEST FAIL [git range HEAD~3..HEAD]" -ForegroundColor Red
        }
        else {
            Write-Host "SELFTEST PASS [git range HEAD~3..HEAD]" -ForegroundColor Green
        }
    }

    if ($failed -gt 0) {
        Write-Error "check-commit-msg.ps1 self-test failed with $failed error(s)."
        return 1
    }

    Write-Host "`nAll $($cases.Count) message cases and range check passed." -ForegroundColor Green
    return 0
}

switch ($PSCmdlet.ParameterSetName) {
    'SelfTest' {
        exit (Invoke-SelfTest)
    }
    'Range' {
        exit (Invoke-CommitRangeCheck -Range $CommitRange)
    }
    'File' {
        if (-not (Test-Path -LiteralPath $File)) {
            Write-Error "Commit message file not found: $File"
            exit 1
        }
        $fileContent = Get-Content -LiteralPath $File -Raw -Encoding UTF8
        $res = Test-CommitHeader -RawMessage $fileContent
        if (-not $res.Valid) {
            Write-Error $res.Reason
            exit 1
        }
        if ($res.Skipped) {
            Write-Host "SKIP: $($res.Header)"
        }
        else {
            Write-Host "OK: Valid Conventional Commit header -> $($res.Header)"
        }
        exit 0
    }
    default {
        $res = Test-CommitHeader -RawMessage $Message
        if (-not $res.Valid) {
            Write-Error $res.Reason
            exit 1
        }
        if ($res.Skipped) {
            Write-Host "SKIP: $($res.Header)"
        }
        else {
            Write-Host "OK: Valid Conventional Commit header -> $($res.Header)"
        }
        exit 0
    }
}
