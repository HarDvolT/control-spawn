# The first test of real lights with the new app. Start it with "Light test.cmd".
# It stops today's app and its service, starts OpenRGB and the preview, and puts everything back on Enter, after 30
# minutes, after a fault, and when its window is closed or stands still. The service stays set to start with Windows,
# so a restart of the PC is always a way back too. What happened is written to light-test-report beside this file.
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

# Also kept for the report, also when the hidden second copy has to write it.
function Note([string]$Text, [string]$Color = 'Gray') {
    Say $Text $Color
    try { Add-Content -LiteralPath "$own\asked.txt" -Value $Text -Encoding UTF8 } catch { }
}

# What is typed is read in the background, so that Enter counts during every wait. No other part may use the name
# "typing": at the top level that is the same variable, and Enter would do nothing.
$keyboard = New-Object IO.StreamReader ([Console]::OpenStandardInput())
$script:typing = $null
function Read-Typed {
    if (!$script:typing) { $script:typing = $keyboard.ReadLineAsync() }
    if (!$script:typing.IsCompleted) { return $null }
    $typed = "$($script:typing.Result)".Trim()
    $script:typing = $null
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

# What follows asks OpenRGB what it found, over its own port. Only questions go out: messages 40, 50, 0 and 1.
# Numbers are little-endian, as BitConverter and BinaryReader read them on every Windows PC.

# Enter and the time limit end the test also here. "ending" tells them apart from an answer that can't be read.
function Assert-Going {
    $script:ending = $true
    if ($null -ne (Read-Typed)) { throw 'You pressed Enter, so the test ends here.' }
    Assert-Time
    $script:ending = $false
}

function Send-Question($Socket, [uint32]$Device, [uint32]$Id, [byte[]]$Data) {
    [byte[]]$message = [Text.Encoding]::ASCII.GetBytes('ORGB') + [BitConverter]::GetBytes($Device) + [BitConverter]::GetBytes($Id) + [BitConverter]::GetBytes([uint32]$Data.Length) + $Data
    $null = $Socket.Send($message)
}

# So many bytes, or nothing when none came in time. No more than 16 MB in all.
function Read-Bytes($Socket, [long]$Count, [DateTime]$Until) {
    if ($Count -gt 16MB - $script:received) { throw 'It says too much.' }
    $bytes = New-Object byte[] $Count
    $got = 0
    while ($got -lt $Count) {
        Assert-Going
        if ([DateTime]::UtcNow -ge $Until) {
            if ($got) { throw 'It stopped in the middle of an answer.' }
            return $null
        }
        if (!$Socket.Poll(100000, [Net.Sockets.SelectMode]::SelectRead)) { continue }
        $more = $Socket.Receive($bytes, $got, $Count - $got, [Net.Sockets.SocketFlags]::None)
        if (!$more) { throw 'It hung up.' }
        $got += $more
    }
    $script:received += $Count
    return , $bytes
}

# The answer to one question, or nothing when it did not come in time. What else OpenRGB says is passed over.
function Get-Answer($Socket, [uint32]$Id, [uint32]$Device, [DateTime]$Until) {
    while ($true) {
        $head = Read-Bytes $Socket 16 $Until
        if ($null -eq $head) { return $null }
        if ([Text.Encoding]::ASCII.GetString($head, 0, 4) -ne 'ORGB') { throw 'That is not OpenRGB.' }
        $size = [BitConverter]::ToUInt32($head, 12)
        $data = New-Object byte[] 0
        if ($size) {
            $data = Read-Bytes $Socket $size $Until
            if ($null -eq $data) { throw 'It stopped in the middle of an answer.' }
        }
        if ([BitConverter]::ToUInt32($head, 8) -eq $Id -and [BitConverter]::ToUInt32($head, 4) -eq $Device) { return , $data }
    }
}

function Read-Text($Reader) {
    $length = $Reader.ReadUInt16()
    $bytes = $Reader.ReadBytes($length)
    if (!$length -or $bytes.Length -ne $length) { throw 'A text is cut off.' }
    return [Text.Encoding]::UTF8.GetString($bytes, 0, $length - 1)
}

function Skip-Bytes($Reader, [int]$Count) { if ($Reader.ReadBytes($Count).Length -ne $Count) { throw 'An answer is cut off.' } }

# One line without an address, and not a long one.
function Get-Plain([string]$Text) {
    $plain = ($Text -replace '[\x00-\x1F\x7F]', ' ' -replace '\d{1,3}(\.\d{1,3}){3}', '...').Trim()
    if ($plain.Length -gt 80) { $plain = $plain.Substring(0, 80) }
    return $plain
}

# The kind and name of one part, and the lights of each zone. Its serial number and its place are passed over.
function Read-Part([byte[]]$Data, [uint32]$Version) {
    $kinds = 'Motherboard', 'RAM', 'GPU', 'Cooler', 'LED strip', 'Keyboard', 'Mouse', 'Mousemat', 'Headset', 'Headset stand', 'Gamepad', 'Light', 'Speaker', 'Virtual', 'Storage', 'Case', 'Microphone', 'Accessory', 'Keypad'
    $reader = New-Object IO.BinaryReader (New-Object IO.MemoryStream (, $Data))
    $null = $reader.ReadUInt32()
    $number = $reader.ReadInt32()
    $kind = 'Other'
    if ($number -ge 0 -and $number -lt $kinds.Count) { $kind = $kinds[$number] }
    $name = Get-Plain (Read-Text $reader)
    if ($Version -ge 1) { $null = Read-Text $reader }
    # Description, version, serial number and place.
    foreach ($passed in 1..4) { $null = Read-Text $reader }
    $modes = $reader.ReadUInt16()
    $null = $reader.ReadInt32()
    $fields = 9
    if ($Version -ge 3) { $fields = 12 }
    for ($mode = 0; $mode -lt $modes; $mode++) {
        $null = Read-Text $reader
        Skip-Bytes $reader (4 * $fields)
        Skip-Bytes $reader (4 * $reader.ReadUInt16())
    }
    $count = $reader.ReadUInt16()
    $zones = @(for ($zone = 0; $zone -lt $count; $zone++) {
            $called = Get-Plain (Read-Text $reader)
            # Its kind, and the fewest and most lights.
            Skip-Bytes $reader 12
            $lights = $reader.ReadUInt32()
            Skip-Bytes $reader $reader.ReadUInt16()
            "$called = $lights"
        })
    return "  $kind, $($name): $($zones -join ', ')"
}

# Asks until the number of parts stays the same for 3 seconds, for 40 seconds at most. None can mean "still looking", so
# that is asked until the end. Gives nothing when OpenRGB can't be asked.
function Ask-Lights($Lights) {
    $script:ending = $false
    $script:received = 0
    $client = New-Object Net.Sockets.TcpClient
    try {
        $until = [DateTime]::UtcNow.AddSeconds(40)
        # The time for one answer.
        $soon = { $at = [DateTime]::UtcNow.AddSeconds(3); if ($at -gt $until) { $at = $until }; $at }
        if (!$client.ConnectAsync('127.0.0.1', 6742).Wait(3000)) { throw 'It does not answer.' }
        $socket = $client.Client
        $socket.SendTimeout = 2000
        Send-Question $socket 0 40 ([BitConverter]::GetBytes([uint32]3))
        $answer = Get-Answer $socket 40 0 (& $soon)
        if ($null -eq $answer) { throw 'It does not answer.' }
        $version = [BitConverter]::ToUInt32($answer, 0)
        if ($version -gt 3) { $version = [uint32]3 }
        Send-Question $socket 0 50 ([Text.Encoding]::ASCII.GetBytes("Control Spawn light test`0"))
        $devices = $null
        $since = [Diagnostics.Stopwatch]::StartNew()
        while ([DateTime]::UtcNow -lt $until -and !$Lights.HasExited) {
            Send-Question $socket 0 0 @()
            $answer = Get-Answer $socket 0 0 (& $soon)
            if ($null -ne $answer) {
                $now = [BitConverter]::ToUInt32($answer, 0)
                if ($now -gt 256) { throw 'It names too many parts.' }
                if ($now -ne $devices) {
                    $devices = $now
                    $since.Restart()
                } elseif ($devices -and $since.Elapsed.TotalSeconds -ge 3) {
                    $lines = @(for ($device = 0; $device -lt $devices; $device++) {
                            Send-Question $socket $device 1 ([BitConverter]::GetBytes($version))
                            $data = Get-Answer $socket 1 $device (& $soon)
                            # It is still setting that one up. Ask again for all of them.
                            if ($null -eq $data) { break }
                            Read-Part $data $version
                        })
                    if ($lines.Count -eq $devices) { return @{ Devices = $devices; Lines = $lines } }
                }
            }
            foreach ($tenth in 1..5) { Assert-Going; Start-Sleep -Milliseconds 100 }
        }
        if ($null -ne $devices) { return @{ Devices = $devices; Lines = @() } }
    } catch {
        if ($script:ending) { throw }
        Note "OpenRGB's answer could not be read: $($_.Exception.Message)" 'Yellow'
    } finally { $client.Close() }
    return $null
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

# The local data folder of whoever sits at the PC, who may not be the administrator that this script runs as.
function Get-UserData {
    try {
        $session = (Get-Process -Id $PID).SessionId
        $shell = @(Get-CimInstance Win32_Process -Filter "Name='explorer.exe' AND SessionId=$session" -OperationTimeoutSec 3)[0]
        $sid = (Invoke-CimMethod -InputObject $shell -MethodName GetOwnerSid -OperationTimeoutSec 3).Sid
        $list = 'HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion\ProfileList'
        return (Get-ItemProperty "$list\$sid").ProfileImagePath + '\AppData\Local'
    } catch { return $env:LOCALAPPDATA }
}

# The lines of a file, 1 MB at most, and never through a link: this runs as an administrator.
function Read-Lines([string]$Path) {
    if ((Get-Item -LiteralPath $Path -Force).LinkType) { return }
    $open = New-Object IO.FileStream($Path, 'Open', 'Read', 'ReadWrite')
    try {
        $bytes = New-Object byte[] ([Math]::Min(1MB, $open.Length))
        $count = $open.Read($bytes, 0, $bytes.Length)
    } finally { $open.Close() }
    return [Text.Encoding]::UTF8.GetString($bytes, 0, $count) -split "`r?`n"
}

# One file with what is known about this test. It stays on the PC. Only the first Restore-Today finds what to write.
function Save-Report {
    if (!(Test-Path -LiteralPath "$own\asked.txt")) { return }
    $began = (Get-Item -LiteralPath "$own\asked.txt").CreationTimeUtc
    $lines = @('What the test itself saw. What it asked OpenRGB comes first and counts most.', '')
    $lines += @(Get-Content -LiteralPath "$own\asked.txt" -Encoding UTF8) -replace '\\Users\\[^\\]+', '\Users\...'

    $lines += '', 'What Control Spawn''s core noted:'
    try {
        $words = Join-Path (Get-UserData) 'Control Spawn\core\last-words.txt'
        if ((Test-Path -LiteralPath $words) -and (Get-Item -LiteralPath $words).LastWriteTimeUtc -ge $began) { $lines += @(Read-Lines $words) }
        else { $lines += 'It noted nothing during this test.' }
    } catch { $lines += 'It could not be read.' }

    $lines += '', 'OpenRGB''s own log. It can be cut short, so it may say less than what is above.'
    try {
        $log = $null
        if (Test-Path -LiteralPath "$own\openrgb.txt") {
            $log = Get-ChildItem -LiteralPath "$own\openrgb\logs", "$env:APPDATA\OpenRGB\logs" -File -ErrorAction SilentlyContinue |
                Where-Object { $_.LastWriteTimeUtc -ge $began } | Sort-Object LastWriteTimeUtc | Select-Object -Last 1
        }
        if ($log) {
            # Left out: what has a path, a serial number or a device's address, or may be one of them.
            $private = 'serial|S/N|path|location|\\|[A-Z]:/|/dev/|\bHID|VID_|[0-9A-F]{4}:[0-9A-F]{4}|\d{1,3}(\.\d{1,3}){3}|([0-9A-F]{2}[:-]){5}|\d{12}|\b(?=\w*\d)(?=\w*[A-Z])[A-Z0-9]{8,}\b'
            $all = @(Read-Lines $log.FullName)
            $kept = @($all | Where-Object { $_ -notmatch $private })
            $lines += $kept
            $lines += "($($all.Count - $kept.Count) lines that may name a path, a serial number or an address were left out.)"
        } else { $lines += 'It wrote none.' }
    } catch { $lines += 'It could not be read.' }

    $folder = Join-Path $From 'light-test-report'
    if ((Get-Item -LiteralPath $folder -Force -ErrorAction SilentlyContinue).LinkType) { return }
    $null = New-Item -ItemType Directory $folder -Force
    # Removed first, so that a link in its place is not written through.
    Remove-Item -LiteralPath "$folder\report.txt" -Force -ErrorAction SilentlyContinue
    [IO.File]::WriteAllLines("$folder\report.txt", [string[]]$lines)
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
            if ($lights -and $lights.Path -eq $openRgb) {
                # Asked first, so that it can finish its log. By force after 3 seconds, or at once without a window.
                $closed = $false
                try { $closed = $lights.CloseMainWindow() -and $lights.WaitForExit(3000) } catch { }
                if (!$closed) { Stop-Process -Id $lights.Id -Force; $null = $lights.WaitForExit(10000) }
            }
        }
    } catch { Say "$_" 'Yellow' }
    try { Save-Report } catch { Say "No report could be written: $_" 'Yellow' }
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
    Say "What happens is noted in $From\light-test-report\report.txt. It stays on this PC."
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
    # An older report must not pass for this one.
    Remove-Item -LiteralPath "$From\light-test-report\report.txt" -Force -ErrorAction SilentlyContinue
    if (Test-Path -LiteralPath $own) { Remove-Item -LiteralPath $own -Recurse -Force }
    $null = New-Item -ItemType Directory $own
    Set-Content -LiteralPath "$own\asked.txt" "The test began $([DateTime]::UtcNow.ToString('yyyy-MM-dd HH:mm')) UTC." -Encoding UTF8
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
    Say 'Asking OpenRGB what it found. This can take up to 40 seconds...'
    Say 'Lines that say "PawnIO module initialization aborted" do no harm.'
    $found = Ask-Lights $lights
    if ($lights.HasExited) { throw 'OpenRGB closed by itself.' }
    if ($second.HasExited) { throw 'The helper that puts everything back is gone, so the test ends here.' }
    if (!$found) { Note 'OpenRGB could not be asked what it found. The test goes on.' 'Yellow' }
    elseif (!$found.Devices) { throw 'OpenRGB found no lights, so the test ends here. Please pass on the report named below.' }
    elseif (!$found.Lines) { Note "OpenRGB found $($found.Devices) parts with lights, but was still busy with them." 'Yellow' }
    else {
        Note "OpenRGB found $($found.Devices) parts with lights. Behind each zone is its number of lights:"
        foreach ($part in $found.Lines) { Note $part }
    }
    # Through Explorer, so the new window runs as you and not as an administrator.
    Start-Process explorer.exe -ArgumentList "`"$preview`""
    Say 'Opening the new window. If Windows warns about it, choose "More info" and then "Run anyway".'
    if (!(Wait-For 30 { Find-Program $preview })) { Say 'The new window did not open. Please open ControlSpawn-Preview.exe yourself.' 'Yellow' }

    Say ''
    Say 'Ready. Go to Lighting in the new window.' 'Green'
    $connectors = @(Get-Connectors)
    if ($connectors) {
        # 120 is what "Light up to 120" set, and nobody lowered it: it is no count.
        $shown = @($connectors | ForEach-Object { if ($_ -eq 120) { 'not counted' } else { $_ } })
        Say "If it asks 'How many lights?', today's app has these numbers, in the order of the connectors: $($shown -join ', ')."
        if ($connectors -contains 120) {
            Say '"Not counted" means that today''s app has 120 there, which nobody counted.'
            Say 'With the pump and radiator fans on the first and the case fans on the second, as on the owner''s PC: type 48 and 36.'
        }
    }
    Say 'Leave today''s app closed, and do not change anything in OpenRGB itself.'
    Say 'If a fan stops, or the PC gets hot or loud, press Enter here at once. If nothing happens, press it once more.' 'Yellow'
    Say 'Press Enter here when you are done.' 'Cyan'
    if (Wait-For $Limit { $lights.HasExited -or $second.HasExited }) { throw 'OpenRGB or the helper closed by itself, so the test ends here.' }
}
catch { Note "$_" 'Yellow' }
finally {
    Say ''
    Say 'Putting everything back...'
    try { $back = Restore-Today } catch { Say "$_" 'Yellow' }
    if (Test-Path -LiteralPath "$From\light-test-report\report.txt") {
        Say "A report of this test is here: $From\light-test-report\report.txt"
        Say 'It stays on this PC. If something was wrong with the lights, pass it on.'
    }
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
