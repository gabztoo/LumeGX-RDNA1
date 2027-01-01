//! What became of the title's programs, kept from run to run (`LGX_EARLY_KEYS`, with `LGX_PIPELINE_STORE`): a pipeline
//! is found by a key made of nothing but what the title and the host give, before a program is parsed, linked or
//! translated. The link under that key ([`Link`]) says where the compiled pipeline is kept (`lgx_vk::store::log`) and
//! what has to lie in memory for it: the samplers whose places are written into its programs. Or it
//! is the refusal the translator gave.
//!
//! The SPIR-V itself is not kept: with the compiled pipeline there nobody asks for it, and after a change of driver the
//! compiler takes 94% of the time anyway.
//!
//! **The key must know everything that changes a word of code or of state**, or pictures go wrong:
//!
//! | input of `compute` and `graphics` | where in the key |
//! |---|---|
//! | the translator, its source, its switches and the target it makes programs for | [`Wanted`]: `larp_shader::vulkan::key` of each program |
//! | how we ask it, link, settle the state, bound loops, and fill in the driver's structures | [`fixed`]: the sources here (`door::sources`) and in `lgx_vk::spirv` |
//! | the loop budget, and whether there is a page to report it in | [`fixed`] |
//! | the driver and the card, depth clipping, conservative rasterization, stencil export | [`fixed`] |
//! | the programs, with the options, signatures and limits their containers hold | [`Wanted`]: a hash of each whole container |
//! | that the pixel program runs in the console's own code, and how that is made fit for the card | [`Wanted`]: `door::code_key` |
//! | mesh or vertex, rectangles, the input layout, the state with its targets' formats and blending | [`Wanted`] |
//! | the places of samplers and budget words, which depend on what was made before where two meet | not in the key: the link has them, and is only used if this run gives out the same ones |
//!
//! None of the constants differs between runs of one build: the heap base is the start of the G slot (`G_SLOT`, 2 GiB),
//! the pages are at fixed addresses under 2^39. (The view's own address does, but no program has it: it is bound.)

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Condvar, Mutex, OnceLock};

use ash::vk;
use larp_shader::vulkan::{self, Target};
use lgx_vk::pipeline::{GraphicsState, Pipeline};
use lgx_vk::spirv::{Module, Place, Stage, state_bytes, state_of};
use lgx_vk::store::{self, log::Kind};

use super::key::Hash;
use super::spirv::{Graphics, budget, budget_slot, literal, no_tree};
use super::template::InputElement;
use crate::host::Host;

pub const EARLY_KEYS: &str = "LGX_EARLY_KEYS";

/// Whether the switch is set (read once).
pub fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| larp_core::switch::on(EARLY_KEYS))
}

/// Bytes into a hash, each with its length, so that no two lists of parts read the same.
struct Hasher(blake3::Hasher);

impl Hasher {
    fn new(tag: &str) -> Hasher {
        let mut h = Hasher(blake3::Hasher::new());
        h.part(tag.as_bytes());
        h
    }

    fn part(&mut self, b: &[u8]) {
        self.0.update(&(b.len() as u64).to_le_bytes());
        self.0.update(b);
    }

    fn end(&self) -> Hash {
        *self.0.finalize().as_bytes()
    }
}

/// What is the same for every pipeline of a run ([`fixed`]).
struct Fixed<'a> {
    /// Ours ([`super::door::sources`]), and those of `lgx_vk`.
    ours: Hash,
    sources: Vec<&'a [u8]>,
    /// The passes a program may make through its loops, and whether it can say that it spent them.
    budget: (Option<u32>, bool),
    /// The driver's version, its cache's id, the card.
    driver: (u32, [u8; 16], &'a str, &'a str),
    /// Depth clipping apart from the clamp, conservative rasterization.
    caps: [bool; 2],
}

