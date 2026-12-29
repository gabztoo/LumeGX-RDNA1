//! `play.log` as columns ("cols1") and back. The format is described in `cols.py`; both make the same bytes.
//! Only the standard library. Reads the log line by line, so it never holds the whole of it.
use std::collections::HashMap;
use std::io::{self, BufRead, Write};

struct Column { first: Vec<u8>, same: bool, count: usize, all: Vec<u8> }

impl Column {
    fn add(&mut self, v: &[u8]) {
        if self.count == 0 { self.first.extend_from_slice(v); self.same = true }
        else if self.same && v != self.first.as_slice() {
            // The first that differs: only now are the ones before it written out.
            self.same = false;
            self.all.reserve((self.first.len() + 1) * self.count + 64);
            for i in 0..self.count { if i > 0 { self.all.push(b'\n') } self.all.extend_from_slice(&self.first) }
        }
        if !self.same { self.all.push(b'\n'); self.all.extend_from_slice(v) }
        self.count += 1;
    }
    fn end(&self, out: &mut impl Write) -> io::Result<()> {
        if !self.same { return out.write_all(&self.all) }
        out.write_all(&self.first)?;
        if self.count > 1 { write!(out, "\x04{}", self.count)? }
        Ok(())
    }
}

fn number(out: &mut Vec<u8>, n: i64) { let _ = write!(out, "{n}"); }

/// The microseconds of the day of a line that starts as `2026-12-30T10:00:00.000005Z`; none for a time that cannot be.
fn time(s: &[u8]) -> Option<i64> {
    const FORM: &[u8; 27] = b"0000-00-00T00:00:00.000000Z";
    if s.len() < 27 || !s.iter().zip(FORM).all(|(c, f)| if *f == b'0' { c.is_ascii_digit() } else { c == f }) { return None }
    let n = |a: usize, b: usize| s[a..b].iter().fold(0i64, |n, c| n * 10 + i64::from(c - b'0'));
    let (h, m, sec) = (n(11, 13), n(14, 16), n(17, 19));
    (h < 24 && m < 60 && sec < 60).then(|| ((h * 60 + m) * 60 + sec) * 1_000_000 + n(20, 26))
}

/// The line without colour codes, and with bytes 1 to 5 written as 5 and a letter.
fn clean(line: &[u8], out: &mut Vec<u8>) {
    out.clear();
    let mut i = 0;
    while i < line.len() {
        let c = line[i];
        if c == 0x1b && line.get(i + 1) == Some(&b'[') {
            let end = line[i + 2..].iter().position(|c| !(c.is_ascii_digit() || *c == b';')).map(|n| i + 2 + n);
            if let Some(end) = end && line[end] == b'm' { i = end + 1; continue }
        }
        if (1..=5).contains(&c) { out.extend_from_slice(&[5, c + 96]) } else { out.push(c) }
        i += 1;
    }
}

pub fn pack(mut log: impl BufRead, out: &mut impl Write) -> io::Result<()> {
    let mut shapes: HashMap<Vec<u8>, usize> = HashMap::new();
    let mut list: Vec<u8> = Vec::new();
    let mut columns: Vec<Vec<Column>> = Vec::new();
    let (mut order, mut times) = (Vec::new(), Vec::new());
    let (mut raw, mut line, mut shape) = (Vec::new(), Vec::new(), Vec::new());
    let mut at: Vec<(usize, usize)> = Vec::new();
    let (mut last, mut day) = (0i64, Vec::new());
    let mut more = true;
    while more {
        raw.clear();
        log.read_until(b'\n', &mut raw)?;
        // (What follows the last line break is a line too, an empty one or not.)
        more = raw.last() == Some(&b'\n');
        if more { raw.pop(); }
        clean(&raw, &mut line);
        shape.clear();
        at.clear();
        let mut i = 0;
        if let Some(t) = time(&line) {
            if line[..10] != day[..] {
                day.clear();
                day.extend_from_slice(&line[..10]);
                if !times.is_empty() { times.push(b'\n') }
                times.push(b'd');
                times.extend_from_slice(&day);
            }
            if !times.is_empty() { times.push(b'\n') }
            number(&mut times, t - last);
            last = t;
            shape.push(1);
            i = 27;
        }
        while i < line.len() {
            if !line[i].is_ascii_digit() { shape.push(line[i]); i += 1; continue }
            let from = i;
            while i < line.len() && line[i].is_ascii_digit() { i += 1 }
            if i + 1 < line.len() && line[i] == b'.' && line[i + 1].is_ascii_digit() {
                i += 1;
                while i < line.len() && line[i].is_ascii_digit() { i += 1 }
            }
            at.push((from, i));
            shape.push(2);
        }
        let id = match shapes.get(&shape) {
            Some(id) => *id,
            None => {
                let id = shapes.len();
                shapes.insert(shape.clone(), id);
                if id > 0 { list.push(b'\n') }
                list.extend_from_slice(&shape);
                columns.push(at.iter().map(|_| Column { first: Vec::new(), same: true, count: 0, all: Vec::new() }).collect());
                id
            }
        };
        if !order.is_empty() { order.push(b'\n') }
        number(&mut order, id as i64);
        for (c, (a, b)) in columns[id].iter_mut().zip(&at) { c.add(&line[*a..*b]) }
    }
    out.write_all(&list)?;
    out.write_all(&[3])?;
    out.write_all(&order)?;
    out.write_all(&[3])?;
    out.write_all(&times)?;
    for c in columns.iter().flatten() { out.write_all(&[3])?; c.end(out)? }
    Ok(())
}

