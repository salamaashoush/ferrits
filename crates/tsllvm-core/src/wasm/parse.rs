//! The binary format, decoded.
//!
//! Every section, every descriptor and every opcode is either understood or a
//! `Refusal` naming it and the byte it was found at. Two failures are kept
//! apart deliberately: a module that is malformed says so, and a module that
//! is well formed and uses something this compiler does not build says *that*,
//! because the first is a broken file and the second is a gap with a name.

use super::*;

pub(super) struct Reader<'a> {
    pub(super) b: &'a [u8],
    pub(super) p: usize,
}

impl<'a> Reader<'a> {
    pub(super) fn new(b: &'a [u8]) -> Reader<'a> {
        Reader { b, p: 0 }
    }

    pub(super) fn eof(&self) -> bool {
        self.p >= self.b.len()
    }

    pub(super) fn short(&self, what: &str) -> Refusal {
        Refusal::at(self.p, format!("the module ends in the middle of {what}"))
    }

    pub(super) fn byte(&mut self, what: &str) -> WResult<u8> {
        let v = *self.b.get(self.p).ok_or_else(|| self.short(what))?;
        self.p += 1;
        Ok(v)
    }

    pub(super) fn peek(&self) -> Option<u8> {
        self.b.get(self.p).copied()
    }

    pub(super) fn bytes(&mut self, n: usize, what: &str) -> WResult<&'a [u8]> {
        if self.p + n > self.b.len() {
            return Err(self.short(what));
        }
        let s = &self.b[self.p..self.p + n];
        self.p += n;
        Ok(s)
    }

    /// An unsigned LEB128. Capped at five bytes for a `u32`, because a longer
    /// encoding of a value that fits is what a fuzzer writes and what a decoder
    /// that accepts it reads as a different number than the producer meant.
    pub(super) fn u32(&mut self, what: &str) -> WResult<u32> {
        let mut out: u64 = 0;
        let mut shift = 0;
        loop {
            let b = self.byte(what)?;
            out |= u64::from(b & 0x7f) << shift;
            if b & 0x80 == 0 {
                break;
            }
            shift += 7;
            if shift >= 35 {
                return Err(Refusal::at(self.p, format!("an over-long integer in {what}")));
            }
        }
        u32::try_from(out)
            .map_err(|_| Refusal::at(self.p, format!("an integer too large for {what}")))
    }

    pub(super) fn u64_leb(&mut self, what: &str) -> WResult<u64> {
        let mut out: u64 = 0;
        let mut shift = 0;
        loop {
            let b = self.byte(what)?;
            out |= u64::from(b & 0x7f) << shift.min(63);
            if b & 0x80 == 0 {
                break;
            }
            shift += 7;
            if shift >= 70 {
                return Err(Refusal::at(self.p, format!("an over-long integer in {what}")));
            }
        }
        Ok(out)
    }

    pub(super) fn i64_leb(&mut self, bits: u32, what: &str) -> WResult<i64> {
        let mut out: i64 = 0;
        let mut shift: u32 = 0;
        loop {
            let b = self.byte(what)?;
            if shift < 64 {
                out |= i64::from(b & 0x7f) << shift;
            }
            shift += 7;
            if b & 0x80 == 0 {
                if shift < 64 && b & 0x40 != 0 {
                    out |= -1i64 << shift;
                }
                break;
            }
            if shift > bits + 7 {
                return Err(Refusal::at(self.p, format!("an over-long integer in {what}")));
            }
        }
        Ok(out)
    }

    pub(super) fn i32_leb(&mut self, what: &str) -> WResult<i32> {
        let v = self.i64_leb(32, what)?;
        Ok(v as i32)
    }

    pub(super) fn f32_bits(&mut self) -> WResult<u32> {
        let b = self.bytes(4, "an f32 literal")?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    pub(super) fn f64_bits(&mut self) -> WResult<u64> {
        let b = self.bytes(8, "an f64 literal")?;
        Ok(u64::from_le_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]]))
    }

    pub(super) fn name(&mut self, what: &str) -> WResult<String> {
        let n = self.u32(what)? as usize;
        let at = self.p;
        let b = self.bytes(n, what)?;
        String::from_utf8(b.to_vec())
            .map_err(|_| Refusal::at(at, format!("{what} is not valid UTF-8")))
    }

    pub(super) fn val_ty(&mut self) -> WResult<ValTy> {
        let at = self.p;
        let b = self.byte("a value type")?;
        match b {
            0x7f => Ok(ValTy::I32),
            0x7e => Ok(ValTy::I64),
            0x7d => Ok(ValTy::F32),
            0x7c => Ok(ValTy::F64),
            0x70 => Ok(ValTy::FuncRef),
            0x6f => Ok(ValTy::ExternRef),
            0x69 => Ok(ValTy::ExnRef),
            0x7b => Ok(ValTy::V128),
            other => Err(Refusal::at(at, format!("a value type this compiler does not know: 0x{other:02x}"))),
        }
    }

    /// The three bits a size limit carries: whether a maximum follows, whether
    /// the memory is shared, and whether its addresses are 64 bits.
    pub(super) fn limits(&mut self) -> WResult<Limits> {
        let at = self.p;
        let flag = self.byte("a size limit")?;
        if flag & !0x07 != 0 {
            return Err(Refusal::at(at, format!("a size limit with an unknown flag: 0x{flag:02x}")));
        }
        let shared = flag & 0x02 != 0;
        let index64 = flag & 0x04 != 0;
        let min = self.u64_leb("a minimum size")?;
        let max = if flag & 0x01 != 0 { Some(self.u64_leb("a maximum size")?) } else { None };
        if shared && max.is_none() {
            return Err(Refusal::at(at, "a shared memory with no maximum, which the threads proposal requires"));
        }
        Ok(Limits { min, max, index64, shared })
    }
}

