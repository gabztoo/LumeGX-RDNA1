//! The compiled script of a movie (ActionScript byte code, `DoABC`): copies
//! of one small class under new names, so that a movie can export symbols it
//! was not made with.
//!
//! The script is walked only as far as finding where each table ends; what
//! the copies need is appended to the tables, and nothing that was there
//! changes its place.

/// Multiname kinds, by the fields that follow the kind.
const QNAME: [u8; 2] = [0x07, 0x0D];
const RUNTIME_QNAME: [u8; 2] = [0x0F, 0x10];
const RUNTIME_LATE: [u8; 2] = [0x11, 0x12];
const MULTINAME: [u8; 2] = [0x09, 0x0E];
const MULTINAME_LATE: [u8; 2] = [0x1B, 0x1C];
const TYPE_NAME: u8 = 0x1D;

/// Method flags: default values, and parameter names, follow.
const HAS_OPTIONAL: u8 = 0x08;
const HAS_PARAM_NAMES: u8 = 0x80;
/// An instance flag: the class has a protected namespace, named next.
const PROTECTED_NAMESPACE: u8 = 0x08;
/// Trait kinds (the low four bits), and the flag that metadata follows.
const TRAIT_SLOT: u8 = 0;
const TRAIT_CLASS: u8 = 4;
const TRAIT_CONST: u8 = 6;
const TRAIT_METADATA: u8 = 0x40;

/// The instructions a class's own script starts it with.
const GET_LOCAL_0: u8 = 0xD0;
const PUSH_SCOPE: u8 = 0x30;
const POP_SCOPE: u8 = 0x1D;
const RETURN_VOID: u8 = 0x47;
const NEW_CLASS: u8 = 0x58;
const FIND_PROPERTY_STRICT: u8 = 0x5D;
const GET_LEX: u8 = 0x60;
const INIT_PROPERTY: u8 = 0x68;

struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn u8(&mut self) -> Option<u8> {
        let byte = *self.bytes.get(self.at)?;
        self.at += 1;
        Some(byte)
    }

    /// A variable-length number, seven bits a byte, low bits first.
    fn u30(&mut self) -> Option<u32> {
        let mut value = 0u32;
        for shift in [0, 7, 14, 21, 28] {
            let byte = self.u8()?;
            value |= u32::from(byte & 0x7F) << shift;
            if byte & 0x80 == 0 {
                return Some(value);
            }
        }
        None
    }

    fn take(&mut self, len: usize) -> Option<&'a [u8]> {
        let taken = self.bytes.get(self.at..self.at.checked_add(len)?)?;
        self.at += len;
        Some(taken)
    }

    fn skip_u30s(&mut self, count: u32) -> Option<()> {
        (0..count).try_for_each(|_| self.u30().map(drop))
    }

    /// What `read` consumed, as bytes.
    fn span<T>(&mut self, read: impl FnOnce(&mut Self) -> Option<T>) -> Option<(&'a [u8], T)> {
        let from = self.at;
        let value = read(self)?;
        Some((self.bytes.get(from..self.at)?, value))
    }
}

fn put(out: &mut Vec<u8>, mut value: u32) {
    while value >= 0x80 {
        out.push(value.to_le_bytes()[0] | 0x80);
        value >>= 7;
    }
    out.push(value.to_le_bytes()[0]);
}

/// A table: where its count is, the count, and where its first entry and
/// what follows its last one are.
#[derive(Clone, Copy)]
struct Table {
    count_at: usize,
    count: u32,
    first: usize,
    end: usize,
}

/// Reads a table of `entries(count)` entries.
fn table<T>(
    from: &mut Reader,
    entries: impl Fn(u32) -> u32,
    mut entry: impl FnMut(&mut Reader) -> Option<T>,
) -> Option<(Table, Vec<T>)> {
    let count_at = from.at;
    let count = from.u30()?;
    let first = from.at;
    let read = (0..entries(count)).map(|_| entry(from)).collect::<Option<_>>()?;
    Some((Table { count_at, count, first, end: from.at }, read))
}

