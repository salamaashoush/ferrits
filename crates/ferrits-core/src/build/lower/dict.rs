//! `Record<string, T>` and `{ [k: string]: T }`, which are an object to the
//! program and the runtime's hash table underneath.
//!
//! Everything here reads or writes through the same helpers a `Map` does. What
//! differs is the surface: a record is indexed and enumerated the way an
//! object is, and has no `get` for a key called `get` to collide with.

use std::sync::Arc;
use super::super::*;
use super::collection::MapKey;

/// A record property key: a known string, a known symbol, or a dynamic union /
/// `unknown` that dispatches at runtime between symbol and stringified keys.
#[derive(Clone)]
pub(in crate::build) enum DictKey {
    Str(Operand),
    Sym(Operand),
    Dyn(Operand, Ty, Repr),
}

impl<'a> Builder<'a> {
    /// A fresh empty record. Its keys are always strings, so the table is
    /// built for the string side of the hash.
    pub(in crate::build) fn dict_new(&mut self, vty: &Ty, ty: Ty) -> RValue {
        self.rt_call(
            "ts_map_new",
            vec![
                Operand::Const(Const::Int(1)),
                Operand::Const(Const::Undef),
                elem_ops_operand(vty),
            ],
            ty,
            Repr::F64,
        )
    }

    /// `d[k]`, which answers the value or `undefined`.
    pub(in crate::build) fn dict_get(
        &mut self,
        recv: Operand,
        key: Operand,
        vty: &Ty,
        ty: Ty,
        repr: Repr,
    ) -> RValue {
        self.record_read(recv, key, vty, ty, repr)
    }

    /// `d[k] = v` through a name declared a record of `unknown`s, where the
    /// table may be one of another value type: the table takes the value as
    /// what it holds, and stops the program on one it cannot hold.
    pub(in crate::build) fn dict_set_at(&mut self, recv: Operand, key: Operand, value: Operand, vty: &Ty) {
        if !self.reads_widened(vty) {
            return self.dict_set(recv, key, value);
        }
        let call = self.rt_call("ts_map_set_str_unknown", vec![recv, key, value], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(call));
    }

    /// `d[k] = v`.
    pub(in crate::build) fn dict_set(
        &mut self,
        recv: Operand,
        key: Operand,
        value: Operand,
    ) {
        self.map_store(recv, MapKey::Str(key), Some(value));
    }

    pub(in crate::build) fn dict_set_hint(
        &mut self,
        recv: Operand,
        key: Operand,
        value: Operand,
        fresh: Operand,
    ) {
        let bits = {
            let rv = RValue::ToBits(value.clone());
            match value.local() {
                Some(from) => self.borrow_temp(rv, Ty::Num, Repr::Int, from),
                None => self.into_temp(rv, Ty::Num, Repr::Int),
            }
        };
        let call = self.rt_call("ts_map_set_str_hint", vec![recv, key, bits, fresh], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(call));
    }

    /// Classify an already-evaluated key value as a string, symbol, or dynamic
    /// `PropertyKey` (`string | number | symbol` / `unknown`).
    pub(in crate::build) fn dict_key_from_val(
        &mut self,
        value: Operand,
        ty: Ty,
        repr: Repr,
        span: Span,
    ) -> R<DictKey> {
        if !ty.is_opt() && matches!(ty.inner(), Ty::Symbol | Ty::UniqueSym(_)) {
            let (rv, t, r) = self.convert(RValue::Use(value), ty, repr, &Ty::Symbol, Repr::F64);
            return Ok(DictKey::Sym(self.materialise(rv, t, r)));
        }
        if ty.is_opt() && matches!(ty.inner(), Ty::Symbol | Ty::UniqueSym(_)) {
            return Ok(DictKey::Dyn(value, ty, repr));
        }
        if matches!(ty.inner(), Ty::Unknown | Ty::Any)
            || (matches!(ty.inner(), Ty::Sum(_))
                && self.a.tagged_members(ty.inner()).is_some_and(|ms| {
                    ms.iter().any(|m| matches!(m.inner(), Ty::Symbol | Ty::UniqueSym(_) | Ty::Described))
                }))
        {
            return Ok(DictKey::Dyn(value, ty, repr));
        }
        if ty.is_str() && !ty.is_opt() {
            let (rv, t, r) = self.convert(RValue::Use(value), ty, repr, &Ty::Str, Repr::F64);
            return Ok(DictKey::Str(self.materialise(rv, t, r)));
        }
        Ok(DictKey::Str(self.to_string_op(value, &ty, repr, span)?))
    }

