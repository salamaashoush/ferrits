//! `Map` and `Set`, and the pair sequence both walk as.

use std::sync::Arc;
use super::super::*;
use super::{Args, Cx, Passed};
pub(in crate::build) use crate::api::map::Walk;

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
        let val = self.body.new_local(Ty::Unknown, Repr::F64, None);
        let operation = self.body.new_local(Ty::Num, Repr::Int, None);
        self.body.params.extend([receiver, key, val, operation]);
        let entry = self.fresh();
        self.start_entry(entry);
        let receiver = Operand::Copy(Place::Local(receiver));
        let key = Operand::Copy(Place::Local(key));
        let val = Operand::Copy(Place::Local(val));
        let operation = Operand::Copy(Place::Local(operation));
        {
            let setting = self.into_temp(
                RValue::Binary(BinOp::Eq, operation.clone(), Operand::Const(Const::Int(3))),
                Ty::Bool,
                Repr::Int,
            );
            let set_bb = self.fresh();
            let query_bb = self.fresh();
            self.terminate(Term::If { cond: setting, then: set_bb, else_: query_bb });
            self.start(set_bb);
            if key_ty == Ty::Never || (value_ty != Ty::Void && value_ty == Ty::Never) {
                let trap = self.rt_call("ts_unknown_cast", vec![], Ty::Void, Repr::Int);
                self.emit(StmtKind::Eval(trap));
                self.terminate(Term::Unreachable);
            } else {
                // If narrowing `unknown` into `key_ty` or `value_ty` is refused
                // (e.g. a map of complex shapes/views widened to `Map<unknown, unknown>`
                // where callers only read `.size`/`.get`/`.delete`), trap only on the
                // erased `.set()` branch rather than poisoning the entire query helper
                // and turning the owning witness getter into `vt.refuse`.
                let before = self.refusals.len();
                let (krv, kt, kr) = self.convert(RValue::Use(key.clone()), Ty::Unknown, Repr::F64, &key_ty, Repr::F64);
                let k = self.materialise(krv, kt, kr);
                let mkey = self.map_key(k, &key_ty);
                let mval = if value_ty == Ty::Void {
                    None
                } else {
                    let (vrv, vt, vr) = self.convert(RValue::Use(val), Ty::Unknown, Repr::F64, &value_ty, Repr::F64);
                    Some(self.materialise(vrv, vt, vr))
                };
                if self.refusals.len() > before {
                    self.refusals.truncate(before);
                    self.refused = None;
                    let trap = self.rt_call("ts_unknown_cast", vec![], Ty::Void, Repr::Int);
                    self.emit(StmtKind::Eval(trap));
                    self.terminate(Term::Unreachable);
                } else {
                    self.map_store(receiver.clone(), mkey, mval);
                    self.terminate(Term::Return(Some(Operand::Const(Const::Undef))));
                }
            }
            self.start(query_bb);
            let before_q = self.refusals.len();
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
            let key = self.map_key(key, &key_ty);
            if self.refusals.len() > before_q {
                self.refusals.truncate(before_q);
                self.refused = None;
                let trap = self.rt_call("ts_unknown_cast", vec![], Ty::Void, Repr::Int);
                self.emit(StmtKind::Eval(trap));
                self.terminate(Term::Unreachable);
            } else {
                let deleting = self.into_temp(RValue::Binary(BinOp::Eq, operation.clone(),
                    Operand::Const(Const::Int(2))), Ty::Bool, Repr::Int);
                let delete = self.fresh();
                let read = self.fresh();
                self.terminate(Term::If { cond: deleting, then: delete, else_: read });
                self.start(delete);
                let deleted = self.collection_lookup("delete", receiver.clone(), key.clone(),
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
                    let rv = self.collection_lookup("get", receiver.clone(), key.clone(),
                        &value_ty, (&held, Repr::F64));
                    let before_r = self.refusals.len();
                    let (rv, ty, repr) = self.convert(rv, held, Repr::F64, &Ty::Unknown, Repr::F64);
                    if self.refusals.len() > before_r {
                        self.refusals.truncate(before_r);
                        self.refused = None;
                        let trap = self.rt_call("ts_unknown_cast", vec![], Ty::Void, Repr::Int);
                        self.emit(StmtKind::Eval(trap));
                        self.terminate(Term::Unreachable);
                    } else {
                        let value = self.materialise(rv, ty, repr);
                        self.terminate(Term::Return(Some(value)));
                    }
                    self.start(has);
                }
                let rv = self.collection_lookup("has", receiver, key, &value_ty, (&Ty::Bool, Repr::Int));
                let (rv, ty, repr) = self.convert(rv, Ty::Bool, Repr::Int, &Ty::Unknown, Repr::F64);
                let value = self.materialise(rv, ty, repr);
                self.terminate(Term::Return(Some(value)));
            }
        }
        let body = std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int)));
        self.swap_in(saved);
        self.extra.push(body);
        Ok(name)
    }

    /// `forEach`, as the walk in place `for...of` is, with the callback as
    /// the body.
    ///
    /// A set's callback is handed its element twice, a map's the value and
    /// then the key, which is the order the standard gives every collection
    /// and the opposite of the one a destructured `for...of` reads in.
    fn collection_for_each(
        &mut self,
        recv: Operand,
        cb: Operand,
        cty: &Ty,
        is_set: bool,
        span: Span,
    ) -> R<()> {
        let walk = if is_set { Walk::Keys } else { Walk::Entries };
        self.walk_table(recv, cty, walk, span, |b, item, _, _| {
            let (v, k) = match item {
                WalkItem::Key(k, _) => (k.clone(), k),
                WalkItem::Value(v, _) => (v.clone(), v),
                WalkItem::Entry { key, val, .. } => (val, key),
            };
            let call = b.closure_call(Callee::Closure(cb), vec![v, k], 2, Ty::Void, Repr::Int);
            b.emit(StmtKind::Eval(call));
            Ok(())
        })
    }

    /// The loop a walk over a table in place is, with its body written by the
    /// caller: `for...of` binds the item and `forEach` calls the callback.
    ///
    /// The position is the loop's rather than a cursor's, so a `set` in the
    /// body that moves the entries is a reload on the next turn and an entry
    /// it appended is reached, which is what node does. `open` and `close`
    /// bracket the loop so a `delete` inside it leaves the positions alone;
    /// the close is a cleanup, so a `return` runs it, and the pad after the
    /// body runs it for a throw. What the body reads is the entry's own
    /// fields through interior pointers borrowing the table, exactly as a
    /// lookup's slot does, so a body that touches nothing keeps nothing.
    ///
    /// The body starts in the turn's block, is handed the loop's head and
    /// end for `continue` and `break`, and may leave its block open or
    /// terminated.
    pub(in crate::build) fn walk_table(
        &mut self,
        recv: Operand,
        cty: &Ty,
        walk: Walk,
        span: Span,
        body: impl FnOnce(&mut Self, WalkItem, BlockId, BlockId) -> R<()>,
    ) -> R<()> {
        let (kty, vty, is_set) = match cty.inner() {
            Ty::Map(k, v) => ((**k).clone(), (**v).clone(), false),
            Ty::Set(e) => ((**e).clone(), (**e).clone(), true),
            Ty::Dict(v) => (Ty::Str, (**v).clone(), false),
            other => return err(self.file, span, format!("`{other}` is not a table to walk")),
        };
        if matches!(cty.inner(), Ty::Dict(_)) && !matches!(walk, Walk::Keys) {
            self.record_whole(&recv, &vty);
        }
        self.walk_entries(recv, kty, vty, is_set, walk, span, body)
    }

    /// The walk itself, over a table whose key and value types the caller
    /// names: a record is a table of strings under another type.
    fn walk_entries(
        &mut self,
        recv: Operand,
        kty: Ty,
        vty: Ty,
        is_set: bool,
        walk: Walk,
        span: Span,
        body: impl FnOnce(&mut Self, WalkItem, BlockId, BlockId) -> R<()>,
    ) -> R<()> {
        if recv.local().is_none() {
            return err(self.file, span, "walking a table needs it in a local");
        }

        let open = self.rt_call("ts_map_walk_open", vec![recv.clone()], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(open));
        let pos = self.temp(Ty::Num, Repr::Int);
        self.emit(StmtKind::Assign(Place::Local(pos), RValue::Use(Operand::Const(Const::Int(0)))));
        let head = self.fresh();
        let turn = self.fresh();
        let end = self.fresh();
        self.terminate(Term::Goto(head));

        self.start(head);
        let next = self.rt_call(
            "ts_map_walk_next",
            vec![recv.clone(), Operand::Copy(Place::Local(pos))],
            Ty::Num,
            Repr::Int,
        );
        let at = self.into_temp(next, Ty::Num, Repr::Int);
        let more = self.into_temp(
            RValue::Binary(BinOp::Ge, at.clone(), Operand::Const(Const::Int(0))),
            Ty::Bool,
            Repr::Int,
        );
        self.terminate(Term::If { cond: more, then: turn, else_: end });

        self.start(turn);
        self.emit(StmtKind::Assign(
            Place::Local(pos),
            RValue::Binary(BinOp::Add, at.clone(), Operand::Const(Const::Int(1))),
        ));
        let close_pad = self.fresh();
        self.body.blocks[close_pad as usize].catches = true;
        self.unwind.push(close_pad);
        let depth = self.cleanups.len();
        self.cleanups.push(Cleanup::Iterator { value: recv.clone(), close: "ts_map_walk_close" });
        // A set's value is its key, so a walk over one reads the key alone
        // whatever it was asked for.
        let item = match walk {
            Walk::Keys => WalkItem::Key(self.walk_key(&recv, at, &kty), kty),
            Walk::Values if is_set => WalkItem::Value(self.walk_key(&recv, at, &kty), kty),
            Walk::Values => WalkItem::Value(self.walk_val(&recv, at, &vty), vty),
            Walk::Entries => {
                let key = self.walk_key(&recv, at.clone(), &kty);
                let val = if is_set { key.clone() } else { self.walk_val(&recv, at, &vty) };
                WalkItem::Entry { key, kty, val, vty }
            }
        };
        body(self, item, head, end)?;
        self.terminate(Term::Goto(head));
        self.unwind.pop();
        self.start(close_pad);
        self.close_iterator_on_throw(recv, "ts_map_walk_close")?;

        self.start(end);
        self.run_cleanups(depth)?;
        self.cleanups.truncate(depth);
        Ok(())
    }

    /// The key of the entry at `at`, read through the field that holds it: a
    /// number key is the double in `kn`, and every other kind is the word in
    /// `ks`, which is the key as the program holds it.
    fn walk_key(&mut self, recv: &Operand, at: Operand, kty: &Ty) -> Operand {
        // A type that says nothing of the key is a table narrowed out of an
        // `unknown`, whose keys are whatever the table holds: the runtime
        // boxes each by what that is, and hands it over owned.
        if matches!(kty.inner(), Ty::Unknown | Ty::Any) {
            let call = self.rt_call("ts_map_walk_key_unknown", vec![recv.clone(), at], Ty::Num, Repr::Int);
            let bits = self.into_temp(call, Ty::Num, Repr::Int);
            return self.into_temp(RValue::FromBits(bits, kty.clone()), kty.clone(), Repr::F64);
        }
        // An optional number's table is keyed by objects for the table's
        // purposes, and its key is still the double in `kn`: see `map_key`.
        let optional_number = matches!(kty, Ty::Opt(inner, _) if inner.is_num());
        if key_kind(kty) == 0 || optional_number {
            let read_as = if optional_number { kty.clone() } else { Ty::Num };
            let slot = self.slot_temp(read_as.clone(), Repr::F64, recv);
            let call = self.rt_call("ts_map_walk_kn", vec![recv.clone(), at], Ty::Num, Repr::Int);
            self.emit(StmtKind::Assign(Place::Local(slot), call));
            let k = self.into_temp(RValue::Load(Place::Cell(slot)), read_as, Repr::F64);
            if kty.is_bool() {
                return self.into_temp(
                    RValue::Binary(BinOp::Ne, k, Operand::Const(Const::F64(0f64.to_bits()))),
                    Ty::Bool,
                    Repr::Int,
                );
            }
            return k;
        }
        let slot = self.slot_temp(kty.clone(), Repr::F64, recv);
        let call = self.rt_call("ts_map_walk_ks", vec![recv.clone(), at], Ty::Num, Repr::Int);
        self.emit(StmtKind::Assign(Place::Local(slot), call));
        self.into_temp(RValue::Load(Place::Cell(slot)), kty.clone(), Repr::F64)
    }

    /// The value of the entry at `at`, read the way a lookup's hit reads its
    /// slot: a counted value as itself, anything else as the bits the store
    /// wrote.
    fn walk_val(&mut self, recv: &Operand, at: Operand, vty: &Ty) -> Operand {
        if matches!(vty.inner(), Ty::Unknown | Ty::Any) {
            let call = self.rt_call("ts_map_walk_val_unknown", vec![recv.clone(), at], Ty::Num, Repr::Int);
            let bits = self.into_temp(call, Ty::Num, Repr::Int);
            return self.into_temp(RValue::FromBits(bits, vty.clone()), vty.clone(), Repr::F64);
        }
        let held = crate::own::table::runtime_counts(vty);
        let (slot_ty, slot_repr) = if held { (vty.clone(), Repr::F64) } else { (Ty::Num, Repr::Int) };
        let slot = self.slot_temp(slot_ty, slot_repr, recv);
        let call = self.rt_call("ts_map_walk_val", vec![recv.clone(), at], Ty::Num, Repr::Int);
        self.emit(StmtKind::Assign(Place::Local(slot), call));
        if held {
            return self.into_temp(RValue::Load(Place::Cell(slot)), vty.clone(), Repr::F64);
        }
        let bits = self.into_temp(RValue::Load(Place::Cell(slot)), Ty::Num, Repr::Int);
        self.into_temp(RValue::FromBits(bits, vty.clone()), vty.clone(), Repr::F64)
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
                    let (rv, t, r) = self.expr(e)?;
                    let key = self.map_key_from(rv, t, r, kty, false);
                    self.map_store(recv.clone(), key, None);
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
                let (krv, kt, kr) = self.expr(k)?;
                let key = self.map_key_from(krv, kt, kr, kty, false);
                let (vrv, vt, vr) = self.expr_as(v, vty, Repr::F64)?;
                let vo = self.materialise(vrv, vt, vr);
                self.map_store(recv.clone(), key, Some(vo));
            }
            return Ok(());
        }

        let (rv, got, r) = self.expr(init)?;
        let src = self.materialise(rv, got.clone(), r);
        let literal = matches!(init.without_parentheses(), Expression::ArrayExpression(_));
        // Either of two sources, `members ?? []`: whichever the value is,
        // read the way that member is read on its own.
        if matches!(got.inner(), Ty::Sum(_)) && !got.is_opt() {
            let recv = recv.clone();
            self.dispatch_members(src, got.inner(), Ty::Void, Repr::Int, span, |b, value, member| {
                b.collection_init_from(&recv, (value, member, false), (ty, kty, vty), span)?;
                Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::Int))
            })?;
            return Ok(());
        }
        self.collection_init_from(recv, (src, got, literal), (ty, kty, vty), span)
    }

    /// The entries of a collection from a value already in hand: a table or
    /// a set copied, a string by code point, any other iterable drained, and
    /// an array walked. `literal` is an array the program wrote, whose payload
    /// is already at the program's own element representation.
    fn collection_init_from(
        &mut self,
        recv: &Operand,
        (src, got, literal): (Operand, Ty, bool),
        (ty, kty, vty): (&Ty, &Ty, &Ty),
        span: Span,
    ) -> R<()> {
        let is_set = matches!(ty.inner(), Ty::Set(_));
        if matches!(got.inner(), Ty::Array(e) if **e == Ty::Never) {
            return Ok(());
        }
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
        let mut built = false;
        let (src, got) = if *got.inner() == Ty::Str {
            let chars = Ty::Array(Arc::new(Ty::Str));
            let rv = self.rt_call("ts_str_chars", vec![src], chars.clone(), Repr::F64);
            (self.materialise(rv, chars.clone(), Repr::F64), chars)
        } else if let Some(iterator) = self.sync_iterator_of(&src, &got, span)? {
            // Any other iterable, `map.keys()` or a generator, is drained into
            // an array at the element's own representation, the way `[...it]`
            // drains it, and the array is read as any other.
            let elem = iterator.1.clone();
            let er = self.a.elem_repr(&elem);
            let array = Ty::Array(Arc::new(elem.clone()));
            let out = self.growing_array(&array, &elem, er);
            self.drain_iterator(out, iterator, &elem, er)?;
            built = true;
            (Operand::Copy(Place::Local(out)), array)
        } else {
            (src, got)
        };
        if let Ty::Tuple(items) = got.inner().clone()
            && self.a.tuple_shape.contains_key(items.as_slice())
        {
            let src = if src.local().is_some() {
                src
            } else {
                self.into_temp(RValue::Use(src), got.clone(), Repr::F64)
            };
            self.walk_tuple(&src, &items, |b, _, elem_ty, load| {
                let item = b.materialise(load, elem_ty.clone(), Repr::F64);
                b.collection_store_entry(recv, item, elem_ty.clone(), Repr::F64, (is_set, kty, vty), span)
            })?;
            return Ok(());
        }
        let elem = match got.inner().clone() {
            Ty::Array(elem) | Ty::ArrayMin(elem, _) => elem,
            _ => {
                return err(
                    self.file,
                    span,
                    format!("a `{ty}` is built from an array or another collection, not from a `{got}`"),
                );
            }
        };
        // A payload the runtime produced is doubles whatever the program
        // decided, so reading it at the program's element representation would
        // be a wrong load. An array literal is the program's own and is
        // already at that representation, spread or not.
        if !built && !literal {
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
        self.collection_store_entry(recv, item, elem, er, (is_set, kty, vty), span)?;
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

    fn collection_store_entry(
        &mut self,
        recv: &Operand,
        item: Operand,
        elem: Ty,
        er: Repr,
        (is_set, kty, vty): (bool, &Ty, &Ty),
        span: Span,
    ) -> R<()> {
        if is_set {
            let key = self.map_key_from(RValue::Use(item), elem, er, kty, false);
            self.map_store(recv.clone(), key, None);
            return Ok(());
        }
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
        let key = self.map_key_from(RValue::Use(k), items[0].clone(), kr, kty, false);
        let (vo, vt, vr2) = self.convert(RValue::Use(v), items[1].clone(), vr, vty, Repr::F64);
        let vo = self.materialise(vo, vt, vr2);
        self.map_store(recv.clone(), key, Some(vo));
        Ok(())
    }

    /// `map.entries()`, `Object.entries(record)` and `[...map]` all want an
    /// array of `[K, V]` pairs. The runtime knows nothing of tuple layouts, so
    /// the pairs are built here, by one walk over the entries in place: no
    /// snapshot of either half, and a number value read as the double the
    /// table holds rather than through an array whose element width the
    /// program decided.
    pub(in crate::build) fn map_entries(&mut self, map: Operand, k: &Ty, v: &Ty, span: Span) -> R<RValue> {
        let pair = Ty::tuple(vec![k.clone(), v.clone()]);
        let arr_ty = Ty::Array(Arc::new(pair.clone()));
        let out = self.temp(arr_ty.clone(), Repr::F64);
        let seed = self.rt_call(
            "ts_array_new",
            vec![Operand::Const(Const::Int(self.a.target.ptr_bytes as i64)), Operand::Const(Const::Int(0)), elem_ops_operand(&pair)],
            arr_ty,
            Repr::F64,
        );
        self.emit(StmtKind::Assign(Place::Local(out), seed));
        let out_o = Operand::Copy(Place::Local(out));
        self.walk_entries(map, k.clone(), v.clone(), false, Walk::Entries, span, |b, item, _, _| {
            let (tup, _) = item.element(b, span)?;
            let slot = b.slot_temp(pair.clone(), Repr::F64, &out_o);
            let call = b.rt_call("ts_array_push_slot", vec![out_o.clone()], pair.clone(), Repr::F64);
            b.emit(StmtKind::Assign(Place::Local(slot), call));
            b.emit(StmtKind::Assign(Place::Cell(slot), RValue::Use(tup)));
            Ok(())
        })?;
        Ok(RValue::Use(Operand::Copy(Place::Local(out))))
    }

    /// A `[K, V]` pair out of a table entry's two halves, at the layout the
    /// tuple type has. A number key arrives as the double the table holds,
    /// whatever the program's representation for one.
    pub(in crate::build) fn table_pair(
        &mut self, key: Operand, kty: &Ty, val: Operand, vty: &Ty, span: Span,
    ) -> R<(Operand, Ty)> {
        let items = vec![kty.clone(), vty.clone()];
        let Some(&shape) = self.a.tuple_shape.get(&items) else {
            return err(self.file, span, "this tuple type has no layout");
        };
        let kr = self.operand_repr(&key);
        let key = self.coerce(key, kty.clone(), kr, Repr::F64);
        let pair = Ty::tuple(items);
        let tup = self.into_temp(RValue::tuple(shape, vec![key, val]), pair.clone(), Repr::F64);
        Ok((tup, pair))
    }

    /// An array of `[K, V]` pairs zipped from two dense snapshots, the keys
    /// and the values, over whichever pair of helpers answers them. A
    /// `URLSearchParams` is what is left on this path: its two halves are
    /// snapshots the runtime builds, and what it takes to make pairs of them
    /// is the tuple layout, which only the compiler has.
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
        let kt = Ty::Array(Arc::new(k.clone()));
        let vt = Ty::Array(Arc::new(v.clone()));
        let arr_ty = Ty::Array(Arc::new(pair.clone()));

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
                Operand::Const(Const::Int(self.a.target.ptr_bytes as i64)),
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
        let load = match self.body.locals[base as usize].ty.inner().clone() {
            Ty::TypedArray(p) if p.is_big() => self.elem_after_load(p, load).0,
            // A `string[]` spread among a `Set<number>`'s values goes into a
            // list of `string | number`, so each element is converted from the
            // type the source holds rather than read as the one it goes into.
            Ty::Array(from) => {
                let from_repr = self.elem_r(&from);
                self.convert(load, Arc::unwrap_or_clone(from), from_repr, elem, elem_repr).0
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
        key: MapKey,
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
        let call = match key {
            MapKey::Int(k) => self.rt_call("ts_map_set_int", vec![recv, k, bits], Ty::Void, Repr::Int),
            MapKey::F64(k) => self.rt_call("ts_map_set_f64", vec![recv, k, bits], Ty::Void, Repr::Int),
            MapKey::Str(k) => self.rt_call("ts_map_set_str", vec![recv, k, bits], Ty::Void, Repr::Int),
            key @ (MapKey::SumInt(..) | MapKey::SumF64(..) | MapKey::SumStr(..) | MapKey::Any { .. }) => {
                let (kn, ks) = self.map_key_pair(key);
                self.rt_call("ts_map_set_value", vec![recv, kn, ks, bits], Ty::Void, Repr::Int)
            }
        };
        self.emit(StmtKind::Eval(call));
    }

    /// The slot a key has, or null: the probe for the key's kind where the
    /// table's is known, and the general one otherwise.
    pub(in crate::build) fn map_slot_call(&mut self, recv: Operand, key: MapKey, ty: Ty, repr: Repr) -> RValue {
        let tag = |t: u8| Operand::Const(Const::Int(i64::from(t)));
        match key {
            MapKey::Int(k) => self.rt_call("ts_map_slot_int", vec![recv, k], ty, repr),
            MapKey::F64(k) => self.rt_call("ts_map_slot_f64", vec![recv, k], ty, repr),
            MapKey::Str(k) => self.rt_call("ts_map_slot_str", vec![recv, k], ty, repr),
            MapKey::SumInt(k, t, _) => self.rt_call("ts_map_slot_sum_int", vec![recv, k, tag(t)], ty, repr),
            MapKey::SumF64(k, t, _) => self.rt_call("ts_map_slot_sum_f64", vec![recv, k, tag(t)], ty, repr),
            MapKey::SumStr(k, t, _) => self.rt_call("ts_map_slot_sum_str", vec![recv, k, tag(t)], ty, repr),
            MapKey::Any { kn, ks } => self.rt_call("ts_map_slot", vec![recv, kn, ks], ty, repr),
        }
    }

    /// Reading one entry back, as the value or `undefined` when the key is not
    /// there. A missing key gives a null slot, which is the test either side of
    /// the join.
    pub(in crate::build) fn map_read(
        &mut self,
        recv: Operand,
        key: MapKey,
        vty: &Ty,
        ty: Ty,
        repr: Repr,
    ) -> RValue {
        match key {
            MapKey::Str(k)
                if matches!(vty, Ty::Unknown | Ty::Any) && matches!(ty, Ty::Unknown | Ty::Any) =>
            {
                self.rt_call("ts_map_get_str_unknown_own", vec![recv, k], ty, Repr::F64)
            }
            key => {
                let call = self.map_slot_call(recv.clone(), key, Ty::Num, Repr::Int);
                self.map_read_slot(recv, call, vty, ty, repr, None)
            }
        }
    }

    /// A record's read, whose miss asks whether the name was poisoned: a
    /// record read out of a document keeps a value its type does not hold
    /// out of the index, so a hit has proved the slot and a miss is where the
    /// check is.
    pub(in crate::build) fn record_read(&mut self, recv: Operand, key: Operand, vty: &Ty, ty: Ty, repr: Repr) -> RValue {
        if matches!(vty, Ty::Unknown | Ty::Any) && matches!(ty, Ty::Unknown | Ty::Any) {
            return self.rt_call("ts_map_get_str_unknown", vec![recv, key], ty, Repr::F64);
        }
        let call = self.map_slot_call(recv.clone(), MapKey::Str(key.clone()), Ty::Num, Repr::Int);
        self.map_read_slot(recv, call, vty, ty, repr, Some(key))
    }

    /// Whether a table read at this value type may hold another: a record
    /// of `unknown`s in a program that holds a typed record under that name.
    pub(in crate::build) fn reads_widened(&self, vty: &Ty) -> bool {
        matches!(vty, Ty::Unknown | Ty::Any) && self.a.records_widened.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// The helper that lists a record's values at this type.
    pub(in crate::build) fn record_values(&mut self, record: &Operand, vty: &Ty) -> &'static str {
        if self.reads_widened(vty) {
            return "ts_record_values_unknown";
        }
        self.record_whole(record, vty);
        "ts_record_values"
    }

    /// Before a record's values are handed over at its type all at once: one
    /// a document gave a poisoned value stops, as reading that value would.
    pub(in crate::build) fn record_whole(&mut self, record: &Operand, vty: &Ty) {
        if matches!(vty.inner(), Ty::Unknown | Ty::Any) {
            return;
        }
        let whole = self.rt_call("ts_map_whole", vec![record.clone()], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(whole));
    }

    fn map_read_slot(
        &mut self, recv: Operand, call: RValue, vty: &Ty, ty: Ty, repr: Repr, record_key: Option<Operand>,
    ) -> RValue {
        let held = crate::own::table::runtime_counts(vty);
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
        if self.a.records_widened.load(std::sync::atomic::Ordering::Relaxed)
            && matches!(vty.inner(), Ty::Iface(_) | Ty::Shape(_) | Ty::Class(_))
            && !self.reads_widened(vty)
        {
            let is_unk = self.rt_call(
                "ts_map_values_are",
                vec![recv.clone(), crate::build::elem_ops_operand(&Ty::Unknown)],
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
            // The table may be one of another value type under this name:
            // boxable kinds convert directly via `ts_map_slot_unknown`, while
            // classes/interfaces/shapes/sums delegate to the table's installed
            // `property_get` reader.
            if let Some(ref key) = record_key {
                let wide_out = self.temp(vty.clone(), Repr::F64);
                let boxable = self.rt_call("ts_map_values_boxable", vec![recv.clone()], Ty::Bool, Repr::Int);
                let boxable = self.materialise(boxable, Ty::Bool, Repr::Int);
                let fast = self.fresh();
                let slow = self.fresh();
                let done = self.fresh();
                self.terminate(Term::If { cond: boxable, then: fast, else_: slow });
                self.start(fast);
                let word = self.rt_call("ts_map_slot_unknown",
                    vec![recv.clone(), Operand::Copy(Place::Local(slot))], Ty::Num, Repr::Int);
                let bits = self.into_temp(word, Ty::Num, Repr::Int);
                self.emit(StmtKind::Assign(Place::Local(wide_out), RValue::FromBits(bits, Ty::Unknown)));
                self.terminate(Term::Goto(done));
                self.start(slow);
                let got = self.record_value(recv.clone(), key.clone());
                self.emit(StmtKind::Assign(Place::Local(wide_out), got));
                self.terminate(Term::Goto(done));
                self.start(done);
                Operand::Copy(Place::Local(wide_out))
            } else {
                let word = self.rt_call("ts_map_slot_unknown",
                    vec![recv.clone(), Operand::Copy(Place::Local(slot))], Ty::Num, Repr::Int);
                let bits = self.into_temp(word, Ty::Num, Repr::Int);
                self.into_temp(RValue::FromBits(bits, Ty::Unknown), vty.clone(), Repr::F64)
            }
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
        if let Some(key) = record_key {
            let missed = self.rt_call("ts_map_missed_str", vec![recv.clone(), key], Ty::Void, Repr::Int);
            self.emit(StmtKind::Eval(missed));
        }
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
        hashed: MapKey,
        key: Option<Operand>,
        vty: &Ty,
        made: Operand,
        computed: bool,
        ty: Ty,
        repr: Repr,
    ) -> RValue {
        let held = crate::own::table::runtime_counts(vty);
        let (slot_ty, slot_repr) =
            if held { (vty.clone(), Repr::F64) } else { (Ty::Num, Repr::Int) };
        let slot = self.slot_temp(slot_ty, slot_repr, &recv);
        let call = self.map_slot_call(recv.clone(), hashed.clone(), Ty::Num, Repr::Int);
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
        self.map_store(recv, hashed, Some(value.clone()));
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
    pub(in crate::build) fn collection_method_args(
        &mut self,
        prop: &str,
        recv: Operand,
        base: &Ty,
        passed: &[Passed<'a>],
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
        // A `Map<any, any>` is what `instanceof` narrows an `unknown` to, and
        // the table behind it may be of any kind; a map whose type names
        // either half was built with exactly those operations, nothing
        // narrower ever standing in for one, and takes the typed path.
        let dynamic = matches!(kty, Ty::Any | Ty::Unknown) && matches!(vty, Ty::Any | Ty::Unknown);
        if dynamic && matches!(prop, "get" | "has" | "delete") {
            let Some(arg0) = passed.first() else {
                return err(self.file, span, format!("`{prop}` needs a key"));
            };
            let (key, kt, kr) = self.passed(arg0)?;
            // A number or a string finds its slot in a table of any kind
            // without being boxed into the key the table would hold, so
            // `has` is that probe, and `get` reads the slot back where the
            // runtime can say what the values are.
            if prop != "delete"
                && let Some(slot) = self.dynamic_slot(recv.clone(), key.clone(), &kt, kr)
            {
                let found = self.into_temp(
                    RValue::Binary(BinOp::Ne, Operand::Copy(Place::Local(slot)), Operand::Const(Const::Undef)),
                    Ty::Bool, Repr::Int);
                if prop == "has" {
                    let (rv, _, _) = self.convert(RValue::Use(found), Ty::Bool, Repr::Int, &ty, repr);
                    return Ok((rv, ty, repr));
                }
                return self.dynamic_get(recv, slot, found, (key, kt, kr), (base, &vty), (ty, repr));
            }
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
                let call = self.rt_call("ts_map_slot_any_f64", vec![recv.clone(), number], Ty::Num, Repr::Int);
                self.map_read_slot(recv.clone(), call, &vty, ty.clone(), repr, None)
            } else {
                let (rv, bt, br) = self.convert(RValue::Use(key.clone()), kt.clone(), kr, &Ty::Unknown, Repr::F64);
                let boxed = self.materialise(rv, bt, br);
                let key = self.map_key(boxed, &kty);
                self.collection_lookup(prop, recv.clone(), key, &vty, (&ty, repr))
            };
            self.emit(StmtKind::Assign(Place::Local(out), rv));
            self.terminate(Term::Goto(join));
            self.start(adapt);
            let (rv, bt, br) = self.convert(RValue::Use(key), kt, kr, &Ty::Unknown, Repr::F64);
            let key = self.materialise(rv, bt, br);
            let fallback = self.collection_query(base)?;
            let operation = match prop { "get" => 0, "has" => 1, _ => 2 };
            let rv = self.rt_call("ts_map_query", vec![recv, key, Operand::Const(Const::Undef),
                Operand::Const(Const::Int(operation)), Operand::Const(Const::FnRef(fallback))],
                Ty::Unknown, Repr::F64);
            let (rv, _, _) = self.convert(rv, Ty::Unknown, Repr::F64, &ty, repr);
            self.emit(StmtKind::Assign(Place::Local(out), rv));
            self.terminate(Term::Goto(join));
            self.start(join);
            return Ok((RValue::Use(Operand::Copy(Place::Local(out))), ty, repr));
        }
        if dynamic && matches!(prop, "set" | "add") {
            let Some(arg0) = passed.first() else {
                return err(self.file, span, format!("`{prop}` needs a key"));
            };
            let (key, kt, kr) = self.passed(arg0)?;
            let val = if is_set {
                None
            } else {
                let Some(arg1) = passed.get(1) else {
                    return err(self.file, span, "`set` needs a value");
                };
                Some(self.passed(arg1)?)
            };
            let (krv, bkt, bkr) = self.convert(RValue::Use(key), kt, kr, &Ty::Unknown, Repr::F64);
            let key_u = self.materialise(krv, bkt, bkr);
            let val_u = match val {
                Some((v, vt, vr)) => {
                    let (vrv, bvt, bvr) = self.convert(RValue::Use(v), vt, vr, &Ty::Unknown, Repr::F64);
                    Some(self.materialise(vrv, bvt, bvr))
                }
                None => None,
            };
            let matches = self.rt_call(
                "ts_map_matches",
                vec![
                    recv.clone(),
                    Operand::Const(Const::Int(2)),
                    elem_ops_operand(&kty),
                    elem_ops_operand(if is_set { &Ty::Void } else { &vty }),
                ],
                Ty::Bool,
                Repr::Int,
            );
            let matches = self.materialise(matches, Ty::Bool, Repr::Int);
            let direct = self.fresh();
            let adapt = self.fresh();
            let join = self.fresh();
            self.terminate(Term::If { cond: matches, then: direct, else_: adapt });
            self.start(direct);
            let mkey = self.map_key(key_u.clone(), &kty);
            self.map_store(recv.clone(), mkey, val_u.clone());
            self.terminate(Term::Goto(join));
            self.start(adapt);
            let fallback = self.collection_query(base)?;
            let call = self.rt_call(
                "ts_map_query",
                vec![
                    recv.clone(),
                    key_u,
                    val_u.unwrap_or(Operand::Const(Const::Undef)),
                    Operand::Const(Const::Int(3)),
                    Operand::Const(Const::FnRef(fallback)),
                ],
                Ty::Unknown,
                Repr::F64,
            );
            let _ = self.materialise(call, Ty::Unknown, Repr::F64);
            self.terminate(Term::Goto(join));
            self.start(join);
            return Ok(self.convert(RValue::Use(recv), base.clone(), Repr::F64, &ty, repr));
        }

        let Some(arg0) = passed.first() else {
            return err(self.file, span, format!("`{prop}` needs a key"));
        };
        let (krv, kt, kr) = match arg0 {
            Passed::Written(e) => self.expr(e)?,
            Passed::Held(v, t, r) => (RValue::Use(v.clone()), t.clone(), *r),
        };
        let key = self.map_key_from(krv, kt, kr, &kty, !matches!(prop, "set" | "add"));

        match prop {
            "set" | "add" => {
                let value = if is_set {
                    None
                } else {
                    let Some(arg1) = passed.get(1) else {
                        return err(self.file, span, "`set` needs a value");
                    };
                    Some(self.passed_as(arg1, &vty, Repr::F64)?)
                };
                self.map_store(recv.clone(), key, value);
                Ok(self.convert(RValue::Use(recv), base.clone(), Repr::F64, &ty, repr))
            }
            "get" | "has" | "delete" => {
                Ok((self.collection_lookup(prop, recv, key, &vty, (&ty, repr)), ty, repr))
            }
            other => err(
                self.file,
                span,
                format!("`{other}` on a collection is not supported yet in the MIR builder"),
            ),
        }
    }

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
        if matches!(prop, "get" | "set" | "add" | "has" | "delete") {
            let passed = Self::written_args(c, None);
            return self.collection_method_args(prop, recv, base, &passed, ty, repr, span);
        }
        let (kty, vty) = match base {
            Ty::Map(k, v) => ((**k).clone(), (**v).clone()),
            Ty::Dict(v) => (Ty::Str, (**v).clone()),
            Ty::Set(t) => ((**t).clone(), (**t).clone()),
            _ => return err(self.file, span, "not a collection"),
        };
        let is_set = matches!(base, Ty::Set(_));
        let takes_key = matches!(prop, "getOrInsert" | "getOrInsertComputed");
        let key = match c.arguments.first().and_then(|a| a.as_expression()) {
            Some(e) if takes_key => {
                let (rv, t, r) = self.expr(e)?;
                Some(self.map_key_from(rv, t, r, &kty, true))
            }
            _ => None,
        };

        match prop {
            "getOrInsert" | "getOrInsertComputed" => {
                let Some(key) = key else {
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
                    Ty::Fn(Arc::new(crate::ty::FnTy::new(vec![kty.clone()], vty.clone())))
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
                    recv, key, key_arg, &vty, made, computed, ty.clone(), repr,
                );
                Ok((out, ty, repr))
            }
            "forEach" => {
                let Some(e) = c.arguments.first().and_then(|a| a.as_expression()) else {
                    return err(self.file, span, "`forEach` needs a function");
                };
                let want = Ty::Fn(Arc::new(crate::ty::FnTy::new(
                    if is_set {
                        vec![kty.clone(), kty.clone()]
                    } else {
                        vec![vty.clone(), kty.clone()]
                    },
                    Ty::Void,
                )));
                let (frv, ft, fr) = self.expr_as(e, &want, Repr::F64)?;
                let cb = self.materialise(frv, ft, fr);
                self.collection_for_each(recv, cb, base, is_set, span)?;
                Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::Int))
            }
            "clear" => {
                let rv = self.rt_call("ts_map_clear", vec![recv], Ty::Void, Repr::Int);
                self.emit(StmtKind::Eval(rv));
                Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::Int))
            }
            // The three views are cursors over the entries in place, so an
            // entry added after the cursor was made is reached, as node's is.
            "entries" | "keys" | "values" => {
                let walk = match prop {
                    "entries" => Walk::Entries,
                    "keys" => Walk::Keys,
                    _ => Walk::Values,
                };
                let (rv, out) = self.map_view_iterator(recv, base, walk, span)?;
                Ok((rv, out, Repr::F64))
            }
            other => err(self.file,
                span,
                format!("`{other}` on a collection is not supported yet in the MIR builder"),
            ),
        }
    }

    /// `m.get(k)` on a `Map<any, any>` for a number or a string key, with the
    /// slot already found: `undefined` where there is none, the value read as
    /// the declared type where the table holds exactly that, boxed into an
    /// `unknown` where its values have a shape one can hold, and through the
    /// query the table's own type wrote for anything else.
    fn dynamic_get(
        &mut self, recv: Operand, slot: LocalId, found: Operand, (key, kt, kr): (Operand, Ty, Repr),
        (base, vty): (&Ty, &Ty), (ty, repr): (Ty, Repr),
    ) -> R<(RValue, Ty, Repr)> {
        let out = self.temp(ty.clone(), repr);
        let hit = self.fresh();
        let miss = self.fresh();
        let join = self.fresh();
        self.terminate(Term::If { cond: found, then: hit, else_: miss });
        self.start(miss);
        let (rv, _, _) = self.convert(RValue::Use(Operand::Const(Const::Undef)), Ty::Undef, Repr::F64, &ty, repr);
        self.emit(StmtKind::Assign(Place::Local(out), rv));
        self.terminate(Term::Goto(join));
        // The slot is read as the value type where the table holds exactly
        // that, which a table this type was declared with does and one that
        // arrived through a wider type may not.
        self.start(hit);
        let vops = elem_ops_operand(vty);
        let same = self.rt_call("ts_map_values_are", vec![recv.clone(), vops], Ty::Bool, Repr::Int);
        let same = self.materialise(same, Ty::Bool, Repr::Int);
        let direct = self.fresh();
        let other = self.fresh();
        self.terminate(Term::If { cond: same, then: direct, else_: other });
        self.start(direct);
        let rv = self.map_read_slot(recv.clone(), RValue::Use(Operand::Copy(Place::Local(slot))),
            vty, ty.clone(), repr, None);
        self.emit(StmtKind::Assign(Place::Local(out), rv));
        self.terminate(Term::Goto(join));
        // Values of a kind an `unknown` has a shape for are boxed here; a
        // class or a narrower sum goes through the query the table's own type
        // wrote, with the key boxed the way it takes.
        self.start(other);
        let adapt = self.fresh();
        let boxable = self.rt_call("ts_map_values_boxable", vec![recv.clone()], Ty::Bool, Repr::Int);
        let boxable = self.materialise(boxable, Ty::Bool, Repr::Int);
        let build = self.fresh();
        self.terminate(Term::If { cond: boxable, then: build, else_: adapt });
        self.start(build);
        let word = self.rt_call("ts_map_slot_unknown",
            vec![recv.clone(), Operand::Copy(Place::Local(slot))], Ty::Num, Repr::Int);
        let bits = self.into_temp(word, Ty::Num, Repr::Int);
        let value = self.into_temp(RValue::FromBits(bits, Ty::Unknown), Ty::Unknown, Repr::F64);
        let (rv, _, _) = self.convert(RValue::Use(value), Ty::Unknown, Repr::F64, &ty, repr);
        self.emit(StmtKind::Assign(Place::Local(out), rv));
        self.terminate(Term::Goto(join));
        self.start(adapt);
        let (rv, bt, br) = self.convert(RValue::Use(key), kt, kr, &Ty::Unknown, Repr::F64);
        let boxed = self.materialise(rv, bt, br);
        let fallback = self.collection_query(base)?;
        let rv = self.rt_call("ts_map_query", vec![recv, boxed,
            Operand::Const(Const::Undef),
            Operand::Const(Const::Int(0)), Operand::Const(Const::FnRef(fallback))],
            Ty::Unknown, Repr::F64);
        let (rv, _, _) = self.convert(rv, Ty::Unknown, Repr::F64, &ty, repr);
        self.emit(StmtKind::Assign(Place::Local(out), rv));
        self.terminate(Term::Goto(join));
        self.start(join);
        Ok((RValue::Use(Operand::Copy(Place::Local(out))), ty, repr))
    }

    /// The slot a number or a string has in a table whose key kind the type
    /// does not say, as a local borrowing the receiver; `None` for a key of
    /// any other type, which has to be boxed to be looked up.
    fn dynamic_slot(&mut self, recv: Operand, key: Operand, kt: &Ty, kr: Repr) -> Option<LocalId> {
        if !primitive_key(kt) {
            return None;
        }
        let call = if matches!(kt.inner(), Ty::Num | Ty::NumSet(_)) {
            if kr == Repr::Int {
                self.rt_call("ts_map_slot_any_int", vec![recv.clone(), key], Ty::Num, Repr::Int)
            } else {
                let (rv, nt, nr) = self.convert(RValue::Use(key), kt.clone(), kr, &Ty::Num, Repr::F64);
                let number = self.materialise(rv, nt, nr);
                self.rt_call("ts_map_slot_any_f64", vec![recv.clone(), number], Ty::Num, Repr::Int)
            }
        } else if matches!(kt.inner(), Ty::Str | Ty::StrLit(_) | Ty::StrSet(_)) {
            self.rt_call("ts_map_slot_any_str", vec![recv.clone(), key], Ty::Num, Repr::Int)
        } else {
            return None;
        };
        let slot = self.slot_temp(Ty::Num, Repr::Int, &recv);
        self.emit(StmtKind::Assign(Place::Local(slot), call));
        Some(slot)
    }

    /// `m.get(k) as T | undefined` where the map's values are `any`, for a
    /// `T` that is a number or a string: the slot without boxing the key, and
    /// the value read as `T` by what the runtime says the table holds, with
    /// the narrowing's own failure where it holds something else. Through
    /// the general path the value was boxed into an `unknown` to be unboxed
    /// by the cast, which on `benchmarks/core/map_dynamic.ts` was two
    /// allocations and two calls a lookup.
    ///
    /// `None` where the shape is not this one, and the cast lowers as it did.
    pub(in crate::build) fn dynamic_map_narrow(
        &mut self, c: &'a CallExpression<'a>, want: &Ty,
    ) -> R<Option<(RValue, Ty, Repr)>> {
        let Expression::StaticMemberExpression(m) = &c.callee else { return Ok(None) };
        if c.optional || m.optional || m.property.name.as_str() != "get" || c.arguments.len() != 1 {
            return Ok(None);
        }
        let Some(key_expr) = c.arguments[0].as_expression() else { return Ok(None) };
        let recv_ty = self.node_ty(m.object.node_id());
        let Ty::Map(kty, vty) = recv_ty.inner() else { return Ok(None) };
        if !matches!(**vty, Ty::Any | Ty::Unknown) || !matches!(**kty, Ty::Any | Ty::Unknown) {
            return Ok(None);
        }
        let nullish = want.nullish().unwrap_or(crate::ty::Nullish { null: false, undef: false });
        if !matches!(want.inner(), Ty::Num | Ty::Str) {
            return Ok(None);
        }
        if !primitive_key(&self.node_ty(key_expr.node_id())) {
            return Ok(None);
        }
        let (rrv, rt, rr) = self.expr(&m.object)?;
        let recv = self.materialise(rrv, rt, rr);
        let (krv, kt, kr) = self.expr(key_expr)?;
        let key = self.materialise(krv, kt.clone(), kr);
        let slot = self.dynamic_slot(recv.clone(), key, &kt, kr).expect("a number or a string key finds its slot");
        let found = self.into_temp(
            RValue::Binary(BinOp::Ne, Operand::Copy(Place::Local(slot)), Operand::Const(Const::Undef)),
            Ty::Bool, Repr::Int);
        let hit = self.fresh();
        let miss = self.fresh();
        let join = self.fresh();
        let bad = self.fresh();
        let good = self.fresh();
        // The value as `T | null | undefined`, with the absence a miss is.
        let full = want.inner().clone().opt_with(crate::ty::Nullish { null: true, undef: true });
        let out = self.temp(full.clone(), Repr::F64);
        self.terminate(Term::If { cond: found, then: hit, else_: miss });
        self.start(miss);
        let (rv, _, _) = self.convert(RValue::Use(Operand::Const(Const::Undef)), Ty::Undef, Repr::F64, &full, Repr::F64);
        self.emit(StmtKind::Assign(Place::Local(out), rv));
        self.terminate(Term::Goto(join));
        self.start(hit);
        let read = self.dynamic_slot_read(recv, slot, want.inner(), bad);
        self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(read)));
        self.terminate(Term::Goto(join));
        self.start(join);
        // An absence the cast did not name is what the cast throws on, the
        // same as the checked narrowing it stands in for.
        let value = Operand::Copy(Place::Local(out));
        let mut refused = Operand::Const(Const::Bool(false));
        for (allowed, absent) in [(nullish.undef, Const::Undef), (nullish.null, Const::Null)] {
            if allowed {
                continue;
            }
            let hit_absent = self.into_temp(
                RValue::Binary(BinOp::Eq, value.clone(), Operand::Const(absent)), Ty::Bool, Repr::Int);
            refused = self.into_temp(RValue::Binary(BinOp::BitOr, refused, hit_absent), Ty::Bool, Repr::Int);
        }
        self.terminate(Term::If { cond: refused, then: bad, else_: good });
        self.start(bad);
        let refuse = self.rt_call("ts_unknown_cast", vec![], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(refuse));
        self.terminate(Term::Unreachable);
        self.start(good);
        let (rv, t, r) = self.convert_unguarded(RValue::Use(value), full, Repr::F64, want, Repr::F64);
        Ok(Some((rv, t, r)))
    }

    /// What a slot of a `Map<any, any>` holds, read as `T | null | undefined`
    /// for a `T` that is a number or a string, by what the runtime says the
    /// table's values are. `bad` is taken for a slot holding anything else,
    /// which is the narrowing's own failure.
    fn dynamic_slot_read(&mut self, recv: Operand, slot: LocalId, to: &Ty, bad: BlockId) -> Operand {
        let full = to.clone().opt_with(crate::ty::Nullish { null: true, undef: true });
        let slot = Operand::Copy(Place::Local(slot));
        let ok = self.fresh();
        if to.is_num() {
            let bits = self.rt_call("ts_map_slot_read_number", vec![recv, slot], Ty::Num, Repr::Int);
            let bits = self.into_temp(bits, Ty::Num, Repr::Int);
            let other = self.into_temp(
                RValue::Binary(BinOp::Eq, bits.clone(), Operand::Const(Const::Int(crate::ty::MAP_NOT_A_NUMBER as i64))),
                Ty::Bool,
                Repr::Int,
            );
            self.terminate(Term::If { cond: other, then: bad, else_: ok });
            self.start(ok);
            return self.into_temp(RValue::FromBits(bits, full.clone()), full, Repr::F64);
        }
        let holds = self.rt_call("ts_map_slot_holds_string", vec![recv.clone(), slot.clone()], Ty::Bool, Repr::Int);
        let holds = self.materialise(holds, Ty::Bool, Repr::Int);
        self.terminate(Term::If { cond: holds, then: ok, else_: bad });
        self.start(ok);
        let rv = self.rt_call("ts_map_slot_read_string", vec![recv, slot], full.clone(), Repr::F64);
        self.into_temp(rv, full, Repr::F64)
    }

    /// `m.get(k) ?? d` and `r[k] ?? d`: the slot, and `d` where there is
    /// none.
    ///
    /// Lowered apart, the lookup answers `T | undefined` as a number's spare
    /// NaN or a null pointer and `??` tests for it, and the optimiser cannot
    /// fold that test on the hit path because nothing tells it a stored
    /// number is never the sentinel. Testing the slot instead is the same
    /// question with an answer the optimiser can see: six instructions off
    /// every turn of `benchmarks/core/map_typed.ts`, and the shape a counter
    /// written as `counts[w] ?? 0` is.
    ///
    /// A cast over the lookup, `(m.get(k) as T | undefined) ?? d` on a map
    /// whose values are `any`, is the same shape with the narrowing done on
    /// the value the slot holds: an absence the cast allows is `d`, one it
    /// does not is the cast's own failure, and a value of another type is
    /// that failure too, exactly as the checked narrowing it stands in for.
    /// Where the map's type says nothing about the table, the runtime reads
    /// the slot as `T` by what its values are.
    ///
    /// `None` where the shape is not this one, and `??` lowers as it did.
    pub(in crate::build) fn lookup_or(
        &mut self, left: &'a Expression<'a>, right: &'a Expression<'a>, ty: &Ty, repr: Repr,
    ) -> R<Option<(RValue, Ty, Repr)>> {
        // `as T | undefined` written over a lookup that already answers that
        // is the programmer restating the type, and is read through; one that
        // narrows is kept to be done on the value.
        let mut left = left.without_parentheses();
        let mut cast: Option<Ty> = None;
        while let Expression::TSAsExpression(a) = left {
            let (Some(to), Some(from)) = (self.node_ty_opt(a.node_id()), self.node_ty_opt(a.expression.node_id())) else {
                return Ok(None);
            };
            if to != from {
                if cast.is_some() {
                    return Ok(None);
                }
                cast = Some(to);
            }
            left = a.expression.without_parentheses();
        }
        let (object, key_expr, kty, vty) = match left {
            Expression::CallExpression(c) => {
                let Expression::StaticMemberExpression(m) = &c.callee else { return Ok(None) };
                if c.optional || m.optional || m.property.name.as_str() != "get" || c.arguments.len() != 1 {
                    return Ok(None);
                }
                let Some(key_expr) = c.arguments[0].as_expression() else { return Ok(None) };
                let Ty::Map(k, v) = self.node_ty(m.object.node_id()).inner().clone() else { return Ok(None) };
                (&m.object, key_expr, Arc::unwrap_or_clone(k), Arc::unwrap_or_clone(v))
            }
            Expression::ComputedMemberExpression(m) => {
                if m.optional {
                    return Ok(None);
                }
                let Ty::Dict(v) = self.node_ty(m.object.node_id()).inner().clone() else { return Ok(None) };
                // A number names the entry its digits spell, which is a
                // conversion the ordinary read makes and this probe does not.
                if !matches!(self.node_ty(m.expression.node_id()), Ty::Str | Ty::StrLit(_) | Ty::StrSet(_)) {
                    return Ok(None);
                }
                (&m.object, &m.expression, Ty::Str, Arc::unwrap_or_clone(v))
            }
            _ => return Ok(None),
        };
        // Without a cast, a value that may itself be an absence still has to
        // be tested; with one, the values have to be `any` and the cast a
        // number or a string, which is what the runtime can read a slot as.
        let narrow = match &cast {
            None => {
                if vty.nullish().is_some()
                    || matches!(vty.inner(), Ty::Any | Ty::Unknown | Ty::Sum(_) | Ty::Void | Ty::Never)
                {
                    return Ok(None);
                }
                None
            }
            Some(to) => {
                if !matches!(vty, Ty::Any | Ty::Unknown) || !matches!(to.inner(), Ty::Num | Ty::Str) {
                    return Ok(None);
                }
                Some((to.inner().clone(), to.nullish().unwrap_or(crate::ty::Nullish { null: false, undef: false })))
            }
        };
        let dynamic = matches!(kty, Ty::Any | Ty::Unknown) && matches!(vty, Ty::Any | Ty::Unknown);
        // Decided before anything is built: a lowering that backed out after
        // emitting the receiver would have the caller emit it a second time.
        if dynamic && !primitive_key(&self.node_ty(key_expr.node_id())) {
            return Ok(None);
        }
        let (rrv, rt, rr) = self.expr(object)?;
        let recv = self.materialise(rrv, rt, rr);
        let (krv, kt, kr) = self.expr(key_expr)?;
        let slot = if dynamic {
            let key = self.materialise(krv, kt.clone(), kr);
            self.dynamic_slot(recv.clone(), key, &kt, kr).expect("a number or a string key finds its slot")
        } else {
            let key = self.map_key_from(krv, kt, kr, &kty, true);
            let call = self.map_slot_call(recv.clone(), key, Ty::Num, Repr::Int);
            let held = crate::own::table::runtime_counts(&vty);
            let (slot_ty, slot_repr) = if held { (vty.clone(), Repr::F64) } else { (Ty::Num, Repr::Int) };
            let slot = self.slot_temp(slot_ty, slot_repr, &recv);
            self.emit(StmtKind::Assign(Place::Local(slot), call));
            slot
        };
        let out = self.temp(ty.clone(), repr);
        let found = self.into_temp(
            RValue::Binary(BinOp::Ne, Operand::Copy(Place::Local(slot)), Operand::Const(Const::Undef)),
            Ty::Bool, Repr::Int);
        let hit = self.fresh();
        let miss = self.fresh();
        let join = self.fresh();
        let bad = self.fresh();
        self.terminate(Term::If { cond: found, then: hit, else_: miss });
        self.start(hit);
        match &narrow {
            None => {
                let held = crate::own::table::runtime_counts(&vty);
                let v = if held {
                    self.into_temp(RValue::Load(Place::Cell(slot)), vty.clone(), Repr::F64)
                } else {
                    let bits = self.into_temp(RValue::Load(Place::Cell(slot)), Ty::Num, Repr::Int);
                    self.into_temp(RValue::FromBits(bits, vty.clone()), vty.clone(), Repr::F64)
                };
                let (conv, _, _) = self.convert(RValue::Use(v), vty, Repr::F64, ty, repr);
                self.emit(StmtKind::Assign(Place::Local(out), conv));
                self.terminate(Term::Goto(join));
            }
            Some((to, nullish)) if dynamic => {
                let value = self.dynamic_slot_read(recv.clone(), slot, to, bad);
                let full = to.clone().opt_with(crate::ty::Nullish { null: true, undef: true });
                let arms = LookupArms { out, miss, bad, join };
                self.absent_or_narrowed(value, &full, (to, *nullish), (ty, repr), arms);
            }
            Some((to, nullish)) => {
                let v = self.into_temp(RValue::Load(Place::Cell(slot)), Ty::Unknown, Repr::F64);
                let arms = LookupArms { out, miss, bad, join };
                self.absent_or_narrowed(v, &Ty::Unknown, (to, *nullish), (ty, repr), arms);
            }
        }
        self.start(bad);
        let refuse = self.rt_call("ts_unknown_cast", vec![], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(refuse));
        self.terminate(Term::Unreachable);
        self.start(miss);
        // A key that is not there is `undefined`, which a cast naming no
        // absence refuses before `??` could answer.
        if narrow.as_ref().is_some_and(|(_, nullish)| !nullish.undef) {
            self.terminate(Term::Goto(bad));
        } else {
            let (rrv, _, _) = self.expr_as(right, ty, repr)?;
            self.emit(StmtKind::Assign(Place::Local(out), rrv));
            self.terminate(Term::Goto(join));
        }
        self.start(join);
        Ok(Some((RValue::Use(Operand::Copy(Place::Local(out))), ty.clone(), repr)))
    }

    /// The hit arm of a cast over a lookup: an absence the cast allows takes
    /// `??`'s right side, one it does not is the cast's failure, and a value
    /// is narrowed to `T` with the failure on the same block.
    fn absent_or_narrowed(
        &mut self, value: Operand, of: &Ty, (to, nullish): (&Ty, crate::ty::Nullish),
        (ty, repr): (&Ty, Repr), arms: LookupArms,
    ) {
        for (allowed, absent) in [(nullish.undef, Const::Undef), (nullish.null, Const::Null)] {
            let is = self.into_temp(RValue::Binary(BinOp::Eq, value.clone(), Operand::Const(absent)), Ty::Bool, Repr::Int);
            let next = self.fresh();
            self.terminate(Term::If { cond: is, then: if allowed { arms.miss } else { arms.bad }, else_: next });
            self.start(next);
        }
        if *of == Ty::Unknown {
            let ok = self.narrow_test(&value, of, to).expect("a number or a string narrows out of an unknown");
            let good = self.fresh();
            self.terminate(Term::If { cond: ok, then: good, else_: arms.bad });
            self.start(good);
        }
        let (rv, t, r) = self.convert_unguarded(RValue::Use(value), of.clone(), Repr::F64, to, Repr::F64);
        let narrowed = self.materialise(rv, t, r);
        let (conv, _, _) = self.convert(RValue::Use(narrowed), to.clone(), Repr::F64, ty, repr);
        self.emit(StmtKind::Assign(Place::Local(arms.out), conv));
        self.terminate(Term::Goto(arms.join));
    }

    fn collection_lookup(
        &mut self, prop: &str, recv: Operand, key: MapKey,
        value: &Ty, (ty, repr): (&Ty, Repr),
    ) -> RValue {
        match prop {
            "get" => self.map_read(recv, key, value, ty.clone(), repr),
            "has" => {
                let rv = self.map_slot_call(recv, key, Ty::Undef, Repr::F64);
                let slot = self.materialise(rv, Ty::Undef, Repr::F64);
                RValue::Binary(BinOp::Ne, slot, Operand::Const(Const::Undef))
            }
            "delete" => {
                let (kn, ks) = self.map_key_pair(key);
                self.rt_call("ts_map_delete", vec![recv, kn, ks], Ty::Bool, Repr::Int)
            }
            _ => unreachable!("a collection query is get, has or delete"),
        }
    }

    /// A key as the table's typed entry points take it: a number at the
    /// representation the program holds it, a string, or the general pair.
    ///
    /// The pair is a number and a pointer, only one of which the map reads.
    /// An object goes in the pointer slot the way a string does, and the map
    /// compares it by identity rather than by its bytes. Coercing it to a
    /// number instead produced a `sitofp` of a pointer, which is IR that does
    /// not verify.
    pub(in crate::build) fn map_key(&mut self, o: Operand, kty: &Ty) -> MapKey {
        if kty.is_bool() {
            return MapKey::F64(self.bool_to_number(o, Repr::F64));
        }
        // An optional number is a double with two NaNs spoken for, and it
        // goes in the number half of the pair as the double it is: the
        // pointer half is not sixty-four bits on every target.
        if matches!(kty, Ty::Opt(inner, _) if inner.is_num()) {
            return MapKey::Any { kn: o, ks: Operand::Const(Const::Undef) };
        }
        if matches!(kty, Ty::Num | Ty::NumSet(_)) {
            return match self.operand_repr(&o) {
                Repr::Int => MapKey::Int(o),
                held => MapKey::F64(self.coerce(o, Ty::Num, held, Repr::F64)),
            };
        }
        if matches!(kty, Ty::Str | Ty::StrLit(_) | Ty::StrSet(_)) {
            return MapKey::Str(o);
        }
        MapKey::Any { kn: Operand::Const(Const::F64(0)), ks: o }
    }

    /// A key from the value the program wrote, converted to the map's key type
    /// at the representation it already has: a number the program holds as an
    /// `i64` reaches the table as one, and hashes without a conversion.
    ///
    /// A number or a string looked up in a table keyed by a sum is probed
    /// under the member's tag rather than boxed into the key the table would
    /// hold, which for `Map<any, V>` was a cell allocated and freed per
    /// lookup. A store keeps the key, so it boxes as before.
    pub(in crate::build) fn map_key_from(&mut self, rv: RValue, ty: Ty, repr: Repr, kty: &Ty, lookup: bool) -> MapKey {
        if lookup && matches!(kty.inner(), Ty::Sum(_) | Ty::Unknown | Ty::Any) {
            let of = if matches!(kty.inner(), Ty::Any) { Ty::Unknown } else { kty.inner().clone() };
            let primitive = match ty.inner() {
                Ty::Num | Ty::NumSet(_) => Some(Ty::Num),
                Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) => Some(Ty::Str),
                _ => None,
            };
            if let Some(member) = primitive
                && let Some(tag) = self.tagged_member_for(&of, &member).and_then(|m| self.a.slot_of(&of, &m)).map(|(_, tag)| tag)
            {
                let (rv, t, r) = self.convert(rv, ty, repr, &member, if member.is_num() { repr } else { Repr::F64 });
                let o = self.materialise(rv, t, r);
                return match (member, r) {
                    (Ty::Str, _) => MapKey::SumStr(o, tag, of),
                    (_, Repr::Int) => MapKey::SumInt(o, tag, of),
                    _ => MapKey::SumF64(o, tag, of),
                };
            }
        }
        let wr = if matches!(kty, Ty::Num | Ty::NumSet(_)) && ty.is_num() { repr } else { Repr::F64 };
        let (rv, t, r) = self.convert(rv, ty, repr, kty, wr);
        let o = self.materialise(rv, t, r);
        self.map_key(o, kty)
    }

    /// The general pair for a typed key, for the helpers that take only that.
    pub(in crate::build) fn map_key_pair(&mut self, key: MapKey) -> (Operand, Operand) {
        match key {
            MapKey::Int(k) => {
                (self.coerce(k, Ty::Num, Repr::Int, Repr::F64), Operand::Const(Const::Undef))
            }
            MapKey::F64(k) => (k, Operand::Const(Const::Undef)),
            MapKey::Str(k) => (Operand::Const(Const::F64(0)), k),
            MapKey::SumInt(k, _, of) => {
                let (rv, t, r) = self.convert(RValue::Use(k), Ty::Num, Repr::Int, &of, Repr::F64);
                (Operand::Const(Const::F64(0)), self.materialise(rv, t, r))
            }
            MapKey::SumF64(k, _, of) => {
                let (rv, t, r) = self.convert(RValue::Use(k), Ty::Num, Repr::F64, &of, Repr::F64);
                (Operand::Const(Const::F64(0)), self.materialise(rv, t, r))
            }
            MapKey::SumStr(k, _, of) => {
                let (rv, t, r) = self.convert(RValue::Use(k), Ty::Str, Repr::F64, &of, Repr::F64);
                (Operand::Const(Const::F64(0)), self.materialise(rv, t, r))
            }
            MapKey::Any { kn, ks } => (kn, ks),
        }
    }
}

