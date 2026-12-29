//! Swaps AMD's frame-interpolation passes for ours (`patches/fsr3-*.patch`,
//! compiled by `build.rs` from FidelityFX SDK v2.4.0) while a context is made
//! ([`creating`]), by hooking the device's `CreateComputePipelineState`.
//! AMD's passes are found by their DXBC checksums in the shipped
//! `amd_fidelityfx_framegeneration_dx12.dll` 4.0.2.4555 (FidelityFX SDK
//! v2.4.0), whose frame generation 3.1.6 is; AMD's driver (`amdxcffx64.dll`)
//! has the same twelve. Ours keep AMD's root signatures.

use std::cell::Cell;
use std::ffi::c_void;
use std::mem::ManuallyDrop;
use std::sync::Mutex;
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::Ordering::{Acquire, Release};

use windows::Win32::Graphics::Direct3D12::{
    D3D12_COMPUTE_PIPELINE_STATE_DESC, D3D12_SHADER_BYTECODE, ID3D12Device, ID3D12Device_Vtbl,
};
use windows::core::{GUID, HRESULT, Interface};
use windows_sys::Win32::System::Memory::{PAGE_READWRITE, VirtualProtect};

/// The disocclusion pass's permutations; only the depth direction matters.
const DISOCCLUSION: [u128; 8] = [
    0x65ea28952e20124c42d0b201d611f697,
    0x69066bbea278225532180a1ba949bc87,
    0x5083f9e65fa2b31cbfd747e42eac194a,
    0x965cde2b6e2c1a2c8ed242273a8d0c3e,
    0x6c946cbe30564cf4b25f560b8d1b24ff,
    0xaacc252bfd9144d0c612990c36bc794b,
    0xb6f7960897972fe0b433c3bade10d412,
    0x40500befd1463504f09f589f7c3f93de,
];

/// The interpolation pass's permutations; none changes what it does.
const INTERPOLATION: [u128; 4] = [
    0x42087d2125b40d15faf70440a3b81524,
    0xb95690a05f2a575a6b8dc591b5f24ee4,
    0x857e089c7bff8ca919a3ef6d20f5458c,
    0x28d8b64d8cde6d69353fda45537b1c44,
];

/// The other passes that know which moment is made: the setup, the depth as it is then and the game's vectors as
/// they lie then.
const SETUP: [u128; 4] = [
    0x83d8862a60e1df9ee506fcd7b6d72f67,
    0x22c0b5a43d1c560868ba2488409c7b25,
    0xd004a1cda3e89331a674b7744bfb9f28,
    0x01b70203935cf0dea5175c723d3966bd,
];
const DEPTH: [u128; 8] = [
    0xbe7a1ebc850dbffe773f37b561064a51,
    0x5b3169593dd5b9427504ef2a863b8163,
    0x1c597a9400064cd02ff204b8660687ef,
    0xb8705d643a48953deaec023660249e19,
    0xa911a812a3a8cd6c67c85729e38457d8,
    0xba811aeae065857fc0272422ec4bb976,
    0xf41b67734058859d66844baa5b7d41af,
    0xa43f8d613899feaa9cd1834673e03aea,
];
const VECTORS: [u128; 4] = [
    0xc6e620678b70018fe12506daf742bdf4,
    0xdd678a1ee3f931e29cee1ae6ec1afb27,
    0x3521099d05e142f1a038c1e07bc7849e,
    0x2a7430d14a272a2da74f3d6e9ee0b0b1,
];

