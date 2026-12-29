//! What our own programs may touch behind their root views, held against what is bound (tests, and a diagnostics build with
//! `LARP_ROOT_CHECK=1`; nothing of it is in a player's build).
//!
//! A root view is an address alone: the card reads and writes past the end of the buffer behind it, into another buffer's bytes or
//! into nobody's, which costs the card. So every root buffer of ours says in the shader's source how far a program may go in it:
//!
//! - at its own line, for the programs of the same file: `RWByteAddressBuffer flags : register(u5); // reach: probes * 2`
//! - the same as `reach for all: ...`, where no program ever binds anything else there
//! - for programs of another file that write there, and for all that go elsewhere in it: `// reach means in title_walk, title_take: TITLE_END`
//!
//! The words of it are those of the shader: its constant buffers' fields, its `static const`s and `#define`s, `min`, `max`, `? :` and
//! `defined(NAME)`; and `group_x`, `group_y`, the groups of the dispatch. `by its view` says that the buffer is bound in a table, by a
//! view with an end; `by its records` that words on the card say how far it goes, which nobody can hold against anything here: what
//! fills them answers for it. A program that uses a root buffer without such a line is a fault itself.
//!
//! A program is known here by its code: what `crate::ours` compiles and the build's own are, and a place with a compiler call of its own
//! says so ([`compiled`]). One of ours that nobody told of is a fault at its first dispatch.
//!
//! At every dispatch of a program of ours the reach is worked out from the root constants set at that moment and held against the
//! buffer that is bound at that moment. Nobody has to call anything for it: the calls are seen in the interfaces' own tables, so no
//! place that binds, no pass and no later one is left out. How long the buffer behind an address is comes from the resource that gave
//! the address, or, for a part of the title's memory, from [`told`].
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, RwLock};

use windows::Win32::Graphics::Direct3D12::*;
use windows::core::{GUID, HRESULT, Interface};

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

// ---- The words of a declaration ----

/// The constants set at a dispatch: by register and space of the constant buffer, then by dword; None where never set.
type Constants<'a> = &'a dyn Fn(u32, u32, u32) -> Option<u32>;

/// The reach of a buffer that a table binds: its view has an end, which the card keeps.
const BY_VIEW: &str = "by its view";
/// The reach of one that goes where words on the card say: only that something is bound can be looked at.
const BY_RECORDS: &str = "by its records";

/// A source's names: its constants as written, the fields of its constant buffers, and its root buffers with their reaches.
#[derive(Default)]
struct Source {
    values: HashMap<String, Vec<String>>,
    /// By name: register, space, dword.
    fields: HashMap<String, (u32, u32, u32)>,
    buffers: Vec<Buffer>,
    /// `reach <buffer> in <programs>`.
    reaches: Vec<(String, Vec<String>, String)>,
}
struct Buffer {
    name: String,
    written: bool,
    register: u32,
    space: u32,
    reach: Option<String>,
    /// Whether that is so for the programs of every file.
    for_all: bool,
}

fn is_name(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}
/// `register(t3, space1)`: the letter, the number and the space.
fn register(text: &str) -> Option<(char, u32, u32)> {
    let inner = text.split_once("register(")?.1.split_once(')')?.0;
    let mut parts = inner.split(',').map(str::trim);
    let first = parts.next()?;
    let space = parts.next().and_then(|s| s.strip_prefix("space")).map_or(Some(0), |s| s.parse().ok())?;
    Some((first.chars().next()?, first[1..].parse().ok()?, space))
}

impl Source {
    fn of(text: &str) -> Source {
        let mut s = Source::default();
        let mut block: Option<(u32, u32, u32)> = None;
        for line in text.lines() {
            let (code, said) = line.split_once("//").map_or((line, ""), |(a, b)| (a, b));
            if let Some(rest) = said.trim_start().strip_prefix("reach ")
                && let Some((who, reach)) = rest.split_once(':')
                && let Some((buffer, programs)) = who.split_once(" in ")
            {
                s.reaches.push((buffer.trim().into(), programs.split(',').map(|p| p.trim().to_owned()).collect(), reach.trim().into()));
            }
            let code = code.trim();
            if let Some(rest) = code.strip_prefix("#define ") {
                if let Some((name, value)) = rest.split_once(' ')
                    && name.chars().all(is_name)
                {
                    s.values.entry(name.into()).or_default().push(value.trim().into());
                }
                continue;
            }
            let mut code = code;
            if let Some(rest) = code.strip_prefix("cbuffer ")
                && let Some(('b', register, space)) = register(rest)
            {
                block = Some((register, space, 0));
                code = rest.split_once('{').map_or("", |r| r.1);
            }
            if let Some((register, space, at)) = &mut block {
                for field in code.split(';') {
                    let mut words = field.trim_start_matches(['{', '}', ' ']).split_whitespace();
                    let (Some(kind), Some(name)) = (words.next(), words.next()) else { continue };
                    let wide = kind.strip_prefix("uint").or(kind.strip_prefix("float")).or(kind.strip_prefix("int")).and_then(|n| if n.is_empty() { Some(1) } else { n.parse::<u32>().ok() });
                    let Some(wide) = wide else { continue };
                    // (A field does not lie across two rows of four.)
                    if *at % 4 + wide > 4 {
                        *at = at.next_multiple_of(4);
                    }
                    s.fields.insert(name.into(), (*register, *space, *at));
                    *at += wide;
                }
                if code.contains("};") {
                    block = None;
                }
                continue;
            }
            if let Some(rest) = code.strip_prefix("static const uint ").or_else(|| code.strip_prefix("static const int ")) {
                for one in split_commas(rest.trim_end_matches(';')) {
                    if let Some((name, value)) = one.split_once('=') {
                        s.values.entry(name.trim().into()).or_default().push(value.trim().into());
                    }
                }
            }
            let (written, rest) = match code.strip_prefix("RW") {
                Some(rest) => (true, rest),
                None => (false, code),
            };
            let named = rest.strip_prefix("ByteAddressBuffer ").or_else(|| rest.strip_prefix("StructuredBuffer<")?.split_once('>').map(|r| r.1));
            if let Some(named) = named
                && let Some((name, _)) = named.split_once(':')
                && let Some((_, register, space)) = register(named)
            {
                let reach = said.split_once("reach: ").or_else(|| said.split_once("reach for all: ")).map(|r| r.1.trim().to_owned());
                let for_all = said.contains("reach for all: ") || reach.as_deref() == Some(BY_VIEW);
                s.buffers.push(Buffer { name: name.trim().into(), written, register, space, reach, for_all });
            }
        }
        s
    }

    fn buffer(&self, written: bool, register: u32, space: u32) -> Option<&Buffer> {
        self.buffers.iter().find(|b| (b.written, b.register, b.space) == (written, register, space))
    }

