# Drives a `--features ui-tour` build and saves one PNG per tour step.
param([string]$Exe, [string]$Out)
$ErrorActionPreference = 'Stop'

New-Item -ItemType Directory -Force $Out | Out-Null
$dir = (Resolve-Path $Out).Path
$env:LW_TOUR_DIR = $dir
if ($env:MESSAGE -match '\[shots:([^\]]+)\]') { $env:LW_TOUR_ONLY = $Matches[1] }

Add-Type -AssemblyName System.Drawing
Add-Type @'
using System; using System.Runtime.InteropServices;
public static class Dpi { [DllImport("user32.dll")] public static extern bool SetProcessDPIAware(); }
'@
[Dpi]::SetProcessDPIAware() | Out-Null
Add-Type -AssemblyName System.Windows.Forms
# Runners default to 1024x768; the app needs a desktop-sized screen.
try { Set-DisplayResolution -Width 1920 -Height 1080 -Force } catch { Write-Host "resolution unchanged: $_" }
$screen = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
Write-Host "screen: $screen"

$app = Start-Process (Resolve-Path $Exe).Path -PassThru `
  -RedirectStandardError "$dir/stderr.log" -RedirectStandardOutput "$dir/stdout.log"
$deadline = (Get-Date).AddMinutes(8)
while (-not (Test-Path "$dir/done") -and -not $app.HasExited -and (Get-Date) -lt $deadline) {
  $flag = Get-ChildItem $dir -Filter *.ready | Select-Object -First 1
  if (-not $flag) { Start-Sleep -Milliseconds 100; continue }
  Start-Sleep -Milliseconds 400
  $bmp = New-Object System.Drawing.Bitmap $screen.Width, $screen.Height
  $g = [System.Drawing.Graphics]::FromImage($bmp)
  $g.CopyFromScreen($screen.Location, [System.Drawing.Point]::Empty, $screen.Size)
  $bmp.Save("$dir/$($flag.BaseName).png", [System.Drawing.Imaging.ImageFormat]::Png)
  $g.Dispose(); $bmp.Dispose()
  Write-Host $flag.BaseName
  Remove-Item $flag.FullName
}
$finished = Test-Path "$dir/done"
if (-not $app.HasExited) { $app.Kill() }
Get-ChildItem "$env:APPDATA/Clash-Projects/LastWave/logs" -ErrorAction SilentlyContinue | Copy-Item -Destination $dir
Get-Content "$dir/stderr.log" -Tail 40
Remove-Item "$dir/done", "$dir/*.ready" -ErrorAction SilentlyContinue
if (-not $finished) { throw 'the tour did not finish' }
