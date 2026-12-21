//! `Promise`: its combinators, and the reaction a `then` or an `await` installs.

use std::sync::Arc;
use super::super::*;
use super::Cx;

/// What an `allSettled` outcome object is made of: the two member layouts and
/// where each field sits in them.
///
/// One struct rather than twelve parameters, because the loop that fills them
/// in is written in a coroutine body and the caller that works them out is
/// not.
struct SettledShapes {
    ok_shape: u32,
    bad_shape: u32,
    ok_status_i: u32,
    ok_value_i: u32,
    ok_value_ty: Ty,
    ok_value_r: Repr,
    bad_status_i: u32,
    bad_reason_i: u32,
    bad_reason_ty: Ty,
    bad_reason_r: Repr,
    ok_lit: u32,
    bad_lit: u32,
}

impl<'a> Builder<'a> {
    fn promise_all_finish(&mut self, name: &str, items: &crate::ty::TupleTy) -> R<Body> {
        let result = Ty::Tuple(items.clone());
        let array = Ty::Array(Arc::new(Ty::Unknown));
        self.body = Body::new(name.into(), (result.clone(), Repr::F64));
        let input = self.body.new_local(array.clone(), Repr::F64, None);
        self.body.params.push(input);
        let entry = self.fresh();
        self.start_entry(entry);
        let source = Operand::Copy(Place::Local(input));
        let mut fields = Vec::new();
        for (index, ty) in items.iter().enumerate() {
            let (rv, got, repr) = self.element_of(source.clone(), &array, index, self.span)?;
            // `promise_tuple_inputs` widened this position from `ty`, so what
            // is under the tag is a `ty` and the read is the pointer: asking
            // an array what its slots hold is for a value nobody can vouch for,
            // and it refused a `Promise<string[]>` its own `string[]`.
            let (rv, got, repr) = if let Ty::Array(_) | Ty::Dict(_) = ty.inner() {
                let held = self.materialise(rv, got, repr);
                let slots = match ty.inner() {
                    Ty::Array(_) => Ty::Array(Arc::new(Ty::Unknown)),
                    _ => Ty::Dict(Arc::new(Ty::Unknown)),
                };
                let RValue::SumGet { value, slot, .. } = self.sum_get(&Ty::Unknown, &slots, held) else {
                    unreachable!("`sum_get` answers a `SumGet`");
                };
                let read = RValue::SumGet { value, ty: ty.inner().clone(), slot };
                self.convert(read, ty.inner().clone(), Repr::F64, ty, Repr::F64)
            } else {
                self.convert(rv, got, repr, ty, Repr::F64)
            };
            fields.push(self.materialise(rv, got, repr));
        }
        let shape = self.a.tuple_shape[items.as_slice()];
        let length = self.into_temp(RValue::Len(source), Ty::Num, Repr::Int);
        let value = self.into_temp(RValue::Tuple { shape, items: fields, length, on_stack: false }, result, Repr::F64);
        self.terminate(Term::Return(Some(value)));
        Ok(std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int))))
    }

    fn promise_tuple_inputs(&mut self, source: Operand, items: &crate::ty::TupleTy) -> R<Operand> {
        let promise = Ty::Promise(Arc::new(Ty::Unknown));
        let array = Ty::Array(Arc::new(promise.clone()));
        let output = self.into_temp(RValue::Array { elem: promise.clone(), elem_repr: Repr::F64, items: Vec::new(), on_stack: false }, array, Repr::F64);
        let length = self.tuple_length(&source, items);
        let source_ty = Ty::Tuple(items.clone());
        for index in 0..items.len() {
            let present = self.fresh();
            let next = self.fresh();
            let inside = self.into_temp(RValue::Binary(BinOp::Lt, Operand::Const(Const::Int(index as i64)), length.clone()), Ty::Bool, Repr::Int);
            self.terminate(Term::If { cond: inside, then: present, else_: next });
            self.start(present);
            let (rv, ty, repr) = self.element_of(source.clone(), &source_ty, index, self.span)?;
            let value = self.materialise(rv, ty.clone(), repr);
            let rv = if matches!(ty, Ty::Promise(_)) {
                self.convert(RValue::Use(value), ty, repr, &promise, Repr::F64).0
            } else {
                self.resolved_promise(value, ty, repr, promise.clone(), Repr::F64)
            };
            let value = self.materialise(rv, promise.clone(), Repr::F64);
            self.push_array(&output, value, &promise, Repr::F64);
            self.terminate(Term::Goto(next));
            self.start(next);
        }
        Ok(output)
    }

    fn promise_array_inputs(&mut self, source: Operand, element: &Ty) -> R<Operand> {
        let promise = Ty::Promise(Arc::new(Ty::Unknown));
        let array = Ty::Array(Arc::new(promise.clone()));
        let output = self.into_temp(RValue::Array { elem: promise.clone(), elem_repr: Repr::F64, items: Vec::new(), on_stack: false }, array, Repr::F64);
        let repr = self.elem_r(element);
        let span = self.span;
        let out = output.clone();
        self.walk_array_value(source, element, repr, |b, item, ty, _| {
            let (rv, _, _) = b.dispatch_members(item, ty, promise.clone(), Repr::F64, span, |b, value, member| {
                Ok(if matches!(member, Ty::Promise(_)) {
                    b.convert(RValue::Use(value), member, Repr::F64, &promise, Repr::F64)
                } else {
                    (b.resolved_promise(value, member, Repr::F64, promise.clone(), Repr::F64), promise.clone(), Repr::F64)
                })
            })?;
            let value = b.materialise(rv, promise.clone(), Repr::F64);
            b.push_array(&out, value, &promise, Repr::F64);
            Ok(())
        })?;
        Ok(output)
    }

    fn promise_all_store(&mut self, name: &str, value: &Ty) -> R<Body> {
        self.body = Body::new(name.into(), (Ty::Void, Repr::Int));
        let promise = self.body.new_local(Ty::Promise(Arc::new(value.clone())), Repr::F64, None);
        let array = self.body.new_local(Ty::Array(Arc::new(value.clone())), Repr::F64, None);
        let index = self.body.new_local(Ty::Num, Repr::Int, None);
        self.body.params.extend([promise, array, index]);
        let entry = self.fresh();
        self.start_entry(entry);
        let promise = Operand::Copy(Place::Local(promise));
        let bits = self.into_temp(
            self.rt_call_args("ts_promise_take_value", vec![promise.clone()]),
            Ty::Num, Repr::Int,
        );
        self.used_rt.insert("ts_promise_take_value");
        let value = self.unpack_promise_value(promise, bits, value, Repr::F64)?;
        self.emit(StmtKind::Assign(
            Place::Index { base: array, index: Box::new(Operand::Copy(Place::Local(index))) },
            RValue::Use(value),
        ));
        self.terminate(Term::Return(None));
        Ok(std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int))))
    }

    /// An array the runtime built rather than the compiler.
    ///
    /// `ts_map_values` and friends copy raw eight-byte slots, and a number in
    /// one of those slots is a double: the runtime knows nothing of the
    /// representation the fixpoint chose. Reading such a payload back as
    /// `i64` would print the bit pattern, so `infer.rs` has to have demoted
    /// the element representation before any of them is reached.
    /// `Promise.allSettled`, as a loop this emits rather than a helper it calls.
    ///
    /// The runtime cannot build the result: an outcome is
    /// `{ status: "fulfilled"; value: T }` or `{ status: "rejected"; reason:
    /// Error }`, and those are layouts only the compiler knows. So the waiting
    /// is three runtime calls that never throw, and everything else is here.
    ///
    /// Unlike `all`, this settles every input. A rejection becomes an object
    /// rather than an exception, which is the whole difference between them.
    /// `resolve` for a promise: a closure whose environment is the promise and
    /// whose code is the runtime function that settles it. Which thunk depends
    /// only on how the value is passed.
    pub(in crate::build) fn resolve_closure(&mut self, promise: &Operand, inner: &Ty) -> Operand {
        let thunk: &'static str = if *inner == Ty::Void {
            "ts_resolve_void"
        } else if inner.is_bool() {
            // Not a double: the bits a promise keeps are read back by the
            // value's own type, and `1.0`'s low bit is zero.
            "ts_resolve_bool"
        } else if inner.ll_repr(Repr::F64) == "ptr" {
            // By how the value is held rather than by `is_ptr`, which says no
            // to `M | undefined`: that is a pointer too, and through the
            // double thunk it was stored without the promise owning it, so the
            // `await` read freed memory.
            "ts_resolve_ptr"
        } else {
            "ts_resolve_f64"
        };
        self.used_rt.insert(thunk);
        let fnty = Ty::Fn(Arc::new(crate::ty::FnTy::new(vec![inner.clone()], Ty::Void)));
        let rv = self.rt_call(
            "ts_promise_closure",
            vec![Operand::Const(Const::Global(thunk)), promise.clone()],
            fnty.clone(),
            Repr::F64,
        );
        self.materialise(rv, fnty, Repr::F64)
    }

    /// `reject` for a promise: a closure whose environment is the promise and
    /// whose code is the runtime function that settles it as rejected. The
    /// same shape `resolve` has, over a different thunk.
    pub(in crate::build) fn reject_closure(&mut self, promise: &Operand) -> Operand {
        self.used_rt.insert("ts_reject_unknown");
        let fnty = Ty::Fn(Arc::new(crate::ty::FnTy::new(vec![Ty::Unknown], Ty::Void)));
        let rv = self.rt_call(
            "ts_promise_closure",
            vec![Operand::Const(Const::Global("ts_reject_unknown")), promise.clone()],
            fnty.clone(),
            Repr::F64,
        );
        self.materialise(rv, fnty, Repr::F64)
    }

    /// Node's callback shape over a promise-shaped call: `(err, value)` where
    /// nothing went wrong and `(err)` where something did.
    ///
    /// The task it spawns answers a promise nobody wants, which is what makes
    /// this a statement rather than an expression: `fs.stat(p, cb)` answers
    /// `undefined` under node and the reaction is the whole of what it did.
    pub(in crate::build) fn callback_reaction(
        &mut self,
        promise: Operand,
        value: &Ty,
        cb: &'a Expression<'a>,
        span: Span,
    ) -> R<()> {
        let ty = Ty::Promise(Arc::new(Ty::Void));
        let (rv, t, r) =
            self.promise_reaction(promise, value, cb, None, &ty, span, Reaction::Callback)?;
        // Into a local rather than evaluated and dropped, so the release pass
        // has something to hang the promise's own release on.
        self.into_temp(rv, t, r);
        Ok(())
    }

    /// The same over a callback already evaluated, handed `fields` of the
    /// record the call answers where it names any: `(err, address, family)`.
    ///
    /// Evaluated by the caller because the callback is an argument, and an
    /// argument is evaluated before the call it is passed to: a member that
    /// validates and throws has to do so after the callback expression ran.
    pub(in crate::build) fn callback_reaction_over(
        &mut self,
        promise: Operand,
        value: &Ty,
        fields: &'static [&'static str],
        callback: (RValue, Ty, Repr),
        span: Span,
    ) -> R<()> {
        let ty = Ty::Promise(Arc::new(Ty::Void));
        let kind = if fields.is_empty() { Reaction::Callback } else { Reaction::CallbackFields(fields) };
        let (rv, t, r) = self.reaction_over(promise, value, callback, None, &ty, span, kind)?;
        self.into_temp(rv, t, r);
        Ok(())
    }

    /// What node's callback shape is over a call answering `value`.
    ///
    /// The failure first and the value second, and the value parameter is not
    /// there at all where the call answers nothing: `fs.unlink(p, (err) =>
    /// ...)` is that one. Where `fields` names any, they stand in the value's
    /// place, each as the record holds it.
    pub(in crate::build) fn callback_shape(
        &self,
        value: &Ty,
        fields: &[&str],
        span: Span,
    ) -> R<crate::ty::FnTy> {
        let mut params = vec![Ty::Class("Error".into()).opt_with(crate::ty::Nullish::NULL)];
        if !fields.is_empty() {
            params.extend(self.callback_fields(value, fields, span)?.into_iter().map(|(_, _, f)| f.ty));
        } else if *value != Ty::Void {
            params.push(value.clone());
        }
        Ok(crate::ty::FnTy::new(params, Ty::Void))
    }

    /// The fields a `CallbackFields` reaction hands over, in the order it
    /// names them, each with its slot in the record's layout.
    fn callback_fields(
        &self,
        value: &Ty,
        names: &[&str],
        span: Span,
    ) -> R<Vec<(u32, FieldOwner, crate::infer::Field)>> {
        let Ty::Shape(shape) = value.inner() else {
            return err(self.file, span, "a callback handed a record's fields needs the record");
        };
        names
            .iter()
            .map(|name| match self.a.shapes[*shape as usize].field(name) {
                Some((index, field)) => Ok((index as u32, FieldOwner::Shape(*shape), field.clone())),
                None => err(self.file, span, format!("the record a callback is handed has no `{name}`")),
            })
            .collect()
    }

    /// `p.then(f)`, as a task that awaits `p` and calls `f`.
    ///
    /// This is deliberately not a second suspension mechanism. The reaction is
    /// a coroutine whose only `await` is of `p`, so parking, resuming and
    /// turning a throw into a rejected promise are all the machinery `await`
    /// already has. What `then` adds is that the task is queued rather than
    /// entered, because a reaction never runs in the turn that registered it.
    ///
    /// A rejected `p` needs no handling with one callback: awaiting one
    /// throws, and the catch-all every coroutine body carries turns that into
    /// a rejection of the chained promise. `rejected` is `then`'s second
    /// callback, the one a rejection of the source reaches and a throw from
    /// the first does not.
    pub(in crate::build) fn promise_reaction(
        &mut self,
        recv: Operand,
        value: &Ty,
        cb: &'a Expression<'a>,
        rejected: Option<&'a Expression<'a>>,
        ty: &Ty,
        span: Span,
        kind: Reaction,
    ) -> R<(RValue, Ty, Repr)> {
        let callback = self.expr(cb)?;
        self.reaction_over(recv, value, callback, rejected, ty, span, kind)
    }

    fn reaction_over(
        &mut self,
        recv: Operand,
        value: &Ty,
        (crv, ct, cr): (RValue, Ty, Repr),
        rejected: Option<&'a Expression<'a>>,
        ty: &Ty,
        span: Span,
        kind: Reaction,
    ) -> R<(RValue, Ty, Repr)> {
        let repr = Repr::F64;
        let Ty::Promise(result) = ty.inner().clone() else {
            return err(self.file, span, "`then` answers with a promise");
        };
        let result = Arc::unwrap_or_clone(result);
        // A handler's own answer, which is half of `catch`'s result where the
        // two differ: the reaction converts it into the union rather than
        // reading it as the union. A `then` handler answering an `unknown`
        // where the chain settles with a type is converted the same way.
        let handler_ret = match ct.inner() {
            Ty::Fn(f) => f.ret.clone(),
            _ => result.clone(),
        };
        // What a `catch` handler reads its reason as, which the checker
        // decided from the handler: `unknown` unless it reads a member off it.
        let reason = match ct.inner() {
            Ty::Fn(f) => f.params.first().cloned().unwrap_or(Ty::Unknown),
            _ => Ty::Class("Error".into()),
        };
        // When `value` is `Ty::Void`, a `then` callback that declares a
        // parameter receives `undefined` (`Ty::Undef`), whereas a 0-parameter
        // callback receives no argument at all.
        let then_takes_arg = matches!(kind, Reaction::Then)
            && (*value != Ty::Void || matches!(ct.inner(), Ty::Fn(f) if !f.params.is_empty()));
        let then_param = if *value == Ty::Void { Ty::Undef } else { value.clone() };
        let cb_ty = Ty::Fn(Arc::new(match kind {
            Reaction::Then => crate::ty::FnTy::new(
                if then_takes_arg { vec![then_param.clone()] } else { Vec::new() },
                handler_ret,
            ),
            Reaction::Catch => crate::ty::FnTy::new(vec![reason.clone()], handler_ret),
            Reaction::Finally => crate::ty::FnTy::new(vec![], handler_ret),
            Reaction::Callback => self.callback_shape(value, &[], span)?,
            Reaction::CallbackFields(names) => self.callback_shape(value, names, span)?,
        }));
        // What the callback actually answers, which for a `then` may be a
        // *promise* of the chained one's value: `p.then(step)` where `step`
        // answers a `Promise<R>` settles with `R` and not with the promise, so
        // the body has to await what it gets back. The checker flattened the
        // type on its side and this is the other half of the same fact.
        let chained = matches!(kind, Reaction::Then | Reaction::Catch)
            && matches!(ct.inner(), Ty::Fn(f) if f.ret.inner() == &Ty::Promise(Arc::new(result.clone())));
        let cb_ty = if chained {
            let params = match kind {
                Reaction::Catch => vec![reason],
                _ if !then_takes_arg => Vec::new(),
                _ => vec![then_param],
            };
            Ty::Fn(Arc::new(crate::ty::FnTy::new(
                params,
                Ty::Promise(Arc::new(result.clone())),
            )))
        } else {
            cb_ty
        };
        // A function value whose parameters are held differently from the
        // slot's crosses through an adapter: `then(show)` with `show` taking
        // an `unknown` is handed a bare number by the reaction, and without
        // one read its bits as a tagged word.
        // Only the parameters: what the callback answers is converted where
        // the reaction reads it, and a promise of nothing passes no argument
        // at all, whatever the slot's type spells for it.
        let reads_differently = |src: &crate::ty::FnTy, dst: &crate::ty::FnTy| {
            let mut probe = src.clone();
            probe.ret = dst.ret.clone();
            !src.params.is_empty()
                && dst.params.iter().all(|p| *p != Ty::Void)
                && !crate::ty::fn_abi_same(&probe, dst, self.a.target)
        };
        let (crv, ct, cr) = match (ct.inner(), cb_ty.inner()) {
            (Ty::Fn(src), Ty::Fn(dst)) if reads_differently(src, dst) => {
                self.convert(crv, ct, cr, &cb_ty, Repr::F64)
            }
            _ => (crv, ct, cr),
        };
        let callback = self.materialise(crv, ct, cr);
        // The second callback as the checker typed it: what it reads the
        // reason as and what it answers are its own.
        let second = match rejected {
            Some(e2) => {
                let (rv, t, r) = self.expr(e2)?;
                let second_ty = match t.inner() {
                    Ty::Fn(f) => Ty::Fn(Arc::new(crate::ty::FnTy::new(
                        vec![f.params.first().cloned().unwrap_or(Ty::Unknown)],
                        f.ret.clone(),
                    ))),
                    _ => return err(self.file, e2.span(), "`then`'s second argument is a function"),
                };
                let (rv, t, r) = self.convert(rv, t, r, &second_ty, Repr::F64);
                Some((self.materialise(rv, t, r), second_ty))
            }
            None => None,
        };

        // The frame carries what the reaction needs: the promise to await and
        // the callback to call. Both are counted, so the frame owns them and
        // its release is what lets them go.
        let frame_idx = self.frames.len() as u32;
        let src_ty = Ty::Promise(Arc::new(value.clone()));
        let mut slots = vec![
            FrameSlot { ll: "ptr", ty: src_ty.clone(), cell: false, env: None },
            FrameSlot { ll: "ptr", ty: cb_ty.clone(), cell: false, env: None },
        ];
        if let Some((_, second_ty)) = &second {
            slots.push(FrameSlot { ll: "ptr", ty: second_ty.clone(), cell: false, env: None });
        }
        self.frames.push(slots);
        let name = format!("ts.{}.{frame_idx}", kind.tag());

        let saved = self.swap_out();
        let second_ty = second.as_ref().map(|(_, t)| t.clone());
        let built = self.reaction_body(frame_idx, &src_ty, &cb_ty, second_ty.as_ref(), &result, kind, chained);
        self.swap_in(saved);
        self.extra.push(built?);

        // Fill the frame in and queue the reaction.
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
            return err(self.file, span, "the reaction frame needs a local");
        };
        self.emit(StmtKind::Assign(
            Place::Field { base: fr_l, index: 0, owner: FieldOwner::Frame(frame_idx) },
            RValue::Use(recv),
        ));
        self.emit(StmtKind::Assign(
            Place::Field { base: fr_l, index: 1, owner: FieldOwner::Frame(frame_idx) },
            RValue::Use(callback),
        ));
        if let Some((handler, _)) = second {
            self.emit(StmtKind::Assign(
                Place::Field { base: fr_l, index: 2, owner: FieldOwner::Frame(frame_idx) },
                RValue::Use(handler),
            ));
        }
        // A promise reaction is a microtask and a node callback is not: node
        // runs `fs.readFile`'s in the poll phase, after which the tick queue
        // drains before the next microtask. One helper each, so the runtime is
        // told which rather than guessing from the shape.
        let spawn = match kind {
            Reaction::Callback | Reaction::CallbackFields(_) => "ts_spawn_callback",
            _ => "ts_spawn_reaction",
        };
        self.used_rt.insert(spawn);
        let src = self.into_temp(
            RValue::Load(Place::Field {
                base: fr_l,
                index: 0,
                owner: FieldOwner::Frame(frame_idx),
            }),
            src_ty.clone(),
            Repr::F64,
        );
        let call = self.rt_call(
            spawn,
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
        Ok((call, ty.clone(), repr))
    }

    /// One turn of the microtask queue: an `await` of a promise already
    /// settled, which comes back behind everything queued before it.
    pub(in crate::build) fn await_turn(&mut self) {
        let settled = Ty::Promise(Arc::new(Ty::Void));
        let turn = self.rt_call(
            "ts_promise_resolved",
            vec![Operand::Const(Const::Int(0)), Operand::Const(Const::Undef)],
            settled.clone(),
            Repr::F64,
        );
        self.used_rt.insert("ts_promise_resolved");
        self.used_rt.insert("ts_await");
        let turn = self.materialise(turn, settled, Repr::F64);
        let spent = self.temp(Ty::Num, Repr::Int);
        let after = self.fresh();
        let unwind = self.unwind_target();
        self.terminate(Term::Await {
            promise: turn,
            dest: Some(Place::Local(spent)),
            ret: after,
            unwind,
        });
        self.start(after);
    }

    /// Calls a `finally` callback and spends the turns node spends before the
    /// outcome is handed on.
    ///
    /// The specification writes `finally(f)` as a `then` whose two functions
    /// each answer `PromiseResolve(f()).then(...)`. What `f` answered is
    /// waited on as an `await` waits, and the chained promise then adopts
    /// that inner promise, which is a turn more: what follows the chain runs
    /// four turns after the source settles, where what follows a `then` runs
    /// two. A rejection of what `f` answered travels the same route and
    /// replaces the outcome at the same distance; a throw from `f` itself
    /// adopts nothing and rejects at once.
    fn finally_callback(&mut self, cb: LocalId, cb_ty: &Ty) -> R<()> {
        let answers = match cb_ty.inner() {
            Ty::Fn(f) => f.ret.clone(),
            _ => Ty::Void,
        };
        let answer = self.closure_call(
            Callee::Closure(Operand::Copy(Place::Local(cb))),
            Vec::new(),
            0,
            answers.clone(),
            Repr::F64,
        );
        let replaced = self.fresh();
        self.body.blocks[replaced as usize].catches = true;
        self.unwind.push(replaced);
        let waited = self.finally_wait(answer, &answers);
        self.unwind.pop();
        waited?;
        let adopted = self.fresh();
        self.terminate(Term::Goto(adopted));

        self.start(replaced);
        let reason = self.rt_call("ts_current_exc_unknown", vec![], Ty::Unknown, Repr::F64);
        let reason = self.into_temp(reason, Ty::Unknown, Repr::F64);
        self.await_turn();
        let unwind = self.unwind_target();
        self.terminate(Term::Throw { value: reason, unwind });

        self.start(adopted);
        self.await_turn();
        Ok(())
    }

    /// The wait a `finally` makes on what its callback answered. A promise is
    /// awaited and what it settled with let go; anything else is a value
    /// already settled, which costs the one turn. Which of the two a union
    /// holds is the value's to say, member by member.
    fn finally_wait(&mut self, answer: RValue, ty: &Ty) -> R<()> {
        let held = ty.inner().clone();
        let members = self.a.tagged_members(&held).unwrap_or_default();
        let dynamic = matches!(held, Ty::Unknown | Ty::Any);
        let union = !dynamic && members.iter().any(|m| matches!(m, Ty::Promise(_)));
        if !dynamic && !union && !matches!(held, Ty::Promise(_)) {
            self.emit(StmtKind::Eval(answer));
            self.await_turn();
            return Ok(());
        }
        let value = self.materialise(answer, ty.clone(), Repr::F64);
        if dynamic {
            let (rv, t, r) = self.convert(RValue::Use(value), ty.clone(), Repr::F64, &Ty::Unknown, Repr::F64);
            let value = self.materialise(rv, t, r);
            let span = self.span;
            let (rv, t, r) = self.await_operand(value, Ty::Unknown, Repr::F64, Ty::Unknown, Repr::F64, span)?;
            let settled = self.materialise(rv, t, r);
            self.emit(StmtKind::Eval(RValue::Use(settled)));
            return Ok(());
        }
        if ty.is_opt() {
            let absent = self.is_nullish(value.clone(), ty);
            let (gone, here, join) = (self.fresh(), self.fresh(), self.fresh());
            self.terminate(Term::If { cond: absent, then: gone, else_: here });
            self.start(gone);
            self.await_turn();
            self.terminate(Term::Goto(join));
            self.start(here);
            let (rv, _, _) = self.convert(RValue::Use(value), ty.clone(), Repr::F64, &held, Repr::F64);
            self.finally_wait(rv, &held)?;
            self.terminate(Term::Goto(join));
            self.start(join);
            return Ok(());
        }
        if let Ty::Promise(settles) = &held {
            let (rv, t, r) = self.await_value(value, (**settles).clone(), Repr::F64)?;
            let settled = self.materialise(rv, t, r);
            self.emit(StmtKind::Eval(RValue::Use(settled)));
            return Ok(());
        }
        let span = self.span;
        self.dispatch_members(value, &held, Ty::Void, Repr::Int, span, |b, member, of| {
            b.finally_wait(RValue::Use(member), &of)?;
            Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::Int))
        })?;
        Ok(())
    }

    /// What a callback that answered with a promise costs: the chained promise
    /// adopts it rather than settling with it.
    ///
    /// Two suspension points and not one, which is node's count rather than
    /// the obvious one. Resolving a promise *with* a promise enqueues a job
    /// that goes and calls `then` on it, and the reaction that job registers
    /// is a second: a chained `then` therefore lands two microtasks after an
    /// unchained one, and awaiting the inner promise alone landed one early.
    /// `examples/conformance/promise_chains.ts` counts them.
    fn await_chained(&mut self, inner: Operand, result: &Ty) -> R<()> {
        self.await_turn();
        let bits = self.body.new_temp(Ty::Num, Repr::Int);
        let joined = self.fresh();
        let unwind = self.unwind_target();
        self.terminate(Term::Await {
            promise: inner.clone(),
            dest: Some(Place::Local(bits)),
            ret: joined,
            unwind,
        });
        self.start(joined);
        if *result == Ty::Void {
            self.terminate(Term::Return(None));
            return Ok(());
        }
        let v = self.unpack_promise_value(
            inner,
            Operand::Copy(Place::Local(bits)),
            result,
            Repr::F64,
        )?;
        self.terminate(Term::Return(Some(v)));
        Ok(())
    }

    /// The reaction's body: `await` the source, call the callback, return.
    /// Hand-built rather than compiled from a source function, because there is
    /// no source for it; everything after this is the ordinary coroutine
    /// pipeline, so `coro::split` turns the `await` into a state machine and
    /// `rc` places the releases.
    /// Calls a reaction's callback and answers with what it answered, as the
    /// chained promise's value: awaited where it answered a promise of it,
    /// `undefined` where it answered nothing, and converted into the union
    /// where the two paths of the reaction answer different types.
    fn answer_with(&mut self, callback: Operand, callback_ty: &Ty, args: Vec<Operand>, n: usize, result: &Ty, chained: bool) -> R<()> {
        let own = match callback_ty.inner() {
            Ty::Fn(f) if !chained => f.ret.clone(),
            _ => result.clone(),
        };
        let ret = if chained { Ty::Promise(Arc::new(result.clone())) } else { own.clone() };
        let out = self.closure_call(Callee::Closure(callback), args, n, ret.clone(), Repr::F64);
        // A handler that answers a promise that never fulfils, an `async`
        // one that only throws, is adopted all the same: what it settles
        // with is its rejection, and the promise itself is not the value.
        let never = matches!(own.inner(), Ty::Promise(held) if **held == Ty::Never) && !matches!(result.inner(), Ty::Promise(_));
        if chained || never {
            let inner = self.materialise(out, ret, Repr::F64);
            return self.await_chained(inner, result);
        }
        if *result == Ty::Void {
            self.emit(StmtKind::Eval(out));
            self.terminate(Term::Return(None));
        } else if own == Ty::Void {
            self.emit(StmtKind::Eval(out));
            let (rv, ty, repr) = self.convert(RValue::Use(Operand::Const(Const::Undef)), Ty::Undef, Repr::F64, result, Repr::F64);
            let answer = self.materialise(rv, ty, repr);
            self.terminate(Term::Return(Some(answer)));
        } else if own != *result {
            let (rv, ty, repr) = self.convert(out, own, Repr::F64, result, Repr::F64);
            let answer = self.materialise(rv, ty, repr);
            self.terminate(Term::Return(Some(answer)));
        } else {
            let answer = self.materialise(out, result.clone(), Repr::F64);
            self.terminate(Term::Return(Some(answer)));
        }
        Ok(())
    }

    fn reaction_body(
        &mut self,
        frame: u32,
        src_ty: &Ty,
        cb_ty: &Ty,
        second_ty: Option<&Ty>,
        result: &Ty,
        kind: Reaction,
        chained: bool,
    ) -> R<Body> {
        let name = format!("ts.{}.{frame}", kind.tag());
        let param_lls = vec!["ptr", "ptr"];
        self.body = Body::new(format!("{name}.body"), (result.clone(), Repr::F64));
        self.body.is_async = true;
        self.body.coroutine = Some(Coroutine { frame, param_lls, state_slot: None });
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

        let src = self.body.new_local(src_ty.clone(), Repr::F64, Some("src".into()));
        self.emit(StmtKind::Assign(
            Place::Local(src),
            RValue::Load(Place::Field { base: fr, index: 0, owner: FieldOwner::Frame(frame) }),
        ));
        let cb = self.body.new_local(cb_ty.clone(), Repr::F64, Some("cb".into()));
        self.emit(StmtKind::Assign(
            Place::Local(cb),
            RValue::Load(Place::Field { base: fr, index: 1, owner: FieldOwner::Frame(frame) }),
        ));

        // Where a rejection goes. `then` has no handler, so it goes to the
        // catch-all every coroutine carries, which rejects this task's promise
        // and is exactly what `then` should do. The other two handle it, so
        // they get a pad of their own that stops the exception.
        let handler = match kind {
            Reaction::Then if second_ty.is_none() => None,
            Reaction::Then
            | Reaction::Catch
            | Reaction::Finally
            | Reaction::Callback
            | Reaction::CallbackFields(_) => {
                let b = self.body.new_block();
                self.body.blocks[b as usize].catches = true;
                Some(b)
            }
        };
        let bits = self.body.new_temp(Ty::Num, Repr::Int);
        let after = self.fresh();
        let unwind = match handler {
            Some(b) => Some(b),
            None => self.unwind_target(),
        };
        self.terminate(Term::Await {
            promise: Operand::Copy(Place::Local(src)),
            dest: Some(Place::Local(bits)),
            ret: after,
            unwind,
        });

        // The source settled. `then` and `catch` answer with the value they
        // were given; `finally` runs its callback first and answers with the
        // value either way.
        self.start(after);
        let value = match src_ty.inner() {
            Ty::Promise(v) => (**v).clone(),
            other => other.clone(),
        };
        // A source that can never fulfil has no value, so what would be
        // unpacked here is a type with no values at all. The arm is
        // unreachable, and reading the bits as the *result* type is the
        // well-typed way to say so: `Promise.reject(e).catch(() => 1)` is a
        // `Promise<number>` whose fulfilled half no run reaches.
        let value = if value == Ty::Never { result.clone() } else { value };
        // A `Promise<void>` has no value, so there is nothing to unpack and
        // nothing to answer with. Making a local of that type and returning it
        // emitted `load void`, which is not IR: `p.catch(() => {})` over one
        // did not build at all.
        let empty = value == Ty::Void;
        let raw = if empty {
            Operand::Const(Const::Undef)
        } else {
            self.unpack_promise_value(Operand::Copy(Place::Local(src)),
                Operand::Copy(Place::Local(bits)), &value, Repr::F64)?
        };
        let answers = *result != Ty::Void;
        match kind {
            Reaction::Then => {
                let takes_arg = matches!(cb_ty.inner(), Ty::Fn(f) if !f.params.is_empty());
                let args = if empty && !takes_arg { Vec::new() } else { vec![raw] };
                let n = args.len();
                self.answer_with(Operand::Copy(Place::Local(cb)), cb_ty, args, n, result, chained)?;
            }
            // The value the source settled with, as the union the handler's
            // answer widened the result to where it did.
            Reaction::Catch => {
                let answer = if answers && empty {
                    // A source with no value fulfils the union with `undefined`.
                    let (rv, ty, repr) = self.convert(
                        RValue::Use(Operand::Const(Const::Undef)), Ty::Undef, Repr::F64, result, Repr::F64);
                    Some(self.materialise(rv, ty, repr))
                } else if answers && value != *result {
                    let (rv, ty, repr) = self.convert(RValue::Use(raw), value.clone(), Repr::F64, result, Repr::F64);
                    Some(self.materialise(rv, ty, repr))
                } else if answers {
                    Some(raw)
                } else {
                    None
                };
                self.terminate(Term::Return(answer));
            }
            Reaction::Finally => {
                self.finally_callback(cb, cb_ty)?;
                self.terminate(Term::Return(if answers { Some(raw) } else { None }));
            }
            // `null` in the first parameter, which is node's answer and not
            // `undefined`: a program comparing against either can tell.
            Reaction::Callback => {
                let mut args = vec![Operand::Const(Const::Null)];
                if !empty {
                    args.push(raw);
                }
                let n = args.len();
                let call = self.closure_call(
                    Callee::Closure(Operand::Copy(Place::Local(cb))),
                    args,
                    n,
                    Ty::Void,
                    Repr::Int,
                );
                self.emit(StmtKind::Eval(call));
                self.terminate(Term::Return(None));
            }
            // The same with the record taken apart: each field it names is an
            // argument of its own, read out of the answer here.
            Reaction::CallbackFields(names) => {
                let record = match raw.local() {
                    Some(l) => l,
                    None => {
                        let held = self.into_temp(RValue::Use(raw), value.clone(), Repr::F64);
                        let Some(l) = held.local() else {
                            return err(self.file, Span::default(), "a record's fields are read from a local");
                        };
                        l
                    }
                };
                let mut args = vec![Operand::Const(Const::Null)];
                for (index, owner, field) in self.callback_fields(&value, names, Span::default())? {
                    args.push(self.into_temp(
                        RValue::Load(Place::Field { base: record, index, owner }),
                        field.ty,
                        field.repr,
                    ));
                }
                let n = args.len();
                let call = self.closure_call(
                    Callee::Closure(Operand::Copy(Place::Local(cb))),
                    args,
                    n,
                    Ty::Void,
                    Repr::Int,
                );
                self.emit(StmtKind::Eval(call));
                self.terminate(Term::Return(None));
            }
        }

        // The rejected path, for the two that handle one. `catch` answers with
        // what its handler returns; `finally` runs its callback and rethrows,
        // so the chained promise rejects with the reason the source had.
        if let Some(pad) = handler {
            self.start(pad);
            // The reason as whatever it was rejected with, boxed by the
            // counting pair it travelled with: a promise may reject with a
            // string as well as an `Error`, and a `catch` handler's parameter
            // decides what it is read as. An unannotated one reads an `Error`,
            // which is the checked narrowing a reason of any other kind fails.
            // `finally` hands the reason on untouched, and a callback form's
            // reason is always the runtime's own `Error`.
            let e = if matches!(kind, Reaction::Callback | Reaction::CallbackFields(_)) {
                let err_ty = Ty::Class("Error".into());
                let exc = self.rt_call("ts_current_exc", vec![], err_ty.clone(), Repr::F64);
                self.into_temp(exc, err_ty, Repr::F64)
            } else {
                let exc = self.rt_call("ts_current_exc_unknown", vec![], Ty::Unknown, Repr::F64);
                let reason = self.into_temp(exc, Ty::Unknown, Repr::F64);
                let reader = match kind {
                    Reaction::Catch => Some(cb_ty),
                    Reaction::Then => second_ty,
                    _ => None,
                };
                let want = match reader.map(Ty::inner) {
                    Some(Ty::Fn(f)) => f.params.first().cloned().unwrap_or(Ty::Unknown),
                    _ => Ty::Unknown,
                };
                let (rv, et, er) = self.convert(RValue::Use(reason), Ty::Unknown, Repr::F64, &want, Repr::F64);
                self.materialise(rv, et, er)
            };
            match kind {
                Reaction::Catch => {
                    self.answer_with(Operand::Copy(Place::Local(cb)), cb_ty, vec![e], 1, result, chained)?;
                }
                // `then`'s second callback, which the frame holds third.
                Reaction::Then => {
                    let Some(second_ty) = second_ty else {
                        return err(self.file, Span::default(), "a `then` pad without a second callback");
                    };
                    let second = self.body.new_local(second_ty.clone(), Repr::F64, Some("rejected".into()));
                    self.emit(StmtKind::Assign(
                        Place::Local(second),
                        RValue::Load(Place::Field { base: fr, index: 2, owner: FieldOwner::Frame(frame) }),
                    ));
                    let chains = matches!(second_ty.inner(), Ty::Fn(f) if f.ret.inner() == &Ty::Promise(Arc::new(result.clone())));
                    self.answer_with(Operand::Copy(Place::Local(second)), second_ty, vec![e], 1, result, chains)?;
                }
                // The reason in the first parameter and nothing in the
                // second, which is node's: a failed call hands its callback
                // one argument and the value parameter is `undefined`, however
                // many of them a record's fields made.
                Reaction::Callback | Reaction::CallbackFields(_) => {
                    let absent = match kind {
                        Reaction::CallbackFields(names) => names.len(),
                        _ => usize::from(!empty),
                    };
                    let mut args = vec![e];
                    args.extend(std::iter::repeat_n(Operand::Const(Const::Undef), absent));
                    let n = args.len();
                    let call = self.closure_call(
                        Callee::Closure(Operand::Copy(Place::Local(cb))),
                        args,
                        n,
                        Ty::Void,
                        Repr::Int,
                    );
                    self.emit(StmtKind::Eval(call));
                    self.terminate(Term::Return(None));
                }
                _ => {
                    self.finally_callback(cb, cb_ty)?;
                    let unwind = self.unwind_target();
                    self.terminate(Term::Throw { value: e, unwind });
                }
            }
        }
        Ok(std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int))))
    }

    /// `Promise.any`, as a loop this emits rather than a helper it calls.
    ///
    /// The runtime says which input fulfilled first, or that none did. What it
    /// cannot do is build the `AggregateError` for the second case: that is a
    /// class with a layout, and the runtime has no way to lay one out.
    pub(in crate::build) fn promise_any(
        &mut self,
        arg: &'a Expression<'a>,
        ty: &Ty,
        repr: Repr,
        span: Span,
    ) -> R<(RValue, Ty, Repr)> {
        let Ty::Promise(value) = ty.inner().clone() else {
            return err(self.file, span, "`Promise.any` answers with a promise");
        };
        let value = Arc::unwrap_or_clone(value);
        let (arv, at, ar) = self.expr_as_array(arg)?;
        let ps_ty = at.clone();
        let ps = self.materialise(arv, at, ar);

        // The wait, which is a registration on every input rather than a
        // nested pump, and which carries the winning index across: which input
        // fulfilled *first* is a fact about time that only the group saw, and
        // a scan afterwards would answer the lowest index instead.
        let gp_ty = Ty::Promise(Arc::new(Ty::Num));
        self.used_rt.insert("ts_group_first_ok");
        let gp_rv = self.rt_call("ts_group_first_ok", vec![ps.clone()], gp_ty.clone(), Repr::F64);
        let gp = self.materialise(gp_rv, gp_ty.clone(), Repr::F64);

        let frame_idx = self.frames.len() as u32;
        self.frames.push(vec![
            FrameSlot { ll: "ptr", ty: gp_ty.clone(), cell: false, env: None },
            FrameSlot { ll: "ptr", ty: ps_ty.clone(), cell: false, env: None },
        ]);
        let name = format!("ts.any.{frame_idx}");
        let saved = self.swap_out();
        let built = self.any_body(&name, frame_idx, &gp_ty, &ps_ty, &value);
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
            return err(self.file, span, "the reaction frame needs a local");
        };
        self.emit(StmtKind::Assign(
            Place::Field { base: fr_l, index: 0, owner: FieldOwner::Frame(frame_idx) },
            RValue::Use(gp.clone()),
        ));
        self.emit(StmtKind::Assign(
            Place::Field { base: fr_l, index: 1, owner: FieldOwner::Frame(frame_idx) },
            RValue::Use(ps),
        ));
        self.used_rt.insert("ts_spawn_reaction");
        let call = self.rt_call(
            "ts_spawn_reaction",
            vec![
                Operand::Const(Const::FnRef(format!("{name}.body"))),
                fr,
                Operand::Const(Const::FnRef(format!("ts.drop.Frame.{frame_idx}"))),
                Operand::Const(Const::ValueOps(value)),
                gp,
            ],
            ty.clone(),
            repr,
        );
        Ok((call, ty.clone(), repr))
    }

    /// The body of a `Promise.any`: await the wait, then hand over the
    /// winner's value or throw the `AggregateError` over every reason.
    ///
    /// The throw rather than a rejected promise, because the catch-all every
    /// coroutine body carries is what turns one into the other, and that is
    /// the same route a rejection out of an `async function` takes.
    fn any_body(
        &mut self,
        name: &str,
        frame: u32,
        gp_ty: &Ty,
        ps_ty: &Ty,
        value: &Ty,
    ) -> R<Body> {
        let param_lls = vec!["ptr", "ptr"];
        self.body = Body::new(format!("{name}.body"), (value.clone(), Repr::F64));
        self.body.is_async = true;
        self.body.coroutine = Some(Coroutine { frame, param_lls, state_slot: None });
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

        let gp = self.body.new_local(gp_ty.clone(), Repr::F64, Some("wait".into()));
        self.emit(StmtKind::Assign(
            Place::Local(gp),
            RValue::Load(Place::Field { base: fr, index: 0, owner: FieldOwner::Frame(frame) }),
        ));
        let ps_l = self.body.new_local(ps_ty.clone(), Repr::F64, Some("inputs".into()));
        self.emit(StmtKind::Assign(
            Place::Local(ps_l),
            RValue::Load(Place::Field { base: fr, index: 1, owner: FieldOwner::Frame(frame) }),
        ));

        // The wait never rejects, so the catch-all this body carries is the
        // unwind target and there is no pad of its own.
        let won = self.body.new_temp(Ty::Num, Repr::Int);
        let after = self.fresh();
        let unwind = self.unwind_target();
        self.terminate(Term::Await {
            promise: Operand::Copy(Place::Local(gp)),
            dest: Some(Place::Local(won)),
            ret: after,
            unwind,
        });
        self.start(after);
        let ps = Operand::Copy(Place::Local(ps_l));
        let won = Operand::Copy(Place::Local(won));
        let value = value.clone();
        let fulfilled = self.into_temp(
            RValue::Binary(BinOp::Ge, won.clone(), Operand::Const(Const::Int(0))),
            Ty::Bool,
            Repr::Int,
        );

        let ok_b = self.fresh();
        let none_b = self.fresh();
        self.terminate(Term::If { cond: fulfilled, then: ok_b, else_: none_b });

        // Something fulfilled: answer with its value, holding the reference
        // the runtime already took.
        self.start(ok_b);
        let winner = self.into_temp(
            RValue::Load(Place::Index { base: ps_l, index: Box::new(won) }),
            Ty::Promise(Arc::new(value.clone())),
            Repr::F64,
        );
        let bits = self.into_temp(
            self.rt_call_args("ts_promise_take_value", vec![winner.clone()]),
            Ty::Num,
            Repr::Int,
        );
        self.used_rt.insert("ts_promise_take_value");
        if value == Ty::Void {
            self.terminate(Term::Return(None));
        } else {
            let raw = self.unpack_promise_value(winner, bits, &value, Repr::F64)?;
            self.terminate(Term::Return(Some(raw)));
        }

        // Every one rejected: collect the reasons and reject with an
        // `AggregateError` over them, which is what node does.
        self.start(none_b);
        let errs_ty = Ty::Array(Arc::new(Ty::Class("Error".into())));
        let n = self.into_temp(RValue::Len(ps), Ty::Num, Repr::Int);
        let errs_rv = self.rt_call(
            "ts_array_new",
            vec![
                Operand::Const(Const::Int(self.a.target.ptr_bytes as i64)),
                n.clone(),
                Operand::Const(Const::AnyOps(Ty::Class("Error".into()))),
            ],
            errs_ty.clone(),
            Repr::F64,
        );
        let errs = self.materialise(errs_rv, errs_ty, Repr::F64);
        let Some(errs_l) = errs.local() else {
            unreachable!("the reasons array of a `Promise.any` is a local by construction")
        };
        let i = self.body.new_local(Ty::Num, Repr::Int, Some("i".into()));
        self.emit(StmtKind::Assign(
            Place::Local(i),
            RValue::Use(Operand::Const(Const::Int(0))),
        ));
        let head = self.fresh();
        let body_b = self.fresh();
        let built = self.fresh();
        self.terminate(Term::Goto(head));

        self.start(head);
        let more = self.into_temp(
            RValue::Binary(BinOp::Lt, Operand::Copy(Place::Local(i)), n),
            Ty::Bool,
            Repr::Int,
        );
        self.terminate(Term::If { cond: more, then: body_b, else_: built });

        self.start(body_b);
        let p = self.into_temp(
            RValue::Load(Place::Index {
                base: ps_l,
                index: Box::new(Operand::Copy(Place::Local(i))),
            }),
            Ty::Promise(Arc::new(value)),
            Repr::F64,
        );
        // Read as an `unknown` and checked into the `Error` the array holds:
        // a reason of any other kind reaches here as node allows, and is the
        // checked narrowing's refusal rather than a pointer read as one.
        let raw = self.into_temp(
            self.rt_call_args("ts_promise_take_reason", vec![p]),
            Ty::Unknown,
            Repr::F64,
        );
        self.used_rt.insert("ts_promise_take_reason");
        let (rv, rt, rr) = self.convert(RValue::Use(raw), Ty::Unknown, Repr::F64, &Ty::Class("Error".into()), Repr::F64);
        let reason = self.materialise(rv, rt, rr);
        self.emit(StmtKind::Assign(
            Place::Index {
                base: errs_l,
                index: Box::new(Operand::Copy(Place::Local(i))),
            },
            RValue::Use(reason),
        ));
        self.emit(StmtKind::Assign(
            Place::Local(i),
            RValue::Binary(
                BinOp::Add,
                Operand::Copy(Place::Local(i)),
                Operand::Const(Const::Int(1)),
            ),
        ));
        self.terminate(Term::Goto(head));

        // The `AggregateError` itself: allocated zeroed and filled in, rather
        // than through a constructor. A hand-written constructor for a
        // synthesised class is what made `class MyError extends Error` a
        // segfault, and there is no reason to have a second one.
        self.start(built);
        let agg = self.into_temp(
            RValue::New {
                class: "AggregateError".into(),
                args: Vec::new(),
                on_stack: false,
                ctor: false,
            },
            Ty::Class("AggregateError".into()),
            Repr::F64,
        );
        let Some(agg_l) = agg.local() else {
            unreachable!("the aggregate error of a `Promise.any` is a local by construction")
        };
        let msg = self.intern("All promises were rejected");
        let info = self.a.classes["AggregateError"].clone();
        let (mi, _) = info.field("message").expect("an inherited message field");
        let (ei, _) = info.field("errors").expect("an errors field");
        self.emit(StmtKind::Assign(
            Place::Field {
                base: agg_l,
                index: mi as u32,
                owner: FieldOwner::Class("AggregateError".into()),
            },
            RValue::Use(Operand::Const(Const::Str(msg))),
        ));
        // The constructor is not run, so `name` is whatever the block arrived
        // holding, which is nothing: reading `e.name` off one read a null
        // string and segfaulted where node prints `AggregateError`.
        if let Some((ni, _)) = info.field("name") {
            let nm = self.intern("AggregateError");
            self.emit(StmtKind::Assign(
                Place::Field {
                    base: agg_l,
                    index: ni as u32,
                    owner: FieldOwner::Class("AggregateError".into()),
                },
                RValue::Use(Operand::Const(Const::Str(nm))),
            ));
        }
        self.emit(StmtKind::Assign(
            Place::Field {
                base: agg_l,
                index: ei as u32,
                owner: FieldOwner::Class("AggregateError".into()),
            },
            RValue::Use(errs),
        ));
        // Thrown rather than answered as a rejected promise: the catch-all
        // this body carries is what turns one into the other, and it is the
        // route a rejection out of any `async function` takes.
        let unwind = self.unwind_target();
        self.terminate(Term::Throw { value: agg, unwind });

        Ok(std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int))))
    }

    pub(in crate::build) fn all_settled(
        &mut self,
        arg: &'a Expression<'a>,
        ty: &Ty,
        repr: Repr,
        span: Span,
    ) -> R<(RValue, Ty, Repr)> {
        let Ty::Promise(inner) = ty.inner() else {
            return err(self.file, span, "`Promise.allSettled` answers with a promise");
        };
        let Ty::Array(elem) = inner.inner().clone() else {
            return err(self.file, span, "`Promise.allSettled` answers with an array");
        };
        let elem = Arc::unwrap_or_clone(elem);
        let Ty::Union(u) = elem.inner().clone() else {
            return err(self.file, span, "`Promise.allSettled` answers with a union");
        };
        let info = self.a.unions[u as usize].clone();
        // Both members are shapes this compiler synthesised in
        // `settled_union`, so the layout each names is one of them.
        let shape_of = |m: Option<crate::mir::FieldOwner>| match m {
            Some(crate::mir::FieldOwner::Shape(i)) => i,
            _ => unreachable!("`Promise.allSettled` answers a union of two shapes"),
        };
        let (ok_shape, bad_shape) = (
            shape_of(info.member_of("fulfilled")),
            shape_of(info.member_of("rejected")),
        );
        let field = |me: &Self, shape: u32, name: &str| -> (u32, Ty, Repr) {
            let sh = &me.a.shapes[shape as usize];
            let (i, f) = sh.field(name).expect("a member field");
            (i as u32, f.ty.clone(), f.repr)
        };
        let (ok_status_i, _, _) = field(self, ok_shape, "status");
        let (ok_value_i, ok_value_ty, ok_value_r) = field(self, ok_shape, "value");
        let (bad_status_i, _, _) = field(self, bad_shape, "status");
        let (bad_reason_i, bad_reason_ty, bad_reason_r) = field(self, bad_shape, "reason");
        let ok_lit = self.intern("fulfilled");
        let bad_lit = self.intern("rejected");

        let (arv, at, ar) = self.expr_as_array(arg)?;
        let ps_ty = at.clone();
        let ps = self.materialise(arv, at, ar);
        let arr_ty = Ty::Array(Arc::new(elem.clone()));

        // The wait, which is a registration on every input rather than a
        // nested pump: the loop keeps running everything else while this is
        // outstanding, which is what `Promise.all` already does and what node
        // does. It fulfils with nothing; the array is built below.
        let gp_ty = Ty::Promise(Arc::new(Ty::Void));
        self.used_rt.insert("ts_group_settled");
        let gp_rv = self.rt_call("ts_group_settled", vec![ps.clone()], gp_ty.clone(), Repr::F64);
        let gp = self.materialise(gp_rv, gp_ty.clone(), Repr::F64);

        // And the value, in a coroutine written for this call. Its only
        // `await` is of the wait above, so parking, resuming and turning a
        // throw into a rejection are the machinery `await` already has; this
        // is `then`'s shape with the loop in place of a callback.
        let frame_idx = self.frames.len() as u32;
        self.frames.push(vec![
            FrameSlot { ll: "ptr", ty: gp_ty.clone(), cell: false, env: None },
            FrameSlot { ll: "ptr", ty: ps_ty.clone(), cell: false, env: None },
        ]);
        let name = format!("ts.settled.{frame_idx}");
        let saved = self.swap_out();
        let built = self.settled_body(
            &name,
            frame_idx,
            &gp_ty,
            &ps_ty,
            &arr_ty,
            &elem,
            SettledShapes {
                ok_shape,
                bad_shape,
                ok_status_i,
                ok_value_i,
                ok_value_ty,
                ok_value_r,
                bad_status_i,
                bad_reason_i,
                bad_reason_ty,
                bad_reason_r,
                ok_lit,
                bad_lit,
            },
        );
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
            return err(self.file, span, "the reaction frame needs a local");
        };
        self.emit(StmtKind::Assign(
            Place::Field { base: fr_l, index: 0, owner: FieldOwner::Frame(frame_idx) },
            RValue::Use(gp.clone()),
        ));
        self.emit(StmtKind::Assign(
            Place::Field { base: fr_l, index: 1, owner: FieldOwner::Frame(frame_idx) },
            RValue::Use(ps),
        ));
        self.used_rt.insert("ts_spawn_reaction");
        let call = self.rt_call(
            "ts_spawn_reaction",
            vec![
                Operand::Const(Const::FnRef(format!("{name}.body"))),
                fr,
                Operand::Const(Const::FnRef(format!("ts.drop.Frame.{frame_idx}"))),
                Operand::Const(Const::ValueOps(arr_ty)),
                gp,
            ],
            ty.clone(),
            repr,
        );
        Ok((call, ty.clone(), repr))
    }

    /// The body of an `allSettled`: await the wait, then read every input and
    /// build the object its outcome is.
    ///
    /// Hand-built rather than compiled from a source function, because there is
    /// no source for it. Everything after this is the ordinary coroutine
    /// pipeline, so `coro::split` turns the `await` into a state machine and
    /// `rc` places the releases, which is the same deal `reaction_body` takes.
    fn settled_body(
        &mut self,
        name: &str,
        frame: u32,
        gp_ty: &Ty,
        ps_ty: &Ty,
        arr_ty: &Ty,
        elem: &Ty,
        sh: SettledShapes,
    ) -> R<Body> {
        let SettledShapes {
            ok_shape,
            bad_shape,
            ok_status_i,
            ok_value_i,
            ok_value_ty,
            ok_value_r,
            bad_status_i,
            bad_reason_i,
            bad_reason_ty,
            bad_reason_r,
            ok_lit,
            bad_lit,
        } = sh;
        let param_lls = vec!["ptr", "ptr"];
        self.body = Body::new(format!("{name}.body"), (arr_ty.clone(), Repr::F64));
        self.body.is_async = true;
        self.body.coroutine = Some(Coroutine { frame, param_lls, state_slot: None });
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

        let gp = self.body.new_local(gp_ty.clone(), Repr::F64, Some("wait".into()));
        self.emit(StmtKind::Assign(
            Place::Local(gp),
            RValue::Load(Place::Field { base: fr, index: 0, owner: FieldOwner::Frame(frame) }),
        ));
        let ps_l = self.body.new_local(ps_ty.clone(), Repr::F64, Some("inputs".into()));
        self.emit(StmtKind::Assign(
            Place::Local(ps_l),
            RValue::Load(Place::Field { base: fr, index: 1, owner: FieldOwner::Frame(frame) }),
        ));

        // The wait never rejects, so there is no handler here and the
        // catch-all every coroutine carries is the unwind target.
        let bits0 = self.body.new_temp(Ty::Num, Repr::Int);
        let after = self.fresh();
        let unwind = self.unwind_target();
        self.terminate(Term::Await {
            promise: Operand::Copy(Place::Local(gp)),
            dest: Some(Place::Local(bits0)),
            ret: after,
            unwind,
        });
        self.start(after);
        let ps = Operand::Copy(Place::Local(ps_l));
        let elem = elem.clone();

        // The output is as long as the input and its payload starts zeroed, so
        // the store into each slot releases nothing.
        let n = self.into_temp(RValue::Len(ps), Ty::Num, Repr::Int);
        let arr_ty = Ty::Array(Arc::new(elem.clone()));
        // `ts_array_new` takes the element size first, not a capacity. Every
        // element here is a pointer to a member layout.
        let out_rv = self.rt_call(
            "ts_array_new",
            vec![
                Operand::Const(Const::Int(elem.layout(Repr::F64, self.a.target).0 as i64)),
                n.clone(),
                Operand::Const(Const::AnyOps(elem.clone())),
            ],
            arr_ty.clone(),
            Repr::F64,
        );
        let out = self.materialise(out_rv, arr_ty, Repr::F64);
        let Some(out_l) = out.local() else {
            unreachable!("the result array of an allSettled is a local by construction")
        };

        let i = self.body.new_local(Ty::Num, Repr::Int, Some("i".into()));
        self.emit(StmtKind::Assign(
            Place::Local(i),
            RValue::Use(Operand::Const(Const::Int(0))),
        ));
        // One local for the object either arm builds, so the two paths join
        // without needing a phi the MIR does not have.
        let obj = self.body.new_local(elem, Repr::F64, Some("settled".into()));

        let head = self.fresh();
        let body_b = self.fresh();
        let ok_b = self.fresh();
        let bad_b = self.fresh();
        let store_b = self.fresh();
        let end = self.fresh();
        self.terminate(Term::Goto(head));

        self.start(head);
        let more_o = self.into_temp(
            RValue::Binary(
                BinOp::Lt,
                Operand::Copy(Place::Local(i)),
                n,
            ),
            Ty::Bool,
            Repr::Int,
        );
        self.terminate(Term::If { cond: more_o, then: body_b, else_: end });

        self.start(body_b);
        let p = self.into_temp(
            RValue::Load(Place::Index {
                base: ps_l,
                index: Box::new(Operand::Copy(Place::Local(i))),
            }),
            Ty::Promise(Arc::new(ok_value_ty.clone())),
            Repr::F64,
        );
        let state = self.into_temp(
            self.rt_call_args("ts_promise_await_settled", vec![p.clone()]),
            Ty::Num,
            Repr::Int,
        );
        self.used_rt.insert("ts_promise_await_settled");
        let settled_o = self.into_temp(
            RValue::Binary(
                BinOp::Eq,
                state,
                Operand::Const(Const::Int(1)),
            ),
            Ty::Bool,
            Repr::Int,
        );
        self.terminate(Term::If { cond: settled_o, then: ok_b, else_: bad_b });

        // Fulfilled: the value arrives as raw bits with a reference already
        // taken, exactly as an `await` of the same promise would hand it over.
        self.start(ok_b);
        let bits = self.into_temp(
            self.rt_call_args("ts_promise_take_value", vec![p.clone()]),
            Ty::Num,
            Repr::Int,
        );
        self.used_rt.insert("ts_promise_take_value");
        let raw = self.unpack_promise_value(
            p.clone(),
            bits,
            &ok_value_ty,
            Repr::F64,
        )?;
        let (vrv, _, _) = self.convert(
            RValue::Use(raw),
            ok_value_ty.clone(),
            Repr::F64,
            &ok_value_ty,
            ok_value_r,
        );
        let v = self.materialise(vrv, ok_value_ty.clone(), ok_value_r);
        let mut ok_fields: Vec<(u32, Operand)> =
            vec![(ok_status_i, Operand::Const(Const::Str(ok_lit))), (ok_value_i, v)];
        ok_fields.sort_by_key(|(i, _)| *i);
        let built = RValue::Object {
            shape: ok_shape,
            fields: ok_fields.into_iter().map(|(_, o)| o).collect(),
            present: crate::mir::Presence::all(),
            spread: Vec::new(), on_stack: false
        };
        let made = self.into_temp(built, Ty::Shape(ok_shape), Repr::F64);
        self.emit(StmtKind::Assign(
            Place::Local(obj),
            RValue::Use(made),
        ));
        self.terminate(Term::Goto(store_b));

        // Rejected: the error likewise, and it is an object rather than a
        // throw, which is what separates this from `Promise.all`.
        self.start(bad_b);
        // Read as an `unknown` and checked into what the outcome holds, as
        // `Promise.any`'s reasons are.
        let raw = self.into_temp(
            self.rt_call_args("ts_promise_take_reason", vec![p]),
            Ty::Unknown,
            Repr::F64,
        );
        self.used_rt.insert("ts_promise_take_reason");
        let (rv, et, er) = self.convert(RValue::Use(raw), Ty::Unknown, Repr::F64, &bad_reason_ty, bad_reason_r);
        let e = self.materialise(rv, et, er);
        let mut bad_fields: Vec<(u32, Operand)> = vec![
            (bad_status_i, Operand::Const(Const::Str(bad_lit))),
            (bad_reason_i, e),
        ];
        bad_fields.sort_by_key(|(i, _)| *i);
        let built = RValue::Object {
            shape: bad_shape,
            fields: bad_fields.into_iter().map(|(_, o)| o).collect(),
            present: crate::mir::Presence::all(),
            spread: Vec::new(), on_stack: false
        };
        let made = self.into_temp(built, Ty::Shape(bad_shape), Repr::F64);
        self.emit(StmtKind::Assign(
            Place::Local(obj),
            RValue::Use(made),
        ));
        self.terminate(Term::Goto(store_b));

        self.start(store_b);
        self.emit(StmtKind::Assign(
            Place::Index {
                base: out_l,
                index: Box::new(Operand::Copy(Place::Local(i))),
            },
            RValue::Use(Operand::Copy(Place::Local(obj))),
        ));
        self.emit(StmtKind::Assign(
            Place::Local(i),
            RValue::Binary(
                BinOp::Add,
                Operand::Copy(Place::Local(i)),
                Operand::Const(Const::Int(1)),
            ),
        ));
        self.terminate(Term::Goto(head));

        self.start(end);
        self.terminate(Term::Return(Some(out)));
        Ok(std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int))))
    }

    fn unpack_unknown_value(&mut self, rv: RValue, got: Ty, repr: Repr, want: &Ty, want_repr: Repr) -> Operand {
        let (rv, got, repr) = if let Ty::Array(_) | Ty::Dict(_) = want.inner()
            && !want.is_opt()
        {
            let held = self.materialise(rv, got, repr);
            let slots = match want.inner() {
                Ty::Array(_) => Ty::Array(Arc::new(Ty::Unknown)),
                _ => Ty::Dict(Arc::new(Ty::Unknown)),
            };
            let RValue::SumGet { value, slot, .. } = self.sum_get(&Ty::Unknown, &slots, held) else {
                unreachable!("`sum_get` answers a `SumGet`");
            };
            let read = RValue::SumGet { value, ty: want.inner().clone(), slot };
            self.convert(read, want.inner().clone(), Repr::F64, want, want_repr)
        } else {
            self.convert(rv, got, repr, want, want_repr)
        };
        self.materialise(rv, got, repr)
    }

    fn into_unknown_promise(&mut self, value: Operand, ty: Ty, repr: Repr, span: Span) -> R<Operand> {
        let promise = Ty::Promise(Arc::new(Ty::Unknown));
        let rv = if matches!(ty.inner(), Ty::Promise(_)) {
            if ty.is_opt() {
                let out = self.temp(promise.clone(), Repr::F64);
                let gone = self.is_undefined(value.clone(), &ty);
                let (yes, no, join) = (self.fresh(), self.fresh(), self.fresh());
                self.terminate(Term::If { cond: gone, then: yes, else_: no });
                self.start(yes);
                let made = self.resolved_promise(
                    Operand::Const(Const::Undef),
                    Ty::Undef,
                    Repr::F64,
                    promise.clone(),
                    Repr::F64,
                );
                self.emit(StmtKind::Assign(Place::Local(out), made));
                self.terminate(Term::Goto(join));
                self.start(no);
                let present = ty.inner().clone();
                let (conv, _, _) = self.convert(RValue::Use(value), present, repr, &promise, Repr::F64);
                self.emit(StmtKind::Assign(Place::Local(out), conv));
                self.terminate(Term::Goto(join));
                self.start(join);
                RValue::Use(Operand::Copy(Place::Local(out)))
            } else {
                self.convert(RValue::Use(value), ty, repr, &promise, Repr::F64).0
            }
        } else if self.a.tagged_members(ty.inner()).is_some_and(|ms| ms.iter().any(|m| matches!(m, Ty::Promise(_)))) {
            self.dispatch_members(value, &ty, promise.clone(), Repr::F64, span, |b, v, member| {
                Ok(if matches!(member, Ty::Promise(_)) {
                    b.convert(RValue::Use(v), member, Repr::F64, &promise, Repr::F64)
                } else {
                    (b.resolved_promise(v, member, Repr::F64, promise.clone(), Repr::F64), promise.clone(), Repr::F64)
                })
            })?.0
        } else {
            self.resolved_promise(value, ty, repr, promise.clone(), Repr::F64)
        };
        Ok(self.materialise(rv, promise, Repr::F64))
    }

    fn promise_shape_inputs(&mut self, source: Operand, shape: u32, keys: &[String], span: Span) -> R<Operand> {
        let promise = Ty::Promise(Arc::new(Ty::Unknown));
        let array = Ty::Array(Arc::new(promise.clone()));
        let output = self.into_temp(
            RValue::Array { elem: promise.clone(), elem_repr: Repr::F64, items: Vec::new(), on_stack: false },
            array,
            Repr::F64,
        );
        let Some(base) = source.local() else {
            return err(self.file, span, "keyed promise input needs a local object");
        };
        let sh = self.a.shapes[shape as usize].clone();
        for key in keys {
            let Some((index, field)) = sh.field(key) else { continue };
            let loaded = self.into_temp(
                RValue::Load(Place::Field { base, index: index as u32, owner: FieldOwner::Shape(shape) }),
                field.ty.clone(),
                field.repr,
            );
            let p = self.into_unknown_promise(loaded, field.ty.clone(), field.repr, span)?;
            self.push_array(&output, p, &promise, Repr::F64);
        }
        Ok(output)
    }

    fn promise_dict_inputs(&mut self, source: Operand, keys: &Operand, val_ty: &Ty, span: Span) -> R<Operand> {
        let promise = Ty::Promise(Arc::new(Ty::Unknown));
        let array = Ty::Array(Arc::new(promise.clone()));
        let output = self.into_temp(
            RValue::Array { elem: promise.clone(), elem_repr: Repr::F64, items: Vec::new(), on_stack: false },
            array,
            Repr::F64,
        );
        let Some(keys_l) = keys.local() else {
            return err(self.file, span, "keyed promise keys need a local array");
        };
        let n = self.into_temp(RValue::Len(keys.clone()), Ty::Num, Repr::Int);
        let i = self.body.new_local(Ty::Num, Repr::Int, Some("i".into()));
        self.emit(StmtKind::Assign(Place::Local(i), RValue::Use(Operand::Const(Const::Int(0)))));
        let (head, body_b, end) = (self.fresh(), self.fresh(), self.fresh());
        self.terminate(Term::Goto(head));
        self.start(head);
        let more = self.into_temp(
            RValue::Binary(BinOp::Lt, Operand::Copy(Place::Local(i)), n),
            Ty::Bool,
            Repr::Int,
        );
        self.terminate(Term::If { cond: more, then: body_b, else_: end });
        self.start(body_b);
        let k = self.into_temp(
            RValue::Load(Place::Index { base: keys_l, index: Box::new(Operand::Copy(Place::Local(i))) }),
            Ty::Str,
            Repr::F64,
        );
        let read_ty = val_ty.clone().opt();
        let raw = self.dict_get(source, k, val_ty, read_ty.clone(), Repr::F64);
        let val = self.materialise(raw, read_ty.clone(), Repr::F64);
        let p = self.into_unknown_promise(val, read_ty, Repr::F64, span)?;
        self.push_array(&output, p, &promise, Repr::F64);
        self.emit(StmtKind::Assign(
            Place::Local(i),
            RValue::Binary(BinOp::Add, Operand::Copy(Place::Local(i)), Operand::Const(Const::Int(1))),
        ));
        self.terminate(Term::Goto(head));
        self.start(end);
        Ok(output)
    }

    fn promise_all_keyed_finish(&mut self, name: &str, out_shape: u32, keys: &[String]) -> R<Body> {
        let result = Ty::Shape(out_shape);
        let array = Ty::Array(Arc::new(Ty::Unknown));
        self.body = Body::new(name.into(), (result.clone(), Repr::F64));
        let input = self.body.new_local(array.clone(), Repr::F64, None);
        self.body.params.push(input);
        let entry = self.fresh();
        self.start_entry(entry);
        let source = Operand::Copy(Place::Local(input));
        let sh = self.a.shapes[out_shape as usize].clone();
        let mut fields: Vec<(usize, Operand)> = Vec::with_capacity(keys.len());
        for (pos, key) in keys.iter().enumerate() {
            let Some((field_idx, field)) = sh.field(key) else { continue };
            let (rv, got, repr) = self.element_of(source.clone(), &array, pos, self.span)?;
            let val = self.unpack_unknown_value(rv, got, repr, &field.ty, field.repr);
            fields.push((field_idx, val));
        }
        fields.sort_by_key(|(idx, _)| *idx);
        let value = self.into_temp(
            RValue::Object {
                shape: out_shape,
                fields: fields.into_iter().map(|(_, o)| o).collect(),
                present: crate::mir::Presence::all(),
                spread: Vec::new(),
                on_stack: false,
            },
            result,
            Repr::F64,
        );
        self.terminate(Term::Return(Some(value)));
        Ok(std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int))))
    }

    fn all_keyed_dict_body(
        &mut self,
        name: &str,
        frame: u32,
        all_ty: &Ty,
        keys_ty: &Ty,
        out_val: &Ty,
        dict_ty: &Ty,
    ) -> R<Body> {
        let param_lls = vec!["ptr", "ptr"];
        self.body = Body::new(format!("{name}.body"), (dict_ty.clone(), Repr::F64));
        self.body.is_async = true;
        self.body.coroutine = Some(Coroutine { frame, param_lls, state_slot: None });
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

        let all_p = self.body.new_local(all_ty.clone(), Repr::F64, Some("wait".into()));
        self.emit(StmtKind::Assign(
            Place::Local(all_p),
            RValue::Load(Place::Field { base: fr, index: 0, owner: FieldOwner::Frame(frame) }),
        ));
        let keys_l = self.body.new_local(keys_ty.clone(), Repr::F64, Some("keys".into()));
        self.emit(StmtKind::Assign(
            Place::Local(keys_l),
            RValue::Load(Place::Field { base: fr, index: 1, owner: FieldOwner::Frame(frame) }),
        ));

        let bits = self.body.new_temp(Ty::Num, Repr::Int);
        let after = self.fresh();
        let unwind = self.unwind_target();
        self.terminate(Term::Await {
            promise: Operand::Copy(Place::Local(all_p)),
            dest: Some(Place::Local(bits)),
            ret: after,
            unwind,
        });
        self.start(after);

        let vals_ty = Ty::Array(Arc::new(Ty::Unknown));
        let vals = self.unpack_promise_value(
            Operand::Copy(Place::Local(all_p)),
            Operand::Copy(Place::Local(bits)),
            &vals_ty,
            Repr::F64,
        )?;
        let Some(vals_l) = vals.local() else {
            return err(self.file, Span::default(), "`Promise.allKeyed` values need a local");
        };
        let out_rv = self.dict_new(out_val, dict_ty.clone());
        let out = self.materialise(out_rv, dict_ty.clone(), Repr::F64);
        let n = self.into_temp(RValue::Len(Operand::Copy(Place::Local(keys_l))), Ty::Num, Repr::Int);
        let i = self.body.new_local(Ty::Num, Repr::Int, Some("i".into()));
        self.emit(StmtKind::Assign(Place::Local(i), RValue::Use(Operand::Const(Const::Int(0)))));
        let (head, body_b, end) = (self.fresh(), self.fresh(), self.fresh());
        self.terminate(Term::Goto(head));
        self.start(head);
        let more = self.into_temp(
            RValue::Binary(BinOp::Lt, Operand::Copy(Place::Local(i)), n),
            Ty::Bool,
            Repr::Int,
        );
        self.terminate(Term::If { cond: more, then: body_b, else_: end });
        self.start(body_b);
        let k = self.into_temp(
            RValue::Load(Place::Index { base: keys_l, index: Box::new(Operand::Copy(Place::Local(i))) }),
            Ty::Str,
            Repr::F64,
        );
        let raw = self.into_temp(
            RValue::Load(Place::Index { base: vals_l, index: Box::new(Operand::Copy(Place::Local(i))) }),
            Ty::Unknown,
            Repr::F64,
        );
        let v = self.unpack_unknown_value(RValue::Use(raw), Ty::Unknown, Repr::F64, out_val, Repr::F64);
        self.dict_set_at(out.clone(), k, v, out_val);
        self.emit(StmtKind::Assign(
            Place::Local(i),
            RValue::Binary(BinOp::Add, Operand::Copy(Place::Local(i)), Operand::Const(Const::Int(1))),
        ));
        self.terminate(Term::Goto(head));
        self.start(end);
        self.terminate(Term::Return(Some(out)));
        Ok(std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int))))
    }

    fn promise_all_keyed(
        &mut self,
        arg: &'a Expression<'a>,
        ty: &Ty,
        repr: Repr,
        span: Span,
    ) -> R<(RValue, Ty, Repr)> {
        let (rv, at, ar) = self.expr(arg)?;
        let src = self.materialise(rv, at.clone(), ar);
        let Ty::Promise(inner) = ty.inner() else {
            return err(self.file, span, "`Promise.allKeyed` answers with a promise");
        };
        match (at.inner().clone(), inner.inner().clone()) {
            (Ty::Shape(in_shape), Ty::Shape(out_shape)) => {
                let keys = self.a.shapes[in_shape as usize].keys.clone();
                let arr = self.promise_shape_inputs(src, in_shape, &keys, span)?;
                let name = format!("ts.all_keyed.finish.{}", self.extra.len());
                let saved = self.swap_out();
                let built = self.promise_all_keyed_finish(&name, out_shape, &keys);
                self.swap_in(saved);
                self.extra.push(built?);
                let store_name = format!("ts.all.store.{}", self.extra.len());
                let saved = self.swap_out();
                let store_body = self.promise_all_store(&store_name, &Ty::Unknown);
                self.swap_in(saved);
                self.extra.push(store_body?);
                let call = self.rt_call(
                    "ts_promise_all",
                    vec![
                        arr,
                        Operand::Const(Const::ElemOps(Ty::Unknown)),
                        Operand::Const(Const::FnRef(store_name)),
                        Operand::Const(Const::ValueOps((**inner).clone())),
                        Operand::Const(Const::FnRef(name)),
                    ],
                    ty.clone(),
                    repr,
                );
                Ok((call, ty.clone(), repr))
            }
            (Ty::Dict(in_val), Ty::Dict(out_val)) => {
                let keys_ty = Ty::Array(Arc::new(Ty::Str));
                let keys_rv = self.rt_call("ts_record_keys", vec![src.clone()], keys_ty.clone(), Repr::F64);
                let keys = self.materialise(keys_rv, keys_ty.clone(), Repr::F64);
                let arr = self.promise_dict_inputs(src, &keys, &in_val, span)?;
                let vals_ty = Ty::Array(Arc::new(Ty::Unknown));
                let all_ty = Ty::Promise(Arc::new(vals_ty.clone()));
                let store_name = format!("ts.all.store.{}", self.extra.len());
                let saved = self.swap_out();
                let store_body = self.promise_all_store(&store_name, &Ty::Unknown);
                self.swap_in(saved);
                self.extra.push(store_body?);
                let all_rv = self.rt_call(
                    "ts_promise_all",
                    vec![
                        arr,
                        Operand::Const(Const::ElemOps(Ty::Unknown)),
                        Operand::Const(Const::FnRef(store_name)),
                        Operand::Const(Const::ValueOps(vals_ty)),
                        Operand::Const(Const::Undef),
                    ],
                    all_ty.clone(),
                    Repr::F64,
                );
                let all_p = self.materialise(all_rv, all_ty.clone(), Repr::F64);
                let frame_idx = self.frames.len() as u32;
                self.frames.push(vec![
                    FrameSlot { ll: "ptr", ty: all_ty.clone(), cell: false, env: None },
                    FrameSlot { ll: "ptr", ty: keys_ty.clone(), cell: false, env: None },
                ]);
                let name = format!("ts.all_keyed_dict.{frame_idx}");
                let dict_ty = (**inner).clone();
                let saved = self.swap_out();
                let built = self.all_keyed_dict_body(&name, frame_idx, &all_ty, &keys_ty, &out_val, &dict_ty);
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
                    return err(self.file, span, "the reaction frame needs a local");
                };
                self.emit(StmtKind::Assign(
                    Place::Field { base: fr_l, index: 0, owner: FieldOwner::Frame(frame_idx) },
                    RValue::Use(all_p.clone()),
                ));
                self.emit(StmtKind::Assign(
                    Place::Field { base: fr_l, index: 1, owner: FieldOwner::Frame(frame_idx) },
                    RValue::Use(keys),
                ));
                self.used_rt.insert("ts_spawn_reaction");
                let call = self.rt_call(
                    "ts_spawn_reaction",
                    vec![
                        Operand::Const(Const::FnRef(format!("{name}.body"))),
                        fr,
                        Operand::Const(Const::FnRef(format!("ts.drop.Frame.{frame_idx}"))),
                        Operand::Const(Const::ValueOps(dict_ty)),
                        all_p,
                    ],
                    ty.clone(),
                    repr,
                );
                Ok((call, ty.clone(), repr))
            }
            _ => err(self.file, span, "`Promise.allKeyed` takes an object"),
        }
    }

    fn settled_shapes_of(&mut self, elem: &Ty, span: Span) -> R<SettledShapes> {
        let Ty::Union(u) = elem.inner().clone() else {
            return err(self.file, span, "`Promise.allSettledKeyed` answers with a union");
        };
        let info = self.a.unions[u as usize].clone();
        let shape_of = |m: Option<crate::mir::FieldOwner>| match m {
            Some(crate::mir::FieldOwner::Shape(i)) => i,
            _ => unreachable!("settled outcome answers a union of two shapes"),
        };
        let (ok_shape, bad_shape) = (
            shape_of(info.member_of("fulfilled")),
            shape_of(info.member_of("rejected")),
        );
        let field = |me: &Self, shape: u32, name: &str| -> (u32, Ty, Repr) {
            let sh = &me.a.shapes[shape as usize];
            let (i, f) = sh.field(name).expect("a member field");
            (i as u32, f.ty.clone(), f.repr)
        };
        let (ok_status_i, _, _) = field(self, ok_shape, "status");
        let (ok_value_i, ok_value_ty, ok_value_r) = field(self, ok_shape, "value");
        let (bad_status_i, _, _) = field(self, bad_shape, "status");
        let (bad_reason_i, bad_reason_ty, bad_reason_r) = field(self, bad_shape, "reason");
        let ok_lit = self.intern("fulfilled");
        let bad_lit = self.intern("rejected");
        Ok(SettledShapes {
            ok_shape,
            bad_shape,
            ok_status_i,
            ok_value_i,
            ok_value_ty,
            ok_value_r,
            bad_status_i,
            bad_reason_i,
            bad_reason_ty,
            bad_reason_r,
            ok_lit,
            bad_lit,
        })
    }

    /// Emit the fulfilled/rejected outcome object for a single settled `Promise<Unknown>`.
    fn emit_settled_unknown_outcome(
        &mut self,
        p: Operand,
        elem: &Ty,
        sh: &SettledShapes,
    ) -> R<Operand> {
        let obj = self.body.new_local(elem.clone(), Repr::F64, Some("settled".into()));
        let state = self.into_temp(
            self.rt_call_args("ts_promise_await_settled", vec![p.clone()]),
            Ty::Num,
            Repr::Int,
        );
        self.used_rt.insert("ts_promise_await_settled");
        let fulfilled = self.into_temp(
            RValue::Binary(BinOp::Eq, state, Operand::Const(Const::Int(1))),
            Ty::Bool,
            Repr::Int,
        );
        let (ok_b, bad_b, join) = (self.fresh(), self.fresh(), self.fresh());
        self.terminate(Term::If { cond: fulfilled, then: ok_b, else_: bad_b });

        self.start(ok_b);
        let bits = self.into_temp(
            self.rt_call_args("ts_promise_take_value", vec![p.clone()]),
            Ty::Num,
            Repr::Int,
        );
        self.used_rt.insert("ts_promise_take_value");
        let raw = self.unpack_promise_value(p.clone(), bits, &Ty::Unknown, Repr::F64)?;
        let v = self.unpack_unknown_value(
            RValue::Use(raw),
            Ty::Unknown,
            Repr::F64,
            &sh.ok_value_ty,
            sh.ok_value_r,
        );
        let mut ok_fields: Vec<(u32, Operand)> = vec![
            (sh.ok_status_i, Operand::Const(Const::Str(sh.ok_lit))),
            (sh.ok_value_i, v),
        ];
        ok_fields.sort_by_key(|(i, _)| *i);
        let built = RValue::Object {
            shape: sh.ok_shape,
            fields: ok_fields.into_iter().map(|(_, o)| o).collect(),
            present: crate::mir::Presence::all(),
            spread: Vec::new(),
            on_stack: false,
        };
        let made = self.into_temp(built, Ty::Shape(sh.ok_shape), Repr::F64);
        self.emit(StmtKind::Assign(Place::Local(obj), RValue::Use(made)));
        self.terminate(Term::Goto(join));

        self.start(bad_b);
        let raw = self.into_temp(
            self.rt_call_args("ts_promise_take_reason", vec![p]),
            Ty::Unknown,
            Repr::F64,
        );
        self.used_rt.insert("ts_promise_take_reason");
        let (rv, et, er) = self.convert(
            RValue::Use(raw),
            Ty::Unknown,
            Repr::F64,
            &sh.bad_reason_ty,
            sh.bad_reason_r,
        );
        let e = self.materialise(rv, et, er);
        let mut bad_fields: Vec<(u32, Operand)> = vec![
            (sh.bad_status_i, Operand::Const(Const::Str(sh.bad_lit))),
            (sh.bad_reason_i, e),
        ];
        bad_fields.sort_by_key(|(i, _)| *i);
        let built = RValue::Object {
            shape: sh.bad_shape,
            fields: bad_fields.into_iter().map(|(_, o)| o).collect(),
            present: crate::mir::Presence::all(),
            spread: Vec::new(),
            on_stack: false,
        };
        let made = self.into_temp(built, Ty::Shape(sh.bad_shape), Repr::F64);
        self.emit(StmtKind::Assign(Place::Local(obj), RValue::Use(made)));
        self.terminate(Term::Goto(join));

        self.start(join);
        Ok(Operand::Copy(Place::Local(obj)))
    }

    fn settled_keyed_shape_body(
        &mut self,
        name: &str,
        frame: u32,
        gp_ty: &Ty,
        ps_ty: &Ty,
        out_shape: u32,
        keys: &[String],
        outcomes: &[(usize, Ty, SettledShapes)],
    ) -> R<Body> {
        let result = Ty::Shape(out_shape);
        let param_lls = vec!["ptr", "ptr"];
        self.body = Body::new(format!("{name}.body"), (result.clone(), Repr::F64));
        self.body.is_async = true;
        self.body.coroutine = Some(Coroutine { frame, param_lls, state_slot: None });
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

        let gp = self.body.new_local(gp_ty.clone(), Repr::F64, Some("wait".into()));
        self.emit(StmtKind::Assign(
            Place::Local(gp),
            RValue::Load(Place::Field { base: fr, index: 0, owner: FieldOwner::Frame(frame) }),
        ));
        let ps_l = self.body.new_local(ps_ty.clone(), Repr::F64, Some("inputs".into()));
        self.emit(StmtKind::Assign(
            Place::Local(ps_l),
            RValue::Load(Place::Field { base: fr, index: 1, owner: FieldOwner::Frame(frame) }),
        ));

        let bits0 = self.body.new_temp(Ty::Num, Repr::Int);
        let after = self.fresh();
        let unwind = self.unwind_target();
        self.terminate(Term::Await {
            promise: Operand::Copy(Place::Local(gp)),
            dest: Some(Place::Local(bits0)),
            ret: after,
            unwind,
        });
        self.start(after);

        let p_ty = Ty::Promise(Arc::new(Ty::Unknown));
        let mut fields: Vec<(usize, Operand)> = Vec::with_capacity(keys.len());
        for (pos, (field_idx, elem, sh)) in outcomes.iter().enumerate() {
            let p = self.into_temp(
                RValue::Load(Place::Index {
                    base: ps_l,
                    index: Box::new(Operand::Const(Const::Int(pos as i64))),
                }),
                p_ty.clone(),
                Repr::F64,
            );
            let outcome = self.emit_settled_unknown_outcome(p, elem, sh)?;
            fields.push((*field_idx, outcome));
        }
        fields.sort_by_key(|(idx, _)| *idx);
        let out = self.into_temp(
            RValue::Object {
                shape: out_shape,
                fields: fields.into_iter().map(|(_, o)| o).collect(),
                present: crate::mir::Presence::all(),
                spread: Vec::new(),
                on_stack: false,
            },
            result,
            Repr::F64,
        );
        self.terminate(Term::Return(Some(out)));
        Ok(std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int))))
    }

    fn settled_keyed_dict_body(
        &mut self,
        name: &str,
        frame: u32,
        gp_ty: &Ty,
        ps_ty: &Ty,
        keys_ty: &Ty,
        dict_ty: &Ty,
        elem: &Ty,
        sh: &SettledShapes,
    ) -> R<Body> {
        let param_lls = vec!["ptr", "ptr"];
        self.body = Body::new(format!("{name}.body"), (dict_ty.clone(), Repr::F64));
        self.body.is_async = true;
        self.body.coroutine = Some(Coroutine { frame, param_lls, state_slot: None });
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

        let gp = self.body.new_local(gp_ty.clone(), Repr::F64, Some("wait".into()));
        self.emit(StmtKind::Assign(
            Place::Local(gp),
            RValue::Load(Place::Field { base: fr, index: 0, owner: FieldOwner::Frame(frame) }),
        ));
        let ps_l = self.body.new_local(ps_ty.clone(), Repr::F64, Some("inputs".into()));
        self.emit(StmtKind::Assign(
            Place::Local(ps_l),
            RValue::Load(Place::Field { base: fr, index: 1, owner: FieldOwner::Frame(frame) }),
        ));
        let keys_l = self.body.new_local(keys_ty.clone(), Repr::F64, Some("keys".into()));
        self.emit(StmtKind::Assign(
            Place::Local(keys_l),
            RValue::Load(Place::Field { base: fr, index: 2, owner: FieldOwner::Frame(frame) }),
        ));

        let bits0 = self.body.new_temp(Ty::Num, Repr::Int);
        let after = self.fresh();
        let unwind = self.unwind_target();
        self.terminate(Term::Await {
            promise: Operand::Copy(Place::Local(gp)),
            dest: Some(Place::Local(bits0)),
            ret: after,
            unwind,
        });
        self.start(after);

        let out_rv = self.dict_new(elem, dict_ty.clone());
        let out = self.materialise(out_rv, dict_ty.clone(), Repr::F64);
        let n = self.into_temp(RValue::Len(Operand::Copy(Place::Local(keys_l))), Ty::Num, Repr::Int);
        let i = self.body.new_local(Ty::Num, Repr::Int, Some("i".into()));
        self.emit(StmtKind::Assign(Place::Local(i), RValue::Use(Operand::Const(Const::Int(0)))));
        let (head, body_b, end) = (self.fresh(), self.fresh(), self.fresh());
        self.terminate(Term::Goto(head));
        self.start(head);
        let more = self.into_temp(
            RValue::Binary(BinOp::Lt, Operand::Copy(Place::Local(i)), n),
            Ty::Bool,
            Repr::Int,
        );
        self.terminate(Term::If { cond: more, then: body_b, else_: end });
        self.start(body_b);
        let k = self.into_temp(
            RValue::Load(Place::Index { base: keys_l, index: Box::new(Operand::Copy(Place::Local(i))) }),
            Ty::Str,
            Repr::F64,
        );
        let p = self.into_temp(
            RValue::Load(Place::Index { base: ps_l, index: Box::new(Operand::Copy(Place::Local(i))) }),
            Ty::Promise(Arc::new(Ty::Unknown)),
            Repr::F64,
        );
        let outcome = self.emit_settled_unknown_outcome(p, elem, sh)?;
        self.dict_set_at(out.clone(), k, outcome, elem);
        self.emit(StmtKind::Assign(
            Place::Local(i),
            RValue::Binary(BinOp::Add, Operand::Copy(Place::Local(i)), Operand::Const(Const::Int(1))),
        ));
        self.terminate(Term::Goto(head));
        self.start(end);
        self.terminate(Term::Return(Some(out)));
        Ok(std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int))))
    }

    fn promise_all_settled_keyed(
        &mut self,
        arg: &'a Expression<'a>,
        ty: &Ty,
        repr: Repr,
        span: Span,
    ) -> R<(RValue, Ty, Repr)> {
        let (rv, at, ar) = self.expr(arg)?;
        let src = self.materialise(rv, at.clone(), ar);
        let Ty::Promise(inner) = ty.inner() else {
            return err(self.file, span, "`Promise.allSettledKeyed` answers with a promise");
        };
        let ps_ty = Ty::Array(Arc::new(Ty::Promise(Arc::new(Ty::Unknown))));
        let gp_ty = Ty::Promise(Arc::new(Ty::Void));
        match (at.inner().clone(), inner.inner().clone()) {
            (Ty::Shape(in_shape), Ty::Shape(out_shape)) => {
                let keys = self.a.shapes[in_shape as usize].keys.clone();
                let out_sh = self.a.shapes[out_shape as usize].clone();
                let mut outcomes = Vec::with_capacity(keys.len());
                for key in &keys {
                    let Some((field_idx, field)) = out_sh.field(key) else { continue };
                    let sh = self.settled_shapes_of(&field.ty, span)?;
                    outcomes.push((field_idx, field.ty.clone(), sh));
                }
                let ps = self.promise_shape_inputs(src, in_shape, &keys, span)?;
                self.used_rt.insert("ts_group_settled");
                let gp_rv = self.rt_call("ts_group_settled", vec![ps.clone()], gp_ty.clone(), Repr::F64);
                let gp = self.materialise(gp_rv, gp_ty.clone(), Repr::F64);
                let frame_idx = self.frames.len() as u32;
                self.frames.push(vec![
                    FrameSlot { ll: "ptr", ty: gp_ty.clone(), cell: false, env: None },
                    FrameSlot { ll: "ptr", ty: ps_ty.clone(), cell: false, env: None },
                ]);
                let name = format!("ts.settled_keyed.{frame_idx}");
                let saved = self.swap_out();
                let built = self.settled_keyed_shape_body(&name, frame_idx, &gp_ty, &ps_ty, out_shape, &keys, &outcomes);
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
                    return err(self.file, span, "the reaction frame needs a local");
                };
                self.emit(StmtKind::Assign(
                    Place::Field { base: fr_l, index: 0, owner: FieldOwner::Frame(frame_idx) },
                    RValue::Use(gp.clone()),
                ));
                self.emit(StmtKind::Assign(
                    Place::Field { base: fr_l, index: 1, owner: FieldOwner::Frame(frame_idx) },
                    RValue::Use(ps),
                ));
                self.used_rt.insert("ts_spawn_reaction");
                let call = self.rt_call(
                    "ts_spawn_reaction",
                    vec![
                        Operand::Const(Const::FnRef(format!("{name}.body"))),
                        fr,
                        Operand::Const(Const::FnRef(format!("ts.drop.Frame.{frame_idx}"))),
                        Operand::Const(Const::ValueOps((**inner).clone())),
                        gp,
                    ],
                    ty.clone(),
                    repr,
                );
                Ok((call, ty.clone(), repr))
            }
            (Ty::Dict(in_val), Ty::Dict(out_val)) => {
                let sh = self.settled_shapes_of(&out_val, span)?;
                let keys_ty = Ty::Array(Arc::new(Ty::Str));
                let keys_rv = self.rt_call("ts_record_keys", vec![src.clone()], keys_ty.clone(), Repr::F64);
                let keys = self.materialise(keys_rv, keys_ty.clone(), Repr::F64);
                let ps = self.promise_dict_inputs(src, &keys, &in_val, span)?;
                self.used_rt.insert("ts_group_settled");
                let gp_rv = self.rt_call("ts_group_settled", vec![ps.clone()], gp_ty.clone(), Repr::F64);
                let gp = self.materialise(gp_rv, gp_ty.clone(), Repr::F64);
                let frame_idx = self.frames.len() as u32;
                self.frames.push(vec![
                    FrameSlot { ll: "ptr", ty: gp_ty.clone(), cell: false, env: None },
                    FrameSlot { ll: "ptr", ty: ps_ty.clone(), cell: false, env: None },
                    FrameSlot { ll: "ptr", ty: keys_ty.clone(), cell: false, env: None },
                ]);
                let name = format!("ts.settled_keyed_dict.{frame_idx}");
                let dict_ty = (**inner).clone();
                let saved = self.swap_out();
                let built = self.settled_keyed_dict_body(&name, frame_idx, &gp_ty, &ps_ty, &keys_ty, &dict_ty, &out_val, &sh);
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
                    return err(self.file, span, "the reaction frame needs a local");
                };
                self.emit(StmtKind::Assign(
                    Place::Field { base: fr_l, index: 0, owner: FieldOwner::Frame(frame_idx) },
                    RValue::Use(gp.clone()),
                ));
                self.emit(StmtKind::Assign(
                    Place::Field { base: fr_l, index: 1, owner: FieldOwner::Frame(frame_idx) },
                    RValue::Use(ps),
                ));
                self.emit(StmtKind::Assign(
                    Place::Field { base: fr_l, index: 2, owner: FieldOwner::Frame(frame_idx) },
                    RValue::Use(keys),
                ));
                self.used_rt.insert("ts_spawn_reaction");
                let call = self.rt_call(
                    "ts_spawn_reaction",
                    vec![
                        Operand::Const(Const::FnRef(format!("{name}.body"))),
                        fr,
                        Operand::Const(Const::FnRef(format!("ts.drop.Frame.{frame_idx}"))),
                        Operand::Const(Const::ValueOps(dict_ty)),
                        gp,
                    ],
                    ty.clone(),
                    repr,
                );
                Ok((call, ty.clone(), repr))
            }
            _ => err(self.file, span, "`Promise.allSettledKeyed` takes an object"),
        }
    }

    /// The `Promise` statics. Each is control flow rather than a call: what a
    /// combinator answers depends on how many promises it was given and what
    /// they hold, which is a shape the table cannot describe.
    pub(in crate::build) fn promise_static(
        &mut self,
        c: &'a CallExpression<'a>,
        prop: &str,
        ty: Ty,
        repr: Repr,
        span: Span,
    ) -> R<(RValue, Ty, Repr)> {
            let rv = match prop {
                "all" => {
                    let Some(e) =
                        c.arguments.first().and_then(|a| a.as_expression())
                    else {
                        return err(self.file, span, "`Promise.all` takes an array");
                    };
                    let (arv, at, ar) = self.expr_as_array(e)?;
                    let arr = self.materialise(arv, at.clone(), ar);
                    let Ty::Promise(inner) = ty.inner() else {
                        return err(self.file, span, "`Promise.all` answers with a promise");
                    };
                    // An array of values some of which are promises is made an
                    // array of promises first, a promise as itself and a value
                    // as one settled with it, as the tuple form is.
                    let arr = match at.inner() {
                        Ty::Array(el) if self.a.tagged_members(el.inner()).is_some_and(|ms| ms.iter().any(|m| matches!(m, Ty::Promise(_)))) => {
                            self.promise_array_inputs(arr, el)?
                        }
                        _ => arr,
                    };
                    let (arr, el, finish) = match (at.inner(), inner.inner()) {
                        (Ty::Tuple(source), Ty::Tuple(result)) => {
                            let arr = self.promise_tuple_inputs(arr, source)?;
                            let name = format!("ts.all.finish.{}", self.extra.len());
                            let saved = self.swap_out();
                            let built = self.promise_all_finish(&name, result);
                            self.swap_in(saved);
                            self.extra.push(built?);
                            (arr, Ty::Unknown, Operand::Const(Const::FnRef(name)))
                        }
                        (_, Ty::Array(el)) => (arr, (**el).clone(), Operand::Const(Const::Undef)),
                        _ => return err(self.file, span, "`Promise.all` answers with an array or tuple"),
                    };
                    self.runtime_array(&el, "Promise.all", span)?;
                    // A void result has no value to adapt or LLVM element to store.
                    let store = if el == Ty::Void || (el != Ty::Unknown && !self.a.value_views.read().unwrap().iter().any(|(producer, _, _)| *producer == crate::infer::ValueProducer::Promise)) {
                        Operand::Const(Const::Undef)
                    } else {
                        let name = format!("ts.all.store.{}", self.extra.len());
                        let saved = self.swap_out();
                        let built = self.promise_all_store(&name, &el);
                        self.swap_in(saved);
                        self.extra.push(built?);
                        Operand::Const(Const::FnRef(name))
                    };
                    self.rt_call("ts_promise_all", vec![arr,
                        Operand::Const(Const::ElemOps(el)), store,
                        Operand::Const(Const::ValueOps((**inner).clone())), finish], ty.clone(), repr)
                }
                "withResolvers" => {
                    // The promise and the two closures over
                    // it, packed into the object the caller
                    // destructures. Nothing here is new: this
                    // is `new Promise`'s pieces without the
                    // executor to hand them to.
                    let Ty::Shape(shape) = ty.inner().clone() else {
                        return err(
                            self.file,
                            span,
                            "`Promise.withResolvers` answers with an object",
                        );
                    };
                    let sh = self.a.shapes[shape as usize].clone();
                    let (_, pf) =
                        sh.field("promise").expect("a promise field");
                    let pty = pf.ty.clone();
                    let inner = match pty.inner() {
                        Ty::Promise(t) => (**t).clone(),
                        _ => Ty::Void,
                    };
                    let prv = self.rt_call(
                        "ts_promise_new_of",
                        vec![Operand::Const(Const::ValueOps(inner.clone()))],
                        pty.clone(),
                        Repr::F64,
                    );
                    let p = self.materialise(prv, pty, Repr::F64);
                    let resolve = self.resolve_closure(&p, &inner);
                    let reject = self.reject_closure(&p);
                    let mut fields: Vec<(usize, Operand)> = vec![
                        (sh.field("promise").expect("promise").0, p),
                        (sh.field("reject").expect("reject").0, reject),
                        (sh.field("resolve").expect("resolve").0, resolve),
                    ];
                    fields.sort_by_key(|(i, _)| *i);
                    RValue::Object {
                        shape,
                        fields: fields.into_iter().map(|(_, o)| o).collect(),
                        present: crate::mir::Presence::all(),
                        spread: Vec::new(), on_stack: false
                    }
                }
                "any" => {
                    let Some(e) =
                        c.arguments.first().and_then(|a| a.as_expression())
                    else {
                        return err(
                            self.file,
                            span,
                            "`Promise.any` takes an array",
                        );
                    };
                    return self.promise_any(e, &ty, repr, span);
                }
                "allSettled" => {
                    let Some(e) =
                        c.arguments.first().and_then(|a| a.as_expression())
                    else {
                        return err(
                            self.file,
                            span,
                            "`Promise.allSettled` takes an array",
                        );
                    };
                    return self.all_settled(e, &ty, repr, span);
                }
                "allKeyed" => {
                    let Some(e) =
                        c.arguments.first().and_then(|a| a.as_expression())
                    else {
                        return err(
                            self.file,
                            span,
                            "`Promise.allKeyed` takes an object",
                        );
                    };
                    return self.promise_all_keyed(e, &ty, repr, span);
                }
                "allSettledKeyed" => {
                    let Some(e) =
                        c.arguments.first().and_then(|a| a.as_expression())
                    else {
                        return err(
                            self.file,
                            span,
                            "`Promise.allSettledKeyed` takes an object",
                        );
                    };
                    return self.promise_all_settled_keyed(e, &ty, repr, span);
                }
                "resolve" => {
                    let held = match ty.inner() {
                        Ty::Promise(t) => (**t).clone(),
                        _ => Ty::Void,
                    };
                    match c.arguments.first().and_then(|a| a.as_expression())
                    {
                        Some(e) => {
                            let (rv, t, r) = self.expr(e)?;
                            // A value that is not a promise is made into one
                            // at the type the promise settles with, which a
                            // literal typed as one member of that union is not.
                            let (rv, t, r) = if !matches!(t.inner(), Ty::Promise(_) | Ty::Sum(_) | Ty::Unknown | Ty::Any)
                                && !matches!(held, Ty::Void | Ty::Unknown | Ty::Any)
                                && t != held
                                && matches!(held.inner(), Ty::Union(_) | Ty::Sum(_))
                            {
                                self.convert(rv, t, r, &held, Repr::F64)
                            } else {
                                (rv, t, r)
                            };
                            let o = self.materialise(rv, t.clone(), r);
                            self.resolve_adopting(o, t, r, ty.clone(), repr, span)?
                        }
                        None => self.rt_call(
                            "ts_promise_resolved",
                            vec![
                                Operand::Const(Const::Int(0)),
                                Operand::Const(Const::ValueOps(held)),
                            ],
                            ty.clone(),
                            repr,
                        ),
                    }
                }
                // `Promise.try(f, ...args)`: run `f` now, answer a promise
                // of what it returned, and answer a rejected one where it
                // threw. The synchronous throw is the whole point of the
                // member, so the call sits in a region whose unwind edge goes
                // to the arm below rather than out of this function.
                "try" => {
                    let Some(e) = c.arguments.first().and_then(|a| a.as_expression())
                    else {
                        return err(self.file, span, "`Promise.try` takes a function");
                    };
                    let (frv, ft, fr) = self.expr(e)?;
                    let Ty::Fn(sig) = ft.inner().clone() else {
                        return err(
                            self.file,
                            span,
                            format!("`Promise.try` takes a function, not a `{ft}`"),
                        );
                    };
                    let cb = self.materialise(frv, ft, fr);
                    // Everything after the callback is the callback's, checked
                    // against what it declared rather than against a parameter
                    // list here, which could not say "whatever that takes".
                    let mut args = Vec::new();
                    for (i, a) in c.arguments.iter().enumerate().skip(1) {
                        let Some(e) = a.as_expression() else {
                            return err(self.file, span, "`Promise.try` takes no spread");
                        };
                        let want = sig.params.get(i - 1).cloned().unwrap_or(Ty::Unknown);
                        let (rv, t, r) = self.expr_as(e, &want, Repr::F64)?;
                        args.push(self.materialise(rv, t, r));
                    }
                    let ret = sig.ret.clone();
                    let body_b = self.fresh();
                    let catch_b = self.fresh();
                    let join = self.fresh();
                    // The pad stops the exception rather than passing it on,
                    // which is what a `catch` means and what keeps the
                    // unwinder from walking past this frame to an outer one.
                    self.body.blocks[catch_b as usize].catches = true;
                    let out = self.temp(ty.clone(), repr);
                    self.terminate(Term::Goto(body_b));

                    self.start(body_b);
                    self.unwind.push(catch_b);
                    let n = args.len();
                    let rv = self.closure_call(
                        Callee::Closure(cb),
                        args,
                        n,
                        ret.clone(),
                        Repr::F64,
                    );
                    let v = self.into_temp(rv, ret.clone(), Repr::F64);
                    self.unwind.pop();
                    // A callback that already answers a promise has its own
                    // returned rather than a second one wrapped round it. That
                    // is the behaviour as well as the type: an `async`
                    // callback that throws rejects its own promise rather than
                    // throwing here, and that promise is the answer.
                    let made = if matches!(ret.inner(), Ty::Promise(_)) {
                        RValue::Use(v)
                    } else {
                        self.resolved_promise(v, ret, Repr::F64, ty.clone(), repr)
                    };
                    self.emit(StmtKind::Assign(Place::Local(out), made));
                    self.terminate(Term::Goto(join));

                    // What was thrown is in flight with its counting
                    // operations beside it, and this catch cannot name its
                    // type: a `throw` site knows what it threw and this does
                    // not, which is why the runtime takes the pair.
                    self.start(catch_b);
                    let rej = self.rt_call(
                        "ts_promise_reject_current",
                        vec![],
                        ty.clone(),
                        repr,
                    );
                    self.emit(StmtKind::Assign(Place::Local(out), rej));
                    self.terminate(Term::Goto(join));

                    self.start(join);
                    RValue::Use(Operand::Copy(Place::Local(out)))
                }
                "reject" => {
                    let Some(e) =
                        c.arguments.first().and_then(|a| a.as_expression())
                    else {
                        return err(self.file, span, "`Promise.reject` takes a value");
                    };
                    let (rv, t, r) = self.expr(e)?;
                    // A reason is held as a pointer beside its counting pair,
                    // so one that is not a pointer goes in as an `unknown`,
                    // which is what a handler reads it as anyway.
                    let (rv, t, r) = if t.is_ptr() { (rv, t, r) } else { self.convert(rv, t, r, &Ty::Unknown, Repr::F64) };
                    let o = self.materialise(rv, t.clone(), r);
                    self.rt_call(
                        "ts_promise_rejected",
                        vec![o, Operand::Const(Const::ElemOps(t))],
                        ty.clone(),
                        repr,
                    )
                }
                "race" => {
                    let Some(e) =
                        c.arguments.first().and_then(|a| a.as_expression())
                    else {
                        return err(self.file, span, "`Promise.race` takes an array");
                    };
                    let (arv, at, ar) = self.expr_as_array(e)?;
                    let arr = self.materialise(arv, at, ar);
                    let held = match ty.inner() {
                        Ty::Promise(t) => (**t).clone(),
                        _ => Ty::Void,
                    };
                    self.rt_call(
                        "ts_promise_race",
                        vec![arr, Operand::Const(Const::ValueOps(held))],
                        ty.clone(),
                        repr,
                    )
                }
                other => {
                    return err(self.file, 
                        span,
                        format!("`Promise.{other}` is not supported yet in the MIR builder"),
                    )
                }
        };
        Ok((rv, ty, repr))
    }
}