    /// How far a program may go in `buffer`, as written, and whether that is said for this very program: by its whole `name`
    /// (`swrt_room_pictures`), or by its entry's, which is that of all its kinds.
    fn reach<'a>(&'a self, (name, entry): (&str, &str), buffer: &'a Buffer) -> Option<(&'a str, bool)> {
        let of = |program: &str| self.reaches.iter().find(|r| r.0 == buffer.name && r.1.iter().any(|p| p == program));
        of(name).or_else(|| of(entry)).map(|r| (r.2.as_str(), true)).or(buffer.reach.as_deref().map(|r| (r, false)))
    }

    /// `text` worked out. A name with more than one value (one an `#ifdef`) counts as the largest.
    fn value(&self, text: &str, constants: Constants, groups: Option<[u32; 2]>, deep: u32) -> Result<i128, String> {
        if deep > 24 {
            return Err(format!("`{text}` goes in circles"));
        }
        let of = |name: &str| -> Result<i128, String> {
            if let Some(k) = ["group_x", "group_y"].iter().position(|g| *g == name) {
                return groups.map(|g| i128::from(g[k])).ok_or_else(|| "the groups of an indirect dispatch are not known here".into());
            }
            if let Some(&(register, space, dword)) = self.fields.get(name) {
                return constants(register, space, dword).map(i128::from).ok_or_else(|| format!("`{name}` was never set"));
            }
            let written = self.values.get(name).ok_or_else(|| format!("`{name}` is no name of the shader"))?;
            written.iter().map(|v| self.value(v, constants, groups, deep + 1)).try_fold(i128::MIN, |most, v| v.map(|v| most.max(v)))
        };
        let mut sum = Sum { text: text.as_bytes(), at: 0, idle: false, of: &of };
        let v = sum.choice()?;
        sum.space();
        if sum.at < text.len() { Err(format!("`{text}` is not understood from `{}` on", &text[sum.at..])) } else { Ok(v) }
    }
}
fn split_commas(text: &str) -> Vec<&str> {
    let (mut depth, mut from, mut all) = (0, 0, Vec::new());
    for (i, c) in text.char_indices() {
        match c {
            '(' | '{' | '[' => depth += 1,
            ')' | '}' | ']' => depth -= 1,
            ',' if depth == 0 => {
                all.push(&text[from..i]);
                from = i + 1;
            }
            _ => {}
        }
    }
    all.push(&text[from..]);
    all
}

struct Sum<'a> {
    text: &'a [u8],
    at: usize,
    /// Whether this part decides nothing (the side not chosen): it is read, and its names are not asked for.
    idle: bool,
    of: &'a dyn Fn(&str) -> Result<i128, String>,
}
impl Sum<'_> {
    const SIGNS: [&'static [&'static str]; 9] = [&["||"], &["&&"], &["|"], &["^"], &["&"], &["==", "!="], &["<=", ">=", "<", ">"], &["<<", ">>"], &["+", "-"]];
    fn space(&mut self) {
        while self.text.get(self.at).is_some_and(u8::is_ascii_whitespace) {
            self.at += 1;
        }
    }
    fn takes(&mut self, sign: &str) -> bool {
        self.space();
        let rest = &self.text[self.at..];
        let is = rest.starts_with(sign.as_bytes())
            // (Not the first half of a longer one.)
            && !matches!((sign, rest.get(1)), ("|", Some(b'|')) | ("&", Some(b'&')) | ("<", Some(b'<')) | (">", Some(b'>')));
        self.at += if is { sign.len() } else { 0 };
        is
    }
    fn choice(&mut self) -> Result<i128, String> {
        let on = self.level(0)?;
        if !self.takes("?") {
            return Ok(on);
        }
        let yes = self.unless(on == 0, Self::choice)?;
        if !self.takes(":") {
            return Err("a `?` without its `:`".into());
        }
        let no = self.unless(on != 0, Self::choice)?;
        Ok(if on != 0 { yes } else { no })
    }
    fn unless(&mut self, idle: bool, part: impl FnOnce(&mut Self) -> Result<i128, String>) -> Result<i128, String> {
        let before = self.idle;
        self.idle |= idle;
        let v = part(self);
        self.idle = before;
        v
    }
    fn level(&mut self, k: usize) -> Result<i128, String> {
        let Some(signs) = Self::SIGNS.get(k) else { return self.product() };
        let mut a = self.level(k + 1)?;
        'more: loop {
            for sign in *signs {
                if self.takes(sign) {
                    let decided = (*sign == "||" && a != 0) || (*sign == "&&" && a == 0);
                    let b = self.unless(decided, |s| s.level(k + 1))?;
                    a = match *sign {
                        "||" => i128::from(a != 0 || b != 0),
                        "&&" => i128::from(a != 0 && b != 0),
                        "|" => a | b,
                        "^" => a ^ b,
                        "&" => a & b,
                        "==" => i128::from(a == b),
                        "!=" => i128::from(a != b),
                        "<=" => i128::from(a <= b),
                        ">=" => i128::from(a >= b),
                        "<" => i128::from(a < b),
                        ">" => i128::from(a > b),
                        "<<" => a << b.clamp(0, 63),
                        ">>" => a >> b.clamp(0, 63),
                        "+" => a + b,
                        _ => a - b,
                    };
                    continue 'more;
                }
            }
            return Ok(a);
        }
    }
    fn product(&mut self) -> Result<i128, String> {
        let mut a = self.one()?;
        loop {
            if self.takes("*") {
                a *= self.one()?;
            } else if self.takes("/") {
                let by = self.one()?;
                a = if self.idle { 0 } else { a.checked_div(by).ok_or("a division by nothing")? };
            } else if self.takes("%") {
                let by = self.one()?;
                a = if self.idle { 0 } else { a.checked_rem(by).ok_or("a division by nothing")? };
            } else {
                return Ok(a);
            }
        }
    }
    fn one(&mut self) -> Result<i128, String> {
        if self.takes("~") {
            return Ok(!self.one()? & 0xffff_ffff);
        }
        if self.takes("(") {
            let v = self.choice()?;
            return if self.takes(")") { Ok(v) } else { Err("a bracket is open".into()) };
        }
        self.space();
        let from = self.at;
        while self.text.get(self.at).is_some_and(|c| is_name(char::from(*c))) {
            self.at += 1;
        }
        let word = std::str::from_utf8(&self.text[from..self.at]).unwrap_or_default();
        if word.starts_with(|c: char| c.is_ascii_digit()) {
            let digits = word.trim_end_matches(['u', 'U']);
            let v = digits.strip_prefix("0x").map_or_else(|| digits.parse(), |h| i128::from_str_radix(h, 16));
            return v.map_err(|_| format!("`{word}` is no number"));
        }
        if matches!(word, "min" | "max") && self.takes("(") {
            let a = self.choice()?;
            if !self.takes(",") {
                return Err(format!("`{word}` of one"));
            }
            let b = self.choice()?;
            return if self.takes(")") { Ok(if word == "min" { a.min(b) } else { a.max(b) }) } else { Err("a bracket is open".into()) };
        }
        // (Whether the source says so itself: a kind the compiler is told of from outside has a name of its own.)
        if word == "defined" && self.takes("(") {
            self.space();
            let from = self.at;
            while self.text.get(self.at).is_some_and(|c| is_name(char::from(*c))) {
                self.at += 1;
            }
            let said = (self.of)(std::str::from_utf8(&self.text[from..self.at]).unwrap_or_default()).is_ok();
            return if self.takes(")") { Ok(i128::from(said)) } else { Err("a bracket is open".into()) };
        }
        if word.is_empty() { Err("nothing where a value should be".into()) } else if self.idle { Ok(0) } else { (self.of)(word) }
    }
}

// ---- Our programs ----

