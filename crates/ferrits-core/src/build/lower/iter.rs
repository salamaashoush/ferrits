//! `next` on an iterator, a generator and an async generator.

use std::sync::Arc;
use super::super::*;
use super::Cx;
use crate::api::map::Walk;

impl<'a> Builder<'a> {
    pub(in crate::build) fn boxed_iterator(&mut self, value: Operand) -> R<Operand> {
        let result = Ty::Iter(Arc::new(Ty::Any));
        let name = if let Some(name) = self.boxed_iterators.get(&Ty::Unknown) { name.clone() } else {
            let name = "ts.iter.boxed.from".to_string();
            self.boxed_iterators.insert(Ty::Unknown, name.clone());
            if self.defer_witnesses {
                self.defer_helper(crate::build::DeferredHelper::BoxedIterator {
                    name: name.clone(),
                    elem: Ty::Any,
                });
            } else {
                let body = self.build_boxed_iterator_body(&name, &Ty::Any)?;
                self.extra.push(body);
            }
            name
        };
        Ok(self.into_temp(RValue::Call { func: Callee::Static(name), args: vec![value] }, result, Repr::F64))
    }

    pub(in crate::build) fn build_boxed_iterator_body(&mut self, name: &str, elem: &Ty) -> R<Body> {
        let result = Ty::Iter(Arc::new(elem.clone()));
        let saved = self.swap_out();
        let saved_unwind_entry = std::mem::take(&mut self.unwind_entry);
        self.body = Body::new(name.to_string(), (result, Repr::F64));
        self.body.small = true;
        let input = self.body.new_local(Ty::Unknown, Repr::F64, None);
        self.body.params.push(input);
        let entry = self.fresh();
        self.start_entry(entry);
        let built = self.boxed_iterator_body(Operand::Copy(Place::Local(input)), elem);
        let body = std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int)));
        self.unwind_entry = saved_unwind_entry;
        self.swap_in(saved);
        built?;
        Ok(body)
    }

    /// `Array.from(value)` over an `unknown`/`any` value: throws `TypeError`
    /// on `null`/`undefined`, drains any boxed iterable via `boxed_iterator`,
    /// and returns an empty array for non-iterable values, matching Node.
    pub(in crate::build) fn array_from_unknown(&mut self, value: Operand, ty: Ty, _span: Span) -> R<RValue> {
        let out = self.temp(ty.clone(), Repr::F64);
        let done = self.fresh();
        let iter_b = self.fresh();
        let empty_b = self.fresh();

        // Check for null/undefined (tag 0).
        let tag = self.into_temp(RValue::SumTag(value.clone()), Ty::Num, Repr::Int);
        let null_tag = self.a.slot_of(&Ty::Unknown, &Ty::Null).map(|(_, t)| i64::from(t)).unwrap_or(0);
        let is_null = self.into_temp(
            RValue::Binary(BinOp::Eq, tag.clone(), Operand::Const(Const::Int(null_tag))),
            Ty::Bool,
            Repr::Int,
        );
        let null_b = self.fresh();
        let non_null = self.fresh();
        self.terminate(Term::If { cond: is_null, then: null_b, else_: non_null });

        self.start(null_b);
        let throws = self.rt_call("ts_keys_of_nothing", vec![], Ty::Array(Arc::new(Ty::Str)), Repr::F64);
        self.emit(StmtKind::Eval(throws));
        self.terminate(Term::Goto(empty_b));

        self.start(non_null);
        // Str and Array(Unknown) are directly iterable.
        for direct in [Ty::Str, Ty::Array(Arc::new(Ty::Unknown))] {
            if let Some((_, t)) = self.a.slot_of(&Ty::Unknown, &direct) {
                let cond = self.into_temp(
                    RValue::Binary(BinOp::Eq, tag.clone(), Operand::Const(Const::Int(i64::from(t)))),
                    Ty::Bool,
                    Repr::Int,
                );
                let next = self.fresh();
                self.terminate(Term::If { cond, then: iter_b, else_: next });
                self.start(next);
            }
        }
        // Described iterable types (Tuple, Gen, Iter, Map, Set, iterable Class, TypedArray).
        let desc_iterables: Vec<Ty> = self
            .a
            .described
            .iter()
            .filter(|ty| {
                self.desc_or_subclass_allowed(ty)
                    && match ty {
                        Ty::Tuple(_)
                        | Ty::Gen(..)
                        | Ty::Iter(_)
                        | Ty::Map(..)
                        | Ty::Set(_)
                        | Ty::TypedArray(_) => true,
                        Ty::Class(name) => self
                            .a
                            .classes
                            .get(name)
                            .is_some_and(|class| class.methods.contains_key(crate::infer::ITERATOR)),
                        _ => false,
                    }
            })
            .cloned()
            .collect();
        for dty in desc_iterables {
            let test = RValue::DescIs {
                value: value.clone(),
                ask: DescAsk::Exact(dty),
                tag: self.desc_tag(&Ty::Unknown),
            };
            let cond = self.into_temp(test, Ty::Bool, Repr::Int);
            let next = self.fresh();
            self.terminate(Term::If { cond, then: iter_b, else_: next });
            self.start(next);
        }
        self.terminate(Term::Goto(empty_b));

        self.start(iter_b);
        let it = self.boxed_iterator(value)?;
        let drained = self.rt_call("ts_iter_rest", vec![it], ty.clone(), Repr::F64);
        self.emit(StmtKind::Assign(Place::Local(out), drained));
        self.terminate(Term::Goto(done));

        self.start(empty_b);
        let elem = match ty.inner() {
            Ty::Array(e) => (**e).clone(),
            _ => Ty::Unknown,
        };
        let empty = RValue::Array { elem, elem_repr: Repr::F64, items: vec![], on_stack: false };
        self.emit(StmtKind::Assign(Place::Local(out), empty));
        self.terminate(Term::Goto(done));

        self.start(done);
        Ok(RValue::Use(Operand::Copy(Place::Local(out))))
    }

    fn boxed_iterator_body(&mut self, value: Operand, elem: &Ty) -> R<()> {
        let result = Ty::Iter(Arc::new(elem.clone()));
        let out = self.temp(result.clone(), Repr::F64);
        let join = self.fresh();
        for ty in [Ty::Str, Ty::Array(Arc::new(Ty::Unknown))] {
            let (slot, tag) = self.a.slot_of(&Ty::Unknown, &ty).expect("unknown iterable tag");
            let tag_value = self.into_temp(RValue::SumTag(value.clone()), Ty::Num, Repr::Int);
            let test = RValue::Binary(BinOp::Eq, tag_value, Operand::Const(Const::Int(i64::from(tag))));
            let test = self.into_temp(test, Ty::Bool, Repr::Int);
            let found = self.fresh();
            let next = self.fresh();
            self.terminate(Term::If { cond: test, then: found, else_: next });
            self.start(found);
            let raw = self.into_temp(RValue::SumGet { value: value.clone(), ty: ty.clone(), slot }, ty.clone(), Repr::F64);
            let (raw, ty) = match ty {
                Ty::Str => {
                    let ty = Ty::Array(Arc::new(Ty::Str));
                    let rv = self.rt_call("ts_str_chars", vec![raw], ty.clone(), Repr::F64);
                    (self.into_temp(rv, ty.clone(), Repr::F64), ty)
                }
                ty => (raw, ty),
            };
            let callback = self.boxed_iterator_callback(&ty)?;
            let rv = self.rt_call(
                "ts_iter_adapt",
                vec![
                    raw,
                    Operand::Const(Const::ValueOps(ty)),
                    Operand::Const(Const::FnRef(callback)),
                    Operand::Const(Const::Undef),
                    Operand::Const(Const::ValueOps(Ty::Unknown)),
                ],
                result.clone(),
                Repr::F64,
            );
            self.emit(StmtKind::Assign(Place::Local(out), rv));
            self.terminate(Term::Goto(join));
            self.start(next);
        }
        self.desc_switch(
            &value,
            Some(&Ty::Unknown),
            join,
            |me, ty| match ty {
                Ty::Tuple(_) | Ty::Gen(..) | Ty::Iter(_) | Ty::Map(..) | Ty::Set(_) | Ty::TypedArray(_) => true,
                Ty::Class(name) => me
                    .a
                    .classes
                    .get(name)
                    .is_some_and(|class| class.methods.contains_key(crate::infer::ITERATOR)),
                _ => false,
            },
            |me, raw, ty| {
                let (raw, ty) = match ty {
                    Ty::Class(name) => {
                        let Some((iterator, _, ty)) = me.iteration_method(&raw, name, false)? else {
                            return err(me.file, me.span, format!("boxed iteration over `{name}` needs an iterator method"));
                        };
                        (iterator, ty)
                    }
                    ty => (raw, ty.clone()),
                };
                if matches!(ty, Ty::Map(..) | Ty::Set(_)) {
                    let callback = me.boxed_map_callback(&ty)?;
                    let rv = me.rt_call(
                        "ts_map_iter",
                        vec![
                            raw,
                            Operand::Const(Const::FnRef(callback)),
                            Operand::Const(Const::ValueOps(Ty::Unknown)),
                        ],
                        result.clone(),
                        Repr::F64,
                    );
                    me.emit(StmtKind::Assign(Place::Local(out), rv));
                    return Ok(());
                }
                let callback = me.boxed_iterator_callback(&ty)?;
                let close = match ty {
                    Ty::Gen(..) => Some("ts_gen_close"),
                    Ty::Iter(_) => Some("ts_iter_close"),
                    _ => None,
                };
                let close = if let Some(close) = close {
                    me.used_rt.insert(close);
                    Operand::Const(Const::FnRef(close.into()))
                } else {
                    Operand::Const(Const::Undef)
                };
                let rv = me.rt_call(
                    "ts_iter_adapt",
                    vec![
                        raw,
                        Operand::Const(Const::ValueOps(ty)),
                        Operand::Const(Const::FnRef(callback)),
                        close,
                        Operand::Const(Const::ValueOps(Ty::Unknown)),
                    ],
                    result.clone(),
                    Repr::F64,
                );
                me.emit(StmtKind::Assign(Place::Local(out), rv));
                Ok(())
            },
        )?;
        let rv = self.rt_call("ts_not_iterable", vec![], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(rv));
        self.terminate(Term::Unreachable);
        self.start(join);
        self.terminate(Term::Return(Some(Operand::Copy(Place::Local(out)))));
        Ok(())
    }

    fn boxed_iterator_callback(&mut self, ty: &Ty) -> R<String> {
        if matches!(ty, Ty::Array(_)) {
            self.used_rt.insert("ts_array_unknown_next");
            return Ok("ts_array_unknown_next".into());
        }
        if let Some(name) = self.boxed_iterators.get(ty) { return Ok(name.clone()); }
        let name = format!("ts.iter.boxed.next.{}", self.boxed_iterators.len());
        self.boxed_iterators.insert(ty.clone(), name.clone());
        let saved = self.swap_out();
        self.body = Body::new(name.clone(), (Ty::Num, Repr::Int));
        let source = self.body.new_local(ty.clone(), Repr::F64, None);
        let position = self.body.new_local(Ty::Num, Repr::Int, None);
        let output = self.body.new_local(Ty::Unknown, Repr::F64, None);
        self.body.locals[output as usize].boxed = true;
        self.body.params.extend([source, position, output]);
        let entry = self.fresh();
        self.start_entry(entry);
        let built = self.boxed_iterator_next(Operand::Copy(Place::Local(source)), ty,
            Operand::Copy(Place::Local(position)), output);
        let body = std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int)));
        self.swap_in(saved);
        built?;
        self.extra.push(body);
        Ok(name)
    }

    fn boxed_iterator_next(&mut self, source: Operand, ty: &Ty, position: Operand, output: LocalId) -> R<()> {
        use crate::build::stmt::SyncIterator;
        let done = self.fresh();
        match ty {
            Ty::TypedArray(kind) => {
                let length = self.into_temp(RValue::Len(source.clone()), Ty::Num, Repr::Int);
                let inside = self.into_temp(RValue::Binary(BinOp::Lt, position.clone(), length), Ty::Bool, Repr::Int);
                let present = self.fresh();
                self.terminate(Term::If { cond: inside, then: present, else_: done });
                self.start(present);
                let load = RValue::Load(Place::Index { base: source.local().expect("iterator source"), index: Box::new(position) });
                let (rv, elem, repr) = self.elem_after_load(*kind, load);
                let value = self.materialise(rv, elem.clone(), repr);
                let value = self.coerce(value, elem.clone(), repr, Repr::F64);
                self.boxed_iterator_store(output, value, elem);
            }
            Ty::Gen(elem, ..) | Ty::Iter(elem) => {
                let yielded = self.fresh();
                let kind = if matches!(ty, Ty::Gen(..)) { SyncIterator::Generator } else { SyncIterator::Iterator };
                let value = self.sync_iteration_step(source, elem, kind, yielded, done)?;
                self.boxed_iterator_store(output, value, (**elem).clone());
            }
            Ty::Tuple(items) => {
                let length = self.tuple_length(&source, items);
                let inside = self.into_temp(RValue::Binary(BinOp::Lt, position.clone(), length), Ty::Bool, Repr::Int);
                let present = self.fresh();
                self.terminate(Term::If { cond: inside, then: present, else_: done });
                self.start(present);
                let mut arms = Vec::new();
                for index in 0..items.len() { arms.push((Const::Int(index as i64), self.fresh())); }
                self.terminate(Term::Switch { scrutinee: position, arms: arms.clone(), default: done });
                for (index, (_, block)) in arms.into_iter().enumerate() {
                    self.start(block);
                    let (rv, ty, repr) = self.element_of(source.clone(), ty, index, self.span)?;
                    let value = self.materialise(rv, ty.clone(), repr);
                    self.boxed_iterator_store(output, value, ty);
                }
            }
            _ => return err(self.file, self.span, format!("boxed iteration over `{ty}` is not built")),
        }
        self.start(done);
        self.terminate(Term::Return(Some(Operand::Const(Const::Int(0)))));
        Ok(())
    }

    fn boxed_iterator_store(&mut self, output: LocalId, value: Operand, ty: Ty) {
        let (rv, _, _) = self.convert(RValue::Use(value), ty, Repr::F64, &Ty::Unknown, Repr::F64);
        self.emit(StmtKind::Assign(Place::Cell(output), rv));
        self.terminate(Term::Return(Some(Operand::Const(Const::Int(1)))));
    }

    fn boxed_map_callback(&mut self, ty: &Ty) -> R<String> {
        if let Some(name) = self.boxed_iterators.get(ty) { return Ok(name.clone()); }
        let (key, value) = match ty {
            Ty::Map(key, value) => ((**key).clone(), Some((**value).clone())),
            Ty::Set(key) => ((**key).clone(), None),
            _ => unreachable!("map iterator callback"),
        };
        let name = format!("ts.iter.boxed.pair.{}", self.boxed_iterators.len());
        self.boxed_iterators.insert(ty.clone(), name.clone());
        let saved = self.swap_out();
        // Answered as the word's bits, as every box callback is: see
        // `map_view_callback`.
        self.body = Body::new(name.clone(), (Ty::Num, Repr::Int));
        self.body.returns_bits = true;
        let number = self.body.new_local(Ty::Num, Repr::F64, None);
        let optional_number = matches!(&key, Ty::Opt(inner, _) if inner.is_num());
        let pointer = self.body.new_local(if key.is_num() || key.is_bool() || optional_number { Ty::Undef } else { key.clone() }, Repr::F64, None);
        let bits = self.body.new_local(Ty::Num, Repr::Int, None);
        self.body.params.extend([number, pointer, bits]);
        let entry = self.fresh();
        self.start_entry(entry);
        let (key_value, repr) = if key.is_bool() {
            (self.truthy(Operand::Copy(Place::Local(number)), &Ty::Num), Repr::Int)
        } else {
            // An optional number is the double in the number half, as a
            // number is: `map_key` in `collection.rs` puts it there.
            (Operand::Copy(Place::Local(if key.is_num() || optional_number { number } else { pointer })), Repr::F64)
        };
        let (rv, _, _) = self.convert(RValue::Use(key_value), key, repr, &Ty::Unknown, Repr::F64);
        let key_value = self.into_temp(rv, Ty::Unknown, Repr::F64);
        let result = if let Some(value) = value {
            let rv = RValue::FromBits(Operand::Copy(Place::Local(bits)), value.clone());
            let (rv, _, _) = self.convert(rv, value, Repr::F64, &Ty::Unknown, Repr::F64);
            let value = self.into_temp(rv, Ty::Unknown, Repr::F64);
            let arr = Ty::Array(Arc::new(Ty::Unknown));
            let rv = RValue::Array { elem: Ty::Unknown, elem_repr: Repr::F64, items: vec![key_value, value], on_stack: false };
            let (rv, _, _) = self.convert(rv, arr, Repr::F64, &Ty::Unknown, Repr::F64);
            self.into_temp(rv, Ty::Unknown, Repr::F64)
        } else { key_value };
        self.terminate(Term::Return(Some(result)));
        let body = std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int)));
        self.swap_in(saved);
        self.extra.push(body);
        Ok(name)
    }

    /// The cursor `keys()`, `values()` or `entries()` answers over a table,
    /// walking the entries in place, with the element built by a callback
    /// written once per table type and view.
    ///
    /// The callback is `ts.iter.view.<n>(kn, ks, bits)`, handed the entry's
    /// three fields, and answers the element as the word the cursor keeps:
    /// a counted element as its pointer, owned, and a number or a boolean as
    /// its bits, because the runtime reads the answer as one word whatever
    /// the type. A value is handed over owned by the cursor that took it,
    /// which `values()` and `entries()` ask for and `keys()` does not.
    pub(in crate::build) fn map_view_iterator(&mut self, recv: Operand, cty: &Ty, walk: Walk, span: Span) -> R<(RValue, Ty)> {
        let (kty, vty, is_set) = match cty.inner() {
            Ty::Map(k, v) => ((**k).clone(), (**v).clone(), false),
            Ty::Set(e) => ((**e).clone(), (**e).clone(), true),
            other => return err(self.file, span, format!("`{other}` has no cursor to hand back")),
        };
        let elem = match walk {
            Walk::Keys => kty.clone(),
            Walk::Values => vty.clone(),
            Walk::Entries => Ty::tuple(vec![kty.clone(), vty.clone()]),
        };
        let keys_only = is_set || walk == Walk::Keys;
        let callback = self.map_view_callback(cty, walk, &kty, &vty, is_set, span)?;
        let out = Ty::Iter(Arc::new(elem.clone()));
        // Which halves the callback reads as an `unknown`, which the table
        // may not hold as one: `TsMapCursor::boxed` has the rest.
        let any = |t: &Ty| matches!(t.inner(), Ty::Unknown | Ty::Any);
        let boxed = i64::from(any(&kty)) | (i64::from(!keys_only && any(&vty)) << 1);
        let mut args = vec![recv, Operand::Const(Const::FnRef(callback)), Operand::Const(Const::ValueOps(elem))];
        let helper = if boxed != 0 {
            args.push(Operand::Const(Const::Int(i64::from(!keys_only))));
            args.push(Operand::Const(Const::Int(boxed)));
            "ts_map_iter_boxed"
        } else if keys_only {
            "ts_map_iter_keys"
        } else {
            "ts_map_iter_values"
        };
        let rv = self.rt_call(helper, args, out.clone(), Repr::F64);
        Ok((rv, out))
    }

    fn map_view_callback(
        &mut self, cty: &Ty, walk: Walk, kty: &Ty, vty: &Ty, is_set: bool, span: Span,
    ) -> R<String> {
        if let Some(name) = self.view_callbacks.get(&(cty.clone(), walk)) {
            return Ok(name.clone());
        }
        let name = format!("ts.iter.view.{}", self.view_callbacks.len());
        self.view_callbacks.insert((cty.clone(), walk), name.clone());
        // The element goes back as the bits of the word the cursor keeps: a
        // number's or a boolean's as themselves, a pointer's as its address.
        // One signature whatever the element, because the cursor calls
        // every callback through one pointer type and a WebAssembly
        // `call_indirect` holds the callee to it.
        let saved = self.swap_out();
        self.body = Body::new(name.clone(), (Ty::Num, Repr::Int));
        self.body.returns_bits = true;
        let number = self.body.new_local(Ty::Num, Repr::F64, None);
        let optional_number = matches!(kty, Ty::Opt(inner, _) if inner.is_num());
        let pointer_ty = if kty.is_num() || kty.is_bool() || optional_number { Ty::Undef } else { kty.clone() };
        let pointer = self.body.new_local(pointer_ty, Repr::F64, None);
        let bits = self.body.new_local(Ty::Num, Repr::Int, None);
        self.body.params.extend([number, pointer, bits]);
        let entry = self.fresh();
        self.start_entry(entry);
        let built = (|| -> R<()> {
            let key = |b: &mut Self| -> Operand {
                if kty.is_bool() {
                    b.truthy(Operand::Copy(Place::Local(number)), &Ty::Num)
                } else {
                    Operand::Copy(Place::Local(if kty.is_num() || optional_number { number } else { pointer }))
                }
            };
            let value = |b: &mut Self| -> Operand {
                if is_set {
                    return key(b);
                }
                b.into_temp(RValue::FromBits(Operand::Copy(Place::Local(bits)), vty.clone()), vty.clone(), Repr::F64)
            };
            let element = match walk {
                Walk::Keys => key(self),
                Walk::Values => value(self),
                Walk::Entries => {
                    let k = key(self);
                    let v = value(self);
                    self.table_pair(k, kty, v, vty, span)?.0
                }
            };
            self.terminate(Term::Return(Some(element)));
            Ok(())
        })();
        let body = std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int)));
        self.swap_in(saved);
        built?;
        self.extra.push(body);
        Ok(name)
    }

    /// `it.next()` yields `{ done, value }`. The runtime hands back the slot
    /// the cursor sits on, or null once it has run out, so which of the two it
    /// is decides both fields.
    /// One step of a generator, as the `{ value, done }` object JavaScript
    /// hands back.
    ///
    /// Unlike an iterator, which walks a snapshot the runtime already built,
    /// this runs the program's own code up to the next `yield`. The value
    /// comes back as raw bits because one helper serves every yielded type.
    pub(in crate::build) fn gen_next(
        &mut self, recv: Operand, generator: (&Ty, &Ty, &Ty), arg: Option<&'a Expression<'a>>, ty: Ty,
    ) -> R<(RValue, Ty, Repr)> {
        let (elem, returned, sent) = (generator.0.clone(), generator.1.clone(), generator.2.clone());
        // `next(v)`: handed to the generator before it runs, for the `yield`
        // it resumes to read.
        if let Some(arg) = arg {
            let (rv, t, r) = self.expr_as(arg, &sent, Repr::F64)?;
            let value = self.owned(rv, t.clone(), r);
            self.send_to(recv.clone(), value, &t, r);
        }
        let call = self.rt_call("ts_gen_next", vec![recv.clone()], Ty::Bool, Repr::Int);
        self.gen_step(recv, call, (&elem, &returned), ty)
    }

    /// `g.return(v)` (`how` 1) and `g.throw(e)` (2): the generator resumed at
    /// its `yield` to leave there, and the step that comes of it, which is
    /// what `next` answers.
    pub(in crate::build) fn gen_resume(
        &mut self, recv: Operand, generator: (&Ty, &Ty), how: i32, arg: Option<&'a Expression<'a>>, ty: Ty,
    ) -> R<(RValue, Ty, Repr)> {
        let (elem, returned) = (generator.0.clone(), generator.1.clone());
        let (bits, ops) = match arg {
            Some(arg) => {
                let (rv, t, r) = if how == 1 {
                    self.expr_as(arg, &returned.generator_end(), Repr::F64)?
                } else {
                    self.expr(arg)?
                };
                let value = self.owned(rv, t.clone(), r);
                let value = self.coerce(value, t.clone(), r, Repr::F64);
                if value.local().is_some_and(|l| crate::own::table::runtime_counts(&self.body.locals[l as usize].ty)) {
                    self.emit(StmtKind::Dup(value.clone()));
                }
                let bits = self.into_temp(RValue::ToBits(value), Ty::Num, Repr::Int);
                (bits, Operand::Const(Const::ValueOps(t)))
            }
            None => (Operand::Const(Const::Int(0)), Operand::Const(Const::ValueOps(Ty::Undef))),
        };
        let call = self.rt_call(
            "ts_gen_resume",
            vec![recv.clone(), Operand::Const(Const::Int(i64::from(how))), bits, ops],
            Ty::Bool,
            Repr::Int,
        );
        self.gen_step(recv, call, (&elem, &returned), ty)
    }

    fn gen_step(&mut self, recv: Operand, call: RValue, generator: (&Ty, &Ty), ty: Ty) -> R<(RValue, Ty, Repr)> {
        let (elem, returned) = (generator.0.clone(), generator.1.clone());
        let got = self.into_temp(call, Ty::Bool, Repr::Int);
        let done = self.into_temp(
            RValue::Unary(UnOp::Not, got.clone()),
            Ty::Bool,
            Repr::Int,
        );

        let vty = elem.clone().opt();
        let value = self.temp(vty.clone(), Repr::F64);
        let end_ty = returned.generator_end();
        let ended = self.temp(end_ty.clone(), Repr::F64);
        let some = self.fresh();
        let fin = self.fresh();
        let join = self.fresh();
        self.terminate(Term::If { cond: got, then: some, else_: fin });

        self.start(some);
        let bits = self.into_temp(
            self.rt_call_args("ts_gen_take_value", vec![recv.clone()]),
            Ty::Num,
            Repr::Int,
        );
        self.used_rt.insert("ts_gen_take_value");
        let raw = self.unpack_generator_value(recv.clone(), bits, &elem, Repr::F64)?;
        let (conv, _, _) = self.convert(RValue::Use(raw), elem.clone(), Repr::F64, &vty, Repr::F64);
        self.emit(StmtKind::Assign(Place::Local(value), conv));
        self.emit(StmtKind::Assign(Place::Local(ended), RValue::Use(zero_of(&end_ty, Repr::F64))));
        self.terminate(Term::Goto(join));

        self.start(fin);
        self.emit(StmtKind::Assign(
            Place::Local(value),
            RValue::Use(Operand::Const(Const::Undef)),
        ));
        let result = self.generator_result(recv, &returned, &end_ty, Repr::F64)?;
        self.emit(StmtKind::Assign(Place::Local(ended), RValue::Use(result)));
        self.terminate(Term::Goto(join));

        self.start(join);
        let answer = self.step_answer(&ty, done, value, &elem, Some((ended, end_ty)))?;
        Ok((answer, ty, Repr::F64))
    }

    /// A value handed to a generator for the `yield` it resumes, which owns
    /// it from here, tagged with the type it was sent as.
    pub(in crate::build) fn send_to(&mut self, generator: Operand, value: Operand, ty: &Ty, repr: Repr) {
        let value = self.coerce(value, ty.clone(), repr, Repr::F64);
        if value.local().is_some_and(|l| crate::own::table::runtime_counts(&self.body.locals[l as usize].ty)) {
            self.emit(StmtKind::Dup(value.clone()));
        }
        let bits = self.into_temp(RValue::ToBits(value), Ty::Num, Repr::Int);
        let call = self.rt_call(
            "ts_gen_send",
            vec![generator, bits, Operand::Const(Const::ValueOps(ty.clone()))],
            Ty::Void,
            Repr::Int,
        );
        self.emit(StmtKind::Eval(call));
    }

    /// What the generator just stepped returned, as `ty`: the value its body
    /// handed back, or `undefined` where it ran off its end or had ended
    /// before.
    pub(in crate::build) fn generator_result(&mut self, generator: Operand, returned: &Ty, ty: &Ty, repr: Repr) -> R<Operand> {
        if matches!(returned, Ty::Void | Ty::Undef) {
            return self.undefined_as(ty, repr);
        }
        let out = self.temp(ty.clone(), repr);
        let call = self.rt_call("ts_gen_returned", vec![generator.clone()], Ty::Bool, Repr::Int);
        let has = self.into_temp(call, Ty::Bool, Repr::Int);
        let (read, absent, join) = (self.fresh(), self.fresh(), self.fresh());
        self.terminate(Term::If { cond: has, then: read, else_: absent });
        self.start(read);
        let call = self.rt_call("ts_gen_take_value", vec![generator.clone()], Ty::Num, Repr::Int);
        let bits = self.into_temp(call, Ty::Num, Repr::Int);
        let value = self.unpack_generator_value(generator, bits, returned, Repr::F64)?;
        let (rv, _, _) = self.convert(RValue::Use(value), returned.clone(), Repr::F64, ty, repr);
        self.emit(StmtKind::Assign(Place::Local(out), rv));
        self.terminate(Term::Goto(join));
        self.start(absent);
        let undefined = self.undefined_as(ty, repr)?;
        self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(undefined)));
        self.terminate(Term::Goto(join));
        self.start(join);
        Ok(Operand::Copy(Place::Local(out)))
    }

    /// What the running generator's `yield` was sent, as `ty`.
    pub(in crate::build) fn take_sent(&mut self, ty: &Ty, repr: Repr) -> R<Operand> {
        let call = self.rt_call("ts_gen_take_sent", vec![], Ty::Num, Repr::Int);
        let bits = self.into_temp(call, Ty::Num, Repr::Int);
        let call = self.rt_call("ts_gen_sent_ops", vec![], Ty::Undef, Repr::F64);
        let ops = self.into_temp(call, Ty::Undef, Repr::F64);
        let absent = self.into_temp(
            RValue::Binary(BinOp::Eq, ops.clone(), Operand::Const(Const::Null)),
            Ty::Bool,
            Repr::Int,
        );
        let out = self.temp(ty.clone(), repr);
        let (nothing, sent, join) = (self.fresh(), self.fresh(), self.fresh());
        self.terminate(Term::If { cond: absent, then: nothing, else_: sent });
        self.start(nothing);
        let undefined = self.undefined_as(ty, repr)?;
        self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(undefined)));
        self.terminate(Term::Goto(join));
        self.start(sent);
        let value = self.unpack_tagged(crate::infer::ValueProducer::Generator, bits, ty, repr, |_| ops)?;
        self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(value)));
        self.terminate(Term::Goto(join));
        self.start(join);
        Ok(Operand::Copy(Place::Local(out)))
    }

    /// `undefined` read as `ty`. Where `ty` cannot hold it, which is a
    /// `next()` that sent nothing to a `yield` typed as what it is sent, the
    /// read is the checked one an `unknown` gets and throws as that does.
    pub(in crate::build) fn undefined_as(&mut self, ty: &Ty, repr: Repr) -> R<Operand> {
        let undefined = RValue::Use(Operand::Const(Const::Undef));
        if crate::infer::check::voidable_ret(ty) || matches!(ty.inner(), Ty::Unknown | Ty::Any) {
            let (rv, t, r) = self.convert(undefined, Ty::Undef, Repr::F64, ty, repr);
            return Ok(self.materialise(rv, t, r));
        }
        let (rv, t, r) = self.convert(undefined, Ty::Undef, Repr::F64, &Ty::Unknown, Repr::F64);
        let (rv, t, r) = self.checked_narrow(rv, t, r, ty)?;
        let (rv, t, r) = self.convert(rv, t, r, ty, repr);
        Ok(self.materialise(rv, t, r))
    }

    /// `it.next()` on an async generator: `Promise<{ value, done }>`.
    ///
    /// The step itself is a promise, and the `{ value, done }` object cannot
    /// be built until it settles, which may be several turns away. So this is
    /// a reaction on the step promise, hand-built the way `then` is: there is
    /// no source for it, and everything after it is the ordinary coroutine
    /// pipeline.
    pub(in crate::build) fn agen_next(
        &mut self,
        recv: Operand,
        elem: Ty,
        ty: Ty,
        repr: Repr,
        span: Span,
        step: StepPair,
    ) -> R<(RValue, Ty, Repr)> {
        let step_ty = Ty::Promise(Arc::new(elem.clone()));
        let next = self.rt_call(step.next, vec![recv], step_ty, Repr::F64);
        self.used_rt.insert(step.next);
        self.agen_answer(next, elem, (ty, repr), span, step)
    }

    /// `it.return()` and `it.throw(e)` on an async generator, by `how` as
    /// `ts_agen_resume` takes it, answered as `next()` is.
    pub(in crate::build) fn agen_resume(
        &mut self,
        recv: Operand,
        elem: Ty,
        (how, arg): (i32, Option<&'a Expression<'a>>),
        ty: Ty,
        repr: Repr,
        span: Span,
    ) -> R<(RValue, Ty, Repr)> {
        let (bits, ops) = match arg {
            Some(arg) => {
                let (rv, t, r) = self.expr(arg)?;
                let value = self.owned(rv, t.clone(), r);
                let value = self.coerce(value, t.clone(), r, Repr::F64);
                if value.local().is_some_and(|l| crate::own::table::runtime_counts(&self.body.locals[l as usize].ty)) {
                    self.emit(StmtKind::Dup(value.clone()));
                }
                let bits = self.into_temp(RValue::ToBits(value), Ty::Num, Repr::Int);
                (bits, Operand::Const(Const::ValueOps(t)))
            }
            None => (Operand::Const(Const::Int(0)), Operand::Const(Const::ValueOps(Ty::Undef))),
        };
        let step_ty = Ty::Promise(Arc::new(elem.clone()));
        let next = self.rt_call(
            "ts_agen_resume",
            vec![recv, Operand::Const(Const::Int(i64::from(how))), bits, ops],
            step_ty,
            Repr::F64,
        );
        self.agen_answer(next, elem, (ty, repr), span, StepPair::AGEN)
    }

    fn agen_answer(&mut self, next: RValue, elem: Ty, (ty, repr): (Ty, Repr), span: Span, step: StepPair) -> R<(RValue, Ty, Repr)> {
        let Ty::Promise(result) = ty.inner().clone() else {
            return err(self.file, span, "a step of an async generator answers with a promise");
        };
        let result = Arc::unwrap_or_clone(result);
        let step_ty = Ty::Promise(Arc::new(elem.clone()));
        let next = self.materialise(next, step_ty.clone(), Repr::F64);

        let frame_idx = self.frames.len() as u32;
        self.frames.push(vec![FrameSlot { ll: "ptr", ty: step_ty.clone(), cell: false, env: None }]);
        let name = format!("ts.agen.step.{frame_idx}");

        let saved = self.swap_out();
        let built = self.agen_next_body(&name, frame_idx, &step_ty, &elem, &result, step);
        self.swap_in(saved);
        self.extra.push(built?);

        let fr = self.into_temp(
            RValue::Call {
                func: Callee::Runtime("ts_alloc"),
                args: vec![Operand::Const(Const::FrameSize(frame_idx))],
            },
            Ty::Undef,
            Repr::F64,
        );
        self.used_rt.insert("ts_alloc");
        let Some(fr_l) = fr.local() else {
            return err(self.file, span, "the step frame needs a local");
        };
        self.emit(StmtKind::Assign(
            Place::Field { base: fr_l, index: 0, owner: FieldOwner::Frame(frame_idx) },
            RValue::Use(next),
        ));
        let src = self.into_temp(
            RValue::Load(Place::Field { base: fr_l, index: 0, owner: FieldOwner::Frame(frame_idx) }),
            step_ty,
            Repr::F64,
        );
        self.used_rt.insert("ts_spawn_reaction");
        let call = self.rt_call(
            "ts_spawn_reaction",
            vec![
                Operand::Const(Const::FnRef(format!("{name}.body"))),
                fr,
                Operand::Const(Const::FnRef(format!("ts.drop.Frame.{frame_idx}"))),
                Operand::Const(Const::ValueOps(result)),
                src,
            ],
            ty.clone(),
            Repr::F64,
        );
        Ok((call, ty, repr))
    }

    /// Await the step, then build what `next()` answers with.
    fn agen_next_body(
        &mut self,
        name: &str,
        frame: u32,
        step_ty: &Ty,
        elem: &Ty,
        result: &Ty,
        step: StepPair,
    ) -> R<Body> {
        self.body = Body::new(format!("{name}.body"), (result.clone(), Repr::F64));
        self.body.is_async = true;
        self.body.coroutine = Some(Coroutine { frame, param_lls: vec!["ptr"], state_slot: None });
        self.vars.clear();
        self.loops.clear();
        self.labels.clear();
        self.unwind.clear();
        self.unwind_entry.clear();
        self.cleanups.clear();

        let fr = self.body.new_local(Ty::Undef, Repr::F64, Some("frame".into()));
        self.body.params.push(fr);
        let entry = self.fresh();
        self.reachable.clear();
        self.start_entry(entry);

        let p = self.body.new_local(step_ty.clone(), Repr::F64, Some("step".into()));
        self.emit(StmtKind::Assign(
            Place::Local(p),
            RValue::Load(Place::Field { base: fr, index: 0, owner: FieldOwner::Frame(frame) }),
        ));

        let bits = self.body.new_temp(Ty::Num, Repr::Int);
        let after = self.fresh();
        let unwind = self.unwind_target();
        self.terminate(Term::Await {
            promise: Operand::Copy(Place::Local(p)),
            dest: Some(Place::Local(bits)),
            ret: after,
            unwind,
        });

        self.start(after);
        let done = self.into_temp(
            self.rt_call_args(step.done, vec![Operand::Copy(Place::Local(p))]),
            Ty::Bool,
            Repr::Int,
        );
        self.used_rt.insert(step.done);
        let vty = elem.clone().opt();
        let value = self.temp(vty.clone(), Repr::F64);
        let some = self.fresh();
        let fin = self.fresh();
        let join = self.fresh();
        self.terminate(Term::If { cond: done.clone(), then: fin, else_: some });

        self.start(some);
        let raw = self.unpack_promise_value(Operand::Copy(Place::Local(p)), Operand::Copy(Place::Local(bits)), elem, Repr::F64)?;
        let (conv, _, _) = self.convert(RValue::Use(raw), elem.clone(), Repr::F64, &vty, Repr::F64);
        self.emit(StmtKind::Assign(Place::Local(value), conv));
        self.terminate(Term::Goto(join));

        self.start(fin);
        self.emit(StmtKind::Assign(
            Place::Local(value),
            RValue::Use(Operand::Const(Const::Undef)),
        ));
        self.terminate(Term::Goto(join));

        self.start(join);
        let answer = self.step_answer(result, done, value, elem, None)?;
        let obj = self.into_temp(answer, result.clone(), Repr::F64);
        self.terminate(Term::Return(Some(obj)));
        Ok(std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int))))
    }

    /// Advance once and retain the owner of the borrowed element slot.
    /// Explicit next(), for-of, and delegation use this same operation.
    pub(in crate::build) fn iterator_step(&mut self, recv: Operand, elem: &Ty) -> (LocalId, Operand) {
        // The payload is one eight-byte slot whatever it holds, which is what
        // lets one helper serve every element type.
        let slot = self.slot_temp(elem.clone(), Repr::F64, &recv);
        let call = self.rt_call("ts_iter_next_slot", vec![recv], elem.clone(), Repr::F64);
        self.emit(StmtKind::Assign(Place::Local(slot), call));
        let done = self.into_temp(
            RValue::Binary(
                BinOp::Eq,
                Operand::Copy(Place::Local(slot)),
                Operand::Const(Const::Undef),
            ),
            Ty::Bool,
            Repr::Int,
        );
        (slot, done)
    }

    pub(in crate::build) fn iter_next(&mut self, recv: Operand, elem: Ty, ty: Ty) -> R<(RValue, Ty, Repr)> {
        let (slot, done) = self.iterator_step(recv, &elem);

        let vty = elem.clone().opt();
        let value = self.temp(vty.clone(), Repr::F64);
        let some = self.fresh();
        let fin = self.fresh();
        let join = self.fresh();
        self.terminate(Term::If { cond: done.clone(), then: fin, else_: some });

        self.start(some);
        let raw = self.into_temp(RValue::Load(Place::Cell(slot)), elem.clone(), Repr::F64);
        let (conv, _, _) = self.convert(RValue::Use(raw), elem.clone(), Repr::F64, &vty, Repr::F64);
        self.emit(StmtKind::Assign(Place::Local(value), conv));
        self.terminate(Term::Goto(join));

        self.start(fin);
        self.emit(StmtKind::Assign(
            Place::Local(value),
            RValue::Use(Operand::Const(Const::Undef)),
        ));
        self.terminate(Term::Goto(join));

        self.start(join);
        let answer = self.step_answer(&ty, done, value, &elem, None)?;
        Ok((answer, ty, Repr::F64))
    }

    /// Build `{ value, done }` boxed into `Ty::Unknown`, shared by dynamic
    /// `Generator` and `Iterator` steps.
    ///
    /// Uses the compiled 24-byte `iter_step_shape` layout (inlined directly
    /// under `TS_OBJ_PLAIN` with zero `TsDesc` wrapper or `TsMap` allocation)
    /// whenever `Analysis::iter_step_shape` is populated.
    fn step_dict_unknown(&mut self, value: Operand, done: Operand) -> Operand {
        if let Some(sid) = self.a.iter_step_shape {
            // Fields are in alphabetical layout order: index 0 = `done`, index 1 = `value`.
            let made = RValue::Object {
                shape: sid,
                fields: vec![done, value],
                present: crate::mir::Presence::all(),
                spread: Vec::new(),
                on_stack: false,
            };
            let obj = self.into_temp(made, Ty::Shape(sid), Repr::F64);
            let (boxed, _, _) =
                self.convert(RValue::Use(obj), Ty::Shape(sid), Repr::F64, &Ty::Unknown, Repr::F64);
            return self.materialise(boxed, Ty::Unknown, Repr::F64);
        }
        let dict_ty = Ty::Dict(Arc::new(Ty::Unknown));
        let made = self.dict_new(&Ty::Unknown, dict_ty.clone());
        let obj = self.into_temp(made, dict_ty.clone(), Repr::F64);
        let fresh = Operand::Const(Const::Int(1));
        let k_value = Operand::Const(Const::Str(self.intern("value")));
        self.dict_set_hint(obj.clone(), k_value, value, fresh.clone());
        let (done_rv, _, _) = self.convert(RValue::Use(done), Ty::Bool, Repr::Int, &Ty::Unknown, Repr::F64);
        let done_u = self.materialise(done_rv, Ty::Unknown, Repr::F64);
        let k_done = Operand::Const(Const::Str(self.intern("done")));
        self.dict_set_hint(obj.clone(), k_done, done_u, fresh);
        let (boxed, _, _) = self.convert(RValue::Use(obj), dict_ty, Repr::F64, &Ty::Unknown, Repr::F64);
        self.materialise(boxed, Ty::Unknown, Repr::F64)
    }

    /// Build `{ value, done }` boxed into `Ty::Unknown` for a `Ty::Gen` step,
    /// reusing `g->step_cache` in place whenever the previous turn's step did
    /// not escape (`rc == 1`).
    fn step_dict_unknown_for_gen(&mut self, generator: Operand, value: Operand, done: Operand) -> Operand {
        let Some(sid) = self.a.iter_step_shape else {
            return self.step_dict_unknown(value, done);
        };
        let step_ty = Ty::Shape(sid);
        let obj = self.temp(step_ty.clone(), Repr::F64);
        let cached_call = self.rt_call(
            "ts_gen_step_try_reuse",
            vec![generator.clone()],
            step_ty.clone(),
            Repr::F64,
        );
        let cached = self.into_temp(cached_call, step_ty.clone(), Repr::F64);
        let has_cached = self.into_temp(
            RValue::Binary(BinOp::Ne, cached.clone(), Operand::Const(Const::Undef)),
            Ty::Bool,
            Repr::Int,
        );
        let (reuse_bb, alloc_bb, join_bb) = (self.fresh(), self.fresh(), self.fresh());
        self.terminate(Term::If { cond: has_cached, then: reuse_bb, else_: alloc_bb });

        self.start(reuse_bb);
        let cached_local = cached.local().expect("temp local");
        // Fields are in alphabetical layout order: index 0 = `done`, index 1 = `value`.
        // `own::count` releases the previous `value` field before overwriting index 1.
        self.emit(StmtKind::Assign(
            Place::Field { base: cached_local, index: 0, owner: FieldOwner::Shape(sid) },
            RValue::Use(done.clone()),
        ));
        self.emit(StmtKind::Assign(
            Place::Field { base: cached_local, index: 1, owner: FieldOwner::Shape(sid) },
            RValue::Use(value.clone()),
        ));
        self.emit(StmtKind::Assign(Place::Local(obj), RValue::Use(cached)));
        self.terminate(Term::Goto(join_bb));

        self.start(alloc_bb);
        let made = RValue::Object {
            shape: sid,
            fields: vec![done, value],
            present: crate::mir::Presence::all(),
            spread: Vec::new(),
            on_stack: false,
        };
        let fresh_obj = self.into_temp(made, step_ty.clone(), Repr::F64);
        let cache_call = self.rt_call(
            "ts_gen_step_cache_set",
            vec![generator, fresh_obj.clone(), Operand::Const(Const::ElemOps(step_ty.clone()))],
            Ty::Void,
            Repr::Int,
        );
        self.emit(StmtKind::Eval(cache_call));
        self.emit(StmtKind::Assign(Place::Local(obj), RValue::Use(fresh_obj)));
        self.terminate(Term::Goto(join_bb));

        self.start(join_bb);
        let (boxed, _, _) = self.convert(
            RValue::Use(Operand::Copy(Place::Local(obj))),
            step_ty,
            Repr::F64,
            &Ty::Unknown,
            Repr::F64,
        );
        self.materialise(boxed, Ty::Unknown, Repr::F64)
    }

    /// One dynamic step (`next`/`return`/`throw`) of a boxed `Ty::Gen`,
    /// returning `{ value, done }` as a `Record<string, unknown>` boxed into
    /// `Ty::Unknown`.
    pub(in crate::build) fn gen_step_unknown(
        &mut self,
        recv: Operand,
        call: RValue,
        elem: &Ty,
        returned: &Ty,
    ) -> R<Operand> {
        let got = self.into_temp(call, Ty::Bool, Repr::Int);
        let done = self.into_temp(RValue::Unary(UnOp::Not, got.clone()), Ty::Bool, Repr::Int);
        let val = self.temp(Ty::Unknown, Repr::F64);
        let (some, fin, join) = (self.fresh(), self.fresh(), self.fresh());
        self.terminate(Term::If { cond: got, then: some, else_: fin });

        self.start(some);
        if is_non_boxable_step_ty(elem) {
            self.emit(StmtKind::Assign(Place::Local(val), RValue::Use(Operand::Const(Const::Undef))));
        } else {
            let call = self.rt_call("ts_gen_take_value", vec![recv.clone()], Ty::Num, Repr::Int);
            let bits = self.into_temp(call, Ty::Num, Repr::Int);
            let raw = self.unpack_generator_value(recv.clone(), bits, elem, Repr::F64)?;
            let (conv, _, _) = self.convert(RValue::Use(raw), elem.clone(), Repr::F64, &Ty::Unknown, Repr::F64);
            self.emit(StmtKind::Assign(Place::Local(val), conv));
        }
        self.terminate(Term::Goto(join));

        self.start(fin);
        if is_non_boxable_step_ty(returned) {
            self.emit(StmtKind::Assign(Place::Local(val), RValue::Use(Operand::Const(Const::Undef))));
        } else {
            let result = self.generator_result(recv.clone(), returned, &Ty::Unknown, Repr::F64)?;
            self.emit(StmtKind::Assign(Place::Local(val), RValue::Use(result)));
        }
        self.terminate(Term::Goto(join));

        self.start(join);
        Ok(self.step_dict_unknown_for_gen(recv, Operand::Copy(Place::Local(val)), done))
    }

    /// One dynamic `next()` step of a boxed `Ty::Iter`, returning
    /// `{ value, done }` as a `Record<string, unknown>` boxed into `Ty::Unknown`.
    pub(in crate::build) fn iter_step_unknown(&mut self, recv: Operand, elem: &Ty) -> Operand {
        let (slot, done) = self.iterator_step(recv, elem);
        let val = self.temp(Ty::Unknown, Repr::F64);
        let (some, fin, join) = (self.fresh(), self.fresh(), self.fresh());
        self.terminate(Term::If { cond: done.clone(), then: fin, else_: some });

        self.start(some);
        if is_non_boxable_step_ty(elem) {
            self.emit(StmtKind::Assign(Place::Local(val), RValue::Use(Operand::Const(Const::Undef))));
        } else {
            let raw = self.into_temp(RValue::Load(Place::Cell(slot)), elem.clone(), Repr::F64);
            let (conv, _, _) = self.convert(RValue::Use(raw), elem.clone(), Repr::F64, &Ty::Unknown, Repr::F64);
            self.emit(StmtKind::Assign(Place::Local(val), conv));
        }
        self.terminate(Term::Goto(join));

        self.start(fin);
        self.emit(StmtKind::Assign(Place::Local(val), RValue::Use(Operand::Const(Const::Undef))));
        self.terminate(Term::Goto(join));

        self.start(join);
        self.step_dict_unknown(Operand::Copy(Place::Local(val)), done)
    }
}