/// Reads a whole module.
pub fn parse(bytes: &[u8]) -> WResult<Module> {
    let mut r = Reader::new(bytes);
    let magic = r.bytes(8, "the module header")?;
    if &magic[0..4] != b"\0asm" {
        return Err(Refusal::at(0, "not a WebAssembly module: the magic number is wrong"));
    }
    // A core module writes its version as one word; a component writes a
    // version and a layer as two halves, the layer being one. That is a
    // preview 2 or 3 build wrapped by `wasm-component-ld`, which this reader
    // does not read, and the answer is the target that produces what it does.
    let version = u16::from_le_bytes([magic[4], magic[5]]);
    let layer = u16::from_le_bytes([magic[6], magic[7]]);
    if layer == 1 {
        return Err(Refusal::at(
            4,
            "a component rather than a core module, which this reader does not read: a program \
             built for `wasm32-wasip2` or `wasm32-wasip3` runs under wasmtime, and one built for \
             `wasm32-wasip1` is what an import reads",
        ));
    }
    if version != 1 || layer != 0 {
        return Err(Refusal::at(4, format!("a WebAssembly version this compiler does not know: {version}")));
    }

    let mut m = Module::default();
    let mut last: i32 = -1;
    while !r.eof() {
        let at = r.p;
        let id = r.byte("a section header")?;
        let len = r.u32("a section length")? as usize;
        let body_at = r.p;
        let body = r.bytes(len, "a section body")?;
        // Order is fixed by the specification, and a decoder that accepts any
        // order reads a module that no engine does. It is not the numeric
        // order of the ids: the tag section is 13 and sits between the memory
        // section and the global one, and the data count is 12 and comes
        // before the code. Comparing the ids directly refused every module
        // that had either.
        //
        // Custom sections are the exception; one may appear anywhere.
        if id != 0 {
            let Some(rank) = section_rank(id) else {
                return Err(Refusal::at(at, format!("a section this compiler does not know: id {id}")));
            };
            if rank <= last {
                return Err(Refusal::at(at, format!("section {id} is out of order")));
            }
            last = rank;
        }
        let mut s = Reader::new(body);
        // Every offset a refusal inside a section reports has to be a file
        // offset, so the sub-reader is rebased before its error escapes.
        let rebase = |e: Refusal| Refusal { offset: e.offset + body_at, what: e.what };
        match id {
            0 => {}
            1 => types(&mut s, &mut m).map_err(rebase)?,
            2 => imports(&mut s, &mut m, body_at).map_err(rebase)?,
            3 => functions(&mut s, &mut m).map_err(rebase)?,
            4 => tables(&mut s, &mut m).map_err(rebase)?,
            5 => memories(&mut s, &mut m).map_err(rebase)?,
            6 => globals(&mut s, &mut m).map_err(rebase)?,
            7 => exports(&mut s, &mut m, body_at).map_err(rebase)?,
            8 => m.start = Some(s.u32("the start function").map_err(rebase)?),
            9 => elems(&mut s, &mut m).map_err(rebase)?,
            10 => code(&mut s, &mut m, body_at).map_err(rebase)?,
            11 => datas(&mut s, &mut m).map_err(rebase)?,
            // The count the bulk-memory proposal puts ahead of the code
            // section so a `memory.init` can be checked before the data
            // section is read. Nothing here needs it: the data section is
            // decoded before any body is translated.
            12 => {
                s.u32("the data count").map_err(rebase)?;
            }
            13 => tags(&mut s, &mut m).map_err(rebase)?,
            // `section_rank` above has already refused anything else.
            other => {
                return Err(Refusal::at(at, format!("a section this compiler does not know: id {other}")))
            }
        }
        if id != 0 && !s.eof() {
            return Err(Refusal::at(body_at + s.p, format!("{} unread bytes at the end of section {id}", body.len() - s.p)));
        }
    }
    if m.code.len() != m.funcs.len() {
        return Err(Refusal::at(
            bytes.len(),
            format!("{} function(s) declared and {} bod(ies) given", m.funcs.len(), m.code.len()),
        ));
    }
    Ok(m)
}

/// Where a section sits in the order the specification fixes, which is not the
/// order of the ids: the two sections added after the first release were
/// numbered next and slotted in where they belong.
fn section_rank(id: u8) -> Option<i32> {
    const ORDER: [u8; 13] = [1, 2, 3, 4, 5, 13, 6, 7, 8, 9, 12, 10, 11];
    ORDER.iter().position(|x| *x == id).map(|i| i as i32)
}

fn tags(r: &mut Reader<'_>, m: &mut Module) -> WResult<()> {
    let n = r.u32("the tag count")?;
    for _ in 0..n {
        let at = r.p;
        let attr = r.byte("a tag attribute")?;
        if attr != 0x00 {
            return Err(Refusal::at(at, format!("a tag attribute this compiler does not know: 0x{attr:02x}")));
        }
        m.tags.push(r.u32("a type index")?);
    }
    Ok(())
}

fn types(r: &mut Reader<'_>, m: &mut Module) -> WResult<()> {
    let n = r.u32("the type count")?;
    for _ in 0..n {
        let at = r.p;
        let tag = r.byte("a type")?;
        if tag != 0x60 {
            return Err(Refusal::at(at, format!("a type form this compiler does not know: 0x{tag:02x}")));
        }
        let np = r.u32("a parameter count")?;
        let mut params = Vec::with_capacity(np as usize);
        for _ in 0..np {
            params.push(r.val_ty()?);
        }
        let nr = r.u32("a result count")?;
        let mut results = Vec::with_capacity(nr as usize);
        for _ in 0..nr {
            results.push(r.val_ty()?);
        }
        m.types.push(FuncTy { params, results });
    }
    Ok(())
}

fn extern_ty(r: &mut Reader<'_>) -> WResult<ExternTy> {
    let at = r.p;
    match r.byte("an external kind")? {
        0x00 => Ok(ExternTy::Func(r.u32("a type index")?)),
        0x01 => {
            let t = r.val_ty()?;
            Ok(ExternTy::Table(t, r.limits()?))
        }
        0x02 => Ok(ExternTy::Memory(r.limits()?)),
        0x03 => {
            let t = r.val_ty()?;
            let mutable = r.byte("a mutability flag")? != 0;
            Ok(ExternTy::Global(t, mutable))
        }
        other => Err(Refusal::at(at, format!("an external kind this compiler does not know: 0x{other:02x}"))),
    }
}

fn imports(r: &mut Reader<'_>, m: &mut Module, base: usize) -> WResult<()> {
    let n = r.u32("the import count")?;
    for _ in 0..n {
        let at = r.p + base;
        let module = r.name("an import's module name")?;
        let name = r.name("an import's name")?;
        let ty = extern_ty(r)?;
        match ty {
            ExternTy::Func(_) => m.imported_funcs += 1,
            ExternTy::Table(..) => m.imported_tables += 1,
            ExternTy::Memory(_) => m.imported_memories += 1,
            ExternTy::Global(..) => m.imported_globals += 1,
        }
        m.imports.push(Import { module, name, ty, offset: at });
    }
    Ok(())
}

fn functions(r: &mut Reader<'_>, m: &mut Module) -> WResult<()> {
    let n = r.u32("the function count")?;
    for _ in 0..n {
        m.funcs.push(r.u32("a type index")?);
    }
    Ok(())
}

fn tables(r: &mut Reader<'_>, m: &mut Module) -> WResult<()> {
    let n = r.u32("the table count")?;
    for _ in 0..n {
        let t = r.val_ty()?;
        m.tables.push((t, r.limits()?));
    }
    Ok(())
}

fn memories(r: &mut Reader<'_>, m: &mut Module) -> WResult<()> {
    let n = r.u32("the memory count")?;
    for _ in 0..n {
        m.memories.push(r.limits()?);
    }
    Ok(())
}

fn globals(r: &mut Reader<'_>, m: &mut Module) -> WResult<()> {
    let n = r.u32("the global count")?;
    for _ in 0..n {
        let ty = r.val_ty()?;
        let mutable = r.byte("a mutability flag")? != 0;
        let init = const_expr(r)?;
        m.globals.push(Global { ty, mutable, init });
    }
    Ok(())
}

fn exports(r: &mut Reader<'_>, m: &mut Module, base: usize) -> WResult<()> {
    let n = r.u32("the export count")?;
    for _ in 0..n {
        let at = r.p + base;
        let name = r.name("an export's name")?;
        let kind_at = r.p;
        let tag = r.byte("an export kind")?;
        let index = r.u32("an export index")?;
        let kind = match tag {
            0x00 => ExternKind::Func,
            0x01 => ExternKind::Table,
            0x02 => ExternKind::Memory,
            0x03 => ExternKind::Global,
            other => {
                return Err(Refusal::at(kind_at, format!("an export kind this compiler does not know: 0x{other:02x}")))
            }
        };
        m.exports.push(Export { name, kind, index, offset: at });
    }
    Ok(())
}

