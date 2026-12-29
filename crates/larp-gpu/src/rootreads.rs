//! A check over the shaders' sources, for tests alone. A choice (`a ? b : c`, `a && b`, `a || b`) works out both sides, so
//! `there ? buffer.Load(at) : 0` reads the buffer whatever `there` says; and a root view has no end: what lies past it is another
//! buffer's, or nobody's, which costs the card. So where such a read stands behind a choice its place has to be one that is there in
//! every case: a constant, or held within the buffer by `min`. Anything else is named below, with why it is good.
use std::collections::BTreeMap;
use std::path::Path;

/// Buffers bound by a descriptor's table, whose reads the card checks. (The openings: a view of just those there are, a null one for none.)
const CHECKED: [&str; 2] = ["occ", "portals"];
/// Reads whose place is good in every case, though it is no constant and has no `min` in it.
const GOOD: &[&str] = &[
    // The lists' heads, and the lists themselves: a pass has no more groups than whole rows of them, for which there is room.
    "sky.Load(LISTS_AT + k * 4)",
    "sky.Load(LIST_AT + nth * 4)",
    // (The rays' own, held within its 2,048 where the street has rays.)
    "sky.Load(LIST_OF_RAYS + LIST_RANK(nth) * 4)",
    // The probe is held within those there are, or is the first.
    "words.Load2((p * 64 + gi) * 8)",
    // Our own tree and what is kept in its buffer. A slot that is none lies just before the table there.
    "tree.Load(at + 52)",
    "tree.Load(at)",
    "tree.Load(at + 56 + (gi / 32) * 4)",
    "tree.Load(tree_own + 56)",
    "tree.Load(cache_slot(s) + 28)",
    "tree.Load(cache_slot(s) + f * 4)",
    "tree.Load(CACHE_PICKS + 16 + id.x * 4)",
    // (`figure_place` holds every number within the places.)
    "tree.Load(a + PLACE_SEEN)",
    "tree.Load(a + PLACE_LIT)",
    "tree.Load(a + PLACE_TIMES)",
    "tree.Load3(a + PLACE_LIGHT + f * 12)",
    "tree.Load3(figure_place(s) + PLACE_POINT)",
    "tree.Load(figure_place(other[i]) + PLACE_SEEN)",
    "tree.Load3(figure_place(other[j]) + PLACE_POINT)",
    // The rays' records: the pass has returned for a probe there is no room for.
    "hits.Load3(at)",
    "hits.Load(at + 24)",
    "hits.Load(at + 40)",
    // The place is the first where there is none.
    "words.Load4(at)",
    "words.Load3(at + 16)",
    // Returned before for a slot past the store.
    "wc_store.Load2(slot * WC_SLOT + 56)",
    // The slot is held within the kinds a line before.
    "kinds.Load(at & ~3u)",
    // A place of the air (`air_at`): its number is held within the grid's cells and the grid is one of the two, for every group there is.
    "sky.Load(at + 24)",
    // The vehicles' shade: words of the head of one of its two halves (`now_half`), and run only where they are there.
    "shade.Load(now + 60)",
    "shade.Load(now + 72)",
    // The further words of a record whose first is read whatever happens; a thread without a record has returned.
    "src_args[src_at + 1u]",
    "src_args[src_at + 2u]",
];

/// Functions whose every place is good whatever stands before the call, though the reads in them do not show it.
const GOOD_FUNCTIONS: &[&str] = &[
    // The frame's record: `k` is a number at every call, or one of two.
    "frame_word",
    // The place is held within the points of the street's light.
    "street_light",
    // At most 8 levels of the head, whatever it says.
    "wc_head_level",
    // The place is that of `occ_at`, or the first cell's where that is none (-1 / 4 is 0).
    "kept_read",
    // The mirrors' grids: each part of the place is held to its bits. The openings are bound where there are any to go through.
    "behind_a_wall",
    "between",
    "has_room",
    "outside",
    // The tree's tables: the number is held to their slots, or, for none, is the slot before the first.
    "cache_find",
    "sky_open",
    "figure_lit",
    // The words of the thing the ray met last, or of the tree's head for none; the colour itself is behind a branch.
    "title_surface",
    // A level is 3 bits, and the frame's constants have more behind the eighth.
    "world_place",
];

