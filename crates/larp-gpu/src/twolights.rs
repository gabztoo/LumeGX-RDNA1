//! The two lights a player chooses between (`lighting` in `settings.ini`, the `F10` menu's **Lighting** row, the launcher's
//! **Simple lighting**), and the switches each stands for.
//!
//! - `default`: the game's own ray light. A card with ray tracing traces its rays; on any other the game's trace programs
//!   run as ordinary programs over the structures the game builds ([`OWN_RAYS`]).
//! - `simple`: a flat fill, light on the card's time and memory, on every card ([`FLAT_FILL`]).
//!
//! The switches are read once each, all over the layer, and some of them decide how programs are translated. So a light is
//! put into the environment at the start of the run, before anything reads it ([`choose`]), and another one needs a restart.
//! A variable the player set stays as it is.
//!
//! Where the player chose neither, the card decides: with little memory of its own ([`SMALL_MB`]) it starts with `simple`.

use std::sync::atomic::{AtomicBool, AtomicU8, Ordering::Relaxed};

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::*;

type Switches = &'static [(&'static str, &'static str)];

/// The default light on a card that traces no rays itself.
const OWN_RAYS: Switches = &[
    ("LARP_RT_LOWERED", "1"),
    ("LARP_RAY_QUERIES", "0"),
    ("LARP_RT_PHASE", "run"),
    ("LARP_EMPTY_WALKS", "0"),
    ("LARP_SCREEN_PROBES", "title"),
    ("LARP_SWRT", "0"),
    ("LARP_SWRT_EVERY", "0"),
    ("LARP_RT_RESOLVES", "1"),
    ("LARP_SHADOW_RAYS", "1"),
    ("LARP_AMBIENT_FILL", "0"),
    ("LARP_ROOM_CELLS", "1"),
    ("LARP_FOG_STEPS", "20"),
    // (Not `LARP_PROBE_RAYS`: the rays it takes away are those the game aims at small lamps, whose light then boils.)
    ("LARP_NODE_READS", "1"),
    // The probes' light summed for every second pixel, in turn.
    ("LARP_GATHER_HALF", "1"),
    // (Only where the player takes the indirect light down to its lowest level.)
    ("LARP_LIGHT_LOW_HISTORY", "1"),
];

/// The simple light. That the simple one of our lights is drawn comes from the setting itself (`crate::lighting::ask`): its
/// variable would hold the `F10` row.
const FLAT_FILL: Switches = &[
    ("LARP_RAY_QUERIES", "0"),
    ("LARP_SIMPLE_FLAT", "1"),
    ("LARP_SWRT", "0"),
    // As in the default light: longer fog steps, and the light summed for every second pixel, in turn.
    ("LARP_FOG_STEPS", "20"),
    ("LARP_GATHER_HALF", "1"),
];

/// What [`choose`] set, for a run this one starts in its place: that one inherits the variables, and would take them for the
/// player's after the light was changed.
const SET: &str = "LARP_LIGHTING_SET";

/// A card with less memory of its own than this has little: those of 6 GB and less, and graphics inside the processor, which
/// have a small part of the PC's memory set aside for them. (No card has 7 GB; one of 8 GB tells a little less than that.)
const SMALL_MB: u64 = 7 << 10;

/// Whether the card's memory asks for the simple light where nothing was chosen.
static BY_CARD: AtomicBool = AtomicBool::new(false);

/// Whether the light of a run whose settings choose none is the simple one, for the menu: also in a run that chooses one. Known
/// once [`choose`] ran.
pub fn simple_by_card() -> bool {
    BY_CARD.load(Relaxed)
}

/// What is known of the card a run uses, before the run has its device.
struct Card {
    name: String,
    memory_mb: u64,
    /// Whether it traces rays itself; none: not known.
    traces: Option<bool>,
}

fn small(memory_mb: u64) -> bool {
    memory_mb < SMALL_MB
}

