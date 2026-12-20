//! Assignment: where a target lives, and what a compound operator reads before
//! it writes.

use super::*;

impl<'a> Builder<'a> {
    /// Resolve an assignment target to the place it writes and the type that
    /// place holds.
    /// The place a `o.p` names, for an assignment and for `delete`.
    ///
    /// Both need the same field lookup and the same errors, and having it
    /// twice is how the two would come to disagree about which properties
    /// exist.
    pub(in crate::build) fn member_place(&mut self, m: &'a StaticMemberExpression<'a>) -> R<(Place, Ty, Repr)> {
        if let Some(place) = self.named_member_place(m)? {
            return Ok(place);
        }
        let (orv, ot, or_) = self.expr(&m.object)?;
        let o = self.materialise(orv, ot.clone(), or_);
        let Some(base_local) = o.local() else {
            return err(self.file, m.span, "this assignment target is not supported yet in the MIR builder");
        };
        let place = self.field_place(base_local, &ot, m.property.name.as_str(), m.span)?;
        let this = matches!(m.object, Expression::ThisExpression(_));
        self.publish_guard_field(o, &ot, m.property.name.as_str(), this);
        Ok(place)
    }

    /// A store into a field of a type the program publishes, which may be a
    /// published object and so an immutable one: the guard throws node's
    /// frozen-object `TypeError` before the store. A constructor's own `this`
    /// is the object being built, which nothing has published yet.
    pub(in crate::build) fn publish_guard_field(&mut self, object: Operand, ot: &Ty, prop: &str, this: bool) {
        if !self.a.publish_guarded(ot) || (this && self.body.name.ends_with(".ctor")) {
            return;
        }
        let what = match ot.inner() {
            Ty::Class(c) => format!("#<{}>", self.class_js_name(c)),
            _ => "#<Object>".to_string(),
        };
        let message = self.intern(&format!("Cannot assign to read only property '{prop}' of object '{what}'"));
        let rv = self.call_with(
            Callee::Runtime("ts_publish_guard"),
            vec![object, Operand::Const(Const::Str(message))],
            Ty::Void,
            Repr::Int,
        );
        self.emit(StmtKind::Eval(rv));
        self.used_rt.insert("ts_publish_guard");
    }

    /// The same for a published array's element, an index the message names.
    pub(in crate::build) fn publish_guard_index(&mut self, array: Operand, ot: &Ty, index: Operand, index_ty: &Ty, index_repr: Repr) {
        if !self.a.publish_guarded(ot) {
            return;
        }
        let (rv, t, r) = self.convert(RValue::Use(index), index_ty.clone(), index_repr, &Ty::Num, Repr::F64);
        let index = self.materialise(rv, t, r);
        let rv = self.call_with(Callee::Runtime("ts_publish_guard_index"), vec![array, index], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(rv));
        self.used_rt.insert("ts_publish_guard_index");
    }

    /// A store into an array of `elem` that may be an array of one of its
    /// subclasses, which `Analysis::covariant` records: the value has to be an
    /// instance of the class the array was made for, read off the array's own
    /// element operations. A value whose static class is already below that
    /// class needs no test, so most stores emit nothing.
    pub(in crate::build) fn covariant_guard(&mut self, array: &Operand, elem: &Ty, value: &Operand, written: Option<&Ty>) {
        let Ty::Class(base) = elem else { return };
        for sub in self.a.covariant_sources(base) {
            if let Some(Ty::Class(w)) = written.map(Ty::inner)
                && self.a.descends(w, &sub)
            {
                continue;
            }
            let ops = Operand::Const(Const::ElemOps(Ty::Class(sub.clone())));
            let holds = self.call_with(Callee::Runtime("ts_array_made_for"), vec![array.clone(), ops], Ty::Bool, Repr::Int);
            self.used_rt.insert("ts_array_made_for");
            let holds = self.into_temp(holds, Ty::Bool, Repr::Int);
            let (check, next, bad) = (self.fresh(), self.fresh(), self.fresh());
            self.terminate(Term::If { cond: holds, then: check, else_: next });
            self.start(check);
            let fits = self.into_temp(
                RValue::IsInstance { value: value.clone(), base: base.clone(), class: sub.clone() },
                Ty::Bool,
                Repr::Int,
            );
            self.terminate(Term::If { cond: fits, then: next, else_: bad });
            self.start(bad);
            let message = self.intern(&format!(
                "a `{}` stored into an array made as `{}[]` and held as `{}[]`: its elements are read \
                 at `{}`'s layout, which this value does not have",
                self.class_js_name(base),
                self.class_js_name(&sub),
                self.class_js_name(base),
                self.class_js_name(&sub),
            ));
            let call = self.call_with(
                Callee::Runtime("ts_covariant_refuse"),
                vec![Operand::Const(Const::Str(message))],
                Ty::Void,
                Repr::Int,
            );
            self.used_rt.insert("ts_covariant_refuse");
            self.emit(StmtKind::Eval(call));
            self.terminate(Term::Unreachable);
            self.start(next);
        }
    }

    /// The place a member is at where its object is a name rather than a
    /// value: a declared global's slot or a class's static. Nothing is
    /// evaluated for either.
    pub(in crate::build) fn named_member_place(&mut self, m: &'a StaticMemberExpression<'a>) -> R<Option<(Place, Ty, Repr)>> {
            let prop = m.property.name.as_str().to_string();
            // `globalThis.x` is the slot the declaration reserved, and the
            // same slot the bare name reads: a store through either goes
            // through the ordinary machinery, releases what was there and
            // counts what replaces it.
            if let Some(g) = self.ext_global_slot(&m.object, &prop) {
                return Ok(Some((Place::Global(g.slot), g.ty, g.repr)));
            }
            if let Some((class, exact)) = self.statics_class(&m.object)
                && (exact || self.a.static_target(&class, &prop, true).is_some())
            {
                if !self.static_is_place(&class, &prop, exact) {
                    return err(
                        self.file,
                        m.span,
                        match self.a.static_target(&class, &prop, true) {
                            Some(_) => format!(
                                "the static `{prop}` is declared again by a class below `{class}`, so this \
                                 target is not one place: this operator on it is not built through a class \
                                 value yet"
                            ),
                            None => format!("`{class}` has no static `{prop}`"),
                        },
                    );
                }
                if let Some(of) = self.statics_of(&m.object)?
                    && let Some(place) = self.static_place(&of, &prop, m.span)?
                {
                    return Ok(Some(place));
                }
                return err(self.file, m.span, format!("`{class}` has no static `{prop}`"));
            }
            Ok(None)
    }

    /// The place a named field of a layout is at: `o.k = v` and `o[k] = v`
    /// with `k` known both store there.
    pub(in crate::build) fn field_place(&self, base: crate::mir::LocalId, ot: &Ty, prop: &str, span: Span) -> R<(Place, Ty, Repr)> {
        match ot.inner() {
            Ty::Shape(idx) => {
                let Some(shape) = self.a.shapes.get(*idx as usize).cloned() else {
                    return err(self.file, span, "unknown object layout");
                };
                let Some(index) = shape.fields.iter().position(|f| f.name == prop) else {
                    return err(self.file, span, format!("this object has no field `{prop}`"));
                };
                let f = shape.fields[index].clone();
                Ok((Place::Field { base, index: index as u32, owner: FieldOwner::Shape(*idx) }, f.ty, f.repr))
            }
            Ty::Class(name) => {
                let Some(info) = self.a.classes.get(name) else {
                    return err(self.file, span, format!("unknown class `{name}`"));
                };
                // A method written over on the instance lands in the slot
                // its class keeps for that, ahead of the prototype's.
                let Some(index) = info.fields.iter().position(|f| f.name == prop).or_else(|| info.own_slot(prop).map(|(i, _)| i)) else {
                    return err(self.file, span, format!("`{name}` has no field `{prop}`"));
                };
                let f = info.fields[index].clone();
                Ok((Place::Field { base, index: index as u32, owner: FieldOwner::Class(name.clone()) }, f.ty, f.repr))
            }
            other => err(
                self.file,
                span,
                format!("assigning to a field of {other} is not supported yet in the MIR builder"),
            ),
        }
    }

    /// The three things a store into a typed array needs: the payload's local,
    /// the index, and whether that index is inside the array.
    ///
    /// A typed array is fixed length, so a store outside it is dropped: it
    /// neither grows the array the way `Array` does nor traps the way a checked
    /// read does.
    /// The base, the index, and the test that says the store lands inside the
    /// view, or `None` for that test where `infer.rs` has already proved it.
    ///
    /// A typed array's store is a branch rather than a trap, JavaScript
    /// dropping one outside the view, and a branch out of a loop body is on its
    /// own enough to stop the vectoriser. `bce.rs` proves the index in range
    /// for the shape every numeric kernel has, and there is nothing left to
    /// test when it does.
    fn typed_index_parts(
        &mut self,
        m: &'a ComputedMemberExpression<'a>,
    ) -> R<(crate::mir::LocalId, Operand, Option<Operand>)> {
        let (orv, ot, or_) = self.expr(&m.object)?;
        let o = self.materialise(orv, ot, or_);
        let (irv, it, ir) = self.expr(&m.expression)?;
        let num = it.is_num();
        let idx = self.materialise(irv, it, ir);
        // Before the truncation: `b[1.5] = 5` names no element, and a store
        // through an index that names none is a silent no-op in JavaScript
        // exactly as a store past the end is.
        let whole = (ir == Repr::F64 && num).then(|| idx.clone());
        let idx = self.to_int(idx);
        let Some(base) = o.local() else {
            return err(
                self.file,
                m.span,
                "this assignment target is not supported yet in the MIR builder",
            );
        };
        if self.proved_in_range(m.node_id()) {
            return Ok((base, idx, None));
        }
        let len = self.into_temp(RValue::Len(o), Ty::Num, Repr::Int);
        let nonneg = self.into_temp(
            RValue::Binary(BinOp::Ge, idx.clone(), Operand::Const(Const::Int(0))),
            Ty::Bool,
            Repr::Int,
        );
        let below =
            self.into_temp(RValue::Binary(BinOp::Lt, idx.clone(), len), Ty::Bool, Repr::Int);
        let mut in_range = self.into_temp(
            RValue::Binary(BinOp::BitAnd, nonneg, below),
            Ty::Bool,
            Repr::Int,
        );
        if let Some(w) = whole {
            let ok = self.integral(w, Repr::F64);
            in_range =
                self.into_temp(RValue::Binary(BinOp::BitAnd, in_range, ok), Ty::Bool, Repr::Int);
        }
        Ok((base, idx, Some(in_range)))
    }

    /// Read an element, operate on it, store it back: `b[i] += x` and `b[i]++`
    /// are the same three steps and differ only in what the right hand side is
    /// and which of the two values the expression answers.
    ///
    /// The read is what makes this more than a store. Outside the array it is
    /// `undefined`, so the arithmetic is on a NaN and the answer is one, which
    /// is what node prints for `b[9] += 1`. The whole thing runs in doubles for
    /// that reason and narrows only on the branch that stores.
    ///
    /// `rhs` of `None` is the constant one, which is what `++` and `--` add.
    /// `want_old` is the postfix form, which answers the value from before.
    pub(in crate::build) fn typed_index_rmw(
        &mut self,
        m: &'a ComputedMemberExpression<'a>,
        prim: crate::ty::Prim,
        bin: Option<BinOp>,
        rhs: Option<&'a Expression<'a>>,
        want_old: bool,
    ) -> R<(RValue, Ty, Repr)> {
        let (base, idx, in_range) = self.typed_index_parts(m)?;
        let old = self.temp(Ty::Num, Repr::F64);
        let load = |b: &mut Self, idx: &Operand| {
            let rv = RValue::Load(Place::Index { base, index: Box::new(idx.clone()) });
            let (widened, _, _) = b.convert(rv, Ty::Num, prim.repr(), &Ty::Num, Repr::F64);
            b.emit(StmtKind::Assign(Place::Local(old), widened));
        };
        match &in_range {
            None => load(self, &idx),
            Some(cond) => {
                let have = self.fresh();
                let missing = self.fresh();
                let read = self.fresh();
                self.terminate(Term::If { cond: cond.clone(), then: have, else_: missing });

                self.start(have);
                load(self, &idx);
                self.terminate(Term::Goto(read));

                self.start(missing);
                self.emit(StmtKind::Assign(
                    Place::Local(old),
                    RValue::Use(Operand::Const(Const::F64(f64::NAN.to_bits()))),
                ));
                self.terminate(Term::Goto(read));

                self.start(read);
            }
        }
        // JavaScript reads the element before it evaluates the right hand
        // side, so this is where the right hand side goes.
        let rhs = match rhs {
            Some(e) => {
                let (rrv, rt, rr) = self.expr_as(e, &Ty::Num, Repr::F64)?;
                self.materialise(rrv, rt, rr)
            }
            None => Operand::Const(Const::F64(1.0f64.to_bits())),
        };
        let current = Operand::Copy(Place::Local(old));
        // `None` is `**`, which is a call rather than an instruction.
        let res = match bin {
            None => {
                let rv = RValue::Call { func: Callee::Intrinsic("llvm.pow.f64".into(), "double"), args: vec![current, rhs] };
                self.into_temp(rv, Ty::Num, Repr::F64)
            }
            Some(bin) if is_bitwise(bin) => {
                let (rv, t, r) =
                    self.bitwise(bin, (current, Ty::Num, Repr::F64), (rhs, Ty::Num, Repr::F64), Ty::Num, Repr::Int);
                let (rv, t, r) = self.convert(rv, t, r, &Ty::Num, Repr::F64);
                self.materialise(rv, t, r)
            }
            Some(bin) => self.into_temp(RValue::Binary(bin, current, rhs), Ty::Num, Repr::F64),
        };
        let stored = self.to_elem(prim, res.clone());
        let place = Place::Index { base, index: Box::new(idx) };
        match in_range {
            None => self.emit(StmtKind::Assign(place, RValue::Use(stored))),
            Some(cond) => {
                let store = self.fresh();
                let join = self.fresh();
                self.terminate(Term::If { cond, then: store, else_: join });
                self.start(store);
                self.emit(StmtKind::Assign(place, RValue::Use(stored)));
                self.terminate(Term::Goto(join));
                self.start(join);
            }
        }
        let answer = if want_old { Operand::Copy(Place::Local(old)) } else { res };
        Ok((RValue::Use(answer), Ty::Num, Repr::F64))
    }

