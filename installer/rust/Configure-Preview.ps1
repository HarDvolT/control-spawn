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
$dataRoot = Join-Path ([Environment]::GetFolderPath('CommonApplicationData')) 'Control Spawn Preview'
$data = Join-Path $dataRoot 'core'
$serviceName = 'ControlSpawnCore'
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

function Stop-Core {
    $service = Get-Service -Name $serviceName -ErrorAction SilentlyContinue
    if ($service -and $service.Status -ne 'Stopped') {
        Stop-Service -Name $serviceName
        (Get-Service -Name $serviceName).WaitForStatus('Stopped', [TimeSpan]::FromSeconds(60))
    }
    # The window, a core it started and their plugins. Only what runs from our two folders.
    $ours = @(Get-Process | Where-Object { $_.Path -and ($_.Path.StartsWith("$current\", 'OrdinalIgnoreCase') -or $_.Path.StartsWith("$previous\", 'OrdinalIgnoreCase')) })
    foreach ($process in $ours) {
        Stop-Process -Id $process.Id -Force -ErrorAction SilentlyContinue
        if (!$process.WaitForExit(30000)) { throw "$($process.Name) did not end." }
    }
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
    New-Item -ItemType Directory -Force -Path $Folder | Out-Null
    $acl = New-Object Security.AccessControl.DirectorySecurity
    $acl.SetAccessRuleProtection($true, $false)
    $acl.SetOwner((New-Object Security.Principal.SecurityIdentifier('S-1-5-32-544')))
    $rights = @{ 'S-1-5-18' = 'FullControl'; 'S-1-5-32-544' = 'FullControl' }
    if ($Core) { $rights[$Core] = 'Modify' }
    foreach ($sid in $rights.Keys) {
        $identity = New-Object Security.Principal.SecurityIdentifier($sid)
        $acl.AddAccessRule((New-Object Security.AccessControl.FileSystemAccessRule($identity, $rights[$sid], 'ContainerInherit,ObjectInherit', 'None', 'Allow')))
    }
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
    Invoke-Sc @('config', $serviceName, 'obj=', $account, 'start=', 'auto', 'DisplayName=', 'Control Spawn Core (preview)')
    Invoke-Sc @('description', $serviceName, 'Control Spawn preview: runs the plugins. It has no fans.')
    Invoke-Sc @('sidtype', $serviceName, 'unrestricted')
    # Windows takes every other privilege out of the service's token.
    Invoke-Sc @('privs', $serviceName, 'SeChangeNotifyPrivilege')
    Invoke-Sc @('failure', $serviceName, 'reset=', '86400', 'actions=', 'restart/5000/restart/15000/restart/60000')
    Invoke-Sc @('failureflag', $serviceName, '1')
}

# A data folder from before we were installed isn't ours, and could hold anything. A user may have made it, so it is
# locked before anybody looks inside: otherwise a link could be swapped in between the look and the deleting.
function Remove-StrangeData {
    if (!(Test-Path -LiteralPath $dataRoot)) { return }
    Assert-NotLink $dataRoot
    Protect-Folder $dataRoot
    # Once more: it can't be swapped any longer, but it could have been before the lock.
    Assert-NotLink $dataRoot
    if (@(Get-ChildItem -LiteralPath $dataRoot -Force).Count) {
        # What is inside may still belong to that user. /L: a link itself, never what it points at.
        foreach ($change in @('/setowner', '*S-1-5-32-544'), @('/reset')) {
            & "$env:SystemRoot\System32\icacls.exe" "$dataRoot\*" @change /T /L /Q | Out-Host
            if ($LASTEXITCODE -ne 0) { throw "$dataRoot could not be locked ($LASTEXITCODE)." }
        }
    }
    Remove-Folder $dataRoot
}

function Install-Core {
    if (!(Test-Path -LiteralPath (Join-Path $incoming $coreExe))) { throw 'The new version is not there.' }
    $from = Get-ServiceFolder
    # Where the version that ran until now lies. It moves on the way.
    $old = $from
    try {
        Stop-Core
        # "previous" is the version that ran until now. After "Go back" that already is what lies there.
        if ($from -eq $previous) {
            Remove-Folder $current
        } elseif (Test-Path -LiteralPath $current) {
            Remove-Folder $previous
            Move-Folder $current $previous
            if ($from) { $old = $previous }
        }
        Move-Folder $incoming $current
        # The core lets in the window beside it, and only with a hash listed here. Under Program Files, so only admins
        # can change the list. It moves with its folder, so that "Go back" finds the matching one.
        $hash = (Get-FileHash -LiteralPath (Join-Path $current $windowExe) -Algorithm SHA256).Hash
        Set-Content -LiteralPath (Join-Path $current 'window-hashes.txt') -Value $hash
        if ($null -eq $from) { Remove-StrangeData }
        Register-Core
        Assert-NoLinks $dataRoot
        $sid = Get-CoreSid
        Protect-Folder $dataRoot
        Protect-Folder $data $sid
        Protect-Folder (Join-Path $data 'secrets') $sid
        Set-Shortcut $current
        if (!(Start-Core $current)) { throw "The new version failed its check. $script:trouble See $(Join-Path $data 'core.log')." }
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
    }
}
function Restore-Previous {
    $from = Get-ServiceFolder
    if ($null -eq $from) { throw 'The preview is not installed.' }
    if ($from -eq $previous) { Write-Host 'This is the earlier version already.'; return }
    foreach ($needed in $coreExe, $windowExe) {
        if (!(Test-Path -LiteralPath (Join-Path $previous $needed))) { throw 'There is no earlier version to go back to.' }
    }
    Stop-Core
    if (!(Start-Core $previous)) {
        $earlier = $script:trouble
        Stop-Core
        if (!(Start-Core $current)) { throw "Neither version passed its check. Earlier: $earlier Newer: $script:trouble" }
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

# The account's profile holds what Windows keeps for the boxed plugins, and the key for the locked passwords. After the
# service has ended, Windows can hold on to it for a while.
function Remove-Profile([string]$Sid) {
    $left = Get-CimInstance Win32_UserProfile -Filter "SID='$Sid'"
    if (!$left) { return }
    $folder = $left.LocalPath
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
        if ($clock.Elapsed.TotalSeconds -ge 15) {
            $why = if ($problem) { "$($problem[0])" } else { "$folder is still there." }
            Write-Warning "The service's profile stays: $why"
            break
        }
        Start-Sleep -Seconds 1
    }
    # Who holds it: "Loaded" means Windows itself, with the account's registry. Else a program with a file open.
    try {
        $left = Get-CimInstance Win32_UserProfile -Filter "SID='$Sid'"
        $loaded = if ($left) { $left.Loaded } else { 'no record of it any more' }
        Write-Host "It is in $folder, Loaded: $loaded. Files in use:"
        $shown = 0
        foreach ($file in Get-ChildItem -LiteralPath $folder -Recurse -Force -File -ErrorAction SilentlyContinue) {
            try { [IO.File]::Open($file.FullName, 'Open', 'ReadWrite', 'None').Dispose() }
            catch { Write-Host "$($file.FullName): $($_.Exception.InnerException.Message)"; if (++$shown -ge 10) { break } }
        }
    } catch { Write-Warning "Could not look into it: $_" }
}

function Uninstall-Core {
    $sid = $null
    if ($null -ne (Get-ServiceFolder)) { $sid = Get-CoreSid }
    Stop-Core
    if (Test-Path $serviceKey) {
        & "$env:SystemRoot\System32\sc.exe" delete $serviceName | Out-Host
        # 1072: marked for deletion already. Windows removes it when the last window on it closes.
        if ($LASTEXITCODE -notin 0, 1072) { throw "sc.exe delete $serviceName failed ($LASTEXITCODE)." }
    }
    if ($sid) { Remove-Profile $sid }
    # Settings and typed-in keys of the preview. Nothing of today's app is in here.
    Remove-Folder $dataRoot
}

$code = 0
# Setup runs this hidden, so without a record a failure leaves no reason anywhere.
try { Start-Transcript -LiteralPath (Join-Path $env:TEMP 'ControlSpawnPreview-setup.log') -Append | Out-Null } catch { Write-Warning "No log: $_" }
try {
    switch ($Mode) {
        # Before setup copies anything: is the service name free or ours?
        'Prepare' { Assert-InProgramFiles; Get-ServiceFolder | Out-Null; Remove-Folder $incoming }
        'Install' { Install-Core }
        'GoBack' { Restore-Previous }
        'Uninstall' { Uninstall-Core }
    }
} catch {
    Write-Error -ErrorRecord $_ -ErrorAction Continue
    $code = 1
}
try { Stop-Transcript | Out-Null } catch { Write-Verbose 'No log to close.' }
if ($Pause) { Read-Host 'Press Enter to close' | Out-Null }
exit $code
