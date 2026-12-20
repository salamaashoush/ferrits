//! Lambdas, the frames they capture into, and the coroutines an async body
//! becomes. A spawner is the entry a task starts at.

use std::sync::Arc;
use super::*;

/// The arguments an adapter received, before repacking them for its source.
pub(super) struct AdapterInput<'s> {
    pub(super) sig: &'s crate::ty::FnTy,
    pub(super) taken: &'s [LocalId],
    pub(super) count: LocalId,
}

impl AdapterInput<'_> {
    fn fixed(&self) -> usize { self.sig.params.len() - usize::from(self.sig.rest) }
}

#[derive(Clone)]
pub(in crate::build) struct LazyArguments {
    pub local: Option<LocalId>,
    pub parameters: Vec<LocalId>,
    pub rest: bool,
    pub argc: LocalId,
    pub length_only: bool,
    pub synthetic_rest: bool,
}

/// Whether an intermediate adapter (`orig -> mid`) can be skipped when wrapping
/// it in an outer adapter (`mid -> dst`), compiling `orig -> dst` directly.
pub(crate) fn can_skip_middle_adapter_sig(
    orig: &crate::ty::FnTy,
    mid: &crate::ty::FnTy,
    dst: &crate::ty::FnTy,
) -> bool {
    if orig.construct || mid.construct || dst.construct {
        return false;
    }
    let orig_fixed = orig.params.len() - usize::from(orig.rest);
    let mid_fixed = mid.params.len() - usize::from(mid.rest);
    let dst_fixed = dst.params.len() - usize::from(dst.rest);
    if !mid.params[..mid_fixed].iter().enumerate().all(|(i, p)| {
        matches!(p.inner(), Ty::Unknown | Ty::Any)
            || (i < orig_fixed && orig.params.get(i) == Some(p))
            || (i < dst_fixed && dst.params.get(i) == Some(p))
    }) {
        return false;
    }
    if mid.rest {
        let rest_ok = mid.params.last().is_some_and(|p| match p.peel_opt() {
            Ty::Unknown | Ty::Any => true,
            Ty::Array(elem) => matches!(elem.inner(), Ty::Unknown | Ty::Any),
            _ => false,
        });
        if !rest_ok {
            return false;
        }
    }
    let ret_ok = matches!(mid.ret.inner(), Ty::Unknown | Ty::Any)
        || mid.ret == orig.ret
        || mid.ret == dst.ret;
    if !ret_ok {
        return false;
    }
    if mid.ret == Ty::Void && orig.ret != Ty::Void && dst.ret != Ty::Void {
        return false;
    }
    if orig.rest {
        if !mid.rest {
            return false;
        }
    } else if !mid.rest && mid.params.len() < orig.params.len() {
        return false;
    }
    if mid.min_args > dst.min_args && mid.min_args > orig.min_args {
        return false;
    }
    (mid.this_param.is_none()
        && (orig.this_param.is_none() || dst.this_param.is_none()))
        || matches!(mid.this_param.as_deref().map(Ty::inner), Some(Ty::Any | Ty::Unknown))
        || mid.this_param == orig.this_param
        || mid.this_param == dst.this_param
}

impl<'a> Builder<'a> {
    pub(in crate::build) fn params_immutable(&self, params: &FormalParameters<'a>) -> bool {
        if params.rest.is_some() {
            return false;
        }
        let scoping = self.sem().scoping();
        params.items.iter().all(|p| {
            if p.initializer.is_some() {
                return false;
            }
            match &p.pattern {
                BindingPattern::BindingIdentifier(id) => {
                    let Some(sym) = id.symbol_id.get() else { return false };
                    !scoping.get_resolved_references(sym).any(|r| r.is_write())
                }
                _ => true,
            }
        })
    }

    pub(in crate::build) fn prepare_lazy_arguments(
        &mut self,
        parameters: Vec<LocalId>,
        rest: bool,
        argc: LocalId,
        length_only: bool,
        synthetic_rest: bool,
    ) {
        let local = if length_only {
            self.arguments_local = None;
            None
        } else {
            let arr = self.body.new_local(Ty::Arguments, Repr::F64, Some("arguments".into()));
            self.emit(StmtKind::Assign(Place::Local(arr), RValue::Use(Operand::Const(Const::Null))));
            self.arguments_local = Some(arr);
            Some(arr)
        };
        self.lazy_arguments = Some(LazyArguments {
            local,
            parameters,
            rest,
            argc,
            length_only,
            synthetic_rest,
        });
    }

