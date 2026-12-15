//! `x as T` where no assignment would take the value: the reading
//! `TypeRelation::asserted` decided, made.
//!
//! An assertion is checked where it is written. A container whose slots hold
//! the same word under both types stays the container it was, each slot
//! tested in place, so a write through either name reaches the other as it
//! does in node. One whose slots hold something else is read into a new one.

use std::sync::Arc;
use super::*;
use crate::relation::{Asserted, TypeRelation};

impl<'a> Builder<'a> {
    pub(in crate::build) fn asserted(&self, got: &Ty, want: &Ty) -> Option<Asserted> {
        let boxed = std::cell::RefCell::default();
        let assuming = std::cell::RefCell::default();
        let widened = std::cell::RefCell::default();
        let viewed = std::cell::RefCell::default();
        let js_erased = self.graph.unit(self.file).program.source_type.is_javascript();
        let relation = TypeRelation { a: self.a, boxed: &boxed, assuming: &assuming, widened: &widened, viewed: &viewed, no_views: false, type_level: false, js_erased };
        relation.asserted(got, want)
    }

    /// Whether some value is both types: one goes where the other is
    /// wanted, in either direction, or an assertion between them has a
    /// reading.
    pub(in crate::build) fn comparable(&self, a: &Ty, b: &Ty) -> bool {
        let boxed = std::cell::RefCell::default();
        let assuming = std::cell::RefCell::default();
        let widened = std::cell::RefCell::default();
        let viewed = std::cell::RefCell::default();
        let js_erased = self.graph.unit(self.file).program.source_type.is_javascript();
        let relation = TypeRelation { a: self.a, boxed: &boxed, assuming: &assuming, widened: &widened, viewed: &viewed, no_views: false, type_level: false, js_erased };
        relation.compatible(a, b) || relation.compatible(b, a) || relation.asserted(a, b).is_some()
    }

    /// `TypeRelation::taken_by_all`, asked again where the store is built.
    pub(in crate::build) fn taken_by_all(&self, types: &[Ty]) -> Option<Ty> {
        let boxed = std::cell::RefCell::default();
        let assuming = std::cell::RefCell::default();
        let widened = std::cell::RefCell::default();
        let viewed = std::cell::RefCell::default();
        let relation = TypeRelation { a: self.a, boxed: &boxed, assuming: &assuming, widened: &widened, viewed: &viewed, no_views: false, type_level: false, js_erased: false };
        relation.taken_by_all(types)
    }