    /// Compound read-modify-write (`+=`, `-=`, `++`, `--`, etc.) on an indexed
    /// element of a union of numeric typed arrays (e.g. `Uint8ClampedArray | Float16Array`).
    pub(in crate::build) fn typed_union_index_rmw(
        &mut self,
        m: &'a ComputedMemberExpression<'a>,
        sum_id: u32,
        bin: Option<BinOp>,
        rhs: Option<&'a Expression<'a>>,
        want_old: bool,
    ) -> R<(RValue, Ty, Repr)> {
        let of = Ty::Sum(sum_id);
        let members = self.a.sums[sum_id as usize].members.clone();
        let (orv, ot, or_) = self.expr(&m.object)?;
        let o = self.materialise(orv, ot, or_);
        let (irv, it, ir) = self.expr(&m.expression)?;
        let num = it.is_num();
        let raw_idx = self.materialise(irv, it, ir);
        let whole = (ir == Repr::F64 && num).then(|| raw_idx.clone());
        let idx = self.to_int(raw_idx);

        // Read the current element (or NaN if out of range) before evaluating `rhs`.
        let old = self.temp(Ty::Num, Repr::F64);
        let read_join = self.fresh();
        let tag = self.into_temp(RValue::SumTag(o.clone()), Ty::Num, Repr::Int);
        let mut read_arms: Vec<(Const, BlockId)> = Vec::new();
        let mut read_plan: Vec<(BlockId, Ty, Option<crate::ty::Prim>)> = Vec::new();
        for member in &members {
            let prim = match member {
                Ty::TypedArray(p) => Some(*p),
                Ty::Array(_) => None,
                _ => continue,
            };
            let Some((_, t)) = self.a.slot_of(&of, member) else { continue };
            let b = self.fresh();
            read_arms.push((Const::Int(i64::from(t)), b));
            read_plan.push((b, member.clone(), prim));
        }
        let read_default = self.fresh();
        self.terminate(Term::Switch { scrutinee: tag.clone(), arms: read_arms, default: read_default });
        for (b, member, prim) in read_plan {
            self.start(b);
            let arr_elem = match &member {
                Ty::Array(e) => Some((**e).clone()),
                _ => None,
            };
            let held = self.into_temp(self.sum_get(&of, &member, o.clone()), member, Repr::F64);
            let base = held.local().expect("`into_temp` answers a local");
            let len = self.into_temp(RValue::Len(held), Ty::Num, Repr::Int);
            let nonneg = self.into_temp(
                RValue::Binary(BinOp::Ge, idx.clone(), Operand::Const(Const::Int(0))),
                Ty::Bool,
                Repr::Int,
            );
            let below = self.into_temp(RValue::Binary(BinOp::Lt, idx.clone(), len), Ty::Bool, Repr::Int);
            let mut in_range = self.into_temp(RValue::Binary(BinOp::BitAnd, nonneg, below), Ty::Bool, Repr::Int);
            if let Some(w) = whole.clone() {
                let ok = self.integral(w, Repr::F64);
                in_range = self.into_temp(RValue::Binary(BinOp::BitAnd, in_range, ok), Ty::Bool, Repr::Int);
            }
            let have = self.fresh();
            let missing = self.fresh();
            self.terminate(Term::If { cond: in_range, then: have, else_: missing });
            self.start(have);
            let rv = RValue::Load(Place::Index { base, index: Box::new(idx.clone()) });
            let src_r = match prim {
                Some(p) => p.repr(),
                None => self.elem_r(&arr_elem.expect("array arm")),
            };
            let (widened, _, _) = self.convert(rv, Ty::Num, src_r, &Ty::Num, Repr::F64);
            self.emit(StmtKind::Assign(Place::Local(old), widened));
            self.terminate(Term::Goto(read_join));
            self.start(missing);
            self.emit(StmtKind::Assign(
                Place::Local(old),
                RValue::Use(Operand::Const(Const::F64(f64::NAN.to_bits()))),
            ));
            self.terminate(Term::Goto(read_join));
        }
        self.start(read_default);
        let invalid = self.rt_call("ts_unknown_cast", vec![], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(invalid));
        self.terminate(Term::Unreachable);
        self.start(read_join);

        let rhs = match rhs {
            Some(e) => {
                let (rrv, rt, rr) = self.expr_as(e, &Ty::Num, Repr::F64)?;
                self.materialise(rrv, rt, rr)
            }
            None => Operand::Const(Const::F64(1.0f64.to_bits())),
        };
        let current = Operand::Copy(Place::Local(old));
        let res = match bin {
            None => {
                let rv = RValue::Call { func: Callee::Intrinsic("llvm.pow.f64".into(), "double"), args: vec![current, rhs] };
                self.into_temp(rv, Ty::Num, Repr::F64)
            }
            Some(bin) if is_bitwise(bin) => {
                let (rv, t, r) =
                    self.bitwise(bin, (current, Ty::Num, Repr::F64), (rhs, Ty::Num, Repr::F64), Ty::Num, Repr::Int);
                let (rv, t, r) = self.convert(rv, t, r, &Ty::Num, Repr::F64);
                self.materialise(rv, t, r)
            }
            Some(bin) => self.into_temp(RValue::Binary(bin, current, rhs), Ty::Num, Repr::F64),
        };

        // Store back into the active typed array if in bounds.
        let store_join = self.fresh();
        let mut store_arms: Vec<(Const, BlockId)> = Vec::new();
        let mut store_plan: Vec<(BlockId, Ty, Option<crate::ty::Prim>)> = Vec::new();
        for member in &members {
            let prim = match member {
                Ty::TypedArray(p) => Some(*p),
                Ty::Array(_) => None,
                _ => continue,
            };
            let Some((_, t)) = self.a.slot_of(&of, member) else { continue };
            let b = self.fresh();
            store_arms.push((Const::Int(i64::from(t)), b));
            store_plan.push((b, member.clone(), prim));
        }
        let store_default = self.fresh();
        self.terminate(Term::Switch { scrutinee: tag, arms: store_arms, default: store_default });
        for (b, member, prim) in store_plan {
            self.start(b);
            let arr_elem = match &member {
                Ty::Array(e) => Some((**e).clone()),
                _ => None,
            };
            let held = self.into_temp(self.sum_get(&of, &member, o.clone()), member, Repr::F64);
            let base = held.local().expect("`into_temp` answers a local");
            let len = self.into_temp(RValue::Len(held), Ty::Num, Repr::Int);
            let nonneg = self.into_temp(
                RValue::Binary(BinOp::Ge, idx.clone(), Operand::Const(Const::Int(0))),
                Ty::Bool,
                Repr::Int,
            );
            let below = self.into_temp(RValue::Binary(BinOp::Lt, idx.clone(), len), Ty::Bool, Repr::Int);
            let mut in_range = self.into_temp(RValue::Binary(BinOp::BitAnd, nonneg, below), Ty::Bool, Repr::Int);
            if let Some(w) = whole.clone() {
                let ok = self.integral(w, Repr::F64);
                in_range = self.into_temp(RValue::Binary(BinOp::BitAnd, in_range, ok), Ty::Bool, Repr::Int);
            }
            let do_store = self.fresh();
            self.terminate(Term::If { cond: in_range, then: do_store, else_: store_join });
            self.start(do_store);
            let stored = match prim {
                Some(p) => RValue::Use(self.to_elem(p, res.clone())),
                None => {
                    let et = arr_elem.expect("array arm");
                    let er = self.elem_r(&et);
                    self.convert(RValue::Use(res.clone()), Ty::Num, Repr::F64, &et, er).0
                }
            };
            self.emit(StmtKind::Assign(Place::Index { base, index: Box::new(idx.clone()) }, stored));
            self.terminate(Term::Goto(store_join));
        }
        self.start(store_default);
        let invalid = self.rt_call("ts_unknown_cast", vec![], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(invalid));
        self.terminate(Term::Unreachable);
        self.start(store_join);

        let answer = if want_old { Operand::Copy(Place::Local(old)) } else { res };
        Ok((RValue::Use(answer), Ty::Num, Repr::F64))
    }

    /// `&&=`, `||=` and `??=` into a typed array. An element that is there is
    /// a number, never nullish, so `??=` leaves it; past the end the read is
    /// `undefined`, and the store the right side would make is dropped the way
    /// every store outside a view is.
    fn typed_index_logical(
        &mut self,
        a: &'a AssignmentExpression<'a>,
        m: &'a ComputedMemberExpression<'a>,
        prim: crate::ty::Prim,
        (want, wr): (Ty, Repr),
    ) -> R<(RValue, Ty, Repr)> {
        let (base, idx, in_range) = self.typed_index_parts(m)?;
        let out = self.temp(want.clone(), wr);
        let join = self.fresh();
        let there = self.fresh();
        match in_range {
            Some(cond) => {
                let missing = self.fresh();
                self.terminate(Term::If { cond, then: there, else_: missing });
                self.start(missing);
                if a.operator == AssignmentOperator::LogicalAnd {
                    let (rv, _, _) = self.convert(RValue::Use(Operand::Const(Const::Undef)), Ty::Undef, Repr::F64, &want, wr);
                    self.emit(StmtKind::Assign(Place::Local(out), rv));
                } else {
                    let (vrv, vt, vr) = self.expr_as(&a.right, &Ty::Num, Repr::F64)?;
                    let (rv, _, _) = self.convert(vrv, vt, vr, &want, wr);
                    self.emit(StmtKind::Assign(Place::Local(out), rv));
                }
                self.terminate(Term::Goto(join));
            }
            None => self.terminate(Term::Goto(there)),
        }
        self.start(there);
        let place = Place::Index { base, index: Box::new(idx) };
        let (loaded, _, _) = self.convert(RValue::Load(place.clone()), Ty::Num, prim.repr(), &Ty::Num, Repr::F64);
        let old = self.into_temp(loaded, Ty::Num, Repr::F64);
        let (rv, _, _) = self.convert(RValue::Use(old.clone()), Ty::Num, Repr::F64, &want, wr);
        self.emit(StmtKind::Assign(Place::Local(out), rv));
        if a.operator != AssignmentOperator::LogicalNullish {
            let truthy = self.truthy(old, &Ty::Num);
            let store = self.fresh();
            let (on_true, on_false) =
                if a.operator == AssignmentOperator::LogicalOr { (join, store) } else { (store, join) };
            self.terminate(Term::If { cond: truthy, then: on_true, else_: on_false });
            self.start(store);
            let (vrv, vt, vr) = self.expr_as(&a.right, &Ty::Num, Repr::F64)?;
            let value = self.materialise(vrv, vt.clone(), vr);
            let stored = self.to_elem(prim, value.clone());
            self.emit(StmtKind::Assign(place, RValue::Use(stored)));
            let (rv, _, _) = self.convert(RValue::Use(value), vt, vr, &want, wr);
            self.emit(StmtKind::Assign(Place::Local(out), rv));
        }
        self.terminate(Term::Goto(join));
        self.start(join);
        Ok((RValue::Use(Operand::Copy(Place::Local(out))), want, wr))
    }

    /// `this.#n` as a place, for every operator that writes one.
    ///
    /// Shared by plain assignment, the compound operators and `++`/`--`: they
    /// used to be three walks and only two of them knew about a private field,
    /// so `this.#n += 1` compiled and `this.#n++` did not.
    pub(in crate::build) fn private_place(
        &mut self,
        p: &'a PrivateFieldExpression<'a>,
    ) -> R<(Place, Ty, Repr)> {
        let prop = format!("#{}", p.field.name);
        if let Some(of) = self.private_statics_of(&p.object, &prop, p.span)? {
            return match self.static_place(&of, &prop, p.span)? {
                Some(place) => Ok(place),
                None => err(self.file, p.span, format!("`{}` has no static `{prop}`", of.class())),
            };
        }
        let (orv, ot, or_) = self.expr(&p.object)?;
        let o = self.materialise(orv, ot.clone(), or_);
        let Some(base_local) = o.local() else {
            return err(self.file, p.span, "this assignment target is not supported yet in the MIR builder");
        };
        let Ty::Class(cname) = ot.inner().clone() else {
            return err(self.file, p.span, format!("`{ot}` has no field `{prop}`"));
        };
        let Some(ci) = self.a.classes.get(&cname) else {
            return err(self.file, p.span, format!("unknown class `{cname}`"));
        };
        let Some((index, f)) = ci.field(&prop) else {
            return err(self.file, p.span, format!("`{cname}` has no field `{prop}`"));
        };
        let (fty, frepr) = (f.ty.clone(), f.repr);
        Ok((
            Place::Field { base: base_local, index: index as u32, owner: FieldOwner::Class(cname) },
            fty,
            frepr,
        ))
    }

    /// `a[i]` as a place. `node` is the target's own node, which is what
    /// `unchecked` was recorded against.
    pub(in crate::build) fn index_place(
        &mut self,
        m: &'a ComputedMemberExpression<'a>,
        node: oxc_syntax::node::NodeId,
    ) -> R<(Place, Ty, Repr)> {
        self.index_place_growing(m, node, true)
    }

    /// The same, where growing the array is the caller's to do. A store that
    /// reads what is there first has to read it before the array is grown:
    /// past the end there is nothing, which is `undefined`, and once grown
    /// there is a zero, which is a number.
    fn index_place_growing(
        &mut self,
        m: &'a ComputedMemberExpression<'a>,
        node: oxc_syntax::node::NodeId,
        grow: bool,
    ) -> R<(Place, Ty, Repr)> {
        let (orv, ot, or_) = self.expr(&m.object)?;
        let o = self.materialise(orv, ot.clone(), or_);
        let Some(base_local) = o.local() else {
            return err(self.file, m.span, "this assignment target is not supported yet in the MIR builder");
        };
        // `o[k] = v` where the key is known: the same field `o.k = v` stores
        // into, with no lookup at run time, and the key is the one the
        // checker recorded off the index's syntax or type.
        if matches!(ot.inner(), Ty::Shape(_) | Ty::Class(_))
            && let Some(name) = self.evaluated_index_key(&m.expression)?
        {
            let place = self.field_place(base_local, &ot, &name, m.span)?;
            self.publish_guard_field(o, &ot, &name, false);
            return Ok(place);
        }
        let (irv, it, ir) = self.expr(&m.expression)?;
        let irv = if matches!(ot.inner(), Ty::Array(_)) && self.a.publish_guarded(&ot) {
            let index = self.materialise(irv, it.clone(), ir);
            self.publish_guard_index(o.clone(), &ot, index.clone(), &it, ir);
            RValue::Use(index)
        } else {
            irv
        };
        let num = it.is_num();
        let idx = self.materialise(irv, it, ir);
        match ot.inner() {
            Ty::Tuple(parts) => {
                let Expression::NumericLiteral(n) = m.expression.without_parentheses() else {
                    return err(self.file, m.span, "a tuple index must be a literal in range");
                };
                let index = n.value as usize;
                let Some(ty) = parts.get(index) else {
                    return err(self.file, m.span, "a tuple index must be a literal in range");
                };
                let shape = self.a.tuple_shape[parts.as_slice()];
                Ok((Place::Field { base: base_local, index: index as u32,
                    owner: FieldOwner::Tuple(shape) }, ty.clone(), Repr::F64))
            }
            Ty::Array(elem) => {
                let e = (**elem).clone();
                let repr = self.elem_r(&e);
                // `a[1.5] = v` puts a property named "1.5" on the array in
                // JavaScript and leaves every element where it was. There are
                // no string-keyed properties on an array here, so what node
                // does cannot be reproduced and this stops rather than writing
                // element 1, which is what the truncation below would do. A
                // typed array is the other answer and it is node's too: a
                // store through a non-index is discarded there, which is the
                // no-op `typed_index_parts` already emits.
                if ir == Repr::F64 && num {
                    let ok = self.integral(idx.clone(), Repr::F64);
                    let fine = self.fresh();
                    let bad = self.fresh();
                    self.terminate(Term::If { cond: ok, then: fine, else_: bad });
                    self.start(bad);
                    let rv =
                        self.rt_call("ts_frac_index", vec![idx.clone()], Ty::Void, Repr::Int);
                    self.emit(StmtKind::Eval(rv));
                    self.terminate(Term::Unreachable);
                    self.start(fine);
                }
                let idx = self.to_int(idx);
                // A store past the end grows the array, and growing it moves
                // the payload, so the call has to stay inside the loop and
                // every element pointer has to be reloaded after it. Where
                // `infer.rs` already proved the index inside the array, or the
                // loop was split on a test that says this array is long
                // enough, there is nothing to grow.
                let named = match &m.object {
                    Expression::Identifier(id) => self.sym_of_ref(id),
                    _ => None,
                };
                let guarded = named.is_some_and(|sy| self.no_grow.contains(&sy));
                if grow && !guarded && !self.a.unchecked.contains(&node) {
                    self.ensure_capacity(o, idx.clone());
                }
                Ok((Place::Index { base: base_local, index: Box::new(idx) }, e, repr))
            }
            other => err(
                self.file,
                m.span,
                format!("assigning into {other} is not supported yet in the MIR builder"),
            ),
        }
    }

    /// A store into a container, with the value in a shape the counting pass
    /// can name.
    ///
    /// `rc::stored_operand` reads an operand, or a load from a *local*, and
    /// nothing else: those are the two it can write a retain against. A load
    /// from another slot is neither, so `p.a = p.b` stored the value with no
    /// retain and left the two fields holding one reference between them. The
    /// first release freed it and the second read it back.
    ///
    /// Through a temporary the shape is the one every other path already has:
    /// the borrowed load into a local takes a reference, and the local's last
    /// read hands it to the field, so the pair cancels and the emitted code is
    /// the same store it always was.
    pub(in crate::build) fn store_into(&mut self, place: &Place, rv: RValue, ty: &Ty, repr: Repr) {
        if let Place::Index { base, index } = place
            && self.widened_array(*base)
        {
            let value = self.materialise(rv, ty.clone(), repr);
            let array = Operand::Copy(Place::Local(*base));
            let store = self.rt_call("ts_array_store_unknown", vec![array, (**index).clone(), value], Ty::Void, Repr::Int);
            self.emit(StmtKind::Eval(store));
            return;
        }
        let rv = match (place, &rv) {
            (Place::Local(_), _) => rv,
            (_, RValue::Load(Place::Local(_))) => rv,
            (_, RValue::Load(_)) if crate::own::table::runtime_counts(ty) => {
                let t = self.into_temp(rv, ty.clone(), repr);
                RValue::Use(t)
            }
            _ => rv,
        };
        self.emit(StmtKind::Assign(place.clone(), rv));
    }

