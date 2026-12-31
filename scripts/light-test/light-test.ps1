# The first test of real lights with the new app. Start it with "Light test.cmd".
# It stops today's app and its service, starts OpenRGB and the preview, and puts everything back on Enter, after 30
# minutes, after a fault, and when its window is closed. The service stays set to start with Windows, so a restart of
# the PC is always a way back too.
# Plain ASCII, and nothing newer than Windows PowerShell 5.1: that one is on every PC.
param([switch]$Go, [int]$Watch)
$ErrorActionPreference = 'Stop'
$minutes = 30
$here = $PSScriptRoot
$preview = Join-Path $here 'ControlSpawn-Preview.exe'
$newCore = Join-Path $here 'controlspawn-core.exe'

function Say([string]$Text, [string]$Color = 'Gray') { Write-Host $Text -ForegroundColor $Color }

function Read-Answer([string]$Question) { Say $Question 'Cyan'; return [Console]::In.ReadLine() }

function Stop-Here([string]$Text) {
    Say $Text 'Yellow'
    $null = Read-Answer 'Press Enter to close this window.'
    exit 1
}

# By the full path: never another program that only has the same name.
function Find-Program([string]$Path) {
    return @(Get-Process -Name ([IO.Path]::GetFileNameWithoutExtension($Path)) -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq $Path })
}

function Stop-Program([string]$Path) {
    foreach ($program in Find-Program $Path) {
        Stop-Process -Id $program.Id -Force -ErrorAction SilentlyContinue
        $null = $program.WaitForExit(10000)
    }
}

function Test-Port { return @(Get-NetTCPConnection -LocalPort 6742 -State Listen -ErrorAction SilentlyContinue).Count -gt 0 }

# How many lights today's app has for each connector, in their order. Only these numbers are read out of its settings.
function Get-Connectors {
    try {
        $settings = Get-Content (Join-Path $env:ProgramData 'Control Spawn\settings.json') -Raw | ConvertFrom-Json
        foreach ($device in $settings.ZoneSizes.PSObject.Properties) {
            foreach ($zone in $device.Value.PSObject.Properties | Sort-Object { [int]$_.Name }) { if ($zone.Value -gt 0) { $zone.Value } }
        }
    } catch { }
}

function Start-Today {
    for ($second = 0; $second -lt 120; $second++) {
        $status = (Get-Service ControlSpawn).Status
        if ($status -eq 'Running') { return $true }
        if ($status -eq 'Stopped' -and $second % 10 -eq 0) { try { Start-Service ControlSpawn } catch { Say "It did not start yet: $_" 'Yellow' } }
        Start-Sleep 1
    }
    return $false
}

# May run twice, and does nothing once today's service runs.
function Restore-Today {
    if ((Get-Service ControlSpawn).Status -eq 'Running') { return $true }
    # The new window first, so that two apps never set the lights at once.
    foreach ($window in Find-Program $preview) {
        if ($window.CloseMainWindow()) { $null = $window.WaitForExit(3000) }
    }
    Stop-Program $preview
    Stop-Program $newCore
    Stop-Program $openRgb
    return Start-Today
}

$service = Get-CimInstance Win32_Service -Filter "Name='ControlSpawn'"
if (!$service) { Stop-Here 'Control Spawn is not installed on this PC, so there is nothing to test here. Nothing was changed.' }
$installed = Split-Path (Split-Path $service.PathName.Trim('"'))
$openRgb = Join-Path $installed 'openrgb\OpenRGB.exe'
$today = Join-Path $installed 'app\ControlSpawn.exe'

# A second, hidden copy waits for the first one to end. A window that is closed by its X can't clean up after itself.
if ($Watch) {
    $first = Get-Process -Id $Watch -ErrorAction SilentlyContinue
    if ($first) { $first.WaitForExit() }
    if (Restore-Today) { exit 0 } else { exit 1 }
}

if (!$Go) {
    Say 'Light test for the new Control Spawn' 'White'
    Say ''
    Say 'This is what happens:'
    Say '  1. Windows asks once for permission.'
    Say '  2. Today''s app closes and its service stops. Your BIOS runs the fans until the end of the test.'
    Say '  3. OpenRGB and the new window start. You try the colours.'
    Say '  4. You press Enter here. Everything goes back to today''s app.'
    Say ''
    Say "Nothing is installed. It goes back by itself after $minutes minutes, or when you close this window."
    Say 'If you ever get stuck, choose Restart in Windows (not Shut down). Today''s app then starts as always.'
    Say 'Please do not play a game or do heavy work during the test.'
    $null = Read-Answer 'Press Enter to begin, or close this window to stop.'
}

