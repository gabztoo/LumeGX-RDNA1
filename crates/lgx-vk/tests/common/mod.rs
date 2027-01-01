//! Test helpers: LLVM's assembler as the stand-in for lgx-isa until it lands.

#![allow(dead_code)]

use std::path::PathBuf;

/// llc from the Rust toolchain (`rustc --print sysroot`), if present.
fn llc() -> Option<PathBuf> {
    let out = std::process::Command::new("rustc").args(["--print", "sysroot"]).output().ok()?;
    let root = PathBuf::from(String::from_utf8_lossy(&out.stdout).trim());
    let p = root.join("lib/rustlib/x86_64-pc-windows-msvc/bin/llc.exe");
    p.exists().then_some(p)
}

fn section(elf: &[u8], want: &str) -> Option<(usize, usize)> {
    let u16_at = |o: usize| u16::from_le_bytes(elf[o..o + 2].try_into().unwrap()) as usize;
    let u64_at = |o: usize| u64::from_le_bytes(elf[o..o + 8].try_into().unwrap()) as usize;
    let u32_at = |o: usize| u32::from_le_bytes(elf[o..o + 4].try_into().unwrap()) as usize;
    let (shoff, shentsize, shnum, shstrndx) = (u64_at(0x28), u16_at(0x3a), u16_at(0x3c), u16_at(0x3e));
    let strtab = u64_at(shoff + shstrndx * shentsize + 0x18);
    (0..shnum).map(|i| shoff + i * shentsize).find_map(|h| {
        let name = &elf[strtab + u32_at(h)..];
        let name = &name[..name.iter().position(|&b| b == 0).unwrap()];
        (name == want.as_bytes()).then(|| (u64_at(h + 0x18), u64_at(h + 0x20)))
    })
}

/// Assembles gfx1201 wave64 code; the machine code up to and including s_endpgm. None without llc.
pub fn assemble(tag: &str, asm: &str) -> Option<Vec<u8>> {
    let llc = llc()?;
    static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("lgx-vk-asm-{}-{n}-{tag}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let body = asm.trim().lines().map(str::trim).filter(|l| !l.is_empty()).collect::<Vec<_>>().join("\\0A");
    let ll = format!("define amdgpu_cs void @main() {{\n  call void asm sideeffect \"{body}\", \"\"()\n  ret void\n}}\n");
    std::fs::write(dir.join("t.ll"), ll).unwrap();
    let st = std::process::Command::new(llc)
        .args(["-mtriple=amdgcn--amdpal", "-mcpu=gfx1201", "-mattr=+wavefrontsize64", "-filetype=obj"])
        .arg(dir.join("t.ll"))
        .arg("-o")
        .arg(dir.join("t.o"))
        .status()
        .unwrap();
    assert!(st.success(), "llc failed on:\n{asm}");
    let o = std::fs::read(dir.join("t.o")).unwrap();
    let (off, size) = section(&o, ".text").unwrap();
    let code = &o[off..off + size];
    let end = code.chunks(4).position(|w| w == [0x00, 0x00, 0xb0, 0xbf]).expect("s_endpgm") * 4 + 4;
    let _ = std::fs::remove_dir_all(&dir);
    Some(code[..end].to_vec())
}

/// A compute program's SPIR-V from the Vulkan SDK's compiler. None without the SDK.
pub fn spirv(src: &str) -> Option<Vec<u32>> {
    let glslc = PathBuf::from(std::env::var_os("VULKAN_SDK")?).join("Bin/glslc.exe");
    let dir = std::env::temp_dir().join(format!("lgx-vk-comp-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("c.comp"), src).unwrap();
    let out = std::process::Command::new(glslc).args(["--target-env=vulkan1.3", "-O"]).arg(dir.join("c.comp")).arg("-o").arg(dir.join("c.spv")).output().ok()?;
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let b = std::fs::read(dir.join("c.spv")).unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    Some(b.chunks_exact(4).map(|c| u32::from_le_bytes(c.try_into().unwrap())).collect())
}