    /// One target of a destructuring assignment given the part of the source
    /// its pattern names: a pattern takes the parts of that, and anything else
    /// is the place an ordinary assignment stores into.
    fn assign_pattern(&mut self, t: &'a AssignmentTarget<'a>, src: Operand, src_ty: &Ty, src_repr: Repr) -> R<()> {
        match t {
            AssignmentTarget::ArrayAssignmentTarget(p) => {
                if matches!(src_ty.inner(), Ty::Str | Ty::StrLit(_) | Ty::StrSet(_)) {
                    let arr_ty = Ty::Array(std::sync::Arc::new(Ty::Str));
                    let chars = self.rt_call("ts_str_chars", vec![src], arr_ty.clone(), Repr::F64);
                    let chars = self.into_temp(chars, arr_ty.clone(), Repr::F64);
                    return self.assign_pattern(t, chars, &arr_ty, Repr::F64);
                }
                for (i, el) in p.elements.iter().enumerate() {
                    let Some(el) = el else { continue };
                    let (rv, ety, er) = self.element_of(src.clone(), src_ty, i, p.span)?;
                    let part = self.materialise(rv, ety.clone(), er);
                    self.assign_default(el, part, &ety, er)?;
                }
                let Some(rest) = &p.rest else { return Ok(()) };
                if let Ty::Tuple(items) = src_ty.inner().clone() {
                    let at = p.elements.len().min(items.len());
                    let parts = items.slice(at..items.len());
                    let Some(&shape) = self.a.tuple_shape.get(parts.as_slice()) else {
                        return err(self.file, rest.span, "unknown tuple layout for a rest target");
                    };
                    let mut fields = Vec::new();
                    for k in 0..parts.len() {
                        let (rv, ety, er) = self.element_of(src.clone(), src_ty, at + k, p.span)?;
                        fields.push(self.materialise(rv, ety, er));
                    }
                    let length = self.tuple_length(&src, &items);
                    let length = self.bounded_tail_length(length, at, parts.len());
                    let tail = Ty::Tuple(parts);
                    let value = self.into_temp(RValue::Tuple { shape, items: fields, length, on_stack: false }, tail.clone(), Repr::F64);
                    return self.assign_pattern(&rest.target, value, &tail, Repr::F64);
                }
                let Ty::Array(elem) = src_ty.inner().clone() else {
                    return err(self.file, rest.span, format!("a rest element of `{src_ty}` is not supported"));
                };
                let from = Operand::Const(Const::F64((p.elements.len() as f64).to_bits()));
                let tail = Ty::Array(elem);
                let rv = self.rt_call(
                    "ts_array_slice",
                    vec![src, from, Operand::Const(Const::F64(0f64.to_bits())), Operand::Const(Const::Bool(false))],
                    tail.clone(),
                    Repr::F64,
                );
                let value = self.into_temp(rv, tail.clone(), Repr::F64);
                self.assign_pattern(&rest.target, value, &tail, Repr::F64)
            }
            AssignmentTarget::ObjectAssignmentTarget(p) => {
                let mut named = Vec::new();
                for prop in &p.properties {
                    match prop {
                        AssignmentTargetProperty::AssignmentTargetPropertyIdentifier(pi) => {
                            let name = pi.binding.name.as_str();
                            named.push(name.to_string());
                            let (rv, fty, fr) = self.assigned_member(src.clone(), src_ty, name, Some(&pi.binding), pi.init.is_some(), pi.span)?;
                            let part = self.materialise(rv, fty.clone(), fr);
                            let (part, fty, fr) = match &pi.init {
                                Some(init) => self.defaulted(part, &fty, fr, init)?,
                                None => (part, fty, fr),
                            };
                            let (place, ty, repr) = self.ident_place(&pi.binding)?;
                            let (rv, _, _) = self.convert(RValue::Use(part), fty, fr, &ty, repr);
                            self.store_into(&place, rv, &ty, repr);
                        }
                        AssignmentTargetProperty::AssignmentTargetPropertyProperty(pp) => {
                            let Some(name) = crate::infer::prop_name(&pp.name) else {
                                return err(self.file, pp.span, "a computed key is not supported yet in the MIR builder");
                            };
                            let (target, defaulted) = match &pp.binding {
                                AssignmentTargetMaybeDefault::AssignmentTargetWithDefault(d) => (Some(&d.binding), true),
                                other => (other.as_assignment_target(), false),
                            };
                            let id = match target {
                                Some(AssignmentTarget::AssignmentTargetIdentifier(id)) => Some(&**id),
                                _ => None,
                            };
                            let (rv, fty, fr) = self.assigned_member(src.clone(), src_ty, &name, id, defaulted, pp.span)?;
                            named.push(name);
                            let part = self.materialise(rv, fty.clone(), fr);
                            self.assign_default(&pp.binding, part, &fty, fr)?;
                        }
                    }
                }
                let Some(rest) = &p.rest else { return Ok(()) };
                let AssignmentTarget::AssignmentTargetIdentifier(id) = &rest.target else {
                    return err(self.file, rest.span, "the rest of an object is assigned to a name");
                };
                let (place, left, repr) = self.ident_place(id)?;
                let value = self.object_rest(rest.node_id(), &src, src_ty, &left, &named, rest.span)?;
                self.store_into(&place, RValue::Use(value), &left, repr);
                Ok(())
            }
            simple => {
                let (place, ty, repr) = self.target_place(simple)?;
                let (rv, _, _) = self.convert(RValue::Use(src), src_ty.clone(), src_repr, &ty, repr);
                self.store_into(&place, rv, &ty, repr);
                Ok(())
            }
        }
    }

    /// One named part of a destructuring assignment's source. A union's is
    /// read through the tag at the type of the name it is assigned to, which
    /// may be absent where a default stands in for the absence.
    fn assigned_member(
        &mut self, src: Operand, src_ty: &Ty, name: &str, target: Option<&'a IdentifierReference<'a>>, defaulted: bool, span: Span,
    ) -> R<(RValue, Ty, Repr)> {
        if !matches!(src_ty.inner(), Ty::Sum(_) | Ty::Union(_)) {
            return self.pattern_member(src, src_ty, name, span);
        }
        let Some(id) = target else {
            return err(self.file, span, format!("a part of a `{}` is assigned to a name", self.a.show(src_ty)));
        };
        let (_, ty, _) = self.ident_place(id)?;
        let want = if defaulted && !ty.is_opt() { ty.opt() } else { ty };
        self.sum_member(src, src_ty, name, &want, span)
    }

    fn assign_default(&mut self, el: &'a AssignmentTargetMaybeDefault<'a>, part: Operand, ty: &Ty, repr: Repr) -> R<()> {
        match el {
            AssignmentTargetMaybeDefault::AssignmentTargetWithDefault(d) => {
                let (part, ty, repr) = self.defaulted(part, ty, repr, &d.init)?;
                self.assign_pattern(&d.binding, part, &ty, repr)
            }
            other => match other.as_assignment_target() {
                Some(target) => self.assign_pattern(target, part, ty, repr),
                None => err(self.file, self.span, "this assignment target is not supported yet in the MIR builder"),
            },
        }
    }

