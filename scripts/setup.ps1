# Fetches pinned, checksum-verified build dependencies into third_party/. Safe to re-run.
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
$root = Split-Path $PSScriptRoot -Parent
$dir = Join-Path $root 'third_party'
New-Item -ItemType Directory -Force $dir | Out-Null

$packages = @(
  @{ Name = 'ffmpeg'
     Url  = 'https://github.com/BtbN/FFmpeg-Builds/releases/download/autobuild-2026-12-24-14-01/ffmpeg-n9.1-58-gdc3fa0e87b-win64-lgpl-shared-9.1.zip'
     Sha  = 'ef7f4a6d1a268cdff484d0d92d44746401b04aa2bfa6d3da08fd56f84417b9e5' },
  @{ Name = 'libclang'
     Url  = 'https://files.pythonhosted.org/packages/0b/2d/3f480b1e1d31eb3d6de5e3ef641954e5c67430d5ac93b7fa7e07589576c7/libclang-18.1.1-py2.py3-none-win_amd64.whl'
     Sha  = '4dd2d3b82fab35e2bf9ca717d7b63ac990a3519c7e312f19fa8e86dcc712f7fb' }
)

foreach ($p in $packages) {
  $dest = Join-Path $dir $p.Name
  $stamp = Join-Path $dest '.sha256'
  if ((Test-Path $stamp) -and ((Get-Content $stamp -Raw).Trim() -eq $p.Sha)) { Write-Host "$($p.Name): up to date"; continue }
  if (Test-Path $dest) { Remove-Item -Recurse -Force $dest }
  $zip = Join-Path $dir "$($p.Name).zip"
  Write-Host "$($p.Name): downloading"
  Invoke-WebRequest -UseBasicParsing $p.Url -OutFile $zip
  if ((Get-FileHash $zip -Algorithm SHA256).Hash.ToLower() -ne $p.Sha) { Remove-Item $zip; throw "$($p.Name): checksum mismatch" }
  $tmp = Join-Path $dir "$($p.Name).tmp"
  if (Test-Path $tmp) { Remove-Item -Recurse -Force $tmp }
  Expand-Archive $zip $tmp
  # FFmpeg archives hold one top-level folder; lift its contents up.
  $inner = @(Get-ChildItem $tmp)
  if ($inner.Count -eq 1 -and $inner[0].PSIsContainer) { Move-Item $inner[0].FullName $dest; Remove-Item -Recurse -Force $tmp } else { Move-Item $tmp $dest }
  Set-Content -Encoding ascii $stamp $p.Sha
  Remove-Item $zip
}

# Executables find the FFmpeg DLLs beside them.
foreach ($profile in 'debug', 'release') {
  foreach ($sub in '', 'deps', 'examples') {
    $out = Join-Path $root "target\$profile\$sub"
    New-Item -ItemType Directory -Force $out | Out-Null
    Copy-Item (Join-Path $dir 'ffmpeg\bin\*.dll') $out -Force
  }
}
Write-Host 'Setup complete.'
