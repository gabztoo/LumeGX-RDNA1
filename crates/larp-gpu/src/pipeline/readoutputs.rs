//! Mesh programs run as records (`larp_shader::emit::mesh_records`) store only the vertex
//! attributes that some pixel program of the title's reads.
//!
//! A mesh program is one compute program here, whatever pixel programs the title pairs it with.
//! So what it stores is the union of what they read, and the list of those unions is shipped
//! (`larp_game::mesh_reads`): made offline from every pair the title creates, by the reads of the
//! translated pixel programs. The list is only where to begin. Each pipeline, as it is made, asks
//! what its own pixel program reads (`larp_shader::emit::records_read`), and one that reads what
//! its mesh program's records leave out gets the program with all of its outputs instead
//! ([`super::host::HostPipeline`]), as does every program the list does not have.
//!
//! The position, the distances and per-primitive outputs always stay, and so does the other half
//! of a dword that is kept. `LARP_READ_OUTPUTS=0`: every output is stored.
//!

use std::collections::HashMap;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

/// Per mesh program, by the number its hash is: the attributes read, as a bit for each
/// component (`row * 4 + column`).
type Reads = HashMap<u64, u128>;

static TEXT: OnceLock<&'static str> = OnceLock::new();

pub(super) fn use_list(text: &'static str) {
    let _ = TEXT.set(text);
}

/// Lines of a mask and the programs it is of, as hex; others are passed over.
fn parse(text: &str) -> Reads {
    let mut reads = Reads::new();
    for line in text.lines().filter(|l| !l.starts_with('#')) {
        let mut words = line.split_whitespace();
        let Some(mask) = words.next().and_then(|w| u128::from_str_radix(w, 16).ok()) else { continue };
        reads.extend(words.filter(|w| w.len() == 16).filter_map(|w| Some((u64::from_str_radix(w, 16).ok()?, mask))));
    }
    reads
}

fn list() -> &'static Reads {
    static LIST: OnceLock<Reads> = OnceLock::new();
    LIST.get_or_init(|| parse(TEXT.get().copied().unwrap_or_default()))
}

/// What the records of the mesh program whose container is `container` keep by the list,
/// whatever the switch says; `None` for one it does not have.
pub(crate) fn listed(container: &[u8]) -> Option<u128> {
    let hash = blake3::hash(container);
    list().get(&u64::from_be_bytes(hash.as_bytes()[..8].try_into().ok()?)).copied()
}

/// Whether records leave outputs out: `LARP_READ_OUTPUTS` (on; `0`: none are left out). Not where
/// a vertex shader loads all there is (`LARP_RECORDS_VS_BY_USE=0`, an index list).
pub(crate) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        crate::perf_flags::speed_on("LARP_READ_OUTPUTS") && larp_shader::emit::vs_by_use() && !crate::meshrecords::indexed_on()
    })
}

/// What the records of `container` keep on this host ([`listed`], [`on`]).
pub(crate) fn kept(container: &[u8]) -> Option<u128> {
    if on() { listed(container) } else { None }
}

/// Pipelines made with outputs left out, those whose pixel program reads one of them, and those
/// whose mesh program the list does not have; the dwords a vertex left out, over the first.
static MADE: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

pub(super) enum Made {
    Less(u32),
    ReadsMore,
    NotListed,
}

/// Counts a pipeline of records, and says the counts at each power of two.
pub(super) fn made(what: Made) {
    if !on() {
        return;
    }
    let at = match what {
        Made::Less(dwords) => {
            MADE[3].fetch_add(dwords.into(), Relaxed);
            0
        }
        Made::ReadsMore => 1,
        Made::NotListed => 2,
    };
    MADE[at].fetch_add(1, Relaxed);
    let [less, more, unlisted, dwords] = [0, 1, 2, 3].map(|i| MADE[i].load(Relaxed));
    if (less + more + unlisted).is_power_of_two() {
        tracing::info!(
            less,
            reads_more = more,
            all_outputs = unlisted,
            bytes_a_vertex_less = format_args!("{:.1}", dwords as f64 * 4.0 / less.max(1) as f64),
            "mesh records: pipelines whose mesh program leaves out outputs no pixel program reads (LARP_READ_OUTPUTS), \
             those whose own pixel program reads one of them, and those not listed"
        );
    }
}

#[cfg(test)]
mod tests;
