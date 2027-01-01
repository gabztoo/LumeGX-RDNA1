use super::*;
use crate::shader_cache::Form;
use larp_shader::emit as e;
use std::collections::{BTreeMap, BTreeSet};

const SHIPPED: &str = include_str!("../../../../larp-game/src/mesh_reads.txt");

#[test]
fn a_mask_is_of_every_program_on_its_line() {
    let text = "# 1 0000000000000001\n3f0 00000000000000aa ffffffffffffffff\r\nx 0000000000000002\n1 12\n0 0000000000000003\n";
    assert_eq!(parse(text), Reads::from([(0xaa, 0x3f0), (u64::MAX, 0x3f0), (3, 0)]));
}

/// Each program stands once in the list, and every line reads.
#[test]
fn the_shipped_list_reads_whole() {
    let words = SHIPPED.lines().filter(|l| !l.starts_with('#')).map(|l| l.split_whitespace().count() - 1).sum::<usize>();
    let reads = parse(SHIPPED);
    assert_eq!(reads.len(), words);
    assert!(reads.len() > 4000, "{}", reads.len());
}

/// A program the list does not have keeps the form and the key it had; what is kept of a listed one is in
/// its key.
#[test]
fn only_a_listed_program_is_made_otherwise() {
    assert_eq!(listed(b"no container of the title's"), None);
    assert_eq!(kept(b"no container of the title's"), None);
    assert_ne!(Form::MeshRecordsRead.id(), Form::MeshRecords.id());
}

fn u32_at(b: &[u8], at: usize) -> Option<usize> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?) as usize)
}

/// The pieces of a file of `super::super::created`, each behind its length.
fn pieces(file: &[u8]) -> impl Iterator<Item = &[u8]> {
    let mut at = 8;
    std::iter::from_fn(move || {
        let piece = file.get(at + 4..at + 4 + u32_at(file, at)?)?;
        at += 4 + piece.len();
        Some(piece)
    })
}

/// The pairs of a mesh program and a pixel program (0: none) in the title's pipelines.
fn pairs(pipelines: &[u8]) -> BTreeSet<(u64, u64)> {
    let mut pairs = BTreeSet::new();
    for body in pieces(pipelines) {
        let stages = body[1..].chunks_exact(9).take(body[0].into());
        let of = |stage: u8| stages.clone().find(|s| s[0] == stage).map(|s| u64::from_le_bytes(s[1..].try_into().unwrap()));
        pairs.extend(of(7).map(|mesh| (mesh, of(1).unwrap_or(0))));
    }
    pairs
}

fn on_all_threads<T: Sync, R: Send>(work: &[T], f: impl Fn(&T) -> R + Sync) -> Vec<R> {
    let next = std::sync::atomic::AtomicUsize::new(0);
    let done = std::sync::Mutex::new(Vec::new());
    std::thread::scope(|s| {
        for _ in 0..std::thread::available_parallelism().map_or(4, |n| n.get().min(20)) {
            std::thread::Builder::new()
                .stack_size(64 << 20)
                .spawn_scoped(s, || {
                    while let Some(one) = work.get(next.fetch_add(1, Relaxed)) {
                        let r = f(one);
                        done.lock().unwrap().push(r);
                    }
                })
                .unwrap();
        }
    });
    done.into_inner().unwrap()
}

