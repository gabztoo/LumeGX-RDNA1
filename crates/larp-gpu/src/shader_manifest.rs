//! The check tool of the shader cache's key (`larp_shader::emit::key`):
//! translates every shader of a corpus with each host profile ([`HOSTS`])
//! and writes `crates/larp-shader/translation-manifest.txt` when, for every
//! profile, what is made changed only where the key changes too. Run it
//! before a release, in release mode (some minutes, every processor):
//!
//! ```text
//! set LARP_CHECK_CORPUS=<a cache folder>\pipelines\created-shaders.bin   (the first run only)
//! cargo test -p larp-gpu --release --lib shader_manifest::translation_manifest -- --ignored --nocapture
//! ```
//!
//! `LARP_CHECK_THREADS=<n>` translates on fewer threads than processors, where memory is short.
//! A profile whose results in the tool's folder were made from these same sources, settings and
//! programs is not translated again ([`made_before`]): a run cut short goes on where it was, a new
//! profile costs its own time only, and profiles can be made one by one or side by side before
//! ([`translation_profile`] with `LARP_CHECK_OUT=<folder>\<profile>.new`). `LARP_CHECK_AGAIN=1`
//! translates all again. `LARP_CHECK_WITH="LARP_X=1;LARP_Y=1"` sets these switches in every profile,
//! to see which programs they change and that each one's key changes too: it then translates all
//! again and writes neither the manifest nor the results later runs compare with.
//!
//! Each program is translated in every form a host of the profile asks for
//! (`shader_cache::Form::asked`: a pixel program's quad mask variant, a mesh
//! program's records and their vertex shaders where the host has no mesh
//! shaders), each made by `Form::make` and hashed as the cache keeps it: the
//! entry with the program's facts, rules digest, code and bindings, or the
//! refusal and its kind. A change to a form the cache does not keep (the
//! records' vertex shaders) needs no change of the key and passes.
//!
//! The first run copies the corpus (every shader the title created, its
//! containers) into the tool's folder ([`check_dir`], not the tree: they are
//! the title's) and keeps it: every later run translates the same programs.
//! Each run keeps there, per profile, every program's rules digest and the
//! digest of its translations, with the sources they were made from.
//!
//! Profiles that differ only by the light (`shader_cache::shared_signature`) share the kept
//! translations of every program that is not `larp_shader::emit::light::by_light`: the run fails
//! where such a program is made another way in one of them ([`shared_differ`]).
//!
//! A profile passes when its settings or its epoch and revisions changed
//! (the key changes there: nothing kept is served), or when what it makes
//! is the same as at the last verification, or differs only for programs
//! whose rules by hash changed (their key changes). Otherwise the run fails
//! and names the programs, and the manifest stays as it was: the build
//! keys on the sources until the epoch or a revision in effect there is
//! raised. Each profile runs in a process of its own (this test binary,
//! [`translation_profile`]): the settings are read once per process.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use larp_shader::emit::half_check::CardHalf;
use larp_shader::emit::key::{Manifest, Profile};

use super::shader_cache::{Facts, Form, encode_entry, encode_translation, make_entry, native_programs};

/// A host the check translates for: what the layer tells the translator
/// about the card when it makes the host device (`host.rs`), and the `LARP_`
/// switches its launcher sets. A host with other settings keys on the
/// sources (`shader_cache::keyed_by`); the log's "this host's translation
/// settings" line gives a host's signature and settings.
struct Host {
    name: &'static str,
    amd: bool,
    rdna2: bool,
    rdna1: bool,
    max_wave: u32,
    native_half: bool,
    /// The card's conversions to halves, to nearest and toward zero (`half_check`).
    half: [CardHalf; 2],
    barycentrics: bool,
    ray_queries: bool,
    /// No mesh shaders: mesh programs run as records (`pipeline::mesh_records_on`).
    records: bool,
    env: &'static [(&'static str, &'static str)],
}

impl Host {
    /// The card's maker: those that are not AMD's are NVIDIA's.
    fn vendor(&self) -> u32 {
        if self.amd { 0x1002 } else { 0x10de }
    }
}

/// The game's ray-traced light on a card that traces no rays: of what
/// `crate::twolights` sets for it, all the translator reads.
const LIGHT_BY_SHADERS: &[(&str, &str)] = &[
    ("LARP_RT_LOWERED", "1"),
    ("LARP_EMPTY_WALKS", "0"),
    ("LARP_FOG_STEPS", "20"),
    ("LARP_NODE_READS", "1"),
    ("LARP_GATHER_HALF", "1"),
];

