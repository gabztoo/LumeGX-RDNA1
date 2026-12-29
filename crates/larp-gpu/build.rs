//! Compiles D3D12 Memory Allocator (through `d3d12ma/inside.cpp`, which adds one reading of its
//! heaps) and the layer's C functions over it (`d3d12ma/`), for
//! `src/texheap.rs`. Only a Windows target has D3D12.
//!
//! And `LARP_SHADER_CACHE_SOURCE`: the digest of `src/shader_cache.rs`'s code without
//! comments, doc comments and tests (`../larp-shader/src_hash.rs`), part of the shader cache's
//! key (the entries' encoding).
//!
//! And the frame-interpolation passes `src/fgcar/swap.rs` swaps in, from FidelityFX SDK v2.4.0
//! sources with `patches/fsr3-*.patch` applied ([`sources`]; `patches/README.md`), into
//! `OUT_DIR`. From larpcity/larp (c0ldpiston; GPL-3.0-or-later). The compiler is dxc: the one
//! `DXC` names, else the newest of the Windows Kits, else `dxc` on the path; `dxil.dll` must be
//! beside it so the output is signed, as drivers refuse unsigned DXIL. Without the SDK's files
//! the build goes on without these passes.

use std::path::{Path, PathBuf};
use std::process::Command;

#[path = "build/patch.rs"]
mod patch;

#[path = "../larp-shader/src_hash.rs"]
mod src_hash;

fn main() {
    println!("cargo:rerun-if-changed=d3d12ma");
    println!("cargo:rerun-if-changed=src/shader_cache.rs");
    println!("cargo:rerun-if-changed=../larp-shader/src_hash.rs");
    let root = std::path::PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let digest = src_hash::digest(&root, &[std::path::PathBuf::from("src/shader_cache.rs")])
        .expect("src/shader_cache.rs read");
    println!("cargo:rustc-env=LARP_SHADER_CACHE_SOURCE={digest}");
    // The translation manifest verifies another shader_cache.rs: the shader
    // cache keys on the sources then (`shader_cache::keyed_by`).
    println!("cargo:rerun-if-changed=../larp-shader/translation-manifest.txt");
    let manifest = std::fs::read_to_string(root.join("../larp-shader/translation-manifest.txt")).unwrap_or_default();
    if manifest.lines().find_map(|l| l.strip_prefix("cache_source ")).map(str::trim) != Some(digest.as_str()) {
        println!(
            "cargo:warning=larp-gpu: the translation manifest is not for this shader_cache.rs; the shader cache keys on \
             the sources (run the check tool, shader_manifest, before a release)"
        );
    }
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    passes();
    packing();
    rays();
    let mut d3d12ma = cc::Build::new();
    d3d12ma
        .cpp(true)
        .std("c++17")
        .include("d3d12ma")
        .file("d3d12ma/inside.cpp")
        .file("d3d12ma/shim.cpp")
        .warnings(false);
    if d3d12ma.get_compiler().is_like_msvc() {
        // The allocator's std::mutex built at run time: a newer compiler
        // builds it constant, and a Visual C++ runtime older than 14.40
        // (msvcp140.dll) installed on the PC then reads a null table at the
        // first lock and the process ends at start. Microsoft's own switch;
        // a newer runtime takes either form (from ka1qux/clancy-larp fe32263).
        d3d12ma.define("_DISABLE_CONSTEXPR_MUTEX_CONSTRUCTOR", None);
    }
    d3d12ma.compile("larp_d3d12ma");
    cc::Build::new().file("d3d12ma/guard.c").compile("larp_guard");
    let mut thrown = cc::Build::new();
    thrown.cpp(true).std("c++17").file("d3d12ma/thrown.cpp");
    if thrown.get_compiler().is_like_msvc() {
        thrown.flag("/EHs");
    }
    thrown.compile("larp_thrown");
}

