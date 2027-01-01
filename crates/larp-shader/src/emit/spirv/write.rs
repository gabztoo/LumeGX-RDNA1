//! A shaped module's words.

use std::collections::{BTreeMap, BTreeSet};

use super::*;

/// An id of the SPIR-V module.
pub(crate) type Id = u32;

/// SPIR-V 1.6, Vulkan 1.3's.
const VERSION: u32 = 0x0001_0600;

/// The instructions used here, by their numbers in the specification.
#[allow(missing_docs)]
pub(crate) mod op {
    pub const UNDEF: u32 = 1;
    pub const EXTENSION: u32 = 10;
    pub const EXT_INST_IMPORT: u32 = 11;
    pub const EXT_INST: u32 = 12;
    pub const MEMORY_MODEL: u32 = 14;
    pub const ENTRY_POINT: u32 = 15;
    pub const EXECUTION_MODE: u32 = 16;
    pub const CAPABILITY: u32 = 17;
    pub const TYPE_VOID: u32 = 19;
    pub const TYPE_BOOL: u32 = 20;
    pub const TYPE_INT: u32 = 21;
    pub const TYPE_FLOAT: u32 = 22;
    pub const TYPE_VECTOR: u32 = 23;
    pub const TYPE_ARRAY: u32 = 28;
    pub const TYPE_STRUCT: u32 = 30;
    pub const TYPE_POINTER: u32 = 32;
    pub const TYPE_FUNCTION: u32 = 33;
    pub const TRUE: u32 = 41;
    pub const FALSE: u32 = 42;
    pub const CONSTANT: u32 = 43;
    pub const CONSTANT_COMPOSITE: u32 = 44;
    pub const CONSTANT_NULL: u32 = 46;
    pub const SPEC_CONSTANT: u32 = 50;
    pub const FUNCTION: u32 = 54;
    pub const FUNCTION_END: u32 = 56;
    pub const VARIABLE: u32 = 59;
    pub const LOAD: u32 = 61;
    pub const STORE: u32 = 62;
    pub const ACCESS_CHAIN: u32 = 65;
    pub const DECORATE: u32 = 71;
    pub const MEMBER_DECORATE: u32 = 72;
    pub const COMPOSITE_CONSTRUCT: u32 = 80;
    pub const COMPOSITE_EXTRACT: u32 = 81;
    pub const COPY: u32 = 83;
    pub const F_TO_U: u32 = 109;
    pub const F_TO_S: u32 = 110;
    pub const S_TO_F: u32 = 111;
    pub const U_TO_F: u32 = 112;
    pub const U_CONVERT: u32 = 113;
    pub const S_CONVERT: u32 = 114;
    pub const F_CONVERT: u32 = 115;
    pub const BITCAST: u32 = 124;
    pub const I_ADD: u32 = 128;
    pub const F_ADD: u32 = 129;
    pub const I_SUB: u32 = 130;
    pub const F_SUB: u32 = 131;
    pub const I_MUL: u32 = 132;
    pub const F_MUL: u32 = 133;
    pub const U_DIV: u32 = 134;
    pub const S_DIV: u32 = 135;
    pub const F_DIV: u32 = 136;
    pub const U_MOD: u32 = 137;
    pub const LOGICAL_EQUAL: u32 = 164;
    pub const LOGICAL_NOT_EQUAL: u32 = 165;
    pub const LOGICAL_OR: u32 = 166;
    pub const LOGICAL_AND: u32 = 167;
    pub const SELECT: u32 = 169;
    pub const I_EQUAL: u32 = 170;
    pub const I_NOT_EQUAL: u32 = 171;
    pub const U_GREATER: u32 = 172;
    pub const S_GREATER: u32 = 173;
    pub const U_GREATER_EQUAL: u32 = 174;
    pub const S_GREATER_EQUAL: u32 = 175;
    pub const U_LESS: u32 = 176;
    pub const S_LESS: u32 = 177;
    pub const U_LESS_EQUAL: u32 = 178;
    pub const S_LESS_EQUAL: u32 = 179;
    /// The float compares: each ordered one is followed by the one that holds for NaNs too.
    pub const F_EQUAL: u32 = 180;
    pub const F_NOT_EQUAL: u32 = 182;
    pub const F_LESS: u32 = 184;
    pub const F_GREATER: u32 = 186;
    pub const F_LESS_EQUAL: u32 = 188;
    pub const F_GREATER_EQUAL: u32 = 190;
    pub const IS_NAN: u32 = 156;
    pub const IS_INF: u32 = 157;
    pub const SHIFT_RIGHT: u32 = 194;
    pub const SHIFT_RIGHT_SIGNED: u32 = 195;
    pub const SHIFT_LEFT: u32 = 196;
    pub const OR: u32 = 197;
    pub const XOR: u32 = 198;
    pub const AND: u32 = 199;
    pub const BIT_REVERSE: u32 = 204;
    pub const BIT_COUNT: u32 = 205;
    pub const DPDX_FINE: u32 = 210;
    pub const DPDY_FINE: u32 = 211;
    pub const DPDX_COARSE: u32 = 213;
    pub const DPDY_COARSE: u32 = 214;
    pub const CONTROL_BARRIER: u32 = 224;
    pub const MEMORY_BARRIER: u32 = 225;
    pub const ATOMIC_EXCHANGE: u32 = 229;
    pub const ATOMIC_COMPARE_EXCHANGE: u32 = 230;
    pub const ATOMIC_ADD: u32 = 234;
    pub const ATOMIC_SUB: u32 = 235;
    pub const ATOMIC_S_MIN: u32 = 236;
    pub const ATOMIC_U_MIN: u32 = 237;
    pub const ATOMIC_S_MAX: u32 = 238;
    pub const ATOMIC_U_MAX: u32 = 239;
    pub const ATOMIC_AND: u32 = 240;
    pub const ATOMIC_OR: u32 = 241;
    pub const ATOMIC_XOR: u32 = 242;
    pub const PHI: u32 = 245;
    pub const LOOP_MERGE: u32 = 246;
    pub const SELECTION_MERGE: u32 = 247;
    pub const LABEL: u32 = 248;
    pub const BRANCH: u32 = 249;
    pub const BRANCH_CONDITIONAL: u32 = 250;
    pub const RETURN: u32 = 253;
    pub const UNREACHABLE: u32 = 255;
    pub const WAVE_ELECT: u32 = 333;
    pub const WAVE_ALL: u32 = 334;
    pub const WAVE_ANY: u32 = 335;
    pub const WAVE_BROADCAST: u32 = 337;
    pub const WAVE_BROADCAST_FIRST: u32 = 338;
    pub const WAVE_BALLOT: u32 = 339;
    pub const WAVE_BALLOT_BIT_COUNT: u32 = 342;
    pub const WAVE_SHUFFLE: u32 = 345;
    pub const WAVE_I_ADD: u32 = 349;
    pub const WAVE_F_ADD: u32 = 350;
    pub const WAVE_I_MUL: u32 = 351;
    pub const WAVE_F_MUL: u32 = 352;
    pub const WAVE_S_MIN: u32 = 353;
    pub const WAVE_U_MIN: u32 = 354;
    pub const WAVE_F_MIN: u32 = 355;
    pub const WAVE_S_MAX: u32 = 356;
    pub const WAVE_U_MAX: u32 = 357;
    pub const WAVE_F_MAX: u32 = 358;
    pub const WAVE_AND: u32 = 359;
    pub const WAVE_OR: u32 = 360;
    pub const WAVE_XOR: u32 = 361;
    pub const QUAD_BROADCAST: u32 = 365;
    pub const QUAD_SWAP: u32 = 366;
    pub const DEMOTE: u32 = 5380;
    pub const IS_HELPER: u32 = 5381;
}

