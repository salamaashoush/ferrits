//! A module, printed.
//!
//! `ferrits wasm <file>` writes what the decoder read, in the text format the
//! specification gives. Two things want it. A `.wasm` checked in as a test
//! fixture is otherwise a wall of bytes, and this is what makes one readable
//! without a second toolchain. And a refusal names a byte offset, which is
//! only useful next to the instruction at it.
//!
//! It is not a round trip: nothing here re-assembles, and the names are
//! indices because a binary carries none. What it is, is the decoder's own
//! answer written out, so a module that prints wrongly is a module that was
//! read wrongly.

use std::fmt::Write as _;

use super::*;

pub fn text(m: &Module) -> String {
    let mut s = String::new();
    let _ = writeln!(s, "(module");
    for (i, t) in m.types.iter().enumerate() {
        let _ = writeln!(s, "  (type {i} {})", func_ty(t));
    }
    for (i, t) in m.tags.iter().enumerate() {
        let _ = writeln!(s, "  (tag {i} (type {t}))");
    }
    for i in &m.imports {
        let what = match &i.ty {
            ExternTy::Func(t) => format!("(func (type {t}))"),
            ExternTy::Table(v, l) => format!("(table {} {})", limits(*l), v.name()),
            ExternTy::Memory(l) => format!("(memory {})", limits(*l)),
            ExternTy::Global(v, true) => format!("(global (mut {}))", v.name()),
            ExternTy::Global(v, false) => format!("(global {})", v.name()),
        };
        let _ = writeln!(s, "  (import \"{}\" \"{}\" {what})", i.module, i.name);
    }
    for (v, l) in &m.tables {
        let _ = writeln!(s, "  (table {} {})", limits(*l), v.name());
    }
    for l in &m.memories {
        let _ = writeln!(s, "  (memory {})", limits(*l));
    }
    for (k, g) in m.globals.iter().enumerate() {
        let index = m.imported_globals + k as u32;
        let ty = if g.mutable { format!("(mut {})", g.ty.name()) } else { g.ty.name().to_string() };
        let _ = writeln!(s, "  (global {index} {ty} ({}))", constant(g.init));
    }
    for e in &m.exports {
        let what = match e.kind {
            ExternKind::Func => "func",
            ExternKind::Table => "table",
            ExternKind::Memory => "memory",
            ExternKind::Global => "global",
        };
        let _ = writeln!(s, "  (export \"{}\" ({what} {}))", e.name, e.index);
    }
    if let Some(f) = m.start {
        let _ = writeln!(s, "  (start {f})");
    }
    for e in &m.elems {
        let at = match e.offset {
            Some(o) => format!("({})", constant(o)),
            None if e.passive => "passive".to_string(),
            None => "declarative".to_string(),
        };
        let list: Vec<String> = e
            .funcs
            .iter()
            .map(|f| if *f == u32::MAX { "null".to_string() } else { f.to_string() })
            .collect();
        let _ = writeln!(s, "  (elem (table {}) {at} {})", e.table, list.join(" "));
    }
    for d in &m.datas {
        let at = match d.offset {
            Some(o) => format!("({})", constant(o)),
            None => "passive".to_string(),
        };
        let _ = writeln!(s, "  (data (memory {}) {at} {})", d.memory, bytes(&d.bytes));
    }
    for (k, c) in m.code.iter().enumerate() {
        let index = m.imported_funcs + k as u32;
        let t = m.func_ty(index).cloned().unwrap_or_default();
        let _ = writeln!(s, "\n  (func {index} {}", func_ty(&t));
        if !c.locals.is_empty() {
            let ls: Vec<&str> = c.locals.iter().map(|l| l.name()).collect();
            let _ = writeln!(s, "    (local {})", ls.join(" "));
        }
        let mut depth = 2;
        for i in &c.body {
            if matches!(i, Instr::End | Instr::Else) && depth > 2 {
                depth -= 1;
            }
            let _ = writeln!(s, "{:width$}{}", "", instr(m, i), width = depth * 2);
            if matches!(
                i,
                Instr::Block(_) | Instr::Loop(_) | Instr::If(_) | Instr::Else | Instr::TryTable(..)
            ) {
                depth += 1;
            }
        }
        let _ = writeln!(s, "  )");
    }
    let _ = writeln!(s, ")");
    s
}