pub fn reaction<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let recv = cx.receiver(b)?;
    let (c, ty, m_span) = (cx.call, cx.ty.clone(), cx.span);
    let prop = cx.name();
    let value = crate::api::elem_of(&cx.recv_ty);
    let kind = match prop {
                "then" => Reaction::Then,
                "catch" => Reaction::Catch,
                _ => Reaction::Finally,
            };
            let Some(e) = c.arguments.first().and_then(|a| a.as_expression()) else {
                return err(b.file, m_span, format!("`{prop}` takes a callback"));
            };
            let rejected = if kind == Reaction::Then { c.arguments.get(1).and_then(|a| a.as_expression()) } else { None };
            // `then(undefined, g)`, which the checker typed as `catch(g)`.
            if let Some(g) = rejected.filter(|_| crate::infer::absent_callback(e)) {
                return b.promise_reaction(recv, &value, g, None, &ty, m_span, Reaction::Catch);
            }
            b.promise_reaction(recv, &value, e, rejected, &ty, m_span, kind)
}

/// The `Promise` statics, from the table rather than from a case in `call`.
pub fn statik<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    b.promise_static(cx.call, cx.name(), cx.ty.clone(), cx.repr, cx.span)
}

impl<'a> Builder<'a> {
    /// `Promise.resolve(v)`: a promise is answered as itself, which node does
    /// for one of its own class, and anything else as a promise settled with
    /// it. A union of the two is decided by its tag, and an absent value is a
    /// promise of `undefined`.
    fn resolve_adopting(&mut self, o: Operand, t: Ty, r: Repr, ty: Ty, repr: Repr, span: Span) -> R<RValue> {
        let has_promise = |b: &Self, t: &Ty| match t.inner() {
            Ty::Promise(_) => true,
            held @ Ty::Sum(_) => b.a.tagged_members(held).is_some_and(|ms| ms.iter().any(|m| matches!(m, Ty::Promise(_)))),
            _ => false,
        };
        if !has_promise(self, &t) {
            return Ok(self.resolved_promise(o, t, r, ty, repr));
        }
        let out = self.temp(ty.clone(), repr);
        let join = self.fresh();
        if t.is_opt() {
            let gone = self.is_undefined(o.clone(), &t);
            let (yes, no) = (self.fresh(), self.fresh());
            self.terminate(Term::If { cond: gone, then: yes, else_: no });
            self.start(yes);
            let made = self.resolved_promise(Operand::Const(Const::Undef), Ty::Undef, Repr::F64, Ty::Promise(Arc::new(Ty::Undef)), Repr::F64);
            let (rv, _, _) = self.convert(made, Ty::Promise(Arc::new(Ty::Undef)), Repr::F64, &ty, repr);
            self.emit(StmtKind::Assign(Place::Local(out), rv));
            self.terminate(Term::Goto(join));
            self.start(no);
        }
        let present = t.inner().clone();
        let rv = match &present {
            Ty::Promise(_) => self.convert(RValue::Use(o), present.clone(), r, &ty, repr).0,
            _ => self.dispatch_members(o, &present, ty.clone(), repr, span, |b, value, member| {
                Ok(match &member {
                    Ty::Promise(_) => (RValue::Use(value), member, Repr::F64),
                    other => {
                        let promise = Ty::Promise(Arc::new(other.clone()));
                        let made = b.resolved_promise(value, other.clone(), Repr::F64, promise.clone(), Repr::F64);
                        (made, promise, Repr::F64)
                    }
                })
            })?.0,
        };
        self.emit(StmtKind::Assign(Place::Local(out), rv));
        self.terminate(Term::Goto(join));
        self.start(join);
        Ok(RValue::Use(Operand::Copy(Place::Local(out))))
    }
}