/// The switches of a light; `traces`: whether the card traces rays itself.
fn switches(simple: bool, traces: bool) -> Switches {
    match (simple, traces) {
        (true, _) => FLAT_FILL,
        (false, true) => &[],
        (false, false) => OWN_RAYS,
    }
}

/// A variable's value where it says anything.
fn said(var: &impl Fn(&str) -> Option<String>, name: &str) -> Option<String> {
    var(name).map(|v| v.trim().to_owned()).filter(|v| !v.is_empty())
}

/// Those of [`switches`] to set beside the variables there are. `traces`, the card's word, and `lowers`, whether this build of
/// the game can run its trace programs as ordinary ones, are asked only where they matter.
fn wanted(
    simple: bool,
    var: impl Fn(&str) -> Option<String>,
    traces: impl FnOnce() -> bool,
    lowers: impl FnOnce() -> bool,
) -> Vec<(&'static str, &'static str)> {
    let lowered = said(&var, "LARP_RT_LOWERED");
    let list = if simple {
        switches(true, false)
    } else {
        match lowered.as_deref() {
            Some("1") => switches(false, false),
            // Told not to run the game's trace programs that way: the rest of the list is of no use without it.
            Some(_) => &[],
            None if said(&var, "LARP_RAY_QUERIES").as_deref() != Some("0") && traces() => switches(false, true),
            None if lowers() => switches(false, false),
            // A build of the game it is not known for would not start with it: our own light stands in.
            None => {
                tracing::warn!("lighting: LARP_RT_LOWERED is not known for this build of the game; our own light stands in for the game's rays");
                &[]
            }
        }
    };
    list.iter().copied().filter(|(name, _)| said(&var, name).is_none()).collect()
}

/// Those of the variables noted in `set` that are still as they were set.
fn inherited(set: &str, var: impl Fn(&str) -> Option<String>) -> Vec<String> {
    set.split(';').filter_map(|p| p.split_once('=')).filter(|(name, value)| var(name).as_deref() == Some(*value)).map(|(name, _)| name.to_owned()).collect()
}

/// Whether the light is the simple one, and whether the card said so: by the variable, else the settings `file`'s choice, else
/// the card's `memory` in MB (none: not known). `LARP_RT_LOWERED=1` by hand asks for the default one as well.
fn chosen(var: &impl Fn(&str) -> Option<String>, file: Option<bool>, memory: impl FnOnce() -> Option<u64>) -> (bool, bool) {
    use crate::lighting::Light;
    if let Some(v) = said(var, "LARP_SCREEN_PROBES_LIGHT") {
        return (Light::for_value(Some(&v)) == Light::Simple, false);
    }
    if let Some(simple) = file {
        return (simple, false);
    }
    let by_card = said(var, "LARP_RT_LOWERED").as_deref() != Some("1") && memory().is_some_and(small);
    (by_card, by_card)
}

/// Whether a run with no light chosen would be the simple one, by the `memory` in MB of the card it uses: that is asked for only
/// where the PC's `cards` differ in it.
fn default_simple(cards: &[u64], memory: impl FnOnce() -> Option<u64>) -> bool {
    let little = cards.iter().filter(|&&mb| small(mb)).count();
    little != 0 && (little == cards.len() || memory().is_some_and(small))
}