fn func_ty(t: &FuncTy) -> String {
    let mut s = "(func".to_string();
    if !t.params.is_empty() {
        let p: Vec<&str> = t.params.iter().map(|v| v.name()).collect();
        let _ = write!(s, " (param {})", p.join(" "));
    }
    if !t.results.is_empty() {
        let r: Vec<&str> = t.results.iter().map(|v| v.name()).collect();
        let _ = write!(s, " (result {})", r.join(" "));
    }
    s.push(')');
    s
}

fn limits(l: Limits) -> String {
    let w = if l.index64 { "i64 " } else { "" };
    match l.max {
        Some(m) => format!("{w}{} {m}", l.min),
        None => format!("{w}{}", l.min),
    }
}

fn constant(c: ConstExpr) -> String {
    match c {
        ConstExpr::I32(v) => format!("i32.const {v}"),
        ConstExpr::I64(v) => format!("i64.const {v}"),
        ConstExpr::F32(b) => format!("f32.const {}", f32::from_bits(b)),
        ConstExpr::F64(b) => format!("f64.const {}", f64::from_bits(b)),
        ConstExpr::Global(g) => format!("global.get {g}"),
        ConstExpr::NullRef => "ref.null".to_string(),
        ConstExpr::FuncRef(f) => format!("ref.func {f}"),
    }
}

/// A segment's bytes, printed as text where they are text and as hex where
/// they are not, which is what makes a string constant readable.
fn bytes(b: &[u8]) -> String {
    let mut s = String::from("\"");
    for &c in b {
        match c {
            b'"' => s.push_str("\\\""),
            b'\\' => s.push_str("\\\\"),
            0x20..=0x7e => s.push(c as char),
            b'\n' => s.push_str("\\n"),
            _ => {
                let _ = write!(s, "\\{c:02x}");
            }
        }
    }
    s.push('"');
    s
}

fn block(m: &Module, b: BlockTy) -> String {
    match b {
        BlockTy::Empty => String::new(),
        BlockTy::Value(v) => format!(" (result {})", v.name()),
        BlockTy::Func(i) => match m.types.get(i as usize) {
            Some(t) => format!(" {}", func_ty(t)),
            None => format!(" (type {i})"),
        },
    }
}

fn arg(a: MemArg) -> String {
    let mut s = String::new();
    if a.memory != 0 {
        let _ = write!(s, " (memory {})", a.memory);
    }
    if a.offset != 0 {
        let _ = write!(s, " offset={}", a.offset);
    }
    if a.align != 0 {
        let _ = write!(s, " align={}", 1u64 << a.align);
    }
    s
}

fn width(w: Width) -> &'static str {
    match w {
        Width::W32 => "32",
        Width::W64 => "64",
    }
}