    pub(in crate::build) fn lazy_arguments_length(&mut self) -> R<RValue> {
        let lazy = self.lazy_arguments.clone().expect("lazy_arguments present");
        if lazy.length_only {
            return Ok(RValue::Use(Operand::Copy(Place::Local(lazy.argc))));
        }
        let fixed = lazy.parameters.len() - usize::from(lazy.rest);
        let argc = Operand::Copy(Place::Local(lazy.argc));
        let fixed_count = if fixed == 0 {
            Operand::Const(Const::Int(0))
        } else {
            let lim = Operand::Const(Const::Int(fixed as i64));
            let lt = self.into_temp(
                RValue::Binary(BinOp::Lt, argc.clone(), lim.clone()),
                Ty::Bool,
                Repr::Int,
            );
            let out = self.temp(Ty::Num, Repr::Int);
            let (then_b, else_b, join) = (self.fresh(), self.fresh(), self.fresh());
            self.terminate(Term::If { cond: lt, then: then_b, else_: else_b });
            self.start(then_b);
            self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(argc)));
            self.terminate(Term::Goto(join));
            self.start(else_b);
            self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(lim)));
            self.terminate(Term::Goto(join));
            self.start(join);
            Operand::Copy(Place::Local(out))
        };
        if lazy.rest {
            let rest_param = lazy.parameters[fixed];
            let rest_ty = self.body.ty_of(rest_param).clone();
            let rest_len = match rest_ty.inner() {
                Ty::Tuple(items) => Operand::Const(Const::Int(items.len() as i64)),
                Ty::Array(_) => self.into_temp(
                    RValue::Len(Operand::Copy(Place::Local(rest_param))),
                    Ty::Num,
                    Repr::Int,
                ),
                _ => unreachable!("a rest parameter has an array or tuple representation"),
            };
            Ok(RValue::Binary(BinOp::Add, fixed_count, rest_len))
        } else {
            Ok(RValue::Use(fixed_count))
        }
    }

    pub(in crate::build) fn ensure_arguments_local(&mut self) -> R<Option<LocalId>> {
        let Some(arr) = self.arguments_local else {
            return Ok(None);
        };
        let Some(lazy) = self.lazy_arguments.clone() else {
            return Ok(Some(arr));
        };
        let is_null = self.into_temp(
            RValue::Binary(BinOp::Eq, Operand::Copy(Place::Local(arr)), Operand::Const(Const::Null)),
            Ty::Bool,
            Repr::Int,
        );
        let (build_b, done_b) = (self.fresh(), self.fresh());
        self.terminate(Term::If { cond: is_null, then: build_b, else_: done_b });
        self.start(build_b);
        let fixed = lazy.parameters.len() - usize::from(lazy.rest);
        if fixed == 0
            && lazy.synthetic_rest
            && matches!(
                self.body.ty_of(lazy.parameters[0]).inner(),
                Ty::Array(elem) if matches!(elem.inner(), Ty::Unknown | Ty::Any)
            )
        {
            // Zero-copy alias to the synthetic `...rest: any[]` parameter.
            // `ts_array_own_rest` mirrors normal `...rest` ownership: `own::storage`
            // turns it into a plain copy when the body neither keeps nor mutates
            // `arguments`, and keeps the runtime check (O(1) dup when unshared on
            // the heap, copy if frame-allocated or lent by `apply`) otherwise.
            let rest_param = lazy.parameters[0];
            let owned = self.rt_call(
                "ts_array_own_rest",
                vec![Operand::Copy(Place::Local(rest_param))],
                Ty::Arguments,
                Repr::F64,
            );
            self.emit(StmtKind::Assign(Place::Local(arr), owned));
        } else {
            self.populate_arguments_into(arr, &lazy.parameters, lazy.rest, lazy.argc)?;
        }
        self.terminate(Term::Goto(done_b));
        self.start(done_b);
        Ok(Some(arr))
    }

    pub(in crate::build) fn materialize_arguments(
        &mut self, parameters: &[LocalId], rest: bool, argc: LocalId,
    ) -> R<()> {
        let arr = self.body.new_local(Ty::Arguments, Repr::F64, Some("arguments".into()));
        self.populate_arguments_into(arr, parameters, rest, argc)?;
        self.arguments_local = Some(arr);
        self.lazy_arguments = None;
        Ok(())
    }

    fn populate_arguments_into(
        &mut self, arr: LocalId, parameters: &[LocalId], rest: bool, argc: LocalId,
    ) -> R<()> {
        let made = self.into_temp(
            RValue::Array { elem: Ty::Unknown, elem_repr: Repr::F64, items: Vec::new(), on_stack: false },
            Ty::Array(Arc::new(Ty::Unknown)), Repr::F64,
        );
        self.emit(StmtKind::Assign(Place::Local(arr), RValue::Use(made)));
        let recv = Operand::Copy(Place::Local(arr));
        let fixed = parameters.len() - usize::from(rest);
        for (index, parameter) in parameters[..fixed].iter().copied().enumerate() {
            let have = self.into_temp(RValue::Binary(BinOp::Gt,
                Operand::Copy(Place::Local(argc)), Operand::Const(Const::Int(index as i64))),
                Ty::Bool, Repr::Int);
            let push = self.fresh();
            let done = self.fresh();
            self.terminate(Term::If { cond: have, then: push, else_: done });
            self.start(push);
            let ty = self.body.ty_of(parameter).clone();
            let repr = self.body.repr_of(parameter);
            self.push_argument(&recv, RValue::Use(Operand::Copy(Place::Local(parameter))), &ty, repr);
            self.terminate(Term::Goto(done));
            self.start(done);
        }
        if rest {
            let parameter = parameters[fixed];
            let value = Operand::Copy(Place::Local(parameter));
            let ty = self.body.ty_of(parameter).clone();
            match ty.inner() {
                Ty::Tuple(items) => self.walk_tuple(&value, items, |b, _, ty, rv| {
                    b.push_argument(&recv, rv, ty, b.elem_r(ty));
                    Ok(())
                })?,
                Ty::Array(elem) => self.walk_array_value(value, elem, self.elem_r(elem), |b, value, ty, repr| {
                    b.push_argument(&recv, RValue::Use(value), ty, repr);
                    Ok(())
                })?,
                _ => unreachable!("a rest parameter has an array or tuple representation"),
            }
        }
        Ok(())
    }

    fn push_argument(&mut self, array: &Operand, value: RValue, ty: &Ty, repr: Repr) {
        let (rv, ty, repr) = self.convert(value, ty.clone(), repr, &Ty::Unknown, Repr::F64);
        let value = self.materialise(rv, ty, repr);
        self.push_array(array, value, &Ty::Unknown, Repr::F64);
    }

    /// An object literal takes the layout `infer.rs` assigned it. Two literals
    /// with the same field list share a layout, which is what makes a
    /// structural type have a fixed offset at all.
    /// An arrow function or function expression becomes a lifted body plus a
    /// closure pair: the code pointer and an environment holding the free
    /// variables. The body is built here and now, with the builder's state
    /// saved around it, so a lambda inside a lambda works without a queue.
    /// The name JavaScript gives a function value: its own where it has one,
    /// and otherwise the binding, property, field or parameter an anonymous
    /// one is written into, which is the standard's NamedEvaluation; nothing
    /// for one handed straight to a call.
    pub(in crate::build) fn function_js_name(&self, node: NodeId) -> String {
        let base = self.graph.unit(self.file).node_base;
        let local = |id: NodeId| NodeId::from_usize(id.index() - base);
        let nodes = self.sem().nodes();
        let own = nodes.get_node(local(node));
        match own.kind() {
            oxc_ast::AstKind::Function(f) if f.id.is_some() => return f.id.as_ref().map(|id| id.name.to_string()).unwrap_or_default(),
            oxc_ast::AstKind::Class(c) if c.id.is_some() => return c.id.as_ref().map(|id| id.name.to_string()).unwrap_or_default(),
            _ => {}
        }
        // Walked by the semantic's own ids: `AstNode::id` answers the id
        // this compiler renumbered across files, which indexes nothing here.
        let mut child = own.kind().span();
        let mut parent = own.kind();
        for kind in nodes.ancestor_kinds(local(node)) {
            parent = kind;
            if !matches!(
                kind,
                oxc_ast::AstKind::ParenthesizedExpression(_)
                    | oxc_ast::AstKind::TSAsExpression(_)
                    | oxc_ast::AstKind::TSSatisfiesExpression(_)
                    | oxc_ast::AstKind::TSNonNullExpression(_)
                    | oxc_ast::AstKind::TSTypeAssertion(_)
            ) {
                break;
            }
            child = kind.span();
        }
        let key_name = |key: &PropertyKey<'_>| match key {
            PropertyKey::StaticIdentifier(id) => id.name.to_string(),
            PropertyKey::StringLiteral(s) => s.value.to_string(),
            _ => String::new(),
        };
        match parent {
            oxc_ast::AstKind::VariableDeclarator(d) if d.init.as_ref().is_some_and(|i| i.span() == child) => match &d.id {
                BindingPattern::BindingIdentifier(id) => id.name.to_string(),
                _ => String::new(),
            },
            oxc_ast::AstKind::ObjectProperty(p) if !p.computed && p.value.span() == child => key_name(&p.key),
            oxc_ast::AstKind::PropertyDefinition(p) if !p.computed && p.value.as_ref().is_some_and(|v| v.span() == child) => key_name(&p.key),
            oxc_ast::AstKind::AssignmentExpression(a) if a.right.span() == child => match &a.left {
                AssignmentTarget::AssignmentTargetIdentifier(id) => id.name.to_string(),
                _ => String::new(),
            },
            oxc_ast::AstKind::AssignmentPattern(p) if p.right.span() == child => match &p.left {
                BindingPattern::BindingIdentifier(id) => id.name.to_string(),
                _ => String::new(),
            },
            oxc_ast::AstKind::FormalParameter(p) if p.initializer.as_ref().is_some_and(|i| i.span() == child) => match &p.pattern {
                BindingPattern::BindingIdentifier(id) => id.name.to_string(),
                _ => String::new(),
            },
            _ => String::new(),
        }
    }

    /// JavaScript's `length` of a parameter list: the parameters before the
    /// first with a default, the rest not counted. A parameter TypeScript
    /// marks optional counts, since what runs has no such mark.
    pub(in crate::build) fn js_length(params: &FormalParameters<'_>) -> u32 {
        params.items.iter().take_while(|p| p.initializer.is_none()).count() as u32
    }

    /// What `f.name`, `f.length` and the printer read of the function whose
    /// code is `symbol`.
    pub(in crate::build) fn record_fn_meta(&mut self, symbol: &str, name: &str, length: u32, kind: super::FnKind, base: Option<&str>) {
        let name = self.intern(name);
        let base = base.map(|b| self.intern(b));
        self.fn_meta.insert(symbol.trim_start_matches('@').to_string(), super::FnMeta { name, length, kind, base });
    }

    pub(in crate::build) fn fn_kind(is_async: bool, generator: bool) -> super::FnKind {
        match (is_async, generator) {
            (false, false) => super::FnKind::Plain,
            (true, false) => super::FnKind::Async,
            (false, true) => super::FnKind::Generator,
            (true, true) => super::FnKind::AsyncGenerator,
        }
    }

    pub(in crate::build) fn lambda(
        &mut self,
        node: NodeId,
        params: &'a FormalParameters<'a>,
        body: LamBody<'a>,
        span: Span,
    ) -> R<(RValue, Ty, Repr)> {
        let Some(mut lam) = self.a.lambdas.get(&(self.scope, node)).cloned() else {
            return err(self.file, span, "this function value is not supported yet in the MIR builder");
        };
        // An arrow in a method called with no receiver has that method's
        // `this`, which is `undefined`: its body is built the way the method's
        // `.detached` variant is, under a name of its own beside the one the
        // method's ordinary body builds.
        let detached = self.detached && lam.captures_this.is_some();
        if detached {
            lam.ll_name = format!("{}.detached", lam.ll_name);
        }
        let kind = Self::fn_kind(lam.is_async, lam.function_kind == crate::ty::FunctionKind::Generator);
        // The arrow the loader wrote for a builtin held as a value is that
        // builtin to a program, so it answers the builtin's own name and
        // `length` rather than the binding's.
        let forwarded = match body {
            LamBody::Expr(e) => crate::loader::forwarded_callee(params, e),
            LamBody::Block(_) => None,
        };
        match forwarded {
            Some((surface, name)) => {
                let length = crate::api::lengths::builtin_length(surface, name)
                    .or_else(|| crate::loader::forwarded_arity(surface, name).map(|a| a.required as u32))
                    .unwrap_or(0);
                self.record_fn_meta(&lam.ll_name, name, length, kind, None);
            }
            None => {
                let js_name = self.function_js_name(node);
                self.record_fn_meta(&lam.ll_name, &js_name, Self::js_length(params), kind, None);
            }
        }

        // A member of a family is a closure over the family's environment,
        // which whoever is building the family has laid out already. A named
        // function expression that refers to itself forms a one-member family
        // of its own so its environment carries the founder slot ahead of its
        // captures.
        let func = lam.ll_name.trim_start_matches('@').to_string();
        let family = self.family.take();
        let self_refs = if family.is_none() {
            self.a.family_refs.get(&(self.scope, node)).cloned().filter(|r| !r.is_empty())
        } else {
            None
        };
        let (env_shape, mut env_values) = match &family {
            Some(family) => (family.env_shape, Vec::new()),
            None => self.capture_environment(
                &lam.captures, lam.captures_this.as_ref(), lam.captures_arguments, false, span,
            )?,
        };
        let (self_family, closure_kind) = if let Some(refs) = self_refs {
            let head = crate::mir::FAMILY_HEAD as usize + 2;
            let raw = || crate::mir::EnvSlot { ll: "ptr", ty: Ty::Undef, cell: false };
            let slots = &mut self.envs[env_shape as usize];
            for _ in 0..head {
                slots.insert(0, raw());
            }
            let mut prefix = vec![Operand::Const(Const::Undef); head - 1];
            prefix.push(Operand::Const(Const::Global("ts_family_env_drop")));
            prefix.extend(env_values);
            env_values = prefix;
            self.used_rt.insert("ts_family_env_drop");
            let fam = std::rc::Rc::new(Family {
                env_shape,
                members: vec![FamilyMember {
                    sym: refs[0],
                    func: func.clone(),
                    kind: lam.function_kind,
                }],
                captures: lam.captures.clone(),
            });
            (Some((fam, refs)), ClosureKind::Founder)
        } else {
            (None, ClosureKind::Fresh)
        };

        let fresh = self.lifted.insert(lam.ll_name.clone());
        // An `async` lambda is a coroutine like an `async function`: the body
        // is a state machine over a heap frame and the name a caller reaches is
        // a spawner that fills that frame in and hands back the promise. Its
        // frame carries the environment in slot zero and the parameters after
        // it, so the body reads all of them the same way.
        let frame = (fresh && (lam.is_async || lam.is_generator)).then(|| {
            let f = self.frames.len() as u32;
            // An `async` body runs to its first `await` inside the call
            // and takes what it captured there. A generator's body waits
            // for its first `next()`, so its frame keeps the environment.
            let kept = lam.is_generator.then_some(env_shape);
            let mut slots = vec![FrameSlot { ll: "ptr", ty: Ty::Undef, cell: false, env: kept }];
            // A method's receiver, between the environment and the
            // parameters, which is where the call hands it over.
            if let Some(t) = &lam.this_param {
                slots.push(FrameSlot { ll: t.ll_held(Repr::F64), ty: t.clone(), cell: false, env: None });
            }
            for (i, t) in lam.params.iter().enumerate() {
                let r = lam.param_repr.get(i).copied().unwrap_or(Repr::F64);
                slots.push(FrameSlot { ll: t.ll_held(r), ty: t.clone(), cell: false, env: None });
            }
            self.frames.push(slots);
            f
        });

        if fresh {
            let saved = self.swap_out();
            self.detached = detached;
            // A nested function is not the replacer, whatever it is nested in.
            let replacer = std::mem::replace(&mut self.json_replacer_body, self.a.json_replacers.contains(&node));
            let answering = std::mem::replace(&mut self.json_answering, false);
            let named = match (&family, self_family) {
                (Some(family), _) => {
                    let named = self.a.family_refs.get(&(self.scope, node)).cloned().unwrap_or_default();
                    Some((std::rc::Rc::clone(family), named))
                }
                (None, Some(self_fam)) => Some(self_fam),
                (None, None) => None,
            };
            let built = self.build_lambda_body(&lam, env_shape, params, body, frame, named);
            self.json_replacer_body = replacer;
            self.json_answering = answering;
            self.swap_in(saved);
            // A lambda is a body of its own, so one that is refused is written
            // down and the function it sits in is built past it: the closure
            // below names a body nothing emitted, in a build that emits
            // nothing.
            match built {
                Ok(lifted) => self.extra.push(lifted),
                Err(e) => self.record(e),
            }
        }

        if let Some(frame) = frame {
            let saved = self.swap_out();
            let spawner = self.build_lambda_spawner(&lam, frame, env_shape);
            self.swap_in(saved);
            self.extra.push(spawner?);
        }
        let ret = lam.call_result();

        let mut sig = crate::ty::FnTy::with_rest(lam.params.clone(), ret, lam.min_args, lam.rest);
        sig.this_param = lam.this_param.clone().map(Arc::new);
        let ty = Ty::Fn(Arc::new(sig));
        Ok((
            RValue::Closure {
                func,
                env: env_values,
                env_shape,
                kind: closure_kind,
                function_kind: lam.function_kind,
            },
            ty,
            Repr::F64,
        ))
    }

    /// The receiver parameter of a method body, and the local `this` reads:
    /// the object arrives as whatever it is, and a body that reads it
    /// through a view finds the view's table from the object's own
    /// header, so a method copied into any object that has the members
    /// reads that object. A class receiver is the pointer itself.
    ///
    /// Declared with the parameters, ahead of the entry block; the view is
    /// taken in `receiver_view` once there is a block to write it in.
    pub(in crate::build) fn receiver_param(&mut self, this: &Ty) -> (Option<LocalId>, Option<(LocalId, u32)>) {
        match this.inner() {
            Ty::Iface(view) => {
                let raw = self.body.new_local(Ty::Undef, Repr::F64, Some("this.raw".into()));
                self.body.params.push(raw);
                (None, Some((raw, *view)))
            }
            _ => {
                let l = self.body.new_local(this.clone(), Repr::F64, Some("this".into()));
                self.body.params.push(l);
                (Some(l), None)
            }
        }
    }

    /// The other half: `this` read through its view, in the entry block,
    /// after every parameter has been declared.
    pub(in crate::build) fn receiver_view(&mut self, this: &Ty, raw: LocalId, view: u32) -> LocalId {
        self.ensure_views(view);
        let l = self.body.new_local(this.clone(), Repr::F64, Some("this".into()));
        self.emit(StmtKind::Assign(
            Place::Local(l),
            RValue::ViewOf { value: Operand::Copy(Place::Local(raw)), view },
        ));
        l
    }

    /// Allocate one layout and collect its captured values. A class factory
    /// uses the same cells and ownership as a lambda; its leading slot is a
    /// non-owning reference to its constructor closure.
    pub(in crate::build) fn capture_environment(
        &mut self,
        captures: &[SymbolId],
        captures_this: Option<&Ty>,
        captures_arguments: bool,
        self_slot: bool,
        span: Span,
    ) -> R<(u32, Vec<Operand>)> {
        let layout = self.capture_layout(captures, captures_this, captures_arguments, self_slot);
        let values = self.capture_values(captures, captures_this, captures_arguments, self_slot, span)?;
        Ok((layout, values))
    }

    pub(in crate::build) fn capture_layout(
        &mut self, captures: &[SymbolId], captures_this: Option<&Ty>,
        captures_arguments: bool, self_slot: bool,
    ) -> u32 {
        // The environment layout is one slot per capture, each held in the
        // widest form so the lambda's view does not depend on the frame's.
        let env_shape = self.envs.len() as u32;
        let mut slots: Vec<crate::mir::EnvSlot> =
            captures
                .iter()
                .map(|sym| {
                    let ty = self.var_ty(*sym);
                    if self.a.boxed.contains(sym) {
                        // The slot holds the cell, not the value: the lambda
                        // and the frame both write through it.
                        crate::mir::EnvSlot { ll: "ptr", ty, cell: true }
                    } else if ty.is_num() {
                        crate::mir::EnvSlot { ll: "double", ty: Ty::Num, cell: false }
                    } else {
                        crate::mir::EnvSlot { ll: ty.ll_held(Repr::F64), ty, cell: false }
                    }
                })
                .collect();
        // The receiver rides in a slot after the captures, so an arrow written
        // in a method reads `this` from where it was written rather than from
        // however it is eventually called.
        if let Some(t) = captures_this {
            slots.push(crate::mir::EnvSlot { ll: "ptr", ty: t.clone(), cell: false });
        }
        // `arguments` after it, and for the same reason: an arrow has none of
        // its own, so the array the enclosing function built travels with the
        // closure.
        if captures_arguments {
            slots.push(crate::mir::EnvSlot { ll: "ptr", ty: Ty::Arguments, cell: false });
        }
        if self_slot {
            slots.insert(0, crate::mir::EnvSlot { ll: "ptr", ty: Ty::Undef, cell: false });
        }
        self.envs.push(slots);

        env_shape
    }

    pub(in crate::build) fn capture_values(
        &mut self, captures: &[SymbolId], captures_this: Option<&Ty>,
        captures_arguments: bool, self_slot: bool, span: Span,
    ) -> R<Vec<Operand>> {
        // Read each capture out of the enclosing frame before the state swap.
        let mut env_values = Vec::new();
        for sym in captures {
            if let Some((name, ty, repr)) = self.globals.get(sym).cloned() {
                let v = self.into_temp(RValue::Load(Place::Global(name)), ty.clone(), repr);
                let widened = self.coerce(v, ty, repr, Repr::F64);
                env_values.push(widened);
                continue;
            }
            // A binding declared below this closure has no local yet. It gets
            // its cell here, empty, and the declaration stores into it.
            if !self.vars.contains_key(sym) && self.a.late_bound.contains(sym) {
                self.early_cell(*sym);
            }
            let Some(&l) = self.vars.get(sym) else {
                return err(self.file, span, "a capture from an enclosing scope is not supported yet in the MIR builder");
            };
            let ty = self.body.ty_of(l).clone();
            let repr = self.body.repr_of(l);
            // A captured, assigned variable lives in a heap cell shared with
            // the frame, so what travels is the cell and not a copy.
            let o = if self.body.locals[l as usize].boxed {
                Operand::Copy(Place::Local(l))
            } else {
                let v = Operand::Copy(Place::Local(l));
                // The slot holds the binding as its type says, which a local
                // can be wider than: a parameter with a default is held as
                // what the caller may pass and read as what the default
                // leaves.
                let slot = self.var_ty(*sym);
                if slot != ty && !slot.is_num() {
                    let (rv, t, r) = self.convert(RValue::Use(v), ty, repr, &slot, Repr::F64);
                    self.materialise(rv, t, r)
                } else {
                    self.coerce(v, ty, repr, Repr::F64)
                }
            };
            env_values.push(o);
        }
        // The receiver, taken from the frame this lambda is written in. A
        // lifted body cannot reach it any other way, and a method building a
        // closure is the only place it is there to take.
        if captures_this.is_some() {
            match self.this_local {
                Some(l) => env_values.push(Operand::Copy(Place::Local(l))),
                None => {
                    return err(self.file, span, "`this` outside a method");
                }
            }
        }
        if captures_arguments {
            match self.ensure_arguments_local()? {
                Some(l) => env_values.push(Operand::Copy(Place::Local(l))),
                None => {
                    return err(
                        self.file,
                        span,
                        "`arguments` is the arguments a `function` was called with, and \
                         nothing around this one has any",
                    );
                }
            }
        }

        if self_slot {
            env_values.insert(0, Operand::Const(Const::Undef));
        }
        Ok(env_values)
    }

    pub(in crate::build) fn bind_environment(
        &mut self, captures: &[SymbolId], env: LocalId, env_shape: u32, offset: usize,
    ) {
        let slots: Vec<(SymbolId, u32)> =
            captures.iter().enumerate().map(|(i, sym)| (*sym, (i + offset) as u32)).collect();
        self.bind_environment_at(&slots, env, env_shape);
    }

    /// What a member of a family reads out of the family's environment: its
    /// own captures, each at the index the family gave it, and each other
    /// member it names, as the closure that member is.
    fn bind_family(&mut self, lam: &crate::infer::Lambda, family: &Family, named: &[SymbolId], env: LocalId) -> R<()> {
        let mut slots = Vec::new();
        for sym in &lam.captures {
            let Some(slot) = family.capture_slot(*sym) else {
                return err(self.file, Span::default(), "a function's capture is missing from its family's environment");
            };
            slots.push((*sym, slot));
        }
        self.bind_environment_at(&slots, env, family.env_shape);
        for sym in named {
            let Some(member) = family.members.iter().find(|m| m.sym == *sym) else {
                return err(
                    self.file,
                    Span::default(),
                    format!(
                        "`{}` is declared in another statement list than the function naming it, \
                         which is not built",
                        self.graph.symbol_name(*sym)
                    ),
                );
            };
            let ty = self.var_ty(*sym);
            let repr = self.var_repr(*sym);
            let read = RValue::Member {
                of: Operand::Copy(Place::Local(env)),
                through: false,
                slot: family.member_slot(*sym).unwrap_or(0),
                env_shape: family.env_shape,
                func: member.func.clone(),
                function_kind: member.kind,
            };
            let l = self.body.new_local(ty.clone(), repr, Some(self.graph.symbol_name(*sym).to_string()));
            // A member some closure holds by its cell is a cell to every
            // closure written in this body too, so it is one here.
            if self.a.boxed.contains(sym) {
                let held = self.into_temp(read, ty, repr);
                self.body.locals[l as usize].boxed = true;
                self.body.locals[l as usize].cell = true;
                self.emit(StmtKind::Assign(Place::Local(l), RValue::NewCell(held)));
            } else {
                self.emit(StmtKind::Assign(Place::Local(l), read));
            }
            self.vars.insert(*sym, l);
        }
        Ok(())
    }

    /// Every function declared in this statement list that is a member of a
    /// family, bound ahead of the statement its family can first be made at.
    ///
    /// A declaration is hoisted, so a member is good from the top of the list.
    /// What it captured by value is not: a `const` the list declares has no
    /// value until its statement has run, so a family is made after the last
    /// of those, which is the earliest a call into it could have run in
    /// JavaScript without a `ReferenceError`.
    pub(in crate::build) fn plan_families(&mut self, stmts: &'a [Statement<'a>]) -> R<Vec<(usize, Vec<&'a Function<'a>>)>> {
        let mut found: Vec<(&'a Function<'a>, SymbolId)> = Vec::new();
        for st in stmts {
            let Statement::FunctionDeclaration(f) = st else { continue };
            let Some(sym) = f.id.as_ref().and_then(|id| self.sym_of(id)) else { continue };
            if self.a.family_refs.contains_key(&(self.scope, f.node_id())) {
                found.push((f, sym));
            }
        }
        if found.is_empty() {
            return Ok(Vec::new());
        }
        // The members that name one another, transitively, are one family.
        let mut group: Vec<usize> = (0..found.len()).collect();
        let mut changed = true;
        while changed {
            changed = false;
            for (i, (f, _)) in found.iter().enumerate() {
                let named = self.a.family_refs.get(&(self.scope, f.node_id())).cloned().unwrap_or_default();
                for other in named {
                    let Some(j) = found.iter().position(|(_, s)| *s == other) else { continue };
                    let low = group[i].min(group[j]);
                    if group[i] != low || group[j] != low {
                        let (a, b) = (group[i], group[j]);
                        group.iter_mut().filter(|g| **g == a || **g == b).for_each(|g| *g = low);
                        changed = true;
                    }
                }
            }
        }
        let unit = self.graph.unit(self.file);
        let scoping = unit.semantic.scoping();
        let declared_at = |sym: SymbolId| -> Option<usize> {
            let local = sym.index().checked_sub(unit.sym_base)?;
            if local >= scoping.symbols_len() {
                return None;
            }
            let at = scoping.symbol_span(oxc_semantic::SymbolId::from_usize(local));
            stmts.iter().position(|st| st.span().start <= at.start && at.end <= st.span().end)
        };
        let mut out: Vec<(usize, Vec<&'a Function<'a>>)> = Vec::new();
        let mut seen: Vec<usize> = Vec::new();
        for &g in &group {
            if seen.contains(&g) {
                continue;
            }
            seen.push(g);
            let members: Vec<&'a Function<'a>> =
                found.iter().enumerate().filter(|(i, _)| group[*i] == g).map(|(_, (f, _))| *f).collect();
            let mut at = 0;
            for f in &members {
                let Some(lam) = self.a.lambdas.get(&(self.scope, f.node_id())) else { continue };
                for c in &lam.captures {
                    if let Some(i) = declared_at(*c) {
                        at = at.max(i + 1);
                    }
                }
            }
            // And no later than the first statement that names one of them
            // from outside: the name is good from the top of the list, and
            // what a member captured that the list declares below that
            // statement is in a cell the declaration fills.
            let spans: Vec<Span> = members.iter().map(|f| f.span).collect();
            for f in &members {
                let Some(local) = f.id.as_ref().and_then(|id| id.symbol_id.get()) else { continue };
                for reference in scoping.get_resolved_references(local) {
                    let named = unit.semantic.nodes().kind(reference.node_id()).span();
                    if spans.iter().any(|body| body.start <= named.start && named.end <= body.end) {
                        continue;
                    }
                    if let Some(i) = stmts.iter().position(|st| st.span().start <= named.start && named.end <= st.span().end) {
                        at = at.min(i);
                    }
                }
            }
            out.push((at, members));
        }
        Ok(out)
    }

    /// One family, made: the environment, and each member's closure over it
    /// bound to its name.
    pub(in crate::build) fn found_family(&mut self, members: &[&'a Function<'a>]) -> R<()> {
        let mut captures: Vec<SymbolId> = Vec::new();
        let mut laid = Vec::new();
        for f in members {
            let (Some(body), Some(id)) = (&f.body, &f.id) else {
                return err(self.file, f.span, "a nested function needs a body and a name");
            };
            let Some(sym) = self.sym_of(id) else {
                return err(self.file, f.span, "a nested function needs a binding");
            };
            let Some(lam) = self.a.lambdas.get(&(self.scope, f.node_id())).cloned() else {
                return err(self.file, f.span, "this function value is not supported yet in the MIR builder");
            };
            if lam.captures_this.is_some() || lam.captures_arguments {
                return err(
                    self.file,
                    f.span,
                    format!(
                        "`{}` reads the `this` or the `arguments` of the function around it, which a \
                         function declared in a body does not have",
                        id.name
                    ),
                );
            }
            for c in &lam.captures {
                if !captures.contains(c) {
                    captures.push(*c);
                }
            }
            laid.push((*f, body, sym, lam));
        }
        // The head, a slot a member and the mark, none of them counted, and
        // then the captures as any environment lays them out.
        let env_shape = self.capture_layout(&captures, None, false, false);
        let raw = || crate::mir::EnvSlot { ll: "ptr", ty: Ty::Undef, cell: false };
        let head = crate::mir::FAMILY_HEAD as usize + laid.len() + 1;
        let slots = &mut self.envs[env_shape as usize];
        for _ in 0..head {
            slots.insert(0, raw());
        }
        let mut values = vec![Operand::Const(Const::Undef); head - 1];
        values.push(Operand::Const(Const::Global("ts_family_env_drop")));
        self.used_rt.insert("ts_family_env_drop");
        let span = laid[0].0.span;
        values.extend(self.capture_values(&captures, None, false, false, span)?);
        let family = std::rc::Rc::new(Family {
            env_shape,
            members: laid
                .iter()
                .map(|(_, _, sym, lam)| FamilyMember {
                    sym: *sym,
                    func: lam.ll_name.trim_start_matches('@').to_string(),
                    kind: lam.function_kind,
                })
                .collect(),
            captures,
        });
        let mut founder: Option<Operand> = None;
        for (i, (f, body, sym, lam)) in laid.iter().enumerate() {
            let ty = self.var_ty(*sym);
            let repr = self.var_repr(*sym);
            let name = f.id.as_ref().map_or(String::new(), |id| id.name.to_string());
            // A member a closure above the family names is held in a cell,
            // the one that closure already took where it was made first.
            let (local, early) = self.declared_local(*sym, &name);
            let shared = self.body.locals[local as usize].boxed;
            if !early {
                self.emit(StmtKind::StorageLive(local));
                if shared {
                    self.emit(StmtKind::Assign(Place::Local(local), RValue::NewCell(zero_of(&ty, repr))));
                }
            }
            self.family = Some(std::rc::Rc::clone(&family));
            let (_, t, r) = self.lambda(f.node_id(), &f.params, LamBody::Block(body), f.span)?;
            // Each body this one was compiled again as, for a call that
            // handed it a wider layout. They are called with the environment
            // of the closure made here, so each is a member the same way and
            // has to have captured and named what the declaration did.
            let instances = self.a.local_instances.get(&(self.scope, *sym)).cloned().unwrap_or_default();
            let declared = self.a.family_refs.get(&(self.scope, f.node_id())).cloned();
            for s in instances {
                let same = self.a.lambdas.get(&(s, f.node_id())).is_some_and(|l| l.captures == lam.captures)
                    && self.a.family_refs.get(&(s, f.node_id())).cloned() == declared;
                if !same {
                    return err(
                        self.file,
                        f.span,
                        format!(
                            "an instance of `{}` captures what its declaration does not, so it cannot \
                             share its environment",
                            self.graph.symbol_name(*sym)
                        ),
                    );
                }
                let outer = std::mem::replace(&mut self.scope, s);
                self.family = Some(std::rc::Rc::clone(&family));
                let built = self.lambda(f.node_id(), &f.params, LamBody::Block(body), f.span);
                self.scope = outer;
                built?;
            }
            let func = family.members[i].func.clone();
            let rv = match &founder {
                None => RValue::Closure {
                    func,
                    env: std::mem::take(&mut values),
                    env_shape,
                    kind: ClosureKind::Founder,
                    function_kind: lam.function_kind,
                },
                Some(first) => RValue::Member {
                    of: first.clone(),
                    through: true,
                    slot: crate::mir::FAMILY_HEAD + i as u32,
                    env_shape,
                    func,
                    function_kind: lam.function_kind,
                },
            };
            let made = self.into_temp(rv, t.clone(), r);
            founder.get_or_insert_with(|| made.clone());
            let (rv, _, _) = self.convert(RValue::Use(made), t, r, &ty, repr);
            let dest = if shared { Place::Cell(local) } else { Place::Local(local) };
            self.emit(StmtKind::Assign(dest, rv));
        }
        Ok(())
    }

    /// The cell of a binding captured above its declaration, made where the
    /// first closure to capture it is.
    fn early_cell(&mut self, sym: SymbolId) -> LocalId {
        let ty = self.var_ty(sym);
        let repr = self.var_repr(sym);
        let l = self.body.new_local(ty.clone(), repr, Some(self.graph.symbol_name(sym).to_string()));
        self.body.locals[l as usize].boxed = true;
        self.body.locals[l as usize].cell = true;
        self.emit(StmtKind::StorageLive(l));
        self.emit(StmtKind::Assign(Place::Local(l), RValue::NewCell(zero_of(&ty, repr))));
        self.vars.insert(sym, l);
        self.early_cells.insert(sym, l);
        l
    }

    /// The local a declaration binds: the cell a closure above it already
    /// captured, where one did, and otherwise a new one, with its cell made
    /// where the binding is one a closure shares.
    pub(in crate::build) fn declared_local(&mut self, sym: SymbolId, name: &str) -> (LocalId, bool) {
        if let Some(l) = self.early_cells.remove(&sym) {
            return (l, true);
        }
        let ty = self.var_ty(sym);
        let repr = self.var_repr(sym);
        let l = self.body.new_local(ty, repr, Some(name.to_string()));
        let boxed = self.a.boxed.contains(&sym);
        self.body.locals[l as usize].boxed = boxed;
        self.body.locals[l as usize].cell = boxed;
        self.vars.insert(sym, l);
        (l, false)
    }

    /// Captures read out of an environment at the slots given.
    pub(in crate::build) fn bind_environment_at(&mut self, slots: &[(SymbolId, u32)], env: LocalId, env_shape: u32) {
        // Captures are read out of the environment into ordinary locals, so
        // the rest of the body does not have to know where they came from.
        for (sym, index) in slots {
            let ty = self.var_ty(*sym);
            let repr = self.var_repr(*sym);
            let boxed = self.a.boxed.contains(sym);
            // Under the name the program wrote, which the IR is easier to read
            // for and which a message about a capture needs: without it
            // `ferrits:parallel` could say a slice was writing a shared cell and
            // not which one.
            let named = Some(self.graph.symbol_name(*sym).to_string());
            let l = self.body.new_local(ty.clone(), repr, named);
            self.body.locals[l as usize].boxed = boxed;
            self.body.locals[l as usize].cell = boxed;
            let read = RValue::Load(Place::Field {
                base: env,
                index: *index,
                owner: FieldOwner::Env(env_shape),
            });
            // Every captured slot is held in the widest form, so a number
            // arrives as a double and narrows here. Anything else is already
            // what the body wants: reading it into a number first put a
            // pointer in a slot holding a double.
            let rv = if boxed || !ty.is_num() {
                read
            } else {
                let v = self.into_temp(read, Ty::Num, Repr::F64);
                let (c, _, _) = self.convert(RValue::Use(v), Ty::Num, Repr::F64, &ty, repr);
                c
            };
            self.emit(StmtKind::Assign(Place::Local(l), rv));
            self.vars.insert(*sym, l);
        }

    }

    /// The spawner half of an `async` lambda: the name a caller reaches.
    ///
    /// The same shape `spawner_for` builds for a named `async function`, with
    /// the environment taking slot zero the way a method's receiver does.
    fn build_lambda_spawner(&mut self, lam: &crate::infer::Lambda, frame: u32, env_shape: u32) -> R<Body> {
        // A generator hands back the suspended state machine, and an async
        // generator one whose every step is a promise.
        let (helper, held) = match (lam.is_generator, lam.is_async) {
            (true, false) => ("ts_gen_new", lam.yields.clone()),
            (true, true) => ("ts_agen_new", lam.yields.clone()),
            (false, _) => ("ts_spawn", lam.ret.clone()),
        };
        let out = lam.call_result();
        self.body = Body::new(
            lam.ll_name.trim_start_matches('@').to_string(),
            (out.clone(), Repr::F64),
        );
        // A closure's entry, so it is declared under the closure ABI: the
        // environment, the parameters, and the count the caller wrote. It
        // was declared without the count once, and a native call never
        // noticed; a WebAssembly `call_indirect` did.
        self.body.env_shape = Some(env_shape);
        self.vars.clear();
        let env = self.body.new_local(Ty::Undef, Repr::F64, Some("env".into()));
        self.body.params.push(env);
        let mut args = vec![env];
        // The receiver a method written in a literal is called with. Every
        // caller passes it, so an entry declared without one read its first
        // parameter out of the receiver's slot, and a WebAssembly call of it
        // trapped on the signature.
        let mut pending_this = None;
        if let Some(t) = &lam.this_param {
            let (l, pending) = self.receiver_param(t);
            let slot = l.or(pending.map(|(raw, _)| raw)).expect("a receiver is a local or a raw one");
            pending_this = pending.map(|p| (t.clone(), p, args.len()));
            args.push(slot);
        }
        for (i, t) in lam.params.iter().enumerate() {
            let r = lam.param_repr.get(i).copied().unwrap_or(Repr::F64);
            let l = self.body.new_local(t.clone(), r, None);
            self.body.params.push(l);
            args.push(l);
        }
        let entry = self.fresh();
        self.reachable.clear();
        self.start_entry(entry);
        if let Some((t, (raw, view), at)) = pending_this {
            args[at] = self.receiver_view(&t, raw, view);
        }
        if lam.rest && lam.spread_rest.is_none() {
            let at = args.len() - 1;
            args[at] = self.spawned_rest(args[at]);
        }

        let fr = self.into_temp(
            RValue::Call {
                func: Callee::Runtime("ts_alloc"),
                args: vec![Operand::Const(Const::FrameSize(frame))],
            },
            Ty::Undef,
            Repr::F64,
        );
        self.used_rt.insert("ts_alloc");
        let Some(frl) = fr.local() else {
            return err(self.file, Span::default(), "the lambda frame needs a local");
        };
        for (i, &a) in args.iter().enumerate() {
            self.emit(StmtKind::Assign(
                Place::Field { base: frl, index: i as u32, owner: FieldOwner::Frame(frame) },
                RValue::Use(Operand::Copy(Place::Local(a))),
            ));
        }
        // The reference the frame's release gives back.
        if lam.is_generator {
            let kept = self.rt_call("ts_obj_dup", vec![Operand::Copy(Place::Local(env))], Ty::Void, Repr::Int);
            self.emit(StmtKind::Eval(kept));
        }
        self.used_rt.insert(helper);
        let call = self.rt_call(
            helper,
            vec![
                Operand::Const(Const::FnRef(format!(
                    "{}.body",
                    lam.ll_name.trim_start_matches('@')
                ))),
                fr,
                Operand::Const(Const::FnRef(format!("ts.drop.Frame.{frame}"))),
                Operand::Const(Const::ValueOps(held)),
            ],
            out.clone(),
            Repr::F64,
        );
        let promise = self.into_temp(call, out, Repr::F64);
        self.terminate(Term::Return(Some(promise)));
        Ok(std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int))))
    }

    /// What a lifted body reads out of its environment, ahead of its
    /// parameters: a default may read a capture, as `(io = pooled) => ...`
    /// does, so the captures are bound before any default is applied.
    fn bind_captured(
        &mut self,
        lam: &crate::infer::Lambda,
        env: LocalId,
        env_shape: u32,
        family: Option<&(std::rc::Rc<Family>, Vec<SymbolId>)>,
    ) -> R<()> {
        let base = family.map_or(0, |(f, _)| f.captures_at() as usize);
        // The receiver, out of the slot after the captures, into the local
        // `this` reads from. Set before the captures so a body that reads both
        // sees them in the order the environment holds them.
        if let Some(t) = &lam.captures_this {
            let l = self.body.new_local(t.clone(), Repr::F64, Some("this".into()));
            self.emit(StmtKind::Assign(
                Place::Local(l),
                RValue::Load(Place::Field {
                    base: env,
                    index: (base + lam.captures.len()) as u32,
                    owner: FieldOwner::Env(env_shape),
                }),
            ));
            self.this_local = Some(l);
        }
        // And `arguments` out of the slot after that, for the arrow that reads
        // the enclosing function's.
        if lam.captures_arguments {
            let l = self.body.new_local(Ty::Arguments, Repr::F64, Some("arguments".into()));
            self.emit(StmtKind::Assign(
                Place::Local(l),
                RValue::Load(Place::Field {
                    base: env,
                    index: (base + lam.captures.len() + usize::from(lam.captures_this.is_some())) as u32,
                    owner: FieldOwner::Env(env_shape),
                }),
            ));
            self.arguments_local = Some(l);
        }

        match family {
            None => self.bind_environment(&lam.captures, env, env_shape, 0),
            Some((family, named)) => self.bind_family(lam, family, named, env)?,
        }
        Ok(())

    }

    fn build_lambda_body(
        &mut self,
        lam: &crate::infer::Lambda,
        env_shape: u32,
        params: &'a FormalParameters<'a>,
        body: LamBody<'a>,
        frame: Option<u32>,
        family: Option<(std::rc::Rc<Family>, Vec<SymbolId>)>,
    ) -> R<Body> {
        let name = lam.ll_name.trim_start_matches('@').to_string();
        self.arguments_local = None;
        self.lazy_arguments = None;
        let env;
        match frame {
            // A coroutine takes its frame and reads everything out of it.
            Some(f) => {
                let mut param_lls = vec!["ptr"];
                if let Some(t) = &lam.this_param {
                    param_lls.push(t.ll_repr(Repr::F64));
                }
                let shift = 1 + usize::from(lam.this_param.is_some());
                for (i, t) in lam.params.iter().enumerate() {
                    param_lls.push(t.ll_repr(lam.param_repr.get(i).copied().unwrap_or(Repr::F64)));
                }
                self.body = Body::new(format!("{name}.body"), (lam.ret.clone(), lam.ret_repr));
                self.body.is_async = lam.is_async;
                self.body.is_generator = lam.is_generator;
                self.body.yields = lam.is_generator.then(|| lam.yields.clone());
                self.body.coroutine = Some(Coroutine { frame: f, param_lls, state_slot: None });
                self.body.env_shape = Some(env_shape);
                let fr = self.body.new_local(Ty::Undef, Repr::F64, Some("frame".into()));
                self.body.params.push(fr);
                let entry = self.fresh();
                self.reachable.clear();
                self.start_entry(entry);
                env = self.body.new_local(Ty::Undef, Repr::F64, Some("env".into()));
                self.emit(StmtKind::Assign(
                    Place::Local(env),
                    RValue::Load(Place::Field { base: fr, index: 0, owner: FieldOwner::Frame(f) }),
                ));
                if let Some(t) = &lam.this_param {
                    let this = self.body.new_local(t.clone(), Repr::F64, Some("this".into()));
                    self.emit(StmtKind::Assign(
                        Place::Local(this),
                        RValue::Load(Place::Field { base: fr, index: 1, owner: FieldOwner::Frame(f) }),
                    ));
                    self.this_local = Some(this);
                }
                self.bind_captured(lam, env, env_shape, family.as_ref())?;
                for (i, p) in params.items.iter().enumerate() {
                    let ty = lam.params.get(i).cloned().unwrap_or(Ty::Void);
                    let repr = lam.param_repr.get(i).copied().unwrap_or(Repr::F64);
                    let read = RValue::Load(Place::Field {
                        base: fr,
                        index: (i + shift) as u32,
                        owner: FieldOwner::Frame(f),
                    });
                    let v = self.into_temp(read, ty.clone(), repr);
                    // Before the binding rather than after it. A coroutine's
                    // parameter is bound at the type the body sees, which for
                    // one with a default is the type without the absence in
                    // it, so the conversion that binding does is `fptosi` over
                    // the very NaN the test is looking for. Testing the value
                    // as it arrives is the only place it is still there.
                    let v = match &p.initializer {
                        Some(init) => self.default_applied(v, init, &ty, repr)?,
                        None => v,
                    };
                    let (v, bind_ty, bind_repr) = self.narrow_checked_param(&p.pattern, v, ty, repr)?;
                    self.bind_pattern(&p.pattern, v, &bind_ty, bind_repr)?;
                }
                if let (Some(rest), Some(count)) = (&params.rest, lam.spread_rest) {
                    let from = params.items.len();
                    let mut taken = Vec::new();
                    for i in from..from + count {
                        let ty = lam.params.get(i).cloned().unwrap_or(Ty::Void);
                        let repr = lam.param_repr.get(i).copied().unwrap_or(Repr::F64);
                        let read = RValue::Load(Place::Field {
                            base: fr,
                            index: (i + shift) as u32,
                            owner: FieldOwner::Frame(f),
                        });
                        taken.push((self.into_temp(read, ty.clone(), repr), ty, repr));
                    }
                    self.bind_spread_rest(&rest.rest.argument, taken)?;
                } else if let Some(rest) = &params.rest {
                    let i = params.items.len();
                    let ty = lam.params.get(i).cloned().unwrap_or(Ty::Void);
                    let repr = lam.param_repr.get(i).copied().unwrap_or(Repr::F64);
                    let read = RValue::Load(Place::Field {
                        base: fr,
                        index: (i + shift) as u32,
                        owner: FieldOwner::Frame(f),
                    });
                    let v = self.into_temp(read, ty.clone(), repr);
                    self.bind_pattern(&rest.rest.argument, v, &ty, repr)?;
                }
            }
            None => {
                self.body = Body::new(name, (lam.ret.clone(), lam.ret_repr));
                self.body.env_shape = Some(env_shape);

                // The environment is an opaque pointer as far as the body is
                // concerned; only the field reads know its layout.
                env = self.body.new_local(Ty::Undef, Repr::F64, Some("env".into()));
                self.body.params.push(env);
                // The receiver, ahead of the parameters, for a body whose
                // `this` is whatever the call handed over: the object as
                // it is, read through the body's view by its layout number.
                let mut pending_this = None;
                if let Some(t) = &lam.this_param {
                    let (l, pending) = self.receiver_param(t);
                    self.this_local = l;
                    pending_this = pending.map(|p| (t.clone(), p));
                }

                for (i, p) in params.items.iter().enumerate() {
                    let ty = lam.params.get(i).cloned().unwrap_or(Ty::Void);
                    let repr = lam.param_repr.get(i).copied().unwrap_or(Repr::F64);
                    self.bind_param(&p.pattern, p.initializer.as_deref(), ty, repr);
                }
                // The rest, which is a field of its own on the parameter list
                // and so is not one of the items above. Without it the loop
                // below gave the array the call site packed a slot with no
                // name, and the body read `rest` against nothing at all.
                //
                // Not one the position spread over its own parameters: those
                // arrive one by one like any others, unnamed below, and the
                // tuple the body reads is built from them once it starts.
                if let Some(rest) = &params.rest
                    && lam.spread_rest.is_none()
                {
                    let i = params.items.len();
                    let ty = lam.params.get(i).cloned().unwrap_or(Ty::Void);
                    let repr = lam.param_repr.get(i).copied().unwrap_or(Repr::F64);
                    let l = self.bind_param(&rest.rest.argument, None, ty, repr);
                    self.own_rest(&rest.rest.argument, l);
                }
                // A callback routinely ignores trailing parameters and the
                // type it was checked against keeps them, so the lifted
                // function takes them too and gives them no name. The caller
                // and the callee have to agree about the signature, and here
                // the caller is often the runtime, which cannot look at what
                // the source wrote: `write(chunk)` against a sink whose
                // `write` is handed a chunk and a controller is the shape that
                // walks it. The coroutine half was already right, because a
                // spawner's arity comes from the same list this now reads.
                let named = params.items.len()
                    + usize::from(params.rest.is_some() && lam.spread_rest.is_none());
                self.bind_unnamed_params(named, &lam.params, &lam.param_repr);

                // The count the caller wrote, which every closure entry takes
                // last. Reserved here rather than after the entry block,
                // because the emitter reads parameters positionally.
                if lam.reads_arguments {
                    let l = self.body.new_local(Ty::Num, Repr::Int, Some("argc".into()));
                    self.body.params.push(l);
                    self.body.argc = Some(l);
                }

                let entry = self.fresh();
                self.reachable.clear();
                self.start_entry(entry);
                // Read through its view only where the body reads it: a
                // method handed over as a callback is called on whatever
                // object holds it, which need not have that view.
                if let Some((t, (raw, view))) = pending_this
                    && crate::infer::lambda_reads_receiver(&body)
                {
                    let l = self.receiver_view(&t, raw, view);
                    self.this_local = Some(l);
                }
                self.create_param_cells();
                self.flush_param_cells();
                self.unpack_params()?;
                if let (Some(rest), Some(count)) = (&params.rest, lam.spread_rest) {
                    let shift = 1 + usize::from(lam.this_param.is_some());
                    let from = shift + params.items.len();
                    let taken = (0..count)
                        .map(|i| {
                            let at = params.items.len() + i;
                            let ty = lam.params.get(at).cloned().unwrap_or(Ty::Void);
                            let repr = lam.param_repr.get(at).copied().unwrap_or(Repr::F64);
                            (Operand::Copy(Place::Local(self.body.params[from + i])), ty, repr)
                        })
                        .collect();
                    self.bind_spread_rest(&rest.rest.argument, taken)?;
                }
            }
        }
        if lam.reads_arguments
            && let Some(argc) = self.body.argc
        {
            let shift = 1 + usize::from(lam.this_param.is_some());
            let parameters = self.body.params[shift..shift + lam.params.len()].to_vec();
            let synthetic_rest = lam.rest && params.rest.is_none();
            if lam.arguments_length_only || (frame.is_none() && self.params_immutable(params)) {
                self.prepare_lazy_arguments(
                    parameters,
                    lam.rest,
                    argc,
                    lam.arguments_length_only,
                    synthetic_rest,
                );
            } else {
                self.materialize_arguments(&parameters, lam.rest, argc)?;
            }
        }

        if frame.is_none() {
            self.bind_captured(lam, env, env_shape, family.as_ref())?;
            self.parameter_defaults(params, &lam.params, &lam.param_repr)?;
        }

        // A closure's ABI passes every number as a double. Where the fixpoint
        // settled on holding one of them as an integer, the narrowing happens
        // once here rather than at every use, and the parameter's own slot
        // keeps the shape the ABI gave it. A coroutine's parameters arrive
        // through the frame, which already holds them in the body's own shape.
        for (i, p) in params.items.iter().enumerate().take(if frame.is_some() { 0 } else { usize::MAX }) {
            if self.a.checked_param_narrows.contains_key(&binding_pattern_node_id(&p.pattern)) {
                continue;
            }
            let BindingPattern::BindingIdentifier(id) = &p.pattern else { continue };
            let Some(sym) = self.sym_of(id) else { continue };
            let ty = lam.params.get(i).cloned().unwrap_or(Ty::Void);
            let abi = lam.param_repr.get(i).copied().unwrap_or(Repr::F64);
            let want = self.var_repr(sym);
            if !ty.is_num() || want == abi || self.a.boxed.contains(&sym) {
                continue;
            }
            let from = self.vars[&sym];
            let held = self.body.new_local(Ty::Num, want, Some(format!("{}.n", id.name)));
            let (rv, _, _) = self.convert(
                RValue::Use(Operand::Copy(Place::Local(from))),
                Ty::Num,
                abi,
                &Ty::Num,
                want,
            );
            self.emit(StmtKind::Assign(Place::Local(held), rv));
            self.vars.insert(sym, held);
        }

        match body {
            LamBody::Block(fb) => {
                self.scoped(&fb.statements)?;
                // A generator that runs off its end returns nothing, which the
                // step reporting its end reads as `undefined`.
                if lam.ret == Ty::Void || (lam.is_generator && !lam.is_async) {
                    self.terminate(Term::Return(None));
                } else if crate::infer::check::voidable_ret(&lam.ret) {
                    // A declared return that admits the absence is one a body may
                    // fall off the end of, and what it answers there is `undefined`.
                    // An `unreachable` was the terminator instead, so the last `if`
                    // of such a body ran whichever arm the optimiser folded it into.
                    let v = self.into_temp(
                        RValue::Use(Operand::Const(Const::Undef)),
                        lam.ret.clone(),
                        Repr::F64,
                    );
                    self.terminate(Term::Return(Some(v)));
                } else {
                    self.terminate(Term::Unreachable);
                }
            }
            // `x => e` carries the expression directly; its value is the
            // result.
            //
            // A concise body whose declared return is `void` is an expression
            // written for its effect rather than its value: `(done) =>
            // rs.on("close", done)` is one, and so is `() => xs.push(1)`.
            // Returning it from a function nobody reads a result from leaves
            // the value with no owner at all, which is the leak
            // `ExpressionStatement` in `src/build/stmt.rs` records for the same
            // shape and which the block-bodied arm above avoids by returning
            // nothing.
            LamBody::Expr(e) if self.adopts_return(e) => self.return_adopting(e)?,
            LamBody::Expr(e) => {
                if lam.ret == Ty::Void {
                    let (rv, ty, repr) = self.expr(e)?;
                    if crate::mir::rc_managed(&ty) {
                        let o = self.into_temp(rv, ty, repr);
                        self.emit(StmtKind::Eval(RValue::Use(o)));
                    } else {
                        self.emit(StmtKind::Eval(rv));
                    }
                    self.terminate(Term::Return(None));
                } else {
                    self.json_answering = self.json_replacer_body;
                    let answer = self.expr_as(e, &lam.ret.clone(), lam.ret_repr);
                    self.json_answering = false;
                    let (rv, t, r) = answer?;
                    let o = self.materialise(rv, t, r);
                    self.terminate(Term::Return(Some(o)));
                }
            }
        }
        Ok(std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int))))
    }

    pub(in crate::build) fn bind_unnamed_params(&mut self, named: usize, tys: &[Ty], reprs: &[Repr]) {
        for (i, ty) in tys.iter().enumerate().skip(named) {
            let repr = reprs.get(i).copied().unwrap_or(Repr::F64);
            let local = self.body.new_local(ty.clone(), repr, Some(format!("unnamed{i}")));
            self.body.params.push(local);
        }
    }

    fn narrow_checked_param(
        &mut self,
        pattern: &BindingPattern<'a>,
        value: Operand,
        ty: Ty,
        repr: Repr,
    ) -> R<(Operand, Ty, Repr)> {
        if let Some((from_ty, to_ty)) = self
            .a
            .checked_param_narrows
            .get(&binding_pattern_node_id(pattern))
            .cloned()
            && from_ty != to_ty
        {
            let src_ty = if ty != from_ty { ty } else { from_ty };
            if src_ty == to_ty {
                return Ok((value, src_ty, repr));
            }
            let (cv, ct, cr) = if matches!(src_ty.inner(), Ty::Unknown | Ty::Any | Ty::Sum(_))
                && !matches!(to_ty.inner(), Ty::Unknown | Ty::Any)
            {
                self.checked_narrow(RValue::Use(value), src_ty, repr, &to_ty)?
            } else if let Some(plan) = self.asserted(&src_ty, &to_ty)
                && plan != crate::relation::Asserted::Widened
            {
                let to_repr = if to_ty.is_bool() { Repr::Int } else { Repr::F64 };
                let read = self.read_asserted(&plan, value, &src_ty, repr, &to_ty, to_repr)?;
                return Ok((read, to_ty, to_repr));
            } else {
                self.convert(RValue::Use(value), src_ty, repr, &to_ty, Repr::F64)
            };
            let v = self.materialise(cv, ct.clone(), cr);
            return Ok((v, ct, cr));
        }
        Ok((value, ty, repr))
    }

    /// Declare one parameter. A destructured parameter still occupies one slot
    /// in the signature; the names inside it are pulled out of that slot once
    /// the entry block exists.
    pub(in crate::build) fn bind_param(
        &mut self,
        pattern: &'a BindingPattern<'a>,
        init: Option<&'a Expression<'a>>,
        ty: Ty,
        repr: Repr,
    ) -> LocalId {
        if self.a.checked_param_narrows.contains_key(&binding_pattern_node_id(pattern)) {
            let l = self.body.new_local(ty.clone(), repr, None);
            self.body.params.push(l);
            self.param_patterns.push((pattern, init, l, ty, repr));
            return l;
        }
        match pattern {
            BindingPattern::BindingIdentifier(id) => {
                let l = self.body.new_local(ty.clone(), repr, Some(id.name.to_string()));
                self.body.params.push(l);
                if let Some(sym) = self.sym_of(id) {
                    self.vars.insert(sym, l);
                    if self.a.boxed.contains(&sym) {
                        // A captured parameter moves into a cell on entry so
                        // the closure and the frame share one location. The
                        // cell is a local like any other and cannot be
                        // declared here: every parameter has to be declared
                        // before anything else, or a later one stops being the
                        // local its own position names. `(v, ms) => ...` with
                        // `v` captured is enough to reach that.
                        self.param_boxes.push((l, sym, ty, repr));
                    }
                }
                l
            }
            other => {
                let l = self.body.new_local(ty.clone(), repr, None);
                self.body.params.push(l);
                self.param_patterns.push((other, init, l, ty, repr));
                l
            }
        }
    }

    /// Pull the names out of every destructured parameter, once the entry
    /// block exists to hold the loads.
    /// Each destructured parameter taken apart, its default put in its place
    /// first where the argument is `undefined`: the pattern reads what the
    /// default made, so the default cannot wait for `parameter_defaults`.
    pub(in crate::build) fn unpack_params(&mut self) -> R<()> {
        for (pattern, init, l, ty, repr) in std::mem::take(&mut self.param_patterns) {
            let mut ty = ty;
            if let Some(init) = init {
                let held = self.into_temp(RValue::Use(Operand::Copy(Place::Local(l))), ty.clone(), repr);
                let absent = self.is_undefined(held, &ty);
                if !matches!(absent, Operand::Const(Const::Bool(false))) {
                    let (use_default, done) = (self.fresh(), self.fresh());
                    self.terminate(Term::If { cond: absent, then: use_default, else_: done });
                    self.start(use_default);
                    let (rv, _, _) = self.expr_as(init, &ty, repr)?;
                    self.emit(StmtKind::Assign(Place::Local(l), rv));
                    self.terminate(Term::Goto(done));
                    self.start(done);
                }
                if ty.is_opt() && ty.inner().is_ptr() {
                    ty = ty.inner().clone();
                }
            }
            let (val, val_ty, val_repr) =
                self.narrow_checked_param(pattern, Operand::Copy(Place::Local(l)), ty, repr)?;
            self.bind_pattern(pattern, val, &val_ty, val_repr)?;
        }
        Ok(())
    }

    /// The body of an async function. It is an ordinary body whose parameters
    /// arrive in a heap frame instead of registers, and whose return resolves
    /// the promise the spawner already handed the caller.
    pub(in crate::build) fn build_coroutine(
        &mut self,
        sig: &FnSig,
        name: &str,
        params: &'a FormalParameters<'a>,
        fbody: &'a FunctionBody<'a>,
        span: Span,
        self_class: Option<&str>,
        recv_ty: Option<Ty>,
    ) -> R<Body> {
        let frame = self.frames.len() as u32;
        // A receiver travels in the frame like every other argument, and takes
        // slot zero so the declared parameters keep their own order after it.
        //
        // `recv_ty` is what an extension's is: a `number[]` or a `string`
        // rather than a class, `this` there being the value the member was
        // called on. `self_class` still decides `body.self_class`, which is
        // what `super` reads and what an extension has none of.
        let this_ty = recv_ty.or_else(|| self_class.map(|c| Ty::Class(c.to_string())));
        let recv: Vec<(Ty, Repr)> =
            this_ty.clone().map(|t| (t, Repr::F64)).into_iter().collect();
        let mut all: Vec<(Ty, Repr)> = recv
            .iter()
            .cloned()
            .chain(
                sig.params
                    .iter()
                    .cloned()
                    .zip(sig.param_repr.iter().copied().chain(std::iter::repeat(Repr::F64))),
            )
            .collect();
        if sig.takes_argc() { all.push((Ty::Num, Repr::Int)); }
        let param_lls: Vec<&'static str> = all.iter().map(|(t, r)| t.ll_repr(*r)).collect();
        let slots: Vec<FrameSlot> = all
            .iter()
            .map(|(t, r)| FrameSlot { ll: t.ll_held(*r), ty: t.clone(), cell: false, env: None })
            .collect();
        self.frames.push(slots);
        self.frame_of.insert(name.to_string(), frame);

        self.body = Body::new(format!("{name}.body"), (sig.ret.clone(), sig.ret_repr));
        self.body.is_async = sig.is_async;
        self.body.is_generator = sig.is_generator;
        self.body.yields = sig.is_generator.then(|| sig.yields.clone());
        self.body.self_class = self_class.map(|c| c.to_string());
        self.body.coroutine = Some(Coroutine { frame, param_lls, state_slot: None });
        self.vars.clear();
        self.loops.clear();
        self.labels.clear();
        self.unwind.clear();
        self.unwind_entry.clear();
        self.cleanups.clear();
        self.arguments_local = None;
        self.lazy_arguments = None;

        let fr = self.body.new_local(Ty::Undef, Repr::F64, Some("frame".into()));
        self.body.params.push(fr);

        let entry = self.fresh();
        self.reachable.clear();
        self.start_entry(entry);

        let shift = if this_ty.is_some() { 1 } else { 0 };
        if let Some(ty) = this_ty {
            let read = RValue::Load(Place::Field {
                base: fr,
                index: 0,
                owner: FieldOwner::Frame(frame),
            });
            let this = self.body.new_local(ty, Repr::F64, Some("this".into()));
            self.emit(StmtKind::Assign(Place::Local(this), read));
            self.this_local = Some(this);
            if let Some(home) = self.static_home.take() {
                self.bind_static_environment(&home, this, span)?;
            }
        }
        for (i, p) in params.items.iter().enumerate() {
            let ty = sig.params.get(i).cloned().unwrap_or(Ty::Void);
            let repr = sig.param_repr.get(i).copied().unwrap_or(Repr::F64);
            let read = RValue::Load(Place::Field {
                base: fr,
                index: (i + shift) as u32,
                owner: FieldOwner::Frame(frame),
            });
            let v = self.into_temp(read, ty.clone(), repr);
            // Before the binding, for the reason the lambda's coroutine gives
            // above: `function* range(a, b, step = 1)` called with two
            // arguments stepped by nothing and never ended.
            let v = match &p.initializer {
                Some(init) => self.default_applied(v, init, &ty, repr)?,
                None => v,
            };
            let (v, bind_ty, bind_repr) = self.narrow_checked_param(&p.pattern, v, ty, repr)?;
            self.bind_pattern(&p.pattern, v, &bind_ty, bind_repr)?;
        }
        // The rest is a field of its own on the parameter list rather than the
        // last of `items`, so a loop over those alone never bound it. The
        // frame already carries the slot, the spawner filling one per
        // `sig.params`, so what was missing was only the name: an `async`
        // function with a rest read it as "not supported yet in the MIR
        // builder" against a binding nothing had made.
        if let Some(rest) = &params.rest {
            let i = params.items.len();
            let ty = sig.params.get(i).cloned().unwrap_or(Ty::Void);
            let repr = sig.param_repr.get(i).copied().unwrap_or(Repr::F64);
            let read = RValue::Load(Place::Field {
                base: fr,
                index: (i + shift) as u32,
                owner: FieldOwner::Frame(frame),
            });
            let v = self.into_temp(read, ty.clone(), repr);
            self.bind_pattern(&rest.rest.argument, v, &ty, repr)?;
        }

        if sig.reads_arguments {
            let count = self.into_temp(RValue::Load(Place::Field {
                base: fr, index: (sig.params.len() + shift) as u32, owner: FieldOwner::Frame(frame),
            }), Ty::Num, Repr::Int);
            let argc = count.local().expect("a frame count is materialised");
            if sig.arguments_length_only {
                self.prepare_lazy_arguments(Vec::new(), sig.rest, argc, true, false);
            } else {
                let mut parameters = Vec::new();
                for (i, ty) in sig.params.iter().enumerate() {
                    let value = self.into_temp(RValue::Load(Place::Field {
                        base: fr, index: (i + shift) as u32, owner: FieldOwner::Frame(frame),
                    }), ty.clone(), sig.param_repr[i]);
                    parameters.push(value.local().expect("a frame argument is materialised"));
                }
                self.materialize_arguments(&parameters, sig.rest, argc)?;
            }
        }
        self.scoped(&fbody.statements)?;
        self.terminate(Term::Return(None));
        self.this_local = None;
        let _ = span;
        Ok(std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int))))
    }

    /// The spawner half: pack the arguments into a frame, start the coroutine,
    /// and hand back the promise it will settle.
    pub fn build_spawners(&mut self) -> R<Vec<Body>> {
        let mut out = self.each_file(Self::spawners_of)?;
        out.extend(self.build_ext_spawners()?);
        Ok(out)
    }

    fn spawners_of(&mut self, body: &'a [Statement<'a>]) -> R<Vec<Body>> {
        let mut out = Vec::new();
        for t in crate::loader::top_level(body).iter() {
            if let Some(f) = t.as_fn() {
                let Some(id) = &f.id else { continue };
                // An overload signature has no body and is not what runs: the
                // whole set resolves to the implementation's signature, so a
                // set of three declarations asked for three spawners under one
                // name and clang refused the module as a redefinition.
                // `build_functions` skips them for the same reason.
                if f.body.is_none() {
                    continue;
                }
                let Some(sig) = self.fn_sig(id.name.as_str()).cloned() else { continue };
                let built = self.spawner_for(&sig, None, sig.receiver.clone());
                out.extend(self.kept(built).flatten());
                continue;
            }
            let Some((class, name)) = t.as_class() else { continue };
            let Some(cname) = self.class_key(name).cloned() else { continue };
            let Some(info) = self.a.classes.get(&cname).cloned() else { continue };
            for el in &class.body.body {
                let ClassElement::MethodDefinition(m) = el else { continue };
                if m.kind != MethodDefinitionKind::Method || m.value.body.is_none() {
                    continue;
                }
                let Some(mname) = crate::infer::member_name(self.a, &m.key) else { continue };
                let sig = if m.r#static {
                    let key = format!("{cname}.static.{mname}");
                    self.a.fns.get(&key).cloned()
                } else {
                    info.methods.get(&mname).cloned()
                };
                let Some(sig) = sig else { continue };
                // An inherited method belongs to the class that declared it.
                let owned = if m.r#static {
                    sig.ll_name == format!("@ts.{cname}.static.{mname}")
                } else {
                    sig.ll_name == format!("@ts.{cname}.{}", crate::infer::symbolic(&mname))
                };
                if !owned {
                    continue;
                }
                let recv = (!m.r#static).then(|| cname.clone());
                let class = if m.r#static { sig.receiver.clone() } else { None };
                let built = self.spawner_for(&sig, recv.as_deref(), class);
                out.extend(self.kept(built).flatten());
            }
        }
        Ok(out)
    }

    /// What a call with no receiver runs of a method read as a value: its body
    /// again, with every read or write through `this` throwing where node's
    /// does. Asked for by the thunk behind the value, which a witness entry
    /// may lower long after the class bodies are built, so each is built here,
    /// after everything else, and building one may ask for another.
    pub fn build_detached(&mut self) -> R<Vec<Body>> {
        let mut out = Vec::new();
        while let Some(symbol) = self.detached_wanted.pop() {
            // A method declared optional and given no body is the same throw
            // with a receiver or without one.
            if self.a.absent_methods.contains(&symbol) {
                let owner = self.a.classes.iter().find_map(|(cname, ci)| {
                    ci.methods.iter().find(|(_, sig)| sig.ll_name == symbol).map(|(m, sig)| (cname.clone(), m.clone(), sig.clone()))
                });
                if let Some((cname, member, mut sig)) = owner {
                    sig.ll_name = format!("{symbol}.detached");
                    out.push(self.absent_method(&cname, &member, &sig, self.span)?);
                    continue;
                }
            }
            let Some(decl) = self.method_decls.get(&symbol).cloned() else {
                // Specialized prototype-factory methods have their AST node tracked in
                // `Analysis::factory_sites` rather than `method_decls`.
                let factory_hit = self.a.factory_sites.values().find_map(|site| {
                    let ci = self.a.classes.get(&site.class)?;
                    site.members.iter().find_map(|m| {
                        let sig = match m.kind {
                            crate::infer::MixinMemberKind::Method => ci.methods.get(&m.name)?,
                            _ => return None,
                        };
                        (sig.ll_name == symbol).then(|| (site.clone(), m.clone()))
                    })
                });
                if let Some((site, member)) = factory_hit {
                    let built = self.build_factory_member(&site, &member, true)?;
                    out.push(built);
                    continue;
                }
                // Builtin class methods (such as `Error.prototype.toString`) have
                // no user AST body; calling them detached with `undefined` as
                // `this` throws a `TypeError` as Node does.
                let owner = self.a.classes.iter().find_map(|(cname, ci)| {
                    ci.methods
                        .iter()
                        .find(|(_, sig)| sig.ll_name == symbol)
                        .map(|(_, sig)| (cname.clone(), sig.clone()))
                });
                if let Some((cname, mut sig)) = owner {
                    sig.ll_name = format!("{symbol}.detached");
                    let raw = sig.ll_name.trim_start_matches('@').to_string();
                    self.body = Body::new(raw, (sig.ret.clone(), sig.ret_repr));
                    self.body.self_class = Some(cname.clone());
                    self.vars.clear();
                    self.loops.clear();
                    self.labels.clear();
                    self.unwind.clear();
                    self.unwind_entry.clear();
                    let this = self.body.new_local(Ty::Class(cname), Repr::F64, Some("this".into()));
                    self.body.params.push(this);
                    for (i, t) in sig.params.iter().enumerate() {
                        let repr = sig.param_repr.get(i).copied().unwrap_or(Repr::F64);
                        let l = self.body.new_local(t.clone(), repr, Some(format!("p{i}")));
                        self.body.params.push(l);
                    }
                    if sig.takes_argc() {
                        let l = self.body.new_local(Ty::Num, Repr::Int, Some("argc".into()));
                        self.body.params.push(l);
                        self.body.argc = Some(l);
                    }
                    let entry = self.fresh();
                    self.reachable.clear();
                    self.start_entry(entry);
                    let rv = self.rt_call(
                        "ts_require_property_receiver",
                        vec![Operand::Const(Const::Undef)],
                        Ty::Void,
                        Repr::Int,
                    );
                    self.emit(StmtKind::Eval(rv));
                    self.terminate(Term::Unreachable);
                    out.push(std::mem::replace(
                        &mut self.body,
                        Body::new(String::new(), (Ty::Void, Repr::Int)),
                    ));
                    continue;
                }
                return err(self.file, self.span, format!("`{symbol}` has no body to run without a receiver"));
            };
            let Some(fbody) = &decl.def.value.body else { continue };
            let sig = self.a.classes[&decl.class].methods[&decl.member].clone();
            let (file, scope, span) = (self.file, self.scope, self.span);
            self.file = decl.file;
            self.scope = decl.scope;
            self.detached = true;
            let built = self.build_method(&decl.class, &sig, &decl.def.value.params, fbody, decl.def.span);
            self.detached = false;
            let spawner = match built {
                Ok(body) => {
                    out.push(body);
                    let mut detached = sig.clone();
                    detached.ll_name = format!("{}.detached", sig.ll_name);
                    self.spawner_for(&detached, Some(&decl.class), None)
                }
                Err(e) => Err(e),
            };
            self.file = file;
            self.scope = scope;
            self.span = span;
            out.extend(self.kept(spawner).flatten());
        }
        Ok(out)
    }

    pub(in crate::build) fn want_detached(&mut self, symbol: &str) {
        if self.detached_asked.insert(symbol.to_string()) {
            self.detached_wanted.push(symbol.to_string());
        }
    }

    /// The spawner half of one async function or method: pack the arguments
    /// into a frame, start the task, and hand back the promise it will settle.
    ///
    /// A method's receiver is an argument like any other and takes slot zero,
    /// which is what lets `build_coroutine` read `this` back out of the frame.
    pub(in crate::build) fn spawner_for(
        &mut self,
        sig: &FnSig,
        self_class: Option<&str>,
        recv_ty: Option<Ty>,
    ) -> R<Option<Body>> {
        {
            if !sig.is_async && !sig.is_generator {
                return Ok(None);
            }
            let name = sig.ll_name.trim_start_matches('@').to_string();
            let Some(&frame) = self.frame_of.get(&name) else { return Ok(None) };

            // A generator hands back a suspended state machine; an async
            // function hands back the promise its task will settle. An async
            // generator is the first: what it hands back is stepped, and each
            // step is a promise of its own.
            let out_ty = sig.call_result();
            self.body = Body::new(name.clone(), (out_ty.clone(), Repr::F64));
            self.body.self_class = self_class.map(|c| c.to_string());
            self.vars.clear();
            let mut args = Vec::new();
            let this_ty = recv_ty.or_else(|| self_class.map(|c| Ty::Class(c.to_string())));
            // A receiver read through a view arrives as the object it is,
            // and the frame holds the view, taken once there is a block.
            let mut pending_this = None;
            if let Some(t) = this_ty {
                let (l, pending) = self.receiver_param(&t);
                let slot = l.or(pending.map(|(raw, _)| raw)).expect("a receiver is a local or a raw one");
                pending_this = pending.map(|p| (t, p, args.len()));
                args.push(slot);
            }
            for (i, t) in sig.params.iter().enumerate() {
                let r = sig.param_repr.get(i).copied().unwrap_or(Repr::F64);
                let l = self.body.new_local(t.clone(), r, None);
                self.body.params.push(l);
                args.push(l);
            }
            if sig.takes_argc() {
                let count = self.body.new_local(Ty::Num, Repr::Int, Some("argc".into()));
                self.body.params.push(count);
                args.push(count);
            }
            let entry = self.fresh();
            self.reachable.clear();
            self.start_entry(entry);
            if let Some((t, (raw, view), at)) = pending_this {
                args[at] = self.receiver_view(&t, raw, view);
            }
            if sig.rest {
                let at = args.len() - 1 - usize::from(sig.takes_argc());
                args[at] = self.spawned_rest(args[at]);
            }

            let fr = self.into_temp(
                RValue::Call {
                    func: Callee::Runtime("ts_alloc"),
                    args: vec![Operand::Const(Const::FrameSize(frame))],
                },
                Ty::Undef,
                Repr::F64,
            );
            self.used_rt.insert("ts_alloc");
            let Some(frl) = fr.local() else { return Ok(None) };
            for (i, &a) in args.iter().enumerate() {
                self.emit(StmtKind::Assign(
                    Place::Field { base: frl, index: i as u32, owner: FieldOwner::Frame(frame) },
                    RValue::Use(Operand::Copy(Place::Local(a))),
                ));
            }
            // Whichever it is owns the frame, so it is handed the frame's
            // release too: what a suspension spilled is released when the task
            // ends or the generator is dropped, and nothing else knows the
            // layout. `ts_gen_new` does not run the body; `ts_spawn` does,
            // because JavaScript runs an async body up to its first `await`.
            let helper = match (sig.is_generator, sig.is_async) {
                (true, false) => "ts_gen_new",
                (true, true) => "ts_agen_new",
                (false, _) => "ts_spawn",
            };
            // What it settles or yields is its own until it is dropped, so it
            // is handed the counting operations for that type here, where the
            // type is still known.
            let held = if sig.is_generator { sig.yields.clone() } else { sig.ret.clone() };
            let call = self.rt_call(
                helper,
                vec![
                    Operand::Const(Const::FnRef(format!("{name}.body"))),
                    fr,
                    Operand::Const(Const::FnRef(format!("ts.drop.Frame.{frame}"))),
                    Operand::Const(Const::ValueOps(held)),
                ],
                out_ty.clone(),
                Repr::F64,
            );
            let promise = self.into_temp(call, out_ty, Repr::F64);
            self.used_rt.insert(helper);
            self.terminate(Term::Return(Some(promise)));
            Ok(Some(std::mem::replace(
                &mut self.body,
                Body::new(String::new(), (Ty::Void, Repr::Int)),
            )))
        }
    }

    /// Declare the cells captured parameters need, now that every parameter is
    /// a local and none of them can move.
    /// A value with the default put in where it arrived absent.
    ///
    /// The coroutine half of `parameter_defaults`, which runs before the binding
    /// rather than after it and so works on the incoming value rather than on
    /// a local. The test folds away where the type admits no absence, and then
    /// nothing is emitted at all.
    fn default_applied(
        &mut self,
        v: Operand,
        init: &'a Expression<'a>,
        ty: &Ty,
        repr: Repr,
    ) -> R<Operand> {
        let absent = self.is_undefined(v.clone(), ty);
        if matches!(absent, Operand::Const(Const::Bool(false))) {
            return Ok(v);
        }
        let out = self.temp(ty.clone(), repr);
        self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(v)));
        let use_default = self.fresh();
        let done = self.fresh();
        self.terminate(Term::If { cond: absent, then: use_default, else_: done });
        self.start(use_default);
        let (rv, _, _) = self.expr_as(init, ty, repr)?;
        self.emit(StmtKind::Assign(Place::Local(out), rv));
        self.terminate(Term::Goto(done));
        self.start(done);
        Ok(Operand::Copy(Place::Local(out)))
    }

    pub(in crate::build) fn parameter_defaults(
        &mut self,
        params: &'a FormalParameters<'a>,
        tys: &[Ty],
        reprs: &[Repr],
    ) -> R<()> {
        for (i, p) in params.items.iter().enumerate() {
            if self.a.checked_param_narrows.contains_key(&binding_pattern_node_id(&p.pattern)) {
                continue;
            }
            let Some(init) = &p.initializer else { continue };
            let BindingPattern::BindingIdentifier(id) = &p.pattern else { continue };
            let Some(sym) = self.sym_of(id) else { continue };
            let Some(&l) = self.vars.get(&sym) else { continue };
            let ty = tys.get(i).cloned().unwrap_or(Ty::Void);
            let repr = reprs.get(i).copied().unwrap_or(Repr::F64);
            let boxed = self.body.locals[l as usize].boxed;
            let place = if boxed { Place::Cell(l) } else { Place::Local(l) };
            let held =
                self.into_temp(RValue::Use(Operand::Copy(place.clone())), ty.clone(), repr);
            let absent = self.is_undefined(held, &ty);
            if matches!(absent, Operand::Const(Const::Bool(false))) {
                continue;
            }
            let use_default = self.fresh();
            let done = self.fresh();
            self.terminate(Term::If { cond: absent, then: use_default, else_: done });
            self.start(use_default);
            let (rv, _, _) = self.expr_as(init, &ty, repr)?;
            self.emit(StmtKind::Assign(place, rv));
            self.terminate(Term::Goto(done));
            self.start(done);
        }
        Ok(())
    }

    /// A rest array is the caller's: a frame it packed, or one it reads again
    /// after the call, as an `apply` handing its list to each listener does.
    /// A body takes it over on entry, and `own::storage` makes that a plain
    /// read where the body neither keeps nor changes it.
    pub(in crate::build) fn own_rest(&mut self, pattern: &'a BindingPattern<'a>, param: LocalId) {
        if matches!(pattern, BindingPattern::BindingIdentifier(_))
            && matches!(self.body.locals[param as usize].ty.inner(), Ty::Array(_))
        {
            self.owned_rest = Some(param);
        }
    }

    /// The rest a coroutine's frame holds past the call that made it, which
    /// is therefore always the frame's own.
    fn spawned_rest(&mut self, param: LocalId) -> LocalId {
        let ty = self.body.locals[param as usize].ty.clone();
        if !matches!(ty.inner(), Ty::Array(_)) {
            return param;
        }
        let owned = self.body.new_local(ty.clone(), Repr::F64, None);
        let rv = self.rt_call("ts_array_own_rest", vec![Operand::Copy(Place::Local(param))], ty, Repr::F64);
        self.emit(StmtKind::Assign(Place::Local(owned), rv));
        owned
    }

    pub(in crate::build) fn create_param_cells(&mut self) {
        for (l, sym, ty, repr) in std::mem::take(&mut self.param_boxes) {
            let cell = self.body.new_local(ty, repr, None);
            self.body.locals[cell as usize].boxed = true;
            self.body.locals[cell as usize].cell = true;
            self.param_cells.push((l, cell));
            self.vars.insert(sym, cell);
        }
    }

    pub(in crate::build) fn flush_param_cells(&mut self) {
        if let Some(param) = self.owned_rest.take() {
            let ty = self.body.locals[param as usize].ty.clone();
            let owned = self.body.new_local(ty.clone(), Repr::F64, None);
            let rv = self.rt_call("ts_array_own_rest", vec![Operand::Copy(Place::Local(param))], ty, Repr::F64);
            self.emit(StmtKind::Assign(Place::Local(owned), rv));
            for held in self.vars.values_mut().filter(|l| **l == param) {
                *held = owned;
            }
            for (from, _) in self.param_cells.iter_mut().filter(|(from, _)| *from == param) {
                *from = owned;
            }
        }
        for (from, cell) in std::mem::take(&mut self.param_cells) {
            self.emit(StmtKind::Assign(
                Place::Local(cell),
                RValue::NewCell(Operand::Copy(Place::Local(from))),
            ));
        }
    }

    pub(in crate::build) fn swap_out(&mut self) -> SavedState<'a> {
        SavedState {
            reachable: std::mem::take(&mut self.reachable),
            dead: self.dead,
            guarded: std::mem::replace(&mut self.guarded, false),
            body: std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int))),
            argc: self.argc.take(),
            cur: self.cur,
            vars: std::mem::take(&mut self.vars),
            loops: std::mem::take(&mut self.loops),
            labels: std::mem::take(&mut self.labels),
            unwind: std::mem::take(&mut self.unwind),
            cleanups: std::mem::take(&mut self.cleanups),
            this_local: self.this_local.take(),
            detached: std::mem::take(&mut self.detached),
            arguments_local: self.arguments_local.take(),
            lazy_arguments: self.lazy_arguments.take(),
        }
    }

    pub(in crate::build) fn swap_in(&mut self, s: SavedState<'a>) {
        self.body = s.body;
        self.argc = s.argc;
        self.cur = s.cur;
        self.vars = s.vars;
        self.loops = s.loops;
        self.labels = s.labels;
        self.unwind = s.unwind;
        self.cleanups = s.cleanups;
        self.this_local = s.this_local;
        self.detached = s.detached;
        self.arguments_local = s.arguments_local;
        self.lazy_arguments = s.lazy_arguments;
        self.reachable = s.reachable;
        self.dead = s.dead;
        self.guarded = s.guarded;
    }
}

