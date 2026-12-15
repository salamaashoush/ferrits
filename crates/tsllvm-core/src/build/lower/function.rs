//! `f.call(this, ...)` and `f.apply(this, args)`, written out at the call.
//!
//! Neither is dynamic here. The receiver is a closure whose type declares how
//! many parameters it takes, so the call is the one the program could have
//! written directly: `f.call(t, a, b)` is `f(a, b)`, and `f.apply(t, args)` is
//! `f(args[0], args[1])` at that same arity. What separates them is only where
//! the arguments come from, one written out and one read out of an array by
//! index.
//!
//! The receiver argument goes nowhere. A function value here is a code pointer
//! and an environment, with no `this` slot to rebind: an arrow already closed
//! over the one it was written beside, and a bound method carries its receiver
//! in the environment `bind` built. So a `this` other than the one the value
//! already has cannot be honoured and is refused by name rather than dropped
//! quietly, `dual`'s `body.apply(this, arguments)` passing the `this` of a
//! function that has none.

use std::sync::Arc;
use super::super::*;
use super::Cx;

impl<'a> Builder<'a> {
    /// The closure the receiver is, and the signature it declares.
    fn applied_callee(&mut self, cx: &Cx<'a>) -> R<(Operand, crate::ty::FnTy)> {
        let Ty::Fn(sig) = cx.recv_ty.inner().clone() else {
            return err(self.file, cx.span, "`call` and `apply` are on a function");
        };
        let Some(recv) = cx.recv.clone() else {
            return err(self.file, cx.span, "`call` and `apply` need the function itself");
        };
        Ok((recv, Arc::unwrap_or_clone(sig)))
    }

    /// The `this` written at argument zero, evaluated and dropped.
    ///
    /// A function value here is a code pointer and an environment with no
    /// receiver slot: an arrow closed over the `this` it was written beside,
    /// and a `function` expression reading `this` is refused where it is
    /// written. So nothing a body can do observes which receiver was named,
    /// and dropping it is what node would be indistinguishable from. The
    /// expression still runs, a program that writes a call there meaning it
    /// to.
    ///
    /// The day a `function` expression binds its own `this`, this is where
    /// that has to be honoured rather than dropped.
    fn applied_this(&mut self, cx: &Cx<'a>) -> R<()> {
        let first = cx.call.arguments.first().and_then(|a| a.as_expression());
        self.applied_this_expr(first)
    }

    pub(in crate::build) fn applied_this_expr(&mut self, first: Option<&'a Expression<'a>>) -> R<()> {
        let Some(first) = first else {
            return Ok(());
        };
        if matches!(
            first,
            Expression::NullLiteral(_)
                | Expression::ThisExpression(_)
                | Expression::Identifier(_)
        ) {
            return Ok(());
        }
        let (rv, t, r) = self.expr(first)?;
        self.into_temp(rv, t, r);
        Ok(())
    }

    /// The receiver a function taking one is handed by `call`, `apply` or
    /// `bind`: the first argument, converted to what the function declared,
    /// and `undefined` where none was written. A value of another layout has
    /// nothing a body over this one could read, so it is refused.
    ///
    /// A function taking `this: unknown` is a method read off a value whose
    /// type does not say its class, and takes the object as it is, the way a
    /// call written out hands it over: an `unknown` box around it is not the
    /// object the body behind reads. The type answered is what the receiver
    /// is held as, and `receiver_word` is what is passed.
    pub(in crate::build) fn applied_receiver(&mut self, cx: &Cx<'a>, this: &Ty) -> R<(Operand, Ty)> {
        let first = cx.call.arguments.first().and_then(|a| a.as_expression());
        self.applied_receiver_expr(first, this)
    }

    pub(in crate::build) fn applied_receiver_expr(
        &mut self,
        first: Option<&'a Expression<'a>>,
        this: &Ty,
    ) -> R<(Operand, Ty)> {
        let first = first.filter(|expr| {
            !(self.this_local.is_none()
                && matches!(expr.without_parentheses(), Expression::ThisExpression(_)))
        });
        let Some(first) = first else {
            if *this == Ty::Any {
                let (rv, _, _) = self.convert(RValue::Use(Operand::Const(Const::Undef)), Ty::Undef, Repr::F64, this, Repr::F64);
                return Ok((self.materialise(rv, this.clone(), Repr::F64), this.clone()));
            }
            return Ok((Operand::Const(Const::Undef), this.clone()));
        };
        let (rv, t, r) = if *this == Ty::Any
            && let Some(i) = self.regex_at(first)
        {
            self.compiled_regexp(i)
        } else {
            self.expr(first)?
        };
        if *this != Ty::Any && matches!(t.inner(), Ty::Undef | Ty::Null | Ty::Void) {
            self.into_temp(rv, t, r);
            return Ok((Operand::Const(Const::Undef), this.clone()));
        }
        if *this == Ty::Unknown && matches!(t, Ty::Class(_) | Ty::Iface(_) | Ty::Shape(_)) {
            let held = self.materialise(rv, t.clone(), r);
            return Ok((held, t));
        }
        let (rv, _, _) = self.convert(rv, t, r, this, Repr::F64);
        Ok((self.materialise(rv, this.clone(), Repr::F64), this.clone()))
    }