/// Our own texture packing programs (`src/packbc.rs`), into `OUT_DIR`: empty without a dxc.
fn packing() {
    println!("cargo:rerun-if-changed=src/packbc.hlsl");
    println!("cargo:rerun-if-changed=../../shaders/replace/view_heap_layout.hlsli");
    println!("cargo:rerun-if-env-changed=DXC");
    let out = PathBuf::from(std::env::var_os("OUT_DIR").expect("OUT_DIR"));
    for (bc3, name) in [(0, "packbc1.dxil"), (1, "packbc3.dxil")] {
        let run = Command::new(dxc())
            .args(["-nologo", "-T", "cs_6_6", "-E", "main", "-HV", "2021", "-O3", "-Qstrip_reflect"])
            .args([&format!("-DBC3={bc3}"), "-I", "../../shaders/replace", "src/packbc.hlsl", "-Fo"])
            .arg(out.join(name))
            .output();
        match run {
            Ok(run) => assert!(run.status.success(), "src/packbc.hlsl:\n{}", String::from_utf8_lossy(&run.stderr)),
            Err(e) => {
                write(&out.join(name), &[]);
                println!("cargo:warning=dxc did not start ({e}): the texture packing programs for GTX 10 cards are left out");
            }
        }
    }
}

/// Our own rays' programs (`src/swrt.hlsl`), into `OUT_DIR`: empty without a dxc.
fn rays() {
    for file in ["swrt.hlsl", "swrt_cache.hlsli", "swrt_figure.hlsli", "swrt_catch.hlsli", "swrt_title.hlsli", "swrt_every.hlsli", "swrt_fill.hlsli", "swrt_world.hlsli", "swrt_cloth.hlsli", "swrt_sun.hlsli", "screenprobes.hlsl", "screenprobes_sky.hlsli", "screenprobes_lamps.hlsli", "screenprobes_kept.hlsli"] {
        println!("cargo:rerun-if-changed=src/{file}");
    }
    let out = PathBuf::from(std::env::var_os("OUT_DIR").expect("OUT_DIR"));
    // Those that take a lamp's light a second time, with what the lamps' pictures let through (`LARP_PROBE_LAMP_PICTURES`).
    const PICTURES: &str = "-DLAMP_PICTURES=1";
    // For the tests on Windows' software device, whose waves are of 4.
    const SMALL_WAVES: &str = "-DWaveSize(n)=WaveSize(4)";
    let plain = ["swrt_room", "swrt_view", "swrt_even", "swrt_rays", "cache_pick", "cache_list", "cache_add", "cache_settle", "cache_sky", "cache_read", "figure_home", "figure_pick", "figure_args", "figure_add", "figure_settle", "figure_join", "figure_read", "catch_first", "catch_sun", "catch_rays", "catch_air", "title_walk", "every_args", "every_walk", "every_take", "every_keep", "fill_walk", "fill_vote", "fill_ask", "fill_sum", "world_clear", "world_walk", "world_settle", "world_end", "world_smoke", "world_mirror", "sun_begin", "sun_pick", "sun_walk", "sun_write", "cloth_pick", "cloth_groups", "cloth_walk", "cloth_take", "cloth_mix"];
    // The surfaces' picks where what moves reads places in the air (`LARP_SWRT_FIGURE=places`).
    const PLACES: &str = "-DFIGURE_PLACES=1";
    // Those that lean on the rooms' mean light, without it (`LARP_SWRT_LIGHT=title`).
    const TITLE: &str = "-DTITLE_LIGHT=1";
    // The same with the near street's surfaces (`LARP_SWRT_STREET`).
    const STREET: &str = "-DSTREET_RAYS=1";
    // The surfaces' new light with a ray weighed as the title's filter weighs it (`LARP_SWRT_RAY_WEIGHT`).
    const WEIGHT: &str = "-DRAY_WEIGHT=1";
    // The pieces' settling where one takes its light whole at its first look after a cut (`LARP_SWRT_SEEN_AGAIN`).
    const CUT: &str = "-DAFTER_CUT=1";
    let own = ["swrt_room", "catch_rays", "catch_air"];
    let all = plain
        .map(|entry| (entry, "", vec![]))
        .into_iter()
        .chain(own.map(|entry| (entry, "_pictures", vec![PICTURES])))
        .chain([("swrt_room", "_small", vec![SMALL_WAVES]), ("swrt_room", "_pictures_small", vec![SMALL_WAVES, PICTURES])])
        .chain([("cache_pick", "_places", vec![PLACES]), ("cache_list", "_places", vec![PLACES]), ("title_walk", "_small", vec![SMALL_WAVES]), ("every_walk", "_small", vec![SMALL_WAVES]), ("every_take", "_small", vec![SMALL_WAVES]), ("every_keep", "_small", vec![SMALL_WAVES]), ("fill_walk", "_small", vec![SMALL_WAVES]), ("world_walk", "_small", vec![SMALL_WAVES]), ("cloth_walk", "_small", vec![SMALL_WAVES]), ("sun_walk", "_small", vec![SMALL_WAVES]), ("sun_write", "_small", vec![SMALL_WAVES]), ("cache_sky", "_small", vec![SMALL_WAVES]), ("fill_ask", "_small", vec![SMALL_WAVES]), ("fill_ask", "_street_small", vec![STREET, SMALL_WAVES]), ("swrt_view", "_small", vec![SMALL_WAVES]), ("title_take", "", vec![TITLE]), ("title_take", "_small", vec![SMALL_WAVES, TITLE]), ("cache_add", "_title", vec![TITLE]), ("cache_add", "_title_weight", vec![TITLE, WEIGHT]), ("cache_add", "_street_weight", vec![STREET, TITLE, WEIGHT]), ("cache_settle", "_title", vec![TITLE]), ("figure_add", "_title", vec![TITLE]), ("figure_settle", "_title", vec![TITLE]), ("cache_pick", "_title", vec![TITLE]), ("cache_pick", "_places_title", vec![PLACES, TITLE]), ("cache_read", "_title", vec![TITLE]), ("figure_read", "_title", vec![TITLE]), ("figure_home", "_small", vec![SMALL_WAVES]), ("figure_join", "_small", vec![SMALL_WAVES])])
        .chain(["catch_rays", "catch_air"].into_iter().flat_map(|entry| [(entry, "_small", vec![SMALL_WAVES]), (entry, "_pictures_small", vec![SMALL_WAVES, PICTURES])]))
        .chain([("cache_settle", "_title_cut", vec![TITLE, CUT]), ("cache_settle", "_street_cut", vec![STREET, TITLE, CUT])])
        .chain([("title_walk", "_street", vec![STREET]), ("title_walk", "_street_small", vec![STREET, SMALL_WAVES]), ("title_take", "_street_small", vec![STREET, TITLE, SMALL_WAVES]), ("cache_pick", "_places_street", vec![STREET, TITLE, PLACES]), ("cache_list", "_places_street", vec![STREET, PLACES]), ("cache_read", "_street_own", vec![STREET]), ("fill_walk", "_street", vec![STREET]), ("fill_walk", "_street_small", vec![STREET, SMALL_WAVES]), ("fill_ask", "_street", vec![STREET]), ("world_walk", "_street", vec![STREET]), ("world_walk", "_street_small", vec![STREET, SMALL_WAVES]), ("world_settle", "_street", vec![STREET]), ("world_end", "_street", vec![STREET])])
        .chain(["title_take", "cache_pick", "cache_list", "cache_add", "cache_settle", "cache_read"].map(|entry| (entry, "_street", vec![STREET, TITLE])));
    // (By name, for `src/rootbounds.rs`.)
    let mut built = String::from("/// The programs of `swrt.hlsl`: entry, kind and code.\nstatic BUILT: &[(&str, &str, &[u8])] = &[\n");
    for (entry, kind, defines) in all {
        built += &format!("(\"{entry}\", \"{kind}\", include_bytes!(concat!(env!(\"OUT_DIR\"), \"/{entry}{kind}.dxil\"))),\n");
        let to = out.join(format!("{entry}{kind}.dxil"));
        let run = Command::new(dxc())
            .args(["-nologo", "-T", "cs_6_6", "-E", entry, "-HV", "2018", "-O3", "-Qstrip_reflect", "-I", "src"])
            .args(defines)
            .args(["src/swrt.hlsl", "-Fo"])
            .arg(&to)
            .output();
        match run {
            Ok(run) => assert!(run.status.success(), "src/swrt.hlsl:\n{}", String::from_utf8_lossy(&run.stderr)),
            Err(e) => {
                write(&to, &[]);
                println!("cargo:warning=dxc did not start ({e}): our own rays' programs (LARP_SWRT) are left out");
            }
        }
    }
    write(&out.join("programs.rs"), (built + "];\n").as_bytes());
}