/// The optical flow and its field, eight passes of four permutations each: nothing in their place.
const FLOW: [[u128; 4]; 8] = [
    [
        0xcf54c50b6cb8899ac2c02548de5bd264,
        0x4bf10e69d51f14c6165ac8cb658ac133,
        0xa8511e3851e1cd84420c4c48be3b8b1f,
        0x269733e6952d64cf4ffb6a512268a35b,
    ],
    [
        0x2cd615172d4bca18ccd6b5cf25fb286c,
        0x71165594fb3b8f9b569d4c93bf6bd511,
        0x945d5eb7172023d35611130bb1deeeb3,
        0xaeaf4a80a01591a7bfdbdd6d92288834,
    ],
    [
        0xc9c02a0472d2d842d74728fe8aa527f1,
        0x967ae5beba920a1fd6fc382979ad1ac0,
        0x0d7c446718f42aa70141557fef721b3d,
        0x78abc6b75987baf2fb0c0712709a850c,
    ],
    [
        0x619b248e53d9c8f129a328e9affdca98,
        0x544d1d437c7a2135ae07397b04a9bf9f,
        0x846b880b95608b4171e62e0a7a905342,
        0x4baa81e1d84e5a23c0cc698e054272eb,
    ],
    [
        0xd9c26023d74741ecd054ef9cd31ea269,
        0x9cbb808d66aa5ab25744569c41076714,
        0x6b07b2be0e21995b863b1afaef2b8d2a,
        0x35b456cec68e5c55a6452779098699cd,
    ],
    [
        0x320389815ba3aafc2272e127d92a80c1,
        0x548ecbd502fc6318302fdeb9acde9e3e,
        0x7400287f5d1603483c7b43a05721f902,
        0xaaa3a2dc53509f83079d1119a3186b06,
    ],
    [
        0xfa4181a35e38365ed459dcef1a29fef5,
        0x154cf3ce33d23aaf66e68482a66e889b,
        0xac8d968caf42c2512bcb31f12e71cca8,
        0xca5c2e3cf66a0231ce5ae568879c6621,
    ],
    [
        0xa439f486578fe3c117b7c9ad34f9c0d8,
        0xb553d0ee99c09525a34f2f31369c5842,
        0x0642e4a255226dd07cd464928141eead,
        0xcc1a495e57a56c16adebe768b1ad2ab4,
    ],
];

static DISOCCLUSION_STANDARD: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/disocclusion.dxil"));
static DISOCCLUSION_INVERTED: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/disocclusion-inverted.dxil"));
static INTERPOLATION_EDGE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/interpolation.dxil"));
static INTERPOLATION_PLAIN: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/interpolation-no-edge.dxil"));
// The same four with `LARP_FG_CAR_LOW_FPS`'s changes (`patches/fsr3-car-low-fps.patch`).
static DISOCCLUSION_STANDARD_LOW_FPS: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/disocclusion-low-fps.dxil"));
static DISOCCLUSION_INVERTED_LOW_FPS: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/disocclusion-inverted-low-fps.dxil"));
static INTERPOLATION_EDGE_LOW_FPS: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/interpolation-low-fps.dxil"));
static INTERPOLATION_PLAIN_LOW_FPS: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/interpolation-no-edge-low-fps.dxil"));

// For a picture of any moment ([`Wanted::moment`]; `patches/fsr3-any-moment.patch`).
static MOMENT_SETUP: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/moment-setup.dxil"));
static MOMENT_DEPTH: [&[u8]; 2] = [
    include_bytes!(concat!(env!("OUT_DIR"), "/moment-depth.dxil")),
    include_bytes!(concat!(env!("OUT_DIR"), "/moment-depth-inverted.dxil")),
];
static MOMENT_VECTORS: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/moment-vectors.dxil"));
static MOMENT_DISOCCLUSION: [&[u8]; 2] = [
    include_bytes!(concat!(env!("OUT_DIR"), "/moment-disocclusion.dxil")),
    include_bytes!(concat!(env!("OUT_DIR"), "/moment-disocclusion-inverted.dxil")),
];
static MOMENT_INTERPOLATION: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/moment-interpolation.dxil"));
static MOMENT_NOTHING: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/moment-nothing.dxil"));

/// In [`Passes::moment`]: a pass of ours was refused, and AMD's stands in its place.
const MOMENT_REFUSED: u32 = 1 << 31;

/// The passes a context for any moment has of ours: five, and nothing for each of [`FLOW`]'s.
const MOMENT_PASSES: u32 = 5 + FLOW.len() as u32;

