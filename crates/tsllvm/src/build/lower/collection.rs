//! `Map` and `Set`, and the pair sequence both walk as.

use super::super::*;
use super::Cx;

impl<'a> Builder<'a> {
    pub(in crate::build) fn collection_query(&mut self, collection: &Ty) -> R<String> {
        if let Some(name) = self.collection_queries.get(collection) { return Ok(name.clone()); }
        let name = format!("ts.collection.query.{}", self.collection_queries.len());
        self.collection_queries.insert(collection.clone(), name.clone());
        let (key_ty, value_ty) = match collection {
            Ty::Map(key, value) => ((**key).clone(), (**value).clone()),
            Ty::Set(key) => ((**key).clone(), Ty::Void),
            _ => unreachable!(),
        };
        let saved = self.swap_out();
        self.body = Body::new(name.clone(), (Ty::Unknown, Repr::F64));
        let receiver = self.body.new_local(collection.clone(), Repr::F64, None);
        let key = self.body.new_local(Ty::Unknown, Repr::F64, None);
        let operation = self.body.new_local(Ty::Num, Repr::Int, None);
        self.body.params.extend([receiver, key, operation]);
        let entry = self.fresh();
        self.start_entry(entry);
        let receiver = Operand::Copy(Place::Local(receiver));
        let key = Operand::Copy(Place::Local(key));
        let operation = Operand::Copy(Place::Local(operation));
        {
            if let Some(cond) = self.narrow_test(&key, &Ty::Unknown, &key_ty) {
                let hit = self.fresh();
                let miss = self.fresh();
                self.terminate(Term::If { cond, then: hit, else_: miss });
                self.start(miss);
                let get = self.into_temp(RValue::Binary(BinOp::Eq, operation.clone(),
                    Operand::Const(Const::Int(0))), Ty::Bool, Repr::Int);
                let absent = self.fresh();
                let no = self.fresh();
                self.terminate(Term::If { cond: get, then: absent, else_: no });
                self.start(absent);
                self.terminate(Term::Return(Some(Operand::Const(Const::Undef))));
                self.start(no);
                let (rv, ty, repr) = self.convert(RValue::Use(Operand::Const(Const::Bool(false))),
                    Ty::Bool, Repr::Int, &Ty::Unknown, Repr::F64);
                let value = self.materialise(rv, ty, repr);
                self.terminate(Term::Return(Some(value)));
                self.start(hit);
            }
            let (rv, ty, repr) = self.convert(RValue::Use(key), Ty::Unknown, Repr::F64, &key_ty, Repr::F64);
            let key = self.materialise(rv, ty, repr);
            let (kn, ks) = self.map_key(key, &key_ty);
            let deleting = self.into_temp(RValue::Binary(BinOp::Eq, operation.clone(),
                Operand::Const(Const::Int(2))), Ty::Bool, Repr::Int);
            let delete = self.fresh();
            let read = self.fresh();
            self.terminate(Term::If { cond: deleting, then: delete, else_: read });
            self.start(delete);
            let deleted = self.collection_lookup("delete", receiver.clone(), (kn.clone(), ks.clone()),
                &value_ty, (&Ty::Bool, Repr::Int));
            let (rv, ty, repr) = self.convert(deleted, Ty::Bool, Repr::Int, &Ty::Unknown, Repr::F64);
            let value = self.materialise(rv, ty, repr);
            self.terminate(Term::Return(Some(value)));
            self.start(read);
            if value_ty != Ty::Void {
                let get = self.into_temp(RValue::Binary(BinOp::Eq, operation,
                    Operand::Const(Const::Int(0))), Ty::Bool, Repr::Int);
                let value = self.fresh();
                let has = self.fresh();
                self.terminate(Term::If { cond: get, then: value, else_: has });
                self.start(value);
                let held = value_ty.clone().opt();
                let rv = self.collection_lookup("get", receiver.clone(), (kn.clone(), ks.clone()),
                    &value_ty, (&held, Repr::F64));
                let (rv, ty, repr) = self.convert(rv, held, Repr::F64, &Ty::Unknown, Repr::F64);
                let value = self.materialise(rv, ty, repr);
                self.terminate(Term::Return(Some(value)));
                self.start(has);
            }
            let rv = self.collection_lookup("has", receiver, (kn, ks), &value_ty, (&Ty::Bool, Repr::Int));
            let (rv, ty, repr) = self.convert(rv, Ty::Bool, Repr::Int, &Ty::Unknown, Repr::F64);
            let value = self.materialise(rv, ty, repr);
            self.terminate(Term::Return(Some(value)));
        }
        let body = std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int)));
        self.swap_in(saved);
        self.extra.push(body);
        Ok(name)
    }

    /// `forEach`, over the snapshots `entries` and `for...of` already walk.
    ///
    /// A set's callback is handed its element twice, a map's the value and
    /// then the key, which is the order the standard gives every collection
    /// and the opposite of the one a destructured `for...of` reads in.
    ///
    /// The snapshot is what makes this the same walk `for (const x of m)` is,
    /// and it carries the same difference from node: an entry added by the
    /// callback is not visited, where node visits it. `ROADMAP.md` names that
    /// once for both rather than this having a second answer.
    fn collection_for_each(
        &mut self,
        recv: Operand,
        cb: Operand,
        kty: &Ty,
        vty: &Ty,
        is_set: bool,
        span: Span,
    ) -> R<()> {
        self.runtime_array(kty, "walking a collection", span)?;
        let kt = Ty::Array(Box::new(kty.clone()));
        let krv = self.rt_call("ts_map_keys", vec![recv.clone()], kt.clone(), Repr::F64);
        let keys = self.materialise(krv, kt, Repr::F64);
        let Some(kbase) = keys.local() else {
            return err(self.file, span, "this collection is not supported yet in the MIR builder");
        };
        // A set holds no value beside its key, so there is nothing to snapshot
        // and the callback is handed the key twice.
        let vals = if is_set {
            None
        } else {
            self.runtime_array(vty, "walking a collection", span)?;
            let vt = Ty::Array(Box::new(vty.clone()));
            let vrv = self.rt_call("ts_map_values", vec![recv], vt.clone(), Repr::F64);
            let v = self.materialise(vrv, vt, Repr::F64);
            match v.local() {
                Some(b) => Some(b),
                None => {
                    return err(
                        self.file,
                        span,
                        "this collection is not supported yet in the MIR builder",
                    );
                }
            }
        };

        let len = self.into_temp(RValue::Len(keys), Ty::Num, Repr::Int);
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
        let k = self.into_temp(
            RValue::Load(Place::Index { base: kbase, index: at() }),
            kty.clone(),
            Repr::F64,
        );
        let v = match vals {
            Some(vbase) => self.into_temp(
                RValue::Load(Place::Index { base: vbase, index: at() }),
                vty.clone(),
                Repr::F64,
            ),
            None => k.clone(),
        };
        let call = self.closure_call(Callee::Closure(cb), vec![v, k], 2, Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(call));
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

    /// The entries `new Map(...)` and `new Set(...)` were written with.
    ///
    /// Three shapes, and the first is nearly all of them. A literal is walked
    /// where it is written, so `new Set(["a", "b"])` never builds the array:
    /// the elements go straight into the table, exactly as an object literal
    /// that is a `Record` never builds its own layout. A `Map` or a `Set` of
    /// the same type is one call, the runtime already knowing how to copy a
    /// table into another. Anything else that is an array is a loop over it.
    ///
    /// Nothing else is accepted. Node takes any iterable, and an iterable
    /// whose element type this cannot see would be a table of the wrong type
    /// rather than an error, which is the thing the contract refuses.
    pub(in crate::build) fn collection_init(
        &mut self,
        recv: &Operand,
        init: &'a Expression<'a>,
        ty: &Ty,
        kty: &Ty,
        vty: &Ty,
        span: Span,
    ) -> R<()> {
        let is_set = matches!(ty.inner(), Ty::Set(_));
        // A literal whose entries are written out is read where they are
        // written, so neither the array nor its pairs is ever built. One
        // carrying a spread has a length that is not known here, so it takes
        // the loop below over the array it does build.
        let written_out = match init.without_parentheses() {
            Expression::ArrayExpression(a) => {
                !a.elements.iter().any(|e| matches!(e, ArrayExpressionElement::SpreadElement(_)))
            }
            _ => false,
        };
        if let (true, Expression::ArrayExpression(a)) =
            (written_out, init.without_parentheses())
        {
            for el in &a.elements {
                let Some(e) = el.as_expression() else {
                    return err(self.file, span, "a hole in a collection's entries has no value");
                };
                if is_set {
                    let (rv, t, r) = self.expr_as(e, kty, Repr::F64)?;
                    let o = self.materialise(rv, t, r);
                    let (kn, ks) = self.map_key(o, kty);
                    self.map_store(recv.clone(), kn, ks, None);
                    continue;
                }
                // A pair written out is two expressions, so neither the tuple
                // nor an array for it is ever built.
                let Expression::ArrayExpression(pair) = e.without_parentheses() else {
                    return err(
                        self.file,
                        e.span(),
                        "a `Map`'s entries are written as `[key, value]` pairs",
                    );
                };
                let (Some(k), Some(v)) = (
                    pair.elements.first().and_then(|x| x.as_expression()),
                    pair.elements.get(1).and_then(|x| x.as_expression()),
                ) else {
                    return err(self.file, e.span(), "a `Map` entry is a key and a value");
                };
                let (krv, kt, kr) = self.expr_as(k, kty, Repr::F64)?;
                let ko = self.materialise(krv, kt, kr);
                let (kn, ks) = self.map_key(ko, kty);
                let (vrv, vt, vr) = self.expr_as(v, vty, Repr::F64)?;
                let vo = self.materialise(vrv, vt, vr);
                self.map_store(recv.clone(), kn, ks, Some(vo));
            }
            return Ok(());
        }

        let (rv, got, r) = self.expr(init)?;
        let src = self.materialise(rv, got.clone(), r);
        if matches!(got.inner(), Ty::Map(..) | Ty::Set(_)) {
            let call =
                self.rt_call("ts_map_extend", vec![recv.clone(), src], Ty::Void, Repr::Int);
            self.emit(StmtKind::Eval(call));
            return Ok(());
        }
        // `new Set("abc")` is three entries, because a string is iterable and
        // iterates by code point. `ts_str_chars` is what `for...of` and `[...s]`
        // already answer with, so this is the array path with the array the
        // runtime makes rather than a second way to walk a string.
        let (src, got) = if *got.inner() == Ty::Str {
            let chars = Ty::Array(Box::new(Ty::Str));
            let rv = self.rt_call("ts_str_chars", vec![src], chars.clone(), Repr::F64);
            (self.materialise(rv, chars.clone(), Repr::F64), chars)
        } else {
            (src, got)
        };
        let Ty::Array(elem) = got.inner().clone() else {
            return err(
                self.file,
                span,
                format!("a `{ty}` is built from an array or another collection, not from a `{got}`"),
            );
        };
        // A payload the runtime produced is doubles whatever the program
        // decided, so reading it at the program's element representation would
        // be a wrong load. An array literal is the program's own and is
        // already at that representation, spread or not.
        if !matches!(init.without_parentheses(), Expression::ArrayExpression(_)) {
            self.runtime_array(&elem, "a collection's entries", span)?;
        }
        let Some(base) = src.local() else {
            return err(self.file, span, "these entries are not supported yet in the MIR builder");
        };
        let len = self.into_temp(RValue::Len(src), Ty::Num, Repr::Int);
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
        let elem = (*elem).clone();
        let er = self.a.elem_repr(&elem);
        let item =
            self.into_temp(RValue::Load(Place::Index { base, index: at() }), elem.clone(), er);
        if is_set {
            let (o, t, r) = self.convert(RValue::Use(item), elem, er, kty, Repr::F64);
            let o = self.materialise(o, t, r);
            let (kn, ks) = self.map_key(o, kty);
            self.map_store(recv.clone(), kn, ks, None);
        } else {
            let Ty::Tuple(items) = elem.inner().clone() else {
                return err(self.file, span, "a `Map`'s entries are `[key, value]` pairs");
            };
            if items.len() != 2 {
                return err(self.file, span, "a `Map`'s entries are `[key, value]` pairs");
            }
            let Some(&shape) = self.a.tuple_shape.get(items.as_slice()) else {
                return err(self.file, span, "this tuple type has no layout");
            };
            let Some(pair) = item.local() else {
                return err(self.file, span, "this pair is not supported yet in the MIR builder");
            };
            let kr = self.a.elem_repr(&items[0]);
            let vr = self.a.elem_repr(&items[1]);
            let k = self.into_temp(
                RValue::Load(Place::Field {
                    base: pair,
                    index: 0,
                    owner: FieldOwner::Tuple(shape),
                }),
                items[0].clone(),
                kr,
            );
            let v = self.into_temp(
                RValue::Load(Place::Field {
                    base: pair,
                    index: 1,
                    owner: FieldOwner::Tuple(shape),
                }),
                items[1].clone(),
                vr,
            );
            let (ko, kt, kr2) = self.convert(RValue::Use(k), items[0].clone(), kr, kty, Repr::F64);
            let ko = self.materialise(ko, kt, kr2);
            let (kn, ks) = self.map_key(ko, kty);
            let (vo, vt, vr2) = self.convert(RValue::Use(v), items[1].clone(), vr, vty, Repr::F64);
            let vo = self.materialise(vo, vt, vr2);
            self.map_store(recv.clone(), kn, ks, Some(vo));
        }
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
        let pair = Ty::tuple(items);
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
            RValue::tuple(shape, vec![kv, vv]),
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
        let load = RValue::Load(Place::Index {
            base,
            index: Box::new(Operand::Copy(Place::Local(idx))),
        });
        // The `BigInt64Array` pair loads its payload raw and builds the value
        // from it, so what is copied out is what the load answers rather than
        // the load. Every other width is already the element it hands over.
        let load = match self.body.locals[base as usize].ty.inner() {
            Ty::TypedArray(p) if p.is_big() => {
                let p = *p;
                self.elem_after_load(p, load).0
            }
            _ => load,
        };
        let item = self.into_temp(load, elem.clone(), elem_repr);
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
    /// set answers is whether the key is there. The table's element operations
    /// retain the incoming value before releasing any overwritten value.
    pub(in crate::build) fn map_store(
        &mut self,
        recv: Operand,
        kn: Operand,
        ks: Operand,
        value: Option<Operand>,
    ) {
        let bits = match value {
            None => Operand::Const(Const::Int(0)),
            Some(value) => {
                let rv = RValue::ToBits(value.clone());
                match value.local() {
                    Some(from) => self.borrow_temp(rv, Ty::Num, Repr::Int, from),
                    None => self.into_temp(rv, Ty::Num, Repr::Int),
                }
            }
        };
        let call = self.rt_call("ts_map_set_value", vec![recv, kn, ks, bits], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(call));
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
        let call = self.rt_call("ts_map_slot", vec![recv.clone(), kn, ks], Ty::Num, Repr::Int);
        self.map_read_slot(recv, call, vty, ty, repr)
    }

    fn map_read_slot(
        &mut self, recv: Operand, call: RValue, vty: &Ty, ty: Ty, repr: Repr,
    ) -> RValue {
        let held = crate::rc::runtime_counts(vty);
        let (slot_ty, slot_repr) =
            if held { (vty.clone(), Repr::F64) } else { (Ty::Num, Repr::Int) };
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

    /// `getOrInsert` and `getOrInsertComputed`, which are one lowering.
    ///
    /// The shape is `map_read`'s with the missing arm storing instead of
    /// answering `undefined`, and the difference between the two members is
    /// only what that arm has to build.
    ///
    /// What is *not* conditional is the argument. `m.getOrInsert(k, f())`
    /// calls `f` whether or not the key is there, because JavaScript evaluates
    /// arguments before the call and this is a method rather than syntax; only
    /// `getOrInsertComputed`'s callback is deferred, and it is deferred by
    /// being a function rather than by anything here. So `made` is built
    /// before the branch and the callback is invoked inside it.
    pub(in crate::build) fn map_get_or_insert(
        &mut self,
        recv: Operand,
        hashed: (Operand, Operand),
        key: Option<Operand>,
        vty: &Ty,
        made: Operand,
        computed: bool,
        ty: Ty,
        repr: Repr,
    ) -> RValue {
        // The two halves the table hashes on, only one of which is live. They
        // travel as the pair `map_key` answers rather than as two parameters,
        // which is also what keeps this under clippy's argument count.
        let (kn, ks) = hashed;
        let held = crate::rc::runtime_counts(vty);
        let (slot_ty, slot_repr) =
            if held { (vty.clone(), Repr::F64) } else { (Ty::Num, Repr::Int) };
        let slot = self.slot_temp(slot_ty, slot_repr, &recv);
        let call =
            self.rt_call("ts_map_slot", vec![recv.clone(), kn.clone(), ks.clone()], Ty::Num, Repr::Int);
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

        // Present, so the stored value is what comes back and nothing is
        // written: an upsert that overwrote would be a `set` with extra steps.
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

        // Absent. `getOrInsertComputed` calls its callback with the key here,
        // which is the whole of why it exists: the value is the expensive one
        // a program did not want to build for a key it already had.
        self.start(miss);
        let value = if computed {
            let args = key.map(|k| vec![k]).unwrap_or_default();
            let n = args.len();
            let rv = self.closure_call(Callee::Closure(made), args, n, vty.clone(), Repr::F64);
            self.into_temp(rv, vty.clone(), Repr::F64)
        } else {
            made
        };
        self.map_store(recv, kn, ks, Some(value.clone()));
        let (conv, _, _) = self.convert(RValue::Use(value), vty.clone(), Repr::F64, &ty, repr);
        self.emit(StmtKind::Assign(Place::Local(out), conv));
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
        if matches!(kty, Ty::Any | Ty::Unknown) && matches!(prop, "get" | "has" | "delete") {
            let Some(key) = c.arguments.first().and_then(|a| a.as_expression()) else {
                return err(self.file, span, format!("`{prop}` needs a key"));
            };
            let (rv, kt, kr) = self.expr(key)?;
            let key = self.materialise(rv, kt.clone(), kr);
            let matches = self.rt_call("ts_map_matches", vec![recv.clone(),
                Operand::Const(Const::Int(2)), elem_ops_operand(&kty),
                elem_ops_operand(if is_set { &Ty::Void } else { &vty })], Ty::Bool, Repr::Int);
            let matches = self.materialise(matches, Ty::Bool, Repr::Int);
            let direct = self.fresh();
            let adapt = self.fresh();
            let join = self.fresh();
            let out = self.temp(ty.clone(), repr);
            self.terminate(Term::If { cond: matches, then: direct, else_: adapt });
            self.start(direct);
            let rv = if prop == "get" && matches!(kt, Ty::Num | Ty::NumSet(_)) {
                let (rv, nt, nr) = self.convert(RValue::Use(key.clone()), kt.clone(), kr, &Ty::Num, Repr::F64);
                let number = self.materialise(rv, nt, nr);
                let call = self.rt_call("ts_map_slot_number", vec![recv.clone(), number], Ty::Num, Repr::Int);
                self.map_read_slot(recv.clone(), call, &vty, ty.clone(), repr)
            } else {
                let (rv, bt, br) = self.convert(RValue::Use(key.clone()), kt.clone(), kr, &Ty::Unknown, Repr::F64);
                let boxed = self.materialise(rv, bt, br);
                let (kn, ks) = self.map_key(boxed, &kty);
                self.collection_lookup(prop, recv.clone(), (kn, ks), &vty, (&ty, repr))
            };
            self.emit(StmtKind::Assign(Place::Local(out), rv));
            self.terminate(Term::Goto(join));
            self.start(adapt);
            let (rv, bt, br) = self.convert(RValue::Use(key), kt, kr, &Ty::Unknown, Repr::F64);
            let key = self.materialise(rv, bt, br);
            let fallback = self.collection_query(base)?;
            let operation = match prop { "get" => 0, "has" => 1, _ => 2 };
            let rv = self.rt_call("ts_map_query", vec![recv, key,
                Operand::Const(Const::Int(operation)), Operand::Const(Const::FnRef(fallback))],
                Ty::Unknown, Repr::F64);
            let (rv, _, _) = self.convert(rv, Ty::Unknown, Repr::F64, &ty, repr);
            self.emit(StmtKind::Assign(Place::Local(out), rv));
            self.terminate(Term::Goto(join));
            self.start(join);
            return Ok((RValue::Use(Operand::Copy(Place::Local(out))), ty, repr));
        }

        // Only the members whose first argument is a key. `forEach`'s is a
        // function, and building it here as well as in its own arm defined the
        // same lambda twice, which is IR that does not assemble.
        let takes_key = matches!(
            prop,
            "get" | "set" | "add" | "has" | "delete" | "getOrInsert" | "getOrInsertComputed"
        );
        let key = match c.arguments.first().and_then(|a| a.as_expression()) {
            Some(e) if takes_key => {
                let (rv, t, r) = self.expr_as(e, &kty, Repr::F64)?;
                let o = self.materialise(rv, t, r);
                Some(self.map_key(o, &kty))
            }
            _ => None,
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
                self.map_store(recv.clone(), kn, ks, value);
                Ok((RValue::Use(recv), ty, repr))
            }
            "get" | "has" | "delete" => {
                let Some((kn, ks)) = key else {
                    return err(self.file, span, format!("`{prop}` needs a key"));
                };
                Ok((self.collection_lookup(prop, recv, (kn, ks), &vty, (&ty, repr)), ty, repr))
            }
            "getOrInsert" | "getOrInsertComputed" => {
                let Some((kn, ks)) = key else {
                    return err(self.file, span, format!("`{prop}` needs a key"));
                };
                let computed = prop == "getOrInsertComputed";
                let Some(e) = c.arguments.get(1).and_then(|a| a.as_expression()) else {
                    return err(
                        self.file,
                        span,
                        format!(
                            "`{prop}` needs {}",
                            if computed { "a callback" } else { "a value" }
                        ),
                    );
                };
                // The callback takes the key, which is the key as the program
                // wrote it rather than either half of the pair the table
                // hashes on.
                let want = if computed {
                    Ty::Fn(Box::new(crate::ty::FnTy::new(vec![kty.clone()], vty.clone())))
                } else {
                    vty.clone()
                };
                let (rv, t, r) = self.expr_as(e, &want, Repr::F64)?;
                let made = self.materialise(rv, t, r);
                let key_arg = if computed {
                    let Some(ke) = c.arguments.first().and_then(|a| a.as_expression()) else {
                        return err(self.file, span, format!("`{prop}` needs a key"));
                    };
                    let (krv, kt, kr) = self.expr_as(ke, &kty, Repr::F64)?;
                    Some(self.materialise(krv, kt, kr))
                } else {
                    None
                };
                let out = self.map_get_or_insert(
                    recv, (kn, ks), key_arg, &vty, made, computed, ty.clone(), repr,
                );
                Ok((out, ty, repr))
            }
            "forEach" => {
                let Some(e) = c.arguments.first().and_then(|a| a.as_expression()) else {
                    return err(self.file, span, "`forEach` needs a function");
                };
                let want = Ty::Fn(Box::new(crate::ty::FnTy::new(
                    if is_set {
                        vec![kty.clone(), kty.clone()]
                    } else {
                        vec![vty.clone(), kty.clone()]
                    },
                    Ty::Void,
                )));
                let (frv, ft, fr) = self.expr_as(e, &want, Repr::F64)?;
                let cb = self.materialise(frv, ft, fr);
                self.collection_for_each(recv, cb, &kty, &vty, is_set, span)?;
                Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::Int))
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
                let pair = Ty::tuple(vec![kt.clone(), vt.clone()]);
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

    fn collection_lookup(
        &mut self, prop: &str, recv: Operand, (kn, ks): (Operand, Operand),
        value: &Ty, (ty, repr): (&Ty, Repr),
    ) -> RValue {
        match prop {
            "get" => self.map_read(recv, kn, ks, value, ty.clone(), repr),
            "has" => {
                let rv = self.rt_call("ts_map_slot", vec![recv, kn, ks], Ty::Undef, Repr::F64);
                let slot = self.materialise(rv, Ty::Undef, Repr::F64);
                RValue::Binary(BinOp::Ne, slot, Operand::Const(Const::Undef))
            }
            "delete" => self.rt_call("ts_map_delete", vec![recv, kn, ks], Ty::Bool, Repr::Int),
            _ => unreachable!("a collection query is get, has or delete"),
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
    pub(in crate::build) fn map_key(&mut self, o: Operand, kty: &Ty) -> (Operand, Operand) {
        if kty.is_bool() {
            return (self.bool_to_number(o, Repr::F64), Operand::Const(Const::Undef));
        }
        if matches!(kty, Ty::Opt(inner, _) if inner.is_num()) {
            let bits = self.into_temp(RValue::ToBits(o), Ty::Num, Repr::Int);
            let pointer = self.into_temp(RValue::FromBits(bits, Ty::Undef), Ty::Undef, Repr::F64);
            return (Operand::Const(Const::F64(0)), pointer);
        }
        if matches!(kty, Ty::Num | Ty::NumSet(_)) {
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
