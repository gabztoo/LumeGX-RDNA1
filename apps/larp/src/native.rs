//! The native recorder in the title (`LARP_NATIVE=1`, off by default; `larp_native`): its hooks.
//!
//! The title's ten draw functions and its three dispatches into a graphics context are hooked. A draw or dispatch is made by
//! the recorder from the title's context; the title's function, its flush and its fill of tables do not run. With `LARP_NATIVE=sun` only the draws of the sun's shadow
//! cascades are, whose own function is hooked too; everywhere else the draw functions go on as they were.

use std::cell::{Cell, RefCell};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use larp_native::border::{Lists, Work};
use larp_native::context::Context;
use larp_native::cut::{CUTS, SUN_CASCADE};
use larp_native::pass::{self, COUNTS, Side, Tally};
use larp_native::recorder::{Did, Recorder};
use larp_native::title::{FUNCTIONS, Title};

const DRAWS: usize = 10;
const CALLS: usize = CUTS.len();

static TITLE: OnceLock<Title> = OnceLock::new();
/// The title's functions as they were.
static DRAW: [AtomicUsize; CALLS] = [const { AtomicUsize::new(0) }; CALLS];
static CASCADE: AtomicUsize = AtomicUsize::new(0);
/// Every draw and dispatch is the recorder's.
static ALL: AtomicBool = AtomicBool::new(false);
/// After so many draws a thread adds its counts to all.
const PART: u64 = 1 << 14;

#[derive(Default)]
struct Ours {
    recorder: Recorder,
    tally: Tally,
}

thread_local! {
    static OURS: RefCell<Ours> = RefCell::default();
    /// The title drew by itself while a draw of ours was under way.
    static BETWEEN: Cell<bool> = const { Cell::new(false) };
}

type Draw = extern "system" fn(u64, u64, u64, u64, u64) -> u64;
type Pass = extern "system" fn(u64, u64, u64) -> u64;

/// In place of function `N` of [`CUTS`]: (context, up to four arguments).
extern "system" fn draw<const N: usize>(context: u64, a: u64, b: u64, c: u64, d: u64) -> u64 {
    if (ALL.load(Ordering::Relaxed) || pass::now() == Side::Sun) && ours(N, context, [a, b, c, d]) {
        return 0;
    }
    // SAFETY: stored before the hook could be reached; the title's own arguments (one it has not is not read).
    let original: Draw = unsafe { std::mem::transmute(DRAW[N].load(Ordering::Acquire)) };
    original(context, a, b, c, d)
}

/// The recorder's draw. False: the title's function has to make it.
fn ours(n: usize, context: u64, arguments: [u64; 4]) -> bool {
    let Some(title) = TITLE.get() else { return false };
    OURS.with(|o| {
        let Ok(mut o) = o.try_borrow_mut() else {
            BETWEEN.set(true);
            return false;
        };
        let Ours { recorder, tally } = &mut *o;
        // SAFETY: the context the title draws with, on the thread that records with it.
        let c = unsafe { Context::at(context) };
        let work = title.work(n, arguments);
        let did = if larp_hle::lgx::on() {
            made(recorder, title, c, n, work, &mut lgx_gpu::rec::native::Lent)
        } else {
            made(recorder, title, c, n, work, &mut larp_gpu::list::native::Lent)
        };
        if BETWEEN.take() {
            recorder.forget();
        }
        match did {
            Did::Drawn => {}
            Did::NoPipeline => tally.no_pipeline += 1,
            Did::Back(why) => {
                tally.back[why as usize] += 1;
                return false;
            }
        }
        tally.draws += 1;
        tally.kinds[CUTS[n].kind as usize] += 1;
        if tally.draws >= PART {
            counted(std::mem::take(tally));
        }
        true
    })
}

fn made(recorder: &mut Recorder, title: &Title, c: Context, n: usize, work: Work, lists: &mut impl Lists) -> Did {
    if n < DRAWS { recorder.draw(title, c, work, lists) } else { recorder.dispatch(title, c, work, lists) }
}