/// One turn of a walk over a table, as the loop asked for it: the key, the
/// value, or both halves of the entry at the position, each read through an
/// interior pointer borrowing the table, with the type it is read as. A
/// number is a double either side, which is how the table holds it.
pub(in crate::build) enum WalkItem {
    Key(Operand, Ty),
    Value(Operand, Ty),
    Entry { key: Operand, kty: Ty, val: Operand, vty: Ty },
}

impl WalkItem {
    /// The element the walk yields, which for an entry is the `[K, V]` pair.
    pub(in crate::build) fn element(self, b: &mut Builder<'_>, span: Span) -> R<(Operand, Ty)> {
        match self {
            WalkItem::Key(k, kty) => {
                let kr = b.operand_repr(&k);
                Ok((b.coerce(k, kty.clone(), kr, Repr::F64), kty))
            }
            WalkItem::Value(v, vty) => {
                let vr = b.operand_repr(&v);
                Ok((b.coerce(v, vty.clone(), vr, Repr::F64), vty))
            }
            WalkItem::Entry { key, kty, val, vty } => b.table_pair(key, &kty, val, &vty, span),
        }
    }
}

/// The kind of key a table is made with. The runtime keeps the three apart
/// because hashing and comparing them are different operations: a number by
/// value, a string by its bytes, and anything else by identity, which is what
/// the specification says two objects are equal by.
/// The helper that snapshots a set's members as an array: the keys as they
/// are, or boxed by what the table holds where the type said nothing of them.
pub(in crate::build) fn set_snapshot(elem: &Ty) -> &'static str {
    if matches!(elem.inner(), Ty::Unknown | Ty::Any) { "ts_map_keys_unknown" } else { "ts_map_keys" }
}

