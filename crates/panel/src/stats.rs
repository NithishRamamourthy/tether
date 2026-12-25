//! How busy this PC is. Everything comes from Windows itself, without a driver or any rights.

use crate::source::Source;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::time::{Duration, Instant};
use windows::Wdk::Graphics::Direct3D::*;
use windows::Win32::Foundation::{FILETIME, LUID};
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::NetworkManagement::IpHelper::*;
use windows::Win32::NetworkManagement::Ndis::IfOperStatusUp;
use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
use windows::Win32::System::Performance::*;
use windows::Win32::System::SystemInformation::*;
use windows::Win32::System::Threading::GetSystemTimes;
use windows::core::{HSTRING, PCWSTR, w};

/// All loads are averages since the last look. Over a shorter time they are mostly noise.
const SHORTEST: Duration = Duration::from_millis(400);
/// So much busier must another card be than the main one, or the two would take turns while
/// both have nothing to do.
const HEAD_START: f64 = 10.0;

pub(crate) struct Stats {
    counters: Option<Counters>,
    cards: Cards,
    /// Such as `C:\`.
    drive: String,
    cpu: Option<Times>,
    network: Option<Traffic>,
    taken: Instant,
    told: Option<Value>,
}

impl Stats {
    pub fn new() -> Self {
        Self {
            counters: Counters::open(),
            cards: Cards::default(),
            drive: system_drive(),
            cpu: Times::now(),
            network: traffic(),
            taken: Instant::now(),
            told: None,
        }
    }

    fn look(&mut self) -> Value {
        let passed = self.taken.elapsed();
        let (mut cpu, mut gpu, mut busy, mut network) = (None, None, None, None);
        if passed >= SHORTEST {
            self.taken = Instant::now();
            let times = Times::now();
            cpu = self.cpu.zip(times).and_then(|(then, now)| now.since(then));
            self.cpu = times;
            let traffic = traffic();
            network = self
                .network
                .take()
                .zip(traffic.as_ref())
                .map(|(then, now)| rates(&then, now, passed));
            self.network = traffic;
            if let Some(counters) = self.counters.as_ref().filter(|c| c.collect()) {
                gpu = busiest(&counters.engines(), self.cards.current());
                busy = busy_disk(&counters.idle_disks(), &self.drive);
            }
        }
        json!({
            "cpu": cpu,
            "gpu": gpu.map(|(_, percent)| percent),
            "gpu_temp": gpu.and_then(|(card, _)| temperature(card)),
            "memory": memory().map(|(used, total)| json!({ "used": used, "total": total })),
            "disk": space(&self.drive)
                .map(|(used, total)| json!({ "busy": busy, "used": used, "total": total })),
            "network": network.map(|(down, up)| json!({ "down": down, "up": up })),
        })
    }
}

impl Source for Stats {
    fn read(&mut self) -> Value {
        // Asked again too early: nothing better is known yet.
        if let Some(told) = &self.told
            && self.taken.elapsed() < SHORTEST
        {
            return told.clone();
        }
        let now = self.look();
        self.told = Some(now.clone());
        now
    }
}

fn percent(value: f64) -> u8 {
    value.clamp(0.0, 100.0).round() as u8
}

/// Processor time since the start of Windows, over all cores.
#[derive(Clone, Copy)]
struct Times {
    idle: u64,
    all: u64,
}

impl Times {
    fn now() -> Option<Self> {
        let [mut idle, mut kernel, mut user] = [FILETIME::default(); 3];
        // SAFETY: valid locals.
        unsafe { GetSystemTimes(Some(&mut idle), Some(&mut kernel), Some(&mut user)) }.ok()?;
        let ticks =
            |time: FILETIME| u64::from(time.dwHighDateTime) << 32 | u64::from(time.dwLowDateTime);
        Some(Self {
            idle: ticks(idle),
            // The time of the kernel contains the idle time.
            all: ticks(kernel) + ticks(user),
        })
    }

    fn since(self, then: Self) -> Option<u8> {
        let all = self.all.checked_sub(then.all).filter(|all| *all > 0)?;
        let idle = self.idle.saturating_sub(then.idle);
        Some(percent(100.0 - idle as f64 * 100.0 / all as f64))
    }
}