/// The files our shaders are made of, by which a program's own file is known.
const FILES: [(&str, &str); 28] = {
    macro_rules! files {
        ($($name:literal),*) => { [$(($name, include_str!($name))),*] };
    }
    files!(
        "screenprobes.hlsl", "screenprobes_cache.hlsli", "screenprobes_cache_trace.hlsli", "screenprobes_kept.hlsli", "screenprobes_lamppics.hlsl",
        "screenprobes_lamps.hlsli", "screenprobes_lean.hlsli", "screenprobes_means.hlsl", "screenprobes_simple.hlsl", "screenprobes_sky.hlsli",
        "screenprobes_steady.hlsli", "screenprobes_street.hlsli", "screenprobes_terms.hlsli", "swrt.hlsl", "swrt_cache.hlsli", "swrt_catch.hlsli",
        "swrt_cloth.hlsli", "swrt_every.hlsli", "swrt_figure.hlsli", "swrt_fill.hlsli", "swrt_sun.hlsli", "swrt_title.hlsli", "swrt_world.hlsli", "mirrorlight.hlsl",
        "bounds.hlsl", "nulltiles.hlsl", "screenprobes_bodies.hlsl", "screenprobes_inject.hlsl"
    )
};
/// What `swrt.hlsl` is built of.
fn swrt() -> String {
    let own = |f: &&(&str, &str)| f.0.starts_with("swrt") || matches!(f.0, "screenprobes.hlsl" | "screenprobes_sky.hlsli" | "screenprobes_lamps.hlsli" | "screenprobes_kept.hlsli");
    FILES.iter().filter(own).map(|f| f.1).collect::<Vec<_>>().join("\n")
}
include!(concat!(env!("OUT_DIR"), "/programs.rs"));

/// A root buffer a program uses: whether it is one to write (`u`), its register and space.
type Used = (bool, u32, u32);
pub(crate) struct Program {
    pub(crate) name: String,
    entry: String,
    source: Arc<Source>,
    text: Arc<str>,
    pub(crate) uses: Vec<Used>,
}
static PROGRAMS: Mutex<Option<HashMap<[u8; 32], Arc<Program>>>> = Mutex::new(None);

fn key(code: &[u8]) -> [u8; 32] {
    *blake3::hash(code).as_bytes()
}
/// Our programs by their code; those the build made are there from the start.
fn programs<T>(f: impl FnOnce(&mut HashMap<[u8; 32], Arc<Program>>) -> T) -> T {
    let mut all = lock(&PROGRAMS);
    f(all.get_or_insert_with(|| {
        let text: Arc<str> = swrt().into();
        let source = Arc::new(Source::of(&text));
        let made = |(entry, kind, code): &(&str, &str, &[u8])| {
            (key(code), Arc::new(Program { name: format!("{entry}{kind}"), entry: (*entry).into(), source: source.clone(), text: text.clone(), uses: dxil_uses(code) }))
        };
        BUILT.iter().filter(|b| !b.2.is_empty()).map(made).collect()
    }))
}
/// `source`'s `entry` was compiled for `target` to `code` (`crate::ours`). (Programs that draw are not looked at.)
pub(crate) fn compiled(source: &str, entry: &str, target: &str, code: &[u8]) {
    if !on() || !target.starts_with("cs") {
        return;
    }
    let key = key(code);
    if programs(|p| p.contains_key(&key)) {
        return;
    }
    static SOURCES: Mutex<Vec<(Arc<str>, Arc<Source>)>> = Mutex::new(Vec::new());
    let (text, read) = {
        let mut all = lock(&SOURCES);
        let had = all.iter().find(|s| &*s.0 == source).cloned();
        had.unwrap_or_else(|| {
            let one = (Arc::<str>::from(source), Arc::new(Source::of(source)));
            all.push(one.clone());
            one
        })
    };
    let program = Program { name: entry.into(), entry: entry.into(), source: read, text, uses: dxbc_uses(code) };
    programs(|p| p.insert(key, Arc::new(program)));
}
thread_local! {
    static OURS: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}
/// While it lives, what this thread makes is ours, whatever form its code has.
pub(crate) struct Ours(());
pub(crate) fn ours() -> Ours {
    OURS.set(OURS.get() + 1);
    Ours(())
}
impl Drop for Ours {
    fn drop(&mut self) {
        OURS.set(OURS.get() - 1);
    }
}
static TITLES: Mutex<Vec<[u8; 32]>> = Mutex::new(Vec::new());
/// `code` is a program of the title's, which our own passes run.
pub(crate) fn titles(code: &[u8]) {
    lock(&TITLES).push(key(code));
}
/// What stands for a program of ours that nobody told of: made as ours are, or in the old form, which none of the title's has.
fn untold(code: &[u8]) -> Option<Arc<Program>> {
    let mut uses = dxbc_uses(code);
    let old = !uses.is_empty();
    if OURS.get() != 0 && !old && !lock(&TITLES).contains(&key(code)) {
        uses = dxil_uses(code);
    }
    (!uses.is_empty()).then(|| Arc::new(Program { name: format!("a program of {} bytes", code.len()), entry: String::new(), source: Arc::default(), text: "".into(), uses }))
}
#[cfg(test)]
pub(crate) fn all() -> Vec<Arc<Program>> {
    programs(|p| p.values().cloned().collect())
}

/// The raw and structured buffers of an old-form program.
fn dxbc_uses(code: &[u8]) -> Vec<Used> {
    use windows::Win32::Graphics::Direct3D::*;
    let mut found = Vec::new();
    // SAFETY: a compiled program and descriptions of what is in it.
    unsafe {
        let mut raw = std::ptr::null_mut();
        if Fxc::D3DReflect(code.as_ptr().cast(), code.len(), &ID3D12ShaderReflection::IID, &mut raw).is_err() {
            return found;
        }
        let r = ID3D12ShaderReflection::from_raw(raw);
        for k in 0.. {
            let mut d = D3D12_SHADER_INPUT_BIND_DESC::default();
            if r.GetResourceBindingDesc(k, &mut d).is_err() {
                break;
            }
            let written = match d.Type {
                D3D_SIT_BYTEADDRESS | D3D_SIT_STRUCTURED => false,
                D3D_SIT_UAV_RWBYTEADDRESS | D3D_SIT_UAV_RWSTRUCTURED => true,
                _ => continue,
            };
            found.push((written, d.BindPoint, d.Space));
        }
    }
    found
}
/// The same of a new-form one, from the part that says what it binds (`PSV0`).
fn dxil_uses(code: &[u8]) -> Vec<Used> {
    let word = |at: usize| code.get(at..at + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
    let read = || -> Option<Vec<Used>> {
        let mut found = Vec::new();
        for k in 0..word(28)? as usize {
            let at = word(32 + k * 4)? as usize;
            if code.get(at..at + 4)? != b"PSV0" {
                continue;
            }
            let info = word(at + 8)? as usize;
            let from = at + 12 + info;
            let n = word(from)? as usize;
            let step = if n > 0 { word(from + 4)? as usize } else { 0 };
            for i in 0..n {
                let r = from + 8 + i * step;
                let written = match word(r)? {
                    4 | 5 => false,
                    7..=9 => true,
                    _ => continue,
                };
                found.push((written, word(r + 8)?, word(r + 4)?));
            }
        }
        Some(found)
    };
    read().unwrap_or_default()
}

/// The texts that have entries of the same names as the probes' own, each by an entry that is its alone.
const APART: [(&str, &str); 6] = [
    ("mirror room", "void number("), ("history fill", "void fill_listed("), ("score", "void texel("), ("light around", "#define CELLS_WIDE 64"), ("light around", "float most_times;"),
    ("light around", "bool water_outdoors("),
];

impl Program {
    /// Its name among all programs: with its text's where another has an entry so called.
    pub(crate) fn whole_name(&self) -> String {
        APART.iter().find(|a| self.text.contains(a.1)).map_or_else(|| self.name.clone(), |a| format!("{}/{}", a.0, self.name).replace(' ', "_"))
    }
    /// The file a function or a buffer of it stands in, where that is one of [`FILES`].
    fn file(&self, what: &str) -> Option<&'static str> {
        FILES.iter().find_map(|(name, text)| {
            let at = text.find(what)?;
            let line = text[at..].lines().take(3).collect::<Vec<_>>();
            line.iter().all(|l| self.text.contains(l.trim_end())).then_some(*name)
        })
    }
    /// What is wrong with what it says of `used`, whatever is bound: None where it is said well.
    pub(crate) fn unsaid(&self, used: Used) -> Option<String> {
        if self.text.is_empty() {
            return Some(format!("{}: nobody said what it is made of (`crate::rootbounds::compiled`)", self.name));
        }
        let (written, register, space) = used;
        let Some(b) = self.source.buffer(written, register, space) else { return Some(format!("{}: no root buffer at {}{register}, space {space}, in its source", self.name, if written { 'u' } else { 't' })) };
        let Some((_, own)) = self.source.reach((&self.name, &self.entry), b) else { return Some(format!("{}: `{}` has no reach", self.name, b.name)) };
        let (mine, its) = (self.file(&format!("void {}(", self.entry)), self.file(&format!("{} : register(", b.name)));
        // (What is only read goes past an end by a wrong number alone, and that the line at the buffer says for all.)
        (written && !own && !b.for_all && mine != its).then(|| format!("{}: `{}` is of another file: its reach has to be said for this program (`// reach {} in {}: ...`)", self.name, b.name, b.name, self.entry))
    }
}