fn instr(m: &Module, i: &Instr) -> String {
    use Instr as I;
    match *i {
        I::Unreachable => "unreachable".into(),
        I::Nop => "nop".into(),
        I::Block(b) => format!("block{}", block(m, b)),
        I::Loop(b) => format!("loop{}", block(m, b)),
        I::If(b) => format!("if{}", block(m, b)),
        I::Else => "else".into(),
        I::End => "end".into(),
        I::Br(d) => format!("br {d}"),
        I::BrIf(d) => format!("br_if {d}"),
        I::BrTable(k) => match m.br_tables.get(k as usize) {
            Some(t) => {
                let ts: Vec<String> = t.targets.iter().map(u32::to_string).collect();
                format!("br_table {} {}", ts.join(" "), t.default)
            }
            None => "br_table".into(),
        },
        I::Return => "return".into(),
        I::Call(f) => format!("call {f}"),
        I::CallIndirect { ty, table } => format!("call_indirect (type {ty}) (table {table})"),
        I::ReturnCall(f) => format!("return_call {f}"),
        I::ReturnCallIndirect { ty, table } => {
            format!("return_call_indirect (type {ty}) (table {table})")
        }
        I::Drop => "drop".into(),
        I::Select => "select".into(),
        I::SelectT(v) => format!("select (result {})", v.name()),
        I::LocalGet(k) => format!("local.get {k}"),
        I::LocalSet(k) => format!("local.set {k}"),
        I::LocalTee(k) => format!("local.tee {k}"),
        I::GlobalGet(k) => format!("global.get {k}"),
        I::GlobalSet(k) => format!("global.set {k}"),
        I::Load(k, a) => {
            let n = match k {
                LoadKind::I32 => "i32.load".to_string(),
                LoadKind::I64 => "i64.load".to_string(),
                LoadKind::F32 => "f32.load".to_string(),
                LoadKind::F64 => "f64.load".to_string(),
                LoadKind::Narrow { bits, signed, to } => format!(
                    "i{}.load{bits}_{}",
                    width(to),
                    if signed { "s" } else { "u" }
                ),
            };
            format!("{n}{}", arg(a))
        }
        I::Store(k, a) => {
            let n = match k {
                StoreKind::I32 => "i32.store".to_string(),
                StoreKind::I64 => "i64.store".to_string(),
                StoreKind::F32 => "f32.store".to_string(),
                StoreKind::F64 => "f64.store".to_string(),
                StoreKind::Narrow { bits, from } => format!("i{}.store{bits}", width(from)),
            };
            format!("{n}{}", arg(a))
        }
        I::MemorySize(k) => format!("memory.size {k}"),
        I::MemoryGrow(k) => format!("memory.grow {k}"),
        I::MemoryCopy { dst, src } => format!("memory.copy {dst} {src}"),
        I::MemoryFill(k) => format!("memory.fill {k}"),
        I::MemoryInit { seg, memory } => format!("memory.init {seg} {memory}"),
        I::DataDrop(s) => format!("data.drop {s}"),
        I::I32Const(v) => format!("i32.const {v}"),
        I::I64Const(v) => format!("i64.const {v}"),
        I::F32Const(b) => format!("f32.const {}", f32::from_bits(b)),
        I::F64Const(b) => format!("f64.const {}", f64::from_bits(b)),
        I::Int(op, w) => format!("i{}.{}", width(w), int_name(op)),
        I::Float(op, w) => format!("f{}.{}", width(w), float_name(op)),
        I::Cvt(c) => cvt_name(c),
        I::RefNull(v) => format!("ref.null {}", v.name()),
        I::RefIsNull => "ref.is_null".into(),
        I::RefFunc(f) => format!("ref.func {f}"),
        I::TableGet(t) => format!("table.get {t}"),
        I::TableSet(t) => format!("table.set {t}"),
        I::TableSize(t) => format!("table.size {t}"),
        I::TableGrow(t) => format!("table.grow {t}"),
        I::TableFill(t) => format!("table.fill {t}"),
        I::TableCopy { dst, src } => format!("table.copy {dst} {src}"),
        I::TableInit { elem, table } => format!("table.init {elem} {table}"),
        I::ElemDrop(e) => format!("elem.drop {e}"),
        I::Throw(t) => format!("throw {t}"),
        I::ThrowRef => "throw_ref".into(),
        I::TryTable(b, k) => {
            let cs: Vec<String> = m.catches.get(k as usize).map_or_else(Vec::new, |v| {
                v.iter()
                    .map(|c| match *c {
                        Catch::Tag { tag, label, with_ref: false } => format!("(catch {tag} {label})"),
                        Catch::Tag { tag, label, with_ref: true } => format!("(catch_ref {tag} {label})"),
                        Catch::All { label, with_ref: false } => format!("(catch_all {label})"),
                        Catch::All { label, with_ref: true } => format!("(catch_all_ref {label})"),
                    })
                    .collect()
            });
            format!("try_table{} {}", block(m, b), cs.join(" "))
        }
        I::Simd(op) => simd_name(m, op),
        I::AtomicLoad(k, a) => {
            let n = match k {
                LoadKind::I32 => "i32.atomic.load".to_string(),
                LoadKind::I64 => "i64.atomic.load".to_string(),
                LoadKind::Narrow { bits, to, .. } => format!("i{}.atomic.load{bits}_u", width(to)),
                LoadKind::F32 | LoadKind::F64 => "atomic.load".to_string(),
            };
            format!("{n}{}", arg(a))
        }
        I::AtomicStore(k, a) => {
            let n = match k {
                StoreKind::I32 => "i32.atomic.store".to_string(),
                StoreKind::I64 => "i64.atomic.store".to_string(),
                StoreKind::Narrow { bits, from } => format!("i{}.atomic.store{bits}", width(from)),
                StoreKind::F32 | StoreKind::F64 => "atomic.store".to_string(),
            };
            format!("{n}{}", arg(a))
        }
        I::AtomicRmw { op, width: w, bits, arg: a } => {
            let name = match op {
                RmwOp::Add => "add",
                RmwOp::Sub => "sub",
                RmwOp::And => "and",
                RmwOp::Or => "or",
                RmwOp::Xor => "xor",
                RmwOp::Xchg => "xchg",
                RmwOp::Cmpxchg => "cmpxchg",
            };
            let narrow = if bits == w.bits() { String::new() } else { format!("{bits}_u") };
            format!("i{}.atomic.rmw{narrow}.{name}{}", width(w), arg(a))
        }
        I::AtomicWait(w, a) => format!("memory.atomic.wait{}{}", width(w), arg(a)),
        I::AtomicNotify(a) => format!("memory.atomic.notify{}", arg(a)),
        I::AtomicFence => "atomic.fence".into(),
    }
}