fn is_non_boxable_step_ty(ty: &Ty) -> bool {
    matches!(
        ty.inner(),
        Ty::Void | Ty::Never | Ty::Error | Ty::Module(_) | Ty::Awaitable(_)
    )
}

impl<'a> Builder<'a> {
    /// `it.flatMap(f)`, which is the receiver's elements mapped and then one
    /// level flattened, exactly as an array's is.
    ///
    /// Not a stage in `fuse.rs`, and the reason is what a stage is: every one
    /// of those is a step inside one loop, and this one produces a list per
    /// element, which is a loop of its own. So the snapshot is taken, the
    /// array method does the work, and the answer goes back behind a cursor.
    /// What that costs is that a `take` after it stops the walk rather than
    /// the callbacks, which `ROADMAP.md` names.
    pub(in crate::build) fn iter_flat_map(
        &mut self,
        recv: Operand,
        elem: &Ty,
        c: &'a CallExpression<'a>,
        ty: Ty,
        repr: Repr,
        span: Span,
    ) -> R<(RValue, Ty, Repr)> {
        let prop = match &c.callee {
            Expression::StaticMemberExpression(m) => m.property.name.as_str(),
            _ => "flatMap",
        };
        if prop != "flatMap" {
            return err(
                self.file,
                span,
                format!(
                    "`{prop}` on an iterator needs its argument written at the call: \
                     a chain is planned before the receiver is built, and this one \
                     could not be"
                ),
            );
        }
        let arr = Ty::Array(Arc::new(elem.clone()));
        let rv = self.rt_call("ts_iter_rest", vec![recv], arr.clone(), Repr::F64);
        let items = self.materialise(rv, arr, Repr::F64);
        let out_elem = crate::api::elem_of(&ty);
        let flat = Ty::Array(Arc::new(out_elem));
        let (rv, _, _) = self.array_method("flatMap", items, elem, c, flat.clone(), repr, span)?;
        let out = self.materialise(rv, flat, repr);
        let rv = self.rt_call("ts_iter_new", vec![out], ty.clone(), repr);
        Ok((rv, ty, repr))
    }
}

