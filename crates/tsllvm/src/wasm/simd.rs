//! The vector proposal, as LLVM's own vectors.
//!
//! Everything here is one bitcast and one instruction. A `v128` is carried as
//! `<16 x i8>` and each instruction reads it at the lane shape its name gives,
//! which is the only reason the two hundred and thirty-six opcodes are not two
//! hundred and thirty-six arms: `i8x16.add` and `i64x2.add` differ in the
//! shape and in nothing else.
//!
//! Nothing is a library call. LLVM has `sadd.sat`, `smin`, `fshl`, `ctpop` and
//! `fptosi.sat` over vectors, and a target that has the instruction gets the
//! instruction; a target that does not gets the expansion the backend writes,
//! which is what an interpreter would have had to write by hand.

use super::emit::Gen;
use super::*;

/// The canonical carrier. Every value on the operand stack is this, and a
/// shape is a bitcast at the instruction that reads it.
const V: &str = "<16 x i8>";

/// A vector of `n` copies of `text`, for a constant operand.
fn splat_const(shape: Shape, text: &str) -> String {
    let lane = shape.lane();
    let one = format!("{lane} {text}");
    let parts: Vec<&str> = vec![one.as_str(); shape.lanes() as usize];
    format!("<{}>", parts.join(", "))
}

/// A shuffle mask, as the `<n x i32>` constant `shufflevector` takes.
fn mask(indices: &[u32]) -> String {
    let parts: Vec<String> = indices.iter().map(|i| format!("i32 {i}")).collect();
    format!("<{}>", parts.join(", "))
}

