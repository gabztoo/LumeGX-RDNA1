//! The PC as the launcher reads it: the graphics card the layer runs on and its memory, an NVIDIA
//! card anywhere in it, the screen and its refresh rate, the RAM and the page files; the
//! suggestion of options for it, and the warning when Windows cannot give a run enough memory.

use crate::drivers::{self, Found};
use crate::paths::{Layer, wide};
use crate::texts::{Lang, fmt, text};
use larp_core::displays;

/// The sizes `larp.exe` takes (`larp-game`'s resolution option), all 16:9: the title has no other,
/// and the layer leaves any other out, so the game would run at its own size.
pub const RES_SIZES: [&str; 5] = ["3840x2160", "2560x1440", "1920x1080", "1664x936", "1280x720"];

#[derive(Clone, Debug)]
pub struct Hardware {
    pub gpu: String,
    pub vram_gb: f64,
    pub screen_w: u32,
    pub screen_h: u32,
    pub ram_gb: f64,
    /// The processor's name, as Windows shows it.
    pub cpu_name: Option<String>,
    /// `larp.exe` tried the cards and said which it takes, or that it takes none.
    pub card_asked: bool,
    /// `larp.exe` can make its device on no card here, for want of a feature ([`card_refused`]).
    pub card_refused: bool,
    /// The cards it named so ([`cards_refused`]).
    pub refused: Vec<String>,
    /// The one of them that no driver helps ([`too_old`]).
    pub too_old: Option<String>,
    /// The driver of the card the game runs on, or of the one refused. Not on Wine.
    pub driver: Option<Found>,
}

/// A registry value's text, or `None`.
fn reg_text(key: &str, name: &str) -> Option<String> {
    use windows_sys::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_MULTI_SZ, RRF_RT_REG_SZ, RegGetValueW};
    let (k, n) = (wide(key), wide(name));
    let mut buf = vec![0u16; 8192];
    let mut size = (buf.len() * 2) as u32;
    // SAFETY: terminated names; a buffer of `size` bytes.
    let ok = unsafe {
        RegGetValueW(HKEY_LOCAL_MACHINE, k.as_ptr(), n.as_ptr(), RRF_RT_REG_SZ | RRF_RT_REG_MULTI_SZ, std::ptr::null_mut(), buf.as_mut_ptr().cast(), &mut size)
    } == 0;
    ok.then(|| String::from_utf16_lossy(&buf[..(size as usize / 2).saturating_sub(1)]))
}

fn reg_u64(key: &str, name: &str) -> Option<u64> {
    use windows_sys::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_ANY, RegGetValueW};
    let (k, n) = (wide(key), wide(name));
    let mut buf = [0u8; 8];
    let mut size = 8u32;
    // SAFETY: terminated names; eight bytes.
    let ok = unsafe { RegGetValueW(HKEY_LOCAL_MACHINE, k.as_ptr(), n.as_ptr(), RRF_RT_ANY, std::ptr::null_mut(), buf.as_mut_ptr().cast(), &mut size) } == 0;
    ok.then(|| match size {
        4 => u64::from(u32::from_le_bytes([buf[0], buf[1], buf[2], buf[3]])),
        8 => u64::from_le_bytes(buf),
        _ => 0,
    })
}

const DISPLAY_CLASS: &str = r"SYSTEM\CurrentControlSet\Control\Class\{4d36e968-e325-11ce-bfc1-08002be10318}";

/// A device id's vendor and device (`VEN_1002&DEV_731F`), upper case.
fn vendor_device(id: &str) -> Option<String> {
    let id = id.to_ascii_uppercase();
    let at = id.find("VEN_")?;
    id.get(at..at + 17).filter(|s| s[8..].starts_with("&DEV_")).map(str::to_owned)
}

/// Whether the registry's entry for a card (its `MatchingDeviceId`) is of one of the devices in
/// the PC now; where either says nothing, it may be.
fn is_present(entry: &str, present: &[String]) -> bool {
    let Some(card) = vendor_device(entry) else { return true };
    let mut here = present.iter().filter_map(|id| vendor_device(id)).peekable();
    here.peek().is_none() || here.any(|id| id == card)
}

/// The display adapters the registry lists for cards in the PC now (it keeps the entries of cards
/// taken out): (name, provider, memory bytes).
fn adapters() -> Vec<(String, String, u64)> {
    adapter_entries().into_iter().map(|(_, name, provider, mem)| (name, provider, mem)).collect()
}

/// As [`adapters`], with each one's registry key first.
fn adapter_entries() -> Vec<(String, String, String, u64)> {
    let present = displays::present().unwrap_or_default();
    (0..32)
        .filter_map(|i| {
            let key = format!(r"{DISPLAY_CLASS}\{i:04}");
            let name = reg_text(&key, "DriverDesc")?;
            if !is_present(&reg_text(&key, "MatchingDeviceId").unwrap_or_default(), &present) {
                return None;
            }
            let provider = reg_text(&key, "ProviderName").unwrap_or_default();
            let mem = reg_u64(&key, "HardwareInformation.qwMemorySize").or_else(|| reg_u64(&key, "HardwareInformation.MemorySize")).unwrap_or(0);
            Some((key, name, provider, mem))
        })
        .collect()
}

/// The driver of a card in this PC.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Driver {
    pub card: String,
    /// As the card's maker writes it where that is known ("23.11.1", "566.36"), else as Windows does.
    pub version: String,
    pub maker: Maker,
    /// The day its maker gives it, where Windows has one.
    pub date: Option<drivers::Day>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Maker {
    Amd,
    Nvidia,
    Intel,
}

impl Maker {
    fn of(card: &str, provider: &str) -> Option<Maker> {
        let said = format!("{card} {provider}").to_ascii_uppercase();
        let has = |word: &str| said.contains(word);
        if has("NVIDIA") {
            Some(Maker::Nvidia)
        } else if has("RADEON") || has("AMD") || has("ADVANCED MICRO") {
            Some(Maker::Amd)
        } else {
            has("INTEL").then_some(Maker::Intel)
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Maker::Amd => "AMD",
            Maker::Nvidia => "NVIDIA",
            Maker::Intel => "Intel",
        }
    }

    /// The maker's own page of drivers.
    pub fn page(self) -> &'static str {
        match self {
            Maker::Amd => "https://www.amd.com/en/support/download/drivers.html",
            Maker::Nvidia => "https://www.nvidia.com/en-us/drivers/",
            Maker::Intel => "https://www.intel.com/content/www/us/en/download-center/home.html",
        }
    }
}

/// The oldest AMD driver a player's log shows the game running with (an RX 5700 XT, Windows'
/// 31.0.22023.1014). Older ones may do; which was the first with enhanced barriers AMD does not say.
const AMD_RUNS: [u32; 3] = [23, 11, 1];

impl Driver {
    /// The version to ask for, where one is known and the one found is not past it already.
    pub fn needed(&self) -> Option<String> {
        (self.maker == Maker::Amd && !amd_runs(&self.version)).then(|| AMD_RUNS.map(|p| p.to_string()).join("."))
    }
}

/// Whether this is the version RDNative gives itself (35.0.65535.65535), which stands in place of AMD's
/// and says nothing of the driver under it: higher than any of AMD's, it is newer than none.
pub fn is_rdnative(version: &str) -> bool {
    version.trim().ends_with(".65535.65535")
}

/// Whether AMD's driver `version` is [`AMD_RUNS`] or later: "24.3.1", the PRO edition's "23.Q4" (the
/// last month of its quarter), or Windows' own number, whose four parts do not grow with AMD's: only
/// its first part tells, 32 being that of the drivers since 2024.
pub fn amd_runs(version: &str) -> bool {
    if is_rdnative(version) {
        return false;
    }
    let parts: Vec<&str> = version.trim().split('.').collect();
    let number = |i: usize| parts.get(i).and_then(|p| p.parse::<u32>().ok());
    let Some(first) = number(0) else { return false };
    if parts.len() == 4 && first >= 26 && number(2).is_some_and(|n| n >= 1000) {
        return first >= 32;
    }
    let quarter = parts.get(1).and_then(|p| p.strip_prefix(['Q', 'q'])).and_then(|q| q.parse::<u32>().ok());
    match quarter {
        Some(q) => [first, q * 3] >= [AMD_RUNS[0], AMD_RUNS[1]],
        None => [first, number(1).unwrap_or(0), number(2).unwrap_or(0)] >= AMD_RUNS,
    }
}

/// The cards the layer passed over for want of enhanced barriers, by the lines it writes of each
/// (`larp.exe adapter`, `play.log`). A card passed over for anything else is not among them.
pub fn cards_refused(said: &str) -> Vec<String> {
    said.lines()
        .map(plain)
        .filter_map(|l| {
            let (card, rest) = l.split_once("skipping adapter without enhanced barriers adapter=")?.1.split_once(" vendor=")?;
            // (A device lost before it could be asked is told of by the same line.)
            rest.split_once("error=")?.1.contains("no D3D12 enhanced barriers").then(|| card.trim().to_owned())
        })
        .collect()
}

/// Whether the AMD chip with PCI device id `device` is a Radeon RX 400 or RX 500 (Polaris) or older (GCN 1 to 3), PRO,
/// mobile and processors' graphics with them: the cards README knows of no driver with enhanced barriers for. AMD's
/// drivers left the older ones behind before there were any; of the RX 400 and RX 500 every log so far shows a refusal,
/// but not with which driver. Not Vega, where some drivers have them.
/// The ids are those of `pciidlist` in Linux 6.12, drivers/gpu/drm/amd/amdgpu/amdgpu_drv.c, from each chip's lowest to
/// its highest; no other chip of that list lies between.
fn no_driver_helps(device: u32) -> bool {
    matches!(device,
        // Oland; Bonaire (0x6649: FirePro W5100); Hainan; Tahiti; Hawaii.
        0x6600..=0x6631 | 0x6640..=0x665f | 0x6660..=0x666f | 0x6780..=0x679f | 0x67a0..=0x67be
        // Pitcairn; Verde; Topaz; Tonga; Fiji.
        | 0x6800..=0x6819 | 0x6820..=0x683f | 0x6900..=0x6907 | 0x6920..=0x6939 | 0x7300 | 0x730f
        // In processors: Kaveri; Kabini; Mullins; Carrizo; Stoney.
        | 0x1304..=0x131d | 0x9830..=0x983f | 0x9850..=0x985f | 0x9870..=0x9877 | 0x98e4
        // Polaris 10 (0x6fdf: RX 580 2048SP), 11, 12.
        | 0x67c0..=0x67df | 0x6fdf | 0x67e0..=0x67ff | 0x6980..=0x699f)
}