/// The source without its comments.
fn bare(text: &str) -> String {
    text.lines().map(|l| l.split("//").next().unwrap_or("")).collect::<Vec<_>>().join("\n")
}
/// The names of the buffers a source declares at a register, or takes as a function's argument: raw ones as they are, structured
/// ones with a `[` behind, as they are read. (One without either is taken from the heap, whose views have an end.)
fn raw_buffers(text: &str) -> Vec<String> {
    let of = |at: usize| {
        let mut rest = text[at..].trim_start();
        if rest.starts_with('<') {
            rest = rest[rest.find('>')? + 1..].trim_start();
        }
        let name: String = rest.chars().take_while(|c| c.is_alphanumeric() || *c == '_').collect();
        let mut after = rest[name.len()..].trim_start();
        if after.starts_with('[') {
            after = after[after.find(']')? + 1..].trim_start();
        }
        (!name.is_empty() && after.starts_with([':', ',', ')'])).then_some(name)
    };
    let raw = text.match_indices("ByteAddressBuffer").filter_map(|(at, kind)| of(at + kind.len()));
    raw.chain(text.match_indices("StructuredBuffer").filter_map(|(at, kind)| of(at + kind.len())).map(|n| n + "[")).collect()
}
/// Whether what stands at `at` is one side of a choice: `?`, `&&` or `||` before it in its own part of the statement, or in one about it.
fn behind_a_choice(text: &[u8], at: usize) -> bool {
    let (mut depth, mut another) = (0u32, false);
    for i in (0..at).rev() {
        match text[i] {
            b';' | b'{' | b'}' => return false,
            b')' | b']' => depth += 1,
            b'(' | b'[' if depth > 0 => depth -= 1,
            b'(' | b'[' => another = false,
            _ if depth > 0 || another => {}
            b',' => another = true,
            b'?' => return true,
            b'&' | b'|' if i > 0 && text[i - 1] == text[i] => return true,
            _ => {}
        }
    }
    false
}
/// Whether a read's place is made of constants alone: numbers, and names in capitals.
fn constant(read: &str) -> bool {
    let place = read.split_once(['(', '[']).map_or("", |r| r.1);
    !words(place).any(|(_, w)| w.contains(|c: char| c.is_ascii_lowercase()))
}
/// Whether a read is at a place that is there in every case.
fn held(read: &str) -> bool {
    constant(read) || read.contains("min(") || GOOD.contains(&read)
}
const fn of_a_name(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_'
}
/// The end of the bracket that opens at `open`, past it.
fn closed(text: &str, open: usize) -> usize {
    let mut depth = 0i32;
    let end = text.as_bytes()[open..].iter().position(|c| {
        depth += i32::from(matches!(c, b'(' | b'[' | b'{')) - i32::from(matches!(c, b')' | b']' | b'}'));
        depth == 0
    });
    end.map_or(text.len(), |i| open + i + 1)
}
/// Where each whole name of `text` stands.
fn words(text: &str) -> impl Iterator<Item = (usize, &str)> {
    let bytes = text.as_bytes();
    (0..bytes.len()).filter(move |&i| of_a_name(bytes[i]) && !bytes[i].is_ascii_digit() && (i == 0 || !of_a_name(bytes[i - 1]))).map(move |i| {
        let n = bytes[i..].iter().take_while(|c| of_a_name(**c)).count();
        (i, &text[i..i + n])
    })
}
/// Every use of `names`, as written, and where it stands: a read, a write or an exchange, or an element by its number.
fn uses(text: &str, names: &[String]) -> Vec<(usize, String)> {
    let of = |(at, word): (usize, &str)| {
        let rest = &text[at + word.len()..];
        let method = [".Load", ".Store", ".Interlocked"].iter().any(|m| rest.starts_with(m));
        if !names.iter().any(|n| if method { n == word } else { rest.starts_with('[') && n.strip_suffix('[') == Some(word) }) {
            return None;
        }
        let open = at + word.len() + rest.find(['(', '['])?;
        Some((at, text[at..closed(text, open)].split_whitespace().collect::<Vec<_>>().join(" ")))
    };
    words(text).filter_map(of).collect()
}
/// The uses of `names` behind a choice.
fn reads(text: &str, names: &[String]) -> Vec<String> {
    uses(text, names).into_iter().filter(|(at, _)| behind_a_choice(text.as_bytes(), *at)).map(|(_, read)| read).collect()
}
/// Whether `word` at `at` is a call, or a name that stands for a text (in capitals).
fn called(text: &str, at: usize, word: &str) -> bool {
    text[at + word.len()..].trim_start().starts_with('(') || !word.contains(|c: char| c.is_ascii_lowercase())
}
/// The source without the lines for its preprocessor (their `||` chooses no value), and what it defines, as name and text.
fn without_lines_of_its_preprocessor(text: &str) -> (String, Vec<(String, String)>) {
    let (mut left, mut defined, mut more) = (String::new(), Vec::<(String, String)>::new(), None);
    for line in text.lines() {
        let own = line.trim_start().trim_start_matches(|c: char| c == '#').trim_start();
        if more == Some(true) {
            defined.last_mut().expect("begun").1.push_str(line.trim_end_matches('\\'));
        } else if more.is_none() && !line.trim_start().starts_with('#') {
            left.push_str(line);
        } else if let (None, Some(d)) = (more, own.strip_prefix("define ")) {
            let d = d.trim_start();
            let n = d.bytes().take_while(|c| of_a_name(*c)).count();
            let body = if d[n..].starts_with('(') { closed(d, n) } else { n };
            defined.push((d[..n].to_owned(), d[body..].trim_end_matches('\\').to_owned()));
        }
        let begun = more.unwrap_or_else(|| own.starts_with("define ") && line.trim_start().starts_with('#'));
        more = (line.trim_end().ends_with('\\') && (more.is_some() || line.trim_start().starts_with('#'))).then_some(begun);
        left.push('\n');
    }
    (left, defined)
}
/// The functions of a source: name and body.
fn functions(text: &str) -> Vec<(String, String)> {
    let bytes = text.as_bytes();
    let of = |(at, word): (usize, &str)| {
        let typed = bytes[..at].iter().rposition(|c| !c.is_ascii_whitespace()).is_some_and(|i| i + 1 < at && of_a_name(bytes[i]));
        let open = at + word.len() + text[at + word.len()..].find(|c: char| !c.is_whitespace())?;
        if bytes[open] != b'(' || !typed || matches!(word, "if" | "for" | "while" | "switch") {
            return None;
        }
        let mut after = closed(text, open);
        if let Some(meaning) = text[after..].trim_start().strip_prefix(':') {
            after = text.len() - meaning.trim_start().trim_start_matches(|c: char| c.is_alphanumeric() || c == '_').len();
        }
        let body = after + text[after..].find(|c: char| !c.is_whitespace())?;
        (bytes[body] == b'{').then(|| (word.to_owned(), text[body..closed(text, body)].to_owned()))
    };
    words(text).filter_map(of).collect()
}
/// One source: where it stands, its text, what it defines and its functions.
struct Source {
    file: String,
    text: String,
    parts: Vec<(String, String)>,
}
impl Source {
    fn of(file: String, text: &str) -> Self {
        let (text, mut parts) = without_lines_of_its_preprocessor(&bare(text));
        parts.extend(functions(&text));
        Self { file, text, parts }
    }
}
/// The functions among `parts` that use a buffer at a place that is not there in every case, themselves or through others,
/// each with the first such place.
fn unheld(parts: &[&(String, String)], names: &[String]) -> BTreeMap<String, String> {
    let mut found = BTreeMap::new();
    for (name, body) in parts {
        if let Some((_, read)) = uses(body, names).into_iter().find(|(_, r)| !held(r)) {
            found.entry(name.clone()).or_insert(read);
        }
    }
    loop {
        let before = found.len();
        for (name, body) in parts {
            if !found.contains_key(name) && !GOOD_FUNCTIONS.contains(&name.as_str()) {
                if let Some(through) = words(body).filter(|(at, w)| called(body, *at, w)).find_map(|(_, w)| found.get(w).filter(|_| !GOOD_FUNCTIONS.contains(&w)).map(|read| format!("{read}, in {w}"))) {
                    found.insert(name.clone(), through);
                }
            }
        }
        if found.len() == before {
            found.retain(|name, _| !GOOD_FUNCTIONS.contains(&name.as_str()));
            return found;
        }
    }
}
/// What stands behind a choice in `all` though its place may not be there. A name is declared in one file and read in those that
/// take it in, so the shaders' files are taken together, and a text in a file of ours with them.
fn behind_choices(all: &[Source]) -> Vec<String> {
    let shared = |s: &&Source| !s.file.ends_with(".rs");
    let names_of = |s: &Source| raw_buffers(&s.text).into_iter().filter(|n| !CHECKED.contains(&n.as_str())).collect::<Vec<_>>();
    let common: Vec<String> = all.iter().filter(shared).flat_map(names_of).collect();
    let mut bad = Vec::new();
    for source in all {
        let mut names = common.clone();
        names.extend(names_of(source));
        names.sort();
        names.dedup();
        // (A file's own function comes before another's of the same name.)
        let others = all.iter().filter(shared).flat_map(|s| &s.parts).filter(|p| !source.parts.iter().any(|q| q.0 == p.0));
        let parts: Vec<_> = others.chain(&source.parts).collect();
        let far = unheld(&parts, &names);
        for text in std::iter::once(&source.text).chain(source.parts.iter().filter(|p| !source.text.contains(&p.1)).map(|p| &p.1)) {
            bad.extend(reads(text, &names).into_iter().filter(|r| !held(r)).map(|r| format!("{}: {r}", source.file)));
            // (With `min(` among what it is given its place is held where it is called.)
            let free = |at: usize, w: &str| !text[at..closed(text, at + w.len())].contains("min(");
            let calls = words(text).filter(|(at, w)| far.contains_key(*w) && called(text, *at, w) && free(*at, w) && behind_a_choice(text.as_bytes(), *at));
            bad.extend(calls.map(|(_, w)| format!("{}: {w}(), which reads {}", source.file, far[w])));
        }
    }
    bad.sort();
    bad.dedup();
    bad
}
/// The shaders' texts among the strings of a Rust source, each as it is compiled.
fn texts(rust: &str) -> Vec<String> {
    let (b, mut i, mut found) = (rust.as_bytes(), 0, Vec::new());
    while i < b.len() {
        let name_before = i > 0 && of_a_name(b[i - 1]) && !(b[i - 1] == b'b' && (i < 2 || !of_a_name(b[i - 2])));
        match b[i] {
            b'/' if b.get(i + 1) == Some(&b'/') => i += rust[i..].find('\n').unwrap_or(rust.len() - i),
            b'/' if b.get(i + 1) == Some(&b'*') => i += rust[i..].find("*/").map_or(rust.len() - i, |n| n + 2),
            b'\'' if b.get(i + 1) == Some(&b'\\') => i += 3 + rust[i + 3..].find('\'').map_or(0, |n| n + 1),
            b'\'' if b.get(i + 2) == Some(&b'\'') => i += 3,
            b'r' if !name_before && rust[i + 1..].trim_start_matches('#').starts_with('"') => {
                let marks = rust[i + 1..].bytes().take_while(|c| *c == b'#').count();
                let (from, end) = (i + 2 + marks, format!("\"{}", "#".repeat(marks)));
                let n = rust[from..].find(&end).unwrap_or(rust.len() - from);
                found.push(rust[from..from + n].to_owned());
                i = (from + n + end.len()).min(rust.len());
            }
            b'"' => {
                let (from, mut to) = (i + 1, i + 1);
                while to < b.len() && b[to] != b'"' {
                    to += if b[to] == b'\\' { 2 } else { 1 };
                }
                found.push(rust[from..to.min(rust.len())].replace("\\r", "").replace("\\n", "\n").replace("\\\"", "\"").replace("\\\n", ""));
                i = to + 1;
            }
            _ => i += 1,
        }
    }
    found.retain(|t| [".Load", ".Store", "Buffer", ".Interlocked", "numthreads"].iter().any(|w| t.contains(w)));
    found
}
fn sources(of: &Path, into: &mut Vec<Source>) {
    for entry in std::fs::read_dir(of).expect("a folder of shaders").flatten() {
        let path = entry.path();
        let name = path.file_name().expect("a name").to_string_lossy().into_owned();
        if path.is_dir() {
            sources(&path, into);
        } else if path.extension().is_some_and(|e| e == "hlsl" || e == "hlsli") {
            into.push(Source::of(name, &String::from_utf8_lossy(&std::fs::read(&path).expect("a shader"))));
        } else if name.ends_with(".rs") && name != "rootreads.rs" && !name.ends_with("tests.rs") {
            // (The pieces of a file's texts are put together in more ways than one; they share its names and functions.)
            let text = texts(&String::from_utf8_lossy(&std::fs::read(&path).expect("a source")).replace("\r\n", "\n")).join("\n;\n");
            if !text.is_empty() {
                into.push(Source::of(name, &text));
            }
        }
    }
}

