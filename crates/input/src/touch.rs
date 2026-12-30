//! Fingers and a pen on the host's screen, through the pointer devices that Windows lets a program
//! make up.

use proto::wire::{InputEvent, Pen, Phase};
use std::collections::BTreeMap;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{POINT, RECT};
use windows::Win32::UI::Controls::{
    CreateSyntheticPointerDevice, DestroySyntheticPointerDevice, HSYNTHETICPOINTERDEVICE,
    POINTER_FEEDBACK_DEFAULT, POINTER_TYPE_INFO, POINTER_TYPE_INFO_0,
};
use windows::Win32::UI::Input::Pointer::*;
use windows::Win32::UI::WindowsAndMessaging::*;

/// Windows lets go of a finger that it does not hear of for about a tenth of a second.
const REPEAT: Duration = Duration::from_millis(40);

/// Remembers what touches, and lets go of it when dropped.
#[derive(Default)]
pub struct Touch {
    screen: Option<Device>,
    fingers: BTreeMap<u8, POINT>,
    tablet: Option<Device>,
    /// As it is now, and as it was at `pen_at`.
    pen: Pen,
    pen_was: Pen,
    pen_at: POINT,
    told: Option<Instant>,
}

impl Touch {
    /// `point` is the place in desktop pixels. Without one, only the way a pen is held changes.
    pub fn apply(&mut self, event: InputEvent, point: POINT) {
        match event {
            InputEvent::Touch { finger, phase, .. } => self.finger(finger, phase, point),
            InputEvent::Pen(pen) => self.pen = pen,
            InputEvent::PenAt { .. } => {
                self.pen_at = point;
                self.move_pen();
            }
            _ => {}
        }
    }

    fn finger(&mut self, finger: u8, phase: Phase, point: POINT) {
        let held = self.fingers.contains_key(&finger);
        let touching = POINTER_FLAG_INRANGE | POINTER_FLAG_INCONTACT;
        let flags = match (phase, held) {
            (Phase::Down, false) => POINTER_FLAG_DOWN | touching,
            (Phase::Down | Phase::Move, true) => POINTER_FLAG_UPDATE | touching,
            (Phase::Up, true) => POINTER_FLAG_UP,
            (Phase::Cancel, true) => POINTER_FLAG_UP | POINTER_FLAG_CANCELED,
            // It was let go of already, when the connection broke.
            (_, false) => return,
        };
        self.fingers.insert(finger, point);
        self.tell(|other| {
            if other == finger {
                flags
            } else {
                POINTER_FLAG_UPDATE | touching
            }
        });
        if flags.contains(POINTER_FLAG_UP) {
            self.fingers.remove(&finger);
        }
    }

    /// Windows wants to hear of all fingers each time.
    fn tell(&mut self, flags: impl Fn(u8) -> POINTER_FLAGS) {
        self.told = Some(Instant::now());
        let all: Vec<_> = self
            .fingers
            .iter()
            .map(|(&finger, &at)| touching(finger, at, flags(finger)))
            .collect();
        Device::inject(&mut self.screen, PT_TOUCH, InputEvent::FINGERS as u32, &all);
    }

    fn move_pen(&mut self) {
        let (was, now) = (self.pen_was, self.pen);
        let near = |pen: Pen| pen.near || pen.down;
        if !near(was) && !near(now) {
            return;
        }
        let mut flags = match (was.down, now.down) {
            (false, true) => POINTER_FLAG_DOWN,
            (true, false) => POINTER_FLAG_UP,
            _ => POINTER_FLAG_UPDATE,
        };
        if near(now) {
            flags |= POINTER_FLAG_INRANGE;
        }
        if now.down {
            flags |= POINTER_FLAG_INCONTACT;
        }
        self.told = Some(Instant::now());
        let info = held(now, self.pen_at, flags);
        Device::inject(&mut self.tablet, PT_PEN, 1, &[info]);
        self.pen_was = now;
    }