/// The card to tell the player of as too old for the game whatever its driver, by the lines [`cards_refused`] reads and
/// the device id they have since 1.0.15. `None` where that is not sure for every card passed over: another one may
/// lack a driver only. (Not counted: Intel graphics on which Direct3D 12 itself cannot start.) Nor where Windows' list
/// of the display cards in the PC, `present` ([`displays::present`]), has one more or is not there: a card that is
/// switched off, or runs on Windows' basic driver, is passed over without a line.
pub fn too_old(said: &str, present: Option<&[String]>) -> Option<String> {
    let (mut old, mut intel) = (None, Vec::new());
    for line in said.lines().map(plain) {
        let Some((why, rest)) = line.split_once("skipping adapter ").and_then(|l| l.1.split_once(" adapter=")) else { continue };
        let (card, rest) = rest.split_once(" vendor=")?;
        let hex = |s: &str| u32::from_str_radix(s.split_whitespace().next()?.strip_prefix("0x")?, 16).ok();
        let (vendor, error) = (hex(rest)?, rest.split_once("error=")?.1);
        let device = error.rsplit_once(" device=").and_then(|d| hex(d.1));
        let lacks = why == "without enhanced barriers" && error.contains("no D3D12 enhanced barriers");
        if lacks && vendor == 0x1002 && device.is_some_and(no_driver_helps) {
            old.get_or_insert_with(|| card.trim().to_owned());
        } else if vendor == 0x8086 && error.contains("(0x887A0004)") && !lacks {
            intel.extend(device);
        } else {
            return None;
        }
    }
    let told = |id: &String| match pci_ids(id) {
        Some((0x1002, device)) => no_driver_helps(device),
        Some((0x8086, device)) => intel.contains(&device),
        Some(_) => false,
        // No card: Windows' own display device, or one that a program made.
        None => true,
    };
    old.filter(|_| !on_wine() && present.is_some_and(|ids| ids.iter().all(told)))
}

/// The vendor and device ids in Windows' name of a card (`PCI\VEN_1002&DEV_6649&...`).
fn pci_ids(id: &str) -> Option<(u32, u32)> {
    let id = id.to_ascii_uppercase();
    let hex = |key: &str| u32::from_str_radix(id.split_once(key)?.1.get(..4)?, 16).ok();
    Some((hex("VEN_")?, hex("DEV_")?))
}

/// What the player is told of a card that is [`too_old`].
pub fn too_old_words(card: &str, lang: Lang) -> String {
    use crate::pccheck::{card_lacks, texts};
    let lacks: Vec<_> = card_lacks(card).map(|t| t.get(lang)).collect();
    format!("{}\n\n{card}\n\n{}\n\n{}", texts::CARD_TOO_OLD.get(lang), lacks.join("\n\n"), text(lang, "m_card_old"))
}

/// `line` without the terminal's colours.
fn plain(line: &str) -> String {
    let mut parts = line.split('\u{1b}');
    let first = parts.next().unwrap_or_default().to_owned();
    parts.fold(first, |out, part| out + part.split_once('m').map_or("", |(_, rest)| rest))
}

/// The driver to tell the player of, where a newer one is the cure: that of a card the layer itself
/// named (`refused`, [`cards_refused`]), of a kind that can run the game. Not on Wine, whose driver is
/// not the maker's for Windows. Else `None`: the card, or something else, may be at fault.
pub fn old_driver(refused: &[String]) -> Option<Driver> {
    old_driver_of(drivers_here(), refused, on_wine())
}

/// The drivers of the cards in the PC now, each with its card's memory ([`one_of_each`]).
fn drivers_here() -> Vec<(u64, Driver)> {
    let here = adapter_entries().into_iter().filter_map(|(key, card, provider, mem)| {
        let maker = Maker::of(&card, &provider)?;
        let windows = reg_text(&key, "DriverVersion").unwrap_or_default();
        let version = version_words(maker, reg_text(&key, "RadeonSoftwareVersion").as_deref(), &windows);
        let date = reg_text(&key, "DriverDate").and_then(|d| drivers::day(&d));
        Some((mem, Driver { card, version, maker, date }))
    });
    one_of_each(here)
}

/// One entry for each card's name, the one with the newest driver: a card moved to another slot leaves its old entry
/// behind, which nothing in it tells from the one in use.
fn one_of_each(here: impl Iterator<Item = (u64, Driver)>) -> Vec<(u64, Driver)> {
    let mut out: Vec<(u64, Driver)> = Vec::new();
    for (mem, d) in here {
        match out.iter_mut().find(|(_, o)| o.card.trim().eq_ignore_ascii_case(d.card.trim())) {
            Some(same) => {
                same.0 = same.0.max(mem);
                if d.date > same.1.date {
                    same.1 = d;
                }
            }
            None => out.push((mem, d)),
        }
    }
    out
}

/// The driver of `gpu`, the card the game runs on, or that of the one `refused` names; what is to be said of it.
/// `LARP_LAUNCHER_DRIVER=card|version|month-day-year` stands in for an AMD card's, for testing.
fn found(gpu: &str, refused: &[String]) -> Option<Found> {
    if let Ok(said) = std::env::var("LARP_LAUNCHER_DRIVER")
        && let [card, version, date] = said.split('|').collect::<Vec<_>>()[..]
    {
        return Some(Found::of(Driver { card: card.into(), version: version.into(), maker: Maker::Amd, date: drivers::day(date) }, false));
    }
    found_of(drivers_here(), gpu, refused, on_wine())
}

fn found_of(here: Vec<(u64, Driver)>, gpu: &str, refused: &[String], wine: bool) -> Option<Found> {
    if wine {
        return None;
    }
    if !refused.is_empty() {
        return old_driver_of(here, refused, wine).map(|d| Found::of(d, true));
    }
    let of_it = here.into_iter().filter(|(_, d)| d.card.trim().eq_ignore_ascii_case(gpu.trim()));
    of_it.max_by_key(|(mem, _)| *mem).map(|(_, d)| Found::of(d, false))
}

fn old_driver_of(here: Vec<(u64, Driver)>, refused: &[String], wine: bool) -> Option<Driver> {
    let named = |card: &str| refused.iter().any(|r| r.trim().eq_ignore_ascii_case(card.trim()));
    here.into_iter().filter(|(_, d)| !wine && named(&d.card) && runs_with_a_new_driver(&d.card)).max_by_key(|(mem, _)| *mem).map(|(_, d)| d)
}

/// A driver's version as the player knows it: AMD's from its own registry value (`amd`), NVIDIA's
/// from the last five digits of Windows' number (32.0.15.6636 is 566.36).
fn version_words(maker: Maker, amd: Option<&str>, windows: &str) -> String {
    match maker {
        Maker::Amd => amd.map(str::trim).filter(|v| !v.is_empty()).unwrap_or(windows).to_owned(),
        Maker::Nvidia => {
            let digits: String = windows.chars().filter(char::is_ascii_digit).collect();
            match digits.len().checked_sub(5) {
                Some(at) if windows.split('.').count() == 4 => format!("{}.{}", &digits[at..at + 3], &digits[at + 3..]),
                _ => windows.to_owned(),
            }
        }
        Maker::Intel => windows.to_owned(),
    }
}

/// Whether a card that was refused lacks a newer driver only, by its name: a Radeon RX 5000 or
/// later (with its PRO W sisters) or a GeForce RTX. The others are not promised it: a GTX 10 does run
/// the game, with faults of its own, and no log shows one refused.
fn runs_with_a_new_driver(card: &str) -> bool {
    let card = card.to_ascii_uppercase();
    if card.contains("NVIDIA") || card.contains("GEFORCE") {
        return card.contains("RTX");
    }
    card.contains("RADEON") && (card.contains("PRO R9") || ["RX ", "PRO W"].iter().any(|s| number_after(&card, s).is_some_and(|n| n >= 5000)))
}

/// The number of four digits in a card's name right behind `after`.
pub fn number_after(card: &str, after: &str) -> Option<u32> {
    let at = card.find(after)? + after.len();
    let digits: String = card[at..].chars().take_while(char::is_ascii_digit).collect();
    (digits.len() == 4).then(|| digits.parse().ok())?
}

/// Whether AMD's frame generation runs as FSR 4's on this `card`, an RX 9000: `larp-gpu` makes
/// FSR's Auto from FSR 3's own, which AMD's DLL does not run there.
pub fn fsr4_frames(card: &str) -> bool {
    let card = card.to_ascii_uppercase();
    card.contains("RADEON") && (card.contains("PRO R9") || number_after(&card, "RX ").is_some_and(|n| n >= 9000))
}

/// Whether HelixSR's full FSR 4.1 is for this `card`: an RX 5000, 6000 or 7000, as its readme has it. (The lighter one is
/// for any.)
pub fn fsr4_full(card: &str) -> bool {
    let card = card.to_ascii_uppercase();
    card.contains("RADEON") && number_after(&card, "RX ").is_some_and(|n| (5000..8000).contains(&n))
}

/// What the player is told of a driver before anything fails: that a newer one is strongly recommended.
pub fn old_words(f: &Found, lang: Lang) -> String {
    let wanted = f.recommended().map_or_else(|| text(lang, "m_card_newest").to_owned(), |v| fmt(text(lang, "m_card_min"), &[&v]));
    fmt(text(lang, "m_driver_old"), &[&f.driver.card, &f.version(), &wanted])
}

/// What the player is told of a refused card: that its driver `d` is too old ([`old_driver`]).
pub fn driver_words(d: &Driver, lang: Lang) -> String {
    let version = if d.version.is_empty() { "?" } else { &d.version };
    let needed = d.needed().map_or_else(|| text(lang, "m_card_newest").to_owned(), |v| fmt(text(lang, "m_card_min"), &[&v]));
    fmt(text(lang, "m_card_driver"), &[&d.card, version, &needed, d.maker.name()])
}

/// An NVIDIA card in this PC now (`LARP_LAUNCHER_NVIDIA=1` says yes, for testing). A card that
/// was taken out does not count: its driver's registry entry stays behind, and DLSS offered on
/// that ground hid HelixSR on AMD cards and fetched NVIDIA's DLSS for them.
pub fn has_nvidia() -> bool {
    if std::env::var("LARP_LAUNCHER_NVIDIA").is_ok_and(|v| v.trim() == "1") {
        return true;
    }
    match displays::present() {
        Some(ids) => ids.iter().any(|id| displays::is_nvidia(id)),
        None => adapters().iter().any(|(n, p, _)| n.to_ascii_uppercase().contains("NVIDIA") || p.to_ascii_uppercase().contains("NVIDIA")),
    }
}