/// The same search as `apps/larp/build.rs`.
fn dxc() -> PathBuf {
    if let Some(named) = std::env::var_os("DXC").filter(|d| !d.is_empty()) {
        return named.into();
    }
    #[cfg(windows)]
    {
        let kits = Path::new(r"C:\Program Files (x86)\Windows Kits\10\bin");
        let mut found: Vec<PathBuf> = std::fs::read_dir(kits)
            .into_iter()
            .flatten()
            .flatten()
            .map(|version| version.path().join("x64").join("dxc.exe"))
            .filter(|exe| exe.is_file())
            .collect();
        found.sort();
        if let Some(newest) = found.pop() {
            return newest;
        }
    }
    "dxc".into()
}

/// FidelityFX SDK v2.4.0, the commit the passes are built from.
const SDK: &str = "7539ae8b6568ad29ed78a753404351daf3b5cca7";

/// Every file the passes read (`dxc -P` lists them), in the SDK's layout, and its blake3 as
/// the SDK's repository has it (LF; the build checks only this). The SHA-256 of the same
/// bytes is beside it, to check by hand with `sha256sum` or `Get-FileHash`.
const FILES: [(&str, &str); 19] = [
    // sha256: 30b4f299e48eddaa64d9ad56c259fc13688fa5bc5735475c84d9ae10fd94907c
    (
        "Kits/FidelityFX/api/internal/gpu/ffx_common_types.h",
        "5f57281bc64747b52dbfd20b80b2f9a55b87a9b9b009aece3f435060ef5eb294",
    ),
    // sha256: db3268fc71b7663ca4b51504998602dde9e91262385efbf81acdc9a790133a4d
    (
        "Kits/FidelityFX/api/internal/gpu/ffx_core.h",
        "294589cbe3bcca068060616093573cb8e9c349df11f710b11482f4bd66e32535",
    ),
    // sha256: 2df061c94b04bb4dedb6931a9e8241c1aa94eae826c506a75851a7f72ea4f4e8
    (
        "Kits/FidelityFX/api/internal/gpu/ffx_core_gpu_common.h",
        "56a0c89dabaf89047925b29f17eb1e616ef60a54cd4658f5fdae35d6ea8ca88c",
    ),
    // sha256: 1f7368a8cd327c87c6b8031cf8c2aa32a6c46bb39d8fadf151212dcfd5d61900
    (
        "Kits/FidelityFX/api/internal/gpu/ffx_core_gpu_common_half.h",
        "10bcfca41d9051604a7b4a36b20570a7be3af67e7cb1f6c454366cb79c91b23a",
    ),
    // sha256: c14a6bcb12f40284412b54c584bc86d424e5231fc579211008bcda547c3d5d05
    (
        "Kits/FidelityFX/api/internal/gpu/ffx_core_hlsl.h",
        "e1f01f4541fa8ce7cf643b97efd4a87c8bf1ab812ac26b1e54c70e4f101307ec",
    ),
    // sha256: 217281792d09b88ad122055a6361a9303ccbce22238172fa6b30df7978d38968
    (
        "Kits/FidelityFX/api/internal/gpu/ffx_core_portability.h",
        "bb9f8f115a80c1975ffa0d1ce9e476712fec141c5b2caa56d86c49752d9cd00a",
    ),
    // sha256: 720ae3c8ffd4ead803128d47f56c67e66fa0d926f271794ad4c8210cbf81b010
    (
        "Kits/FidelityFX/framegeneration/fsr3/include/gpu/frameinterpolation/ffx_frameinterpolation.h",
        "0d41f3c1144f3330734b987559be9278e02bcfe0fa00f82688b9fdf690bcc356",
    ),
    // sha256: b2c7644b206d538fbcac2e4f1b35b3af7fc75b63f3ac38b270070ffe12c1693b
    (
        "Kits/FidelityFX/framegeneration/fsr3/include/gpu/frameinterpolation/ffx_frameinterpolation_callbacks_hlsl.h",
        "6fde6b2e893cab5b922677774d8b836ea0bcd1aa8affe2aa1e6c262e6b113c7d",
    ),
    // sha256: 5779ae7b19938d820ce2beb25a1d47620d4f34c330de8ec6e8c1b30da96f2533
    (
        "Kits/FidelityFX/framegeneration/fsr3/include/gpu/frameinterpolation/ffx_frameinterpolation_common.h",
        "31b6f53c9570fe139e5cfc0b532179813f5325a5f389385836f81dbb4fc4fb92",
    ),
    // sha256: e156ca8598ef92fa6925bfa51932668a558692a3fe361117f3308ebe2ba87733
    (
        "Kits/FidelityFX/framegeneration/fsr3/include/gpu/frameinterpolation/ffx_frameinterpolation_disocclusion_mask.h",
        "75a9fa89ea0688447a01fd434048c99873c5aa9c424a93933b6d3a8f6dfaec6b",
    ),
    // sha256: f36b388fc733363fff0e0007d16ac69a9ee16eb3eb4357d9e68261208a0e2156
    (
        "Kits/FidelityFX/framegeneration/fsr3/include/gpu/frameinterpolation/ffx_frameinterpolation_resources.h",
        "9d15d2498293b34036c57d1267d72419719f37d865b8e76fc46f7d8378f97ae6",
    ),
    // sha256: f3d4fb828e41acde4231b2e84a82598c1b0478cfec9eeb246cc29c77ef7dd60c
    (
        "Kits/FidelityFX/framegeneration/fsr3/internal/shaders/ffx_frameinterpolation_disocclusion_mask_pass.hlsl",
        "d6b7bf4ef8b8bed16cc41633a2080ba57bb44cba615bb435a6090c1fee82c9a7",
    ),
    // sha256: cb6dfea9d25e8261b8599b0cbeefe1ab82625d7219d81b14955c34c57ebe324a
    (
        "Kits/FidelityFX/framegeneration/fsr3/internal/shaders/ffx_frameinterpolation_pass.hlsl",
        "e6ee905289692b0890d14cd5552d954d53dc401c2c071dd2ad010f238cf7e8d1",
    ),
    // sha256: 0483ed3d215cea3238a4f2b4b320bd86f2444e389b72f8844b5d23c412592dc1
    (
        "Kits/FidelityFX/framegeneration/fsr3/include/gpu/frameinterpolation/ffx_frameinterpolation_game_motion_vector_field.h",
        "38bb2f1ada713ef8e754ff92517a051f4742ba183e4378db45030460d9e50c57",
    ),
    // sha256: a88e3c02a913d174f0db13e260c03cac356db1296b8aeef45f5d23432da0faf5
    (
        "Kits/FidelityFX/framegeneration/fsr3/include/gpu/frameinterpolation/ffx_frameinterpolation_reconstruct_previous_depth.h",
        "4b34f1f50bf513d739b10fa8a0fdb2a2a1772f069233d09b01c28be008db8400",
    ),
    // sha256: 2fb61ed0264534f254465e69763b190e7ff8953696fe1264c2e3a0b498ff7758
    (
        "Kits/FidelityFX/framegeneration/fsr3/include/gpu/frameinterpolation/ffx_frameinterpolation_setup.h",
        "44ef112fae44f5b236e03e9c8d501910a33b1fd9b77094b3184aa3c2a90f0e8d",
    ),
    // sha256: 24f81f154caa8fc5d16e85f88ff95c57e6efc3687cb22cd617b84fc0ceea7be1
    (
        "Kits/FidelityFX/framegeneration/fsr3/internal/shaders/ffx_frameinterpolation_game_motion_vector_field_pass.hlsl",
        "31315b2351472a6a92eb3ca63f67403b4c0be1bfc0a2e9391ea5f64aaa0a448b",
    ),
    // sha256: 4d3f1e123777dd54734f469aee71487a9de1cce11da877e2247f6fcbc8e6caab
    (
        "Kits/FidelityFX/framegeneration/fsr3/internal/shaders/ffx_frameinterpolation_reconstruct_previous_depth_pass.hlsl",
        "b253e18d0f5f01a2721c212c2a26b287a5826cdf2bd903b196d32964002a9d7c",
    ),
    // sha256: 3fe17accbd59a33209893475c8e3016ca66614e370f09c4eab848a557ac36685
    (
        "Kits/FidelityFX/framegeneration/fsr3/internal/shaders/ffx_frameinterpolation_setup_pass.hlsl",
        "3103bbe0d242337eb70e2b268257fdc28e158d13b2af9b10836431aa4079c643",
    ),
];