/// Every helper the table names, which is reached only where the chain could
/// not be planned before the receiver was lowered.
///
/// `fuse.rs` is where these actually are: `fusable` runs at the top of
/// `method_call`, ahead of the receiver, because building the receiver is what
/// would have emitted the first loop. What lands here is a call whose count or
/// callback is not an expression written at it, such as one spread in.
pub fn helper<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    err(
        b.file,
        cx.span,
        format!(
            "`{}` on an iterator needs its argument written at the call: a chain is \
             planned before the receiver is built, and this one could not be",
            cx.name()
        ),
    )
}

/// `Iterator.prototype.includes(value)`: drains the remaining elements and
/// delegates to `Array.prototype.includes`.
pub fn includes<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let Some(recv) = cx.recv else {
        return err(b.file, cx.span, "`Iterator.prototype.includes` needs a receiver");
    };
    let elem = crate::api::elem_of(&cx.recv_ty);
    let arr = Ty::Array(Arc::new(elem.clone()));
    let rv = b.rt_call("ts_iter_rest", vec![recv], arr.clone(), Repr::F64);
    let items = b.materialise(rv, arr, Repr::F64);
    b.array_method("includes", items, &elem, cx.call, Ty::Bool, Repr::Int, cx.span)
}

/// `Iterator.prototype.join(sep?)`: drains the remaining elements and delegates
/// to `Array.prototype.join`.
pub fn join<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let Some(recv) = cx.recv else {
        return err(b.file, cx.span, "`Iterator.prototype.join` needs a receiver");
    };
    let elem = crate::api::elem_of(&cx.recv_ty);
    let arr = Ty::Array(Arc::new(elem.clone()));
    let rv = b.rt_call("ts_iter_rest", vec![recv], arr.clone(), Repr::F64);
    let items = b.materialise(rv, arr, Repr::F64);
    b.array_method("join", items, &elem, cx.call, Ty::Str, Repr::F64, cx.span)
}