/// The instruction sequence a global initialiser, a data offset or an element
/// offset may be.
///
/// The extended-const proposal admits `add`, `sub` and `mul` over the two
/// integer widths, so this is a small stack machine rather than one
/// instruction. It runs here rather than at instantiation because the whole
/// point of an offset being constant is that the table it fills is laid out
/// before the program starts.
fn const_expr(r: &mut Reader<'_>) -> WResult<ConstExpr> {
    let mut stack: Vec<ConstExpr> = Vec::new();
    loop {
        let at = r.p;
        let op = r.byte("a constant expression")?;
        match op {
            0x0b => break,
            0x41 => stack.push(ConstExpr::I32(r.i32_leb("an i32 literal")?)),
            0x42 => stack.push(ConstExpr::I64(r.i64_leb(64, "an i64 literal")?)),
            0x43 => stack.push(ConstExpr::F32(r.f32_bits()?)),
            0x44 => stack.push(ConstExpr::F64(r.f64_bits()?)),
            0x23 => stack.push(ConstExpr::Global(r.u32("a global index")?)),
            0xd0 => {
                r.val_ty()?;
                stack.push(ConstExpr::NullRef);
            }
            0xd2 => stack.push(ConstExpr::FuncRef(r.u32("a function index")?)),
            0x6a | 0x6b | 0x6c | 0x7c | 0x7d | 0x7e => {
                let b = stack.pop();
                let a = stack.pop();
                let (Some(a), Some(b)) = (a, b) else {
                    return Err(Refusal::at(at, "an arithmetic constant expression with too few operands"));
                };
                stack.push(fold(at, op, a, b)?);
            }
            other => {
                return Err(Refusal::at(at, format!("a constant expression this compiler does not build: opcode 0x{other:02x}")))
            }
        }
    }
    match stack.len() {
        1 => Ok(stack.remove(0)),
        n => Err(Refusal::at(r.p, format!("a constant expression leaving {n} values"))),
    }
}

/// The three arithmetic operations a constant expression may use, at each
/// width. A `global.get` cannot take part: an imported global is refused, and
/// nothing else has a value here.
fn fold(at: usize, op: u8, a: ConstExpr, b: ConstExpr) -> WResult<ConstExpr> {
    match (op, a, b) {
        (0x6a, ConstExpr::I32(x), ConstExpr::I32(y)) => Ok(ConstExpr::I32(x.wrapping_add(y))),
        (0x6b, ConstExpr::I32(x), ConstExpr::I32(y)) => Ok(ConstExpr::I32(x.wrapping_sub(y))),
        (0x6c, ConstExpr::I32(x), ConstExpr::I32(y)) => Ok(ConstExpr::I32(x.wrapping_mul(y))),
        (0x7c, ConstExpr::I64(x), ConstExpr::I64(y)) => Ok(ConstExpr::I64(x.wrapping_add(y))),
        (0x7d, ConstExpr::I64(x), ConstExpr::I64(y)) => Ok(ConstExpr::I64(x.wrapping_sub(y))),
        (0x7e, ConstExpr::I64(x), ConstExpr::I64(y)) => Ok(ConstExpr::I64(x.wrapping_mul(y))),
        _ => Err(Refusal::at(at, "an arithmetic constant expression over values it cannot fold")),
    }
}

fn elems(r: &mut Reader<'_>, m: &mut Module) -> WResult<()> {
    let n = r.u32("the element segment count")?;
    for _ in 0..n {
        let at = r.p;
        let flags = r.u32("an element segment's flags")?;
        // Bit 0 says passive or declarative, bit 1 says the table index is
        // written out, bit 2 says the entries are expressions rather than
        // function indices.
        let (table, offset) = match flags {
            0 | 4 => (0, Some(const_expr(r)?)),
            1 | 3 | 5 | 7 => (0, None),
            2 | 6 => {
                let t = r.u32("a table index")?;
                (t, Some(const_expr(r)?))
            }
            other => {
                return Err(Refusal::at(at, format!("an element segment flag this compiler does not know: {other}")))
            }
        };
        if matches!(flags, 1..=3) {
            let k = r.p;
            let kind = r.byte("an element kind")?;
            if kind != 0x00 {
                return Err(Refusal::at(k, format!("an element kind this compiler does not know: 0x{kind:02x}")));
            }
        }
        if matches!(flags, 5..=7) {
            r.val_ty()?;
        }
        let count = r.u32("an element segment's length")?;
        let mut funcs = Vec::with_capacity(count as usize);
        if flags >= 4 {
            for _ in 0..count {
                match const_expr(r)? {
                    ConstExpr::FuncRef(f) => funcs.push(f),
                    ConstExpr::NullRef => funcs.push(u32::MAX),
                    _ => return Err(Refusal::at(r.p, "an element entry that is not a function reference")),
                }
            }
        } else {
            for _ in 0..count {
                funcs.push(r.u32("a function index")?);
            }
        }
        m.elems.push(Elem { table, offset, passive: matches!(flags, 1 | 5), funcs });
    }
    Ok(())
}

fn datas(r: &mut Reader<'_>, m: &mut Module) -> WResult<()> {
    let n = r.u32("the data segment count")?;
    for _ in 0..n {
        let at = r.p;
        let flags = r.u32("a data segment's flags")?;
        let (memory, offset) = match flags {
            0 => (0, Some(const_expr(r)?)),
            1 => (0, None),
            2 => {
                let mem = r.u32("a memory index")?;
                (mem, Some(const_expr(r)?))
            }
            other => {
                return Err(Refusal::at(at, format!("a data segment flag this compiler does not know: {other}")))
            }
        };
        let len = r.u32("a data segment's length")? as usize;
        let bytes = r.bytes(len, "a data segment")?.to_vec();
        m.datas.push(Data { memory, offset, bytes });
    }
    Ok(())
}

fn code(r: &mut Reader<'_>, m: &mut Module, base: usize) -> WResult<()> {
    let n = r.u32("the code count")?;
    for _ in 0..n {
        let size = r.u32("a function body's size")? as usize;
        let at = r.p;
        let body = r.bytes(size, "a function body")?;
        let mut f = Reader::new(body);
        let rebase = |e: Refusal| Refusal { offset: e.offset + at + base, what: e.what };
        let groups = f.u32("a local declaration count").map_err(rebase)?;
        let mut locals = Vec::new();
        for _ in 0..groups {
            let count = f.u32("a local group's size").map_err(rebase)?;
            let ty = f.val_ty().map_err(rebase)?;
            if locals.len() as u64 + u64::from(count) > 50_000 {
                return Err(Refusal::at(at + base, "a function with more than fifty thousand locals"));
            }
            for _ in 0..count {
                locals.push(ty);
            }
        }
        let instrs = body_instrs(&mut f, m).map_err(rebase)?;
        m.code.push(Code { locals, body: instrs, offset: at + base });
    }
    Ok(())
}

/// The instructions of one function, to the `end` that closes it.
fn body_instrs(r: &mut Reader<'_>, m: &mut Module) -> WResult<Vec<Instr>> {
    let mut out = Vec::new();
    let mut depth = 0i32;
    loop {
        if r.eof() {
            return Err(Refusal::at(r.p, "a function body with no `end`"));
        }
        let i = instr(r, m)?;
        match i {
            Instr::Block(_) | Instr::Loop(_) | Instr::If(_) | Instr::TryTable(..) => depth += 1,
            Instr::End => {
                if depth == 0 {
                    out.push(i);
                    if !r.eof() {
                        return Err(Refusal::at(r.p, "bytes after the end of a function body"));
                    }
                    return Ok(out);
                }
                depth -= 1;
            }
            _ => {}
        }
        out.push(i);
    }
}