/// The hosts we ship for, as their logs give them: an RX 9000 card (RDNA 4)
/// with the release's defaults and with the switches our bench launchers
/// set (no ray queries, heap indices read as one value), and an RX 5000 card
/// (RDNA 1: no mesh shaders, barycentrics or ray queries; the RX 6000
/// workarounds by its driver), the no-mesh-shader host. Then the hosts
/// players' logs show beside those: RX 6000 cards (RDNA 2) with ray queries
/// and without, GTX 10 cards (no mesh shaders, barycentrics or ray queries),
/// and RTX cards. NVIDIA's half math is not the console's (`half_check`), so
/// none of it is used there. A log with `max_wave=0` is no card: no D3D12
/// device could be made (`host::host`), and nothing told the translator.
/// Last the other of the two lights on some of them: the game's ray-traced
/// one on cards without ray tracing (`-traced`), the simple one on cards with
/// it (`-simple`), where our passes trace no rays.
const HOSTS: &[Host] = &[
    Host {
        name: "rdna4",
        amd: true,
        rdna2: false,
        rdna1: false,
        max_wave: 64,
        native_half: true,
        half: [CardHalf::Remainder, CardHalf::All],
        barycentrics: true,
        ray_queries: true,
        records: false,
        env: &[],
    },
    Host {
        name: "rdna4-bench",
        amd: true,
        rdna2: false,
        rdna1: false,
        max_wave: 64,
        native_half: true,
        half: [CardHalf::Remainder, CardHalf::All],
        barycentrics: true,
        ray_queries: false,
        records: false,
        env: &[("LARP_HEAP_FIRST_LANE", "1")],
    },
    Host {
        name: "rdna1-records",
        amd: true,
        rdna2: true,
        rdna1: true,
        max_wave: 64,
        native_half: true,
        half: [CardHalf::Remainder, CardHalf::All],
        barycentrics: false,
        ray_queries: false,
        records: true,
        env: &[],
    },
    Host {
        name: "rdna2",
        amd: true,
        rdna2: true,
        rdna1: false,
        max_wave: 64,
        native_half: true,
        half: [CardHalf::Remainder, CardHalf::All],
        barycentrics: true,
        ray_queries: true,
        records: false,
        env: &[],
    },
    Host {
        name: "rdna2-norays",
        amd: true,
        rdna2: true,
        rdna1: false,
        max_wave: 64,
        native_half: true,
        half: [CardHalf::Remainder, CardHalf::All],
        barycentrics: true,
        ray_queries: false,
        records: false,
        env: &[],
    },
    Host {
        name: "gtx10-records",
        amd: false,
        rdna2: false,
        rdna1: false,
        max_wave: 32,
        native_half: false,
        half: [CardHalf::Off, CardHalf::Off],
        barycentrics: false,
        ray_queries: false,
        records: true,
        env: &[],
    },
    Host {
        name: "rtx",
        amd: false,
        rdna2: false,
        rdna1: false,
        max_wave: 32,
        native_half: false,
        half: [CardHalf::Off, CardHalf::Off],
        barycentrics: true,
        ray_queries: true,
        records: false,
        env: &[],
    },
    Host {
        name: "rdna1-records-traced",
        amd: true,
        rdna2: true,
        rdna1: true,
        max_wave: 64,
        native_half: true,
        half: [CardHalf::Remainder, CardHalf::All],
        barycentrics: false,
        ray_queries: false,
        records: true,
        env: LIGHT_BY_SHADERS,
    },
    Host {
        name: "gtx10-records-traced",
        amd: false,
        rdna2: false,
        rdna1: false,
        max_wave: 32,
        native_half: false,
        half: [CardHalf::Off, CardHalf::Off],
        barycentrics: false,
        ray_queries: false,
        records: true,
        env: LIGHT_BY_SHADERS,
    },
    Host {
        name: "rdna4-simple",
        amd: true,
        rdna2: false,
        rdna1: false,
        max_wave: 64,
        native_half: true,
        half: [CardHalf::Remainder, CardHalf::All],
        barycentrics: true,
        ray_queries: false,
        records: false,
        env: &[],
    },
    Host {
        name: "rtx-simple",
        amd: false,
        rdna2: false,
        rdna1: false,
        max_wave: 32,
        native_half: false,
        half: [CardHalf::Off, CardHalf::Off],
        barycentrics: true,
        ray_queries: false,
        records: false,
        env: &[],
    },
];

/// The tool's folder: `LARP_CHECK_DIR`, else `larp-shader-check` in the
/// user's local application data.
fn check_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("LARP_CHECK_DIR") {
        return PathBuf::from(dir);
    }
    let local = std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    local.join("larp-shader-check")
}

/// The switches of `LARP_CHECK_WITH` (module docs).
fn checked_with() -> Vec<String> {
    let with = std::env::var("LARP_CHECK_WITH").unwrap_or_default();
    let with: Vec<String> = with.split(';').map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned).collect();
    for s in &with {
        assert!(s.starts_with("LARP_") && s.contains('='), "LARP_CHECK_WITH: {s:?} is not LARP_<switch>=<value>");
    }
    with
}

fn manifest_path() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../larp-shader/translation-manifest.txt")
}