/// Makes the shipped list, or with no `LARP_READS_OUT` checks it, from the pipelines the title created on
/// a PC: `LARP_READS_FROM` is the cache's folder with `created-pipelines.bin` and
/// `created-shaders.bin`, `LARP_READS_HOST` `rdna1` (default) or `gtx10`. No device is used.
///
/// Every pixel program is translated as the layer does it, whole and with a quad mask, and what the
/// records' vertex shader loads for it is joined for each mesh program. Then every program listed is
/// translated with and without its unread outputs: both pass the validator, and the one stores as many
/// planes less as it has fewer.
#[test]
#[ignore = "a tool: needs the title's own programs"]
fn mesh_reads_from_a_cache() {
    let Some(from) = std::env::var_os("LARP_READS_FROM").map(std::path::PathBuf::from) else { return };
    let rdna1 = std::env::var("LARP_READS_HOST").map_or(true, |h| h != "gtx10");
    // As the profiles "rdna1-records" and "gtx10-records" of `crate::shader_manifest`.
    use e::half_check::CardHalf;
    e::set_host_amd(rdna1);
    e::set_host_vendor(Some(if rdna1 { 0x1002 } else { 0x10de }));
    e::set_host_rdna2(rdna1);
    e::set_host_rdna1(rdna1);
    e::set_host_max_wave(if rdna1 { 64 } else { 32 });
    e::set_host_native_half(rdna1);
    let half = if rdna1 { [CardHalf::Remainder, CardHalf::All] } else { [CardHalf::Off, CardHalf::Off] };
    e::set_host_half_convert(half[0], half[1]);
    e::set_host_half_adder(rdna1);
    e::set_host_barycentrics(false);
    e::set_host_ray_queries(false);

    let shaders = std::fs::read(from.join("created-shaders.bin")).unwrap();
    let by_hash: HashMap<u64, &[u8]> =
        pieces(&shaders).map(|c| (u64::from_be_bytes(blake3::hash(c).as_bytes()[..8].try_into().unwrap()), c)).collect();
    let pairs = pairs(&std::fs::read(from.join("created-pipelines.bin")).unwrap());
    let pixels: Vec<u64> = pairs.iter().map(|p| p.1).filter(|&p| p != 0).collect::<BTreeSet<_>>().into_iter().collect();
    let translated: HashMap<u64, Vec<Option<Vec<u8>>>> = on_all_threads(&pixels, |p| {
        let of = |form: Form| form.make(by_hash.get(p)?).ok().map(|h| h.dxil);
        (*p, vec![of(Form::Ordinary), of(Form::QuadMasked)])
    })
    .into_iter()
    .collect();

    let mut partners: BTreeMap<u64, Vec<u64>> = BTreeMap::new();
    pairs.iter().for_each(|&(mesh, pixel)| partners.entry(mesh).or_default().push(pixel));
    // Per mesh program what is read of it; `None` where that is not known of every partner.
    let reads = |mesh: &u64| -> Option<(u128, e::MeshRecordLayout)> {
        let whole = e::mesh_record_layout(by_hash.get(mesh)?).ok()?;
        let mut read = e::records_read(&whole, None).ok()?;
        for pixel in partners[mesh].iter().filter(|&&p| p != 0) {
            // (One without a quad mask variant is drawn whole.)
            let [ps, quad] = &translated[pixel][..] else { unreachable!() };
            read |= e::records_read(&whole, Some(ps.as_ref()?)).ok()?;
            if let Some(quad) = quad {
                read |= e::records_read(&whole, Some(quad)).ok()?;
            }
        }
        Some((read, whole))
    };
    let kept_of = |mesh: &u64, keep| e::with_records_keep(Some(keep), || e::mesh_record_layout(by_hash[mesh]).unwrap());
    if let Some(out) = std::env::var_os("LARP_READS_OUT") {
        let mut masks: BTreeMap<u128, Vec<u64>> = BTreeMap::new();
        for mesh in partners.keys() {
            if let Some((read, whole)) = reads(mesh)
                && kept_of(mesh, read).planes() < whole.planes()
            {
                masks.entry(read).or_default().push(*mesh);
            }
        }
        let mut text = String::from(
            "# What the title's pixel programs read of its mesh programs' vertex outputs: a mask (bit row * 4 + column), then the\n\
             # programs it is of. Programs that store nothing unread are not here. Made by mesh_reads_from_a_cache (larp-gpu,\n\
             # pipeline/readoutputs/tests.rs), never by hand.\n",
        );
        for (mask, of) in &masks {
            for of in of.chunks(64) {
                text += &format!("{mask:x}{}\n", of.iter().map(|h| format!(" {h:016x}")).collect::<String>());
            }
        }
        std::fs::write(out, text).unwrap();
        return;
    }

    use_list(SHIPPED);
    let (mut held, mut more, mut unlisted) = (0, 0, 0);
    let mut dwords = [0u64; 2];
    for (mesh, partners) in &partners {
        let Some(keep) = list().get(mesh) else {
            unlisted += partners.len();
            continue;
        };
        let whole = e::mesh_record_layout(by_hash[mesh]).unwrap();
        let less = kept_of(mesh, *keep);
        for pixel in partners {
            let forms: Vec<Option<&[u8]>> =
                if *pixel == 0 { vec![None] } else { translated[pixel].iter().flatten().map(|d| Some(&d[..])).collect() };
            for ps in forms {
                let all = e::mesh_records_vs(&whole, ps);
                match e::records_read(&whole, ps).is_ok_and(|read| less.holds(read)) {
                    true => {
                        held += 1;
                        assert_eq!(e::mesh_records_vs(&less, ps).is_ok(), all.is_ok(), "{mesh:016x} {pixel:016x}");
                    }
                    false => {
                        more += 1;
                        assert!(e::mesh_records_vs(&less, ps).is_err(), "{mesh:016x} {pixel:016x}: it reads what is left out");
                    }
                }
            }
            dwords[0] += u64::from(whole.planes());
            dwords[1] += u64::from(less.planes());
        }
    }
    println!("pairs whose records leave outputs out {held}, that read one of them {more}, of programs not listed {unlisted}; dwords a vertex of the listed {} to {}", dwords[0], dwords[1]);

    let meshes: Vec<u64> = partners.keys().filter(|m| list().contains_key(m)).copied().collect();
    let sizes = on_all_threads(&meshes, |mesh| {
        let container = by_hash[mesh];
        let made = [Form::MeshRecords, Form::MeshRecordsRead].map(|f| f.make(container).unwrap_or_else(|e| panic!("{mesh:016x}: {e}")));
        let mut v = e::validator::Validator::load(e::validator::Validator::default_path().as_deref()).unwrap();
        for m in &made {
            v.validate(&mut m.dxil.clone()).unwrap_or_else(|e| panic!("{mesh:016x}: {e}"));
        }
        let [whole, less] = &made;
        assert_eq!((whole.stage, &whole.root_uavs), (less.stage, &less.root_uavs), "{mesh:016x}");
        if let Some(dir) = std::env::var_os("LARP_READS_DXIL") {
            for (m, name) in made.iter().zip(["whole", "less"]) {
                std::fs::write(std::path::Path::new(&dir).join(format!("{mesh:016x}.{name}.dxil")), &m.dxil).unwrap();
            }
        }
        let binds = |m: &e::HostShader| (m.user_data.len(), m.root_cbvs.clone(), m.root_srvs.clone());
        (made.each_ref().map(|m| m.dxil.len() as u64), binds(whole) != binds(less))
    });
    let sum = |i: usize| sizes.iter().map(|s| s.0[i]).sum::<u64>();
    println!("{} programs, {} MB of code to {} MB; {} bind less", sizes.len(), sum(0) >> 20, sum(1) >> 20, sizes.iter().filter(|s| s.1).count());
}