impl Fixed<'_> {
    fn hash(&self) -> Hash {
        let Fixed { ours, sources, budget: (limit, told), driver: (version, id, card, info), caps } = self;
        let mut h = Hasher::new("lgx-early-2");
        h.part(ours);
        for s in sources {
            // (The same file with other line ends is the same file.)
            h.part(&s.iter().copied().filter(|b| *b != b'\r').collect::<Vec<u8>>());
        }
        h.part(&limit.unwrap_or(0).to_le_bytes());
        h.part(&version.to_le_bytes());
        h.part(id);
        h.part(card.as_bytes());
        h.part(info.as_bytes());
        h.part(&[u8::from(*told), u8::from(caps[0]), u8::from(caps[1])]);
        h.end()
    }
}

/// The hash of what is the same for every pipeline of this run.
fn fixed(host: &Host) -> Hash {
    static F: OnceLock<Hash> = OnceLock::new();
    *F.get_or_init(|| {
        let caps = &host.dev.caps;
        let fixed = Fixed {
            ours: super::door::sources(),
            sources: lgx_vk::spirv::SOURCES.into_iter().collect(),
            budget: (budget(), no_tree().is_some()),
            driver: (caps.driver_version, caps.cache_uuid, caps.name.as_str(), caps.driver_info.as_str()),
            caps: [caps.depth_clip, caps.conservative],
        };
        let mut hash = fixed.hash();
        if let Some(ours) = super::ours::key() {
            let mut h = Hasher::new("lgx-ours-v1");
            h.part(&hash);
            h.part(ours.as_bytes());
            hash = h.end();
        }
        hash
    })
}

/// A pipeline as it is asked for.
pub struct Wanted<'a> {
    first: &'a [u8],
    pixel: Option<&'a [u8]>,
    mesh: bool,
    rect: bool,
    masked: bool,
    layout: &'a [InputElement],
    /// None: a compute pipeline.
    state: Option<&'a GraphicsState>,
    /// The pixel program runs in the console's own code: what decides how that is made ([`super::door::code_key`]).
    code: Option<Hash>,
}

impl<'a> Wanted<'a> {
    pub fn compute(cs: &'a [u8]) -> Wanted<'a> {
        Wanted { first: cs, pixel: None, mesh: false, rect: false, masked: false, layout: &[], state: None, code: None }
    }

    pub fn graphics(g: &Graphics<'a>, state: &'a GraphicsState) -> Wanted<'a> {
        let Graphics { first, mesh, pixel, layout, rect, masked } = *g;
        Wanted { first, pixel, mesh, rect, masked, layout, state: Some(state), code: None }
    }

    /// [`Wanted::graphics`] with the pixel program in the console's own code, made as `code` says.
    pub fn in_code(g: &Graphics<'a>, state: &'a GraphicsState, code: Hash) -> Wanted<'a> {
        Wanted { code: Some(code), ..Wanted::graphics(g, state) }
    }

    /// The mesh program of `g` as a compute program, for its pixel program ([`super::spirv::half`]).
    pub fn half(g: &Graphics<'a>) -> Wanted<'a> {
        Wanted { first: g.first, pixel: g.pixel, mesh: true, rect: false, masked: false, layout: &[], state: None, code: None }
    }

    /// ([`vulkan::key`] holds the program, and says all else that its translation goes by.)
    fn key(&self, fixed: &Hash, target: &Target) -> Hash {
        let Wanted { first, pixel, mesh, rect, masked, layout, state, code } = self;
        let mut h = Hasher::new("lgx-early-pipeline");
        h.part(fixed);
        h.part(&[u8::from(*mesh), u8::from(*rect), u8::from(pixel.is_some()), u8::from(state.is_some())]);
        if *masked {
            h.part(b"quad-mask-v1");
        }
        if let Some(code) = code {
            h.part(b"in-code-v1");
            h.part(code);
        }
        if !*mesh && state.is_none() && super::spirv::by_vector(first) {
            h.part(b"by-vector-v1");
        }
        h.part(&vulkan::key(first, target));
        h.part(&pixel.map_or([0; 32], |ps| vulkan::key(ps, target)));
        h.part(&(layout.len() as u32).to_le_bytes());
        for InputElement { name, index, format, slot, offset, class, step } in *layout {
            h.part(name.as_bytes());
            h.part(&[*index, *format as u32, *slot, *offset, *class as u32, *step].map(u32::to_le_bytes).concat());
        }
        h.part(&state.map(state_bytes).unwrap_or_default());
        h.end()
    }
}

