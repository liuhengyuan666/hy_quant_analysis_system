<#
.SYNOPSIS
    Weekday 14:00 preflight for the 14:35 intraday check and its 14:37 phone relay.

.DESCRIPTION
    Starting "the whole system" at 14:00 and sleeping for 35 minutes would add a
    failure mode - a process has to stay alive across sleep/wake - and buy no
    accuracy: the OS scheduler already starts the check at 14:35:00 to the
    second. So this task does not wait. It runs for a few seconds at 14:00 and
    checks the things that need a head start, which all belong to the *delivery*
    leg: the 14:37 relay is a one-time WorkBuddy automation, and it only fires if
    the desktop app is running and that automation is armed.

    Repairs - only what can be repaired from outside the app:
      - WorkBuddy is not running -> start it (37 minutes left to come up)
    Reports only - logged, never edits application state:
      - quant-cli.exe missing, or older than its sources (an old rule would run)
      - cn_holidays.json does not cover the current year
      - no ACTIVE one-time relay armed for today 14:37 (a silent day)
      - more than one armed for today (double delivery)
      - the old weekly recurring relay is still ACTIVE (double delivery)
      - today is a weekday holiday -> nothing to preflight, log "holiday"

    One ASCII line per run is appended to reports/intraday/preflight.log.
    Exit code: 0 all good (or holiday), 2 something needs attention.
#>
[CmdletBinding()]
param(
    [datetime]$Now = (Get-Date),
    [switch]$NoStart
)

$ErrorActionPreference = "Continue"
$utf8NoBom = New-Object System.Text.UTF8Encoding($false)

$root = Split-Path -Parent (Split-Path -Parent $MyInvocation.MyCommand.Path)
$logDir = Join-Path $root "reports\intraday"
New-Item -ItemType Directory -Force -Path $logDir | Out-Null
$logFile = Join-Path $logDir "preflight.log"

$today = $Now.ToString("yyyy-MM-dd")
$stamp = $Now.ToString("yyyy-MM-dd HH:mm:ss")

function Add-Log([string]$Line) {
    [System.IO.File]::AppendAllText($logFile, "$Line`r`n", $utf8NoBom)
}

$issues = New-Object System.Collections.Generic.List[string]
$notes = New-Object System.Collections.Generic.List[string]

# --- 1. calendar -------------------------------------------------------------
$calPath = Join-Path $root "config\calendars\cn_holidays.json"
$holidays = @{}
$maxYear = 0
try {
    $entries = @((Get-Content -Raw -Encoding UTF8 $calPath | ConvertFrom-Json).holidays)
    foreach ($e in $entries) {
        $key = [string]$e
        $holidays[$key] = $true
        $y = 0
        if ([int]::TryParse($key.Substring(0, 4), [ref]$y) -and $y -gt $maxYear) { $maxYear = $y }
    }
} catch {
    $issues.Add("calendar-unreadable")
}
if ($maxYear -gt 0 -and $Now.Year -gt $maxYear) {
    $issues.Add("calendar-expired(max=$maxYear)")
}

# A weekday holiday has no session to check and no relay to arm.
$isWeekend = ($Now.DayOfWeek -eq 'Saturday' -or $Now.DayOfWeek -eq 'Sunday')
if ($maxYear -gt 0 -and ($isWeekend -or $holidays.ContainsKey($today))) {
    Add-Log "$stamp | holiday | $today is not a trading day; nothing to preflight"
    exit 0
}