/// Shared lowering for `Iterator.prototype.chunks(size)` and `windows(size)`.
fn iter_slice_groups<'a>(b: &mut Builder<'a>, cx: Cx<'a>, sliding: bool) -> R<(RValue, Ty, Repr)> {
    let method_name = cx.name().to_string();
    let Some(recv) = cx.recv else {
        return err(b.file, cx.span, format!("`Iterator.prototype.{method_name}` needs a receiver"));
    };
    let Some(size_expr) = cx.call.arguments.first().and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, format!("`Iterator.prototype.{method_name}` needs a size argument"));
    };
    let (srv, st, sr) = b.expr_as(size_expr, &Ty::Num, Repr::F64)?;
    let size_f = b.materialise(srv, st, sr);
    let size_i = b.to_int(size_f.clone());
    let size_back = b.coerce(size_i.clone(), Ty::Num, Repr::Int, Repr::F64);
    let is_int = b.into_temp(
        RValue::Binary(BinOp::Eq, size_f, size_back),
        Ty::Bool,
        Repr::Int,
    );
    let is_pos = b.into_temp(
        RValue::Binary(BinOp::Ge, size_i.clone(), Operand::Const(Const::Int(1))),
        Ty::Bool,
        Repr::Int,
    );
    let ok = b.into_temp(RValue::Binary(BinOp::BitAnd, is_int, is_pos), Ty::Bool, Repr::Int);
    let (valid_b, bad_b) = (b.fresh(), b.fresh());
    b.terminate(Term::If { cond: ok, then: valid_b, else_: bad_b });

    b.start(bad_b);
    let msg = Operand::Const(Const::Str(b.intern("size must be a positive integer")));
    let throw_rv = b.rt_call("ts_range_error", vec![msg], Ty::Void, Repr::Int);
    b.emit(StmtKind::Eval(throw_rv));
    b.terminate(Term::Unreachable);

    b.start(valid_b);
    let elem = crate::api::elem_of(&cx.recv_ty);
    let inner_arr = Ty::Array(Arc::new(elem));
    let outer_arr = Ty::Array(Arc::new(inner_arr.clone()));
    let rv = b.rt_call("ts_iter_rest", vec![recv], inner_arr.clone(), Repr::F64);
    let items = b.materialise(rv, inner_arr.clone(), Repr::F64);
    let len = b.into_temp(RValue::Len(items.clone()), Ty::Num, Repr::Int);
    let out = b.into_temp(
        RValue::Array { elem: inner_arr.clone(), elem_repr: Repr::F64, items: vec![], on_stack: false },
        outer_arr,
        Repr::F64,
    );
    let idx = b.temp(Ty::Num, Repr::Int);
    b.emit(StmtKind::Assign(Place::Local(idx), RValue::Use(Operand::Const(Const::Int(0)))));
    let (head, body_b, done) = (b.fresh(), b.fresh(), b.fresh());
    b.terminate(Term::Goto(head));

    b.start(head);
    let cond = if sliding {
        let end_i = b.into_temp(
            RValue::Binary(BinOp::Add, Operand::Copy(Place::Local(idx)), size_i.clone()),
            Ty::Num,
            Repr::Int,
        );
        b.into_temp(RValue::Binary(BinOp::Le, end_i, len), Ty::Bool, Repr::Int)
    } else {
        b.into_temp(
            RValue::Binary(BinOp::Lt, Operand::Copy(Place::Local(idx)), len),
            Ty::Bool,
            Repr::Int,
        )
    };
    b.terminate(Term::If { cond, then: body_b, else_: done });

    b.start(body_b);
    let end_i = b.into_temp(
        RValue::Binary(BinOp::Add, Operand::Copy(Place::Local(idx)), size_i),
        Ty::Num,
        Repr::Int,
    );
    let start_f = b.coerce(Operand::Copy(Place::Local(idx)), Ty::Num, Repr::Int, Repr::F64);
    let end_f = b.coerce(end_i.clone(), Ty::Num, Repr::Int, Repr::F64);
    let slice = b.rt_call(
        "ts_array_slice",
        vec![items, start_f, end_f, Operand::Const(Const::Int(1))],
        inner_arr.clone(),
        Repr::F64,
    );
    let slice = b.materialise(slice, inner_arr.clone(), Repr::F64);
    b.push_array(&out, slice, &inner_arr, Repr::F64);
    let next_i = if sliding {
        RValue::Binary(BinOp::Add, Operand::Copy(Place::Local(idx)), Operand::Const(Const::Int(1)))
    } else {
        RValue::Use(end_i)
    };
    b.emit(StmtKind::Assign(Place::Local(idx), next_i));
    b.terminate(Term::Goto(head));

    b.start(done);
    let iter = b.rt_call("ts_iter_new", vec![out], cx.ty.clone(), cx.repr);
    Ok((iter, cx.ty, cx.repr))
}