/// `patches/<name>.patch`, applied in this order.
const PATCHES: &[&str] = &["fsr3-edge-fade", "fsr3-car-disocclusion", "fsr3-car-shadow", "fsr3-car-low-fps"];

/// Applied after them to a second copy, which only [`MOMENT_PASSES`] are compiled from.
const MOMENT_PATCH: &str = "fsr3-any-moment";

/// The command that fetches [`FILES`], with `-Dest` when `dest`.
fn fetch_command(dest: bool) -> &'static str {
    if dest {
        "powershell -ExecutionPolicy Bypass -File tools\\fetch-ffx.ps1 -Dest <folder>"
    } else {
        "powershell -ExecutionPolicy Bypass -File tools\\fetch-ffx.ps1"
    }
}

/// The folder of the patched sources: the SDK's files, checked against [`FILES`], with
/// [`PATCHES`] applied, in `target/ffx-fg-v2.4.0/patched`; and the one with [`MOMENT_PATCH`]
/// on top, in `moment`. The files are read from
/// `LARP_FFX_DIR` when it is set (an SDK checkout, or a folder the fetch script filled with
/// `-Dest`); else from `target/ffx-fg-v2.4.0/stock`, which `tools/fetch-ffx.ps1` fills. The
/// build never touches the network.
///
/// `None` when `LARP_FFX_DIR` is unset and none of the files is in `stock`: the build goes
/// on without the fixes. Anything else that fails stops the build: `LARP_FFX_DIR` without
/// every file, `stock` with only some (a fetch that stopped), a file that doesn't match, a
/// patch that doesn't apply.
fn sources() -> Option<[PathBuf; 2]> {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("..");
    let patches = repo.join("patches");
    let root = repo.join("target").join("ffx-fg-v2.4.0");
    println!("cargo:rerun-if-changed={}", patches.display());
    println!("cargo:rerun-if-env-changed=LARP_FFX_DIR");
    let given = std::env::var_os("LARP_FFX_DIR")
        .filter(|d| !d.is_empty())
        .map(PathBuf::from);
    let stock = given.clone().unwrap_or_else(|| root.join("stock"));
    let missing = FILES
        .iter()
        .filter(|&&(path, _)| !stock.join(path).is_file())
        .count();
    if given.is_none() && missing == FILES.len() {
        // Cargo reruns a build script that names a missing file on every build; a folder it
        // scans whole, so a fetch into `stock`, or a `stock` moved in, reruns this once.
        std::fs::create_dir_all(&root).unwrap_or_else(|e| panic!("{}: {e}", root.display()));
        println!("cargo:rerun-if-changed={}", root.display());
        return None;
    }
    for (path, _) in FILES {
        println!("cargo:rerun-if-changed={}", stock.join(path).display());
    }
    assert!(
        missing == 0,
        "{missing} of the {} FidelityFX SDK v2.4.0 files ({SDK}) are not in {}. {}",
        FILES.len(),
        stock.display(),
        if given.is_some() {
            format!(
                "LARP_FFX_DIR must name a folder with the SDK's layout: a checkout at that \
                 commit, or one `{}` filled",
                fetch_command(true)
            )
        } else {
            format!(
                "A fetch stopped part way: run `{}` again (it needs network; the build never \
                 fetches). See patches/README.md",
                fetch_command(false)
            )
        }
    );
    let fix = if given.is_some() {
        "LARP_FFX_DIR must hold FidelityFX SDK v2.4.0's files".to_owned()
    } else {
        format!("run `{}` again", fetch_command(false))
    };
    let mut files: Vec<(&str, Vec<u8>)> = FILES
        .iter()
        .map(|&(path, hash)| {
            let from = stock.join(path);
            let bytes = std::fs::read(&from).unwrap_or_else(|e| {
                panic!(
                    "{}: {e} (LARP_FFX_DIR: an SDK checkout at {SDK})",
                    from.display()
                )
            });
            let lf = lf(&bytes);
            let actual = blake3::hash(&lf).to_hex();
            assert!(
                actual.as_str() == hash,
                "{}: blake3 {actual}, expected {hash} (FidelityFX SDK v2.4.0); {fix}",
                from.display()
            );
            (path, crlf(&lf))
        })
        .collect();
    let apply = |name: &str, files: &mut Vec<(&str, Vec<u8>)>| {
        let from = patches.join(format!("{name}.patch"));
        let text = std::fs::read(&from).unwrap_or_else(|e| panic!("{}: {e}", from.display()));
        let changes = patch::parse(&text).unwrap_or_else(|e| panic!("{name}.patch: {e}"));
        for change in changes {
            let Some((_, bytes)) = files.iter_mut().find(|(path, _)| *path == change.path) else {
                panic!("{name}.patch: {} is not one of the sources", change.path);
            };
            *bytes = change
                .apply(bytes)
                .unwrap_or_else(|e| panic!("{name}.patch, {}: {e}", change.path));
        }
    };
    let keep = |folder: &str, files: &[(&str, Vec<u8>)]| {
        let patched = root.join(folder);
        for (path, bytes) in files {
            write(&patched.join(path), bytes);
        }
        patched
    };
    PATCHES.iter().for_each(|name| apply(name, &mut files));
    let patched = keep("patched", &files);
    apply(MOMENT_PATCH, &mut files);
    Some([patched, keep("moment", &files)])
}

