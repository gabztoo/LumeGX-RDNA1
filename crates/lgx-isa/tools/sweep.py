import subprocess, os, re, tempfile, sys, json
BIN = os.environ.get("LLVM_BIN") or subprocess.run(["rustc", "--print", "sysroot"], capture_output=True, text=True).stdout.strip() + r"\lib\rustlib\x86_64-pc-windows-msvc\bin"
def disasm_many(cands, cpu):
    """cands: list of (key, [words]); returns {key: text of first instruction}."""
    d = tempfile.mkdtemp()
    fns=[]
    for i,(k,ws) in enumerate(cands):
        body="\\0A".join(f".long 0x{w:08x}" for w in ws+[0xbfb00000 if cpu.startswith("gfx12") else 0xbf810000])
        fns.append(f'define amdgpu_cs void @f{i}() {{\n call void asm sideeffect "{body}", ""()\n ret void\n}}\n')
    open(os.path.join(d,"t.ll"),"w").write("".join(fns))
    r=subprocess.run([BIN+r"\llc.exe","-mtriple=amdgcn--amdpal",f"-mcpu={cpu}","-mattr=+wavefrontsize64","-filetype=obj",os.path.join(d,"t.ll"),"-o",os.path.join(d,"t.o")],capture_output=True,text=True)
    assert r.returncode==0, r.stderr[:2000]
    r=subprocess.run([BIN+r"\llvm-objdump.exe","-d",f"--mcpu={cpu}","--mattr=+wavefrontsize64",os.path.join(d,"t.o")],capture_output=True,text=True)
    res={}; cur=None; first=False
    for l in r.stdout.splitlines():
        m=re.match(r"^[0-9a-f]+ <f(\d+)>:",l)
        if m: cur=int(m.group(1)); first=True; continue
        if cur is not None and first:
            m=re.match(r"\s+(\S.*?)\s*//\s*[0-9A-F]+:",l)
            if m: res[cands[cur][0]]=m.group(1); first=False
    return res
ENC12 = {
 "sop2": (128, lambda op: [0x80000000|op<<23]),
 "sopk": (32, lambda op: [0xb0000000|op<<23, 0]),
 "sop1": (256, lambda op: [0xbe800000|op<<8]),
 "sopc": (128, lambda op: [0xbf000000|op<<16]),
 "sopp": (128, lambda op: [0xbf800000|op<<16]),
 "smem": (64, lambda op: [0xf4000000|op<<13, 0xf8000000]),
 "vop1": (256, lambda op: [0x7e000000|op<<9|0x100]),
 "vop2": (64, lambda op: [op<<25|0x100]),
 "vopc": (256, lambda op: [0x7c000000|op<<17|0x100]),
 "vop3": (1024, lambda op: [0xd4000000|op<<16, 0x100|0x101<<9|0x102<<18]),
 "vop3p": (128, lambda op: [0xcc000000|op<<16, 0x100|0x101<<9|0x102<<18]),
 "ds": (256, lambda op: [0xd8000000|op<<18, 0]),
 "vbuffer": (256, lambda op: [0xc400007c|op<<14, 0x80800000, 0]),
 "vimage": (256, lambda op: [0xd0000000|op<<14, 0x00000000, 0]),
 "vsample": (256, lambda op: [0xe4000000|op<<14, 0x00000000, 0]),
 "vflat": (256, lambda op: [0xec00007c|op<<14, 0, 0]),
 "vglobal": (256, lambda op: [0xee00007c|op<<14, 0, 0]),
}
if __name__=="__main__":
    out={}
    for enc,(n,f) in ENC12.items():
        r=disasm_many([(op,f(op)) for op in range(n)],"gfx1201")
        t={}
        for op,txt in r.items():
            name=txt.split()[0]
            if name.startswith(".long") or name in ("s_endpgm",) and op!=48 and enc=="sopp" and False: continue
            if name.startswith("."): continue
            name=re.sub(r"_e(32|64)$","",name)
            t.setdefault(name,op)
        out[enc]=t
        print(enc,len(t),file=sys.stderr)
    json.dump(out,open("ops12.json","w"),indent=0,sort_keys=True)
