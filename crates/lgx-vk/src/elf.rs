//! The driver's pipeline binary: a relocatable AMDGPU PAL ELF (gfx1201) with `.text` holding each hardware stage's
//! code at its `_amdgpu_*_main` symbol and the PAL metadata as msgpack in an `NT_AMDGPU_METADATA` note. Read, edit
//! and write back: code replaced per symbol, metadata values changed (re-encoded, so values may grow).

use crate::{Error, Result};

fn bad(s: impl Into<String>) -> Error {
    Error::Pipeline(format!("ELF: {}", s.into()))
}

fn u16_at(b: &[u8], o: usize) -> u16 {
    u16::from_le_bytes(b[o..o + 2].try_into().unwrap())
}
fn u32_at(b: &[u8], o: usize) -> u32 {
    u32::from_le_bytes(b[o..o + 4].try_into().unwrap())
}
fn u64_at(b: &[u8], o: usize) -> u64 {
    u64::from_le_bytes(b[o..o + 8].try_into().unwrap())
}

/// s_code_end, the padding the hardware's instruction prefetch may read.
pub const CODE_END: [u8; 4] = [0x00, 0x00, 0x9f, 0xbf];
/// s_endpgm.
pub const ENDPGM: [u8; 4] = [0x00, 0x00, 0xb0, 0xbf];

#[derive(Clone, Debug)]
pub struct Section {
    pub name: String,
    /// The raw 64-byte section header (offset and size rewritten on write).
    pub header: [u8; 64],
    pub data: Vec<u8>,
}

impl Section {
    fn align(&self) -> u64 {
        u64_at(&self.header, 0x30).max(1)
    }
    fn is_nobits(&self) -> bool {
        u32_at(&self.header, 4) == 8
    }
}

#[derive(Clone, Debug)]
pub struct Elf {
    pub ehdr: [u8; 64],
    pub sections: Vec<Section>,
}

#[derive(Clone, Debug)]
pub struct Symbol {
    pub name: String,
    pub value: u64,
    pub size: u64,
    pub shndx: u16,
}

impl Elf {
    pub fn parse(b: &[u8]) -> Result<Elf> {
        if b.len() < 64 || &b[..4] != b"\x7fELF" || b[4] != 2 {
            return Err(bad("not an ELF64"));
        }
        let (shoff, shentsize, shnum, shstrndx) = (u64_at(b, 0x28) as usize, u16_at(b, 0x3a) as usize, u16_at(b, 0x3c) as usize, u16_at(b, 0x3e) as usize);
        if shentsize != 64 || shoff + shnum * 64 > b.len() {
            return Err(bad("section headers"));
        }
        let mut sections = Vec::with_capacity(shnum);
        for i in 0..shnum {
            let h: [u8; 64] = b[shoff + i * 64..shoff + i * 64 + 64].try_into().unwrap();
            let (off, size) = (u64_at(&h, 0x18) as usize, u64_at(&h, 0x20) as usize);
            let data = if u32_at(&h, 4) == 8 || i == 0 { Vec::new() } else { b.get(off..off + size).ok_or_else(|| bad("section bounds"))?.to_vec() };
            sections.push(Section { name: String::new(), header: h, data });
        }
        let strtab = sections.get(shstrndx).ok_or_else(|| bad("shstrndx"))?.data.clone();
        for s in &mut sections {
            let n = u32_at(&s.header, 0) as usize;
            let end = strtab[n..].iter().position(|&c| c == 0).map_or(strtab.len(), |e| n + e);
            s.name = String::from_utf8_lossy(&strtab[n..end]).into_owned();
        }
        Ok(Elf { ehdr: b[..64].try_into().unwrap(), sections })
    }

    pub fn section(&self, name: &str) -> Option<&Section> {
        self.sections.iter().find(|s| s.name == name)
    }

    pub fn section_mut(&mut self, name: &str) -> Option<&mut Section> {
        self.sections.iter_mut().find(|s| s.name == name)
    }