impl<'a> Builder<'a> {
    /// The tuple a rest reads where the function takes its parameters one by
    /// one, which is `Lambda::spread_rest`: what arrived is packed once, as
    /// the body starts, and bound under the name the source gave the rest.
    fn bind_spread_rest(
        &mut self,
        target: &'a BindingPattern<'a>,
        taken: Vec<(Operand, Ty, Repr)>,
    ) -> R<()> {
        let parts: Vec<Ty> = taken.iter().map(|(_, ty, _)| ty.clone()).collect();
        let shape = self.a.tuple_shape[parts.as_slice()];
        let length = Operand::Const(Const::Int(taken.len() as i64));
        let mut items = Vec::new();
        for (value, ty, repr) in taken {
            let (rv, _, _) = self.convert(RValue::Use(value), ty.clone(), repr, &ty, Repr::F64);
            items.push(self.into_temp(rv, ty, Repr::F64));
        }
        let whole = Ty::Tuple(crate::ty::TupleTy::required(parts));
        let tuple = self.into_temp(RValue::Tuple { shape, items, length, on_stack: false }, whole.clone(), Repr::F64);
        self.bind_pattern(target, tuple, &whole, Repr::F64)
    }

    /// A function value written into a slot whose signature is a different
    /// shape.
    ///
    /// The two are one type to the checker: a parameter list matches either
    /// way round, `Function` is every function, and a return may be narrower
    /// than the position asked for. None of that is true of the ABI. A body
    /// compiled for `(a: number) => number` takes a double and answers one,
    /// and a slot declared `(a: unknown) => unknown` passes and reads a
    /// tagged word, so handing the closure through unchanged reads a pointer
    /// as a double and answers a pointer for a number. `const f: () => unknown
    /// = n` on an `n(): number` answered `null` for the 42 the body returned.
    ///
    /// So what goes in the slot is an adapter over the value: a thunk with the
    /// destination's ABI that converts each argument into the shape the body
    /// was compiled for, calls it, and converts what comes back. One per
    /// (source, destination) pair, because that pair is the whole of what it
    /// does.
    ///
    /// A destination with a rest parameter is the packed-array entry
    /// `Function` holds, and an argument past the fixed ones is read out of
    /// that array. An argument the call did not pass is `undefined`, which is
    /// what JavaScript gives a parameter nothing filled; one whose type has no
    /// `undefined` in it stops the program, on the same terms an `x as T` on
    /// an `unknown` does.
    /// Canonicalize a non-constructor `FnTy` for adapter/unboxer cache keys:
    /// strip properties, overloads, and optionally the `any` flag, and normalize
    /// `Ty::Any -> Ty::Unknown` in parameter and return positions while keeping
    /// `rest`, `construct`, `min_args`, bare `...args: any` rest, and `this_param`
    /// verbatim (`fn_adapter_body` distinguishes `Some(Ty::Any)` from `Some(Ty::Unknown)`).
    pub(in crate::build) fn canonical_fn_key(
        sig: &crate::ty::FnTy,
        strip_any_flag: bool,
    ) -> crate::ty::FnTy {
        fn norm_ty(ty: &Ty) -> Ty {
            match ty {
                Ty::Any => Ty::Unknown,
                Ty::StrLit(_) | Ty::StrSet(_) => Ty::Str,
                Ty::NumSet(_) => Ty::Num,
                Ty::BoolLit(_) => Ty::Bool,
                Ty::Opt(inner, n) => norm_ty(inner).opt_with(*n),
                Ty::Array(elem) => Ty::Array(Arc::new(norm_ty(elem))),
                Ty::Dict(val) => Ty::Dict(Arc::new(norm_ty(val))),
                _ => ty.clone(),
            }
        }
        let mut out = sig.clone();
        out.properties = None;
        out.overloads = None;
        if strip_any_flag {
            out.any = false;
        }
        let fixed = out.params.len() - usize::from(out.rest);
        for (i, p) in out.params.iter_mut().enumerate() {
            if out.rest && i == fixed && matches!(p.peel_opt(), Ty::Any) {
                continue;
            }
            *p = norm_ty(p);
        }
        out.ret = norm_ty(&out.ret);
        out
    }

