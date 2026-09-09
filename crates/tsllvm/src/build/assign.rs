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
            let prop = m.property.name.as_str().to_string();
            // `globalThis.x` is the slot the declaration reserved, and the
            // same slot the bare name reads: a store through either goes
            // through the ordinary machinery, releases what was there and
            // counts what replaces it.
            if let Some(g) = self.ext_global_slot(&m.object, &prop) {
                return Ok((Place::Global(g.slot), g.ty, g.repr));
            }
            if let Some(c) = self.class_value(&m.object) {
                let Some((owner, f)) = self.a.static_field(&c, &prop) else {
                    return err(self.file, m.span, format!("`{c}` has no static `{prop}`"));
                };
                let g = Analysis::static_global(&owner, &prop);
                return Ok((Place::Global(g), f.ty, f.repr));
            }
            let (orv, ot, or_) = self.expr(&m.object)?;
            let o = self.materialise(orv, ot.clone(), or_);
            let Some(base_local) = o.local() else {
                return err(self.file, m.span, "this assignment target is not supported yet in the MIR builder");
            };
            self.field_place(base_local, &ot, &prop, m.span)
    }

    /// The place a named field of a layout is at: `o.k = v` and `o[k] = v`
    /// with `k` known both store there.
    fn field_place(&self, base: crate::mir::LocalId, ot: &Ty, prop: &str, span: Span) -> R<(Place, Ty, Repr)> {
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
                let Some(index) = info.fields.iter().position(|f| f.name == prop) else {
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
        bin: BinOp,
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
        let res = self.into_temp(
            RValue::Binary(bin, Operand::Copy(Place::Local(old)), rhs),
            Ty::Num,
            Repr::F64,
        );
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
        if let Some(cls) = self.class_value(&p.object) {
            let Some((owner, f)) = self.a.static_field(&cls, &prop) else {
                return err(self.file, p.span, format!("`{cls}` has no static `{prop}`"));
            };
            let g = crate::infer::Analysis::static_global(&owner, &prop);
            return Ok((Place::Global(g), f.ty, f.repr));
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
            return self.field_place(base_local, &ot, &name, m.span);
        }
        let (irv, it, ir) = self.expr(&m.expression)?;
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
                if !guarded && !self.a.unchecked.contains(&node) {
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
    fn store_into(&mut self, place: &Place, rv: RValue, ty: &Ty, repr: Repr) {
        let rv = match (place, &rv) {
            (Place::Local(_), _) => rv,
            (_, RValue::Load(Place::Local(_))) => rv,
            (_, RValue::Load(_)) if crate::rc::runtime_counts(ty) => {
                let t = self.into_temp(rv, ty.clone(), repr);
                RValue::Use(t)
            }
            _ => rv,
        };
        self.emit(StmtKind::Assign(place.clone(), rv));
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

    fn assign_function_property(&mut self, a: &'a AssignmentExpression<'a>) -> R<Option<(RValue, Ty, Repr)>> {
        let (object, node, name, key) = if let Some(m) = static_target(&a.left) {
            (&m.object, m.node_id(), Some(m.property.name.to_string()), None)
        } else if let Some(m) = computed_target(&a.left) {
            (&m.object, m.node_id(), None, Some(&m.expression))
        } else {
            return Ok(None);
        };
        let object = self.property_receiver(object, node);
        let Some(Ty::Fn(signature)) = self.node_ty_opt(object.node_id()).map(|ty| ty.inner().clone()) else { return Ok(None) };
        let dynamic = self.a.cast_reads.contains(&node);
        if !dynamic && signature.properties.is_none() { return Ok(None); }
        let (rv, ty, repr) = self.expr(object)?;
        let function = self.materialise(rv, ty.clone(), repr);
        let impure = self.rest_impure(std::iter::once(Some(&a.right)).chain(key.map(Some)));
        let function = self.snapshot(function, &ty, repr, impure);
        let name = match (name, key) {
            (Some(name), _) => name,
            (_, Some(key)) => match self.evaluated_index_key(key)? {
                Some(name) => name,
                None => return err(self.file, a.span, "this function property needs a known key"),
            },
            _ => unreachable!("a member has a written or computed name"),
        };
        let field = if dynamic {
            crate::infer::Field { name: name.clone(), ty: Ty::Unknown, repr: Repr::F64 }
        } else {
            let field = signature.properties.and_then(|properties| self.a.shapes[properties as usize].field(&name).map(|(_, field)| field.clone()));
            let Some(field) = field else { return err(self.file, a.span, format!("this function has no property `{name}`")) };
            field
        };
        let (rv, ty, repr) = if a.operator == AssignmentOperator::Assign {
            self.expr_as(&a.right, &field.ty, field.repr)?
        } else {
            let (rv, ty, repr) = self.function_property_get(function.clone(), &name, &field.ty, Repr::F64);
            let old = self.materialise(rv, ty, repr);
            let value = self.compound_value(a, old, &field.ty, &field.ty)?;
            (RValue::Use(value), field.ty.clone(), Repr::F64)
        };
        let value = self.materialise(rv, ty.clone(), repr);
        self.function_property_set(function, &name, RValue::Use(value.clone()), ty.clone(), repr);
        Ok(Some((RValue::Use(value), ty, repr)))
    }

    pub(in crate::build) fn assign(&mut self, a: &'a AssignmentExpression<'a>) -> R<(RValue, Ty, Repr)> {
        // Taken rather than read, because the right hand side is built from
        // here and an assignment inside it answers for itself.
        let discard = std::mem::take(&mut self.discard);
        if let Some(result) = self.assign_function_property(a)? { return Ok(result); }
        // A property backed by a setter is a call, not a store, so the target
        // is resolved before anything asks for a place it does not have.
        if let Some(m) = static_target(&a.left) {
            let obj_ty = self.node_ty_opt(m.object.node_id());
            // A data member of a witness is written through its table: the
            // entry after the members is the setter, and a compound
            // assignment reads through the getter first.
            if let Some(Ty::Iface(idx)) = obj_ty.as_ref().map(Ty::inner) {
                let prop = m.property.name.as_str();
                let shape = self.a.shapes[*idx as usize].clone();
                let Some(index) = shape.fields.iter().position(|f| f.name == prop) else {
                    return err(self.file, m.span, format!("this object has no field `{prop}`"));
                };
                let field = shape.fields[index].clone();
                if matches!(field.ty.inner(), Ty::Fn(_)) {
                    return err(self.file, m.span, format!("`{prop}` is a method of this view and cannot be assigned"));
                }
                let (orv, ot, or_) = self.expr(&m.object)?;
                let recv = self.materialise(orv, ot, or_);
                let (rv, ty, repr) = if a.operator == AssignmentOperator::Assign {
                    self.expr_as(&a.right, &field.ty, Repr::F64)?
                } else {
                    let rv = self.closure_call(
                        Callee::Bound { witness: recv.clone(), slot: index as u32 },
                        Vec::new(),
                        0,
                        field.ty.clone(),
                        Repr::F64,
                    );
                    let old = self.materialise(rv, field.ty.clone(), Repr::F64);
                    let value = self.compound_value(a, old, &field.ty, &field.ty)?;
                    (RValue::Use(value), field.ty.clone(), Repr::F64)
                };
                let value = self.materialise(rv, ty.clone(), repr);
                let (crv, _, _) = self.convert(RValue::Use(value.clone()), ty.clone(), repr, &field.ty, Repr::F64);
                let v = self.materialise(crv, field.ty.clone(), Repr::F64);
                let rv = self.closure_call(
                    Callee::Bound { witness: recv, slot: (shape.fields.len() + index) as u32 },
                    vec![v],
                    1,
                    Ty::Void,
                    Repr::Int,
                );
                self.emit(StmtKind::Eval(rv));
                return Ok((RValue::Use(value), ty, repr));
            }
            if let Some(Ty::Class(cname)) = obj_ty.map(|t| t.inner().clone()) {
                let prop = m.property.name.as_str();
                if let Some(st) =
                    self.a.classes.get(&cname).and_then(|c| c.setters.get(prop)).cloned()
                {
                    if a.operator != AssignmentOperator::Assign {
                        return err(self.file, 
                            a.span,
                            "compound assignment through a setter is not supported yet in the MIR builder",
                        );
                    }
                    let (orv, ot, or_) = self.expr(&m.object)?;
                    let recv = self.materialise(orv, ot, or_);
                    let want = st.params.first().cloned().unwrap_or(Ty::Num);
                    let wr = st.param_repr.first().copied().unwrap_or(Repr::F64);
                    let (vrv, vt, vr) = self.expr_as(&a.right, &want, wr)?;
                    let v = self.materialise(vrv, vt, vr);
                    // Through the vtable where more than one implementation
                    // is reachable, for the reason a getter is: a subclass may
                    // replace it and the static type is not what decides.
                    let member = crate::infer::VSlot::Set(prop.to_string());
                    if let Some(slot) = self.virtual_slot(&cname, &member) {
                        let rv = self.call_with(
                            Callee::Virtual { recv: recv.clone(), class: cname.clone(), slot },
                            vec![recv, v.clone()],
                            Ty::Void,
                            Repr::Int,
                        );
                        self.emit(StmtKind::Eval(rv));
                        return Ok((RValue::Use(v), want, wr));
                    }
                    let sym =
                        self.exact_impl(&cname, &member).unwrap_or_else(|| st.ll_name.clone());
                    let rv = self.user_call(
                        sym,
                        vec![recv, v.clone()],
                        Ty::Void,
                        Repr::Int,
                    );
                    self.emit(StmtKind::Eval(rv));
                    return Ok((RValue::Use(v), want, wr));
                }
            }
            // The module half of the same thing, which has no receiver to
            // pass: `process.exitCode = 2` names the surface directly.
            if let Some(ns) = self.surface_target(&m.object) {
                let prop = m.property.name.as_str();
                if let Some(st) = crate::api::setter(ns, prop) {
                    if a.operator != AssignmentOperator::Assign {
                        return err(self.file, a.span,
                            "compound assignment through a setter is not supported yet in the MIR builder");
                    }
                    let sig = st.sig(&Ty::Void);
                    let want = sig.params.first().cloned().unwrap_or(Ty::Str);
                    let (vrv, vt, vr) = self.expr_as(&a.right, &want, Repr::F64)?;
                    let v = self.materialise(vrv, vt, vr);
                    let crate::api::Lower::Rt(name, _) = st.lower else {
                        return err(self.file, a.span,
                            format!("`{ns}.{prop}` is declared but not implemented yet"));
                    };
                    let rv = self.rt_call(name, vec![v.clone()], Ty::Void, Repr::Int);
                    self.emit(StmtKind::Eval(rv));
                    return Ok((RValue::Use(v), want, Repr::F64));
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
                    if a.operator != AssignmentOperator::Assign {
                        return err(self.file, a.span,
                            "compound assignment through a setter is not supported yet in the MIR builder");
                    }
                    let sig = st.sig(t.inner());
                    let want = sig.params.first().cloned().unwrap_or(Ty::Str);
                    let (orv, ot, or_) = self.expr(&m.object)?;
                    let recv = self.materialise(orv, ot, or_);
                    let (vrv, vt, vr) = self.expr_as(&a.right, &want, Repr::F64)?;
                    let v = self.materialise(vrv, vt, vr);
                    let crate::api::Lower::Rt(name, spec) = st.lower else {
                        return err(self.file, a.span,
                            format!("`{prop}` is declared but not implemented yet"));
                    };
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
            let obj_ty = self.a.ty.get(&object.node_id()).map(|t| t.inner().clone());
            if let Some(Ty::Dict(v)) = obj_ty {
                let (orv, ot, or_) = self.expr(object)?;
                let d = self.materialise(orv, ot, or_);
                let k = if let Some(m) = computed_target(&a.left) {
                    let (krv, kt, kr) = self.expr_as(&m.expression, &Ty::Str, Repr::F64)?;
                    self.materialise(krv, kt, kr)
                } else {
                    let m = static_target(&a.left).expect("a dictionary member target");
                    Operand::Const(Const::Str(self.intern(m.property.name.as_str())))
                };
                if a.operator == AssignmentOperator::Assign {
                    let (vrv, vt, vr) = self.expr_as(&a.right, &v, Repr::F64)?;
                    let val = self.materialise(vrv, vt, vr);
                    self.dict_set(d, k, val.clone(), &v);
                    return Ok((RValue::Use(val), (*v).clone(), Repr::F64));
                }
                // `m[k] += 1`, which is a read and a write rather than a
                // place: the key decides where the value goes and the table
                // may have to grow, so there is no address to hold across the
                // arithmetic. What makes it one statement rather than two the
                // program wrote is that the object and the key are evaluated
                // once, which is what JavaScript promises and what `m[f()] +=
                // 1` can see.
                let val = self.dict_rmw(a, d, k, &v)?;
                return Ok((RValue::Use(val), (*v).clone(), Repr::F64));
            }
        }
        // A typed array is fixed length, so a store outside it is dropped: it
        // neither grows the array the way `Array` does nor traps the way a
        // checked read does. The right hand side is still evaluated, because
        // `a[9] = f()` calls `f`, and the expression still yields it
        // untruncated, because that is the value node hands back.
        if let Some(m) = computed_target(&a.left) {
            let obj_ty = self.a.ty.get(&m.object.node_id()).map(|t| t.inner().clone());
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
                    let (vrv, vt, vr) = self.expr_as(&a.right, &Ty::Num, rr)?;
                    let v = self.materialise(vrv, vt, vr);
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
                    return Ok(self.convert(RValue::Use(v), Ty::Num, vr, &want, wr));
                }

                let bin = match a.operator {
                    AssignmentOperator::Addition => BinOp::Add,
                    AssignmentOperator::Subtraction => BinOp::Sub,
                    AssignmentOperator::Multiplication => BinOp::Mul,
                    AssignmentOperator::Division => BinOp::Div,
                    AssignmentOperator::Remainder => BinOp::Rem,
                    other => {
                        return err(
                            self.file,
                            a.span,
                            format!(
                                "`{}` into a typed array is not supported yet in the MIR builder",
                                other.as_str()
                            ),
                        )
                    }
                };
                let (rv, t, r) = self.typed_index_rmw(m, prim, bin, Some(&a.right), false)?;
                return Ok(self.convert(rv, t, r, &want, wr));
            }
        }
        let (place, ty, repr) = self.target_place(&a.left)?;

        let elem_store = matches!(place, Place::Index { .. });
        let rv = match a.operator {
            AssignmentOperator::Assign if elem_store => {
                self.elem_as(&a.right, &ty, repr)?.0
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
            AssignmentOperator::Assign => self.expr_as(&a.right, &ty, repr)?.0,
            // The target is read once, and the right hand side is evaluated
            // only on the branch that stores, so `a[f()] ??= g()` calls `f`
            // once and `g` only when it stores.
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
            op => {
                // A `bigint` is a heap value of no fixed width, so every
                // operator on one is a call rather than an instruction. Sent
                // to the same eleven helpers the binary form uses, because
                // `x op= y` is `x = x op y`: without this the compound form
                // emitted a numeric `add` over two pointers and the module
                // failed to assemble.
                if ty.inner() == &Ty::BigInt {
                    let bop = match op {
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
                        other => {
                            return err(self.file, a.span, format!(
                                "`{}` is not defined for a `bigint`", other.as_str()));
                        }
                    };
                    let old = self.into_temp(RValue::Load(place.clone()), ty.clone(), repr);
                    let (rrv, rt, rr) = self.expr_as(&a.right, &ty, repr)?;
                    let r = self.materialise(rrv, rt, rr);
                    let (rv, _, _) = self.bigint_assign(bop, old, r)?;
                    self.store_into(&place, rv, &ty, repr);
                    if discard {
                        return Ok(discarded());
                    }
                    return Ok((RValue::Use(Operand::Copy(place)), ty, repr));
                }
                // `x op= y` is `x = x op y`, so every operator the binary
                // form has belongs here. Five of the twelve were missing, so
                // `a &= 1` and `a **= 2` were refused where `a & 1` and
                // `a ** 2` were not.
                let bin = match op {
                    AssignmentOperator::Addition if ty == Ty::Str => BinOp::Concat,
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
                    // Exponentiation is an intrinsic rather than a `BinOp`,
                    // and `Math.pow` is the same call with the same reduction
                    // for a squaring.
                    AssignmentOperator::Exponential => {
                        let old = self.into_temp(RValue::Load(place.clone()), ty.clone(), repr);
                        let old = self.coerce(old, Ty::Num, repr, Repr::F64);
                        let (rrv, rt, rr) = self.expr_as(&a.right, &Ty::Num, Repr::F64)?;
                        let r = self.materialise(rrv, rt, rr);
                        let call = RValue::Call {
                            func: Callee::Intrinsic("llvm.pow.f64".into(), "double"),
                            args: vec![old, r],
                        };
                        let (rv, _, _) = self.convert(call, Ty::Num, Repr::F64, &ty, repr);
                        self.emit(StmtKind::Assign(place.clone(), rv));
                        return Ok((RValue::Use(Operand::Copy(place)), ty, repr));
                    }
                    other => {
                        return err(self.file, a.span, format!("`{}` is not supported yet in the MIR builder", other.as_str()))
                    }
                };
                // `acc += x` is the same append as `acc = acc + x`, and it
                // needs the target read once rather than into a temporary the
                // append would then see a second reference through.
                if bin == BinOp::Concat
                    && matches!(place, Place::Local(_))
                    && self.pure_expr(&a.right)
                {
                    let (rrv, rt, rr) = self.expr(&a.right)?;
                    let r = self.materialise(rrv, rt.clone(), rr);
                    let r = self.to_string_op(r, &rt, rr, a.right.span())?;
                    let rv = RValue::AppendN(vec![Operand::Copy(place.clone()), r]);
                    self.emit(StmtKind::Assign(place.clone(), rv));
                    return Ok((RValue::Use(Operand::Copy(place)), ty, repr));
                }
                // JavaScript reads the target before it evaluates the right
                // hand side, so `acc += f()` uses the value `acc` had on the
                // way in even when `f` assigns to it. Reading it in the
                // statement that stores the result would read it afterwards.
                let old = self.into_temp(RValue::Load(place.clone()), ty.clone(), repr);
                let (rrv, rt, rr) = if bin == BinOp::Concat {
                    self.expr(&a.right)?
                } else if elem_store {
                    self.elem_as(&a.right, &ty, repr)?
                } else {
                    self.expr_as(&a.right, &ty, repr)?
                };
                let r = self.materialise(rrv, rt.clone(), rr);
                let r = if bin == BinOp::Concat {
                    self.to_string_op(r, &rt, rr, a.right.span())?
                } else {
                    r
                };
                if is_bitwise(bin) {
                    let (rv, _, _) =
                        self.bitwise(bin, (old, ty.clone(), repr), (r, rt, rr), ty.clone(), repr);
                    rv
                } else {
                    RValue::Binary(bin, old, r)
                }
            }
        };
        self.store_into(&place, rv, &ty, repr);
        if discard {
            return Ok(discarded());
        }
        Ok((RValue::Use(Operand::Copy(place)), ty, repr))
    }
}

impl<'a> Builder<'a> {
    /// The read, the operator and the write a compound assignment into a
    /// record is.
    fn dict_rmw(
        &mut self,
        a: &'a AssignmentExpression<'a>,
        d: Operand,
        k: Operand,
        v: &Ty,
    ) -> R<Operand> {
        let vty = v.clone();
        // Read as what a read answers, which is the value *or* `undefined`: a
        // key the table has not got is what `m[w] += 1` hits on the first turn
        // of a counting loop, and node answers NaN for it rather than leaving
        // the value alone. The conversion below is what turns it into one, and
        // it is the same conversion `Number(x)` is.
        let opt = vty.clone().opt();
        let read = self.dict_get(d.clone(), k.clone(), &vty, opt.clone(), Repr::F64);
        let old = self.into_temp(read, opt.clone(), Repr::F64);
        let val = self.compound_value(a, old, &opt, &vty)?;
        self.dict_set(d, k, val.clone(), v);
        Ok(val)
    }

    /// Arithmetic over a property value, shared by dictionaries and functions.
    /// The caller reads before this evaluates the right side, then stores once.
    fn compound_value(
        &mut self,
        a: &'a AssignmentExpression<'a>,
        old: Operand,
        old_ty: &Ty,
        value_ty: &Ty,
    ) -> R<Operand> {
        let opt = old_ty.clone();
        let vty = value_ty.clone();
        let (rrv, rt, rr) = self.expr_as(&a.right, &vty, Repr::F64)?;
        let r = self.materialise(rrv, rt.clone(), rr);
        let rv = if vty.inner() == &Ty::BigInt {
            let Some(op) = binary_of(a.operator) else {
                return err(self.file, a.span, format!(
                    "`{}` is not defined for a `bigint`", a.operator.as_str()));
            };
            self.bigint_assign(op, old, r)?.0
        } else if vty.inner() == &Ty::Str {
            if a.operator != AssignmentOperator::Addition {
                return err(self.file, a.span, format!(
                    "`{}` is not defined for a `string`", a.operator.as_str()));
            }
            let old = self.to_string_op(old, &opt, Repr::F64, a.span)?;
            let r = self.to_string_op(r, &rt, rr, a.right.span())?;
            RValue::AppendN(vec![old, r])
        } else if a.operator == AssignmentOperator::Exponential {
            // The one arithmetic operator that is an intrinsic rather than a
            // `BinOp`, exactly as it is for every other target.
            let (orv, ot, or_) = self.to_number_op(old, &opt, Repr::F64, Repr::F64, a.span)?;
            let old = self.materialise(orv, ot, or_);
            RValue::Call {
                func: Callee::Intrinsic("llvm.pow.f64".into(), "double"),
                args: vec![old, r],
            }
        } else {
            let Some(bin) = compound_binop(a.operator) else {
                return err(self.file, a.span, format!(
                    "`{}` into a record is not supported yet in the MIR builder",
                    a.operator.as_str()));
            };
            let (orv, ot, or_) = self.to_number_op(old, &opt, Repr::F64, Repr::F64, a.span)?;
            let old = self.materialise(orv, ot, or_);
            if is_bitwise(bin) {
                self.bitwise(bin, (old, vty.clone(), Repr::F64), (r, rt, rr), vty.clone(), Repr::F64).0
            } else {
                RValue::Binary(bin, old, r)
            }
        };
        let val = self.materialise(rv, vty.clone(), Repr::F64);
        Ok(val)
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
