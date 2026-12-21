//! `new C(...)`, for both the program's own classes and the builtin types that
//! have a constructor.

use std::sync::Arc;
use super::*;

impl<'a> Builder<'a> {
    fn new_buffer_view(&mut self, n: &'a NewExpression<'a>, width: i64, ty: Ty) -> R<(RValue, Ty, Repr)> {
        let Some(e) = n.arguments.first().and_then(|a| a.as_expression()) else {
            return err(self.file, n.span, "a buffer view needs an `ArrayBufferLike`");
        };
        let (rv, buffer_ty, repr) = self.expr(e)?;
        let buffer = self.materialise(rv, buffer_ty.clone(), repr);
        let zero = Operand::Const(Const::F64(0f64.to_bits()));
        let offset = match n.arguments.get(1).and_then(|a| a.as_expression()) {
            Some(e) => {
                let (rv, ty, repr) = self.expr_as(e, &Ty::Num, Repr::F64)?;
                self.materialise(rv, ty, repr)
            }
            None => zero.clone(),
        };
        // A length left off is not a length of zero: the view tracks
        // the buffer instead, and grows and shrinks with it.
        let (length, given) = match n.arguments.get(2).and_then(|a| a.as_expression()) {
            Some(e) => {
                let (rv, ty, repr) = self.expr_as(e, &Ty::Num, Repr::F64)?;
                (self.materialise(rv, ty, repr), 1)
            }
            None => (zero, 0),
        };
        let make = |b: &mut Self, buffer: Operand| {
            let rv = b.rt_call("ts_buffer_view", vec![buffer, Operand::Const(Const::Int(width)),
                offset.clone(), length.clone(), Operand::Const(Const::Int(given))], ty.clone(), Repr::F64);
            (rv, ty.clone(), Repr::F64)
        };
        if self.a.tagged_members(buffer_ty.inner()).is_some() {
            self.dispatch_members(buffer, &buffer_ty, ty.clone(), Repr::F64, n.span, |b, value, _| Ok(make(b, value)))
        } else {
            Ok(make(self, buffer))
        }
    }

    pub(in crate::build) fn class_environment(&mut self, class: &str) -> Option<u32> {
        let local = self.a.class_closures.get(class)?.clone();
        if let Some(shape) = self.class_envs.get(class) { return Some(*shape); }
        let saved_file = self.file;
        let saved_scope = self.scope;
        self.file = local.file;
        self.scope = local.scope;
        let shape = self.capture_layout(&local.captures, None, false, true);
        self.file = saved_file;
        self.scope = saved_scope;
        let info = &self.a.classes[class];
        if let Some(base) = &info.base {
            let ty = Ty::Fn(Arc::new(self.a.classes[base].constructor_type()));
            self.envs[shape as usize].insert(CLASS_BASE_SLOT as usize, crate::mir::EnvSlot { ll: "ptr", ty, cell: false });
        }
        if self.a.statics_on_value(class) {
            for f in &info.statics {
                self.envs[shape as usize].push(crate::mir::EnvSlot {
                    ll: f.ty.ll_repr(f.repr), ty: f.ty.clone(), cell: false,
                });
            }
        }
        self.class_envs.insert(class.to_string(), shape);
        Some(shape)
    }

    /// Each inherited body reads the environment belonging to the base
    /// constructor evaluated for this class definition.
    fn bind_base_constructors(&mut self, class: &str, obj: LocalId, mut env: LocalId, mut shape: u32) {
        let mut current = class.to_string();
        while let Some(base) = self.a.classes[&current].base.clone() {
            let Some(base_local) = self.a.class_closures.get(&base).cloned() else { break };
            let ty = Ty::Fn(Arc::new(self.a.classes[&base].constructor_type()));
            let ctor = self.into_temp(RValue::Load(Place::Field {
                base: env, index: CLASS_BASE_SLOT, owner: FieldOwner::Env(shape),
            }), ty, Repr::F64);
            let (field, _) = self.a.classes[class].field(&base_local.constructor_field).unwrap();
            self.emit(StmtKind::Assign(Place::Field {
                base: obj, index: field as u32, owner: FieldOwner::Class(class.to_string()),
            }, RValue::Use(ctor.clone())));
            let ctor = ctor.local().unwrap();
            env = self.into_temp(RValue::Load(Place::Field {
                base: ctor, index: 1, owner: FieldOwner::Closure,
            }), Ty::Undef, Repr::F64).local().unwrap();
            self.body.locals[env as usize].borrows = Some(ctor);
            shape = self.class_environment(&base).unwrap();
            current = base;
        }
    }

    pub(in crate::build) fn bind_class_environment(&mut self, class: &str, this: LocalId) -> R<()> {
        let Some(local) = self.a.class_closures.get(class).cloned() else { return Ok(()) };
        let shape = self.class_environment(class).unwrap();
        let info = &self.a.classes[class];
        let (index, field) = info.field(&local.constructor_field).unwrap();
        let ctor = self.into_temp(RValue::Load(Place::Field {
            base: this, index: index as u32, owner: FieldOwner::Class(class.to_string()),
        }), field.ty.clone(), Repr::F64).local().unwrap();
        if let Some(sym) = local.binding { self.vars.insert(sym, ctor); }
        let env = self.into_temp(RValue::Load(Place::Field {
            base: ctor, index: 1, owner: FieldOwner::Closure,
        }), Ty::Undef, Repr::F64).local().unwrap();
        self.body.locals[env as usize].borrows = Some(ctor);
        self.bind_environment(&local.captures, env, shape, self.a.class_capture_slot(class));
        Ok(())
    }

    /// A named class as a constructor closure. The closure has static
    /// identity; its entry allocates an instance and invokes the constructor.
    pub(in crate::build) fn constructor_value(&mut self, class: &str, span: Span) -> R<(RValue, Ty, Repr)> {
        if self.a.class_closures.get(class).is_some_and(|local| local.global) {
            let ty = Ty::Fn(Arc::new(self.a.classes[class].constructor_type()));
            return Ok((RValue::Load(Place::Global(Self::constructor_global(class))), ty, Repr::F64));
        }
        self.constructor_definition(class, span)
    }

    pub(in crate::build) fn constructor_global(class: &str) -> String {
        format!("g.constructor.{class}")
    }

    pub(in crate::build) fn constructor_definition(&mut self, class: &str, span: Span) -> R<(RValue, Ty, Repr)> {
        let Some(info) = self.a.classes.get(class).cloned() else {
            return err(self.file, span, "unknown constructor class");
        };
        let sig = info.constructor_type();
        let func = format!("ts.{class}.construct");
        let js_name = self.class_js_name(class);
        let base_name = info.base.clone().map(|b| self.class_js_name(&b));
        self.record_fn_meta(&func, &js_name, info.ctor_length as u32, super::FnKind::Class, base_name.as_deref());
        let local = self.a.class_closures.get(class).cloned();
        let env_shape = self.class_environment(class);
        let base_info = if let Some(local) = &local
            && let Some(heritage) = self.graph.unit(local.file).class_at(local.node)
                .and_then(|class| class.heritage.as_ref())
        {
            let (value, expr_ty, repr) = self.expr(&heritage.expression)?;
            let value = self.materialise(value, expr_ty.clone(), repr);
            let parent = value.local();
            let base = info.base.as_ref().unwrap();
            let ty = Ty::Fn(Arc::new(self.a.classes[base].constructor_type()));
            let original = self.reference_identity(value, &expr_ty);
            if let Some(local) = original.local()
                && Some(local) != parent
            {
                self.body.locals[local as usize].borrows = parent;
            }
            let base_op = self.into_temp(RValue::Use(original), ty.clone(), Repr::F64);
            Some((base_op, ty))
        } else { None };
        let mut env_values = match &local {
            Some(local) => self.capture_values(&local.captures, None, false, true, span)?,
            None => Vec::new(),
        };
        if let Some((base, _)) = &base_info { env_values.insert(CLASS_BASE_SLOT as usize, base.clone()); }
        // A static kept on the value starts as nothing and is written where
        // the class is evaluated, in the order its initialisers are written.
        if self.a.statics_on_value(class) {
            env_values.extend(info.statics.iter().map(|f| zero_of(&f.ty, f.repr)));
        }
        self.constructor_entry(class, &info, &sig, env_shape);
        let kind = if local.is_some() { ClosureKind::Class } else { ClosureKind::Static };
        let ctor_ty = Ty::Fn(Arc::new(sig));
        let closure = RValue::Closure { func, env: env_values, env_shape: env_shape.unwrap_or(0), kind, function_kind: crate::ty::FunctionKind::Ordinary };
        // ECMA-262 ClassDefinitionEvaluation: a subclass constructor inherits
        // static properties and prototype-chain members from its superclass
        // constructor (`Object.setPrototypeOf(Sub, Super)`), and a class
        // constructor exposes its own declared static fields, getters, and
        // methods for dynamic property lookup and subclass inheritance.
        let static_hooks = self.class_static_prop_hooks(class, span)?;
        if base_info.is_some() || static_hooks.is_some() {
            let ctor = self.into_temp(closure, ctor_ty.clone(), Repr::F64);
            if let Some((base, base_ty)) = base_info {
                self.set_function_prototype(ctor.clone(), base, &base_ty)?;
            }
            if let Some((sget, shas)) = static_hooks {
                let call = self.rt_call(
                    "ts_function_set_statics",
                    vec![
                        ctor.clone(),
                        Operand::Const(Const::FnRef(sget)),
                        Operand::Const(Const::FnRef(shas)),
                    ],
                    Ty::Void,
                    Repr::Int,
                );
                self.emit(StmtKind::Eval(call));
            }
            return Ok((RValue::Use(ctor), ctor_ty, Repr::F64));
        }
        Ok((closure, ctor_ty, Repr::F64))
    }

