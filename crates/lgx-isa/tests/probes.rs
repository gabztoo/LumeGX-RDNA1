//! The three probe programs (`probes/vkprobe`: compute, UI vertex, UI pixel) translate to code equivalent to the
//! hand translations that ran on the card. Skipped without the pipeline cache or LLVM.

use larp_shader::dxbc::{Container, FourCC};
use larp_shader::native::{NativeProgram, StageIo, native_programs};
use lgx_isa::frame::PsInputs;
use lgx_isa::{Frame, translate};

/// The folder of the LLVM tools: `LLVM_BIN`, else those of the Rust toolchain in use (its component `llvm-tools`).
fn llvm_bin() -> std::path::PathBuf {
    if let Some(dir) = std::env::var_os("LLVM_BIN") {
        return dir.into();
    }
    let said = std::process::Command::new("rustc").args(["--print", "sysroot"]).output().map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned());
    std::path::Path::new(&said.unwrap_or_default()).join("lib/rustlib/x86_64-pc-windows-msvc/bin")
}

/// The program whose container's blake3 starts with `id` (16 hex).
fn program(id: &str) -> Option<NativeProgram> {
    let path = std::path::Path::new(&std::env::var("LOCALAPPDATA").ok()?).join(r"larp\cache\pipelines\created-shaders.bin");
    let bytes = std::fs::read(path).ok()?;
    let mut rest = bytes.strip_prefix(b"VICPSHD1")?;
    while rest.len() >= 4 {
        let n = u32::from_le_bytes(rest[..4].try_into().unwrap()) as usize;
        let c = rest.get(4..4 + n)?;
        rest = &rest[4 + n..];
        if !blake3::hash(c).to_hex().starts_with(id) {
            continue;
        }
        let cont = Container::parse(c).ok()?;
        return native_programs(cont.part(FourCC(*b"DXIL"))?.data).ok()?.into_iter().next();
    }
    None
}

/// Our disassembly, one instruction per line without the encoding comment.
fn disasm(code: &[u8]) -> Option<Vec<String>> {
    let objcopy = llvm_bin().join("llvm-objcopy.exe");
    if !objcopy.exists() {
        return None;
    }
    let dir = std::env::temp_dir().join(format!("lgx_isa_probe_{}_{}", std::process::id(), blake3::hash(code).to_hex()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("c.bin"), code).unwrap();
    let ok = std::process::Command::new(objcopy)
        .args(["-I", "binary", "-O", "elf64-x86-64", "--rename-section", ".data=.text,code,alloc,load,contents"])
        .arg(dir.join("c.bin"))
        .arg(dir.join("c.o"))
        .status()
        .unwrap()
        .success();
    assert!(ok);
    let out = std::process::Command::new(llvm_bin().join("llvm-objdump.exe"))
        .args(["-d", "--triple=amdgcn--amdpal", "--mcpu=gfx1201", "--mattr=+wavefrontsize64"])
        .arg(dir.join("c.o"))
        .output()
        .unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    Some(
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .filter(|l| l.starts_with('\t'))
            .map(|l| l.split("//").next().unwrap().split_whitespace().collect::<Vec<_>>().join(" "))
            .filter(|l| l != "s_code_end")
            .collect(),
    )
}

fn count(lines: &[String], prefix: &str) -> usize {
    lines.iter().filter(|l| l.starts_with(prefix)).count()
}

#[test]
fn compute_clear_luminance() {
    let Some(p) = program("9d3ff491fc2f5d84") else { return eprintln!("no pipeline cache: skipped") };
    let mut f = Frame::carrier_compute(15);
    f.sys.workgroup_id = [Some(117), Some(115), Some(115)];
    let x = translate(&p, &f).unwrap();
    let Some(d) = disasm(&x.code) else { return };
    // The hand version: one V# load, four typed stores of zeros / -1 at indices 0-3.
    assert_eq!(count(&d, "s_load_b128"), 1, "{d:#?}");
    assert_eq!(count(&d, "buffer_store_format_xyzw"), 4, "{d:#?}");
    assert_eq!(count(&d, "s_wait_kmcnt 0x0"), 1);
    assert!(d.iter().any(|l| l.ends_with("null idxen")));
    assert_eq!(d.last().unwrap(), "s_endpgm");
    assert_eq!(x.uses.user_dwords, 6);
}

#[test]
fn vertex_ui() {
    let Some(p) = program("2fa717a8f18d6064") else { return eprintln!("no pipeline cache: skipped") };
    let x = translate(&p, &Frame::carrier_vertex(5)).unwrap();
    let Some(d) = disasm(&x.code) else { return };
    // As the hand version: NGG prologue, inline fetch of one xy input, the 4x2 transform, prim + pos export, one
    // parameter to the attribute ring.
    assert_eq!(count(&d, "s_and_saveexec_b64 s[6:7], vcc"), 1);
    assert_eq!(count(&d, "buffer_load_format_xy "), 1, "{d:#?}");
    assert!(d.iter().any(|l| l.starts_with("v_add_nc_u32") && l.contains("s14")), "base vertex: {d:#?}");
    assert_eq!(count(&d, "s_buffer_load_b512"), 1);
    assert_eq!(count(&d, "v_fma_f32"), 4);
    assert_eq!(count(&d, "v_fmac_f32"), 4);
    assert_eq!(count(&d, "export prim"), 1);
    assert_eq!(count(&d, "export pos0"), 1);
    assert_eq!(count(&d, "buffer_store_b128"), 1);
    assert!(d.iter().any(|l| l.starts_with("s_load_b128 s[0:3], s[8:9], 0xb0")));
    assert_eq!(x.uses.attributes, 1);
}

#[test]
fn pixel_ui() {
    let Some(p) = program("a45049dcdeafe7d9") else { return eprintln!("no pipeline cache: skipped") };
    let StageIo::Ps { input_addr, .. } = &p.io else { panic!("pixel program") };
    let f = Frame::carrier_pixel_inputs(5, PsInputs::carrier_ena(*input_addr));
    let x = translate(&p, &f).unwrap();
    let Some(d) = disasm(&x.code) else { return };
    // As the hand version: m0 from the prim mask (s6), two parameter loads + p10/p2, one sample, packed MRT0.
    assert!(d.iter().any(|l| l.starts_with("s_mov_b32 m0,")));
    assert!(d.iter().any(|l| l.contains(", s6")), "prim mask: {d:#?}");
    assert_eq!(count(&d, "ds_param_load"), 2);
    assert_eq!(count(&d, "v_interp_p10_f32"), 2);
    assert_eq!(count(&d, "v_interp_p2_f32"), 2);
    assert_eq!(count(&d, "image_sample"), 1);
    assert_eq!(count(&d, "v_cvt_pk_rtz_f16_f32"), 2);
    assert!(d.iter().any(|l| l.starts_with("export mrt0") && l.ends_with("off, off done")));
    assert!(x.uses.image_ops);
    assert_eq!(x.uses.mrt_fp16, 1);
}