    /// The receiver as a method entry takes it: a view's object rather than
    /// the view, borrowed from the view the caller holds.
    pub(in crate::build) fn receiver_word(&mut self, held: Operand, ty: &Ty) -> Operand {
        if !matches!(ty, Ty::Iface(_)) {
            return held;
        }
        let rv = self.rt_call("ts_iface_identity", vec![held], Ty::Undef, Repr::F64);
        self.into_temp(rv, Ty::Undef, Repr::F64)
    }

    /// `f.bind(this, a)`: a closure holding `f`, the receiver where `f` takes
    /// one, and `a`, whose body calls `f` with those in front of the
    /// arguments it is given.
    pub(in crate::build) fn function_bind(&mut self, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
        let (callee, sig) = self.applied_callee(&cx)?;
        let Ty::Fn(out) = cx.ty.inner().clone() else {
            return err(self.file, cx.span, "`bind` answers a function");
        };
        let receiver = match &sig.this_param {
            Some(this) => Some(self.applied_receiver(&cx, this)?),
            None => {
                self.applied_this(&cx)?;
                None
            }
        };
        let partial = cx.call.arguments.len().saturating_sub(1);
        let mut values = vec![callee];
        let mut slots = vec![crate::mir::EnvSlot { ll: "ptr", ty: Ty::Fn(Arc::new(sig.clone())), cell: false }];
        if let Some((r, held)) = receiver {
            values.push(r);
            slots.push(crate::mir::EnvSlot { ll: "ptr", ty: held, cell: false });
        }
        for (arg, want) in cx.call.arguments.iter().skip(1).zip(&sig.params) {
            let Some(e) = arg.as_expression() else {
                return err(self.file, cx.span, "a spread into `bind` is not built");
            };
            let (rv, t, r) = self.expr_as(e, want, Repr::F64)?;
            values.push(self.materialise(rv, t, r));
            slots.push(if want.is_num() {
                crate::mir::EnvSlot { ll: "double", ty: Ty::Num, cell: false }
            } else {
                crate::mir::EnvSlot { ll: want.ll_held(Repr::F64), ty: want.clone(), cell: false }
            });
        }
        let env_shape = self.envs.len() as u32;
        self.envs.push(slots);
        let func = format!("ts.bind.{}.{}.{}", self.file, self.scope, cx.call.node_id().index());
        self.record_fn_meta(&func, "", partial as u32, crate::build::FnKind::Bound, None);
        if self.bound_thunks.insert(func.clone()) {
            let saved = self.swap_out();
            let built = self.bind_body(&func, &sig, &out, env_shape, partial);
            self.swap_in(saved);
            self.extra.push(built?);
        }
        let closure = RValue::Closure {
            func,
            env: values,
            env_shape,
            kind: ClosureKind::Fresh,
            function_kind: crate::ty::FunctionKind::NonConstructor,
        };
        Ok((closure, Ty::Fn(out), Repr::F64))
    }

    /// The closure an arrow field taking its instance as the receiver holds,
    /// made the first time the field is read as a value and kept there, so
    /// the instance has one function under the name as node's does. Until
    /// then the field holds nothing and a call through it goes to the body.
    pub(in crate::build) fn receiver_field_value(
        &mut self, object: crate::mir::LocalId, place: Place, held: &Ty, at: (u32, NodeId), name: &str,
    ) -> R<()> {
        let Some(lam) = self.a.lambdas.get(&at).cloned() else {
            return err(self.file, self.span, "an arrow field with no body");
        };
        let sig = lam.signature();
        let Some(this) = sig.this_param.clone() else {
            return err(self.file, self.span, "an arrow field with no receiver");
        };
        let current = self.into_temp(RValue::Load(place.clone()), held.clone(), Repr::F64);
        let empty = self.into_temp(RValue::Binary(BinOp::Eq, current, Operand::Const(Const::Undef)), Ty::Bool, Repr::Int);
        let (make, done) = (self.fresh(), self.fresh());
        self.terminate(Term::If { cond: empty, then: make, else_: done });
        self.start(make);
        let func = lam.ll_name.trim_start_matches('@').to_string();
        let callee = self.static_closure(func.clone(), lam.function_kind);
        let callee = self.into_temp(callee, Ty::Fn(Arc::new(sig.clone())), Repr::F64);
        let mut out = sig.clone();
        out.this_param = None;
        let slots = vec![
            crate::mir::EnvSlot { ll: "ptr", ty: Ty::Fn(Arc::new(sig.clone())), cell: false },
            crate::mir::EnvSlot { ll: "ptr", ty: (*this).clone(), cell: false },
        ];
        let env_shape = self.envs.len() as u32;
        self.envs.push(slots);
        let thunk = format!("{func}.bound");
        // The arrow's own name and `length`, the field's, as node reads them
        // off the function the field holds.
        let length = self.fn_meta.get(&func).map_or(lam.min_args as u32, |m| m.length);
        self.record_fn_meta(&thunk, name, length, crate::build::FnKind::Plain, None);
        if self.bound_thunks.insert(thunk.clone()) {
            let saved = self.swap_out();
            let built = self.bind_body(&thunk, &sig, &out, env_shape, 0);
            self.swap_in(saved);
            self.extra.push(built?);
        }
        let closure = RValue::Closure {
            func: thunk,
            env: vec![callee, Operand::Copy(Place::Local(object))],
            env_shape,
            kind: ClosureKind::Fresh,
            function_kind: crate::ty::FunctionKind::Arrow,
        };
        let made = self.into_temp(closure, Ty::Fn(Arc::new(out)), Repr::F64);
        let (rv, _, _) = self.convert(RValue::Use(made), held.clone(), Repr::F64, held, Repr::F64);
        self.emit(StmtKind::Assign(place, rv));
        self.terminate(Term::Goto(done));
        self.start(done);
        Ok(())
    }