/// An NVIDIA card with DLSS in this PC now: an RTX. A GeForce GTX has none, and DLSS offered there
/// gave the game's own anti-aliasing in its place, with HelixSR, which runs on it, not offered.
pub fn has_rtx() -> bool {
    if std::env::var("LARP_LAUNCHER_NVIDIA").is_ok_and(|v| v.trim() == "1") {
        return true;
    }
    if !has_nvidia() {
        return false;
    }
    let mut names = adapters().into_iter().filter(|(n, p, _)| format!("{n} {p}").to_ascii_uppercase().contains("NVIDIA")).map(|a| a.0).peekable();
    // No name to go by: taken to have it, as the game finds out.
    names.peek().is_none() || names.any(|n| dlss_by_name(&n))
}

fn dlss_by_name(name: &str) -> bool {
    let name = name.to_ascii_uppercase();
    name.contains("RTX") || !["GEFORCE", "GTX", "QUADRO", "TITAN"].iter().any(|old| name.contains(old))
}

/// The RAM in bytes, and the commit limit (RAM and page files) in bytes.
pub fn memory() -> (u64, u64) {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    let mut m = MEMORYSTATUSEX { dwLength: size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
    // SAFETY: a sized structure.
    if unsafe { GlobalMemoryStatusEx(&mut m) } == 0 {
        return (0, 0);
    }
    (m.ullTotalPhys, m.ullTotalPageFile)
}

/// What of the RAM is taken, and since when Windows runs.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct InUse {
    pub ram_gb: f64,
    pub free_gb: f64,
    /// Since Windows last started, in hours. (A shutdown with Fast startup on does not start it anew.)
    pub up_h: f64,
}

impl InUse {
    pub fn used_gb(&self) -> f64 {
        (self.ram_gb - self.free_gb).max(0.)
    }
}

/// As it is now. None under Wine, whose figures are not Windows', and while the game runs: it is what most of it is for.
pub fn in_use() -> Option<InUse> {
    use windows_sys::Win32::System::SystemInformation::{GetTickCount64, GlobalMemoryStatusEx, MEMORYSTATUSEX};
    if on_wine() || crate::paths::game_running() {
        return None;
    }
    let mut m = MEMORYSTATUSEX { dwLength: size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
    // SAFETY: a sized structure, and no arguments.
    let (read, up_ms) = unsafe { (GlobalMemoryStatusEx(&mut m) != 0, GetTickCount64()) };
    let gb = |bytes: u64| bytes as f64 / f64::from(1u32 << 30);
    read.then(|| InUse { ram_gb: gb(m.ullTotalPhys), free_gb: gb(m.ullAvailPhys), up_h: up_ms as f64 / 3_600_000. })
}

/// The same for the head of `play.log`, as the game is about to start ([`crate::summary`] reads it there: after a
/// session the memory says nothing of what other programs held before).
pub fn before_the_start(now: InUse) -> String {
    format!("launcher       before the start: {:.1} of {:.1} GB RAM in use, Windows up {:.0} h", now.used_gb(), now.ram_gb, now.up_h.floor())
}

/// The primary screen's size in pixels.
fn screen() -> (u32, u32) {
    use windows_sys::Win32::Graphics::Gdi::{DEVMODEW, ENUM_CURRENT_SETTINGS, EnumDisplaySettingsW};
    let mut mode = DEVMODEW { dmSize: size_of::<DEVMODEW>() as u16, ..Default::default() };
    // SAFETY: the primary display's current mode, a sized structure.
    if unsafe { EnumDisplaySettingsW(std::ptr::null(), ENUM_CURRENT_SETTINGS, &mut mode) } == 0 {
        return (1920, 1080);
    }
    (mode.dmPelsWidth.max(1), mode.dmPelsHeight.max(1))
}

impl Hardware {
    /// The card the game runs on is one of Intel's.
    pub fn is_intel(&self) -> bool {
        self.gpu.to_ascii_uppercase().contains("INTEL")
    }

    /// Whether the game does not start on the card, with any driver. A card refused that may lack a
    /// newer driver only is not among them.
    pub fn cannot_run(&self) -> Option<Refusal> {
        if self.too_old.is_some() {
            return Some(Refusal::TooOld);
        }
        // Its name is asked only where the layer has not said that it takes the card.
        ((self.card_refused || !self.card_asked) && crate::ratings::hardly_runs(&self.gpu)).then_some(Refusal::ByName)
    }
}

/// Why the game does not start on a card.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// The layer refused it, and no driver helps ([`too_old`]).
    TooOld,
    /// No card of this name got the game started so far.
    ByName,
}

/// Whether `larp.exe adapter` ended with this error, `said`: the device a run makes is refused, as
/// the card or its driver has no D3D12 enhanced barriers (`larp-gpu`, `host::enhanced_barriers`).
/// It tries the very same device, so this is no guess from the card's name. Any other error, a
/// missing Agility SDK among them, is not taken for it.
fn card_refused(said: &str) -> bool {
    said.lines().any(|l| l.starts_with("Error: ") && l.contains("enhanced barriers"))
}

/// What `larp.exe adapter` says: the card the layer runs on (`name\tMiB\t0xVVVV`), or none and
/// whether it is refused (`refused`, see [`card_refused`], and the cards it named).
fn layer_adapter(layer: &Layer, refused: &mut (bool, Vec<String>, Option<String>)) -> Option<(String, f64)> {
    use std::os::windows::process::CommandExt;
    let out = crate::paths::helper_output(std::process::Command::new(&layer.exe).arg("adapter").creation_flags(0x0800_0000)).ok()?;
    let (text, said) = (String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    if !out.status.success() && card_refused(&said) {
        let said = format!("{text}\n{said}");
        *refused = (true, cards_refused(&said), too_old(&said, displays::present().as_deref()));
    }
    let line = text.lines().rev().find(|l| l.contains('\t'))?;
    let mut parts = line.split('\t');
    let name = parts.next()?.trim().to_owned();
    let mib = parts.next()?.trim().parse::<f64>().ok()?;
    Some((name, mib / 1024.0))
}

/// The card with the most memory, by the registry alone: its name and memory in GB. Nothing is
/// started for it, so it can be asked before there is a window. `None` when not known.
pub fn main_card() -> Option<(String, f64)> {
    let (name, _, mem) = adapters().into_iter().max_by_key(|a| a.2)?;
    (mem > 0).then(|| (name, mem as f64 / f64::from(1u32 << 30)))
}

pub fn hardware(layer: Option<&Layer>) -> Hardware {
    let mut refused = (false, Vec::new(), None);
    let said = layer.and_then(|l| layer_adapter(l, &mut refused)).filter(|a| a.1 > 0.0);
    let card_asked = said.is_some() || refused.0;
    let (gpu, vram_gb) = said
        .or_else(main_card)
        .unwrap_or_else(|| ("?".to_owned(), 0.0));
    let (w, h) = screen();
    let (ram, _) = memory();
    let driver = found(&gpu, &refused.1);
    Hardware { gpu, driver, vram_gb, screen_w: w, screen_h: h, ram_gb: ram as f64 / f64::from(1u32 << 30), cpu_name: cpu_name(), card_asked, card_refused: refused.0, refused: refused.1, too_old: refused.2 }
}

/// The processor's name, as Windows shows it.
pub fn cpu_name() -> Option<String> {
    let name = reg_text(r"HARDWARE\DESCRIPTION\System\CentralProcessor\0", "ProcessorNameString")?;
    let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
    (!name.is_empty()).then_some(name)
}

/// Windows' name, release and build: "Windows 11 Pro 24H2 (26100)".
/// Whether Windows is set to animate what is in windows ("Animation effects"): looked at once.
pub fn animations() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        use windows_sys::Win32::UI::WindowsAndMessaging::{SPI_GETCLIENTAREAANIMATION, SystemParametersInfoW};
        let mut on: i32 = 1;
        // SAFETY: the call writes one BOOL to `on`, which outlives it.
        let ok = unsafe { SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, (&raw mut on).cast(), 0) };
        ok == 0 || on != 0
    })
}

pub(crate) fn windows_name() -> Option<String> {
    const KEY: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion";
    let product = reg_text(KEY, "ProductName")?;
    let build = reg_text(KEY, "CurrentBuild").unwrap_or_default();
    Some(windows_text(&product, reg_text(KEY, "DisplayVersion").as_deref().unwrap_or(""), &build))
}

/// What the launcher tells of ReBAR: whether the last session had card memory the CPU writes directly
/// (GPU upload heaps), and if not, what stands in the way.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Rebar {
    On,
    /// No session yet, or something was changed since that decides it, and Windows does not say either.
    Unchecked,
    /// Windows before 24H2 gives it only with Developer Mode, which is off.
    DeveloperMode,
    /// Asked for as it should be, and the driver has none.
    Bios,
    /// The same on an RX 5000, whose driver may want a value in the registry as well. (The player's to write.)
    Rx5000,
    /// None, on a card that may never have it ([`may_lack_rebar`]).
    OldCard,
    /// Not asked for, as this file of another program was loaded beside the layer.
    OtherDll(String),
    /// Switched off by the player's variables.
    Off,
}

impl Rebar {
    /// The text that says what to do, by its key, and what fills it; none where there is nothing to.
    pub fn says(&self) -> Option<(&'static str, Option<&str>)> {
        match self {
            Rebar::On | Rebar::Unchecked | Rebar::Off => None,
            Rebar::DeveloperMode => Some(("dev_mode", None)),
            Rebar::Bios => Some(("rebar_bios", None)),
            Rebar::Rx5000 => Some(("rebar_rx5000", None)),
            Rebar::OldCard => Some(("rebar_old_card", None)),
            Rebar::OtherDll(dll) => Some(("rebar_other_dll", Some(dll))),
        }
    }

    /// [`Self::says`] in words.
    pub fn advice(&self, lang: Lang) -> Option<String> {
        self.says().map(|(key, dll)| fmt(text(lang, key), &[dll.unwrap_or_default()]))
    }
}

/// Windows' own page for its Developer Mode.
pub const DEVELOPER_MODE: &str = "ms-settings:developers";