/// `bytes` with CRLF as LF: the SDK's repository has its files with LF.
fn lf(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len());
    for (i, &b) in bytes.iter().enumerate() {
        if !(b == b'\r' && bytes.get(i + 1) == Some(&b'\n')) {
            out.push(b);
        }
    }
    out
}

/// LF as CRLF.
fn crlf(lf: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(lf.len() + lf.len() / 32);
    for &b in lf {
        if b == b'\n' {
            out.push(b'\r');
        }
        out.push(b);
    }
    out
}

/// Writes `to` unless it already holds `bytes`; through a `.part` file and a rename, so a
/// build running beside this one never reads half a file. Builds with different target
/// folders share `to` and can both write it; when the rename fails (on Windows, while the
/// other build has `to` open), `to` counts as written if it already holds `bytes`.
fn write(to: &Path, bytes: &[u8]) {
    let holds = || std::fs::read(to).is_ok_and(|old| old == bytes);
    if holds() {
        return;
    }
    let part = to.with_file_name(format!(
        "{}.{}.part",
        to.file_name().unwrap().to_string_lossy(),
        std::process::id()
    ));
    let done = std::fs::create_dir_all(to.parent().unwrap())
        .and_then(|()| std::fs::write(&part, bytes))
        .and_then(|()| std::fs::rename(&part, to));
    if let Err(e) = done {
        _ = std::fs::remove_file(&part);
        assert!(holds(), "{}: {e}", to.display());
    }
}