/// `GLSL.std.450`'s instructions.
mod ext {
    pub const ROUND_EVEN: u32 = 2;
    pub const TRUNC: u32 = 3;
    pub const F_ABS: u32 = 4;
    pub const FLOOR: u32 = 8;
    pub const CEIL: u32 = 9;
    pub const FRACT: u32 = 10;
    pub const SIN: u32 = 13;
    pub const COS: u32 = 14;
    pub const TAN: u32 = 15;
    pub const ASIN: u32 = 16;
    pub const ACOS: u32 = 17;
    pub const ATAN: u32 = 18;
    pub const SINH: u32 = 19;
    pub const COSH: u32 = 20;
    pub const TANH: u32 = 21;
    pub const EXP2: u32 = 29;
    pub const LOG2: u32 = 30;
    pub const SQRT: u32 = 31;
    pub const INVERSE_SQRT: u32 = 32;
    pub const U_MIN: u32 = 38;
    pub const S_MIN: u32 = 39;
    pub const U_MAX: u32 = 41;
    pub const S_MAX: u32 = 42;
    pub const FMA: u32 = 50;
    pub const PACK_DOUBLE: u32 = 59;
    pub const PACK_HALF: u32 = 58;
    pub const UNPACK_HALF: u32 = 62;
    pub const UNPACK_DOUBLE: u32 = 65;
    pub const FIND_LSB: u32 = 73;
    pub const FIND_S_MSB: u32 = 74;
    pub const FIND_U_MSB: u32 = 75;
    /// The other operand where one is NaN, as DXIL's.
    pub const N_MIN: u32 = 79;
    pub const N_MAX: u32 = 80;
    pub const N_CLAMP: u32 = 81;
}

pub(crate) mod cap {
    pub const SHADER: u32 = 1;
    pub const GEOMETRY: u32 = 2;
    pub const FLOAT16: u32 = 9;
    pub const FLOAT64: u32 = 10;
    pub const INT64: u32 = 11;
    pub const INT64_ATOMICS: u32 = 12;
    pub const INT16: u32 = 22;
    pub const CLIP_DISTANCE: u32 = 32;
    pub const CULL_DISTANCE: u32 = 33;
    pub const SAMPLE_RATE: u32 = 35;
    pub const INT8: u32 = 39;
    pub const DERIVATIVE_CONTROL: u32 = 51;
    pub const WAVE: u32 = 61;
    pub const WAVE_VOTE: u32 = 62;
    pub const WAVE_ARITHMETIC: u32 = 63;
    pub const WAVE_BALLOT: u32 = 64;
    pub const WAVE_SHUFFLE: u32 = 65;
    pub const WAVE_QUAD: u32 = 68;
    pub const DRAW_PARAMETERS: u32 = 4427;
    pub const KEEP_DENORMALS: u32 = 4464;
    pub const FLUSH_DENORMALS: u32 = 4465;
    pub const KEEP_NANS: u32 = 4466;
    pub const TO_NEAREST: u32 = 4467;
    pub const STENCIL_EXPORT: u32 = 5013;
    pub const PHYSICAL: u32 = 5347;
    pub const DEMOTE: u32 = 5379;
}

/// Storage classes.
pub(crate) mod class {
    pub const UNIFORM_CONSTANT: u32 = 0;
    pub const INPUT: u32 = 1;
    pub const OUTPUT: u32 = 3;
    pub const WORKGROUP: u32 = 4;
    pub const PRIVATE: u32 = 6;
    pub const PUSH: u32 = 9;
    pub const IMAGE: u32 = 11;
    /// Memory by its address.
    pub const PHYSICAL: u32 = 5349;
}

/// Built-in inputs.
mod built {
    pub const WORKGROUP_ID: u32 = 26;
    pub const LOCAL_ID: u32 = 27;
    pub const GLOBAL_ID: u32 = 28;
    pub const LOCAL_INDEX: u32 = 29;
    pub const WAVE_SIZE: u32 = 36;
    pub const WAVE_LANE: u32 = 41;
}

/// Scopes.
const DEVICE: u32 = 1;
const GROUP: u32 = 2;
const WAVE: u32 = 3;

fn text(s: &str) -> Vec<u32> {
    let mut bytes = s.as_bytes().to_vec();
    bytes.resize(s.len() / 4 * 4 + 4, 0);
    bytes.chunks_exact(4).map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect()
}

fn put(to: &mut Vec<u32>, op: u32, operands: &[u32]) {
    let words = operands.len() as u32 + 1;
    assert!(words <= 0xFFFF, "an instruction of {words} words");
    to.push(words << 16 | op);
    to.extend_from_slice(operands);
}

/// A module being written: what [`Outside`] writes its instructions with.
pub(crate) struct Writer<'a> {
    m: &'a Module,
    stage: Stage,
    next: Id,
    capabilities: BTreeSet<u32>,
    extensions: BTreeSet<&'static str>,
    /// `GLSL.std.450`.
    glsl: Id,
    /// Other sets of instructions, by name.
    imports: BTreeMap<&'static str, Id>,
    /// The entry point.
    main: Id,
    modes: Vec<u32>,
    decorations: Vec<u32>,
    /// Types, constants and variables, and the ids of those made by what they are.
    globals: Vec<u32>,
    made: FxHashMap<Vec<u32>, Id>,
    /// Variables, which the entry point names.
    interface: Vec<Id>,
    inputs: BTreeMap<u32, Id>,
    variables: FxHashMap<u32, Id>,
    insts: Vec<Id>,
    code: Vec<u32>,
}

impl Module {
    pub(crate) fn is_undef(&self, v: V) -> bool {
        matches!(v, V::Const(c) if matches!(self.consts[c as usize].1, Const::Undef))
    }

    /// The operands of every call of the card's function `number` that is made.
    pub(crate) fn calls_of(&self, number: u32) -> Vec<&[V]> {
        let reached = self.reached();
        let all = self.blocks.iter().zip(reached).filter(|b| b.1).flat_map(|b| &b.0.body);
        all.filter_map(|&i| match &self.insts[i as usize].op {
            Op::Call(_, args) if args.first().and_then(|&a| self.int_value(a)) == Some(i64::from(number)) => Some(&args[1..]),
            _ => None,
        })
        .collect()
    }

