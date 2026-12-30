# Supervised crash test for the fan handback (about 1.5 minutes). Runs the REAL service on this PC, twice, and kills it
# each time the way a crash would. The Fan Guard should then write the saved BIOS fan settings back and read them back.
# Run 1 saves the BIOS settings for this boot (or reuses them). Run 2 is the restart after a crash: it must reuse them.
#
# The script sends no commands: the service only takes them from the verified app, so a script can't change fan modes.
# It doesn't need to. Each run starts its fan curves at 100%, so expect the fans to speed up for about 20 s, then
# return to their normal BIOS speed after each kill. The script checks the logs and prints PASS or FAIL. It fails if the
# service never took the fans before the kill, so a run where nothing changed can't pass.
#
# Best run soon after a PC restart, before anything else has driven the fans.
# Sleep / Fast Startup check: run this, put the PC to sleep (or shut down with Fast Startup on), start it, run this
# again. The boot in the log lines should match the first run, with "Using" and no new "Saved" line.
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
$out = Join-Path $root 'docs\live-crash-handback.txt'
$isAdmin = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
if (-not $isAdmin) { Write-Host "NOT ADMIN - open PowerShell with 'Run as administrator'" -ForegroundColor Red; exit 1 }

$exe = Join-Path $root 'src\ControlSpawn.Service\bin\Debug\net10.0-windows\ControlSpawn.Service.exe'
$logs = Join-Path $env:ProgramData 'Control Spawn\logs'
if (-not (Test-Path $exe)) { Write-Host "Missing $exe - run dotnet build ControlSpawn.sln -c Debug first" -ForegroundColor Red; exit 1 }
$installed = Get-Service ControlSpawn -ErrorAction SilentlyContinue
$wasRunning = $installed -and $installed.Status -eq 'Running'
if ($wasRunning) { Stop-Service ControlSpawn; Write-Host 'Stopped the installed Control Spawn service (restarted at the end)' }
"Crash handback test $(Get-Date)" | Out-File $out -Encoding utf8
function Log($m, $color = 'Gray') { $m | Out-File $out -Append -Encoding utf8; Write-Host $m -ForegroundColor $color }

# Fan log lines written since $since. Lines are JSON; the time is read as text so PowerShell 5 and 7 agree.
function FanLines($since) {
  Get-ChildItem $logs -File -ErrorAction SilentlyContinue | Where-Object { $_.LastWriteTime -ge $since.LocalDateTime.AddMinutes(-1) } | Get-Content |
    ForEach-Object {
      if ($_ -match '"time":"([^"]+)"') {
        $time = [DateTimeOffset]::Parse($Matches[1], [Globalization.CultureInfo]::InvariantCulture)
        if ($time -ge $since) { try { $line = $_ | ConvertFrom-Json; [pscustomobject]@{ Time = $time; Level = $line.level; Message = [string]$line.message } } catch { } }
      }
    } | Where-Object { $_.Message -match 'BIOS fan|No fan settings|Fans may not|heartbeat|were lost|did not go back' } | Sort-Object Time
}

$failures = @()
try {
  foreach ($run in 1, 2) {
    $started = [DateTimeOffset]::UtcNow
    $p = Start-Process $exe -ArgumentList '--console' -PassThru -WindowStyle Hidden
    Write-Host "Run ${run}: service started. The fans should speed up..." -ForegroundColor Yellow
    # The service only logs "Saved" or "Using" right before its first fan write. Without it, the kill would test nothing.
    $took = $false
    for ($i = 0; $i -lt 30 -and -not $took; $i++) {
      Start-Sleep -Seconds 1
      if ($p.HasExited) { break }
      $took = [bool](FanLines $started | Where-Object { $_.Message -match '^(Saved|Using) the BIOS fan settings|were lost' })
    }
    if (-not $took) { $failures += "Run ${run}: the service never took the fans (no 'Saved' or 'Using' line in 30 s)"; Stop-Process -Id $p.Id -Force -ErrorAction SilentlyContinue; break }
    Start-Sleep -Seconds 10
    Stop-Process -Id $p.Id -Force
    Write-Host "Run ${run}: service killed. The fans should return to BIOS speed now." -ForegroundColor Yellow
    Start-Sleep -Seconds 5
    $lines = @(FanLines $started)
    foreach ($l in $lines) { Log "Run ${run}  $($l.Time.ToString('HH:mm:ss'))  $($l.Level)  $($l.Message)" }
    if (-not ($lines | Where-Object { $_.Message -match 'restored and read back' })) { $failures += "Run ${run}: no 'restored and read back' line from the Fan Guard" }
    if ($lines | Where-Object { $_.Message -match 'Fans may not|were lost|did not go back' }) { $failures += "Run ${run}: a handback warning (see above)" }
    if ($run -eq 2 -and ($lines | Where-Object { $_.Message -match '^Saved the BIOS fan settings' })) { $failures += 'Run 2: saved the chip again instead of reusing the settings' }
  }
} catch { $failures += "Test stopped: $($_.Exception.Message)" }
finally {
  Get-Process ControlSpawn.Service, ControlSpawn.FanGuard -ErrorAction SilentlyContinue | Where-Object { $_.Path -like "$root*" } | Stop-Process -Force
  if ($wasRunning) { Start-Service ControlSpawn; Write-Host 'Restarted the installed Control Spawn service' }
  if ($failures.Count -eq 0) { Log 'PASS: both crashes handed the fans back to their saved BIOS settings, read back from the chip.' 'Green' }
  else { foreach ($f in $failures) { Log "FAIL: $f" 'Red' } }
  Write-Host "Saved to $out. Also listen: the fans should have sounded normal after each kill." -ForegroundColor Cyan
  if ($failures.Count -gt 0) { exit 1 }
}