foreach ($file in $preview, $newCore, $openRgb) {
    if (!(Test-Path -LiteralPath $file)) { Stop-Here "This file is missing: $file. Nothing was changed." }
}
if ($service.State -ne 'Running') {
    Stop-Here 'Today''s service is not running, so this test does not begin. Restart the PC and try again. Nothing was changed.'
}
if ($service.StartMode -ne 'Auto') {
    Stop-Here 'Today''s service does not start with Windows, so a restart would not bring it back. Nothing was changed.'
}

$me = [Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()
if (!$me.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
    try { Start-Process powershell -Verb RunAs -ArgumentList "-NoProfile -ExecutionPolicy Bypass -File `"$PSCommandPath`" -Go" }
    catch { Stop-Here 'Windows gave no permission. Nothing was changed.' }
    exit 0
}

$back = $false
$wasOpen = (Find-Program $today).Count -gt 0
try {
    Start-Process powershell -WindowStyle Hidden -ArgumentList "-NoProfile -ExecutionPolicy Bypass -File `"$PSCommandPath`" -Watch $PID"
    Say ''
    Say 'Closing today''s app and stopping its service...'
    Stop-Program $today
    # A normal stop gives the fans back to the BIOS. Never end this service by force.
    $running = Get-Service ControlSpawn
    $running.Stop()
    $running.WaitForStatus('Stopped', [TimeSpan]::FromSeconds(90))
    Say 'Stopped. Now your BIOS runs the fans, so they may sound different.'
    Start-Sleep 10
    $answer = Read-Answer 'Look into the case. Do the pump and all fans still turn? Type y or n, and press Enter.'
    if ("$answer".Trim() -notmatch '^(y|yes)$') { throw 'You did not answer with y, so the test ends here.' }

    # Today's service leaves its OpenRGB running, and Windows hides that one from the new app.
    Stop-Program $openRgb
    for ($second = 0; (Test-Port) -and $second -lt 10; $second++) { Start-Sleep 1 }
    if (Test-Port) { throw 'Another OpenRGB is already running. Close it, and start this test again.' }
    Say 'Starting OpenRGB. It takes a while to find your lights...'
    $lights = Start-Process $openRgb -ArgumentList '--server', '--noautoconnect' -WorkingDirectory (Split-Path $openRgb) -WindowStyle Minimized -PassThru
    for ($second = 0; !(Test-Port); $second++) {
        if ($lights.HasExited) { throw 'OpenRGB closed by itself.' }
        if ($second -ge 90) { throw 'OpenRGB did not get ready in 90 seconds.' }
        Start-Sleep 1
    }
    # Through Explorer, so the new window runs as you and not as an administrator.
    Start-Process explorer.exe -ArgumentList "`"$preview`""
    for ($second = 0; !(Find-Program $preview) -and $second -lt 20; $second++) { Start-Sleep 1 }
    if (!(Find-Program $preview)) { Say 'The new window did not open. Please open ControlSpawn-Preview.exe yourself.' 'Yellow' }

    Say ''
    Say 'Ready. Go to Lighting in the new window.' 'Green'
    $connectors = @(Get-Connectors)
    if ($connectors) { Say "If it asks 'How many lights?', today's app uses these numbers, in the order of the connectors: $($connectors -join ', ')." }
    Say 'Leave today''s app closed, and do not change anything in OpenRGB itself.'
    Say 'If a fan stops, or the PC gets hot or loud, press Enter here at once.' 'Yellow'
    Say 'Press Enter here when you are done.' 'Cyan'
    if ([Console]::IsInputRedirected) { $null = [Console]::In.ReadLine() }
    else {
        # Keys typed before now don't count.
        while ([Console]::KeyAvailable) { $null = [Console]::ReadKey($true) }
        $end = [Diagnostics.Stopwatch]::StartNew()
        while ($end.Elapsed.TotalMinutes -lt $minutes) {
            if ([Console]::KeyAvailable -and [Console]::ReadKey($true).Key -eq 'Enter') { break }
            Start-Sleep -Milliseconds 100
        }
    }
}
catch { Say "$_" 'Yellow' }
finally {
    Say ''
    Say 'Putting everything back...'
    try { $back = Restore-Today } catch { Say "$_" 'Yellow' }
}

if (!$back) { Stop-Here 'Today''s service did not start again. Please restart the PC now (Restart, not Shut down). It starts with Windows.' }
Say 'Today''s service runs again.' 'Green'
if ($wasOpen) { Start-Process explorer.exe -ArgumentList "`"$today`"" }
Say 'Please look in today''s app: does it show your fan speeds again, and are your lights back?'
$null = Read-Answer 'Press Enter to close this window.'