    /// A part of a pattern with its default standing in where it is `undefined`.
    pub(in crate::build) fn defaulted(&mut self, part: Operand, ty: &Ty, repr: Repr, init: &'a Expression<'a>) -> R<(Operand, Ty, Repr)> {
        if matches!(ty, Ty::Undef | Ty::Void) {
            let (rv, ty, repr) = self.expr(init)?;
            return Ok((self.into_temp(rv, ty.clone(), repr), ty, repr));
        }
        let missing = self.is_undefined(part.clone(), ty);
        let out = self.temp(ty.clone(), repr);
        self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(part)));
        let (fill, done) = (self.fresh(), self.fresh());
        self.terminate(Term::If { cond: missing, then: fill, else_: done });
        self.start(fill);
        let (rv, _, _) = self.expr_as(init, ty, repr)?;
        self.emit(StmtKind::Assign(Place::Local(out), rv));
        self.terminate(Term::Goto(done));
        self.start(done);
        Ok((Operand::Copy(Place::Local(out)), ty.clone(), repr))
    }

    fn target_place(&mut self, t: &'a AssignmentTarget<'a>) -> R<(Place, Ty, Repr)> {
        match t {
            AssignmentTarget::AssignmentTargetIdentifier(id) => self.ident_place(id),
            AssignmentTarget::PrivateFieldExpression(p) => self.private_place(p),
            AssignmentTarget::StaticMemberExpression(m) => self.member_place(m),
            AssignmentTarget::ComputedMemberExpression(m) => {
                self.index_place(m, t.node_id())
            }
            // `xs[0]! = v` and `xs[0]! += v`. The assertion is a fact about the
            // type and nothing at run time, so the place is the place the
            // target inside it names. Written out under
            // `noUncheckedIndexedAccess`, which is one of the flags every
            // example here is held to.
            AssignmentTarget::TSNonNullExpression(n) => match &n.expression {
                Expression::Identifier(id) => self.ident_place(id),
                Expression::StaticMemberExpression(m) => self.member_place(m),
                Expression::ComputedMemberExpression(m) => {
                    self.index_place(m, m.node_id())
                }
                other => err(self.file,
                    other.span(),
                    "this assignment target is not supported yet in the MIR builder",
                ),
            },
            other => err(self.file, 
                other.span(),
                "this assignment target is not supported yet in the MIR builder",
            ),
        }
    }

    /// `s.isEscaped = true` where `s` is a string: a property a `string & L`
    /// declares, written into the record a `String` object keeps beside its
    /// header, which the first write makes. In node's order: the object, the
    /// value, and then the `TypeError` a primitive takes for it.
    fn assign_string_property(&mut self, a: &'a AssignmentExpression<'a>) -> R<Option<(RValue, Ty, Repr)>> {
        if a.operator != AssignmentOperator::Assign {
            return Ok(None);
        }
        let Some(m) = static_target(&a.left) else { return Ok(None) };
        let prop = m.property.name.as_str();
        if self.node_ty_opt(m.object.node_id()).map(|t| t.inner().widen_lits()) != Some(Ty::Str) {
            return Ok(None);
        }
        let Some(layout) = self.string_props_with(prop) else { return Ok(None) };
        let (orv, ot, or_) = self.expr(&m.object)?;
        let s = self.materialise(orv, ot, or_);
        let field = self.a.shapes[layout as usize].field(prop).map(|(_, f)| f.ty.clone()).expect("checked above");
        let (vrv, vt, vr) = self.expr_as(&a.right, &field, Repr::F64)?;
        let v = self.materialise(vrv, vt, vr);
        let key = Operand::Const(Const::Str(self.intern(prop)));
        let record = Ty::Shape(layout).opt();
        let held = self.rt_call("ts_string_props_for", vec![s.clone(), key], record.clone(), Repr::F64);
        let rec = self.temp(record.clone(), Repr::F64);
        self.emit(StmtKind::Assign(Place::Local(rec), held));
        let (make, write) = (self.fresh(), self.fresh());
        let none = self.is_nullish(Operand::Copy(Place::Local(rec)), &record);
        self.terminate(Term::If { cond: none, then: make, else_: write });
        self.start(make);
        let fields = self.a.shapes[layout as usize].fields.iter().map(|f| zero_of(&f.ty, f.repr)).collect();
        let made = RValue::Object { shape: layout, fields, present: crate::mir::Presence::default(), spread: Vec::new(), on_stack: false };
        self.emit(StmtKind::Assign(Place::Local(rec), made));
        let ops = Operand::Const(Const::ElemOps(Ty::Shape(layout)));
        let print = Operand::Const(Const::FnRef(self.layout_inspector(layout)?));
        let attach = self.rt_call("ts_string_props_attach", vec![s, Operand::Copy(Place::Local(rec)), ops, print], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(attach));
        self.terminate(Term::Goto(write));
        self.start(write);
        let (place, slot, slot_repr) = self.field_place(rec, &Ty::Shape(layout), prop, m.span)?;
        let (stored, _, _) = self.convert(RValue::Use(v.clone()), field.clone(), Repr::F64, &slot, slot_repr);
        self.store_into(&place, stored, &slot, slot_repr);
        let want = self.node_ty(a.node_id());
        let wr = self.node_repr(a.node_id());
        Ok(Some(self.convert(RValue::Use(v), field, Repr::F64, &want, wr)))
    }

    fn assign_property_operation(&mut self, a: &'a AssignmentExpression<'a>) -> R<Option<(RValue, Ty, Repr)>> {
        let (object, node, name, key) = if let Some(m) = static_target(&a.left) {
            (&m.object, m.node_id(), Some(m.property.name.to_string()), None)
        } else if let Some(m) = computed_target(&a.left) {
            (&m.object, m.node_id(), None, Some(&m.expression))
        } else {
            return Ok(None);
        };
        let object = self.property_receiver(object, node);
        let Some(base) = self.node_ty_opt(object.node_id()).map(|ty| ty.inner().clone()) else { return Ok(None) };
        let dynamic = self.a.cast_reads.contains(&node) || matches!(base, Ty::Fn(_)) && name.as_deref() == Some("prototype");
        let properties = match &base {
            Ty::Fn(signature) if dynamic || name.is_none() || signature.properties.is_some() => signature.properties,
            Ty::Iface(shape) => Some(*shape),
            _ => return Ok(None),
        };
        // A compound or logical operator through a key naming several of a
        // view's members reads and writes each through the table, which is
        // the keyed assignment below.
        if matches!(base, Ty::Iface(_))
            && a.operator != AssignmentOperator::Assign
            && key.is_some_and(|key| {
                matches!(
                    self.a.index_plan(self.scope, key.node_id()),
                    Some(crate::infer::IndexKey::Set(_) | crate::infer::IndexKey::Fields(_))
                )
            })
        {
            return Ok(None);
        }
        let (rv, ty, repr) = self.expr(object)?;
        let receiver = self.materialise(rv, ty.clone(), repr);
        let impure = self.rest_impure(std::iter::once(Some(&a.right)).chain(key.map(Some)));
        let receiver = self.snapshot(receiver, &ty, repr, impure);
        let name = match (name, key) {
            (Some(name), _) => name,
            (_, Some(key)) => match self.evaluated_index_key(key)? {
                Some(name) => name,
                None => {
                    // A key that is one of a set of the view's members: a
                    // branch a name, each the store `o.name = v` would be.
                    let plan = match self.a.index_plan(self.scope, key.node_id()).cloned() {
                        Some(crate::infer::IndexKey::Set(names)) => Some((names, false)),
                        Some(crate::infer::IndexKey::Fields(names)) => Some((names, true)),
                        _ => None,
                    };
                    if let (Ty::Iface(view), Some((names, open))) = (&base, plan)
                        && a.operator == AssignmentOperator::Assign
                    {
                        return self.assign_view_keyed(a, receiver, *view, key, &names, open).map(Some);
                    }
                    return err(self.file, a.span, "this property operation needs a known key");
                }
            },
            _ => unreachable!("a member has a written or computed name"),
        };
        if a.operator == AssignmentOperator::Assign
            && matches!(base, Ty::Fn(_))
            && name == "prototype"
            && let Some(proto_class) = self.a.proto_objects.get(&a.node_id()).cloned()
        {
            let (rrv, rty, rrepr) = self.expr(&a.right)?;
            let rhs = self.materialise(rrv, rty.clone(), rrepr);
            self.store_proto_slots(&proto_class, &rhs, &rty, None, a.span)?;
            self.function_property_set(receiver, &name, RValue::Use(rhs.clone()), rty.clone(), rrepr);
            let want = self.node_ty(a.node_id());
            let wr = self.node_repr(a.node_id());
            return Ok(Some(self.convert(RValue::Use(rhs), rty, rrepr, &want, wr)));
        }
        let field = if dynamic || matches!(base, Ty::Fn(_)) && name == "prototype" {
            crate::infer::Field { optional: false, name: name.clone(), ty: Ty::Unknown, repr: Repr::F64 }
        } else {
            let field = properties.and_then(|properties| self.a.shapes[properties as usize].field(&name).map(|(_, field)| field.clone()));
            let Some(field) = field else { return err(self.file, a.span, format!("this value has no property `{name}`")) };
            field
        };
        if let Ty::Iface(shape) = &base
            && self.a.shapes[*shape as usize].iface && matches!(field.ty.inner(), Ty::Fn(_))
        {
            return err(self.file, a.span, format!("`{name}` is a method of this view and cannot be assigned"));
        }
        let field_ty = field.ty;
        let field_repr = field.repr;
        let read = &mut |b: &mut Self| -> R<(RValue, Ty, Repr)> {
            if matches!(base, Ty::Fn(_)) {
                Ok(b.function_property_get(receiver.clone(), &name, &field_ty, Repr::F64))
            } else if dynamic {
                let Ty::Iface(view) = &base else { unreachable!("a property receiver") };
                Ok(b.view_property_get(receiver.clone(), *view, &name))
            } else {
                b.member_value(receiver.clone(), &base, &name, &field_ty)
            }
        };
        let write = &mut |b: &mut Self, value: Operand| -> R<()> {
            if matches!(base, Ty::Fn(_)) {
                b.function_property_set(receiver.clone(), &name, RValue::Use(value), field_ty.clone(), field_repr);
            } else if dynamic {
                let Ty::Iface(view) = &base else { unreachable!("a property receiver") };
                let (stored, st, sr) = b.convert(RValue::Use(value), field_ty.clone(), field_repr, &Ty::Unknown, Repr::F64);
                let stored = b.materialise(stored, st, sr);
                b.view_property_set(receiver.clone(), *view, &name, stored);
            } else {
                b.member_store(receiver.clone(), &base, &name, &field_ty, value)?;
            }
            Ok(())
        };
        self.through_accessor(a, (field_ty.clone(), field_repr), read, write).map(Some)
    }

    /// `view[k] = v` where `k` is one of a set of the view's members: the
    /// value is the one type the checker settled across them, stored
    /// through whichever member's entry the key names.
    fn assign_view_keyed(
        &mut self,
        a: &'a AssignmentExpression<'a>,
        receiver: Operand,
        view: u32,
        key: &'a Expression<'a>,
        names: &[String],
        open: bool,
    ) -> R<(RValue, Ty, Repr)> {
        let base = Ty::Iface(view);
        let mut fields = Vec::with_capacity(names.len());
        for name in names {
            let Some((_, field)) = self.a.shapes[view as usize].field(name) else {
                return err(self.file, a.span, format!("this value has no property `{name}`"));
            };
            fields.push(field.clone());
        }
        let types: Vec<Ty> = fields.iter().map(|f| f.ty.clone()).collect();
        let Some(want) = self.taken_by_all(&types) else {
            return err(self.file, a.span, "a store through a key naming properties no one type goes into is not built");
        };
        let (krv, kt, kr) = self.expr(key)?;
        let key_span = key.span();
        let key = self.materialise(krv, kt.clone(), kr);
        let key = if kt.is_str() { key } else { self.to_string_op(key, &kt, kr, key_span)? };
        let (rv, ty, repr) = self.expr_as(&a.right, &want, Repr::F64)?;
        let value = self.materialise(rv, ty.clone(), repr);
        let stored = value.clone();
        self.keyed_switch_open(&key, names, open, &mut |b, name| {
            let Some(field) = fields.iter().find(|f| f.name == name) else { return Ok(()) };
            let (rv, st, sr) = b.convert(RValue::Use(stored.clone()), ty.clone(), repr, &field.ty, field.repr);
            let held = b.materialise(rv, st, sr);
            b.member_store(receiver.clone(), &base, name, &field.ty, held)
        })?;
        Ok((RValue::Use(value), ty, repr))
    }

    /// `o[k] = v` where `k` is one of a set of names and `o` a layout with a
    /// property for each: a switch on the key, a branch a property, each the
    /// store or the read `o.name` would be. What the checker allowed is one
    /// type across the set, so every branch converts to the same value.
    /// `results[name] = v` through a union of records: the table the value is
    /// takes the store at its own value type. The record of either takes any
    /// of them, and a record of one kind given a value of another stops, as a
    /// value read at a type it is not does, rather than storing a word its
    /// slots do not hold.
    fn assign_record_union(&mut self, a: &'a AssignmentExpression<'a>) -> R<Option<(RValue, Ty, Repr)>> {
        let Some(m) = computed_target(&a.left) else { return Ok(None) };
        let Some(held) = self.node_ty_opt(m.object.node_id()).map(|t| t.inner().clone()) else { return Ok(None) };
        if !matches!(held, Ty::Sum(_)) {
            return Ok(None);
        }
        let Some(members) = self.a.tagged_members(&held) else { return Ok(None) };
        if !members.iter().all(|m| matches!(m, Ty::Dict(_))) {
            return Ok(None);
        }
        let Some(Ty::Dict(either)) = self.a.record_of_either(&members) else { return Ok(None) };
        let want = (*either).clone().opt();
        let span = m.span;
        let (orv, ot, or_) = self.expr(&m.object)?;
        let recv = self.materialise(orv, ot, or_);
        let key = self.dict_key_of(&m.expression)?;
        let read_ty = want.clone();
        let read = &mut |b: &mut Self| -> R<(RValue, Ty, Repr)> {
            let k = key.clone();
            b.dispatch_members(recv.clone(), &held, read_ty.clone(), Repr::F64, span, |b, table, member| {
                let Ty::Dict(v) = member else { unreachable!("every member is a record") };
                let got = (*v).clone().opt();
                let rv = b.dict_get_key(table, k.clone(), &v, got.clone(), Repr::F64, span)?;
                Ok((rv, got, Repr::F64))
            })
        };
        let stored = want.clone();
        let write = &mut |b: &mut Self, v: Operand| -> R<()> {
            let k = key.clone();
            let (rv, _, _) = b.dispatch_members(recv.clone(), &held, Ty::Void, Repr::Int, span, |b, table, member| {
                let Ty::Dict(slot) = member else { unreachable!("every member is a record") };
                match b.asserted(&stored, &slot) {
                    Some(plan) => {
                        let value = b.read_asserted(&plan, v.clone(), &stored, Repr::F64, &slot, Repr::F64)?;
                        b.dict_set_key_at(table, k.clone(), value, &slot, span)?;
                    }
                    None => {
                        b.stop_asserting();
                        let after = b.fresh();
                        b.start(after);
                    }
                }
                Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::Int))
            })?;
            b.emit(StmtKind::Eval(rv));
            Ok(())
        };
        self.through_accessor(a, (want, Repr::F64), read, write).map(Some)
    }

    /// `t[1] = v` where `t` is one of several tuples: the member the value
    /// is takes `v` at its own slot's type, converted as an assertion
    /// converts and stopping where it cannot, and a member with nothing at
    /// the position stops rather than growing the layout node would lengthen.
    fn assign_tuple_union(&mut self, a: &'a AssignmentExpression<'a>, discard: bool) -> R<Option<(RValue, Ty, Repr)>> {
        let Some(m) = computed_target(&a.left) else { return Ok(None) };
        let Some(held) = self.node_ty_opt(m.object.node_id()) else { return Ok(None) };
        let inner = held.inner().clone();
        if !matches!(inner, Ty::Sum(_)) {
            return Ok(None);
        }
        let Some(members) = self.a.tagged_members(&inner) else { return Ok(None) };
        if !members.iter().all(|m| matches!(m, Ty::Tuple(_))) {
            return Ok(None);
        }
        let Some(at) = crate::ty::literal_position(&m.expression) else { return Ok(None) };
        if a.operator != AssignmentOperator::Assign {
            return err(
                self.file,
                a.span,
                "an operator assignment at a position of a union of tuples is not built; read \
                 the position into a binding, then store it",
            );
        }
        // `[]` is `never[]` to `tsc`, which every member's slot takes as it
        // is, so each member builds its own: one with the type that member's
        // element has, where one built for the first would be refused by the
        // second.
        let empty = matches!(a.right.without_parentheses(), Expression::ArrayExpression(l) if l.elements.is_empty());
        if empty && !discard {
            return err(self.file, a.span, "the value of storing `[]` into one of several tuples is not built");
        }
        let span = m.span;
        let (orv, ot, or_) = self.expr(&m.object)?;
        let recv = self.materialise(orv, ot.clone(), or_);
        let (value, vt, vr) = if empty {
            (Operand::Const(Const::Undef), Ty::Void, Repr::Int)
        } else {
            let (vrv, vt, vr) = self.expr(&a.right)?;
            (self.materialise(vrv, vt.clone(), vr), vt, vr)
        };
        if ot.is_opt() {
            let missing = self.is_nullish(recv.clone(), &ot);
            let gone = self.fresh();
            let ok = self.fresh();
            self.terminate(Term::If { cond: missing, then: gone, else_: ok });
            self.start(gone);
            let is_null = self.into_temp(
                RValue::Binary(BinOp::Eq, recv.clone(), Operand::Const(Const::Null)),
                Ty::Bool,
                Repr::Int,
            );
            let key = Operand::Const(Const::Str(self.intern(&at.to_string())));
            let throw = self.rt_call("ts_null_write", vec![is_null, key], Ty::Void, Repr::Int);
            self.emit(StmtKind::Eval(throw));
            self.terminate(Term::Unreachable);
            self.start(ok);
        }
        let (rv, _, _) = self.dispatch_members(recv, &inner, Ty::Void, Repr::Int, span, |b, tuple, member| {
            let Ty::Tuple(items) = &member else { unreachable!("every member is a tuple") };
            let Some(slot) = items.get(at).cloned() else {
                let length = Operand::Const(Const::Int(items.len() as i64));
                let position = Operand::Const(Const::Int(at as i64));
                let stop = b.rt_call("ts_tuple_lengthened", vec![length, position], Ty::Void, Repr::Int);
                b.emit(StmtKind::Eval(stop));
                b.terminate(Term::Unreachable);
                let after = b.fresh();
                b.start(after);
                return Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::Int));
            };
            let stored = if empty {
                let Ty::Array(elem) = slot.inner() else {
                    return err(b.file, span, "`[]` stored where this tuple holds something other than an array");
                };
                let elem = (**elem).clone();
                let elem_repr = b.elem_r(&elem);
                b.into_temp(RValue::Array { elem, elem_repr, items: Vec::new(), on_stack: false }, slot.clone(), Repr::F64)
            } else if let Some(plan) = b.asserted(&vt, &slot) {
                b.read_asserted(&plan, value.clone(), &vt, vr, &slot, Repr::F64)?
            } else {
                b.stop_asserting();
                let after = b.fresh();
                b.start(after);
                return Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::Int));
            };
            let Some(base) = tuple.local() else { unreachable!("a dispatched member is a temporary") };
            let shape = b.a.tuple_shape[items.as_slice()];
            let place = Place::Field { base, index: at as u32, owner: FieldOwner::Tuple(shape) };
            b.store_into(&place, RValue::Use(stored), &slot, Repr::F64);
            Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::Int))
        })?;
        self.emit(StmtKind::Eval(rv));
        if empty {
            return Ok(Some(discarded()));
        }
        Ok(Some((RValue::Use(value), vt, vr)))
    }

    fn assign_keyed_set(&mut self, a: &'a AssignmentExpression<'a>) -> R<Option<(RValue, Ty, Repr)>> {
        let Some(m) = computed_target(&a.left) else { return Ok(None) };
        let (names, open) = match self.a.index_plan(self.scope, m.expression.node_id()).cloned() {
            Some(crate::infer::IndexKey::Set(names)) => (names, false),
            Some(crate::infer::IndexKey::Fields(names)) => (names, true),
            _ => return Ok(None),
        };
        if !matches!(self.node_ty_opt(m.object.node_id()).map(|t| t.inner().clone()), Some(Ty::Shape(_) | Ty::Class(_) | Ty::Iface(_))) {
            return Ok(None);
        }
        let (orv, ot, or_) = self.expr(&m.object)?;
        let recv = self.materialise(orv, ot.clone(), or_);
        let Some(base) = recv.local() else {
            return err(self.file, m.span, "this assignment target is not supported yet in the MIR builder");
        };
        let (krv, kt, kr) = self.expr(&m.expression)?;
        let key = self.materialise(krv, kt.clone(), kr);
        let key = if kt.is_str() { key } else { self.to_string_op(key, &kt, kr, m.expression.span())? };
        // A view's members are its table's to read and write, each at the
        // type the view declares it.
        let view = match ot.inner() {
            Ty::Iface(view) => Some(*view),
            _ => None,
        };
        // What the checker settled on: the one property type all the others
        // take, each branch converting from it to the property it stores.
        let mut held = Vec::with_capacity(names.len());
        for name in &names {
            let (ty, repr) = match view {
                Some(view) => match self.a.shapes[view as usize].field(name) {
                    Some((_, field)) => (field.ty.clone(), Repr::F64),
                    None => return err(self.file, m.span, format!("this value has no property `{name}`")),
                },
                None => {
                    let (_, ty, repr) = self.field_place(base, &ot, name, m.span)?;
                    (ty, repr)
                }
            };
            held.push((ty, repr));
        }
        let types: Vec<Ty> = held.iter().map(|(ty, _)| ty.clone()).collect();
        let alike = types.windows(2).all(|pair| pair[0] == pair[1]);
        let Some(want) = self.taken_by_all(&types) else { return Ok(None) };
        let Some(wr) = held.iter().find(|(ty, _)| *ty == want).map(|(_, repr)| *repr) else { return Ok(None) };
        if !alike && a.operator != AssignmentOperator::Assign {
            return err(self.file, m.span, "a compound assignment through a key naming properties of different types is not built yet; write each by its name");
        }
        let node = m.node_id();
        let span = m.span;
        let read_ty = want.clone();
        let read = &mut |b: &mut Self| -> R<(RValue, Ty, Repr)> {
            let output = b.temp(read_ty.clone(), wr);
            b.keyed_switch_open(&key, &names, open, &mut |b, name| {
                let (rv, got, r) = b.member_on((recv.clone(), ot.clone(), or_), name, node, span)?;
                let (rv, _, _) = b.convert(rv, got, r, &read_ty, wr);
                b.emit(StmtKind::Assign(Place::Local(output), rv));
                Ok(())
            })?;
            Ok((RValue::Use(Operand::Copy(Place::Local(output))), read_ty.clone(), wr))
        };
        let stored = want.clone();
        let write = &mut |b: &mut Self, v: Operand| -> R<()> {
            b.keyed_switch_open(&key, &names, open, &mut |b, name| {
                if let Some(view) = view {
                    let ty = b.a.shapes[view as usize].field(name).map(|(_, f)| f.ty.clone()).unwrap_or(Ty::Unknown);
                    let (rv, t, r) = b.convert(RValue::Use(v.clone()), stored.clone(), wr, &ty, Repr::F64);
                    let value = b.materialise(rv, t, r);
                    return b.member_store(recv.clone(), &ot, name, &ty, value);
                }
                let (place, ty, repr) = b.field_place(base, &ot, name, span)?;
                let (rv, _, _) = b.convert(RValue::Use(v.clone()), stored.clone(), wr, &ty, repr);
                b.store_into(&place, rv, &ty, repr);
                Ok(())
            })
        };
        self.through_accessor(a, (want, wr), read, write).map(Some)
    }

    /// A branch a name, taken where the key is that name, joined after. A key
    /// that is none of them is a value the checker did not allow, and stops.
    pub(in crate::build) fn keyed_switch(
        &mut self,
        key: &Operand,
        names: &[String],
        each: &mut dyn FnMut(&mut Self, &str) -> R<()>,
    ) -> R<()> {
        self.keyed_switch_open(key, names, false, each)
    }

    fn keyed_switch_open(
        &mut self,
        key: &Operand,
        names: &[String],
        open: bool,
        each: &mut dyn FnMut(&mut Self, &str) -> R<()>,
    ) -> R<()> {
        let join = self.fresh();
        for name in names {
            let literal = self.intern(name);
            let test = self.rt_call("ts_str_eq", vec![key.clone(), Operand::Const(Const::Str(literal))], Ty::Bool, Repr::Int);
            let cond = self.into_temp(test, Ty::Bool, Repr::Int);
            let found = self.fresh();
            let next = self.fresh();
            self.terminate(Term::If { cond, then: found, else_: next });
            self.start(found);
            each(self, name)?;
            self.terminate(Term::Goto(join));
            self.start(next);
        }
        if open {
            self.terminate(Term::Goto(join));
        } else {
            let invalid = self.rt_call("ts_unknown_cast", vec![], Ty::Void, Repr::Int);
            self.emit(StmtKind::Eval(invalid));
            self.terminate(Term::Unreachable);
        }
        self.start(join);
        Ok(())
    }

    pub(in crate::build) fn assign(&mut self, a: &'a AssignmentExpression<'a>) -> R<(RValue, Ty, Repr)> {
        // `a = b = undefined` is worth `undefined` whatever `b` holds, which
        // is what infer typed it, and a load of `b` would be `b`'s type.
        let constant = match self.node_ty(a.node_id()) {
            Ty::Undef if a.operator == AssignmentOperator::Assign => Some(Const::Undef),
            Ty::Null if a.operator == AssignmentOperator::Assign => Some(Const::Null),
            _ => None,
        };
        let stored = self.assign_value(a)?;
        Ok(match constant {
            Some(c) => {
                self.emit(StmtKind::Eval(stored.0));
                (RValue::Use(Operand::Const(c)), self.node_ty(a.node_id()), Repr::F64)
            }
            None => stored,
        })
    }

    fn assign_value(&mut self, a: &'a AssignmentExpression<'a>) -> R<(RValue, Ty, Repr)> {
        // Taken rather than read, because the right hand side is built from
        // here and an assignment inside it answers for itself.
        let discard = std::mem::take(&mut self.discard);
        if self.a.es5_skipped_writes.contains(&a.node_id())
            || (a.operator == AssignmentOperator::Assign
                && self.a.cjs_units.contains(&self.file)
                && crate::infer::proto::cjs_export_target(&a.left, |id| self.sym_of_ref(id).is_some()))
        {
            return Ok(discarded());
        }
        if a.operator == AssignmentOperator::Assign
            && matches!(&a.left, AssignmentTarget::ArrayAssignmentTarget(_) | AssignmentTarget::ObjectAssignmentTarget(_))
        {
            // `[a, b] = [b, a]`: the right side is one value, read before any
            // target is written, and the expression is worth it.
            let (rv, ty, repr) = self.expr(&a.right)?;
            let src = self.materialise(rv, ty.clone(), repr);
            self.assign_pattern(&a.left, src.clone(), &ty, repr)?;
            return if discard { Ok(discarded()) } else { Ok((RValue::Use(src), ty, repr)) };
        }
        if let Some(m) = computed_target(&a.left)
            && let Some(slot) = self.global_const_slot_for(m).cloned()
        {
            if !matches!(
                m.expression.without_parentheses(),
                Expression::StringLiteral(_) | Expression::Identifier(_)
            ) {
                let (krv, kt, kr) = self.expr(&m.expression)?;
                self.materialise(krv, kt, kr);
            }
            if a.operator == AssignmentOperator::Assign {
                let (vrv, vt, vr) = self.expr_as(&a.right, &Ty::Unknown, Repr::F64)?;
                let val = self.materialise(vrv, vt, vr);
                self.emit(StmtKind::Assign(Place::Global(slot), RValue::Use(val.clone())));
                if discard {
                    return Ok(discarded());
                }
                let ty = self.node_ty(a.node_id());
                let repr = self.node_repr(a.node_id());
                return Ok(self.convert(RValue::Use(val), Ty::Unknown, Repr::F64, &ty, repr));
            }
            let slot_r = slot.clone();
            return self.through_accessor(
                a,
                (Ty::Unknown, Repr::F64),
                &mut |_b| Ok((RValue::Load(Place::Global(slot_r.clone())), Ty::Unknown, Repr::F64)),
                &mut |b, v| {
                    b.emit(StmtKind::Assign(Place::Global(slot.clone()), RValue::Use(v)));
                    Ok(())
                },
            );
        }
        if let Some(result) = self.detached_write(a)? { return Ok(result); }
        if let Some(result) = self.assign_string_property(a)? { return Ok(result); }
        if let Some(result) = self.assign_property_operation(a)? { return Ok(result); }
        if let Some(result) = self.assign_record_union(a)? { return Ok(result); }
        if let Some(result) = self.assign_tuple_union(a, discard)? { return Ok(result); }
        if let Some(result) = self.assign_keyed_set(a)? { return Ok(result); }
        // Dynamic property write `any.prop = v` / `any[k] = v` via `ts.unknown.set`.
        if let Some(m) = static_target(&a.left)
            && self.a.any_writes.contains(&m.node_id())
        {
            let (orv, ot, or_) = self.expr(&m.object)?;
            let (orv, ot, or_) = self.convert(orv, ot, or_, &Ty::Unknown, Repr::F64);
            let recv = self.materialise(orv, ot, or_);
            let key = Operand::Const(Const::Str(self.intern(m.property.name.as_str())));
            if a.operator == AssignmentOperator::Assign {
                let (vrv, vt, vr) = self.expr_as(&a.right, &Ty::Unknown, Repr::F64)?;
                let val = self.materialise(vrv, vt, vr);
                self.unknown_member_write(&recv, key, val.clone(), a.span)?;
                if discard {
                    return Ok(discarded());
                }
                let ty = self.node_ty(a.node_id());
                let repr = self.node_repr(a.node_id());
                return Ok(self.convert(RValue::Use(val), Ty::Unknown, Repr::F64, &ty, repr));
            }
            let recv_r = recv.clone();
            let key_r = key.clone();
            let span = a.span;
            return self.through_accessor(
                a,
                (Ty::Unknown, Repr::F64),
                &mut |b| {
                    let getter = b.property_getter(&Ty::Unknown)?;
                    let rv = b.user_call(getter, vec![recv_r.clone(), key_r.clone(), Operand::Const(Const::Int(1))], Ty::Unknown, Repr::F64);
                    Ok((rv, Ty::Unknown, Repr::F64))
                },
                &mut |b, v| b.unknown_member_write(&recv, key.clone(), v, span),
            );
        }
        if let Some(m) = computed_target(&a.left)
            && self.a.any_writes.contains(&m.node_id())
        {
            let (orv, ot, or_) = self.expr(&m.object)?;
            let (krv, kt, kr) = self.expr(&m.expression)?;
            if a.operator == AssignmentOperator::Assign
                && let Ty::TypedArray(prim) = ot.inner()
                && !prim.is_big()
                && kt.is_num()
            {
                let base_op = self.materialise(orv, ot.clone(), or_);
                let key_raw = self.materialise(krv, kt.clone(), kr);
                if let Some(base) = base_op.local() {
                    let whole = (kr == Repr::F64).then(|| key_raw.clone());
                    let idx = self.to_int(key_raw);
                    let len = self.into_temp(RValue::Len(base_op), Ty::Num, Repr::Int);
                    let nonneg = self.into_temp(
                        RValue::Binary(BinOp::Ge, idx.clone(), Operand::Const(Const::Int(0))),
                        Ty::Bool,
                        Repr::Int,
                    );
                    let below =
                        self.into_temp(RValue::Binary(BinOp::Lt, idx.clone(), len), Ty::Bool, Repr::Int);
                    let mut cond =
                        self.into_temp(RValue::Binary(BinOp::BitAnd, nonneg, below), Ty::Bool, Repr::Int);
                    if let Some(w) = whole {
                        let back = self.to_f64(idx.clone());
                        let exact =
                            self.into_temp(RValue::Binary(BinOp::Eq, w, back), Ty::Bool, Repr::Int);
                        cond = self.into_temp(RValue::Binary(BinOp::BitAnd, cond, exact), Ty::Bool, Repr::Int);
                    }
                    let (vrv, vt, vr) = self.expr(&a.right)?;
                    let v_raw = self.materialise(vrv, vt.clone(), vr);
                    let (nrv, nt, nr) =
                        self.convert(RValue::Use(v_raw.clone()), vt.clone(), vr, &Ty::Num, Repr::F64);
                    let num_v = self.materialise(nrv, nt, nr);
                    let stored = self.to_elem(*prim, num_v);
                    let (store_b, join_b) = (self.fresh(), self.fresh());
                    self.terminate(Term::If { cond, then: store_b, else_: join_b });
                    self.start(store_b);
                    self.emit(StmtKind::Assign(
                        Place::Index { base, index: Box::new(idx) },
                        RValue::Use(stored),
                    ));
                    self.terminate(Term::Goto(join_b));
                    self.start(join_b);
                    if discard {
                        return Ok(discarded());
                    }
                    let want = self.node_ty(a.node_id());
                    let wr = self.node_repr(a.node_id());
                    return Ok(self.convert(RValue::Use(v_raw), vt, vr, &want, wr));
                }
                let (orv, ot, or_) = self.convert(RValue::Use(base_op), ot, or_, &Ty::Unknown, Repr::F64);
                let recv = self.materialise(orv, ot, or_);
                let (vrv, vt, vr) = self.expr(&a.right)?;
                let (vrv, vt, vr) = self.convert(vrv, vt, vr, &Ty::Unknown, Repr::F64);
                let val = self.materialise(vrv, vt, vr);
                let key = self.to_string_op(key_raw, &kt, kr, m.expression.span())?;
                self.unknown_member_write(&recv, key, val.clone(), a.span)?;
                if discard {
                    return Ok(discarded());
                }
                let ty = self.node_ty(a.node_id());
                let repr = self.node_repr(a.node_id());
                return Ok(self.convert(RValue::Use(val), Ty::Unknown, Repr::F64, &ty, repr));
            }
            let (orv, ot, or_) = self.convert(orv, ot, or_, &Ty::Unknown, Repr::F64);
            let recv = self.materialise(orv, ot, or_);
            let key_raw = self.materialise(krv, kt.clone(), kr);
            if a.operator == AssignmentOperator::Assign {
                let (vrv, vt, vr) = self.expr(&a.right)?;
                let rhs_num = vt.is_num();
                if rhs_num && (kt.is_num() || matches!(kt.inner(), Ty::Unknown | Ty::Any)) {
                    let num_val = self.materialise(vrv, vt.clone(), vr);
                    let num_f = if vr == Repr::Int { self.to_f64(num_val.clone()) } else { num_val.clone() };
                    let (fast_i, slow_i, done_i) = (self.fresh(), self.fresh(), self.fresh());
                    let idx_local = self.temp(Ty::Num, Repr::Int);
                    if kt.is_num() {
                        if kr == Repr::Int {
                            let nonneg = self.into_temp(
                                RValue::Binary(BinOp::Ge, key_raw.clone(), Operand::Const(Const::Int(0))),
                                Ty::Bool,
                                Repr::Int,
                            );
                            self.emit(StmtKind::Assign(Place::Local(idx_local), RValue::Use(key_raw.clone())));
                            self.terminate(Term::If { cond: nonneg, then: fast_i, else_: slow_i });
                        } else {
                            let idx = self.rt_call("ts_array_num_index", vec![key_raw.clone()], Ty::Num, Repr::Int);
                            self.emit(StmtKind::Assign(Place::Local(idx_local), idx));
                            let nonneg = self.into_temp(
                                RValue::Binary(BinOp::Ge, Operand::Copy(Place::Local(idx_local)), Operand::Const(Const::Int(0))),
                                Ty::Bool,
                                Repr::Int,
                            );
                            self.terminate(Term::If { cond: nonneg, then: fast_i, else_: slow_i });
                        }
                    } else if let Some(num_tag) = self.a.tagged_slots(&Ty::Unknown).and_then(|slots| {
                        slots.into_iter().find(|(_, s, _)| *s == crate::ty::SumSlot::Box).map(|(_, _, t)| t)
                    }) {
                        let chk_idx = self.fresh();
                        let ktag = self.into_temp(RValue::SumTag(key_raw.clone()), Ty::Num, Repr::Int);
                        let is_num = self.into_temp(
                            RValue::Binary(BinOp::Eq, ktag, Operand::Const(Const::Int(i64::from(num_tag)))),
                            Ty::Bool,
                            Repr::Int,
                        );
                        self.terminate(Term::If { cond: is_num, then: chk_idx, else_: slow_i });
                        self.start(chk_idx);
                        let kf = self.into_temp(
                            RValue::SumGet { value: key_raw.clone(), ty: Ty::Num, slot: crate::ty::SumSlot::Box },
                            Ty::Num,
                            Repr::F64,
                        );
                        let idx = self.rt_call("ts_array_num_index", vec![kf], Ty::Num, Repr::Int);
                        self.emit(StmtKind::Assign(Place::Local(idx_local), idx));
                        let nonneg = self.into_temp(
                            RValue::Binary(BinOp::Ge, Operand::Copy(Place::Local(idx_local)), Operand::Const(Const::Int(0))),
                            Ty::Bool,
                            Repr::Int,
                        );
                        self.terminate(Term::If { cond: nonneg, then: fast_i, else_: slow_i });
                    } else {
                        self.terminate(Term::Goto(slow_i));
                    }
                    self.start(fast_i);
                    self.unknown_member_write_idx_num(&recv, Operand::Copy(Place::Local(idx_local)), num_f.clone(), a.span)?;
                    self.terminate(Term::Goto(done_i));
                    self.start(slow_i);
                    let key = self.to_string_op(key_raw, &kt, kr, m.expression.span())?;
                    let (bv, bt, br) = self.convert(RValue::Use(num_f), Ty::Num, Repr::F64, &Ty::Unknown, Repr::F64);
                    let boxed = self.materialise(bv, bt, br);
                    self.unknown_member_write(&recv, key, boxed, a.span)?;
                    self.terminate(Term::Goto(done_i));
                    self.start(done_i);
                    if discard {
                        return Ok(discarded());
                    }
                    let ty = self.node_ty(a.node_id());
                    let repr = self.node_repr(a.node_id());
                    return Ok(self.convert(RValue::Use(num_val), vt, vr, &ty, repr));
                }
                let (vrv, vt, vr) = self.convert(vrv, vt, vr, &Ty::Unknown, Repr::F64);
                let val = self.materialise(vrv, vt, vr);
                if kt.is_num() {
                    let (fast_i, slow_i, done_i) = (self.fresh(), self.fresh(), self.fresh());
                    let idx_local = self.temp(Ty::Num, Repr::Int);
                    if kr == Repr::Int {
                        let nonneg = self.into_temp(
                            RValue::Binary(BinOp::Ge, key_raw.clone(), Operand::Const(Const::Int(0))),
                            Ty::Bool,
                            Repr::Int,
                        );
                        self.emit(StmtKind::Assign(Place::Local(idx_local), RValue::Use(key_raw.clone())));
                        self.terminate(Term::If { cond: nonneg, then: fast_i, else_: slow_i });
                    } else {
                        let idx = self.rt_call("ts_array_num_index", vec![key_raw.clone()], Ty::Num, Repr::Int);
                        self.emit(StmtKind::Assign(Place::Local(idx_local), idx));
                        let nonneg = self.into_temp(
                            RValue::Binary(BinOp::Ge, Operand::Copy(Place::Local(idx_local)), Operand::Const(Const::Int(0))),
                            Ty::Bool,
                            Repr::Int,
                        );
                        self.terminate(Term::If { cond: nonneg, then: fast_i, else_: slow_i });
                    }
                    self.start(fast_i);
                    self.unknown_member_write_idx(&recv, Operand::Copy(Place::Local(idx_local)), val.clone(), a.span)?;
                    self.terminate(Term::Goto(done_i));
                    self.start(slow_i);
                    let key = self.to_string_op(key_raw, &kt, kr, m.expression.span())?;
                    self.unknown_member_write(&recv, key, val.clone(), a.span)?;
                    self.terminate(Term::Goto(done_i));
                    self.start(done_i);
                } else if matches!(kt.inner(), Ty::Unknown | Ty::Any)
                    && let Some(num_tag) = self.a.tagged_slots(&Ty::Unknown).and_then(|slots| {
                        slots.into_iter().find(|(_, s, _)| *s == crate::ty::SumSlot::Box).map(|(_, _, t)| t)
                    })
                {
                    let (chk_idx, fast_i, slow_i, done_i) = (self.fresh(), self.fresh(), self.fresh(), self.fresh());
                    let ktag = self.into_temp(RValue::SumTag(key_raw.clone()), Ty::Num, Repr::Int);
                    let is_num = self.into_temp(
                        RValue::Binary(BinOp::Eq, ktag, Operand::Const(Const::Int(i64::from(num_tag)))),
                        Ty::Bool,
                        Repr::Int,
                    );
                    self.terminate(Term::If { cond: is_num, then: chk_idx, else_: slow_i });
                    self.start(chk_idx);
                    let kf = self.into_temp(
                        RValue::SumGet { value: key_raw.clone(), ty: Ty::Num, slot: crate::ty::SumSlot::Box },
                        Ty::Num,
                        Repr::F64,
                    );
                    let idx = self.rt_call("ts_array_num_index", vec![kf], Ty::Num, Repr::Int);
                    let idx = self.into_temp(idx, Ty::Num, Repr::Int);
                    let nonneg = self.into_temp(
                        RValue::Binary(BinOp::Ge, idx.clone(), Operand::Const(Const::Int(0))),
                        Ty::Bool,
                        Repr::Int,
                    );
                    self.terminate(Term::If { cond: nonneg, then: fast_i, else_: slow_i });
                    self.start(fast_i);
                    self.unknown_member_write_idx(&recv, idx, val.clone(), a.span)?;
                    self.terminate(Term::Goto(done_i));
                    self.start(slow_i);
                    let key = self.to_string_op(key_raw, &kt, kr, m.expression.span())?;
                    self.unknown_member_write(&recv, key, val.clone(), a.span)?;
                    self.terminate(Term::Goto(done_i));
                    self.start(done_i);
                } else {
                    let key = self.to_string_op(key_raw, &kt, kr, m.expression.span())?;
                    self.unknown_member_write(&recv, key, val.clone(), a.span)?;
                }
                if discard {
                    return Ok(discarded());
                }
                let ty = self.node_ty(a.node_id());
                let repr = self.node_repr(a.node_id());
                return Ok(self.convert(RValue::Use(val), Ty::Unknown, Repr::F64, &ty, repr));
            }
            let key = self.to_string_op(key_raw, &kt, kr, m.expression.span())?;
            let recv_r = recv.clone();
            let key_r = key.clone();
            let span = a.span;
            return self.through_accessor(
                a,
                (Ty::Unknown, Repr::F64),
                &mut |b| {
                    let getter = b.property_getter(&Ty::Unknown)?;
                    let rv = b.user_call(getter, vec![recv_r.clone(), key_r.clone(), Operand::Const(Const::Int(1))], Ty::Unknown, Repr::F64);
                    Ok((rv, Ty::Unknown, Repr::F64))
                },
                &mut |b, v| b.unknown_member_write(&recv, key.clone(), v, span),
            );
        }
        // A property backed by a setter is a call, not a store, so the target
        // is resolved before anything asks for a place it does not have.
        if let Some(m) = static_target(&a.left) {
            if matches!(&m.object, Expression::Super(_)) {
                let (getter, setter) = self.super_accessors(m)?;
                let want = setter.params.first().cloned().unwrap_or(Ty::Num);
                let wr = setter.param_repr.first().copied().unwrap_or(Repr::F64);
                let recv = self.super_receiver(m)?;
                let this = recv.clone();
                return self.through_accessor(
                    a,
                    (want, wr),
                    &mut |b| {
                        let Some(g) = getter.clone() else {
                            return err(b.file, a.span, format!("`super.{}` has no getter for this to read", m.property.name));
                        };
                        Ok((b.user_call(g.ll_name.clone(), vec![recv.clone()], g.ret.clone(), g.ret_repr), g.ret.clone(), g.ret_repr))
                    },
                    &mut |b, v| {
                        let rv = b.user_call(setter.ll_name.clone(), vec![this.clone(), v], Ty::Void, Repr::Int);
                        b.emit(StmtKind::Eval(rv));
                        Ok(())
                    },
                );
            }
            if m.property.name == "length"
                && matches!(self.node_ty_opt(m.object.node_id()).map(|t| t.inner().clone()), Some(Ty::Array(_)))
            {
                return self.assign_array_length(a, m, discard);
            }
            // A static that is not one place to store into: a setter, which
            // takes the value, or a field a class below declares again,
            // where the class the value is decides whose is written.
            if let Some((c, exact)) = self.statics_class(&m.object)
                && !self.static_is_place(&c, m.property.name.as_str(), exact)
                && let Some((want, wr)) = self.static_store_type(&c, m.property.name.as_str(), exact)
                && let Some(of) = self.statics_of(&m.object)?
            {
                let prop = m.property.name.as_str();
                let stored = (want.clone(), wr);
                return self.through_accessor(
                    a,
                    (want, wr),
                    &mut |b| match b.static_get(&of, prop, None, m.span)? {
                        Some(read) => Ok(read),
                        None => err(b.file, a.span, format!("`{c}` has no static getter `{prop}` for this to read")),
                    },
                    &mut |b, v| b.static_put(&of, prop, v, stored.clone(), m.span),
                );
            }
            let obj_ty = self.node_ty_opt(m.object.node_id());
            if let Some(Ty::Class(cname)) = obj_ty.map(|t| t.inner().clone()) {
                let prop = m.property.name.as_str();
                if let Some(st) =
                    self.a.classes.get(&cname).and_then(|c| c.setters.get(prop)).cloned()
                {
                    let (orv, ot, or_) = self.expr(&m.object)?;
                    let recv = self.materialise(orv, ot.clone(), or_);
                    let want = st.params.first().cloned().unwrap_or(Ty::Num);
                    let wr = st.param_repr.first().copied().unwrap_or(Repr::F64);
                    // Through the vtable where more than one implementation
                    // is reachable, for the reason a getter is: a subclass may
                    // replace it and the static type is not what decides.
                    let member = crate::infer::VSlot::Set(prop.to_string());
                    let read_from = (recv.clone(), ot, or_);
                    return self.through_accessor(
                        a,
                        (want, wr),
                        &mut |b| b.member_on(read_from.clone(), prop, m.node_id(), m.span),
                        &mut |b, v| {
                            let rv = match b.virtual_slot(&cname, &member) {
                                Some(slot) => b.call_with(
                                    Callee::Virtual { recv: recv.clone(), class: cname.clone(), slot },
                                    vec![recv.clone(), v],
                                    Ty::Void,
                                    Repr::Int,
                                ),
                                None => {
                                    let sym = b.exact_impl(&cname, &member).unwrap_or_else(|| st.ll_name.clone());
                                    b.user_call(sym, vec![recv.clone(), v], Ty::Void, Repr::Int)
                                }
                            };
                            b.emit(StmtKind::Eval(rv));
                            Ok(())
                        },
                    );
                }
                // An `open` class writing an undeclared property `obj.extra = v`:
                // store directly in its `class_rest_slot` overflow record.
                if self.a.classes.get(&cname).is_some_and(|c| c.field(prop).is_none())
                    && crate::infer::class_rest_slot(self.a, &cname).is_some()
                {
                    let (orv, ot, or_) = self.expr(&m.object)?;
                    let recv = self.materialise(orv, ot, or_);
                    let key = Operand::Const(Const::Str(self.intern(prop)));
                    if a.operator == AssignmentOperator::Assign {
                        let (vrv, vt, vr) = self.expr_as(&a.right, &Ty::Unknown, Repr::F64)?;
                        let val = self.materialise(vrv, vt, vr);
                        let rest = self.open_class_rest(&recv, &cname)?;
                        self.dict_set(rest, key, val.clone());
                        if discard {
                            return Ok(discarded());
                        }
                        let ty = self.node_ty(a.node_id());
                        let repr = self.node_repr(a.node_id());
                        return Ok(self.convert(RValue::Use(val), Ty::Unknown, Repr::F64, &ty, repr));
                    }
                    let cname_r = cname.clone();
                    let key_r = key.clone();
                    let recv_r = recv.clone();
                    return self.through_accessor(
                        a,
                        (Ty::Unknown, Repr::F64),
                        &mut |b| {
                            let v = b.class_rest_get(&recv_r, &cname_r, key_r.clone())?;
                            Ok((RValue::Use(v), Ty::Unknown, Repr::F64))
                        },
                        &mut |b, v| {
                            let rest = b.open_class_rest(&recv, &cname)?;
                            b.dict_set(rest, key.clone(), v);
                            Ok(())
                        },
                    );
                }
            }
            // The module half of the same thing, which has no receiver to
            // pass: `process.exitCode = 2` names the surface directly.
            if let Some(ns) = self.surface_target(&m.object) {
                let prop = m.property.name.as_str();
                if let Some(st) = crate::api::setter(ns, prop) {
                    let sig = st.sig(&Ty::Void);
                    let want = sig.params.first().cloned().unwrap_or(Ty::Str);
                    let crate::api::Lower::Rt(name, _) = st.lower else {
                        return err(self.file, a.span,
                            format!("`{ns}.{prop}` is declared but not implemented yet"));
                    };
                    return self.through_accessor(
                        a,
                        (want, Repr::F64),
                        &mut |b| b.static_member(m),
                        &mut |b, v| {
                            let rv = b.rt_call(name, vec![v], Ty::Void, Repr::Int);
                            b.emit(StmtKind::Eval(rv));
                            Ok(())
                        },
                    );
                }
            }
            // The same shape for a property the table declares a write half
            // for, which is a call rather than a store for the same reason: a
            // `URL`'s components are held by the parser and not as fields.
            let recv_ty = self.node_ty_opt(m.object.node_id());
            if let Some(t) = recv_ty {
                let prop = m.property.name.as_str();
                // A computed property the program added, whose write is a call
                // to the setter for the same reason its read is one.
                if let Some(sig) = self.a.ext_property(t.inner(), prop, true).cloned() {
                    if a.operator != AssignmentOperator::Assign {
                        return err(self.file, a.span,
                            "compound assignment through a computed property is not supported yet in the MIR builder");
                    }
                    let want = sig.params.first().cloned().unwrap_or(Ty::Void);
                    let (orv, ot, or_) = self.expr(&m.object)?;
                    let recv = self.materialise(orv, ot, or_);
                    let (vrv, vt, vr) = self.expr_as(&a.right, &want, Repr::F64)?;
                    let v = self.materialise(vrv, vt, vr);
                    let rv =
                        self.user_call(sig.ll_name, vec![recv, v.clone()], Ty::Void, Repr::Int);
                    let _ = rv;
                    return Ok((RValue::Use(v), want, Repr::F64));
                }
                if let Some(st) = crate::api::setter_on(t.inner(), prop) {
                    let sig = st.sig(t.inner());
                    let want = sig.params.first().cloned().unwrap_or(Ty::Str);
                    let (orv, ot, or_) = self.expr(&m.object)?;
                    let recv = self.materialise(orv, ot, or_);
                    let crate::api::Lower::Rt(name, spec) = st.lower else {
                        return err(self.file, a.span,
                            format!("`{prop}` is declared but not implemented yet"));
                    };
                    // `url.pathname += "/"`: the getter's answer, the
                    // operator, and the setter, the receiver read once.
                    if a.operator != AssignmentOperator::Assign {
                        let Some(getter) = crate::api::property_on(t.inner(), prop) else {
                            return err(self.file, a.span, format!("`{prop}` has a setter and no getter to read it with"));
                        };
                        let held = self.api_signature(getter, t.inner(), a.span)?.ret;
                        let owner = t.inner().clone();
                        return self.through_accessor(
                            a,
                            (want, Repr::F64),
                            &mut |b| b.member_value(recv.clone(), &owner, prop, &held),
                            &mut |b, v| {
                                let args = b.table_args(
                                    spec,
                                    std::slice::from_ref(&v),
                                    1,
                                    Some(&recv),
                                    Some(&owner),
                                    a.span,
                                    (st.surface, st.name),
                                    &Ty::Void,
                                )?;
                                let rv = b.rt_call(name, args, Ty::Void, Repr::Int);
                                b.emit(StmtKind::Eval(rv));
                                Ok(())
                            },
                        );
                    }
                    let (vrv, vt, vr) = self.expr_as(&a.right, &want, Repr::F64)?;
                    let v = self.materialise(vrv, vt, vr);
                    // Through the spec rather than as `(receiver, value)`. A
                    // setter may pass a constant the source never wrote,
                    // which `ws.onmessage = f` does: it is the same
                    // registration `addEventListener` is, in the mode that
                    // replaces the last assignment rather than adding to it.
                    let args = self.table_args(
                        spec,
                        std::slice::from_ref(&v),
                        1,
                        Some(&recv),
                        Some(t.inner()),
                        a.span,
                        (st.surface, st.name),
                        &Ty::Void,
                    )?;
                    let rv = self.rt_call(name, args, Ty::Void, Repr::Int);
                    self.emit(StmtKind::Eval(rv));
                    return Ok((RValue::Use(v), want, Repr::F64));
                }
            }
        }
        // A record's store is a call rather than a place: the key decides
        // where the value goes and the table may have to grow, neither of
        // which an address computed up front can express.
        let object = computed_target(&a.left).map(|m| &m.object)
            .or_else(|| static_target(&a.left).map(|m| &m.object));
        if let Some(object) = object {
            let obj_ty = self.node_ty_opt(object.node_id()).map(|t| t.inner().clone());
            if let Some(Ty::Dict(v)) = obj_ty {
                let (orv, ot, or_) = self.expr(object)?;
                let d = self.materialise(orv, ot, or_);
                let k = if let Some(m) = computed_target(&a.left) {
                    self.dict_key_of(&m.expression)?
                } else {
                    let m = static_target(&a.left).expect("a dictionary member target");
                    crate::build::lower::dict::DictKey::Str(Operand::Const(Const::Str(
                        self.intern(m.property.name.as_str()),
                    )))
                };
                if a.operator == AssignmentOperator::Assign {
                    let k = self.snapshot_dict_key(k, self.rest_impure(std::iter::once(Some(&a.right))));
                    let (vrv, vt, vr) = self.expr_as(&a.right, &v, Repr::F64)?;
                    let val = self.materialise(vrv, vt, vr);
                    self.dict_set_key_at(d, k, val.clone(), &v, a.span)?;
                    return Ok((RValue::Use(val), (*v).clone(), Repr::F64));
                }
                // `(groups[k] ??= []).push(x)`: the entry is read once as
                // what a read answers, the right side runs only on the branch
                // that stores, and what the expression is worth is what the
                // entry holds afterwards.
                if matches!(a.operator, AssignmentOperator::LogicalAnd | AssignmentOperator::LogicalOr | AssignmentOperator::LogicalNullish) {
                    return self.dict_logical(a, d, k, &v, discard);
                }
                // `m[k] += 1`, which is a read and a write rather than a
                // place: the key decides where the value goes and the table
                // may have to grow, so there is no address to hold across the
                // arithmetic. What makes it one statement rather than two the
                // program wrote is that the object and the key are evaluated
                // once, which is what JavaScript promises and what `m[f()] +=
                // 1` can see.
                let (val, ty, repr) = self.dict_rmw(a, d, k, &v)?;
                return Ok((RValue::Use(val), ty, repr));
            }
            // Assigning to a named property of a `Ty::Sum`: dispatch over the
            // sum arms that declare `prop` (e.g. JS `attribute.buffer = ...`
            // where `attribute` is `Buffer | number[] | Attribute`).
            if let Some(m) = static_target(&a.left)
                && matches!(obj_ty, Some(Ty::Sum(_)))
                && a.operator == AssignmentOperator::Assign
            {
                let prop = m.property.name.as_str();
                let (orv, ot, or_) = self.expr(&m.object)?;
                let recv = self.materialise(orv, ot.clone(), or_);
                let (vrv, vt, vr) = self.expr(&a.right)?;
                let val = self.materialise(vrv, vt.clone(), vr);
                let val_for_arms = val.clone();
                let vt_for_arms = vt.clone();
                let (rv, _, _) = self.dispatch_members(recv, ot.inner(), Ty::Void, Repr::Int, m.span, |b, member_val, member| {
                    match member.inner() {
                        Ty::Shape(si) => {
                            if let Some((index, f)) = b.a.shapes[*si as usize].field(prop).map(|(i, f)| (i, f.clone()))
                                && let Some(base) = member_val.local()
                            {
                                let (conv, _, _) = b.convert(RValue::Use(val_for_arms.clone()), vt_for_arms.clone(), vr, &f.ty, f.repr);
                                let place = Place::Field { base, index: index as u32, owner: FieldOwner::Shape(*si) };
                                b.store_into(&place, conv, &f.ty, f.repr);
                            }
                        }
                        Ty::Iface(si) => {
                            if let Some((_, f)) = b.a.shapes[*si as usize].field(prop).map(|(i, f)| (i, f.clone())) {
                                let (conv, ct, cr) = b.convert(RValue::Use(val_for_arms.clone()), vt_for_arms.clone(), vr, &f.ty, Repr::F64);
                                let stored = b.materialise(conv, ct, cr);
                                b.member_store(member_val, &member, prop, &f.ty, stored)?;
                            } else {
                                let (conv, ct, cr) = b.convert(RValue::Use(val_for_arms.clone()), vt_for_arms.clone(), vr, &Ty::Unknown, Repr::F64);
                                let stored = b.materialise(conv, ct, cr);
                                b.view_property_set(member_val, *si, prop, stored);
                            }
                        }
                        Ty::Class(c) => {
                            if let Some((index, f)) = b.a.classes.get(c).and_then(|ci| ci.field(prop)).map(|(i, f)| (i, f.clone()))
                                && let Some(base) = member_val.local()
                            {
                                let (conv, _, _) = b.convert(RValue::Use(val_for_arms.clone()), vt_for_arms.clone(), vr, &f.ty, f.repr);
                                let place = Place::Field { base, index: index as u32, owner: FieldOwner::Class(c.clone()) };
                                b.store_into(&place, conv, &f.ty, f.repr);
                            }
                        }
                        Ty::Dict(dv) => {
                            let dv = (**dv).clone();
                            let k = Operand::Const(Const::Str(b.intern(prop)));
                            let (conv, ct, cr) = b.convert(RValue::Use(val_for_arms.clone()), vt_for_arms.clone(), vr, &dv, Repr::F64);
                            let stored = b.materialise(conv, ct, cr);
                            b.dict_set_at(member_val, k, stored, &dv);
                        }
                        _ => {}
                    }
                    Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::Int))
                })?;
                self.emit(StmtKind::Eval(rv));
                if discard {
                    return Ok(discarded());
                }
                let want = self.node_ty(a.node_id());
                let wr = self.node_repr(a.node_id());
                return Ok(self.convert(RValue::Use(val), vt, vr, &want, wr));
            }
        }
        // A typed array is fixed length, so a store outside it is dropped: it
        // neither grows the array the way `Array` does nor traps the way a
        // checked read does. The right hand side is still evaluated, because
        // `a[9] = f()` calls `f`, and the expression still yields it
        // untruncated, because that is the value node hands back.
        if let Some(m) = computed_target(&a.left)
            && a.operator == AssignmentOperator::Assign
            && let Some(name) = self.a.function_any_keys.get(&m.node_id()).cloned()
        {
            let function = self.closure_under_any(&m.object)?;
            let (rv, t, r) = self.expr(&a.right)?;
            let value = self.materialise(rv, t.clone(), r);
            self.function_property_set(function, &name, RValue::Use(value.clone()), t.clone(), r);
            return Ok((RValue::Use(value), t, r));
        }
        if let Some(m) = computed_target(&a.left) {
            let raw_obj_ty = self.node_ty_opt(m.object.node_id());
            let obj_ty = raw_obj_ty.as_ref().map(|t| t.inner().clone());
            // Dynamic index write `obj[k] = v` on a `Ty::Indexed` value (view or
            // open class/shape): route non-declared keys through the dynamic
            // index-write path.
            if let Some(raw_ot) = &raw_obj_ty
                && let Ty::Indexed { object, .. } = raw_ot.peel_opt()
            {
                let inner_obj = object.inner().clone();
                let can_write = match &inner_obj {
                    Ty::Iface(_) => true,
                    Ty::Class(cname) => crate::infer::class_rest_slot(self.a, cname).is_some(),
                    Ty::Shape(si) => crate::infer::shape_rest_slot(self.a, *si).is_some(),
                    _ => false,
                };
                let declared_static = match self.a.index_plan(self.scope, m.expression.node_id()) {
                    Some(crate::infer::IndexKey::Named(name)) => match &inner_obj {
                        Ty::Iface(view) => self.a.shapes.get(*view as usize).is_some_and(|s| s.field(name).is_some()),
                        Ty::Class(cname) => {
                            self.a.classes.get(cname).is_some_and(|c| c.field(name).is_some() || c.setters.contains_key(name))
                        }
                        Ty::Shape(si) => self.a.shapes.get(*si as usize).is_some_and(|s| s.field(name).is_some()),
                        _ => false,
                    },
                    Some(crate::infer::IndexKey::Set(_)) => true,
                    _ => false,
                };
                if can_write && !declared_static {
                    fn write_indexed<'a>(
                        b: &mut Builder<'a>,
                        inner_obj: &Ty,
                        recv: &Operand,
                        key: Operand,
                        val: Operand,
                        span: Span,
                    ) -> R<()> {
                        match inner_obj {
                            Ty::Iface(view) => {
                                b.view_index_set(recv.clone(), *view, key, val);
                                Ok(())
                            }
                            Ty::Class(cname) => b.store_named(recv, &FieldOwner::Class(cname.clone()), key, val, span),
                            Ty::Shape(si) => b.store_named(recv, &FieldOwner::Shape(*si), key, val, span),
                            _ => unreachable!(),
                        }
                    }
                    let (orv, ot, or_) = self.expr(&m.object)?;
                    let recv = self.materialise(orv, ot.clone(), or_);
                    let (krv, kt, kr) = self.expr(&m.expression)?;
                    let key_raw = self.materialise(krv, kt.clone(), kr);
                    let key = self.to_string_op(key_raw, &kt, kr, m.expression.span())?;
                    if a.operator == AssignmentOperator::Assign {
                        let (vrv, vt, vr) = self.expr_as(&a.right, &Ty::Unknown, Repr::F64)?;
                        let val = self.materialise(vrv, vt, vr);
                        write_indexed(self, &inner_obj, &recv, key, val.clone(), a.span)?;
                        if discard {
                            return Ok(discarded());
                        }
                        let ty = self.node_ty(a.node_id());
                        let repr = self.node_repr(a.node_id());
                        return Ok(self.convert(RValue::Use(val), Ty::Unknown, Repr::F64, &ty, repr));
                    }
                    let recv_r = recv.clone();
                    let key_r = key.clone();
                    let span = a.span;
                    return self.through_accessor(
                        a,
                        (Ty::Unknown, Repr::F64),
                        &mut |b| {
                            if let Ty::Iface(view) = &inner_obj {
                                let rv = b.view_index_get(recv_r.clone(), *view, key_r.clone());
                                return Ok((rv, Ty::Unknown, Repr::F64));
                            }
                            let getter = b.property_getter(&ot)?;
                            let rv = b.user_call(
                                getter,
                                vec![recv_r.clone(), key_r.clone(), Operand::Const(Const::Int(1))],
                                Ty::Unknown,
                                Repr::F64,
                            );
                            Ok((rv, Ty::Unknown, Repr::F64))
                        },
                        &mut |b, v| write_indexed(b, &inner_obj, &recv, key.clone(), v, span),
                    );
                }
            }
            // Dynamic index write `obj[k] = v` on an `open` class: check
            // declared fields/setters first, then store in `class_rest_slot`.
            if let Some(Ty::Class(cname)) = &obj_ty
                && crate::infer::class_rest_slot(self.a, cname).is_some()
            {
                let declared_static = match self.a.index_plan(self.scope, m.expression.node_id()) {
                    Some(crate::infer::IndexKey::Named(name)) => {
                        self.a.classes.get(cname).is_some_and(|c| c.field(name).is_some() || c.setters.contains_key(name))
                    }
                    Some(crate::infer::IndexKey::Set(_)) => true,
                    _ => false,
                };
                if !declared_static {
                    let cname = cname.clone();
                    let (orv, ot, or_) = self.expr(&m.object)?;
                    let recv = self.materialise(orv, ot.clone(), or_);
                    let (krv, kt, kr) = self.expr(&m.expression)?;
                    let key_raw = self.materialise(krv, kt.clone(), kr);
                    let key = self.to_string_op(key_raw, &kt, kr, m.expression.span())?;
                    if a.operator == AssignmentOperator::Assign {
                        let (vrv, vt, vr) = self.expr_as(&a.right, &Ty::Unknown, Repr::F64)?;
                        let val = self.materialise(vrv, vt, vr);
                        self.store_named(&recv, &FieldOwner::Class(cname), key, val.clone(), a.span)?;
                        if discard {
                            return Ok(discarded());
                        }
                        let ty = self.node_ty(a.node_id());
                        let repr = self.node_repr(a.node_id());
                        return Ok(self.convert(RValue::Use(val), Ty::Unknown, Repr::F64, &ty, repr));
                    }
                    let recv_r = recv.clone();
                    let key_r = key.clone();
                    let span = a.span;
                    return self.through_accessor(
                        a,
                        (Ty::Unknown, Repr::F64),
                        &mut |b| {
                            let getter = b.property_getter(&ot)?;
                            let rv = b.user_call(getter, vec![recv_r.clone(), key_r.clone(), Operand::Const(Const::Int(1))], Ty::Unknown, Repr::F64);
                            Ok((rv, Ty::Unknown, Repr::F64))
                        },
                        &mut |b, v| {
                            b.store_named(&recv, &FieldOwner::Class(cname.clone()), key.clone(), v, span)
                        },
                    );
                }
            }
            if let Some(Ty::TypedArray(prim)) = obj_ty {
                let node = a.node_id();
                let want = self.node_ty(node);
                let wr = self.node_repr(node);
                if a.operator == AssignmentOperator::Assign {
                    let (base, idx, in_range) = self.typed_index_parts(m)?;
                    // The value is held the way the source wrote it and
                    // narrowed only on its way into the payload, so
                    // `b[0] = 3.7` stores 3 and answers 3.7, which is the
                    // pair node gives. Narrowing first answered 3 twice.
                    let rr = self.node_repr(a.right.node_id());
                    let (vrv, vt, vr) = self.expr_as(&a.right, &prim.elem_ty(), rr)?;
                    let v = self.materialise(vrv, vt.clone(), vr);
                    let stored = self.to_elem(prim, v.clone());
                    let place = Place::Index { base, index: Box::new(idx) };
                    match in_range {
                        None => self.emit(StmtKind::Assign(place, RValue::Use(stored))),
                        Some(cond) => {
                            let store = self.fresh();
                            let join = self.fresh();
                            self.terminate(Term::If { cond, then: store, else_: join });
                            self.start(store);
                            self.emit(StmtKind::Assign(place, RValue::Use(stored)));
                            self.terminate(Term::Goto(join));
                            self.start(join);
                        }
                    }
                    return Ok(self.convert(RValue::Use(v), vt, vr, &want, wr));
                }

                if matches!(
                    a.operator,
                    AssignmentOperator::LogicalAnd | AssignmentOperator::LogicalOr | AssignmentOperator::LogicalNullish
                ) {
                    return self.typed_index_logical(a, m, prim, (want, wr));
                }
                let bin = compound_binop(a.operator);
                let (rv, t, r) = self.typed_index_rmw(m, prim, bin, Some(&a.right), false)?;
                return Ok(self.convert(rv, t, r, &want, wr));
            }
            if let Some(Ty::Sum(u)) = obj_ty
                && let Some(elem_ty) = crate::ty::typed_array_union_elem(&self.a.sums[u as usize].members)
            {
                let node = a.node_id();
                let want = self.node_ty(node);
                let wr = self.node_repr(node);
                if a.operator == AssignmentOperator::Assign {
                    let of = Ty::Sum(u);
                    let members = self.a.sums[u as usize].members.clone();
                    let (orv, ot, or_) = self.expr(&m.object)?;
                    let o = self.materialise(orv, ot, or_);
                    let (irv, it, ir) = self.expr(&m.expression)?;
                    let num = it.is_num();
                    let raw_idx = self.materialise(irv, it, ir);
                    let whole = (ir == Repr::F64 && num).then(|| raw_idx.clone());
                    let idx = self.to_int(raw_idx);
                    let rr = self.node_repr(a.right.node_id());
                    let (vrv, vt, vr) = self.expr_as(&a.right, &elem_ty, rr)?;
                    let v = self.materialise(vrv, vt.clone(), vr);
                    let join = self.fresh();
                    let tag = self.into_temp(RValue::SumTag(o.clone()), Ty::Num, Repr::Int);
                    let mut arms: Vec<(Const, BlockId)> = Vec::new();
                    let mut plan: Vec<(BlockId, Ty, Option<crate::ty::Prim>)> = Vec::new();
                    for member in &members {
                        let prim = match member {
                            Ty::TypedArray(p) => Some(*p),
                            Ty::Array(_) => None,
                            _ => continue,
                        };
                        let Some((_, t)) = self.a.slot_of(&of, member) else { continue };
                        let b = self.fresh();
                        arms.push((Const::Int(i64::from(t)), b));
                        plan.push((b, member.clone(), prim));
                    }
                    let default = self.fresh();
                    self.terminate(Term::Switch { scrutinee: tag, arms, default });
                    for (b, member, prim) in plan {
                        self.start(b);
                        let arr_elem = match &member {
                            Ty::Array(e) => Some((**e).clone()),
                            _ => None,
                        };
                        let held = self.into_temp(self.sum_get(&of, &member, o.clone()), member, Repr::F64);
                        let base = held.local().expect("`into_temp` answers a local");
                        let nonneg = self.into_temp(
                            RValue::Binary(BinOp::Ge, idx.clone(), Operand::Const(Const::Int(0))),
                            Ty::Bool,
                            Repr::Int,
                        );
                        let mut in_range = if prim.is_some() {
                            let len = self.into_temp(RValue::Len(held.clone()), Ty::Num, Repr::Int);
                            let below = self.into_temp(RValue::Binary(BinOp::Lt, idx.clone(), len), Ty::Bool, Repr::Int);
                            self.into_temp(RValue::Binary(BinOp::BitAnd, nonneg, below), Ty::Bool, Repr::Int)
                        } else {
                            nonneg
                        };
                        if let Some(w) = whole.clone() {
                            let ok = self.integral(w, Repr::F64);
                            in_range =
                                self.into_temp(RValue::Binary(BinOp::BitAnd, in_range, ok), Ty::Bool, Repr::Int);
                        }
                        let do_store = self.fresh();
                        self.terminate(Term::If { cond: in_range, then: do_store, else_: join });
                        self.start(do_store);
                        let stored = match prim {
                            Some(p) => RValue::Use(self.to_elem(p, v.clone())),
                            None => {
                                self.ensure_capacity(held, idx.clone());
                                let et = arr_elem.expect("array arm");
                                let er = self.elem_r(&et);
                                self.convert(RValue::Use(v.clone()), vt.clone(), vr, &et, er).0
                            }
                        };
                        self.emit(StmtKind::Assign(
                            Place::Index { base, index: Box::new(idx.clone()) },
                            stored,
                        ));
                        self.terminate(Term::Goto(join));
                    }
                    self.start(default);
                    let invalid = self.rt_call("ts_unknown_cast", vec![], Ty::Void, Repr::Int);
                    self.emit(StmtKind::Eval(invalid));
                    self.terminate(Term::Unreachable);
                    self.start(join);
                    return Ok(self.convert(RValue::Use(v), vt, vr, &want, wr));
                }
                if elem_ty == Ty::Num {
                    let bin = compound_binop(a.operator);
                    let (rv, t, r) = self.typed_union_index_rmw(m, u, bin, Some(&a.right), false)?;
                    return Ok(self.convert(rv, t, r, &want, wr));
                }
            }
        }
        // An element of an array read before it is written, which every
        // operator but `=` does: the read comes first and the growing after.
        //
        // Through an `xs[i]!` as well, which is how the target is written
        // wherever an index read may be absent and says nothing at run time.
        let element = match &a.left {
            AssignmentTarget::ComputedMemberExpression(m) => Some((&**m, a.left.node_id())),
            AssignmentTarget::TSNonNullExpression(n) => match &n.expression {
                Expression::ComputedMemberExpression(m) => Some((&**m, m.node_id())),
                _ => None,
            },
            _ => None,
        }
        .filter(|(m, _)| {
            a.operator != AssignmentOperator::Assign
                && matches!(self.node_ty(m.object.node_id()).inner(), Ty::Array(_))
        });
        let (place, ty, repr) = match element {
            Some((m, node)) => self.index_place_growing(m, node, false)?,
            None => self.target_place(&a.left)?,
        };
        // Whether the element is there at all, where it may not be.
        let inside = match (&place, element) {
            (Place::Index { base, index }, Some(_)) => {
                let array = Operand::Copy(Place::Local(*base));
                let len = self.into_temp(RValue::Len(array.clone()), Ty::Num, Repr::Int);
                let cond = self.into_temp(RValue::Binary(BinOp::Lt, (**index).clone(), len), Ty::Bool, Repr::Int);
                Some((cond, array, (**index).clone()))
            }
            _ => None,
        };

        let elem_store = matches!(place, Place::Index { .. });
        let rv = match a.operator {
            AssignmentOperator::Assign if elem_store => {
                let (rv, vt, vr) = self.elem_as(&a.right, &ty, repr)?;
                match &place {
                    Place::Index { base, .. } if matches!(ty, Ty::Class(_)) => {
                        let value = self.materialise(rv, vt, vr);
                        let written = self.node_ty(a.right.node_id());
                        self.covariant_guard(&Operand::Copy(Place::Local(*base)), &ty, &value, Some(&written));
                        RValue::Use(value)
                    }
                    _ => rv,
                }
            }
            // `acc = acc + x` is what a string built in a loop looks like, and
            // the runtime can append to the buffer rather than build a rope
            // node over it, because the value being read is the one this
            // statement is about to overwrite.
            AssignmentOperator::Assign if ty == Ty::Str && self.appends_to(&place, &a.right) => {
                let mut leaves = Vec::new();
                self.concat_leaves(&a.right, &mut leaves);
                let parts = self.concat_operands(&leaves)?;
                RValue::AppendN(parts)
            }
            // An assignment worth a narrower type than the place holds, which
            // infer gives a binding wider than its right side: the value is
            // built at that type, stored converted, and handed on as it was.
            AssignmentOperator::Assign
                if !discard
                    && matches!(&a.left, AssignmentTarget::AssignmentTargetIdentifier(_))
                    && self.node_ty(a.node_id()) != ty =>
            {
                let want = self.node_ty(a.node_id());
                let wr = self.node_repr(a.node_id());
                let (vrv, vt, vr) = self.expr_as(&a.right, &want, wr)?;
                let value = self.materialise(vrv, vt.clone(), vr);
                let (stored, _, _) = self.convert(RValue::Use(value.clone()), vt.clone(), vr, &ty, repr);
                self.store_into(&place, stored, &ty, repr);
                return Ok((RValue::Use(value), vt, vr));
            }
            AssignmentOperator::Assign => self.expr_as(&a.right, &ty, repr)?.0,
            // The target is read once, and the right hand side is evaluated
            // only on the branch that stores, so `a[f()] ??= g()` calls `f`
            // once and `g` only when it stores.
            AssignmentOperator::LogicalAnd
            | AssignmentOperator::LogicalOr
            | AssignmentOperator::LogicalNullish
                if inside.is_some() =>
            {
                let (within, array, index) = inside.expect("tested by the guard");
                let node = a.node_id();
                let want = self.node_ty(node);
                let wr = self.node_repr(node);
                let out = (!discard).then(|| self.temp(want.clone(), wr));
                let (read, store, join) = (self.fresh(), self.fresh(), self.fresh());
                // Past the end is `undefined`: nullish and falsy, so `??=` and
                // `||=` store there and `&&=` leaves the array as long as it
                // was.
                let absent = if a.operator == AssignmentOperator::LogicalAnd { join } else { store };
                if let Some(out) = out {
                    self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(zero_of(&want, wr))));
                }
                self.terminate(Term::If { cond: within, then: read, else_: absent });
                self.start(read);
                // A slot the array was padded with holds no pointer, which is
                // `undefined` for an element that is one, so the read is of
                // the element or nothing whatever its type says.
                let held = if !ty.is_opt() && crate::own::table::runtime_counts(&ty) { ty.clone().opt() } else { ty.clone() };
                let old = self.into_temp(RValue::Load(place.clone()), held.clone(), repr);
                let cond = if a.operator == AssignmentOperator::LogicalNullish {
                    self.is_nullish(old.clone(), &held)
                } else {
                    self.truthy(old.clone(), &held)
                };
                if let Some(out) = out {
                    let (rv, _, _) = self.convert(RValue::Use(old), held, repr, &want, wr);
                    self.emit(StmtKind::Assign(Place::Local(out), rv));
                }
                if a.operator == AssignmentOperator::LogicalOr {
                    self.terminate(Term::If { cond, then: join, else_: store });
                } else {
                    self.terminate(Term::If { cond, then: store, else_: join });
                }
                self.start(store);
                let (rrv, rt, rr) = self.expr_as(&a.right, &ty, repr)?;
                let value = self.materialise(rrv, rt.clone(), rr);
                self.ensure_capacity(array, index);
                self.store_into(&place, RValue::Use(value.clone()), &ty, repr);
                if let Some(out) = out {
                    let (rv, _, _) = self.convert(RValue::Use(value), rt, rr, &want, wr);
                    self.emit(StmtKind::Assign(Place::Local(out), rv));
                }
                self.terminate(Term::Goto(join));
                self.start(join);
                return match out {
                    Some(out) => Ok((RValue::Use(Operand::Copy(Place::Local(out))), want, wr)),
                    None => Ok(discarded()),
                };
            }
            AssignmentOperator::LogicalAnd
            | AssignmentOperator::LogicalOr
            | AssignmentOperator::LogicalNullish => {
                let old = self.into_temp(RValue::Load(place.clone()), ty.clone(), repr);
                let store_when_true = a.operator != AssignmentOperator::LogicalOr;
                let cond = if a.operator == AssignmentOperator::LogicalNullish {
                    self.is_nullish(old, &ty)
                } else {
                    self.truthy(old, &ty)
                };
                let store = self.fresh();
                let join = self.fresh();
                if store_when_true {
                    self.terminate(Term::If { cond, then: store, else_: join });
                } else {
                    self.terminate(Term::If { cond, then: join, else_: store });
                }
                self.start(store);
                let (rrv, _, _) = self.expr_as(&a.right, &ty, repr)?;
                self.store_into(&place, rrv, &ty, repr);
                self.terminate(Term::Goto(join));
                self.start(join);
                if discard {
                    return Ok(discarded());
                }
                let node = a.node_id();
                let want = self.node_ty(node);
                let wr = self.node_repr(node);
                return Ok(self.convert(RValue::Load(place), ty, repr, &want, wr));
            }
            _ => {
                // Keep the append optimisation while sharing the arithmetic
                // and coercions with property and dictionary assignments.
                if a.operator == AssignmentOperator::Addition && ty == Ty::Str
                    && matches!(place, Place::Local(_)) && self.pure_expr(&a.right)
                {
                    let (rrv, rt, rr) = self.expr(&a.right)?;
                    let r = self.materialise(rrv, rt.clone(), rr);
                    let r = self.addend_string(r, &rt, rr, a.right.span())?;
                    let rv = RValue::AppendN(vec![Operand::Copy(place.clone()), r]);
                    self.emit(StmtKind::Assign(place.clone(), rv));
                    return Ok((RValue::Use(Operand::Copy(place)), ty, repr));
                }
                let old = match &inside {
                    // `xs[xs.length] += 1` adds to `undefined` and stores the
                    // NaN that is; read after growing it added to the zero the
                    // array was padded with. A string is the other element
                    // `+=` takes, and the word is what it appends to.
                    //
                    // An element held as an integer has no NaN to be, so that
                    // array keeps the padded zero, as its holes do.
                    Some((within, _, _)) if absent_readable(&ty, repr) => {
                        let old = self.temp(ty.clone(), repr);
                        let (read, gone, join) = (self.fresh(), self.fresh(), self.fresh());
                        self.terminate(Term::If { cond: within.clone(), then: read, else_: gone });
                        self.start(read);
                        self.emit(StmtKind::Assign(Place::Local(old), RValue::Load(place.clone())));
                        self.terminate(Term::Goto(join));
                        self.start(gone);
                        let absent = if ty == Ty::Str {
                            Operand::Const(Const::Str(self.intern("undefined")))
                        } else {
                            Operand::Const(Const::F64(f64::NAN.to_bits()))
                        };
                        let (rv, _, _) = self.convert(RValue::Use(absent), ty.clone(), Repr::F64, &ty, repr);
                        self.emit(StmtKind::Assign(Place::Local(old), rv));
                        self.terminate(Term::Goto(join));
                        self.start(join);
                        Operand::Copy(Place::Local(old))
                    }
                    Some((_, array, index)) => {
                        self.ensure_capacity(array.clone(), index.clone());
                        self.into_temp(RValue::Load(place.clone()), ty.clone(), repr)
                    }
                    None => self.into_temp(RValue::Load(place.clone()), ty.clone(), repr),
                };
                let (value, vt, vr) = self.compound_value(a, old, &ty, repr, &ty, repr)?;
                let (stored, _, _) = self.convert(RValue::Use(value.clone()), vt.clone(), vr, &ty, repr);
                if let Some((_, array, index)) = &inside
                    && absent_readable(&ty, repr)
                {
                    self.ensure_capacity(array.clone(), index.clone());
                }
                self.store_into(&place, stored, &ty, repr);
                return if discard { Ok(discarded()) } else { Ok((RValue::Use(value), vt, vr)) };
            }
        };
        self.store_into(&place, rv, &ty, repr);
        if discard {
            return Ok(discarded());
        }
        // What was stored, read back. A local is named as it is; anywhere
        // else is a load, which is a value of its own to whoever takes it:
        // `return (index.aliases = aliases)` named the field itself as what
        // it returned, so the caller released a reference the object held.
        match place {
            Place::Local(_) => Ok((RValue::Use(Operand::Copy(place)), ty, repr)),
            other => Ok((RValue::Load(other), ty, repr)),
        }
    }
}