    fn bind_body(&mut self, func: &str, sig: &crate::ty::FnTy, out: &crate::ty::FnTy, env_shape: u32, partial: usize) -> R<Body> {
        let (env, taken, count) = self.start_adapter_body(func, out, Ty::Undef, Some(env_shape));
        let slots = self.envs[env_shape as usize].clone();
        let mut held: Vec<Operand> = Vec::new();
        for (index, slot) in slots.iter().enumerate() {
            held.push(self.into_temp(
                RValue::Load(Place::Field { base: env, index: index as u32, owner: FieldOwner::Env(env_shape) }),
                slot.ty.clone(),
                Repr::F64,
            ));
        }
        let callee = held.remove(0);
        if sig.this_param.as_deref() == Some(&Ty::Unknown)
            && let Some(receiver) = held.first().cloned()
        {
            held[0] = self.receiver_word(receiver, &slots[1].ty);
        }
        let mut args = held;
        args.extend(taken.iter().map(|l| Operand::Copy(Place::Local(*l))));
        let passed = self.into_temp(
            RValue::Binary(BinOp::Add, Operand::Copy(Place::Local(count)), Operand::Const(Const::Int(partial as i64))),
            Ty::Num,
            Repr::Int,
        );
        let ret = sig.ret.clone();
        let rv = self.closure_call_n(Callee::Closure(callee), args, passed, ret.clone(), Repr::F64);
        Ok(self.finish_adapter_body(rv, ret, Repr::F64, &out.ret))
    }

    /// Evaluate argument zero when `f`'s static signature has `this_param: None`
    /// and box it to `unknown` when it can be stashed in the runtime method-`this`
    /// slot for adapters wrapping a `this`-taking method (e.g. `all.call(op, fiber)`).
    fn applied_stashed_this(&mut self, cx: &Cx<'a>) -> R<Option<Operand>> {
        let first = cx.call.arguments.first().and_then(|a| a.as_expression());
        let Some(first) = first else {
            return Ok(None);
        };
        if matches!(first.without_parentheses(), Expression::NullLiteral(_))
            || (self.this_local.is_none()
                && matches!(first.without_parentheses(), Expression::ThisExpression(_)))
        {
            return Ok(None);
        }
        let (rv, t, r) = self.expr(first)?;
        let can_box = !matches!(t.inner(), Ty::Null | Ty::Undef | Ty::Void | Ty::Never)
            && (self.a.tagged_member_of(&Ty::Unknown, t.inner()).is_some()
                || matches!(t.inner(), Ty::Unknown | Ty::Any | Ty::Iface(_) | Ty::Sum(_))
                || self.a.described.contains(t.inner()));
        if !can_box {
            self.into_temp(rv, t, r);
            return Ok(None);
        }
        let (boxed_rv, _, _) = self.convert(rv, t, r, &Ty::Unknown, Repr::F64);
        Ok(Some(self.materialise(boxed_rv, Ty::Unknown, Repr::F64)))
    }

    fn call_with_optional_stashed_this(
        &mut self,
        recv: Operand,
        args: Vec<Operand>,
        count: Operand,
        ret: Ty,
        stashed_this: Option<Operand>,
    ) -> (RValue, Ty, Repr) {
        if let Some(boxed_this) = stashed_this {
            let set_t = self.rt_call(
                "ts_method_this_set",
                vec![recv.clone(), boxed_this],
                Ty::Void,
                Repr::Int,
            );
            self.emit(StmtKind::Eval(set_t));
            let call_rv = self.closure_call_n(Callee::Closure(recv), args, count, ret.clone(), Repr::F64);
            let out_rv = if ret == Ty::Void || ret == Ty::Never {
                self.emit(StmtKind::Eval(call_rv));
                RValue::Use(Operand::Const(Const::Undef))
            } else {
                let res = self.into_temp(call_rv, ret.clone(), Repr::F64);
                RValue::Use(res)
            };
            let clear_t = self.rt_call("ts_method_this_clear", vec![], Ty::Void, Repr::Int);
            self.emit(StmtKind::Eval(clear_t));
            (out_rv, ret, Repr::F64)
        } else {
            let rv = self.closure_call_n(Callee::Closure(recv), args, count, ret.clone(), Repr::F64);
            (rv, ret, Repr::F64)
        }
    }

