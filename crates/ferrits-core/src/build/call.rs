//! Calls, and the dispatch that decides what one is.
//!
//! A member the API table describes lowers through [`Builder::table_method`]
//! here; one the table marks `Custom` falls through to [`super::lower`], where
//! the lowering is control flow rather than a call.

use std::sync::Arc;
use super::*;
use crate::infer::VSlot;

pub(in crate::build) struct PackedArguments {
    pub values: Vec<Operand>,
    pub count: Operand,
}

enum UnionCallable {
    Method(Box<FnSig>),
    Field(Arc<crate::ty::FnTy>, bool),
}

#[derive(PartialEq, Eq, Hash)]
enum MissingArgKind {
    F64(u64),
    Bool,
    Ptr,
}

#[derive(PartialEq, Eq, Hash)]
struct FnExtraMeta {
    this_param: Option<Ty>,
    min_args: usize,
    any: bool,
}

#[derive(PartialEq, Eq, Hash)]
struct UnknownCallKey {
    this_param: Option<Ty>,
    this_fn_meta: Option<FnExtraMeta>,
    pos_params: Vec<(Ty, Option<FnExtraMeta>)>,
    missing_params: Vec<(bool, MissingArgKind)>,
    ret: Ty,
}

fn norm_unknown_call_ty(ty: &Ty) -> Ty {
    match ty {
        Ty::Any => Ty::Unknown,
        Ty::StrLit(_) | Ty::StrSet(_) => Ty::Str,
        Ty::NumSet(_) => Ty::Num,
        Ty::BoolLit(_) => Ty::Bool,
        Ty::Opt(inner, n) => norm_unknown_call_ty(inner).opt_with(*n),
        Ty::Array(elem) => Ty::Array(Arc::new(norm_unknown_call_ty(elem))),
        Ty::Dict(val) => Ty::Dict(Arc::new(norm_unknown_call_ty(val))),
        _ => ty.clone(),
    }
}

fn fn_extra_meta(ty: &Ty) -> Option<FnExtraMeta> {
    match ty.inner() {
        Ty::Fn(sig) => Some(FnExtraMeta {
            this_param: sig.this_param.as_deref().cloned(),
            min_args: sig.min_args,
            any: sig.any,
        }),
        Ty::Array(elem) => fn_extra_meta(elem),
        Ty::Dict(val) => fn_extra_meta(val),
        _ => None,
    }
}

fn unknown_call_key(sig: &crate::ty::FnTy, n_pos: usize, js_nullable: bool) -> UnknownCallKey {
    let (this_param, this_fn_meta) = match sig.this_param.as_deref() {
        None => (None, None),
        Some(tp) if matches!(tp.inner(), Ty::Any | Ty::Unknown) => (Some(Ty::Unknown), None),
        Some(tp) => (Some(norm_unknown_call_ty(tp)), fn_extra_meta(tp)),
    };
    let pos_params = sig
        .params
        .iter()
        .take(n_pos)
        .map(|want| (norm_unknown_call_ty(want), fn_extra_meta(want)))
        .collect();
    let missing_params = sig
        .params
        .iter()
        .enumerate()
        .skip(n_pos)
        .map(|(i, want)| {
            let required = i < sig.min_args && !want.is_opt();
            let check_missing = required
                && !matches!(want.inner(), Ty::Unknown | Ty::Void | Ty::Undef)
                && !(js_nullable && want.is_ptr());
            let kind = match want {
                Ty::Num | Ty::NumSet(_) => MissingArgKind::F64(0),
                Ty::Bool | Ty::BoolLit(_) => MissingArgKind::Bool,
                Ty::Opt(inner, n) if inner.is_num() => {
                    MissingArgKind::F64(crate::ty::opt_num_absent(*n))
                }
                _ => MissingArgKind::Ptr,
            };
            (check_missing, kind)
        })
        .collect();
    let ret = if matches!(sig.ret, Ty::Void | Ty::Never) {
        Ty::Void
    } else {
        norm_unknown_call_ty(&sig.ret)
    };
    UnknownCallKey {
        this_param,
        this_fn_meta,
        pos_params,
        missing_params,
        ret,
    }
}

/// A call's argument slots, filled in source order. Tuple spreads contribute
/// fixed slots; array spreads append to the rest array at the point they are
/// evaluated. Calls and constructors use this same packing state.
struct ArgumentPack<'s> {
    params: &'s [Ty],
    reprs: &'s [Repr],
    rest: Option<&'s Ty>,
    fixed: usize,
    index: usize,
    count: Operand,
    out: Vec<Operand>,
    items: Vec<Operand>,
    sum_items: Vec<(Operand, Ty, Repr)>,
    sum_direct: Option<Operand>,
    array: Option<Operand>,
    // Runtime cursor and materialised fixed slots, used only after variable arity.
    dynamic: Option<(LocalId, Vec<LocalId>)>,
    // Inclusive bounds on reachable positions; MAX represents an unbounded array.
    positions: (usize, usize),
}

impl<'s> ArgumentPack<'s> {
    fn new(params: &'s [Ty], reprs: &'s [Repr], rest: bool) -> Self {
        Self {
            params, reprs, rest: rest.then(|| params.last()).flatten().map(Ty::inner),
            fixed: params.len() - usize::from(rest), index: 0,
            count: Operand::Const(Const::Int(0)),
            out: Vec::new(), items: Vec::new(), sum_items: Vec::new(), sum_direct: None,
            array: None, dynamic: None, positions: (0, 0),
        }
    }

    fn is_rest_sum(&self, b: &Builder<'_>) -> bool {
        let Some(Ty::Sum(u)) = self.rest else { return false };
        b.a.sums.get(*u as usize).is_some_and(|s| {
            !s.members.is_empty()
                && s.members.iter().all(|m| matches!(m.inner(), Ty::Tuple(_) | Ty::Array(_)))
        })
    }

    fn add_count(&mut self, b: &mut Builder<'_>, amount: Operand) {
        self.count = match (&self.count, &amount) {
            (Operand::Const(Const::Int(a)), Operand::Const(Const::Int(b))) => Operand::Const(Const::Int(a + b)),
            _ => b.into_temp(RValue::Binary(BinOp::Add, self.count.clone(), amount), Ty::Num, Repr::Int),
        };
    }

    fn expected(&self, b: &Builder<'_>) -> Option<(Ty, Repr)> { self.type_at(b, self.index) }

    fn type_at(&self, b: &Builder<'_>, index: usize) -> Option<(Ty, Repr)> {
        // An `OpenTuple` rest parameter (`[first: P, ...values: P[], f: Fn]`)
        // is stored at runtime as `o.array` (`Ty::Array(elem)`), so every rest
        // slot must convert into the array's element storage type rather than
        // its narrower check-time `head[i]` type.
        if index >= self.fixed
            && let Some(Ty::Array(elem)) = self.rest
        {
            return Some(((**elem).clone(), b.elem_r(elem)));
        }
        let args = crate::ty::ArgumentTypes { params: self.params, min_args: 0, rest: self.rest.is_some() };
        let ty = args.argument_type(index)?;
        let repr = if index < self.fixed {
            self.reprs.get(index).copied().unwrap_or(Repr::F64)
        } else { Repr::F64 };
        Some((ty.clone(), repr))
    }

    fn enable_dynamic(&mut self, b: &mut Builder<'_>) {
        if self.dynamic.is_some() { return; }
        let capacity = self.fixed + match self.rest { Some(Ty::Tuple(parts)) => parts.len(), _ => 0 };
        let mut slots = Vec::with_capacity(capacity);
        for index in 0..capacity {
            let (ty, repr) = self.type_at(b, index).expect("a packed fixed slot has a type");
            let value = if index < self.fixed { self.out.get(index) }
                else { self.items.get(index - self.fixed) }.cloned().unwrap_or_else(|| zero_of(&ty, repr));
            let local = b.temp(ty, repr);
            b.emit(StmtKind::Assign(Place::Local(local), RValue::Use(value)));
            slots.push(local);
        }
        self.out = slots[..self.fixed].iter().map(|l| Operand::Copy(Place::Local(*l))).collect();
        if matches!(self.rest, Some(Ty::Tuple(_))) {
            self.items = slots[self.fixed..].iter().map(|l| Operand::Copy(Place::Local(*l))).collect();
        }
        if let Some(Ty::Array(elem)) = self.rest { self.array(b, elem); }
        let cursor = b.temp(Ty::Num, Repr::Int);
        b.emit(StmtKind::Assign(Place::Local(cursor), RValue::Use(self.count.clone())));
        self.dynamic = Some((cursor, slots));
        self.positions = (self.index, self.index);
    }

    fn push_dynamic(&mut self, b: &mut Builder<'_>, value: Operand, from: &Ty, repr: Repr) {
        let (cursor, slots) = self.dynamic.clone().expect("dynamic packing has a cursor");
        let join = b.fresh();
        for (index, slot) in slots.into_iter().enumerate() {
            if index < self.positions.0 || index > self.positions.1 { continue; }
            let here = b.fresh();
            let next = b.fresh();
            let at = b.into_temp(RValue::Binary(BinOp::Eq, Operand::Copy(Place::Local(cursor)),
                Operand::Const(Const::Int(index as i64))), Ty::Bool, Repr::Int);
            b.terminate(Term::If { cond: at, then: here, else_: next });
            b.start(here);
            let (want, wr) = self.type_at(b, index).expect("a packed fixed slot has a type");
            let (rv, _, _) = b.convert(RValue::Use(value.clone()), from.clone(), repr, &want, wr);
            b.emit(StmtKind::Assign(Place::Local(slot), rv));
            b.terminate(Term::Goto(join));
            b.start(next);
        }
        if let Some(Ty::Array(elem)) = self.rest
            && self.positions.1 >= self.fixed
        {
            let array = self.array(b, elem);
            let wr = b.elem_r(elem);
            let (rv, ty, repr) = b.convert(RValue::Use(value), from.clone(), repr, elem, wr);
            let value = b.materialise(rv, ty, repr);
            b.push_array(&array, value, elem, repr);
        }
        b.terminate(Term::Goto(join));
        b.start(join);
        b.emit(StmtKind::Assign(Place::Local(cursor), RValue::Binary(BinOp::Add,
            Operand::Copy(Place::Local(cursor)), Operand::Const(Const::Int(1)))));
        self.positions = (self.positions.0.saturating_add(1), self.positions.1.saturating_add(1));
    }

    fn push(&mut self, b: &mut Builder<'_>, value: Operand) {
        if self.index < self.fixed {
            self.out.push(value);
        } else if let (Some(array), Some(Ty::Array(elem))) = (&self.array, self.rest) {
            let repr = b.elem_r(elem);
            b.push_array(array, value, elem, repr);
        } else {
            self.items.push(value);
        }
        self.index += 1;
    }

    fn array(&mut self, b: &mut Builder<'_>, elem: &Ty) -> Operand {
        if let Some(array) = &self.array { return array.clone(); }
        let array = b.into_temp(
            RValue::Array {
                elem: elem.clone(), elem_repr: b.elem_r(elem),
                items: std::mem::take(&mut self.items), on_stack: false
            },
            Ty::Array(Arc::new(elem.clone())), Repr::F64,
        );
        self.array = Some(array.clone());
        array
    }

    fn spread_tuple(&mut self, b: &mut Builder<'_>, tuple: Operand, parts: &crate::ty::TupleTy, span: Span) -> R<()> {
        if parts.required_count() < parts.len()
            && (matches!(self.rest, Some(Ty::Tuple(_))) || self.index < self.fixed)
        { self.enable_dynamic(b); }
        if self.dynamic.is_some() {
            let positions = self.positions;
            b.walk_tuple(&tuple, parts, |b, _, from, load| {
                let value = b.materialise(load, from.clone(), Repr::F64);
                self.push_dynamic(b, value, from, Repr::F64);
                Ok(())
            })?;
            self.positions = (positions.0.saturating_add(parts.required_count()), positions.1.saturating_add(parts.len()));
            self.index += parts.len();
            return Ok(());
        }
        let length = b.tuple_length(&tuple, parts);
        self.add_count(b, length.clone());
        if let Some(Ty::Array(elem)) = self.rest
            && self.index >= self.fixed
        {
            let array = self.array(b, elem);
            let repr = b.elem_r(elem);
            b.walk_tuple(&tuple, parts, |b, _, from, load| {
                let (rv, ty, repr) = b.convert(load, from.clone(), Repr::F64, elem, repr);
                let value = b.materialise(rv, ty, repr);
                b.push_array(&array, value, elem, repr);
                Ok(())
            })?;
            self.index += parts.len();
            return Ok(());
        }
        let Some(&shape) = b.a.tuple_shape.get(parts.as_slice()) else {
            return err(b.file, span, "this tuple type has no layout");
        };
        let base = tuple.local().expect("a spread tuple is materialised");
        for (index, from) in parts.iter().enumerate() {
            let Some((want, repr)) = self.expected(b) else { continue };
            let raw = RValue::Load(Place::Field { base, index: index as u32, owner: FieldOwner::Tuple(shape) });
            let has = b.into_temp(RValue::Binary(BinOp::Gt, length.clone(),
                Operand::Const(Const::Int(index as i64))), Ty::Bool, Repr::Int);
            let value = b.guarded_argument(Some((raw, from.clone(), Repr::F64)), &want, repr, has, false);
            self.push(b, value);
        }
        Ok(())
    }

    fn finish(mut self, b: &mut Builder<'_>, span: Span) -> R<PackedArguments> {
        if let Some((cursor, _)) = &self.dynamic { self.count = Operand::Copy(Place::Local(*cursor)); }
        let Some(rest) = self.rest else { return Ok(PackedArguments { values: self.out, count: self.count }) };
        while self.out.len() < self.fixed {
            let i = self.out.len();
            self.out.push(zero_of(&self.params[i], self.reprs.get(i).copied().unwrap_or(Repr::F64)));
        }
        let packed = match rest {
            Ty::Tuple(parts) => {
                let Some(&shape) = b.a.tuple_shape.get(parts.as_slice()) else {
                    return err(b.file, span, "unknown tuple layout for a rest parameter");
                };
                let length = b.bounded_tail_length(self.count.clone(), self.fixed, parts.len());
                for ty in parts.iter().skip(self.items.len()) {
                    self.items.push(zero_of(ty, Repr::F64));
                }
                // `own::storage` puts it in the frame where the callee
                // neither keeps nor changes it.
                b.into_temp(RValue::Tuple { shape, items: self.items, length, on_stack: false }, rest.clone(), Repr::F64)
            }
            Ty::Array(elem) => {
                // Built here from the written arguments, whole, it is one
                // literal, which `own::storage` puts in the frame where the
                // callee neither keeps nor changes it: a spread has already
                // made it on the heap and pushed into it.
                let array = if self.array.is_none() && self.dynamic.is_none() {
                    b.into_temp(
                        RValue::Array {
                            elem: (**elem).clone(), elem_repr: b.elem_r(elem),
                            items: std::mem::take(&mut self.items), on_stack: false,
                        },
                        Ty::Array(Arc::clone(elem)), Repr::F64,
                    )
                } else {
                    self.array(b, elem)
                };
                let length = b.into_temp(RValue::Len(array.clone()), Ty::Num, Repr::Int);
                if self.dynamic.is_none() {
                    self.count = b.into_temp(RValue::Binary(BinOp::Add, length,
                        Operand::Const(Const::Int(self.fixed.min(self.index) as i64))), Ty::Num, Repr::Int);
                }
                array
            },
            Ty::Sum(u)
                if b.a.sums.get(*u as usize).is_some_and(|s| {
                    !s.members.is_empty()
                        && s.members.iter().all(|m| matches!(m.inner(), Ty::Tuple(_) | Ty::Array(_)))
                }) =>
            {
                if let Some(direct) = self.sum_direct.take() {
                    direct
                } else {
                    let members = b.a.sums[*u as usize].members.clone();
                    let k = self.sum_items.len();
                    let arm_takes = |m: &Ty| -> bool {
                        k >= m.minimum_len()
                            && match m.peel_opt() {
                                Ty::Tuple(parts) => k <= parts.len(),
                                _ => true,
                            }
                    };
                    let arm_elem = |m: &Ty, j: usize| -> Option<Ty> {
                        match m.peel_opt() {
                            Ty::Tuple(parts) => parts.get(j).cloned(),
                            Ty::OpenTuple(o) => Some(o.head.get(j).unwrap_or(&o.rest).clone()),
                            _ => match m.inner() {
                                Ty::Array(e) => Some((**e).clone()),
                                _ => None,
                            },
                        }
                    };
                    let candidates: Vec<&Ty> = members.iter().filter(|m| arm_takes(m)).collect();
                    let chosen = candidates
                        .iter()
                        .copied()
                        .find(|m| {
                            self.sum_items.iter().enumerate().all(|(j, (_, got, _))| {
                                arm_elem(m, j).is_some_and(|w| *got == w || got.widen_lits() == w.widen_lits())
                            })
                        })
                        .or_else(|| {
                            candidates.iter().copied().find(|m| {
                                self.sum_items.iter().enumerate().all(|(j, (_, got, _))| {
                                    arm_elem(m, j).is_some_and(|w| b.related(got, &w))
                                })
                            })
                        })
                        .or_else(|| candidates.first().copied())
                        .cloned();
                    let Some(arm) = chosen else {
                        return err(b.file, span, "no member of this rest union matches the argument count");
                    };
                    let packed_arm = match arm.peel_opt() {
                        Ty::Tuple(parts) => {
                            let Some(&shape) = b.a.tuple_shape.get(parts.as_slice()) else {
                                return err(b.file, span, "unknown tuple layout for a rest parameter");
                            };
                            let mut conv_items = Vec::with_capacity(parts.len());
                            for (j, (val, from_ty, from_repr)) in self.sum_items.into_iter().enumerate() {
                                let want = &parts[j];
                                let (rv, ct, cr) = b.convert(RValue::Use(val), from_ty, from_repr, want, Repr::F64);
                                conv_items.push(b.materialise(rv, ct, cr));
                            }
                            for ty in parts.iter().skip(conv_items.len()) {
                                conv_items.push(zero_of(ty, Repr::F64));
                            }
                            let length = b.bounded_tail_length(self.count.clone(), self.fixed, parts.len());
                            b.into_temp(
                                RValue::Tuple { shape, items: conv_items, length, on_stack: false },
                                arm.clone(),
                                Repr::F64,
                            )
                        }
                        _ => {
                            let Ty::Array(elem) = arm.inner() else {
                                return err(b.file, span, "a rest parameter should be an array or tuple");
                            };
                            let elem_repr = b.elem_r(elem);
                            let mut conv_items = Vec::with_capacity(k);
                            for (val, from_ty, from_repr) in self.sum_items.into_iter() {
                                let (rv, ct, cr) = b.convert(RValue::Use(val), from_ty, from_repr, elem, elem_repr);
                                conv_items.push(b.materialise(rv, ct, cr));
                            }
                            b.into_temp(
                                RValue::Array {
                                    elem: (**elem).clone(),
                                    elem_repr,
                                    items: conv_items,
                                    on_stack: false,
                                },
                                arm.clone(),
                                Repr::F64,
                            )
                        }
                    };
                    let (rv, ct, cr) = b.convert(RValue::Use(packed_arm), arm, Repr::F64, rest, Repr::F64);
                    b.materialise(rv, ct, cr)
                }
            }
            _ => return err(b.file, span, "a rest parameter should be an array or tuple"),
        };
        self.out.push(packed);
        Ok(PackedArguments { values: self.out, count: self.count })
    }
}

impl<'a> Builder<'a> {
    pub(in crate::build) fn api_signature(&self, member: &crate::api::Member, recv: &Ty, span: Span) -> R<crate::api::Sig> {
        let mut signature = member.sig(recv);
        for ty in signature.params.iter_mut().chain(std::iter::once(&mut signature.ret)) {
            let Some(resolved) = crate::api::record::resolve_interned(&self.a.shapes, ty) else {
                return err(self.file, span, format!("`{}.{}` has an unresolved runtime record", member.surface, member.name));
            };
            *ty = self.a.viewed_ty(&resolved);
        }
        Ok(signature)
    }

    /// A call to a runtime helper. The table says whether it can throw, which
    /// decides whether it stays inside the block or ends it with an unwind
    /// edge, so a release placed on that edge actually runs.
    ///
    /// A promise the helper made itself says what it holds in the runtime's
    /// own terms, an array of any element being one thing to it. What reads a
    /// promise through another type's, `Promise<unknown>` over a
    /// `Promise<Buffer>`, asks the promise which type it holds by the table
    /// it carries, so the promise is told its type's here, where the type is
    /// known. A helper handed the table made it with that already.
    pub(in crate::build) fn rt_call(&mut self, name: &'static str, args: Vec<Operand>, ty: Ty, repr: Repr) -> RValue {
        let held = match &ty {
            Ty::Promise(held)
                if !crate::own::table::runtime_value_ops(held)
                    && crate::own::table::runtime_counts(held)
                    && !args.iter().any(|a| matches!(a, Operand::Const(Const::ValueOps(_)))) =>
            {
                Some((**held).clone())
            }
            _ => None,
        };
        let made = self.rt_call_made(name, args, ty.clone(), repr);
        let Some(held) = held else { return made };
        let promise = self.into_temp(made, ty, repr);
        self.used_rt.insert("ts_promise_holds");
        let told = RValue::Call {
            func: Callee::Runtime("ts_promise_holds"),
            args: vec![promise.clone(), Operand::Const(Const::ElemOps(held.clone())), Operand::Const(Const::ValueOps(held))],
        };
        self.emit(StmtKind::Eval(told));
        RValue::Use(promise)
    }

    fn rt_call_made(&mut self, name: &'static str, args: Vec<Operand>, ty: Ty, repr: Repr) -> RValue {
        self.used_rt.insert(name);
        let unwinds = crate::rt::find(name).is_some_and(|r| r.unwinds());
        if !unwinds {
            return RValue::Call { func: Callee::Runtime(name), args };
        }
        let next = self.fresh();
        let unwind = self.unwind_target();
        let dest = self.call_dest(&ty, repr);
        self.terminate(Term::Call {
            func: Callee::Runtime(name),
            args,
            dest: dest.clone(),
            ret: next,
            unwind,
        });
        self.start(next);
        self.call_result(dest)
    }

    /// Where a call that ends its block puts its result, which is nowhere when
    /// it returns nothing. A void local has no slot to load back out of.
    fn call_dest(&mut self, ty: &Ty, repr: Repr) -> Option<Place> {
        if matches!(ty, Ty::Void | Ty::Never) {
            return None;
        }
        Some(Place::Local(self.temp(ty.clone(), repr)))
    }

    fn call_result(&self, dest: Option<Place>) -> RValue {
        match dest {
            Some(p) => RValue::Use(Operand::Copy(p)),
            None => RValue::Use(Operand::Const(Const::Undef)),
        }
    }

    /// A call through a closure value, which like a direct call can throw.
    pub(in crate::build) fn indirect_call(&mut self, f: Callee, args: Vec<Operand>, ty: Ty, repr: Repr) -> RValue {
        assert!(
            !matches!(f, Callee::Closure(_) | Callee::Lambda { .. } | Callee::Bound { .. }),
            "a call through a closure carries the count the caller passed, so it goes \
             through `closure_call`; see `Body::argc`"
        );
        match self.unwind_target() {
            None => RValue::Call { func: f, args },
            Some(unwind) => {
                let next = self.fresh();
                let dest = self.call_dest(&ty, repr);
                self.terminate(Term::Call {
                    func: f,
                    args,
                    dest: dest.clone(),
                    ret: next,
                    unwind: Some(unwind),
                });
                self.start(next);
                self.call_result(dest)
            }
        }
    }

    /// A call to a function the program declared. These can throw, so inside a
    /// `try` they end their block.
    pub(in crate::build) fn user_call(&mut self, ll: String, args: Vec<Operand>, ty: Ty, repr: Repr) -> RValue {
        self.call_with(Callee::Static(ll), args, ty, repr)
    }

    /// The vtable slot a method call on this class goes through, or `None`
    /// where the call is exact.
    ///
    /// A class with no subclass anywhere in the program is called directly
    /// however many `virtual`-looking methods it declares, which is what makes
    /// the common case free. So is a class with subclasses that all inherit
    /// this particular method: what decides the call is how many
    /// implementations of *this name* a receiver of this type could reach, not
    /// whether the hierarchy has more than one member.
    ///
    /// Both are whole-program answers and neither is checked again at run
    /// time, which is only sound because nothing can add an implementation
    /// after the compile. That is the closed world, and
    /// `benchmarks/dispatch/run.sh` measures what it is worth.
    /// The one implementation a call could reach, where there is exactly one.
    ///
    /// Not the same as the signature the receiver's class holds. Members are
    /// flattened when a class merges with its base, so an inherited entry
    /// names the class that declared it, and where that declaration has no
    /// body the symbol does not exist: `abstract class A { abstract v(): number }`
    /// with one subclass implementing it called `@ts.A.v`, which nothing
    /// defines. Asking for the implementation answers the subclass's.
    /// Resolve one class method for calls, bound adapters and string conversion.
    pub(in crate::build) fn method_callee(&self, class: &str, member: &VSlot, receiver: Operand, fallback: &str) -> Callee {
        // An instance may hold a function of its own under the name, which
        // a lookup finds first. The class keeping the slot answers through
        // the entry that asks it before the prototype, which is what the
        // implementations `exact_impl` and the vtable choose among.
        match self.virtual_slot(class, member) {
            Some(slot) => Callee::Virtual { recv: receiver, class: class.to_string(), slot },
            None => Callee::Static(self.exact_impl(class, member).unwrap_or_else(|| fallback.to_string())),
        }
    }

    pub(in crate::build) fn exact_impl(&self, class: &str, member: &VSlot) -> Option<String> {
        let names = crate::infer::Infer::method_impls(self.a, class, member);
        if names.len() != 1 {
            return None;
        }
        // Called directly, the body is called at its own signature, which
        // `call_with` converts to: the thunk is for the table's callers only.
        let only = &names[0];
        if only.ends_with(".vt") {
            for k in &self.a.class_order {
                if crate::infer::Infer::derives_from(self.a, k, class)
                    && self.a.slot_impl(k, member).as_deref() == Some(only.as_str())
                {
                    return self.a.slot_impl_raw(k, member);
                }
            }
        }
        Some(only.clone())
    }

    pub(in crate::build) fn virtual_slot(&self, class: &str, member: &VSlot) -> Option<u32> {
        let ci = self.a.classes.get(class)?;
        if !ci.polymorphic {
            return None;
        }
        if crate::infer::Infer::method_impls(self.a, class, member).len() < 2 {
            return None;
        }
        // Slot zero is the class's release and slot one its finaliser, so
        // declared members start at two.
        ci.vslots.iter().position(|s| s == member).map(|i| i as u32 + 2)
    }

    pub(in crate::build) fn call_with(&mut self, func: Callee, args: Vec<Operand>, ty: Ty, repr: Repr) -> RValue {
        assert!(
            !matches!(
                func,
                Callee::Closure(_) | Callee::Lambda { .. } | Callee::Bound { .. }
            ),
            "a call through a closure carries the count the caller passed, so it goes \
             through `closure_call`; see `Body::argc`"
        );
        // A member answers in its own declared type, which an override may
        // narrow: read at the callee's and converted to what the caller
        // holds, so `boolean` and `boolean | undefined` never share a word.
        let Some(sig) = self.method_abi(&func) else {
            return self.call_raw(func, args, ty, repr);
        };
        // The arguments at the callee's own parameter types, the receiver
        // and a trailing count left as they are.
        let mut args = args;
        for (i, (want, want_repr)) in sig.params.iter().zip(sig.param_repr.iter().copied()).enumerate() {
            let Some(arg) = args.get(i + 1).cloned() else { break };
            let Some((have, have_repr)) = self.operand_ty(&arg) else { continue };
            if have != *want || have_repr != want_repr {
                let (rv, t, r) = self.convert(RValue::Use(arg), have, have_repr, want, want_repr);
                args[i + 1] = self.materialise(rv, t, r);
            }
        }
        let (own, own_repr) = crate::infer::Analysis::sig_answer(&sig);
        if !matches!(ty, Ty::Void) && (own != ty || own_repr != repr) && !matches!(own, Ty::Void | Ty::Never) {
            let rv = self.call_raw(func, args, own.clone(), own_repr);
            return self.convert(rv, own, own_repr, &ty, repr).0;
        }
        self.call_raw(func, args, ty, repr)
    }

    /// The type and representation an operand already has, where the body
    /// records one.
    fn operand_ty(&self, o: &Operand) -> Option<(Ty, Repr)> {
        match o {
            Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)) => {
                let local = &self.body.locals[*l as usize];
                Some((local.ty.clone(), local.repr))
            }
            _ => None,
        }
    }

    /// The signature a call to a class member is made at: through the table,
    /// that of the class that put the member there, and to a body, that
    /// body's own.
    fn method_abi(&mut self, func: &Callee) -> Option<FnSig> {
        match func {
            Callee::Virtual { class, slot, .. } => {
                let member = self.a.classes.get(class)?.vslots.get(slot.checked_sub(2)? as usize)?.clone();
                let root = self.a.slot_root(class, &member);
                self.a.slot_sig(&root, &member).cloned()
            }
            Callee::Static(name) => {
                if self.method_abis.is_none() {
                    let mut map: HashMap<String, FnSig> = HashMap::default();
                    for (cname, ci) in &self.a.classes {
                        for (m, sig) in &ci.methods {
                            map.entry(sig.ll_name.clone()).or_insert_with(|| sig.clone());
                            if ci.own_slot(m).is_some() {
                                map.insert(crate::infer::own_entry_symbol(cname, m), sig.clone());
                            }
                        }
                        for sig in ci.getters.values() {
                            map.entry(sig.ll_name.clone()).or_insert_with(|| sig.clone());
                        }
                        for slot in &ci.vslots {
                            if self.a.needs_slot_thunk(cname, slot) {
                                let root = self.a.slot_root(cname, slot);
                                if let Some(sig) = self.a.slot_sig(&root, slot) {
                                    map.insert(crate::infer::slot_thunk_symbol(cname, slot), sig.clone());
                                }
                            }
                        }
                    }
                    self.method_abis = Some(std::sync::Arc::new(map));
                }
                let key = if name.starts_with('@') { name.clone() } else { format!("@{name}") };
                self.method_abis.as_ref()?.get(&key).cloned()
            }
            _ => None,
        }
    }

    /// A call through a closure, with the number of arguments the *source*
    /// wrote appended.
    ///
    /// Every closure entry takes that count as its last parameter, because a
    /// closure is reached through a pointer and the call site is the only side
    /// that knows what it passed: `dual` in Effect returns a
    /// `function(a, b) { if (arguments.length >= 2) ... }` and its callers
    /// write one argument or two. The parameters themselves are still all
    /// passed, padded with the absent form, so the entry's shape does not
    /// depend on the call.
    ///
    /// `argc` is what the program wrote and not `args.len()`: those agree only
    /// where the call filled every parameter.
    pub(in crate::build) fn closure_call(
        &mut self,
        func: Callee,
        mut args: Vec<Operand>,
        argc: usize,
        ty: Ty,
        repr: Repr,
    ) -> RValue {
        args.push(Operand::Const(Const::Int(argc as i64)));
        self.call_raw(func, args, ty, repr)
    }

    /// Every parameter a closure just built from a lambda declares, the ones
    /// the caller has no value for in the absent form. A site that passes
    /// what node passes may still reach an entry built wider, as a fused
    /// `filter` does a predicate infer laid out as `(value, index, array)`: a
    /// native call ignores what is missing and a WebAssembly one traps on it.
    ///
    /// Only for a lambda's own closure, whose type is its entry's. A local
    /// typed by the slot it came out of may be wider than the entry behind it.
    pub(in crate::build) fn pad_to_lambda(&mut self, closure: &Operand, args: &mut Vec<Operand>) {
        let Some(l) = closure.local() else { return };
        let Ty::Fn(f) = self.body.ty_of(l).inner().clone() else { return };
        if !f.rest && args.len() < f.params.len() {
            self.pad_closure_args(args, &f.params);
        }
    }

    /// The same, where the count is a value rather than something the source
    /// wrote: an adapter hands on the count it was itself called with, so that
    /// `arguments.length` inside the body is what the caller of the slot
    /// wrote and not the arity the adapter happens to fill in.
    pub(in crate::build) fn closure_call_n(
        &mut self,
        func: Callee,
        mut args: Vec<Operand>,
        argc: Operand,
        ty: Ty,
        repr: Repr,
    ) -> RValue {
        args.push(argc);
        self.call_raw(func, args, ty, repr)
    }

    fn call_raw(&mut self, func: Callee, args: Vec<Operand>, ty: Ty, repr: Repr) -> RValue {
        // A function read out of a captured variable something assigns to is
        // held for the length of its own call: the call may assign the
        // variable, and a `finished` callback that clears the callback it was
        // reached through let go of the closure that was running.
        let func = match func {
            Callee::Closure(Operand::Copy(Place::Cell(l))) => {
                let local = &self.body.locals[l as usize];
                let (held, held_repr) = (local.ty.clone(), local.repr);
                Callee::Closure(self.into_temp(RValue::Use(Operand::Copy(Place::Cell(l))), held, held_repr))
            }
            other => other,
        };
        let func = match func {
            Callee::Bound { witness, view: orig_view, slot } => {
                if let Some(local) = witness.local()
                    && let Ty::Iface(view) = self.body.ty_of(local).inner()
                {
                    let view = *view;
                    self.request_view_entry(view, slot);
                    let witness = if self.a.aliased_views.read().unwrap().contains(&view) {
                        self.ensure_views(view);
                        self.into_temp(
                            RValue::ViewOf { value: witness, view },
                            Ty::Iface(view),
                            Repr::F64,
                        )
                    } else {
                        witness
                    };
                    Callee::Bound { witness, view, slot }
                } else {
                    self.refuse("a bound call requires a structural view receiver");
                    Callee::Bound { witness, view: orig_view, slot }
                }
            }
            other => other,
        };
        match self.unwind_target() {
            None => RValue::Call { func, args },
            Some(unwind) => {
                let next = self.fresh();
                let dest = self.call_dest(&ty, repr);
                self.terminate(Term::Call {
                    func,
                    args,
                    dest: dest.clone(),
                    ret: next,
                    unwind: Some(unwind),
                });
                self.start(next);
                self.call_result(dest)
            }
        }
    }

    /// Lower each argument to the parameter type the callee declared.
    /// The operands a call passes. Everything past the fixed parameters is
    /// packed into the rest array, which is the same array JavaScript builds
    /// for a rest parameter.
    pub(in crate::build) fn args_for(&mut self, c: &'a CallExpression<'a>, sig: &FnSig) -> R<Vec<Operand>> {
        let packed = self.lower_arguments(&c.arguments, c.span, &sig.params, &sig.param_repr, sig.rest)?;
        Ok(self.named_arguments(packed, sig))
    }

    pub(in crate::build) fn named_arguments(&mut self, packed: PackedArguments, sig: &FnSig) -> Vec<Operand> {
        let mut args = packed.values;
        if sig.takes_argc() {
            self.pad_argument_slots(&mut args, &sig.params, &sig.param_repr);
            args.push(packed.count);
        }
        args
    }

    /// `lower_arguments` for values already in hand, each converted to the
    /// parameter it lands in, a rest's packed into its array.
    pub(in crate::build) fn pack_operands(
        &mut self, values: Vec<(Operand, Ty, Repr)>, span: Span, params: &[Ty], reprs: &[Repr], rest: bool,
    ) -> R<PackedArguments> {
        let mut pack = ArgumentPack::new(params, reprs, rest);
        for (value, ty, repr) in values {
            pack.add_count(self, Operand::Const(Const::Int(1)));
            if pack.index >= pack.fixed && pack.is_rest_sum(self) {
                pack.sum_items.push((value, ty, repr));
                pack.index += 1;
                continue;
            }
            let Some((want, wr)) = pack.expected(self) else { continue };
            let (rv, t, r) = self.convert(RValue::Use(value), ty, repr, &want, wr);
            let value = self.materialise(rv, t, r);
            pack.push(self, value);
        }
        pack.finish(self, span)
    }

    /// A tuple handed over as every argument at once, which `f.apply(t,
    /// tuple)` is: its length is known, so it fills the parameters as a
    /// spread of it in a direct call does.
    pub(in crate::build) fn pack_tuple(
        &mut self, tuple: Operand, parts: &crate::ty::TupleTy, span: Span, params: &[Ty], reprs: &[Repr], rest: bool,
    ) -> R<PackedArguments> {
        let mut pack = ArgumentPack::new(params, reprs, rest);
        pack.spread_tuple(self, tuple, parts, span)?;
        pack.finish(self, span)
    }

    pub(in crate::build) fn lower_arguments(
        &mut self,
        arguments: &'a [Argument<'a>],
        span: Span,
        params: &[Ty],
        reprs: &[Repr],
        rest: bool,
    ) -> R<PackedArguments> {
        let mut pack = ArgumentPack::new(params, reprs, rest);
        for (i, arg) in arguments.iter().enumerate() {
            let later = self.rest_impure(arguments[i + 1..].iter().map(|a| a.as_expression()));
            if let Argument::SpreadElement(sp) = arg {
                let (src, ty, _) = self.spread_source(sp)?;
                // A tuple's length is known here, so it fills parameters as
                // if written out; anything else is walked into the rest.
                if let Ty::Tuple(parts) = ty.inner() {
                    if pack.index >= pack.fixed && pack.is_rest_sum(self) {
                        let length = self.tuple_length(&src, parts);
                        pack.add_count(self, length);
                        self.walk_tuple(&src, parts, |b, _, from, load| {
                            let v = b.materialise(load, from.clone(), Repr::F64);
                            pack.sum_items.push((v, from.clone(), Repr::F64));
                            Ok(())
                        })?;
                        pack.index += parts.len();
                        continue;
                    }
                    pack.spread_tuple(self, src, parts, span)?;
                    continue;
                }
                if pack.index == pack.fixed
                    && pack.sum_items.is_empty()
                    && pack.sum_direct.is_none()
                    && pack.is_rest_sum(self)
                    && let Some(rest_ty) = pack.rest
                {
                    let (rv, ct, cr) = self.convert(RValue::Use(src), ty.clone(), Repr::F64, rest_ty, Repr::F64);
                    let packed = self.materialise(rv, ct, cr);
                    pack.sum_direct = Some(packed);
                    continue;
                }
                // A dynamic spread into a tuple rest parameter (`(...args: [A, B, ...])`)
                // uses dynamic cursor packing so both fixed and tuple-rest slots
                // are filled and counted at runtime.
                if matches!(pack.rest, Some(Ty::Tuple(_))) {
                    pack.enable_dynamic(self);
                }
                if pack.dynamic.is_some() {
                    let least = pack.positions.0;
                    pack.positions = (least, usize::MAX);
                    self.walk_spread_value(src, &ty, sp.span, |b, value, ty, repr| {
                        pack.push_dynamic(b, value, ty, repr);
                        Ok(())
                    })?;
                    pack.positions = (least, usize::MAX);
                    continue;
                }
                // Unpack a dynamic array or open-tuple spread (`fn(...args)`)
                // across remaining fixed parameters (and any trailing rest array).
                if pack.index < pack.fixed
                    && matches!(ty.inner(), Ty::Array(_) | Ty::OpenTuple(_))
                {
                    let src_elem = match ty.inner() {
                        Ty::Array(e) => (**e).clone(),
                        Ty::OpenTuple(ot) => match &ot.array {
                            Ty::Array(e) => (**e).clone(),
                            _ => ot.rest.clone(),
                        },
                        _ => unreachable!(),
                    };
                    let src_elem_repr = self.elem_r(&src_elem);
                    let src_op = self.materialise(RValue::Use(src), ty.clone(), Repr::F64);
                    let Some(src_local) = src_op.local() else {
                        return err(self.file, sp.span, "this spread source is not supported");
                    };
                    let len = self.into_temp(RValue::Len(src_op.clone()), Ty::Num, Repr::Int);
                    pack.add_count(self, len.clone());
                    let mut offset: i64 = 0;
                    while pack.index < pack.fixed {
                        let Some((want, wr)) = pack.expected(self) else { break };
                        let out = self.temp(want.clone(), wr);
                        let in_bounds = self.into_temp(
                            RValue::Binary(BinOp::Lt, Operand::Const(Const::Int(offset)), len.clone()),
                            Ty::Bool,
                            Repr::Int,
                        );
                        let (present, absent, join) = (self.fresh(), self.fresh(), self.fresh());
                        self.terminate(Term::If { cond: in_bounds, then: present, else_: absent });
                        self.start(present);
                        let loaded = self.into_temp(
                            RValue::Load(Place::Index {
                                base: src_local,
                                index: Box::new(Operand::Const(Const::Int(offset))),
                            }),
                            src_elem.clone(),
                            src_elem_repr,
                        );
                        let (cv, ct, cr) = self.convert(RValue::Use(loaded), src_elem.clone(), src_elem_repr, &want, wr);
                        let cv = self.materialise(cv, ct, cr);
                        self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(cv)));
                        self.terminate(Term::Goto(join));
                        self.start(absent);
                        let (uv, ut, ur) = self.convert(RValue::Use(Operand::Const(Const::Undef)), Ty::Undef, Repr::F64, &want, wr);
                        let uv = self.materialise(uv, ut, ur);
                        self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(uv)));
                        self.terminate(Term::Goto(join));
                        self.start(join);
                        pack.push(self, Operand::Copy(Place::Local(out)));
                        offset += 1;
                    }
                    if let Some(Ty::Array(rest_elem)) = pack.rest {
                        let array = pack.array(self, rest_elem);
                        let rest_repr = self.elem_r(rest_elem);
                        let idx_local = self.temp(Ty::Num, Repr::Int);
                        self.emit(StmtKind::Assign(Place::Local(idx_local), RValue::Use(Operand::Const(Const::Int(offset)))));
                        let (head, body_blk, exit) = (self.fresh(), self.fresh(), self.fresh());
                        self.terminate(Term::Goto(head));
                        self.start(head);
                        let cond = self.into_temp(
                            RValue::Binary(BinOp::Lt, Operand::Copy(Place::Local(idx_local)), len.clone()),
                            Ty::Bool,
                            Repr::Int,
                        );
                        self.terminate(Term::If { cond, then: body_blk, else_: exit });
                        self.start(body_blk);
                        let loaded = self.into_temp(
                            RValue::Load(Place::Index {
                                base: src_local,
                                index: Box::new(Operand::Copy(Place::Local(idx_local))),
                            }),
                            src_elem.clone(),
                            src_elem_repr,
                        );
                        let (cv, ct, cr) = self.convert(RValue::Use(loaded), src_elem.clone(), src_elem_repr, rest_elem, rest_repr);
                        let cv = self.materialise(cv, ct, cr);
                        self.push_array(&array, cv, rest_elem, cr);
                        let next = self.into_temp(
                            RValue::Binary(BinOp::Add, Operand::Copy(Place::Local(idx_local)), Operand::Const(Const::Int(1))),
                            Ty::Num,
                            Repr::Int,
                        );
                        self.emit(StmtKind::Assign(Place::Local(idx_local), RValue::Use(next)));
                        self.terminate(Term::Goto(head));
                        self.start(exit);
                    }
                    continue;
                }
                let Some(Ty::Array(elem)) = pack.rest else {
                    if pack.rest.is_none() && pack.index >= pack.fixed {
                        // All fixed parameters are already filled and there is no
                        // rest parameter; JS ignores any extra spread elements.
                        if crate::mir::rc_managed(&ty) {
                            self.emit(StmtKind::Eval(RValue::Use(src)));
                        }
                        continue;
                    }
                    return err(self.file, sp.span, "an array spread needs an array rest parameter");
                };
                if pack.index < pack.fixed {
                    return err(self.file, sp.span, "an array spread cannot fill fixed parameters");
                }
                let array = pack.array(self, elem);
                let elem_repr = self.elem_r(elem);
                self.walk_spread_value(src, &ty, sp.span, |b, item, from, repr| {
                    let (rv, t, r) = b.convert(RValue::Use(item), from.clone(), repr, elem, elem_repr);
                    let value = b.materialise(rv, t, r);
                    b.push_array(&array, value, elem, r);
                    Ok(())
                })?;
            } else {
                let Some(e) = arg.as_expression() else {
                    return err(self.file, span, "this argument form is not supported");
                };
                let pre = self.pre_eval_args.get(&e.node_id()).cloned();
                if pack.dynamic.is_some() {
                    let (value, ty, repr) = match pre {
                        Some(held) => held,
                        None => {
                            let (rv, ty, repr) = self.expr(e)?;
                            (self.materialise(rv, ty.clone(), repr), ty, repr)
                        }
                    };
                    pack.push_dynamic(self, value, &ty, repr);
                    pack.index += 1;
                    continue;
                }
                pack.add_count(self, Operand::Const(Const::Int(1)));
                if pack.index >= pack.fixed && pack.is_rest_sum(self) {
                    let (value, ty, repr) = match pre {
                        Some(held) => held,
                        None => {
                            let (rv, ty, repr) = self.expr(e)?;
                            let value = self.materialise(rv, ty.clone(), repr);
                            (self.snapshot(value, &ty, repr, later), ty, repr)
                        }
                    };
                    pack.sum_items.push((value, ty, repr));
                    pack.index += 1;
                    continue;
                }
                if let Some((want, wr)) = pack.expected(self) {
                    let value = if let Some((op, t, r)) = pre {
                        if pack.index >= pack.fixed
                            && matches!(pack.rest, Some(Ty::Array(_)))
                            && wr == Repr::Int
                            && t.is_num()
                            && r == Repr::F64
                        {
                            return err(
                                self.file,
                                e.span(),
                                "this value is a double, but the array holds its numbers as \
                                 integers: the element representation fixpoint missed this write",
                            );
                        }
                        let (rv, ty, repr) = self.convert(RValue::Use(op), t, r, &want, wr);
                        self.materialise(rv, ty, repr)
                    } else {
                        let (rv, ty, repr) = if pack.index >= pack.fixed && matches!(pack.rest, Some(Ty::Array(_))) {
                            self.elem_as(e, &want, wr)?
                        } else {
                            self.expr_as(e, &want, wr)?
                        };
                        let value = self.materialise(rv, ty.clone(), repr);
                        self.snapshot(value, &ty, repr, later)
                    };
                    pack.push(self, value);
                } else if pre.is_none() {
                    // An ignored argument still runs its side effects, and
                    // a counted one is released, as a discarded statement's
                    // value is.
                    let (rv, ty, repr) = self.expr(e)?;
                    if crate::mir::rc_managed(&ty) {
                        let o = self.into_temp(rv, ty, repr);
                        self.emit(StmtKind::Eval(RValue::Use(o)));
                    } else {
                        self.emit(StmtKind::Eval(rv));
                    }
                }
            }
        }
        pack.finish(self, span)
    }

    /// The function a tagged value holds, read out after the tag says it is
    /// the one in there.
    ///
    /// A field or a local declared as a union that a `typeof` test settled on
    /// its function half holds the tagged word rather than the closure. The
    /// checker only allows the call where such a test proved it, and the test
    /// is emitted anyway because nothing in this half can see that proof.
    fn fn_out_of_tagged(&mut self, held: Operand, ty: &Ty) -> Option<(Operand, Ty)> {
        if !matches!(ty.inner(), Ty::Sum(_)) {
            return None;
        }
        let of = ty.inner().clone();
        let members = self.a.tagged_members(&of)?;
        let fns: Vec<Ty> = members.iter().filter(|m| matches!(m, Ty::Fn(_))).cloned().collect();
        let [member] = fns.as_slice() else { return None };
        let (_, tag) = self.a.slot_of(&of, member)?;
        let seen = self.into_temp(RValue::SumTag(held.clone()), Ty::Num, Repr::Int);
        let ok = self.into_temp(
            RValue::Binary(BinOp::Eq, seen, Operand::Const(Const::Int(i64::from(tag)))),
            Ty::Bool,
            Repr::Int,
        );
        let good = self.fresh();
        let bad = self.fresh();
        self.terminate(Term::If { cond: ok, then: good, else_: bad });
        self.start(bad);
        let refuse = self.rt_call("ts_unknown_cast", vec![], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(refuse));
        self.terminate(Term::Unreachable);
        self.start(good);
        let read = self.tagged_member_read(&of, member, held, Repr::F64);
        Some((read, member.clone()))
    }

    pub(in crate::build) fn args_as(
        &mut self,
        c: &'a CallExpression<'a>,
        params: &[Ty],
        reprs: &[Repr],
    ) -> R<Vec<Operand>> {
        let mut out = Vec::new();
        // The same shift `crate::api::param_at` describes, decided here off
        // the type `infer` already gave the last argument rather than off its
        // shape: by this point every argument has one.
        let tail_fn = c
            .arguments
            .last()
            .and_then(|a| a.as_expression())
            .is_some_and(|e| matches!(self.node_ty(e.node_id()).inner(), Ty::Fn(_)));
        let given = c.arguments.len();
        let mut absent = Vec::new();
        for (i, arg) in c.arguments.iter().enumerate() {
            let Some(e) = arg.as_expression() else {
                return err(self.file, c.span, "spread arguments are not supported yet in the MIR builder");
            };
            let want = crate::api::param_at(params, given, i, tail_fn)
                .cloned()
                .unwrap_or(Ty::Void);
            let wr = reprs.get(i).copied().unwrap_or(Repr::F64);
            // An `undefined` where the parameter takes none, which the
            // checker allows only where the table says what leaving the
            // argument off means: tested here, and read past where present.
            let pre = self.pre_eval_args.get(&e.node_id()).cloned();
            let held = self.node_ty(e.node_id());
            if held.is_opt() && !want.is_opt() && want != Ty::Void && !matches!(held.inner(), Ty::Sum(_) | Ty::Unknown) {
                let (rv, t, r) = match pre {
                    Some((op, t, r)) => (RValue::Use(op), t, r),
                    None => self.expr(e)?,
                };
                // An optional number is boxed in a double whatever the repr
                // the present one would have had.
                let r = if t.inner().is_ptr() { r } else { Repr::F64 };
                let raw = self.materialise(rv, t.clone(), r);
                let missing = self.is_undefined(raw.clone(), &t);
                absent.push((i, missing));
                let from = if t.inner().is_ptr() || t.inner().is_num() { t.inner().clone() } else { t.clone() };
                let (rv, t, r) = self.convert(RValue::Use(raw), from, r, &want, wr);
                let o = self.materialise(rv, t, r);
                out.push(o);
                continue;
            }
            if let Some((op, t, r)) = pre {
                let (rv, t, r) = self.convert(RValue::Use(op), t, r, &want, wr);
                out.push(self.materialise(rv, t, r));
                continue;
            }
            let (rv, t, r) = self.expr_as(e, &want, wr)?;
            let o = self.materialise(rv, t.clone(), r);
            let later = self.rest_impure(c.arguments[i + 1..].iter().map(|a| a.as_expression()));
            let o = self.snapshot(o, &t, r, later);
            out.push(o);
        }
        self.absent_args = (!absent.is_empty()).then_some((c.span, absent));
        Ok(out)
    }

    /// What a table member's helper is handed for `c`'s arguments. A spread
    /// into a variadic helper is gathered into the array that helper takes,
    /// since how many arguments it stands for is not known until it runs, so
    /// the arguments before it come back as written and the array beside
    /// them, for `with_rest` to put in its place.
    pub(in crate::build) fn table_supplied(
        &mut self, m: &crate::api::Member, c: &'a CallExpression<'a>, params: &[Ty], reprs: &[Repr],
    ) -> R<(Vec<Operand>, Option<Operand>)> {
        let from = match m.lower {
            crate::api::Lower::Rt(_, spec) => spec.iter().find_map(|a| match a {
                crate::api::Arg::RestFrom(i) => Some(*i),
                _ => None,
            }),
            _ => None,
        };
        match from {
            Some(from) if c.arguments.iter().any(|a| matches!(a, Argument::SpreadElement(_))) => {
                let written = self.args_upto(c, from, params, reprs)?;
                Ok((written, Some(self.rest_array(c, from, &Ty::Num, Repr::F64)?)))
            }
            _ => Ok((self.args_as(c, params, reprs)?, None)),
        }
    }

    /// The arguments from the `from`-th on as one array of `elem`, which is
    /// what a variadic helper takes: each written argument pushed, and each
    /// spread walked in, so how many there are is decided when it runs.
    pub(in crate::build) fn rest_array(
        &mut self, c: &'a CallExpression<'a>, from: usize, elem: &Ty, elem_repr: Repr,
    ) -> R<Operand> {
        let ty = Ty::Array(Arc::new(elem.clone()));
        let out = self.growing_array(&ty, elem, elem_repr);
        let array = Operand::Copy(Place::Local(out));
        for arg in c.arguments.iter().skip(from) {
            if let Argument::SpreadElement(sp) = arg {
                self.append_spread(sp, &array, elem, elem_repr)?;
                continue;
            }
            let Some(e) = arg.as_expression() else {
                return err(self.file, c.span, "this argument form is not supported");
            };
            let (rv, t, r) = self.elem_as(e, elem, elem_repr)?;
            let value = self.materialise(rv, t, r);
            self.push_array(&array, value, elem, elem_repr);
        }
        Ok(array)
    }

    /// `args_as` for the first `n` of them, for a call whose tail belongs to
    /// somebody else: a callback form is the promise-shaped call with a
    /// callback on the end, and the promise-shaped half must not lower it.
    pub(in crate::build) fn args_upto(
        &mut self,
        c: &'a CallExpression<'a>,
        n: usize,
        params: &[Ty],
        reprs: &[Repr],
    ) -> R<Vec<Operand>> {
        let mut out = Vec::new();
        for (i, arg) in c.arguments.iter().take(n).enumerate() {
            let Some(e) = arg.as_expression() else {
                return err(self.file, c.span, "spread arguments are not supported yet in the MIR builder");
            };
            let want = params.get(i).cloned().unwrap_or(Ty::Void);
            let wr = reprs.get(i).copied().unwrap_or(Repr::F64);
            let (rv, t, r) = self.expr_as(e, &want, wr)?;
            let o = self.materialise(rv, t.clone(), r);
            let later = self.rest_impure(c.arguments[i + 1..n].iter().map(|a| a.as_expression()));
            let o = self.snapshot(o, &t, r, later);
            out.push(o);
        }
        Ok(out)
    }

    /// `args_as` for arguments that are compared against, or written into, an
    /// array's payload.
    pub(in crate::build) fn elem_args(
        &mut self,
        c: &'a CallExpression<'a>,
        elem: &Ty,
        elem_repr: Repr,
    ) -> R<Vec<Operand>> {
        self.elem_args_from(c, 0, elem, elem_repr)
    }

    /// The same, past the leading arguments that are not elements: `splice`
    /// takes two numbers and then the values it inserts.
    pub(in crate::build) fn elem_args_from(
        &mut self,
        c: &'a CallExpression<'a>,
        skip: usize,
        elem: &Ty,
        elem_repr: Repr,
    ) -> R<Vec<Operand>> {
        let mut out = Vec::new();
        for arg in c.arguments.iter().skip(skip) {
            let Some(e) = arg.as_expression() else {
                return err(self.file, c.span, "spread arguments are not supported yet in the MIR builder");
            };
            let (rv, t, r) = self.elem_as(e, elem, elem_repr)?;
            out.push(self.materialise(rv, t, r));
        }
        Ok(out)
    }

    pub(in crate::build) fn call(&mut self, c: &'a CallExpression<'a>) -> R<(RValue, Ty, Repr)> {
        let node = c.node_id();
        let ty = self.node_ty(node);
        let repr = self.node_repr(node);

        // A call to an identity is its argument: `Analysis::identity_calls`.
        if self.a.identity_calls.contains(&(self.scope, node))
            && let Some(arg) = c.arguments.first().and_then(|a| a.as_expression())
        {
            let (rv, t, r) = self.expr(arg)?;
            return Ok(self.convert(rv, t, r, &ty, repr));
        }

        if self.a.array_prototype_maps.contains(&(self.scope, node)) {
            return self.array_from(c, ty, repr, c.span);
        }
        if let Some(("slice", array)) = crate::infer::Infer::array_prototype_call(&c.callee)
            && array.is_none_or(|id| self.sym_of_ref(id).is_none())
        {
            return self.array_prototype_slice_call(c, ty, repr, c.span);
        }
        // A callee that binds nothing, read under a `@ts-ignore`: the read
        // throws before any argument is evaluated, as node's does.
        if let Expression::Identifier(id) = &c.callee
            && self.a.unbound_reads.contains(&(self.file, id.span.start))
        {
            return self.expr(&c.callee);
        }

        // One instance of a generic function declared in a body: its own
        // body, with the environment of the closure the declaration made.
        if let Some(call) = self.a.local_calls.get(&(self.scope, node)).cloned()
            && let Some(lam) = self.a.lambdas.get(&(call.scope, call.node))
        {
            let func = lam.ll_name.trim_start_matches('@').to_string();
            let (rv, t, r) = self.expr(&c.callee)?;
            let held = self.materialise(rv, t, r);
            let (args, count) = self.closure_args(c, &call.sig)?;
            let rv = self.closure_call_n(Callee::Lambda { func, closure: held }, args, count, call.sig.ret.clone(), Repr::F64);
            return Ok(self.convert(rv, call.sig.ret.clone(), Repr::F64, &ty, repr));
        }

        if self.a.static_alias_calls.contains(&(self.scope, node))
            && let Some(key) = self.a.call_target.get(&(self.scope, node))
            && let Some(sig) = self.a.fns.get(key).cloned()
        {
            let (value, value_ty, value_repr) = self.expr(&c.callee)?;
            let value = self.materialise(value, value_ty, value_repr);
            let name = match c.callee.without_parentheses() {
                Expression::Identifier(id) => id.name.as_str(),
                Expression::StaticMemberExpression(member) => member.property.name.as_str(),
                _ => "binding",
            };
            let message = self.intern(&format!("Cannot access '{name}' before initialization"));
            let check = self.rt_call("ts_check_initialized", vec![value, Operand::Const(Const::Str(message))], Ty::Void, Repr::Int);
            self.emit(StmtKind::Eval(check));
            let actual = if sig.is_async { Ty::Promise(Arc::new(sig.ret.clone())) } else { sig.ret.clone() };
            let (value, got, rr) = self.call_free(&sig, c, actual, sig.ret_repr)?;
            return Ok(self.convert(value, got, rr, &ty, repr));
        }

        // The definition site of a computed property, which emits nothing: the
        // getter is a body of its own and there is no descriptor to install.
        if self.is_ext_define(c) {
            return Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::Int));
        }
        // `Object.defineProperty(proto, k, { get })` handled as a prototype
        // accessor by `proto.rs`: no runtime descriptor to install, just
        // evaluate and return `proto`.
        if self.a.proto_defines.contains(&c.node_id())
            && let Some((target, _, _)) = crate::infer::define_property_call(c)
        {
            let (rv, tt, tr) = self.expr(target)?;
            return Ok(self.convert(rv, tt, tr, &ty, repr));
        }
        // `Object.defineProperty(x, k, { value })` on an instance is the
        // store into the field the class declared for `k`, and answers `x`.
        if let Some((class, name)) = self.a.own_defines.get(&(self.scope, c.node_id())).cloned()
            && let Some((target, _, descriptor)) = crate::infer::define_property_call(c)
        {
            let (rv, tt, tr) = self.expr(target)?;
            let recv = self.materialise(rv, tt.clone(), tr);
            let Some(base) = recv.local() else {
                return err(self.file, c.span, "a property defined on an instance needs the instance in a local");
            };
            let value = descriptor.properties.iter().find_map(|p| match p {
                ObjectPropertyKind::ObjectProperty(pr) if crate::infer::prop_name(&pr.key).as_deref() == Some("value") => Some(&pr.value),
                _ => None,
            });
            let Some(value) = value else {
                return err(self.file, c.span, "a property defined on an instance needs a `value`");
            };
            if let Some((index, field)) = self.a.classes.get(&class).and_then(|ci| ci.field(&name)).map(|(i, f)| (i, f.clone())) {
                let (rv, t, r) = self.expr_as(value, &field.ty, field.repr)?;
                let v = self.materialise(rv, t, r);
                self.emit(StmtKind::Assign(
                    Place::Field { base, index: index as u32, owner: FieldOwner::Class(class) },
                    RValue::Use(v),
                ));
                return Ok((RValue::Use(recv), tt, tr));
            }
            if let Some(getter_ty) = self.a.getter_own_defines.get(&(class.clone(), name.clone())).cloned() {
                let (rv, t, r) = self.expr_as(value, &getter_ty, Repr::F64)?;
                let (urv, ut, ur) = self.convert(rv, t, r, &Ty::Unknown, Repr::F64);
                let boxed = self.materialise(urv, ut, ur);
                let key = Operand::Const(Const::Str(self.intern(&name)));
                let set = self.rt_call(
                    "ts_error_set_prop",
                    vec![recv.clone(), key, boxed],
                    Ty::Void,
                    Repr::Int,
                );
                self.emit(StmtKind::Eval(set));
                return Ok((RValue::Use(recv), tt, tr));
            }
            return err(self.file, c.span, format!("`{class}` has no field `{name}`"));
        }

        // Before the member walk below, because the receiver of `bind` is
        // `c.m`, and a method read on its own is not a place this can load
        // from: it is the closure this makes.
        if let Some(v) = self.asserted_method(c, &ty, repr)? {
            return Ok(v);
        }
        if let Some(v) = self.call_or_apply_method(c, &ty, repr)? {
            return Ok(v);
        }
        if let Some(v) = self.bind_method(c)? {
            return Ok(v);
        }

        // `x[Symbol.iterator]()`. The checker resolved it to the member the
        // name stands for; this reaches that member the way any other method
        // call does, so there is no second dispatch for it.
        // A member the checker read a name off, which is a well-known symbol
        // or any other index it could settle. `key_names` is that answer, so
        // the two halves cannot spell the slot differently.
        if let Expression::ComputedMemberExpression(m) = &c.callee
            && self.a.any_calls.contains(&(self.scope, c.node_id()))
        {
            return self.computed_any_call(c, m, ty, repr);
        }
        if let Expression::ComputedMemberExpression(m) = &c.callee
            && let Some(results) = self.a.keyed_calls.get(&(self.scope, c.node_id())).cloned()
        {
            return self.keyed_method_switch(c, m, results, ty, repr);
        }
        if let Expression::ComputedMemberExpression(m) = &c.callee
            && let Some(done) = self.keyed_call(c, m, &ty, repr)?
        {
            return Ok(done);
        }
        if let Expression::ComputedMemberExpression(m) = &c.callee
            && !m.optional
            && let Some(done) = self.computed_class_call(c, m, &ty, repr)?
        {
            return Ok(done);
        }
        // A call of whichever of a module's functions the key names: the key
        // compared once, and the call that name makes.
        if let Expression::ComputedMemberExpression(m) = &c.callee
            && let Some(dep) = self.module_of(&m.object)
            && let Some(crate::infer::IndexKey::Set(names)) = self.a.index_plan(self.scope, m.expression.node_id()).cloned()
        {
            let (rv, kt, kr) = self.expr(&m.expression)?;
            let key = self.materialise(rv, kt, kr);
            let output = self.temp(ty.clone(), repr);
            let join = self.fresh();
            for name in names {
                let literal = self.intern(&name);
                let test = self.rt_call("ts_str_eq", vec![key.clone(), Operand::Const(Const::Str(literal))], Ty::Bool, Repr::Int);
                let cond = self.into_temp(test, Ty::Bool, Repr::Int);
                let (found, next) = (self.fresh(), self.fresh());
                self.terminate(Term::If { cond, then: found, else_: next });
                self.start(found);
                let (rv, got, r) = self.module_call(dep, &name, c, ty.clone(), repr)?;
                let (rv, _, _) = self.convert(rv, got, r, &ty, repr);
                self.emit(StmtKind::Assign(Place::Local(output), rv));
                self.terminate(Term::Goto(join));
                self.start(next);
            }
            let invalid = self.rt_call("ts_unknown_cast", vec![], Ty::Void, Repr::Int);
            self.emit(StmtKind::Eval(invalid));
            self.terminate(Term::Unreachable);
            self.start(join);
            return Ok((RValue::Use(Operand::Copy(Place::Local(output))), ty, repr));
        }
        if let Expression::StaticMemberExpression(m) = &c.callee {
            return self.member_call(c, m, ty, repr);
        }

        // `this.#m(...)`, which is always exact: a private member is reachable
        // only from inside the class that declares it, so no subclass can
        // replace it and there is nothing to dispatch on.
        if let Expression::PrivateFieldExpression(pf) = &c.callee {
            let name = format!("#{}", pf.field.name);
            let Ty::Class(cls) = self.node_ty(pf.object.node_id()).inner().clone() else {
                return err(self.file, pf.span, format!("`{name}` is only on a class"));
            };
            // A method with type parameters of its own, under the instance
            // checking chose for this call.
            let name = self
                .a
                .call_target
                .get(&(self.scope, c.node_id()))
                .filter(|k| self.a.classes.get(&cls).is_some_and(|ci| ci.methods.contains_key(*k)))
                .cloned()
                .unwrap_or(name);
            let Some(sig) = self.a.classes.get(&cls).and_then(|ci| ci.methods.get(&name)).cloned()
            else {
                // On `this` only: a declined direct call falls through to the
                // value call, which reads the receiver a second time.
                if matches!(pf.object.without_parentheses(), Expression::ThisExpression(_))
                    && self.a.receiver_field(&cls, &name).is_some()
                {
                    let (orv, ot, or_) = self.expr(&pf.object)?;
                    let recv = self.materialise(orv, ot, or_);
                    if let Some(v) = self.receiver_field_call(&cls, &name, &recv, c, &ty, repr)? {
                        return Ok(v);
                    }
                }
                return self.value_call(c);
            };
            let (orv, ot, or_) = self.expr(&pf.object)?;
            let recv = self.materialise(orv, ot, or_);
            let mut args = vec![recv];
            args.extend(self.args_for(c, &sig)?);
            let rv = self.user_call(sig.ll_name.clone(), args, ty.clone(), repr);
            return Ok((rv, ty, repr));
        }

        if matches!(&c.callee, Expression::Super(_)) {
            return self.super_ctor(c);
        }

        if let Expression::Identifier(id) = &c.callee {
            let sym = self.sym_of_ref(id);
            if sym.is_none() && id.name.as_str() == "taskGroup" {
                return self.task_group(c, ty, repr);
            }
            if sym.is_none()
                && let Some(v) = self.global_fn(id.name.as_str(), c, ty.clone(), repr)?
            {
                return Ok(v);
            }
            if let Some((module, member)) = sym.and_then(|s| self.a.imports.get(&s)).cloned()
                && let Some(m) = crate::api::resolved(&module)
            {
                return self.module_call(Dep::Builtin(m), &member, c, ty, repr);
            }
            // A local of function type shadows a declaration of the same name,
            // and is called through its closure rather than directly.
            let shadowed = sym.is_some_and(|s| self.vars.contains_key(&s));
            if shadowed {
                let l = self.vars[&sym.unwrap()];
                // A local declared as a union that a `typeof` test settled on
                // its function half is called through the closure that
                // narrowing reads out of the tagged word, so the read is the
                // ordinary one rather than the declaration's.
                let narrowed = self.node_ty_opt(id.node_id());
                if !matches!(self.body.ty_of(l).inner(), Ty::Fn(_))
                    && narrowed.as_ref().is_some_and(|t| matches!(t.inner(), Ty::Fn(_)))
                {
                    let (rv, t, r) = self.expr(&c.callee)?;
                    let Ty::Fn(f) = t.inner().clone() else { unreachable!("just matched") };
                    let held = self.materialise(rv, t.clone(), r);
                    let impure = self.rest_impure(c.arguments.iter().map(|a| a.as_expression()));
                    let held = self.snapshot(held, &t, r, impure);
                    let (args, count) = self.closure_args(c, &f)?;
                    let rv = self
                        .closure_call_n(Callee::Closure(held), args, count, f.ret.clone(), Repr::F64);
                    return self.narrowed_call(c, rv, f.ret.clone(), Repr::F64);
                }
                if matches!(self.body.ty_of(l).inner(), Ty::Fn(_)) {
                    let Ty::Fn(f) = self.body.ty_of(l).inner().clone() else { unreachable!() };
                    // A captured local lives in a cell, and the closure is
                    // what the cell holds rather than the cell itself.
                    // Calling the cell read its one word as the code pointer
                    // and jumped into the environment.
                    let place = if self.body.locals[l as usize].boxed {
                        Place::Cell(l)
                    } else {
                        Place::Local(l)
                    };
                    let ty = Ty::Fn(Arc::clone(&f));
                    let impure = self.rest_impure(c.arguments.iter().map(|a| a.as_expression()));
                    let held = self.snapshot(Operand::Copy(place), &ty, Repr::F64, impure);
                    let callee = Callee::Closure(held);
                    let (args, count) = self.closure_args(c, &f)?;
                    let rv = self.closure_call_n(callee, args, count, f.ret.clone(), Repr::F64);
                    return self.narrowed_call(c, rv, f.ret.clone(), Repr::F64);
                }
            }
            if !shadowed {
                // A specialized prototype-factory site (or top-level `const` alias of one)
                // lowers to a direct static call into its constructor wrapper so `inline::run`
                // can inline the allocation + field store straight into the caller.
                if let Some(s) = sym
                    && let Some(site) = self.a.resolve_factory_site(s).cloned()
                {
                    return self.call_factory_site(&site, c, ty, repr);
                }
                // A generic call names a body compiled for one set of type
                // arguments, and which one is what inference worked out. It is
                // read here rather than worked out again, so the two cannot
                // disagree about which body the call goes to.
                if let Some(key) = self.a.call_target.get(&(self.scope, c.node_id()))
                    && let Some(sig) = self.a.fns.get(key).cloned()
                {
                    return self.call_free(&sig, c, ty, repr);
                }
                if let Some(sig) = self.fn_sig(id.name.as_str()).cloned() {
                    return self.call_free(&sig, c, ty, repr);
                }
            }
        }
        self.value_call(c)
    }

    /// The answer of a call through an overload-set value, read down to the
    /// signature the call matched.
    ///
    /// An overloaded function has one entry, so what the entry declares is
    /// the widest of the set and the value it built is one member of that.
    /// Which member is what the call site matched, and the checker recorded
    /// it: the read is the tag test `checked_narrow` makes, so a value that
    /// is not the member stops rather than being taken at the widest's word.
    fn narrowed_call(
        &mut self,
        c: &'a CallExpression<'a>,
        rv: RValue,
        ret: Ty,
        repr: Repr,
    ) -> R<(RValue, Ty, Repr)> {
        self.narrowed_node(c.node_id(), rv, ret, repr)
    }

    fn narrowed_node(
        &mut self,
        node: NodeId,
        rv: RValue,
        ret: Ty,
        repr: Repr,
    ) -> R<(RValue, Ty, Repr)> {
        let Some(want) = self.a.narrow_call.get(&(self.scope, node)).cloned() else {
            return Ok((rv, ret, repr));
        };
        if want == ret {
            return Ok((rv, ret, repr));
        }
        // An overload declared to answer `null` answers nothing a member of
        // the sum could hold. The call still runs for what it does.
        if want == Ty::Null {
            let _ = self.into_temp(rv, ret, repr);
            return Ok((RValue::Use(Operand::Const(Const::Null)), Ty::Null, Repr::Int));
        }
        // A method answering `this` called on a subclass, which is the
        // receiver it was handed: the same object under its own class.
        if matches!(ret.inner(), Ty::Shape(_) | Ty::Class(_) | Ty::Iface(_))
            && matches!(want.inner(), Ty::Iface(_) | Ty::Class(_))
        {
            return Ok(self.convert(rv, ret, repr, &want, Repr::F64));
        }
        let (rv, ty, r) = self.checked_narrow(rv, ret, repr, &want)?;
        Ok((rv, ty, r))
    }

    /// A function value reached through anything but a name: an element of an
    /// array of them, a field read out of a record, the answer of another
    /// call, or a `const` a module exported. There is nothing to look up, so
    /// the callee is the ordinary expression it is written as and the call is
    /// the indirect one a closure in a variable already gets.
    fn value_call(&mut self, c: &'a CallExpression<'a>) -> R<(RValue, Ty, Repr)> {
        if let Some(result) = self.direct_dynamic_call(c, &Ty::Unknown)? {
            return Ok(result);
        }

        let callee = self.node_ty(c.callee.node_id());
        if *callee.inner() == Ty::Never {
            return self.never_callee_call(c);
        }
        if let Ty::Module(dep) = callee.inner().clone() {
            let ty = self.node_ty(c.node_id());
            let repr = self.node_repr(c.node_id());
            match dep {
                Dep::Builtin(m @ ("assert" | "assert.strict")) => {
                    return self.module_call(Dep::Builtin(m), "ok", c, ty, repr);
                }
                Dep::File(f)
                    if self
                        .graph
                        .unit(f)
                        .path
                        .to_string_lossy()
                        .replace('\\', "/")
                        .ends_with("lib/node/test/index.ts") =>
                {
                    return self.module_call(Dep::File(f), "test", c, ty, repr);
                }
                _ => {}
            }
        }
        if matches!(callee.inner(), Ty::Sum(_)) && self.fn_sum(&callee).is_some() {
            let (rv, t, r) = self.expr(&c.callee)?;
            let held = self.materialise(rv, t.clone(), r);
            let impure = self.rest_impure(c.arguments.iter().map(|a| a.as_expression()));
            let held = self.snapshot(held, &t, r, impure);
            return self.fn_sum_call(c, held, &t);
        }
        let dynamic = callee == Ty::Any
            || (self.graph.unit(self.file).program.source_type.is_javascript() && callee == Ty::Unknown);
        let has_spread = c.arguments.iter().any(|a| matches!(a, Argument::SpreadElement(_)));
        if dynamic
            && !c.optional
            && !has_spread
            && c.arguments.len() <= 5
            && c.arguments.iter().all(|a| {
                a.as_expression()
                    .is_some_and(|e| self.can_widen_to_unknown(&self.node_ty(e.node_id())))
            })
        {
            let (rv, t, r) = self.expr(&c.callee)?;
            let (rv, t, r) = self.convert(rv, t, r, &Ty::Unknown, Repr::F64);
            let fn_val = self.materialise(rv, t, r);
            let impure_all = self.rest_impure(c.arguments.iter().map(|a| a.as_expression()));
            let fn_val = self.snapshot(fn_val, &Ty::Unknown, Repr::F64, impure_all);
            let n_pos = c.arguments.len();
            let mut call_args = Vec::with_capacity(2 + n_pos);
            call_args.push(fn_val.clone());
            call_args.push(Operand::Const(Const::Undef));
            for (i, arg) in c.arguments.iter().enumerate() {
                if let Some(e) = arg.as_expression() {
                    let (arv, at, ar) = self.expr_as(e, &Ty::Unknown, Repr::F64)?;
                    let val = self.materialise(arv, at, ar);
                    let later = self.rest_impure(c.arguments[i + 1..].iter().map(|a| a.as_expression()));
                    call_args.push(self.snapshot(val, &Ty::Unknown, Repr::F64, later));
                }
            }
            let held_tag = self.into_temp(RValue::SumTag(fn_val.clone()), Ty::Num, Repr::Int);
            let is_desc = self.into_temp(
                RValue::Binary(
                    BinOp::Eq,
                    held_tag,
                    Operand::Const(Const::Int(i64::from(self.desc_tag(&Ty::Unknown)))),
                ),
                Ty::Bool,
                Repr::Int,
            );
            let non_null = self.into_temp(
                RValue::Binary(BinOp::Ne, fn_val.clone(), Operand::Const(Const::Null)),
                Ty::Bool,
                Repr::Int,
            );
            let non_undef = self.into_temp(
                RValue::Binary(BinOp::Ne, fn_val, Operand::Const(Const::Undef)),
                Ty::Bool,
                Repr::Int,
            );
            let present = self.into_temp(RValue::Binary(BinOp::BitAnd, non_null, non_undef), Ty::Bool, Repr::Int);
            let both = self.into_temp(RValue::Binary(BinOp::BitAnd, is_desc, present), Ty::Bool, Repr::Int);
            let (call_bb, fail_bb) = (self.fresh(), self.fresh());
            self.terminate(Term::If { cond: both, then: call_bb, else_: fail_bb });
            self.start(fail_bb);
            let refuse = self.rt_call("ts_unknown_cast", vec![], Ty::Void, Repr::Int);
            self.emit(StmtKind::Eval(refuse));
            self.terminate(Term::Unreachable);
            self.start(call_bb);
            let helper = self.unknown_fn_caller(n_pos)?;
            let rv = self.user_call(helper, call_args, Ty::Unknown, Repr::F64);
            return Ok((rv, Ty::Any, Repr::F64));
        }
        let signature = if dynamic { Ty::Fn(Arc::new(crate::ty::FnTy::any_fn())) } else { callee };
        if let Ty::Fn(f) = signature.inner().clone() {
            let (rv, t, r) = match self.asserted_callee(&c.callee)? {
                Some(value) => value,
                None => self.expr(&c.callee)?,
            };
            let (rv, t, r) = if dynamic || matches!(t.inner(), Ty::Unknown | Ty::Sum(_)) {
                self.checked_narrow(rv, t, r, &signature)?
            } else { (rv, t, r) };
            let held = self.materialise(rv, t.clone(), r);
            let impure = self.rest_impure(c.arguments.iter().map(|a| a.as_expression()));
            let held = self.snapshot(held, &t, r, impure);
            let (args, count) = self.closure_args(c, &f)?;
            let rv =
                self.closure_call_n(Callee::Closure(held), args, count, f.ret.clone(), Repr::F64);
            if dynamic { return Ok((rv, Ty::Any, Repr::F64)); }
            return self.narrowed_call(c, rv, f.ret.clone(), Repr::F64);
        }
        // A C function, reached the same way and lowered to one `call` with the
        // C types its signature named. The address is a field read like any
        // other; what is not like any other is that the types on the call are
        // the signature's rather than the arguments'.
        if let Ty::Foreign(sig) = self.node_ty(c.callee.node_id()).inner().clone() {
            let (rv, t, r) = self.expr(&c.callee)?;
            let ptr = self.materialise(rv, t, r);
            return crate::build::lower::ffi::call(self, c, ptr, &sig, c.span);
        }
        err(self.file, c.span, "this call form is not supported yet in the MIR builder")
    }

    /// Lower a call whose callee was narrowed to `never` (e.g. after an
    /// exhaustive type guard accompanied by `@ts-expect-error`): read the
    /// underlying un-narrowed value and invoke it if it is a closure or sum,
    /// narrowing through `unknown` -> `any_fn` otherwise.
    fn never_callee_call(&mut self, c: &'a CallExpression<'a>) -> R<(RValue, Ty, Repr)> {
        let fallback_result = |this: &Self| {
            let want = this.node_ty(c.node_id());
            let wr = if matches!(want, Ty::Any | Ty::Unknown) {
                Repr::F64
            } else {
                this.node_repr(c.node_id())
            };
            (RValue::Use(zero_of(&want, wr)), want, wr)
        };
        let prev = std::mem::replace(&mut self.no_narrow, true);
        let read = self.expr(&c.callee);
        self.no_narrow = prev;
        let (rv, t, r) = read?;
        if *t.inner() == Ty::Never {
            if !matches!(rv, RValue::Use(_)) {
                self.emit(StmtKind::Eval(rv));
            }
            return Ok(fallback_result(self));
        }
        if matches!(t.inner(), Ty::Sum(_)) && self.fn_sum(&t).is_some() {
            let held = self.materialise(rv, t.clone(), r);
            let impure = self.rest_impure(c.arguments.iter().map(|a| a.as_expression()));
            let held = self.snapshot(held, &t, r, impure);
            return self.fn_sum_call(c, held, &t);
        }
        let (rv, t, r, f, is_any) = if let Ty::Fn(f) = t.inner().clone() {
            let (rv, t, r) = if t.is_opt() {
                let held = self.materialise(rv, t.clone(), r);
                let absent = self.is_nullish(held.clone(), &t);
                self.stop_where(absent);
                let (payload, pr) = self.payload_of(held, &t, r);
                (RValue::Use(payload), Ty::Fn(Arc::clone(&f)), pr)
            } else {
                (rv, t, r)
            };
            (rv, t, r, f, false)
        } else {
            let any_fn = Arc::new(crate::ty::FnTy::any_fn());
            let signature = Ty::Fn(Arc::clone(&any_fn));
            let (rv, t, r) = if matches!(t.inner(), Ty::Unknown | Ty::Sum(_)) {
                (rv, t, r)
            } else if self.can_widen_to_unknown(&t) {
                self.convert(rv, t, r, &Ty::Unknown, Repr::F64)
            } else {
                if !matches!(rv, RValue::Use(_)) {
                    self.emit(StmtKind::Eval(rv));
                }
                self.stop_asserting();
                let after = self.fresh();
                self.start(after);
                return Ok(fallback_result(self));
            };
            let (rv, t, r) = self.checked_narrow(rv, t, r, &signature)?;
            if !matches!(t.inner(), Ty::Fn(_)) {
                if !matches!(rv, RValue::Use(_)) {
                    self.emit(StmtKind::Eval(rv));
                }
                self.stop_asserting();
                let after = self.fresh();
                self.start(after);
                return Ok(fallback_result(self));
            }
            (rv, t, r, any_fn, true)
        };
        let held = self.materialise(rv, t.clone(), r);
        let impure = self.rest_impure(c.arguments.iter().map(|a| a.as_expression()));
        let held = self.snapshot(held, &t, r, impure);
        let (args, count) = self.closure_args(c, &f)?;
        let rv = self.closure_call_n(Callee::Closure(held), args, count, f.ret.clone(), Repr::F64);
        if is_any {
            Ok((rv, Ty::Any, Repr::F64))
        } else {
            self.narrowed_call(c, rv, f.ret.clone(), Repr::F64)
        }
    }

    /// `f!()` or `(f as F)()` where `f` may be absent. node throws off the
    /// call, naming what was called, rather than off a read, so the test is
    /// the assertion's and the message the call's.
    fn asserted_callee(&mut self, callee: &'a Expression<'a>) -> R<Option<(RValue, Ty, Repr)>> {
        let callee = callee.without_parentheses();
        let inner = match callee {
            Expression::TSNonNullExpression(n) => &n.expression,
            Expression::TSAsExpression(a) => &a.expression,
            _ => return Ok(None),
        };
        let held = self.node_ty(inner.node_id());
        let want = self.node_ty(callee.node_id());
        if !held.is_opt() || want.is_opt() || !matches!(held.inner(), Ty::Fn(_)) {
            return Ok(None);
        }
        let wr = self.node_repr(callee.node_id());
        let (rv, ty, repr) = self.expr(inner)?;
        let o = self.materialise(rv, ty.clone(), repr);
        let missing = self.is_nullish(o.clone(), &ty);
        let present = self.fresh();
        let absent = self.fresh();
        self.terminate(Term::If { cond: missing, then: absent, else_: present });
        self.start(absent);
        let message = self.intern(&format!("{} is not a function", call_site_text(inner)));
        let throw = self.rt_call("ts_not_a_function", vec![Operand::Const(Const::Str(message))], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(throw));
        self.terminate(Term::Unreachable);
        self.start(present);
        Ok(Some(self.convert(RValue::Use(o), ty.inner().clone(), repr, &want, wr)))
    }

    /// The members of a union every one of which is a function.
    pub(in crate::build) fn fn_sum(&self, ty: &Ty) -> Option<Vec<Ty>> {
        let members = self.a.tagged_members(ty.inner())?;
        (!members.is_empty() && members.iter().all(|m| matches!(m, Ty::Fn(f) if !f.construct))).then_some(members)
    }

    /// A call through a union of functions, `held` being the tagged value: the
    /// tag says which closure is in there, and each is called at its own
    /// signature with its answer converted to the union the call answers.
    pub(in crate::build) fn fn_sum_call(
        &mut self,
        c: &'a CallExpression<'a>,
        held: Operand,
        ty: &Ty,
    ) -> R<(RValue, Ty, Repr)> {
        let node = c.node_id();
        let want = self.node_ty(node);
        let wr = self.node_repr(node);
        let of = ty.inner().clone();
        let members = self.fn_sum(&of).unwrap_or_default();
        let out = self.temp(want.clone(), wr);
        let join = self.fresh();
        let seen = self.into_temp(RValue::SumTag(held.clone()), Ty::Num, Repr::Int);
        for (i, member) in members.iter().enumerate() {
            let Ty::Fn(f) = member else { unreachable!("`fn_sum` answers functions") };
            let last = i + 1 == members.len();
            let next = if last { join } else { self.fresh() };
            if !last {
                let Some((_, tag)) = self.a.slot_of(&of, member) else {
                    return err(self.file, c.span, "a member of this union of functions has no tag");
                };
                let is = self.into_temp(
                    RValue::Binary(BinOp::Eq, seen.clone(), Operand::Const(Const::Int(i64::from(tag)))),
                    Ty::Bool,
                    Repr::Int,
                );
                let this = self.fresh();
                self.terminate(Term::If { cond: is, then: this, else_: next });
                self.start(this);
            }
            let read = self.tagged_member_read(&of, member, held.clone(), Repr::F64);
            let (args, count) = self.closure_args(c, f)?;
            let rv = self.closure_call_n(Callee::Closure(read), args, count, f.ret.clone(), Repr::F64);
            let (rv, _, _) = self.convert(rv, f.ret.clone(), Repr::F64, &want, wr);
            self.emit(StmtKind::Assign(Place::Local(out), rv));
            self.terminate(Term::Goto(join));
            if last {
                break;
            }
            self.start(next);
        }
        self.start(join);
        Ok((RValue::Use(Operand::Copy(Place::Local(out))), want, wr))
    }

    pub(in crate::build) fn direct_dynamic_call(
        &mut self, c: &'a CallExpression<'a>, want: &Ty,
    ) -> R<Option<(RValue, Ty, Repr)>> {
        let is_dyn = self.node_ty(c.callee.node_id()) == Ty::Any
            || (self.graph.unit(self.file).program.source_type.is_javascript()
                && self.node_ty(c.callee.node_id()) == Ty::Unknown);
        if c.optional || !is_dyn
            || c.arguments.iter().any(|arg| arg.as_expression().is_none())
        {
            return Ok(None);
        }
        let params: Vec<Ty> = c.arguments.iter().map(|arg| {
            let ty = self.node_ty(arg.as_expression().expect("fixed argument").node_id()).widen_lits();
            if ty == Ty::Any { Ty::Unknown } else { ty }
        }).collect();
        let signature = crate::ty::FnTy::new(params, want.clone());
        let has_source = self.a.described.iter().any(|ty| {
            let Ty::Fn(source) = ty else { return false };
            !source.rest && !source.construct && source.this_param.is_none()
                && source.params.len() <= signature.params.len()
                && source.params == signature.params[..source.params.len()]
                && (source.ret == *want || *want == Ty::Unknown)
        });
        if !has_source { return Ok(None); }
        let (rv, ty, repr) = self.expr(&c.callee)?;
        let held = self.materialise(rv, ty.clone(), repr);
        let impure = self.rest_impure(c.arguments.iter().map(|arg| arg.as_expression()));
        let held = self.snapshot(held, &ty, repr, impure);
        let mut args = vec![held];
        for (i, arg) in c.arguments.iter().enumerate() {
            let e = arg.as_expression().expect("fixed argument");
            let ty = &signature.params[i];
            let (rv, _, _) = self.expr_as(e, ty, Repr::F64)?;
            let value = self.materialise(rv, ty.clone(), Repr::F64);
            let impure = self.rest_impure(c.arguments.iter().skip(i + 1).map(|arg| arg.as_expression()));
            args.push(self.snapshot(value, ty, Repr::F64, impure));
        }
        args.push(Operand::Const(Const::Int(c.arguments.len() as i64)));
        let name = match self.dynamic_calls.get(&signature) {
            Some(name) => name.clone(),
            None => {
                let name = format!("ts.dynamic.call.{}", self.dynamic_calls.len());
                self.dynamic_calls.insert(signature.clone(), name.clone());
                if self.defer_witnesses {
                    self.defer_helper(crate::build::DeferredHelper::DynamicCall {
                        name: name.clone(),
                        signature: signature.clone(),
                    });
                } else {
                    let built = self.build_dynamic_call_body(&name, &signature)?;
                    self.extra.push(built);
                }
                name
            }
        };
        Ok(Some((self.user_call(name, args, want.clone(), Repr::F64), want.clone(), Repr::F64)))
    }

    pub(in crate::build) fn build_dynamic_call_body(
        &mut self, name: &str, signature: &crate::ty::FnTy,
    ) -> R<Body> {
        let sources: Vec<crate::ty::FnTy> = self
            .a
            .described
            .iter()
            .filter_map(|ty| {
                if !self.desc_allowed(ty) {
                    return None;
                }
                let Ty::Fn(source) = ty else { return None };
                (!source.rest
                    && !source.construct
                    && source.this_param.is_none()
                    && source.params.len() <= signature.params.len()
                    && source.params == signature.params[..source.params.len()]
                    && (source.ret == signature.ret || signature.ret == Ty::Unknown))
                    .then(|| (**source).clone())
            })
            .collect();
        let saved = self.swap_out();
        let saved_unwind_entry = std::mem::take(&mut self.unwind_entry);
        let built = self.dynamic_call_body(name, signature, &sources);
        self.unwind_entry = saved_unwind_entry;
        self.swap_in(saved);
        built
    }

    fn dynamic_call_body(
        &mut self, name: &str, input: &crate::ty::FnTy, sources: &[crate::ty::FnTy],
    ) -> R<Body> {
        let fallback = format!("{name}.fallback");
        if self.lifted.insert(fallback.clone()) {
            match self.dynamic_call_fallback(&fallback, input) {
                Ok(built) => self.extra.push(built),
                Err(e) => {
                    self.lifted.remove(&fallback);
                    return Err(e);
                }
            }
        }
        let (receiver, taken, count) = self.start_adapter_body(name, input, Ty::Unknown, None);
        let receiver = Operand::Copy(Place::Local(receiver));
        let out = self.temp(input.ret.clone(), Repr::F64);
        let join = self.fresh();
        for source in sources {
            let source_ty = Ty::Fn(Arc::new(source.clone()));
            let matches = self.into_temp(RValue::DescIs {
                value: receiver.clone(), ask: crate::mir::DescAsk::Exact(source_ty.clone()),
                tag: self.desc_tag(&Ty::Unknown),
            }, Ty::Bool, Repr::Int);
            let call = self.fresh();
            let next = self.fresh();
            self.terminate(Term::If { cond: matches, then: call, else_: next });
            self.start(call);
            let callee = self.tagged_member_read(&Ty::Unknown, &source_ty, receiver.clone(), Repr::F64);
            let args = taken.iter().take(source.params.len()).map(|id| Operand::Copy(Place::Local(*id))).collect();
            let rv = self.closure_call_n(Callee::Closure(callee), args,
                Operand::Copy(Place::Local(count)), source.ret.clone(), Repr::F64);
            let rv = if matches!(source.ret, Ty::Void | Ty::Never) {
                self.emit(StmtKind::Eval(rv));
                RValue::Use(Operand::Const(Const::Undef))
            } else {
                self.convert(rv, source.ret.clone(), Repr::F64, &input.ret, Repr::F64).0
            };
            self.emit(StmtKind::Assign(Place::Local(out), rv));
            self.terminate(Term::Goto(join));
            self.start(next);
        }
        let mut args = vec![receiver];
        args.extend(taken.iter().map(|local| Operand::Copy(Place::Local(*local))));
        args.push(Operand::Copy(Place::Local(count)));
        let rv = self.user_call(fallback, args, input.ret.clone(), Repr::F64);
        self.emit(StmtKind::Assign(Place::Local(out), rv));
        self.terminate(Term::Goto(join));
        self.start(join);
        Ok(self.finish_adapter_body(RValue::Use(Operand::Copy(Place::Local(out))),
            input.ret.clone(), Repr::F64, &input.ret))
    }

    fn dynamic_call_fallback(&mut self, name: &str, input: &crate::ty::FnTy) -> R<Body> {
        let (receiver, taken, count) = self.start_adapter_body(name, input, Ty::Unknown, None);
        if !input.rest
            && input.params.len() <= 5
            && input.params.iter().all(|p| self.can_widen_to_unknown(p))
            && (matches!(input.ret, Ty::Void | Ty::Never) || self.can_narrow_from_unknown(&input.ret))
        {
            let recv = Operand::Copy(Place::Local(receiver));
            let held_tag = self.into_temp(RValue::SumTag(recv.clone()), Ty::Num, Repr::Int);
            let is_desc = self.into_temp(
                RValue::Binary(
                    BinOp::Eq,
                    held_tag,
                    Operand::Const(Const::Int(i64::from(self.desc_tag(&Ty::Unknown)))),
                ),
                Ty::Bool,
                Repr::Int,
            );
            let non_null = self.into_temp(
                RValue::Binary(BinOp::Ne, recv.clone(), Operand::Const(Const::Null)),
                Ty::Bool,
                Repr::Int,
            );
            let non_undef = self.into_temp(
                RValue::Binary(BinOp::Ne, recv.clone(), Operand::Const(Const::Undef)),
                Ty::Bool,
                Repr::Int,
            );
            let present = self.into_temp(RValue::Binary(BinOp::BitAnd, non_null, non_undef), Ty::Bool, Repr::Int);
            let both = self.into_temp(RValue::Binary(BinOp::BitAnd, is_desc, present), Ty::Bool, Repr::Int);
            let (call_bb, fail_bb) = (self.fresh(), self.fresh());
            self.terminate(Term::If { cond: both, then: call_bb, else_: fail_bb });
            self.start(fail_bb);
            let refuse = self.rt_call("ts_unknown_cast", vec![], Ty::Void, Repr::Int);
            self.emit(StmtKind::Eval(refuse));
            self.terminate(Term::Unreachable);
            self.start(call_bb);
            let mut call_args = Vec::with_capacity(2 + taken.len());
            call_args.push(recv);
            call_args.push(Operand::Const(Const::Undef));
            for (local, pty) in taken.iter().zip(&input.params) {
                let (rv, t, r) = self.convert(
                    RValue::Use(Operand::Copy(Place::Local(*local))),
                    pty.clone(),
                    Repr::F64,
                    &Ty::Unknown,
                    Repr::F64,
                );
                call_args.push(self.materialise(rv, t, r));
            }
            let helper = self.unknown_fn_caller(taken.len())?;
            let rv = self.user_call(helper, call_args, Ty::Unknown, Repr::F64);
            let (rv, ty, repr) = self.checked_narrow(rv, Ty::Unknown, Repr::F64, &input.ret)?;
            let mut body = self.finish_adapter_body(rv, ty, repr, &input.ret);
            body.cold = true;
            body.noinline = true;
            return Ok(body);
        }
        let arguments = super::lambda::AdapterInput { sig: input, taken: &taken, count };
        let any = crate::ty::FnTy::any_fn();
        let (rv, ty, repr) = self.checked_narrow(RValue::Use(Operand::Copy(Place::Local(receiver))),
            Ty::Unknown, Repr::F64, &Ty::Fn(Arc::new(any.clone())))?;
        let callee = self.materialise(rv, ty, repr);
        let mut args = self.adapter_arguments(&arguments, &any, &[]);
        if any.this_param.is_some() {
            args.insert(0, Operand::Const(Const::Undef));
        }
        let rv = self.closure_call_n(Callee::Closure(callee), args,
            Operand::Copy(Place::Local(count)), Ty::Unknown, Repr::F64);
        let (rv, ty, repr) = self.checked_narrow(rv, Ty::Unknown, Repr::F64, &input.ret)?;
        let mut body = self.finish_adapter_body(rv, ty, repr, &input.ret);
        body.cold = true;
        body.noinline = true;
        Ok(body)
    }

    /// `console.log(a, b)` becomes a begin, one call per argument typed by what
    /// it is, and an end. The runtime owns the separator and the newline.
    /// `super(...)` runs the base constructor on the object being built. It is
    /// not a call through a vtable: the class is known at the call site.
    fn super_ctor(&mut self, c: &'a CallExpression<'a>) -> R<(RValue, Ty, Repr)> {
        let Some(cls) = self.body.self_class.clone() else {
            return err(self.file, c.span, "`super()` outside a constructor");
        };
        let Some(this) = self.this_local else {
            return err(self.file, c.span, "`super()` outside a constructor");
        };
        let Some(base) = self.a.classes.get(&cls).and_then(|i| i.base.clone()) else {
            // The runtime value this class extends already exists, made
            // before the constructor ran; `super(...)` makes it the value its
            // arguments describe. An `EventTarget` has nothing to be told.
            return match self.a.classes.get(&cls).and_then(|i| i.native.clone()) {
                Some(Ty::Event) => {
                    let mut args = vec![Operand::Copy(Place::Local(this))];
                    args.extend(self.event_arguments("Event", &c.arguments, c.span)?);
                    let rv = self.rt_call("ts_event_init", args, Ty::Void, Repr::Int);
                    self.emit(StmtKind::Eval(rv));
                    Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::Int))
                }
                Some(Ty::EventTarget) => {
                    Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::Int))
                }
                _ => err(self.file, c.span, format!("`{cls}` has no base class")),
            };
        };
        let info = self.a.classes[&base].clone();
        let params = info.ctor.clone().unwrap_or_default();
        let forward_arguments = c.arguments.len() == 1
            && matches!(
                &c.arguments[0],
                Argument::SpreadElement(sp)
                    if matches!(sp.argument.without_parentheses(), Expression::Identifier(id) if id.name == "arguments" && self.sym_of_ref(id).is_none())
            );
        let call_args = if forward_arguments {
            let own_info = self.a.classes[&cls].clone();
            let own_params = own_info.ctor.clone().unwrap_or_default();
            let own_reprs = own_info.ctor_repr.clone();
            let mut vals = Vec::new();
            for (i, want_ty) in params.iter().enumerate() {
                let want_repr = info.ctor_repr.get(i).copied().unwrap_or(Repr::F64);
                if let (Some(&param_local), Some(got_ty)) = (self.body.params.get(i + 1), own_params.get(i)) {
                    let got_repr = own_reprs.get(i).copied().unwrap_or(Repr::F64);
                    let (rv, t, r) = self.convert(
                        RValue::Use(Operand::Copy(Place::Local(param_local))),
                        got_ty.clone(),
                        got_repr,
                        want_ty,
                        want_repr,
                    );
                    vals.push(self.materialise(rv, t, r));
                } else {
                    break;
                }
            }
            self.pad_argument_slots(&mut vals, &params, &info.ctor_repr);
            if info.ctor_takes_argc() {
                let argc = if own_info.ctor_takes_argc() {
                    self.body
                        .params
                        .get(1 + own_params.len())
                        .map(|&l| Operand::Copy(Place::Local(l)))
                        .unwrap_or(Operand::Const(Const::Int(own_params.len() as i64)))
                } else {
                    Operand::Const(Const::Int(own_params.len() as i64))
                };
                vals.push(argc);
            }
            vals
        } else {
            let packed = self.lower_arguments(&c.arguments, c.span, &params, &info.ctor_repr, info.ctor_rest)?;
            let mut call_args = packed.values;
            if info.ctor_takes_argc() {
                self.pad_argument_slots(&mut call_args, &params, &info.ctor_repr);
                call_args.push(packed.count);
            }
            call_args
        };
        let mut args = vec![Operand::Copy(Place::Local(this))];
        args.extend(call_args);
        // A base with no constructor and no field initialisers has no body to
        // run, so there is no symbol to call: `abstract class S { abstract m() }`
        // and a subclass writing `super()` named one that was never emitted.
        // `has_ctor` is the same question the constructor builder asks before
        // emitting one, so the two cannot disagree.
        if !info.has_ctor {
            return Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Undef, Repr::F64));
        }
        let rv = self.user_call(format!("ts.{base}.ctor"), args, Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(rv));
        Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::Int))
    }


    /// `Array.from(x, f)`'s second half, which is the map node applies per
    /// element with the index beside it.
    ///
    /// Written out here rather than by reaching `Array.prototype.map`, because
    /// the `{ length: n }` form has no source to read at all: node hands the
    /// callback `undefined` and the index, and that is what makes the idiom a
    /// range rather than a map. `src` is `None` for exactly that case.
    fn array_from_map(
        &mut self,
        src: Option<(Operand, Ty)>,
        len: Operand,
        cb: &'a Expression<'a>,
        ty: &Ty,
        span: Span,
    ) -> R<(RValue, Ty, Repr)> {
        let Ty::Array(out_elem) = ty.inner().clone() else {
            return err(self.file, span, "`Array.from` answers an array");
        };
        let out_elem = Arc::unwrap_or_clone(out_elem);
        let out_repr = self.elem_r(&out_elem);
        let (size, _) = out_elem.layout(out_repr, self.a.target);
        let (crv, ct, cr) = self.expr(cb)?;
        let cb_ret = match ct.inner() {
            Ty::Fn(f) => f.ret.clone(),
            _ => out_elem.clone(),
        };
        let callback = self.materialise(crv, ct, cr);
        // The whole length up front, because every slot is written: the map
        // answers one element for one, so there is nothing to push.
        let seed = self.rt_call(
            "ts_array_new",
            vec![
                Operand::Const(Const::Int(size as i64)),
                len.clone(),
                Operand::Const(Const::AnyOps(out_elem.clone())),
            ],
            ty.clone(),
            Repr::F64,
        );
        let out = self.materialise(seed, ty.clone(), Repr::F64);
        let Some(out_l) = out.local() else {
            return err(self.file, span, "`Array.from` needs its answer in a local");
        };
        let i = self.body.new_local(Ty::Num, Repr::Int, Some("i".into()));
        self.emit(StmtKind::Assign(
            Place::Local(i),
            RValue::Use(Operand::Const(Const::Int(0))),
        ));
        let head = self.fresh();
        let body_b = self.fresh();
        let end = self.fresh();
        self.terminate(Term::Goto(head));

        self.start(head);
        let more = self.into_temp(
            RValue::Binary(BinOp::Lt, Operand::Copy(Place::Local(i)), len),
            Ty::Bool,
            Repr::Int,
        );
        self.terminate(Term::If { cond: more, then: body_b, else_: end });

        self.start(body_b);
        let value = match &src {
            Some((arr, arr_ty)) => {
                let Ty::Array(el) = arr_ty.inner().clone() else {
                    return err(self.file, span, "`Array.from` reads from an array");
                };
                let el = Arc::unwrap_or_clone(el);
                let er = self.elem_r(&el);
                let Some(base) = arr.local() else {
                    return err(self.file, span, "`Array.from` needs its source in a local");
                };
                let item = self.into_temp(
                    RValue::Load(Place::Index {
                        base,
                        index: Box::new(Operand::Copy(Place::Local(i))),
                    }),
                    el.clone(),
                    er,
                );
                self.coerce(item, el, er, Repr::F64)
            }
            // What node passes for the length form, which is the whole reason
            // a program writes `(_, i) => ...` there.
            None => Operand::Const(Const::Undef),
        };
        let index = self.coerce(Operand::Copy(Place::Local(i)), Ty::Num, Repr::Int, Repr::F64);
        let rv = self.closure_call(
            Callee::Closure(callback),
            vec![value, index],
            2,
            cb_ret.clone(),
            Repr::F64,
        );
        let (conv, ct2, cr2) = self.convert(rv, cb_ret, Repr::F64, &out_elem, out_repr);
        let v = self.materialise(conv, ct2, cr2);
        self.emit(StmtKind::Assign(
            Place::Index { base: out_l, index: Box::new(Operand::Copy(Place::Local(i))) },
            RValue::Use(v),
        ));
        self.emit(StmtKind::Assign(
            Place::Local(i),
            RValue::Binary(
                BinOp::Add,
                Operand::Copy(Place::Local(i)),
                Operand::Const(Const::Int(1)),
            ),
        ));
        self.terminate(Term::Goto(head));

        self.start(end);
        Ok((RValue::Use(out), ty.clone(), Repr::F64))
    }

    /// The conversion functions that are not attached to anything: String(x),
    /// Number(s), parseInt and friends.
    pub(in crate::build) fn global_fn(
        &mut self,
        name: &str,
        c: &'a CallExpression<'a>,
        ty: Ty,
        repr: Repr,
    ) -> R<Option<(RValue, Ty, Repr)>> {
        if name == "Array" {
            return Ok(Some(self.build_array_ctor(&c.arguments, ty, c.span)?));
        }
        let Some(entry) = crate::api::find("", name) else { return Ok(None) };
        if let Some(why) = entry.lower.unbuilt_global(name) {
            return err(self.file, c.span, why);
        }
        let sig = self.api_signature(entry, &Ty::Void, c.span)?;
        // A global whose lowering is a runtime call needs nothing from here.
        // The signature says what to coerce the arguments to and the lowering
        // says how they line up, which is how the module half has always
        // worked; without this every free function had to be a case below,
        // and the four that are, are the four whose lowering is control flow
        // rather than a call.
        if let crate::api::Lower::Rt(helper, spec) = entry.lower {
            let Some(rt) = crate::rt::find(helper) else {
                return err(self.file, c.span, format!("the runtime has no `{helper}`"));
            };
            let given = c.arguments.len();
            let argr = crate::api::rt_arg_reprs(spec, rt, sig.params.len());
            let supplied = self.args_as(c, &sig.params, &argr)?;
            let args =
                self.table_args(spec, &supplied, given, None, None, c.span, ("", name), &sig.ret)?;
            let ret = sig.ret.clone();
            let rv = self.rt_call(rt.name, args, ret.clone(), Repr::F64);
            return Ok(Some((rv, ret, Repr::F64)));
        }
        // A local binding of the same name wins, and the caller already ruled
        // that out before reaching here.
        match name {
            // The one global whose lowering is a whole file, because what it
            // reads is an options object written at the call rather than a
            // list of arguments.
            // The three globals whose lowering is a file of its own rather
            // than a call, for three reasons: `fetch` reads an options object
            // written at the call, `structuredClone` walks the type it was
            // handed and names the function the emitter wrote for it, and
            // `BigInt` is four conversions under one name. Named here rather
            // than dispatched from `Lower::Custom`, because the rest of the
            // globals carry `globals::call`, which comes back to the match
            // below and would be a loop.
            "fetch" | "structuredClone" | "BigInt" => {
                let cx = crate::build::lower::Cx {
                    member: entry,
                    call: c,
                    recv: None,
                    recv_ty: Ty::Void,
                    recv_repr: Repr::F64,
                    ty,
                    repr,
                    span: c.span,
                    visible: None,
                };
                match name {
                    "fetch" => Ok(Some(crate::build::lower::httpc::fetch(self, cx)?)),
                    "BigInt" => Ok(Some(crate::build::lower::globals::big_int(self, cx)?)),
                    _ => Ok(Some(crate::build::lower::globals::structured_clone(self, cx)?)),
                }
            }
            "String" => {
                let Some(e) = c.arguments.first().and_then(|a| a.as_expression()) else {
                    return err(self.file, c.span, "`String` takes one argument");
                };
                let (rv, t, r) = self.expr(e)?;
                let o = self.materialise(rv, t.clone(), r);
                let out = self.to_string_op(o, &t, r, e.span())?;
                // `String(o)` of a `String` object is the primitive it wraps.
                if self.a.string_objects && matches!(t.inner().widen_lits(), Ty::Str) {
                    return Ok(Some((self.rt_call("ts_string_primitive", vec![out], Ty::Str, Repr::F64), Ty::Str, Repr::F64)));
                }
                Ok(Some((RValue::Use(out), Ty::Str, Repr::F64)))
            }
            "Number" => {
                let Some(e) = c.arguments.first().and_then(|a| a.as_expression()) else {
                    return err(self.file, c.span, "`Number` takes one argument");
                };
                let (rv, t, r) = self.expr(e)?;
                let o = self.materialise(rv, t.clone(), r);
                let (rv, t, r) = self.to_number_op(o, &t, r, repr, e.span())?;
                Ok(Some((rv, t, r)))
            }
            // The truthiness test `if (x)` already asks for, written as a
            // call. Every value here has one, so this takes whatever it is
            // given rather than a declared parameter type.
            "Boolean" => {
                let Some(e) = c.arguments.first().and_then(|a| a.as_expression()) else {
                    return err(self.file, c.span, "`Boolean` takes one argument");
                };
                let (rv, t, r) = self.expr(e)?;
                let o = self.materialise(rv, t.clone(), r);
                let out = self.truthy(o, &t);
                Ok(Some((RValue::Use(out), Ty::Bool, Repr::Int)))
            }
            "parseFloat" => {
                let args = self.args_as(c, &sig.params, &[Repr::F64])?;
                let rv = self.rt_call("ts_parse_float", args, ty.clone(), repr);
                Ok(Some((rv, ty, repr)))
            }
            "parseInt" => {
                let args = self.args_as(c, &sig.params, &[Repr::F64, Repr::F64])?;
                // An omitted radix means "work it out", which the runtime
                // spells as zero: a leading 0x is then hexadecimal. Passing ten
                // instead would read "0x1f" as nothing at all.
                let radix = args
                    .get(1)
                    .cloned()
                    .unwrap_or(Operand::Const(Const::F64(0f64.to_bits())));
                let rv = self.rt_call(
                    "ts_parse_int",
                    vec![args[0].clone(), radix],
                    ty.clone(),
                    repr,
                );
                Ok(Some((rv, ty, repr)))
            }
            "setTimeout" | "setInterval" | "queueMicrotask" => {
                let Some(e) = c.arguments.first().and_then(|a| a.as_expression()) else {
                    return err(self.file, c.span, format!("`{name}` needs a callback"));
                };
                // Converted to the signature the table declares, `() => void`,
                // so a callback of another shape goes behind an adapter: the
                // loop calls it as `(env, count)` and a `resolve` handed
                // straight in is `(env, value, count)`.
                let want = sig.params.first().cloned().unwrap_or(Ty::Unknown);
                let (crv, ct, cr) = self.expr_as(e, &want, Repr::F64)?;
                let cb = self.materialise(crv, ct, cr);
                // A microtask is not a timer of zero milliseconds. It goes on
                // the queue a promise reaction goes on, which node drains
                // before it looks at a timer at all; as a timer it ran after
                // every reaction already queued and after every timer already
                // armed.
                if name == "queueMicrotask" {
                    let rv =
                        self.rt_call("ts_queue_microtask", vec![cb], Ty::Void, Repr::Int);
                    self.emit(StmtKind::Eval(rv));
                    return Ok(Some((
                        RValue::Use(Operand::Const(Const::Undef)),
                        Ty::Void,
                        Repr::Int,
                    )));
                }
                let ms = match c.arguments.get(1).and_then(|a| a.as_expression()) {
                    Some(e) => {
                        let (rv, t, r) = self.expr_as(e, &Ty::Num, Repr::F64)?;
                        self.materialise(rv, t, r)
                    }
                    None => Operand::Const(Const::F64(0f64.to_bits())),
                };
                let helper = if name == "setInterval" {
                    "ts_set_interval"
                } else {
                    "ts_set_timeout"
                };
                let rv = self.rt_call(helper, vec![cb, ms], Ty::Timeout, Repr::F64);
                Ok(Some((rv, Ty::Timeout, Repr::F64)))
            }
            "isNaN" | "isFinite" => {
                let args = self.args_as(c, &sig.params, &[Repr::F64])?;
                let v = args[0].clone();
                if name == "isNaN" {
                    return Ok(Some((
                        RValue::Binary(BinOp::Ne, v.clone(), v),
                        Ty::Bool,
                        Repr::Int,
                    )));
                }
                let abs = self.into_temp(
                    RValue::Call {
                        func: Callee::Intrinsic("llvm.fabs.f64".into(), "double"),
                        args: vec![v],
                    },
                    Ty::Num,
                    Repr::F64,
                );
                let inf = Operand::Const(Const::F64(f64::INFINITY.to_bits()));
                Ok(Some((RValue::Binary(BinOp::Lt, abs, inf), Ty::Bool, Repr::Int)))
            }
            _ => Ok(None),
        }
    }

    /// `String.raw`, where `String` is the global.
    fn is_string_raw(&self, tag: &Expression<'a>) -> bool {
        matches!(tag.without_parentheses(), Expression::StaticMemberExpression(m)
            if m.property.name == "raw"
                && matches!(&m.object, Expression::Identifier(id)
                    if id.name == "String" && self.sym_of_ref(id).is_none()))
    }

    fn build_template_strings(&mut self, quasi: &'a TemplateLiteral<'a>) -> Operand {
        let mut items = Vec::new();
        let mut raw_items = Vec::new();
        for q in &quasi.quasis {
            match &q.value.cooked {
                Some(c) => {
                    let i = self.intern(c.as_str());
                    items.push(Operand::Const(Const::Str(i)));
                }
                None => {
                    items.push(Operand::Const(Const::Null));
                }
            }
            let r = self.intern(q.value.raw.as_str());
            raw_items.push(Operand::Const(Const::Str(r)));
        }
        let arr_ty = Ty::Array(Arc::new(Ty::Str));
        let cooked = self.into_temp(
            RValue::Array { elem: Ty::Str, elem_repr: Repr::F64, items, on_stack: false },
            arr_ty.clone(),
            Repr::F64,
        );
        let raw = self.into_temp(
            RValue::Array { elem: Ty::Str, elem_repr: Repr::F64, items: raw_items, on_stack: false },
            arr_ty,
            Repr::F64,
        );
        let rv = self.rt_call(
            "ts_template_strings_new",
            vec![cooked, raw],
            Ty::TemplateStrings,
            Repr::F64,
        );
        self.materialise(rv, Ty::TemplateStrings, Repr::F64)
    }

    /// A call into one of the `node:` modules. The table in `modules.rs` says
    /// which helper it becomes and how the arguments line up, so nothing about
    /// the shape of a built-in is written down twice.
    pub(in crate::build) fn tagged(&mut self, t: &'a TaggedTemplateExpression<'a>) -> R<(RValue, Ty, Repr)> {
        if self.is_string_raw(&t.tag) {
            return self.template_text(&t.quasi, true);
        }
        // `sql`SELECT ...``, which the checker has already typed and whose
        // text it built the same way this does.
        if let Expression::Identifier(id) = t.tag.without_parentheses()
            && matches!(
                self.sym_of_ref(id).map(|s| self.var_ty(s)).as_ref().map(Ty::inner),
                Some(&Ty::Sql | &Ty::SqlConn)
            )
        {
            return crate::build::lower::pg::template(self, t);
        }
        if let Expression::Identifier(id) = t.tag.without_parentheses()
            && !self.sym_of_ref(id).is_some_and(|s| self.vars.contains_key(&s))
            && let Some(sig) = self.fn_sig(id.name.as_str()).cloned()
        {
            let strings = self.build_template_strings(&t.quasi);
            let first_ty = sig.params.first().cloned().unwrap_or(Ty::TemplateStrings);
            let first_repr = sig.param_repr.first().copied().unwrap_or(Repr::F64);
            let (srv, st, sr) = self.convert(
                RValue::Use(strings),
                Ty::TemplateStrings,
                Repr::F64,
                &first_ty,
                first_repr,
            );
            let mut args = vec![self.materialise(srv, st, sr)];

            let fixed = if sig.rest { sig.params.len() - 1 } else { sig.params.len() };
            let rest_elem = match sig.params.last() {
                Some(Ty::Array(e)) if sig.rest => Some((**e).clone()),
                _ => None,
            };
            let mut packed = Vec::new();
            for (i, e) in t.quasi.expressions.iter().enumerate() {
                let slot = i + 1;
                if slot < fixed {
                    let want = sig.params[slot].clone();
                    let wr = sig.param_repr.get(slot).copied().unwrap_or(Repr::F64);
                    let (rv, ty, r) = self.expr_as(e, &want, wr)?;
                    args.push(self.materialise(rv, ty, r));
                } else {
                    let Some(want) = rest_elem.clone() else {
                        return err(
                            self.file,
                            t.span,
                            "this template has more values than the tag takes",
                        );
                    };
                    let er = self.elem_r(&want);
                    let (rv, ty, r) = self.elem_as(e, &want, er)?;
                    packed.push(self.materialise(rv, ty, r));
                }
            }
            if let Some(elem) = rest_elem {
                let elem_repr = self.elem_r(&elem);
                let arr_ty = Ty::Array(Arc::new(elem.clone()));
                let rest = self.into_temp(
                    RValue::Array { elem, elem_repr, items: packed, on_stack: false },
                    arr_ty,
                    Repr::F64,
                );
                args.push(rest);
            }
            let node = t.node_id();
            let ty = self.node_ty(node);
            let repr = self.node_repr(node);
            let rv = self.user_call(sig.ll_name, args, ty.clone(), repr);
            return Ok((rv, ty, repr));
        }
        // Callable value tag (`const sql = ...; sql<Row>`...``, member, or expression).
        let callee_node_ty = self.node_ty(t.tag.node_id());
        let dynamic = callee_node_ty == Ty::Any
            || (self.graph.unit(self.file).program.source_type.is_javascript()
                && *callee_node_ty.inner() == Ty::Unknown);
        let signature = if dynamic {
            Ty::Fn(Arc::new(crate::ty::FnTy::any_fn()))
        } else {
            callee_node_ty
        };
        let Ty::Fn(f) = signature.inner().clone() else {
            return err(self.file, t.span, "a template tag has to be a function");
        };
        let impure = self.rest_impure(t.quasi.expressions.iter().map(Some));
        let (held, recv_pair) = if f.this_param.is_some()
            && let Expression::StaticMemberExpression(m) = t.tag.without_parentheses()
        {
            let (orv, ot, or_) = self.expr(&m.object)?;
            let obj = self.materialise(orv, ot.clone(), or_);
            let obj = self.snapshot(obj, &ot, or_, impure);
            let (mrv, mt, mr) = self.member_on(
                (obj.clone(), ot.clone(), or_),
                m.property.name.as_str(),
                m.node_id(),
                m.span,
            )?;
            let (mrv, mt, mr) = if dynamic || matches!(mt.inner(), Ty::Unknown | Ty::Sum(_)) {
                self.checked_narrow(mrv, mt, mr, &signature)?
            } else {
                (mrv, mt, mr)
            };
            let held = self.materialise(mrv, mt.clone(), mr);
            let held = self.snapshot(held, &mt, mr, impure);
            (held, Some((obj, ot)))
        } else {
            let (rv, ct, cr) = self.expr(&t.tag)?;
            let (rv, ct, cr) = if dynamic || matches!(ct.inner(), Ty::Unknown | Ty::Sum(_)) {
                self.checked_narrow(rv, ct, cr, &signature)?
            } else {
                (rv, ct, cr)
            };
            let held = self.materialise(rv, ct.clone(), cr);
            let held = self.snapshot(held, &ct, cr, impure);
            (held, None)
        };
        let fixed = if f.rest { f.params.len().saturating_sub(1) } else { f.params.len() };
        let rest_elem = if f.rest {
            match f.params.last() {
                Some(Ty::Array(e)) => Some((**e).clone()),
                Some(Ty::Any | Ty::Unknown) => Some(Ty::Unknown),
                _ => None,
            }
        } else {
            None
        };
        let strings = self.build_template_strings(&t.quasi);
        let mut args = Vec::new();
        let mut packed = Vec::new();
        if fixed > 0 {
            let want0 = f.params[0].clone();
            let (srv, st, sr) = self.convert(
                RValue::Use(strings),
                Ty::TemplateStrings,
                Repr::F64,
                &want0,
                Repr::F64,
            );
            args.push(self.materialise(srv, st, sr));
        } else if let Some(elem) = &rest_elem {
            let er = self.elem_r(elem);
            let (srv, st, sr) =
                self.convert(RValue::Use(strings), Ty::TemplateStrings, Repr::F64, elem, er);
            packed.push(self.materialise(srv, st, sr));
        }
        for (i, e) in t.quasi.expressions.iter().enumerate() {
            let slot = i + 1;
            if slot < fixed {
                let want = f.params[slot].clone();
                let (rv, et, er) = self.expr_as(e, &want, Repr::F64)?;
                args.push(self.materialise(rv, et, er));
            } else if let Some(elem) = &rest_elem {
                let er = self.elem_r(elem);
                let (rv, et, r) = self.elem_as(e, elem, er)?;
                packed.push(self.materialise(rv, et, r));
            } else {
                let (rv, et, er) = self.expr(e)?;
                let _ = self.materialise(rv, et, er);
            }
        }
        if let Some(elem) = rest_elem {
            let elem_repr = self.elem_r(&elem);
            let arr_ty = Ty::Array(Arc::new(elem.clone()));
            let rest_op = self.into_temp(
                RValue::Array { elem, elem_repr, items: packed, on_stack: false },
                arr_ty.clone(),
                Repr::F64,
            );
            let last_ty = f.params.last().cloned().unwrap_or_else(|| arr_ty.clone());
            let (rrv, rt, rr) =
                self.convert(RValue::Use(rest_op), arr_ty, Repr::F64, &last_ty, Repr::F64);
            args.push(self.materialise(rrv, rt, rr));
        }
        self.pad_closure_args(&mut args, &f.params);
        let count = Operand::Const(Const::Int((1 + t.quasi.expressions.len()) as i64));
        if let Some(this) = &f.this_param {
            let undef = if **this == Ty::Any {
                let (rv, _, _) = self.convert(
                    RValue::Use(Operand::Const(Const::Undef)),
                    Ty::Undef,
                    Repr::F64,
                    this,
                    Repr::F64,
                );
                self.materialise(rv, (**this).clone(), Repr::F64)
            } else {
                Operand::Const(Const::Undef)
            };
            args.insert(0, undef);
            if let Some((obj, ot)) = recv_pair {
                self.with_receiver(&mut args, &f, obj, &ot);
            }
        }
        let rv = self.closure_call_n(Callee::Closure(held), args, count, f.ret.clone(), Repr::F64);
        let node = t.node_id();
        let ty = self.node_ty(node);
        let repr = self.node_repr(node);
        if dynamic {
            return Ok(self.convert(rv, Ty::Any, Repr::F64, &ty, repr));
        }
        let (rv, ret_ty, ret_repr) = self.narrowed_node(node, rv, f.ret.clone(), Repr::F64)?;
        Ok(self.convert(rv, ret_ty, ret_repr, &ty, repr))
    }

    /// Pack closure arguments through the same value/count path as named
    /// calls, then provide every slot required by the closure ABI.
    pub(in crate::build) fn closure_args(
        &mut self,
        c: &'a CallExpression<'a>,
        f: &crate::ty::FnTy,
    ) -> R<(Vec<Operand>, Operand)> {
        let reprs = vec![Repr::F64; f.params.len()];
        let packed = self.lower_arguments(&c.arguments, c.span, &f.params, &reprs, f.rest)?;
        let mut args = packed.values;
        self.pad_closure_args(&mut args, &f.params);
        // An entry taking a receiver takes it first. A call that has none,
        // through a local or a value, hands over `undefined`, which is what
        // JavaScript gives a method called off its object; a call through
        // a member replaces it with the object.
        if let Some(this) = &f.this_param {
            let undef = if **this == Ty::Any {
                let (rv, _, _) = self.convert(RValue::Use(Operand::Const(Const::Undef)), Ty::Undef, Repr::F64, this, Repr::F64);
                self.materialise(rv, (**this).clone(), Repr::F64)
            } else {
                Operand::Const(Const::Undef)
            };
            args.insert(0, undef);
        }
        Ok((args, packed.count))
    }

    /// The receiver a method entry is called with, in the slot
    /// `closure_args` reserved for it, converted to the type the entry
    /// declared it as.
    pub(in crate::build) fn with_receiver(
        &mut self,
        args: &mut [Operand],
        f: &crate::ty::FnTy,
        recv: Operand,
        recv_ty: &Ty,
    ) {
        let Some(this) = &f.this_param else {
            return;
        };
        // A receiver held as a tagged cell (`any`, `unknown`, or a union) is
        // the object put in that cell: handed over raw, a pointer with no tag
        // reads back as tag zero, which is `null`. For `this: unknown`, a
        // receiver that is not boxable (a plain non-described layout on an
        // object-literal method) still uses the raw-receiver convention
        // (`this.raw`), where the body reads it via its layout header.
        if matches!(this.inner(), Ty::Any | Ty::Unknown | Ty::Sum(_))
            && !matches!(recv_ty.inner(), Ty::Sum(_) if recv_ty == &**this)
        {
            if self.a.tagged_member_of(&Ty::Unknown, recv_ty.inner()).is_some()
                || matches!(
                    recv_ty.inner(),
                    Ty::Unknown | Ty::Any | Ty::Iface(_) | Ty::Sum(_) | Ty::Null | Ty::Undef
                )
                || self.a.described.contains(recv_ty.inner())
            {
                let (rv, _, _) = self.convert(RValue::Use(recv), recv_ty.clone(), Repr::F64, this, Repr::F64);
                args[0] = self.materialise(rv, (**this).clone(), Repr::F64);
            } else if *this.inner() == Ty::Unknown && !f.any {
                args[0] = recv;
            } else {
                args[0] = Operand::Const(Const::Undef);
            }
            return;
        }
        // The object as it is: the body reads it through its own view by
        // the layout number in its header, whichever layout that is.
        args[0] = recv;
    }

    pub(in crate::build) fn pad_argument_slots(&mut self, args: &mut Vec<Operand>, params: &[Ty], reprs: &[Repr]) {
        for (index, ty) in params.iter().enumerate().skip(args.len()) {
            args.push(zero_of(ty, reprs.get(index).copied().unwrap_or(Repr::F64)));
        }
    }

    pub(in crate::build) fn pad_closure_args(&mut self, args: &mut Vec<Operand>, params: &[Ty]) {
        self.pad_argument_slots(args, params, &[]);
    }

    /// A call to a top-level function: arguments coerced to the
    /// representation it was compiled with, and the count appended when it has
    /// defaults for the callee to fill in.
    fn call_free(
        &mut self,
        sig: &FnSig,
        c: &'a CallExpression<'a>,
        ty: Ty,
        repr: Repr,
    ) -> R<(RValue, Ty, Repr)> {
        if let Some(nsig) = self.a.native_fns.get(&sig.ll_name).cloned() {
            return self.call_native(&nsig, sig, c, ty, repr);
        }
        let args = self.args_for(c, sig)?;
        let ret = sig.call_result();
        let actual_repr = if sig.is_async || sig.is_generator { Repr::F64 } else { sig.ret_repr };
        let rv = self.user_call(sig.ll_name.clone(), args, ret.clone(), actual_repr);
        let (rv, got, got_repr) = self.narrowed_call(c, rv, ret, actual_repr)?;
        Ok(self.convert(rv, got, got_repr, &ty, repr))
    }

    fn call_factory_site(
        &mut self,
        site: &crate::infer::FactorySite,
        c: &'a CallExpression<'a>,
        ty: Ty,
        repr: Repr,
    ) -> R<(RValue, Ty, Repr)> {
        self.build_factory_site_bodies(site)?;
        let cls_ty = Ty::Class(site.class.clone());
        let sig = FnSig {
            function_kind: crate::ty::FunctionKind::NonConstructor,
            reads_arguments: false,
            arguments_length_only: false,
            min_args: site.min_args,
            rest: site.rest,
            is_async: false,
            is_generator: false,
            yields: Ty::Void,
            sent: Ty::Unknown,
            ll_name: format!("@{}", site.wrapper_fn),
            params: site.params.clone(),
            ret: cls_ty.clone(),
            param_repr: vec![Repr::F64; site.params.len()],
            ret_repr: Repr::F64,
            receiver: None,
            properties: None,
            predicate: None,
        };
        let args = self.args_for(c, &sig)?;
        let rv = self.user_call(sig.ll_name, args, cls_ty.clone(), Repr::F64);
        if self.a.narrow_call.contains_key(&(self.scope, c.node_id())) {
            let (rv, got, got_repr) = self.convert(rv, cls_ty, Repr::F64, &site.ret_ty, Repr::F64);
            let (rv, got, got_repr) = self.narrowed_call(c, rv, got, got_repr)?;
            return Ok(self.convert(rv, got, got_repr, &ty, repr));
        }
        let direct_ok = ty.inner() == &cls_ty
            || ty.inner() == site.ret_ty.inner()
            || matches!(ty.inner(), Ty::Any | Ty::Unknown)
            || matches!(
                ty.inner(),
                Ty::Iface(s) if self.a.view_classes.read().unwrap().contains(&(site.class.clone(), *s))
            );
        if direct_ok {
            Ok(self.convert(rv, cls_ty, Repr::F64, &ty, repr))
        } else {
            let (rv, got, got_repr) = self.convert(rv, cls_ty, Repr::F64, &site.ret_ty, Repr::F64);
            Ok(self.convert(rv, got, got_repr, &ty, repr))
        }
    }

    fn call_native(
        &mut self,
        nsig: &Arc<crate::ty::NativeSig>,
        sig: &FnSig,
        c: &'a CallExpression<'a>,
        ty: Ty,
        repr: Repr,
    ) -> R<(RValue, Ty, Repr)> {
        if let Some(reason) = &nsig.refused {
            return err(self.file, c.span, reason.clone());
        }
        let args = self.args_for(c, sig)?;
        let ret = nsig.ret.ts();
        let actual_repr = nsig.ret.repr();
        let rv = if nsig.unwinds() {
            self.call_with(Callee::Native(Arc::clone(nsig)), args, ret.clone(), actual_repr)
        } else {
            RValue::Call { func: Callee::Native(Arc::clone(nsig)), args }
        };
        let (rv, got, got_repr) = self.narrowed_call(c, rv, ret, actual_repr)?;
        Ok(self.convert(rv, got, got_repr, &ty, repr))
    }

    /// A call to a static method, which is a free function taking the class
    /// ahead of its arguments where its body reads `this`.
    pub(in crate::build) fn call_static(
        &mut self,
        sig: &FnSig,
        this: Option<Operand>,
        c: &'a CallExpression<'a>,
        ty: Ty,
        repr: Repr,
    ) -> R<(RValue, Ty, Repr)> {
        let Some(this) = this else { return self.call_free(sig, c, ty, repr) };
        let mut args = vec![this];
        args.extend(self.args_for(c, sig)?);
        let ret = sig.call_result();
        let actual_repr = if sig.is_async || sig.is_generator { Repr::F64 } else { sig.ret_repr };
        let rv = self.user_call(sig.ll_name.clone(), args, ret.clone(), actual_repr);
        let (rv, got, got_repr) = self.narrowed_call(c, rv, ret, actual_repr)?;
        Ok(self.convert(rv, got, got_repr, &ty, repr))
    }

    /// A named function used as a value. A closure's ABI takes an environment
    /// pointer and passes every number as a double, which a function with
    /// integer parameters does not, so it is reached through a thunk rather
    /// than directly.
    /// `c.m.bind(c)`, as a closure over the receiver.
    ///
    /// `c.m.call(recv, ...)` and `c.m.apply(recv, [...])`, lowered as the
    /// method call they are. Neither makes a value: `c.m` alone is the method
    /// with no receiver, and these put one back before calling, so what comes
    /// out is `recv.m(...)` written another way.
    fn call_or_apply_method(
        &mut self,
        c: &'a CallExpression<'a>,
        ty: &Ty,
        repr: Repr,
    ) -> R<Option<(RValue, Ty, Repr)>> {
        let Expression::StaticMemberExpression(outer) = &c.callee else { return Ok(None) };
        let how = outer.property.name.as_str();
        if how != "call" && how != "apply" {
            return Ok(None);
        }
        let Expression::StaticMemberExpression(inner) = &outer.object else { return Ok(None) };
        let Ty::Class(cls) = self.node_ty(inner.object.node_id()).inner().clone() else {
            return Ok(None);
        };
        let name = inner.property.name.as_str().to_string();
        let Some(sig) = self.a.classes.get(&cls).and_then(|ci| ci.methods.get(&name)).cloned()
        else {
            return Ok(None);
        };
        let Some(first) = c.arguments.first().and_then(|a| a.as_expression()) else {
            return Ok(None);
        };
        if !crate::infer::same_receiver(&inner.object, first) {
            return Ok(None);
        }
        let (rrv, rty, rr) = self.expr(first)?;
        let recv = self.materialise(rrv, rty, rr);
        let packed = if how == "call" {
            self.lower_arguments(&c.arguments[1..], c.span, &sig.params, &sig.param_repr, sig.rest)?
        } else {
            let Some(list) = c.arguments.get(1).and_then(|a| a.as_expression()) else { return Ok(None) };
            let (rv, ty, repr) = self.expr(list)?;
            let tuple = self.materialise(rv, ty.clone(), repr);
            let Ty::Tuple(items) = ty.inner() else { return Ok(None) };
            let mut pack = ArgumentPack::new(&sig.params, &sig.param_repr, sig.rest);
            pack.spread_tuple(self, tuple, items, c.span)?;
            pack.finish(self, c.span)?
        };
        let values = self.named_arguments(packed, &sig);
        let mut args = vec![recv.clone()];
        args.extend(values);
        let member = VSlot::Method(name);
        let func = match self.virtual_slot(&cls, &member) {
            Some(slot) => Callee::Virtual { recv, class: cls.clone(), slot },
            None => Callee::Static(
                self.exact_impl(&cls, &member).unwrap_or_else(|| sig.ll_name.clone()),
            ),
        };
        let rv = self.call_with(func, args, ty.clone(), repr);
        Ok(Some((rv, ty.clone(), repr)))
    }

    /// `raw[key]()` with the key one of several names: the receiver and the
    /// key evaluated once, the key compared against each name, and the call
    /// that name makes, read into the union the call answers.
    fn keyed_method_switch(
        &mut self,
        c: &'a CallExpression<'a>,
        m: &'a ComputedMemberExpression<'a>,
        results: Vec<crate::infer::KeyedCall>,
        ty: Ty,
        repr: Repr,
    ) -> R<(RValue, Ty, Repr)> {
        let (rv, rt, rr) = self.expr(&m.object)?;
        let recv = self.materialise(rv, rt.clone(), rr);
        let (kv, kt, kr) = self.expr(&m.expression)?;
        let key = self.materialise(kv, kt, kr);
        let output = self.temp(ty.clone(), repr);
        let join = self.fresh();
        for (name, member, result) in results {
            let literal = self.intern(&name);
            let test = self.rt_call("ts_str_eq", vec![key.clone(), Operand::Const(Const::Str(literal))], Ty::Bool, Repr::Int);
            let cond = self.into_temp(test, Ty::Bool, Repr::Int);
            let (found, next) = (self.fresh(), self.fresh());
            self.terminate(Term::If { cond, then: found, else_: next });
            self.start(found);
            let arm_ty = if self.prefer_unknown_step(&rt, &member, &ty) {
                ty.clone()
            } else {
                result
            };
            let (rv, got, r) = self.method_on((recv.clone(), rt.clone(), rr), &member, c, arm_ty, Repr::F64, m.span)?;
            let (rv, _, _) = self.convert(rv, got, r, &ty, repr);
            self.emit(StmtKind::Assign(Place::Local(output), rv));
            self.terminate(Term::Goto(join));
            self.start(next);
        }
        let invalid = self.rt_call("ts_unknown_cast", vec![], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(invalid));
        self.terminate(Term::Unreachable);
        self.start(join);
        Ok((RValue::Use(Operand::Copy(Place::Local(output))), ty, repr))
    }

    /// `o[k](...)` where the checker settled the name `k` spells, as a
    /// well-known symbol or a key it could read: the method under that name.
    fn keyed_call(
        &mut self,
        c: &'a CallExpression<'a>,
        m: &'a ComputedMemberExpression<'a>,
        ty: &Ty,
        repr: Repr,
    ) -> R<Option<(RValue, Ty, Repr)>> {
        let ty = ty.clone();
        if matches!(self.node_ty(m.object.node_id()).inner(), Ty::Array(_) | Ty::Tuple(_) | Ty::Arguments)
            && self.node_ty(m.expression.node_id()).is_num()
        {
            return Ok(None);
        }
        let Some(name) = crate::infer::well_known_symbol_of(&m.expression)
            .map(str::to_string)
            .or_else(|| self.a.key_name(self.scope, m.expression.node_id()).map(str::to_string))
        else {
            return Ok(None);
        };
        let name = name.as_str();
        // A static under the same spelling, which is a free function under
        // a key only the class can reach and takes no receiver.
        if let Some(cls) = self.class_value(&m.object)
            && self.a.static_method(&cls, name).is_some()
        {
            let named = super::statics::Statics::Named(cls);
            return self.static_call(&named, name, c, ty, repr);
        }
        let (rv, rt, rr) = self.expr(crate::infer::iteration_receiver(&m.object))?;
        if matches!(rt.inner(), Ty::Never) {
            return Ok(Some((RValue::Use(zero_of(&ty, repr)), ty, repr)));
        }
        if crate::infer::Infer::iterates_itself(&rt, name) {
            return Ok(Some(self.convert(rv, rt, rr, &ty, repr)));
        }
        let recv = self.materialise(rv, rt.clone(), rr);
        // A string's iterator walks its code points, which are fixed once it
        // exists, so the cursor is over the array a spread of it makes.
        if rt.inner() == &Ty::Str && crate::infer::Infer::builtin_iteration_member(&rt, name).is_some() {
            let points = self.rt_call("ts_str_chars", vec![recv], Ty::Array(Arc::new(Ty::Str)), Repr::F64);
            let points = self.materialise(points, Ty::Array(Arc::new(Ty::Str)), Repr::F64);
            let rv = self.rt_call("ts_iter_new", vec![points], ty.clone(), repr);
            return Ok(Some((rv, ty, repr)));
        }
        if let Some(member) = crate::infer::Infer::builtin_iteration_member(&rt, name) {
            return self.method_on((recv, rt, rr), member, c, ty, repr, m.span).map(Some);
        }
        // A receiver that is not a class holds the member in a slot the
        // way it holds `o.m`, so `o[k](...)` is `o.m(...)` under the
        // name the key spells.
        let method = match rt.inner() {
            Ty::Class(cls) => self.a.classes.get(cls).and_then(|ci| ci.methods.get(name)).cloned(),
            _ => None,
        };
        let (Ty::Class(cls), Some(sig)) = (rt.inner().clone(), method) else {
            return self.method_on((recv, rt, rr), name, c, ty, repr, m.span).map(Some);
        };
        let member = crate::infer::VSlot::Method(name.to_string());
        let mut args = vec![recv.clone()];
        args.extend(self.args_for(c, &sig)?);
        let func = match self.virtual_slot(&cls, &member) {
            Some(slot) => Callee::Virtual { recv, class: cls.clone(), slot },
            None => Callee::Static(
                self.exact_impl(&cls, &member).unwrap_or_else(|| sig.ll_name.clone()),
            ),
        };
        let rv = self.call_with(func, args, ty.clone(), repr);
        Ok(Some((rv, ty, repr)))
    }

    /// A call to a generic method that classes under the receiver's declare
    /// again: the receiver is tested against each, deepest first, and the
    /// first it is an instance of answers through its own member, which is
    /// what a vtable would have picked had there been a slot for it.
    fn generic_dispatch(
        &mut self,
        (name, recv): (&str, Operand),
        c: &'a CallExpression<'a>,
        targets: Vec<(String, String)>,
        (ty, repr): (Ty, Repr),
        span: Span,
    ) -> R<(RValue, Ty, Repr)> {
        let Some(base_member) = self.a.call_target.get(&(self.scope, c.node_id())).cloned() else {
            return err(self.file, span, format!("no instance of `{name}`'s method was chosen for this call"));
        };
        let class = Ty::Class(name.to_string());
        let Some(base) = recv.local().or_else(|| self.into_temp(RValue::Use(recv.clone()), class, Repr::F64).local()) else {
            return err(self.file, span, "a dispatched call needs its receiver in a local");
        };
        let out = self.temp(ty.clone(), repr);
        let done = self.fresh();
        let mut arms: Vec<(Option<String>, String)> = targets.into_iter().map(|(d, m)| (Some(d), m)).collect();
        let mut owner = Some(name.to_string());
        let fallback = loop {
            let Some(o) = owner else {
                return err(self.file, span, format!("`{name}` has no instance `{base_member}`"));
            };
            if self.a.classes.get(&o).is_some_and(|ci| ci.methods.contains_key(&base_member)) {
                break o;
            }
            owner = self.a.classes.get(&o).and_then(|ci| ci.base.clone());
        };
        arms.push((None, base_member));
        for (class, member) in arms {
            let owner = class.clone().unwrap_or_else(|| fallback.clone());
            let Some(sig) = self.a.classes.get(&owner).and_then(|ci| ci.methods.get(&member)).cloned() else {
                return err(self.file, span, format!("`{owner}` has no method `{member}`"));
            };
            let next = match class {
                Some(class) => {
                    let is = self.into_temp(
                        RValue::IsInstance { value: Operand::Copy(Place::Local(base)), base: name.to_string(), class },
                        Ty::Bool, Repr::Int,
                    );
                    let (yes, no) = (self.fresh(), self.fresh());
                    self.terminate(Term::If { cond: is, then: yes, else_: no });
                    self.start(yes);
                    Some(no)
                }
                None => None,
            };
            let mut args = vec![Operand::Copy(Place::Local(base))];
            args.extend(self.args_for(c, &sig)?);
            let answer = sig.call_result();
            let answer_repr = if sig.is_async || sig.is_generator { Repr::F64 } else { sig.ret_repr };
            let rv = self.user_call(sig.ll_name.clone(), args, answer.clone(), answer_repr);
            let (rv, _, _) = self.convert(rv, answer, answer_repr, &ty, repr);
            self.emit(StmtKind::Assign(Place::Local(out), rv));
            self.terminate(Term::Goto(done));
            if let Some(no) = next {
                self.start(no);
            }
        }
        self.start(done);
        Ok((RValue::Use(Operand::Copy(Place::Local(out))), ty, repr))
    }

    /// `Array.from(source, map)`, answering `ty`: an array-like length, a
    /// string, a table, a typed array, a generator or an iterator, each read
    /// as `[...source]` reads it, with the map applied per element where one
    /// is written. A typed array's own `from` is this into a `number[]`.
    pub(in crate::build) fn array_from(
        &mut self,
        c: &'a CallExpression<'a>,
        ty: Ty,
        repr: Repr,
        span: Span,
    ) -> R<(RValue, Ty, Repr)> {
        let answer = ty.clone();
        let Some(e) = c.arguments.first().and_then(|a| a.as_expression())
        else {
            return err(self.file, span, "`Array.from` takes one argument");
        };
        // The map, which node applies per element with the
        // index beside it. Read by neither half of this
        // compiler before, so it was silently dropped.
        let mapper = c.arguments.get(1).and_then(|a| a.as_expression());
        // `Array.from({ length: n })`, whose argument is a
        // length rather than something to read values out
        // of. The object never exists at run time: only
        // the field is read, so what is emitted is the
        // same allocation `new Array<T>(n)` is, and the
        // payload arrives zeroed. `tests/divergent/
        // array_holes.ts` records what that means for a
        // slot nothing wrote.
        if let Some(Ty::Shape(i)) = self.node_ty_opt(e.node_id()).as_ref().map(Ty::inner) {
            let shape = self.a.shapes[*i as usize].clone();
            if shape.fields.len() == 1 && shape.fields[0].name == "length" {
                let Ty::Array(elem) = ty.inner().clone() else {
                    return err(
                        self.file,
                        span,
                        "`Array.from` over a length answers an array",
                    );
                };
                let len = match e {
                    Expression::ObjectExpression(o) => {
                        let mut found = None;
                        for p in &o.properties {
                            let ObjectPropertyKind::ObjectProperty(p) = p
                            else {
                                continue;
                            };
                            if p.key.static_name().as_deref() != Some("length")
                            {
                                continue;
                            }
                            let (rv, t, r) =
                                self.expr_as(&p.value, &Ty::Num, Repr::Int)?;
                            found = Some(self.materialise(rv, t, r));
                        }
                        found
                    }
                    _ => None,
                };
                let Some(len) = len else {
                    return err(
                        self.file,
                        span,
                        "`Array.from` needs its length written out at the call",
                    );
                };
                let len = self.to_int(len);
                if let Some(cb) = mapper {
                    // Nothing to read the values out of,
                    // so the callback is handed the
                    // `undefined` node hands it and the
                    // index, which is what makes this
                    // idiom a range.
                    return self.array_from_map(
                        None, len, cb, &ty, span,
                    );
                }
                let rv = self.rt_call(
                    "ts_array_new",
                    vec![
                        Operand::Const(Const::Int(elem.layout(Repr::F64, self.a.target).0 as i64)),
                        len,
                        Operand::Const(Const::AnyOps((*elem).clone())),
                    ],
                    ty.clone(),
                    repr,
                );
                return Ok((rv, ty, repr));
            }
        }
        let (rv, at, ar) = self.expr(e)?;
        // Every other iterable is the array `[...e]` builds.
        let (rv, at, ar) = match at.inner() {
            Ty::Map(..) | Ty::Class(_) | Ty::Shape(_) | Ty::Iface(_) | Ty::FormData(_) | Ty::Headers | Ty::SearchParams => {
                self.value_as_array(rv, at, ar, span)?
            }
            _ => (rv, at, ar),
        };
        let o = self.materialise(rv, at.clone(), ar);
        // The source array the map reads, which for a
        // mapped call is the *source's* element type and
        // not the answer's.
        let src_ty = match at.inner() {
            Ty::Array(x) | Ty::Iter(x) | Ty::Set(x) | Ty::Gen(x, ..) => {
                Ty::Array(Arc::new((**x).clone()))
            }
            Ty::Str => Ty::Array(Arc::new(Ty::Str)),
            Ty::TypedArray(p) => Ty::Array(Arc::new(p.elem_ty())),
            Ty::Unknown | Ty::Sum(_) => Ty::Array(Arc::new(Ty::Unknown)),
            Ty::Tuple(_) if mapper.is_some() => {
                let param = mapper
                    .and_then(|cb| self.node_ty_opt(cb.node_id()))
                    .and_then(|t| match t.inner() {
                        Ty::Fn(f) => f.params.first().cloned(),
                        _ => None,
                    })
                    .unwrap_or(Ty::Unknown);
                Ty::Array(Arc::new(param))
            }
            _ => ty.clone(),
        };
        let built = if mapper.is_some() { &src_ty } else { &ty };
        let ty = built.clone();
        let rv = match at.inner() {
            Ty::Str => self.rt_call("ts_str_chars", vec![o], ty.clone(), repr),
            Ty::Array(_) => RValue::Use(o),
            Ty::Never => {
                let elem = match ty.inner() {
                    Ty::Array(e) => (**e).clone(),
                    _ => Ty::Unknown,
                };
                RValue::Array { elem, elem_repr: Repr::F64, items: vec![], on_stack: false }
            }
            Ty::Null | Ty::Undef | Ty::Void => {
                let throws = self.rt_call("ts_keys_of_nothing", vec![], Ty::Array(Arc::new(Ty::Str)), Repr::F64);
                self.emit(StmtKind::Eval(throws));
                let elem = match ty.inner() {
                    Ty::Array(e) => (**e).clone(),
                    _ => Ty::Unknown,
                };
                RValue::Array { elem, elem_repr: Repr::F64, items: vec![], on_stack: false }
            }
            Ty::Unknown => self.array_from_unknown(o, ty.clone(), span)?,
            Ty::Sum(_) => {
                let (urv, ut, ur) = self.convert(RValue::Use(o), at.clone(), ar, &Ty::Unknown, Repr::F64);
                let u = self.materialise(urv, ut, ur);
                self.array_from_unknown(u, ty.clone(), span)?
            }
            Ty::Tuple(parts) => {
                let parts = parts.clone();
                let Some(&tshape) = self.a.tuple_shape.get(parts.as_slice()) else {
                    return err(self.file, span, "unknown tuple layout");
                };
                let Ty::Array(elem) = ty.inner().clone() else {
                    return err(self.file, span, "`Array.from` should answer an array");
                };
                let elem = (*elem).clone();
                let er = self.elem_r(&elem);
                let arr = self.into_temp(
                    RValue::Array { elem: elem.clone(), elem_repr: er, items: vec![], on_stack: false },
                    ty.clone(),
                    Repr::F64,
                );
                let Some(base) = o.local() else {
                    return err(self.file, span, "`Array.from` needs its tuple in a local");
                };
                for (index, part) in parts.iter().enumerate() {
                    let load = RValue::Load(Place::Field {
                        base,
                        index: index as u32,
                        owner: FieldOwner::Tuple(tshape),
                    });
                    let (rv, t, r) = self.convert(load, part.clone(), Repr::F64, &elem, er);
                    let item = self.materialise(rv, t, r);
                    self.push_array(&arr, item, &elem, er);
                }
                RValue::Use(arr)
            }
            Ty::Iter(el) => {
                self.runtime_array(el, "Array.from", span)?;
                self.rt_call("ts_iter_rest", vec![o], ty.clone(), repr)
            }
            // The same dense snapshot `for...of` over a
            // set walks and `values()` builds, which is
            // the whole of what a set has to hand over.
            Ty::Set(el) => {
                self.runtime_array(el, "Array.from", span)?;
                self.rt_call(crate::build::lower::collection::set_snapshot(el), vec![o], ty.clone(), repr)
            }
            // A typed array's payload is its width and an
            // ordinary array's is a `number`, so this is a
            // copy element by element rather than a
            // snapshot: the load widens where the store
            // does not.
            // An integer width copies exactly into either
            // payload; a float one needs the payload of doubles
            // the representation pass asked for.
            Ty::TypedArray(p) => {
                let elem = p.elem_ty();
                if p.is_float() {
                    self.runtime_array(&elem, "Array.from", span)?;
                }
                let er = self.elem_r(&elem);
                let (size, _) = elem.layout(er, self.a.target);
                let seed = self.rt_call(
                    "ts_array_new",
                    vec![
                        Operand::Const(Const::Int(size as i64)),
                        Operand::Const(Const::Int(0)),
                        elem_ops_operand(&elem),
                    ],
                    ty.clone(),
                    Repr::F64,
                );
                let out = self.into_temp(seed, ty.clone(), Repr::F64);
                let Some(dst) = out.local() else {
                    return err(
                        self.file,
                        span,
                        "`Array.from` needs its answer in a local",
                    );
                };
                self.append_all(dst, o, &elem, er, span)?;
                RValue::Use(out)
            }
            // Drained a step at a time, as `[...g]` drains one.
            Ty::Gen(el, ..) => {
                let el = (**el).clone();
                let er = self.elem_r(&el);
                let (size, _) = el.layout(er, self.a.target);
                let seed = self.rt_call(
                    "ts_array_new",
                    vec![
                        Operand::Const(Const::Int(size as i64)),
                        Operand::Const(Const::Int(0)),
                        elem_ops_operand(&el),
                    ],
                    ty.clone(),
                    Repr::F64,
                );
                let out = self.into_temp(seed, ty.clone(), Repr::F64);
                let Some(dst) = out.local() else {
                    return err(self.file, span, "`Array.from` needs its answer in a local");
                };
                self.drain_iterator(dst, (o, el.clone(), crate::build::stmt::SyncIterator::Generator), &el, er)?;
                RValue::Use(out)
            }
            other => {
                return err(self.file,
                    span,
                    format!("`Array.from` over {other} is not supported yet in the MIR builder"),
                )
            }
        };
        if let Some(cb) = mapper {
            let src = self.into_temp(rv, ty.clone(), repr);
            let len = self.into_temp(
                RValue::Len(src.clone()),
                Ty::Num,
                Repr::Int,
            );
            return self.array_from_map(Some((src, ty)), len, cb, &answer, span);
        }
        Ok((rv, ty, repr))
    }

    /// `Array.prototype.slice.call(receiver, start?, end?)` (and `[].slice.call`).
    ///
    /// Evaluates the arguments left-to-right, converts non-array receivers into
    /// an array payload where needed, and delegates clamping and copying to
    /// `ts_array_slice`.
    fn array_prototype_slice_call(
        &mut self,
        c: &'a CallExpression<'a>,
        ty: Ty,
        repr: Repr,
        span: Span,
    ) -> R<(RValue, Ty, Repr)> {
        let Some(recv_expr) = c.arguments.first().and_then(|a| a.as_expression()) else {
            return err(self.file, span, "`Array.prototype.slice.call` needs a receiver argument");
        };
        let (rv, rt, rr) = self.expr(recv_expr)?;
        if matches!(rt.inner(), Ty::Never) {
            return Ok((RValue::Use(zero_of(&ty, repr)), ty, repr));
        }
        let recv = self.materialise(rv, rt.clone(), rr);
        let later_after_recv = self.rest_impure(c.arguments[1..].iter().map(|a| a.as_expression()));
        let recv = self.snapshot(recv, &rt, rr, later_after_recv);

        let zero = Operand::Const(Const::F64(0f64.to_bits()));
        let opt_num = Ty::Num.opt();
        let from = match c.arguments.get(1) {
            Some(arg) => {
                let Some(e) = arg.as_expression() else {
                    return err(self.file, span, "spread arguments are not supported yet in the MIR builder");
                };
                let (rv, t, r) = self.expr_as(e, &opt_num, Repr::F64)?;
                let o = self.materialise(rv, t.clone(), r);
                let later = self.rest_impure(c.arguments[2..].iter().map(|a| a.as_expression()));
                self.snapshot(o, &t, r, later)
            }
            None => zero.clone(),
        };
        let to = match c.arguments.get(2) {
            Some(arg) => {
                let Some(e) = arg.as_expression() else {
                    return err(self.file, span, "spread arguments are not supported yet in the MIR builder");
                };
                let (rv, t, r) = self.expr_as(e, &opt_num, Repr::F64)?;
                self.materialise(rv, t, r)
            }
            None => zero,
        };
        let has_to = Operand::Const(Const::Bool(c.arguments.len() > 2));

        let arr = match rt.inner().widen_lits() {
            Ty::Array(_) | Ty::Arguments | Ty::TemplateStrings => recv,
            Ty::Str => {
                let empty_str = Operand::Const(Const::Str(self.intern("")));
                let no_limit = Operand::Const(Const::F64((-1.0f64).to_bits()));
                let units_ty = Ty::Array(Arc::new(Ty::Str));
                let units = self.rt_call(
                    "ts_str_split",
                    vec![recv, empty_str, no_limit],
                    units_ty.clone(),
                    Repr::F64,
                );
                self.into_temp(units, units_ty, Repr::F64)
            }
            Ty::Tuple(parts) => {
                let Some(&tshape) = self.a.tuple_shape.get(parts.as_slice()) else {
                    return err(self.file, span, "unknown tuple layout");
                };
                let Ty::Array(elem) = ty.inner().clone() else {
                    return err(self.file, span, "`Array.prototype.slice.call` should answer an array");
                };
                let elem = (*elem).clone();
                let er = self.elem_r(&elem);
                let arr = self.into_temp(
                    RValue::Array { elem: elem.clone(), elem_repr: er, items: vec![], on_stack: false },
                    ty.clone(),
                    Repr::F64,
                );
                let Some(base) = recv.local() else {
                    return err(self.file, span, "`Array.prototype.slice.call` needs its tuple in a local");
                };
                for (index, part) in parts.iter().enumerate() {
                    let load = RValue::Load(Place::Field {
                        base,
                        index: index as u32,
                        owner: FieldOwner::Tuple(tshape),
                    });
                    let (rv, t, r) = self.convert(load, part.clone(), Repr::F64, &elem, er);
                    let item = self.materialise(rv, t, r);
                    self.push_array(&arr, item, &elem, er);
                }
                arr
            }
            Ty::TypedArray(p) => {
                let elem = p.elem_ty();
                if p.is_float() {
                    self.runtime_array(&elem, "Array.prototype.slice.call", span)?;
                }
                let er = self.elem_r(&elem);
                let (size, _) = elem.layout(er, self.a.target);
                let seed = self.rt_call(
                    "ts_array_new",
                    vec![
                        Operand::Const(Const::Int(size as i64)),
                        Operand::Const(Const::Int(0)),
                        elem_ops_operand(&elem),
                    ],
                    ty.clone(),
                    Repr::F64,
                );
                let arr = self.into_temp(seed, ty.clone(), Repr::F64);
                let Some(dst) = arr.local() else {
                    return err(self.file, span, "`Array.prototype.slice.call` needs its answer in a local");
                };
                self.append_all(dst, recv, &elem, er, span)?;
                arr
            }
            Ty::Unknown => {
                let from_unk = self.array_from_unknown(recv, ty.clone(), span)?;
                self.into_temp(from_unk, ty.clone(), Repr::F64)
            }
            other => {
                return err(
                    self.file,
                    span,
                    format!("`Array.prototype.slice.call` over {other} is not supported yet in the MIR builder"),
                );
            }
        };
        let rv = self.rt_call("ts_array_slice", vec![arr, from, to, has_to], ty.clone(), repr);
        Ok((rv, ty, repr))
    }

    /// A call through a member, `o.m(...)`: `m` is the member, which is the
    /// callee as written or the one under a `!` or an `as` around it.
    fn member_call(
        &mut self,
        c: &'a CallExpression<'a>,
        m: &'a StaticMemberExpression<'a>,
        ty: Ty,
        repr: Repr,
    ) -> R<(RValue, Ty, Repr)> {
        let prop = m.property.name.as_str().to_string();
        if matches!(&m.object, Expression::Super(_)) {
            // Calling through `super` names the implementation directly, so
            // it never goes through the vtable.
            let Some(cls) = self.body.self_class.clone() else {
                return err(self.file, m.span, "`super` outside a class");
            };
            let Some(base) = self.a.classes.get(&cls).and_then(|i| i.base.clone()) else {
                // Above a class over a runtime value is the value, and its
                // member is the runtime's, called on this same pointer.
                if let Some(native) = self.a.classes.get(&cls).and_then(|i| i.native.clone())
                    && let Some(this) = self.this_local
                {
                    if self.detached {
                        return Err(Self::detached_refusal(self.file, m.span, "`super` over a runtime value"));
                    }
                    let recv = (Operand::Copy(Place::Local(this)), native, Repr::F64);
                    return self.method_on(recv, &prop, c, ty, repr, m.span);
                }
                return err(self.file, m.span, format!("`{cls}` has no base class"));
            };
            // A generic method's instance is filed on the class declaring it,
            // which may be above the base.
            let instance = self.a.call_target.get(&(self.scope, c.node_id())).cloned();
            let mut owner = Some(base.clone());
            let found = loop {
                let Some(o) = owner else { break None };
                let member = instance.as_deref().unwrap_or(&prop);
                if let Some(sig) = self.a.classes.get(&o).and_then(|ci| ci.methods.get(member)) {
                    break Some(sig.clone());
                }
                if instance.is_none() {
                    break None;
                }
                owner = self.a.classes.get(&o).and_then(|ci| ci.base.clone());
            };
            let Some(sig) = found else {
                return err(self.file, m.span, format!("`{base}` has no method `{prop}`"));
            };
            let Some(this) = self.this_local else {
                return err(self.file, m.span, "`super` outside a method");
            };
            let mut args = vec![Operand::Copy(Place::Local(this))];
            args.extend(self.args_for(c, &sig)?);
            // With no receiver the base's body runs with none either, so its
            // own `.detached` variant is the one called.
            let callee = if self.detached {
                self.want_detached(&sig.ll_name);
                format!("{}.detached", sig.ll_name)
            } else {
                sig.ll_name.clone()
            };
            let rv = self.user_call(callee, args, ty.clone(), repr);
            return Ok((rv, ty, repr));
        }
        if let Some(module) = self.module_of(&m.object) {
            if let Dep::File(f) = module
                && let Some(sym) = self.a.exports[f as usize].get(&prop).and_then(|e| e.var)
                && let Some(site) = self.a.resolve_factory_site(sym).cloned()
            {
                return self.call_factory_site(&site, c, ty, repr);
            }
            // A `const` holding a function is a value in a module slot, so
            // the call is the indirect one below rather than the direct
            // one a declaration takes — unless `infer` resolved a direct
            // generic instantiation in `call_target` for a generic-annotated
            // `const` (such as `Struct.lambda<L>(...)`).
            if !self.a.call_target.contains_key(&(self.scope, c.node_id()))
                && crate::infer::module_value_fn(self.a, module, &prop)
            {
                return self.value_call(c);
            }
            return self.module_call(module, &prop, c, ty, repr);
        }
        // `util.types.isDate(x)` and `path.posix.join(a, b)`: a namespace
        // inside a module, which the table names for the whole path. It
        // goes through the same call as a module's own member rather than
        // a branch of its own, so a nested member's lowering is whatever
        // its line says. This used to answer `util_type_is` for every
        // nested surface there was, so `path.posix.join` was `false`.
        if matches!(&m.object, Expression::StaticMemberExpression(_))
            && self.global_name(&m.object).is_none()
            && let Some(nested) = self.namespace_of(&m.object)
        {
            return self.module_call(Dep::Builtin(nested), &prop, c, ty, repr);
        }
        if let Some(cls) = self.class_value(&m.object) {
            // A generic static is one body per set of type arguments, so
            // the member has no signature of its own and which body this
            // call reaches is what checking settled.
            if let Some(key) = self.a.call_target.get(&(self.scope, c.node_id()))
                && let Some(sig) = self.a.fns.get(key).cloned()
            {
                return self.call_free(&sig, c, ty, repr);
            }
            let named = super::statics::Statics::Named(cls.clone());
            if let Some(called) = self.static_call(&named, &prop, c, ty.clone(), repr)? {
                return Ok(called);
            }
            // The other half of the same fall-through `infer` takes: a
            // synthesised class that is also a surface reaches its
            // table members here rather than dead-ending on a static
            // method it was never going to have.
            if crate::api::find(&cls, &prop).is_some() {
                return self.static_table_call(c, &cls, &prop, ty, repr);
            }
            // A static field holding a function, called through the value.
            if let Some(crate::infer::StaticMember::Field(_, f)) = self.a.static_member(&cls, &prop)
                && matches!(f.ty.inner(), Ty::Fn(_))
            {
                return self.value_call(c);
            }
            return err(self.file, m.span, format!("`{cls}` has no static `{prop}`"));
        }
        // The same through the class as a value, `this.make()` in a static
        // body or `c.create()` on a `typeof Base`: the method of whichever
        // class the value is, called with the value as its receiver.
        if let Some((cls, false)) = self.statics_class(&m.object) {
            let generic = self.a.static_key(&cls, &prop).is_some_and(|key| !self.a.fns.contains_key(&key));
            if generic
                && let Some(key) = self.a.call_target.get(&(self.scope, c.node_id()))
                && let Some(sig) = self.a.fns.get(key).cloned()
            {
                let (rv, t, r) = self.expr(&m.object)?;
                let _ = self.materialise(rv, t, r);
                return self.call_free(&sig, c, ty, repr);
            }
            let arms = self.a.static_arms(&cls, &prop, false, false);
            if !arms.is_empty()
                && arms.iter().all(|arm| matches!(arm.target, crate::infer::StaticTarget::Method(_)))
                && let Some(of) = self.statics_of(&m.object)?
                && let Some(called) = self.static_call(&of, &prop, c, ty.clone(), repr)?
            {
                return Ok(called);
            }
        }
        if let Some(as_ns) = self.global_name(&m.object) {
            // A static the program added, before the table's own arms
            // for the same reason the checker reads it there: each of
            // those is a `match` on the name ending in a refusal, and
            // an extension is on none of them.
            let sext = self
                .a
                .ext_at(self.scope, c.node_id())
                .or_else(|| self.a.static_extension(&as_ns, &prop))
                .cloned();
            if let Some(sig) = sext {
                let args = self.args_for(c, &sig)?;
                let rv = self.user_call(sig.ll_name.clone(), args, ty.clone(), repr);
                return Ok((rv, ty, repr));
            }
            match as_ns.as_str() {
                "globalThis" | "global" if crate::api::find("globalThis", &prop).is_none() => {
                    if let Some(v) = self.global_fn(&prop, c, ty.clone(), repr)? {
                        return Ok(v);
                    }
                    if c.optional && ty == Ty::Undef {
                        return Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Undef, Repr::F64));
                    }
                    return self.static_table_call(c, "globalThis", &prop, ty, repr);
                }
                "global" => {
                    return self.static_table_call(c, "globalThis", &prop, ty, repr);
                }
                // Every `console` member, reached the same way whether
                // it came from the global or from `node:console`.
                "console" if crate::api::find("console", &prop).is_some() => {
                    return self.console_member(&prop, c, m.span);
                }
                // `now` is the clock read straight, and every
                // other `Date` static is whatever the table says.
                "Date" => {
                    let Some(entry) = crate::api::find("Date", &prop) else {
                        return err(self.file, m.span, format!("`Date.{prop}` is not a member of `Date`"));
                    };
                    let crate::api::Lower::Rt(helper, spec) = entry.lower else {
                        if matches!(entry.lower, crate::api::Lower::Custom(_)) {
                            return self.static_table_call(c, "Date", &prop, ty, repr);
                        }
                        return err(self.file, m.span, format!("`Date.{prop}` is declared but not implemented yet"));
                    };
                    let Some(rt) = crate::rt::find(helper) else {
                        return err(self.file, m.span, format!("the runtime has no `{helper}`"));
                    };
                    let sig = self.api_signature(entry, &Ty::Void, c.span)?;
                    let given = c.arguments.len();
                    let supplied = self.args_as(
                        c,
                        &sig.params,
                        &vec![Repr::F64; sig.params.len()],
                    )?;
                    let what = ("Date", prop.as_str());
                    let args = self.table_args(
                        spec, &supplied, given, None, None, c.span, what, &sig.ret,
                    )?;
                    let ret = sig.ret.clone();
                    let rv = self.rt_call(rt.name, args, ret.clone(), Repr::F64);
                    return Ok((rv, ret, Repr::F64));
                }
                // The two ways to ask a URL without a `try`. Both take
                // the same pair of arguments the constructor does, and
                // `parse` answers the program's own null rather than
                // throwing.
                "URL" if prop == "canParse" || prop == "parse" => {
                    let mut args = Vec::new();
                    for i in 0..2 {
                        args.push(
                            match c.arguments.get(i).and_then(|a| a.as_expression()) {
                                Some(e) => {
                                    let (rv, at, ar) = self.expr(e)?;
                                    self.materialise(rv, at, ar)
                                }
                                None => Operand::Const(Const::Undef),
                            },
                        );
                    }
                    let helper = if prop == "canParse" {
                        "ts_url_can_parse"
                    } else {
                        "ts_url_parse"
                    };
                    let rv = self.rt_call(helper, args, ty.clone(), repr);
                    return Ok((rv, ty, repr));
                }
                // The layout is the compiler's, so what this lowers
                // to is a flat sequence of appends: no enumeration, no
                // document built first, and no dispatch per value.
                // Both read the table for arity and lowering, so a
                // member joins by being declared rather than by
                // growing a case here.
                // A tagged value carries which shape it is, so this
                // is one compare. Anything else settles it at compile
                // time, and the argument is still evaluated because
                // `Array.isArray(f())` calls `f`.
                "Object"
                    if matches!(prop.as_str(), "keys" | "values" | "entries")
                        && c.arguments.len() == 1
                        && c.arguments[0].as_expression().and_then(|e| self.enum_value(e)).is_some() =>
                {
                    let of = c.arguments[0].as_expression().and_then(|e| self.enum_value(e)).expect("tested by the guard");
                    return self.enum_object_list(&of, prop.as_str(), c.node_id());
                }
                "Array" if prop == "isArray" => {
                    let Some(e) = c.arguments.first().and_then(|a| a.as_expression())
                    else {
                        return err(self.file, m.span, "`Array.isArray` takes one argument");
                    };
                    let (rv, at, ar) = self.expr(e)?;
                    let o = self.materialise(rv, at.clone(), ar);
                    return self.is_array_value(o, &at);
                }
                "Array" if prop == "of" => {
                    let Some(elem) = ty.inner().clone().into_elem() else {
                        return err(self.file, m.span, "`Array.of` here has no element type");
                    };
                    let elem_repr = self.elem_r(&elem);
                    if c.arguments.iter().any(|a| matches!(a, Argument::SpreadElement(_))) {
                        let array = self.rest_array(c, 0, &elem, elem_repr)?;
                        return Ok((RValue::Use(array), ty, Repr::F64));
                    }
                    let mut items = Vec::new();
                    for a in &c.arguments {
                        let Some(e) = a.as_expression() else {
                            return err(self.file, m.span, "this argument form is not supported");
                        };
                        let (rv, t, r) = self.elem_as(e, &elem, elem_repr)?;
                        let o = self.materialise(rv, t.clone(), r);
                        // The same snapshot an array literal takes: an
                        // element whose source a later argument could
                        // change is copied here rather than read again
                        // once the array holds it.
                        let seen = items.len();
                        let later = self.rest_impure(
                            c.arguments[seen + 1..].iter().map(|x| x.as_expression()),
                        );
                        items.push(self.snapshot(o, &t, r, later));
                    }
                    return Ok((
                        RValue::Array { elem, elem_repr, items, on_stack: false },
                        ty,
                        Repr::F64,
                    ));
                }
                "Object"
                    if prop == "freeze"
                        && self.graph.unit(self.file).program.source_type.is_javascript()
                        && c.arguments.len() == 1 =>
                {
                    if let Some(e) = c.arguments[0].as_expression() {
                        let (rv, at, ar) = self.expr(e)?;
                        return Ok(self.convert(rv, at, ar, &ty, repr));
                    }
                    return Ok((RValue::Use(zero_of(&ty, repr)), ty, repr));
                }
                "Object"
                    if prop == "defineProperties"
                        && self.graph.unit(self.file).program.source_type.is_javascript()
                        && c.arguments.len() == 2 =>
                {
                    let (trv, tt, tr) = match c.arguments[0].as_expression() {
                        Some(e) => {
                            let (rv, t, r) = self.expr(e)?;
                            let v = self.materialise(rv, t.clone(), r);
                            (RValue::Use(v), t, r)
                        }
                        None => (RValue::Use(zero_of(&ty, repr)), ty.clone(), repr),
                    };
                    if let Some(e) = c.arguments[1].as_expression() {
                        let (rv, dt, dr) = self.expr(e)?;
                        let _ = self.materialise(rv, dt, dr);
                    }
                    return Ok(self.convert(trv, tt, tr, &ty, repr));
                }
                "Object"
                    if prop == "defineProperty"
                        && self.graph.unit(self.file).program.source_type.is_javascript()
                        && c.arguments.len() == 3 =>
                {
                    let (target, tt, tr) = match c.arguments[0].as_expression() {
                        Some(e) => {
                            let (rv, t, r) = self.expr(e)?;
                            (self.materialise(rv, t.clone(), r), t, r)
                        }
                        None => return Ok((RValue::Use(zero_of(&ty, repr)), ty, repr)),
                    };
                    let key = match c.arguments[1].as_expression() {
                        Some(e) => {
                            let (rv, kt, kr) = self.expr(e)?;
                            Some((self.materialise(rv, kt.clone(), kr), kt, kr))
                        }
                        None => None,
                    };
                    let desc = match c.arguments[2].as_expression() {
                        Some(e) => {
                            let (rv, dt, dr) = self.expr(e)?;
                            Some((self.materialise(rv, dt.clone(), dr), dt, dr))
                        }
                        None => None,
                    };
                    if let Ty::Dict(ref vty) = *tt.inner()
                        && let Some((k_op, kt, kr)) = key
                        && let Some((d_op, dt, _)) = desc
                        && let Some((val_rv, vt, vr)) = self.named_field_value(&d_op, &dt, "value", m.span)?
                    {
                        let k_str = self.to_string_op(k_op, &kt, kr, m.span)?;
                        let (crv, ct, cr) = self.convert(val_rv, vt, vr, vty, Repr::F64);
                        let val_op = self.materialise(crv, ct, cr);
                        self.dict_set(target.clone(), k_str, val_op);
                    }
                    return Ok(self.convert(RValue::Use(target), tt, tr, &ty, repr));
                }
                "Array" if prop == "from" => return self.array_from(c, ty, repr, m.span),
                // Any static the table names. `Object`, `Promise`,
                // `JSON` and `Date.now` were a case each here; a
                // surface joins this by being declared now.
                other if crate::api::has_surface(other) => {
                    return self.static_table_call(c, other, &prop, ty, repr)
                }
                other => {
                    return err(self.file,
                        m.span,
                        format!("`{other}.{prop}` is not supported yet in the MIR builder"),
                    )
                }
            }
        }
        self.method_call(c, m, ty, repr)
    }

    /// Runtime/static `Array.isArray(x)` test for an already-evaluated operand,
    /// shared between direct `Array.isArray(x)` calls and the first-class value
    /// thunk generated for `Array.isArray`.
    pub(in crate::build) fn is_array_value(
        &mut self,
        o: Operand,
        at: &Ty,
    ) -> R<(RValue, Ty, Repr)> {
        if self.a.tagged_members(at.inner()).is_some() {
            let tag = self.into_temp(RValue::SumTag(o.clone()), Ty::Num, Repr::Int);
            let members = self.a.tagged_members(at.inner()).unwrap_or_default();
            let of = at.inner().clone();
            let tags: Vec<u8> = members
                .iter()
                .filter(|t| matches!(t, Ty::Array(_) | Ty::Tuple(_) | Ty::MatchResult | Ty::TemplateStrings))
                .filter_map(|t| self.a.slot_of(&of, t))
                .map(|(_, t)| t)
                .collect();
            let mut rv = RValue::Use(Operand::Const(Const::Bool(false)));
            for w in tags {
                let is = RValue::Binary(BinOp::Eq, tag.clone(), Operand::Const(Const::Int(i64::from(w))));
                rv = match rv {
                    RValue::Use(Operand::Const(Const::Bool(false))) => is,
                    held => {
                        let held = self.into_temp(held, Ty::Bool, Repr::Int);
                        let is = self.into_temp(is, Ty::Bool, Repr::Int);
                        RValue::Binary(BinOp::BitOr, held, is)
                    }
                };
            }
            if members.contains(&Ty::Described) && self.a.described.contains(&Ty::MatchResult) {
                let array = self.into_temp(rv, Ty::Bool, Repr::Int);
                let test = RValue::DescIs {
                    value: o,
                    ask: crate::mir::DescAsk::Exact(Ty::MatchResult),
                    tag: self.desc_tag(&of),
                };
                let matched = self.into_temp(test, Ty::Bool, Repr::Int);
                return Ok((RValue::Binary(BinOp::BitOr, array, matched), Ty::Bool, Repr::Int));
            }
            return Ok((rv, Ty::Bool, Repr::Int));
        }
        let yes = matches!(at.inner(), Ty::Array(_) | Ty::Tuple(_) | Ty::MatchResult | Ty::TemplateStrings);
        if yes && at.nullish().is_some() {
            let absent = self.is_nullish(o, at);
            return Ok((RValue::Unary(UnOp::Not, absent), Ty::Bool, Repr::Int));
        }
        Ok((RValue::Use(Operand::Const(Const::Bool(yes))), Ty::Bool, Repr::Int))
    }

    /// `c.m!(x)` or `(c.m as F)(x)`, the method call they are once the types
    /// are gone: `tc_asserted_method` decided and `member_call` makes it.
    fn asserted_method(&mut self, c: &'a CallExpression<'a>, ty: &Ty, repr: Repr) -> R<Option<(RValue, Ty, Repr)>> {
        if !self.a.asserted_methods.contains(&(self.scope, c.node_id())) {
            return Ok(None);
        }
        if let Some((m, _)) = crate::infer::asserted_keyed(&c.callee) {
            return self.keyed_call(c, m, ty, repr);
        }
        let Some((m, _)) = crate::infer::asserted_member(&c.callee) else { return Ok(None) };
        Ok(Some(self.member_call(c, m, ty.clone(), repr)?))
    }

    /// The environment holds the object and the code is a thunk that reads it
    /// back and calls the method, through the vtable where more than one
    /// implementation is reachable. It is the shape a lambda already has, so
    /// the receiver is counted and released with the closure and nothing new
    /// decides when the object dies.
    fn bind_method(&mut self, c: &'a CallExpression<'a>) -> R<Option<(RValue, Ty, Repr)>> {
        let Expression::StaticMemberExpression(outer) = &c.callee else { return Ok(None) };
        if outer.property.name != "bind" {
            return Ok(None);
        }
        let Expression::StaticMemberExpression(inner) = &outer.object else { return Ok(None) };
        let Ty::Class(cls) = self.node_ty(inner.object.node_id()).inner().clone() else {
            return Ok(None);
        };
        let name = inner.property.name.as_str().to_string();
        let Some(sig) = self.a.classes.get(&cls).and_then(|ci| ci.methods.get(&name)).cloned()
        else {
            return Ok(None);
        };
        let Some(arg) = c.arguments.first().and_then(|a| a.as_expression()).filter(|_| c.arguments.len() == 1) else {
            return Ok(None);
        };
        let env_shape = self.bound_env(&cls);
        // Two objects, because JavaScript looks the method up on the one the
        // property was read from and then calls it with the one `bind` was
        // given. They are the same object in every program that writes
        // `obj.m.bind(obj)`, and where they are not it is the first that
        // decides which body runs.
        let (rv, ty, repr) = self.expr(&inner.object)?;
        let looked_up = self.materialise(rv, ty, repr);
        let (rv, ty, repr) = self.expr(arg)?;
        let value = self.materialise(rv, ty, repr);
        let func = self.bound_thunk(&cls, &name, &sig, env_shape)?;
        let out = Ty::Fn(Arc::new(sig.as_value()));
        Ok(Some((
            RValue::Closure { func, env: vec![looked_up, value], env_shape, kind: ClosureKind::Fresh, function_kind: crate::ty::FunctionKind::NonConstructor },
            out,
            Repr::F64,
        )))
    }

    /// The environment a method and its receiver are held in: the object it
    /// was looked up on, and the one it is called with.
    pub(in crate::build) fn bound_env(&mut self, cls: &str) -> u32 {
        if let Some(i) = self.bound_envs.get(cls) {
            return *i;
        }
        let i = self.envs.len() as u32;
        let slot = crate::mir::EnvSlot { ll: "ptr", ty: Ty::Class(cls.to_string()), cell: false };
        self.envs.push(vec![slot.clone(), slot]);
        self.bound_envs.insert(cls.to_string(), i);
        i
    }

    /// The body a closure over `bound_env` runs, built once per method.
    pub(in crate::build) fn bound_thunk(&mut self, cls: &str, name: &str, sig: &FnSig, env_shape: u32) -> R<String> {
        let func = format!("ts.{cls}.{}.bound", crate::infer::symbolic(name));
        if self.bound_thunks.insert(func.clone()) {
            let saved = self.swap_out();
            let built = self.bound_body(&func, cls, name, sig, env_shape);
            self.swap_in(saved);
            self.extra.push(built?);
        }
        Ok(func)
    }

    /// The lifted body behind a bound method: the receiver out of the
    /// environment, the arguments narrowed from the closure ABI, and the call.
    pub(in crate::build) fn bound_body(
        &mut self,
        func: &str,
        cls: &str,
        name: &str,
        sig: &FnSig,
        env_shape: u32,
    ) -> R<Body> {
        let signature = sig.as_value();
        let (env, taken, count) = self.start_adapter_body(func, &signature, Ty::Undef, Some(env_shape));
        // A class only a type names has no instance, so nothing reaches a
        // method of one read as a value, and its body was never built.
        if self.a.unbuilt_classes.contains(cls) {
            self.terminate(Term::Unreachable);
            return Ok(std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int))));
        }
        let looked_up = self.into_temp(
            RValue::Load(Place::Field { base: env, index: 0, owner: FieldOwner::Env(env_shape) }),
            Ty::Class(cls.to_string()),
            Repr::F64,
        );
        let recv = self.into_temp(
            RValue::Load(Place::Field { base: env, index: 1, owner: FieldOwner::Env(env_shape) }),
            Ty::Class(cls.to_string()),
            Repr::F64,
        );
        let input = super::lambda::AdapterInput { sig: &signature, taken: &taken, count };
        let (rv, ret, repr) = self.adapter_method_call(&input, cls, name, looked_up, recv, false);
        Ok(self.finish_adapter_body(rv, ret, repr, &signature.ret))
    }

    /// A named function read as a value: a closure over nothing.
    ///
    /// The layout it names has to be an environment with no slots, and layout
    /// zero is only that in a program with no lambda in it. Naming zero
    /// regardless stored the release of whatever the first lambda captured
    /// against a block that holds none of it, which walked past the end of an
    /// eight-byte allocation and freed it by a size the allocator never saw.
    pub(in crate::build) fn fn_as_value(&mut self, key: &str, sig: &FnSig) -> (RValue, Ty, Repr) {
        if let Some(nsig) = self.a.native_fns.get(&sig.ll_name).cloned() {
            let symbol = format!("ts.native.{key}.thunk");
            if self.lifted.insert(symbol.clone()) {
                let signature = sig.as_value();
                let saved = self.swap_out();
                let (_, taken, _) = self.start_adapter_body(&symbol, &signature, Ty::Undef, None);
                let mut call_args = Vec::with_capacity(nsig.params.len());
                for (i, p) in nsig.params.iter().enumerate() {
                    let arg = taken
                        .get(i)
                        .map(|&l| Operand::Copy(Place::Local(l)))
                        .unwrap_or(Operand::Const(Const::Undef));
                    let from_ty = signature.params.get(i).cloned().unwrap_or(p.ty.ts());
                    let (cv, ct, cr) = self.convert(RValue::Use(arg), from_ty, Repr::F64, &p.ty.ts(), p.ty.repr());
                    call_args.push(self.materialise(cv, ct, cr));
                }
                let ret_ty = nsig.ret.ts();
                let ret_repr = nsig.ret.repr();
                let rv = if nsig.unwinds() {
                    self.call_with(Callee::Native(nsig), call_args, ret_ty.clone(), ret_repr)
                } else {
                    RValue::Call { func: Callee::Native(nsig), args: call_args }
                };
                let built = self.finish_adapter_body(rv, ret_ty, ret_repr, &signature.ret);
                self.swap_in(saved);
                self.extra.push(built);
            }
            let ty = Ty::Fn(Arc::new(sig.as_value()));
            let value = self.static_closure(symbol, sig.function_kind);
            return (value, ty, Repr::F64);
        }
        self.fn_thunks.insert(key.to_string());
        let ty = Ty::Fn(Arc::new(sig.as_value()));
        let value = self.static_closure(format!("ts.{key}.thunk"), sig.function_kind);
        (value, ty, Repr::F64)
    }

    /// The environment of a closure that captures nothing.
    fn empty_environment(&mut self) -> u32 {
        match self.envs.iter().position(|s| s.is_empty()) {
            Some(i) => i as u32,
            None => {
                self.envs.push(Vec::new());
                (self.envs.len() - 1) as u32
            }
        }
    }

    pub(in crate::build) fn static_closure(&mut self, func: String, function_kind: crate::ty::FunctionKind) -> RValue {
        let env_shape = self.empty_environment();
        RValue::Closure { func, env: Vec::new(), env_shape, kind: ClosureKind::Static, function_kind }
    }

    pub(in crate::build) fn api_as_value(
        &mut self, member: &'static crate::api::Member, span: Span,
    ) -> R<(RValue, Ty, Repr)> {
        // With the layouts the signature names as the analysis interned them.
        let Some(signature) = crate::api::typed::value(self.a, member).map(Box::new) else {
            return err(self.file, span, format!("{}.{} is not available as a function value", member.surface, member.name));
        };
        let symbol = format!("ts.api.{}.{}.value", sanitise(member.surface), sanitise(member.name));
        if self.lifted.insert(symbol.clone()) {
            let saved = self.swap_out();
            let saved_unwind_entry = std::mem::take(&mut self.unwind_entry);
            self.body = Body::new(symbol.clone(), (signature.ret.clone(), Repr::F64));
            // A closure's entry, so it is declared as one: the count every
            // caller of a function value passes comes last whether or not
            // this member reads it. Declared without, a member with no
            // optional parameter was a signature a WebAssembly call trapped
            // on.
            self.body.env_shape = Some(self.empty_environment());
            let env = self.body.new_local(Ty::Undef, Repr::F64, None);
            self.body.params.push(env);
            let mut values = Vec::new();
            if let Some(this_ty) = &signature.this_param {
                let this_local = self.body.new_local((**this_ty).clone(), Repr::F64, Some("this".into()));
                self.body.params.push(this_local);
                values.push((Operand::Copy(Place::Local(this_local)), (**this_ty).clone(), Repr::F64));
            }
            for (i, ty) in signature.params.iter().enumerate() {
                // A parameter the caller may leave off arrives as the absence
                // a call pads with.
                let ty = if i >= signature.min_args { ty.clone().opt() } else { ty.clone() };
                let local = self.body.new_local(ty.clone(), Repr::F64, None);
                self.body.params.push(local);
                values.push((Operand::Copy(Place::Local(local)), ty, Repr::F64));
            }
            self.reserve_argc(signature.min_args < signature.params.len());
            let entry = self.fresh();
            self.start_entry(entry);
            let result = self.api_call_held(member, &values, &signature.ret, span);
            if let Ok((rv, ty, repr)) = &result {
                let (rv, ty, repr) = self.convert(rv.clone(), ty.clone(), *repr, &signature.ret, Repr::F64);
                let value = self.into_temp(rv, ty, repr);
                self.terminate(Term::Return(Some(value)));
            }
            let body = std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int)));
            self.unwind_entry = saved_unwind_entry;
            self.swap_in(saved);
            if let Err(e) = result {
                self.lifted.remove(&symbol);
                return Err(e);
            }
            self.extra.push(body);
        }
        let value = self.static_closure(symbol, crate::ty::FunctionKind::NonConstructor);
        Ok((value, Ty::Fn(Arc::from(signature)), Repr::F64))
    }

    /// A table member called with values rather than where a program wrote
    /// the call: the body of the member held as a value, and of the entry a
    /// module behind an interface answers a method with. `ret` is what the
    /// call answers, which a lowering written against arguments is told as a
    /// call's is.
    pub(in crate::build) fn api_call_held(
        &mut self,
        member: &'static crate::api::Member,
        values: &[(Operand, Ty, Repr)],
        ret: &Ty,
        span: Span,
    ) -> R<(RValue, Ty, Repr)> {
        if let (None, crate::api::Lower::Args(lower)) = (member.value, member.lower) {
            return lower(self, crate::build::lower::Args::held(member, values, ret.clone(), span));
        }
        let Some(signature) = crate::api::typed::value(self.a, member) else {
            return err(self.file, span, format!("{}.{} is not available as a function value", member.surface, member.name));
        };
        match member.value {
            // Written for the member's own parameters, so each value goes in
            // as the type that signature gives it.
            Some(lower) => {
                let mut taken = Vec::with_capacity(values.len());
                let param_values = if let Some(this_want) = &signature.this_param {
                    if let Some((value, ty, repr)) = values.first() {
                        let (rv, ty, repr) = self.convert(RValue::Use(value.clone()), ty.clone(), *repr, this_want, Repr::F64);
                        taken.push((self.materialise(rv, ty.clone(), repr), ty, repr));
                    }
                    &values[1..]
                } else {
                    values
                };
                for ((value, ty, repr), want) in param_values.iter().zip(&signature.params) {
                    let (rv, ty, repr) = self.convert(RValue::Use(value.clone()), ty.clone(), *repr, want, Repr::F64);
                    taken.push((self.materialise(rv, ty.clone(), repr), ty, repr));
                }
                lower(self, &taken, span)
            }
            None => self.plain_call_value(member, &signature, values, span),
        }
    }

    /// A module's member as the method an interface declares: a function of
    /// that method's own signature, whose body is the member called with its
    /// parameters. `receiver` is the module's word, which a witness's entry
    /// is handed first; a function value has none, and takes the `this` slot
    /// a signature declared as a method is called with instead. `ret` is what
    /// the member answers called this way, as the checker decided it.
    pub(in crate::build) fn api_method_body(
        &mut self,
        symbol: &str,
        member: &'static crate::api::Member,
        target: &crate::ty::FnTy,
        ret: &Ty,
        receiver: Option<Ty>,
    ) -> R<Body> {
        let span = self.span;
        let this = match receiver {
            Some(_) => None,
            None => target.this_param.as_deref().cloned(),
        };
        let (_, this_local, taken, count) =
            self.start_adapter_body_with(symbol, target, receiver.unwrap_or(Ty::Undef), None, this.clone());
        let input = super::lambda::AdapterInput { sig: target, taken: &taken, count };
        let given = self.adapter_arguments(&input, target, &[]);
        let mut values: Vec<(Operand, Ty, Repr)> = Vec::new();
        if member.surface.ends_with(".prototype")
            && let Some(tl) = this_local
        {
            values.push((Operand::Copy(Place::Local(tl)), this.unwrap_or(Ty::Any), Repr::F64));
        }
        values.extend(given.into_iter().zip(&target.params).map(|(value, ty)| (value, ty.clone(), Repr::F64)));
        let (rv, ty, repr) = self.api_call_held(member, &values, ret, span)?;
        Ok(self.finish_adapter_body(rv, ty, repr, &target.ret))
    }

    /// The same as a value: a closure over nothing, one for each signature a
    /// member is read at.
    pub(in crate::build) fn api_method_value(
        &mut self,
        member: &'static crate::api::Member,
        target: &crate::ty::FnTy,
        ret: &Ty,
    ) -> R<RValue> {
        let key = (member.surface, member.name, target.clone());
        let symbol = match self.api_methods.get(&key) {
            Some(symbol) => symbol.clone(),
            None => {
                let symbol = format!(
                    "ts.api.{}.{}.as.{}",
                    sanitise(member.surface),
                    sanitise(member.name),
                    self.api_methods.len()
                );
                self.api_methods.insert(key, symbol.clone());
                let saved = self.swap_out();
                let built = self.api_method_body(&symbol, member, target, ret, None);
                self.swap_in(saved);
                self.extra.push(built?);
                symbol
            }
        };
        Ok(self.static_closure(symbol, crate::ty::FunctionKind::NonConstructor))
    }

    /// The body of a table member read as a value whose lowering is one
    /// runtime call: each argument converted to what the helper takes, a
    /// default standing in for one the caller left off.
    fn plain_call_value(
        &mut self, member: &'static crate::api::Member, signature: &crate::ty::FnTy, values: &[(Operand, Ty, Repr)], span: Span,
    ) -> R<(RValue, Ty, Repr)> {
        let crate::api::Lower::Rt(helper, spec) = member.lower else {
            return err(self.file, span, format!("{}.{} is not available as a function value", member.surface, member.name));
        };
        let Some(rt) = crate::rt::find(helper) else {
            return err(self.file, span, format!("the runtime has no `{helper}`"));
        };
        let argr = crate::api::rt_arg_reprs(spec, rt, signature.params.len());
        let mut supplied = Vec::with_capacity(values.len());
        for (i, (v, ty, r)) in values.iter().enumerate() {
            let want = &signature.params[i];
            let wr = argr.get(i).copied().unwrap_or(Repr::F64);
            let default = spec.iter().find_map(|a| match a {
                crate::api::Arg::AtOr(j, lit) if *j == i => Some(*lit),
                _ => None,
            });
            let value = match default {
                Some(lit) if ty.is_opt() && !want.is_opt() => {
                    let missing = self.is_undefined(v.clone(), ty);
                    let out = self.temp(want.clone(), wr);
                    let (fill, given, join) = (self.fresh(), self.fresh(), self.fresh());
                    self.terminate(Term::If { cond: missing, then: fill, else_: given });
                    self.start(fill);
                    let lit = Operand::Const(self.lit(lit));
                    self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(lit)));
                    self.terminate(Term::Goto(join));
                    self.start(given);
                    let (rv, _, _) = self.convert(RValue::Use(v.clone()), ty.inner().clone(), *r, want, wr);
                    self.emit(StmtKind::Assign(Place::Local(out), rv));
                    self.terminate(Term::Goto(join));
                    self.start(join);
                    Operand::Copy(Place::Local(out))
                }
                _ => {
                    let (rv, t, r) = self.convert(RValue::Use(v.clone()), ty.clone(), *r, want, wr);
                    self.materialise(rv, t, r)
                }
            };
            supplied.push(value);
        }
        let args = self.table_args(spec, &supplied, supplied.len(), None, None, span, (member.surface, member.name), &signature.ret)?;
        let rv = self.rt_call(rt.name, args, signature.ret.clone(), Repr::F64);
        Ok((rv, signature.ret.clone(), Repr::F64))
    }

    pub(in crate::build) fn module_call(
        &mut self,
        dep: Dep,
        member: &str,
        c: &'a CallExpression<'a>,
        ty: Ty,
        repr: Repr,
    ) -> R<(RValue, Ty, Repr)> {
        let module = match dep {
            Dep::Builtin(m) if let Some(f) = crate::infer::overlay_member(self.a, self.file, m, member) => {
                return self.module_call(Dep::File(f), member, c, ty, repr);
            }
            Dep::Builtin(m) => m,
            Dep::AnyBuiltin => return err(self.file, c.span, "which of node's modules this is is decided as the program runs, so no member can be read through it"),
            // An addon's surface is the declaration file beside it, so the
            // question is asked of that file. What differs is only where the
            // body comes from, and `declare_napi` has already said so by
            // writing the wrapper's name into the signature.
            Dep::Napi(_, dts) => {
                return self.module_call(Dep::File(dts), member, c, ty, repr);
            }
            // A namespace import of a source file is resolved at compile time,
            // so `m.parse(s)` is the same direct call `parse(s)` would be.
            // A wasm export is a signature the binary already carries, so this
            // is the same direct call `add(a, b)` would be. Nothing of the
            // module survives to run time.
            Dep::Wasm(w) => {
                let key = crate::wasm::fn_key(w, member);
                let Some(sig) = self.a.fns.get(&key).cloned() else {
                    return err(
                        self.file,
                        c.span,
                        format!("`{member}` is not a function exported by that module"),
                    );
                };
                return self.call_free(&sig, c, ty, repr);
            }
            Dep::File(f) if let Some((module, member)) = crate::infer::builtin_export(self.a, f, member) => {
                return self.module_call(Dep::Builtin(module), &member, c, ty, repr);
            }
            Dep::File(f) => {
                // A generic one has no name in the export list: what it is
                // called is decided per set of type arguments, and which body
                // this call reaches is what checking settled. Read here rather
                // than worked out again, so the two cannot disagree.
                if let Some(key) = self.a.call_target.get(&(self.scope, c.node_id()))
                    && let Some(sig) = self.a.fns.get(key).cloned()
                {
                    return self.call_free(&sig, c, ty, repr);
                }
                let e = self.a.exports[f as usize].get(member).cloned().unwrap_or_default();
                let Some(k) = e.func else {
                    return err(
                        self.file,
                        c.span,
                        format!("`{member}` is not a function exported by that module"),
                    );
                };
                let sig = self.a.fns[&k].clone();
                return self.call_free(&sig, c, ty, repr);
            }
        };
        let Some(m) = crate::api::find(module, member) else {
            return err(self.file, 
                c.span,
                format!("`{module}.{member}` is not supported yet in the MIR builder"),
            );
        };
        // `node:console` is the same object as the global, so an import of it
        // runs the same code rather than a second dispatch beside it.
        if module == "console" {
            return self.console_member(member, c, c.span);
        }
        // `util.format` and `util.inspect` want the arguments unevaluated: the
        // format string is read at compile time and the walk over a value is
        // emitted from its type, so neither can take them already materialised.
        if module == "util" && matches!(member, "format" | "inspect") {
            return self.util_text(member, c);
        }
        let sig = self.api_signature(m, &Ty::Void, c.span)?;
        // A member with a `from` rule declares `_` for its result, which is
        // `void`: what it actually answers is what the rule computed, and the
        // checker has already recorded that on this node. Reading `sig.ret`
        // here emitted a `load void`, which clang rejects.
        let ret = if m.ret_from.is_some() { ty } else { sig.ret.clone() };
        // What the helper takes and answers, from the table that declares it,
        // rather than a double either way. Where it is already an integer that
        // saves a conversion each way around a value that never needed one, and
        // the pair does not fold: `i64 -> double -> i64` is lossy above 2^53, so
        // the optimiser has to keep both.
        let reprs = crate::api::member_reprs(m, sig.params.len());
        let ret_repr = reprs.as_ref().map_or(Repr::F64, |(_, r)| *r);
        let given = c.arguments.len();
        let argr = reprs
            .map_or_else(|| vec![Repr::F64; sig.params.len()], |(a, _)| a);
        // A `Custom` lowering evaluates what it needs, in the order its own
        // control flow wants it, so nothing is evaluated for it here. The
        // method half of this already said so and this half did not, which
        // meant a module member with a `Custom` lowering lifted every lambda
        // in its arguments twice and emitted two definitions of it.
        let (supplied, rest) = if matches!(m.lower, crate::api::Lower::Custom(_) | crate::api::Lower::Args(_)) {
            (Vec::new(), None)
        } else {
            self.table_supplied(m, c, &sig.params, &argr)?
        };

        match m.lower {
            crate::api::Lower::Query(kind) => {
                let value = self.graph.compilation.query(kind, &self.graph.units[self.file as usize].path, c).map_err(|msg| crate::infer::Error::new(self.file, c.span, msg))?;
                Ok((RValue::Use(Operand::Const(Const::Bool(value))), Ty::Bool, Repr::F64))
            }
            crate::api::Lower::Rt(name, spec) => {
                let Some(rt) = crate::rt::find(name) else {
                    return err(self.file, c.span, format!("the runtime has no `{name}`"));
                };
                let what = (module, member);
                let mut args =
                    self.table_args(spec, &supplied, given, None, None, c.span, what, &ret)?;
                with_rest(spec, &mut args, rest);
                let rv = self.rt_call(rt.name, args, ret.clone(), ret_repr);
                Ok((rv, ret, ret_repr))
            }
            crate::api::Lower::Value(name) => {
                let Some(rt) = crate::rt::find(name) else {
                    return err(self.file, c.span, format!("the runtime has no `{name}`"));
                };
                let rv = self.rt_call(rt.name, vec![], ret.clone(), ret_repr);
                Ok((rv, ret, ret_repr))
            }
            crate::api::Lower::Custom(f) => f(
                self,
                crate::build::lower::Cx {
                    member: m,
                    call: c,
                    recv: None,
                    recv_ty: Ty::Void,
                    recv_repr: Repr::F64,
                    ty: ret,
                    repr: ret_repr,
                    span: c.span,
                    visible: None,
                },
            ),
            crate::api::Lower::Args(f) => f(
                self,
                crate::build::lower::Args {
                    member: m,
                    passed: Self::written_args(c, None),
                    recv: None,
                    recv_ty: Ty::Void,
                    ty: ret,
                    repr: ret_repr,
                    span: c.span,
                },
            ),
            crate::api::Lower::Intrinsic(name) => {
                let args = self.args_as(c, &sig.params, &vec![Repr::F64; sig.params.len()])?;
                let call = RValue::Call {
                    func: Callee::Intrinsic(format!("llvm.{name}.f64"), "double"),
                    args,
                };
                Ok(self.convert(call, Ty::Num, Repr::F64, &ret, ret_repr))
            }
            // A constant is a property and never a call, so reaching here
            // means the table declared one of the two and the source wrote
            // the other.
            crate::api::Lower::Config(_) | crate::api::Lower::Const(_) | crate::api::Lower::CustomProp(_) => err(
                self.file,
                c.span,
                format!("`{module}.{member}` is a value rather than a function"),
            ),
            l @ (crate::api::Lower::Todo | crate::api::Lower::Refused(_)) => {
                err(self.file, c.span, l.unbuilt(module, member).unwrap())
            }
        }
    }

    /// The arguments a table entry hands its helper.
    ///
    /// Shared by the module half and the method half, which differ only in
    /// whether there is a receiver: `Recv` and the two length forms are what a
    /// method needs and a module function never asks for.
    pub(in crate::build) fn table_args(
        &mut self,
        spec: &[crate::api::Arg],
        supplied: &[Operand],
        given: usize,
        recv: Option<&Operand>,
        recv_ty: Option<&Ty>,
        span: Span,
        // The surface and the member, kept apart rather than joined: joining
        // them allocated a string at every table-lowered call to name a member
        // in a message that is almost never printed.
        what: (&str, &str),
        // What the member answers, which only `Arg::Ops` reads. It is the
        // result rather than a parameter because the value whose counting
        // operations the runtime is handed is the one it is about to build.
        ret: &Ty,
    ) -> R<Vec<Operand>> {
        let mut out = Vec::new();
        for a in spec {
            out.push(match a {
                crate::api::Arg::At(i) => match supplied.get(*i) {
                    Some(o) => o.clone(),
                    None => {
                        return err(self.file, span, format!("`{}.{}` needs {} arguments", what.0, what.1, i + 1))
                    }
                },
                crate::api::Arg::AtOr(i, lit) => match supplied.get(*i) {
                    Some(o) => o.clone(),
                    None => Operand::Const(self.lit(*lit)),
                },
                crate::api::Arg::Const(lit) => Operand::Const(self.lit(*lit)),
                crate::api::Arg::Given => Operand::Const(Const::Int(given as i64)),
                // A variadic helper takes the lot as an array, which is the
                // one thing every one of them wants and none of them should
                // spell out at its call site.
                crate::api::Arg::RestFrom(i) => {
                    let items: Vec<Operand> = supplied.iter().skip(*i).cloned().collect();
                    self.into_temp(
                        RValue::Array { elem: Ty::Num, elem_repr: Repr::F64, items, on_stack: false },
                        Ty::Array(Arc::new(Ty::Num)),
                        Repr::F64,
                    )
                }
                crate::api::Arg::Have(i) => Operand::Const(Const::Bool(*i < given)),
                crate::api::Arg::RecvWidth => {
                    let Some(Ty::TypedArray(p)) = recv_ty.map(Ty::inner) else {
                        return err(
                            self.file,
                            span,
                            format!("`{}.{}` asks for a width its receiver has not got", what.0, what.1),
                        );
                    };
                    Operand::Const(Const::Int(p.tag()))
                }
                // The `dup`/`drop` pair for what the answer carries, which is
                // what a helper building a value the compiler laid out needs
                // and cannot name for itself. A `Promise` and an `Array` are
                // both containers here, so `Promise<[Mx]>` answers the
                // operations for an `Mx`.
                crate::api::Arg::Ops => {
                    let mut t = ret.inner();
                    while let Ty::Promise(inner) | Ty::Array(inner) = t {
                        t = inner.inner();
                    }
                    Operand::Const(Const::ElemOps(t.clone()))
                }
                // A record named in the table rather than read off the
                // result, for a helper that builds a value holding another
                // one. The shape is the checker's, so it is found rather than
                // made: a second interning would be a different id and so a
                // different type.
                crate::api::Arg::OpsOf(name) => {
                    let Some(t) = crate::api::record::interned(&self.a.shapes, name) else {
                        return err(
                            self.file,
                            span,
                            format!(
                                "`{}.{}` asks for the counting pair of the record `{name}`, \
                                 which this program has interned no shape for",
                                what.0, what.1
                            ),
                        );
                    };
                    Operand::Const(Const::ElemOps(t))
                }
                crate::api::Arg::Recv => {
                    let Some(o) = recv else {
                        return err(self.file, span, format!("`{}.{}` has no receiver", what.0, what.1));
                    };
                    // A pointer receiver arrives as one. A `number` may be held
                    // as an integer, and every helper takes it as a double, so
                    // the widening happens here rather than in each entry.
                    match recv_ty {
                        Some(t) if t.is_num() => {
                            let r = self.operand_repr(o);
                            self.coerce(o.clone(), Ty::Num, r, Repr::F64)
                        }
                        _ => o.clone(),
                    }
                }
                crate::api::Arg::RecvLen | crate::api::Arg::AtOrLen(_) => {
                    if let crate::api::Arg::AtOrLen(i) = a
                        && let Some(o) = supplied.get(*i)
                    {
                        out.push(o.clone());
                        continue;
                    }
                    let Some(o) = recv else {
                        return err(self.file, span, format!("`{}.{}` has no receiver", what.0, what.1));
                    };
                    self.into_temp(RValue::Len(o.clone()), Ty::Num, Repr::Int)
                }
            });
        }
        // An argument written and found `undefined` is one left off: the
        // default, the receiver's length, or the helper told it is absent.
        // The call's own, which a method's table half names by the member's
        // span inside it.
        let absent = match self.absent_args.take() {
            Some((at, absent)) if at.start <= span.start && span.end <= at.end => absent,
            _ => Vec::new(),
        };
        for (i, missing) in absent {
            for (k, a) in spec.iter().enumerate() {
                let fill = match a {
                    crate::api::Arg::AtOr(j, lit) if *j == i => {
                        let ty = match lit {
                            crate::api::Lit::Str(_) => Ty::Str,
                            crate::api::Lit::Bool(_) => Ty::Bool,
                            crate::api::Lit::Undef => Ty::Unknown,
                            _ => Ty::Num,
                        };
                        Some((Operand::Const(self.lit(*lit)), ty))
                    }
                    crate::api::Arg::AtOrLen(j) if *j == i => {
                        recv.map(|o| (self.into_temp(RValue::Len(o.clone()), Ty::Num, Repr::Int), Ty::Num))
                    }
                    crate::api::Arg::Have(j) if *j == i => {
                        out[k] = self.into_temp(RValue::Unary(UnOp::Not, missing.clone()), Ty::Bool, Repr::Int);
                        None
                    }
                    _ => None,
                };
                let Some((default, ty)) = fill else { continue };
                let repr = self.operand_repr(&out[k]);
                let from = self.operand_repr(&default);
                let (default, _, _) = self.convert(RValue::Use(default), ty.clone(), from, &ty, repr);
                let value = self.temp(ty, repr);
                let (gone, here, join) = (self.fresh(), self.fresh(), self.fresh());
                self.terminate(Term::If { cond: missing.clone(), then: gone, else_: here });
                self.start(gone);
                self.emit(StmtKind::Assign(Place::Local(value), default));
                self.terminate(Term::Goto(join));
                self.start(here);
                self.emit(StmtKind::Assign(Place::Local(value), RValue::Use(out[k].clone())));
                self.terminate(Term::Goto(join));
                self.start(join);
                out[k] = Operand::Copy(Place::Local(value));
            }
        }
        Ok(out)
    }

    /// A method the table declares, lowered the way a module member is.
    fn table_method(
        &mut self,
        m: &'static crate::api::Member,
        recv: Operand,
        recv_ty: &Ty,
        c: &'a CallExpression<'a>,
        ty: Ty,
        repr: Repr,
        span: Span,
    ) -> R<(RValue, Ty, Repr)> {
        let mut sig = self.api_signature(m, recv_ty, span)?;
        // The same `from` rule the checker read: it recorded the answer on
        // this node, and `sig.ret` here is the `_` the line declares.
        if m.ret_from.is_some() {
            sig.ret = ty.clone();
        }
        let given = c.arguments.len();
        let argr = crate::api::member_reprs(m, sig.params.len())
            .map_or_else(|| vec![Repr::F64; sig.params.len()], |(a, _)| a);
        let supplied = self.args_as(c, &sig.params, &argr)?;
        let what = (m.surface, m.name);
        match m.lower {
            crate::api::Lower::Query(kind) => {
                let value = self.graph.compilation.query(kind, &self.graph.units[self.file as usize].path, c).map_err(|msg| crate::infer::Error::new(self.file, c.span, msg))?;
                Ok((RValue::Use(Operand::Const(Const::Bool(value))), Ty::Bool, Repr::F64))
            }
            crate::api::Lower::Rt(name, spec) => {
                let Some(rt) = crate::rt::find(name) else {
                    return err(self.file, span, format!("the runtime has no `{name}`"));
                };
                let args = self.table_args(
                    spec,
                    &supplied,
                    given,
                    Some(&recv),
                    Some(recv_ty),
                    span,
                    what,
                    &sig.ret,
                )?;
                // The declared return type in `rt.rs` is the one source for how
                // the answer is held, so a helper answering an integer is not
                // widened and narrowed again on the way out.
                let out_repr = if rt.ret == "i64" { Repr::Int } else { Repr::F64 };
                let out = sig.ret.clone();
                // A member answering its receiver through a helper that answers
                // nothing: the call is a statement and the answer is the
                // receiver read again, which takes no reference of its own.
                if rt.ret == "void" && !matches!(out, Ty::Void | Ty::Undef) {
                    let call = self.rt_call(rt.name, args, Ty::Void, Repr::F64);
                    self.emit(StmtKind::Eval(call));
                    return Ok(self.convert(RValue::Use(recv.clone()), out, Repr::F64, &ty, repr));
                }
                let rv = self.rt_call(rt.name, args, out.clone(), out_repr);
                Ok(self.convert(rv, out, out_repr, &ty, repr))
            }
            crate::api::Lower::Intrinsic(name) => {
                let args = self.args_as(c, &sig.params, &vec![Repr::F64; sig.params.len()])?;
                let call = RValue::Call {
                    func: Callee::Intrinsic(format!("llvm.{name}.f64"), "double"),
                    args,
                };
                let out = sig.ret.clone();
                Ok(self.convert(call, out, Repr::F64, &ty, repr))
            }
            l @ (crate::api::Lower::Todo | crate::api::Lower::Refused(_)) => {
                err(self.file, span, l.unbuilt(what.0, what.1).unwrap())
            }
            _ => err(
                self.file,
                span,
                format!("`{}.{}` needs a lowering the table cannot spell", what.0, what.1),
            ),
        }
    }

    /// A literal of callbacks at a call site, lowered to one closure per name
    /// in the order the runtime helper takes them.
    ///
    /// The names were read by `infer.rs` and are read again here rather than
    /// carried, because the two halves of a member are meant to be able to
    /// disagree about nothing: what this walks is the same literal. A field
    /// this does not have was already an error there, so it is skipped here.
    ///
    /// The second answer is which of them answer a promise, a bit per name. A
    /// closure carries no word about what it returns and the runtime has to
    /// call each one as what it is, so the type of the function written here
    /// is the whole of what it can be told.
    pub(in crate::build) fn callback_literal(
        &mut self,
        arg: Option<&'a Argument<'a>>,
        names: &[&str],
    ) -> R<(Vec<Operand>, i64)> {
        let mut parts = vec![Operand::Const(Const::Undef); names.len()];
        let mut answers = 0i64;
        let Some(Expression::ObjectExpression(o)) = arg.and_then(|a| a.as_expression()) else {
            return Ok((parts, answers));
        };
        for p in &o.properties {
            let ObjectPropertyKind::ObjectProperty(p) = p else { continue };
            let Some(name) = p.key.static_name() else { continue };
            let Some(at) = names.iter().position(|n| *n == name.as_ref()) else { continue };
            let (rv, fty, repr) = self.expr(&p.value)?;
            if matches!(fty.inner(), Ty::Fn(f) if matches!(f.ret.inner(), Ty::Promise(_))) {
                answers |= 1 << at;
            }
            parts[at] = self.materialise(rv, fty, repr);
        }
        Ok((parts, answers))
    }

    /// One numeric option off an options expression (literal or held value),
    /// or `default` where the options argument or field is absent or nullish.
    pub(in crate::build) fn option_num_or(
        &mut self,
        arg: Option<&'a Expression<'a>>,
        key: &str,
        default: f64,
    ) -> R<Operand> {
        let fallback = Operand::Const(Const::F64(default.to_bits()));
        let Some(e) = arg else { return Ok(fallback) };
        if let Expression::ObjectExpression(o) = e.without_parentheses()
            && o.properties
                .iter()
                .all(|p| matches!(p, ObjectPropertyKind::ObjectProperty(p) if p.key.static_name().is_some()))
        {
            for p in &o.properties {
                let ObjectPropertyKind::ObjectProperty(p) = p else { continue };
                let Some(name) = p.key.static_name() else { continue };
                if name != key {
                    continue;
                }
                let (rv, ty, repr) = self.expr(&p.value)?;
                if matches!(ty.inner(), Ty::Undef | Ty::Null | Ty::Void) {
                    let _ = self.materialise(rv, ty, repr);
                    return Ok(fallback);
                }
                if ty.is_opt() {
                    let read = self.materialise(rv, ty.clone(), repr);
                    let out = self.temp(Ty::Num, Repr::F64);
                    let (present, missing, join) = (self.fresh(), self.fresh(), self.fresh());
                    let absent = self.is_nullish(read.clone(), &ty);
                    self.terminate(Term::If { cond: absent, then: missing, else_: present });
                    self.start(present);
                    let (cv, _, _) = self.convert(RValue::Use(read), ty, repr, &Ty::Num, Repr::F64);
                    self.emit(StmtKind::Assign(Place::Local(out), cv));
                    self.terminate(Term::Goto(join));
                    self.start(missing);
                    self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(fallback)));
                    self.terminate(Term::Goto(join));
                    self.start(join);
                    return Ok(Operand::Copy(Place::Local(out)));
                }
                let (cv, _, _) = self.convert(rv, ty, repr, &Ty::Num, Repr::F64);
                return Ok(self.materialise(cv, Ty::Num, Repr::F64));
            }
            return Ok(fallback);
        }
        let (rv, ty, repr) = self.expr(e)?;
        if matches!(ty.inner(), Ty::Undef | Ty::Null | Ty::Void) {
            let _ = self.materialise(rv, ty, repr);
            return Ok(fallback);
        }
        let value = self.into_temp(rv, ty.clone(), repr);
        if !matches!(ty.inner(), Ty::Shape(_) | Ty::Iface(_) | Ty::Class(_)) {
            return Ok(fallback);
        }
        let Some(member_ty) = self.a.data_member(ty.inner(), key) else {
            return Ok(fallback);
        };
        if matches!(member_ty.inner(), Ty::Undef | Ty::Null | Ty::Void) {
            return Ok(fallback);
        }
        if !ty.is_opt() && !member_ty.is_opt() {
            let (rv, got, r) = self.member_value(value, ty.inner(), key, &member_ty)?;
            let (rv, _, _) = self.convert(rv, got, r, &Ty::Num, Repr::F64);
            return Ok(self.materialise(rv, Ty::Num, Repr::F64));
        }
        let out = self.temp(Ty::Num, Repr::F64);
        let (missing, join) = (self.fresh(), self.fresh());
        let mut here = value.clone();
        if ty.is_opt() {
            let absent = self.is_nullish(value.clone(), &ty);
            let present = self.fresh();
            self.terminate(Term::If { cond: absent, then: missing, else_: present });
            self.start(present);
            let (rv, got, r) =
                self.convert(RValue::Use(value), ty.clone(), Repr::F64, ty.inner(), Repr::F64);
            here = self.into_temp(rv, got, r);
        }
        let (rv, got, r) = self.member_value(here, ty.inner(), key, &member_ty)?;
        let read = self.into_temp(rv, got.clone(), r);
        if got.is_opt() {
            let absent = self.is_nullish(read.clone(), &got);
            let present = self.fresh();
            self.terminate(Term::If { cond: absent, then: missing, else_: present });
            self.start(present);
        }
        let (rv, _, _) = self.convert(RValue::Use(read), got, r, &Ty::Num, Repr::F64);
        self.emit(StmtKind::Assign(Place::Local(out), rv));
        self.terminate(Term::Goto(join));
        self.start(missing);
        self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(fallback)));
        self.terminate(Term::Goto(join));
        self.start(join);
        Ok(Operand::Copy(Place::Local(out)))
    }


    /// A numeric option of an options argument.
    ///
    /// The value is an ordinary expression rather than a literal, which is
    /// where this differs from `literal_flag`: a boolean there decides which
    /// helper is called and so has to be known, and a length here is only an
    /// argument.
    pub(in crate::build) fn option_num(
        &mut self,
        arg: Option<&'a Expression<'a>>,
        key: &str,
        span: Span,
    ) -> R<Option<Operand>> {
        self.option_as(arg, key, &Ty::Num, Repr::F64, span)
    }

    /// One option of an options argument, as whatever type the member wants
    /// it at.
    ///
    /// The value is an expression rather than a literal, which is the
    /// difference from `literal_flag` and `literal_str`: those pick between
    /// behaviours the compiler emits and so have to be known here, and this is
    /// carried into the call as it stands.
    ///
    /// This and the five beside it are `build/options.rs` asked through the
    /// call expression, for a lowering written against one: the options are
    /// written out, or held in a name.
    pub(in crate::build) fn option_as(
        &mut self,
        arg: Option<&'a Expression<'a>>,
        key: &str,
        want: &Ty,
        repr: Repr,
        span: Span,
    ) -> R<Option<Operand>> {
        let o = self.options_of(arg, || format!(", as `{{ {key}: … }}`"), span)?;
        self.option_value(&o, key, Some((want, repr)))
    }

    /// A string option that selects behaviour rather than being carried into
    /// it, so it is known while compiling: an alphabet computed at run time
    /// would be a second implementation of every codec it names rather than
    /// an argument to one.
    pub(in crate::build) fn literal_str(
        &mut self,
        arg: Option<&'a Expression<'a>>,
        key: &str,
        span: Span,
    ) -> R<Option<String>> {
        let o = self.options_of(arg, || format!(", as `{{ {key}: \"...\" }}`"), span)?;
        self.text_known(&o, key)
    }

    /// A string option, or the null pointer where it is not there. The value
    /// may be any expression: what has to be known is the *name*, because a
    /// shape is interned per program and the runtime has never seen one.
    pub(in crate::build) fn literal_string(
        &mut self,
        arg: Option<&'a Expression<'a>>,
        key: &str,
        span: Span,
    ) -> R<Operand> {
        let o = self.options_of(arg, || format!(", as `{{ {key}: \"x\" }}`"), span)?;
        Ok(self.option_value(&o, key, None)?.unwrap_or(Operand::Const(Const::Undef)))
    }

    /// Every key an options object carries that this member does not take.
    ///
    /// A member declaring `_` has its options read here rather than by the
    /// checker, so this is where a name it does not know is refused. Saying
    /// which names there are is the difference between an error a reader can
    /// act on and one that restates the source.
    pub(in crate::build) fn reject_unknown_options(
        &mut self,
        e: &'a Expression<'a>,
        allowed: &[&str],
        what: &str,
        span: Span,
    ) -> R<()> {
        // The example is only written where there is one to write. A member
        // every one of whose options is refused has an empty list, and
        // indexing it here was a compiler panic rather than a message.
        let shown = || allowed.first().map_or(String::new(), |a| format!(", as `{{ {a}: true }}`"));
        let o = self.options_of(Some(e), shown, span)?;
        if let Some(written) = self.options_written(&o) {
            for p in &written.properties {
                let ObjectPropertyKind::ObjectProperty(p) = p else {
                    return err(self.file, span, format!("`{what}` options take no spread"));
                };
                if p.key.static_name().is_none() {
                    return err(self.file, span, format!("`{what}` options take a plain name"));
                }
            }
        }
        self.options_only(&o, allowed, what)
    }

    /// An options key whose value is whatever the program put there, boxed
    /// into the `unknown` that describes it.
    ///
    /// `CustomEvent`'s `detail` is the one, and node types it `any`. The box
    /// is what makes `unknown` honest rather than a hole: a program narrows it
    /// with `typeof` or `instanceof` before it reads anything.
    pub(in crate::build) fn described_option(
        &mut self,
        arg: Option<&'a Expression<'a>>,
        key: &str,
        span: Span,
    ) -> R<Operand> {
        let o = self.options_of(arg, || format!(", as `{{ {key}: x }}`"), span)?;
        let Some(written) = self.options_written(&o) else {
            let read = self.option_value(&o, key, Some((&Ty::Unknown, Repr::F64)))?;
            return Ok(read.unwrap_or(Operand::Const(Const::Undef)));
        };
        for p in &written.properties {
            let ObjectPropertyKind::ObjectProperty(p) = p else { continue };
            if p.key.static_name().is_none_or(|n| n != key) {
                continue;
            }
            let (rv, ty, repr) = self.expr(&p.value)?;
            let (rv, ty, repr) = self.convert(rv, ty, repr, &Ty::Unknown, Repr::F64);
            return Ok(self.materialise(rv, ty, repr));
        }
        Ok(Operand::Const(Const::Undef))
    }

    pub(in crate::build) fn literal_flag(
        &mut self,
        arg: Option<&'a Expression<'a>>,
        key: &str,
        span: Span,
    ) -> R<bool> {
        Ok(self.literal_flag_opt(arg, key, span)?.unwrap_or(false))
    }

    /// The same, telling a key that was written `false` from one that was not
    /// written at all. `cpSync`'s `force` defaults to true, so the two answers
    /// are not the same there.
    pub(in crate::build) fn literal_flag_opt(
        &mut self,
        arg: Option<&'a Expression<'a>>,
        key: &str,
        span: Span,
    ) -> R<Option<bool>> {
        let o = self.options_of(arg, || format!(", as `{{ {key}: true }}`"), span)?;
        self.flag_known(&o, key)
    }

    pub(in crate::build) fn lit(&mut self, l: crate::api::Lit) -> Const {
        match l {
            crate::api::Lit::Int(i) => Const::Int(i),
            crate::api::Lit::F64(f) => Const::F64(f.to_bits()),
            crate::api::Lit::Bool(b) => Const::Bool(b),
            crate::api::Lit::Str(s) => {
                let i = self.intern(s);
                Const::Str(i)
            }
            crate::api::Lit::Undef => Const::Undef,
        }
    }

    /// Reading a property off a module, such as `process.argv`.
    pub(in crate::build) fn module_property(
        &mut self,
        dep: Dep,
        name: &str,
        span: Span,
        node: NodeId,
    ) -> R<(RValue, Ty, Repr)> {
        let module = match dep {
            Dep::Builtin(m) if let Some(f) = crate::infer::overlay_member(self.a, self.file, m, name) => {
                return self.module_property(Dep::File(f), name, span, node);
            }
            Dep::Builtin(m) => m,
            Dep::AnyBuiltin => return err(self.file, span, "which of node's modules this is is decided as the program runs, so no member can be read through it"),
            Dep::Napi(_, dts) => {
                return self.module_property(Dep::File(dts), name, span, node);
            }
            // A memory or a global answers through a function of its own,
            // because both change: `memory.grow` replaces the buffer and the
            // module's own code writes a mutable global.
            Dep::Wasm(w) => {
                let inst = self.a.wasm[w as usize].clone();
                if inst.is_func(name) {
                    let key = crate::wasm::fn_key(w, name);
                    let Some(sig) = self.a.fns.get(&key).cloned() else {
                        return err(self.file, span, format!("`{name}` is not exported by {}", inst.path));
                    };
                    return Ok(self.fn_as_value(&key, &sig));
                }
                let (ty, repr, sym) = match inst.value_ty(name) {
                    Ok(v) => v,
                    Err(e) => return err(self.file, span, e),
                };
                let rv = RValue::Call { func: Callee::Static(sym), args: Vec::new() };
                return Ok((rv, ty, repr));
            }
            Dep::File(f) if let Some((module, member)) = crate::infer::builtin_export(self.a, f, name) => {
                return self.module_property(Dep::Builtin(module), &member, span, node);
            }
            Dep::File(f) => {
                // A generic function or generic alias instantiated for this
                // value site takes precedence over the erased module variable.
                if let Some(key) = self.a.fn_value.get(&(self.scope, node)).cloned()
                    && let Some(sig) = self.a.fns.get(&key).cloned()
                {
                    return Ok(self.fn_as_value(&key, &sig));
                }
                let e = self.a.exports[f as usize].get(name).cloned().unwrap_or_default();
                if let Some(sym) = e.var {
                    if let Some((g, ty, repr)) = self.globals.get(&sym).cloned() {
                        return Ok((RValue::Load(Place::Global(g)), ty, repr));
                    }
                    if let Some(&l) = self.vars.get(&sym) {
                        let ty = self.body.ty_of(l).clone();
                        let repr = self.body.repr_of(l);
                        let place = if self.body.locals[l as usize].boxed {
                            Place::Cell(l)
                        } else {
                            Place::Local(l)
                        };
                        return Ok((RValue::Use(Operand::Copy(place)), ty, repr));
                    }
                }
                if let Some(k) = e.func {
                    let sig = self.a.fns[&k].clone();
                    return Ok(self.fn_as_value(&k, &sig));
                }
                return err(
                    self.file,
                    span,
                    format!("`{name}` has to be imported by name to be used here"),
                );
            }
        };
        let Some(m) = crate::api::find(module, name) else {
            // A namespace inside the module, as `infer::decl::module_member_ty`
            // read it: a module of its own, held as a value.
            if let Some(ns) = crate::api::nested_surface(module, name) {
                return Ok(self.module_word(Dep::Builtin(ns)));
            }
            if module == "globalThis" {
                let rec = self.global_record(&Ty::Unknown)?;
                let key = Operand::Const(Const::Str(self.intern(name)));
                let ty = self.node_ty(node);
                let repr = self.node_repr(node);
                let rv = self.dict_get(rec, key, &Ty::Unknown, ty.clone(), repr);
                return Ok((rv, ty, repr));
            }
            return err(self.file, span, format!("`{module}.{name}` is not supported yet in the MIR builder"));
        };
        if m.has_value() { return self.api_as_value(m, span); }
        if !m.is_property
            && let Some(ns) = crate::api::nested_surface(module, name)
        {
            return Ok(self.module_word(Dep::Builtin(ns)));
        }
        // The one property whose type is the asking file's rather than the
        // table's, through the same helper the checker asks.
        let ret = crate::infer::port_property(self.a, self.file, module, name)
            .unwrap_or_else(|| {
                if m.ret_from.is_some() {
                    self.node_ty(node)
                } else {
                    (m.ret)(&Ty::Void)
                }
            });
        match m.lower {
            crate::api::Lower::Query(kind) => err(self.file, span, format!("{} requires a call", kind.name())),
            crate::api::Lower::Value(helper) => {
                let rv = self.rt_call(helper, vec![], ret.clone(), Repr::F64);
                Ok((rv, ret, Repr::F64))
            }
            // A property whose helper takes arguments, which until
            // `process.stdout` there were none of: the spec was matched
            // alongside `Value` and then thrown away, so the helper was called
            // with nothing and answered whatever was in the register.
            crate::api::Lower::Rt(helper, spec) => {
                let args = self.table_args(spec, &[], 0, None, None, span, (module, name), &ret)?;
                let rv = self.rt_call(helper, args, ret.clone(), Repr::F64);
                Ok((rv, ret, Repr::F64))
            }
            crate::api::Lower::CustomProp(f) => f(self, None, span),
            // Settled by the platform this is being compiled for, so the
            // read is the value. An integer literal keeps the integer
            // representation it was written with; everything else is what a
            // property read of that type already is.
            crate::api::Lower::Config(field) => {
                let l = self.graph.compilation.value(field);
                let repr = if matches!(l, crate::api::Lit::Int(_)) { Repr::Int } else { Repr::F64 };
                let c = self.lit(l);
                Ok((RValue::Use(Operand::Const(c)), ret, repr))
            }
            crate::api::Lower::Const(l) => {
                let repr =
                    if matches!(l, crate::api::Lit::Int(_)) { Repr::Int } else { Repr::F64 };
                let c = self.lit(l);
                Ok((RValue::Use(Operand::Const(c)), ret, repr))
            }
            l @ (crate::api::Lower::Todo | crate::api::Lower::Refused(_)) => {
                err(self.file, span, l.unbuilt(module, name).unwrap())
            }
            crate::api::Lower::Custom(_) | crate::api::Lower::Args(_) | crate::api::Lower::Intrinsic(_) => {
                err(self.file, span, format!("`{module}.{name}` is not supported yet in the MIR builder"))
            }
        }
    }

    /// The module an expression names, whether through a namespace import or
    /// the bare global.
    /// The other half of `infer::decl::dep_types`: an addon's surface is the
    /// declaration file beside it, so every question about what it exports
    /// goes there and only the emitter cares that an addon is behind it.
    pub(in crate::build) fn dep_types(&self, d: Dep) -> Dep {
        match d {
            Dep::Napi(_, dts) => Dep::File(dts),
            other => other,
        }
    }

    pub(in crate::build) fn module_of(&self, e: &'a Expression<'a>) -> Option<Dep> {
        // The other half of `infer::decl::module_of`: a module named where it
        // stands rather than through a binding.
        if let Some(spec) = crate::loader::module_specifier(crate::loader::see_parens(e)) {
            return self.graph.unit(self.file).dep(spec);
        }
        if let Some(m) = self.module_value(crate::loader::see_parens(e)) {
            return Some(m);
        }
        let Expression::Identifier(id) = crate::loader::see_parens(e) else { return None };
        match self.sym_of_ref(id) {
            Some(sym) => self.a.namespaces.get(&sym).copied(),
            // A global that is a class is a value, as the checker reads it.
            None if self.a.class_scope.get(self.file as usize)
                .is_some_and(|scope| scope.contains_key(id.name.as_str())) => None,
            None => if self.a.cjs_units.contains(&self.file)
                && matches!(id.name.as_str(), "module" | "exports")
            {
                None
            } else {
                crate::api::libs::global_name(id.name.as_str())
                    .and_then(|_| self.graph.unit(self.file).dep(&crate::api::global_library_key(&id.name)))
                    .or_else(|| crate::api::normalise(id.name.as_str()).map(Dep::Builtin))
                    .or_else(|| crate::infer::global_module(id.name.as_str()).map(Dep::Builtin))
            },
        }
    }

    /// A module held as a value, as `infer::decl::module_value` read it.
    pub(in crate::build) fn module_value(&self, e: &'a Expression<'a>) -> Option<Dep> {
        let module = |t: &Ty| match t {
            Ty::Module(m) => Some(*m),
            _ => None,
        };
        if let Some(t) = self.node_ty_opt(e.node_id()) {
            return module(&t);
        }
        match e {
            Expression::Identifier(id) => module(&self.var_ty(self.sym_of_ref(id)?)),
            Expression::StaticMemberExpression(m) => {
                let prop = m.property.name.as_str();
                let Expression::Identifier(o) = crate::loader::see_parens(&m.object) else { return None };
                let Some(s) = self.sym_of_ref(o) else {
                    return (o.name == "globalThis").then(|| crate::infer::global_module(prop)).flatten().map(Dep::Builtin);
                };
                let field = match self.var_ty(s).inner() {
                    Ty::Shape(i) | Ty::Iface(i) => self.a.shapes[*i as usize].field(prop).map(|(_, f)| f.ty.clone()),
                    other => self.a.data_member(other, prop),
                };
                module(&field?)
            }
            Expression::CallExpression(c) => self.builtin_module_call(c),
            Expression::ChainExpression(ch) => match &ch.expression {
                ChainElement::CallExpression(c) => self.builtin_module_call(c),
                _ => None,
            },
            _ => None,
        }
    }

    fn builtin_module_call(&self, c: &'a CallExpression<'a>) -> Option<Dep> {
        let Expression::StaticMemberExpression(m) = c.callee.without_parentheses() else { return None };
        if m.property.name != "getBuiltinModule" || self.module_value(&m.object) != Some(Dep::Builtin("process")) {
            return None;
        }
        let Some(Expression::StringLiteral(spec)) = c.arguments.first().and_then(|a| a.as_expression()) else {
            return None;
        };
        let spec = spec.value.as_str();
        self.graph
            .unit(self.file)
            .dep(spec)
            .filter(|d| matches!(d, Dep::File(_) | Dep::Builtin(_)))
            .or_else(|| crate::api::normalise_specifier(spec).map(Dep::Builtin))
    }

    /// The surface a chain of names reaches, as `infer` resolved the same
    /// chain. `src/infer/decl.rs::namespace_of` is the other half; the two
    /// walk the same table, so a nested namespace the checker accepted is one
    /// this finds.
    /// The surface an expression names, module or namespace inside one.
    /// `src/infer/decl.rs::surface_target` is the half that decided this.
    pub(in crate::build) fn surface_target(&self, e: &'a Expression<'a>) -> Option<&'static str> {
        let e = crate::loader::see_asserted(e);
        match self.module_of(e) {
            Some(Dep::Builtin(m)) => Some(m),
            Some(_) => None,
            None => self.namespace_of(e),
        }
    }

    pub(in crate::build) fn global_name(&self, e: &'a Expression<'a>) -> Option<String> {
        self.a.global_name(e, |id| self.sym_of_ref(id))
    }

    pub(in crate::build) fn prototype_surface_of(&self, e: &'a Expression<'a>) -> Option<&'static str> {
        let Expression::StaticMemberExpression(m) = e.without_parentheses() else { return None };
        if m.property.name != "prototype" {
            return None;
        }
        let Expression::Identifier(id) = m.object.without_parentheses() else { return None };
        if self.sym_of_ref(id).is_some() {
            return None;
        }
        crate::api::surface_name(&format!("{}.prototype", id.name))
    }

    pub(in crate::build) fn namespace_of(&self, e: &'a Expression<'a>) -> Option<&'static str> {
        if let Some(path) = self.graph.evaluator(self.file).path(e) {
            if path == "Ferrits" { return Some("Ferrits"); }
            if path.starts_with("ferrits:build") {
                return crate::api::surface_name(&path);
            }
        }
        if let Some(surface) = Analysis::global_surface(e, |root| self.sym_of_ref(root).is_none()) { return Some(surface); }
        if let Some(Dep::Builtin(m)) = self.module_of(e) {
            return Some(m);
        }
        // The same base case `src/infer/decl.rs::namespace_of` takes, and it
        // has to be the same one: the two walk one table and a chain the
        // checker accepted has to be a chain this finds. `Temporal` is a
        // global namespace rather than a module, so without this the checker
        // named the member and the builder answered that `Temporal` is not
        // supported, which is the disagreement the pairing exists to prevent.
        if let Expression::Identifier(id) = e {
            let shadowed = self.sym_of_ref(id).is_some_and(|s| {
                self.a.var_ty.contains_key(&s) || self.fn_key(id.name.as_str()).is_some()
            }) || self.class_value(e).is_some()
                || self.enum_value(e).is_some();
            // And the same exception: a global whose surface is a `lib/`
            // module is that module, whatever the table still names under it.
            if !shadowed && self.namespace_file(id).is_none()
                && let Some(ns) = crate::api::namespace_root(id.name.as_str())
            {
                return Some(ns);
            }
        }
        let Expression::StaticMemberExpression(m) = e else { return None };
        // The same split the checker makes: the library for what it exports,
        // the table for what it has not reached.
        if let Expression::Identifier(ns) = &m.object {
            if let Some(f) = self.namespace_file(ns) {
                if self.a.exports[f as usize].contains_key(m.property.name.as_str()) {
                    return None;
                }
                return crate::api::surface_name(&format!("{}.{}", ns.name, m.property.name));
            }
            // `Intl.NumberFormat`, a surface in its own right and a namespace
            // holding others. `prototype` is left out for the reason the
            // checker's copy gives.
            if m.property.name != "prototype" {
                let dotted = format!("{}.{}", ns.name, m.property.name);
                if let Some(found) = crate::api::surface_name(&dotted) {
                    return Some(found);
                }
            }
        }
        let base = self.namespace_of(&m.object)?;
        crate::api::nested_surface(base, m.property.name.as_str())
    }


    /// `Math` maps onto LLVM intrinsics, which fold at compile time for
    /// constant arguments and become a single instruction otherwise.
    /// A static surface, from the table rather than from a list beside it.
    ///
    /// `Math` used to be two lists that disagreed: `log10` was declared as an
    /// intrinsic here and refused by the checker, and `sign` was the other way
    /// round. What a member lowers to is one line in `src/api/` now, and a
    /// surface joins this by being declared rather than by growing a case.
    fn static_table_call(
        &mut self,
        c: &'a CallExpression<'a>,
        surface: &str,
        prop: &str,
        ty: Ty,
        repr: Repr,
    ) -> R<(RValue, Ty, Repr)> {
        let Some(m) = crate::api::find(surface, prop) else {
            return err(self.file, c.span, format!("`{surface}.{prop}` is not supported"));
        };
        let sig = self.api_signature(m, &Ty::Void, c.span)?;
        // A variadic member repeats its last parameter; a fixed one takes what
        // the table says, which for `sumPrecise` is an array.
        let last = sig.params.last().cloned().unwrap_or(Ty::Num);
        let params: Vec<Ty> = if m.is_variadic {
            vec![last; c.arguments.len()]
        } else {
            sig.params.clone()
        };
        let given = c.arguments.len();

        // A `Custom` lowering evaluates what it needs, in the order its own
        // control flow wants it, so nothing is evaluated for it here: doing
        // both ran every argument twice.
        if let crate::api::Lower::Custom(f) = m.lower {
            return f(
                self,
                crate::build::lower::Cx {
                    member: m,
                    call: c,
                    recv: None,
                    recv_ty: Ty::Void,
                    recv_repr: Repr::F64,
                    ty,
                    repr,
                    span: c.span,
                    visible: None,
                },
            );
        }
        if let crate::api::Lower::Args(f) = m.lower {
            return f(
                self,
                crate::build::lower::Args {
                    member: m,
                    passed: Self::written_args(c, None),
                    recv: None,
                    recv_ty: Ty::Void,
                    ty,
                    repr,
                    span: c.span,
                },
            );
        }

        let reprs = vec![Repr::F64; params.len()];
        let (args, rest) = self.table_supplied(m, c, &params, &reprs)?;
        match m.lower {
            crate::api::Lower::Query(kind) => {
                let value = self.graph.compilation.query(kind, &self.graph.units[self.file as usize].path, c).map_err(|msg| crate::infer::Error::new(self.file, c.span, msg))?;
                Ok((RValue::Use(Operand::Const(Const::Bool(value))), Ty::Bool, Repr::F64))
            }
            crate::api::Lower::Intrinsic(name) => Ok(self.convert(
                RValue::Call {
                    func: Callee::Intrinsic(format!("llvm.{name}.f64"), "double"),
                    args,
                },
                Ty::Num,
                Repr::F64,
                &ty,
                repr,
            )),
            crate::api::Lower::Rt(name, spec) => {
                let Some(rt) = crate::rt::find(name) else {
                    return err(self.file, c.span, format!("the runtime has no `{name}`"));
                };
                let what = (surface, prop);
                // The `from` rule's answer, as `module_call` reads it: the
                // line declares `_`, and a namespace imported by name reaches
                // its members here, `import { posix } from "node:path"` and
                // then `posix.parse(p)`, which built the record as a `void`.
                let ret = if m.ret_from.is_some() { ty.clone() } else { sig.ret };
                let mut args =
                    self.table_args(spec, &args, given, None, None, c.span, what, &ret)?;
                with_rest(spec, &mut args, rest);
                let rv = self.rt_call(rt.name, args, ret.clone(), Repr::F64);
                Ok(self.convert(rv, ret, Repr::F64, &ty, repr))
            }
            crate::api::Lower::Custom(_)
            | crate::api::Lower::Args(_)
            | crate::api::Lower::Value(_)
            | crate::api::Lower::Config(_)
            | crate::api::Lower::Const(_)
            | crate::api::Lower::CustomProp(_)
            | crate::api::Lower::Todo
            | crate::api::Lower::Refused(_) => err(
                self.file,
                c.span,
                m.lower
                    .unbuilt(surface, prop)
                    .unwrap_or_else(|| format!("`{surface}.{prop}` is declared and not built yet")),
            ),
        }
    }


    fn method_call(
        &mut self,
        c: &'a CallExpression<'a>,
        m: &'a StaticMemberExpression<'a>,
        ty: Ty,
        repr: Repr,
    ) -> R<(RValue, Ty, Repr)> {
        let prop = m.property.name.as_str().to_string();
        // A chain of adapters is one loop, not one per link, when nothing can
        // observe the arrays in between. This has to be decided before the
        // receiver is lowered, because lowering it is what emits the first
        // loop.
        if let Some(plan) = self.fusable(c, m) {
            return self.fused_chain(plan, ty, repr, m.span);
        }
        // And a digest written as one chain is one call, for the same reason:
        // lowering the receiver is what allocates the context the reduction
        // exists to avoid.
        if let Some(r) = self.one_shot_digest(c, m, m.span)? {
            return Ok(r);
        }
        // The call is on what the asserted value holds, a member at a time.
        if self.a.asserted_receivers.contains(&c.node_id())
            && let Expression::TSAsExpression(a) = m.object.without_parentheses()
        {
            let (rv, t, r) = self.expr(&a.expression)?;
            let recv = self.materialise(rv, t.clone(), r);
            return self.method_on((recv, t, r), &prop, c, ty, repr, m.span);
        }
        let (orv, ot, or_) = self.expr(&m.object)?;
        if let Some(array) = crate::api::inherited_receiver(&ot, &prop) {
            let (rv, at, ar) = self.convert(orv, ot, or_, &array, Repr::F64);
            let recv = self.materialise(rv, at, ar);
            return self.method_on((recv, array, ar), &prop, c, ty, repr, m.span);
        }
        if let Some(array) = self.a.tuple_receivers.get(&c.node_id()).cloned() {
            self.tuple_callback_array(&prop, c, m.span)?;
            let (rv, at, ar) = self.convert(orv, ot, or_, &array, Repr::F64);
            let recv = self.materialise(rv, at, ar);
            return self.method_on((recv, array, ar), &prop, c, ty, repr, m.span);
        }
        let recv = self.materialise(orv, ot.clone(), or_);
        self.method_on((recv, ot, or_), &prop, c, ty, repr, m.span)
    }

    /// A tuple's method runs on a copy, so a callback that takes the array
    /// itself would be handed the copy: `arr === t` false and a write through
    /// `arr` lost, where node hands it the tuple.
    fn tuple_callback_array(&self, prop: &str, c: &'a CallExpression<'a>, span: Span) -> R<()> {
        let at = match prop {
            "reduce" | "reduceRight" => 3,
            "map" | "forEach" | "filter" | "some" | "every" | "find" | "findIndex" | "findLast"
            | "findLastIndex" | "flatMap" => 2,
            _ => return Ok(()),
        };
        let Some(cb) = c.arguments.first().and_then(|a| a.as_expression()) else { return Ok(()) };
        // A literal's type carries the hint's parameters, so what it declared
        // is read off the source.
        let takes = match cb.without_parentheses() {
            Expression::ArrowFunctionExpression(f) => f.params.items.len() > at || f.params.rest.is_some(),
            Expression::FunctionExpression(f) => f.params.items.len() > at || f.params.rest.is_some(),
            _ => matches!(self.node_ty(cb.node_id()).inner(), Ty::Fn(f) if f.params.len() > at || f.rest),
        };
        if takes {
            return err(
                self.file,
                span,
                format!("a `{prop}` callback over a tuple taking the array itself is not supported: the tuple's positions are copied into an array for the call, so that parameter would be the copy and not the tuple"),
            );
        }
        Ok(())
    }


    /// A method that writes its receiver, called on a type the program
    /// publishes: node's frozen array refuses the write the method would make
    /// first, and a published table or set refuses every one.
    fn publish_guard_mutator(&mut self, recv: Operand, base: &Ty, prop: &str) {
        let (helper, message): (&'static str, Option<&str>) = match (base.inner(), prop) {
            (Ty::Array(_), "push" | "unshift") => ("ts_publish_guard_grow", None),
            (Ty::Array(_), "pop") => ("ts_publish_guard_shrink", None),
            (Ty::Array(_), "shift" | "splice" | "sort" | "reverse" | "fill" | "copyWithin") => (
                "ts_publish_guard_head",
                Some("Cannot assign to read only property '0' of object '[object Array]'"),
            ),
            (Ty::Map(..) | Ty::Dict(_), "set" | "delete" | "clear") => ("ts_publish_guard_head", Some("Cannot modify a published Map")),
            (Ty::Set(_), "add" | "delete" | "clear") => ("ts_publish_guard_head", Some("Cannot modify a published Set")),
            _ => return,
        };
        let mut args = vec![recv];
        if let Some(m) = message {
            args.push(Operand::Const(Const::Str(self.intern(m))));
        }
        let rv = self.call_with(Callee::Runtime(helper), args, Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(rv));
        self.used_rt.insert(helper);
    }

    /// Shared `Function.prototype.bind` thunk for boxed `any` functions.
    fn any_bind_thunk(&mut self, has_this: bool, has_prefix: bool, partial: usize) -> (String, u32) {
        let key = (has_this, has_prefix, partial);
        if let Some(found) = self.any_bind_thunks.get(&key) {
            return found.clone();
        }
        let f_ty = Ty::Fn(Arc::new(crate::ty::FnTy::any_fn_with_this()));
        let arr_ty = Ty::Array(Arc::new(Ty::Unknown));
        let mut slots = vec![
            crate::mir::EnvSlot { ll: "ptr", ty: f_ty.clone(), cell: false },
            crate::mir::EnvSlot { ll: "ptr", ty: Ty::Unknown, cell: false },
        ];
        if has_prefix {
            slots.push(crate::mir::EnvSlot { ll: "ptr", ty: arr_ty.clone(), cell: false });
        }
        let env_shape = self.envs.len() as u32;
        self.envs.push(slots);
        let func = format!(
            "ts.bind.any.{}.{}.{}",
            usize::from(has_this),
            usize::from(has_prefix),
            partial
        );
        self.any_bind_thunks.insert(key, (func.clone(), env_shape));
        self.record_fn_meta(&func, "", partial as u32, crate::build::FnKind::Bound, None);
        let mut out_sig = crate::ty::FnTy::any_fn();
        if !has_this {
            out_sig.this_param = None;
        }
        let saved = self.swap_out();
        let (env, _caller_this, taken, count) = self.start_adapter_body_with(
            &func,
            &out_sig,
            Ty::Undef,
            Some(env_shape),
            out_sig.this_param.as_deref().cloned(),
        );
        self.body.small = true;
        let callee = self.into_temp(
            RValue::Load(Place::Field { base: env, index: 0, owner: FieldOwner::Env(env_shape) }),
            f_ty,
            Repr::F64,
        );
        let this_arg = self.into_temp(
            RValue::Load(Place::Field { base: env, index: 1, owner: FieldOwner::Env(env_shape) }),
            Ty::Unknown,
            Repr::F64,
        );
        let call_args_arr = Operand::Copy(Place::Local(taken[0]));
        let call_count = Operand::Copy(Place::Local(count));
        let (final_args, final_count) = if has_prefix {
            let prefix = self.into_temp(
                RValue::Load(Place::Field { base: env, index: 2, owner: FieldOwner::Env(env_shape) }),
                arr_ty.clone(),
                Repr::F64,
            );
            let merged = self.rt_call("ts_array_concat", vec![prefix.clone(), call_args_arr], arr_ty.clone(), Repr::F64);
            let merged = self.into_temp(merged, arr_ty, Repr::F64);
            let prefix_len = self.into_temp(RValue::Len(prefix), Ty::Num, Repr::Int);
            let total = self.into_temp(RValue::Binary(BinOp::Add, prefix_len, call_count), Ty::Num, Repr::Int);
            (vec![this_arg, merged], total)
        } else {
            (vec![this_arg, call_args_arr], call_count)
        };
        let rv = self.closure_call_n(Callee::Closure(callee), final_args, final_count, Ty::Unknown, Repr::F64);
        let body = self.finish_adapter_body(rv, Ty::Unknown, Repr::F64, &Ty::Unknown);
        self.swap_in(saved);
        self.extra.push(body);
        (func, env_shape)
    }

    /// Guard against calling a method on `undefined` or `null`, throwing
    /// Node's `TypeError` before any arguments are evaluated.
    fn emit_nullish_method_guard(&mut self, recv: &Operand, of: &Ty, key: &Operand) {
        let undef = self.is_undefined(recv.clone(), of);
        let nullish = self.is_nullish(recv.clone(), of);
        let (absent, present, null_blk, nonnull) = (self.fresh(), self.fresh(), self.fresh(), self.fresh());
        self.terminate(Term::If { cond: undef, then: absent, else_: present });
        self.start(absent);
        let call = self.rt_call("ts_null_read", vec![Operand::Const(Const::Int(0)), key.clone()], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(call));
        self.terminate(Term::Unreachable);
        self.start(present);
        self.terminate(Term::If { cond: nullish, then: null_blk, else_: nonnull });
        self.start(null_blk);
        let call = self.rt_call("ts_null_read", vec![Operand::Const(Const::Int(1)), key.clone()], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(call));
        self.terminate(Term::Unreachable);
        self.start(nonnull);
    }

    /// Evaluate `c.arguments` once in source order into `(packed_args: unknown[], count)`.
    fn pack_unknown_args(&mut self, c: &'a CallExpression<'a>) -> R<(Operand, Operand)> {
        if c.arguments.len() == 1
            && let Argument::SpreadElement(s) = &c.arguments[0]
            && !self.a.array_views.contains(&s.argument.node_id())
            && self.node_ty_opt(s.argument.node_id()).is_some_and(|t| {
                !t.is_opt() && matches!(t, Ty::Array(elem) if matches!(elem.as_ref(), Ty::Unknown | Ty::Any))
            })
        {
            let (arg_rv, arg_ty, arg_repr) = self.expr(&s.argument)?;
            let arg_op = self.materialise(arg_rv, arg_ty.clone(), arg_repr);
            let arr_ty = Ty::Array(Arc::new(Ty::Unknown));
            if !arg_ty.is_opt()
                && matches!(arg_ty, Ty::Array(ref elem) if matches!(**elem, Ty::Unknown | Ty::Any))
            {
                let (crv, ct, cr) = self.convert(RValue::Use(arg_op), arg_ty, arg_repr, &arr_ty, Repr::F64);
                let arr = self.materialise(crv, ct, cr);
                let lent = self.rt_call("ts_array_lend", vec![arr], arr_ty.clone(), Repr::F64);
                let lent = self.into_temp(lent, arr_ty, Repr::F64);
                let count = self.into_temp(RValue::Len(lent.clone()), Ty::Num, Repr::Int);
                return Ok((lent, count));
            }
            let (crv, ct, cr) = self.convert(RValue::Use(arg_op), arg_ty, arg_repr, &arr_ty, Repr::F64);
            let arr = self.materialise(crv, ct, cr);
            let count = self.into_temp(RValue::Len(arr.clone()), Ty::Num, Repr::Int);
            return Ok((arr, count));
        }
        let f = crate::ty::FnTy::any_fn();
        if c.arguments.iter().any(|a| matches!(a, Argument::SpreadElement(_))) {
            let (args, count) = self.closure_args(c, &f)?;
            let rest_idx = usize::from(f.this_param.is_some());
            let arr = args.into_iter().nth(rest_idx).unwrap_or_else(|| {
                self.into_temp(
                    RValue::Array { elem: Ty::Unknown, elem_repr: Repr::F64, items: Vec::new(), on_stack: false },
                    Ty::Array(Arc::new(Ty::Unknown)),
                    Repr::F64,
                )
            });
            return Ok((arr, count));
        }
        let mut vals = Vec::with_capacity(c.arguments.len());
        for arg in &c.arguments {
            if let Some(e) = arg.as_expression() {
                if let Some((op, t, r)) = self.pre_eval_args.get(&e.node_id()).cloned() {
                    let (arv, at, ar) = self.convert(RValue::Use(op), t, r, &Ty::Unknown, Repr::F64);
                    vals.push(self.materialise(arv, at, ar));
                } else {
                    let (arv, at, ar) = self.expr_as(e, &Ty::Unknown, Repr::F64)?;
                    vals.push(self.materialise(arv, at, ar));
                }
            }
        }
        let count = Operand::Const(Const::Int(vals.len() as i64));
        let arr = self.into_temp(
            RValue::Array { elem: Ty::Unknown, elem_repr: Repr::F64, items: vals, on_stack: false },
            Ty::Array(Arc::new(Ty::Unknown)),
            Repr::F64,
        );
        Ok((arr, count))
    }

    /// Whether an argument expression can be safely pre-evaluated once before a
    /// multi-arm `described_call` dispatch without altering contextual typing.
    fn can_pre_eval_arg(&self, e: &'a Expression<'a>) -> bool {
        let inner = e.without_parentheses();
        if self.a.array_views.contains(&e.node_id()) || self.a.array_views.contains(&inner.node_id()) {
            return false;
        }
        if matches!(
            inner,
            Expression::ArrowFunctionExpression(_)
                | Expression::FunctionExpression(_)
                | Expression::RegExpLiteral(_)
        ) {
            return false;
        }
        if matches!(
            inner,
            Expression::CallExpression(call)
                if matches!(&call.callee, Expression::StaticMemberExpression(m) if m.property.name == "parse")
        ) {
            return false;
        }
        if !self.a.asserted_views.is_empty() {
            let obj = match inner {
                Expression::StaticMemberExpression(m) if !m.optional => Some(&m.object),
                Expression::ComputedMemberExpression(m) if !m.optional => Some(&m.object),
                _ => None,
            };
            if let Some(obj) = obj
                && matches!(
                    self.node_ty_opt(obj.node_id()),
                    Some(Ty::Iface(view)) if self.a.asserted_views.iter().any(|(_, made)| *made == view)
                )
            {
                return false;
            }
        }
        true
    }

    /// Whether lowering `method_on` for `holder` and `prop` reads arguments
    /// strictly through `call.rs` (`args_as`, `lower_arguments`, or `Lower::Args`),
    /// so pre-evaluated arguments in `self.pre_eval_args` are never re-evaluated.
    fn described_arm_uses_call_args(&self, holder: &Ty, prop: &str, c: &'a CallExpression<'a>) -> bool {
        let base = crate::infer::Infer::member_receiver(self.a, holder.inner().widen_lits(), prop);
        if self.a.publish_guarded(&base) {
            return false;
        }
        if self.a.ext_at(self.scope, c.node_id()).is_some() || self.a.extension(&base, prop).is_some() {
            return false;
        }
        if matches!(base, Ty::RegExp | Ty::Str | Ty::StrLit(_) | Ty::StrSet(_))
            && matches!(prop, "match" | "matchAll" | "replace" | "replaceAll" | "search" | "split" | "test" | "exec")
        {
            return false;
        }
        if let Some(m) = crate::api::method(&base, prop) {
            return matches!(m.lower, crate::api::Lower::Rt { .. } | crate::api::Lower::Args(_));
        }
        if let Ty::Class(cls) = &base {
            return !self.a.generic_overrides.contains_key(&(self.scope, c.node_id()))
                && self.a.receiver_field(cls, prop).is_none()
                && self.a.classes.get(cls).is_some_and(|ci| {
                    ci.methods.contains_key(prop) && ci.field(prop).is_none()
                });
        }
        false
    }

    /// A method of whatever an `unknown` holds: the box's id compared against
    /// each type the program boxes that has it, and the call that type makes.
    /// A box holding anything else is node's `TypeError` for the call.
    fn described_call(
        &mut self,
        (recv, of): (Operand, &Ty),
        prop: &str,
        c: &'a CallExpression<'a>,
        results: Vec<crate::infer::DescribedArm>,
        ty: Ty,
        repr: Repr,
    ) -> R<(RValue, Ty, Repr)> {
        let out = self.temp(ty.clone(), repr);
        let join = self.fresh();
        let tag = self.desc_tag(of);
        let mut results = results;
        // Fast outlined dispatch for `unknown.call(thisArg, ...args)`,
        // `unknown.apply(thisArg, args)`, and `unknown.bind(thisArg, ...args)`
        // when many `Ty::Fn` signatures are boxed: instead of inlining every
        // signature's lowering at every call site (which explodes EventEmitter.emit
        // and ts.syncResource to millions of blocks), route all `Ty::Fn` holders
        // through one shared cached `unbox_function` helper targeting
        // `(this: unknown, ...unknown[]) => unknown`.
        let bind_target: Option<Arc<crate::ty::FnTy>> = if prop == "bind" {
            let is_any_variadic = |s: &crate::ty::FnTy| {
                s.rest
                    && s.params.len() == 1
                    && matches!(s.params[0].inner(), Ty::Array(e) if matches!(**e, Ty::Unknown | Ty::Any))
                    && matches!(s.ret.inner(), Ty::Unknown | Ty::Any)
                    && s.this_param.as_deref().is_none_or(|tp| matches!(tp, Ty::Unknown | Ty::Any))
            };
            if let Ty::Fn(sig) = ty.inner()
                && is_any_variadic(sig)
            {
                Some(Arc::clone(sig))
            } else if matches!(ty.inner(), Ty::Unknown | Ty::Any | Ty::Void) {
                let any_fn_ty = Ty::Fn(Arc::new(crate::ty::FnTy::any_fn()));
                if self.a.described.contains(&any_fn_ty) {
                    Some(Arc::new(crate::ty::FnTy::any_fn()))
                } else {
                    self.a.described.iter().find_map(|t| match t {
                        Ty::Fn(s) if is_any_variadic(s) => Some(Arc::clone(s)),
                        _ => None,
                    })
                }
            } else {
                None
            }
        } else {
            None
        };
        if (matches!(prop, "call" | "apply") || bind_target.is_some())
            && matches!(of.inner(), Ty::Unknown | Ty::Any)
            && results.iter().filter(|(h, _)| matches!(h, Ty::Fn(_))).count() > 2
        {
            results.retain(|(h, _)| !matches!(h, Ty::Fn(_)));
            let is_fn = self.into_temp(
                RValue::DescIs { value: recv.clone(), ask: crate::mir::DescAsk::Word("function"), tag },
                Ty::Bool,
                Repr::Int,
            );
            let (yes_fn, not_fn) = (self.fresh(), self.fresh());
            self.terminate(Term::If { cond: is_fn, then: yes_fn, else_: not_fn });
            self.start(yes_fn);
            if prop == "call"
                && !c.arguments.iter().any(|a| matches!(a, Argument::SpreadElement(_)))
                && c.arguments.len() <= 6
            {
                let n_pos = c.arguments.len().saturating_sub(1);
                let impure_all = self.rest_impure(c.arguments.iter().map(|a| a.as_expression()));
                let fn_val = self.snapshot(recv.clone(), of, Repr::F64, impure_all);
                let this_arg = match c.arguments.first().and_then(|a| a.as_expression()) {
                    Some(e) => {
                        let (trv, tt, tr) = self.expr_as(e, &Ty::Unknown, Repr::F64)?;
                        let val = self.materialise(trv, tt, tr);
                        let later = self.rest_impure(c.arguments[1..].iter().map(|a| a.as_expression()));
                        self.snapshot(val, &Ty::Unknown, Repr::F64, later)
                    }
                    None => {
                        let (trv, tt, tr) = self.convert(
                            RValue::Use(Operand::Const(Const::Undef)),
                            Ty::Undef,
                            Repr::F64,
                            &Ty::Unknown,
                            Repr::F64,
                        );
                        self.materialise(trv, tt, tr)
                    }
                };
                let mut call_args = Vec::with_capacity(2 + n_pos);
                call_args.push(fn_val);
                call_args.push(this_arg);
                for (i, arg) in c.arguments.iter().skip(1).enumerate() {
                    if let Some(e) = arg.as_expression() {
                        let (arv, at, ar) = self.expr_as(e, &Ty::Unknown, Repr::F64)?;
                        let val = self.materialise(arv, at, ar);
                        let later = self.rest_impure(c.arguments[i + 2..].iter().map(|a| a.as_expression()));
                        call_args.push(self.snapshot(val, &Ty::Unknown, Repr::F64, later));
                    }
                }
                let helper = self.unknown_fn_caller(n_pos)?;
                let rv = self.user_call(helper, call_args, Ty::Unknown, Repr::F64);
                let (rv, _, _) = if matches!(ty.inner(), Ty::Unknown | Ty::Any | Ty::Void) {
                    self.convert(rv, Ty::Unknown, Repr::F64, &ty, repr)
                } else {
                    let res = self.materialise(rv, Ty::Unknown, Repr::F64);
                    let (nv, nt, nr) = self.checked_narrow(RValue::Use(res), Ty::Unknown, Repr::F64, &ty)?;
                    self.convert(nv, nt, nr, &ty, repr)
                };
                self.emit(StmtKind::Assign(Place::Local(out), rv));
                self.terminate(Term::Goto(join));
                self.start(not_fn);
            } else {
            let f = Arc::new(crate::ty::FnTy::any_fn_with_this());
            let (fn_rv, fn_t, fn_r) = self.unbox_function(recv.clone(), of, &f, Repr::F64);
            let held = self.materialise(fn_rv, fn_t.clone(), fn_r);
            let impure = self.rest_impure(c.arguments.iter().map(|a| a.as_expression()));
            let held = self.snapshot(held, &fn_t, fn_r, impure);
            let this_arg = match c.arguments.first().and_then(|a| a.as_expression()) {
                Some(e) => {
                    let (trv, tt, tr) = self.expr_as(e, &Ty::Unknown, Repr::F64)?;
                    self.materialise(trv, tt, tr)
                }
                None => {
                    let (trv, tt, tr) = self.convert(RValue::Use(Operand::Const(Const::Undef)), Ty::Undef, Repr::F64, &Ty::Unknown, Repr::F64);
                    self.materialise(trv, tt, tr)
                }
            };
            if let Some(out_sig) = bind_target {
                let has_prefix = c.arguments.len() > 1;
                let partial = c.arguments.len().saturating_sub(1);
                let mut env = vec![held, this_arg];
                if has_prefix {
                    let reprs = vec![Repr::F64; f.params.len()];
                    let packed = self.lower_arguments(&c.arguments[1..], c.span, &f.params, &reprs, true)?;
                    let prefix = packed.values.into_iter().next().unwrap_or_else(|| {
                        self.into_temp(
                            RValue::Array { elem: Ty::Unknown, elem_repr: Repr::F64, items: Vec::new(), on_stack: false },
                            Ty::Array(Arc::new(Ty::Unknown)),
                            Repr::F64,
                        )
                    });
                    env.push(prefix);
                }
                let (func, env_shape) = self.any_bind_thunk(out_sig.this_param.is_some(), has_prefix, partial);
                let closure = RValue::Closure {
                    func,
                    env,
                    env_shape,
                    kind: ClosureKind::Fresh,
                    function_kind: crate::ty::FunctionKind::NonConstructor,
                };
                let closure_ty = Ty::Fn(out_sig);
                let (rv, _, _) = self.convert(closure, closure_ty, Repr::F64, &ty, repr);
                self.emit(StmtKind::Assign(Place::Local(out), rv));
                self.terminate(Term::Goto(join));
                self.start(not_fn);
            } else {
                let (args, count) = if prop == "call" {
                    let reprs = vec![Repr::F64; f.params.len()];
                    let packed = self.lower_arguments(&c.arguments[1.min(c.arguments.len())..], c.span, &f.params, &reprs, true)?;
                    let mut args = packed.values;
                    self.pad_closure_args(&mut args, &f.params);
                    args.insert(0, this_arg);
                    (args, packed.count)
                } else {
                    let arr_ty = Ty::Array(Arc::new(Ty::Unknown));
                    let (arr_op, count) = match c.arguments.get(1).and_then(|a| a.as_expression()) {
                        Some(e) => {
                            let (arv, at, ar) = self.expr(e)?;
                            let aval = self.materialise(arv, at.clone(), ar);
                            if matches!(at.inner(), Ty::Array(_) | Ty::Unknown | Ty::Any) {
                                let (crv, ct, cr) = self.convert(RValue::Use(aval), at, ar, &arr_ty, Repr::F64);
                                let arr = self.materialise(crv, ct, cr);
                                let len = self.into_temp(RValue::Len(arr.clone()), Ty::Num, Repr::Int);
                                (arr, len)
                            } else {
                                let empty = self.into_temp(
                                    RValue::Array { elem: Ty::Unknown, elem_repr: Repr::F64, items: Vec::new(), on_stack: false },
                                    arr_ty,
                                    Repr::F64,
                                );
                                (empty, Operand::Const(Const::Int(0)))
                            }
                        }
                        None => {
                            let empty = self.into_temp(
                                RValue::Array { elem: Ty::Unknown, elem_repr: Repr::F64, items: Vec::new(), on_stack: false },
                                arr_ty,
                                Repr::F64,
                            );
                            (empty, Operand::Const(Const::Int(0)))
                        }
                    };
                    (vec![this_arg, arr_op], count)
                };
                let rv = self.closure_call_n(Callee::Closure(held), args, count, f.ret.clone(), Repr::F64);
                let (rv, _, _) = if matches!(ty.inner(), Ty::Unknown | Ty::Any | Ty::Void) {
                    self.convert(rv, f.ret.clone(), Repr::F64, &ty, repr)
                } else {
                    let res = self.materialise(rv, f.ret.clone(), Repr::F64);
                    let (nv, nt, nr) = self.checked_narrow(RValue::Use(res), Ty::Unknown, Repr::F64, &ty)?;
                    self.convert(nv, nt, nr, &ty, repr)
                };
                self.emit(StmtKind::Assign(Place::Local(out), rv));
                self.terminate(Term::Goto(join));
                self.start(not_fn);
            }
            }
        }
        // Collapse speculative `Lower::Refused` methods on `Ty::Fn` holders
        // (e.g. `Function.prototype.toString` inside a dynamic `x.toString()`
        // dispatch) into one `DescAsk::Word("function")` runtime-trap arm
        // instead of failing compilation for the entire call site.
        if results.iter().any(|(h, _)| {
            matches!(h, Ty::Fn(_))
                && crate::api::method(h, prop)
                    .is_some_and(|m| matches!(m.lower, crate::api::Lower::Refused(_)))
        }) {
            results.retain(|(h, _)| {
                !(matches!(h, Ty::Fn(_))
                    && crate::api::method(h, prop)
                        .is_some_and(|m| matches!(m.lower, crate::api::Lower::Refused(_))))
            });
            let is_fn = self.into_temp(
                RValue::DescIs { value: recv.clone(), ask: crate::mir::DescAsk::Word("function"), tag },
                Ty::Bool,
                Repr::Int,
            );
            let (yes_fn, not_fn) = (self.fresh(), self.fresh());
            self.terminate(Term::If { cond: is_fn, then: yes_fn, else_: not_fn });
            self.start(yes_fn);
            let refuse = self.rt_call("ts_unknown_opaque", vec![], Ty::Void, Repr::Int);
            self.emit(StmtKind::Eval(refuse));
            self.terminate(Term::Unreachable);
            self.start(not_fn);
        }
        // Outlined per-property class-method dispatch when many classes declare
        // `prop`: evaluates arguments once and calls one shared O(1) `DescId`
        // dispatcher `ts.desc.call.<N>` instead of re-lowering arguments per class.
        let is_js = self.graph.unit(self.file).program.source_type.is_javascript();
        let class_count = results.iter().filter(|(h, _)| matches!(h, Ty::Class(_))).count();
        let outline_classes = class_count > 2
            && !c.optional
            && matches!(of.inner(), Ty::Unknown | Ty::Any)
            && self.node_ty(c.node_id()) == Ty::Any
            && !self.a.generic_overrides.contains_key(&(self.scope, c.node_id()))
            && !self.a.call_target.contains_key(&(self.scope, c.node_id()))
            && !self.a.narrow_call.contains_key(&(self.scope, c.node_id()))
            && !prop.starts_with('#')
            && !prop.starts_with("@@")
            && !prop.starts_with('\0')
            && results.iter().filter(|(h, _)| matches!(h, Ty::Class(_))).all(|(h, r)| {
                let Ty::Class(cls) = h else { return false };
                crate::infer::Infer::member_receiver(self.a, h.clone(), prop) == *h
                    && !self.a.publish_guarded(h)
                    && self.a.ext_at(self.scope, c.node_id()).is_none()
                    && self.a.extension(h, prop).is_none()
                    && (is_js || r.is_some())
                    && (r.is_none()
                        || self.a.classes.get(cls).is_some_and(|ci| {
                            !self.a.unbuilt_classes.contains(cls)
                                && self.a.class_member_visible(cls, prop)
                                && ci.field(prop).is_none()
                                && !ci.abstract_members.iter().any(|s| matches!(s, VSlot::Method(n) if n == prop))
                                && ci.methods.get(prop).is_some_and(|sig| self.can_widen_to_unknown(&sig.call_result()))
                        }))
            });
        if outline_classes {
            results.retain(|(h, _)| !matches!(h, Ty::Class(_)));
        }
        let key = Operand::Const(Const::Str(self.intern(prop)));
        let can_pre_eval = !c.optional
            && !c.arguments.is_empty()
            && !self.json_answering
            && results.len() > 1
            && !c.arguments.iter().any(|a| matches!(a, Argument::SpreadElement(_)))
            && c.arguments.iter().all(|a| a.as_expression().is_some_and(|e| self.can_pre_eval_arg(e)))
            && results.iter().all(|(h, _)| self.described_arm_uses_call_args(h, prop, c));
        let mut nullish_checked = false;
        let prev_pre = if can_pre_eval {
            self.emit_nullish_method_guard(&recv, of, &key);
            nullish_checked = true;
            let mut map = HashMap::default();
            for (i, arg) in c.arguments.iter().enumerate() {
                if let Some(e) = arg.as_expression() {
                    let (arv, at, ar) = self.expr(e)?;
                    let val = self.materialise(arv, at.clone(), ar);
                    let later = self.rest_impure(c.arguments[i + 1..].iter().map(|a| a.as_expression()));
                    let val = self.snapshot(val, &at, ar, later);
                    map.insert(e.node_id(), (val, at, ar));
                }
            }
            Some(std::mem::replace(&mut self.pre_eval_args, map))
        } else {
            None
        };
        let built = (|| -> R<()> {
            // Partition holders into:
            // 1. Tag-only (`Array` / `Str`) — 1-instruction `SumTag` check first
            // 2. Exact `Desc` holders (TypedArrays, Map, Set, RegExpMatchArray, etc.) — O(1) `Term::Switch` on `DescId` when >= 3
            // 3. Class / other `Desc` holders (may match subclasses) — `DescIs` chain
            let mut tag_holders = Vec::new();
            let mut exact_desc: Vec<(i64, Ty, Option<Ty>)> = Vec::new();
            let mut other_holders = Vec::new();
            for (holder, result) in results {
                match &holder {
                    Ty::Array(_) | Ty::Str => tag_holders.push((holder, result)),
                    Ty::Class(_) => other_holders.push((holder, result)),
                    _ => {
                        if let Some(&id) = self.cached_described_index.get(&holder) {
                            exact_desc.push((id, holder, result));
                        } else {
                            other_holders.push((holder, result));
                        }
                    }
                }
            }
            for (holder, result) in tag_holders {
                let Some((slot, slot_tag)) = self.a.slot_of(of, &holder) else { continue };
                let held_tag = self.into_temp(RValue::SumTag(recv.clone()), Ty::Num, Repr::Int);
                let is = self.into_temp(
                    RValue::Binary(BinOp::Eq, held_tag, Operand::Const(Const::Int(i64::from(slot_tag)))),
                    Ty::Bool,
                    Repr::Int,
                );
                let raw = RValue::SumGet { value: recv.clone(), ty: holder.clone(), slot };
                let (yes, next) = (self.fresh(), self.fresh());
                self.terminate(Term::If { cond: is, then: yes, else_: next });
                self.start(yes);
                let Some(result) = result else {
                    let invalid = self.rt_call("ts_unknown_cast", vec![], Ty::Void, Repr::Int);
                    self.emit(StmtKind::Eval(invalid));
                    self.terminate(Term::Unreachable);
                    self.start(next);
                    continue;
                };
                let recv_base = crate::infer::Infer::member_receiver(self.a, holder.inner().widen_lits(), prop);
                if crate::api::method(&recv_base, prop)
                    .is_some_and(|m| matches!(m.lower, crate::api::Lower::Refused(_)))
                {
                    let refuse = self.rt_call("ts_unknown_opaque", vec![], Ty::Void, Repr::Int);
                    self.emit(StmtKind::Eval(refuse));
                    self.terminate(Term::Unreachable);
                    self.start(next);
                    continue;
                }
                let object = self.into_temp(raw, holder.clone(), Repr::F64);
                let (rv, got, r) = self.method_on((object, holder, Repr::F64), prop, c, result, Repr::F64, c.span)?;
                let (rv, _, _) = self.convert(rv, got, r, &ty, repr);
                self.emit(StmtKind::Assign(Place::Local(out), rv));
                self.terminate(Term::Goto(join));
                self.start(next);
            }
            if exact_desc.len() >= 3 {
                let default = self.fresh();
                let held_tag = self.into_temp(RValue::SumTag(recv.clone()), Ty::Num, Repr::Int);
                let is_desc = self.into_temp(
                    RValue::Binary(BinOp::Eq, held_tag, Operand::Const(Const::Int(i64::from(tag)))),
                    Ty::Bool,
                    Repr::Int,
                );
                let non_null = self.into_temp(
                    RValue::Binary(BinOp::Ne, recv.clone(), Operand::Const(Const::Null)),
                    Ty::Bool,
                    Repr::Int,
                );
                let non_undef = self.into_temp(
                    RValue::Binary(BinOp::Ne, recv.clone(), Operand::Const(Const::Undef)),
                    Ty::Bool,
                    Repr::Int,
                );
                let present = self.into_temp(RValue::Binary(BinOp::BitAnd, non_null, non_undef), Ty::Bool, Repr::Int);
                let both = self.into_temp(RValue::Binary(BinOp::BitAnd, is_desc, present), Ty::Bool, Repr::Int);
                let read = self.fresh();
                self.terminate(Term::If { cond: both, then: read, else_: default });
                self.start(read);
                let id = self.into_temp(RValue::DescId(recv.clone()), Ty::Num, Repr::Int);
                let mut arms = Vec::with_capacity(exact_desc.len());
                let mut plan = Vec::with_capacity(exact_desc.len());
                for (desc_id, holder, result) in exact_desc {
                    let arm_bb = self.fresh();
                    arms.push((Const::Int(desc_id), arm_bb));
                    plan.push((arm_bb, holder, result));
                }
                self.terminate(Term::Switch { scrutinee: id, arms, default });
                for (arm_bb, holder, result) in plan {
                    self.start(arm_bb);
                    let Some(result) = result else {
                        let invalid = self.rt_call("ts_unknown_cast", vec![], Ty::Void, Repr::Int);
                        self.emit(StmtKind::Eval(invalid));
                        self.terminate(Term::Unreachable);
                        continue;
                    };
                    let recv_base = crate::infer::Infer::member_receiver(self.a, holder.inner().widen_lits(), prop);
                    if crate::api::method(&recv_base, prop)
                        .is_some_and(|m| matches!(m.lower, crate::api::Lower::Refused(_)))
                    {
                        let refuse = self.rt_call("ts_unknown_opaque", vec![], Ty::Void, Repr::Int);
                        self.emit(StmtKind::Eval(refuse));
                        self.terminate(Term::Unreachable);
                        continue;
                    }
                    let raw = RValue::SumGet { value: recv.clone(), ty: holder.clone(), slot: crate::ty::SumSlot::Desc };
                    let object = self.into_temp(raw, holder.clone(), Repr::F64);
                    let arm_ty = if self.prefer_unknown_step(&holder, prop, &ty) {
                        ty.clone()
                    } else {
                        result
                    };
                    let (rv, got, r) = self.method_on((object, holder, Repr::F64), prop, c, arm_ty, Repr::F64, c.span)?;
                    let (rv, _, _) = self.convert(rv, got, r, &ty, repr);
                    self.emit(StmtKind::Assign(Place::Local(out), rv));
                    self.terminate(Term::Goto(join));
                }
                self.start(default);
            } else {
                for (_, holder, result) in exact_desc {
                    other_holders.push((holder, result));
                }
            }
            for (holder, result) in other_holders {
                let ask = match &holder {
                    Ty::Class(cls) => crate::mir::DescAsk::Class(cls.clone()),
                    other => crate::mir::DescAsk::Exact(other.clone()),
                };
                let is = self.into_temp(RValue::DescIs { value: recv.clone(), ask, tag }, Ty::Bool, Repr::Int);
                let raw = RValue::SumGet { value: recv.clone(), ty: holder.clone(), slot: crate::ty::SumSlot::Desc };
                let (yes, next) = (self.fresh(), self.fresh());
                self.terminate(Term::If { cond: is, then: yes, else_: next });
                self.start(yes);
                // A holder the arguments do not fit, which stops as an argument
                // read at a type it is not does.
                let Some(result) = result else {
                    let invalid = self.rt_call("ts_unknown_cast", vec![], Ty::Void, Repr::Int);
                    self.emit(StmtKind::Eval(invalid));
                    self.terminate(Term::Unreachable);
                    self.start(next);
                    continue;
                };
                let recv_base = crate::infer::Infer::member_receiver(self.a, holder.inner().widen_lits(), prop);
                if crate::api::method(&recv_base, prop)
                    .is_some_and(|m| matches!(m.lower, crate::api::Lower::Refused(_)))
                {
                    let refuse = self.rt_call("ts_unknown_opaque", vec![], Ty::Void, Repr::Int);
                    self.emit(StmtKind::Eval(refuse));
                    self.terminate(Term::Unreachable);
                    self.start(next);
                    continue;
                }
                let object = self.into_temp(raw, holder.clone(), Repr::F64);
                let arm_ty = if self.prefer_unknown_step(&holder, prop, &ty) {
                    ty.clone()
                } else {
                    result
                };
                let (rv, got, r) = self.method_on((object, holder, Repr::F64), prop, c, arm_ty, Repr::F64, c.span)?;
                let (rv, _, _) = self.convert(rv, got, r, &ty, repr);
                self.emit(StmtKind::Assign(Place::Local(out), rv));
                self.terminate(Term::Goto(join));
                self.start(next);
            }
            if !nullish_checked {
                self.emit_nullish_method_guard(&recv, of, &key);
            }
            if outline_classes {
                let message = Operand::Const(Const::Str(
                    self.intern(&format!("{} is not a function", call_site_text(&c.callee))),
                ));
                let has_spread = c.arguments.iter().any(|a| matches!(a, Argument::SpreadElement(_)));
                let rv = if !has_spread && c.arguments.len() <= 4 {
                    let n_pos = c.arguments.len();
                    let mut pos_args = Vec::with_capacity(n_pos);
                    for (i, arg) in c.arguments.iter().enumerate() {
                        if let Some(e) = arg.as_expression() {
                            let val = if let Some((op, t, r)) = self.pre_eval_args.get(&e.node_id()).cloned() {
                                let (arv, at, ar) = self.convert(RValue::Use(op), t, r, &Ty::Unknown, Repr::F64);
                                self.materialise(arv, at, ar)
                            } else {
                                let (arv, at, ar) = self.expr_as(e, &Ty::Unknown, Repr::F64)?;
                                self.materialise(arv, at, ar)
                            };
                            let later = self.rest_impure(c.arguments[i + 1..].iter().map(|a| a.as_expression()));
                            pos_args.push(self.snapshot(val, &Ty::Unknown, Repr::F64, later));
                        }
                    }
                    let caller = self.any_key_caller(prop, n_pos)?;
                    let mut call_args = Vec::with_capacity(2 + n_pos);
                    call_args.push(recv);
                    call_args.extend(pos_args);
                    call_args.push(message);
                    self.user_call(caller, call_args, Ty::Unknown, Repr::F64)
                } else {
                    let (packed_args, count) = self.pack_unknown_args(c)?;
                    let caller = self.desc_class_caller(prop)?;
                    self.user_call(caller, vec![recv, packed_args, count, message], Ty::Unknown, Repr::F64)
                };
                let (rv, _, _) = self.convert(rv, Ty::Unknown, Repr::F64, &ty, repr);
                self.emit(StmtKind::Assign(Place::Local(out), rv));
                self.terminate(Term::Goto(join));
                return Ok(());
            }
            // Dynamic property-function fallback: if the program boxes any functions
            // (or the call is optional `obj.m?.(...)`, which returns `undefined` when
            // the property is `null` or `undefined`), read `recv[prop]` via the
            // per-property getter (`described_member_read`) so we never pull in the
            // universal `ts.described.get.0` table for a statically known `prop`.
            let has_boxed_fn = self.a.described.iter().any(|t| matches!(t, Ty::Fn(_)));
            if has_boxed_fn || c.optional {
                let got = self.read_known_unknown_prop(&recv, prop, key, c.node_id(), c.span)?;
                if has_boxed_fn {
                    let is_fn = self.into_temp(
                        RValue::DescIs { value: got.clone(), ask: crate::mir::DescAsk::Word("function"), tag },
                        Ty::Bool,
                        Repr::Int,
                    );
                    let (call_fn, not_fn) = (self.fresh(), self.fresh());
                    self.terminate(Term::If { cond: is_fn, then: call_fn, else_: not_fn });
                    self.start(call_fn);
                    let has_spread = c.arguments.iter().any(|a| matches!(a, Argument::SpreadElement(_)));
                    let can_pos = !has_spread
                        && c.arguments.len() <= 5
                        && c.arguments.iter().all(|a| {
                            a.as_expression().is_some_and(|e| {
                                let aty = self
                                    .pre_eval_args
                                    .get(&e.node_id())
                                    .map_or_else(|| self.node_ty(e.node_id()), |(_, t, _)| t.clone());
                                self.can_widen_to_unknown(&aty)
                            })
                        })
                        && (matches!(ty.inner(), Ty::Unknown | Ty::Any | Ty::Void)
                            || self.can_narrow_from_unknown(&ty));
                    if can_pos {
                        let n_pos = c.arguments.len();
                        let impure_all = self.rest_impure(c.arguments.iter().map(|a| a.as_expression()));
                        let fn_val = self.snapshot(got.clone(), &Ty::Unknown, Repr::F64, impure_all);
                        let this_val = self.snapshot(recv.clone(), &Ty::Unknown, Repr::F64, impure_all);
                        let mut call_args = Vec::with_capacity(2 + n_pos);
                        call_args.push(fn_val);
                        call_args.push(this_val);
                        for (i, arg) in c.arguments.iter().enumerate() {
                            if let Some(e) = arg.as_expression() {
                                let val = if let Some((op, t, r)) = self.pre_eval_args.get(&e.node_id()).cloned() {
                                    let (arv, at, ar) = self.convert(RValue::Use(op), t, r, &Ty::Unknown, Repr::F64);
                                    self.materialise(arv, at, ar)
                                } else {
                                    let (arv, at, ar) = self.expr_as(e, &Ty::Unknown, Repr::F64)?;
                                    self.materialise(arv, at, ar)
                                };
                                let later = self.rest_impure(c.arguments[i + 1..].iter().map(|a| a.as_expression()));
                                call_args.push(self.snapshot(val, &Ty::Unknown, Repr::F64, later));
                            }
                        }
                        let helper = self.unknown_fn_caller(n_pos)?;
                        let rv = self.user_call(helper, call_args, Ty::Unknown, Repr::F64);
                        let (rv, _, _) = if matches!(ty.inner(), Ty::Unknown | Ty::Any | Ty::Void) {
                            self.convert(rv, Ty::Unknown, Repr::F64, &ty, repr)
                        } else {
                            let res = self.materialise(rv, Ty::Unknown, Repr::F64);
                            let (nv, nt, nr) = self.checked_narrow(RValue::Use(res), Ty::Unknown, Repr::F64, &ty)?;
                            self.convert(nv, nt, nr, &ty, repr)
                        };
                        self.emit(StmtKind::Assign(Place::Local(out), rv));
                        self.terminate(Term::Goto(join));
                        self.start(not_fn);
                    } else {
                        let f = Arc::new(crate::ty::FnTy::any_fn_with_this());
                        let sig = Ty::Fn(Arc::clone(&f));
                        let (fn_rv, fn_t, fn_r) = self.checked_narrow(RValue::Use(got.clone()), Ty::Unknown, Repr::F64, &sig)?;
                        let held = self.materialise(fn_rv, fn_t.clone(), fn_r);
                        let impure = self.rest_impure(c.arguments.iter().map(|a| a.as_expression()));
                        let held = self.snapshot(held, &fn_t, fn_r, impure);
                        let (mut args, count) = self.closure_args(c, &f)?;
                        if f.this_param.is_some() && !args.is_empty() {
                            args[0] = recv;
                        }
                        let rv = self.closure_call_n(Callee::Closure(held), args, count, f.ret.clone(), Repr::F64);
                        let (rv, _, _) = if matches!(ty.inner(), Ty::Unknown | Ty::Any | Ty::Void) {
                            self.convert(rv, f.ret.clone(), Repr::F64, &ty, repr)
                        } else {
                            let res = self.materialise(rv, f.ret.clone(), Repr::F64);
                            let (nv, nt, nr) = self.checked_narrow(RValue::Use(res), Ty::Unknown, Repr::F64, &ty)?;
                            self.convert(nv, nt, nr, &ty, repr)
                        };
                        self.emit(StmtKind::Assign(Place::Local(out), rv));
                        self.terminate(Term::Goto(join));
                        self.start(not_fn);
                    }
                }
                if c.optional {
                    let absent = self.is_nullish(got, &Ty::Unknown);
                    let (is_nullish, non_nullish) = (self.fresh(), self.fresh());
                    self.terminate(Term::If { cond: absent, then: is_nullish, else_: non_nullish });
                    self.start(is_nullish);
                    if ty != Ty::Void {
                        let (undef_rv, _, _) = self.convert(
                            RValue::Use(Operand::Const(Const::Undef)),
                            Ty::Undef,
                            Repr::F64,
                            &ty,
                            repr,
                        );
                        self.emit(StmtKind::Assign(Place::Local(out), undef_rv));
                    }
                    self.terminate(Term::Goto(join));
                    self.start(non_nullish);
                }
            }
            let message = self.intern(&format!("{} is not a function", call_site_text(&c.callee)));
            let throw = self.rt_call("ts_not_a_function", vec![Operand::Const(Const::Str(message))], Ty::Void, Repr::Int);
            self.emit(StmtKind::Eval(throw));
            self.terminate(Term::Unreachable);
            Ok(())
        })();
        if let Some(prev) = prev_pre {
            self.pre_eval_args = prev;
        }
        built?;
        self.start(join);
        Ok((RValue::Use(Operand::Copy(Place::Local(out))), ty, repr))
    }

    /// Computed method call `obj[key](args)` on a statically-typed built class
    /// receiver (`Ty::Class(cls)`). Routes directly to the outlined per-class
    /// dispatcher `ts.class.call.<cls>` (or `ts.any.call_method` when a subclass
    /// shadows a base method with a field/getter or incompatible signature),
    /// avoiding bound-method closure allocation, `unbox_function` adapter
    /// allocation, and allowing `inline::devirt_const_key_calls` to collapse
    /// constant-key wrappers like `this.context[method](...args)` into a direct
    /// method call.
    fn computed_class_call(
        &mut self,
        c: &'a CallExpression<'a>,
        m: &'a ComputedMemberExpression<'a>,
        ty: &Ty,
        repr: Repr,
    ) -> R<Option<(RValue, Ty, Repr)>> {
        let Some(Ty::Class(cls)) = self.node_ty_opt(m.object.node_id()) else {
            return Ok(None);
        };
        let Some(ci) = self.a.classes.get(&cls) else {
            return Ok(None);
        };
        if ci.native.is_some()
            || self.a.unbuilt_classes.contains(&cls)
            || !self.can_widen_to_unknown(&Ty::Class(cls.clone()))
        {
            return Ok(None);
        }
        if self
            .node_ty_opt(m.expression.node_id())
            .is_some_and(|kt| matches!(kt.inner(), Ty::Symbol))
        {
            return Ok(None);
        }
        let sub_compatible = !ci.polymorphic
            || self.a.classes.iter().all(|(sub_name, sub_ci)| {
                if sub_name == &cls || !crate::infer::Infer::derives_from(self.a, sub_name, &cls) {
                    return true;
                }
                ci.methods.iter().all(|(mname, bsig)| {
                    if mname.starts_with('#')
                        || mname.starts_with("@@")
                        || mname.starts_with('\0')
                        || ci.field(mname).is_some()
                    {
                        return true;
                    }
                    if sub_ci.field(mname).is_some() || sub_ci.getters.contains_key(mname) {
                        return false;
                    }
                    match sub_ci.methods.get(mname) {
                        Some(ssig) => {
                            ssig.params == bsig.params
                                && ssig.param_repr == bsig.param_repr
                                && ssig.rest == bsig.rest
                                && ssig.takes_argc() == bsig.takes_argc()
                                && ssig.call_result() == bsig.call_result()
                                && ssig.ret_repr == bsig.ret_repr
                                && ssig.is_async == bsig.is_async
                                && ssig.is_generator == bsig.is_generator
                        }
                        None => true,
                    }
                })
            });
        if !sub_compatible {
            return self.computed_any_call(c, m, ty.clone(), repr).map(Some);
        }
        let Some((caller, target_cls)) = self.class_method_caller(&cls)? else {
            return self.computed_any_call(c, m, ty.clone(), repr).map(Some);
        };
        let (orv, ot, or_) = self.expr(&m.object)?;
        let obj = self.materialise(orv, ot.clone(), or_);
        let (trv, tt, tr) = self.convert(
            RValue::Use(obj.clone()),
            ot.clone(),
            or_,
            &Ty::Class(target_cls),
            Repr::F64,
        );
        let target_obj = self.materialise(trv, tt, tr);
        let (urv, ut, ur) = self.convert(RValue::Use(obj), ot, or_, &Ty::Unknown, Repr::F64);
        let recv = self.materialise(urv, ut, ur);
        let (krv, kt, kr) = self.expr(&m.expression)?;
        let key_raw = self.materialise(krv, kt.clone(), kr);
        let key = self.to_string_op(key_raw, &kt, kr, m.expression.span())?;
        let (packed_args, count) = self.pack_unknown_args(c)?;
        let message = Operand::Const(Const::Str(
            self.intern(&format!("{} is not a function", call_site_text(&c.callee))),
        ));
        let rv = self.user_call(
            caller,
            vec![target_obj, recv, key, packed_args, count, message],
            Ty::Unknown,
            Repr::F64,
        );
        let res = self.materialise(rv, Ty::Unknown, Repr::F64);
        Ok(Some(self.convert(RValue::Use(res), Ty::Unknown, Repr::F64, ty, repr)))
    }

    fn can_step_unknown_holder(&self) -> bool {
        self.a.iter_step_shape.is_some()
            || self.tagged_member_for(&Ty::Unknown, &Ty::Dict(Arc::new(Ty::Unknown))).is_some()
    }

    fn can_gen_step_unknown(&self, elem: &Ty, returned: &Ty) -> bool {
        if !self.can_step_unknown_holder() {
            return false;
        }
        let ok = |t: &Ty| {
            matches!(t.inner(), Ty::Void | Ty::Never | Ty::Error | Ty::Module(_) | Ty::Awaitable(_))
                || self.can_widen_to_unknown(t)
        };
        ok(elem) && ok(returned)
    }

    fn can_iter_step_unknown(&self, elem: &Ty) -> bool {
        self.can_step_unknown_holder()
            && (matches!(elem.inner(), Ty::Void | Ty::Never | Ty::Error | Ty::Module(_) | Ty::Awaitable(_))
                || self.can_widen_to_unknown(elem))
    }

    fn prefer_unknown_step(&self, holder: &Ty, prop: &str, ty: &Ty) -> bool {
        if !matches!(ty.inner(), Ty::Unknown | Ty::Any) {
            return false;
        }
        match holder.inner() {
            Ty::Gen(elem, returned, _) if matches!(prop, "next" | "return" | "throw") => {
                self.can_gen_step_unknown(elem, returned)
            }
            Ty::Iter(elem) if prop == "next" => self.can_iter_step_unknown(elem),
            _ => false,
        }
    }

    fn sym_unmutated(&self, sym: SymbolId) -> bool {
        let i = sym.index();
        let Some(unit) = self.graph.units.iter().rev().find(|u| i >= u.sym_base) else {
            return false;
        };
        let local = i - unit.sym_base;
        let scoping = unit.semantic.scoping();
        local < scoping.symbols_len() && !scoping.symbol_is_mutated(SymbolId::from_usize(local))
    }

    fn const_key_expr(&self, expr: &'a Expression<'a>) -> Option<String> {
        if let Some(name) = self.a.key_name(self.scope, expr.node_id()) {
            return Some(name.to_string());
        }
        let mut e = expr;
        loop {
            e = e.without_parentheses();
            match e {
                Expression::TSAsExpression(a) => e = &a.expression,
                Expression::TSSatisfiesExpression(s) => e = &s.expression,
                Expression::TSNonNullExpression(n) => e = &n.expression,
                _ => break,
            }
        }
        match e {
            Expression::Identifier(id) => self.sym_of_ref(id).and_then(|s| {
                if !self.a.const_num.contains(&s) && self.sym_unmutated(s) {
                    self.a.const_str.get(&s).cloned()
                } else {
                    None
                }
            }),
            Expression::StaticMemberExpression(sm) => {
                let Expression::Identifier(ns) = sm.object.without_parentheses() else {
                    return None;
                };
                let file = self.namespace_file(ns)?;
                let unit = self.graph.unit(file);
                let scoping = unit.semantic.scoping();
                let local = scoping.get_root_binding(sm.property.name.as_str().into())?;
                if scoping.symbol_is_mutated(local) {
                    return None;
                }
                let global = self.a.aliased(SymbolId::from_usize(unit.sym_base + local.index()));
                if self.a.const_num.contains(&global) {
                    return None;
                }
                self.a.const_str_at.get(&(file, sm.property.name.as_str().to_string())).cloned()
            }
            _ => None,
        }
    }

    /// Dynamic computed method call `any[k](args)`.
    ///
    /// Evaluates receiver, key, and arguments once in exact JS source order.
    /// For non-spread calls with at most 4 positional arguments, avoids
    /// allocating a heap `TsArray` (and `ts.fn.to_erased` / `ts.fnadapt`
    /// closures) by dispatching through either:
    /// - `ts.any.call_key.<N>.<n_pos>.<js>` when the key is a compile-time
    ///   constant non-index string (e.g. `const evaluate = "~effect/Effect/evaluate"`),
    /// - `ts.any.call_method_pos.<n_pos>.<js>` for dynamic keys.
    ///
    /// Spread or >4-argument calls use the general `ts.any.call_method` helper.
    fn computed_any_call(
        &mut self,
        c: &'a CallExpression<'a>,
        m: &'a ComputedMemberExpression<'a>,
        ty: Ty,
        repr: Repr,
    ) -> R<(RValue, Ty, Repr)> {
        let (orv, ot, or_) = self.expr(&m.object)?;
        let (orv, ot, or_) = self.convert(orv, ot, or_, &Ty::Unknown, Repr::F64);
        let recv = self.materialise(orv, ot, or_);
        let recv = self.snapshot(recv, &Ty::Unknown, Repr::F64, !self.pure_expr(&m.expression));
        let (krv, kt, kr) = self.expr(&m.expression)?;
        let const_key: Option<String> = if matches!(kt, Ty::Str | Ty::StrLit(_) | Ty::StrSet(_)) {
            match &krv {
                RValue::Use(Operand::Const(Const::Str(idx))) => Some(self.strings[*idx as usize].clone()),
                _ => match &kt {
                    Ty::StrLit(s) => Some(s.clone()),
                    _ => match self.node_ty_opt(m.expression.node_id()) {
                        Some(Ty::StrLit(s)) => Some(s),
                        _ => self.const_key_expr(&m.expression),
                    },
                },
            }
        } else {
            None
        };
        let key_raw = self.materialise(krv, kt.clone(), kr);

        let has_spread = c.arguments.iter().any(|a| matches!(a, Argument::SpreadElement(_)));
        let n_pos = c.arguments.len();
        const MAX_POS_ANY_ARGS: usize = 4;

        if !has_spread && n_pos <= MAX_POS_ANY_ARGS {
            let impure_args = self.rest_impure(c.arguments.iter().map(|a| a.as_expression()));
            let recv = self.snapshot(recv, &Ty::Unknown, Repr::F64, impure_args);
            let use_const_key = const_key
                .as_deref()
                .filter(|k| !Self::is_array_index_str(k))
                .map(str::to_string);
            let key_op = if use_const_key.is_none() {
                let key = self.to_string_op(key_raw, &kt, kr, m.expression.span())?;
                Some(self.snapshot(key, &Ty::Str, Repr::F64, impure_args))
            } else {
                None
            };
            let mut pos_args = Vec::with_capacity(n_pos);
            for (i, arg) in c.arguments.iter().enumerate() {
                if let Some(e) = arg.as_expression() {
                    let val = if let Some((op, t, r)) = self.pre_eval_args.get(&e.node_id()).cloned() {
                        let (arv, at, ar) = self.convert(RValue::Use(op), t, r, &Ty::Unknown, Repr::F64);
                        self.materialise(arv, at, ar)
                    } else {
                        let (arv, at, ar) = self.expr_as(e, &Ty::Unknown, Repr::F64)?;
                        self.materialise(arv, at, ar)
                    };
                    let later = self.rest_impure(c.arguments[i + 1..].iter().map(|a| a.as_expression()));
                    pos_args.push(self.snapshot(val, &Ty::Unknown, Repr::F64, later));
                }
            }
            let message = Operand::Const(Const::Str(
                self.intern(&format!("{} is not a function", call_site_text(&c.callee))),
            ));
            let rv = if let Some(prop) = use_const_key {
                let caller = self.any_key_caller(&prop, n_pos)?;
                let mut call_args = Vec::with_capacity(2 + n_pos);
                call_args.push(recv);
                call_args.extend(pos_args);
                call_args.push(message);
                self.user_call(caller, call_args, Ty::Unknown, Repr::F64)
            } else {
                let caller = self.any_method_pos_caller(n_pos)?;
                let mut call_args = Vec::with_capacity(3 + n_pos);
                call_args.push(recv);
                call_args.push(key_op.expect("dynamic key"));
                call_args.extend(pos_args);
                call_args.push(message);
                self.user_call(caller, call_args, Ty::Unknown, Repr::F64)
            };
            let res = self.materialise(rv, Ty::Unknown, Repr::F64);
            return Ok(self.convert(RValue::Use(res), Ty::Unknown, Repr::F64, &ty, repr));
        }

        let key = self.to_string_op(key_raw, &kt, kr, m.expression.span())?;
        // Evaluate arguments once in source order into `(args_array, argc)`.
        let (packed_args, count) = self.pack_unknown_args(c)?;
        let message = Operand::Const(Const::Str(self.intern(&format!("{} is not a function", call_site_text(&c.callee)))));
        let caller = self.any_method_caller()?;
        let rv = self.user_call(caller, vec![recv, key, packed_args, count, message], Ty::Unknown, Repr::F64);
        let res = self.materialise(rv, Ty::Unknown, Repr::F64);
        Ok(self.convert(RValue::Use(res), Ty::Unknown, Repr::F64, &ty, repr))
    }

    fn any_call_fallback(&mut self) -> R<String> {
        if let Some(name) = &self.any_call_fallback {
            return Ok(name.clone());
        }
        let name = "ts.any.call_fallback".to_string();
        self.any_call_fallback = Some(name.clone());
        let saved = self.swap_out();
        self.body = Body::new(name.clone(), (Ty::Unknown, Repr::F64));
        self.body.small = true;
        let arr_ty = Ty::Array(Arc::new(Ty::Unknown));
        let recv_l = self.body.new_local(Ty::Unknown, Repr::F64, None);
        let key_l = self.body.new_local(Ty::Str, Repr::F64, None);
        let args_l = self.body.new_local(arr_ty, Repr::F64, None);
        let count_l = self.body.new_local(Ty::Num, Repr::Int, None);
        let msg_l = self.body.new_local(Ty::Str, Repr::F64, None);
        self.body.params.extend([recv_l, key_l, args_l, count_l, msg_l]);
        let entry = self.fresh();
        self.start_entry(entry);
        let built = (|| -> R<()> {
            let recv = Operand::Copy(Place::Local(recv_l));
            let key = Operand::Copy(Place::Local(key_l));
            let args = Operand::Copy(Place::Local(args_l));
            let count = Operand::Copy(Place::Local(count_l));
            let msg = Operand::Copy(Place::Local(msg_l));
            if self.a.described.iter().any(|t| matches!(t, Ty::Fn(_))) {
                let getter = self.property_getter(&Ty::Unknown)?;
                let read = self.user_call(getter, vec![recv.clone(), key, Operand::Const(Const::Int(1))], Ty::Unknown, Repr::F64);
                let got = self.into_temp(read, Ty::Unknown, Repr::F64);
                let tag = self.desc_tag(&Ty::Unknown);
                let is_fn = self.into_temp(
                    RValue::DescIs { value: got.clone(), ask: crate::mir::DescAsk::Word("function"), tag },
                    Ty::Bool,
                    Repr::Int,
                );
                let (call_fn, not_fn) = (self.fresh(), self.fresh());
                self.terminate(Term::If { cond: is_fn, then: call_fn, else_: not_fn });
                self.start(call_fn);
                let f = Arc::new(crate::ty::FnTy::any_fn_with_this());
                let (fn_rv, fn_t, fn_r) = self.unbox_function(got, &Ty::Unknown, &f, Repr::F64);
                let held = self.materialise(fn_rv, fn_t, fn_r);
                let call_args = if f.this_param.is_some() { vec![recv, args] } else { vec![args] };
                let rv = self.closure_call_n(Callee::Closure(held), call_args, count, f.ret.clone(), Repr::F64);
                let (rv, _, _) = self.convert(rv, f.ret.clone(), Repr::F64, &Ty::Unknown, Repr::F64);
                let res = self.materialise(rv, Ty::Unknown, Repr::F64);
                self.terminate(Term::Return(Some(res)));
                self.start(not_fn);
            }
            let throw = self.rt_call("ts_not_a_function", vec![msg], Ty::Void, Repr::Int);
            self.emit(StmtKind::Eval(throw));
            self.terminate(Term::Unreachable);
            Ok(())
        })();
        let body = std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int)));
        self.swap_in(saved);
        built?;
        self.extra.push(body);
        Ok(name)
    }

    /// Unpack `args_l[0..count]` for `cls.mname` (`sig`), invoke it virtually
    /// or directly, and terminate with `Return(Some(res))`. Returns `Ok(false)`
    /// after emitting `ts_unknown_cast` if the rest parameter cannot be unpacked.
    fn emit_class_method_dispatch(
        &mut self,
        cls: &str,
        mname: &str,
        sig: &FnSig,
        object: Operand,
        args_l: LocalId,
        count: &Operand,
    ) -> R<bool> {
        let fixed = sig.params.len() - usize::from(sig.rest);
        let mut call_args = vec![object.clone()];
        let mut ok = true;
        for i in 0..fixed {
            let pty = &sig.params[i];
            let pr = sig.param_repr.get(i).copied().unwrap_or(Repr::F64);
            let arg_out = self.temp(pty.clone(), pr);
            let in_bounds = self.into_temp(
                RValue::Binary(BinOp::Lt, Operand::Const(Const::Int(i as i64)), count.clone()),
                Ty::Bool,
                Repr::Int,
            );
            let (has_arg, no_arg, arg_join) = (self.fresh(), self.fresh(), self.fresh());
            self.terminate(Term::If { cond: in_bounds, then: has_arg, else_: no_arg });
            self.start(has_arg);
            let loaded = self.into_temp(
                RValue::Load(Place::Index { base: args_l, index: Box::new(Operand::Const(Const::Int(i as i64))) }),
                Ty::Unknown,
                Repr::F64,
            );
            match self.narrowed_slot(RValue::Use(loaded), pty, pr) {
                Ok(v) => {
                    self.emit(StmtKind::Assign(Place::Local(arg_out), RValue::Use(v)));
                    self.terminate(Term::Goto(arg_join));
                }
                Err(_) => {
                    let invalid = self.rt_call("ts_unknown_cast", vec![], Ty::Void, Repr::Int);
                    self.emit(StmtKind::Eval(invalid));
                    self.terminate(Term::Unreachable);
                }
            }
            self.start(no_arg);
            if pty.is_opt() || matches!(pty.inner(), Ty::Unknown | Ty::Any) {
                let (rv, t, r) = self.convert(RValue::Use(Operand::Const(Const::Undef)), Ty::Undef, Repr::F64, pty, pr);
                let u = self.materialise(rv, t, r);
                self.emit(StmtKind::Assign(Place::Local(arg_out), RValue::Use(u)));
            } else {
                self.emit(StmtKind::Assign(Place::Local(arg_out), RValue::Use(zero_of(pty, pr))));
            }
            self.terminate(Term::Goto(arg_join));
            self.start(arg_join);
            call_args.push(Operand::Copy(Place::Local(arg_out)));
        }
        if ok && sig.rest {
            if let Some(Ty::Array(elem)) = sig.params.last().map(Ty::inner) {
                let er = self.elem_r(elem);
                let rest_arr = self.into_temp(
                    RValue::Array { elem: (**elem).clone(), elem_repr: er, items: Vec::new(), on_stack: false },
                    Ty::Array(Arc::clone(elem)),
                    Repr::F64,
                );
                let idx = self.temp(Ty::Num, Repr::Int);
                self.emit(StmtKind::Assign(Place::Local(idx), RValue::Use(Operand::Const(Const::Int(fixed as i64)))));
                let (head, lbody, exit) = (self.fresh(), self.fresh(), self.fresh());
                self.terminate(Term::Goto(head));
                self.start(head);
                let cond = self.into_temp(
                    RValue::Binary(BinOp::Lt, Operand::Copy(Place::Local(idx)), count.clone()),
                    Ty::Bool,
                    Repr::Int,
                );
                self.terminate(Term::If { cond, then: lbody, else_: exit });
                self.start(lbody);
                let loaded = self.into_temp(
                    RValue::Load(Place::Index { base: args_l, index: Box::new(Operand::Copy(Place::Local(idx))) }),
                    Ty::Unknown,
                    Repr::F64,
                );
                match self.narrowed_slot(RValue::Use(loaded), elem, er) {
                    Ok(v) => {
                        self.push_array(&rest_arr, v, elem, er);
                        let next_i = self.into_temp(
                            RValue::Binary(BinOp::Add, Operand::Copy(Place::Local(idx)), Operand::Const(Const::Int(1))),
                            Ty::Num,
                            Repr::Int,
                        );
                        self.emit(StmtKind::Assign(Place::Local(idx), RValue::Use(next_i)));
                        self.terminate(Term::Goto(head));
                    }
                    Err(_) => {
                        let invalid = self.rt_call("ts_unknown_cast", vec![], Ty::Void, Repr::Int);
                        self.emit(StmtKind::Eval(invalid));
                        self.terminate(Term::Unreachable);
                    }
                }
                self.start(exit);
                call_args.push(rest_arr);
            } else {
                ok = false;
            }
        }
        if !ok {
            let invalid = self.rt_call("ts_unknown_cast", vec![], Ty::Void, Repr::Int);
            self.emit(StmtKind::Eval(invalid));
            self.terminate(Term::Unreachable);
            return Ok(false);
        }
        if sig.takes_argc() {
            call_args.push(count.clone());
        }
        let ret_ty = sig.call_result();
        let ret_repr = if sig.is_async || sig.is_generator { Repr::F64 } else { sig.ret_repr };
        let member = VSlot::Method(mname.to_string());
        let rv = match self.virtual_slot(cls, &member) {
            Some(slot) => self.call_with(
                Callee::Virtual { recv: object, class: cls.to_string(), slot },
                call_args,
                ret_ty.clone(),
                ret_repr,
            ),
            None => {
                let sym = self.exact_impl(cls, &member).unwrap_or_else(|| sig.ll_name.clone());
                self.user_call(sym, call_args, ret_ty.clone(), ret_repr)
            }
        };
        let (rv, _, _) = self.convert(rv, ret_ty, ret_repr, &Ty::Unknown, Repr::F64);
        let res = self.materialise(rv, Ty::Unknown, Repr::F64);
        self.terminate(Term::Return(Some(res)));
        Ok(true)
    }

    /// Unpack positional `pos_args` directly in registers (zero heap `TsArray`)
    /// for `cls.mname` (`sig`), invoke it virtually or directly, and terminate
    /// with `Return(Some(res))`. Returns `Ok(false)` after emitting
    /// `ts_unknown_cast` if an argument or rest parameter cannot be unpacked.
    fn emit_class_method_dispatch_pos(
        &mut self,
        cls: &str,
        mname: &str,
        sig: &FnSig,
        object: Operand,
        pos_args: &[Operand],
    ) -> R<bool> {
        self.emit_class_method_dispatch_pos_with(cls, mname, sig, object, pos_args, None)
    }

    fn emit_class_method_dispatch_pos_with(
        &mut self,
        cls: &str,
        mname: &str,
        sig: &FnSig,
        object: Operand,
        pos_args: &[Operand],
        direct_sym: Option<&str>,
    ) -> R<bool> {
        let fixed = sig.params.len() - usize::from(sig.rest);
        let mut call_args = vec![object.clone()];
        for i in 0..fixed {
            let pty = &sig.params[i];
            let pr = sig.param_repr.get(i).copied().unwrap_or(Repr::F64);
            if i < pos_args.len() {
                match self.narrowed_slot(RValue::Use(pos_args[i].clone()), pty, pr) {
                    Ok(v) => call_args.push(v),
                    Err(_) => {
                        let invalid = self.rt_call("ts_unknown_cast", vec![], Ty::Void, Repr::Int);
                        self.emit(StmtKind::Eval(invalid));
                        self.terminate(Term::Unreachable);
                        return Ok(false);
                    }
                }
            } else if pty.is_opt() || matches!(pty.inner(), Ty::Unknown | Ty::Any) {
                let (rv, t, r) = self.convert(
                    RValue::Use(Operand::Const(Const::Undef)),
                    Ty::Undef,
                    Repr::F64,
                    pty,
                    pr,
                );
                call_args.push(self.materialise(rv, t, r));
            } else {
                call_args.push(zero_of(pty, pr));
            }
        }
        if sig.rest {
            if let Some(Ty::Array(elem)) = sig.params.last().map(Ty::inner) {
                let er = self.elem_r(elem);
                let mut rest_items = Vec::with_capacity(pos_args.len().saturating_sub(fixed));
                for arg in pos_args.iter().skip(fixed) {
                    match self.narrowed_slot(RValue::Use(arg.clone()), elem, er) {
                        Ok(v) => rest_items.push(v),
                        Err(_) => {
                            let invalid = self.rt_call("ts_unknown_cast", vec![], Ty::Void, Repr::Int);
                            self.emit(StmtKind::Eval(invalid));
                            self.terminate(Term::Unreachable);
                            return Ok(false);
                        }
                    }
                }
                let rest_arr = self.into_temp(
                    RValue::Array { elem: (**elem).clone(), elem_repr: er, items: rest_items, on_stack: false },
                    Ty::Array(Arc::clone(elem)),
                    Repr::F64,
                );
                call_args.push(rest_arr);
            } else {
                let invalid = self.rt_call("ts_unknown_cast", vec![], Ty::Void, Repr::Int);
                self.emit(StmtKind::Eval(invalid));
                self.terminate(Term::Unreachable);
                return Ok(false);
            }
        }
        if sig.takes_argc() {
            call_args.push(Operand::Const(Const::Int(pos_args.len() as i64)));
        }
        let ret_ty = sig.call_result();
        let ret_repr = if sig.is_async || sig.is_generator { Repr::F64 } else { sig.ret_repr };
        let rv = if let Some(sym) = direct_sym {
            self.user_call(sym.to_string(), call_args, ret_ty.clone(), ret_repr)
        } else {
            let member = VSlot::Method(mname.to_string());
            match self.virtual_slot(cls, &member) {
                Some(slot) => self.call_with(
                    Callee::Virtual { recv: object, class: cls.to_string(), slot },
                    call_args,
                    ret_ty.clone(),
                    ret_repr,
                ),
                None => {
                    let sym = self.exact_impl(cls, &member).unwrap_or_else(|| sig.ll_name.clone());
                    self.user_call(sym, call_args, ret_ty.clone(), ret_repr)
                }
            }
        };
        let (rv, _, _) = self.convert(rv, ret_ty, ret_repr, &Ty::Unknown, Repr::F64);
        let res = self.materialise(rv, Ty::Unknown, Repr::F64);
        self.terminate(Term::Return(Some(res)));
        Ok(true)
    }

    /// Emit a direct positional call to a class static method inside an
    /// `any_key_caller` arm, prepending `this` only when `sig.receiver.is_some()`
    /// and narrowing `pos_args` identically to `emit_class_method_dispatch_pos_with`.
    fn emit_static_method_dispatch_pos(
        &mut self,
        through: &crate::build::statics::Statics,
        sig: &FnSig,
        pos_args: &[Operand],
    ) -> R<()> {
        if !self.can_widen_to_unknown(&sig.call_result()) {
            let invalid = self.rt_call("ts_unknown_cast", vec![], Ty::Void, Repr::Int);
            self.emit(StmtKind::Eval(invalid));
            self.terminate(Term::Unreachable);
            return Ok(());
        }
        let mut call_args: Vec<Operand> = self.static_this(through, sig, Span::default())?.into_iter().collect();
        let fixed = sig.params.len() - usize::from(sig.rest);
        for i in 0..fixed {
            let pty = &sig.params[i];
            let pr = sig.param_repr.get(i).copied().unwrap_or(Repr::F64);
            if i < pos_args.len() {
                match self.narrowed_slot(RValue::Use(pos_args[i].clone()), pty, pr) {
                    Ok(v) => call_args.push(v),
                    Err(_) => {
                        let invalid = self.rt_call("ts_unknown_cast", vec![], Ty::Void, Repr::Int);
                        self.emit(StmtKind::Eval(invalid));
                        self.terminate(Term::Unreachable);
                        return Ok(());
                    }
                }
            } else if pty.is_opt() || matches!(pty.inner(), Ty::Unknown | Ty::Any) {
                let (rv, t, r) = self.convert(
                    RValue::Use(Operand::Const(Const::Undef)),
                    Ty::Undef,
                    Repr::F64,
                    pty,
                    pr,
                );
                call_args.push(self.materialise(rv, t, r));
            } else {
                call_args.push(zero_of(pty, pr));
            }
        }
        if sig.rest {
            if let Some(Ty::Array(elem)) = sig.params.last().map(Ty::inner) {
                let er = self.elem_r(elem);
                let mut rest_items = Vec::with_capacity(pos_args.len().saturating_sub(fixed));
                for arg in pos_args.iter().skip(fixed) {
                    match self.narrowed_slot(RValue::Use(arg.clone()), elem, er) {
                        Ok(v) => rest_items.push(v),
                        Err(_) => {
                            let invalid = self.rt_call("ts_unknown_cast", vec![], Ty::Void, Repr::Int);
                            self.emit(StmtKind::Eval(invalid));
                            self.terminate(Term::Unreachable);
                            return Ok(());
                        }
                    }
                }
                let rest_arr = self.into_temp(
                    RValue::Array {
                        elem: (**elem).clone(),
                        elem_repr: er,
                        items: rest_items,
                        on_stack: false,
                    },
                    Ty::Array(Arc::clone(elem)),
                    Repr::F64,
                );
                call_args.push(rest_arr);
            } else {
                let invalid = self.rt_call("ts_unknown_cast", vec![], Ty::Void, Repr::Int);
                self.emit(StmtKind::Eval(invalid));
                self.terminate(Term::Unreachable);
                return Ok(());
            }
        }
        if sig.takes_argc() {
            call_args.push(Operand::Const(Const::Int(pos_args.len() as i64)));
        }
        let ret_ty = sig.call_result();
        let ret_repr = if sig.is_async || sig.is_generator { Repr::F64 } else { sig.ret_repr };
        let rv = self.user_call(sig.ll_name.clone(), call_args, ret_ty.clone(), ret_repr);
        let (rv, _, _) = self.convert(rv, ret_ty, ret_repr, &Ty::Unknown, Repr::F64);
        let res = self.materialise(rv, Ty::Unknown, Repr::F64);
        self.terminate(Term::Return(Some(res)));
        Ok(())
    }

    /// Whether a concrete `FnTy` can be called directly in positional registers
    /// without going through `unbox_function` / `ts.fnadapt` / rest packing.
    fn is_direct_pos_fn(&self, sig: &crate::ty::FnTy) -> bool {
        !sig.rest
            && !sig.construct
            && !sig.abstract_construct
            && sig.this_param.as_deref().is_none_or(|tp| {
                !matches!(tp.inner(), Ty::Sum(_)) || self.can_narrow_from_unknown(tp)
            })
            && (sig.ret == Ty::Void || sig.ret == Ty::Never || self.can_widen_to_unknown(&sig.ret))
    }

    /// Whether a value of type `ty` may hold a JavaScript function at runtime.
    fn ty_may_be_callable(ty: &Ty) -> bool {
        matches!(
            ty.inner(),
            Ty::Fn(_) | Ty::Unknown | Ty::Any | Ty::Sum(_) | Ty::Described
        )
    }

    /// Invoke a concrete non-rest closure `object` of signature `sig` with
    /// `this_arg` (using `concrete_this` directly when its static type already
    /// matches `sig.this_param`) and positional `pos_args` in registers,
    /// terminating the current block with `Term::Return(Some(res))`.
    fn emit_direct_closure_call_pos(
        &mut self,
        object: Operand,
        sig: &crate::ty::FnTy,
        this_arg: &Operand,
        concrete_this: Option<(&Operand, &Ty)>,
        pos_args: &[Operand],
    ) {
        let n_pos = pos_args.len();
        let mut given = Vec::with_capacity(sig.params.len() + usize::from(sig.this_param.is_some()));
        if let Some(src_this) = &sig.this_param {
            let direct_this = concrete_this.and_then(|(c_op, c_ty)| {
                if matches!(src_this.inner(), Ty::Any | Ty::Unknown) {
                    return None;
                }
                let compatible = c_ty == src_this.inner()
                    || matches!(
                        (c_ty, src_this.inner()),
                        (Ty::Class(sub), Ty::Class(base))
                            if crate::infer::Infer::derives_from(self.a, sub, base)
                    )
                    || (matches!(src_this.inner(), Ty::Sum(_))
                        && !matches!(c_ty.inner(), Ty::Unknown | Ty::Any | Ty::Sum(_))
                        && self.tagged_member_for(src_this.inner(), c_ty).is_some());
                compatible.then_some((c_op, c_ty))
            });
            let recv = if let Some((c_op, c_ty)) = direct_this {
                if c_ty == &**src_this {
                    c_op.clone()
                } else {
                    let (rv, t, r) = self.convert(
                        RValue::Use(c_op.clone()),
                        c_ty.clone(),
                        Repr::F64,
                        src_this,
                        Repr::F64,
                    );
                    self.materialise(rv, t, r)
                }
            } else if matches!(src_this.inner(), Ty::Any | Ty::Unknown) {
                this_arg.clone()
            } else {
                let absent = self.into_temp(
                    RValue::Binary(BinOp::Eq, this_arg.clone(), Operand::Const(Const::Undef)),
                    Ty::Bool,
                    Repr::Int,
                );
                let (none, some, join) = (self.fresh(), self.fresh(), self.fresh());
                let slot = self.temp((**src_this).clone(), Repr::F64);
                self.terminate(Term::If { cond: absent, then: none, else_: some });
                self.start(none);
                self.emit(StmtKind::Assign(Place::Local(slot), RValue::Use(zero_of(src_this, Repr::F64))));
                self.terminate(Term::Goto(join));
                self.start(some);
                let (rv, _, _) = self.adapt_one(RValue::Use(this_arg.clone()), Ty::Unknown, src_this, Repr::F64);
                self.emit(StmtKind::Assign(Place::Local(slot), rv));
                self.terminate(Term::Goto(join));
                self.start(join);
                Operand::Copy(Place::Local(slot))
            };
            given.push(recv);
        }
        for (i, want) in sig.params.iter().enumerate() {
            if i < n_pos {
                if !want.is_opt()
                    && !matches!(want, Ty::Unknown | Ty::Any | Ty::Void | Ty::Undef | Ty::Never)
                {
                    let val = pos_args[i].clone();
                    let is_undef = self.into_temp(
                        RValue::Binary(BinOp::Eq, val.clone(), Operand::Const(Const::Undef)),
                        Ty::Bool,
                        Repr::Int,
                    );
                    let out_slot = self.temp(want.clone(), Repr::F64);
                    let (undef_bb, adapt_bb, skip_bb, arg_join) =
                        (self.fresh(), self.fresh(), self.fresh(), self.fresh());
                    self.terminate(Term::If { cond: is_undef, then: undef_bb, else_: adapt_bb });
                    self.start(undef_bb);
                    if self.is_js_nullable_narrow() && want.is_ptr() {
                        self.terminate(Term::Goto(skip_bb));
                    } else {
                        self.fn_meta_used = true;
                        let len = self.rt_call("ts_fn_length", vec![object.clone()], Ty::Num, Repr::F64);
                        let len = self.into_temp(len, Ty::Num, Repr::F64);
                        let ignored = self.into_temp(
                            RValue::Binary(
                                BinOp::Le,
                                len,
                                Operand::Const(Const::F64((i as f64).to_bits())),
                            ),
                            Ty::Bool,
                            Repr::Int,
                        );
                        self.terminate(Term::If { cond: ignored, then: skip_bb, else_: adapt_bb });
                    }
                    self.start(skip_bb);
                    self.emit(StmtKind::Assign(Place::Local(out_slot), RValue::Use(zero_of(want, Repr::F64))));
                    self.terminate(Term::Goto(arg_join));
                    self.start(adapt_bb);
                    let (rv, _, _) = self.adapt_one(RValue::Use(val), Ty::Unknown, want, Repr::F64);
                    self.emit(StmtKind::Assign(Place::Local(out_slot), rv));
                    self.terminate(Term::Goto(arg_join));
                    self.start(arg_join);
                    given.push(Operand::Copy(Place::Local(out_slot)));
                } else {
                    let (rv, ty, r) = self.adapt_one(RValue::Use(pos_args[i].clone()), Ty::Unknown, want, Repr::F64);
                    given.push(self.materialise(rv, ty, r));
                }
            } else {
                let required = i < sig.min_args && !want.is_opt();
                if required
                    && !matches!(want.inner(), Ty::Unknown | Ty::Void | Ty::Undef)
                    && !(self.is_js_nullable_narrow() && want.is_ptr())
                {
                    self.fn_meta_used = true;
                    let len = self.rt_call("ts_fn_length", vec![object.clone()], Ty::Num, Repr::F64);
                    let len = self.into_temp(len, Ty::Num, Repr::F64);
                    let ignored = self.into_temp(
                        RValue::Binary(
                            BinOp::Le,
                            len,
                            Operand::Const(Const::F64((i as f64).to_bits())),
                        ),
                        Ty::Bool,
                        Repr::Int,
                    );
                    let (skip_miss, fail_miss) = (self.fresh(), self.fresh());
                    self.terminate(Term::If { cond: ignored, then: skip_miss, else_: fail_miss });
                    self.start(fail_miss);
                    let refuse = self.rt_call("ts_fn_missing_arg", vec![], Ty::Void, Repr::Int);
                    self.emit(StmtKind::Eval(refuse));
                    self.terminate(Term::Unreachable);
                    self.start(skip_miss);
                }
                given.push(zero_of(want, Repr::F64));
            }
        }
        let stashed_this = if sig.this_param.is_none() {
            let set_t = self.rt_call(
                "ts_method_this_set",
                vec![object.clone(), this_arg.clone()],
                Ty::Void,
                Repr::Int,
            );
            self.emit(StmtKind::Eval(set_t));
            true
        } else {
            false
        };
        let ret = sig.ret.clone();
        let rv = self.closure_call_n(
            Callee::Closure(object),
            given,
            Operand::Const(Const::Int(n_pos as i64)),
            ret.clone(),
            Repr::F64,
        );
        if ret == Ty::Void || ret == Ty::Never {
            self.into_temp(rv, ret, Repr::F64);
            if stashed_this {
                let clear_t = self.rt_call("ts_method_this_clear", vec![], Ty::Void, Repr::Int);
                self.emit(StmtKind::Eval(clear_t));
            }
            self.terminate(Term::Return(Some(Operand::Const(Const::Undef))));
        } else {
            let v = self.into_temp(rv, ret.clone(), Repr::F64);
            if stashed_this {
                let clear_t = self.rt_call("ts_method_this_clear", vec![], Ty::Void, Repr::Int);
                self.emit(StmtKind::Eval(clear_t));
            }
            let (rv, _, _) = self.adapt_one(RValue::Use(v), ret, &Ty::Unknown, Repr::F64);
            let out = self.into_temp(rv, Ty::Unknown, Repr::F64);
            self.terminate(Term::Return(Some(out)));
        }
    }

    /// Dispatch a member value read off `(object, holder)` for a constant-key
    /// positional call: calls directly-callable concrete `Ty::Fn` values with
    /// zero boxing/allocation, forwards other potentially callable values to
    /// `call_fn_blk` via `fn_out`, and routes non-callable values to `not_fn_blk`.
    fn emit_any_key_value_dispatch(
        &mut self,
        val: (RValue, Ty, Repr),
        recv: &Operand,
        concrete_this: Option<(&Operand, &Ty)>,
        pos_args: &[Operand],
        targets: (LocalId, BlockId, BlockId),
    ) {
        let (val_rv, val_ty, val_repr) = val;
        let (fn_out, call_fn_blk, not_fn_blk) = targets;
        if let Ty::Fn(sig) = val_ty.inner().clone()
            && self.is_direct_pos_fn(&sig)
        {
            let loaded = self.materialise(val_rv, val_ty.clone(), val_repr);
            let absent = self.is_nullish(loaded.clone(), &val_ty);
            let present = self.fresh();
            self.terminate(Term::If { cond: absent, then: not_fn_blk, else_: present });
            self.start(present);
            let fn_ty = Ty::Fn(Arc::clone(&sig));
            let fn_op = if val_ty.is_opt() {
                let (fv, ft, fr) = self.convert(RValue::Use(loaded), val_ty, val_repr, &fn_ty, Repr::F64);
                self.materialise(fv, ft, fr)
            } else {
                loaded
            };
            self.emit_direct_closure_call_pos(fn_op, &sig, recv, concrete_this, pos_args);
            return;
        }
        if Self::ty_may_be_callable(&val_ty)
            && (matches!(val_ty.inner(), Ty::Fn(_) | Ty::Unknown | Ty::Any | Ty::Described)
                || self.can_widen_to_unknown(&val_ty))
        {
            if !val_ty.is_opt()
                && val_ty.is_ptr()
                && !matches!(val_ty, Ty::Unknown | Ty::Any | Ty::Sum(_))
            {
                let loaded = self.materialise(val_rv, val_ty.clone(), val_repr);
                let absent = self.is_nullish(loaded.clone(), &val_ty);
                let present = self.fresh();
                self.terminate(Term::If { cond: absent, then: not_fn_blk, else_: present });
                self.start(present);
                let (uv, _, _) = self.convert(RValue::Use(loaded), val_ty, val_repr, &Ty::Unknown, Repr::F64);
                self.emit(StmtKind::Assign(Place::Local(fn_out), uv));
            } else {
                let (uv, _, _) = self.convert(val_rv, val_ty, val_repr, &Ty::Unknown, Repr::F64);
                self.emit(StmtKind::Assign(Place::Local(fn_out), uv));
            }
            self.terminate(Term::Goto(call_fn_blk));
            return;
        }
        // Non-callable value (e.g. a getter returning a number): run any side
        // effects and throw `TypeError: ... is not a function`.
        if matches!(val_ty, Ty::Void | Ty::Never) {
            self.emit(StmtKind::Eval(val_rv));
        } else {
            let _ = self.materialise(val_rv, val_ty, val_repr);
        }
        self.terminate(Term::Goto(not_fn_blk));
    }

    /// Whether `name` is an ECMAScript array index (`0 .. 2^32 - 2`).
    fn is_array_index_str(name: &str) -> bool {
        let b = name.as_bytes();
        if b.is_empty() || b.len() > 10 || (b.len() > 1 && b[0] == b'0') {
            return false;
        }
        if !b.iter().all(u8::is_ascii_digit) {
            return false;
        }
        name.parse::<u64>().is_ok_and(|n| n < u64::from(u32::MAX))
    }

    /// Read a statically known property `prop` off an `unknown` receiver without
    /// pulling in `property_getter(&Ty::Unknown)` (`ts.described.get.0`), which
    /// references every method of every live class. Handles `Dict`, `Array`,
    /// `Str`, `Shape`, `Class` (including rest slots), and `Fn` (including
    /// dynamic properties set via `ts_function_property_set`).
    fn read_known_unknown_prop(
        &mut self,
        recv: &Operand,
        prop: &str,
        key: Operand,
        node: NodeId,
        span: Span,
    ) -> R<Operand> {
        if Self::is_array_index_str(prop) {
            let getter = self.property_getter(&Ty::Unknown)?;
            let read = self.user_call(getter, vec![recv.clone(), key, Operand::Const(Const::Int(1))], Ty::Unknown, Repr::F64);
            return Ok(self.into_temp(read, Ty::Unknown, Repr::F64));
        }
        let (rv, _, _) = self.described_member_read(
            recv,
            &Ty::Unknown,
            prop,
            node,
            span,
            crate::build::member::DescribedMiss::RuntimeBound,
        )?;
        Ok(self.into_temp(rv, Ty::Unknown, Repr::F64))
    }

    /// Outlined arity-specialized helper `ts.unknown.fn_call.<n_pos>.<js>` for
    /// `unknown.call(thisArg, a0..a_{n_pos-1})`: switches directly on `DescId`
    /// over non-rest boxed `Ty::Fn` signatures and calls the underlying closure
    /// without allocating a heap adapter or rest array; falls back to
    /// `unbox_function` on the default arm for rest/constructor functions.
    pub(in crate::build) fn unknown_fn_caller(&mut self, n_pos: usize) -> R<String> {
        let js_nullable = self.is_js_nullable_narrow();
        let name = format!("ts.unknown.fn_call.{n_pos}.{}", u8::from(js_nullable));
        if !self.lifted.insert(name.clone()) {
            return Ok(name);
        }
        if self.defer_witnesses {
            self.defer_helper(DeferredHelper::UnknownFnCall { name: name.clone(), n_pos });
            return Ok(name);
        }
        match self.build_unknown_fn_caller_body(&name, n_pos) {
            Ok(body) => {
                self.extra.push(body);
                Ok(name)
            }
            Err(e) => {
                self.lifted.remove(&name);
                Err(e)
            }
        }
    }

    pub(in crate::build) fn build_unknown_fn_caller_body(
        &mut self,
        name: &str,
        n_pos: usize,
    ) -> R<Body> {
        let js_nullable = name.ends_with(".1");
        let saved = self.swap_out();
        let prev_js = self.js_nullable_narrow.replace(js_nullable);
        self.body = Body::new(name.to_string(), (Ty::Unknown, Repr::F64));
        self.body.small = true;
        let fn_l = self.body.new_local(Ty::Unknown, Repr::F64, None);
        let this_l = self.body.new_local(Ty::Unknown, Repr::F64, None);
        let mut arg_locals = Vec::with_capacity(n_pos);
        for _ in 0..n_pos {
            arg_locals.push(self.body.new_local(Ty::Unknown, Repr::F64, None));
        }
        self.body.params.push(fn_l);
        self.body.params.push(this_l);
        self.body.params.extend(arg_locals.iter().copied());
        let entry = self.fresh();
        self.start_entry(entry);
        let fn_val = Operand::Copy(Place::Local(fn_l));
        let this_arg = Operand::Copy(Place::Local(this_l));
            let pos_args: Vec<Operand> = arg_locals.iter().map(|&l| Operand::Copy(Place::Local(l))).collect();
            let fb_blk = self.fresh();
            let matched: Vec<(i64, Ty)> = self
                .live_described_ids()
                .filter(|(_, ty)| matches!(ty, Ty::Fn(sig) if self.is_direct_pos_fn(sig)))
                .map(|(i, ty)| (i, ty.clone()))
                .collect();
            if matched.is_empty() {
                self.terminate(Term::Goto(fb_blk));
            } else {
                // Share one call arm across all described `Ty::Fn` signatures that
                // lower to identical direct-closure call MIR at this `(n_pos, js_nullable)`.
                let id = self.into_temp(RValue::DescId(fn_val.clone()), Ty::Num, Repr::Int);
                let mut arms: Vec<(Const, BlockId)> = Vec::with_capacity(matched.len());
                let mut group_blocks: HashMap<UnknownCallKey, BlockId> = HashMap::default();
                let mut plan: Vec<(BlockId, Ty)> = Vec::new();
                for (id_val, ty) in matched {
                    let Ty::Fn(sig) = &ty else { continue };
                    let key = unknown_call_key(sig, n_pos, js_nullable);
                    let arm_bb = *group_blocks.entry(key).or_insert_with(|| {
                        let bb = self.fresh();
                        plan.push((bb, ty));
                        bb
                    });
                    arms.push((Const::Int(id_val), arm_bb));
                }
                self.terminate(Term::Switch { scrutinee: id, arms, default: fb_blk });
                for (arm_bb, ty) in plan {
                    self.start(arm_bb);
                    let raw = RValue::SumGet {
                        value: fn_val.clone(),
                        ty: ty.clone(),
                        slot: crate::ty::SumSlot::Desc,
                    };
                    let object = self.into_temp(raw, ty.clone(), Repr::F64);
                    let Ty::Fn(sig) = &ty else { unreachable!("matched fn desc") };
                    self.emit_direct_closure_call_pos(object, sig, &this_arg, None, &pos_args);
                }
            }
            self.start(fb_blk);
            let f = Arc::new(crate::ty::FnTy::any_fn_with_this());
            let (fn_rv, fn_t, fn_r) = self.unbox_function(fn_val, &Ty::Unknown, &f, Repr::F64);
            let held = self.materialise(fn_rv, fn_t, fn_r);
            let rest_arr = self.into_temp(
                RValue::Array { elem: Ty::Unknown, elem_repr: Repr::F64, items: pos_args, on_stack: false },
                Ty::Array(Arc::new(Ty::Unknown)),
                Repr::F64,
            );
            let rv = self.closure_call_n(
                Callee::Closure(held),
                vec![this_arg, rest_arr],
                Operand::Const(Const::Int(n_pos as i64)),
                f.ret.clone(),
                Repr::F64,
            );
            let (rv, _, _) = self.convert(rv, f.ret.clone(), Repr::F64, &Ty::Unknown, Repr::F64);
        let out = self.materialise(rv, Ty::Unknown, Repr::F64);
        self.terminate(Term::Return(Some(out)));
        self.js_nullable_narrow = prev_js;
        let body = std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int)));
        self.swap_in(saved);
        Ok(body)
    }

    /// Outlined per-property class-method dispatcher `ts.desc.call.<N>`:
    /// O(1) `DescId` switch over ONLY described classes declaring `prop` (no
    /// string comparisons and no unrelated methods), falling back to a known-`prop`
    /// property read (`read_known_unknown_prop`) so `ts.described.get.0` is never pulled in.
    fn desc_class_caller(&mut self, prop: &str) -> R<String> {
        if let Some(name) = self.desc_class_callers.get(prop) {
            return Ok(name.clone());
        }
        let name = format!("ts.desc.call.{}", self.desc_class_callers.len());
        self.desc_class_callers.insert(prop.to_string(), name.clone());
        if self.defer_witnesses {
            self.defer_helper(DeferredHelper::DescClassCall {
                name: name.clone(),
                prop: prop.to_string(),
            });
            return Ok(name);
        }
        match self.build_desc_class_caller_body(&name, prop) {
            Ok(body) => {
                self.extra.push(body);
                Ok(name)
            }
            Err(e) => {
                self.desc_class_callers.remove(prop);
                Err(e)
            }
        }
    }

    pub(in crate::build) fn build_desc_class_caller_body(
        &mut self,
        name: &str,
        prop: &str,
    ) -> R<Body> {
        let saved = self.swap_out();
        self.body = Body::new(name.to_string(), (Ty::Unknown, Repr::F64));
        self.body.small = true;
        let arr_ty = Ty::Array(Arc::new(Ty::Unknown));
        let recv_l = self.body.new_local(Ty::Unknown, Repr::F64, None);
        let args_l = self.body.new_local(arr_ty, Repr::F64, None);
        let count_l = self.body.new_local(Ty::Num, Repr::Int, None);
        let msg_l = self.body.new_local(Ty::Str, Repr::F64, None);
        self.body.params.extend([recv_l, args_l, count_l, msg_l]);
        let entry = self.fresh();
        self.start_entry(entry);
        let built = (|| -> R<()> {
            let recv = Operand::Copy(Place::Local(recv_l));
            let args_op = Operand::Copy(Place::Local(args_l));
            let count = Operand::Copy(Place::Local(count_l));
            let msg = Operand::Copy(Place::Local(msg_l));
            let fb_blk = self.fresh();
            self.desc_switch(
                &recv,
                Some(&Ty::Unknown),
                fb_blk,
                |b, t| match t {
                    Ty::Class(cls) => {
                        !b.a.unbuilt_classes.contains(cls)
                            && b.a.class_member_visible(cls, prop)
                            && crate::infer::Infer::member_receiver(b.a, t.clone(), prop) == *t
                            && b.a.classes.get(cls).is_some_and(|ci| {
                                ci.methods.contains_key(prop)
                                    && ci.field(prop).is_none()
                                    && !ci.abstract_members.iter().any(|s| {
                                        matches!(s, VSlot::Method(n) if n == prop)
                                    })
                            })
                    }
                    _ => false,
                },
                |b, object, holder| {
                    let Ty::Class(cls) = holder else { return Ok(()) };
                    let sig = b.a.classes[cls].methods[prop].clone();
                    if !b.can_widen_to_unknown(&sig.call_result()) {
                        let invalid = b.rt_call("ts_unknown_cast", vec![], Ty::Void, Repr::Int);
                        b.emit(StmtKind::Eval(invalid));
                        b.terminate(Term::Unreachable);
                        b.stop();
                        return Ok(());
                    }
                    if !b.emit_class_method_dispatch(cls, prop, &sig, object, args_l, &count)? {
                        b.stop();
                    }
                    Ok(())
                },
            )?;
            self.terminate(Term::Goto(fb_blk));
            self.start(fb_blk);
            if self.a.described.iter().any(|t| matches!(t, Ty::Fn(_)) && self.desc_allowed(t)) {
                let key = Operand::Const(Const::Str(self.intern(prop)));
                let got = self.read_known_unknown_prop(&recv, prop, key, NodeId::from_usize(0), Span::default())?;
                let tag = self.desc_tag(&Ty::Unknown);
                let is_fn = self.into_temp(
                    RValue::DescIs { value: got.clone(), ask: crate::mir::DescAsk::Word("function"), tag },
                    Ty::Bool,
                    Repr::Int,
                );
                let (call_fn, not_fn) = (self.fresh(), self.fresh());
                self.terminate(Term::If { cond: is_fn, then: call_fn, else_: not_fn });
                self.start(call_fn);
                let f = Arc::new(crate::ty::FnTy::any_fn_with_this());
                let (fn_rv, fn_t, fn_r) = self.unbox_function(got, &Ty::Unknown, &f, Repr::F64);
                let held = self.materialise(fn_rv, fn_t, fn_r);
                let call_args = if f.this_param.is_some() { vec![recv, args_op] } else { vec![args_op] };
                let rv = self.closure_call_n(Callee::Closure(held), call_args, count, f.ret.clone(), Repr::F64);
                let (rv, _, _) = self.convert(rv, f.ret.clone(), Repr::F64, &Ty::Unknown, Repr::F64);
                let res = self.materialise(rv, Ty::Unknown, Repr::F64);
                self.terminate(Term::Return(Some(res)));
                self.start(not_fn);
            }
            let throw = self.rt_call("ts_not_a_function", vec![msg], Ty::Void, Repr::Int);
            self.emit(StmtKind::Eval(throw));
            self.terminate(Term::Unreachable);
            Ok(())
        })();
        let body = std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int)));
        self.swap_in(saved);
        built?;
        Ok(body)
    }

    /// Partition `cls`'s callable methods into those that must be dispatched on
    /// `cls` itself (`own_methods`), methods of `base` shadowed by a field on
    /// `cls` (`shadowed_by_field`), and the `delegate_base` to tail-call for
    /// inherited methods.
    fn class_method_own_and_shadowed(&self, cls: &str) -> (Option<String>, Vec<(String, FnSig)>, Vec<String>) {
        let info = &self.a.classes[cls];
        let delegate_base = info
            .base
            .clone()
            .filter(|b| self.a.classes.contains_key(b) && !self.a.unbuilt_classes.contains(b));
        let base_info = delegate_base.as_deref().map(|b| &self.a.classes[b]);
        let is_callable_on = |ci: &crate::infer::ClassInfo, mname: &str| {
            !mname.starts_with('#')
                && !mname.starts_with("@@")
                && !mname.starts_with('\0')
                && ci.field(mname).is_none()
                && !ci.abstract_members.iter().any(|s| matches!(s, VSlot::Method(n) if n == mname))
        };
        let mut own_methods = Vec::new();
        for (mname, sig) in &info.methods {
            if !is_callable_on(info, mname) {
                continue;
            }
            if let (Some(base), Some(bi)) = (delegate_base.as_deref(), base_info)
                && is_callable_on(bi, mname)
                && let Some(bsig) = bi.methods.get(mname)
                && sig.params == bsig.params
                && sig.param_repr == bsig.param_repr
                && sig.rest == bsig.rest
                && sig.takes_argc() == bsig.takes_argc()
                && sig.call_result() == bsig.call_result()
                && sig.ret_repr == bsig.ret_repr
                && sig.is_async == bsig.is_async
                && sig.is_generator == bsig.is_generator
            {
                let member = VSlot::Method(mname.clone());
                let same_dispatch = self.virtual_slot(base, &member).is_some()
                    || (self.virtual_slot(cls, &member).is_none()
                        && self.exact_impl(cls, &member) == self.exact_impl(base, &member)
                        && sig.ll_name == bsig.ll_name);
                if same_dispatch {
                    continue;
                }
            }
            own_methods.push((mname.clone(), sig.clone()));
        }
        let mut shadowed_by_field = Vec::new();
        if let Some(bi) = base_info {
            for mname in bi.methods.keys() {
                if is_callable_on(bi, mname) && info.field(mname).is_some() {
                    shadowed_by_field.push(mname.clone());
                }
            }
        }
        (delegate_base, own_methods, shadowed_by_field)
    }

    fn class_method_caller(&mut self, cls: &str) -> R<Option<(String, String)>> {
        let mut target = cls.to_string();
        let (delegate_base, own_methods, shadowed_by_field) = loop {
            let (base, methods, shadowed) = self.class_method_own_and_shadowed(&target);
            if methods.is_empty() && shadowed.is_empty() {
                if let Some(base) = base {
                    target = base;
                    continue;
                }
                return Ok(None);
            }
            break (base, methods, shadowed);
        };
        if let Some(name) = self.class_method_callers.get(&target) {
            return Ok(Some((name.clone(), target)));
        }
        let base_caller = match &delegate_base {
            Some(base) => self.class_method_caller(base)?,
            None => None,
        };
        let fallback = if base_caller.is_none() || !shadowed_by_field.is_empty() {
            Some(self.any_call_fallback()?)
        } else {
            None
        };
        let name = format!("ts.class.call.{}", self.class_method_callers.len());
        self.class_method_callers.insert(target.clone(), name.clone());
        let saved = self.swap_out();
        self.body = Body::new(name.clone(), (Ty::Unknown, Repr::F64));
        self.body.small = true;
        let arr_ty = Ty::Array(Arc::new(Ty::Unknown));
        let obj_l = self.body.new_local(Ty::Class(target.clone()), Repr::F64, None);
        let recv_l = self.body.new_local(Ty::Unknown, Repr::F64, None);
        let key_l = self.body.new_local(Ty::Str, Repr::F64, None);
        let args_l = self.body.new_local(arr_ty, Repr::F64, None);
        let count_l = self.body.new_local(Ty::Num, Repr::Int, None);
        let msg_l = self.body.new_local(Ty::Str, Repr::F64, None);
        self.body.params.extend([obj_l, recv_l, key_l, args_l, count_l, msg_l]);
        let entry = self.fresh();
        self.start_entry(entry);
        let built = (|| -> R<()> {
            let object = Operand::Copy(Place::Local(obj_l));
            let recv = Operand::Copy(Place::Local(recv_l));
            let key = Operand::Copy(Place::Local(key_l));
            let args_op = Operand::Copy(Place::Local(args_l));
            let count = Operand::Copy(Place::Local(count_l));
            let msg = Operand::Copy(Place::Local(msg_l));
            for sname in shadowed_by_field {
                let lit = Operand::Const(Const::Str(self.intern(&sname)));
                let eq = self.rt_call("ts_str_eq", vec![key.clone(), lit], Ty::Bool, Repr::Int);
                let eq = self.into_temp(eq, Ty::Bool, Repr::Int);
                let (hit, next) = (self.fresh(), self.fresh());
                self.terminate(Term::If { cond: eq, then: hit, else_: next });
                self.start(hit);
                let fb_sym = fallback.clone().expect("fallback present for shadowed fields");
                let fb = self.user_call(
                    fb_sym,
                    vec![recv.clone(), key.clone(), args_op.clone(), count.clone(), msg.clone()],
                    Ty::Unknown,
                    Repr::F64,
                );
                let res = self.materialise(fb, Ty::Unknown, Repr::F64);
                self.terminate(Term::Return(Some(res)));
                self.start(next);
            }
            for (mname, sig) in own_methods {
                let lit = Operand::Const(Const::Str(self.intern(&mname)));
                let eq = self.rt_call("ts_str_eq", vec![key.clone(), lit], Ty::Bool, Repr::Int);
                let eq = self.into_temp(eq, Ty::Bool, Repr::Int);
                let (hit, next) = (self.fresh(), self.fresh());
                self.terminate(Term::If { cond: eq, then: hit, else_: next });
                self.start(hit);
                let _ = self.emit_class_method_dispatch(&target, &mname, &sig, object.clone(), args_l, &count)?;
                self.start(next);
            }
            if let Some((base_fn, base_cls)) = base_caller {
                let (cv, ct, cr) = self.convert(
                    RValue::Use(object),
                    Ty::Class(target.clone()),
                    Repr::F64,
                    &Ty::Class(base_cls),
                    Repr::F64,
                );
                let base_obj = self.materialise(cv, ct, cr);
                let rv = self.user_call(
                    base_fn,
                    vec![base_obj, recv, key, args_op, count, msg],
                    Ty::Unknown,
                    Repr::F64,
                );
                let res = self.materialise(rv, Ty::Unknown, Repr::F64);
                self.terminate(Term::Return(Some(res)));
            } else {
                let fb_sym = fallback.expect("fallback present for root class caller");
                let fb = self.user_call(fb_sym, vec![recv, key, args_op, count, msg], Ty::Unknown, Repr::F64);
                let res = self.materialise(fb, Ty::Unknown, Repr::F64);
                self.terminate(Term::Return(Some(res)));
            }
            Ok(())
        })();
        let body = std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int)));
        self.swap_in(saved);
        if let Err(e) = built {
            self.class_method_callers.remove(&target);
            return Err(e);
        }
        self.extra.push(body);
        Ok(Some((name, target)))
    }

    fn any_method_caller(&mut self) -> R<String> {
        if let Some(name) = &self.any_method_caller {
            return Ok(name.clone());
        }
        let name = "ts.any.call_method".to_string();
        self.any_method_caller = Some(name.clone());
        if self.defer_witnesses {
            self.defer_helper(DeferredHelper::AnyMethodCaller { name: name.clone() });
            return Ok(name);
        }
        let body = self.build_any_method_caller_body(&name)?;
        self.extra.push(body);
        Ok(name)
    }

    pub(in crate::build) fn build_any_method_caller_body(&mut self, name: &str) -> R<Body> {
        let fallback = self.any_call_fallback()?;
        let saved = self.swap_out();
        self.body = Body::new(name.to_string(), (Ty::Unknown, Repr::F64));
        self.body.small = true;
        let arr_ty = Ty::Array(Arc::new(Ty::Unknown));
        let recv_l = self.body.new_local(Ty::Unknown, Repr::F64, None);
        let key_l = self.body.new_local(Ty::Str, Repr::F64, None);
        let args_l = self.body.new_local(arr_ty, Repr::F64, None);
        let count_l = self.body.new_local(Ty::Num, Repr::Int, None);
        let msg_l = self.body.new_local(Ty::Str, Repr::F64, None);
        self.body.params.extend([recv_l, key_l, args_l, count_l, msg_l]);
        let entry = self.fresh();
        self.start_entry(entry);
        let built = (|| -> R<()> {
            let recv = Operand::Copy(Place::Local(recv_l));
            let key = Operand::Copy(Place::Local(key_l));
            let args_op = Operand::Copy(Place::Local(args_l));
            let count = Operand::Copy(Place::Local(count_l));
            let msg = Operand::Copy(Place::Local(msg_l));
            // Null / undefined guard matching Node's TypeError.
            self.emit_nullish_method_guard(&recv, &Ty::Unknown, &key);

            let fb_blk = self.fresh();
            self.desc_switch(
                &recv,
                Some(&Ty::Unknown),
                fb_blk,
                |b, t| {
                    matches!(
                        t,
                        Ty::Class(cls)
                            if !b.a.unbuilt_classes.contains(cls)
                                && b.a.classes.get(cls).is_some_and(|ci| !ci.methods.is_empty())
                    ) || matches!(t, Ty::Gen(..) | Ty::Iter(_))
                },
                |b, object, holder| match holder {
                    Ty::Class(cls) => {
                        let Some((caller, target_cls)) = b.class_method_caller(cls)? else {
                            return Ok(());
                        };
                        let (cv, ct, cr) = b.convert(
                            RValue::Use(object),
                            Ty::Class(cls.clone()),
                            Repr::F64,
                            &Ty::Class(target_cls),
                            Repr::F64,
                        );
                        let target_obj = b.materialise(cv, ct, cr);
                        let rv = b.user_call(
                            caller,
                            vec![target_obj, recv.clone(), key.clone(), args_op.clone(), count.clone(), msg.clone()],
                            Ty::Unknown,
                            Repr::F64,
                        );
                        let res = b.materialise(rv, Ty::Unknown, Repr::F64);
                        b.terminate(Term::Return(Some(res)));
                        Ok(())
                    }
                    Ty::Gen(elem, returned, sent) => {
                        let caller = b.gen_method_caller(elem, returned, sent)?;
                        let rv = b.user_call(
                            caller,
                            vec![object, recv.clone(), key.clone(), args_op.clone(), count.clone(), msg.clone()],
                            Ty::Unknown,
                            Repr::F64,
                        );
                        let res = b.materialise(rv, Ty::Unknown, Repr::F64);
                        b.terminate(Term::Return(Some(res)));
                        Ok(())
                    }
                    Ty::Iter(elem) => {
                        let caller = b.iter_method_caller(elem)?;
                        let rv = b.user_call(
                            caller,
                            vec![object, recv.clone(), key.clone(), args_op.clone(), count.clone(), msg.clone()],
                            Ty::Unknown,
                            Repr::F64,
                        );
                        let res = b.materialise(rv, Ty::Unknown, Repr::F64);
                        b.terminate(Term::Return(Some(res)));
                        Ok(())
                    }
                    _ => Ok(()),
                },
            )?;
            self.terminate(Term::Goto(fb_blk));
            self.start(fb_blk);
            let fb = self.user_call(fallback, vec![recv, key, args_op, count, msg], Ty::Unknown, Repr::F64);
            let res = self.materialise(fb, Ty::Unknown, Repr::F64);
            self.terminate(Term::Return(Some(res)));
            Ok(())
        })();
        let body = std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int)));
        self.swap_in(saved);
        built?;
        Ok(body)
    }

    /// Outlined constant-key positional dispatcher `ts.any.call_key.<N>.<n_pos>.<js>`:
    /// eliminates `TsArray` packing, `ts.property.get`, and `ts.fn.to_erased` /
    /// `ts.fnadapt` heap allocations for `any[CONST_KEY](a0..a_{n-1})`.
    fn any_key_caller(&mut self, prop: &str, n_pos: usize) -> R<String> {
        let js_nullable = self.is_js_nullable_narrow();
        let cache_key = (prop.to_string(), n_pos, js_nullable);
        if let Some(name) = self.any_key_callers.get(&cache_key) {
            return Ok(name.clone());
        }
        let name = format!(
            "ts.any.call_key.{}.{n_pos}.{}",
            self.any_key_callers.len(),
            u8::from(js_nullable)
        );
        self.any_key_callers.insert(cache_key.clone(), name.clone());
        if self.defer_witnesses {
            self.defer_helper(DeferredHelper::AnyKeyCaller {
                name: name.clone(),
                prop: prop.to_string(),
                n_pos,
            });
            return Ok(name);
        }
        match self.build_any_key_caller_body(&name, prop, n_pos) {
            Ok(body) => {
                self.extra.push(body);
                Ok(name)
            }
            Err(e) => {
                self.any_key_callers.remove(&cache_key);
                Err(e)
            }
        }
    }

    pub(in crate::build) fn build_any_key_caller_body(
        &mut self,
        name: &str,
        prop: &str,
        n_pos: usize,
    ) -> R<Body> {
        #[derive(Clone, PartialEq, Eq, Hash)]
        struct MethodSigKey {
            params: Vec<Ty>,
            param_repr: Vec<Repr>,
            rest: bool,
            call_result: Ty,
            ret_repr: Repr,
            takes_argc: bool,
        }

        let method_sig_key = |sig: &FnSig| MethodSigKey {
            params: sig.params.clone(),
            param_repr: sig.param_repr.clone(),
            rest: sig.rest,
            call_result: sig.call_result(),
            ret_repr: if sig.is_async || sig.is_generator { Repr::F64 } else { sig.ret_repr },
            takes_argc: sig.takes_argc(),
        };

        #[derive(Clone, PartialEq, Eq, Hash)]
        struct ShapeFieldBucket {
            idx: usize,
            ty: Ty,
            repr: Repr,
            optional: bool,
            widened_layout: bool,
            has_widened: bool,
        }

        #[derive(Clone, PartialEq, Eq, Hash)]
        enum KeyArmKey {
            UnknownCastTrap,
            ClassMethodDirect(String, String, MethodSigKey, (bool, bool)),
            ClassMethodVirtual(String, u32, MethodSigKey, (bool, bool)),
            ClassField(String),
            ClassProto(String, String),
            ClassGetter(String),
            ClassRestOpen(u32, (bool, bool)),
            ClassRest(String),
            ClassInstanceProto(String),
            ShapeField(u32),
            ShapeGetter(u32),
            Iface(u32),
            FnStatic(String, Ty),
            Gen(Ty, Ty, Ty, i64),
            Iter(Ty),
            GlobalThis,
        }

        enum KeyArm {
            UnknownCastTrap,
            ClassGetter(String),
            ClassField(String),
            ClassProto(String, String, crate::infer::Field),
            ClassMethod(String, Box<FnSig>, Option<String>),
            ClassRest(String),
            ClassInstanceProto(String),
            ShapeGetter(u32),
            ShapeField(u32, usize, crate::infer::Field),
            Iface(u32),
            FnStatic(String, Ty),
            Gen(Ty, Ty, Ty, i64),
            Iter(Ty),
            GlobalThis,
        }

        let js_nullable = name.ends_with(".1");
        let saved = self.swap_out();
        let prev_js = self.js_nullable_narrow.replace(js_nullable);
        self.body = Body::new(name.to_string(), (Ty::Unknown, Repr::F64));
        self.body.small = true;
        let recv_l = self.body.new_local(Ty::Unknown, Repr::F64, None);
        let mut arg_locals = Vec::with_capacity(n_pos);
        for _ in 0..n_pos {
            arg_locals.push(self.body.new_local(Ty::Unknown, Repr::F64, None));
        }
        let msg_l = self.body.new_local(Ty::Str, Repr::F64, None);
        self.body.params.push(recv_l);
        self.body.params.extend(arg_locals.iter().copied());
        self.body.params.push(msg_l);
        let entry = self.fresh();
        self.start_entry(entry);
        let built = (|| -> R<()> {
            let recv = Operand::Copy(Place::Local(recv_l));
            let pos_args: Vec<Operand> =
                arg_locals.iter().map(|&l| Operand::Copy(Place::Local(l))).collect();
            let msg = Operand::Copy(Place::Local(msg_l));
            let key_op = Operand::Const(Const::Str(self.intern(prop)));

            // Null / undefined guard matching Node's TypeError.
            self.emit_nullish_method_guard(&recv, &Ty::Unknown, &key_op);

            let rec_ty = Ty::Dict(Arc::new(Ty::Unknown));
            let rec_slot = self.a.slot_of(&Ty::Unknown, &rec_ty);
            let desc_slot = self.a.slot_of(&Ty::Unknown, &Ty::Described);
            let has_boxed_fn = self
                .all_described_ids()
                .any(|(_, t)| matches!(t, Ty::Fn(_)) && self.desc_allowed(t));

            let fn_out = self.temp(Ty::Unknown, Repr::F64);
            let call_fn_blk = self.fresh();
            let not_fn_blk = self.fresh();
            let rec_blk = rec_slot.map(|_| self.fresh());
            let desc_blk = desc_slot.map(|_| self.fresh());

            let tag = self.into_temp(RValue::SumTag(recv.clone()), Ty::Num, Repr::Int);
            let mut tag_arms: Vec<(Const, BlockId)> = Vec::new();
            if let (Some((_, rtag)), Some(rb)) = (rec_slot, rec_blk) {
                tag_arms.push((Const::Int(i64::from(rtag)), rb));
            }
            if let (Some((_, dtag)), Some(db)) = (desc_slot, desc_blk) {
                tag_arms.push((Const::Int(i64::from(dtag)), db));
            }
            self.terminate(Term::Switch { scrutinee: tag, arms: tag_arms, default: not_fn_blk });

            if let Some(rb) = rec_blk {
                self.start(rb);
                if has_boxed_fn {
                    let dict = self.into_temp(
                        self.sum_get(&Ty::Unknown, &rec_ty, recv.clone()),
                        rec_ty.clone(),
                        Repr::F64,
                    );
                    let got = self.rt_call(
                        "ts_map_property_get",
                        vec![dict, key_op.clone(), Operand::Const(Const::Int(1))],
                        Ty::Unknown,
                        Repr::F64,
                    );
                    self.emit(StmtKind::Assign(Place::Local(fn_out), got));
                    self.terminate(Term::Goto(call_fn_blk));
                } else {
                    self.terminate(Term::Goto(not_fn_blk));
                }
            }

            if let (Some((_, desc_tag)), Some(db)) = (desc_slot, desc_blk) {
                self.start(db);
                let live_descs: Vec<(i64, Ty)> = self
                    .all_described_ids()
                    .filter(|(_, ty)| self.desc_allowed(ty))
                    .map(|(i, ty)| (i, ty.clone()))
                    .collect();

                let proto_op = match prop {
                    "next" => Some(0i64),
                    "return" => Some(1i64),
                    "throw" => Some(2i64),
                    _ => None,
                };
                let is_internal_prop = prop.starts_with('#')
                    || prop.starts_with("@@")
                    || prop.starts_with('\0');

                let mut arms: Vec<(Const, BlockId)> = Vec::new();
                let mut plan: Vec<(BlockId, KeyArm)> = Vec::new();
                let mut arm_blocks: HashMap<KeyArmKey, BlockId> = HashMap::default();
                let mut shape_field_reps: HashMap<ShapeFieldBucket, Vec<u32>> = HashMap::default();
                let mut open_desc_shapes: Vec<(i64, u32)> = Vec::new();
                let mut open_layouts: std::collections::BTreeSet<u32> = std::collections::BTreeSet::new();
                let fn_prop_blk = has_boxed_fn.then(|| self.fresh());

                let class_unbox_kind = |b: &Self, c: &str| -> (bool, bool) {
                    let is_native = b.a.classes.get(c).is_some_and(|ci| ci.native.is_some())
                        || crate::infer::Infer::native_of(b.a, c).is_some();
                    let has_lid = b.a.layout_id(&FieldOwner::Class(c.to_string())).is_some();
                    (is_native, has_lid)
                };
                let concrete_this_compatible = |b: &Self, val_ty: &Ty, cls: &str, rep: &str| -> bool {
                    let Ty::Fn(sig) = val_ty.inner() else { return true };
                    let Some(src_this) = sig.this_param.as_deref() else { return true };
                    if matches!(src_this.inner(), Ty::Any | Ty::Unknown) {
                        return true;
                    }
                    match src_this.inner() {
                        Ty::Class(base) => {
                            crate::infer::Infer::derives_from(b.a, cls, base)
                                == crate::infer::Infer::derives_from(b.a, rep, base)
                        }
                        _ => true,
                    }
                };
                let getter_has_own_def = |b: &Self, c: &str| -> bool {
                    b.a.getter_own_defines.contains_key(&(c.to_string(), prop.to_string()))
                        || b.a.getter_own_defines.iter().any(|((k, p), _)| {
                            p == prop
                                && (crate::infer::Infer::derives_from(b.a, c, k)
                                    || crate::infer::Infer::derives_from(b.a, k, c))
                        })
                };
                let mut arm_block = |b: &mut Self, key: KeyArmKey, arm: KeyArm| -> BlockId {
                    *arm_blocks.entry(key).or_insert_with(|| {
                        let fresh_bb = b.fresh();
                        plan.push((fresh_bb, arm));
                        fresh_bb
                    })
                };

                for (id_val, holder) in live_descs {
                    match holder {
                        Ty::Class(cls) => {
                            let Some(ci) = self.a.classes.get(&cls) else { continue };
                            let unbox = class_unbox_kind(self, &cls);
                            let poly_built = ci.polymorphic && !self.a.unbuilt_classes.contains(&cls);
                            let entry = if let Some((idx, f)) = ci.field(prop) {
                                if Self::ty_may_be_callable(&f.ty) {
                                    let mut rep = cls.clone();
                                    if poly_built {
                                        let mut cur = ci.base.as_deref();
                                        while let Some(bname) = cur {
                                            let Some(bci) = self.a.classes.get(bname) else { break };
                                            if bci.polymorphic
                                                && !self.a.unbuilt_classes.contains(bname)
                                                && class_unbox_kind(self, bname) == unbox
                                                && bci.presence_words == ci.presence_words
                                                && bci.open == ci.open
                                                && let Some((bidx, bf)) = bci.field(prop)
                                                && bidx == idx
                                                && bf.ty == f.ty
                                                && bf.repr == f.repr
                                                && bf.optional == f.optional
                                                && concrete_this_compatible(self, &f.ty, &cls, bname)
                                            {
                                                rep = bname.to_string();
                                            }
                                            cur = bci.base.as_deref();
                                        }
                                    }
                                    Some((KeyArmKey::ClassField(rep.clone()), KeyArm::ClassField(rep)))
                                } else {
                                    None
                                }
                            } else if ci.getters.contains_key(prop)
                                && !self.a.unbuilt_classes.contains(&cls)
                            {
                                let mut rep = cls.clone();
                                if poly_built && !getter_has_own_def(self, &cls) {
                                    let g = &ci.getters[prop];
                                    let slot = VSlot::Get(prop.to_string());
                                    let vslot = self.virtual_slot(&cls, &slot);
                                    let eimpl = self.exact_impl(&cls, &slot);
                                    let mut cur = ci.base.as_deref();
                                    while let Some(bname) = cur {
                                        let Some(bci) = self.a.classes.get(bname) else { break };
                                        if bci.polymorphic
                                            && !self.a.unbuilt_classes.contains(bname)
                                            && class_unbox_kind(self, bname) == unbox
                                            && !getter_has_own_def(self, bname)
                                            && let Some(bg) = bci.getters.get(prop)
                                            && bg.ll_name == g.ll_name
                                            && bg.ret == g.ret
                                            && bg.ret_repr == g.ret_repr
                                            && self.virtual_slot(bname, &slot) == vslot
                                            && self.exact_impl(bname, &slot) == eimpl
                                            && concrete_this_compatible(self, &g.ret, &cls, bname)
                                        {
                                            rep = bname.to_string();
                                        }
                                        cur = bci.base.as_deref();
                                    }
                                }
                                Some((KeyArmKey::ClassGetter(rep.clone()), KeyArm::ClassGetter(rep)))
                            } else if let Some((owner, f)) = self.a.proto_slot(&cls, prop)
                                && (owner == cls || !ci.methods.contains_key(prop))
                            {
                                if Self::ty_may_be_callable(&f.ty) {
                                    let mut rep = cls.clone();
                                    if poly_built {
                                        let mut cur = ci.base.as_deref();
                                        while let Some(bname) = cur {
                                            let Some(bci) = self.a.classes.get(bname) else { break };
                                            if bci.polymorphic
                                                && !self.a.unbuilt_classes.contains(bname)
                                                && class_unbox_kind(self, bname) == unbox
                                                && concrete_this_compatible(self, &f.ty, &cls, bname)
                                            {
                                                rep = bname.to_string();
                                            }
                                            cur = bci.base.as_deref();
                                        }
                                    }
                                    Some((
                                        KeyArmKey::ClassProto(rep.clone(), owner.clone()),
                                        KeyArm::ClassProto(rep, owner, f),
                                    ))
                                } else {
                                    None
                                }
                            } else if !self.a.unbuilt_classes.contains(&cls)
                                && !is_internal_prop
                                && crate::infer::Infer::member_receiver(
                                    self.a,
                                    Ty::Class(cls.clone()),
                                    prop,
                                ) == Ty::Class(cls.clone())
                                && !ci
                                    .abstract_members
                                    .iter()
                                    .any(|s| matches!(s, VSlot::Method(n) if n == prop))
                                && let Some(sig) = ci.methods.get(prop).cloned()
                            {
                                if !self.can_widen_to_unknown(&sig.call_result()) {
                                    Some((KeyArmKey::UnknownCastTrap, KeyArm::UnknownCastTrap))
                                } else {
                                    let member = VSlot::Method(prop.to_string());
                                    let sk = method_sig_key(&sig);
                                    if let Some(slot) = self.virtual_slot(&cls, &member) {
                                        let mut rep = cls.clone();
                                        if poly_built {
                                            let mut cur = ci.base.as_deref();
                                            while let Some(bname) = cur {
                                                let Some(bci) = self.a.classes.get(bname) else { break };
                                                if bci.polymorphic
                                                    && !self.a.unbuilt_classes.contains(bname)
                                                    && class_unbox_kind(self, bname) == unbox
                                                    && self.virtual_slot(bname, &member) == Some(slot)
                                                    && bci
                                                        .methods
                                                        .get(prop)
                                                        .is_some_and(|bsig| method_sig_key(bsig) == sk)
                                                {
                                                    rep = bname.to_string();
                                                }
                                                cur = bci.base.as_deref();
                                            }
                                        }
                                        Some((
                                            KeyArmKey::ClassMethodVirtual(rep.clone(), slot, sk, unbox),
                                            KeyArm::ClassMethod(rep, Box::new(sig), None),
                                        ))
                                    } else {
                                        let sym = self
                                            .exact_impl(&cls, &member)
                                            .unwrap_or_else(|| sig.ll_name.clone());
                                        let mut family_root = cls.clone();
                                        let mut rep = cls.clone();
                                        if poly_built {
                                            let mut cur = ci.base.as_deref();
                                            while let Some(bname) = cur {
                                                let Some(bci) = self.a.classes.get(bname) else { break };
                                                if bci.methods.contains_key(prop) {
                                                    family_root = bname.to_string();
                                                    if bci.polymorphic
                                                        && !self.a.unbuilt_classes.contains(bname)
                                                        && class_unbox_kind(self, bname) == unbox
                                                        && bci
                                                            .methods
                                                            .get(prop)
                                                            .is_some_and(|bsig| bsig.ll_name == sym)
                                                    {
                                                        rep = bname.to_string();
                                                    }
                                                }
                                                cur = bci.base.as_deref();
                                            }
                                        }
                                        Some((
                                            KeyArmKey::ClassMethodDirect(family_root, sym.clone(), sk, unbox),
                                            KeyArm::ClassMethod(rep, Box::new(sig), Some(sym)),
                                        ))
                                    }
                                }
                            } else if let Some((owner, f)) = self.a.proto_slot(&cls, prop) {
                                if Self::ty_may_be_callable(&f.ty) {
                                    let mut rep = cls.clone();
                                    if poly_built {
                                        let mut cur = ci.base.as_deref();
                                        while let Some(bname) = cur {
                                            let Some(bci) = self.a.classes.get(bname) else { break };
                                            if bci.polymorphic
                                                && !self.a.unbuilt_classes.contains(bname)
                                                && class_unbox_kind(self, bname) == unbox
                                                && concrete_this_compatible(self, &f.ty, &cls, bname)
                                            {
                                                rep = bname.to_string();
                                            }
                                            cur = bci.base.as_deref();
                                        }
                                    }
                                    Some((
                                        KeyArmKey::ClassProto(rep.clone(), owner.clone()),
                                        KeyArm::ClassProto(rep, owner, f),
                                    ))
                                } else {
                                    None
                                }
                            } else if crate::infer::class_rest_slot(self.a, &cls).is_some() {
                                if poly_built && ci.instance_proto.is_none() {
                                    Some((
                                        KeyArmKey::ClassRestOpen(ci.presence_words, unbox),
                                        KeyArm::ClassRest(cls),
                                    ))
                                } else {
                                    let mut rep = cls.clone();
                                    if poly_built && let Some((pidx, _)) = &ci.instance_proto {
                                        let can_widen = self.can_widen_to_unknown(&Ty::Class(cls.clone()));
                                        let mut cur = ci.base.as_deref();
                                        while let Some(bname) = cur {
                                            let Some(bci) = self.a.classes.get(bname) else { break };
                                            if bci.polymorphic
                                                && !self.a.unbuilt_classes.contains(bname)
                                                && class_unbox_kind(self, bname) == unbox
                                                && bci.presence_words == ci.presence_words
                                                && bci.open == ci.open
                                                && bci.instance_proto.as_ref().map(|(i, _)| *i) == Some(*pidx)
                                                && self.can_widen_to_unknown(&Ty::Class(bname.to_string()))
                                                    == can_widen
                                            {
                                                rep = bname.to_string();
                                            }
                                            cur = bci.base.as_deref();
                                        }
                                    }
                                    Some((KeyArmKey::ClassRest(rep.clone()), KeyArm::ClassRest(rep)))
                                }
                            } else if let Some((pidx, _)) = &ci.instance_proto {
                                let mut rep = cls.clone();
                                if poly_built {
                                    let can_widen = self.can_widen_to_unknown(&Ty::Class(cls.clone()));
                                    let mut cur = ci.base.as_deref();
                                    while let Some(bname) = cur {
                                        let Some(bci) = self.a.classes.get(bname) else { break };
                                        if bci.polymorphic
                                            && !self.a.unbuilt_classes.contains(bname)
                                            && class_unbox_kind(self, bname) == unbox
                                            && bci.presence_words == ci.presence_words
                                            && bci.open == ci.open
                                            && bci.instance_proto.as_ref().map(|(i, _)| *i) == Some(*pidx)
                                            && self.can_widen_to_unknown(&Ty::Class(bname.to_string())) == can_widen
                                        {
                                            rep = bname.to_string();
                                        }
                                        cur = bci.base.as_deref();
                                    }
                                }
                                Some((
                                    KeyArmKey::ClassInstanceProto(rep.clone()),
                                    KeyArm::ClassInstanceProto(rep),
                                ))
                            } else {
                                None
                            };
                            if let Some((key, arm)) = entry {
                                let bb = arm_block(self, key, arm);
                                arms.push((Const::Int(id_val), bb));
                            }
                        }
                        Ty::Shape(s) => {
                            let Some(shape) = self.a.shapes.get(s as usize) else { continue };
                            if let Some((idx, f)) = shape.field(prop) {
                                if Self::ty_may_be_callable(&f.ty) {
                                    let shape_this = matches!(
                                        f.ty.inner(),
                                        Ty::Fn(sig)
                                            if sig
                                                .this_param
                                                .as_deref()
                                                .is_some_and(|tp| matches!(tp.inner(), Ty::Shape(_)))
                                    );
                                    let rep = if shape_this {
                                        s
                                    } else {
                                        let bucket = shape_field_reps
                                            .entry(ShapeFieldBucket {
                                                idx,
                                                ty: f.ty.clone(),
                                                repr: f.repr,
                                                optional: f.optional,
                                                widened_layout: self.a.widened_layout(s),
                                                has_widened: self.a.widened.contains_key(&s),
                                            })
                                            .or_default();
                                        if let Some(&existing) =
                                            bucket.iter().find(|&&r| self.a.same_shape_layout(s, r))
                                        {
                                            existing
                                        } else {
                                            bucket.push(s);
                                            s
                                        }
                                    };
                                    let f_cloned = f.clone();
                                    let bb = arm_block(
                                        self,
                                        KeyArmKey::ShapeField(rep),
                                        KeyArm::ShapeField(rep, idx, f_cloned),
                                    );
                                    arms.push((Const::Int(id_val), bb));
                                }
                            } else if shape
                                .fields
                                .iter()
                                .any(|f| crate::infer::accessor_half(&f.name) == Some((true, prop)))
                            {
                                let bb = arm_block(self, KeyArmKey::ShapeGetter(s), KeyArm::ShapeGetter(s));
                                arms.push((Const::Int(id_val), bb));
                            } else if self.may_hold_rest(s) {
                                open_desc_shapes.push((id_val, s));
                                if crate::infer::shape_rest_slot(self.a, s).is_some() {
                                    open_layouts.insert(s);
                                }
                                if let Some(wider) = self.a.widened.get(&s) {
                                    for &w in wider.iter() {
                                        if matches!(self.a.shape_ty(w), Ty::Shape(_))
                                            && crate::infer::shape_rest_slot(self.a, w).is_some()
                                            && self
                                                .live_shapes_filter
                                                .as_ref()
                                                .is_none_or(|live| live.contains(&w))
                                        {
                                            open_layouts.insert(w);
                                        }
                                    }
                                }
                            }
                        }
                        Ty::Iface(view) => {
                            let bb = arm_block(self, KeyArmKey::Iface(view), KeyArm::Iface(view));
                            arms.push((Const::Int(id_val), bb));
                        }
                        Ty::Fn(sig) => {
                            if let Some(class) = crate::infer::class_constructed(&sig)
                                && self.a.static_member(&class, prop).is_some()
                            {
                                let fty = Ty::Fn(sig);
                                let bb = arm_block(
                                    self,
                                    KeyArmKey::FnStatic(class.clone(), fty.clone()),
                                    KeyArm::FnStatic(class, fty),
                                );
                                arms.push((Const::Int(id_val), bb));
                            } else if let Some(fpb) = fn_prop_blk
                                && (sig.properties.is_some()
                                    || crate::infer::class_constructed(&sig).is_some())
                            {
                                arms.push((Const::Int(id_val), fpb));
                            }
                        }
                        Ty::Gen(elem, returned, sent) => {
                            if let Some(op) = proto_op {
                                let e = Arc::unwrap_or_clone(elem);
                                let r = Arc::unwrap_or_clone(returned);
                                let s = Arc::unwrap_or_clone(sent);
                                let bb = arm_block(
                                    self,
                                    KeyArmKey::Gen(e.clone(), r.clone(), s.clone(), op),
                                    KeyArm::Gen(e, r, s, op),
                                );
                                arms.push((Const::Int(id_val), bb));
                            }
                        }
                        Ty::Iter(elem) => {
                            if proto_op == Some(0) {
                                let e = Arc::unwrap_or_clone(elem);
                                let bb = arm_block(self, KeyArmKey::Iter(e.clone()), KeyArm::Iter(e));
                                arms.push((Const::Int(id_val), bb));
                            }
                        }
                        Ty::Module(crate::loader::Dep::Builtin("globalThis")) => {
                            let bb = arm_block(self, KeyArmKey::GlobalThis, KeyArm::GlobalThis);
                            arms.push((Const::Int(id_val), bb));
                        }
                        _ => {}
                    }
                }

                let open_shape_blk = if !open_desc_shapes.is_empty() && !open_layouts.is_empty() {
                    let bb = self.fresh();
                    for (did, _) in &open_desc_shapes {
                        arms.push((Const::Int(*did), bb));
                    }
                    Some((bb, open_desc_shapes[0].1))
                } else {
                    None
                };

                let desc_default_blk = self.fresh();
                if arms.is_empty() {
                    self.terminate(Term::Goto(desc_default_blk));
                } else {
                    let id = self.into_temp(RValue::DescId(recv.clone()), Ty::Num, Repr::Int);
                    self.terminate(Term::Switch {
                        scrutinee: id,
                        arms,
                        default: desc_default_blk,
                    });
                }

                for (bb, arm) in plan {
                    self.start(bb);
                    match arm {
                        KeyArm::UnknownCastTrap => {
                            let invalid = self.rt_call("ts_unknown_cast", vec![], Ty::Void, Repr::Int);
                            self.emit(StmtKind::Eval(invalid));
                            self.terminate(Term::Unreachable);
                        }
                        KeyArm::ClassMethod(cls, sig, direct_sym) => {
                            let cty = Ty::Class(cls.clone());
                            let object = self.into_temp(
                                RValue::SumGet {
                                    value: recv.clone(),
                                    ty: cty.clone(),
                                    slot: crate::ty::SumSlot::Desc,
                                },
                                cty,
                                Repr::F64,
                            );
                            let _ = self.emit_class_method_dispatch_pos_with(
                                &cls,
                                prop,
                                &sig,
                                object,
                                &pos_args,
                                direct_sym.as_deref(),
                            )?;
                        }
                        KeyArm::ClassField(cls) => {
                            let cty = Ty::Class(cls);
                            let object = self.into_temp(
                                RValue::SumGet {
                                    value: recv.clone(),
                                    ty: cty.clone(),
                                    slot: crate::ty::SumSlot::Desc,
                                },
                                cty.clone(),
                                Repr::F64,
                            );
                            match self.named_field_value(&object, &cty, prop, Span::default())? {
                                Some(val) => self.emit_any_key_value_dispatch(
                                    val,
                                    &recv,
                                    Some((&object, &cty)),
                                    &pos_args,
                                    (fn_out, call_fn_blk, not_fn_blk),
                                ),
                                None => self.terminate(Term::Goto(not_fn_blk)),
                            }
                        }
                        KeyArm::ClassProto(cls, owner, field) => {
                            let cty = Ty::Class(cls);
                            let object = self.into_temp(
                                RValue::SumGet {
                                    value: recv.clone(),
                                    ty: cty.clone(),
                                    slot: crate::ty::SumSlot::Desc,
                                },
                                cty.clone(),
                                Repr::F64,
                            );
                            let g = Analysis::proto_global(&owner, prop);
                            self.emit_any_key_value_dispatch(
                                (RValue::Load(Place::Global(g)), field.ty, field.repr),
                                &recv,
                                Some((&object, &cty)),
                                &pos_args,
                                (fn_out, call_fn_blk, not_fn_blk),
                            );
                        }
                        KeyArm::ClassGetter(cls) => {
                            let cty = Ty::Class(cls.clone());
                            let object = self.into_temp(
                                RValue::SumGet {
                                    value: recv.clone(),
                                    ty: cty.clone(),
                                    slot: crate::ty::SumSlot::Desc,
                                },
                                cty.clone(),
                                Repr::F64,
                            );
                            let has_own_def = self
                                .a
                                .getter_own_defines
                                .contains_key(&(cls.clone(), prop.to_string()))
                                || self.a.getter_own_defines.iter().any(|((c, p), _)| {
                                    p == prop
                                        && (crate::infer::Infer::derives_from(self.a, &cls, c)
                                            || crate::infer::Infer::derives_from(self.a, c, &cls))
                                });
                            if has_own_def {
                                let getter = self.property_getter(&cty)?;
                                let got = self.user_call(
                                    getter,
                                    vec![object, key_op.clone(), Operand::Const(Const::Int(1))],
                                    Ty::Unknown,
                                    Repr::F64,
                                );
                                self.emit(StmtKind::Assign(Place::Local(fn_out), got));
                                self.terminate(Term::Goto(call_fn_blk));
                            } else {
                                let g = self.a.classes[&cls].getters[prop].clone();
                                let slot = VSlot::Get(prop.to_string());
                                let callee = self.method_callee(&cls, &slot, object.clone(), &g.ll_name);
                                let rv = self.call_with(callee, vec![object.clone()], g.ret.clone(), g.ret_repr);
                                self.emit_any_key_value_dispatch(
                                    (rv, g.ret, g.ret_repr),
                                    &recv,
                                    Some((&object, &cty)),
                                    &pos_args,
                                    (fn_out, call_fn_blk, not_fn_blk),
                                );
                            }
                        }
                        KeyArm::ClassRest(cls) => {
                            let cty = Ty::Class(cls.clone());
                            let object = self.into_temp(
                                RValue::SumGet {
                                    value: recv.clone(),
                                    ty: cty.clone(),
                                    slot: crate::ty::SumSlot::Desc,
                                },
                                cty,
                                Repr::F64,
                            );
                            if self.a.classes.get(&cls).is_some_and(|ci| ci.instance_proto.is_some()) {
                                let in_rest = self.class_rest_has(&object, &cls, key_op.clone())?;
                                let (rest_bb, proto_bb) = (self.fresh(), self.fresh());
                                self.terminate(Term::If { cond: in_rest, then: rest_bb, else_: proto_bb });
                                self.start(rest_bb);
                                let got = self.class_rest_get(&object, &cls, key_op.clone())?;
                                self.emit(StmtKind::Assign(Place::Local(fn_out), RValue::Use(got)));
                                self.terminate(Term::Goto(call_fn_blk));
                                self.start(proto_bb);
                                let got = self.class_instance_proto_get(&object, &cls, key_op.clone())?;
                                self.emit(StmtKind::Assign(Place::Local(fn_out), RValue::Use(got)));
                                self.terminate(Term::Goto(call_fn_blk));
                            } else {
                                let got = self.class_rest_get(&object, &cls, key_op.clone())?;
                                self.emit(StmtKind::Assign(Place::Local(fn_out), RValue::Use(got)));
                                self.terminate(Term::Goto(call_fn_blk));
                            }
                        }
                        KeyArm::ClassInstanceProto(cls) => {
                            let cty = Ty::Class(cls.clone());
                            let object = self.into_temp(
                                RValue::SumGet {
                                    value: recv.clone(),
                                    ty: cty.clone(),
                                    slot: crate::ty::SumSlot::Desc,
                                },
                                cty,
                                Repr::F64,
                            );
                            let got = self.class_instance_proto_get(&object, &cls, key_op.clone())?;
                            self.emit(StmtKind::Assign(Place::Local(fn_out), RValue::Use(got)));
                            self.terminate(Term::Goto(call_fn_blk));
                        }
                        KeyArm::ShapeField(s, idx, field) => {
                            let sty = Ty::Shape(s);
                            let object = self.into_temp(
                                RValue::SumGet {
                                    value: recv.clone(),
                                    ty: sty.clone(),
                                    slot: crate::ty::SumSlot::Desc,
                                },
                                sty.clone(),
                                Repr::F64,
                            );
                            let base = object.local().expect("materialised shape");
                            let load = RValue::Load(Place::Field {
                                base,
                                index: idx as u32,
                                owner: FieldOwner::Shape(s),
                            });
                            self.emit_any_key_value_dispatch(
                                (load, field.ty, field.repr),
                                &recv,
                                Some((&object, &sty)),
                                &pos_args,
                                (fn_out, call_fn_blk, not_fn_blk),
                            );
                        }
                        KeyArm::ShapeGetter(s) => {
                            let sty = Ty::Shape(s);
                            let object = self.into_temp(
                                RValue::SumGet {
                                    value: recv.clone(),
                                    ty: sty.clone(),
                                    slot: crate::ty::SumSlot::Desc,
                                },
                                sty.clone(),
                                Repr::F64,
                            );
                            let getter = self.property_getter(&sty)?;
                            let got = self.user_call(
                                getter,
                                vec![object, key_op.clone(), Operand::Const(Const::Int(1))],
                                Ty::Unknown,
                                Repr::F64,
                            );
                            self.emit(StmtKind::Assign(Place::Local(fn_out), got));
                            self.terminate(Term::Goto(call_fn_blk));
                        }
                        KeyArm::Iface(view) => {
                            let ity = Ty::Iface(view);
                            let object = self.into_temp(
                                RValue::SumGet {
                                    value: recv.clone(),
                                    ty: ity.clone(),
                                    slot: crate::ty::SumSlot::Desc,
                                },
                                ity,
                                Repr::F64,
                            );
                            let got = self.view_index_get(object, view, key_op.clone());
                            let got = self.materialise(got, Ty::Unknown, Repr::F64);
                            self.emit(StmtKind::Assign(Place::Local(fn_out), RValue::Use(got)));
                            self.terminate(Term::Goto(call_fn_blk));
                        }
                        KeyArm::FnStatic(class, fty) => {
                            let object = self.into_temp(
                                RValue::SumGet {
                                    value: recv.clone(),
                                    ty: fty.clone(),
                                    slot: crate::ty::SumSlot::Desc,
                                },
                                fty,
                                Repr::F64,
                            );
                            let static_arms = self.a.static_arms(&class, prop, false, false);
                            if static_arms.is_empty() {
                                let got = self.rt_call(
                                    "ts_function_property_get",
                                    vec![object, key_op.clone(), Operand::Const(Const::Int(1))],
                                    Ty::Unknown,
                                    Repr::F64,
                                );
                                self.emit(StmtKind::Assign(Place::Local(fn_out), got));
                                self.terminate(Term::Goto(call_fn_blk));
                            } else {
                                let through = crate::build::statics::Statics::Value(object.clone(), class);
                                let dispatch_arm = |me: &mut Self, arm: &crate::infer::StaticArm| -> R<()> {
                                    match &arm.target {
                                        crate::infer::StaticTarget::Method(key) => {
                                            if let Some(sig) = me.a.fns.get(key).cloned() {
                                                me.emit_static_method_dispatch_pos(&through, &sig, &pos_args)?;
                                            } else {
                                                let got = me.rt_call(
                                                    "ts_function_property_get",
                                                    vec![
                                                        object.clone(),
                                                        key_op.clone(),
                                                        Operand::Const(Const::Int(1)),
                                                    ],
                                                    Ty::Unknown,
                                                    Repr::F64,
                                                );
                                                me.emit(StmtKind::Assign(Place::Local(fn_out), got));
                                                me.terminate(Term::Goto(call_fn_blk));
                                            }
                                        }
                                        crate::infer::StaticTarget::Global { .. }
                                        | crate::infer::StaticTarget::Slot { .. }
                                        | crate::infer::StaticTarget::Getter(_) => {
                                            let val = me.static_arm_get(&through, arm, Span::default())?;
                                            me.emit_any_key_value_dispatch(
                                                val,
                                                &recv,
                                                None,
                                                &pos_args,
                                                (fn_out, call_fn_blk, not_fn_blk),
                                            );
                                        }
                                        crate::infer::StaticTarget::Setter(_) => {
                                            me.terminate(Term::Goto(not_fn_blk));
                                        }
                                    }
                                    Ok(())
                                };
                                if static_arms.len() == 1 {
                                    dispatch_arm(self, &static_arms[0])?;
                                } else {
                                    let mut last = 0;
                                    for (i, arm) in static_arms.iter().enumerate() {
                                        if arm.classes.len() > static_arms[last].classes.len() {
                                            last = i;
                                        }
                                    }
                                    for (i, arm) in static_arms.iter().enumerate() {
                                        if i == last {
                                            continue;
                                        }
                                        let hit = self.fresh();
                                        for cls_name in &arm.classes {
                                            let entry = self.constructor_entry_of(cls_name);
                                            let is = self.rt_call(
                                                "ts_class_is",
                                                vec![object.clone(), Operand::Const(Const::FnRef(entry))],
                                                Ty::Bool,
                                                Repr::Int,
                                            );
                                            let is = self.into_temp(is, Ty::Bool, Repr::Int);
                                            let next = self.fresh();
                                            self.terminate(Term::If { cond: is, then: hit, else_: next });
                                            self.start(next);
                                        }
                                        let rest = self.fresh();
                                        self.terminate(Term::Goto(rest));
                                        self.start(hit);
                                        dispatch_arm(self, arm)?;
                                        self.start(rest);
                                    }
                                    dispatch_arm(self, &static_arms[last])?;
                                }
                            }
                        }
                        KeyArm::Gen(elem, returned, sent, op) => {
                            let gen_ty = Ty::Gen(
                                Arc::new(elem.clone()),
                                Arc::new(returned.clone()),
                                Arc::new(sent.clone()),
                            );
                            let object = self.into_temp(
                                RValue::SumGet {
                                    value: recv.clone(),
                                    ty: gen_ty.clone(),
                                    slot: crate::ty::SumSlot::Desc,
                                },
                                gen_ty,
                                Repr::F64,
                            );
                            let caller = self.gen_direct_caller(&elem, &returned, &sent, n_pos > 0)?;
                            let call_args = if n_pos > 0 {
                                vec![object, Operand::Const(Const::Int(op)), pos_args[0].clone()]
                            } else {
                                vec![object, Operand::Const(Const::Int(op))]
                            };
                            let rv = self.user_call(caller, call_args, Ty::Unknown, Repr::F64);
                            let res = self.materialise(rv, Ty::Unknown, Repr::F64);
                            self.terminate(Term::Return(Some(res)));
                        }
                        KeyArm::Iter(elem) => {
                            let iter_ty = Ty::Iter(Arc::new(elem.clone()));
                            let object = self.into_temp(
                                RValue::SumGet {
                                    value: recv.clone(),
                                    ty: iter_ty.clone(),
                                    slot: crate::ty::SumSlot::Desc,
                                },
                                iter_ty,
                                Repr::F64,
                            );
                            let caller = self.iter_direct_caller(&elem);
                            let rv = self.user_call(caller, vec![object], Ty::Unknown, Repr::F64);
                            let res = self.materialise(rv, Ty::Unknown, Repr::F64);
                            self.terminate(Term::Return(Some(res)));
                        }
                        KeyArm::GlobalThis => {
                            let rec = self.global_record(&Ty::Unknown)?;
                            let got = self.rt_call(
                                "ts_map_property_get",
                                vec![rec, key_op.clone(), Operand::Const(Const::Int(1))],
                                Ty::Unknown,
                                Repr::F64,
                            );
                            self.emit(StmtKind::Assign(Place::Local(fn_out), got));
                            self.terminate(Term::Goto(call_fn_blk));
                        }
                    }
                }

                if let Some((bb, first_shape)) = open_shape_blk {
                    self.start(bb);
                    let raw_ty = Ty::Shape(first_shape);
                    let raw_op = self.into_temp(
                        RValue::SumGet {
                            value: recv.clone(),
                            ty: Ty::Described,
                            slot: crate::ty::SumSlot::Desc,
                        },
                        raw_ty,
                        Repr::F64,
                    );
                    let raw_local = raw_op.local().expect("materialised shape");
                    let held = crate::infer::rest_ty();
                    let rest_out = self.temp(held.clone(), Repr::F64);
                    let which = self.into_temp(RValue::UnionIndex(raw_op.clone()), Ty::Num, Repr::Int);
                    let read_bb = self.fresh();
                    let layout_arms: Vec<(u32, u32, BlockId)> = open_layouts
                        .into_iter()
                        .filter_map(|w| {
                            let lid = self.a.layout_id(&FieldOwner::Shape(w))?;
                            Some((w, lid, self.fresh()))
                        })
                        .collect();
                    let switch_arms: Vec<(Const, BlockId)> =
                        layout_arms.iter().map(|(_, lid, b)| (Const::Int(i64::from(*lid)), *b)).collect();
                    self.terminate(Term::Switch {
                        scrutinee: which,
                        arms: switch_arms,
                        default: not_fn_blk,
                    });
                    for (w, _, lbb) in layout_arms {
                        self.start(lbb);
                        let index = crate::infer::shape_rest_slot(self.a, w).expect("open layout");
                        let at = self.borrow_temp(RValue::Use(raw_op.clone()), Ty::Shape(w), Repr::F64, raw_local);
                        let at_local = at.local().expect("borrowed shape");
                        let rv = RValue::Load(Place::Field { base: at_local, index, owner: FieldOwner::Shape(w) });
                        self.emit(StmtKind::Assign(Place::Local(rest_out), rv));
                        self.terminate(Term::Goto(read_bb));
                    }
                    self.start(read_bb);
                    let rest = Operand::Copy(Place::Local(rest_out));
                    let has = self.into_temp(
                        RValue::Binary(BinOp::Ne, rest.clone(), Operand::Const(Const::Undef)),
                        Ty::Bool,
                        Repr::Int,
                    );
                    let look = self.fresh();
                    self.terminate(Term::If { cond: has, then: look, else_: not_fn_blk });
                    self.start(look);
                    let record_ty = held.inner().clone();
                    let (record, _, _) = self.convert(RValue::Use(rest), held, Repr::F64, &record_ty, Repr::F64);
                    let record = self.into_temp(record, record_ty, Repr::F64);
                    self.rest_dict_read_into(record, key_op.clone(), fn_out, call_fn_blk);
                }

                // Default described arm: handles all functions with dynamic
                // properties (e.g. `ServiceProto` in Effect) via one check,
                // sharing `fn_prop_blk` with property/prototype-bearing `Ty::Fn`
                // arms switched directly above.
                self.start(desc_default_blk);
                if let Some(fpb) = fn_prop_blk {
                    let is_fn = self.into_temp(
                        RValue::DescIs {
                            value: recv.clone(),
                            ask: crate::mir::DescAsk::Word("function"),
                            tag: desc_tag,
                        },
                        Ty::Bool,
                        Repr::Int,
                    );
                    self.terminate(Term::If { cond: is_fn, then: fpb, else_: not_fn_blk });
                    self.start(fpb);
                    let any_fn = Ty::Fn(Arc::new(crate::ty::FnTy::any_fn()));
                    let fn_obj = self.into_temp(
                        RValue::SumGet {
                            value: recv.clone(),
                            ty: any_fn.clone(),
                            slot: crate::ty::SumSlot::Desc,
                        },
                        any_fn,
                        Repr::F64,
                    );
                    let got = self.rt_call(
                        "ts_function_property_get",
                        vec![fn_obj, key_op, Operand::Const(Const::Int(1))],
                        Ty::Unknown,
                        Repr::F64,
                    );
                    self.emit(StmtKind::Assign(Place::Local(fn_out), got));
                    self.terminate(Term::Goto(call_fn_blk));
                } else {
                    self.terminate(Term::Goto(not_fn_blk));
                }
            }

            if self.reachable.contains(&call_fn_blk) {
                self.start(call_fn_blk);
                if let Some((_, desc_tag)) = desc_slot
                    && has_boxed_fn
                {
                    let fn_val = Operand::Copy(Place::Local(fn_out));
                    let is_fn = self.into_temp(
                        RValue::DescIs {
                            value: fn_val.clone(),
                            ask: crate::mir::DescAsk::Word("function"),
                            tag: desc_tag,
                        },
                        Ty::Bool,
                        Repr::Int,
                    );
                    let invoke_blk = self.fresh();
                    self.terminate(Term::If { cond: is_fn, then: invoke_blk, else_: not_fn_blk });
                    self.start(invoke_blk);
                    let helper = self.unknown_fn_caller(n_pos)?;
                    let mut call_args = Vec::with_capacity(2 + n_pos);
                    call_args.push(fn_val);
                    call_args.push(recv);
                    call_args.extend(pos_args);
                    let rv = self.user_call(helper, call_args, Ty::Unknown, Repr::F64);
                    let res = self.materialise(rv, Ty::Unknown, Repr::F64);
                    self.terminate(Term::Return(Some(res)));
                } else {
                    self.terminate(Term::Goto(not_fn_blk));
                }
            }

            self.start(not_fn_blk);
            let throw = self.rt_call("ts_not_a_function", vec![msg], Ty::Void, Repr::Int);
            self.emit(StmtKind::Eval(throw));
            self.terminate(Term::Unreachable);
            Ok(())
        })();
        self.js_nullable_narrow = prev_js;
        let body = std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int)));
        self.swap_in(saved);
        built?;
        Ok(body)
    }

    /// Outlined positional dynamic-key dispatcher `ts.any.call_method_pos.<n_pos>.<js>`:
    /// avoids `TsArray` packing and `ts.fnadapt` allocation for `TSI_UNK_REC`
    /// records, `Ty::Gen`/`Ty::Iter`, and property-function lookups on any receiver.
    fn any_method_pos_caller(&mut self, n_pos: usize) -> R<String> {
        let js_nullable = self.is_js_nullable_narrow();
        let name = format!("ts.any.call_method_pos.{n_pos}.{}", u8::from(js_nullable));
        if !self.lifted.insert(name.clone()) {
            return Ok(name);
        }
        if self.defer_witnesses {
            self.defer_helper(DeferredHelper::AnyMethodPosCaller { name: name.clone(), n_pos });
            return Ok(name);
        }
        match self.build_any_method_pos_body(&name, n_pos) {
            Ok(body) => {
                self.extra.push(body);
                Ok(name)
            }
            Err(e) => {
                self.lifted.remove(&name);
                Err(e)
            }
        }
    }

    pub(in crate::build) fn build_any_method_pos_body(
        &mut self,
        name: &str,
        n_pos: usize,
    ) -> R<Body> {
        let js_nullable = name.ends_with(".1");
        let saved = self.swap_out();
        let prev_js = self.js_nullable_narrow.replace(js_nullable);
        self.body = Body::new(name.to_string(), (Ty::Unknown, Repr::F64));
        self.body.small = true;
        let recv_l = self.body.new_local(Ty::Unknown, Repr::F64, None);
        let key_l = self.body.new_local(Ty::Str, Repr::F64, None);
        let mut arg_locals = Vec::with_capacity(n_pos);
        for _ in 0..n_pos {
            arg_locals.push(self.body.new_local(Ty::Unknown, Repr::F64, None));
        }
        let msg_l = self.body.new_local(Ty::Str, Repr::F64, None);
        self.body.params.push(recv_l);
        self.body.params.push(key_l);
        self.body.params.extend(arg_locals.iter().copied());
        self.body.params.push(msg_l);
        let entry = self.fresh();
        self.start_entry(entry);
        let built = (|| -> R<()> {
            let recv = Operand::Copy(Place::Local(recv_l));
            let key = Operand::Copy(Place::Local(key_l));
            let pos_args: Vec<Operand> =
                arg_locals.iter().map(|&l| Operand::Copy(Place::Local(l))).collect();
            let msg = Operand::Copy(Place::Local(msg_l));

            // Null / undefined guard matching Node's TypeError.
            self.emit_nullish_method_guard(&recv, &Ty::Unknown, &key);

            let rec_ty = Ty::Dict(Arc::new(Ty::Unknown));
            let rec_slot = self.a.slot_of(&Ty::Unknown, &rec_ty);
            let desc_slot = self.a.slot_of(&Ty::Unknown, &Ty::Described);
            let has_boxed_fn = self
                .all_described_ids()
                .any(|(_, t)| matches!(t, Ty::Fn(_)) && self.desc_allowed(t));

            let fn_out = self.temp(Ty::Unknown, Repr::F64);
            let fb_blk = self.fresh();
            let call_fn_blk = self.fresh();
            let not_fn_blk = self.fresh();
            let rec_blk = rec_slot.map(|_| self.fresh());
            let desc_blk = desc_slot.map(|_| self.fresh());

            let tag = self.into_temp(RValue::SumTag(recv.clone()), Ty::Num, Repr::Int);
            let mut tag_arms: Vec<(Const, BlockId)> = Vec::new();
            if let (Some((_, rtag)), Some(rb)) = (rec_slot, rec_blk) {
                tag_arms.push((Const::Int(i64::from(rtag)), rb));
            }
            if let (Some((_, dtag)), Some(db)) = (desc_slot, desc_blk) {
                tag_arms.push((Const::Int(i64::from(dtag)), db));
            }
            self.terminate(Term::Switch { scrutinee: tag, arms: tag_arms, default: fb_blk });

            if let Some(rb) = rec_blk {
                self.start(rb);
                if has_boxed_fn {
                    let dict = self.into_temp(
                        self.sum_get(&Ty::Unknown, &rec_ty, recv.clone()),
                        rec_ty.clone(),
                        Repr::F64,
                    );
                    let got = self.rt_call(
                        "ts_map_property_get",
                        vec![dict, key.clone(), Operand::Const(Const::Int(1))],
                        Ty::Unknown,
                        Repr::F64,
                    );
                    self.emit(StmtKind::Assign(Place::Local(fn_out), got));
                    self.terminate(Term::Goto(call_fn_blk));
                } else {
                    self.terminate(Term::Goto(not_fn_blk));
                }
            }

            if let Some(db) = desc_blk {
                self.start(db);
                self.desc_switch(
                    &recv,
                    None,
                    fb_blk,
                    |b, t| {
                        matches!(
                            t,
                            Ty::Class(cls)
                                if !b.a.unbuilt_classes.contains(cls)
                                    && b.a.classes.get(cls).is_some_and(|ci| !ci.methods.is_empty())
                        ) || matches!(t, Ty::Gen(..) | Ty::Iter(_))
                    },
                    |b, object, holder| match holder {
                        Ty::Class(cls) => {
                            let Some((caller, target_cls)) = b.class_method_caller(cls)? else {
                                return Ok(());
                            };
                            let (cv, ct, cr) = b.convert(
                                RValue::Use(object),
                                Ty::Class(cls.clone()),
                                Repr::F64,
                                &Ty::Class(target_cls),
                                Repr::F64,
                            );
                            let target_obj = b.materialise(cv, ct, cr);
                            let packed_args = b.into_temp(
                                RValue::Array {
                                    elem: Ty::Unknown,
                                    elem_repr: Repr::F64,
                                    items: pos_args.clone(),
                                    on_stack: false,
                                },
                                Ty::Array(Arc::new(Ty::Unknown)),
                                Repr::F64,
                            );
                            let count = Operand::Const(Const::Int(n_pos as i64));
                            let rv = b.user_call(
                                caller,
                                vec![target_obj, recv.clone(), key.clone(), packed_args, count, msg.clone()],
                                Ty::Unknown,
                                Repr::F64,
                            );
                            let res = b.materialise(rv, Ty::Unknown, Repr::F64);
                            b.terminate(Term::Return(Some(res)));
                            Ok(())
                        }
                        Ty::Gen(elem, returned, sent) => {
                            let op_l = b.temp(Ty::Num, Repr::Int);
                            let dispatch_g = b.fresh();
                            let next_lit = Operand::Const(Const::Str(b.intern("next")));
                            let is_next = b.rt_call("ts_str_eq", vec![key.clone(), next_lit], Ty::Bool, Repr::Int);
                            let is_next = b.into_temp(is_next, Ty::Bool, Repr::Int);
                            let (hit_next, chk_ret) = (b.fresh(), b.fresh());
                            b.terminate(Term::If { cond: is_next, then: hit_next, else_: chk_ret });
                            b.start(hit_next);
                            b.emit(StmtKind::Assign(
                                Place::Local(op_l),
                                RValue::Use(Operand::Const(Const::Int(0))),
                            ));
                            b.terminate(Term::Goto(dispatch_g));
                            b.start(chk_ret);
                            let ret_lit = Operand::Const(Const::Str(b.intern("return")));
                            let is_ret = b.rt_call("ts_str_eq", vec![key.clone(), ret_lit], Ty::Bool, Repr::Int);
                            let is_ret = b.into_temp(is_ret, Ty::Bool, Repr::Int);
                            let (hit_ret, chk_throw) = (b.fresh(), b.fresh());
                            b.terminate(Term::If { cond: is_ret, then: hit_ret, else_: chk_throw });
                            b.start(hit_ret);
                            b.emit(StmtKind::Assign(
                                Place::Local(op_l),
                                RValue::Use(Operand::Const(Const::Int(1))),
                            ));
                            b.terminate(Term::Goto(dispatch_g));
                            b.start(chk_throw);
                            let throw_lit = Operand::Const(Const::Str(b.intern("throw")));
                            let is_throw = b.rt_call("ts_str_eq", vec![key.clone(), throw_lit], Ty::Bool, Repr::Int);
                            let is_throw = b.into_temp(is_throw, Ty::Bool, Repr::Int);
                            let hit_throw = b.fresh();
                            b.terminate(Term::If { cond: is_throw, then: hit_throw, else_: fb_blk });
                            b.start(hit_throw);
                            b.emit(StmtKind::Assign(
                                Place::Local(op_l),
                                RValue::Use(Operand::Const(Const::Int(2))),
                            ));
                            b.terminate(Term::Goto(dispatch_g));
                            b.start(dispatch_g);
                            let caller = b.gen_direct_caller(elem, returned, sent, n_pos > 0)?;
                            let op_val = Operand::Copy(Place::Local(op_l));
                            let call_args = if n_pos > 0 {
                                vec![object, op_val, pos_args[0].clone()]
                            } else {
                                vec![object, op_val]
                            };
                            let rv = b.user_call(caller, call_args, Ty::Unknown, Repr::F64);
                            let res = b.materialise(rv, Ty::Unknown, Repr::F64);
                            b.terminate(Term::Return(Some(res)));
                            Ok(())
                        }
                        Ty::Iter(elem) => {
                            let next_lit = Operand::Const(Const::Str(b.intern("next")));
                            let is_next = b.rt_call("ts_str_eq", vec![key.clone(), next_lit], Ty::Bool, Repr::Int);
                            let is_next = b.into_temp(is_next, Ty::Bool, Repr::Int);
                            let hit_next = b.fresh();
                            b.terminate(Term::If { cond: is_next, then: hit_next, else_: fb_blk });
                            b.start(hit_next);
                            let caller = b.iter_direct_caller(elem);
                            let rv = b.user_call(caller, vec![object], Ty::Unknown, Repr::F64);
                            let res = b.materialise(rv, Ty::Unknown, Repr::F64);
                            b.terminate(Term::Return(Some(res)));
                            Ok(())
                        }
                        _ => Ok(()),
                    },
                )?;
                self.terminate(Term::Goto(fb_blk));
            }

            self.start(fb_blk);
            if has_boxed_fn {
                let getter = self.property_getter(&Ty::Unknown)?;
                let read = self.user_call(
                    getter,
                    vec![recv.clone(), key, Operand::Const(Const::Int(1))],
                    Ty::Unknown,
                    Repr::F64,
                );
                self.emit(StmtKind::Assign(Place::Local(fn_out), read));
                self.terminate(Term::Goto(call_fn_blk));
            } else {
                self.terminate(Term::Goto(not_fn_blk));
            }

            if self.reachable.contains(&call_fn_blk) {
                self.start(call_fn_blk);
                if let Some((_, desc_tag)) = desc_slot
                    && has_boxed_fn
                {
                    let fn_val = Operand::Copy(Place::Local(fn_out));
                    let is_fn = self.into_temp(
                        RValue::DescIs {
                            value: fn_val.clone(),
                            ask: crate::mir::DescAsk::Word("function"),
                            tag: desc_tag,
                        },
                        Ty::Bool,
                        Repr::Int,
                    );
                    let invoke_blk = self.fresh();
                    self.terminate(Term::If { cond: is_fn, then: invoke_blk, else_: not_fn_blk });
                    self.start(invoke_blk);
                    let helper = self.unknown_fn_caller(n_pos)?;
                    let mut call_args = Vec::with_capacity(2 + n_pos);
                    call_args.push(fn_val);
                    call_args.push(recv);
                    call_args.extend(pos_args);
                    let rv = self.user_call(helper, call_args, Ty::Unknown, Repr::F64);
                    let res = self.materialise(rv, Ty::Unknown, Repr::F64);
                    self.terminate(Term::Return(Some(res)));
                } else {
                    self.terminate(Term::Goto(not_fn_blk));
                }
            }

            self.start(not_fn_blk);
            let throw = self.rt_call("ts_not_a_function", vec![msg], Ty::Void, Repr::Int);
            self.emit(StmtKind::Eval(throw));
            self.terminate(Term::Unreachable);
            Ok(())
        })();
        self.js_nullable_narrow = prev_js;
        let body = std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int)));
        self.swap_in(saved);
        built?;
        Ok(body)
    }

    /// Outlined cached dispatcher `ts.gen.direct.<N>` for direct generator calls.
    ///
    /// Handles 0- or 1-argument `next` (`op == 0`), `return` (`op == 1`), and
    /// `throw` (`op == 2`) on a boxed `Ty::Gen` without packing a heap `TsArray`.
    fn gen_direct_caller(
        &mut self,
        elem: &Ty,
        returned: &Ty,
        sent: &Ty,
        has_arg: bool,
    ) -> R<String> {
        let cache_key = format!("\0gen_direct:{has_arg}:{:?}", (elem, returned, sent));
        if let Some(name) = self.class_method_callers.get(&cache_key) {
            return Ok(name.clone());
        }
        let name = format!("ts.gen.direct.{}", self.class_method_callers.len());
        self.class_method_callers.insert(cache_key.clone(), name.clone());
        let gen_ty = Ty::Gen(Arc::new(elem.clone()), Arc::new(returned.clone()), Arc::new(sent.clone()));
        let saved = self.swap_out();
        self.body = Body::new(name.clone(), (Ty::Unknown, Repr::F64));
        self.body.small = true;
        let obj_l = self.body.new_local(gen_ty, Repr::F64, None);
        let op_l = self.body.new_local(Ty::Num, Repr::Int, None);
        self.body.params.extend([obj_l, op_l]);
        let arg0_l = if has_arg {
            let l = self.body.new_local(Ty::Unknown, Repr::F64, None);
            self.body.params.push(l);
            Some(l)
        } else {
            None
        };
        let entry = self.fresh();
        self.start_entry(entry);
        let built = (|| -> R<()> {
            let object = Operand::Copy(Place::Local(obj_l));
            let op = Operand::Copy(Place::Local(op_l));
            let is_next = self.into_temp(
                RValue::Binary(BinOp::Eq, op.clone(), Operand::Const(Const::Int(0))),
                Ty::Bool,
                Repr::Int,
            );
            let (hit_next, not_next) = (self.fresh(), self.fresh());
            self.terminate(Term::If { cond: is_next, then: hit_next, else_: not_next });

            self.start(hit_next);
            if let Some(arg_l) = arg0_l {
                let arg0 = Operand::Copy(Place::Local(arg_l));
                if matches!(sent.inner(), Ty::Never | Ty::Any | Ty::Unknown | Ty::Void) {
                    self.send_to(object.clone(), arg0, &Ty::Unknown, Repr::F64);
                } else {
                    let (rv, t, r) = self.adapt_one(RValue::Use(arg0), Ty::Unknown, sent, Repr::F64);
                    let val = self.materialise(rv, t.clone(), r);
                    self.send_to(object.clone(), val, &t, r);
                }
            }
            let call = self.rt_call("ts_gen_next", vec![object.clone()], Ty::Bool, Repr::Int);
            let res = self.gen_step_unknown(object.clone(), call, elem, returned)?;
            self.terminate(Term::Return(Some(res)));

            self.start(not_next);
            let (bits, ops) = if let Some(arg_l) = arg0_l {
                let arg0 = Operand::Copy(Place::Local(arg_l));
                self.emit(StmtKind::Dup(arg0.clone()));
                let bits = self.into_temp(RValue::ToBits(arg0), Ty::Num, Repr::Int);
                (bits, Operand::Const(Const::ValueOps(Ty::Unknown)))
            } else {
                (Operand::Const(Const::Int(0)), Operand::Const(Const::ValueOps(Ty::Undef)))
            };
            let call = self.rt_call("ts_gen_resume", vec![object.clone(), op, bits, ops], Ty::Bool, Repr::Int);
            let res = self.gen_step_unknown(object, call, elem, returned)?;
            self.terminate(Term::Return(Some(res)));
            Ok(())
        })();
        let body = std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int)));
        self.swap_in(saved);
        if let Err(e) = built {
            self.class_method_callers.remove(&cache_key);
            return Err(e);
        }
        self.extra.push(body);
        Ok(name)
    }

    /// Outlined cached dispatcher `ts.iter.direct.<N>` for direct `next()` calls.
    fn iter_direct_caller(&mut self, elem: &Ty) -> String {
        let cache_key = format!("\0iter_direct:{elem:?}");
        if let Some(name) = self.class_method_callers.get(&cache_key) {
            return name.clone();
        }
        let name = format!("ts.iter.direct.{}", self.class_method_callers.len());
        self.class_method_callers.insert(cache_key, name.clone());
        let iter_ty = Ty::Iter(Arc::new(elem.clone()));
        let saved = self.swap_out();
        self.body = Body::new(name.clone(), (Ty::Unknown, Repr::F64));
        self.body.small = true;
        let obj_l = self.body.new_local(iter_ty, Repr::F64, None);
        self.body.params.push(obj_l);
        let entry = self.fresh();
        self.start_entry(entry);
        let object = Operand::Copy(Place::Local(obj_l));
        let res = self.iter_step_unknown(object, elem);
        self.terminate(Term::Return(Some(res)));
        let body = std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int)));
        self.swap_in(saved);
        self.extra.push(body);
        name
    }

    /// Outlined cached dispatcher `ts.gen.call.<N>` for dynamic `next` / `return` /
    /// `throw` calls on one boxed `Ty::Gen(elem, returned, sent)` type.
    fn gen_method_caller(&mut self, elem: &Ty, returned: &Ty, sent: &Ty) -> R<String> {
        let cache_key = format!("\0gen:{:?}", (elem, returned, sent));
        if let Some(name) = self.class_method_callers.get(&cache_key) {
            return Ok(name.clone());
        }
        let fallback = self.any_call_fallback()?;
        let name = format!("ts.gen.call.{}", self.class_method_callers.len());
        self.class_method_callers.insert(cache_key.clone(), name.clone());
        let gen_ty = Ty::Gen(Arc::new(elem.clone()), Arc::new(returned.clone()), Arc::new(sent.clone()));
        let saved = self.swap_out();
        self.body = Body::new(name.clone(), (Ty::Unknown, Repr::F64));
        self.body.small = true;
        let arr_ty = Ty::Array(Arc::new(Ty::Unknown));
        let obj_l = self.body.new_local(gen_ty, Repr::F64, None);
        let recv_l = self.body.new_local(Ty::Unknown, Repr::F64, None);
        let key_l = self.body.new_local(Ty::Str, Repr::F64, None);
        let args_l = self.body.new_local(arr_ty, Repr::F64, None);
        let count_l = self.body.new_local(Ty::Num, Repr::Int, None);
        let msg_l = self.body.new_local(Ty::Str, Repr::F64, None);
        self.body.params.extend([obj_l, recv_l, key_l, args_l, count_l, msg_l]);
        let entry = self.fresh();
        self.start_entry(entry);
        let built = (|| -> R<()> {
            let object = Operand::Copy(Place::Local(obj_l));
            let recv = Operand::Copy(Place::Local(recv_l));
            let key = Operand::Copy(Place::Local(key_l));
            let args_op = Operand::Copy(Place::Local(args_l));
            let count = Operand::Copy(Place::Local(count_l));
            let msg = Operand::Copy(Place::Local(msg_l));
            self.emit_any_gen_method_dispatch(object, (elem, returned, sent), &key, args_l, &count)?;
            let fb = self.user_call(fallback, vec![recv, key, args_op, count, msg], Ty::Unknown, Repr::F64);
            let res = self.materialise(fb, Ty::Unknown, Repr::F64);
            self.terminate(Term::Return(Some(res)));
            Ok(())
        })();
        let body = std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int)));
        self.swap_in(saved);
        if let Err(e) = built {
            self.class_method_callers.remove(&cache_key);
            return Err(e);
        }
        self.extra.push(body);
        Ok(name)
    }

    /// Outlined cached dispatcher `ts.iter.call.<N>` for dynamic `next` calls on
    /// one boxed `Ty::Iter(elem)` type.
    fn iter_method_caller(&mut self, elem: &Ty) -> R<String> {
        let cache_key = format!("\0iter:{elem:?}");
        if let Some(name) = self.class_method_callers.get(&cache_key) {
            return Ok(name.clone());
        }
        let fallback = self.any_call_fallback()?;
        let name = format!("ts.iter.call.{}", self.class_method_callers.len());
        self.class_method_callers.insert(cache_key.clone(), name.clone());
        let iter_ty = Ty::Iter(Arc::new(elem.clone()));
        let saved = self.swap_out();
        self.body = Body::new(name.clone(), (Ty::Unknown, Repr::F64));
        self.body.small = true;
        let arr_ty = Ty::Array(Arc::new(Ty::Unknown));
        let obj_l = self.body.new_local(iter_ty, Repr::F64, None);
        let recv_l = self.body.new_local(Ty::Unknown, Repr::F64, None);
        let key_l = self.body.new_local(Ty::Str, Repr::F64, None);
        let args_l = self.body.new_local(arr_ty, Repr::F64, None);
        let count_l = self.body.new_local(Ty::Num, Repr::Int, None);
        let msg_l = self.body.new_local(Ty::Str, Repr::F64, None);
        self.body.params.extend([obj_l, recv_l, key_l, args_l, count_l, msg_l]);
        let entry = self.fresh();
        self.start_entry(entry);
        let built = (|| -> R<()> {
            let object = Operand::Copy(Place::Local(obj_l));
            let recv = Operand::Copy(Place::Local(recv_l));
            let key = Operand::Copy(Place::Local(key_l));
            let args_op = Operand::Copy(Place::Local(args_l));
            let count = Operand::Copy(Place::Local(count_l));
            let msg = Operand::Copy(Place::Local(msg_l));
            self.emit_any_iter_method_dispatch(object, elem, &key)?;
            let fb = self.user_call(fallback, vec![recv, key, args_op, count, msg], Ty::Unknown, Repr::F64);
            let res = self.materialise(fb, Ty::Unknown, Repr::F64);
            self.terminate(Term::Return(Some(res)));
            Ok(())
        })();
        let body = std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int)));
        self.swap_in(saved);
        if let Err(e) = built {
            self.class_method_callers.remove(&cache_key);
            return Err(e);
        }
        self.extra.push(body);
        Ok(name)
    }

    /// Dynamic `next` / `return` / `throw` dispatch on a boxed `Ty::Gen`
    /// inside `ts.any.call_method`. Unmatched keys leave the current block
    /// open so `desc_switch` jumps cleanly to the fallback block.
    fn emit_any_gen_method_dispatch(
        &mut self,
        object: Operand,
        generator: (&Ty, &Ty, &Ty),
        key: &Operand,
        args_l: LocalId,
        count: &Operand,
    ) -> R<()> {
        let (elem, returned, sent) = generator;
        let next_lit = Operand::Const(Const::Str(self.intern("next")));
        let is_next = self.rt_call("ts_str_eq", vec![key.clone(), next_lit], Ty::Bool, Repr::Int);
        let is_next = self.into_temp(is_next, Ty::Bool, Repr::Int);
        let (hit_next, after_next) = (self.fresh(), self.fresh());
        self.terminate(Term::If { cond: is_next, then: hit_next, else_: after_next });
        self.start(hit_next);
        {
            let has_arg = self.into_temp(
                RValue::Binary(BinOp::Gt, count.clone(), Operand::Const(Const::Int(0))),
                Ty::Bool,
                Repr::Int,
            );
            let (send_b, step_b) = (self.fresh(), self.fresh());
            self.terminate(Term::If { cond: has_arg, then: send_b, else_: step_b });
            self.start(send_b);
            let arg0 = self.into_temp(
                RValue::Load(Place::Index { base: args_l, index: Box::new(Operand::Const(Const::Int(0))) }),
                Ty::Unknown,
                Repr::F64,
            );
            // Forward the raw `Ty::Unknown` word when `sent` is `never`/`any`/`unknown`/`void`
            // (e.g. `Effect.gen` declares `Generator<Eff, AEff, never>` and forwards it via
            // `ts_gen_forward_sent` into `Effect[Symbol.iterator]`'s `yield this`).
            if matches!(sent.inner(), Ty::Never | Ty::Any | Ty::Unknown | Ty::Void) {
                self.send_to(object.clone(), arg0, &Ty::Unknown, Repr::F64);
            } else {
                let (rv, t, r) = self.adapt_one(RValue::Use(arg0), Ty::Unknown, sent, Repr::F64);
                let val = self.materialise(rv, t.clone(), r);
                self.send_to(object.clone(), val, &t, r);
            }
            self.terminate(Term::Goto(step_b));
            self.start(step_b);
            let call = self.rt_call("ts_gen_next", vec![object.clone()], Ty::Bool, Repr::Int);
            let res = self.gen_step_unknown(object.clone(), call, elem, returned)?;
            self.terminate(Term::Return(Some(res)));
        }
        self.start(after_next);

        for (method, how) in [("return", 1i64), ("throw", 2i64)] {
            let lit = Operand::Const(Const::Str(self.intern(method)));
            let eq = self.rt_call("ts_str_eq", vec![key.clone(), lit], Ty::Bool, Repr::Int);
            let eq = self.into_temp(eq, Ty::Bool, Repr::Int);
            let (hit, after) = (self.fresh(), self.fresh());
            self.terminate(Term::If { cond: eq, then: hit, else_: after });
            self.start(hit);
            let has_arg = self.into_temp(
                RValue::Binary(BinOp::Gt, count.clone(), Operand::Const(Const::Int(0))),
                Ty::Bool,
                Repr::Int,
            );
            let bits_l = self.temp(Ty::Num, Repr::Int);
            let ops_l = self.temp(Ty::Undef, Repr::F64);
            let (with_arg, no_arg, join_arg) = (self.fresh(), self.fresh(), self.fresh());
            self.terminate(Term::If { cond: has_arg, then: with_arg, else_: no_arg });

            self.start(with_arg);
            let arg0 = self.into_temp(
                RValue::Load(Place::Index { base: args_l, index: Box::new(Operand::Const(Const::Int(0))) }),
                Ty::Unknown,
                Repr::F64,
            );
            if arg0.local().is_some_and(|l| crate::own::table::runtime_counts(&self.body.locals[l as usize].ty)) {
                self.emit(StmtKind::Dup(arg0.clone()));
            }
            let bits = self.into_temp(RValue::ToBits(arg0), Ty::Num, Repr::Int);
            self.emit(StmtKind::Assign(Place::Local(bits_l), RValue::Use(bits)));
            self.emit(StmtKind::Assign(
                Place::Local(ops_l),
                RValue::Use(Operand::Const(Const::ValueOps(Ty::Unknown))),
            ));
            self.terminate(Term::Goto(join_arg));

            self.start(no_arg);
            self.emit(StmtKind::Assign(Place::Local(bits_l), RValue::Use(Operand::Const(Const::Int(0)))));
            self.emit(StmtKind::Assign(
                Place::Local(ops_l),
                RValue::Use(Operand::Const(Const::ValueOps(Ty::Undef))),
            ));
            self.terminate(Term::Goto(join_arg));

            self.start(join_arg);
            let call = self.rt_call(
                "ts_gen_resume",
                vec![
                    object.clone(),
                    Operand::Const(Const::Int(how)),
                    Operand::Copy(Place::Local(bits_l)),
                    Operand::Copy(Place::Local(ops_l)),
                ],
                Ty::Bool,
                Repr::Int,
            );
            let res = self.gen_step_unknown(object.clone(), call, elem, returned)?;
            self.terminate(Term::Return(Some(res)));
            self.start(after);
        }
        Ok(())
    }

    /// Dynamic `next` dispatch on a boxed `Ty::Iter` inside
    /// `ts.any.call_method`. Unmatched keys leave the current block open so
    /// `desc_switch` jumps cleanly to the fallback block.
    fn emit_any_iter_method_dispatch(
        &mut self,
        object: Operand,
        elem: &Ty,
        key: &Operand,
    ) -> R<()> {
        let next_lit = Operand::Const(Const::Str(self.intern("next")));
        let is_next = self.rt_call("ts_str_eq", vec![key.clone(), next_lit], Ty::Bool, Repr::Int);
        let is_next = self.into_temp(is_next, Ty::Bool, Repr::Int);
        let (hit_next, after_next) = (self.fresh(), self.fresh());
        self.terminate(Term::If { cond: is_next, then: hit_next, else_: after_next });
        self.start(hit_next);
        let res = self.iter_step_unknown(object, elem);
        self.terminate(Term::Return(Some(res)));
        self.start(after_next);
        Ok(())
    }

    /// Class methods and callable fields reachable through every member of an
    /// object union (`Ty::Union` or `Ty::Sum`), including mixed `Class | Shape`
    /// and `Class | Iface` unions.
    fn union_callables(&self, ty: &Ty, name: &str) -> Option<Vec<(Ty, UnionCallable)>> {
        let members: Vec<Ty> = match ty.inner() {
            Ty::Sum(i) => self.a.sums.get(*i as usize)?.members.clone(),
            Ty::Union(i) => {
                let info = self.a.unions.get(*i as usize)?;
                if info.tag == name {
                    return None;
                }
                info.members.iter().map(|(_, o)| self.a.member_ty(o)).collect()
            }
            _ => return None,
        };
        if members.is_empty() {
            return None;
        }
        let mut out = Vec::with_capacity(members.len());
        for member in members {
            let entry = match member.inner() {
                Ty::Class(class) => {
                    if !self.a.class_member_visible(class, name) {
                        return None;
                    }
                    let ci = self.a.classes.get(class)?;
                    if let Some((_, f)) = ci.field(name)
                        && let Ty::Fn(ft) = f.ty.inner()
                    {
                        UnionCallable::Field(Arc::clone(ft), f.ty.is_opt())
                    } else if let Some(sig) = ci.methods.get(name) {
                        UnionCallable::Method(Box::new(sig.clone()))
                    } else if let Some((_, f)) = self.a.proto_slot(class, name)
                        && let Ty::Fn(ft) = f.ty.inner()
                    {
                        UnionCallable::Field(Arc::clone(ft), f.ty.is_opt())
                    } else {
                        return None;
                    }
                }
                Ty::Shape(i) | Ty::Iface(i) => {
                    let f = self.a.shapes.get(*i as usize)?.field(name)?.1;
                    let Ty::Fn(ft) = f.ty.inner() else { return None };
                    UnionCallable::Field(Arc::clone(ft), f.ty.is_opt())
                }
                Ty::Fn(sig) => {
                    let props = sig.properties?;
                    let f = self.a.shapes.get(props as usize)?.field(name)?.1;
                    let Ty::Fn(ft) = f.ty.inner() else { return None };
                    UnionCallable::Field(Arc::clone(ft), f.ty.is_opt())
                }
                _ => return None,
            };
            out.push((member, entry));
        }
        // Let `call_field` handle homogeneous `Ty::Union` callable fields directly
        // via a single `union_field` read + closure call.
        if matches!(ty.inner(), Ty::Union(_)) {
            let mut common: Option<Ty> = None;
            let mut all_same_field = true;
            for (member, entry) in &out {
                let has_own_field = matches!(member, Ty::Shape(_))
                    || matches!(
                        member,
                        Ty::Class(c) if self.a.classes.get(c).is_some_and(|ci| ci.field(name).is_some())
                    );
                match entry {
                    UnionCallable::Field(ft, false) if has_own_field => {
                        let fty = Ty::Fn(Arc::clone(ft));
                        match &common {
                            None => common = Some(fty),
                            Some(t) if *t == fty => {}
                            Some(t) => match crate::ty::same_but_receiver(t, &fty) {
                                Some(c) => common = Some(c),
                                None => {
                                    all_same_field = false;
                                    break;
                                }
                            },
                        }
                    }
                    _ => {
                        all_same_field = false;
                        break;
                    }
                }
            }
            if all_same_field {
                return None;
            }
        }
        Some(out)
    }

    /// Call a method on a receiver that has already been evaluated.
    pub(in crate::build) fn method_on(
        &mut self,
        receiver: (Operand, Ty, Repr),
        prop: &str,
        c: &'a CallExpression<'a>,
        ty: Ty,
        repr: Repr,
        span: Span,
    ) -> R<(RValue, Ty, Repr)> {
        let (recv, ot, recv_repr) = receiver;
        let prop = prop.to_string();
        // A literal type is its primitive at run time, so the surface it calls
        // is the primitive's. `member_on` reads it the same way, and without
        // it a `"*"` narrowed out of a sum had `toUpperCase` on no arm at all.
        let base = ot.inner().widen_lits();
        // A class over a runtime value leaves what it does not declare to the
        // value, which is this same pointer: `dispatchEvent` on a subclass of
        // `EventTarget` is the runtime's own.
        let base = crate::infer::Infer::member_receiver(self.a, base, &prop);
        let m_span = span;
        if self.a.publish_guarded(&base) {
            self.publish_guard_mutator(recv.clone(), &base, &prop);
        }

        let described_recv = matches!(base, Ty::Unknown | Ty::Any)
            || matches!(base, Ty::Sum(u) if self.a.sums.get(u as usize)
                .is_some_and(|s| s.members.contains(&Ty::Described)));
        if described_recv
            && let Some(results) = self.a.described_calls.get(&(self.scope, c.node_id())).cloned()
        {
            let (recv, base_ty) = if matches!(base, Ty::Unknown | Ty::Any) {
                (recv, base)
            } else {
                let (urv, ut, ur) = self.convert(RValue::Use(recv), ot, recv_repr, &Ty::Unknown, Repr::F64);
                (self.materialise(urv, ut, ur), Ty::Unknown)
            };
            return self.described_call((recv, &base_ty), &prop, c, results, ty, repr);
        }
        if described_recv && self.a.any_calls.contains(&(self.scope, c.node_id())) {
            let recv = if matches!(base, Ty::Unknown | Ty::Any) {
                recv
            } else {
                let (urv, ut, ur) = self.convert(RValue::Use(recv), ot, recv_repr, &Ty::Unknown, Repr::F64);
                self.materialise(urv, ut, ur)
            };
            return self.described_call((recv, &Ty::Unknown), &prop, c, Vec::new(), ty, repr);
        }
        if matches!(base, Ty::Sum(_) | Ty::Union(_))
            && self.a.array_union_calls.contains(&(self.scope, c.node_id()))
        {
            let answer = ty.clone();
            return self.dispatch_members(recv, &base, ty, repr, span, |b, value, member| {
                b.method_on((value, member, Repr::F64), &prop, c, answer.clone(), repr, span)
            });
        }
        if matches!(base, Ty::Sum(_) | Ty::Union(_))
            && let Some(results) = self.a.union_calls.get(&c.node_id()).cloned()
        {
            let out_unknown = matches!(ty.inner(), Ty::Unknown | Ty::Any);
            return self.dispatch_members(recv, &base, ty, repr, span, |b, value, member| {
                let Some((_, result)) = results.iter().find(|(m, _)| *m == member) else {
                    return err(b.file, span, format!("`{prop}` was not typed on `{member}`"));
                };
                let recv_base = crate::infer::Infer::member_receiver(b.a, member.inner().widen_lits(), &prop);
                if crate::api::method(&recv_base, &prop)
                    .is_some_and(|m| matches!(m.lower, crate::api::Lower::Refused(_)))
                {
                    let refuse = b.rt_call("ts_unknown_opaque", vec![], Ty::Void, Repr::Int);
                    b.emit(StmtKind::Eval(refuse));
                    b.terminate(Term::Unreachable);
                    let after = b.fresh();
                    b.start(after);
                    return Ok((RValue::Use(zero_of(result, Repr::F64)), result.clone(), Repr::F64));
                }
                let arm_ty = if out_unknown && b.prefer_unknown_step(&member, &prop, &Ty::Unknown) {
                    Ty::Unknown
                } else {
                    result.clone()
                };
                b.method_on((value, member, Repr::F64), &prop, c, arm_ty, Repr::F64, span)
            });
        }
        if let Some(callables) = self.union_callables(&base, &prop) {
            return self.dispatch_members(recv, &base, ty, repr, span, |b, value, member| {
                let (_, callable) = callables
                    .iter()
                    .find(|(t, _)| *t == member)
                    .expect("checked union member");
                match callable {
                    UnionCallable::Method(sig) => {
                        let result = sig.call_result();
                        let result_repr =
                            if sig.is_async || sig.is_generator { Repr::F64 } else { sig.ret_repr };
                        let recv_base = crate::infer::Infer::member_receiver(b.a, member.inner().widen_lits(), &prop);
                        if crate::api::method(&recv_base, &prop)
                            .is_some_and(|m| matches!(m.lower, crate::api::Lower::Refused(_)))
                        {
                            let refuse = b.rt_call("ts_unknown_opaque", vec![], Ty::Void, Repr::Int);
                            b.emit(StmtKind::Eval(refuse));
                            b.terminate(Term::Unreachable);
                            let after = b.fresh();
                            b.start(after);
                            return Ok((RValue::Use(zero_of(&result, result_repr)), result, result_repr));
                        }
                        b.method_on((value, member, Repr::F64), &prop, c, result, result_repr, span)
                    }
                    UnionCallable::Field(ft, is_opt) => {
                        let arm_ret = if *is_opt && c.optional {
                            ft.ret.clone().opt()
                        } else {
                            b.a.narrow_call
                                .get(&(b.scope, c.node_id()))
                                .cloned()
                                .unwrap_or_else(|| ft.ret.clone())
                        };
                        if *is_opt && c.optional {
                            if let Ty::Iface(i) = member.inner().clone() {
                                let here = b.view_member_present(value.clone(), i, &prop);
                                let out = b.temp(arm_ret.clone(), Repr::F64);
                                let (present, absent, join) = (b.fresh(), b.fresh(), b.fresh());
                                b.terminate(Term::If { cond: here, then: present, else_: absent });
                                b.start(present);
                                let (rv, t, r) = b.method_on(
                                    (value, member, Repr::F64),
                                    &prop,
                                    c,
                                    ft.ret.clone(),
                                    Repr::F64,
                                    span,
                                )?;
                                let (rv, _, _) = b.convert(rv, t, r, &arm_ret, Repr::F64);
                                b.emit(StmtKind::Assign(Place::Local(out), rv));
                                b.terminate(Term::Goto(join));
                                b.start(absent);
                                let (rv, _, _) = b.convert(
                                    RValue::Use(Operand::Const(Const::Undef)),
                                    Ty::Undef,
                                    Repr::F64,
                                    &arm_ret,
                                    Repr::F64,
                                );
                                b.emit(StmtKind::Assign(Place::Local(out), rv));
                                b.terminate(Term::Goto(join));
                                b.start(join);
                                return Ok((
                                    RValue::Use(Operand::Copy(Place::Local(out))),
                                    arm_ret,
                                    Repr::F64,
                                ));
                            }
                            if let Some((fval, fty, frepr)) =
                                b.named_field_value(&value, member.inner(), &prop, span)?
                            {
                                let held = b.materialise(fval, fty.clone(), frepr);
                                let nullish = b.is_nullish(held.clone(), &fty);
                                let out = b.temp(arm_ret.clone(), Repr::F64);
                                let (absent, present, join) = (b.fresh(), b.fresh(), b.fresh());
                                b.terminate(Term::If {
                                    cond: nullish,
                                    then: absent,
                                    else_: present,
                                });
                                b.start(present);
                                let (mut args, count) = b.closure_args(c, ft)?;
                                b.with_receiver(&mut args, ft, value, &member);
                                let rv = b.closure_call_n(
                                    Callee::Closure(held),
                                    args,
                                    count,
                                    ft.ret.clone(),
                                    Repr::F64,
                                );
                                let (rv, _, _) =
                                    b.convert(rv, ft.ret.clone(), Repr::F64, &arm_ret, Repr::F64);
                                b.emit(StmtKind::Assign(Place::Local(out), rv));
                                b.terminate(Term::Goto(join));
                                b.start(absent);
                                let (rv, _, _) = b.convert(
                                    RValue::Use(Operand::Const(Const::Undef)),
                                    Ty::Undef,
                                    Repr::F64,
                                    &arm_ret,
                                    Repr::F64,
                                );
                                b.emit(StmtKind::Assign(Place::Local(out), rv));
                                b.terminate(Term::Goto(join));
                                b.start(join);
                                return Ok((
                                    RValue::Use(Operand::Copy(Place::Local(out))),
                                    arm_ret,
                                    Repr::F64,
                                ));
                            }
                        }
                        let recv_base = crate::infer::Infer::member_receiver(b.a, member.inner().widen_lits(), &prop);
                        if crate::api::method(&recv_base, &prop)
                            .is_some_and(|m| matches!(m.lower, crate::api::Lower::Refused(_)))
                        {
                            let refuse = b.rt_call("ts_unknown_opaque", vec![], Ty::Void, Repr::Int);
                            b.emit(StmtKind::Eval(refuse));
                            b.terminate(Term::Unreachable);
                            let after = b.fresh();
                            b.start(after);
                            return Ok((RValue::Use(zero_of(&arm_ret, Repr::F64)), arm_ret, Repr::F64));
                        }
                        b.method_on((value, member, Repr::F64), &prop, c, arm_ret, Repr::F64, span)
                    }
                }
            });
        }
        // A method on an object the addon made, which is the same call its
        // free exports are with the receiver handed over as `this`.
        if let Ty::Addon(cname) = &base {
            let cname = cname.clone();
            return crate::build::lower::napi::method(self, recv, &cname, &prop, c, m_span);
        }
        // A pattern's members and the string members that take one, which are
        // not in the table because what they lower to is the matcher emitted
        // for that pattern.
        if let Some(r) = self.regex_method(&recv, &base, &prop, c, ty.clone(), repr, m_span)? {
            return Ok(r);
        }
        // The table decides both halves. A member that lowers to a helper goes
        // through `table_method`; one whose lowering is control flow names it
        // on the line that declares it, which is what used to be a `match` on
        // the receiver's type here with an arm per surface.
        if let Some(m) = crate::api::method(&base, &prop) {
            return match m.lower {
                crate::api::Lower::Custom(f) => f(
                    self,
                    crate::build::lower::Cx {
                        member: m,
                        call: c,
                        recv: Some(recv),
                        recv_ty: base,
                        recv_repr,
                        ty,
                        repr,
                        span: m_span,
                        visible: None,
                    },
                ),
                crate::api::Lower::Args(f) => {
                    let passed = if self.pre_eval_args.is_empty() {
                        Self::written_args(c, None)
                    } else {
                        Self::written_args(c, None)
                            .into_iter()
                            .map(|p| match p {
                                crate::build::lower::Passed::Written(e) => {
                                    if let Some((op, t, r)) = self.pre_eval_args.get(&e.node_id()).cloned() {
                                        crate::build::lower::Passed::Held(op, t, r)
                                    } else {
                                        crate::build::lower::Passed::Written(e)
                                    }
                                }
                                other => other,
                            })
                            .collect()
                    };
                    f(
                        self,
                        crate::build::lower::Args {
                            member: m,
                            passed,
                            recv: Some(recv),
                            recv_ty: base,
                            ty,
                            repr,
                            span: m_span,
                        },
                    )
                }
                _ => self.table_method(m, recv, &base, c, ty, repr, m_span),
            };
        }

        // A member the program added to that surface. One direct call with
        // the receiver as its first argument, which is what a method on a
        // class already is: there is no prototype object here to look one up
        // on, and the assignment that gave it a body emitted nothing.
        let ext = self
            .a
            .ext_at(self.scope, c.node_id())
            .or_else(|| self.a.extension(&base, &prop))
            .cloned();
        if let Some(sig) = ext {
            // The receiver crosses as a double where it is a number, which is
            // what the signature says and what the body was built for. It is
            // the one operand `args_for` cannot coerce, `this` being no
            // parameter of the declaration.
            let recv = match recv_repr {
                Repr::F64 => recv,
                r => {
                    let (rv, t, rr) =
                        self.convert(RValue::Use(recv), base.clone(), r, &base, Repr::F64);
                    self.materialise(rv, t, rr)
                }
            };
            let mut args = vec![recv];
            args.extend(self.args_for(c, &sig)?);
            let rv = self.user_call(sig.ll_name.clone(), args, ty.clone(), repr);
            return Ok((rv, ty, repr));
        }

        // What the table does not name. `map`, `reduce` and the rest of the
        // chain are here rather than in it because fusion decides them: a
        // chain becomes one loop and no member of it is lowered on its own.
        // Builtin types that didn't match their own surface table (`api::method`
        // above) inherit `Object.prototype` methods (`hasOwnProperty`,
        // `propertyIsEnumerable`, `toString`, `valueOf`). Shapes, classes, and
        // interfaces check their own fields/methods below before falling back.
        if !matches!(base, Ty::Shape(_) | Ty::Class(_) | Ty::Iface(_) | Ty::Union(_) | Ty::Sum(_))
            && let Some(m) = crate::api::object_proto_method(&base, &prop)
            && let crate::api::Lower::Custom(f) = m.lower
        {
            return f(
                self,
                crate::build::lower::Cx {
                    member: m,
                    call: c,
                    recv: Some(recv),
                    recv_ty: base,
                    recv_repr,
                    ty,
                    repr,
                    span: m_span,
                    visible: None,
                },
            );
        }
        match &base {
            Ty::Array(elem) => {
                let e = (**elem).clone();
                return self.array_method(&prop, recv, &e, c, ty, repr, m_span);
            }
            Ty::ArrayMin(arr, _) => {
                if let Ty::Array(elem) = arr.inner() {
                    let e = (**elem).clone();
                    return self.array_method(&prop, recv, &e, c, ty, repr, m_span);
                }
            }
            Ty::OpenTuple(o) => {
                if let Ty::Array(elem) = o.array.inner() {
                    let e = (**elem).clone();
                    return self.array_method(&prop, recv, &e, c, ty, repr, m_span);
                }
            }
            Ty::TypedArray(_) => {
                return self.bytes_method(&prop, recv, c, ty, repr, m_span);
            }
            Ty::Map(..) | Ty::Set(_) => {
                return self.collection_method(&prop, recv, &base, c, ty, repr, m_span)
            }
            Ty::Iter(elem) => {
                let e = (**elem).clone();
                if prop == "next" {
                    if matches!(ty.inner(), Ty::Unknown | Ty::Any) && self.can_iter_step_unknown(&e) {
                        let res = self.iter_step_unknown(recv, &e);
                        return Ok(self.convert(RValue::Use(res), Ty::Unknown, Repr::F64, &ty, repr));
                    }
                    return self.iter_next(recv, e, ty);
                }
                // `flatMap` is the one helper that is not a stage in the fused
                // loop, an inner walk per element being a second loop rather
                // than a step in this one. Its receiver is already lowered
                // here, which is the whole difference: everything else was
                // planned before that happened.
                return self.iter_flat_map(recv, &e, c, ty, repr, m_span);
            }
            Ty::Gen(elem, returned, sent) => {
                if prop == "return" || prop == "throw" {
                    let (elem, returned) = ((**elem).clone(), (**returned).clone());
                    let arg = c.arguments.first().and_then(|a| a.as_expression());
                    let how = if prop == "return" { 1 } else { 2 };
                    if matches!(ty.inner(), Ty::Unknown | Ty::Any)
                        && self.can_gen_step_unknown(&elem, &returned)
                    {
                        let (bits, ops) = match arg {
                            Some(arg) => {
                                let (rv, t, r) = if let Some((op, at, ar)) =
                                    self.pre_eval_args.get(&arg.node_id()).cloned()
                                {
                                    if how == 1 {
                                        self.convert(
                                            RValue::Use(op),
                                            at,
                                            ar,
                                            &returned.generator_end(),
                                            Repr::F64,
                                        )
                                    } else {
                                        (RValue::Use(op), at, ar)
                                    }
                                } else if how == 1 {
                                    self.expr_as(arg, &returned.generator_end(), Repr::F64)?
                                } else {
                                    self.expr(arg)?
                                };
                                let value = self.owned(rv, t.clone(), r);
                                let value = self.coerce(value, t.clone(), r, Repr::F64);
                                if value.local().is_some_and(|l| {
                                    crate::own::table::runtime_counts(&self.body.locals[l as usize].ty)
                                }) {
                                    self.emit(StmtKind::Dup(value.clone()));
                                }
                                let bits = self.into_temp(RValue::ToBits(value), Ty::Num, Repr::Int);
                                (bits, Operand::Const(Const::ValueOps(t)))
                            }
                            None => (
                                Operand::Const(Const::Int(0)),
                                Operand::Const(Const::ValueOps(Ty::Undef)),
                            ),
                        };
                        let call = self.rt_call(
                            "ts_gen_resume",
                            vec![recv.clone(), Operand::Const(Const::Int(i64::from(how))), bits, ops],
                            Ty::Bool,
                            Repr::Int,
                        );
                        let res = self.gen_step_unknown(recv, call, &elem, &returned)?;
                        return Ok(self.convert(RValue::Use(res), Ty::Unknown, Repr::F64, &ty, repr));
                    }
                    return self.gen_resume(recv, (&elem, &returned), how, arg, ty);
                }
                if prop != "next" {
                    return err(self.file, m_span, format!("`{base}` has no method `{prop}`"));
                }
                let (elem, returned, sent) = ((**elem).clone(), (**returned).clone(), (**sent).clone());
                let arg = c.arguments.first().and_then(|a| a.as_expression());
                if matches!(ty.inner(), Ty::Unknown | Ty::Any)
                    && self.can_gen_step_unknown(&elem, &returned)
                {
                    if let Some(arg) = arg {
                        let want = if matches!(sent.inner(), Ty::Never | Ty::Any | Ty::Unknown | Ty::Void) {
                            Ty::Unknown
                        } else {
                            sent.clone()
                        };
                        let (rv, t, r) = if let Some((op, at, ar)) =
                            self.pre_eval_args.get(&arg.node_id()).cloned()
                        {
                            self.convert(RValue::Use(op), at, ar, &want, Repr::F64)
                        } else {
                            self.expr_as(arg, &want, Repr::F64)?
                        };
                        let value = self.owned(rv, t.clone(), r);
                        self.send_to(recv.clone(), value, &t, r);
                    }
                    let call = self.rt_call("ts_gen_next", vec![recv.clone()], Ty::Bool, Repr::Int);
                    let res = self.gen_step_unknown(recv, call, &elem, &returned)?;
                    return Ok(self.convert(RValue::Use(res), Ty::Unknown, Repr::F64, &ty, repr));
                }
                return self.gen_next(recv, (&elem, &returned, &sent), arg, ty);
            }
            Ty::Group(elem) => {
                let e = (**elem).clone();
                match prop.as_str() {
                    "spawn" => {
                        let want = Ty::Fn(Arc::new(crate::ty::FnTy::new(
                            vec![],
                            Ty::Promise(Arc::new(e.clone())),
                        )));
                        let args = self.args_as(c, std::slice::from_ref(&want), &[Repr::F64])?;
                        let Some(f) = args.into_iter().next() else {
                            return err(self.file, m_span, "`spawn` needs a function to run");
                        };
                        // Armed before the call and taken down by `ts_group_add`
                        // either way: the task the closure starts is adopted by
                        // the group rather than by whoever called `spawn`, so it
                        // outlives the body that spawned it and is still
                        // reachable when the group is joined.
                        let arm = self.rt_call(
                            "ts_group_spawning",
                            vec![recv.clone()],
                            Ty::Void,
                            Repr::Int,
                        );
                        self.emit(StmtKind::Eval(arm));
                        let pty = Ty::Promise(Arc::new(e));
                        let call =
                            self.closure_call(Callee::Closure(f), Vec::new(), 0, pty.clone(), Repr::F64);
                        let p = self.materialise(call, pty, Repr::F64);
                        let rv = self.rt_call("ts_group_add", vec![recv, p], Ty::Void, Repr::Int);
                        return Ok((rv, Ty::Void, Repr::Int));
                    }
                    "collect" => {
                        let arr = Ty::Array(Arc::new(e));
                        let got = self.rt_call("ts_group_collect", vec![recv], arr.clone(), Repr::F64);
                        let v = self.materialise(got, arr.clone(), Repr::F64);
                        // The results are in hand and the signature says a
                        // promise, so one is made around them. The promise
                        // takes a reference of its own and the local dies here,
                        // which is the ordinary shape rather than a hand-over.
                        let pty = Ty::Promise(Arc::new(arr.clone()));
                        let rv = self.rt_call(
                            "ts_promise_resolved_obj",
                            vec![v, Operand::Const(Const::ElemOps(arr))],
                            pty.clone(),
                            Repr::F64,
                        );
                        return Ok((rv, pty, Repr::F64));
                    }
                    _ => {
                        return err(self.file, m_span, format!("`{base}` has no method `{prop}`"))
                    }
                }
            }
            // The two names the arms answer, and nothing else: a signal's
            // listener is a member of `src/api/signal.rs` and is lowered
            // through `lower::event::on` like every other one.
            Ty::Controller | Ty::Signal
                if matches!(prop.as_str(), "abort" | "throwIfAborted") =>
            {
                match prop.as_str() {
                    "abort" => {
                        let want = Ty::Class("Error".into());
                        if c.arguments.is_empty() {
                            let rv = self.rt_call("ts_signal_abort_default", vec![recv], Ty::Void, Repr::Int);
                            return Ok((rv, Ty::Void, Repr::Int));
                        }
                        let args = self.args_as(c, std::slice::from_ref(&want), &[Repr::F64])?;
                        let Some(reason) = args.into_iter().next() else {
                            return err(self.file, m_span, "`abort` needs a reason");
                        };
                        let rv = self.rt_call(
                            "ts_signal_abort",
                            vec![recv, reason, Operand::Const(Const::ElemOps(want))],
                            Ty::Void,
                            Repr::Int,
                        );
                        return Ok((rv, Ty::Void, Repr::Int));
                    }
                    // Standard where it throws, and the point at which the
                    // running task says this signal governs it. See the
                    // runtime's cancellation section for why that is here
                    // rather than at every `await` in a function that happens
                    // to take a signal.
                    "throwIfAborted" => {
                        let rv = self.rt_call("ts_signal_check", vec![recv], Ty::Void, Repr::Int);
                        return Ok((rv, Ty::Void, Repr::Int));
                    }
                    _ => {
                        return err(self.file, m_span, format!("`{base}` has no method `{prop}`"))
                    }
                }
            }
            Ty::StreamReader(elem) if prop == "read" => {
                let e = (**elem).clone();
                return self.agen_next(recv, e, ty, repr, m_span, StepPair::READER);
            }
            Ty::AsyncGen(elem) => {
                let e = (**elem).clone();
                return match prop.as_str() {
                    "next" => self.agen_next(recv, e, ty, repr, m_span, StepPair::AGEN),
                    "return" | "throw" => {
                        let arg = if prop == "throw" { c.arguments.first().and_then(|a| a.as_expression()) } else { None };
                        self.agen_resume(recv, e, (if prop == "return" { 1 } else { 2 }, arg), ty, repr, m_span)
                    }
                    _ => err(self.file, m_span, format!("`{base}` has no method `{prop}`")),
                };
            }
            Ty::Class(name) => {
                if let Some(v) = self.receiver_field_call(name, &prop, &recv, c, &ty, repr)? {
                    return Ok(v);
                }
                // A field holding a function is reached through the property
                // and called through the closure it holds, with no receiver.
                if let Some(rv) = self.call_field(&recv, base.clone(), &prop, c, &ty, repr)? {
                    return Ok((rv, ty, repr));
                }
                // A method with type parameters of its own is one member per
                // set of arguments, and which one this call reaches is what
                // checking settled. The written name has no entry at all.
                // An instance made for a base the method was inherited from is
                // the base's, and called on this receiver as it stands.
                if let Some(targets) = self.a.generic_overrides.get(&(self.scope, c.node_id())).cloned() {
                    return self.generic_dispatch((name, recv), c, targets, (ty, repr), m_span);
                }
                if let Some(target) = self.a.call_target.get(&(self.scope, c.node_id())).cloned()
                    && !self.a.classes.get(name).is_some_and(|ci| ci.methods.contains_key(&target))
                {
                    let mut at = self.a.classes.get(name).and_then(|ci| ci.base.clone());
                    while let Some(owner) = at {
                        if let Some(sig) = self.a.classes.get(&owner).and_then(|ci| ci.methods.get(&target)).cloned() {
                            let mut args = vec![recv.clone()];
                            args.extend(self.args_for(c, &sig)?);
                            let rv = self.user_call(sig.ll_name.clone(), args, ty.clone(), repr);
                            return Ok((rv, ty, repr));
                        }
                        at = self.a.classes.get(&owner).and_then(|ci| ci.base.clone());
                    }
                }
                let prop = self
                    .a
                    .call_target
                    .get(&(self.scope, c.node_id()))
                    .cloned()
                    .filter(|k| {
                        self.a.classes.get(name).is_some_and(|ci| ci.methods.contains_key(k))
                    })
                    .unwrap_or(prop);
                let Some(sig) = self.a.classes.get(name).and_then(|c| c.methods.get(&prop)).cloned()
                else {
                    if let Some(m) = crate::api::object_proto_method(&base, &prop)
                        && let crate::api::Lower::Custom(f) = m.lower
                    {
                        return f(
                            self,
                            crate::build::lower::Cx {
                                member: m,
                                call: c,
                                recv: Some(recv),
                                recv_ty: base,
                                recv_repr,
                                ty,
                                repr,
                                span: m_span,
                                visible: None,
                            },
                        );
                    }
                    return err(self.file, m_span, format!("`{name}` has no method `{prop}`"));
                };
                let mut args = vec![recv.clone()];
                args.extend(self.args_for(c, &sig)?);
                let member = VSlot::Method(prop);
                let func = self.method_callee(name, &member, recv, &sig.ll_name);
                // An overload the call matched may answer narrower than the
                // implementation does, and the body built is the
                // implementation's: its answer is read down to the overload's
                // the way a call through an overload-set value is. Taken at
                // the overload's word, a `B | null` came back as an `A`.
                if self.a.narrow_call.contains_key(&(self.scope, c.node_id())) {
                    let wide = sig.call_result();
                    let wide_repr =
                        if sig.is_async || sig.is_generator { Repr::F64 } else { sig.ret_repr };
                    let rv = self.call_with(func, args, wide.clone(), wide_repr);
                    let (rv, t, r) = self.narrowed_call(c, rv, wide, wide_repr)?;
                    return Ok(self.convert(rv, t, r, &ty, repr));
                }
                let rv = self.call_with(func, args, ty.clone(), repr);
                return Ok((rv, ty, repr));
            }
            // A method of a structural type, which the value that crossed in
            // does not hold at any offset. The witness carries the table, and
            // the entry is that method already bound to the value.
            Ty::Iface(i) => {
                let Some((slot, f)) = self
                    .a
                    .shapes
                    .get(*i as usize)
                    .and_then(|sh| sh.field(&prop).map(|(k, f)| (k as u32, f.clone())))
                else {
                    return err(self.file, m_span, format!("`{base}` has no method `{prop}`"));
                };
                // An optional member is a null in the slot where the value
                // does not have it. `?.()` tests the slot in
                // `optional_witness_call`; a plain call is one the checker
                // let through because a test proved the member there, and the
                // slot is tested anyway, failing as node's call does.
                if recv.local().is_none() {
                    let key = Operand::Const(Const::Str(self.intern(&prop)));
                    let throws = self.rt_call(
                        "ts_null_read",
                        vec![Operand::Const(Const::Int(0)), key],
                        Ty::Void,
                        Repr::Int,
                    );
                    self.emit(StmtKind::Eval(throws));
                    self.terminate(Term::Unreachable);
                    let after = self.fresh();
                    self.start(after);
                    return Ok((RValue::Use(zero_of(&ty, repr)), ty, repr));
                }
                if f.ty.is_opt() {
                    let here = self.view_member_present(recv.clone(), *i, &prop);
                    let present = self.fresh();
                    let absent = self.fresh();
                    self.terminate(Term::If { cond: here, then: present, else_: absent });
                    self.start(absent);
                    let message = self.intern(&format!("{} is not a function", call_site_text(&c.callee)));
                    let throw = self.rt_call("ts_not_a_function", vec![Operand::Const(Const::Str(message))], Ty::Void, Repr::Int);
                    self.emit(StmtKind::Eval(throw));
                    self.terminate(Term::Unreachable);
                    self.start(present);
                }
                // A member that is a function among other things, which a
                // test has settled on the function: what the view holds is
                // the tagged word and not an entry to call, so it is read as
                // the field it is and called through what comes out, below.
                if let Ty::Fn(sig) = f.ty.inner().clone() {
                    let (mut args, count) = self.closure_args(c, &sig)?;
                    // The witness's entry is bound to its value already, so
                    // the receiver slot a method entry would take is not
                    // passed.
                    if sig.this_param.is_some() {
                        args.remove(0);
                    }
                    // The entry answers what the slot was declared to, and a
                    // generic member's call reads its own instance of that:
                    // `getRef(N)` is a `number` here where the slot hands
                    // back the `unknown` its bound says.
                    let func = Callee::Bound { witness: recv, view: *i, slot };
                    let rv = self.closure_call_n(func, args, count, sig.ret.clone(), Repr::F64);
                    return Ok(self.convert(rv, sig.ret.clone(), Repr::F64, &ty, repr));
                }
            }
            _ => {}
        }
        if let Some(rv) = self.call_field(&recv, base.clone(), &prop, c, &ty, repr)? {
            return Ok((rv, ty, repr));
        }
        if let Some(m) = crate::api::object_proto_method(&base, &prop)
            && let crate::api::Lower::Custom(f) = m.lower
        {
            return f(
                self,
                crate::build::lower::Cx {
                    member: m,
                    call: c,
                    recv: Some(recv),
                    recv_ty: base,
                    recv_repr,
                    ty,
                    repr,
                    span: m_span,
                    visible: None,
                },
            );
        }
        // A field holding a C function, which is what `dlopen` puts in the
        // record it answers. It is not a method and not a closure: the
        // signature is the field's own type, so the load is an ordinary field
        // read and the call is one instruction with the C types on it.
        if let Ty::Shape(i) = base.inner() {
            let sig = self
                .a
                .shapes
                .get(*i as usize)
                .and_then(|sh| sh.field(&prop))
                .and_then(|(_, f)| match f.ty.inner() {
                    Ty::Foreign(sig) => Some(Arc::clone(sig)),
                    _ => None,
                });
            if let Some(sig) = sig {
                let (rv, t, r) = self.expr(&c.callee)?;
                let ptr = self.materialise(rv, t, r);
                return crate::build::lower::ffi::call(self, c, ptr, &sig, m_span);
            }
        }
        // A method read off `undefined` or `null`, which a branch the types
        // say is never taken still spells: `revival === undefined ? a :
        // revival.result(x)` where `revival` is only ever `undefined`. Node
        // throws its `TypeError` at the read, before any argument runs.
        if base == Ty::Never {
            return Ok((RValue::Use(zero_of(&ty, repr)), ty, repr));
        }
        if matches!(base, Ty::Undef | Ty::Null) {
            let is_null = Operand::Const(Const::Int(i64::from(base == Ty::Null)));
            let key = Operand::Const(Const::Str(self.intern(&prop)));
            let call = self.rt_call("ts_null_read", vec![is_null, key], Ty::Void, Repr::Int);
            self.emit(StmtKind::Eval(call));
            self.terminate(Term::Unreachable);
            let after = self.fresh();
            self.start(after);
            return Ok((RValue::Use(zero_of(&ty, repr)), ty, repr));
        }
        if described_recv && matches!(base, Ty::Sum(_)) {
            let mut results: Vec<crate::infer::DescribedArm> = Vec::new();
            if let Ty::Sum(u) = base
                && let Some(sum) = self.a.sums.get(u as usize)
            {
                let is_array_higher_order = matches!(
                    prop.as_str(),
                    "map"
                        | "flatMap"
                        | "filter"
                        | "forEach"
                        | "reduce"
                        | "reduceRight"
                        | "find"
                        | "findLast"
                        | "findIndex"
                        | "findLastIndex"
                        | "some"
                        | "every"
                        | "sort"
                        | "toSorted"
                );
                for m in &sum.members {
                    if let Ty::Array(elem) = m
                        && (is_array_higher_order || crate::api::method(m, &prop).is_some())
                    {
                        results.push((Ty::Array(Arc::clone(elem)), Some(ty.clone())));
                    } else if matches!(m, Ty::Str) && crate::api::method(&Ty::Str, &prop).is_some() {
                        results.push((Ty::Str, Some(ty.clone())));
                    }
                }
            }
            let (urv, ut, ur) = self.convert(RValue::Use(recv), ot, recv_repr, &Ty::Unknown, Repr::F64);
            let unk_recv = self.materialise(urv, ut, ur);
            return self.described_call((unk_recv, &Ty::Unknown), &prop, c, results, ty, repr);
        }
        err(self.file, m_span, format!("calling `{prop}` on {base} is not supported yet in the MIR builder"))
    }
    // An arrow field taking the instance as its receiver is its body called
    // with this object, whatever the field holds.
    fn receiver_field_call(
        &mut self,
        name: &str,
        prop: &str,
        recv: &Operand,
        c: &'a CallExpression<'a>,
        ty: &Ty,
        repr: Repr,
    ) -> R<Option<(RValue, Ty, Repr)>> {
        let Some(at) = self.a.receiver_field(name, prop) else { return Ok(None) };
        // A generic arrow is the instance the call's type arguments made.
        let at = self.a.receiver_field_calls.get(&(self.scope, c.node_id())).map_or(at, |call| (call.scope, call.node));
        let Some(lam) = self.a.lambdas.get(&at).cloned() else { return Ok(None) };
        let Some((index, held)) = self.a.classes.get(name).and_then(|ci| ci.field(prop)).map(|(i, f)| (i as u32, f.ty.clone()))
        else {
            return Ok(None);
        };
        let Some(object) = recv.local() else { return Ok(None) };
        let sig = lam.signature();
        // Whatever the field was given since, a function stored
        // into it or the bound one a read made, is what is called.
        let place = Place::Field { base: object, index, owner: FieldOwner::Class(name.to_string()) };
        let current = self.into_temp(RValue::Load(place), held.clone(), Repr::F64);
        let empty = self.into_temp(RValue::Binary(BinOp::Eq, current.clone(), Operand::Const(Const::Undef)), Ty::Bool, Repr::Int);
        let out = self.temp(ty.clone(), repr);
        let (direct, given, join) = (self.fresh(), self.fresh(), self.fresh());
        self.terminate(Term::If { cond: empty, then: direct, else_: given });
        self.start(direct);
        let (mut args, count) = self.closure_args(c, &sig)?;
        args[0] = recv.clone();
        let func = lam.ll_name.trim_start_matches('@').to_string();
        let closure = self.static_closure(func.clone(), lam.function_kind);
        let closure = self.into_temp(closure, Ty::Fn(Arc::new(sig.clone())), Repr::F64);
        let rv = self.closure_call_n(Callee::Lambda { func, closure }, args, count, sig.ret.clone(), Repr::F64);
        let (rv, _, _) = self.convert(rv, sig.ret.clone(), Repr::F64, ty, repr);
        self.emit(StmtKind::Assign(Place::Local(out), rv));
        self.terminate(Term::Goto(join));
        self.start(given);
        let Ty::Fn(f) = held.inner().clone() else {
            return err(self.file, c.span, format!("`{prop}` holds no function"));
        };
        let (args, count) = self.closure_args(c, &f)?;
        let rv = self.closure_call_n(Callee::Closure(current), args, count, f.ret.clone(), Repr::F64);
        let rv = self.generic_answer(rv, &f.ret, ty, repr)?;
        self.emit(StmtKind::Assign(Place::Local(out), rv));
        self.terminate(Term::Goto(join));
        self.start(join);
        Ok(Some((RValue::Use(Operand::Copy(Place::Local(out))), ty.clone(), repr)))
    }


    /// Call a function held in a field, as `withResolvers().resolve(v)` does.
    /// Answers `None` when the property is not a field of function type, which
    /// leaves the caller to report whatever it was expecting instead.
    fn call_field(
        &mut self,
        recv: &Operand,
        base: Ty,
        prop: &str,
        c: &'a CallExpression<'a>,
        ty: &Ty,
        repr: Repr,
    ) -> R<Option<RValue>> {
        // A field the checker has established holds a function. It may be
        // optional, in which case the call arrived as `o.m?.()` and the chain
        // above has already tested it; what is left here is the call.
        // A field declared as a union that a `typeof` test has settled on the
        // function half is callable too, and what the slot holds then is the
        // tagged word rather than the closure.
        let callable = |t: &Ty| {
            matches!(t.inner(), Ty::Fn(_) | Ty::Sum(_) | Ty::Any | Ty::Unknown)
        };
        // A field every member of a union declares, which has no one offset:
        // the read is the switch `union_field` writes and the call is through
        // what came out. The checker allows it for the same reason it allows
        // `const g = x.go; g()`, which is the same two steps written down.
        if let Ty::Union(u) = &base {
            let info = self.a.unions[*u as usize].clone();
            if prop == info.tag {
                return Ok(None);
            }
            let mut held: Option<Ty> = None;
            for (_, o) in &info.members {
                match self.a.member_fields(o).iter().find(|f| f.name == prop) {
                    Some(f) if callable(&f.ty) => match &held {
                        None => held = Some(f.ty.inner().clone()),
                        Some(t) if *t == *f.ty.inner() => {}
                        Some(t) => match crate::ty::same_but_receiver(t, f.ty.inner()) {
                            Some(c) => held = Some(c),
                            None => return Ok(None),
                        },
                    },
                    _ => return Ok(None),
                }
            }
            let Some(Ty::Fn(sig)) = held else { return Ok(None) };
            let fty = Ty::Fn(Arc::clone(&sig));
            let value =
                self.union_field(recv, *u, prop, &fty, Repr::F64, c.span)?;
            let held = self.into_temp(value, fty, Repr::F64);
            let (mut args, count) = self.closure_args(c, &sig)?;
            self.with_receiver(&mut args, &sig, recv.clone(), &base);
            let rv =
                self.closure_call_n(Callee::Closure(held), args, count, sig.ret.clone(), Repr::F64);
            let (rv, t, r) = self.narrowed_call(c, rv, sig.ret.clone(), Repr::F64)?;
            let (rv, _, _) = self.convert(rv, t, r, ty, repr);
            return Ok(Some(rv));
        }
        let Some((value, field_ty, field_repr)) = self.named_field_value(recv, &base, prop, c.span)? else { return Ok(None) };
        if !callable(&field_ty) { return Ok(None); }
        let held = self.materialise(value, field_ty.clone(), field_repr);
        if field_ty.is_opt() && !c.optional {
            let missing = self.is_nullish(held.clone(), &field_ty);
            let (absent, present) = (self.fresh(), self.fresh());
            self.terminate(Term::If { cond: missing, then: absent, else_: present });
            self.start(absent);
            let message = self.intern(&format!("{} is not a function", call_site_text(&c.callee)));
            let throw = self.rt_call("ts_not_a_function", vec![Operand::Const(Const::Str(message))], Ty::Void, Repr::Int);
            self.emit(StmtKind::Eval(throw));
            self.terminate(Term::Unreachable);
            self.start(present);
        }
        let fty = field_ty.inner().clone();
        if matches!(fty, Ty::Any | Ty::Unknown) {
            let any_sig = crate::ty::FnTy::any_fn();
            let any_fn_ty = Ty::Fn(Arc::new(any_sig.clone()));
            let (frv, ft, fr) = self.checked_narrow(RValue::Use(held), Ty::Unknown, Repr::F64, &any_fn_ty)?;
            let fn_val = self.materialise(frv, ft, fr);
            let (mut args, count) = self.closure_args(c, &any_sig)?;
            self.with_receiver(&mut args, &any_sig, recv.clone(), &base);
            let rv = self.closure_call_n(Callee::Closure(fn_val), args, count, Ty::Unknown, Repr::F64);
            let (rv, _, _) = self.convert(rv, Ty::Unknown, Repr::F64, ty, repr);
            return Ok(Some(rv));
        }
        // One of several functions, called through whichever it holds.
        if !field_ty.is_opt() && matches!(fty, Ty::Sum(_)) && self.fn_sum(&fty).is_some() {
            let (rv, t, r) = self.fn_sum_call(c, held, &fty)?;
            let (rv, _, _) = self.convert(rv, t, r, ty, repr);
            return Ok(Some(rv));
        }
        let (held, fty) = match self.fn_out_of_tagged(held.clone(), &fty) {
            Some(pair) => pair,
            None => (held, fty),
        };
        let Ty::Fn(sig) = fty else { return Ok(None) };
        // The same arguments a closure in a local is called with, rest and
        // all. Zipping them against the parameters instead passed the first
        // of a rest where the packed array was wanted, so `p.f("x", "y")` on
        // a `(...args: string[]) => number` answered 1.
        let (mut args, count) = self.closure_args(c, &sig)?;
        self.with_receiver(&mut args, &sig, recv.clone(), &base);
        let rv = self.closure_call_n(Callee::Closure(held), args, count, sig.ret.clone(), Repr::F64);
        let (rv, t, r) = self.narrowed_call(c, rv, sig.ret.clone(), Repr::F64)?;
        // The caller asked for a type of its own, which for a field call is
        // what the checker recorded on the node; where the narrowing already
        // answered it there is nothing left to do.
        if r == Repr::F64 {
            return self.generic_answer(rv, &t, ty, repr).map(Some);
        }
        let (rv, _, _) = self.convert(rv, t, r, ty, repr);
        Ok(Some(rv))
    }

    /// What a function typed at its bounds answers, at the type this call's
    /// arguments made. A tuple the bounds typed holds its positions as
    /// `unknown`s where the call's holds them as what they are, so it is
    /// read into a new one the way a tuple narrowed out of an `unknown` is.
    fn generic_answer(&mut self, rv: RValue, from: &Ty, ty: &Ty, repr: Repr) -> R<RValue> {
        if matches!((from.inner(), ty.inner()), (Ty::Tuple(a), Ty::Tuple(b)) if a != b) && from.is_opt() == ty.is_opt() {
            let (rv, t, r) = self.convert(rv, from.clone(), Repr::F64, &Ty::Unknown, Repr::F64);
            let (rv, t, r) = self.checked_narrow(rv, t, r, ty)?;
            return Ok(self.convert(rv, t, r, ty, repr).0);
        }
        Ok(self.convert(rv, from.clone(), Repr::F64, ty, repr).0)
    }

    /// Lower `new Proxy(target, handler)` by boxing `target` and the optional
    /// trap closures (`get`, `has`, `set`) into `TsVal` and calling
    /// `ts_proxy_new`. When the expected type is a concrete layout/interface
    /// (such as `Layer.mock`), return `target` converted to the expected type.
    pub(in crate::build) fn new_proxy(&mut self, n: &'a NewExpression<'a>) -> R<(RValue, Ty, Repr)> {
        let want = self.node_ty(n.node_id());
        let wr = self.node_repr(n.node_id());
        let (Some(target_expr), Some(handler_expr)) = (
            n.arguments.first().and_then(|a| a.as_expression()),
            n.arguments.get(1).and_then(|a| a.as_expression()),
        ) else {
            return err(self.file, n.span, "`new Proxy` expects 2 arguments (target, handler)");
        };
        let (trv, tty, tr) = self.expr(target_expr)?;
        let target_op = self.materialise(trv, tty.clone(), tr);
        let (hrv, hty, hr) = self.expr(handler_expr)?;
        let handler_op = self.materialise(hrv, hty.clone(), hr);
        let needs_proxy = matches!(want.inner(), Ty::Unknown | Ty::Any)
            || matches!(want.inner(), Ty::Sum(u) if self.a.sums.get(*u as usize)
                .is_some_and(|s| s.members.contains(&Ty::Described)));
        if !needs_proxy {
            return Ok(self.convert(RValue::Use(target_op), tty, tr, &want, wr));
        }
        let trap_op = |this: &mut Self, name: &str| -> R<Operand> {
            match hty.inner() {
                Ty::Shape(hs) => {
                    let Some((idx, f)) = this
                        .a
                        .shapes
                        .get(*hs as usize)
                        .and_then(|sh| sh.field(name))
                        .map(|(i, f)| (i, f.clone()))
                    else {
                        return Ok(Operand::Const(Const::Undef));
                    };
                    let Some(base) = handler_op.local() else {
                        return Ok(Operand::Const(Const::Undef));
                    };
                    let load = RValue::Load(Place::Field {
                        base,
                        index: idx as u32,
                        owner: FieldOwner::Shape(*hs),
                    });
                    let val = this.into_temp(load, f.ty.clone(), f.repr);
                    let (brv, bt, br) =
                        this.convert(RValue::Use(val), f.ty, f.repr, &Ty::Unknown, Repr::F64);
                    Ok(this.materialise(brv, bt, br))
                }
                Ty::Iface(hs) => {
                    let Some(held) = this
                        .a
                        .shapes
                        .get(*hs as usize)
                        .and_then(|sh| sh.field(name))
                        .map(|(_, f)| f.ty.clone())
                    else {
                        return Ok(Operand::Const(Const::Undef));
                    };
                    let (mrv, mt, mr) = this.member_value(handler_op.clone(), &hty, name, &held)?;
                    let (brv, bt, br) = this.convert(mrv, mt, mr, &Ty::Unknown, Repr::F64);
                    Ok(this.materialise(brv, bt, br))
                }
                _ => Ok(Operand::Const(Const::Undef)),
            }
        };
        let get_trap = trap_op(self, "get")?;
        let has_trap = trap_op(self, "has")?;
        let set_trap = trap_op(self, "set")?;
        let (tbrv, tbt, tbr) =
            self.convert(RValue::Use(target_op), tty, tr, &Ty::Unknown, Repr::F64);
        let target_boxed = self.materialise(tbrv, tbt, tbr);
        let proxy = self.rt_call(
            "ts_proxy_new",
            vec![target_boxed, get_trap, has_trap, set_trap],
            Ty::Unknown,
            Repr::F64,
        );
        Ok(self.convert(proxy, Ty::Unknown, Repr::F64, &want, wr))
    }
}

/// The helper's rest array in place of the one `table_args` built from the
/// arguments written out, where a spread made it one `table_supplied`
/// gathered.
fn with_rest(spec: &[crate::api::Arg], args: &mut [Operand], rest: Option<Operand>) {
    if let (Some(rest), Some(at)) = (rest, spec.iter().position(|a| matches!(a, crate::api::Arg::RestFrom(_)))) {
        args[at] = rest;
    }
}

/// A callee as V8's `TypeError` prints it: names and member reads as written,
/// a call's arguments as `(...)`, and anything else as `(intermediate value)`.
/// The types are gone by then, so `f!` and `f as F` are `f`.
pub(in crate::build) fn call_site_text(e: &Expression<'_>) -> String {
    match e {
        Expression::Identifier(id) => id.name.to_string(),
        Expression::ThisExpression(_) => "this".to_string(),
        Expression::Super(_) => "super".to_string(),
        Expression::ParenthesizedExpression(p) => call_site_text(&p.expression),
        Expression::TSNonNullExpression(n) => call_site_text(&n.expression),
        Expression::TSAsExpression(a) => call_site_text(&a.expression),
        Expression::TSSatisfiesExpression(a) => call_site_text(&a.expression),
        Expression::TSTypeAssertion(a) => call_site_text(&a.expression),
        Expression::NumericLiteral(n) => n.value.to_string(),
        Expression::StringLiteral(l) => format!("\"{}\"", l.value),
        Expression::StaticMemberExpression(m) => {
            let dot = if m.optional { "?." } else { "." };
            format!("{}{dot}{}", call_site_text(&m.object), m.property.name)
        }
        Expression::PrivateFieldExpression(p) => format!("{}.#{}", call_site_text(&p.object), p.field.name),
        Expression::ComputedMemberExpression(m) => match m.expression.without_parentheses() {
            Expression::StringLiteral(l) => format!("{}.{}", call_site_text(&m.object), l.value),
            key => format!("{}[{}]", call_site_text(&m.object), call_site_text(key)),
        },
        Expression::CallExpression(c) => format!("{}(...)", call_site_text(&c.callee)),
        Expression::BinaryExpression(b) => {
            format!("({} {} {})", call_site_text(&b.left), b.operator.as_str(), call_site_text(&b.right))
        }
        _ => "(intermediate value)".to_string(),
    }
}
