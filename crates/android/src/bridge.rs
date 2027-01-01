//! The functions that `Core.kt` calls.
//!
//! Nothing here may panic across the border, and nothing that Kotlin passes is trusted to be
//! well formed.

use crate::app::{App, SEPARATOR};
use crate::play::{Pad, Wishes};
use clipboard::Content;
use jni::JNIEnv;
use jni::objects::{JByteArray, JClass, JObject, JShortArray, JString};
use jni::sys::{jboolean, jbyteArray, jfloatArray, jint, jintArray, jlong, jobject, jstring};
use ndk::native_window::NativeWindow;
use net::discovery::Kind;
use proto::wire::{InputEvent, MouseButton, Pen, Phase, VideoCodec};
use std::ptr::null_mut;
use std::sync::OnceLock;
use stream::picture::Size;

static APP: OnceLock<App> = OnceLock::new();

fn text(env: &mut JNIEnv, value: &JString) -> String {
    env.get_string(value).map(Into::into).unwrap_or_default()
}

fn give(env: &JNIEnv, value: Option<String>) -> jstring {
    value
        .and_then(|value| env.new_string(value).ok())
        .map_or(null_mut(), |value| value.into_raw())
}

fn send(event: InputEvent) {
    if let Some(app) = APP.get() {
        app.send(&[event]);
    }
}

fn small(value: jint) -> i16 {
    value.clamp(i16::MIN.into(), i16::MAX.into()) as i16
}

fn positive(value: jint) -> u16 {
    value.clamp(0, u16::MAX.into()) as u16
}

/// Returns what went wrong, or null. Does nothing if it runs already.
#[unsafe(no_mangle)]
extern "system" fn Java_app_tether_Core_start(
    mut env: JNIEnv,
    _: JClass,
    folder: JString,
    key: JByteArray,
    name: JString,
) -> jstring {
    if APP.get().is_some() {
        return null_mut();
    }
    let (folder, name) = (text(&mut env, &folder), text(&mut env, &name));
    let key: Option<[u8; 32]> = env
        .convert_byte_array(key)
        .ok()
        .and_then(|key| key.try_into().ok());
    let Some(key) = key else {
        return give(&env, Some("the key of this device is damaged".into()));
    };
    match App::start(&folder, &key, &name) {
        Ok(app) => {
            let _ = APP.set(app);
            null_mut()
        }
        Err(error) => give(&env, Some(error.to_string())),
    }
}

/// Waits for news. For one thread only.
#[unsafe(no_mangle)]
extern "system" fn Java_app_tether_Core_next(env: JNIEnv, _: JClass) -> jstring {
    give(&env, APP.get().and_then(App::next))
}

/// The paired devices, one per line.
#[unsafe(no_mangle)]
extern "system" fn Java_app_tether_Core_devices(env: JNIEnv, _: JClass) -> jstring {
    let devices = APP.get().and_then(|app| app.node.store().devices().ok());
    let lines = devices.unwrap_or_default().into_iter().map(|device| {
        let (id, name) = (device.id, device.name);
        format!("{id}{SEPARATOR}{name}\n")
    });
    give(&env, Some(lines.collect()))
}

#[unsafe(no_mangle)]
extern "system" fn Java_app_tether_Core_pair(
    mut env: JNIEnv,
    _: JClass,
    target: JString,
    pin: JString,
) {
    let (target, pin) = (text(&mut env, &target), text(&mut env, &pin));
    if let Some(app) = APP.get() {
        app.pair(target, &pin);
    }
}

#[unsafe(no_mangle)]
extern "system" fn Java_app_tether_Core_forget(mut env: JNIEnv, _: JClass, id: JString) {
    if let (Some(app), Ok(id)) = (APP.get(), text(&mut env, &id).parse()) {
        let _ = app.node.store().remove(id);
    }
}