/// The corpus's containers by program (the first 16 hex digits of their
/// BLAKE3, as the log names programs), each once: `created-shaders.bin`'s
/// tag, then each container behind its length (`pipeline::created`).
fn corpus(path: &Path) -> BTreeMap<String, Vec<u8>> {
    const TAG: &[u8; 8] = b"VICPSHD1";
    let bytes = std::fs::read(path).unwrap_or_else(|e| panic!("corpus {}: {e}", path.display()));
    assert!(bytes.starts_with(TAG), "{} is no created-shaders.bin", path.display());
    let mut at = TAG.len();
    let mut programs = BTreeMap::new();
    while at + 4 <= bytes.len() {
        let len = u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap()) as usize;
        let Some(container) = bytes.get(at + 4..at + 4 + len) else { break };
        programs.entry(blake3::hash(container).to_hex()[..16].to_owned()).or_insert_with(|| container.to_vec());
        at += 4 + len;
    }
    programs
}

/// The corpus's identity: the digest of its programs, and how many.
fn corpus_id(corpus: &BTreeMap<String, Vec<u8>>) -> String {
    let mut hash = blake3::Hasher::new();
    for program in corpus.keys() {
        hash.update(program.as_bytes());
    }
    format!("{} {}", &hash.finalize().to_hex()[..32], corpus.len())
}

/// One program's results: its rules digest (16 hex), the digest of every
/// form made (32 hex), and each form's (by its id, 16 hex).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Made {
    /// The cache keeps it for each light alone (`larp_shader::emit::light::by_light`).
    by_light: bool,
    rules: String,
    out: String,
    forms: BTreeMap<String, String>,
}

/// The digest of a form as the cache keeps it, or of the reason it is not made.
fn form_bytes(form: Form, container: &[u8], facts: &Result<Facts, String>) -> Vec<u8> {
    let facts = match facts {
        Ok(facts) => facts.clone(),
        Err(e) => return format!("error: {e}").into_bytes(),
    };
    if form.kept() {
        match make_entry(form, container, Some(facts)) {
            Ok(entry) => encode_entry(&entry),
            Err(e) => format!("error: {e}").into_bytes(),
        }
    } else {
        match form.make(container) {
            Ok(shader) => encode_translation(&shader),
            Err(e) => format!("refused {:?}: {e}", std::mem::discriminant(&e)).into_bytes(),
        }
    }
}

/// Every program's results ([`Made`]) in every form the host asks for, made on as many
/// threads as there are processors.
fn translate_all(corpus: &BTreeMap<String, Vec<u8>>, records: bool) -> BTreeMap<String, Made> {
    let work: Vec<(&String, &Vec<u8>)> = corpus.iter().collect();
    let next = std::sync::atomic::AtomicUsize::new(0);
    // `LARP_CHECK_THREADS`: fewer threads where memory is short (a profile with the records
    // forms ran out of commit on 32 threads).
    let threads = std::env::var("LARP_CHECK_THREADS")
        .ok()
        .and_then(|v| v.trim().parse::<usize>().ok())
        .filter(|&n| n > 0)
        .unwrap_or_else(|| std::thread::available_parallelism().map_or(4, |n| n.get()));
    let made = std::sync::Mutex::new(BTreeMap::new());
    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| {
                let mut mine = Vec::new();
                loop {
                    let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    let Some(&(program, container)) = work.get(i) else { break };
                    let rules = blake3::Hash::from_bytes(larp_shader::emit::rules_for(container)).to_hex();
                    let programs = native_programs(container);
                    let by_light = programs.as_ref().map_or(true, |p| larp_shader::emit::light::by_light(container, p));
                    let facts = programs.map(|p| Facts::of(&p));
                    let stage = facts.as_ref().ok().and_then(|f| f.stage);
                    let mut all = blake3::Hasher::new();
                    let mut forms = BTreeMap::new();
                    for &form in Form::asked(stage, records) {
                        let bytes = form_bytes(form, container, &facts);
                        all.update(form.id().as_bytes());
                        all.update(&(bytes.len() as u64).to_le_bytes());
                        all.update(&bytes);
                        forms.insert(form.id().to_owned(), blake3::hash(&bytes).to_hex()[..16].to_owned());
                    }
                    mine.push((
                        program.clone(),
                        Made { by_light, rules: rules[..16].to_owned(), out: all.finalize().to_hex()[..32].to_owned(), forms },
                    ));
                }
                made.lock().unwrap().extend(mine);
            });
        }
    });
    made.into_inner().unwrap()
}

/// One profile's run: its settings' digest, its epoch and revisions, the
/// digest of everything made, every program's, and what it was made from.
#[derive(Debug, Default)]
struct Results {
    signature: String,
    /// Of what does not follow from the light: profiles with the same share kept translations.
    shared: String,
    revisions: String,
    outputs: String,
    stamp: String,
    corpus: String,
    programs: BTreeMap<String, Made>,
}

fn outputs_of(programs: &BTreeMap<String, Made>) -> String {
    let mut hash = blake3::Hasher::new();
    for (program, m) in programs {
        hash.update(format!("{program} {} {}\n", m.rules, m.out).as_bytes());
    }
    hash.finalize().to_hex().to_string()
}