/// [`Rebar`] from the start of the last session's `log`, Windows' `build`, whether its Developer Mode
/// is on now, the Environment variables field (`extra`) and the card's name.
///
/// The `host can:` line is the answer; the line of the request only says why it is no. A Direct3D of
/// another driver's set (`LARP_OWN_DLLS=trust`) refuses the request and has the heaps all the same,
/// so there a refusal says nothing of Developer Mode.
fn rebar_of(log: Option<&str>, build: Option<u32>, developer_mode: bool, extra: &str, card: &str) -> Rebar {
    let Some(log) = log else { return Rebar::Unchecked };
    // The last ones: a game that starts itself again goes on in the same log.
    let Some((before, has)) = log.rsplit_once("host can: GPU upload heaps: ") else { return Rebar::Unchecked };
    let has = has.starts_with("true");
    let asked = before.lines().rfind(|l| l.contains("LARP_UPLOAD_HEAPS_OPT_IN") && l.contains("GPU upload heaps")).unwrap_or("");
    let own_set = before.contains("LARP_OWN_DLLS=trust (for tests)");
    let needs_mode = build.is_some_and(|b| b < 26100) && !own_set;
    if switched_off(extra, needs_mode) {
        return Rebar::Off;
    }
    if has {
        // Given on request, and Developer Mode was turned off since: the next start is refused.
        let lost = needs_mode && !developer_mode && asked.contains("was granted");
        return if lost { Rebar::DeveloperMode } else { Rebar::On };
    }
    if may_lack_rebar(card) {
        return Rebar::OldCard;
    }
    if let Some((_, rest)) = asked.split_once("not asked for, as a ") {
        return rest.split_once(" beside LumeGX").map_or(Rebar::Unchecked, |(dll, _)| Rebar::OtherDll(dll.to_owned()));
    }
    if asked.contains("was refused") && !own_set {
        // (On by now, or a newer Windows: the next start tells.)
        return if needs_mode && !developer_mode { Rebar::DeveloperMode } else { Rebar::Unchecked };
    }
    if asked.contains("LARP_UPLOAD_HEAPS_OPT_IN=0") {
        return Rebar::Unchecked;
    }
    // (That value is AMD's own driver's.)
    if rx_5000(card) && !own_set { Rebar::Rx5000 } else { Rebar::Bios }
}

fn rx_5000(card: &str) -> bool {
    let card = card.to_ascii_uppercase();
    card.contains("RADEON") && ["RX ", "PRO W"].iter().any(|s| number_after(&card, s).is_some_and(|n| (5000..6000).contains(&n)))
}

/// Whether a card may have no ReBAR at all, by its name: NVIDIA's before the RTX 30, AMD's before
/// the RX 5000.
fn may_lack_rebar(card: &str) -> bool {
    let card = card.to_ascii_uppercase();
    if card.contains("NVIDIA") || card.contains("GEFORCE") {
        return !card.contains("RTX") || ["QUADRO", "TITAN"].iter().any(|old| card.contains(old)) || number_after(&card, "GEFORCE RTX ").is_some_and(|n| n < 3000);
    }
    let three = |s: &str| card.find(s).is_some_and(|at| card[at + s.len()..].chars().take_while(char::is_ascii_digit).count() == 3);
    card.contains("RADEON") && (["VEGA", "RADEON VII", "PRO VII"].iter().any(|v| card.contains(v)) || ["RX ", "R9 ", "R7 "].iter().any(|s| three(s)))
}

/// Whether the processor reaches all of a card's memory, by the largest range of addresses Windows gave the card
/// (`range`) and its memory, both in bytes. None where the card has too little of its own to tell.
fn whole_range(range: u64, memory: u64) -> Option<bool> {
    (memory >= 2 << 30).then_some(range > memory / 2)
}

/// What the last session's log leaves open, by what Windows says now (`whole`: [`whole_range`]). A session's own answer
/// stays, but for "turn it on": that may have been done since.
fn rebar_now(by_log: Rebar, whole: Option<bool>, build: Option<u32>, developer_mode: bool, extra: &str, card: &str) -> Rebar {
    let needs_mode = build.is_some_and(|b| b < 26100);
    match (by_log, whole) {
        (Rebar::Unchecked, Some(_)) if switched_off(extra, needs_mode) => Rebar::Off,
        (Rebar::Unchecked | Rebar::Bios | Rebar::Rx5000, Some(true)) => if needs_mode && !developer_mode { Rebar::DeveloperMode } else { Rebar::On },
        (Rebar::Unchecked, Some(false)) if may_lack_rebar(card) => Rebar::OldCard,
        (Rebar::Unchecked, Some(false)) => if rx_5000(card) { Rebar::Rx5000 } else { Rebar::Bios },
        (by_log, _) => by_log,
    }
}

/// Whether the player's variables keep it from being used.
fn switched_off(extra: &str, needs_mode: bool) -> bool {
    let off = |name: &str| {
        let value = crate::play::extra_variables(extra).filter(|(n, _)| n == name).last();
        value.is_some_and(|(_, v)| ["0", "off", "false"].iter().any(|w| v.eq_ignore_ascii_case(w)))
    };
    off("LARP_UPLOAD_HEAPS_OPT_IN") && needs_mode || off("LARP_GPU_UPLOAD_HEAPS")
}

/// [`rebar_of`] this PC, and [`rebar_now`]; none under Wine. Only reads: Windows' settings are the player's.
pub fn rebar(log: Option<&str>, extra: &str, card: &str) -> Option<Rebar> {
    let build = reg_text(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion", "CurrentBuild").and_then(|b| b.trim().parse().ok());
    if on_wine() {
        return None;
    }
    let memory = adapters().into_iter().find(|(name, ..)| name.eq_ignore_ascii_case(card.trim())).map(|(.., bytes)| bytes);
    let whole = memory.zip(crate::pcfacts::card_range(card)).and_then(|(memory, range)| whole_range(range, memory));
    let mode = developer_mode();
    Some(rebar_now(rebar_of(log, build, mode, extra, card), whole, build, mode, extra, card))
}

/// Under Wine, which has no Developer Mode and where the layer does not ask for that memory.
pub fn on_wine() -> bool {
    larp_core::wine::on_wine()
}

/// Windows' Developer Mode, as its settings keep it; off where nothing is kept.
fn developer_mode() -> bool {
    use windows_sys::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD, RRF_SUBKEY_WOW6464KEY, RegGetValueW};
    let (k, n) = (wide(r"SOFTWARE\Microsoft\Windows\CurrentVersion\AppModelUnlock"), wide("AllowDevelopmentWithoutDevLicense"));
    let (mut on, mut size) = (0u32, 4u32);
    // SAFETY: terminated names; a value of four bytes.
    let ok = unsafe {
        RegGetValueW(HKEY_LOCAL_MACHINE, k.as_ptr(), n.as_ptr(), RRF_RT_REG_DWORD | RRF_SUBKEY_WOW6464KEY, std::ptr::null_mut(), (&raw mut on).cast(), &mut size)
    } == 0;
    ok && on != 0
}

/// Windows 11 still names itself "Windows 10" in `ProductName`; its builds start at 22000.
fn windows_text(product: &str, release: &str, build: &str) -> String {
    let mut name = product.trim().to_owned();
    if build.trim().parse::<u32>().is_ok_and(|b| b >= 22000) {
        name = name.replacen("Windows 10", "Windows 11", 1);
    }
    for part in [release.trim(), &format!("({})", build.trim())] {
        if !part.is_empty() && part != "()" {
            name.push(' ');
            name.push_str(part);
        }
    }
    name
}

/// An upload's "graphics card" and "CPU, RAM and Windows" lines for `hw`:
/// ("AMD Radeon RX 5700 XT, 8 GB", "AMD Ryzen 7 5800X, 32 GB, Windows 10 Pro 21H2 (19044)").
/// The driver's version is left for the player: AMD's own number is not the one they know. Under
/// Wine or Proton the second says so at its end: the Windows named there is not a real one.
pub fn report_lines(hw: &Hardware) -> (String, String) {
    let card = if hw.vram_gb > 0.0 { format!("{}, {:.0} GB", hw.gpu, hw.vram_gb.round()) } else { hw.gpu.clone() };
    let ram = (hw.ram_gb > 0.0).then(|| format!("{:.0} GB", hw.ram_gb.round()));
    let wine = larp_core::wine::mark().map(|w| format!("under {w}"));
    let system = [cpu_name(), ram, windows_name(), wine].into_iter().flatten().collect::<Vec<_>>().join(", ");
    (card.replace('?', "").trim().to_owned(), system)
}

/// Whether the card has ray queries (DXR 1.1), by its name: NVIDIA RTX, AMD RX 6000 and later
/// (and the Radeon AI PRO R and PRO W 6000 and later), Intel Arc B. An unknown card says no, so
/// ray-traced options are left out rather than forced.
pub fn ray_queries(gpu: &str) -> bool {
    let g = gpu.to_ascii_uppercase();
    if g.contains("NVIDIA") {
        return g.contains("RTX");
    }
    if g.contains("ARC") {
        // Arc A lacks a D3D12 feature the layer needs; B has it.
        return g.split_whitespace().any(|w| w.len() >= 3 && w.starts_with('B') && w[1..].bytes().all(|b| b.is_ascii_digit()));
    }
    if g.contains("RADEON") || g.contains("AMD") {
        if let Some(at) = g.find("RX ") {
            let digits: String = g[at + 3..].chars().take_while(char::is_ascii_digit).collect();
            return digits.len() == 4 && matches!(digits.as_bytes()[0], b'6' | b'7' | b'9');
        }
        if g.contains("PRO R9") {
            return true;
        }
        if let Some(at) = g.find("PRO W") {
            return g[at + 5..].chars().next().is_some_and(|c| matches!(c, '6' | '7'));
        }
    }
    false
}

/// A number as .NET's `N0` gives it in `lang`: rounded, thousands by `,` (English) or `.`.
pub fn n0(value: f64, lang: Lang) -> String {
    let sep = if lang == Lang::Pt { '.' } else { ',' };
    crate::paths::thousands(value.max(0.0).round() as u64, sep)
}

fn free_and_total(drive: &str) -> Option<(f64, f64)> {
    room(&format!("{drive}\\"))
}

/// The free and the whole space in GB where the folder `dir` is.
pub fn room(dir: &str) -> Option<(f64, f64)> {
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    let root = wide(dir);
    let (mut free, mut total) = (0u64, 0u64);
    // SAFETY: a terminated path; two outputs.
    let ok = unsafe { GetDiskFreeSpaceExW(root.as_ptr(), &mut free, &mut total, std::ptr::null_mut()) } != 0;
    ok.then(|| (free as f64 / f64::from(1u32 << 30), total as f64 / f64::from(1u32 << 30)))
}

/// The top of the drive a folder is on, there or not yet: `D:\`, or the folder a drive is mounted at.
pub fn top_of(dir: &str) -> Option<String> {
    use windows_sys::Win32::Storage::FileSystem::GetVolumePathNameW;
    let (path, mut top) = (wide(dir), [0u16; 1024]);
    // SAFETY: a terminated path; a buffer of the length given.
    let ok = !dir.is_empty() && unsafe { GetVolumePathNameW(path.as_ptr(), top.as_mut_ptr(), top.len() as u32) } != 0;
    ok.then(|| String::from_utf16_lossy(&top[..top.iter().position(|&c| c == 0).unwrap_or(top.len())]))
}