/// Where a device was before: addresses or names, with commas in between.
#[unsafe(no_mangle)]
extern "system" fn Java_app_tether_Core_know(
    mut env: JNIEnv,
    _: JClass,
    id: JString,
    addresses: JString,
) {
    let addresses = text(&mut env, &addresses);
    let known = addresses.split(',').filter(|a| !a.is_empty());
    if let (Some(app), Ok(id)) = (APP.get(), text(&mut env, &id).parse()) {
        app.know(id, known.map(Into::into).collect());
    }
}

/// Asks a device whether it is awake. The answer comes as news.
#[unsafe(no_mangle)]
extern "system" fn Java_app_tether_Core_look(mut env: JNIEnv, _: JClass, id: JString) {
    if let (Some(app), Ok(id)) = (APP.get(), text(&mut env, &id).parse()) {
        app.look(id);
    }
}

/// Wakes a device. How it goes comes as news.
#[unsafe(no_mangle)]
extern "system" fn Java_app_tether_Core_wake(mut env: JNIEnv, _: JClass, id: JString) {
    if let (Some(app), Ok(id)) = (APP.get(), text(&mut env, &id).parse()) {
        app.wake(id);
    }
}

#[unsafe(no_mangle)]
extern "system" fn Java_app_tether_Core_stopWaking(_: JNIEnv, _: JClass) {
    if let Some(app) = APP.get() {
        app.stop_waking();
    }
}

/// Opens the panel of a device and keeps it open. What it tells comes as news.
#[unsafe(no_mangle)]
extern "system" fn Java_app_tether_Core_panel(mut env: JNIEnv, _: JClass, id: JString) {
    if let (Some(app), Ok(id)) = (APP.get(), text(&mut env, &id).parse()) {
        app.open_panel(id);
    }
}

/// See `crates/panel/src/message.rs` for what can be asked.
#[unsafe(no_mangle)]
extern "system" fn Java_app_tether_Core_panelSend(mut env: JNIEnv, _: JClass, json: JString) {
    let json = text(&mut env, &json);
    if let Some(app) = APP.get() {
        app.ask_panel(json);
    }
}

#[unsafe(no_mangle)]
extern "system" fn Java_app_tether_Core_panelStop(_: JNIEnv, _: JClass) {
    if let Some(app) = APP.get() {
        app.close_panel();
    }
}

/// Shows a device on `surface`. How it goes comes as news.
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments)]
extern "system" fn Java_app_tether_Core_play(
    mut env: JNIEnv,
    _: JClass,
    id: JString,
    surface: JObject,
    av1: jboolean,
    decoder: JString,
    fps: jint,
    mbps: jint,
    audio: jboolean,
    width: jint,
    height: jint,
    second: jboolean,
    hdr: jboolean,
    clipboard: JString,
) -> jboolean {
    let (Some(app), Ok(id)) = (APP.get(), text(&mut env, &id).parse()) else {
        return 0;
    };
    // SAFETY: both come from the running JNI call, and Kotlin declares the object as a Surface.
    let window = unsafe { NativeWindow::from_surface(env.get_raw(), surface.as_raw()) };
    let Some(window) = window else {
        return 0;
    };
    let size = Some((positive(width), positive(height))).filter(|s| s.0 > 0 && s.1 > 0);
    let wishes = Wishes {
        codec: if av1 != 0 {
            VideoCodec::Av1
        } else {
            VideoCodec::Hevc
        },
        decoder: text(&mut env, &decoder),
        max_fps: positive(fps).max(1),
        max_mbps: positive(mbps),
        audio: audio != 0,
        second_monitor: size.filter(|_| second != 0),
        match_display: size.filter(|_| second == 0),
        hdr: hdr != 0,
        clipboard: Some(text(&mut env, &clipboard))
            .filter(|folder| !folder.is_empty())
            .map(Into::into),
    };
    app.play(id, window, wishes);
    1
}

/// Returns when nothing uses the surface any more.
#[unsafe(no_mangle)]
extern "system" fn Java_app_tether_Core_stop(_: JNIEnv, _: JClass) {
    if let Some(app) = APP.get() {
        app.stop();
    }
}