fn write_results(path: &Path, r: &Results) {
    let mut text = format!(
        "signature {}\nshared {}\nrevisions {}\noutputs {}\nstamp {}\ncorpus {}\n",
        r.signature, r.shared, r.revisions, r.outputs, r.stamp, r.corpus
    );
    for (program, m) in &r.programs {
        let forms: Vec<String> = m.forms.iter().map(|(id, d)| format!("{id}={d}")).collect();
        let light = if m.by_light { "light" } else { "p" };
        text.push_str(&format!("{light} {program} {} {} {}\n", m.rules, m.out, forms.join(",")));
    }
    std::fs::write(path, text).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
}

fn read_results(path: &Path) -> Option<Results> {
    let text = std::fs::read_to_string(path).ok()?;
    let mut r = Results::default();
    for line in text.lines() {
        let words: Vec<&str> = line.split_whitespace().collect();
        match words.as_slice() {
            ["signature", v] => r.signature = (*v).to_owned(),
            ["shared", v] => r.shared = (*v).to_owned(),
            ["revisions", v] => r.revisions = (*v).to_owned(),
            ["outputs", v] => r.outputs = (*v).to_owned(),
            ["stamp", v] => r.stamp = (*v).to_owned(),
            ["corpus", v @ ..] => r.corpus = v.join(" "),
            [kind @ ("p" | "light"), program, rules, out, forms @ ..] => {
                let forms = forms
                    .iter()
                    .flat_map(|f| f.split(','))
                    .filter_map(|f| f.split_once('='))
                    .map(|(id, d)| (id.to_owned(), d.to_owned()))
                    .collect();
                r.programs.insert(
                    (*program).to_owned(),
                    Made { by_light: *kind == "light", rules: (*rules).to_owned(), out: (*out).to_owned(), forms },
                );
            }
            _ => {}
        }
    }
    Some(r)
}

/// What the sources and the entries' encoding are, as the manifest names them.
fn stamp() -> String {
    format!("{}/{}", larp_shader::SOURCES, env!("LARP_SHADER_CACHE_SOURCE"))
}

/// Whether a profile's fresh run may stand ([`translation_manifest`]), and
/// what to say of it; `Err` with what failed.
fn verdict(entry: Option<&Profile>, last: Option<&Results>, last_stamp: &str, corpus: &str, fresh: &Results) -> Result<String, String> {
    let Some(entry) = entry else { return Ok("new profile".into()) };
    if entry.signature != fresh.signature {
        return Ok("its settings changed (the key changes there)".into());
    }
    if entry.revisions != fresh.revisions {
        return Ok("its epoch or a revision in effect there changed (the key changes there)".into());
    }
    if entry.outputs == fresh.outputs {
        return Ok("what it makes is unchanged".into());
    }
    let Some(last) = last.filter(|l| l.stamp == last_stamp && l.corpus == corpus && l.outputs == entry.outputs) else {
        return Err("what it makes changed, and the per-program results of the last verification are not here to tell \
                    a rule's change from the code's: raise the epoch or a revision in effect there"
            .into());
    };
    let mut changed = Vec::new();
    let [mut by_rules, mut unkept] = [0; 2];
    // A form no program had then is a new one, which no cache holds yet: its key needs no change.
    let had = |form: &Form| last.programs.values().any(|m| m.forms.contains_key(form.id()));
    for (program, m) in &fresh.programs {
        let Some(was) = last.programs.get(program) else { continue };
        if was.out == m.out {
            continue;
        }
        if was.rules != m.rules {
            by_rules += 1;
            continue;
        }
        // Which forms changed: one the cache keeps needs a change of the key.
        let kept: Vec<&str> = Form::ALL
            .iter()
            .filter(|f| f.kept() && was.forms.get(f.id()) != m.forms.get(f.id()) && had(f))
            .map(|f| f.id())
            .collect();
        if kept.is_empty() && !was.forms.is_empty() {
            unkept += 1;
        } else {
            changed.push(format!("{program} ({})", if kept.is_empty() { "all forms".to_owned() } else { kept.join(", ") }));
        }
    }
    if changed.is_empty() {
        return Ok(format!(
            "{by_rules} programs changed, each with its rules by hash (their key changes); {unkept} only in forms the \
             cache does not keep"
        ));
    }
    let shown: Vec<&str> = changed.iter().take(20).map(String::as_str).collect();
    Err(format!(
        "{} programs make something else with the same key (raise the epoch or a revision in effect there): {}",
        changed.len(),
        shown.join(" ")
    ))
}

/// The programs the profiles `a` and `b` would keep one translation of (the same settings but for the light, not made by it,
/// the same rules by hash) and make another way, in a form the cache keeps; and how many they do share.
fn shared_differ(a: &Results, b: &Results) -> (Vec<String>, usize) {
    if a.shared != b.shared {
        return (Vec::new(), 0);
    }
    let kept = |m: &Made| Form::ALL.iter().filter(|f| f.kept()).map(|f| m.forms.get(f.id()).cloned()).collect::<Vec<_>>();
    let both = || a.programs.iter().filter_map(|(p, m)| Some((p, m, b.programs.get(p)?)));
    let shared = || both().filter(|(_, m, n)| !m.by_light && !n.by_light && m.rules == n.rules);
    (shared().filter(|(_, m, n)| kept(m) != kept(n)).map(|(p, ..)| p.clone()).collect(), shared().count())
}