    /// Number `k` of the constants in the constant `v`.
    pub(super) fn field(&self, v: V, k: usize) -> Option<u32> {
        let V::Const(c) = v else { return None };
        let Const::Aggregate(all) = &self.consts[c as usize].1 else { return None };
        match self.consts[*all.get(k)? as usize].1 {
            Const::Int(n) => Some(n as u32),
            _ => None,
        }
    }

    /// The module as SPIR-V, its graph written anew on the way ([`Module::shape`]). What `outside` is for is asked of it.
    pub(crate) fn spirv(&mut self, options: &Options, outside: &mut dyn Outside) -> Result<Vec<u32>, Refused> {
        let shape = self.shape()?;
        self.write_spirv(&shape, options, outside)
    }

    pub(super) fn write_spirv(&self, shape: &Shape, options: &Options, outside: &mut dyn Outside) -> Result<Vec<u32>, Refused> {
        let mut w = Writer {
            m: self,
            stage: options.stage,
            next: 1,
            capabilities: BTreeSet::from([cap::SHADER]),
            extensions: BTreeSet::new(),
            glsl: 0,
            imports: BTreeMap::new(),
            main: 0,
            modes: Vec::new(),
            decorations: Vec::new(),
            globals: Vec::new(),
            made: FxHashMap::default(),
            interface: Vec::new(),
            inputs: BTreeMap::new(),
            variables: FxHashMap::default(),
            insts: vec![0; self.insts.len()],
            code: Vec::new(),
        };
        w.glsl = w.id();
        let main = w.id();
        w.main = main;
        w.options(options);
        let void = w.global(op::TYPE_VOID, 0, &[]);
        let function = w.global(op::TYPE_FUNCTION, 0, &[void]);
        put(&mut w.code, op::FUNCTION, &[void, main, 0, function]);

        // A block that kills lanes is written as more than one: phis name the last of them.
        let labels: Vec<Id> = self.blocks.iter().map(|_| w.id()).collect();
        let mut last = labels.clone();
        for &b in &shape.order {
            if !shape.dead[b] && self.blocks[b].body.iter().any(|&i| self.kills(i)) {
                last[b] = w.id();
            }
        }
        for &b in &shape.order {
            let block = &self.blocks[b];
            put(&mut w.code, op::LABEL, &[labels[b]]);
            if shape.dead[b] {
                put(&mut w.code, op::UNREACHABLE, &[]);
                continue;
            }
            for &i in &block.phis {
                let inst = &self.insts[i as usize];
                let Op::Phi(edges) = &inst.op else { return Err(Refused::Lost { block: b }) };
                let mut operands = vec![w.ty(inst.ty)?, w.result(i)];
                for &(v, from) in edges {
                    operands.extend([w.value(v)?, last[from]]);
                }
                put(&mut w.code, op::PHI, &operands);
            }
            let mut kills = block.body.iter().filter(|&&i| self.kills(i)).count();
            for &i in &block.body {
                if self.kills(i) {
                    kills -= 1;
                    let after = if kills == 0 { last[b] } else { w.id() };
                    w.kill(i, after)?;
                } else {
                    w.instruction(i, outside)?;
                }
            }
            match shape.merges[b] {
                Merge::None => {}
                Merge::Selection(m) => put(&mut w.code, op::SELECTION_MERGE, &[labels[m], 0]),
                Merge::Loop { merge, next } => put(&mut w.code, op::LOOP_MERGE, &[labels[merge], labels[next], 0]),
            }
            match block.term.ok_or(Refused::Open { block: b })? {
                Term::Ret => put(&mut w.code, op::RETURN, &[]),
                Term::Br(t) => put(&mut w.code, op::BRANCH, &[labels[t]]),
                Term::CondBr(c, t, f) => {
                    let c = w.value(c)?;
                    put(&mut w.code, op::BRANCH_CONDITIONAL, &[c, labels[t], labels[f]]);
                }
            }
        }
        put(&mut w.code, op::FUNCTION_END, &[]);
        Ok(w.finish())
    }

    /// Whether instruction `i` is a kill that some lane may take.
    fn kills(&self, i: u32) -> bool {
        match &self.insts[i as usize].op {
            Op::Call(f, args) => {
                self.funcs[*f as usize].name.starts_with("dx.op.discard") && self.int_value(args[1]) != Some(0)
            }
            _ => false,
        }
    }
}

