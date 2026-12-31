# Sets up, goes back and removes the preview's core service. Run by its installer and its "Go back" shortcut, on the PC
# where it is installed. Windows PowerShell 5.1, and plain ASCII, which it reads without guessing.
#
# It knows one service, ControlSpawnCore, and its own two folders. Today's app, its service "ControlSpawn" and the fans
# are none of its business.
[CmdletBinding()]
param(
    [Parameter(Mandatory)][ValidateSet('Prepare', 'Install', 'GoBack', 'Uninstall')][string]$Mode,
    [Parameter(Mandatory)][string]$InstallDir,
    # Keeps the window open, so that the user can read how it went.
    [switch]$Pause
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

$InstallDir = [IO.Path]::GetFullPath($InstallDir).TrimEnd('\')
$current = Join-Path $InstallDir 'current'
$previous = Join-Path $InstallDir 'previous'
# Setup copies the new version here, and it is moved into place only when it is all there.
$incoming = Join-Path $InstallDir 'incoming'
# A version is renamed to this before it is deleted, so that "current" and "previous" are never half there.
$dropped = Join-Path $InstallDir 'dropped'
# A file in a version that hasn't passed its check. It moves with its folder.
$unchecked = 'unchecked'
# An unpacked preview's core has the pipe that the service needs. Exit code 3, so that setup can say it too.
$closeOther = 'Close the other preview first.'
# Exit code 4. The .iss has the same words.
$restartFirst = "Restart the PC first. Choose Restart, not Shut down. Windows still has to delete what is left of the preview's old service profile when it starts, and would delete the new one with it."
$dataRoot = Join-Path ([Environment]::GetFolderPath('CommonApplicationData')) 'Control Spawn Preview'
$data = Join-Path $dataRoot 'core'
$serviceName = 'ControlSpawnCore'
# Where Windows puts the profile of the service's account.
$ourProfile = Join-Path $env:SystemRoot "ServiceProfiles\$serviceName"
$account = "NT SERVICE\$serviceName"
$serviceKey = "HKLM:\SYSTEM\CurrentControlSet\Services\$serviceName"
$coreExe = 'controlspawn-core.exe'
$windowExe = 'ControlSpawn-Preview.exe'

$admin = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
if (!$admin) {
    if ($Mode -ne 'GoBack') { throw 'This needs administrator rights.' }
    $again = '-NoProfile -ExecutionPolicy Bypass -File "{0}" -Mode GoBack -InstallDir "{1}" -Pause' -f $PSCommandPath, $InstallDir
    Start-Process -FilePath "$env:SystemRoot\System32\WindowsPowerShell\v1.0\powershell.exe" -ArgumentList $again -Verb RunAs
    exit 0
}

function Invoke-Sc([string[]]$Arguments) {
    & "$env:SystemRoot\System32\sc.exe" @Arguments | Out-Host
    if ($LASTEXITCODE -ne 0) { throw "sc.exe $($Arguments -join ' ') failed ($LASTEXITCODE)." }
}

function Get-ImagePath([string]$Folder) {
    '"{0}" --service --data "{1}"' -f (Join-Path $Folder $coreExe), $data
}

# The folder the service runs from: current, previous, or nothing when there is no service.
function Get-ServiceFolder {
    if (!(Test-Path $serviceKey)) { return $null }
    $image = (Get-ItemProperty $serviceKey).ImagePath
    foreach ($folder in $current, $previous) {
        if ($image -eq (Get-ImagePath $folder)) { return $folder }
    }
    # The path without the rest is what a setup leaves that broke off right after making the service.
    if ($image.Trim('"') -eq (Join-Path $current $coreExe)) { return $current }
    throw "Refusing to touch the service $serviceName, which isn't ours ($image)."
}

# Stops the core, and keeps it stopped until Start-Core. A core that failed is started again by Windows after 5, 15 or 60
# seconds. That would come in the middle of our work, and only a disabled service stays down.
# -Leaving: for the uninstaller, which can meet a service that is marked for deletion already (1072).
function Stop-Core([switch]$Leaving) {
    $service = Get-Service -Name $serviceName -ErrorAction SilentlyContinue
    if ($service) {
        try { Invoke-Sc @('config', $serviceName, 'start=', 'disabled') } catch { if (!$Leaving -or $LASTEXITCODE -ne 1072) { throw } }
        # Not Stop-Service: it gives up on a service that is just starting.
        $clock = [Diagnostics.Stopwatch]::StartNew(); $why = ''
        for ($service.Refresh(); $service.Status -ne 'Stopped'; $service.Refresh()) {
            if ($clock.Elapsed.TotalSeconds -ge 60) { throw "The core service did not stop. It is $($service.Status). $why" }
            if ($service.Status -eq 'Running') { try { $service.Stop() } catch { $why = "$_" } }
            Start-Sleep -Milliseconds 250
        }
    }
    # The window, a core it started and their plugins. Only what runs from our two folders.
    $ours = @(Get-Process | Where-Object { $_.Path -and ($_.Path.StartsWith("$current\", 'OrdinalIgnoreCase') -or $_.Path.StartsWith("$previous\", 'OrdinalIgnoreCase')) })
    foreach ($process in $ours) {
        Stop-Process -Id $process.Id -Force -ErrorAction SilentlyContinue
        if (!$process.WaitForExit(30000)) { throw "$($process.Name) did not end." }
    }
}

# A core that doesn't run from our folders. Through WMI, which also tells where another account's program lies.
function Assert-NoOtherCore {
    $others = @(Get-CimInstance Win32_Process -Filter "Name='$coreExe'" | Where-Object { $_.ExecutablePath -and !$_.ExecutablePath.StartsWith("$current\", 'OrdinalIgnoreCase') -and !$_.ExecutablePath.StartsWith("$previous\", 'OrdinalIgnoreCase') })
    if ($others.Count) { throw $closeOther }
}

# Why the last try to start a core did not count, for the message.
$script:trouble = ''

# The core answers only our window, so the window beside it asks. It says hello and nothing else, and ends with 0 for an
# answer and 1 for none. Anything else means that the window itself did not work, which says nothing about the core.
function Test-Answer([string]$Folder) {
    $runtime = 'A missing Microsoft Visual C++ runtime (x64) is one possible cause.'
    try {
        $ask = Start-Process -FilePath (Join-Path $Folder $windowExe) -ArgumentList '--core-answers' -PassThru
        # Windows PowerShell only learns the exit code when the handle was taken before the end.
        $null = $ask.Handle
        if (!$ask.WaitForExit(15000)) {
            $ask.Kill()
            $script:trouble = "The window, which asks the core, did not finish, so the core is untested. $runtime"
            return $false
        }
        if ($ask.ExitCode -eq 0) { return $true }
        if ($ask.ExitCode -eq 1) {
            $script:trouble = 'The core did not answer the window.'
        } else {
            $script:trouble = "The window, which asks the core, failed (exit code $($ask.ExitCode)), so the core is untested. $runtime"
        }
    } catch {
        $script:trouble = "The window, which asks the core, could not be started, so the core is untested: $_"
    }
    return $false
}

# Points the service at one of the two folders and starts it. True when it answers within a minute.
function Start-Core([string]$Folder) {
    # Not through sc.exe: Windows PowerShell loses the quotes inside an argument.
    Set-ItemProperty $serviceKey -Name ImagePath -Value (Get-ImagePath $Folder)
    Invoke-Sc @('config', $serviceName, 'start=', 'auto')
    $script:trouble = 'The core service did not stay running.'
    try { Start-Service -Name $serviceName } catch { Write-Warning "$_"; $script:trouble = 'The core service did not start.'; return $false }
    $until = (Get-Date).AddSeconds(60)
    do {
        if ((Get-Service -Name $serviceName).Status -eq 'Running' -and (Test-Answer $Folder)) { return $true }
        Start-Sleep -Seconds 1
    } while ((Get-Date) -lt $until)
    return $false
}

function Set-Shortcut([string]$Folder) {
    $path = Join-Path ([Environment]::GetFolderPath('CommonPrograms')) 'Control Spawn Preview\Control Spawn Preview.lnk'
    if (!(Test-Path -LiteralPath $path)) { return }
    $link = (New-Object -ComObject WScript.Shell).CreateShortcut($path)
    $link.TargetPath = Join-Path $Folder $windowExe
    $link.WorkingDirectory = $Folder
    $link.Save()
}

function Assert-NotLink([string]$Folder) {
    if ((Get-Item -LiteralPath $Folder -Force).Attributes -band [IO.FileAttributes]::ReparsePoint) { throw "$Folder is a link. Remove it first." }
}

# Anybody may make folders in ProgramData. A link among them would lead an admin's changes somewhere else.
function Assert-NoLinks([string]$Folder) {
    if (!(Test-Path -LiteralPath $Folder)) { return }
    $all = @(Get-Item -LiteralPath $Folder -Force) + @(Get-ChildItem -LiteralPath $Folder -Recurse -Force)
    if (@($all | Where-Object { $_.Attributes -band [IO.FileAttributes]::ReparsePoint }).Count) { throw "$Folder holds a link. Remove it first." }
}

function Remove-Folder([string]$Folder) {
    if (!(Test-Path -LiteralPath $Folder)) { return }
    Assert-NoLinks $Folder
    # A virus scanner can hold a file for a moment.
    for ($try = 1; ; $try++) {
        try { Remove-Item -LiteralPath $Folder -Recurse -Force; return }
        catch { if ($try -ge 15) { throw }; Start-Sleep -Seconds 1 }
    }
}

function Move-Folder([string]$From, [string]$To) {
    for ($try = 1; ; $try++) {
        try { [IO.Directory]::Move($From, $To); return }
        catch { if ($try -ge 15) { throw }; Start-Sleep -Seconds 1 }
    }
}

# A list of its own for the folder, with nothing from ProgramData, where every user may read and make files. SYSTEM and
# admins have it all, and the core, when named, may change what is in it. By SID: Windows translates the names.
function Protect-Folder([string]$Folder, [string]$Core = '') {
    $acl = New-Object Security.AccessControl.DirectorySecurity
    $acl.SetAccessRuleProtection($true, $false)
    $acl.SetOwner((New-Object Security.Principal.SecurityIdentifier('S-1-5-32-544')))
    $rights = @{ 'S-1-5-18' = 'FullControl'; 'S-1-5-32-544' = 'FullControl' }
    if ($Core) { $rights[$Core] = 'Modify' }
    foreach ($sid in $rights.Keys) {
        $identity = New-Object Security.Principal.SecurityIdentifier($sid)
        $acl.AddAccessRule((New-Object Security.AccessControl.FileSystemAccessRule($identity, $rights[$sid], 'ContainerInherit,ObjectInherit', 'None', 'Allow')))
    }
    # A new folder is made with the list at once: with ProgramData's, users could get in for a moment.
    [IO.Directory]::CreateDirectory($Folder, $acl) | Out-Null
    Set-Acl -LiteralPath $Folder -AclObject $acl
}

# Only known once the service is there.
function Get-CoreSid {
    (New-Object Security.Principal.NTAccount($account)).Translate([Security.Principal.SecurityIdentifier]).Value
}

function Register-Core {
    if (!(Test-Path $serviceKey)) {
        # Made with its low account at once, so it is never a SYSTEM service, not even for a moment.
        Invoke-Sc @('create', $serviceName, 'binPath=', (Join-Path $current $coreExe), 'obj=', $account, 'start=', 'demand')
    }
    # Start-Core lets it start again.
    Invoke-Sc @('config', $serviceName, 'obj=', $account, 'start=', 'disabled', 'DisplayName=', 'Control Spawn Core (preview)')
    Invoke-Sc @('description', $serviceName, 'Control Spawn preview: runs the plugins. It has no fans.')
    Invoke-Sc @('sidtype', $serviceName, 'unrestricted')
    # Windows takes every other privilege out of the service's token.
    Invoke-Sc @('privs', $serviceName, 'SeChangeNotifyPrivilege')
    Invoke-Sc @('failure', $serviceName, 'reset=', '86400', 'actions=', 'restart/5000/restart/15000/restart/60000')
    Invoke-Sc @('failureflag', $serviceName, '1')
}

# A file held open inside a folder: the folder can't be renamed then, nor turned into a link, which takes an empty one.
# Not even by a program that opened the folder before it was locked. The file goes when it is closed.
function Open-Pin([string]$Folder) {
    $name = Join-Path $Folder "setup-$([Guid]::NewGuid().ToString('N')).lock"
    New-Object IO.FileStream($name, [IO.FileMode]::CreateNew, [IO.FileAccess]::Write, [IO.FileShare]::None, 4096, [IO.FileOptions]::DeleteOnClose)
}

function Test-Link([string]$Path) {
    [bool]((Get-Item -LiteralPath $Path -Force).Attributes -band [IO.FileAttributes]::ReparsePoint)
}

# Takes a folder from whoever made it: it belongs to admins and has its parent's list. /L: a link itself, never what it
# points at.
function Reset-Access([string]$Folder) {
    foreach ($change in @('/setowner', '*S-1-5-32-544'), @('/reset')) {
        & "$env:SystemRoot\System32\icacls.exe" $Folder @change /L /Q | Out-Host
        if ($LASTEXITCODE -ne 0) { throw "$Folder could not be locked ($LASTEXITCODE)." }
    }
}

# Deletes what is in a locked and pinned folder, all but $Keep. A link goes itself, and is never followed: not
# Remove-Item -Recurse, which in Windows PowerShell can delete what a link points at.
function Clear-Folder([string]$Folder, [string]$Keep) {
    foreach ($item in @(Get-ChildItem -LiteralPath $Folder -Force)) {
        if ($item.FullName -eq $Keep) { continue }
        if ($item.Attributes -band [IO.FileAttributes]::ReadOnly) { $item.Attributes = $item.Attributes -band -bnot [IO.FileAttributes]::ReadOnly }
        if ($item.PSIsContainer -and !(Test-Link $item.FullName)) {
            Reset-Access $item.FullName
            $pin = Open-Pin $item.FullName
            # Looked at again: it could have become a link before the pin was there.
            try { if (!(Test-Link $item.FullName)) { Clear-Folder $item.FullName $pin.Name } } finally { $pin.Dispose() }
        }
        # A virus scanner can hold a file for a moment.
        for ($try = 1; ; $try++) {
            try {
                if ($item.PSIsContainer) { [IO.Directory]::Delete($item.FullName) } else { [IO.File]::Delete($item.FullName) }
                break
            } catch { if ($try -ge 15) { throw }; Start-Sleep -Seconds 1 }
        }
    }
}

# A data folder from before we were installed isn't ours. Anybody may make one in ProgramData, though nobody but Windows
# and admins can move ProgramData itself. Ours is never deleted and made again: in between, somebody could plant a link
# at its name, and the core would get rights where that points. It is locked and emptied where it stands. Gives back the
# pin, to hold until the core is set up.
function Clear-DataFolder {
    if (Test-Path -LiteralPath $dataRoot) {
        Assert-NotLink $dataRoot
        Reset-Access $dataRoot
    } else {
        Protect-Folder $dataRoot
    }
    $pin = Open-Pin $dataRoot
    # Only now: with the pin in it, it can't be swapped for a link any more.
    Assert-NotLink $dataRoot
    Protect-Folder $dataRoot
    Clear-Folder $dataRoot $pin.Name
    Assert-NoLinks $dataRoot
    return $pin
}

# Deletes "current" or "previous". The rename is one step, so a power cut leaves the whole folder or none of it.
function Remove-Version([string]$Folder) {
    Remove-Folder $dropped
    if (!(Test-Path -LiteralPath $Folder)) { return }
    Move-Folder $Folder $dropped
    Remove-Folder $dropped
}

function Install-Core {
    if (!(Test-Path -LiteralPath (Join-Path $incoming $coreExe))) { throw 'The new version is not there.' }
    Assert-NoOtherCore
    $from = Get-ServiceFolder
    # "previous" stays as it is after "Go back", where it is what runs. So it does after a setup that broke off half way,
    # as in a power cut: "current" is gone then, or never passed its check.
    $unfinished = (Test-Path -LiteralPath (Join-Path $previous $coreExe)) -and
        (!(Test-Path -LiteralPath (Join-Path $current $coreExe)) -or (Test-Path -LiteralPath (Join-Path $current $unchecked)))
    $keep = $from -eq $previous -or $unfinished
    # Where the version to fall back to lies. It moves on the way.
    $old = $from
    if ($from -and $keep) { $old = $previous }
    $pin = $null
    try {
        Stop-Core
        if ($keep) {
            Remove-Version $current
        } elseif (Test-Path -LiteralPath $current) {
            Remove-Version $previous
            Move-Folder $current $previous
            if ($from) { $old = $previous }
        }
        # The core lets in the window beside it, and only with a hash listed here. Under Program Files, so only admins
        # can change the list. It moves with its folder, so that "Go back" finds the matching one. Both files are written
        # before the move, so that "current" is whole as soon as it is there.
        $hash = (Get-FileHash -LiteralPath (Join-Path $incoming $windowExe) -Algorithm SHA256).Hash
        Set-Content -LiteralPath (Join-Path $incoming 'window-hashes.txt') -Value $hash
        Set-Content -LiteralPath (Join-Path $incoming $unchecked) -Value 'This version has not passed its check.'
        Move-Folder $incoming $current
        if ($null -eq $from) { $pin = Clear-DataFolder } else { Assert-NoLinks $dataRoot }
        Register-Core
        $sid = Get-CoreSid
        Protect-Folder $dataRoot
        # Again, now that only admins can put one there.
        Assert-NoLinks $dataRoot
        Protect-Folder $data $sid
        Protect-Folder (Join-Path $data 'secrets') $sid
        Set-Shortcut $current
        # On a first install the new window could be opened before there was a service, and start a core of its own.
        Stop-Core
        if (!(Start-Core $current)) {
            # It can have been opened since we looked.
            Assert-NoOtherCore
            throw "The new version failed its check. $script:trouble See $(Join-Path $data 'core.log')."
        }
        # Should it stay, the next setup only keeps the older version instead of this one.
        Remove-Item -LiteralPath (Join-Path $current $unchecked) -Force -ErrorAction SilentlyContinue
    } catch {
        $why = $_
        $runs = $false
        # Whatever went wrong, the user keeps what worked before.
        if ($old) {
            try {
                Stop-Core
                $runs = Start-Core $old
                Set-Shortcut $old
            } catch { Write-Warning "The version from before: $_" }
        }
        if ($runs) { throw "$why The version from before runs again." }
        throw $why
    } finally {
        if ($pin) { $pin.Dispose() }
    }
}

function Restore-Previous {
    $from = Get-ServiceFolder
    if ($null -eq $from) { throw 'The preview is not installed.' }
    # A setup that was cut off can have left it stopped.
    if ($from -eq $previous -and (Get-Service -Name $serviceName).Status -eq 'Running') { Write-Host 'This is the earlier version already.'; return }
    foreach ($needed in $coreExe, $windowExe) {
        if (!(Test-Path -LiteralPath (Join-Path $previous $needed))) { throw 'There is no earlier version to go back to.' }
    }
    Assert-NoOtherCore
    Stop-Core
    if (!(Start-Core $previous)) {
        $earlier = $script:trouble
        Stop-Core
        # A setup that was cut off can have left no newer version, or half of one.
        foreach ($needed in $coreExe, $windowExe) {
            if (!(Test-Path -LiteralPath (Join-Path $current $needed))) { throw "The earlier version failed its check, and there is no newer one. $earlier" }
        }
        $runs = Start-Core $current
        Assert-NoOtherCore
        if (!$runs) { throw "Neither version passed its check. Earlier: $earlier Newer: $script:trouble" }
        throw "The earlier version failed its check, so the newer one runs again. $earlier"
    }
    Set-Shortcut $previous
    Write-Host 'The earlier version runs again. Open Control Spawn Preview from the Start menu.'
}

# The service, the window and its list of hashes are safe only where users can't write. Setup's /DIR could say otherwise.
function Assert-InProgramFiles {
    $programs = [Environment]::GetFolderPath('ProgramFiles') + '\'
    if (!$InstallDir.StartsWith($programs, 'OrdinalIgnoreCase')) { throw "The preview installs only under $programs, not in $InstallDir." }
}

# Windows keeps the account's registry loaded after the service is gone, and its files can't be deleted then. Only for a
# service's own account (S-1-5-80), never for a person's.
function Dismount-Registry([string]$Sid) {
    if ($Sid -notmatch '^S-1-5-80(-\d+){5}$') { throw "$Sid is not a service's account." }
    # What reg.exe says about a failure must not end the script: the profile may go all the same.
    $ErrorActionPreference = 'Continue'
    foreach ($hive in "HKU\${Sid}_Classes", "HKU\$Sid") {
        $said = @(& "$env:SystemRoot\System32\reg.exe" unload $hive 2>&1) | Select-Object -First 1
        Write-Host "Unloading ${hive}: $LASTEXITCODE $said"
    }
}

# Before anything of the profile goes on the list for the restart: it has to be the one folder that is ours. The
# comparison with $ourProfile also rules out an empty path, a drive's root, another place and another name.
function Assert-OurProfile([string]$Folder, [string]$Recorded) {
    if (!$Folder -or !$Recorded) { throw 'Windows names no folder for it.' }
    $full = [IO.Path]::GetFullPath($Folder)
    if ($full -ne [IO.Path]::GetFullPath([Environment]::ExpandEnvironmentVariables($Recorded))) { throw "$Folder is not where Windows has it ($Recorded)." }
    if ($full -ne $ourProfile) { throw "$Folder is not $ourProfile." }
    if (Test-Link $full) { throw "$Folder is a link." }
}

# What a process whose owner can't be read is: 'ended', 'protected' or 'unknown'. Windows itself says which ones it
# protects. Not by name or path, because a program can fake both.
function Get-Hidden([int]$Id) {
    if (!('ControlSpawn.Protection' -as [type])) {
        Add-Type -Namespace ControlSpawn -Name Protection -MemberDefinition @'
[DllImport("kernel32.dll", SetLastError = true)] static extern IntPtr OpenProcess(uint access, bool inherit, uint id);
[DllImport("kernel32.dll", SetLastError = true)] static extern bool GetProcessInformation(IntPtr process, int what, out uint level, int size);
[DllImport("kernel32.dll")] static extern bool GetExitCodeProcess(IntPtr process, out uint code);
[DllImport("kernel32.dll")] static extern bool CloseHandle(IntPtr handle);
public static string Of(uint id) {
    // 0x1000: PROCESS_QUERY_LIMITED_INFORMATION, allowed for protected ones too. 87: there is no such process.
    IntPtr process = OpenProcess(0x1000, false, id);
    if (process == IntPtr.Zero) return Marshal.GetLastWin32Error() == 87 ? "ended" : "unknown";
    try {
        uint code, level;
        // 259: still running.
        if (GetExitCodeProcess(process, out code) && code != 259) return "ended";
        // 7: ProcessProtectionLevelInfo. 0xFFFFFFFE: not protected.
        return GetProcessInformation(process, 7, out level, 4) && level != 0xFFFFFFFE ? "protected" : "unknown";
    } finally { CloseHandle(process); }
}
'@
    }
    [ControlSpawn.Protection]::Of($Id)
}

# Ends every program that runs under the service's account, wherever it lies. Stop-Core knows only our folders, and a core
# that somebody broke into could have started something else. False when one stays, also when a program hides its owner:
# a wrong alarm only leaves the folder there.
function Stop-Account([string]$Sid) {
    if ($Sid -notmatch '^S-1-5-80(-\d+){5}$') { throw "$Sid is not a service's account." }
    # So that no program can hide its owner from us.
    [Diagnostics.Process]::EnterDebugMode()
    $clock = [Diagnostics.Stopwatch]::StartNew()
    while ($true) {
        $left = @(); $hidden = @()
        # 0 and 4 are Windows itself.
        foreach ($process in Get-CimInstance Win32_Process | Where-Object { $_.ProcessId -notin 0, 4 }) {
            $owner = Invoke-CimMethod -InputObject $process -MethodName GetOwnerSid -ErrorAction SilentlyContinue
            if ($owner -and $owner.Sid) { if ($owner.Sid -eq $Sid) { $left += $process } }
            elseif ((Get-Hidden $process.ProcessId) -eq 'unknown') { $hidden += $process }
        }
        if (!$left.Count -and !$hidden.Count) { return $true }
        if ($clock.Elapsed.TotalSeconds -ge 30) {
            if ($left.Count) { Write-Warning "Still running under the service's account: $($left.Name -join ', ')." }
            if ($hidden.Count) { Write-Warning "Hides who it runs as: $(@($hidden | ForEach-Object { "$($_.Name) ($($_.ProcessId))" }) -join ', ')." }
            return $false
        }
        foreach ($process in $left) {
            Write-Host "Ending $($process.Name) ($($process.ProcessId)), which runs under the service's account."
            Stop-Process -Id $process.ProcessId -Force -ErrorAction SilentlyContinue
        }
        Start-Sleep -Milliseconds 500
    }
}

# Deletes what it can, from the inside out, and puts the rest on Windows' own list for its next start, which is then in
# an order that works. A link is taken itself and never followed. False when something could not be put there.
function Remove-AtRestart([IO.FileSystemInfo]$Item) {
    $all = $true
    $path = $Item.FullName
    $isFolder = $Item -is [IO.DirectoryInfo]
    if ($isFolder -and !($Item.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
        try {
            # Windows' list holds plain paths, and the restart follows them with full rights. So nobody but admins may
            # swap a folder on the way for a link until then. The profile itself has its lock already.
            if ($path -ne $ourProfile) { Reset-Access $path }
            if (Test-Link $path) { throw 'It became a link.' }
            foreach ($inner in @(Get-ChildItem -LiteralPath $path -Force)) {
                if (!(Remove-AtRestart $inner)) { $all = $false }
            }
        } catch { Write-Warning "Could not look into ${path}: $_"; $all = $false }
    }
    try {
        # A read-only file can't be deleted.
        if ($Item.Attributes -band [IO.FileAttributes]::ReadOnly) { $Item.Attributes = $Item.Attributes -band -bnot [IO.FileAttributes]::ReadOnly }
        if ($isFolder) { [IO.Directory]::Delete($path) } else { [IO.File]::Delete($path) }
    } catch {
        # No target: delete. 4: at the next start. \\?\ takes a path of any length.
        if (![ControlSpawn.Restart]::MoveFileEx("\\?\$path", [IntPtr]::Zero, 4)) {
            Write-Warning "$path can't be put on the list for the next restart (error $([Runtime.InteropServices.Marshal]::GetLastWin32Error()))."
            $all = $false
        }
    }
    return $all
}

# Whether something of our profile is still on that list. The restart would take a new install's profile with it.
function Test-RestartPending {
    $value = (Get-ItemProperty 'HKLM:\SYSTEM\CurrentControlSet\Control\Session Manager').PSObject.Properties['PendingFileRenameOperations']
    if (!$value) { return $false }
    # Pairs of lines: what, and its new name, which is empty for a delete. The last empty one can be missing.
    $lines = @($value.Value)
    for ($i = 0; $i -lt $lines.Count; $i += 2) {
        if ($i + 1 -lt $lines.Count -and $lines[$i + 1]) { continue }
        $path = $lines[$i] -replace '^(\*\d+)?\\\?\?\\', ''
        if ($path -eq $ourProfile -or $path.StartsWith("$ourProfile\", 'OrdinalIgnoreCase')) { return $true }
    }
    return $false
}

# The account's profile holds what Windows keeps for the boxed plugins, and the key for the locked passwords. After the
# service has ended, Windows can hold on to it until the next restart. $Alone: nothing runs under that account any more.
function Remove-Profile([string]$Sid, [bool]$Alone) {
    $left = Get-CimInstance Win32_UserProfile -Filter "SID='$Sid'"
    if (!$left) { return }
    $folder = $left.LocalPath
    # Read now: Windows' record can go while the files stay.
    $record = "HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion\ProfileList\$Sid"
    $recorded = if (Test-Path $record) { (Get-ItemProperty $record).ProfileImagePath }
    Dismount-Registry $Sid
    $clock = [Diagnostics.Stopwatch]::StartNew()
    while ($true) {
        # Not as an error that ends a command: each of those is a line in the log, once for every try.
        $problem = $null
        Get-CimInstance Win32_UserProfile -Filter "SID='$Sid'" | Remove-CimInstance -ErrorAction SilentlyContinue -ErrorVariable problem
        # Windows' record of it can go while its files stay.
        if (!(Test-Path -LiteralPath $folder)) {
            Write-Host "The service's profile was gone after $([int]$clock.Elapsed.TotalSeconds) s."
            return
        }
        if ($clock.Elapsed.TotalSeconds -ge 5) {
            $why = if ($problem) { "$($problem[0])" } else { "$folder is still there." }
            Write-Warning "The service's profile can't be deleted yet: $why"
            break
        }
        Start-Sleep -Seconds 1
    }
    # A program that still runs there could turn what is on the list into a link to something else.
    if (!$Alone) { Write-Warning "The service's profile stays in $folder."; return }
    Assert-OurProfile $folder $recorded
    Protect-Folder $folder
    if (!('ControlSpawn.Restart' -as [type])) {
        # The target is an IntPtr: PowerShell would hand a string an empty text instead of nothing.
        Add-Type -Namespace ControlSpawn -Name Restart -MemberDefinition '[DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)] public static extern bool MoveFileEx(string from, IntPtr to, int flags);'
    }
    # With a file missing from the list the folder stays, and then so does Windows' record of it.
    if (!(Remove-AtRestart (Get-Item -LiteralPath $folder -Force))) { Write-Warning "Part of the service's profile stays in $folder."; return }
    if (Test-Path $record) { Remove-Item -LiteralPath $record -Recurse -Force }
    Write-Host "What is left of the service's profile goes at the next restart: $folder"
}

function Uninstall-Core {
    $sid = $null
    if ($null -ne (Get-ServiceFolder)) { $sid = Get-CoreSid }
    Stop-Core -Leaving
    if (Test-Path $serviceKey) {
        & "$env:SystemRoot\System32\sc.exe" delete $serviceName | Out-Host
        # 1072: marked for deletion already. Windows removes it when the last window on it closes.
        if ($LASTEXITCODE -notin 0, 1072) { throw "sc.exe delete $serviceName failed ($LASTEXITCODE)." }
    }
    # Whatever goes wrong with the profile, the typed-in keys below still have to go.
    if ($sid) { try { Remove-Profile $sid (Stop-Account $sid) } catch { Write-Warning "The service's profile stays: $_" } }
    # Settings and typed-in keys of the preview. Nothing of today's app is in here.
    Remove-Folder $dataRoot
}

$code = 0
# Setup runs this hidden, so without a record a failure leaves no reason anywhere.
try { Start-Transcript -LiteralPath (Join-Path $env:TEMP 'ControlSpawnPreview-setup.log') -Append | Out-Null } catch { Write-Warning "No log: $_" }
try {
    switch ($Mode) {
        # Before setup copies anything: no restart owed, is the service name free or ours, and its pipe not taken?
        'Prepare' {
            Assert-InProgramFiles
            if (Test-RestartPending) { throw $restartFirst }
            Get-ServiceFolder | Out-Null; Assert-NoOtherCore; Remove-Folder $incoming; Remove-Folder $dropped
        }
        'Install' { Install-Core }
        'GoBack' { Restore-Previous }
        'Uninstall' { Uninstall-Core }
    }
} catch {
    Write-Error -ErrorRecord $_ -ErrorAction Continue
    $code = if ($_.Exception.Message.StartsWith($closeOther)) { 3 } elseif ($_.Exception.Message -eq $restartFirst) { 4 } else { 1 }
}
# Whatever went wrong, a service that stays behind starts with Windows again.
if (($code -ne 0 -or $Mode -in 'Install', 'GoBack') -and (Test-Path $serviceKey) -and (Get-ItemProperty $serviceKey).Start -eq 4) {
    try { if (Get-ServiceFolder) { Invoke-Sc @('config', $serviceName, 'start=', 'auto') } } catch { Write-Warning "$_" }
}
try { Stop-Transcript | Out-Null } catch { Write-Verbose 'No log to close.' }
if ($Pause) { Read-Host 'Press Enter to close' | Out-Null }
exit $code
