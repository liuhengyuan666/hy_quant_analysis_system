<#
.SYNOPSIS
    Run the read-only intraday discipline check and keep a dated log of it.

.DESCRIPTION
    Called by Windows Task Scheduler on weekdays at 14:35 as the fallback for
    the resident 14:30 session. If a complete in-window artifact for today
    already exists (exit 0 or 3), it records `skip-fresh-session` and leaves
    it untouched. This script owns the *timing* policy; quant-cli owns the
    *judgement* and writes its own artifact.
    Nothing here reads the portfolio, nothing here scores anything, and nothing
    here writes to ClickHouse - it starts one process and files what it said.

    Deliberately does not capture the child's stdout: Windows PowerShell 5.1
    decodes a native command's output with the OEM code page (936 on a Chinese
    Windows), which turns this tool's UTF-8 verdict into mojibake. The program
    writes `reports/intraday/<date>.txt` itself, so there is nothing to decode.

    Exit codes handed to the scheduler (the CLI's own code is kept in the log):
      0  clean, or not a trading day  - nothing was supposed to happen
      3  a trigger fired              - attention
      2  the check could not run      - today's answer is "unverified"

    2 and 3 are deliberately different from 0. One non-zero bucket for
    "everything abnormal" is how a scheduler learns to ignore the task.

.EXAMPLE
    powershell -NoProfile -ExecutionPolicy Bypass -File scripts\intraday-check.ps1

.EXAMPLE
    # Replay outside the 14:20-15:05 window (manual runs only).
    .\scripts\intraday-check.ps1 -IgnoreWindow
#>
[CmdletBinding()]
param(
    [string]$Scope = "global",
    [switch]$IgnoreWindow,
    # Minute-of-day bounds. Overridable only so the skip path can be tested.
    [int]$WindowStartMinute = 14 * 60 + 20,
    [int]$WindowEndMinute = 15 * 60 + 5,
    # Artifact directory. Overridable for tests; defaults to reports/intraday.
    [string]$LogDir
)

$ErrorActionPreference = "Stop"

$utf8NoBom = New-Object System.Text.UTF8Encoding($false)

$root = Split-Path -Parent (Split-Path -Parent $MyInvocation.MyCommand.Path)
$exe = Join-Path $root "target\release\quant-cli.exe"
$logDir = $LogDir
if (-not $logDir) { $logDir = Join-Path $root "reports\intraday" }
New-Item -ItemType Directory -Force -Path $logDir | Out-Null
$runLog = Join-Path $logDir "run.log"

$now = Get-Date
$stamp = $now.ToString("yyyy-MM-dd HH:mm:ss")
$today = $now.ToString("yyyy-MM-dd")
$logFile = Join-Path $logDir "$today.txt"
$latestFile = Join-Path $logDir "latest.txt"

function Write-Utf8([string]$Path, [string]$Text) {
    [System.IO.File]::WriteAllText($Path, $Text, $utf8NoBom)
}

function Write-RunLog([string]$Line) {
    # AppendAllText with the no-BOM encoder: `Add-Content -Encoding utf8` on
    # PS 5.1 writes a BOM on first write, which shows up as invisible garbage
    # for anything reading the log back.
    [System.IO.File]::AppendAllText($runLog, "$Line`r`n", $utf8NoBom)
}

# A run that produced no verdict must never overwrite one that did. It still
# gets recorded, because "we did not check" is a fact worth having.
function Write-Skip([string]$Tag, [string]$Note) {
    if (Test-Path $logFile) {
        [System.IO.File]::AppendAllText(
            $logFile, "`r`n# $stamp $Tag - $Note (未覆盖上面的结论)`r`n", $utf8NoBom)
    } else {
        $body = "# intraday-check $stamp`n# result: $Tag`n# scope: $Scope`n`n$Note`n"
        Write-Utf8 $logFile $body
        Write-Utf8 $latestFile "$Note`n"
    }
    Write-RunLog "$stamp | code=$Tag | $Note"
}

# --- Timing policy -----------------------------------------------------------
# Only meaningful while the market is open. A task that fires at 20:00 because
# the machine was asleep must not print a verdict you can no longer act on.
$minutes = $now.TimeOfDay.TotalMinutes
$windowStart = $WindowStartMinute
$windowEnd = $WindowEndMinute
if (-not $IgnoreWindow -and ($minutes -lt $windowStart -or $minutes -gt $windowEnd)) {
    Write-Skip "skipped-outside-window" "未校验：本次运行在 14:20-15:05 窗口之外（$stamp），没有盘中结论"
    exit 0
}

# --- Fallback guard -----------------------------------------------------------
# A resident `intraday-session` started at 14:00 fires the same check itself at
# 14:30. This 14:35 task is the fallback for the day that launch did not happen.
# If today's artifact already holds a *complete* verdict (exit 0 clean or
# exit 3 triggered) stamped inside the window, do nothing: the fallback must
# not overwrite the 14:30 result with a second reading five minutes later.
# exit 2 (unverified) is deliberately NOT treated as fresh - retrying a failed
# feed read at 14:35 is exactly what the fallback is for.
if (-not $IgnoreWindow -and (Test-Path $logFile)) {
    $freshText = [System.IO.File]::ReadAllText($logFile, [System.Text.Encoding]::UTF8)
    $freshHead = [regex]::Match(
        $freshText, '(?m)^#\s*intraday-check\s+(\d{4}-\d{2}-\d{2})\s+(\d{2}):(\d{2}):(\d{2})')
    $freshResult = [regex]::Match(
        $freshText, '(?m)^#\s*result:\s*(\S+)\s*\(exit\s+(\d+)\)')
    if ($freshHead.Success -and $freshResult.Success -and $freshHead.Groups[1].Value -eq $today) {
        $freshMinute = ([int]$freshHead.Groups[2].Value) * 60 + ([int]$freshHead.Groups[3].Value)
        $freshCode = [int]$freshResult.Groups[2].Value
        if ($freshMinute -ge $WindowStartMinute -and $freshMinute -le $WindowEndMinute -and
            ($freshCode -eq 0 -or $freshCode -eq 3)) {
            $firstLine = "(无输出)"
            if (Test-Path $latestFile) {
                $firstLine = ([System.IO.File]::ReadAllText($latestFile, [System.Text.Encoding]::UTF8)).Trim()
                if ($firstLine.Length -eq 0) { $firstLine = "(无输出)" }
            }
            Write-RunLog "$stamp | code=$freshCode/skip-fresh-session | $firstLine"
            if ($freshCode -eq 3) { exit 3 }
            exit 0
        }
    }
}

if (-not (Test-Path $exe)) {
    Write-Skip "binary-missing" "未校验：找不到 $exe；先 cargo build --release -p quant-cli"
    exit 2
}

# The program prints to the inherited console (if any) and writes the artifact.
& $exe intraday-check --scope $Scope --log-dir $logDir
$code = $LASTEXITCODE

switch ($code) {
    0 { $verdict = "clean" }
    2 { $verdict = "unverified" }
    3 { $verdict = "triggered" }
    4 { $verdict = "not-applicable" }
    default { $verdict = "unknown" }
}

# Read the first line back from the artifact instead of from the process: the
# file is UTF-8 by construction, and it is also what you will actually read.
$firstLine = "(无输出)"
if (Test-Path $latestFile) {
    $firstLine = ([System.IO.File]::ReadAllText($latestFile, [System.Text.Encoding]::UTF8)).Trim()
    if ($firstLine.Length -eq 0) { $firstLine = "(无输出)" }
}
Write-RunLog "$stamp | code=$code/$verdict | $firstLine"

# 0 and 4 both mean "nothing was supposed to happen": keep the scheduler quiet.
# 3 and 2 stay visible on purpose.
switch ($code) {
    0 { exit 0 }
    3 { exit 3 }
    4 { exit 0 }
    default { exit 2 }
}
