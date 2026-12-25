# Builds a folder with Tether and its benchmarks, for a machine without Rust. It works as it is, and
# Install.cmd in it installs Tether. Also builds an .msi, which needs Python 3.12. The installer's list of files is in crates\app\src\install\files.rs.
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
$out = Join-Path $root 'dist\tether'
Push-Location $root
try {
  # A static C runtime, so the other machine needs no Visual C++ package.
  $env:RUSTFLAGS = '-C target-feature=+crt-static'
  cargo build --release --target-dir target\portable -p bench
  if ($LASTEXITCODE) { throw 'building bench failed' }
  cargo build --release --target-dir target\portable -p media --example encode_stats
  if ($LASTEXITCODE) { throw 'building encode_stats failed' }
  cargo build --release --target-dir target\portable -p tether
  if ($LASTEXITCODE) { throw 'building tether failed' }
} finally { Remove-Item Env:RUSTFLAGS -ErrorAction SilentlyContinue; Pop-Location }
New-Item -ItemType Directory -Force $out | Out-Null
Copy-Item "$root\target\portable\release\tether.exe", "$root\target\portable\release\bench.exe", "$root\target\portable\release\examples\encode_stats.exe", "$root\scripts\pc-benchmark.cmd", "$root\scripts\README.txt", "$root\installer\Install.cmd" $out -Force
foreach ($dll in 'avcodec-63', 'avutil-61', 'swresample-7') { Copy-Item "$root\third_party\ffmpeg\bin\$dll.dll" $out -Force }
Copy-Item "$root\third_party\ffmpeg\LICENSE.txt" "$out\FFmpeg-LICENSE.txt" -Force
# The signed driver for the second monitor. `tether` checks these files again before using them.
$driver = Join-Path $root 'third_party\vdd'
if (-not (Test-Path "$driver\MttVDD.inf")) {
  New-Item -ItemType Directory -Force $driver | Out-Null
  $source = 'https://github.com/VirtualDrivers/Virtual-Display-Driver'
  $zip = Join-Path $driver 'driver.zip'
  Invoke-WebRequest "$source/releases/download/26.12.3/VirtualDisplayDriver-x64.Driver.Only.zip" -OutFile $zip -UseBasicParsing
  if ((Get-FileHash $zip).Hash -ne '9238068C6288E05445381E7BFB111D71E1A554D44F5F9293D5156D181C83C066') { throw 'the driver download is not the expected file' }
  Expand-Archive $zip $driver -Force
  Invoke-WebRequest 'https://raw.githubusercontent.com/VirtualDrivers/Virtual-Display-Driver/HEAD/LICENSE' -OutFile "$driver\LICENSE.txt" -UseBasicParsing
}
New-Item -ItemType Directory -Force "$out\driver" | Out-Null
Copy-Item "$driver\MttVDD.*", "$driver\vdd_settings.xml", "$driver\LICENSE.txt" "$out\driver" -Force
Compress-Archive -Path $out -DestinationPath "$out.zip" -Force
Write-Host "Created $out.zip"
py -3.12 "$root\scripts\msi.py"
if ($LASTEXITCODE) { throw 'building the .msi failed' }
