# Tries light-test.ps1 with a pretend service and a pretend OpenRGB. Only for GitHub's Windows machine: it adds a
# service called ControlSpawn and writes to Program Files. Give it the folder of the unpacked preview.
param([Parameter(Mandatory)][string]$Preview)
$ErrorActionPreference = 'Stop'
if (!$env:GITHUB_ACTIONS) { throw 'This runs on GitHub only.' }
if (Get-Service ControlSpawn -ErrorAction SilentlyContinue) { throw 'There is a real Control Spawn here.' }
$Preview = (Resolve-Path $Preview).Path
$script = Join-Path $Preview 'light-test.ps1'
$root = Join-Path $env:ProgramFiles 'Control Spawn'
$openRgb = Join-Path $root 'openrgb\OpenRGB.exe'
$data = Join-Path $env:ProgramData 'Control Spawn'
$heard = Join-Path $root 'openrgb\arguments.txt'
$slow = Join-Path $root 'openrgb\slow.txt'
$none = Join-Path $root 'openrgb\none.txt'
$ids = Join-Path $root 'openrgb\ids.txt'
$report = Join-Path $Preview 'light-test-report\report.txt'
$userData = Join-Path $env:LOCALAPPDATA 'Control Spawn'
$profiles = @("$env:SystemRoot\System32\config\systemprofile\AppData\Roaming\OpenRGB", "$env:APPDATA\OpenRGB")
foreach ($folder in 'service', 'openrgb', 'app') { New-Item -ItemType Directory (Join-Path $root $folder) | Out-Null }

# As the real one, it starts an OpenRGB as SYSTEM, and leaves it running when it stops.
Add-Type -OutputType ConsoleApplication -OutputAssembly (Join-Path $root 'service\ControlSpawn.Service.exe') -ReferencedAssemblies System.ServiceProcess -TypeDefinition @'
class Today : System.ServiceProcess.ServiceBase {
    static void Main() { Run(new Today { ServiceName = "ControlSpawn" }); }
    protected override void OnStart(string[] arguments) {
        string service = System.AppDomain.CurrentDomain.BaseDirectory.TrimEnd('\\');
        System.Diagnostics.Process.Start(System.IO.Path.Combine(System.IO.Path.GetDirectoryName(service), @"openrgb\OpenRGB.exe"), "today");
    }
    protected override void OnStop() { System.Threading.Thread.Sleep(2000); }
}
'@
# The pretend OpenRGB has no lights for 5 seconds and then three parts, and with none.txt never any. It writes a log as
# the real one does, and puts words where the core would.
Add-Type -OutputType ConsoleApplication -OutputAssembly $openRgb -TypeDefinition @'
using System;
using System.IO;
using System.Net.Sockets;
using System.Text;

class Lights {
    static string here = AppDomain.CurrentDomain.BaseDirectory;
    static System.Diagnostics.Stopwatch since;

