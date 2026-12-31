//! Talks to ViGEmBus, the driver that makes virtual gamepads.
//!
//! The numbers and layouts here are the driver's public interface, as `BusShared.h` of its
//! client library describes it. The driver removes the pads of a process that ends.

use super::PadState;
use super::host::{Bus, PadError, Say, VirtualPad};
use proto::wire::{Control, InputEvent, PadChange};
use std::ffi::c_void;
use std::mem::size_of;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
use std::thread::JoinHandle;
use std::time::Duration;
use windows::Win32::Devices::DeviceAndDriverInstallation::*;
use windows::Win32::Foundation::{
    CloseHandle, E_ACCESSDENIED, ERROR_IO_PENDING, ERROR_NO_MORE_ITEMS, GENERIC_READ,
    GENERIC_WRITE, HANDLE, WAIT_OBJECT_0,
};
use windows::Win32::Storage::FileSystem::*;
use windows::Win32::System::IO::{CancelIoEx, DeviceIoControl, GetOverlappedResult, OVERLAPPED};
use windows::Win32::System::Threading::{
    CreateEventW, INFINITE, OpenEventW, SYNCHRONIZATION_SYNCHRONIZE, SetEvent,
    WaitForMultipleObjects,
};
use windows::core::{GUID, HSTRING, PCWSTR};

const INTERFACE: GUID = GUID::from_u128(0x96E42B22_F5E9_42F8_B043_ED0F932F014F);
const VERSION: u32 = 1;

const WRITE: u32 = 2;
const READ_AND_WRITE: u32 = 3;
const PLUG_IN: u32 = code(0x801, WRITE);
const UNPLUG: u32 = code(0x802, WRITE);
const CHECK_VERSION: u32 = code(0x803, WRITE);
const WAIT_READY: u32 = code(0x804, WRITE);
const NEXT_RUMBLE: u32 = code(0xA01, READ_AND_WRITE);
const SHOW: u32 = code(0xA02, WRITE);
const SHOW_PLAYSTATION: u32 = code(0xA03, WRITE);
/// It does answer, although the driver's author calls it a writing request.
const NEXT_PLAYSTATION_RUMBLE: u32 = code(0xA04, WRITE);

const fn code(function: u32, access: u32) -> u32 {
    const BUS_EXTENDER: u32 = 0x2A;
    BUS_EXTENDER << 16 | access << 14 | function << 2
}

const XBOX_360: u32 = 0;
const MICROSOFT: u16 = 0x045E;
const XBOX_360_PAD: u16 = 0x028E;
/// The driver has nothing newer, so programs take a DualSense for this one, too.
const DUALSHOCK_4: u32 = 2;
const SONY: u16 = 0x054C;
const DUALSHOCK_4_PAD: u16 = 0x05C4;

/// Other programs may use the first numbers.
const MAX_SERIAL: u32 = 64;
/// Everything but waiting for rumble is answered at once.
const ANSWER_LIMIT: Duration = Duration::from_secs(1);
const READY_LIMIT: Duration = Duration::from_secs(3);
/// If the driver answers with errors only.
const RUMBLE_RETRY: Duration = Duration::from_millis(100);

