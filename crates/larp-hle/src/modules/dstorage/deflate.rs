//! zlib streams unpacked in one call by libdeflate (`LARP_LIBDEFLATE`): a request has its whole
//! stream in memory and says how large the result is, which is all it needs. Anything it does not
//! take (damaged or cut short, more bytes than there is room for, no memory for its tables) is
//! `None`, and the stream goes to zlib-rs from the start, whose word on it counts.
//!
//! In one case it takes what zlib-rs refuses: a code table with a single code, whose unused half is
//! no error to it. The checksum has to be right there too, so the bytes are the ones that were packed.

use std::cell::RefCell;
use std::ptr::NonNull;
use std::sync::OnceLock;

use libdeflate_sys as sys;

/// What holds where `LARP_LIBDEFLATE` is not set.
const DEFAULT: bool = true;

/// `LARP_LIBDEFLATE`: on; `0` leaves it all to zlib-rs.
pub(super) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = larp_core::switch::on_or("LARP_LIBDEFLATE", DEFAULT);
        if on {
            tracing::info!("dstorage: zlib data is unpacked by libdeflate (LARP_LIBDEFLATE=0 turns it off)");
        }
        on
    })
}

/// Its tables, some 11 KB, used again for each stream of a thread.
struct Decompressor(NonNull<sys::libdeflate_decompressor>);

impl Decompressor {
    fn new() -> Option<Decompressor> {
        // SAFETY: a plain allocation, null without memory.
        NonNull::new(unsafe { sys::libdeflate_alloc_decompressor() }).map(Decompressor)
    }
}

impl Drop for Decompressor {
    fn drop(&mut self) {
        // SAFETY: ours, made in `new`.
        unsafe { sys::libdeflate_free_decompressor(self.0.as_ptr()) }
    }
}

/// Unpacks the zlib stream at the start of `source` into `out`, its checksum looked at, and returns
/// the bytes it gave: fewer than `out` if the stream is shorter, and bytes behind the stream are
/// left alone, both as zlib-rs has it. After `None`, and behind the bytes given, `out` holds
/// anything.
pub(super) fn whole(source: &[u8], out: &mut [u8]) -> Option<usize> {
    thread_local! {
        static OWN: RefCell<Option<Decompressor>> = RefCell::new(Decompressor::new());
    }
    OWN.with_borrow_mut(|own| {
        let own = own.as_mut()?;
        let mut given = 0;
        // SAFETY: a decompressor of this thread's alone; it reads `source` and reads and writes
        // `out`, each within the length given.
        let result = unsafe {
            sys::libdeflate_zlib_decompress(
                own.0.as_ptr(),
                source.as_ptr().cast(),
                source.len(),
                out.as_mut_ptr().cast(),
                out.len(),
                &mut given,
            )
        };
        (result == sys::libdeflate_result_LIBDEFLATE_SUCCESS).then_some(given)
    })
}

#[cfg(test)]
mod tests {
    use super::super::inflate_into;
    use super::whole;

    /// Bytes of a kind each: none alike, words that come again, one value, all zero.
    fn samples() -> Vec<Vec<u8>> {
        let mut seed = 0x9e37_79b9_7f4a_7c15u64;
        let mut next = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        let mut all = vec![Vec::new(), vec![7]];
        for len in [15usize, 300, 4096, 65_536, 262_144 + 3] {
            all.push((0..len).map(|_| next() as u8).collect());
            let words: Vec<u64> = (0..37).map(|_| next()).collect();
            all.push((0..len / 8 + 1).flat_map(|_| words[next() as usize % words.len()].to_le_bytes()).take(len).collect());
            all.push((0..len).map(|i| (i / 900) as u8).collect());
            all.push(vec![0; len]);
        }
        all
    }

    fn packed(bytes: &[u8], level: i32) -> Vec<u8> {
        let mut to = vec![0; zlib_rs::compress_bound(bytes.len())];
        let (made, status) = zlib_rs::compress_slice(&mut to, bytes, zlib_rs::DeflateConfig::new(level));
        assert_eq!(status, zlib_rs::ReturnCode::Ok);
        made.to_vec()
    }

    /// What each gives for `stream` with room for `room` bytes; the bytes too where both take it.
    fn both(stream: &[u8], room: usize) -> (Option<usize>, Option<usize>) {
        let (mut a, mut b) = (vec![0xa5; room], vec![0xa5; room]);
        let (fast, usual) = (whole(stream, &mut a), inflate_into(stream, &mut b).ok());
        if let (Some(n), Some(m)) = (fast, usual) {
            assert_eq!(a[..n], b[..m]);
        }
        (fast, usual)
    }

    #[test]
    fn it_is_on_by_default() {
        assert!(super::DEFAULT, "on, as the table of the switches says");
    }

    #[test]
    fn it_gives_the_same_bytes_and_length() {
        for bytes in samples() {
            for level in [0, 1, 6, 9] {
                let stream = packed(&bytes, level);
                let mut out = vec![0; bytes.len()];
                assert_eq!(whole(&stream, &mut out), Some(bytes.len()));
                assert_eq!(out, bytes);
                // With room to spare it says the stream's own length.
                assert_eq!(both(&stream, bytes.len() + 1000), (Some(bytes.len()), Some(bytes.len())));
                // Bytes behind the stream do not count.
                let more = [&stream[..], &[0xff; 40]].concat();
                assert_eq!(both(&more, bytes.len()), (Some(bytes.len()), Some(bytes.len())));
            }
        }
    }