// ---- What a list has bound ----

#[derive(Debug, PartialEq)]
struct Root {
    /// By parameter: a view's kind (`t`: false, `u`: true), register and space; or constants' register, space and dwords.
    views: HashMap<Used, u32>,
    constants: HashMap<(u32, u32), (u32, u32)>,
}
#[derive(Default)]
struct List {
    /// Whose it is: each device has addresses of its own.
    device: usize,
    root: usize,
    pipe: usize,
    views: HashMap<u32, u64>,
    constants: HashMap<(u32, u32), u32>,
}
#[derive(Default)]
struct Seen {
    /// None: it could not be read.
    roots: HashMap<usize, Option<Arc<Root>>>,
    pipes: HashMap<usize, Option<Arc<Program>>>,
    lists: HashMap<usize, List>,
    /// By device and first address: the resource, its bytes.
    buffers: std::collections::BTreeMap<(usize, u64), (usize, u64)>,
    /// Parts of the title's memory, the same way: bytes.
    parts: std::collections::BTreeMap<(usize, u64), u64>,
    faults: Vec<Fault>,
    checks: HashMap<String, u64>,
}
static SEEN: Mutex<Option<Seen>> = Mutex::new(None);
fn seen<T>(f: impl FnOnce(&mut Seen) -> T) -> T {
    f(lock(&SEEN).get_or_insert_default())
}

/// A dispatch that may go past what is bound, or that nobody can say it of.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Fault {
    list: usize,
    pub(crate) program: String,
    pub(crate) buffer: String,
    pub(crate) why: String,
}

/// `len` bytes from `gpu` on are what a view of the title's names: all that a root view of it may be used for.
pub(crate) fn told(gpu: u64, len: u64) -> u64 {
    if on() && gpu != 0 {
        seen(|s| {
            // (Of the device that has a buffer there; of each, where more than one do.)
            let has: std::collections::BTreeSet<usize> = s.buffers.iter().filter(|(k, b)| k.1 <= gpu && gpu < k.1 + b.1).map(|(k, _)| k.0).collect();
            s.parts.extend(has.into_iter().map(|d| ((d, gpu), len)));
        });
    }
    gpu
}

impl Seen {
    /// The bytes behind `at` on `device`, as far as they are known to be one thing's.
    fn bytes(&self, device: usize, at: u64) -> Option<u64> {
        if let Some(len) = self.parts.get(&(device, at)) {
            return Some(*len);
        }
        let (all, left) = ((device, 0)..=(device, at), |from: u64, len: u64| (from + len).checked_sub(at).filter(|l| *l > 0));
        let whole = self.buffers.range(all.clone()).next_back().and_then(|(k, (_, len))| left(k.1, *len));
        self.parts.range(all).next_back().and_then(|(k, len)| left(k.1, *len)).or(whole)
    }
    fn gave(&mut self, device: usize, resource: usize, at: u64, len: u64) {
        if self.buffers.get(&(device, at)) == Some(&(resource, len)) {
            return;
        }
        // (Another resource where one was: what was known of its place is of before. Placed ones may lie over each other.)
        let old: Vec<_> = self.buffers.range((device, 0)..(device, at + len)).rev().take_while(|(k, (_, l))| k.1 + l > at).map(|(k, _)| *k).collect();
        for k in old {
            self.buffers.remove(&k);
        }
        let parts: Vec<_> = self.parts.range((device, at)..(device, at + len)).map(|(k, _)| *k).collect();
        for k in parts {
            self.parts.remove(&k);
        }
        self.buffers.insert((device, at), (resource, len));
    }
    fn dispatch(&mut self, at: usize, groups: Option<[u32; 2]>) {
        let Some(list) = self.lists.get(&at) else { return };
        let Some(Some(program)) = self.pipes.get(&list.pipe) else { return };
        *self.checks.entry(program.whole_name()).or_default() += 1;
        let Some(Some(root)) = self.roots.get(&list.root) else {
            let why = if self.roots.contains_key(&list.root) { "its root signature could not be read, or is of a version not known here" } else { "its root signature was made where nobody saw it" };
            let fault = Fault { list: at, program: program.whole_name(), buffer: "all".into(), why: why.into() };
            return self.tell(vec![fault]);
        };
        let constants = |register: u32, space: u32, dword: u32| {
            let (param, _) = root.constants.get(&(register, space)).filter(|c| dword < c.1)?;
            list.constants.get(&(*param, dword)).copied()
        };
        let mut faults = Vec::new();
        for &used in &program.uses {
            // (A buffer in a table has an end of its own.)
            let Some(param) = root.views.get(&used) else { continue };
            let name = program.source.buffer(used.0, used.1, used.2).map_or_else(|| format!("{}{}", if used.0 { 'u' } else { 't' }, used.1), |b| b.name.clone());
            let checked = || -> Result<(), String> {
                if let Some(why) = program.unsaid(used) {
                    return Err(why);
                }
                let reach = program.source.buffer(used.0, used.1, used.2).and_then(|b| program.source.reach((&program.name, &program.entry), b)).map_or("", |r| r.0);
                if reach == BY_VIEW {
                    return Err("said to have an end of its own, in a table, and bound as a root view".into());
                }
                let far = if reach == BY_RECORDS { 1 } else { program.source.value(reach, &constants, groups, 0).map_err(|e| format!("its reach `{reach}`: {e}"))? };
                if far <= 0 {
                    return Ok(());
                }
                let bound = *list.views.get(param).ok_or("nothing is bound")?;
                if bound == 0 {
                    return Err("bound to no address".into());
                }
                let len = self.bytes(list.device, bound).ok_or_else(|| format!("bound to {bound:#x}, which is no known buffer's"))?;
                // (A buffer of bytes may end within a word, and what is touched is words.)
                if far > i128::from(len.next_multiple_of(4)) { Err(format!("goes {far} bytes far (`{reach}`), and {len} are bound")) } else { Ok(()) }
            };
            if let Err(why) = checked() {
                faults.push(Fault { list: at, program: program.name.clone(), buffer: name, why });
            }
        }
        self.tell(faults);
    }
    fn tell(&mut self, faults: Vec<Fault>) {
        for f in faults {
            if !self.faults.contains(&f) {
                tracing::error!(program = f.program, buffer = f.buffer, why = f.why, "a pass of ours may go past what is bound (LARP_ROOT_CHECK)");
                eprintln!("root bounds: {} / {}: {}", f.program, f.buffer, f.why);
                self.faults.push(f);
            }
        }
    }
}

