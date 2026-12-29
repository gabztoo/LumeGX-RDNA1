//! The buffers our light is drawn with (`LARP_LIGHT_BUFFERS`: `need` by default; `both` or `0`, as in 1.0.14).
//!
//! `both`: each light has its own, made with its programs at the start, the mirror rays' exits for a scene of 4K and the
//! filter's for 32,768 probes. One of the two is never drawn in most runs.
//!
//! `need`: both lights keep what they keep in one buffer, which is zeroed when the other takes over ([`super::switch`]) in
//! either way. The exits and the filter's words, which the normal light alone has, are made at its first trace, by the
//! picture's size. At a choice of the normal light in play they are made on a thread beforehand ([`ahead`]), and the light
//! before is drawn until they are there, or for good if they cannot be made (`crate::lighting`).
//!
//! Nothing is given back while the game runs, not even a buffer a larger one took the place of: what a change of the
//! settings frees is where cards were lost.

use std::sync::atomic::AtomicU32;

use super::*;

/// Counted for the log: what is kept, the filter's words, the exits.
pub(super) const KEEPS: usize = 0;
pub(super) const FILTERS: usize = 1;
pub(super) const EXIT: usize = 2;
static HELD: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Way {
    Both,
    Need,
    /// As `Need`, and none can be made at a change in play: to see that the light before stays.
    NeedFail,
}

fn way_of(value: Option<&str>) -> Way {
    match value.map(|v| v.trim().to_ascii_lowercase()).as_deref() {
        Some("both" | "0" | "off" | "false") => Way::Both,
        Some("need-fail") => Way::NeedFail,
        _ => Way::Need,
    }
}

fn way() -> Way {
    static WAY: OnceLock<Way> = OnceLock::new();
    *WAY.get_or_init(|| way_of(std::env::var("LARP_LIGHT_BUFFERS").ok().as_deref()))
}

/// For the line of the switches that save card memory (`crate::memsaves`).
pub(crate) fn chosen() -> crate::caps::Resolved {
    let why = match way() {
        Way::Need => "need: for our light, which is drawn without ray tracing",
        Way::NeedFail => "need-fail, for testing",
        Way::Both => "both, as set",
    };
    crate::caps::Resolved { on: by_need(), why: why.to_owned() }
}

/// Whether a failure is said that `before` others came before, without one that went well: the first, then every tenth.
pub(crate) fn tells(before: u32) -> bool {
    before.is_multiple_of(10)
}

pub(super) fn by_need() -> bool {
    way() != Way::Both
}

/// By [`KEEPS`], [`FILTERS`] and [`EXIT`].
const WHAT: [&str; 3] = ["what is kept", "the filter's words", "the mirror rays' exits"];

/// A buffer of ours for `what`, counted.
pub(super) fn counted(device: &ID3D12Device, what: usize, bytes: u64) -> windows::core::Result<ID3D12Resource> {
    let made = buffer_for(device, WHAT[what], bytes)?;
    HELD[what].fetch_add(bytes, Relaxed);
    Ok(made)
}

/// What the light held keeps from frame to frame.
pub(super) fn keeps(device: &ID3D12Device) -> windows::core::Result<ID3D12Resource> {
    if !by_need() {
        return counted(device, KEEPS, SKY_BYTES + lamppics::room());
    }
    // (The flat fill keeps nothing: the least a view of it may stand on.)
    if simple::flat::on() {
        return counted(device, KEEPS, 65_536);
    }
    static ONE: Mutex<Option<ID3D12Resource>> = Mutex::new(None);
    let mut one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(have) = one.as_ref() {
        return Ok(have.clone());
    }
    let made = counted(device, KEEPS, SKY_BYTES + lamppics::room())?;
    *one = Some(made.clone());
    Ok(made)
}

/// Asks answered without a try after one that failed.
const PAUSE: u32 = 600;

/// A buffer made larger when more is asked of it; those before it are kept.
struct Sized<T> {
    kept: Vec<(u64, T)>,
    pause: u32,
    /// Tries that failed since one went well.
    failed: u32,
}

impl<T: Clone> Sized<T> {
    const fn new() -> Sized<T> {
        Sized { kept: Vec::new(), pause: 0, failed: 0 }
    }