    /// Evaluate a computed property key expression into a `DictKey`.
    pub(in crate::build) fn dict_key_of(&mut self, index: &'a Expression<'a>) -> R<DictKey> {
        let (rv, ty, repr) = self.expr(index)?;
        let value = self.materialise(rv, ty.clone(), repr);
        self.dict_key_from_val(value, ty, repr, index.span())
    }

    /// Snapshot a `DictKey` across a potentially impure subsequent evaluation.
    pub(in crate::build) fn snapshot_dict_key(&mut self, key: DictKey, impure: bool) -> DictKey {
        match key {
            DictKey::Str(op) => DictKey::Str(self.snapshot(op, &Ty::Str, Repr::F64, impure)),
            DictKey::Sym(op) => DictKey::Sym(self.snapshot(op, &Ty::Symbol, Repr::F64, impure)),
            DictKey::Dyn(op, ty, repr) => {
                let op = self.snapshot(op, &ty, repr, impure);
                DictKey::Dyn(op, ty, repr)
            }
        }
    }

    /// Dispatch a `DictKey` into a string-key path or a symbol-key path.
    pub(in crate::build) fn dispatch_dict_key(
        &mut self,
        key: DictKey,
        result_ty: Ty,
        result_repr: Repr,
        span: Span,
        mut on_str: impl FnMut(&mut Self, Operand) -> R<(RValue, Ty, Repr)>,
        mut on_sym: impl FnMut(&mut Self, Operand) -> R<(RValue, Ty, Repr)>,
    ) -> R<(RValue, Ty, Repr)> {
        match key {
            DictKey::Str(s) => on_str(self, s),
            DictKey::Sym(s) => on_sym(self, s),
            DictKey::Dyn(k, kt, kr) => {
                let out = (result_ty != Ty::Void).then(|| self.temp(result_ty.clone(), result_repr));
                let join = self.fresh();
                let emit_arm = |b: &mut Self, rv: RValue, t: Ty, r: Repr| {
                    let (rv, _, _) = b.convert(rv, t, r, &result_ty, result_repr);
                    if let Some(out) = out {
                        b.emit(StmtKind::Assign(Place::Local(out), rv));
                    } else {
                        b.emit(StmtKind::Eval(rv));
                    }
                    b.terminate(Term::Goto(join));
                };
                if kt.is_opt() && matches!(kt.inner(), Ty::Symbol | Ty::UniqueSym(_)) {
                    let nullish = self.is_nullish(k.clone(), &kt);
                    let (null_bb, sym_bb) = (self.fresh(), self.fresh());
                    self.terminate(Term::If { cond: nullish, then: null_bb, else_: sym_bb });
                    self.start(null_bb);
                    let s = self.to_string_op(k.clone(), &kt, kr, span)?;
                    let (rv, t, r) = on_str(self, s)?;
                    emit_arm(self, rv, t, r);
                    self.start(sym_bb);
                    let (srv, st, sr) = self.convert(RValue::Use(k), kt, kr, &Ty::Symbol, Repr::F64);
                    let sym = self.materialise(srv, st, sr);
                    let (rv, t, r) = on_sym(self, sym)?;
                    emit_arm(self, rv, t, r);
                    self.start(join);
                    return Ok(match out {
                        Some(out) => (RValue::Use(Operand::Copy(Place::Local(out))), result_ty, result_repr),
                        None => (RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::Int),
                    });
                }
                let of = kt.inner().clone();
                let val = if kt.is_opt() || matches!(of, Ty::Unknown | Ty::Any) {
                    let nullish = self.is_nullish(k.clone(), &kt);
                    let (null_bb, non_null_bb) = (self.fresh(), self.fresh());
                    self.terminate(Term::If { cond: nullish, then: null_bb, else_: non_null_bb });
                    self.start(null_bb);
                    let s = self.to_string_op(k.clone(), &kt, kr, span)?;
                    let (rv, t, r) = on_str(self, s)?;
                    emit_arm(self, rv, t, r);
                    self.start(non_null_bb);
                    if kt.is_opt() {
                        let (urv, ut, ur) = self.convert(RValue::Use(k), kt, kr, &of, Repr::F64);
                        self.materialise(urv, ut, ur)
                    } else {
                        k
                    }
                } else {
                    k
                };
                let whole = val.clone();
                let of_for_arm = of.clone();
                let (rv, t, r) = self.dispatch_members(
                    val,
                    &of,
                    result_ty.clone(),
                    result_repr,
                    span,
                    |b, member_op, member_ty| {
                        if matches!(member_ty.inner(), Ty::Symbol | Ty::UniqueSym(_)) {
                            let (srv, st, sr) =
                                b.convert(RValue::Use(member_op), member_ty, Repr::F64, &Ty::Symbol, Repr::F64);
                            let sym = b.materialise(srv, st, sr);
                            return on_sym(b, sym);
                        }
                        if member_ty == Ty::Described {
                            let cell = if matches!(of_for_arm, Ty::Unknown | Ty::Any) {
                                whole.clone()
                            } else {
                                let (crv, ct, cr) = b.convert(
                                    RValue::Use(whole.clone()),
                                    of_for_arm.clone(),
                                    Repr::F64,
                                    &Ty::Unknown,
                                    Repr::F64,
                                );
                                b.materialise(crv, ct, cr)
                            };
                            let desc_out = (result_ty != Ty::Void)
                                .then(|| b.temp(result_ty.clone(), result_repr));
                            let desc_join = b.fresh();
                            b.desc_switch(
                                &cell,
                                None,
                                desc_join,
                                |_, t| matches!(t.inner(), Ty::Symbol | Ty::UniqueSym(_)),
                                |b, raw_sym, raw_ty| {
                                    let (srv, st, sr) = b.convert(
                                        RValue::Use(raw_sym),
                                        raw_ty.clone(),
                                        Repr::F64,
                                        &Ty::Symbol,
                                        Repr::F64,
                                    );
                                    let sym = b.materialise(srv, st, sr);
                                    let (rv, t, r) = on_sym(b, sym)?;
                                    let (rv, _, _) = b.convert(rv, t, r, &result_ty, result_repr);
                                    if let Some(o) = desc_out {
                                        b.emit(StmtKind::Assign(Place::Local(o), rv));
                                    } else {
                                        b.emit(StmtKind::Eval(rv));
                                    }
                                    Ok(())
                                },
                            )?;
                            let s = b.to_string_op(cell, &Ty::Unknown, Repr::F64, span)?;
                            let (rv, t, r) = on_str(b, s)?;
                            let (rv, _, _) = b.convert(rv, t, r, &result_ty, result_repr);
                            if let Some(o) = desc_out {
                                b.emit(StmtKind::Assign(Place::Local(o), rv));
                            } else {
                                b.emit(StmtKind::Eval(rv));
                            }
                            b.terminate(Term::Goto(desc_join));
                            b.start(desc_join);
                            return Ok(match desc_out {
                                Some(o) => (RValue::Use(Operand::Copy(Place::Local(o))), result_ty.clone(), result_repr),
                                None => (RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::Int),
                            });
                        }
                        let str_key = if member_ty.is_str() && !member_ty.is_opt() {
                            let (srv, st, sr) =
                                b.convert(RValue::Use(member_op), member_ty, Repr::F64, &Ty::Str, Repr::F64);
                            b.materialise(srv, st, sr)
                        } else {
                            b.to_string_op(member_op, &member_ty, Repr::F64, span)?
                        };
                        on_str(b, str_key)
                    },
                )?;
                emit_arm(self, rv, t, r);
                self.start(join);
                Ok(match out {
                    Some(out) => (RValue::Use(Operand::Copy(Place::Local(out))), result_ty, result_repr),
                    None => (RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::Int),
                })
            }
        }
    }

