//! A form of the flat pass that is measured, not used: a transient table's words from the records the
//! title's view objects name, with no table written and none read back. With `lined`, from a line of 32
//! bytes kept beside each such record: the best it could do, as the line is taken to be right while no
//! staged slot has moved, and a use is noted in it alone (`super::super::flatbench`).

use super::*;

pub(in crate::draw) const TEXTURE: u32 = 1;
pub(in crate::draw) const SETTLED: u32 = 2;
/// A place in the heap view, and one that is of bytes; an entry each list resolves for itself.
pub(in crate::draw) const PLACE: u32 = 4;
pub(in crate::draw) const BYTES: u32 = 8;
pub(in crate::draw) const OWN: u32 = 16;

/// What a table needs of one record.
#[derive(Clone, Copy, Default)]
#[repr(C, align(32))]
pub(in crate::draw) struct Line {
    pub(in crate::draw) word: u32,
    pub(in crate::draw) flags: u32,
    /// The count of moved slots it was made under, plus one.
    pub(in crate::draw) moved: u64,
    pub(in crate::draw) used: u64,
}

/// Where a fill's entries come from: by the slot a layout's word names, the object, whose record's
/// address is at 0x18; and the lines of the records from `base` on.
#[derive(Clone, Copy)]
pub(in crate::draw) struct From<'a> {
    pub(in crate::draw) objects: &'a [u64],
    pub(in crate::draw) base: u64,
    pub(in crate::draw) lines: *mut Line,
    pub(in crate::draw) lined: bool,
}

impl From<'_> {
    pub(in crate::draw) fn record(&self, word: u32) -> u64 {
        // SAFETY: an object of the bench's.
        unsafe { ((self.objects[(word & 0x7FF) as usize] + 0x18) as *const u64).read() }
    }
}

/// The words of a layout with their class.
pub(in crate::draw) fn layout_words(layout: u64) -> impl Iterator<Item = (u32, u32)> {
    // SAFETY: a layout of the bench's, as the title lays one out.
    let byte = move |at: u64| u32::from(unsafe { ((layout + at) as *const u8).read() });
    let runs = [byte(11), byte(13), byte(15)];
    let classes = [tablefill::SRV, tablefill::UAV, tablefill::CBV];
    (0..3).flat_map(move |r| (0..runs[r]).map(move |_| classes[r])).enumerate().map(move |(n, class)| {
        // SAFETY: as above.
        (unsafe { ((layout + 24 + n as u64 * 4) as *const u32).read() }, class)
    })
}