#[test]
fn no_choice_reads_past_a_root_views_end() {
    // (Not those of `shaders/`: they are built as HLSL 2021, in which a choice between numbers works out one side alone.)
    let mut all = Vec::new();
    sources(&Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut all);
    let (ours, parts) = (all.iter().filter(|s| s.file.ends_with(".rs")).count(), all.iter().map(|s| s.parts.len()).sum::<usize>());
    assert!(all.len() - ours > 15 && ours > 15 && parts > 300, "{} files, {ours} of them ours, {parts} functions", all.len());
    let bad = behind_choices(&all);
    assert!(bad.is_empty(), "read whatever the choice says, at a place that may not be there: hold it with min(), or use a branch:\n{}", bad.join("\n"));
}

/// A read in a function is found where the function is called, also through another one and out of a text in a Rust file: the
/// history fill's, which cost cards from 1.0.12 to 1.0.16.
#[test]
fn a_function_that_reads_behind_a_choice_is_found() {
    let head = "RWByteAddressBuffer shade : register(u4);\nfloat open_at(uint b, uint k) { return asfloat(shade.Load(b + 80 + k * 8)); }\n";
    let of = |body: &str| behind_choices(&[Source::of("a.hlsl".into(), &format!("{head}{body}"))]).len();
    assert_eq!(of("void f() { float m = s / n * (shaded ? open_at(h, y) : 1); }"), 1);
    assert_eq!(of("void f() { float m = s / n; [branch] if (shaded) m *= open_at(h, y); }"), 0);
    assert_eq!(of("float g(uint k) { return 2 * open_at(0, k); }\nvoid f() { bool m = on && g(y) > 1; }"), 1, "through another");
    assert_eq!(of("void f() { if (on || open_at(h, y) > 1) return; }"), 1);
    assert_eq!(of("void f() { float m = on ? open_at(h, min(y, 7)) : 1; }"), 0, "held");
    assert_eq!(of("#define OPEN(y) open_at(0, y)\nvoid f() { float m = on ? OPEN(y) : 1; }"), 1, "by a text that stands for it");
    assert_eq!(of("#if defined(A) || defined(B)\nvoid f() { float m = open_at(h, y); }\n#endif"), 0, "the preprocessor's own");
    assert_eq!(of("void f() { float open_at = on ? 1 : 0; }"), 0, "a variable");
    let rust = "const A: &str = \"RWByteAddressBuffer shade : register(u4);\\r\nuint at(uint k) { return shade.Load(k * 8); }\\r\nvoid f() { uint m = on ? at(y) : 1; }\";\nconst Q: char = '\"';\nconst B: &str = r#\"StructuredBuffer<uint> t : register(t0); void g() { uint m = on ? t[y] : \"1\"; }\"#;";
    let parts = texts(rust);
    assert_eq!(parts.len(), 2, "{parts:?}");
    assert_eq!(behind_choices(&[Source::of("a.rs".into(), &parts.join("\n;\n"))]), ["a.rs: at(), which reads shade.Load(k * 8)", "a.rs: t[y]"]);
}

