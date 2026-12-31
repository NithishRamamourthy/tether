export PATH="$ANDROID_HOME/platform-tools:$ANDROID_HOME/emulator:$ANDROID_HOME/cmdline-tools/latest/bin:$PATH"
export ANDROID_AVD_HOME="$HOME/.android/avd"; mkdir -p "$ANDROID_AVD_HOME"
echo no | avdmanager create avd -n t -k "system-images;android-34;google_apis;x86_64" --force | tail -3
emulator -avd t -no-window -no-audio -no-boot-anim -gpu swiftshader_indirect -no-snapshot -memory 3072 >/tmp/emu.log 2>&1 &
(sleep 20; tail -25 /tmp/emu.log) &
timeout 120 adb wait-for-device || { cat /tmp/emu.log; exit 1; }
for i in $(seq 1 120); do [ "$(adb shell getprop sys.boot_completed | tr -d '\r')" = 1 ] && break; sleep 2; done
adb root >/dev/null; sleep 4; adb wait-for-device
adb shell wm size 1920x1080; adb shell wm density 320
adb shell settings put global window_animation_scale 0
adb install -r android/app/build/outputs/apk/release/app-release.apk
python3 -m pip install -q pillow 2>&1 | tail -1
cat > /tmp/shot.py <<'PY'
import sys, io, base64
from PIL import Image
i = Image.open('/tmp/s.png').convert('RGB'); i.thumbnail((960, 960)); b = io.BytesIO(); i.save(b, 'JPEG', quality=62)
t = base64.b64encode(b.getvalue()).decode()
for k in range(0, len(t), 4000): print('SHOT64', sys.argv[1], t[k:k + 4000])
PY
cat > /tmp/focus.py <<'PY'
import sys
import xml.etree.ElementTree as T
r = T.fromstring(sys.stdin.read())
def words(n): return [x.get('text') or x.get('content-desc') for x in n.iter('node') if x.get('text') or x.get('content-desc')]
f = [n for n in r.iter('node') if n.get('focused') == 'true']
print('FOCUS', sys.argv[1], [(words(n)[:3], n.get('bounds')) for n in f])
PY
shot() { adb exec-out screencap -p > /tmp/s.png; python3 /tmp/shot.py "$1"; }
focus() { adb shell uiautomator dump /sdcard/u.xml >/dev/null 2>&1; adb shell cat /sdcard/u.xml | python3 /tmp/focus.py "$1"; }
key() { for k in "$@"; do adb shell input keyevent $k; sleep 0.6; done; }
adb logcat -c
adb shell am start -W -n app.tether/.MainActivity; sleep 6
shot home; focus home
key DPAD_UP DPAD_UP; focus tabs
key DPAD_RIGHT DPAD_CENTER; sleep 0.3; focus steam-waiting; sleep 3
focus steam-list; shot steam-list
key DPAD_RIGHT DPAD_DOWN; focus right-down
key DPAD_DOWN DPAD_DOWN DPAD_DOWN; focus far-down; shot far-down
key DPAD_CENTER; sleep 3; focus playing; shot playing
adb logcat -d -s TRY | tail -20
# A DualSense, as the kernel's own driver shows it.
python3 - > /tmp/ds.txt <<'PY'
import json
def axis(code, value, low, high): return {"code": code, "info": {"value": value, "minimum": low, "maximum": high, "fuzz": 0, "flat": 0, "resolution": 0}}
print(json.dumps({"id": 1, "command": "register", "name": "DualSense Wireless Controller", "vid": 0x054c, "pid": 0x0ce6, "bus": "bluetooth",
    "configuration": [{"type": 100, "data": [1, 3]}, {"type": 101, "data": [304, 305, 307, 308, 310, 311, 312, 313, 314, 315, 316, 317, 318]},
                      {"type": 103, "data": [0, 1, 2, 3, 4, 5, 16, 17]}],
    "abs_info": [axis(0, 128, 0, 255), axis(1, 128, 0, 255), axis(2, 0, 0, 255), axis(3, 128, 0, 255), axis(4, 128, 0, 255), axis(5, 0, 0, 255),
                 axis(16, 0, -1, 1), axis(17, 0, -1, 1)]}))
def out(*events): print(json.dumps({"id": 1, "command": "inject", "events": [x for e in events for x in e] + [0, 0, 0]}))
def wait(ms): print(json.dumps({"id": 1, "command": "delay", "duration": ms}))
def press(code, ms=250):
    out((1, code, 1)); wait(ms); out((1, code, 0)); wait(400)
wait(4000)
# Cross, circle, triangle, square, L1, R1, Create, Options, L3, R3, PS.
for code in (304, 305, 307, 308, 310, 311, 314, 315, 317, 318, 316): press(code)
out((3, 5, 200)); wait(200); out((3, 5, 0)); wait(300)
# Holding Options opens the menu.
press(315, 1500)
wait(12000)
press(305); wait(1500)
PY
adb push /tmp/ds.txt /data/local/tmp/ds.txt >/dev/null; adb logcat -c
(adb shell 'uinput /data/local/tmp/ds.txt; sleep 1' 2>&1 | head -5) &
sleep 23; shot menu; focus menu; sleep 14
adb logcat -d -s TRY | tail -70
key BACK; sleep 1; key BACK; sleep 1; focus back1; key BACK; sleep 3; focus back2; shot back
adb logcat -d | grep -E "FATAL|AndroidRuntime" | tail -20
# Pairing: does the sign move, and stop with the page?
spin() { for n in 1 2 3; do adb exec-out screencap -p > /tmp/p$n.png; sleep "$2"; done
python3 - "$1" <<'PY'
import sys
from PIL import Image, ImageChops
a = [Image.open(f'/tmp/p{n}.png').convert('RGB') for n in (1, 2, 3)]
print('SPIN', sys.argv[1], [ImageChops.difference(a[i], a[i + 1]).getbbox() for i in (0, 1)])
PY
}
adb shell settings put global animator_duration_scale 1
adb shell am force-stop app.tether; adb logcat -c
adb shell am start -W -n app.tether/.MainActivity --ez pair true; sleep 5
spin animated 0.1; shot pair; sleep 8; adb logcat -d -s TRY | tail -6
key HOME; adb logcat -c; sleep 12; echo "SEARCHES WHILE HIDDEN $(adb logcat -d -s TRY | grep -c search)"
adb shell settings put global animator_duration_scale 0; adb shell am force-stop app.tether
adb shell am start -W -n app.tether/.MainActivity --ez pair true; sleep 5
spin without-animations 1.2
adb logcat -d | grep -E "FATAL|AndroidRuntime" | tail -20
exit 0
