//! More of the PC than its card, processor and memory's amount: the memory's sticks and their speed, the power
//! plan, the battery, the slot the card is in, the processor's cores and the screen's rate. Each is read once,
//! without admin rights and in well under a second, and one that cannot be read is left out: nothing is guessed.
//! They go into an upload's summary ([`crate::summary`]), so that the same PC can be seen before and after a change.
//!
//! Only reads: nothing of Windows' settings is touched.
use serde_json::{Map, Value};
use windows_sys::core::GUID;

/// What was read. `None`, or empty: not known.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Facts {
    /// The slowest stick's speed in use and the speed it is rated for, in MT/s.
    pub ram_mts: Option<u32>,
    pub ram_rated: Option<u32>,
    pub ram_sticks: Option<u32>,
    /// The channels with a stick in them, where the board names them.
    pub ram_channels: Option<u32>,
    /// Only where the channels could not be told: the names the board gives the places its sticks are in, and the
    /// board's maker and model, so that its way of naming them can be learnt. Never shown to the player.
    pub ram_slots: Vec<String>,
    pub board: Option<String>,
    /// `saver`, `balanced`, `high` or `other`.
    pub power: Option<&'static str>,
    /// The plan's name as Windows shows it ("Balanced", "AMD Ryzen Balanced"). For the player's eyes only: a plan
    /// can be one they made and named, so it is never sent.
    pub power_name: Option<String>,
    /// The highest state the processor is allowed, in percent, on the power it runs on now.
    pub cpu_max_pct: Option<u32>,
    pub laptop: Option<bool>,
    /// Running on its battery.
    pub battery: Option<bool>,
    /// The PCIe lanes the card uses, and the most it can.
    pub lanes: Option<u32>,
    pub lanes_max: Option<u32>,
    /// The graphics chips, by their names.
    pub cards: Vec<String>,
    pub cores: Option<u32>,
    pub threads: Option<u32>,
    /// The processor's third-level cache, all of it.
    pub cache_mb: Option<u32>,
    /// The primary screen's rate.
    pub hz: Option<u32>,
    /// Whether the PC starts by UEFI; false: in the older way (legacy, CSM), where Resizable BAR cannot be had.
    pub uefi: Option<bool>,
    /// The language Windows shows itself in to this player, as its tag (`pt-BR`).
    pub windows_lang: Option<String>,
}

impl Facts {
    /// As the summary takes them, by the names the intake knows.
    pub fn said(&self) -> Map<String, Value> {
        let mut o = Map::new();
        let mut put = |name: &str, value: Option<Value>| o.extend(value.map(|v| (name.to_owned(), v)));
        put("ram_mts", self.ram_mts.map(Value::from));
        put("ram_rated", self.ram_rated.map(Value::from));
        put("ram_sticks", self.ram_sticks.map(Value::from));
        put("ram_channels", self.ram_channels.map(Value::from));
        put("ram_slots", (!self.ram_slots.is_empty()).then(|| self.ram_slots.clone().into()));
        put("board", self.board.clone().map(Value::from));
        put("power", self.power.map(Value::from));
        put("cpu_max_pct", self.cpu_max_pct.map(Value::from));
        put("laptop", self.laptop.map(Value::from));
        put("battery", self.battery.map(Value::from));
        put("lanes", self.lanes.map(Value::from));
        put("lanes_max", self.lanes_max.map(Value::from));
        put("cards", (!self.cards.is_empty()).then(|| self.cards.clone().into()));
        put("cores", self.cores.map(Value::from));
        put("threads", self.threads.map(Value::from));
        put("cache_mb", self.cache_mb.map(Value::from));
        put("hz", self.hz.map(Value::from));
        put("uefi", self.uefi.map(Value::from));
        put("windows_lang", self.windows_lang.clone().map(Value::from));
        o
    }
}

/// Reads them all; `card` is the card the game runs on, whose slot is meant.
pub fn read(card: &str) -> Facts {
    let mut facts = Facts::default();
    if crate::system::on_wine() {
        return facts;
    }
    if let Some(board) = firmware_tables().map(|tables| board(&tables)) {
        (facts.ram_mts, facts.ram_rated, facts.ram_sticks, facts.ram_channels, facts.laptop) = (board.mts, board.rated, board.sticks, board.channels, board.laptop);
        if board.sticks.is_some() && board.channels.is_none() {
            (facts.ram_slots, facts.board) = (board.slots, board.model);
        }
    }
    let on_battery = on_battery();
    // (A PC with a battery is a laptop whatever its case says of itself.)
    if on_battery.is_some_and(|(_, has)| has) {
        facts.laptop = Some(true);
    }
    facts.battery = on_battery.map(|(on, _)| on);
    (facts.power, facts.cpu_max_pct, facts.power_name) = power(facts.battery == Some(true));
    (facts.cards, facts.lanes, facts.lanes_max, _) = cards(card);
    if let Some(p) = processor_information().map(|said| processors(&said)) {
        (facts.cores, facts.threads, facts.cache_mb) = (p.0, p.1, p.2);
    }
    facts.hz = screen_rate();
    facts.uefi = starts_by_uefi();
    facts.windows_lang = windows_language();
    facts
}

