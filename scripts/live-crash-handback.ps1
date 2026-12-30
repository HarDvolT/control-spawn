# Supervised crash test for the fan handback (about 1 minute). Runs the REAL service on this PC, twice:
# each run sets Silent on the Radiator and Case fans, then the script kills the service the way a crash would.
# The Fan Guard should then write the saved BIOS fan settings back and read them back.
# Run 1 also saves the BIOS settings for this boot. Run 2 is the restart after a crash: it must reuse them.
# Expect the fans to go quiet for about 15 s, then return to their normal BIOS speed after each kill.
# Best run soon after a PC restart, before anything else has driven the fans.
# Sleep / Fast Startup check: run this, put the PC to sleep (or shut down with Fast Startup on), start it, run this
# again. The boot shown in the log lines should match the first run, with no new 'Saved the BIOS fan settings' line.
# It leaves both fan groups on Silent in your settings: set them back in the app afterwards.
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
function Log($m) { $m | Out-File $out -Append -Encoding utf8; Write-Host $m }

try {
  foreach ($run in 1, 2) {
    $started = Get-Date
    $p = Start-Process $exe -ArgumentList '--console' -PassThru -WindowStyle Hidden
    Start-Sleep -Seconds 6
    $c = New-Object System.IO.Pipes.NamedPipeClientStream('.', 'controlspawn', [System.IO.Pipes.PipeDirection]::InOut); $c.Connect(5000)
    $w = New-Object System.IO.StreamWriter($c); $w.AutoFlush = $true; $r = New-Object System.IO.StreamReader($c)
    $w.WriteLine('{"id":1,"command":"hello","args":{"version":1,"client":"app"}}'); $null = $r.ReadLine()
    foreach ($g in 'Radiator', 'Case fans') { $w.WriteLine('{"id":2,"command":"setFanMode","args":{"group":"' + $g + '","mode":"Silent"}}'); $null = $r.ReadLine() }
    $c.Dispose()
    Write-Host "Run ${run}: Silent for 15 s - listen to the fans..." -ForegroundColor Yellow
    Start-Sleep -Seconds 15
    Stop-Process -Id $p.Id -Force
    Write-Host "Run ${run}: service killed. The fans should return to BIOS speed now." -ForegroundColor Yellow
    Start-Sleep -Seconds 4
  }
} catch { Log "Test stopped: $($_.Exception.Message)" }
finally {
  Get-Process ControlSpawn.Service, ControlSpawn.FanGuard -ErrorAction SilentlyContinue | Where-Object { $_.Path -like "$root*" } | Stop-Process -Force
  # What the service saved and what the Fan Guard wrote and read back, from this test only.
  Get-ChildItem $logs -File -ErrorAction SilentlyContinue | Where-Object { $_.LastWriteTime -ge (Get-Date).AddMinutes(-3) } |
    Get-Content | ForEach-Object { try { $_ | ConvertFrom-Json } catch { } } |
    Where-Object { $_.message -match 'BIOS fan|Fans may not|heartbeat|were lost|did not go back' } | ForEach-Object { Log "$($_.time)  $($_.level)  $($_.message)" }
  if ($wasRunning) { Start-Service ControlSpawn; Write-Host 'Restarted the installed Control Spawn service' }
  Write-Host "Saved to $out. Pass: two 'restored and read back' lines, and at most one 'Saved the BIOS fan settings' line." -ForegroundColor Cyan
}
