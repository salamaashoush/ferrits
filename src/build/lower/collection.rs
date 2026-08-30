//! `Map` and `Set`, and the pair sequence both walk as.

use super::super::*;
use super::Cx;

impl<'a> Builder<'a> {
    /// `map.entries()` and `for...of` over a Map both want an array of `[K, V]`
    /// pairs. The runtime builds the two snapshots but knows nothing of tuple
    /// layouts, so the pairs are zipped here.
    pub(in crate::build) fn map_entries(&mut self, map: Operand, k: &Ty, v: &Ty, span: Span) -> R<RValue> {
        self.zip_entries(map, "ts_map_keys", "ts_map_values", k, v, span)
    }

    /// The same, over whichever pair of helpers answers the two halves. A
    /// `URLSearchParams` is the second caller: its keys and values are two
    /// dense snapshots too, and what it takes to make pairs of them is the
    /// tuple layout, which only the compiler has.
    pub(in crate::build) fn zip_entries(
        &mut self,
        map: Operand,
        keys_of: &'static str,
        values_of: &'static str,
        k: &Ty,
        v: &Ty,
        span: Span,
    ) -> R<RValue> {
        let items = vec![k.clone(), v.clone()];
        let Some(&shape) = self.a.tuple_shape.get(&items) else {
            return err(self.file, span, "this tuple type has no layout");
        };
        let pair = Ty::Tuple(items);
        let kt = Ty::Array(Box::new(k.clone()));
        let vt = Ty::Array(Box::new(v.clone()));
        let arr_ty = Ty::Array(Box::new(pair.clone()));

        self.runtime_array(k, "iterating a Map", span)?;
        self.runtime_array(v, "iterating a Map", span)?;
        let krv = self.rt_call(keys_of, vec![map.clone()], kt.clone(), Repr::F64);
        let keys = self.materialise(krv, kt, Repr::F64);
        let vrv = self.rt_call(values_of, vec![map], vt.clone(), Repr::F64);
        let vals = self.materialise(vrv, vt, Repr::F64);
        let (Some(kbase), Some(vbase)) = (keys.local(), vals.local()) else {
            return err(self.file, span, "this map is not supported yet in the MIR builder");
        };

        let len = self.into_temp(RValue::Len(keys), Ty::Num, Repr::Int);
        let out = self.temp(arr_ty.clone(), Repr::F64);
        let seed = self.rt_call(
            "ts_array_new",
            vec![
                Operand::Const(Const::Int(8)),
                len.clone(),
                elem_ops_operand(&pair),
            ],
            arr_ty,
            Repr::F64,
        );
        self.emit(StmtKind::Assign(Place::Local(out), seed));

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
        let more = self.into_temp(
            RValue::Binary(BinOp::Lt, Operand::Copy(Place::Local(idx)), len),
            Ty::Bool,
            Repr::Int,
        );
        self.terminate(Term::If { cond: more, then: body_b, else_: exit });

        self.start(body_b);
        let at = || Box::new(Operand::Copy(Place::Local(idx)));
        let kv = self.into_temp(
            RValue::Load(Place::Index { base: kbase, index: at() }),
            k.clone(),
            Repr::F64,
        );
        let vv = self.into_temp(
            RValue::Load(Place::Index { base: vbase, index: at() }),
            v.clone(),
            Repr::F64,
        );
        let tup = self.into_temp(
            RValue::Tuple { shape, items: vec![kv, vv] },
            pair,
            Repr::F64,
        );
        self.emit(StmtKind::Assign(
            Place::Index { base: out, index: at() },
            RValue::Use(tup),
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
        Ok(RValue::Use(Operand::Copy(Place::Local(out))))
    }

    /// Append every element of `src` to `dst`.
    pub(in crate::build) fn append_all(
        &mut self,
        dst: LocalId,
        src: Operand,
        elem: &Ty,
        elem_repr: Repr,
        span: Span,
    ) -> R<()> {
        let Some(base) = src.local() else {
            return err(self.file, span, "spreading this expression is not supported yet in the MIR builder");
        };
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
        let len = self.into_temp(RValue::Len(src), Ty::Num, Repr::Int);
        let more = self.into_temp(
            RValue::Binary(BinOp::Lt, Operand::Copy(Place::Local(idx)), len),
            Ty::Bool,
            Repr::Int,
        );
        self.terminate(Term::If { cond: more, then: body_b, else_: exit });

        self.start(body_b);
        let item = self.into_temp(
            RValue::Load(Place::Index {
                base,
                index: Box::new(Operand::Copy(Place::Local(idx))),
            }),
            elem.clone(),
            elem_repr,
        );
        let slot = self.slot_temp(elem.clone(), elem_repr, &Operand::Copy(Place::Local(dst)));
        let call = self.rt_call(
            "ts_array_push_slot",
            vec![Operand::Copy(Place::Local(dst))],
            elem.clone(),
            elem_repr,
        );
        self.emit(StmtKind::Assign(Place::Local(slot), call));
        self.emit(StmtKind::Assign(Place::Cell(slot), RValue::Use(item)));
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
        Ok(())
    }


    /// Storing one entry, given a key already split into its two forms and a
    /// value already built.
    ///
    /// A `Set` passes no value: its slot holds a placeholder, because what a
    /// set answers is whether the key is there. `held` is what decides whether
    /// the slot owns a reference or carries raw bits, which is the same
    /// question a map element asks anywhere else.
    pub(in crate::build) fn map_store(
        &mut self,
        recv: Operand,
        kn: Operand,
        ks: Operand,
        vty: &Ty,
        value: Option<Operand>,
    ) {
        let held = value.is_some() && crate::rc::runtime_counts(vty);
        let (slot_ty, slot_repr) =
            if held { (vty.clone(), Repr::F64) } else { (Ty::Num, Repr::Int) };
        let slot = self.slot_temp(slot_ty, slot_repr, &recv);
        let call = self.rt_call("ts_map_insert", vec![recv, kn, ks], Ty::Num, Repr::Int);
        self.emit(StmtKind::Assign(Place::Local(slot), call));
        let stored = match value {
            None => Operand::Const(Const::Int(0)),
            Some(v) if held => v,
            Some(v) => self.into_temp(RValue::ToBits(v), Ty::Num, Repr::Int),
        };
        self.emit(StmtKind::Assign(Place::Cell(slot), RValue::Use(stored)));
    }

    /// Reading one entry back, as the value or `undefined` when the key is not
    /// there. A missing key gives a null slot, which is the test either side of
    /// the join.
    pub(in crate::build) fn map_read(
        &mut self,
        recv: Operand,
        kn: Operand,
        ks: Operand,
        vty: &Ty,
        ty: Ty,
        repr: Repr,
    ) -> RValue {
        let held = crate::rc::runtime_counts(vty);
        let (slot_ty, slot_repr) =
            if held { (vty.clone(), Repr::F64) } else { (Ty::Num, Repr::Int) };
        let slot = self.slot_temp(slot_ty, slot_repr, &recv);
        let call = self.rt_call("ts_map_slot", vec![recv, kn, ks], Ty::Num, Repr::Int);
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
        let v = if held {
            self.into_temp(RValue::Load(Place::Cell(slot)), vty.clone(), Repr::F64)
        } else {
            let bits = self.into_temp(RValue::Load(Place::Cell(slot)), Ty::Num, Repr::Int);
            self.into_temp(RValue::FromBits(bits, vty.clone()), vty.clone(), Repr::F64)
        };
        let (conv, _, _) = self.convert(RValue::Use(v), vty.clone(), Repr::F64, &ty, repr);
        self.emit(StmtKind::Assign(Place::Local(out), conv));
        self.terminate(Term::Goto(join));
        self.start(miss);
        self.emit(StmtKind::Assign(
            Place::Local(out),
            RValue::Use(Operand::Const(Const::Undef)),
        ));
        self.terminate(Term::Goto(join));
        self.start(join);
        RValue::Use(Operand::Copy(Place::Local(out)))
    }

    /// Map and Set share one hash table in the runtime; a Set is a Map whose
    /// values are never read. A key arrives as a number and a string, only one
    /// of which is live, because the table hashes whichever the map was made
    /// for.
    pub(in crate::build) fn collection_method(
        &mut self,
        prop: &str,
        recv: Operand,
        base: &Ty,
        c: &'a CallExpression<'a>,
        ty: Ty,
        repr: Repr,
        span: Span,
    ) -> R<(RValue, Ty, Repr)> {
        let (kty, vty) = match base {
            Ty::Map(k, v) => ((**k).clone(), (**v).clone()),
            Ty::Dict(v) => (Ty::Str, (**v).clone()),
            Ty::Set(t) => ((**t).clone(), (**t).clone()),
            _ => return err(self.file, span, "not a collection"),
        };
        let is_set = matches!(base, Ty::Set(_));

        let key = match c.arguments.first().and_then(|a| a.as_expression()) {
            Some(e) => {
                let (rv, t, r) = self.expr_as(e, &kty, Repr::F64)?;
                let o = self.materialise(rv, t, r);
                Some(self.map_key(o, &kty))
            }
            None => None,
        };

        match prop {
            "set" | "add" => {
                let Some((kn, ks)) = key else {
                    return err(self.file, span, format!("`{prop}` needs a key"));
                };
                let value = if is_set {
                    None
                } else {
                    let Some(e) = c.arguments.get(1).and_then(|a| a.as_expression()) else {
                        return err(self.file, span, "`set` needs a value");
                    };
                    let (rv, t, r) = self.expr_as(e, &vty, Repr::F64)?;
                    Some(self.materialise(rv, t, r))
                };
                self.map_store(recv.clone(), kn, ks, &vty, value);
                Ok((RValue::Use(recv), ty, repr))
            }
            "has" => {
                let Some((kn, ks)) = key else {
                    return err(self.file, span, "`has` needs a key");
                };
                let slot = self.into_temp(
                    self.rt_call_args("ts_map_slot", vec![recv, kn, ks]),
                    Ty::Undef,
                    Repr::F64,
                );
                self.used_rt.insert("ts_map_slot");
                Ok((
                    RValue::Binary(BinOp::Ne, slot, Operand::Const(Const::Undef)),
                    Ty::Bool,
                    Repr::Int,
                ))
            }
            "get" => {
                let Some((kn, ks)) = key else {
                    return err(self.file, span, "`get` needs a key");
                };
                Ok((self.map_read(recv, kn, ks, &vty, ty.clone(), repr), ty, repr))
            }
            "delete" => {
                let Some((kn, ks)) = key else {
                    return err(self.file, span, "`delete` needs a key");
                };
                let rv = self.rt_call("ts_map_delete", vec![recv, kn, ks], Ty::Bool, Repr::Int);
                Ok((rv, Ty::Bool, Repr::Int))
            }
            "clear" => {
                let rv = self.rt_call("ts_map_clear", vec![recv], Ty::Void, Repr::Int);
                self.emit(StmtKind::Eval(rv));
                Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::Int))
            }
            "entries" => {
                let (kt, vt) = match base.inner() {
                    Ty::Map(k, v) => ((**k).clone(), (**v).clone()),
                    Ty::Set(t) => ((**t).clone(), (**t).clone()),
                    _ => return err(self.file, span, "`entries` needs a collection"),
                };
                let pair = Ty::Tuple(vec![kt.clone(), vt.clone()]);
                let arr_ty = Ty::Array(Box::new(pair));
                let rv = self.map_entries(recv, &kt, &vt, span)?;
                let arr = self.materialise(rv, arr_ty, Repr::F64);
                let rv = self.rt_call("ts_iter_new", vec![arr], ty.clone(), repr);
                Ok((rv, ty, repr))
            }
            "keys" | "values" => {
                let helper: &'static str = if prop == "keys" || is_set {
                    "ts_map_keys"
                } else {
                    "ts_map_values"
                };
                self.runtime_array(&kty, prop, span)?;
                let arr = self.into_temp(
                    self.rt_call_args(helper, vec![recv]),
                    Ty::Array(Box::new(kty)),
                    Repr::F64,
                );
                self.used_rt.insert(helper);
                let rv = self.rt_call("ts_iter_new", vec![arr], ty.clone(), repr);
                Ok((rv, ty, repr))
            }
            other => err(self.file, 
                span,
                format!("`{other}` on a collection is not supported yet in the MIR builder"),
            ),
        }
    }

    /// A key travels as a number and a string; the table reads whichever it was
    /// made for and ignores the other.
    /// A key as the two forms the table takes: a number and a pointer, only
    /// one of which the map reads.
    ///
    /// An object goes in the pointer slot the way a string does, and the map
    /// compares it by identity rather than by its bytes. Coercing it to a
    /// number instead produced a `sitofp` of a pointer, which is IR that does
    /// not verify.
    fn map_key(&mut self, o: Operand, kty: &Ty) -> (Operand, Operand) {
        if matches!(kty, Ty::Num | Ty::Bool) {
            let held = self.operand_repr(&o);
            let n = self.coerce(o, Ty::Num, held, Repr::F64);
            return (n, Operand::Const(Const::Undef));
        }
        (Operand::Const(Const::F64(0)), o)
    }
}

/// `Map` and `Set` together: the receiver is what says which, and the two
/// share every member whose name they share.
pub fn method<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let recv = cx.receiver(b)?;
    let base = cx.recv_ty.clone();
    b.collection_method(cx.name(), recv, &base, cx.call, cx.ty, cx.repr, cx.span)
}
