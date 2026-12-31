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
Add-Type -OutputType ConsoleApplication -OutputAssembly $openRgb -TypeDefinition @'
class Lights {
    static void Main(string[] arguments) {
        string here = System.AppDomain.CurrentDomain.BaseDirectory;
        if (arguments.Length == 4) {
            System.IO.File.WriteAllText(here + "arguments.txt", string.Join("|", arguments) + "|" + System.IO.File.ReadAllText(arguments[3] + @"\OpenRGB.json"));
            if (System.IO.File.Exists(here + "slow.txt")) System.Threading.Thread.Sleep(60000);
        }
        try { new System.Net.Sockets.TcpListener(System.Net.IPAddress.Loopback, 6742).Start(); }
        catch (System.Net.Sockets.SocketException) { return; }
        System.Threading.Thread.Sleep(-1);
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
        if ($said -match 'not for the screen') { throw 'It shows a secret.' }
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
    Wait-Said $test 'Ready\. Go to Lighting'
    Wait-Said $test 'order of the connectors: 48, 36\.'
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

    Write-Host 'A helper that is gone'
    $test = Start-UntilQuestion
    Send-Line $test 'y'
    Wait-Said $test 'when you are done'
    Assert (@(Get-Helper).Count -eq 1) 'there is one helper'
    Stop-Process -Id (@(Get-Helper)[0].ProcessId) -Force
    Wait-Said $test 'helper closed by itself'
    Complete-Test $test

    Write-Host 'A window that is closed in the middle'
    $test = Start-UntilQuestion
    Send-Line $test 'y'
    Wait-Said $test 'when you are done'
    $test.Kill()
    Wait-Until 60 { (Get-Status) -eq 'Running' -and !(Get-Helper) } 'the helper starts the service'
    Assert-Back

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
}