/// How an assignment through an accessor reads what is there, and how it
/// hands the setter what it computed.
type AccessorRead<'x, B> = dyn FnMut(&mut B) -> R<(RValue, Ty, Repr)> + 'x;
type AccessorWrite<'x, B> = dyn FnMut(&mut B, Operand) -> R<()> + 'x;

/// Whether an element that is not there has a value `op=` can read in its
/// place: NaN for a number held as a double, the word for a string.
fn absent_readable(ty: &Ty, repr: Repr) -> bool {
    (ty.is_num() && repr == Repr::F64) || *ty == Ty::Str
}

impl<'a> Builder<'a> {
    fn dict_logical(
        &mut self,
        a: &'a AssignmentExpression<'a>,
        d: Operand,
        k: crate::build::lower::dict::DictKey,
        v: &Ty,
        discard: bool,
    ) -> R<(RValue, Ty, Repr)> {
        let held = v.clone().opt();
        let read = self.dict_get_key(d.clone(), k.clone(), v, held.clone(), Repr::F64, a.span)?;
        let old = self.into_temp(read, held.clone(), Repr::F64);
        let cond = if a.operator == AssignmentOperator::LogicalNullish {
            self.is_nullish(old.clone(), &held)
        } else {
            self.truthy(old.clone(), &held)
        };
        let node = a.node_id();
        let want = self.node_ty(node);
        let wr = self.node_repr(node);
        let out = (!discard).then(|| self.temp(want.clone(), wr));
        let (store, keep, join) = (self.fresh(), self.fresh(), self.fresh());
        if a.operator == AssignmentOperator::LogicalOr {
            self.terminate(Term::If { cond, then: keep, else_: store });
        } else {
            self.terminate(Term::If { cond, then: store, else_: keep });
        }
        self.start(store);
        let (rv, vt, vr) = self.expr_as(&a.right, v, Repr::F64)?;
        let value = self.materialise(rv, vt.clone(), vr);
        self.dict_set_key_at(d, k, value.clone(), v, a.span)?;
        if let Some(out) = out {
            let (rv, _, _) = self.convert(RValue::Use(value), vt, vr, &want, wr);
            self.emit(StmtKind::Assign(Place::Local(out), rv));
        }
        self.terminate(Term::Goto(join));
        self.start(keep);
        if let Some(out) = out {
            let (rv, _, _) = self.convert(RValue::Use(old), held, Repr::F64, &want, wr);
            self.emit(StmtKind::Assign(Place::Local(out), rv));
        }
        self.terminate(Term::Goto(join));
        self.start(join);
        match out {
            Some(out) => Ok((RValue::Use(Operand::Copy(Place::Local(out))), want, wr)),
            None => Ok(discarded()),
        }
    }