    static void Main(string[] arguments) {
        if (arguments.Length == 4) {
            File.WriteAllText(here + "arguments.txt", string.Join("|", arguments) + "|" + File.ReadAllText(arguments[3] + @"\OpenRGB.json"));
            Directory.CreateDirectory(arguments[3] + @"\logs");
            File.WriteAllLines(arguments[3] + @"\logs\OpenRGB_made_up.log", new string[] {
                "PawnIO module initialization aborted (code=-2147023728)",
                "[HIDDetector] VID_0000 serial SERIAL-MADE-UP-1234",
                @"Opened \\?\hid#made-up" });
            string core = Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData) + @"\Control Spawn\core";
            Directory.CreateDirectory(core);
            File.AppendAllText(core + @"\last-words.txt", "PRETEND CORE WORDS\r\n");
            if (File.Exists(here + "slow.txt")) System.Threading.Thread.Sleep(60000);
        }
        TcpListener door = new TcpListener(System.Net.IPAddress.Loopback, 6742);
        try { door.Start(); } catch (SocketException) { return; }
        since = System.Diagnostics.Stopwatch.StartNew();
        while (true) {
            TcpClient client = door.AcceptTcpClient();
            System.Threading.Thread thread = new System.Threading.Thread(delegate() { Talk(client); });
            thread.IsBackground = true;
            thread.Start();
        }
    }

    static void Talk(TcpClient client) {
        try {
            BinaryReader reader = new BinaryReader(client.GetStream());
            string heard = "";
            bool script = false;
            while (true) {
                byte[] head = reader.ReadBytes(16);
                if (head.Length < 16) return;
                uint device = BitConverter.ToUInt32(head, 4), id = BitConverter.ToUInt32(head, 8);
                byte[] data = reader.ReadBytes(BitConverter.ToInt32(head, 12));
                heard += id + " ";
                if (id == 50) script = Encoding.ASCII.GetString(data).StartsWith("Control Spawn light test");
                if (script) File.WriteAllText(here + "ids.txt", heard);
                byte[] answer;
                if (id == 40) answer = BitConverter.GetBytes(3u);
                else if (id == 0) answer = BitConverter.GetBytes(since.Elapsed.TotalSeconds < 5 || File.Exists(here + "none.txt") ? 0u : 3u);
                else if (id == 1) answer = Part(device);
                else continue;
                MemoryStream message = new MemoryStream();
                BinaryWriter writer = new BinaryWriter(message);
                writer.Write(Encoding.ASCII.GetBytes("ORGB"));
                writer.Write(device);
                writer.Write(id);
                writer.Write(answer.Length);
                writer.Write(answer);
                client.GetStream().Write(message.ToArray(), 0, (int)message.Length);
            }
        } catch (Exception) { } // a thread that throws would end the whole pretend
    }

    static void Text(BinaryWriter writer, string text) {
        writer.Write((ushort)(text.Length + 1));
        writer.Write(Encoding.ASCII.GetBytes(text));
        writer.Write((byte)0);
    }

    static void Zone(BinaryWriter writer, string name, uint most, uint lights) {
        Text(writer, name);
        writer.Write(1);
        writer.Write(0u);
        writer.Write(most);
        writer.Write(lights);
        writer.Write((ushort)0);
    }

    // Protocol 3. The kind is the number of the part: board, memory, graphics card.
    static byte[] Part(uint device) {
        MemoryStream body = new MemoryStream();
        BinaryWriter writer = new BinaryWriter(body);
        writer.Write(device);
        Text(writer, new string[] { "Pretend board", "Pretend memory", "Pretend card" }[device]);
        // Maker, description, version, serial number and place.
        foreach (string text in new string[] { "Nobody", "", "", "SERIAL-MADE-UP-1234", @"HID: \\?\hid#made-up" }) Text(writer, text);
        // One mode, and it is on.
        writer.Write((ushort)1);
        writer.Write(0);
        Text(writer, "Direct");
        foreach (uint value in new uint[] { 0, 32, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1 }) writer.Write(value);
        writer.Write((ushort)0);
        ushort lights = (ushort)(device == 0 ? 2 : 10);
        writer.Write((ushort)(device == 0 ? 2 : 1));
        if (device == 0) { Zone(writer, "Sign", 2, 2); Zone(writer, "Connector 1", 120, 0); }
        else Zone(writer, "All", 10, 10);
        writer.Write(lights);
        for (uint light = 0; light < lights; light++) { Text(writer, "LED"); writer.Write(light); }
        writer.Write(lights);
        for (uint light = 0; light < lights; light++) writer.Write(0u);
        MemoryStream whole = new MemoryStream();
        new BinaryWriter(whole).Write((uint)body.Length + 4);
        body.WriteTo(whole);
        return whole.ToArray();
    }
}
'@
Add-Type -Namespace Native -Name Process -MemberDefinition '[DllImport("ntdll.dll")] public static extern int NtSuspendProcess(IntPtr process);'
New-Item -ItemType Directory $data -Force | Out-Null
Set-Content (Join-Path $data 'settings.json') '{ "zoneSizes": { "board": { "2": 36, "1": 48 } }, "secret": "not for the screen" }'
New-Service ControlSpawn -BinaryPathName "`"$(Join-Path $root 'service\ControlSpawn.Service.exe')`"" -StartupType Automatic | Out-Null

foreach ($folder in $profiles) { New-Item -ItemType Directory $folder -Force | Out-Null }
Set-Content "$($profiles[0])\OpenRGB.json" '{ "Detectors": { "detectors": { "One": true, "Off for today\u0027s app": false } }, "AutoLoad": { "name": "old" } }'
Set-Content "$($profiles[1])\OpenRGB.json" '{ "Detectors": { "detectors": { "one": true, "One": true, "Off for the user": false } } }'

function Assert([bool]$Fine, [string]$What) { if (!$Fine) { throw "Not so: $What" }; Write-Host "  fine: $What" }
function Get-Status { return "$((Get-Service ControlSpawn).Status)" }
function Wait-Until([int]$Seconds, [scriptblock]$Condition, [string]$What) {
    for ($second = 0; !(& $Condition); $second++) { if ($second -ge $Seconds) { throw "Waited too long: $What" }; Start-Sleep 1 }
    Write-Host "  fine: $What"
}
function Start-Test([string]$More = '') {
    Remove-Item $heard -ErrorAction SilentlyContinue
    $start = New-Object Diagnostics.ProcessStartInfo 'powershell.exe', "-NoProfile -ExecutionPolicy Bypass -File `"$script`" $More"
    $start.UseShellExecute = $false
    $start.RedirectStandardInput = $true
    $start.RedirectStandardOutput = $true
    $script:pending = $null
    return [Diagnostics.Process]::Start($start)
}
function Send-Line($Test, [string]$Text) { $Test.StandardInput.WriteLine($Text); $Test.StandardInput.Flush() }
# Shows what the test says until this comes.
function Wait-Said($Test, [string]$Pattern) {
    $wait = [Diagnostics.Stopwatch]::StartNew()
    while ($true) {
        if (!$script:pending) { $script:pending = $Test.StandardOutput.ReadLineAsync() }
        if (!$script:pending.Wait(1000)) { if ($wait.Elapsed.TotalSeconds -gt 180) { throw "It never said: $Pattern" }; continue }
        $said = $script:pending.Result
        $script:pending = $null
        if ($null -eq $said) { throw "It ended without: $Pattern" }
        Write-Host "    | $said"
        if ($said -match 'not for the screen|SERIAL-MADE-UP|hid#') { throw 'It shows a secret, a serial number or a place.' }
        if ($said -match $Pattern) { return }
    }
}
function Assert-Back {
    Assert ((Get-Status) -eq 'Running') 'the service runs again'
    Wait-Until 10 { @(Get-Process OpenRGB -ErrorAction SilentlyContinue).Count -eq 1 } 'only the OpenRGB of today''s service is there'
    Assert (!(Test-Path (Join-Path $root 'light-test'))) 'nothing of the test is left'
    Assert (!(Get-Process ControlSpawn-Preview, controlspawn-core -ErrorAction SilentlyContinue)) 'the new window is closed'
}
function Complete-Test($Test) {
    Wait-Said $Test 'Today''s service runs again'
    Wait-Said $Test 'Press Enter to close'
    Assert-Back
    Send-Line $Test ''
    if (!$Test.WaitForExit(20000)) { throw 'The window stayed open.' }
}
function Get-Helper { return @(Get-CimInstance Win32_Process -Filter "Name='powershell.exe'" | Where-Object { $_.CommandLine -match 'light-test\.ps1.* -Watch ' }) }
function Start-UntilQuestion([string]$More = '') {
    $test = Start-Test $More
    Wait-Said $test 'Press Enter to begin'
    Send-Line $test ''
    Wait-Said $test 'Type y or n'
    return $test
}