fn block_ty(r: &mut Reader<'_>) -> WResult<BlockTy> {
    match r.peek() {
        Some(0x40) => {
            r.p += 1;
            Ok(BlockTy::Empty)
        }
        Some(0x7f | 0x7e | 0x7d | 0x7c | 0x70 | 0x6f | 0x7b | 0x69) => {
            Ok(BlockTy::Value(r.val_ty()?))
        }
        _ => {
            let at = r.p;
            let v = r.i64_leb(33, "a block type")?;
            u32::try_from(v)
                .map(BlockTy::Func)
                .map_err(|_| Refusal::at(at, format!("a block type this compiler does not know: {v}")))
        }
    }
}

fn mem_arg(r: &mut Reader<'_>) -> WResult<MemArg> {
    let align = r.u32("an alignment")?;
    // Bit six is the multi-memory proposal's "the memory index follows". A
    // module with one memory writes zero there, so this reads the same as it
    // always did.
    let memory = if align & 0x40 != 0 { r.u32("a memory index")? } else { 0 };
    let offset = r.u64_leb("a static offset")?;
    Ok(MemArg { align: align & !0x40, offset, memory })
}

#[expect(clippy::too_many_lines, reason = "one arm per opcode is the table")]
fn instr(r: &mut Reader<'_>, m: &mut Module) -> WResult<Instr> {
    use CvtOp::*;
    use FloatOp as F;
    use IntOp as I;
    use Width::{W32, W64};
    let at = r.p;
    let op = r.byte("an instruction")?;
    let i = match op {
        0x00 => Instr::Unreachable,
        0x01 => Instr::Nop,
        0x02 => Instr::Block(block_ty(r)?),
        0x03 => Instr::Loop(block_ty(r)?),
        0x04 => Instr::If(block_ty(r)?),
        0x05 => Instr::Else,
        0x0b => Instr::End,
        0x0c => Instr::Br(r.u32("a branch depth")?),
        0x0d => Instr::BrIf(r.u32("a branch depth")?),
        0x0e => {
            let n = r.u32("a branch table's length")?;
            let mut targets = Vec::with_capacity(n as usize);
            for _ in 0..n {
                targets.push(r.u32("a branch depth")?);
            }
            let default = r.u32("a branch table's default")?;
            m.br_tables.push(BrTable { targets, default });
            Instr::BrTable(m.br_tables.len() as u32 - 1)
        }
        0x0f => Instr::Return,
        0x10 => Instr::Call(r.u32("a function index")?),
        0x11 => {
            let ty = r.u32("a type index")?;
            let table = r.u32("a table index")?;
            Instr::CallIndirect { ty, table }
        }
        0x1a => Instr::Drop,
        0x1b => Instr::Select,
        0x1c => {
            let n = r.u32("a select's result count")?;
            if n != 1 {
                return Err(Refusal::at(at, "a `select` answering other than one value"));
            }
            Instr::SelectT(r.val_ty()?)
        }
        0x20 => Instr::LocalGet(r.u32("a local index")?),
        0x21 => Instr::LocalSet(r.u32("a local index")?),
        0x22 => Instr::LocalTee(r.u32("a local index")?),
        0x23 => Instr::GlobalGet(r.u32("a global index")?),
        0x24 => Instr::GlobalSet(r.u32("a global index")?),
        0x25 => Instr::TableGet(r.u32("a table index")?),
        0x26 => Instr::TableSet(r.u32("a table index")?),
        0x28 => Instr::Load(LoadKind::I32, mem_arg(r)?),
        0x29 => Instr::Load(LoadKind::I64, mem_arg(r)?),
        0x2a => Instr::Load(LoadKind::F32, mem_arg(r)?),
        0x2b => Instr::Load(LoadKind::F64, mem_arg(r)?),
        0x2c => Instr::Load(LoadKind::Narrow { bits: 8, signed: true, to: W32 }, mem_arg(r)?),
        0x2d => Instr::Load(LoadKind::Narrow { bits: 8, signed: false, to: W32 }, mem_arg(r)?),
        0x2e => Instr::Load(LoadKind::Narrow { bits: 16, signed: true, to: W32 }, mem_arg(r)?),
        0x2f => Instr::Load(LoadKind::Narrow { bits: 16, signed: false, to: W32 }, mem_arg(r)?),
        0x30 => Instr::Load(LoadKind::Narrow { bits: 8, signed: true, to: W64 }, mem_arg(r)?),
        0x31 => Instr::Load(LoadKind::Narrow { bits: 8, signed: false, to: W64 }, mem_arg(r)?),
        0x32 => Instr::Load(LoadKind::Narrow { bits: 16, signed: true, to: W64 }, mem_arg(r)?),
        0x33 => Instr::Load(LoadKind::Narrow { bits: 16, signed: false, to: W64 }, mem_arg(r)?),
        0x34 => Instr::Load(LoadKind::Narrow { bits: 32, signed: true, to: W64 }, mem_arg(r)?),
        0x35 => Instr::Load(LoadKind::Narrow { bits: 32, signed: false, to: W64 }, mem_arg(r)?),
        0x36 => Instr::Store(StoreKind::I32, mem_arg(r)?),
        0x37 => Instr::Store(StoreKind::I64, mem_arg(r)?),
        0x38 => Instr::Store(StoreKind::F32, mem_arg(r)?),
        0x39 => Instr::Store(StoreKind::F64, mem_arg(r)?),
        0x3a => Instr::Store(StoreKind::Narrow { bits: 8, from: W32 }, mem_arg(r)?),
        0x3b => Instr::Store(StoreKind::Narrow { bits: 16, from: W32 }, mem_arg(r)?),
        0x3c => Instr::Store(StoreKind::Narrow { bits: 8, from: W64 }, mem_arg(r)?),
        0x3d => Instr::Store(StoreKind::Narrow { bits: 16, from: W64 }, mem_arg(r)?),
        0x3e => Instr::Store(StoreKind::Narrow { bits: 32, from: W64 }, mem_arg(r)?),
        0x3f => Instr::MemorySize(r.u32("a memory index")?),
        0x40 => Instr::MemoryGrow(r.u32("a memory index")?),
        0x41 => Instr::I32Const(r.i32_leb("an i32 literal")?),
        0x42 => Instr::I64Const(r.i64_leb(64, "an i64 literal")?),
        0x43 => Instr::F32Const(r.f32_bits()?),
        0x44 => Instr::F64Const(r.f64_bits()?),

        0x45 => Instr::Int(I::Eqz, W32),
        0x46 => Instr::Int(I::Eq, W32),
        0x47 => Instr::Int(I::Ne, W32),
        0x48 => Instr::Int(I::LtS, W32),
        0x49 => Instr::Int(I::LtU, W32),
        0x4a => Instr::Int(I::GtS, W32),
        0x4b => Instr::Int(I::GtU, W32),
        0x4c => Instr::Int(I::LeS, W32),
        0x4d => Instr::Int(I::LeU, W32),
        0x4e => Instr::Int(I::GeS, W32),
        0x4f => Instr::Int(I::GeU, W32),
        0x50 => Instr::Int(I::Eqz, W64),
        0x51 => Instr::Int(I::Eq, W64),
        0x52 => Instr::Int(I::Ne, W64),
        0x53 => Instr::Int(I::LtS, W64),
        0x54 => Instr::Int(I::LtU, W64),
        0x55 => Instr::Int(I::GtS, W64),
        0x56 => Instr::Int(I::GtU, W64),
        0x57 => Instr::Int(I::LeS, W64),
        0x58 => Instr::Int(I::LeU, W64),
        0x59 => Instr::Int(I::GeS, W64),
        0x5a => Instr::Int(I::GeU, W64),
        0x5b => Instr::Float(F::Eq, W32),
        0x5c => Instr::Float(F::Ne, W32),
        0x5d => Instr::Float(F::Lt, W32),
        0x5e => Instr::Float(F::Gt, W32),
        0x5f => Instr::Float(F::Le, W32),
        0x60 => Instr::Float(F::Ge, W32),
        0x61 => Instr::Float(F::Eq, W64),
        0x62 => Instr::Float(F::Ne, W64),
        0x63 => Instr::Float(F::Lt, W64),
        0x64 => Instr::Float(F::Gt, W64),
        0x65 => Instr::Float(F::Le, W64),
        0x66 => Instr::Float(F::Ge, W64),

        0x67 => Instr::Int(I::Clz, W32),
        0x68 => Instr::Int(I::Ctz, W32),
        0x69 => Instr::Int(I::Popcnt, W32),
        0x6a => Instr::Int(I::Add, W32),
        0x6b => Instr::Int(I::Sub, W32),
        0x6c => Instr::Int(I::Mul, W32),
        0x6d => Instr::Int(I::DivS, W32),
        0x6e => Instr::Int(I::DivU, W32),
        0x6f => Instr::Int(I::RemS, W32),
        0x70 => Instr::Int(I::RemU, W32),
        0x71 => Instr::Int(I::And, W32),
        0x72 => Instr::Int(I::Or, W32),
        0x73 => Instr::Int(I::Xor, W32),
        0x74 => Instr::Int(I::Shl, W32),
        0x75 => Instr::Int(I::ShrS, W32),
        0x76 => Instr::Int(I::ShrU, W32),
        0x77 => Instr::Int(I::Rotl, W32),
        0x78 => Instr::Int(I::Rotr, W32),
        0x79 => Instr::Int(I::Clz, W64),
        0x7a => Instr::Int(I::Ctz, W64),
        0x7b => Instr::Int(I::Popcnt, W64),
        0x7c => Instr::Int(I::Add, W64),
        0x7d => Instr::Int(I::Sub, W64),
        0x7e => Instr::Int(I::Mul, W64),
        0x7f => Instr::Int(I::DivS, W64),
        0x80 => Instr::Int(I::DivU, W64),
        0x81 => Instr::Int(I::RemS, W64),
        0x82 => Instr::Int(I::RemU, W64),
        0x83 => Instr::Int(I::And, W64),
        0x84 => Instr::Int(I::Or, W64),
        0x85 => Instr::Int(I::Xor, W64),
        0x86 => Instr::Int(I::Shl, W64),
        0x87 => Instr::Int(I::ShrS, W64),
        0x88 => Instr::Int(I::ShrU, W64),
        0x89 => Instr::Int(I::Rotl, W64),
        0x8a => Instr::Int(I::Rotr, W64),

        0x8b => Instr::Float(F::Abs, W32),
        0x8c => Instr::Float(F::Neg, W32),
        0x8d => Instr::Float(F::Ceil, W32),
        0x8e => Instr::Float(F::Floor, W32),
        0x8f => Instr::Float(F::Trunc, W32),
        0x90 => Instr::Float(F::Nearest, W32),
        0x91 => Instr::Float(F::Sqrt, W32),
        0x92 => Instr::Float(F::Add, W32),
        0x93 => Instr::Float(F::Sub, W32),
        0x94 => Instr::Float(F::Mul, W32),
        0x95 => Instr::Float(F::Div, W32),
        0x96 => Instr::Float(F::Min, W32),
        0x97 => Instr::Float(F::Max, W32),
        0x98 => Instr::Float(F::Copysign, W32),
        0x99 => Instr::Float(F::Abs, W64),
        0x9a => Instr::Float(F::Neg, W64),
        0x9b => Instr::Float(F::Ceil, W64),
        0x9c => Instr::Float(F::Floor, W64),
        0x9d => Instr::Float(F::Trunc, W64),
        0x9e => Instr::Float(F::Nearest, W64),
        0x9f => Instr::Float(F::Sqrt, W64),
        0xa0 => Instr::Float(F::Add, W64),
        0xa1 => Instr::Float(F::Sub, W64),
        0xa2 => Instr::Float(F::Mul, W64),
        0xa3 => Instr::Float(F::Div, W64),
        0xa4 => Instr::Float(F::Min, W64),
        0xa5 => Instr::Float(F::Max, W64),
        0xa6 => Instr::Float(F::Copysign, W64),

        0xa7 => Instr::Cvt(I32WrapI64),
        0xa8 => Instr::Cvt(TruncF { from: W32, to: W32, signed: true }),
        0xa9 => Instr::Cvt(TruncF { from: W32, to: W32, signed: false }),
        0xaa => Instr::Cvt(TruncF { from: W64, to: W32, signed: true }),
        0xab => Instr::Cvt(TruncF { from: W64, to: W32, signed: false }),
        0xac => Instr::Cvt(I64ExtendI32 { signed: true }),
        0xad => Instr::Cvt(I64ExtendI32 { signed: false }),
        0xae => Instr::Cvt(TruncF { from: W32, to: W64, signed: true }),
        0xaf => Instr::Cvt(TruncF { from: W32, to: W64, signed: false }),
        0xb0 => Instr::Cvt(TruncF { from: W64, to: W64, signed: true }),
        0xb1 => Instr::Cvt(TruncF { from: W64, to: W64, signed: false }),
        0xb2 => Instr::Cvt(ConvertI { from: W32, to: W32, signed: true }),
        0xb3 => Instr::Cvt(ConvertI { from: W32, to: W32, signed: false }),
        0xb4 => Instr::Cvt(ConvertI { from: W64, to: W32, signed: true }),
        0xb5 => Instr::Cvt(ConvertI { from: W64, to: W32, signed: false }),
        0xb6 => Instr::Cvt(F32DemoteF64),
        0xb7 => Instr::Cvt(ConvertI { from: W32, to: W64, signed: true }),
        0xb8 => Instr::Cvt(ConvertI { from: W32, to: W64, signed: false }),
        0xb9 => Instr::Cvt(ConvertI { from: W64, to: W64, signed: true }),
        0xba => Instr::Cvt(ConvertI { from: W64, to: W64, signed: false }),
        0xbb => Instr::Cvt(F64PromoteF32),
        0xbc => Instr::Cvt(I32ReinterpretF32),
        0xbd => Instr::Cvt(I64ReinterpretF64),
        0xbe => Instr::Cvt(F32ReinterpretI32),
        0xbf => Instr::Cvt(F64ReinterpretI64),

        0xc0 => Instr::Int(I::Extend(8), W32),
        0xc1 => Instr::Int(I::Extend(16), W32),
        0xc2 => Instr::Int(I::Extend(8), W64),
        0xc3 => Instr::Int(I::Extend(16), W64),
        0xc4 => Instr::Int(I::Extend(32), W64),

        0xd0 => Instr::RefNull(r.val_ty()?),
        0xd1 => Instr::RefIsNull,
        0xd2 => Instr::RefFunc(r.u32("a function index")?),

        0xfc => {
            let sub = r.u32("a bulk-memory opcode")?;
            match sub {
                0 => Instr::Cvt(TruncSatF { from: W32, to: W32, signed: true }),
                1 => Instr::Cvt(TruncSatF { from: W32, to: W32, signed: false }),
                2 => Instr::Cvt(TruncSatF { from: W64, to: W32, signed: true }),
                3 => Instr::Cvt(TruncSatF { from: W64, to: W32, signed: false }),
                4 => Instr::Cvt(TruncSatF { from: W32, to: W64, signed: true }),
                5 => Instr::Cvt(TruncSatF { from: W32, to: W64, signed: false }),
                6 => Instr::Cvt(TruncSatF { from: W64, to: W64, signed: true }),
                7 => Instr::Cvt(TruncSatF { from: W64, to: W64, signed: false }),
                8 => {
                    let seg = r.u32("a data segment index")?;
                    let memory = r.u32("a memory index")?;
                    Instr::MemoryInit { seg, memory }
                }
                9 => Instr::DataDrop(r.u32("a data segment index")?),
                10 => {
                    let dst = r.u32("a memory index")?;
                    let src = r.u32("a memory index")?;
                    Instr::MemoryCopy { dst, src }
                }
                11 => Instr::MemoryFill(r.u32("a memory index")?),
                12 => {
                    let elem = r.u32("an element segment index")?;
                    let table = r.u32("a table index")?;
                    Instr::TableInit { elem, table }
                }
                13 => Instr::ElemDrop(r.u32("an element segment index")?),
                14 => {
                    let dst = r.u32("a table index")?;
                    let src = r.u32("a table index")?;
                    Instr::TableCopy { dst, src }
                }
                15 => Instr::TableGrow(r.u32("a table index")?),
                16 => Instr::TableSize(r.u32("a table index")?),
                17 => Instr::TableFill(r.u32("a table index")?),
                other => {
                    return Err(Refusal::at(at, format!("a bulk-memory opcode this compiler does not build: 0xfc {other}")))
                }
            }
        }
        0xfd => {
            let sub = r.u32("a vector opcode")?;
            simd(r, m, at, sub)?
        }
        0xfe => {
            let sub = r.u32("an atomic opcode")?;
            atomic(r, at, sub)?
        }
        0xfb => return Err(Refusal::at(at, "a garbage-collection instruction: this compiler does not build the GC proposal")),
        0x08 => Instr::Throw(r.u32("a tag index")?),
        0x0a => Instr::ThrowRef,
        0x1f => {
            let bt = block_ty(r)?;
            let n = r.u32("a catch clause count")?;
            let mut clauses = Vec::with_capacity(n as usize);
            for _ in 0..n {
                let k = r.p;
                let kind = r.byte("a catch clause")?;
                let clause = match kind {
                    0x00 => Catch::Tag { tag: r.u32("a tag index")?, label: r.u32("a branch depth")?, with_ref: false },
                    0x01 => Catch::Tag { tag: r.u32("a tag index")?, label: r.u32("a branch depth")?, with_ref: true },
                    0x02 => Catch::All { label: r.u32("a branch depth")?, with_ref: false },
                    0x03 => Catch::All { label: r.u32("a branch depth")?, with_ref: true },
                    other => {
                        return Err(Refusal::at(k, format!("a catch clause this compiler does not know: 0x{other:02x}")))
                    }
                };
                clauses.push(clause);
            }
            m.catches.push(clauses);
            Instr::TryTable(bt, m.catches.len() as u32 - 1)
        }
        // The shape the proposal shipped with and then replaced. `try_table`
        // above is what a toolchain emits today; the older `try`/`catch` pair
        // needs a second unwinder shape for nothing, so it is refused by name.
        0x06 | 0x07 | 0x09 | 0x18 | 0x19 => {
            return Err(Refusal::at(at, format!("the legacy exception-handling instructions, which `try_table` replaced (opcode 0x{op:02x}); build with the current proposal")))
        }
        0x12 => Instr::ReturnCall(r.u32("a function index")?),
        0x13 => {
            let ty = r.u32("a type index")?;
            let table = r.u32("a table index")?;
            Instr::ReturnCallIndirect { ty, table }
        }
        other => {
            return Err(Refusal::at(at, format!("an instruction this compiler does not know: opcode 0x{other:02x}")))
        }
    };
    Ok(i)
}

