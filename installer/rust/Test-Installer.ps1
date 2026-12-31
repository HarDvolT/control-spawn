# Installs the preview, upgrades it, goes back and removes it, on a GitHub runner that is thrown away afterwards. It
# makes and leaves behind a pretend "ControlSpawn" service, so it refuses to run anywhere else.
# Windows PowerShell 5.1: only it can build the pretend service's program.
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Setups,
    # crates/cs-win/examples/window_probe.rs, built. It talks to the pipe as the window does.
    [Parameter(Mandatory)][string]$Probe,
    # controlspawn-core.exe, built. It plays an unpacked preview that is still open.
    [Parameter(Mandatory)][string]$Core
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
if ($env:GITHUB_ACTIONS -ne 'true' -or $env:RUNNER_ENVIRONMENT -ne 'github-hosted') { throw 'Only for a GitHub-hosted runner.' }
if (Get-Service ControlSpawn, ControlSpawnCore -ErrorAction SilentlyContinue) { throw 'This machine has Control Spawn already.' }

$Setups = [IO.Path]::GetFullPath($Setups)
$Probe = [IO.Path]::GetFullPath($Probe)
$Core = [IO.Path]::GetFullPath($Core)
$windowExe = 'ControlSpawn-Preview.exe'
$app = Join-Path $env:ProgramFiles 'Control Spawn Preview'
$dataRoot = Join-Path $env:ProgramData 'Control Spawn Preview'
$data = Join-Path $dataRoot 'core'
$theirs = (Join-Path $env:ProgramFiles 'Control Spawn'), (Join-Path $env:ProgramData 'Control Spawn')
$account = 'NT SERVICE\ControlSpawnCore'
# The same list that the payload is built from, so a plugin that is left out is noticed.
$listed = & python (Join-Path $PSScriptRoot '..\..\scripts\release-build.py') plugins
if ($LASTEXITCODE -ne 0) { throw 'The list of plugins could not be read.' }
$listed = $listed | ConvertFrom-Json
$plugins = @($listed | ForEach-Object { $_.program })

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
    $delays = [regex]::Matches((& sc.exe qfailure ControlSpawnCore | Out-String), 'RESTART -- Delay = (\d+)') | ForEach-Object { $_.Groups[1].Value }
    Assert ("$delays" -eq '5000 15000 60000') 'Windows starts it again when it fails, after 5, 15 and 60 seconds'
    Assert ($service.PathName.StartsWith("`"$app\$Folder\controlspawn-core.exe`"")) "it runs from $Folder"
    Assert ((Get-Content "$app\$Folder\version.txt") -eq $Version) "$Folder holds $Version"
    $owner = Get-CimInstance Win32_Process -Filter "ProcessId=$($service.ProcessId)" | Invoke-CimMethod -MethodName GetOwner
    Assert ($owner.User -eq 'ControlSpawnCore') "the process belongs to $($owner.Domain)\$($owner.User)"
    Assert ((& sc.exe qsidtype ControlSpawnCore | Out-String) -match 'UNRESTRICTED') 'the service has an identity of its own'
    [Diagnostics.Process]::EnterDebugMode()
    $rights = @([Token]::Privileges($service.ProcessId))
    Assert (($rights -join ',') -eq 'SeChangeNotifyPrivilege') "its only privilege is SeChangeNotifyPrivilege (it has $($rights -join ', '))"

    # A plugin that can't start in its box is tried again and again, so wait and then look that every one stays.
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

# Windows drops a notice without a word when its sender is on no shortcut. Our scripts save this one again and again.
function Assert-Shortcut([string]$Folder) {
    $menu = "$env:ProgramData\Microsoft\Windows\Start Menu\Programs\Control Spawn Preview"
    $link = (New-Object -ComObject WScript.Shell).CreateShortcut("$menu\Control Spawn Preview.lnk")
    Assert ($link.TargetPath -eq "$app\$Folder\ControlSpawn-Preview.exe") "the Start menu opens the window in $Folder"
    $item = (New-Object -ComObject Shell.Application).Namespace($menu).ParseName('Control Spawn Preview.lnk')
    Assert ($item.ExtendedProperty('System.AppUserModel.ID') -eq 'ControlSpawn.Preview') 'the shortcut says who sends the notices'
}

function Assert-Password {
    $snapshot = Read-Core @($hello) '"method":"snapshot"'
    $plugin = ($snapshot | ConvertFrom-Json).params.plugins | Where-Object id -eq 'com.controlspawn.zlt'
    $field = $plugin.setup | Where-Object name -eq 'password'
    # The core opens the password when it builds the form: at its start and after set-up, not for every snapshot. Each
    # call of this comes after a new start.
    Assert ($field.filled.secret -eq $true) 'the core can still open the typed password'
}

# Ends a setup while it moves folders. A file held in the older version keeps it there.
function Stop-SetupHalfway([string]$Version) {
    $held = [IO.File]::Open("$app\previous\version.txt", 'Open', 'Read', 'None')
    try {
        $setup = Start-Process -FilePath (Join-Path $Setups "ControlSpawnPreviewSetup-$Version.exe") -ArgumentList '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART' -PassThru
        (Get-Service ControlSpawnCore).WaitForStatus('Stopped', [TimeSpan]::FromMinutes(3))
        & taskkill.exe /PID $setup.Id /T /F | Out-Host
        Assert ($setup.WaitForExit(30000)) 'setup was cut off'
    } finally { $held.Dispose() }
    Assert ((Get-CimInstance Win32_Service -Filter "Name='ControlSpawnCore'").StartMode -eq 'Disabled') 'it had stopped the service, and nothing starts it by itself'
}

# The core fails, and Windows is about to start it again after one second instead of 5, 15 or 60. Setup puts those back.
function Stop-CoreByFailure([int]$Wait) {
    & sc.exe failure ControlSpawnCore reset= 86400 actions= restart/1000/restart/1000/restart/1000 | Out-Host
    if ($LASTEXITCODE) { throw 'sc.exe failure' }
    Stop-Process -Name controlspawn-core -Force
    Start-Sleep -Milliseconds $Wait
}

# The step of setup that stops the core, and nothing else. Taken out of the installed script, so that it can be run at a
# chosen moment, and setup itself needs no place to wait.
function Invoke-StopCore {
    $serviceName = 'ControlSpawnCore'
    $current = "$app\current"; $previous = "$app\previous"
    $script = [Management.Automation.Language.Parser]::ParseFile("$app\Configure-Preview.ps1", [ref]$null, [ref]$null)
    $steps = @($script.FindAll({ $args[0] -is [Management.Automation.Language.FunctionDefinitionAst] -and $args[0].Name -in 'Invoke-Sc', 'Stop-Core' }, $false))
    Assert ($steps.Count -eq 2) 'the step was found'
    foreach ($step in $steps) { . ([scriptblock]::Create($step.Extent.Text)) }
    Stop-Core
}

# A core as an unpacked preview's window starts it: a normal program, from a folder of its own, with the core's pipe.
function Start-OtherPreview {
    $folder = Join-Path $env:TEMP 'other-preview'
    New-Item -ItemType Directory -Force -Path "$folder\plugins", "$folder\data" | Out-Null
    Copy-Over $Core "$folder\controlspawn-core.exe"
    $script:other = Start-Process -FilePath "$folder\controlspawn-core.exe" -ArgumentList "--plugins `"$folder\plugins`" --data `"$folder\data`"" -WindowStyle Hidden -PassThru
    $open = $false
    for ($try = 0; $try -lt 6 -and !$open; $try++) { $open = Test-Open '.' 'controlspawn-core' }
    Assert $open 'the other preview has the pipe'
}

function Stop-OtherPreview {
    Stop-Process -Id $script:other.Id -Force
    Assert ($script:other.WaitForExit(30000)) 'the other preview is closed'
}

function Assert-SaysClose([string]$Version) {
    Assert ([bool](Select-String -LiteralPath "$Setups\setup-$Version.log" -SimpleMatch 'Close the other preview first.')) 'setup says to close the other preview'
}

function Get-Owner([int]$Id) {
    (Get-CimInstance Win32_Process -Filter "ProcessId=$Id" | Invoke-CimMethod -MethodName GetOwnerSid).Sid
}

# What a core that somebody broke into could leave behind: a program from another folder under the service's account. For
# a moment the service runs a program of ours that starts it, then the real core again. Gives back its process id.
function Start-Stranger {
    $folder = Join-Path $env:ProgramFiles 'stranger'
    New-Item -ItemType Directory -Force -Path $folder | Out-Null
    Add-Type -ReferencedAssemblies System.ServiceProcess -OutputAssembly "$folder\stranger.exe" -OutputType WindowsApplication -TypeDefinition @'
public class Stranger : System.ServiceProcess.ServiceBase {
    protected override void OnStart(string[] args) {
        var start = new System.Diagnostics.ProcessStartInfo(System.Reflection.Assembly.GetExecutingAssembly().Location, "stay");
        start.UseShellExecute = false;
        System.Diagnostics.Process.Start(start);
    }
    public static void Main(string[] args) {
        if (args.Length > 0) System.Threading.Thread.Sleep(System.Threading.Timeout.Infinite);
        else Run(new Stranger());
    }
}
'@
    $key = 'HKLM:\SYSTEM\CurrentControlSet\Services\ControlSpawnCore'
    $image = (Get-ItemProperty $key).ImagePath
    Stop-Service ControlSpawnCore
    Set-ItemProperty $key -Name ImagePath -Value "`"$folder\stranger.exe`""
    Start-Service ControlSpawnCore
    $service = (Get-CimInstance Win32_Service -Filter "Name='ControlSpawnCore'").ProcessId
    $left = @(Get-CimInstance Win32_Process -Filter "Name='stranger.exe'" | Where-Object { $_.ProcessId -ne $service })
    Stop-Service ControlSpawnCore
    Set-ItemProperty $key -Name ImagePath -Value $image
    Start-Service ControlSpawnCore
    Assert ($left.Count -eq 1) 'the service left one program behind'
    $left[0].ProcessId
}

# Windows' list for its next start, one line for each pair: what is deleted or renamed, and its new name.
function Get-Pending {
    $value = (Get-ItemProperty 'HKLM:\SYSTEM\CurrentControlSet\Control\Session Manager').PSObject.Properties['PendingFileRenameOperations']
    if (!$value) { return }
    $lines = @($value.Value)
    for ($i = 0; $i -lt $lines.Count; $i += 2) {
        $to = if ($i + 1 -lt $lines.Count) { $lines[$i + 1] } else { '' }
        "$($lines[$i])|$to"
    }
}

# What is still in a folder: a link itself, nothing behind it. Get-ChildItem -Recurse would go through a junction.
function Get-Left([string]$Folder) {
    foreach ($item in @(Get-ChildItem -LiteralPath $Folder -Force)) {
        if ($item.PSIsContainer -and !($item.Attributes -band [IO.FileAttributes]::ReparsePoint)) { Get-Left $item.FullName }
        $item.FullName
    }
}

$other = $null
try {
    New-StandIn
    $before = @(Get-StandIn)

    # A folder that somebody made before us, with links that lead out of it.
    New-Item -ItemType Directory -Force -Path $data | Out-Null
    Set-Content "$data\planted.txt" 'not ours'
    Set-ItemProperty "$data\planted.txt" -Name IsReadOnly -Value $true
    $outside = Join-Path $env:TEMP 'outside-the-data-folder'
    New-Item -ItemType Directory -Force -Path $outside | Out-Null
    Set-Content "$outside\theirs.txt" 'not ours either'
    $outsideList = (Get-Acl -LiteralPath $outside).Sddl
    foreach ($link in "$dataRoot\a-link", "$data\a-link") { New-Item -ItemType Junction -Path $link -Target $outside | Out-Null }
    # A folder that is deleted and made again gets another number.
    $folderId = "$(& fsutil.exe file queryFileID $dataRoot)"

    Write-Host '== another preview is open'
    Start-OtherPreview
    Assert ((Invoke-Setup '0.0.1') -ne 0) 'setup says that it failed'
    Assert-SaysClose '0.0.1'
    Assert (!(Get-Service ControlSpawnCore -ErrorAction SilentlyContinue)) 'there is no service'
    Assert (!(Test-Path "$app\current") -and !(Test-Path "$app\incoming")) 'nothing was copied'
    Assert (Test-Path "$data\planted.txt") 'the data folder was left alone'
    Stop-OtherPreview

    Write-Host '== install'
    Assert ((Invoke-Setup '0.0.1') -eq 0) 'setup succeeds'
    Assert-Running 'current' '0.0.1'
    Assert-Shortcut 'current'
    Assert (!(Test-Path "$data\planted.txt") -and !(Test-Path "$dataRoot\a-link") -and !(Test-Path "$data\a-link")) 'what lay in the data folder before is gone'
    Assert ("$(& fsutil.exe file queryFileID $dataRoot)" -eq $folderId) 'the data folder was kept, not made again'
    Assert ((Get-Content "$outside\theirs.txt") -eq 'not ours either') 'what the links led to is still there'
    Assert ((Get-Acl -LiteralPath $outside).Sddl -eq $outsideList) 'and has the permissions it had'
    Assert (!(Test-Path "$app\current\unchecked")) 'the version that passed its check is not marked'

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
    Assert-Shortcut 'current'
    Assert-Password

    Write-Host '== go back'
    & powershell.exe -NoProfile -NonInteractive -ExecutionPolicy Bypass -File "$app\Configure-Preview.ps1" -Mode GoBack -InstallDir $app | Out-Host
    Assert ($LASTEXITCODE -eq 0) 'go back succeeds'
    Assert-Running 'previous' '0.0.1'
    Assert-Password
    Assert-Shortcut 'previous'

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

    Write-Host '== another preview that is opened while setup works'
    # Setup tries for some 15 seconds to move the older version away. A file held in it gives the time to open the other
    # preview after setup has looked for one and stopped the service.
    $held = [IO.File]::Open("$app\previous\version.txt", 'Open', 'Read', 'None')
    try {
        $setup = Start-Process -FilePath (Join-Path $Setups 'ControlSpawnPreviewSetup-0.0.1.exe') -ArgumentList '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART', "/LOG=$Setups\setup-0.0.1.log" -PassThru
        $null = $setup.Handle
        (Get-Service ControlSpawnCore).WaitForStatus('Stopped', [TimeSpan]::FromMinutes(3))
        Get-Process -Name controlspawn-core -ErrorAction SilentlyContinue | Wait-Process -Timeout 30
        Start-OtherPreview
    } finally { $held.Dispose() }
    $setup.WaitForExit()
    Assert ($setup.ExitCode -ne 0) 'setup says that it failed'
    Assert-SaysClose '0.0.1'
    Stop-OtherPreview
    # Windows may be starting it again by itself already.
    try { Start-Service ControlSpawnCore } catch { Write-Host "$_" }
    (Get-Service ControlSpawnCore).WaitForStatus('Running', [TimeSpan]::FromMinutes(2))
    Assert-Running 'previous' '0.0.2'
    Assert ((Invoke-Setup '0.0.2') -eq 0) 'a good setup works afterwards'
    Assert ((Invoke-Setup '0.0.1') -eq 0) 'and another'
    Assert-Running 'current' '0.0.1'

    Write-Host '== Windows starts a core that failed again, while setup works'
    # Its restart comes after 5, 15 or 60 seconds, and setup must not trip over it.
    foreach ($wait in 0, 3, 10) {
        Stop-Process -Name controlspawn-core -Force
        Start-Sleep -Seconds $wait
        Assert ((Invoke-Setup '0.0.2') -eq 0) "a good setup works $wait seconds after the core failed"
        Assert-Running 'current' '0.0.2'
    }

    Write-Host '== Windows starts a failed core again at the moment when setup stops it'
    $slipped = 0
    foreach ($wait in 0, 500, 1000, 1500) {
        # A plain stop first, as setup had it once. It has to go wrong, or this test misses the moment.
        Stop-CoreByFailure $wait
        try {
            if ((Get-Service ControlSpawnCore).Status -ne 'Stopped') { Stop-Service ControlSpawnCore }
            Start-Sleep -Seconds 4
            $came = (Get-Service ControlSpawnCore).Status -ne 'Stopped'
        } catch { Write-Host "$_"; $came = $true }
        Write-Host "A plain stop $wait ms after the core failed: $(if ($came) { 'it came back' } else { 'it held' })."
        if ($came) { $slipped++ }

        if ((Get-Service ControlSpawnCore).Status -eq 'Stopped') { Start-Service ControlSpawnCore }
        (Get-Service ControlSpawnCore).WaitForStatus('Running', [TimeSpan]::FromMinutes(1))
        Stop-CoreByFailure $wait
        Invoke-StopCore
        Start-Sleep -Seconds 4
        Assert ((Get-Service ControlSpawnCore).Status -eq 'Stopped') "stopped by setup $wait ms after it failed, the core stays down"
        Assert ((Invoke-Setup '0.0.2') -eq 0) 'and setup works'
        Assert-Running 'current' '0.0.2'
    }
    Assert ($slipped -gt 0) "a plain stop goes wrong at that moment ($slipped of 4 times)"

    Write-Host '== a setup that is cut off while it works'
    Stop-SetupHalfway '0.0.1'
    Assert ((Invoke-Setup '0.0.2') -eq 0) 'the next setup works'
    Assert-Running 'current' '0.0.2'
    Stop-SetupHalfway '0.0.1'
    & powershell.exe -NoProfile -NonInteractive -ExecutionPolicy Bypass -File "$app\Configure-Preview.ps1" -Mode GoBack -InstallDir $app | Out-Host
    Assert ($LASTEXITCODE -eq 0) 'and so does "Go back"'
    Assert-Running 'previous' '0.0.2'
    Assert ((Invoke-Setup '0.0.1') -eq 0) 'a good setup works afterwards'
    Assert-Running 'current' '0.0.1'

    Write-Host '== the power goes between the two moves'
    # "current" is now "previous", and the new one is still "incoming". The service points at what isn't there.
    $clock = [Diagnostics.Stopwatch]::StartNew()
    Stop-Service ControlSpawnCore
    Get-Process -Name controlspawn-core -ErrorAction SilentlyContinue | Wait-Process -Timeout 30
    Write-Host "The core and its plugins took $([Math]::Round($clock.Elapsed.TotalSeconds, 1)) s to stop."
    Remove-Item -LiteralPath "$app\previous" -Recurse -Force
    Move-Item -LiteralPath "$app\current" -Destination "$app\previous"
    New-Item -ItemType Directory -Path "$app\incoming" | Out-Null
    Assert ((Invoke-Setup '0.0.3') -ne 0) 'setup says that it failed'
    Assert-Running 'previous' '0.0.1'
    Assert-Password
    Assert ((Invoke-Setup '0.0.2') -eq 0) 'a good setup works afterwards'
    Assert-Running 'current' '0.0.2'

    Write-Host '== the power goes before the new version passed its check'
    # "previous" holds 0.0.1, which worked. The mark says that "current" never did, so it is not the one to keep.
    Set-Content -LiteralPath "$app\current\unchecked" -Value 'pretend'
    Assert ((Invoke-Setup '0.0.3') -ne 0) 'setup says that it failed'
    Assert-Running 'previous' '0.0.1'
    Assert ((Invoke-Setup '0.0.2') -eq 0) 'a good setup works afterwards'
    Assert-Running 'current' '0.0.2'

    Write-Host '== uninstall'
    $sid = (New-Object Security.Principal.NTAccount($account)).Translate([Security.Principal.SecurityIdentifier]).Value
    $profileFolder = (Get-CimInstance Win32_UserProfile -Filter "SID='$sid'").LocalPath
    # Links inside the profile, which Windows deletes, must not take along what they lead to.
    $kept = Join-Path $env:TEMP 'behind-a-link'
    New-Item -ItemType Directory -Force -Path $kept | Out-Null
    Set-Content "$kept\keep.txt" 'not the profile''s'
    $keptList = (Get-Acl -LiteralPath $kept).Sddl
    Assert ([bool]$profileFolder -and (Test-Path -LiteralPath $profileFolder)) "the service account has a profile ($profileFolder)"
    foreach ($place in $profileFolder, "$profileFolder\AppData\Local") {
        if (Test-Path -LiteralPath $place) { New-Item -ItemType Junction -Path "$place\link-out" -Target $kept | Out-Null }
    }
    $stranger = Start-Stranger
    Assert ((Get-Owner $stranger) -eq $sid) 'a program from outside our folders runs under the service''s account'
    $pendingBefore = @(Get-Pending)
    Start-Process -FilePath "$app\unins000.exe" -ArgumentList '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART', "/LOG=$Setups\uninstall.log" -Wait
    # The uninstaller goes on in a copy of itself, which may take a moment longer.
    for ($try = 0; $try -lt 60 -and (Test-Path $app); $try++) { Start-Sleep -Seconds 1 }
    Assert (!(Get-Service ControlSpawnCore -ErrorAction SilentlyContinue)) 'the service is gone'
    Assert (!(Test-Path $app)) 'the program folder is gone'
    Assert (!(Test-Path $dataRoot)) 'the data folder is gone'
    Assert (!(Test-Path "$env:ProgramData\Microsoft\Windows\Start Menu\Programs\Control Spawn Preview")) 'the Start menu folder is gone'
    Assert (!(Test-Path 'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\{5B0E8C2A-9D47-4F16-A3C1-7E2B6D94F058}_is1')) 'it is off the list of installed programs'
    Assert (!(Get-Process -Name (@('controlspawn-core', 'ControlSpawn-Preview') + $plugins) -ErrorAction SilentlyContinue)) 'nothing of it runs'
    Assert (!(Get-Process -Id $stranger -ErrorAction SilentlyContinue)) 'and nothing runs under its account any more'
    # Windows can hold on to the account's registry until the next restart. So there are two good ends: the profile is
    # gone, or all that is left of it goes at that restart.
    $record = "HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion\ProfileList\$sid"
    $added = @(Get-Pending | Where-Object { $_ -notin $pendingBefore })
    Assert (!(Test-Path $record)) "Windows' record of the service account's profile is gone"
    Assert ((Test-Path -LiteralPath "$kept\keep.txt") -and (Get-Content "$kept\keep.txt") -eq 'not the profile''s') 'what a link in the profile led to is still there'
    Assert ((Get-Acl -LiteralPath $kept).Sddl -eq $keptList) 'and has the permissions it had'
    if (!(Test-Path -LiteralPath $profileFolder)) {
        Assert (!(Get-CimInstance Win32_UserProfile -Filter "SID='$sid'")) "the service account's profile is gone"
        Assert ($added.Count -eq 0) "nothing was put on the list for the next restart ($added)"
        Write-Host "END: the profile and its files are gone, with the key for the locked passwords ($profileFolder)"
    } else {
        $log = Join-Path $env:TEMP 'ControlSpawnPreview-setup.log'
        Assert ([bool](Select-String -LiteralPath $log -SimpleMatch 'goes at the next restart' -Quiet)) 'the uninstaller says that the rest goes at the next restart'
        $ours = '^(\*\d+)?\\\?\?\\' + [regex]::Escape($profileFolder) + '(\\[^|]*)?\|$'
        $foreign = @($added | Where-Object { $_ -notmatch $ours })
        Assert ($foreign.Count -eq 0) "only what is in the profile was put on the list, to be deleted ($foreign)"
        $listed = @($added | ForEach-Object { ($_ -replace '^(\*\d+)?\\\?\?\\', '').TrimEnd('|') })
        $missing = @(@(Get-Left $profileFolder) + $profileFolder | Where-Object { $_ -notin $listed })
        Assert ($missing.Count -eq 0) "all that is left is on the list (missing: $missing)"
        $early = @(for ($i = 0; $i -lt $listed.Count; $i++) {
            for ($j = $i + 1; $j -lt $listed.Count; $j++) {
                if ($listed[$j].StartsWith("$($listed[$i])\", 'OrdinalIgnoreCase')) { $listed[$i]; break }
            }
        })
        Assert ($early.Count -eq 0) "each folder comes after what is in it (too early: $early)"

        Assert ((Invoke-Setup '0.0.2') -ne 0) 'a new setup says that it failed'
        Assert ([bool](Select-String -LiteralPath "$Setups\setup-0.0.2.log" -SimpleMatch 'Restart the PC first.' -Quiet)) 'it says to restart the PC first'
        Assert (!(Get-Service ControlSpawnCore -ErrorAction SilentlyContinue)) 'it made no service'
        Assert (!(Test-Path $app) -and !(Test-Path $dataRoot)) 'and no program or data folder'
        Write-Host "END: what is left of the profile goes at the next restart ($($listed.Count) on the list)."
        Write-Host 'NOT TESTED: the restart itself. This runner cannot be restarted.'
    }

    Write-Host '== a second uninstall while Windows still holds the service'
    # An open Services window does that. The service is made by hand, because the real one is gone by now.
    & sc.exe create ControlSpawnCore binPath= "$app\current\controlspawn-core.exe" obj= $account start= demand | Out-Host
    Assert ($LASTEXITCODE -eq 0) 'the service was made'
    $handle = (Get-Service ControlSpawnCore).ServiceHandle
    try {
        foreach ($time in 'first', 'second') {
            & powershell.exe -NoProfile -NonInteractive -ExecutionPolicy Bypass -File "$PSScriptRoot\Configure-Preview.ps1" -Mode Uninstall -InstallDir $app | Out-Host
            Assert ($LASTEXITCODE -eq 0) "the $time uninstall works"
            Assert (Test-Path 'HKLM:\SYSTEM\CurrentControlSet\Services\ControlSpawnCore') 'Windows still holds the service'
        }
    } finally { $handle.Dispose() }
    for ($try = 0; $try -lt 20 -and (Get-Service ControlSpawnCore -ErrorAction SilentlyContinue); $try++) { Start-Sleep -Seconds 1 }
    Assert (!(Get-Service ControlSpawnCore -ErrorAction SilentlyContinue)) 'it goes when nothing holds it any more'

    Write-Host '== today''s app'
    $after = @(Get-StandIn)
    $changes = @(Compare-Object $before $after)
    $changes | Format-List | Out-Host
    Assert ($changes.Count -eq 0) 'the ControlSpawn service and its files are as they were'
} finally {
    if ($other -and !$other.HasExited) { Stop-Process -Id $other.Id -Force }
    Write-Host '== what Windows wrote down about the service'
    Get-WinEvent -FilterHashtable @{ LogName = 'System'; ProviderName = 'Service Control Manager' } -MaxEvents 400 -ErrorAction SilentlyContinue |
        Where-Object { $_.Message -like '*Control Spawn Core*' } | Sort-Object TimeCreated | Select-Object -Last 80 |
        ForEach-Object { Write-Host "$($_.TimeCreated.ToString('HH:mm:ss.fff')) $($_.Id) $($_.Message -replace '\s+', ' ')" }
    foreach ($log in "$env:TEMP\ControlSpawnPreview-setup.log", "$data\core.log") {
        if (Test-Path $log) { Write-Host "== $log"; Get-Content $log -Tail 60 }
    }
}
