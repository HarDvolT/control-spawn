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
foreach ($folder in 'service', 'openrgb', 'app') { New-Item -ItemType Directory (Join-Path $root $folder) | Out-Null }

Add-Type -OutputType ConsoleApplication -OutputAssembly (Join-Path $root 'service\ControlSpawn.Service.exe') -ReferencedAssemblies System.ServiceProcess -TypeDefinition @'
class Today : System.ServiceProcess.ServiceBase {
    static void Main() { Run(new Today { ServiceName = "ControlSpawn" }); }
    protected override void OnStop() { System.Threading.Thread.Sleep(2000); }
}
'@
Add-Type -OutputType ConsoleApplication -OutputAssembly $openRgb -TypeDefinition @'
class Lights {
    static void Main(string[] arguments) {
        System.IO.File.AppendAllText(System.IO.Path.Combine(System.AppDomain.CurrentDomain.BaseDirectory, "arguments.txt"), string.Join(" ", arguments) + "\n");
        new System.Net.Sockets.TcpListener(System.Net.IPAddress.Loopback, 6742).Start();
        System.Threading.Thread.Sleep(-1);
    }
}
'@
New-Item -ItemType Directory $data -Force | Out-Null
Set-Content (Join-Path $data 'settings.json') '{ "zoneSizes": { "board": { "2": 36, "1": 48 } }, "secret": "not for the screen" }'
New-Service ControlSpawn -BinaryPathName "`"$(Join-Path $root 'service\ControlSpawn.Service.exe')`"" -StartupType Automatic | Out-Null

function Assert([bool]$Fine, [string]$What) { if (!$Fine) { throw "Not so: $What" }; "  fine: $What" }
function Get-Status { return "$((Get-Service ControlSpawn).Status)" }
function Get-Lights { return @(Get-Process OpenRGB -ErrorAction SilentlyContinue) }
function Wait-Until([scriptblock]$Condition, [string]$What) {
    for ($second = 0; !(& $Condition); $second++) { if ($second -ge 90) { throw "Waited too long: $What" }; Start-Sleep 1 }
}
function Start-Test {
    $start = New-Object Diagnostics.ProcessStartInfo 'powershell.exe', "-NoProfile -ExecutionPolicy Bypass -File `"$script`""
    $start.UseShellExecute = $false
    $start.RedirectStandardInput = $true
    $start.RedirectStandardOutput = $true
    return [Diagnostics.Process]::Start($start)
}
function Complete-Test($Test) {
    if (!$Test.WaitForExit(120000)) { throw 'The test did not end.' }
    $said = $Test.StandardOutput.ReadToEnd()
    Write-Host $said
    return $said
}

try {
    'A service that was already stopped stays stopped'
    $test = Start-Test
    $test.StandardInput.Write("`n`n")
    $said = Complete-Test $test
    Assert ($said -match 'is not running, so this test does not begin') 'it says why'
    Assert ((Get-Status) -eq 'Stopped') 'the service is still stopped'

    'From the start to the end'
    Start-Service ControlSpawn
    $old = Start-Process $openRgb -ArgumentList 'old' -PassThru
    $test = Start-Test
    $test.StandardInput.Write("`ny`n")
    Wait-Until { (Test-Path $heard) -and (Get-Content $heard) -contains '--server --noautoconnect' } 'the new OpenRGB'
    Assert ((Get-Status) -eq 'Stopped') 'the service is stopped during the test'
    Assert $old.HasExited 'the old OpenRGB is gone'
    $test.StandardInput.Write("`n`n")
    $said = Complete-Test $test
    Assert ($said -match 'Ready\. Go to Lighting') 'it got as far as the lights'
    Assert ($said -match 'order of the connectors: 48, 36\.') 'it names the numbers of the connectors'
    Assert ($said -notmatch 'not for the screen') 'and nothing else of the settings'
    Assert ((Get-Status) -eq 'Running') 'the service runs again'
    Assert ((Get-Lights).Count -eq 0) 'its OpenRGB is gone'

    'A fan that does not turn'
    Remove-Item $heard
    $test = Start-Test
    $test.StandardInput.Write("`nn`n`n")
    $said = Complete-Test $test
    Assert ($said -match 'the test ends here') 'it says why'
    Assert ((Get-Status) -eq 'Running') 'the service runs again'
    Assert (!(Test-Path $heard)) 'OpenRGB was never started'

    'A window that is closed in the middle'
    $test = Start-Test
    $test.StandardInput.Write("`ny`n")
    Wait-Until { Test-Path $heard } 'the new OpenRGB'
    $test.Kill()
    Wait-Until { (Get-Status) -eq 'Running' } 'the service after a closed window'
    Assert ((Get-Lights).Count -eq 0) 'its OpenRGB is gone'
}
finally {
    Get-Process OpenRGB, ControlSpawn-Preview, controlspawn-core -ErrorAction SilentlyContinue | Stop-Process -Force
    Stop-Service ControlSpawn
    & sc.exe delete ControlSpawn | Out-Host
    Start-Sleep 2
    Remove-Item $root, $data -Recurse -Force
}