    pub fn symbols(&self) -> Vec<Symbol> {
        let Some(st) = self.section(".symtab") else { return Vec::new() };
        let link = u32_at(&st.header, 0x28) as usize;
        let strs = &self.sections[link].data;
        st.data
            .chunks_exact(24)
            .map(|e| {
                let n = u32_at(e, 0) as usize;
                let end = strs[n..].iter().position(|&c| c == 0).map_or(strs.len(), |x| n + x);
                Symbol { name: String::from_utf8_lossy(&strs[n..end]).into_owned(), value: u64_at(e, 8), size: u64_at(e, 16), shndx: u16_at(e, 6) }
            })
            .collect()
    }

    pub fn symbol(&self, name: &str) -> Option<Symbol> {
        self.symbols().into_iter().find(|s| s.name == name)
    }

    fn set_symbol(&mut self, name: &str, value: u64, size: u64) -> Result<()> {
        let link = u32_at(&self.section(".symtab").ok_or_else(|| bad("no .symtab"))?.header, 0x28) as usize;
        let strs = self.sections[link].data.clone();
        let st = self.section_mut(".symtab").unwrap();
        for e in st.data.chunks_exact_mut(24) {
            let n = u32_at(e, 0) as usize;
            let end = strs[n..].iter().position(|&c| c == 0).map_or(strs.len(), |x| n + x);
            if &strs[n..end] == name.as_bytes() {
                e[8..16].copy_from_slice(&value.to_le_bytes());
                e[16..24].copy_from_slice(&size.to_le_bytes());
                return Ok(());
            }
        }
        Err(bad(format!("no symbol {name}")))
    }

    /// A stage's code: from its symbol to the next symbol in `.text` (or the end of `.text`).
    pub fn code(&self, symbol: &str) -> Option<Vec<u8>> {
        let text = self.section(".text")?;
        let s = self.symbol(symbol)?;
        let start = s.value as usize;
        let size = if s.size > 0 { s.size as usize } else { text.data.len() - start };
        Some(text.data.get(start..start + size)?.to_vec())
    }

    /// Replaces `.text` by the given stage codes, each at its symbol, 256-byte aligned, padded with s_code_end.
    pub fn set_code(&mut self, codes: &[(&str, &[u8])]) -> Result<()> {
        let mut text = Vec::new();
        let mut placed = Vec::new();
        for (sym, code) in codes {
            if code.len() % 4 != 0 {
                return Err(bad(format!("{sym}: code length {} not dword-aligned", code.len())));
            }
            let at = text.len();
            text.extend_from_slice(code);
            placed.push((*sym, at as u64, code.len() as u64));
            while text.len() % 256 != 0 {
                text.extend_from_slice(&CODE_END);
            }
        }
        for _ in 0..64 {
            text.extend_from_slice(&CODE_END);
        }
        for (sym, at, len) in placed {
            self.set_symbol(sym, at, len)?;
        }
        self.section_mut(".text").ok_or_else(|| bad("no .text"))?.data = text;
        Ok(())
    }

    /// The PAL metadata (msgpack in the AMDGPU note).
    /// Puts `code` behind all other code and has `symbol` name it: whatever else lies there stays where it is.
    pub fn add_code(&mut self, symbol: &str, code: &[u8]) -> Result<()> {
        let text = &mut self.section_mut(".text").ok_or_else(|| bad("no .text"))?.data;
        while !text.len().is_multiple_of(256) {
            text.extend_from_slice(&CODE_END);
        }
        let at = text.len() as u64;
        text.extend_from_slice(code);
        for _ in 0..64 {
            text.extend_from_slice(&CODE_END);
        }
        self.set_symbol(symbol, at, code.len() as u64)
    }

    pub fn metadata(&self) -> Result<Value> {
        let note = self.section(".note").ok_or_else(|| bad("no .note"))?;
        let (at, len) = metadata_desc(&note.data).ok_or_else(|| bad("no AMDGPU metadata note"))?;
        let (v, used) = Value::decode(&note.data[at..at + len]).ok_or_else(|| bad("metadata msgpack"))?;
        if used > len {
            return Err(bad("metadata length"));
        }
        Ok(v)
    }