try {
    Write-Host 'A service that was already stopped stays stopped'
    $test = Start-Test
    Wait-Said $test 'Press Enter to begin'
    Send-Line $test ''
    Wait-Said $test 'is not running, so this test does not begin'
    Send-Line $test ''
    if (!$test.WaitForExit(20000)) { throw 'The window stayed open.' }
    Assert ((Get-Status) -eq 'Stopped') 'the service is still stopped'

    Write-Host 'From the start to the end'
    Start-Service ControlSpawn
    Wait-Until 10 { Get-Process OpenRGB -ErrorAction SilentlyContinue } 'today''s OpenRGB runs'
    $old = (Get-Process OpenRGB).Id
    $test = Start-UntilQuestion
    Assert ((Get-Status) -eq 'Stopped') 'the service is stopped at the question'
    Assert ([bool](Get-Process -Id $old -ErrorAction SilentlyContinue)) 'and its OpenRGB still runs'
    Send-Line $test 'y'
    Wait-Said $test 'OpenRGB found 3 parts'
    Wait-Said $test 'Motherboard, Pretend board: Sign = 2, Connector 1 = 0'
    Wait-Said $test 'RAM, Pretend memory: All = 10'
    Wait-Said $test 'GPU, Pretend card: All = 10'
    Wait-Said $test 'Ready\. Go to Lighting'
    Wait-Said $test 'order of the connectors: 48, 36\.'
    $sent = @((Get-Content $ids -Raw).Trim() -split ' ')
    Assert (!($sent | Where-Object { $_ -notin '40', '50', '0', '1' })) "the script only asked: $sent"
    Assert (!(Get-Process -Id $old -ErrorAction SilentlyContinue)) 'today''s OpenRGB is gone'
    $arguments = Get-Content $heard -Raw
    Write-Host "    $arguments"
    Assert ($arguments.StartsWith("--server|--noautoconnect|--config|$root\light-test\openrgb|")) 'the new one got its own settings'
    $settings = ($arguments -split '\|')[4] | ConvertFrom-Json
    Assert ((@($settings.PSObject.Properties.Name) -join '|') -eq 'Detectors') 'with nothing but the search for devices'
    $names = @($settings.Detectors.detectors.PSObject.Properties | Where-Object { $_.Value -eq $false } | ForEach-Object Name | Sort-Object)
    Assert (($names -join '|') -eq 'Off for the user|Off for today''s app') 'and what was off is off'
    Send-Line $test ''
    Complete-Test $test
    Assert (@(Get-Helper).Count -eq 0) 'the helper is gone too'
    $text = Get-Content $report -Raw
    Assert ($text.IndexOf('Motherboard, Pretend board') -ge 0) 'the report has what OpenRGB said when asked'
    Assert ($text.IndexOf('Motherboard, Pretend board') -lt $text.IndexOf('OpenRGB''s own log')) 'and that comes first'
    Assert ($text -match 'PRETEND CORE WORDS') 'and what the core noted'
    Assert ($text -match 'aborted \(code=-2147023728\)') 'and OpenRGB''s log'
    Assert ($text -notmatch 'SERIAL-MADE-UP|hid#') 'without serial numbers and places'

    Write-Host 'An OpenRGB that never has lights'
    Set-Content $none ''
    $test = Start-UntilQuestion
    Send-Line $test 'y'
    Wait-Said $test 'OpenRGB found no lights'
    Complete-Test $test
    Assert ((Get-Content $report -Raw) -match 'OpenRGB found no lights') 'and the report says it'

    Write-Host 'Enter while OpenRGB is asked'
    $test = Start-UntilQuestion
    Send-Line $test 'y'
    Wait-Said $test 'Asking OpenRGB'
    Start-Sleep 3
    $wait = [Diagnostics.Stopwatch]::StartNew()
    Send-Line $test ''
    Wait-Said $test 'You pressed Enter'
    Assert ($wait.Elapsed.TotalSeconds -lt 20) "it took $([int]$wait.Elapsed.TotalSeconds) seconds"
    Complete-Test $test
    Remove-Item $none

    Write-Host 'A fan that does not turn'
    $test = Start-UntilQuestion
    Send-Line $test 'n'
    Wait-Said $test 'did not answer with y'
    Complete-Test $test
    Assert (!(Test-Path $heard)) 'OpenRGB was never started'

    Write-Host 'A service that does not start again, and an Enter too many'
    $test = Start-UntilQuestion
    Set-Service ControlSpawn -StartupType Disabled
    foreach ($line in 'n', '', '') { Send-Line $test $line }
    Wait-Said $test 'Please restart the PC now'
    Assert (!$test.WaitForExit(5000)) 'the words stay on the screen'
    Send-Line $test ''
    if (!$test.WaitForExit(20000)) { throw 'The window stayed open.' }
    Set-Service ControlSpawn -StartupType Automatic
    Wait-Until 60 { (Get-Status) -eq 'Running' -and !(Get-Helper) } 'the helper goes on trying'
    Assert-Back

    Write-Host 'Nobody answers'
    $test = Start-UntilQuestion '-Limit 60'
    Wait-Said $test 'The time is up'
    Complete-Test $test

    Write-Host 'Enter while OpenRGB is not ready yet'
    Set-Content $slow ''
    $test = Start-UntilQuestion
    Send-Line $test 'y'
    Wait-Until 30 { Test-Path $heard } 'the new OpenRGB starts'
    Remove-Item $slow
    $wait = [Diagnostics.Stopwatch]::StartNew()
    Send-Line $test ''
    Wait-Said $test 'You pressed Enter'
    Complete-Test $test
    Assert ($wait.Elapsed.TotalSeconds -lt 30) "it took $([int]$wait.Elapsed.TotalSeconds) seconds"

    Write-Host 'A helper that is gone, and connectors that nobody counted'
    Set-Content (Join-Path $data 'settings.json') '{ "zoneSizes": { "board": { "2": 120, "1": 120 } } }'
    $test = Start-UntilQuestion
    Send-Line $test 'y'
    Wait-Said $test 'order of the connectors: not counted, not counted\.'
    Wait-Said $test 'type 48 and 36'
    Wait-Said $test 'when you are done'
    Assert (@(Get-Helper).Count -eq 1) 'there is one helper'
    Stop-Process -Id (@(Get-Helper)[0].ProcessId) -Force
    Wait-Said $test 'helper closed by itself'
    Complete-Test $test

    Write-Host 'A window that is closed in the middle'
    Remove-Item (Split-Path $report) -Recurse -Force
    $test = Start-UntilQuestion
    Send-Line $test 'y'
    Wait-Said $test 'when you are done'
    $test.Kill()
    Wait-Until 60 { (Get-Status) -eq 'Running' -and !(Get-Helper) } 'the helper starts the service'
    Assert-Back
    Assert ((Get-Content $report -Raw) -match 'Pretend board') 'and writes the report'

    Write-Host 'A window that stands still'
    $test = Start-UntilQuestion '-Limit 60'
    $null = [Native.Process]::NtSuspendProcess($test.Handle)
    Wait-Until 200 { (Get-Status) -eq 'Running' -and !(Get-Helper) } 'the helper starts the service'
    Assert-Back
}
finally {
    Get-Process OpenRGB, ControlSpawn-Preview, controlspawn-core -ErrorAction SilentlyContinue | Stop-Process -Force
    Get-Helper | ForEach-Object { Stop-Process -Id $_.ProcessId -Force }
    Stop-Service ControlSpawn
    & sc.exe delete ControlSpawn | Out-Host
    Get-Process OpenRGB -ErrorAction SilentlyContinue | Stop-Process -Force
    Start-Sleep 2
    Remove-Item (@($root, $data) + $profiles) -Recurse -Force
    Remove-Item $userData -Recurse -Force -ErrorAction SilentlyContinue
}
