//! Mesh programs in the stream ([`super::stream`]): the programs of a mesh pipeline, and what the
//! recorder has to know of the records between them. The layout itself is the translator's (`larp_shader`, `spirv/stream.rs`).
//!
//! A program says itself how far its draw goes ([`Own::row_vertices`]), so the draw's count is written by the batch.

use larp_shader::emit::{MeshRecordLayout, mesh_record_layout_of, with_records_keep};
use larp_shader::vulkan::{self, Drawn, Link, Program, Refusal, Target};
use larp_shader::{Container, FourCC, HwStage, ResourceType, ShaderError, native_programs};
use lgx_vk::stream::{DRAW, FIRST, UNIT};

// (Which push words have the two addresses the target says: `pso/door.rs`.)
const _: () = assert!(FIRST - DRAW == MeshRecordLayout::VERTICES_BEFORE_FIRST as u64);

/// What the recorder asks of a program's records.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Own {
    bytes: u32,
    writes: bool,
}

impl Own {
    fn of(layout: &MeshRecordLayout, writes: bool) -> Self {
        let bytes = layout.stream_bytes();
        debug_assert!(bytes.is_multiple_of(UNIT));
        Own { bytes, writes }
    }

    /// Bytes of a group's record.
    pub fn group_bytes(self) -> u32 {
        self.bytes
    }

    /// Vertices of its draw, in the row that places it: none, as the program raises them to what it wrote.
    pub fn row_vertices(self) -> u32 {
        0
    }

    /// Whether the program writes more than its records.
    pub fn writes_memory(self) -> bool {
        self.writes
    }
}

/// The two programs a mesh program becomes.
#[cfg(test)]
#[derive(Debug)]
pub struct Programs {
    /// It runs ahead, and writes the records.
    pub compute: Program,
    /// It draws them. Push words 0 and 1 are where they begin.
    pub vertex: Vec<u32>,
    pub layout: Own,
}

/// Those of the mesh program in `mesh`, whose values go to a pixel program by `link`.
#[cfg(test)]
pub fn programs(mesh: &[u8], link: &Link, target: &Target) -> Result<Programs, Refusal> {
    Ok(Programs { compute: ahead(mesh, link, target)?, vertex: drawing(mesh, link, link, target)?, layout: layout(mesh, link)? })
}

/// The program that runs ahead of the draws of the mesh program in `mesh` and writes the records: of its values, those `link`
/// takes. [`drawing`] and [`layout`] need the same link, and so does `vulkan::key` of this one ([`keeping`]).
pub fn ahead(mesh: &[u8], link: &Link, target: &Target) -> Result<Program, Refusal> {
    keeping(link, || vulkan::translate_drawn(mesh, target, &Drawn::default()))
}

/// The program that draws the records [`ahead`] writes for `kept`. Its pixel program finds them, or some of them, by `link`.
pub fn drawing(mesh: &[u8], kept: &Link, link: &Link, target: &Target) -> Result<Vec<u32>, Refusal> {
    records(mesh, kept)?.0.stream_program(link, target)
}

/// What the recorder has to know of the records, with nothing translated.
pub fn layout(mesh: &[u8], link: &Link) -> Result<Own, Refusal> {
    Ok(records(mesh, link)?.1)
}

fn records(mesh: &[u8], link: &Link) -> Result<(MeshRecordLayout, Own), Refusal> {
    let c = Container::parse(mesh)?;
    let records = keeping(link, || mesh_record_layout_of(&c))?;
    let all = native_programs(c.part(FourCC::DXIL).ok_or(ShaderError::Malformed("no DXIL part"))?.data)?;
    let writes = all.iter().filter(|p| p.stage == HwStage::Ms).any(|p| p.used.iter().any(|u| u.kind == ResourceType::Uav));
    let own = Own::of(&records, writes);
    Ok((records, own))
}

/// Runs `f` with the records holding what `link` takes of them, and no more.
pub fn keeping<R>(link: &Link, f: impl FnOnce() -> R) -> R {
    with_records_keep(Some(link.kept()), f)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;
    use crate::pso::spirv::{STREAM_ADDRESS, STREAM_BASE};

    /// The translator's own tests run with the words the stream has.
    #[test]
    fn the_usual_target_has_the_streams_words() {
        let t = Target::RX_5000;
        assert_eq!([t.records_word, t.place_word].map(|w| w as usize), [STREAM_ADDRESS, STREAM_BASE]);
    }

    /// Every mesh program of the title's (`LARP_SHADER_CORPUS`: a private list of containers) becomes two programs, and what its
    /// records take.
    #[test]
    fn the_titles_mesh_programs_have_their_records() {
        let Some(path) = std::env::var_os("LARP_SHADER_CORPUS") else {
            println!("skipped: LARP_SHADER_CORPUS names no list of the title's programs");
            return;
        };
        let bytes = std::fs::read(path).unwrap();
        let (mut rest, mut all) = (&bytes[8..], BTreeSet::new());
        while let Some((len, more)) = rest.split_first_chunk::<4>() {
            let Some((one, more)) = more.split_at_checked(u32::from_le_bytes(*len) as usize) else { break };
            all.insert(one);
            rest = more;
        }
        let all: Vec<&[u8]> = all.into_iter().filter(|c| crate::pso::door::stage_of(c) == Ok(crate::pso::door::Stage::Mesh)).collect();
        let (next, sums, wrong) = (AtomicUsize::new(0), Mutex::new([[0u64; 2]; 2]), Mutex::new(Vec::new()));
        let one = |mesh: &[u8]| -> Result<(), String> {
            for (k, link) in [Link::alone(mesh, false).map_err(|e| e.to_string())?, Link::default()].into_iter().enumerate() {
                let p = programs(mesh, &link, &Target::RX_5000).map_err(|e| e.to_string())?;
                if layout(mesh, &link) != Ok(p.layout) {
                    return Err("another layout without the translation".into());
                }
                let bytes = p.layout.group_bytes();
                if bytes == 0 || !bytes.is_multiple_of(UNIT) {
                    return Err(format!("{bytes} bytes a group"));
                }
                let mut sums = sums.lock().unwrap();
                for (to, x) in sums[k].iter_mut().zip([1, bytes.into()]) {
                    *to += x;
                }
            }
            Ok(())
        };
        std::thread::scope(|s| {
            for _ in 0..16 {
                let work = || {
                    while let Some(c) = all.get(next.fetch_add(1, Ordering::Relaxed)) {
                        if let Err(e) = one(c) {
                            wrong.lock().unwrap().push(e);
                        }
                    }
                };
                std::thread::Builder::new().stack_size(64 << 20).spawn_scoped(s, work).unwrap();
            }
        });
        for (what, [n, bytes]) in ["all values", "positions"].into_iter().zip(sums.into_inner().unwrap()) {
            println!("{what}: {n} programs, a mean of {} bytes a group", bytes / n.max(1));
        }
        let wrong = wrong.into_inner().unwrap();
        assert!(!all.is_empty() && wrong.is_empty(), "{} of {}: {:?}", wrong.len(), all.len(), &wrong[..wrong.len().min(5)]);
    }
}
