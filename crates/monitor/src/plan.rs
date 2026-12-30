//! Works out new layouts of the desktop. Asks and changes nothing in Windows.

use crate::layout::{Layout, is_active};
use crate::{Mode, Name};
use windows::Win32::Devices::Display::*;
use windows::Win32::Foundation::{LUID, POINTL};
use windows::Win32::Graphics::Gdi::{
    DISPLAYCONFIG_PATH_ACTIVE, DISPLAYCONFIG_PATH_MODE_IDX_INVALID,
};

/// One of the driver's displays, as Windows' layout knows it.
#[derive(Clone, Copy)]
pub(crate) struct Source {
    pub adapter: LUID,
    pub id: u32,
    pub name: Name,
}

/// Everything about the displays at one moment.
#[derive(Clone)]
pub(crate) struct Screens {
    /// What is part of the desktop.
    pub active: Layout,
    /// Every way in which a source could go to a target, also those that are not in use.
    pub all: Vec<DISPLAYCONFIG_PATH_INFO>,
    pub virtuals: Vec<Source>,
}

impl Layout {
    fn source(&mut self, path: usize) -> Option<&mut DISPLAYCONFIG_SOURCE_MODE> {
        // SAFETY: both sides of this union are numbers, and a wrong index finds nothing.
        let index = unsafe { self.paths.get(path)?.sourceInfo.Anonymous.modeInfoIdx } as usize;
        let mode = self.modes.get_mut(index)?;
        // SAFETY: every side of the union is plain numbers, and the type says which one is set.
        (mode.infoType == DISPLAYCONFIG_MODE_INFO_TYPE_SOURCE)
            .then_some(unsafe { &mut mode.Anonymous.sourceMode })
    }

    fn position(&self, path: &DISPLAYCONFIG_PATH_INFO) -> Option<DISPLAYCONFIG_SOURCE_MODE> {
        // SAFETY: as in `source`.
        let index = unsafe { path.sourceInfo.Anonymous.modeInfoIdx } as usize;
        let mode = self.modes.get(index)?;
        // SAFETY: as in `source`.
        (mode.infoType == DISPLAYCONFIG_MODE_INFO_TYPE_SOURCE)
            .then_some(unsafe { mode.Anonymous.sourceMode })
    }

    /// The top right corner of the rightmost display.
    fn right_edge(&self) -> POINTL {
        self.paths
            .iter()
            .filter(|path| is_active(path))
            .filter_map(|path| self.position(path))
            .map(|source| POINTL {
                x: source.position.x + source.width as i32,
                y: source.position.y,
            })
            .max_by_key(|at| at.x)
            .unwrap_or_default()
    }

    /// Takes over one display with its modes from another layout, at `position` if given.
    fn take_over(&mut self, from: &Self, path: &DISPLAYCONFIG_PATH_INFO, position: Option<POINTL>) {
        let mut path = *path;
        let mut copy = |index: u32| match from.modes.get(index as usize) {
            Some(&mode) => {
                self.modes.push(mode);
                self.modes.len() as u32 - 1
            }
            None => DISPLAYCONFIG_PATH_MODE_IDX_INVALID,
        };
        // SAFETY: both sides of these unions are numbers.
        unsafe {
            path.sourceInfo.Anonymous.modeInfoIdx = copy(path.sourceInfo.Anonymous.modeInfoIdx);
            path.targetInfo.Anonymous.modeInfoIdx = copy(path.targetInfo.Anonymous.modeInfoIdx);
        }
        self.paths.push(path);
        if let Some(position) = position
            && let Some(source) = self.source(self.paths.len() - 1)
        {
            source.position = position;
        }
    }
}

impl Screens {
    /// The name of a virtual display, or `None` for a real one.
    pub fn name(&self, path: &DISPLAYCONFIG_PATH_INFO) -> Option<Name> {
        let source = &path.sourceInfo;
        self.virtuals
            .iter()
            .find(|v| (v.adapter, v.id) == (source.adapterId, source.id))
            .map(|v| v.name)
    }

    fn active(&self) -> impl Iterator<Item = &DISPLAYCONFIG_PATH_INFO> {
        self.active.paths.iter().filter(|path| is_active(path))
    }

    pub fn attached(&self) -> Vec<Name> {
        self.active().filter_map(|path| self.name(path)).collect()
    }