    /// Whether a function-value coercion `src -> dst` needs no `ts.fnadapt.*`
    /// wrapper under Phase-2 view-independent `Ty::Iface` representation.
    ///
    /// Commits any required `view_flows` / `EnsureWitness` registrations only
    /// when every parameter, `this_param`, and return position succeeds.
    pub(in crate::build) fn try_elide_fn_adapter(
        &mut self,
        src: &crate::ty::FnTy,
        dst: &crate::ty::FnTy,
    ) -> bool {
        enum PendingFlow {
            ViewFlow(u32, u32),
            EnsureWitness(u32, Ty),
        }

        fn can_elide_ty_flow(
            b: &Builder<'_>,
            from: &Ty,
            to: &Ty,
            pending: &mut Vec<PendingFlow>,
            depth: u8,
        ) -> bool {
            if crate::ty::abi_same(from, to, b.a.target) {
                return true;
            }
            if from.ll_ret() != "ptr" || to.ll_ret() != "ptr" {
                return false;
            }
            match (from, to) {
                (Ty::Opt(_, nf), Ty::Opt(_, nt)) if nt.covers(*nf) => {}
                (Ty::Opt(_, _), _) => return false,
                _ => {}
            }
            match (from.inner(), to.inner()) {
                (Ty::Iface(f), Ty::Iface(t)) => {
                    if *f != *t {
                        pending.push(PendingFlow::ViewFlow(*f, *t));
                    }
                    true
                }
                (Ty::Class(_) | Ty::Shape(_), Ty::Iface(t))
                    if crate::mir::is_unwrapped_iface_receiver(b.a, from) =>
                {
                    if let Ty::Class(c) = from.inner()
                        && b.a.unbuilt_classes.contains(c)
                    {
                        return false;
                    }
                    let boxed = std::cell::RefCell::default();
                    let assuming = std::cell::RefCell::default();
                    let widened = std::cell::RefCell::default();
                    let viewed = std::cell::RefCell::default();
                    let relation = crate::relation::TypeRelation {
                        a: b.a,
                        boxed: &boxed,
                        assuming: &assuming,
                        widened: &widened,
                        viewed: &viewed,
                        no_views: true,
                        type_level: false,
                        js_erased: true,
                    };
                    let fits = relation.satisfies_view(from.inner(), *t)
                        || (matches!(from.inner(), Ty::Class(_))
                            && b.class_directly_fits_js_view(from.inner(), *t));
                    if !fits {
                        return false;
                    }
                    pending.push(PendingFlow::EnsureWitness(*t, from.inner().clone()));
                    true
                }
                (Ty::Fn(f1), Ty::Fn(f2)) if depth < 8 => {
                    can_elide_fn_flow(b, f1, f2, pending, depth + 1)
                }
                _ => false,
            }
        }

        fn can_elide_fn_flow(
            b: &Builder<'_>,
            src: &crate::ty::FnTy,
            dst: &crate::ty::FnTy,
            pending: &mut Vec<PendingFlow>,
            depth: u8,
        ) -> bool {
            if src.construct || dst.construct || src.abstract_construct || dst.abstract_construct {
                return false;
            }
            if src.this_param.is_some() != dst.this_param.is_some() {
                return false;
            }
            if src.rest != dst.rest {
                return false;
            }
            let widths = if src.rest || dst.rest || b.a.target.wasm {
                src.params.len() == dst.params.len()
            } else {
                src.params.len() == dst.params.len()
                    || (src.params.len() < dst.params.len() && src.min_args == src.params.len())
            };
            if !widths {
                return false;
            }
            if dst.min_args < src.min_args
                && (dst.min_args..src.min_args.min(src.params.len()))
                    .any(|i| !src.params[i].nullish().is_some_and(|n| n.undef))
            {
                return false;
            }
            let rest_layout = !src.rest
                || !dst.rest
                || match (src.params.last(), dst.params.last()) {
                    (Some(x), Some(y)) if x == y => true,
                    (Some(Ty::Array(xe)), Some(Ty::Array(ye))) => {
                        matches!(xe.inner(), Ty::Unknown) && matches!(ye.inner(), Ty::Unknown)
                    }
                    _ => false,
                };
            if !rest_layout {
                return false;
            }
            if let (Some(src_t), Some(dst_t)) = (&src.this_param, &dst.this_param)
                && !can_elide_ty_flow(b, dst_t, src_t, pending, depth)
            {
                return false;
            }
            for (src_p, dst_p) in src.params.iter().zip(&dst.params) {
                if !can_elide_ty_flow(b, dst_p, src_p, pending, depth) {
                    return false;
                }
            }
            (matches!(dst.ret, Ty::Void | Ty::Never)
                && !b.a.target.wasm
                && !crate::mir::rc_managed(&src.ret))
                || can_elide_ty_flow(b, &src.ret, &dst.ret, pending, depth)
        }

        let mut pending = Vec::new();
        if !can_elide_fn_flow(self, src, dst, &mut pending, 0) {
            return false;
        }
        for flow in pending {
            match flow {
                PendingFlow::ViewFlow(f, t) => {
                    self.view_flows.insert((f, t));
                    self.always_active_flows.insert((f, t));
                }
                PendingFlow::EnsureWitness(view, recv) => {
                    let mut receivers = vec![recv.clone()];
                    if let Ty::Shape(root) = recv {
                        let mut stack = vec![root];
                        let mut seen = HashSet::default();
                        seen.insert(root);
                        while let Some(s) = stack.pop() {
                            if let Some(wider) = self.a.widened.get(&s) {
                                for &w in wider.iter() {
                                    if seen.insert(w) {
                                        stack.push(w);
                                        receivers.push(Ty::Shape(w));
                                    }
                                }
                            }
                        }
                    }
                    let entry = self
                        .recasts
                        .entry((view, view))
                        .or_insert_with(|| (Vec::new(), "*".to_string()));
                    if entry.1.is_empty() {
                        entry.1 = "*".to_string();
                    }
                    for r in receivers {
                        let vtable = format!(
                            "vt.{}.{}",
                            view,
                            crate::ty::sanitise_ty(&format!("{}", r.inner()))
                        );
                        self.ensure_witness_table(&vtable, r.inner(), view);
                        let pair = (vtable.clone(), vtable);
                        let arms = &mut self
                            .recasts
                            .entry((view, view))
                            .or_insert_with(|| (Vec::new(), "*".to_string()))
                            .0;
                        if !arms.contains(&pair) {
                            arms.push(pair);
                        }
                    }
                }
            }
        }
        true
    }

