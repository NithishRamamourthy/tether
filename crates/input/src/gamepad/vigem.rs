//! Talks to ViGEmBus, the driver that makes virtual gamepads.
//!
//! The numbers and layouts here are the driver's public interface, as `BusShared.h` of its
//! client library describes it. The driver removes the pads of a process that ends.

use super::PadState;
use super::host::{Bus, PadError, Say, VirtualPad};
use proto::wire::{Control, InputEvent};
use std::ffi::c_void;
use std::mem::size_of;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
use std::thread::JoinHandle;
use std::time::Duration;
use windows::Win32::Devices::DeviceAndDriverInstallation::*;
use windows::Win32::Foundation::{
    CloseHandle, E_ACCESSDENIED, ERROR_IO_PENDING, GENERIC_READ, GENERIC_WRITE, HANDLE,
    WAIT_OBJECT_0,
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

const fn code(function: u32, access: u32) -> u32 {
    const BUS_EXTENDER: u32 = 0x2A;
    BUS_EXTENDER << 16 | access << 14 | function << 2
}

const XBOX_360: u32 = 0;
const MICROSOFT: u16 = 0x045E;
const XBOX_360_PAD: u16 = 0x028E;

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

    fn plug_in(&mut self, number: u8, say: &Say) -> Result<Pad, PadError> {
        let driver = match &self.0 {
            Some(driver) => driver.clone(),
            None => self.0.insert(Arc::new(Driver::open()?)).clone(),
        };
        let place = PLACES.take().ok_or(PadError::Full)?;
        let result = Pad::new(driver, place, number, say.clone());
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
    stop: Arc<Owned>,
    rumble: Option<JoinHandle<()>>,
    _place: Place,
}

impl Pad {
    fn new(driver: Arc<Driver>, place: Place, number: u8, say: Say) -> Result<Self, PadError> {
        let stop = Arc::new(event(None)?);
        let mut serial = 1;
        loop {
            let mut message = PlugIn {
                size: size_of::<PlugIn>() as u32,
                serial,
                kind: XBOX_360,
                vendor: MICROSOFT,
                product: XBOX_360_PAD,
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
            stop: stop.clone(),
            rumble: None,
            _place: place,
        };
        // Older versions do not know this. States that come too early are sent again anyway.
        let _ = driver.short(WAIT_READY, serial, READY_LIMIT);
        // Without the thread, only the rumble is missing.
        pad.rumble = std::thread::Builder::new()
            .name("rumble".into())
            .spawn(move || listen(&driver, serial, &stop, number, &say))
            .ok();
        Ok(pad)
    }
}

impl VirtualPad for Pad {
    fn show(&mut self, state: &PadState) -> Result<(), PadError> {
        let mut message = Show {
            size: size_of::<Show>() as u32,
            serial: self.serial,
            buttons: state.buttons,
            triggers: state.triggers.into(),
            left: state.left.into(),
            right: state.right.into(),
        };
        Ok(self
            .driver
            .call(SHOW, &mut message, false, Some(ANSWER_LIMIT), None)?)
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

/// Passes on what programs want the motors to do, until `stop` is set.
fn listen(driver: &Driver, serial: u32, stop: &Owned, number: u8, say: &Say) {
    let mut told = PadState::STILL;
    let mut mark: Option<(u8, Owned)> = None;
    let stopped = |wait: Duration| {
        // SAFETY: an open handle.
        let result = unsafe { WaitForMultipleObjects(&[stop.0], false, wait.as_millis() as u32) };
        result == WAIT_OBJECT_0
    };
    while !stopped(Duration::ZERO) {
        let mut message = Rumble {
            size: size_of::<Rumble>() as u32,
            serial,
            large: 0,
            small: 0,
            slot: u8::MAX,
            unused: 0,
        };
        if driver
            .call(NEXT_RUMBLE, &mut message, true, None, Some(stop))
            .is_err()
        {
            if stopped(RUMBLE_RETRY) {
                break;
            }
            continue;
        }
        if usize::from(message.slot) < InputEvent::PADS
            && mark.as_ref().is_none_or(|(slot, _)| *slot != message.slot)
        {
            mark = event(Some(&mark_name(message.slot)))
                .ok()
                .map(|mark| (message.slot, mark));
        }
        // The driver also reports that the pad's light has changed.
        let (large, small) = (message.large, message.small);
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