/// Used and total bytes.
fn memory() -> Option<(u64, u64)> {
    let mut status = MEMORYSTATUSEX {
        dwLength: size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    // SAFETY: a valid local that knows its size.
    unsafe { GlobalMemoryStatusEx(&mut status) }.ok()?;
    let total = status.ullTotalPhys;
    Some((total.saturating_sub(status.ullAvailPhys), total))
}

fn system_drive() -> String {
    let mut path = [0; 260];
    // SAFETY: a valid buffer, whose length the wrapper passes on.
    let len = unsafe { GetSystemWindowsDirectoryW(Some(&mut path)) };
    match path[0] {
        letter if len > 0 && letter < 128 => format!("{}:\\", letter as u8 as char),
        _ => "C:\\".into(),
    }
}

/// Used and total bytes.
fn space(drive: &str) -> Option<(u64, u64)> {
    let (mut total, mut free) = (0, 0);
    // SAFETY: a NUL-terminated path and valid locals.
    unsafe {
        GetDiskFreeSpaceExW(
            &HSTRING::from(drive),
            None,
            Some(&mut total),
            Some(&mut free),
        )
    }
    .ok()?;
    Some((total.saturating_sub(free), total))
}

/// Windows' own performance counters.
struct Counters {
    query: PDH_HQUERY,
    engines: Option<PDH_HCOUNTER>,
    idle: Option<PDH_HCOUNTER>,
}

impl Counters {
    fn open() -> Option<Self> {
        let mut query = PDH_HQUERY::default();
        // SAFETY: a valid local. `drop` closes the query, and its counters with it.
        if unsafe { PdhOpenQueryW(PCWSTR::null(), 0, &mut query) } != 0 {
            return None;
        }
        let add = |path: PCWSTR| {
            let mut counter = PDH_HCOUNTER::default();
            // SAFETY: an open query, a NUL-terminated path and a valid local.
            let status = unsafe { PdhAddEnglishCounterW(query, path, 0, &mut counter) };
            (status == 0).then_some(counter)
        };
        let counters = Self {
            query,
            engines: add(w!(r"\GPU Engine(*)\Utilization Percentage")),
            idle: add(w!(r"\PhysicalDisk(*)\% Idle Time")),
        };
        // The next one is compared with this.
        counters.collect();
        Some(counters)
    }

    fn collect(&self) -> bool {
        // SAFETY: an open query.
        unsafe { PdhCollectQueryData(self.query) == 0 }
    }

    fn engines(&self) -> Vec<(String, f64)> {
        self.engines.map(values).unwrap_or_default()
    }

    fn idle_disks(&self) -> Vec<(String, f64)> {
        self.idle.map(values).unwrap_or_default()
    }
}

impl Drop for Counters {
    fn drop(&mut self) {
        // SAFETY: opened by us, and closed only here.
        unsafe { PdhCloseQuery(self.query) };
    }
}

/// Every instance of the counter that has a value.
fn values(counter: PDH_HCOUNTER) -> Vec<(String, f64)> {
    let (mut size, mut count) = (0, 0);
    // SAFETY: a counter of an open query and valid locals. This only asks for the size.
    let status = unsafe {
        PdhGetFormattedCounterArrayW(counter, PDH_FMT_DOUBLE, &mut size, &mut count, None)
    };
    if status != PDH_MORE_DATA {
        return Vec::new();
    }
    // The names follow the items in the same buffer. The items need its alignment.
    let mut buffer = vec![
        PDH_FMT_COUNTERVALUE_ITEM_W::default();
        (size as usize).div_ceil(size_of::<PDH_FMT_COUNTERVALUE_ITEM_W>())
    ];
    // SAFETY: the buffer has at least `size` bytes, and Windows checks that this is enough.
    let status = unsafe {
        PdhGetFormattedCounterArrayW(
            counter,
            PDH_FMT_DOUBLE,
            &mut size,
            &mut count,
            Some(buffer.as_mut_ptr()),
        )
    };
    if status != 0 {
        return Vec::new();
    }
    buffer
        .iter()
        .take(count as usize)
        .filter(|item| {
            matches!(
                item.FmtValue.CStatus,
                PDH_CSTATUS_VALID_DATA | PDH_CSTATUS_NEW_DATA
            )
        })
        .filter_map(|item| {
            // SAFETY: Windows filled in this item. Its name lies in the living buffer, and the
            // value has the format that we asked for.
            unsafe {
                Some((
                    item.szName.to_string().ok()?,
                    item.FmtValue.Anonymous.doubleValue,
                ))
            }
        })
        .collect()
}

/// A disk is named after its number and its drives: `0 C: D:`.
fn busy_disk(idle: &[(String, f64)], drive: &str) -> Option<u8> {
    let drive = drive.trim_end_matches('\\');
    idle.iter()
        .find(|(name, _)| name.split(' ').any(|word| word.eq_ignore_ascii_case(drive)))
        .map(|(_, idle)| percent(100.0 - idle))
}

/// What Windows calls a graphics card until the next restart.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Card {
    high: i32,
    low: u32,
}