fn int_name(op: IntOp) -> String {
    match op {
        IntOp::Eqz => "eqz".into(),
        IntOp::Eq => "eq".into(),
        IntOp::Ne => "ne".into(),
        IntOp::LtS => "lt_s".into(),
        IntOp::LtU => "lt_u".into(),
        IntOp::GtS => "gt_s".into(),
        IntOp::GtU => "gt_u".into(),
        IntOp::LeS => "le_s".into(),
        IntOp::LeU => "le_u".into(),
        IntOp::GeS => "ge_s".into(),
        IntOp::GeU => "ge_u".into(),
        IntOp::Clz => "clz".into(),
        IntOp::Ctz => "ctz".into(),
        IntOp::Popcnt => "popcnt".into(),
        IntOp::Add => "add".into(),
        IntOp::Sub => "sub".into(),
        IntOp::Mul => "mul".into(),
        IntOp::DivS => "div_s".into(),
        IntOp::DivU => "div_u".into(),
        IntOp::RemS => "rem_s".into(),
        IntOp::RemU => "rem_u".into(),
        IntOp::And => "and".into(),
        IntOp::Or => "or".into(),
        IntOp::Xor => "xor".into(),
        IntOp::Shl => "shl".into(),
        IntOp::ShrS => "shr_s".into(),
        IntOp::ShrU => "shr_u".into(),
        IntOp::Rotl => "rotl".into(),
        IntOp::Rotr => "rotr".into(),
        IntOp::Extend(b) => format!("extend{b}_s"),
    }
}

fn float_name(op: FloatOp) -> &'static str {
    match op {
        FloatOp::Eq => "eq",
        FloatOp::Ne => "ne",
        FloatOp::Lt => "lt",
        FloatOp::Gt => "gt",
        FloatOp::Le => "le",
        FloatOp::Ge => "ge",
        FloatOp::Abs => "abs",
        FloatOp::Neg => "neg",
        FloatOp::Ceil => "ceil",
        FloatOp::Floor => "floor",
        FloatOp::Trunc => "trunc",
        FloatOp::Nearest => "nearest",
        FloatOp::Sqrt => "sqrt",
        FloatOp::Add => "add",
        FloatOp::Sub => "sub",
        FloatOp::Mul => "mul",
        FloatOp::Div => "div",
        FloatOp::Min => "min",
        FloatOp::Max => "max",
        FloatOp::Copysign => "copysign",
    }
}