pub fn chunks<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    iter_slice_groups(b, cx, false)
}

pub fn windows<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    iter_slice_groups(b, cx, true)
}

/// `Iterator.concat(a, b, ...)` and `Iterator.from(x)`.
///
/// An `Iter` here is a snapshot the runtime already built over a dense array,
/// which `src/api/iterator.rs` explains and which is what makes a chain over
/// one a single walk. So concatenation is the arrays joined and one snapshot
/// taken, rather than a cursor per source with a switch between them.
///
/// That is eager where the specification is lazy: `Iterator.concat` there does
/// not ask the second argument for its iterator until the first runs out. The
/// difference is observable only for a source whose iteration has an effect,
/// and this compiler has none: every iterable it accepts here is already a
/// materialised array. Where that stops being true this has to become a
/// cursor, and the note is here rather than in a commit message for that
/// reason.
pub fn concat<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let Ty::Iter(elem) = cx.ty.inner().clone() else {
        return err(b.file, cx.span, "`Iterator.concat` answers an iterator");
    };
    let arr = Ty::Array(elem);
    let mut acc: Option<Operand> = None;
    for a in &cx.call.arguments {
        let Some(e) = a.as_expression() else {
            return err(b.file, cx.span, "`Iterator.concat` takes no spread");
        };
        let next = b.as_source_array(e, &arr)?;
        acc = Some(match acc {
            None => next,
            Some(so_far) => {
                let rv = b.rt_call("ts_array_concat", vec![so_far, next], arr.clone(), Repr::F64);
                b.into_temp(rv, arr.clone(), Repr::F64)
            }
        });
    }
    // No arguments is the empty iterator, which is an empty array snapshotted
    // rather than a case of its own.
    let source = match acc {
        Some(o) => o,
        None => {
            let er = b.elem_r(elem_of(&arr));
            let (size, _) = elem_of(&arr).layout(er, b.a.target);
            let rv = b.rt_call(
                "ts_array_new",
                vec![
                    Operand::Const(Const::Int(size as i64)),
                    Operand::Const(Const::Int(0)),
                    elem_ops_operand(elem_of(&arr)),
                ],
                arr.clone(),
                Repr::F64,
            );
            b.into_temp(rv, arr.clone(), Repr::F64)
        }
    };
    let rv = b.rt_call("ts_iter_new", vec![source], cx.ty.clone(), cx.repr);
    Ok((rv, cx.ty, cx.repr))
}

