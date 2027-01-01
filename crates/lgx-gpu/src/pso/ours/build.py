"""build.py [--finish] [family or file ...]: compiles the programs here and writes list.rs. No card, no driver.
--finish: also the compute programs' code for the card, finished ahead of time: the command in FINISH, which is given modules and
writes <name>.<wave>.aco beside each.

A source (<family>/<any>.comp or .frag) says in lines of its own which of the title's programs it stands for:
  // program: <the 32 digits of its name> <32|64> [-DNAME=VALUE ...] [when <a form of When in ours.rs>]
  // sampler: <four words>            (its own samplers, in the order of OWN_SAMPLER)
"""
import os, pathlib, re, struct, subprocess, sys

HERE = pathlib.Path(__file__).resolve().parent
PROGRAM = re.compile(r'^// program: ([0-9a-f]{32}) (32|64)((?: -D\S+)*)(?: when (\w+\((\w+)\)))?\s*$', re.M)
SAMPLER = re.compile(r'^// sampler:((?: \w+){4})\s*$', re.M)


def sources():
    return sorted(p for p in HERE.glob('*/*') if p.suffix in ('.comp', '.frag'))


def run(*a):
    r = subprocess.run([str(x) for x in a], capture_output=True, text=True)
    if r.returncode:
        sys.exit(f'{" ".join(map(str, a[-3:]))}\n{r.stdout}{r.stderr}')


def open_ended(out):
    """Arrays as long as a sampler's stand-in lose their length: GLSL gives an array without one the highest constant it is
    read at, and a driver's compiler that makes room for each entry then asks for gigabytes."""
    data = out.read_bytes()
    words, constants, made, at = struct.unpack(f'<{len(data) // 4}I', data), {}, [], 5
    while at < len(words):
        op = words[at:at + (words[at] >> 16)]
        if op[0] == 4 << 16 | 43:
            constants[op[2]] = op[3]
        if op[0] == 4 << 16 | 28 and constants.get(op[3], 0) >> 16 == 0x5EED:
            op = (3 << 16 | 29, op[1], op[2])
        made += op
        at += words[at] >> 16
    out.write_bytes(struct.pack(f'<{5 + len(made)}I', *words[:5], *made))


def row(name, when, wave, out, own):
    file = lambda p: f'include_bytes!("{p.relative_to(HERE).as_posix()}")'
    made = out.with_suffix('.aco')
    return f'    Program {{ name: 0x{name}, when: When::{when or "Any"}, wave64: {str(wave == "64").lower()}, code: {file(out)}, made: {file(made) if made.exists() else "&[]"}, samplers: &[{own}] }},'


def main():
    finish = '--finish' in sys.argv
    wanted, rows, modules = [a for a in sys.argv[1:] if a != '--finish'], {}, []
    for src in sources():
        text = src.read_text(encoding='utf-8')
        samplers = [[int(w, 0) for w in m.split()] for m in SAMPLER.findall(text)]
        for name, wave, defines, when, value in PROGRAM.findall(text):
            # (The plain form, when(0) or when(false), has the plain file name.)
            form = '' if value in ('', '0', 'false') else '-' + re.sub(r'\W', '', when).lower()
            out = src.parent / f'{name}{form}.{wave}.spv'
            if not wanted or src.parent.name in wanted or src.name in wanted:
                run('glslc', '--target-env=vulkan1.3', '-O', '-I', HERE, *defines.split(), src, '-o', out)
                open_ended(out)
                run('spirv-val', '--target-env', 'vulkan1.3', out)
                out.with_suffix('.aco').unlink(missing_ok=True)
                modules += [out] * (src.suffix == '.comp')
                print(src.relative_to(HERE).as_posix(), name[:8], out.stat().st_size, 'bytes')
            if (name, when) in rows:
                sys.exit(f'{name} is written twice')
            if out.exists():
                own = ', '.join('[' + ', '.join(f'{w:#x}' for w in s) + ']' for s in samplers)
                rows[name, when] = name, when, wave, out, own
    if finish and modules:
        run(*os.environ['FINISH'].split(), *modules)
    lines = ['// Written by build.py from the sources beside it.', 'pub const PROGRAMS: &[Program] = &[', *(row(*rows[n]) for n in sorted(rows)), '];', '']
    (HERE / 'list.rs').write_text('\r\n'.join(lines), encoding='utf-8', newline='')


main()