    /// The entry a class's constructor value carries, built once: it
    /// allocates an instance and runs the constructor on it. Which class a
    /// constructor value is, is which entry it carries.
    pub(in crate::build) fn constructor_entry_of(&mut self, class: &str) -> String {
        let func = format!("ts.{class}.construct");
        if let Some(info) = self.a.classes.get(class).cloned() {
            let sig = info.constructor_type();
            let js_name = self.class_js_name(class);
            let base_name = info.base.clone().map(|b| self.class_js_name(&b));
            self.record_fn_meta(&func, &js_name, info.ctor_length as u32, super::FnKind::Class, base_name.as_deref());
            let env_shape = self.class_environment(class);
            self.constructor_entry(class, &info, &sig, env_shape);
        } else if self.constructor_thunks.insert(class.to_string()) {
            // Never return an undefined symbol if a caller references a class
            // whose metadata was pruned or never materialized in this round.
            let saved = self.swap_out();
            self.body = Body::new(func.clone(), (Ty::Unknown, Repr::F64));
            let env = self.body.new_local(Ty::Undef, Repr::F64, Some("env".into()));
            self.body.params.push(env);
            let count = self.body.new_local(Ty::Num, Repr::Int, Some("argc".into()));
            self.body.params.push(count);
            self.body.argc = Some(count);
            let entry = self.fresh();
            self.start_entry(entry);
            let refuse = self.rt_call("ts_unknown_opaque", vec![], Ty::Void, Repr::Int);
            self.emit(StmtKind::Eval(refuse));
            self.terminate(Term::Unreachable);
            let built = std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int)));
            self.swap_in(saved);
            self.extra.push(built);
        }
        func
    }

    fn constructor_entry(&mut self, class: &str, info: &crate::infer::ClassInfo, sig: &crate::ty::FnTy, env_shape: Option<u32>) {
        let local = self.a.class_closures.get(class).cloned();
        if self.constructor_thunks.insert(class.to_string()) {
            let saved = self.swap_out();
            self.body = Body::new(format!("ts.{class}.construct"), (sig.ret.clone(), Repr::F64));
            self.body.env_shape = env_shape;
            let env = self.body.new_local(Ty::Undef, Repr::F64, Some("env".into()));
            self.body.params.push(env);
            let mut params = Vec::new();
            for ty in &sig.params {
                let p = self.body.new_local(ty.clone(), Repr::F64, None);
                self.body.params.push(p);
                params.push(p);
            }
            let count = self.body.new_local(Ty::Num, Repr::Int, Some("argc".into()));
            self.body.params.push(count);
            self.body.argc = Some(count);
            let entry = self.fresh();
            self.start_entry(entry);
            if self.a.unbuilt_classes.contains(class) {
                let refuse = self.rt_call("ts_unknown_opaque", vec![], Ty::Void, Repr::Int);
                self.emit(StmtKind::Eval(refuse));
                self.terminate(Term::Unreachable);
            } else {
                let input = super::lambda::AdapterInput { sig, taken: &params, count };
                let ctor_sig = crate::ty::FnTy::with_rest(
                    info.ctor.clone().unwrap_or_default(),
                    Ty::Class(class.to_string()),
                    info.ctor_min,
                    info.ctor_rest,
                );
                let args = self.adapter_arguments(&input, &ctor_sig, &info.ctor_repr);
                let obj = self.into_temp(RValue::New {
                    class: class.to_string(), args: if info.has_ctor { Vec::new() } else { args.clone() },
                    on_stack: false, ctor: !info.has_ctor,
                }, sig.ret.clone(), Repr::F64);
                if let (Some(local), Some(shape)) = (&local, env_shape) {
                    let ctor = self.into_temp(RValue::Load(Place::Field {
                        base: env, index: 0, owner: FieldOwner::Env(shape),
                    }), Ty::Fn(Arc::new(sig.clone())), Repr::F64);
                    let (index, _) = info.field(&local.constructor_field).unwrap();
                    self.emit(StmtKind::Assign(Place::Field {
                        base: obj.local().unwrap(), index: index as u32,
                        owner: FieldOwner::Class(class.to_string()),
                    }, RValue::Use(ctor)));
                    self.bind_base_constructors(class, obj.local().unwrap(), env, shape);
                }
                if info.has_ctor {
                    let mut given = vec![obj.clone()];
                    given.extend(args);
                    if info.ctor_takes_argc() {
                        given.push(Operand::Copy(Place::Local(count)));
                    }
                    let call = self.call_with(Callee::Static(format!("ts.{class}.ctor")), given, Ty::Void, Repr::Int);
                    self.emit(StmtKind::Eval(call));
                }
                self.terminate(Term::Return(Some(obj)));
            }
            let built = std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int)));
            self.swap_in(saved);
            self.extra.push(built);
        }
    }
    /// The `RegExp` object over a pattern the emitter compiled.
    ///
    /// `source` and `flags` are the strings the program reads back and
    /// `lastIndex` still moves, so nothing about it being an object changes;
    /// what it is not is a parse. Both `new RegExp(/re/)` and a pattern
    /// written where a value is wanted answer this.
    pub(in crate::build) fn compiled_regexp(&mut self, i: u32) -> (RValue, Ty, Repr) {
        let re = self.a.regexes[i as usize].clone();
        let src = self.intern(&re.source);
        let flags = self.intern(&re.flags.text());
        let fnref = self.matcher(i);
        let names = self.names_operand(i);
        let rv = self.rt_call(
            "ts_regexp_new_compiled",
            vec![
                Operand::Const(Const::Str(src)),
                Operand::Const(Const::Str(flags)),
                fnref,
                Operand::Const(Const::Int(i64::from(re.groups))),
                names,
            ],
            Ty::RegExp,
            Repr::F64,
        );
        (rv, Ty::RegExp, Repr::F64)
    }

    /// One `WASI` option, as the value it holds or the null pointer where it
    /// was not written. The runtime reads a missing one as empty, so an
    /// absent `preopens` is a module that can reach no file at all.
    fn wasi_option(
        &mut self,
        opts: Option<&'a Expression<'a>>,
        key: &str,
        want: &Ty,
    ) -> R<Operand> {
        let Some(Expression::ObjectExpression(o)) = opts else {
            return Ok(Operand::Const(Const::Undef));
        };
        for p in &o.properties {
            let ObjectPropertyKind::ObjectProperty(p) = p else { continue };
            if p.key.static_name().is_none_or(|n| n != key) {
                continue;
            }
            let (rv, ty, repr) = self.expr(&p.value)?;
            let _ = want;
            return Ok(self.materialise(rv, ty, repr));
        }
        Ok(Operand::Const(Const::Undef))
    }

    /// A page count off a descriptor written out at the call, as the integer
    /// the runtime takes, or nothing where it was not written.
    fn pages_option(&mut self, opts: Option<&'a Expression<'a>>, key: &str) -> R<Option<Operand>> {
        let Some(v) = opts.and_then(|e| self.named_option(e, key)) else { return Ok(None) };
        let (rv, ty, repr) = self.expr(v)?;
        let (rv, ty, repr) = self.convert(rv, ty, repr, &Ty::Num, Repr::Int);
        Ok(Some(self.materialise(rv, ty, repr)))
    }

    /// One named property off an options object written out at the call, or
    /// nothing where it was not written.
    ///
    /// The checker has already refused a name a constructor does not read and
    /// a spread it cannot see through, so this only has to find one.
    fn named_option(
        &self,
        e: &'a Expression<'a>,
        want: &str,
    ) -> Option<&'a Expression<'a>> {
        let Expression::ObjectExpression(o) = e.without_parentheses() else {
            return None;
        };
        o.properties.iter().find_map(|p| {
            let ObjectPropertyKind::ObjectProperty(p) = p else { return None };
            if p.key.static_name()? != want {
                return None;
            }
            Some(&p.value)
        })
    }

    /// The names an options object written at the call carries, so a lowering
    /// can refuse one it does not implement rather than dropping it.
    fn option_names(&self, e: &'a Expression<'a>) -> Vec<String> {
        let Expression::ObjectExpression(o) = e.without_parentheses() else {
            return Vec::new();
        };
        o.properties
            .iter()
            .filter_map(|p| match p {
                ObjectPropertyKind::ObjectProperty(p) => {
                    p.key.static_name().map(|n| n.to_string())
                }
                _ => None,
            })
            .collect()
    }

    /// One numeric option off a constructor's options object, or the default
    /// where it was not written.
    ///
    /// The default matters as much as the value. `ws` documents a number for
    /// each of its bounds and a zero that turns one off, and the two are not
    /// the same: a program that wrote nothing gets `ws`'s number and one that
    /// wrote zero gets no bound. Supplying the default here rather than in the
    /// runtime is what keeps that distinction, the runtime having no way to
    /// tell a zero somebody wrote from one nobody did.
    fn num_option(
        &mut self,
        opts: Option<&'a Expression<'a>>,
        name: &str,
        default: f64,
    ) -> R<Operand> {
        match opts.and_then(|e| self.named_option(e, name)) {
            Some(p) => {
                let (rv, ty, repr) = self.expr_as(p, &Ty::Num, Repr::F64)?;
                Ok(self.materialise(rv, ty, repr))
            }
            None => Ok(Operand::Const(Const::F64(default.to_bits()))),
        }
    }

    /// The same for a flag, and for the same reason.
    fn flag_option(
        &mut self,
        opts: Option<&'a Expression<'a>>,
        name: &str,
        default: bool,
    ) -> R<Operand> {
        match opts.and_then(|e| self.named_option(e, name)) {
            Some(p) => {
                let (rv, ty, repr) = self.expr_as(p, &Ty::Bool, Repr::Int)?;
                Ok(self.materialise(rv, ty, repr))
            }
            None => Ok(Operand::Const(Const::Bool(default))),
        }
    }

    /// A callback option, or the null pointer where none was written.
    fn hook_option(
        &mut self,
        opts: Option<&'a Expression<'a>>,
        name: &str,
        want: Ty,
    ) -> R<Operand> {
        match opts.and_then(|e| self.named_option(e, name)) {
            Some(p) => {
                let (rv, ty, repr) = self.expr_as(p, &want, Repr::F64)?;
                Ok(self.materialise(rv, ty, repr))
            }
            None => Ok(Operand::Const(Const::Undef)),
        }
    }

    /// One named option off a `new WebSocket` options object, or the null
    /// pointer where it was not written.
    fn ws_option(&mut self, e: &'a Expression<'a>, want: &str) -> R<Operand> {
        let Expression::ObjectExpression(o) = e.without_parentheses() else {
            return Ok(Operand::Const(Const::Undef));
        };
        for p in &o.properties {
            let ObjectPropertyKind::ObjectProperty(p) = p else { continue };
            if p.key.static_name().is_none_or(|n| n != want) {
                continue;
            }
            let (rv, ty, repr) = self.expr(&p.value)?;
            return Ok(self.materialise(rv, ty, repr));
        }
        Ok(Operand::Const(Const::Undef))
    }

    /// The record layer a `wss` client verifies with, built from the three
    /// options a connection needs. A context is only made where one of them
    /// was written; without it the client trusts the platform's roots, which
    /// is what node does.
    fn ws_context(&mut self, e: &'a Expression<'a>, span: Span) -> R<Operand> {
        let Expression::ObjectExpression(o) = e.without_parentheses() else {
            return err(
                self.file,
                span,
                "`new WebSocket`'s options are written out at the call, as `{ ca, servername, rejectUnauthorized }`",
            );
        };
        for p in &o.properties {
            let ObjectPropertyKind::ObjectProperty(p) = p else {
                return err(self.file, span, "a WebSocket option is named, not spread");
            };
            let Some(name) = p.key.static_name() else {
                return err(self.file, span, "a WebSocket option's name has to be written out");
            };
            if !matches!(
                name.as_ref(),
                "ca" | "servername" | "rejectUnauthorized" | "perMessageDeflate"
            ) {
                return err(
                    self.file,
                    span,
                    format!(
                        "`new WebSocket` reads `ca`, `servername`, `rejectUnauthorized` and `perMessageDeflate`, and this object has a `{name}`"
                    ),
                );
            }
        }
        let ca = self.ws_option(e, "ca")?;
        let reject = match self.ws_option(e, "rejectUnauthorized")? {
            Operand::Const(Const::Undef) => Operand::Const(Const::Bool(true)),
            other => other,
        };
        if matches!(ca, Operand::Const(Const::Undef))
            && matches!(reject, Operand::Const(Const::Bool(true)))
        {
            return Ok(Operand::Const(Const::Undef));
        }
        let undef = Operand::Const(Const::Undef);
        let rv = self.rt_call(
            "ts_tlsctx_new",
            vec![undef.clone(), undef.clone(), ca, undef, reject,
                 Operand::Const(Const::Bool(false))],
            Ty::SecureContext,
            Repr::F64,
        );
        Ok(self.into_temp(rv, Ty::SecureContext, Repr::F64))
    }

    /// `new AggregateError(errors, message, options)`: `Error`'s constructor
    /// over the message and the options, its own name in place of the one
    /// that constructor stores, and the errors copied into an array of its
    /// own, as node copies the iterable it is handed.
    fn new_aggregate_error(&mut self, n: &'a NewExpression<'a>) -> R<(RValue, Ty, Repr)> {
        let class = Ty::Class("AggregateError".into());
        let error = Ty::Class("Error".into());
        let errors_ty = Ty::Array(Arc::new(error.clone()));
        let Some(first) = n.arguments.first().and_then(|a| a.as_expression()) else {
            return err(self.file, n.span, "`AggregateError` takes the errors first");
        };
        let (rv, t, r) = self.expr(first)?;
        let source = self.materialise(rv, t.clone(), r);
        let copy = self.into_temp(
            RValue::Array { elem: error.clone(), elem_repr: Repr::F64, items: Vec::new(), on_stack: false },
            errors_ty,
            Repr::F64,
        );
        match t.inner().clone() {
            Ty::Tuple(items) => self.walk_tuple(&source, &items, |b, _, ty, load| {
                let (rv, ty, r) = b.convert(load, ty.clone(), Repr::F64, &error, Repr::F64);
                let v = b.materialise(rv, ty, r);
                b.push_array(&copy, v, &error, Repr::F64);
                Ok(())
            })?,
            Ty::Array(elem) => {
                let repr = self.elem_r(&elem);
                let base = source.local().expect("a materialised array");
                self.each_index(&source, |b, index| {
                    let load = RValue::Load(Place::Index { base, index: Box::new(index) });
                    let (rv, ty, r) = b.convert(load, (*elem).clone(), repr, &error, Repr::F64);
                    let v = b.materialise(rv, ty, r);
                    b.push_array(&copy, v, &error, Repr::F64);
                    Ok(())
                })?;
            }
            other => return err(self.file, first.span(), format!("`AggregateError` takes an array of errors, not a `{other}`")),
        }
        let params = self.a.classes["Error"].ctor.clone().unwrap_or_default();
        let mut args = Vec::new();
        for (i, want) in params.iter().enumerate() {
            match n.arguments.get(i + 1).and_then(|a| a.as_expression()) {
                Some(e) => {
                    let (rv, t, r) = self.expr_as(e, want, Repr::F64)?;
                    args.push(self.materialise(rv, t, r));
                }
                None => args.push(zero_of(want, Repr::F64)),
            }
        }
        let obj = self.into_temp(
            RValue::New { class: "AggregateError".into(), args: Vec::new(), on_stack: false, ctor: false },
            class.clone(),
            Repr::F64,
        );
        let mut given = vec![obj.clone()];
        given.extend(args);
        given.push(Operand::Const(Const::Int((n.arguments.len().saturating_sub(1)) as i64)));
        let call = self.call_with(Callee::Static("ts.Error.ctor".into()), given, Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(call));
        let target = &self.a.classes["AggregateError"];
        let (name_at, errors_at) = (target.field("name").map(|(i, _)| i), target.field("errors").map(|(i, _)| i));
        let base = obj.local().expect("a new object is a local");
        let owner = FieldOwner::Class("AggregateError".into());
        if let Some(ni) = name_at {
            let name = self.intern("AggregateError");
            self.emit(StmtKind::Assign(Place::Field { base, index: ni as u32, owner: owner.clone() }, RValue::Use(Operand::Const(Const::Str(name)))));
        }
        if let Some(ei) = errors_at {
            self.emit(StmtKind::Assign(Place::Field { base, index: ei as u32, owner }, RValue::Use(copy)));
        }
        Ok((RValue::Use(obj), class, Repr::F64))
    }

    pub(in crate::build) fn new_expr(&mut self, n: &'a NewExpression<'a>) -> R<(RValue, Ty, Repr)> {
        // An empty ES5 constructor with `F.prototype = Object.create(null)`
        // lowers directly as a null-prototype dictionary (`Object.create(null)`).
        if let Expression::Identifier(id) = n.callee.without_parentheses()
            && let Some(sym) = self.sym_of_ref(id)
            && self.a.null_proto_ctors.contains(&sym)
        {
            let ty = self.node_ty(n.node_id());
            let value = match ty.inner() {
                Ty::Dict(v) => (**v).clone(),
                _ => Ty::Unknown,
            };
            let made = self.dict_new(&value, ty.clone());
            let made = self.into_temp(made, ty.clone(), Repr::F64);
            let mark = self.rt_call("ts_map_set_null_proto", vec![made.clone()], Ty::Void, Repr::Int);
            self.emit(StmtKind::Eval(mark));
            return Ok((RValue::Use(made), ty, Repr::F64));
        }
        // A function whose prototype the program set: the object, then the
        // function run with it as `this`.
        if let Expression::Identifier(id) = n.callee.without_parentheses()
            && let Some(ctor_sym) = self.sym_of_ref(id)
            && let Some((class, runs)) = self.a.proto_ctors.get(&ctor_sym).cloned()
        {
            let ty = Ty::Class(class.clone());
            let object = self.into_temp(
                RValue::New { class: class.clone(), args: Vec::new(), on_stack: false, ctor: false },
                ty.clone(),
                Repr::F64,
            );
            if let Some(proto_idx) = self
                .a
                .classes
                .get(&class)
                .and_then(|ci| ci.instance_proto.as_ref())
                .map(|(idx, _)| *idx)
                && let Some(&proto_sym) = self.a.proto_ctor_proto_sym.get(&ctor_sym)
                && let Some(obj_local) = object.local()
            {
                let (prv, pty, prepr) = if let Some((gname, gty, grepr)) = self.globals.get(&proto_sym).cloned() {
                    (RValue::Load(Place::Global(gname)), gty, grepr)
                } else if let Some(&l) = self.vars.get(&proto_sym) {
                    let lty = self.body.ty_of(l).clone();
                    let lrepr = self.body.repr_of(l);
                    let place = if self.body.locals[l as usize].boxed {
                        Place::Cell(l)
                    } else {
                        Place::Local(l)
                    };
                    (RValue::Use(Operand::Copy(place)), lty, lrepr)
                } else {
                    let (frv, fty, frepr) = self.expr(&n.callee)?;
                    let fn_op = self.materialise(frv, fty, frepr);
                    self.function_property_get(fn_op, "prototype", &Ty::Unknown, Repr::F64)
                };
                let (urv, ut, ur) = self.convert(prv, pty, prepr, &Ty::Unknown, Repr::F64);
                let proto_unk = self.materialise(urv, ut, ur);
                self.emit(StmtKind::Assign(
                    Place::Field { base: obj_local, index: proto_idx, owner: FieldOwner::Class(class) },
                    RValue::Use(proto_unk),
                ));
            }
            if runs {
                let (rv, fty, repr) = self.expr(&n.callee)?;
                let Ty::Fn(sig) = fty.inner().clone() else {
                    return err(self.file, n.span, "a constructor function has to be a function here");
                };
                let function = self.materialise(rv, fty, repr);
                let reprs = vec![Repr::F64; sig.params.len()];
                let packed = self.lower_arguments(&n.arguments, n.span, &sig.params, &reprs, sig.rest)?;
                let mut args = packed.values;
                self.pad_closure_args(&mut args, &sig.params);
                if sig.this_param.is_some() {
                    args.insert(0, object.clone());
                }
                let rv = self.closure_call_n(Callee::Closure(function), args, packed.count, Ty::Void, Repr::Int);
                self.emit(StmtKind::Eval(rv));
            } else {
                for arg in &n.arguments {
                    if let Some(e) = arg.as_expression() {
                        let (rv, t, r) = self.expr(e)?;
                        if crate::mir::rc_managed(&t) {
                            let o = self.into_temp(rv, t, r);
                            self.emit(StmtKind::Eval(RValue::Use(o)));
                        } else {
                            self.emit(StmtKind::Eval(rv));
                        }
                    }
                }
            }
            return Ok((RValue::Use(object), ty, Repr::F64));
        }
        if let Ty::Fn(sig) = self.node_ty(n.callee.node_id()).inner().clone()
            && sig.construct
        {
            let (rv, ty, repr) = self.expr(&n.callee)?;
            let ctor = self.materialise(rv, ty.clone(), repr);
            let impure = self.rest_impure(n.arguments.iter().map(|a| a.as_expression()));
            let ctor = self.snapshot(ctor, &ty, repr, impure);
            let reprs = vec![Repr::F64; sig.params.len()];
            let packed = self.lower_arguments(&n.arguments, n.span, &sig.params, &reprs, sig.rest)?;
            let mut args = packed.values;
            self.pad_closure_args(&mut args, &sig.params);
            let count = packed.count;
            let rv = self.closure_call_n(Callee::Closure(ctor), args, count, sig.ret.clone(), Repr::F64);
            return Ok((rv, sig.ret.clone(), Repr::F64));
        }
        if let Ty::Sum(_) = self.node_ty(n.callee.node_id()).inner().clone()
            && let Some(members) = self.a.tagged_members(self.node_ty(n.callee.node_id()).inner())
            && !members.is_empty()
            && members.iter().all(|m| matches!(m, Ty::Fn(sig) if sig.construct))
        {
            let (rv, ty, repr) = self.expr(&n.callee)?;
            let held = self.materialise(rv, ty.clone(), repr);
            let impure = self.rest_impure(n.arguments.iter().map(|a| a.as_expression()));
            let held = self.snapshot(held, &ty, repr, impure);
            let want = self.node_ty(n.node_id());
            let wr = self.node_repr(n.node_id());
            let span = n.span;
            return self.dispatch_members(held, ty.inner(), want, wr, span, |b, ctor, member| {
                let Ty::Fn(sig) = member else { unreachable!("every member is a constructor") };
                let reprs = vec![Repr::F64; sig.params.len()];
                let packed = b.lower_arguments(&n.arguments, span, &sig.params, &reprs, sig.rest)?;
                let mut args = packed.values;
                b.pad_closure_args(&mut args, &sig.params);
                let rv = b.closure_call_n(Callee::Closure(ctor), args, packed.count, sig.ret.clone(), Repr::F64);
                Ok((rv, sig.ret.clone(), Repr::F64))
            });
        }
        if self.a.any_news.contains(&(self.scope, n.node_id())) {
            let (rv, ty, repr) = self.expr(&n.callee)?;
            let f = Arc::new(crate::ty::FnTy::any_ctor());
            let signature = Ty::Fn(Arc::clone(&f));
            let (rv, t, r) = self.checked_narrow(rv, ty, repr, &signature)?;
            let ctor = self.materialise(rv, t.clone(), r);
            let impure = self.rest_impure(n.arguments.iter().map(|a| a.as_expression()));
            let ctor = self.snapshot(ctor, &t, r, impure);
            let reprs = vec![Repr::F64; f.params.len()];
            let packed = self.lower_arguments(&n.arguments, n.span, &f.params, &reprs, f.rest)?;
            let mut args = packed.values;
            self.pad_closure_args(&mut args, &f.params);
            let rv = self.closure_call_n(Callee::Closure(ctor), args, packed.count, f.ret.clone(), Repr::F64);
            let want = self.node_ty(n.node_id());
            let wr = self.node_repr(n.node_id());
            return Ok(self.convert(rv, f.ret.clone(), Repr::F64, &want, wr));
        }
        let named = match n.callee.without_parentheses() {
            Expression::Identifier(id) => {
                let local = id.name.as_str();
                match self.class_key(local) {
                    Some(k) => Some(k.clone()),
                    // `import { Blob as B }`, where the class is the name the
                    // module exports and the binding is the program's own.
                    // `new_target` resolves it the same way on the checker's
                    // side, and the two have to agree.
                    None => self
                        .sym_of_ref(id)
                        .and_then(|sym| self.a.ns_imports.get(&sym))
                        .filter(|n| crate::api::module_with_class(n).is_some())
                        .cloned()
                        .or_else(|| Some(local.to_string())),
                }
            }
            Expression::StaticMemberExpression(m)
                if matches!(m.object.without_parentheses(), Expression::Identifier(g)
                    if matches!(g.name.as_str(), "globalThis" | "global") && self.sym_of_ref(g).is_none()) =>
            {
                let prop = m.property.name.as_str();
                (crate::api::globalthis::NODE_GLOBALS.contains(&prop)
                    || crate::api::libs::global_name(prop).is_some())
                .then(|| prop.to_string())
            }
            Expression::StaticMemberExpression(m) => match self.module_of(&m.object) {
                Some(Dep::File(f)) => self.a.exports[f as usize]
                    .get(m.property.name.as_str())
                    .and_then(|e| e.class.clone())
                    .or_else(|| {
                        let (module, member) = self.a.builtin_exports.get(f as usize)?.get(m.property.name.as_str())?;
                        crate::api::module_class(module, member).then(|| member.clone())
                    }),
                // `new m.Name(...)` over a builtin module's class, which the
                // checker resolved the same way; see `new_target`.
                Some(Dep::Builtin(module))
                    if crate::api::module_with_class(m.property.name.as_str()) == Some(module) =>
                {
                    Some(m.property.name.to_string())
                }
                // `new Intl.NumberFormat(...)` and `new globalThis.Intl.NumberFormat(...)`,
                // whose class is a surface the table holds under a dotted name.
                _ => self
                    .namespace_of(&m.object)
                    .map(|ns| format!("{ns}.{}", m.property.name))
                    .filter(|dotted| crate::api::has_surface(dotted))
                    .or_else(|| match &m.object {
                        Expression::Identifier(ns) => {
                            let dotted = format!("{}.{}", ns.name, m.property.name);
                            crate::api::has_surface(&dotted).then_some(dotted)
                        }
                        _ => None,
                    }),
            },
            _ => None,
        };
        // A generic class has no name of its own: `Box<string>` and
        // `Box<number>` are two classes and the syntax names neither, so which
        // one this `new` builds is what the checker wrote down here.
        // A bare name with no class of this file's behind it is a builtin's,
        // or a generic of this file's that the checker instantiated: what it
        // typed the `new` as decides before the name, which may be another
        // file's class that merely shares it.
        let checked = match n.callee.without_parentheses() {
            Expression::Identifier(id) if self.class_key(id.name.as_str()).is_none() => match self.node_ty(n.node_id()) {
                Ty::Class(k) if self.a.classes.contains_key(&k) => Some(k),
                _ => None,
            },
            _ => None,
        };
        let cname = match checked.or(named) {
            Some(k) if self.a.classes.contains_key(&k) => k,
            other => match self.node_ty(n.node_id()) {
                Ty::Class(k) => k,
                _ => match other {
                    Some(k) => k,
                    None => {
                        return err(self.file, n.span, unknown_new(&n.callee))
                    }
                },
            },
        };
        if cname == "AggregateError" && self.a.builtin_error {
            return self.new_aggregate_error(n);
        }
        // An addon's class, constructed across the boundary: the class value
        // is a property of its exports and `new` is a call through it. Before
        // the layout arm below, because the declarations put it in `classes`
        // too and what it is here is not a layout.
        if self.a.addon_classes.contains_key(&cname) {
            return crate::build::lower::napi::construct(self, &cname, n);
        }
        // A class the program declared wins its name, exactly as it does in a
        // type annotation and in `tc_new`. The arms below are what a program
        // that declared none reaches.
        if self.a.classes.contains_key(&cname) {
            return self.new_class_expr(cname, n);
        }
        // `new Worker("./work.ts")`, whose file is compiled before the program
        // runs: the file's module top level is a function this module already
        // defines, and starting the worker is that function's address handed
        // to a thread.
        //
        // There is no module resolution here, no parse and no bytecode, which
        // is the entire reason a worker costs 0.036 ms rather than 15.3.
        // `new MessageChannel()`, which is the same conversation with no thread
        // under it: both ends drain this loop and the ports are values of
        // their own, because both are `MessagePort`s and the side cannot be
        // told from the object.
        if cname == "MessageChannel" {
            let ty = self.a.channel_ty(n.node_id());
            let rv = self.rt_call("ts_channel_new", Vec::new(), ty.clone(), Repr::F64);
            return Ok((rv, ty, Repr::F64));
        }
        if cname == "Worker" {
            // Its file first, as the arguments are written. A literal names
            // the entry point the loader resolved; a value is a `file:` URL
            // or a path, which comes to the absolute path the runtime finds
            // one of the compiled files by.
            enum Chosen {
                Entry(FileId),
                Path(Operand),
            }
            let chosen = match crate::loader::worker_arg_of(n) {
                Some((lit, span, _)) => match self.graph.worker_entry(self.file, n) {
                    Some(entry) => Chosen::Entry(entry),
                    None => return err(self.file, span, format!("`{lit}` is not a file")),
                },
                None => {
                    let Some(e) = n.arguments.first().and_then(|a| a.as_expression()) else {
                        return err(self.file, n.span, "`new Worker()` needs the file the worker runs");
                    };
                    let (rv, ty, r) = self.expr(e)?;
                    let from_url = matches!(ty.inner(), Ty::Url);
                    if !from_url && !matches!(ty.inner(), Ty::Str | Ty::StrLit(_) | Ty::StrSet(_)) {
                        return err(
                            self.file,
                            e.span(),
                            format!("a worker's file is a path or a `file:` URL, and this is a `{}`", self.a.show(&ty)),
                        );
                    }
                    let file = self.materialise(rv, ty, r);
                    let path = if from_url {
                        let href = self.rt_call("ts_url_href", vec![file], Ty::Str, Repr::F64);
                        let href = self.materialise(href, Ty::Str, Repr::F64);
                        self.rt_call("ts_file_url_to_path", vec![href], Ty::Str, Repr::F64)
                    } else {
                        self.rt_call("ts_worker_path", vec![file], Ty::Str, Repr::F64)
                    };
                    Chosen::Path(self.materialise(path, Ty::Str, Repr::F64))
                }
            };
            // Then its options, in the order they are written. `name` is what
            // the thread calls itself: a null rather than the empty string, so
            // the runtime can tell "named nothing" from "named the empty
            // string" without a comparison.
            let mut named = Operand::Const(Const::Undef);
            let mut data = None;
            if let Some(opts) = n.arguments.get(1).and_then(|a| a.as_expression()) {
                let Expression::ObjectExpression(o) = opts.without_parentheses() else {
                    return err(self.file, n.span, "`new Worker` options have to be written out here, as `{ workerData }`");
                };
                for p in &o.properties {
                    let ObjectPropertyKind::ObjectProperty(p) = p else { continue };
                    match p.key.static_name().as_deref() {
                        Some("name") => {
                            let (rv, t, r) = self.expr_as(&p.value, &Ty::Str, Repr::F64)?;
                            named = self.materialise(rv, t, r);
                        }
                        Some("workerData") => {
                            data = Some(crate::build::lower::worker::crossed(self, &p.value, p.value.span())?);
                        }
                        _ => {}
                    }
                }
            }
            // The same pair the checker read, through the same helper: what
            // crosses this worker's port each way.
            let (made, ty) = match chosen {
                Chosen::Entry(entry) => {
                    let ty = self.a.worker_ty(entry);
                    let args = vec![
                        Operand::Const(Const::FnRef(crate::build::worker_body_name(entry))),
                        Operand::Const(Const::FnRef(crate::build::worker_end_name(entry))),
                        named,
                    ];
                    (self.rt_call("ts_worker_new", args, ty.clone(), Repr::F64), ty)
                }
                Chosen::Path(path) => {
                    let ty = Ty::worker(Ty::UNPAIRED, Ty::UNPAIRED);
                    (self.rt_call("ts_worker_new_at", vec![path, named], ty.clone(), Repr::F64), ty)
                }
            };
            // The worker, then `workerData` copied to it by the helper its
            // type picks, then the thread: a copy that throws leaves a worker
            // that never ran, which this frame lets go of.
            let worker = self.into_temp(made, ty.clone(), Repr::F64);
            if let Some(data) = data {
                crate::build::lower::worker::hand_over(self, worker.clone(), data);
            }
            let run = self.rt_call("ts_worker_run", vec![worker.clone()], Ty::Void, Repr::Int);
            self.emit(StmtKind::Eval(run));
            return Ok((RValue::Use(worker), ty, Repr::F64));
        }
        if cname == "AbortController" {
            let rv = self.rt_call_pure("ts_signal_new");
            self.used_rt.insert("ts_signal_new");
            return Ok((rv, Ty::Controller, Repr::F64));
        }
        // `new WebAssembly.Memory({ initial, maximum, shared })`: the pages
        // as integers, a maximum left off being the whole 32-bit space,
        // which is what the reader gives a module's own memory too.
        if cname == "WebAssembly.Memory" {
            let opts = n.arguments.first().and_then(|a| a.as_expression());
            let initial = self.pages_option(opts, "initial")?.unwrap_or(Operand::Const(Const::Int(0)));
            let maximum = self.pages_option(opts, "maximum")?.unwrap_or(Operand::Const(Const::Int(65536)));
            let shared = self.literal_flag(opts, "shared", n.span)?;
            let helper = if shared { "ts_wasm_mem_new_shared" } else { "ts_wasm_mem_new" };
            let rv = self.rt_call(helper, vec![initial, maximum], Ty::WasmMemory, Repr::F64);
            return Ok((rv, Ty::WasmMemory, Repr::F64));
        }
        // `new TextDecoder(label, { fatal, ignoreBOM })`. The options are read
        // off the literal here and passed as the two flags they are, so the
        // runtime is never handed an object whose layout it would have to be
        // told. A non-literal options argument is refused rather than ignored.
        // `new WASI({...})`. The three that matter are values rather than
        // flags, so they are evaluated here and handed over; `preopens` is the
        // sandbox and nothing else decides it.
        if cname == "WASI" {
            let opts = n.arguments.first().and_then(|a| a.as_expression());
            let args = self.wasi_option(opts, "args", &Ty::Array(Arc::new(Ty::Str)))?;
            let env = self.wasi_option(opts, "env", &Ty::Dict(Arc::new(Ty::Str)))?;
            let pre = self.wasi_option(opts, "preopens", &Ty::Dict(Arc::new(Ty::Str)))?;
            let ret = self.literal_flag(opts, "returnOnExit", n.span)?;
            let rv = self.rt_call(
                "ts_wasi_new",
                vec![args, env, pre, Operand::Const(Const::Bool(ret))],
                Ty::Wasi,
                Repr::F64,
            );
            return Ok((rv, Ty::Wasi, Repr::F64));
        }
        if cname == "TextDecoder" {
            let label = match n.arguments.first().and_then(|a| a.as_expression()) {
                Some(e) => {
                    let (rv, ty, repr) = self.expr_as(e, &Ty::Str.opt(), Repr::F64)?;
                    self.materialise(rv, ty, repr)
                }
                None => Operand::Const(Const::Undef),
            };
            let opts = n.arguments.get(1).and_then(|a| a.as_expression());
            let o = self.open_expr(opts, "TextDecoder", n.span)?;
            let fatal = self.flag_or(&o, "fatal", false)?;
            let ignore = self.flag_or(&o, "ignoreBOM", false)?;
            let rv = self.rt_call(
                "ts_decoder_new",
                vec![label, fatal, ignore],
                Ty::TextDecoder,
                Repr::F64,
            );
            return Ok((rv, Ty::TextDecoder, Repr::F64));
        }
        // `new StringDecoder(encoding)`. The default is node's `utf8` and is
        // the null pointer here, the runtime reading one as that, so a program
        // that writes nothing pays for nothing.
        if cname == "StringDecoder" {
            let enc = match n.arguments.first().and_then(|a| a.as_expression()) {
                Some(e) => {
                    let (rv, ty, repr) = self.expr(e)?;
                    self.materialise(rv, ty, repr)
                }
                None => Operand::Const(Const::Undef),
            };
            let rv = self.rt_call("ts_strdec_new", vec![enc], Ty::StringDecoder, Repr::F64);
            return Ok((rv, Ty::StringDecoder, Repr::F64));
        }
        // `new AsyncLocalStorage<T>()`. The object holds no store: what it is,
        // is identity, and the stores live in the context frames.
        if cname == "AsyncLocalStorage" {
            let ty = self.node_ty(n.node_id());
            let rv = self.rt_call_pure("ts_als_new");
            self.used_rt.insert("ts_als_new");
            return Ok((rv, ty, Repr::F64));
        }
        // `new AsyncResource(name)`. The name is node's label for its hooks
        // and there are none here, so it is evaluated for its effects and
        // dropped; what the resource is, is the context in force right now.
        if cname == "AsyncResource" {
            if let Some(e) = n.arguments.first().and_then(|a| a.as_expression()) {
                let (rv, ty, repr) = self.expr(e)?;
                let o = self.materialise(rv, ty, repr);
                let _ = o;
            }
            let rv = self.rt_call_pure("ts_async_resource_new");
            self.used_rt.insert("ts_async_resource_new");
            return Ok((rv, Ty::AsyncResource, Repr::F64));
        }
        // `new EventTarget()`, `new Event(type, { bubbles, cancelable })` and
        // `new CustomEvent(type, { detail, bubbles, cancelable })`.
        //
        // The flags have to be written out at the call, which every options
        // object here asks: what the runtime is handed is two `i32`s rather
        // than an object it would have to read fields out of.
        if cname == "EventTarget" {
            let rv = self.rt_call_pure("ts_target_new");
            self.used_rt.insert("ts_target_new");
            return Ok((rv, Ty::EventTarget, Repr::F64));
        }
        if cname == "CloseEvent" {
            let mut args = self.event_arguments(&cname, &n.arguments, n.span)?;
            let opts = n.arguments.get(1).and_then(|a| a.as_expression());
            let was_clean = self.bool_option(opts, "wasClean")?;
            let code = self.num_option(opts, "code", 0.0)?;
            let reason = match opts.and_then(|e| self.named_option(e, "reason")) {
                Some(p) => {
                    let (rv, ty, repr) = self.expr_as(p, &Ty::Str, Repr::F64)?;
                    self.materialise(rv, ty, repr)
                }
                None => Operand::Const(Const::Undef),
            };
            args.extend([was_clean, code, reason]);
            let rv = self.rt_call("ts_close_event_new", args, Ty::CloseEvent, Repr::F64);
            return Ok((rv, Ty::CloseEvent, Repr::F64));
        }
        if cname == "MessageEvent" {
            let mut args = self.event_arguments(&cname, &n.arguments, n.span)?;
            let opts = n.arguments.get(1).and_then(|a| a.as_expression());
            let (data_kind, data_raw, data_unknown) =
                crate::build::lower::webevent::lower_message_data(
                    self,
                    opts.and_then(|e| self.named_option(e, "data")),
                )?;
            args.extend([data_kind, data_raw, data_unknown]);
            for key in ["origin", "lastEventId"] {
                let text = match opts.and_then(|e| self.named_option(e, key)) {
                    Some(p) => {
                        let (rv, ty, repr) = self.expr_as(p, &Ty::Str, Repr::F64)?;
                        self.materialise(rv, ty, repr)
                    }
                    None => Operand::Const(Const::Undef),
                };
                args.push(text);
            }
            let source = match opts.and_then(|e| self.named_option(e, "source")) {
                Some(p) => {
                    let want = Ty::EventTarget.opt_with(crate::ty::Nullish::BOTH);
                    let (rv, ty, repr) = self.expr_as(p, &want, Repr::F64)?;
                    self.materialise(rv, ty, repr)
                }
                None => Operand::Const(Const::Undef),
            };
            let ports = match opts.and_then(|e| self.named_option(e, "ports")) {
                Some(p) => {
                    let want = Ty::Array(Arc::new(Ty::EventTarget));
                    let (rv, ty, repr) = self.expr_as(p, &want, Repr::F64)?;
                    self.materialise(rv, ty, repr)
                }
                None => Operand::Const(Const::Undef),
            };
            args.extend([source, ports]);
            let out_ty = match self.node_ty(n.node_id()) {
                t @ (Ty::MessageEvent | Ty::PortEvent(_)) => t,
                _ => Ty::MessageEvent,
            };
            let rv = self.rt_call("ts_message_event_new", args, out_ty.clone(), Repr::F64);
            return Ok((rv, out_ty, Repr::F64));
        }
        if cname == "ErrorEvent" {
            let mut args = self.event_arguments(&cname, &n.arguments, n.span)?;
            let opts = n.arguments.get(1).and_then(|a| a.as_expression());
            for key in ["message", "filename"] {
                let text = match opts.and_then(|e| self.named_option(e, key)) {
                    Some(p) => {
                        let (rv, ty, repr) = self.expr_as(p, &Ty::Str, Repr::F64)?;
                        self.materialise(rv, ty, repr)
                    }
                    None => Operand::Const(Const::Undef),
                };
                args.push(text);
            }
            for key in ["lineno", "colno"] {
                let at = self.num_option(opts, key, 0.0)?;
                args.push(at);
            }
            let error = self.described_option(opts, "error", n.span)?;
            args.push(error);
            let rv = self.rt_call("ts_error_event_new", args, Ty::ErrorEvent, Repr::F64);
            return Ok((rv, Ty::ErrorEvent, Repr::F64));
        }
        if cname == "Event" || cname == "CustomEvent" {
            let mut args = self.event_arguments(&cname, &n.arguments, n.span)?;
            if cname == "Event" {
                let rv = self.rt_call("ts_event_new", args, Ty::Event, Repr::F64);
                return Ok((rv, Ty::Event, Repr::F64));
            }
            let opts = n.arguments.get(1).and_then(|a| a.as_expression());
            // Node answers `null` for an event whose options named no
            // `detail`, rather than `undefined`, and a program comparing
            // against either can tell.
            let detail = match self.described_option(opts, "detail", n.span)? {
                Operand::Const(Const::Undef) => {
                    let (rv, ty, repr) = self.convert(
                        RValue::Use(Operand::Const(Const::Null)),
                        Ty::Null,
                        Repr::F64,
                        &Ty::Unknown,
                        Repr::F64,
                    );
                    self.materialise(rv, ty, repr)
                }
                written => written,
            };
            args.push(detail);
            let rv = self.rt_call("ts_custom_event_new", args, Ty::CustomEvent, Repr::F64);
            return Ok((rv, Ty::CustomEvent, Repr::F64));
        }
        // `new Blob(parts, { type })`. Which of the three helpers this is comes
        // from the array's element type, which the checker settled: a runtime
        // that had to work it out would need the element's tag, and an array of
        // strings does not carry one.
        // `new File(parts, name, { type, lastModified })`, which is the blob
        // above with two more fields. The same three helpers by element type,
        // and a NaN where the call left `lastModified` out: the standard says
        // that is the moment of construction, and only the runtime knows it.
        if cname == "File" {
            let Some(e) = n.arguments.first().and_then(|a| a.as_expression()) else {
                return err(self.file, n.span, "`new File` needs its parts");
            };
            let (rv, ty, repr) = self.expr(e)?;
            let parts = self.materialise(rv, ty.clone(), repr);
            let helper = match ty.inner() {
                Ty::Array(el) => match el.inner() {
                    Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) => "ts_file_from_strings",
                    Ty::TypedArray(_) => "ts_file_from_bytes",
                    Ty::Blob | Ty::File => "ts_file_from_blobs",
                    other => {
                        return err(
                            self.file,
                            n.span,
                            format!("`new File` cannot take an array of `{other}`"),
                        )
                    }
                },
                other => {
                    return err(
                        self.file,
                        n.span,
                        format!("`new File` takes an array of parts and this is a `{other}`"),
                    )
                }
            };
            let Some(ne) = n.arguments.get(1).and_then(|a| a.as_expression()) else {
                return err(self.file, n.span, "`new File` needs a name");
            };
            let (nrv, nt, nr) = self.expr_as(ne, &Ty::Str, Repr::F64)?;
            let name = self.materialise(nrv, nt, nr);
            let opts = n.arguments.get(2).and_then(|a| a.as_expression());
            let ty_opt = self.literal_string(opts, "type", n.span)?;
            let when = match self.option_as(opts, "lastModified", &Ty::Num, Repr::F64, n.span)? {
                Some(v) => v,
                None => Operand::Const(Const::F64(f64::NAN.to_bits())),
            };
            let rv =
                self.rt_call(helper, vec![parts, ty_opt, name, when], Ty::File, Repr::F64);
            return Ok((rv, Ty::File, Repr::F64));
        }
        if cname == "Blob" {
            let Some(e) = n.arguments.first().and_then(|a| a.as_expression()) else {
                return err(self.file, n.span, "`new Blob` needs its parts");
            };
            let (rv, ty, repr) = self.expr(e)?;
            let parts = self.materialise(rv, ty.clone(), repr);
            let helper = match ty.inner() {
                Ty::Array(el) => match el.inner() {
                    Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) => "ts_blob_from_strings",
                    Ty::TypedArray(_) => "ts_blob_from_bytes",
                    Ty::Blob | Ty::File => "ts_blob_from_blobs",
                    other => {
                        return err(
                            self.file,
                            n.span,
                            format!("`new Blob` cannot take an array of `{other}`"),
                        )
                    }
                },
                other => {
                    return err(
                        self.file,
                        n.span,
                        format!("`new Blob` takes an array of parts and this is a `{other}`"),
                    )
                }
            };
            let opts = n.arguments.get(1).and_then(|a| a.as_expression());
            let ty_opt = self.literal_string(opts, "type", n.span)?;
            let rv = self.rt_call(helper, vec![parts, ty_opt], Ty::Blob, Repr::F64);
            return Ok((rv, Ty::Blob, Repr::F64));
        }
        // `new WebSocket(url[, protocol])`. The connect is started here and
        // the socket comes back at once in its connecting state, which is what
        // makes `open` an event rather than a promise: node's is the same
        // shape and a program registers its listeners on the line after.
        if cname == "WebSocket" {
            let url = match n.arguments.first().and_then(|a| a.as_expression()) {
                Some(e) => {
                    let (rv, ty, repr) = self.expr(e)?;
                    self.materialise(rv, ty, repr)
                }
                None => return err(self.file, n.span, "`new WebSocket` needs a URL"),
            };
            let proto = match n.arguments.get(1).and_then(|a| a.as_expression()) {
                Some(e) => {
                    let (rv, ty, repr) = self.expr(e)?;
                    self.materialise(rv, ty, repr)
                }
                None => Operand::Const(Const::Undef),
            };
            // The third argument is `ws`'s, not the Web standard's: a `wss`
            // client that has to trust a certificate it was handed has no
            // other way to say so, and node's own global has no options at
            // all. Only the three a connection needs are read, and a name
            // this does not implement is an error rather than one dropped.
            let ctx = match n.arguments.get(2).and_then(|a| a.as_expression()) {
                Some(e) => self.ws_context(e, n.span)?,
                None => Operand::Const(Const::Undef),
            };
            let servername = match n.arguments.get(2).and_then(|a| a.as_expression()) {
                Some(e) => self.ws_option(e, "servername")?,
                None => Operand::Const(Const::Undef),
            };
            // `ws`'s `perMessageDeflate`, which on a client is only whether
            // the handshake offers the extension: what its parameters would
            // be is the server's answer.
            let deflate = match n.arguments.get(2).and_then(|a| a.as_expression()) {
                Some(e) => self.flag_option(Some(e), "perMessageDeflate", false)?,
                None => Operand::Const(Const::Bool(false)),
            };
            let rv = self.rt_call(
                "ts_ws_connect",
                vec![url, proto, ctx, servername, deflate],
                Ty::WebSocket,
                Repr::F64,
            );
            return Ok((rv, Ty::WebSocket, Repr::F64));
        }
        // `new WebSocketServer({ port })`. The bind is a turn later, which is
        // what makes `wss.on("listening", ...)` on the next line work: node's
        // own `listen` is asynchronous and `ws` relies on it, and a numeric
        // host binds inside the call here. The checker has already refused an
        // option this does not build, so the four are read off by name.
        if cname == "WebSocketServer" {
            let opts = n.arguments.first().and_then(|a| a.as_expression());
            let port = match opts.and_then(|e| self.named_option(e, "port")) {
                Some(p) => {
                    let (rv, ty, repr) = self.expr_as(p, &Ty::Num, Repr::F64)?;
                    self.materialise(rv, ty, repr)
                }
                None => Operand::Const(Const::F64(0f64.to_bits())),
            };
            let host = match opts.and_then(|e| self.named_option(e, "host")) {
                Some(p) => {
                    let (rv, ty, repr) = self.expr(p)?;
                    self.materialise(rv, ty, repr)
                }
                None => Operand::Const(Const::Undef),
            };
            let path = match opts.and_then(|e| self.named_option(e, "path")) {
                Some(p) => {
                    let (rv, ty, repr) = self.expr(p)?;
                    self.materialise(rv, ty, repr)
                }
                None => Operand::Const(Const::Undef),
            };
            // The rest of `ws`'s bag, each with `ws`'s own default where the
            // program wrote nothing. The checker has already refused a name
            // this does not build and both `port` and `server` at once.
            let verify = self.hook_option(
                opts,
                "verifyClient",
                Ty::Fn(Arc::new(crate::ty::FnTy::new(vec![Ty::IncomingMessage], Ty::Bool))),
            )?;
            let protocols = self.hook_option(
                opts,
                "handleProtocols",
                Ty::Fn(Arc::new(crate::ty::FnTy::new(
                    vec![Ty::Array(Arc::new(Ty::Str)), Ty::IncomingMessage],
                    Ty::Str,
                ))),
            )?;
            let max_payload = self.num_option(opts, "maxPayload", 104_857_600.0)?;
            let max_fragments = self.num_option(opts, "maxFragments", 16_384.0)?;
            let max_buffered = self.num_option(opts, "maxBufferedChunks", 262_144.0)?;
            let close_timeout = self.num_option(opts, "closeTimeout", 30_000.0)?;
            // `ws`'s `perMessageDeflate`, which is `false`, `true`, or the
            // parameters written out. The five it takes are read where they
            // are written, so a name this does not implement is an error
            // rather than one quietly dropped.
            let pmd = opts.and_then(|e| self.named_option(e, "perMessageDeflate"));
            let pmd_on = match pmd {
                None => false,
                Some(Expression::BooleanLiteral(b)) => b.value,
                Some(_) => true,
            };
            let pmd_obj = match pmd {
                Some(e @ Expression::ObjectExpression(_)) => {
                    for name in self.option_names(e) {
                        if !matches!(
                            name.as_str(),
                            "threshold"
                                | "serverNoContextTakeover"
                                | "clientNoContextTakeover"
                                | "serverMaxWindowBits"
                                | "clientMaxWindowBits"
                        ) {
                            return err(
                                self.file,
                                n.span,
                                format!(
                                    "`perMessageDeflate` takes `threshold`, `serverNoContextTakeover`, `clientNoContextTakeover`, `serverMaxWindowBits` and `clientMaxWindowBits`, and this object has a `{name}`"
                                ),
                            );
                        }
                    }
                    Some(e)
                }
                _ => None,
            };
            let pmd_threshold = self.num_option(pmd_obj, "threshold", 1024.0)?;
            let pmd_reset_out =
                self.flag_option(pmd_obj, "serverNoContextTakeover", false)?;
            let pmd_reset_in =
                self.flag_option(pmd_obj, "clientNoContextTakeover", false)?;
            let pmd_bits_out = self.num_option(pmd_obj, "serverMaxWindowBits", 15.0)?;
            let pmd_bits_in = self.num_option(pmd_obj, "clientMaxWindowBits", 0.0)?;
            let pmd_on = Operand::Const(Const::Bool(pmd_on));
            let tracking = self.flag_option(opts, "clientTracking", true)?;
            let auto_pong = self.flag_option(opts, "autoPong", true)?;
            let skip_utf8 = self.flag_option(opts, "skipUTF8Validation", false)?;
            let sync_events = self.flag_option(opts, "allowSynchronousEvents", true)?;
            // `{ server }` takes another server's upgrades and binds nothing,
            // which is how an HTTP application and a WebSocket route share a
            // port. Several may attach to one server, which is what `ws`
            // reaches `noServer` for.
            if let Some(e) = opts.and_then(|e| self.named_option(e, "server")) {
                let (rv, ty, repr) = self.expr(e)?;
                // `node:http`'s and `node:https`'s, which are TypeScript: the
                // server binds nothing and the program's server hands it each
                // upgrade with the socket.
                if let Ty::Class(cls) = ty.inner().clone() {
                    let server = self.materialise(rv, ty.clone(), repr);
                    let made = self.rt_call(
                        "ts_ws_server_detached",
                        vec![
                            path, verify, protocols, max_payload, max_fragments, max_buffered, close_timeout,
                            pmd_threshold, tracking, auto_pong, skip_utf8, sync_events, pmd_on, pmd_reset_out,
                            pmd_reset_in, pmd_bits_out, pmd_bits_in,
                        ],
                        Ty::WsServer,
                        Repr::F64,
                    );
                    let wss = self.into_temp(made, Ty::WsServer, Repr::F64);
                    let member = crate::infer::VSlot::Method("_wsAttach".to_string());
                    let Some(sig) = self.a.slot_sig(&cls, &member).cloned() else {
                        return err(self.file, n.span, format!("`{cls}` takes no WebSocket server"));
                    };
                    let callee = self.method_callee(&cls, &member, server.clone(), &sig.ll_name);
                    let rv = self.call_with(callee, vec![server, wss.clone()], sig.ret, Repr::Int);
                    self.emit(StmtKind::Eval(rv));
                    return Ok((RValue::Use(wss), Ty::WsServer, Repr::F64));
                }
                // Either server type this compiler's table has, which are one
                // `TsHttp` under two names and one counting pair: the checker
                // has already refused anything that is neither.
                let http = self.materialise(rv, ty, repr);
                let rv = self.rt_call(
                    "ts_ws_server_attach",
                    vec![
                        http, path, verify, protocols, max_payload, max_fragments,
                        max_buffered, close_timeout, pmd_threshold, tracking,
                        auto_pong, skip_utf8, sync_events, pmd_on, pmd_reset_out,
                        pmd_reset_in, pmd_bits_out, pmd_bits_in,
                    ],
                    Ty::WsServer,
                    Repr::F64,
                );
                return Ok((rv, Ty::WsServer, Repr::F64));
            }
            // The connection queue the kernel holds, which only a server that
            // binds one of its own has.
            let backlog = self.num_option(opts, "backlog", 0.0)?;
            let rv = self.rt_call(
                "ts_ws_server_new",
                vec![
                    host, port, path, verify, protocols, max_payload, max_fragments,
                    max_buffered, close_timeout, backlog, pmd_threshold, tracking,
                    auto_pong, skip_utf8, sync_events, pmd_on, pmd_reset_out,
                    pmd_reset_in, pmd_bits_out, pmd_bits_in,
                ],
                Ty::WsServer,
                Repr::F64,
            );
            return Ok((rv, Ty::WsServer, Repr::F64));
        }
        // No arguments reads the clock; one is an instant, a string to parse
        // or a date to copy, and which is the argument's type; more is a local
        // civil time, which the runtime turns into an instant by taking the
        // zone off after the fact.
        if cname == "Date" {
            let n_args = n.arguments.len();
            if n_args == 0 {
                let rv = self.rt_call_pure("ts_date_now");
                self.used_rt.insert("ts_date_now");
                return Ok((rv, Ty::Date, Repr::F64));
            }
            if let [a] = n.arguments.as_slice() {
                let Some(e) = a.as_expression() else {
                    return err(self.file, n.span, "`new Date` takes a number, a string or a date");
                };
                let (rv, t, r) = self.expr(e)?;
                let v = self.materialise(rv, t.clone(), r);
                let ms = self.date_instant(v, &t, r, n.span)?;
                let rv = self.rt_call("ts_date_new", vec![ms], Ty::Date, Repr::F64);
                return Ok((rv, Ty::Date, Repr::F64));
            }
            let mut parts: Vec<Operand> = Vec::new();
            for a in &n.arguments {
                let Some(e) = a.as_expression() else {
                    return err(self.file, n.span, "`new Date` takes numbers");
                };
                let (rv, t, r) = self.expr_as(e, &Ty::Num, Repr::F64)?;
                parts.push(self.materialise(rv, t, r));
            }
            // The defaults the specification gives: the day of the month is
            // one and everything else is zero.
            let d = |i: usize, fallback: f64| -> Operand {
                parts.get(i).cloned().unwrap_or(Operand::Const(Const::F64(fallback.to_bits())))
            };
            let args = vec![
                d(0, 0.0), d(1, 0.0), d(2, 1.0), d(3, 0.0),
                d(4, 0.0), d(5, 0.0), d(6, 0.0),
            ];
            let rv = self.rt_call("ts_date_local", args, Ty::Num, Repr::F64);
            let ms = self.materialise(rv, Ty::Num, Repr::F64);
            let rv = self.rt_call("ts_date_new", vec![ms], Ty::Date, Repr::F64);
            return Ok((rv, Ty::Date, Repr::F64));
        }
        if cname == "Console" {
            let mut args: Vec<Operand> = Vec::new();
            for a in &n.arguments {
                let Some(e) = a.as_expression() else {
                    return err(self.file, n.span, "`new Console` takes streams");
                };
                let (rv, t, r) = self.expr(e)?;
                args.push(self.materialise(rv, t, r));
            }
            // With one stream both halves go to it, which is what node does
            // when only `stdout` is given.
            let out = args.first().cloned().unwrap_or(Operand::Const(Const::Undef));
            let errs = args.get(1).cloned().unwrap_or_else(|| out.clone());
            let indent = Operand::Const(Const::F64(2f64.to_bits()));
            let rv = self.rt_call(
                "ts_console_new",
                vec![out, errs, indent],
                Ty::Console,
                Repr::F64,
            );
            return Ok((rv, Ty::Console, Repr::F64));
        }
        if cname == "TextEncoder" {
            let rv = self.rt_call_pure("ts_encoder_new");
            self.used_rt.insert("ts_encoder_new");
            return Ok((rv, Ty::TextEncoder, Repr::F64));
        }
        if cname == "Headers" {
            // An init, which is the same object `fetch` and a response take,
            // so it goes through the one builder rather than a second copy of
            // the walk.
            if let Some(e) = n.arguments.first().and_then(|a| a.as_expression()) {
                let hs = self.header_set(e, n.span, "new Headers")?;
                return Ok((RValue::Use(hs), Ty::Headers, Repr::F64));
            }
            let rv = self.rt_call_pure("ts_headers_new");
            self.used_rt.insert("ts_headers_new");
            return Ok((rv, Ty::Headers, Repr::F64));
        }
        // `new ReadableStream({ start, pull, cancel })`. Each field is lowered
        // to a closure here and handed over by position, so nothing at run
        // time looks anything up by name: the literal is read where it was
        // written, which is the same rule the response init follows.
        // The three constructors that take a literal of callbacks. What each
        // stream carries came off the type argument in `infer.rs`, and the
        // element operations for it go over as a constant: the promise a read
        // answers is given the pair that releases a chunk, so a stream of
        // strings and a stream of bytes differ by nothing else.
        if cname == "ReadableStream" {
            let ty = self.node_ty(n.node_id()).inner().clone();
            let elem = crate::api::elem_of(&ty);
            let (mut parts, answers) =
                self.callback_literal(n.arguments.first(), &["start", "pull", "cancel"])?;
            parts.push(self.option_num_or(
                n.arguments.get(1).and_then(|a| a.as_expression()),
                "highWaterMark",
                0.0,
            )?);
            parts.push(Operand::Const(Const::ElemOps(elem)));
            // `runtime/stream.c`'s `SOURCE_*`, in the order the names above
            // are in: a `start` or a `pull` that answers a promise is called
            // for one and waited on.
            parts.push(Operand::Const(Const::Int(answers)));
            let rv = self.rt_call("ts_stream_new_from", parts, ty.clone(), Repr::F64);
            return Ok((rv, ty, Repr::F64));
        }
        if cname == "WritableStream" {
            let ty = self.node_ty(n.node_id()).inner().clone();
            let elem = crate::api::elem_of(&ty);
            let (mut parts, answers) = self
                .callback_literal(n.arguments.first(), &["start", "write", "close", "abort"])?;
            parts.push(self.option_num_or(
                n.arguments.get(1).and_then(|a| a.as_expression()),
                "highWaterMark",
                0.0,
            )?);
            parts.push(Operand::Const(Const::ElemOps(elem)));
            // `runtime/stream.c`'s `SINK_*`, in the order the names above are
            // in: a `start`, `write` or `close` that answers a promise is
            // waited on.
            parts.push(Operand::Const(Const::Int(answers)));
            let rv = self.rt_call("ts_writable_new_from", parts, ty.clone(), Repr::F64);
            return Ok((rv, ty, Repr::F64));
        }
        if cname == "TransformStream" {
            let ty = self.node_ty(n.node_id()).inner().clone();
            let (mut parts, _) =
                self.callback_literal(n.arguments.first(), &["start", "transform", "flush"])?;
            // The readable half's mark, which is what the writable half's
            // backpressure is read off: the second strategy the standard takes
            // is the writable's, and a synchronous sink never queues.
            parts.push(self.option_num_or(
                n.arguments.get(1).and_then(|a| a.as_expression()),
                "highWaterMark",
                0.0,
            )?);
            parts.push(Operand::Const(Const::ElemOps(crate::api::in_of(&ty))));
            parts.push(Operand::Const(Const::ElemOps(crate::api::out_of(&ty))));
            let rv = self.rt_call("ts_transform_new_from", parts, ty.clone(), Repr::F64);
            return Ok((rv, ty, Repr::F64));
        }
        if cname == "ReadableStreamDefaultReader" || cname == "WritableStreamDefaultWriter" {
            let ty = self.node_ty(n.node_id()).inner().clone();
            let readable = matches!(ty, Ty::StreamReader(_));
            let Some(e) = n.arguments.first().and_then(|a| a.as_expression()) else {
                return err(self.file, n.span, format!("`new {cname}` needs a stream"));
            };
            let (rv, sty, srepr) = self.expr(e)?;
            let s = self.materialise(rv, sty, srepr);
            let helper =
                if readable { "ts_stream_get_reader" } else { "ts_writable_get_writer" };
            let rv = self.rt_call(helper, vec![s], ty.clone(), Repr::F64);
            return Ok((rv, ty, Repr::F64));
        }
        // `new CompressionStream(format)` and its inverse. Both arguments the
        // runtime takes are settled here where they can be: which of the two
        // classes it is comes from the name, and which of the three framings
        // from the literal the checker already read, or from the string the
        // program computed as it runs.
        if cname == "CompressionStream" || cname == "DecompressionStream" {
            let deflating = cname == "CompressionStream";
            let Some(e) = n.arguments.first().and_then(|a| a.as_expression()) else {
                return err(self.file, n.span, format!("`new {cname}` needs its format"));
            };
            let wrap = match crate::infer::compression_format(e) {
                Some(wrap) => Operand::Const(Const::Int(wrap)),
                None => {
                    let (rv, t, r) = self.expr_as(e, &Ty::Str, Repr::F64)?;
                    let format = self.materialise(rv, t, r);
                    let rv = self.rt_call(
                        "ts_compression_format",
                        vec![format, Operand::Const(Const::Bool(deflating))],
                        Ty::Num,
                        Repr::Int,
                    );
                    self.into_temp(rv, Ty::Num, Repr::Int)
                }
            };
            let bytes = Ty::TypedArray(crate::ty::Prim::U8);
            let out = Ty::TransformStream(Arc::new(bytes.clone()), Arc::new(bytes));
            let rv = self.rt_call(
                "ts_compression_stream_new",
                vec![
                    Operand::Const(Const::Bool(deflating)),
                    wrap,
                ],
                out.clone(),
                Repr::F64,
            );
            return Ok((rv, out, Repr::F64));
        }
        if cname == "TextDecoderStream" {
            let label = match n.arguments.first().and_then(|a| a.as_expression()) {
                Some(e) => {
                    let (rv, ty, repr) = self.expr_as(e, &Ty::Str.opt(), Repr::F64)?;
                    self.materialise(rv, ty, repr)
                }
                None => Operand::Const(Const::Undef),
            };
            let opts = n.arguments.get(1).and_then(|a| a.as_expression());
            let o = self.open_expr(opts, "TextDecoderStream", n.span)?;
            let fatal = self.flag_or(&o, "fatal", false)?;
            let ignore = self.flag_or(&o, "ignoreBOM", false)?;
            let rv = self.rt_call(
                "ts_decoder_stream_new",
                vec![label, fatal, ignore],
                Ty::TextDecoderStream,
                Repr::F64,
            );
            return Ok((rv, Ty::TextDecoderStream, Repr::F64));
        }
        // A pattern that arrives as a string. The flags are a string too, and
        // an absent one is the empty string rather than nothing: the helper
        // reads both, and handing it a null pointer for the second would be a
        // read through nothing on the first flag it looked at.
        if cname == "RegExp" {
            // A pattern the checker could read is one the emitter wrote a
            // matcher for, so the object is built over that function instead of
            // over a parse. `source` and `flags` are still the strings the
            // program will read back, and `lastIndex` still moves, so nothing
            // about it being an object changes.
            if let Some(i) = self.a.regex_at.get(&n.node_id()).copied() {
                return Ok(self.compiled_regexp(i));
            }
            let mut rx_source: Option<Operand> = None;
            let mut static_flags: Option<u32> = None;
            let pat = match n.arguments.first().and_then(|a| a.as_expression()) {
                Some(e) => {
                    let (rv, aty, arepr) = self.expr(e)?;
                    match aty.inner() {
                        Ty::RegExp => {
                            let rx = self.materialise(rv, aty, arepr);
                            let src = self.rt_call("ts_regexp_source", vec![rx.clone()], Ty::Str, Repr::F64);
                            rx_source = Some(rx);
                            self.materialise(src, Ty::Str, Repr::F64)
                        }
                        Ty::Regex => {
                            let _ = self.materialise(rv, aty, arepr);
                            if let Some(idx) = self.regex_at(e) {
                                let re = self.a.regexes[idx as usize].clone();
                                let src = self.intern(&re.source);
                                static_flags = Some(self.intern(&re.flags.text()));
                                Operand::Const(Const::Str(src))
                            } else {
                                let empty = self.intern("");
                                Operand::Const(Const::Str(empty))
                            }
                        }
                        _ if aty.is_opt() => {
                            let maybe = self.materialise(rv, aty.clone(), arepr);
                            let empty = self.intern("");
                            let out = self.temp(Ty::Str, Repr::F64);
                            let absent = self.is_nullish(maybe.clone(), &aty);
                            let (gone, here, join) = (self.fresh(), self.fresh(), self.fresh());
                            self.terminate(Term::If { cond: absent, then: gone, else_: here });
                            self.start(gone);
                            self.emit(StmtKind::Assign(
                                Place::Local(out),
                                RValue::Use(Operand::Const(Const::Str(empty))),
                            ));
                            self.terminate(Term::Goto(join));
                            self.start(here);
                            let (cv, ct, cr) = self.convert(RValue::Use(maybe), aty, arepr, &Ty::Str, Repr::F64);
                            let present = self.materialise(cv, ct, cr);
                            self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(present)));
                            self.terminate(Term::Goto(join));
                            self.start(join);
                            Operand::Copy(Place::Local(out))
                        }
                        _ => {
                            let (rv, aty, arepr) = self.convert(rv, aty, arepr, &Ty::Str, Repr::F64);
                            self.materialise(rv, aty, arepr)
                        }
                    }
                }
                None => {
                    let empty = self.intern("");
                    Operand::Const(Const::Str(empty))
                }
            };
            let flags = match n.arguments.get(1).and_then(|a| a.as_expression()) {
                Some(e) => {
                    let (rv, aty, arepr) = self.expr(e)?;
                    if aty == Ty::Undef {
                        let _ = self.materialise(rv, aty, arepr);
                        if let Some(rx) = rx_source {
                            let flg = self.rt_call("ts_regexp_flags", vec![rx], Ty::Str, Repr::F64);
                            self.materialise(flg, Ty::Str, Repr::F64)
                        } else if let Some(flg) = static_flags {
                            Operand::Const(Const::Str(flg))
                        } else {
                            let empty = self.intern("");
                            Operand::Const(Const::Str(empty))
                        }
                    } else if aty.is_opt() {
                        let maybe = self.materialise(rv, aty.clone(), arepr);
                        let out = self.temp(Ty::Str, Repr::F64);
                        let absent = self.is_nullish(maybe.clone(), &aty);
                        let (gone, here, join) = (self.fresh(), self.fresh(), self.fresh());
                        self.terminate(Term::If { cond: absent, then: gone, else_: here });
                        self.start(gone);
                        let fallback = if let Some(rx) = rx_source {
                            let flg = self.rt_call("ts_regexp_flags", vec![rx], Ty::Str, Repr::F64);
                            self.materialise(flg, Ty::Str, Repr::F64)
                        } else if let Some(flg) = static_flags {
                            Operand::Const(Const::Str(flg))
                        } else {
                            let empty = self.intern("");
                            Operand::Const(Const::Str(empty))
                        };
                        self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(fallback)));
                        self.terminate(Term::Goto(join));
                        self.start(here);
                        let (cv, ct, cr) = self.convert(RValue::Use(maybe), aty, arepr, &Ty::Str, Repr::F64);
                        let present = self.materialise(cv, ct, cr);
                        self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(present)));
                        self.terminate(Term::Goto(join));
                        self.start(join);
                        Operand::Copy(Place::Local(out))
                    } else {
                        let (rv, aty, arepr) = self.convert(rv, aty, arepr, &Ty::Str, Repr::F64);
                        self.materialise(rv, aty, arepr)
                    }
                }
                None => {
                    if let Some(rx) = rx_source {
                        let flg = self.rt_call("ts_regexp_flags", vec![rx], Ty::Str, Repr::F64);
                        self.materialise(flg, Ty::Str, Repr::F64)
                    } else if let Some(flg) = static_flags {
                        Operand::Const(Const::Str(flg))
                    } else {
                        let empty = self.intern("");
                        Operand::Const(Const::Str(empty))
                    }
                }
            };
            let rv = self.rt_call("ts_regexp_new", vec![pat, flags], Ty::RegExp, Repr::F64);
            return Ok((rv, Ty::RegExp, Repr::F64));
        }
        // `new DatabaseSync(path, options)`. Five flags, each a boolean
        // literal the checker has already held against the list, so what
        // reaches the runtime is five constants and no object.
        if cname == "DynamicLibrary" {
            let Some(e) = n.arguments.first().and_then(|a| a.as_expression()) else {
                return err(self.file, n.span, "`new DynamicLibrary` needs a path");
            };
            let path = crate::build::lower::ffi::path_of(self, e)?;
            let rv = self.rt_call("ts_ffi_open", vec![path], Ty::Library, Repr::F64);
            return Ok((rv, Ty::Library, Repr::F64));
        }
        if cname == "SQL" {
            let url = match n.arguments.first().and_then(|a| a.as_expression()) {
                Some(e) => {
                    let (rv, t, r) = self.expr_as(e, &Ty::Str, Repr::F64)?;
                    self.materialise(rv, t, r)
                }
                None => {
                    return err(self.file, n.span, "`new SQL` needs a connection string to open")
                }
            };
            // `{ max: n }`, folded to a constant here: how many connections
            // there may be is what a program wrote and never what it computed,
            // so the runtime is handed a number and no object at all.
            let max = match n.arguments.get(1).and_then(|a| a.as_expression()) {
                Some(e) => match crate::build::lower::pg::max_of(e) {
                    Ok(v) => v,
                    Err(m) => return err(self.file, e.span(), m),
                },
                None => 1.0,
            };
            let max = Operand::Const(Const::F64(max.to_bits()));
            let rv = self.rt_call("ts_pg_pool_new", vec![url, max], Ty::Sql, Repr::F64);
            return Ok((rv, Ty::Sql, Repr::F64));
        }
        if cname == "DatabaseSync" || cname == "Database" {
            let path = match n.arguments.first().and_then(|a| a.as_expression()) {
                Some(e) => {
                    let (rv, t, r) = self.expr_as(e, &Ty::Str, Repr::F64)?;
                    self.materialise(rv, t, r)
                }
                None => return err(self.file, n.span, "`new DatabaseSync` needs a path to open"),
            };
            let opts = n.arguments.get(1).and_then(|a| a.as_expression());
            let flag = |name: &str, default: bool| -> bool {
                let Some(Expression::ObjectExpression(o)) = opts else { return default };
                for p in &o.properties {
                    let ObjectPropertyKind::ObjectProperty(p) = p else { continue };
                    if p.key.static_name().as_deref() != Some(name) {
                        continue;
                    }
                    if let Expression::BooleanLiteral(v) = &p.value {
                        return v.value;
                    }
                }
                default
            };
            let ty = Ty::Database;
            let rv = self.rt_call(
                "ts_sqlite_open",
                vec![
                    path,
                    Operand::Const(Const::Bool(flag("open", true))),
                    Operand::Const(Const::Bool(flag("readOnly", false))),
                    // Node creates the file unless the connection is read-only,
                    // and has no option of its own for it.
                    Operand::Const(Const::Bool(!flag("readOnly", false))),
                    Operand::Const(Const::Bool(flag("enableForeignKeyConstraints", true))),
                    // Node rejects a double-quoted string literal in DML and
                    // accepts one in DDL, and this option is what turns the
                    // first half back on.
                    Operand::Const(Const::Bool(flag(
                        "enableDoubleQuotedStringLiterals",
                        false,
                    ))),
                ],
                ty.clone(),
                Repr::F64,
            );
            return Ok((rv, ty, Repr::F64));
        }
        if cname == "Intl.NumberFormat" {
            let args = crate::build::lower::intl::number_format_args(self, n)?;
            let rv = self.rt_call("ts_intl_number_new", args, Ty::NumberFormat, Repr::F64);
            return Ok((rv, Ty::NumberFormat, Repr::F64));
        }
        if cname == "Intl.PluralRules" {
            let args = crate::build::lower::intl::plural_args(self, n)?;
            let rv = self.rt_call("ts_intl_plural_new", args, Ty::PluralRules, Repr::F64);
            return Ok((rv, Ty::PluralRules, Repr::F64));
        }
        if cname == "Intl.ListFormat" {
            let args = crate::build::lower::intl::list_format_args(self, n)?;
            let rv = self.rt_call("ts_intl_list_new", args, Ty::ListFormat, Repr::F64);
            return Ok((rv, Ty::ListFormat, Repr::F64));
        }
        if cname == "Intl.Locale" {
            let args = crate::build::lower::intl::locale_args(self, n)?;
            let rv = self.rt_call("ts_intl_locale_new", args, Ty::Locale, Repr::F64);
            return Ok((rv, Ty::Locale, Repr::F64));
        }
        if cname == "Intl.DurationFormat" {
            let args = crate::build::lower::intl::duration_args(self, n)?;
            let rv = self.rt_call("ts_intl_duration_new", args, Ty::DurationFormat, Repr::F64);
            return Ok((rv, Ty::DurationFormat, Repr::F64));
        }
        if cname == "Intl.Collator" {
            let args = crate::build::lower::intl::collator_args(self, n)?;
            let rv = self.rt_call("ts_intl_collator_new", args, Ty::Collator, Repr::F64);
            return Ok((rv, Ty::Collator, Repr::F64));
        }
        if cname == "Intl.RelativeTimeFormat" {
            let args = crate::build::lower::intl::relative_args(self, n)?;
            let rv = self.rt_call("ts_intl_reltime_new", args, Ty::RelativeFormat, Repr::F64);
            return Ok((rv, Ty::RelativeFormat, Repr::F64));
        }
        if cname == "Intl.DisplayNames" {
            let args = crate::build::lower::intl::display_args(self, n)?;
            let rv = self.rt_call("ts_intl_display_new", args, Ty::DisplayNames, Repr::F64);
            return Ok((rv, Ty::DisplayNames, Repr::F64));
        }
        if cname == "Intl.Segmenter" {
            let words = crate::build::lower::intl::segmenter_words(self, n)?;
            let args = crate::build::lower::intl::segmenter_args(self, n)?;
            let ty = Ty::Segmenter(words);
            let rv = self.rt_call("ts_intl_segmenter_new", args, ty.clone(), Repr::F64);
            return Ok((rv, ty, Repr::F64));
        }
        if cname == "Intl.DateTimeFormat" {
            let args = crate::build::lower::intl::datetime_args(self, n)?;
            let rv =
                self.rt_call("ts_intl_datetime_new", args, Ty::DateTimeFormat, Repr::F64);
            return Ok((rv, Ty::DateTimeFormat, Repr::F64));
        }
        if cname == "FormData" {
            let ty = self.node_ty(n.node_id());
            let Ty::FormData(value) = &ty else { return err(self.file, n.span, "FormData needs its entry type"); };
            let Some((_, string_tag)) = self.a.slot_of(&Ty::Sum(*value), &Ty::Str) else { return err(self.file, n.span, "FormData string tag is missing"); };
            let Some((_, file_tag)) = self.a.slot_of(&Ty::Sum(*value), &Ty::File) else { return err(self.file, n.span, "FormData File tag is missing"); };
            let args = vec![Operand::Const(Const::ElemOps(Ty::Sum(*value))),
                Operand::Const(Const::Int(string_tag as i64)), Operand::Const(Const::Int(file_tag as i64))];
            return Ok((self.rt_call("ts_formdata_new", args, ty.clone(), Repr::F64), ty, Repr::F64));
        }
        // A query made of pairs rather than parsed out of text.
        if cname == "URLSearchParams"
            && let Some(e) = n.arguments.first().and_then(|a| a.as_expression())
            && !self.node_ty(e.node_id()).inner().is_str()
        {
            let made = self.rt_call("ts_params_new", vec![Operand::Const(Const::Undef)], Ty::SearchParams, Repr::F64);
            let params = self.into_temp(made, Ty::SearchParams, Repr::F64);
            let (rv, aty, arepr) = self.expr(e)?;
            let init = self.materialise(rv, aty.clone(), arepr);
            self.fill_pairs(&params, init, &aty, e.span(), &crate::build::lower::http::PairSink::PARAMS)?;
            return Ok((RValue::Use(params), Ty::SearchParams, Repr::F64));
        }
        if cname == "URL" || cname == "URLSearchParams" {
            let ty = if cname == "URL" { Ty::Url } else { Ty::SearchParams };
            let most = if cname == "URL" { 2 } else { 1 };
            let mut args = Vec::new();
            for i in 0..most {
                args.push(match n.arguments.get(i).and_then(|a| a.as_expression()) {
                    Some(e) => {
                        let (rv, aty, arepr) = self.expr(e)?;
                        self.materialise(rv, aty, arepr)
                    }
                    None => Operand::Const(Const::Undef),
                });
            }
            let helper = if cname == "URL" { "ts_url_new" } else { "ts_params_new" };
            let rv = self.rt_call(helper, args, ty.clone(), Repr::F64);
            return Ok((rv, ty, Repr::F64));
        }
        if cname == "TextEncoderStream" {
            let rv = self.rt_call_pure("ts_encoder_stream_new");
            self.used_rt.insert("ts_encoder_stream_new");
            return Ok((rv, Ty::TextEncoderStream, Repr::F64));
        }
        // `new Response(body)`. The status is the specification's default and
        // the serialiser supplies it, so nothing is passed for it. Which of
        // the two helpers is called is what decides the media type: a string
        // body gets `text/plain;charset=UTF-8` and a byte body gets none,
        // which is the same rule the standard's body extraction states.
        // `new Request(url, init)`, which is the same init `fetch` reads and
        // the same object a `Response` is under the other type. Reading it in
        // one place is what keeps the two from disagreeing about what a body
        // is; `redirect`, `duplex` and `signal` belong to a request being made
        // rather than to one being built, so they are refused by name.
        if cname == "Request" {
            return crate::build::lower::httpc::request_new(self, n);
        }
        if cname == "Response" {
            let mut which = "ts_response_new";
            let mut extracted = None;
            let body = match n.arguments.first().and_then(|a| a.as_expression()) {
                Some(e) => {
                    let (rv, ty, repr) = self.expr(e)?;
                    let body = self.materialise(rv, ty.clone(), repr);
                    which = match &ty {
                        Ty::TypedArray(_) => "ts_response_new_bytes",
                        // A body with no length to declare, so it goes out
                        // chunked and a chunk at a time. That is what makes a
                        // large answer not a large allocation.
                        Ty::ReadableStream(_) => "ts_response_new_stream",
                        Ty::Blob => "ts_response_new_blob",
                        Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) => "ts_response_new",
                        // Any other body the standard extracts, and one whose
                        // kind is known only as the program runs.
                        _ => {
                            extracted = Some(self.response_of_body(body.clone(), &ty, e.span())?.0);
                            "ts_response_new"
                        }
                    };
                    body
                }
                None => Operand::Const(Const::Undef),
            };
            let f = which;
            let rv = match extracted {
                Some(rv) => rv,
                None => self.rt_call(f, vec![body], Ty::Response, Repr::F64),
            };
            let Some(init) = n.arguments.get(1).and_then(|a| a.as_expression()) else {
                return Ok((rv, Ty::Response, Repr::F64));
            };
            // An init, so the response lands in a local and the options are
            // applied to it. Nothing here runs for a response built without
            // one, which is what keeps the answer that reads nothing free.
            let res = self.into_temp(rv, Ty::Response, Repr::F64);
            self.response_init(&res, init)?;
            return Ok((RValue::Use(res), Ty::Response, Repr::F64));
        }
        if cname == "ArrayBuffer" {
            let Some(e) = n.arguments.first().and_then(|a| a.as_expression()) else {
                return err(self.file, n.span, "`new ArrayBuffer` needs a length");
            };
            let (rv, t, r) = self.expr_as(e, &Ty::Num, Repr::F64)?;
            let len = self.materialise(rv, t, r);
            // A `maxByteLength` is the whole of what makes a buffer resizable,
            // so its presence is the flag and there is nothing else to read.
            let opts = n.arguments.get(1).and_then(|a| a.as_expression());
            let max = self.option_num(opts, "maxByteLength", n.span)?;
            let resizable = i64::from(max.is_some());
            let max = max.unwrap_or(Operand::Const(Const::F64(0f64.to_bits())));
            let rv = self.rt_call(
                "ts_buffer_new",
                vec![len, max, Operand::Const(Const::Int(resizable))],
                Ty::ArrayBuffer,
                Repr::F64,
            );
            return Ok((rv, Ty::ArrayBuffer, Repr::F64));
        }
        if cname == "SharedArrayBuffer" {
            let Some(e) = n.arguments.first().and_then(|a| a.as_expression()) else {
                return err(self.file, n.span, "`new SharedArrayBuffer` needs a length");
            };
            let (rv, t, r) = self.expr_as(e, &Ty::Num, Repr::F64)?;
            let len = self.materialise(rv, t, r);
            let opts = n.arguments.get(1).and_then(|a| a.as_expression());
            let max = self.option_num(opts, "maxByteLength", n.span)?;
            let growable = i64::from(max.is_some());
            let max = max.unwrap_or(Operand::Const(Const::F64(0f64.to_bits())));
            let rv = self.rt_call(
                "ts_buffer_new_shared",
                vec![len, max, Operand::Const(Const::Int(growable))],
                Ty::SharedArrayBuffer,
                Repr::F64,
            );
            return Ok((rv, Ty::SharedArrayBuffer, Repr::F64));
        }
        // The same view a typed array is, with a one-byte element and no width
        // of its own: every access names one instead.
        if cname == "DataView" {
            return self.new_buffer_view(n, 1, Ty::DataView);
        }
        // A typed array is an ordinary `TsArray` with the width's element and
        // no element operations, so it allocates through the same helper. The
        // payload arrives zeroed, which is what `new Uint8Array(n)` promises.
        if let Some(p) = crate::ty::Prim::from_name(&cname) {
            let ty = Ty::TypedArray(p);
            let Some(e) = n.arguments.first().and_then(|a| a.as_expression()) else {
                let rv = self.rt_call(
                    "ts_bytes_new",
                    vec![
                        Operand::Const(Const::Int(p.size())),
                        Operand::Const(Const::F64(0f64.to_bits())),
                    ],
                    ty.clone(),
                    Repr::F64,
                );
                return Ok((rv, ty, Repr::F64));
            };
            // Over a buffer it owns nothing and reads somebody else's bytes,
            // which is the other constructor entirely rather than a variation
            // on this one.
            if self.node_ty_opt(e.node_id()).is_some_and(|ty| self.a.is_array_buffer_like(&ty)) {
                return self.new_buffer_view(n, p.size(), ty);
            }
            if let Some(Ty::TypedArray(from)) = self.node_ty_opt(e.node_id()).as_ref().map(Ty::inner) {
                let from = *from;
                let (rv, source_ty, repr) = self.expr(e)?;
                let source = self.materialise(rv, source_ty, repr);
                let rv = self.rt_call(
                    "ts_bytes_from_typed",
                    vec![
                        source,
                        Operand::Const(Const::Int(p.size())),
                        Operand::Const(Const::Int(p.tag())),
                        Operand::Const(Const::Int(from.tag())),
                    ],
                    ty.clone(),
                    Repr::F64,
                );
                return Ok((rv, ty, Repr::F64));
            }
            // The values, converted at this width, which is the same
            // operation `Int32Array.from` is.
            if matches!(self.node_ty_opt(e.node_id()).as_ref().map(Ty::inner), Some(Ty::Array(el)) if (el.is_num() && !p.is_big()) || (el.inner() == &Ty::BigInt && p.is_big()))
            {
                let (arv, at, ar) = self.expr(e)?;
                let src = self.materialise(arv, at, ar);
                // Which representation the source payload is in, which the
                // helper cannot work out: a `number` element is an `i64` where
                // nothing needed the fraction, and reading one as a double
                // stores a zero.
                let src_int = self.a.elem_repr(&Ty::Num) == Repr::Int;
                let rv = self.rt_call(
                    "ts_bytes_from_array",
                    vec![
                        src,
                        Operand::Const(Const::Int(p.size())),
                        Operand::Const(Const::Int(p.tag())),
                        Operand::Const(Const::Bool(src_int)),
                    ],
                    ty.clone(),
                    Repr::F64,
                );
                return Ok((rv, ty, Repr::F64));
            }
            if let Some(Ty::Tuple(items)) = self.node_ty_opt(e.node_id()).map(|t| t.inner().clone())
                && items.iter().all(|it| (it.is_num() && !p.is_big()) || (it.inner() == &Ty::BigInt && p.is_big()))
            {
                let (trv, tt, tr) = self.expr(e)?;
                let tup = self.materialise(trv, tt, tr);
                let elem = p.elem_ty();
                let src = self.tuple_array(&tup, &items, &elem)?;
                let src_int = self.a.elem_repr(&elem) == Repr::Int;
                let rv = self.rt_call(
                    "ts_bytes_from_array",
                    vec![
                        src,
                        Operand::Const(Const::Int(p.size())),
                        Operand::Const(Const::Int(p.tag())),
                        Operand::Const(Const::Bool(src_int)),
                    ],
                    ty.clone(),
                    Repr::F64,
                );
                return Ok((rv, ty, Repr::F64));
            }
            let (lrv, lty, lrepr) = self.expr_as(e, &Ty::Num, Repr::F64)?;
            let len = self.materialise(lrv, lty, lrepr);
            let rv = self.rt_call(
                "ts_bytes_new",
                vec![Operand::Const(Const::Int(p.size())), len],
                ty.clone(),
                Repr::F64,
            );
            return Ok((rv, ty, Repr::F64));
        }
        // `new String(v)`: the string `v` converts to, as `String(v)` would
        // answer it, wrapped in a header that says it is an object.
        if cname == "String" {
            let s = match n.arguments.first().and_then(|a| a.as_expression()) {
                Some(e) => {
                    let (rv, t, r) = self.expr(e)?;
                    let o = self.materialise(rv, t.clone(), r);
                    self.to_string_op(o, &t, r, e.span())?
                }
                None => Operand::Const(Const::Str(self.intern(""))),
            };
            let rv = self.rt_call("ts_string_object", vec![s], Ty::Str, Repr::F64);
            return Ok((rv, Ty::Str, Repr::F64));
        }
        // `new Array<T>(n)`: one call, and the payload arrives zeroed because
        // `ts_array_new` has to zero it anyway for the counted element types.
        if cname == "Array" {
            let ty = self.node_ty(n.node_id());
            return self.build_array_ctor(&n.arguments, ty, n.span);
        }
        // In JS units, `new Function(...)` compiles in CSP-enforced AOT mode,
        // throwing a runtime TypeError so `try { new Function(...) } catch {}`
        // feature detection selects the safe AOT fallback path.
        if cname == "Function" && self.graph.unit(self.file).program.source_type.is_javascript() {
            let ty = self.node_ty(n.node_id());
            for arg in &n.arguments {
                if let Some(e) = arg.as_expression() {
                    let (rv, at, ar) = self.expr(e)?;
                    let _ = self.materialise(rv, at, ar);
                }
            }
            let message = self.intern("Code generation from strings disallowed for this context");
            let call = self.rt_call("ts_type_error", vec![Operand::Const(Const::Str(message))], Ty::Void, Repr::Int);
            self.emit(StmtKind::Eval(call));
            self.terminate(Term::Unreachable);
            let dead = self.fresh();
            self.start(dead);
            let zero = zero_of(&ty, Repr::F64);
            return Ok((RValue::Use(zero), ty, Repr::F64));
        }
        // Both `tty` constructibles are the one stream over a descriptor the
        // program opened. `ts_tty_open` refuses one that is not a terminal,
        // which is what node does rather than answering a stream that reports
        // `undefined` for everything it has. Which of the two it was opened
        // as goes with it, an import of `ReadStream` being bound under the
        // other's name: a `ReadStream` has no `getColorDepth`, and
        // `styleText` reads that.
        if cname == "WriteStream" || cname == "ReadStream" {
            let Some(e) = n.arguments.first().and_then(|a| a.as_expression()) else {
                return err(self.file, n.span, format!("`new tty.{cname}` needs a descriptor"));
            };
            let imported_as_reader = matches!(
                n.callee.without_parentheses(),
                Expression::Identifier(id)
                    if self.sym_of_ref(id).is_some_and(|sym| self.a.tty_readers.contains(&sym))
            );
            let reader = Const::Int(i64::from(cname == "ReadStream" || imported_as_reader));
            let (rv, t, r) = self.expr_as(e, &Ty::Num, Repr::F64)?;
            let fd = self.materialise(rv, t, r);
            let rv = self.rt_call("ts_tty_open", vec![fd, Operand::Const(reader)], Ty::Stdio, Repr::F64);
            return Ok((rv, Ty::Stdio, Repr::F64));
        }
        if cname == "Promise" {
            let node = n.node_id();
            let ty = self.node_ty(node);
            let inner = match ty.inner() {
                Ty::Promise(t) => (**t).clone(),
                _ => Ty::Void,
            };
            let rv = self.rt_call(
                "ts_promise_new_of",
                vec![Operand::Const(Const::ValueOps(inner.clone()))],
                ty.clone(),
                Repr::F64,
            );
            let p = self.materialise(rv, ty.clone(), Repr::F64);
            let resolve = self.resolve_closure(&p, &inner);
            let fnty = Ty::Fn(Arc::new(crate::ty::FnTy::new(vec![inner], Ty::Void)));
            let Some(e) = n.arguments.first().and_then(|a| a.as_expression()) else {
                return err(self.file, n.span, "`new Promise` takes an executor");
            };
            let (erv, et, er) = self.expr(e)?;
            // How many arguments the executor actually declares. A closure is
            // called through a pointer with the arguments built at the site,
            // so handing one more than it takes is undefined rather than
            // ignored: an executor naming only `resolve` gets only `resolve`.
            let declared: Vec<Ty> = match et.inner() {
                Ty::Fn(f) => f.params.clone(),
                _ => Vec::new(),
            };
            let exec = self.materialise(erv, et, er);
            // Each as the executor declared it: `rej: (e: Error) => void` is
            // handed the `reject` that takes any reason through an adapter,
            // or the `Error` it passes would be read as a tagged word.
            let handed = |b: &mut Self, value: Operand, ty: Ty, at: usize| -> Operand {
                match declared.get(at) {
                    Some(want) if *want != ty => {
                        let (rv, t, r) = b.convert(RValue::Use(value), ty, Repr::F64, want, Repr::F64);
                        b.materialise(rv, t, r)
                    }
                    _ => value,
                }
            };
            let mut args = vec![handed(self, resolve, fnty, 0)];
            if declared.len() >= 2 {
                let reject = self.reject_closure(&p);
                let reject_ty = Ty::Fn(Arc::new(crate::ty::FnTy::new(vec![Ty::Unknown], Ty::Void)));
                args.push(handed(self, reject, reject_ty, 1));
            }
            // An executor that throws rejects the promise it was building,
            // which is what the standard's `new Promise` does with the
            // completion; the throw stops here rather than at the caller.
            let body_b = self.fresh();
            let catch_b = self.fresh();
            let join = self.fresh();
            self.body.blocks[catch_b as usize].catches = true;
            self.terminate(Term::Goto(body_b));
            self.start(body_b);
            self.unwind.push(catch_b);
            let call =
                self.closure_call(Callee::Closure(exec), args, 2, Ty::Void, Repr::Int);
            self.emit(StmtKind::Eval(call));
            self.unwind.pop();
            self.terminate(Term::Goto(join));
            self.start(catch_b);
            let rej = self.rt_call("ts_promise_reject_current_into", vec![p.clone()], Ty::Void, Repr::Int);
            self.emit(StmtKind::Eval(rej));
            self.terminate(Term::Goto(join));
            self.start(join);
            return Ok((RValue::Use(p), ty, Repr::F64));
        }
        let cname = match cname.as_str() {
            "WeakMap" => "Map".to_string(),
            "WeakSet" => "Set".to_string(),
            _ => cname,
        };
        if cname == "Map" || cname == "Set" {
            let node = n.node_id();
            let ty = self.node_ty(node);
            let kty = match ty.inner() {
                Ty::Map(k, _) => (**k).clone(),
                Ty::Set(t) => (**t).clone(),
                _ => Ty::Void,
            };
            let kind = crate::build::lower::collection::key_kind(&kty);
            // An object key is counted like any other thing the map holds, so
            // it needs its operations; a number or a string needs none. A
            // boolean is kept as a number and carries its operations anyway,
            // which is how a walk that reads the keys as `unknown`s knows to
            // answer `true` and not `1`.
            let kops = if kind == 2 {
                self.runtime_array(&kty, "a map's keys", n.span)?;
                elem_ops_operand(&kty)
            } else if kty.is_bool() {
                elem_ops_operand(&kty)
            } else {
                Operand::Const(Const::Undef)
            };
            let vty = match ty.inner() {
                Ty::Map(_, v) => (**v).clone(),
                _ => Ty::Void,
            };
            let rv = self.rt_call(
                "ts_map_new",
                vec![Operand::Const(Const::Int(kind)), kops, elem_ops_operand(&vty)],
                ty.clone(),
                Repr::F64,
            );
            let Some(init) = n.arguments.first().and_then(|a| a.as_expression()) else {
                return Ok((rv, ty, Repr::F64));
            };
            let recv = self.into_temp(rv, ty.clone(), Repr::F64);
            self.collection_init(&recv, init, &ty, &kty, &vty, n.span)?;
            return Ok((RValue::Use(recv), ty, Repr::F64));
        }
        self.new_class_expr(cname, n)
    }

    /// `new C(...)` for a class the program declares.
    ///
    /// Split out so a class whose name a builtin also has can reach it before
    /// the arms above, which is the same rule `tc_new` follows: the two halves
    /// are written by hand and have to agree about which one a name means.
    pub(in crate::build) fn suppressed_error(&mut self, error: Operand, suppressed: Operand) -> R<RValue> {
        let class = "SuppressedError";
        if !self.a.synth_errors.iter().any(|name| name == class) {
            return err(self.file, self.span, "disposal requires the intrinsic SuppressedError class");
        }
        let ty = Ty::Class(class.into());
        let object = self.into_temp(
            RValue::New { class: class.into(), args: Vec::new(), on_stack: false, ctor: false },
            ty.clone(), Repr::F64,
        );
        let message = self.intern("An error was suppressed during disposal");
        let (message, mt, mr) = self.convert(
            RValue::Use(Operand::Const(Const::Str(message))), Ty::Str, Repr::F64,
            &Ty::Unknown, Repr::F64,
        );
        let message = self.materialise(message, mt, mr);
        let call = self.call_with(
            Callee::Static(format!("ts.{class}.ctor")),
            vec![object.clone(), error, suppressed, message, Operand::Const(Const::Int(3))],
            Ty::Void, Repr::Int,
        );
        self.emit(StmtKind::Eval(call));
        Ok(self.convert(RValue::Use(object), ty, Repr::F64, &Ty::Unknown, Repr::F64).0)
    }

    fn new_class_expr(
        &mut self,
        cname: String,
        n: &'a NewExpression<'a>,
    ) -> R<(RValue, Ty, Repr)> {
        let Some(info) = self.a.classes.get(&cname).cloned() else {
            return err(self.file, n.span, format!("`new {cname}` is not supported yet in the MIR builder"));
        };
        let ty = Ty::Class(cname.clone());
        // A class over a runtime value is that value, which exists before the
        // constructor runs and is filled in by its `super(...)`. With no
        // constructor anywhere in the chain there is no `super(...)` to write,
        // and the arguments are the value's own, as `new` of it takes them.
        if let Some(native) = crate::infer::Infer::native_of(self.a, &cname) {
            let implicit = info.ctor.is_none();
            let args = if implicit { Vec::new() } else { self.ctor_arguments(&info, n)? };
            let obj = self.into_temp(RValue::NativeNew { class: cname.clone() }, ty.clone(), Repr::F64);
            if implicit && native == Ty::Event {
                let mut init = vec![obj.clone()];
                init.extend(self.event_arguments("Event", &n.arguments, n.span)?);
                let rv = self.rt_call("ts_event_init", init, Ty::Void, Repr::Int);
                self.emit(StmtKind::Eval(rv));
            }
            if info.has_ctor {
                let mut cargs = vec![obj.clone()];
                cargs.extend(args);
                let call = self.call_with(
                    Callee::Static(format!("ts.{cname}.ctor")),
                    cargs,
                    Ty::Void,
                    Repr::Int,
                );
                self.emit(StmtKind::Eval(call));
            }
            return Ok((RValue::Use(obj), ty, Repr::F64));
        }
        // A top-level class extending a local/factory class closure carries
        // definition-time base constructor links in `g.constructor.<cname>`.
        // Route `new C(...)` through its constructor closure so `ts.<C>.construct`
        // populates `#constructor$<C>` and `bind_base_constructors` before
        // running `ts.<C>.ctor`.
        if self.a.class_closures.get(&cname).is_some_and(|local| local.global) {
            let sig = info.constructor_type();
            let (ctor_rv, ctor_ty, ctor_repr) = self.constructor_value(&cname, n.span)?;
            let ctor = self.materialise(ctor_rv, ctor_ty.clone(), ctor_repr);
            let impure = self.rest_impure(n.arguments.iter().map(|a| a.as_expression()));
            let ctor = self.snapshot(ctor, &ctor_ty, ctor_repr, impure);
            let reprs = vec![Repr::F64; sig.params.len()];
            let packed = self.lower_arguments(&n.arguments, n.span, &sig.params, &reprs, sig.rest)?;
            let mut args = packed.values;
            self.pad_closure_args(&mut args, &sig.params);
            let rv = self.closure_call_n(
                Callee::Closure(ctor),
                args,
                packed.count,
                sig.ret.clone(),
                Repr::F64,
            );
            return Ok((rv, sig.ret, Repr::F64));
        }
        let args = self.ctor_arguments(&info, n)?;
        // Where the object lives is `own::storage`'s to decide, once the whole
        // program is MIR; every `new` starts on the heap.
        let on_stack = false;
        if !info.has_ctor {
            return Ok((
                RValue::New { class: cname, args, on_stack, ctor: true },
                ty,
                Repr::F64,
            ));
        }
        // A constructor runs the program's own code, so it can throw, and a
        // `new` inside a `try` has to be caught by it. That needs the call to
        // be a terminator with an unwind edge, which it cannot be while it is
        // buried inside the allocation. The object is allocated zeroed, so a
        // pad reached part way through releases null fields.
        let obj = self.into_temp(
            RValue::New { class: cname.clone(), args: Vec::new(), on_stack, ctor: false },
            ty.clone(),
            Repr::F64,
        );
        let mut cargs = vec![obj.clone()];
        cargs.extend(args);
        let call = self.call_with(
            Callee::Static(format!("ts.{cname}.ctor")),
            cargs,
            Ty::Void,
            Repr::Int,
        );
        self.emit(StmtKind::Eval(call));
        Ok((RValue::Use(obj), ty, Repr::F64))
    }


    /// What `new Event(type, options)` hands the runtime, which is also what
    /// a program's class over `Event` hands it from `super(...)`: the name and
    /// the three flags, each a boolean however the options wrote it.
    pub(in crate::build) fn event_arguments(
        &mut self,
        cname: &str,
        arguments: &'a [Argument<'a>],
        span: Span,
    ) -> R<Vec<Operand>> {
        let Some(e) = arguments.first().and_then(|a| a.as_expression()) else {
            return err(self.file, span, format!("`new {cname}` needs the name it fires under"));
        };
        let (rv, ty, repr) = self.expr(e)?;
        let name = self.materialise(rv, ty, repr);
        let opts = arguments.get(1).and_then(|a| a.as_expression());
        let mut args = vec![name];
        for key in ["bubbles", "cancelable", "composed"] {
            let flag = self.bool_option(opts, key)?;
            args.push(flag);
        }
        Ok(args)
    }

    /// One option of an object written out at the call, as a boolean: absent
    /// and `undefined` are false, and anything else is what it evaluates to.
    fn bool_option(&mut self, opts: Option<&'a Expression<'a>>, key: &str) -> R<Operand> {
        let Some(Expression::ObjectExpression(o)) = opts.map(|e| e.without_parentheses()) else {
            return Ok(Operand::Const(Const::Bool(false)));
        };
        for p in &o.properties {
            let ObjectPropertyKind::ObjectProperty(p) = p else { continue };
            if p.key.static_name().as_deref() != Some(key) {
                continue;
            }
            if let Expression::BooleanLiteral(b) = &p.value {
                return Ok(Operand::Const(Const::Bool(b.value)));
            }
            let (rv, ty, repr) = self.expr(&p.value)?;
            let value = self.materialise(rv, ty.clone(), repr);
            return Ok(self.truthy(value, &ty));
        }
        Ok(Operand::Const(Const::Bool(false)))
    }

    /// What a constructor is handed, in the order it takes them.
    fn ctor_arguments(
        &mut self,
        info: &crate::infer::ClassInfo,
        n: &'a NewExpression<'a>,
    ) -> R<Vec<Operand>> {
        let params = info.ctor.clone().unwrap_or_default();
        let packed = self.lower_arguments(&n.arguments, n.span, &params, &info.ctor_repr, info.ctor_rest)?;
        let mut args = packed.values;
        // A caller that left optional arguments off still has to pass slots for
        // them, plus the count when the constructor takes argc, so defaults and
        // fixed parameters match the compiled signature.
        let fixed = params.len().saturating_sub(usize::from(info.ctor_rest));
        if info.ctor_takes_argc() || args.len() < fixed {
            self.pad_argument_slots(&mut args, &params, &info.ctor_repr);
        }
        if info.ctor_takes_argc() {
            args.push(packed.count);
        }
        Ok(args)
    }

    /// `new C(...)` built into storage that already exists.
    ///
    /// The slot is a parameter of this body, so nothing here owns it and
    /// nothing here releases it. It arrived zeroed from whoever made it, which
    /// is what lets a constructor that throws part way through leave a value
    /// its owner can still release.
    pub(in crate::build) fn new_class_into(
        &mut self,
        slot: LocalId,
        n: &'a NewExpression<'a>,
    ) -> R<()> {
        let ty = self.body.ty_of(slot).clone();
        let Ty::Class(cname) = ty else {
            return err(self.file, n.span, "a result slot has to be a class");
        };
        let Some(info) = self.a.classes.get(&cname).cloned() else {
            return err(self.file, n.span, format!("`new {cname}` is not supported yet in the MIR builder"));
        };
        let args = self.ctor_arguments(&info, n)?;
        let mut cargs = vec![Operand::Copy(Place::Local(slot))];
        cargs.extend(args);
        let call = self.call_with(
            Callee::Static(format!("ts.{cname}.ctor")),
            cargs,
            Ty::Void,
            Repr::Int,
        );
        self.emit(StmtKind::Eval(call));
        Ok(())
    }

    /// `new Array<T>(n)` and bare `Array<T>(n)`: one call, and the payload
    /// arrives zeroed because `ts_array_new` has to zero it anyway for the
    /// counted element types.
    pub(in crate::build) fn build_array_ctor(
        &mut self,
        args: &'a [Argument<'a>],
        ty: Ty,
        span: Span,
    ) -> R<(RValue, Ty, Repr)> {
        let Ty::Array(elem) = ty.inner().clone() else {
            return err(self.file, span, "`new Array` of this type is not supported yet in the MIR builder");
        };
        let elem_repr = self.elem_r(&elem);
        // No `runtime_array` check: nothing is being handed back from C
        // in a representation of C's choosing. What `ts_array_new` does
        // here is allocate `len` zeroed slots, and zero is the same eight
        // bytes whether the program holds its numbers as doubles or as
        // integers.
        let (size, _) = elem.layout(elem_repr, self.a.target);
        let len = match args.first().and_then(|a| a.as_expression()) {
            Some(e) => {
                let (lrv, lty, lrepr) = self.expr_as(e, &Ty::Num, Repr::F64)?;
                let o = self.materialise(lrv, lty, lrepr);
                self.to_int(o)
            }
            None => Operand::Const(Const::Int(0)),
        };
        let rv = self.rt_call(
            "ts_array_new",
            vec![Operand::Const(Const::Int(size as i64)), len, elem_ops_operand(&elem)],
            ty.clone(),
            Repr::F64,
        );
        Ok((rv, ty, Repr::F64))
    }

}

/// The sentence a `new` naming no class this compiler has answers with.
///
/// It used to read "this `new` form is not supported yet in the MIR builder",
/// which names a stage of this compiler rather than anything the program
/// wrote: `new Temporal.PlainDate` read as an internal failure rather than as
/// the missing class it is. The contract is that an unsupported construct is a
/// compile error naming it.
///
/// `unknown class` is the phrasing the rest of the builder already uses for
/// this, in `assign.rs`, `member.rs` and `lower/json.rs`, so a reader meets one
/// sentence for one condition rather than two.
fn unknown_new(callee: &Expression<'_>) -> String {
    match callee {
        Expression::Identifier(id) => format!("unknown class `{}`", id.name),
        Expression::StaticMemberExpression(m) => match &m.object {
            Expression::Identifier(o) => {
                format!("unknown class `{}.{}`", o.name, m.property.name)
            }
            _ => format!("unknown class `{}`", m.property.name),
        },
        _ => "this `new` names no class this compiler has".to_string(),
    }
}