/// The faults since the last call: of `list`, or of all. (A diagnostics build has them in the log.)
#[cfg(test)]
pub(crate) fn faults(list: Option<&ID3D12GraphicsCommandList>) -> Vec<Fault> {
    let list = list.map(|l| l.as_raw() as usize);
    seen(|s| {
        let (its, others) = std::mem::take(&mut s.faults).into_iter().partition(|f| list.is_none_or(|l| l == f.list));
        s.faults = others;
        its
    })
}
/// How many dispatches of each program were looked at.
#[cfg(test)]
pub(crate) fn checks() -> std::collections::BTreeMap<String, u64> {
    seen(|s| s.checks.iter().map(|(k, v)| (k.clone(), *v)).collect())
}

/// Whether what is recorded to the open `list` is seen. (On a card it once was not, and every bench there said that all was well.)
#[cfg(test)]
pub(crate) fn sees(list: &ID3D12GraphicsCommandList) -> bool {
    // SAFETY: a live list. (Where the check is turned off nothing is to be seen.)
    !on() || unsafe { LISTS.sees(list.as_raw()) }
}

/// Whether anything is looked at: in tests unless `LARP_ROOT_CHECK=0` (for a test of times alone), in a diagnostics build with `LARP_ROOT_CHECK=1`.
pub(crate) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let asked = std::env::var("LARP_ROOT_CHECK").ok();
        if cfg!(test) { asked.is_none_or(|v| v.trim() != "0") } else { asked.is_some_and(|v| v.trim() == "1") }
    })
}

// ---- The calls, seen in the interfaces' tables ----

/// An interface's tables.
///
/// Most objects share one that lies in the system's own library: it is changed once, at its place, and stays known by it, whatever others
/// (`crate::smallmem`, `crate::passes`) put over ours since. But on a card an open list has a table of its own, a copy of the shared one
/// with some calls of the driver's, in memory that goes with it, and has the shared one again when it is closed. So a list's table is
/// looked at anew whenever the list is made or opened; one in such memory is known by what is in it, and is never read once its object
/// may be gone.
struct Tables<T: 'static> {
    /// By place: as it was.
    shared: RwLock<Vec<(usize, &'static T)>>,
    /// As it was, and as it is since.
    own: RwLock<Vec<(&'static T, &'static T)>>,
}
/// Whether `at` lies in a loaded library (which none of the system's is unloaded from).
fn in_a_library(at: *const c_void) -> bool {
    use windows_sys::Win32::System::LibraryLoader::{GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT, GetModuleHandleExW};
    let mut library = std::ptr::null_mut();
    // SAFETY: a plain query.
    unsafe { GetModuleHandleExW(GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT, at.cast(), &mut library) != 0 }
}
impl<T> Tables<T> {
    const fn new() -> Self {
        Tables { shared: RwLock::new(Vec::new()), own: RwLock::new(Vec::new()) }
    }
    fn words(table: &T) -> &[usize] {
        // SAFETY: a table is made of the addresses of its calls alone.
        unsafe { std::slice::from_raw_parts(std::ptr::from_ref(table).cast(), size_of::<T>() / size_of::<usize>()) }
    }
    fn alike(a: &T, b: &T) -> usize {
        Self::words(a).iter().zip(Self::words(b)).filter(|(a, b)| a == b).count()
    }
    /// The first calls of the object `this`.
    ///
    /// # Safety
    /// `this` is an object whose table was [`Tables::seen`].
    unsafe fn was(&self, this: *mut c_void) -> &'static T {
        // SAFETY: an object begins with its table's address.
        let table = unsafe { *this.cast::<*const T>() };
        let shared = self.shared.read().unwrap_or_else(|e| e.into_inner());
        if let Some(t) = shared.iter().find(|t| t.0 == table as usize) {
            return t.1;
        }
        // SAFETY: the live object's table.
        let now = unsafe { &*table };
        let own = self.own.read().unwrap_or_else(|e| e.into_inner());
        let one = own.iter().find(|t| Self::words(t.1) == Self::words(now)).or_else(|| own.iter().max_by_key(|t| Self::alike(t.1, now)));
        one.map(|t| t.0).or(shared.first().map(|t| t.1)).expect("a table that was changed")
    }
    /// Whether the calls of `object` are seen: its table is one that was changed.
    ///
    /// # Safety
    /// `object` is a live object whose table is a `T`.
    #[cfg(test)]
    unsafe fn sees(&self, object: *mut c_void) -> bool {
        // SAFETY: the function's.
        let table = unsafe { *object.cast::<*const T>() };
        self.shared.read().unwrap_or_else(|e| e.into_inner()).iter().any(|t| t.0 == table as usize)
            // SAFETY: the live object's table.
            || self.own.read().unwrap_or_else(|e| e.into_inner()).iter().any(|t| Self::words(t.1) == Self::words(unsafe { &*table }))
    }
    /// Changes the table of `object` with `with`, where it is not changed yet.
    ///
    /// # Safety
    /// `object` is a live object whose table is a `T`; what `with` puts there does what the call it stands for does.
    unsafe fn seen(&self, object: *mut c_void, with: impl FnOnce(&mut T)) {
        use windows_sys::Win32::System::Memory::{PAGE_READWRITE, VirtualProtect};
        // (One at a time, of whatever interface: two tables can lie on one page, which is opened and closed again here.)
        static ONE: Mutex<()> = Mutex::new(());
        let _one = lock(&ONE);
        // SAFETY: the function's; what the table was is known here before its first changed call. A shared table's memory stays.
        unsafe {
            let table = *object.cast::<*mut T>();
            let shares = in_a_library(table.cast());
            if shares && self.shared.read().unwrap_or_else(|e| e.into_inner()).iter().any(|t| t.0 == table as usize) {
                return;
            }
            // (A list's own stays where it is while the list is closed: it is as it was changed before.)
            if !shares && self.own.read().unwrap_or_else(|e| e.into_inner()).iter().any(|t| Self::words(t.1) == Self::words(&*table)) {
                return;
            }
            let (mut was, mut now) = (std::ptr::read(table), std::ptr::read(table));
            with(&mut now);
            if shares {
                self.shared.write().unwrap_or_else(|e| e.into_inner()).push((table as usize, Box::leak(Box::new(was))));
            } else {
                // (What it has of the shared one goes through ours already, under whatever lies over them; the rest is the driver's.)
                let shared = self.shared.read().unwrap_or_else(|e| e.into_inner());
                if let Some(from) = shared.iter().max_by_key(|t| Self::alike(&*(t.0 as *const T), &*table)) {
                    for (k, call) in Self::words(&*(from.0 as *const T)).iter().enumerate() {
                        if Self::words(&*table)[k] == *call {
                            std::ptr::from_mut(&mut now).cast::<usize>().add(k).write(*call);
                            std::ptr::from_mut(&mut was).cast::<usize>().add(k).write(Self::words(from.1)[k]);
                        }
                    }
                }
                let mut own = self.own.write().unwrap_or_else(|e| e.into_inner());
                // (And where the driver wrote only a part of it anew, ours stand for what they stood for.)
                for (k, call) in Self::words(&*table).iter().enumerate() {
                    let before = own.iter().map(|t| (Self::words(t.0)[k], Self::words(t.1)[k])).find(|(was, now)| was != now && now == call);
                    if let Some((before, _)) = before.filter(|_| Self::words(&was)[k] == *call) {
                        std::ptr::from_mut(&mut was).cast::<usize>().add(k).write(before);
                    }
                }
                let known = own.iter().find(|t| Self::words(t.1) == Self::words(&now));
                if let Some(other) = known.filter(|t| Self::words(t.0) != Self::words(&was)) {
                    // (Two that differ in nothing but the calls that are changed: the second would go to the first one's.)
                    tracing::error!(calls = Self::words(other.0).len() - Self::alike(other.0, &was), "root bounds: two of the driver's tables cannot be told apart");
                    #[cfg(test)]
                    panic!("two of the driver's tables cannot be told apart");
                }
                if known.is_none() {
                    own.push((Box::leak(Box::new(was)), Box::leak(Box::new(std::ptr::read(&now)))));
                }
            }
            let mut before = 0;
            if VirtualProtect(table.cast(), size_of::<T>(), PAGE_READWRITE, &mut before) == 0 {
                tracing::error!("root bounds: the calls cannot be seen (the interface's table stays closed)");
                return;
            }
            // (Word by word, only those that differ: another thread may be calling through it.)
            for (k, new) in Self::words(&now).iter().enumerate() {
                let at = &*table.cast::<std::sync::atomic::AtomicUsize>().add(k);
                if at.load(std::sync::atomic::Ordering::Relaxed) != *new {
                    at.store(*new, std::sync::atomic::Ordering::Release);
                }
            }
            VirtualProtect(table.cast(), size_of::<T>(), before, &mut before);
        }
    }
}
static LISTS: Tables<ID3D12GraphicsCommandList_Vtbl> = Tables::new();
static DEVICES: Tables<ID3D12Device10_Vtbl> = Tables::new();
static RESOURCES: Tables<ID3D12Resource_Vtbl> = Tables::new();

