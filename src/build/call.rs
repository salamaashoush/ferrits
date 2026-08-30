//! Calls, and the dispatch that decides what one is.
//!
//! A member the API table describes lowers through [`Builder::table_method`]
//! here; one the table marks `Custom` falls through to [`super::lower`], where
//! the lowering is control flow rather than a call.

use super::*;

impl<'a> Builder<'a> {
    /// A call to a runtime helper. The table says whether it can throw, which
    /// decides whether it stays inside the block or ends it with an unwind
    /// edge, so a release placed on that edge actually runs.
    pub(in crate::build) fn rt_call(&mut self, name: &'static str, args: Vec<Operand>, ty: Ty, repr: Repr) -> RValue {
        self.used_rt.insert(name);
        let unwinds = crate::rt::find(name).is_some_and(|r| r.unwinds());
        if !unwinds {
            return RValue::Call { func: Callee::Runtime(name), args };
        }
        let next = self.fresh();
        let unwind = self.unwind_target();
        let dest = self.call_dest(&ty, repr);
        self.terminate(Term::Call {
            func: Callee::Runtime(name),
            args,
            dest: dest.clone(),
            ret: next,
            unwind,
        });
        self.start(next);
        self.call_result(dest)
    }

    /// Where a call that ends its block puts its result, which is nowhere when
    /// it returns nothing. A void local has no slot to load back out of.
    fn call_dest(&mut self, ty: &Ty, repr: Repr) -> Option<Place> {
        if matches!(ty, Ty::Void | Ty::Never) {
            return None;
        }
        Some(Place::Local(self.temp(ty.clone(), repr)))
    }

    fn call_result(&self, dest: Option<Place>) -> RValue {
        match dest {
            Some(p) => RValue::Use(Operand::Copy(p)),
            None => RValue::Use(Operand::Const(Const::Undef)),
        }
    }

    /// A call through a closure value, which like a direct call can throw.
    pub(in crate::build) fn indirect_call(&mut self, f: Callee, args: Vec<Operand>, ty: Ty, repr: Repr) -> RValue {
        match self.unwind_target() {
            None => RValue::Call { func: f, args },
            Some(unwind) => {
                let next = self.fresh();
                let dest = self.call_dest(&ty, repr);
                self.terminate(Term::Call {
                    func: f,
                    args,
                    dest: dest.clone(),
                    ret: next,
                    unwind: Some(unwind),
                });
                self.start(next);
                self.call_result(dest)
            }
        }
    }

    /// A call to a function the program declared. These can throw, so inside a
    /// `try` they end their block.
    pub(in crate::build) fn user_call(&mut self, ll: String, args: Vec<Operand>, ty: Ty, repr: Repr) -> RValue {
        self.call_with(Callee::Static(ll), args, ty, repr)
    }

    /// The vtable slot a method call on this class goes through, or `None`
    /// where the call is exact.
    ///
    /// A class with no subclass anywhere in the program is called directly
    /// however many `virtual`-looking methods it declares, which is what makes
    /// the common case free.
    fn virtual_slot(&self, class: &str, prop: &str) -> Option<u32> {
        let ci = self.a.classes.get(class)?;
        if !ci.polymorphic {
            return None;
        }
        let derived = self
            .a
            .class_order
            .iter()
            .any(|n| n != class && crate::infer::Infer::derives_from(self.a, n, class));
        if !derived {
            return None;
        }
        // Slot zero is the class's release, so declared methods start at one.
        ci.vslots.iter().position(|s| s == prop).map(|i| i as u32 + 1)
    }

    pub(in crate::build) fn call_with(&mut self, func: Callee, args: Vec<Operand>, ty: Ty, repr: Repr) -> RValue {
        match self.unwind_target() {
            None => RValue::Call { func, args },
            Some(unwind) => {
                let next = self.fresh();
                let dest = self.call_dest(&ty, repr);
                self.terminate(Term::Call {
                    func,
                    args,
                    dest: dest.clone(),
                    ret: next,
                    unwind: Some(unwind),
                });
                self.start(next);
                self.call_result(dest)
            }
        }
    }

    /// Lower each argument to the parameter type the callee declared.
    /// The operands a call passes. Everything past the fixed parameters is
    /// packed into the rest array, which is the same array JavaScript builds
    /// for a rest parameter.
    fn args_for(&mut self, c: &'a CallExpression<'a>, sig: &FnSig) -> R<Vec<Operand>> {
        let flat = self.flat_args(c)?;
        let fixed = if sig.rest { sig.params.len() - 1 } else { sig.params.len() };
        // An argument list is evaluated left to right, so a bare local read
        // early has to be taken before anything later can write to it.
        let impure_from = arg_impure_from(&flat, |e| self.pure_expr(e));
        let mut out = Vec::new();
        for (i, src) in flat.iter().enumerate().take(fixed) {
            let want = sig.params[i].clone();
            let wr = sig.param_repr.get(i).copied().unwrap_or(Repr::F64);
            out.push(self.arg_value(src, &want, wr, i + 1 < impure_from)?);
        }
        if !sig.rest {
            return Ok(out);
        }
        let Some(Ty::Array(elem)) = sig.params.last().cloned() else {
            return err(self.file, c.span, "a rest parameter should be an array");
        };
        let elem = (*elem).clone();
        let elem_repr = self.elem_r(&elem);
        let mut items = Vec::new();
        for (i, src) in flat.iter().enumerate().skip(fixed) {
            items.push(self.arg_value(src, &elem, elem_repr, i + 1 < impure_from)?);
        }
        let arr_ty = Ty::Array(Box::new(elem.clone()));
        let arr = self.into_temp(
            RValue::Array { elem, elem_repr, items },
            arr_ty,
            Repr::F64,
        );
        out.push(arr);
        Ok(out)
    }