/// The card, its part if several work as one, and the engine, out of
/// `pid_10064_luid_0x00000000_0x00012E39_phys_0_eng_0_engtype_3D`.
fn parse_engine(name: &str) -> Option<(Card, u32, u32)> {
    let mut words = name.split('_');
    let hex = |word: &str| u32::from_str_radix(word.strip_prefix("0x")?, 16).ok();
    words.find(|word| *word == "luid")?;
    let card = Card {
        high: hex(words.next()?)? as i32,
        low: hex(words.next()?)?,
    };
    words.find(|word| *word == "phys")?;
    let part = words.next()?.parse().ok()?;
    words.find(|word| *word == "eng")?;
    Some((card, part, words.next()?.parse().ok()?))
}

/// The card that has the most to do, out of `cards`, where the main one comes first. A card is as
/// busy as its busiest engine, as in the Task Manager.
fn busiest(engines: &[(String, f64)], cards: &[Card]) -> Option<(Card, u8)> {
    // Each program has its own share of an engine.
    let mut sums = BTreeMap::<_, f64>::new();
    for (name, load) in engines {
        if let Some(engine) = parse_engine(name) {
            *sums.entry(engine).or_default() += load;
        }
    }
    // A virtual display shows up as one more card of the same kind, but it has no engines.
    let mut loads = cards.iter().filter_map(|card| {
        sums.iter()
            .filter(|((other, ..), _)| other == card)
            .map(|(_, load)| load.min(100.0))
            .reduce(f64::max)
            .map(|load| (*card, load))
    });
    let main = loads.next()?;
    let other = loads.reduce(|one, other| if other.1 > one.1 { other } else { one });
    let (card, load) = other
        .filter(|other| other.1 > main.1 + HEAD_START)
        .unwrap_or(main);
    Some((card, percent(load)))
}

/// The real graphics cards. The counters also know software and chips that draw nothing.
#[derive(Default)]
struct Cards {
    factory: Option<IDXGIFactory1>,
    found: Vec<Card>,
}

impl Cards {
    /// The one with the most memory of its own comes first.
    fn current(&mut self) -> &[Card] {
        // SAFETY: a live object. It gets old when a card or its driver changes.
        let is_current = |f: &IDXGIFactory1| unsafe { f.IsCurrent() }.as_bool();
        if !self.factory.as_ref().is_some_and(is_current) {
            // SAFETY: a plain call.
            self.factory = unsafe { CreateDXGIFactory1() }.ok();
            self.found = self.factory.as_ref().map(cards).unwrap_or_default();
        }
        &self.found
    }
}

fn cards(factory: &IDXGIFactory1) -> Vec<Card> {
    let mut found: Vec<_> = (0..)
        // SAFETY: a live object, which returns an error after the last card.
        .map_while(|n| unsafe { factory.EnumAdapters1(n) }.ok())
        // SAFETY: a live object.
        .filter_map(|adapter| unsafe { adapter.GetDesc1() }.ok())
        .filter(|card| card.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 == 0)
        .map(|card| {
            let LUID { HighPart, LowPart } = card.AdapterLuid;
            let name = Card {
                high: HighPart,
                low: LowPart,
            };
            (std::cmp::Reverse(card.DedicatedVideoMemory), name)
        })
        .collect();
    found.sort();
    found.dedup();
    found.into_iter().map(|(_, card)| card).collect()
}