fn cvt_name(c: CvtOp) -> String {
    let s = |b: bool| if b { "s" } else { "u" };
    match c {
        CvtOp::I32WrapI64 => "i32.wrap_i64".into(),
        CvtOp::TruncF { from, to, signed } => {
            format!("i{}.trunc_f{}_{}", width(to), width(from), s(signed))
        }
        CvtOp::TruncSatF { from, to, signed } => {
            format!("i{}.trunc_sat_f{}_{}", width(to), width(from), s(signed))
        }
        CvtOp::I64ExtendI32 { signed } => format!("i64.extend_i32_{}", s(signed)),
        CvtOp::ConvertI { from, to, signed } => {
            format!("f{}.convert_i{}_{}", width(to), width(from), s(signed))
        }
        CvtOp::F32DemoteF64 => "f32.demote_f64".into(),
        CvtOp::F64PromoteF32 => "f64.promote_f32".into(),
        CvtOp::I32ReinterpretF32 => "i32.reinterpret_f32".into(),
        CvtOp::I64ReinterpretF64 => "i64.reinterpret_f64".into(),
        CvtOp::F32ReinterpretI32 => "f32.reinterpret_i32".into(),
        CvtOp::F64ReinterpretI64 => "f64.reinterpret_i64".into(),
    }
}

fn shape_name(s: Shape) -> &'static str {
    match s {
        Shape::I8x16 => "i8x16",
        Shape::I16x8 => "i16x8",
        Shape::I32x4 => "i32x4",
        Shape::I64x2 => "i64x2",
        Shape::F32x4 => "f32x4",
        Shape::F64x2 => "f64x2",
    }
}