/// A thread's counts to all, and a line of them now and then.
fn counted(tally: Tally) {
    let parts = COUNTS.add(&tally);
    if parts.is_power_of_two() && parts >= 4 {
        if larp_hle::lgx::on() {
            tracing::info!("native recorder: {}", COUNTS.line());
            return;
        }
        tracing::info!("native recorder: {}; {}", COUNTS.line(), larp_gpu::list::native::line());
        if let Some(line) = larp_gpu::carry::line() {
            tracing::info!("native recorder: {line}");
        }
    }
}

/// In place of the drawing of one of the sun's cascades: `(phase, cascade, ..)`.
extern "system" fn cascade(phase: u64, cascade: u64, third: u64) -> u64 {
    // SAFETY: stored before the hook could be reached; the title's own arguments.
    let original: Pass = unsafe { std::mem::transmute(CASCADE.load(Ordering::Acquire)) };
    OURS.with(|o| o.borrow_mut().recorder.enter());
    let result = {
        let _within = pass::enter(Side::Sun);
        original(phase, cascade, third)
    };
    let tally = OURS.with(|o| {
        let mut o = o.borrow_mut();
        if larp_hle::lgx::on() {
            o.recorder.leave(&mut lgx_gpu::rec::native::Lent);
        } else {
            o.recorder.leave(&mut larp_gpu::list::native::Lent);
        }
        std::mem::take(&mut o.tally)
    });
    counted(tally);
    result
}

/// Whether every function the recorder stands in for or calls is, byte for byte, the one it was written for.
fn known(base: usize) -> Result<(), u32> {
    let all = CUTS.iter().chain([&SUN_CASCADE]).map(|c| (c.rva, c.entry)).chain(FUNCTIONS.iter().map(|f| (f.rva, f.entry)));
    for (rva, entry) in all {
        // SAFETY: the title's image of a known build is mapped at `base`, larger than any of these.
        if unsafe { std::slice::from_raw_parts((base + rva as usize) as *const u8, entry.len()) } != entry {
            return Err(rva);
        }
    }
    Ok(())
}

/// Puts the hooks in, all or none in effect: which draws are ours is said behind the last. Before the title runs,
/// and before any other hook on these functions.
pub fn install(blake3_hex: &str, base: usize) {
    let side = larp_native::choice::side();
    if side == Side::Lists {
        return;
    }
    const WITHOUT: &str = "the game is drawn as always";
    if larp_game::hooks::hooks(blake3_hex).is_none_or(|h| h.cascades.is_none()) {
        tracing::warn!("native recorder: not known for this build of the game; {WITHOUT}");
        return;
    }
    if let Err(rva) = known(base) {
        tracing::warn!("native recorder: other code at title+{rva:#x}; {WITHOUT}");
        return;
    }
    // SAFETY: the one supported build, by the look above.
    TITLE.get_or_init(|| unsafe { Title::of(base) });
    let hooks: [Draw; CALLS] = [
        draw::<0>, draw::<1>, draw::<2>, draw::<3>, draw::<4>, draw::<5>, draw::<6>, draw::<7>, draw::<8>, draw::<9>, draw::<10>,
        draw::<11>, draw::<12>,
    ];
    // (In the sun's cascades alone the dispatches stay the title's.)
    let ours = if side == Side::Native { CALLS } else { DRAWS };
    let draws = CUTS[..ours].iter().zip(hooks).zip(&DRAW).map(|((c, hook), original)| (c, hook as usize, original));
    let sun = (side == Side::Sun).then_some((&SUN_CASCADE, cascade as *const () as usize, &CASCADE));
    for (c, hook, original) in draws.chain(sun) {
        // SAFETY: the start of a function of this build, whose first bytes are pushes alone; no title code runs yet.
        if let Err(e) = unsafe { larp_loader::detour(base + c.rva as usize, c.entry, &[], hook, original) } {
            tracing::warn!("native recorder: hook at title+{:#x} not placed: {e}; {WITHOUT}", c.rva);
            return;
        }
    }
    ALL.store(side == Side::Native, Ordering::Relaxed);
    tracing::info!("native recorder: it draws {} (LARP_NATIVE)", if side == Side::Native { "everything" } else { "the sun's shadow cascades alone" });
}
