"""Makes crates/larp-gpu/src/pipeline/fullest.bin: the title's mesh programs whose groups have as
many triangles as the mesh's header says (crates/larp-gpu/src/pipeline/fullest.rs says what for).

  set LARP_CHECK_CORPUS_FILE=<created-shaders.bin>
  set LARP_FULLEST_OUT=<empty folder>
  cargo test --release -p larp-gpu --lib the_mesh_programs_as_text -- --ignored --nocapture
  python fullest.py <that folder> <fullest.bin>

A program is listed only if, on every path of its code, the triangles it asks the card for are 1 or
what the header says of one of its groups, each step of that checked:
- the message is triangles << 12 | vertices, every value of the one shifted and the other under 1 << 12;
- the group is one of the header's: its number is compared with their count, or the rest by it.
Those for which that holds only where the first root constant's top four bits are 0 (no copies packed
into a group, no list of groups) are listed apart. What the walk does not know keeps a program off. The programs
are the game's: never keep the folder in a repository.
"""
import collections
import glob
import os
import re
import struct
import sys

BRANCH = re.compile(r'label_([0-9A-Fa-f]+)')
NO_RESULT = re.compile(r'(s_cmp|s_cbranch|s_branch|s_wait|s_nop|s_inst|s_setreg|s_send|s_endpgm|exp\b|\w*buffer_store|image_store|ds_write'
                       r'|s_bitcmp|v_cmpx|s_version|s_clause|s_barrier|s_ttrace|s_dcache|global_store|flat_store|s_code_end|v_nop)')
# Scalar instructions that leave the condition bit as it was; every other one is taken to write it.
KEEPS_SCC = re.compile(r's_(mov|cmov|cselect|load|buffer_load|waitcnt|nop|branch|cbranch|mul_|inst_prefetch|setreg|getreg|pack|brev|ff1|movk|bfm|send'
                       r'|bitset|sext|flbit|clause|ttrace|barrier|endpgm|code_end|dcache|version|getpc)')
# One name for the scalar and the vector form; True: the operands are the other way round.
SAME = {'s_add_i32': ('add', False), 's_add_u32': ('add', False), 'v_add_nc_u32': ('add', False),
        's_sub_i32': ('sub', False), 's_sub_u32': ('sub', False), 'v_sub_nc_u32': ('sub', False), 'v_subrev_nc_u32': ('sub', True),
        's_and_b32': ('and', False), 'v_and_b32': ('and', False), 's_or_b32': ('or', False), 'v_or_b32': ('or', False),
        's_lshl_b32': ('shl', False), 'v_lshlrev_b32': ('shl', True), 's_lshr_b32': ('shr', False), 'v_lshrrev_b32': ('shr', True),
        's_mul_i32': ('mul', False), 'v_mul_lo_u32': ('mul', False), 's_mul_hi_u32': ('mulhi', False), 'v_mul_hi_u32': ('mulhi', False),
        's_min_u32': ('min', False), 'v_min_u32': ('min', False)}
TRY = (0xe0000000, 0x10000000, 0xf0000000)
ANY_ORDER = {'add', 'and', 'or', 'mul', 'mulhi', 'min', 'mul_f'}
BOTH = {'s_and_b64', 's_or_b64'}


def regs(o):
    m = re.fullmatch(r'-?\|?([sv])(\d+)\|?', o)
    if m:
        return [(m[1], int(m[2]))]
    m = re.fullmatch(r'-?\|?([sv])\[(\d+):(\d+)\]\|?', o)
    if m:
        return [(m[1], i) for i in range(int(m[2]), int(m[3]) + 1)]
    return [(o[:3] if o.startswith('vcc') else o, 0)] if o in ('m0', 'exec', 'vcc', 'vcc_lo', 'vcc_hi') else []


