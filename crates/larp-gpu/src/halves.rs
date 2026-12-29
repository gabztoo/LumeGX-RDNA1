//! Buffer views a translated program moves 16-bit halves through as
//! unsigned integers (`larp_shader::emit::HostShader::half_views`).
//! The translation reads and writes such a view
//! through an unsigned handle, which an unsigned 16-bit view (the title's
//! `R16G16B16A16_UINT` and `R16_UINT` buffers) carries as it is. A 16-bit
//! float or signed buffer view at such a place is shown to the program as
//! the unsigned format of the same layout ([`twin`], made in a single slot
//! of the stage's list by `crate::draw`, `table_lists`); the title's own
//! slot keeps the title's format for the programs that read it as floats.

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use crate::descriptor::View;

/// D3D12's buffer dimension, in a view description's second word (shader
/// resource and unordered access alike) and in a resource description's
/// first.
const BUFFER: u32 = 1;

/// The format of `view` if it is a typed buffer view.
fn buffer_format(view: &View) -> Option<u32> {
    match view {
        View::Shader(_, Some(desc)) | View::Unordered(_, _, Some(desc)) if desc[1] == BUFFER => {
            Some(desc[0])
        }
        View::Placed(_, resource, desc) if resource[0] == BUFFER && desc[1] == BUFFER => Some(desc[0]),
        _ => None,
    }
    .filter(|&f| f != 0)
}

/// The unsigned integer format with the layout of a 16-bit float or signed
/// integer format of one, two or four channels.
fn unsigned_twin(format: u32) -> Option<u32> {
    match format {
        // R16G16B16A16_FLOAT and _SINT: R16G16B16A16_UINT.
        10 | 14 => Some(12),
        // R16G16_FLOAT and _SINT: R16G16_UINT.
        34 | 38 => Some(36),
        // R16_FLOAT and _SINT: R16_UINT.
        54 | 59 => Some(57),
        _ => None,
    }
}

/// The 16-bit unsigned formats, which carry the integers as they are.
const UNSIGNED: [u32; 3] = [12, 36, 57];

/// `view` as a program that moves halves through it is shown it: a buffer
/// view in a 16-bit float or signed format, in the unsigned format of the
/// same layout (the same elements, every 16-bit pattern read and stored as
/// it is). `None` for every other view.
pub(crate) fn twin(view: &View) -> Option<View> {
    let unsigned = unsigned_twin(buffer_format(view)?)?;
    let mut view = view.clone();
    match &mut view {
        View::Shader(_, Some(desc)) | View::Unordered(_, _, Some(desc)) => desc[0] = unsigned,
        View::Placed(_, _, desc) => desc[0] = unsigned,
        _ => return None,
    }
    Some(view)
}

/// `view`, of elements of three dwords, as a program that reads it a dword at a time is shown it
/// (`larp_shader::emit::BY_DWORDS`): the same bytes in elements of one dword. `None` for any
/// other view, said once: the program has no use for it. An empty one ([`empty`]) stays as it is:
/// it reads zeros either way.
pub(crate) fn dwords(view: Option<&View>) -> Option<View> {
    add(N::Looked, 1);
    let mut view = view.filter(|v| !empty(v))?.clone();
    let desc: &mut [u32] = match &mut view {
        View::Shader(_, Some(desc)) if desc[1] == BUFFER => desc,
        View::Placed(false, resource, desc) if resource[0] == BUFFER && desc[1] == BUFFER => desc,
        _ => {
            by_dwords_once(0);
            return None;
        }
    };
    // R32G32B32_TYPELESS, _FLOAT, _UINT and _SINT: R32_FLOAT, whose bits the drivers pass.
    if !(5..=8).contains(&crate::resource::pc_format(desc[0])) {
        by_dwords_once(desc[0]);
        return None;
    }
    let first = (u64::from(desc[4]) | u64::from(desc[5]) << 32).checked_mul(3)?;
    desc[0] = 41;
    (desc[4], desc[5]) = (first as u32, (first >> 32) as u32);
    desc[6] = desc[6].checked_mul(3)?;
    static SHOWN: std::sync::Once = std::sync::Once::new();
    SHOWN.call_once(|| tracing::info!("LARP_BOX_DWORDS: the boxes of the interiors' shadow tiles are read a dword at a time"));
    Some(view)
}

/// Whether `view` is of no resource or no memory, or a buffer view of no elements.
fn empty(view: &View) -> bool {
    match view {
        View::Shader(0, _) => true,
        View::Shader(_, Some(desc)) => desc[1] == BUFFER && desc[6] == 0,
        View::Placed(_, _, desc) => (desc[10], desc[11]) == (0, 0) || desc[1] == BUFFER && desc[6] == 0,
        _ => false,
    }
}

/// Said once: the view a program reads by dwords is not one of three (`format` 0: no typed buffer).
fn by_dwords_once(format: u32) {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        tracing::warn!(format, "LARP_BOX_DWORDS: a view read by dwords is not of elements of three: what the program reads there is wrong, turn the switch off");
    });
}

/// What a half place's view is, counted by [`looked`]: a 16-bit unsigned
/// view (used as it is), a view with an unsigned twin, or another view
/// (none at the place, or not a typed buffer view, or of another format:
/// the integers move unconverted, where the console would convert them).
pub(crate) fn looked(view: Option<&View>) -> Option<View> {
    add(N::Looked, 1);
    let format = view.and_then(buffer_format);
    #[cfg(feature = "diagnostics")]
    FORMATS[format.map_or(0, |f| f.min(255)) as usize].fetch_add(1, Relaxed);
    match format {
        Some(f) if UNSIGNED.contains(&f) => None,
        Some(f) => {
            let twin = view.and_then(twin);
            if twin.is_none() {
                add(N::Unhandled, 1);
                once(f);
            }
            twin
        }
        None => {
            if view.is_some() {
                add(N::Unhandled, 1);
                once(0);
            }
            None
        }
    }
}