    pub(in crate::build) fn fn_adapter(
        &mut self,
        rv: RValue,
        src: crate::ty::FnTy,
        dst: crate::ty::FnTy,
        want: &Ty,
        wr: Repr,
    ) -> (RValue, Ty, Repr) {
        if !src.construct
            && !dst.construct
            && let RValue::Closure { kind: ClosureKind::Adapter, ref env, env_shape, .. } = rv
            && env.len() == 1
            && let Some(slot) = self.envs.get(env_shape as usize).and_then(|slots| slots.first())
            && let Ty::Fn(orig_sig) = &slot.ty
            && can_skip_middle_adapter_sig(orig_sig, &src, &dst)
        {
            let orig = env[0].clone();
            let orig_sig = (**orig_sig).clone();
            if crate::ty::fn_abi_same(&orig_sig, &dst, self.a.target)
                || self.try_elide_fn_adapter(&orig_sig, &dst)
            {
                return (RValue::Use(orig), want.clone(), wr);
            }
            return self.fn_adapter(RValue::Use(orig), orig_sig, dst, want, wr);
        }
        if self.try_elide_fn_adapter(&src, &dst) {
            return (rv, want.clone(), wr);
        }
        let inner = self.materialise(rv, Ty::Fn(Arc::new(src.clone())), Repr::F64);
        let (src_key, dst_key) = if src.construct || dst.construct {
            (src, dst)
        } else {
            (Self::canonical_fn_key(&src, true), Self::canonical_fn_key(&dst, true))
        };
        // Minimum arity and receiver types change the adapter body even when
        // `FnTy` equality (which only tracks `this_param.is_some()`) matches.
        let key = (
            src_key.clone(),
            dst_key.clone(),
            src_key.min_args,
            dst_key.min_args,
            src_key.this_param.as_deref().cloned(),
            dst_key.this_param.as_deref().cloned(),
        );
        let (func, env_shape) = match self.fn_adapters.get(&key) {
            Some(p) => p.clone(),
            None => {
                let env_shape = self.envs.len() as u32;
                self.envs.push(vec![crate::mir::EnvSlot {
                    ll: "ptr",
                    ty: Ty::Fn(Arc::new(src_key.clone())),
                    cell: false,
                }]);
                let func = format!("ts.fnadapt.{}", self.fn_adapters.len());
                // Recorded before the body is built, so a signature that
                // names itself asks for the adapter that is being written
                // rather than for a second one without end.
                self.fn_adapters.insert(key, (func.clone(), env_shape));
                let saved = self.swap_out();
                let built = self.fn_adapter_body(&func, &src_key, &dst_key, env_shape);
                self.swap_in(saved);
                self.extra.push(built);
                (func, env_shape)
            }
        };
        (RValue::Closure { func, env: vec![inner], env_shape, kind: ClosureKind::Adapter, function_kind: crate::ty::FunctionKind::NonConstructor }, want.clone(), wr)
    }

