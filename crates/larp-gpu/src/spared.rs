//! Card work of the title's left out where nothing reads what it would write, behind a switch that
//! is on unless turned off.
//!
//! `LARP_CURVE_ONCE` (`0`: off): the table of the tone curve (`postfx_aces:CS_BakeACESWithGamutCompressLUT_
//! QuasiLogShaper`, 64x64x64, 0.06 to 0.09 ms a frame on an RX 5700 XT) is baked every frame from
//! two small buffers the CPU wrote, and depends on nothing else. A bake is left out where the same
//! texture was baked from the same bytes [`BAKES_BEFORE`] times in a row, so lists recorded but not
//! run yet, or never run, cannot leave it unwritten; and one bake in [`SPARED_IN_A_ROW`] is made
//! anyway, so what else might write the table (nothing seen does) is put right within seconds. The
//! title's barriers around the bake stay.

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex, OnceLock, Weak};

use crate::descriptor::View;
use crate::object::This;
use crate::resource::HostTexture;

type Views = [(&'static str, u8, u32, View)];

/// The program that bakes the tone curve's table.
pub(crate) const BAKE: &str = "c381deaed1adb29e";
/// The bytes it reads of its settings (376 bytes) and of its constants (48): the rest is padding
/// the title leaves as its stack had it.
const SETTINGS_READ: [(usize, usize); 6] =
    [(0x0, 0xc), (0x28, 0x34), (0x50, 0x5c), (0x60, 0x70), (0xc4, 0x114), (0x11c, 0x170)];
const CONSTANTS_READ: [(usize, usize); 2] = [(0x0, 0x4), (0x10, 0x2c)];
/// Bakes from the same bytes before one is left out.
const BAKES_BEFORE: u32 = 8;
/// Bakes left out in a row before one is made anyway.
const SPARED_IN_A_ROW: u32 = 120;

/// Bakes made and left out since the last window line.
static COUNTS: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

fn curve_once() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| crate::perf_flags::speed_on("LARP_CURVE_ONCE"))
}

/// Whether a dispatch of `hash` bakes the table, with the switch on.
pub(crate) fn bakes(hash: &str) -> bool {
    curve_once() && hash == BAKE
}

/// What the table was baked from last.
struct Kept {
    /// The texture, held weakly: its address is not another's while this is here.
    table: Weak<HostTexture>,
    bakes: Bakes,
}

/// The inputs of the last bakes of one table, and how many had them.
#[derive(Default)]
struct Bakes {
    inputs: Vec<u8>,
    groups: [u32; 3],
    same: u32,
    spared: u32,
}

impl Bakes {
    /// A bake from `inputs` comes: whether it can be left out.
    fn spare(&mut self, inputs: Vec<u8>, groups: [u32; 3]) -> bool {
        if self.same == 0 || self.inputs != inputs || self.groups != groups {
            *self = Bakes { inputs, groups, same: 1, spared: 0 };
            return false;
        }
        if self.same < BAKES_BEFORE {
            self.same += 1;
            return false;
        }
        if self.spared >= SPARED_IN_A_ROW {
            self.spared = 0;
            return false;
        }
        self.spared += 1;
        true
    }
}

/// The parts `read` of `bytes`, one behind the other; none where `bytes` is shorter.
fn parts(bytes: &[u8], read: &[(usize, usize)], into: &mut Vec<u8>) -> Option<()> {
    for &(from, to) in read {
        into.extend_from_slice(bytes.get(from..to)?);
    }
    Some(())
}

fn bytes_of(view: &View, len: usize) -> Option<Vec<u8>> {
    let (at, size) = match view {
        View::Constant(at, size) => (*at, u64::from(*size)),
        view => crate::descriptor::host::buffer_range(view)?,
    };
    if at == 0 || size < len as u64 {
        return None;
    }
    let mut bytes = vec![0; len];
    crate::host::read_title(at as *const u8, &mut bytes).then_some(bytes)
}

fn texture_of(view: &View) -> Option<Arc<HostTexture>> {
    match view {
        View::Unordered(r, _, _) if crate::resource::buffer_bytes(*r as This).is_none() => {
            crate::resource::host_copy_made(*r as This)
        }
        _ => None,
    }
}