    pub fn set_metadata(&mut self, v: &Value) -> Result<()> {
        let note = self.section_mut(".note").ok_or_else(|| bad("no .note"))?;
        let mut out = Vec::new();
        let mut p = 0;
        let d = &note.data;
        while p + 12 <= d.len() {
            let (nsz, dsz, ty) = (u32_at(d, p) as usize, u32_at(d, p + 4) as usize, u32_at(d, p + 8));
            let name_end = p + 12 + nsz.next_multiple_of(4);
            let next = name_end + dsz.next_multiple_of(4);
            if ty == 32 && &d[p + 12..p + 12 + nsz.min(6)] == b"AMDGPU" {
                let mut desc = Vec::new();
                v.encode(&mut desc);
                out.extend_from_slice(&d[p..p + 4]);
                out.extend_from_slice(&(desc.len() as u32).to_le_bytes());
                out.extend_from_slice(&d[p + 8..name_end]);
                let n = desc.len();
                out.extend_from_slice(&desc);
                out.resize(out.len() + (n.next_multiple_of(4) - n), 0);
            } else {
                out.extend_from_slice(&d[p..next.min(d.len())]);
            }
            p = next;
        }
        note.data = out;
        Ok(())
    }

    /// Writes the ELF back: sections in their original order, offsets recomputed, headers at the end.
    pub fn write(&self) -> Vec<u8> {
        let mut out = self.ehdr.to_vec();
        let mut headers = Vec::with_capacity(self.sections.len());
        for (i, s) in self.sections.iter().enumerate() {
            let mut h = s.header;
            if i > 0 {
                let align = s.align().min(16) as usize;
                if !s.is_nobits() {
                    while !out.len().is_multiple_of(align) {
                        out.push(0);
                    }
                }
                h[0x18..0x20].copy_from_slice(&(out.len() as u64).to_le_bytes());
                if !s.is_nobits() {
                    h[0x20..0x28].copy_from_slice(&(s.data.len() as u64).to_le_bytes());
                    out.extend_from_slice(&s.data);
                }
            }
            headers.push(h);
        }
        while !out.len().is_multiple_of(8) {
            out.push(0);
        }
        let shoff = out.len() as u64;
        for h in headers {
            out.extend_from_slice(&h);
        }
        out[0x28..0x30].copy_from_slice(&shoff.to_le_bytes());
        out
    }
}

/// (offset, length) of the AMDGPU metadata note's descriptor inside a `.note` section.
fn metadata_desc(d: &[u8]) -> Option<(usize, usize)> {
    let mut p = 0;
    while p + 12 <= d.len() {
        let (nsz, dsz, ty) = (u32_at(d, p) as usize, u32_at(d, p + 4) as usize, u32_at(d, p + 8));
        let desc = p + 12 + nsz.next_multiple_of(4);
        if ty == 32 && d.get(p + 12..p + 18) == Some(b"AMDGPU") {
            return Some((desc, dsz));
        }
        p = desc + dsz.next_multiple_of(4);
    }
    None
}

/// A msgpack value, enough for PAL metadata. Maps keep their order.
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Nil,
    Bool(bool),
    Uint(u64),
    Int(i64),
    F32(f32),
    F64(f64),
    Str(String),
    Bin(Vec<u8>),
    Array(Vec<Value>),
    Map(Vec<(Value, Value)>),
}

impl Value {
    pub fn get(&self, key: &str) -> Option<&Value> {
        match self {
            Value::Map(m) => m.iter().find(|(k, _)| matches!(k, Value::Str(s) if s == key)).map(|(_, v)| v),
            _ => None,
        }
    }

    pub fn get_mut(&mut self, key: &str) -> Option<&mut Value> {
        match self {
            Value::Map(m) => m.iter_mut().find(|(k, _)| matches!(k, Value::Str(s) if s == key)).map(|(_, v)| v),
            _ => None,
        }
    }

    /// Follows a path of map keys and array indices ("amdpal.pipelines", "0", ".hardware_stages").
    pub fn at(&self, path: &[&str]) -> Option<&Value> {
        path.iter().try_fold(self, |v, k| match v {
            Value::Array(a) => a.get(k.parse::<usize>().ok()?),
            _ => v.get(k),
        })
    }

