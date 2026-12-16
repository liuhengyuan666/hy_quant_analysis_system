<#
.SYNOPSIS
    Turn today's intraday artifact into the exact phone message, verbatim.

.DESCRIPTION
    The 14:35 scheduled check writes `reports/intraday/<date>.txt`. This script
    is the 14:37 relay's *only* source of truth: it decides what the phone shows
    and writes it to `reports/intraday/forward-<date>.txt`. The automation that
    calls it is not allowed to add a single character - it just reads that file.

    Two things this script refuses to do, both learned the hard way:

    1. Never relay a *stale* result. `latest.txt` is a convenience for humans
       and is always "the last thing that ran" - if yesterday's 14:35 never
       fired (laptop asleep, task disabled, build broken), it still holds
       yesterday's "no trigger, do nothing". So we read `<today>.txt` only,
       and we double-check the date *inside* the header, not just the filename.
    2. Never relay a *morning* result as if it were the afternoon one. An
       artifact produced at 09:10 is a valid check but the wrong snapshot;
       anything stamped before the 14:20 window counts as "not produced".

    Console output is intentionally ASCII-only. Windows PowerShell 5.1 encodes
    redirected stdout with the OEM code page (936 here), so any Chinese we
    printed would reach the caller as mojibake - the message itself therefore
    goes to a UTF-8 file, and the caller reads the file.

    Exit codes (for whoever calls this):
      0  a message was written (read forward-<date>.txt)
      2  the script itself failed - caller should say "未校验"

.PARAMETER LogDir
    Artifact directory. Defaults to <repo>/reports/intraday. Override for tests.

.PARAMETER Now
    Clock used for "today" and the window check. Override for tests.

.EXAMPLE
    powershell -NoProfile -ExecutionPolicy Bypass -File scripts\intraday-forward.ps1

.EXAMPLE
    # Replay a past day without waiting for it.
    .\scripts\intraday-forward.ps1 -Now ([datetime]"2026-12-11 14:37:00")
#>
[CmdletBinding()]
param(
    [string]$LogDir,
    [datetime]$Now = (Get-Date)
)

$ErrorActionPreference = "Stop"

$utf8NoBom = New-Object System.Text.UTF8Encoding($false)

$root = Split-Path -Parent (Split-Path -Parent $MyInvocation.MyCommand.Path)
if (-not $LogDir) { $LogDir = Join-Path $root "reports\intraday" }

$today = $Now.ToString("yyyy-MM-dd")
$source = Join-Path $LogDir "$today.txt"
$outFile = Join-Path $LogDir "forward-$today.txt"

# Anything stamped before the check window opened is the wrong snapshot, even
# if it is technically today's file.
$windowStart = $Now.Date.AddMinutes(14 * 60 + 20)

function Write-Message([string]$Kind, [string]$Text) {
    [System.IO.File]::WriteAllText($outFile, "$Text`n", $utf8NoBom)
    Write-Output "ok: wrote $(Split-Path -Leaf $outFile) kind=$Kind"
    exit 0
}

function Write-Unverified([string]$Reason) {
    Write-Message "unverified" "未校验：$Reason"
}

# --- 0. no artifact at all ---------------------------------------------------
# The 14:35 task did not run, or ran and died before writing anything. Say so
# plainly; do not fall back to latest.txt, which is exactly how you end up
# acting on yesterday's verdict.
if (-not (Test-Path $source)) {
    Write-Message "missing" ("今日 14:35 未产出盘中检查结果（未校验）`n" +
        "$today 的产物文件不存在，多半是 14:35 的任务没跑成（休眠/故障/任务被停）。")
}

$text = [System.IO.File]::ReadAllText($source, [System.Text.Encoding]::UTF8)

# --- 1. the header must belong to today, and to the afternoon ---------------
$headerMatch = [regex]::Match(
    $text,
    '(?m)^#\s*intraday-check\s+(\d{4}-\d{2}-\d{2})\s+(\d{2}:\d{2}:\d{2})')
if (-not $headerMatch.Success) {
    Write-Unverified "$today.txt 表头无法解析，读取实际结论前不转发。"
}

$headerDate = $headerMatch.Groups[1].Value
$headerTime = [datetime]::ParseExact(
    "$headerDate $($headerMatch.Groups[2].Value)", "yyyy-MM-dd HH:mm:ss", $null)

if ($headerDate -ne $today) {
    Write-Unverified "$today.txt 的表头日期是 $headerDate，不是今天，拒绝转发旧结论。"
}
if ($headerTime -lt $windowStart) {
    Write-Unverified ("今天的产物时点是 " + $headerTime.ToString("HH:mm:ss") +
        "，早于 14:20 校验窗口，不是 14:35 的盘中快照。")
}
# Still inside today, but past the close / action window: a 16:00 artifact is
# a retroactive reading, not the snapshot the phone relay exists to deliver.
if ((($headerTime.Hour * 60) + $headerTime.Minute) -gt (15 * 60 + 5)) {
    Write-Unverified ("今天的产物时点是 " + $headerTime.ToString("HH:mm:ss") +
        "，晚于 15:05 校验窗口，不是盘中可执行的快照。")
}

$resultMatch = [regex]::Match($text, '(?m)^#\s*result:\s*(\S+)\s*\(exit\s+(\d+)\)')
if (-not $resultMatch.Success) {
    Write-Unverified "$today.txt 里没有 result 行，退出码不明。"
}
$verdict = $resultMatch.Groups[1].Value
$code = [int]$resultMatch.Groups[2].Value

# Body = everything that is not a "#" bookkeeping line. The wrapper script
# appends late notes as "# <stamp> ..." too, so they stay out of the message.
$body = @($text -split "`r?`n" | Where-Object { $_.Trim() -ne "" -and -not $_.TrimStart().StartsWith("#") })
if ($body.Count -eq 0) {
    Write-Unverified "$today.txt 只有表头没有结论。"
}
$headline = $body[0].Trim()

switch ($code) {
    0 {
        # Clean: the headline, nothing else. No summary, no "all good", no
        # advice - if there is nothing to do, the phone should say so in one line.
        Write-Message "clean" $headline
    }
    3 {
        # Triggered: the whole body. You should not have to remote into the
        # desktop to find out *which* position fired.
        Write-Message "triggered" ($body -join "`n")
    }
    2 {
        # Unverified: headline + reason (the body carries the failure text).
        Write-Message "unverified" ($body -join "`n")
    }
    4 {
        # Not a trading day. One line, so that silence keeps meaning "did not run".
        Write-Message "holiday" "$today 休市（非 A 股交易日），今日不做盘中校验。"
    }
    default {
        Write-Unverified "$today.txt 的退出码是 $code，未知语义，不转发。"
    }
}