/// What the board's own tables (SMBIOS) say of the memory and the case.
#[derive(Debug, Default, PartialEq, Eq)]
struct Board {
    mts: Option<u32>,
    rated: Option<u32>,
    sticks: Option<u32>,
    channels: Option<u32>,
    laptop: Option<bool>,
    /// The places with a stick in them, as the board names them (and their banks), and the board's maker and model.
    slots: Vec<String>,
    model: Option<String>,
}

/// A text of the board's, fit to send: its printable letters alone, and no longer than a name is.
fn named(text: &str) -> String {
    text.chars().filter(|c| c.is_ascii_graphic() || *c == ' ').take(40).collect::<String>().trim().to_owned()
}

/// The channel a stick's place is named with (`ChannelA-DIMM0`, `P0 CHANNEL B`, `CHANNEL_A`), in upper case.
fn channel(place: &str) -> Option<char> {
    let upper = place.to_ascii_uppercase();
    let after = &upper[upper.find("CHANNEL")? + "CHANNEL".len()..];
    after.trim_start_matches([' ', '-', '_']).chars().next().filter(char::is_ascii_alphanumeric)
}

/// The channel in a place named by its letter, as most desktop boards do (`DIMM_A1`, `DIMM B2`, `DIMMA1`, `A1_DIMM`,
/// and `DIMM A` where each channel has one place). A place named by a number alone (`DIMM 1`, `DIMM0`) says nothing
/// of its channel, as boards count them differently: none, and nothing guessed.
fn lettered(place: &str) -> Option<char> {
    let upper = place.to_ascii_uppercase();
    let is_letter = |c: &char| ('A'..='H').contains(c);
    if let Some(at) = upper.find("DIMM") {
        let mut after = upper[at + 4..].trim_start_matches([' ', '-', '_']).chars();
        let (letter, next) = (after.next().filter(is_letter)?, after.next());
        return next.is_none_or(|c| c.is_ascii_digit() || !c.is_ascii_alphanumeric()).then_some(letter);
    }
    None
}

/// The channel of a stick's place, from its own name and its bank's: the word "channel" in either before a letter.
fn channel_of(place: Option<&str>, bank: Option<&str>) -> Option<char> {
    let worded = place.and_then(channel).or_else(|| bank.and_then(channel));
    worded.or_else(|| place.and_then(lettered)).or_else(|| place.and_then(|p| {
        // (`A1_DIMM`: the letter and its number first.)
        let upper = p.trim().to_ascii_uppercase();
        let mut c = upper.chars();
        let (letter, digit, rest) = (c.next()?, c.next()?, c.as_str());
        (('A'..='H').contains(&letter) && digit.is_ascii_digit() && rest.trim_start_matches(['_', '-', ' ']).starts_with("DIMM")).then_some(letter)
    }))
}

/// `tables` is what follows the eight bytes of Windows' own header. A table cut short ends the reading; what was
/// read till then counts.
fn board(tables: &[u8]) -> Board {
    let u16_at = |at: usize| tables.get(at..at + 2).map(|b| u32::from(u16::from_le_bytes([b[0], b[1]])));
    // (The memory all runs at one speed, so of sticks of two kits the lower rating is the one it can be held to.)
    let (mut sticks, mut slowest, mut least_rated, mut channels, mut unnamed, mut laptop) = (0u32, None::<u32>, None::<u32>, Vec::new(), false, None);
    let (mut slots, mut model) = (Vec::new(), None);
    let mut i = 0;
    while i + 4 <= tables.len() {
        let (kind, len) = (tables[i], usize::from(tables[i + 1]));
        if len < 4 || i + len > tables.len() {
            break;
        }
        // Its texts follow it, each ended by a zero, and the last by one more.
        let (mut texts, mut j, mut ended) = (Vec::new(), i + len, false);
        if tables.get(j..j + 2) == Some(&[0, 0]) {
            (j, ended) = (j + 2, true);
        } else {
            while let Some(end) = tables.get(j..).and_then(|rest| rest.iter().position(|b| *b == 0)) {
                if end == 0 {
                    (j, ended) = (j + 1, true);
                    break;
                }
                texts.push(String::from_utf8_lossy(&tables[j..j + end]).into_owned());
                j += end + 1;
            }
        }
        let text = |number: Option<&u8>| number.and_then(|n| texts.get(usize::from(*n).checked_sub(1)?)).map(String::as_str);
        match kind {
            // The case: a kind that is carried about.
            // The board itself: who made it and its model. (Its serial number is another text, and is not read.)
            2 if len > 5 && model.is_none() => {
                let both: Vec<String> = [0x04, 0x05].iter().filter_map(|at| text(tables.get(i + at))).map(named).filter(|t| !t.is_empty()).collect();
                model = (!both.is_empty()).then(|| both.join(" "));
            }
            3 if len > 5 => laptop = Some(matches!(tables[i + 5] & 0x7F, 8 | 9 | 10 | 14 | 30 | 31 | 32)),
            // A place for a stick: its size (0: empty), the speed it is rated for and the one it runs at.
            17 if len >= 0x17 => {
                let size = u16_at(i + 0x0C).unwrap_or(0);
                if size != 0 && size != 0xFFFF {
                    sticks += 1;
                    let speed = |at: usize| u16_at(i + at).filter(|mts| (400..20_000).contains(mts));
                    let (rated, in_use) = (speed(0x15), if len >= 0x22 { speed(0x20) } else { None });
                    if in_use.is_some() {
                        slowest = slowest.into_iter().chain(in_use).min();
                        least_rated = least_rated.into_iter().chain(rated).min();
                    }
                    let (place, bank) = (text(tables.get(i + 0x10)), text(tables.get(i + 0x11)));
                    if slots.len() < 8 {
                        let both: Vec<String> = place.into_iter().chain(bank).map(named).filter(|t| !t.is_empty()).collect();
                        slots.push(both.join(" / "));
                    }
                    match channel_of(place, bank) {
                        Some(channel) if !channels.contains(&channel) => channels.push(channel),
                        Some(_) => {}
                        None => unnamed = true,
                    }
                }
            }
            _ => {}
        }
        if !ended {
            break;
        }
        i = j;
    }
    Board {
        mts: slowest,
        rated: slowest.and(least_rated),
        sticks: (sticks > 0).then_some(sticks),
        channels: (!channels.is_empty() && !unnamed).then_some(channels.len() as u32),
        laptop,
        slots,
        model,
    }
}