/// In °C, as the driver tells it to Windows. Not every driver does.
fn temperature(card: Card) -> Option<u32> {
    let mut opened = D3DKMT_OPENADAPTERFROMLUID {
        AdapterLuid: LUID {
            HighPart: card.high,
            LowPart: card.low,
        },
        hAdapter: 0,
    };
    // SAFETY: a valid local.
    unsafe { D3DKMTOpenAdapterFromLuid(&mut opened) }
        .ok()
        .ok()?;
    let mut data = D3DKMT_ADAPTER_PERFDATA::default();
    let mut query = D3DKMT_QUERYADAPTERINFO {
        hAdapter: opened.hAdapter,
        Type: KMTQAITYPE_ADAPTERPERFDATA,
        pPrivateDriverData: (&raw mut data).cast(),
        PrivateDriverDataSize: size_of_val(&data) as u32,
    };
    // SAFETY: the structure belongs to this question, and outlives it. We opened the adapter.
    let status = unsafe {
        let status = D3DKMTQueryAdapterInfo(&mut query);
        let _ = D3DKMTCloseAdapter(&D3DKMT_CLOSEADAPTER {
            hAdapter: opened.hAdapter,
        });
        status
    };
    status.ok().ok()?;
    celsius(data.Temperature)
}

/// Windows counts tenths, and 0 means that the driver does not know.
fn celsius(tenths: u32) -> Option<u32> {
    (1..2000).contains(&tenths).then(|| (tenths + 5) / 10)
}

/// Bytes that came in and went out through each interface, by its number.
type Traffic = BTreeMap<u64, (u64, u64)>;

fn traffic() -> Option<Traffic> {
    let mut table: *mut MIB_IF_TABLE2 = std::ptr::null_mut();
    // SAFETY: a valid local. On success it points to a table that we free below.
    unsafe { GetIfTable2(&mut table) }.ok().ok()?;
    // SAFETY: Windows wrote this many rows behind the head of the table. Nothing keeps a
    // reference to them after it is freed.
    unsafe {
        let rows = std::slice::from_raw_parts(
            (&raw const (*table).Table).cast::<MIB_IF_ROW2>(),
            (*table).NumEntries as usize,
        );
        let traffic = rows
            .iter()
            .filter(|row| {
                row.OperStatus == IfOperStatusUp
                    && is_real(row.InterfaceAndOperStatusFlags._bitfield)
            })
            .map(|row| (row.InterfaceLuid.Value, (row.InOctets, row.OutOctets)))
            .collect();
        FreeMibTable(table.cast_const().cast());
        Some(traffic)
    }
}

/// Virtual adapters and filters repeat what goes through the real one.
fn is_real(flags: u8) -> bool {
    const HARDWARE: u8 = 1;
    const FILTER: u8 = 2;
    flags & (HARDWARE | FILTER) == HARDWARE
}

/// Bytes per second, in and out. An interface that is new, or that began to count anew, says
/// nothing this time.
fn rates(then: &Traffic, now: &Traffic, passed: Duration) -> (u64, u64) {
    let (mut down, mut up) = (0, 0);
    for (interface, (came, went)) in now {
        if let Some((came_before, went_before)) = then.get(interface) {
            down += came.saturating_sub(*came_before);
            up += went.saturating_sub(*went_before);
        }
    }
    let rate = |bytes: u64| (bytes as f64 / passed.as_secs_f64()).round() as u64;
    (rate(down), rate(up))
}

#[cfg(test)]
mod tests {
    use super::*;

    const MAIN: Card = Card {
        high: 0,
        low: 0x12E39,
    };
    const SMALL: Card = Card { high: 1, low: 0xA };

    fn engine(process: u32, card: Card, number: u32, load: f64) -> (String, f64) {
        let Card { high, low } = card;
        let name =
            format!("pid_{process}_luid_0x{high:08X}_0x{low:08X}_phys_0_eng_{number}_engtype_3D");
        (name, load)
    }