/// The first two fields of every message.
#[repr(C)]
#[derive(Clone, Copy)]
struct Short {
    size: u32,
    /// The version, in one case.
    serial: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct PlugIn {
    size: u32,
    serial: u32,
    kind: u32,
    vendor: u16,
    product: u16,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Show {
    size: u32,
    serial: u32,
    buttons: u16,
    triggers: [u8; 2],
    left: [i16; 2],
    right: [i16; 2],
}

/// What a DualShock 4 reports. The driver fills in the rest: a full battery, no finger on the
/// touchpad, and no movement.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
struct ShowPlayStation {
    size: u32,
    serial: u32,
    /// Left and right, across and down. The middle is 128.
    sticks: [[u8; 2]; 2],
    /// The lowest four bits are the D-pad.
    buttons: u16,
    special: u8,
    triggers: [u8; 2],
    unused: [u8; 3],
}

impl ShowPlayStation {
    fn new(serial: u32, state: &PadState) -> Self {
        // XInput's bits, and those of a DualShock 4: cross, circle, square, triangle, L1, R1,
        // Share, Options, L3, R3.
        const BUTTONS: [(u16, u16); 10] = [
            (0x1000, 1 << 5),
            (0x2000, 1 << 6),
            (0x4000, 1 << 4),
            (0x8000, 1 << 7),
            (0x0100, 1 << 8),
            (0x0200, 1 << 9),
            (0x0020, 1 << 12),
            (0x0010, 1 << 13),
            (0x0040, 1 << 14),
            (0x0080, 1 << 15),
        ];
        const GUIDE: u16 = 0x0400;
        let is_down = |bit| state.buttons & bit != 0;
        let (left, right) = state.triggers;
        let mut buttons = u16::from(left > 0) << 10 | u16::from(right > 0) << 11;
        for (bit, button) in BUTTONS {
            if is_down(bit) {
                buttons |= button;
            }
        }
        // Clockwise from the top.
        let across = i8::from(is_down(8)) - i8::from(is_down(4));
        let up = i8::from(is_down(1)) - i8::from(is_down(2));
        buttons |= match (across, up) {
            (0, 1) => 0,
            (1, 1) => 1,
            (1, 0) => 2,
            (1, -1) => 3,
            (0, -1) => 4,
            (-1, -1) => 5,
            (-1, 0) => 6,
            (-1, 1) => 7,
            _ => 8,
        };
        let axis = |value: i32| ((value + 0x8000).min(0xFFFF) >> 8) as u8;
        let stick = |(x, y): (i16, i16)| [axis(x.into()), axis(-i32::from(y))];
        Self {
            size: size_of::<Self>() as u32,
            serial,
            sticks: [stick(state.left), stick(state.right)],
            buttons,
            special: u8::from(is_down(GUIDE)) | u8::from(is_down(PadChange::TOUCHPAD)) << 1,
            triggers: [left, right],
            unused: [0; 3],
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
struct PlayStationRumble {
    size: u32,
    serial: u32,
    small: u8,
    large: u8,
    /// Of the light. It stays with the controller's own.
    color: [u8; 3],
    unused: [u8; 3],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Rumble {
    size: u32,
    serial: u32,
    large: u8,
    small: u8,
    /// The slot in XInput, or something above it while there is none.
    slot: u8,
    unused: u8,
}

/// A handle of our own.
struct Owned(HANDLE);

// SAFETY: Windows lets every thread use a handle.
unsafe impl Send for Owned {}
// SAFETY: as above.
unsafe impl Sync for Owned {}

impl Drop for Owned {
    fn drop(&mut self) {
        // SAFETY: our own handle, closed once.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

fn event(name: Option<&HSTRING>) -> windows::core::Result<Owned> {
    let name = name.map_or(PCWSTR::null(), |name| PCWSTR(name.as_ptr()));
    // SAFETY: the name is null or outlives the call.
    unsafe { CreateEventW(None, true, false, name) }.map(Owned)
}

/// Where the driver listens. `None` if it is not there or not running.
fn driver_path() -> Option<HSTRING> {
    let present = CM_GET_DEVICE_INTERFACE_LIST_PRESENT;
    let mut len = 0;
    // SAFETY: valid locals.
    let result = unsafe { CM_Get_Device_Interface_List_SizeW(&mut len, &INTERFACE, None, present) };
    if result != CR_SUCCESS || len <= 1 {
        return None;
    }
    let mut list = vec![0u16; len as usize];
    // SAFETY: valid locals, and the wrapper passes the buffer's length.
    if unsafe { CM_Get_Device_Interface_ListW(&INTERFACE, None, &mut list, present) } != CR_SUCCESS
    {
        return None;
    }
    // Several strings, each with a zero after it.
    let first = list.split(|&c| c == 0).next()?;
    (!first.is_empty()).then(|| HSTRING::from_wide(first))
}

pub fn is_driver_installed() -> bool {
    driver_path().is_some()
}

struct Driver(Owned);

impl Driver {
    fn open() -> Result<Self, PadError> {
        let path = driver_path().ok_or(PadError::NoDriver)?;
        // SAFETY: the path outlives the call.
        let file = unsafe {
            CreateFileW(
                &path,
                GENERIC_READ.0 | GENERIC_WRITE.0,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                None,
                OPEN_EXISTING,
                FILE_FLAG_OVERLAPPED,
                None,
            )
        }?;
        let driver = Self(Owned(file));
        driver.short(CHECK_VERSION, VERSION, ANSWER_LIMIT)?;
        Ok(driver)
    }

    fn short(&self, code: u32, serial: u32, limit: Duration) -> windows::core::Result<()> {
        let size = size_of::<Short>() as u32;
        self.call(code, &mut Short { size, serial }, false, Some(limit), None)
    }

    /// Sends a message, and waits for the answer to it, `limit` or `stop`. The answer takes the
    /// message's place if it `is_answered` with one.
    fn call<T: Copy>(
        &self,
        code: u32,
        message: &mut T,
        is_answered: bool,
        limit: Option<Duration>,
        stop: Option<&Owned>,
    ) -> windows::core::Result<()> {
        let file = self.0.0;
        let done = event(None)?;
        let mut state = OVERLAPPED {
            hEvent: done.0,
            ..Default::default()
        };
        let size = size_of::<T>() as u32;
        let message: *mut c_void = std::ptr::from_mut(message).cast();
        let output = is_answered.then_some(message);
        let mut waits = vec![done.0];
        waits.extend(stop.map(|stop| stop.0));
        let limit = limit.map_or(INFINITE, |limit| limit.as_millis() as u32);
        // SAFETY: `message` and `state` stay where they are until the request has ended, because
        // the last call waits for that. If it did not start, that call is not made. All handles
        // are open. `T` is one of the plain structures above, for which all bits are valid.
        unsafe {
            let input = Some(message.cast_const());
            let sent = DeviceIoControl(
                file,
                code,
                input,
                size,
                output,
                if is_answered { size } else { 0 },
                None,
                Some(&mut state),
            );
            match sent {
                Err(error) if error.code() != ERROR_IO_PENDING.to_hresult() => {
                    return Err(error);
                }
                _ => {}
            }
            if WaitForMultipleObjects(&waits, false, limit) != WAIT_OBJECT_0 {
                let _ = CancelIoEx(file, Some(&state));
            }
            GetOverlappedResult(file, &state, &mut 0, true)
        }
    }
}

/// How many pads there are, for all viewers together. Programs see no more than four.
struct Places(AtomicUsize);

static PLACES: Places = Places(AtomicUsize::new(0));

/// Free again when dropped.
struct Place(&'static Places);

impl Places {
    fn take(&'static self) -> Option<Place> {
        let more = |taken| (taken < InputEvent::PADS).then_some(taken + 1);
        self.0.try_update(SeqCst, SeqCst, more).ok()?;
        Some(Place(self))
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        self.0.0.fetch_sub(1, SeqCst);
    }
}

/// Opens the driver when the first pad comes, and again if that failed.
#[derive(Default)]
pub struct ViGEm(Option<Arc<Driver>>);

impl Bus for ViGEm {
    type Pad = Pad;

    fn plug_in(&mut self, number: u8, playstation: bool, say: &Say) -> Result<Pad, PadError> {
        let driver = match &self.0 {
            Some(driver) => driver.clone(),
            None => self.0.insert(Arc::new(Driver::open()?)).clone(),
        };
        let place = PLACES.take().ok_or(PadError::Full)?;
        let result = Pad::new(driver, place, number, playstation, say.clone());
        if result.is_err() {
            // The driver may have been replaced since.
            self.0 = None;
        }
        result
    }
}

pub struct Pad {
    driver: Arc<Driver>,
    serial: u32,
    playstation: bool,
    stop: Arc<Owned>,
    rumble: Option<JoinHandle<()>>,
    _place: Place,
}

impl Pad {
    fn new(
        driver: Arc<Driver>,
        place: Place,
        number: u8,
        playstation: bool,
        say: Say,
    ) -> Result<Self, PadError> {
        let (kind, vendor, product) = if playstation {
            (DUALSHOCK_4, SONY, DUALSHOCK_4_PAD)
        } else {
            (XBOX_360, MICROSOFT, XBOX_360_PAD)
        };
        let stop = Arc::new(event(None)?);
        let mut serial = 1;
        loop {
            let mut message = PlugIn {
                size: size_of::<PlugIn>() as u32,
                serial,
                kind,
                vendor,
                product,
            };
            match driver.call(PLUG_IN, &mut message, false, Some(ANSWER_LIMIT), None) {
                Ok(()) => break,
                // Most likely another program has this number.
                Err(_) if serial < MAX_SERIAL => serial += 1,
                Err(error) => return Err(error.into()),
            }
        }
        // From here on, dropping it unplugs it.
        let mut pad = Self {
            driver: driver.clone(),
            serial,
            playstation,
            stop: stop.clone(),
            rumble: None,
            _place: place,
        };
        // Older versions do not know this. States that come too early are sent again anyway.
        let _ = driver.short(WAIT_READY, serial, READY_LIMIT);
        // Without the thread, only the rumble is missing.
        pad.rumble = std::thread::Builder::new()
            .name("rumble".into())
            .spawn(move || listen(&driver, serial, playstation, &stop, number, &say))
            .ok();
        Ok(pad)
    }
}

impl VirtualPad for Pad {
    fn show(&mut self, state: &PadState) -> Result<(), PadError> {
        let limit = Some(ANSWER_LIMIT);
        if self.playstation {
            let mut message = ShowPlayStation::new(self.serial, state);
            let result = self
                .driver
                .call(SHOW_PLAYSTATION, &mut message, false, limit, None);
            // The driver only takes it while Windows waits for it.
            return result.map_err(|error| {
                if error.code() == ERROR_NO_MORE_ITEMS.to_hresult() {
                    PadError::Unread
                } else {
                    error.into()
                }
            });
        }
        let mut message = Show {
            size: size_of::<Show>() as u32,
            serial: self.serial,
            buttons: state.buttons,
            triggers: state.triggers.into(),
            left: state.left.into(),
            right: state.right.into(),
        };
        Ok(self.driver.call(SHOW, &mut message, false, limit, None)?)
    }
}

impl Drop for Pad {
    fn drop(&mut self) {
        // SAFETY: an open handle. First this, or the thread would keep asking about a pad that
        // is gone.
        let _ = unsafe { SetEvent(self.stop.0) };
        if let Some(rumble) = self.rumble.take() {
            let _ = rumble.join();
        }
        // If it fails, the driver still removes the pad when the file is closed.
        let _ = self.driver.short(UNPLUG, self.serial, ANSWER_LIMIT);
    }
}

/// Waits until a program changes the motors. Returns the large and the small one, and the slot in
/// XInput.
fn next_rumble(
    driver: &Driver,
    serial: u32,
    playstation: bool,
    stop: &Owned,
) -> windows::core::Result<(u8, u8, u8)> {
    if playstation {
        let mut message = PlayStationRumble {
            size: size_of::<PlayStationRumble>() as u32,
            serial,
            small: 0,
            large: 0,
            color: [0; 3],
            unused: [0; 3],
        };
        driver.call(
            NEXT_PLAYSTATION_RUMBLE,
            &mut message,
            true,
            None,
            Some(stop),
        )?;
        return Ok((message.large, message.small, u8::MAX));
    }
    let mut message = Rumble {
        size: size_of::<Rumble>() as u32,
        serial,
        large: 0,
        small: 0,
        slot: u8::MAX,
        unused: 0,
    };
    driver.call(NEXT_RUMBLE, &mut message, true, None, Some(stop))?;
    Ok((message.large, message.small, message.slot))
}

/// Passes on what programs want the motors to do, until `stop` is set.
fn listen(driver: &Driver, serial: u32, playstation: bool, stop: &Owned, number: u8, say: &Say) {
    let mut told = PadState::STILL;
    let mut mark: Option<(u8, Owned)> = None;
    let stopped = |wait: Duration| {
        // SAFETY: an open handle.
        let result = unsafe { WaitForMultipleObjects(&[stop.0], false, wait.as_millis() as u32) };
        result == WAIT_OBJECT_0
    };
    while !stopped(Duration::ZERO) {
        let Ok((large, small, slot)) = next_rumble(driver, serial, playstation, stop) else {
            if stopped(RUMBLE_RETRY) {
                break;
            }
            continue;
        };
        if usize::from(slot) < InputEvent::PADS
            && mark.as_ref().is_none_or(|(marked, _)| *marked != slot)
        {
            mark = event(Some(&mark_name(slot))).ok().map(|mark| (slot, mark));
        }
        // The driver also reports that the pad's light has changed.
        if std::mem::replace(&mut told, (large, small)) != (large, small) {
            say(Control::Rumble {
                pad: number,
                large,
                small,
            });
        }
    }
    // Otherwise the next pad with this number would start with it.
    if told != PadState::STILL {
        say(Control::Rumble {
            pad: number,
            large: 0,
            small: 0,
        });
    }
}

/// An event with this name exists while a pad in this XInput slot is one of ours.
fn mark_name(slot: u8) -> HSTRING {
    format!(r"Local\Tether gamepad {slot}").into()
}

/// Whether any copy of Tether on this machine made the pad in this XInput slot.
pub fn is_ours(slot: u8) -> bool {
    // SAFETY: the name outlives the call.
    match unsafe { OpenEventW(SYNCHRONIZATION_SYNCHRONIZE, false, &mark_name(slot)) } {
        Ok(event) => {
            drop(Owned(event));
            true
        }
        // One that runs with more rights.
        Err(error) => error.code() == E_ACCESSDENIED,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The sizes and codes that `BusShared.h` leads to with Microsoft's compiler.
    #[test]
    fn messages_are_laid_out_as_the_driver_expects() {
        assert_eq!(size_of::<Short>(), 8);
        assert_eq!(size_of::<PlugIn>(), 16);
        assert_eq!(size_of::<Show>(), 20);
        assert_eq!(size_of::<Rumble>(), 12);
        assert_eq!(std::mem::offset_of!(Show, left), 12);
        assert_eq!(std::mem::offset_of!(Rumble, slot), 10);
        assert_eq!(PLUG_IN, 0x2A_A004);
        assert_eq!(UNPLUG, 0x2A_A008);
        assert_eq!(CHECK_VERSION, 0x2A_A00C);
        assert_eq!(WAIT_READY, 0x2A_A010);
        assert_eq!(NEXT_RUMBLE, 0x2A_E804);
        assert_eq!(SHOW, 0x2A_A808);
        assert_eq!(size_of::<ShowPlayStation>(), 20);
        assert_eq!(size_of::<PlayStationRumble>(), 16);
        assert_eq!(std::mem::offset_of!(ShowPlayStation, buttons), 12);
        assert_eq!(std::mem::offset_of!(ShowPlayStation, triggers), 15);
        assert_eq!(std::mem::offset_of!(PlayStationRumble, large), 9);
        assert_eq!(SHOW_PLAYSTATION, 0x2A_A80C);
        assert_eq!(NEXT_PLAYSTATION_RUMBLE, 0x2A_A810);
    }

    #[test]
    fn a_dualshock_has_its_own_names_for_everything() {
        let show = |state| {
            let shown = ShowPlayStation::new(1, &state);
            (shown.sticks, shown.buttons, shown.special, shown.triggers)
        };
        let middle = [[128; 2]; 2];
        assert_eq!(show(PadState::default()), (middle, 8, 0, [0, 0]));
        let press = |buttons| {
            show(PadState {
                buttons,
                ..Default::default()
            })
        };
        // A is cross, B is circle, X is square, Y is triangle.
        let faces = [0x1000, 0x2000, 0x4000, 0x8000].map(|bit| press(bit).1 & !15);
        assert_eq!(faces, [0x20, 0x40, 0x10, 0x80]);
        // All around the D-pad, and then both ways at once.
        let ways = [1, 9, 8, 10, 2, 6, 4, 5, 3, 12, 15].map(|bits| press(bits).1);
        assert_eq!(ways, [0, 1, 2, 3, 4, 5, 6, 7, 8, 8, 8]);
        assert_eq!(press(0x0400 | PadChange::TOUCHPAD), (middle, 8, 3, [0, 0]));
        assert_eq!(press(0x03F0).1, 0xF308);
        let pushed = show(PadState {
            triggers: (1, 255),
            // Up is positive in XInput, and down here.
            left: (i16::MIN, i16::MAX),
            right: (i16::MAX, i16::MIN),
            playstation: true,
            ..Default::default()
        });
        assert_eq!(pushed, ([[0, 0], [255, 255]], 0x0C08, 0, [1, 255]));
    }

    #[test]
    fn there_are_four_places_for_all() {
        static PLACES: Places = Places(AtomicUsize::new(0));
        let mut taken: Vec<_> = (0..4).map(|_| PLACES.take().unwrap()).collect();
        assert!(PLACES.take().is_none());
        taken.pop();
        assert!(PLACES.take().is_some());
        assert!(PLACES.take().is_some(), "it was free again at once");
    }

    #[test]
    fn our_own_pads_are_recognised() {
        // No real slot has this number.
        let slot = 77;
        assert!(!is_ours(slot));
        let mark = event(Some(&mark_name(slot))).unwrap();
        assert!(is_ours(slot));
        drop(mark);
        assert!(!is_ours(slot));
    }

    #[test]
    fn a_missing_driver_is_told_apart() {
        if !is_driver_installed() {
            assert!(matches!(Driver::open(), Err(PadError::NoDriver)));
        }
    }
}