#[unsafe(no_mangle)]
extern "system" fn Java_app_tether_Core_key(
    _: JNIEnv,
    _: JClass,
    scan: jint,
    extended: jboolean,
    down: jboolean,
) {
    send(InputEvent::Key {
        scan: scan as u8,
        extended: extended != 0,
        down: down != 0,
    });
}

#[unsafe(no_mangle)]
extern "system" fn Java_app_tether_Core_text(
    mut env: JNIEnv,
    _: JClass,
    value: JString,
    shortcut: jboolean,
) {
    let value = text(&mut env, &value);
    if let Some(app) = APP.get()
        && let None = app.with_play(|play| play.text(&value, shortcut != 0))
    {
        let events: Vec<_> = value.chars().map(InputEvent::Text).collect();
        app.send(&events);
    }
}

/// 1 is the left button, 2 the right and 3 the middle one.
#[unsafe(no_mangle)]
extern "system" fn Java_app_tether_Core_button(_: JNIEnv, _: JClass, button: jint, down: jboolean) {
    let button = match button {
        1 => MouseButton::Left,
        2 => MouseButton::Right,
        3 => MouseButton::Middle,
        _ => return,
    };
    let down = down != 0;
    send(InputEvent::Button { button, down });
}

#[unsafe(no_mangle)]
extern "system" fn Java_app_tether_Core_moveBy(_: JNIEnv, _: JClass, dx: jint, dy: jint) {
    let (dx, dy) = (small(dx), small(dy));
    send(InputEvent::MoveBy { dx, dy });
}

/// 65535 is the right or bottom edge.
#[unsafe(no_mangle)]
extern "system" fn Java_app_tether_Core_moveTo(_: JNIEnv, _: JClass, x: jint, y: jint) {
    let (x, y) = (positive(x), positive(y));
    send(InputEvent::MoveTo { x, y });
}

/// The phases are down, move, up and cancel, from 0 on.
#[unsafe(no_mangle)]
extern "system" fn Java_app_tether_Core_touch(
    _: JNIEnv,
    _: JClass,
    finger: jint,
    phase: jint,
    x: jint,
    y: jint,
) {
    let finger = positive(finger);
    if usize::from(finger) >= InputEvent::FINGERS {
        return;
    }
    send(InputEvent::Touch {
        finger: finger as u8,
        phase: match phase {
            0 => Phase::Down,
            1 => Phase::Move,
            2 => Phase::Up,
            _ => Phase::Cancel,
        },
        x: positive(x),
        y: positive(y),
    });
}

/// `bits` are near, down, button and eraser, from 1 on.
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments)]
extern "system" fn Java_app_tether_Core_pen(
    _: JNIEnv,
    _: JClass,
    bits: jint,
    pressure: jint,
    tilt_x: jint,
    tilt_y: jint,
    x: jint,
    y: jint,
) {
    let angle = |degrees: jint| degrees.clamp(-90, 90) as i8;
    send(InputEvent::Pen(Pen {
        near: bits & 1 != 0,
        down: bits & 2 != 0,
        barrel: bits & 4 != 0,
        eraser: bits & 8 != 0,
        pressure: positive(pressure).min(Pen::MAX_PRESSURE),
        tilt: (angle(tilt_x), angle(tilt_y)),
    }));
    let (x, y) = (positive(x), positive(y));
    send(InputEvent::PenAt { x, y });
}

#[unsafe(no_mangle)]
extern "system" fn Java_app_tether_Core_wheel(
    _: JNIEnv,
    _: JClass,
    horizontal: jboolean,
    delta: jint,
) {
    send(InputEvent::Wheel {
        horizontal: horizontal != 0,
        delta: small(delta),
    });
}

#[unsafe(no_mangle)]
extern "system" fn Java_app_tether_Core_releaseAll(_: JNIEnv, _: JClass) {
    send(InputEvent::ReleaseAll);
}

/// Lets the PC hear this device's microphone, or no longer.
#[unsafe(no_mangle)]
extern "system" fn Java_app_tether_Core_speak(_: JNIEnv, _: JClass, on: jboolean) {
    if let Some(app) = APP.get() {
        app.with_play(|play| play.speak(on != 0));
    }
}