impl<'a> Writer<'a> {
    pub fn module(&self) -> &'a Module {
        self.m
    }

    pub fn id(&mut self) -> Id {
        self.next += 1;
        self.next - 1
    }

    pub fn capability(&mut self, c: u32) {
        self.capabilities.insert(c);
    }

    pub fn extension(&mut self, name: &'static str) {
        self.extensions.insert(name);
    }

    /// The number of the set of instructions `name`.
    pub fn import(&mut self, name: &'static str) -> Id {
        if let Some(&id) = self.imports.get(name) {
            return id;
        }
        let id = self.id();
        self.imports.insert(name, id);
        id
    }

    /// How the program runs: an execution mode and its operands.
    pub fn mode(&mut self, all: &[u32]) {
        let mut operands = vec![self.main];
        operands.extend_from_slice(all);
        put(&mut self.modes, op::EXECUTION_MODE, &operands);
    }

    pub fn decorate(&mut self, operands: &[u32]) {
        put(&mut self.decorations, op::DECORATE, operands);
    }

    /// The type or constant made by `op` of `operands`: always the same id. `ty` is a constant's type, 0 for a type.
    pub fn global(&mut self, op: u32, ty: Id, operands: &[u32]) -> Id {
        let mut key = vec![op, ty];
        key.extend_from_slice(operands);
        if let Some(&id) = self.made.get(&key) {
            return id;
        }
        let id = self.id();
        let mut all = if ty == 0 { vec![id] } else { vec![ty, id] };
        all.extend_from_slice(operands);
        put(&mut self.globals, op, &all);
        self.made.insert(key, id);
        id
    }

    pub fn boolean(&mut self) -> Id {
        self.global(op::TYPE_BOOL, 0, &[])
    }

    pub fn int(&mut self, bits: u32) -> Id {
        match bits {
            8 => self.capability(cap::INT8),
            16 => self.capability(cap::INT16),
            64 => self.capability(cap::INT64),
            _ => {}
        }
        self.global(op::TYPE_INT, 0, &[bits, 0])
    }

    pub fn float(&mut self, bits: u32) -> Id {
        match bits {
            16 => self.capability(cap::FLOAT16),
            64 => self.capability(cap::FLOAT64),
            _ => {}
        }
        self.global(op::TYPE_FLOAT, 0, &[bits])
    }

    pub fn vector(&mut self, of: Id, n: u32) -> Id {
        self.global(op::TYPE_VECTOR, 0, &[of, n])
    }

    /// The type `t`: numbers and booleans.
    pub fn ty(&mut self, t: Ty) -> Result<Id, Refused> {
        Ok(match self.m.types[t.0 as usize] {
            TypeDef::Int(1) => self.boolean(),
            TypeDef::Int(bits) => self.int(bits),
            TypeDef::Half => self.float(16),
            TypeDef::Float => self.float(32),
            TypeDef::Double => self.float(64),
            ref t => return Err(Refused::None(format!("a value of type {t:?}"))),
        })
    }

    /// A 32-bit constant.
    pub fn number(&mut self, v: u32) -> Id {
        let ty = self.int(32);
        self.global(op::CONSTANT, ty, &[v])
    }

    /// The number `v` as a constant of type `t`: an integer's, or a float's by its bits.
    pub fn constant_of(&mut self, t: Ty, v: u64) -> Result<Id, Refused> {
        let ty = self.ty(t)?;
        let bits = self.bits(t);
        Ok(match bits {
            1 => self.global(if v & 1 != 0 { op::TRUE } else { op::FALSE }, ty, &[]),
            64 => self.global(op::CONSTANT, ty, &[v as u32, (v >> 32) as u32]),
            32 => self.global(op::CONSTANT, ty, &[v as u32]),
            _ => self.global(op::CONSTANT, ty, &[v as u32 & ((1 << bits) - 1)]),
        })
    }

    fn bits(&self, t: Ty) -> u32 {
        match self.m.types[t.0 as usize] {
            TypeDef::Int(bits) => bits,
            TypeDef::Half => 16,
            TypeDef::Double => 64,
            _ => 32,
        }
    }

    fn is_bool(&self, t: Ty) -> bool {
        self.m.types[t.0 as usize] == TypeDef::Int(1)
    }

    fn is_float(&self, t: Ty) -> bool {
        matches!(self.m.types[t.0 as usize], TypeDef::Half | TypeDef::Float | TypeDef::Double)
    }

    /// The id of a value the module's instructions read.
    pub fn value(&mut self, v: V) -> Result<Id, Refused> {
        match v {
            V::Inst(i) => Ok(self.result(i)),
            V::Const(c) => self.constant(c),
            V::Global(g) => self.variable(g),
            V::Func(_) => Err(Refused::None("a function as a value".into())),
        }
    }

    fn constant(&mut self, c: u32) -> Result<Id, Refused> {
        let (t, c) = &self.m.consts[c as usize];
        match c {
            Const::Int(v) => self.constant_of(*t, *v as u64),
            Const::Float(v) => self.constant_of(*t, u64::from(*v)),
            Const::Undef => {
                let ty = self.ty(*t)?;
                Ok(self.global(op::UNDEF, ty, &[]))
            }
            Const::Aggregate(all) => {
                let TypeDef::Array(n, of) = self.m.types[t.0 as usize] else {
                    return Err(Refused::None("a constant struct".into()));
                };
                let ty = self.array(n, of)?;
                let all = all.iter().map(|&c| self.constant(c)).collect::<Result<Vec<_>, _>>()?;
                Ok(self.global(op::CONSTANT_COMPOSITE, ty, &all))
            }
        }
    }

    fn array(&mut self, n: u32, of: Ty) -> Result<Id, Refused> {
        let (of, n) = (self.ty(of)?, self.number(n.max(1)));
        Ok(self.global(op::TYPE_ARRAY, 0, &[of, n]))
    }

    fn result(&mut self, i: u32) -> Id {
        if self.insts[i as usize] == 0 {
            self.insts[i as usize] = self.id();
        }
        self.insts[i as usize]
    }

    /// A variable of the module: group memory, or a table of constants.
    fn variable(&mut self, g: u32) -> Result<Id, Refused> {
        if let Some(&id) = self.variables.get(&g) {
            return Ok(id);
        }
        let global = &self.m.globals[g as usize];
        let TypeDef::Array(n, of) = self.m.types[global.ty.0 as usize] else {
            return Err(Refused::None("a variable that is no array".into()));
        };
        let ty = self.array(n, of)?;
        let id = match (global.space, global.init) {
            (3, None) => self.new_variable(ty, class::WORKGROUP, None),
            (0, Some(init)) => {
                let init = self.constant(init)?;
                self.new_variable(ty, class::PRIVATE, Some(init))
            }
            _ => return Err(Refused::None(format!("a variable in address space {}", global.space))),
        };
        self.variables.insert(g, id);
        Ok(id)
    }

    /// A variable that holds a `ty` in storage class `class`.
    pub fn new_variable(&mut self, ty: Id, class: u32, init: Option<Id>) -> Id {
        let ptr = self.global(op::TYPE_POINTER, 0, &[class, ty]);
        let id = self.id();
        let mut all = vec![ptr, id, class];
        all.extend(init);
        put(&mut self.globals, op::VARIABLE, &all);
        self.interface.push(id);
        id
    }

    /// The module points at memory by its address.
    pub fn physical(&mut self) {
        self.capability(cap::PHYSICAL);
    }

    /// A structure of one member of type `of`, at its start, each time a new one; `said`: decorations of the member.
    pub fn block(&mut self, of: Id, said: &[u32]) -> Id {
        const BLOCK: u32 = 2;
        const OFFSET: u32 = 35;
        let id = self.id();
        put(&mut self.globals, op::TYPE_STRUCT, &[id, of]);
        self.decorate(&[id, BLOCK]);
        put(&mut self.decorations, op::MEMBER_DECORATE, &[id, 0, OFFSET, 0]);
        for &d in said {
            put(&mut self.decorations, op::MEMBER_DECORATE, &[id, 0, d]);
        }
        id
    }

    /// An array of `n` dwords as memory has it.
    pub fn words(&mut self, n: u32) -> Id {
        const ARRAY_STRIDE: u32 = 6;
        let (of, n, id) = (self.int(32), self.number(n), self.id());
        put(&mut self.globals, op::TYPE_ARRAY, &[id, of, n]);
        self.decorate(&[id, ARRAY_STRIDE, 4]);
        id
    }

    /// A 32-bit constant the pipeline may set, else `v`.
    pub fn set_later(&mut self, v: u32) -> Id {
        let (ty, id) = (self.int(32), self.id());
        put(&mut self.globals, op::SPEC_CONSTANT, &[ty, id, v]);
        id
    }

    /// An instruction without a result.
    pub fn effect(&mut self, op: u32, operands: &[u32]) {
        put(&mut self.code, op, operands);
    }

    /// One whose result has the id `to`.
    pub fn write(&mut self, op: u32, ty: Id, to: Id, operands: &[u32]) {
        let mut all = vec![ty, to];
        all.extend_from_slice(operands);
        put(&mut self.code, op, &all);
    }

    /// One with a new id for its result.
    pub fn make(&mut self, op: u32, ty: Id, operands: &[u32]) -> Id {
        let id = self.id();
        self.write(op, ty, id, operands);
        id
    }

    fn glsl(&mut self, op: u32, ty: Id, to: Id, operands: &[u32]) {
        let mut all = vec![self.glsl, op];
        all.extend_from_slice(operands);
        self.write(op::EXT_INST, ty, to, &all);
    }

    /// Two 32-bit floats as the 16-bit halves of a word.
    pub fn halves(&mut self, low: Id, high: Id) -> Id {
        let (u, f) = (self.int(32), self.float(32));
        let (two, word) = (self.vector(f, 2), self.id());
        let both = self.make(op::COMPOSITE_CONSTRUCT, two, &[low, high]);
        self.glsl(ext::PACK_HALF, u, word, &[both]);
        word
    }

    /// The value of a built-in input: of a vector, component `part`.
    fn input(&mut self, built: u32, part: Option<Id>, to: Id) {
        let u = self.int(32);
        let var = match self.inputs.get(&built) {
            Some(&var) => var,
            None => {
                let ty = if part.is_some() { self.vector(u, 3) } else { u };
                let var = self.new_variable(ty, class::INPUT, None);
                const BUILT_IN: u32 = 11;
                const FLAT: u32 = 14;
                self.decorate(&[var, BUILT_IN, built]);
                if self.stage == Stage::Pixel {
                    self.decorate(&[var, FLAT]);
                }
                self.inputs.insert(built, var);
                var
            }
        };
        let from = match part {
            Some(part) => {
                let ptr = self.global(op::TYPE_POINTER, 0, &[class::INPUT, u]);
                self.make(op::ACCESS_CHAIN, ptr, &[var, part])
            }
            None => var,
        };
        self.write(op::LOAD, u, to, &[from]);
    }

    fn instruction(&mut self, i: u32, outside: &mut dyn Outside) -> Result<(), Refused> {
        let m = self.m;
        let inst = &m.insts[i as usize];
        match &inst.op {
            Op::Call(f, args) => return self.call(i, *f, args, outside),
            Op::Store(p, v) => {
                self.pointee(*p)?;
                let (p, v) = (self.value(*p)?, self.value(*v)?);
                self.effect(op::STORE, &[p, v]);
                return Ok(());
            }
            Op::Gep(_, p, at) => {
                let TypeDef::Ptr(of, _) = m.types[inst.ty.0 as usize] else { unreachable!() };
                let V::Global(g) = *p else { return Err(Refused::None("a pointer into a pointer".into())) };
                let class = if m.globals[g as usize].space == 3 { class::WORKGROUP } else { class::PRIVATE };
                let of = self.ty(of)?;
                let ty = self.global(op::TYPE_POINTER, 0, &[class, of]);
                // (The first index is over the variable itself: 0.)
                let mut all = vec![self.value(*p)?];
                for &v in &at[1..] {
                    all.push(self.value(v)?);
                }
                let to = self.result(i);
                self.write(op::ACCESS_CHAIN, ty, to, &all);
                return Ok(());
            }
            Op::CmpXchg(p, expected, new) => {
                let ty = self.ty(m.type_of(*new))?;
                self.group_only(*p)?;
                let (group, none) = (self.number(GROUP), self.number(0));
                let all = [self.value(*p)?, group, none, none, self.value(*new)?, self.value(*expected)?];
                let to = self.result(i);
                self.write(op::ATOMIC_COMPARE_EXCHANGE, ty, to, &all);
                return Ok(());
            }
            _ => {}
        }
        let to = self.result(i);
        let ty = self.ty(inst.ty)?;
        match &inst.op {
            Op::Bin(b, x, y) => self.binary(*b, inst.ty, to, *x, *y),
            Op::Cast(c, v) => self.cast(*c, *v, inst.ty, to),
            Op::Cmp(p, x, y) => self.compare(*p, *x, *y, to),
            Op::Select(c, x, y) => {
                let all = [self.value(*c)?, self.value(*x)?, self.value(*y)?];
                self.write(op::SELECT, ty, to, &all);
                Ok(())
            }
            Op::Extract(from, k) => {
                let all = [self.value(*from)?, *k];
                match from {
                    // (Its result is the old value itself.)
                    V::Inst(f) if matches!(m.insts[*f as usize].op, Op::CmpXchg(..)) => match k {
                        0 => self.write(op::COPY, ty, to, &all[..1]),
                        _ => return Err(Refused::None("whether an exchange was made".into())),
                    },
                    _ => self.write(op::COMPOSITE_EXTRACT, ty, to, &all),
                }
                Ok(())
            }
            Op::Load(p) => {
                self.pointee(*p)?;
                let p = self.value(*p)?;
                self.write(op::LOAD, ty, to, &[p]);
                Ok(())
            }
            Op::AtomicRmw(kind, p, v) => {
                self.group_only(*p)?;
                if self.bits(inst.ty) == 64 {
                    self.capability(cap::INT64_ATOMICS);
                }
                let op = match kind {
                    Rmw::Xchg => op::ATOMIC_EXCHANGE,
                    Rmw::Add => op::ATOMIC_ADD,
                    Rmw::Sub => op::ATOMIC_SUB,
                    Rmw::And => op::ATOMIC_AND,
                    Rmw::Or => op::ATOMIC_OR,
                    Rmw::Xor => op::ATOMIC_XOR,
                    Rmw::Max => op::ATOMIC_S_MAX,
                    Rmw::Min => op::ATOMIC_S_MIN,
                    Rmw::UMax => op::ATOMIC_U_MAX,
                    Rmw::UMin => op::ATOMIC_U_MIN,
                };
                // No order for other memory: the module's barriers give that, as for DXIL's.
                let (group, none) = (self.number(GROUP), self.number(0));
                let all = [self.value(*p)?, group, none, self.value(*v)?];
                self.write(op, ty, to, &all);
                Ok(())
            }
            _ => Err(Refused::None(format!("{:?}", inst.op))),
        }
    }

    /// The variable a pointer leads into.
    fn pointee(&self, p: V) -> Result<&'a Global, Refused> {
        let base = match p {
            V::Inst(i) => match self.m.insts[i as usize].op {
                Op::Gep(_, base, _) => base,
                _ => p,
            },
            _ => p,
        };
        match base {
            V::Global(g) => Ok(&self.m.globals[g as usize]),
            _ => Err(Refused::None("a pointer that is no variable's".into())),
        }
    }

    fn group_only(&self, p: V) -> Result<(), Refused> {
        match self.pointee(p)?.space {
            3 => Ok(()),
            _ => Err(Refused::None("an atomic on a table of constants".into())),
        }
    }

    fn binary(&mut self, b: Bin, t: Ty, to: Id, x: V, y: V) -> Result<(), Refused> {
        let ty = self.ty(t)?;
        let nothing = || Err(Refused::None(format!("{b:?} of this type")));
        let (left, mut right) = (self.value(x)?, self.value(y)?);
        let op = if self.is_float(t) {
            // Not to be made one with another operation: DXIL's are exact unless said otherwise.
            const NO_CONTRACTION: u32 = 42;
            self.decorate(&[to, NO_CONTRACTION]);
            match b {
                Bin::Add => op::F_ADD,
                Bin::Sub => op::F_SUB,
                Bin::Mul => op::F_MUL,
                Bin::SDiv => op::F_DIV,
                _ => return nothing(),
            }
        } else if self.is_bool(t) {
            match b {
                Bin::And | Bin::Mul => op::LOGICAL_AND,
                Bin::Or => op::LOGICAL_OR,
                Bin::Xor | Bin::Add | Bin::Sub => op::LOGICAL_NOT_EQUAL,
                _ => return nothing(),
            }
        } else {
            match b {
                Bin::Add => op::I_ADD,
                Bin::Sub => op::I_SUB,
                Bin::Mul => op::I_MUL,
                Bin::UDiv => op::U_DIV,
                Bin::SDiv => op::S_DIV,
                Bin::URem => op::U_MOD,
                Bin::And => op::AND,
                Bin::Or => op::OR,
                Bin::Xor => op::XOR,
                Bin::Shl | Bin::LShr | Bin::AShr => {
                    // DXIL takes the low bits of the distance; SPIR-V has no result past the width.
                    let most = u64::from(self.bits(t) - 1);
                    if !self.at_most(y, most) {
                        let mask = self.constant_of(t, most)?;
                        right = self.make(op::AND, ty, &[right, mask]);
                    }
                    match b {
                        Bin::Shl => op::SHIFT_LEFT,
                        Bin::LShr => op::SHIFT_RIGHT,
                        _ => op::SHIFT_RIGHT_SIGNED,
                    }
                }
            }
        };
        self.write(op, ty, to, &[left, right]);
        Ok(())
    }

    /// Whether `v` is at most `most` by how it is made.
    fn at_most(&self, v: V, most: u64) -> bool {
        let low = |v: V| self.m.int_value(v).is_some_and(|n| n as u64 <= most);
        low(v) || matches!(v, V::Inst(i) if matches!(self.m.insts[i as usize].op, Op::Bin(Bin::And, a, b) if low(a) || low(b)))
    }

    fn cast(&mut self, c: Cast, v: V, t: Ty, to: Id) -> Result<(), Refused> {
        let from = self.m.type_of(v);
        let (ty, x) = (self.ty(t)?, self.value(v)?);
        let nothing = || Err(Refused::None(format!("the cast {c:?} of these types")));
        if self.is_bool(from) {
            let one = match c {
                _ if from == t => return Ok(self.write(op::COPY, ty, to, &[x])),
                Cast::ZExt => 1,
                Cast::SExt => u64::MAX,
                Cast::UiToFp | Cast::SiToFp => match self.bits(t) {
                    16 => 0x3C00,
                    32 => 0x3F80_0000,
                    _ => 0x3FF0_0000_0000_0000,
                },
                _ => return nothing(),
            };
            let minus = if c == Cast::SiToFp { 1 << (self.bits(t) - 1) } else { 0 };
            let (one, zero) = (self.constant_of(t, one | minus)?, self.constant_of(t, 0)?);
            self.write(op::SELECT, ty, to, &[x, one, zero]);
            return Ok(());
        }
        let op = match c {
            Cast::Trunc if self.is_bool(t) => {
                let (one, zero) = (self.constant_of(from, 1)?, self.constant_of(from, 0)?);
                let wide = self.ty(from)?;
                let low = self.make(op::AND, wide, &[x, one]);
                self.write(op::I_NOT_EQUAL, ty, to, &[low, zero]);
                return Ok(());
            }
            _ if self.is_bool(t) => return nothing(),
            Cast::Trunc | Cast::ZExt => op::U_CONVERT,
            Cast::SExt => op::S_CONVERT,
            Cast::FpToUi => op::F_TO_U,
            Cast::FpToSi => op::F_TO_S,
            Cast::UiToFp => op::U_TO_F,
            Cast::SiToFp => op::S_TO_F,
            Cast::FpTrunc => op::F_CONVERT,
            Cast::Bitcast if from == t => op::COPY,
            Cast::Bitcast => op::BITCAST,
        };
        self.write(op, ty, to, &[x]);
        Ok(())
    }

    fn compare(&mut self, p: u8, a: V, b: V, to: Id) -> Result<(), Refused> {
        let t = self.m.type_of(a);
        let (ty, x, y) = (self.boolean(), self.value(a)?, self.value(b)?);
        let op = if self.is_bool(t) {
            match p {
                pred::EQ => op::LOGICAL_EQUAL,
                pred::NE => op::LOGICAL_NOT_EQUAL,
                _ => return Err(Refused::None("an order of booleans".into())),
            }
        } else {
            match p {
                pred::EQ => op::I_EQUAL,
                pred::NE => op::I_NOT_EQUAL,
                pred::IUGT => op::U_GREATER,
                pred::IUGE => op::U_GREATER_EQUAL,
                pred::IULT => op::U_LESS,
                pred::IULE => op::U_LESS_EQUAL,
                pred::SGT => op::S_GREATER,
                pred::SGE => op::S_GREATER_EQUAL,
                pred::SLT => op::S_LESS,
                pred::SLE => op::S_LESS_EQUAL,
                pred::OEQ => op::F_EQUAL,
                pred::OGT => op::F_GREATER,
                pred::OGE => op::F_GREATER_EQUAL,
                pred::OLT => op::F_LESS,
                pred::OLE => op::F_LESS_EQUAL,
                pred::ONE => op::F_NOT_EQUAL,
                pred::UEQ => op::F_EQUAL + 1,
                pred::UGT => op::F_GREATER + 1,
                pred::UGE => op::F_GREATER_EQUAL + 1,
                pred::ULT => op::F_LESS + 1,
                pred::ULE => op::F_LESS_EQUAL + 1,
                pred::UNE => op::F_NOT_EQUAL + 1,
                pred::ORD | pred::UNO => {
                    // Whether both are numbers: each is itself.
                    let (own, join) = match p {
                        pred::ORD => (op::F_EQUAL, op::LOGICAL_AND),
                        _ => (op::F_NOT_EQUAL + 1, op::LOGICAL_OR),
                    };
                    let (x, y) = (self.make(own, ty, &[x, x]), self.make(own, ty, &[y, y]));
                    self.write(join, ty, to, &[x, y]);
                    return Ok(());
                }
                _ => return Err(Refused::None(format!("the compare {p}"))),
            }
        };
        self.write(op, ty, to, &[x, y]);
        Ok(())
    }

    /// Makes the lanes the kill `i` takes helpers. The code goes on in the block `after`.
    fn kill(&mut self, i: u32, after: Id) -> Result<(), Refused> {
        let Op::Call(_, args) = &self.m.insts[i as usize].op else { unreachable!() };
        self.capability(cap::DEMOTE);
        self.extension("SPV_EXT_demote_to_helper_invocation");
        if self.m.int_value(args[1]).is_some() {
            self.effect(op::DEMOTE, &[]);
        } else {
            let (test, taken) = (self.value(args[1])?, self.id());
            self.effect(op::SELECTION_MERGE, &[after, 0]);
            self.effect(op::BRANCH_CONDITIONAL, &[test, taken, after]);
            self.effect(op::LABEL, &[taken]);
            self.effect(op::DEMOTE, &[]);
        }
        self.effect(op::BRANCH, &[after]);
        self.effect(op::LABEL, &[after]);
        Ok(())
    }

    /// A call of a card's function.
    fn call(&mut self, i: u32, f: u32, args: &[V], outside: &mut dyn Outside) -> Result<(), Refused> {
        let m = self.m;
        let (func, t) = (&m.funcs[f as usize], m.insts[i as usize].ty);
        let to = if m.is_void(t) { 0 } else { self.result(i) };
        let Some(name) = func.name.strip_prefix("dx.op.") else {
            return Err(Refused::None(format!("a call of {}", func.name)));
        };
        let number = args.first().and_then(|&a| m.int_value(a)).unwrap_or(-1) as u32;
        let args = &args[1..];
        // A small constant operand.
        let set = |k: usize| args.get(k).and_then(|&a| m.int_value(a)).map(|n| n as u32 & 0xFF);
        let nothing = || Err(Refused::None(format!("{name} ({number}) with these operands")));
        let glsl = |n: u32| Some((op::EXT_INST, n));
        let plain = |op: u32| Some((op, 0));
        // Those that take their operands as they are.
        let same = match number {
            6 => glsl(ext::F_ABS),
            8 => plain(op::IS_NAN),
            9 => plain(op::IS_INF),
            12 => glsl(ext::COS),
            13 => glsl(ext::SIN),
            14 => glsl(ext::TAN),
            15 => glsl(ext::ACOS),
            16 => glsl(ext::ASIN),
            17 => glsl(ext::ATAN),
            18 => glsl(ext::COSH),
            19 => glsl(ext::SINH),
            20 => glsl(ext::TANH),
            21 => glsl(ext::EXP2),
            22 => glsl(ext::FRACT),
            23 => glsl(ext::LOG2),
            24 => glsl(ext::SQRT),
            25 => glsl(ext::INVERSE_SQRT),
            26 => glsl(ext::ROUND_EVEN),
            27 => glsl(ext::FLOOR),
            28 => glsl(ext::CEIL),
            29 => glsl(ext::TRUNC),
            30 => plain(op::BIT_REVERSE),
            31 => plain(op::BIT_COUNT),
            32 => glsl(ext::FIND_LSB),
            35 => glsl(ext::N_MAX),
            36 => glsl(ext::N_MIN),
            37 => glsl(ext::S_MAX),
            38 => glsl(ext::S_MIN),
            39 => glsl(ext::U_MAX),
            40 => glsl(ext::U_MIN),
            // One rounding: DXIL leaves that to the card, and the console's are fused.
            46 | 47 => glsl(ext::FMA),
            83 => plain(op::DPDX_COARSE),
            84 => plain(op::DPDY_COARSE),
            85 => plain(op::DPDX_FINE),
            86 => plain(op::DPDY_FINE),
            _ => None,
        };
        if let Some((op, n)) = same {
            if matches!(number, 83..=86) {
                self.capability(cap::DERIVATIVE_CONTROL);
            }
            let ty = self.ty(t)?;
            let all = args.iter().map(|&a| self.value(a)).collect::<Result<Vec<_>, _>>()?;
            match op {
                op::EXT_INST => self.glsl(n, ty, to, &all),
                _ => self.write(op, ty, to, &all),
            }
            return Ok(());
        }
        let u = self.int(32);
        match number {
            // Between 0 and 1; NaN gives 0.
            7 => {
                let ty = self.ty(t)?;
                let one = match self.bits(t) {
                    16 => 0x3C00,
                    32 => 0x3F80_0000,
                    _ => 0x3FF0_0000_0000_0000,
                };
                let all = [self.value(args[0])?, self.constant_of(t, 0)?, self.constant_of(t, one)?];
                self.glsl(ext::N_CLAMP, ty, to, &all);
            }
            // The highest bit set (or unlike the sign), counted from the top; -1 where there is none.
            33 | 34 => {
                let x = self.value(args[0])?;
                if self.m.type_of(args[0]) != t || self.bits(t) != 32 {
                    return nothing();
                }
                let (at, from) = (self.id(), self.id());
                self.glsl(if number == 33 { ext::FIND_U_MSB } else { ext::FIND_S_MSB }, u, at, &[x]);
                let (none, top) = (self.number(u32::MAX), self.number(31));
                self.write(op::I_SUB, u, from, &[top, at]);
                let b = self.boolean();
                let is = self.make(op::I_EQUAL, b, &[at, none]);
                self.write(op::SELECT, u, to, &[is, none, from]);
            }
            80 => {
                let Some(what) = set(0) else { return nothing() };
                self.barrier(what);
            }
            // (A kill no lane takes; the others are `Self::kill`'s.)
            82 => {}
            93..=95 => {
                let part = self.value(args[0])?;
                let built = [built::GLOBAL_ID, built::WORKGROUP_ID, built::LOCAL_ID][number as usize - 93];
                self.input(built, Some(part), to);
            }
            96 => self.input(built::LOCAL_INDEX, None, to),
            101 => {
                let ty = self.ty(t)?;
                let all = [self.value(args[0])?, self.value(args[1])?];
                let pair = self.vector(u, 2);
                let pair = self.make(op::COMPOSITE_CONSTRUCT, pair, &all);
                self.glsl(ext::PACK_DOUBLE, ty, to, &[pair]);
            }
            102 => {
                let x = self.value(args[0])?;
                let pair = self.vector(u, 2);
                self.glsl(ext::UNPACK_DOUBLE, pair, to, &[x]);
            }
            131 => {
                let x = self.value(args[0])?;
                let ty = self.ty(t)?;
                let (pair, both) = (self.vector(ty, 2), self.id());
                self.glsl(ext::UNPACK_HALF, pair, both, &[x]);
                self.write(op::COMPOSITE_EXTRACT, ty, to, &[both, 0]);
            }
            110..=123 | 135 | 136 => return self.wave(name, number, args, t, to),
            221 => {
                self.capability(cap::DEMOTE);
                self.extension("SPV_EXT_demote_to_helper_invocation");
                let b = self.boolean();
                self.write(op::IS_HELPER, b, to, &[]);
            }
            _ => return outside.call(self, &Call { name, number, args, ty: t, result: to, at: V::Inst(i) }),
        }
        Ok(())
    }

    /// Lanes of a wave and of a quad.
    fn wave(&mut self, name: &str, number: u32, args: &[V], t: Ty, to: Id) -> Result<(), Refused> {
        let nothing = || Err(Refused::None(format!("{name} ({number}) with these operands")));
        let m = self.m;
        let set = |k: usize| args.get(k).and_then(|&a| m.int_value(a)).map(|n| n as u32 & 0xFF);
        let (u, scope) = (self.int(32), self.number(WAVE));
        self.capability(cap::WAVE);
        match number {
            111 => return Ok(self.input(built::WAVE_LANE, None, to)),
            112 => return Ok(self.input(built::WAVE_SIZE, None, to)),
            _ => {}
        }
        let x = match args.first() {
            Some(&a) => self.value(a)?,
            None => 0,
        };
        // (A ballot is a vector where DXIL has a struct; its parts are taken the same way.)
        if number == 116 {
            self.capability(cap::WAVE_BALLOT);
            let four = self.vector(u, 4);
            self.write(op::WAVE_BALLOT, four, to, &[scope, x]);
            return Ok(());
        }
        let ty = self.ty(t)?;
        let (cap, op, all) = match number {
            110 => (cap::WAVE, op::WAVE_ELECT, vec![scope]),
            113 => (cap::WAVE_VOTE, op::WAVE_ANY, vec![scope, x]),
            114 => (cap::WAVE_VOTE, op::WAVE_ALL, vec![scope, x]),
            117 => {
                let lane = self.value(args[1])?;
                match args[1] {
                    V::Const(_) => (cap::WAVE_BALLOT, op::WAVE_BROADCAST, vec![scope, x, lane]),
                    _ => (cap::WAVE_SHUFFLE, op::WAVE_SHUFFLE, vec![scope, x, lane]),
                }
            }
            118 => (cap::WAVE_BALLOT, op::WAVE_BROADCAST_FIRST, vec![scope, x]),
            119 | 121 => {
                let float = self.is_float(t);
                if self.is_bool(t) {
                    return nothing();
                }
                let op = match (set(1), float, set(2)) {
                    (Some(0), false, _) => op::WAVE_I_ADD,
                    (Some(0), true, _) => op::WAVE_F_ADD,
                    (Some(1), false, _) => op::WAVE_I_MUL,
                    (Some(1), true, _) => op::WAVE_F_MUL,
                    (Some(2), true, _) => op::WAVE_F_MIN,
                    (Some(2), false, Some(0)) => op::WAVE_S_MIN,
                    (Some(2), false, Some(1)) => op::WAVE_U_MIN,
                    (Some(3), true, _) => op::WAVE_F_MAX,
                    (Some(3), false, Some(0)) => op::WAVE_S_MAX,
                    (Some(3), false, Some(1)) => op::WAVE_U_MAX,
                    _ => return nothing(),
                };
                // All lanes, or those before this one.
                (cap::WAVE_ARITHMETIC, op, vec![scope, if number == 119 { 0 } else { 2 }, x])
            }
            120 => {
                let op = match set(1) {
                    Some(0) => op::WAVE_AND,
                    Some(1) => op::WAVE_OR,
                    Some(2) => op::WAVE_XOR,
                    _ => return nothing(),
                };
                (cap::WAVE_ARITHMETIC, op, vec![scope, 0, x])
            }
            122 => {
                // (A lane's place in its quad is the same for all of them.)
                let Some(lane) = set(1) else { return nothing() };
                let lane = self.number(lane);
                (cap::WAVE_QUAD, op::QUAD_BROADCAST, vec![scope, x, lane])
            }
            123 => {
                let Some(way) = set(1).filter(|&w| w < 3) else { return nothing() };
                let way = self.number(way);
                (cap::WAVE_QUAD, op::QUAD_SWAP, vec![scope, x, way])
            }
            135 | 136 => {
                self.capability(cap::WAVE_BALLOT);
                let four = self.vector(u, 4);
                let who = self.make(op::WAVE_BALLOT, four, &[scope, x]);
                (cap::WAVE_BALLOT, op::WAVE_BALLOT_BIT_COUNT, vec![scope, if number == 135 { 0 } else { 2 }, who])
            }
            _ => return nothing(),
        };
        self.capability(cap);
        self.write(op, ty, to, &all);
        Ok(())
    }

    /// A barrier, by DXIL's bits: 1 the group's threads wait for each other, 2 views' memory for the card,
    /// 4 for the group, 8 group memory.
    fn barrier(&mut self, what: u32) {
        const BOTH_WAYS: u32 = 8;
        const BUFFERS: u32 = 0x40;
        const GROUP_MEMORY: u32 = 0x100;
        const IMAGES: u32 = 0x800;
        let mut memory = 0;
        if what & 6 != 0 {
            memory |= BUFFERS | IMAGES;
        }
        if what & 8 != 0 {
            memory |= GROUP_MEMORY;
        }
        if memory != 0 {
            memory |= BOTH_WAYS;
        }
        let scope = self.number(if what & 2 != 0 { DEVICE } else { GROUP });
        let memory_id = self.number(memory);
        if what & 1 != 0 {
            let group = self.number(GROUP);
            self.effect(op::CONTROL_BARRIER, &[group, scope, memory_id]);
        } else if memory != 0 {
            self.effect(op::MEMORY_BARRIER, &[scope, memory_id]);
        }
    }

    fn options(&mut self, o: &Options) {
        match o.stage {
            Stage::Compute([x, y, z]) => self.mode(&[17, x, y, z]),
            Stage::Pixel => self.mode(&[7]),
            Stage::Vertex => {}
        }
        if o.early {
            self.mode(&[9]);
        }
        if o.meet {
            self.extension("SPV_KHR_maximal_reconvergence");
            self.mode(&[6023]);
        }
        for (bits, cap, number) in [
            (o.keep_denormals, cap::KEEP_DENORMALS, 4459),
            (o.flush_denormals, cap::FLUSH_DENORMALS, 4460),
            (o.keep_nans, cap::KEEP_NANS, 4461),
            (o.to_nearest, cap::TO_NEAREST, 4462),
        ] {
            for (k, width) in [16, 32, 64].into_iter().enumerate() {
                if bits >> k & 1 != 0 {
                    self.capability(cap);
                    self.float(width);
                    self.mode(&[number, width]);
                }
            }
        }
    }

    fn finish(self) -> Vec<u32> {
        let mut all = vec![0x0723_0203, VERSION, 0, self.next, 0];
        for &c in &self.capabilities {
            put(&mut all, op::CAPABILITY, &[c]);
        }
        for e in &self.extensions {
            put(&mut all, op::EXTENSION, &text(e));
        }
        let mut operands = vec![self.glsl];
        operands.extend(text("GLSL.std.450"));
        put(&mut all, op::EXT_INST_IMPORT, &operands);
        for (name, id) in &self.imports {
            let mut operands = vec![*id];
            operands.extend(text(name));
            put(&mut all, op::EXT_INST_IMPORT, &operands);
        }
        // Logical addresses, or memory's own beside them; GLSL's memory model.
        put(&mut all, op::MEMORY_MODEL, &[if self.capabilities.contains(&cap::PHYSICAL) { 5348 } else { 0 }, 1]);
        let model = match self.stage {
            Stage::Vertex => 0,
            Stage::Pixel => 4,
            Stage::Compute(_) => 5,
        };
        let mut operands = vec![model, self.main];
        operands.extend(text("main"));
        operands.extend(&self.interface);
        put(&mut all, op::ENTRY_POINT, &operands);
        for part in [&self.modes, &self.decorations, &self.globals, &self.code] {
            all.extend_from_slice(part);
        }
        all
    }
}