/// Ours for AMD's pass `hash` in a context for any moment, and its place among [`MOMENT_PASSES`].
fn moment_for(hash: u128, inverted: bool) -> Option<(&'static [u8], u32)> {
    let depth = usize::from(inverted);
    let own = [
        (&SETUP[..], MOMENT_SETUP),
        (&DEPTH, MOMENT_DEPTH[depth]),
        (&VECTORS, MOMENT_VECTORS),
        (&DISOCCLUSION, MOMENT_DISOCCLUSION[depth]),
        (&INTERPOLATION, MOMENT_INTERPOLATION),
    ];
    let flow = FLOW.iter().map(|theirs| (&theirs[..], MOMENT_NOTHING));
    own.into_iter().chain(flow).zip(0..).find(|((theirs, _), _)| theirs.contains(&hash)).map(|((_, ours), at)| (ours, at))
}

/// Whether this build has our passes: `build.rs` leaves each empty when built without the
/// FidelityFX SDK's files.
pub(crate) fn built() -> bool {
    compiled(&all())
}

/// Every pass `build.rs` compiles (read from the statics, so each is the
/// static's own bytes).
fn all() -> [&'static [u8]; 16] {
    [
        DISOCCLUSION_STANDARD,
        DISOCCLUSION_INVERTED,
        INTERPOLATION_EDGE,
        INTERPOLATION_PLAIN,
        DISOCCLUSION_STANDARD_LOW_FPS,
        DISOCCLUSION_INVERTED_LOW_FPS,
        INTERPOLATION_EDGE_LOW_FPS,
        INTERPOLATION_PLAIN_LOW_FPS,
        MOMENT_SETUP,
        MOMENT_DEPTH[0],
        MOMENT_DEPTH[1],
        MOMENT_VECTORS,
        MOMENT_DISOCCLUSION[0],
        MOMENT_DISOCCLUSION[1],
        MOMENT_INTERPOLATION,
        MOMENT_NOTHING,
    ]
}

/// Ours for the disocclusion pass: by the depth's direction, with the low
/// frame rate changes or not.
fn disocclusion_for(inverted: bool, low_fps: bool) -> &'static [u8] {
    match (inverted, low_fps) {
        (false, false) => DISOCCLUSION_STANDARD,
        (true, false) => DISOCCLUSION_INVERTED,
        (false, true) => DISOCCLUSION_STANDARD_LOW_FPS,
        (true, true) => DISOCCLUSION_INVERTED_LOW_FPS,
    }
}

/// Ours for the interpolation pass: with the edge fade or not, with the low
/// frame rate changes or not.
fn interpolation_for(edge: bool, low_fps: bool) -> &'static [u8] {
    match (edge, low_fps) {
        (true, false) => INTERPOLATION_EDGE,
        (false, false) => INTERPOLATION_PLAIN,
        (true, true) => INTERPOLATION_EDGE_LOW_FPS,
        (false, true) => INTERPOLATION_PLAIN_LOW_FPS,
    }
}

/// Whether every one of `passes` was compiled: an empty pass was not.
fn compiled(passes: &[&[u8]]) -> bool {
    passes.iter().all(|pass| !pass.is_empty())
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Wanted {
    pub(crate) car: bool,
    pub(crate) edge: bool,
    /// The car fix's low frame rate changes (`LARP_FG_CAR_LOW_FPS`); only
    /// with `car`.
    pub(crate) low_fps: bool,
    /// The passes for a picture of any moment, for a context of [`crate::fsrfg`]'s that makes those. They have
    /// the car fix in them whether it is wanted or not (`car`: whether they are given its mask), and neither
    /// the edge fade nor `low_fps`: what these are for is done another way there.
    pub(crate) moment: bool,
}

impl Wanted {
    pub(crate) fn any(self) -> bool {
        self.car || self.edge || self.moment
    }
}

/// Which of AMD's passes were swapped for ours.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Passes {
    pub(crate) disocclusion: bool,
    pub(crate) interpolation: bool,
    /// A bit for each of [`MOMENT_PASSES`].
    pub(crate) moment: u32,
}

impl Passes {
    /// Whether every pass was swapped that a picture of any moment needs, and none refused.
    pub(crate) fn any_moment(self) -> bool {
        self.moment == (1 << MOMENT_PASSES) - 1
    }