/// From now on what the lists of `device` bind is known: before the first root signature of ours is made.
pub(crate) fn watch(device: &ID3D12Device) {
    if !on() {
        return;
    }
    // SAFETY: a list, an allocator and a buffer of no use but for their tables, which all others of the device share; each changed call
    // passes on what it was given to the call that was there.
    unsafe {
        // (The newest form of the interface has the first one's calls at its start: one table.)
        match device.cast::<ID3D12Device10>() {
            Ok(newest) if newest.as_raw() == device.as_raw() => DEVICES.seen(device.as_raw(), |t| {
                t.base__.base__.base__.base__.base__.base__.CreateCommandList1 = create_list_closed;
                let first = first_mut(t);
                first.CreateRootSignature = create_root;
                first.CreateComputePipelineState = create_pipe;
                first.CreateCommandList = create_list;
                #[cfg(test)]
                {
                    first.CreateCommittedResource = guarded;
                    first.CreateShaderResourceView = moved_srv;
                    first.CreateUnorderedAccessView = moved_uav;
                    t.CreateCommittedResource3 = guarded3;
                }
            }),
            _ => return tracing::error!("root bounds: the device is too old for its calls to be seen"),
        }
        let mut buffer: Option<ID3D12Resource> = None;
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
            Width: 256,
            Height: 1,
            DepthOrArraySize: 1,
            MipLevels: 1,
            SampleDesc: windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
            ..Default::default()
        };
        let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
        let made = device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, D3D12_RESOURCE_STATE_COMMON, None, &mut buffer);
        if let (Ok(()), Some(buffer)) = (made, buffer) {
            RESOURCES.seen(buffer.as_raw(), |t| t.GetGPUVirtualAddress = address);
        }
        for kind in [D3D12_COMMAND_LIST_TYPE_DIRECT, D3D12_COMMAND_LIST_TYPE_COMPUTE] {
            let Ok(alloc) = device.CreateCommandAllocator::<ID3D12CommandAllocator>(kind) else { continue };
            let Ok(list) = device.CreateCommandList::<_, _, ID3D12GraphicsCommandList>(0, kind, &alloc, None) else { continue };
            // (Closed first: it has the table then that all share.)
            let _ = list.Close();
            opened(list.as_raw());
            let _ = list.Reset(&alloc, None);
            let _ = list.Close();
        }
    }
}

/// A list was made, opened or closed, so its table may be another one: its calls are seen from here on.
///
/// # Safety
/// `list` is a live list.
unsafe fn opened(list: *mut c_void) {
    // SAFETY: each changed call passes on what it was given to the call that was there.
    unsafe {
        LISTS.seen(list, |t| {
            t.Reset = reset;
            t.ClearState = clear_state;
            t.SetPipelineState = set_pipe;
            t.SetComputeRootSignature = set_root;
            t.SetComputeRoot32BitConstant = set_constant;
            t.SetComputeRoot32BitConstants = set_constants;
            t.SetComputeRootConstantBufferView = set_cbv;
            t.SetComputeRootShaderResourceView = set_srv;
            t.SetComputeRootUnorderedAccessView = set_uav;
            t.Dispatch = dispatch;
            t.ExecuteIndirect = indirect;
            #[cfg(test)]
            {
                t.CopyBufferRegion = moved_copy;
            }
        });
    }
}
unsafe extern "system" fn create_list(this: *mut c_void, node: u32, kind: D3D12_COMMAND_LIST_TYPE, alloc: *mut c_void, pipe: *mut c_void, id: *const GUID, out: *mut *mut c_void) -> HRESULT {
    // SAFETY: the caller's arguments, passed on; a list was made.
    unsafe {
        let made = (first(DEVICES.was(this)).CreateCommandList)(this, node, kind, alloc, pipe, id, out);
        if made.is_ok() && !out.is_null() {
            begun(*out, kind, pipe);
        }
        made
    }
}
unsafe extern "system" fn create_list_closed(this: *mut c_void, node: u32, kind: D3D12_COMMAND_LIST_TYPE, flags: D3D12_COMMAND_LIST_FLAGS, id: *const GUID, out: *mut *mut c_void) -> HRESULT {
    // SAFETY: as above.
    unsafe {
        let made = (DEVICES.was(this).base__.base__.base__.base__.base__.base__.CreateCommandList1)(this, node, kind, flags, id, out);
        if made.is_ok() && !out.is_null() {
            begun(*out, kind, std::ptr::null_mut());
        }
        made
    }
}
/// A list of ours is new: nothing is known of it from another that was at its address.
///
/// # Safety
/// `made` is a live list of `kind`.
unsafe fn begun(made: *mut c_void, kind: D3D12_COMMAND_LIST_TYPE, pipe: *mut c_void) {
    if matches!(kind, D3D12_COMMAND_LIST_TYPE_DIRECT | D3D12_COMMAND_LIST_TYPE_COMPUTE) {
        let device = device_of(made);
        list(made, |l| *l = List { device, pipe: pipe as usize, ..Default::default() });
        // (Nor what the other one did, if nobody asked. A list that is only opened again keeps its own.)
        seen(|s| s.faults.retain(|f| f.list != made as usize));
        // SAFETY: the function's.
        unsafe { opened(made) };
    }
}

/// The first form's table at the start of the newest's.
fn first(t: &ID3D12Device10_Vtbl) -> &ID3D12Device_Vtbl {
    &t.base__.base__.base__.base__.base__.base__.base__.base__.base__.base__
}
fn first_mut(t: &mut ID3D12Device10_Vtbl) -> &mut ID3D12Device_Vtbl {
    &mut t.base__.base__.base__.base__.base__.base__.base__.base__.base__.base__
}

/// [`watch`] for the host's own device. (In a test only where the whole order is run: the others measure times on it.)
pub(crate) fn watch_host(device: &ID3D12Device) {
    #[cfg(test)]
    if !guard::on() {
        return;
    }
    watch(device);
}

