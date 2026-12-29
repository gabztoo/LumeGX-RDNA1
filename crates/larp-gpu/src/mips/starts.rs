//! The first bytes of a loaded texture's memory, kept from its place on.
//!
//! The title reads rows of numbers out of the first texture of some models (`apps/larp` `mips.rs`
//! `rows_from_memory`), in a job of its update, the first time such a model is looked at. It reads
//! them where the texture's memory begins. That memory is given back at the end of the place, so the
//! bytes had to come from the card: a copy, and a wait until the card had done all it was given
//! before. The update stood for that long, and with it the frame.
//!
//! How many bytes are read follows from the width alone ([`bytes_of`]), four for each texel of the
//! width at most, so they are kept for every loaded texture wide enough to be read, [`MOST`] bytes in
//! all. Past that a texture is read back from the card as before.
//!
//! `LARP_TEXTURE_STARTS=0`: nothing is kept, and the card is asked as before.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use super::{Mips, record};

fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| larp_core::switch::on_or("LARP_TEXTURE_STARTS", true))
}

/// How many bytes the title reads from the start of a texture `width` wide: `width >> (8 - s)` rows
/// of `0x100 >> s` numbers of four bytes, `s` the width's last three bits. 0: it passes it over.
fn bytes_of(width: u32) -> usize {
    let s = width & 7;
    4 * (width >> (8 - s)) as usize * (0x100usize >> s)
}

/// The most kept for all textures together: 16,000 of 1,024 texels.
const MOST: u64 = 64 << 20;
/// What is kept now, and the most there was.
static HELD: AtomicU64 = AtomicU64::new(0);
static HELD_MOST: AtomicU64 = AtomicU64::new(0);

