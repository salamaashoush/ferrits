//! `Record<string, T>` and `{ [k: string]: T }`, which are an object to the
//! program and the runtime's hash table underneath.
//!
//! Everything here reads or writes through the same helpers a `Map` does. What
//! differs is the surface: a record is indexed and enumerated the way an
//! object is, and has no `get` for a key called `get` to collide with.

use super::super::*;
use super::collection::MapKey;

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

    /// One spread source's properties into the record `d` holding `vty`s,
    /// as `{ ...source }` copies them.
    fn spread_into_record(&mut self, d: &Operand, vty: &Ty, src: Operand, st: &Ty, sr: Repr, span: Span) -> R<()> {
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
                    matches!(m, Ty::Dict(_) | Ty::Shape(_) | Ty::Iface(_) | Ty::Class(_) | Ty::Undef | Ty::Null)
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
            // A value of no declared properties spreads whatever it
            // turns out to have: a record's entries, and those of an
            // object of some layout the program boxes, written directly
            // into `d` without allocating a throwaway `TsMap`.
            Ty::Unknown | Ty::Sum(_) if matches!(vty, Ty::Unknown | Ty::Any) => {
                let (rv, t, r) = self.convert(RValue::Use(src), st.clone(), sr, &Ty::Unknown, Repr::F64);
                let value = self.materialise(rv, t, r);
                self.spread_unknown_into(d, &value);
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
            let key = match crate::infer::prop_name(&prop.key) {
                Some(name) => Operand::Const(Const::Str(self.intern(&name))),
                None => match prop.key.as_expression() {
                    Some(computed) => self.record_key(computed)?,
                    None => return err(self.file, prop.span, "a record's key has to be a name or a value here"),
                },
            };
            let (rv, t, r) = self.expr_as(&prop.value, vty, Repr::F64)?;
            let v = self.materialise(rv, t, r);
            self.dict_set(d.clone(), key, v);
        }
        Ok((RValue::Use(d), ty, Repr::F64))
    }
}