    /// Every pass of a context for any moment.
    #[cfg(test)]
    pub(crate) fn every_moment() -> Passes {
        Passes { disocclusion: true, interpolation: true, moment: (1 << MOMENT_PASSES) - 1 }
    }

    /// Whether the car's mask may be handed to the generator. Given the mask,
    /// our disocclusion pass writes hold weights and the zoom into the
    /// disocclusion mask, which only our interpolation pass reads: AMD's reads
    /// them as disoccluded. Without it, ours writes AMD's 0 or 1.
    pub(crate) fn car(self) -> bool {
        self.disocclusion && self.interpolation
    }
}

/// One of AMD's passes the fixes swap.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Pass {
    Disocclusion,
    Interpolation,
}

impl Pass {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Pass::Disocclusion => "disocclusion",
            Pass::Interpolation => "interpolation",
        }
    }
}

/// What a context gets of the fixes in `wanted` (some) with `swapped`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Outcome {
    /// Every wanted fix runs.
    Active,
    /// The car fix is off: `missing` of its two passes was not swapped. The
    /// edge fade runs if it was wanted and the interpolation pass was swapped.
    CarOff { missing: Pass },
    /// No pass a wanted fix needs was swapped.
    NotFound,
}

pub(crate) fn outcome(wanted: Wanted, swapped: Passes) -> Outcome {
    if wanted.car {
        match (swapped.disocclusion, swapped.interpolation) {
            (true, true) => Outcome::Active,
            (true, false) => Outcome::CarOff { missing: Pass::Interpolation },
            (false, true) => Outcome::CarOff { missing: Pass::Disocclusion },
            (false, false) => Outcome::NotFound,
        }
    } else if swapped.interpolation {
        Outcome::Active
    } else {
        Outcome::NotFound
    }
}

/// The line of a context that runs `provider`: which of the fixes in `wanted`
/// it has, with `swapped`.
pub(crate) fn say(provider: &str, wanted: Wanted, swapped: Passes) {
    match outcome(wanted, swapped) {
        Outcome::Active => tracing::info!(
            version = provider,
            car = wanted.car,
            edge = wanted.edge,
            low_fps = wanted.low_fps,
            "FSR frame generation fixes: active, AMD's passes swapped for ours"
        ),
        Outcome::CarOff { missing } => tracing::warn!(
            version = provider,
            edge = wanted.edge && swapped.interpolation,
            "FSR frame generation fixes: car fix off, AMD's {} pass was not swapped and the car mask needs both",
            missing.name()
        ),
        Outcome::NotFound => tracing::info!(
            version = provider,
            "FSR frame generation fixes: off, this version's passes are not the ones they are for (3.1.6); it runs as AMD made it"
        ),
    }
}

/// A leaked copy of the original method table, and the table's address.
static ORIGINAL: AtomicUsize = AtomicUsize::new(0);
static TABLE: AtomicUsize = AtomicUsize::new(0);

thread_local! {
    /// While a context is made on this thread: depth inverted, wanted, swapped so far.
    static MAKING: Cell<Option<(bool, Wanted, Passes)>> = const { Cell::new(None) };
}

/// The checksum of a DXBC container: its bytes 4 to 20.
fn checksum(code: &[u8]) -> Option<u128> {
    let header = code.get(..20)?;
    (header[..4] == *b"DXBC").then(|| u128::from_be_bytes(header[4..20].try_into().unwrap()))
}