    pub fn at_mut(&mut self, path: &[&str]) -> Option<&mut Value> {
        let mut v = self;
        for k in path {
            v = match v {
                Value::Array(a) => a.get_mut(k.parse::<usize>().ok()?)?,
                _ => v.get_mut(k)?,
            };
        }
        Some(v)
    }

    pub fn as_u64(&self) -> Option<u64> {
        match *self {
            Value::Uint(u) => Some(u),
            Value::Int(i) if i >= 0 => Some(i as u64),
            Value::Bool(b) => Some(b as u64),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::Str(s) => Some(s),
            _ => None,
        }
    }

    pub fn entries(&self) -> &[(Value, Value)] {
        match self {
            Value::Map(m) => m,
            _ => &[],
        }
    }

    pub fn items(&self) -> &[Value] {
        match self {
            Value::Array(a) => a,
            _ => &[],
        }
    }

    pub fn decode(b: &[u8]) -> Option<(Value, usize)> {
        let t = *b.first()?;
        let be = |n: usize| -> Option<u64> { Some(b.get(1..1 + n)?.iter().fold(0u64, |a, &x| a << 8 | x as u64)) };
        let s = |off: usize, n: usize| -> Option<(Value, usize)> { Some((Value::Str(String::from_utf8_lossy(b.get(off..off + n)?).into_owned()), off + n)) };
        let arr = |off: usize, n: usize| -> Option<(Value, usize)> {
            let mut p = off;
            let mut v = Vec::with_capacity(n);
            for _ in 0..n {
                let (x, u) = Value::decode(b.get(p..)?)?;
                v.push(x);
                p += u;
            }
            Some((Value::Array(v), p))
        };
        let map = |off: usize, n: usize| -> Option<(Value, usize)> {
            let mut p = off;
            let mut v = Vec::with_capacity(n);
            for _ in 0..n {
                let (k, u) = Value::decode(b.get(p..)?)?;
                p += u;
                let (x, u) = Value::decode(b.get(p..)?)?;
                p += u;
                v.push((k, x));
            }
            Some((Value::Map(v), p))
        };
        Some(match t {
            0x00..=0x7f => (Value::Uint(t as u64), 1),
            0x80..=0x8f => map(1, (t & 15) as usize)?,
            0x90..=0x9f => arr(1, (t & 15) as usize)?,
            0xa0..=0xbf => s(1, (t & 31) as usize)?,
            0xc0 => (Value::Nil, 1),
            0xc2 => (Value::Bool(false), 1),
            0xc3 => (Value::Bool(true), 1),
            0xc4 => {
                let n = be(1)? as usize;
                (Value::Bin(b.get(2..2 + n)?.to_vec()), 2 + n)
            }
            0xc5 => {
                let n = be(2)? as usize;
                (Value::Bin(b.get(3..3 + n)?.to_vec()), 3 + n)
            }
            0xca => (Value::F32(f32::from_bits(be(4)? as u32)), 5),
            0xcb => (Value::F64(f64::from_bits(be(8)?)), 9),
            0xcc => (Value::Uint(be(1)?), 2),
            0xcd => (Value::Uint(be(2)?), 3),
            0xce => (Value::Uint(be(4)?), 5),
            0xcf => (Value::Uint(be(8)?), 9),
            0xd0 => (Value::Int(be(1)? as u8 as i8 as i64), 2),
            0xd1 => (Value::Int(be(2)? as u16 as i16 as i64), 3),
            0xd2 => (Value::Int(be(4)? as u32 as i32 as i64), 5),
            0xd3 => (Value::Int(be(8)? as i64), 9),
            0xd9 => s(2, be(1)? as usize)?,
            0xda => s(3, be(2)? as usize)?,
            0xdb => s(5, be(4)? as usize)?,
            0xdc => arr(3, be(2)? as usize)?,
            0xdd => arr(5, be(4)? as usize)?,
            0xde => map(3, be(2)? as usize)?,
            0xdf => map(5, be(4)? as usize)?,
            0xe0..=0xff => (Value::Int(t as i8 as i64), 1),
            _ => return None,
        })
    }