/// The board's tables, as Windows hands them to anyone, without its header.
fn firmware_tables() -> Option<Vec<u8>> {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetSystemFirmwareTable(provider: u32, id: u32, buf: *mut u8, size: u32) -> u32;
    }
    const RSMB: u32 = u32::from_be_bytes(*b"RSMB");
    // SAFETY: asked for its size alone.
    let size = unsafe { GetSystemFirmwareTable(RSMB, 0, std::ptr::null_mut(), 0) };
    if !(16..=4 << 20).contains(&size) {
        return None;
    }
    let mut buf = vec![0u8; size as usize];
    // SAFETY: a buffer of the size it is told.
    let got = unsafe { GetSystemFirmwareTable(RSMB, 0, buf.as_mut_ptr(), size) };
    (16..=size).contains(&got).then(|| buf[8..got as usize].to_vec())
}

/// Whether the PC runs on its battery, and whether it has one.
fn on_battery() -> Option<(bool, bool)> {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetSystemPowerStatus(status: *mut [u8; 12]) -> i32;
    }
    // (The line's state, the battery's flags, its charge, a flag, and two times.)
    let mut status = [0u8; 12];
    // SAFETY: the twelve bytes of a SYSTEM_POWER_STATUS.
    if unsafe { GetSystemPowerStatus(&mut status) } == 0 || status[0] > 1 {
        return None;
    }
    // (Flag 128: no battery; 255: not known.)
    Some((status[0] == 0, status[1] != 255 && status[1] & 128 == 0))
}