/// What a program's words count on in this run's memory.
#[derive(Default, Debug, Clone, PartialEq, Eq)]
struct Places {
    /// Slot and console words of its constant samplers.
    samplers: Vec<(u32, [u32; 4])>,
    /// The word it says in that its loops spent their budget, and the hash of its container.
    told: Vec<(u32, Hash)>,
}

/// What is kept under an early key.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Link {
    /// Why there is no such pipeline: the programs are what they are, so it stays true.
    Refused(String),
    /// The compiled pipeline's key, its stages (`VkShaderStageFlags`, 64 lanes a wave, full waves), the state it was
    /// made with (empty: compute), and the places.
    Made { key: Hash, stages: Vec<(u32, bool, bool)>, state: Vec<u8>, places: Places },
}

impl Link {
    fn bytes(&self) -> Vec<u8> {
        let mut b = Vec::new();
        let part = |b: &mut Vec<u8>, p: &[u8]| {
            b.extend((p.len() as u32).to_le_bytes());
            b.extend(p);
        };
        match self {
            Link::Refused(why) => {
                b.push(0);
                part(&mut b, why.as_bytes());
            }
            Link::Made { key, stages, state, places } => {
                b.push(1);
                b.extend(key);
                part(&mut b, state);
                b.extend([stages.len() as u8, places.samplers.len() as u8, places.told.len() as u8]);
                for (stage, wave64, full) in stages {
                    b.extend(stage.to_le_bytes());
                    b.extend([u8::from(*wave64), u8::from(*full)]);
                }
                for (slot, words) in &places.samplers {
                    b.extend(slot.to_le_bytes());
                    b.extend(words.iter().flat_map(|w| w.to_le_bytes()));
                }
                for (slot, program) in &places.told {
                    b.extend(slot.to_le_bytes());
                    b.extend(program);
                }
            }
        }
        b
    }

    fn of(b: &[u8]) -> Option<Link> {
        let mut r = Reader(b);
        let link = match r.array::<1>()?[0] {
            0 => Link::Refused(String::from_utf8(r.part()?.to_vec()).ok()?),
            1 => {
                let (key, state) = (r.array()?, r.part()?.to_vec());
                let [stages, samplers, told] = r.array::<3>()?;
                Link::Made {
                    key,
                    state,
                    stages: (0..stages).map(|_| Some((r.word()?, r.array::<1>()? != [0], r.array::<1>()? != [0]))).collect::<Option<_>>()?,
                    places: Places {
                        samplers: (0..samplers).map(|_| Some((r.word()?, [r.word()?, r.word()?, r.word()?, r.word()?]))).collect::<Option<_>>()?,
                        told: (0..told).map(|_| Some((r.word()?, r.array()?))).collect::<Option<_>>()?,
                    },
                }
            }
            _ => return None,
        };
        r.0.is_empty().then_some(link)
    }
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn array<const N: usize>(&mut self) -> Option<[u8; N]> {
        let (a, rest) = self.0.split_first_chunk::<N>()?;
        self.0 = rest;
        Some(*a)
    }

    fn word(&mut self) -> Option<u32> {
        self.array().map(u32::from_le_bytes)
    }

    /// Bytes with their count in front.
    fn part(&mut self) -> Option<&'a [u8]> {
        let n = self.word()? as usize;
        let (part, rest) = self.0.split_at_checked(n)?;
        self.0 = rest;
        Some(part)
    }
}

/// What the making of a pipeline on this thread has come to so far.
#[derive(Default)]
struct Notes {
    places: Places,
    /// It went without something for want of room, or failed at the driver: not for what the programs are.
    passing: bool,
    made: Option<(Place, Vec<u8>)>,
}

