param(
    [Parameter(Mandatory = $true)]
    [string]$Message
)

$firstLine = ($Message -split "`r?`n" | Where-Object { $_ -notmatch '^\s*#' -and $_.Trim().Length -gt 0 } | Select-Object -First 1)
if (-not $firstLine) {
    Write-Error "Commit message is empty."
    exit 1
}

if ($firstLine -match '^(Merge |Revert ")') {
    exit 0
}

$pattern = '^(feat|fix|perf|refactor|docs|test|build|ci|chore|style|revert)(\([a-z0-9-]+\))?(!)?: [^ ].{1,98}$'
if ($firstLine -notmatch $pattern) {
    Write-Error "Invalid Conventional Commit header: '$firstLine'. Expected '<type>(<scope>): <description>'."
    exit 1
}

if ($firstLine.EndsWith('.')) {
    Write-Error "Commit subject must not end with a trailing period: '$firstLine'."
    exit 1
}

Write-Host "OK: Valid Conventional Commit header -> $firstLine"
exit 0