/// The define of the inverted depth's disocclusion permutation.
const INVERTED: &str = "FFX_FRAMEINTERPOLATION_OPTION_INVERTED_DEPTH=1";
/// The define of the interpolation pass without the screen-edge fade.
const NO_EDGE: &str = "LARP_NO_EDGE_FADE=1";
/// The define of the low frame rate permutations (`LARP_FG_CAR_LOW_FPS`,
/// `patches/fsr3-car-low-fps.patch`); without it the passes are the car fix's.
const LOW_FPS: &str = "LARP_LOW_FPS=1";

/// Output, shader (`ffx_frameinterpolation_<shader>.hlsl`), extra defines.
const PASSES: [(&str, &str, &[&str]); 8] = [
    ("disocclusion.dxil", "disocclusion_mask_pass", &[]),
    ("disocclusion-inverted.dxil", "disocclusion_mask_pass", &[INVERTED]),
    ("interpolation.dxil", "pass", &[]),
    ("interpolation-no-edge.dxil", "pass", &[NO_EDGE]),
    ("disocclusion-low-fps.dxil", "disocclusion_mask_pass", &[LOW_FPS]),
    ("disocclusion-inverted-low-fps.dxil", "disocclusion_mask_pass", &[INVERTED, LOW_FPS]),
    ("interpolation-low-fps.dxil", "pass", &[LOW_FPS]),
    ("interpolation-no-edge-low-fps.dxil", "pass", &[NO_EDGE, LOW_FPS]),
];