    #[test]
    fn it_refuses_what_is_refused_today() {
        for bytes in samples() {
            let stream = packed(&bytes, 6);
            // Too little room, down to none.
            for room in [0, bytes.len() / 2, bytes.len().saturating_sub(1)] {
                if room < bytes.len() {
                    assert_eq!(both(&stream, room), (None, None), "{} into {room}", bytes.len());
                }
            }
            // Cut short, in the checksum too.
            for cut in [0, 1, 2, stream.len() / 2, stream.len() - 4, stream.len() - 1] {
                assert_eq!(both(&stream[..cut], bytes.len()), (None, None), "{} cut at {cut}", bytes.len());
            }
            // A checksum that is wrong.
            for back in 1..=4 {
                let mut wrong = stream.clone();
                let at = wrong.len() - back;
                wrong[at] ^= 0x10;
                assert_eq!(both(&wrong, bytes.len()), (None, None));
            }
            // No zlib header, a method that is none, a preset dictionary.
            for header in [[0x78, 0x00], [0x77, 0x85], [0x78, 0xbb]] {
                let wrong = [&header[..], &stream[2..]].concat();
                assert_eq!(both(&wrong, bytes.len()), (None, None), "{header:x?}");
            }
        }
        assert_eq!(both(&[], 0), (None, None));
        assert_eq!(both(&[], 10), (None, None));
    }

    /// A bit turned over anywhere: refused by both, or the bytes are those that were packed.
    #[test]
    fn a_damaged_stream_never_gives_wrong_bytes() {
        let bytes = samples().into_iter().find(|s| s.len() == 4096 && s[..8] != s[8..16] && s.iter().any(|&b| b != 0)).unwrap();
        for bytes in [bytes, b"the same words, the same words and the same words again".repeat(9)] {
            let stream = packed(&bytes, 6);
            for bit in 0..stream.len().min(700) * 8 {
                let mut wrong = stream.clone();
                wrong[bit / 8] ^= 1 << (bit % 8);
                let (fast, usual) = both(&wrong, bytes.len());
                if fast != usual {
                    let mut out = vec![0; bytes.len()];
                    assert_eq!((usual, whole(&wrong, &mut out)), (None, Some(bytes.len())), "bit {bit}");
                    assert!(out == bytes, "bit {bit}: other bytes than were packed");
                }
            }
        }
    }

    /// The thread's tables are as good as new after a stream that was refused.
    #[test]
    fn a_refused_stream_leaves_nothing_behind() {
        let bytes = b"some words that come again and again and again".repeat(50);
        let stream = packed(&bytes, 6);
        for cut in 0..stream.len() {
            assert_eq!(whole(&stream[..cut], &mut vec![0; bytes.len()]), None);
            let mut out = vec![0; bytes.len()];
            assert_eq!(whole(&stream, &mut out), Some(bytes.len()));
            assert_eq!(out, bytes);
        }
    }

    /// MB/s of both, in turns, over a file of blocks: each `packed size, size` (u32) and its stream.
    /// `LARP_BENCH_BLOCKS=<file> cargo test --release -p larp-hle deflate::tests::benchmark -- --ignored --nocapture`
    #[test]
    #[ignore = "a benchmark; needs a file of blocks"]
    fn benchmark() {
        let file = std::fs::read(std::env::var_os("LARP_BENCH_BLOCKS").expect("LARP_BENCH_BLOCKS")).unwrap();
        let word = |at: usize| u32::from_le_bytes(file[at..at + 4].try_into().unwrap()) as usize;
        let (mut blocks, mut at) = (Vec::new(), 0);
        while at + 8 <= file.len() {
            let (from, size) = (word(at), word(at + 4));
            if size <= 4 << 20 && blocks.iter().map(|b: &(&[u8], usize)| b.1).sum::<usize>() < 220 << 20 {
                blocks.push((&file[at + 8..at + 8 + from], size));
            }
            at += 8 + from;
        }
        let total: usize = blocks.iter().map(|b| b.1).sum();
        let mut out = vec![0; blocks.iter().map(|b| b.1).max().unwrap()];
        let mut best = [f64::MAX; 2];
        for round in 0..12 {
            let fast = round % 2 == 1;
            let began = std::time::Instant::now();
            for &(stream, size) in &blocks {
                let n = if fast { whole(stream, &mut out[..size]) } else { inflate_into(stream, &mut out[..size]).ok() };
                assert_eq!(n, Some(size));
            }
            best[usize::from(fast)] = best[usize::from(fast)].min(began.elapsed().as_secs_f64());
        }
        for &(stream, size) in &blocks {
            assert_eq!(both(stream, size), (Some(size), Some(size)));
        }
        let speed = best.map(|s| total as f64 / 1e6 / s);
        println!("{} blocks, {:.0} MB: zlib-rs {:.0} MB/s, libdeflate {:.0} MB/s, {:.1} % less time", blocks.len(), total as f64 / 1e6, speed[0], speed[1], (1.0 - best[1] / best[0]) * 100.0);
    }
}