/// The results at `path`, if a run now would only make them again: from the sources, settings and
/// programs of `now` (which has no results yet), and whole.
fn made_before(path: &Path, now: &Results) -> Option<Results> {
    let r = read_results(path)?;
    let same = r.stamp == now.stamp
        && r.corpus == now.corpus
        && r.signature == now.signature
        && r.shared == now.shared
        && r.revisions == now.revisions
        && !r.programs.is_empty()
        && r.outputs == outputs_of(&r.programs);
    same.then_some(r)
}

/// One profile's run, in a process of its own (started by
/// [`translation_manifest`] with `LARP_CHECK_PROFILE`, `LARP_CHECK_CORPUS_FILE`
/// and `LARP_CHECK_OUT`); without them it does nothing.
#[test]
#[ignore = "the check tool's own process for one profile"]
fn translation_profile() {
    let Ok(name) = std::env::var("LARP_CHECK_PROFILE") else { return };
    let host = HOSTS.iter().find(|h| h.name == name).unwrap_or_else(|| panic!("no profile {name}"));
    let corpus_file = PathBuf::from(std::env::var_os("LARP_CHECK_CORPUS_FILE").expect("LARP_CHECK_CORPUS_FILE"));
    let out = PathBuf::from(std::env::var_os("LARP_CHECK_OUT").expect("LARP_CHECK_OUT"));
    // SAFETY: this process runs this one test on one thread, started so by
    // `translation_manifest`, before any translation reads a setting.
    unsafe {
        for (key, _) in std::env::vars_os() {
            let key = key.to_string_lossy().into_owned();
            if key.starts_with("LARP_") && !key.starts_with("LARP_CHECK_") {
                std::env::remove_var(&key);
            }
        }
        for (key, value) in host.env {
            std::env::set_var(key, value);
        }
        for (key, value) in checked_with().iter().filter_map(|s| s.split_once('=')) {
            std::env::set_var(key.trim(), value.trim());
        }
    }
    larp_shader::emit::set_host_amd(host.amd);
    larp_shader::emit::set_host_vendor(Some(host.vendor()));
    larp_shader::emit::set_host_rdna2(host.rdna2);
    larp_shader::emit::set_host_rdna1(host.rdna1);
    larp_shader::emit::set_host_max_wave(host.max_wave);
    larp_shader::emit::set_host_native_half(host.native_half);
    larp_shader::emit::set_host_half_convert(host.half[0], host.half[1]);
    // (every AMD card seen passes; the translator asks it on RDNA 1 only, by the program)
    larp_shader::emit::set_host_half_adder(host.amd);
    larp_shader::emit::set_host_barycentrics(host.barycentrics);
    larp_shader::emit::set_host_ray_queries(host.ray_queries);
    let (heap, title) = crate::descriptor::host::portable_view_limits();
    larp_shader::emit::set_view_heap_limit(heap);
    larp_shader::emit::set_view_title_limit(title);
    // Decided here: asked, the layer would make this PC's host device, whose card would set
    // its own facts over the profile's.
    crate::pipeline::set_mesh_records_on(host.records);
    let corpus = corpus(&corpus_file);
    crate::pipeline::use_mesh_reads(include_str!("../../larp-game/src/mesh_reads.txt"));
    assert_settings(host);
    let mut results = Results {
        signature: super::shader_cache::host_signature(),
        shared: super::shader_cache::shared_signature(),
        revisions: larp_shader::emit::key::revisions_digest(),
        stamp: stamp(),
        corpus: corpus_id(&corpus),
        ..Results::default()
    };
    if checked_with().is_empty() && std::env::var("LARP_CHECK_AGAIN").map_or(true, |v| v.trim() != "1") {
        let kept = check_dir().join(format!("{name}.detail"));
        if let Some(before) = [&out, &kept].into_iter().find_map(|p| made_before(p, &results)) {
            write_results(&out, &before);
            eprintln!("{name}: {} programs, made before from these same sources", before.programs.len());
            return;
        }
    }
    let began = std::time::Instant::now();
    results.programs = translate_all(&corpus, crate::pipeline::mesh_records_on());
    assert_settings(host);
    results.outputs = outputs_of(&results.programs);
    write_results(&out, &results);
    eprintln!("{name}: {} programs in {:.0} s", corpus.len(), began.elapsed().as_secs_f64());
}