    fn holds(&self, bytes: u64) -> bool {
        self.kept.last().is_some_and(|k| k.0 >= bytes)
    }

    /// One of at least `bytes`, made in steps of `step`. After a failure it is not tried again for a while, unless `now`.
    fn of(&mut self, bytes: u64, step: u64, now: bool, make: impl FnOnce(u64) -> Option<T>) -> Option<T> {
        if !self.holds(bytes) {
            if self.pause > 0 && !now {
                self.pause -= 1;
                return None;
            }
            let bytes = bytes.next_multiple_of(step);
            let Some(made) = make(bytes) else {
                self.pause = PAUSE;
                self.failed = self.failed.wrapping_add(1);
                return None;
            };
            self.pause = 0;
            self.failed = 0;
            self.kept.push((bytes, made));
        }
        self.kept.last().map(|k| k.1.clone())
    }
}

static WORDS: Mutex<Sized<ID3D12Resource>> = Mutex::new(Sized::new());
static LEAVES: Mutex<Sized<ID3D12Resource>> = Mutex::new(Sized::new());

fn sized(device: &ID3D12Device, place: &Mutex<Sized<ID3D12Resource>>, what: usize, bytes: u64, step: u64, now: bool) -> Option<ID3D12Resource> {
    let mut place = place.lock().unwrap_or_else(|e| e.into_inner());
    let failed = place.failed;
    place.of(bytes, step, now, |bytes| {
        counted(device, what, bytes)
            .inspect(|_| tracing::info!(what = WHAT[what], kb = bytes >> 10, "screen probes: a buffer of the light made (LARP_LIGHT_BUFFERS)"))
            .map_err(|e| {
                if tells(failed) {
                    tracing::warn!(error = %e, what = WHAT[what], kb = bytes >> 10, failed_before = failed, "screen probes: a buffer of the light could not be made (LARP_LIGHT_BUFFERS); said the first time and every tenth");
                }
            })
            .ok()
    })
}

/// The filter's words: 8 bytes for each of a probe's 64 texels.
fn words_bytes(probes: u64) -> u64 {
    probes * 64 * 8
}
const WORDS_STEP: u64 = 1 << 20;
const LEAVES_STEP: u64 = 1 << 18;

pub(super) fn filter(device: &ID3D12Device, probes: u64, now: bool) -> Option<ID3D12Resource> {
    (probes <= FILTER_MOST).then(|| sized(device, &WORDS, FILTERS, words_bytes(probes), WORDS_STEP, now)).flatten()
}

/// The exits' for a picture whose exits take `bytes`.
pub(super) fn exits(device: &ID3D12Device, bytes: u64, now: bool) -> Option<ID3D12Resource> {
    (bytes <= EXITS_BYTES).then(|| sized(device, &LEAVES, EXIT, bytes, LEAVES_STEP, now)).flatten()
}

/// The exits' bytes of a picture: a word for 2 x 2 pixels.
pub(super) fn exits_bytes(width: u32, height: u32) -> u64 {
    u64::from(width.div_ceil(2)) * u64::from(height.div_ceil(2)) * 4
}

/// The last trace's picture and probes, under either light.
static PICTURE: Mutex<Option<(u32, u32, u64)>> = Mutex::new(None);

fn last() -> Option<(u32, u32, u64)> {
    *PICTURE.lock().unwrap_or_else(|e| e.into_inner())
}

/// Whether the normal light's buffers for the last trace's picture are there, or there is none it would have (no trace yet:
/// its first makes them).
pub(super) fn there() -> bool {
    let Some((w, h, probes)) = last() else { return true };
    let holds = |place: &Mutex<Sized<ID3D12Resource>>, bytes| place.lock().unwrap_or_else(|e| e.into_inner()).holds(bytes);
    (probes > FILTER_MOST || holds(&WORDS, words_bytes(probes))) && (exits_bytes(w, h) > EXITS_BYTES || holds(&LEAVES, exits_bytes(w, h)))
}