pub(in crate::build) fn key_kind(kty: &Ty) -> i64 {
    match kty {
        Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) => 1,
        Ty::Num | Ty::NumSet(_) | Ty::Bool | Ty::BoolLit(_) => 0,
        _ => 2,
    }
}

/// A key a table of any kind can be probed by without boxing it: a number or
/// a string.
fn primitive_key(ty: &Ty) -> bool {
    matches!(ty.inner(), Ty::Num | Ty::NumSet(_) | Ty::Str | Ty::StrLit(_) | Ty::StrSet(_))
}

/// The blocks a fused lookup joins at: its answer, the arm that takes `??`'s
/// right side, the cast's failure and the block after.
struct LookupArms {
    out: LocalId,
    miss: BlockId,
    bad: BlockId,
    join: BlockId,
}

/// A key the way the table is asked for it. The runtime keeps three kinds of
/// key apart, and where the map's type says which, the lookup is that kind's
/// own probe with the hash and the comparison written in, which is what lets
/// it inline; where it does not, the general entry reads `key_kind` and the
/// pair carries whichever half is live.
#[derive(Clone)]
pub(in crate::build) enum MapKey {
    Int(Operand),
    F64(Operand),
    Str(Operand),
    /// A number or a string looked up in a table keyed by a sum, under the
    /// tag the sum holds that member at, with the sum for the one operation
    /// that has to box it after all: a store keeps the key.
    SumInt(Operand, u8, Ty),
    SumF64(Operand, u8, Ty),
    SumStr(Operand, u8, Ty),
    Any { kn: Operand, ks: Operand },
}

/// `Map` and `Set` together: the receiver is what says which, and the two
/// share every member whose name they share.
pub fn method<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let recv = cx.receiver(b)?;
    let base = cx.recv_ty.clone();
    b.collection_method(cx.name(), recv, &base, cx.call, cx.ty, cx.repr, cx.span)
}

/// `Map.prototype.{get, set, has, delete}` via `Lower::Args` so direct calls
/// and interface witness thunks share one lowering.
pub fn method_args<'a>(b: &mut Builder<'a>, cx: Args<'a>) -> R<(RValue, Ty, Repr)> {
    let recv = cx.receiver(b)?;
    let base = cx.recv_ty.clone();
    b.collection_method_args(cx.name(), recv, &base, &cx.passed, cx.ty, cx.repr, cx.span)
}