/// How many entries a constant table with this count has: entry 0 is implied.
fn constants(count: u32) -> u32 {
    count.saturating_sub(1)
}

struct Trait {
    name: u32,
    kind: u8,
    slot: u32,
    index: u32,
}

fn traits(from: &mut Reader) -> Option<Vec<Trait>> {
    (0..from.u30()?)
        .map(|_| {
            let (name, kind) = (from.u30()?, from.u8()?);
            let (slot, index) = (from.u30()?, from.u30()?);
            if matches!(kind & 0x0F, TRAIT_SLOT | TRAIT_CONST) && from.u30()? != 0 {
                from.u8()?;
            }
            if kind & TRAIT_METADATA != 0 {
                let count = from.u30()?;
                from.skip_u30s(count)?;
            }
            Some(Trait { name, kind, slot, index })
        })
        .collect()
}

struct Instance {
    name: u32,
    base: u32,
    flags: u8,
    interfaces: u32,
    start: u32,
    traits: usize,
}

fn instance(from: &mut Reader) -> Option<Instance> {
    let (name, base, flags) = (from.u30()?, from.u30()?, from.u8()?);
    if flags & PROTECTED_NAMESPACE != 0 {
        from.u30()?;
    }
    let interfaces = from.u30()?;
    from.skip_u30s(interfaces)?;
    Some(Instance { name, base, flags, interfaces, start: from.u30()?, traits: traits(from)?.len() })
}

/// A method's code.
struct Body {
    method: u32,
    /// The stack, local and scope sizes.
    sizes: Vec<u8>,
    code: Vec<u8>,
    /// Neither exception handlers nor traits.
    plain: bool,
}

/// A copy of `from` with entries put into its tables, front to back.
struct Splice<'a> {
    from: &'a [u8],
    out: Vec<u8>,
    copied: usize,
}

impl Splice<'_> {
    fn copy_to(&mut self, end: usize) -> Option<()> {
        self.out.extend(self.from.get(self.copied..end)?);
        self.copied = end;
        Some(())
    }

    /// `added` more entries of `table`, `entries`, put in at `at`.
    fn grow(&mut self, table: Table, at: usize, added: u32, entries: &[u8]) -> Option<()> {
        self.copy_to(table.count_at)?;
        put(&mut self.out, table.count.checked_add(added)?);
        self.copied = table.first;
        self.copy_to(at)?;
        self.out.extend(entries);
        Some(())
    }
}

/// The code that starts a class's script, made to start the class number
/// `class` under the name `name`. `None` for any other code.
fn start_code(code: &[u8], name: u32, class: u32) -> Option<Vec<u8>> {
    let mut from = Reader { bytes: code, at: 0 };
    let mut out = Vec::with_capacity(code.len() + 4);
    let (mut found, mut made, mut kept) = (0, 0, 0);
    while from.at < code.len() {
        let instruction = from.u8()?;
        out.push(instruction);
        let operand = match instruction {
            GET_LOCAL_0 | PUSH_SCOPE | POP_SCOPE | RETURN_VOID => continue,
            GET_LEX => from.u30()?,
            FIND_PROPERTY_STRICT => {
                from.u30()?;
                found += 1;
                name
            }
            NEW_CLASS => {
                from.u30()?;
                made += 1;
                class
            }
            INIT_PROPERTY => {
                from.u30()?;
                kept += 1;
                name
            }
            _ => return None,
        };
        put(&mut out, operand);
    }
    ((found, made, kept) == (1, 1, 1)).then_some(out)
}