/// Said once: a program moves halves through a view the integers do not
/// serve as the console's conversion would (`format` 0: not a typed buffer
/// view).
fn once(format: u32) {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        tracing::warn!(
            format,
            "16-bit halves: a program moves them as unsigned integers through a view that is no 16-bit float, signed \
             or unsigned buffer view (format 0: not a typed buffer view): they are read and written unconverted, \
             where the console converts them by the view's format"
        );
    });
}

/// A translation that moves halves through table places: said once per
/// program, and counted.
pub(crate) fn translated(hash: &str, stage: &str, host: &larp_shader::emit::HostShader) {
    if host.half_views.is_empty() {
        return;
    }
    add(N::Programs, 1);
    add(N::Places, host.half_views.len() as u64);
    add(N::Accesses, u64::from(host.half_accesses));
    tracing::debug!(
        stage,
        hash,
        places = ?host.half_views,
        accesses = host.half_accesses,
        "16-bit halves: the shader moves them through table views as unsigned integers (places: root parameter, \
         dword)"
    );
}

/// Counts: since the start unless said.
#[derive(Clone, Copy)]
pub(crate) enum N {
    /// Programs translated that name half places, their places, their
    /// accesses lowered as unsigned integers.
    Programs,
    Places,
    Accesses,
    /// Per frame: stage binds of such programs, half places looked at,
    /// unsigned twins made, lists made afresh for them (not kept for other
    /// stages).
    Binds,
    Looked,
    Twins,
    Fresh,
    /// Half places whose view no integer handle serves exactly.
    Unhandled,
}
const COUNTS: usize = 8;
static COUNT: [AtomicU64; COUNTS] = [const { AtomicU64::new(0) }; COUNTS];

pub(crate) fn add(n: N, by: u64) {
    COUNT[n as usize].fetch_add(by, Relaxed);
}

/// Half places looked at, by the format of their view (0: none, or not a
/// typed buffer view; 255: 255 and above), since the start.
#[cfg(feature = "diagnostics")]
static FORMATS: [AtomicU64; 256] = [const { AtomicU64::new(0) }; 256];

/// The diagnostics report's line.
#[cfg(feature = "diagnostics")]
pub(crate) fn report(frames: f64) {
    let at = |n: N| COUNT[n as usize].load(Relaxed);
    let per_frame = |n: N| COUNT[n as usize].swap(0, Relaxed) as f64 / frames.max(1.0);
    let formats: Vec<String> = FORMATS
        .iter()
        .enumerate()
        .filter_map(|(f, n)| {
            let n = n.load(Relaxed);
            (n > 0).then(|| format!("{f}: {n}"))
        })
        .collect();
    tracing::debug!(
        "  halves through 16-bit views: programs naming half places {} ({} places, {} accesses as unsigned integers); \
         per frame: binds {:.1}, places looked at {:.1}, unsigned twins made {:.1}, lists made afresh {:.1}; views at \
         half places by format since the start (0: none or not a typed buffer view): {}; not served exactly {}",
        at(N::Programs),
        at(N::Places),
        at(N::Accesses),
        per_frame(N::Binds),
        per_frame(N::Looked),
        per_frame(N::Twins),
        per_frame(N::Fresh),
        if formats.is_empty() { "none".into() } else { formats.join(", ") },
        at(N::Unhandled),
    );
}

#[cfg(test)]
mod dwords_tests {
    use super::*;

    /// The view by dwords shows the same bytes, whatever its first element; others have none.
    #[test]
    fn a_view_by_dwords_shows_the_same_bytes() {
        let view = |format: u32, first: u64, count: u32| {
            let mut desc = [0u32; 16];
            (desc[0], desc[1]) = (format, BUFFER);
            (desc[4], desc[5], desc[6]) = (first as u32, (first >> 32) as u32, count);
            desc[10] = 0x1000;
            let mut resource = [0u32; 14];
            resource[0] = BUFFER;
            View::Placed(false, resource, desc)
        };
        for (first, count) in [(0, 1), (7, 200), (0x6000_0000, 3)] {
            for format in 5..=8 {
                let Some(View::Placed(false, _, desc)) = dwords(Some(&view(format, first, count))) else { panic!("{format}") };
                let start = u64::from(desc[4]) | u64::from(desc[5]) << 32;
                assert_eq!((desc[0], start * 4, desc[6] * 4), (41, first * 12, count * 12));
            }
        }
        for format in [0, 2, 10, 42] {
            assert!(dwords(Some(&view(format, 0, 4))).is_none());
        }
        assert!(dwords(None).is_none());
        // Empty ones, whatever their format: no view of ours, and nothing to warn of.
        let mut nowhere = view(6, 0, 4);
        if let View::Placed(_, _, desc) = &mut nowhere {
            desc[10] = 0;
        }
        for v in [View::Shader(0, None), View::Shader(0, Some([6, BUFFER, 0, 0, 0, 0, 4, 0, 0, 0])), view(2, 0, 0), view(6, 0, 0), nowhere] {
            assert!(empty(&v) && dwords(Some(&v)).is_none());
        }
        assert!(!empty(&view(2, 0, 4)) && !empty(&view(6, 0, 4)));
    }
}
