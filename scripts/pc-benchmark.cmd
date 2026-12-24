@echo off
rem Runs every Phase 1 benchmark and saves the results in the results folder.
rem Animated test windows will cover the screen for about three minutes. Esc skips a run.
cd /d "%~dp0"
if not exist results mkdir results
set LOG=results\log.txt
echo Started %date% %time% > %LOG%

for %%C in (hevc av1) do (
  echo Encoder test: %%C
  echo ==== encode_stats %%C >> %LOG%
  encode_stats.exe --size 2560x1440 --fps 280 --mbps 100 --codec %%C --seconds 8 >> %LOG% 2>&1
  encode_stats.exe --size 2560x1440 --fps 280 --mbps 100 --codec %%C --seconds 4 --unpaced >> %LOG% 2>&1
  for %%P in (immediate vsync) do (
    echo Full pipeline: %%C %%P
    echo ==== loopback %%C %%P >> %LOG%
    bench.exe loopback --codec %%C --present %%P --seconds 20 --wait-gpu --fullscreen --csv results\pc-%%C-%%P.csv >> %LOG% 2>&1
  )
)
echo.
echo Done. Copy the results folder back to the laptop.
pause