/// `script` (a script block, from its version on) with a copy of the class
/// `like` for each of `names`, in its package. `None` when the script cannot
/// be read, a name is taken, or the class is more than an empty one: it has
/// members, interfaces, or a start of its own.
pub(super) fn with_copies(script: &[u8], like: &[u8], names: &[Vec<u8>]) -> Option<Vec<u8>> {
    let mut from = Reader { bytes: script, at: 4 };
    table(&mut from, constants, |from| from.u30())?;
    table(&mut from, constants, |from| from.u30())?;
    table(&mut from, constants, |from| from.take(8).map(drop))?;
    let (strings, texts) = table(&mut from, constants, |from| {
        let len = usize::try_from(from.u30()?).ok()?;
        Some(from.take(len)?.to_vec())
    })?;
    table(&mut from, constants, |from| Some((from.u8()?, from.u30()?)))?;
    table(&mut from, constants, |from| {
        let count = from.u30()?;
        from.skip_u30s(count)
    })?;
    // Of each name, the package and the text when it is a plain one.
    let (multinames, qualified) = table(&mut from, constants, |from| {
        let kind = from.u8()?;
        if QNAME.contains(&kind) {
            return Some(Some((kind, from.u30()?, from.u30()?)));
        }
        if MULTINAME.contains(&kind) {
            from.skip_u30s(2)?;
        } else if RUNTIME_QNAME.contains(&kind) || MULTINAME_LATE.contains(&kind) {
            from.u30()?;
        } else if kind == TYPE_NAME {
            from.u30()?;
            let count = from.u30()?;
            from.skip_u30s(count)?;
        } else if !RUNTIME_LATE.contains(&kind) {
            return None;
        }
        Some(None)
    })?;
    let (methods, signatures) = table(&mut from, |count| count, |from| {
        let (signature, ()) = from.span(|from| {
            let parameters = from.u30()?;
            from.skip_u30s(parameters.checked_add(2)?)?;
            let flags = from.u8()?;
            if flags & HAS_OPTIONAL != 0 {
                for _ in 0..from.u30()? {
                    from.u30()?;
                    from.u8()?;
                }
            }
            if flags & HAS_PARAM_NAMES != 0 {
                from.skip_u30s(parameters)?;
            }
            Some(())
        })?;
        Some(signature.to_vec())
    })?;
    table(&mut from, |count| count, |from| {
        from.u30()?;
        let items = from.u30()?;
        from.skip_u30s(items.checked_mul(2)?)
    })?;
    let (instances, classes) = table(&mut from, |count| count, instance)?;
    let statics: Vec<(u32, usize)> = (0..instances.count)
        .map(|_| Some((from.u30()?, traits(&mut from)?.len())))
        .collect::<Option<_>>()?;
    let statics_end = from.at;
    let (scripts, starts) =
        table(&mut from, |count| count, |from| Some((from.u30()?, traits(from)?)))?;
    let (bodies, codes) = table(&mut from, |count| count, |from| {
        let method = from.u30()?;
        let (sizes, ()) = from.span(|from| from.skip_u30s(4))?;
        let len = usize::try_from(from.u30()?).ok()?;
        let code = from.take(len)?;
        let handlers = from.u30()?;
        from.skip_u30s(handlers.checked_mul(5)?)?;
        let plain = traits(from)?.is_empty() && handlers == 0;
        Some(Body { method, sizes: sizes.to_vec(), code: code.to_vec(), plain })
    })?;
    if from.at != script.len() {
        return None;
    }

    // Entry 0 of a constant table is implied, so entry 1 is the first here.
    let named = |index: u32| -> Option<(u8, u32, u32)> {
        *qualified.get(usize::try_from(index).ok()?.checked_sub(1)?)?
    };
    let text_of = |index: u32| -> Option<&[u8]> {
        let (_, _, name) = named(index)?;
        Some(texts.get(usize::try_from(name).ok()?.checked_sub(1)?)?.as_slice())
    };
    let at = classes.iter().position(|class| text_of(class.name) == Some(like))?;
    let class = classes.get(at)?;
    let (kind, package, _) = named(class.name)?;
    let &(static_start, static_traits) = statics.get(at)?;
    if class.traits + static_traits > 0 || class.interfaces > 0 {
        return None;
    }
    let class_number = u32::try_from(at).ok()?;
    let (script_start, slot) = starts.iter().find_map(|(start, own)| match own.as_slice() {
        [one] if one.kind == TRAIT_CLASS && one.index == class_number && one.name == class.name => {
            Some((*start, one.slot))
        }
        _ => None,
    })?;
    let taken = |name: &[u8]| classes.iter().any(|class| text_of(class.name) == Some(name));
    if names.iter().any(|name| taken(name)) {
        return None;
    }
    let body = |method: u32| codes.iter().find(|body| body.method == method && body.plain);
    let own_bodies = [body(static_start)?, body(class.start)?, body(script_start)?];

    let mut new = New::default();
    for (n, name) in (0u32..).zip(names) {
        put(&mut new.strings, u32::try_from(name.len()).ok()?);
        new.strings.extend(name);
        let string = strings.count.checked_add(n)?;
        new.multinames.push(kind);
        put(&mut new.multinames, package);
        put(&mut new.multinames, string);
        let own_name = multinames.count.checked_add(n)?;
        let own_class = instances.count.checked_add(n)?;
        let mut method = methods.count.checked_add(n.checked_mul(3)?)?;
        let mut own_starts = [0; 3];
        for (body, own) in own_bodies.into_iter().zip(&mut own_starts) {
            *own = method;
            new.methods.extend(signatures.get(usize::try_from(body.method).ok()?)?);
            let code = if body.method == script_start {
                start_code(&body.code, own_name, own_class)?
            } else {
                body.code.clone()
            };
            put(&mut new.bodies, method);
            new.bodies.extend(&body.sizes);
            put(&mut new.bodies, u32::try_from(code.len()).ok()?);
            new.bodies.extend(code);
            // No handlers, no traits.
            new.bodies.extend([0, 0]);
            method += 1;
        }
        let [own_static, own_start, own_script] = own_starts;
        put(&mut new.instances, own_name);
        put(&mut new.instances, class.base);
        // Nothing in the class is protected, so it needs no namespace for it.
        new.instances.push(class.flags & !PROTECTED_NAMESPACE);
        put(&mut new.instances, 0);
        put(&mut new.instances, own_start);
        put(&mut new.instances, 0);
        put(&mut new.classes, own_static);
        put(&mut new.classes, 0);
        put(&mut new.scripts, own_script);
        put(&mut new.scripts, 1);
        put(&mut new.scripts, own_name);
        new.scripts.push(TRAIT_CLASS);
        put(&mut new.scripts, slot);
        put(&mut new.scripts, own_class);
    }

    let added = u32::try_from(names.len()).ok()?;
    let mut out = Splice { from: script, out: Vec::with_capacity(script.len() + 128 * names.len()), copied: 0 };
    out.grow(strings, strings.end, added, &new.strings)?;
    out.grow(multinames, multinames.end, added, &new.multinames)?;
    out.grow(methods, methods.end, 3 * added, &new.methods)?;
    out.grow(instances, instances.end, added, &new.instances)?;
    // The classes' static halves have no count of their own.
    out.copy_to(statics_end)?;
    out.out.extend(&new.classes);
    // First, since the last script is the one a movie may start by itself.
    out.grow(scripts, scripts.first, added, &new.scripts)?;
    out.grow(bodies, bodies.end, 3 * added, &new.bodies)?;
    out.copy_to(script.len())?;
    Some(out.out)
}

/// What the copies add to each table.
#[derive(Default)]
struct New {
    strings: Vec<u8>,
    multinames: Vec<u8>,
    methods: Vec<u8>,
    instances: Vec<u8>,
    classes: Vec<u8>,
    scripts: Vec<u8>,
    bodies: Vec<u8>,
}