    /// `f.call(this, a, b)`, which is `f(a, b)`.
    pub(in crate::build) fn function_call(
        &mut self,
        cx: Cx<'a>,
    ) -> R<(RValue, Ty, Repr)> {
        let (recv, sig) = self.applied_callee(&cx)?;
        let (receiver, stashed_this) = match &sig.this_param {
            Some(this) => {
                let (held, ty) = self.applied_receiver(&cx, this)?;
                (Some(if **this == Ty::Unknown { self.receiver_word(held, &ty) } else { held }), None)
            }
            None => (None, self.applied_stashed_this(&cx)?),
        };
        let written = cx.call.arguments.len().saturating_sub(1);
        // A spread stands for however many arguments it holds, so the count
        // and the slots are packed as a direct call through the signature
        // packs them rather than read off what is written.
        if cx.call.arguments.iter().skip(1).any(|a| matches!(a, Argument::SpreadElement(_))) {
            let reprs = vec![Repr::F64; sig.params.len()];
            let packed =
                self.lower_arguments(&cx.call.arguments[1..], cx.span, &sig.params, &reprs, sig.rest)?;
            let mut args = packed.values;
            self.pad_closure_args(&mut args, &sig.params);
            if let Some(r) = receiver {
                args.insert(0, r);
            }
            return Ok(self.call_with_optional_stashed_this(recv, args, packed.count, sig.ret, stashed_this));
        }
        // A rest takes what is left as one array, which is what a direct call
        // through the same signature packs.
        if sig.rest {
            let mut args: Vec<Operand> = receiver.into_iter().collect();
            args.extend(self.rest_of_call(&cx, &sig)?);
            return Ok(self.call_with_optional_stashed_this(
                recv,
                args,
                Operand::Const(Const::Int(written as i64)),
                sig.ret,
                stashed_this,
            ));
        }
        let mut args: Vec<Operand> = receiver.into_iter().collect();
        for (i, want) in sig.params.iter().enumerate() {
            match cx.call.arguments.get(i + 1).and_then(|a| a.as_expression()) {
                Some(e) => {
                    let (rv, t, r) = self.expr_as(e, want, Repr::F64)?;
                    args.push(self.materialise(rv, t, r));
                }
                None => args.push(zero_of(want, Repr::F64)),
            }
        }
        Ok(self.call_with_optional_stashed_this(
            recv,
            args,
            Operand::Const(Const::Int(written as i64)),
            sig.ret,
            stashed_this,
        ))
    }

    /// `f.apply(this, args)`, which is `f(args[0], ..., args[n-1])` at the
    /// arity `f` declares.
    ///
    /// The count is the array's own length rather than that arity, so a body
    /// reading `arguments.length` behind this sees what the array held. An
    /// element past its end is `undefined`, which is what JavaScript passes a
    /// parameter nothing filled.
    pub(in crate::build) fn function_apply(
        &mut self,
        cx: Cx<'a>,
    ) -> R<(RValue, Ty, Repr)> {
        let (recv, sig) = self.applied_callee(&cx)?;
        let (receiver, stashed_this) = match &sig.this_param {
            Some(this) => {
                let (held, ty) = self.applied_receiver(&cx, this)?;
                (Some(if **this == Ty::Unknown { self.receiver_word(held, &ty) } else { held }), None)
            }
            None => (None, self.applied_stashed_this(&cx)?),
        };
        let Some(list) = cx.call.arguments.get(1).and_then(|a| a.as_expression()) else {
            return err(self.file, cx.span, "`apply` takes the arguments as an array");
        };
        self.apply_callee_with_stashed(recv, &sig, receiver, stashed_this, list, cx.span)
    }

    pub(in crate::build) fn apply_callee_with(
        &mut self,
        recv: Operand,
        sig: &crate::ty::FnTy,
        receiver: Option<Operand>,
        list: &'a Expression<'a>,
        span: Span,
    ) -> R<(RValue, Ty, Repr)> {
        self.apply_callee_with_stashed(recv, sig, receiver, None, list, span)
    }