    /// Canonical (smallest) encoding.
    pub fn encode(&self, out: &mut Vec<u8>) {
        fn len(out: &mut Vec<u8>, n: usize, fix: u8, fix_max: usize, c8: Option<u8>, c16: u8, c32: u8) {
            if n <= fix_max {
                out.push(fix | n as u8);
            } else if let Some(c) = c8.filter(|_| n < 256) {
                out.extend_from_slice(&[c, n as u8]);
            } else if n < 65536 {
                out.push(c16);
                out.extend_from_slice(&(n as u16).to_be_bytes());
            } else {
                out.push(c32);
                out.extend_from_slice(&(n as u32).to_be_bytes());
            }
        }
        match self {
            Value::Nil => out.push(0xc0),
            Value::Bool(b) => out.push(if *b { 0xc3 } else { 0xc2 }),
            Value::Uint(u) => match *u {
                0..=0x7f => out.push(*u as u8),
                0x80..=0xff => out.extend_from_slice(&[0xcc, *u as u8]),
                0x100..=0xffff => {
                    out.push(0xcd);
                    out.extend_from_slice(&(*u as u16).to_be_bytes());
                }
                0x1_0000..=0xffff_ffff => {
                    out.push(0xce);
                    out.extend_from_slice(&(*u as u32).to_be_bytes());
                }
                _ => {
                    out.push(0xcf);
                    out.extend_from_slice(&u.to_be_bytes());
                }
            },
            Value::Int(i) => match *i {
                0.. => Value::Uint(*i as u64).encode(out),
                -32..=-1 => out.push(*i as i8 as u8),
                -128..=-33 => out.extend_from_slice(&[0xd0, *i as i8 as u8]),
                -32768..=-129 => {
                    out.push(0xd1);
                    out.extend_from_slice(&(*i as i16).to_be_bytes());
                }
                -2147483648..=-32769 => {
                    out.push(0xd2);
                    out.extend_from_slice(&(*i as i32).to_be_bytes());
                }
                _ => {
                    out.push(0xd3);
                    out.extend_from_slice(&i.to_be_bytes());
                }
            },
            Value::F32(f) => {
                out.push(0xca);
                out.extend_from_slice(&f.to_bits().to_be_bytes());
            }
            Value::F64(f) => {
                out.push(0xcb);
                out.extend_from_slice(&f.to_bits().to_be_bytes());
            }
            Value::Str(s) => {
                len(out, s.len(), 0xa0, 31, Some(0xd9), 0xda, 0xdb);
                out.extend_from_slice(s.as_bytes());
            }
            Value::Bin(b) => {
                len(out, b.len(), 0, 0, Some(0xc4), 0xc5, 0xc6);
                if b.is_empty() {
                    // the fix form above wrote 0x00 for empty: rewrite as bin8 of length 0
                    out.pop();
                    out.extend_from_slice(&[0xc4, 0]);
                }
                out.extend_from_slice(b);
            }
            Value::Array(a) => {
                len(out, a.len(), 0x90, 15, None, 0xdc, 0xdd);
                for v in a {
                    v.encode(out);
                }
            }
            Value::Map(m) => {
                len(out, m.len(), 0x80, 15, None, 0xde, 0xdf);
                for (k, v) in m {
                    k.encode(out);
                    v.encode(out);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Value;

    #[test]
    fn msgpack_round_trips() {
        let v = Value::Map(vec![
            (Value::Str(".sgpr_count".into()), Value::Uint(33)),
            (Value::Str("big".into()), Value::Uint(0xffff_ffff)),
            (Value::Str("neg".into()), Value::Int(-40)),
            (Value::Str("arr".into()), Value::Array((0..20).map(Value::Uint).collect())),
            (Value::Str("s".into()), Value::Str("x".repeat(40))),
            (Value::Str("b".into()), Value::Bool(true)),
        ]);
        let mut e = Vec::new();
        v.encode(&mut e);
        let (d, n) = Value::decode(&e).unwrap();
        assert_eq!((d, n), (v, e.len()));
    }
}