# --- 2. binary freshness -----------------------------------------------------
$exe = Join-Path $root "target\release\quant-cli.exe"
if (-not (Test-Path $exe)) {
    $issues.Add("binary-missing")
} else {
    $exeTime = (Get-Item $exe).LastWriteTime
    $newest = Get-ChildItem -Path (Join-Path $root "crates"), (Join-Path $root "apps") -Recurse -File -ErrorAction SilentlyContinue |
        Where-Object {
            ($_.Extension -eq '.rs' -or $_.Extension -eq '.toml') -and $_.FullName -notmatch '\\target\\'
        } |
        Sort-Object LastWriteTime -Descending |
        Select-Object -First 1
    $srcTime = $exeTime
    if ($newest -and $newest.LastWriteTime -gt $srcTime) { $srcTime = $newest.LastWriteTime }
    $rootToml = Get-Item (Join-Path $root "Cargo.toml") -ErrorAction SilentlyContinue
    if ($rootToml -and $rootToml.LastWriteTime -gt $srcTime) { $srcTime = $rootToml.LastWriteTime }
    if ($srcTime -gt $exeTime) {
        $issues.Add("binary-stale(src=" + $srcTime.ToString("MM-dd HH:mm") + ",exe=" + $exeTime.ToString("MM-dd HH:mm") + ")")
    }
}

# --- 3. WorkBuddy alive (the relay cannot fire without it) -------------------
$wb = @(Get-Process -Name 'WorkBuddy*' -ErrorAction SilentlyContinue)
if ($wb.Count -gt 0) {
    $notes.Add("workbuddy=running")
} elseif ($NoStart) {
    $issues.Add("workbuddy-down")
} else {
    $wbExe = $null
    $run = Get-ItemProperty -Path "HKCU:\Software\Microsoft\Windows\CurrentVersion\Run" -Name "WorkBuddy.WorkBuddy" -ErrorAction SilentlyContinue
    if ($run) { $wbExe = ($run.'WorkBuddy.WorkBuddy' -replace '"', '').Trim() }
    if (-not $wbExe -or -not (Test-Path $wbExe)) { $wbExe = "D:\Program Files\WorkBuddy\WorkBuddy.exe" }
    if (Test-Path $wbExe) {
        try {
            Start-Process -FilePath $wbExe | Out-Null
            $notes.Add("workbuddy=started")
        } catch {
            $issues.Add("workbuddy-start-failed")
        }
    } else {
        $issues.Add("workbuddy-missing")
    }
}

# --- 4. relay armed? (read-only peek at the app's sqlite) --------------------
$relay = "unknown"
try {
    $py = Get-ChildItem (Join-Path $env:USERPROFILE ".workbuddy\binaries\python\versions\*\python.exe") -ErrorAction SilentlyContinue |
        Select-Object -First 1 -ExpandProperty FullName
    $db = Join-Path $env:USERPROFILE ".workbuddy\workbuddy.db"
    $probe = Join-Path $root "scripts\intraday-relay-coverage.py"
    if ($py -and (Test-Path $db) -and (Test-Path $probe)) {
        $out = @(& $py $probe $db $today 2>$null)
        $line = ($out -join " ").Trim()
        if ($LASTEXITCODE -eq 0 -and $line -match 'once=(\d+)\s+recurring=(\d+)') {
            $onceN = [int]$Matches[1]
            $recN = [int]$Matches[2]
            $relay = $line
            if ($onceN -eq 0) { $issues.Add("relay-not-armed") }
            if ($onceN -gt 1) { $issues.Add("relay-duplicated($onceN)") }
            if ($recN -gt 0) { $issues.Add("recurring-still-active") }
        } else {
            $issues.Add("relay-unknown")
        }
    } else {
        $issues.Add("relay-unknown")
    }
} catch {
    $issues.Add("relay-unknown")
}

# --- 5. one line, one exit code ---------------------------------------------
$parts = @($notes) + @("relay=$relay")
foreach ($i in $issues) { $parts += "ISSUE:$i" }
if ($issues.Count -eq 0) {
    $line = "$stamp | ok | " + ($parts -join "; ")
    Add-Log $line
    Write-Output $line
    exit 0
} else {
    $line = "$stamp | issues | " + ($parts -join "; ")
    Add-Log $line
    Write-Output $line
    exit 2
}