#[test]
fn a_read_behind_a_choice_is_found() {
    let names = ["b".to_owned()];
    let of = |text: &str| reads(&bare(text), &names).len();
    assert_eq!(of("return off ? ~0u : b.Load(i * 4);"), 1);
    assert_eq!(of("bool s = i < n && b.Load(i * 4) != 0;"), 1);
    assert_eq!(of("float4 v = on ? float4(f(b.Load3(i)), 1) : 0;"), 1, "inside another call");
    assert_eq!(of("uint2 v = on\n ? b.Load2(i) // here\n : 0;"), 1, "over lines");
    assert_eq!(of("if (on && far) v = b.Load(i);"), 0, "a branch");
    assert_eq!(of("uint a = on ? 1 : 0, v = b.Load(i);"), 0, "another variable");
    assert_eq!(of("f(on ? 1 : 0, b.Load(i));"), 0, "another argument");
    assert_eq!(of("uint v = b.Load(on ? i : 0);"), 0, "a choice of the place");
    assert_eq!(of("// on ? b.Load(i) : 0\nv = c.Load(i);"), 0);
    assert!(constant("b.Load(HEAD_AT + 4 * 7)") && !constant("b.Load(HEAD_AT + i)"));
    assert_eq!(raw_buffers("RWByteAddressBuffer own : register(u2);\nByteAddressBuffer b = heap(3);"), ["own"]);
}