    /// The value at `want`, every test the reading names made on the way.
    pub(in crate::build) fn read_asserted(
        &mut self, plan: &Asserted, value: Operand, got: &Ty, repr: Repr, want: &Ty, wr: Repr,
    ) -> R<Operand> {
        let (rv, ty, r) = match plan {
            Asserted::Widened => self.convert(RValue::Use(value), got.clone(), repr, want, wr),
            Asserted::Renamed | Asserted::Settled => (RValue::Use(value), want.clone(), repr),
            Asserted::Tagged => {
                if matches!((got, want), (Ty::Opt(..), Ty::Opt(..))) {
                    self.read_optional_asserted(&Asserted::Tagged, value, got, repr, want, wr)?
                } else {
                    self.checked_narrow(RValue::Use(value), got.clone(), repr, want)?
                }
            }
            Asserted::Instance(base) => {
                let Ty::Class(class) = want.inner().clone() else { unreachable!("`Asserted::Instance` names a class") };
                let test = RValue::IsInstance { value: value.clone(), base: base.clone(), class };
                let held = self.into_temp(test, Ty::Bool, Repr::Int);
                let (good, bad) = (self.fresh(), self.fresh());
                self.terminate(Term::If { cond: held, then: good, else_: bad });
                self.start(bad);
                self.stop_asserting();
                self.start(good);
                (RValue::Use(value), want.clone(), repr)
            }
            Asserted::Erased(read) => {
                let (rv, ty, r) = self.convert(RValue::Use(value), got.clone(), repr, &Ty::Unknown, Repr::F64);
                let held = self.materialise(rv, ty, r);
                let read = self.read_asserted(read, held, &Ty::Unknown, Repr::F64, want, wr)?;
                (RValue::Use(read), want.clone(), wr)
            }
            Asserted::Present(payload) => {
                let absent = self.is_nullish(value.clone(), got);
                self.stop_where(absent);
                let (held, hr) = self.payload_of(value, got, repr);
                let read = self.read_asserted(payload, held, got.inner(), hr, want, wr)?;
                (RValue::Use(read), want.clone(), wr)
            }
            Asserted::Optional(payload) => {
                self.read_optional_asserted(payload, value, got, repr, want, wr)?
            }
            Asserted::Members(members) => {
                let read = self.read_member(members, value, got, want, wr)?;
                (RValue::Use(read), want.clone(), wr)
            }
            Asserted::Each(element) => {
                let read = self.read_each(element, value, got, want)?;
                (RValue::Use(read), want.clone(), Repr::F64)
            }
            Asserted::Positions(plans) => {
                let read = self.read_positions(plans, value, got, want)?;
                (RValue::Use(read), want.clone(), Repr::F64)
            }
            Asserted::Into(member, plan) => {
                let read = self.read_asserted(plan, value, got, repr, member, Repr::F64)?;
                self.convert(RValue::Use(read), member.clone(), Repr::F64, want, wr)
            }
            Asserted::MinLen(least, inner) => {
                if *least > 0 {
                    let len = self.into_temp(RValue::Len(value.clone()), Ty::Num, Repr::Int);
                    let short = self.into_temp(
                        RValue::Binary(BinOp::Lt, len, Operand::Const(Const::Int(*least as i64))),
                        Ty::Bool,
                        Repr::Int,
                    );
                    self.stop_where(short);
                }
                let read = self.read_asserted(
                    inner,
                    value,
                    unwrap_seq(got),
                    Repr::F64,
                    unwrap_seq(want),
                    Repr::F64,
                )?;
                (RValue::Use(read), want.clone(), Repr::F64)
            }
            Asserted::Empty => {
                let (Ty::Shape(shape) | Ty::Iface(shape)) = *want.inner() else {
                    unreachable!("`Asserted::Empty` names a shape or interface")
                };
                let is_iface = matches!(want.inner(), Ty::Iface(_)) || self.a.shapes[shape as usize].iface;
                if is_iface {
                    let dict_ty = Ty::Dict(Arc::new(Ty::Unknown));
                    let empty = self.dict_new(&Ty::Unknown, dict_ty.clone());
                    self.witness(empty, dict_ty, Repr::F64, shape, want, wr)
                } else {
                    let fields = self.a.shapes[shape as usize]
                        .fields
                        .iter()
                        .map(|f| zero_of(&f.ty, f.repr))
                        .collect();
                    let obj = RValue::Object {
                        shape,
                        fields,
                        present: crate::mir::Presence::from(0u32),
                        spread: Vec::new(),
                        on_stack: false,
                    };
                    (obj, Ty::Shape(shape), Repr::F64)
                }
            }
        };
        let (rv, ty, r) = self.convert(rv, ty, r, want, wr);
        Ok(self.materialise(rv, ty, r))
    }

    /// Narrow an optional `got` to an optional `want`, trapping on any nullish
    /// sentinel that `got` may hold but `want` forbids, passing kept nullish
    /// sentinels through unchanged, and asserting `payload` on present values.
    fn read_optional_asserted(
        &mut self,
        payload: &Asserted,
        value: Operand,
        got: &Ty,
        repr: Repr,
        want: &Ty,
        wr: Repr,
    ) -> R<(RValue, Ty, Repr)> {
        let inner = want.inner().clone();
        let source = if let (Ty::Opt(g, has), Ty::Opt(_, keeps)) = (got, want) {
            let forbidden = crate::ty::Nullish {
                null: has.null && !keeps.null,
                undef: has.undef && !keeps.undef,
            };
            if forbidden.null || forbidden.undef {
                let bad = self.nullish_test(value.clone(), forbidden);
                self.stop_where(bad);
            }
            let kept = crate::ty::Nullish {
                null: has.null && keeps.null,
                undef: has.undef && keeps.undef,
            };
            if !kept.null && !kept.undef {
                let (held, hr) = self.payload_of(value, got, repr);
                let ir = if inner.is_num() { Repr::F64 } else { wr };
                let read = self.read_asserted(payload, held, got.inner(), hr, &inner, ir)?;
                return Ok(self.convert(RValue::Use(read), inner, ir, want, wr));
            }
            Ty::Opt(std::sync::Arc::clone(g), kept)
        } else {
            got.clone()
        };
        self.optional_through(RValue::Use(value), source, repr, want, wr, |this, held, from, hr| {
            let held = this.materialise(held, from.clone(), hr);
            let ir = if inner.is_num() { Repr::F64 } else { wr };
            let read = this.read_asserted(payload, held, &from, hr, &inner, ir)?;
            Ok(this.convert(RValue::Use(read), inner.clone(), ir, want, wr))
        })
    }

