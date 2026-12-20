//! Object, array and template literals, and the string concatenation a `+`
//! chain lowers to.

use std::sync::Arc;
use super::*;
use super::witness::MethodThis;
use crate::build::lower::collection::Walk;
use super::stmt::SyncIterator;

/// The spread an object literal opens with, read before the literal is
/// built: the value, the member of its union it is, and the order the
/// literal writes this member's layout in.
struct Spread<'s> {
    value: Operand,
    ty: Ty,
    keys: &'s [String],
    /// Which entry of the literal the spread is.
    at: usize,
}

/// Planned required-property probe for one interface view during `unknown -> sum`
/// dispatch (`DictViews`, `FnPropsView`, and `UnknownViews`).
struct ViewProbePlan {
    view: u32,
    req_fields: Vec<(String, Option<Ty>)>,
    min_own_keys: usize,
}

fn is_obj_proto_name(name: &str) -> bool {
    name == "constructor"
        || crate::api::all().any(|m| m.surface == "Object.prototype" && m.name == name)
}


/// What `Builder::addend_kind` answers: which addition an `unknown` takes
/// part in.
const ADDEND_NUMBER: i64 = 0;
const ADDEND_STRING: i64 = 1;
const ADDEND_BIGINT: i64 = 2;
const ADDEND_SYMBOL: i64 = 3;

impl<'a> Builder<'a> {
    pub(in crate::build) fn tuple_length(&mut self, value: &Operand, items: &crate::ty::TupleTy) -> Operand {
        let shape = self.a.tuple_shape[items.as_slice()];
        let base = value.local().expect("a tuple value is materialised before reading its length");
        self.into_temp(RValue::Load(Place::Field {
            base, owner: FieldOwner::Tuple(shape), index: items.len() as u32,
        }), Ty::Num, Repr::Int)
    }

    /// Walk present tuple positions using their static types and actual length.
    pub(in crate::build) fn walk_tuple(
        &mut self, value: &Operand, items: &crate::ty::TupleTy,
        mut visit: impl FnMut(&mut Self, usize, &Ty, RValue) -> R<()>,
    ) -> R<()> {
        let length = self.tuple_length(value, items);
        let shape = self.a.tuple_shape[items.as_slice()];
        let base = value.local().expect("a tuple walk has a materialised source");
        let exit = self.fresh();
        for (index, ty) in items.iter().enumerate() {
            let body = self.fresh();
            let present = self.into_temp(RValue::Binary(BinOp::Gt, length.clone(),
                Operand::Const(Const::Int(index as i64))), Ty::Bool, Repr::Int);
            self.terminate(Term::If { cond: present, then: body, else_: exit });
            self.start(body);
            let load = RValue::Load(Place::Field { base, owner: FieldOwner::Tuple(shape), index: index as u32 });
            visit(self, index, ty, load)?;
        }
        self.terminate(Term::Goto(exit));
        self.start(exit);
        Ok(())
    }

    /// A tuple out of an array of unknowns, which is what narrowing an
    /// `unknown` to a tuple type reads. Each position is the element there
    /// narrowed to what the tuple says, with the narrowing's own stop where
    /// it is not that; an optional position past the array's end is left
    /// absent, and a required one stops the program as a narrowing to any
    /// other member would.
    pub(in crate::build) fn array_tuple(&mut self, array: &Operand, elem: &Ty, items: &crate::ty::TupleTy) -> R<Operand> {
        let Some(&shape) = self.a.tuple_shape.get(items.as_slice()) else {
            return err(self.file, self.span, "this tuple type has no layout");
        };
        let Some(base) = array.local() else {
            return err(self.file, self.span, "this array is not supported yet in the MIR builder");
        };
        let length = self.into_temp(RValue::Len(array.clone()), Ty::Num, Repr::Int);
        let required = items.required_count();
        let enough = self.into_temp(
            RValue::Binary(BinOp::Ge, length.clone(), Operand::Const(Const::Int(required as i64))),
            Ty::Bool,
            Repr::Int,
        );
        let ok = self.fresh();
        let short = self.fresh();
        self.terminate(Term::If { cond: enough, then: ok, else_: short });
        self.start(short);
        let refuse = self.rt_call("ts_unknown_cast", vec![], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(refuse));
        self.terminate(Term::Unreachable);
        self.start(ok);
        let elem_repr = self.elem_r(elem);
        let mut fields = Vec::with_capacity(items.len());
        for (index, ty) in items.iter().enumerate() {
            let slot = self.temp(ty.clone(), Repr::F64);
            let present = self.fresh();
            let absent = self.fresh();
            let join = self.fresh();
            let has = self.into_temp(
                RValue::Binary(BinOp::Gt, length.clone(), Operand::Const(Const::Int(index as i64))),
                Ty::Bool,
                Repr::Int,
            );
            self.terminate(Term::If { cond: has, then: present, else_: absent });
            self.start(present);
            let load = RValue::Load(Place::Index { base, index: Box::new(Operand::Const(Const::Int(index as i64))) });
            let (rv, got, r) = if matches!(elem, Ty::Unknown | Ty::Any | Ty::Sum(_)) {
                self.checked_narrow(load, elem.clone(), elem_repr, ty)?
            } else if elem.assignable_to(ty) || (elem.is_num() && ty.is_num() && !elem.is_opt() && !ty.is_opt()) {
                (load, elem.clone(), elem_repr)
            } else {
                let (urv, ut, ur) = self.convert(load, elem.clone(), elem_repr, &Ty::Unknown, Repr::F64);
                self.checked_narrow(urv, ut, ur, ty)?
            };
            let (rv, _, _) = self.convert(rv, got, r, ty, Repr::F64);
            self.emit(StmtKind::Assign(Place::Local(slot), rv));
            self.terminate(Term::Goto(join));
            self.start(absent);
            let (rv, _, _) = self.convert(RValue::Use(Operand::Const(Const::Undef)), Ty::Undef, Repr::F64, ty, Repr::F64);
            self.emit(StmtKind::Assign(Place::Local(slot), rv));
            self.terminate(Term::Goto(join));
            self.start(join);
            fields.push(Operand::Copy(Place::Local(slot)));
        }
        // The tuple's own length is the array's, capped at its positions, so
        // an optional slot the array did not fill reads as absent.
        let most = Operand::Const(Const::Int(items.len() as i64));
        let over = self.into_temp(RValue::Binary(BinOp::Gt, length.clone(), most.clone()), Ty::Bool, Repr::Int);
        let count = self.temp(Ty::Num, Repr::Int);
        let capped = self.fresh();
        let whole = self.fresh();
        let counted = self.fresh();
        self.terminate(Term::If { cond: over, then: capped, else_: whole });
        self.start(capped);
        self.emit(StmtKind::Assign(Place::Local(count), RValue::Use(most)));
        self.terminate(Term::Goto(counted));
        self.start(whole);
        self.emit(StmtKind::Assign(Place::Local(count), RValue::Use(length)));
        self.terminate(Term::Goto(counted));
        self.start(counted);
        let tuple = RValue::Tuple { shape, items: fields, length: Operand::Copy(Place::Local(count)), on_stack: false };
        Ok(self.into_temp(tuple, Ty::Tuple(items.clone()), Repr::F64))
    }

    /// A numeric tuple built from a typed array by loading positions `0..items.len()`.
    pub(in crate::build) fn typed_array_tuple(
        &mut self,
        typed_array: &Operand,
        prim: crate::ty::Prim,
        items: &crate::ty::TupleTy,
    ) -> R<Operand> {
        let Some(&shape) = self.a.tuple_shape.get(items.as_slice()) else {
            return err(self.file, self.span, "this tuple type has no layout");
        };
        let Some(base) = typed_array.local() else {
            return err(self.file, self.span, "this typed array is not supported yet in the MIR builder");
        };
        let length = self.into_temp(RValue::Len(typed_array.clone()), Ty::Num, Repr::Int);
        let elem_ty = prim.elem_ty();
        let elem_repr = prim.repr();
        let mut fields = Vec::with_capacity(items.len());
        for (index, ty) in items.iter().enumerate() {
            let slot = self.temp(ty.clone(), Repr::F64);
            let present = self.fresh();
            let absent = self.fresh();
            let join = self.fresh();
            let has = self.into_temp(
                RValue::Binary(BinOp::Gt, length.clone(), Operand::Const(Const::Int(index as i64))),
                Ty::Bool,
                Repr::Int,
            );
            self.terminate(Term::If { cond: has, then: present, else_: absent });
            self.start(present);
            let load = RValue::Load(Place::Index { base, index: Box::new(Operand::Const(Const::Int(index as i64))) });
            let (rv, _, _) = self.convert(load, elem_ty.clone(), elem_repr, ty, Repr::F64);
            self.emit(StmtKind::Assign(Place::Local(slot), rv));
            self.terminate(Term::Goto(join));
            self.start(absent);
            let (rv, _, _) = self.convert(RValue::Use(Operand::Const(Const::Undef)), Ty::Undef, Repr::F64, ty, Repr::F64);
            self.emit(StmtKind::Assign(Place::Local(slot), rv));
            self.terminate(Term::Goto(join));
            self.start(join);
            fields.push(Operand::Copy(Place::Local(slot)));
        }
        let most = Operand::Const(Const::Int(items.len() as i64));
        let over = self.into_temp(RValue::Binary(BinOp::Gt, length.clone(), most.clone()), Ty::Bool, Repr::Int);
        let count = self.temp(Ty::Num, Repr::Int);
        let capped = self.fresh();
        let whole = self.fresh();
        let counted = self.fresh();
        self.terminate(Term::If { cond: over, then: capped, else_: whole });
        self.start(capped);
        self.emit(StmtKind::Assign(Place::Local(count), RValue::Use(most)));
        self.terminate(Term::Goto(counted));
        self.start(whole);
        self.emit(StmtKind::Assign(Place::Local(count), RValue::Use(length)));
        self.terminate(Term::Goto(counted));
        self.start(counted);
        let tuple = RValue::Tuple { shape, items: fields, length: Operand::Copy(Place::Local(count)), on_stack: false };
        Ok(self.into_temp(tuple, Ty::Tuple(items.clone()), Repr::F64))
    }

    /// What `unknown as T` reads where `T` is an array, a record or an object
    /// layout: `JSON.parse(s) as Config`. `None` for any other `T`.
    ///
    /// The value is adapted rather than reinterpreted. A container whose slots
    /// already hold what the assertion names is the container that went in;
    /// one of `unknown`s, which is what `JSON.parse` builds, is read a slot at
    /// a time with each narrowed the way `array_tuple` narrows a position, so
    /// a document that is not the type stops the program where node would go
    /// on with a value of the wrong type.
    pub(in crate::build) fn unknown_as(&mut self, value: &Operand, want: &Ty, wr: Repr) -> Option<R<(RValue, Ty, Repr)>> {
        let adapts = match want.inner() {
            Ty::Array(e) => **e != Ty::Unknown && **e != Ty::Any,
            // A record of `unknown`s is the record that went in, unless the
            // global object may be what did.
            Ty::Dict(e) => (**e != Ty::Unknown && **e != Ty::Any)
                || self.described_set.contains(&Ty::Module(Dep::Builtin("globalThis")))
                || self.described_has_obj,
            Ty::Shape(i) => !self.a.shapes[*i as usize].iface,
            Ty::Union(_) | Ty::Arguments => true,
            Ty::Gen(y, ..) => matches!(y.inner(), Ty::Unknown | Ty::Any),
            Ty::Iter(e) => matches!(e.inner(), Ty::Unknown | Ty::Any),
            _ => false,
        };
        if !adapts || matches!(want, Ty::ArrayMin(..) | Ty::OpenTuple(_)) {
            return None;
        }
        Some(self.unknown_as_inner(value, want, wr))
    }

    fn unknown_as_inner(&mut self, value: &Operand, want: &Ty, wr: Repr) -> R<(RValue, Ty, Repr)> {
        let inner = want.inner().clone();
        let actual_inner = match &inner {
            Ty::Shape(shape) => self.a.shape_ty(*shape),
            other => other.clone(),
        };
        let actual_want = match want.nullish() {
            Some(n) => actual_inner.clone().opt_with(n),
            None => actual_inner.clone(),
        };
        let out = self.temp(actual_want.clone(), wr);
        let join = self.fresh();
        if let Some(nullish) = want.nullish() {
            for (allowed, absent, ty) in [(nullish.null, Const::Null, Ty::Null), (nullish.undef, Const::Undef, Ty::Undef)] {
                if !allowed { continue; }
                let missing = self.into_temp(RValue::Binary(BinOp::Eq, value.clone(), Operand::Const(absent.clone())), Ty::Bool, Repr::Int);
                let gone = self.fresh();
                let here = self.fresh();
                self.terminate(Term::If { cond: missing, then: gone, else_: here });
                self.start(gone);
                let (rv, _, _) = self.convert(RValue::Use(Operand::Const(absent)), ty, Repr::F64, &actual_want, wr);
                self.emit(StmtKind::Assign(Place::Local(out), rv));
                self.terminate(Term::Goto(join));
                self.start(here);
            }
        }
        let built = match &inner {
            Ty::Array(_) | Ty::Dict(_) => self.unknown_container_as(value, &inner)?,
            Ty::Shape(shape) => self.unknown_shape_as(value, *shape)?,
            Ty::Union(union) => self.unknown_union_as(value, *union)?,
            Ty::Arguments => self.unknown_arguments_as(value)?,
            Ty::Gen(..) | Ty::Iter(_) => self.unknown_iterable_as(value, &inner)?,
            _ => unreachable!("`unknown_as` admits these"),
        };
        let (rv, _, _) = self.convert(RValue::Use(built), actual_inner, Repr::F64, &actual_want, wr);
        self.emit(StmtKind::Assign(Place::Local(out), rv));
        self.terminate(Term::Goto(join));
        self.start(join);
        Ok((RValue::Use(Operand::Copy(Place::Local(out))), actual_want, wr))
    }

    /// An `Iterable<unknown>` (`Ty::Gen` or `Ty::Iter`) out of an `unknown`:
    /// extracts directly when the boxed value is already that exact generator/
    /// iterator, and otherwise adapts any runtime iterable (`Array`, `String`,
    /// `Set`, `Map`, `Tuple`, `TypedArray`, iterable class/record) via
    /// `boxed_iterator`.
    fn unknown_iterable_as(&mut self, value: &Operand, want_inner: &Ty) -> R<Operand> {
        let out = self.temp(want_inner.clone(), Repr::F64);
        let join = self.fresh();
        if let Some(is_exact) = self.narrow_test(value, &Ty::Unknown, want_inner) {
            let (exact, other) = (self.fresh(), self.fresh());
            self.terminate(Term::If { cond: is_exact, then: exact, else_: other });
            self.start(exact);
            let (rv, _, _) = self.convert_unguarded(RValue::Use(value.clone()), Ty::Unknown, Repr::F64, want_inner, Repr::F64);
            self.emit(StmtKind::Assign(Place::Local(out), rv));
            self.terminate(Term::Goto(join));
            self.start(other);
        }
        let has_iter = self.rt_call("ts_val_has_iterator", vec![value.clone()], Ty::Bool, Repr::Int);
        let has_iter = self.into_temp(has_iter, Ty::Bool, Repr::Int);
        let (yes, bad) = (self.fresh(), self.fresh());
        self.terminate(Term::If { cond: has_iter, then: yes, else_: bad });
        self.start(yes);
        let boxed_it = self.boxed_iterator(value.clone())?;
        let (adapted, _, _) = match want_inner {
            Ty::Iter(_) => (RValue::Use(boxed_it), want_inner.clone(), Repr::F64),
            _ => self.convert(RValue::Use(boxed_it), Ty::Iter(Arc::new(Ty::Any)), Repr::F64, want_inner, Repr::F64),
        };
        self.emit(StmtKind::Assign(Place::Local(out), adapted));
        self.terminate(Term::Goto(join));
        self.start(bad);
        let refuse = self.rt_call("ts_unknown_cast", vec![], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(refuse));
        self.terminate(Term::Unreachable);
        self.start(join);
        Ok(Operand::Copy(Place::Local(out)))
    }

    /// An `IArguments` out of an `unknown`: accepts either a boxed `IArguments`
    /// (`TSI_UNK_DESC`) or a `TsArray` (`TSI_UNK_ARR`, e.g. `pipe(a, ...args)`
    /// forwarding `args as any` to `pipeArguments(a, args)`), zero-copying when
    /// the array already holds `unknown` slots.
    fn unknown_arguments_as(&mut self, value: &Operand) -> R<Operand> {
        let slots = Ty::Array(Arc::new(Ty::Unknown));
        let out = self.temp(Ty::Arguments, Repr::F64);
        let join = self.fresh();
        if self.described_set.contains(&Ty::Arguments)
            || self.fresh_desc_index.contains_key(&Ty::Arguments)
        {
            let (is_args, other) = (self.fresh(), self.fresh());
            let test = RValue::DescIs {
                value: value.clone(),
                ask: crate::mir::DescAsk::Exact(Ty::Arguments),
                tag: self.desc_tag(&Ty::Unknown),
            };
            let cond = self.into_temp(test, Ty::Bool, Repr::Int);
            self.terminate(Term::If { cond, then: is_args, else_: other });
            self.start(is_args);
            let raw = RValue::SumGet {
                value: value.clone(),
                ty: Ty::Arguments,
                slot: crate::ty::SumSlot::Desc,
            };
            self.emit(StmtKind::Assign(Place::Local(out), raw));
            self.terminate(Term::Goto(join));
            self.start(other);
        }
        self.narrow_guard(value, &Ty::Unknown, &slots);
        let source = self.sum_get(&Ty::Unknown, &slots, value.clone());
        let source = self.into_temp(source, slots, Repr::F64);
        let as_args = self.rt_call("ts_array_as_unknown", vec![source], Ty::Arguments, Repr::F64);
        self.emit(StmtKind::Assign(Place::Local(out), as_args));
        self.terminate(Term::Goto(join));
        self.start(join);
        Ok(Operand::Copy(Place::Local(out)))
    }

    /// An array or a record out of an `unknown`, through the one function
    /// that reads that container type. Each asks of every type a program
    /// boxes, the record a layout's fields for each layout, so written out at
    /// every read they were most of a large program's code.
    fn unknown_container_as(&mut self, value: &Operand, container: &Ty) -> R<Operand> {
        let reader = self.container_reader(container)?;
        let call = self.user_call(reader, vec![value.clone()], container.clone(), Repr::F64);
        Ok(self.into_temp(call, container.clone(), Repr::F64))
    }

    fn container_reader(&mut self, container: &Ty) -> R<String> {
        if let Some(name) = self.container_readers.get(container) { return Ok(name.clone()); }
        let name = format!("ts.unknown.container.{}", self.container_readers.len());
        self.container_readers.insert(container.clone(), name.clone());
        let saved = self.swap_out();
        self.body = Body::new(name.clone(), (container.clone(), Repr::F64));
        self.body.small = true;
        let input = self.body.new_local(Ty::Unknown, Repr::F64, None);
        self.body.params.push(input);
        let entry = self.fresh();
        self.start_entry(entry);
        let input = Operand::Copy(Place::Local(input));
        let built = match container {
            Ty::Array(elem) => self.unknown_array_as(&input, elem),
            Ty::Dict(elem) => self.unknown_record_as(&input, elem),
            _ => unreachable!("a container reader reads an array or a record"),
        };
        if let Ok(value) = &built {
            self.terminate(Term::Return(Some(value.clone())));
        }
        let body = std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int)));
        self.swap_in(saved);
        built?;
        self.extra.push(body);
        Ok(name)
    }

    /// The container under the tag, read a slot at a time into one of the
    /// element the program named.
    fn unknown_array_as(&mut self, value: &Operand, elem: &Ty) -> R<Operand> {
        let slots = Ty::Array(Arc::new(Ty::Unknown));
        // A match is an array, boxed as the type it is: its groups are read
        // out of it as an array's slots are.
        if self.described_set.contains(&Ty::MatchResult) {
            let wanted = Ty::Array(Arc::new(elem.clone()));
            let out = self.temp(wanted, Repr::F64);
            let (is, other, join) = (self.fresh(), self.fresh(), self.fresh());
            let test = RValue::DescIs { value: value.clone(), ask: crate::mir::DescAsk::Exact(Ty::MatchResult), tag: self.desc_tag(&Ty::Unknown) };
            let cond = self.into_temp(test, Ty::Bool, Repr::Int);
            self.terminate(Term::If { cond, then: is, else_: other });
            self.start(is);
            let raw = RValue::SumGet { value: value.clone(), ty: Ty::MatchResult, slot: crate::ty::SumSlot::Desc };
            let groups = self.into_temp(raw, Ty::MatchResult, Repr::F64);
            let base = groups.local().expect("`into_temp` answers a local");
            let read = self.array_read(&groups, elem, |b, index| {
                let load = RValue::Load(Place::Index { base, index: Box::new(index) });
                b.convert(load, Ty::Str.opt(), Repr::F64, &Ty::Unknown, Repr::F64).0
            })?;
            self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(read)));
            self.terminate(Term::Goto(join));
            self.start(other);
            self.narrow_guard(value, &Ty::Unknown, &slots);
            let source = self.sum_get(&Ty::Unknown, &slots, value.clone());
            let source = self.into_temp(source, slots, Repr::F64);
            let read = self.unknown_array_from_source(&source, elem)?;
            self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(read)));
            self.terminate(Term::Goto(join));
            self.start(join);
            return Ok(Operand::Copy(Place::Local(out)));
        }
        self.narrow_guard(value, &Ty::Unknown, &slots);
        let source = self.sum_get(&Ty::Unknown, &slots, value.clone());
        let source = self.into_temp(source, slots, Repr::F64);
        // Each element asked of the array, as a record's value is asked of
        // the record: the tag says an array and nothing about its slots.
        self.unknown_array_from_source(&source, elem)
    }

    /// Narrow a raw `TsArray` (extracted from `unknown`) to `elem[]`.
    /// When `elem` is a primitive with a unique `TsElemOps` (`number` or
    /// `boolean`), an array already built with that exact `eops` crosses in
    /// O(1) without allocating or copying elements.
    fn unknown_array_from_source(&mut self, source: &Operand, elem: &Ty) -> R<Operand> {
        if matches!(elem, Ty::Num | Ty::Bool) {
            let wanted = Ty::Array(Arc::new(elem.clone()));
            let ok = self.rt_call(
                "ts_array_made_for",
                vec![source.clone(), elem_ops_operand(elem)],
                Ty::Bool,
                Repr::Int,
            );
            let ok = self.materialise(ok, Ty::Bool, Repr::Int);
            let out = self.temp(wanted.clone(), Repr::F64);
            let (same, copy, join) = (self.fresh(), self.fresh(), self.fresh());
            self.terminate(Term::If { cond: ok, then: same, else_: copy });
            self.start(same);
            self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(source.clone())));
            self.terminate(Term::Goto(join));
            self.start(copy);
            if *elem == Ty::Num {
                let fast_ty = wanted.clone().opt();
                let fast = self.rt_call(
                    "ts_array_unbox_f64",
                    vec![source.clone(), elem_ops_operand(elem)],
                    fast_ty.clone(),
                    Repr::F64,
                );
                let fast = self.into_temp(fast, fast_ty.clone(), Repr::F64);
                let has_fast = self.into_temp(
                    RValue::Binary(BinOp::Ne, fast.clone(), Operand::Const(Const::Undef)),
                    Ty::Bool,
                    Repr::Int,
                );
                let (fast_hit, slow_copy) = (self.fresh(), self.fresh());
                self.terminate(Term::If { cond: has_fast, then: fast_hit, else_: slow_copy });
                self.start(fast_hit);
                let (rv, _, _) = self.convert_unguarded(
                    RValue::Use(fast),
                    fast_ty,
                    Repr::F64,
                    &wanted,
                    Repr::F64,
                );
                self.emit(StmtKind::Assign(Place::Local(out), rv));
                self.terminate(Term::Goto(join));
                self.start(slow_copy);
            }
            let read = self.array_read(source, elem, |b, index| {
                b.rt_call("ts_array_unknown_at", vec![source.clone(), index], Ty::Unknown, Repr::F64)
            })?;
            self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(read)));
            self.terminate(Term::Goto(join));
            self.start(join);
            return Ok(Operand::Copy(Place::Local(out)));
        }
        self.array_read(source, elem, |b, index| {
            b.rt_call("ts_array_unknown_at", vec![source.clone(), index], Ty::Unknown, Repr::F64)
        })
    }

    fn unknown_record_as(&mut self, value: &Operand, elem: &Ty) -> R<Operand> {
        let slots = Ty::Dict(Arc::new(Ty::Unknown));
        let cells = matches!(elem, Ty::Unknown | Ty::Any);
        let global = Ty::Module(Dep::Builtin("globalThis"));
        let has_global = self.described_set.contains(&global);
        let has_boxed = self.described_has_obj;
        let wanted = Ty::Dict(Arc::new(elem.clone()));

        if !has_global && !has_boxed {
            self.narrow_guard(value, &Ty::Unknown, &slots);
            let source = self.sum_get(&Ty::Unknown, &slots, value.clone());
            let source = self.into_temp(source, slots, Repr::F64);
            return if cells { Ok(source) } else { self.record_typed(&source, elem) };
        }

        let out = self.temp(wanted, Repr::F64);
        let join = self.fresh();

        // The global object, boxed where a program wrote `globalThis as
        // unknown`, is read as the record of the names it has.
        if has_global {
            let (is, other) = (self.fresh(), self.fresh());
            let test = RValue::DescIs {
                value: value.clone(),
                ask: crate::mir::DescAsk::Exact(global),
                tag: self.desc_tag(&Ty::Unknown),
            };
            let cond = self.into_temp(test, Ty::Bool, Repr::Int);
            self.terminate(Term::If { cond, then: is, else_: other });
            self.start(is);
            let record = self.global_record(elem)?;
            self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(record)));
            self.terminate(Term::Goto(join));
            self.start(other);
        }

        // An object the program made, boxed as its layout or class, is the
        // record of its fields, a copy as a layout read as a record is:
        // `opts as Record<string, unknown>` after the options crossed an
        // `unknown`. A record is itself where its slots are cells.
        if has_boxed
            && let Some(is_record) = self.narrow_test(value, &Ty::Unknown, &slots)
        {
            let (record, other) = (self.fresh(), self.fresh());
            self.terminate(Term::If { cond: is_record, then: record, else_: other });
            self.start(record);
            let source = self.sum_get(&Ty::Unknown, &slots, value.clone());
            let source = self.into_temp(source, slots.clone(), Repr::F64);
            let copied = if cells { source } else { self.record_typed(&source, elem)? };
            self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(copied)));
            self.terminate(Term::Goto(join));
            self.start(other);
            let fields = if cells {
                self.boxed_fields_view(value)
            } else {
                self.boxed_fields(value)
            };
            let given = self.into_temp(
                RValue::Binary(BinOp::Ne, fields.clone(), Operand::Const(Const::Undef)),
                Ty::Bool,
                Repr::Int,
            );
            let (found, none) = (self.fresh(), self.fresh());
            self.terminate(Term::If { cond: given, then: found, else_: none });
            self.start(found);
            let (rv, _, _) = self.convert(RValue::Use(fields), crate::infer::rest_ty(), Repr::F64, &slots, Repr::F64);
            let fields = self.into_temp(rv, slots.clone(), Repr::F64);
            let copied = if cells { fields } else { self.record_typed(&fields, elem)? };
            self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(copied)));
            self.terminate(Term::Goto(join));
            self.start(none);
            let refuse = self.rt_call("ts_unknown_cast", vec![], Ty::Void, Repr::Int);
            self.emit(StmtKind::Eval(refuse));
            self.terminate(Term::Unreachable);
            self.start(join);
            return Ok(Operand::Copy(Place::Local(out)));
        }

        self.narrow_guard(value, &Ty::Unknown, &slots);
        let source = self.sum_get(&Ty::Unknown, &slots, value.clone());
        let source = self.into_temp(source, slots, Repr::F64);
        let copied = if cells { source } else { self.record_typed(&source, elem)? };
        self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(copied)));
        self.terminate(Term::Goto(join));
        self.start(join);
        Ok(Operand::Copy(Place::Local(out)))
    }

    /// The record of a boxed layout's fields, or of a boxed instance's own
    /// enumerable ones, or `undefined` for a value that is neither: one
    /// function testing every layout and class the program boxes,
    /// where a read of an `unknown` as a record and a spread of one each wrote
    /// that test and the copy of each layout's fields out in place.
    pub(in crate::build) fn boxed_fields(&mut self, value: &Operand) -> Operand {
        self.boxed_record(value, true)
    }

    /// Zero-copy COW `TsMap` view over a boxed non-widened `Shape` or
    /// non-native `Class`, falling back to `boxed_fields` for widened shapes,
    /// native classes, and builder-fresh descriptors, or `undefined` for
    /// non-object values.
    fn boxed_fields_view(&mut self, value: &Operand) -> Operand {
        let held = crate::infer::rest_ty();
        let name = match &self.boxed_fields_view_reader {
            Some(name) => name.clone(),
            None => {
                let name = "ts.unknown.fields_view".to_string();
                self.boxed_fields_view_reader = Some(name.clone());
                if self.defer_witnesses {
                    self.defer_helper(crate::build::DeferredHelper::BoxedFieldsView {
                        name: name.clone(),
                    });
                } else {
                    match self.build_boxed_fields_view_body(&name) {
                        Ok(body) => self.extra.push(body),
                        Err(e) => self.record(e),
                    }
                }
                name
            }
        };
        let call = self.user_call(name, vec![value.clone()], held.clone(), Repr::F64);
        self.into_temp(call, held, Repr::F64)
    }

    fn ensure_shape_view_ops_helpers(&mut self) -> R<()> {
        if self.shape_view_ops_built {
            return Ok(());
        }
        self.shape_view_ops_built = true;
        let names = crate::mir::SHAPE_VIEW_OPS_HELPERS;
        if self.defer_witnesses {
            self.defer_helper(crate::build::DeferredHelper::ViewOpsGetStr { name: names[0].to_string() });
            self.defer_helper(crate::build::DeferredHelper::ViewOpsHasOwnStr { name: names[1].to_string() });
            self.defer_helper(crate::build::DeferredHelper::ViewOpsHasInStr { name: names[2].to_string() });
            self.defer_helper(crate::build::DeferredHelper::ViewOpsGetSym { name: names[3].to_string() });
            self.defer_helper(crate::build::DeferredHelper::ViewOpsHasSym { name: names[4].to_string() });
            self.defer_helper(crate::build::DeferredHelper::ViewOpsMaterialize { name: names[5].to_string() });
        } else {
            let b0 = self.build_view_ops_get_str_body(names[0])?;
            let b1 = self.build_view_ops_has_str_body(names[1], false)?;
            let b2 = self.build_view_ops_has_str_body(names[2], true)?;
            let b3 = self.build_view_ops_get_sym_body(names[3])?;
            let b4 = self.build_view_ops_has_sym_body(names[4])?;
            let b5 = self.build_view_ops_materialize_body(names[5]);
            self.extra.extend([b0, b1, b2, b3, b4, b5]);
        }
        Ok(())
    }

    fn view_described_reader(&mut self, presence: Option<bool>) -> R<String> {
        if let Some(name) = self.described_readers.get(&presence) {
            return Ok(name.clone());
        }
        let name = format!(
            "ts.described.{}.{}",
            if presence.is_some() { "has" } else { "get" },
            self.described_readers.len()
        );
        self.described_readers.insert(presence, name.clone());
        let flag = presence.unwrap_or(false);
        if self.defer_witnesses {
            self.defer_helper(crate::build::DeferredHelper::DescribedReader {
                name: name.clone(),
                presence: flag,
            });
            return Ok(name);
        }
        match self.build_described_reader_body(&name, flag) {
            Ok(body) => {
                self.extra.push(body);
                Ok(name)
            }
            Err(e) => {
                self.described_readers.remove(&presence);
                Err(e)
            }
        }
    }

    pub(in crate::build) fn build_boxed_fields_view_body(&mut self, name: &str) -> R<Body> {
        let held = crate::infer::rest_ty();
        let saved = self.swap_out();
        let saved_unwind_entry = std::mem::take(&mut self.unwind_entry);
        self.body = Body::new(name.to_string(), (held.clone(), Repr::F64));
        self.body.small = true;
        let input_l = self.body.new_local(Ty::Unknown, Repr::F64, None);
        self.body.params.push(input_l);
        let entry = self.fresh();
        self.start_entry(entry);
        let input = Operand::Copy(Place::Local(input_l));
        let record = Ty::Dict(Arc::new(Ty::Unknown));

        let mut view_ids: Vec<i64> = Vec::new();
        let mut fallback_ids: Vec<i64> = Vec::new();
        for (i, ty) in self.described_ids_slice().iter().enumerate() {
            if !self.desc_allowed(ty) {
                continue;
            }
            match ty {
                Ty::Shape(s) => {
                    if !self.a.widened.contains_key(s) {
                        view_ids.push(i as i64);
                    } else {
                        fallback_ids.push(i as i64);
                    }
                }
                Ty::Class(c) => {
                    if crate::infer::Infer::native_of(self.a, c).is_none()
                        && self.a.classes.get(c).is_some_and(|ci| ci.native.is_none())
                    {
                        view_ids.push(i as i64);
                    } else {
                        fallback_ids.push(i as i64);
                    }
                }
                _ => {}
            }
        }
        let has_fresh_fallback = self
            .fresh_descs
            .iter()
            .any(|t| matches!(t, Ty::Shape(_) | Ty::Class(_)));

        let built: R<()> = (|| {
            if view_ids.is_empty() {
                let fields = self.boxed_fields(&input);
                self.terminate(Term::Return(Some(fields)));
                return Ok(());
            }
            self.ensure_shape_view_ops_helpers()?;
            let out = self.temp(held.clone(), Repr::F64);
            let join = self.fresh();
            let none_bb = self.fresh();

            let tag = self.into_temp(RValue::SumTag(input.clone()), Ty::Num, Repr::Int);
            let boxed_tag = Operand::Const(Const::Int(i64::from(self.desc_tag(&Ty::Unknown))));
            let is_desc = self.into_temp(RValue::Binary(BinOp::Eq, tag, boxed_tag), Ty::Bool, Repr::Int);
            let non_null = self.into_temp(
                RValue::Binary(BinOp::Ne, input.clone(), Operand::Const(Const::Null)),
                Ty::Bool,
                Repr::Int,
            );
            let non_undef = self.into_temp(
                RValue::Binary(BinOp::Ne, input.clone(), Operand::Const(Const::Undef)),
                Ty::Bool,
                Repr::Int,
            );
            let present = self.into_temp(RValue::Binary(BinOp::BitAnd, non_null, non_undef), Ty::Bool, Repr::Int);
            let both = self.into_temp(RValue::Binary(BinOp::BitAnd, is_desc, present), Ty::Bool, Repr::Int);
            let read_bb = self.fresh();
            self.terminate(Term::If { cond: both, then: read_bb, else_: none_bb });

            self.start(read_bb);
            let id = self.into_temp(RValue::DescId(input.clone()), Ty::Num, Repr::Int);
            let view_bb = self.fresh();
            let fallback_bb = (!fallback_ids.is_empty() || has_fresh_fallback).then(|| self.fresh());
            let mut arms: Vec<(Const, BlockId)> = Vec::with_capacity(view_ids.len() + fallback_ids.len());
            for did in view_ids {
                arms.push((Const::Int(did), view_bb));
            }
            if let Some(fb) = fallback_bb {
                for did in fallback_ids {
                    arms.push((Const::Int(did), fb));
                }
            }
            let switch_default = if has_fresh_fallback { self.fresh() } else { none_bb };
            self.terminate(Term::Switch { scrutinee: id.clone(), arms, default: switch_default });

            if has_fresh_fallback {
                self.start(switch_default);
                let desc_len = self.described_ids_slice().len() as i64;
                let is_fresh = self.into_temp(
                    RValue::Binary(BinOp::Ge, id, Operand::Const(Const::Int(desc_len))),
                    Ty::Bool,
                    Repr::Int,
                );
                let fb = fallback_bb.expect("fresh fallback block");
                self.terminate(Term::If { cond: is_fresh, then: fb, else_: none_bb });
            }

            self.start(view_bb);
            let view = self.rt_call(
                "ts_map_new_view",
                vec![input.clone(), Operand::Const(Const::Global("ts.shape_view_ops"))],
                record.clone(),
                Repr::F64,
            );
            let view = self.into_temp(view, record.clone(), Repr::F64);
            let (rv, _, _) = self.convert(RValue::Use(view), record, Repr::F64, &held, Repr::F64);
            self.emit(StmtKind::Assign(Place::Local(out), rv));
            self.terminate(Term::Goto(join));

            if let Some(fb) = fallback_bb {
                self.start(fb);
                let fields = self.boxed_fields(&input);
                self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(fields)));
                self.terminate(Term::Goto(join));
            }

            self.start(none_bb);
            self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(Operand::Const(Const::Undef))));
            self.terminate(Term::Goto(join));

            self.start(join);
            self.terminate(Term::Return(Some(Operand::Copy(Place::Local(out)))));
            Ok(())
        })();

        let body = std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int)));
        self.unwind_entry = saved_unwind_entry;
        self.swap_in(saved);
        built?;
        Ok(body)
    }

    pub(in crate::build) fn build_view_ops_get_str_body(&mut self, name: &str) -> R<Body> {
        let saved = self.swap_out();
        let saved_unwind_entry = std::mem::take(&mut self.unwind_entry);
        self.body = Body::new(name.to_string(), (Ty::Unknown, Repr::F64));
        self.body.small = true;
        let src_l = self.body.new_local(Ty::Unknown, Repr::F64, None);
        let key_l = self.body.new_local(Ty::Str, Repr::F64, None);
        self.body.params.extend([src_l, key_l]);
        let entry = self.fresh();
        self.start_entry(entry);
        let src = Operand::Copy(Place::Local(src_l));
        let key = Operand::Copy(Place::Local(key_l));
        let built: R<()> = (|| {
            let out = self.described_property_get(&src, &Ty::Unknown, key)?;
            self.terminate(Term::Return(Some(out)));
            Ok(())
        })();
        let body = std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int)));
        self.unwind_entry = saved_unwind_entry;
        self.swap_in(saved);
        built?;
        Ok(body)
    }

    pub(in crate::build) fn build_view_ops_has_str_body(&mut self, name: &str, inherited: bool) -> R<Body> {
        let saved = self.swap_out();
        let saved_unwind_entry = std::mem::take(&mut self.unwind_entry);
        self.body = Body::new(name.to_string(), (Ty::Num, Repr::Int));
        self.body.small = true;
        let src_l = self.body.new_local(Ty::Unknown, Repr::F64, None);
        let key_l = self.body.new_local(Ty::Str, Repr::F64, None);
        self.body.params.extend([src_l, key_l]);
        let entry = self.fresh();
        self.start_entry(entry);
        let src = Operand::Copy(Place::Local(src_l));
        let key = Operand::Copy(Place::Local(key_l));
        let built: R<()> = (|| {
            let reader = self.view_described_reader(Some(inherited))?;
            let call = self.user_call(reader, vec![src, key], Ty::Num, Repr::Int);
            let out = self.into_temp(call, Ty::Num, Repr::Int);
            self.terminate(Term::Return(Some(out)));
            Ok(())
        })();
        let body = std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int)));
        self.unwind_entry = saved_unwind_entry;
        self.swap_in(saved);
        built?;
        Ok(body)
    }

    pub(in crate::build) fn build_view_ops_get_sym_body(&mut self, name: &str) -> R<Body> {
        let saved = self.swap_out();
        let saved_unwind_entry = std::mem::take(&mut self.unwind_entry);
        self.body = Body::new(name.to_string(), (Ty::Unknown, Repr::F64));
        self.body.small = true;
        let src_l = self.body.new_local(Ty::Unknown, Repr::F64, None);
        let sym_l = self.body.new_local(Ty::Symbol, Repr::F64, None);
        self.body.params.extend([src_l, sym_l]);
        let entry = self.fresh();
        self.start_entry(entry);
        let src = Operand::Copy(Place::Local(src_l));
        let sym = Operand::Copy(Place::Local(sym_l));
        let built: R<()> = (|| {
            let out = self.temp(Ty::Unknown, Repr::F64);
            let join = self.fresh();
            let check_rest = self.fresh();

            let pkey = self.rt_call("ts_symbol_prop_key", vec![sym.clone()], Ty::Str.opt(), Repr::F64);
            let pkey = self.into_temp(pkey, Ty::Str.opt(), Repr::F64);
            let has_pkey = self.into_temp(
                RValue::Binary(BinOp::Ne, pkey.clone(), Operand::Const(Const::Undef)),
                Ty::Bool,
                Repr::Int,
            );
            let look_pkey = self.fresh();
            self.terminate(Term::If { cond: has_pkey, then: look_pkey, else_: check_rest });
            self.start(look_pkey);
            let (s_rv, _, _) = self.convert(RValue::Use(pkey), Ty::Str.opt(), Repr::F64, &Ty::Str, Repr::F64);
            let s_op = self.materialise(s_rv, Ty::Str, Repr::F64);
            let got = self.described_property_get(&src, &Ty::Unknown, s_op)?;
            let got_hit = self.into_temp(
                RValue::Binary(BinOp::Ne, got.clone(), Operand::Const(Const::Undef)),
                Ty::Bool,
                Repr::Int,
            );
            let pkey_hit = self.fresh();
            self.terminate(Term::If { cond: got_hit, then: pkey_hit, else_: check_rest });
            self.start(pkey_hit);
            self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(got)));
            self.terminate(Term::Goto(join));

            self.start(check_rest);
            let mut rest_holders: Vec<(i64, Ty)> = Vec::new();
            for (did, ty) in self.live_described_ids() {
                match ty {
                    Ty::Shape(s) if self.may_hold_rest(*s) => rest_holders.push((did, ty.clone())),
                    Ty::Class(c)
                        if crate::infer::Infer::native_of(self.a, c).is_none()
                            && crate::infer::class_rest_slot(self.a, c).is_some() =>
                    {
                        rest_holders.push((did, ty.clone()));
                    }
                    _ => {}
                }
            }
            let default_bb = self.fresh();
            if !rest_holders.is_empty() {
                let id = self.into_temp(RValue::DescId(src.clone()), Ty::Num, Repr::Int);
                let mut arms: Vec<(Const, BlockId)> = Vec::with_capacity(rest_holders.len());
                let mut plan: Vec<(BlockId, Ty)> = Vec::with_capacity(rest_holders.len());
                for (did, holder) in rest_holders {
                    let bb = self.fresh();
                    arms.push((Const::Int(did), bb));
                    plan.push((bb, holder));
                }
                self.terminate(Term::Switch { scrutinee: id, arms, default: default_bb });
                let dict_ty = Ty::Dict(Arc::new(Ty::Unknown));
                for (bb, holder) in plan {
                    self.start(bb);
                    let raw = self.into_temp(
                        RValue::SumGet {
                            value: src.clone(),
                            ty: holder.clone(),
                            slot: crate::ty::SumSlot::Desc,
                        },
                        holder.clone(),
                        Repr::F64,
                    );
                    let rest = match &holder {
                        Ty::Shape(s) => self.rest_of(&raw, *s)?,
                        Ty::Class(c) => self.class_rest_of(&raw, c)?,
                        _ => unreachable!("only shapes and classes hold rest"),
                    };
                    let has_rest = self.into_temp(
                        RValue::Binary(BinOp::Ne, rest.clone(), Operand::Const(Const::Undef)),
                        Ty::Bool,
                        Repr::Int,
                    );
                    let read_rest = self.fresh();
                    self.terminate(Term::If { cond: has_rest, then: read_rest, else_: default_bb });
                    self.start(read_rest);
                    let (rv, _, _) =
                        self.convert(RValue::Use(rest), crate::infer::rest_ty(), Repr::F64, &dict_ty, Repr::F64);
                    let rest_dict = self.into_temp(rv, dict_ty.clone(), Repr::F64);
                    let val = self.dict_get_sym(rest_dict, sym.clone(), &Ty::Unknown, Ty::Unknown, Repr::F64);
                    self.emit(StmtKind::Assign(Place::Local(out), val));
                    self.terminate(Term::Goto(join));
                }
            } else {
                self.terminate(Term::Goto(default_bb));
            }
            self.start(default_bb);
            self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(Operand::Const(Const::Undef))));
            self.terminate(Term::Goto(join));
            self.start(join);
            self.terminate(Term::Return(Some(Operand::Copy(Place::Local(out)))));
            Ok(())
        })();
        let body = std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int)));
        self.unwind_entry = saved_unwind_entry;
        self.swap_in(saved);
        built?;
        Ok(body)
    }

    pub(in crate::build) fn build_view_ops_has_sym_body(&mut self, name: &str) -> R<Body> {
        let saved = self.swap_out();
        let saved_unwind_entry = std::mem::take(&mut self.unwind_entry);
        self.body = Body::new(name.to_string(), (Ty::Num, Repr::Int));
        self.body.small = true;
        let src_l = self.body.new_local(Ty::Unknown, Repr::F64, None);
        let sym_l = self.body.new_local(Ty::Symbol, Repr::F64, None);
        self.body.params.extend([src_l, sym_l]);
        let entry = self.fresh();
        self.start_entry(entry);
        let src = Operand::Copy(Place::Local(src_l));
        let sym = Operand::Copy(Place::Local(sym_l));
        let built: R<()> = (|| {
            let out = self.temp(Ty::Num, Repr::Int);
            let join = self.fresh();
            let check_rest = self.fresh();

            let pkey = self.rt_call("ts_symbol_prop_key", vec![sym.clone()], Ty::Str.opt(), Repr::F64);
            let pkey = self.into_temp(pkey, Ty::Str.opt(), Repr::F64);
            let has_pkey = self.into_temp(
                RValue::Binary(BinOp::Ne, pkey.clone(), Operand::Const(Const::Undef)),
                Ty::Bool,
                Repr::Int,
            );
            let look_pkey = self.fresh();
            self.terminate(Term::If { cond: has_pkey, then: look_pkey, else_: check_rest });
            self.start(look_pkey);
            let (s_rv, _, _) = self.convert(RValue::Use(pkey), Ty::Str.opt(), Repr::F64, &Ty::Str, Repr::F64);
            let s_op = self.materialise(s_rv, Ty::Str, Repr::F64);
            let reader = self.view_described_reader(Some(false))?;
            let ans = self.user_call(reader, vec![src.clone(), s_op], Ty::Num, Repr::Int);
            let ans = self.into_temp(ans, Ty::Num, Repr::Int);
            let hit = self.into_temp(
                RValue::Binary(BinOp::Ne, ans, Operand::Const(Const::Int(0))),
                Ty::Bool,
                Repr::Int,
            );
            let pkey_hit = self.fresh();
            self.terminate(Term::If { cond: hit, then: pkey_hit, else_: check_rest });
            self.start(pkey_hit);
            self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(Operand::Const(Const::Int(1)))));
            self.terminate(Term::Goto(join));

            self.start(check_rest);
            let mut rest_holders: Vec<(i64, Ty)> = Vec::new();
            for (did, ty) in self.live_described_ids() {
                match ty {
                    Ty::Shape(s) if self.may_hold_rest(*s) => rest_holders.push((did, ty.clone())),
                    Ty::Class(c)
                        if crate::infer::Infer::native_of(self.a, c).is_none()
                            && crate::infer::class_rest_slot(self.a, c).is_some() =>
                    {
                        rest_holders.push((did, ty.clone()));
                    }
                    _ => {}
                }
            }
            let default_bb = self.fresh();
            if !rest_holders.is_empty() {
                let id = self.into_temp(RValue::DescId(src.clone()), Ty::Num, Repr::Int);
                let mut arms: Vec<(Const, BlockId)> = Vec::with_capacity(rest_holders.len());
                let mut plan: Vec<(BlockId, Ty)> = Vec::with_capacity(rest_holders.len());
                for (did, holder) in rest_holders {
                    let bb = self.fresh();
                    arms.push((Const::Int(did), bb));
                    plan.push((bb, holder));
                }
                self.terminate(Term::Switch { scrutinee: id, arms, default: default_bb });
                let dict_ty = Ty::Dict(Arc::new(Ty::Unknown));
                for (bb, holder) in plan {
                    self.start(bb);
                    let raw = self.into_temp(
                        RValue::SumGet {
                            value: src.clone(),
                            ty: holder.clone(),
                            slot: crate::ty::SumSlot::Desc,
                        },
                        holder.clone(),
                        Repr::F64,
                    );
                    let rest = match &holder {
                        Ty::Shape(s) => self.rest_of(&raw, *s)?,
                        Ty::Class(c) => self.class_rest_of(&raw, c)?,
                        _ => unreachable!("only shapes and classes hold rest"),
                    };
                    let has_rest = self.into_temp(
                        RValue::Binary(BinOp::Ne, rest.clone(), Operand::Const(Const::Undef)),
                        Ty::Bool,
                        Repr::Int,
                    );
                    let read_rest = self.fresh();
                    self.terminate(Term::If { cond: has_rest, then: read_rest, else_: default_bb });
                    self.start(read_rest);
                    let (rv, _, _) =
                        self.convert(RValue::Use(rest), crate::infer::rest_ty(), Repr::F64, &dict_ty, Repr::F64);
                    let rest_dict = self.into_temp(rv, dict_ty.clone(), Repr::F64);
                    let has = self.rt_call("ts_dict_has_sym", vec![rest_dict, sym.clone()], Ty::Bool, Repr::Int);
                    let has = self.into_temp(has, Ty::Bool, Repr::Int);
                    let rest_hit = self.fresh();
                    self.terminate(Term::If { cond: has, then: rest_hit, else_: default_bb });
                    self.start(rest_hit);
                    self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(Operand::Const(Const::Int(1)))));
                    self.terminate(Term::Goto(join));
                }
            } else {
                self.terminate(Term::Goto(default_bb));
            }
            self.start(default_bb);
            self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(Operand::Const(Const::Int(0)))));
            self.terminate(Term::Goto(join));
            self.start(join);
            self.terminate(Term::Return(Some(Operand::Copy(Place::Local(out)))));
            Ok(())
        })();
        let body = std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int)));
        self.unwind_entry = saved_unwind_entry;
        self.swap_in(saved);
        built?;
        Ok(body)
    }

    pub(in crate::build) fn build_view_ops_materialize_body(&mut self, name: &str) -> Body {
        let record = Ty::Dict(Arc::new(Ty::Unknown));
        let saved = self.swap_out();
        let saved_unwind_entry = std::mem::take(&mut self.unwind_entry);
        self.body = Body::new(name.to_string(), (Ty::Void, Repr::Int));
        self.body.small = true;
        let dst_l = self.body.new_local(record, Repr::F64, None);
        let src_l = self.body.new_local(Ty::Unknown, Repr::F64, None);
        self.body.params.extend([dst_l, src_l]);
        let entry = self.fresh();
        self.start_entry(entry);
        let dst = Operand::Copy(Place::Local(dst_l));
        let src = Operand::Copy(Place::Local(src_l));
        self.spread_unknown_into(&dst, &src);
        self.terminate(Term::Return(None));
        let body = std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int)));
        self.unwind_entry = saved_unwind_entry;
        self.swap_in(saved);
        body
    }

    /// The same of a boxed layout alone, for a read of an `unknown` into a
    /// layout: a layout's fields are its own enumerable data, so its record
    /// is every property a read by name finds, where an instance's is not,
    /// an error's `name` and `message` being read but not enumerated.
    fn boxed_layout_fields(&mut self, value: &Operand) -> Operand {
        self.boxed_record(value, false)
    }

    /// The record of every property a read by name finds on a boxed
    /// instance, non-enumerable ones included, or `undefined` for a value
    /// that is none: what a read of an `unknown` into a layout takes an
    /// instance through, one function for the program where a reader for each
    /// pair of class and layout was most of a large program's readers. Only
    /// fields: a getter runs when it is read, so a layout naming one is read
    /// by name instead.
    fn boxed_instance_props(&mut self, value: &Operand) -> Operand {
        let held = crate::infer::rest_ty();
        let name = match &self.instance_props_reader {
            Some(name) => name.clone(),
            None => {
                let name = "ts.unknown.instance_props".to_string();
                self.instance_props_reader = Some(name.clone());
                if self.defer_witnesses {
                    self.defer_helper(crate::build::DeferredHelper::BoxedInstanceProps {
                        name: name.clone(),
                    });
                } else {
                    let body = self.build_boxed_instance_props_body(&name);
                    self.extra.push(body);
                }
                name
            }
        };
        let call = self.user_call(name, vec![value.clone()], held.clone(), Repr::F64);
        self.into_temp(call, held, Repr::F64)
    }

    pub(in crate::build) fn build_boxed_instance_props_body(&mut self, name: &str) -> Body {
        let held = crate::infer::rest_ty();
        let saved = self.swap_out();
        self.body = Body::new(name.to_string(), (held.clone(), Repr::F64));
        self.body.small = true;
        let input = self.body.new_local(Ty::Unknown, Repr::F64, None);
        self.body.params.push(input);
        let entry = self.fresh();
        self.start_entry(entry);
        let input = Operand::Copy(Place::Local(input));
        let record = Ty::Dict(Arc::new(Ty::Unknown));
        let classes: Vec<Ty> = if let Some(ref entries) = self.live_desc_entries {
            entries
                .iter()
                .map(|(_, t)| t)
                .filter(|t| matches!(t, Ty::Class(c) if crate::infer::Infer::native_of(self.a, c).is_none()))
                .cloned()
                .collect()
        } else {
            self.a.described.iter()
                .chain(self.fresh_descs.iter().filter(|t| !self.described_set.contains(t)))
                .filter(|t| matches!(t, Ty::Class(c) if crate::infer::Infer::native_of(self.a, c).is_none()))
                .cloned()
                .collect()
        };
        let classes: HashSet<Ty> = crate::infer::with_descendants(self.a, classes)
            .into_iter()
            .filter(|t| self.desc_allowed(t))
            .collect();
        let out = self.temp(held.clone(), Repr::F64);
        let join = self.fresh();
        let built = self.desc_switch(&input, Some(&Ty::Unknown), join, |_, t| classes.contains(t), |b, object, ty| {
            let Ty::Class(class) = ty else { unreachable!("only classes are admitted") };
            let helper = b.build_instance_props_helper(class, ty, &record, &held);
            let call = b.user_call(helper, vec![object], held.clone(), Repr::F64);
            b.emit(StmtKind::Assign(Place::Local(out), call));
            Ok(())
        });
        if let Err(e) = built { self.record(e); }
        self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(Operand::Const(Const::Undef))));
        self.terminate(Term::Goto(join));
        self.start(join);
        self.terminate(Term::Return(Some(Operand::Copy(Place::Local(out)))));
        let body = std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int)));
        self.swap_in(saved);
        body
    }

    fn build_instance_props_helper(&mut self, class: &str, ty: &Ty, record: &Ty, held: &Ty) -> String {
        let name = format!("ts.unknown.inst.{class}");
        if !self.lifted.insert(name.clone()) {
            return name;
        }
        let saved = self.swap_out();
        self.body = Body::new(name.clone(), (held.clone(), Repr::F64));
        self.body.small = true;
        let param = self.body.new_local(ty.clone(), Repr::F64, None);
        self.body.params.push(param);
        let entry = self.fresh();
        self.start_entry(entry);
        let object = Operand::Copy(Place::Local(param));
        let made = self.dict_new(&Ty::Unknown, record.clone());
        let d = self.into_temp(made, record.clone(), Repr::F64);
        let names: Vec<String> = self.a.classes.get(class)
            .map(|info| info.fields.iter().map(|f| f.name.clone()).filter(|n| !n.starts_with('#')).collect())
            .unwrap_or_default();
        for field in names {
            let Ok(Some((rv, t, r))) = self.named_field_value(&object, ty, &field, self.span) else { continue };
            let (cv, ct, cr) = self.convert(rv, t, r, &Ty::Unknown, Repr::F64);
            let cell = self.materialise(cv, ct, cr);
            let key = Operand::Const(Const::Str(self.intern(&field)));
            self.dict_set(d.clone(), key, cell);
        }
        if crate::infer::class_rest_slot(self.a, class).is_some()
            && let Ok(rest) = self.class_rest_of(&object, class)
        {
            let has = self.into_temp(
                RValue::Binary(BinOp::Ne, rest.clone(), Operand::Const(Const::Undef)),
                Ty::Bool,
                Repr::Int,
            );
            let (copy, skip) = (self.fresh(), self.fresh());
            self.terminate(Term::If { cond: has, then: copy, else_: skip });
            self.start(copy);
            let (rv, _, _) =
                self.convert(RValue::Use(rest), crate::infer::rest_ty(), Repr::F64, record, Repr::F64);
            let rest_dict = self.into_temp(rv, record.clone(), Repr::F64);
            let ext = self.rt_call("ts_map_extend", vec![d.clone(), rest_dict], Ty::Void, Repr::Int);
            self.emit(StmtKind::Eval(ext));
            self.terminate(Term::Goto(skip));
            self.start(skip);
        }
        let (rv, _, _) = self.convert(RValue::Use(d), record.clone(), Repr::F64, held, Repr::F64);
        let out = self.into_temp(rv, held.clone(), Repr::F64);
        self.terminate(Term::Return(Some(out)));
        let body = std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int)));
        self.swap_in(saved);
        self.extra.push(body);
        name
    }

    fn build_boxed_record_helper(&mut self, layout: &Ty, record: &Ty, held: &Ty) -> String {
        let name = match layout {
            Ty::Shape(id) => format!("ts.unknown.rec.s{id}"),
            Ty::Class(c) => format!("ts.unknown.rec.c.{c}"),
            other => format!("ts.unknown.rec.{}", crate::ty::sanitise_ty(&self.a.show(other).to_string())),
        };
        if !self.lifted.insert(name.clone()) {
            return name;
        }
        let saved = self.swap_out();
        self.body = Body::new(name.clone(), (held.clone(), Repr::F64));
        self.body.small = true;
        let param = self.body.new_local(layout.clone(), Repr::F64, None);
        self.body.params.push(param);
        let entry = self.fresh();
        self.start_entry(entry);
        let raw = Operand::Copy(Place::Local(param));
        let (rv, t, r) = self.convert(RValue::Use(raw), layout.clone(), Repr::F64, record, Repr::F64);
        let made = self.materialise(rv, t, r);
        let (rv, _, _) = self.convert(RValue::Use(made), record.clone(), Repr::F64, held, Repr::F64);
        let out = self.into_temp(rv, held.clone(), Repr::F64);
        self.terminate(Term::Return(Some(out)));
        let body = std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int)));
        self.swap_in(saved);
        self.extra.push(body);
        name
    }

    /// Whether a layout can be read out of an instance through the record of
    /// its fields: every name the layout has is a field there or absent, none
    /// a method or a getter, which a read by name runs.
    fn reads_by_record(&self, class: &str, shape: u32) -> bool {
        let Some(info) = self.a.classes.get(class) else { return false };
        if info.instance_proto.is_some() {
            return false;
        }
        let class_ty = Ty::Class(class.to_string());
        self.a.shapes[shape as usize].fields.iter().all(|f| {
            info.field(&f.name).is_some()
                || (!info.methods.contains_key(&f.name)
                    && self.a.bound_method(&class_ty, &f.name).is_none()
                    && !info.getters.contains_key(&f.name)
                    && self.a.proto_slot(class, &f.name).is_none()
                    && info.base.as_deref().is_none_or(|b| {
                        !self
                            .a
                            .classes
                            .get(b)
                            .is_some_and(|bi| bi.methods.contains_key(&f.name) || bi.getters.contains_key(&f.name))
                    }))
        })
    }

    fn boxed_record(&mut self, value: &Operand, instances: bool) -> Operand {
        let held = crate::infer::rest_ty();
        let name = match self.boxed_fields_readers.get(&instances) {
            Some(name) => name.clone(),
            None => {
                let name = if instances { "ts.unknown.fields" } else { "ts.unknown.layout_fields" }.to_string();
                self.boxed_fields_readers.insert(instances, name.clone());
                if self.defer_witnesses {
                    self.defer_helper(crate::build::DeferredHelper::BoxedRecord {
                        name: name.clone(),
                        include_instances: instances,
                    });
                } else {
                    let body = self.build_boxed_record_body(&name, instances);
                    self.extra.push(body);
                }
                name
            }
        };
        let call = self.user_call(name, vec![value.clone()], held.clone(), Repr::F64);
        self.into_temp(call, held, Repr::F64)
    }

    fn shape_spread_by_id_helper(&mut self) -> R<String> {
        if let Some(name) = &self.shape_spread_by_id_helper {
            return Ok(name.clone());
        }
        let name = "ts.shape.spread_by_id".to_string();
        self.shape_spread_by_id_helper = Some(name.clone());
        if self.defer_witnesses {
            self.defer_helper(crate::build::DeferredHelper::ShapeSpreadById {
                name: name.clone(),
            });
        } else {
            match self.build_shape_spread_by_id_body(&name) {
                Ok(body) => self.extra.push(body),
                Err(e) => {
                    self.shape_spread_by_id_helper = None;
                    return Err(e);
                }
            }
        }
        Ok(name)
    }

    pub(in crate::build) fn build_shape_spread_by_id_body(&mut self, name: &str) -> R<Body> {
        let record = Ty::Dict(Arc::new(Ty::Unknown));
        let saved = self.swap_out();
        let saved_unwind_entry = std::mem::take(&mut self.unwind_entry);
        self.body = Body::new(name.to_string(), (Ty::Void, Repr::Int));
        self.body.small = true;
        let dst_l = self.body.new_local(record, Repr::F64, None);
        let val_l = self.body.new_local(Ty::Unknown, Repr::F64, None);
        self.body.params.extend([dst_l, val_l]);
        let entry = self.fresh();
        self.start_entry(entry);
        let dst_op = Operand::Copy(Place::Local(dst_l));
        let val_op = Operand::Copy(Place::Local(val_l));

        let mut all_layouts: std::collections::BTreeSet<u32> = std::collections::BTreeSet::new();
        let holders: Vec<Ty> = self.described_ids_slice().iter().chain(self.fresh_descs.iter()).cloned().collect();
        for holder in &holders {
            if !self.desc_allowed(holder) {
                continue;
            }
            if let Ty::Shape(s) = holder {
                let s = *s;
                let sh = &self.a.shapes[s as usize];
                if !sh.fields.is_empty() || sh.open {
                    all_layouts.insert(s);
                }
                if let Some(wider) = self.a.widened.get(&s) {
                    for &w in wider.iter() {
                        if matches!(self.a.shape_ty(w), Ty::Shape(_))
                            && self.live_shapes_filter.as_ref().is_none_or(|live| live.contains(&w))
                        {
                            let wsh = &self.a.shapes[w as usize];
                            if !wsh.fields.is_empty() || wsh.open {
                                all_layouts.insert(w);
                            }
                        }
                    }
                }
            }
        }

        let built: R<()> = (|| {
            if let Some(&first_shape) = all_layouts.iter().next() {
                let raw_ty = Ty::Shape(first_shape);
                let raw_op = self.into_temp(
                    RValue::SumGet {
                        value: val_op,
                        ty: Ty::Described,
                        slot: crate::ty::SumSlot::Desc,
                    },
                    raw_ty,
                    Repr::F64,
                );
                let raw_local = raw_op.local().expect("materialised shape");
                let which = self.into_temp(RValue::UnionIndex(raw_op.clone()), Ty::Num, Repr::Int);
                let join = self.fresh();
                let layout_arms: Vec<(u32, u32, BlockId)> = all_layouts
                    .into_iter()
                    .filter_map(|w| {
                        let lid = self.a.layout_id(&FieldOwner::Shape(w))?;
                        Some((w, lid, self.fresh()))
                    })
                    .collect();
                let switch_arms: Vec<(Const, BlockId)> =
                    layout_arms.iter().map(|(_, lid, b)| (Const::Int(i64::from(*lid)), *b)).collect();
                self.terminate(Term::Switch { scrutinee: which, arms: switch_arms, default: join });
                for (w, _, lbb) in layout_arms {
                    self.start(lbb);
                    let at = self.borrow_temp(RValue::Use(raw_op.clone()), Ty::Shape(w), Repr::F64, raw_local);
                    let helper = self.spread_own_layout_helper(w)?;
                    let call = self.user_call(helper, vec![dst_op.clone(), at], Ty::Void, Repr::Int);
                    self.emit(StmtKind::Eval(call));
                    self.terminate(Term::Goto(join));
                }
                self.start(join);
            }
            self.terminate(Term::Return(None));
            Ok(())
        })();

        let body = std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int)));
        self.unwind_entry = saved_unwind_entry;
        self.swap_in(saved);
        built?;
        Ok(body)
    }

    pub(in crate::build) fn build_boxed_record_body(&mut self, name: &str, include_instances: bool) -> Body {
        let held = crate::infer::rest_ty();
        let saved = self.swap_out();
        let saved_unwind_entry = std::mem::take(&mut self.unwind_entry);
        self.body = Body::new(name.to_string(), (held.clone(), Repr::F64));
        self.body.small = true;
        let input = self.body.new_local(Ty::Unknown, Repr::F64, None);
        self.body.params.push(input);
        let entry = self.fresh();
        self.start_entry(entry);
        let input = Operand::Copy(Place::Local(input));
        let record = Ty::Dict(Arc::new(Ty::Unknown));
        let out = self.temp(held.clone(), Repr::F64);
        let join = self.fresh();
        if include_instances {
            let mut shape_ids: Vec<i64> = Vec::new();
            let mut class_entries: Vec<(i64, Ty)> = Vec::new();
            for (id, ty) in self.live_described_ids() {
                match ty {
                    Ty::Shape(_) => shape_ids.push(id),
                    Ty::Class(_) => class_entries.push((id, ty.clone())),
                    _ => {}
                }
            }
            if !shape_ids.is_empty() || !class_entries.is_empty() {
                let default = self.fresh();
                let tag = self.into_temp(RValue::SumTag(input.clone()), Ty::Num, Repr::Int);
                let boxed_tag = Operand::Const(Const::Int(i64::from(self.desc_tag(&Ty::Unknown))));
                let is_desc = self.into_temp(RValue::Binary(BinOp::Eq, tag, boxed_tag), Ty::Bool, Repr::Int);
                let present = self.into_temp(RValue::Binary(BinOp::Ne, input.clone(), Operand::Const(Const::Null)), Ty::Bool, Repr::Int);
                let both = self.into_temp(RValue::Binary(BinOp::BitAnd, is_desc, present), Ty::Bool, Repr::Int);
                let read = self.fresh();
                self.terminate(Term::If { cond: both, then: read, else_: default });
                self.start(read);
                let id = self.into_temp(RValue::DescId(input.clone()), Ty::Num, Repr::Int);
                let mut arms: Vec<(Const, BlockId)> = Vec::new();
                let shape_bb = if !shape_ids.is_empty() {
                    let bb = self.fresh();
                    for did in shape_ids {
                        arms.push((Const::Int(did), bb));
                    }
                    Some(bb)
                } else {
                    None
                };
                let mut class_plan: Vec<(BlockId, Ty)> = Vec::new();
                for (did, layout) in class_entries {
                    let bb = self.fresh();
                    arms.push((Const::Int(did), bb));
                    class_plan.push((bb, layout));
                }
                self.terminate(Term::Switch { scrutinee: id, arms, default });
                if let Some(bb) = shape_bb {
                    self.start(bb);
                    let made = self.dict_new(&Ty::Unknown, record.clone());
                    let dst = self.into_temp(made, record.clone(), Repr::F64);
                    match self.shape_spread_by_id_helper() {
                        Ok(helper) => {
                            let call = self.user_call(helper, vec![dst.clone(), input.clone()], Ty::Void, Repr::Int);
                            self.emit(StmtKind::Eval(call));
                        }
                        Err(e) => self.record(e),
                    }
                    let (rv, _, _) = self.convert(RValue::Use(dst), record.clone(), Repr::F64, &held, Repr::F64);
                    self.emit(StmtKind::Assign(Place::Local(out), rv));
                    self.terminate(Term::Goto(join));
                }
                for (bb, layout) in class_plan {
                    self.start(bb);
                    let raw = RValue::SumGet { value: input.clone(), ty: layout.clone(), slot: crate::ty::SumSlot::Desc };
                    let raw = self.into_temp(raw, layout.clone(), Repr::F64);
                    let helper = self.build_boxed_record_helper(&layout, &record, &held);
                    let call = self.user_call(helper, vec![raw], held.clone(), Repr::F64);
                    self.emit(StmtKind::Assign(Place::Local(out), call));
                    self.terminate(Term::Goto(join));
                }
                self.start(default);
            }
            self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(Operand::Const(Const::Undef))));
        } else {
            // The instances' record less the instances, rather than a
            // second copy of every layout's conversion.
            let classes: Vec<Ty> = if let Some(ref entries) = self.live_desc_entries {
                entries
                    .iter()
                    .map(|(_, t)| t)
                    .filter(|t| matches!(t, Ty::Class(_)))
                    .cloned()
                    .collect()
            } else {
                self.a.described.iter()
                    .chain(self.fresh_descs.iter().filter(|t| !self.described_set.contains(t)))
                    .filter(|t| matches!(t, Ty::Class(_)))
                    .cloned()
                    .collect()
            };
            let classes: HashSet<Ty> = crate::infer::with_descendants(self.a, classes)
                .into_iter()
                .filter(|t| self.desc_allowed(t))
                .collect();
            let built = self.desc_switch(&input, Some(&Ty::Unknown), join, |_, t| classes.contains(t), |b, _, _| {
                b.emit(StmtKind::Assign(Place::Local(out), RValue::Use(Operand::Const(Const::Undef))));
                Ok(())
            });
            if let Err(e) = built { self.record(e); }
            let every = self.boxed_record(&input, true);
            self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(every)));
        }
        self.terminate(Term::Goto(join));
        self.start(join);
        self.terminate(Term::Return(Some(Operand::Copy(Place::Local(out)))));
        let body = std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int)));
        self.unwind_entry = saved_unwind_entry;
        self.swap_in(saved);
        body
    }

    /// Spread an `unknown` directly into an existing `Record<string, unknown>`
    /// (`dst`) without allocating a throwaway intermediate `TsMap`:
    /// - `null` / `undefined` / numbers / booleans: no-op
    /// - `Dict`: `ts_map_extend(dst, rec)` directly
    /// - Boxed `Shape` / `Class`: per-layout helper writing each field (and
    ///   any `rest` overflow dict) straight into `dst`.
    pub(in crate::build) fn spread_unknown_into(&mut self, dst: &Operand, value: &Operand) {
        let name = "ts.unknown.spread_into".to_string();
        if self.lifted.insert(name.clone()) {
            let record = Ty::Dict(Arc::new(Ty::Unknown));
            if self.defer_witnesses {
                self.defer_helper(crate::build::DeferredHelper::SpreadUnknown {
                    name: name.clone(),
                    target: record,
                });
            } else {
                let body = self.build_spread_unknown_body(&name, &record);
                self.extra.push(body);
            }
        }
        let call = self.user_call(name, vec![dst.clone(), value.clone()], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(call));
    }

    pub(in crate::build) fn build_spread_unknown_body(&mut self, name: &str, target: &Ty) -> Body {
        let record = target.clone();
        let saved = self.swap_out();
        let saved_unwind_entry = std::mem::take(&mut self.unwind_entry);
        self.body = Body::new(name.to_string(), (Ty::Void, Repr::Int));
        self.body.small = true;
        let dst_l = self.body.new_local(record.clone(), Repr::F64, None);
        let src_l = self.body.new_local(Ty::Unknown, Repr::F64, None);
        self.body.params.extend([dst_l, src_l]);
        let entry = self.fresh();
        self.start_entry(entry);
        let dst_op = Operand::Copy(Place::Local(dst_l));
        let src_op = Operand::Copy(Place::Local(src_l));
        let done = self.fresh();
        // Fast-path `undefined` / `null` and `Record` (`SumSlot::Rec`) inline
        // before touching `desc_switch` or `ts_spread_source`.
        let is_undef = self.into_temp(
            RValue::Binary(BinOp::Eq, src_op.clone(), Operand::Const(Const::Undef)),
            Ty::Bool,
            Repr::Int,
        );
        let is_null = self.into_temp(
            RValue::Binary(BinOp::Eq, src_op.clone(), Operand::Const(Const::Null)),
            Ty::Bool,
            Repr::Int,
        );
        let is_nil = self.into_temp(RValue::Binary(BinOp::BitOr, is_undef, is_null), Ty::Bool, Repr::Int);
        let non_nil = self.fresh();
        self.terminate(Term::If { cond: is_nil, then: done, else_: non_nil });
        self.start(non_nil);
        if let Some((_, rec_tag)) = self.a.slot_of(&Ty::Unknown, &record) {
            let tag = self.into_temp(RValue::SumTag(src_op.clone()), Ty::Num, Repr::Int);
            let is_rec = self.into_temp(
                RValue::Binary(BinOp::Eq, tag, Operand::Const(Const::Int(i64::from(rec_tag)))),
                Ty::Bool,
                Repr::Int,
            );
            let rec_arm = self.fresh();
            let not_rec = self.fresh();
            self.terminate(Term::If { cond: is_rec, then: rec_arm, else_: not_rec });
            self.start(rec_arm);
            let given = self.sum_get(&Ty::Unknown, &record, src_op.clone());
            let given = self.into_temp(given, record.clone(), Repr::F64);
            let call = self.rt_call("ts_map_extend", vec![dst_op.clone(), given], Ty::Void, Repr::Int);
            self.emit(StmtKind::Eval(call));
            self.terminate(Term::Goto(done));
            self.start(not_rec);
        }
        let mut shape_ids: Vec<i64> = Vec::new();
        let mut empty_done_ids: Vec<i64> = Vec::new();
        let mut class_entries: Vec<(i64, Ty)> = Vec::new();
        for (i, ty) in self.described_ids_slice().iter().enumerate() {
            if !self.desc_allowed(ty) {
                continue;
            }
            match ty {
                Ty::Shape(id) => {
                    if self.a.shapes[*id as usize].fields.is_empty()
                        && !self.may_hold_rest(*id)
                        && !self.a.widened.contains_key(id)
                    {
                        empty_done_ids.push(i as i64);
                    } else {
                        shape_ids.push(i as i64);
                    }
                }
                Ty::Class(c) if crate::infer::Infer::native_of(self.a, c).is_none() => {
                    if self.a.enumerable_fields(ty).unwrap_or_default().is_empty()
                        && crate::infer::class_rest_slot(self.a, c).is_none()
                    {
                        empty_done_ids.push(i as i64);
                    } else {
                        class_entries.push((i as i64, ty.clone()));
                    }
                }
                _ => {}
            }
        }
        if !shape_ids.is_empty() || !class_entries.is_empty() || !empty_done_ids.is_empty() {
            let default = self.fresh();
            let tag = self.into_temp(RValue::SumTag(src_op.clone()), Ty::Num, Repr::Int);
            let boxed_tag = Operand::Const(Const::Int(i64::from(self.desc_tag(&Ty::Unknown))));
            let is_desc = self.into_temp(RValue::Binary(BinOp::Eq, tag, boxed_tag), Ty::Bool, Repr::Int);
            let present = self.into_temp(RValue::Binary(BinOp::Ne, src_op.clone(), Operand::Const(Const::Null)), Ty::Bool, Repr::Int);
            let both = self.into_temp(RValue::Binary(BinOp::BitAnd, is_desc, present), Ty::Bool, Repr::Int);
            let read = self.fresh();
            self.terminate(Term::If { cond: both, then: read, else_: default });
            self.start(read);
            let id = self.into_temp(RValue::DescId(src_op.clone()), Ty::Num, Repr::Int);
            let mut arms: Vec<(Const, BlockId)> = Vec::new();
            for did in empty_done_ids {
                arms.push((Const::Int(did), done));
            }
            let shape_bb = if !shape_ids.is_empty() {
                let bb = self.fresh();
                for did in shape_ids {
                    arms.push((Const::Int(did), bb));
                }
                Some(bb)
            } else {
                None
            };
            let mut class_plan: Vec<(BlockId, Ty)> = Vec::new();
            for (did, layout) in class_entries {
                let bb = self.fresh();
                arms.push((Const::Int(did), bb));
                class_plan.push((bb, layout));
            }
            self.terminate(Term::Switch { scrutinee: id, arms, default });
            if let Some(bb) = shape_bb {
                self.start(bb);
                match self.shape_spread_by_id_helper() {
                    Ok(helper) => {
                        let call = self.user_call(helper, vec![dst_op.clone(), src_op.clone()], Ty::Void, Repr::Int);
                        self.emit(StmtKind::Eval(call));
                    }
                    Err(e) => self.record(e),
                }
                self.terminate(Term::Goto(done));
            }
            for (bb, layout) in class_plan {
                self.start(bb);
                let raw = RValue::SumGet { value: src_op.clone(), ty: layout.clone(), slot: crate::ty::SumSlot::Desc };
                let raw = self.into_temp(raw, layout.clone(), Repr::F64);
                let helper = self.build_spread_layout_helper(&layout);
                let call = self.user_call(helper, vec![dst_op.clone(), raw], Ty::Void, Repr::Int);
                self.emit(StmtKind::Eval(call));
                self.terminate(Term::Goto(done));
            }
            self.start(default);
        }
        let gives = self.rt_call(
            "ts_spread_source",
            vec![src_op.clone(), Operand::Const(Const::Undef)],
            Ty::Bool,
            Repr::Int,
        );
        let gives = self.materialise(gives, Ty::Bool, Repr::Int);
        let there = self.fresh();
        self.terminate(Term::If { cond: gives, then: there, else_: done });
        self.start(there);
        let given = self.sum_get(&Ty::Unknown, &record, src_op);
        let given = self.into_temp(given, record, Repr::F64);
        let call = self.rt_call("ts_map_extend", vec![dst_op, given], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(call));
        self.terminate(Term::Goto(done));
        self.start(done);
        self.terminate(Term::Return(None));
        let body = std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int)));
        self.unwind_entry = saved_unwind_entry;
        self.swap_in(saved);
        body
    }

    fn build_spread_layout_helper(&mut self, layout: &Ty) -> String {
        let name = match layout {
            Ty::Shape(id) => format!("ts.unknown.spread.s{id}"),
            Ty::Class(c) => format!("ts.unknown.spread.c.{c}"),
            other => format!("ts.unknown.spread.{}", crate::ty::sanitise_ty(&self.a.show(other).to_string())),
        };
        if !self.lifted.insert(name.clone()) {
            return name;
        }
        let record = Ty::Dict(Arc::new(Ty::Unknown));
        let saved = self.swap_out();
        let saved_unwind_entry = std::mem::take(&mut self.unwind_entry);
        self.body = Body::new(name.clone(), (Ty::Void, Repr::Int));
        self.body.small = true;
        let dst_l = self.body.new_local(record.clone(), Repr::F64, None);
        let raw_l = self.body.new_local(layout.clone(), Repr::F64, None);
        self.body.params.extend([dst_l, raw_l]);
        let entry = self.fresh();
        self.start_entry(entry);
        let dst = Operand::Copy(Place::Local(dst_l));
        let raw = Operand::Copy(Place::Local(raw_l));
        match layout {
            Ty::Shape(id) => {
                if let Err(e) = self.layout_into_record(&dst, &raw, *id, &Ty::Unknown, self.span) {
                    self.record(e);
                }
            }
            Ty::Class(class) => {
                let fields = self.a.enumerable_fields(layout).unwrap_or_default();
                let fresh = if fields.len() >= 2 {
                    let call = self.rt_call("ts_map_is_empty", vec![dst.clone()], Ty::Bool, Repr::Int);
                    Some(self.materialise(call, Ty::Bool, Repr::Int))
                } else {
                    None
                };
                for field in fields {
                    let read = match self.named_field_value(&raw, layout, &field.name, self.span) {
                        Ok(Some(read)) => read,
                        Ok(None) => continue,
                        Err(e) => {
                            self.record(e);
                            continue;
                        }
                    };
                    let (frv, ft, fr) = read;
                    let (cv, ct, cr) = self.convert(frv, ft, fr, &Ty::Unknown, Repr::F64);
                    let cell = self.materialise(cv, ct, cr);
                    let key = Operand::Const(Const::Str(self.intern(&field.name)));
                    if self.a.attached_error_property(class, &field.name) {
                        let set = self.into_temp(
                            RValue::Binary(BinOp::Ne, cell.clone(), Operand::Const(Const::Undef)),
                            Ty::Bool,
                            Repr::Int,
                        );
                        let (store, skip) = (self.fresh(), self.fresh());
                        self.terminate(Term::If { cond: set, then: store, else_: skip });
                        self.start(store);
                        if let Some(ref fresh) = fresh {
                            self.dict_set_hint(dst.clone(), key, cell, fresh.clone());
                        } else {
                            self.dict_set(dst.clone(), key, cell);
                        }
                        self.terminate(Term::Goto(skip));
                        self.start(skip);
                    } else if let Some(ref fresh) = fresh {
                        self.dict_set_hint(dst.clone(), key, cell, fresh.clone());
                    } else {
                        self.dict_set(dst.clone(), key, cell);
                    }
                }
                if crate::infer::class_rest_slot(self.a, class).is_some()
                    && let Ok(rest) = self.class_rest_of(&raw, class)
                {
                    let has = self.into_temp(
                        RValue::Binary(BinOp::Ne, rest.clone(), Operand::Const(Const::Undef)),
                        Ty::Bool,
                        Repr::Int,
                    );
                    let (copy, skip) = (self.fresh(), self.fresh());
                    self.terminate(Term::If { cond: has, then: copy, else_: skip });
                    self.start(copy);
                    let (rv, _, _) =
                        self.convert(RValue::Use(rest), crate::infer::rest_ty(), Repr::F64, &record, Repr::F64);
                    let rest_dict = self.into_temp(rv, record, Repr::F64);
                    let ext = self.rt_call("ts_map_extend", vec![dst, rest_dict], Ty::Void, Repr::Int);
                    self.emit(StmtKind::Eval(ext));
                    self.terminate(Term::Goto(skip));
                    self.start(skip);
                }
            }
            _ => {}
        }
        self.terminate(Term::Return(None));
        let body = std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int)));
        self.unwind_entry = saved_unwind_entry;
        self.swap_in(saved);
        self.extra.push(body);
        name
    }

    /// The global object as a record of `elem`: one table a thread, whose
    /// names are made the first time each is asked for.
    pub(in crate::build) fn global_record(&mut self, elem: &Ty) -> R<Operand> {
        if elem.ll_held(Repr::F64) != "ptr" {
            return err(self.file, self.span, format!(
                "the global object read as a record of `{}` is not built: its values are held as references",
                self.a.show(elem)));
        }
        let resolver = self.global_resolver(elem)?;
        let record = Ty::Dict(Arc::new(elem.clone()));
        let rv = self.rt_call(
            "ts_global_record",
            vec![Operand::Const(Const::FnRef(resolver)), Operand::Const(Const::ValueOps(elem.clone()))],
            record.clone(),
            Repr::F64,
        );
        Ok(self.into_temp(rv, record, Repr::F64))
    }

    /// The function that makes one name of the global object as an `elem`:
    /// a namespace or a builtin's static side as the word it is, a global the
    /// program declared as what it holds, nothing for a name the object has
    /// not got, and a stop by name for one node has and this has no value of.
    fn global_resolver(&mut self, elem: &Ty) -> R<String> {
        if let Some(name) = self.global_resolvers.get(elem) { return Ok(name.clone()); }
        let name = format!("ts.global.resolve.{}", self.global_resolvers.len());
        self.global_resolvers.insert(elem.clone(), name.clone());
        let saved = self.swap_out();
        self.body = Body::new(name.clone(), (elem.clone(), Repr::F64));
        self.body.small = true;
        let receiver = self.body.new_local(Ty::Dict(Arc::new(elem.clone())), Repr::F64, None);
        let key = self.body.new_local(Ty::Str, Repr::F64, None);
        let count = self.body.new_local(Ty::Num, Repr::Int, None);
        self.body.params.extend([receiver, key, count]);
        let entry = self.fresh();
        self.start_entry(entry);
        // Every name is made as an `unknown` and narrowed to `elem`, so the
        // walk over the names is the `unknown` resolver's alone and a typed
        // one is that answer narrowed: twenty copies of the walk was 112 KB.
        if !matches!(elem.inner(), Ty::Unknown | Ty::Any) {
            let built = (|| -> R<()> {
                let every = self.global_resolver(&Ty::Unknown)?;
                let args = vec![Operand::Copy(Place::Local(receiver)), Operand::Copy(Place::Local(key)), Operand::Copy(Place::Local(count))];
                let call = self.user_call(every, args, Ty::Unknown, Repr::F64);
                let found = self.into_temp(call, Ty::Unknown, Repr::F64);
                let absent = self.into_temp(RValue::Binary(BinOp::Eq, found.clone(), Operand::Const(Const::Undef)), Ty::Bool, Repr::Int);
                let (none, some) = (self.fresh(), self.fresh());
                self.terminate(Term::If { cond: absent, then: none, else_: some });
                self.start(none);
                self.terminate(Term::Return(Some(Operand::Const(Const::Undef))));
                self.start(some);
                let held = self.narrowed_slot(RValue::Use(found), elem, Repr::F64)?;
                self.terminate(Term::Return(Some(held)));
                Ok(())
            })();
            let body = std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int)));
            self.swap_in(saved);
            built?;
            self.extra.push(body);
            return Ok(name);
        }
        let key = Operand::Copy(Place::Local(key));
        let built = (|| -> R<()> {
            let mut names: Vec<&str> = crate::api::globalthis::NODE_GLOBALS.to_vec();
            let declared: Vec<String> = self.a.ext_globals.keys().cloned().collect();
            names.extend(declared.iter().map(String::as_str));
            for global in names {
                let text = Operand::Const(Const::Str(self.intern(global)));
                let test = self.rt_call("ts_str_eq", vec![key.clone(), text], Ty::Bool, Repr::Int);
                let cond = self.into_temp(test, Ty::Bool, Repr::Int);
                let (found, next) = (self.fresh(), self.fresh());
                self.terminate(Term::If { cond, then: found, else_: next });
                self.start(found);
                let made = if let Some(g) = self.a.ext_globals.get(global).cloned() {
                    Some((RValue::Load(Place::Global(g.slot)), g.ty, g.repr))
                } else if matches!(global, "global" | "globalThis") {
                    Some(self.module_word(Dep::Builtin("globalThis")))
                } else if let Some(module) = crate::infer::global_module(global) {
                    Some(self.module_word(Dep::Builtin(module)))
                } else if let Some(surface) = crate::api::surface_name(global) {
                    Some(self.module_word(Dep::Builtin(surface)))
                } else if let Some(member) = ["", "globalThis"].iter()
                    .filter_map(|surface| crate::api::find(surface, global))
                    .find(|m| m.has_value() && crate::api::typed::value(self.a, m).is_some())
                {
                    // A global function, the closure its name reads as.
                    Some(self.api_as_value(member, self.span)?)
                } else if matches!(global, "NaN" | "Infinity") {
                    let n = if global == "NaN" { f64::NAN } else { f64::INFINITY };
                    Some((RValue::Use(Operand::Const(Const::F64(n.to_bits()))), Ty::Num, Repr::F64))
                } else {
                    None
                };
                match made {
                    _ if global == "undefined" => {
                        self.terminate(Term::Return(Some(Operand::Const(Const::Undef))));
                    }
                    Some((rv, ty, repr)) => {
                        let (rv, ut, ur) = self.convert(rv, ty, repr, &Ty::Unknown, Repr::F64);
                        let boxed = self.materialise(rv, ut, ur);
                        let held = if matches!(elem.inner(), Ty::Unknown | Ty::Any) {
                            boxed
                        } else {
                            self.narrowed_slot(RValue::Use(boxed), elem, Repr::F64)?
                        };
                        self.terminate(Term::Return(Some(held)));
                    }
                    None => {
                        let refuse = self.rt_call("ts_unknown_opaque", vec![], Ty::Void, Repr::Int);
                        self.emit(StmtKind::Eval(refuse));
                        self.terminate(Term::Unreachable);
                    }
                }
                self.start(next);
            }
            self.terminate(Term::Return(Some(Operand::Const(Const::Undef))));
            Ok(())
        })();
        let body = std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int)));
        self.swap_in(saved);
        built?;
        self.extra.push(body);
        Ok(name)
    }

    /// One value of a record that came out of an `unknown`, as an `unknown`.
    ///
    /// Asked of the record, because the tag it came under says a record and
    /// nothing about its slots: one of another value type was handed the
    /// function that reads a slot of its own as a tagged word on its way in,
    /// and one of `unknown`s answers the slot itself.
    pub(in crate::build) fn record_value(&mut self, record: Operand, key: Operand) -> RValue {
        self.rt_call("ts_map_property_get", vec![record, key, Operand::Const(Const::Int(1))], Ty::Unknown, Repr::F64)
    }

    /// An object layout out of an `unknown`: the layout itself where that is
    /// what went in, and a record's keys read into its fields otherwise.
    ///
    /// One function a layout, emitted once, and not the walk written out where
    /// it is asked for: a layout may name itself, and
    /// `interface Tree { kids: Tree[] }` written out in place never ends.
    fn unknown_shape_as(&mut self, value: &Operand, shape: u32) -> R<Operand> {
        let want = self.a.shape_ty(shape);
        let reader = self.layout_reader(shape, false)?;
        let call = self.user_call(reader, vec![value.clone()], want.clone(), Repr::F64);
        Ok(self.into_temp(call, want, Repr::F64))
    }

    /// The function that builds one layout, out of an `unknown` or out of the
    /// document `JSON.parse` is reading. The name goes in the table before the
    /// body is written, which is what lets the body call itself.
    pub(in crate::build) fn layout_reader(&mut self, shape: u32, document: bool) -> R<String> {
        if let Some(name) = self.layout_readers.get(&(shape, document)) { return Ok(name.clone()); }
        let name = format!("ts.{}.layout.{}", if document { "json" } else { "unknown" }, self.layout_readers.len());
        self.layout_readers.insert((shape, document), name.clone());
        if self.defer_witnesses {
            self.defer_helper(crate::build::DeferredHelper::LayoutReader {
                name: name.clone(),
                shape,
                document,
            });
            return Ok(name);
        }
        match self.build_layout_reader_body(&name, shape, document) {
            Ok(body) => {
                self.extra.push(body);
                Ok(name)
            }
            Err(e) => {
                self.layout_readers.remove(&(shape, document));
                Err(e)
            }
        }
    }

    pub(in crate::build) fn build_layout_reader_body(&mut self, name: &str, shape: u32, document: bool) -> R<Body> {
        let want = self.a.shape_ty(shape);
        let saved = self.swap_out();
        self.body = Body::new(name.to_string(), (want.clone(), Repr::F64));
        self.body.small = !document;
        let input = self.body.new_local(if document { Ty::Undef } else { Ty::Unknown }, Repr::F64, None);
        self.body.params.push(input);
        let entry = self.fresh();
        self.start_entry(entry);
        let input = Operand::Copy(Place::Local(input));
        let built = if document { self.json_read_layout(&input, shape) } else { self.unknown_shape_read(&input, shape, &want) };
        if !document {
            let compact_shape = self
                .a
                .shapes
                .get(shape as usize)
                .is_some_and(|sh| !sh.fields.is_empty() && sh.fields.len() <= 4);
            self.body.small = !(compact_shape && self.body.blocks.len() <= 128);
        }
        let body = std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int)));
        self.swap_in(saved);
        built?;
        Ok(body)
    }

    fn unwrap_ifaces_helper(&mut self) -> R<String> {
        if let Some(name) = &self.unwrap_ifaces_helper {
            return Ok(name.clone());
        }
        let name = "ts.unknown.unwrap_ifaces".to_string();
        self.unwrap_ifaces_helper = Some(name.clone());
        if self.defer_witnesses {
            self.defer_helper(crate::build::DeferredHelper::UnwrapIfaces { name: name.clone() });
            return Ok(name);
        }
        match self.build_unwrap_ifaces_body(&name) {
            Ok(body) => {
                self.extra.push(body);
                Ok(name)
            }
            Err(e) => {
                self.unwrap_ifaces_helper = None;
                Err(e)
            }
        }
    }

    pub(in crate::build) fn build_unwrap_ifaces_body(&mut self, name: &str) -> R<Body> {
        let saved = self.swap_out();
        let saved_unwind_entry = std::mem::take(&mut self.unwind_entry);
        self.body = Body::new(name.to_string(), (Ty::Unknown, Repr::F64));
        self.body.small = true;
        let input = self.body.new_local(Ty::Unknown, Repr::F64, None);
        self.body.params.push(input);
        let entry = self.fresh();
        self.start_entry(entry);
        let built = (|| -> R<()> {
            let has_any_iface = self
                .all_described_ids()
                .any(|(_, t)| self.desc_allowed(t) && matches!(t, Ty::Iface(_)));
            if has_any_iface {
                let cur_local = self.temp(Ty::Unknown, Repr::F64);
                self.emit(StmtKind::Assign(
                    Place::Local(cur_local),
                    RValue::Use(Operand::Copy(Place::Local(input))),
                ));
                let cur = Operand::Copy(Place::Local(cur_local));
                let entry_loop = self.fresh();
                self.terminate(Term::Goto(entry_loop));
                self.start(entry_loop);
                self.desc_switch(
                    &cur,
                    Some(&Ty::Unknown),
                    entry_loop,
                    |_, t| matches!(t, Ty::Iface(_)),
                    |b, raw, ty| {
                        if let Ty::Iface(v) = ty {
                            b.erase_view(*v);
                        }
                        let erased = b.rt_call("ts_iface_value", vec![raw], Ty::Unknown, Repr::F64);
                        let next = b.into_temp(erased, Ty::Unknown, Repr::F64);
                        b.emit(StmtKind::Assign(Place::Local(cur_local), RValue::Use(next)));
                        Ok(())
                    },
                )?;
                self.terminate(Term::Return(Some(cur)));
            } else {
                self.terminate(Term::Return(Some(Operand::Copy(Place::Local(input)))));
            }
            Ok(())
        })();
        let body = std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int)));
        self.unwind_entry = saved_unwind_entry;
        self.swap_in(saved);
        built?;
        Ok(body)
    }

    /// Whether a boxed `Ty::Shape(other)` can be read directly field-by-field
    /// through `described_member_read` without losing getters, widened fields,
    /// or rest entries.
    fn can_direct_shape_read(&self, other: u32, target: u32) -> bool {
        let Some(other_sh) = self.a.shapes.get(other as usize) else {
            return false;
        };
        let Some(target_sh) = self.a.shapes.get(target as usize) else {
            return false;
        };
        let ty = Ty::Shape(other);
        // `ts.desc.rest_get` only visits open layouts present in
        // `cached_described_ids` whose own descriptor carries a rest slot.
        if self.may_hold_rest(other)
            && (!self.cached_described_index.contains_key(&ty)
                || crate::infer::shape_rest_slot(self.a, other).is_none())
        {
            return false;
        }
        let cached = self.described_ids_slice();
        target_sh.fields.iter().all(|f| {
            if other_sh.accessor(true, &f.name).is_some() {
                return false;
            }
            if let Some(wider) = self.a.widened.get(&other)
                && wider.iter().any(|&w| {
                    self.a.shapes.get(w as usize).is_some_and(|wsh| {
                        wsh.accessor(true, &f.name).is_some()
                            || (wsh.field(&f.name).is_some() && other_sh.field(&f.name).is_none())
                    })
                })
            {
                return false;
            }
            !self.described_holds(&ty, &f.name)
                || cached.iter().any(|t| self.described_holds(t, &f.name))
        })
    }

    /// Whether a boxed `by_record` class can be read directly field-by-field
    /// through `described_member_read`.
    fn can_direct_class_read(&self, class: &str, target: u32) -> bool {
        let Some(target_sh) = self.a.shapes.get(target as usize) else {
            return false;
        };
        let ty = Ty::Class(class.to_string());
        if crate::infer::class_rest_slot(self.a, class).is_some()
            && !self.cached_described_index.contains_key(&ty)
        {
            return false;
        }
        let cached = self.described_ids_slice();
        target_sh.fields.iter().all(|f| {
            !self.described_holds(&ty, &f.name)
                || cached.iter().any(|t| self.described_holds(t, &f.name))
        })
    }

    /// Whether a field of type `(src, src_repr)` can be directly converted and
    /// copied into a target field of type `(dst, dst_repr)` without runtime
    /// narrowing or recursive shape reconstruction.
    fn direct_shape_field_ok(&self, src: &Ty, src_repr: Repr, dst: &Ty, dst_repr: Repr) -> bool {
        if matches!(src, Ty::Never | Ty::Void | Ty::Error)
            || matches!(dst, Ty::Never | Ty::Void | Ty::Error)
        {
            return false;
        }
        if src.is_num() && dst.is_num() && src_repr == Repr::F64 && dst_repr == Repr::Int {
            return false;
        }
        if matches!(dst.inner(), Ty::Unknown | Ty::Any) {
            return self.can_widen_to_unknown(src);
        }
        if matches!(src.inner(), Ty::Unknown | Ty::Any | Ty::Sum(_)) {
            return src == dst;
        }
        if src == dst {
            return true;
        }
        if src.is_num() && !src.is_opt() && *dst == Ty::Num {
            return true;
        }
        if matches!(src, Ty::StrLit(_) | Ty::StrSet(_)) && *dst == Ty::Str {
            return true;
        }
        if matches!(src, Ty::BoolLit(_)) && *dst == Ty::Bool {
            return true;
        }
        !matches!(src.inner(), Ty::Fn(_) | Ty::Tuple(_))
            && !matches!(dst.inner(), Ty::Awaitable(_) | Ty::OpenTuple(_) | Ty::ArrayMin(..))
            && src.assignable_to(dst)
    }

    /// Whether a closed boxed `Ty::Shape(src)` can be directly copied into
    /// `Ty::Shape(dst)` via `Place::Field` loads and `RValue::Object`, skipping
    /// `TsMap` round-tripping and `described_member_read`.
    fn can_direct_copy_shape(
        &self,
        src: u32,
        dst: u32,
        dst_keeps_rest: bool,
        dst_has_log: bool,
    ) -> bool {
        let (Some(src_sh), Some(dst_sh)) =
            (self.a.shapes.get(src as usize), self.a.shapes.get(dst as usize))
        else {
            return false;
        };
        if src_sh.iface
            || self.may_hold_rest(src)
            || self.a.widened.get(&src).is_some_and(|w| !w.is_empty())
        {
            return false;
        }
        if dst_keeps_rest
            && (src_sh.null_proto || src_sh.fields.iter().any(|sf| dst_sh.field(&sf.name).is_none()))
        {
            return false;
        }
        if dst_has_log
            && dst_sh.fields.len() > 1
            && (src_sh.key_conflict
                || crate::infer::shape_log(self.a, src).is_some()
                || crate::infer::shape_order_slot(self.a, src).is_some())
        {
            return false;
        }
        if !dst_sh.fields.is_empty()
            && !dst_sh.fields.iter().any(|df| src_sh.field(&df.name).is_some())
        {
            return false;
        }
        dst_sh.fields.iter().all(|df| {
            if src_sh.accessor(true, &df.name).is_some() {
                return false;
            }
            match src_sh.field(&df.name) {
                Some((_, sf)) => {
                    !sf.may_be_absent()
                        && self.direct_shape_field_ok(&sf.ty, sf.repr, &df.ty, df.repr)
                }
                None => df.may_be_absent(),
            }
        })
    }

    fn unknown_shape_read(&mut self, value: &Operand, shape: u32, want: &Ty) -> R<()> {
        // Test for a direct `Record` (`TsMap`, tag `TSI_UNK_REC`) BEFORE
        // unwrapping interface views: only tag `TSI_UNK_DESC` can hold a view,
        // so direct records bypass `ts.unknown.unwrap_ifaces` and its extra
        // owned `unknown` dup/drop completely.
        let slots = Ty::Dict(Arc::new(Ty::Unknown));
        let record_in = self.temp(slots.clone(), Repr::F64);
        let from_record = self.fresh();
        let (record, boxed) = (self.fresh(), self.fresh());
        let Some(is_record) = self.narrow_test(value, &Ty::Unknown, &slots) else {
            return err(self.file, self.span, "this program's `unknown` has no record to read an object out of");
        };
        self.terminate(Term::If { cond: is_record, then: record, else_: boxed });
        self.start(record);
        let source = self.sum_get(&Ty::Unknown, &slots, value.clone());
        self.emit(StmtKind::Assign(Place::Local(record_in), source));
        self.terminate(Term::Goto(from_record));
        self.start(boxed);
        let has_ifaces = self
            .all_described_ids()
            .any(|(_, t)| self.desc_allowed(t) && matches!(t, Ty::Iface(_)) && t != want);
        let cur = if has_ifaces {
            let helper = self.unwrap_ifaces_helper()?;
            if matches!(want.inner(), Ty::Iface(_)) {
                let cur_local = self.temp(Ty::Unknown, Repr::F64);
                let tag = self.desc_tag(&Ty::Unknown);
                let is_want = self.into_temp(
                    RValue::DescIs {
                        value: value.clone(),
                        ask: crate::mir::DescAsk::Exact(want.inner().clone()),
                        tag,
                    },
                    Ty::Bool,
                    Repr::Int,
                );
                let (keep, unwrap, done) = (self.fresh(), self.fresh(), self.fresh());
                self.terminate(Term::If { cond: is_want, then: keep, else_: unwrap });
                self.start(keep);
                self.emit(StmtKind::Assign(Place::Local(cur_local), RValue::Use(value.clone())));
                self.terminate(Term::Goto(done));
                self.start(unwrap);
                let unwrapped = self.user_call(helper, vec![value.clone()], Ty::Unknown, Repr::F64);
                self.emit(StmtKind::Assign(Place::Local(cur_local), unwrapped));
                self.terminate(Term::Goto(done));
                self.start(done);
                Operand::Copy(Place::Local(cur_local))
            } else {
                let unwrapped = self.user_call(helper, vec![value.clone()], Ty::Unknown, Repr::F64);
                self.into_temp(unwrapped, Ty::Unknown, Repr::F64)
            }
        } else {
            value.clone()
        };
        if has_ifaces
            && let Some(is_unwrapped_record) = self.narrow_test(&cur, &Ty::Unknown, &slots)
        {
            let (unwrapped_rec, not_rec) = (self.fresh(), self.fresh());
            self.terminate(Term::If { cond: is_unwrapped_record, then: unwrapped_rec, else_: not_rec });
            self.start(unwrapped_rec);
            let source = self.sum_get(&Ty::Unknown, &slots, cur.clone());
            self.emit(StmtKind::Assign(Place::Local(record_in), source));
            self.terminate(Term::Goto(from_record));
            self.start(not_rec);
        }
        // The layout itself, or one laid out the same, is handed back as it
        // went in.
        if let Some(exact) = self.narrow_test(&cur, &Ty::Unknown, want) {
            let (same, other) = (self.fresh(), self.fresh());
            self.terminate(Term::If { cond: exact, then: same, else_: other });
            self.start(same);
            let (rv, got, repr) = self.convert_unguarded(RValue::Use(cur.clone()), Ty::Unknown, Repr::F64, want, Repr::F64);
            let held = self.materialise(rv, got, repr);
            self.terminate(Term::Return(Some(held)));
            self.start(other);
        }
        // When the target layout needs no `rest` and either keeps no key-order
        // log or has at most 1 field (where key order is uniquely `[0]` if
        // present else `[]`), boxed shapes and `by_record` classes can be read
        // straight off the described box via `described_member_read` in one
        // shared block instead of allocating a throwaway `TsMap`. Closed source
        // shapes whose fields copy directly into a small target layout skip even
        // `described_member_read` (and `TsMap` round-tripping when the target
        // keeps a key-order log or rest slot) via direct `Place::Field` loads.
        let dst_sh = self.a.shapes.get(shape as usize).cloned();
        let dst_keeps_rest = crate::infer::shape_rest_slot(self.a, shape).is_some();
        let dst_has_log = crate::infer::shape_log(self.a, shape).is_some();
        let direct_desc_ok = !dst_keeps_rest
            && (!dst_has_log || dst_sh.as_ref().is_some_and(|sh| sh.fields.len() <= 1));
        let direct_dst_ok = dst_sh.as_ref().is_some_and(|sh| {
            !sh.iface
                && sh.fields.len() <= 8
                && sh.index_value.is_none()
                && (crate::infer::shape_order_slot(self.a, shape).is_none() || sh.fields.len() <= 1)
        });
        const MAX_DIRECT_SHAPE_ARMS: usize = 8;
        const MAX_DIRECT_CLASS_ARMS: usize = 16;
        let functions = self
            .all_described_ids()
            .any(|(_, t)| self.desc_allowed(t) && matches!(t, Ty::Fn(_)))
            && self.all_described_ids().all(|(_, t)| {
                !self.desc_allowed(t)
                    || crate::ty::type_of_name(t) != "function"
                    || matches!(t, Ty::Fn(_))
            });
        let by_record = |b: &Self, t: &Ty| {
            matches!(t, Ty::Class(c) if crate::infer::Infer::native_of(b.a, c).is_none() && b.reads_by_record(c, shape))
        };
        let can_subsume = |base: &str, c: &str| -> bool {
            if base == c {
                return true;
            }
            if !self.a.descends(c, base) {
                return false;
            }
            if crate::infer::class_rest_slot(self.a, base).is_some()
                || crate::infer::class_rest_slot(self.a, c).is_some()
                || self.a.classes.get(base).is_some_and(|bi| bi.instance_proto.is_some())
                || self.a.classes.get(c).is_some_and(|ci| ci.instance_proto.is_some())
            {
                return false;
            }
            let Some(sh) = dst_sh.as_ref() else { return false };
            let (Some(bi), Some(ci)) = (self.a.classes.get(base), self.a.classes.get(c)) else {
                return false;
            };
            let base_ty = Ty::Class(base.to_string());
            let c_ty = Ty::Class(c.to_string());
            sh.fields.iter().all(|f| {
                let b_proto = self.a.proto_slot(base, &f.name).map(|(owner, _)| owner);
                let c_proto = self.a.proto_slot(c, &f.name).map(|(owner, _)| owner);
                if b_proto != c_proto {
                    return false;
                }
                if ci.field(&f.name).is_some() && bi.field(&f.name).is_none() {
                    return false;
                }
                if ci.getters.contains_key(&f.name) && !bi.getters.contains_key(&f.name) {
                    return false;
                }
                if self.a.bound_method(&c_ty, &f.name).is_some()
                    && self.a.bound_method(&base_ty, &f.name).is_none()
                {
                    return false;
                }
                true
            })
        };
        let mut from: Vec<Ty> = Vec::new();
        for (_, t) in self.all_described_ids() {
            if !self.desc_allowed(t) {
                continue;
            }
            if !(matches!(t, Ty::Class(_)) || (matches!(t, Ty::Fn(_)) && !functions)) || by_record(self, t) {
                continue;
            }
            if !self.reads_into(t, shape) || !self.discriminants_agree(t, &Ty::Shape(shape)) {
                continue;
            }
            if let Ty::Class(c) = t
                && from.iter().any(|prev| matches!(prev, Ty::Class(base) if can_subsume(base, c)))
            {
                continue;
            }
            from.push(t.clone());
        }
        let class_depth = |t: &Ty| -> usize {
            let Ty::Class(c) = t else { return 0 };
            let mut n = 0;
            let mut at = self.a.classes.get(c).and_then(|ci| ci.base.as_deref());
            while let Some(base) = at {
                n += 1;
                at = self.a.classes.get(base).and_then(|ci| ci.base.as_deref());
            }
            n
        };
        from.sort_by_key(|t| std::cmp::Reverse(class_depth(t)));
        let from_has_ancestor = |c: &str| {
            from.iter()
                .any(|f| matches!(f, Ty::Class(base) if can_subsume(base, c)))
        };
        let mut widened_shape_ids: Vec<i64> = Vec::new();
        let mut direct_shape_arms: Vec<(i64, u32)> = Vec::new();
        let mut direct_class_arms: Vec<(i64, String)> = Vec::new();
        let mut from_desc_ids: Vec<i64> = Vec::new();
        let mut fallback_shapes = false;
        let mut fallback_records = false;
        for (did, ty) in self.all_described_ids() {
            if !self.desc_allowed(ty) {
                continue;
            }
            match ty {
                Ty::Shape(i) if *i != shape && !self.a.same_shape_layout(*i, shape) => {
                    if self.a.widened.get(&shape).is_some_and(|w| w.contains(i)) {
                        widened_shape_ids.push(did);
                    } else if direct_dst_ok
                        && direct_shape_arms.len() < MAX_DIRECT_SHAPE_ARMS
                        && self.can_direct_copy_shape(*i, shape, dst_keeps_rest, dst_has_log)
                    {
                        direct_shape_arms.push((did, *i));
                    } else if direct_desc_ok && self.can_direct_shape_read(*i, shape) {
                        from_desc_ids.push(did);
                    } else {
                        fallback_shapes = true;
                    }
                }
                Ty::Class(c)
                    if by_record(self, ty)
                        && self.reads_into(ty, shape)
                        && self.discriminants_agree(ty, &Ty::Shape(shape))
                        && !from_has_ancestor(c) =>
                {
                    if direct_desc_ok && self.can_direct_class_read(c, shape) {
                        from_desc_ids.push(did);
                    } else if direct_desc_ok && direct_class_arms.len() < MAX_DIRECT_CLASS_ARMS {
                        direct_class_arms.push((did, c.clone()));
                    } else {
                        fallback_records = true;
                    }
                }
                _ => {}
            }
        }
        let widened_bb = (!widened_shape_ids.is_empty()).then(|| self.fresh());
        let from_desc_bb = (!from_desc_ids.is_empty()).then(|| self.fresh());
        let mut direct_shape_plan: Vec<(u32, BlockId)> = Vec::new();
        let mut direct_class_plan: Vec<(String, BlockId)> = Vec::new();
        if widened_bb.is_some()
            || !direct_shape_arms.is_empty()
            || !direct_class_arms.is_empty()
            || from_desc_bb.is_some()
        {
            let tag = self.into_temp(RValue::SumTag(cur.clone()), Ty::Num, Repr::Int);
            let boxed_tag = Operand::Const(Const::Int(i64::from(self.desc_tag(&Ty::Unknown))));
            let is_desc = self.into_temp(RValue::Binary(BinOp::Eq, tag, boxed_tag), Ty::Bool, Repr::Int);
            let non_null = self.into_temp(
                RValue::Binary(BinOp::Ne, cur.clone(), Operand::Const(Const::Null)),
                Ty::Bool,
                Repr::Int,
            );
            let non_undef = self.into_temp(
                RValue::Binary(BinOp::Ne, cur.clone(), Operand::Const(Const::Undef)),
                Ty::Bool,
                Repr::Int,
            );
            let present = self.into_temp(RValue::Binary(BinOp::BitAnd, non_null, non_undef), Ty::Bool, Repr::Int);
            let both = self.into_temp(RValue::Binary(BinOp::BitAnd, is_desc, present), Ty::Bool, Repr::Int);
            let (read_desc, after_desc) = (self.fresh(), self.fresh());
            self.terminate(Term::If { cond: both, then: read_desc, else_: after_desc });
            self.start(read_desc);
            let id = self.into_temp(RValue::DescId(cur.clone()), Ty::Num, Repr::Int);
            let mut arms: Vec<(Const, BlockId)> = Vec::with_capacity(
                widened_shape_ids.len()
                    + direct_shape_arms.len()
                    + direct_class_arms.len()
                    + from_desc_ids.len(),
            );
            if let Some(bb) = widened_bb {
                for did in widened_shape_ids {
                    arms.push((Const::Int(did), bb));
                }
            }
            for (did, src) in direct_shape_arms {
                let bb = self.fresh();
                arms.push((Const::Int(did), bb));
                direct_shape_plan.push((src, bb));
            }
            for (did, cls) in direct_class_arms {
                let bb = self.fresh();
                arms.push((Const::Int(did), bb));
                direct_class_plan.push((cls, bb));
            }
            if let Some(from_desc) = from_desc_bb {
                for did in from_desc_ids {
                    arms.push((Const::Int(did), from_desc));
                }
            }
            self.terminate(Term::Switch { scrutinee: id, arms, default: after_desc });
            self.start(after_desc);
        }
        // An object of another type that has the fields, a class instance
        // or a wider layout, read into this one through the record of its
        // fields: the record reader above is this layout's one reader, where a
        // reader for each pair of types was thousands of functions in a
        // program that boxes a few hundred.
        if fallback_shapes {
            let fields = self.boxed_layout_fields(&cur);
            let given = self.into_temp(RValue::Binary(BinOp::Ne, fields.clone(), Operand::Const(Const::Undef)), Ty::Bool, Repr::Int);
            let (found, next) = (self.fresh(), self.fresh());
            self.terminate(Term::If { cond: given, then: found, else_: next });
            self.start(found);
            let (rv, _, _) = self.convert(RValue::Use(fields), crate::infer::rest_ty(), Repr::F64, &slots, Repr::F64);
            self.emit(StmtKind::Assign(Place::Local(record_in), rv));
            self.terminate(Term::Goto(from_record));
            self.start(next);
        }
        // A function, whatever its signature: every one is a closure whose
        // properties the runtime reads by name, so the layout's names are read
        // off it into the record its reader takes, where a reader for each
        // boxed signature was sixty arms in each of upm's layout readers.
        if functions {
            let tag = self.desc_tag(&Ty::Unknown);
            let is = self.into_temp(RValue::DescIs { value: cur.clone(), ask: crate::mir::DescAsk::Word("function"), tag }, Ty::Bool, Repr::Int);
            let (found, next) = (self.fresh(), self.fresh());
            self.terminate(Term::If { cond: is, then: found, else_: next });
            self.start(found);
            let any = Ty::Fn(Arc::new(crate::ty::FnTy::any_fn()));
            let raw = RValue::SumGet { value: cur.clone(), ty: any.clone(), slot: crate::ty::SumSlot::Desc };
            let function = self.into_temp(raw, any, Repr::F64);
            let names = self.layout_names(shape);
            self.fn_meta_used = true;
            let read = self.rt_call("ts_function_props_record", vec![function, names], slots.clone(), Repr::F64);
            self.emit(StmtKind::Assign(Place::Local(record_in), read));
            self.terminate(Term::Goto(from_record));
            self.start(next);
        }
        // An instance whose layout here names one of its methods or getters,
        // each read by name. Views were unwrapped to their underlying receiver
        // by the `ts_iface_value` loop above.
        let tag = self.desc_tag(&Ty::Unknown);
        for candidate in from {
            let ask = match &candidate {
                Ty::Class(c) => crate::mir::DescAsk::Class(c.clone()),
                other => crate::mir::DescAsk::Exact(other.clone()),
            };
            let is = self.into_temp(RValue::DescIs { value: cur.clone(), ask, tag }, Ty::Bool, Repr::Int);
            let (yes, next) = (self.fresh(), self.fresh());
            self.terminate(Term::If { cond: is, then: yes, else_: next });
            self.start(yes);
            let raw = RValue::SumGet { value: cur.clone(), ty: candidate.clone(), slot: crate::ty::SumSlot::Desc };
            let object = self.into_temp(raw, candidate.clone(), Repr::F64);
            let built = self.object_shape(&object, &candidate, shape)?;
            self.terminate(Term::Return(Some(built)));
            self.start(next);
        }
        // Every other instance, through the record of its fields. Asked after
        // the ones read by name, which `instance_props` would also open.
        if fallback_records {
            let fields = self.boxed_instance_props(&cur);
            let given = self.into_temp(RValue::Binary(BinOp::Ne, fields.clone(), Operand::Const(Const::Undef)), Ty::Bool, Repr::Int);
            let (found, next) = (self.fresh(), self.fresh());
            self.terminate(Term::If { cond: given, then: found, else_: next });
            self.start(found);
            let (rv, _, _) = self.convert(RValue::Use(fields), crate::infer::rest_ty(), Repr::F64, &slots, Repr::F64);
            self.emit(StmtKind::Assign(Place::Local(record_in), rv));
            self.terminate(Term::Goto(from_record));
            self.start(next);
        }
        let refuse = self.rt_call("ts_unknown_cast", vec![], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(refuse));
        self.terminate(Term::Unreachable);
        if let Some(bb) = widened_bb {
            self.start(bb);
            let (rv, got, repr) = self.convert_unguarded(RValue::Use(cur.clone()), Ty::Unknown, Repr::F64, want, Repr::F64);
            let held = self.materialise(rv, got, repr);
            self.terminate(Term::Return(Some(held)));
        }
        if let Some(dst_sh) = dst_sh.as_ref() {
            for (src, arm_bb) in direct_shape_plan {
                self.start(arm_bb);
                let src_ty = Ty::Shape(src);
                let src_sh = self.a.shapes[src as usize].clone();
                let raw = RValue::SumGet {
                    value: cur.clone(),
                    ty: src_ty.clone(),
                    slot: crate::ty::SumSlot::Desc,
                };
                let src_obj = self.into_temp(raw, src_ty, Repr::F64);
                let src_base = src_obj.local().expect("materialised shape");
                let mut fields = Vec::with_capacity(dst_sh.fields.len());
                let mut present = crate::mir::Presence::default();
                for (dst_idx, df) in dst_sh.fields.iter().enumerate() {
                    if let Some((src_idx, sf)) = src_sh.field(&df.name) {
                        let load = RValue::Load(Place::Field {
                            base: src_base,
                            index: src_idx as u32,
                            owner: FieldOwner::Shape(src),
                        });
                        let (rv, t, r) = self.convert(load, sf.ty.clone(), sf.repr, &df.ty, df.repr);
                        let val = self.materialise(rv, t, r);
                        fields.push(val);
                        present.set(dst_idx);
                    } else {
                        fields.push(zero_of(&df.ty, df.repr));
                    }
                }
                if dst_has_log {
                    let steps: Vec<crate::mir::LogStep> = crate::build::json_key_order(&src_sh)
                        .into_iter()
                        .filter_map(|name| {
                            dst_sh
                                .fields
                                .iter()
                                .position(|df| df.name == name)
                                .map(|i| crate::mir::LogStep::Key(i as u32))
                        })
                        .collect();
                    present.log = Some(steps);
                }
                let made = RValue::Object {
                    shape,
                    fields,
                    present,
                    spread: Vec::new(),
                    on_stack: false,
                };
                let built = self.into_temp(made, want.clone(), Repr::F64);
                self.terminate(Term::Return(Some(built)));
            }
        }
        for (cls, arm_bb) in direct_class_plan {
            self.start(arm_bb);
            let cty = Ty::Class(cls.clone());
            let raw = RValue::SumGet {
                value: cur.clone(),
                ty: cty.clone(),
                slot: crate::ty::SumSlot::Desc,
            };
            let object = self.into_temp(raw, cty.clone(), Repr::F64);
            let has_rest = crate::infer::class_rest_slot(self.a, &cls).is_some();
            let built = self.shape_from(shape, None, |b, field| {
                if !field.name.starts_with('#')
                    && let Some((rv, t, r)) = b.named_field_value(&object, &cty, &field.name, Span::default())?
                {
                    let (urv, ut, ur) = b.convert(rv, t, r, &Ty::Unknown, Repr::F64);
                    return Ok((b.materialise(urv, ut, ur), Ty::Unknown, Repr::F64));
                }
                if has_rest {
                    let key = Operand::Const(Const::Str(b.intern(&field.name)));
                    let got = b.class_rest_get(&object, &cls, key)?;
                    return Ok((got, Ty::Unknown, Repr::F64));
                }
                Ok((Operand::Const(Const::Undef), Ty::Undef, Repr::F64))
            })?;
            self.terminate(Term::Return(Some(built)));
        }
        if let Some(from_desc) = from_desc_bb {
            self.start(from_desc);
            let built = self.shape_from(shape, None, |b, field| {
                let (rv, t, r) = b.described_member_read(
                    &cur,
                    &Ty::Described,
                    &field.name,
                    NodeId::from_usize(0),
                    Span::default(),
                    crate::build::member::DescribedMiss::Undefined,
                )?;
                Ok((b.materialise(rv, t, r), Ty::Unknown, Repr::F64))
            })?;
            self.terminate(Term::Return(Some(built)));
        }
        // One record reader shared by all paths that go through a record
        // instead of emitting a full copy of `record_shape` on each arm.
        self.start(from_record);
        let built = self.record_shape(&Operand::Copy(Place::Local(record_in)), shape)?;
        self.terminate(Term::Return(Some(built)));
        Ok(())
    }

    /// An `unknown` read at a union told apart by a discriminant.
    ///
    /// One function a union, for the reason a layout has one: a union may
    /// hold itself.
    fn unknown_union_as(&mut self, value: &Operand, union: u32) -> R<Operand> {
        let want = Ty::Union(union);
        let reader = self.union_reader(union)?;
        let call = self.user_call(reader, vec![value.clone()], want.clone(), Repr::F64);
        Ok(self.into_temp(call, want, Repr::F64))
    }

    fn union_reader(&mut self, union: u32) -> R<String> {
        if let Some(name) = self.union_readers.get(&union) { return Ok(name.clone()); }
        let name = format!("ts.unknown.union.{}", self.union_readers.len());
        self.union_readers.insert(union, name.clone());
        if self.defer_witnesses {
            self.defer_helper(crate::build::DeferredHelper::UnionReader {
                name: name.clone(),
                union_id: union,
            });
            return Ok(name);
        }
        match self.build_union_reader_body(&name, union) {
            Ok(body) => {
                self.extra.push(body);
                Ok(name)
            }
            Err(e) => {
                self.union_readers.remove(&union);
                Err(e)
            }
        }
    }

    pub(in crate::build) fn build_union_reader_body(&mut self, name: &str, union_id: u32) -> R<Body> {
        let saved = self.swap_out();
        self.body = Body::new(name.to_string(), (Ty::Union(union_id), Repr::F64));
        self.body.small = true;
        let input = self.body.new_local(Ty::Unknown, Repr::F64, None);
        self.body.params.push(input);
        let entry = self.fresh();
        self.start_entry(entry);
        let built = self.unknown_union_read(&Operand::Copy(Place::Local(input)), union_id);
        let body = std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int)));
        self.swap_in(saved);
        built?;
        Ok(body)
    }

    /// The union and each of its members are handed back as they went in, a
    /// member being the union's own value already. Anything else is an object
    /// that says which member it is the way the program itself would ask:
    /// the discriminant is read out of it, a record's by its key and another
    /// layout's by its field, and the member that names is built out of it
    /// field by field. Built rather than handed over even where the two are
    /// laid out alike, because which member a value is, is the number in its
    /// header. An object with no such property, or one no member names, stops
    /// the program on the terms `x as T` does.
    fn unknown_union_read(&mut self, value: &Operand, union: u32) -> R<()> {
        let want = Ty::Union(union);
        let info = self.a.unions[union as usize].clone();
        let miss = self.fresh();
        if let Some(is) = self.narrow_test(value, &Ty::Unknown, &want) {
            let (yes, next) = (self.fresh(), self.fresh());
            self.terminate(Term::If { cond: is, then: yes, else_: next });
            self.start(yes);
            let (rv, got, repr) = self.convert_unguarded(RValue::Use(value.clone()), Ty::Unknown, Repr::F64, &want, Repr::F64);
            let held = self.materialise(rv, got, repr);
            self.terminate(Term::Return(Some(held)));
            self.start(next);
        }
        let members: Vec<Ty> = info
            .members
            .iter()
            .filter_map(|(_, owner)| match owner {
                FieldOwner::Shape(i) if !self.a.shapes[*i as usize].iface => Some(Ty::Shape(*i)),
                FieldOwner::Class(c) => Some(Ty::Class(c.clone())),
                _ => None,
            })
            .collect();
        // Another union told apart by a discriminant, which a value narrowed
        // where it was declared is: each of its members is one of this
        // union's, and goes over as it is, or is the object of another type
        // the literal it is told apart by names a member for.
        let narrower: Vec<u32> = self
            .a
            .described
            .iter()
            .filter(|t| self.desc_allowed(t))
            .filter_map(|t| match t {
                Ty::Union(other) if *other != union => Some(*other),
                _ => None,
            })
            .collect();
        for other in narrower {
            let from = Ty::Union(other);
            let Some(is) = self.narrow_test(value, &Ty::Unknown, &from) else { continue };
            let (yes, next) = (self.fresh(), self.fresh());
            self.terminate(Term::If { cond: is, then: yes, else_: next });
            self.start(yes);
            let (rv, got, repr) = self.convert_unguarded(RValue::Use(value.clone()), Ty::Unknown, Repr::F64, &from, Repr::F64);
            let held = self.materialise(rv, got, repr);
            let source = self.a.unions[other as usize].clone();
            let (rv, got, repr) = self.dispatch_members(held, &from, want.clone(), Repr::F64, Span::default(), |b, object, member| {
                if members.contains(&member) {
                    return Ok((RValue::Use(object), member, Repr::F64));
                }
                let literal = source.members.iter().find(|(_, owner)| b.a.member_ty(owner) == member).map(|(literal, _)| literal);
                let target = literal.filter(|_| source.tag == info.tag).and_then(|literal| info.member_of(literal));
                if let Some(FieldOwner::Shape(shape)) = target
                    && !b.a.shapes[shape as usize].iface
                    && b.reads_into(&member, shape)
                {
                    let built = b.object_shape(&object, &member, shape)?;
                    return Ok((RValue::Use(built), b.a.shape_ty(shape), Repr::F64));
                }
                let refuse = b.rt_call("ts_unknown_cast", vec![], Ty::Void, Repr::Int);
                b.emit(StmtKind::Eval(refuse));
                b.terminate(Term::Unreachable);
                let dead = b.fresh();
                b.start(dead);
                Ok((RValue::Use(Operand::Const(Const::Undef)), want.clone(), Repr::F64))
            })?;
            let read = self.materialise(rv, got, repr);
            self.terminate(Term::Return(Some(read)));
            self.start(next);
        }
        let named = if info.numeric { Ty::Num } else { Ty::Str };
        let names = |t: &Ty| if info.numeric { t.is_num() && !t.is_opt() } else { matches!(t, Ty::Str | Ty::StrLit(_) | Ty::StrSet(_)) };
        if let Some((_, boxed)) = self.a.slot_of(&Ty::Unknown, &Ty::Described) {
            let others: Vec<Ty> = self
                .a
                .described
                .iter()
                .filter(|t| self.desc_allowed(t))
                .filter(|t| matches!(t, Ty::Class(_) | Ty::Shape(_)) && !members.contains(t))
                .filter(|t| {
                    self.a.data_member(t, &info.tag).is_some_and(|held| names(&held))
                        || matches!(
                            t,
                            Ty::Class(c) if self.a.classes.get(c).is_some_and(|ci| ci.instance_proto.is_some())
                        )
                })
                .cloned()
                .collect();
            for (held, member) in members.iter().map(|m| (m, true)).chain(others.iter().map(|o| (o, false))) {
                let ask = match held {
                    Ty::Class(c) => crate::mir::DescAsk::Class(c.clone()),
                    exact => crate::mir::DescAsk::Exact(exact.clone()),
                };
                let is = self.into_temp(RValue::DescIs { value: value.clone(), ask, tag: boxed }, Ty::Bool, Repr::Int);
                let (yes, next) = (self.fresh(), self.fresh());
                self.terminate(Term::If { cond: is, then: yes, else_: next });
                self.start(yes);
                let raw = RValue::SumGet { value: value.clone(), ty: held.clone(), slot: crate::ty::SumSlot::Desc };
                let object = self.into_temp(raw, held.clone(), Repr::F64);
                if member {
                    let (rv, got, repr) = self.convert(RValue::Use(object), held.clone(), Repr::F64, &want, Repr::F64);
                    let object = self.materialise(rv, got, repr);
                    self.terminate(Term::Return(Some(object)));
                } else {
                    match self.named_field_value(&object, held, &info.tag, Span::default())? {
                        Some((rv, t, r)) if matches!(t.inner(), Ty::Unknown | Ty::Any) => {
                            let raw = self.materialise(rv, t, r);
                            match self.narrow_test(&raw, &Ty::Unknown, &named) {
                                Some(is) => {
                                    let typed = self.fresh();
                                    self.terminate(Term::If { cond: is, then: typed, else_: miss });
                                    self.start(typed);
                                    let (rv, t, r) = self.convert_unguarded(
                                        RValue::Use(raw),
                                        Ty::Unknown,
                                        Repr::F64,
                                        &named,
                                        Repr::F64,
                                    );
                                    let tag = self.materialise(rv, t, r);
                                    self.union_member_named(&info, &want, &tag, miss, |b, shape| {
                                        if !b.reads_into(held, shape) {
                                            return Ok(None);
                                        }
                                        b.object_shape(&object, held, shape).map(Some)
                                    })?;
                                }
                                None => self.terminate(Term::Goto(miss)),
                            }
                        }
                        Some((rv, t, r)) => {
                            let (rv, t, r) = self.convert(rv, t, r, &named, Repr::F64);
                            let tag = self.materialise(rv, t, r);
                            self.union_member_named(&info, &want, &tag, miss, |b, shape| {
                                if !b.reads_into(held, shape) {
                                    return Ok(None);
                                }
                                b.object_shape(&object, held, shape).map(Some)
                            })?;
                        }
                        None => self.terminate(Term::Goto(miss)),
                    }
                }
                self.start(next);
            }
        }
        let slots = Ty::Dict(Arc::new(Ty::Unknown));
        if let Some(is_record) = self.narrow_test(value, &Ty::Unknown, &slots) {
            let (record, next) = (self.fresh(), self.fresh());
            self.terminate(Term::If { cond: is_record, then: record, else_: next });
            self.start(record);
            let source = self.sum_get(&Ty::Unknown, &slots, value.clone());
            let source = self.into_temp(source, slots.clone(), Repr::F64);
            let key = Operand::Const(Const::Str(self.intern(&info.tag)));
            let raw = self.record_value(source.clone(), key);
            let raw = self.into_temp(raw, Ty::Unknown, Repr::F64);
            match self.narrow_test(&raw, &Ty::Unknown, &named) {
                Some(is) => {
                    let typed = self.fresh();
                    self.terminate(Term::If { cond: is, then: typed, else_: miss });
                    self.start(typed);
                    let (rv, t, r) = self.convert_unguarded(RValue::Use(raw), Ty::Unknown, Repr::F64, &named, Repr::F64);
                    let tag = self.materialise(rv, t, r);
                    self.union_member_named(&info, &want, &tag, miss, |b, shape| b.record_shape(&source, shape).map(Some))?;
                }
                None => self.terminate(Term::Goto(miss)),
            }
            self.start(next);
        }
        self.terminate(Term::Goto(miss));
        self.start(miss);
        let refuse = self.rt_call("ts_unknown_cast", vec![], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(refuse));
        self.terminate(Term::Unreachable);
        Ok(())
    }

    /// The member a discriminant names, built by `read` and handed back as
    /// the union; `miss` where no member names it or `read` has none to give.
    fn union_member_named(
        &mut self,
        info: &crate::infer::UnionInfo,
        want: &Ty,
        tag: &Operand,
        miss: BlockId,
        mut read: impl FnMut(&mut Self, u32) -> R<Option<Operand>>,
    ) -> R<()> {
        for (literal, owner) in &info.members {
            let FieldOwner::Shape(shape) = owner else { continue };
            if self.a.shapes[*shape as usize].iface {
                continue;
            }
            let same = if info.numeric {
                let Ok(number) = literal.parse::<f64>() else { continue };
                RValue::Binary(BinOp::Eq, tag.clone(), Operand::Const(Const::F64(number.to_bits())))
            } else {
                let literal = Operand::Const(Const::Str(self.intern(literal)));
                self.rt_call("ts_str_eq", vec![tag.clone(), literal], Ty::Bool, Repr::Int)
            };
            let same = self.into_temp(same, Ty::Bool, Repr::Int);
            let (is, next) = (self.fresh(), self.fresh());
            self.terminate(Term::If { cond: same, then: is, else_: next });
            self.start(is);
            match read(self, *shape)? {
                Some(built) => {
                    let (rv, got, repr) = self.convert(RValue::Use(built), self.a.shape_ty(*shape), Repr::F64, want, Repr::F64);
                    let held = self.materialise(rv, got, repr);
                    self.terminate(Term::Return(Some(held)));
                }
                None => self.terminate(Term::Goto(miss)),
            }
            self.start(next);
        }
        self.terminate(Term::Goto(miss));
        Ok(())
    }

    /// An `unknown` read at a union with no layout in common. The cell is
    /// asked for each member in turn, and the one it holds is read out and
    /// put under the union's tag for it. A layout that went in as another
    /// one is then read into the first member it has the properties of,
    /// field by field, as it is read into a layout named on its own: two
    /// files each declaring the interface a message carries are two layouts.
    /// A cell holding none of them stops the program, on the terms `x as T`
    /// does.
    pub(in crate::build) fn unknown_as_sum(&mut self, value: &Operand, want: &Ty, wr: Repr) -> R<(RValue, Ty, Repr)> {
        if let Ty::Sum(id) = want.inner() {
            let opt_bits: u8 = want
                .nullish()
                .map_or(0, |n| u8::from(n.undef) | (u8::from(n.null) << 1));
            let wr_bit: u8 = u8::from(wr == Repr::Int);
            let js_nullable = self.is_js_nullable_narrow();
            let js_bit: u8 = u8::from(js_nullable);
            let name = format!("ts.unknown.sum.{id}.{opt_bits}.{wr_bit}.{js_bit}");
            if self.lifted.insert(name.clone()) {
                if self.defer_witnesses {
                    self.defer_helper(crate::build::DeferredHelper::UnknownAsSum {
                        name: name.clone(),
                        sum: *id,
                    });
                } else {
                    match self.build_unknown_as_sum_body(&name, *id) {
                        Ok(body) => self.extra.push(body),
                        Err(e) => {
                            self.lifted.remove(&name);
                            return Err(e);
                        }
                    }
                }
            }
            let call = self.user_call(name, vec![value.clone()], want.clone(), wr);
            return Ok((call, want.clone(), wr));
        }
        self.unknown_as_sum_inline(value, want, wr)
    }

    fn view_req_fields(&self, view: u32, include_num_lit: bool) -> Vec<(String, Option<Ty>)> {
        let mut req_fields: Vec<(String, Option<Ty>)> = Vec::new();
        for f in &self.a.shapes[view as usize].fields {
            if f.optional || f.ty.is_opt() {
                continue;
            }
            let name = match crate::infer::accessor_half(&f.name) {
                Some((_, prop)) => prop,
                None => f.name.as_str(),
            };
            if name.starts_with("@@") {
                continue;
            }
            let lit = match f.ty.inner() {
                Ty::StrLit(_) | Ty::BoolLit(_) => Some(f.ty.inner().clone()),
                Ty::NumSet(nums) if include_num_lit && nums.len() == 1 => Some(f.ty.inner().clone()),
                _ => None,
            };
            if let Some((_, existing_lit)) = req_fields.iter_mut().find(|(n, _)| n == name) {
                if existing_lit.is_none() {
                    *existing_lit = lit;
                }
            } else {
                req_fields.push((name.to_string(), lit));
            }
        }
        // Check literal discriminant fields (e.g. `_tag: "Success"` / `"Failure"`)
        // first, then rare brand/internal keys (`~`, `_`, `$`, `/`), then longer
        // non-prototype keys, and `Object.prototype` keys last.
        req_fields.sort_by_key(|(name, lit)| {
            let tier = if lit.is_some() {
                0u8
            } else if is_obj_proto_name(name) {
                3u8
            } else if name.starts_with('~')
                || name.starts_with('_')
                || name.starts_with('$')
                || name.contains('/')
            {
                1u8
            } else {
                2u8
            };
            (tier, std::cmp::Reverse(name.len()))
        });
        req_fields
    }

    fn str_lit_for<'b>(req_fields: &'b [(String, Option<Ty>)], field: &str) -> Option<&'b str> {
        req_fields.iter().find_map(|(n, lit)| {
            if n == field
                && let Some(Ty::StrLit(s)) = lit
            {
                Some(s.as_str())
            } else {
                None
            }
        })
    }

    /// Find the longest contiguous run starting at `start` of at least 3 views
    /// sharing a required string-literal discriminant field (e.g. `_tag`),
    /// preferring more distinct literal values on ties.
    fn find_str_disc_run(plans: &[ViewProbePlan], start: usize) -> Option<(String, usize)> {
        if plans.len().saturating_sub(start) < 3 {
            return None;
        }
        let mut best: Option<(String, usize, usize)> = None;
        for (name, lit) in &plans[start].req_fields {
            if !matches!(lit, Some(Ty::StrLit(_))) {
                continue;
            }
            let mut end = start;
            let mut distinct: HashSet<&str> = HashSet::default();
            while end < plans.len() {
                let Some(val) = Self::str_lit_for(&plans[end].req_fields, name) else {
                    break;
                };
                distinct.insert(val);
                end += 1;
            }
            if end - start >= 3 {
                let score = (end, distinct.len());
                if best.as_ref().is_none_or(|(_, b_end, b_dist)| score > (*b_end, *b_dist)) {
                    best = Some((name.clone(), end, distinct.len()));
                }
            }
        }
        best.map(|(name, end, _)| (name, end))
    }

    fn emit_unknown_lit_check(&mut self, val: Operand, lit_ty: &Ty, miss: BlockId) {
        match lit_ty {
            Ty::StrLit(expected) => {
                if let Some(is_str) = self.narrow_test(&val, &Ty::Unknown, &Ty::Str) {
                    let is_s_bb = self.fresh();
                    self.terminate(Term::If { cond: is_str, then: is_s_bb, else_: miss });
                    self.start(is_s_bb);
                    let (s_rv, _, _) = self.convert_unguarded(
                        RValue::Use(val),
                        Ty::Unknown,
                        Repr::F64,
                        &Ty::Str,
                        Repr::F64,
                    );
                    let s_op = self.materialise(s_rv, Ty::Str, Repr::F64);
                    let exp = Operand::Const(Const::Str(self.intern(expected)));
                    let eq_rv = self.rt_call("ts_str_eq", vec![s_op, exp], Ty::Bool, Repr::Int);
                    let eq = self.into_temp(eq_rv, Ty::Bool, Repr::Int);
                    let ok_bb = self.fresh();
                    self.terminate(Term::If { cond: eq, then: ok_bb, else_: miss });
                    self.start(ok_bb);
                }
            }
            Ty::BoolLit(expected) => {
                if let Some(is_bool) = self.narrow_test(&val, &Ty::Unknown, &Ty::Bool) {
                    let is_b_bb = self.fresh();
                    self.terminate(Term::If { cond: is_bool, then: is_b_bb, else_: miss });
                    self.start(is_b_bb);
                    let (b_rv, _, _) = self.convert_unguarded(
                        RValue::Use(val),
                        Ty::Unknown,
                        Repr::F64,
                        &Ty::Bool,
                        Repr::Int,
                    );
                    let b_op = self.materialise(b_rv, Ty::Bool, Repr::Int);
                    let eq = self.into_temp(
                        RValue::Binary(BinOp::Eq, b_op, Operand::Const(Const::Bool(*expected))),
                        Ty::Bool,
                        Repr::Int,
                    );
                    let ok_bb = self.fresh();
                    self.terminate(Term::If { cond: eq, then: ok_bb, else_: miss });
                    self.start(ok_bb);
                }
            }
            Ty::NumSet(nums) if nums.len() == 1 => {
                if let Some(is_num) = self.narrow_test(&val, &Ty::Unknown, &Ty::Num) {
                    let is_n_bb = self.fresh();
                    self.terminate(Term::If { cond: is_num, then: is_n_bb, else_: miss });
                    self.start(is_n_bb);
                    let (n_rv, _, _) = self.convert_unguarded(
                        RValue::Use(val),
                        Ty::Unknown,
                        Repr::F64,
                        &Ty::Num,
                        Repr::F64,
                    );
                    let n_op = self.materialise(n_rv, Ty::Num, Repr::F64);
                    let eq = self.into_temp(
                        RValue::Binary(
                            BinOp::Eq,
                            n_op,
                            Operand::Const(Const::F64((nums[0] as f64).to_bits())),
                        ),
                        Ty::Bool,
                        Repr::Int,
                    );
                    let ok_bb = self.fresh();
                    self.terminate(Term::If { cond: eq, then: ok_bb, else_: miss });
                    self.start(ok_bb);
                }
            }
            _ => {}
        }
    }

    /// Dispatch a `Ty::Str` discriminant value across distinct tag entries,
    /// switching on UTF-16 length first when entries span at least two lengths.
    /// Every `on_hit` closure must terminate its current block; all misses jump
    /// directly to `miss_bb`.
    fn switch_str_discriminant<T>(
        &mut self,
        key: &Operand,
        entries: Vec<(String, T)>,
        miss_bb: BlockId,
        mut on_hit: impl FnMut(&mut Self, T) -> R<()>,
    ) -> R<()> {
        if entries.is_empty() {
            self.terminate(Term::Goto(miss_bb));
            return Ok(());
        }
        let mut buckets: std::collections::BTreeMap<i64, Vec<(String, T)>> =
            std::collections::BTreeMap::new();
        for (name, value) in entries {
            let len = name.encode_utf16().count() as i64;
            buckets.entry(len).or_default().push((name, value));
        }
        if buckets.len() >= 2 {
            let len_rv = self.rt_call("ts_str_u16_len", vec![key.clone()], Ty::Num, Repr::Int);
            let key_len = self.into_temp(len_rv, Ty::Num, Repr::Int);
            let mut arms: Vec<(Const, BlockId)> = Vec::with_capacity(buckets.len());
            let mut groups: Vec<(BlockId, Vec<(String, T)>)> = Vec::with_capacity(buckets.len());
            for (len, group) in buckets {
                let len_bb = self.fresh();
                arms.push((Const::Int(len), len_bb));
                groups.push((len_bb, group));
            }
            self.terminate(Term::Switch { scrutinee: key_len, arms, default: miss_bb });
            for (len_bb, group) in groups {
                self.start(len_bb);
                let last_idx = group.len() - 1;
                for (idx, (name, value)) in group.into_iter().enumerate() {
                    let exp = Operand::Const(Const::Str(self.intern(&name)));
                    let eq_rv = self.rt_call("ts_str_eq", vec![key.clone(), exp], Ty::Bool, Repr::Int);
                    let cond = self.into_temp(eq_rv, Ty::Bool, Repr::Int);
                    let hit = self.fresh();
                    let on_miss = if idx == last_idx { miss_bb } else { self.fresh() };
                    self.terminate(Term::If { cond, then: hit, else_: on_miss });
                    self.start(hit);
                    on_hit(self, value)?;
                    if idx != last_idx {
                        self.start(on_miss);
                    }
                }
            }
            return Ok(());
        }
        let flat: Vec<(String, T)> = buckets.into_values().flatten().collect();
        let last_idx = flat.len() - 1;
        for (idx, (name, value)) in flat.into_iter().enumerate() {
            let exp = Operand::Const(Const::Str(self.intern(&name)));
            let eq_rv = self.rt_call("ts_str_eq", vec![key.clone(), exp], Ty::Bool, Repr::Int);
            let cond = self.into_temp(eq_rv, Ty::Bool, Repr::Int);
            let hit = self.fresh();
            let on_miss = if idx == last_idx { miss_bb } else { self.fresh() };
            self.terminate(Term::If { cond, then: hit, else_: on_miss });
            self.start(hit);
            on_hit(self, value)?;
            if idx != last_idx {
                self.start(on_miss);
            }
        }
        Ok(())
    }

    /// Probe a `Ty::Unknown` holding a `Ty::Described` value against `views` in
    /// priority order, grouping contiguous runs that share a string-literal
    /// discriminant (e.g. `_tag`) into one O(1) discriminant switch. Jumps to
    /// `boxed_view_witness` on match or `miss_bb` on miss; returns whether any
    /// path reached `miss_bb`.
    fn emit_unknown_views_probe(
        &mut self,
        value: &Operand,
        views: &[u32],
        miss_bb: BlockId,
        boxed_view_witness: &mut Vec<(u32, BlockId)>,
    ) -> R<bool> {
        let plans: Vec<ViewProbePlan> = views
            .iter()
            .map(|&view| ViewProbePlan {
                view,
                req_fields: self.view_req_fields(view, true),
                min_own_keys: 0,
            })
            .collect();
        let mut has_fn: Option<String> = None;
        let get_has_fn = |b: &mut Self, cache: &mut Option<String>| -> R<String> {
            if let Some(name) = cache {
                return Ok(name.clone());
            }
            let name = b.property_has_getter(&Ty::Unknown, true)?;
            *cache = Some(name.clone());
            Ok(name)
        };
        let witness_bb = |b: &mut Self, list: &mut Vec<(u32, BlockId)>, view: u32| -> BlockId {
            if let Some((_, bb)) = list.iter().find(|&&(v, _)| v == view) {
                return *bb;
            }
            let bb = b.fresh();
            list.push((view, bb));
            bb
        };

        let mut i = 0;
        let mut miss_used = false;
        while i < plans.len() {
            if let Some((disc_field, run_end)) = Self::find_str_disc_run(&plans, i) {
                let is_last = run_end == plans.len();
                let after_run = if is_last {
                    miss_used = true;
                    miss_bb
                } else {
                    self.fresh()
                };
                let hf = get_has_fn(self, &mut has_fn)?;
                let disc_key = Operand::Const(Const::Str(self.intern(&disc_field)));
                let has_raw = self.user_call(
                    hf.clone(),
                    vec![value.clone(), disc_key.clone(), Operand::Const(Const::Int(1))],
                    Ty::Num,
                    Repr::Int,
                );
                let has_raw = self.into_temp(has_raw, Ty::Num, Repr::Int);
                let has = self.into_temp(
                    RValue::Binary(BinOp::Ne, has_raw, Operand::Const(Const::Int(0))),
                    Ty::Bool,
                    Repr::Int,
                );
                let read_bb = self.fresh();
                self.terminate(Term::If { cond: has, then: read_bb, else_: after_run });
                self.start(read_bb);
                let val = self.described_property_get(value, &Ty::Unknown, disc_key)?;
                if let Some(is_str) = self.narrow_test(&val, &Ty::Unknown, &Ty::Str) {
                    let is_s_bb = self.fresh();
                    self.terminate(Term::If { cond: is_str, then: is_s_bb, else_: after_run });
                    self.start(is_s_bb);
                    let (s_rv, _, _) = self.convert_unguarded(
                        RValue::Use(val),
                        Ty::Unknown,
                        Repr::F64,
                        &Ty::Str,
                        Repr::F64,
                    );
                    let s_op = self.materialise(s_rv, Ty::Str, Repr::F64);
                    let mut groups: Vec<(String, Vec<usize>)> = Vec::new();
                    let mut group_idx: HashMap<String, usize> = HashMap::default();
                    for (idx, plan) in plans.iter().enumerate().take(run_end).skip(i) {
                        let tag = Self::str_lit_for(&plan.req_fields, &disc_field)
                            .expect("run member carries string discriminant")
                            .to_string();
                        let slot = *group_idx.entry(tag.clone()).or_insert_with(|| {
                            let s = groups.len();
                            groups.push((tag, Vec::new()));
                            s
                        });
                        groups[slot].1.push(idx);
                    }
                    self.switch_str_discriminant(&s_op, groups, after_run, |b, bucket| {
                        let mut bucket_closed = false;
                        for (b_pos, &pidx) in bucket.iter().enumerate() {
                            let plan = &plans[pidx];
                            let target_bb = witness_bb(b, boxed_view_witness, plan.view);
                            let remaining: Vec<&(String, Option<Ty>)> = plan
                                .req_fields
                                .iter()
                                .filter(|(n, _)| *n != disc_field)
                                .collect();
                            if remaining.is_empty() {
                                b.terminate(Term::Goto(target_bb));
                                bucket_closed = true;
                                break;
                            }
                            let next_in_bucket = if b_pos + 1 == bucket.len() {
                                after_run
                            } else {
                                b.fresh()
                            };
                            for (name, lit) in remaining {
                                let key = Operand::Const(Const::Str(b.intern(name)));
                                let has_raw = b.user_call(
                                    hf.clone(),
                                    vec![value.clone(), key.clone(), Operand::Const(Const::Int(1))],
                                    Ty::Num,
                                    Repr::Int,
                                );
                                let has_raw = b.into_temp(has_raw, Ty::Num, Repr::Int);
                                let has = b.into_temp(
                                    RValue::Binary(BinOp::Ne, has_raw, Operand::Const(Const::Int(0))),
                                    Ty::Bool,
                                    Repr::Int,
                                );
                                let next_check = b.fresh();
                                b.terminate(Term::If { cond: has, then: next_check, else_: next_in_bucket });
                                b.start(next_check);
                                if let Some(lit_ty) = lit {
                                    let fval = b.described_property_get(value, &Ty::Unknown, key)?;
                                    b.emit_unknown_lit_check(fval, lit_ty, next_in_bucket);
                                }
                            }
                            b.terminate(Term::Goto(target_bb));
                            if b_pos + 1 != bucket.len() {
                                b.start(next_in_bucket);
                            } else {
                                bucket_closed = true;
                            }
                        }
                        if !bucket_closed {
                            b.terminate(Term::Goto(after_run));
                        }
                        Ok(())
                    })?;
                } else {
                    self.terminate(Term::Goto(after_run));
                }
                i = run_end;
                if is_last {
                    return Ok(miss_used);
                }
                self.start(after_run);
                continue;
            }

            let plan = &plans[i];
            let target_bb = witness_bb(self, boxed_view_witness, plan.view);
            if plan.req_fields.is_empty() {
                self.terminate(Term::Goto(target_bb));
                return Ok(miss_used);
            }
            let is_last = i + 1 == plans.len();
            let miss = if is_last {
                miss_used = true;
                miss_bb
            } else {
                self.fresh()
            };
            let hf = get_has_fn(self, &mut has_fn)?;
            for (name, lit) in &plan.req_fields {
                let key = Operand::Const(Const::Str(self.intern(name)));
                let has_raw = self.user_call(
                    hf.clone(),
                    vec![value.clone(), key.clone(), Operand::Const(Const::Int(1))],
                    Ty::Num,
                    Repr::Int,
                );
                let has_raw = self.into_temp(has_raw, Ty::Num, Repr::Int);
                let has = self.into_temp(
                    RValue::Binary(BinOp::Ne, has_raw, Operand::Const(Const::Int(0))),
                    Ty::Bool,
                    Repr::Int,
                );
                let next_check = self.fresh();
                self.terminate(Term::If { cond: has, then: next_check, else_: miss });
                self.start(next_check);
                if let Some(lit_ty) = lit {
                    let val = self.described_property_get(value, &Ty::Unknown, key)?;
                    self.emit_unknown_lit_check(val, lit_ty, miss);
                }
            }
            self.terminate(Term::Goto(target_bb));
            i += 1;
            if is_last {
                return Ok(miss_used);
            }
            self.start(miss);
        }
        miss_used = true;
        self.terminate(Term::Goto(miss_bb));
        Ok(miss_used)
    }

    /// Disambiguate a function-with-properties (`ts_fn_has_properties == true`)
    /// across multiple interface views when the full required-field probe
    /// missed (e.g. due to phantom type-only brand fields such as Effect
    /// `Schema`'s `~type.constructor.default`). Checks only distinguishing
    /// literal fields across `views` and falls back to `first_view`.
    fn emit_fn_props_distinguishing_probe(
        &mut self,
        value: &Operand,
        views: &[u32],
        first_view: u32,
        boxed_view_witness: &mut Vec<(u32, BlockId)>,
    ) -> R<()> {
        let witness_bb = |b: &mut Self, list: &mut Vec<(u32, BlockId)>, view: u32| -> BlockId {
            if let Some((_, bb)) = list.iter().find(|&&(v, _)| v == view) {
                return *bb;
            }
            let bb = b.fresh();
            list.push((view, bb));
            bb
        };
        let fallback_bb = witness_bb(self, boxed_view_witness, first_view);
        let plans: Vec<(u32, Vec<(String, Ty)>)> = views
            .iter()
            .map(|&v| {
                let lits = self
                    .view_req_fields(v, true)
                    .into_iter()
                    .filter_map(|(n, lit)| lit.map(|l| (n, l)))
                    .collect();
                (v, lits)
            })
            .collect();
        // Find a literal-valued field whose literal value distinguishes views
        // (at least two distinct literal values across `views`).
        let mut field_vals: Vec<(String, Vec<(u32, Ty)>)> = Vec::new();
        for (v, lits) in &plans {
            for (name, lit) in lits {
                if let Some((_, entries)) = field_vals.iter_mut().find(|(n, _)| n == name) {
                    entries.push((*v, lit.clone()));
                } else {
                    field_vals.push((name.clone(), vec![(*v, lit.clone())]));
                }
            }
        }
        let mut distinguishing: Vec<(String, Vec<(u32, Ty)>)> = field_vals
            .into_iter()
            .filter(|(_, entries)| {
                let Some((_, first)) = entries.first() else { return false };
                entries.iter().any(|(_, t)| t != first)
            })
            .collect();
        // Prefer fields that cover more views and have more distinct values.
        distinguishing.sort_by_key(|(name, entries)| {
            let distinct: HashSet<&Ty> = entries.iter().map(|(_, t)| t).collect();
            std::cmp::Reverse((entries.len(), distinct.len(), !name.starts_with('~')))
        });
        let Some((disc_field, entries)) = distinguishing.into_iter().next() else {
            self.terminate(Term::Goto(fallback_bb));
            return Ok(());
        };
        let hf = self.property_has_getter(&Ty::Unknown, true)?;
        let key = Operand::Const(Const::Str(self.intern(&disc_field)));
        let has_raw = self.user_call(
            hf,
            vec![value.clone(), key.clone(), Operand::Const(Const::Int(1))],
            Ty::Num,
            Repr::Int,
        );
        let has_raw = self.into_temp(has_raw, Ty::Num, Repr::Int);
        let has = self.into_temp(
            RValue::Binary(BinOp::Ne, has_raw, Operand::Const(Const::Int(0))),
            Ty::Bool,
            Repr::Int,
        );
        let read_bb = self.fresh();
        self.terminate(Term::If { cond: has, then: read_bb, else_: fallback_bb });
        self.start(read_bb);
        let fval = self.described_property_get(value, &Ty::Unknown, key)?;
        for (idx, (v, lit_ty)) in entries.iter().enumerate() {
            let next_bb = if idx + 1 == entries.len() { fallback_bb } else { self.fresh() };
            let target_bb = witness_bb(self, boxed_view_witness, *v);
            self.emit_unknown_lit_check(fval.clone(), lit_ty, next_bb);
            self.terminate(Term::Goto(target_bb));
            if idx + 1 != entries.len() {
                self.start(next_bb);
            }
        }
        Ok(())
    }

    pub(in crate::build) fn build_unknown_as_sum_body(&mut self, name: &str, sum: u32) -> R<Body> {
        let mut opt_bits: u8 = 0;
        let mut wr = Repr::F64;
        let mut js_nullable = false;
        if let Some(rest) = name.strip_prefix("ts.unknown.sum.") {
            let mut parts = rest.split('.');
            let _id = parts.next();
            if let Some(o) = parts.next() {
                opt_bits = o.parse().unwrap_or(0);
            }
            if let Some(w) = parts.next() {
                wr = if w == "1" { Repr::Int } else { Repr::F64 };
            }
            if let Some(j) = parts.next() {
                js_nullable = j == "1";
            }
        }
        let want = if opt_bits != 0 {
            Ty::Sum(sum).opt_with(crate::ty::Nullish {
                undef: (opt_bits & 1) != 0,
                null: (opt_bits & 2) != 0,
            })
        } else {
            Ty::Sum(sum)
        };
        let saved = self.swap_out();
        let prev_js = self.js_nullable_narrow.replace(js_nullable);
        self.body = Body::new(name.to_string(), (want.clone(), wr));
        self.body.small = true;
        let input = self.body.new_local(Ty::Unknown, Repr::F64, None);
        self.body.params.push(input);
        let entry = self.fresh();
        self.start_entry(entry);
        let built = self
            .unknown_as_sum_inline(&Operand::Copy(Place::Local(input)), &want, wr)
            .map(|(rv, t, r)| {
                let out = self.materialise(rv, t, r);
                self.terminate(Term::Return(Some(out)));
            });
        self.js_nullable_narrow = prev_js;
        let body = std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int)));
        self.swap_in(saved);
        built?;
        Ok(body)
    }

    fn unknown_as_sum_inline(&mut self, value: &Operand, want: &Ty, wr: Repr) -> R<(RValue, Ty, Repr)> {
        enum NonDescArm {
            Ordered(usize),
            Container(Ty, Ty),
            DictViews(Vec<u32>, Option<(Ty, Ty)>),
        }

        #[derive(Clone, PartialEq, Eq, Hash)]
        enum ViewTarget {
            Boxed(u32),
            Typed(usize),
        }

        #[derive(Clone, PartialEq, Eq, Hash)]
        enum DescTarget {
            FnExact(usize),
            FnSameArity(usize),
            Ordered(usize),
            BoxedLayout(Option<usize>, Vec<u32>),
            FnDataLayout(u32),
            FnPropsView(Vec<u32>, Option<Box<ViewTarget>>),
            UnknownViews(Vec<u32>, Option<Box<DescTarget>>),
            View(ViewTarget),
        }

        enum DescFallbackCheck {
            Ordered(usize, Option<crate::mir::DescAsk>),
            FnDataLayout(u32),
            FnPropsView(Vec<u32>),
        }

        let members = self.a.tagged_members(want.inner()).unwrap_or_default();
        let out = self.temp(want.clone(), wr);
        let join = self.fresh();
        // The two values that are not there are one word either side, and
        // their tag is the same zero, so each is asked for by the word.
        let absent = want.nullish();
        for (allowed, word, ty) in [
            (absent.is_some_and(|n| n.undef), Const::Undef, Ty::Undef),
            (absent.is_some_and(|n| n.null) || members.contains(&Ty::Null), Const::Null, Ty::Null),
        ] {
            if !allowed {
                continue;
            }
            let is = self.into_temp(
                RValue::Binary(BinOp::Eq, value.clone(), Operand::Const(word.clone())),
                Ty::Bool,
                Repr::Int,
            );
            let (yes, next) = (self.fresh(), self.fresh());
            self.terminate(Term::If { cond: is, then: yes, else_: next });
            self.start(yes);
            let (rv, _, _) = self.convert(RValue::Use(Operand::Const(word)), ty, Repr::F64, want, wr);
            self.emit(StmtKind::Assign(Place::Local(out), rv));
            self.terminate(Term::Goto(join));
            self.start(next);
        }
        // An array, a record and a tuple are passed over: the cell says which
        // of those shapes it holds and nothing of what is in it, so reading
        // one out as a member would vouch for slots nothing asked about.
        let contained = |m: &Ty| matches!(m.inner(), Ty::Array(_) | Ty::Dict(_) | Ty::Tuple(_));
        // A member that is a kind of another is asked first: the test for a
        // `Uint8Array` is an `instanceof`, which a `Buffer` passes, so asked
        // in sorted order it took every `Buffer` and read it back as the
        // wider member.
        let mut ordered: Vec<Ty> = members.iter().filter(|m| **m != Ty::Null && !contained(m)).cloned().collect();
        let narrower = |a: &Ty, b: &Ty| match (a.inner(), b.inner()) {
            (Ty::TypedArray(crate::ty::Prim::U8B), Ty::TypedArray(crate::ty::Prim::U8)) => true,
            (Ty::Class(x), Ty::Class(y)) => x != y && crate::infer::Infer::derives_from(self.a, x, y),
            (Ty::Fn(x), Ty::Fn(y)) => {
                let x_any = matches!(x.ret.inner(), Ty::Any | Ty::Unknown);
                let y_any = matches!(y.ret.inner(), Ty::Any | Ty::Unknown);
                if x_any != y_any {
                    !x_any && y_any
                } else {
                    // Contravariant arity: a function requiring fewer arguments
                    // is a subtype of one requiring more (`(a, b?) => R <: (a, b) => R`).
                    // Match it first so optional-arg closures keep their
                    // optionality instead of being wrapped in a stricter
                    // required-arg adapter.
                    x.required_count() < y.required_count()
                }
            }
            _ => false,
        };
        let mut i = 0;
        while i < ordered.len() {
            match (i + 1..ordered.len()).find(|&j| narrower(&ordered[j], &ordered[i])) {
                Some(j) => {
                    let m = ordered.remove(j);
                    ordered.insert(i, m);
                }
                None => i += 1,
            }
        }
        let fn_count = ordered.iter().filter(|m| matches!(m.inner(), Ty::Fn(_))).count();
        let has_obj_member = members.iter().any(|m| matches!(m.inner(), Ty::Shape(_) | Ty::Iface(_)));
        let fn_match = if fn_count > 1 || (fn_count == 1 && has_obj_member) {
            FnMatch::Adapt
        } else {
            FnMatch::Any
        };
        let one_fn_member = fn_match == FnMatch::Any
            && self
                .a
                .tagged_members(&Ty::Unknown)
                .is_some_and(|ms| ms.iter().filter(|m| matches!(m.inner(), Ty::Fn(_))).count() <= 1);
        let desc_tag = self.a.slot_of(&Ty::Unknown, &Ty::Described).map(|(_, t)| t);

        // Partition `ordered` by which `Ty::Unknown` tag each member lives under.
        let mut non_desc_ordered: std::collections::BTreeMap<u8, usize> = std::collections::BTreeMap::new();
        let mut ordered_desc: Vec<usize> = Vec::new();
        for (idx, member) in ordered.iter().enumerate() {
            if matches!(member.inner(), Ty::Any | Ty::Unknown | Ty::Never) {
                continue;
            }
            let Some(unk_m) = self.tagged_member_for(&Ty::Unknown, member.inner()) else {
                continue;
            };
            let Some((_, mtag)) = self.a.slot_of(&Ty::Unknown, &unk_m) else {
                continue;
            };
            if unk_m == Ty::Described {
                ordered_desc.push(idx);
            } else {
                non_desc_ordered.entry(mtag).or_insert(idx);
            }
        }

        // Container / record / layout / view member lists in exact existing order.
        let arrays: Vec<&Ty> = members.iter().filter(|m| matches!(m.inner(), Ty::Array(_) | Ty::Tuple(_))).collect();
        let records: Vec<&Ty> = members
            .iter()
            .filter(|m| matches!(m.inner(), Ty::Dict(_)) || matches!(m.inner(), Ty::Shape(i) if !self.a.shapes[*i as usize].iface))
            .collect();
        let layouts: Vec<u32> = members
            .iter()
            .filter_map(|m| match m {
                Ty::Shape(i) if !self.a.shapes[*i as usize].iface => Some(*i),
                _ => None,
            })
            .collect();
        let data_layouts: Vec<u32> = members
            .iter()
            .filter_map(|m| match m {
                Ty::Shape(i) => Some(*i),
                _ => None,
            })
            .collect();
        // Structural specificity for ranking `Ty::Shape` (`BoxedLayout`) and
        // `Ty::Iface` (`ProtoClass`/`View`) candidates: any candidate with
        // required fields beats an all-optional one, then required literal
        // discriminants, then required field count, then optional literals.
        let shapes = self.a.shapes.as_slice();
        let shape_specificity = |id: u32| -> (bool, usize, usize, usize) {
            let sh = &shapes[id as usize];
            let req_lits = sh
                .fields
                .iter()
                .filter(|f| {
                    !f.optional
                        && !f.ty.is_opt()
                        && matches!(f.ty.inner(), Ty::BoolLit(_) | Ty::StrLit(_) | Ty::NumSet(_))
                })
                .count();
            let any_lits = sh
                .fields
                .iter()
                .filter(|f| matches!(f.ty.inner(), Ty::BoolLit(_) | Ty::StrLit(_) | Ty::NumSet(_)))
                .count();
            let req_count = sh
                .fields
                .iter()
                .filter(|f| !f.optional && !f.ty.is_opt())
                .count();
            (req_count > 0, req_lits, req_count, any_lits)
        };
        let checkable_req_count = |id: u32| -> usize {
            shapes[id as usize]
                .fields
                .iter()
                .filter(|f| {
                    if f.optional || f.ty.is_opt() {
                        return false;
                    }
                    let name = match crate::infer::accessor_half(&f.name) {
                        Some((_, prop)) => prop,
                        None => f.name.as_str(),
                    };
                    !name.starts_with("@@")
                })
                .count()
        };
        let mut sorted_views: Vec<u32> = members
            .iter()
            .filter_map(|m| match m {
                Ty::Iface(i) => Some(*i),
                _ => None,
            })
            .collect();
        sorted_views.sort_by_key(|&v| std::cmp::Reverse(shape_specificity(v)));

        // Precompute described-tier tables when `Ty::Unknown` has a `Described` slot.
        let tier1_fns: Vec<usize> = if fn_count > 1 && desc_tag.is_some() {
            ordered
                .iter()
                .enumerate()
                .filter(|(_, m)| matches!(m.inner(), Ty::Fn(_)))
                .map(|(i, _)| i)
                .collect()
        } else {
            Vec::new()
        };
        let tier2_fns: Vec<(usize, Arc<crate::ty::FnTy>, usize)> = if fn_count > 1 && desc_tag.is_some() {
            let mut arities: Vec<usize> = ordered
                .iter()
                .filter_map(|m| match m.inner() {
                    Ty::Fn(sig) if !sig.rest => Some(sig.positional_count()),
                    _ => None,
                })
                .collect();
            arities.sort_unstable();
            arities.dedup();
            if arities.len() > 1 {
                ordered
                    .iter()
                    .enumerate()
                    .filter_map(|(i, m)| match m.inner() {
                        Ty::Fn(sig) if !sig.rest => {
                            let unk_m = self.tagged_member_for(&Ty::Unknown, m.inner())?;
                            if unk_m != Ty::Described {
                                return None;
                            }
                            let fixed = sig.params.len() - usize::from(sig.rest);
                            Some((i, Arc::clone(sig), fixed))
                        }
                        _ => None,
                    })
                    .collect()
            } else {
                Vec::new()
            }
        } else {
            Vec::new()
        };
        let has_record_slot = self
            .a
            .slot_of(&Ty::Unknown, &Ty::Dict(Arc::new(Ty::Unknown)))
            .is_some();
        let boxed: Vec<(Ty, Vec<u32>)> = if !layouts.is_empty() && desc_tag.is_some() {
            let candidates: Vec<Ty> = if let Some(ref entries) = self.live_desc_entries {
                entries
                    .iter()
                    .map(|(_, t)| t)
                    .filter(|t| {
                        (self.described_set.contains(t) || self.fresh_desc_index.contains_key(t))
                            && matches!(t, Ty::Shape(_) | Ty::Class(_))
                            && !members.contains(t)
                    })
                    .cloned()
                    .collect()
            } else {
                self.a
                    .described
                    .iter()
                    .chain(self.fresh_descs.iter().filter(|t| !self.described_set.contains(t)))
                    .filter(|t| {
                        self.desc_allowed(t)
                            && match t {
                                Ty::Shape(s) => self.live_shapes_filter.as_ref().is_none_or(|live| live.contains(s)),
                                Ty::Class(c) => self.live_classes_filter.as_ref().is_none_or(|live| {
                                    live.contains(c.as_str())
                                        || live.iter().any(|k| crate::infer::Infer::derives_from(self.a, k, c))
                                }),
                                _ => false,
                            }
                            && !members.contains(t)
                    })
                    .cloned()
                    .collect()
            };
            candidates
                .into_iter()
                .filter_map(|t| {
                    let mut matched: Vec<u32> = layouts
                        .iter()
                        .copied()
                        .filter(|&i| self.reads_into(&t, i) && self.discriminants_agree(&t, &Ty::Shape(i)))
                        .collect();
                    if matched.is_empty() {
                        return None;
                    }
                    if matched.len() > 1 {
                        // Prefer layouts with required literal discriminants
                        // and required fields (e.g. `{ done: true, value: R }`
                        // before `{ done?: false, value: Y }`) so runtime
                        // discriminant tests pick the specific arm first.
                        matched.sort_by_key(|&i| std::cmp::Reverse(shape_specificity(i)));
                    }
                    Some((t, matched))
                })
                .collect()
        } else {
            Vec::new()
        };
        let fn_data_layout: Option<u32> = if desc_tag.is_some() {
            match data_layouts.as_slice() {
                [layout] => Some(*layout),
                _ => None,
            }
        } else {
            None
        };
        let mut fn_props_views: Vec<u32> = if desc_tag.is_some() && data_layouts.is_empty() {
            sorted_views
                .iter()
                .copied()
                .filter(|&view| shapes[view as usize].index_value.is_none())
                .collect()
        } else {
            Vec::new()
        };
        if fn_props_views.len() > 1 {
            fn_props_views.sort_by_key(|&v| {
                std::cmp::Reverse((
                    checkable_req_count(v) > 0,
                    shape_specificity(v),
                    checkable_req_count(v),
                ))
            });
        }
        let is_plain_fn = |t: &Ty| {
            matches!(
                t,
                Ty::Fn(sig)
                    if !sig.construct
                        && !sig.callable_constructor
                        && !sig.abstract_construct
                        && sig.properties.is_none()
                        && crate::infer::class_constructed(sig).is_none()
            )
        };
        let (proto_classes, view_candidates): (Vec<String>, Vec<(Ty, u32, bool)>) =
            if !sorted_views.is_empty() && desc_tag.is_some() {
                let rel_boxed = std::cell::RefCell::default();
                let assuming = std::cell::RefCell::default();
                let widened = std::cell::RefCell::default();
                let viewed = std::cell::RefCell::default();
                let has_js = self.graph.units.iter().any(|u| u.program.source_type.is_javascript());
                let relation = crate::relation::TypeRelation {
                    a: self.a,
                    boxed: &rel_boxed,
                    assuming: &assuming,
                    widened: &widened,
                    viewed: &viewed,
                    no_views: true,
                    type_level: false,
                    js_erased: false,
                };
                let js_rel = crate::relation::TypeRelation {
                    a: self.a,
                    boxed: &rel_boxed,
                    assuming: &assuming,
                    widened: &widened,
                    viewed: &viewed,
                    no_views: true,
                    type_level: false,
                    js_erased: has_js,
                };
                let desc_pool: Vec<&Ty> = if let Some(ref entries) = self.live_desc_entries {
                    entries
                        .iter()
                        .map(|(_, t)| t)
                        .filter(|t| {
                            self.described_set.contains(t) || self.fresh_desc_index.contains_key(t)
                        })
                        .collect()
                } else {
                    self.a
                        .described
                        .iter()
                        .chain(self.fresh_descs.iter().filter(|t| !self.described_set.contains(t)))
                        .filter(|t| self.desc_allowed(t))
                        .collect()
                };
                let protos: Vec<String> = desc_pool
                    .iter()
                    .filter_map(|t| match t {
                        Ty::Class(c)
                            if !members.contains(t)
                                && self.a.classes.get(c).is_some_and(|ci| ci.instance_proto.is_some()) =>
                        {
                            Some(c.clone())
                        }
                        _ => None,
                    })
                    .collect();
                let mut cands: Vec<(Ty, u32, bool)> = desc_pool
                    .into_iter()
                    .filter(|t| {
                        t.is_ptr()
                            && !matches!(t, Ty::Unknown | Ty::Any | Ty::Described)
                            && !matches!(
                                t,
                                Ty::Class(c) if self.a.classes.get(c).is_some_and(|ci| ci.instance_proto.is_some())
                            )
                            && !members.contains(t)
                    })
                    .filter_map(|t| {
                        sorted_views.iter().find_map(|&v| {
                            if !self.discriminants_agree(t, &Ty::Iface(v)) {
                                return None;
                            }
                            if relation.satisfies_view(t, v) {
                                return Some((t.clone(), v, false));
                            }
                            let by_name = self.a.shapes[v as usize].index_value.is_none();
                            if by_name && self.obj_has_required_for_view(t, v, &relation, &js_rel, has_js) {
                                return Some((t.clone(), v, true));
                            }
                            if has_js
                                && by_name
                                && matches!(t, Ty::Shape(_))
                                && !self.a.shapes[v as usize].fields.iter().any(|f| {
                                    !f.optional && !f.ty.is_opt() && matches!(f.ty.inner(), Ty::Fn(_))
                                })
                                && self.a.shapes[v as usize].fields.iter().all(|f| {
                                    f.optional
                                        || f.ty.is_opt()
                                        || self.a.data_member(t, &f.name).is_some()
                                        || matches!(t, Ty::Shape(s) if crate::infer::shape_rest_slot(self.a, *s).is_some())
                                })
                            {
                                return Some((t.clone(), v, true));
                            }
                            None
                        })
                    })
                    .collect();
                let depth = |t: &Ty| -> usize {
                    let Ty::Class(c) = t else { return 0 };
                    let mut n = 0;
                    let mut at = self.a.classes.get(c).and_then(|ci| ci.base.clone());
                    while let Some(b) = at {
                        n += 1;
                        at = self.a.classes.get(&b).and_then(|ci| ci.base.clone());
                    }
                    n
                };
                cands.sort_by_key(|(t, _, _)| std::cmp::Reverse(depth(t)));
                (protos, cands)
            } else {
                (Vec::new(), Vec::new())
            };

        // Fallback `DescIs` checks for described rules whose late-live types
        // are not rebuilt by `settle_live_witnesses` (`UnknownAsSum` only
        // triggers rebuilds for `fn_needs` and `obj_needs`).
        let mut desc_fallback_checks: Vec<DescFallbackCheck> = Vec::new();
        if desc_tag.is_some() {
            let mut fn_word_covered = false;
            let mut any_desc_covered = false;
            for &ord_idx in &ordered_desc {
                match ordered[ord_idx].inner() {
                    Ty::Fn(_) => {
                        if one_fn_member && !fn_word_covered {
                            desc_fallback_checks.push(DescFallbackCheck::Ordered(
                                ord_idx,
                                Some(crate::mir::DescAsk::Word("function")),
                            ));
                            fn_word_covered = true;
                        }
                    }
                    Ty::Class(c) => {
                        desc_fallback_checks.push(DescFallbackCheck::Ordered(
                            ord_idx,
                            Some(crate::mir::DescAsk::Class(c.clone())),
                        ));
                    }
                    other if crate::ty::boxable(other) => {
                        desc_fallback_checks.push(DescFallbackCheck::Ordered(
                            ord_idx,
                            Some(crate::mir::DescAsk::builtin(other.clone())),
                        ));
                    }
                    _ => {
                        desc_fallback_checks.push(DescFallbackCheck::Ordered(ord_idx, None));
                        any_desc_covered = true;
                        break;
                    }
                }
            }
            if !any_desc_covered && !fn_word_covered {
                if let Some(layout) = fn_data_layout {
                    desc_fallback_checks.push(DescFallbackCheck::FnDataLayout(layout));
                } else if !fn_props_views.is_empty() {
                    desc_fallback_checks.push(DescFallbackCheck::FnPropsView(fn_props_views.clone()));
                }
            }
        }

        // Resolve every live described `(id, dty)` once at build time to its
        // single highest-priority `DescTarget` following exact existing order.
        let resolved_descs: Vec<(i64, Option<DescTarget>)> = if desc_tag.is_some() {
            let resolve_view = |dty: &Ty| -> Option<(ViewTarget, u32)> {
                let cidx = view_candidates.iter().position(|(cand, _, _)| match cand {
                    Ty::Class(c) => matches!(
                        dty,
                        Ty::Class(k) if k == c || crate::infer::Infer::derives_from(self.a, k, c)
                    ),
                    other => other == dty,
                })?;
                let (cand, view, needs_boxed) = &view_candidates[cidx];
                let use_boxed = (*needs_boxed || matches!(cand, Ty::Shape(_)) || is_plain_fn(cand))
                    && self.a.shapes[*view as usize].index_value.is_none();
                let target = if use_boxed { ViewTarget::Boxed(*view) } else { ViewTarget::Typed(cidx) };
                Some((target, *view))
            };
            let resolve_desc = |dty: &Ty| -> Option<DescTarget> {
                // Tier 1: exact `Ty::Fn` match when union has multiple function members.
                for &ord_idx in &tier1_fns {
                    if *dty == *ordered[ord_idx].inner() {
                        return Some(DescTarget::FnExact(ord_idx));
                    }
                }
                // Tier 2: same-arity `Ty::Fn` match when function members differ in arity.
                if let Ty::Fn(dsig) = dty {
                    let d_fixed = dsig.params.len() - usize::from(dsig.rest);
                    for &(ord_idx, ref target, target_fixed) in &tier2_fns {
                        if d_fixed == target_fixed
                            && (*dty == *ordered[ord_idx].inner()
                                || self.fn_unbox_delta_matches(target, &[0], std::slice::from_ref(dty)))
                        {
                            return Some(DescTarget::FnSameArity(ord_idx));
                        }
                    }
                }
                // Phase 3: `ordered` described members (narrower-first).
                for &ord_idx in &ordered_desc {
                    let member = ordered[ord_idx].inner();
                    let matched = match member {
                        Ty::Fn(target) => {
                            if one_fn_member {
                                crate::ty::type_of_name(dty) == "function"
                            } else {
                                matches!(dty, Ty::Fn(_))
                                    && (*dty == *member
                                        || self.fn_unbox_delta_matches(
                                            target,
                                            &[0],
                                            std::slice::from_ref(dty),
                                        ))
                            }
                        }
                        Ty::Class(c) => matches!(
                            dty,
                            Ty::Class(k) if crate::infer::Infer::derives_from(self.a, k, c)
                        ),
                        other if crate::ty::boxable(other) => {
                            let want_b = match other {
                                Ty::FormData(_) => Ty::FormData(0),
                                o => o.clone(),
                            };
                            crate::ty::is_builtin_instance(dty, &want_b)
                                || matches!(
                                    (dty, &want_b),
                                    (Ty::Shape(x), Ty::Shape(y)) if self.a.same_shape_layout(*x, *y)
                                )
                        }
                        _ => true,
                    };
                    if matched {
                        return Some(DescTarget::Ordered(ord_idx));
                    }
                }
                // Phase 4/7: rank structural `Ty::Shape` (`BoxedLayout`) and
                // `Ty::Iface` (`ProtoClass` / `View`) candidates by structural
                // specificity so an all-optional shape does not shadow an
                // interface with required fields. Ties keep `BoxedLayout` first.
                let boxed_match = boxed
                    .iter()
                    .position(|(cand, _)| cand == dty)
                    .map(|cidx| (cidx, boxed[cidx].1.clone()))
                    .or_else(|| {
                        let Ty::Class(k) = dty else { return None };
                        boxed.iter().enumerate().find_map(|(cidx, (cand, matched))| {
                            let Ty::Class(c) = cand else { return None };
                            if !crate::infer::Infer::derives_from(self.a, k, c) {
                                return None;
                            }
                            let filtered: Vec<u32> = matched
                                .iter()
                                .copied()
                                .filter(|&i| self.discriminants_agree(dty, &Ty::Shape(i)))
                                .collect();
                            (!filtered.is_empty()).then_some((cidx, filtered))
                        })
                    })
                    .map(|(cidx, matched_layouts)| {
                        let best_spec = shape_specificity(matched_layouts[0]);
                        let key_cidx = (!has_record_slot).then_some(cidx);
                        (DescTarget::BoxedLayout(key_cidx, matched_layouts), best_spec)
                    });
                // Phase 5: function carrying properties read into single data layout.
                if let Some(layout) = fn_data_layout
                    && crate::ty::type_of_name(dty) == "function"
                {
                    if let Some((vt, view)) = resolve_view(dty)
                        && shape_specificity(view) > shape_specificity(layout)
                    {
                        return Some(DescTarget::View(vt));
                    }
                    return Some(DescTarget::FnDataLayout(layout));
                }
                // Phase 6: function carrying properties wrapped into interface view(s).
                if !fn_props_views.is_empty() && crate::ty::type_of_name(dty) == "function" {
                    return Some(DescTarget::FnPropsView(
                        fn_props_views.clone(),
                        resolve_view(dty).map(|(vt, _)| Box::new(vt)),
                    ));
                }
                // Phase 7a: prototype-bearing classes probed at runtime against views
                // through a shared `UnknownViews` probe (keyed only on `views` +
                // optional fallback) rather than per-class `P × V` probes and tables.
                if !proto_classes.is_empty()
                    && let Ty::Class(k) = dty
                    && proto_classes
                        .iter()
                        .any(|cls| crate::infer::Infer::derives_from(self.a, k, cls))
                {
                    if let Some((boxed_target, boxed_spec)) = boxed_match {
                        let better_views: Vec<u32> = sorted_views
                            .iter()
                            .copied()
                            .filter(|&v| {
                                shape_specificity(v) > boxed_spec && checkable_req_count(v) > 0
                            })
                            .collect();
                        if !better_views.is_empty() {
                            return Some(DescTarget::UnknownViews(
                                better_views,
                                Some(Box::new(boxed_target)),
                            ));
                        }
                        return Some(boxed_target);
                    }
                    return Some(DescTarget::UnknownViews(
                        sorted_views.clone(),
                        resolve_view(dty).map(|(vt, _)| Box::new(DescTarget::View(vt))),
                    ));
                }
                // Phase 7b: compare `BoxedLayout` and interface view candidate.
                let view_match = resolve_view(dty);
                match (boxed_match, view_match) {
                    (Some((boxed_target, boxed_spec)), Some((vt, view))) => {
                        if shape_specificity(view) > boxed_spec {
                            Some(DescTarget::View(vt))
                        } else {
                            Some(boxed_target)
                        }
                    }
                    (Some((boxed_target, _)), None) => Some(boxed_target),
                    (None, Some((vt, _))) => Some(DescTarget::View(vt)),
                    (None, None) => None,
                }
            };
            let mut out: Vec<(i64, Option<DescTarget>)> = self
                .live_described_ids()
                .map(|(id, dty)| (id, resolve_desc(dty)))
                .collect();
            if !fn_props_views.is_empty() && self.live_descs_filter.is_some() {
                let seen: HashSet<i64> = out.iter().map(|(id, _)| *id).collect();
                for (i, dty) in self
                    .described_ids_slice()
                    .iter()
                    .chain(self.fresh_descs.iter())
                    .enumerate()
                {
                    let id = i as i64;
                    if !seen.contains(&id)
                        && matches!(dty, Ty::Fn(_))
                        && let Some(target @ DescTarget::FnPropsView(_, None)) = resolve_desc(dty)
                    {
                        out.push((id, Some(target)));
                    }
                }
            }
            out
        } else {
            Vec::new()
        };

        let after_dispatch = self.fresh();
        let mut tag_arms: Vec<(Const, BlockId)> = Vec::new();
        let mut non_desc_plan: Vec<(BlockId, NonDescArm)> = Vec::new();
        for (&mtag, &ord_idx) in &non_desc_ordered {
            let bb = self.fresh();
            tag_arms.push((Const::Int(i64::from(mtag)), bb));
            non_desc_plan.push((bb, NonDescArm::Ordered(ord_idx)));
        }
        let arr_shape = Ty::Array(Arc::new(Ty::Unknown));
        if let [member] = arrays.as_slice()
            && let Some((_, arr_tag)) = self.a.slot_of(&Ty::Unknown, &arr_shape)
            && !non_desc_ordered.contains_key(&arr_tag)
        {
            let bb = self.fresh();
            tag_arms.push((Const::Int(i64::from(arr_tag)), bb));
            non_desc_plan.push((bb, NonDescArm::Container(arr_shape, (*member).clone())));
        }
        let dict_shape = Ty::Dict(Arc::new(Ty::Unknown));
        if let Some((_, dict_tag)) = self.a.slot_of(&Ty::Unknown, &dict_shape)
            && !non_desc_ordered.contains_key(&dict_tag)
        {
            if let [member] = records.as_slice() {
                let rec_spec = match member.inner() {
                    Ty::Shape(i) => shape_specificity(*i),
                    _ => (false, 0, 0, 0),
                };
                let better_views: Vec<u32> = sorted_views
                    .iter()
                    .copied()
                    .filter(|&v| shape_specificity(v) > rec_spec && checkable_req_count(v) > 0)
                    .collect();
                let bb = self.fresh();
                tag_arms.push((Const::Int(i64::from(dict_tag)), bb));
                if !better_views.is_empty() {
                    non_desc_plan.push((
                        bb,
                        NonDescArm::DictViews(better_views, Some((dict_shape, (*member).clone()))),
                    ));
                } else {
                    non_desc_plan.push((bb, NonDescArm::Container(dict_shape, (*member).clone())));
                }
            } else if !sorted_views.is_empty() {
                let bb = self.fresh();
                tag_arms.push((Const::Int(i64::from(dict_tag)), bb));
                non_desc_plan.push((bb, NonDescArm::DictViews(sorted_views.clone(), None)));
            }
        }
        let has_desc_hit = resolved_descs.iter().any(|(_, t)| t.is_some());
        let desc_bb = if let Some(dtag) = desc_tag
            && (has_desc_hit || !desc_fallback_checks.is_empty())
        {
            let bb = self.fresh();
            tag_arms.push((Const::Int(i64::from(dtag)), bb));
            Some((bb, dtag))
        } else {
            None
        };

        // Level 1: switch once on `SumTag(value)`.
        if tag_arms.is_empty() {
            self.terminate(Term::Goto(after_dispatch));
        } else {
            let held_tag = self.into_temp(RValue::SumTag(value.clone()), Ty::Num, Repr::Int);
            self.terminate(Term::Switch { scrutinee: held_tag, arms: tag_arms, default: after_dispatch });
        }

        // Emit non-Described tag arms (`Num`, `Bool`, `Str`, `Array`, `Dict`).
        let emit_container = |b: &mut Self, shape: Ty, member: Ty| -> R<()> {
            let built = match member.inner() {
                // Cells read as cells: the container itself, as `x as T`
                // keeps it.
                Ty::Array(elem) | Ty::Dict(elem) if matches!(**elem, Ty::Unknown | Ty::Any) => {
                    let raw = b.sum_get(&Ty::Unknown, &shape, value.clone());
                    b.into_temp(raw, shape, Repr::F64)
                }
                Ty::Array(_) => b.unknown_container_as(value, member.inner())?,
                Ty::Tuple(items) => {
                    let source = b.sum_get(&Ty::Unknown, &shape, value.clone());
                    let source = b.into_temp(source, shape, Repr::F64);
                    b.array_tuple(&source, &Ty::Unknown, items)?
                }
                Ty::Dict(_) => b.unknown_container_as(value, member.inner())?,
                Ty::Shape(i) => b.unknown_shape_as(value, *i)?,
                _ => unreachable!("filtered above"),
            };
            let (rv, _, _) = b.convert(RValue::Use(built), member.inner().clone(), Repr::F64, want, wr);
            b.emit(StmtKind::Assign(Place::Local(out), rv));
            b.terminate(Term::Goto(join));
            Ok(())
        };
        for (bb, arm) in non_desc_plan {
            self.start(bb);
            match arm {
                NonDescArm::Ordered(ord_idx) => {
                    let member = &ordered[ord_idx];
                    let held = if member.is_num() {
                        Repr::F64
                    } else if member.is_bool() {
                        Repr::Int
                    } else {
                        wr
                    };
                    let (rv, got, repr) =
                        self.convert_unguarded(RValue::Use(value.clone()), Ty::Unknown, Repr::F64, member, held);
                    let (rv, _, _) = self.convert(rv, got, repr, want, wr);
                    self.emit(StmtKind::Assign(Place::Local(out), rv));
                    self.terminate(Term::Goto(join));
                }
                NonDescArm::Container(shape, member) => emit_container(self, shape, member)?,
                NonDescArm::DictViews(views, fallback) => {
                    let miss_target = if fallback.is_some() { self.fresh() } else { after_dispatch };
                    let dict_ty = Ty::Dict(Arc::new(Ty::Unknown));
                    let raw = self.sum_get(&Ty::Unknown, &dict_ty, value.clone());
                    let dict = self.into_temp(raw, dict_ty.clone(), Repr::F64);
                    let view_plans: Vec<ViewProbePlan> = views
                        .iter()
                        .map(|&view| {
                            let req_fields = self.view_req_fields(view, false);
                            let min_own_keys =
                                req_fields.iter().filter(|(n, _)| !is_obj_proto_name(n)).count();
                            ViewProbePlan { view, req_fields, min_own_keys }
                        })
                        .collect();
                    let global_min_keys =
                        view_plans.iter().map(|p| p.min_own_keys).min().unwrap_or(0);
                    let proven_min = if global_min_keys >= 2 {
                        let can_any = self.rt_call(
                            "ts_map_can_match_keys",
                            vec![
                                dict.clone(),
                                Operand::Const(Const::Int(global_min_keys as i64)),
                            ],
                            Ty::Num,
                            Repr::Int,
                        );
                        let can_any = self.into_temp(can_any, Ty::Num, Repr::Int);
                        let can_any_bool = self.into_temp(
                            RValue::Binary(BinOp::Ne, can_any, Operand::Const(Const::Int(0))),
                            Ty::Bool,
                            Repr::Int,
                        );
                        let check_views = self.fresh();
                        self.terminate(Term::If {
                            cond: can_any_bool,
                            then: check_views,
                            else_: miss_target,
                        });
                        self.start(check_views);
                        global_min_keys
                    } else {
                        0
                    };
                    let mut i = 0;
                    let mut closed_dict = false;
                    while i < view_plans.len() {
                        if let Some((disc_field, run_end)) = Self::find_str_disc_run(&view_plans, i) {
                            let is_last = run_end == view_plans.len();
                            let after_run = if is_last { miss_target } else { self.fresh() };
                            let disc_key = Operand::Const(Const::Str(self.intern(&disc_field)));
                            let has_rv =
                                self.object_has_property(dict.clone(), &dict_ty, disc_key.clone(), true)?;
                            let has = self.into_temp(has_rv, Ty::Bool, Repr::Int);
                            let read_bb = self.fresh();
                            self.terminate(Term::If { cond: has, then: read_bb, else_: after_run });
                            self.start(read_bb);
                            let val_rv = self.record_value(dict.clone(), disc_key);
                            let val = self.into_temp(val_rv, Ty::Unknown, Repr::F64);
                            if let Some(is_str) = self.narrow_test(&val, &Ty::Unknown, &Ty::Str) {
                                let is_s_bb = self.fresh();
                                self.terminate(Term::If { cond: is_str, then: is_s_bb, else_: after_run });
                                self.start(is_s_bb);
                                let (s_rv, _, _) = self.convert_unguarded(
                                    RValue::Use(val),
                                    Ty::Unknown,
                                    Repr::F64,
                                    &Ty::Str,
                                    Repr::F64,
                                );
                                let s_op = self.materialise(s_rv, Ty::Str, Repr::F64);
                                let mut groups: Vec<(String, Vec<usize>)> = Vec::new();
                                let mut group_idx: HashMap<String, usize> = HashMap::default();
                                for (idx, plan) in view_plans.iter().enumerate().take(run_end).skip(i) {
                                    let tag = Self::str_lit_for(&plan.req_fields, &disc_field)
                                        .expect("run member carries string discriminant")
                                        .to_string();
                                    let slot = *group_idx.entry(tag.clone()).or_insert_with(|| {
                                        let s = groups.len();
                                        groups.push((tag, Vec::new()));
                                        s
                                    });
                                    groups[slot].1.push(idx);
                                }
                                self.switch_str_discriminant(&s_op, groups, after_run, |b, bucket| {
                                    let mut bucket_closed = false;
                                    for (b_pos, &pidx) in bucket.iter().enumerate() {
                                        let plan = &view_plans[pidx];
                                        let iface = Ty::Iface(plan.view);
                                        let remaining: Vec<&(String, Option<Ty>)> = plan
                                            .req_fields
                                            .iter()
                                            .filter(|(n, _)| *n != disc_field)
                                            .collect();
                                        let needs_min =
                                            plan.min_own_keys >= 2 && plan.min_own_keys > proven_min;
                                        if remaining.is_empty() && !needs_min {
                                            let (rv, _, _) = b.witness(
                                                RValue::Use(dict.clone()),
                                                dict_ty.clone(),
                                                Repr::F64,
                                                plan.view,
                                                &iface,
                                                Repr::F64,
                                            );
                                            let (rv, _, _) = b.convert(rv, iface, Repr::F64, want, wr);
                                            b.emit(StmtKind::Assign(Place::Local(out), rv));
                                            b.terminate(Term::Goto(join));
                                            bucket_closed = true;
                                            break;
                                        }
                                        let next_in_bucket = if b_pos + 1 == bucket.len() {
                                            after_run
                                        } else {
                                            b.fresh()
                                        };
                                        if needs_min {
                                            let can = b.rt_call(
                                                "ts_map_can_match_keys",
                                                vec![
                                                    dict.clone(),
                                                    Operand::Const(Const::Int(plan.min_own_keys as i64)),
                                                ],
                                                Ty::Num,
                                                Repr::Int,
                                            );
                                            let can = b.into_temp(can, Ty::Num, Repr::Int);
                                            let can_bool = b.into_temp(
                                                RValue::Binary(BinOp::Ne, can, Operand::Const(Const::Int(0))),
                                                Ty::Bool,
                                                Repr::Int,
                                            );
                                            let next_check = b.fresh();
                                            b.terminate(Term::If {
                                                cond: can_bool,
                                                then: next_check,
                                                else_: next_in_bucket,
                                            });
                                            b.start(next_check);
                                        }
                                        for (name, lit) in remaining {
                                            let key = Operand::Const(Const::Str(b.intern(name)));
                                            let has_rv = b.object_has_property(
                                                dict.clone(),
                                                &dict_ty,
                                                key.clone(),
                                                true,
                                            )?;
                                            let has = b.into_temp(has_rv, Ty::Bool, Repr::Int);
                                            let next_check = b.fresh();
                                            b.terminate(Term::If {
                                                cond: has,
                                                then: next_check,
                                                else_: next_in_bucket,
                                            });
                                            b.start(next_check);
                                            if let Some(lit_ty) = lit {
                                                let val_rv = b.record_value(dict.clone(), key);
                                                let val = b.into_temp(val_rv, Ty::Unknown, Repr::F64);
                                                b.emit_unknown_lit_check(val, lit_ty, next_in_bucket);
                                            }
                                        }
                                        let (rv, _, _) = b.witness(
                                            RValue::Use(dict.clone()),
                                            dict_ty.clone(),
                                            Repr::F64,
                                            plan.view,
                                            &iface,
                                            Repr::F64,
                                        );
                                        let (rv, _, _) = b.convert(rv, iface, Repr::F64, want, wr);
                                        b.emit(StmtKind::Assign(Place::Local(out), rv));
                                        b.terminate(Term::Goto(join));
                                        if b_pos + 1 != bucket.len() {
                                            b.start(next_in_bucket);
                                        } else {
                                            bucket_closed = true;
                                        }
                                    }
                                    if !bucket_closed {
                                        b.terminate(Term::Goto(after_run));
                                    }
                                    Ok(())
                                })?;
                            } else {
                                self.terminate(Term::Goto(after_run));
                            }
                            i = run_end;
                            if is_last {
                                closed_dict = true;
                                break;
                            }
                            self.start(after_run);
                            continue;
                        }
                        let plan = &view_plans[i];
                        let iface = Ty::Iface(plan.view);
                        if plan.req_fields.is_empty() {
                            let (rv, _, _) = self.witness(
                                RValue::Use(dict.clone()),
                                dict_ty.clone(),
                                Repr::F64,
                                plan.view,
                                &iface,
                                Repr::F64,
                            );
                            let (rv, _, _) = self.convert(rv, iface, Repr::F64, want, wr);
                            self.emit(StmtKind::Assign(Place::Local(out), rv));
                            self.terminate(Term::Goto(join));
                            closed_dict = true;
                            break;
                        }
                        let is_last = i + 1 == view_plans.len();
                        let miss = if is_last { miss_target } else { self.fresh() };
                        if plan.min_own_keys >= 2 && plan.min_own_keys > proven_min {
                            let can = self.rt_call(
                                "ts_map_can_match_keys",
                                vec![
                                    dict.clone(),
                                    Operand::Const(Const::Int(plan.min_own_keys as i64)),
                                ],
                                Ty::Num,
                                Repr::Int,
                            );
                            let can = self.into_temp(can, Ty::Num, Repr::Int);
                            let can_bool = self.into_temp(
                                RValue::Binary(BinOp::Ne, can, Operand::Const(Const::Int(0))),
                                Ty::Bool,
                                Repr::Int,
                            );
                            let next_check = self.fresh();
                            self.terminate(Term::If {
                                cond: can_bool,
                                then: next_check,
                                else_: miss,
                            });
                            self.start(next_check);
                        }
                        for (name, lit) in &plan.req_fields {
                            let key = Operand::Const(Const::Str(self.intern(name)));
                            let has_rv = self.object_has_property(dict.clone(), &dict_ty, key.clone(), true)?;
                            let has = self.into_temp(has_rv, Ty::Bool, Repr::Int);
                            let next_check = self.fresh();
                            self.terminate(Term::If { cond: has, then: next_check, else_: miss });
                            self.start(next_check);
                            if let Some(lit_ty) = lit {
                                let val_rv = self.record_value(dict.clone(), key);
                                let val = self.into_temp(val_rv, Ty::Unknown, Repr::F64);
                                self.emit_unknown_lit_check(val, lit_ty, miss);
                            }
                        }
                        let (rv, _, _) = self.witness(
                            RValue::Use(dict.clone()),
                            dict_ty.clone(),
                            Repr::F64,
                            plan.view,
                            &iface,
                            Repr::F64,
                        );
                        let (rv, _, _) = self.convert(rv, iface, Repr::F64, want, wr);
                        self.emit(StmtKind::Assign(Place::Local(out), rv));
                        self.terminate(Term::Goto(join));
                        i += 1;
                        if is_last {
                            closed_dict = true;
                            break;
                        }
                        self.start(miss);
                    }
                    if !closed_dict {
                        self.terminate(Term::Goto(miss_target));
                    }
                    if let Some((fb_shape, fb_member)) = fallback {
                        self.start(miss_target);
                        emit_container(self, fb_shape, fb_member)?;
                    }
                }
            }
        }

        // Level 2: inside `Described`, read `DescId` once and dispatch through
        // one unified `Term::Switch` with shared target arm blocks.
        if let Some((dbb, dtag)) = desc_bb {
            let emit_layout_arm = |b: &mut Self,
                                   value: &Operand,
                                   candidate: Option<&Ty>,
                                   matched: &[u32],
                                   out: LocalId,
                                   want: &Ty,
                                   wr: Repr,
                                   join: BlockId|
             -> R<()> {
                let emit_one = |b: &mut Self, layout: u32, object: Option<&Operand>| -> R<()> {
                    let built = if has_record_slot {
                        b.unknown_shape_as(value, layout)?
                    } else if let (Some(obj), Some(cand)) = (object, candidate) {
                        b.object_shape(obj, cand, layout)?
                    } else {
                        b.unknown_shape_as(value, layout)?
                    };
                    let (rv, _, _) = b.convert(RValue::Use(built), b.a.shape_ty(layout), Repr::F64, want, wr);
                    b.emit(StmtKind::Assign(Place::Local(out), rv));
                    b.terminate(Term::Goto(join));
                    Ok(())
                };
                let object = candidate.filter(|_| !has_record_slot).map(|cand| {
                    let raw = RValue::SumGet {
                        value: value.clone(),
                        ty: cand.clone(),
                        slot: crate::ty::SumSlot::Desc,
                    };
                    b.into_temp(raw, cand.clone(), Repr::F64)
                });
                if matched.len() == 1 {
                    return emit_one(b, matched[0], object.as_ref());
                }
                // Multiple layouts match this candidate (e.g. `IteratorYieldResult`
                // vs `IteratorReturnResult` for `{ done: boolean, value: unknown }`):
                // test each layout's literal discriminant fields at runtime before
                // committing to that layout.
                let last = matched.len() - 1;
                for (idx, &layout) in matched.iter().enumerate() {
                    if idx == last {
                        return emit_one(b, layout, object.as_ref());
                    }
                    let lits: Vec<(String, Ty)> = b.a.shapes[layout as usize]
                        .fields
                        .iter()
                        .filter(|f| matches!(f.ty.inner(), Ty::BoolLit(_) | Ty::StrLit(_) | Ty::NumSet(_)))
                        .map(|f| (f.name.clone(), f.ty.inner().clone()))
                        .collect();
                    if lits.is_empty() {
                        return emit_one(b, layout, object.as_ref());
                    }
                    let miss = b.fresh();
                    for (fname, lit_ty) in &lits {
                        let getter = b.property_getter(&Ty::Unknown)?;
                        let key = Operand::Const(Const::Str(b.intern(fname)));
                        let read_rv = RValue::Call {
                            func: Callee::Static(getter),
                            args: vec![value.clone(), key, Operand::Const(Const::Int(1))],
                        };
                        let val = b.into_temp(read_rv, Ty::Unknown, Repr::F64);
                        match lit_ty {
                            Ty::BoolLit(expected) => {
                                if let Some(is_bool) = b.narrow_test(&val, &Ty::Unknown, &Ty::Bool) {
                                    let is_b = b.fresh();
                                    b.terminate(Term::If { cond: is_bool, then: is_b, else_: miss });
                                    b.start(is_b);
                                    let (brv, _, _) = b.convert_unguarded(
                                        RValue::Use(val),
                                        Ty::Unknown,
                                        Repr::F64,
                                        &Ty::Bool,
                                        Repr::Int,
                                    );
                                    let b_op = b.materialise(brv, Ty::Bool, Repr::Int);
                                    let eq = b.into_temp(
                                        RValue::Binary(BinOp::Eq, b_op, Operand::Const(Const::Bool(*expected))),
                                        Ty::Bool,
                                        Repr::Int,
                                    );
                                    let ok = b.fresh();
                                    b.terminate(Term::If { cond: eq, then: ok, else_: miss });
                                    b.start(ok);
                                }
                            }
                            Ty::StrLit(expected) => {
                                if let Some(is_str) = b.narrow_test(&val, &Ty::Unknown, &Ty::Str) {
                                    let is_s = b.fresh();
                                    b.terminate(Term::If { cond: is_str, then: is_s, else_: miss });
                                    b.start(is_s);
                                    let (srv, _, _) = b.convert_unguarded(
                                        RValue::Use(val),
                                        Ty::Unknown,
                                        Repr::F64,
                                        &Ty::Str,
                                        Repr::F64,
                                    );
                                    let s_op = b.materialise(srv, Ty::Str, Repr::F64);
                                    let exp = Operand::Const(Const::Str(b.intern(expected)));
                                    let eq_rv = b.rt_call("ts_str_eq", vec![s_op, exp], Ty::Bool, Repr::Int);
                                    let eq = b.into_temp(eq_rv, Ty::Bool, Repr::Int);
                                    let ok = b.fresh();
                                    b.terminate(Term::If { cond: eq, then: ok, else_: miss });
                                    b.start(ok);
                                }
                            }
                            Ty::NumSet(nums) if nums.len() == 1 => {
                                if let Some(is_num) = b.narrow_test(&val, &Ty::Unknown, &Ty::Num) {
                                    let is_n = b.fresh();
                                    b.terminate(Term::If { cond: is_num, then: is_n, else_: miss });
                                    b.start(is_n);
                                    let (nrv, _, _) = b.convert_unguarded(
                                        RValue::Use(val),
                                        Ty::Unknown,
                                        Repr::F64,
                                        &Ty::Num,
                                        Repr::F64,
                                    );
                                    let n_op = b.materialise(nrv, Ty::Num, Repr::F64);
                                    let eq = b.into_temp(
                                        RValue::Binary(
                                            BinOp::Eq,
                                            n_op,
                                            Operand::Const(Const::F64((nums[0] as f64).to_bits())),
                                        ),
                                        Ty::Bool,
                                        Repr::Int,
                                    );
                                    let ok = b.fresh();
                                    b.terminate(Term::If { cond: eq, then: ok, else_: miss });
                                    b.start(ok);
                                }
                            }
                            _ => {}
                        }
                    }
                    emit_one(b, layout, object.as_ref())?;
                    b.start(miss);
                }
                Ok(())
            };

            let mut target_blocks: HashMap<DescTarget, BlockId> = HashMap::default();
            let mut target_plan: std::collections::VecDeque<(BlockId, DescTarget)> =
                std::collections::VecDeque::new();
            let enqueue = |b: &mut Self,
                           blocks: &mut HashMap<DescTarget, BlockId>,
                           plan: &mut std::collections::VecDeque<(BlockId, DescTarget)>,
                           target: DescTarget|
             -> BlockId {
                *blocks.entry(target.clone()).or_insert_with(|| {
                    let bb = b.fresh();
                    plan.push_back((bb, target));
                    bb
                })
            };

            let has_fallback = !desc_fallback_checks.is_empty();
            let desc_default = if has_fallback { self.fresh() } else { after_dispatch };
            let mut desc_arms: Vec<(Const, BlockId)> = Vec::new();
            for (id, maybe_target) in resolved_descs {
                if let Some(target) = maybe_target {
                    let arm_bb = enqueue(self, &mut target_blocks, &mut target_plan, target);
                    desc_arms.push((Const::Int(id), arm_bb));
                } else if has_fallback {
                    // Live described types proven to match nothing bypass
                    // `desc_default` in O(1) directly to `after_dispatch`.
                    desc_arms.push((Const::Int(id), after_dispatch));
                }
            }

            self.start(dbb);
            if desc_arms.is_empty() {
                self.terminate(Term::Goto(desc_default));
            } else {
                let id = self.into_temp(RValue::DescId(value.clone()), Ty::Num, Repr::Int);
                self.terminate(Term::Switch { scrutinee: id, arms: desc_arms, default: desc_default });
            }

            // Emit cold `desc_default` fallback for any descriptor that was not
            // yet in `live_described_ids()` when this helper was built.
            if has_fallback {
                self.start(desc_default);
                let mut closed_default = false;
                for check in desc_fallback_checks {
                    match check {
                        DescFallbackCheck::Ordered(ord_idx, Some(ask)) => {
                            let target_bb =
                                enqueue(self, &mut target_blocks, &mut target_plan, DescTarget::Ordered(ord_idx));
                            let is = self.into_temp(
                                RValue::DescIs { value: value.clone(), ask, tag: dtag },
                                Ty::Bool,
                                Repr::Int,
                            );
                            let next = self.fresh();
                            self.terminate(Term::If { cond: is, then: target_bb, else_: next });
                            self.start(next);
                        }
                        DescFallbackCheck::Ordered(ord_idx, None) => {
                            let target_bb =
                                enqueue(self, &mut target_blocks, &mut target_plan, DescTarget::Ordered(ord_idx));
                            self.terminate(Term::Goto(target_bb));
                            closed_default = true;
                            break;
                        }
                        DescFallbackCheck::FnDataLayout(layout) => {
                            let target_bb = enqueue(
                                self,
                                &mut target_blocks,
                                &mut target_plan,
                                DescTarget::FnDataLayout(layout),
                            );
                            let is = self.into_temp(
                                RValue::DescIs {
                                    value: value.clone(),
                                    ask: crate::mir::DescAsk::Word("function"),
                                    tag: dtag,
                                },
                                Ty::Bool,
                                Repr::Int,
                            );
                            let next = self.fresh();
                            self.terminate(Term::If { cond: is, then: target_bb, else_: next });
                            self.start(next);
                        }
                        DescFallbackCheck::FnPropsView(views) => {
                            let target_bb = enqueue(
                                self,
                                &mut target_blocks,
                                &mut target_plan,
                                DescTarget::FnPropsView(views, None),
                            );
                            let is = self.into_temp(
                                RValue::DescIs {
                                    value: value.clone(),
                                    ask: crate::mir::DescAsk::Word("function"),
                                    tag: dtag,
                                },
                                Ty::Bool,
                                Repr::Int,
                            );
                            let next = self.fresh();
                            self.terminate(Term::If { cond: is, then: target_bb, else_: next });
                            self.start(next);
                        }
                    }
                }
                if !closed_default {
                    self.terminate(Term::Goto(after_dispatch));
                }
            }

            struct SharedProbe {
                views: Vec<u32>,
                callers: Vec<(BlockId, BlockId)>,
            }
            let mut boxed_view_witness: Vec<(u32, BlockId)> = Vec::new();
            let witness_bb_for = |b: &mut Self, list: &mut Vec<(u32, BlockId)>, view: u32| -> BlockId {
                if let Some((_, bb)) = list.iter().find(|&&(v, _)| v == view) {
                    return *bb;
                }
                let bb = b.fresh();
                list.push((view, bb));
                bb
            };
            let mut shared_probe_idx: HashMap<Vec<u32>, usize> = HashMap::default();
            let mut shared_probes: Vec<SharedProbe> = Vec::new();
            let register_probe = |idx_map: &mut HashMap<Vec<u32>, usize>,
                                  list: &mut Vec<SharedProbe>,
                                  views: Vec<u32>,
                                  entry_bb: BlockId,
                                  else_bb: BlockId| {
                let slot = *idx_map.entry(views.clone()).or_insert_with(|| {
                    let s = list.len();
                    list.push(SharedProbe { views, callers: Vec::new() });
                    s
                });
                list[slot].callers.push((entry_bb, else_bb));
            };
            while let Some((arm_bb, target)) = target_plan.pop_front() {
                match target {
                    DescTarget::FnExact(ord_idx) => {
                        self.start(arm_bb);
                        let member = ordered[ord_idx].inner();
                        let got = self.tagged_member_read(&Ty::Unknown, member, value.clone(), wr);
                        let (rv, _, _) = self.convert(RValue::Use(got), member.clone(), wr, want, wr);
                        self.emit(StmtKind::Assign(Place::Local(out), rv));
                        self.terminate(Term::Goto(join));
                    }
                    DescTarget::FnSameArity(ord_idx) => {
                        self.start(arm_bb);
                        let member = &ordered[ord_idx];
                        let (rv, got, repr) =
                            self.convert_unguarded(RValue::Use(value.clone()), Ty::Unknown, Repr::F64, member, wr);
                        let (rv, _, _) = self.convert(rv, got, repr, want, wr);
                        self.emit(StmtKind::Assign(Place::Local(out), rv));
                        self.terminate(Term::Goto(join));
                    }
                    DescTarget::Ordered(ord_idx) => {
                        self.start(arm_bb);
                        let member = &ordered[ord_idx];
                        let held = if member.is_num() {
                            Repr::F64
                        } else if member.is_bool() {
                            Repr::Int
                        } else {
                            wr
                        };
                        let (rv, got, repr) =
                            self.convert_unguarded(RValue::Use(value.clone()), Ty::Unknown, Repr::F64, member, held);
                        let (rv, _, _) = self.convert(rv, got, repr, want, wr);
                        self.emit(StmtKind::Assign(Place::Local(out), rv));
                        self.terminate(Term::Goto(join));
                    }
                    DescTarget::BoxedLayout(key_cidx, matched_layouts) => {
                        self.start(arm_bb);
                        let cand = key_cidx.map(|cidx| &boxed[cidx].0);
                        emit_layout_arm(self, value, cand, &matched_layouts, out, want, wr, join)?;
                    }
                    DescTarget::FnDataLayout(layout) => {
                        self.start(arm_bb);
                        let built = self.unknown_shape_as(value, layout)?;
                        let (rv, _, _) = self.convert(RValue::Use(built), self.a.shape_ty(layout), Repr::F64, want, wr);
                        self.emit(StmtKind::Assign(Place::Local(out), rv));
                        self.terminate(Term::Goto(join));
                    }
                    DescTarget::FnPropsView(views, fallback) => {
                        self.start(arm_bb);
                        let fn_ty = Ty::Fn(Arc::new(crate::ty::FnTy::any_fn()));
                        let raw_rv = RValue::SumGet {
                            value: value.clone(),
                            ty: fn_ty.clone(),
                            slot: crate::ty::SumSlot::Desc,
                        };
                        let raw_fn = match value.local() {
                            Some(vl) => self.borrow_temp(raw_rv, fn_ty, Repr::F64, vl),
                            None => self.into_temp(raw_rv, fn_ty, Repr::F64),
                        };
                        let has_props = self.rt_call("ts_fn_has_properties", vec![raw_fn], Ty::Bool, Repr::Int);
                        let has_props = self.into_temp(has_props, Ty::Bool, Repr::Int);
                        let no_fallback = fallback.is_none();
                        let else_bb = match fallback {
                            Some(vt) => enqueue(self, &mut target_blocks, &mut target_plan, DescTarget::View(*vt)),
                            None => after_dispatch,
                        };
                        if sorted_views.len() == 1 && let [view] = views.as_slice() {
                            let yes_bb = witness_bb_for(self, &mut boxed_view_witness, *view);
                            self.terminate(Term::If { cond: has_props, then: yes_bb, else_: else_bb });
                        } else {
                            let yes_bb = self.fresh();
                            self.terminate(Term::If { cond: has_props, then: yes_bb, else_: else_bb });
                            if no_fallback && let Some(&first_view) = views.first() {
                                let probe_miss_bb = self.fresh();
                                register_probe(
                                    &mut shared_probe_idx,
                                    &mut shared_probes,
                                    views.clone(),
                                    yes_bb,
                                    probe_miss_bb,
                                );
                                self.start(probe_miss_bb);
                                self.emit_fn_props_distinguishing_probe(
                                    value,
                                    &views,
                                    first_view,
                                    &mut boxed_view_witness,
                                )?;
                            } else {
                                register_probe(&mut shared_probe_idx, &mut shared_probes, views, yes_bb, else_bb);
                            }
                        }
                    }
                    DescTarget::UnknownViews(views, fallback) => {
                        let else_bb = match fallback {
                            Some(fb) => enqueue(self, &mut target_blocks, &mut target_plan, *fb),
                            None => after_dispatch,
                        };
                        register_probe(&mut shared_probe_idx, &mut shared_probes, views, arm_bb, else_bb);
                    }
                    DescTarget::View(ViewTarget::Boxed(view)) => {
                        self.start(arm_bb);
                        let iface = Ty::Iface(view);
                        let (rv, _, _) =
                            self.witness(RValue::Use(value.clone()), Ty::Unknown, Repr::F64, view, &iface, Repr::F64);
                        let (rv, _, _) = self.convert(rv, iface, Repr::F64, want, wr);
                        self.emit(StmtKind::Assign(Place::Local(out), rv));
                        self.terminate(Term::Goto(join));
                    }
                    DescTarget::View(ViewTarget::Typed(cidx)) => {
                        self.start(arm_bb);
                        let (cand, view, _) = &view_candidates[cidx];
                        let iface = Ty::Iface(*view);
                        let raw = RValue::SumGet {
                            value: value.clone(),
                            ty: cand.clone(),
                            slot: crate::ty::SumSlot::Desc,
                        };
                        let object = self.into_temp(raw, cand.clone(), Repr::F64);
                        let (rv, _, _) =
                            self.witness(RValue::Use(object), cand.clone(), Repr::F64, *view, &iface, Repr::F64);
                        let (rv, _, _) = self.convert(rv, iface, Repr::F64, want, wr);
                        self.emit(StmtKind::Assign(Place::Local(out), rv));
                        self.terminate(Term::Goto(join));
                    }
                }
            }
            for SharedProbe { views, callers } in shared_probes {
                let mut unique_elses: Vec<BlockId> = Vec::new();
                for &(_, else_bb) in &callers {
                    if !unique_elses.contains(&else_bb) {
                        unique_elses.push(else_bb);
                    }
                }
                if callers.len() == 1 {
                    let (entry_bb, else_bb) = callers[0];
                    self.start(entry_bb);
                    self.emit_unknown_views_probe(value, &views, else_bb, &mut boxed_view_witness)?;
                } else if unique_elses.len() == 1 {
                    let else_bb = unique_elses[0];
                    let probe_bb = self.fresh();
                    for (entry_bb, _) in callers {
                        self.start(entry_bb);
                        self.terminate(Term::Goto(probe_bb));
                    }
                    self.start(probe_bb);
                    self.emit_unknown_views_probe(value, &views, else_bb, &mut boxed_view_witness)?;
                } else {
                    let probe_bb = self.fresh();
                    let miss_bb = self.fresh();
                    let miss_local = self.temp(Ty::Num, Repr::Int);
                    for (entry_bb, else_bb) in callers {
                        let slot = unique_elses
                            .iter()
                            .position(|&b| b == else_bb)
                            .expect("fallback block registered") as i64;
                        self.start(entry_bb);
                        self.emit(StmtKind::Assign(
                            Place::Local(miss_local),
                            RValue::Use(Operand::Const(Const::Int(slot))),
                        ));
                        self.terminate(Term::Goto(probe_bb));
                    }
                    self.start(probe_bb);
                    let miss_used =
                        self.emit_unknown_views_probe(value, &views, miss_bb, &mut boxed_view_witness)?;
                    self.start(miss_bb);
                    if miss_used {
                        let (&last_else, rest_elses) =
                            unique_elses.split_last().expect("multiple unique fallbacks");
                        let arms: Vec<(Const, BlockId)> = rest_elses
                            .iter()
                            .enumerate()
                            .map(|(idx, &bb)| (Const::Int(idx as i64), bb))
                            .collect();
                        self.terminate(Term::Switch {
                            scrutinee: Operand::Copy(Place::Local(miss_local)),
                            arms,
                            default: last_else,
                        });
                    } else {
                        self.terminate(Term::Unreachable);
                    }
                }
            }
            for (view, yes_bb) in boxed_view_witness {
                self.start(yes_bb);
                let iface = Ty::Iface(view);
                let (rv, _, _) =
                    self.witness(RValue::Use(value.clone()), Ty::Unknown, Repr::F64, view, &iface, Repr::F64);
                let rv = if !want.is_opt()
                    && let Some((iface_slot, iface_tag)) = self.a.slot_of(want, &iface)
                    && !matches!(iface_slot, crate::ty::SumSlot::Desc)
                {
                    let iface_op = self.materialise(rv, iface, Repr::F64);
                    RValue::SumNew {
                        value: iface_op,
                        slot: iface_slot,
                        tag: iface_tag,
                        desc: None,
                        on_stack: false,
                    }
                } else {
                    self.convert(rv, iface, Repr::F64, want, wr).0
                };
                self.emit(StmtKind::Assign(Place::Local(out), rv));
                self.terminate(Term::Goto(join));
            }
        }

        // An iterable value (array, string, Set, Map, generator, custom
        // `[Symbol.iterator]`) where the target union has an `Iterable`/`Iterator`
        // member (e.g. `Effect.forEach`'s `Iterable<A> | ((a, i) => Effect)`):
        // check `ts_val_has_iterator` and adapt via `boxed_iterator`.
        self.start(after_dispatch);
        let iters: Vec<&Ty> = members
            .iter()
            .filter(|m| {
                matches!(m.inner(), Ty::Gen(y, ..) if matches!(y.inner(), Ty::Unknown | Ty::Any))
                    || matches!(m.inner(), Ty::Iter(e) if matches!(e.inner(), Ty::Unknown | Ty::Any))
            })
            .collect();
        if let [member] = iters.as_slice() {
            let has_iter = self.rt_call("ts_val_has_iterator", vec![value.clone()], Ty::Bool, Repr::Int);
            let has_iter = self.into_temp(has_iter, Ty::Bool, Repr::Int);
            let (yes, next) = (self.fresh(), self.fresh());
            self.terminate(Term::If { cond: has_iter, then: yes, else_: next });
            self.start(yes);
            let boxed_it = self.boxed_iterator(value.clone())?;
            let target_inner = member.inner().clone();
            let (adapted, adapted_ty, adapted_r) = match &target_inner {
                Ty::Iter(_) => (RValue::Use(boxed_it), target_inner, Repr::F64),
                _ => self.convert(RValue::Use(boxed_it), Ty::Iter(Arc::new(Ty::Any)), Repr::F64, &target_inner, Repr::F64),
            };
            let (rv, _, _) = self.convert(adapted, adapted_ty, adapted_r, want, wr);
            self.emit(StmtKind::Assign(Place::Local(out), rv));
            self.terminate(Term::Goto(join));
            self.start(next);
        }
        let refuse = self.rt_call("ts_unknown_cast", vec![], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(refuse));
        self.terminate(Term::Unreachable);
        self.start(join);
        Ok((RValue::Use(Operand::Copy(Place::Local(out))), want.clone(), wr))
    }

    pub(in crate::build) fn narrowed_slot(&mut self, load: RValue, want: &Ty, repr: Repr) -> R<Operand> {
        let (rv, got, r) = self.checked_narrow(load, Ty::Unknown, Repr::F64, want)?;
        let (rv, got, r) = self.convert(rv, got, r, want, repr);
        Ok(self.materialise(rv, got, r))
    }

    pub(in crate::build) fn array_typed(&mut self, array: &Operand, elem: &Ty) -> R<Operand> {
        let Some(base) = array.local() else {
            return err(self.file, self.span, "this array is not supported yet in the MIR builder");
        };
        self.array_read(array, elem, |_, index| RValue::Load(Place::Index { base, index: Box::new(index) }))
    }

    /// A new array of `elem`, each element the `unknown` that `read` answers
    /// for its index, narrowed.
    fn array_read(
        &mut self,
        array: &Operand,
        elem: &Ty,
        mut read: impl FnMut(&mut Self, Operand) -> RValue,
    ) -> R<Operand> {
        let repr = self.elem_r(elem);
        let arr_ty = Ty::Array(Arc::new(elem.clone()));
        let (size, _) = elem.layout(repr, self.a.target);
        if !matches!(elem, Ty::Void | Ty::Never) && size > 0 {
            let len = self.into_temp(RValue::Len(array.clone()), Ty::Num, Repr::Int);
            let seed = self.rt_call(
                "ts_array_new",
                vec![
                    Operand::Const(Const::Int(size as i64)),
                    len.clone(),
                    elem_ops_operand(elem),
                ],
                arr_ty.clone(),
                Repr::F64,
            );
            let out = self.into_temp(seed, arr_ty, Repr::F64);
            let obase = out.local().expect("`into_temp` answers a local");
            let i = self.temp(Ty::Num, Repr::Int);
            self.emit(StmtKind::Assign(
                Place::Local(i),
                RValue::Use(Operand::Const(Const::Int(0))),
            ));
            let head = self.fresh();
            let body = self.fresh();
            let done = self.fresh();
            self.terminate(Term::Goto(head));
            self.start(head);
            let more = self.into_temp(
                RValue::Binary(BinOp::Lt, Operand::Copy(Place::Local(i)), len),
                Ty::Bool,
                Repr::Int,
            );
            self.terminate(Term::If { cond: more, then: body, else_: done });
            self.start(body);
            let cur = Operand::Copy(Place::Local(i));
            let load = read(self, cur.clone());
            let value = self.narrowed_slot(load, elem, repr)?;
            self.emit(StmtKind::Assign(
                Place::Index { base: obase, index: Box::new(cur.clone()) },
                RValue::Use(value),
            ));
            self.emit(StmtKind::Assign(
                Place::Local(i),
                RValue::Binary(BinOp::Add, cur, Operand::Const(Const::Int(1))),
            ));
            self.terminate(Term::Goto(head));
            self.start(done);
            return Ok(out);
        }
        let out = self.into_temp(
            RValue::Array { elem: elem.clone(), elem_repr: repr, items: Vec::new(), on_stack: false },
            arr_ty,
            Repr::F64,
        );
        self.each_index(array, |b, index| {
            let load = read(b, index);
            let value = b.narrowed_slot(load, elem, repr)?;
            b.push_array(&out, value, elem, repr);
            Ok(())
        })?;
        Ok(out)
    }

    /// Whether `to` is represented as a single LLVM `ptr` slot in arrays so it
    /// can be backed by a live `TS_ARRAY_VIEW` (`void *` read/write callbacks)
    /// preserving array identity and in-place mutations across typed views.
    pub(in crate::build) fn is_ptr_array_elem(&self, to: &Ty) -> bool {
        !matches!(to, Ty::Void | Ty::Never) && to.ll_repr(self.elem_r(to)) == "ptr"
    }

    /// A live coercing view of `array` (held as `from[]`) exposed as `to[]`,
    /// preserving array identity so in-place mutations (`push`, `splice`,
    /// index stores, etc.) update the backing array directly.
    pub(in crate::build) fn array_view(&mut self, array: &Operand, from: &Ty, to: &Ty) -> R<Operand> {
        self.adapted_array_targets.insert(to.clone());
        let key = (from.clone(), to.clone());
        let (read_name, write_name) = if let Some(pair) = self.array_views.get(&key) {
            pair.clone()
        } else {
            let id = self.array_views.len();
            let read_name = format!("ts.aview.get.{id}");
            let write_name = format!("ts.aview.set.{id}");
            self.array_views.insert(key, (read_name.clone(), write_name.clone()));
            if self.defer_witnesses {
                self.defer_helper(crate::build::DeferredHelper::ArrayViewGet {
                    name: read_name.clone(),
                    from: from.clone(),
                    to: to.clone(),
                });
                self.defer_helper(crate::build::DeferredHelper::ArrayViewSet {
                    name: write_name.clone(),
                    from: from.clone(),
                    to: to.clone(),
                });
            } else {
                let gb = self.build_array_view_get(&read_name, from, to)?;
                self.extra.push(gb);
                let sb = self.build_array_view_set(&write_name, from, to)?;
                self.extra.push(sb);
            }
            (read_name, write_name)
        };
        let out_ty = Ty::Array(Arc::new(to.clone()));
        let rv = self.rt_call(
            "ts_array_view_new",
            vec![
                array.clone(),
                Operand::Const(Const::FnRef(read_name)),
                Operand::Const(Const::FnRef(write_name)),
                super::elem_ops_operand(to),
            ],
            out_ty.clone(),
            Repr::F64,
        );
        Ok(self.into_temp(rv, out_ty, Repr::F64))
    }

    pub(in crate::build) fn build_array_view_get(&mut self, name: &str, from: &Ty, to: &Ty) -> R<Body> {
        let from_repr = self.elem_r(from);
        let to_repr = self.elem_r(to);
        let saved = self.swap_out();
        let saved_unwind = std::mem::take(&mut self.unwind_entry);
        let saved_span = self.span;
        self.body = Body::new(name.to_string(), (to.clone(), to_repr));
        self.body.small = true;
        let backing = self.body.new_local(Ty::Array(Arc::new(from.clone())), Repr::F64, None);
        let index = self.body.new_local(Ty::Num, Repr::Int, None);
        self.body.params.extend([backing, index]);
        let entry = self.fresh();
        self.start_entry(entry);
        let held = self.into_temp(
            RValue::Load(Place::Index {
                base: backing,
                index: Box::new(Operand::Copy(Place::Local(index))),
            }),
            from.clone(),
            from_repr,
        );
        let (rv, t, r) = self.adapt_one(RValue::Use(held), from.clone(), to, to_repr);
        let val = self.materialise(rv, t, r);
        self.terminate(Term::Return(Some(val)));
        let body = std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int)));
        self.unwind_entry = saved_unwind;
        self.span = saved_span;
        self.swap_in(saved);
        Ok(body)
    }

    pub(in crate::build) fn build_array_view_set(&mut self, name: &str, from: &Ty, to: &Ty) -> R<Body> {
        let from_repr = self.elem_r(from);
        let to_repr = self.elem_r(to);
        let saved = self.swap_out();
        let saved_unwind = std::mem::take(&mut self.unwind_entry);
        let saved_span = self.span;
        self.body = Body::new(name.to_string(), (Ty::Void, Repr::Int));
        self.body.small = true;
        let backing = self.body.new_local(Ty::Array(Arc::new(from.clone())), Repr::F64, None);
        let index = self.body.new_local(Ty::Num, Repr::Int, None);
        let val = self.body.new_local(to.clone(), to_repr, None);
        self.body.params.extend([backing, index, val]);
        let entry = self.fresh();
        self.start_entry(entry);
        let (rv, t, r) = self.adapt_one(RValue::Use(Operand::Copy(Place::Local(val))), to.clone(), from, from_repr);
        let conv = self.materialise(rv, t, r);
        let back_op = Operand::Copy(Place::Local(backing));
        let idx_op = Operand::Copy(Place::Local(index));
        let is_push = self.into_temp(
            RValue::Binary(BinOp::Eq, idx_op.clone(), Operand::Const(Const::Int(-1))),
            Ty::Bool,
            Repr::Int,
        );
        let (push_bb, not_push, unshift_bb, not_unshift, insert_bb, store_bb, grow_bb, write_bb, done_bb) = (
            self.fresh(),
            self.fresh(),
            self.fresh(),
            self.fresh(),
            self.fresh(),
            self.fresh(),
            self.fresh(),
            self.fresh(),
            self.fresh(),
        );
        self.terminate(Term::If { cond: is_push, then: push_bb, else_: not_push });

        self.start(push_bb);
        self.push_array(&back_op, conv.clone(), from, from_repr);
        self.terminate(Term::Goto(done_bb));

        self.start(not_push);
        let is_unshift = self.into_temp(
            RValue::Binary(BinOp::Eq, idx_op.clone(), Operand::Const(Const::Int(-2))),
            Ty::Bool,
            Repr::Int,
        );
        self.terminate(Term::If { cond: is_unshift, then: unshift_bb, else_: not_unshift });

        self.start(unshift_bb);
        self.unshift_one(&back_op, conv.clone(), from, from_repr);
        self.terminate(Term::Goto(done_bb));

        self.start(not_unshift);
        let is_insert = self.into_temp(
            RValue::Binary(BinOp::Le, idx_op.clone(), Operand::Const(Const::Int(-3))),
            Ty::Bool,
            Repr::Int,
        );
        self.terminate(Term::If { cond: is_insert, then: insert_bb, else_: store_bb });

        self.start(insert_bb);
        let at_i = self.into_temp(
            RValue::Binary(BinOp::Sub, Operand::Const(Const::Int(-3)), idx_op.clone()),
            Ty::Num,
            Repr::Int,
        );
        let at_f = self.into_temp(RValue::Cast { op: CastOp::IntToF64, val: at_i }, Ty::Num, Repr::F64);
        let slot = self.slot_temp(from.clone(), from_repr, &back_op);
        let ins = self.rt_call("ts_array_insert_slot", vec![back_op.clone(), at_f], from.clone(), from_repr);
        self.emit(StmtKind::Assign(Place::Local(slot), ins));
        self.emit(StmtKind::Assign(Place::Cell(slot), RValue::Use(conv.clone())));
        self.terminate(Term::Goto(done_bb));

        self.start(store_bb);
        if matches!(from, Ty::Unknown | Ty::Any) && self.widened_array(backing) {
            let call = self.rt_call("ts_array_store_unknown", vec![back_op, idx_op, conv], Ty::Void, Repr::Int);
            self.emit(StmtKind::Eval(call));
            self.terminate(Term::Goto(done_bb));
        } else {
            let len = self.into_temp(RValue::Len(back_op.clone()), Ty::Num, Repr::Int);
            let in_bounds = self.into_temp(RValue::Binary(BinOp::Lt, idx_op.clone(), len), Ty::Bool, Repr::Int);
            self.terminate(Term::If { cond: in_bounds, then: write_bb, else_: grow_bb });

            self.start(write_bb);
            self.emit(StmtKind::Assign(
                Place::Index { base: backing, index: Box::new(idx_op) },
                RValue::Use(conv.clone()),
            ));
            self.terminate(Term::Goto(done_bb));

            self.start(grow_bb);
            self.push_array(&back_op, conv, from, from_repr);
            self.terminate(Term::Goto(done_bb));
        }

        self.start(done_bb);
        self.terminate(Term::Return(None));
        let body = std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int)));
        self.unwind_entry = saved_unwind;
        self.span = saved_span;
        self.swap_in(saved);
        Ok(body)
    }

    /// A new array of `to`s, each element of `array` (held as `from`) converted
    /// through `convert`.
    pub(in crate::build) fn array_convert(&mut self, array: &Operand, from: &Ty, to: &Ty) -> R<Operand> {
        let Some(base) = array.local() else {
            return err(self.file, self.span, "this array is not supported yet in the MIR builder");
        };
        let from_repr = self.elem_r(from);
        let to_repr = self.elem_r(to);
        let out_ty = Ty::Array(Arc::new(to.clone()));
        let out = self.into_temp(
            RValue::Array { elem: to.clone(), elem_repr: to_repr, items: Vec::new(), on_stack: false },
            out_ty,
            Repr::F64,
        );
        if *from == Ty::Never {
            return Ok(out);
        }
        self.each_index(array, |b, index| {
            let held = b.into_temp(RValue::Load(Place::Index { base, index: Box::new(index) }), from.clone(), from_repr);
            let (rv, t, r) = if *from == Ty::Unknown && !matches!(to, Ty::Unknown | Ty::Any) {
                let (nrv, nt, nr) = b.checked_narrow(RValue::Use(held), Ty::Unknown, Repr::F64, to)?;
                b.convert(nrv, nt, nr, to, to_repr)
            } else {
                b.convert(RValue::Use(held), from.clone(), from_repr, to, to_repr)
            };
            let value = b.materialise(rv, t, r);
            b.push_array(&out, value, to, to_repr);
            Ok(())
        })?;
        Ok(out)
    }

    /// A new array of `unknown`s, each the element of `array` widened.
    pub(in crate::build) fn array_widened(&mut self, array: &Operand, elem: &Ty) -> R<Operand> {
        let Some(base) = array.local() else {
            return err(self.file, self.span, "this array is not supported yet in the MIR builder");
        };
        let repr = self.elem_r(elem);
        let out = self.into_temp(RValue::Array { elem: Ty::Unknown, elem_repr: Repr::F64, items: Vec::new(), on_stack: false },
            Ty::Array(Arc::new(Ty::Unknown)), Repr::F64);
        self.each_index(array, |b, index| {
            let held = b.into_temp(RValue::Load(Place::Index { base, index: Box::new(index) }), elem.clone(), repr);
            let (rv, t, r) = b.convert(RValue::Use(held), elem.clone(), repr, &Ty::Unknown, Repr::F64);
            let value = b.materialise(rv, t, r);
            b.push_array(&out, value, &Ty::Unknown, Repr::F64);
            Ok(())
        })?;
        Ok(out)
    }

    /// A new record of `to`s, each value of `record` (held as `from`) converted
    /// through `convert`.
    pub(in crate::build) fn record_convert(&mut self, record: &Operand, from: &Ty, to: &Ty) -> R<Operand> {
        let want = Ty::Dict(Arc::new(to.clone()));
        let out = self.dict_new(to, want.clone());
        let out = self.into_temp(out, want, Repr::F64);
        let names = Ty::Array(Arc::new(Ty::Str));
        let keys = self.rt_call("ts_record_keys", vec![record.clone()], names.clone(), Repr::F64);
        let keys = self.into_temp(keys, names, Repr::F64);
        let base = keys.local().expect("`into_temp` answers a local");
        self.each_index(&keys, |b, index| {
            let key = b.into_temp(RValue::Load(Place::Index { base, index: Box::new(index) }), Ty::Str, Repr::F64);
            let got = b.dict_get(record.clone(), key.clone(), from, from.clone(), Repr::F64);
            let (rv, t, r) = b.convert(got, from.clone(), Repr::F64, to, Repr::F64);
            let val = b.materialise(rv, t, r);
            b.dict_set(out.clone(), key, val);
            Ok(())
        })?;
        Ok(out)
    }

    pub(in crate::build) fn record_typed(&mut self, record: &Operand, elem: &Ty) -> R<Operand> {
        let want = Ty::Dict(Arc::new(elem.clone()));
        // Where every record of `unknown`s is read by asking the table what
        // it holds, the table itself is narrowed rather than copied, so a
        // write or a `delete` through the typed name reaches every other.
        if self.a.records_widened.load(std::sync::atomic::Ordering::Relaxed) && matches!(elem, Ty::Str | Ty::Num | Ty::Bool) {
            let ok = self.rt_call("ts_map_narrow_values", vec![record.clone(), elem_ops_operand(elem)], Ty::Bool, Repr::Int);
            let ok = self.materialise(ok, Ty::Bool, Repr::Int);
            let out = self.temp(want, Repr::F64);
            let (same, copy, join) = (self.fresh(), self.fresh(), self.fresh());
            self.terminate(Term::If { cond: ok, then: same, else_: copy });
            self.start(same);
            self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(record.clone())));
            self.terminate(Term::Goto(join));
            self.start(copy);
            let copied = self.record_copy(record, elem)?;
            self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(copied)));
            self.terminate(Term::Goto(join));
            self.start(join);
            return Ok(Operand::Copy(Place::Local(out)));
        }
        self.record_copy(record, elem)
    }

    fn record_copy(&mut self, record: &Operand, elem: &Ty) -> R<Operand> {
        let want = Ty::Dict(Arc::new(elem.clone()));
        let out = self.dict_new(elem, want.clone());
        let out = self.into_temp(out, want, Repr::F64);
        let names = Ty::Array(Arc::new(Ty::Str));
        let keys = self.rt_call("ts_record_keys", vec![record.clone()], names.clone(), Repr::F64);
        let keys = self.into_temp(keys, names, Repr::F64);
        let base = keys.local().expect("`into_temp` answers a local");
        self.each_index(&keys, |b, index| {
            let key = b.into_temp(RValue::Load(Place::Index { base, index: Box::new(index) }), Ty::Str, Repr::F64);
            let load = b.record_value(record.clone(), key.clone());
            // A value of a kind the type does not hold is kept as the
            // document's own, poisoned, as the typed reader keeps one.
            let cell = b.into_temp(load, Ty::Unknown, Repr::F64);
            let stored = b.fresh();
            if let Some(fits) = b.cell_fits(&cell, elem) {
                let (yes, no) = (b.fresh(), b.fresh());
                b.terminate(Term::If { cond: fits, then: yes, else_: no });
                b.start(no);
                let poison = b.rt_call("ts_map_poison_str", vec![out.clone(), key.clone(), cell.clone()], Ty::Void, Repr::Int);
                b.emit(StmtKind::Eval(poison));
                b.terminate(Term::Goto(stored));
                b.start(yes);
            }
            let value = b.narrowed_slot(RValue::Use(cell), elem, Repr::F64)?;
            b.dict_set(out.clone(), key, value);
            b.terminate(Term::Goto(stored));
            b.start(stored);
            Ok(())
        })?;
        Ok(out)
    }

    /// Whether an `unknown` holds a value of a kind `want` holds, asked of its
    /// tag alone, or `None` where the tag cannot say.
    fn cell_fits(&mut self, cell: &Operand, want: &Ty) -> Option<Operand> {
        let members = match want.inner() {
            Ty::Unknown | Ty::Any => return None,
            inner @ Ty::Sum(_) => self.a.tagged_members(inner)?,
            inner => vec![inner.clone()],
        };
        // By kind, as the typed reader asks the document: a record cell is
        // what a layout is read out of and an array cell what a tuple is,
        // and what is inside each is asked where it is read.
        let mut kinds: Vec<Ty> = Vec::new();
        for member in &members {
            let kind = match member {
                Ty::Dict(_) | Ty::Shape(_) | Ty::Iface(_) | Ty::Union(_) => Ty::Dict(Arc::new(Ty::Unknown)),
                Ty::Array(_) | Ty::Tuple(_) => Ty::Array(Arc::new(Ty::Unknown)),
                Ty::StrLit(_) | Ty::StrSet(_) => Ty::Str,
                Ty::NumSet(_) => Ty::Num,
                Ty::BoolLit(_) => Ty::Bool,
                other => other.clone(),
            };
            // A boxed object may stand behind a layout or a view, and which
            // one it is is the slot's own read to ask.
            if matches!(member, Ty::Shape(_) | Ty::Iface(_) | Ty::Class(_))
                && !self.a.described.is_empty()
                && !kinds.contains(&Ty::Described)
            {
                kinds.push(Ty::Described);
            }
            if !kinds.contains(&kind) {
                kinds.push(kind);
            }
        }
        let mut fits: Option<Operand> = None;
        for kind in &kinds {
            let test = self.narrow_test(cell, &Ty::Unknown, kind)?;
            fits = Some(match fits {
                None => test,
                Some(held) => self.into_temp(RValue::Binary(BinOp::BitOr, held, test), Ty::Bool, Repr::Int),
            });
        }
        let mut fits = fits?;
        if let Some(nullish) = want.nullish() {
            for (allowed, absent) in [(nullish.null, Const::Null), (nullish.undef, Const::Undef)] {
                if allowed {
                    let missing = self.into_temp(RValue::Binary(BinOp::Eq, cell.clone(), Operand::Const(absent)), Ty::Bool, Repr::Int);
                    fits = self.into_temp(RValue::Binary(BinOp::BitOr, fits, missing), Ty::Bool, Repr::Int);
                }
            }
        }
        Some(fits)
    }

    fn record_shape(&mut self, record: &Operand, shape: u32) -> R<Operand> {
        let want = self.a.shape_ty(shape);
        let out = self.temp(want.clone(), Repr::F64);
        let done_all = self.fresh();
        let keeps = crate::infer::shape_rest_slot(self.a, shape).is_some();
        let shape_log_info = crate::infer::shape_log(self.a, shape);

        // Fast path A: single-pass inline `TsMap` (<= 4 string keys, no proto,
        // no symbols, unpoisoned `unknown` slots) -> `Shape(shape)` via
        // `@ts.rec.match.<N>` (`ts_record_match_inline`) + `ts_map_inline_get`.
        // Checked BEFORE `ts_map_view_source`: `ts_record_match_inline` rejects
        // all COW views (`TS_MAP_VF_VIEW != 0`) immediately, so plain inline
        // records skip the out-of-line `ts_map_view_source` call entirely while
        // views fall directly into Fast path B below.
        let inline_fast_fields: Option<Vec<String>> = self.a.shapes.get(shape as usize).and_then(|sh| {
            if sh.fields.is_empty() || sh.fields.len() > 4 {
                return None;
            }
            let ordered = shape_log_info.is_some();
            let mut names = Vec::with_capacity(sh.fields.len());
            for f in &sh.fields {
                if f.name.starts_with("@@")
                    || f.name.starts_with('#')
                    || crate::infer::accessor_half(&f.name).is_some()
                    || (ordered && f.name.bytes().next().is_some_and(|b| b.is_ascii_digit()))
                {
                    return None;
                }
                names.push(f.name.clone());
            }
            Some(names)
        });
        if let Some(field_names) = inline_fast_fields {
            let n = field_names.len();
            self.used_rt.insert("ts_record_match_inline");
            let mut match_args = Vec::with_capacity(n + 1);
            match_args.push(record.clone());
            for name in &field_names {
                match_args.push(Operand::Const(Const::Str(self.intern(name))));
            }
            let packed = self.into_temp(
                RValue::Call { func: Callee::Static(format!("ts.rec.match.{n}")), args: match_args },
                Ty::Num,
                Repr::Int,
            );
            let matched = self.into_temp(
                RValue::Binary(BinOp::Ge, packed.clone(), Operand::Const(Const::Int(0))),
                Ty::Bool,
                Repr::Int,
            );
            let (inline_bb, slow_bb) = (self.fresh(), self.fresh());
            self.terminate(Term::If { cond: matched, then: inline_bb, else_: slow_bb });
            self.start(inline_bb);
            let mut slots: Vec<LocalId> = Vec::with_capacity(n);
            let mut all_dense_perm: Option<Operand> = None;
            for i in 0..n {
                let shifted = if i == 0 {
                    packed.clone()
                } else {
                    self.into_temp(
                        RValue::Binary(BinOp::Shr, packed.clone(), Operand::Const(Const::Int((i * 4) as i64))),
                        Ty::Num,
                        Repr::Int,
                    )
                };
                let masked = self.into_temp(
                    RValue::Binary(BinOp::BitAnd, shifted, Operand::Const(Const::Int(15))),
                    Ty::Num,
                    Repr::Int,
                );
                let slot = self.into_temp(
                    RValue::Binary(BinOp::Sub, masked, Operand::Const(Const::Int(1))),
                    Ty::Num,
                    Repr::Int,
                );
                let ge0 = self.into_temp(
                    RValue::Binary(BinOp::Ge, slot.clone(), Operand::Const(Const::Int(0))),
                    Ty::Bool,
                    Repr::Int,
                );
                let ltn = self.into_temp(
                    RValue::Binary(BinOp::Lt, slot.clone(), Operand::Const(Const::Int(n as i64))),
                    Ty::Bool,
                    Repr::Int,
                );
                let in_perm = self.into_temp(RValue::Binary(BinOp::BitAnd, ge0, ltn), Ty::Bool, Repr::Int);
                all_dense_perm = Some(match all_dense_perm {
                    None => in_perm,
                    Some(prev) => self.into_temp(RValue::Binary(BinOp::BitAnd, prev, in_perm), Ty::Bool, Repr::Int),
                });
                slots.push(slot.local().expect("slot temp local"));
            }
            let fast_order = shape_log_info.map(|(_, words)| self.log_registers(words));
            let build_fast_bb = self.fresh();
            let (dense_bb, sparse_bb) = (self.fresh(), self.fresh());
            self.terminate(Term::If {
                cond: all_dense_perm.expect("n >= 1"),
                then: dense_bb,
                else_: sparse_bb,
            });

            // When every field matched a distinct slot in `0..n-1`, all `n`
            // fields are present with no gaps: `matched_count == n` and the
            // packed 1-word key-order log is `OR_i ((i + 1) << (slots[i] * 8))`
            // with zero branches.
            self.start(dense_bb);
            if keeps {
                let size_f = self.rt_call("ts_map_size", vec![record.clone()], Ty::Num, Repr::F64);
                let size_f = self.into_temp(size_f, Ty::Num, Repr::F64);
                let size_i = self.into_temp(RValue::Cast { op: CastOp::F64ToInt, val: size_f }, Ty::Num, Repr::Int);
                let exact_len = self.into_temp(
                    RValue::Binary(BinOp::Eq, size_i, Operand::Const(Const::Int(n as i64))),
                    Ty::Bool,
                    Repr::Int,
                );
                let no_extra = self.fresh();
                self.terminate(Term::If { cond: exact_len, then: no_extra, else_: slow_bb });
                self.start(no_extra);
            }
            if let Some(log) = &fast_order {
                if log.len() == 2 {
                    let mut word_acc: Option<Operand> = None;
                    for (idx, &slot) in slots.iter().enumerate() {
                        let shift = self.into_temp(
                            RValue::Binary(BinOp::Shl, Operand::Copy(Place::Local(slot)), Operand::Const(Const::Int(3))),
                            Ty::Num,
                            Repr::Int,
                        );
                        let term = self.into_temp(
                            RValue::Binary(BinOp::Shl, Operand::Const(Const::Int((idx + 1) as i64)), shift),
                            Ty::Num,
                            Repr::Int,
                        );
                        word_acc = Some(match word_acc {
                            None => term,
                            Some(prev) => self.into_temp(RValue::Binary(BinOp::BitOr, prev, term), Ty::Num, Repr::Int),
                        });
                    }
                    self.emit(StmtKind::Assign(Place::Local(log[0]), RValue::Use(word_acc.expect("n >= 1"))));
                    self.emit(StmtKind::Assign(Place::Local(log[1]), RValue::Use(Operand::Const(Const::Int(n as i64)))));
                } else {
                    for pos in 0..4i64 {
                        for (idx, &slot) in slots.iter().enumerate() {
                            let is_here = self.into_temp(
                                RValue::Binary(BinOp::Eq, Operand::Copy(Place::Local(slot)), Operand::Const(Const::Int(pos))),
                                Ty::Bool,
                                Repr::Int,
                            );
                            let (add, next) = (self.fresh(), self.fresh());
                            self.terminate(Term::If { cond: is_here, then: add, else_: next });
                            self.start(add);
                            self.log_append(log, Operand::Const(Const::Int((idx + 1) as i64)));
                            self.terminate(Term::Goto(next));
                            self.start(next);
                        }
                    }
                }
            }
            self.terminate(Term::Goto(build_fast_bb));

            self.start(sparse_bb);
            if keeps {
                let matched_count = self.temp(Ty::Num, Repr::Int);
                self.emit(StmtKind::Assign(Place::Local(matched_count), RValue::Use(Operand::Const(Const::Int(0)))));
                for &slot in &slots {
                    let present = self.into_temp(
                        RValue::Binary(BinOp::Ge, Operand::Copy(Place::Local(slot)), Operand::Const(Const::Int(0))),
                        Ty::Bool,
                        Repr::Int,
                    );
                    let (inc, next) = (self.fresh(), self.fresh());
                    self.terminate(Term::If { cond: present, then: inc, else_: next });
                    self.start(inc);
                    let plus = self.into_temp(
                        RValue::Binary(
                            BinOp::Add,
                            Operand::Copy(Place::Local(matched_count)),
                            Operand::Const(Const::Int(1)),
                        ),
                        Ty::Num,
                        Repr::Int,
                    );
                    self.emit(StmtKind::Assign(Place::Local(matched_count), RValue::Use(plus)));
                    self.terminate(Term::Goto(next));
                    self.start(next);
                }
                let size_f = self.rt_call("ts_map_size", vec![record.clone()], Ty::Num, Repr::F64);
                let size_f = self.into_temp(size_f, Ty::Num, Repr::F64);
                let size_i = self.into_temp(RValue::Cast { op: CastOp::F64ToInt, val: size_f }, Ty::Num, Repr::Int);
                let exact_len = self.into_temp(
                    RValue::Binary(BinOp::Eq, Operand::Copy(Place::Local(matched_count)), size_i),
                    Ty::Bool,
                    Repr::Int,
                );
                let no_extra = self.fresh();
                self.terminate(Term::If { cond: exact_len, then: no_extra, else_: slow_bb });
                self.start(no_extra);
            }
            if let Some(log) = &fast_order {
                for pos in 0..4i64 {
                    for (idx, &slot) in slots.iter().enumerate() {
                        let is_here = self.into_temp(
                            RValue::Binary(BinOp::Eq, Operand::Copy(Place::Local(slot)), Operand::Const(Const::Int(pos))),
                            Ty::Bool,
                            Repr::Int,
                        );
                        let (add, next) = (self.fresh(), self.fresh());
                        self.terminate(Term::If { cond: is_here, then: add, else_: next });
                        self.start(add);
                        self.log_append(log, Operand::Const(Const::Int((idx + 1) as i64)));
                        self.terminate(Term::Goto(next));
                        self.start(next);
                    }
                }
            }
            self.terminate(Term::Goto(build_fast_bb));

            self.start(build_fast_bb);
            let mut field_i = 0usize;
            let built_fast = self.shape_from(shape, fast_order.as_deref(), |b, _| {
                let slot = slots[field_i];
                field_i += 1;
                let val = b.temp(Ty::Unknown, Repr::F64);
                let present = b.into_temp(
                    RValue::Binary(BinOp::Ge, Operand::Copy(Place::Local(slot)), Operand::Const(Const::Int(0))),
                    Ty::Bool,
                    Repr::Int,
                );
                let (hit, miss, join) = (b.fresh(), b.fresh(), b.fresh());
                b.terminate(Term::If { cond: present, then: hit, else_: miss });
                b.start(hit);
                let got = b.rt_call(
                    "ts_map_inline_get",
                    vec![record.clone(), Operand::Copy(Place::Local(slot))],
                    Ty::Unknown,
                    Repr::F64,
                );
                b.emit(StmtKind::Assign(Place::Local(val), got));
                b.terminate(Term::Goto(join));
                b.start(miss);
                b.emit(StmtKind::Assign(Place::Local(val), RValue::Use(Operand::Const(Const::Undef))));
                b.terminate(Term::Goto(join));
                b.start(join);
                Ok((Operand::Copy(Place::Local(val)), Ty::Unknown, Repr::F64))
            })?;
            self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(built_fast)));
            self.terminate(Term::Goto(done_all));
            self.start(slow_bb);
        }

        // Fast path B: if `record` is a zero-copy COW view whose underlying
        // boxed `unknown` already has `shape` (or an identical layout), unwrap
        // it directly with zero field copies or allocations.
        let can_unwrap_view = self.a.slot_of(&Ty::Unknown, &Ty::Described).is_some()
            && self.a.described.iter().any(|t| {
                matches!(t, Ty::Shape(s) if *s == shape || self.a.same_shape_layout(*s, shape))
            });
        if can_unwrap_view {
            let view_src = self.rt_call("ts_map_view_source", vec![record.clone()], Ty::Unknown, Repr::F64);
            let view_src = self.into_temp(view_src, Ty::Unknown, Repr::F64);
            let has_view = self.into_temp(
                RValue::Binary(BinOp::Ne, view_src.clone(), Operand::Const(Const::Undef)),
                Ty::Bool,
                Repr::Int,
            );
            let (check_view, after_view) = (self.fresh(), self.fresh());
            self.terminate(Term::If { cond: has_view, then: check_view, else_: after_view });
            self.start(check_view);
            if let Some(exact) = self.narrow_test(&view_src, &Ty::Unknown, &want) {
                let unwrap_bb = self.fresh();
                self.terminate(Term::If { cond: exact, then: unwrap_bb, else_: after_view });
                self.start(unwrap_bb);
                let (rv, got, repr) =
                    self.convert_unguarded(RValue::Use(view_src), Ty::Unknown, Repr::F64, &want, Repr::F64);
                let held = self.materialise(rv, got, repr);
                self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(held)));
                self.terminate(Term::Goto(done_all));
            } else {
                self.terminate(Term::Goto(after_view));
            }
            self.start(after_view);
        }

        // The record's keys are in the order its document wrote them, which
        // is the order a layout that keeps one has to give back.
        // Whether the record has a key the layout does not declare, where the
        // layout keeps those: its keys, and the flag the walk over them sets.
        let mut others: Option<(Operand, LocalId)> = None;
        let order = match shape_log_info {
            Some((_, words)) => {
                let names = self.layout_names(shape);
                let log = self.log_registers(words);
                let order_ty = Ty::Array(Arc::new(Ty::Num)).opt();
                let ord = self.rt_call("ts_record_order_open", vec![record.clone()], order_ty.clone(), Repr::F64);
                let ord = self.into_temp(ord, order_ty, Repr::F64);
                let other = keeps.then(|| {
                    let other = self.temp(Ty::Bool, Repr::Int);
                    self.emit(StmtKind::Assign(Place::Local(other), RValue::Use(Operand::Const(Const::Bool(false)))));
                    other
                });
                let at = self.temp(Ty::Num, Repr::Int);
                self.emit(StmtKind::Assign(Place::Local(at), RValue::Use(Operand::Const(Const::Int(0)))));
                let (head, body_b, done_b) = (self.fresh(), self.fresh(), self.fresh());
                self.terminate(Term::Goto(head));
                self.start(head);
                let pos = self.rt_call(
                    "ts_record_step_next",
                    vec![record.clone(), ord.clone(), Operand::Copy(Place::Local(at))],
                    Ty::Num,
                    Repr::Int,
                );
                let pos = self.into_temp(pos, Ty::Num, Repr::Int);
                let more = self.into_temp(RValue::Binary(BinOp::Ge, pos.clone(), Operand::Const(Const::Int(0))), Ty::Bool, Repr::Int);
                self.terminate(Term::If { cond: more, then: body_b, else_: done_b });
                self.start(body_b);
                let next_at = self.into_temp(RValue::Binary(BinOp::Add, pos.clone(), Operand::Const(Const::Int(1))), Ty::Num, Repr::Int);
                self.emit(StmtKind::Assign(Place::Local(at), RValue::Use(next_at)));
                let key = self.rt_call("ts_record_step_key", vec![record.clone(), ord.clone(), pos], Ty::Str, Repr::F64);
                let key = self.into_temp(key, Ty::Str, Repr::F64);
                let found = self.rt_call("ts_json_name_index", vec![names, key], Ty::Num, Repr::Int);
                let found = self.into_temp(found, Ty::Num, Repr::Int);
                let entry = self.into_temp(RValue::Binary(BinOp::Add, found, Operand::Const(Const::Int(1))), Ty::Num, Repr::Int);
                let ours = self.into_temp(RValue::Binary(BinOp::Ne, entry.clone(), Operand::Const(Const::Int(0))), Ty::Bool, Repr::Int);
                let (add, next) = (self.fresh(), self.fresh());
                let theirs = match other {
                    Some(_) => self.fresh(),
                    None => next,
                };
                self.terminate(Term::If { cond: ours, then: add, else_: theirs });
                self.start(add);
                self.log_append(&log, entry);
                self.terminate(Term::Goto(next));
                if let Some(other) = other {
                    self.start(theirs);
                    self.emit(StmtKind::Assign(Place::Local(other), RValue::Use(Operand::Const(Const::Bool(true)))));
                    self.terminate(Term::Goto(next));
                }
                self.start(next);
                self.terminate(Term::Goto(head));
                self.start(done_b);
                others = other.map(|other| (ord, other));
                Some(log)
            }
            None => None,
        };
        let built = self.shape_from(shape, order.as_deref(), |b, field| {
            let key = Operand::Const(Const::Str(b.intern(&field.name)));
            let load = b.record_value(record.clone(), key);
            Ok((b.into_temp(load, Ty::Unknown, Repr::F64), Ty::Unknown, Repr::F64))
        })?;
        // The record of every name the value has, where one of them is not
        // the layout's or the source carries a dynamic prototype (e.g.
        // `new ExitPrimitive(value)` whose prototype carries `[evaluate]`):
        // a declared name to say where it stands, any undeclared own entry,
        // and the dynamic prototype chain on `rest`.
        if !keeps {
            self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(built)));
            self.terminate(Term::Goto(done_all));
            self.start(done_all);
            return Ok(Operand::Copy(Place::Local(out)));
        }
        let proto = self.rt_call("ts_map_get_proto", vec![record.clone()], Ty::Unknown, Repr::F64);
        let proto = self.into_temp(proto, Ty::Unknown, Repr::F64);
        let has_proto = self.into_temp(
            RValue::Binary(BinOp::Ne, proto.clone(), Operand::Const(Const::Undef)),
            Ty::Bool,
            Repr::Int,
        );
        let need_rest = match &others {
            Some((_, other)) => self.into_temp(
                RValue::Binary(BinOp::BitOr, Operand::Copy(Place::Local(*other)), has_proto.clone()),
                Ty::Bool,
                Repr::Int,
            ),
            None => has_proto.clone(),
        };
        let (carry, done) = (self.fresh(), self.fresh());
        self.terminate(Term::If { cond: need_rest, then: carry, else_: done });
        self.start(carry);
        let held = crate::infer::rest_ty();
        let kept = held.inner().clone();
        let rest = self.dict_new(&Ty::Unknown, kept.clone());
        let rest = self.into_temp(rest, kept.clone(), Repr::F64);
        if let Some((ord, other)) = others {
            let (copy_keys, after_keys) = (self.fresh(), self.fresh());
            self.terminate(Term::If { cond: Operand::Copy(Place::Local(other)), then: copy_keys, else_: after_keys });
            self.start(copy_keys);
            let names = self.layout_names(shape);
            let at = self.temp(Ty::Num, Repr::Int);
            self.emit(StmtKind::Assign(Place::Local(at), RValue::Use(Operand::Const(Const::Int(0)))));
            let (rhead, rbody, rdone) = (self.fresh(), self.fresh(), self.fresh());
            self.terminate(Term::Goto(rhead));
            self.start(rhead);
            let pos = self.rt_call(
                "ts_record_step_next",
                vec![record.clone(), ord.clone(), Operand::Copy(Place::Local(at))],
                Ty::Num,
                Repr::Int,
            );
            let pos = self.into_temp(pos, Ty::Num, Repr::Int);
            let more = self.into_temp(RValue::Binary(BinOp::Ge, pos.clone(), Operand::Const(Const::Int(0))), Ty::Bool, Repr::Int);
            self.terminate(Term::If { cond: more, then: rbody, else_: rdone });
            self.start(rbody);
            let next_at = self.into_temp(RValue::Binary(BinOp::Add, pos.clone(), Operand::Const(Const::Int(1))), Ty::Num, Repr::Int);
            self.emit(StmtKind::Assign(Place::Local(at), RValue::Use(next_at)));
            let key = self.rt_call("ts_record_step_key", vec![record.clone(), ord.clone(), pos.clone()], Ty::Str, Repr::F64);
            let key = self.into_temp(key, Ty::Str, Repr::F64);
            let found = self.rt_call("ts_json_name_index", vec![names, key.clone()], Ty::Num, Repr::Int);
            let found = self.into_temp(found, Ty::Num, Repr::Int);
            let ours = self.into_temp(RValue::Binary(BinOp::Ge, found, Operand::Const(Const::Int(0))), Ty::Bool, Repr::Int);
            let (mark, hold, next) = (self.fresh(), self.fresh(), self.fresh());
            self.terminate(Term::If { cond: ours, then: mark, else_: hold });
            self.start(mark);
            self.rest_mark(&rest, key.clone());
            self.terminate(Term::Goto(next));
            self.start(hold);
            let value = self.rt_call("ts_record_step_val", vec![record.clone(), ord, pos], Ty::Unknown, Repr::F64);
            let value = self.into_temp(value, Ty::Unknown, Repr::F64);
            self.dict_set(rest.clone(), key, value);
            self.terminate(Term::Goto(next));
            self.start(next);
            self.terminate(Term::Goto(rhead));
            self.start(rdone);
            self.terminate(Term::Goto(after_keys));
            self.start(after_keys);
        }
        let (set_proto_bb, after_proto_bb) = (self.fresh(), self.fresh());
        self.terminate(Term::If { cond: has_proto, then: set_proto_bb, else_: after_proto_bb });
        self.start(set_proto_bb);
        let set_p = self.rt_call(
            "ts_map_set_proto",
            vec![
                rest.clone(),
                proto,
                Operand::Const(Const::Undef),
                Operand::Const(Const::Undef),
            ],
            Ty::Void,
            Repr::Int,
        );
        self.emit(StmtKind::Eval(set_p));
        self.terminate(Term::Goto(after_proto_bb));
        self.start(after_proto_bb);
        let (rv, ty, repr) = self.convert(RValue::Use(rest), kept, Repr::F64, &held, Repr::F64);
        let rest = self.materialise(rv, ty, repr);
        self.set_rest(&built, shape, rest);
        self.terminate(Term::Goto(done));
        self.start(done);
        self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(built)));
        self.terminate(Term::Goto(done_all));
        self.start(done_all);
        Ok(Operand::Copy(Place::Local(out)))
    }

    /// A layout's names as the table `ts_json_read_key` and
    /// `ts_json_name_index` read: each name's length in two bytes of seven
    /// bits and then the name, in field order.
    pub(in crate::build) fn layout_names(&mut self, shape: u32) -> Operand {
        let mut table = String::new();
        for field in &self.a.shapes[shape as usize].fields {
            // The length of the name as the document spells it, which is its
            // bytes in the program and not in the compiler: `ty::LONE`.
            let length = crate::ty::wtf8(&field.name).0.len();
            table.push(char::from((length >> 7) as u8));
            table.push(char::from((length & 127) as u8));
            table.push_str(&field.name);
        }
        Operand::Const(Const::Str(self.intern(&table)))
    }

    /// A list gathered while the run decided it, handed to the value being
    /// made as the words of a spread whose every entry is its own field.
    pub(in crate::build) fn gathered_log(
        &mut self,
        shape: u32,
        log: &[LocalId],
        spread: &mut Vec<(Operand, Vec<(u32, u32)>)>,
    ) -> crate::mir::LogStep {
        let first = spread.len() as u32;
        let words = (log.len() - 1) as u32;
        spread.extend(log[..log.len() - 1].iter().map(|w| (Operand::Copy(Place::Local(*w)), Vec::new())));
        let fields = self.a.shapes[shape as usize].fields.len();
        crate::mir::LogStep::Log { first, words, map: (1..=fields as u8).collect() }
    }

    /// The locals a list is gathered in while the run decides it: its words,
    /// all nought, and the count of entries so far last.
    pub(in crate::build) fn log_registers(&mut self, words: u32) -> Vec<LocalId> {
        std::iter::repeat_with(|| {
            let r = self.temp(Ty::Num, Repr::Int);
            self.emit(StmtKind::Assign(Place::Local(r), RValue::Use(Operand::Const(Const::Int(0)))));
            r
        })
        .take(words as usize + 1)
        .collect()
    }

    /// One more entry at the end of a list being gathered: the byte at the
    /// count's position, which is a switch over the words where there is
    /// more than one, since no local is indexed by a number the run decides.
    pub(in crate::build) fn log_append(&mut self, log: &[LocalId], entry: Operand) {
        let (words, count) = (&log[..log.len() - 1], log[log.len() - 1]);
        let n = Operand::Copy(Place::Local(count));
        let within = self.into_temp(RValue::Binary(BinOp::BitAnd, n.clone(), Operand::Const(Const::Int(3))), Ty::Num, Repr::Int);
        let shift = self.into_temp(RValue::Binary(BinOp::Shl, within, Operand::Const(Const::Int(3))), Ty::Num, Repr::Int);
        let byte = self.into_temp(RValue::Binary(BinOp::Shl, entry, shift), Ty::Num, Repr::Int);
        let or_into = |b: &mut Self, w: LocalId| {
            let with = b.into_temp(RValue::Binary(BinOp::BitOr, Operand::Copy(Place::Local(w)), byte.clone()), Ty::Num, Repr::Int);
            b.emit(StmtKind::Assign(Place::Local(w), RValue::Use(with)));
        };
        if let [only] = words {
            or_into(self, *only);
        } else {
            let at = self.into_temp(RValue::Binary(BinOp::Shr, n.clone(), Operand::Const(Const::Int(2))), Ty::Num, Repr::Int);
            let join = self.fresh();
            let arms: Vec<(Const, BlockId)> = (0..words.len()).map(|w| (Const::Int(w as i64), self.fresh())).collect();
            self.terminate(Term::Switch { scrutinee: at, arms: arms.clone(), default: join });
            for (w, (_, block)) in arms.iter().enumerate() {
                self.start(*block);
                or_into(self, words[w]);
                self.terminate(Term::Goto(join));
            }
            self.start(join);
        }
        let next = self.into_temp(RValue::Binary(BinOp::Add, n, Operand::Const(Const::Int(1))), Ty::Num, Repr::Int);
        self.emit(StmtKind::Assign(Place::Local(count), RValue::Use(next)));
    }

    /// An object of another type read into a layout, through the one
    /// function that does it for this pair of types.
    ///
    /// Written out where it was asked for, every reader of an `unknown` held
    /// one copy per type that may be behind the tag, and each copy held the
    /// copies its own fields needed: four readers in upm were a megabyte each.
    pub(in crate::build) fn object_shape(&mut self, object: &Operand, from: &Ty, shape: u32) -> R<Operand> {
        let reader = self.object_reader(from, shape)?;
        let want = self.a.shape_ty(shape);
        let call = self.user_call(reader, vec![object.clone()], want.clone(), Repr::F64);
        Ok(self.into_temp(call, want, Repr::F64))
    }

    /// Whether `object_fields` reads no fields, getters, methods, or rest
    /// entries from `from` for `shape`, so the reader ignores its argument
    /// and always constructs a zeroed `shape` object.
    fn object_reads_nothing(&self, from: &Ty, shape: u32) -> bool {
        if from.ll_repr(Repr::F64) != "ptr" {
            return false;
        }
        let Some(layout) = self.a.shapes.get(shape as usize) else {
            return false;
        };
        match from.inner() {
            Ty::Iface(_) => false,
            Ty::Shape(own) => {
                !self.may_hold_rest(*own)
                    && self.a.shapes.get(*own as usize).is_some_and(|sh| {
                        layout.fields.iter().all(|f| {
                            sh.field(&f.name).is_none() && sh.accessor(true, &f.name).is_none()
                        })
                    })
            }
            Ty::Class(cls) => self.a.classes.get(cls).is_some_and(|ci| {
                ci.instance_proto.is_none()
                    && crate::infer::class_rest_slot(self.a, cls).is_none()
                    && layout.fields.iter().all(|f| {
                        ci.field(&f.name).is_none()
                            && self.a.proto_slot(cls, &f.name).is_none()
                            && !ci.getters.contains_key(&f.name)
                            && !ci.methods.contains_key(&f.name)
                            && self.a.bound_method(from, &f.name).is_none()
                    })
            }),
            Ty::Fn(sig) => layout.fields.iter().all(|f| {
                !matches!(f.name.as_str(), "name" | "length")
                    && sig.properties.is_none_or(|p| {
                        self.a.shapes.get(p as usize).is_some_and(|sh| {
                            sh.field(&f.name).is_none() && sh.accessor(true, &f.name).is_none()
                        })
                    })
            }),
            _ => matches!(from.inner(), Ty::Undef | Ty::Null | Ty::Void),
        }
    }

    fn object_reader(&mut self, from: &Ty, shape: u32) -> R<String> {
        let from = if self.object_reads_nothing(from, shape) { &Ty::Undef } else { from };
        let key = (from.clone(), shape);
        if let Some(name) = self.object_readers.get(&key) { return Ok(name.clone()); }
        let name = format!("ts.object.layout.{}", self.object_readers.len());
        self.object_readers.insert(key, name.clone());
        let want = self.a.shape_ty(shape);
        let saved = self.swap_out();
        self.body = Body::new(name.clone(), (want, Repr::F64));
        self.body.small = true;
        let input = self.body.new_local(from.clone(), Repr::F64, None);
        self.body.params.push(input);
        let entry = self.fresh();
        self.start_entry(entry);
        let built = self.object_fields(&Operand::Copy(Place::Local(input)), from, shape);
        if let Ok(value) = &built {
            self.terminate(Term::Return(Some(value.clone())));
        }
        let body = std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int)));
        self.swap_in(saved);
        built?;
        self.extra.push(body);
        Ok(name)
    }

    /// Each of the layout's fields the object has, as an `unknown` narrowed
    /// into the field, and `undefined` for one it has not.
    fn object_fields(&mut self, object: &Operand, from: &Ty, shape: u32) -> R<Operand> {
        let from = from.clone();
        self.shape_from(shape, None, |b, field| {
            let member = match b.named_field_value(object, &from, &field.name, Span::default())? {
                Some(got) => Some(got),
                None => match from.inner() {
                    Ty::Class(class)
                        if b.a.classes.get(class).is_some_and(|ci| ci.getters.contains_key(&field.name)) =>
                    {
                        let g = b.a.classes[class].getters[&field.name].clone();
                        let slot = crate::infer::VSlot::Get(field.name.clone());
                        let callee = b.method_callee(class, &slot, object.clone(), &g.ll_name);
                        let rv = b.call_with(callee, vec![object.clone()], g.ret.clone(), g.ret_repr);
                        Some((rv, g.ret, g.ret_repr))
                    }
                    Ty::Shape(own)
                        if b.a.shapes[*own as usize].accessor(true, &field.name).is_some() =>
                    {
                        let sig = b.a.shapes[*own as usize].accessor(true, &field.name).unwrap().1.clone();
                        let getter = crate::infer::accessor_field(true, &field.name);
                        if let Some((rv, ty, repr)) = b.named_field_value(object, &from, &getter, Span::default())? {
                            let callee = b.materialise(rv, ty, repr);
                            let rv = b.closure_call(Callee::Closure(callee), vec![object.clone()], 0, sig.ret.clone(), Repr::F64);
                            Some((rv, sig.ret, Repr::F64))
                        } else {
                            None
                        }
                    }
                    _ => None,
                },
            };
            match member {
                // A field held as the layout holds it is handed over as it
                // is, and so is a view where the layout holds a layout,
                // which the view's table reads into it, and one the layout's
                // own type takes as it stands, a `Part[]` where the layout
                // says `Part[] | undefined`; one of another type goes through
                // an `unknown` and is narrowed into the layout's, as a
                // record's value is.
                Some((rv, t, r))
                    if b.compatible_as(&t, &field.ty)
                        || b.view_into_layout(&t, &field.ty)
                        || b.view_into_view(&t, &field.ty)
                        || t.assignable_to(&field.ty) =>
                {
                    Ok((b.materialise(rv, t.clone(), r), t, r))
                }
                // An object read into a record or a layout is read directly:
                // through an `unknown` it would be boxed as a type nothing
                // lists among the boxed ones, and no reader could open it.
                Some((rv, t, r))
                    if !t.is_opt() && matches!(t.inner(), Ty::Shape(_) | Ty::Class(_)) && b.reads_object_into(&t, &field.ty) =>
                {
                    let value = b.materialise(rv, t.clone(), r);
                    let read = match field.ty.inner().clone() {
                        Ty::Dict(elem) => {
                            let cells = Ty::Dict(Arc::new(Ty::Unknown));
                            let (rv, ct, cr) = b.convert(RValue::Use(value), t, r, &cells, Repr::F64);
                            let record = b.materialise(rv, ct, cr);
                            b.record_typed(&record, &elem)?
                        }
                        Ty::Shape(j) => b.object_shape(&value, &t, j)?,
                        _ => unreachable!("`reads_object_into` admits these two"),
                    };
                    let held = field.ty.inner().clone();
                    Ok((read, held, Repr::F64))
                }
                Some((rv, t, _r))
                    if !t.is_opt()
                        && !field.ty.is_opt()
                        && matches!((t.inner(), field.ty.inner()), (Ty::Array(fe), Ty::Array(te)) if fe != te) =>
                {
                    let (av, at, ar) = b.adapt_one(rv, t, &field.ty, Repr::F64);
                    Ok((b.materialise(av, at.clone(), ar), at, ar))
                }
                Some((rv, t, r)) => {
                    let (rv, t, r) = b.convert(rv, t, r, &Ty::Unknown, Repr::F64);
                    Ok((b.materialise(rv, t, r), Ty::Unknown, Repr::F64))
                }
                // A layout that keeps what a document had past its type may
                // hold the field there, `scripts` on a manifest read at a type
                // that does not name it.
                None => match &from {
                    Ty::Shape(i) if b.may_hold_rest(*i) => {
                        let key = Operand::Const(Const::Str(b.intern(&field.name)));
                        Ok((b.rest_value(object, *i, key)?, Ty::Unknown, Repr::F64))
                    }
                    // A method is a property of the instance too, the one
                    // its prototype holds. Adapt directly to `field.ty` when
                    // the target slot holds a function so methods whose exact
                    // `Ty::Fn` was never boxed into `unknown` don't miss
                    // `unbox_function`.
                    Ty::Class(cls) if b.a.bound_method(&from, &field.name).is_some() => {
                        let span = b.span;
                        if matches!(field.ty.inner(), Ty::Fn(_)) {
                            let (rv, t, r) = b.class_method_value(
                                cls,
                                &field.name,
                                object.clone(),
                                &field.ty,
                                field.repr,
                                span,
                                MethodThis::Object,
                            )?;
                            Ok((b.materialise(rv, t.clone(), r), t, r))
                        } else {
                            let (rv, t, r) = b.class_method_value(
                                cls,
                                &field.name,
                                object.clone(),
                                &Ty::Unknown,
                                Repr::F64,
                                span,
                                MethodThis::Object,
                            )?;
                            Ok((b.materialise(rv, t, r), Ty::Unknown, Repr::F64))
                        }
                    }
                    Ty::Class(cls) if crate::infer::class_rest_slot(b.a, cls).is_some() => {
                        let key = Operand::Const(Const::Str(b.intern(&field.name)));
                        Ok((b.class_rest_get(object, cls, key)?, Ty::Unknown, Repr::F64))
                    }
                    // A view asks the value behind it, which may hold it.
                    Ty::Iface(view) => {
                        let (rv, t, r) = b.view_property_get(object.clone(), *view, &field.name);
                        Ok((b.materialise(rv, t, r), Ty::Unknown, Repr::F64))
                    }
                    _ => Ok((Operand::Const(Const::Undef), Ty::Undef, Repr::F64)),
                },
            }
        })
    }

    /// Whether an object's value is read straight into a field of this type:
    /// a record of anything but cells, or a layout it has the fields of.
    fn reads_object_into(&self, from: &Ty, field: &Ty) -> bool {
        match field.inner() {
            Ty::Dict(elem) => !matches!(**elem, Ty::Unknown | Ty::Any),
            Ty::Shape(j) => !self.a.shapes[*j as usize].iface && self.reads_into(from, *j),
            _ => false,
        }
    }

    /// Whether an object of this type can be read into the layout: it has
    /// every field the layout requires.
    pub(in crate::build) fn reads_into(&self, from: &Ty, shape: u32) -> bool {
        let Some(layout) = self.a.shapes.get(shape as usize) else { return false };
        let has = |name: &str| match from {
            Ty::Class(c) => self.a.classes.get(c).is_some_and(|ci| {
                ci.instance_proto.is_some()
                    || crate::infer::class_rest_slot(self.a, c).is_some()
                    || ci.field(name).is_some()
                    || ci.getters.contains_key(name)
                    || self.a.proto_slot(c, name).is_some()
                    || self.a.bound_method(from, name).is_some()
            }),
            Ty::Shape(i) | Ty::Iface(i) => self.a.shapes.get(*i as usize).is_some_and(|sh| {
                sh.field(name).is_some() || sh.accessor(true, name).is_some()
            }),
            // A function has its `name` and `length`, and whatever the
            // program declared on it.
            Ty::Fn(signature) => {
                matches!(name, "name" | "length")
                    || signature.properties.is_some_and(|i| self.a.shapes[i as usize].field(name).is_some())
            }
            _ => false,
        };
        layout.fields.iter().all(|f| f.may_be_absent() || has(&f.name))
    }

    fn compatible_as(&self, got: &Ty, want: &Ty) -> bool {
        got == want || (got.is_num() && want.is_num() && !got.is_opt() && !want.is_opt())
    }

    /// Whether `convert` takes a value of this type into the layout through
    /// the entry a view's table carries for it.
    fn view_into_layout(&self, got: &Ty, want: &Ty) -> bool {
        matches!(got.inner(), Ty::Iface(_))
            && matches!(want.inner(), Ty::Shape(i) if !self.a.shapes[*i as usize].iface)
            && (!got.is_opt() || want.is_opt())
    }

    /// Whether `convert` re-witnesses a view directly into another view
    /// without erasing through `unknown`.
    fn view_into_view(&self, got: &Ty, want: &Ty) -> bool {
        matches!(got.inner(), Ty::Iface(_))
            && matches!(want.inner(), Ty::Iface(_))
            && (!got.is_opt() || want.is_opt())
    }

    /// A layout's value read field by field. `order` is the list gathered for
    /// a layout that keeps one, where the source's order is the run's.
    pub(in crate::build) fn shape_from(
        &mut self,
        shape: u32,
        order: Option<&[LocalId]>,
        mut read: impl FnMut(&mut Self, &crate::infer::Field) -> R<(Operand, Ty, Repr)>,
    ) -> R<Operand> {
        let Some(layout) = self.a.shapes.get(shape as usize).cloned() else {
            return err(self.file, self.span, "unknown object layout");
        };
        let tracks = self.presence_of(&FieldOwner::Shape(shape)).is_some();
        // The bits a field that may be absent sets are the record's to say
        // while the program runs, so they are gathered a word at a time and
        // handed over as a spread's are: a word, and the bits it decides.
        let count = crate::infer::shape_presence_words(self.a, shape) as usize;
        let words: Vec<LocalId> = std::iter::repeat_with(|| {
            let word = self.temp(Ty::Num, Repr::Int);
            self.emit(StmtKind::Assign(Place::Local(word), RValue::Use(Operand::Const(Const::Int(0)))));
            word
        })
        .take(count)
        .collect();
        // Large layouts pre-allocate the zeroed object up front and store each
        // decoded field directly into it, so at most one counted local (`obj`)
        // is live across field reads instead of O(F) locals generating O(F^2)
        // unwind cleanup drops.
        if layout.fields.len() > 8 {
            let owner = FieldOwner::Shape(shape);
            let presence_slot = self.presence_of(&owner);
            let zero_fields: Vec<Operand> =
                layout.fields.iter().map(|f| zero_of(&f.ty, f.repr)).collect();
            // Initialise all presence bits to 1 (and any gathered key log) up
            // front so `Place::Field` stores never append duplicate entries to
            // an ordered layout's log; after the loop the exact presence words
            // are written back (which forgets absent optional keys from the log).
            let mut init_present = crate::mir::Presence::default();
            for index in 0..layout.fields.len() {
                init_present.set(index);
            }
            let mut init_spread = Vec::new();
            if let Some(log) = order {
                init_present.log = Some(vec![self.gathered_log(shape, log, &mut init_spread)]);
            }
            let obj_op = self.into_temp(
                RValue::Object {
                    shape,
                    fields: zero_fields,
                    present: init_present,
                    spread: init_spread,
                    on_stack: false,
                },
                self.a.shape_ty(shape),
                Repr::F64,
            );
            let obj = obj_op.local().expect("`into_temp` answers a local");
            let mut static_present = crate::mir::Presence::default();
            for (index, field) in layout.fields.iter().enumerate() {
                let (held, held_ty, held_repr) = read(self, field)?;
                if tracks && field.may_be_absent() {
                    let (word, bit) = (index / 32, (index % 32) as u32);
                    let gone = self.is_undefined(held.clone(), &held_ty);
                    let here = self.into_temp(RValue::Unary(UnOp::Not, gone), Ty::Bool, Repr::Int);
                    let (yes, next) = (self.fresh(), self.fresh());
                    self.terminate(Term::If { cond: here, then: yes, else_: next });
                    self.start(yes);
                    let with = self.into_temp(
                        RValue::Binary(
                            BinOp::BitOr,
                            Operand::Copy(Place::Local(words[word])),
                            Operand::Const(Const::Int(1i64 << bit)),
                        ),
                        Ty::Num,
                        Repr::Int,
                    );
                    self.emit(StmtKind::Assign(Place::Local(words[word]), RValue::Use(with)));
                    self.terminate(Term::Goto(next));
                    self.start(next);
                } else {
                    static_present.set(index);
                }
                let want_ll = field.ty.ll_repr(field.repr);
                let operand_ll = |body: &Body, v: &Operand| -> &'static str {
                    match v {
                        Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)) => {
                            let d = &body.locals[*l as usize];
                            if d.boxed { "ptr" } else { d.ty.ll_repr(body.repr_of(*l)) }
                        }
                        Operand::Const(c) => match c {
                            Const::Int(_) => "i64",
                            Const::F64(_) => "double",
                            Const::Bool(_) => "i1",
                            _ => "ptr",
                        },
                        _ => want_ll,
                    }
                };
                let value = if held_ty == Ty::Unknown {
                    let v = self.narrowed_slot(RValue::Use(held), &field.ty, field.repr)?;
                    (operand_ll(&self.body, &v) == want_ll).then_some(v)
                } else {
                    let (rv, t, r) = self.convert(RValue::Use(held), held_ty, held_repr, &field.ty, field.repr);
                    if t.ll_repr(r) == want_ll {
                        let v = self.materialise(rv, t, r);
                        let got = operand_ll(&self.body, &v);
                        let ok = got == want_ll
                            || (got != "ptr" && want_ll != "ptr")
                            || (want_ll == "double" && matches!(v, Operand::Const(Const::Undef)));
                        ok.then_some(v)
                    } else {
                        None
                    }
                };
                if let Some(value) = value {
                    self.emit(StmtKind::Assign(
                        Place::Field { base: obj, index: index as u32, owner: owner.clone() },
                        RValue::Use(value),
                    ));
                }
            }
            if let Some(first) = presence_slot {
                for (w, &word_local) in words.iter().enumerate() {
                    let fixed = i64::from(static_present.word(w));
                    let bits = if fixed == 0 {
                        Operand::Copy(Place::Local(word_local))
                    } else {
                        self.into_temp(
                            RValue::Binary(
                                BinOp::BitOr,
                                Operand::Copy(Place::Local(word_local)),
                                Operand::Const(Const::Int(fixed)),
                            ),
                            Ty::Num,
                            Repr::Int,
                        )
                    };
                    self.emit(StmtKind::Assign(
                        Place::Field { base: obj, index: first + w as u32, owner: owner.clone() },
                        RValue::Use(bits),
                    ));
                }
            }
            return Ok(obj_op);
        }
        let mut fields = Vec::with_capacity(layout.fields.len());
        let mut present = crate::mir::Presence::default();
        let mut carried: Vec<Vec<(u32, u32)>> = vec![Vec::new(); words.len()];
        for (index, field) in layout.fields.iter().enumerate() {
            let (held, held_ty, held_repr) = read(self, field)?;
            if tracks && field.may_be_absent() {
                let (word, bit) = (index / 32, (index % 32) as u32);
                // Asked of the value as it is held: an array of layouts has
                // no `unknown` to become, and is `undefined` or is not all
                // the same.
                let gone = self.is_undefined(held.clone(), &held_ty);
                let here = self.into_temp(RValue::Unary(UnOp::Not, gone), Ty::Bool, Repr::Int);
                let (yes, next) = (self.fresh(), self.fresh());
                self.terminate(Term::If { cond: here, then: yes, else_: next });
                self.start(yes);
                let with = self.into_temp(RValue::Binary(BinOp::BitOr, Operand::Copy(Place::Local(words[word])),
                    Operand::Const(Const::Int(1i64 << bit))), Ty::Num, Repr::Int);
                self.emit(StmtKind::Assign(Place::Local(words[word]), RValue::Use(with)));
                self.terminate(Term::Goto(next));
                self.start(next);
                carried[word].push((bit, index as u32));
            } else {
                present.set(index);
            }
            let want_ll = field.ty.ll_repr(field.repr);
            let operand_ll = |body: &Body, v: &Operand| -> &'static str {
                match v {
                    Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)) => {
                        let d = &body.locals[*l as usize];
                        if d.boxed { "ptr" } else { d.ty.ll_repr(body.repr_of(*l)) }
                    }
                    Operand::Const(c) => match c {
                        Const::Int(_) => "i64",
                        Const::F64(_) => "double",
                        Const::Bool(_) => "i1",
                        _ => "ptr",
                    },
                    _ => want_ll,
                }
            };
            let value = if held_ty == Ty::Unknown {
                let v = self.narrowed_slot(RValue::Use(held), &field.ty, field.repr)?;
                if operand_ll(&self.body, &v) == want_ll { v } else { zero_of(&field.ty, field.repr) }
            } else {
                let (rv, t, r) = self.convert(RValue::Use(held), held_ty, held_repr, &field.ty, field.repr);
                if t.ll_repr(r) == want_ll {
                    let v = self.materialise(rv, t, r);
                    let got = operand_ll(&self.body, &v);
                    let ok = got == want_ll
                        || (got != "ptr" && want_ll != "ptr")
                        || (want_ll == "double" && matches!(v, Operand::Const(Const::Undef)));
                    if ok { v } else { zero_of(&field.ty, field.repr) }
                } else {
                    zero_of(&field.ty, field.repr)
                }
            };
            fields.push(value);
        }
        let mut spread: Vec<(Operand, Vec<(u32, u32)>)> = words
            .iter()
            .zip(carried)
            .filter(|(_, pairs)| !pairs.is_empty())
            .map(|(word, pairs)| (Operand::Copy(Place::Local(*word)), pairs))
            .collect();
        if let Some(log) = order {
            present.log = Some(vec![self.gathered_log(shape, log, &mut spread)]);
        }
        let object = RValue::Object { shape, fields, present, spread, on_stack: false };
        Ok(self.into_temp(object, self.a.shape_ty(shape), Repr::F64))
    }

    pub(in crate::build) fn each_index(&mut self, array: &Operand, mut visit: impl FnMut(&mut Self, Operand) -> R<()>) -> R<()> {
        let index = self.temp(Ty::Num, Repr::Int);
        self.emit(StmtKind::Assign(Place::Local(index), RValue::Use(Operand::Const(Const::Int(0)))));
        let (head, body, exit) = (self.fresh(), self.fresh(), self.fresh());
        self.terminate(Term::Goto(head));
        self.start(head);
        let length = self.into_temp(RValue::Len(array.clone()), Ty::Num, Repr::Int);
        let more = self.into_temp(RValue::Binary(BinOp::Lt, Operand::Copy(Place::Local(index)), length), Ty::Bool, Repr::Int);
        self.terminate(Term::If { cond: more, then: body, else_: exit });
        self.start(body);
        visit(self, Operand::Copy(Place::Local(index)))?;
        let next = self.into_temp(RValue::Binary(BinOp::Add, Operand::Copy(Place::Local(index)), Operand::Const(Const::Int(1))), Ty::Num, Repr::Int);
        self.emit(StmtKind::Assign(Place::Local(index), RValue::Use(next)));
        self.terminate(Term::Goto(head));
        self.start(exit);
        Ok(())
    }

    pub(in crate::build) fn tuple_array(&mut self, value: &Operand, items: &crate::ty::TupleTy, elem: &Ty) -> R<Operand> {
        let repr = self.elem_r(elem);
        let array = self.into_temp(RValue::Array { elem: elem.clone(), elem_repr: repr, items: Vec::new(), on_stack: false },
            Ty::Array(Arc::new(elem.clone())), Repr::F64);
        self.walk_tuple(value, items, |b, _, ty, load| {
            let (rv, ty, repr) = b.convert(load, ty.clone(), Repr::F64, elem, repr);
            let value = b.materialise(rv, ty, repr);
            b.push_array(&array, value, elem, repr);
            Ok(())
        })?;
        Ok(array)
    }

    /// Number of present elements in a fixed slice, including explicit undefined.
    pub(in crate::build) fn bounded_tail_length(&mut self, length: Operand, start: usize, capacity: usize) -> Operand {
        let out = self.temp(Ty::Num, Repr::Int);
        self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(Operand::Const(Const::Int(0)))));
        let present = self.fresh();
        let partial = self.fresh();
        let full = self.fresh();
        let join = self.fresh();
        let more = self.into_temp(RValue::Binary(BinOp::Gt, length.clone(),
            Operand::Const(Const::Int(start as i64))), Ty::Bool, Repr::Int);
        self.terminate(Term::If { cond: more, then: present, else_: join });
        self.start(present);
        let all = self.into_temp(RValue::Binary(BinOp::Ge, length.clone(),
            Operand::Const(Const::Int((start + capacity) as i64))), Ty::Bool, Repr::Int);
        self.terminate(Term::If { cond: all, then: full, else_: partial });
        self.start(full);
        self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(Operand::Const(Const::Int(capacity as i64)))));
        self.terminate(Term::Goto(join));
        self.start(partial);
        self.emit(StmtKind::Assign(Place::Local(out), RValue::Binary(BinOp::Sub, length,
            Operand::Const(Const::Int(start as i64)))));
        self.terminate(Term::Goto(join));
        self.start(join);
        Operand::Copy(Place::Local(out))
    }

    pub(in crate::build) fn object_lit(&mut self, o: &'a ObjectExpression<'a>) -> R<(RValue, Ty, Repr)> {
        let node_ty = self.node_ty(o.node_id());
        if self.a.mixin_objects.contains(&o.node_id()) {
            if let Ty::Shape(idx) = node_ty.inner() {
                let rv = RValue::Object {
                    shape: *idx,
                    fields: Vec::new(),
                    present: crate::mir::Presence::default(),
                    on_stack: false,
                    spread: Vec::new(),
                };
                return Ok((rv, node_ty, Repr::F64));
            }
            return Ok((RValue::Use(Operand::Const(Const::Undef)), node_ty, Repr::F64));
        }
        if let Ty::Dict(v) = node_ty.inner() {
            let v = (**v).clone();
            return self.dict_lit(o, &v, node_ty.inner().clone());
        }
        let node = o.node_id();
        let ty = self.node_ty(node);
        // A literal that opens by spreading a union is each member's literal,
        // built where the value is that member: the source is read once and
        // what the literal writes after it is lowered under each arm.
        if let Some(made) = self.a.spread_members.get(&node).cloned() {
            let Some((at_spread, sp)) = o
                .properties
                .iter()
                .enumerate()
                .find_map(|(i, p)| match p {
                    ObjectPropertyKind::SpreadProperty(sp)
                        if !self.a.is_conditional_spread(self.scope, sp.argument.node_id())
                            && !self.a.is_dynamic_spread(self.scope, sp.argument.node_id())
                            && self
                                .a
                                .layout_members(self.node_ty(sp.argument.node_id()).inner())
                                .is_some() =>
                    {
                        Some((i, sp))
                    }
                    _ => None,
                })
                .or_else(|| {
                    o.properties.iter().enumerate().find_map(|(i, p)| match p {
                        ObjectPropertyKind::SpreadProperty(sp) => Some((i, sp)),
                        _ => None,
                    })
                })
            else {
                return err(self.file, o.span, "a literal spreading a union has a spread");
            };
            let (rv, sty, sr) = self.expr(&sp.argument)?;
            let src = self.materialise(rv, sty.clone(), sr);
            let arm = |b: &mut Self, recv: Operand, member: Ty| -> R<(RValue, Ty, Repr)> {
                let Some((_, layout, keys)) = made.iter().find(|(m, _, _)| *m == member) else {
                    return err(b.file, o.span, format!("a literal spreading a `{member}` was not typed"));
                };
                let given = Some(Spread { value: recv, ty: member, keys, at: at_spread });
                match layout.inner() {
                    Ty::Shape(idx) => b.object_lit_at(o, *idx, layout.clone(), given),
                    // A layout that is a view is built at the layout and
                    // handed over as a witness of it.
                    Ty::Iface(idx) => {
                        let at = Ty::Shape(*idx);
                        let (rv, _, _) = b.object_lit_at(o, *idx, at.clone(), given)?;
                        Ok(b.convert(rv, at, Repr::F64, layout, Repr::F64))
                    }
                    _ => err(b.file, o.span, "a literal spreading a union is built at a layout"),
                }
            };
            if !sty.is_opt() {
                return self.dispatch_members(src, sty.inner(), ty, Repr::F64, o.span, arm);
            }
            // Nothing to spread where the value is absent: the literal is
            // what it writes, under a layout of its own.
            let out = self.temp(ty.clone(), Repr::F64);
            let (absent, present, join) = (self.fresh(), self.fresh(), self.fresh());
            let missing = self.nullish_test(src.clone(), crate::ty::Nullish { null: true, undef: true });
            self.terminate(Term::If { cond: missing, then: absent, else_: present });
            self.start(absent);
            let (rv, lt, lr) = arm(self, Operand::Const(Const::Undef), Ty::Undef)?;
            let (rv, _, _) = self.convert(rv, lt, lr, &ty, Repr::F64);
            self.emit(StmtKind::Assign(Place::Local(out), rv));
            self.terminate(Term::Goto(join));
            self.start(present);
            let (held, _) = self.payload_of(src, &sty, sr);
            let (rv, _, _) = self.dispatch_members(held, sty.inner(), ty.clone(), Repr::F64, o.span, arm)?;
            self.emit(StmtKind::Assign(Place::Local(out), rv));
            self.terminate(Term::Goto(join));
            self.start(join);
            return Ok((RValue::Use(Operand::Copy(Place::Local(out))), ty, Repr::F64));
        }
        // A literal with accessors is built at the layout that holds the
        // functions behind them and handed over as a witness of the one the
        // program sees.
        if let Some(behind) = self.a.accessor_layout(self.scope, node) {
            let layout = Ty::Shape(behind);
            let (rv, _, _) = self.object_lit_at(o, behind, layout.clone(), None)?;
            return Ok(self.convert(rv, layout, Repr::F64, &ty, Repr::F64));
        }
        // A literal of a layout that is a view is built at the layout and
        // handed over as a witness of it, the way any value of that layout
        // is from then on.
        if let Ty::Iface(idx) = ty.inner().clone() {
            let layout = Ty::Shape(idx);
            let (rv, _, _) = self.object_lit_at(o, idx, layout.clone(), None)?;
            return Ok(self.convert(rv, layout, Repr::F64, &ty, Repr::F64));
        }
        let Ty::Shape(idx) = ty.inner().clone() else {
            return err(self.file, o.span, "an object literal of this type is not supported yet in the MIR builder");
        };
        self.object_lit_at(o, idx, ty, None)
    }

    /// The literal built into storage the caller handed over, field by field,
    /// which is what a body whose every `return` is a literal does with the
    /// slot it was given. The literal is lowered as it always is and its
    /// fields stored rather than allocated for; escape analysis admits only a
    /// literal written out in full, so there is no spread word to carry.
    pub(in crate::build) fn object_into(&mut self, slot: LocalId, o: &'a ObjectExpression<'a>) -> R<()> {
        let Ty::Shape(idx) = self.body.ty_of(slot).clone() else {
            return err(self.file, o.span, "a result slot for a literal has to be a layout");
        };
        let (rv, _, _) = self.object_lit_at(o, idx, Ty::Shape(idx), None)?;
        let RValue::Object { fields, present, spread, .. } = rv else {
            return err(self.file, o.span, "this literal cannot be built into the caller's storage");
        };
        if !spread.is_empty() {
            return err(self.file, o.span, "a literal with a spread cannot be built into the caller's storage");
        }
        let owner = FieldOwner::Shape(idx);
        for (i, value) in fields.into_iter().enumerate() {
            self.emit(StmtKind::Assign(
                Place::Field { base: slot, index: i as u32, owner: owner.clone() },
                RValue::Use(value),
            ));
        }
        if let Some(first) = self.presence_of(&owner) {
            for word in 0..crate::infer::shape_presence_words(self.a, idx) {
                self.emit(StmtKind::Assign(
                    Place::Field { base: slot, index: first + word, owner: owner.clone() },
                    RValue::Use(Operand::Const(Const::Int(i64::from(present.word(word as usize))))),
                ));
            }
        }
        if let Some((log, _)) = crate::infer::shape_log(self.a, idx) {
            let Some(words) = self.known_log(idx, &present) else {
                return err(self.file, o.span, "a literal whose order is the run's cannot be built into the caller's storage");
            };
            for (w, word) in words.into_iter().enumerate() {
                self.emit(StmtKind::Assign(
                    Place::Field { base: slot, index: log + w as u32, owner: owner.clone() },
                    RValue::Use(Operand::Const(Const::Int(word))),
                ));
            }
        }
        Ok(())
    }

    /// The literal built at one layout, whatever type the node answers.
    /// `given` is the spread the literal opens with, where it is a union's:
    /// already read, and known here as the member it is.
    fn object_lit_at(&mut self, o: &'a ObjectExpression<'a>, idx: u32, ty: Ty, given: Option<Spread<'_>>) -> R<(RValue, Ty, Repr)> {
        let Some(shape) = self.a.shapes.get(idx as usize).cloned() else {
            return err(self.file, o.span, "unknown object layout");
        };
        if given.is_none()
            && let Some(si) = self.copies_then_writes(o, idx, &shape)
        {
            return self.copy_then_write(o, si, idx, ty);
        }

        if self.a.mixin_objects.contains(&o.node_id()) {
            let rv = RValue::Object {
                shape: idx,
                fields: Vec::new(),
                present: crate::mir::Presence::default(),
                on_stack: false,
                spread: Vec::new(),
            };
            return Ok((rv, ty, Repr::F64));
        }
        // Fields are written in layout order, not source order, so a literal
        // that lists them the other way round still lands in the right slots.
        let mut values: Vec<Option<Operand>> = vec![None; shape.fields.len()];
        // Which properties this literal actually puts there. A layout has a
        // slot for an optional property whether or not one was written, and
        // JavaScript lists only the ones that were, so the literal is the only
        // place that knows.
        let mut written = crate::mir::Presence::default();
        let mut spread: Vec<(Operand, Vec<(u32, u32)>)> = Vec::new();
        // A source whose values were made in more than one order: the copy
        // enumerates the way the source it was made from does.
        let mut order_from: Option<(LocalId, u32)> = None;
        // The entries in the order they define properties, for a layout that
        // keeps that order as a list of each value's own.
        let mut steps: Vec<crate::mir::LogStep> = Vec::new();
        // What the literal was made from, in order, for a layout that keeps
        // the properties its type does not declare.
        let mut came: Vec<crate::build::open::Came> = Vec::new();
        let keeps = crate::infer::shape_rest_slot(self.a, idx).is_some();
        for (at_prop, prop) in o.properties.iter().enumerate() {
            // A spread is the source's fields read out one by one, because
            // both layouts are known here. Nothing enumerates at run time and
            // a later property of the same name simply overwrites the slot.
            let ObjectPropertyKind::ObjectProperty(p) = prop else {
                let ObjectPropertyKind::SpreadProperty(sp) = prop else {
                    return err(self.file, o.span, "this object literal entry is not supported yet in the MIR builder");
                };
                let is_given = given.as_ref().is_some_and(|g| at_prop == g.at);
                if !is_given && self.a.is_dynamic_spread(self.scope, sp.argument.node_id()) {
                    // The order such a value's properties land in is the
                    // value's, which a layout's list cannot be told ahead of
                    // the run and its record can.
                    if !keeps && (shape.ordered || order_from.is_some()) {
                        return err(
                            self.file,
                            sp.span,
                            "a spread of a value whose properties the run decides, into a layout that keeps its order per value, is not built",
                        );
                    }
                    let later = self.written_after(o, at_prop, &shape);
                    let given = self.dynamic_spread(sp, idx, &shape, &later, &mut values, &mut spread)?;
                    came.push(crate::build::open::Came::Record(given));
                    continue;
                }
                if !is_given && self.a.is_conditional_spread(self.scope, sp.argument.node_id()) {
                    self.conditional_spread(sp, &shape, &mut values, &mut spread, &mut steps)?;
                    continue;
                }
                if given.as_ref().is_some_and(|g| at_prop == g.at && g.ty == Ty::Undef) {
                    continue;
                }
                let (src, sty) = match &given {
                    Some(g) if at_prop == g.at => (g.value.clone(), g.ty.clone()),
                    _ => {
                        let (rv, sty, sr) = self.expr(&sp.argument)?;
                        (self.materialise(rv, sty.clone(), sr), sty)
                    }
                };
                // A class instance or a view spreads its enumerable
                // properties, each read the way `o.k` reads it; a layout's
                // presence word is what the loop below carries, and neither
                // of these records one.
                if let Ty::Class(_) | Ty::Iface(_) = sty.inner() {
                    let inner = sty.inner().clone();
                    // A view is of an object that may hold more than either
                    // type declares and, where an assertion made it, less
                    // than this one requires, so what it spreads is asked of
                    // the object.
                    // And a property the view may not have is asked of the
                    // object, so one it lacks keeps what was written before.
                    if let Ty::Iface(view) = &inner
                        && (keeps || self.a.shapes[*view as usize].fields.iter().any(|f| f.may_be_absent()))
                    {
                        let later = self.written_after(o, at_prop, &shape);
                        let first = spread.len();
                        let gave = self.spread_view(&src, *view, &shape, &later, &mut values, &mut spread, sp.span)?;
                        // A layout keeping its order per value logs each in
                        // the order the view lists them, the ones that may
                        // be absent by whether the object had them.
                        if shape.ordered {
                            for f in self.a.enumerable_fields(&inner).unwrap_or_default() {
                                let Some(at) = shape.fields.iter().position(|g| g.name == f.name) else { continue };
                                let carried = spread[first..].iter().position(|(_, bits)| bits.iter().any(|(_, field)| *field == at as u32));
                                steps.push(match carried {
                                    Some(word) => crate::mir::LogStep::Carried { word: (first + word) as u32, bit: 0, field: at as u32 },
                                    None => crate::mir::LogStep::Key(at as u32),
                                });
                            }
                        }
                        // What the layout requires is there once the
                        // view has handed it over, which `spread_view`
                        // stops on otherwise — for open targets (`keeps`)
                        // as well as closed ones.
                        let members = &self.a.shapes[*view as usize].fields;
                        for (at, want) in shape.fields.iter().enumerate() {
                            if !want.may_be_absent() && members.iter().any(|m| m.name == want.name) {
                                written.set(at);
                            }
                        }
                        if keeps {
                            came.push(gave);
                        }
                        continue;
                    }
                    for f in self.a.enumerable_fields(&inner).unwrap_or_default() {
                        let Some(at) = shape.fields.iter().position(|g| g.name == f.name) else {
                            continue;
                        };
                        let read = if let Ty::Iface(_) = &inner {
                            Some(self.member_value(src.clone(), &inner, &f.name, &f.ty)?)
                        } else {
                            self.named_field_value(&src, &inner, &f.name, sp.span)?
                        };
                        let Some((rv, t, r)) = read else {
                            return err(self.file, sp.span, format!("spreading `{sty}` cannot read `{}`", f.name));
                        };
                        let want = shape.fields[at].clone();
                        let (rv, t, r) = self.convert(rv, t, r, &want.ty, want.repr);
                        values[at] = Some(self.materialise(rv, t, r));
                        written.set(at);
                        steps.push(crate::mir::LogStep::Key(at as u32));
                        came.push(crate::build::open::Came::Key(want.name));
                    }
                    continue;
                }
                let Ty::Shape(si) = sty.inner().clone() else {
                    return err(self.file, sp.span, format!("spreading `{sty}` needs a declared layout"));
                };
                let Some(sshape) = self.a.shapes.get(si as usize).cloned() else {
                    return err(self.file, sp.span, "unknown object layout");
                };
                let Some(base) = src.local() else {
                    return err(self.file, sp.span, "a spread source has to be in a local");
                };
                if let Some(found) = self.wider_extra(si, &shape.fields) {
                    return self.refuse_wider_copy("spreading", si, found, sp.span);
                }
                if shape.ordered {
                    self.spread_log(base, si, &shape, &mut steps, &mut spread);
                } else if crate::infer::shape_order_slot(self.a, si).is_some() {
                    let known = self.a.spread_orders.get(&o.node_id()).is_some_and(|(at, orders)| {
                        *at as usize == at_prop && orders.len() == sshape.key_orders.len()
                    });
                    if given.is_some() {
                        return err(
                            self.file,
                            sp.span,
                            "a spread of a union one of whose members was made in more than one property \
                             order is not built: the copy's order is the member's, which the literal \
                             has one layout for and no order of",
                        );
                    }
                    if !known {
                        return err(
                            self.file,
                            sp.span,
                            "a second spread of a value whose layout was made in more than one property \
                             order is not built: the copy's order would be two sources' at once",
                        );
                    }
                    order_from = Some((base, si));
                }
                let later = self.written_after(o, at_prop, &shape);
                let mut carried: Vec<(u32, u32)> = Vec::new();
                for (j, f) in sshape.fields.iter().enumerate() {
                    let Some(at) = shape.fields.iter().position(|g| g.name == f.name) else {
                        continue;
                    };
                    if later[at] {
                        continue;
                    }
                    carried.push((j as u32, at as u32));
                    let want = shape.fields[at].clone();
                    let prev = values[at].clone();
                    values[at] =
                        Some(self.spread_field(base, si, j as u32, f, &want, prev, sp.span)?);
                }
                self.carried_presence(base, si, carried, &mut written, &mut spread);
                // A property this layout declares and the source's does not
                // is one the source may still hold, past its own type.
                if keeps && self.may_hold_rest(si) {
                    for (at, want) in shape.fields.iter().enumerate() {
                        if later[at] || sshape.field(&want.name).is_some() {
                            continue;
                        }
                        let (held, has) = self.spread_undeclared(&src, si, want, values[at].clone())?;
                        values[at] = Some(held);
                        if want.may_be_absent() {
                            spread.push((has, vec![(0, at as u32)]));
                        }
                    }
                }
                came.push(crate::build::open::Came::Layout { source: src.clone(), shape: si });
                continue;
            };
            let Some(name) = self.key_name(&p.key) else {
                return err(self.file, o.span, "a computed key is not supported yet in the MIR builder");
            };
            // One half of an accessor is the function behind it, under the
            // name the layout keeps that half by.
            let name = match p.kind {
                PropertyKind::Init => name,
                kind => crate::infer::accessor_field(kind == PropertyKind::Get, &name),
            };
            let Some(at) = shape.fields.iter().position(|f| f.name == name) else {
                return err(self.file, o.span, format!("this layout has no field `{name}`"));
            };
            let f = shape.fields[at].clone();
            let (rv, t, r) = self.expr_as(&p.value, &f.ty, f.repr)?;
            values[at] = Some(self.materialise(rv, t, r));
            // Written is written, `x: undefined` included: node answers `["x"]`
            // to `Object.keys({ x: undefined })` and `{}` to `JSON.stringify`
            // of it, which are two different questions about the same slot.
            written.set(at);
            steps.push(crate::mir::LogStep::Key(at as u32));
            came.push(crate::build::open::Came::Key(f.name));
        }

        let mut fields = Vec::new();
        for (i, v) in values.into_iter().enumerate() {
            fields.push(match (v, &shape.fields[i].ty) {
                (Some(o), _) => o,
                // A property whose type names one value holds it whether or
                // not the literal wrote it: `{} as Builtin` asserted it is
                // there, and the type says what it is.
                (None, Ty::Module(dep)) => {
                    written.set(i);
                    let (rv, ty, repr) = self.module_word(*dep);
                    self.materialise(rv, ty, repr)
                }
                (None, _) => zero_of(&shape.fields[i].ty, shape.fields[i].repr),
            });
        }
        written.order = match &given {
            Some(g) => self.member_order(g.keys, idx),
            None => self.literal_order(o.node_id(), idx),
        };
        if shape.ordered {
            written.log = Some(steps);
        }
        // Where the literal lives is `own::storage`'s to decide.
        let on_stack = false;
        let object = RValue::Object { shape: idx, fields, present: written, spread, on_stack };
        if keeps && self.brings_rest(&came) {
            let made = self.into_temp(object, ty.clone(), Repr::F64);
            self.carry_rest(&made, idx, &came)?;
            return Ok((RValue::Use(made), ty, Repr::F64));
        }
        let Some((from, source)) = order_from else {
            return Ok((object, ty, Repr::F64));
        };
        // The copy's order for each of the source's, which the checker wrote
        // into the copy's layout as orders of its own.
        let orders = self.a.spread_orders.get(&o.node_id()).map(|(_, v)| v.clone()).unwrap_or_default();
        let made = self.into_temp(object, ty.clone(), Repr::F64);
        let Some(copy) = made.local() else {
            return err(self.file, o.span, "an object literal has to be in a local");
        };
        self.carry_order(copy, idx, from, source, &orders);
        Ok((RValue::Use(made), ty, Repr::F64))
    }

    /// What a spread of a layout's value adds to the list an `ordered`
    /// layout keeps: the source's own list where it keeps one, and otherwise
    /// its properties in its order, each where the source has it. Anything
    /// read off the source is read now, into the literal's `spread` words,
    /// because the source may be released before the copy is made.
    pub(in crate::build) fn spread_log(
        &mut self,
        base: LocalId,
        source: u32,
        target: &crate::infer::Shape,
        steps: &mut Vec<crate::mir::LogStep>,
        spread: &mut Vec<(Operand, Vec<(u32, u32)>)>,
    ) {
        use crate::mir::LogStep;
        let sshape = self.a.shapes[source as usize].clone();
        let into = |name: &str| target.fields.iter().position(|g| g.name == name);
        let owner = FieldOwner::Shape(source);
        if let Some((slot, words)) = crate::infer::shape_log(self.a, source) {
            let first = spread.len() as u32;
            for w in 0..words {
                let word = self.into_temp(
                    RValue::Load(Place::Field { base, index: slot + w, owner: owner.clone() }),
                    Ty::Num,
                    Repr::Int,
                );
                spread.push((word, Vec::new()));
            }
            let map = sshape.fields.iter().map(|f| into(&f.name).map_or(0, |at| at as u8 + 1)).collect();
            steps.push(LogStep::Log { first, words, map });
            return;
        }
        let presence = self.presence_of(&owner);
        let mut loaded: HashMap<u32, u32> = HashMap::default();
        for name in crate::build::json_key_order(&sshape) {
            let Some(j) = sshape.fields.iter().position(|f| f.name == name) else { continue };
            let Some(at) = into(&name) else { continue };
            let Some(first) = presence.filter(|_| sshape.fields[j].may_be_absent()) else {
                steps.push(LogStep::Key(at as u32));
                continue;
            };
            let w = j as u32 / 32;
            let word = match loaded.get(&w) {
                Some(word) => *word,
                None => {
                    let bits = self.into_temp(
                        RValue::Load(Place::Field { base, index: first + w, owner: owner.clone() }),
                        Ty::Num,
                        Repr::Int,
                    );
                    spread.push((bits, Vec::new()));
                    let word = spread.len() as u32 - 1;
                    loaded.insert(w, word);
                    word
                }
            };
            steps.push(LogStep::Carried { word, bit: j as u32 % 32, field: at as u32 });
        }
    }

    /// The list an `ordered` layout's value starts with where every entry is
    /// known while compiling, as the words it is stored in.
    pub(in crate::build) fn known_log(&self, shape: u32, present: &crate::mir::Presence) -> Option<Vec<i64>> {
        use crate::mir::LogStep;
        let (_, words) = crate::infer::shape_log(self.a, shape)?;
        let sh = &self.a.shapes[shape as usize];
        let tracks = crate::infer::shape_presence_words(self.a, shape) != 0;
        let steps: Vec<LogStep> = match &present.log {
            Some(steps) => steps.clone(),
            None => crate::build::json_key_order(sh)
                .iter()
                .filter_map(|name| sh.fields.iter().position(|f| &f.name == name))
                .filter(|&i| !tracks || !sh.fields[i].may_be_absent() || present.word(i / 32) & (1u32 << (i % 32)) != 0)
                .map(|i| LogStep::Key(i as u32))
                .collect(),
        };
        let mut bytes: Vec<u8> = Vec::new();
        for step in steps {
            let LogStep::Key(k) = step else { return None };
            if !bytes.contains(&(k as u8 + 1)) {
                bytes.push(k as u8 + 1);
            }
        }
        bytes.resize(4 * words as usize, 0);
        Some(bytes.chunks(4).map(|c| i64::from(u32::from_le_bytes([c[0], c[1], c[2], c[3]]))).collect())
    }

    /// Sets which order a copy of a value was made in from the order the
    /// value was: `orders` is what the copy writes for each of the source's.
    /// Nothing where the copy's layout has one order, every one of `orders`
    /// then being it.
    pub(in crate::build) fn carry_order(&mut self, copy: LocalId, shape: u32, from: LocalId, source: u32, orders: &[Vec<String>]) {
        let (Some(slot), Some(from_slot)) =
            (crate::infer::shape_order_slot(self.a, shape), crate::infer::shape_order_slot(self.a, source))
        else {
            return;
        };
        if orders.is_empty() {
            return;
        }
        let result = &self.a.shapes[shape as usize];
        let classes: Vec<u32> = orders
            .iter()
            .map(|order| {
                result.written_keys.iter().position(|w| w == order)
                    .and_then(|at| result.written_order.get(at).copied())
                    .unwrap_or(0)
            })
            .collect();
        let which = self.into_temp(
            RValue::Load(Place::Field { base: from, index: from_slot, owner: FieldOwner::Shape(source) }),
            Ty::Num,
            Repr::Int,
        );
        let blocks: Vec<BlockId> = classes.iter().map(|_| self.fresh()).collect();
        let join = self.fresh();
        let arms = blocks.iter().enumerate().skip(1).map(|(at, b)| (Const::Int(at as i64), *b)).collect();
        self.terminate(Term::Switch { scrutinee: which, arms, default: blocks[0] });
        for (class, block) in classes.iter().zip(blocks) {
            self.start(block);
            self.emit(StmtKind::Assign(
                Place::Field { base: copy, index: slot, owner: FieldOwner::Shape(shape) },
                RValue::Use(Operand::Const(Const::Int(i64::from(*class)))),
            ));
            self.terminate(Term::Goto(join));
        }
        self.start(join);
    }

    /// What `const { x, ...rest } = p` binds `rest` to: `p`'s own properties
    /// less the ones named, read out of its layout into one of their own, each
    /// present exactly where it was present in `p`. A record's are copied and
    /// the named ones taken back out, its names being data. A union's is
    /// each member's, switched on the member the value holds.
    pub(in crate::build) fn object_rest(&mut self, at: NodeId, src: &Operand, src_ty: &Ty, left: &Ty, named: &[String], span: Span) -> R<Operand> {
        if let Some(rests) = self.a.rest_members.get(&at).cloned() {
            let (rv, ty, repr) = self.dispatch_members(src.clone(), src_ty.inner(), left.clone(), Repr::F64, span, |b, recv, member| {
                let Some((_, rest)) = rests.iter().find(|(m, _)| *m == member) else {
                    return err(b.file, span, format!("the rest of a `{member}` was not typed"));
                };
                let made = b.rest_at(&recv, &member, rest, named, span)?;
                Ok((RValue::Use(made), rest.clone(), Repr::F64))
            })?;
            return Ok(self.materialise(rv, ty, repr));
        }
        self.rest_at(src, src_ty, left, named, span)
    }

    fn rest_at(&mut self, src: &Operand, src_ty: &Ty, left: &Ty, named: &[String], span: Span) -> R<Operand> {
        // A rest at a layout that is a view is built at the layout and handed
        // over as a witness of it, as a literal of one is.
        if let Ty::Iface(idx) = left.inner()
            && !self.a.is_method_shape(*idx)
        {
            let layout = Ty::Shape(*idx);
            let made = self.layout_rest(src, src_ty, &layout, named, span)?;
            let (rv, ty, repr) = self.convert(RValue::Use(made), layout, Repr::F64, left, Repr::F64);
            return Ok(self.materialise(rv, ty, repr));
        }
        self.layout_rest(src, src_ty, left, named, span)
    }

    fn layout_rest(&mut self, src: &Operand, src_ty: &Ty, left: &Ty, named: &[String], span: Span) -> R<Operand> {
        if let Ty::Dict(value) = left.inner() {
            let copy = self.dict_new(value, left.clone());
            let copy = self.into_temp(copy, left.clone(), Repr::F64);
            if matches!(src_ty.inner(), Ty::Unknown | Ty::Any) {
                let (rv, t, r) = self.convert(RValue::Use(src.clone()), src_ty.clone(), Repr::F64, &Ty::Unknown, Repr::F64);
                let val = self.materialise(rv, t, r);
                let given = self.temp(crate::infer::rest_ty(), Repr::F64);
                self.emit(StmtKind::Assign(Place::Local(given), RValue::Use(Operand::Const(Const::Undef))));
                self.spread_record(&val, given);
                let extend = self.rt_call("ts_map_extend", vec![copy.clone(), Operand::Copy(Place::Local(given))], Ty::Void, Repr::Int);
                self.emit(StmtKind::Eval(extend));
            } else {
                let extend = self.rt_call("ts_map_extend", vec![copy.clone(), src.clone()], Ty::Void, Repr::Int);
                self.emit(StmtKind::Eval(extend));
            }
            for name in named {
                let key = Operand::Const(Const::Str(self.intern(name)));
                let gone = self.rt_call("ts_map_delete", vec![copy.clone(), Operand::Const(Const::F64(0)), key], Ty::Bool, Repr::Int);
                self.emit(StmtKind::Eval(gone));
            }
            return Ok(copy);
        }
        let Ty::Shape(rest) = left.inner() else {
            return err(self.file, span, format!("the rest of a `{src_ty}` is not supported"));
        };
        let layout = self.a.shapes[*rest as usize].fields.clone();
        let mut fields = Vec::with_capacity(layout.len());
        let mut present = crate::mir::Presence::default();
        let mut spread = Vec::new();
        match src_ty.inner().clone() {
            Ty::Shape(si) => {
                let mut kept = layout.clone();
                kept.extend(named.iter().map(|n| crate::infer::Field { optional: false, name: n.clone(), ty: Ty::Unknown, repr: Repr::F64 }));
                if let Some(found) = self.wider_extra(si, &kept) {
                    return self.refuse_wider_copy("the rest of", si, found, span);
                }
                let source = self.a.shapes[si as usize].fields.clone();
                let Some(base) = src.local() else { return err(self.file, span, "a rest binding's source has to be in a local") };
                let mut carried = Vec::new();
                for (at, want) in layout.iter().enumerate() {
                    let Some(j) = source.iter().position(|f| f.name == want.name) else {
                        return err(self.file, span, format!("the source has no `{}`", want.name));
                    };
                    fields.push(self.spread_field(base, si, j as u32, &source[j], want, None, span)?);
                    carried.push((j as u32, at as u32));
                }
                self.carried_presence(base, si, carried, &mut present, &mut spread);
            }
            inner @ (Ty::Class(_) | Ty::Iface(_)) => {
                for (at, want) in layout.iter().enumerate() {
                    let read = if let Ty::Iface(_) = &inner {
                        Some(self.member_value(src.clone(), &inner, &want.name, &want.ty)?)
                    } else {
                        self.named_field_value(src, &inner, &want.name, span)?
                    };
                    let Some((rv, ty, repr)) = read else {
                        return err(self.file, span, format!("the rest of a `{src_ty}` cannot read `{}`", want.name));
                    };
                    let (rv, ty, repr) = self.convert(rv, ty, repr, &want.ty, want.repr);
                    fields.push(self.materialise(rv, ty, repr));
                    // A witness's value may not have an optional property,
                    // and the rest has it exactly where that value does.
                    if want.optional && self.a.has_property_adapter(&inner) {
                        self.require_property_receiver(src.clone());
                        let key = Operand::Const(Const::Str(self.intern(&want.name)));
                        let has = self.object_has_property(src.clone(), &inner, key, true)?;
                        let has = self.into_temp(has, Ty::Bool, Repr::Int);
                        spread.push((has, vec![(0, at as u32)]));
                    } else {
                        present.set(at);
                    }
                }
            }
            _ => return err(self.file, span, format!("the rest of a `{src_ty}` is not supported")),
        }
        let object = RValue::Object { shape: *rest, fields, present, spread, on_stack: false };
        let made = self.into_temp(object, left.clone(), Repr::F64);
        // What is left of a value whose layout was made in more than one
        // order is in whichever the value was, less the names taken out.
        if let (Ty::Shape(si), Some(base), Some(copy)) = (src_ty.inner(), src.local(), made.local()) {
            let orders: Vec<Vec<String>> = self.a.shapes[*si as usize].key_orders.iter()
                .map(|order| order.iter().filter(|n| !named.contains(n)).cloned().collect())
                .collect();
            self.carry_order(copy, *rest, base, *si, &orders);
        }
        // And what the value has past its type is left too, none of it
        // being a name the pattern took.
        if let Ty::Shape(si) = src_ty.inner() {
            let came = [crate::build::open::Came::Layout { source: src.clone(), shape: *si }];
            self.carry_rest(&made, *rest, &came)?;
        }
        Ok(made)
    }

    /// One field carried over by a spread, or by `Object.assign`.
    ///
    /// A property the source records as absent is not an own property there,
    /// so it contributes nothing and whatever an earlier source put in the
    /// slot stays: `{ ...a, ...b }` with `b.x` absent answers `a.x`, which is
    /// what node does. This used to be an unconditional load, so the slot took
    /// `b`'s `undefined` while the presence word, which is ORed across the
    /// sources, went on claiming the property was there.
    pub(in crate::build) fn spread_field(
        &mut self,
        base: LocalId,
        si: u32,
        j: u32,
        f: &crate::infer::Field,
        want: &crate::infer::Field,
        prev: Option<Operand>,
        span: Span,
    ) -> R<Operand> {
        let owner = FieldOwner::Shape(si);
        let optional = f.may_be_absent();
        let read = |b: &mut Self| {
            let load = RValue::Load(Place::Field { base, index: j, owner: FieldOwner::Shape(si) });
            let (rv, t, r) = b.convert(load, f.ty.clone(), f.repr, &want.ty, want.repr);
            b.materialise(rv, t, r)
        };
        if !optional || self.presence_of(&owner).is_none() {
            return Ok(read(self));
        }
        let Some(cond) = self.is_present(base, &owner, j) else {
            return err(self.file, span, "this layout records no presence".to_string());
        };
        let out = self.temp(want.ty.clone(), want.repr);
        let there = self.fresh();
        let gone = self.fresh();
        let join = self.fresh();
        self.terminate(Term::If { cond, then: there, else_: gone });

        self.start(there);
        let v = read(self);
        self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(v)));
        self.terminate(Term::Goto(join));

        self.start(gone);
        let keep = prev.unwrap_or_else(|| zero_of(&want.ty, want.repr));
        self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(keep)));
        self.terminate(Term::Goto(join));

        self.start(join);
        Ok(Operand::Copy(Place::Local(out)))
    }

    /// The presence fields copied out of a layout bring with them: present
    /// here exactly where they were present there, which is the source's own
    /// words a bit at a time, and present outright where the source records
    /// nothing, having no absent field to carry. `carried` pairs a field of
    /// the source with the field of ours it fills.
    /// `...(a && { x })` or `...(maybe)`: the source's properties copied
    /// where the value is there, and left as they were where it is not. Each
    /// lands in a local the branch writes, and which of them the source
    /// handed over is a word per thirty-two of its fields, zero where it
    /// handed over none.
    fn conditional_spread(
        &mut self,
        sp: &'a SpreadElement<'a>,
        shape: &crate::infer::Shape,
        values: &mut [Option<Operand>],
        spread: &mut Vec<(Operand, Vec<(u32, u32)>)>,
        steps: &mut Vec<crate::mir::LogStep>,
    ) -> R<()> {
        let arg = sp.argument.without_parentheses();
        let source_ty = match arg {
            Expression::LogicalExpression(l) => self.node_ty(l.right.node_id()),
            other => self.node_ty(other.node_id()).inner().clone(),
        };
        if let Ty::Iface(view) = source_ty.inner() {
            return self.conditional_view_spread(sp, *view, shape, values, spread);
        }
        if let Ty::Class(_) = source_ty.inner() {
            return self.conditional_class_spread(sp, &source_ty, shape, values, spread, steps);
        }
        let Ty::Shape(si) = source_ty.inner().clone() else {
            return err(self.file, sp.span, format!("spreading `{source_ty}` needs a declared layout"));
        };
        let Some(sshape) = self.a.shapes.get(si as usize).cloned() else {
            return err(self.file, sp.span, "unknown object layout");
        };
        let carried: Vec<(u32, u32)> = sshape
            .fields
            .iter()
            .enumerate()
            .filter_map(|(j, f)| shape.fields.iter().position(|g| g.name == f.name).map(|at| (j as u32, at as u32)))
            .collect();
        let mut held = Vec::new();
        for (_, at) in &carried {
            let want = &shape.fields[*at as usize];
            let t = self.temp(want.ty.clone(), want.repr);
            let start = values[*at as usize].clone().unwrap_or_else(|| zero_of(&want.ty, want.repr));
            self.emit(StmtKind::Assign(Place::Local(t), RValue::Use(start)));
            held.push(t);
        }
        let owner = FieldOwner::Shape(si);
        let recorded = self.presence_of(&owner);
        let nwords = match recorded {
            Some(_) => crate::infer::shape_presence_words(self.a, si) as usize,
            None => sshape.fields.len().div_ceil(32),
        };
        let words: Vec<LocalId> = std::iter::repeat_with(|| {
            let w = self.temp(Ty::Num, Repr::Int);
            self.emit(StmtKind::Assign(Place::Local(w), RValue::Use(Operand::Const(Const::Int(0)))));
            w
        })
        .take(nwords)
        .collect();
        let there = self.fresh();
        let done = self.fresh();
        let src = match arg {
            Expression::LogicalExpression(l) => {
                let (rv, t, r) = self.expr(&l.left)?;
                let test = self.materialise(rv, t.clone(), r);
                let cond = self.truthy(test, &t);
                self.terminate(Term::If { cond, then: there, else_: done });
                self.start(there);
                let (rv, t, r) = self.expr(&l.right)?;
                self.materialise(rv, t, r)
            }
            other => {
                let (rv, t, r) = self.expr(other)?;
                let maybe = self.materialise(rv, t.clone(), r);
                let absent = self.is_nullish(maybe.clone(), &t);
                self.terminate(Term::If { cond: absent, then: done, else_: there });
                self.start(there);
                let (rv, t, r) = self.convert(RValue::Use(maybe), t, r, &source_ty, Repr::F64);
                self.materialise(rv, t, r)
            }
        };
        let src = match src.local() {
            Some(_) => src,
            None => self.into_temp(RValue::Use(src), source_ty.clone(), Repr::F64),
        };
        let Some(base) = src.local() else {
            return err(self.file, sp.span, "a spread source has to be in a local");
        };
        for ((j, at), t) in carried.iter().zip(&held) {
            let f = sshape.fields[*j as usize].clone();
            let want = shape.fields[*at as usize].clone();
            let v = self.spread_field(base, si, *j, &f, &want, Some(Operand::Copy(Place::Local(*t))), sp.span)?;
            self.emit(StmtKind::Assign(Place::Local(*t), RValue::Use(v)));
        }
        for (w, word) in words.iter().enumerate() {
            let bits = match recorded {
                Some(first) => RValue::Load(Place::Field { base, index: first + w as u32, owner: owner.clone() }),
                None => {
                    let mask = carried
                        .iter()
                        .filter(|(j, _)| *j as usize / 32 == w)
                        .fold(0i64, |m, (j, _)| m | (1i64 << (j % 32)));
                    RValue::Use(Operand::Const(Const::Int(mask)))
                }
            };
            self.emit(StmtKind::Assign(Place::Local(*word), bits));
        }
        self.terminate(Term::Goto(done));
        self.start(done);
        for ((_, at), t) in carried.iter().zip(&held) {
            values[*at as usize] = Some(Operand::Copy(Place::Local(*t)));
        }
        // Where each word went, for the order a layout that keeps one logs:
        // a property the spread handed over stands where the spread is
        // written, and only in a value the spread happened for, which is what
        // the word says a bit a property.
        let mut placed: HashMap<usize, u32> = HashMap::default();
        for (w, word) in words.iter().enumerate() {
            let pairs: Vec<(u32, u32)> =
                carried.iter().filter(|(j, _)| *j as usize / 32 == w).map(|(j, at)| (j % 32, *at)).collect();
            if !pairs.is_empty() {
                spread.push((Operand::Copy(Place::Local(*word)), pairs));
                placed.insert(w, spread.len() as u32 - 1);
            }
        }
        for name in crate::build::json_key_order(&sshape) {
            let Some(j) = sshape.fields.iter().position(|f| f.name == name) else { continue };
            let Some((_, at)) = carried.iter().find(|(from, _)| *from as usize == j) else { continue };
            let Some(word) = placed.get(&(j / 32)) else { continue };
            steps.push(crate::mir::LogStep::Carried { word: *word, bit: j as u32 % 32, field: *at });
        }
        Ok(())
    }

    /// The same where the source is a view: the value under it is asked for
    /// each property the view declares, since a view says what a value may
    /// have and only the value says what it has, and the word of which ones
    /// it handed over is built a bit at a time from the answers.
    fn conditional_view_spread(
        &mut self,
        sp: &'a SpreadElement<'a>,
        view: u32,
        shape: &crate::infer::Shape,
        values: &mut [Option<Operand>],
        spread: &mut Vec<(Operand, Vec<(u32, u32)>)>,
    ) -> R<()> {
        let source_ty = Ty::Iface(view);
        let fields = self.a.enumerable_fields(&source_ty).unwrap_or_default();
        let carried: Vec<(u32, u32)> = fields
            .iter()
            .enumerate()
            .filter_map(|(j, f)| shape.fields.iter().position(|g| g.name == f.name).map(|at| (j as u32, at as u32)))
            .collect();
        let mut held = Vec::new();
        for (_, at) in &carried {
            let want = &shape.fields[*at as usize];
            let t = self.temp(want.ty.clone(), want.repr);
            let start = values[*at as usize].clone().unwrap_or_else(|| zero_of(&want.ty, want.repr));
            self.emit(StmtKind::Assign(Place::Local(t), RValue::Use(start)));
            held.push(t);
        }
        let words: Vec<LocalId> = std::iter::repeat_with(|| {
            let w = self.temp(Ty::Num, Repr::Int);
            self.emit(StmtKind::Assign(Place::Local(w), RValue::Use(Operand::Const(Const::Int(0)))));
            w
        })
        .take(fields.len().div_ceil(32))
        .collect();
        let (there, done) = (self.fresh(), self.fresh());
        let src = match sp.argument.without_parentheses() {
            Expression::LogicalExpression(l) => {
                let (rv, t, r) = self.expr(&l.left)?;
                let test = self.materialise(rv, t.clone(), r);
                let cond = self.truthy(test, &t);
                self.terminate(Term::If { cond, then: there, else_: done });
                self.start(there);
                let (rv, t, r) = self.expr(&l.right)?;
                self.materialise(rv, t, r)
            }
            other => {
                let (rv, t, r) = self.expr(other)?;
                let maybe = self.materialise(rv, t.clone(), r);
                let absent = self.is_nullish(maybe.clone(), &t);
                self.terminate(Term::If { cond: absent, then: done, else_: there });
                self.start(there);
                let (rv, t, r) = self.convert(RValue::Use(maybe), t, r, &source_ty, Repr::F64);
                self.materialise(rv, t, r)
            }
        };
        for ((j, at), t) in carried.iter().zip(&held) {
            let f = fields[*j as usize].clone();
            let want = shape.fields[*at as usize].clone();
            let key = Operand::Const(Const::Str(self.intern(&f.name)));
            let has = self.object_has_property(src.clone(), &source_ty, key, true)?;
            let has = self.into_temp(has, Ty::Bool, Repr::Int);
            let (read, next) = (self.fresh(), self.fresh());
            self.terminate(Term::If { cond: has, then: read, else_: next });
            self.start(read);
            let (rv, ty, r) = self.member_value(src.clone(), &source_ty, &f.name, &f.ty)?;
            let (rv, _, _) = self.convert(rv, ty, r, &want.ty, want.repr);
            self.emit(StmtKind::Assign(Place::Local(*t), rv));
            let word = words[*j as usize / 32];
            let bit = Operand::Const(Const::Int(1i64 << (j % 32)));
            let marked = self.into_temp(RValue::Binary(BinOp::BitOr, Operand::Copy(Place::Local(word)), bit), Ty::Num, Repr::Int);
            self.emit(StmtKind::Assign(Place::Local(word), RValue::Use(marked)));
            self.terminate(Term::Goto(next));
            self.start(next);
        }
        self.terminate(Term::Goto(done));
        self.start(done);
        for ((_, at), t) in carried.iter().zip(&held) {
            values[*at as usize] = Some(Operand::Copy(Place::Local(*t)));
        }
        for (w, word) in words.iter().enumerate() {
            let pairs: Vec<(u32, u32)> =
                carried.iter().filter(|(j, _)| *j as usize / 32 == w).map(|(j, at)| (j % 32, *at)).collect();
            if !pairs.is_empty() {
                spread.push((Operand::Copy(Place::Local(*word)), pairs));
            }
        }
        Ok(())
    }

    /// Conditional spread of an optional class instance (`C | undefined`).
    fn conditional_class_spread(
        &mut self,
        sp: &'a SpreadElement<'a>,
        source_ty: &Ty,
        shape: &crate::infer::Shape,
        values: &mut [Option<Operand>],
        spread: &mut Vec<(Operand, Vec<(u32, u32)>)>,
        steps: &mut Vec<crate::mir::LogStep>,
    ) -> R<()> {
        let fields = self.a.enumerable_fields(source_ty).unwrap_or_default();
        let carried: Vec<(u32, u32)> = fields
            .iter()
            .enumerate()
            .filter_map(|(j, f)| shape.fields.iter().position(|g| g.name == f.name).map(|at| (j as u32, at as u32)))
            .collect();
        let mut held = Vec::new();
        for (_, at) in &carried {
            let want = &shape.fields[*at as usize];
            let t = self.temp(want.ty.clone(), want.repr);
            let start = values[*at as usize].clone().unwrap_or_else(|| zero_of(&want.ty, want.repr));
            self.emit(StmtKind::Assign(Place::Local(t), RValue::Use(start)));
            held.push(t);
        }
        let words: Vec<LocalId> = std::iter::repeat_with(|| {
            let w = self.temp(Ty::Num, Repr::Int);
            self.emit(StmtKind::Assign(Place::Local(w), RValue::Use(Operand::Const(Const::Int(0)))));
            w
        })
        .take(fields.len().div_ceil(32))
        .collect();
        let (there, done) = (self.fresh(), self.fresh());
        let src = match sp.argument.without_parentheses() {
            Expression::LogicalExpression(l) => {
                let (rv, t, r) = self.expr(&l.left)?;
                let test = self.materialise(rv, t.clone(), r);
                let cond = self.truthy(test, &t);
                self.terminate(Term::If { cond, then: there, else_: done });
                self.start(there);
                let (rv, t, r) = self.expr(&l.right)?;
                self.materialise(rv, t, r)
            }
            other => {
                let (rv, t, r) = self.expr(other)?;
                let maybe = self.materialise(rv, t.clone(), r);
                let absent = self.is_nullish(maybe.clone(), &t);
                self.terminate(Term::If { cond: absent, then: done, else_: there });
                self.start(there);
                let (rv, t, r) = self.convert(RValue::Use(maybe), t, r, source_ty, Repr::F64);
                self.materialise(rv, t, r)
            }
        };
        for ((j, at), t) in carried.iter().zip(&held) {
            let name = &fields[*j as usize].name;
            let want = shape.fields[*at as usize].clone();
            let Some((rv, ty, r)) = self.named_field_value(&src, source_ty, name, sp.span)? else {
                return err(self.file, sp.span, format!("spreading `{source_ty}` cannot read `{name}`"));
            };
            let (rv, _, _) = self.convert(rv, ty, r, &want.ty, want.repr);
            self.emit(StmtKind::Assign(Place::Local(*t), rv));
            let word = words[*j as usize / 32];
            let bit = Operand::Const(Const::Int(1i64 << (j % 32)));
            let marked = self.into_temp(
                RValue::Binary(BinOp::BitOr, Operand::Copy(Place::Local(word)), bit),
                Ty::Num,
                Repr::Int,
            );
            self.emit(StmtKind::Assign(Place::Local(word), RValue::Use(marked)));
        }
        self.terminate(Term::Goto(done));
        self.start(done);
        for ((_, at), t) in carried.iter().zip(&held) {
            values[*at as usize] = Some(Operand::Copy(Place::Local(*t)));
        }
        let mut placed: HashMap<usize, u32> = HashMap::default();
        for (w, word) in words.iter().enumerate() {
            let pairs: Vec<(u32, u32)> =
                carried.iter().filter(|(j, _)| *j as usize / 32 == w).map(|(j, at)| (j % 32, *at)).collect();
            if !pairs.is_empty() {
                spread.push((Operand::Copy(Place::Local(*word)), pairs));
                placed.insert(w, spread.len() as u32 - 1);
            }
        }
        for (j, at) in &carried {
            if let Some(word) = placed.get(&(*j as usize / 32)) {
                steps.push(crate::mir::LogStep::Carried { word: *word, bit: *j % 32, field: *at });
            }
        }
        Ok(())
    }

    /// `...(x as any)` into a layout that is declared: each property the
    /// layout names asked of the value as the program runs, and left as it
    /// was where the value has not got it. `ts_spread_source` says whether
    /// there is anything to ask and stops on a value this cannot read into
    /// a layout; which properties it handed over is a word per thirty-two
    /// fields, as a spread that may not happen hands them over.
    ///
    /// A property the layout requires and nothing wrote is the one thing
    /// only the run can find missing, and it stops there: the slot would
    /// hold a value of no type.
    ///
    /// Into a layout that keeps what its type does not declare the value
    /// may be a record of any keys or an object of a layout the program
    /// boxes, and what it has past the layout's names goes with the copy:
    /// the record it gave is answered, for `carry_rest` to walk.
    fn dynamic_spread(
        &mut self,
        sp: &'a SpreadElement<'a>,
        idx: u32,
        shape: &crate::infer::Shape,
        later: &[bool],
        values: &mut [Option<Operand>],
        spread: &mut Vec<(Operand, Vec<(u32, u32)>)>,
    ) -> R<Operand> {
        let (rv, t, r) = self.expr(&sp.argument)?;
        let (rv, t, r) = self.convert(rv, t, r, &Ty::Unknown, Repr::F64);
        let value = self.materialise(rv, t, r);
        self.spread_asked(idx, shape, value, later, values, spread)
    }

    /// The source layout of `{ ...src, a: x, b: y }` where the literal can be
    /// made as a copy of `src` with `a` and `b` written into it: a spread of
    /// a layout first, then only plain named properties, into a layout that
    /// keeps one order of its properties and nothing past its type.
    fn copies_then_writes(&self, o: &'a ObjectExpression<'a>, idx: u32, shape: &crate::infer::Shape) -> Option<u32> {
        let Some(ObjectPropertyKind::SpreadProperty(sp)) = o.properties.first() else { return None };
        let node = sp.argument.node_id();
        if self.a.is_dynamic_spread(self.scope, node) || self.a.is_conditional_spread(self.scope, node) {
            return None;
        }
        let Some(Ty::Shape(si)) = self.node_ty_opt(node) else { return None };
        let source = self.a.shapes.get(si as usize)?;
        // One order, or a list of each value's own, which the copy carries
        // and a store adds to.
        let single = |sh: &crate::infer::Shape| sh.key_orders.len() <= 1 || sh.ordered;
        if !single(shape)
            || !single(source)
            || crate::infer::shape_order_slot(self.a, si).is_some()
            || crate::infer::shape_order_slot(self.a, idx).is_some()
            || crate::infer::shape_rest_slot(self.a, idx).is_some()
            || self.may_hold_rest(si)
            || self.wider_extra(si, &shape.fields).is_some()
        {
            return None;
        }
        // In an ordered layout a store lists a property it makes present, and
        // only one that may be absent is made present by a store: a required
        // one the source lacks would be written and never listed.
        let plain = o.properties.iter().skip(1).all(|p| match p {
            ObjectPropertyKind::ObjectProperty(p) => {
                p.kind == PropertyKind::Init && !p.method && !p.computed
                    && self.key_name(&p.key).is_some_and(|name| {
                        shape.field(&name).is_some_and(|(_, f)| {
                            (!shape.ordered || f.may_be_absent() || source.field(&name).is_some_and(|(_, g)| !g.may_be_absent()))
                                && source.field(&name).is_none_or(|(_, g)| g.ty == f.ty && g.repr == f.repr)
                        })
                    })
            }
            ObjectPropertyKind::SpreadProperty(_) => false,
        });
        plain.then_some(si)
    }

    /// `{ ...src, a: x }` as the copy of `src` the layout's one copier makes,
    /// with `a` written into it the way `o.a = x` writes it. Read out field by
    /// field at each literal, the spread was a load, a presence test and a
    /// count for every field of the layout at every site: thirty-four of each
    /// at the dozen places upm's argument parser answers a copy of what it
    /// has parsed.
    fn copy_then_write(&mut self, o: &'a ObjectExpression<'a>, si: u32, idx: u32, ty: Ty) -> R<(RValue, Ty, Repr)> {
        let Some(ObjectPropertyKind::SpreadProperty(sp)) = o.properties.first() else { unreachable!("a copy starts with a spread") };
        let (rv, sty, sr) = self.expr(&sp.argument)?;
        let src = self.materialise(rv, sty, sr);
        let copier = self.layout_copier(si, idx, sp.span)?;
        let made = self.user_call(copier, vec![src], ty.clone(), Repr::F64);
        let copy = self.into_temp(made, ty.clone(), Repr::F64);
        let Some(base) = copy.local() else { return err(self.file, o.span, "a copy needs a local") };
        for prop in o.properties.iter().skip(1) {
            let ObjectPropertyKind::ObjectProperty(p) = prop else { continue };
            let Some(name) = self.key_name(&p.key) else { continue };
            let Some((at, field)) = self.a.shapes[idx as usize].field(&name).map(|(at, f)| (at, f.clone())) else { continue };
            let (rv, t, r) = self.expr_as(&p.value, &field.ty, field.repr)?;
            let value = self.materialise(rv, t, r);
            self.emit(StmtKind::Assign(
                Place::Field { base, index: at as u32, owner: FieldOwner::Shape(idx) },
                RValue::Use(value),
            ));
        }
        Ok((RValue::Use(copy), ty, Repr::F64))
    }

    /// The function that copies a value of one layout into another, once for
    /// the pair: what a spread of it writes, field by field and its presence
    /// with it.
    fn layout_copier(&mut self, si: u32, idx: u32, span: Span) -> R<String> {
        if let Some(name) = self.layout_copiers.get(&(si, idx)) { return Ok(name.clone()); }
        let name = format!("ts.layout.copy.{}", self.layout_copiers.len());
        self.layout_copiers.insert((si, idx), name.clone());
        let ty = self.a.shape_ty(idx);
        let saved = self.swap_out();
        self.body = Body::new(name.clone(), (ty.clone(), Repr::F64));
        let input = self.body.new_local(self.a.shape_ty(si), Repr::F64, None);
        self.body.params.push(input);
        let entry = self.fresh();
        self.start_entry(entry);
        let built = (|| -> R<()> {
            let shape = self.a.shapes[idx as usize].clone();
            let source = self.a.shapes[si as usize].clone();
            let mut values: Vec<Option<Operand>> = vec![None; shape.fields.len()];
            let mut written = crate::mir::Presence::default();
            let mut spread: Vec<(Operand, Vec<(u32, u32)>)> = Vec::new();
            let mut carried: Vec<(u32, u32)> = Vec::new();
            for (j, f) in source.fields.iter().enumerate() {
                let Some(at) = shape.fields.iter().position(|g| g.name == f.name) else { continue };
                carried.push((j as u32, at as u32));
                let want = shape.fields[at].clone();
                values[at] = Some(self.spread_field(input, si, j as u32, f, &want, None, span)?);
            }
            self.carried_presence(input, si, carried, &mut written, &mut spread);
            if shape.ordered {
                let mut steps: Vec<crate::mir::LogStep> = Vec::new();
                self.spread_log(input, si, &shape, &mut steps, &mut spread);
                written.log = Some(steps);
            }
            // A field the target requires is there in every value of it: the
            // source has it, or the literal writes it, which a store marks
            // only for a field that may be absent.
            for (at, field) in shape.fields.iter().enumerate() {
                if !field.may_be_absent() {
                    written.set(at);
                }
            }
            let fields: Vec<Operand> = values
                .into_iter()
                .enumerate()
                .map(|(i, v)| v.unwrap_or_else(|| zero_of(&shape.fields[i].ty, shape.fields[i].repr)))
                .collect();
            let object = RValue::Object { shape: idx, fields, present: written, spread, on_stack: false };
            let out = self.into_temp(object, ty.clone(), Repr::F64);
            self.terminate(Term::Return(Some(out)));
            Ok(())
        })();
        let body = std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int)));
        self.swap_in(saved);
        built?;
        self.extra.push(body);
        Ok(name)
    }

    /// The properties of a literal's layout that an entry after `at` writes
    /// whatever the run does: one written out by name, and one a later
    /// spread's source declares without calling it optional.
    fn written_after(&self, o: &'a ObjectExpression<'a>, at: usize, shape: &crate::infer::Shape) -> Vec<bool> {
        let mut later = vec![false; shape.fields.len()];
        let mut mark = |name: &str| {
            if let Some((index, _)) = shape.field(name) {
                later[index] = true;
            }
        };
        for prop in o.properties.iter().skip(at + 1) {
            match prop {
                ObjectPropertyKind::ObjectProperty(p) if p.kind == PropertyKind::Init => {
                    if let Some(name) = self.key_name(&p.key) {
                        mark(&name);
                    }
                }
                ObjectPropertyKind::SpreadProperty(sp) => {
                    let node = sp.argument.node_id();
                    if self.a.is_dynamic_spread(self.scope, node) || self.a.is_conditional_spread(self.scope, node) {
                        continue;
                    }
                    if let Some(Ty::Shape(source)) = self.node_ty_opt(node)
                        && let Some(from) = self.a.shapes.get(source as usize)
                    {
                        for f in from.fields.iter().filter(|f| !f.may_be_absent()) {
                            mark(&f.name);
                        }
                    }
                }
                _ => {}
            }
        }
        later
    }

    /// The asking `dynamic_spread` does, of the `unknown` it was handed.
    fn spread_asked(
        &mut self,
        idx: u32,
        shape: &crate::infer::Shape,
        value: Operand,
        later: &[bool],
        values: &mut [Option<Operand>],
        spread: &mut Vec<(Operand, Vec<(u32, u32)>)>,
    ) -> R<Operand> {
        // A layout that keeps what its type does not declare takes every
        // property the value has, and is handed the record they are in.
        let keeps = crate::infer::shape_rest_slot(self.a, idx).is_some();
        let given = keeps.then(|| {
            let given = self.temp(crate::infer::rest_ty(), Repr::F64);
            self.emit(StmtKind::Assign(Place::Local(given), RValue::Use(Operand::Const(Const::Undef))));
            given
        });
        let unwritten: Vec<bool> = values.iter().map(Option::is_none).collect();
        let held: Vec<LocalId> = shape
            .fields
            .iter()
            .zip(values.iter())
            .map(|(want, before)| {
                let local = self.temp(want.ty.clone(), want.repr);
                let start = before.clone().unwrap_or_else(|| zero_of(&want.ty, want.repr));
                self.emit(StmtKind::Assign(Place::Local(local), RValue::Use(start)));
                local
            })
            .collect();
        let words: Vec<LocalId> = std::iter::repeat_with(|| {
            let word = self.temp(Ty::Num, Repr::Int);
            self.emit(StmtKind::Assign(Place::Local(word), RValue::Use(Operand::Const(Const::Int(0)))));
            word
        })
        .take(shape.fields.len().div_ceil(32))
        .collect();
        let slots = Ty::Dict(Arc::new(Ty::Unknown));
        let (there, done) = (self.fresh(), self.fresh());
        let is_js = self.graph.unit(self.file).program.source_type.is_javascript();
        let record = match given {
            Some(given) => {
                self.spread_record(&value, given);
                let gave = Operand::Copy(Place::Local(given));
                let gives = self.into_temp(RValue::Binary(BinOp::Ne, gave.clone(), Operand::Const(Const::Undef)), Ty::Bool, Repr::Int);
                self.terminate(Term::If { cond: gives, then: there, else_: done });
                self.start(there);
                let (rv, _, _) = self.convert(RValue::Use(gave), crate::infer::rest_ty(), Repr::F64, &slots, Repr::F64);
                self.into_temp(rv, slots.clone(), Repr::F64)
            }
            None if is_js => {
                let tmp = self.temp(crate::infer::rest_ty(), Repr::F64);
                self.emit(StmtKind::Assign(Place::Local(tmp), RValue::Use(Operand::Const(Const::Undef))));
                self.spread_record(&value, tmp);
                let gave = Operand::Copy(Place::Local(tmp));
                let gives = self.into_temp(RValue::Binary(BinOp::Ne, gave.clone(), Operand::Const(Const::Undef)), Ty::Bool, Repr::Int);
                self.terminate(Term::If { cond: gives, then: there, else_: done });
                self.start(there);
                let (rv, _, _) = self.convert(RValue::Use(gave), crate::infer::rest_ty(), Repr::F64, &slots, Repr::F64);
                self.into_temp(rv, slots.clone(), Repr::F64)
            }
            None => {
                let names = self.layout_names(idx);
                let gives = self.rt_call("ts_spread_source", vec![value.clone(), names], Ty::Bool, Repr::Int);
                let gives = self.materialise(gives, Ty::Bool, Repr::Int);
                self.terminate(Term::If { cond: gives, then: there, else_: done });
                self.start(there);
                let record = self.sum_get(&Ty::Unknown, &slots, value);
                self.into_temp(record, slots.clone(), Repr::F64)
            }
        };
        for (at, want) in shape.fields.iter().enumerate() {
            let key = Operand::Const(Const::Str(self.intern(&want.name)));
            let has = self.object_has_property(record.clone(), &slots, key.clone(), false)?;
            let has = self.materialise(has, Ty::Bool, Repr::Int);
            let (take, next) = (self.fresh(), self.fresh());
            self.terminate(Term::If { cond: has, then: take, else_: next });
            self.start(take);
            let load = self.record_value(record.clone(), key);
            let given = self.narrowed_slot(load, &want.ty, want.repr)?;
            self.emit(StmtKind::Assign(Place::Local(held[at]), RValue::Use(given)));
            let word = words[at / 32];
            let with = self.into_temp(
                RValue::Binary(BinOp::BitOr, Operand::Copy(Place::Local(word)), Operand::Const(Const::Int(1i64 << (at % 32)))),
                Ty::Num,
                Repr::Int,
            );
            self.emit(StmtKind::Assign(Place::Local(word), RValue::Use(with)));
            self.terminate(Term::Goto(next));
            self.start(next);
        }
        self.terminate(Term::Goto(done));
        self.start(done);
        for (at, want) in shape.fields.iter().enumerate() {
            if !unwritten[at] || want.may_be_absent() || later.get(at).copied().unwrap_or(false) {
                continue;
            }
            let bit = self.into_temp(
                RValue::Binary(BinOp::BitAnd, Operand::Copy(Place::Local(words[at / 32])), Operand::Const(Const::Int(1i64 << (at % 32)))),
                Ty::Num,
                Repr::Int,
            );
            let given = self.into_temp(RValue::Binary(BinOp::Ne, bit, Operand::Const(Const::Int(0))), Ty::Bool, Repr::Int);
            let (ok, missing) = (self.fresh(), self.fresh());
            self.terminate(Term::If { cond: given, then: ok, else_: missing });
            self.start(missing);
            let refuse = self.rt_call("ts_unknown_cast", vec![], Ty::Void, Repr::Int);
            self.emit(StmtKind::Eval(refuse));
            self.terminate(Term::Unreachable);
            self.start(ok);
        }
        for (at, local) in held.iter().enumerate() {
            values[at] = Some(Operand::Copy(Place::Local(*local)));
        }
        for (w, word) in words.iter().enumerate() {
            let pairs: Vec<(u32, u32)> = (0..shape.fields.len())
                .filter(|at| at / 32 == w)
                .map(|at| ((at % 32) as u32, at as u32))
                .collect();
            spread.push((Operand::Copy(Place::Local(*word)), pairs));
        }
        Ok(given.map_or(Operand::Const(Const::Undef), |given| Operand::Copy(Place::Local(given))))
    }

    pub(in crate::build) fn carried_presence(
        &mut self,
        base: LocalId,
        source: u32,
        carried: Vec<(u32, u32)>,
        written: &mut crate::mir::Presence,
        spread: &mut Vec<(Operand, Vec<(u32, u32)>)>,
    ) {
        let owner = FieldOwner::Shape(source);
        let Some(first) = self.presence_of(&owner) else {
            for (_, at) in carried {
                written.set(at as usize);
            }
            return;
        };
        for word in 0..crate::infer::shape_presence_words(self.a, source) {
            let pairs: Vec<(u32, u32)> =
                carried.iter().filter(|(from, _)| from / 32 == word).map(|(from, to)| (from % 32, *to)).collect();
            if pairs.is_empty() {
                continue;
            }
            let bits = self.into_temp(
                RValue::Load(Place::Field { base, index: first + word, owner: owner.clone() }),
                Ty::Num,
                Repr::Int,
            );
            spread.push((bits, pairs));
        }
    }

    pub(in crate::build) fn array_lit(&mut self, a: &'a ArrayExpression<'a>) -> R<(RValue, Ty, Repr)> {
        let node = a.node_id();
        let ty = self.node_ty(node);
        if let Ty::Tuple(items) = ty.inner().clone() {
            let Some(&shape) = self.a.tuple_shape.get(items.as_slice()) else {
                return err(self.file, a.span, format!("`{}` has no tuple layout", self.a.show(&ty)));
            };
            let mut fields = Vec::new();
            // A tuple spread into the literal is its positions written out,
            // each read from the one value and held to where it lands.
            if a.elements.iter().any(|el| matches!(el, ArrayExpressionElement::SpreadElement(_))) {
                for el in &a.elements {
                    if let ArrayExpressionElement::SpreadElement(sp) = el {
                        let (rv, t, r) = self.expr(&sp.argument)?;
                        let Ty::Tuple(parts) = t.clone() else {
                            return err(self.file, sp.span, "only a tuple is spread into a tuple here");
                        };
                        let Some(&source) = self.a.tuple_shape.get(parts.as_slice()) else {
                            return err(self.file, sp.span, "unknown tuple layout");
                        };
                        let from = self.materialise(rv, t, r);
                        let Some(base) = from.local() else {
                            return err(self.file, sp.span, "this tuple is not supported yet in the MIR builder");
                        };
                        for (index, part) in parts.iter().enumerate() {
                            let want = items.get(fields.len()).cloned().unwrap_or(Ty::Void);
                            let read = RValue::Load(Place::Field {
                                base,
                                index: index as u32,
                                owner: FieldOwner::Tuple(source),
                            });
                            let (rv, t, r) = self.convert(read, part.clone(), Repr::F64, &want, Repr::F64);
                            fields.push(self.materialise(rv, t, r));
                        }
                    } else if let Some(e) = el.as_expression() {
                        let want = items.get(fields.len()).cloned().unwrap_or(Ty::Void);
                        let (rv, t, r) = self.expr_as(e, &want, Repr::F64)?;
                        fields.push(self.materialise(rv, t, r));
                    } else {
                        return err(self.file, a.span, "a hole in a tuple is not supported yet in the MIR builder");
                    }
                }
                let length = Operand::Const(Const::Int(fields.len() as i64));
                for want in items.iter().skip(fields.len()) {
                    fields.push(zero_of(want, Repr::F64));
                }
                return Ok((RValue::Tuple { shape, items: fields, length, on_stack: false }, ty, Repr::F64));
            }
            for (i, el) in a.elements.iter().enumerate() {
                let Some(e) = el.as_expression() else {
                    return err(self.file, a.span, "a hole in a tuple is not supported yet in the MIR builder");
                };
                let want = items.get(i).cloned().unwrap_or(Ty::Void);
                let (rv, t, r) = self.expr_as(e, &want, Repr::F64)?;
                let o = self.materialise(rv, t.clone(), r);
                let later =
                    self.rest_impure(a.elements[i + 1..].iter().map(|x| x.as_expression()));
                fields.push(self.snapshot(o, &t, r, later));
            }
            // A trailing optional position the literal left off is still a
            // slot in the layout, and one nothing writes holds whatever the
            // allocation gave it. `undefined` is what reading it answers.
            // An optional number's absence is one of its spare NaNs rather
            // than a null pointer, which is what `zero_of` knows and a bare
            // `undefined` here did not: `a[1] ?? -1` answered `0`.
            for want in items.iter().skip(fields.len()) {
                fields.push(zero_of(want, Repr::F64));
            }
            let length = Operand::Const(Const::Int(a.elements.len() as i64));
            return Ok((RValue::Tuple { shape, items: fields, length, on_stack: false }, ty, Repr::F64));
        }
        let Ty::Array(elem) = ty.inner().clone() else {
            return err(self.file, a.span, "an array literal of this type is not supported yet in the MIR builder");
        };
        let elem_repr = self.elem_r(&elem);
        // A literal with no spread is built in one go, which is the common case
        // and lets the elements be stored straight into the payload.
        if !a.elements.iter().any(|e| matches!(e, ArrayExpressionElement::SpreadElement(_))) {
            let mut items = Vec::new();
            for el in &a.elements {
                let Some(e) = el.as_expression() else {
                    return err(self.file, 
                        a.span,
                        "holes in array literals are not supported yet in the MIR builder",
                    );
                };
                let (rv, t, r) = self.elem_as(e, &elem, elem_repr)?;
                let o = self.materialise(rv, t.clone(), r);
                let seen = items.len();
                let later =
                    self.rest_impure(a.elements[seen + 1..].iter().map(|x| x.as_expression()));
                items.push(self.snapshot(o, &t, r, later));
            }
            return Ok((RValue::Array { elem: (*elem).clone(), elem_repr, items, on_stack: false }, ty, Repr::F64));
        }

        // With a spread the length is not known until it is run, so the array
        // is grown as it goes.
        let out = self.growing_array(&ty, &elem, elem_repr);
        for el in &a.elements {
            match el {
                ArrayExpressionElement::SpreadElement(sp) => self.spread_into(out, sp, &elem, elem_repr)?,
                other => {
                    let Some(e) = other.as_expression() else {
                        return err(self.file, 
                            a.span,
                            "holes in array literals are not supported yet in the MIR builder",
                        );
                    };
                    let (rv, t, r) = self.elem_as(e, &elem, elem_repr)?;
                    let v = self.materialise(rv, t, r);
                    self.push_slot(out, v, &elem, elem_repr);
                }
            }
        }
        Ok((RValue::Use(Operand::Copy(Place::Local(out))), ty, Repr::F64))
    }

    /// One more element at the end of an array being gathered, held as the
    /// array holds its elements.
    fn push_slot(&mut self, out: LocalId, v: Operand, elem: &Ty, elem_repr: Repr) {
        let slot = self.slot_temp(elem.clone(), elem_repr, &Operand::Copy(Place::Local(out)));
        let call = self.rt_call("ts_array_push_slot", vec![Operand::Copy(Place::Local(out))], elem.clone(), elem_repr);
        self.emit(StmtKind::Assign(Place::Local(slot), call));
        self.emit(StmtKind::Assign(Place::Cell(slot), RValue::Use(v)));
    }

    /// The arguments of a call that takes any number of one type, gathered
    /// into an array where one of them is a spread: `join(dir, ...parts,
    /// name)` is as many segments as `parts` turns out to hold.
    pub(in crate::build) fn gathered_arguments(
        &mut self,
        c: &'a CallExpression<'a>,
        elem: &Ty,
        elem_repr: Repr,
    ) -> R<Operand> {
        let ty = Ty::Array(Arc::new(elem.clone()));
        let out = self.growing_array(&ty, elem, elem_repr);
        for arg in &c.arguments {
            match arg {
                Argument::SpreadElement(sp) => self.spread_into(out, sp, elem, elem_repr)?,
                other => {
                    let Some(e) = other.as_expression() else { continue };
                    let (rv, t, r) = self.elem_as(e, elem, elem_repr)?;
                    let v = self.materialise(rv, t, r);
                    self.push_slot(out, v, elem, elem_repr);
                }
            }
        }
        Ok(Operand::Copy(Place::Local(out)))
    }

    /// An empty array of `elem` to push into, for a literal or a gathering
    /// whose length is not known until it runs.
    pub(in crate::build) fn growing_array(&mut self, ty: &Ty, elem: &Ty, elem_repr: Repr) -> LocalId {
        let out = self.temp(ty.clone(), Repr::F64);
        let (size, _) = elem.layout(elem_repr, self.a.target);
        let seed = self.rt_call(
            "ts_array_new",
            vec![
                Operand::Const(Const::Int(size as i64)),
                Operand::Const(Const::Int(0)),
                elem_ops_operand(elem),
            ],
            ty.clone(),
            Repr::F64,
        );
        self.emit(StmtKind::Assign(Place::Local(out), seed));
        out
    }

    /// Everything a spread holds, pushed onto the array in `out` as `elem`.
    fn spread_into(&mut self, out: LocalId, sp: &'a SpreadElement<'a>, elem: &Ty, elem_repr: Repr) -> R<()> {
        // A table, or one of the three views over it, is walked straight into
        // the array: one pass over the entries in place rather than a snapshot
        // copied a second time.
        if let Some((table, walk)) = crate::api::map::walked(&sp.argument)
            && let Some(cty) = self.node_ty_opt(table.node_id())
            && matches!(cty.inner(), Ty::Map(..) | Ty::Set(_))
        {
            let (rv, t, r) = self.expr(table)?;
            let recv = self.materialise(rv, t, r);
            return self.spread_table(out, recv, &cty, walk, elem, elem_repr, sp.span);
        }
        let (rv, st, sr) = self.expr(&sp.argument)?;
        let src = self.materialise(rv, st.clone(), sr);
        self.append_iterable(out, src, &st, elem, elem_repr, sp.span)
    }

    /// Every value an iterable hands over, appended to the array in `out` as
    /// `elem`, a union of iterables a member at a time.
    fn append_iterable(
        &mut self,
        out: LocalId,
        src: Operand,
        st: &Ty,
        elem: &Ty,
        elem_repr: Repr,
        span: Span,
    ) -> R<()> {
        let st = st.clone();
        // A union of iterables is each member's values, whichever it holds.
        if matches!(st.inner(), Ty::Sum(_)) {
            let (rv, _, _) = self.dispatch_members(src, st.inner(), Ty::Void, Repr::Int, span, |b, member, ty| {
                b.append_iterable(out, member, &ty, elem, elem_repr, span)?;
                Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::Int))
            })?;
            self.emit(StmtKind::Eval(rv));
            return Ok(());
        }
        // An array that never holds anything adds nothing.
        if matches!(st.inner(), Ty::Array(e) if **e == Ty::Never) {
            return Ok(());
        }
        let table_walk = match st.inner() {
            Ty::Map(..) => Some(Walk::Entries),
            Ty::Set(_) => Some(Walk::Keys),
            _ => None,
        };
        if let Some(walk) = table_walk {
            return self.spread_table(out, src, &st, walk, elem, elem_repr, span);
        }
        // A generator is drained a step at a time rather than snapshotted
        // first: it may be endless, and an array of everything it will ever
        // yield is not a thing to build on the way to building one.
        let iterator = self.sync_iterator_of(&src, &st, span)?;
        if let Some(iterator) = iterator {
            return self.drain_iterator(out, iterator, elem, elem_repr);
        }
        // Spreading a string walks it by code point, which is what the
        // iterator protocol does; splitting on "" would give UTF-16 code units
        // instead and break outside the BMP.
        let src = if st.inner() == &Ty::Str {
            let chars = self.rt_call("ts_str_chars", vec![src], Ty::Array(Arc::new(Ty::Str)), Repr::F64);
            self.materialise(chars, Ty::Array(Arc::new(Ty::Str)), Repr::F64)
        } else if matches!(st.inner(), Ty::Array(_) | Ty::TypedArray(_)) {
            // A typed array is walked by index like any other, and the load
            // out of its payload is what widens a byte into the `number` the
            // destination holds.
            src
        } else if matches!(st.inner(), Ty::Unknown | Ty::Any) {
            let arr_ty = Ty::Array(Arc::new(Ty::Unknown));
            let (rv, t, r) = self.convert(RValue::Use(src), st.clone(), Repr::F64, &Ty::Unknown, Repr::F64);
            let boxed = self.materialise(rv, t, r);
            let narrowed = self.narrowed_slot(RValue::Use(boxed), &arr_ty, Repr::F64)?;
            return self.append_iterable(out, narrowed, &arr_ty, elem, elem_repr, span);
        } else if matches!(st.inner(), Ty::MatchResult | Ty::TemplateStrings) {
            // An array of strings word for word, the first field of the match.
            let strings = Ty::Array(Arc::new(Ty::Str));
            let (rv, t, r) = self.convert(RValue::Use(src), st.clone(), Repr::F64, &strings, Repr::F64);
            let strings_src = self.materialise(rv, t, r);
            return self.append_iterable(out, strings_src, &strings, elem, elem_repr, span);
        } else if let Some((pairs, _)) = self.name_value_pairs(src.clone(), &st, span)? {
            pairs
        } else if matches!(st.inner(), Ty::Segments(_)) {
            // Spreading segments builds the same array `for...of` walks, and
            // the record's counting operations travel as an argument for the
            // same reason they do there.
            let ops = crate::build::elem_ops_operand(elem);
            let arr = self.rt_call(
                "ts_intl_segments_all",
                vec![src, ops],
                Ty::Array(Arc::new(elem.clone())),
                Repr::F64,
            );
            self.materialise(arr, Ty::Array(Arc::new(elem.clone())), Repr::F64)
        } else if let Ty::Tuple(items) = st.inner().clone() {
            let array = Operand::Copy(Place::Local(out));
            return self.walk_tuple(&src, &items, |b, _, ty, load| {
                let (rv, ty, repr) = b.convert(load, ty.clone(), Repr::F64, elem, elem_repr);
                let value = b.materialise(rv, ty, repr);
                b.push_array(&array, value, elem, repr);
                Ok(())
            });
        } else {
            return err(self.file, span, format!("spreading {st} is not supported yet in the MIR builder"));
        };
        self.append_all(out, src, elem, elem_repr, span)
    }

    /// The pairs a `Headers` or a `URLSearchParams` walks as, in the order
    /// `entries()` answers them, as an array of `[name, value]`.
    pub(in crate::build) fn name_value_pairs(&mut self, src: Operand, st: &Ty, span: Span) -> R<Option<(Operand, Ty)>> {
        let (keys, values) = match st.inner() {
            Ty::Headers => ("ts_headers_keys", "ts_headers_values"),
            Ty::SearchParams => ("ts_params_keys", "ts_params_values"),
            _ => return Ok(None),
        };
        let arr_ty = Ty::Array(Arc::new(Ty::tuple(vec![Ty::Str, Ty::Str])));
        let rv = self.zip_entries(src, keys, values, &Ty::Str, &Ty::Str, span)?;
        Ok(Some((self.materialise(rv, arr_ty.clone(), Repr::F64), arr_ty)))
    }

    /// What a spread argument walks: the array or tuple it already is, or,
    /// for any other iterable, the array `[...x]` would build, whose element
    /// the checker recorded.
    pub(in crate::build) fn spread_source(&mut self, sp: &'a SpreadElement<'a>) -> R<(Operand, Ty, Repr)> {
        let Some(elem) = self.a.spread_elems.get(&sp.argument.node_id()).cloned() else {
            let (rv, ty, repr) = self.expr(&sp.argument)?;
            return Ok((self.materialise(rv, ty.clone(), repr), ty, repr));
        };
        let ty = Ty::Array(Arc::new(elem.clone()));
        let elem_repr = self.elem_r(&elem);
        let out = self.growing_array(&ty, &elem, elem_repr);
        self.spread_into(out, sp, &elem, elem_repr)?;
        Ok((Operand::Copy(Place::Local(out)), ty, Repr::F64))
    }

    /// `[...m]`, `[...s]` and a spread of one of the three views: the walk
    /// in place with a push as its body, each element converted to what the
    /// array holds.
    fn spread_table(
        &mut self, out: LocalId, recv: Operand, cty: &Ty, walk: Walk, elem: &Ty, elem_repr: Repr, span: Span,
    ) -> R<()> {
        let array = Operand::Copy(Place::Local(out));
        self.walk_table(recv, cty, walk, span, |b, item, _, _| {
            let (value, ty) = item.element(b, span)?;
            let (rv, t, r) = b.convert(RValue::Use(value), ty, Repr::F64, elem, elem_repr);
            let value = b.materialise(rv, t, r);
            b.push_array(&array, value, elem, elem_repr);
            Ok(())
        })
    }

    /// An expression read where an array of values is: an array or a tuple
    /// as it is, and any other iterable as the array `[...e]` builds, each
    /// element at its own representation. `Promise.all(map.values())` is the
    /// case, the standard taking an iterable wherever it takes a list.
    pub(in crate::build) fn expr_as_array(&mut self, e: &'a Expression<'a>) -> R<(RValue, Ty, Repr)> {
        let (rv, t, r) = self.expr(e)?;
        self.value_as_array(rv, t, r, e.span())
    }

    /// `expr_as_array` over a value already built.
    pub(in crate::build) fn value_as_array(&mut self, rv: RValue, t: Ty, r: Repr, span: Span) -> R<(RValue, Ty, Repr)> {
        if matches!(t.inner(), Ty::Headers | Ty::SearchParams) {
            let src = self.materialise(rv, t.clone(), r);
            let (pairs, ty) = self.name_value_pairs(src, &t, span)?.expect("a type with name and value pairs");
            return Ok((RValue::Use(pairs), ty, Repr::F64));
        }
        let walk = match t.inner() {
            Ty::Map(..) => Some(Walk::Entries),
            Ty::Set(_) => Some(Walk::Keys),
            _ => None,
        };
        let elem = match t.inner() {
            Ty::Map(k, v) => Ty::tuple(vec![(**k).clone(), (**v).clone()]),
            Ty::Set(e) | Ty::Gen(e, ..) | Ty::Iter(e) => (**e).clone(),
            Ty::FormData(value) => Ty::tuple(vec![Ty::Str, Ty::Sum(*value)]),
            Ty::Class(c) => match self.a.iterator_method(c, false).map(|(_, e)| e).or_else(|| self.sync_iterable_elem_of(&t)) {
                Some(e) => e,
                None => return Ok((rv, t, r)),
            },
            Ty::Shape(_) | Ty::Iface(_) => match self.sync_iterable_elem_of(&t) {
                Some(e) => e,
                None => return Ok((rv, t, r)),
            },
            _ => return Ok((rv, t, r)),
        };
        let src = self.materialise(rv, t.clone(), r);
        let er = self.a.elem_repr(&elem);
        let array = Ty::Array(Arc::new(elem.clone()));
        let out = self.growing_array(&array, &elem, er);
        match walk {
            Some(walk) => self.spread_table(out, src, &t, walk, &elem, er, span)?,
            None => {
                let Some(iterator) = self.sync_iterator_of(&src, &t, span)? else {
                    return err(self.file, span, format!("a `{t}` is not iterable"));
                };
                self.drain_iterator(out, iterator, &elem, er)?;
            }
        }
        Ok((RValue::Use(Operand::Copy(Place::Local(out))), array, Repr::F64))
    }

    /// The iterator a value other than an array, a string or a table walks,
    /// and how it is stepped: a generator, a builtin iterator, or the
    /// generator a class of the program's own answers from its iteration
    /// member, so `[...r]`, `new Set(r)` and `for (const v of r)` reach it by
    /// one path.
    pub(in crate::build) fn sync_iterator_of(&mut self, src: &Operand, st: &Ty, span: Span) -> R<Option<(Operand, Ty, SyncIterator)>> {
        Ok(match st.inner() {
            Ty::Gen(e, ..) => Some((src.clone(), (**e).clone(), SyncIterator::Generator)),
            Ty::Iter(e) => Some((src.clone(), (**e).clone(), SyncIterator::Iterator)),
            Ty::FormData(value) => {
                let value = Ty::Sum(*value);
                let (rv, ty, repr) = self.formdata_iterator(src.clone(), &value, 2, span)?;
                let iterator = self.materialise(rv, ty, repr);
                Some((iterator, Ty::tuple(vec![Ty::Str, value]), SyncIterator::Iterator))
            }
            Ty::Class(cname) => {
                let cname = cname.clone();
                match self.iteration_method(src, &cname, false)? {
                    Some((held, e, ty)) => Some((
                        held,
                        e,
                        if matches!(ty, Ty::Iter(_)) { SyncIterator::Iterator } else { SyncIterator::Generator },
                    )),
                    None => {
                        if let Some(elem) = self.sync_iterable_elem_of(st) {
                            let has_iter = self.a.iterator_of(st).is_some();
                            let gen_ty = Ty::Gen(Arc::new(elem.clone()), Arc::new(Ty::Undef), Arc::new(Ty::Unknown));
                            let start = self.sync_protocol_generator(st, &gen_ty, has_iter, span)?;
                            let rv = self.call_with(Callee::Static(start), vec![src.clone()], gen_ty.clone(), Repr::F64);
                            let g = self.materialise(rv, gen_ty, Repr::F64);
                            Some((g, elem, SyncIterator::Generator))
                        } else {
                            return err(self.file, span, format!("`{cname}` has no `[Symbol.iterator]` to walk"));
                        }
                    }
                }
            }
            Ty::Shape(_) | Ty::Iface(_) | Ty::Fn(_) => {
                if self.a.iterator_of(st).is_some() {
                    let (held, held_ty, _) =
                        self.call_protocol_member(src.clone(), st, crate::infer::ITERATOR, Vec::new(), span)?;
                    match held_ty.inner() {
                        Ty::Gen(e, ..) => Some((held, (**e).clone(), SyncIterator::Generator)),
                        Ty::Iter(e) => Some((held, (**e).clone(), SyncIterator::Iterator)),
                        _ => {
                            let elem = self.sync_iterable_elem_of(st).unwrap_or(Ty::Unknown);
                            let gen_ty = Ty::Gen(Arc::new(elem.clone()), Arc::new(Ty::Undef), Arc::new(Ty::Unknown));
                            let start = self.sync_protocol_generator(&held_ty, &gen_ty, false, span)?;
                            let rv = self.call_with(Callee::Static(start), vec![held], gen_ty.clone(), Repr::F64);
                            let g = self.materialise(rv, gen_ty, Repr::F64);
                            Some((g, elem, SyncIterator::Generator))
                        }
                    }
                } else if let Some(elem) = self.sync_iterable_elem_of(st) {
                    let gen_ty = Ty::Gen(Arc::new(elem.clone()), Arc::new(Ty::Undef), Arc::new(Ty::Unknown));
                    let start = self.sync_protocol_generator(st, &gen_ty, false, span)?;
                    let rv = self.call_with(Callee::Static(start), vec![src.clone()], gen_ty.clone(), Repr::F64);
                    let g = self.materialise(rv, gen_ty, Repr::F64);
                    Some((g, elem, SyncIterator::Generator))
                } else {
                    None
                }
            }
            _ => None,
        })
    }

    /// Every value a generator has left, appended to an array as it arrives.
    ///
    /// The same three instructions `for_of_generator` steps with, over a push
    /// instead of a body: there is no intermediate array, because the only
    /// reason to build one would be to copy it into this one. A generator that
    /// never ends does not end here either, which is what it does in node.
    pub(in crate::build) fn drain_iterator(&mut self, out: LocalId, (iterator, source, kind): (Operand, Ty, SyncIterator), elem: &Ty, elem_repr: Repr) -> R<()> {
        let head = self.fresh();
        let body = self.fresh();
        let end = self.fresh();
        self.terminate(Term::Goto(head));

        self.start(head);
        let raw = self.sync_iteration_step(iterator, &source, kind, body, end)?;
        let (conv, _, _) = self.convert(RValue::Use(raw), source, Repr::F64, elem, elem_repr);
        let v = self.materialise(conv, elem.clone(), elem_repr);
        let slot = self.slot_temp(elem.clone(), elem_repr, &Operand::Copy(Place::Local(out)));
        let push = self.rt_call(
            "ts_array_push_slot",
            vec![Operand::Copy(Place::Local(out))],
            elem.clone(),
            elem_repr,
        );
        self.emit(StmtKind::Assign(Place::Local(slot), push));
        self.emit(StmtKind::Assign(Place::Cell(slot), RValue::Use(v)));
        self.terminate(Term::Goto(head));

        self.start(end);
        Ok(())
    }

    /// A template literal is a left-to-right fold of concatenations, with each
    /// interpolation converted by what it is.
    pub(in crate::build) fn template(&mut self, t: &'a TemplateLiteral<'a>) -> R<(RValue, Ty, Repr)> {
        self.template_text(t, false)
    }

    /// The same over each piece's text as written, which is `String.raw`.
    pub(in crate::build) fn template_text(
        &mut self,
        t: &'a TemplateLiteral<'a>,
        written: bool,
    ) -> R<(RValue, Ty, Repr)> {
        let mut parts: Vec<Operand> = Vec::new();
        let mut exprs = t.expressions.iter();
        let mut seen = 0usize;
        for (i, q) in t.quasis.iter().enumerate() {
            let raw = if written {
                q.value.raw.to_string()
            } else {
                q.value.cooked.as_ref().map(|c| c.to_string()).unwrap_or_default()
            };
            if !raw.is_empty() || (i == 0 && t.quasis.len() == 1) {
                let s = self.intern(&raw);
                parts.push(Operand::Const(Const::Str(s)));
            }
            if let Some(e) = exprs.next() {
                let (rv, ety, er) = self.expr(e)?;
                let o = self.materialise(rv, ety.clone(), er);
                // The quasis are constants, so only a later hole can move this
                // read: `${i++}${i}` is two values and not one twice.
                let later = self.rest_impure(t.expressions[seen + 1..].iter().map(Some));
                let o = self.snapshot(o, &ety, er, later);
                parts.push(self.to_string_op(o, &ety, er, e.span())?);
                seen += 1;
            }
        }
        Ok(self.join_parts(parts))
    }

    /// The pieces of a concatenation as one value.
    ///
    /// Three or more go over together: folding them pairwise allocates a
    /// string per operator that nothing but the next operator reads, and each
    /// one rescans for a UTF-16 length both its operands already carry.
    pub(in crate::build) fn join_parts(&mut self, mut parts: Vec<Operand>) -> (RValue, Ty, Repr) {
        // An empty literal contributes nothing, and `"" + n` is how a program
        // spells `String(n)`. Dropping it here is what stops that being a call
        // whose whole job is to hand back its second argument.
        if parts.len() > 1 {
            let empty = self.intern("");
            parts.retain(|o| !matches!(o, Operand::Const(Const::Str(s)) if *s == empty));
        }
        match parts.len() {
            0 => {
                let s = self.intern("");
                (RValue::Use(Operand::Const(Const::Str(s))), Ty::Str, Repr::F64)
            }
            // A string is its own conversion, except a `String` object, whose
            // conversion is the primitive it wraps.
            1 => match parts.pop().expect("one part") {
                part @ Operand::Const(_) => (RValue::Use(part), Ty::Str, Repr::F64),
                part if self.a.string_objects => (self.rt_call("ts_string_primitive", vec![part], Ty::Str, Repr::F64), Ty::Str, Repr::F64),
                part => (RValue::Use(part), Ty::Str, Repr::F64),
            },
            2 => {
                let r = parts.pop().expect("two parts");
                let l = parts.pop().expect("two parts");
                (RValue::Binary(BinOp::Concat, l, r), Ty::Str, Repr::F64)
            }
            _ => (RValue::ConcatN(parts), Ty::Str, Repr::F64),
        }
    }

    /// Whether `place = <right>` is `x = x + ...`, which the runtime can
    /// append to rather than copy past.
    ///
    /// Three things have to hold. The target is a plain local, so no closure
    /// and no cell holds the same string. The leftmost operand of the chain is
    /// that same local, so the value being read is the one being overwritten.
    /// And everything else in the chain is pure, because these operands are
    /// read where the call is rather than where the source wrote them, and
    /// `acc += f()` with an `f` that assigns to `acc` would otherwise take the
    /// value from the wrong side of the call.
    pub(in crate::build) fn appends_to(&mut self, place: &Place, right: &'a Expression<'a>) -> bool {
        let Place::Local(target) = place else { return false };
        let mut e = right.without_parentheses();
        loop {
            match e {
                Expression::BinaryExpression(b)
                    if b.operator == BinaryOperator::Addition
                        && self.node_ty(node_id_of_binary(b)) == Ty::Str =>
                {
                    if !self.pure_expr(&b.right) {
                        return false;
                    }
                    e = b.left.without_parentheses();
                }
                Expression::Identifier(id) => {
                    return matches!(self.ident_place(id), Ok((Place::Local(l), Ty::Str, _)) if l == *target);
                }
                _ => return false,
            }
        }
    }

    /// The leaves of a left-leaning `+` chain that concatenates, in the order
    /// the source wrote them.
    ///
    /// Only a sub-expression that is itself a string concatenation is
    /// descended into: `1 + 2 + "x"` adds before it concatenates, and the
    /// checker's type for the inner node is what says so.
    pub(in crate::build) fn concat_leaves(&mut self, e: &'a Expression<'a>, out: &mut Vec<&'a Expression<'a>>) {
        if let Expression::BinaryExpression(b) = e
            && b.operator == BinaryOperator::Addition
                && self.node_ty(node_id_of_binary(b)) == Ty::Str
            {
                self.concat_leaves(&b.left, out);
                self.concat_leaves(&b.right, out);
                return;
            }
        out.push(e);
    }

    /// Those leaves as string operands, evaluated left to right.
    pub(in crate::build) fn concat_operands(&mut self, leaves: &[&'a Expression<'a>]) -> R<Vec<Operand>> {
        let mut out = Vec::new();
        for (i, leaf) in leaves.iter().enumerate() {
            let (rv, ty, r) = self.expr(leaf)?;
            let o = self.materialise(rv, ty.clone(), r);
            let later = self.rest_impure(leaves[i + 1..].iter().map(|x| Some(*x)));
            let o = self.snapshot(o, &ty, r, later);
            out.push(self.addend_string(o, &ty, r, leaf.span())?);
        }
        Ok(out)
    }

    /// One side of a `+` that joins strings. `+` asks for the primitive with
    /// no hint, which is `valueOf` before `toString`, where a template and
    /// `String()` ask for the string.
    pub(in crate::build) fn addend_string(&mut self, o: Operand, ty: &Ty, r: Repr, span: Span) -> R<Operand> {
        if let Some(s) = self.own_value_of(&o, ty, span)? {
            return Ok(s);
        }
        self.to_string_op(o, ty, r, span)
    }

    /// The string of what an object's own `valueOf` answers, where it has one
    /// taking nothing and answering a primitive.
    fn own_value_of(&mut self, o: &Operand, ty: &Ty, span: Span) -> R<Option<Operand>> {
        let primitive = |t: &Ty| !matches!(t.inner(), Ty::Shape(_) | Ty::Iface(_) | Ty::Class(_) | Ty::Unknown | Ty::Any);
        match ty {
            Ty::Shape(_) => {
                let recv = match o.local() {
                    Some(_) => o.clone(),
                    None => self.into_temp(RValue::Use(o.clone()), ty.clone(), Repr::F64),
                };
                let Some((value, field_ty, field_repr)) = self.named_field_value(&recv, ty, "valueOf", span)? else {
                    return Ok(None);
                };
                let Ty::Fn(sig) = field_ty.inner().clone() else { return Ok(None) };
                if !sig.params.is_empty() || !primitive(&sig.ret) {
                    return Ok(None);
                }
                let held = self.materialise(value, field_ty, field_repr);
                let args = if sig.this_param.is_some() { vec![recv] } else { Vec::new() };
                let rv = self.closure_call(Callee::Closure(held), args, 0, sig.ret.clone(), Repr::F64);
                let answer = self.materialise(rv, sig.ret.clone(), Repr::F64);
                self.to_string_op(answer, &sig.ret, Repr::F64, span).map(Some)
            }
            Ty::Class(class) => {
                let member = crate::infer::VSlot::Method("valueOf".to_string());
                if self.a.slot_sig(class, &member).is_none()
            && self.a.classes.get(class).is_some_and(|ci| ci.instance_proto.is_some())
            && let Some((_, desc_tag)) = self.a.slot_of(&Ty::Unknown, &Ty::Described)
        {
            let key = Operand::Const(Const::Str(self.intern("toString")));
            let prop = self.class_instance_proto_get(o, class, key)?;
            let is_fn = self.into_temp(
                RValue::DescIs {
                    value: prop.clone(),
                    ask: crate::mir::DescAsk::Word("function"),
                    tag: desc_tag,
                },
                Ty::Bool,
                Repr::Int,
            );
            let out = self.temp(Ty::Str, Repr::F64);
            let (call_bb, default_bb, join_bb) = (self.fresh(), self.fresh(), self.fresh());
            self.terminate(Term::If { cond: is_fn, then: call_bb, else_: default_bb });
            self.start(call_bb);
            let cty = Ty::Class(class.to_string());
            let this_unk = if self.can_widen_to_unknown(&cty) {
                let (trv, tt, tr) = self.convert(RValue::Use(o.clone()), cty, Repr::F64, &Ty::Unknown, Repr::F64);
                self.materialise(trv, tt, tr)
            } else {
                Operand::Const(Const::Undef)
            };
            let helper = self.unknown_fn_caller(0)?;
            let rv = self.user_call(helper, vec![prop, this_unk], Ty::Unknown, Repr::F64);
            let ans = self.into_temp(rv, Ty::Unknown, Repr::F64);
            let s = self.to_string_op(ans, &Ty::Unknown, Repr::F64, span)?;
            self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(s)));
            self.terminate(Term::Goto(join_bb));
            self.start(default_bb);
            let i = self.intern("[object Object]");
            self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(Operand::Const(Const::Str(i)))));
            self.terminate(Term::Goto(join_bb));
            self.start(join_bb);
            return Ok(Some(Operand::Copy(Place::Local(out))));
        }
        let Some(sig) = self.a.slot_sig(class, &member).cloned() else { return Ok(None) };
                if !sig.params.is_empty() || !primitive(&sig.ret) {
                    return Ok(None);
                }
                let callee = self.method_callee(class, &member, o.clone(), &sig.ll_name);
                let rv = self.call_with(callee, vec![o.clone()], sig.ret.clone(), Repr::F64);
                let answer = self.into_temp(rv, sig.ret.clone(), Repr::F64);
                self.to_string_op(answer, &sig.ret, Repr::F64, span).map(Some)
            }
            _ => Ok(None),
        }
    }

    /// An array read as a string, which is its elements joined by commas.
    fn array_to_string(
        &mut self,
        o: Operand,
        ty: &Ty,
        elem: &Ty,
        span: Span,
    ) -> R<Operand> {
        let repr = self.a.elem_repr(elem);
        let comma = self.intern(",");
        let o = self.into_temp(RValue::Use(o), ty.clone(), Repr::F64);
        self.join_op(o, elem, repr, Operand::Const(Const::Str(comma)), span)
    }

    /// A class instance read as a string: the `toString` it declares, or the
    /// one every object inherits.
    fn class_to_string(&mut self, o: Operand, class: &str, span: Span) -> R<Operand> {
        let member = crate::infer::VSlot::Method("toString".to_string());
        // One its prototype holds, called with the instance as its receiver.
        if self.a.slot_sig(class, &member).is_none()
            && let Some((owner, slot)) = self.a.proto_slot(class, "toString")
            && let Ty::Fn(sig) = slot.ty.inner()
        {
            let g = Analysis::proto_global(&owner, "toString");
            let callee = self.into_temp(RValue::Load(Place::Global(g)), slot.ty.clone(), slot.repr);
            let args = if sig.this_param.is_some() { vec![o] } else { Vec::new() };
            let rv = self.closure_call(Callee::Closure(callee), args, 0, sig.ret.clone(), Repr::F64);
            let (rv, t, r) = self.convert(rv, sig.ret.clone(), Repr::F64, &Ty::Str, Repr::F64);
            return Ok(self.materialise(rv, t, r));
        }
        if self.a.slot_sig(class, &member).is_none()
            && self.a.classes.get(class).is_some_and(|ci| ci.instance_proto.is_some())
            && let Some((_, desc_tag)) = self.a.slot_of(&Ty::Unknown, &Ty::Described)
        {
            let key = Operand::Const(Const::Str(self.intern("toString")));
            let prop = self.class_instance_proto_get(&o, class, key)?;
            let is_fn = self.into_temp(
                RValue::DescIs {
                    value: prop.clone(),
                    ask: crate::mir::DescAsk::Word("function"),
                    tag: desc_tag,
                },
                Ty::Bool,
                Repr::Int,
            );
            let out = self.temp(Ty::Str, Repr::F64);
            let (call_bb, default_bb, join_bb) = (self.fresh(), self.fresh(), self.fresh());
            self.terminate(Term::If { cond: is_fn, then: call_bb, else_: default_bb });
            self.start(call_bb);
            let cty = Ty::Class(class.to_string());
            let this_unk = if self.can_widen_to_unknown(&cty) {
                let (trv, tt, tr) = self.convert(RValue::Use(o.clone()), cty, Repr::F64, &Ty::Unknown, Repr::F64);
                self.materialise(trv, tt, tr)
            } else {
                Operand::Const(Const::Undef)
            };
            let helper = self.unknown_fn_caller(0)?;
            let rv = self.user_call(helper, vec![prop, this_unk], Ty::Unknown, Repr::F64);
            let ans = self.into_temp(rv, Ty::Unknown, Repr::F64);
            let s = self.to_string_op(ans, &Ty::Unknown, Repr::F64, span)?;
            self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(s)));
            self.terminate(Term::Goto(join_bb));
            self.start(default_bb);
            let i = self.intern("[object Object]");
            self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(Operand::Const(Const::Str(i)))));
            self.terminate(Term::Goto(join_bb));
            self.start(join_bb);
            return Ok(Operand::Copy(Place::Local(out)));
        }
        let Some(sig) = self.a.slot_sig(class, &member).cloned() else {
            let i = self.intern("[object Object]");
            return Ok(Operand::Const(Const::Str(i)));
        };
        if !sig.params.is_empty() || sig.ret != Ty::Str {
            return err(
                self.file,
                span,
                format!("`{class}.toString` has to take nothing and answer a string \
                         for a string conversion to use it"),
            );
        }
        // Dispatched, for the reason a getter is: a base-typed value holding a
        // subclass has to reach the subclass's.
        let callee = self.method_callee(class, &member, o.clone(), &sig.ll_name);
        let rv = self.call_with(callee, vec![o], Ty::Str, Repr::F64);
        Ok(self.into_temp(rv, Ty::Str, Repr::F64))
    }

    /// An object literal's own `toString`, called with the object as its
    /// receiver. Its answer is converted again, which is what node does with
    /// a primitive that is not a string.
    fn own_to_string(&mut self, o: &Operand, ty: &Ty, span: Span) -> R<Option<Operand>> {
        let recv = match o.local() {
            Some(_) => o.clone(),
            None => self.into_temp(RValue::Use(o.clone()), ty.clone(), Repr::F64),
        };
        let Some((value, field_ty, field_repr)) = self.named_field_value(&recv, ty, "toString", span)? else {
            return Ok(None);
        };
        let Ty::Fn(sig) = field_ty.inner().clone() else { return Ok(None) };
        if !sig.params.is_empty() || matches!(sig.ret.inner(), Ty::Shape(_) | Ty::Iface(_) | Ty::Class(_)) {
            return Ok(None);
        }
        let held = self.materialise(value, field_ty, field_repr);
        let args = if sig.this_param.is_some() { vec![recv] } else { Vec::new() };
        let rv = self.closure_call(Callee::Closure(held), args, 0, sig.ret.clone(), Repr::F64);
        let answer = self.materialise(rv, sig.ret.clone(), Repr::F64);
        self.to_string_op(answer, &sig.ret, Repr::F64, span).map(Some)
    }

    /// An array's elements joined by a separator, which is also its own string
    /// form: `String(xs)` and `${xs}` are `xs.join(",")` and always were.
    ///
    /// Two shapes. An element with a bounded spelling is one call and the
    /// runtime writes the digits; anything else is a loop here, because what
    /// such an element converts to is a compile-time question all the way
    /// down. A nested array joins its own elements, a class calls the
    /// `toString` it declared, and a type with no string form at all is named
    /// rather than written as `[object]`, which is what this used to answer
    /// for every one of them.
    pub(in crate::build) fn join_op(
        &mut self,
        arr: Operand,
        elem: &Ty,
        elem_repr: Repr,
        sep: Operand,
        span: Span,
    ) -> R<Operand> {
        let strs = Ty::Array(Arc::new(Ty::Str));
        let kind = crate::rt::elem_kind(elem.inner(), elem_repr == Repr::Int);
        // 2 is `K_PTR`, which is every element the runtime cannot spell.
        if kind != 2 && elem.nullish().is_none() {
            let rv = self.rt_call(
                "ts_array_join",
                vec![arr, sep, Operand::Const(Const::Int(i64::from(kind)))],
                Ty::Str,
                Repr::F64,
            );
            return Ok(self.into_temp(rv, Ty::Str, Repr::F64));
        }
        let Some(base) = arr.local() else {
            return err(self.file, span, "joining this expression is not supported yet");
        };
        let out = self.body.new_temp(strs.clone(), Repr::F64);
        let len = self.into_temp(RValue::Len(arr.clone()), Ty::Num, Repr::Int);
        let made = self.rt_call(
            "ts_array_new",
            vec![
                Operand::Const(Const::Int(Ty::Str.layout(Repr::F64, self.a.target).0 as i64)),
                len,
                Operand::Const(Const::ElemOps(Ty::Str)),
            ],
            strs,
            Repr::F64,
        );
        self.emit(StmtKind::Assign(Place::Local(out), made));

        let idx = self.body.new_temp(Ty::Num, Repr::Int);
        self.emit(StmtKind::Assign(
            Place::Local(idx),
            RValue::Use(Operand::Const(Const::Int(0))),
        ));
        let head = self.fresh();
        let body_b = self.fresh();
        let exit = self.fresh();
        self.terminate(Term::Goto(head));
        self.start(head);
        let n = self.into_temp(RValue::Len(arr), Ty::Num, Repr::Int);
        let more = self.into_temp(
            RValue::Binary(BinOp::Lt, Operand::Copy(Place::Local(idx)), n),
            Ty::Bool,
            Repr::Int,
        );
        self.terminate(Term::If { cond: more, then: body_b, else_: exit });
        self.start(body_b);
        let at = Operand::Copy(Place::Local(idx));
        let read = RValue::Load(Place::Index { base, index: Box::new(at.clone()) });
        let e = self.into_temp(read, elem.clone(), elem_repr);
        let text = self.join_element(e, elem, elem_repr, span)?;
        self.emit(StmtKind::Assign(
            Place::Index { base: out, index: Box::new(at) },
            RValue::Use(text),
        ));
        self.emit(StmtKind::Assign(
            Place::Local(idx),
            RValue::Binary(
                BinOp::Add,
                Operand::Copy(Place::Local(idx)),
                Operand::Const(Const::Int(1)),
            ),
        ));
        self.terminate(Term::Goto(head));
        self.start(exit);

        // 1 is `K_STR`, which is what the gathered payload now is.
        let rv = self.rt_call(
            "ts_array_join",
            vec![Operand::Copy(Place::Local(out)), sep, Operand::Const(Const::Int(1))],
            Ty::Str,
            Repr::F64,
        );
        Ok(self.into_temp(rv, Ty::Str, Repr::F64))
    }

    pub(in crate::build) fn join_element(
        &mut self, value: Operand, ty: &Ty, repr: Repr, span: Span,
    ) -> R<Operand> {
        // Join treats null and undefined as empty entries; ordinary string
        // conversion spells them out. Keep that distinction here for every
        // caller of join, including array-to-number conversion.
        let text = self.temp(Ty::Str, Repr::F64);
        let absent = self.is_nullish(value.clone(), ty);
        let empty = self.fresh();
        let present = self.fresh();
        let next = self.fresh();
        self.terminate(Term::If { cond: absent, then: empty, else_: present });
        self.start(empty);
        let blank = self.intern("");
        self.emit(StmtKind::Assign(Place::Local(text), RValue::Use(Operand::Const(Const::Str(blank)))));
        self.terminate(Term::Goto(next));
        self.start(present);
        let value = self.to_string_op(value, ty, repr, span)?;
        self.emit(StmtKind::Assign(Place::Local(text), RValue::Use(value)));
        self.terminate(Term::Goto(next));
        self.start(next);
        let text = Operand::Copy(Place::Local(text));
        Ok(text)
    }

    /// Nullish sentinels have the same representation even after a type
    /// assertion narrows the declared type. Select their text from the value.
    pub(in crate::build) fn nullish_word(&mut self, value: Operand, null_word: &str) -> Operand {
        let undefined = Operand::Const(Const::Str(self.intern("undefined")));
        let null = Operand::Const(Const::Str(self.intern(null_word)));
        match &value {
            Operand::Const(Const::Undef) => return undefined,
            Operand::Const(Const::Null) => return null,
            _ => {}
        }
        let out = self.temp(Ty::Str, Repr::F64);
        let yes = self.fresh();
        let no = self.fresh();
        let join = self.fresh();
        let cond = self.into_temp(RValue::Binary(BinOp::Eq, value, Operand::Const(Const::Undef)), Ty::Bool, Repr::Int);
        self.terminate(Term::If { cond, then: yes, else_: no });
        self.start(yes);
        self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(undefined)));
        self.terminate(Term::Goto(join));
        self.start(no);
        self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(null)));
        self.terminate(Term::Goto(join));
        self.start(join);
        Operand::Copy(Place::Local(out))
    }

    /// Web API string conversion uses ToString, which rejects Symbols.
    /// Keep the conversion itself shared with explicit String(value).
    pub(in crate::build) fn to_implicit_string(&mut self, value: Operand, ty: &Ty, repr: Repr, span: Span) -> R<Operand> {
        if matches!(ty.inner(), Ty::Symbol | Ty::UniqueSym(_) | Ty::Unknown | Ty::Sum(_)) {
            let (rv, t, r) = self.type_of(RValue::Use(value.clone()), ty.clone(), repr)?;
            let kind = self.materialise(rv, t, r);
            let symbol = self.intern("symbol");
            let test = self.rt_call("ts_str_eq", vec![kind, Operand::Const(Const::Str(symbol))], Ty::Bool, Repr::Int);
            let test = self.into_temp(test, Ty::Bool, Repr::Int);
            let check = self.rt_call("ts_str_require_implicit", vec![test], Ty::Void, Repr::Int);
            self.emit(StmtKind::Eval(check));
        }
        self.to_string_op(value, ty, repr, span)
    }

    /// An optional Web API string keeps undefined absent; null converts to
    /// "null". Arguments arrive already evaluated, preserving call ordering.
    pub(in crate::build) fn to_optional_string(&mut self, value: Operand, ty: &Ty, repr: Repr, span: Span) -> R<Operand> {
        if *ty == Ty::Undef || *ty == Ty::Void { return Ok(Operand::Const(Const::Undef)); }
        if *ty != Ty::Unknown && !ty.nullish().is_some_and(|n| n.undef) {
            return self.to_implicit_string(value, ty, repr, span);
        }
        let out = self.temp(Ty::Str.opt(), Repr::F64);
        let gone = self.fresh();
        let here = self.fresh();
        let end = self.fresh();
        let absent = self.into_temp(RValue::Binary(BinOp::Eq, value.clone(), Operand::Const(Const::Undef)), Ty::Bool, Repr::Int);
        self.terminate(Term::If { cond: absent, then: gone, else_: here });
        self.start(gone);
        self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(Operand::Const(Const::Undef))));
        self.terminate(Term::Goto(end));
        self.start(here);
        let string = self.to_implicit_string(value, ty, repr, span)?;
        self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(string)));
        self.terminate(Term::Goto(end));
        self.start(end);
        Ok(Operand::Copy(Place::Local(out)))
    }

    /// The string form of a value.
    ///
    /// This used to answer a type it had no conversion for with the value
    /// unchanged, so `String(x)` over an array handed a raw pointer to
    /// something that then read it as a string and faulted, a long way from
    /// the cause. A type with no string form is named here instead.
    pub(in crate::build) fn to_string_op(&mut self, o: Operand, ty: &Ty, repr: Repr, span: Span) -> R<Operand> {
        if matches!(ty.inner(), Ty::Null | Ty::Undef) {
            return Ok(self.nullish_word(o, "null"));
        }
        // A tagged value is whichever shape the tag says, so its string form
        // is a switch and one arm per shape. The option around it is the null
        // pointer, which is `"undefined"`, and that is tested first because
        // reading a tag out of it would fault rather than answer.
        if matches!(ty.inner(), Ty::Sum(_) | Ty::Unknown) {
            return self.tagged_to_string(o, ty, span);
        }
        // A value that may be absent converts to the word for the absence,
        // which is what `${x}` writes for one: `String(undefined)` is
        // `"undefined"` and `String(null)` is `"null"`.
        if ty.nullish().is_some() && *ty != Ty::Null && *ty != Ty::Undef {
            return self.optional_to_string(o, ty, repr, span);
        }
        if *ty == Ty::Void {
            let i = self.intern("undefined");
            return Ok(Operand::Const(Const::Str(i)));
        }
        let helper: &'static str = match (ty, repr) {
            // A literal string type and a union of them are held exactly as a
            // `string` is, so they are already in string form.
            (Ty::Str | Ty::StrLit(_) | Ty::StrSet(_), _) => return Ok(o),
            (Ty::Bool | Ty::BoolLit(_), _) => "ts_bool_to_str",
            // A set of numeric literal types is held exactly as a `number`
            // is, so it converts the same way.
            (Ty::Num | Ty::NumSet(_), Repr::Int) => "ts_int_to_str",
            (Ty::Num | Ty::NumSet(_), Repr::F64) => "ts_num_to_str",
            // The digits and no `n`, which is where a string conversion and
            // the inspector part company: `String(10n)` is `"10"` and
            // `console.log(10n)` is `10n`.
            (Ty::BigInt, _) => "ts_bigint_to_str",
            // A pattern's string form is the pattern written back out, which
            // is what `toString` answers. A compiled one carries that already
            // interned, so `String(/a/i)` is the literal and no object is
            // built to ask.
            (Ty::Regex, _) => return Ok(o),
            (Ty::RegExp, _) => "ts_regexp_to_str",
            // A URL's string form is its `href`, which is what node answers
            // and what `pathToFileURL` is usually printed through.
            (Ty::Url, _) => "ts_url_href",
            // An array's string form is its elements joined by commas, which
            // is what `Array.prototype.toString` does. It is a loop rather
            // than a call wherever the elements have no bounded spelling, so
            // a nested one joins its own.
            (Ty::Array(e), _) => {
                let elem = (**e).clone();
                return self.array_to_string(o, ty, &elem, span);
            }
            // A match is an array of strings word for word.
            (Ty::MatchResult | Ty::TemplateStrings, _) => {
                let strings = Ty::Array(Arc::new(Ty::Str));
                let (rv, t, r) = self.convert(RValue::Use(o), ty.clone(), Repr::F64, &strings, Repr::F64);
                let o = self.materialise(rv, t, r);
                return self.array_to_string(o, &strings, &Ty::Str, span);
            }
            // A `Buffer`'s is its bytes decoded rather than listed, because
            // node gives a string conversion the `toString` on
            // `Buffer.prototype` and not the one it inherited:
            // `String(Buffer.from("hi"))` is `"hi"` where
            // `String(new Uint8Array([104, 105]))` is `"104,105"`.
            (Ty::TypedArray(crate::ty::Prim::U8B), _) => {
                let enc = self.intern("utf8");
                let len = self.into_temp(RValue::Len(o.clone()), Ty::Num, Repr::Int);
                let rv = self.rt_call(
                    "ts_buf_to_str",
                    vec![o, Operand::Const(Const::Str(enc)), Operand::Const(Const::Int(0)), len],
                    Ty::Str,
                    Repr::F64,
                );
                return Ok(self.into_temp(rv, Ty::Str, Repr::F64));
            }
            // Every other width joins the same way an array does, through the
            // helper `%TypedArray%.prototype.toString` already uses. Not
            // `ts_array_join`, which reads one slot per element: a view's
            // element is its own width, so that read eight bytes at a
            // one-byte stride and answered five numbers for a four-byte
            // `Uint8Array`. Only `Float64Array` came out right, its width
            // being the slot's.
            (Ty::TypedArray(p), _) => {
                let helper =
                    if p.is_big() { "ts_bytes_join_big" } else { "ts_bytes_join" };
                let sep = self.intern(",");
                let rv = self.rt_call(
                    helper,
                    vec![
                        o,
                        Operand::Const(Const::Str(sep)),
                        Operand::Const(Const::Int(p.tag())),
                    ],
                    Ty::Str,
                    Repr::F64,
                );
                return Ok(self.into_temp(rv, Ty::Str, Repr::F64));
            }
            // `[object Object]`, which is what node writes for anything whose
            // `toString` is the one it inherited. A class that declares its
            // own is called instead, which is the only user code a string
            // conversion ever runs.
            (Ty::Shape(_) | Ty::Iface(_), _) => {
                if let Some(s) = self.own_to_string(&o, ty, span)? {
                    return Ok(s);
                }
                let i = self.intern("[object Object]");
                return Ok(Operand::Const(Const::Str(i)));
            }
            (Ty::Dict(_), _) => {
                let i = self.intern("[object Object]");
                return Ok(Operand::Const(Const::Str(i)));
            }
            (Ty::Class(c), _) => {
                let c = c.clone();
                return self.class_to_string(o, &c, span);
            }
            // `String(sym)` is `Symbol(desc)`, and it is the one conversion a
            // symbol has: node throws a `TypeError` for `` `${sym}` `` and
            // for `sym + ""`, so this reaches only where the program asked
            // for the string by name.
            (Ty::Symbol | Ty::UniqueSym(_), _) => {
                let rv = self.rt_call("ts_symbol_to_string", vec![o], Ty::Str, Repr::F64);
                return Ok(self.into_temp(rv, Ty::Str, Repr::F64));
            }
            (Ty::Date, _) => {
                let rv = self.date_zone_string(o, "ts_intl_zone_date_string");
                return Ok(self.into_temp(rv, Ty::Str, Repr::F64));
            }
            // A tuple is an array to `toString`: each position's own string
            // form with a comma between, an absent one as nothing, and a
            // position past the tuple's length not there at all.
            (Ty::Tuple(items), _) => {
                let items = items.clone();
                let Some(&shape) = self.a.tuple_shape.get(items.as_slice()) else {
                    return err(self.file, span, "unknown tuple layout");
                };
                let Some(base) = o.local() else {
                    return err(self.file, span, "this tuple is not supported yet in the MIR builder");
                };
                let owner = FieldOwner::Tuple(shape);
                let length = self.into_temp(
                    RValue::Load(Place::Field { base, index: items.len() as u32, owner: owner.clone() }),
                    Ty::Num,
                    Repr::Int,
                );
                let out = self.temp(Ty::Str, Repr::F64);
                let empty = Operand::Const(Const::Str(self.intern("")));
                let comma = Operand::Const(Const::Str(self.intern(",")));
                self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(empty.clone())));
                for (index, item) in items.iter().enumerate() {
                    let (there, next) = (self.fresh(), self.fresh());
                    let has = self.into_temp(
                        RValue::Binary(BinOp::Gt, length.clone(), Operand::Const(Const::Int(index as i64))),
                        Ty::Bool,
                        Repr::Int,
                    );
                    self.terminate(Term::If { cond: has, then: there, else_: next });
                    self.start(there);
                    let held = self.into_temp(
                        RValue::Load(Place::Field { base, index: index as u32, owner: owner.clone() }),
                        item.clone(),
                        Repr::F64,
                    );
                    let text = if item.is_opt() {
                        let shown = self.temp(Ty::Str, Repr::F64);
                        let (absent, present, joined) = (self.fresh(), self.fresh(), self.fresh());
                        let gone = self.is_nullish(held.clone(), item);
                        self.terminate(Term::If { cond: gone, then: absent, else_: present });
                        self.start(absent);
                        self.emit(StmtKind::Assign(Place::Local(shown), RValue::Use(empty.clone())));
                        self.terminate(Term::Goto(joined));
                        self.start(present);
                        let inner = item.inner().clone();
                        let (rv, t, r) = self.convert(RValue::Use(held), item.clone(), Repr::F64, &inner, Repr::F64);
                        let value = self.materialise(rv, t, r);
                        let text = self.to_string_op(value, &inner, Repr::F64, span)?;
                        self.emit(StmtKind::Assign(Place::Local(shown), RValue::Use(text)));
                        self.terminate(Term::Goto(joined));
                        self.start(joined);
                        Operand::Copy(Place::Local(shown))
                    } else {
                        self.to_string_op(held, item, Repr::F64, span)?
                    };
                    let mut parts = vec![Operand::Copy(Place::Local(out))];
                    if index > 0 {
                        parts.push(comma.clone());
                    }
                    parts.push(text);
                    let joined = self.into_temp(RValue::ConcatN(parts), Ty::Str, Repr::F64);
                    self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(joined)));
                    self.terminate(Term::Goto(next));
                    self.start(next);
                }
                return Ok(Operand::Copy(Place::Local(out)));
            }
            // An object of the platform's whose `toString` is the one every
            // object inherits: `[object Tag]`, the tag its class declares.
            (Ty::Blob | Ty::File, _) => "ts_blob_tag",
            (Ty::Headers | Ty::Request | Ty::Response | Ty::FormData(_) | Ty::Map(..) | Ty::Set(_)
                | Ty::ReadableStream(_) | Ty::Promise(_) | Ty::TextEncoder, _) =>
            {
                let tag = match ty.inner() {
                    Ty::FormData(_) => "FormData",
                    Ty::Map(..) => "Map",
                    Ty::Set(_) => "Set",
                    Ty::ReadableStream(_) => "ReadableStream",
                    Ty::Promise(_) => "Promise",
                    other => return Ok(Operand::Const(Const::Str(self.intern(&format!("[object {other}]"))))),
                };
                return Ok(Operand::Const(Const::Str(self.intern(&format!("[object {tag}]")))));
            }
            (Ty::Never, _) => return Ok(Operand::Const(Const::Str(self.intern("")))),
            _ => {
                return err(
                    self.file,
                    span,
                    format!("there is no string form of a `{ty}` yet"),
                )
            }
        };
        let rv = self.rt_call(helper, vec![o], Ty::Str, Repr::F64);
        Ok(self.into_temp(rv, Ty::Str, Repr::F64))
    }

    pub(in crate::build) fn bool_to_number(&mut self, o: Operand, want: Repr) -> Operand {
        let out = self.temp(Ty::Num, want);
        let yes = self.fresh();
        let no = self.fresh();
        let join = self.fresh();
        self.terminate(Term::If { cond: o, then: yes, else_: no });
        for (b, n) in [(yes, 1i64), (no, 0)] {
            self.start(b);
            let k = match want {
                Repr::Int => Const::Int(n),
                _ => Const::F64((n as f64).to_bits()),
            };
            self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(Operand::Const(k))));
            self.terminate(Term::Goto(join));
        }
        self.start(join);
        Operand::Copy(Place::Local(out))
    }

    /// `Number(x)`, which is a conversion per shape the way `String(x)` is.
    ///
    /// It used to take a string and nothing else, which is not what node's
    /// takes and not what `tsc` types: `Number(10n)` is `10` there and was a
    /// type error here. A shape with no numeric form is still refused by name
    /// rather than answered `NaN`, an object converting to nothing useful
    /// being a bug this compiler can see and node cannot.
    pub(in crate::build) fn to_number_op(
        &mut self,
        o: Operand,
        ty: &Ty,
        repr: Repr,
        want: Repr,
        span: Span,
    ) -> R<(RValue, Ty, Repr)> {
        match ty {
            Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) => {
                let rv = self.rt_call("ts_str_to_num", vec![o], Ty::Num, want);
                Ok((rv, Ty::Num, want))
            }
            // Built-in array conversion first uses its shared string form:
            // an empty array is zero, a singleton its element's numeric text,
            // and multiple elements normally produce NaN.
            Ty::Array(_) | Ty::TypedArray(_) => {
                let text = self.to_string_op(o, ty, repr, span)?;
                self.to_number_op(text, &Ty::Str, Repr::F64, want, span)
            }
            // Already a number, so the call is the representation change and
            // nothing else.
            Ty::Num | Ty::NumSet(_) => {
                Ok(self.convert(RValue::Use(o), ty.clone(), repr, &Ty::Num, want))
            }
            // One and zero, written as the branch rather than as a widening:
            // a boolean is one machine bit here and a number is sixty-four or
            // a double, so there is no representation the two share.
            Ty::Bool | Ty::BoolLit(_) => {
                Ok((RValue::Use(self.bool_to_number(o, want)), Ty::Num, want))
            }
            // The digits as a double, which loses precision past 2^53 exactly
            // as node's does.
            Ty::BigInt => {
                let rv = self.rt_call("ts_bigint_to_f64", vec![o], Ty::Num, Repr::F64);
                let v = self.into_temp(rv, Ty::Num, Repr::F64);
                Ok(self.convert(RValue::Use(v), Ty::Num, Repr::F64, &Ty::Num, want))
            }
            Ty::Null => Ok(self.convert(
                RValue::Use(Operand::Const(Const::Int(0))),
                Ty::Num,
                Repr::Int,
                &Ty::Num,
                want,
            )),
            Ty::Undef | Ty::Void => {
                let nan = Operand::Const(Const::F64(f64::NAN.to_bits()));
                Ok(self.convert(RValue::Use(nan), Ty::Num, Repr::F64, &Ty::Num, want))
            }
            // `T | undefined` and `T | null`, whose numeric form is decided by
            // which half the value turns out to be: node answers NaN for the
            // first and zero for the second, and the rest is the inner type's
            // own conversion. `counts[word] += 1` on a key the table has not
            // got is what wanted this, that read being `number | undefined`
            // and node's answer being NaN.
            t if t.nullish().is_some() => {
                let n = t.nullish().unwrap_or_default();
                let inner = t.inner().clone();
                // Held as a double throughout and converted once at the
                // end: the two constants and the inner conversion would
                // otherwise each have to agree about a representation the
                // branch has not settled yet.
                let out = self.temp(Ty::Num, Repr::F64);
                let join = self.fresh();
                for (probe, value) in [(Const::Undef, f64::NAN), (Const::Null, 0.0)] {
                    let wanted = match probe {
                        Const::Undef => n.undef,
                        _ => n.null,
                    };
                    if !wanted {
                        continue;
                    }
                    let cond = self.into_temp(
                        RValue::Binary(BinOp::Eq, o.clone(), Operand::Const(probe)),
                        Ty::Bool,
                        Repr::Int,
                    );
                    let yes = self.fresh();
                    let no = self.fresh();
                    self.terminate(Term::If { cond, then: yes, else_: no });
                    self.start(yes);
                    self.emit(StmtKind::Assign(
                        Place::Local(out),
                        RValue::Use(Operand::Const(Const::F64(value.to_bits()))),
                    ));
                    self.terminate(Term::Goto(join));
                    self.start(no);
                }
                // A nullish value is always held as a NaN-boxed double, which
                // is what makes the test above a bit compare. The half that
                // is not nullish is taken out of the box first: a `boolean`
                // there is one machine bit and the conversion below branches
                // on it, which a boxed one is not.
                let ir = if matches!(inner, Ty::Bool | Ty::BoolLit(_)) {
                    Repr::Int
                } else {
                    Repr::F64
                };
                let (irv, _, _) =
                    self.convert(RValue::Use(o), t.clone(), Repr::F64, &inner, ir);
                let iv = self.materialise(irv, inner.clone(), ir);
                let (rv, _, _) = self.to_number_op(iv, &inner, ir, Repr::F64, span)?;
                self.emit(StmtKind::Assign(Place::Local(out), rv));
                self.terminate(Term::Goto(join));
                self.start(join);
                Ok(self.convert(
                    RValue::Use(Operand::Copy(Place::Local(out))),
                    Ty::Num,
                    Repr::F64,
                    &Ty::Num,
                    want,
                ))
            }
            Ty::Sum(_) | Ty::Unknown | Ty::Any => {
                let v = self.tagged_to_number(o, ty, span)?;
                Ok(self.convert(RValue::Use(v), Ty::Num, Repr::F64, &Ty::Num, want))
            }
            Ty::Date => {
                let rv = self.rt_call("ts_date_time", vec![o], Ty::Num, Repr::F64);
                let v = self.into_temp(rv, Ty::Num, Repr::F64);
                Ok(self.convert(RValue::Use(v), Ty::Num, Repr::F64, &Ty::Num, want))
            }
            other => err(self.file, span, format!("there is no numeric form of a `{other}` yet")),
        }
    }

    /// Whether an object of this type converts through a method of its own,
    /// which is the one numeric form this does not compute: `valueOf` and
    /// `toString` are the program's, and calling the right one is dispatch on
    /// a value whose type says nothing.
    fn converts_itself(&self, t: &Ty) -> bool {
        const HOOKS: [&str; 2] = ["valueOf", "toString"];
        match t {
            Ty::Class(c) => HOOKS.iter().any(|h| self.a.public_class_member(c, h)),
            Ty::Shape(i) => self.a.shapes.get(*i as usize).is_some_and(|s| {
                s.fields.iter().any(|f| HOOKS.contains(&f.name.as_str()))
            }),
            _ => false,
        }
    }

    /// `a + b` where the types do not say which addition it is, decided by
    /// what each side holds the way the specification decides it: a string,
    /// or an object whose primitive is its string form, on either side joins
    /// the two strings; two `bigint`s add; a `bigint` beside anything else, or
    /// a symbol, is node's `TypeError`; and the rest add as numbers. An object
    /// whose class says how it converts, `valueOf` or `Symbol.toPrimitive`,
    /// stops there, as a tagged value's conversion to a number does.
    pub(in crate::build) fn dynamic_add(
        &mut self, left: (Operand, Ty, Repr), right: (Operand, Ty, Repr), span: Span,
    ) -> R<Operand> {
        let mut sides = Vec::with_capacity(2);
        for (o, t, r) in [left, right] {
            let (rv, t, r) = self.convert(RValue::Use(o), t, r, &Ty::Unknown, Repr::F64);
            sides.push(self.materialise(rv, t, r));
        }
        let helper = self.unknown_adder_fn(span)?;
        let rv = self.user_call(helper, sides, Ty::Unknown, Repr::F64);
        Ok(self.into_temp(rv, Ty::Unknown, Repr::F64))
    }

    fn unknown_adder_fn(&mut self, span: Span) -> R<String> {
        if let Some(name) = &self.unknown_adder {
            return Ok(name.clone());
        }
        let name = "ts.unknown.add".to_string();
        self.unknown_adder = Some(name.clone());
        let saved = self.swap_out();
        self.body = Body::new(name.clone(), (Ty::Unknown, Repr::F64));
        self.body.small = true;
        let la = self.body.new_local(Ty::Unknown, Repr::F64, None);
        let lb = self.body.new_local(Ty::Unknown, Repr::F64, None);
        self.body.params.extend([la, lb]);
        let entry = self.fresh();
        self.start_entry(entry);
        let built = (|| -> R<()> {
            let res = self.dynamic_add_inline(
                Operand::Copy(Place::Local(la)),
                Operand::Copy(Place::Local(lb)),
                span,
            )?;
            self.terminate(Term::Return(Some(res)));
            Ok(())
        })();
        let body = std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int)));
        self.swap_in(saved);
        built?;
        self.extra.push(body);
        Ok(name)
    }

    fn dynamic_add_inline(&mut self, a: Operand, b: Operand, span: Span) -> R<Operand> {
        let ka = self.addend_kind(a.clone());
        let kb = self.addend_kind(b.clone());
        let out = self.temp(Ty::Unknown, Repr::F64);
        let join = self.fresh();
        let is = |me: &mut Self, k: &Operand, n: i64| {
            me.into_temp(RValue::Binary(BinOp::Eq, k.clone(), Operand::Const(Const::Int(n))), Ty::Bool, Repr::Int)
        };
        let either = |me: &mut Self, n: i64| {
            let x = is(me, &ka, n);
            let y = is(me, &kb, n);
            me.into_temp(RValue::Binary(BinOp::BitOr, x, y), Ty::Bool, Repr::Int)
        };
        let fail = |me: &mut Self, message: &str| {
            let message = me.intern(message);
            let call = me.rt_call("ts_type_error", vec![Operand::Const(Const::Str(message))], Ty::Void, Repr::Int);
            me.emit(StmtKind::Eval(call));
            me.terminate(Term::Unreachable);
        };

        let joins = either(self, ADDEND_STRING);
        let (strings, numbers) = (self.fresh(), self.fresh());
        self.terminate(Term::If { cond: joins, then: strings, else_: numbers });

        self.start(strings);
        let symbol = either(self, ADDEND_SYMBOL);
        let (refused, joined) = (self.fresh(), self.fresh());
        self.terminate(Term::If { cond: symbol, then: refused, else_: joined });
        self.start(refused);
        fail(self, "Cannot convert a Symbol value to a string");
        self.start(joined);
        let sa = self.to_string_op(a.clone(), &Ty::Unknown, Repr::F64, span)?;
        let sb = self.to_string_op(b.clone(), &Ty::Unknown, Repr::F64, span)?;
        let (rv, t, r) = self.join_parts(vec![sa, sb]);
        let (rv, _, _) = self.convert(rv, t, r, &Ty::Unknown, Repr::F64);
        self.emit(StmtKind::Assign(Place::Local(out), rv));
        self.terminate(Term::Goto(join));

        self.start(numbers);
        let symbol = either(self, ADDEND_SYMBOL);
        let (refused, arithmetic) = (self.fresh(), self.fresh());
        self.terminate(Term::If { cond: symbol, then: refused, else_: arithmetic });
        self.start(refused);
        fail(self, "Cannot convert a Symbol value to a number");
        self.start(arithmetic);
        let big_a = is(self, &ka, ADDEND_BIGINT);
        let big_b = is(self, &kb, ADDEND_BIGINT);
        let both = self.into_temp(RValue::Binary(BinOp::BitAnd, big_a.clone(), big_b.clone()), Ty::Bool, Repr::Int);
        let one = self.into_temp(RValue::Binary(BinOp::BitOr, big_a, big_b), Ty::Bool, Repr::Int);
        let (bigints, mixed, plain) = (self.fresh(), self.fresh(), self.fresh());
        let not_both = self.fresh();
        self.terminate(Term::If { cond: both, then: bigints, else_: not_both });
        self.start(not_both);
        self.terminate(Term::If { cond: one, then: mixed, else_: plain });
        self.start(mixed);
        fail(self, "Cannot mix BigInt and other types, use explicit conversions");

        self.start(bigints);
        let mut big = Vec::with_capacity(2);
        for o in [&a, &b] {
            let (rv, t, r) = self.checked_narrow(RValue::Use(o.clone()), Ty::Unknown, Repr::F64, &Ty::BigInt)?;
            let (rv, t, r) = self.convert(rv, t, r, &Ty::BigInt, Repr::F64);
            big.push(self.materialise(rv, t, r));
        }
        let sum = self.rt_call("ts_bigint_add", big, Ty::BigInt, Repr::F64);
        let sum = self.materialise(sum, Ty::BigInt, Repr::F64);
        let (rv, _, _) = self.convert(RValue::Use(sum), Ty::BigInt, Repr::F64, &Ty::Unknown, Repr::F64);
        self.emit(StmtKind::Assign(Place::Local(out), rv));
        self.terminate(Term::Goto(join));

        self.start(plain);
        let na = self.to_number_op(a, &Ty::Unknown, Repr::F64, Repr::F64, span)?;
        let na = self.materialise(na.0, Ty::Num, Repr::F64);
        let nb = self.to_number_op(b, &Ty::Unknown, Repr::F64, Repr::F64, span)?;
        let nb = self.materialise(nb.0, Ty::Num, Repr::F64);
        let n = self.into_temp(RValue::Binary(BinOp::Add, na, nb), Ty::Num, Repr::F64);
        let (rv, _, _) = self.convert(RValue::Use(n), Ty::Num, Repr::F64, &Ty::Unknown, Repr::F64);
        self.emit(StmtKind::Assign(Place::Local(out), rv));
        self.terminate(Term::Goto(join));

        self.start(join);
        Ok(Operand::Copy(Place::Local(out)))
    }

    /// Which addition an `unknown` takes part in, one of the `ADDEND_` kinds.
    fn addend_kind(&mut self, o: Operand) -> Operand {
        let name = match &self.addend_kind_helper {
            Some(name) => name.clone(),
            None => {
                let name = "ts.unknown.addend_kind".to_string();
                self.addend_kind_helper = Some(name.clone());
                if self.defer_witnesses {
                    self.defer_helper(crate::build::DeferredHelper::AddendKind {
                        name: name.clone(),
                    });
                } else {
                    let body = self.build_addend_kind_body(&name);
                    self.extra.push(body);
                }
                name
            }
        };
        let call = self.user_call(name, vec![o], Ty::Num, Repr::Int);
        self.into_temp(call, Ty::Num, Repr::Int)
    }

    pub(in crate::build) fn build_addend_kind_body(&mut self, name: &str) -> Body {
        let saved = self.swap_out();
        self.body = Body::new(name.to_string(), (Ty::Num, Repr::Int));
        self.body.small = true;
        let input = self.body.new_local(Ty::Unknown, Repr::F64, None);
        self.body.params.push(input);
        let entry = self.fresh();
        self.start_entry(entry);
        let o = Operand::Copy(Place::Local(input));
        let out = self.temp(Ty::Num, Repr::Int);
        self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(Operand::Const(Const::Int(ADDEND_NUMBER)))));
        let join = self.fresh();
        let absent = self.into_temp(RValue::Binary(BinOp::Eq, o.clone(), Operand::Const(Const::Undef)), Ty::Bool, Repr::Int);
        let present = self.fresh();
        self.terminate(Term::If { cond: absent, then: join, else_: present });
        self.start(present);
        let tag = self.into_temp(RValue::SumTag(o.clone()), Ty::Num, Repr::Int);
        let mut arms: Vec<(Const, BlockId)> = Vec::new();
        let mut blocks: Vec<(BlockId, Ty)> = Vec::new();
        for m in self.a.tagged_members(&Ty::Unknown).unwrap_or_default() {
            let Some((_, slot)) = self.a.slot_of(&Ty::Unknown, &m) else { continue };
            let b = self.fresh();
            arms.push((Const::Int(i64::from(slot)), b));
            blocks.push((b, m));
        }
        self.terminate(Term::Switch { scrutinee: tag, arms, default: join });
        for (b, m) in blocks {
            self.start(b);
            if m == Ty::Described {
                let id = self.into_temp(RValue::DescId(o.clone()), Ty::Num, Repr::Int);
                let matching: Vec<(usize, Ty)> = self
                    .described_ids_slice()
                    .iter()
                    .enumerate()
                    .filter(|(_, t)| self.desc_allowed(t))
                    .map(|(i, t)| (i, t.clone()))
                    .collect();
                let mut arms: Vec<(Const, BlockId)> = Vec::new();
                let mut inner: Vec<(BlockId, Ty)> = Vec::new();
                for (i, t) in matching {
                    let b = self.fresh();
                    arms.push((Const::Int(i as i64), b));
                    inner.push((b, t));
                }
                self.terminate(Term::Switch { scrutinee: id, arms, default: join });
                for (b, t) in inner {
                    self.start(b);
                    self.addend_member(&t, out);
                    self.terminate(Term::Goto(join));
                }
                continue;
            }
            self.addend_member(&m, out);
            self.terminate(Term::Goto(join));
        }
        self.start(join);
        self.terminate(Term::Return(Some(Operand::Copy(Place::Local(out)))));
        let body = std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int)));
        self.swap_in(saved);
        body
    }

    fn addend_member(&mut self, m: &Ty, out: LocalId) {
        let primitive_hook = |me: &Self, t: &Ty| match t {
            Ty::Class(c) => ["valueOf", crate::infer::TO_PRIMITIVE].iter().any(|h| me.a.public_class_member(c, h)),
            Ty::Shape(i) => me.a.shapes.get(*i as usize).is_some_and(|s| {
                s.fields.iter().any(|f| f.name == "valueOf" || f.name == crate::infer::TO_PRIMITIVE)
            }),
            _ => false,
        };
        if primitive_hook(self, m) {
            let refuse = self.rt_call("ts_unknown_opaque", vec![], Ty::Void, Repr::Int);
            self.emit(StmtKind::Eval(refuse));
            return;
        }
        let kind = match m.inner() {
            Ty::Num | Ty::NumSet(_) | Ty::Bool | Ty::BoolLit(_) | Ty::Null | Ty::Undef => ADDEND_NUMBER,
            Ty::BigInt => ADDEND_BIGINT,
            Ty::Symbol | Ty::UniqueSym(_) => ADDEND_SYMBOL,
            _ => ADDEND_STRING,
        };
        self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(Operand::Const(Const::Int(kind)))));
    }

    /// The numeric form of a tagged value, as a switch over what it may hold.
    ///
    /// Each member converts as it would on its own, which is `ToNumber` a
    /// shape at a time. An object is `NaN` there unless it says otherwise: an
    /// array says so through its string form, which is how `[5]` is five, a
    /// date through its instant, and one with a `valueOf` of its own stops
    /// the program by name for the reason `converts_itself` gives.
    fn tagged_to_number(&mut self, o: Operand, ty: &Ty, _span: Span) -> R<Operand> {
        let key = if *ty == Ty::Any { Ty::Unknown } else { ty.clone() };
        let helper = if let Some(name) = self.tagged_numberers.get(&key) {
            name.clone()
        } else {
            let name = format!("ts.to_num.{}", self.tagged_numberers.len());
            self.tagged_numberers.insert(key.clone(), name.clone());
            if self.defer_witnesses {
                self.defer_helper(crate::build::DeferredHelper::TaggedNumberer {
                    name: name.clone(),
                    ty: key.clone(),
                });
            } else {
                let body = self.build_tagged_numberer_body(&name, &key)?;
                self.extra.push(body);
            }
            name
        };
        let rv = self.user_call(helper, vec![o], Ty::Num, Repr::F64);
        Ok(self.into_temp(rv, Ty::Num, Repr::F64))
    }

    pub(in crate::build) fn build_tagged_numberer_body(&mut self, name: &str, ty: &Ty) -> R<Body> {
        let saved = self.swap_out();
        let saved_unwind_entry = std::mem::take(&mut self.unwind_entry);
        self.body = Body::new(name.to_string(), (Ty::Num, Repr::F64));
        self.body.small = true;
        let input = self.body.new_local(ty.clone(), Repr::F64, None);
        self.body.params.push(input);
        let entry = self.fresh();
        self.start_entry(entry);
        let built = (|| -> R<()> {
            let res = self.tagged_to_number_inline(Operand::Copy(Place::Local(input)), ty, self.span)?;
            self.terminate(Term::Return(Some(res)));
            Ok(())
        })();
        let body = std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int)));
        self.unwind_entry = saved_unwind_entry;
        self.swap_in(saved);
        built?;
        Ok(body)
    }

    fn tagged_to_number_inline(&mut self, o: Operand, ty: &Ty, span: Span) -> R<Operand> {
        let of = if *ty == Ty::Any { Ty::Unknown } else { ty.inner().clone() };
        let out = self.temp(Ty::Num, Repr::F64);
        let join = self.fresh();
        let nan = Operand::Const(Const::F64(f64::NAN.to_bits()));
        self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(nan)));
        // `undefined` first: it is the one value with no tag to switch on, and
        // reading one off it answers whichever member is numbered zero.
        if ty.nullish().is_some_and(|n| n.undef) || of == Ty::Unknown {
            let absent = self.into_temp(
                RValue::Binary(BinOp::Eq, o.clone(), Operand::Const(Const::Undef)),
                Ty::Bool,
                Repr::Int,
            );
            let present = self.fresh();
            self.terminate(Term::If { cond: absent, then: join, else_: present });
            self.start(present);
        }
        let tag = self.into_temp(RValue::SumTag(o.clone()), Ty::Num, Repr::Int);
        let mut arms: Vec<(Const, BlockId)> = Vec::new();
        let mut blocks: Vec<(BlockId, Ty)> = Vec::new();
        for m in self.a.tagged_members(&of).unwrap_or_default() {
            let Some((_, slot)) = self.a.slot_of(&of, &m) else { continue };
            let b = self.fresh();
            arms.push((Const::Int(i64::from(slot)), b));
            blocks.push((b, m));
        }
        self.terminate(Term::Switch { scrutinee: tag, arms, default: join });
        for (b, m) in blocks {
            self.start(b);
            if m == Ty::Described {
                // One tag for every type outside the others, so the box's id
                // says which and each answers as it would on its own. Types
                // with no numeric conversion fall straight through `default`
                // to `join` leaving `out` as `NaN` with no extra basic blocks.
                let matching: Vec<(usize, Ty)> = self
                    .described_ids_slice()
                    .iter()
                    .enumerate()
                    .filter(|(_, dty)| self.desc_allowed(dty) && self.has_custom_to_number(dty))
                    .map(|(i, t)| (i, t.clone()))
                    .collect();
                if matching.is_empty() {
                    self.terminate(Term::Goto(join));
                    continue;
                }
                let id = self.into_temp(RValue::DescId(o.clone()), Ty::Num, Repr::Int);
                let mut arms: Vec<(Const, BlockId)> = Vec::new();
                let mut inner: Vec<(BlockId, Ty)> = Vec::new();
                for (i, t) in matching {
                    let b = self.fresh();
                    arms.push((Const::Int(i as i64), b));
                    inner.push((b, t));
                }
                self.terminate(Term::Switch { scrutinee: id, arms, default: join });
                for (b, t) in inner {
                    self.start(b);
                    self.member_to_number(&o, &of, &t, out, span);
                    self.terminate(Term::Goto(join));
                }
                continue;
            }
            self.member_to_number(&o, &of, &m, out, span);
            self.terminate(Term::Goto(join));
        }
        self.start(join);
        Ok(Operand::Copy(Place::Local(out)))
    }

    fn has_custom_to_number(&self, m: &Ty) -> bool {
        self.converts_itself(m)
            || matches!(
                m.inner(),
                Ty::Str
                    | Ty::StrLit(_)
                    | Ty::StrSet(_)
                    | Ty::Num
                    | Ty::NumSet(_)
                    | Ty::Bool
                    | Ty::BoolLit(_)
                    | Ty::BigInt
                    | Ty::Null
                    | Ty::Array(_)
                    | Ty::TypedArray(_)
                    | Ty::Date
            )
    }

    /// One arm of `tagged_to_number`: `out` already holds the `NaN` an object
    /// with no numeric form of its own is.
    fn member_to_number(&mut self, o: &Operand, of: &Ty, m: &Ty, out: LocalId, span: Span) {
        if self.converts_itself(m) {
            let refuse = self.rt_call("ts_unknown_opaque", vec![], Ty::Void, Repr::Int);
            self.emit(StmtKind::Eval(refuse));
            return;
        }
        let numeric = matches!(
            m.inner(),
            Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) | Ty::Num | Ty::NumSet(_) | Ty::Bool | Ty::BoolLit(_)
                | Ty::BigInt | Ty::Null | Ty::Array(_) | Ty::TypedArray(_) | Ty::Date
        );
        if !numeric {
            return;
        }
        let inner = self.tagged_member_read(of, m, o.clone(), Repr::F64);
        if let Ok((rv, _, _)) = self.to_number_op(inner, m, Repr::F64, Repr::F64, span) {
            self.emit(StmtKind::Assign(Place::Local(out), rv));
        }
    }

    /// The string form of a tagged value, as a switch over its shapes.
    ///
    /// An array's is its elements joined by commas, which is what
    /// `Array.prototype.toString` does and what a template literal writes; a
    /// record's is `[object Object]`, which is what a plain object's is.
    /// The string form of a value that may not be there.
    ///
    /// The absence is tested first, because converting it would read a null
    /// pointer as whatever the inner type is. A type that admits both `null`
    /// and `undefined` asks which one it has; one that admits a single
    /// absence knows the word already.
    fn optional_to_string(
        &mut self,
        o: Operand,
        ty: &Ty,
        repr: Repr,
        span: Span,
    ) -> R<Operand> {
        let n = ty.nullish().expect("an optional type");
        let inner = ty.inner().clone();
        let out = self.temp(Ty::Str, Repr::F64);
        let join = self.fresh();
        let absent = self.is_nullish(o.clone(), ty);
        let gone = self.fresh();
        let here = self.fresh();
        self.terminate(Term::If { cond: absent, then: gone, else_: here });

        self.start(gone);
        if n.null && n.undef {
            let is_null = self.into_temp(
                RValue::Binary(BinOp::Eq, o.clone(), Operand::Const(Const::Null)),
                Ty::Bool,
                Repr::Int,
            );
            let a = self.fresh();
            let b = self.fresh();
            self.terminate(Term::If { cond: is_null, then: a, else_: b });
            for (blk, word) in [(a, "null"), (b, "undefined")] {
                self.start(blk);
                let i = self.intern(word);
                self.emit(StmtKind::Assign(
                    Place::Local(out),
                    RValue::Use(Operand::Const(Const::Str(i))),
                ));
                self.terminate(Term::Goto(join));
            }
        } else {
            let i = self.intern(if n.null { "null" } else { "undefined" });
            self.emit(StmtKind::Assign(
                Place::Local(out),
                RValue::Use(Operand::Const(Const::Str(i))),
            ));
            self.terminate(Term::Goto(join));
        }

        self.start(here);
        let ir = if inner.is_num() { Repr::F64 } else { repr };
        let (rv, t, r) = self.convert(RValue::Use(o), ty.clone(), repr, &inner, ir);
        let v = self.materialise(rv, t, r);
        let s = self.to_string_op(v, &inner, ir, span)?;
        self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(s)));
        self.terminate(Term::Goto(join));

        self.start(join);
        Ok(Operand::Copy(Place::Local(out)))
    }

    /// The string form of what a described box holds, as a switch on the id.
    ///
    /// The program's set of boxed types is a compile-time fact, so each arm is
    /// that type's own conversion. A type with no string form is named here
    /// rather than answered with something that is not what node says.
    fn described_to_string(&mut self, o: Operand, of: &Ty, span: Span) -> R<Operand> {
        let out = self.temp(Ty::Str, Repr::F64);
        let join = self.fresh();
        let matching: Vec<(usize, Ty)> = self
            .described_ids_slice()
            .iter()
            .enumerate()
            .filter(|(_, t)| self.desc_allowed(t))
            .map(|(i, t)| (i, t.clone()))
            .collect();
        let id = self.into_temp(RValue::DescId(o.clone()), Ty::Num, Repr::Int);
        let mut arms: Vec<(Const, BlockId)> = Vec::new();
        let mut plan: Vec<(BlockId, Ty)> = Vec::new();
        for (i, t) in matching {
            let b = self.fresh();
            arms.push((Const::Int(i as i64), b));
            plan.push((b, t));
        }
        let default = self.fresh();
        self.terminate(Term::Switch { scrutinee: id, arms, default });
        for (b, t) in plan {
            self.start(b);
            let inner = self.tagged_member_read(of, &t, o.clone(), Repr::F64);
            // A type this cannot convert stops the program by name rather
            // than the build, the box being one arm of a switch the rest of
            // which is fine.
            let v = match self.to_string_op(inner, &t, Repr::F64, span) {
                Ok(v) => v,
                Err(_) => {
                    let refuse =
                        self.rt_call("ts_unknown_opaque", vec![], Ty::Void, Repr::Int);
                    self.emit(StmtKind::Eval(refuse));
                    let i = self.intern("[object Object]");
                    Operand::Const(Const::Str(i))
                }
            };
            self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(v)));
            self.terminate(Term::Goto(join));
        }
        self.start(default);
        let i = self.intern("[object Object]");
        self.emit(StmtKind::Assign(
            Place::Local(out),
            RValue::Use(Operand::Const(Const::Str(i))),
        ));
        self.terminate(Term::Goto(join));
        self.start(join);
        Ok(Operand::Copy(Place::Local(out)))
    }

    /// A tagged value's string form, written in place. A type whose form
    /// holds itself, an `unknown` holding an array of `unknown`s, calls one
    /// function for the type where it recurs, which is where writing it in
    /// place had no end.
    fn tagged_to_string(&mut self, o: Operand, ty: &Ty, span: Span) -> R<Operand> {
        let has_desc = matches!(ty.inner(), Ty::Unknown | Ty::Any)
            || self.a.tagged_members(ty.inner()).is_some_and(|ms| ms.contains(&Ty::Described));
        if self.stringing.contains(ty) || has_desc {
            let name = self.tagged_stringer(ty, span)?;
            let call = self.user_call(name, vec![o], Ty::Str, Repr::F64);
            return Ok(self.into_temp(call, Ty::Str, Repr::F64));
        }
        self.stringing.insert(ty.clone());
        let written = self.tagged_to_string_here(o, ty, span);
        self.stringing.remove(ty);
        written
    }

    fn tagged_stringer(&mut self, ty: &Ty, _span: Span) -> R<String> {
        if let Some(name) = self.tagged_stringers.get(ty) { return Ok(name.clone()); }
        let name = format!("ts.string.{}", self.tagged_stringers.len());
        self.tagged_stringers.insert(ty.clone(), name.clone());
        if self.defer_witnesses {
            self.defer_helper(crate::build::DeferredHelper::TaggedStringer {
                name: name.clone(),
                ty: ty.clone(),
            });
            return Ok(name);
        }
        let body = self.build_tagged_stringer_body(&name, ty);
        self.extra.push(body);
        Ok(name)
    }

    pub(in crate::build) fn build_tagged_stringer_body(&mut self, name: &str, ty: &Ty) -> Body {
        let saved = self.swap_out();
        let outer = std::mem::replace(&mut self.stringing, std::iter::once(ty.clone()).collect());
        self.body = Body::new(name.to_string(), (Ty::Str, Repr::F64));
        self.body.small = true;
        let input = self.body.new_local(ty.clone(), Repr::F64, None);
        self.body.params.push(input);
        let entry = self.fresh();
        self.start_entry(entry);
        match self.tagged_to_string_here(Operand::Copy(Place::Local(input)), ty, self.span) {
            Ok(out) => {
                self.terminate(Term::Return(Some(out)));
            }
            Err(e) => {
                self.record(e);
                let i = self.intern("");
                self.terminate(Term::Return(Some(Operand::Const(Const::Str(i)))));
            }
        }
        self.stringing = outer;
        let body = std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int)));
        self.swap_in(saved);
        body
    }

    fn tagged_to_string_here(&mut self, o: Operand, ty: &Ty, span: Span) -> R<Operand> {
        let of = ty.inner().clone();
        let members = self.a.tagged_members(&of).unwrap_or_default();
        let out = self.temp(Ty::Str, Repr::F64);
        let join = self.fresh();

        let nullish = ty.nullish().is_some_and(|n| n.undef) || of == Ty::Unknown;
        if nullish {
            let cond = self.into_temp(
                RValue::Binary(BinOp::Eq, o.clone(), Operand::Const(Const::Undef)),
                Ty::Bool,
                Repr::Int,
            );
            let yes = self.fresh();
            let no = self.fresh();
            self.terminate(Term::If { cond, then: yes, else_: no });
            self.start(yes);
            let i = self.intern("undefined");
            self.emit(StmtKind::Assign(
                Place::Local(out),
                RValue::Use(Operand::Const(Const::Str(i))),
            ));
            self.terminate(Term::Goto(join));
            self.start(no);
        }

        let tag = self.into_temp(RValue::SumTag(o.clone()), Ty::Num, Repr::Int);
        let mut arms: Vec<(Const, BlockId)> = Vec::new();
        let mut plan: Vec<(BlockId, Ty)> = Vec::new();
        for m in &members {
            let Some((_, t)) = self.a.slot_of(&of, m) else { continue };
            let b = self.fresh();
            arms.push((Const::Int(i64::from(t)), b));
            plan.push((b, m.clone()));
        }
        let default = self.fresh();
        self.terminate(Term::Switch { scrutinee: tag, arms, default });
        for (b, m) in plan {
            self.start(b);
            // One tag stands for every type outside the other six, so its
            // string form is the box's own question: the id says which type
            // is in there and each answers the way it would on its own.
            if m == Ty::Described {
                let v = self.described_to_string(o.clone(), &of, span)?;
                self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(v)));
                self.terminate(Term::Goto(join));
                continue;
            }
            let word = match &m {
                Ty::Null => Some("null"),
                Ty::Dict(_) | Ty::Shape(_) => Some("[object Object]"),
                _ => None,
            };
            let v = match word {
                Some(w) => {
                    let i = self.intern(w);
                    Operand::Const(Const::Str(i))
                }
                None => {
                    // Every member is read out of the cell in the form it was
                    // stored in, and a `number` goes in as a double.
                    let mr = Repr::F64;
                    let inner = self.tagged_member_read(&of, &m, o.clone(), mr);
                    match &m {
                        Ty::Array(e) => {
                            let e = (**e).clone();
                            let er = self.a.elem_repr(&e);
                            let comma = Operand::Const(Const::Str(self.intern(",")));
                            self.join_op(inner, &e, er, comma, span)?
                        }
                        _ => self.to_string_op(inner, &m, mr, span)?,
                    }
                }
            };
            self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(v)));
            self.terminate(Term::Goto(join));
        }
        self.start(default);
        let i = self.intern("undefined");
        self.emit(StmtKind::Assign(
            Place::Local(out),
            RValue::Use(Operand::Const(Const::Str(i))),
        ));
        self.terminate(Term::Goto(join));
        self.start(join);
        Ok(Operand::Copy(Place::Local(out)))
    }
}