/// The views and constants of a serialized root signature, from its part `RTS0`. (Not by `D3D12CreateRootSignatureDeserializer`: that
/// waits for a lock of `d3d12.dll` which `D3D12CreateDevice` holds, and the system makes root signatures of its own in there, by the
/// table that is changed here from the first device on: a second one stood still for ever.)
fn read_root(bytes: &[u8]) -> Option<Root> {
    let word = |of: &[u8], at: usize| of.get(at..at.checked_add(4)?).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
    let part = (0..word(bytes, 28)? as usize).find_map(|k| {
        let at = word(bytes, 32 + k * 4)? as usize;
        (bytes.get(at..at + 4)? == b"RTS0").then(|| bytes.get(at + 8..)).flatten()
    })?;
    // (1.0, 1.1 and 1.2: a later one may lay them out otherwise.)
    if !(1..=3).contains(&word(part, 0)?) {
        return None;
    }
    let mut root = Root { views: HashMap::new(), constants: HashMap::new() };
    let (parameters, from) = (word(part, 4)?, word(part, 8)? as usize);
    for k in 0..parameters {
        // (Its kind, who sees it, and where its own words are: a register and its space first, for all but a table.)
        let at = from + k as usize * 12;
        let (kind, own) = (D3D12_ROOT_PARAMETER_TYPE(word(part, at)? as i32), word(part, at + 8)? as usize);
        match kind {
            D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS => {
                root.constants.insert((word(part, own)?, word(part, own + 4)?), (k, word(part, own + 8)?));
            }
            D3D12_ROOT_PARAMETER_TYPE_SRV | D3D12_ROOT_PARAMETER_TYPE_UAV => {
                root.views.insert((kind == D3D12_ROOT_PARAMETER_TYPE_UAV, word(part, own)?, word(part, own + 4)?), k);
            }
            _ => {}
        }
    }
    Some(root)
}