/// Puts the light of this run into the environment: `file`, what the settings file chooses (none: nothing), unless
/// `LARP_SCREEN_PROBES_LIGHT` says it; `lowers`: whether `LARP_RT_LOWERED` can be with this build of the game. A line for the start of the run's output.
///
/// # Safety
/// No other thread reads or writes the environment, and nothing has read the switches yet.
pub unsafe fn choose(file: Option<bool>, lowers: impl FnOnce() -> bool) -> String {
    let var = |name: &str| std::env::var(name).ok();
    if let Some(set) = var(SET) {
        for name in inherited(&set, var) {
            // SAFETY: the caller's.
            unsafe { std::env::remove_var(name) };
        }
        // SAFETY: the caller's.
        unsafe { std::env::remove_var(SET) };
    }
    let card = std::cell::LazyCell::new(card);
    let (simple, by_card) = chosen(&var, file, || card.as_ref().map(|c| c.memory_mb));
    // (The menu says what the light is with none chosen, also where the file chose one.)
    let default_simple = if file.is_some() {
        default_simple(&cards().iter().map(|c| c.memory_mb).collect::<Vec<_>>(), || card.as_ref().map(|c| c.memory_mb))
    } else {
        by_card
    };
    BY_CARD.store(default_simple, Relaxed);
    if by_card && let Some(c) = &*card {
        tracing::info!(card = %c.name, memory_mb = c.memory_mb, "lighting: none chosen, and the card has little memory of its own: simple (lighting = normal in settings.ini, or the F10 menu, for the game's ray light)");
    }
    // (Of a card nothing is known of, that it traces: nothing is set then.)
    let set = wanted(simple, var, || card.as_ref().is_none_or(|c| c.traces.unwrap_or(true)), lowers);
    for (name, value) in &set {
        // SAFETY: the caller's.
        unsafe { std::env::set_var(name, value) };
    }
    let noted: Vec<String> = set.iter().map(|(name, value)| format!("{name}={value}")).collect();
    if !noted.is_empty() {
        // SAFETY: the caller's.
        unsafe { std::env::set_var(SET, noted.join(";")) };
    }
    if simple && said(&var, "LARP_RT_LOWERED").as_deref() == Some("1") {
        tracing::warn!("lighting: simple is chosen, but LARP_RT_LOWERED=1 is set and keeps the game's own ray light; without it the flat fill is drawn");
    }
    line(simple, by_card, &noted)
}

fn line(simple: bool, by_card: bool, set: &[String]) -> String {
    let light = match (simple, by_card) {
        (true, true) => "simple, a flat fill, as the card has little memory and none was chosen",
        (true, false) => "simple, a flat fill",
        (false, _) => "default",
    };
    if set.is_empty() { format!("lighting       {light}") } else { format!("lighting       {light} ({})", set.join(" ")) }
}

/// The card a run uses, before the run has its device. None where Windows names none.
///
/// The run takes the first card, in Windows' order, that gives a device with all the layer needs (`crate::host`), and only a
/// device tells that. No device is made here: one made before the run's own would come before what is asked of Direct3D ahead
/// of the first (`crate::uploadheaps`), and before the mods are loaded. So the PC's only card is taken by what it is, where
/// that says whether it traces; with more than one, or one that is not known, `larp adapter` says which it is, a process of
/// its own that chooses as the run does.
fn card() -> Option<Card> {
    let cards = cards();
    let known = match &*cards {
        [] => return None,
        [only] => only.traces.is_some(),
        _ => false,
    };
    let (card, asked) = match if known { None } else { ask_aside() } {
        Some(card) => (card, true),
        None => (cards.into_iter().next()?, false),
    };
    tracing::info!(card = %card.name, memory_mb = card.memory_mb, traces = ?card.traces, asked, "lighting: the card this run uses");
    if !known && !asked {
        tracing::warn!("lighting: `larp adapter` did not say which card the run uses; the first one is taken for it");
    }
    EXPECTED.store(card.traces.map_or(0, |t| 1 + u8::from(t)), Relaxed);
    Some(card)
}