impl Notes {
    /// The link to keep of a making that ended with `refusal`, if any.
    fn link(self, refusal: Option<&String>) -> Option<Link> {
        // (More than a byte counts is no program of the title's; it is translated each time.)
        let few = [self.places.samplers.len(), self.places.told.len()].iter().all(|&n| n <= 255);
        match (refusal, self.made) {
            _ if self.passing => None,
            (Some(why), _) => Some(Link::Refused(why.clone())),
            (None, Some((place, state))) if few => {
                let stages = place.stages.iter().map(|s| (s.stage.as_raw(), s.wave64, s.full)).collect();
                Some(Link::Made { key: place.key, stages, state, places: self.places })
            }
            _ => None,
        }
    }
}

thread_local! {
    static NOTES: RefCell<Notes> = RefCell::default();
}

/// Notes something of the pipeline being made on this thread, where links are kept.
fn note(f: impl FnOnce(&mut Notes)) {
    if store::log().is_some() {
        NOTES.with_borrow_mut(f);
    }
}

/// The program being made has the sampler `words` in `slot` (None: there was no slot left).
pub fn note_sampler(slot: Option<u32>, words: [u32; 4]) {
    note(|n| match slot {
        Some(slot) => n.places.samplers.push((slot, words)),
        None => n.passing = true,
    });
}

/// It says in word `slot` that the loops of `program` spent their budget.
pub fn note_told(slot: u32, program: &Hash) {
    note(|n| n.places.told.push((slot, *program)));
}

/// The driver's pipeline of `modules`: the last step of a making.
pub fn pipeline(host: &Host, modules: &[Module], state: Option<&GraphicsState>) -> Result<Pipeline, String> {
    placed(host, modules, state).map(|(p, _)| p)
}

/// [`pipeline`], and what its binary is kept under.
pub fn placed(host: &Host, modules: &[Module], state: Option<&GraphicsState>) -> Result<(Pipeline, Option<lgx_vk::store::Key>), String> {
    let made = lgx_vk::spirv::pipeline_keyed(&host.dev, modules, state, 0).map_err(|e| e.to_string());
    if made.is_err() {
        note(|n| n.passing = true);
    }
    let (pipeline, place) = made?;
    let key = place.as_ref().map(|p| p.key);
    if let Some(place) = place {
        note(|n| n.made = Some((place, state.map(state_bytes).unwrap_or_default())));
    }
    Ok((pipeline, key))
}

/// The pipeline being made on this thread was made with `state` and is kept at `place`.
pub fn note_kept(place: Option<Place>, state: &GraphicsState) {
    if let Some(place) = place {
        note(|n| n.made = Some((place, state_bytes(state))));
    }
}

/// Whether what a link counts on lies in this run where it did when the link was made; it is put there if nothing is
/// there yet.
fn in_place(host: &Host, p: &Places) -> bool {
    p.samplers.iter().all(|(slot, words)| literal(host, *words) == Some(*slot))
        && p.told.iter().all(|(slot, program)| budget_slot(program) == *slot)
}

/// The pipeline a link leads to, or its refusal; None if it leads nowhere in this run.
fn followed(host: &Host, link: &Link) -> Option<Result<Pipeline, String>> {
    let (key, stages, state, places) = match link {
        Link::Refused(why) => return Some(Err(why.clone())),
        Link::Made { key, stages, state, places } => (key, stages, state, places),
    };
    let state = if state.is_empty() { None } else { Some(state_of(state)?) };
    if !in_place(host, places) {
        return None;
    }
    let stages = stages.iter().map(|&(stage, wave64, full)| Stage { stage: vk::ShaderStageFlags::from_raw(stage), wave64, full }).collect();
    lgx_vk::spirv::kept(&host.dev, &Place { key: *key, stages }, state.as_ref()).map(Ok)
}

/// Results by key, each made once: who asks for one that is being made waits for it.
struct Shared<T> {
    /// None: being made.
    all: Mutex<HashMap<Hash, Option<T>>>,
    done: Condvar,
}

impl<T: Clone> Shared<T> {
    fn new() -> Shared<T> {
        Shared { all: Mutex::new(HashMap::new()), done: Condvar::new() }
    }