    /// The read, the operator and the write a compound assignment into a
    /// record is.
    fn dict_rmw(
        &mut self,
        a: &'a AssignmentExpression<'a>,
        d: Operand,
        k: crate::build::lower::dict::DictKey,
        v: &Ty,
    ) -> R<(Operand, Ty, Repr)> {
        let vty = v.clone();
        // Read as what a read answers, which is the value *or* `undefined`: a
        // key the table has not got is what `m[w] += 1` hits on the first turn
        // of a counting loop, and node answers NaN for it rather than leaving
        // the value alone. The conversion below is what turns it into one, and
        // it is the same conversion `Number(x)` is.
        let opt = vty.clone().opt();
        let read = self.dict_get_key(d.clone(), k.clone(), &vty, opt.clone(), Repr::F64, a.span)?;
        let old = self.into_temp(read, opt.clone(), Repr::F64);
        let (val, ty, repr) = self.compound_value(a, old, &opt, Repr::F64, &vty, Repr::F64)?;
        let (stored, st, sr) = self.convert(RValue::Use(val.clone()), ty.clone(), repr, v, Repr::F64);
        let stored = self.materialise(stored, st, sr);
        self.dict_set_key_at(d, k, stored, v, a.span)?;
        Ok((val, ty, repr))
    }