/// The same for a picture of any moment between two frames ([`MOMENT_PATCH`]).
const MOMENT_PASSES: [(&str, &str, &[&str]); 7] = [
    ("moment-setup.dxil", "setup_pass", &[]),
    ("moment-depth.dxil", "reconstruct_previous_depth_pass", &[]),
    ("moment-depth-inverted.dxil", "reconstruct_previous_depth_pass", &[INVERTED]),
    ("moment-vectors.dxil", "game_motion_vector_field_pass", &[]),
    ("moment-disocclusion.dxil", "disocclusion_mask_pass", &[]),
    ("moment-disocclusion-inverted.dxil", "disocclusion_mask_pass", &[INVERTED]),
    ("moment-interpolation.dxil", "pass", &[NO_EDGE]),
];

/// The pass put in place of those of AMD's nothing of [`MOMENT_PASSES`] reads (its optical flow).
const NOTHING: &str = "moment-nothing.dxil";

/// Compiles [`PASSES`] and [`MOMENT_PASSES`] into `OUT_DIR`. Without the SDK's files ([`sources`]) each is an empty
/// file, which `src/fgcar/swap.rs` reads as "not in this build", and the fixes stay off.
fn passes() {
    let out = PathBuf::from(std::env::var_os("OUT_DIR").expect("OUT_DIR"));
    let Some([patched, moment]) = sources() else {
        for name in PASSES.iter().chain(&MOMENT_PASSES).map(|pass| pass.0).chain([NOTHING]) {
            write(&out.join(name), &[]);
        }
        println!(
            "cargo:warning=FSR 3.1 frame generation fixes left out: the FidelityFX SDK v2.4.0 \
             files are not in target/ffx-fg-v2.4.0/stock. Run `{}` (it needs network), then \
             build again. See patches/README.md",
            fetch_command(false)
        );
        return;
    };
    let nothing = out.join("nothing.hlsl");
    write(&nothing, b"[numthreads(1, 1, 1)]\nvoid CS() {}\n");
    println!("cargo:rerun-if-env-changed=DXC");
    let compiler = dxc();
    let failed: Vec<String> = std::thread::scope(|scope| {
        let of = |sources: &Path, passes: &[(&'static str, &str, &'static [&'static str])]| -> Vec<_> {
            let fsr3 = sources.join("Kits/FidelityFX/framegeneration/fsr3");
            let from = |shader| fsr3.join(format!("internal/shaders/ffx_frameinterpolation_{shader}.hlsl"));
            passes.iter().map(|&(name, shader, defines)| (name, fsr3.join("include/gpu"), from(shader), defines)).collect()
        };
        let mut all = of(&patched, &PASSES);
        all.extend(of(&moment, &MOMENT_PASSES));
        all.push((NOTHING, out.clone(), nothing.clone(), &[]));
        let jobs: Vec<_> = all
            .into_iter()
            .map(|(name, include, from, defines)| {
                let (to, compiler) = (out.join(name), &compiler);
                scope.spawn(move || {
                    compile(compiler, &include, &from, defines, &to).map_err(|e| format!("{name}: {e}"))
                })
            })
            .collect();
        jobs.into_iter()
            .filter_map(|job| job.join().unwrap().err())
            .collect()
    });
    assert!(
        failed.is_empty(),
        "frame-interpolation passes:\n{}",
        failed.join("\n")
    );
}

fn compile(
    dxc: &Path,
    include: &Path,
    from: &Path,
    defines: &[&str],
    to: &Path,
) -> Result<(), String> {
    let mut command = Command::new(dxc);
    command.args([
        "-nologo",
        "-T",
        "cs_6_2",
        "-E",
        "CS",
        "-O3",
        "-HV",
        "2018",
        "-Qstrip_rootsignature",
    ]);
    command.args(["-DFFX_GPU=1", "-DFFX_HLSL=1", "-DFFX_HALF=0"]);
    for define in defines {
        command.arg(format!("-D{define}"));
    }
    let run = command
        .arg("-I")
        .arg(include)
        .arg("-Fo")
        .arg(to)
        .arg(from)
        .output()
        .map_err(|e| {
            format!(
                "dxc ({}) did not start: {e}; name the compiler in DXC",
                dxc.display()
            )
        })?;
    if !run.status.success() {
        return Err(String::from_utf8_lossy(&run.stderr).into_owned());
    }
    let bytes = std::fs::read(to).map_err(|e| format!("{}: {e}", to.display()))?;
    if bytes.get(..4) != Some(b"DXBC") {
        return Err("not a DXBC container".into());
    }
    if bytes[4..20].iter().all(|&b| b == 0) {
        return Err(format!(
            "unsigned (zero checksum): no dxil.dll beside {}",
            dxc.display()
        ));
    }
    Ok(())
}