/// Fails unless the translator's settings are the profile's `host` (a host device made in the
/// profile's process would have set this PC's card's instead).
fn assert_settings(host: &Host) {
    use larp_shader::emit as e;
    let first_lane = host.env.iter().find(|(k, _)| *k == "LARP_PS_NONUNIFORM_FIRST_LANE").map_or(host.rdna1, |(_, v)| *v == "1");
    // (every AMD card but RDNA 1, and that one too where its driver asks for the RX 6000 workarounds)
    let heap_first_lane = host
        .env
        .iter()
        .find(|(k, _)| *k == "LARP_HEAP_FIRST_LANE")
        .map_or(host.amd && (host.rdna2 || !host.rdna1), |(_, v)| *v == "1");
    let got = (
        e::host_is_amd_now(),
        e::host_max_wave(),
        e::host_native_half(),
        e::host_barycentrics(),
        e::host_ray_queries(),
        e::amd_split_joins(),
        e::ps_nonuniform_first_lane(),
        e::heap_first_lane(),
        crate::pipeline::mesh_records_on(),
    );
    let want = (
        host.amd,
        host.max_wave,
        host.native_half,
        host.barycentrics,
        host.ray_queries,
        host.amd && !host.rdna1,
        first_lane,
        heap_first_lane,
        host.records,
    );
    assert_eq!(got, want, "{}: the translator's settings are not the profile's", host.name);
}

/// The check tool (module docs): every profile in a process of its own,
/// then the manifest, if every profile passes.
#[test]
#[ignore = "the shader cache's check tool: some minutes on every processor"]
fn translation_manifest() {
    let dir = check_dir();
    std::fs::create_dir_all(&dir).unwrap_or_else(|e| panic!("{}: {e}", dir.display()));
    let frozen = dir.join("corpus.bin");
    if !frozen.exists() {
        let from = std::env::var_os("LARP_CHECK_CORPUS")
            .expect("the first run needs LARP_CHECK_CORPUS: a cache folder's pipelines\\created-shaders.bin");
        std::fs::copy(&from, &frozen).unwrap_or_else(|e| panic!("copying the corpus: {e}"));
    }
    let corpus = corpus_id(&corpus(&frozen));
    let old = Manifest::parse(&std::fs::read_to_string(manifest_path()).unwrap_or_default());
    let last_stamp = format!("{}/{}", old.sources, old.cache_source);
    let exe = std::env::current_exe().expect("the test binary");
    let mut new = Manifest {
        sources: larp_shader::SOURCES.to_owned(),
        cache_source: env!("LARP_SHADER_CACHE_SOURCE").to_owned(),
        corpus: corpus.clone(),
        profiles: Vec::new(),
    };
    let mut failed = Vec::new();
    let mut all: Vec<(&str, Results)> = Vec::new();
    let with = checked_with();
    for host in HOSTS {
        // (with switches of its own a run writes to files no other run reads, also when it is cut short)
        let out = dir.join(format!("{}.{}", host.name, if with.is_empty() { "new" } else { "with" }));
        let status = std::process::Command::new(&exe)
            .args(["shader_manifest::translation_profile", "--exact", "--ignored", "--nocapture", "--test-threads=1"])
            .env("LARP_CHECK_PROFILE", host.name)
            .env("LARP_CHECK_CORPUS_FILE", &frozen)
            .env("LARP_CHECK_OUT", &out)
            .status()
            .expect("the profile's process");
        assert!(status.success(), "profile {} failed: {status}", host.name);
        let fresh = read_results(&out).unwrap_or_else(|| panic!("profile {} wrote no results", host.name));
        let entry = old.profiles.iter().find(|p| p.name == host.name);
        let last = read_results(&dir.join(format!("{}.detail", host.name)));
        if !with.is_empty() {
            let _ = std::fs::remove_file(&out);
            let before = last.as_ref().map(|l| &l.programs);
            let changed = fresh.programs.iter().filter(|(p, m)| before.and_then(|b| b.get(*p)).is_none_or(|b| b.out != m.out)).count();
            eprintln!("{}: with {} {changed} programs are made another way than in the stored results", host.name, with.join(", "));
        }
        match verdict(entry, last.as_ref(), &last_stamp, &corpus, &fresh) {
            Ok(said) => eprintln!("{}: passes, {said}", host.name),
            Err(why) => {
                eprintln!("{}: FAILS, {why}", host.name);
                failed.push(host.name);
            }
        }
        new.profiles.push(Profile {
            name: host.name.to_owned(),
            signature: fresh.signature.clone(),
            revisions: fresh.revisions.clone(),
            outputs: fresh.outputs.clone(),
        });
        for (other, before) in &all {
            let (differ, shared) = shared_differ(before, &fresh);
            if !differ.is_empty() {
                let shown = differ.iter().take(20).map(String::as_str).collect::<Vec<_>>().join(" ");
                eprintln!("{} and {other}: FAIL, {} programs kept once for both lights differ (`light::by_light`): {shown}", host.name, differ.len());
                failed.push(host.name);
            } else if shared != 0 {
                eprintln!("{} and {other}: {shared} of {} programs are the same and kept once", host.name, fresh.programs.len());
            }
        }
        all.push((host.name, fresh));
    }
    assert!(failed.is_empty(), "the manifest is not written; profiles failing: {failed:?}");
    if !with.is_empty() {
        return eprintln!("with {}: every profile passes; no manifest written", with.join(", "));
    }
    std::fs::write(manifest_path(), new.render()).expect("writing the manifest");
    for host in HOSTS {
        let _ = std::fs::rename(dir.join(format!("{}.new", host.name)), dir.join(format!("{}.detail", host.name)));
    }
    eprintln!("manifest written: {}", manifest_path().display());
}