/// `Iterator.zip([xs, ys])` and `Iterator.zipKeyed({ a: xs, b: ys })`.
///
/// An iterator here is a snapshot over a dense array, which is what made
/// `concat` an array join; this walks several of those at once, so the array
/// of steps is built first and wrapped after. Each step is one value taken
/// from each source at the same index, laid out as the tuple or the record the
/// checker read off the argument.
///
/// The walk stops at the shortest source, which is the specification's default
/// mode and the only one built: the other two change what a step holds rather
/// than how many there are, and `tc_zip` refuses the options bag by name.
pub fn zip<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let Ty::Iter(step) = cx.ty.inner().clone() else {
        return err(b.file, cx.span, "`Iterator.zip` answers an iterator");
    };
    let Some(arg) = cx.call.arguments.first().and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, "`Iterator.zip` needs its sources");
    };
    // The same peeling the checker does, and for the same reason: what is read
    // is the argument as it is written.
    let mut arg = arg;
    while let Expression::ParenthesizedExpression(p) = arg {
        arg = &p.expression;
    }
    // The element each source contributes, in the order the step holds them.
    // The checker built the step out of exactly these, so reading it back is
    // what keeps the two halves saying the same thing.
    let parts: Vec<Ty> = match step.inner() {
        Ty::Tuple(items) => items.to_vec(),
        Ty::Shape(i) => b.a.shapes[*i as usize].fields.iter().map(|f| f.ty.clone()).collect(),
        other => {
            return err(
                b.file,
                cx.span,
                format!("a zipped step is a tuple or a record, not a `{other}`"),
            );
        }
    };
    // The sources as they were written. A record's fields are held in layout
    // order rather than the order the literal wrote them, so the value for
    // each field is looked up by name.
    let mut exprs: Vec<&'a Expression<'a>> = Vec::new();
    match arg {
        Expression::ArrayExpression(a) => {
            for el in &a.elements {
                let Some(e) = el.as_expression() else {
                    return err(b.file, cx.span, "`Iterator.zip` takes no spread");
                };
                exprs.push(e);
            }
        }
        Expression::ObjectExpression(o) => {
            let Ty::Shape(i) = step.inner() else {
                return err(b.file, cx.span, "`Iterator.zipKeyed` answers a record");
            };
            let names: Vec<String> =
                b.a.shapes[*i as usize].fields.iter().map(|f| f.name.clone()).collect();
            for name in &names {
                let mut found = None;
                for p in &o.properties {
                    let ObjectPropertyKind::ObjectProperty(p) = p else { continue };
                    if p.key.static_name().as_deref() == Some(name.as_str()) {
                        found = Some(&p.value);
                    }
                }
                let Some(e) = found else {
                    return err(b.file, cx.span, format!("`{name}` has no source here"));
                };
                exprs.push(e);
            }
        }
        _ => {
            return err(
                b.file,
                cx.span,
                "`Iterator.zip` needs its sources written out at the call; a value holding \
                 them says nothing about how many there are",
            );
        }
    }
    if exprs.len() != parts.len() {
        return err(b.file, cx.span, "the sources and the step disagree about how many");
    }

    let mut bases: Vec<LocalId> = Vec::new();
    let mut shortest: Option<Operand> = None;
    for (e, part) in exprs.iter().zip(&parts) {
        let arr = Ty::Array(Arc::new(part.clone()));
        let src = b.as_source_array(e, &arr)?;
        let Some(base) = src.local() else {
            return err(b.file, cx.span, "this source is not supported yet in the MIR builder");
        };
        bases.push(base);
        let len = b.into_temp(RValue::Len(src), Ty::Num, Repr::Int);
        shortest = Some(match shortest {
            None => len,
            Some(so_far) => {
                // The shorter of the two, which is what stops the walk where
                // the first source runs out.
                let less = b.into_temp(
                    RValue::Binary(BinOp::Lt, len.clone(), so_far.clone()),
                    Ty::Bool,
                    Repr::Int,
                );
                let pick = b.temp(Ty::Num, Repr::Int);
                let (yes, no, join) = (b.fresh(), b.fresh(), b.fresh());
                b.terminate(Term::If { cond: less, then: yes, else_: no });
                b.start(yes);
                b.emit(StmtKind::Assign(Place::Local(pick), RValue::Use(len)));
                b.terminate(Term::Goto(join));
                b.start(no);
                b.emit(StmtKind::Assign(Place::Local(pick), RValue::Use(so_far)));
                b.terminate(Term::Goto(join));
                b.start(join);
                Operand::Copy(Place::Local(pick))
            }
        });
    }
    let Some(len) = shortest else {
        return err(b.file, cx.span, "`Iterator.zip` with no sources has nothing to walk");
    };

    let arr_ty = Ty::Array(Arc::new(step.inner().clone()));
    b.runtime_array(step.inner(), "zipping", cx.span)?;
    let out = b.temp(arr_ty.clone(), Repr::F64);
    let (size, _) = step.inner().layout(Repr::F64, b.a.target);
    let seed = b.rt_call(
        "ts_array_new",
        vec![
            Operand::Const(Const::Int(size as i64)),
            len.clone(),
            elem_ops_operand(step.inner()),
        ],
        arr_ty,
        Repr::F64,
    );
    b.emit(StmtKind::Assign(Place::Local(out), seed));

    let idx = b.body.new_temp(Ty::Num, Repr::Int);
    b.emit(StmtKind::Assign(Place::Local(idx), RValue::Use(Operand::Const(Const::Int(0)))));
    let head = b.fresh();
    let body_b = b.fresh();
    let exit = b.fresh();
    b.terminate(Term::Goto(head));

    b.start(head);
    let more = b.into_temp(
        RValue::Binary(BinOp::Lt, Operand::Copy(Place::Local(idx)), len),
        Ty::Bool,
        Repr::Int,
    );
    b.terminate(Term::If { cond: more, then: body_b, else_: exit });

    b.start(body_b);
    let mut items = Vec::new();
    for (base, part) in bases.iter().zip(&parts) {
        let v = b.into_temp(
            RValue::Load(Place::Index {
                base: *base,
                index: Box::new(Operand::Copy(Place::Local(idx))),
            }),
            part.clone(),
            Repr::F64,
        );
        items.push(v);
    }
    let one = match step.inner() {
        Ty::Tuple(tys) => {
            let Some(&shape) = b.a.tuple_shape.get(tys.as_slice()) else {
                return err(b.file, cx.span, "this tuple type has no layout");
            };
            RValue::tuple(shape, items)
        }
        Ty::Shape(i) => {
            // Every field written, which is what a step always is: a source
            // that ran out is what stops the walk rather than what leaves a
            // hole.
            let present = crate::mir::Presence::all();
            RValue::Object { shape: *i, fields: items, present, spread: Vec::new(), on_stack: false }
        },
        other => {
            return err(b.file, cx.span, format!("a zipped step is not a `{other}`"));
        }
    };
    let one = b.into_temp(one, step.inner().clone(), Repr::F64);
    b.emit(StmtKind::Assign(
        Place::Index { base: out, index: Box::new(Operand::Copy(Place::Local(idx))) },
        RValue::Use(one),
    ));
    b.emit(StmtKind::Assign(
        Place::Local(idx),
        RValue::Binary(
            BinOp::Add,
            Operand::Copy(Place::Local(idx)),
            Operand::Const(Const::Int(1)),
        ),
    ));
    b.terminate(Term::Goto(head));

    b.start(exit);
    let src = Operand::Copy(Place::Local(out));
    let rv = b.rt_call("ts_iter_new", vec![src], cx.ty.clone(), cx.repr);
    Ok((rv, cx.ty, cx.repr))
}