    /// `d[sym]`, reading from the record's lazily allocated symbol side-table.
    pub(in crate::build) fn dict_get_sym(
        &mut self,
        recv: Operand,
        sym: Operand,
        vty: &Ty,
        ty: Ty,
        repr: Repr,
    ) -> RValue {
        let call = self.rt_call("ts_dict_get_sym", vec![recv.clone(), sym], Ty::Num, Repr::Int);
        let held = crate::own::table::runtime_counts(vty);
        let (slot_ty, slot_repr) = if held { (vty.clone(), Repr::F64) } else { (Ty::Num, Repr::Int) };
        let slot = self.slot_temp(slot_ty, slot_repr, &recv);
        self.emit(StmtKind::Assign(Place::Local(slot), call));
        let out = self.temp(ty.clone(), repr);
        let found = self.into_temp(
            RValue::Binary(
                BinOp::Ne,
                Operand::Copy(Place::Local(slot)),
                Operand::Const(Const::Undef),
            ),
            Ty::Bool,
            Repr::Int,
        );
        let hit = self.fresh();
        let miss = self.fresh();
        let join = self.fresh();
        self.terminate(Term::If { cond: found, then: hit, else_: miss });
        self.start(hit);
        if self.a.records_widened.load(std::sync::atomic::Ordering::Relaxed)
            && matches!(vty.inner(), Ty::Iface(_) | Ty::Shape(_) | Ty::Class(_))
            && !self.reads_widened(vty)
        {
            let is_unk = self.rt_call(
                "ts_map_values_are",
                vec![recv.clone(), elem_ops_operand(&Ty::Unknown)],
                Ty::Num,
                Repr::Int,
            );
            let is_unk = self.into_temp(is_unk, Ty::Num, Repr::Int);
            let is_unk = self.into_temp(
                RValue::Binary(BinOp::Ne, is_unk, Operand::Const(Const::Int(0))),
                Ty::Bool,
                Repr::Int,
            );
            let hit_unk = self.fresh();
            let hit_typed = self.fresh();
            self.terminate(Term::If { cond: is_unk, then: hit_unk, else_: hit_typed });
            self.start(hit_unk);
            let word = self.rt_call(
                "ts_map_slot_unknown",
                vec![recv.clone(), Operand::Copy(Place::Local(slot))],
                Ty::Num,
                Repr::Int,
            );
            let bits = self.into_temp(word, Ty::Num, Repr::Int);
            let unk = self.into_temp(RValue::FromBits(bits, Ty::Unknown), Ty::Unknown, Repr::F64);
            let (conv, _, _) = self.convert(RValue::Use(unk), Ty::Unknown, Repr::F64, &ty, repr);
            self.emit(StmtKind::Assign(Place::Local(out), conv));
            self.terminate(Term::Goto(join));
            self.start(hit_typed);
        }
        let v = if self.reads_widened(vty) {
            let word = self.rt_call(
                "ts_map_slot_unknown",
                vec![recv, Operand::Copy(Place::Local(slot))],
                Ty::Num,
                Repr::Int,
            );
            let bits = self.into_temp(word, Ty::Num, Repr::Int);
            self.into_temp(RValue::FromBits(bits, Ty::Unknown), vty.clone(), Repr::F64)
        } else if held {
            self.into_temp(RValue::Load(Place::Cell(slot)), vty.clone(), Repr::F64)
        } else {
            let bits = self.into_temp(RValue::Load(Place::Cell(slot)), Ty::Num, Repr::Int);
            self.into_temp(RValue::FromBits(bits, vty.clone()), vty.clone(), Repr::F64)
        };
        let (conv, _, _) = self.convert(RValue::Use(v), vty.clone(), Repr::F64, &ty, repr);
        self.emit(StmtKind::Assign(Place::Local(out), conv));
        self.terminate(Term::Goto(join));
        self.start(miss);
        let miss_rv = if ty.is_opt() || matches!(ty, Ty::Unknown | Ty::Any | Ty::Undef | Ty::Sum(_)) {
            self.convert(RValue::Use(Operand::Const(Const::Undef)), Ty::Undef, Repr::F64, &ty, repr).0
        } else {
            RValue::Use(zero_of(&ty, repr))
        };
        self.emit(StmtKind::Assign(Place::Local(out), miss_rv));
        self.terminate(Term::Goto(join));
        self.start(join);
        RValue::Use(Operand::Copy(Place::Local(out)))
    }