unsafe extern "system" fn create_root(this: *mut c_void, node: u32, bytes: *const c_void, len: usize, id: *const GUID, out: *mut *mut c_void) -> HRESULT {
    // SAFETY: the caller's arguments, passed on.
    unsafe {
        let made = (first(DEVICES.was(this)).CreateRootSignature)(this, node, bytes, len, id, out);
        if made.is_ok()
            && !out.is_null()
        {
            // (One that cannot be read is known as that: a program of ours sent with it is a fault.)
            let root = read_root(std::slice::from_raw_parts(bytes.cast::<u8>(), len)).map(Arc::new);
            seen(|s| s.roots.insert(*out as usize, root));
        }
        made
    }
}
unsafe extern "system" fn create_pipe(this: *mut c_void, desc: *const D3D12_COMPUTE_PIPELINE_STATE_DESC, id: *const GUID, out: *mut *mut c_void) -> HRESULT {
    // SAFETY: as above; the code lies there for the call.
    unsafe {
        let code = std::slice::from_raw_parts((*desc).CS.pShaderBytecode.cast::<u8>(), (*desc).CS.BytecodeLength);
        let program = programs(|p| p.get(&key(code)).cloned()).or_else(|| untold(code));
        // (The software device has waves of 4 alone: a program for waves of 32 is made of its other kind there.)
        #[cfg(test)]
        let small = (guard::on() && std::env::var_os("LARP_WARP").is_some()).then(|| program.as_ref().and_then(|p| BUILT.iter().find(|b| format!("{}{}", b.0, b.1) == format!("{}_small", p.name)))).flatten();
        #[cfg(test)]
        let other = small.map(|s| D3D12_COMPUTE_PIPELINE_STATE_DESC { CS: D3D12_SHADER_BYTECODE { pShaderBytecode: s.2.as_ptr().cast(), BytecodeLength: s.2.len() }, CachedPSO: Default::default(), ..std::ptr::read(desc) });
        #[cfg(test)]
        let desc = other.as_ref().map_or(desc, std::ptr::from_ref);
        let made = (first(DEVICES.was(this)).CreateComputePipelineState)(this, desc, id, out);
        if made.is_ok() && !out.is_null() {
            seen(|s| s.pipes.insert(*out as usize, program));
        }
        made
    }
}
/// A buffer for the card alone, while the tests' guard is on ([`guard`]): None for all else.
#[cfg(test)]
unsafe fn guard_for(this: *mut c_void, heap: *const D3D12_HEAP_PROPERTIES, buffer: bool, bytes: u64, id: *const GUID, out: *mut *mut c_void) -> Option<HRESULT> {
    // SAFETY: the caller's arguments; the device lives through the call.
    unsafe {
        if !guard::on() || !buffer || (*heap).Type != D3D12_HEAP_TYPE_DEFAULT || out.is_null() {
            return None;
        }
        let device = std::mem::ManuallyDrop::new(ID3D12Device::from_raw(this));
        let made = guard::buffer(&device, bytes).ok()?;
        Some(made.query(id, out))
    }
}
#[cfg(test)]
#[allow(clippy::too_many_arguments)]
unsafe extern "system" fn guarded(this: *mut c_void, heap: *const D3D12_HEAP_PROPERTIES, flags: D3D12_HEAP_FLAGS, desc: *const D3D12_RESOURCE_DESC, state: D3D12_RESOURCE_STATES, clear: *const D3D12_CLEAR_VALUE, id: *const GUID, out: *mut *mut c_void) -> HRESULT {
    // SAFETY: passed on, or answered in its place.
    unsafe {
        let one = guard_for(this, heap, (*desc).Dimension == D3D12_RESOURCE_DIMENSION_BUFFER, (*desc).Width, id, out);
        one.unwrap_or_else(|| (first(DEVICES.was(this)).CreateCommittedResource)(this, heap, flags, desc, state, clear, id, out))
    }
}
#[cfg(test)]
#[allow(clippy::too_many_arguments)]
unsafe extern "system" fn guarded3(this: *mut c_void, heap: *const D3D12_HEAP_PROPERTIES, flags: D3D12_HEAP_FLAGS, desc: *const D3D12_RESOURCE_DESC1, layout: D3D12_BARRIER_LAYOUT, clear: *const D3D12_CLEAR_VALUE, session: *mut c_void, n: u32, casts: *const windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT, id: *const GUID, out: *mut *mut c_void) -> HRESULT {
    // SAFETY: as above.
    unsafe {
        let one = guard_for(this, heap, (*desc).Dimension == D3D12_RESOURCE_DIMENSION_BUFFER, (*desc).Width, id, out);
        one.unwrap_or_else(|| (DEVICES.was(this).CreateCommittedResource3)(this, heap, flags, desc, layout, clear, session, n, casts, id, out))
    }
}
/// A view and a copy of a guarded buffer, as far on as it lies.
#[cfg(test)]
unsafe extern "system" fn moved_srv(this: *mut c_void, of: *mut c_void, desc: *const D3D12_SHADER_RESOURCE_VIEW_DESC, to: D3D12_CPU_DESCRIPTOR_HANDLE) {
    // SAFETY: passed on; the description is read where it is one of a buffer.
    unsafe {
        let by = guard::shift(of);
        let mut own = (!desc.is_null()).then(|| *desc);
        if let Some(d) = own.as_mut().filter(|d| by != 0 && d.ViewDimension == D3D12_SRV_DIMENSION_BUFFER) {
            let b = &mut d.Anonymous.Buffer;
            b.FirstElement += by / element(d.Format, b.StructureByteStride);
        }
        (first(DEVICES.was(this)).CreateShaderResourceView)(this, of, own.as_ref().map_or(std::ptr::null(), std::ptr::from_ref), to);
    }
}
#[cfg(test)]
unsafe extern "system" fn moved_uav(this: *mut c_void, of: *mut c_void, counter: *mut c_void, desc: *const D3D12_UNORDERED_ACCESS_VIEW_DESC, to: D3D12_CPU_DESCRIPTOR_HANDLE) {
    // SAFETY: as above.
    unsafe {
        let by = guard::shift(of);
        let mut own = (!desc.is_null()).then(|| *desc);
        if let Some(d) = own.as_mut().filter(|d| by != 0 && d.ViewDimension == D3D12_UAV_DIMENSION_BUFFER) {
            let b = &mut d.Anonymous.Buffer;
            b.FirstElement += by / element(d.Format, b.StructureByteStride);
        }
        (first(DEVICES.was(this)).CreateUnorderedAccessView)(this, of, counter, own.as_ref().map_or(std::ptr::null(), std::ptr::from_ref), to);
    }
}
/// The bytes of an element of a buffer's view: of those the light's passes make.
#[cfg(test)]
fn element(format: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT, stride: u32) -> u64 {
    use windows::Win32::Graphics::Dxgi::Common::*;
    match format {
        _ if stride != 0 => u64::from(stride),
        DXGI_FORMAT_R32_TYPELESS | DXGI_FORMAT_R32_UINT | DXGI_FORMAT_R32_FLOAT | DXGI_FORMAT_R8G8B8A8_UINT | DXGI_FORMAT_R16G16_UINT => 4,
        DXGI_FORMAT_R32G32_UINT => 8,
        DXGI_FORMAT_R32G32B32A32_UINT | DXGI_FORMAT_R32G32B32A32_FLOAT => 16,
        DXGI_FORMAT_R16_UINT | DXGI_FORMAT_R16_FLOAT => 2,
        DXGI_FORMAT_R8_UINT => 1,
        f => panic!("a view of a guarded buffer as {f:?}"),
    }
}
#[cfg(test)]
unsafe extern "system" fn moved_copy(this: *mut c_void, to: *mut c_void, to_at: u64, from: *mut c_void, from_at: u64, len: u64) {
    // SAFETY: passed on.
    unsafe { (LISTS.was(this).CopyBufferRegion)(this, to, to_at + guard::shift(to), from, from_at + guard::shift(from), len) }
}
unsafe extern "system" fn address(this: *mut c_void) -> u64 {
    // SAFETY: a live resource.
    unsafe {
        let at = (RESOURCES.was(this).GetGPUVirtualAddress)(this);
        #[cfg(test)]
        let (whole, at) = (at, if at == 0 { 0 } else { at + guard::shift(this) });
        #[cfg(not(test))]
        let whole = at;
        if at != 0
            && let Some(r) = ID3D12Resource::from_raw_borrowed(&this)
        {
            let len = r.GetDesc().Width - (at - whole);
            let device = device_of(this);
            seen(|s| s.gave(device, this as usize, at, len));
        }
        at
    }
}
/// The device of a list or a resource, by its address.
fn device_of(child: *mut c_void) -> usize {
    // SAFETY: a live object of a device, which outlives it.
    unsafe { ID3D12DeviceChild::from_raw_borrowed(&child).and_then(|c| { let mut d: Option<ID3D12Device> = None; c.GetDevice(&mut d).ok()?; d }).map_or(0, |d| d.as_raw() as usize) }
}
fn list(this: *mut c_void, f: impl FnOnce(&mut List)) {
    seen(|s| f(s.lists.entry(this as usize).or_default()));
}
unsafe extern "system" fn reset(this: *mut c_void, alloc: *mut c_void, pipe: *mut c_void) -> HRESULT {
    let device = device_of(this);
    list(this, |l| *l = List { device, pipe: pipe as usize, ..Default::default() });
    // SAFETY: passed on.
    unsafe {
        let opens = (LISTS.was(this).Reset)(this, alloc, pipe);
        opened(this);
        opens
    }
}
unsafe extern "system" fn clear_state(this: *mut c_void, pipe: *mut c_void) {
    let device = device_of(this);
    list(this, |l| *l = List { device, pipe: pipe as usize, ..Default::default() });
    // SAFETY: passed on.
    unsafe { (LISTS.was(this).ClearState)(this, pipe) }
}
unsafe extern "system" fn set_pipe(this: *mut c_void, pipe: *mut c_void) {
    list(this, |l| l.pipe = pipe as usize);
    // SAFETY: passed on.
    unsafe { (LISTS.was(this).SetPipelineState)(this, pipe) }
}
unsafe extern "system" fn set_root(this: *mut c_void, root: *mut c_void) {
    // (Another signature leaves nothing bound; the same one leaves all.)
    list(this, |l| {
        if l.root != root as usize {
            *l = List { device: l.device, pipe: l.pipe, root: root as usize, ..Default::default() };
        }
    });
    // SAFETY: passed on.
    unsafe { (LISTS.was(this).SetComputeRootSignature)(this, root) }
}
unsafe extern "system" fn set_constant(this: *mut c_void, param: u32, value: u32, at: u32) {
    list(this, |l| {
        l.constants.insert((param, at), value);
    });
    // SAFETY: passed on.
    unsafe { (LISTS.was(this).SetComputeRoot32BitConstant)(this, param, value, at) }
}
unsafe extern "system" fn set_constants(this: *mut c_void, param: u32, n: u32, values: *const c_void, at: u32) {
    list(this, |l| {
        // SAFETY: the caller's `n` words.
        l.constants.extend((0..n).map(|k| ((param, at + k), unsafe { values.cast::<u32>().add(k as usize).read_unaligned() })));
    });
    // SAFETY: passed on.
    unsafe { (LISTS.was(this).SetComputeRoot32BitConstants)(this, param, n, values, at) }
}
unsafe extern "system" fn set_cbv(this: *mut c_void, param: u32, at: u64) {
    list(this, |l| {
        l.views.insert(param, at);
    });
    // SAFETY: passed on.
    unsafe { (LISTS.was(this).SetComputeRootConstantBufferView)(this, param, at) }
}
unsafe extern "system" fn set_srv(this: *mut c_void, param: u32, at: u64) {
    list(this, |l| {
        l.views.insert(param, at);
    });
    // SAFETY: passed on.
    unsafe { (LISTS.was(this).SetComputeRootShaderResourceView)(this, param, at) }
}
unsafe extern "system" fn set_uav(this: *mut c_void, param: u32, at: u64) {
    list(this, |l| {
        l.views.insert(param, at);
    });
    // SAFETY: passed on.
    unsafe { (LISTS.was(this).SetComputeRootUnorderedAccessView)(this, param, at) }
}
unsafe extern "system" fn dispatch(this: *mut c_void, x: u32, y: u32, z: u32) {
    seen(|s| s.dispatch(this as usize, Some([x, y])));
    // SAFETY: passed on.
    unsafe { (LISTS.was(this).Dispatch)(this, x, y, z) }
    #[cfg(test)]
    turn(this, &format!("{x} x {y} groups"));
}
unsafe extern "system" fn indirect(this: *mut c_void, kind: *mut c_void, most: u32, args: *mut c_void, at: u64, count: *mut c_void, count_at: u64) {
    seen(|s| s.dispatch(this as usize, None));
    #[cfg(test)]
    let at = at + guard::shift(args);
    // SAFETY: passed on.
    unsafe { (LISTS.was(this).ExecuteIndirect)(this, kind, most, args, at, count, count_at) }
    #[cfg(test)]
    turn(this, "indirect");
}
/// The dispatch just recorded, for [`guard::recorded`].
#[cfg(test)]
fn turn(this: *mut c_void, groups: &str) {
    if guard::on() {
        let what = seen(|s| {
            let l = s.lists.get(&(this as usize))?;
            let p = s.pipes.get(&l.pipe)?.as_ref()?;
            let mut set: Vec<_> = l.constants.iter().map(|(k, v)| (*k, *v)).collect();
            set.sort_unstable();
            Some(format!("{} ({groups}; constants {})", p.name, set.iter().map(|(_, v)| v.to_string()).collect::<Vec<_>>().join(" ")))
        });
        guard::recorded(this, &what.unwrap_or_else(|| "another program".into()));
    }
}

#[cfg(test)]
pub(crate) mod guard;
#[cfg(test)]
#[path = "rootbounds/tests.rs"]
pub(crate) mod tests;