// ------------------------------------------------------------------ vectors
//
// Two hundred and thirty-six opcodes behind one prefix, and every one of them
// is a lane shape and an operation. Decoding them into that pair rather than
// into one variant each is what keeps the translation a table too: `i8x16.add`
// and `i64x2.add` differ in the shape and in nothing else.

/// The lane shapes in the order the comparison and splat blocks run through
/// them.
const SPLAT_SHAPES: [Shape; 6] =
    [Shape::I8x16, Shape::I16x8, Shape::I32x4, Shape::I64x2, Shape::F32x4, Shape::F64x2];

/// The integer comparisons, in the order every integer shape lists them.
const ICMP: [(VCmp, bool); 10] = [
    (VCmp::Eq, true),
    (VCmp::Ne, true),
    (VCmp::Lt, true),
    (VCmp::Lt, false),
    (VCmp::Gt, true),
    (VCmp::Gt, false),
    (VCmp::Le, true),
    (VCmp::Le, false),
    (VCmp::Ge, true),
    (VCmp::Ge, false),
];

const FCMP: [VCmp; 6] = [VCmp::Eq, VCmp::Ne, VCmp::Lt, VCmp::Gt, VCmp::Le, VCmp::Ge];

/// The block every integer shape repeats: the shifts, the adds and the
/// saturating pairs, at the offset the shape's block begins.
fn int_block(shape: Shape, k: u32) -> Option<SimdOp> {
    use SimdOp::{Binary, Shift};
    Some(match k {
        0 => Shift { shape, op: VShift::Shl },
        1 => Shift { shape, op: VShift::ShrS },
        2 => Shift { shape, op: VShift::ShrU },
        3 => Binary { shape, op: VBin::Add },
        4 => Binary { shape, op: VBin::AddSatS },
        5 => Binary { shape, op: VBin::AddSatU },
        6 => Binary { shape, op: VBin::Sub },
        7 => Binary { shape, op: VBin::SubSatS },
        8 => Binary { shape, op: VBin::SubSatU },
        _ => return None,
    })
}