/// `Iterator.from(x)`, the entry point to the helpers.
///
/// An array is snapshotted and an iterator is already one, so the second case
/// is the identity. node wraps a foreign iterator in an `Iterator` instance so
/// the helpers reach it; here every iterator is the same type and already has
/// them.
pub fn from<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let Some(e) = cx.call.arguments.first().and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, "`Iterator.from` needs an iterable");
    };
    let (rv, t, r) = b.expr(e)?;
    if matches!(t.inner(), Ty::Iter(_)) {
        return Ok((rv, t, r));
    }
    let Ty::Iter(elem) = cx.ty.inner().clone() else {
        return err(b.file, cx.span, "`Iterator.from` answers an iterator");
    };
    let arr = Ty::Array(elem);
    let (rv, t, r) = b.convert(rv, t, r, &arr, Repr::F64);
    let source = b.materialise(rv, t, r);
    let rv = b.rt_call("ts_iter_new", vec![source], cx.ty.clone(), cx.repr);
    Ok((rv, cx.ty, cx.repr))
}

impl<'a> Builder<'a> {
    /// One argument of `Iterator.concat`, as the dense array a snapshot is
    /// taken over.
    ///
    /// An array is already one. An iterator is not, and converting it as if it
    /// were produced IR that built and then exited without a word: what a
    /// snapshot holds is its items and a cursor, so what a concatenation wants
    /// is the part it has not walked yet, which is `ts_iter_rest`. That also
    /// gives the specification's behaviour for a partly consumed source, the
    /// elements already taken not appearing again.
    fn as_source_array(
        &mut self,
        e: &'a Expression<'a>,
        arr: &Ty,
    ) -> R<Operand> {
        let (rv, t, r) = self.expr(e)?;
        if matches!(t.inner(), Ty::Iter(_)) {
            let it = self.materialise(rv, t, r);
            let rest = self.rt_call("ts_iter_rest", vec![it], arr.clone(), Repr::F64);
            return Ok(self.into_temp(rest, arr.clone(), Repr::F64));
        }
        // A set is a table rather than a payload, so it is snapshotted the way
        // `for...of` over one is. Converting it instead handed a `TsMap` to a
        // walk that indexes a `TsArray`, which is a segmentation fault at the
        // first element: `Iterator.concat` over a `Set` was that.
        if let Ty::Set(elem) = t.inner().clone() {
            let set = self.materialise(rv, t, r);
            self.runtime_array(&elem, "iterating a Set", e.span())?;
            let helper = super::collection::set_snapshot(&elem);
            let of = Ty::Array(elem);
            self.used_rt.insert(helper);
            let snap = self.rt_call_args(helper, vec![set]);
            let snap = self.into_temp(snap, of.clone(), Repr::F64);
            let (rv, t, r) = self.convert(RValue::Use(snap), of, Repr::F64, arr, Repr::F64);
            return Ok(self.materialise(rv, t, r));
        }
        let (rv, t, r) = self.convert(rv, t, r, arr, Repr::F64);
        Ok(self.materialise(rv, t, r))
    }
}