    /// The driver's displays that are plugged in: their targets, for which `is_wanted`.
    fn targets(&self, is_wanted: impl Fn(LUID, u32) -> bool) -> Vec<(LUID, u32)> {
        let mut found = Vec::new();
        for path in &self.all {
            let target = (path.targetInfo.adapterId, path.targetInfo.id);
            if path.targetInfo.targetAvailable.as_bool()
                && self.name(path).is_some()
                && !found.contains(&target)
                && is_wanted(target.0, target.1)
            {
                found.push(target);
            }
        }
        found
    }

    pub fn count(&self) -> usize {
        self.targets(|_, _| true).len()
    }

    /// The displays that could be added, each with one way to do it. Those in `taken` are not
    /// among them, and enough are left for them.
    pub fn free(&self, taken: &[Name]) -> Vec<(Name, DISPLAYCONFIG_PATH_INFO)> {
        let mut attached = self.attached();
        let missing = taken.iter().filter(|name| !attached.contains(name));
        let missing: Vec<_> = missing.copied().collect();
        attached.extend(&missing);
        let mut found = Vec::new();
        let is_unused = |adapter, id| {
            self.active()
                .all(|p| (p.targetInfo.adapterId, p.targetInfo.id) != (adapter, id))
        };
        for (adapter, id) in self.targets(is_unused) {
            let way = self.all.iter().find_map(|path| {
                let name = self.name(path).filter(|name| !attached.contains(name))?;
                ((path.targetInfo.adapterId, path.targetInfo.id) == (adapter, id)
                    && path.targetInfo.targetAvailable.as_bool())
                .then_some((name, *path))
            });
            if let Some(way) = way {
                attached.push(way.0);
                found.push(way);
            }
        }
        found.truncate(self.targets(is_unused).len().saturating_sub(missing.len()));
        found
    }

    /// The desktop with one more display, to the right of the others.
    pub fn with(&self, mut path: DISPLAYCONFIG_PATH_INFO, mode: Mode) -> Layout {
        let mut layout = self.active.clone();
        path.flags |= DISPLAYCONFIG_PATH_ACTIVE;
        path.sourceInfo.Anonymous.modeInfoIdx = layout.modes.len() as u32;
        // Lets Windows work out the signal from the refresh rate.
        path.targetInfo.Anonymous.modeInfoIdx = DISPLAYCONFIG_PATH_MODE_IDX_INVALID;
        path.targetInfo.refreshRate = DISPLAYCONFIG_RATIONAL {
            Numerator: mode.hz,
            Denominator: 1,
        };
        path.targetInfo.scanLineOrdering = DISPLAYCONFIG_SCANLINE_ORDERING_PROGRESSIVE;
        layout.modes.push(DISPLAYCONFIG_MODE_INFO {
            infoType: DISPLAYCONFIG_MODE_INFO_TYPE_SOURCE,
            id: path.sourceInfo.id,
            adapterId: path.sourceInfo.adapterId,
            Anonymous: DISPLAYCONFIG_MODE_INFO_0 {
                sourceMode: DISPLAYCONFIG_SOURCE_MODE {
                    width: mode.width,
                    height: mode.height,
                    pixelFormat: DISPLAYCONFIG_PIXELFORMAT_32BPP,
                    position: layout.right_edge(),
                },
            },
        });
        layout.paths.push(path);
        layout
    }

    /// The desktop without some virtual displays. `None` if the real ones have to come back for
    /// that: nothing would be left, or the one that stood in for them goes.
    pub fn without(&self, names: &[Name]) -> Option<Layout> {
        let mut layout = self.active.clone();
        let mut stood_in = false;
        for path in &mut layout.paths {
            if is_active(path) && self.name(path).is_some_and(|name| names.contains(&name)) {
                // The first display of a desktop is where its coordinates begin.
                let at = self.active.position(path).map(|source| source.position);
                stood_in |= at == Some(POINTL::default());
                path.flags &= !DISPLAYCONFIG_PATH_ACTIVE;
            }
        }
        let mut left = layout
            .paths
            .iter()
            .filter(|path| is_active(path))
            .peekable();
        left.peek()?;
        let has_real = left.any(|path| self.name(path).is_none());
        (has_real || !stood_in).then_some(layout)
    }

    /// The desktop with `name` as its first display, and without real ones.
    pub fn alone(&self, name: &Name) -> Option<Layout> {
        let mut layout = Layout::default();
        let first = self.active().find(|path| self.name(path) == Some(*name))?;
        layout.take_over(&self.active, first, Some(POINTL::default()));
        let others = self.attached().into_iter().filter(|n| n != name);
        self.append(&mut layout, &others.collect::<Vec<_>>());
        Some(layout)
    }