    /// The arguments a call passes, with a tuple spread written out. The tuple
    /// is evaluated once and each element read from it, which is what keeps a
    /// spread the same fixed-arity call as writing the arguments out.
    fn flat_args(&mut self, c: &'a CallExpression<'a>) -> R<Vec<ArgSrc<'a>>> {
        let mut out = Vec::new();
        for arg in &c.arguments {
            match arg {
                Argument::SpreadElement(sp) => {
                    let (rv, t, r) = self.expr(&sp.argument)?;
                    let o = self.materialise(rv, t.clone(), r);
                    let Ty::Tuple(parts) = t.inner().clone() else {
                        return err(self.file, sp.span, format!("a spread of `{t}` is not supported yet in the MIR builder"));
                    };
                    let Some(&shape) = self.a.tuple_shape.get(&parts) else {
                        return err(self.file, sp.span, "this tuple type has no layout");
                    };
                    let Some(base) = o.local() else {
                        return err(self.file, sp.span, "this spread is not supported yet in the MIR builder");
                    };
                    for (i, p) in parts.iter().enumerate() {
                        out.push(ArgSrc::Field(base, i as u32, shape, p.clone()));
                    }
                }
                other => match other.as_expression() {
                    Some(e) => out.push(ArgSrc::Expr(e)),
                    None => {
                        return err(self.file, c.span, "this argument form is not supported yet in the MIR builder")
                    }
                },
            }
        }
        Ok(out)
    }

    fn arg_value(&mut self, src: &ArgSrc<'a>, want: &Ty, wr: Repr, later: bool) -> R<Operand> {
        match src {
            ArgSrc::Expr(e) => {
                let (rv, t, r) = self.expr_as(e, want, wr)?;
                let o = self.materialise(rv, t.clone(), r);
                Ok(self.snapshot(o, &t, r, later))
            }
            // A spread reads out of a tuple already built, so nothing later
            // in the list can move it.
            ArgSrc::Field(base, index, shape, ty) => {
                let load = RValue::Load(Place::Field {
                    base: *base,
                    index: *index,
                    owner: FieldOwner::Tuple(*shape),
                });
                let (rv, t, r) = self.convert(load, ty.clone(), Repr::F64, want, wr);
                Ok(self.materialise(rv, t, r))
            }
        }
    }

    pub(in crate::build) fn args_as(
        &mut self,
        c: &'a CallExpression<'a>,
        params: &[Ty],
        reprs: &[Repr],
    ) -> R<Vec<Operand>> {
        let mut out = Vec::new();
        for (i, arg) in c.arguments.iter().enumerate() {
            let Some(e) = arg.as_expression() else {
                return err(self.file, c.span, "spread arguments are not supported yet in the MIR builder");
            };
            let want = params.get(i).cloned().unwrap_or(Ty::Void);
            let wr = reprs.get(i).copied().unwrap_or(Repr::F64);
            let (rv, t, r) = self.expr_as(e, &want, wr)?;
            let o = self.materialise(rv, t.clone(), r);
            let later = self.rest_impure(c.arguments[i + 1..].iter().map(|a| a.as_expression()));
            let o = self.snapshot(o, &t, r, later);
            out.push(o);
        }
        Ok(out)
    }

    /// `args_as` for arguments that are compared against, or written into, an
    /// array's payload.
    pub(in crate::build) fn elem_args(
        &mut self,
        c: &'a CallExpression<'a>,
        elem: &Ty,
        elem_repr: Repr,
    ) -> R<Vec<Operand>> {
        let mut out = Vec::new();
        for arg in &c.arguments {
            let Some(e) = arg.as_expression() else {
                return err(self.file, c.span, "spread arguments are not supported yet in the MIR builder");
            };
            let (rv, t, r) = self.elem_as(e, elem, elem_repr)?;
            out.push(self.materialise(rv, t, r));
        }
        Ok(out)
    }

    pub(in crate::build) fn call(&mut self, c: &'a CallExpression<'a>) -> R<(RValue, Ty, Repr)> {
        let node = c.node_id();
        let ty = self.node_ty(node);
        let repr = self.node_repr(node);

        if let Expression::StaticMemberExpression(m) = &c.callee {
            let prop = m.property.name.as_str().to_string();
            if matches!(&m.object, Expression::Super(_)) {
                // Calling through `super` names the implementation directly, so
                // it never goes through the vtable.
                let Some(cls) = self.body.self_class.clone() else {
                    return err(self.file, m.span, "`super` outside a class");
                };
                let Some(base) = self.a.classes.get(&cls).and_then(|i| i.base.clone()) else {
                    return err(self.file, m.span, format!("`{cls}` has no base class"));
                };
                let Some(sig) = self.a.classes[&base].methods.get(&prop).cloned() else {
                    return err(self.file, m.span, format!("`{base}` has no method `{prop}`"));
                };
                let Some(this) = self.this_local else {
                    return err(self.file, m.span, "`super` outside a method");
                };
                let mut args = vec![Operand::Copy(Place::Local(this))];
                args.extend(self.args_for(c, &sig)?);
                let rv = self.user_call(sig.ll_name.clone(), args, ty.clone(), repr);
                return Ok((rv, ty, repr));
            }
            // `util.types.isDate(x)`. Every one of these is decided by the
            // checker, so the call is a constant here and there is nothing left
            // of it at run time.
            if let Expression::StaticMemberExpression(outer) = &m.object {
                if let Some(Dep::Builtin(base)) = self.module_of(&outer.object) {
                    let nested = format!("{base}.{}", outer.property.name);
                    if crate::api::has_surface(&nested) {
                        if crate::api::find(&nested, &prop).is_none() {
                            return err(self.file, m.span, format!("`{nested}.{prop}` is not supported"));
                        }
                        let at = match c.arguments.first().and_then(|a| a.as_expression()) {
                            Some(e) => {
                                let (rv, t, r) = self.expr(e)?;
                                let _ = self.materialise(rv, t.clone(), r);
                                t
                            }
                            None => Ty::Undef,
                        };
                        let answer = Self::util_type_is(&prop, &at);
                        return Ok((
                            RValue::Use(Operand::Const(Const::Bool(answer))),
                            Ty::Bool,
                            Repr::Int,
                        ));
                    }
                }
            }
            if let Some(module) = self.module_of(&m.object) {
                return self.module_call(module, &prop, c, ty.clone(), repr);
            }
            if let Some(cls) = self.class_value(&m.object) {
                let Some(sig) = self.a.static_method(&cls, &prop) else {
                    return err(self.file, m.span, format!("`{cls}` has no static `{prop}`"));
                };
                return self.call_free(&sig, c, ty.clone(), repr);
            }
            if let Expression::Identifier(obj) = &m.object {
                if self.sym_of_ref(obj).is_none() {
                    match obj.name.as_str() {
                        // Every `console` member, reached the same way whether
                        // it came from the global or from `node:console`.
                        "console" if crate::api::find("console", &prop).is_some() => {
                            return self.console_member(&prop, c, m.span);
                        }
                        // `now` is the clock read straight, and every
                        // other `Date` static is whatever the table says.
                        "Date" if prop == "now" => {
                            let rv = self.rt_call("ts_now_ms", vec![], Ty::Num, Repr::Int);
                            return Ok((rv, Ty::Num, Repr::Int));
                        }
                        "Date" => {
                            let Some(entry) = crate::api::find("Date", &prop) else {
                                return err(self.file, m.span, format!("`Date.{prop}` is not a member of `Date`"));
                            };
                            let crate::api::Lower::Rt(helper, spec) = entry.lower else {
                                return err(self.file, m.span, format!("`Date.{prop}` is declared but not implemented yet"));
                            };
                            let Some(rt) = crate::rt::find(helper) else {
                                return err(self.file, m.span, format!("the runtime has no `{helper}`"));
                            };
                            let sig = entry.sig(&Ty::Void);
                            let given = c.arguments.len();
                            let supplied = self.args_as(
                                c,
                                &sig.params,
                                &vec![Repr::F64; sig.params.len()],
                            )?;
                            let what = format!("Date.{prop}");
                            let args = self.table_args(
                                spec, &supplied, given, None, None, c.span, &what,
                            )?;
                            let ret = sig.ret.clone();
                            let rv = self.rt_call(rt.name, args, ret.clone(), Repr::F64);
                            return Ok((rv, ret, Repr::F64));
                        }
                        // The two ways to ask a URL without a `try`. Both take
                        // the same pair of arguments the constructor does, and
                        // `parse` answers the program's own null rather than
                        // throwing.
                        "URL" if prop == "canParse" || prop == "parse" => {
                            let mut args = Vec::new();
                            for i in 0..2 {
                                args.push(
                                    match c.arguments.get(i).and_then(|a| a.as_expression()) {
                                        Some(e) => {
                                            let (rv, at, ar) = self.expr(e)?;
                                            self.materialise(rv, at, ar)
                                        }
                                        None => Operand::Const(Const::Undef),
                                    },
                                );
                            }
                            let helper = if prop == "canParse" {
                                "ts_url_can_parse"
                            } else {
                                "ts_url_parse"
                            };
                            let rv = self.rt_call(helper, args, ty.clone(), repr);
                            return Ok((rv, ty, repr));
                        }
                        // The layout is the compiler's, so what this lowers
                        // to is a flat sequence of appends: no enumeration, no
                        // document built first, and no dispatch per value.
                        "JSON" if prop == "stringify" => return self.json_stringify(c, m.span),
                        // Both read the table for arity and lowering, so a
                        // member joins by being declared rather than by
                        // growing a case here.
                        "Math" | "String" => {
                            return self.static_table_call(c, obj.name.as_str(), &prop, ty, repr)
                        }
                        "Number" => return self.number_static(c, &prop, ty, repr),
                        "Array" if prop == "from" => {
                            let Some(e) = c.arguments.first().and_then(|a| a.as_expression())
                            else {
                                return err(self.file, m.span, "`Array.from` takes one argument");
                            };
                            let (rv, at, ar) = self.expr(e)?;
                            let o = self.materialise(rv, at.clone(), ar);
                            let rv = match at.inner() {
                                Ty::Str => self.rt_call("ts_str_chars", vec![o], ty.clone(), repr),
                                Ty::Array(_) => RValue::Use(o),
                                Ty::Iter(el) => {
                                    self.runtime_array(el, "Array.from", m.span)?;
                                    self.rt_call("ts_iter_rest", vec![o], ty.clone(), repr)
                                }
                                other => {
                                    return err(self.file, 
                                        m.span,
                                        format!("`Array.from` over {other} is not supported yet in the MIR builder"),
                                    )
                                }
                            };
                            return Ok((rv, ty, repr));
                        }
                        "Object" => return self.object_static(c, &prop, ty, repr),
                        "Promise" => {
                            let rv = match prop.as_str() {
                                "all" => {
                                    let Some(e) =
                                        c.arguments.first().and_then(|a| a.as_expression())
                                    else {
                                        return err(self.file, m.span, "`Promise.all` takes an array");
                                    };
                                    let (arv, at, ar) = self.expr(e)?;
                                    let arr = self.materialise(arv, at, ar);
                                    if let Ty::Promise(inner) = ty.inner() {
                                        if let Ty::Array(el) = inner.inner() {
                                            self.runtime_array(el, "Promise.all", m.span)?;
                                        }
                                    }
                                    self.rt_call("ts_promise_all", vec![arr], ty.clone(), repr)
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
                                            m.span,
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
                                        vec![Operand::Const(Const::ElemOps(inner.clone()))],
                                        pty.clone(),
                                        Repr::F64,
                                    );
                                    let p = self.materialise(prv, pty.clone(), Repr::F64);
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
                                    }
                                }
                                "any" => {
                                    let Some(e) =
                                        c.arguments.first().and_then(|a| a.as_expression())
                                    else {
                                        return err(
                                            self.file,
                                            m.span,
                                            "`Promise.any` takes an array",
                                        );
                                    };
                                    return self.promise_any(e, &ty, repr, m.span);
                                }
                                "allSettled" => {
                                    let Some(e) =
                                        c.arguments.first().and_then(|a| a.as_expression())
                                    else {
                                        return err(
                                            self.file,
                                            m.span,
                                            "`Promise.allSettled` takes an array",
                                        );
                                    };
                                    return self.all_settled(e, &ty, repr, m.span);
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
                                            let o = self.materialise(rv, t.clone(), r);
                                            self.resolved_promise(o, t, r, ty.clone(), repr)
                                        }
                                        None => self.rt_call(
                                            "ts_promise_resolved",
                                            vec![
                                                Operand::Const(Const::Int(0)),
                                                Operand::Const(Const::ElemOps(held)),
                                            ],
                                            ty.clone(),
                                            repr,
                                        ),
                                    }
                                }
                                "reject" => {
                                    let Some(e) =
                                        c.arguments.first().and_then(|a| a.as_expression())
                                    else {
                                        return err(self.file, m.span, "`Promise.reject` takes a value");
                                    };
                                    let (rv, t, r) = self.expr(e)?;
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
                                        return err(self.file, m.span, "`Promise.race` takes an array");
                                    };
                                    let (arv, at, ar) = self.expr(e)?;
                                    let arr = self.materialise(arv, at, ar);
                                    let held = match ty.inner() {
                                        Ty::Promise(t) => (**t).clone(),
                                        _ => Ty::Void,
                                    };
                                    self.rt_call(
                                        "ts_promise_race",
                                        vec![arr, Operand::Const(Const::ElemOps(held))],
                                        ty.clone(),
                                        repr,
                                    )
                                }
                                other => {
                                    return err(self.file, 
                                        m.span,
                                        format!("`Promise.{other}` is not supported yet in the MIR builder"),
                                    )
                                }
                            };
                            return Ok((rv, ty, repr));
                        }
                        other => {
                            return err(self.file, 
                                m.span,
                                format!("`{other}.{prop}` is not supported yet in the MIR builder"),
                            )
                        }
                    }
                }
            }
            return self.method_call(c, m, ty, repr);
        }

        if matches!(&c.callee, Expression::Super(_)) {
            return self.super_ctor(c);
        }

        if let Expression::Identifier(id) = &c.callee {
            let sym = self.sym_of_ref(id);
            if sym.is_none() && id.name.as_str() == "taskGroup" {
                return self.task_group(c, ty, repr);
            }
            if sym.is_none() {
                if let Some(v) = self.global_fn(id.name.as_str(), c, ty.clone(), repr)? {
                    return Ok(v);
                }
            }
            if let Some((module, member)) = sym.and_then(|s| self.a.imports.get(&s)).cloned() {
                if let Some(m) = crate::api::normalise(&module) {
                    return self.module_call(Dep::Builtin(m), &member, c, ty.clone(), repr);
                }
            }
            // A local of function type shadows a declaration of the same name,
            // and is called through its closure rather than directly.
            let shadowed = sym.is_some_and(|s| self.vars.contains_key(&s));
            if shadowed {
                let l = self.vars[&sym.unwrap()];
                if matches!(self.body.ty_of(l).inner(), Ty::Fn(_)) {
                    let Ty::Fn(f) = self.body.ty_of(l).inner().clone() else { unreachable!() };
                    let args =
                        self.args_as(c, &f.params, &vec![Repr::F64; f.params.len()])?;
                    // A captured local lives in a cell, and the closure is
                    // what the cell holds rather than the cell itself.
                    // Calling the cell read its one word as the code pointer
                    // and jumped into the environment.
                    let place = if self.body.locals[l as usize].boxed {
                        Place::Cell(l)
                    } else {
                        Place::Local(l)
                    };
                    let callee = Callee::Closure(Operand::Copy(place));
                    let rv = self.indirect_call(callee, args, f.ret.clone(), Repr::F64);
                    return Ok((rv, f.ret.clone(), Repr::F64));
                }
            }
            if !shadowed {
                if let Some(sig) = self.fn_sig(id.name.as_str()).cloned() {
                    return self.call_free(&sig, c, ty.clone(), repr);
                }
            }
        }
        err(self.file, c.span, "this call form is not supported yet in the MIR builder")
    }

    /// `console.log(a, b)` becomes a begin, one call per argument typed by what
    /// it is, and an end. The runtime owns the separator and the newline.
    /// `super(...)` runs the base constructor on the object being built. It is
    /// not a call through a vtable: the class is known at the call site.
    fn super_ctor(&mut self, c: &'a CallExpression<'a>) -> R<(RValue, Ty, Repr)> {
        let Some(cls) = self.body.self_class.clone() else {
            return err(self.file, c.span, "`super()` outside a constructor");
        };
        let Some(base) = self.a.classes.get(&cls).and_then(|i| i.base.clone()) else {
            return err(self.file, c.span, format!("`{cls}` has no base class"));
        };
        let Some(this) = self.this_local else {
            return err(self.file, c.span, "`super()` outside a constructor");
        };
        let info = self.a.classes[&base].clone();
        let params = info.ctor.clone().unwrap_or_default();
        let mut args = vec![Operand::Copy(Place::Local(this))];
        args.extend(self.args_as(c, &params, &info.ctor_repr)?);
        if params.len() > info.ctor_min {
            let given = c.arguments.len();
            for (t, r) in params.iter().zip(&info.ctor_repr).skip(given) {
                args.push(zero_of(t, *r));
            }
            args.push(Operand::Const(Const::Int(given as i64)));
        }
        let rv = self.user_call(format!("ts.{base}.ctor"), args, Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(rv));
        Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::Int))
    }


    /// The conversion functions that are not attached to anything: String(x),
    /// Number(s), parseInt and friends.
    fn global_fn(
        &mut self,
        name: &str,
        c: &'a CallExpression<'a>,
        ty: Ty,
        repr: Repr,
    ) -> R<Option<(RValue, Ty, Repr)>> {
        let Some(entry) = crate::api::find("", name) else { return Ok(None) };
        if matches!(entry.lower, crate::api::Lower::Todo) {
            return err(
                self.file,
                c.span,
                format!("`{name}` is declared but not implemented yet"),
            );
        }
        let sig = entry.sig(&Ty::Void);
        // A global whose lowering is a runtime call needs nothing from here.
        // The signature says what to coerce the arguments to and the lowering
        // says how they line up, which is how the module half has always
        // worked; without this every free function had to be a case below,
        // and the four that are, are the four whose lowering is control flow
        // rather than a call.
        if let crate::api::Lower::Rt(helper, spec) = entry.lower {
            let Some(rt) = crate::rt::find(helper) else {
                return err(self.file, c.span, format!("the runtime has no `{helper}`"));
            };
            let given = c.arguments.len();
            let supplied =
                self.args_as(c, &sig.params, &vec![Repr::F64; sig.params.len()])?;
            let args =
                self.table_args(spec, &supplied, given, None, None, c.span, name)?;
            let ret = sig.ret.clone();
            let rv = self.rt_call(rt.name, args, ret.clone(), Repr::F64);
            return Ok(Some((rv, ret, Repr::F64)));
        }
        // A local binding of the same name wins, and the caller already ruled
        // that out before reaching here.
        match name {
            "String" => {
                let Some(e) = c.arguments.first().and_then(|a| a.as_expression()) else {
                    return err(self.file, c.span, "`String` takes one argument");
                };
                let (rv, t, r) = self.expr(e)?;
                let o = self.materialise(rv, t.clone(), r);
                let out = self.to_string_op(o, &t, r, e.span())?;
                Ok(Some((RValue::Use(out), Ty::Str, Repr::F64)))
            }
            "Number" => {
                let args = self.args_as(c, &sig.params, &[Repr::F64])?;
                let rv = self.rt_call("ts_str_to_num", args, ty.clone(), repr);
                Ok(Some((rv, ty, repr)))
            }
            "parseFloat" => {
                let args = self.args_as(c, &sig.params, &[Repr::F64])?;
                let rv = self.rt_call("ts_parse_float", args, ty.clone(), repr);
                Ok(Some((rv, ty, repr)))
            }
            "parseInt" => {
                let args = self.args_as(c, &sig.params, &[Repr::F64, Repr::F64])?;
                // An omitted radix means "work it out", which the runtime
                // spells as zero: a leading 0x is then hexadecimal. Passing ten
                // instead would read "0x1f" as nothing at all.
                let radix = args
                    .get(1)
                    .cloned()
                    .unwrap_or(Operand::Const(Const::F64(0f64.to_bits())));
                let rv = self.rt_call(
                    "ts_parse_int",
                    vec![args[0].clone(), radix],
                    ty.clone(),
                    repr,
                );
                Ok(Some((rv, ty, repr)))
            }
            "setTimeout" | "queueMicrotask" => {
                let Some(e) = c.arguments.first().and_then(|a| a.as_expression()) else {
                    return err(self.file, c.span, format!("`{name}` needs a callback"));
                };
                let (crv, ct, cr) = self.expr(e)?;
                let cb = self.materialise(crv, ct, cr);
                let ms = match c.arguments.get(1).and_then(|a| a.as_expression()) {
                    Some(e) => {
                        let (rv, t, r) = self.expr_as(e, &Ty::Num, Repr::F64)?;
                        self.materialise(rv, t, r)
                    }
                    None => Operand::Const(Const::F64(0f64.to_bits())),
                };
                let rv = self.rt_call("ts_set_timeout", vec![cb, ms], Ty::Void, Repr::Int);
                self.emit(StmtKind::Eval(rv));
                Ok(Some((
                    RValue::Use(Operand::Const(Const::Undef)),
                    Ty::Void,
                    Repr::Int,
                )))
            }
            "isNaN" | "isFinite" => {
                let args = self.args_as(c, &sig.params, &[Repr::F64])?;
                let v = args[0].clone();
                if name == "isNaN" {
                    return Ok(Some((
                        RValue::Binary(BinOp::Ne, v.clone(), v),
                        Ty::Bool,
                        Repr::Int,
                    )));
                }
                let abs = self.into_temp(
                    RValue::Call {
                        func: Callee::Intrinsic("llvm.fabs.f64".into(), "double"),
                        args: vec![v],
                    },
                    Ty::Num,
                    Repr::F64,
                );
                let inf = Operand::Const(Const::F64(f64::INFINITY.to_bits()));
                Ok(Some((RValue::Binary(BinOp::Lt, abs, inf), Ty::Bool, Repr::Int)))
            }
            _ => Ok(None),
        }
    }

    /// A call into one of the `node:` modules. The table in `modules.rs` says
    /// which helper it becomes and how the arguments line up, so nothing about
    /// the shape of a built-in is written down twice.
    pub(in crate::build) fn tagged(&mut self, t: &'a TaggedTemplateExpression<'a>) -> R<(RValue, Ty, Repr)> {
        let Expression::Identifier(id) = &t.tag else {
            return err(self.file, t.span, "a template tag has to be a named function");
        };
        let Some(sig) = self.fn_sig(id.name.as_str()).cloned() else {
            return err(self.file, t.span, format!("`{}` is not a function", id.name));
        };
        let mut items = Vec::new();
        for q in &t.quasi.quasis {
            let text = match &q.value.cooked {
                Some(c) => c.as_str().to_string(),
                None => {
                    return err(self.file, t.span, "this template has an escape with no cooked form")
                }
            };
            let i = self.intern(&text);
            items.push(Operand::Const(Const::Str(i)));
        }
        let arr_ty = Ty::Array(Box::new(Ty::Str));
        let strings = self.into_temp(
            RValue::Array { elem: Ty::Str, elem_repr: Repr::F64, items },
            arr_ty,
            Repr::F64,
        );
        let mut args = vec![strings];

        let fixed = if sig.rest { sig.params.len() - 1 } else { sig.params.len() };
        let rest_elem = match sig.params.last() {
            Some(Ty::Array(e)) if sig.rest => Some((**e).clone()),
            _ => None,
        };
        let mut packed = Vec::new();
        for (i, e) in t.quasi.expressions.iter().enumerate() {
            let slot = i + 1;
            if slot < fixed {
                let want = sig.params[slot].clone();
                let wr = sig.param_repr.get(slot).copied().unwrap_or(Repr::F64);
                let (rv, ty, r) = self.expr_as(e, &want, wr)?;
                args.push(self.materialise(rv, ty, r));
            } else {
                let Some(want) = rest_elem.clone() else {
                    return err(self.file, t.span, "this template has more values than the tag takes");
                };
                let er = self.elem_r(&want);
                let (rv, ty, r) = self.elem_as(e, &want, er)?;
                packed.push(self.materialise(rv, ty, r));
            }
        }
        if let Some(elem) = rest_elem {
            let elem_repr = self.elem_r(&elem);
            let arr_ty = Ty::Array(Box::new(elem.clone()));
            let rest = self.into_temp(
                RValue::Array { elem, elem_repr, items: packed },
                arr_ty,
                Repr::F64,
            );
            args.push(rest);
        }
        let node = t.node_id();
        let ty = self.node_ty(node);
        let repr = self.node_repr(node);
        let rv = self.user_call(sig.ll_name.clone(), args, ty.clone(), repr);
        Ok((rv, ty, repr))
    }

    /// A call to a top-level function: arguments coerced to the
    /// representation it was compiled with, and the count appended when it has
    /// defaults for the callee to fill in.
    fn call_free(
        &mut self,
        sig: &FnSig,
        c: &'a CallExpression<'a>,
        ty: Ty,
        repr: Repr,
    ) -> R<(RValue, Ty, Repr)> {
        let mut args = self.args_for(c, sig)?;
        if !sig.rest && sig.params.len() > sig.min_args {
            let given = c.arguments.len();
            for (t, r) in sig.params.iter().zip(&sig.param_repr).skip(given) {
                args.push(zero_of(t, *r));
            }
            args.push(Operand::Const(Const::Int(given as i64)));
        }
        // An async generator is the exception: what the call answers with is
        // the state machine, not a promise of the body's return type, and the
        // analysis already recorded that.
        let ret = if sig.is_async && !sig.is_generator {
            Ty::Promise(Box::new(sig.ret.clone()))
        } else {
            ty
        };
        let rv = self.user_call(sig.ll_name.clone(), args, ret.clone(), repr);
        Ok((rv, ret, repr))
    }

    /// A named function used as a value. A closure's ABI takes an environment
    /// pointer and passes every number as a double, which a function with
    /// integer parameters does not, so it is reached through a thunk rather
    /// than directly.
    pub(in crate::build) fn fn_as_value(&mut self, key: &str, sig: &FnSig) -> (RValue, Ty, Repr) {
        self.fn_thunks.insert(key.to_string());
        let ty = Ty::Fn(Box::new(crate::ty::FnTy {
            params: sig.params.clone(),
            ret: sig.ret.clone(),
        }));
        (
            RValue::Closure { func: format!("ts.{key}.thunk"), env: Vec::new(), env_shape: 0 },
            ty,
            Repr::F64,
        )
    }

    fn module_call(
        &mut self,
        dep: Dep,
        member: &str,
        c: &'a CallExpression<'a>,
        ty: Ty,
        repr: Repr,
    ) -> R<(RValue, Ty, Repr)> {
        let module = match dep {
            Dep::Builtin(m) => m,
            // A namespace import of a source file is resolved at compile time,
            // so `m.parse(s)` is the same direct call `parse(s)` would be.
            Dep::File(f) => {
                let e = self.a.exports[f as usize].get(member).cloned().unwrap_or_default();
                let Some(k) = e.func else {
                    return err(
                        self.file,
                        c.span,
                        format!("`{member}` is not a function exported by that module"),
                    );
                };
                let sig = self.a.fns[&k].clone();
                return self.call_free(&sig, c, ty, repr);
            }
        };
        let Some(m) = crate::api::find(module, member) else {
            return err(self.file, 
                c.span,
                format!("`{module}.{member}` is not supported yet in the MIR builder"),
            );
        };
        // `node:console` is the same object as the global, so an import of it
        // runs the same code rather than a second dispatch beside it.
        if module == "console" {
            return self.console_member(member, c, c.span);
        }
        // `util.format` and `util.inspect` want the arguments unevaluated: the
        // format string is read at compile time and the walk over a value is
        // emitted from its type, so neither can take them already materialised.
        if module == "util" && matches!(member, "format" | "inspect") {
            return self.util_text(member, c);
        }
        let sig = m.sig(&Ty::Void);
        let ret = sig.ret.clone();
        // A runtime helper hands every number back as a double.
        let ret_repr = Repr::F64;
        let given = c.arguments.len();
        let supplied = self.args_as(c, &sig.params, &vec![Repr::F64; sig.params.len()])?;

        match m.lower {
            crate::api::Lower::Rt(name, spec) => {
                let Some(rt) = crate::rt::find(name) else {
                    return err(self.file, c.span, format!("the runtime has no `{name}`"));
                };
                let what = format!("{module}.{member}");
                let args =
                    self.table_args(spec, &supplied, given, None, None, c.span, &what)?;
                let rv = self.rt_call(rt.name, args, ret.clone(), ret_repr);
                Ok((rv, ret, ret_repr))
            }
            crate::api::Lower::Value(name) => {
                let Some(rt) = crate::rt::find(name) else {
                    return err(self.file, c.span, format!("the runtime has no `{name}`"));
                };
                let rv = self.rt_call(rt.name, vec![], ret.clone(), ret_repr);
                Ok((rv, ret, ret_repr))
            }
            crate::api::Lower::Custom => {
                self.module_custom(module, member, supplied, ret, ret_repr, c.span)
            }
            crate::api::Lower::Intrinsic(name) => {
                let args = self.args_as(c, &sig.params, &vec![Repr::F64; sig.params.len()])?;
                let call = RValue::Call {
                    func: Callee::Intrinsic(format!("llvm.{name}.f64"), "double"),
                    args,
                };
                Ok(self.convert(call, Ty::Num, Repr::F64, &ret, ret_repr))
            }
            crate::api::Lower::Todo => err(
                self.file,
                c.span,
                format!("`{module}.{member}` is declared but not implemented yet"),
            ),
        }
    }

    /// The arguments a table entry hands its helper.
    ///
    /// Shared by the module half and the method half, which differ only in
    /// whether there is a receiver: `Recv` and the two length forms are what a
    /// method needs and a module function never asks for.
    pub(in crate::build) fn table_args(
        &mut self,
        spec: &[crate::api::Arg],
        supplied: &[Operand],
        given: usize,
        recv: Option<&Operand>,
        recv_ty: Option<&Ty>,
        span: Span,
        what: &str,
    ) -> R<Vec<Operand>> {
        let mut out = Vec::new();
        for a in spec {
            out.push(match a {
                crate::api::Arg::At(i) => match supplied.get(*i) {
                    Some(o) => o.clone(),
                    None => {
                        return err(self.file, span, format!("`{what}` needs {} arguments", i + 1))
                    }
                },
                crate::api::Arg::AtOr(i, lit) => match supplied.get(*i) {
                    Some(o) => o.clone(),
                    None => Operand::Const(self.lit(*lit)),
                },
                crate::api::Arg::Const(lit) => Operand::Const(self.lit(*lit)),
                crate::api::Arg::Given => Operand::Const(Const::Int(given as i64)),
                // A variadic helper takes the lot as an array, which is the
                // one thing every one of them wants and none of them should
                // spell out at its call site.
                crate::api::Arg::RestFrom(i) => {
                    let items: Vec<Operand> = supplied.iter().skip(*i).cloned().collect();
                    self.into_temp(
                        RValue::Array { elem: Ty::Num, elem_repr: Repr::F64, items },
                        Ty::Array(Box::new(Ty::Num)),
                        Repr::F64,
                    )
                }
                crate::api::Arg::Have(i) => Operand::Const(Const::Bool(*i < given)),
                crate::api::Arg::Recv => {
                    let Some(o) = recv else {
                        return err(self.file, span, format!("`{what}` has no receiver"));
                    };
                    // A pointer receiver arrives as one. A `number` may be held
                    // as an integer, and every helper takes it as a double, so
                    // the widening happens here rather than in each entry.
                    match recv_ty {
                        Some(Ty::Num) => {
                            let r = self.operand_repr(o);
                            self.coerce(o.clone(), Ty::Num, r, Repr::F64)
                        }
                        _ => o.clone(),
                    }
                }
                crate::api::Arg::RecvLen | crate::api::Arg::AtOrLen(_) => {
                    if let crate::api::Arg::AtOrLen(i) = a {
                        if let Some(o) = supplied.get(*i) {
                            out.push(o.clone());
                            continue;
                        }
                    }
                    let Some(o) = recv else {
                        return err(self.file, span, format!("`{what}` has no receiver"));
                    };
                    self.into_temp(RValue::Len(o.clone()), Ty::Num, Repr::Int)
                }
            });
        }
        Ok(out)
    }

    /// A method the table declares, lowered the way a module member is.
    fn table_method(
        &mut self,
        m: &'static crate::api::Member,
        recv: Operand,
        recv_ty: &Ty,
        c: &'a CallExpression<'a>,
        ty: Ty,
        repr: Repr,
        span: Span,
    ) -> R<(RValue, Ty, Repr)> {
        let sig = m.sig(recv_ty);
        let given = c.arguments.len();
        let supplied = self.args_as(c, &sig.params, &vec![Repr::F64; sig.params.len()])?;
        let what = format!("{}.{}", m.surface, m.name);
        match m.lower {
            crate::api::Lower::Rt(name, spec) => {
                let Some(rt) = crate::rt::find(name) else {
                    return err(self.file, span, format!("the runtime has no `{name}`"));
                };
                let args = self.table_args(
                    spec,
                    &supplied,
                    given,
                    Some(&recv),
                    Some(recv_ty),
                    span,
                    &what,
                )?;
                // The declared return type in `rt.rs` is the one source for how
                // the answer is held, so a helper answering an integer is not
                // widened and narrowed again on the way out.
                let out_repr = if rt.ret == "i64" { Repr::Int } else { Repr::F64 };
                let out = sig.ret.clone();
                let rv = self.rt_call(rt.name, args, out.clone(), out_repr);
                Ok(self.convert(rv, out, out_repr, &ty, repr))
            }
            crate::api::Lower::Intrinsic(name) => {
                let args = self.args_as(c, &sig.params, &vec![Repr::F64; sig.params.len()])?;
                let call = RValue::Call {
                    func: Callee::Intrinsic(format!("llvm.{name}.f64"), "double"),
                    args,
                };
                let out = sig.ret.clone();
                Ok(self.convert(call, out, Repr::F64, &ty, repr))
            }
            crate::api::Lower::Todo => err(
                self.file,
                span,
                format!("`{what}` is declared but not implemented yet"),
            ),
            _ => err(self.file, span, format!("`{what}` needs a lowering the table cannot spell")),
        }
    }

    /// The few members whose lowering is not a call with rearranged arguments.
    fn module_custom(
        &mut self,
        module: &str,
        member: &str,
        args: Vec<Operand>,
        ret: Ty,
        ret_repr: Repr,
        span: Span,
    ) -> R<(RValue, Ty, Repr)> {
        match (module, member) {
            // path.join takes any number of segments, so they are packed into
            // an array the runtime walks.
            ("path", "join") | ("path", "resolve") => {
                let arr = self.into_temp(
                    RValue::Array {
                        elem: Ty::Str,
                        elem_repr: Repr::F64,
                        items: args,
                    },
                    Ty::Array(Box::new(Ty::Str)),
                    Repr::F64,
                );
                let rv = self.rt_call("ts_path_join", vec![arr], ret.clone(), ret_repr);
                Ok((rv, ret, ret_repr))
            }
            _ => err(self.file, 
                span,
                format!("`{module}.{member}` is not supported yet in the MIR builder"),
            ),
        }
    }


    /// A literal of callbacks at a call site, lowered to one closure per name
    /// in the order the runtime helper takes them.
    ///
    /// The names were read by `infer.rs` and are read again here rather than
    /// carried, because the two halves of a member are meant to be able to
    /// disagree about nothing: what this walks is the same literal. A field
    /// this does not have was already an error there, so it is skipped here.
    pub(in crate::build) fn callback_literal(
        &mut self,
        arg: Option<&'a Argument<'a>>,
        names: &[&str],
    ) -> R<Vec<Operand>> {
        let mut parts = vec![Operand::Const(Const::Undef); names.len()];
        let Some(Expression::ObjectExpression(o)) = arg.and_then(|a| a.as_expression()) else {
            return Ok(parts);
        };
        for p in &o.properties {
            let ObjectPropertyKind::ObjectProperty(p) = p else { continue };
            let Some(name) = p.key.static_name() else { continue };
            let Some(at) = names.iter().position(|n| *n == name.as_ref()) else { continue };
            let (rv, fty, repr) = self.expr(&p.value)?;
            parts[at] = self.materialise(rv, fty, repr);
        }
        Ok(parts)
    }

    /// One number off an options literal, or zero where it was not written.
    /// The runtime is what turns zero into the standard's default of one, so
    /// there is one place that decides it rather than two.
    pub(in crate::build) fn literal_num(&mut self, arg: Option<&'a Argument<'a>>, key: &str) -> R<Operand> {
        let zero = Operand::Const(Const::F64(0f64.to_bits()));
        let Some(Expression::ObjectExpression(o)) = arg.and_then(|a| a.as_expression()) else {
            return Ok(zero);
        };
        for p in &o.properties {
            let ObjectPropertyKind::ObjectProperty(p) = p else { continue };
            let Some(name) = p.key.static_name() else { continue };
            if name != key {
                continue;
            }
            let (rv, ty, repr) = self.expr(&p.value)?;
            let (rv, _, _) = self.convert(rv, ty, repr, &Ty::Num, Repr::F64);
            return Ok(self.materialise(rv, Ty::Num, Repr::F64));
        }
        Ok(zero)
    }


    pub(in crate::build) fn literal_flag(
        &mut self,
        arg: Option<&'a Expression<'a>>,
        key: &str,
        span: Span,
    ) -> R<bool> {
        let Some(e) = arg else { return Ok(false) };
        let Expression::ObjectExpression(o) = e else {
            return err(
                self.file,
                span,
                "the options have to be written out at the call here, as `{ fatal: true }`",
            );
        };
        for p in &o.properties {
            let ObjectPropertyKind::ObjectProperty(p) = p else { continue };
            let Some(name) = p.key.static_name() else { continue };
            if name != key {
                continue;
            }
            return match &p.value {
                Expression::BooleanLiteral(b) => Ok(b.value),
                _ => err(
                    self.file,
                    span,
                    format!("`{key}` has to be written as `true` or `false` here"),
                ),
            };
        }
        Ok(false)
    }

    fn lit(&mut self, l: crate::api::Lit) -> Const {
        match l {
            crate::api::Lit::Int(i) => Const::Int(i),
            crate::api::Lit::F64(f) => Const::F64(f.to_bits()),
            crate::api::Lit::Bool(b) => Const::Bool(b),
            crate::api::Lit::Str(s) => {
                let i = self.intern(s);
                Const::Str(i)
            }
            crate::api::Lit::Undef => Const::Undef,
        }
    }

    /// Reading a property off a module, such as `process.argv`.
    pub(in crate::build) fn module_property(
        &mut self,
        dep: Dep,
        name: &str,
        span: Span,
    ) -> R<(RValue, Ty, Repr)> {
        let module = match dep {
            Dep::Builtin(m) => m,
            Dep::File(f) => {
                let e = self.a.exports[f as usize].get(name).cloned().unwrap_or_default();
                if let Some(sym) = e.var {
                    if let Some((g, ty, repr)) = self.globals.get(&sym).cloned() {
                        return Ok((RValue::Load(Place::Global(g)), ty, repr));
                    }
                    if let Some(&l) = self.vars.get(&sym) {
                        let ty = self.body.ty_of(l).clone();
                        let repr = self.body.repr_of(l);
                        let place = if self.body.locals[l as usize].boxed {
                            Place::Cell(l)
                        } else {
                            Place::Local(l)
                        };
                        return Ok((RValue::Use(Operand::Copy(place)), ty, repr));
                    }
                }
                if let Some(k) = e.func {
                    let sig = self.a.fns[&k].clone();
                    return Ok(self.fn_as_value(&k, &sig));
                }
                return err(
                    self.file,
                    span,
                    format!("`{name}` has to be imported by name to be used here"),
                );
            }
        };
        let Some(m) = crate::api::find(module, name) else {
            return err(self.file, span, format!("`{module}.{name}` is not supported yet in the MIR builder"));
        };
        let ret = (m.ret)(&Ty::Void);
        match m.lower {
            crate::api::Lower::Value(helper) => {
                let rv = self.rt_call(helper, vec![], ret.clone(), Repr::F64);
                Ok((rv, ret, Repr::F64))
            }
            // A property whose helper takes arguments, which until
            // `process.stdout` there were none of: the spec was matched
            // alongside `Value` and then thrown away, so the helper was called
            // with nothing and answered whatever was in the register.
            crate::api::Lower::Rt(helper, spec) => {
                let what = format!("{module}.{name}");
                let args = self.table_args(spec, &[], 0, None, None, span, &what)?;
                let rv = self.rt_call(helper, args, ret.clone(), Repr::F64);
                Ok((rv, ret, Repr::F64))
            }
            crate::api::Lower::Todo => err(
                self.file,
                span,
                format!("`{module}.{name}` is declared but not implemented yet"),
            ),
            crate::api::Lower::Custom | crate::api::Lower::Intrinsic(_) => {
                err(self.file, span, format!("`{module}.{name}` is not supported yet in the MIR builder"))
            }
        }
    }

    /// The module an expression names, whether through a namespace import or
    /// the bare global.
    pub(in crate::build) fn module_of(&self, e: &'a Expression<'a>) -> Option<Dep> {
        let Expression::Identifier(id) = e else { return None };
        match self.sym_of_ref(id) {
            Some(sym) => self.a.namespaces.get(&sym).copied(),
            None => crate::api::normalise(id.name.as_str()).map(Dep::Builtin),
        }
    }


    /// `Math` maps onto LLVM intrinsics, which fold at compile time for
    /// constant arguments and become a single instruction otherwise.
    /// A static surface, from the table rather than from a list beside it.
    ///
    /// `Math` used to be two lists that disagreed: `log10` was declared as an
    /// intrinsic here and refused by the checker, and `sign` was the other way
    /// round. What a member lowers to is one line in `src/api/` now, and a
    /// surface joins this by being declared rather than by growing a case.
    fn static_table_call(
        &mut self,
        c: &'a CallExpression<'a>,
        surface: &str,
        prop: &str,
        ty: Ty,
        repr: Repr,
    ) -> R<(RValue, Ty, Repr)> {
        let Some(m) = crate::api::find(surface, prop) else {
            return err(self.file, c.span, format!("`{surface}.{prop}` is not supported"));
        };
        let sig = m.sig(&Ty::Void);
        // A variadic member repeats its last parameter; a fixed one takes what
        // the table says, which for `sumPrecise` is an array.
        let last = sig.params.last().cloned().unwrap_or(Ty::Num);
        let params: Vec<Ty> = if m.is_variadic {
            vec![last; c.arguments.len()]
        } else {
            sig.params.clone()
        };
        let reprs = vec![Repr::F64; params.len()];
        let args = self.args_as(c, &params, &reprs)?;
        let given = c.arguments.len();

        match m.lower {
            crate::api::Lower::Intrinsic(name) => Ok(self.convert(
                RValue::Call {
                    func: Callee::Intrinsic(format!("llvm.{name}.f64"), "double"),
                    args,
                },
                Ty::Num,
                Repr::F64,
                &ty,
                repr,
            )),
            crate::api::Lower::Rt(name, spec) => {
                let Some(rt) = crate::rt::find(name) else {
                    return err(self.file, c.span, format!("the runtime has no `{name}`"));
                };
                let what = format!("{surface}.{prop}");
                let args =
                    self.table_args(spec, &args, given, None, None, c.span, &what)?;
                let ret = sig.ret.clone();
                let rv = self.rt_call(rt.name, args, ret.clone(), Repr::F64);
                Ok(self.convert(rv, ret, Repr::F64, &ty, repr))
            }
            crate::api::Lower::Custom => self.math_custom(c, prop, args, ty, repr),
            crate::api::Lower::Value(_) | crate::api::Lower::Todo => err(
                self.file,
                c.span,
                format!("`{surface}.{prop}` is declared and not built yet"),
            ),
        }
    }


    fn method_call(
        &mut self,
        c: &'a CallExpression<'a>,
        m: &'a StaticMemberExpression<'a>,
        ty: Ty,
        repr: Repr,
    ) -> R<(RValue, Ty, Repr)> {
        let prop = m.property.name.as_str().to_string();
        // A chain of adapters is one loop, not one per link, when nothing can
        // observe the arrays in between. This has to be decided before the
        // receiver is lowered, because lowering it is what emits the first
        // loop.
        if let Some(plan) = self.fusable(c, m) {
            return self.fused_chain(plan, ty, repr, m.span);
        }
        let (orv, ot, or_) = self.expr(&m.object)?;
        let recv = self.materialise(orv, ot.clone(), or_);
        self.method_on((recv, ot, or_), &prop, c, ty, repr, m.span)
    }


    /// Call a method on a receiver that has already been evaluated.
    pub(in crate::build) fn method_on(
        &mut self,
        receiver: (Operand, Ty, Repr),
        prop: &str,
        c: &'a CallExpression<'a>,
        ty: Ty,
        repr: Repr,
        span: Span,
    ) -> R<(RValue, Ty, Repr)> {
        let (recv, ot, _) = receiver;
        let prop = prop.to_string();
        let base = ot.inner().clone();
        let m_span = span;

        // A `Custom` member is in the table for its signature, which is where
        // the arity bug lives, and falls through to the arm below for its
        // lowering, which is control flow rather than a call.
        if let Some(m) = crate::api::method(&base, &prop) {
            if !matches!(m.lower, crate::api::Lower::Custom) {
                return self.table_method(m, recv, &base, c, ty, repr, m_span);
            }
        }

        // A method on a `Console` is the global's, run against that object's
        // own streams: bind it, run the same walk `console` runs, and put the
        // previous one back. One implementation, which is what node has too.
        if matches!(base, Ty::Console) {
            let was = self.rt_call("ts_console_bind", vec![recv], Ty::Undef, Repr::F64);
            let was = self.into_temp(was, Ty::Undef, Repr::F64);
            let out = self.console_member(&prop, c, m_span)?;
            let back = self.rt_call("ts_console_unbind", vec![was], Ty::Void, Repr::Int);
            self.emit(StmtKind::Eval(back));
            return Ok(out);
        }

        match &base {
            Ty::Array(elem) => {
                let e = (**elem).clone();
                return self.array_method(&prop, recv, &e, c, ty, repr, m_span);
            }
            Ty::TypedArray(_) => {
                return self.bytes_method(&prop, recv, c, ty, repr, m_span);
            }
            Ty::Map(..) | Ty::Set(_) => {
                return self.collection_method(&prop, recv, &base, c, ty, repr, m_span)
            }
            Ty::Iter(elem) => {
                if prop != "next" {
                    return err(self.file, m_span, format!("`{base}` has no method `{prop}`"));
                }
                let e = (**elem).clone();
                return self.iter_next(recv, e, ty, m_span);
            }
            Ty::Gen(elem) => {
                if prop != "next" {
                    return err(self.file, m_span, format!("`{base}` has no method `{prop}`"));
                }
                let e = (**elem).clone();
                return self.gen_next(recv, e, ty, m_span);
            }
            Ty::Group(elem) => {
                let e = (**elem).clone();
                match prop.as_str() {
                    "spawn" => {
                        let want = Ty::Fn(Box::new(crate::ty::FnTy {
                            params: vec![],
                            ret: Ty::Promise(Box::new(e.clone())),
                        }));
                        let args = self.args_as(c, std::slice::from_ref(&want), &[Repr::F64])?;
                        let Some(f) = args.into_iter().next() else {
                            return err(self.file, m_span, "`spawn` needs a function to run");
                        };
                        // Armed before the call and taken down by `ts_group_add`
                        // either way: the task the closure starts is adopted by
                        // the group rather than by whoever called `spawn`, so it
                        // outlives the body that spawned it and is still
                        // reachable when the group is joined.
                        let arm = self.rt_call(
                            "ts_group_spawning",
                            vec![recv.clone()],
                            Ty::Void,
                            Repr::Int,
                        );
                        self.emit(StmtKind::Eval(arm));
                        let pty = Ty::Promise(Box::new(e));
                        let call = self.indirect_call(Callee::Closure(f), Vec::new(), pty.clone(), Repr::F64);
                        let p = self.materialise(call, pty, Repr::F64);
                        let rv = self.rt_call("ts_group_add", vec![recv, p], Ty::Void, Repr::Int);
                        return Ok((rv, Ty::Void, Repr::Int));
                    }
                    "collect" => {
                        let arr = Ty::Array(Box::new(e));
                        let got = self.rt_call("ts_group_collect", vec![recv], arr.clone(), Repr::F64);
                        let v = self.materialise(got, arr.clone(), Repr::F64);
                        // The results are in hand and the signature says a
                        // promise, so one is made around them. The promise
                        // takes a reference of its own and the local dies here,
                        // which is the ordinary shape rather than a hand-over.
                        let pty = Ty::Promise(Box::new(arr.clone()));
                        let rv = self.rt_call(
                            "ts_promise_resolved_obj",
                            vec![v, Operand::Const(Const::ElemOps(arr))],
                            pty.clone(),
                            Repr::F64,
                        );
                        return Ok((rv, pty, Repr::F64));
                    }
                    _ => {
                        return err(self.file, m_span, format!("`{base}` has no method `{prop}`"))
                    }
                }
            }
            Ty::Controller | Ty::Signal => {
                match prop.as_str() {
                    "abort" => {
                        let want = Ty::Class("Error".into());
                        let args = self.args_as(c, std::slice::from_ref(&want), &[Repr::F64])?;
                        let Some(reason) = args.into_iter().next() else {
                            return err(self.file, m_span, "`abort` needs a reason");
                        };
                        let rv = self.rt_call(
                            "ts_signal_abort",
                            vec![recv, reason, Operand::Const(Const::ElemOps(want))],
                            Ty::Void,
                            Repr::Int,
                        );
                        return Ok((rv, Ty::Void, Repr::Int));
                    }
                    // Standard where it throws, and the point at which the
                    // running task says this signal governs it. See the
                    // runtime's cancellation section for why that is here
                    // rather than at every `await` in a function that happens
                    // to take a signal.
                    "throwIfAborted" => {
                        let rv = self.rt_call("ts_signal_check", vec![recv], Ty::Void, Repr::Int);
                        return Ok((rv, Ty::Void, Repr::Int));
                    }
                    _ => {
                        return err(self.file, m_span, format!("`{base}` has no method `{prop}`"))
                    }
                }
            }
            // The value and the name of every pair, in order, which is the
            // two snapshots walked together. The callback takes them that way
            // round, which is the standard's order and the opposite of the
            // one a reader expects.
            Ty::SearchParams if prop == "forEach" => {
                let Some(arg) = c.arguments.first().and_then(|a| a.as_expression()) else {
                    return err(self.file, m_span, "`forEach` needs a callback");
                };
                let (frv, fty, fr) = self.expr(arg)?;
                let cb = self.materialise(frv, fty, fr);
                let arr_ty = Ty::Array(Box::new(Ty::Str));
                let krv =
                    self.rt_call("ts_params_keys", vec![recv.clone()], arr_ty.clone(), Repr::F64);
                let keys = self.materialise(krv, arr_ty.clone(), Repr::F64);
                let vrv = self.rt_call("ts_params_values", vec![recv], arr_ty.clone(), Repr::F64);
                let vals = self.materialise(vrv, arr_ty, Repr::F64);
                let (Some(kbase), Some(vbase)) = (keys.local(), vals.local()) else {
                    return err(self.file, m_span, "`forEach` on this expression is not supported yet in the MIR builder");
                };
                let len = self.into_temp(RValue::Len(keys.clone()), Ty::Num, Repr::Int);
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
                    Ty::Str,
                    Repr::F64,
                );
                let vv = self.into_temp(
                    RValue::Load(Place::Index { base: vbase, index: at() }),
                    Ty::Str,
                    Repr::F64,
                );
                let call = self.indirect_call(
                    Callee::Closure(cb.clone()),
                    vec![vv, kv],
                    Ty::Void,
                    Repr::F64,
                );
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
                return Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::Int));
            }
            // The three snapshots of a query, which are two arrays and the
            // zip of them: `entries` needs the tuple layout and the other two
            // are the arrays behind an iterator.
            Ty::SearchParams
                if matches!(prop.as_str(), "keys" | "values" | "entries") =>
            {
                let arr = if prop == "entries" {
                    let pair = Ty::Tuple(vec![Ty::Str, Ty::Str]);
                    let arr_ty = Ty::Array(Box::new(pair));
                    let rv = self.zip_entries(
                        recv,
                        "ts_params_keys",
                        "ts_params_values",
                        &Ty::Str,
                        &Ty::Str,
                        m_span,
                    )?;
                    self.materialise(rv, arr_ty, Repr::F64)
                } else {
                    let helper =
                        if prop == "keys" { "ts_params_keys" } else { "ts_params_values" };
                    let arr_ty = Ty::Array(Box::new(Ty::Str));
                    let rv = self.rt_call(helper, vec![recv], arr_ty.clone(), Repr::F64);
                    self.materialise(rv, arr_ty, Repr::F64)
                };
                let rv = self.rt_call("ts_iter_new", vec![arr], ty.clone(), repr);
                return Ok((rv, ty, repr));
            }
            Ty::StreamReader(elem) if prop == "read" => {
                let e = (**elem).clone();
                return self.agen_next(recv, e, ty, repr, m_span, StepPair::READER);
            }
            // Two branches over one source. The runtime answers an array of
            // two because a tuple is a layout the compiler lays out and it
            // knows nothing about; the pair the signature promises is built
            // here, out of that array.
            Ty::ReadableStream(elem) if prop == "tee" => {
                let branch = Ty::ReadableStream(elem.clone());
                let arr_ty = Ty::Array(Box::new(branch.clone()));
                let rv = self.rt_call("ts_stream_tee", vec![recv], arr_ty.clone(), Repr::F64);
                let arr = self.into_temp(rv, arr_ty, Repr::F64);
                let Some(base) = arr.local() else {
                    return err(self.file, m_span, "teeing this expression is not supported yet in the MIR builder");
                };
                let items = vec![branch.clone(), branch.clone()];
                let Some(&shape) = self.a.tuple_shape.get(&items) else {
                    return err(self.file, m_span, "this tuple type has no layout");
                };
                let mut fields = Vec::new();
                for i in 0..2 {
                    let load = RValue::Load(Place::Index {
                        base,
                        index: Box::new(Operand::Const(Const::Int(i))),
                    });
                    fields.push(self.into_temp(load, branch.clone(), Repr::F64));
                }
                let pair = Ty::Tuple(items);
                return Ok((RValue::Tuple { shape, items: fields }, pair, Repr::F64));
            }
            // What this answers depends on its argument rather than on its
            // receiver, so `infer.rs` decided the type and this only makes the
            // call.
            Ty::ReadableStream(_) if prop == "pipeThrough" => {
                let Some(e) = c.arguments.first().and_then(|a| a.as_expression()) else {
                    return err(self.file, m_span, "`pipeThrough` needs a transform");
                };
                let (rv, aty, arepr) = self.expr(e)?;
                let t = self.materialise(rv, aty, arepr);
                let rv = self.rt_call("ts_stream_pipe_through", vec![recv, t], ty.clone(), Repr::F64);
                return Ok((rv, ty, repr));
            }
            // `decode(bytes, { stream: true })`. The option is read off the
            // literal here, which is what makes a misspelling an error naming
            // it rather than a default nobody asked for.
            Ty::TextDecoder if prop == "decode" => {
                let bytes = match c.arguments.first().and_then(|a| a.as_expression()) {
                    Some(e) => {
                        let (rv, bty, brepr) = self.expr(e)?;
                        self.materialise(rv, bty, brepr)
                    }
                    None => Operand::Const(Const::Undef),
                };
                let opts = c.arguments.get(1).and_then(|a| a.as_expression());
                let stream = self.literal_flag(opts, "stream", m_span)?;
                let rv = self.rt_call(
                    "ts_decoder_decode",
                    vec![recv, bytes, Operand::Const(Const::Bool(stream))],
                    Ty::Str,
                    Repr::F64,
                );
                return Ok((rv, Ty::Str, Repr::F64));
            }
            Ty::AsyncGen(elem) => {
                if prop != "next" {
                    return err(self.file, m_span, format!("`{base}` has no method `{prop}`"));
                }
                let e = (**elem).clone();
                return self.agen_next(recv, e, ty, repr, m_span, StepPair::AGEN);
            }
            Ty::Promise(v) if matches!(prop.as_str(), "then" | "catch" | "finally") => {
                let value = (**v).clone();
                let kind = match prop.as_str() {
                    "then" => Reaction::Then,
                    "catch" => Reaction::Catch,
                    _ => Reaction::Finally,
                };
                let Some(e) = c.arguments.first().and_then(|a| a.as_expression()) else {
                    return err(self.file, m_span, format!("`{prop}` takes a callback"));
                };
                return self.promise_reaction(recv, &value, e, &ty, repr, m_span, kind);
            }
            // A string is already itself. These two are in the table for their
            // signatures and lower to the receiver, because a helper that took
            // a reference and handed the same one back would be a call for
            // nothing.
            Ty::Str if matches!(prop.as_str(), "valueOf" | "toString") => {
                return Ok(self.convert(RValue::Use(recv), Ty::Str, Repr::F64, &ty, repr));
            }
            Ty::Num if prop == "valueOf" => {
                let r = self.operand_repr(&recv);
                return Ok(self.convert(RValue::Use(recv), Ty::Num, r, &ty, repr));
            }
            Ty::Class(name) => {
                // A field holding a function is reached through the property
                // and called through the closure it holds, with no receiver.
                if let Some(rv) = self.call_field(&recv, base.clone(), &prop, c, &ty, repr)? {
                    return Ok((rv, ty, repr));
                }
                let Some(sig) = self.a.classes.get(name).and_then(|c| c.methods.get(&prop)).cloned()
                else {
                    return err(self.file, m_span, format!("`{name}` has no method `{prop}`"));
                };
                let mut args = vec![recv.clone()];
                args.extend(self.args_for(c, &sig)?);
                let func = match self.virtual_slot(name, &prop) {
                    Some(slot) => {
                        Callee::Virtual { recv, class: name.clone(), slot }
                    }
                    None => Callee::Static(sig.ll_name.clone()),
                };
                let rv = self.call_with(func, args, ty.clone(), repr);
                return Ok((rv, ty, repr));
            }
            _ => {}
        }
        if let Some(rv) = self.call_field(&recv, base.clone(), &prop, c, &ty, repr)? {
            return Ok((rv, ty, repr));
        }
        err(self.file, m_span, format!("calling `{prop}` on {base} is not supported yet in the MIR builder"))
    }

    /// Call a function held in a field, as `withResolvers().resolve(v)` does.
    /// Answers `None` when the property is not a field of function type, which
    /// leaves the caller to report whatever it was expecting instead.
    fn call_field(
        &mut self,
        recv: &Operand,
        base: Ty,
        prop: &str,
        c: &'a CallExpression<'a>,
        ty: &Ty,
        repr: Repr,
    ) -> R<Option<RValue>> {
        // A field the checker has established holds a function. It may be
        // optional, in which case the call arrived as `o.m?.()` and the chain
        // above has already tested it; what is left here is the call.
        let callable = |t: &Ty| matches!(t.inner(), Ty::Fn(_));
        let (index, owner, fty) = match &base {
            Ty::Shape(i) => {
                let sh = &self.a.shapes[*i as usize];
                match sh.field(prop) {
                    Some((n, f)) if callable(&f.ty) => {
                        (n, FieldOwner::Shape(*i), f.ty.inner().clone())
                    }
                    _ => return Ok(None),
                }
            }
            Ty::Class(name) => {
                let Some(info) = self.a.classes.get(name) else { return Ok(None) };
                match info.field(prop) {
                    Some((n, f)) if callable(&f.ty) => {
                        (n, FieldOwner::Class(name.clone()), f.ty.inner().clone())
                    }
                    _ => return Ok(None),
                }
            }
            _ => return Ok(None),
        };
        let Some(l) = recv.local() else {
            return err(self.file, c.span, "this call needs its receiver in a local");
        };
        let held = self.into_temp(
            RValue::Load(Place::Field { base: l, index: index as u32, owner }),
            fty.clone(),
            Repr::F64,
        );
        let Ty::Fn(sig) = fty else { return Ok(None) };
        let mut args = Vec::new();
        for (arg, want) in c.arguments.iter().zip(&sig.params) {
            let Some(e) = arg.as_expression() else {
                return err(self.file, c.span, "spread into a field call is not supported");
            };
            // A closure's ABI passes every number as a double, so the
            // argument is produced as one whatever the callee holds it as.
            let (rv, t, r) = self.expr_as(e, want, Repr::F64)?;
            args.push(self.materialise(rv, t, r));
        }
        Ok(Some(self.indirect_call(Callee::Closure(held), args, ty.clone(), repr)))
    }
}