    /// `d[sym] = v` into the record's lazily allocated symbol side-table.
    pub(in crate::build) fn dict_set_sym(&mut self, recv: Operand, sym: Operand, value: Operand) {
        let bits = {
            let rv = RValue::ToBits(value.clone());
            match value.local() {
                Some(from) => self.borrow_temp(rv, Ty::Num, Repr::Int, from),
                None => self.into_temp(rv, Ty::Num, Repr::Int),
            }
        };
        let call = self.rt_call("ts_dict_set_sym", vec![recv, sym, bits], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(call));
    }

    /// `d[sym] = v` with widened-record checking when `vty` is `unknown`/`any`.
    pub(in crate::build) fn dict_set_sym_at(
        &mut self,
        recv: Operand,
        sym: Operand,
        value: Operand,
        vty: &Ty,
    ) {
        if !self.reads_widened(vty) {
            return self.dict_set_sym(recv, sym, value);
        }
        let call = self.rt_call("ts_dict_set_sym_unknown", vec![recv, sym, value], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(call));
    }

    /// `d[k]` for a `DictKey` (string, symbol, or dynamic union).
    pub(in crate::build) fn dict_get_key(
        &mut self,
        recv: Operand,
        key: DictKey,
        vty: &Ty,
        ty: Ty,
        repr: Repr,
        span: Span,
    ) -> R<RValue> {
        let (rv, _, _) = self.dispatch_dict_key(
            key,
            ty.clone(),
            repr,
            span,
            |b, s| Ok((b.dict_get(recv.clone(), s, vty, ty.clone(), repr), ty.clone(), repr)),
            |b, sym| Ok((b.dict_get_sym(recv.clone(), sym, vty, ty.clone(), repr), ty.clone(), repr)),
        )?;
        Ok(rv)
    }