/// The power plan in use by its kind, and the processor's highest allowed state on the power the PC runs on.
fn power(on_battery: bool) -> (Option<&'static str>, Option<u32>, Option<String>) {
    #[link(name = "powrprof")]
    unsafe extern "system" {
        fn PowerGetActiveScheme(root: *mut core::ffi::c_void, scheme: *mut *mut GUID) -> u32;
        fn PowerReadACValueIndex(root: *mut core::ffi::c_void, scheme: *const GUID, group: *const GUID, setting: *const GUID, value: *mut u32) -> u32;
        fn PowerReadDCValueIndex(root: *mut core::ffi::c_void, scheme: *const GUID, group: *const GUID, setting: *const GUID, value: *mut u32) -> u32;
        fn PowerReadFriendlyName(root: *mut core::ffi::c_void, scheme: *const GUID, group: *const GUID, setting: *const GUID, buffer: *mut u8, size: *mut u32) -> u32;
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn LocalFree(memory: *mut core::ffi::c_void) -> *mut core::ffi::c_void;
    }
    const SAVER: GUID = GUID::from_u128(0xa1841308_3541_4fab_bc81_f71556f20b4a);
    const BALANCED: GUID = GUID::from_u128(0x381b4222_f694_41f0_9685_ff5bb260df2e);
    const HIGH: GUID = GUID::from_u128(0x8c5e7fda_e8bf_4a96_9a85_a6e23a8c635c);
    const ULTIMATE: GUID = GUID::from_u128(0xe9a42b02_d5df_448d_aa00_03f14749eb61);
    const PROCESSOR: GUID = GUID::from_u128(0x54533251_82be_4824_96c1_47b60b740d00);
    const HIGHEST_STATE: GUID = GUID::from_u128(0xbc5038f7_23e0_4960_96da_33abaf5935ec);
    let same = |a: &GUID, b: &GUID| (a.data1, a.data2, a.data3, a.data4) == (b.data1, b.data2, b.data3, b.data4);
    let mut scheme: *mut GUID = std::ptr::null_mut();
    // SAFETY: Windows allocates the plan's id, which is freed below.
    if unsafe { PowerGetActiveScheme(std::ptr::null_mut(), &mut scheme) } != 0 || scheme.is_null() {
        return (None, None, None);
    }
    // SAFETY: the id just given.
    let plan = unsafe { &*scheme };
    let kind = if same(plan, &SAVER) {
        "saver"
    } else if same(plan, &BALANCED) {
        "balanced"
    } else if same(plan, &HIGH) || same(plan, &ULTIMATE) {
        "high"
    } else {
        "other"
    };
    let mut highest = 0u32;
    // SAFETY: ids that live through the call, and a u32 to write.
    let read = unsafe {
        if on_battery { PowerReadDCValueIndex(std::ptr::null_mut(), scheme, &PROCESSOR, &HIGHEST_STATE, &mut highest) } else { PowerReadACValueIndex(std::ptr::null_mut(), scheme, &PROCESSOR, &HIGHEST_STATE, &mut highest) }
    } == 0;
    // The plan's name, in Windows' language: UTF-16 with its end, into a buffer of `size` bytes.
    let mut wide = [0u16; 256];
    let mut size = std::mem::size_of_val(&wide) as u32;
    // SAFETY: the plan's id, and a buffer with its size in bytes, which the call does not write past.
    let named = unsafe { PowerReadFriendlyName(std::ptr::null_mut(), scheme, std::ptr::null(), std::ptr::null(), wide.as_mut_ptr().cast(), &mut size) } == 0;
    let name = named.then(|| String::from_utf16_lossy(&wide[..wide.iter().position(|c| *c == 0).unwrap_or(wide.len())]).trim().to_owned()).filter(|n| !n.is_empty() && n.chars().count() <= 60);
    // SAFETY: what PowerGetActiveScheme allocated, freed once.
    unsafe { LocalFree(scheme.cast()) };
    (Some(kind), Some(highest).filter(|pct| read && (1..=100).contains(pct)), name)
}

/// The cores, the threads and the third-level cache in MB, of what `GetLogicalProcessorInformation` wrote: records
/// of 32 bytes, each a mask of threads, a kind (0: a core, 2: a cache) and, of a cache, its level and size.
fn processors(said: &[u8]) -> (Option<u32>, Option<u32>, Option<u32>) {
    let (mut cores, mut threads, mut cache) = (0u32, 0u32, 0u64);
    for record in said.chunks_exact(32) {
        let u32_at = |at: usize| u32::from_le_bytes([record[at], record[at + 1], record[at + 2], record[at + 3]]);
        match u32_at(8) {
            0 => {
                cores += 1;
                threads += u64::from_le_bytes(record[..8].try_into().unwrap_or_default()).count_ones();
            }
            2 if record[16] == 3 => cache += u64::from(u32_at(20)),
            _ => {}
        }
    }
    ((cores > 0).then_some(cores), (threads > 0).then_some(threads), (cache > 0).then_some((cache >> 20) as u32))
}

fn processor_information() -> Option<Vec<u8>> {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetLogicalProcessorInformation(buf: *mut u8, len: *mut u32) -> i32;
    }
    if size_of::<usize>() != 8 {
        return None;
    }
    let mut len = 0u32;
    // SAFETY: asked for its size alone, which it writes.
    unsafe { GetLogicalProcessorInformation(std::ptr::null_mut(), &mut len) };
    if !(32..=1 << 20).contains(&len) {
        return None;
    }
    // (Of u64: the records hold masks.)
    let mut buf = vec![0u64; (len as usize).div_ceil(8)];
    // SAFETY: a buffer of at least the size it is told.
    let ok = unsafe { GetLogicalProcessorInformation(buf.as_mut_ptr().cast(), &mut len) } != 0;
    ok.then(|| buf.iter().flat_map(|word| word.to_le_bytes()).take(len as usize).collect())
}

/// The first of the languages Windows shows itself in to this player.
fn windows_language() -> Option<String> {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetUserPreferredUILanguages(flags: u32, count: *mut u32, names: *mut u16, size: *mut u32) -> i32;
    }
    const MUI_LANGUAGE_NAME: u32 = 8;
    let (mut count, mut size) = (0u32, 0u32);
    // SAFETY: no buffer: asked for the size alone.
    if unsafe { GetUserPreferredUILanguages(MUI_LANGUAGE_NAME, &mut count, std::ptr::null_mut(), &mut size) } == 0 || !(2..=4096).contains(&size) {
        return None;
    }
    let mut names = vec![0u16; size as usize];
    // SAFETY: a buffer of the size it is told.
    if unsafe { GetUserPreferredUILanguages(MUI_LANGUAGE_NAME, &mut count, names.as_mut_ptr(), &mut size) } == 0 {
        return None;
    }
    language_tag(&String::from_utf16_lossy(names.split(|unit| *unit == 0).next()?))
}