    fn apply_callee_with_stashed(
        &mut self,
        recv: Operand,
        sig: &crate::ty::FnTy,
        receiver: Option<Operand>,
        stashed_this: Option<Operand>,
        list: &'a Expression<'a>,
        span: Span,
    ) -> R<(RValue, Ty, Repr)> {
        let (rv, lt, lr) = self.expr(list)?;
        if let Ty::Tuple(parts) = lt.inner() {
            let parts = parts.clone();
            let held = self.materialise(rv, lt, lr);
            let reprs = vec![Repr::F64; sig.params.len()];
            let packed = self.pack_tuple(held, &parts, list.span(), &sig.params, &reprs, sig.rest)?;
            let mut args = packed.values;
            self.pad_closure_args(&mut args, &sig.params);
            if let Some(r) = receiver {
                args.insert(0, r);
            }
            return Ok(self.call_with_optional_stashed_this(recv, args, packed.count, sig.ret.clone(), stashed_this));
        }
        let (held, elem) = match lt.inner() {
            Ty::Array(e) => {
                let elem = (**e).clone();
                (self.materialise(rv, lt, lr), elem)
            }
            Ty::Arguments => (self.materialise(rv, lt, lr), Ty::Unknown),
            Ty::Unknown | Ty::Any => {
                let (rv, lt, lr) = self.convert(rv, lt, lr, &Ty::Unknown, Repr::F64);
                let args = self.materialise(rv, lt, lr);
                (self.apply_args_from_unknown(args)?, Ty::Unknown)
            }
            other => {
                let shown = self.a.show(other);
                return err(
                    self.file,
                    list.span(),
                    format!(
                        "`apply` reads its arguments out of an array by index, and a \
                         `{shown}` is not one"
                    ),
                );
            }
        };
        let Some(base) = held.local() else {
            return err(self.file, list.span(), "`apply`'s array needs a local");
        };
        let len = self.into_temp(RValue::Len(held.clone()), Ty::Num, Repr::Int);
        let fixed = sig.params.len() - usize::from(sig.rest);
        let mut args: Vec<Operand> = receiver.into_iter().collect();
        for (i, want) in sig.params[..fixed].iter().enumerate() {
            let slot = self.body.new_local(want.clone(), Repr::F64, Some(format!("ap{i}")));
            let short = self.fresh();
            let present = self.fresh();
            let join = self.fresh();
            let have = self.into_temp(
                RValue::Binary(BinOp::Gt, len.clone(), Operand::Const(Const::Int(i as i64))),
                Ty::Bool,
                Repr::Int,
            );
            self.terminate(Term::If { cond: have, then: present, else_: short });
            self.start(short);
            self.emit(StmtKind::Assign(Place::Local(slot), RValue::Use(zero_of(want, Repr::F64))));
            self.terminate(Term::Goto(join));
            self.start(present);
            let raw = RValue::Load(Place::Index {
                base,
                index: Box::new(Operand::Const(Const::Int(i as i64))),
            });
            let (rv, _, _) = self.adapt_one(raw, elem.clone(), want, Repr::F64);
            self.emit(StmtKind::Assign(Place::Local(slot), rv));
            self.terminate(Term::Goto(join));
            self.start(join);
            args.push(Operand::Copy(Place::Local(slot)));
        }
        if sig.rest {
            let Ty::Array(rest_elem) = sig.params[fixed].inner() else {
                return err(self.file, span, "this rest parameter needs an array representation");
            };
            let rest_repr = self.elem_r(rest_elem);
            if fixed == 0 && **rest_elem == elem && rest_repr == self.elem_r(&elem) {
                let lent = self.rt_call("ts_array_lend", vec![held], sig.params[fixed].clone(), Repr::F64);
                let lent = self.into_temp(lent, sig.params[fixed].clone(), Repr::F64);
                args.push(lent);
                return Ok(self.call_with_optional_stashed_this(recv, args, len, sig.ret.clone(), stashed_this));
            }
            let rest = self.into_temp(
                RValue::Array { elem: (**rest_elem).clone(), elem_repr: rest_repr, items: Vec::new(), on_stack: false },
                sig.params[fixed].clone(), Repr::F64,
            );
            self.walk_array_value_from(held, &elem, self.elem_r(&elem), fixed, |b, value, got, repr| {
                let (rv, ty, repr) = b.convert(RValue::Use(value), got.clone(), repr, rest_elem, rest_repr);
                let value = b.materialise(rv, ty, repr);
                b.push_array(&rest, value, rest_elem, rest_repr);
                Ok(())
            })?;
            args.push(rest);
        }
        Ok(self.call_with_optional_stashed_this(recv, args, len, sig.ret.clone(), stashed_this))
    }