#[expect(clippy::too_many_lines, reason = "one arm per opcode is the table")]
fn simd_name(m: &Module, op: SimdOp) -> String {
    let sg = |b: bool| if b { "s" } else { "u" };
    match op {
        SimdOp::Const(k) => match m.v128s.get(k as usize) {
            Some(v) => {
                let bs: Vec<String> = v.iter().map(|b| format!("0x{b:02x}")).collect();
                format!("v128.const i8x16 {}", bs.join(" "))
            }
            None => "v128.const".into(),
        },
        SimdOp::Shuffle(k) => match m.shuffles.get(k as usize) {
            Some(v) => {
                let bs: Vec<String> = v.iter().map(u8::to_string).collect();
                format!("i8x16.shuffle {}", bs.join(" "))
            }
            None => "i8x16.shuffle".into(),
        },
        SimdOp::Swizzle => "i8x16.swizzle".into(),
        SimdOp::Splat(s) => format!("{}.splat", shape_name(s)),
        SimdOp::ExtractLane { shape, lane, signed } => {
            let suffix = match shape {
                Shape::I8x16 | Shape::I16x8 => format!("_{}", sg(signed)),
                _ => String::new(),
            };
            format!("{}.extract_lane{suffix} {lane}", shape_name(shape))
        }
        SimdOp::ReplaceLane { shape, lane } => {
            format!("{}.replace_lane {lane}", shape_name(shape))
        }
        SimdOp::Cmp { shape, op, signed } => {
            let n = match op {
                VCmp::Eq => "eq",
                VCmp::Ne => "ne",
                VCmp::Lt => "lt",
                VCmp::Gt => "gt",
                VCmp::Le => "le",
                VCmp::Ge => "ge",
            };
            if shape.is_float() || matches!(op, VCmp::Eq | VCmp::Ne) {
                format!("{}.{n}", shape_name(shape))
            } else {
                format!("{}.{n}_{}", shape_name(shape), sg(signed))
            }
        }
        SimdOp::Unary { shape, op } => {
            let n = match op {
                VUn::Abs => "abs",
                VUn::Neg => "neg",
                VUn::Popcnt => "popcnt",
                VUn::Sqrt => "sqrt",
                VUn::Ceil => "ceil",
                VUn::Floor => "floor",
                VUn::Trunc => "trunc",
                VUn::Nearest => "nearest",
            };
            format!("{}.{n}", shape_name(shape))
        }
        SimdOp::Binary { shape, op } => {
            let n = match op {
                VBin::Add => "add",
                VBin::Sub => "sub",
                VBin::Mul => "mul",
                VBin::Div => "div",
                VBin::AddSatS => "add_sat_s",
                VBin::AddSatU => "add_sat_u",
                VBin::SubSatS => "sub_sat_s",
                VBin::SubSatU => "sub_sat_u",
                VBin::MinS => "min_s",
                VBin::MinU => "min_u",
                VBin::MaxS => "max_s",
                VBin::MaxU => "max_u",
                VBin::AvgrU => "avgr_u",
                VBin::FMin => "min",
                VBin::FMax => "max",
                VBin::PMin => "pmin",
                VBin::PMax => "pmax",
            };
            format!("{}.{n}", shape_name(shape))
        }
        SimdOp::Shift { shape, op } => {
            let n = match op {
                VShift::Shl => "shl",
                VShift::ShrS => "shr_s",
                VShift::ShrU => "shr_u",
            };
            format!("{}.{n}", shape_name(shape))
        }
        SimdOp::Bit(b) => match b {
            VBit::Not => "v128.not".into(),
            VBit::And => "v128.and".into(),
            VBit::AndNot => "v128.andnot".into(),
            VBit::Or => "v128.or".into(),
            VBit::Xor => "v128.xor".into(),
            VBit::Bitselect => "v128.bitselect".into(),
        },
        SimdOp::AnyTrue => "v128.any_true".into(),
        SimdOp::AllTrue(s) => format!("{}.all_true", shape_name(s)),
        SimdOp::Bitmask(s) => format!("{}.bitmask", shape_name(s)),
        SimdOp::Narrow { to, signed } => {
            let from = match to {
                Shape::I8x16 => Shape::I16x8,
                _ => Shape::I32x4,
            };
            format!("{}.narrow_{}_{}", shape_name(to), shape_name(from), sg(signed))
        }
        SimdOp::Extend { to, high, signed } => {
            let from = to.half().unwrap_or(to);
            format!(
                "{}.extend_{}_{}_{}",
                shape_name(to),
                if high { "high" } else { "low" },
                shape_name(from),
                sg(signed)
            )
        }
        SimdOp::ExtAddPairwise { to, signed } => {
            let from = to.half().unwrap_or(to);
            format!("{}.extadd_pairwise_{}_{}", shape_name(to), shape_name(from), sg(signed))
        }
        SimdOp::ExtMul { to, high, signed } => {
            let from = to.half().unwrap_or(to);
            format!(
                "{}.extmul_{}_{}_{}",
                shape_name(to),
                if high { "high" } else { "low" },
                shape_name(from),
                sg(signed)
            )
        }
        SimdOp::Dot => "i32x4.dot_i16x8_s".into(),
        SimdOp::Q15MulrSat => "i16x8.q15mulr_sat_s".into(),
        SimdOp::Cvt(c) => match c {
            VCvt::TruncSatF32x4(s) => format!("i32x4.trunc_sat_f32x4_{}", sg(s)),
            VCvt::ConvertI32x4(s) => format!("f32x4.convert_i32x4_{}", sg(s)),
            VCvt::TruncSatF64x2Zero(s) => format!("i32x4.trunc_sat_f64x2_{}_zero", sg(s)),
            VCvt::ConvertLowI32x4(s) => format!("f64x2.convert_low_i32x4_{}", sg(s)),
            VCvt::F32x4DemoteF64x2Zero => "f32x4.demote_f64x2_zero".into(),
            VCvt::F64x2PromoteLowF32x4 => "f64x2.promote_low_f32x4".into(),
        },
        SimdOp::Load(k, a) => {
            let n = match k {
                VLoad::Full => "v128.load".to_string(),
                VLoad::Extend { bits, signed } => {
                    format!("v128.load{bits}x{}_{}", 64 / bits, sg(signed))
                }
                VLoad::Splat { bits } => format!("v128.load{bits}_splat"),
                VLoad::Zero { bits } => format!("v128.load{bits}_zero"),
            };
            format!("{n}{}", arg(a))
        }
        SimdOp::Store(a) => format!("v128.store{}", arg(a)),
        SimdOp::LoadLane { bits, lane, arg: a } => {
            format!("v128.load{bits}_lane{} {lane}", arg(a))
        }
        SimdOp::StoreLane { bits, lane, arg: a } => {
            format!("v128.store{bits}_lane{} {lane}", arg(a))
        }
    }
}