/// Makes them, at a choice of the normal light in play and off the title's threads: whether they are there.
pub(super) fn ahead(device: &ID3D12Device) -> bool {
    let Some((w, h, probes)) = last() else { return true };
    static FAILED: AtomicU32 = AtomicU32::new(0);
    if way() == Way::NeedFail {
        if !tells(FAILED.fetch_add(1, Relaxed)) {
            return false;
        }
        tracing::warn!("screen probes: the light's buffers are not made (LARP_LIGHT_BUFFERS=need-fail)");
        return false;
    }
    let began = std::time::Instant::now();
    // (Both are tried: what is there once is not made again.)
    let made = [probes > FILTER_MOST || filter(device, probes, true).is_some(), exits_bytes(w, h) > EXITS_BYTES || exits(device, exits_bytes(w, h), true).is_some()];
    let made = made == [true; 2];
    let failed = if made { FAILED.swap(0, Relaxed) } else { FAILED.fetch_add(1, Relaxed) };
    if made || tells(failed) {
        tracing::info!(made, ms = began.elapsed().as_secs_f32() * 1000.0, "screen probes: the normal light's buffers for a change in play (LARP_LIGHT_BUFFERS)");
    }
    made
}

/// A trace of this picture was recorded: kept for [`ahead`], and what the light's buffers hold said when it changed.
pub(super) fn traced(width: u32, height: u32, probes: u64) {
    *PICTURE.lock().unwrap_or_else(|e| e.into_inner()) = Some((width, height, probes));
    static SAID: Mutex<[u64; 3]> = Mutex::new([0; 3]);
    let held = HELD.each_ref().map(|h| h.load(Relaxed));
    if std::mem::replace(&mut *SAID.lock().unwrap_or_else(|e| e.into_inner()), held) != held {
        let mb = |b: u64| b as f32 / 1_048_576.0;
        tracing::info!(way = ?way(), light = ?crate::lighting::now(), width, height, probes, keeps_mb = mb(held[KEEPS]), filter_mb = mb(held[FILTERS]), exits_mb = mb(held[EXIT]), all_mb = mb(held.iter().sum()), "screen probes: the card memory of the light's buffers");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_lights_buffers_by_need_unless_both_are_asked_for() {
        for v in [None, Some(""), Some(" Need "), Some("1")] {
            assert_eq!(way_of(v), Way::Need, "{v:?}");
        }
        for v in [" Both ", "0", "off"] {
            assert_eq!(way_of(Some(v)), Way::Both, "{v:?}");
        }
        assert_eq!(way_of(Some("need-fail")), Way::NeedFail);
    }

    #[test]
    fn a_buffer_that_cannot_be_made_is_told_of_the_first_time_and_every_tenth() {
        let mut place = Sized::<u8>::new();
        let mut told = Vec::new();
        for n in 0..21 {
            if tells(place.failed) {
                told.push(n);
            }
            assert_eq!(place.of(1, 1, true, |_| None), None);
        }
        assert_eq!(told, [0, 10, 20]);
        assert_eq!(place.of(1, 1, true, |_| Some(7)), Some(7));
        assert!(tells(place.failed), "after one that went well it is told again");
    }

    /// On the software adapter: a fault in the page behind one of them is told with its name.
    #[test]
    fn the_report_tells_the_small_buffers_apart() {
        if !crate::host::faults_on() {
            println!("page faults are not reported: nothing noted");
            return;
        }
        let _one = crate::softdevice::one();
        use windows::Win32::Graphics::{Direct3D::D3D_FEATURE_LEVEL_12_0, Dxgi::*};
        // SAFETY: plain calls of the system's own D3D12, on its software adapter.
        let device = unsafe {
            let factory: IDXGIFactory4 = CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)).expect("DXGI");
            let adapter: IDXGIAdapter = factory.EnumWarpAdapter().expect("the software adapter");
            let mut device: Option<ID3D12Device> = None;
            D3D12CreateDevice(&adapter, D3D_FEATURE_LEVEL_12_0, &mut device).expect("a device on it");
            device.expect("a device")
        };
        let pass = Pass::with(&device, None).expect("the probes' pass");
        for (made, what) in [(&pass.spare, "spare for views a pass leaves out"), (&pass.trace.args, "the trace's dispatches")] {
            // SAFETY: plain queries of a live buffer.
            let (at, bytes) = unsafe { (made.GetGPUVirtualAddress(), made.GetDesc().Width) };
            let name = format!("our light ({:?}): {what}", crate::lighting::now());
            assert_eq!(crate::bufferbook::name_of(made), name);
            let said = crate::bufferbook::near_waiting(at + bytes.next_multiple_of(if bytes > 0x8000 { 0x40000 } else { 0x1000 }));
            assert!(said.contains(&format!("nearest alive buffer below: \"{name}\" {at:#x}+{bytes:#x}")), "{said}");
        }
    }

    /// A smaller picture takes the buffer that is there; a larger one gets a new one and the old stays; after a failure
    /// a while goes by before the next try, but not at a choice of the player's.
    #[test]
    fn a_buffer_grows_and_none_is_given_back() {
        let one = |n: u64| Some(std::sync::Arc::new(n));
        let mut s = Sized::new();
        let first = s.of(100, 64, false, one).unwrap();
        assert_eq!(*first, 128);
        assert_eq!(*s.of(128, 64, false, |_| unreachable!()).unwrap(), 128);
        assert_eq!(*s.of(129, 64, false, one).unwrap(), 192);
        assert!(s.kept.len() == 2 && std::sync::Arc::strong_count(&first) == 2);
        assert!(s.of(500, 64, false, |_| None).is_none());
        for _ in 0..PAUSE {
            assert!(s.of(500, 64, false, |_| unreachable!()).is_none());
        }
        assert!(s.of(500, 64, false, |_| None).is_none());
        // What fits is had all the while.
        assert_eq!(*s.of(192, 64, false, |_| unreachable!()).unwrap(), 192);
        assert_eq!(*s.of(500, 64, true, one).unwrap(), 512);
    }

    /// On the software device: what a change in play makes ahead is what the trace then takes, and the reflections' view of
    /// the exits ends with the buffer.
    #[test]
    fn what_is_made_ahead_is_what_the_trace_takes() {
        let _one = crate::softdevice::one();
        let card = super::super::worldcache::tests::Card::software();
        assert!(there(), "no trace yet");
        for (w, h, probes, kb) in [(1280u32, 720u32, 3680u64, [1024u64, 2048]), (1920, 1072, 8160, [2048, 4096])] {
            traced(w, h, probes);
            assert!(!there() && ahead(&card.device) && there());
            let (e, f) = (exits(&card.device, exits_bytes(w, h), false).unwrap(), filter(&card.device, probes, false).unwrap());
            // SAFETY: plain queries of live buffers.
            assert_eq!(unsafe { [e.GetDesc().Width >> 10, f.GetDesc().Width >> 10] }, kb);
            // SAFETY: the description is a buffer's.
            let words = unsafe { crate::ambient::exits_read(Some(&e)).Anonymous.Buffer.NumElements };
            assert_eq!(u64::from(words) * 4, kb[0] << 10);
        }
        traced(1280, 720, 3680);
        assert!(there(), "a smaller picture has them");
    }

    /// The steps leave room for every probe and every cell of each picture, and the sizes are the ones reported.
    #[test]
    fn the_sizes_follow_the_picture() {
        for (w, h) in [(432, 240), (1280, 720), (1920, 1072), (2560, 1440), (3440, 1440), (3840, 2160), (3840, 2176)] {
            assert_eq!(exits_bytes(w, h), u64::from(w.div_ceil(2) * h.div_ceil(2)) * 4);
            assert!(exits_bytes(w, h) <= EXITS_BYTES);
            for (tile, sets) in GRIDS {
                let probes = u64::from(w.div_ceil(tile) * h.div_ceil(tile) * sets);
                assert!(probes <= FILTER_MOST, "{w} x {h}");
            }
        }
        assert_eq!(exits_bytes(1920, 1072).next_multiple_of(LEAVES_STEP), 2 << 20);
        assert_eq!(words_bytes(8160).next_multiple_of(WORDS_STEP), 4 << 20);
        assert_eq!(words_bytes(32_160).next_multiple_of(WORDS_STEP), 16 << 20);
    }
}