    /// The program stopped where `failed` holds, as every assertion to a type
    /// the value is not stops it.
    pub(in crate::build) fn stop_where(&mut self, failed: Operand) {
        let (bad, good) = (self.fresh(), self.fresh());
        self.terminate(Term::If { cond: failed, then: bad, else_: good });
        self.start(bad);
        self.stop_asserting();
        self.start(good);
    }

    pub(in crate::build) fn stop_asserting(&mut self) {
        let refuse = self.rt_call("ts_unknown_cast", vec![], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(refuse));
        self.terminate(Term::Unreachable);
    }

    /// What an optional known to be present holds, out of its box where it
    /// has one.
    pub(in crate::build) fn payload_of(&mut self, value: Operand, got: &Ty, repr: Repr) -> (Operand, Repr) {
        let held = got.inner().clone();
        let hr = if held.is_num() { Repr::F64 } else if held.is_bool() { Repr::Int } else { repr };
        let (rv, ty, r) = self.convert(RValue::Use(value), got.clone(), repr, &held, hr);
        (self.materialise(rv, ty, r), hr)
    }

    /// One arm for each member the asserted type takes, chosen by the tag a
    /// sum carries in its word and a discriminated union in its header.
    fn read_member(
        &mut self, members: &[(Ty, Asserted)], value: Operand, got: &Ty, want: &Ty, wr: Repr,
    ) -> R<Operand> {
        let out = self.temp(want.clone(), wr);
        let (join, default) = (self.fresh(), self.fresh());
        let mut arms: Vec<(Const, BlockId)> = Vec::new();
        let mut bodies: Vec<(BlockId, &Ty, &Asserted)> = Vec::new();
        let selector = match got {
            Ty::Union(union) => {
                for (member, read) in members {
                    let block = self.fresh();
                    bodies.push((block, member, read));
                    for (_, layout, owner) in self.a.union_arms(*union) {
                        if self.a.member_ty(&owner) == *member
                            && let Some(id) = self.a.layout_id(&layout)
                        {
                            arms.push((Const::Int(i64::from(id)), block));
                        }
                    }
                }
                RValue::UnionIndex(value.clone())
            }
            _ => {
                for (member, read) in members {
                    let Some((_, tag)) = self.a.slot_of(got, member) else { continue };
                    let block = self.fresh();
                    bodies.push((block, member, read));
                    arms.push((Const::Int(i64::from(tag)), block));
                }
                RValue::SumTag(value.clone())
            }
        };
        let scrutinee = self.into_temp(selector, Ty::Num, Repr::Int);
        self.terminate(Term::Switch { scrutinee, arms, default });
        for (block, member, read) in bodies {
            self.start(block);
            let mr = if member.is_bool() { Repr::Int } else { Repr::F64 };
            let held = match got {
                Ty::Union(_) => self.into_temp(RValue::Use(value.clone()), member.clone(), mr),
                _ => self.tagged_member_read(got, member, value.clone(), mr),
            };
            let read = self.read_asserted(read, held, member, mr, want, wr)?;
            self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(read)));
            self.terminate(Term::Goto(join));
        }
        self.start(default);
        self.stop_asserting();
        self.start(join);
        Ok(Operand::Copy(Place::Local(out)))
    }

    /// An array's elements or a record's values, each read at what the
    /// asserted type holds there.
    fn read_each(&mut self, element: &Asserted, value: Operand, got: &Ty, want: &Ty) -> R<Operand> {
        let source = self.materialise(RValue::Use(value), got.clone(), Repr::F64);
        match (unwrap_seq(got), unwrap_seq(want)) {
            (Ty::Array(from), Ty::Array(to)) => {
                let Some(base) = source.local() else {
                    return err(self.file, self.span, "this array is not supported yet in the MIR builder");
                };
                let (fr, tr) = (self.elem_r(from), self.elem_r(to));
                let load = |index: Operand| RValue::Load(Place::Index { base, index: Box::new(index) });
                if fr == tr && self.held_alike(element, from, to) {
                    self.each_index(&source, |b, index| {
                        let held = b.into_temp(load(index), (**from).clone(), fr);
                        b.read_asserted(element, held, from, fr, to, tr)?;
                        Ok(())
                    })?;
                    return Ok(self.into_temp(RValue::Use(source), want.clone(), Repr::F64));
                }
                let out = self.into_temp(
                    RValue::Array { elem: (**to).clone(), elem_repr: tr, items: Vec::new(), on_stack: false },
                    want.clone(),
                    Repr::F64,
                );
                self.each_index(&source, |b, index| {
                    let held = b.into_temp(load(index), (**from).clone(), fr);
                    let read = b.read_asserted(element, held, from, fr, to, tr)?;
                    b.push_array(&out, read, to, tr);
                    Ok(())
                })?;
                Ok(out)
            }
            (Ty::Dict(from), Ty::Dict(to)) => {
                let kept = self.held_alike(element, from, to);
                let out = if kept {
                    None
                } else {
                    let made = self.dict_new(to, want.clone());
                    Some(self.into_temp(made, want.clone(), Repr::F64))
                };
                let names = Ty::Array(Arc::new(Ty::Str));
                let keys = self.rt_call("ts_record_keys", vec![source.clone()], names.clone(), Repr::F64);
                let keys = self.into_temp(keys, names, Repr::F64);
                let listed = keys.local().expect("`into_temp` answers a local");
                let entry = if from.is_opt() { (**from).clone() } else { (**from).clone().opt() };
                self.each_index(&keys, |b, index| {
                    let key = b.into_temp(RValue::Load(Place::Index { base: listed, index: Box::new(index) }), Ty::Str, Repr::F64);
                    // A record of `unknown`s is asked for its value, the
                    // container saying what its slots hold.
                    let (held, hr) = if **from == Ty::Unknown {
                        let found = b.record_value(source.clone(), key.clone());
                        (b.into_temp(found, Ty::Unknown, Repr::F64), Repr::F64)
                    } else {
                        let found = b.dict_get(source.clone(), key.clone(), from, entry.clone(), Repr::F64);
                        let found = b.into_temp(found, entry.clone(), Repr::F64);
                        if from.is_opt() { (found, Repr::F64) } else { b.payload_of(found, &entry, Repr::F64) }
                    };
                    let read = b.read_asserted(element, held, from, hr, to, Repr::F64)?;
                    if let Some(out) = &out {
                        b.dict_set(out.clone(), key, read);
                    }
                    Ok(())
                })?;
                Ok(match out {
                    Some(out) => out,
                    None => self.into_temp(RValue::Use(source), want.clone(), Repr::F64),
                })
            }
            _ => {
                let (rv, t, r) = self.convert(RValue::Use(source), got.clone(), Repr::F64, want, Repr::F64);
                Ok(self.materialise(rv, t, r))
            }
        }
    }

    /// An array as the tuple an assertion names: its length held to the
    /// positions that have to be there, each of those read as its own type,
    /// and a position the array stops short of left absent.
    fn read_positions(&mut self, plans: &[Asserted], value: Operand, got: &Ty, want: &Ty) -> R<Operand> {
        if let (Ty::Tuple(from), Ty::Tuple(items)) = (got.inner().clone(), want.inner().clone()) {
            let (Some(&source), Some(&shape)) = (self.a.tuple_shape.get(from.as_slice()), self.a.tuple_shape.get(items.as_slice())) else {
                return err(self.file, self.span, "unknown tuple layout");
            };
            let Some(base) = value.local() else {
                return err(self.file, self.span, "this tuple is not supported yet in the MIR builder");
            };
            let mut fields = Vec::with_capacity(items.len());
            for (index, ((held_ty, ty), plan)) in from.iter().zip(items.iter()).zip(plans).enumerate() {
                let load = RValue::Load(Place::Field { base, index: index as u32, owner: FieldOwner::Tuple(source) });
                let held = self.into_temp(load, held_ty.clone(), Repr::F64);
                fields.push(self.read_asserted(plan, held, held_ty, Repr::F64, ty, Repr::F64)?);
            }
            let length = Operand::Const(Const::Int(items.len() as i64));
            let tuple = RValue::Tuple { shape, items: fields, length, on_stack: false };
            return Ok(self.into_temp(tuple, want.clone(), Repr::F64));
        }
        let (Ty::Array(elem), Ty::Tuple(items)) = (got.inner().clone(), want.inner().clone()) else {
            unreachable!("`Asserted::Positions` is an array or a tuple read as a tuple")
        };
        let Some(&shape) = self.a.tuple_shape.get(items.as_slice()) else {
            return err(self.file, self.span, "unknown tuple layout");
        };
        let Some(base) = value.local() else {
            return err(self.file, self.span, "this array is not supported yet in the MIR builder");
        };
        let er = self.elem_r(&elem);
        let length = self.into_temp(RValue::Len(value), Ty::Num, Repr::Int);
        let required = items.required_count();
        let short = self.into_temp(
            RValue::Binary(BinOp::Lt, length.clone(), Operand::Const(Const::Int(required as i64))),
            Ty::Bool,
            Repr::Int,
        );
        self.stop_where(short);
        let mut fields = Vec::with_capacity(items.len());
        for (index, (ty, plan)) in items.iter().zip(plans).enumerate() {
            let slot = self.temp(ty.clone(), Repr::F64);
            let (present, absent, join) = (self.fresh(), self.fresh(), self.fresh());
            let has = self.into_temp(
                RValue::Binary(BinOp::Gt, length.clone(), Operand::Const(Const::Int(index as i64))),
                Ty::Bool,
                Repr::Int,
            );
            self.terminate(Term::If { cond: has, then: present, else_: absent });
            self.start(present);
            let load = RValue::Load(Place::Index { base, index: Box::new(Operand::Const(Const::Int(index as i64))) });
            let held = self.into_temp(load, (*elem).clone(), er);
            let read = self.read_asserted(plan, held, &elem, er, ty, Repr::F64)?;
            self.emit(StmtKind::Assign(Place::Local(slot), RValue::Use(read)));
            self.terminate(Term::Goto(join));
            self.start(absent);
            self.emit(StmtKind::Assign(Place::Local(slot), RValue::Use(zero_of(ty, Repr::F64))));
            self.terminate(Term::Goto(join));
            self.start(join);
            fields.push(Operand::Copy(Place::Local(slot)));
        }
        let most = Operand::Const(Const::Int(items.len() as i64));
        let over = self.into_temp(RValue::Binary(BinOp::Gt, length.clone(), most.clone()), Ty::Bool, Repr::Int);
        let count = self.temp(Ty::Num, Repr::Int);
        let (capped, whole, counted) = (self.fresh(), self.fresh(), self.fresh());
        self.terminate(Term::If { cond: over, then: capped, else_: whole });
        self.start(capped);
        self.emit(StmtKind::Assign(Place::Local(count), RValue::Use(most)));
        self.terminate(Term::Goto(counted));
        self.start(whole);
        self.emit(StmtKind::Assign(Place::Local(count), RValue::Use(length)));
        self.terminate(Term::Goto(counted));
        self.start(counted);
        let tuple = RValue::Tuple { shape, items: fields, length: Operand::Copy(Place::Local(count)), on_stack: false };
        Ok(self.into_temp(tuple, want.clone(), Repr::F64))
    }

    /// Whether a reading hands back the word it was given, so that a
    /// container of such words is the same container under either type.
    fn held_alike(&self, plan: &Asserted, got: &Ty, want: &Ty) -> bool {
        match plan {
            Asserted::Renamed | Asserted::Settled | Asserted::Instance(_) => true,
            Asserted::Widened => got == want || matches!((got, want), (Ty::Shape(_) | Ty::Class(_), Ty::Union(_))),
            Asserted::Tagged
            | Asserted::Erased(_)
            | Asserted::Positions(_)
            | Asserted::Into(..)
            | Asserted::Empty => false,
            Asserted::Present(payload) => {
                !crate::ty::opt_boxed(got.inner()) && self.held_alike(payload, got.inner(), want)
            }
            Asserted::Optional(payload) => {
                !crate::ty::opt_boxed(got.inner())
                    && !crate::ty::opt_boxed(want.inner())
                    && got.nullish() == want.nullish()
                    && self.held_alike(payload, got.inner(), want.inner())
            }
            Asserted::Members(members) => {
                matches!(got, Ty::Union(_)) && members.iter().all(|(member, read)| self.held_alike(read, member, want))
            }
            Asserted::Each(element) => match (unwrap_seq(got), unwrap_seq(want)) {
                (Ty::Array(from), Ty::Array(to)) => self.elem_r(from) == self.elem_r(to) && self.held_alike(element, from, to),
                (Ty::Dict(from), Ty::Dict(to)) => self.held_alike(element, from, to),
                _ => false,
            },
            Asserted::MinLen(_, inner) => self.held_alike(inner, unwrap_seq(got), unwrap_seq(want)),
        }
    }
}

fn unwrap_seq(ty: &Ty) -> &Ty {
    match ty {
        Ty::ArrayMin(a, _) => a.as_ref(),
        Ty::OpenTuple(o) => &o.array,
        other => other,
    }
}
