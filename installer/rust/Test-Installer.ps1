# Installs the preview, upgrades it, goes back and removes it, on a GitHub runner that is thrown away afterwards. It
# makes and leaves behind a pretend "ControlSpawn" service, so it refuses to run anywhere else.
# Windows PowerShell 5.1: only it can build the pretend service's program.
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Setups,
    # crates/cs-win/examples/window_probe.rs, built. It talks to the pipe as the window does.
    [Parameter(Mandatory)][string]$Probe
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
if ($env:GITHUB_ACTIONS -ne 'true' -or $env:RUNNER_ENVIRONMENT -ne 'github-hosted') { throw 'Only for a GitHub-hosted runner.' }
if (Get-Service ControlSpawn, ControlSpawnCore -ErrorAction SilentlyContinue) { throw 'This machine has Control Spawn already.' }

$Setups = [IO.Path]::GetFullPath($Setups)
$Probe = [IO.Path]::GetFullPath($Probe)
$windowExe = 'ControlSpawn-Preview.exe'
$app = Join-Path $env:ProgramFiles 'Control Spawn Preview'
$dataRoot = Join-Path $env:ProgramData 'Control Spawn Preview'
$data = Join-Path $dataRoot 'core'
$theirs = (Join-Path $env:ProgramFiles 'Control Spawn'), (Join-Path $env:ProgramData 'Control Spawn')
$account = 'NT SERVICE\ControlSpawnCore'
$plugins = 'logitech', 'mihome', 'openrgb', 'yeelight', 'zlt'

function Assert([bool]$Holds, [string]$What) {
    if (!$Holds) { throw "FAILED: $What" }
    Write-Host "ok: $What"
}