    #[test]
    fn engine_names_are_understood() {
        let (name, _) = engine(10064, MAIN, 11, 0.0);
        assert_eq!(parse_engine(&name), Some((MAIN, 0, 11)));
        let nameless = "pid_4_luid_0x00000001_0x0000000A_phys_1_eng_2_engtype_";
        assert_eq!(parse_engine(nameless), Some((SMALL, 1, 2)));
        for name in [
            "",
            "_Total",
            "pid_4_luid_0x1",
            "pid_4_luid_1_2_phys_0_eng_0",
        ] {
            assert_eq!(parse_engine(name), None, "{name}");
        }
    }

    #[test]
    fn the_busiest_engine_of_the_busiest_card_counts() {
        let cards = [MAIN, SMALL];
        let shared = [
            engine(1, MAIN, 0, 30.0),
            engine(2, MAIN, 0, 40.4),
            engine(1, MAIN, 1, 50.0),
            engine(1, SMALL, 0, 60.0),
        ];
        assert_eq!(busiest(&shared, &cards), Some((MAIN, 70)));
        let full = [engine(1, MAIN, 0, 90.0), engine(2, MAIN, 0, 90.0)];
        assert_eq!(busiest(&full, &cards), Some((MAIN, 100)));
        let other = [engine(1, MAIN, 0, 5.0), engine(2, SMALL, 0, 40.0)];
        assert_eq!(busiest(&other, &cards), Some((SMALL, 40)));
        // What is not a real card does not count.
        assert_eq!(busiest(&other, &[MAIN]), Some((MAIN, 5)));
    }

    #[test]
    fn idle_cards_do_not_take_turns() {
        let idle = [engine(1, MAIN, 0, 1.0), engine(2, SMALL, 0, 4.0)];
        assert_eq!(busiest(&idle, &[MAIN, SMALL]), Some((MAIN, 1)));
        assert_eq!(busiest(&idle[1..], &[MAIN, SMALL]), Some((SMALL, 4)));
        assert_eq!(busiest(&[], &[MAIN]), None);
        assert_eq!(busiest(&idle, &[]), None);
    }

    #[test]
    fn the_disk_with_windows_counts() {
        let disks = [
            ("0 D:".to_string(), 10.0),
            ("1 E: C:".to_string(), 97.4),
            ("_Total".to_string(), 50.0),
        ];
        assert_eq!(busy_disk(&disks, "C:\\"), Some(3));
        assert_eq!(busy_disk(&disks, "X:\\"), None);
        assert_eq!(busy_disk(&[("0 C:".into(), 104.0)], "c:\\"), Some(0));
    }

    #[test]
    fn processor_load_is_what_was_not_idle() {
        let then = Times {
            idle: 100,
            all: 1000,
        };
        let now = |idle, all| Times { idle, all }.since(then);
        assert_eq!(now(175, 1100), Some(25));
        assert_eq!(now(300, 1100), Some(0));
        assert_eq!(now(100, 1000), None);
        assert_eq!(now(0, 0), None);
    }

    #[test]
    fn unknown_temperatures_are_left_out() {
        assert_eq!(celsius(0), None);
        assert_eq!(celsius(u32::MAX), None);
        assert_eq!(celsius(616), Some(62));
    }

    #[test]
    fn network_rates_survive_resets_and_new_interfaces() {
        let then = Traffic::from([(1, (1000, 500)), (2, (9_000_000, 9_000_000))]);
        let now = Traffic::from([
            (1, (5000, 1500)),
            (2, (10, 20)),
            (3, (7_000_000, 7_000_000)),
        ]);
        assert_eq!(rates(&then, &now, Duration::from_secs(2)), (2000, 500));
    }

    #[test]
    fn filters_and_virtual_interfaces_do_not_count() {
        assert!(is_real(0b101));
        assert!(!is_real(0b100));
        assert!(!is_real(0b111));
    }

    #[test]
    #[ignore = "reads this machine"]
    fn read_for_real() {
        let mut stats = Stats::new();
        println!("cards: {:x?}", stats.cards.current());
        for _ in 0..5 {
            let started = Instant::now();
            println!("{} in {:?}", stats.read(), started.elapsed());
            std::thread::sleep(Duration::from_secs(1));
        }
    }
}