/// A language's tag as it is sent: letters, digits and hyphens, and none where it is no tag.
fn language_tag(name: &str) -> Option<String> {
    let fits = (2..=16).contains(&name.len()) && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
    fits.then(|| name.to_owned())
}

/// Whether Windows was started by UEFI, as it says itself; none where it does not know.
fn starts_by_uefi() -> Option<bool> {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetFirmwareType(kind: *mut u32) -> i32;
    }
    let mut kind = 0u32;
    // SAFETY: a u32 to write.
    let ok = unsafe { GetFirmwareType(&mut kind) } != 0;
    // (1: the older BIOS way; 2: UEFI.)
    match kind {
        1 if ok => Some(false),
        2 if ok => Some(true),
        _ => None,
    }
}

fn screen_rate() -> Option<u32> {
    use windows_sys::Win32::Graphics::Gdi::{DEVMODEW, ENUM_CURRENT_SETTINGS, EnumDisplaySettingsW};
    let mut mode = DEVMODEW { dmSize: size_of::<DEVMODEW>() as u16, ..Default::default() };
    // SAFETY: the primary display's current mode, a sized structure.
    let ok = unsafe { EnumDisplaySettingsW(std::ptr::null(), ENUM_CURRENT_SETTINGS, &mut mode) } != 0;
    // (0 and 1: "the default rate", which is no rate.)
    Some(mode.dmDisplayFrequency).filter(|hz| ok && (20..=1000).contains(hz))
}

/// The graphics chips Windows has, and the PCIe lanes in use and at most of the one named `card` (of the only
/// one that says them, where none is named so). The link's width alone: its speed drops while the card idles.
/// Last, the largest range of addresses the card named so has, in bytes.
fn cards(card: &str) -> (Vec<String>, Option<u32>, Option<u32>, Option<u64>) {
    use windows_sys::Win32::Devices::DeviceAndDriverInstallation::{DIGCF_PRESENT, SP_DEVINFO_DATA, SPDRP_DEVICEDESC, SetupDiDestroyDeviceInfoList, SetupDiEnumDeviceInfo, SetupDiGetClassDevsW, SetupDiGetDeviceRegistryPropertyW};
    #[repr(C)]
    struct Key {
        id: GUID,
        number: u32,
    }
    #[link(name = "setupapi")]
    unsafe extern "system" {
        fn SetupDiGetDevicePropertyW(set: isize, device: *const SP_DEVINFO_DATA, key: *const Key, kind: *mut u32, buf: *mut u8, size: u32, needed: *mut u32, flags: u32) -> i32;
    }
    const DISPLAY: GUID = GUID::from_u128(0x4d36e968_e325_11ce_bfc1_08002be10318);
    const PCI: GUID = GUID::from_u128(0x3ab22e31_8264_4b4e_9af5_a8d2d8e33e62);
    const UINT32: u32 = 7;
    // SAFETY: the present devices of the display class; the list is destroyed below.
    let set = unsafe { SetupDiGetClassDevsW(&DISPLAY, std::ptr::null(), std::ptr::null_mut(), DIGCF_PRESENT) };
    if set == -1 || set == 0 {
        return (Vec::new(), None, None, None);
    }
    let mut found: Vec<(String, Option<(u32, u32)>)> = Vec::new();
    let mut ranges = Vec::new();
    for index in 0..16 {
        let mut device = SP_DEVINFO_DATA { cbSize: size_of::<SP_DEVINFO_DATA>() as u32, ..Default::default() };
        // SAFETY: a sized structure; the list is alive.
        if unsafe { SetupDiEnumDeviceInfo(set, index, &mut device) } == 0 {
            break;
        }
        let mut name = [0u16; 256];
        // SAFETY: a buffer of its size in bytes.
        let named = unsafe { SetupDiGetDeviceRegistryPropertyW(set, &device, SPDRP_DEVICEDESC, std::ptr::null_mut(), name.as_mut_ptr().cast(), (name.len() * 2) as u32, std::ptr::null_mut()) } != 0;
        let name = String::from_utf16_lossy(&name[..name.iter().position(|c| *c == 0).unwrap_or(0)]);
        let width = |number: u32| {
            let (key, mut kind, mut value) = (Key { id: PCI, number }, 0u32, [0u8; 4]);
            // SAFETY: a key that lives through the call, and four bytes for a number.
            let ok = unsafe { SetupDiGetDevicePropertyW(set, &device, &key, &mut kind, value.as_mut_ptr(), 4, std::ptr::null_mut(), 0) } != 0;
            Some(u32::from_le_bytes(value)).filter(|lanes| ok && kind == UINT32 && (1..=32).contains(lanes))
        };
        // (10: the width in use; 12: the most. 9 and 11 are the link's speeds.)
        let lanes = width(10).zip(width(12));
        if named && !name.trim().is_empty() {
            found.push((name.trim().chars().take(64).collect(), lanes));
            ranges.push(largest_range(device.DevInst));
        }
    }
    // SAFETY: the list made above, once.
    unsafe { SetupDiDestroyDeviceInfoList(set) };
    let same = |name: &str| !card.trim().is_empty() && (name.eq_ignore_ascii_case(card.trim()) || name.to_ascii_uppercase().contains(&card.trim().to_ascii_uppercase()));
    let with_lanes: Vec<&(String, Option<(u32, u32)>)> = found.iter().filter(|(_, lanes)| lanes.is_some()).collect();
    let lanes = found.iter().find(|(name, _)| same(name)).map_or_else(|| if with_lanes.len() == 1 { with_lanes[0].1 } else { None }, |(_, lanes)| *lanes);
    let range = found.iter().position(|(name, _)| same(name)).and_then(|n| ranges[n]);
    (found.iter().map(|(name, _)| name.clone()).take(4).collect(), lanes.map(|l| l.0), lanes.map(|l| l.1), range)
}

