//! `LARP_JOB_WORKERS=5,3`: fewer threads in the title's two pools of job workers, on a PC of eight processors or fewer.
//!
//! The title makes 8 and 5 of them, for a console with 16 processors of its own, beside its six recording threads. On eight they stand in
//! each other's way. `job_pools_init` (0x14221EDC0) hands `job_pool_create` (0x141AD0D60) a row of numbers for each of its three pools;
//! everything the pool has (its threads' records, its waking and its joins) goes by the count in the row. So the counts are changed there,
//! before the pools are made. The third pool has one thread and stays.
//!
//! No work goes away by this: a job may wait in the queue where it waited for a processor before. Never more threads than the title's own.

/// The build it is known for (the start of the BLAKE3 of its executable), the rows, and where the counts are in them.
const BUILD: &str = "b99f876b74d4a77f";
const ROWS: usize = 0x618_8D28;
const COUNTS: [usize; 2] = [4, 28];
/// Per pool: the exponent of its queue, its threads, their priority, and three words of nothing.
const OWN: [u32; 18] = [6, 8, 2, 0, 0, 0, 6, 5, 2, 0, 0, 0, 6, 1, 15, 0, 0, 0];
/// The code that hands them over (`lea rdx, row` for each).
const CODE: [(usize, [u8; 7]); 3] = [
    (0x221_EE77, [0x48, 0x8D, 0x15, 0xAA, 0x9E, 0xF6, 0x03]),
    (0x221_EE85, [0x48, 0x8D, 0x15, 0xB4, 0x9E, 0xF6, 0x03]),
    (0x221_EE96, [0x48, 0x8D, 0x15, 0xBB, 0x9E, 0xF6, 0x03]),
];
/// The most processors it is for, and the fewest threads of a pool.
const PROCESSORS: usize = 8;
const FEWEST: u32 = 2;

/// The two counts asked for, `None` without; why not, where they cannot be had.
fn asked(value: Option<&str>, processors: usize) -> Option<Result<[u32; 2], String>> {
    let text = value.map(str::trim).filter(|t| !t.is_empty() && *t != "0")?;
    let counts: Vec<u32> = text.split(',').map_while(|n| n.trim().parse().ok()).collect();
    Some(match counts[..] {
        [a, b] if text.split(',').count() == 2 && (FEWEST..=OWN[1]).contains(&a) && (FEWEST..=OWN[7]).contains(&b) => {
            if processors <= PROCESSORS {
                Ok([a, b])
            } else {
                Err(format!("for {PROCESSORS} processors or fewer, and here are {processors}"))
            }
        }
        _ => Err(format!("{text:?} is not two numbers from {FEWEST} to {} and {}", OWN[1], OWN[7])),
    })
}

fn bytes(rows: &[u32; 18]) -> Vec<u8> {
    rows.iter().flat_map(|w| w.to_le_bytes()).collect()
}

/// Writes the counts asked for into the title's image at `base`. Before the title runs.
pub fn install(blake3_hex: &str, base: usize) {
    let counts = match asked(std::env::var("LARP_JOB_WORKERS").ok().as_deref(), larp_gpu::threadpol::usable_processors()) {
        None => return,
        Some(Ok(counts)) => counts,
        Some(Err(why)) => {
            tracing::warn!("job workers: the title keeps its {} and {} (LARP_JOB_WORKERS): {why}", OWN[1], OWN[7]);
            return;
        }
    };
    let known = blake3_hex.to_ascii_lowercase().starts_with(BUILD)
        // SAFETY: code of the image of this build, mapped at `base`.
        && CODE.iter().all(|(at, code)| unsafe { std::slice::from_raw_parts((base + at) as *const u8, code.len()) } == code);
    if !known {
        tracing::warn!("job workers: not known for this build of the title; it keeps its own (LARP_JOB_WORKERS)");
        return;
    }
    let mut rows = OWN;
    for (at, n) in COUNTS.into_iter().zip(counts) {
        rows[at / 4] = n;
    }
    // SAFETY: the rows in the mapped image, which are compared first; no title code runs yet, and only the making of the pools reads them.
    match unsafe { larp_loader::patch(base + ROWS, &bytes(&OWN), &bytes(&rows)) } {
        Ok(()) => tracing::info!("job workers: {} and {} threads in the title's two pools, for its {} and {} (LARP_JOB_WORKERS)", counts[0], counts[1], OWN[1], OWN[7]),
        Err(e) => tracing::warn!("job workers: the title's rows are not as expected, it keeps its own (LARP_JOB_WORKERS): {e}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_counts_no_larger_than_the_titles_and_on_few_processors_alone() {
        assert_eq!([asked(None, 8), asked(Some(""), 8), asked(Some("0"), 8)], [None, None, None]);
        assert_eq!([asked(Some("5,3"), 8), asked(Some(" 8 , 5 "), 6)], [Some(Ok([5, 3])), Some(Ok([8, 5]))]);
        for (value, processors) in [("5,3", 12), ("9,3", 8), ("5,6", 8), ("1,3", 8), ("5", 8), ("5,3,1", 8), ("5,x", 8), ("-5,3", 8)] {
            assert!(matches!(asked(Some(value), processors), Some(Err(_))), "{value} on {processors}");
        }
    }

    #[test]
    fn the_counts_stand_where_the_rows_have_them() {
        assert_eq!(COUNTS.map(|at| OWN[at / 4]), [8, 5]);
        // The three `lea`s name the three rows.
        let rows = CODE.map(|(at, c)| at + 7 + i32::from_le_bytes([c[3], c[4], c[5], c[6]]) as usize);
        assert_eq!(rows, [ROWS, ROWS + 24, ROWS + 48]);
    }

    #[test]
    fn rows_that_are_not_the_titles_are_left() {
        let mut image = OWN;
        let mut new = OWN;
        new[1] = 5;
        // SAFETY: words of this test's own.
        unsafe {
            larp_loader::patch(image.as_mut_ptr() as usize, &bytes(&OWN), &bytes(&new)).unwrap();
            assert_eq!(image, new);
            assert!(larp_loader::patch(image.as_mut_ptr() as usize, &bytes(&OWN), &bytes(&new)).is_err());
        }
        assert_eq!(image, new);
    }
}