enum Values<'a> { Same(&'a [u8], usize), List(std::slice::Split<'a, u8, fn(&u8) -> bool>) }

/// The log's text again, written to `out` as it is made. None of what the file says is trusted.
pub fn read(cols: &[u8], out: &mut impl Write) -> io::Result<()> {
    let bad = || io::Error::new(io::ErrorKind::InvalidData, "not a log in columns");
    let lf: fn(&u8) -> bool = |c| *c == b'\n';
    let int = |s: &[u8]| std::str::from_utf8(s).ok().and_then(|s| s.parse::<i64>().ok());
    let mut parts = cols.split(|c| *c == 3);
    let shapes: Vec<&[u8]> = parts.next().ok_or_else(bad)?.split(lf).collect();
    let order = parts.next().ok_or_else(bad)?;
    let mut times = parts.next().ok_or_else(bad)?.split(lf);
    let mut seen = vec![0usize; shapes.len()];
    for i in order.split(lf) { *int(i).and_then(|i| seen.get_mut(usize::try_from(i).ok()?)).ok_or_else(bad)? += 1 }
    let mut values = Vec::with_capacity(shapes.len());
    for (s, seen) in shapes.iter().zip(&seen) {
        let mut v = Vec::new();
        for _ in 0..s.iter().filter(|c| **c == 2).count() {
            let c = parts.next().ok_or_else(bad)?;
            v.push(match c.iter().position(|c| *c == 4) {
                Some(at) if int(&c[at + 1..]) == i64::try_from(*seen).ok() => Values::Same(&c[..at], *seen),
                Some(_) => return Err(bad()),
                None => Values::List(c.split(lf)),
            });
        }
        values.push(v);
    }
    let (mut last, mut day, mut first, mut line) = (0i64, &b""[..], true, Vec::new());
    for i in order.split(lf) {
        let i = int(i).ok_or_else(bad)? as usize;
        line.clear();
        if !first { line.push(b'\n') }
        first = false;
        let mut n = 0;
        let shape = shapes[i];
        let shape = if shape.first() == Some(&1) {
            let mut t = times.next().ok_or_else(bad)?;
            if t.first() == Some(&b'd') { day = &t[1..]; t = times.next().ok_or_else(bad)? }
            last = last.checked_add(int(t).ok_or_else(bad)?).ok_or_else(bad)?;
            let s = last / 1_000_000;
            line.extend_from_slice(day);
            let _ = write!(line, "T{:02}:{:02}:{:02}.{:06}Z", s / 3600, s / 60 % 60, s % 60, last % 1_000_000);
            &shape[1..]
        } else { shape };
        let mut c = shape.iter();
        while let Some(b) = c.next() {
            match b {
                2 => {
                    match values[i].get_mut(n).ok_or_else(bad)? {
                        Values::Same(v, left) => { *left = left.checked_sub(1).ok_or_else(bad)?; line.extend_from_slice(v) }
                        Values::List(l) => line.extend_from_slice(l.next().ok_or_else(bad)?),
                    }
                    n += 1;
                }
                5 => line.push(match c.next() { Some(l @ b'a'..=b'e') => l - 96, _ => return Err(bad()) }),
                b => line.push(*b),
            }
        }
        out.write_all(&line)?;
    }
    Ok(())
}

/// Takes what [`read`] makes and holds it against the log it came from (its colour codes left out).
struct Against<R> { log: R, raw: Vec<u8>, want: Vec<u8>, at: usize, ended: bool }

impl<R: BufRead> Against<R> {
    fn fill(&mut self) -> io::Result<()> {
        while self.at == self.want.len() && !self.ended {
            self.raw.clear();
            self.log.read_until(b'\n', &mut self.raw)?;
            let more = self.raw.last() == Some(&b'\n');
            if more { self.raw.pop(); }
            clean(&self.raw, &mut self.want);
            // (`clean` writes the format's own marks in two bytes: back to one, as `read` gives them.)
            if self.want.contains(&5) {
                let w = std::mem::take(&mut self.want);
                let mut c = w.iter();
                while let Some(b) = c.next() { self.want.push(if *b == 5 { c.next().map_or(0, |l| l - 96) } else { *b }) }
            }
            if more { self.want.push(b'\n') }
            self.at = 0;

            self.ended = !more;
        }
        Ok(())
    }
}

impl<R: BufRead> Write for Against<R> {
    fn write(&mut self, mut b: &[u8]) -> io::Result<usize> {
        let n = b.len();
        while !b.is_empty() {
            self.fill()?;
            let k = b.len().min(self.want.len() - self.at);
            if k == 0 || b[..k] != self.want[self.at..self.at + k] { return Err(io::Error::other("differs")) }
            self.at += k;
            b = &b[k..];
        }
        Ok(n)
    }
    fn flush(&mut self) -> io::Result<()> { Ok(()) }
}

/// Whether `cols` gives back the text of `log`, byte for byte: asked before a log is sent.
pub fn same(cols: &[u8], log: impl BufRead) -> bool {
    let mut a = Against { log, raw: Vec::new(), want: Vec::new(), at: 0, ended: false };
    read(cols, &mut a).is_ok() && a.fill().is_ok() && a.ended && a.at == a.want.len()
}