/// The PC's graphics cards in the order the run tries them.
fn cards() -> Vec<Card> {
    // SAFETY: plain queries.
    let Ok(factory) = (unsafe { CreateDXGIFactory2::<IDXGIFactory6>(DXGI_CREATE_FACTORY_FLAGS(0)) }) else { return Vec::new() };
    (0..)
        // SAFETY: as above.
        .map_while(|n| unsafe { factory.EnumAdapterByGpuPreference::<IDXGIAdapter1>(n, DXGI_GPU_PREFERENCE_HIGH_PERFORMANCE) }.ok())
        // SAFETY: as above.
        .filter_map(|adapter| unsafe { adapter.GetDesc1() }.ok())
        .filter(|d| d.Flags & (DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32) == 0)
        .map(|d| {
            let end = d.Description.iter().position(|&c| c == 0).unwrap_or(d.Description.len());
            let name = String::from_utf16_lossy(&d.Description[..end]);
            Card { memory_mb: (d.DedicatedVideoMemory >> 20) as u64, traces: known_to_trace(crate::amdgen::card_ids(&d), &name), name }
        })
        .collect()
}

/// How long `larp adapter` may take: it makes a device, which takes well under a second, and longer on a PC just started.
const PATIENCE: std::time::Duration = std::time::Duration::from_secs(10);

/// What `larp adapter` says, run beside this process.
fn ask_aside() -> Option<Card> {
    use std::io::Read;
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};
    const NO_WINDOW: u32 = 0x0800_0000;
    let mut command = Command::new(std::env::current_exe().ok()?);
    command.arg("adapter").stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).creation_flags(NO_WINDOW);
    let mut child = command.spawn().ok()?;
    let mut said = child.stdout.take()?;
    let (tell, told) = std::sync::mpsc::channel();
    let reads = std::thread::spawn(move || {
        let mut text = Vec::new();
        let _ = said.read_to_end(&mut text);
        let _ = tell.send(text);
    });
    let text = told.recv_timeout(PATIENCE);
    if text.is_err() {
        let _ = child.kill();
    }
    // (It ended, or was made to: its output is closed.)
    let _ = child.wait();
    let _ = reads.join();
    told_card(&String::from_utf8_lossy(&text.ok()?))
}

/// The line `larp adapter` writes for `card` (`name\tMiB\t0xVVVV\trays` or `no rays`; the launcher reads the first two).
pub fn adapter_line(card: &crate::HostAdapter, traces: bool) -> String {
    format!("{}\t{}\t{:#06x}\t{}", card.name, card.memory_mb, card.vendor, if traces { "rays" } else { "no rays" })
}

/// The card in what `larp adapter` wrote, which may have lines of the log before it.
fn told_card(text: &str) -> Option<Card> {
    text.lines().rev().find_map(|line| {
        let parts: Vec<&str> = line.trim_end().split('\t').collect();
        let &[name, memory, _, rays] = &parts[..] else { return None };
        let traces = match rays {
            "rays" => true,
            "no rays" => false,
            _ => return None,
        };
        Some(Card { name: name.to_owned(), memory_mb: memory.parse().ok()?, traces: Some(traces) })
    })
}

/// What was taken for the run's card: 0 nothing, 1 that it traces no rays, 2 that it does.
static EXPECTED: AtomicU8 = AtomicU8::new(0);

/// The run has its device, whose card `traces` rays or not: said in the log where that is not what the light was chosen for.
pub(crate) fn device_is(traces: bool) {
    let expected = EXPECTED.load(Relaxed);
    if expected != 0 && (expected == 2) != traces {
        tracing::warn!(traces, "lighting: the run's card is not the one its light was chosen for; `lighting` in settings.ini or F10 chooses another");
    }
}

/// By the card's PCI ids and name, where they say it.
fn known_to_trace(ids: (u32, u32), name: &str) -> Option<bool> {
    use crate::amdgen::AmdGen;
    match ids.0 {
        0x1002 => crate::amdgen::of_ids(Some(ids)).map(|g| g != AmdGen::Rdna1),
        // (Every RTX card has ray queries; a GTX card has none, though its driver may offer the older kind of rays.)
        0x10de if name.contains("RTX") => Some(true),
        0x10de if name.contains("GTX") => Some(false),
        _ => None,
    }
}