/// What kind of drive a folder is on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Drive {
    Nvme,
    Ssd,
    Hdd,
}

/// The drive the folder `dir` is on, a mounted one too. `None` where Windows does not say: a network's, some behind a
/// USB adapter, a volume over several disks. No rights are asked for: the drive is opened for questions only.
pub fn drive_of(dir: &str) -> Option<Drive> {
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::GetVolumeNameForVolumeMountPointW;
    let (top, mut name) = (wide(&top_of(dir)?), [0u16; 64]);
    // SAFETY: a terminated path; a buffer of the length given.
    if unsafe { GetVolumeNameForVolumeMountPointW(top.as_ptr(), name.as_mut_ptr(), name.len() as u32) } == 0 {
        return None;
    }
    let name = String::from_utf16_lossy(&name[..name.iter().position(|&c| c == 0)?]);
    // (With its last `\` it would be the top folder, not the volume.)
    let volume = std::fs::OpenOptions::new().access_mode(0).share_mode(7).open(name.trim_end_matches('\\')).ok()?;
    let ask = |property: u32| {
        const IOCTL_STORAGE_QUERY_PROPERTY: u32 = 0x002D_1400;
        // STORAGE_PROPERTY_QUERY: the property, a standard query, no more.
        let query = [property, 0, 0];
        let mut out = [0u32; 256];
        let mut got = 0u32;
        // SAFETY: an open handle; the buffers and their sizes in bytes.
        let ok = unsafe {
            windows_sys::Win32::System::IO::DeviceIoControl(
                volume.as_raw_handle(),
                IOCTL_STORAGE_QUERY_PROPERTY,
                query.as_ptr().cast(),
                size_of_val(&query) as u32,
                out.as_mut_ptr().cast(),
                size_of_val(&out) as u32,
                &mut got,
                std::ptr::null_mut(),
            )
        } != 0;
        ok.then_some((out, got))
    };
    // STORAGE_DEVICE_DESCRIPTOR's bus, its eighth number; DEVICE_SEEK_PENALTY_DESCRIPTOR's one byte, behind two numbers.
    let bus = ask(0).filter(|(_, got)| *got >= 32).map(|(out, _)| out[7]);
    let seeks = ask(7).filter(|(_, got)| *got >= 9).map(|(out, _)| out[2] & 0xff != 0);
    drive_kind(bus, seeks)
}

/// By the bus it is on, and whether it takes time to move to another place.
fn drive_kind(bus: Option<u32>, seeks: Option<bool>) -> Option<Drive> {
    const NVME: u32 = 17;
    if bus == Some(NVME) {
        return Some(Drive::Nvme);
    }
    seeks.map(|seeks| if seeks { Drive::Hdd } else { Drive::Ssd })
}

/// Whether memory integrity (HVCI) runs now: what `Win32_DeviceGuard`'s `SecurityServicesRunning` tells with its 2, asked
/// of Windows itself (`SystemCodeIntegrityInformation`), without WMI. Only read, never switched.
pub fn memory_integrity() -> Option<bool> {
    #[link(name = "ntdll")]
    unsafe extern "system" {
        fn NtQuerySystemInformation(class: i32, out: *mut core::ffi::c_void, len: u32, needed: *mut u32) -> i32;
    }
    const CODE_INTEGRITY: i32 = 103;
    const HVCI_KMCI_ENABLED: u32 = 0x400;
    if on_wine() {
        return None;
    }
    // Its own length, then the options.
    let mut said = [8u32, 0];
    // SAFETY: a buffer of the eight bytes it says it has.
    let status = unsafe { NtQuerySystemInformation(CODE_INTEGRITY, said.as_mut_ptr().cast(), 8, std::ptr::null_mut()) };
    (status >= 0).then_some(said[1] & HVCI_KMCI_ENABLED != 0)
}

/// The bytes that can still be written to the drive `folder` is on.
pub fn free_bytes(folder: &std::path::Path) -> Option<u64> {
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    let mut free = 0u64;
    // SAFETY: a terminated path; one output, the others not asked for.
    let ok = unsafe { GetDiskFreeSpaceExW(crate::paths::wide_path(folder).as_ptr(), &mut free, std::ptr::null_mut(), std::ptr::null_mut()) } != 0;
    ok.then_some(free)
}

/// With less than this to give in all (RAM and page files) Windows can run short in a run.
const NEED_GB: f64 = 40.0;

/// What to do for more memory after a run that Windows refused some, for a crash message: a larger page file.
pub fn page_file_step(lang: Lang) -> String {
    let ram_gb = memory().0 as f64 / f64::from(1u32 << 30);
    // (On a PC with much RAM other programs held it: some page file all the same.)
    fmt(text(lang, "m_memory_fixed"), &[&n0((NEED_GB - ram_gb).ceil().max(16.0) * 1024.0, lang)])
}

/// What RAM and page files come to on this PC.
#[derive(Clone, Debug, PartialEq)]
pub struct PageFile {
    pub ram_gb: f64,
    /// What Windows can give in all: RAM and the page files at their largest.
    pub reach_gb: f64,
    /// The page files at their largest.
    pub file_gb: f64,
    /// The drives where Windows sets the size itself; none where the player set it, or there is no page file.
    pub managed: Vec<String>,
    /// The drives' free space is what holds a managed one back.
    pub by_disk: bool,
}

impl PageFile {
    /// Enough for a run: the start does not ask ([`memory_warning`]).
    pub fn is_enough(&self) -> bool {
        self.reach_gb >= NEED_GB
    }

    /// What is missing to that with the page file as it is, and the maximum to set for one, both in GB.
    pub fn lacks_gb(&self) -> f64 {
        (NEED_GB - self.reach_gb).ceil()
    }
    pub fn wanted_gb(&self) -> f64 {
        (NEED_GB - self.ram_gb).ceil()
    }
}

/// The page files as Windows' setting (`PagingFiles`) lists them: the maximum of those of a fixed size in GB, and the
/// drives of those it manages. `system` is Windows' own drive.
fn paging_files(files: &str, system: &str) -> (f64, Vec<String>) {
    let mut fixed_gb = 0.0;
    let mut managed: Vec<String> = Vec::new();
    for entry in files.split('\0') {
        let p: Vec<&str> = entry.split_whitespace().collect();
        let Some(first) = p.first() else { continue };
        let (min, max) = (p.get(1).and_then(|v| v.parse::<i64>().ok()), p.get(2).and_then(|v| v.parse::<i64>().ok()));
        let is_managed = first.starts_with('?') || p.len() < 3 || (min == Some(0) && max == Some(0));
        if is_managed {
            let drive = if first.starts_with('?') { system.to_owned() } else { first.chars().take(2).collect() }.to_ascii_uppercase();
            if !managed.contains(&drive) {
                managed.push(drive);
            }
        } else {
            fixed_gb += max.unwrap_or(0) as f64 / 1024.0;
        }
    }
    (fixed_gb, managed)
}

/// RAM and page files together. A file of a fixed size counts at its maximum; one Windows manages grows only as far
/// as the drive's free space and Windows' own cap for it (three times the RAM, at least 4 GB, at
/// most an eighth of the drive). Mixed or unreadable: `None`, not judged.
pub fn page_file() -> Option<PageFile> {
    let (ram, limit) = memory();
    if ram == 0 {
        return None;
    }
    let ram_gb = ram as f64 / f64::from(1u32 << 30);
    let files = reg_text(r"SYSTEM\CurrentControlSet\Control\Session Manager\Memory Management", "PagingFiles")?;
    let (fixed_gb, managed) = paging_files(&files, &std::env::var("SystemDrive").unwrap_or_else(|_| "C:".to_owned()));
    if managed.is_empty() {
        return Some(PageFile { ram_gb, reach_gb: ram_gb + fixed_gb, file_gb: fixed_gb, managed, by_disk: false });
    }
    if fixed_gb > 0.0 {
        return None;
    }
    let now_gb = (limit.saturating_sub(ram)) as f64 / f64::from(1u32 << 30);
    let (mut free, mut cap) = (0.0, 0.0);
    for d in &managed {
        let (f, total) = free_and_total(d)?;
        free += f;
        cap += (3.0 * ram_gb).max(4.0).min(total / 8.0);
    }
    let file_gb = (now_gb + free).min(cap);
    let by_disk = now_gb + free < cap && ram_gb + cap >= NEED_GB;
    Some(PageFile { ram_gb, reach_gb: ram_gb + file_gb, file_gb, managed, by_disk })
}

/// The warning when Windows can commit less than a run needs ([`NEED_GB`], [`page_file`]), or `None`.
pub fn memory_warning(lang: Lang) -> Option<String> {
    let file = page_file().filter(|f| !f.is_enough())?;
    let t = |k| text(lang, k);
    let fix = if file.by_disk {
        fmt(t("m_memory_disk"), &[&n0(file.lacks_gb(), lang), &file.managed.join(", ")])
    } else {
        fmt(t("m_memory_fixed"), &[&n0(file.wanted_gb() * 1024.0, lang)])
    };
    let now = fmt(t("m_memory_now"), &[&n0(file.file_gb, lang)]);
    Some(fmt(t("m_memory"), &[&n0(file.reach_gb, lang), &n0(file.ram_gb, lang), &now, &fix]))
}

/// With less than this left to give before the start the player is asked. The game has taken
/// about 6 GB of it when it first looks, and in players' logs two of three runs with under 12 GB
/// left then ran short.
const LEFT_GB: f64 = 18.0;