/// Results of programs `(name, rules, out, [(form, digest)])`.
#[cfg(test)]
fn results(out: &str, programs: &[(&str, &str, &str, &[(&str, &str)])]) -> Results {
    Results {
        signature: "s".into(),
        shared: "both".into(),
        revisions: "r".into(),
        outputs: out.into(),
        stamp: "stamp".into(),
        corpus: "c".into(),
        programs: programs
            .iter()
            .map(|&(p, r, o, forms)| {
                let forms = forms.iter().map(|&(f, d)| (f.to_owned(), d.to_owned())).collect();
                (p.to_owned(), Made { by_light: p.starts_with("ray"), rules: r.to_owned(), out: o.to_owned(), forms })
            })
            .collect(),
    }
}

#[cfg(test)]
fn profile(sig: &str, rev: &str, out: &str) -> Profile {
    Profile { name: "p".into(), signature: sig.into(), revisions: rev.into(), outputs: out.into() }
}

#[test]
fn a_profile_passes_only_where_the_key_changes_with_what_it_makes() {
    let last = results("o1", &[("a", "r0", "x", &[]), ("b", "r0", "y", &[])]);
    // New, other settings, other revisions, unchanged: pass.
    assert!(verdict(None, None, "stamp", "c", &results("o2", &[])).is_ok());
    assert!(verdict(Some(&profile("other", "r", "o1")), None, "stamp", "c", &results("o2", &[])).is_ok());
    assert!(verdict(Some(&profile("s", "other", "o1")), None, "stamp", "c", &results("o2", &[])).is_ok());
    // An edit that changes no output keeps the epoch and revisions: the manifest is
    // rewritten for the new sources with the same key, and every entry is kept.
    assert!(verdict(Some(&profile("s", "r", "o1")), None, "stamp", "c", &results("o1", &[])).is_ok());
    // Changed with the same key: fails without the last results, and where
    // a program's rules did not change.
    assert!(verdict(Some(&profile("s", "r", "o1")), None, "stamp", "c", &results("o2", &[])).is_err());
    let code = results("o2", &[("a", "r0", "x2", &[]), ("b", "r0", "y", &[])]);
    assert!(verdict(Some(&profile("s", "r", "o1")), Some(&last), "stamp", "c", &code).unwrap_err().contains(" a"));
    // A single rule changed: only its program's output changed, and its key changes with
    // its rules digest (`shader_cache::key_of`): passes.
    let rules = results("o2", &[("a", "r1", "x2", &[]), ("b", "r0", "y", &[])]);
    assert!(verdict(Some(&profile("s", "r", "o1")), Some(&last), "stamp", "c", &rules).is_ok());
    // A rule changed with another program's output changed too: fails for that one.
    let more = results("o2", &[("a", "r1", "x2", &[]), ("b", "r0", "y2", &[])]);
    let why = verdict(Some(&profile("s", "r", "o1")), Some(&last), "stamp", "c", &more).unwrap_err();
    assert!(why.ends_with(": b (all forms)"), "{why}");
    // The last results of another verification or corpus tell nothing.
    assert!(verdict(Some(&profile("s", "r", "o1")), Some(&last), "other", "c", &rules).is_err());
    assert!(verdict(Some(&profile("s", "r", "o1")), Some(&last), "stamp", "other", &rules).is_err());
}

#[test]
fn a_change_of_the_mesh_records_alone_is_caught() {
    let forms = |records: &'static str, vs: &'static str| -> [(&'static str, &'static str); 3] {
        [("shader-mesh-records.dxil", records), ("records-vs", vs), ("records-vs-indexed", vs)]
    };
    let was = forms("m1", "v1");
    let last = results("o1", &[("mesh", "r0", "x", &was), ("pixel", "r0", "y", &[("shader.dxil", "p"), ("shader-quad-mask.dxil", "q")])]);
    let entry = profile("s", "r", "o1");
    // The records' compute program changed, nothing else: fails, and says which form.
    let records = forms("m2", "v1");
    let fresh = results("o2", &[("mesh", "r0", "x2", &records), ("pixel", "r0", "y", &[("shader.dxil", "p"), ("shader-quad-mask.dxil", "q")])]);
    let why = verdict(Some(&entry), Some(&last), "stamp", "c", &fresh).unwrap_err();
    assert!(why.contains("mesh (shader-mesh-records.dxil)"), "{why}");
    // Only the records' vertex shaders, which the cache does not keep: passes.
    let vs = forms("m1", "v2");
    let fresh = results("o2", &[("mesh", "r0", "x2", &vs), ("pixel", "r0", "y", &[("shader.dxil", "p"), ("shader-quad-mask.dxil", "q")])]);
    assert!(verdict(Some(&entry), Some(&last), "stamp", "c", &fresh).unwrap().contains("1 only in forms"));
    // A pixel program's variant alone: fails.
    let fresh = results("o2", &[("mesh", "r0", "x", &was), ("pixel", "r0", "y2", &[("shader.dxil", "p"), ("shader-quad-mask.dxil", "q2")])]);
    assert!(verdict(Some(&entry), Some(&last), "stamp", "c", &fresh).unwrap_err().contains("pixel (shader-quad-mask.dxil)"));
}