/// Whether `device`'s card has ray queries, as `crate::caps` finds it for the run's own.
pub(crate) fn device_traces(device: &ID3D12Device) -> bool {
    let mut options = D3D12_FEATURE_DATA_D3D12_OPTIONS5::default();
    // SAFETY: a plain query that fills in the structure of the size given.
    let asked = unsafe { device.CheckFeatureSupport(D3D12_FEATURE_D3D12_OPTIONS5, (&raw mut options).cast(), size_of_val(&options) as u32) };
    asked.is_ok() && options.RaytracingTier.0 >= D3D12_RAYTRACING_TIER_1_1.0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vars(set: &'static [(&'static str, &'static str)]) -> impl Fn(&str) -> Option<String> {
        move |name| set.iter().find(|(n, _)| *n == name).map(|(_, v)| (*v).to_owned())
    }

    fn unasked() -> bool {
        panic!("neither the card nor the game is asked")
    }

    #[test]
    fn each_light_has_its_switches_on_each_card() {
        assert_eq!(wanted(false, vars(&[]), || false, || true), OWN_RAYS);
        assert_eq!(wanted(false, vars(&[]), || true, unasked), []);
        // A build of the game that would not start with it.
        assert_eq!(wanted(false, vars(&[]), || false, || false), []);
        // On every card the same, and none is asked.
        assert_eq!(wanted(true, vars(&[]), unasked, unasked), FLAT_FILL);
        // The two never meet: the fill is drawn only without the game's trace programs.
        assert!(FLAT_FILL.iter().all(|(n, _)| *n != "LARP_RT_LOWERED") && OWN_RAYS.iter().all(|(n, _)| *n != "LARP_SIMPLE_FLAT"));
    }

    #[test]
    fn a_variable_set_by_hand_wins_and_an_empty_one_says_nothing() {
        let set = wanted(false, vars(&[("LARP_ROOM_CELLS", "0"), ("LARP_FOG_STEPS", " ")]), || false, || true);
        assert_eq!(set.len(), OWN_RAYS.len() - 1);
        assert!(set.contains(&("LARP_FOG_STEPS", "20")) && set.iter().all(|(n, _)| *n != "LARP_ROOM_CELLS"));
        let set = wanted(true, vars(&[("LARP_SIMPLE_FLAT", "0")]), unasked, unasked);
        assert!(set.len() == FLAT_FILL.len() - 1 && set.iter().all(|(n, _)| *n != "LARP_SIMPLE_FLAT"));
        // A card told not to trace is one that does not; one told to run the game's programs is not asked either.
        assert_eq!(wanted(false, vars(&[("LARP_RAY_QUERIES", "0")]), unasked, || true).len(), OWN_RAYS.len() - 1);
        assert_eq!(wanted(false, vars(&[("LARP_RT_LOWERED", "1")]), unasked, unasked).len(), OWN_RAYS.len() - 1);
        // Told not to run them: nothing of the list.
        assert_eq!(wanted(false, vars(&[("LARP_RT_LOWERED", "0")]), unasked, unasked), []);
    }

    /// The variable goes before the file, that before the card; only with neither does the card's memory count.
    #[test]
    fn a_card_with_little_memory_starts_simple_unless_a_light_was_chosen() {
        const GB: u64 = 1 << 10;
        let by_card = |mb: u64| chosen(&vars(&[]), None, || Some(mb));
        // 6 GB, as such a card tells it; 4 GB; a processor's graphics with 512 MB, and with none told.
        for mb in [6 * GB, 6 * GB - 200, 4 * GB, 512, 0] {
            assert_eq!(by_card(mb), (true, true), "{mb}");
        }
        for mb in [8 * GB, 8 * GB - 300, 32 * GB] {
            assert_eq!(by_card(mb), (false, false), "{mb}");
        }
        assert_eq!(chosen(&vars(&[]), None, || None), (false, false), "a card that is not known");
        let unasked = || panic!("the card is asked");
        assert_eq!(chosen(&vars(&[]), Some(false), unasked), (false, false));
        assert_eq!(chosen(&vars(&[]), Some(true), unasked), (true, false));
        assert_eq!(chosen(&vars(&[("LARP_SCREEN_PROBES_LIGHT", "default")]), Some(true), unasked), (false, false));
        assert_eq!(chosen(&vars(&[("LARP_SCREEN_PROBES_LIGHT", "simple")]), Some(false), unasked), (true, false));
        assert_eq!(chosen(&vars(&[("LARP_RT_LOWERED", "1")]), None, unasked), (false, false));
    }

    /// The menu's default is the card's the run uses, not the first one's.
    #[test]
    fn the_default_is_that_of_the_card_used() {
        let unasked = || panic!("the card is asked");
        assert!(!default_simple(&[], unasked) && !default_simple(&[8176, 16_304], unasked) && default_simple(&[6144, 512], unasked));
        for cards in [[512, 32_479], [32_479, 512]] {
            assert!(!default_simple(&cards, || Some(32_479)) && default_simple(&cards, || Some(512)) && !default_simple(&cards, || None));
        }
    }

    /// A run started in place of another takes back what that one set, not what the player set or has changed since.
    #[test]
    fn a_run_in_anothers_place_takes_back_only_what_that_one_set() {
        let now = vars(&[("LARP_RT_LOWERED", "1"), ("LARP_FOG_STEPS", "10"), ("LARP_SWRT", "0")]);
        assert_eq!(inherited("LARP_RT_LOWERED=1;LARP_FOG_STEPS=20;LARP_ROOM_CELLS=1", now), ["LARP_RT_LOWERED"]);
        assert!(inherited("", vars(&[])).is_empty());
    }

    #[test]
    fn a_card_says_whether_it_traces_by_what_it_is() {
        assert_eq!(known_to_trace((0x1002, 0x731f), "AMD Radeon RX 5700 XT"), Some(false));
        assert_eq!(known_to_trace((0x1002, 0x73ff), "AMD Radeon RX 6600"), Some(true));
        assert_eq!(known_to_trace((0x1002, 0x7550), "AMD Radeon RX 9070 XT"), Some(true));
        assert_eq!(known_to_trace((0x10de, 0x1f08), "NVIDIA GeForce RTX 2060"), Some(true));
        assert_eq!(known_to_trace((0x10de, 0x2184), "NVIDIA GeForce GTX 1660"), Some(false));
        // Asked: a card in the processor, another maker's.
        assert_eq!(known_to_trace((0x1002, 0x15bf), "AMD Radeon 780M Graphics"), None);
        assert_eq!(known_to_trace((0x8086, 0x56a0), "Intel(R) Arc(TM) A770 Graphics"), None);
    }

    /// The card the run would use comes back from the line of `larp adapter`, whatever the log said before it.
    #[test]
    fn the_adapters_line_comes_back_as_the_card() {
        for (name, memory_mb, vendor, traces) in [("AMD Radeon RX 5700 XT", 8176, 0x1002, false), ("NVIDIA GeForce RTX 2060", 5991, 0x10de, true)] {
            let line = adapter_line(&crate::HostAdapter { name: name.to_owned(), memory_mb, vendor }, traces);
            let card = told_card(&format!("INFO\ta line\tof\tthe log\r\n{line}\r\n")).expect("the card");
            assert_eq!((card.name.as_str(), card.memory_mb, card.traces), (name, memory_mb, Some(traces)));
        }
        for none in ["", "Error: the host device has no D3D12 enhanced barriers", "AMD Radeon RX 5700 XT\t8176\t0x1002"] {
            assert!(told_card(none).is_none(), "{none}");
        }
    }

    #[test]
    fn the_line_names_the_light_and_what_was_set() {
        assert_eq!(line(false, false, &[]), "lighting       default");
        assert_eq!(line(true, false, &["LARP_SWRT=0".to_owned()]), "lighting       simple, a flat fill (LARP_SWRT=0)");
    }
}