    /// The real displays of an `original` layout, and beside them those of the virtual ones that
    /// are here now and in `keep`.
    pub fn usual(&self, original: &Layout, keep: &[Name]) -> Layout {
        let mut layout = Layout::default();
        for path in &original.paths {
            if is_active(path) && self.name(path).is_none() {
                layout.take_over(original, path, None);
            }
        }
        self.append(&mut layout, keep);
        layout
    }

    fn append(&self, layout: &mut Layout, names: &[Name]) {
        for path in self.active() {
            if self.name(path).is_some_and(|name| names.contains(&name)) {
                let edge = layout.right_edge();
                layout.take_over(&self.active, path, Some(edge));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const REAL: LUID = LUID {
        LowPart: 77369,
        HighPart: 0,
    };
    const DRIVER: LUID = LUID {
        LowPart: 871_319_173,
        HighPart: 0,
    };

    fn name(source: u32) -> Name {
        let mut name = [0; 32];
        for (to, from) in name
            .iter_mut()
            .zip(format!(r"\\.\DISPLAY{}", 5 + source).encode_utf16())
        {
            *to = from;
        }
        name
    }

    fn path(adapter: LUID, source: u32, target: u32) -> DISPLAYCONFIG_PATH_INFO {
        let mut path = DISPLAYCONFIG_PATH_INFO::default();
        path.sourceInfo.adapterId = adapter;
        path.sourceInfo.id = source;
        path.sourceInfo.Anonymous.modeInfoIdx = DISPLAYCONFIG_PATH_MODE_IDX_INVALID;
        path.targetInfo.adapterId = adapter;
        path.targetInfo.id = target;
        path.targetInfo.Anonymous.modeInfoIdx = DISPLAYCONFIG_PATH_MODE_IDX_INVALID;
        path.targetInfo.targetAvailable = true.into();
        path
    }

    /// As read on the laptop, with the numbers that Windows gave: one real display of 2880x1800,
    /// and a driver with `count` displays, any of whose sources can go to any target.
    fn laptop(count: u32) -> Screens {
        let mut real = path(REAL, 0, 8_388_688);
        let mut all: Vec<_> = (0..4).map(|source| path(REAL, source, 8_388_688)).collect();
        for target in 0..count {
            all.extend((0..count).map(|source| path(DRIVER, source, 256 + target)));
        }
        let mut unplugged = path(REAL, 1, 8261);
        unplugged.targetInfo.targetAvailable = false.into();
        all.push(unplugged);
        real.flags = DISPLAYCONFIG_PATH_ACTIVE;
        real.sourceInfo.Anonymous.modeInfoIdx = 1;
        real.targetInfo.Anonymous.modeInfoIdx = 0;
        let signal = DISPLAYCONFIG_MODE_INFO {
            infoType: DISPLAYCONFIG_MODE_INFO_TYPE_TARGET,
            id: 8_388_688,
            adapterId: REAL,
            ..Default::default()
        };
        let source = DISPLAYCONFIG_MODE_INFO {
            infoType: DISPLAYCONFIG_MODE_INFO_TYPE_SOURCE,
            id: 0,
            adapterId: REAL,
            Anonymous: DISPLAYCONFIG_MODE_INFO_0 {
                sourceMode: DISPLAYCONFIG_SOURCE_MODE {
                    width: 2880,
                    height: 1800,
                    pixelFormat: DISPLAYCONFIG_PIXELFORMAT_32BPP,
                    position: POINTL::default(),
                },
            },
        };
        Screens {
            active: Layout {
                paths: vec![real],
                modes: vec![signal, source],
            },
            all,
            virtuals: (0..count)
                .map(|id| Source {
                    adapter: DRIVER,
                    id,
                    name: name(id),
                })
                .collect(),
        }
    }

    fn mode(width: u32, height: u32) -> Mode {
        Mode::new(width, height, 60).unwrap()
    }

    fn add(screens: &mut Screens, size: (u32, u32)) -> Name {
        let (name, path) = screens.free(&[])[0];
        screens.active = screens.with(path, mode(size.0, size.1));
        name
    }

    /// Name (`None` for the real one), position and width of each display in use.
    fn seen(screens: &Screens, layout: &Layout) -> Vec<(Option<Name>, i32, u32)> {
        let one = |path| {
            let source = layout.position(path).unwrap();
            (screens.name(path), source.position.x, source.width)
        };
        let active = layout.paths.iter().filter(|path| is_active(path));
        active.map(one).collect()
    }

    #[test]
    fn free_ones_are_counted_by_what_is_plugged_in() {
        for count in [0, 1, 4] {
            let mut screens = laptop(count);
            assert_eq!(screens.count(), count as usize);
            for used in 0..count {
                let free = screens.free(&[]);
                assert_eq!(free.len(), (count - used) as usize);
                // No two ways may share a source or a target.
                for (i, (_, a)) in free.iter().enumerate() {
                    for (_, b) in &free[..i] {
                        assert_ne!(a.sourceInfo.id, b.sourceInfo.id);
                        assert_ne!(a.targetInfo.id, b.targetInfo.id);
                    }
                }
                let new = add(&mut screens, (1920, 1080));
                assert_eq!(new, name(used));
                assert_eq!(screens.attached().last(), Some(&new));
            }
            assert!(screens.free(&[]).is_empty());
            assert_eq!(screens.count(), count as usize);
        }
    }

    #[test]
    fn a_driver_with_more_sources_than_displays_offers_only_the_displays() {
        let mut screens = laptop(4);
        for path in &mut screens.all {
            if path.targetInfo.adapterId == DRIVER && path.targetInfo.id > 256 {
                path.targetInfo.targetAvailable = false.into();
            }
        }
        assert_eq!(screens.count(), 1);
        assert_eq!(screens.free(&[]).len(), 1);
        add(&mut screens, (1920, 1080));
        assert!(screens.free(&[]).is_empty());
    }

    #[test]
    fn one_that_windows_dropped_is_kept_for_its_owner() {
        let mut screens = laptop(2);
        let free = screens.free(&[name(0)]);
        assert_eq!(free.len(), 1);
        assert_eq!(free[0].0, name(1));
        screens.active = screens.with(free[0].1, mode(1920, 1080));
        assert!(screens.free(&[name(0)]).is_empty());
        // The owner's own way back.
        assert_eq!(screens.free(&[])[0].0, name(0));
        assert!(laptop(1).free(&[name(0)]).is_empty());
    }

    #[test]
    fn each_goes_to_the_right_and_leaves_alone() {
        let mut screens = laptop(4);
        let a = add(&mut screens, (1920, 1080));
        let b = add(&mut screens, (2560, 1440));
        let all = [
            (None, 0, 2880),
            (Some(a), 2880, 1920),
            (Some(b), 4800, 2560),
        ];
        assert_eq!(seen(&screens, &screens.active), all);
        screens.active = screens.without(&[a]).unwrap();
        assert_eq!(screens.attached(), [b]);
        // Its place is free again, and the next one takes it.
        assert_eq!(add(&mut screens, (1280, 720)), a);
        let layout = screens.without(&[a, b]).unwrap();
        assert_eq!(seen(&screens, &layout), all[..1]);
        assert_eq!(screens.without(&[]).unwrap().paths.len(), 4);
    }

    #[test]
    fn a_stand_in_leaves_other_viewers_displays() {
        let mut screens = laptop(4);
        let original = screens.active.clone();
        let second = add(&mut screens, (1920, 1080));
        let stand_in = add(&mut screens, (2560, 1440));
        screens.active = screens.alone(&stand_in).unwrap();
        assert_eq!(
            seen(&screens, &screens.active),
            [(Some(stand_in), 0, 2560), (Some(second), 2560, 1920)]
        );
        // The second monitor may go. The stand-in may not without bringing the real ones back.
        assert!(screens.without(&[second]).is_some());
        assert!(screens.without(&[stand_in]).is_none());
        assert!(screens.without(&[second, stand_in]).is_none());
        // Another one comes meanwhile, and then the viewer with the stand-in leaves.
        let third = add(&mut screens, (1280, 720));
        assert_eq!(
            seen(&screens, &screens.usual(&original, &[second, third])),
            [
                (None, 0, 2880),
                (Some(second), 2880, 1920),
                (Some(third), 4800, 1280)
            ]
        );
        let usual = screens.usual(&original, &[]);
        assert_eq!(seen(&screens, &usual), [(None, 0, 2880)]);
        // The indexes point at the right entries, also for the signal.
        // SAFETY: both sides of these unions are numbers.
        let (source, target) = unsafe {
            let path = &usual.paths[0];
            (
                path.sourceInfo.Anonymous.modeInfoIdx,
                path.targetInfo.Anonymous.modeInfoIdx,
            )
        };
        assert_eq!(usual.modes[source as usize].infoType.0, 1);
        assert_eq!(usual.modes[target as usize].infoType.0, 2);
        assert!(screens.alone(&name(3)).is_none());
    }
}