    /// Call often, so that what rests on the screen stays there.
    pub fn go_on(&mut self) {
        if self.told.is_none_or(|told| told.elapsed() < REPEAT) {
            return;
        }
        if !self.fingers.is_empty() {
            self.tell(|_| POINTER_FLAG_UPDATE | POINTER_FLAG_INRANGE | POINTER_FLAG_INCONTACT);
        }
        if self.pen_was.down {
            self.move_pen();
        }
        if self.fingers.is_empty() && !self.pen_was.down {
            self.told = None;
        }
    }

    pub fn release_all(&mut self) {
        if !self.fingers.is_empty() {
            self.tell(|_| POINTER_FLAG_UP | POINTER_FLAG_CANCELED);
            self.fingers.clear();
        }
        self.pen = Pen::default();
        self.move_pen();
    }
}

impl Drop for Touch {
    fn drop(&mut self) {
        self.release_all();
    }
}

fn touching(finger: u8, at: POINT, flags: POINTER_FLAGS) -> POINTER_TYPE_INFO {
    // About as large as a fingertip.
    let around = RECT {
        left: at.x - 4,
        top: at.y - 4,
        right: at.x + 4,
        bottom: at.y + 4,
    };
    POINTER_TYPE_INFO {
        r#type: PT_TOUCH,
        Anonymous: POINTER_TYPE_INFO_0 {
            touchInfo: POINTER_TOUCH_INFO {
                pointerInfo: pointer(PT_TOUCH, finger, at, flags),
                touchMask: TOUCH_MASK_CONTACTAREA | TOUCH_MASK_PRESSURE,
                rcContact: around,
                pressure: 512,
                ..Default::default()
            },
        },
    }
}

fn held(pen: Pen, at: POINT, flags: POINTER_FLAGS) -> POINTER_TYPE_INFO {
    let mut looks = PEN_FLAG_NONE;
    if pen.barrel {
        looks |= PEN_FLAG_BARREL;
    }
    if pen.eraser {
        // Turned round, and rubbing once it touches.
        looks |= PEN_FLAG_INVERTED;
        if pen.down {
            looks |= PEN_FLAG_ERASER;
        }
    }
    POINTER_TYPE_INFO {
        r#type: PT_PEN,
        Anonymous: POINTER_TYPE_INFO_0 {
            penInfo: POINTER_PEN_INFO {
                pointerInfo: pointer(PT_PEN, 0, at, flags),
                penFlags: looks,
                penMask: PEN_MASK_PRESSURE | PEN_MASK_TILT_X | PEN_MASK_TILT_Y,
                pressure: if pen.down { pen.pressure.into() } else { 0 },
                rotation: 0,
                tiltX: pen.tilt.0.into(),
                tiltY: pen.tilt.1.into(),
            },
        },
    }
}

fn pointer(kind: POINTER_INPUT_TYPE, id: u8, at: POINT, flags: POINTER_FLAGS) -> POINTER_INFO {
    POINTER_INFO {
        pointerType: kind,
        pointerId: id.into(),
        pointerFlags: flags,
        ptPixelLocation: at,
        ..Default::default()
    }
}

/// A made-up touch screen or tablet, which belongs to the desktop that it was made on.
struct Device(HSYNTHETICPOINTERDEVICE);

impl Device {
    /// Makes the device first if there is none. If Windows does not take it, for example because
    /// another desktop is in front now, the next event gets a new one.
    fn inject(
        device: &mut Option<Self>,
        kind: POINTER_INPUT_TYPE,
        most: u32,
        all: &[POINTER_TYPE_INFO],
    ) {
        if device.is_none() {
            // SAFETY: a plain call.
            let new = unsafe { CreateSyntheticPointerDevice(kind, most, POINTER_FEEDBACK_DEFAULT) };
            *device = new.ok().map(Self);
        }
        let Some(Self(handle)) = device else { return };
        // SAFETY: a live device, and as many structures of its kind as the slice says.
        if unsafe { InjectSyntheticPointerInput(*handle, all) }.is_err() {
            *device = None;
        }
    }
}

impl Drop for Device {
    fn drop(&mut self) {
        // SAFETY: our own device, destroyed once.
        unsafe { DestroySyntheticPointerDevice(self.0) };
    }
}
