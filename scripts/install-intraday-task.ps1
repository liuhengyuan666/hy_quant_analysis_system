<#
.SYNOPSIS
    Register (or remove) the weekday 14:35 intraday discipline check.

.DESCRIPTION
    The schedule lives here, in the operating system's scheduler, and not inside
    the Rust binary. A read-only gate has no business owning a timer: a resident
    loop would have to re-implement sleep/wake, timezone, crash restart and
    missed-run handling, all of which Task Scheduler already does, and it would
    turn the process exit code - the only machine-readable fact this tool
    produces - into a log line.

    Runs Monday-Friday. The wrapper script still refuses to judge outside
    14:20-15:05, and quant-cli itself refuses on a non-trading day, so a holiday
    costs nothing: it exits quietly instead of inventing a verdict.

.EXAMPLE
    powershell -NoProfile -ExecutionPolicy Bypass -File scripts\install-intraday-task.ps1

.EXAMPLE
    powershell -NoProfile -ExecutionPolicy Bypass -File scripts\install-intraday-task.ps1 -At 14:40

.EXAMPLE
    powershell -NoProfile -ExecutionPolicy Bypass -File scripts\install-intraday-task.ps1 -Uninstall
#>
[CmdletBinding()]
param(
    [string]$At = "14:35",
    [switch]$Uninstall,
    [switch]$DryRun
)

$ErrorActionPreference = "Stop"
$taskName = "HY-Quant-IntradayCheck"
$root = Split-Path -Parent (Split-Path -Parent $MyInvocation.MyCommand.Path)
$wrapper = Join-Path $root "scripts\intraday-check.ps1"

if (-not (Test-Path $wrapper)) {
    throw "wrapper script not found: $wrapper"
}

if ($Uninstall) {
    Unregister-ScheduledTask -TaskName $taskName -Confirm:$false
    Write-Output "removed scheduled task: $taskName"
    return
}

$arguments = '-NoProfile -ExecutionPolicy Bypass -WindowStyle Hidden -File "{0}"' -f $wrapper
$description = "Weekday $At read-only intraday discipline check (quant-cli intraday-check). Writes reports/intraday/, never touches ClickHouse."

if ($DryRun) {
    Write-Output "task   : $taskName"
    Write-Output "when   : Mon-Fri $At"
    Write-Output "action : powershell.exe $arguments"
    Write-Output "cwd    : $root"
    return
}

if (Get-Command Register-ScheduledTask -ErrorAction SilentlyContinue) {
    $action = New-ScheduledTaskAction -Execute "powershell.exe" `
        -Argument $arguments -WorkingDirectory $root
    $trigger = New-ScheduledTaskTrigger -Weekly `
        -DaysOfWeek Monday, Tuesday, Wednesday, Thursday, Friday -At $At
    $settings = New-ScheduledTaskSettingsSet `
        -StartWhenAvailable `
        -AllowStartIfOnBatteries `
        -DontStopIfGoingOnBatteries `
        -MultipleInstances IgnoreNew `
        -ExecutionTimeLimit (New-TimeSpan -Minutes 10)
    Register-ScheduledTask -TaskName $taskName -Action $action -Trigger $trigger `
        -Settings $settings -Description $description -Force | Out-Null
} else {
    # Older hosts: schtasks has no "start when available", which only matters
    # if the machine was asleep; the wrapper skips a stale run anyway.
    schtasks.exe /Create /F /TN $taskName /SC WEEKLY /D MON,TUE,WED,THU,FRI `
        /ST $At /TR "powershell.exe $arguments" | Out-Null
}

$info = Get-ScheduledTaskInfo -TaskName $taskName
Write-Output "registered: $taskName"
Write-Output "  next run : $($info.NextRunTime)"
Write-Output "  last     : exit $($info.LastTaskResult)"
Write-Output "  log      : $(Join-Path $root 'reports\intraday')"
Write-Output ""
Write-Output "Verify now: powershell -NoProfile -ExecutionPolicy Bypass -File `"$wrapper`" -IgnoreWindow"