/// The float block every float shape repeats, at its own offset.
fn float_block(shape: Shape, k: u32) -> Option<SimdOp> {
    use SimdOp::{Binary, Unary};
    Some(match k {
        0 => Unary { shape, op: VUn::Abs },
        1 => Unary { shape, op: VUn::Neg },
        3 => Unary { shape, op: VUn::Sqrt },
        4 => Binary { shape, op: VBin::Add },
        5 => Binary { shape, op: VBin::Sub },
        6 => Binary { shape, op: VBin::Mul },
        7 => Binary { shape, op: VBin::Div },
        8 => Binary { shape, op: VBin::FMin },
        9 => Binary { shape, op: VBin::FMax },
        10 => Binary { shape, op: VBin::PMin },
        11 => Binary { shape, op: VBin::PMax },
        _ => return None,
    })
}

/// The threads proposal's opcodes, under the `0xfe` prefix.
///
/// Every read-modify-write comes in seven widths in one order, `i32`,
/// `i64`, and then the narrow forms `i32` from 8 and 16 bits and `i64` from
/// 8, 16 and 32, so one table of that order serves the seven operations.
fn atomic(r: &mut Reader<'_>, at: usize, sub: u32) -> WResult<Instr> {
    use Width::{W32, W64};
    fn widths(k: u32) -> (Width, u32) {
        match k {
            0 => (W32, 32),
            1 => (W64, 64),
            2 => (W32, 8),
            3 => (W32, 16),
            4 => (W64, 8),
            5 => (W64, 16),
            _ => (W64, 32),
        }
    }
    Ok(match sub {
        0x00 => Instr::AtomicNotify(mem_arg(r)?),
        0x01 => Instr::AtomicWait(W32, mem_arg(r)?),
        0x02 => Instr::AtomicWait(W64, mem_arg(r)?),
        0x03 => {
            let flag = r.byte("a fence")?;
            if flag != 0 {
                return Err(Refusal::at(at, format!("an `atomic.fence` with a flag this compiler does not know: 0x{flag:02x}")));
            }
            Instr::AtomicFence
        }
        0x10..=0x16 => {
            let (to, bits) = widths(sub - 0x10);
            let kind = match (to, bits) {
                (W32, 32) => LoadKind::I32,
                (W64, 64) => LoadKind::I64,
                _ => LoadKind::Narrow { bits, signed: false, to },
            };
            Instr::AtomicLoad(kind, mem_arg(r)?)
        }
        0x17..=0x1d => {
            let (from, bits) = widths(sub - 0x17);
            let kind = match (from, bits) {
                (W32, 32) => StoreKind::I32,
                (W64, 64) => StoreKind::I64,
                _ => StoreKind::Narrow { bits, from },
            };
            Instr::AtomicStore(kind, mem_arg(r)?)
        }
        0x1e..=0x4e => {
            let k = sub - 0x1e;
            let op = match k / 7 {
                0 => RmwOp::Add,
                1 => RmwOp::Sub,
                2 => RmwOp::And,
                3 => RmwOp::Or,
                4 => RmwOp::Xor,
                5 => RmwOp::Xchg,
                _ => RmwOp::Cmpxchg,
            };
            let (width, bits) = widths(k % 7);
            Instr::AtomicRmw { op, width, bits, arg: mem_arg(r)? }
        }
        other => return Err(Refusal::at(at, format!("an atomic opcode this compiler does not know: 0xfe {other}"))),
    })
}