impl Gen<'_> {
    fn as_shape(&mut self, v: &str, s: Shape) -> String {
        if s.ll() == V {
            return v.to_string();
        }
        let t = self.t();
        self.line(format!("{t} = bitcast {V} {v} to {}", s.ll()));
        t
    }

    fn from_shape(&mut self, v: &str, s: Shape) -> String {
        if s.ll() == V {
            return v.to_string();
        }
        let t = self.t();
        self.line(format!("{t} = bitcast {} {v} to {V}", s.ll()));
        t
    }

    fn push_v(&mut self, v: String) {
        self.push(v, ValTy::V128);
    }

    /// Pops a vector and reads it at `s`.
    fn pop_as(&mut self, s: Shape) -> WResult<String> {
        let v = self.pop_t(ValTy::V128)?;
        Ok(self.as_shape(&v.v, s))
    }

    fn pop_two_as(&mut self, s: Shape) -> WResult<(String, String)> {
        let b = self.pop_t(ValTy::V128)?;
        let a = self.pop_t(ValTy::V128)?;
        let av = self.as_shape(&a.v, s);
        let bv = self.as_shape(&b.v, s);
        Ok((av, bv))
    }

    fn vintr(&mut self, name: &str, ll: &str, args: &[&str]) -> String {
        let sig: Vec<&str> = args.iter().map(|_| ll).collect();
        self.intr.insert(format!("declare {ll} @{name}({})", sig.join(", ")));
        let call: Vec<String> = args.iter().map(|a| format!("{ll} {a}")).collect();
        let t = self.t();
        self.line(format!("{t} = call {ll} @{name}({})", call.join(", ")));
        t
    }

    /// `llvm.<name>.v<n><lane>`, which is how a vector intrinsic is spelled.
    fn vname(name: &str, s: Shape) -> String {
        let lane = match s {
            Shape::F32x4 => "f32".to_string(),
            Shape::F64x2 => "f64".to_string(),
            other => format!("i{}", other.bits()),
        };
        format!("llvm.{name}.v{}{lane}", s.lanes())
    }

    pub(super) fn simd(&mut self, op: SimdOp) -> WResult<()> {
        match op {
            SimdOp::Const(k) => {
                let bytes = self.m.v128s[k as usize];
                let parts: Vec<String> =
                    bytes.iter().map(|b| format!("i8 {}", *b as i8)).collect();
                self.push_v(format!("<{}>", parts.join(", ")));
            }
            SimdOp::Shuffle(k) => {
                let m = self.m.shuffles[k as usize];
                let b = self.pop_t(ValTy::V128)?;
                let a = self.pop_t(ValTy::V128)?;
                let idx: Vec<u32> = m.iter().map(|&x| u32::from(x)).collect();
                let t = self.t();
                self.line(format!(
                    "{t} = shufflevector {V} {}, {V} {}, <16 x i32> {}",
                    a.v,
                    b.v,
                    mask(&idx)
                ));
                self.push_v(t);
            }
            SimdOp::Swizzle => self.swizzle()?,
            SimdOp::Splat(s) => self.splat(s)?,
            SimdOp::ExtractLane { shape, lane, signed } => self.extract(shape, lane, signed)?,
            SimdOp::ReplaceLane { shape, lane } => self.replace(shape, lane)?,
            SimdOp::Cmp { shape, op, signed } => self.vcmp(shape, op, signed)?,
            SimdOp::Unary { shape, op } => self.vunary(shape, op)?,
            SimdOp::Binary { shape, op } => self.vbinary(shape, op)?,
            SimdOp::Shift { shape, op } => self.vshift(shape, op)?,
            SimdOp::Bit(b) => self.bitwise(b)?,
            SimdOp::AnyTrue => {
                let v = self.pop_t(ValTy::V128)?;
                let w = self.t();
                self.line(format!("{w} = bitcast {V} {} to i128", v.v));
                let c = self.t();
                self.line(format!("{c} = icmp ne i128 {w}, 0"));
                let r = self.t();
                self.line(format!("{r} = zext i1 {c} to i32"));
                self.push(r, ValTy::I32);
            }
            SimdOp::AllTrue(s) => {
                let a = self.pop_as(s)?;
                let c = self.t();
                self.line(format!("{c} = icmp eq {} {a}, zeroinitializer", s.ll()));
                let b = self.t();
                self.line(format!("{b} = bitcast <{} x i1> {c} to i{}", s.lanes(), s.lanes()));
                let z = self.t();
                self.line(format!("{z} = icmp eq i{} {b}, 0", s.lanes()));
                let r = self.t();
                self.line(format!("{r} = zext i1 {z} to i32"));
                self.push(r, ValTy::I32);
            }
            SimdOp::Bitmask(s) => {
                let a = self.pop_as(s)?;
                let c = self.t();
                self.line(format!("{c} = icmp slt {} {a}, zeroinitializer", s.ll()));
                let b = self.t();
                self.line(format!("{b} = bitcast <{} x i1> {c} to i{}", s.lanes(), s.lanes()));
                let r = self.t();
                self.line(format!("{r} = zext i{} {b} to i32", s.lanes()));
                self.push(r, ValTy::I32);
            }
            SimdOp::Narrow { to, signed } => self.narrow(to, signed)?,
            SimdOp::Extend { to, high, signed } => {
                let from = to.half().expect("an extend names a wider shape");
                let a = self.pop_as(from)?;
                let w = self.widen(&a, from, to, high, signed);
                let out = self.from_shape(&w, to);
                self.push_v(out);
            }
            SimdOp::ExtAddPairwise { to, signed } => self.extadd(to, signed)?,
            SimdOp::ExtMul { to, high, signed } => {
                let from = to.half().expect("an extmul names a wider shape");
                let (a, b) = self.pop_two_as(from)?;
                let wa = self.widen(&a, from, to, high, signed);
                let wb = self.widen(&b, from, to, high, signed);
                let r = self.bin("mul", to.ll(), &wa, &wb);
                let out = self.from_shape(&r, to);
                self.push_v(out);
            }
            SimdOp::Dot => self.dot()?,
            SimdOp::Q15MulrSat => self.q15()?,
            SimdOp::Cvt(c) => self.vconvert(c)?,
            SimdOp::Load(kind, arg) => self.vload(kind, arg)?,
            SimdOp::Store(arg) => {
                let val = self.pop_t(ValTy::V128)?;
                let addr = self.pop_t(self.index_ty(arg.memory))?;
                let p = self.address(&addr, arg, 16)?;
                self.line(format!("store {V} {}, ptr {p}, align 1{}", val.v, self.tbaa_mem));
            }
            SimdOp::LoadLane { bits, lane, arg } => self.load_lane(bits, lane, arg)?,
            SimdOp::StoreLane { bits, lane, arg } => self.store_lane(bits, lane, arg)?,
        }
        Ok(())
    }

    /// `i8x16.swizzle`: each lane of the result is the byte of the first
    /// operand the second names, or zero where it names one past the end.
    fn swizzle(&mut self) -> WResult<()> {
        let s = self.pop_t(ValTy::V128)?;
        let a = self.pop_t(ValTy::V128)?;
        let idx = self.t();
        self.line(format!("{idx} = and {V} {}, {}", s.v, splat_const(Shape::I8x16, "15")));
        let ok = self.t();
        self.line(format!("{ok} = icmp ult {V} {}, {}", s.v, splat_const(Shape::I8x16, "16")));
        let mut acc = "zeroinitializer".to_string();
        for i in 0..16 {
            let k = self.t();
            self.line(format!("{k} = extractelement {V} {idx}, i32 {i}"));
            let b = self.t();
            self.line(format!("{b} = extractelement {V} {}, i8 {k}", a.v));
            let live = self.t();
            self.line(format!("{live} = extractelement <16 x i1> {ok}, i32 {i}"));
            let v = self.t();
            self.line(format!("{v} = select i1 {live}, i8 {b}, i8 0"));
            let n = self.t();
            self.line(format!("{n} = insertelement {V} {acc}, i8 {v}, i32 {i}"));
            acc = n;
        }
        self.push_v(acc);
        Ok(())
    }

    fn splat(&mut self, s: Shape) -> WResult<()> {
        let want = match s {
            Shape::I8x16 | Shape::I16x8 | Shape::I32x4 => ValTy::I32,
            Shape::I64x2 => ValTy::I64,
            Shape::F32x4 => ValTy::F32,
            Shape::F64x2 => ValTy::F64,
        };
        let x = self.pop_t(want)?;
        let lane = s.lane();
        let v = match s {
            Shape::I8x16 | Shape::I16x8 => {
                let t = self.t();
                self.line(format!("{t} = trunc i32 {} to {lane}", x.v));
                t
            }
            _ => x.v,
        };
        let one = self.t();
        self.line(format!("{one} = insertelement {} poison, {lane} {v}, i32 0", s.ll()));
        let zeros: Vec<u32> = vec![0; s.lanes() as usize];
        let all = self.t();
        self.line(format!(
            "{all} = shufflevector {} {one}, {} poison, <{} x i32> {}",
            s.ll(),
            s.ll(),
            s.lanes(),
            mask(&zeros)
        ));
        let out = self.from_shape(&all, s);
        self.push_v(out);
        Ok(())
    }

    fn extract(&mut self, s: Shape, lane: u8, signed: bool) -> WResult<()> {
        let a = self.pop_as(s)?;
        let e = self.t();
        self.line(format!("{e} = extractelement {} {a}, i32 {lane}", s.ll()));
        match s {
            Shape::I8x16 | Shape::I16x8 => {
                let op = if signed { "sext" } else { "zext" };
                let r = self.t();
                self.line(format!("{r} = {op} {} {e} to i32", s.lane()));
                self.push(r, ValTy::I32);
            }
            Shape::I32x4 => self.push(e, ValTy::I32),
            Shape::I64x2 => self.push(e, ValTy::I64),
            Shape::F32x4 => self.push(e, ValTy::F32),
            Shape::F64x2 => self.push(e, ValTy::F64),
        }
        Ok(())
    }

    fn replace(&mut self, s: Shape, lane: u8) -> WResult<()> {
        let want = match s {
            Shape::I8x16 | Shape::I16x8 | Shape::I32x4 => ValTy::I32,
            Shape::I64x2 => ValTy::I64,
            Shape::F32x4 => ValTy::F32,
            Shape::F64x2 => ValTy::F64,
        };
        let x = self.pop_t(want)?;
        let a = self.pop_as(s)?;
        let v = match s {
            Shape::I8x16 | Shape::I16x8 => {
                let t = self.t();
                self.line(format!("{t} = trunc i32 {} to {}", x.v, s.lane()));
                t
            }
            _ => x.v,
        };
        let r = self.t();
        self.line(format!("{r} = insertelement {} {a}, {} {v}, i32 {lane}", s.ll(), s.lane()));
        let out = self.from_shape(&r, s);
        self.push_v(out);
        Ok(())
    }

    fn vcmp(&mut self, s: Shape, op: VCmp, signed: bool) -> WResult<()> {
        let (a, b) = self.pop_two_as(s)?;
        let c = self.t();
        if s.is_float() {
            let pred = match op {
                VCmp::Eq => "oeq",
                VCmp::Ne => "une",
                VCmp::Lt => "olt",
                VCmp::Gt => "ogt",
                VCmp::Le => "ole",
                VCmp::Ge => "oge",
            };
            self.line(format!("{c} = fcmp {pred} {} {a}, {b}", s.ll()));
        } else {
            let pred = match (op, signed) {
                (VCmp::Eq, _) => "eq",
                (VCmp::Ne, _) => "ne",
                (VCmp::Lt, true) => "slt",
                (VCmp::Lt, false) => "ult",
                (VCmp::Gt, true) => "sgt",
                (VCmp::Gt, false) => "ugt",
                (VCmp::Le, true) => "sle",
                (VCmp::Le, false) => "ule",
                (VCmp::Ge, true) => "sge",
                (VCmp::Ge, false) => "uge",
            };
            self.line(format!("{c} = icmp {pred} {} {a}, {b}", s.ll()));
        }
        // A comparison answers all ones or all zeros in the lane it tested,
        // which is what makes `bitselect` over the result work.
        let out = s.as_int();
        let w = self.t();
        self.line(format!("{w} = sext <{} x i1> {c} to {}", s.lanes(), out.ll()));
        let v = self.from_shape(&w, out);
        self.push_v(v);
        Ok(())
    }

    fn vunary(&mut self, s: Shape, op: VUn) -> WResult<()> {
        let a = self.pop_as(s)?;
        let ll = s.ll();
        let r = match op {
            VUn::Neg if s.is_float() => {
                let t = self.t();
                self.line(format!("{t} = fneg {ll} {a}"));
                t
            }
            VUn::Neg => self.bin("sub", ll, "zeroinitializer", &a),
            VUn::Abs if s.is_float() => {
                let n = Self::vname("fabs", s);
                self.vintr(&n, ll, &[&a])
            }
            VUn::Abs => {
                let n = Self::vname("abs", s);
                self.intr.insert(format!("declare {ll} @{n}({ll}, i1)"));
                let t = self.t();
                self.line(format!("{t} = call {ll} @{n}({ll} {a}, i1 false)"));
                t
            }
            VUn::Popcnt => {
                let n = Self::vname("ctpop", s);
                self.vintr(&n, ll, &[&a])
            }
            VUn::Sqrt => {
                let n = Self::vname("sqrt", s);
                self.vintr(&n, ll, &[&a])
            }
            VUn::Ceil => {
                let n = Self::vname("ceil", s);
                self.vintr(&n, ll, &[&a])
            }
            VUn::Floor => {
                let n = Self::vname("floor", s);
                self.vintr(&n, ll, &[&a])
            }
            VUn::Trunc => {
                let n = Self::vname("trunc", s);
                self.vintr(&n, ll, &[&a])
            }
            VUn::Nearest => {
                let n = Self::vname("roundeven", s);
                self.vintr(&n, ll, &[&a])
            }
        };
        let out = self.from_shape(&r, s);
        self.push_v(out);
        Ok(())
    }

    fn vbinary(&mut self, s: Shape, op: VBin) -> WResult<()> {
        let (a, b) = self.pop_two_as(s)?;
        let ll = s.ll();
        let r = match op {
            VBin::Add if s.is_float() => self.bin("fadd", ll, &a, &b),
            VBin::Sub if s.is_float() => self.bin("fsub", ll, &a, &b),
            VBin::Mul if s.is_float() => self.bin("fmul", ll, &a, &b),
            VBin::Add => self.bin("add", ll, &a, &b),
            VBin::Sub => self.bin("sub", ll, &a, &b),
            VBin::Mul => self.bin("mul", ll, &a, &b),
            VBin::Div => self.bin("fdiv", ll, &a, &b),
            VBin::AddSatS => {
                let n = Self::vname("sadd.sat", s);
                self.vintr(&n, ll, &[&a, &b])
            }
            VBin::AddSatU => {
                let n = Self::vname("uadd.sat", s);
                self.vintr(&n, ll, &[&a, &b])
            }
            VBin::SubSatS => {
                let n = Self::vname("ssub.sat", s);
                self.vintr(&n, ll, &[&a, &b])
            }
            VBin::SubSatU => {
                let n = Self::vname("usub.sat", s);
                self.vintr(&n, ll, &[&a, &b])
            }
            VBin::MinS => {
                let n = Self::vname("smin", s);
                self.vintr(&n, ll, &[&a, &b])
            }
            VBin::MinU => {
                let n = Self::vname("umin", s);
                self.vintr(&n, ll, &[&a, &b])
            }
            VBin::MaxS => {
                let n = Self::vname("smax", s);
                self.vintr(&n, ll, &[&a, &b])
            }
            VBin::MaxU => {
                let n = Self::vname("umax", s);
                self.vintr(&n, ll, &[&a, &b])
            }
            // The rounding average, computed one lane width up so the sum of
            // two lanes and the one cannot overflow.
            VBin::AvgrU => {
                let wide = match s {
                    Shape::I8x16 => "<16 x i16>",
                    _ => "<8 x i32>",
                };
                let za = self.t();
                self.line(format!("{za} = zext {ll} {a} to {wide}"));
                let zb = self.t();
                self.line(format!("{zb} = zext {ll} {b} to {wide}"));
                let sum = self.bin("add", wide, &za, &zb);
                let ones = if s == Shape::I8x16 {
                    splat_const(Shape::I8x16, "1").replace("i8 ", "i16 ")
                } else {
                    splat_const(Shape::I16x8, "1").replace("i16 ", "i32 ")
                };
                let plus = self.bin("add", wide, &sum, &ones);
                let shifted = {
                    let sh = if s == Shape::I8x16 {
                        splat_const(Shape::I8x16, "1").replace("i8 ", "i16 ")
                    } else {
                        splat_const(Shape::I16x8, "1").replace("i16 ", "i32 ")
                    };
                    self.bin("lshr", wide, &plus, &sh)
                };
                let t = self.t();
                self.line(format!("{t} = trunc {wide} {shifted} to {ll}"));
                t
            }
            VBin::FMin => {
                let n = Self::vname("minimum", s);
                self.vintr(&n, ll, &[&a, &b])
            }
            VBin::FMax => {
                let n = Self::vname("maximum", s);
                self.vintr(&n, ll, &[&a, &b])
            }
            // The pseudo-minimum is a comparison and a select in that order,
            // which is what makes it answer the second operand where either is
            // a NaN. `llvm.minnum` would not.
            VBin::PMin | VBin::PMax => {
                let c = self.t();
                let (x, y) = if op == VBin::PMin { (&b, &a) } else { (&a, &b) };
                self.line(format!("{c} = fcmp olt {ll} {x}, {y}"));
                let t = self.t();
                // Both answer the second operand where the test holds; only
                // which way round the test is asked differs.
                self.line(format!("{t} = select <{} x i1> {c}, {ll} {b}, {ll} {a}", s.lanes()));
                t
            }
        };
        let out = self.from_shape(&r, s);
        self.push_v(out);
        Ok(())
    }

    fn vshift(&mut self, s: Shape, op: VShift) -> WResult<()> {
        let n = self.pop_t(ValTy::I32)?;
        let a = self.pop_as(s)?;
        let ll = s.ll();
        // The count is taken modulo the lane width, exactly as a scalar shift
        // is, and LLVM makes anything past the width poison.
        let masked = self.t();
        self.line(format!("{masked} = and i32 {}, {}", n.v, s.bits() - 1));
        let lane = s.lane();
        let narrowed = if s.bits() == 32 {
            masked
        } else {
            let t = self.t();
            let cast = if s.bits() < 32 { "trunc" } else { "zext" };
            self.line(format!("{t} = {cast} i32 {masked} to {lane}"));
            t
        };
        let one = self.t();
        self.line(format!("{one} = insertelement {ll} poison, {lane} {narrowed}, i32 0"));
        let zeros: Vec<u32> = vec![0; s.lanes() as usize];
        let all = self.t();
        self.line(format!(
            "{all} = shufflevector {ll} {one}, {ll} poison, <{} x i32> {}",
            s.lanes(),
            mask(&zeros)
        ));
        let o = match op {
            VShift::Shl => "shl",
            VShift::ShrS => "ashr",
            VShift::ShrU => "lshr",
        };
        let r = self.bin(o, ll, &a, &all);
        let out = self.from_shape(&r, s);
        self.push_v(out);
        Ok(())
    }

    fn bitwise(&mut self, b: VBit) -> WResult<()> {
        let ones = splat_const(Shape::I8x16, "-1");
        let r = match b {
            VBit::Not => {
                let a = self.pop_t(ValTy::V128)?;
                self.bin("xor", V, &a.v, &ones)
            }
            VBit::And | VBit::Or | VBit::Xor => {
                let y = self.pop_t(ValTy::V128)?;
                let x = self.pop_t(ValTy::V128)?;
                let o = match b {
                    VBit::And => "and",
                    VBit::Or => "or",
                    _ => "xor",
                };
                self.bin(o, V, &x.v, &y.v)
            }
            VBit::AndNot => {
                let y = self.pop_t(ValTy::V128)?;
                let x = self.pop_t(ValTy::V128)?;
                let n = self.bin("xor", V, &y.v, &ones);
                self.bin("and", V, &x.v, &n)
            }
            VBit::Bitselect => {
                let c = self.pop_t(ValTy::V128)?;
                let f = self.pop_t(ValTy::V128)?;
                let t = self.pop_t(ValTy::V128)?;
                let ta = self.bin("and", V, &t.v, &c.v);
                let nc = self.bin("xor", V, &c.v, &ones);
                let fa = self.bin("and", V, &f.v, &nc);
                self.bin("or", V, &ta, &fa)
            }
        };
        self.push_v(r);
        Ok(())
    }

    /// Half a vector, widened: the low or high lanes of `from` as `to`.
    fn widen(&mut self, v: &str, from: Shape, to: Shape, high: bool, signed: bool) -> String {
        let n = to.lanes();
        let base = if high { n } else { 0 };
        let idx: Vec<u32> = (0..n).map(|i| base + i).collect();
        let half = self.t();
        self.line(format!(
            "{half} = shufflevector {} {v}, {} poison, <{n} x i32> {}",
            from.ll(),
            from.ll(),
            mask(&idx)
        ));
        let op = if signed { "sext" } else { "zext" };
        let r = self.t();
        self.line(format!(
            "{r} = {op} <{n} x {}> {half} to {}",
            from.lane(),
            to.ll()
        ));
        r
    }

    fn narrow(&mut self, to: Shape, signed: bool) -> WResult<()> {
        let from = match to {
            Shape::I8x16 => Shape::I16x8,
            Shape::I16x8 => Shape::I32x4,
            _ => return Err(Refusal::at(self.code.offset, "a narrow to a shape that has no wider one")),
        };
        let (a, b) = self.pop_two_as(from)?;
        let bits = to.bits();
        let (lo, hi) = if signed {
            (format!("{}", -(1i64 << (bits - 1))), format!("{}", (1i64 << (bits - 1)) - 1))
        } else {
            ("0".to_string(), format!("{}", (1i64 << bits) - 1))
        };
        let ll = from.ll();
        let smin = Self::vname("smin", from);
        let smax = Self::vname("smax", from);
        let cut = |g: &mut Self, v: &str| {
            let hiv = splat_const(from, &hi);
            let lov = splat_const(from, &lo);
            g.intr.insert(format!("declare {ll} @{smin}({ll}, {ll})"));
            g.intr.insert(format!("declare {ll} @{smax}({ll}, {ll})"));
            let a1 = g.t();
            g.line(format!("{a1} = call {ll} @{smin}({ll} {v}, {ll} {hiv})"));
            let a2 = g.t();
            g.line(format!("{a2} = call {ll} @{smax}({ll} {a1}, {ll} {lov})"));
            let t = g.t();
            g.line(format!("{t} = trunc {ll} {a2} to <{} x {}>", from.lanes(), to.lane()));
            t
        };
        let ca = cut(self, &a);
        let cb = cut(self, &b);
        let idx: Vec<u32> = (0..to.lanes()).collect();
        let r = self.t();
        self.line(format!(
            "{r} = shufflevector <{} x {}> {ca}, <{} x {}> {cb}, <{} x i32> {}",
            from.lanes(),
            to.lane(),
            from.lanes(),
            to.lane(),
            to.lanes(),
            mask(&idx)
        ));
        let out = self.from_shape(&r, to);
        self.push_v(out);
        Ok(())
    }

    fn extadd(&mut self, to: Shape, signed: bool) -> WResult<()> {
        let from = to.half().expect("an extadd names a wider shape");
        let a = self.pop_as(from)?;
        let n = to.lanes();
        let even: Vec<u32> = (0..n).map(|i| i * 2).collect();
        let odd: Vec<u32> = (0..n).map(|i| i * 2 + 1).collect();
        let op = if signed { "sext" } else { "zext" };
        let half = |g: &mut Self, idx: &[u32]| {
            let h = g.t();
            g.line(format!(
                "{h} = shufflevector {} {a}, {} poison, <{n} x i32> {}",
                from.ll(),
                from.ll(),
                mask(idx)
            ));
            let w = g.t();
            g.line(format!("{w} = {op} <{n} x {}> {h} to {}", from.lane(), to.ll()));
            w
        };
        let e = half(self, &even);
        let o = half(self, &odd);
        let r = self.bin("add", to.ll(), &e, &o);
        let out = self.from_shape(&r, to);
        self.push_v(out);
        Ok(())
    }

    /// `i32x4.dot_i16x8_s`: each result lane is the sum of two products of
    /// sign-extended `i16` lanes.
    fn dot(&mut self) -> WResult<()> {
        let (a, b) = self.pop_two_as(Shape::I16x8)?;
        let wa = self.t();
        self.line(format!("{wa} = sext <8 x i16> {a} to <8 x i32>"));
        let wb = self.t();
        self.line(format!("{wb} = sext <8 x i16> {b} to <8 x i32>"));
        let p = self.bin("mul", "<8 x i32>", &wa, &wb);
        let even: Vec<u32> = (0..4).map(|i| i * 2).collect();
        let odd: Vec<u32> = (0..4).map(|i| i * 2 + 1).collect();
        let e = self.t();
        self.line(format!(
            "{e} = shufflevector <8 x i32> {p}, <8 x i32> poison, <4 x i32> {}",
            mask(&even)
        ));
        let o = self.t();
        self.line(format!(
            "{o} = shufflevector <8 x i32> {p}, <8 x i32> poison, <4 x i32> {}",
            mask(&odd)
        ));
        let r = self.bin("add", "<4 x i32>", &e, &o);
        let out = self.from_shape(&r, Shape::I32x4);
        self.push_v(out);
        Ok(())
    }

    /// `i16x8.q15mulr_sat_s`: a fixed-point multiply, rounded and saturated,
    /// which is one lane width up and then clamped back.
    fn q15(&mut self) -> WResult<()> {
        let (a, b) = self.pop_two_as(Shape::I16x8)?;
        let wa = self.t();
        self.line(format!("{wa} = sext <8 x i16> {a} to <8 x i32>"));
        let wb = self.t();
        self.line(format!("{wb} = sext <8 x i16> {b} to <8 x i32>"));
        let p = self.bin("mul", "<8 x i32>", &wa, &wb);
        let round = splat_const(Shape::I16x8, "16384").replace("i16 ", "i32 ");
        let plus = self.bin("add", "<8 x i32>", &p, &round);
        let shift = splat_const(Shape::I16x8, "15").replace("i16 ", "i32 ");
        let sh = self.bin("ashr", "<8 x i32>", &plus, &shift);
        let hi = splat_const(Shape::I16x8, "32767").replace("i16 ", "i32 ");
        let lo = splat_const(Shape::I16x8, "-32768").replace("i16 ", "i32 ");
        self.intr.insert("declare <8 x i32> @llvm.smin.v8i32(<8 x i32>, <8 x i32>)".into());
        self.intr.insert("declare <8 x i32> @llvm.smax.v8i32(<8 x i32>, <8 x i32>)".into());
        let c1 = self.t();
        self.line(format!("{c1} = call <8 x i32> @llvm.smin.v8i32(<8 x i32> {sh}, <8 x i32> {hi})"));
        let c2 = self.t();
        self.line(format!("{c2} = call <8 x i32> @llvm.smax.v8i32(<8 x i32> {c1}, <8 x i32> {lo})"));
        let t = self.t();
        self.line(format!("{t} = trunc <8 x i32> {c2} to <8 x i16>"));
        let out = self.from_shape(&t, Shape::I16x8);
        self.push_v(out);
        Ok(())
    }

    fn vconvert(&mut self, c: VCvt) -> WResult<()> {
        let r = match c {
            VCvt::TruncSatF32x4(signed) => {
                let a = self.pop_as(Shape::F32x4)?;
                let n = if signed { "llvm.fptosi.sat.v4i32.v4f32" } else { "llvm.fptoui.sat.v4i32.v4f32" };
                self.intr.insert(format!("declare <4 x i32> @{n}(<4 x float>)"));
                let t = self.t();
                self.line(format!("{t} = call <4 x i32> @{n}(<4 x float> {a})"));
                self.from_shape(&t, Shape::I32x4)
            }
            VCvt::ConvertI32x4(signed) => {
                let a = self.pop_as(Shape::I32x4)?;
                let op = if signed { "sitofp" } else { "uitofp" };
                let t = self.t();
                self.line(format!("{t} = {op} <4 x i32> {a} to <4 x float>"));
                self.from_shape(&t, Shape::F32x4)
            }
            VCvt::TruncSatF64x2Zero(signed) => {
                let a = self.pop_as(Shape::F64x2)?;
                let n = if signed { "llvm.fptosi.sat.v2i32.v2f64" } else { "llvm.fptoui.sat.v2i32.v2f64" };
                self.intr.insert(format!("declare <2 x i32> @{n}(<2 x double>)"));
                let t = self.t();
                self.line(format!("{t} = call <2 x i32> @{n}(<2 x double> {a})"));
                let z = self.t();
                self.line(format!(
                    "{z} = shufflevector <2 x i32> {t}, <2 x i32> zeroinitializer, <4 x i32> {}",
                    mask(&[0, 1, 2, 3])
                ));
                self.from_shape(&z, Shape::I32x4)
            }
            VCvt::ConvertLowI32x4(signed) => {
                let a = self.pop_as(Shape::I32x4)?;
                let h = self.t();
                self.line(format!(
                    "{h} = shufflevector <4 x i32> {a}, <4 x i32> poison, <2 x i32> {}",
                    mask(&[0, 1])
                ));
                let op = if signed { "sitofp" } else { "uitofp" };
                let t = self.t();
                self.line(format!("{t} = {op} <2 x i32> {h} to <2 x double>"));
                self.from_shape(&t, Shape::F64x2)
            }
            VCvt::F32x4DemoteF64x2Zero => {
                let a = self.pop_as(Shape::F64x2)?;
                let t = self.t();
                self.line(format!("{t} = fptrunc <2 x double> {a} to <2 x float>"));
                let z = self.t();
                self.line(format!(
                    "{z} = shufflevector <2 x float> {t}, <2 x float> zeroinitializer, <4 x i32> {}",
                    mask(&[0, 1, 2, 3])
                ));
                self.from_shape(&z, Shape::F32x4)
            }
            VCvt::F64x2PromoteLowF32x4 => {
                let a = self.pop_as(Shape::F32x4)?;
                let h = self.t();
                self.line(format!(
                    "{h} = shufflevector <4 x float> {a}, <4 x float> poison, <2 x i32> {}",
                    mask(&[0, 1])
                ));
                let t = self.t();
                self.line(format!("{t} = fpext <2 x float> {h} to <2 x double>"));
                self.from_shape(&t, Shape::F64x2)
            }
        };
        self.push_v(r);
        Ok(())
    }

    fn vload(&mut self, kind: VLoad, arg: MemArg) -> WResult<()> {
        let addr = self.pop_t(self.index_ty(arg.memory))?;
        let width = match kind {
            VLoad::Full => 16,
            VLoad::Extend { .. } => 8,
            VLoad::Splat { bits } | VLoad::Zero { bits } => u64::from(bits / 8),
        };
        let p = self.address(&addr, arg, width)?;
        let tb = self.tbaa_mem.clone();
        let v = match kind {
            VLoad::Full => {
                let t = self.t();
                self.line(format!("{t} = load {V}, ptr {p}, align 1{tb}"));
                t
            }
            VLoad::Extend { bits, signed } => {
                let (from, to) = match bits {
                    8 => ("<8 x i8>", Shape::I16x8),
                    16 => ("<4 x i16>", Shape::I32x4),
                    _ => ("<2 x i32>", Shape::I64x2),
                };
                let t = self.t();
                self.line(format!("{t} = load {from}, ptr {p}, align 1{tb}"));
                let op = if signed { "sext" } else { "zext" };
                let w = self.t();
                self.line(format!("{w} = {op} {from} {t} to {}", to.ll()));
                self.from_shape(&w, to)
            }
            VLoad::Splat { bits } => {
                let s = match bits {
                    8 => Shape::I8x16,
                    16 => Shape::I16x8,
                    32 => Shape::I32x4,
                    _ => Shape::I64x2,
                };
                let t = self.t();
                self.line(format!("{t} = load {}, ptr {p}, align 1{tb}", s.lane()));
                let one = self.t();
                self.line(format!("{one} = insertelement {} poison, {} {t}, i32 0", s.ll(), s.lane()));
                let zeros: Vec<u32> = vec![0; s.lanes() as usize];
                let all = self.t();
                self.line(format!(
                    "{all} = shufflevector {} {one}, {} poison, <{} x i32> {}",
                    s.ll(),
                    s.ll(),
                    s.lanes(),
                    mask(&zeros)
                ));
                self.from_shape(&all, s)
            }
            VLoad::Zero { bits } => {
                let s = if bits == 32 { Shape::I32x4 } else { Shape::I64x2 };
                let t = self.t();
                self.line(format!("{t} = load {}, ptr {p}, align 1{tb}", s.lane()));
                let one = self.t();
                self.line(format!(
                    "{one} = insertelement {} zeroinitializer, {} {t}, i32 0",
                    s.ll(),
                    s.lane()
                ));
                self.from_shape(&one, s)
            }
        };
        self.push_v(v);
        Ok(())
    }

    fn lane_shape(bits: u32) -> Shape {
        match bits {
            8 => Shape::I8x16,
            16 => Shape::I16x8,
            32 => Shape::I32x4,
            _ => Shape::I64x2,
        }
    }

    fn load_lane(&mut self, bits: u32, lane: u8, arg: MemArg) -> WResult<()> {
        let vec = self.pop_t(ValTy::V128)?;
        let addr = self.pop_t(self.index_ty(arg.memory))?;
        let p = self.address(&addr, arg, u64::from(bits / 8))?;
        let s = Self::lane_shape(bits);
        let a = self.as_shape(&vec.v, s);
        let t = self.t();
        self.line(format!("{t} = load {}, ptr {p}, align 1{}", s.lane(), self.tbaa_mem));
        let r = self.t();
        self.line(format!("{r} = insertelement {} {a}, {} {t}, i32 {lane}", s.ll(), s.lane()));
        let out = self.from_shape(&r, s);
        self.push_v(out);
        Ok(())
    }

    fn store_lane(&mut self, bits: u32, lane: u8, arg: MemArg) -> WResult<()> {
        let vec = self.pop_t(ValTy::V128)?;
        let addr = self.pop_t(self.index_ty(arg.memory))?;
        let p = self.address(&addr, arg, u64::from(bits / 8))?;
        let s = Self::lane_shape(bits);
        let a = self.as_shape(&vec.v, s);
        let e = self.t();
        self.line(format!("{e} = extractelement {} {a}, i32 {lane}", s.ll()));
        self.line(format!("store {} {e}, ptr {p}, align 1{}", s.lane(), self.tbaa_mem));
        Ok(())
    }
}