/// A bake with the views `views` and `groups` groups is about to be recorded: whether the table
/// already holds what it would write.
pub(crate) fn baked(views: &Views, groups: [u32; 3]) -> bool {
    static KEPT: Mutex<Option<Kept>> = Mutex::new(None);
    let of = |entry| views.iter().find(|v| v.1 == 1 && v.2 == entry).map(|v| &v.3);
    let found = (|| {
        let table = texture_of(of(1)?)?;
        let mut inputs = Vec::new();
        parts(&bytes_of(of(0)?, 0x178)?, &SETTINGS_READ, &mut inputs)?;
        parts(&bytes_of(of(2)?, 0x30)?, &CONSTANTS_READ, &mut inputs)?;
        Some((table, inputs))
    })();
    let mut kept = KEPT.lock().unwrap_or_else(|e| e.into_inner());
    let spared = match found {
        None => {
            *kept = None;
            false
        }
        Some((table, inputs)) => {
            if !kept.as_ref().is_some_and(|k| std::ptr::eq(k.table.as_ptr(), Arc::as_ptr(&table))) {
                *kept = Some(Kept { table: Arc::downgrade(&table), bakes: Bakes::default() });
            }
            kept.as_mut().is_some_and(|k| k.bakes.spare(inputs, groups))
        }
    };
    COUNTS[usize::from(spared)].fetch_add(1, Relaxed);
    spared
}

/// The window's line, with the switch on.
pub(crate) fn window(frames: f64) {
    if !curve_once() {
        return;
    }
    let [made, spared] = [0, 1].map(|i| COUNTS[i].swap(0, Relaxed) as f64 / frames.max(1.0));
    tracing::info!("work left out per frame: tone curve tables {made:.2} baked, {spared:.2} left out (LARP_CURVE_ONCE=1)");
}

#[cfg(test)]
mod tests {
    use super::*;

    fn inputs(settings: &[u8], constants: &[u8]) -> Vec<u8> {
        let mut all = Vec::new();
        parts(settings, &SETTINGS_READ, &mut all).unwrap();
        parts(constants, &CONSTANTS_READ, &mut all).unwrap();
        all
    }

    #[test]
    fn a_table_is_baked_eight_times_then_once_in_a_while() {
        let mut b = Bakes::default();
        for _ in 0..BAKES_BEFORE {
            assert!(!b.spare(vec![1], [4, 4, 64]));
        }
        for _ in 0..3 {
            for _ in 0..SPARED_IN_A_ROW {
                assert!(b.spare(vec![1], [4, 4, 64]));
            }
            assert!(!b.spare(vec![1], [4, 4, 64]), "one is made anyway");
        }
    }

    #[test]
    fn a_change_of_input_bakes_at_once_and_starts_over() {
        let mut b = Bakes::default();
        for _ in 0..20 {
            b.spare(vec![1], [4, 4, 64]);
        }
        assert!(b.spare(vec![1], [4, 4, 64]));
        for _ in 0..BAKES_BEFORE {
            assert!(!b.spare(vec![2], [4, 4, 64]));
        }
        assert!(b.spare(vec![2], [4, 4, 64]));
        assert!(!b.spare(vec![2], [4, 4, 32]), "another size");
        // Back to the first inputs: the table does not hold them any more.
        assert!(!b.spare(vec![1], [4, 4, 64]));
    }

    /// Every byte the program reads counts, no other does.
    #[test]
    fn only_what_the_program_reads_is_compared() {
        let (settings, constants) = (vec![0u8; 0x178], vec![0u8; 0x30]);
        let base = inputs(&settings, &constants);
        for (len, read, first) in [(0x178, &SETTINGS_READ[..], true), (0x30, &CONSTANTS_READ[..], false)] {
            for at in 0..len {
                let (mut s, mut c) = (settings.clone(), constants.clone());
                if first { s[at] = 1 } else { c[at] = 1 }
                let counts = read.iter().any(|&(from, to)| (from..to).contains(&at));
                assert_eq!(inputs(&s, &c) != base, counts, "{at:#x}");
            }
        }
        assert!(parts(&settings[..0x100], &SETTINGS_READ, &mut Vec::new()).is_none());
    }

    /// The switch is on unless turned off.
    #[test]
    fn it_is_on_by_default() {
        if std::env::var_os("LARP_CURVE_ONCE").is_none() {
            assert!(bakes(BAKE));
        }
    }
}