/// Whether the player was asked by [`left_warning`] and starts all the same.
static TOLD_OF_LEFT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The warning when Windows has too little memory left to give now, whatever its limit (other
/// programs hold the rest), or `None`.
pub fn left_warning(lang: Lang) -> Option<String> {
    let text = memory_left().and_then(|left| left_text(left, lang));
    TOLD_OF_LEFT.store(text.is_some(), std::sync::atomic::Ordering::Relaxed);
    text
}

/// What Windows has left to give, in bytes. (Wine's figures are not Windows'.)
fn memory_left() -> Option<u64> {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    let mut m = MEMORYSTATUSEX { dwLength: size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
    // SAFETY: a sized structure.
    (!on_wine() && unsafe { GlobalMemoryStatusEx(&mut m) } != 0).then_some(m.ullAvailPageFile)
}

/// Whether PLAY would ask by [`left_warning`] now. Only looks: that one notes that the player was told.
pub fn little_memory_left() -> bool {
    memory_left().is_some_and(|left| left_text(left, Lang::En).is_some())
}

fn left_text(left: u64, lang: Lang) -> Option<String> {
    let gb = left as f64 / f64::from(1u32 << 30);
    (gb < LEFT_GB).then(|| fmt(text(lang, "m_memory_left"), &[&n0(gb.floor(), lang)]))
}

/// Whether the start that follows was warned of by [`left_warning`]: asked once.
pub fn told_of_left() -> bool {
    TOLD_OF_LEFT.swap(false, std::sync::atomic::Ordering::Relaxed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn little_memory_left_is_asked_about_under_18_gb() {
        const GB: u64 = 1 << 30;
        assert_eq!(left_text(18 * GB, Lang::En), None);
        assert_eq!(left_text(60 * GB, Lang::En), None);
        for lang in Lang::ALL {
            let said = left_text(18 * GB - 1, lang).expect("asked about");
            assert!(said.contains("17") && !said.contains('{') && said != "m_memory_left", "{said}");
        }
        assert!(left_text(9 * GB + GB / 2, Lang::En).unwrap().contains("Only 9 GB"));
    }

    /// A log's start with this said of the request, and this of the card.
    fn rebar_log(asked: &str, has: bool) -> String {
        format!("run: started\n2026-01-01T00:00:00.0Z  INFO larp_gpu::uploadheaps: {asked} build=1\n2026-01-01T00:00:01.0Z  INFO larp_gpu::caps: host can: GPU upload heaps: {has}\n2026-01-01T00:00:01.0Z  INFO larp_gpu::caps: host can: dynamic depth bias: true\n")
    }

    const GRANTED: &str = "GPU upload heaps (LARP_UPLOAD_HEAPS_OPT_IN): the request for Windows before 24H2 was granted; the `host can:` line says whether the driver has them";
    const REFUSED: &str = "GPU upload heaps (LARP_UPLOAD_HEAPS_OPT_IN): the request was refused (Developer Mode off, or a runtime without the feature); the host goes on without them";
    const NATIVE: &str = "GPU upload heaps (LARP_UPLOAD_HEAPS_OPT_IN): this Windows offers them itself (24H2 or later), nothing asked";
    const OTHERS: &str = "GPU upload heaps (LARP_UPLOAD_HEAPS_OPT_IN): not asked for, as a winmm.dll beside LumeGX is loaded (another program's, such as OptiScaler): a device it has made already would be removed by the request";
    const CARD: &str = "AMD Radeon RX 6600";

    #[test]
    fn page_files_are_read_as_windows_lists_them() {
        assert_eq!(paging_files("?:\\pagefile.sys", "c:"), (0.0, vec!["C:".to_owned()]));
        assert_eq!(paging_files("C:\\pagefile.sys 0 0\0d:\\pagefile.sys 0 0\0", "C:"), (0.0, vec!["C:".to_owned(), "D:".to_owned()]));
        assert_eq!(paging_files("C:\\pagefile.sys 1024 2048", "C:"), (2.0, vec![]));
        assert_eq!(paging_files("", "C:"), (0.0, vec![]));
    }

    #[test]
    fn a_drives_kind_is_known_by_its_bus_or_its_seeks() {
        assert_eq!(drive_kind(Some(17), None), Some(Drive::Nvme));
        assert_eq!(drive_kind(Some(11), Some(false)), Some(Drive::Ssd));
        assert_eq!(drive_kind(Some(11), Some(true)), Some(Drive::Hdd));
        assert_eq!(drive_kind(Some(7), None), None);
        assert_eq!(drive_of(r"\\no-such-server\share"), None);
        assert_eq!(drive_of(""), None);
    }

    /// Without a session Windows' own word counts: the range of addresses it gave the card.
    #[test]
    fn rebar_is_told_before_the_first_session() {
        const GB: u64 = 1 << 30;
        assert_eq!((whole_range(8 * GB, 8 * GB - (16 << 20)), whole_range(GB / 4, 8 * GB), whole_range(GB / 4, GB / 2)), (Some(true), Some(false), None));
        let of = |by_log: Rebar, whole, build, mode, extra: &str, card: &str| rebar_now(by_log, whole, Some(build), mode, extra, card);
        let none = Rebar::Unchecked;
        assert_eq!(of(none.clone(), Some(true), 19044, true, "", CARD), Rebar::On);
        assert_eq!(of(none.clone(), Some(true), 19044, false, "", CARD), Rebar::DeveloperMode);
        assert_eq!(of(none.clone(), Some(true), 26100, false, "", CARD), Rebar::On);
        assert_eq!(of(none.clone(), Some(true), 26100, false, "LARP_GPU_UPLOAD_HEAPS=0", CARD), Rebar::Off);
        assert_eq!(of(none.clone(), Some(false), 26100, false, "", "AMD Radeon RX 6700 XT"), Rebar::Bios);
        assert_eq!(of(none.clone(), Some(false), 26100, false, "", "AMD Radeon RX 5700 XT"), Rebar::Rx5000);
        assert_eq!(of(none.clone(), Some(false), 26100, false, "", "AMD Radeon RX 580"), Rebar::OldCard);
        assert_eq!(of(none.clone(), None, 26100, false, "", CARD), none, "not told");
        // A session's answer stays, but where what it asked for was done since.
        assert_eq!(of(Rebar::Bios, Some(true), 26100, false, "", CARD), Rebar::On);
        for kept in [Rebar::On, Rebar::Off, Rebar::OldCard, Rebar::DeveloperMode, Rebar::OtherDll("dxgi.dll".into())] {
            assert_eq!([Some(true), Some(false), None].map(|whole| of(kept.clone(), whole, 26100, true, "", CARD)), [kept.clone(), kept.clone(), kept]);
        }
        assert_eq!([Some(false), None].map(|whole| of(Rebar::Bios, whole, 26100, true, "", CARD)), [Rebar::Bios, Rebar::Bios]);
    }

    #[test]
    fn rebar_is_told_as_the_last_session_found_it() {
        let of = |asked, has, build, mode| rebar_of(Some(&rebar_log(asked, has)), Some(build), mode, "", CARD);
        assert_eq!(rebar_of(None, Some(19045), false, "", CARD), Rebar::Unchecked, "no session yet");
        assert_eq!(rebar_of(Some("run: started\n"), Some(26100), false, "", CARD), Rebar::Unchecked, "it ended before");
        for build in [26100, 26200] {
            assert_eq!(of(NATIVE, true, build, false), Rebar::On);
            assert_eq!(of(NATIVE, false, build, false), Rebar::Bios);
        }
        for build in [19045, 22631, 26099] {
            assert_eq!(of(GRANTED, true, build, true), Rebar::On);
            assert_eq!(of(GRANTED, false, build, true), Rebar::Bios, "the driver has none");
            assert_eq!(of(REFUSED, false, build, false), Rebar::DeveloperMode);
            assert_eq!(of(REFUSED, false, build, true), Rebar::Unchecked, "turned on since");
            assert_eq!(of(GRANTED, true, build, false), Rebar::DeveloperMode, "turned off since");
        }
        assert_eq!(of(REFUSED, false, 26100, false), Rebar::Unchecked, "a newer Windows since");
        assert_eq!(of(OTHERS, false, 19045, false), Rebar::OtherDll("winmm.dll".into()));
        // A game that started itself again: its last word counts.
        let twice = rebar_log(REFUSED, false) + &rebar_log(GRANTED, true);
        assert_eq!(rebar_of(Some(&twice), Some(19045), true, "", CARD), Rebar::On);
    }

    /// Another driver's Direct3D refuses the request and has the heaps: no word of Developer Mode.
    #[test]
    fn rebar_with_another_drivers_direct3d_is_not_a_matter_of_developer_mode() {
        let own = "LARP_OWN_DLLS=trust (for tests): dxgi.dll in LumeGX's own folder counts as Windows' own for the window's picture";
        for (has, told) in [(true, Rebar::On), (false, Rebar::Bios)] {
            let log = format!("{own}\n{}", rebar_log(REFUSED, has));
            assert_eq!(rebar_of(Some(&log), Some(19045), false, "", CARD), told);
        }
        assert_eq!(rebar_of(Some(&rebar_log(REFUSED, true)), Some(19045), false, "", CARD), Rebar::On, "the card's answer counts, not the request's");
    }

    #[test]
    fn an_rx_5000s_driver_may_want_more_than_the_bios() {
        for (card, told) in [("AMD Radeon RX 5700 XT", Rebar::Rx5000), ("Radeon RX 5500", Rebar::Rx5000), ("AMD Radeon(TM) RX 5600M Series", Rebar::Rx5000), ("AMD Radeon RX 6600", Rebar::Bios), ("AMD Radeon RX 9070", Rebar::Bios)] {
            assert_eq!(rebar_of(Some(&rebar_log(NATIVE, false)), Some(26100), false, "", card), told, "{card}");
            assert_eq!(rebar_of(Some(&rebar_log(GRANTED, false)), Some(19045), true, "", card), told, "{card}");
            assert_eq!(rebar_of(Some(&rebar_log(REFUSED, false)), Some(19045), false, "", card), Rebar::DeveloperMode, "{card}: that first");
        }
        // With another driver than AMD's the value does nothing.
        let log = format!("LARP_OWN_DLLS=trust (for tests): dxgi.dll counts\n{}", rebar_log(REFUSED, false));
        assert_eq!(rebar_of(Some(&log), Some(19045), false, "", "AMD Radeon RX 5700 XT (RADV NAVI10)"), Rebar::Bios);
    }

    #[test]
    fn rebar_switched_off_by_the_player_is_no_advice() {
        let log = rebar_log(REFUSED, false);
        for extra in ["LARP_UPLOAD_HEAPS_OPT_IN=0", "LARP_X=1; larp_gpu_upload_heaps = OFF", "LARP_GPU_UPLOAD_HEAPS=1;LARP_GPU_UPLOAD_HEAPS=false"] {
            assert_eq!(rebar_of(Some(&log), Some(22631), false, extra, CARD), Rebar::Off, "{extra}");
        }
        assert_eq!(rebar_of(Some(&rebar_log(NATIVE, true)), Some(26100), false, "LARP_GPU_UPLOAD_HEAPS=0", CARD), Rebar::Off, "there, and not used");
        assert_eq!(rebar_of(Some(&rebar_log(NATIVE, true)), Some(26100), false, "LARP_UPLOAD_HEAPS_OPT_IN=0", CARD), Rebar::On, "never asked for there");
        for extra in ["LARP_UPLOAD_HEAPS_OPT_IN=1", "LARP_GPU_UPLOAD_HEAPS=auto", "LARP_GPU_UPLOAD_HEAPS=0;LARP_GPU_UPLOAD_HEAPS=1", "LARP_FED_MAPPED=0"] {
            assert_eq!(rebar_of(Some(&log), Some(22631), false, extra, CARD), Rebar::DeveloperMode, "{extra}");
        }
        // Switched off in that session, and no more.
        let log = rebar_log("GPU upload heaps: LARP_UPLOAD_HEAPS_OPT_IN=0, nothing asked", false);
        assert_eq!(rebar_of(Some(&log), Some(22631), true, "", CARD), Rebar::Unchecked);
    }

    #[test]
    fn cards_that_may_have_no_rebar_have_their_own_words() {
        for card in ["NVIDIA GeForce GTX 1070", "NVIDIA GeForce GTX 1660 SUPER", "NVIDIA GeForce RTX 2060", "NVIDIA Quadro P3000", "Quadro RTX 4000 NVIDIA", "NVIDIA TITAN RTX", "Radeon RX 580 Series", "AMD Radeon RX Vega", "AMD Radeon VII", "AMD Radeon R9 390"] {
            assert!(may_lack_rebar(card), "{card}");
            for asked in [NATIVE, REFUSED] {
                assert_eq!(rebar_of(Some(&rebar_log(asked, false)), Some(19045), false, "", card), Rebar::OldCard, "{card}");
            }
            assert_eq!(rebar_of(Some(&rebar_log(NATIVE, true)), Some(26100), false, "", card), Rebar::On, "{card}: has it all the same");
        }
        for card in ["NVIDIA GeForce RTX 3050 Laptop GPU", "NVIDIA GeForce RTX 4060", "NVIDIA RTX A2000", "NVIDIA RTX 2000 Ada Generation", "AMD Radeon RX 5700 XT", "AMD Radeon RX 9070", "AMD Radeon AI PRO R9700", "Intel(R) Arc(TM) B580 Graphics", ""] {
            assert!(!may_lack_rebar(card), "{card}");
        }
    }

    #[test]
    fn rebar_advice_is_there_in_every_language() {
        for told in [Rebar::DeveloperMode, Rebar::Bios, Rebar::Rx5000, Rebar::OldCard, Rebar::OtherDll("dxgi.dll".into())] {
            let all: std::collections::HashSet<_> = Lang::ALL.iter().map(|&l| told.advice(l).unwrap()).collect();
            assert_eq!(all.len(), Lang::ALL.len(), "{told:?}");
            assert!(all.iter().all(|t| t.contains("ReBAR") && !t.contains('{') && (!matches!(told, Rebar::OtherDll(_)) || t.contains("dxgi.dll"))), "{told:?}");
        }
        assert!([Rebar::On, Rebar::Unchecked, Rebar::Off].iter().all(|told| told.advice(Lang::En).is_none()));
    }

    #[test]
    fn only_rtx_cards_have_dlss() {
        for (name, has) in [
            ("NVIDIA GeForce RTX 4060", true),
            ("NVIDIA RTX A2000", true),
            ("Quadro RTX 4000", true),
            ("NVIDIA GeForce GTX 1660 SUPER", false),
            ("NVIDIA GeForce MX450", false),
            ("Quadro P2000", false),
        ] {
            assert_eq!(dlss_by_name(name), has, "{name}");
        }
    }

    #[test]
    fn a_card_taken_out_is_not_this_pcs() {
        let present = [r"PCI\VEN_1002&DEV_731F&SUBSYS_57011682&REV_C1\6&2D5F1E3&0&00000019".to_owned(), r"ROOT\BasicDisplay\0000".to_owned()];
        assert!(is_present(r"pci\ven_1002&dev_731f&rev_c1", &present));
        assert!(!is_present(r"pci\ven_10de&dev_2204", &present));
        // Nothing to go by: kept.
        assert!(is_present("", &present));
        assert!(is_present(r"pci\ven_10de&dev_2204", &[]));
        assert_eq!(vendor_device("VEN_10"), None);
    }

    fn amd(card: &str, version: &str) -> Driver {
        Driver { card: card.into(), version: version.into(), maker: Maker::Amd, date: None }
    }

    #[test]
    fn a_refused_card_is_told_the_driver_found_and_the_one_needed() {
        let old = amd("AMD Radeon RX 5700 XT", "21.5.2");
        let said = driver_words(&old, Lang::En);
        assert!(said.contains("has driver 21.5.2") && said.contains("needs 23.11.1 or newer.") && said.contains("AMD's site"), "{said}");
        for lang in Lang::ALL {
            let said = driver_words(&old, lang);
            assert!(said.contains("21.5.2") && said.contains("23.11.1") && !said.contains('{'), "{lang:?}: {said}");
        }
    }

    #[test]
    fn amd_versions_of_every_kind_are_compared() {
        for (version, runs) in [
            ("21.5.2", false),
            ("23.10.2", false),
            ("23.11.1", true),
            ("24.3.1", true),
            ("26.11.2", true),
            ("22.Q4", false),
            ("23.Q3", false),
            ("23.Q4", true),
            ("24.Q1", true),
            ("24.Q2.1", true),
            ("27.20.1034.6", false),
            ("31.0.12027.9001", false),
            ("32.0.12033.1030", true),
            ("", false),
        ] {
            assert_eq!(amd_runs(version), runs, "{version}");
            assert_eq!(amd("AMD Radeon RX 5700 XT", version).needed().is_none(), runs, "{version}");
        }
    }

    /// The game's card, not the other one in the PC; the refused one where there is none; nothing on Wine.
    #[test]
    fn the_driver_looked_at_is_the_games_cards() {
        let here = || vec![(1 << 30, amd("AMD Radeon(TM) Graphics", "24.1.1")), (8 << 30, amd("AMD Radeon RX 6600", "26.12.1")), (4 << 30, amd("AMD Radeon RX 5500 XT", "24.3.1"))];
        let of = |gpu: &str, refused: &[String], wine| found_of(here(), gpu, refused, wine);
        assert_eq!(of("AMD Radeon RX 5500 XT", &[], false).map(|f| (f.driver.version.clone(), f.tells(), f.refused)), Some(("24.3.1".into(), true, false)));
        assert!(!of("amd radeon rx 6600 ", &[], false).unwrap().tells());
        assert!(of("?", &["AMD Radeon RX 5500 XT".to_owned()], false).unwrap().refused);
        assert_eq!(of("AMD Radeon RX 5500 XT", &[], true), None);
        assert_eq!(of("Another card", &[], false), None);
    }

    /// Whichever comes first, with or without a date.
    #[test]
    fn an_entry_left_by_the_same_card_does_not_count() {
        let entry = |mem, version: &str, date: &str| (mem, Driver { date: drivers::day(date), ..amd("AMD Radeon RX 6600", version) });
        let (left, used, bare) = (entry(8, "22.5.1", "5-10-2022"), entry(8, "26.12.1", "12-15-2026"), entry(9, "21.5.2", ""));
        let other = (4, amd("AMD Radeon RX 5500 XT", "24.3.1"));
        for here in [[&left, &used, &bare, &other], [&used, &other, &left, &bare], [&bare, &left, &other, &used]] {
            let of = one_of_each(here.into_iter().cloned());
            assert_eq!(of.len(), 2);
            assert_eq!(found_of(of, "AMD Radeon RX 6600", &[], false).unwrap().driver.version, "26.12.1");
        }
    }

    #[test]
    fn an_old_driver_is_named_with_the_one_recommended_in_every_language() {
        for lang in Lang::ALL {
            let said = old_words(&Found::of(amd("AMD Radeon RX 5700 XT", "24.3.1"), false), lang);
            assert!(said.contains("RX 5700 XT") && said.contains("24.3.1") && said.contains("26.12.1") && !said.contains('{'), "{lang:?}: {said}");
            assert_eq!(said.contains("strongly recommend"), lang == Lang::En, "{lang:?} has its own text");
        }
    }

    #[test]
    fn a_driver_is_blamed_only_for_a_card_the_layer_named() {
        let line = |why: &str, card: &str, error: &str| {
            format!("\u{1b}[2m2026-12-24T11:05:03.7Z\u{1b}[0m \u{1b}[32m INFO\u{1b}[0m \u{1b}[2mlarp_gpu::host\u{1b}[0m\u{1b}[2m:\u{1b}[0m host device: skipping adapter {why} \u{1b}[3madapter\u{1b}[0m\u{1b}[2m=\u{1b}[0m{card} \u{1b}[3mvendor\u{1b}[0m\u{1b}[2m=\u{1b}[0m0x1002 \u{1b}[3merror\u{1b}[0m\u{1b}[2m=\u{1b}[0m{error}\n")
        };
        let lacks = "the host device has no D3D12 enhanced barriers (D3D12_OPTIONS12.EnhancedBarriersSupported), which the layer requires (0x887A0004)";
        let (main, small) = ("AMD Radeon RX 5700 XT", "AMD Radeon(TM) Graphics");
        let here = || vec![(4 << 30, amd(small, "21.5.2")), (8 << 30, amd(main, "21.5.2"))];
        let both = cards_refused(&(line("without enhanced barriers", main, lacks) + &line("without enhanced barriers", small, lacks)));
        assert_eq!(both, [main, small]);
        assert_eq!(old_driver_of(here(), &both, false).unwrap().card, main);
        // (Behind the error stand the card's number and its driver since 1.0.15.)
        let now = format!("{lacks} \u{1b}[3mdevice\u{1b}[0m\u{1b}[2m=\u{1b}[0m0x66af \u{1b}[3mdriver\u{1b}[0m\u{1b}[2m=\u{1b}[0m31.0.21925.1000");
        assert_eq!(cards_refused(&line("without enhanced barriers", "AMD Radeon VII", &now)), ["AMD Radeon VII"]);
        // On Wine the maker's Windows driver is no cure.
        assert_eq!(old_driver_of(here(), &both, true), None);
        // The main card failed for another reason, or was lost before it was asked, or is not named
        // at all (switched off): only the small one was refused.
        for other in [
            line("(D3D12CreateDevice failed)", main, "The parameter is incorrect. (0x80070057)"),
            line("without enhanced barriers", main, "The GPU device instance has been suspended. (0x887A0005)"),
            String::new(),
        ] {
            let named = cards_refused(&(other + &line("without enhanced barriers", small, lacks)));
            assert_eq!(named, [small]);
            assert_eq!(old_driver_of(here(), &named, false), None);
        }
        assert_eq!(old_driver_of(here(), &[], false), None);
    }

    #[test]
    fn a_card_that_no_driver_helps_is_told_so() {
        let lacks = "the host device has no D3D12 enhanced barriers (D3D12_OPTIONS12.EnhancedBarriersSupported), which the layer requires (0x887A0004)";
        let none = "The specified device interface or feature level is not supported on this system. (0x887A0004)";
        let line = |why: &str, card: &str, vendor: u32, device: u32, error: &str| {
            format!("2026-12-24T11:05:03.7Z  INFO larp_gpu::host: host device: skipping adapter {why} \u{1b}[3madapter\u{1b}[0m\u{1b}[2m=\u{1b}[0m{card} vendor={vendor:#06x} vram_mb=4071 error={error} device={device:#06x} driver=27.20.21034.37\n")
        };
        let barriers = |card: &str, vendor, device| line("without enhanced barriers", card, vendor, device, lacks);
        let firepro = barriers("AMD FirePro W5100", 0x1002, 0x6649);
        let told = Some("AMD FirePro W5100".to_owned());
        let intel = line("(D3D12CreateDevice failed)", "Intel(R) HD Graphics 4600", 0x8086, 0x0412, none);
        // The cards in the PC as Windows lists them, with its own basic device.
        let pc = |cards: &[(u32, u32)]| {
            let names = cards.iter().map(|(v, d)| format!(r"PCI\VEN_{v:04X}&DEV_{d:04X}&SUBSYS_0B0C1002&REV_00\4&1A2B3C4D&0&0008"));
            names.chain([r"ROOT\BasicDisplay\0000".to_owned()]).collect::<Vec<String>>()
        };
        let in_pc = |said: &str, cards: &[(u32, u32)]| too_old(said, Some(&pc(cards)));
        let (w5100, hd4600) = ((0x1002, 0x6649), (0x8086, 0x0412));
        assert_eq!(in_pc(&firepro, &[w5100]), told);
        // As the player's PC had it, with the processor's graphics beside it.
        assert_eq!(in_pc(&(firepro.clone() + &intel), &[w5100, hd4600]), told);
        assert_eq!(in_pc(&barriers("Radeon RX 580 Series", 0x1002, 0x67df), &[(0x1002, 0x67df)]).as_deref(), Some("Radeon RX 580 Series"));
        assert_eq!(in_pc(&barriers("Radeon RX Vega", 0x1002, 0x687f), &[(0x1002, 0x687f)]), None, "some drivers have it");
        // Another card may lack a driver only, or failed for a reason of its own.
        for (other, ids) in [
            (barriers("AMD Radeon RX 5700 XT", 0x1002, 0x731f), (0x1002, 0x731f)),
            (barriers("Intel(R) UHD Graphics 730", 0x8086, 0x4c8b), (0x8086, 0x4c8b)),
            (line("(D3D12CreateDevice failed)", "NVIDIA GeForce RTX 3060", 0x10de, 0x2504, none), (0x10de, 0x2504)),
            (line("(D3D12CreateDevice failed)", "Intel(R) HD Graphics 4600", 0x8086, 0x0412, "The D3D12 SDK version configuration of the host exe is invalid. (0x887E0003)"), hd4600),
        ] {
            let there = [w5100, ids];
            assert_eq!((in_pc(&(firepro.clone() + &other), &there), in_pc(&(other.clone() + &firepro), &there), in_pc(&other, &[ids])), (None, None, None), "{other}");
            // Switched off, or on Windows' basic driver: the log has no line of it, Windows' list has.
            assert_eq!(in_pc(&firepro, &there), None, "{ids:x?}");
        }
        // Windows has no list.
        assert_eq!(too_old(&firepro, None), None);
        // Lost before it could be asked; a log of 1.0.14, without the id; nothing at all.
        let lost = line("without enhanced barriers", "AMD FirePro W5100", 0x1002, 0x6649, "The GPU device instance has been suspended. (0x887A0005)");
        for said in [lost, firepro.replace(" device=", " other="), "Error: no enhanced barriers\n".to_owned()] {
            assert_eq!(in_pc(&said, &[w5100]), None, "{said}");
        }
        for (device, card, old) in [
            (0x679a, "HD 7950", true), (0x6818, "HD 7870", true), (0x683d, "HD 7770", true), (0x6610, "R7 250", true), (0x6658, "R7 260X", true),
            (0x67b0, "R9 290X", true), (0x6939, "R9 285", true), (0x7300, "R9 Fury X", true), (0x130f, "A10-7850K", true), (0x9874, "A12-9800", true),
            (0x67df, "RX 480, 580", true), (0x67ff, "RX 560", true), (0x6fdf, "RX 580 2048SP", true), (0x699f, "RX 550", true), (0x694c, "RX Vega M", false), (0x687f, "RX Vega 64", false),
            (0x66af, "Radeon VII", false), (0x15dd, "Ryzen 2400G", false), (0x1636, "Ryzen 4000G", false), (0x731f, "RX 5700 XT", false), (0x7340, "RX 5500 XT", false),
            (0x73bf, "RX 6800", false), (0x744c, "RX 7900 XTX", false), (0x7550, "RX 9070", false), (0x164e, "Ryzen 7000", false),
        ] {
            assert_eq!(no_driver_helps(device), old, "{card}");
        }
        for lang in Lang::ALL {
            let said = too_old_words("AMD FirePro W5100", lang);
            assert!(said.contains("AMD FirePro W5100") && said.contains("RX 5000") && !said.contains('{'), "{lang:?}: {said}");
            assert_eq!(said.contains("currently doesn't run"), lang == Lang::En, "{lang:?} has its own text");
            assert!(said.contains("Enhanced Barriers"), "{lang:?}: {said}");
        }
    }

    #[test]
    fn cards_that_run_fsr_4s_frames() {
        for (card, runs) in [
            ("AMD Radeon RX 9070", true), ("AMD Radeon RX 9060 XT", true), ("AMD Radeon AI PRO R9700", true),
            ("AMD Radeon RX 5700 XT", false), ("AMD Radeon RX 7900 XTX", false), ("NVIDIA GeForce RTX 5090", false), ("Intel(R) Arc(TM) B580", false),
        ] {
            assert_eq!(fsr4_frames(card), runs, "{card}");
        }
    }

    #[test]
    fn cards_that_lack_a_newer_driver_only() {
        for (card, can) in [
            ("AMD Radeon RX 5700 XT", true),
            ("AMD Radeon(TM) RX 5600M Series", true),
            ("AMD Radeon RX 9070", true),
            ("AMD Radeon PRO W6600", true),
            ("AMD Radeon AI PRO R9700", true),
            ("NVIDIA GeForce GTX 1660 SUPER", false),
            ("NVIDIA GeForce GTX 1080 Ti", false),
            ("NVIDIA GeForce RTX 3060", true),
            ("Radeon RX 580 Series", false),
            ("AMD Radeon RX 580 2048SP", false),
            ("Radeon RX Vega", false),
            ("AMD Radeon VII", false),
            ("AMD Radeon(TM) Graphics", false),
            ("NVIDIA GeForce GTX 970", false),
            ("Intel(R) UHD Graphics 730", false),
        ] {
            assert_eq!(runs_with_a_new_driver(card), can, "{card}");
        }
    }

    #[test]
    fn a_drivers_version_is_the_makers_own() {
        assert_eq!(version_words(Maker::Amd, Some("26.11.2"), "32.0.32029.2010"), "26.11.2");
        assert_eq!(version_words(Maker::Amd, None, "27.20.1034.6"), "27.20.1034.6");
        assert_eq!(version_words(Maker::Nvidia, None, "32.0.15.6636"), "566.36");
        assert_eq!(version_words(Maker::Nvidia, None, ""), "");
        assert_eq!(Maker::of("AMD Radeon RX 5700 XT", "Advanced Micro Devices, Inc."), Some(Maker::Amd));
        assert_eq!(Maker::of("Intel(R) UHD Graphics 770", "Intel Corporation"), Some(Maker::Intel));
        assert_eq!(Maker::of("Microsoft Basic Display Adapter", "Microsoft"), None);
    }

    #[test]
    fn present_displays_lists_this_pcs_card() {
        // Windows always has a display device here, the basic driver at least.
        assert!(displays::present().is_some_and(|ids| !ids.is_empty()));
    }

    #[test]
    fn windows_is_named_by_its_build() {
        assert_eq!(windows_text("Windows 10 Pro", "24H2", "26100"), "Windows 11 Pro 24H2 (26100)");
        assert_eq!(windows_text("Windows 10 IoT Enterprise LTSC 2021", "21H2", "19044"), "Windows 10 IoT Enterprise LTSC 2021 21H2 (19044)");
        assert_eq!(windows_text("Windows 10 Home", "", ""), "Windows 10 Home");
    }

    #[test]
    fn report_lines_name_the_card_and_its_memory() {
        let (card, system) = report_lines(&hw("AMD Radeon RX 5700 XT", 7.98, 1920, 1080));
        assert_eq!(card, "AMD Radeon RX 5700 XT, 8 GB");
        assert!(system.contains("32 GB"), "{system}");
        // No answer from `larp.exe adapter` and none in the registry: the player fills it in.
        assert_eq!(report_lines(&hw("?", 0.0, 1920, 1080)).0, "");
    }

    fn hw(gpu: &str, vram: f64, w: u32, h: u32) -> Hardware {
        Hardware { gpu: gpu.into(), vram_gb: vram, screen_w: w, screen_h: h, ram_gb: 32.0, cpu_name: None, card_asked: true, card_refused: false, refused: Vec::new(), too_old: None, driver: None }
    }

    #[test]
    fn only_the_missing_feature_is_a_refused_card() {
        // As larp prints it: the cards it passes over, then why there is no device.
        let skipped = "\u{1b}[2m2026-12-22T13:46:45.1Z\u{1b}[0m \u{1b}[32m INFO\u{1b}[0m larp_gpu::host: host device: skipping adapter without enhanced barriers adapter=Radeon RX 590 Series\n";
        let error = "Error: the host device has no D3D12 enhanced barriers (D3D12_OPTIONS12.EnhancedBarriersSupported), which the layer requires (0x887A0004)\n";
        assert!(card_refused(&format!("{skipped}{error}")));
        assert!(!card_refused(skipped), "another card may have been taken");
        assert!(!card_refused(&format!("{skipped}Error: The parameter is incorrect. (0x80070057)\n")));
        assert!(!card_refused(""));
    }

    #[test]
    fn numbers_as_n0() {
        assert_eq!(n0(31.6, Lang::En), "32");
        assert_eq!(n0(12288.0, Lang::En), "12,288");
        assert_eq!(n0(12288.0, Lang::Pt), "12.288");
    }
}