    /// Normalize a dynamic `unknown`/`any` argument list for `Function.prototype.apply`
    /// into an `unknown[]` local: `null`/`undefined` produce an empty array,
    /// `arguments` unboxes directly as its backing `unknown[]`, arrays/tuples under
    /// the array tag copy through `ts_array_unknown_at`, and described `MatchResult`
    /// or typed arrays unpack by index.
    fn apply_args_from_unknown(&mut self, value: Operand) -> R<Operand> {
        let arr_ty = Ty::Array(Arc::new(Ty::Unknown));
        let out = self.temp(arr_ty.clone(), Repr::F64);
        let done = self.fresh();

        let is_nullish = self.is_nullish(value.clone(), &Ty::Unknown);
        let nullish_b = self.fresh();
        let non_nullish = self.fresh();
        self.terminate(Term::If { cond: is_nullish, then: nullish_b, else_: non_nullish });
        self.start(nullish_b);
        let empty = RValue::Array { elem: Ty::Unknown, elem_repr: Repr::F64, items: Vec::new(), on_stack: false };
        self.emit(StmtKind::Assign(Place::Local(out), empty));
        self.terminate(Term::Goto(done));
        self.start(non_nullish);

        if self.a.described.contains(&Ty::Arguments) {
            let test = RValue::DescIs {
                value: value.clone(),
                ask: crate::mir::DescAsk::Exact(Ty::Arguments),
                tag: self.desc_tag(&Ty::Unknown),
            };
            let is_args = self.into_temp(test, Ty::Bool, Repr::Int);
            let args_b = self.fresh();
            let next = self.fresh();
            self.terminate(Term::If { cond: is_args, then: args_b, else_: next });
            self.start(args_b);
            let raw = RValue::SumGet {
                value: value.clone(),
                ty: Ty::Arguments,
                slot: crate::ty::SumSlot::Desc,
            };
            self.emit(StmtKind::Assign(Place::Local(out), raw));
            self.terminate(Term::Goto(done));
            self.start(next);
        }

        if let Some((slot, tag)) = self.a.slot_of(&Ty::Unknown, &arr_ty) {
            let seen = self.into_temp(RValue::SumTag(value.clone()), Ty::Num, Repr::Int);
            let is_arr = self.into_temp(
                RValue::Binary(BinOp::Eq, seen, Operand::Const(Const::Int(i64::from(tag)))),
                Ty::Bool,
                Repr::Int,
            );
            let arr_b = self.fresh();
            let next = self.fresh();
            self.terminate(Term::If { cond: is_arr, then: arr_b, else_: next });
            self.start(arr_b);
            let raw = self.into_temp(
                RValue::SumGet { value: value.clone(), ty: arr_ty.clone(), slot },
                arr_ty.clone(),
                Repr::F64,
            );
            let copied = self.into_temp(
                RValue::Array { elem: Ty::Unknown, elem_repr: Repr::F64, items: Vec::new(), on_stack: false },
                arr_ty.clone(),
                Repr::F64,
            );
            self.each_index(&raw, |b, index| {
                let elem = b.rt_call("ts_array_unknown_at", vec![raw.clone(), index], Ty::Unknown, Repr::F64);
                let elem = b.into_temp(elem, Ty::Unknown, Repr::F64);
                b.push_array(&copied, elem, &Ty::Unknown, Repr::F64);
                Ok(())
            })?;
            self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(copied)));
            self.terminate(Term::Goto(done));
            self.start(next);
        }

        if self.a.described.contains(&Ty::MatchResult) {
            let test = RValue::DescIs {
                value: value.clone(),
                ask: crate::mir::DescAsk::Exact(Ty::MatchResult),
                tag: self.desc_tag(&Ty::Unknown),
            };
            let is_match = self.into_temp(test, Ty::Bool, Repr::Int);
            let match_b = self.fresh();
            let next = self.fresh();
            self.terminate(Term::If { cond: is_match, then: match_b, else_: next });
            self.start(match_b);
            let groups = self.into_temp(
                RValue::SumGet { value: value.clone(), ty: Ty::MatchResult, slot: crate::ty::SumSlot::Desc },
                Ty::MatchResult,
                Repr::F64,
            );
            let base = groups.local().expect("`into_temp` answers a local");
            let copied = self.into_temp(
                RValue::Array { elem: Ty::Unknown, elem_repr: Repr::F64, items: Vec::new(), on_stack: false },
                arr_ty.clone(),
                Repr::F64,
            );
            self.each_index(&groups, |b, index| {
                let load = RValue::Load(Place::Index { base, index: Box::new(index) });
                let (rv, ty, repr) = b.convert(load, Ty::Str.opt(), Repr::F64, &Ty::Unknown, Repr::F64);
                let elem = b.materialise(rv, ty, repr);
                b.push_array(&copied, elem, &Ty::Unknown, Repr::F64);
                Ok(())
            })?;
            self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(copied)));
            self.terminate(Term::Goto(done));
            self.start(next);
        }

        let typed_arrays: Vec<crate::ty::Prim> = self
            .a
            .described
            .iter()
            .filter_map(|ty| match ty {
                Ty::TypedArray(kind) => Some(*kind),
                _ => None,
            })
            .collect();
        for kind in typed_arrays {
            let ta_ty = Ty::TypedArray(kind);
            let test = RValue::DescIs {
                value: value.clone(),
                ask: crate::mir::DescAsk::Exact(ta_ty.clone()),
                tag: self.desc_tag(&Ty::Unknown),
            };
            let is_ta = self.into_temp(test, Ty::Bool, Repr::Int);
            let ta_b = self.fresh();
            let next = self.fresh();
            self.terminate(Term::If { cond: is_ta, then: ta_b, else_: next });
            self.start(ta_b);
            let ta = self.into_temp(
                RValue::SumGet { value: value.clone(), ty: ta_ty.clone(), slot: crate::ty::SumSlot::Desc },
                ta_ty,
                Repr::F64,
            );
            let base = ta.local().expect("`into_temp` answers a local");
            let copied = self.into_temp(
                RValue::Array { elem: Ty::Unknown, elem_repr: Repr::F64, items: Vec::new(), on_stack: false },
                arr_ty.clone(),
                Repr::F64,
            );
            self.each_index(&ta, |b, index| {
                let load = RValue::Load(Place::Index { base, index: Box::new(index) });
                let (rv, elem_ty, repr) = b.elem_after_load(kind, load);
                let (rv, ty, repr) = b.convert(rv, elem_ty, repr, &Ty::Unknown, Repr::F64);
                let elem = b.materialise(rv, ty, repr);
                b.push_array(&copied, elem, &Ty::Unknown, Repr::F64);
                Ok(())
            })?;
            self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(copied)));
            self.terminate(Term::Goto(done));
            self.start(next);
        }

        self.stop_asserting();
        self.start(done);
        Ok(Operand::Copy(Place::Local(out)))
    }
}