    fn put(&self, key: &Hash, value: Option<T>) {
        let mut all = self.all.lock().unwrap_or_else(|e| e.into_inner());
        match value {
            Some(v) => _ = all.insert(*key, Some(v)),
            None => _ = all.remove(key),
        }
        self.done.notify_all();
    }

    /// The result under `key`, made by `make` if there is none; it stays if `make` says so. (The lock is not held
    /// meanwhile.)
    fn get(&self, key: &Hash, make: impl FnOnce() -> (T, bool)) -> T {
        {
            let mut all = self.all.lock().unwrap_or_else(|e| e.into_inner());
            loop {
                match all.get(key) {
                    Some(Some(v)) => return v.clone(),
                    Some(None) => all = self.done.wait(all).unwrap_or_else(|e| e.into_inner()),
                    None => break,
                }
            }
            all.insert(*key, None);
        }
        // If `make` panics, the next one tries.
        struct Making<'a, T: Clone>(&'a Shared<T>, &'a Hash, Option<T>);
        impl<T: Clone> Drop for Making<'_, T> {
            fn drop(&mut self) {
                self.0.put(self.1, self.2.take());
            }
        }
        let mut making = Making(self, key, None);
        let (v, stays) = make();
        making.2 = stays.then(|| v.clone());
        v
    }
}

/// Pipelines found by their early key, and made from their programs, in this run.
static FOUND: AtomicU64 = AtomicU64::new(0);
static FRESH: AtomicU64 = AtomicU64::new(0);

/// ([`FOUND`], [`FRESH`]).
pub fn counts() -> (u64, u64) {
    (FOUND.load(Ordering::Relaxed), FRESH.load(Ordering::Relaxed))
}

fn count(found: bool) {
    (if found { &FOUND } else { &FRESH }).fetch_add(1, Ordering::Relaxed);
    let (found, fresh) = counts();
    if (found + fresh).is_multiple_of(1024) || (found + fresh) == 1 {
        tracing::info!(found, translated = fresh, "lgx pso: pipelines by their early keys ({EARLY_KEYS})");
    }
}

/// What `decide` finds, kept under `key` for this run, and for later ones where links are. (As a refusal, for no reason where
/// it is none.)
pub fn decided(key: &Hash, decide: impl FnOnce() -> Result<(), String>) -> Result<(), String> {
    static DECIDED: OnceLock<Shared<Result<(), String>>> = OnceLock::new();
    DECIDED.get_or_init(Shared::new).get(key, || {
        let log = store::log();
        if let Some(Link::Refused(why)) = log.and_then(|l| l.get(Kind::Link, key)).and_then(|b| Link::of(&b)) {
            return (if why.is_empty() { Ok(()) } else { Err(why) }, true);
        }
        let found = decide();
        if let Some(log) = log {
            log.put(Kind::Link, key, Link::Refused(found.as_ref().err().cloned().unwrap_or_default()).bytes());
        }
        (found, true)
    })
}