    /// The base class's accessors a `super.v` names: the getter where there is
    /// one, and the setter a write needs.
    pub(in crate::build) fn super_accessors(
        &mut self, m: &'a StaticMemberExpression<'a>,
    ) -> R<(Option<crate::infer::FnSig>, crate::infer::FnSig)> {
        let prop = m.property.name.as_str();
        let Some(cls) = self.body.self_class.clone() else {
            return err(self.file, m.span, "`super` outside a class");
        };
        let Some(base) = self.a.classes.get(&cls).and_then(|i| i.base.clone()) else {
            return err(self.file, m.span, format!("`{cls}` has no base class"));
        };
        let info = &self.a.classes[&base];
        let Some(setter) = info.setters.get(prop).cloned() else {
            return err(self.file, m.span, format!("`{base}` has no setter `{prop}`"));
        };
        Ok((info.getters.get(prop).cloned(), setter))
    }

    /// `this`, which is what a `super` accessor is called on.
    pub(in crate::build) fn super_receiver(&mut self, m: &'a StaticMemberExpression<'a>) -> R<Operand> {
        if self.detached {
            return Err(Self::detached_refusal(self.file, m.span, "`super`"));
        }
        let Some(this) = self.this_local else {
            return err(self.file, m.span, "`super` outside a method");
        };
        Ok(Operand::Copy(Place::Local(this)))
    }