/// Hooks `CreateComputePipelineState` in `device`'s method table, once.
///
/// The table is the driver's and every device it makes shares it, so this
/// runs while the host device is new and no other thread has it ([`super::prepare`]):
/// the entry is written while nothing calls through it. A context made later
/// on a device with another table gets AMD's passes.
pub(crate) fn install(device: &ID3D12Device) {
    static ONE: Mutex<()> = Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    if TABLE.load(Acquire) != 0 {
        return;
    }
    // SAFETY: an interface pointer points at its method table's address.
    let table = unsafe { *(device.as_raw() as *const usize) };
    let words = size_of::<ID3D12Device_Vtbl>() / size_of::<usize>();
    let copy: &'static mut [usize] = Box::leak(vec![0usize; words].into_boxed_slice());
    type Entry = unsafe extern "system" fn(
        *mut c_void,
        *const D3D12_COMPUTE_PIPELINE_STATE_DESC,
        *const GUID,
        *mut *mut c_void,
    ) -> HRESULT;
    const _: () = assert!(size_of::<Entry>() == size_of::<usize>());
    // SAFETY: the table holds ID3D12Device's methods at least; it is read,
    // made writable, and one entry is replaced by a function of its type. The
    // table is the driver's, shared by every device it makes, so it is never
    // borrowed as Rust data: the entry is reached through a raw pointer and
    // written as one aligned word (a method table's entries are pointer
    // aligned), so a thread calling through it reads the old method or ours,
    // whole.
    unsafe {
        std::ptr::copy_nonoverlapping(table as *const usize, copy.as_mut_ptr(), words);
        ORIGINAL.store(copy.as_ptr() as usize, Release);
        let mut old = 0;
        if VirtualProtect(table as *const c_void, size_of::<ID3D12Device_Vtbl>(), PAGE_READWRITE, &mut old) == 0 {
            tracing::warn!("FSR frame generation fixes: the host device's method table cannot be written; off");
            TABLE.store(usize::MAX, Release);
            return;
        }
        let entry: *mut Entry = &raw mut (*(table as *mut ID3D12Device_Vtbl)).CreateComputePipelineState;
        let hook: Entry = create_compute;
        // Release: ORIGINAL, stored above, is visible no later than the entry.
        // Callers load the entry with their own plain loads, not an Acquire;
        // x86-64 keeps loads in order, so create_compute's Acquire load of
        // ORIGINAL after one still finds it. The main guarantee stays that no
        // other thread has the device yet (see above).
        AtomicUsize::from_ptr(entry.cast::<usize>()).store(hook as usize, Release);
        VirtualProtect(table as *const c_void, size_of::<ID3D12Device_Vtbl>(), old, &mut old);
    }
    TABLE.store(table, Release);
    tracing::debug!("FSR frame generation fixes: the host device's compute pipeline creation is watched (method table {table:#x})");
}

/// Whether [`install`] hooked `device`'s method table.
pub(crate) fn installed(device: &ID3D12Device) -> bool {
    // SAFETY: an interface pointer points at its method table's address.
    let table = unsafe { *(device.as_raw() as *const usize) };
    TABLE.load(Acquire) == table
}

fn original() -> &'static ID3D12Device_Vtbl {
    // SAFETY: set before the entry is replaced, never freed.
    unsafe { &*(ORIGINAL.load(Acquire) as *const ID3D12Device_Vtbl) }
}

/// Runs `f`, which makes a context on `device`, with the passes in `wanted`
/// swapped for ours; returns which were.
pub(crate) fn creating<T>(device: &ID3D12Device, inverted: bool, wanted: Wanted, f: impl FnOnce() -> T) -> (T, Passes) {
    if !wanted.any() || !installed(device) {
        return (f(), Passes::default());
    }
    making((inverted, wanted, Passes::default()), f)
}

/// Runs `f` with `MAKING` set to `state`; returns what `f` made and the passes swapped by
/// then. `MAKING` gets its earlier value back however `f` ends, so a panic leaves nothing
/// set and a call inside another `creating` doesn't clear the outer one's.
fn making<T>(state: (bool, Wanted, Passes), f: impl FnOnce() -> T) -> (T, Passes) {
    struct Restore(Option<(bool, Wanted, Passes)>);
    impl Drop for Restore {
        fn drop(&mut self) {
            _ = MAKING.try_with(|m| m.set(self.0));
        }
    }
    let _restore = Restore(MAKING.with(|m| m.replace(Some(state))));
    let made = f();
    let swapped = MAKING.with(Cell::get).map_or_else(Passes::default, |(_, _, swapped)| swapped);
    (made, swapped)
}