impl State {
    /// [`State::flat_bind`] of a table filled from `from`. `records`: by entry, the record it is of.
    pub(in crate::draw) fn source_table(
        &mut self,
        of: &Of<'_>,
        slot: usize,
        (from, records): (&From<'_>, &mut Vec<u64>),
        plan: (&Plan, &TablePlan),
        reads: &Reads<'_>,
        now: Counts,
    ) -> Result<Bound, Why> {
        let mut flat = std::mem::take(&mut self.table_slots[0][slot].direct.flat);
        let bound = self.source_bind(&mut flat, of, (from, records), plan, reads, now);
        self.table_slots[0][slot].direct.flat = flat;
        bound
    }

    fn source_bind(
        &mut self,
        flat: &mut Flat,
        of: &Of<'_>,
        (from, records): (&From<'_>, &mut Vec<u64>),
        plan: (&Plan, &TablePlan),
        reads: &Reads<'_>,
        now: Counts,
    ) -> Result<Bound, Why> {
        let key = Key {
            list: of.list.id(),
            live: self.live.serial(),
            part: self.part,
            heap: of.heap_key,
            table: of.table,
            layout: of.layout,
            moved: now.moved,
        };
        let writes = plan.0.write_bits(plan.1);
        let writes_at = |w: usize| writes.get(w).copied().unwrap_or(0);
        let reach = (reads.named.len() as u32).max(reads.picks.last().map_or(0, |&k| k + 1)) as usize;
        if flat.key == key && flat.whole {
            if reach > flat.words.len() {
                return Err(Why::Reach);
            }
            if alone(&flat.bytes, plan, reads) {
                return Err(Why::SlotAlone);
            }
            self.flat_counts(flat, of.list);
        } else {
            flat.forget();
            flat.whole = false;
            let mut scratch = std::mem::take(&mut self.direct.flat_scratch);
            let filled = self.source_fill(flat, (records, &mut scratch.1), of, from, plan, reads, reach, now.moved);
            self.direct.flat_scratch = scratch;
            filled?;
            flat.whole = true;
            flat.key = key;
        }
        let stood = |list: &HostList| (list.refresh_key().1, list.texture_writes());
        let before = stood(of.list);
        for w in 0..flat.rows.len() {
            let row = &mut flat.rows[w];
            if row.member == 0 {
                continue;
            }
            let looked = std::mem::take(&mut row.looked);
            let mut todo = row.owed(named_at(reads, w), writes_at(w)) | looked;
            while todo != 0 {
                let (k, bit) = (w as u32 * 64 + todo.trailing_zeros(), todo & todo.wrapping_neg());
                todo &= todo - 1;
                if looked & bit != 0 && stood(of.list) == before {
                    continue;
                }
                td::add(td::C::Members, 1);
                let kind = flat.rows[w].kind(bit);
                // SAFETY: a record of the bench's.
                let record = unsafe { (records[k as usize] as *const [u64; 4]).read() };
                match self.read_entry(of.list, Some(of.first + k), flat.words[k as usize], records[k as usize], kind, true, Some(&record)) {
                    Some(lasts) => flat.rows[w].done(bit, writes_at(w) & bit != 0, lasts),
                    None => td::add(td::C::EveryBind, 1),
                }
            }
        }
        td::add(td::C::Direct, 1);
        Ok((flat.offset, flat.words.len()))
    }

    /// The line of the record at `at`, made from it: as [`State::flat_fill`] looks at one.
    pub(in crate::draw) fn line_of(&mut self, fed: &mut bool, of: &Of<'_>, at: u64, frame: u64, moved: u64) -> Line {
        // SAFETY: a record of the bench's.
        let record = unsafe { (at as *const [u64; 4]).read() };
        let (word, flags) = match crate::descriptor::staged_of(&record) {
            Some(r) => match stage::carried_bytes(&r) {
                Some((at, bytes)) => {
                    let units = self.flat_fed(fed, of, at, bytes, Who::TableSrv);
                    (units.map(|u| larp_shader::emit::BYTES_IN_HEAP | u), PLACE | BYTES)
                }
                None => match stage::looked(&r, &self.live, frame) {
                    Some(q) => (Some(q.index), if q.settled { SETTLED } else { 0 } | if q.texture { TEXTURE } else { 0 }),
                    None => (None, 0),
                },
            },
            None => match crate::descriptor::view_of(&record) {
                Some(View::Constant(at, size)) if at != 0 && size != 0 => {
                    (self.flat_fed(fed, of, at, size, Who::TableCbv).map(|u| larp_shader::emit::CONSTANTS_IN_HEAP | u), PLACE)
                }
                None => (Some(of.host.title_null()), SETTLED),
                Some(_) => (None, 0),
            },
        };
        match word {
            Some(word) => Line { word, flags, moved: moved + 1, used: frame },
            None => Line { word: 0, flags: OWN, moved: moved + 1, used: frame },
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn source_fill(
        &mut self,
        flat: &mut Flat,
        (records, own): (&mut Vec<u64>, &mut Vec<(u32, [u64; 4])>),
        of: &Of<'_>,
        from: &From<'_>,
        plan: (&Plan, &TablePlan),
        reads: &Reads<'_>,
        reach: usize,
        moved: u64,
    ) -> Result<(), Why> {
        own.clear();
        // SAFETY: a layout of the bench's.
        let len = usize::from(unsafe { ((of.layout + 8) as *const u16).read() }).max(1);
        if reach > len {
            return Err(Why::Reach);
        }
        let writes = plan.0.write_bits(plan.1);
        let frame = stage::use_frame();
        flat.words.clear();
        flat.words.resize(len, of.host.title_null());
        flat.rows.clear();
        flat.rows.resize(len.div_ceil(64), Row64::default());
        flat.bytes.clear();
        flat.bytes.resize(len.div_ceil(64), 0);
        if records.len() < len {
            records.resize(len, 0);
        }
        let mut fed = false;
        for (word, class) in layout_words(of.layout) {
            let k = word >> 16 & 0x3FF;
            if k as usize >= len {
                continue;
            }
            let (w, bit) = (k as usize / 64, 1u64 << (k % 64));
            let at = from.record(word);
            records[k as usize] = at;
            let line = if from.lined {
                // SAFETY: the record's line, this thread's own.
                let line = unsafe { &mut *from.lines.add(((at - from.base) / 32) as usize) };
                if line.moved != moved + 1 {
                    *line = self.line_of(&mut fed, of, at, frame, moved);
                } else if line.used != frame {
                    line.used = frame;
                }
                if line.flags & PLACE != 0 && !fed {
                    // (The heap's copy held by the list, once a table, as the pass of today does.)
                    let (start, _) = super::super::flatbench::FED;
                    self.flat_fed(&mut fed, of, start, 256, Who::TableCbv);
                }
                *line
            } else {
                self.line_of(&mut fed, of, at, frame, moved)
            };
            if line.flags & OWN != 0 {
                // SAFETY: a record of the bench's.
                own.push((k | class << tablefill::CLASS_SHIFT, unsafe { (at as *const [u64; 4]).read() }));
                continue;
            }
            flat.words[k as usize] = line.word;
            if line.flags & BYTES != 0 {
                flat.bytes[w] |= bit;
            } else if line.flags & (PLACE | SETTLED) == 0 {
                let kind = entry_kind(class << tablefill::CLASS_SHIFT);
                flat.rows[w].add(bit, kind);
                if reads.has(k)
                    && let Some(n) = stage::numbered(line.word)
                    && self.seen.named.test(n)
                    && let Some(lasts) = self.seen.ready(of.list, n, kind, line.flags & TEXTURE != 0)
                {
                    flat.rows[w].looked |= bit;
                    flat.rows[w].done(bit, writes.get(w).is_some_and(|b| b & bit != 0), lasts);
                }
            }
        }
        if alone(&flat.bytes, plan, reads) {
            return Err(Why::SlotAlone);
        }
        flat.counts = [self.seen.buffers_emptied, self.seen.textures_emptied, self.seen.objects_emptied];
        for (e, record) in own.iter() {
            let (k, kind) = (e & tablefill::INDEX, entry_kind(*e));
            let entry = self
                .list_entry(of.list, Some(of.first + k), of.host, of.heap_key, true, records[k as usize], kind, reads.has(k), None, Some(record))
                .ok_or(Why::Single)?;
            flat.words[k as usize] = entry.word;
            let (row, bit) = (&mut flat.rows[k as usize / 64], 1u64 << (k % 64));
            row.add(bit, kind);
            if !entry.owed {
                row.done(bit, false, entry.lasts);
            }
        }
        self.flat_counts(flat, of.list);
        let (span, to) = td::thread_room(len).ok_or(Why::Room)?;
        if !self.direct_hold(of.list, &span) {
            return Err(Why::Room);
        }
        // SAFETY: room for these words in a page of this thread's, named by nothing yet.
        unsafe { std::ptr::copy_nonoverlapping(flat.words.as_ptr(), to, len) };
        flat.offset = span.offset;
        td::add(td::C::Flat, 1);
        td::add(td::C::AtPublication, own.len() as u64);
        Ok(())
    }
}