    /// An assignment through a setter: the right side for `=`, and for every
    /// other operator what the getter answers combined with it, read once.
    /// A logical operator calls the setter only where its test says to, and
    /// answers what was read where it does not.
    fn through_accessor(
        &mut self,
        a: &'a AssignmentExpression<'a>,
        (want, wr): (Ty, Repr),
        read: &mut AccessorRead<'_, Self>,
        write: &mut AccessorWrite<'_, Self>,
    ) -> R<(RValue, Ty, Repr)> {
        match a.operator {
            AssignmentOperator::Assign => {
                let (vrv, vt, vr) = self.expr_as(&a.right, &want, wr)?;
                let v = self.materialise(vrv, vt, vr);
                write(self, v.clone())?;
                Ok((RValue::Use(v), want, wr))
            }
            AssignmentOperator::LogicalAnd | AssignmentOperator::LogicalOr | AssignmentOperator::LogicalNullish => {
                let (orv, ot, or_) = read(self)?;
                let old = self.materialise(orv, ot.clone(), or_);
                let out = self.temp(want.clone(), wr);
                let (rv, _, _) = self.convert(RValue::Use(old.clone()), ot.clone(), or_, &want, wr);
                self.emit(StmtKind::Assign(Place::Local(out), rv));
                let cond = if a.operator == AssignmentOperator::LogicalNullish {
                    self.is_nullish(old, &ot)
                } else {
                    self.truthy(old, &ot)
                };
                let (store, join) = (self.fresh(), self.fresh());
                let (on_true, on_false) =
                    if a.operator == AssignmentOperator::LogicalOr { (join, store) } else { (store, join) };
                self.terminate(Term::If { cond, then: on_true, else_: on_false });
                self.start(store);
                let (vrv, vt, vr) = self.expr_as(&a.right, &want, wr)?;
                let v = self.materialise(vrv, vt, vr);
                write(self, v.clone())?;
                self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(v)));
                self.terminate(Term::Goto(join));
                self.start(join);
                Ok((RValue::Use(Operand::Copy(Place::Local(out))), want, wr))
            }
            _ => {
                let (orv, ot, or_) = read(self)?;
                let old = self.materialise(orv, ot.clone(), or_);
                let (value, vt, vr) = self.compound_value(a, old, &ot, or_, &want, wr)?;
                let (srv, st, sr) = self.convert(RValue::Use(value.clone()), vt.clone(), vr, &want, wr);
                let stored = self.materialise(srv, st, sr);
                write(self, stored)?;
                Ok((RValue::Use(value), vt, vr))
            }
        }
    }

    /// `a.length = n`, which truncates or extends the array. It is a call:
    /// shrinking releases what the cut-off slots held, and a length that is
    /// not a whole number below 2^32 is a `RangeError`. The operators that
    /// read first read the length, and the logical ones store only where the
    /// length says so, `??=` never, a length being a number.
    fn assign_array_length(
        &mut self, a: &'a AssignmentExpression<'a>, m: &'a StaticMemberExpression<'a>, discard: bool,
    ) -> R<(RValue, Ty, Repr)> {
        let (orv, ot, or_) = self.expr(&m.object)?;
        let array = self.materialise(orv, ot, or_);
        let node = a.node_id();
        let want = self.node_ty(node);
        let wr = self.node_repr(node);
        let logical = matches!(
            a.operator,
            AssignmentOperator::LogicalAnd | AssignmentOperator::LogicalOr | AssignmentOperator::LogicalNullish
        );
        if logical {
            let len = self.into_temp(RValue::Len(array.clone()), Ty::Num, Repr::Int);
            let out = self.temp(want.clone(), wr);
            let (rv, _, _) = self.convert(RValue::Use(len.clone()), Ty::Num, Repr::Int, &want, wr);
            self.emit(StmtKind::Assign(Place::Local(out), rv));
            if a.operator == AssignmentOperator::LogicalNullish {
                return Ok((RValue::Use(Operand::Copy(Place::Local(out))), want, wr));
            }
            let empty = self.into_temp(
                RValue::Binary(BinOp::Eq, len, Operand::Const(Const::Int(0))),
                Ty::Bool,
                Repr::Int,
            );
            let (store, join) = (self.fresh(), self.fresh());
            let (on_empty, on_full) =
                if a.operator == AssignmentOperator::LogicalOr { (store, join) } else { (join, store) };
            self.terminate(Term::If { cond: empty, then: on_empty, else_: on_full });
            self.start(store);
            let (vrv, vt, vr) = self.expr_as(&a.right, &Ty::Num, Repr::F64)?;
            let value = self.materialise(vrv, vt.clone(), vr);
            let call = self.rt_call("ts_array_set_length", vec![array, value.clone()], Ty::Void, Repr::Int);
            self.emit(StmtKind::Eval(call));
            let (rv, _, _) = self.convert(RValue::Use(value), vt, vr, &want, wr);
            self.emit(StmtKind::Assign(Place::Local(out), rv));
            self.terminate(Term::Goto(join));
            self.start(join);
            return Ok((RValue::Use(Operand::Copy(Place::Local(out))), want, wr));
        }
        let (value, vt, vr) = if a.operator == AssignmentOperator::Assign {
            let (vrv, vt, vr) = self.expr_as(&a.right, &Ty::Num, Repr::F64)?;
            (self.materialise(vrv, vt.clone(), vr), vt, vr)
        } else {
            let len = self.into_temp(RValue::Len(array.clone()), Ty::Num, Repr::Int);
            self.compound_value(a, len, &Ty::Num, Repr::Int, &Ty::Num, Repr::F64)?
        };
        let (drv, dt, dr) = self.convert(RValue::Use(value.clone()), vt.clone(), vr, &Ty::Num, Repr::F64);
        let length = self.materialise(drv, dt, dr);
        let call = self.rt_call("ts_array_set_length", vec![array, length], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(call));
        if discard {
            return Ok(discarded());
        }
        Ok(self.convert(RValue::Use(value), vt, vr, &want, wr))
    }

    /// The arithmetic and coercions for every compound assignment. Callers
    /// capture the target and read it before evaluating the right side here;
    /// storage conversion is separate from the expression's numeric result.
    fn compound_value(
        &mut self, a: &'a AssignmentExpression<'a>, old: Operand,
        old_ty: &Ty, old_repr: Repr, value_ty: &Ty, value_repr: Repr,
    ) -> R<(Operand, Ty, Repr)> {
        let ty = match value_ty.inner() {
            Ty::BigInt => Ty::BigInt,
            Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) => Ty::Str,
            _ => Ty::Num,
        };
        let (rrv, rt, rr) = self.expr(&a.right)?;
        let right = self.materialise(rrv, rt.clone(), rr);
        // A side whose type does not say which addition this is: the sum is
        // what the two hold decides, read back as the target's type.
        let untyped = |t: &Ty| matches!(t.inner(), Ty::Unknown | Ty::Any | Ty::Sum(_));
        if a.operator == AssignmentOperator::Addition && (untyped(old_ty) || untyped(&rt)) {
            let sum = self.dynamic_add((old, old_ty.clone(), old_repr), (right, rt, rr), a.span)?;
            let (rv, t, r) = self.checked_narrow(RValue::Use(sum), Ty::Unknown, Repr::F64, value_ty)?;
            let (rv, t, r) = self.convert(rv, t, r, value_ty, value_repr);
            return Ok((self.materialise(rv, t.clone(), r), t, r));
        }
        let (rv, repr) = if ty == Ty::BigInt {
            let Some(op) = binary_of(a.operator) else {
                return err(self.file, a.span, format!(
                    "`{}` is not defined for a `bigint`", a.operator.as_str()));
            };
            (self.bigint_assign(op, old, right)?.0, Repr::F64)
        } else if ty == Ty::Str {
            if a.operator != AssignmentOperator::Addition {
                return err(self.file, a.span, format!(
                    "`{}` is not defined for a `string`", a.operator.as_str()));
            }
            let old = self.to_string_op(old, old_ty, old_repr, a.span)?;
            let right = self.addend_string(right, &rt, rr, a.right.span())?;
            (RValue::AppendN(vec![old, right]), Repr::F64)
        } else {
            let repr = if a.operator == AssignmentOperator::Exponential { Repr::F64 } else { value_repr };
            let (orv, ot, or_) = self.to_number_op(old, old_ty, old_repr, repr, a.span)?;
            let old = self.materialise(orv, ot, or_);
            let (rrv, rt, rr) = self.to_number_op(right, &rt, rr, repr, a.right.span())?;
            let right = self.materialise(rrv, rt.clone(), rr);
            let rv = if a.operator == AssignmentOperator::Exponential {
                RValue::Call { func: Callee::Intrinsic("llvm.pow.f64".into(), "double"), args: vec![old, right] }
            } else {
                let Some(bin) = compound_binop(a.operator) else {
                    return err(self.file, a.span, format!("`{}` is not a compound arithmetic operator", a.operator.as_str()));
                };
                if is_bitwise(bin) {
                    self.bitwise(bin, (old, Ty::Num, repr), (right, rt, rr), Ty::Num, repr).0
                } else {
                    RValue::Binary(bin, old, right)
                }
            };
            (rv, repr)
        };
        let value = self.materialise(rv, ty.clone(), repr);
        Ok((value, ty, repr))
    }
}

/// The computed member an assignment targets, with a `!` around it taken off.
///
/// A record's store and a typed array's are decided here rather than by a
/// place, so both have to see through the assertion the way `target_place`
/// does; without this `m[k]! += 1` was refused where `m[k] += 1` was built.
fn computed_target<'x, 'a>(
    t: &'x AssignmentTarget<'a>,
) -> Option<&'x ComputedMemberExpression<'a>> {
    match t {
        AssignmentTarget::ComputedMemberExpression(m) => Some(m),
        AssignmentTarget::TSNonNullExpression(n) => match &n.expression {
            Expression::ComputedMemberExpression(m) => Some(m),
            _ => None,
        },
        _ => None,
    }
}

fn static_target<'x, 'a>(
    t: &'x AssignmentTarget<'a>,
) -> Option<&'x StaticMemberExpression<'a>> {
    match t {
        AssignmentTarget::StaticMemberExpression(m) => Some(m),
        AssignmentTarget::TSNonNullExpression(n) => match &n.expression {
            Expression::StaticMemberExpression(m) => Some(m),
            _ => None,
        },
        _ => None,
    }
}

/// The binary operator an `op=` is, for the paths that need it as one.
fn binary_of(op: AssignmentOperator) -> Option<BinaryOperator> {
    Some(match op {
        AssignmentOperator::Addition => BinaryOperator::Addition,
        AssignmentOperator::Subtraction => BinaryOperator::Subtraction,
        AssignmentOperator::Multiplication => BinaryOperator::Multiplication,
        AssignmentOperator::Division => BinaryOperator::Division,
        AssignmentOperator::Remainder => BinaryOperator::Remainder,
        AssignmentOperator::Exponential => BinaryOperator::Exponential,
        AssignmentOperator::BitwiseAnd => BinaryOperator::BitwiseAnd,
        AssignmentOperator::BitwiseOR => BinaryOperator::BitwiseOR,
        AssignmentOperator::BitwiseXOR => BinaryOperator::BitwiseXOR,
        AssignmentOperator::ShiftLeft => BinaryOperator::ShiftLeft,
        AssignmentOperator::ShiftRight => BinaryOperator::ShiftRight,
        _ => return None,
    })
}

fn compound_binop(op: AssignmentOperator) -> Option<BinOp> {
    Some(match op {
        AssignmentOperator::Addition => BinOp::Add,
        AssignmentOperator::Subtraction => BinOp::Sub,
        AssignmentOperator::Multiplication => BinOp::Mul,
        AssignmentOperator::Division => BinOp::Div,
        AssignmentOperator::Remainder => BinOp::Rem,
        AssignmentOperator::BitwiseAnd => BinOp::BitAnd,
        AssignmentOperator::BitwiseOR => BinOp::BitOr,
        AssignmentOperator::BitwiseXOR => BinOp::BitXor,
        AssignmentOperator::ShiftLeft => BinOp::Shl,
        AssignmentOperator::ShiftRight => BinOp::Shr,
        AssignmentOperator::ShiftRightZeroFill => BinOp::UShr,
        _ => return None,
    })
}

/// What an assignment answers where nobody asked.
fn discarded() -> (RValue, Ty, Repr) {
    (RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::Int)
}