fn ours_for(hash: u128, inverted: bool, wanted: Wanted) -> Option<(&'static [u8], Passes)> {
    if wanted.moment {
        let (ours, at) = moment_for(hash, inverted)?;
        // (The car's mask by these two, as without: [`Passes::car`].)
        let is = |theirs: &[u128]| wanted.car && theirs.contains(&hash);
        Some((ours, Passes { disocclusion: is(&DISOCCLUSION), interpolation: is(&INTERPOLATION), moment: 1 << at }))
    } else if wanted.car && DISOCCLUSION.contains(&hash) {
        let ours = disocclusion_for(inverted, wanted.low_fps);
        Some((ours, Passes { disocclusion: true, interpolation: false, moment: 0 }))
    } else if wanted.any() && INTERPOLATION.contains(&hash) {
        let ours = interpolation_for(wanted.edge, wanted.car && wanted.low_fps);
        Some((ours, Passes { disocclusion: false, interpolation: true, moment: 0 }))
    } else {
        None
    }
}

unsafe extern "system" fn create_compute(
    this: *mut c_void,
    desc: *const D3D12_COMPUTE_PIPELINE_STATE_DESC,
    iid: *const GUID,
    out: *mut *mut c_void,
) -> HRESULT {
    let create = original().CreateComputePipelineState;
    // SAFETY: the call as it was made, to the method it was made for; the
    // caller owns the description and the other pointers.
    unsafe {
        let making = MAKING.with(Cell::get);
        let code = desc.as_ref().map(|asked| asked.CS);
        let found = making.zip(code).and_then(|((inverted, wanted, _), code)| {
            if code.pShaderBytecode.is_null() || code.BytecodeLength < 20 {
                return None;
            }
            let bytes = std::slice::from_raw_parts(code.pShaderBytecode.cast::<u8>(), 20);
            ours_for(checksum(bytes)?, inverted, wanted)
        });
        let (Some((inverted, wanted, mut swapped)), Some((ours, pass))) = (making, found) else {
            return create(this, desc, iid, out);
        };
        // AMD's root signature, borrowed; only the bytecode changes.
        let mut patched = ManuallyDrop::new(desc.read());
        patched.CS = D3D12_SHADER_BYTECODE { pShaderBytecode: ours.as_ptr().cast(), BytecodeLength: ours.len() };
        let result = create(this, &*patched, iid, out);
        if result.is_ok() {
            swapped.disocclusion |= pass.disocclusion;
            swapped.interpolation |= pass.interpolation;
            swapped.moment |= pass.moment;
            MAKING.with(|m| m.set(Some((inverted, wanted, swapped))));
            result
        } else {
            // (AMD may make one of them twice: the other's bit is no word for this one.)
            swapped.moment |= if wanted.moment { MOMENT_REFUSED } else { 0 };
            MAKING.with(|m| m.set(Some((inverted, wanted, swapped))));
            tracing::warn!(
                hr = format_args!("{:#x}", result.0),
                disocclusion = pass.disocclusion,
                interpolation = pass.interpolation,
                "FSR frame generation fixes: our pass was refused; AMD's is used"
            );
            create(this, desc, iid, out)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Drivers refuse unsigned DXIL (a checksum of zeroes).
    #[test]
    fn ours_are_signed_dxbc_containers() {
        if !built() {
            eprintln!(
                "skipped: built without the FidelityFX SDK files (tools\\fetch-ffx.ps1; patches/README.md)"
            );
            return;
        }
        for ours in all() {
            let length = u32::from_le_bytes(ours[24..28].try_into().unwrap()) as usize;
            assert_eq!(length, ours.len());
            assert!(checksum(ours).is_some_and(|hash| hash != 0));
        }
    }

    /// An empty pass is one `build.rs` left out; one left out is enough to leave the fixes off.
    #[test]
    fn a_build_with_an_empty_pass_has_none() {
        let pass: &[u8] = b"DXBC";
        assert!(compiled(&[pass, pass]));
        assert!(!compiled(&[pass, &[]]));
        assert!(!compiled(&[&[], &[]]));
    }

    #[test]
    fn each_pass_is_swapped_only_when_asked() {
        let car = Wanted { car: true, edge: false, low_fps: false, moment: false };
        let edge = Wanted { car: false, edge: true, low_fps: false, moment: false };
        let both = Wanted { car: true, edge: true, low_fps: false, moment: false };
        let (d, i) = (
            Passes { disocclusion: true, interpolation: false, moment: 0 },
            Passes { disocclusion: false, interpolation: true, moment: 0 },
        );
        let disocclusion = DISOCCLUSION[3];
        let interpolation = INTERPOLATION[2];
        let ours = |hash, inverted, wanted| ours_for(hash, inverted, wanted).map(|(o, p): (&[u8], _)| (o.as_ptr(), p));
        assert_eq!(ours(disocclusion, true, car), Some((DISOCCLUSION_INVERTED.as_ptr(), d)));
        assert_eq!(ours(disocclusion, false, both), Some((DISOCCLUSION_STANDARD.as_ptr(), d)));
        assert!(ours(disocclusion, false, edge).is_none());
        // The car fix takes the interpolation pass for its shadow, with the
        // edge fade only if that is asked for too.
        assert_eq!(ours(interpolation, false, car), Some((INTERPOLATION_PLAIN.as_ptr(), i)));
        assert_eq!(ours(interpolation, true, edge), Some((INTERPOLATION_EDGE.as_ptr(), i)));
        assert_eq!(ours(interpolation, true, both), Some((INTERPOLATION_EDGE.as_ptr(), i)));
        assert!(ours(0x1234, false, both).is_none());
    }

    /// `LARP_FG_CAR_LOW_FPS` picks the low frame rate permutations of the
    /// car fix's passes; the edge fade alone is the same with it or without.
    #[test]
    fn the_low_fps_changes_take_their_own_passes() {
        let low = |car, edge| Wanted { car, edge, low_fps: car, moment: false };
        let ours = |hash, inverted, wanted| ours_for(hash, inverted, wanted).map(|(o, _): (&[u8], _)| o.as_ptr());
        let (disocclusion, interpolation) = (DISOCCLUSION[0], INTERPOLATION[0]);
        assert_eq!(ours(disocclusion, false, low(true, false)), Some(DISOCCLUSION_STANDARD_LOW_FPS.as_ptr()));
        assert_eq!(ours(disocclusion, true, low(true, true)), Some(DISOCCLUSION_INVERTED_LOW_FPS.as_ptr()));
        assert_eq!(ours(interpolation, false, low(true, false)), Some(INTERPOLATION_PLAIN_LOW_FPS.as_ptr()));
        assert_eq!(ours(interpolation, false, low(true, true)), Some(INTERPOLATION_EDGE_LOW_FPS.as_ptr()));
        // Asked without the car fix, it is not used.
        let stray = Wanted { car: false, edge: true, low_fps: true, moment: false };
        assert_eq!(ours(interpolation, false, stray), Some(INTERPOLATION_EDGE.as_ptr()));
        assert!(ours(disocclusion, false, stray).is_none());
        for (inverted, low_fps) in [(false, false), (true, false), (false, true), (true, true)] {
            assert!(all().iter().any(|p| p.as_ptr() == disocclusion_for(inverted, low_fps).as_ptr()));
        }
    }

    /// A context for any moment has all its passes from ours, by the depth's direction, and each counts once;
    /// one missing is enough not to be one.
    #[test]
    fn a_picture_of_any_moment_needs_every_pass() {
        let moment = |car| Wanted { car, moment: true, ..Default::default() };
        let flow: Vec<u128> = FLOW.iter().flatten().copied().collect();
        let every = [&SETUP[..], &DEPTH, &VECTORS, &DISOCCLUSION, &INTERPOLATION, &flow].concat();
        assert_eq!(every.iter().collect::<std::collections::HashSet<_>>().len(), every.len(), "a checksum stands twice");
        for inverted in [false, true] {
            let mut swapped = Passes::default();
            for (n, theirs) in [SETUP[1], DEPTH[2], VECTORS[3], DISOCCLUSION[7], INTERPOLATION[0]].into_iter().chain(FLOW.map(|of| of[0])).enumerate() {
                assert!(!swapped.any_moment(), "{n} passes are enough");
                let (ours, pass) = ours_for(theirs, inverted, moment(true)).expect("a pass of ours");
                assert!(all().iter().any(|p| p.as_ptr() == ours.as_ptr()));
                swapped.disocclusion |= pass.disocclusion;
                swapped.interpolation |= pass.interpolation;
                swapped.moment |= pass.moment;
            }
            assert!(swapped.any_moment() && swapped.car());
            // One refused is AMD's pass among ours, though its like was swapped before.
            assert!(!Passes { moment: swapped.moment | MOMENT_REFUSED, ..swapped }.any_moment());
        }
        assert_eq!(ours_for(DEPTH[0], true, moment(true)).unwrap().0.as_ptr(), MOMENT_DEPTH[1].as_ptr());
        assert_eq!(ours_for(DISOCCLUSION[0], false, moment(true)).unwrap().0.as_ptr(), MOMENT_DISOCCLUSION[0].as_ptr());
        // The car's mask only with its fix.
        assert!(!ours_for(DISOCCLUSION[0], true, moment(false)).unwrap().1.disocclusion);
        // And nothing of it without being asked for.
        let both = Wanted { car: true, edge: true, ..Default::default() };
        assert!(ours_for(SETUP[0], true, both).is_none() && ours_for(FLOW[0][0], true, both).is_none());
        assert_eq!(ours_for(INTERPOLATION[0], true, both).unwrap().1.moment, 0);
    }

    /// The car's mask needs both passes: either alone would leave a pass of
    /// AMD's reading what ours wrote, or ours reading AMD's.
    #[test]
    fn the_car_mask_needs_both_passes() {
        let passes = |disocclusion, interpolation| Passes { disocclusion, interpolation, moment: 0 };
        assert!(passes(true, true).car());
        assert!(!passes(true, false).car());
        assert!(!passes(false, true).car());
        assert!(!passes(false, false).car());
    }

    #[test]
    fn the_outcome_names_what_runs() {
        let passes = |disocclusion, interpolation| Passes { disocclusion, interpolation, moment: 0 };
        let car = Wanted { car: true, edge: false, low_fps: false, moment: false };
        let edge = Wanted { car: false, edge: true, low_fps: false, moment: false };
        let both = Wanted { car: true, edge: true, low_fps: false, moment: false };
        for wanted in [car, both] {
            assert_eq!(outcome(wanted, passes(true, true)), Outcome::Active, "{wanted:?}");
            assert_eq!(
                outcome(wanted, passes(true, false)),
                Outcome::CarOff { missing: Pass::Interpolation },
                "{wanted:?}"
            );
            assert_eq!(
                outcome(wanted, passes(false, true)),
                Outcome::CarOff { missing: Pass::Disocclusion },
                "{wanted:?}"
            );
            assert_eq!(outcome(wanted, passes(false, false)), Outcome::NotFound, "{wanted:?}");
        }
        // The edge fade needs only the interpolation pass.
        assert_eq!(outcome(edge, passes(false, true)), Outcome::Active);
        assert_eq!(outcome(edge, passes(true, true)), Outcome::Active);
        assert_eq!(outcome(edge, passes(false, false)), Outcome::NotFound);
        assert_eq!(outcome(edge, passes(true, false)), Outcome::NotFound);
    }

    #[test]
    fn making_is_restored_after_nesting_and_panics() {
        let edge = Wanted { car: false, edge: true, low_fps: false, moment: false };
        let found = Passes { disocclusion: true, interpolation: true, moment: 0 };
        let ((inner, outer_before), outer) = making((false, edge, Passes::default()), || {
            let inner = making((true, Wanted::default(), Passes::default()), || {
                MAKING.with(|m| m.set(Some((true, Wanted::default(), found))));
            });
            (inner, MAKING.with(Cell::get))
        });
        assert_eq!(inner, ((), found));
        assert_eq!(outer_before, Some((false, edge, Passes::default())));
        assert_eq!(outer, Passes::default());
        assert_eq!(MAKING.with(Cell::get), None);

        let panicked = std::panic::catch_unwind(|| making((false, edge, Passes::default()), || panic!("in f")));
        assert!(panicked.is_err());
        assert_eq!(MAKING.with(Cell::get), None);
    }
}