pub fn call<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    b.function_call(cx)
}

pub fn apply<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    b.function_apply(cx)
}

pub fn bind<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    b.function_bind(cx)
}

/// `Function.prototype.bind` held as a value (`Function.prototype.bind.call(fn, thisArg, ...args)`).
pub fn proto_bind_value<'a>(
    b: &mut Builder<'a>,
    values: &[(Operand, Ty, Repr)],
    span: Span,
) -> R<(RValue, Ty, Repr)> {
    let Some((recv, recv_ty, recv_r)) = values.first() else {
        return err(b.file, span, "`bind` needs a receiver");
    };
    let (rrv, rt, rr) = b.convert(RValue::Use(recv.clone()), recv_ty.clone(), *recv_r, &Ty::Unknown, Repr::F64);
    let recv_unk = b.materialise(rrv, rt, rr);
    let f = Arc::new(crate::ty::FnTy::any_fn_with_this());
    let (fn_rv, fn_t, fn_r) = b.unbox_function(recv_unk, &Ty::Unknown, &f, Repr::F64);
    let held = b.materialise(fn_rv, fn_t, fn_r);

    let arr_ty = Ty::Array(Arc::new(Ty::Unknown));
    let (this_arg, prefix, partial) = if values.len() <= 1 {
        let (trv, tt, tr) = b.convert(
            RValue::Use(Operand::Const(Const::Undef)),
            Ty::Undef,
            Repr::F64,
            &Ty::Unknown,
            Repr::F64,
        );
        (b.materialise(trv, tt, tr), None, 0usize)
    } else if values.len() == 2 && matches!(values[1].1.inner(), Ty::Array(_)) {
        let (arv, at, ar) = b.convert(
            RValue::Use(values[1].0.clone()),
            values[1].1.clone(),
            values[1].2,
            &arr_ty,
            Repr::F64,
        );
        let args_arr = b.materialise(arv, at, ar);
        let len = b.into_temp(RValue::Len(args_arr.clone()), Ty::Num, Repr::Int);
        let has_this_arg = b.into_temp(
            RValue::Binary(BinOp::Gt, len, Operand::Const(Const::Int(0))),
            Ty::Bool,
            Repr::Int,
        );
        let this_out = b.temp(Ty::Unknown, Repr::F64);
        let (some_bb, none_bb, join_bb) = (b.fresh(), b.fresh(), b.fresh());
        b.terminate(Term::If { cond: has_this_arg, then: some_bb, else_: none_bb });
        b.start(some_bb);
        let at0 = b.rt_call(
            "ts_array_unknown_at",
            vec![args_arr.clone(), Operand::Const(Const::Int(0))],
            Ty::Unknown,
            Repr::F64,
        );
        b.emit(StmtKind::Assign(Place::Local(this_out), at0));
        b.terminate(Term::Goto(join_bb));
        b.start(none_bb);
        let (urv, _, _) = b.convert(
            RValue::Use(Operand::Const(Const::Undef)),
            Ty::Undef,
            Repr::F64,
            &Ty::Unknown,
            Repr::F64,
        );
        b.emit(StmtKind::Assign(Place::Local(this_out), urv));
        b.terminate(Term::Goto(join_bb));
        b.start(join_bb);
        let sliced = b.rt_call(
            "ts_array_slice",
            vec![
                args_arr,
                Operand::Const(Const::F64(1.0f64.to_bits())),
                Operand::Const(Const::F64(0.0f64.to_bits())),
                Operand::Const(Const::Int(0)),
            ],
            arr_ty.clone(),
            Repr::F64,
        );
        let prefix = b.into_temp(sliced, arr_ty.clone(), Repr::F64);
        (Operand::Copy(Place::Local(this_out)), Some(prefix), 0usize)
    } else {
        let (trv, tt, tr) = b.convert(
            RValue::Use(values[1].0.clone()),
            values[1].1.clone(),
            values[1].2,
            &Ty::Unknown,
            Repr::F64,
        );
        let this_arg = b.materialise(trv, tt, tr);
        if values.len() > 2 {
            let mut items = Vec::with_capacity(values.len() - 2);
            for (v, vt, vr) in &values[2..] {
                let (crv, ct, cr) = b.convert(RValue::Use(v.clone()), vt.clone(), *vr, &Ty::Unknown, Repr::F64);
                items.push(b.materialise(crv, ct, cr));
            }
            let prefix = b.into_temp(
                RValue::Array { elem: Ty::Unknown, elem_repr: Repr::F64, items, on_stack: false },
                arr_ty.clone(),
                Repr::F64,
            );
            (this_arg, Some(prefix), values.len() - 2)
        } else {
            (this_arg, None, 0usize)
        }
    };

    let has_prefix = prefix.is_some();
    let mut env = vec![held, this_arg];
    if let Some(p) = prefix {
        env.push(p);
    }
    let (func, env_shape) = b.proto_any_bind_thunk(has_prefix, partial);
    let out_sig = Arc::new(crate::ty::FnTy::any_fn());
    let closure = RValue::Closure {
        func,
        env,
        env_shape,
        kind: ClosureKind::Fresh,
        function_kind: crate::ty::FunctionKind::NonConstructor,
    };
    Ok((closure, Ty::Fn(out_sig), Repr::F64))
}