# The stand-in for today's app: a running service with its key, and files with their permissions.
function New-StandIn {
    foreach ($folder in "$($theirs[0])\service", "$($theirs[1])\secrets", "$($theirs[1])\fans") {
        New-Item -ItemType Directory -Force -Path $folder | Out-Null
    }
    $exe = "$($theirs[0])\service\ControlSpawn.Service.exe"
    Add-Type -ReferencedAssemblies System.ServiceProcess -OutputAssembly $exe -OutputType WindowsApplication -TypeDefinition @'
public class StandIn : System.ServiceProcess.ServiceBase {
    public static void Main() { System.ServiceProcess.ServiceBase.Run(new StandIn()); }
}
'@
    Set-Content "$($theirs[1])\settings.json" '{"schema":1}'
    Set-Content "$($theirs[1])\secrets\lamp.bin" 'pretend'
    Set-Content "$($theirs[1])\fans\fan-baseline.json" '{}'
    & icacls.exe "$($theirs[1])\secrets" /inheritance:r /grant '*S-1-5-18:(OI)(CI)F' '*S-1-5-32-544:(OI)(CI)F' | Out-Host
    New-Service -Name ControlSpawn -BinaryPathName "`"$exe`"" -StartupType Automatic | Out-Null
    Start-Service ControlSpawn
}

# Everything about the stand-in that could change, as lines of text.
function Get-StandIn {
    $service = Get-CimInstance Win32_Service -Filter "Name='ControlSpawn'"
    "service $($service.PathName) $($service.StartName) $($service.StartMode) $($service.State) $($service.ProcessId)"
    # Without what PowerShell adds of its own.
    Get-ItemProperty 'HKLM:\SYSTEM\CurrentControlSet\Services\ControlSpawn' | Select-Object * -ExcludeProperty PS* | ConvertTo-Json -Compress
    foreach ($item in @(Get-Item $theirs -Force) + @(Get-ChildItem $theirs -Recurse -Force | Sort-Object FullName)) {
        $line = "$($item.FullName) $((Get-Acl -LiteralPath $item.FullName).Sddl)"
        if (!$item.PSIsContainer) { $line += " $((Get-FileHash -LiteralPath $item.FullName).Hash) $($item.LastWriteTimeUtc.Ticks)" }
        $line
    }
}

function Invoke-Setup([string]$Version) {
    $setup = Join-Path $Setups "ControlSpawnPreviewSetup-$Version.exe"
    $run = Start-Process -FilePath $setup -ArgumentList '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART', "/LOG=$Setups\setup-$Version.log" -Wait -PassThru
    return $run.ExitCode
}

# Runs the probe with the lines to send. Code 0: the core said $Until. Code 2: it closed the pipe.
function Invoke-Probe([string]$Exe, [string[]]$Send, [string]$Until) {
    $said = (@($Until) + $Send) | & $Exe
    return @{ Code = $LASTEXITCODE; Said = "$said" }
}

function Get-RunningFolder {
    Split-Path ((Get-CimInstance Win32_Service -Filter "Name='ControlSpawnCore'").PathName -split '"')[1]
}

# A program that just ended, or a virus scanner, can hold its file for a moment.
function Copy-Over([string]$From, [string]$To) {
    for ($try = 1; ; $try++) {
        try { Copy-Item -LiteralPath $From -Destination $To -Force; return }
        catch { if ($try -ge 15) { throw }; Start-Sleep -Seconds 1 }
    }
}

# The core lets in the window only. So the probe takes the window's place for a moment, and with $Listed its hash takes
# the window's in the list. Both need an admin, as this throwaway runner is: nothing in the product lets anybody else.
function Invoke-AsWindow([string[]]$Send, [string]$Until, [bool]$Listed) {
    $window = Join-Path (Get-RunningFolder) $windowExe
    $list = Join-Path (Get-RunningFolder) 'window-hashes.txt'
    Copy-Item -LiteralPath $window -Destination "$Setups\window.kept" -Force
    Copy-Item -LiteralPath $list -Destination "$Setups\hashes.kept" -Force
    try {
        Copy-Over $Probe $window
        if ($Listed) { Set-Content -LiteralPath $list -Value (Get-FileHash -LiteralPath $window).Hash }
        return Invoke-Probe $window $Send $Until
    } finally {
        Copy-Over "$Setups\window.kept" $window
        Copy-Over "$Setups\hashes.kept" $list
    }
}

# Sends lines to the core as the window would, and gives the first line that holds $Until.
function Read-Core([string[]]$Send, [string]$Until) {
    $got = Invoke-AsWindow $Send $Until $true
    if ($got.Code -ne 0) { throw "The core never said $Until (the probe ended with $($got.Code))" }
    return $got.Said
}

# Whether a pipe opens, asking for no more than its list gives, so that a "no" is about the way there.
function Test-Open([string]$Server, [string]$Name) {
    $rights = [IO.Pipes.PipeAccessRights]'ReadData, WriteData, ReadAttributes, Synchronize'
    $pipe = New-Object IO.Pipes.NamedPipeClientStream($Server, $Name, $rights, [IO.Pipes.PipeOptions]::None, [Security.Principal.TokenImpersonationLevel]::Identification, [IO.HandleInheritability]::None)
    try { $pipe.Connect(5000); return $true } catch { Write-Host "\\$Server\pipe\${Name}: $_"; return $false } finally { $pipe.Dispose() }
}

# Who gets in, and who doesn't. The service runs from "current".
function Assert-OnlyTheWindow {
    $window = "$app\current\$windowExe"
    $list = "$app\current\window-hashes.txt"
    $listed = Get-Content -LiteralPath $list
    Assert ($listed -eq (Get-FileHash -LiteralPath $window).Hash) 'setup listed the hash of the window'
    Assert ((Invoke-AsWindow @($hello) '"result"' $true).Code -eq 0) 'the right place with a listed hash is let in'
    Assert ((Invoke-AsWindow @($hello) '"result"' $false).Code -eq 2) 'a wrong hash is refused'
    try {
        # Listed, so that only the place is wrong.
        Set-Content -LiteralPath $list -Value (Get-FileHash -LiteralPath $Probe).Hash
        Assert ((Invoke-Probe $Probe @($hello) '"result"').Code -eq 2) 'a wrong program is refused'
    } finally { Set-Content -LiteralPath $list -Value $listed }
    $log = Get-Content -LiteralPath "$data\core.log" -Raw
    Assert ($log -match "isn't in the list" -and $log -match 'not our window') 'the core says why it refused them'

    # Over the network, even from this PC, Windows would report a process number that the caller can choose.
    Assert (Test-Open '.' 'controlspawn-core') 'the pipe opens on this PC'
    $name = "controlspawn-test-$PID"
    $server = New-Object IO.Pipes.NamedPipeServerStream($name, [IO.Pipes.PipeDirection]::InOut, 1, [IO.Pipes.PipeTransmissionMode]::Byte, [IO.Pipes.PipeOptions]::Asynchronous)
    try { $route = Test-Open 'localhost' $name } finally { $server.Dispose() }
    Assert $route 'a pipe that takes network callers opens as \\localhost, or the next line would prove nothing'
    Assert (!(Test-Open 'localhost' 'controlspawn-core')) "the core's pipe doesn't open as \\localhost"

    # A pipe that somebody else made under the core's name, while the core is down.
    Stop-Service ControlSpawnCore
    # The process can outlive its "stopped" for a moment, and it holds the name until it is gone.
    Get-Process -Name controlspawn-core -ErrorAction SilentlyContinue | Wait-Process -Timeout 30
    $server = New-Object IO.Pipes.NamedPipeServerStream('controlspawn-core', [IO.Pipes.PipeDirection]::InOut, 1, [IO.Pipes.PipeTransmissionMode]::Byte, [IO.Pipes.PipeOptions]::Asynchronous)
    try {
        $waiting = $server.BeginWaitForConnection($null, $null)
        $ask = Start-Process -FilePath $window -ArgumentList '--core-answers' -PassThru
        $null = $ask.Handle
        Assert ($ask.WaitForExit(30000) -and $ask.ExitCode -ne 0) "the window leaves a pipe that isn't the core's"
        Assert $waiting.IsCompleted 'it did open that pipe'
        $server.EndWaitForConnection($waiting)
        Assert ($server.ReadByte() -eq -1) 'and it said nothing there'
    } finally { $server.Dispose() }
    Start-Service ControlSpawnCore
}

$hello = '{"jsonrpc":"2.0","id":1,"method":"hello","params":{"protocol":1}}'

# What the service's token really holds, not only what was asked for.
Add-Type -TypeDefinition @'
using System;
using System.ComponentModel;
using System.Runtime.InteropServices;
using System.Text;
public static class Token {
    [DllImport("kernel32.dll", SetLastError = true)] static extern IntPtr OpenProcess(uint access, bool inherit, int pid);
    [DllImport("advapi32.dll", SetLastError = true)] static extern bool OpenProcessToken(IntPtr process, uint access, out IntPtr token);
    [DllImport("advapi32.dll", SetLastError = true)] static extern bool GetTokenInformation(IntPtr token, int kind, IntPtr info, int length, out int needed);
    [DllImport("advapi32.dll", CharSet = CharSet.Unicode, SetLastError = true)] static extern bool LookupPrivilegeName(string system, IntPtr luid, StringBuilder name, ref int length);
    [DllImport("kernel32.dll")] static extern bool CloseHandle(IntPtr handle);
    public static string[] Privileges(int pid) {
        IntPtr process = OpenProcess(0x1000, false, pid), token;
        if (process == IntPtr.Zero || !OpenProcessToken(process, 8, out token)) throw new Win32Exception();
        IntPtr info = Marshal.AllocHGlobal(4096);
        int needed;
        if (!GetTokenInformation(token, 3, info, 4096, out needed)) throw new Win32Exception();
        var names = new string[Marshal.ReadInt32(info)];
        for (int i = 0; i < names.Length; i++) {
            var name = new StringBuilder(256);
            int length = name.Capacity;
            if (!LookupPrivilegeName(null, IntPtr.Add(info, 4 + i * 12), name, ref length)) throw new Win32Exception();
            names[i] = name.ToString();
        }
        // Left open, they could keep the account signed in, and its profile with it.
        Marshal.FreeHGlobal(info);
        CloseHandle(token);
        CloseHandle(process);
        return names;
    }
}
'@

function Assert-Folder([string]$Folder, [string[]]$Who) {
    $acl = Get-Acl -LiteralPath $Folder
    Assert $acl.AreAccessRulesProtected "$Folder inherits nothing"
    $has = @($acl.Access | ForEach-Object { $_.IdentityReference.Value } | Sort-Object -Unique)
    Assert (($has -join ',') -eq (($Who | Sort-Object) -join ',')) "$Folder is for $($Who -join ', ') (it is for $($has -join ', '))"
}

# The service runs from $Folder, which holds $Version, with low rights, and its plugins run.
function Assert-Running([string]$Folder, [string]$Version) {
    $service = Get-CimInstance Win32_Service -Filter "Name='ControlSpawnCore'"
    Assert ($service.State -eq 'Running') 'the service runs'
    Assert ($service.StartName -eq $account) "it runs as $account"
    Assert ($service.StartMode -eq 'Auto') 'it starts with Windows'
    Assert ($service.PathName.StartsWith("`"$app\$Folder\controlspawn-core.exe`"")) "it runs from $Folder"
    Assert ((Get-Content "$app\$Folder\version.txt") -eq $Version) "$Folder holds $Version"
    $owner = Get-CimInstance Win32_Process -Filter "ProcessId=$($service.ProcessId)" | Invoke-CimMethod -MethodName GetOwner
    Assert ($owner.User -eq 'ControlSpawnCore') "the process belongs to $($owner.Domain)\$($owner.User)"
    Assert ((& sc.exe qsidtype ControlSpawnCore | Out-String) -match 'UNRESTRICTED') 'the service has an identity of its own'
    [Diagnostics.Process]::EnterDebugMode()
    $rights = @([Token]::Privileges($service.ProcessId))
    Assert (($rights -join ',') -eq 'SeChangeNotifyPrivilege') "its only privilege is SeChangeNotifyPrivilege (it has $($rights -join ', '))"

    # A plugin that can't start in its box is tried again and again, so wait and then look that all four stay.
    Start-Sleep -Seconds 10
    foreach ($plugin in $plugins) {
        $process = @(Get-CimInstance Win32_Process -Filter "Name='$plugin.exe'")
        Assert ($process.Count -eq 1 -and $process[0].ExecutablePath.StartsWith("$app\$Folder\")) "the $plugin plugin runs from $Folder"
        Assert (($process[0] | Invoke-CimMethod -MethodName GetOwner).User -eq 'ControlSpawnCore') "the $plugin plugin has the same account"
    }

    # Even for an admin, as this runner is: the pipe's list names admins too, without that right. -1: no limit of ours.
    $denied = $false
    try {
        [IO.Pipes.NamedPipeServerStream]::new('controlspawn-core', [IO.Pipes.PipeDirection]::InOut, -1).Dispose()
    } catch [UnauthorizedAccessException] { $denied = $true }
    Assert $denied 'nobody else can add an end to the pipe'

    Assert-Folder $dataRoot 'NT AUTHORITY\SYSTEM', 'BUILTIN\Administrators'
    foreach ($inner in $data, "$data\secrets") { Assert-Folder $inner 'NT AUTHORITY\SYSTEM', 'BUILTIN\Administrators', $account }
}

function Assert-Password {
    $snapshot = Read-Core @($hello) '"method":"snapshot"'
    $plugin = ($snapshot | ConvertFrom-Json).params.plugins | Where-Object id -eq 'com.controlspawn.zlt'
    $field = $plugin.setup | Where-Object name -eq 'password'
    # The core tries to open it for every snapshot.
    Assert ($field.filled.secret -eq $true) 'the core can still open the typed password'
}

try {
    New-StandIn
    $before = @(Get-StandIn)

    # A folder that somebody made before us.
    New-Item -ItemType Directory -Force -Path $data | Out-Null
    Set-Content "$data\planted.txt" 'not ours'

    Write-Host '== install'
    Assert ((Invoke-Setup '0.0.1') -eq 0) 'setup succeeds'
    Assert-Running 'current' '0.0.1'
    Assert (!(Test-Path "$data\planted.txt")) 'what lay in the data folder before is gone'

    Write-Host '== only our window'
    Assert-OnlyTheWindow

    $answers = '{"jsonrpc":"2.0","id":2,"method":"plugin.setUp","params":{"plugin":"com.controlspawn.zlt","answers":{"address":"192.0.2.1","password":"pretend-password"}}}'
    Assert ((Read-Core $hello, $answers '"id":2') -match '"result"') 'a password can be typed in'
    $sealed = [IO.File]::ReadAllText("$data\secrets\com.controlspawn.zlt\password")
    Assert ($sealed -notmatch 'pretend-password') 'it is not kept as plain text'

    Write-Host '== upgrade'
    Assert ((Invoke-Setup '0.0.2') -eq 0) 'setup succeeds'
    Assert-Running 'current' '0.0.2'
    Assert ((Get-Content "$app\previous\version.txt") -eq '0.0.1') 'the old version is kept'
    Assert-Password

    Write-Host '== go back'
    & powershell.exe -NoProfile -NonInteractive -ExecutionPolicy Bypass -File "$app\Configure-Preview.ps1" -Mode GoBack -InstallDir $app | Out-Host
    Assert ($LASTEXITCODE -eq 0) 'go back succeeds'
    Assert-Running 'previous' '0.0.1'
    Assert-Password
    $link = (New-Object -ComObject WScript.Shell).CreateShortcut("$env:ProgramData\Microsoft\Windows\Start Menu\Programs\Control Spawn Preview\Control Spawn Preview.lnk")
    Assert ($link.TargetPath -eq "$app\previous\ControlSpawn-Preview.exe") 'the Start menu opens the earlier window'

    Write-Host '== upgrade from the earlier version'
    Assert ((Invoke-Setup '0.0.2') -eq 0) 'setup succeeds'
    Assert-Running 'current' '0.0.2'
    Assert ((Get-Content "$app\previous\version.txt") -eq '0.0.1') 'the version that ran is the one kept'

    Write-Host '== an upgrade whose core does not start'
    Assert ((Invoke-Setup '0.0.3') -ne 0) 'setup says that it failed'
    Assert-Running 'previous' '0.0.2'
    Assert-Password
    Assert ((Invoke-Setup '0.0.2') -eq 0) 'a good setup works afterwards'
    Assert-Running 'current' '0.0.2'

    Write-Host '== an upgrade that breaks off while folders are moved'
    $held = [IO.File]::Open("$app\previous\version.txt", 'Open', 'Read', 'None')
    try { Assert ((Invoke-Setup '0.0.1') -ne 0) 'setup says that it failed' } finally { $held.Dispose() }
    Assert-Running 'current' '0.0.2'

    Write-Host '== uninstall'
    $sid = (New-Object Security.Principal.NTAccount($account)).Translate([Security.Principal.SecurityIdentifier]).Value
    $profileFolder = (Get-CimInstance Win32_UserProfile -Filter "SID='$sid'").LocalPath
    Start-Process -FilePath "$app\unins000.exe" -ArgumentList '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART', "/LOG=$Setups\uninstall.log" -Wait
    # The uninstaller goes on in a copy of itself, which may take a moment longer.
    for ($try = 0; $try -lt 60 -and (Test-Path $app); $try++) { Start-Sleep -Seconds 1 }
    Assert (!(Get-Service ControlSpawnCore -ErrorAction SilentlyContinue)) 'the service is gone'
    Assert (!(Test-Path $app)) 'the program folder is gone'
    Assert (!(Test-Path $dataRoot)) 'the data folder is gone'
    Assert (!(Test-Path "$env:ProgramData\Microsoft\Windows\Start Menu\Programs\Control Spawn Preview")) 'the Start menu folder is gone'
    Assert (!(Test-Path 'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\{5B0E8C2A-9D47-4F16-A3C1-7E2B6D94F058}_is1')) 'it is off the list of installed programs'
    Assert (!(Get-Process -Name (@('controlspawn-core', 'ControlSpawn-Preview') + $plugins) -ErrorAction SilentlyContinue)) 'nothing of it runs'
    # Windows can hold on to the account's registry until the next restart. Only that is let through: anything else that
    # is left is a fault.
    $left = Get-CimInstance Win32_UserProfile -Filter "SID='$sid'"
    if ($left -and $left.Loaded) {
        $log = Join-Path $env:TEMP 'ControlSpawnPreview-setup.log'
        Assert ([bool](Select-String -LiteralPath $log -SimpleMatch "It is in $profileFolder, Loaded: True" -Quiet)) 'the uninstaller tried to delete the profile'
        Write-Host "NOT DONE YET: the account's profile stays until C7b ($profileFolder, Loaded: $($left.Loaded))"
    } else {
        Assert (!$left) "the service account's profile is gone"
        Assert (!(Test-Path -LiteralPath $profileFolder)) "and so are its files, with the key for the locked passwords ($profileFolder)"
    }

    Write-Host '== today''s app'
    $after = @(Get-StandIn)
    $changes = @(Compare-Object $before $after)
    $changes | Format-List | Out-Host
    Assert ($changes.Count -eq 0) 'the ControlSpawn service and its files are as they were'
} finally {
    foreach ($log in "$env:TEMP\ControlSpawnPreview-setup.log", "$data\core.log") {
        if (Test-Path $log) { Write-Host "== $log"; Get-Content $log -Tail 60 }
    }
}
