<#
.SYNOPSIS
    Launch the resident pre-close session (14:00) that fires the read-only
    intraday check itself at 14:30.

.DESCRIPTION
    Called by a one-time WorkBuddy automation at 14:00. Returns in under a
    second: it checks the calendar and the binary, then starts
    `quant-cli.exe intraday-session --at 14:30` hidden and detached. The
    session waits for 14:30 on its own and writes `reports/intraday/<date>.txt`
    plus `session.log`. A detached child survives the automation turn ending,
    which a background tool call would not.

    Never captures a redirected stream: `Start-Process` without redirection
    avoids the PS 5.1 redirected-stdout OEM 936 mojibake and the environment
    dictionary conflict seen with -RedirectStandardOutput. Console output is
    one ASCII status line; the program writes its own UTF-8 artifacts.

    Exit codes:
      0  launched, or a non-trading day (`holiday`)
      2  could not launch (binary missing, calendar expired, Start-Process failed)

.PARAMETER At
    Trigger time passed to the session, HH:MM or HH:MM:SS (Shanghai).

.EXAMPLE
    powershell -NoProfile -ExecutionPolicy Bypass -File scripts\intraday-launch.ps1

.EXAMPLE
    # Test override: fire 40 seconds from now into a scratch log dir.
    .\scripts\intraday-launch.ps1 -At 08:31:20 -LogDir target\tmp-session -WindowStartMinute 0 -WindowEndMinute 1440
#>
[CmdletBinding()]
param(
    [string]$Scope = "global",
    [string]$At = "14:30",
    [string]$LogDir,
    [datetime]$Now = (Get-Date),
    [int]$WindowStartMinute = 14 * 60 + 20,
    [int]$WindowEndMinute = 15 * 60 + 5,
    [switch]$NoStart
)

$ErrorActionPreference = "Stop"

$root = Split-Path -Parent (Split-Path -Parent $MyInvocation.MyCommand.Path)
$exe = Join-Path $root "target\release\quant-cli.exe"
if (-not $LogDir) { $LogDir = Join-Path $root "reports\intraday" }

# --- 1. calendar: a holiday gets no session process at all -------------------
$calendar = Join-Path $root "config\calendars\cn_holidays.json"
$holidays = @{}
$maxYear = 0
try {
    $entries = @((Get-Content -Raw -Encoding UTF8 $calendar | ConvertFrom-Json).holidays)
    foreach ($e in $entries) {
        $key = [string]$e
        $holidays[$key] = $true
        $y = 0
        if ([int]::TryParse($key.Substring(0, 4), [ref]$y) -and $y -gt $maxYear) { $maxYear = $y }
    }
} catch {
    [Console]::Error.WriteLine("calendar-unreadable")
    exit 2
}
if ($Now.Year -gt $maxYear) {
    [Console]::Error.WriteLine("calendar-expired(max=$maxYear)")
    exit 2
}
$today = $Now.ToString("yyyy-MM-dd")
$isWeekend = ($Now.DayOfWeek -eq 'Saturday' -or $Now.DayOfWeek -eq 'Sunday')
if ($isWeekend -or $holidays.ContainsKey($today)) {
    Write-Output "holiday"
    exit 0
}

# --- 2. binary ---------------------------------------------------------------
if (-not (Test-Path $exe)) {
    [Console]::Error.WriteLine("binary-missing: $exe")
    exit 2
}
if (-not (Test-Path $LogDir)) {
    New-Item -ItemType Directory -Force -Path $LogDir | Out-Null
}

if ($NoStart) {
    Write-Output "ok: would launch scope=$Scope at=$At"
    exit 0
}

# --- 3. start detached, hidden, and return -----------------------------------
# The session writes artifacts and session.log itself; do not redirect its
# streams (that path is where PS 5.1's OEM code page and env-dict collisions
# come from). -WindowStyle Hidden keeps a console window off the desktop.
$quotedLogDir = '"' + $LogDir + '"'
$argList = @(
    "intraday-session",
    "--scope", $Scope,
    "--at", $At,
    "--log-dir", $quotedLogDir,
    "--window-start-minute", "$WindowStartMinute",
    "--window-end-minute", "$WindowEndMinute"
)
try {
    $p = Start-Process -FilePath $exe -ArgumentList $argList -WindowStyle Hidden -PassThru
} catch {
    [Console]::Error.WriteLine("launch-failed: " + $_.Exception.Message)
    exit 2
}
Write-Output ("ok: launched pid={0} at={1}" -f $p.Id, $At)
exit 0