/// The element of an array type, for the two above.
fn elem_of(t: &Ty) -> &Ty {
    match t {
        Ty::Array(e) => e,
        other => other,
    }
}

impl<'a> Builder<'a> {
    /// What a step answers, from whether the sequence ended and the value it
    /// held where it did not: `IteratorResult`, the variant whose `done` is
    /// `true` or the one whose `done` is `false`, widened to the union.
    fn step_answer(&mut self, result: &Ty, done: Operand, value: LocalId, elem: &Ty, returned: Option<(LocalId, Ty)>) -> R<RValue> {
        // A step declared as one layout of `value` and `done`, which a
        // surface's own table may still name.
        if let Ty::Shape(idx) = result.inner() {
            let shape = self.a.shapes[*idx as usize].clone();
            let fields = shape
                .fields
                .iter()
                .map(|f| if f.name == "done" { done.clone() } else { Operand::Copy(Place::Local(value)) })
                .collect();
            return Ok(RValue::Object { shape: *idx, fields, present: crate::mir::Presence::all(), spread: Vec::new(), on_stack: false });
        }
        let out = self.temp(result.clone(), Repr::F64);
        let (ended, going, join) = (self.fresh(), self.fresh(), self.fresh());
        self.terminate(Term::If { cond: done, then: ended, else_: going });
        for (block, finished) in [(ended, true), (going, false)] {
            self.start(block);
            let answer = self.step_variant(result, finished, value, elem, returned.as_ref())?;
            self.emit(StmtKind::Assign(Place::Local(out), answer));
            self.terminate(Term::Goto(join));
        }
        self.start(join);
        Ok(RValue::Use(Operand::Copy(Place::Local(out))))
    }

    fn step_variant(&mut self, result: &Ty, finished: bool, value: LocalId, elem: &Ty, returned: Option<&(LocalId, Ty)>) -> R<RValue> {
        let members = self.a.layout_members(result.inner())
            .or_else(|| self.a.tagged_members(result.inner()))
            .unwrap_or_default();
        let found = members.iter().find_map(|m| match m {
            Ty::Shape(i) | Ty::Iface(i) => {
                let done = self.a.shapes[*i as usize].fields.iter().find(|f| f.name == "done")?;
                (matches!(done.ty.inner(), Ty::BoolLit(true)) == finished).then_some(*i)
            }
            _ => None,
        });
        let Some(idx) = found else {
            return err(self.file, self.span, "a step's answer has no variant for where the sequence is");
        };
        let shape = self.a.shapes[idx as usize].clone();
        let mut fields = Vec::new();
        for f in &shape.fields {
            let (rv, t, r) = if f.name == "done" {
                (RValue::Use(Operand::Const(Const::Bool(finished))), Ty::BoolLit(finished), Repr::Int)
            } else if finished {
                match returned {
                    Some((l, t)) => (RValue::Use(Operand::Copy(Place::Local(*l))), t.clone(), Repr::F64),
                    None => (RValue::Use(Operand::Const(Const::Undef)), Ty::Undef, Repr::F64),
                }
            } else {
                (RValue::Use(Operand::Copy(Place::Local(value))), elem.clone().opt(), Repr::F64)
            };
            let (rv, _, _) = self.convert(rv, t, r, &f.ty, f.repr);
            fields.push(self.materialise(rv, f.ty.clone(), f.repr));
        }
        let object = RValue::Object { shape: idx, fields, present: crate::mir::Presence::all(), spread: Vec::new(), on_stack: false };
        let (rv, _, _) = self.convert(object, Ty::Shape(idx), Repr::F64, result, Repr::F64);
        Ok(rv)
    }
}