/// Offers a text to the PC. An empty one says that nothing new was copied here.
#[unsafe(no_mangle)]
extern "system" fn Java_app_tether_Core_copyText(mut env: JNIEnv, _: JClass, value: JString) {
    let value = text(&mut env, &value);
    let content = Some(value).filter(|v| !v.is_empty()).map(Content::Text);
    if let Some(app) = APP.get() {
        app.with_play(|play| play.copy(content));
    }
}

/// The path of a PNG file, which is no longer needed afterwards.
#[unsafe(no_mangle)]
extern "system" fn Java_app_tether_Core_copyPicture(mut env: JNIEnv, _: JClass, path: JString) {
    let file = std::fs::read(text(&mut env, &path));
    if let (Some(app), Ok(file)) = (APP.get(), file) {
        app.with_play(|play| play.copy(Some(Content::Png(file))));
    }
}

/// Shows only the window that is in front on the PC, or the whole screen again.
#[unsafe(no_mangle)]
extern "system" fn Java_app_tether_Core_oneWindow(_: JNIEnv, _: JClass, on: jboolean) {
    if let Some(app) = APP.get() {
        app.with_play(|play| play.show_one_window(on != 0));
    }
}

/// Asks for another display of the PC.
#[unsafe(no_mangle)]
extern "system" fn Java_app_tether_Core_show(_: JNIEnv, _: JClass, display: jint) {
    if let (Some(app), Ok(display)) = (APP.get(), u8::try_from(display)) {
        app.with_play(|play| play.show(display));
    }
}

/// Buttons, triggers and sticks as XInput has them.
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments)]
extern "system" fn Java_app_tether_Core_pad(
    _: JNIEnv,
    _: JClass,
    index: jint,
    buttons: jint,
    left_trigger: jint,
    right_trigger: jint,
    left_x: jint,
    left_y: jint,
    right_x: jint,
    right_y: jint,
    playstation: jboolean,
) {
    let trigger = |value: jint| value.clamp(0, 255) as u8;
    let pad = Pad {
        buttons: buttons as u16,
        triggers: (trigger(left_trigger), trigger(right_trigger)),
        left: (small(left_x), small(left_y)),
        right: (small(right_x), small(right_y)),
        playstation: playstation != 0,
    };
    if let (Some(app), Ok(index)) = (APP.get(), usize::try_from(index)) {
        app.with_play(|play| play.pad(index, Some(pad)));
    }
}

#[unsafe(no_mangle)]
extern "system" fn Java_app_tether_Core_padGone(_: JNIEnv, _: JClass, index: jint) {
    if let (Some(app), Ok(index)) = (APP.get(), usize::try_from(index)) {
        app.with_play(|play| play.pad(index, None));
    }
}

/// See [`Play::refreshed`](crate::play::Play::refreshed).
#[unsafe(no_mangle)]
extern "system" fn Java_app_tether_Core_refreshed(
    _: JNIEnv,
    _: JClass,
    now: jlong,
    deadline: jlong,
    period: jlong,
) {
    if let Some(app) = APP.get() {
        app.with_play(|play| play.refreshed(now, deadline, period));
    }
}

/// The host's pointer in one number: x and y in 16 bits each, then the shape, which is zero while
/// there is none to draw.
#[unsafe(no_mangle)]
extern "system" fn Java_app_tether_Core_cursor(_: JNIEnv, _: JClass) -> jlong {
    let cursor = APP
        .get()
        .and_then(|app| app.with_play(|play| play.cursor()));
    let Some(cursor) = cursor.filter(|c| c.visible && c.inside) else {
        return 0;
    };
    let position = u64::from(cursor.x) << 16 | u64::from(cursor.y);
    (u64::from(cursor.shape) << 32 | position) as jlong
}