    /// `d[k] = v` for a `DictKey`.
    pub(in crate::build) fn dict_set_key(
        &mut self,
        recv: Operand,
        key: DictKey,
        value: Operand,
        span: Span,
    ) -> R<()> {
        let _ = self.dispatch_dict_key(
            key,
            Ty::Void,
            Repr::Int,
            span,
            |b, s| {
                b.dict_set(recv.clone(), s, value.clone());
                Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::Int))
            },
            |b, sym| {
                b.dict_set_sym(recv.clone(), sym, value.clone());
                Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::Int))
            },
        )?;
        Ok(())
    }

    /// `d[k] = v` with widened-record checking for a `DictKey`.
    pub(in crate::build) fn dict_set_key_at(
        &mut self,
        recv: Operand,
        key: DictKey,
        value: Operand,
        vty: &Ty,
        span: Span,
    ) -> R<()> {
        let _ = self.dispatch_dict_key(
            key,
            Ty::Void,
            Repr::Int,
            span,
            |b, s| {
                b.dict_set_at(recv.clone(), s, value.clone(), vty);
                Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::Int))
            },
            |b, sym| {
                b.dict_set_sym_at(recv.clone(), sym, value.clone(), vty);
                Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::Int))
            },
        )?;
        Ok(())
    }

    /// `Object.hasOwn(d, k)` / `k in d` for a `DictKey`.
    pub(in crate::build) fn dict_has_key(&mut self, recv: Operand, key: DictKey, span: Span) -> R<RValue> {
        let (rv, _, _) = self.dispatch_dict_key(
            key,
            Ty::Bool,
            Repr::Int,
            span,
            |b, s| {
                let rv = b.rt_call("ts_map_has_str", vec![recv.clone(), s], Ty::Bool, Repr::Int);
                Ok((rv, Ty::Bool, Repr::Int))
            },
            |b, sym| {
                let rv = b.rt_call("ts_dict_has_sym", vec![recv.clone(), sym], Ty::Bool, Repr::Int);
                Ok((rv, Ty::Bool, Repr::Int))
            },
        )?;
        Ok(rv)
    }

    /// `delete d[k]` / `Reflect.deleteProperty(d, k)` for a `DictKey`.
    pub(in crate::build) fn dict_del_key(&mut self, recv: Operand, key: DictKey, span: Span) -> R<RValue> {
        let (rv, _, _) = self.dispatch_dict_key(
            key,
            Ty::Bool,
            Repr::Int,
            span,
            |b, s| {
                let rv = b.rt_call(
                    "ts_map_delete",
                    vec![recv.clone(), Operand::Const(Const::F64(0)), s],
                    Ty::Bool,
                    Repr::Int,
                );
                Ok((rv, Ty::Bool, Repr::Int))
            },
            |b, sym| {
                let rv = b.rt_call("ts_dict_del_sym", vec![recv.clone(), sym], Ty::Bool, Repr::Int);
                Ok((rv, Ty::Bool, Repr::Int))
            },
        )?;
        Ok(rv)
    }

    /// Read a symbol property from a non-nullish `Ty::Unknown` value: if the
    /// value holds a `Dict` (`Rec` tag), reads its symbol side-table; otherwise
    /// answers `undefined`.
    pub(in crate::build) fn unknown_get_sym(
        &mut self,
        boxed: Operand,
        sym: Operand,
        ty: Ty,
        repr: Repr,
    ) -> RValue {
        let dict_ty = Ty::Dict(Arc::new(Ty::Unknown));
        let Some((_, rec_tag)) = self.a.slot_of(&Ty::Unknown, &dict_ty) else {
            return self.convert(RValue::Use(Operand::Const(Const::Undef)), Ty::Undef, Repr::F64, &ty, repr).0;
        };
        let out = self.temp(ty.clone(), repr);
        let tag = self.into_temp(RValue::SumTag(boxed.clone()), Ty::Num, Repr::Int);
        let is_rec = self.into_temp(
            RValue::Binary(BinOp::Eq, tag, Operand::Const(Const::Int(i64::from(rec_tag)))),
            Ty::Bool,
            Repr::Int,
        );
        let (hit, miss, join) = (self.fresh(), self.fresh(), self.fresh());
        self.terminate(Term::If { cond: is_rec, then: hit, else_: miss });
        self.start(hit);
        let d = self.into_temp(self.sum_get(&Ty::Unknown, &dict_ty, boxed), dict_ty, Repr::F64);
        let got = self.dict_get_sym(d, sym, &Ty::Unknown, ty.clone(), repr);
        self.emit(StmtKind::Assign(Place::Local(out), got));
        self.terminate(Term::Goto(join));
        self.start(miss);
        let undef = self.convert(RValue::Use(Operand::Const(Const::Undef)), Ty::Undef, Repr::F64, &ty, repr).0;
        self.emit(StmtKind::Assign(Place::Local(out), undef));
        self.terminate(Term::Goto(join));
        self.start(join);
        RValue::Use(Operand::Copy(Place::Local(out)))
    }

    /// One spread source's properties into the record `d` holding `vty`s,
    /// as `{ ...source }` copies them.
    fn spread_into_record(&mut self, d: &Operand, vty: &Ty, src: Operand, st: &Ty, sr: Repr, span: Span) -> R<()> {
        if let Ty::Indexed { object, .. } = st.peel_opt() {
            match object.inner().clone() {
                Ty::Iface(view) => {
                    let names = self.view_keys(src.clone(), view);
                    let names = self.into_temp(names, Ty::Array(Arc::new(Ty::Str)), Repr::F64);
                    let base = names.local().expect("a temporary is a local");
                    self.each_index(&names, |b, index| {
                        let key = b.into_temp(
                            RValue::Load(Place::Index { base, index: Box::new(index) }),
                            Ty::Str,
                            Repr::F64,
                        );
                        let value = b.view_index_get(src.clone(), view, key.clone());
                        let value = b.into_temp(value, Ty::Unknown, Repr::F64);
                        let held = if matches!(vty, Ty::Unknown | Ty::Any) {
                            value
                        } else {
                            b.narrowed_slot(RValue::Use(value), vty, Repr::F64)?
                        };
                        b.dict_set(d.clone(), key, held);
                        Ok(())
                    })?;
                    return Ok(());
                }
                Ty::Class(cname) if crate::infer::class_rest_slot(self.a, &cname).is_some() => {
                    let inner = Ty::Class(cname.clone());
                    for f in self.a.enumerable_fields(&inner).unwrap_or_default() {
                        let Some((rv, t, r)) = self.named_field_value(&src, &inner, &f.name, span)? else {
                            return err(self.file, span, format!("spreading `{st}` cannot read `{}`", f.name));
                        };
                        let (rv, t, r) = self.convert(rv, t, r, vty, Repr::F64);
                        let v = self.materialise(rv, t, r);
                        let i = self.intern(&f.name);
                        self.dict_set(d.clone(), Operand::Const(Const::Str(i)), v);
                    }
                    let rest = self.class_rest_of(&src, &cname)?;
                    let has = self.into_temp(
                        RValue::Binary(BinOp::Ne, rest.clone(), Operand::Const(Const::Undef)),
                        Ty::Bool,
                        Repr::Int,
                    );
                    let (hit, join) = (self.fresh(), self.fresh());
                    self.terminate(Term::If { cond: has, then: hit, else_: join });
                    self.start(hit);
                    let record = crate::infer::rest_ty().inner().clone();
                    let (rv, _, _) = self.convert(RValue::Use(rest), crate::infer::rest_ty(), Repr::F64, &record, Repr::F64);
                    let dict = self.into_temp(rv, record, Repr::F64);
                    if matches!(vty, Ty::Unknown | Ty::Any) {
                        let call = self.rt_call("ts_map_extend", vec![d.clone(), dict], Ty::Void, Repr::Int);
                        self.emit(StmtKind::Eval(call));
                    } else {
                        let listed = Ty::Array(Arc::new(Ty::Str));
                        let keys = self.rt_call("ts_record_keys", vec![dict.clone()], listed.clone(), Repr::F64);
                        let keys = self.into_temp(keys, listed, Repr::F64);
                        let base = keys.local().expect("a temporary is a local");
                        self.each_index(&keys, |b, index| {
                            let key = b.into_temp(
                                RValue::Load(Place::Index { base, index: Box::new(index) }),
                                Ty::Str,
                                Repr::F64,
                            );
                            let value = b.dict_get(dict.clone(), key.clone(), &Ty::Unknown, Ty::Unknown, Repr::F64);
                            let held = b.narrowed_slot(value, vty, Repr::F64)?;
                            b.dict_set(d.clone(), key, held);
                            Ok(())
                        })?;
                    }
                    self.terminate(Term::Goto(join));
                    self.start(join);
                    return Ok(());
                }
                _ => {}
            }
        }
        match st.inner() {
            Ty::Dict(held) if **held == *vty => {
                let call = self.rt_call(
                    "ts_map_extend",
                    vec![d.clone(), src],
                    Ty::Void,
                    Repr::Int,
                );
                self.emit(StmtKind::Eval(call));
            }
            // A record of another value type hands its values over
            // as this one holds them: a string is not the word an
            // `unknown` holding one is.
            Ty::Dict(held) => {
                let held = (**held).clone();
                self.record_into(d, vty, &src, &held)?;
            }
            // A layout's value spreads the properties it has, at the
            // layout it was made at, in the order it defined them.
            Ty::Shape(si) => {
                let si = *si;
                self.layout_into_record(d, &src, si, vty, span)?;
            }
            // A value with a layout spreads its own enumerable
            // properties in, each read the way `o.k` reads it and
            // stored under its name.
            Ty::Class(_) | Ty::Iface(_) => {
                let inner = st.inner().clone();
                for f in self.a.enumerable_fields(&inner).unwrap_or_default() {
                    let read = if let Ty::Iface(_) = &inner {
                        Some(self.member_value(src.clone(), &inner, &f.name, &f.ty)?)
                    } else {
                        self.named_field_value(&src, &inner, &f.name, span)?
                    };
                    let Some((rv, t, r)) = read else {
                        return err(self.file, span, format!("spreading `{st}` cannot read `{}`", f.name));
                    };
                    let (rv, t, r) = self.convert(rv, t, r, vty, Repr::F64);
                    let v = self.materialise(rv, t, r);
                    let i = self.intern(&f.name);
                    self.dict_set(d.clone(), Operand::Const(Const::Str(i)), v);
                }
            }
            // A union of records and layouts spreads whichever member the
            // tag says the value is, each the way it spreads held alone.
            // An absent member spreads nothing, as `{ ...undefined }` does.
            Ty::Undef | Ty::Null => {}
            Ty::Sum(u)
                if self.a.sums[*u as usize].members.iter().all(|m| {
                    matches!(
                        m,
                        Ty::Dict(_)
                            | Ty::Shape(_)
                            | Ty::Iface(_)
                            | Ty::Class(_)
                            | Ty::Union(_)
                            | Ty::Indexed { .. }
                            | Ty::Undef
                            | Ty::Null
                    )
                }) =>
            {
                let of = st.inner().clone();
                let members = self.a.sums[*u as usize].members.clone();
                let join = self.fresh();
                let tag = self.into_temp(RValue::SumTag(src.clone()), Ty::Num, Repr::Int);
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
                    let read = self.sum_get(&of, &m, src.clone());
                    let held = self.into_temp(read, m.clone(), Repr::F64);
                    self.spread_into_record(d, vty, held, &m, Repr::F64, span)?;
                    self.terminate(Term::Goto(join));
                }
                self.start(default);
                let invalid = self.rt_call("ts_unknown_cast", vec![], Ty::Void, Repr::Int);
                self.emit(StmtKind::Eval(invalid));
                self.terminate(Term::Unreachable);
                self.start(join);
            }
            Ty::Union(u) => {
                let join = self.fresh();
                let tag = self.into_temp(RValue::UnionIndex(src.clone()), Ty::Num, Repr::Int);
                let mut seen: Vec<i64> = Vec::new();
                let mut arms: Vec<(Const, BlockId)> = Vec::new();
                let mut plan: Vec<(BlockId, Ty)> = Vec::new();
                for (_, layout, member) in self.a.union_arms(*u) {
                    let Some(lid) = self.a.layout_id(&layout) else { continue };
                    let lid = i64::from(lid);
                    if seen.contains(&lid) {
                        continue;
                    }
                    seen.push(lid);
                    let m = match member {
                        FieldOwner::Shape(id) => Ty::Shape(id),
                        FieldOwner::Class(name) => Ty::Class(name),
                        _ => continue,
                    };
                    let b = self.fresh();
                    arms.push((Const::Int(lid), b));
                    plan.push((b, m));
                }
                let default = self.fresh();
                self.terminate(Term::Switch { scrutinee: tag, arms, default });
                for (b, m) in plan {
                    self.start(b);
                    let held = self.into_temp(RValue::Use(src.clone()), m.clone(), Repr::F64);
                    self.spread_into_record(d, vty, held, &m, Repr::F64, span)?;
                    self.terminate(Term::Goto(join));
                }
                self.start(default);
                let invalid = self.rt_call("ts_unknown_cast", vec![], Ty::Void, Repr::Int);
                self.emit(StmtKind::Eval(invalid));
                self.terminate(Term::Unreachable);
                self.start(join);
            }
            // A value of no declared properties spreads whatever it
            // turns out to have: a record's entries, and those of an
            // object of some layout the program boxes, written directly
            // into `d` without allocating a throwaway `TsMap`.
            Ty::Unknown | Ty::Any | Ty::Sum(_) if matches!(vty, Ty::Unknown | Ty::Any) => {
                let (rv, t, r) = self.convert(RValue::Use(src), st.clone(), sr, &Ty::Unknown, Repr::F64);
                let value = self.materialise(rv, t, r);
                self.spread_unknown_into(d, &value);
            }
            // Spreading `unknown` / `any` into a typed record (`Record<string, V>`)
            // gathers any runtime entries via `spread_unknown_into` and converts each
            // entry into `V` via `record_into`, skipping null/undefined.
            Ty::Unknown | Ty::Any => {
                let (rv, t, r) = self.convert(RValue::Use(src), st.clone(), sr, &Ty::Unknown, Repr::F64);
                let value = self.materialise(rv, t, r);
                let is_undef = self.into_temp(
                    RValue::Binary(BinOp::Eq, value.clone(), Operand::Const(Const::Undef)),
                    Ty::Bool,
                    Repr::Int,
                );
                let is_null = self.into_temp(
                    RValue::Binary(BinOp::Eq, value.clone(), Operand::Const(Const::Null)),
                    Ty::Bool,
                    Repr::Int,
                );
                let is_nil = self.into_temp(RValue::Binary(BinOp::BitOr, is_undef, is_null), Ty::Bool, Repr::Int);
                let spread_b = self.fresh();
                let done_b = self.fresh();
                self.terminate(Term::If { cond: is_nil, then: done_b, else_: spread_b });
                self.start(spread_b);
                let tmp_ty = Ty::Dict(Arc::new(Ty::Unknown));
                let tmp_rv = self.dict_new(&Ty::Unknown, tmp_ty.clone());
                let tmp = self.into_temp(tmp_rv, tmp_ty, Repr::F64);
                self.spread_unknown_into(&tmp, &value);
                self.record_into(d, vty, &tmp, &Ty::Unknown)?;
                self.terminate(Term::Goto(done_b));
                self.start(done_b);
            }
            _ => {
                return err(
                    self.file,
                    span,
                    format!("spreading `{st}` into a record needs a record"),
                );
            }
        }
        Ok(())
    }

    /// `{ a: 1, b: 2 }` where a record is what is wanted.
    ///
    /// The literal's own layout is never built: the keys go straight into the
    /// table, so a record written out in full costs the same as one filled a
    /// key at a time.
    pub(in crate::build) fn dict_lit(
        &mut self,
        o: &'a ObjectExpression<'a>,
        vty: &Ty,
        ty: Ty,
    ) -> R<(RValue, Ty, Repr)> {
        let rv = self.dict_new(vty, ty.clone());
        let d = self.into_temp(rv, ty.clone(), Repr::F64);
        for p in &o.properties {
            // `{ ...a, b: 1 }`: a spread is every entry of the source written
            // in, and a later property of the same name replaces one a spread
            // put there, which is the order this loop already walks.
            let ObjectPropertyKind::ObjectProperty(prop) = p else {
                let ObjectPropertyKind::SpreadProperty(sp) = p else { continue };
                let (rv, st, sr) = self.expr(&sp.argument)?;
                let src = self.materialise(rv, st.clone(), sr);
                // A source that may be absent spreads nothing then, which
                // is what `{ ...undefined }` does: the copy is skipped over.
                let (skip, join) = if st.is_opt() {
                    let absent = self.is_nullish(src.clone(), &st);
                    let copy = self.fresh();
                    let join = self.fresh();
                    self.terminate(Term::If { cond: absent, then: join, else_: copy });
                    self.start(copy);
                    (true, Some(join))
                } else {
                    (false, None)
                };
                self.spread_into_record(&d, vty, src, &st, sr, sp.span)?;
                if skip {
                    let join = join.expect("join block");
                    self.terminate(Term::Goto(join));
                    self.start(join);
                }
                continue;
            };
            // `{ [Level.Warn]: "W" }`: a record's names are data, so one that
            // is computed is a key like the one `r[k] = v` stores under, read
            // before the value as the source has them.
            let key = if !prop.computed
                && let Some(name) = crate::infer::prop_name(&prop.key)
            {
                DictKey::Str(Operand::Const(Const::Str(self.intern(&name))))
            } else {
                match prop.key.as_expression() {
                    Some(computed) => self.dict_key_of(computed)?,
                    None => return err(self.file, prop.span, "a record's key has to be a name or a value here"),
                }
            };
            let key = self.snapshot_dict_key(key, self.rest_impure(std::iter::once(Some(&prop.value))));
            let (rv, t, r) = self.expr_as(&prop.value, vty, Repr::F64)?;
            let v = self.materialise(rv, t, r);
            self.dict_set_key(d.clone(), key, v, prop.span)?;
        }
        Ok((RValue::Use(d), ty, Repr::F64))
    }
}