/// The largest range of addresses the processor reaches `card`'s memory through, in bytes, as Windows gave it at its
/// start: all of the memory with ReBAR, 256 MB without.
pub fn card_range(card: &str) -> Option<u64> {
    cards(card).3
}

fn largest_range(device: u32) -> Option<u64> {
    #[link(name = "cfgmgr32")]
    unsafe extern "system" {
        fn CM_Get_First_Log_Conf(conf: *mut usize, device: u32, flags: u32) -> u32;
        fn CM_Free_Log_Conf_Handle(conf: usize) -> u32;
        fn CM_Get_Next_Res_Des(next: *mut usize, from: usize, kind: u32, got: *mut u32, flags: u32) -> u32;
        fn CM_Free_Res_Des_Handle(resource: usize) -> u32;
        fn CM_Get_Res_Des_Data_Size(size: *mut u32, resource: usize, flags: u32) -> u32;
        fn CM_Get_Res_Des_Data(resource: usize, buf: *mut u8, size: u32, flags: u32) -> u32;
    }
    // (What the device was given, not what it could take; every kind of resource, of which memory is two.)
    const GIVEN: u32 = 2;
    const MEMORY: u32 = 1;
    const LARGE_MEMORY: u32 = 7;
    let mut conf = 0usize;
    // SAFETY: a handle to write, freed below.
    if unsafe { CM_Get_First_Log_Conf(&mut conf, device, GIVEN) } != 0 {
        return None;
    }
    let (mut at, mut largest) = (conf, None::<u64>);
    for _ in 0..64 {
        let (mut next, mut kind, mut size) = (0usize, 0u32, 0u32);
        // SAFETY: the handle before it, alive until the next is had.
        let more = unsafe { CM_Get_Next_Res_Des(&mut next, at, 0, &mut kind, 0) } == 0;
        if at != conf {
            // SAFETY: a resource's handle, freed once.
            unsafe { CM_Free_Res_Des_Handle(at) };
        }
        if !more {
            break;
        }
        at = next;
        // SAFETY: the handle just had, and a number to write.
        if (kind == MEMORY || kind == LARGE_MEMORY) && unsafe { CM_Get_Res_Des_Data_Size(&mut size, at, 0) } == 0 && (24..=4096).contains(&size) {
            let mut said = vec![0u8; size as usize];
            // SAFETY: a buffer of the size it is told.
            if unsafe { CM_Get_Res_Des_Data(at, said.as_mut_ptr(), size, 0) } == 0 {
                largest = largest.max(range_of(&said));
            }
        }
    }
    // SAFETY: the handle had first, freed once.
    unsafe { CM_Free_Log_Conf_Handle(conf) };
    largest
}