impl<'a> Builder<'a> {
    /// Reuse or build the shared `ts.bind.any.1.{has_prefix}.{partial}` thunk
    /// matching `Builder::any_bind_thunk` in `build/call.rs`.
    fn proto_any_bind_thunk(&mut self, has_prefix: bool, partial: usize) -> (String, u32) {
        let key = (true, has_prefix, partial);
        if let Some(found) = self.any_bind_thunks.get(&key) {
            return found.clone();
        }
        let f_ty = Ty::Fn(Arc::new(crate::ty::FnTy::any_fn_with_this()));
        let arr_ty = Ty::Array(Arc::new(Ty::Unknown));
        let mut slots = vec![
            crate::mir::EnvSlot { ll: "ptr", ty: f_ty.clone(), cell: false },
            crate::mir::EnvSlot { ll: "ptr", ty: Ty::Unknown, cell: false },
        ];
        if has_prefix {
            slots.push(crate::mir::EnvSlot { ll: "ptr", ty: arr_ty.clone(), cell: false });
        }
        let env_shape = self.envs.len() as u32;
        self.envs.push(slots);
        let func = format!("ts.bind.any.1.{}.{}", usize::from(has_prefix), partial);
        self.any_bind_thunks.insert(key, (func.clone(), env_shape));
        self.record_fn_meta(&func, "", partial as u32, crate::build::FnKind::Bound, None);
        let out_sig = crate::ty::FnTy::any_fn();
        let saved = self.swap_out();
        let (env, _caller_this, taken, count) = self.start_adapter_body_with(
            &func,
            &out_sig,
            Ty::Undef,
            Some(env_shape),
            out_sig.this_param.as_deref().cloned(),
        );
        self.body.small = true;
        let callee = self.into_temp(
            RValue::Load(Place::Field { base: env, index: 0, owner: FieldOwner::Env(env_shape) }),
            f_ty,
            Repr::F64,
        );
        let this_arg = self.into_temp(
            RValue::Load(Place::Field { base: env, index: 1, owner: FieldOwner::Env(env_shape) }),
            Ty::Unknown,
            Repr::F64,
        );
        let call_args_arr = Operand::Copy(Place::Local(taken[0]));
        let call_count = Operand::Copy(Place::Local(count));
        let (final_args, final_count) = if has_prefix {
            let prefix = self.into_temp(
                RValue::Load(Place::Field { base: env, index: 2, owner: FieldOwner::Env(env_shape) }),
                arr_ty.clone(),
                Repr::F64,
            );
            let merged = self.rt_call(
                "ts_array_concat",
                vec![prefix.clone(), call_args_arr],
                arr_ty.clone(),
                Repr::F64,
            );
            let merged = self.into_temp(merged, arr_ty, Repr::F64);
            let prefix_len = self.into_temp(RValue::Len(prefix), Ty::Num, Repr::Int);
            let total = self.into_temp(
                RValue::Binary(BinOp::Add, prefix_len, call_count),
                Ty::Num,
                Repr::Int,
            );
            (vec![this_arg, merged], total)
        } else {
            (vec![this_arg, call_args_arr], call_count)
        };
        let rv = self.closure_call_n(
            Callee::Closure(callee),
            final_args,
            final_count,
            Ty::Unknown,
            Repr::F64,
        );
        let body = self.finish_adapter_body(rv, Ty::Unknown, Repr::F64, &Ty::Unknown);
        self.swap_in(saved);
        self.extra.push(body);
        (func, env_shape)
    }

    /// The operands a `call` through a rest signature passes: the fixed
    /// parameters written out, and everything after them in one array.
    fn rest_of_call(&mut self, cx: &Cx<'a>, sig: &crate::ty::FnTy) -> R<Vec<Operand>> {
        let fixed = sig.params.len() - 1;
        let mut out = Vec::new();
        for (i, want) in sig.params.iter().enumerate().take(fixed) {
            match cx.call.arguments.get(i + 1).and_then(|a| a.as_expression()) {
                Some(e) => {
                    let (rv, t, r) = self.expr_as(e, want, Repr::F64)?;
                    out.push(self.materialise(rv, t, r));
                }
                None => out.push(zero_of(want, Repr::F64)),
            }
        }
        let Some(Ty::Array(elem)) = sig.params.last().cloned() else {
            return err(self.file, cx.span, "a rest parameter is an array here");
        };
        let mut items = Vec::new();
        for arg in cx.call.arguments.iter().skip(fixed + 1) {
            let Some(e) = arg.as_expression() else {
                return err(self.file, cx.span, "a spread into `call` is not supported");
            };
            let (rv, t, r) = self.expr_as(e, &elem, Repr::F64)?;
            items.push(self.materialise(rv, t, r));
        }
        let made = self.into_temp(
            RValue::Array { elem: (*elem).clone(), elem_repr: Repr::F64, items, on_stack: false },
            Ty::Array(elem),
            Repr::F64,
        );
        out.push(made);
        Ok(out)
    }
}