/// The bytes kept of one texture. They leave the count they are in when they go.
#[derive(Default)]
pub(super) struct Start(Option<(Box<[u8]>, &'static AtomicU64)>);

impl Start {
    /// `bytes`, counted in `held`; nothing where that would be more than `most`.
    fn keep(bytes: &[u8], held: &'static AtomicU64, most: u64) -> Start {
        let len = bytes.len() as u64;
        if len == 0 {
            return Start(None);
        }
        if held.fetch_add(len, Relaxed) + len > most {
            held.fetch_sub(len, Relaxed);
            return Start(None);
        }
        Start(Some((bytes.into(), held)))
    }

    fn bytes(&self) -> &[u8] {
        self.0.as_ref().map_or(&[], |s| &s.0)
    }
}

impl Drop for Start {
    fn drop(&mut self) {
        if let Some((bytes, held)) = self.0.take() {
            held.fetch_sub(bytes.len() as u64, Relaxed);
        }
    }
}

/// What to keep of `bytes`, the memory of a loaded texture `width` wide.
pub(super) fn of(width: u32, bytes: &[u8]) -> Start {
    if !on() {
        return Start::default();
    }
    let start = Start::keep(&bytes[..bytes_of(width).min(bytes.len())], &HELD, MOST);
    HELD_MOST.fetch_max(HELD.load(Relaxed), Relaxed);
    start
}

/// The first `len` bytes of loaded handle `handle`, if so many are kept. None too for one that ever had
/// a resource object, though it be gone: the title's lists may have written the texture through it.
pub(super) fn kept(m: &mut Mips, handle: u64, len: usize) -> Option<Vec<u8>> {
    let loading = record(m, handle).ok()?.loaded.as_ref()?;
    let bytes = loading.start.bytes().get(..len)?.to_vec();
    if loading.had_object || len == 0 {
        return None;
    }
    ANSWERED.fetch_add(1, Relaxed);
    Some(bytes)
}

/// Since the start: textures' starts answered from the kept bytes; those the card was asked for, the
/// microseconds waited for them together and the longest.
static ANSWERED: AtomicU64 = AtomicU64::new(0);
static ASKED: AtomicU64 = AtomicU64::new(0);
static WAITED_US: AtomicU64 = AtomicU64::new(0);
static LONGEST_US: AtomicU64 = AtomicU64::new(0);

/// The time a start is asked from the card, counted where it ends.
pub(super) struct Waited(std::time::Instant);

impl Waited {
    pub(super) fn begins() -> Waited {
        Waited(std::time::Instant::now())
    }
}

impl Drop for Waited {
    fn drop(&mut self) {
        let us = self.0.elapsed().as_micros() as u64;
        ASKED.fetch_add(1, Relaxed);
        WAITED_US.fetch_add(us, Relaxed);
        LONGEST_US.fetch_max(us, Relaxed);
    }
}

/// The counts, when they moved since the last line.
pub(super) fn line() {
    static SAID: AtomicU64 = AtomicU64::new(0);
    let (answered, asked) = (ANSWERED.load(Relaxed), ASKED.load(Relaxed));
    if SAID.swap(answered + asked, Relaxed) != answered + asked {
        tracing::info!(
            "rows the game reads from the start of a texture (LARP_TEXTURE_STARTS), since the start: {answered} from the bytes \
             kept, {asked} read back from the card, waited for {} ms together, {} ms at most; {} KB kept now, {} KB at most (of {} KB)",
            WAITED_US.load(Relaxed) / 1000,
            LONGEST_US.load(Relaxed) / 1000,
            HELD.load(Relaxed) >> 10,
            HELD_MOST.load(Relaxed) >> 10,
            MOST >> 10
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn as_many_bytes_as_the_title_reads() {
        // A power of two from 256 on: rows of 256 numbers.
        assert_eq!(bytes_of(256), 4 * 256);
        assert_eq!(bytes_of(2048), 4 * 8 * 256);
        // The last three bits make the rows shorter and more.
        assert_eq!(bytes_of(0x81), 4 * 128);
        assert_eq!(bytes_of(0x43), 4 * 2 * 32);
        // Too narrow for one row.
        assert_eq!(bytes_of(128), 0);
        assert_eq!(bytes_of(4), 0);
        for width in 0..=16384 {
            assert!(bytes_of(width) <= 4 * width as usize, "{width}");
        }
    }

    #[test]
    fn what_is_kept_is_the_start_of_the_memory() {
        let bytes: Vec<u8> = (0..5000u32).map(|i| (i % 251) as u8).collect();
        assert_eq!(of(512, &bytes).bytes(), &bytes[..2048]);
        assert_eq!(of(4096, &bytes).bytes(), &bytes[..], "no more than there is");
        assert!(of(64, &bytes).bytes().is_empty());
    }

    /// No more than the most in all; what goes makes room again.
    #[test]
    fn all_together_have_a_bound() {
        static HELD: AtomicU64 = AtomicU64::new(0);
        let keep = |n: usize| Start::keep(&vec![7; n], &HELD, 1000);
        let (a, b) = (keep(600), keep(400));
        assert_eq!((a.bytes().len(), b.bytes().len(), HELD.load(Relaxed)), (600, 400, 1000));
        assert!(keep(1).bytes().is_empty());
        assert_eq!(HELD.load(Relaxed), 1000);
        drop(a);
        assert_eq!((keep(601).bytes().len(), keep(600).bytes().len()), (0, 600));
        drop(b);
        assert_eq!(HELD.load(Relaxed), 0);
    }

    /// From the handle: as many as are kept and no more. Nothing once the texture had an object, which a
    /// list may have written it through, also when that object is released; nothing when it is gone.
    /// The rest is asked from the card.
    #[test]
    fn a_start_is_answered_while_the_texture_is_as_it_was_placed() {
        let bytes: Vec<u8> = (0..4096u32).map(|i| (i % 253) as u8).collect();
        let desc = [0; 14];
        let loading = super::super::Loading {
            field: true,
            told: true,
            objects: 0,
            unsent: None,
            sent: true,
            had_object: false,
            owed: false,
            start: of(512, &bytes),
        };
        let mut m = Mips::default();
        let handle = super::super::insert(
            &mut m,
            super::super::Record {
                range: super::super::Range {
                    kind: super::super::Kind::Whole,
                    texinfo: 0x1000,
                    class: 0,
                    desc,
                    first: 0,
                    size: 4096,
                    cpu_read: false,
                    shifted: false,
                    content: None,
                },
                key: crate::resource::placed_desc_key(&desc),
                shown: None,
                shown_name: None,
                shown_whole: false,
                shown_hashes: None,
                target: 0,
                changes: Default::default(),
                next_change: 0,
                cpu_slices: Default::default(),
                cpu_image: None,
                loaded: Some(Box::new(loading)),
            },
        );
        assert_eq!(kept(&mut m, handle, 2048).as_deref(), Some(&bytes[..2048]));
        assert_eq!(kept(&mut m, handle, 1024).as_deref(), Some(&bytes[..1024]));
        assert_eq!(kept(&mut m, handle, 2049), None);
        // As `object_asked` and `object_gone` leave it.
        let of = |m: &mut Mips, objects| {
            let l = record(m, handle).ok().unwrap().loaded.as_mut().unwrap();
            (l.objects, l.had_object) = (objects, true);
        };
        of(&mut m, 1);
        assert_eq!(kept(&mut m, handle, 1024), None);
        of(&mut m, 0);
        assert_eq!(kept(&mut m, handle, 1024), None, "the object is gone, what was written is not");
        super::super::free(&mut m, handle);
        assert_eq!(kept(&mut m, handle, 1024), None);
    }
}
