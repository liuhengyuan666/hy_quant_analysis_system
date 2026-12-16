param(
    [int]$Count = 10,
    [datetime]$From = (Get-Date),
    # Include $From itself when it is a trading day (the 14:00 launcher uses
    # this so "today's 14:37 relay is still missing" can be repaired at 14:00).
    [switch]$IncludeFrom
)

# List the next $Count A-share trading days (yyyy-MM-dd, one per line).
# Default: strictly after $From. With -IncludeFrom: starting at $From when it
# is itself a trading day (weekend/holiday is still skipped).
#
# Used by the one-time automations' self-renewal steps: one-time automations
# fire with zero jitter, but they fire exactly once, so each run keeps the
# next $Count trading days armed. Trading day = Mon-Fri minus the dates in
# config/calendars/cn_holidays.json (the same rule as TradingCalendar::is_trading_day;
# the JSON deliberately holds no weekend days and no 调休 workdays).
#
# Output is ASCII only: PS 5.1 decodes redirected stdout with the OEM code page.

$ErrorActionPreference = "Stop"

if ($Count -lt 1) {
    [Console]::Error.WriteLine("Count must be >= 1")
    exit 2
}

$root = Split-Path -Parent (Split-Path -Parent $MyInvocation.MyCommand.Path)
$calendar = Join-Path $root "config\calendars\cn_holidays.json"
if (-not (Test-Path $calendar)) {
    [Console]::Error.WriteLine("calendar not found: $calendar")
    exit 2
}

$entries = @((Get-Content -Raw -Encoding UTF8 $calendar | ConvertFrom-Json).holidays)
if ($entries.Count -eq 0) {
    [Console]::Error.WriteLine("calendar has no holidays: $calendar")
    exit 2
}

$holidays = @{}
$maxYear = 0
foreach ($e in $entries) {
    $key = [string]$e
    $holidays[$key] = $true
    $y = 0
    if ([int]::TryParse($key.Substring(0, 4), [ref]$y) -and $y -gt $maxYear) { $maxYear = $y }
}

# The table is only authoritative through its last listed year.
if ($From.Date.Year -gt $maxYear) {
    [Console]::Error.WriteLine("calendar covers through $maxYear; cannot answer for $($From.Date.Year)")
    exit 2
}

$days = New-Object System.Collections.Generic.List[string]
if ($IncludeFrom) { $d = $From.Date } else { $d = $From.Date.AddDays(1) }
while ($days.Count -lt $Count) {
    $dow = $d.DayOfWeek
    $key = $d.ToString("yyyy-MM-dd")
    if ($dow -ne 'Saturday' -and $dow -ne 'Sunday' -and -not $holidays.ContainsKey($key)) {
        $days.Add($key)
    }
    $d = $d.AddDays(1)
    if ($d.Year -gt $maxYear) {
        [Console]::Error.WriteLine("calendar covers through $maxYear; ran out before $Count days")
        exit 2
    }
}
# Only print once the whole answer is known: a half list would make the caller
# arm an incomplete window.
$days | ForEach-Object { Write-Output $_ }
