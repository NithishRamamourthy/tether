//! Who uses something that this machine has only once, or once for each device.

use net::{Device, DeviceId};
use std::collections::HashMap;

/// Belongs to one device at a time. It stays with that device for a while after it has left, but
/// then another one may take it over. Dropping the thing gives it back to Windows.
#[derive(Debug)]
pub struct Held<T> {
    slot: Option<Slot<T>>,
    /// Counts the arrivals and departures, so that a waiting removal notices a new one.
    uses: u64,
}

#[derive(Debug)]
struct Slot<T> {
    thing: T,
    owner: Device,
    here: bool,
    uses: u64,
}

impl<T> Default for Held<T> {
    fn default() -> Self {
        Self {
            slot: None,
            uses: 0,
        }
    }
}

impl<T> Held<T> {
    pub fn get(&self) -> Option<&T> {
        self.slot.as_ref().map(|slot| &slot.thing)
    }

    /// Who has it, and whether that device is connected.
    pub fn owner(&self) -> Option<(&Device, bool)> {
        self.slot.as_ref().map(|slot| (&slot.owner, slot.here))
    }

    /// Another device that is connected and uses it.
    pub fn other(&self, id: DeviceId) -> Option<&Device> {
        let slot = self.slot.as_ref()?;
        (slot.here && slot.owner.id != id).then_some(&slot.owner)
    }

    pub fn give(&mut self, thing: T, owner: &Device) {
        self.uses += 1;
        self.slot = Some(Slot {
            thing,
            owner: owner.clone(),
            here: true,
            uses: self.uses,
        });
    }

    /// The device is back for what it had, if that is still there.
    pub fn resume(&mut self, id: DeviceId) -> Option<&T> {
        let slot = self.slot.as_mut().filter(|slot| slot.owner.id == id)?;
        self.uses += 1;
        (slot.here, slot.uses) = (true, self.uses);
        Some(&slot.thing)
    }

    pub fn clear(&mut self) {
        self.slot = None;
    }

    pub fn clear_if_of(&mut self, id: DeviceId) {
        if self.slot.as_ref().is_some_and(|slot| slot.owner.id == id) {
            self.slot = None;
        }
    }

    /// The device has left. Returns what [`Held::expire`] needs later, if it had the thing.
    pub fn leave(&mut self, id: DeviceId) -> Option<u64> {
        let slot = self.slot.as_mut().filter(|slot| slot.owner.id == id)?;
        self.uses += 1;
        (slot.here, slot.uses) = (false, self.uses);
        Some(self.uses)
    }

    /// Gives the thing up unless something has happened since `leave`.
    pub fn expire(&mut self, left: u64) {
        if self.slot.as_ref().is_some_and(|slot| slot.uses == left) {
            self.slot = None;
        }
    }
}

/// One for each device. An entry stays when its thing is gone, because it counts: an old departure
/// must never end a new visit. There are no more of them than paired devices.
#[derive(Debug)]
pub struct Shelf<T>(HashMap<DeviceId, Held<T>>);

impl<T> Default for Shelf<T> {
    fn default() -> Self {
        Self(HashMap::new())
    }
}

impl<T> Shelf<T> {
    pub fn get(&self, id: DeviceId) -> Option<&T> {
        self.0.get(&id)?.get()
    }

    /// Replaces what the device had before.
    pub fn give(&mut self, thing: T, owner: &Device) {
        self.0.entry(owner.id).or_default().give(thing, owner);
    }

    pub fn resume(&mut self, id: DeviceId) -> Option<&T> {
        self.0.get_mut(&id)?.resume(id)
    }

    pub fn clear(&mut self, id: DeviceId) {
        if let Some(held) = self.0.get_mut(&id) {
            held.clear();
        }
    }

    pub fn leave(&mut self, id: DeviceId) -> Option<u64> {
        self.0.get_mut(&id)?.leave(id)
    }

    pub fn expire(&mut self, id: DeviceId, left: u64) {
        if let Some(held) = self.0.get_mut(&id) {
            held.expire(left);
        }
    }

    /// Everything that is there, with its owner and whether that one is connected.
    pub fn all(&self) -> impl Iterator<Item = (&T, &Device, bool)> {
        self.0.values().filter_map(|held| {
            let (owner, here) = held.owner()?;
            Some((held.get()?, owner, here))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::rc::Rc;

    struct Thing(Rc<Cell<u32>>);

    impl Drop for Thing {
        fn drop(&mut self) {
            self.0.set(self.0.get() + 1);
        }
    }

    fn device(digit: char) -> Device {
        Device {
            id: digit.to_string().repeat(64).parse().unwrap(),
            name: digit.to_string(),
        }
    }

    #[test]
    fn only_its_own_device_or_time_takes_it_away() {
        let gone = Rc::new(Cell::new(0));
        let (a, b) = (device('a'), device('b'));
        let mut held = Held::default();
        held.give(Thing(gone.clone()), &a);
        assert_eq!(held.other(b.id), Some(&a));
        assert_eq!(held.other(a.id), None);
        held.clear_if_of(b.id);
        assert_eq!(held.leave(b.id), None);
        assert!(held.resume(b.id).is_none());
        assert_eq!(gone.get(), 0);
        // It comes back in time, and leaves again.
        let first = held.leave(a.id).unwrap();
        assert_eq!(held.other(b.id), None);
        assert!(held.resume(a.id).is_some());
        held.expire(first);
        assert_eq!(gone.get(), 0);
        let second = held.leave(a.id).unwrap();
        held.expire(first);
        assert_eq!(gone.get(), 0);
        held.expire(second);
        assert_eq!(gone.get(), 1);
    }

    #[test]
    fn an_old_departure_does_not_take_it_from_the_next_device() {
        let gone = Rc::new(Cell::new(0));
        let (a, b) = (device('a'), device('b'));
        let mut held = Held::default();
        held.give(Thing(gone.clone()), &a);
        let left = held.leave(a.id).unwrap();
        held.give(Thing(gone.clone()), &b);
        assert_eq!(gone.get(), 1);
        held.expire(left);
        held.clear_if_of(a.id);
        assert_eq!(held.other(a.id), Some(&b));
        held.clear_if_of(b.id);
        assert_eq!(gone.get(), 2);
    }

    #[test]
    fn each_device_has_its_own() {
        let gone = Rc::new(Cell::new(0));
        let (a, b) = (device('a'), device('b'));
        let mut shelf = Shelf::default();
        shelf.give(Thing(gone.clone()), &a);
        shelf.give(Thing(gone.clone()), &b);
        let left = shelf.leave(a.id).unwrap();
        shelf.clear(b.id);
        assert_eq!(gone.get(), 1);
        assert!(shelf.get(b.id).is_none() && shelf.leave(b.id).is_none());
        let owners: Vec<_> = shelf.all().map(|(_, owner, here)| (owner, here)).collect();
        assert_eq!(owners, [(&a, false)]);
        // It comes back too late for the old one, and leaves again.
        shelf.clear(a.id);
        shelf.give(Thing(gone.clone()), &a);
        let again = shelf.leave(a.id).unwrap();
        shelf.expire(a.id, left);
        assert_eq!(gone.get(), 2);
        shelf.expire(a.id, again);
        assert_eq!(gone.get(), 3);
    }
}