    /// One value read across the boundary the adapter is.
    ///
    /// A narrowing out of a tagged word is checked, nothing having proved
    /// which member is in the cell: the destination said `unknown` and the
    /// body was compiled for a `number`, and reading the cell as one without
    /// the test is the wrong load `ts_unknown_cast` exists to stop. Anything
    /// else is `convert`'s, including the widening the other direction.
    pub(in crate::build) fn adapt_one(
        &mut self,
        rv: RValue,
        from: Ty,
        to: &Ty,
        wr: Repr,
    ) -> (RValue, Ty, Repr) {
        // A contravariant `never` parameter (e.g. `(e: never) => Effect` called
        // through erased `any`/`unknown` dispatch) carries a tagged `unknown`
        // pointer at runtime; unbox it instead of zeroing the argument.
        if from == Ty::Never && *to != Ty::Never {
            return self.adapt_one(rv, Ty::Unknown, to, wr);
        }
        if matches!(to, Ty::Unknown | Ty::Any)
            && matches!(from.inner(), Ty::Array(_) | Ty::Iface(_))
        {
            return self.convert(rv, from, Repr::F64, to, wr);
        }
        // Narrowing `unknown` to a pointer-element describable `Array<T>` via a
        // live `TS_ARRAY_VIEW` preserves in-place mutations across `ts.fn.to_erased`
        // without copying while still validating elements on read.
        if from == Ty::Unknown
            && !to.is_opt()
            && let Ty::Array(elem) = to.inner()
            && !matches!(elem.inner(), Ty::Unknown | Ty::Any)
            && self.is_ptr_array_elem(elem)
            && crate::ty::describable(elem)
            && (crate::rt::any_kind(elem, false) != 9 || self.is_described_id(elem.inner()))
        {
            let slots = Ty::Array(Arc::new(Ty::Unknown));
            let v = self.materialise(rv, from.clone(), Repr::F64);
            if let Some(is_arr) = self.narrow_test(&v, &Ty::Unknown, &slots) {
                self.a.arrays_widened.store(true, std::sync::atomic::Ordering::Relaxed);
                let out = self.temp(to.clone(), wr);
                let (arr_bb, slow_bb, join) = (self.fresh(), self.fresh(), self.fresh());
                self.terminate(Term::If { cond: is_arr, then: arr_bb, else_: slow_bb });
                self.start(arr_bb);
                let raw = self.sum_get(&Ty::Unknown, &slots, v.clone());
                let raw = self.into_temp(raw, slots, Repr::F64);
                let viewed = match self.array_view(&raw, &Ty::Unknown, elem) {
                    Ok(arr) => {
                        let (cv, ct, cr) = self.convert(
                            RValue::Use(arr),
                            Ty::Array(Arc::clone(elem)),
                            Repr::F64,
                            to,
                            wr,
                        );
                        self.materialise(cv, ct, cr)
                    }
                    Err(e) => {
                        self.record(e);
                        zero_of(to, wr)
                    }
                };
                self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(viewed)));
                self.terminate(Term::Goto(join));
                self.start(slow_bb);
                let (slow_rv, slow_ty, slow_r) = match self.checked_narrow(RValue::Use(v), from, Repr::F64, to) {
                    Ok((rv, ty, r)) => self.convert(rv, ty, r, to, wr),
                    Err(e) => {
                        self.record(e);
                        (RValue::Use(zero_of(to, wr)), to.clone(), wr)
                    }
                };
                let slow_v = self.materialise(slow_rv, slow_ty, slow_r);
                self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(slow_v)));
                self.terminate(Term::Goto(join));
                self.start(join);
                return (RValue::Use(Operand::Copy(Place::Local(out))), to.clone(), wr);
            }
            return self.convert(RValue::Use(v), from, Repr::F64, to, wr);
        }
        let tagged = |t: &Ty| matches!(t.inner(), Ty::Sum(_) | Ty::Unknown);
        let can_narrow = from == Ty::Unknown
            || matches!(to.inner(), Ty::Iface(_))
            || self.tagged_member_for(from.inner(), to.inner()).is_some()
            || self.a.tagged_members(from.inner()).is_some_and(|ms| crate::ty::shape_tagged(from.inner(), &ms));
        if can_narrow
            && tagged(&from)
            && !tagged(to)
            && (crate::ty::boxable(to.inner())
                || (from == Ty::Unknown && matches!(to.inner(), Ty::Array(_) | Ty::Dict(_))))
            && let Ok((rv, ty, r)) =
                self.checked_narrow(rv.clone(), from.clone(), Repr::F64, to)
            && (ty != from || !tagged(&ty))
        {
            return self.convert(rv, ty, r, to, wr);
        }
        // What crosses is read as an assertion reads it, nothing having
        // proved it: a method's parameter is checked both ways round by
        // `tsc`, so a handler written for a subclass is handed its base, and
        // the test `x as Sub` makes is the one that stops the wrong one.
        let reading = self.asserted(&from, to);
        if let Some(reading) = reading.as_ref().filter(|reading| reading.composite()) {
            let held = self.materialise(rv.clone(), from.clone(), Repr::F64);
            match self.read_asserted(reading, held, &from, Repr::F64, to, wr) {
                Ok(read) => return (RValue::Use(read), to.clone(), wr),
                Err(error) => self.record(error),
            }
        }
        // Covariant array adaptation across structural views (e.g. an interface
        // whose `systems: { name: string, value: CtorA }[]` is read through a
        // wider interface expecting `{ name: string, value: CtorB }[]`).
        if let (Ty::Array(fe), Ty::Array(te)) = (from.inner(), to.inner())
            && fe != te
            && (self.comparable(fe, te)
                || matches!(
                    (fe.inner(), te.inner()),
                    (
                        Ty::Shape(_) | Ty::Iface(_) | Ty::Class(_) | Ty::Fn(_) | Ty::Dict(_) | Ty::Array(_) | Ty::Unknown | Ty::Any,
                        Ty::Shape(_) | Ty::Iface(_) | Ty::Class(_) | Ty::Fn(_) | Ty::Dict(_) | Ty::Array(_) | Ty::Unknown | Ty::Any
                    )
                ))
        {
            if from.is_opt() {
                if to.is_opt() {
                    let want = to.clone();
                    return self
                        .optional_through(rv, from, Repr::F64, &want, wr, |b, inner_rv, inner_ty, _| {
                            Ok(b.adapt_one(inner_rv, inner_ty, want.inner(), Repr::F64))
                        })
                        .unwrap_or_else(|e| {
                            self.record(e);
                            (RValue::Use(zero_of(to, wr)), to.clone(), wr)
                        });
                }
            } else {
                let held = self.materialise(rv, from.clone(), Repr::F64);
                let out = if self.same_array_repr(fe, te) {
                    held
                } else {
                    let res = if **fe != Ty::Never && self.is_ptr_array_elem(te) {
                        self.array_view(&held, fe, te)
                    } else {
                        self.array_convert(&held, fe, te)
                    };
                    match res {
                        Ok(arr) => arr,
                        Err(e) => {
                            self.record(e);
                            zero_of(to, wr)
                        }
                    }
                };
                return self.convert(RValue::Use(out), Ty::Array(Arc::clone(te)), Repr::F64, to, wr);
            }
        }
        // Keep `adapt_one` in lockstep with `unbox_function_tests`: a class (or
        // sum of classes) crossing into an interface view (or sum containing
        // one) in a program with JS units converts directly through `convert`
        // rather than trapping via `stop_asserting`.
        let has_js = self.graph.units.iter().any(|u| u.program.source_type.is_javascript());
        if has_js {
            if let Ty::Iface(view) = from.inner()
                && (matches!(to.inner(), Ty::Class(_))
                    || (matches!(to.inner(), Ty::Sum(_))
                        && self.a.tagged_members(to.inner()).is_some_and(|ms| {
                            ms.iter().any(|m| self.class_fits_js_view(m, *view))
                        })))
            {
                let (urv, ut, ur) = self.convert(rv, from, Repr::F64, &Ty::Unknown, Repr::F64);
                return match self.checked_narrow(urv, ut, ur, to) {
                    Ok((nrv, nt, nr)) => self.convert(nrv, nt, nr, to, wr),
                    Err(e) => {
                        self.record(e);
                        (RValue::Use(zero_of(to, wr)), to.clone(), wr)
                    }
                };
            }
            if let Ty::Iface(view) = to.inner() {
                let js_fits = |src: &Ty| -> bool {
                    if self.class_fits_js_view(src, *view)
                        || matches!(src.inner(), Ty::Dict(v) if matches!(v.inner(), Ty::Unknown | Ty::Any))
                        || matches!(src.inner(), Ty::Shape(s) if crate::infer::shape_rest_slot(self.a, *s).is_some())
                    {
                        return true;
                    }
                    let boxed = std::cell::RefCell::default();
                    let assuming = std::cell::RefCell::default();
                    let widened = std::cell::RefCell::default();
                    let viewed = std::cell::RefCell::default();
                    let js_rel = crate::relation::TypeRelation {
                        a: self.a,
                        boxed: &boxed,
                        assuming: &assuming,
                        widened: &widened,
                        viewed: &viewed,
                        no_views: true,
                        type_level: false,
                        js_erased: true,
                    };
                    js_rel.satisfies_view(src.inner(), *view)
                };
                if js_fits(&from)
                    || (matches!(from.inner(), Ty::Sum(_))
                        && self.a.tagged_members(from.inner()).is_some_and(|ms| {
                            ms.iter().any(js_fits)
                        }))
                {
                    return self.convert(rv, from, Repr::F64, to, wr);
                }
            }
            if let Ty::Shape(shape) = to.inner()
                && matches!(from.inner(), Ty::Class(_))
                && !from.is_opt()
                && !to.is_opt()
                && self.class_fits_js_view(&from, *shape)
            {
                let held = self.materialise(rv, from.clone(), Repr::F64);
                return match self.object_shape(&held, &from, *shape) {
                    Ok(built) => (RValue::Use(built), to.clone(), wr),
                    Err(e) => {
                        self.record(e);
                        (RValue::Use(zero_of(to, wr)), to.clone(), wr)
                    }
                };
            }
            if matches!(from.inner(), Ty::Class(_))
                && matches!(to.inner(), Ty::Sum(_))
                && self.tagged_member_for(to.inner(), from.inner()).is_none()
                && let Some(view_member) = self.a.tagged_members(to.inner()).and_then(|ms| {
                    ms.into_iter().find(|m| matches!(m.inner(), Ty::Iface(v) if self.class_fits_js_view(&from, *v)))
                })
            {
                let (iv, it, ir) = self.convert(rv, from, Repr::F64, &view_member, Repr::F64);
                return self.convert(iv, it, ir, to, wr);
            }
        }
        // A typed `Map<K, V>` or `Set<T>` read across a wider view (e.g.
        // `MutableHashMap<unknown, unknown>.backing: Map<unknown, unknown>`)
        // converts via `convert` (installing `ts_map_set_query`) rather than
        // trapping in `stop_asserting`.
        if matches!(
            (from.inner(), to.inner()),
            (Ty::Map(..), Ty::Map(..)) | (Ty::Set(_), Ty::Set(_))
        ) {
            return self.convert(rv, from, Repr::F64, to, wr);
        }
        // A class with a dynamic rest slot (`Data.Class` / `Schema.Class`)
        // crossing into a structural interface view reads dynamic fields
        // through its witness table.
        if let (Ty::Class(c), Ty::Iface(_)) = (from.inner(), to.inner())
            && crate::infer::class_rest_slot(self.a, c).is_some()
        {
            return self.convert(rv, from, Repr::F64, to, wr);
        }
        // A non-native class crossing into a `Record<string, V>` (`Ty::Dict`)
        // converts via `convert` (copying enumerable fields and rest).
        if let (Ty::Class(c), Ty::Dict(_)) = (from.inner(), to.inner())
            && crate::infer::Infer::native_of(self.a, c).is_none()
        {
            return self.convert(rv, from, Repr::F64, to, wr);
        }
        // Two types with no value in common, which an assertion through
        // `unknown` puts either side of one signature: `(x: number) => R`
        // read as `(x: string) => R`. Nothing converts one into the other,
        // so a call that gets this far stops as the assertion would.
        let sum_mismatch = matches!(to.inner(), Ty::Sum(_))
            && !matches!(from.inner(), Ty::Sum(_) | Ty::Unknown | Ty::Any | Ty::Null | Ty::Undef | Ty::Never)
            && self.tagged_member_for(to.inner(), from.inner()).is_none();
        let from_sum_mismatch = matches!(from.inner(), Ty::Sum(_))
            && !matches!(
                to.inner(),
                Ty::Sum(_) | Ty::Unknown | Ty::Any | Ty::Null | Ty::Undef | Ty::Void | Ty::Never | Ty::Iface(_)
            )
            && reading.is_none()
            && self.tagged_member_for(from.inner(), to.inner()).is_none()
            && !self.a.tagged_members(from.inner()).is_some_and(|ms| crate::ty::shape_tagged(from.inner(), &ms));
        if sum_mismatch || from_sum_mismatch || (reading.is_none() && !self.comparable(&from, to)) {
            if from.is_opt() && to.is_opt() {
                let want = to.clone();
                return self
                    .optional_through(rv, from, Repr::F64, &want, wr, |b, _, _, _| {
                        b.stop_asserting();
                        let after = b.fresh();
                        b.start(after);
                        Ok((RValue::Use(zero_of(want.inner(), Repr::F64)), want.inner().clone(), Repr::F64))
                    })
                    .unwrap_or_else(|e| {
                        self.record(e);
                        (RValue::Use(zero_of(to, wr)), to.clone(), wr)
                    });
            }
            self.stop_asserting();
            let after = self.fresh();
            self.start(after);
            return (RValue::Use(zero_of(to, wr)), to.clone(), wr);
        }
        self.convert(rv, from, Repr::F64, to, wr)
    }

    /// Read a positional argument from either fixed ABI slots or a packed
    /// rest. The count guards optional slots and array bounds before a load
    /// or a conversion can inspect an argument that was not supplied.
    pub(in crate::build) fn adapter_argument(
        &mut self,
        input: &AdapterInput<'_>,
        index: usize,
        want: &Ty,
        required: bool,
        repr: Repr,
    ) -> Operand {
        self.adapter_argument_with_callee(input, index, want, required, repr, None)
    }

    fn adapter_argument_with_callee(
        &mut self,
        input: &AdapterInput<'_>,
        index: usize,
        want: &Ty,
        required: bool,
        repr: Repr,
        callee: Option<&Operand>,
    ) -> Operand {
        let fixed = input.fixed();
        let raw = if index < fixed {
            Some((RValue::Use(Operand::Copy(Place::Local(input.taken[index]))),
                input.sig.params[index].clone(), Repr::F64))
        } else if input.sig.rest {
            let base = input.taken[fixed];
            match &input.sig.params[fixed] {
                Ty::Tuple(parts) => parts.get(index - fixed).map(|ty| {
                    let shape = self.a.tuple_shape[parts.as_slice()];
                    (RValue::Load(Place::Field { base, index: (index - fixed) as u32,
                        owner: FieldOwner::Tuple(shape) }), ty.clone(), Repr::F64)
                }),
                Ty::Array(elem) => Some((RValue::Load(Place::Index {
                    base, index: Box::new(Operand::Const(Const::Int((index - fixed) as i64))),
                }), (**elem).clone(), self.elem_r(elem))),
                _ => None,
            }
        } else { None };
        if index < input.sig.required_count()
            && let Some((raw, from, rr)) = raw.clone()
        {
            let (raw, _, _) = self.convert(raw, from.clone(), rr, &from, Repr::F64);
            let (rv, ty, repr) = self.adapt_one(raw, from, want, repr);
            return self.materialise(rv, ty, repr);
        }
        let has = self.into_temp(RValue::Binary(BinOp::Gt,
            Operand::Copy(Place::Local(input.count)), Operand::Const(Const::Int(index as i64))),
            Ty::Bool, Repr::Int);
        self.guarded_argument_with_callee(raw, want, repr, has, required, callee.map(|c| (c, index)))
    }

    pub(in crate::build) fn guarded_argument(
        &mut self, raw: Option<(RValue, Ty, Repr)>, want: &Ty, repr: Repr,
        has: Operand, required: bool,
    ) -> Operand {
        self.guarded_argument_with_callee(raw, want, repr, has, required, None)
    }

    fn guarded_argument_with_callee(
        &mut self, raw: Option<(RValue, Ty, Repr)>, want: &Ty, repr: Repr,
        has: Operand, required: bool, callee: Option<(&Operand, usize)>,
    ) -> Operand {
        let out = self.temp(want.clone(), repr);
        // When forwarding an `unknown` element into a `never` parameter slot
        // (contravariant erased adapter), retain ownership in a dominating
        // `Ty::Unknown` local borrowed by `out` so `own/` releases it after the
        // call instead of leaking the `ts_array_unknown_at` reference.
        let keep_unknown = (*want == Ty::Never
            && raw.as_ref().is_some_and(|(_, from, _)| matches!(from, Ty::Unknown | Ty::Any)))
        .then(|| {
            let keep = self.temp(Ty::Unknown, Repr::F64);
            self.emit(StmtKind::Assign(Place::Local(keep), RValue::Use(Operand::Const(Const::Undef))));
            self.body.locals[out as usize].borrows = Some(keep);
            keep
        });
        // A TypeScript callback typed `(a: A, b: B) => R` may at runtime hold
        // a shorter closure `(a) => R` (`fn.length <= index`) that ignores
        // parameter `index` (e.g. `Effect.callback(() => {})` called with
        // `(resume, controller?.signal)` where `signal` is `undefined`).
        let check_ignored = callee.filter(|_| {
            !want.is_opt() && !matches!(want, Ty::Unknown | Ty::Any | Ty::Void | Ty::Undef | Ty::Never)
        });
        let missing = self.fresh();
        let present = self.fresh();
        let join = self.fresh();
        self.terminate(Term::If { cond: has, then: present, else_: missing });
        self.start(missing);
        if required && !matches!(want.inner(), Ty::Unknown | Ty::Void | Ty::Undef) {
            if let Some((callee_op, param_index)) = check_ignored {
                self.fn_meta_used = true;
                let len = self.rt_call("ts_fn_length", vec![callee_op.clone()], Ty::Num, Repr::F64);
                let len = self.into_temp(len, Ty::Num, Repr::F64);
                let ignored = self.into_temp(
                    RValue::Binary(
                        BinOp::Le,
                        len,
                        Operand::Const(Const::F64((param_index as f64).to_bits())),
                    ),
                    Ty::Bool,
                    Repr::Int,
                );
                let (skip_miss, fail_miss) = (self.fresh(), self.fresh());
                self.terminate(Term::If { cond: ignored, then: skip_miss, else_: fail_miss });
                self.start(fail_miss);
                let refuse = self.rt_call("ts_fn_missing_arg", vec![], Ty::Void, Repr::Int);
                self.emit(StmtKind::Eval(refuse));
                self.terminate(Term::Goto(skip_miss));
                self.start(skip_miss);
            } else {
                let refuse = self.rt_call("ts_fn_missing_arg", vec![], Ty::Void, Repr::Int);
                self.emit(StmtKind::Eval(refuse));
            }
        }
        self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(zero_of(want, repr))));
        self.terminate(Term::Goto(join));
        self.start(present);
        if let Some((raw, from, rr)) = raw {
            let (raw, _, _) = self.convert(raw, from.clone(), rr, &from, Repr::F64);
            let raw = if let Some(keep) = keep_unknown {
                self.emit(StmtKind::Assign(Place::Local(keep), raw));
                RValue::Use(Operand::Copy(Place::Local(keep)))
            } else {
                raw
            };
            if let Some((callee_op, param_index)) = check_ignored
                && matches!(from, Ty::Unknown | Ty::Any)
            {
                let val = self.materialise(raw, from.clone(), Repr::F64);
                let is_undef = self.into_temp(
                    RValue::Binary(BinOp::Eq, val.clone(), Operand::Const(Const::Undef)),
                    Ty::Bool,
                    Repr::Int,
                );
                let (undef_bb, adapt_bb, skip_bb) = (self.fresh(), self.fresh(), self.fresh());
                self.terminate(Term::If { cond: is_undef, then: undef_bb, else_: adapt_bb });
                self.start(undef_bb);
                self.fn_meta_used = true;
                let len = self.rt_call("ts_fn_length", vec![callee_op.clone()], Ty::Num, Repr::F64);
                let len = self.into_temp(len, Ty::Num, Repr::F64);
                let ignored = self.into_temp(
                    RValue::Binary(
                        BinOp::Le,
                        len,
                        Operand::Const(Const::F64((param_index as f64).to_bits())),
                    ),
                    Ty::Bool,
                    Repr::Int,
                );
                self.terminate(Term::If { cond: ignored, then: skip_bb, else_: adapt_bb });
                self.start(skip_bb);
                self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(zero_of(want, repr))));
                self.terminate(Term::Goto(join));
                self.start(adapt_bb);
                let (rv, _, _) = self.adapt_one(RValue::Use(val), from, want, repr);
                self.emit(StmtKind::Assign(Place::Local(out), rv));
            } else {
                let (rv, _, _) = self.adapt_one(raw, from, want, repr);
                self.emit(StmtKind::Assign(Place::Local(out), rv));
            }
        } else {
            // The destination's ABI has no slot for an extra argument. Its
            // type allows only optional source parameters in this position.
            self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(zero_of(want, repr))));
        }
        self.terminate(Term::Goto(join));
        self.start(join);
        Operand::Copy(Place::Local(out))
    }

    pub(in crate::build) fn adapter_rest(
        &mut self,
        input: &AdapterInput<'_>,
        start: usize,
        want: &Ty,
    ) -> Operand {
        if input.sig.rest && start == input.fixed()
            && input.sig.params.last() == Some(want)
        {
            return Operand::Copy(Place::Local(input.taken[start]));
        }
        if let Ty::Tuple(parts) = want {
            let shape = self.a.tuple_shape[parts.as_slice()];
            let items = parts.iter().enumerate().map(|(i, ty)|
                self.adapter_argument(input, start + i, ty, !ty.is_opt(), Repr::F64)
            ).collect();
            let length = self.bounded_tail_length(Operand::Copy(Place::Local(input.count)), start, parts.len());
            return self.into_temp(RValue::Tuple { shape, items, length, on_stack: false }, want.clone(), Repr::F64);
        }
        if let Ty::Sum(u) = want.inner() {
            let members: Vec<Ty> = self.a.sums[*u as usize].members.clone();
            let out = self.temp(want.clone(), Repr::F64);
            let join = self.fresh();
            let tail = self.into_temp(
                RValue::Binary(
                    BinOp::Sub,
                    Operand::Copy(Place::Local(input.count)),
                    Operand::Const(Const::Int(start as i64)),
                ),
                Ty::Num,
                Repr::Int,
            );
            let mut tuples: Vec<Ty> = members
                .iter()
                .filter(|m| matches!(m.peel_opt(), Ty::Tuple(_)))
                .cloned()
                .collect();
            tuples.sort_by_key(|m| match m.peel_opt() {
                Ty::Tuple(p) => p.len(),
                _ => usize::MAX,
            });
            let fallback: Option<Ty> = members
                .iter()
                .find(|m| matches!(m.inner(), Ty::Array(_) | Ty::OpenTuple(_)))
                .cloned();
            let total_arms = tuples.len() + usize::from(fallback.is_some());
            if total_arms == 0 {
                return zero_of(want, Repr::F64);
            }
            for (idx, arm_ty) in tuples.iter().enumerate() {
                let is_last = idx + 1 == total_arms;
                let hit = self.fresh();
                let next = self.fresh();
                if is_last {
                    self.terminate(Term::Goto(hit));
                } else {
                    let Ty::Tuple(parts) = arm_ty.peel_opt() else { unreachable!() };
                    let cond = self.into_temp(
                        RValue::Binary(
                            BinOp::Le,
                            tail.clone(),
                            Operand::Const(Const::Int(parts.len() as i64)),
                        ),
                        Ty::Bool,
                        Repr::Int,
                    );
                    self.terminate(Term::If { cond, then: hit, else_: next });
                }
                self.start(hit);
                let built = self.adapter_rest(input, start, arm_ty.peel_opt());
                let (packed, _, _) = self.convert(RValue::Use(built), arm_ty.peel_opt().clone(), Repr::F64, want, Repr::F64);
                self.emit(StmtKind::Assign(Place::Local(out), packed));
                self.terminate(Term::Goto(join));
                if !is_last {
                    self.start(next);
                }
            }
            if let Some(fb) = fallback {
                let built = self.adapter_rest(input, start, &fb);
                let (packed, _, _) = self.convert(RValue::Use(built), fb, Repr::F64, want, Repr::F64);
                self.emit(StmtKind::Assign(Place::Local(out), packed));
                self.terminate(Term::Goto(join));
            }
            self.start(join);
            return Operand::Copy(Place::Local(out));
        }
        let elem = match want.inner() {
            Ty::Array(e) => (**e).clone(),
            Ty::OpenTuple(ot) => match &ot.array {
                Ty::Array(e) => (**e).clone(),
                _ => ot.rest.clone(),
            },
            Ty::Unknown | Ty::Any => Ty::Unknown,
            _ => unreachable!("a checked rest is a tuple or array: {want:?}"),
        };
        let elem_repr = self.elem_r(&elem);
        let array_ty = if matches!(want.inner(), Ty::Unknown | Ty::Any) {
            Ty::Array(Arc::new(elem.clone()))
        } else {
            want.clone()
        };
        let array = self.into_temp(RValue::Array {
            elem: elem.clone(), elem_repr, items: Vec::new(), on_stack: false
        }, array_ty, Repr::F64);
        // Fixed slots and a tuple rest have statically known positions. A
        // count test avoids adding omitted optional arguments to the array.
        let fixed_end = if input.sig.unbounded_rest() { input.fixed() }
            else { input.sig.positional_count() };
        for index in start..fixed_end {
            let yes = self.fresh();
            let next = self.fresh();
            let has = self.into_temp(RValue::Binary(BinOp::Gt,
                Operand::Copy(Place::Local(input.count)), Operand::Const(Const::Int(index as i64))),
                Ty::Bool, Repr::Int);
            self.terminate(Term::If { cond: has, then: yes, else_: next });
            self.start(yes);
            let value = self.adapter_argument(input, index, &elem, false, elem_repr);
            self.push_array(&array, value, &elem, elem_repr);
            self.terminate(Term::Goto(next));
            self.start(next);
        }
        if input.sig.unbounded_rest() {
            let fixed = input.fixed();
            let from = match input.sig.params[fixed].inner() {
                Ty::Array(e) => (**e).clone(),
                Ty::OpenTuple(ot) => match &ot.array {
                    Ty::Array(e) => (**e).clone(),
                    _ => ot.rest.clone(),
                },
                Ty::Unknown | Ty::Any => Ty::Unknown,
                other => unreachable!("unbounded rest must be array or open tuple: {other:?}"),
            };
            let base = input.taken[fixed];
            let index = self.temp(Ty::Num, Repr::Int);
            self.emit(StmtKind::Assign(Place::Local(index),
                RValue::Use(Operand::Const(Const::Int(start.saturating_sub(fixed) as i64)))));
            let head = self.fresh();
            let body = self.fresh();
            let exit = self.fresh();
            self.terminate(Term::Goto(head));
            self.start(head);
            let len = self.into_temp(RValue::Len(Operand::Copy(Place::Local(base))), Ty::Num, Repr::Int);
            let more = self.into_temp(RValue::Binary(BinOp::Lt,
                Operand::Copy(Place::Local(index)), len), Ty::Bool, Repr::Int);
            self.terminate(Term::If { cond: more, then: body, else_: exit });
            self.start(body);
            let raw = RValue::Load(Place::Index { base,
                index: Box::new(Operand::Copy(Place::Local(index))) });
            let (raw, _, _) = self.convert(raw, from.clone(), self.elem_r(&from), &from, Repr::F64);
            let (rv, ty, repr) = self.adapt_one(raw, from, &elem, elem_repr);
            let value = self.materialise(rv, ty, repr);
            self.push_array(&array, value, &elem, elem_repr);
            self.emit(StmtKind::Assign(Place::Local(index), RValue::Binary(BinOp::Add,
                Operand::Copy(Place::Local(index)), Operand::Const(Const::Int(1)))));
            self.terminate(Term::Goto(head));
            self.start(exit);
        }
        array
    }

    /// Start a closure or witness adapter with the same argument-count ABI.
    pub(in crate::build) fn start_adapter_body(
        &mut self,
        func: &str,
        dst: &crate::ty::FnTy,
        receiver: Ty,
        env_shape: Option<u32>,
    ) -> (LocalId, Vec<LocalId>, LocalId) {
        let (env, _, taken, count) = self.start_adapter_body_with(func, dst, receiver, env_shape, None);
        (env, taken, count)
    }

    /// The same, with the receiver slot a method entry takes after its
    /// environment: an adapter standing in a method slot is called with the
    /// object first, and hands it on to a target that takes one.
    pub(in crate::build) fn start_adapter_body_with(
        &mut self,
        func: &str,
        dst: &crate::ty::FnTy,
        receiver: Ty,
        env_shape: Option<u32>,
        this: Option<Ty>,
    ) -> (LocalId, Option<LocalId>, Vec<LocalId>, LocalId) {
        self.body = Body::new(func.to_string(), (dst.ret.clone(), Repr::F64));
        self.body.env_shape = env_shape;
        self.vars.clear();
        self.loops.clear();
        self.labels.clear();
        self.unwind.clear();
        self.unwind_entry.clear();
        let env = self.body.new_local(receiver, Repr::F64, Some("receiver".into()));
        self.body.params.push(env);
        let this_local = this.map(|t| {
            let l = self.body.new_local(t, Repr::F64, Some("this".into()));
            self.body.params.push(l);
            l
        });
        let mut taken = Vec::new();
        for (i, t) in dst.params.iter().enumerate() {
            let param_ty = if dst.rest
                && i + 1 == dst.params.len()
                && matches!(t.inner(), Ty::Unknown | Ty::Any)
            {
                Ty::Array(Arc::new(Ty::Unknown))
            } else {
                t.clone()
            };
            let l = self.body.new_local(param_ty, Repr::F64, Some(format!("p{i}")));
            self.body.params.push(l);
            taken.push(l);
        }
        // The count the caller wrote, which this hands on unchanged: what the
        // body behind the slot sees is what the program wrote at the call and
        // not the arity this adapter fills in.
        let count = self.body.new_local(Ty::Num, Repr::Int, Some("argc".into()));
        self.body.params.push(count);
        self.body.argc = Some(count);
        let entry = self.fresh();
        self.reachable.clear();
        self.start_entry(entry);

        (env, this_local, taken, count)
    }

    /// Adapt source positions once for closure and witness calls alike.
    pub(in crate::build) fn adapter_arguments(
        &mut self,
        input: &AdapterInput<'_>,
        src: &crate::ty::FnTy,
        reprs: &[Repr],
    ) -> Vec<Operand> {
        self.adapter_arguments_with_callee(input, src, reprs, None)
    }

    fn adapter_arguments_with_callee(
        &mut self,
        input: &AdapterInput<'_>,
        src: &crate::ty::FnTy,
        reprs: &[Repr],
        callee: Option<&Operand>,
    ) -> Vec<Operand> {
        let fixed = src.params.len() - usize::from(src.rest);
        let mut given = Vec::new();
        for (i, want) in src.params.iter().enumerate().take(fixed) {
            let prior_all_required = src.params[..i].iter().all(|p| !p.is_opt());
            given.push(self.adapter_argument_with_callee(
                input,
                i,
                want,
                i < src.min_args && !want.is_opt(),
                reprs.get(i).copied().unwrap_or(Repr::F64),
                if prior_all_required { callee } else { None },
            ));
        }
        if src.rest {
            given.push(self.adapter_rest(input, fixed, &src.params[fixed]));
        }
        given
    }

    /// Finish an adapter through normal conversion and ownership lowering.
    pub(in crate::build) fn finish_adapter_body(
        &mut self, rv: RValue, ret: Ty, repr: Repr, want: &Ty,
    ) -> Body {
        if *want == Ty::Void || *want == Ty::Never {
            self.into_temp(rv, ret, repr);
            self.terminate(Term::Return(None));
        } else if ret == Ty::Void || ret == Ty::Never {
            self.into_temp(rv, ret, repr);
            let out = self.into_temp(RValue::Use(zero_of(want, Repr::F64)), want.clone(), Repr::F64);
            self.terminate(Term::Return(Some(out)));
        } else {
            let v = self.into_temp(rv, ret.clone(), repr);
            let (rv, _, _) = self.convert(RValue::Use(v), ret.clone(), repr, &ret, Repr::F64);
            let (rv, _, _) = self.adapt_one(rv, ret, want, Repr::F64);
            let out = self.into_temp(rv, want.clone(), Repr::F64);
            self.terminate(Term::Return(Some(out)));
        }
        std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int)))
    }

    /// Convert a freshly allocated `TsMap` (`Record<string, unknown>`) created
    /// by constructor adaptation to a target receiver or return type, keeping
    /// the live map (with its prototype chain) intact whenever `want` is
    /// `any`, `unknown`, `Iface`, `Dict`, or a `Sum` carrying one.
    fn adapt_constructed_obj(
        &mut self,
        obj: Operand,
        dict_ty: &Ty,
        want: &Ty,
    ) -> (RValue, Ty, Repr) {
        if matches!(want.inner(), Ty::Any | Ty::Unknown | Ty::Iface(_) | Ty::Dict(_))
            || (matches!(want.inner(), Ty::Sum(_))
                && self.tagged_member_for(want.inner(), dict_ty).is_some())
        {
            self.convert(RValue::Use(obj), dict_ty.clone(), Repr::F64, want, Repr::F64)
        } else if matches!(want.inner(), Ty::Sum(_))
            && let Some(iface_member) = self.a.tagged_members(want.inner()).and_then(|ms| {
                ms.into_iter().find(|m| matches!(m.inner(), Ty::Iface(_)))
            })
        {
            let (iv, it, ir) =
                self.convert(RValue::Use(obj), dict_ty.clone(), Repr::F64, &iface_member, Repr::F64);
            self.convert(iv, it, ir, want, Repr::F64)
        } else {
            let (unk, _, _) =
                self.convert(RValue::Use(obj), dict_ty.clone(), Repr::F64, &Ty::Unknown, Repr::F64);
            self.adapt_one(unk, Ty::Unknown, want, Repr::F64)
        }
    }

    /// A closure adapter loads its target from the environment and shares
    /// argument and result conversion with structural witness entries.
    fn fn_adapter_body(
        &mut self,
        func: &str,
        src: &crate::ty::FnTy,
        dst: &crate::ty::FnTy,
        env_shape: u32,
    ) -> Body {
        // Adapting a regular JS function into a constructor signature (`new (...) => R`):
        // implement ECMA-262 `[[Construct]]` by creating a fresh `TsMap` with
        // `callee.prototype` via `ts_map_new_proto`, invoking `callee` with the new
        // object as `this`, and returning the call result iff it is a JS object.
        if dst.construct && !src.construct {
            let (env, _this_local, taken, count) =
                self.start_adapter_body_with(func, dst, Ty::Undef, Some(env_shape), None);
            let callee = self.into_temp(
                RValue::Load(Place::Field { base: env, index: 0, owner: FieldOwner::Env(env_shape) }),
                Ty::Fn(Arc::new(src.clone())),
                Repr::F64,
            );
            let dict_ty = Ty::Dict(Arc::new(Ty::Unknown));
            let proto_key = Operand::Const(Const::Str(self.intern("prototype")));
            let proto_rv = self.rt_call(
                "ts_function_property_get",
                vec![callee.clone(), proto_key, Operand::Const(Const::Int(1))],
                Ty::Unknown,
                Repr::F64,
            );
            let proto = self.into_temp(proto_rv, Ty::Unknown, Repr::F64);
            let get_cb = Operand::Const(Const::FnRef(self.map_proto_getter()));
            let has_cb = match self.property_has_getter(&Ty::Unknown, true) {
                Ok(name) => Operand::Const(Const::FnRef(name)),
                Err(e) => {
                    self.record(e);
                    Operand::Const(Const::Undef)
                }
            };
            let obj_rv = self.rt_call(
                "ts_map_new_proto",
                vec![proto, get_cb, has_cb],
                dict_ty.clone(),
                Repr::F64,
            );
            let obj = self.into_temp(obj_rv, dict_ty.clone(), Repr::F64);
            let input = AdapterInput { sig: dst, taken: &taken, count };
            let mut given = self.adapter_arguments(&input, src, &[]);
            let stashed_this = if let Some(src_this) = &src.this_param {
                let (rv, ty, repr) = self.adapt_constructed_obj(obj.clone(), &dict_ty, src_this);
                let this_arg = self.materialise(rv, ty, repr);
                given.insert(0, this_arg);
                false
            } else {
                let (boxed_rv, _, _) = self.convert(
                    RValue::Use(obj.clone()),
                    dict_ty.clone(),
                    Repr::F64,
                    &Ty::Unknown,
                    Repr::F64,
                );
                let boxed_obj = self.materialise(boxed_rv, Ty::Unknown, Repr::F64);
                let set_t = self.rt_call(
                    "ts_method_this_set",
                    vec![callee.clone(), boxed_obj],
                    Ty::Void,
                    Repr::Int,
                );
                self.emit(StmtKind::Eval(set_t));
                true
            };
            let ret = src.ret.clone();
            let call_rv = self.closure_call_n(
                Callee::Closure(callee),
                given,
                Operand::Copy(Place::Local(count)),
                ret.clone(),
                Repr::F64,
            );
            let always_prim = matches!(
                ret.inner(),
                Ty::Void
                    | Ty::Never
                    | Ty::Undef
                    | Ty::Null
                    | Ty::Num
                    | Ty::NumSet(_)
                    | Ty::Str
                    | Ty::StrLit(_)
                    | Ty::StrSet(_)
                    | Ty::Bool
                    | Ty::BoolLit(_)
                    | Ty::BigInt
                    | Ty::Symbol
                    | Ty::UniqueSym(_)
            );
            if always_prim {
                if crate::mir::rc_managed(&ret) {
                    let _ = self.into_temp(call_rv, ret, Repr::F64);
                } else {
                    self.emit(StmtKind::Eval(call_rv));
                }
                if stashed_this {
                    let clear_t = self.rt_call("ts_method_this_clear", vec![], Ty::Void, Repr::Int);
                    self.emit(StmtKind::Eval(clear_t));
                }
                if dst.ret == Ty::Void || dst.ret == Ty::Never {
                    self.terminate(Term::Return(None));
                    return std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int)));
                }
                let (out_rv, out_ty, out_r) = self.adapt_constructed_obj(obj, &dict_ty, &dst.ret);
                let out = self.into_temp(out_rv, out_ty, out_r);
                self.terminate(Term::Return(Some(out)));
                return std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int)));
            }
            let inner_is_obj = matches!(
                ret.inner(),
                Ty::Shape(_) | Ty::Class(_) | Ty::Iface(_) | Ty::Dict(_) | Ty::Fn(_) | Ty::Array(_) | Ty::Tuple(_)
            );
            if !ret.is_opt() && inner_is_obj {
                if stashed_this {
                    let res = self.into_temp(call_rv, ret.clone(), Repr::F64);
                    let clear_t = self.rt_call("ts_method_this_clear", vec![], Ty::Void, Repr::Int);
                    self.emit(StmtKind::Eval(clear_t));
                    return self.finish_adapter_body(RValue::Use(res), ret, Repr::F64, &dst.ret);
                }
                return self.finish_adapter_body(call_rv, ret, Repr::F64, &dst.ret);
            }
            let res = self.into_temp(call_rv, ret.clone(), Repr::F64);
            if stashed_this {
                let clear_t = self.rt_call("ts_method_this_clear", vec![], Ty::Void, Repr::Int);
                self.emit(StmtKind::Eval(clear_t));
            }
            if dst.ret == Ty::Void || dst.ret == Ty::Never {
                self.terminate(Term::Return(None));
                return std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int)));
            }
            let (ret_res, ret_obj) = (self.fresh(), self.fresh());
            if ret.is_opt() && inner_is_obj {
                let is_null = self.is_nullish(res.clone(), &ret);
                self.terminate(Term::If { cond: is_null, then: ret_obj, else_: ret_res });
            } else {
                let (res_unk_rv, _, _) =
                    self.convert(RValue::Use(res.clone()), ret.clone(), Repr::F64, &Ty::Unknown, Repr::F64);
                let res_unk = self.materialise(res_unk_rv, Ty::Unknown, Repr::F64);
                let is_obj_rv = self.rt_call("ts_is_js_object", vec![res_unk], Ty::Bool, Repr::Int);
                let is_obj = self.into_temp(is_obj_rv, Ty::Bool, Repr::Int);
                self.terminate(Term::If { cond: is_obj, then: ret_res, else_: ret_obj });
            }
            self.start(ret_res);
            let (rv, _, _) = self.adapt_one(RValue::Use(res), ret, &dst.ret, Repr::F64);
            let out = self.into_temp(rv, dst.ret.clone(), Repr::F64);
            self.terminate(Term::Return(Some(out)));
            self.start(ret_obj);
            let (rv, out_ty, out_r) = self.adapt_constructed_obj(obj, &dict_ty, &dst.ret);
            let out = self.into_temp(rv, out_ty, out_r);
            self.terminate(Term::Return(Some(out)));
            return std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int)));
        }

        let is_boxed_this = |t: &Ty| {
            matches!(t, Ty::Any)
                || matches!(t, Ty::Opt(inner, _) if matches!(**inner, Ty::Any))
                || matches!(t.inner(), Ty::Sum(_))
        };
        let this = dst.this_param.as_ref().map(|t| {
            if is_boxed_this(t)
                || (src.this_param.as_deref() == Some(&Ty::Any)
                    && !matches!(t.inner(), Ty::Unknown | Ty::Iface(_)))
                || (src.this_param.is_none()
                    && !matches!(t.inner(), Ty::Unknown | Ty::Iface(_))
                    && t.is_ptr())
            {
                (**t).clone()
            } else {
                Ty::Undef
            }
        });
        let (env, this_local, taken, count) =
            self.start_adapter_body_with(func, dst, Ty::Undef, Some(env_shape), this);
        let callee = self.into_temp(
            RValue::Load(Place::Field { base: env, index: 0, owner: FieldOwner::Env(env_shape) }),
            Ty::Fn(Arc::new(src.clone())), Repr::F64,
        );
        let input = AdapterInput { sig: dst, taken: &taken, count };
        let mut given = self.adapter_arguments_with_callee(&input, src, &[], Some(&callee));
        // A target taking a receiver is handed the one this was called
        // with, or any pending method `this` stashed via `ts_method_this_set`
        // for this callee, falling back to `undefined` when called unbound.
        if let Some(src_this) = &src.this_param {
            let recv = match this_local {
                Some(l) => {
                    let raw = Operand::Copy(Place::Local(l));
                    let dst_this = dst.this_param.as_deref();
                    if let Some(dt) = dst_this
                        && is_boxed_this(dt)
                        && !is_boxed_this(src_this)
                        && **src_this != Ty::Unknown
                    {
                        let from_ty = if matches!(dt, Ty::Any)
                            || matches!(dt, Ty::Opt(inner, _) if matches!(**inner, Ty::Any))
                        {
                            Ty::Unknown
                        } else {
                            dt.clone()
                        };
                        let absent = self.into_temp(
                            RValue::Binary(BinOp::Eq, raw.clone(), Operand::Const(Const::Undef)),
                            Ty::Bool,
                            Repr::Int,
                        );
                        let (none, some, join) = (self.fresh(), self.fresh(), self.fresh());
                        let slot = self.body.new_local((**src_this).clone(), Repr::F64, Some("this_u".into()));
                        self.terminate(Term::If { cond: absent, then: none, else_: some });
                        self.start(none);
                        self.emit(StmtKind::Assign(Place::Local(slot), RValue::Use(zero_of(src_this, Repr::F64))));
                        self.terminate(Term::Goto(join));
                        self.start(some);
                        let (rv, _, _) = self.adapt_one(RValue::Use(raw), from_ty, src_this, Repr::F64);
                        self.emit(StmtKind::Assign(Place::Local(slot), rv));
                        self.terminate(Term::Goto(join));
                        self.start(join);
                        Operand::Copy(Place::Local(slot))
                    } else if **src_this == Ty::Any
                        && let Some(dt) = dst_this
                        && !matches!(dt.inner(), Ty::Any | Ty::Unknown)
                    {
                        let (rv, t, r) = self.convert(RValue::Use(raw), dt.clone(), Repr::F64, &Ty::Any, Repr::F64);
                        self.materialise(rv, t, r)
                    } else {
                        raw
                    }
                }
                None => {
                    let raw_rv = self.rt_call(
                        "ts_method_this_take",
                        vec![callee.clone()],
                        Ty::Unknown,
                        Repr::F64,
                    );
                    let raw = self.into_temp(raw_rv, Ty::Unknown, Repr::F64);
                    let absent = self.into_temp(
                        RValue::Binary(BinOp::Eq, raw.clone(), Operand::Const(Const::Undef)),
                        Ty::Bool,
                        Repr::Int,
                    );
                    let (none, some, join) = (self.fresh(), self.fresh(), self.fresh());
                    let slot = self.body.new_local((**src_this).clone(), Repr::F64, Some("this_t".into()));
                    self.terminate(Term::If { cond: absent, then: none, else_: some });
                    self.start(none);
                    if **src_this == Ty::Any {
                        let (rv, _, _) = self.convert(
                            RValue::Use(Operand::Const(Const::Undef)),
                            Ty::Undef,
                            Repr::F64,
                            src_this,
                            Repr::F64,
                        );
                        self.emit(StmtKind::Assign(Place::Local(slot), rv));
                    } else {
                        self.emit(StmtKind::Assign(
                            Place::Local(slot),
                            RValue::Use(zero_of(src_this, Repr::F64)),
                        ));
                    }
                    self.terminate(Term::Goto(join));
                    self.start(some);
                    if **src_this == Ty::Any || **src_this == Ty::Unknown {
                        self.emit(StmtKind::Assign(Place::Local(slot), RValue::Use(raw)));
                    } else {
                        let (rv, _, _) = self.adapt_one(RValue::Use(raw), Ty::Unknown, src_this, Repr::F64);
                        self.emit(StmtKind::Assign(Place::Local(slot), rv));
                    }
                    self.terminate(Term::Goto(join));
                    self.start(join);
                    Operand::Copy(Place::Local(slot))
                }
            };
            given.insert(0, recv);
        }
        // When the caller passed a receiver (`dst.this_param.is_some()`) to a
        // callee whose static signature has `this_param: None`, `callee` may
        // itself be an adapter wrapping a `this`-taking method. Stash the
        // receiver in the runtime method-`this` slot across the call so an
        // inner adapter can recover it via `ts_method_this_take`.
        let mut stashed_this = false;
        if src.this_param.is_none()
            && let Some(l) = this_local
        {
            let dt = self.body.locals[l as usize].ty.clone();
            if dt == Ty::Undef
                && let Some(dst_this) = dst.this_param.as_deref()
                && let Ty::Iface(view) = dst_this.inner()
                && self.a.slot_of(&Ty::Unknown, &Ty::Described).is_some()
            {
                let raw = Operand::Copy(Place::Local(l));
                let absent = self.into_temp(
                    RValue::Binary(BinOp::Eq, raw.clone(), Operand::Const(Const::Undef)),
                    Ty::Bool,
                    Repr::Int,
                );
                let (skip, present) = (self.fresh(), self.fresh());
                self.terminate(Term::If { cond: absent, then: skip, else_: present });
                self.start(present);
                self.ensure_views(*view);
                let iface_ty = Ty::Iface(*view);
                let viewed = self.into_temp(
                    RValue::ViewOf { value: raw, view: *view },
                    iface_ty.clone(),
                    Repr::F64,
                );
                let (boxed_rv, _, _) =
                    self.convert(RValue::Use(viewed), iface_ty, Repr::F64, &Ty::Unknown, Repr::F64);
                let boxed_this = self.materialise(boxed_rv, Ty::Unknown, Repr::F64);
                let set_t = self.rt_call(
                    "ts_method_this_set",
                    vec![callee.clone(), boxed_this],
                    Ty::Void,
                    Repr::Int,
                );
                self.emit(StmtKind::Eval(set_t));
                self.terminate(Term::Goto(skip));
                self.start(skip);
                stashed_this = true;
            } else if dt == Ty::Undef
                && let Some(dst_this) = dst.this_param.as_deref()
                && *dst_this.inner() == Ty::Unknown
            {
                let raw = Operand::Copy(Place::Local(l));
                let tag = self.into_temp(RValue::SumTag(raw.clone()), Ty::Num, Repr::Int);
                let is_tagged = self.into_temp(
                    RValue::Binary(BinOp::Ne, tag, Operand::Const(Const::Int(0))),
                    Ty::Bool,
                    Repr::Int,
                );
                let (skip, present) = (self.fresh(), self.fresh());
                self.terminate(Term::If { cond: is_tagged, then: present, else_: skip });
                self.start(present);
                let set_t = self.rt_call(
                    "ts_method_this_set",
                    vec![callee.clone(), raw],
                    Ty::Void,
                    Repr::Int,
                );
                self.emit(StmtKind::Eval(set_t));
                self.terminate(Term::Goto(skip));
                self.start(skip);
                stashed_this = true;
            } else if dt != Ty::Undef && dt != Ty::Void && dt != Ty::Never && self.can_widen_to_unknown(&dt) {
                let raw = Operand::Copy(Place::Local(l));
                if matches!(dt, Ty::Any)
                    || matches!(&dt, Ty::Opt(inner, _) if matches!(**inner, Ty::Any))
                {
                    let set_t = self.rt_call(
                        "ts_method_this_set",
                        vec![callee.clone(), raw],
                        Ty::Void,
                        Repr::Int,
                    );
                    self.emit(StmtKind::Eval(set_t));
                } else {
                    let absent = self.into_temp(
                        RValue::Binary(BinOp::Eq, raw.clone(), Operand::Const(Const::Undef)),
                        Ty::Bool,
                        Repr::Int,
                    );
                    let (skip, present) = (self.fresh(), self.fresh());
                    self.terminate(Term::If { cond: absent, then: skip, else_: present });
                    self.start(present);
                    let (boxed_rv, _, _) =
                        self.convert(RValue::Use(raw), dt, Repr::F64, &Ty::Unknown, Repr::F64);
                    let boxed_this = self.materialise(boxed_rv, Ty::Unknown, Repr::F64);
                    let set_t = self.rt_call(
                        "ts_method_this_set",
                        vec![callee.clone(), boxed_this],
                        Ty::Void,
                        Repr::Int,
                    );
                    self.emit(StmtKind::Eval(set_t));
                    self.terminate(Term::Goto(skip));
                    self.start(skip);
                }
                stashed_this = true;
            }
        }
        let ret = src.ret.clone();
        let rv = self.closure_call_n(
            Callee::Closure(callee),
            given,
            Operand::Copy(Place::Local(count)),
            ret.clone(),
            Repr::F64,
        );
        if stashed_this {
            let rv = if ret == Ty::Void || ret == Ty::Never {
                self.emit(StmtKind::Eval(rv));
                RValue::Use(Operand::Const(Const::Undef))
            } else {
                let res = self.into_temp(rv, ret.clone(), Repr::F64);
                RValue::Use(res)
            };
            let clear_t = self.rt_call("ts_method_this_clear", vec![], Ty::Void, Repr::Int);
            self.emit(StmtKind::Eval(clear_t));
            return self.finish_adapter_body(rv, ret, Repr::F64, &dst.ret);
        }
        self.finish_adapter_body(rv, ret, Repr::F64, &dst.ret)
    }

    /// Emit all lifted MIR bodies for a specialized prototype-factory call site:
    /// every specialized method/getter/setter on `site.class`, its `ts.<class>.ctor`
    /// helper (when `ctor_runs`), its direct static constructor wrapper `site.wrapper_fn`,
    /// and its closure thunk `site.thunk_fn`. Guarded by `self.lifted` so it runs once.
    pub(in crate::build) fn build_factory_site_bodies(
        &mut self,
        site: &crate::infer::FactorySite,
    ) -> R<()> {
        if !self.lifted.insert(site.wrapper_fn.clone()) {
            return Ok(());
        }
        for member in &site.members {
            let built = self.build_factory_member(site, member, false)?;
            self.extra.push(built);
        }
        if site.ctor_runs {
            let ctor_body = self.build_factory_ctor(site)?;
            self.extra.push(ctor_body);
        }
        let wrapper_body = self.build_factory_wrapper(site);
        self.extra.push(wrapper_body);
        let thunk_body = self.build_factory_thunk(site);
        self.extra.push(thunk_body);
        Ok(())
    }

    pub(in crate::build) fn build_factory_member(
        &mut self,
        site: &crate::infer::FactorySite,
        member: &crate::infer::FactorySiteMember,
        detached: bool,
    ) -> R<Body> {
        let Some(ci) = self.a.classes.get(&site.class) else {
            return err(
                member.file,
                self.span,
                format!("specialized factory class `{}` is missing", site.class),
            );
        };
        let sig = match member.kind {
            crate::infer::MixinMemberKind::Method => ci.methods.get(&member.name),
            crate::infer::MixinMemberKind::Get => ci.getters.get(&member.name),
            crate::infer::MixinMemberKind::Set => ci.setters.get(&member.name),
            crate::infer::MixinMemberKind::Field => None,
        }
        .cloned();
        let Some(sig) = sig else {
            return err(
                member.file,
                self.span,
                format!("`{}.{}` has no signature", site.class, member.name),
            );
        };

        let graph = self.graph;
        let unit = graph.unit(member.file);
        let Some(local) = unit.local_node_id(member.node) else {
            return err(
                member.file,
                self.span,
                format!("`{}.{}` AST node not found", site.class, member.name),
            );
        };
        let (params, lam_body, span): (&'a FormalParameters<'a>, LamBody<'a>, Span) =
            match unit.semantic.nodes().kind(local) {
                oxc_ast::AstKind::Function(f) => {
                    let Some(fb) = &f.body else {
                        return err(member.file, f.span, "factory method has no body");
                    };
                    (&f.params, LamBody::Block(fb), f.span)
                }
                oxc_ast::AstKind::ArrowFunctionExpression(a) => {
                    let body = match &a.body {
                        ArrowFunctionBody::FunctionBody(fb) => LamBody::Block(fb),
                        other => match other.as_expression() {
                            Some(e) => LamBody::Expr(e),
                            None => return err(member.file, a.span, "factory arrow has no body"),
                        },
                    };
                    (&a.params, body, a.span)
                }
                _ => return err(member.file, self.span, "factory member is not a function"),
            };

        let saved = self.swap_out();
        let save_file = std::mem::replace(&mut self.file, member.file);
        let save_scope = std::mem::replace(&mut self.scope, site.scope);
        let save_span = std::mem::replace(&mut self.span, span);
        let save_unwind_entry = std::mem::take(&mut self.unwind_entry);
        let save_param_cells = std::mem::take(&mut self.param_cells);
        let save_param_boxes = std::mem::take(&mut self.param_boxes);
        let save_param_patterns = std::mem::take(&mut self.param_patterns);
        let save_owned_rest = self.owned_rest.take();

        let res = (|| -> R<Body> {
            self.detached = detached;
            let raw = sig.ll_name.trim_start_matches('@');
            let name = if detached { format!("{raw}.detached") } else { raw.to_string() };
            self.body = Body::new(name, (sig.ret.clone(), sig.ret_repr));
            self.body.self_class = Some(site.class.clone());
            self.body.is_async = sig.is_async;

            let this = self.body.new_local(
                Ty::Class(site.class.clone()),
                Repr::F64,
                Some("this".into()),
            );
            self.body.params.push(this);
            self.this_local = Some(this);

            for (i, p) in params.items.iter().enumerate() {
                let ty = sig.params.get(i).cloned().unwrap_or(Ty::Void);
                let repr = sig.param_repr.get(i).copied().unwrap_or(Repr::F64);
                self.bind_param(&p.pattern, p.initializer.as_deref(), ty, repr);
            }
            if let Some(rest) = &params.rest {
                let i = params.items.len();
                let ty = sig.params.get(i).cloned().unwrap_or(Ty::Void);
                let repr = sig.param_repr.get(i).copied().unwrap_or(Repr::F64);
                let l = self.bind_param(&rest.rest.argument, None, ty, repr);
                self.own_rest(&rest.rest.argument, l);
            }
            let named = params.items.len() + usize::from(params.rest.is_some());
            self.bind_unnamed_params(named, &sig.params, &sig.param_repr);
            self.reserve_argc(sig.takes_argc());

            let entry = self.fresh();
            self.reachable.clear();
            self.start_entry(entry);

            if member.from_template {
                if let Some(opt_sid) = site.options_shape {
                    let opt_g = crate::infer::Analysis::static_global(&site.class, "@@factory_options");
                    let ol = self.body.new_local(
                        Ty::Shape(opt_sid),
                        Repr::F64,
                        Some("options".into()),
                    );
                    self.emit(StmtKind::Assign(
                        Place::Local(ol),
                        RValue::Load(Place::Global(opt_g)),
                    ));
                    self.vars.insert(site.options_sym, ol);
                    if site.proto_options_sym != site.options_sym {
                        self.vars.insert(site.proto_options_sym, ol);
                    }
                }
                if member.file == site.factory_file {
                    for pre in &site.pre_consts {
                        let pre_g =
                            crate::infer::Analysis::static_global(&site.class, &pre.static_field);
                        let pl = self.body.new_local(
                            pre.ty.clone(),
                            Repr::F64,
                            Some(pre.static_field.clone()),
                        );
                        self.emit(StmtKind::Assign(
                            Place::Local(pl),
                            RValue::Load(Place::Global(pre_g)),
                        ));
                        self.vars.insert(pre.sym, pl);
                    }
                }
            }

            self.create_param_cells();
            self.flush_param_cells();
            self.unpack_params()?;
            if sig.reads_arguments {
                let shift = self.body.params.len() - sig.params.len() - 1;
                let parameters = self.body.params[shift..shift + sig.params.len()].to_vec();
                let argc = self.argc.expect("arguments needs a count");
                let synthetic_rest = sig.rest && params.rest.is_none();
                if sig.arguments_length_only || self.params_immutable(params) {
                    self.prepare_lazy_arguments(
                        parameters,
                        sig.rest,
                        argc,
                        sig.arguments_length_only,
                        synthetic_rest,
                    );
                } else {
                    self.materialize_arguments(&parameters, sig.rest, argc)?;
                }
            }
            self.parameter_defaults(params, &sig.params, &sig.param_repr)?;
            match lam_body {
                LamBody::Block(fb) => {
                    self.scoped(&fb.statements)?;
                    if sig.ret == Ty::Void {
                        self.terminate(Term::Return(None));
                    } else if crate::infer::check::voidable_ret(&sig.ret) {
                        let v = self.into_temp(
                            RValue::Use(Operand::Const(Const::Undef)),
                            sig.ret.clone(),
                            Repr::F64,
                        );
                        self.terminate(Term::Return(Some(v)));
                    } else {
                        self.terminate(Term::Unreachable);
                    }
                }
                LamBody::Expr(e) => {
                    if sig.ret == Ty::Void {
                        let (rv, t, r) = self.expr(e)?;
                        self.into_temp(rv, t, r);
                        self.terminate(Term::Return(None));
                    } else {
                        let (rv, _, _) = self.expr_as(e, &sig.ret, sig.ret_repr)?;
                        let out = self.into_temp(rv, sig.ret.clone(), sig.ret_repr);
                        self.terminate(Term::Return(Some(out)));
                    }
                }
            }
            Ok(std::mem::replace(
                &mut self.body,
                Body::new(String::new(), (Ty::Void, Repr::Int)),
            ))
        })();

        self.owned_rest = save_owned_rest;
        self.param_patterns = save_param_patterns;
        self.param_boxes = save_param_boxes;
        self.param_cells = save_param_cells;
        self.unwind_entry = save_unwind_entry;
        self.span = save_span;
        self.scope = save_scope;
        self.file = save_file;
        self.swap_in(saved);
        res
    }

    fn build_factory_ctor(&mut self, site: &crate::infer::FactorySite) -> R<Body> {
        let graph = self.graph;
        let unit = graph.unit(site.factory_file);
        let Some(local) = unit.local_node_id(site.ctor_fn) else {
            return err(site.factory_file, self.span, "factory constructor AST node not found");
        };
        let oxc_ast::AstKind::Function(f) = unit.semantic.nodes().kind(local) else {
            return err(site.factory_file, self.span, "factory constructor is not a function");
        };
        let Some(fbody) = &f.body else {
            return err(site.factory_file, f.span, "factory constructor has no body");
        };

        let saved = self.swap_out();
        let save_file = std::mem::replace(&mut self.file, site.factory_file);
        let save_scope = std::mem::replace(&mut self.scope, site.scope);
        let save_span = std::mem::replace(&mut self.span, f.span);
        let save_unwind_entry = std::mem::take(&mut self.unwind_entry);
        let save_param_cells = std::mem::take(&mut self.param_cells);
        let save_param_boxes = std::mem::take(&mut self.param_boxes);
        let save_param_patterns = std::mem::take(&mut self.param_patterns);
        let save_owned_rest = self.owned_rest.take();

        let res = (|| -> R<Body> {
            self.body = Body::new(format!("ts.{}.ctor", site.class), (Ty::Void, Repr::Int));
            self.body.self_class = Some(site.class.clone());
            let this = self.body.new_local(
                Ty::Class(site.class.clone()),
                Repr::F64,
                Some("this".into()),
            );
            self.body.params.push(this);
            self.this_local = Some(this);

            let param_repr = vec![Repr::F64; site.params.len()];
            for (i, p) in f.params.items.iter().enumerate() {
                let ty = site.params.get(i).cloned().unwrap_or(Ty::Unknown);
                self.bind_param(&p.pattern, p.initializer.as_deref(), ty, Repr::F64);
            }
            if let Some(rest) = &f.params.rest {
                let i = f.params.items.len();
                let ty = site
                    .params
                    .get(i)
                    .cloned()
                    .unwrap_or_else(|| Ty::Array(Arc::new(Ty::Unknown)));
                let l = self.bind_param(&rest.rest.argument, None, ty, Repr::F64);
                self.own_rest(&rest.rest.argument, l);
            }
            let named = f.params.items.len() + usize::from(f.params.rest.is_some());
            self.bind_unnamed_params(named, &site.params, &param_repr);
            let takes_argc = site.min_args < site.params.len() || site.rest;
            self.reserve_argc(takes_argc);

            let entry = self.fresh();
            self.reachable.clear();
            self.start_entry(entry);

            self.create_param_cells();
            self.flush_param_cells();
            self.unpack_params()?;
            self.parameter_defaults(&f.params, &site.params, &param_repr)?;
            self.scoped(&fbody.statements)?;
            self.terminate(Term::Return(None));

            Ok(std::mem::replace(
                &mut self.body,
                Body::new(String::new(), (Ty::Void, Repr::Int)),
            ))
        })();

        self.owned_rest = save_owned_rest;
        self.param_patterns = save_param_patterns;
        self.param_boxes = save_param_boxes;
        self.param_cells = save_param_cells;
        self.unwind_entry = save_unwind_entry;
        self.span = save_span;
        self.scope = save_scope;
        self.file = save_file;
        self.swap_in(saved);
        res
    }

    fn build_factory_wrapper(&mut self, site: &crate::infer::FactorySite) -> Body {
        let saved = self.swap_out();
        let save_unwind_entry = std::mem::take(&mut self.unwind_entry);

        let cls_ty = Ty::Class(site.class.clone());
        self.body = Body::new(site.wrapper_fn.clone(), (cls_ty.clone(), Repr::F64));
        let mut param_locals = Vec::with_capacity(site.params.len());
        for (i, t) in site.params.iter().enumerate() {
            let l = self.body.new_local(t.clone(), Repr::F64, Some(format!("p{i}")));
            self.body.params.push(l);
            param_locals.push(l);
        }
        let takes_argc = site.min_args < site.params.len() || site.rest;
        self.reserve_argc(takes_argc);

        let entry = self.fresh();
        self.reachable.clear();
        self.start_entry(entry);

        let obj = self.into_temp(
            RValue::New {
                class: site.class.clone(),
                args: Vec::new(),
                on_stack: false,
                ctor: false,
            },
            cls_ty,
            Repr::F64,
        );
        if site.ctor_runs {
            let mut ctor_args = Vec::with_capacity(param_locals.len() + 2);
            ctor_args.push(obj.clone());
            for l in param_locals {
                ctor_args.push(Operand::Copy(Place::Local(l)));
            }
            if let Some(argc) = self.argc {
                ctor_args.push(Operand::Copy(Place::Local(argc)));
            }
            let rv = self.call_with(
                Callee::Static(format!("ts.{}.ctor", site.class)),
                ctor_args,
                Ty::Void,
                Repr::Int,
            );
            self.emit(StmtKind::Eval(rv));
        }
        self.terminate(Term::Return(Some(obj)));

        let built = std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int)));
        self.unwind_entry = save_unwind_entry;
        self.swap_in(saved);
        built
    }

    fn build_factory_thunk(&mut self, site: &crate::infer::FactorySite) -> Body {
        let saved = self.swap_out();
        let save_unwind_entry = std::mem::take(&mut self.unwind_entry);

        let fn_ty = crate::ty::FnTy::with_rest(
            site.params.clone(),
            site.ret_ty.clone(),
            site.min_args,
            site.rest,
        );
        let (_, taken, count) = self.start_adapter_body(&site.thunk_fn, &fn_ty, Ty::Undef, None);
        let mut call_args: Vec<Operand> = taken.iter().map(|&l| Operand::Copy(Place::Local(l))).collect();
        if site.min_args < site.params.len() || site.rest {
            call_args.push(Operand::Copy(Place::Local(count)));
        }
        let cls_ty = Ty::Class(site.class.clone());
        let rv = self.call_with(
            Callee::Static(site.wrapper_fn.clone()),
            call_args,
            cls_ty.clone(),
            Repr::F64,
        );
        let built = self.finish_adapter_body(rv, cls_ty, Repr::F64, &site.ret_ty);

        self.unwind_entry = save_unwind_entry;
        self.swap_in(saved);

        let js_name = self.graph.symbol_name(site.site_sym);
        let js_len = site.min_args as u32;
        self.record_fn_meta(
            &site.thunk_fn,
            js_name,
            js_len,
            super::FnKind::Plain,
            None,
        );
        built
    }
}

fn binding_pattern_node_id(p: &BindingPattern<'_>) -> NodeId {
    match p {
        BindingPattern::BindingIdentifier(b) => b.node_id(),
        BindingPattern::ObjectPattern(o) => o.node_id(),
        BindingPattern::ArrayPattern(a) => a.node_id(),
        BindingPattern::AssignmentPattern(a) => a.node_id(),
    }
}