/// The pipeline `wanted`: the one this run has already, or by its link, or by `fresh`, whose outcome is then kept.
/// Without early keys just `fresh`. Not `by_link`: something else is made of the programs beside it, which no link has.
///
/// Equal pipelines of the title's share one of the driver's, which nobody destroys. The table of them has no limit for
/// that reason: it is as long as the pipelines are many.
pub fn made(host: &Host, wanted: &Wanted, by_link: bool, fresh: impl FnOnce() -> Result<Pipeline, String>) -> Result<Pipeline, String> {
    static MADE: OnceLock<Shared<Result<vk::Pipeline, String>>> = OnceLock::new();
    // (`LGX_SPV_OUT`: a test wants the modules, not pipelines.)
    if cfg!(test) && std::env::var_os("LGX_SPV_OUT").is_some() {
        return fresh();
    }
    let Some(log) = store::log() else { return fresh() };
    let key = wanted.key(&fixed(host), super::door::target(host)?);
    let raw = MADE.get_or_init(Shared::new).get(&key, || {
        let link = if by_link { log.get(Kind::Link, &key).and_then(|b| Link::of(&b)) } else { None };
        if let Some(made) = link.as_ref().and_then(|l| followed(host, l)) {
            count(true);
            #[cfg(test)]
            if std::env::var_os("LGX_CHECK_LINKS").is_some() {
                // The key is a hash of every word of the modules and of the state: equal links, equal words.
                NOTES.set(Notes::default());
                let again = fresh();
                assert_eq!(NOTES.take().link(again.as_ref().err()), link, "a kept link is not what its programs become now");
            }
            return (made.map(|p| p.raw), true);
        }
        count(false);
        NOTES.set(Notes::default());
        let made = fresh();
        let notes = NOTES.take();
        let passing = notes.passing;
        if let Some(link) = notes.link(made.as_ref().err()) {
            log.put(Kind::Link, &key, link.bytes());
        }
        let stays = made.is_ok() || !passing;
        (made.map(|p| p.raw), stays)
    })?;
    Ok(lgx_vk::spirv::of_raw(raw, wanted.state.is_none()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use lgx_vk::pipeline::Blend;

    fn all_differ(mut keys: Vec<Hash>) {
        let n = keys.len();
        keys.sort_unstable();
        keys.dedup();
        assert_eq!(keys.len(), n);
    }

    /// Whatever is the same for a whole run gives other keys when it differs.
    #[test]
    fn a_change_of_sources_budget_or_driver_changes_every_key() {
        let of = |f: &dyn Fn(&mut Fixed<'static>)| {
            let mut fixed = Fixed {
                ours: [3; 32],
                sources: vec![b"one", b"two"],
                budget: (None, true),
                driver: (1, [2; 16], "card", "driver"),
                caps: [true, true],
            };
            f(&mut fixed);
            fixed.hash()
        };
        all_differ(vec![
            of(&|_| {}),
            of(&|f| f.ours = [4; 32]),
            of(&|f| f.sources = vec![b"one", b"twp"]),
            of(&|f| f.sources = vec![b"onet", b"wo"]),
            of(&|f| f.budget.0 = Some(16384)),
            of(&|f| f.budget.1 = false),
            of(&|f| f.driver.0 = 2),
            of(&|f| f.driver.1[15] = 0),
            of(&|f| f.driver.2 = "other"),
            of(&|f| f.driver.3 = "other"),
            of(&|f| f.caps[0] = false),
            of(&|f| f.caps[1] = false),
        ]);
        assert_eq!(of(&|f| f.sources = vec![b"a\r\nb"]), of(&|f| f.sources = vec![b"a\nb"]));
    }

    #[test]
    fn the_key_differs_with_everything_a_pipeline_is_asked_for_with() {
        let element = InputElement { name: "POSITION".into(), index: 0, format: 2, slot: 0, offset: 0, class: 0, step: 0 };
        let with = |f: &dyn Fn(&mut InputElement)| {
            let mut e = element.clone();
            f(&mut e);
            e
        };
        let layouts = [
            vec![element.clone()],
            vec![],
            vec![element.clone(), element.clone()],
            vec![with(&|e| e.name = "POSITIOM".into())],
            vec![with(&|e| e.index = 1)],
            vec![with(&|e| e.format = 3)],
            vec![with(&|e| e.slot = 1)],
            vec![with(&|e| e.offset = 1)],
            vec![with(&|e| e.class = 1)],
            vec![with(&|e| e.step = 1)],
        ];
        // (`lgx_vk::spirv` tests every field of the state.)
        let state = GraphicsState::simple(vk::Format::R8G8B8A8_UNORM, Blend::OPAQUE);
        let other = GraphicsState::simple(vk::Format::R8G8B8A8_UINT, Blend::OPAQUE);
        let base = || Wanted { first: b"vertex", pixel: Some(b"pixel"), mesh: false, rect: false, masked: false, layout: &layouts[0], state: Some(&state), code: None };
        let mut wanted: Vec<Wanted> = layouts.iter().map(|l| Wanted { layout: l, ..base() }).collect();
        wanted.push(Wanted { first: b"verteX", ..base() });
        wanted.push(Wanted { pixel: Some(b"pixeL"), ..base() });
        wanted.push(Wanted { pixel: Some(b""), ..base() });
        wanted.push(Wanted { pixel: None, ..base() });
        wanted.push(Wanted { mesh: true, ..base() });
        wanted.push(Wanted { rect: true, ..base() });
        wanted.push(Wanted { masked: true, ..base() });
        wanted.push(Wanted { code: Some([1; 32]), ..base() });
        wanted.push(Wanted { code: Some([2; 32]), ..base() });
        wanted.push(Wanted { state: Some(&other), ..base() });
        wanted.push(Wanted::compute(b"vertex"));
        let t = Target::RX_5000;
        let mut keys: Vec<Hash> = wanted.iter().map(|w| w.key(&[1; 32], &t)).collect();
        keys.push(base().key(&[2; 32], &t));
        keys.push(base().key(&[1; 32], &Target { rdna1: false, ..t }));
        all_differ(keys);
        assert_eq!(base().key(&[1; 32], &t), wanted[0].key(&[1; 32], &t));
    }

    fn some_link() -> Link {
        let places = Places { samplers: vec![(300, [1, 2, 3, 4]), (301, [5; 4])], told: vec![(7, [8; 32])] };
        Link::Made { key: [3; 32], stages: vec![(1, false, false), (16, true, true)], state: vec![1, 2, 3, 4], places }
    }

    #[test]
    fn links_come_back_from_their_bytes_and_cut_ones_do_not() {
        let compute = Link::Made { key: [4; 32], stages: vec![(32, true, true)], state: Vec::new(), places: Places::default() };
        for link in [some_link(), compute, Link::Refused("exports not told".into())] {
            let b = link.bytes();
            assert_eq!(Link::of(&b).unwrap(), link);
            assert!((0..b.len()).all(|n| Link::of(&b[..n]).is_none()));
            assert!(Link::of(&[&b[..], &[0]].concat()).is_none());
        }
    }

    /// A refusal for what the programs are is kept, one for want of room or of the driver's is not; nor is a pipeline
    /// that went without something.
    #[test]
    fn only_lasting_outcomes_are_kept() {
        let why = "a pixel input with no export of its row".to_string();
        let place = || Some((Place { key: [3; 32], stages: vec![Stage { stage: vk::ShaderStageFlags::COMPUTE, wave64: true, full: false }] }, Vec::new()));
        assert_eq!(Notes::default().link(Some(&why)), Some(Link::Refused(why.clone())));
        assert_eq!(Notes { passing: true, ..Default::default() }.link(Some(&why)), None);
        assert!(matches!(Notes { made: place(), ..Default::default() }.link(None), Some(Link::Made { key, .. }) if key == [3; 32]));
        assert_eq!(Notes { made: place(), passing: true, ..Default::default() }.link(None), None);
        // (Made, but the driver did not give its data out.)
        assert_eq!(Notes::default().link(None), None);
    }

    #[test]
    fn two_workers_that_ask_for_one_pipeline_make_it_once() {
        let (shared, times) = (Shared::<u32>::new(), AtomicU64::new(0));
        let make = |stays| {
            times.fetch_add(1, Ordering::Relaxed);
            std::thread::sleep(std::time::Duration::from_millis(50));
            (7, stays)
        };
        std::thread::scope(|s| {
            for _ in 0..8 {
                s.spawn(|| assert_eq!(shared.get(&[1; 32], || make(true)), 7));
            }
        });
        assert_eq!(times.load(Ordering::Relaxed), 1);
        // One that does not stay is made again, and so is one whose making panicked: nobody waits for it for ever.
        shared.get(&[2; 32], || make(false));
        shared.get(&[2; 32], || make(true));
        assert_eq!(times.load(Ordering::Relaxed), 3);
        let fell = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| shared.get(&[3; 32], || panic!("a making that fails"))));
        assert!(fell.is_err());
        assert_eq!(shared.get(&[3; 32], || make(true)), 7);
    }
}