#[test]
fn a_program_kept_once_for_both_lights_must_be_the_same_with_both() {
    let made = |ray: &'static str, fog: &'static str, plain: &'static str, vs: &'static str| {
        results(
            "o",
            &[
                ("ray", "r0", "x", &[("shader.dxil", ray)]),
                ("fog", if fog == "f1" { "r1" } else { "r2" }, "y", &[("shader.dxil", fog)]),
                ("plain", "r0", "z", &[("shader-mesh-records.dxil", plain), ("records-vs", vs)]),
            ],
        )
    };
    let simple = made("a", "f1", "p", "v");
    // What the light makes, and what its rules by hash tell apart, may differ; so may what is not kept.
    assert_eq!(shared_differ(&simple, &made("b", "f2", "p", "w")), (Vec::new(), 1));
    assert_eq!(shared_differ(&simple, &made("b", "f1", "q", "v")), (vec!["plain".to_owned()], 2));
    // Other hosts share nothing.
    let other = Results { shared: "other".into(), ..made("b", "f1", "q", "v") };
    assert_eq!(shared_differ(&simple, &other), (Vec::new(), 0));
}

#[test]
fn results_read_back_with_their_forms() {
    let dir = std::env::temp_dir().join(format!("larp-manifest-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("p.detail");
    let r = results("o", &[("a", "r0", "x", &[("shader.dxil", "d1"), ("shader-quad-mask.dxil", "d2")]), ("b", "r1", "y", &[]), ("ray", "r0", "z", &[])]);
    write_results(&path, &r);
    let back = read_results(&path).unwrap();
    assert_eq!((back.shared.as_str(), back.programs["ray"].by_light, back.programs["b"].by_light), ("both", true, false));
    assert_eq!(back.programs, r.programs);
    assert_eq!((back.outputs, back.stamp, back.corpus), (r.outputs, r.stamp, r.corpus));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn results_are_taken_over_only_from_the_same_sources_settings_and_programs() {
    let dir = std::env::temp_dir().join(format!("larp-check-before-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("one.detail");
    let mut kept = results("", &[("a", "r1", "o1", &[]), ("b", "r2", "o2", &[])]);
    kept.outputs = outputs_of(&kept.programs);
    let now = || results("", &[]);
    assert!(made_before(&path, &now()).is_none(), "no file");
    write_results(&path, &kept);
    assert_eq!(made_before(&path, &now()).unwrap().programs, kept.programs);
    let others: [fn(&mut Results); 4] = [
        |r| r.stamp = "other".into(),
        |r| r.signature = "other".into(),
        |r| r.revisions = "other".into(),
        |r| r.corpus = "other".into(),
    ];
    for other in others {
        let mut now = now();
        other(&mut now);
        assert!(made_before(&path, &now).is_none());
    }
    // A file cut short: the digest of what it makes is not its own.
    let text = std::fs::read_to_string(&path).unwrap();
    std::fs::write(&path, &text[..text.find("p b").unwrap()]).unwrap();
    assert!(made_before(&path, &now()).is_none());
    let _ = std::fs::remove_dir_all(&dir);
}

/// The maxima and minima of `LARP_MAX_SHORT` are checked with NVIDIA's profiles and left alone in AMD's.
#[test]
fn the_makers_of_the_profiles_are_told() {
    let on: Vec<_> = HOSTS.iter().filter(|h| larp_shader::emit::max_short_for(Some(h.vendor()))).map(|h| h.name).collect();
    assert_eq!(on, ["gtx10-records", "rtx", "gtx10-records-traced", "rtx-simple"]);
}

/// The launcher deletes the translations of older epochs by their date (`larp_core::shaderage`).
#[test]
fn the_age_of_old_translations_is_of_the_present_epoch() {
    assert_eq!(
        larp_core::shaderage::EPOCH,
        larp_shader::emit::key::EPOCH,
        "the epoch was changed: set EPOCH and SINCE of larp-core's shaderage.rs to it and to the day of the change"
    );
}

#[test]
fn every_profile_is_named_once() {
    let names: std::collections::HashSet<_> = HOSTS.iter().map(|h| h.name).collect();
    assert_eq!(names.len(), HOSTS.len());
    // The default host and the one without mesh shaders are verified.
    assert!(HOSTS.iter().any(|h| !h.records) && HOSTS.iter().any(|h| h.records));
}
