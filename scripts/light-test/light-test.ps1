# The first test of real lights with the new app. Start it with "Light test.cmd".
# It stops today's app and its service, starts OpenRGB and the preview, and puts everything back on Enter, after 30
# minutes, after a fault, and when its window is closed or stands still. The service stays set to start with Windows,
# so a restart of the PC is always a way back too.
# Plain ASCII, and nothing newer than Windows PowerShell 5.1: that one is on every PC.
# -Watch and -From are for the hidden second copy, -Limit (in seconds) also for the test on GitHub.
param([switch]$Go, [int]$Watch, [string]$From, [int]$Limit = 1800)
$ErrorActionPreference = 'Stop'
# As an administrator nothing may be loaded from the user's own folders.
$env:PSModulePath = "$PSHOME\Modules"
if (!$From) { $From = $PSScriptRoot.TrimEnd('\') }
$powershell = "$PSHOME\powershell.exe"
$preview = Join-Path $From 'ControlSpawn-Preview.exe'
$newCore = Join-Path $From 'controlspawn-core.exe'

function Say([string]$Text, [string]$Color = 'Gray') { Write-Host $Text -ForegroundColor $Color }

# What is typed is read in the background, so that Enter counts during every wait.
$keyboard = New-Object IO.StreamReader ([Console]::OpenStandardInput())
$script:line = $null
function Read-Typed {
    if (!$script:line) { $script:line = $keyboard.ReadLineAsync() }
    if (!$script:line.IsCompleted) { return $null }
    $typed = "$($script:line.Result)".Trim()
    $script:line = $null
    return $typed
}

function Stop-Here([string]$Text) {
    Say $Text 'Yellow'
    Say 'Press Enter to close this window.' 'Cyan'
    while ($null -eq (Read-Typed)) { Start-Sleep -Milliseconds 100 }
    exit 1
}

$clock = New-Object Diagnostics.Stopwatch
function Assert-Time { if ($clock.Elapsed.TotalSeconds -ge $Limit) { throw 'The time is up, so the test ends here.' } }

# True as soon as it is ready, false after so many seconds. Enter ends the test.
function Wait-For([int]$Seconds, [scriptblock]$Ready) {
    $wait = [Diagnostics.Stopwatch]::StartNew()
    while ($true) {
        if ($null -ne (Read-Typed)) { throw 'You pressed Enter, so the test ends here.' }
        Assert-Time
        if (& $Ready) { return $true }
        if ($wait.Elapsed.TotalSeconds -ge $Seconds) { return $false }
        Start-Sleep -Milliseconds 250
    }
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

# OpenRGB gets settings of its own: an old profile of the user could set modes, also on the memory. Only what is
# switched off in its search for devices stays off, whether for today's service (which runs as SYSTEM) or for the user.
function Write-LightSettings([string]$Folder) {
    Add-Type -AssemblyName System.Web.Extensions
    # Not ConvertFrom-Json: that one gives up on names that differ only in capitals.
    $json = New-Object Web.Script.Serialization.JavaScriptSerializer
    $json.MaxJsonLength = [int]::MaxValue
    $off = @{}
    foreach ($roaming in "$env:SystemRoot\System32\config\systemprofile\AppData\Roaming", $env:APPDATA) {
        $file = "$roaming\OpenRGB\OpenRGB.json"
        if (!(Test-Path -LiteralPath $file)) { continue }
        try {
            $settings = $json.DeserializeObject([IO.File]::ReadAllText($file))
            if (!$settings.ContainsKey('Detectors') -or !$settings['Detectors'].ContainsKey('detectors')) { continue }
            foreach ($one in $settings['Detectors']['detectors'].GetEnumerator()) { if ($one.Value -eq $false) { $off[$json.Serialize([string]$one.Key)] = $true } }
        } catch { throw "The settings of OpenRGB can't be read, so the test ends here: $file" }
    }
    $lines = @($off.Keys | Sort-Object | ForEach-Object { "${_}: false" })
    [IO.File]::WriteAllText("$Folder\OpenRGB.json", "{ `"Detectors`": { `"detectors`": { $($lines -join ', ') } } }")
    if ($lines) { Say "Switched off in OpenRGB's search for devices, and it stays off: $($lines.Count)." }
}

function Start-Today {
    for ($second = 0; $second -lt 120; $second++) {
        try {
            $status = (Get-Service ControlSpawn).Status
            if ($status -eq 'Running') { return $true }
            if ($status -eq 'Stopped' -and $second % 10 -eq 0) { Start-Service ControlSpawn }
        } catch { Say "It did not start yet: $_" 'Yellow' }
        Start-Sleep 1
    }
    return $false
}

# May run twice. Each step stands by itself: whatever goes wrong, today's service is started.
function Restore-Today {
    # The new window first, so that two apps never set the lights at once.
    try { foreach ($window in Find-Program $preview) { if ($window.CloseMainWindow()) { $null = $window.WaitForExit(3000) } } } catch { Say "$_" 'Yellow' }
    foreach ($program in $preview, $newCore) { try { Stop-Program $program } catch { Say "$_" 'Yellow' } }
    # By its number: once today's service runs, it has an OpenRGB of its own from the same file.
    try {
        if (Test-Path -LiteralPath "$own\openrgb.txt") {
            $lights = Get-Process -Id ([int](Get-Content -LiteralPath "$own\openrgb.txt")) -ErrorAction SilentlyContinue
            if ($lights -and $lights.Path -eq $openRgb) { Stop-Process -Id $lights.Id -Force; $null = $lights.WaitForExit(10000) }
        }
    } catch { Say "$_" 'Yellow' }
    try { if (Test-Path -LiteralPath $own) { Remove-Item -LiteralPath $own -Recurse -Force } } catch { Say "$_" 'Yellow' }
    return Start-Today
}

$service = Get-CimInstance Win32_Service -Filter "Name='ControlSpawn'"
if (!$service) { Stop-Here 'Control Spawn is not installed on this PC, so there is nothing to test here. Nothing was changed.' }
$installed = Split-Path (Split-Path $service.PathName.Trim('"'))
$openRgb = Join-Path $installed 'openrgb\OpenRGB.exe'
$today = Join-Path $installed 'app\ControlSpawn.exe'
# For this test only. In Program Files, where only administrators can change something.
$own = Join-Path $installed 'light-test'

# The hidden second copy waits for the first one to end. A window that is closed by its X can't clean up after itself,
# and one in which somebody marks text with the mouse stands still.
if ($Watch) {
    $first = Get-Process -Id $Watch -ErrorAction SilentlyContinue
    if ($first) {
        Set-Content -LiteralPath "$own\watching.txt" $PID
        if (!$first.WaitForExit($Limit * 1000)) { Stop-Process -Id $first.Id -Force -ErrorAction SilentlyContinue }
    }
    if (Restore-Today) { exit 0 } else { exit 1 }
}

if (!$Go) {
    Say 'Light test for the new Control Spawn' 'White'
    Say ''
    Say 'This is what happens:'
    Say '  1. Windows asks once for permission, for "Windows PowerShell". That is this script.'
    Say '  2. Today''s app closes and its service stops. Then your BIOS runs the fans, as it does before Windows starts.'
    Say '  3. OpenRGB and the new window start. You try the colours.'
    Say '  4. You press Enter. Everything goes back to today''s app.'
    Say ''
    Say "Nothing is installed. It goes back by itself after $([int]($Limit / 60)) minutes, or when you close the window."
    Say 'If you ever get stuck, choose Restart in Windows (not Shut down). Today''s app then starts as always.'
    Say 'Please do not play a game or do heavy work during the test.'
    Say 'Press Enter to begin, or close this window to stop.' 'Cyan'
    while ($null -eq (Read-Typed)) { Start-Sleep -Milliseconds 100 }
}

if (!$installed.StartsWith([Environment]::GetFolderPath('ProgramFiles') + '\', 'OrdinalIgnoreCase')) {
    Stop-Here 'Control Spawn is not installed in Program Files, so this test does not begin. Nothing was changed.'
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
    try { Start-Process $powershell -Verb RunAs -ArgumentList "-NoProfile -ExecutionPolicy Bypass -File `"$PSCommandPath`" -Go" }
    catch { Stop-Here 'Windows gave no permission. Nothing was changed.' }
    exit 0
}

$back = $false
$second = $null
$wasOpen = [bool](Find-Program $today)
$clock.Start()
try {
    Say ''
    Say 'From now on, Enter ends the test at any moment and puts everything back.' 'Cyan'
    if (Test-Path -LiteralPath $own) { Remove-Item -LiteralPath $own -Recurse -Force }
    $null = New-Item -ItemType Directory $own
    New-Item -ItemType Directory "$own\openrgb" | Out-Null
    Write-LightSettings "$own\openrgb"
    # The text that runs right now, not the file: another program could have changed that one since.
    [IO.File]::WriteAllText("$own\light-test.ps1", $MyInvocation.MyCommand.ScriptContents)
    $second = Start-Process $powershell -WindowStyle Hidden -PassThru -ArgumentList "-NoProfile -ExecutionPolicy Bypass -File `"$own\light-test.ps1`" -Watch $PID -From `"$From`" -Limit $($Limit + [Math]::Min(300, $Limit))"
    if (!(Wait-For 30 { $second.HasExited -or (Test-Path -LiteralPath "$own\watching.txt") }) -or $second.HasExited) {
        throw 'The helper that puts everything back did not start, so the test ends here.'
    }

    Say 'Closing today''s app and stopping its service...'
    Stop-Program $today
    # A normal stop gives the fans back to the BIOS. Never end this service by force.
    (Get-Service ControlSpawn).Stop()
    if (!(Wait-For 90 { (Get-Service ControlSpawn).Status -eq 'Stopped' })) { throw 'Today''s service did not stop.' }
    Say 'Stopped. Now your BIOS runs the fans, so they may sound different.'
    $null = Wait-For 10 { $second.HasExited }
    Say 'Look into the case. Do these turn: the three fans on the radiator, the small fan on the pump, and the case fans at the front and back?'
    Say 'The fans of the graphics card may stand still. That is normal.'
    Say 'Type y or n, and press Enter.' 'Cyan'
    while ($null -eq ($answer = Read-Typed)) { Assert-Time; Start-Sleep -Milliseconds 100 }
    if ($answer -notmatch '^(y|yes)$') { throw 'You did not answer with y, so the test ends here.' }
    if ($second.HasExited) { throw 'The helper that puts everything back is gone, so the test ends here.' }

    # Today's service leaves its OpenRGB running, and Windows hides that one from the new app.
    Stop-Program $openRgb
    if (!(Wait-For 10 { !(Test-Port) })) { throw 'Another OpenRGB is already running. Close it, and start this test again.' }
    Say 'Starting OpenRGB. It takes a while to find your lights...'
    $lights = Start-Process $openRgb -ArgumentList '--server', '--noautoconnect', '--config', "`"$own\openrgb`"" -WorkingDirectory (Split-Path $openRgb) -WindowStyle Minimized -PassThru
    Set-Content -LiteralPath "$own\openrgb.txt" $lights.Id
    if (!(Wait-For 90 { $lights.HasExited -or (Test-Port) })) { throw 'OpenRGB did not get ready in 90 seconds.' }
    if ($lights.HasExited) { throw 'OpenRGB closed by itself.' }
    # Through Explorer, so the new window runs as you and not as an administrator.
    Start-Process explorer.exe -ArgumentList "`"$preview`""
    Say 'Opening the new window. If Windows warns about it, choose "More info" and then "Run anyway".'
    if (!(Wait-For 30 { Find-Program $preview })) { Say 'The new window did not open. Please open ControlSpawn-Preview.exe yourself.' 'Yellow' }

    Say ''
    Say 'Ready. Go to Lighting in the new window.' 'Green'
    $connectors = @(Get-Connectors)
    if ($connectors) { Say "If it asks 'How many lights?', today's app uses these numbers, in the order of the connectors: $($connectors -join ', ')." }
    Say 'Leave today''s app closed, and do not change anything in OpenRGB itself.'
    Say 'If a fan stops, or the PC gets hot or loud, press Enter here at once. If nothing happens, press it once more.' 'Yellow'
    Say 'Press Enter here when you are done.' 'Cyan'
    if (Wait-For $Limit { $lights.HasExited -or $second.HasExited }) { throw 'OpenRGB or the helper closed by itself, so the test ends here.' }
}
catch { Say "$_" 'Yellow' }
finally {
    Say ''
    Say 'Putting everything back...'
    try { $back = Restore-Today } catch { Say "$_" 'Yellow' }
}

# An Enter too many must not close the window before the next words are read.
for ($i = 0; $i -lt 5; $i++) { $null = Read-Typed; Start-Sleep -Milliseconds 200 }
if (!$back) { Stop-Here 'Today''s service did not start again. Please restart the PC now (Restart, not Shut down). It starts with Windows.' }
Say 'Today''s service runs again.' 'Green'
# Its work is done, and this window may stay open.
if ($second) { Stop-Process -Id $second.Id -Force -ErrorAction SilentlyContinue }
if ($wasOpen) { Start-Process explorer.exe -ArgumentList "`"$today`"" }
Say 'Please look in today''s app: does it show your fan speeds again, and are your lights back?'
Say 'Press Enter to close this window.' 'Cyan'
while ($null -eq (Read-Typed)) { Start-Sleep -Milliseconds 100 }