/// The programs of a shader that take a place in the title's buffers by a number (`title_entries`, by itself or through a function that
/// goes by it) and whose Rust file binds them without saying how many places there are: `rust` is each file's name and text.
fn without_an_end(shader: &str, rust: &[(String, String)]) -> Vec<String> {
    let text = bare(shader);
    let mut by = vec!["title_entries".to_owned()];
    for (name, body) in functions(&text) {
        if words(&body).any(|(_, w)| by.iter().any(|b| b == w)) {
            by.push(name);
        }
    }
    let entries = text.match_indices("[numthreads").filter_map(|(at, _)| {
        let from = at + text[at..].find("void ")? + 5;
        let name = &text[from..from + text[from..].find('(')?];
        by.iter().any(|b| b == name).then(|| name.to_owned())
    });
    let mut bad = Vec::new();
    for entry in entries {
        let of: Vec<_> = rust.iter().filter(|f| f.1.contains(&format!("/{entry}.dxil"))).collect();
        let count = |t: &str, w: &str| t.matches(w).count();
        if of.is_empty() || of.iter().any(|f| count(&f.1, "places::entries(") == 0 || count(&f.1, "SetComputeRootSignature(") > count(&f.1, "places::C_ENTRIES")) {
            bad.push(entry);
        }
    }
    bad
}
/// A file's text up to its tests: the first `#[cfg(test)]` before a module that has them in it. One before a constant or a function ends nothing.
fn without_tests(text: &str) -> &str {
    let from = text.match_indices("#[cfg(test)]").map(|(at, _)| at).find(|&at| text[at..].lines().nth(1).is_some_and(|l| l.contains("mod ") && l.trim_end().ends_with('{')));
    &text[..from.unwrap_or(text.len())]
}
#[test]
fn a_constant_for_tests_does_not_end_a_file() {
    let text = "a\r\n#[cfg(test)]\r\nconst B: u32 = 1;\r\nb\r\n#[cfg(test)]\r\nmod street;\r\nc\r\n#[cfg(test)]\r\npub(super) mod tests {\r\nd";
    assert!(without_tests(text).ends_with("c\r\n"));
    assert_eq!(without_tests("a\nb"), "a\nb");
}
/// Every pass that asks one of the title's tables says how long it is (`places::C_ENTRIES`): a root view has no end, and a constant that
/// was not set is any number.
#[test]
fn whoever_asks_the_titles_tables_says_how_long_they_are() {
    fn all(of: &Path, into: &mut Vec<(String, String)>) {
        for path in std::fs::read_dir(of).expect("a folder").flatten().map(|e| e.path()) {
            let name = path.to_string_lossy().into_owned();
            if path.is_dir() {
                all(&path, into);
            } else if name.ends_with(".rs") && !name.ends_with("rootreads.rs") {
                let text = std::fs::read_to_string(&path).expect("a source");
                into.push((name, without_tests(&text).to_owned()));
            }
        }
    }
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut rust = Vec::new();
    all(&src, &mut rust);
    for shader in ["swrt_world.hlsli", "swrt_fill.hlsli"] {
        let text = std::fs::read_to_string(src.join(shader)).expect("a shader");
        assert_eq!(without_an_end(&text, &rust), [""; 0], "{shader}: no places::entries for it at C_ENTRIES");
        assert!(without_an_end(&text, &[]).len() >= 3, "{shader}: its programs are found");
        if shader == "swrt_world.hlsli" {
            let bad = without_an_end(&text, &[]);
            assert!(["world_end", "world_smoke"].iter().all(|n| bad.iter().any(|b| b == n)), "{bad:?}");
            // As the smoke's pass was before.
            let of = |t: &str| without_an_end(&text, &[("smoke.rs".into(), format!("/world_smoke.dxil {t}"))]).iter().any(|b| b == "world_smoke");
            assert_eq!([of("t.bind(l, heap, &views, (frame, 0, anew));"), of("places::entries( l.SetComputeRootSignature(&own);"), of("t.bind(l, places::entries(..));")], [true, true, false]);
        }
    }
}