/// Width, height, the point that clicks, and then the pixels as Android's colours.
#[unsafe(no_mangle)]
extern "system" fn Java_app_tether_Core_shape(env: JNIEnv, _: JClass, id: jint) -> jintArray {
    let shape = APP
        .get()
        .and_then(|app| app.with_play(|play| play.shape(id as u32)))
        .flatten();
    let Some(shape) = shape else {
        return null_mut();
    };
    let mut all: Vec<jint> = [shape.width, shape.height, shape.hot_x, shape.hot_y]
        .map(jint::from)
        .into();
    let pixels = shape.rgba.as_chunks::<4>().0.iter();
    all.extend(pixels.map(|&[r, g, b, a]| i32::from_be_bytes([a, r, g, b])));
    let Ok(array) = env.new_int_array(all.len() as i32) else {
        return null_mut();
    };
    match env.set_int_array_region(&array, 0, &all) {
        Ok(()) => array.into_raw(),
        Err(_) => null_mut(),
    }
}

/// See `Play::stats`.
#[unsafe(no_mangle)]
extern "system" fn Java_app_tether_Core_stats(env: JNIEnv, _: JClass) -> jfloatArray {
    let stats = APP.get().and_then(|app| app.with_play(|play| play.stats()));
    let Ok(array) = env.new_float_array(5) else {
        return null_mut();
    };
    match env.set_float_array_region(&array, 0, &stats.unwrap_or_default()) {
        Ok(()) => array.into_raw(),
        Err(_) => null_mut(),
    }
}

/// Shows six digits for another device to pair with this one, or nothing if that is not possible.
#[unsafe(no_mangle)]
extern "system" fn Java_app_tether_Core_showPin(env: JNIEnv, _: JClass) -> jstring {
    let pin = APP.get().and_then(|app| app.node.show_pin().ok());
    give(&env, pin.map(|pin| pin.to_string()))
}

#[unsafe(no_mangle)]
extern "system" fn Java_app_tether_Core_hidePin(_: JNIEnv, _: JClass) {
    if let Some(app) = APP.get() {
        app.node.hide_pin();
    }
}

/// What a QR code says that goes with these digits of `showPin`.
#[unsafe(no_mangle)]
extern "system" fn Java_app_tether_Core_offer(mut env: JNIEnv, _: JClass, pin: JString) -> jstring {
    let pin = text(&mut env, &pin).parse().ok();
    let offer = APP.get().zip(pin);
    let offer = offer.and_then(|(app, pin)| app.node.offer(pin).ok());
    give(&env, offer.map(|offer| offer.text()))
}

/// What a QR code says with which a phone can bring us the code of a PC.
#[unsafe(no_mangle)]
extern "system" fn Java_app_tether_Core_showRequest(env: JNIEnv, _: JClass) -> jstring {
    let request = APP.get().and_then(|app| app.node.show_request().ok());
    give(&env, request.map(|request| request.text()))
}

#[unsafe(no_mangle)]
extern "system" fn Java_app_tether_Core_hideRequest(_: JNIEnv, _: JClass) {
    if let Some(app) = APP.get() {
        app.node.hide_request();
    }
}

/// The squares of a QR code, row by row, where 1 is dark.
#[unsafe(no_mangle)]
extern "system" fn Java_app_tether_Core_code(
    mut env: JNIEnv,
    _: JClass,
    value: JString,
) -> jbyteArray {
    let squares = net::ticket::code(&text(&mut env, &value));
    let bytes: Option<Vec<u8>> =
        squares.map(|(_, squares)| squares.into_iter().map(u8::from).collect());
    bytes
        .and_then(|bytes| env.byte_array_from_slice(&bytes).ok())
        .map_or(null_mut(), |array| array.into_raw())
}

/// 1 if `value` is the code of a device to pair with, 2 if it asks for one, and else 0.
#[unsafe(no_mangle)]
extern "system" fn Java_app_tether_Core_scanned(
    mut env: JNIEnv,
    _: JClass,
    request: JString,
    value: JString,
) -> jint {
    let (request, value) = (text(&mut env, &request), text(&mut env, &value));
    let scan = APP.get().map(|app| app.scanned(&request, &value));
    scan.map_or(0, |scan| scan as jint)
}

