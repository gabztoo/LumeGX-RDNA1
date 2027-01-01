//! Everything specific to the title: its container formats, build
//! identities, and the hooks we place in its code (located by per-build
//! offsets or byte-pattern signatures).

pub mod cascades;
#[cfg(windows)]
pub mod faults;
pub mod hooks;
pub mod impact;
pub mod mips;
pub mod prompts;
pub mod settings;
pub mod sgd5;
pub mod subrender;

/// A specific build of the title executable we know how to run.
#[derive(Debug, Clone, Copy)]
pub struct KnownBuild {
    /// Our own label, e.g. "1.0.0 retail".
    pub label: &'static str,
    /// BLAKE3 of the original executable, hex.
    pub blake3: &'static str,
    /// Checked offsets for the button prompt hook.
    pub key_prompts: prompts::HookOffsets,
}

/// Builds we support.
pub const KNOWN_BUILDS: &[KnownBuild] = &[KnownBuild {
    label: "Xbox Series master",
    blake3: "b99f876b74d4a77f03af5f878223b27bd647b5c35a79d5decd9f716504239e93",
    key_prompts: prompts::HookOffsets {
        movie_address_builder: prompts::PointerOffset(0x62f_3388),
        string_assign: prompts::CodeOffset(0xeb_ba60),
        class_lookup: prompts::CodeOffset(0x58f_2b90),
        // push rsi; push rdi; push rbx; sub rsp, 0x60
        class_lookup_entry: &[0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x60],
    },
}];

/// The shader program sets play asks for on any PC, for the build whose executable has this BLAKE3 hash
/// (`hot_programs/`): the pipelines the Vulkan layer makes before the menu takes input. Empty for a build with no
/// list.
pub fn hot_programs(blake3_hex: &str) -> &'static str {
    if blake3_hex.eq_ignore_ascii_case(KNOWN_BUILDS[0].blake3) {
        include_str!("hot_programs/b99f876b74d4a77f.txt")
    } else {
        ""
    }
}

/// The pipelines play asks for on any PC, for the build whose executable has this BLAKE3 hash
/// (`hot_pipelines/`): a kind and a key a line. Empty for a build with no list, whose first run
/// then learns its own.
pub fn hot_pipelines(blake3_hex: &str) -> &'static str {
    if blake3_hex.eq_ignore_ascii_case(KNOWN_BUILDS[0].blake3) {
        include_str!("hot_pipelines/b99f876b74d4a77f.txt")
    } else {
        ""
    }
}

/// What the title's pixel programs read of the outputs of its mesh programs (`mesh_reads.txt`): a
/// mask of components and the mesh programs it is of, a line each. By the programs' own hashes,
/// so for every build that has them.
pub fn mesh_reads() -> &'static str {
    include_str!("mesh_reads.txt")
}

/// Looks up a build by the BLAKE3 hash of its executable.
pub fn identify(blake3_hex: &str) -> Option<&'static KnownBuild> {
    KNOWN_BUILDS
        .iter()
        .find(|b| b.blake3.eq_ignore_ascii_case(blake3_hex))
}
