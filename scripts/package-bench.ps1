# Builds a portable folder with the benchmarks and the pairing tool for a machine without Rust.
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
$out = Join-Path $root 'dist\tether-bench'
Push-Location $root
try {
  # A static C runtime, so the other machine needs no Visual C++ package.
  $env:RUSTFLAGS = '-C target-feature=+crt-static'
  cargo build --release --target-dir target\portable -p bench
  if ($LASTEXITCODE) { throw 'building bench failed' }
  cargo build --release --target-dir target\portable -p media --example encode_stats
  if ($LASTEXITCODE) { throw 'building encode_stats failed' }
  cargo build --release --target-dir target\portable -p net --example devices
  if ($LASTEXITCODE) { throw 'building devices failed' }
} finally { Remove-Item Env:RUSTFLAGS -ErrorAction SilentlyContinue; Pop-Location }
New-Item -ItemType Directory -Force $out | Out-Null
Copy-Item "$root\target\portable\release\bench.exe", "$root\target\portable\release\examples\encode_stats.exe", "$root\target\portable\release\examples\devices.exe", "$root\scripts\pc-benchmark.cmd" $out -Force
foreach ($dll in 'avcodec-63', 'avutil-61', 'swresample-7') { Copy-Item "$root\third_party\ffmpeg\bin\$dll.dll" $out -Force }
Copy-Item "$root\third_party\ffmpeg\LICENSE.txt" "$out\FFmpeg-LICENSE.txt" -Force
Compress-Archive -Path $out -DestinationPath "$out.zip" -Force
Write-Host "Created $out.zip"