#[expect(clippy::too_many_lines, reason = "one arm per opcode is the table")]
fn simd(r: &mut Reader<'_>, m: &mut Module, at: usize, sub: u32) -> WResult<Instr> {
    use SimdOp as S;
    use Shape::{F32x4, F64x2, I16x8, I32x4, I64x2, I8x16};
    let lane = |r: &mut Reader<'_>| -> WResult<u8> { r.byte("a lane index") };
    let op = match sub {
        0 => S::Load(VLoad::Full, mem_arg(r)?),
        1..=6 => {
            let bits = match sub {
                1 | 2 => 8,
                3 | 4 => 16,
                _ => 32,
            };
            S::Load(VLoad::Extend { bits, signed: sub % 2 == 1 }, mem_arg(r)?)
        }
        7..=10 => S::Load(VLoad::Splat { bits: 8 << (sub - 7) }, mem_arg(r)?),
        11 => S::Store(mem_arg(r)?),
        12 => {
            let b = r.bytes(16, "a v128 literal")?;
            let mut v = [0u8; 16];
            v.copy_from_slice(b);
            m.v128s.push(v);
            S::Const(m.v128s.len() as u32 - 1)
        }
        13 => {
            let b = r.bytes(16, "a shuffle mask")?;
            let mut v = [0u8; 16];
            v.copy_from_slice(b);
            if v.iter().any(|&x| x >= 32) {
                return Err(Refusal::at(at, "a shuffle naming a lane that is not in either operand"));
            }
            m.shuffles.push(v);
            S::Shuffle(m.shuffles.len() as u32 - 1)
        }
        14 => S::Swizzle,
        15..=20 => S::Splat(SPLAT_SHAPES[(sub - 15) as usize]),
        21 => S::ExtractLane { shape: I8x16, lane: lane(r)?, signed: true },
        22 => S::ExtractLane { shape: I8x16, lane: lane(r)?, signed: false },
        23 => S::ReplaceLane { shape: I8x16, lane: lane(r)? },
        24 => S::ExtractLane { shape: I16x8, lane: lane(r)?, signed: true },
        25 => S::ExtractLane { shape: I16x8, lane: lane(r)?, signed: false },
        26 => S::ReplaceLane { shape: I16x8, lane: lane(r)? },
        27 => S::ExtractLane { shape: I32x4, lane: lane(r)?, signed: true },
        28 => S::ReplaceLane { shape: I32x4, lane: lane(r)? },
        29 => S::ExtractLane { shape: I64x2, lane: lane(r)?, signed: true },
        30 => S::ReplaceLane { shape: I64x2, lane: lane(r)? },
        31 => S::ExtractLane { shape: F32x4, lane: lane(r)?, signed: true },
        32 => S::ReplaceLane { shape: F32x4, lane: lane(r)? },
        33 => S::ExtractLane { shape: F64x2, lane: lane(r)?, signed: true },
        34 => S::ReplaceLane { shape: F64x2, lane: lane(r)? },
        35..=64 => {
            let shape = [I8x16, I16x8, I32x4][((sub - 35) / 10) as usize];
            let (op, signed) = ICMP[((sub - 35) % 10) as usize];
            S::Cmp { shape, op, signed }
        }
        65..=76 => {
            let shape = if sub < 71 { F32x4 } else { F64x2 };
            S::Cmp { shape, op: FCMP[((sub - 65) % 6) as usize], signed: true }
        }
        77 => S::Bit(VBit::Not),
        78 => S::Bit(VBit::And),
        79 => S::Bit(VBit::AndNot),
        80 => S::Bit(VBit::Or),
        81 => S::Bit(VBit::Xor),
        82 => S::Bit(VBit::Bitselect),
        83 => S::AnyTrue,
        84..=87 => {
            let arg = mem_arg(r)?;
            S::LoadLane { bits: 8 << (sub - 84), lane: lane(r)?, arg }
        }
        88..=91 => {
            let arg = mem_arg(r)?;
            S::StoreLane { bits: 8 << (sub - 88), lane: lane(r)?, arg }
        }
        92 => S::Load(VLoad::Zero { bits: 32 }, mem_arg(r)?),
        93 => S::Load(VLoad::Zero { bits: 64 }, mem_arg(r)?),
        94 => S::Cvt(VCvt::F32x4DemoteF64x2Zero),
        95 => S::Cvt(VCvt::F64x2PromoteLowF32x4),
        96 => S::Unary { shape: I8x16, op: VUn::Abs },
        97 => S::Unary { shape: I8x16, op: VUn::Neg },
        98 => S::Unary { shape: I8x16, op: VUn::Popcnt },
        99 => S::AllTrue(I8x16),
        100 => S::Bitmask(I8x16),
        101 => S::Narrow { to: I8x16, signed: true },
        102 => S::Narrow { to: I8x16, signed: false },
        103 => S::Unary { shape: F32x4, op: VUn::Ceil },
        104 => S::Unary { shape: F32x4, op: VUn::Floor },
        105 => S::Unary { shape: F32x4, op: VUn::Trunc },
        106 => S::Unary { shape: F32x4, op: VUn::Nearest },
        107..=115 => int_block(I8x16, sub - 107).expect("the block is nine wide"),
        116 => S::Unary { shape: F64x2, op: VUn::Ceil },
        117 => S::Unary { shape: F64x2, op: VUn::Floor },
        118 => S::Binary { shape: I8x16, op: VBin::MinS },
        119 => S::Binary { shape: I8x16, op: VBin::MinU },
        120 => S::Binary { shape: I8x16, op: VBin::MaxS },
        121 => S::Binary { shape: I8x16, op: VBin::MaxU },
        122 => S::Unary { shape: F64x2, op: VUn::Trunc },
        123 => S::Binary { shape: I8x16, op: VBin::AvgrU },
        124 => S::ExtAddPairwise { to: I16x8, signed: true },
        125 => S::ExtAddPairwise { to: I16x8, signed: false },
        126 => S::ExtAddPairwise { to: I32x4, signed: true },
        127 => S::ExtAddPairwise { to: I32x4, signed: false },
        128 => S::Unary { shape: I16x8, op: VUn::Abs },
        129 => S::Unary { shape: I16x8, op: VUn::Neg },
        130 => S::Q15MulrSat,
        131 => S::AllTrue(I16x8),
        132 => S::Bitmask(I16x8),
        133 => S::Narrow { to: I16x8, signed: true },
        134 => S::Narrow { to: I16x8, signed: false },
        135 => S::Extend { to: I16x8, high: false, signed: true },
        136 => S::Extend { to: I16x8, high: true, signed: true },
        137 => S::Extend { to: I16x8, high: false, signed: false },
        138 => S::Extend { to: I16x8, high: true, signed: false },
        139..=147 => int_block(I16x8, sub - 139).expect("the block is nine wide"),
        148 => S::Unary { shape: F64x2, op: VUn::Nearest },
        149 => S::Binary { shape: I16x8, op: VBin::Mul },
        150 => S::Binary { shape: I16x8, op: VBin::MinS },
        151 => S::Binary { shape: I16x8, op: VBin::MinU },
        152 => S::Binary { shape: I16x8, op: VBin::MaxS },
        153 => S::Binary { shape: I16x8, op: VBin::MaxU },
        155 => S::Binary { shape: I16x8, op: VBin::AvgrU },
        156 => S::ExtMul { to: I16x8, high: false, signed: true },
        157 => S::ExtMul { to: I16x8, high: true, signed: true },
        158 => S::ExtMul { to: I16x8, high: false, signed: false },
        159 => S::ExtMul { to: I16x8, high: true, signed: false },
        160 => S::Unary { shape: I32x4, op: VUn::Abs },
        161 => S::Unary { shape: I32x4, op: VUn::Neg },
        163 => S::AllTrue(I32x4),
        164 => S::Bitmask(I32x4),
        167 => S::Extend { to: I32x4, high: false, signed: true },
        168 => S::Extend { to: I32x4, high: true, signed: true },
        169 => S::Extend { to: I32x4, high: false, signed: false },
        170 => S::Extend { to: I32x4, high: true, signed: false },
        171 => S::Shift { shape: I32x4, op: VShift::Shl },
        172 => S::Shift { shape: I32x4, op: VShift::ShrS },
        173 => S::Shift { shape: I32x4, op: VShift::ShrU },
        174 => S::Binary { shape: I32x4, op: VBin::Add },
        177 => S::Binary { shape: I32x4, op: VBin::Sub },
        181 => S::Binary { shape: I32x4, op: VBin::Mul },
        182 => S::Binary { shape: I32x4, op: VBin::MinS },
        183 => S::Binary { shape: I32x4, op: VBin::MinU },
        184 => S::Binary { shape: I32x4, op: VBin::MaxS },
        185 => S::Binary { shape: I32x4, op: VBin::MaxU },
        186 => S::Dot,
        188 => S::ExtMul { to: I32x4, high: false, signed: true },
        189 => S::ExtMul { to: I32x4, high: true, signed: true },
        190 => S::ExtMul { to: I32x4, high: false, signed: false },
        191 => S::ExtMul { to: I32x4, high: true, signed: false },
        192 => S::Unary { shape: I64x2, op: VUn::Abs },
        193 => S::Unary { shape: I64x2, op: VUn::Neg },
        195 => S::AllTrue(I64x2),
        196 => S::Bitmask(I64x2),
        199 => S::Extend { to: I64x2, high: false, signed: true },
        200 => S::Extend { to: I64x2, high: true, signed: true },
        201 => S::Extend { to: I64x2, high: false, signed: false },
        202 => S::Extend { to: I64x2, high: true, signed: false },
        203 => S::Shift { shape: I64x2, op: VShift::Shl },
        204 => S::Shift { shape: I64x2, op: VShift::ShrS },
        205 => S::Shift { shape: I64x2, op: VShift::ShrU },
        206 => S::Binary { shape: I64x2, op: VBin::Add },
        209 => S::Binary { shape: I64x2, op: VBin::Sub },
        213 => S::Binary { shape: I64x2, op: VBin::Mul },
        214 => S::Cmp { shape: I64x2, op: VCmp::Eq, signed: true },
        215 => S::Cmp { shape: I64x2, op: VCmp::Ne, signed: true },
        216 => S::Cmp { shape: I64x2, op: VCmp::Lt, signed: true },
        217 => S::Cmp { shape: I64x2, op: VCmp::Gt, signed: true },
        218 => S::Cmp { shape: I64x2, op: VCmp::Le, signed: true },
        219 => S::Cmp { shape: I64x2, op: VCmp::Ge, signed: true },
        220 => S::ExtMul { to: I64x2, high: false, signed: true },
        221 => S::ExtMul { to: I64x2, high: true, signed: true },
        222 => S::ExtMul { to: I64x2, high: false, signed: false },
        223 => S::ExtMul { to: I64x2, high: true, signed: false },
        224..=235 => float_block(F32x4, sub - 224)
            .ok_or_else(|| Refusal::at(at, format!("a vector opcode this compiler does not know: 0xfd {sub}")))?,
        236..=247 => float_block(F64x2, sub - 236)
            .ok_or_else(|| Refusal::at(at, format!("a vector opcode this compiler does not know: 0xfd {sub}")))?,
        248 => S::Cvt(VCvt::TruncSatF32x4(true)),
        249 => S::Cvt(VCvt::TruncSatF32x4(false)),
        250 => S::Cvt(VCvt::ConvertI32x4(true)),
        251 => S::Cvt(VCvt::ConvertI32x4(false)),
        252 => S::Cvt(VCvt::TruncSatF64x2Zero(true)),
        253 => S::Cvt(VCvt::TruncSatF64x2Zero(false)),
        254 => S::Cvt(VCvt::ConvertLowI32x4(true)),
        255 => S::Cvt(VCvt::ConvertLowI32x4(false)),
        // The relaxed proposal, whose whole point is that an implementation
        // may answer either of two results. A compiler that picked one would
        // be making the program's answer depend on which host it ran on, and
        // this project's contract is that it does not.
        0x100..=0x115 => {
            return Err(Refusal::at(at, format!("a relaxed-SIMD instruction, whose result the specification leaves to the host: 0xfd {sub}")))
        }
        other => {
            return Err(Refusal::at(at, format!("a vector opcode this compiler does not know: 0xfd {other}")))
        }
    };
    Ok(Instr::Simd(op))
}

#[cfg(test)]
mod tests {
    use super::parse;

    #[test]
    fn a_component_is_refused_by_name() {
        let component = b"\0asm\x0d\x00\x01\x00";
        let e = parse(component).expect_err("a component is not a core module");
        assert_eq!(e.offset, 4);
        assert!(e.what.contains("a component rather than a core module"), "{}", e.what);
    }

    #[test]
    fn a_version_this_reader_does_not_know_is_named() {
        let e = parse(b"\0asm\x02\x00\x00\x00").expect_err("version 2 is not read");
        assert!(e.what.contains("version this compiler does not know: 2"), "{}", e.what);
    }
}
