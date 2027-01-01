import subprocess, sys, os, re, tempfile
BIN = os.environ.get("LLVM_BIN") or subprocess.run(["rustc", "--print", "sysroot"], capture_output=True, text=True).stdout.strip() + r"\lib\rustlib\x86_64-pc-windows-msvc\bin"
def asm(lines, cpu="gfx1201", w64=True):
    """Assemble each line separately-ish: returns list of (line, words or error)."""
    d = tempfile.mkdtemp()
    body = "\\0A".join(l.replace('"','\\22') for l in lines)
    attr = "+wavefrontsize64" if w64 else "+wavefrontsize32"
    ll = f'define amdgpu_cs void @main() {{\n  call void asm sideeffect "{body}", ""()\n  ret void\n}}\n'
    open(os.path.join(d,"t.ll"),"w").write(ll)
    r = subprocess.run([BIN+r"\llc.exe","-mtriple=amdgcn--amdpal",f"-mcpu={cpu}",f"-mattr={attr}","-filetype=obj",os.path.join(d,"t.ll"),"-o",os.path.join(d,"t.o")],capture_output=True,text=True)
    if r.returncode: return None, r.stderr
    r = subprocess.run([BIN+r"\llvm-objdump.exe","-d",f"--mcpu={cpu}","--mattr=+wavefrontsize64",os.path.join(d,"t.o")],capture_output=True,text=True)
    out=[]
    for l in r.stdout.splitlines():
        if "s_endpgm" in l and out: out.append(("s_endpgm",[0xbfb00000])); break
        m = re.match(r"\s+(\S.*?)\s*//\s*([0-9A-F]+):((?: [0-9A-F]{8})+)", l)
        if m: out.append((m.group(1), [int(x,16) for x in m.group(3).split()]))
    return out, None
if __name__=="__main__":
    lines=[l for l in sys.stdin.read().splitlines() if l.strip()]
    cpu = sys.argv[1] if len(sys.argv)>1 else "gfx1201"
    out,err = asm(lines, cpu)
    if err: print(err); sys.exit(1)
    for t,w in out: print(" ".join(f"{x:08x}" for x in w).ljust(30), t)
