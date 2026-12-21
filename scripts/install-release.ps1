# One-line installer for Graphite on Windows 10/11 (64-bit).
#   irm https://raw.githubusercontent.com/sergerprojects/graphite/main/scripts/install-release.ps1 | iex
# Downloads the latest installer and runs it for the current user (no admin needed).
$ErrorActionPreference = 'Stop'

if (-not [Environment]::Is64BitOperatingSystem) { throw 'Graphite needs 64-bit Windows 10 or 11.' }

$url = 'https://github.com/sergerprojects/graphite/releases/latest/download/Graphite-windows-x64-setup.exe'
$file = Join-Path $env:TEMP 'Graphite-windows-x64-setup.exe'

function Assert-GraphiteClosed {
  if (Get-Process -Name 'Graphite' -ErrorAction SilentlyContinue) {
    throw 'Finish and save your recording, then quit Graphite and try again.'
  }
}
Assert-GraphiteClosed
Write-Host 'Downloading Graphite...'
Invoke-WebRequest -Uri $url -OutFile $file -UseBasicParsing
Unblock-File $file
Assert-GraphiteClosed
Write-Host 'Installing...'
$installer = Start-Process -FilePath $file -ArgumentList '/S' -Wait -PassThru
Remove-Item $file -ErrorAction SilentlyContinue
if ($installer.ExitCode -ne 0) { throw 'Installation stopped. Check that Graphite is closed and retry.' }

Write-Host 'Done. Open Graphite from the Start menu.'