def number(o):
    """The number an operand says, None for any other."""
    m = re.fullmatch(r'lit\((0x[0-9a-f]+)\)|(0x[0-9a-f]+)|(-?\d+)', o)
    return 0 if o == 'null' else None if not m else int(m[1] or m[2], 16) if m[1] or m[2] else int(m[3]) & 0xffffffff


class Unknown(Exception):
    pass


class Program:
    """A program's code, and what a register holds at an instruction as a node: `(name, operands...)`,
    kept once each and named by a number. `either`: one of several, by the way the code came.
    With `none`, an argument's register: as the program runs where its top three bits are 0."""

    def __init__(self, text):
        self.roots, self.used, self.code, self.none = [], [], [], None
        at = {}
        for line in text.splitlines():
            m = re.match(r'root (\w+)(?:\(\d+\))? user (\d+) slot (\d+)$', line)
            if m:
                self.roots.append((m[1], int(m[2]), int(m[3])))
                continue
            m = re.match(r'used (\w+)(?:\(\d+\))? (\w+)(?:\(\d+\))? at (\d+) register (\d+) stride (\d+) slot (\d+)$', line)
            if m:
                self.used.append((m[1], m[2], *map(int, m.groups()[2:])))
                continue
            m = re.match(r'([0-9a-f]{6}): (\S+)\s*(.*)$', line)
            if m:
                at[int(m[1], 16)] = len(self.code)
                self.code.append((m[2], [x.strip() for x in re.split(r',(?![^\[(]*[\])])', m[3])] if m[3] else []))
        n = len(self.code)
        self.behind = [[] for _ in range(n)]
        self.writes, self.empty = [], set()
        for i, (op, a) in enumerate(self.code):
            if op.startswith(('s_setpc', 's_swappc', 's_call', 's_rfe')) or 'movrel' in op or op == '?':
                raise Unknown(op)
            if op != 's_branch' and not op.startswith('s_endpgm') and i + 1 < n:
                self.behind[i].append(i + 1)
            if op == 's_branch' or op.startswith('s_cbranch'):
                m = BRANCH.search(' '.join(a))
                if not m or int(m[1], 16) not in at:
                    raise Unknown('branch')
                self.behind[i].append(at[int(m[1], 16)])
            out = {('exec', 0)} if op.startswith('v_cmpx') or 'saveexec' in op else set()
            if op.startswith('s_') and not KEEPS_SCC.match(op):
                out.add(('scc', 0))
            if a and not NO_RESULT.match(op):
                out |= set(regs(a[0]))
                if len(a) > 1 and op.startswith(('v_add_co', 'v_sub_co', 'v_subrev_co', 'v_addc', 'v_subb', 'v_div_scale', 'v_mad_u64', 'v_mad_i64', 'v_swap')):
                    out |= set(regs(a[1]))
            self.writes.append(out)
        self.ways()

    def ways(self):
        """The ways through the code that can be gone, from its start."""
        self.before = [[] for _ in self.code]
        self.reached, todo = {0}, [0]
        while todo:
            i = todo.pop()
            for j in self.behind[i]:
                self.before[j].append(i)
                if j not in self.reached:
                    self.reached.add(j)
                    todo.append(j)
        self.nodes, self.ids, self.held, self.asked = [], {}, {}, {}

    def without(self, argument, bits):
        """Leaves out the ways not gone where `bits` of `argument` are 0."""
        self.none = (argument, bits)
        self.ways()
        for i in sorted(self.reached):
            op, a = self.code[i]
            if op not in ('s_cbranch_vccnz', 's_cbranch_vccz', 's_cbranch_scc0', 's_cbranch_scc1'):
                continue
            try:
                holds = self.holds(self.node(i, ('scc', 0) if 'scc' in op else ('vcc', 0)), i)
            except Unknown:
                continue
            if holds is not None:
                taken = holds == (op in ('s_cbranch_vccnz', 's_cbranch_scc1'))
                self.behind[i] = [self.behind[i][1 if taken else 0]]
        self.ways()
        # What then runs for no lane writes no lane's register.
        for i in self.reached:
            op, a = self.code[i]
            if op == 'v_cmpx_lt_i32' and a[0] == 'exec':
                x, y = (self.is_(self.operand(i, o)) for o in a[1:3])
                if x is not None and y is not None and (x ^ 1 << 31) >= (y ^ 1 << 31):
                    self.empty.add(i)
        for i in self.reached:
            if self.sources(i, ('exec', 0)) <= self.empty:
                self.writes[i] = {w for w in self.writes[i] if w[0] != 'v'}
        self.ways()
        # (The program began with a lane.)
        for i in self.reached:
            if self.code[i][0] == 's_cbranch_execz' and self.every_lane(i):
                self.behind[i] = [self.behind[i][0]]
        self.ways()

    def sources(self, i, reg):
        """The instructions whose write of `reg` instruction `i` may read; -1: none on some path."""
        key = (i, reg)
        if key in self.asked:
            return self.asked[key]
        found, seen, todo = set(), set(), list(self.before[i])
        if i == 0:
            found.add(-1)
        while todo:
            j = todo.pop()
            if j in seen:
                continue
            seen.add(j)
            if reg in self.writes[j]:
                found.add(j)
                continue
            if j == 0:
                found.add(-1)
            todo += self.before[j]
        self.asked[key] = found
        return found

    def make(self, *what):
        if what[0] in ANY_ORDER:
            what = (what[0], *sorted(what[1:]))
        if what not in self.ids:
            self.ids[what] = len(self.nodes)
            self.nodes.append(what)
        return self.ids[what]

    def node(self, i, r):
        """What register `r` holds where instruction `i` begins."""
        found = set()
        for j in self.sources(i, r):
            if j < 0:
                found.add(self.make('argument', *r))
                continue
            if (j, r) not in self.held:
                self.held[j, r] = None
                self.held[j, r] = self.result(j, r)
            found |= {self.make('other', j, 'loop', r)} if self.held[j, r] is None else self.each(self.held[j, r])
        return found.pop() if len(found) == 1 else self.make('either', *sorted(found))

    def each(self, n):
        return set(self.nodes[n][1:]) if self.nodes[n][0] == 'either' else {n}

    def operand(self, i, o):
        if number(o) is not None:
            return self.make('is', number(o))
        r = regs(o)
        if o.startswith(('-', '|')) or not r or len(r) != 1 and o != 'exec':
            return self.make('other', i, o)
        return self.node(i, r[0])

    def pair(self, i, o):
        """A mask of lanes: both halves by one instruction."""
        r = regs(o)
        if o == 'exec':
            return self.make('all' if self.every_lane(i) else 'some', *(() if self.every_lane(i) else (i,)))
        if number(o) is not None:
            return self.make('is', number(o))
        if len(r) == 1:
            return self.node(i, r[0])
        low, high = self.sources(i, r[0]), self.sources(i, r[1])
        return self.node(i, r[0]) if low == high else self.make('other', i, o)

    def result(self, j, r):
        op, a = self.code[j]
        other = self.make('other', j, r)
        if (r[0] == 'v' or op.startswith('v_') and op != 'v_readfirstlane_b32') and not self.every_lane(j):
            return self.make('some lanes', j)
        if r == ('scc', 0):
            m = re.fullmatch(r's_cmp_(eq|lg|gt|ge|lt|le)_u32', op)
            return self.make('cmp', m[1], self.operand(j, a[0]), self.operand(j, a[1])) if m else other
        if len(a) > 3 and op != 'v_cndmask_b32' and not re.search(r'load|bfe|lshl_add|and_or|cndmask', op):
            return other
        if any(' ' in x for x in a) and 'load' not in op:
            return other
        if op in ('s_mov_b32', 'v_mov_b32', 'v_readfirstlane_b32'):
            return self.operand(j, a[1])
        if op == 's_mov_b64':
            return self.pair(j, a[1])
        if op in BOTH:
            return self.make(op[2:-4] + '64', *sorted(self.pair(j, x) for x in a[1:3]))
        if op in SAME:
            name, turned = SAME[op]
            x, y = (self.operand(j, o) for o in a[1:3])
            return self.make(name, *((y, x) if turned else (x, y)))
        if op == 's_bfe_u32':
            bits = number(a[2])
            return other if bits is None else self.bits(self.operand(j, a[1]), bits & 31, bits >> 16 & 127)
        if op == 'v_bfe_u32':
            at, wide = number(a[2]), number(a[3])
            return other if at is None or wide is None else self.bits(self.operand(j, a[1]), at, wide)
        if op == 'v_lshl_add_u32':
            return self.make('add', self.make('shl', self.operand(j, a[1]), self.operand(j, a[2])), self.operand(j, a[3]))
        if op == 's_cselect_b32':
            return self.make('if', self.node(j, ('scc', 0)), self.operand(j, a[1]), self.operand(j, a[2]))
        if op == 's_cselect_b64':
            return self.make('if', self.node(j, ('scc', 0)), self.pair(j, a[1]), self.pair(j, a[2]))
        if op == 'v_cndmask_b32':
            return self.make('if', self.pair(j, a[3]), self.operand(j, a[2]), self.operand(j, a[1]))
        m = re.fullmatch(r'v_cmp_(eq|ne|gt|ge|lt|le)_u32', op)
        if m:
            return self.make('cmp', m[1].replace('ne', 'lg'), self.operand(j, a[1]), self.operand(j, a[2]))
        if op in ('v_cvt_f32_u32', 'v_cvt_f32_ubyte0', 'v_rcp_iflag_f32', 'v_cvt_u32_f32') and len(a) == 2:
            return self.make(op[2:], self.operand(j, a[1]))
        if op in ('v_mul_legacy_f32', 'v_mul_f32'):
            return self.make('mul_f', self.operand(j, a[1]), self.operand(j, a[2]))
        if op == 's_not_b32':
            return self.make('not', self.operand(j, a[1]))
        if op.startswith('s_buffer_load_dword'):
            word = 4 * regs(a[0]).index(r)
            return self.make('load', self.view(j, regs(a[1])), self.plus(self.operand(j, a[2]), word))
        if re.fullmatch(r'buffer_load_dword(x\d)?', op):
            tail = a[2].split() + [w for x in a[3:] for w in x.split()]
            offset = sum(int(w[7:]) for w in tail if w.startswith('offset:'))
            if set(w.split(':')[0] for w in tail[1:]) - {'0', 'offen', 'offset', 'glc', 'slc', 'dlc'} or 'offen' not in tail or tail[1] != '0':
                return other
            return self.make('load', self.view(j, regs(tail[0])), self.plus(self.operand(j, a[1]), offset + 4 * regs(a[0]).index(r)))
        return other

    def bits(self, x, at, wide):
        """`wide` bits of `x` from `at` on."""
        return self.make('and', self.make('shr', x, self.make('is', at)) if at else x, self.make('is', (1 << wide) - 1))

    def plus(self, x, n):
        what = self.nodes[x]
        return x if not n else self.make('is', what[1] + n) if what[0] == 'is' else self.make('add', x, self.make('is', n))

    def view(self, i, four):
        """The view in the registers `four`: the argument its table came by and its bytes in the table."""
        found = [self.sources(i, r) for r in four]
        if len(four) != 4 or any(f != found[0] for f in found) or len(found[0]) != 1 or -1 in found[0]:
            return self.make('other', i, 'view')
        j = min(found[0])
        op, a = self.code[j]
        at = number(a[2]) if op.startswith('s_load_dword') else None
        to = regs(a[0])
        if at is None or to.index(four[0]) % 4 or to.index(four[3]) != to.index(four[0]) + 3:
            return self.make('other', j, 'view')
        return self.make('view', self.operand(j, 's%d' % regs(a[1])[0][1]), at + 4 * to.index(four[0]))

    def every_lane(self, i, seen=()):
        """Instruction `i` runs for all lanes the program began with (a vector write there leaves no
        lane what it had before)."""
        for j in self.sources(i, ('exec', 0)):
            if j < 0:
                continue
            op, a = self.code[j]
            # (All but none.)
            but_none = op == 's_andn2_b64' and a[2] == 'exec' and self.sources(j, ('exec', 0)) <= self.empty
            if op != 's_mov_b64' and not but_none or a[0] != 'exec':
                return False
            if a[1] == '-1' or j in seen:
                continue
            for q in self.sources(j, regs(a[1])[0]) if regs(a[1]) else [-1]:
                if q < 0 or self.code[q][0] != 's_mov_b64' or self.code[q][1][1] != 'exec' or not self.every_lane(q, (*seen, j)):
                    return False
        return True

    def is_(self, n):
        """The number `n` is, if it is one always."""
        what = self.nodes[n]
        if what[0] == 'is':
            return what[1]
        if self.none and what[0] in ('shr', 'and'):
            for x, y in (what[1:], what[:0:-1]) if what[0] == 'and' else (what[1:],):
                by = self.nodes[y][1] if self.nodes[y][0] == 'is' else None
                if by is not None and self.nodes[x] == ('argument', 's', self.none[0]):
                    left = by if what[0] == 'and' else 0xffffffff << by & 0xffffffff
                    if not left & ~self.none[1]:
                        return 0
        return None

    def holds(self, n, i):
        """Whether condition `n` holds (for a lane mask: for all lanes); None: it may or may not."""
        what = self.nodes[n]
        if what[0] == 'all':
            return True
        if what[0] == 'is':
            return False if what[1] == 0 else None
        if what[0] == 'cmp':
            x, y = self.is_(what[2]), self.is_(what[3])
            if x is None or y is None:
                return None
            return {'eq': x == y, 'lg': x != y, 'gt': x > y, 'ge': x >= y, 'lt': x < y, 'le': x <= y}[what[1]]
        if what[0] == 'if':
            c = self.holds(what[1], i)
            return None if c is None else self.holds(what[2 if c else 3], i)
        if what[0] in ('and64', 'or64'):
            x, y = self.holds(what[1], i), self.holds(what[2], i)
            if what[0] == 'and64':
                return False if False in (x, y) else True if x and y else None
            return True if True in (x, y) else False if (x, y) == (False, False) else None
        return None

    def most(self, n):
        """The most `n` can be."""
        what, full = self.nodes[n], 0xffffffff
        if self.is_(n) is not None:
            return self.is_(n)
        if what[0] == 'either':
            return max(map(self.most, what[1:]))
        if what[0] == 'if':
            return max(self.most(what[2]), self.most(what[3]))
        if what[0] in ('and', 'min'):
            return min(self.most(what[1]), self.most(what[2]))
        if what[0] in ('add', 'mul'):
            x, y = self.most(what[1]), self.most(what[2])
            return min(full, x + y if what[0] == 'add' else x * y)
        if what[0] == 'shr' and self.is_(what[2]) is not None:
            return self.most(what[1]) >> (self.is_(what[2]) & 31)
        return full

    def groups(self, n):
        """`n` is the header's number of groups; which view the header is."""
        what = self.nodes[n]
        if what[0] == 'and' and 0x1ffff in map(self.is_, what[1:]):
            load = self.nodes[what[1] if self.is_(what[2]) == 0x1ffff else what[2]]
            if load[0] == 'load' and self.is_(load[2]) == 0:
                return load[1]
        return None

    def rest(self, n):
        """`(x, d)` where `n` is the rest of x by d, as the compiler writes that out."""
        def corrected(n):
            what = self.nodes[n]
            if what[0] != 'if' or self.nodes[what[1]][0] != 'cmp':
                return None
            _, how, x, y = self.nodes[what[1]]
            d, r = (x, y) if how == 'le' else (y, x) if how == 'ge' else (None, None)
            return (r, d) if d is not None and what[3] == r and what[2] == self.make('sub', r, d) else None
        two = corrected(n)
        one = two and corrected(two[0])
        if not one or one[1] != two[1]:
            return None
        d = two[1]
        what = self.nodes[one[0]]
        if what[0] != 'sub':
            return None
        x, product = what[1], self.nodes[what[2]]
        if product[0] != 'mul' or d not in product[1:]:
            return None
        about = [self.make(c, d) for c in (('cvt_f32_u32', 'cvt_f32_ubyte0') if self.most(d) < 256 else ('cvt_f32_u32',))]
        for f in about:
            z = self.make('cvt_u32_f32', self.make('mul_f', self.make('rcp_iflag_f32', f), self.make('is', 0x4f7ffffe)))
            z = self.make('add', z, self.make('mulhi', z, self.make('mul', self.make('sub', self.make('is', 0), d), z)))
            if self.make('mul', self.make('mulhi', x, z), d) == what[2]:
                return x, d
        return None

    def triangles(self, n):
        """Every value `n` may have is 1, or what the header says of one of its groups, plus 1."""
        what = self.nodes[n]
        if self.is_(n) == 1:
            return
        if what[0] == 'either':
            for x in what[1:]:
                self.triangles(x)
        elif what[0] == 'if':
            c = self.holds(what[1], None)
            for x in what[2:] if c is None else [what[2 if c else 3]]:
                self.triangles(x)
        elif what[0] == 'add' and 1 in map(self.is_, what[1:]):
            self.counted(what[1] if self.is_(what[2]) == 1 else what[2])
        else:
            raise Unknown('triangles by ' + what[0])

    def counted(self, n):
        what = self.nodes[n]
        if what[0] == 'either':
            for x in what[1:]:
                self.counted(x)
            return
        if what[0] == 'and' and 127 in map(self.is_, what[1:]):
            what = self.nodes[what[1] if self.is_(what[2]) == 127 else what[2]]
            if what[0] == 'shr' and self.is_(what[2]) == 7:
                for x in self.each(what[1]):
                    load = self.nodes[x]
                    if load[0] != 'load':
                        raise Unknown('the word by ' + load[0])
                    self.headers.add(load[1])
                    self.place(load[1], load[2], None)
                return
        raise Unknown('count by ' + what[0])

    def under(self, header, n):
        """Where `n` is a choice by a number being under the header's groups: which operand is taken then,
        and that number."""
        what = self.nodes[n]
        if what[0] != 'if' or self.nodes[what[1]][0] != 'cmp':
            return None
        _, how, x, y = self.nodes[what[1]]
        side, small, many = {'gt': (2, y, x), 'lt': (2, x, y), 'le': (3, y, x), 'ge': (3, x, y)}.get(how, (0, x, x))
        return (side, small) if side and self.groups(many) == header else None

    def place(self, header, n, within):
        """`n` is where the first word of one of the header's groups lies: 12 behind 16 for each group before
        it, of which there are fewer than groups. `within`: a number known to be under theirs here."""
        what = self.nodes[n]
        if self.is_(n) == 12:
            return
        if what[0] == 'either':
            for x in what[1:]:
                self.place(header, x, within)
            return
        side = self.under(header, n)
        if side:
            self.place(header, what[side[0]], side[1])
            self.place(header, what[5 - side[0]], within)
            return
        if what[0] in ('add', 'or') and 12 in map(self.is_, what[1:]):
            sixteens = self.nodes[what[1] if self.is_(what[2]) == 12 else what[2]]
            if sixteens[0] == 'shl' and self.is_(sixteens[2]) == 4:
                self.group(header, sixteens[1], within)
                return
        raise Unknown('place by ' + what[0])

    def group(self, header, n, within):
        """`n` is the number of one of the header's groups."""
        what = self.nodes[n]
        if self.is_(n) == 0 or n == within:
            return
        if what[0] == 'either':
            for x in what[1:]:
                self.group(header, x, within)
            return
        r = self.rest(n)
        if r and self.groups(r[1]) == header:
            return
        side = self.under(header, n)
        if not side:
            raise Unknown('a group not known to be one')
        self.group(header, what[side[0]], side[1])
        self.group(header, what[5 - side[0]], within)

    def message(self):
        """What the program asks the card for is `triangles` << 12 | vertices, those under 1 << 12."""
        self.headers = set()
        sends = [i for i in self.reached if self.code[i][0] == 's_sendmsg' and 'GS_ALLOC_REQ' in ' '.join(self.code[i][1])]
        if not sends:
            raise Unknown('no message')
        for i in sends:
            for n in self.each(self.node(i, ('m0', 0))):
                what = self.nodes[n]
                if what[0] != 'or':
                    raise Unknown('message by ' + what[0])
                high = [x for x in what[1:] if all(self.nodes[y][0] == 'shl' and self.is_(self.nodes[y][2]) == 12 for y in self.each(x))]
                low = [x for x in what[1:] if x not in high]
                if len(high) != 1 or len(low) != 1:
                    raise Unknown('message without triangles')
                if self.most(low[0]) >> 12:
                    raise Unknown('vertices without a bound')
                for x in self.each(high[0]):
                    self.triangles(self.nodes[x][1])
        # The header is where the layer looks for it (`header_by`): the argument is s16 on for the first.
        raw = [(register, at) for kind, root, at, register, stride, slot in self.used
               if (kind, root, stride, slot) == ('Srv', 'Table', 1, 1)]
        tables = {user for root, user, slot in self.roots if root == 'Table' and slot == 1}
        if not raw or len(tables) != 1 or self.headers != {self.make('view', self.make('argument', 's', min(tables) + 8), 4 * min(raw)[1])}:
            raise Unknown('header elsewhere')

    def walk(self):
        """The bits of the first root constant that have to be 0 for that to hold: none, or all it takes;
        `Unknown` where the walk ends in anything else."""
        try:
            self.message()
            return 0
        except Unknown:
            constants = {user for root, user, _ in self.roots if root == 'Constants'}
            if len(constants) != 1:
                raise
        whole, why = self.behind, None
        for bits in TRY:
            self.behind = [list(b) for b in whole]
            self.without(min(constants) + 8, bits)
            try:
                self.message()
                return bits
            except Unknown as e:
                why = e
        raise why


def main(folder, out):
    parts, off, others = ([], []), collections.Counter(), set()
    for f in sorted(glob.glob(os.path.join(folder, '*.txt'))):
        beginning = int(os.path.basename(f)[:8], 16)
        try:
            with open(f, encoding='utf-8') as text:
                parts[Program(text.read()).walk() != 0].append(beginning)
        except Unknown as e:
            off[str(e)] += 1
            others.add(beginning)
    for part in parts:
        assert len(set(part)) == len(part), 'two programs with one beginning'
        part.sort()
    assert not set(parts[0]) & set(parts[1])
    assert not others & (set(parts[0]) | set(parts[1])), 'a program not listed begins as a listed one'
    with open(out, 'wb') as f:
        f.write(struct.pack('<I', len(parts[0])) + b''.join(struct.pack('<I', h) for part in parts for h in part))
    print(f'{len(parts[0])} plain, {len(parts[1])} with the condition, not listed {sum(off.values())}: {dict(off)}')


if __name__ == '__main__':
    sys.setrecursionlimit(20000)
    main(*sys.argv[1:])