/// `kind` is `phone` or `tv`, or anything else for not being seen.
#[unsafe(no_mangle)]
extern "system" fn Java_app_tether_Core_announce(mut env: JNIEnv, _: JClass, kind: JString) {
    let kind = Kind::parse(&text(&mut env, &kind));
    if let Some(app) = APP.get() {
        app.announce(kind);
    }
}

#[unsafe(no_mangle)]
extern "system" fn Java_app_tether_Core_search(_: JNIEnv, _: JClass) {
    if let Some(app) = APP.get() {
        app.search();
    }
}

/// The ids of those that may use this device's screen, with commas in between.
#[unsafe(no_mangle)]
extern "system" fn Java_app_tether_Core_mayControl(mut env: JNIEnv, _: JClass, ids: JString) {
    let ids = text(&mut env, &ids);
    if let Some(app) = APP.get() {
        let ids = ids.split(',').filter_map(|id| id.parse().ok());
        app.others.may_control(ids.collect());
    }
}

/// The size of the screen, while Kotlin can carry out what others do. Otherwise zero.
#[unsafe(no_mangle)]
extern "system" fn Java_app_tether_Core_hands(_: JNIEnv, _: JClass, width: jint, height: jint) {
    let size = (positive(width).into(), positive(height).into());
    if let Some(app) = APP.get() {
        app.others.see(Some(size).filter(|(w, h)| *w > 0 && *h > 0));
    }
}

/// Makes this device the remote of another one. An empty id ends that.
#[unsafe(no_mangle)]
extern "system" fn Java_app_tether_Core_remote(mut env: JNIEnv, _: JClass, id: JString) {
    let id = text(&mut env, &id).parse();
    if let Some(app) = APP.get() {
        match id {
            Ok(id) => app.open_remote(id),
            Err(_) => app.close_remote(),
        }
    }
}

/// Shows this device's own screen to a paired one, until [`Java_app_tether_Core_hideScreen`].
#[unsafe(no_mangle)]
extern "system" fn Java_app_tether_Core_showScreen(
    mut env: JNIEnv,
    _: JClass,
    to: JString,
    width: jint,
    height: jint,
) {
    if let (Some(app), Ok(id)) = (APP.get(), text(&mut env, &to).parse()) {
        app.shown.begin(id, size(width, height));
    }
}

fn size(width: jint, height: jint) -> Size {
    Size {
        width: positive(width).into(),
        height: positive(height).into(),
    }
}

#[unsafe(no_mangle)]
extern "system" fn Java_app_tether_Core_screenTurned(
    _: JNIEnv,
    _: JClass,
    width: jint,
    height: jint,
) {
    if let Some(app) = APP.get() {
        app.shown.turned(size(width, height));
    }
}

/// `why` is for the user of the PC. Empty if the user here has ended it.
#[unsafe(no_mangle)]
extern "system" fn Java_app_tether_Core_hideScreen(mut env: JNIEnv, _: JClass, why: JString) {
    let why = text(&mut env, &why);
    if let Some(app) = APP.get() {
        app.shown
            .end(Some(why.as_str()).filter(|why| !why.is_empty()));
    }
}

/// Where to draw the screen, once for each `draw` in the news. Null if that is over.
#[unsafe(no_mangle)]
extern "system" fn Java_app_tether_Core_screenSurface(env: JNIEnv, _: JClass) -> jobject {
    match APP.get().and_then(|app| app.shown.surface()) {
        // SAFETY: the environment is that of the running JNI call.
        Some(window) => unsafe { window.to_surface(env.get_raw()) },
        None => null_mut(),
    }
}

/// The first `count` samples: 16 bits, 48 kHz, left and right in turn.
#[unsafe(no_mangle)]
extern "system" fn Java_app_tether_Core_screenSound(
    env: JNIEnv,
    _: JClass,
    samples: JShortArray,
    count: jint,
) {
    let Some(app) = APP.get() else { return };
    let length = env.get_array_length(&samples).unwrap_or(0);
    let mut taken = vec![0; count.clamp(0, length.max(0)) as usize];
    if env.get_short_array_region(&samples, 0, &mut taken).is_ok() {
        app.shown.sound(&taken);
    }
}
