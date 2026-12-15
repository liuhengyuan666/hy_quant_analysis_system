<#
.SYNOPSIS
    Register (or remove) the weekday 14:00 preflight that precedes the 14:35 check.

.DESCRIPTION
    A second OS task, separate from HY-Quant-IntradayCheck: it runs at 14:00,
    takes seconds, starts WorkBuddy if it is not running, verifies the binary is
    fresh / the calendar covers this year / today's 14:37 one-time relay is
    armed, and appends one ASCII line to reports/intraday/preflight.log.

    It does not compute anything and does not wait for 14:35 - the check keeps
    its own 14:35 trigger. Starting at 14:00 only buys the delivery leg (the
    relay needs the desktop app up) a 37-minute head start.

.EXAMPLE
    powershell -NoProfile -ExecutionPolicy Bypass -File scripts\install-intraday-preflight-task.ps1

.EXAMPLE
    powershell -NoProfile -ExecutionPolicy Bypass -File scripts\install-intraday-preflight-task.ps1 -Uninstall
#>
[CmdletBinding()]
param(
    [string]$At = "14:00",
    [switch]$Uninstall,
    [switch]$DryRun
)

$ErrorActionPreference = "Stop"
$taskName = "HY-Quant-IntradayPreflight"
$root = Split-Path -Parent (Split-Path -Parent $MyInvocation.MyCommand.Path)
$wrapper = Join-Path $root "scripts\intraday-preflight.ps1"

if (-not (Test-Path $wrapper)) {
    throw "wrapper script not found: $wrapper"
}

if ($Uninstall) {
    Unregister-ScheduledTask -TaskName $taskName -Confirm:$false
    Write-Output "removed scheduled task: $taskName"
    return
}

$arguments = '-NoProfile -ExecutionPolicy Bypass -WindowStyle Hidden -File "{0}"' -f $wrapper
$description = "Weekday $At preflight for the 14:35 intraday check: starts WorkBuddy if down, checks binary/calendar/armed 14:37 relay. Logs to reports/intraday/preflight.log."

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
        -ExecutionTimeLimit (New-TimeSpan -Minutes 5)
    Register-ScheduledTask -TaskName $taskName -Action $action -Trigger $trigger `
        -Settings $settings -Description $description -Force | Out-Null
} else {
    schtasks.exe /Create /F /TN $taskName /SC WEEKLY /D MON,TUE,WED,THU,FRI `
        /ST $At /TR "powershell.exe $arguments" | Out-Null
}

$info = Get-ScheduledTaskInfo -TaskName $taskName
Write-Output "registered: $taskName"
Write-Output "  next run : $($info.NextRunTime)"
Write-Output "  last     : exit $($info.LastTaskResult)"
Write-Output "  log      : $(Join-Path $root 'reports\intraday\preflight.log')"