/// The length of a range as Windows writes it (`MEM_DES`): after a count and a kind, its first and its last address.
fn range_of(said: &[u8]) -> Option<u64> {
    let at = |n: usize| said.get(n..n + 8).and_then(|b| b.try_into().ok()).map(u64::from_le_bytes);
    at(16)?.checked_sub(at(8)?)?.checked_add(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cards_range_is_from_its_first_address_to_its_last() {
        let said = |first: u64, last: u64| [&[0u8; 8][..], &first.to_le_bytes(), &last.to_le_bytes(), &[0; 4]].concat();
        assert_eq!(range_of(&said(0xE000_0000, 0xEFFF_FFFF)), Some(256 << 20));
        assert_eq!(range_of(&said(0x7C_0000_0000, 0x7D_FFFF_FFFF)), Some(8 << 30));
        assert_eq!((range_of(&said(2, 1)), range_of(&[0; 20])), (None, None));
    }

    /// A place for a stick, as the board's tables have it.
    fn stick(size: u16, rated: u16, in_use: u16, place: &str, bank: &str) -> Vec<u8> {
        let mut t = vec![0u8; 0x28];
        (t[0], t[1], t[0x10], t[0x11]) = (17, 0x28, 1, 2);
        t[0x0C..0x0E].copy_from_slice(&size.to_le_bytes());
        t[0x15..0x17].copy_from_slice(&rated.to_le_bytes());
        t[0x20..0x22].copy_from_slice(&in_use.to_le_bytes());
        for text in [place, bank].into_iter().filter(|text| !text.is_empty()) {
            t.extend_from_slice(text.as_bytes());
            t.push(0);
        }
        t.push(0);
        t
    }

    fn case(kind: u8) -> Vec<u8> {
        let mut t = vec![3, 0x15, 0, 0, 1, kind];
        t.resize(0x15, 0);
        t.extend_from_slice(b"Maker\0\0");
        t
    }

    #[test]
    fn the_boards_tables_say_the_sticks_their_speed_and_the_case() {
        // A table of another kind with no text, then a desktop with two of four places filled, one stick slower.
        let mut tables = vec![0, 8, 0, 0, 0, 0, 0, 0, 0, 0];
        tables.extend(case(3));
        tables.extend(stick(16384, 3600, 3600, "DIMM_A1", "P0 CHANNEL A"));
        tables.extend(stick(0, 0, 0, "DIMM_A2", "P0 CHANNEL A"));
        tables.extend(stick(16384, 3200, 2133, "DIMM_B1", "P0 CHANNEL B"));
        tables.extend(stick(0, 0, 0, "DIMM_B2", "P0 CHANNEL B"));
        assert_eq!(board(&tables), Board { mts: Some(2133), rated: Some(3200), sticks: Some(2), channels: Some(2), laptop: Some(false), ..board(&tables) });
        // One stick; a notebook, whose case kind has its lock bit set.
        let one = [case(10 | 0x80), stick(8192, 3200, 3200, "ChannelA-DIMM0", "BANK 0")].concat();
        assert_eq!(board(&one), Board { mts: Some(3200), rated: Some(3200), sticks: Some(1), channels: Some(1), laptop: Some(true), ..board(&one) });
        // Two sticks in one channel; and places the board does not name by channel: not counted, not guessed.
        let same = [stick(8192, 3200, 3200, "CHANNEL_A DIMM 0", ""), stick(8192, 3200, 3200, "CHANNEL_A DIMM 1", "")].concat();
        assert_eq!(board(&same).channels, Some(1));
        let unnamed = [stick(8192, 3200, 3200, "DIMM 1", "BANK 0"), stick(8192, 3200, 3200, "ChannelB-DIMM0", "BANK 2")].concat();
        assert_eq!((board(&unnamed).sticks, board(&unnamed).channels), (Some(2), None));
        // A speed that is none (0, or of an unknown size) is left out; the stick still counts.
        let unknown = [stick(8192, 0, 0, "DIMM 1", ""), stick(0xFFFF, 3200, 2133, "DIMM 2", "")].concat();
        assert_eq!(board(&unknown), Board { sticks: Some(1), slots: vec!["DIMM 1".to_owned()], ..Board::default() });
        // Nothing, and tables cut anywhere: no panic, and what was whole counts.
        assert_eq!(board(&[]), Board::default());
        for end in 0..tables.len() {
            let _ = board(&tables[..end]);
        }
        assert_eq!(board(&tables[..tables.len() - 100]).sticks, Some(1));
    }

    #[test]
    fn a_channel_is_read_from_the_places_name() {
        assert_eq!(channel("ChannelA-DIMM0"), Some('A'));
        assert_eq!(channel("P0 CHANNEL B"), Some('B'));
        assert_eq!(channel("Channel-2 DIMM 1"), Some('2'));
        assert_eq!(channel("DIMM_A1"), None);
        assert_eq!(channel("CHANNEL"), None);
        // By the letter, as most desktop boards name them; a number alone says nothing.
        for (place, bank, is) in [
            ("DIMM_A1", "BANK 0", Some('A')), ("DIMM_B2", "BANK 3", Some('B')), ("DIMM B1", "", Some('B')), ("DIMMA2", "", Some('A')), ("DIMM-C1", "", Some('C')),
            ("DIMM A", "", Some('A')), ("A1_DIMM0", "", Some('A')), ("B2-DIMM", "", Some('B')), ("CPU1_DIMM_D1", "", Some('D')),
            ("DIMM 0", "P0 CHANNEL B", Some('B')), ("DIMM_A1", "CHANNEL B", Some('B')),
            ("DIMM 1", "BANK 0", None), ("DIMM0", "", None), ("DIMM1", "", None), ("Bottom-Slot 1(left)", "", None), ("DIMMS", "", None), ("DIMM ABC", "", None), ("", "", None),
        ] {
            assert_eq!(channel_of(Some(place), Some(bank)), is, "{place} / {bank}");
        }
        assert_eq!(channel_of(None, None), None);
        // This PC's own: four sticks of two kits, two to a channel, held to the lower rating.
        let own = [stick(8192, 3200, 3600, "DIMM_A1", "BANK 0"), stick(16384, 3600, 3600, "DIMM_A2", "BANK 1"), stick(8192, 3200, 3600, "DIMM_B1", "BANK 2"), stick(16384, 3600, 3600, "DIMM_B2", "BANK 3")].concat();
        assert_eq!(board(&own), Board { mts: Some(3600), rated: Some(3200), sticks: Some(4), channels: Some(2), laptop: None, ..board(&own) });
        // Where the channels cannot be told, the places' names and the board's go along, for its naming to be learnt;
        // where they can, neither does. Of the board only its maker and model: the serial number beside them is not read.
        let mut made = vec![2u8, 8, 0, 0, 1, 2, 3, 4];
        made.extend_from_slice(b"ASUSTeK COMPUTER INC.\0PRIME B450M-A\0Rev X.0x\0SERIAL123456\0\0");
        let numbered = [made.clone(), stick(8192, 3200, 3200, "DIMM 1", "BANK 0"), stick(0, 0, 0, "DIMM 2", "BANK 1"), stick(8192, 3200, 3200, "DIMM 3", "")].concat();
        let b = board(&numbered);
        assert_eq!((b.channels, b.slots.clone(), b.model.as_deref()), (None, vec!["DIMM 1 / BANK 0".to_owned(), "DIMM 3".to_owned()], Some("ASUSTeK COMPUTER INC. PRIME B450M-A")));
        let said = |b: Board| {
            let mut facts = Facts { ram_sticks: b.sticks, ram_channels: b.channels, ..Facts::default() };
            if b.sticks.is_some() && b.channels.is_none() {
                (facts.ram_slots, facts.board) = (b.slots, b.model);
            }
            Value::Object(facts.said())
        };
        assert_eq!(said(b), serde_json::json!({"ram_sticks": 2, "ram_slots": ["DIMM 1 / BANK 0", "DIMM 3"], "board": "ASUSTeK COMPUTER INC. PRIME B450M-A"}));
        assert_eq!(said(board(&[made, own].concat())), serde_json::json!({"ram_sticks": 4, "ram_channels": 2}));
        assert_eq!([language_tag("pt-BR"), language_tag("zh-Hant-TW"), language_tag("en"), language_tag(""), language_tag("C:\\Users\\Maria"), language_tag("x")], [Some("pt-BR".into()), Some("zh-Hant-TW".into()), Some("en".into()), None, None, None]);
        assert_eq!(Facts { windows_lang: Some("de-DE".into()), ..Facts::default() }.said()["windows_lang"], "de-DE");
        assert_eq!(named("  DIMM\u{7}\u{e9} 1  "), "DIMM 1");
        assert_eq!(named(&"x".repeat(99)).len(), 40);
    }

    #[test]
    fn cores_threads_and_the_cache_are_counted() {
        let record = |mask: u64, kind: u32, level: u8, size: u32| {
            let mut r = [0u8; 32];
            r[..8].copy_from_slice(&mask.to_le_bytes());
            r[8..12].copy_from_slice(&kind.to_le_bytes());
            r[16] = level;
            r[20..24].copy_from_slice(&size.to_le_bytes());
            r
        };
        // Six cores of two threads, two of one; a cache of each level, the third in two halves; a record of another kind.
        let mut said = Vec::new();
        for core in 0..6 {
            said.extend(record(0b11 << (core * 2), 0, 0, 0));
        }
        for core in 12..14 {
            said.extend(record(1 << core, 0, 0, 0));
        }
        for (level, size) in [(1, 32 << 10), (2, 512 << 10), (3, 16 << 20), (3, 16 << 20)] {
            said.extend(record(0xFFF, 2, level, size));
        }
        said.extend(record(0xFFFF, 3, 0, 0));
        assert_eq!(processors(&said), (Some(8), Some(14), Some(32)));
        assert_eq!(processors(&[]), (None, None, None));
        assert_eq!(processors(&said[..40]), (Some(1), Some(2), None), "a record cut short is not read");
    }

    /// What this PC says: each fact that must be readable on any Windows PC is, and is a number that can be.
    #[test]
    fn this_pc_answers() {
        if crate::system::on_wine() {
            return;
        }
        let facts = read("");
        println!("{:?}", facts.said());
        let (cores, threads) = (facts.cores.expect("cores"), facts.threads.expect("threads"));
        assert!((1..=512).contains(&cores) && threads >= cores && threads <= cores * 2, "{cores} cores, {threads} threads");
        assert!(facts.power.is_some());
        // (Its name is Windows' own, or the player's: read, and not empty.)
        println!("power plan: {:?}", facts.power_name);
        assert!(facts.power_name.as_ref().is_some_and(|n| !n.is_empty()));
        assert!(facts.uefi.is_some());
        assert!(facts.windows_lang.is_some());
        assert!(facts.battery.is_some());
        assert!(facts.ram_sticks.is_none_or(|sticks| (1..=64).contains(&sticks)));
        assert!(facts.ram_mts.zip(facts.ram_rated).is_none_or(|(mts, rated)| mts >= 400 && rated >= 400));
        assert!(facts.lanes.zip(facts.lanes_max).is_none_or(|(lanes, most)| lanes <= most));
        assert!(!facts.said().contains_key("cards") || !facts.cards.is_empty());
    }
}
