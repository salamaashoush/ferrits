//! Generic functions, by monomorphisation.
//!
//! A `function f<T>(...)` has no signature and no body until a call site says
//! what `T` is. What a call site does is work that out, ask for the body
//! compiled for that answer, and then type itself against the signature the
//! answer gives. Two calls that agree share the body; two that do not get one
//! each, so nothing is dispatched at run time and nothing is boxed to fit a
//! shape it does not have.

use std::sync::Arc;
use super::*;
use crate::infer::decl::type_params_of;

impl<'a> Infer<'a> {
    pub(super) fn generic_alias(&mut self, callee: &'a Expression<'a>) -> Option<(GenericFn<'a>, Option<Ty>)> {
        let symbol = self.value_symbol(callee)?;
        self.generic_alias_of(symbol)
    }

    pub(super) fn generic_alias_of(&mut self, symbol: SymbolId) -> Option<(GenericFn<'a>, Option<Ty>)> {
        let symbol = self.a.aliased(symbol);
        let ConstInitializer { file, expression: initializer, annotation } = self.const_initializers.get(&symbol).copied()?;
        let public = annotation.and_then(|_| self.var_ty_of(symbol).cloned());
        if public.as_ref().is_some_and(|ty| !matches!(ty, Ty::Fn(_))) { return None; }
        if Self::holds_instantiation(public.as_ref(), annotation, initializer) { return None; }
        let saved_file = self.file;
        self.file = file;
        let mut seen = HashSet::default();
        seen.insert(symbol);
        let source = self.generic_alias_source(initializer, &mut seen);
        self.file = saved_file;
        source.map(|(source, inherited)| {
            let public = public.or(inherited);
            if let Some(ty) = &public { self.set_var_ty(symbol, ty.clone()); }
            (source, public)
        })
    }

    /// Whether a binding annotated with one signature holds the
    /// instantiation that signature names, which `generic_as_value` made
    /// from it, rather than standing for the generic function. An
    /// initialiser under an assertion was read with no position to
    /// instantiate for, so a call through the binding is still the
    /// function's own, as is a binding whose annotation is itself generic
    /// (e.g. `const some: <A>(a: A) => Option<A> = ...`).
    fn holds_instantiation(
        annotated: Option<&Ty>,
        annotation: Option<&TSTypeAnnotation<'_>>,
        initializer: &Expression<'_>,
    ) -> bool {
        if let Some(ann) = annotation {
            let mut ty = &ann.type_annotation;
            while let TSType::TSParenthesizedType(p) = ty {
                ty = &p.type_annotation;
            }
            if matches!(ty, TSType::TSFunctionType(f) if f.type_parameters.is_some()) {
                return false;
            }
        }
        matches!(annotated, Some(Ty::Fn(f)) if f.overloads.is_none())
            && !matches!(initializer.without_parentheses(), Expression::TSAsExpression(_))
    }

    fn generic_alias_source(&mut self, expression: &'a Expression<'a>, seen: &mut HashSet<SymbolId>) -> Option<(GenericFn<'a>, Option<Ty>)> {
        let expression = expression.without_parentheses();
        let direct = match expression {
            Expression::TSAsExpression(cast) => return self.generic_alias_source(&cast.expression, seen),
            Expression::TSSatisfiesExpression(cast) => return self.generic_alias_source(&cast.expression, seen),
            Expression::Identifier(id) => self.generic_fns[self.file as usize].get(id.name.as_str()).cloned(),
            Expression::StaticMemberExpression(member) => match self.module_of(&member.object) {
                Some(Dep::File(file)) => self.exports[file as usize]
                    .get(member.property.name.as_str()).and_then(|export| export.generic_fn.clone()),
                _ => None,
            },
            _ => None,
        };
        if let Some(direct) = direct { return Some((direct, None)); }
        let symbol = self.value_symbol(expression)?;
        if !seen.insert(symbol) { return None; }
        let ConstInitializer { file, expression: initializer, annotation } = self.const_initializers.get(&symbol).copied()?;
        let public = annotation.and_then(|_| self.var_ty_of(symbol).cloned());
        if public.as_ref().is_some_and(|ty| !matches!(ty, Ty::Fn(_))) { return None; }
        if Self::holds_instantiation(public.as_ref(), annotation, initializer) { return None; }
        let saved_file = self.file;
        self.file = file;
        let source = self.generic_alias_source(initializer, seen);
        self.file = saved_file;
        source.map(|(source, inherited)| (source, public.or(inherited)))
    }

    /// A call to a generic function: infer the arguments, instantiate, check.
    pub(super) fn tc_generic_call(
        &mut self,
        c: &'a CallExpression<'a>,
        g: &GenericFn<'a>,
        hint: Option<&Ty>,
    ) -> Ty {
        let Some(args) = self.type_args_for(c, g, hint) else { return Ty::Error };
        let over = self.layout_overrides(c, g, &args);
        let (inst_g, inst_args) = match self.curried_hint_args(g, &args, hint) {
            Some((g2, full)) => (std::borrow::Cow::Owned(g2), full),
            None => (std::borrow::Cow::Borrowed(g), args),
        };
        let ctor_origins = self.ctor_param_origins(c, &inst_g, &inst_args);
        let Some(key) = self.instantiate_fn_with_ctors(&inst_g, inst_args, &over, &ctor_origins) else {
            return Ty::Error;
        };
        let scope = self.scope;
        self.a.call_target.insert((scope, c.node_id()), key.clone());
        let Some(sig) = self.a.fns.get(&key).cloned() else { return Ty::Error };
        let what = format!("`{}`", g.name);
        let picked = self.generic_overload_key(g).and_then(|ov_key| {
            let prev_quiet = std::mem::replace(&mut self.quiet, true);
            let prev_qerr = self.quiet_errors;
            let prev_errs = self.errors.len();
            let hit = self.matching_overload_set(c, &g.name, &ov_key, hint);
            self.errors.truncate(prev_errs);
            self.quiet_errors = prev_qerr;
            self.quiet = prev_quiet;
            hit
        });
        let result = self.tc_sig_call(c, &sig, &what);
        let result = if let Some(picked) = picked {
            let narrow = if sig.is_async
                && !sig.is_generator
                && !matches!(picked.ret, Ty::Promise(_))
            {
                Ty::Promise(Arc::new(picked.ret))
            } else {
                picked.ret
            };
            if narrow != result
                && result != Ty::Error
                && !matches!(narrow, Ty::Error | Ty::Any | Ty::Unknown)
            {
                if matches!(result.inner(), Ty::Sum(_)) && matches!(narrow.inner(), Ty::Fn(_)) {
                    let _ = self.compatible(&result, &Ty::Unknown);
                }
                self.record_narrow_result(c.node_id(), c.span, &result, &narrow);
                narrow
            } else {
                result
            }
        } else {
            result
        };
        self.propagate_higher_order_generic(c, g, result)
    }

    fn generic_overload_key(&self, g: &GenericFn<'a>) -> Option<String> {
        if self.a.overloads.is_empty() || !matches!(g.decl, GenericSyntax::Fn(_)) {
            return None;
        }
        if let Some(key) = self.a.fn_scope[g.file as usize].get(&g.name)
            && self.a.overloads.contains_key(key)
        {
            return Some(key.clone());
        }
        let matches_name = |key: &str| {
            key == g.name
                || key
                    .strip_prefix(&g.name)
                    .and_then(|rest| rest.strip_prefix('$'))
                    .is_some_and(|digits| !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()))
        };
        let mut plain_candidates: Vec<&String> = Vec::new();
        for key in self.a.overloads.keys() {
            if !matches_name(key) {
                continue;
            }
            if let Some(gms) = self.generic_overloads.get(key) {
                if gms.iter().flatten().any(|gm| gm.file == g.file) {
                    return Some(key.clone());
                }
                if gms.iter().any(Option::is_some) {
                    continue;
                }
            }
            if !self.plain_fns.contains_key(key) && !self.a.fns.contains_key(key) {
                plain_candidates.push(key);
            }
        }
        if plain_candidates.len() == 1 {
            let has_local_overload = crate::loader::top_level(&self.graph.unit(g.file).program.body)
                .iter()
                .filter_map(|t| t.as_fn())
                .any(|f| {
                    f.body.is_none()
                        && f.id.as_ref().is_some_and(|id| id.name.as_str() == g.name.as_str())
                });
            if has_local_overload {
                return Some(plain_candidates[0].clone());
            }
        }
        None
    }

    /// When a call to a curried generic function (`Filter.has(id)` returning
    /// `<Input extends ...>(input: Input) => ...`) sits in a contextual
    /// `Ty::Fn` position (`(Set<number>) => ...`), bind the returned inner
    /// function's type parameters from `hint` so the outer instantiation
    /// specializes the returned closure instead of erasing it to its bounds.
    fn curried_hint_args(
        &mut self,
        g: &GenericFn<'a>,
        outer_args: &HashMap<String, Ty>,
        hint: Option<&Ty>,
    ) -> Option<(GenericFn<'a>, HashMap<String, Ty>)> {
        let Ty::Fn(want_fn) = hint?.inner() else { return None };
        if want_fn.any {
            return None;
        }
        let (inner_file, tps, inner_formal, inner_ret) = self.returned_generic_fn_syntax(g)?;
        let inner_params: Vec<TypeParam<'a>> = type_params_of(tps)
            .into_iter()
            .filter(|p| !outer_args.contains_key(&p.name) && !g.inner.contains(&p.name))
            .collect();
        if inner_params.is_empty() {
            return None;
        }
        let save_file = self.file;
        self.file = inner_file;
        self.type_params.push(outer_args.clone());
        let mut bound = self.bind_inner_fn_hint(&inner_params, inner_formal, inner_ret, want_fn);
        self.type_params.pop();
        self.file = save_file;
        if bound.is_empty() {
            return None;
        }
        let mut g2 = g.clone();
        let mut full = outer_args.clone();
        for p in inner_params {
            if let Some(ty) = bound.remove(&p.name) {
                g2.inner.push(p.name.clone());
                full.insert(p.name.clone(), ty);
                g2.params.push(p);
            }
        }
        Some((g2, full))
    }

    /// The inner generic function signature returned by a curried `GenericFn`,
    /// either from its explicit `TSFunctionType` return annotation or from a
    /// directly returned generic arrow / function expression in its body.
    fn returned_generic_fn_syntax(
        &self,
        g: &GenericFn<'a>,
    ) -> Option<(
        FileId,
        &'a TSTypeParameterDeclaration<'a>,
        &'a FormalParameters<'a>,
        Option<&'a TSType<'a>>,
    )> {
        if let Some(ret_ann) = g.decl.return_type() {
            let mut inner = &ret_ann.type_annotation;
            while let TSType::TSParenthesizedType(p) = inner {
                inner = &p.type_annotation;
            }
            if let TSType::TSFunctionType(ft) = inner
                && let Some(tps) = ft.type_parameters.as_deref()
            {
                return Some((g.file, tps, &ft.params, Some(&ft.return_type.type_annotation)));
            }
            return None;
        }
        let (body_file, body) = g.code();
        let returned_expr = match body {
            GenericSyntax::Arrow(a) => match &a.body {
                ArrowFunctionBody::FunctionBody(b) if b.statements.len() == 1 => {
                    match b.statements.first()? {
                        Statement::ReturnStatement(r) => r.argument.as_ref()?.without_parentheses(),
                        _ => return None,
                    }
                }
                ArrowFunctionBody::FunctionBody(_) => return None,
                other => other.as_expression()?.without_parentheses(),
            },
            GenericSyntax::Fn(f) => {
                let stmts = &f.body.as_ref()?.statements;
                if stmts.len() != 1 {
                    return None;
                }
                match stmts.first()? {
                    Statement::ReturnStatement(r) => r.argument.as_ref()?.without_parentheses(),
                    _ => return None,
                }
            }
            _ => return None,
        };
        match returned_expr {
            Expression::ArrowFunctionExpression(inner) => {
                let tps = inner.type_parameters.as_deref()?;
                Some((
                    body_file,
                    tps,
                    &inner.params,
                    inner.return_type.as_ref().map(|a| &a.type_annotation),
                ))
            }
            Expression::FunctionExpression(inner) => {
                let tps = inner.type_parameters.as_deref()?;
                Some((
                    body_file,
                    tps,
                    &inner.params,
                    inner.return_type.as_ref().map(|a| &a.type_annotation),
                ))
            }
            _ => None,
        }
    }

    /// Unify an inner generic function signature's type parameters against a
    /// contextual `Ty::Fn` hint, returning only concrete bindings that satisfy
    /// their declared constraints.
    fn bind_inner_fn_hint(
        &mut self,
        inner_params: &[TypeParam<'a>],
        formal: &'a FormalParameters<'a>,
        ret: Option<&'a TSType<'a>>,
        want_fn: &crate::ty::FnTy,
    ) -> HashMap<String, Ty> {
        let names: Vec<String> = inner_params.iter().map(|p| p.name.clone()).collect();
        let mut bound: HashMap<String, Ty> = HashMap::default();
        let quiet = std::mem::replace(&mut self.quiet, true);
        self.unify_fn_params(formal, want_fn, &names, &mut bound);
        if let Some(ret_ast) = ret
            && want_fn.ret != Ty::Never
        {
            let mut answered: HashMap<String, Ty> = HashMap::default();
            self.unify_ty(ret_ast, &want_fn.ret, &names, &mut answered);
            for (k, v) in answered {
                if matches!(v.inner(), Ty::Error | Ty::Unknown | Ty::Any) {
                    continue;
                }
                if bound.get(&k).is_none_or(|prev| matches!(prev.inner(), Ty::Unknown | Ty::Any)) {
                    bound.insert(k, v);
                }
            }
        }
        bound.retain(|_, v| !matches!(v.inner(), Ty::Error | Ty::Unknown | Ty::Any));
        if !bound.is_empty() {
            let mut valid = true;
            for p in inner_params {
                let Some(cst) = p.constraint else { continue };
                let Some(got) = bound.get(&p.name).cloned() else { continue };
                self.type_params.push(bound.clone());
                self.in_type_param_constraint += 1;
                let want = self.resolve(cst);
                self.in_type_param_constraint -= 1;
                self.type_params.pop();
                if want == got || matches!(want.inner(), Ty::Error | Ty::Void) {
                    continue;
                }
                if !self.satisfies_bound(&got, &want, 0) {
                    valid = false;
                    break;
                }
            }
            if !valid {
                bound.clear();
            }
        }
        self.quiet = quiet;
        bound
    }

    /// Resolve an overload's return type when it is a generic `TSFunctionType`
    /// (`<E>(self: Result<A, E>) => Result<B, E>`) sitting in a contextual
    /// `Ty::Fn` position (`(Result<A, ConfigError>) => Result<B, ConfigError>`).
    pub(super) fn resolve_hinted_generic_ret(
        &mut self,
        t: &'a TSType<'a>,
        hint: Option<&Ty>,
    ) -> Ty {
        let mut inner = t;
        while let TSType::TSParenthesizedType(p) = inner {
            inner = &p.type_annotation;
        }
        if let TSType::TSFunctionType(ft) = inner
            && let Some(tps) = ft.type_parameters.as_deref()
            && let Some(Ty::Fn(want_fn)) = hint.map(Ty::inner)
            && !want_fn.any
        {
            let inner_params: Vec<TypeParam<'a>> = type_params_of(tps)
                .into_iter()
                .filter(|p| !self.composite.contains(&p.name))
                .collect();
            if !inner_params.is_empty() {
                let bound = self.bind_inner_fn_hint(
                    &inner_params,
                    &ft.params,
                    Some(&ft.return_type.type_annotation),
                    want_fn,
                );
                if !bound.is_empty() {
                    let prev_composite = self.composite.clone();
                    self.composite.extend(bound.keys().cloned());
                    self.type_params.push(bound);
                    let resolved = self.resolve(t);
                    self.type_params.pop();
                    self.composite = prev_composite;
                    return resolved;
                }
            }
        }
        self.resolve(t)
    }

    /// Recognize a data-first call to a top-level `dual(arity, <...>(...) => ...)`
    /// constant so calls whose arguments do not fit the erased `dual` ABI (such
    /// as monomorphized invariant `Pool<number, never>` against `Pool<unknown,
    /// unknown>`) can monomorphize the underlying data-first arrow directly.
    pub(super) fn dual_data_first_generic(
        &self,
        c: &'a CallExpression<'a>,
    ) -> Option<(SymbolId, GenericFn<'a>)> {
        if c.optional || c.arguments.iter().any(|a| matches!(a, Argument::SpreadElement(_))) {
            return None;
        }
        let symbol = self.value_symbol(&c.callee)?;
        if !self.a.is_global.contains(&symbol) {
            return None;
        }
        let ConstInitializer { file, expression: initializer, .. } =
            self.const_initializers.get(&symbol).copied()?;
        let mut init = initializer.without_parentheses();
        loop {
            match init {
                Expression::TSAsExpression(cast) => init = cast.expression.without_parentheses(),
                Expression::TSSatisfiesExpression(cast) => init = cast.expression.without_parentheses(),
                _ => break,
            }
        }
        let Expression::CallExpression(dual_call) = init else { return None };
        let is_dual = match dual_call.callee.without_parentheses() {
            Expression::Identifier(id) => id.name == "dual",
            Expression::StaticMemberExpression(m) => m.property.name == "dual",
            _ => false,
        };
        if !is_dual || dual_call.arguments.len() != 2 {
            return None;
        }
        let Expression::NumericLiteral(n) =
            dual_call.arguments[0].as_expression()?.without_parentheses()
        else {
            return None;
        };
        if !n.value.is_finite() || n.value < 2.0 || n.value > 64.0 || n.value.fract() != 0.0 {
            return None;
        }
        let arity = n.value as usize;
        if c.arguments.len() < arity {
            return None;
        }
        let mut body_expr = dual_call.arguments[1].as_expression()?.without_parentheses();
        loop {
            match body_expr {
                Expression::TSAsExpression(cast) => body_expr = cast.expression.without_parentheses(),
                Expression::TSSatisfiesExpression(cast) => body_expr = cast.expression.without_parentheses(),
                _ => break,
            }
        }
        let Expression::ArrowFunctionExpression(arrow) = body_expr else { return None };
        let tps = arrow.type_parameters.as_deref()?;
        if arrow.params.rest.is_none() && c.arguments.len() > arrow.params.items.len() {
            return None;
        }
        let base_name = match c.callee.without_parentheses() {
            Expression::Identifier(id) => id.name.as_str(),
            Expression::StaticMemberExpression(m) => m.property.name.as_str(),
            _ => "dual",
        };
        let g = GenericFn {
            file,
            name: format!("{base_name}$dual"),
            params: type_params_of(tps),
            decl: GenericSyntax::Arrow(arrow),
            body: None,
            inner: Vec::new(),
        };
        Some((symbol, g))
    }

    /// Higher-order generic propagation through wrapper functions like
    /// `memoize<A, O>(f: (a: A) => O): (ast: A) => O`: when the caller passes a
    /// generic arrow `<T extends AST>(ast: T): T => ...`, preserve its generic
    /// call signature in `generic_sets` over the single compiled runtime
    /// closure so calls narrow the erased return back to `T`.
    fn propagate_higher_order_generic(
        &mut self,
        c: &'a CallExpression<'a>,
        g: &GenericFn<'a>,
        result: Ty,
    ) -> Ty {
        if result.is_opt() {
            return result;
        }
        let Ty::Fn(ft) = result.inner() else { return result };
        let ft = Arc::clone(ft);
        if ft.overloads.is_some()
            || ft.construct
            || ft.any
            || !matches!(ft.ret.inner(), Ty::Union(_) | Ty::Sum(_) | Ty::Unknown | Ty::Any)
        {
            return result;
        }
        let Some(ret_ann) = g.decl.return_type() else { return result };
        let mut ret_inner = &ret_ann.type_annotation;
        while let TSType::TSParenthesizedType(p) = ret_inner {
            ret_inner = &p.type_annotation;
        }
        let TSType::TSFunctionType(ret_fn) = ret_inner else { return result };
        if ret_fn.type_parameters.is_some() {
            return result;
        }
        let outer_names: Vec<String> = g.params.iter().map(|p| p.name.clone()).collect();
        let same_fn_shape = |param_fn: &TSFunctionType<'a>| -> bool {
            if param_fn.type_parameters.is_some()
                || param_fn.params.items.len() != ret_fn.params.items.len()
                || param_fn.params.rest.is_some()
                || ret_fn.params.rest.is_some()
            {
                return false;
            }
            let params_match = param_fn.params.items.iter().zip(&ret_fn.params.items).all(|(p, r)| {
                let (Some(pa), Some(ra)) = (p.type_annotation.as_ref(), r.type_annotation.as_ref()) else {
                    return false;
                };
                let (Some(pn), Some(rn)) = (
                    param_named(&pa.type_annotation, &outer_names),
                    param_named(&ra.type_annotation, &outer_names),
                ) else {
                    return false;
                };
                pn == rn
            });
            if !params_match {
                return false;
            }
            let Some(pr) = param_named(&param_fn.return_type.type_annotation, &outer_names) else {
                return false;
            };
            let Some(rr) = param_named(&ret_fn.return_type.type_annotation, &outer_names) else {
                return false;
            };
            pr == rr
        };
        for (param, arg) in g.decl.params().items.iter().zip(&c.arguments) {
            let Some(ann) = param.type_annotation.as_ref() else { continue };
            let mut param_inner = &ann.type_annotation;
            while let TSType::TSParenthesizedType(p) = param_inner {
                param_inner = &p.type_annotation;
            }
            let TSType::TSFunctionType(param_fn) = param_inner else { continue };
            if !same_fn_shape(param_fn) {
                continue;
            }
            let Some(arg_expr) = arg.as_expression() else { continue };
            let (tps, formal, ret_ty): (
                &'a TSTypeParameterDeclaration<'a>,
                &'a FormalParameters<'a>,
                &'a TSType<'a>,
            ) = match arg_expr.without_parentheses() {
                Expression::ArrowFunctionExpression(arrow) => {
                    let (Some(tps), Some(ret_ann)) =
                        (arrow.type_parameters.as_deref(), arrow.return_type.as_deref())
                    else {
                        continue;
                    };
                    (tps, &arrow.params, &ret_ann.type_annotation)
                }
                Expression::FunctionExpression(func) => {
                    let (Some(tps), Some(ret_ann)) =
                        (func.type_parameters.as_deref(), func.return_type.as_deref())
                    else {
                        continue;
                    };
                    (tps, &func.params, &ret_ann.type_annotation)
                }
                _ => continue,
            };
            if formal.items.len() != ft.params.len() || formal.rest.is_some() != ft.rest {
                continue;
            }
            let inner_params = type_params_of(tps);
            let inner_names: Vec<String> = inner_params.iter().map(|p| p.name.clone()).collect();
            if param_named(ret_ty, &inner_names).is_none() {
                continue;
            }
            let member = GenericMember {
                file: self.file,
                env: self.type_params.clone(),
                params: inner_params,
                formal,
                decl: Decl {
                    params: &formal.items,
                    rest: formal.rest.as_deref().and_then(rest_type),
                    ret: Some(ret_ty),
                },
            };
            if let Some(widest) = self.widest_signature(vec![(*ft).clone()]) {
                if let Some(set) = widest.overloads {
                    self.generic_sets.insert(set, vec![Some(member)]);
                }
                return Ty::Fn(Arc::new(widest));
            }
        }
        result
    }

    /// Parameters whose declared layout the argument merely contains, and the
    /// layout it actually has.
    ///
    /// `{ stdout, stderr }` and a `RunIO` share both fields and neither is at
    /// the other's offset, layout order being alphabetical: `RunIO` is
    /// `[finish, stderr, stdout, styles]`. A per-call compiler has to copy,
    /// which loses the value's identity. A whole-program one compiles the
    /// callee against the layout it was handed, and a parameter that is read
    /// and never stored costs nothing at run time for it.
    fn layout_overrides(
        &mut self,
        c: &'a CallExpression<'a>,
        g: &GenericFn<'a>,
        args: &HashMap<String, Ty>,
    ) -> Vec<(usize, Ty)> {
        let save = self.file;
        self.file = g.file;
        self.type_params.push(args.clone());
        let declared = self.param_types(g.decl.params());
        self.type_params.pop();
        self.file = save;

        self.param_overrides(c, &declared)
    }

    /// What one step of an iterable hands over, where the type alone decides.
    ///
    /// The `for...of` walk in `check.rs` is the full question, with the
    /// receiver's own members and the two symbols in it. This is the subset a
    /// parameter can be specialised on: a container whose element the type
    /// already names.
    pub(super) fn iterable_elem(&mut self, t: &Ty) -> Option<Ty> {
        match t.inner() {
            Ty::Array(e) | Ty::Set(e) | Ty::Gen(e, ..) | Ty::AsyncGen(e) | Ty::Iter(e) => Some((**e).clone()),
            Ty::ArrayMin(arr, _) => {
                let arr = (**arr).clone();
                self.iterable_elem(&arr)
            }
            Ty::OpenTuple(o) => {
                let arr = o.array.clone();
                self.iterable_elem(&arr)
            }
            Ty::Tuple(items) => {
                if items.is_empty() {
                    return Some(Ty::Never);
                }
                if items.len() == 1 {
                    return Some(items[0].clone());
                }
                let items: Vec<Ty> = items.iter().cloned().collect();
                let mut parts = super::UnionParts::default();
                for item in items {
                    self.collect_member(item, &mut parts);
                }
                Some(self.assemble_union(Span::default(), parts))
            }
            Ty::TypedArray(_) => Some(Ty::Num),
            Ty::Str => Some(Ty::Str),
            Ty::Map(k, v) => Some(Ty::tuple(vec![(**k).clone(), (**v).clone()])),
            Ty::SearchParams | Ty::Headers => Some(Ty::tuple(vec![Ty::Str, Ty::Str])),
            Ty::FormData(value) => Some(Ty::tuple(vec![Ty::Str, Ty::Sum(*value)])),
            Ty::MatchResult | Ty::TemplateStrings => Some(Ty::Str),
            Ty::Class(c) => self.a.iterator_method(c, false).map(|(_, e)| e).or_else(|| {
                let field = self
                    .a
                    .classes
                    .get(c)?
                    .field(super::ITERATOR)
                    .map(|(_, f)| f.ty.clone())
                    .or_else(|| self.a.proto_slot(c, super::ITERATOR).map(|(_, f)| f.ty))?;
                let Ty::Fn(f) = field.inner() else { return None };
                if f.min_args != 0 {
                    return None;
                }
                match f.ret.inner() {
                    Ty::Gen(e, ..) | Ty::Iter(e) => Some((**e).clone()),
                    Ty::Class(it) => self.a.protocol_element(it, false),
                    _ => None,
                }
            }),
            Ty::Shape(_) | Ty::Iface(_) | Ty::Fn(_) => {
                let iter = self.a.iterator_of(t)?;
                match iter.inner() {
                    Ty::Gen(e, ..) | Ty::Iter(e) => Some((**e).clone()),
                    Ty::Class(it) => self.a.protocol_element(it, false),
                    Ty::Shape(_) | Ty::Iface(_) => {
                        let proto = self.a.iteration_protocol(t)?;
                        if proto.yielded.is_empty() {
                            return None;
                        }
                        if proto.yielded.len() == 1 {
                            return Some(proto.yielded[0].clone());
                        }
                        let mut parts = super::UnionParts::default();
                        for y in proto.yielded {
                            self.collect_member(y, &mut parts);
                        }
                        Some(self.assemble_union(Span::default(), parts))
                    }
                    _ => None,
                }
            }
            _ => None,
        }
    }

    /// `iterable_elem` for a walk that cannot await a step.
    pub(super) fn sync_iterable_elem(&mut self, t: &Ty) -> Option<Ty> {
        if matches!(t.inner(), Ty::AsyncGen(_)) {
            return None;
        }
        self.iterable_elem(t)
    }

    /// What a union of iterables hands over, a member at a time: each member's
    /// element, joined, with an array that never holds anything adding none.
    /// `None` where a member is not iterable, `undefined` among them.
    pub(super) fn union_iterable_elem(&mut self, t: &Ty) -> Option<Ty> {
        if t.nullish().is_some() {
            return None;
        }
        let members = self.a.tagged_members(t.inner())?;
        let mut parts = super::UnionParts::default();
        let mut any = false;
        for m in &members {
            if matches!(m, Ty::Array(e) if **e == Ty::Never) {
                continue;
            }
            let e = match m {
                Ty::Tuple(items) => {
                    for item in items.iter() {
                        self.collect_member(item.clone(), &mut parts);
                    }
                    any = true;
                    continue;
                }
                other => self.iterable_elem(other)?,
            };
            self.collect_member(e, &mut parts);
            any = true;
        }
        any.then(|| self.assemble_union(Span::default(), parts))
    }

    /// The concrete iterable this argument is, where the parameter asks for
    /// any of them and the argument is not already one.
    ///
    /// `Iterable<T>` resolves to `Ty::Gen(T, ..)`, which is one shape: a parameter
    /// declared that way took a generator and refused the array, set, string
    /// and map that are every other thing `for...of` walks. The callee is
    /// specialised on what it was handed instead, which is the answer a
    /// whole-program compiler has and the same one a structural parameter
    /// already gets; a body reaching for something only a generator has is
    /// then a refusal in that body rather than a wrong answer here.
    fn iterable_override(&mut self, want: &Ty, got: &Ty) -> Option<Ty> {
        let Ty::Gen(elem, returned, sent) = want.inner() else { return None };
        // A generator whose type says nothing of what it returns or is sent,
        // `Generator<T>` with both at `any`, takes the generator it was
        // handed as it is: what its last step carries is then the value that
        // generator returns rather than an `any` nothing can be done with.
        if let Ty::Gen(_, got_returned, got_sent) = got.inner() {
            let loose = |t: &Ty| matches!(t, Ty::Any | Ty::Unknown);
            let differs = (loose(returned) && got_returned != returned) || (loose(sent) && got_sent != sent);
            return (differs && self.compatible(got, want)).then(|| got.inner().clone());
        }
        if matches!(got.inner(), Ty::AsyncGen(_)) {
            return None;
        }
        let step = self.iterable_elem(got)?;
        // `unknown` is what an erased parameter leaves behind, and every
        // element fits one, so the container decides on its own there.
        if **elem != Ty::Unknown && !self.compatible(&step, elem) {
            return None;
        }
        Some(got.inner().clone())
    }

    /// A non-generic callee compiled again against the layouts this call hands
    /// its structural parameters.
    ///
    /// The same answer `tc_generic_call` reaches through a type argument, for
    /// a function that has none. `None` where every argument already fits, so
    /// an ordinary call costs nothing.
    pub(super) fn specialise_plain(
        &mut self,
        c: &'a CallExpression<'a>,
        name: &str,
        sig: &FnSig,
    ) -> Option<String> {
        // The name a call writes is local; the declaration is filed under the
        // unique one the whole program shares, which is also what an import
        // resolves to.
        let key = self.fn_key(name)?.clone();
        self.specialise_keyed(c, key, sig)
    }

    /// The same, for a callee already known by the name the program shares:
    /// one reached through a module's namespace, `lib.names(project)`.
    pub(super) fn specialise_keyed(
        &mut self,
        c: &'a CallExpression<'a>,
        key: String,
        sig: &FnSig,
    ) -> Option<String> {
        let (decl, decl_file) = *self.plain_fns.get(&key)?;
        let over = self.param_overrides(c, &sig.params);
        if over.is_empty() {
            return None;
        }
        // The signature is the declaration's where there is one. Reading it
        // off the `.js` instead is reading a function whose annotations were
        // erased, which answers that every parameter needs one.
        let typed = decl
            .id
            .as_ref()
            .and_then(|id| self.typed_by_in(decl_file, id.name.as_str()));
        let g = match typed {
            Some((d, sig)) => GenericFn {
                file: d,
                name: key.clone(),
                params: Vec::new(),
                decl: GenericSyntax::Fn(sig),
                body: Some((decl_file, GenericSyntax::Fn(decl))),
                inner: Vec::new(),
            },
            None => GenericFn {
                file: decl_file,
                name: key.clone(),
                params: Vec::new(),
                decl: GenericSyntax::Fn(decl),
                body: None,
                inner: Vec::new(),
            },
        };
        self.instantiate_fn(&g, HashMap::default(), &over)
    }

    /// A call to a method that has type parameters of its own.
    ///
    /// A generic class is one class per set of arguments and a generic function
    /// one body per set. A method is neither: the class is already settled by
    /// the receiver and the parameters belong to the call, so what varies is
    /// one member of a class that otherwise stays as it is. Each set of
    /// arguments therefore becomes a member of its own under a mangled name,
    /// and `call_target` is what sends this call to it.
    ///
    /// Not in the vtable: a slot is one per member name and these are one per
    /// set of arguments. A call on a class whose subclasses declare the member
    /// again is dispatched by `generic_overrides` instead.
    pub(super) fn tc_generic_method_call(
        &mut self,
        c: &'a CallExpression<'a>,
        cname: &str,
        prop: &str,
        hint: Option<&Ty>,
    ) -> Option<Ty> {
        // Declared on the class or inherited from a base, whose instance is
        // the one that holds it: `Hono` takes `basePath` from `HonoBase`.
        let mut owner = Some(cname.to_string());
        let found = loop {
            let Some(c) = owner else { break None };
            if let Some(found) = self.generic_methods.get(&(c.clone(), prop.to_string())) {
                break Some((c, *found));
            }
            owner = self.a.classes.get(&c).and_then(|ci| ci.base.clone());
        };
        let (owner, (file, m)) = found?;
        let receiver = cname;
        let cname = owner.as_str();
        let f = &m.value;
        let ps = f.type_parameters.as_ref()?;
        let params = type_params_of(ps);
        // A hierarchy where nothing under the class declares the member again
        // reaches this body whatever the receiver turns out to be, so the
        // call goes to its instance directly, as a class with no subclass's
        // does.
        let overridden = self.a.class_order.iter().any(|d| {
            d != cname
                && Self::derives_from(&self.a, d, cname)
                && (self.generic_methods.contains_key(&(d.clone(), prop.to_string()))
                    || self.a.classes.get(d).is_some_and(|ci| ci.methods.contains_key(prop)))
        });
        // `super.on(...)` is the base's body and never dispatches.
        let through_super = matches!(c.callee.without_parentheses(), Expression::StaticMemberExpression(m) if matches!(m.object, Expression::Super(_)));
        let dispatches = overridden && !through_super && self.a.classes.get(cname).is_some_and(|ci| ci.polymorphic);
        let written: Vec<&'a TSType<'a>> = match &c.type_arguments {
            Some(a) => a.params.iter().collect(),
            None => Vec::new(),
        };
        // The declaration names the class's parameters as well as the
        // method's: `map<U>(f: (t: T) => U)` reads `T` from whichever
        // instantiation the receiver is, and only the instance knows it.
        let outer = self.class_args.get(cname).cloned().unwrap_or_default();
        self.caller_scope = Some(self.type_params.len());
        self.type_params.push(outer.clone());
        let args = self.read_type_args(
            CallSite { span: c.span, node: Some(c.node_id()) },
            prop,
            &params,
            file,
            &written,
            Decl {
                params: &f.params.items,
                rest: f.params.rest.as_ref().and_then(|r| rest_type(r)),
                ret: f.return_type.as_ref().map(|a| &a.type_annotation),
            },
            &c.arguments,
            hint,
        );
        self.type_params.pop();
        self.caller_scope = None;
        let args = args?;
        let targs: Vec<Ty> = params.iter().filter_map(|p| args.get(&p.name).cloned()).collect();
        let member = self.method_instance(cname, prop, file, m, outer, args)?;
        let sig = self.a.classes.get(cname)?.methods.get(&member)?.clone();
        self.a.call_target.insert((self.scope, c.node_id()), member);
        if dispatches {
            let targets = self.override_targets(c, cname, prop, &targs, &written, hint)?;
            self.a.generic_overrides.insert((self.scope, c.node_id()), targets);
        }
        let what = format!("`{cname}.{prop}`");
        let answered = self.tc_sig_call(c, &sig, &what);
        let own = Ty::Class(receiver.to_string());
        if super::decl::returns_this(f) && answered != own {
            self.record_narrow_result(c.node_id(), c.span, &answered, &own);
            return Some(own);
        }
        Some(answered)
    }

    /// Every class under `cname` that declares `prop` again, deepest first,
    /// and the member of its own a call at these type arguments reaches: the
    /// instance of its generic declaration at the same arguments by position,
    /// or the declaration itself where it takes none.
    fn override_targets(
        &mut self,
        c: &'a CallExpression<'a>,
        cname: &str,
        prop: &str,
        targs: &[Ty],
        written: &[&'a TSType<'a>],
        hint: Option<&Ty>,
    ) -> Option<Vec<(String, String)>> {
        let span = c.span;
        let declares = |me: &Self, d: &str| {
            if me.generic_methods.contains_key(&(d.to_string(), prop.to_string())) {
                return true;
            }
            let own = me.a.classes.get(d).and_then(|ci| ci.methods.get(prop)).map(|s| s.ll_name.clone());
            let base = me.a.classes.get(d).and_then(|ci| ci.base.clone());
            let inherited = base.and_then(|b| me.a.classes.get(&b).and_then(|ci| ci.methods.get(prop)).map(|s| s.ll_name.clone()));
            own.is_some() && own != inherited
        };
        let depth = |me: &Self, d: &str| {
            let mut n = 0;
            let mut at = me.a.classes.get(d).and_then(|ci| ci.base.clone());
            while let Some(b) = at {
                n += 1;
                at = me.a.classes.get(&b).and_then(|ci| ci.base.clone());
            }
            n
        };
        let mut found: Vec<String> = self.a.class_order.iter()
            .filter(|d| *d != cname && Self::derives_from(&self.a, d, cname) && declares(self, d))
            .cloned()
            .collect();
        found.sort_by_key(|d| std::cmp::Reverse(depth(self, d)));
        let mut out = Vec::new();
        for d in found {
            let member = match self.generic_methods.get(&(d.clone(), prop.to_string())).copied() {
                Some((dfile, dm)) => {
                    let dparams = type_params_of(dm.value.type_parameters.as_ref()?);
                    if dparams.len() != targs.len() {
                        self.err(span, format!(
                            "`{d}.{prop}` takes {} type parameters and the `{prop}` it overrides takes {}: \
                             a call through the base has no arguments to give the rest",
                            dparams.len(), targs.len()));
                        return None;
                    }
                    let outer = self.class_args.get(&d).cloned().unwrap_or_default();
                    // The override's own arguments read off this call, as the
                    // base's were: a parameter of its own may be inferred
                    // narrower than the base's is, `ev: E` the literal event
                    // where the base's bound is every name. Read quietly and
                    // recorded nowhere, the base's reading being the call's.
                    let quiet = std::mem::replace(&mut self.quiet, true);
                    self.caller_scope = Some(self.type_params.len());
                    self.type_params.push(outer.clone());
                    let inferred = self.read_type_args(
                        CallSite { span, node: None },
                        prop,
                        &dparams,
                        dfile,
                        written,
                        Decl {
                            params: &dm.value.params.items,
                            rest: dm.value.params.rest.as_ref().and_then(|r| rest_type(r)),
                            ret: dm.value.return_type.as_ref().map(|a| &a.type_annotation),
                        },
                        &c.arguments,
                        hint,
                    );
                    self.type_params.pop();
                    self.caller_scope = None;
                    self.quiet = quiet;
                    let args: HashMap<String, Ty> = inferred
                        .unwrap_or_else(|| dparams.iter().map(|p| p.name.clone()).zip(targs.iter().cloned()).collect());
                    self.method_instance(&d, prop, dfile, dm, outer, args)?
                }
                None => prop.to_string(),
            };
            out.push((d, member));
        }
        Some(out)
    }

    /// A call on the instance through a field holding an arrow with type
    /// parameters of its own, `c.json({ hello })`: the arrow typed again at
    /// the call's type arguments, in a scope of its own and taking the
    /// instance as its receiver, the way a generic method's instance is.
    /// Typed once at its bounds instead, the object literal was handed over
    /// as a record and written out by the JSON writer that reads one a key
    /// at a time.
    pub(super) fn tc_generic_receiver_field_call(
        &mut self,
        c: &'a CallExpression<'a>,
        cname: &str,
        prop: &str,
        hint: Option<&Ty>,
    ) -> Option<Ty> {
        // Found from the class's own syntax: a call may be typed before the
        // class body that settles whether the field is a receiver field, and
        // the builder takes this instance only where it is one.
        let owner = self.a.classes.get(cname)?.field_origins.get(prop).cloned().unwrap_or_else(|| cname.to_string());
        let (file, node, _) = self.a.class_declarations.get(&owner)?.clone();
        let class = self.graph.unit(file).class_at(node)?;
        let value = class.body.body.iter().find_map(|el| match el {
            ClassElement::PropertyDefinition(p) if !p.r#static && member_name(&self.a, &p.key).as_deref() == Some(prop) => p.value.as_ref(),
            _ => None,
        })?;
        let Expression::ArrowFunctionExpression(arrow) = value.without_parentheses() else { return None };
        if arrow.r#async {
            return None;
        }
        let params = type_params_of(arrow.type_parameters.as_ref()?);
        let written: Vec<&'a TSType<'a>> = match &c.type_arguments {
            Some(a) => a.params.iter().collect(),
            None => Vec::new(),
        };
        let outer = self.class_args.get(&owner).cloned().unwrap_or_default();
        self.caller_scope = Some(self.type_params.len());
        self.type_params.push(outer.clone());
        let args = self.read_type_args(
            CallSite { span: c.span, node: Some(c.node_id()) },
            prop,
            &params,
            file,
            &written,
            Decl {
                params: &arrow.params.items,
                rest: arrow.params.rest.as_ref().and_then(|r| rest_type(r)),
                ret: arrow.return_type.as_ref().map(|a| &a.type_annotation),
            },
            &c.arguments,
            hint,
        );
        self.type_params.pop();
        self.caller_scope = None;
        let args = args?;
        let targs: Vec<Ty> = params.iter().filter_map(|p| args.get(&p.name).cloned()).collect();
        let key = (owner.clone(), prop.to_string(), targs);
        let (scope, ft) = match self.receiver_instances.get(&key) {
            Some(known) => known.clone(),
            None => {
                let Ty::Fn(declared) = self.a.classes.get(&owner)?.field(prop)?.1.ty.clone() else { return None };
                let body = GenericSyntax::Arrow(arrow).body()?;
                let (outer_scope, outer_file) = (self.scope, self.file);
                let scope = self.fresh_scope();
                // What a call back into the same instance from inside its own
                // body reaches while that body is being typed.
                self.receiver_instances.insert(key.clone(), (scope, (*declared).clone()));
                self.scope = scope;
                self.file = file;
                self.type_params.push(outer);
                self.type_params.push(args);
                let class = self.cur_class.replace(owner.clone());
                let elsewhere = std::mem::replace(&mut self.runs_elsewhere, true);
                let t = self.tc_lambda(
                    arrow.node_id(),
                    &arrow.params,
                    body,
                    arrow.return_type.as_deref(),
                    arrow.r#async,
                    None,
                    crate::ty::FunctionKind::Arrow,
                    Some(Ty::Class(owner.clone())),
                );
                self.runs_elsewhere = elsewhere;
                self.cur_class = class;
                self.type_params.pop();
                self.type_params.pop();
                self.scope = outer_scope;
                self.file = outer_file;
                let closed = self.a.lambdas.get(&(scope, arrow.node_id())).is_some_and(|l| l.captures.is_empty() && !l.captures_arguments);
                let Ty::Fn(ft) = t else {
                    self.receiver_instances.remove(&key);
                    return None;
                };
                // A call still reaches whatever the field holds once a
                // program stores a function over it, through the signature
                // at the bounds, so the instance is only taken where every
                // value it passes or answers converts to that one: the same
                // type, or a parameter the bounds left `unknown`.
                let fits = (ft.ret == declared.ret || matches!((ft.ret.inner(), declared.ret.inner()), (Ty::Tuple(_), Ty::Tuple(_))))
                    && ft.params.len() == declared.params.len()
                    && ft.params.iter().zip(&declared.params).all(|(got, erased)| got == erased || *erased.inner() == Ty::Unknown);
                if !closed || !fits {
                    self.receiver_instances.remove(&key);
                    return None;
                }
                let ft = Arc::unwrap_or_clone(ft);
                self.receiver_instances.insert(key, (scope, ft.clone()));
                self.a.receiver_field_instances.entry((owner, prop.to_string())).or_default().push(scope);
                self.local_instance_arrows.push((file, scope, value));
                (scope, ft)
            }
        };
        self.a.receiver_field_calls.insert(
            (self.scope, c.node_id()),
            super::LocalCall { scope, node: arrow.node_id(), sig: ft.clone() },
        );
        let what = format!("`{prop}`");
        self.tc_call_args_rest(c, &ft.params, ft.min_args, ft.rest, &what);
        Some(ft.ret.clone())
    }

    /// One member of a generic method per set of type arguments, under a
    /// mangled name, its body queued to be typed in a scope of its own.
    fn method_instance(
        &mut self,
        cname: &str,
        prop: &str,
        file: FileId,
        m: &'a MethodDefinition<'a>,
        outer: HashMap<String, Ty>,
        args: HashMap<String, Ty>,
    ) -> Option<String> {
        let f = &m.value;
        let targs: Vec<Ty> = type_params_of(f.type_parameters.as_ref()?)
            .iter()
            .filter_map(|p| args.get(&p.name).cloned())
            .collect();
        let id = (cname.to_string(), prop.to_string(), targs.clone());
        Some(match self.method_instances.get(&id) {
            Some(k) => k.clone(),
            None => {
                let mangled = format!(
                    "{prop}${}",
                    targs
                        .iter()
                        .map(|t| sanitise_name(&self.stable_spelling(t)))
                        .collect::<Vec<_>>()
                        .join(".")
                );
                self.method_instances.insert(id, mangled.clone());
                let save_file = self.file;
                self.file = file;
                let defining = self.defining_class.replace(cname.to_string());
                self.type_params.push(outer.clone());
                self.type_params.push(args.clone());
                if !m.r#static {
                    self.this_sym.push(Ty::Class(cname.to_string()));
                }
                let mparams = self.param_types(&f.params);
                let declared = match &f.return_type {
                    Some(a) => self.resolve(&a.type_annotation),
                    None => Ty::Void,
                };
                let predicate = self.predicate_of(f.return_type.as_deref(), &f.params);
                if !m.r#static {
                    self.this_sym.pop();
                }
                self.type_params.pop();
                self.type_params.pop();
                self.defining_class = defining;
                self.file = save_file;
                // What it hands over, off the return type it declared, which
                // is the same question `decl.rs` asks of every generator that
                // is not generic. Hardcoding `Ty::Void` here made an
                // instantiated `AsyncGenerator<T>` hand over nothing:
                // `for await (const x of g("tick"))` bound `x` to a `void`.
                let (yields, returned, sent) = self.yields_of(&declared, f.generator, f.r#async, m.span);
                let ret = if f.generator {
                    returned
                } else {
                    super::decl::unwrap_async(declared, f.r#async)
                };
                let n = mparams.len();
                let args_use = GenericSyntax::Fn(f).arguments_use();
                let sig = FnSig {
                    function_kind: if f.generator { crate::ty::FunctionKind::Generator } else { crate::ty::FunctionKind::NonConstructor },
                    reads_arguments: args_use != super::ArgumentsUse::None,
                    arguments_length_only: args_use == super::ArgumentsUse::LengthOnly,
                    min_args: super::decl::required_args(&f.params),
                    rest: f.params.rest.is_some(),
                    is_async: f.r#async,
                    is_generator: f.generator,
                    yields,
                    sent,
                    ll_name: format!(
                        "@ts.{cname}.{}",
                        crate::infer::symbolic(&mangled)
                    ),
                    params: mparams,
                    ret,
                    param_repr: vec![Repr::Int; n],
                    ret_repr: Repr::Int,
                    receiver: None, properties: None, predicate,
                }.with_argument_tail();
                self.a.classes.get_mut(cname)?.methods.insert(mangled.clone(), sig);
                // Every instantiation is a body the class walk never reaches,
                // the member having no name in the declaration, so each is
                // typed and emitted from its own scope.
                let scope = self.fresh_scope();
                self.a.method_instances.push(crate::infer::MethodInstance {
                    file,
                    node: m.node_id(),
                    scope,
                    class: cname.to_string(),
                    member: mangled.clone(),
                });
                let mut scoped = outer;
                scoped.extend(args);
                self.pending_methods.push((
                    cname.to_string(),
                    mangled.clone(),
                    scoped,
                    scope,
                    file,
                    m,
                ));
                mangled
            }
        })
    }

    /// Every generic method of a class that takes part in no hierarchy and
    /// implements an interface, made
    /// once more at its type parameters' bounds, which `bound_methods` files
    /// under the name it was written as. That is the member an interface reads: `getRef:
    /// <A>(ref: Reference<A>) => A` is one entry in a view's table, which a
    /// call through the view reaches with the bounds, so a class declaring
    /// `getRef<X>` satisfies it. A call on the class itself still reads the
    /// type arguments off the call and reaches an instance of its own.
    pub(super) fn bound_method_instances(&mut self) {
        let mut keys: Vec<(String, String)> = self.generic_methods.keys().cloned().collect();
        keys.sort();
        for (cname, prop) in keys {
            self.bound_method_instance(&cname, &prop);
        }
    }

    pub(super) fn bound_method_instances_for(&mut self, cname: &str) {
        let mut props: Vec<String> = self
            .generic_methods
            .keys()
            .filter(|(c, _)| c == cname)
            .map(|(_, p)| p.clone())
            .collect();
        props.sort();
        for prop in props {
            self.bound_method_instance(cname, &prop);
        }
    }

    fn bound_method_instance(&mut self, cname: &str, prop: &str) {
        if self.a.bound_methods.contains_key(&(cname.to_string(), prop.to_string())) {
            return;
        }
        let Some(ci) = self.a.classes.get(cname) else { return };
        if ci.polymorphic || ci.methods.contains_key(prop) {
            return;
        }
        // Only a class that says it implements something is read
        // through a view by declaration, and a body instantiated at
        // bounds no call asked for may not compile at them.
        let implements = self
            .a
            .class_declarations
            .get(cname)
            .and_then(|(f, node, _)| self.graph.unit(*f).class_at(*node))
            .is_some_and(|c| !c.implements.is_empty());
        if !implements {
            return;
        }
        let Some(&(file, m)) = self.generic_methods.get(&(cname.to_string(), prop.to_string())) else {
            return;
        };
        let Some(ps) = m.value.type_parameters.as_ref() else { return };
        let params = type_params_of(ps);
        let outer = self.class_args.get(cname).cloned().unwrap_or_default();
        let save = self.file;
        let save_params = std::mem::take(&mut self.type_params);
        self.file = file;
        self.type_params.push(outer.clone());
        let mut args: HashMap<String, Ty> = HashMap::default();
        for p in &params {
            let t = match p.constraint {
                Some(c) => {
                    let quiet = std::mem::replace(&mut self.quiet, true);
                    self.in_type_param_constraint += 1;
                    let t = self.resolve(c);
                    self.in_type_param_constraint -= 1;
                    self.quiet = quiet;
                    t
                }
                None => Ty::Unknown,
            };
            args.insert(p.name.clone(), if t == Ty::Error { Ty::Unknown } else { t });
        }
        self.type_params.pop();
        self.type_params = save_params;
        self.file = save;
        if let Some(member) = self.method_instance(cname, prop, file, m, outer, args) {
            self.a.bound_methods.insert((cname.to_string(), prop.to_string()), member);
        }
    }

    /// Each queued generic method body, typed under the scope it was
    /// instantiated in.
    pub(super) fn drain_methods(&mut self) {
        let mut guard = 0;
        while let Some((cname, member, args, scope, file, m)) = self.pending_methods.pop() {
            guard += 1;
            if guard > 4096 {
                self.err(m.span, format!("`{cname}.{member}` instantiates itself without end"));
                return;
            }
            let Some(sig) = self.a.classes.get(&cname).and_then(|ci| ci.methods.get(&member))
            else {
                continue;
            };
            let sig = sig.clone();
            let save_file = self.file;
            let save_scope = self.scope;
            self.file = file;
            self.scope = scope;
            self.type_params.push(args);
            self.tc_method_body(m, &cname, &member, &sig);
            self.type_params.pop();
            self.scope = save_scope;
            self.file = save_file;
        }
    }

    /// Whether every field the wanted layout names is in this one, at the same
    /// type. The offsets are not shared, which is the whole reason the callee
    /// is compiled again rather than the value being converted.
    /// The parameters a call hands a value of another layout than declared,
    /// and the type the callee is compiled against for each.
    ///
    /// `{ stdout, stderr }` and a `RunIO` share both fields and neither is at
    /// the other's offset, layout order being alphabetical. A per-call
    /// compiler has to copy, which loses the value's identity; a whole-program
    /// one compiles the callee against what it was handed, and a parameter
    /// the body only reads costs nothing for it. The same holds inside a
    /// container: `Workspace[]` handed to `{ path, name }[]` is a body that
    /// walks `Workspace`s, and a body that stores a narrower value into one is
    /// a refusal in that body rather than a wrong answer here.
    fn holds_layout_top(&self, t: &Ty) -> bool {
        match t.inner() {
            Ty::Shape(_) | Ty::Union(_) | Ty::Gen(..) => true,
            Ty::Sum(i) => self.a.sums.get(*i as usize).is_some_and(|s| {
                s.members.iter().any(|m| {
                    matches!(m.inner(), Ty::Array(_) | Ty::Tuple(_) | Ty::Set(_) | Ty::Map(..))
                })
            }),
            Ty::Array(e) | Ty::Set(e) => holds_layout(e),
            Ty::Map(_, v) => holds_layout(v),
            Ty::Tuple(items) => items.iter().any(holds_layout),
            _ => false,
        }
    }

    pub(super) fn param_overrides(&mut self, c: &'a CallExpression<'a>, params: &[Ty]) -> Vec<(usize, Ty)> {
        if self.probing || self.quiet {
            return Vec::new();
        }
        let mut out = Vec::new();
        for (i, want) in params.iter().enumerate() {
            // An argument left off says nothing about the layout.
            let Some(e) = c.arguments.get(i).and_then(|a| a.as_expression()) else { continue };
            // An object literal (or bare `new Map()` / `new Set()` without type
            // arguments) has no layout until its position gives it one, so the
            // hint builds it at the parameter's.
            if matches!(e.without_parentheses(), Expression::ObjectExpression(_))
                || matches!(
                    e.without_parentheses(),
                    Expression::NewExpression(n)
                        if n.type_arguments.is_none()
                            && matches!(n.callee.without_parentheses(), Expression::Identifier(id) if matches!(id.name.as_str(), "Map" | "Set"))
                )
                || !self.holds_layout_top(want)
            {
                continue;
            }
            // Quietly, and at no hint: this is a question about the type the
            // argument already has, and `tc_sig_call` types it for real once
            // the body has been picked.
            let prev = self.quiet_errors;
            let quiet = std::mem::replace(&mut self.quiet, true);
            let got = self.tc_expr(e, None);
            self.quiet = quiet;
            if self.quiet_errors > prev || got.refused() {
                continue;
            }
            if let Some(with) = self.iterable_override(want, &got) {
                out.push((i, with));
                continue;
            }
            // An array literal is built at the parameter's element type too.
            if matches!(e, Expression::ArrayExpression(_)) || self.compatible(&got, want) {
                continue;
            }
            if let Some(with) = self.layout_override(want, &got, 0) {
                out.push((i, with));
            }
        }
        out
    }

    /// `got` where it holds `want`'s layouts at different ones, at any depth
    /// of array, tuple, set and map, or `None` where it does not. An element
    /// declared `unknown` takes whatever the argument holds.
    pub(super) fn layout_override(&mut self, want: &Ty, got: &Ty, depth: u32) -> Option<Ty> {
        if depth > 8 {
            return None;
        }
        let (w, g) = (want.inner(), got.inner());
        if got.is_opt() && !want.is_opt() {
            return None;
        }
        let present = match (w, g) {
            _ if w == g => return None,
            (Ty::Shape(_), _) if self.contains_layout(g, w) => g.clone(),
            // A record where every member the parameter declares is optional
            // and takes what the record holds: the body reads each by its
            // name off the record, where a layout would have wanted them
            // copied out.
            (Ty::Shape(wi), Ty::Dict(held)) if self.record_serves(*wi, held) => g.clone(),
            // A union told apart by the same member, each of whose members
            // is the declared one of that name with more in it: a question
            // carrying its number handed to what answers the question.
            (Ty::Union(wu), Ty::Union(gu)) if self.contains_union(*gu, *wu) => g.clone(),
            (Ty::Unknown, _) if depth > 0 && !g.is_opt() => g.clone(),
            // A `Function` element takes the closure, or the union of them,
            // it holds: what the body calls is then the function it was
            // handed, where a `Function` would have been one the call can
            // only check its arguments against at run time.
            (Ty::Fn(f), Ty::Fn(_) | Ty::Sum(_))
                if depth > 0
                    && **f == crate::ty::FnTy::any_fn()
                    && self.a.tagged_members(g).unwrap_or_else(|| vec![g.clone()]).iter().all(|m| matches!(m, Ty::Fn(_))) =>
            {
                g.clone()
            }
            // A union of containers handed one or several of them, each
            // member of the argument's taken by one of the declared ones. A
            // plain value is converted into a union where it is handed over,
            // so at the top only containers ask for a body of their own.
            (Ty::Sum(_), _) => self.union_override(w, g, depth)?,
            (Ty::Array(we), Ty::Array(ge)) => Ty::Array(Arc::new(self.element_override(we, ge, depth)?)),
            (Ty::Set(we), Ty::Set(ge)) => Ty::Set(Arc::new(self.element_override(we, ge, depth)?)),
            (Ty::Dict(we), Ty::Dict(ge)) => Ty::Dict(Arc::new(self.element_override(we, ge, depth)?)),
            (Ty::Map(wk, wv), Ty::Map(gk, gv)) if wk == gk => {
                Ty::Map(Arc::clone(gk), Arc::new(self.element_override(wv, gv, depth)?))
            }
            (Ty::Tuple(ws), Ty::Tuple(gs)) if ws.len() == gs.len() => {
                let mut items = Vec::with_capacity(ws.len());
                let mut changed = false;
                for (we, ge) in ws.iter().zip(gs.iter()) {
                    if we == ge {
                        items.push(we.clone());
                    } else {
                        items.push(self.element_override(we, ge, depth)?);
                        changed = true;
                    }
                }
                if !changed {
                    return None;
                }
                Ty::tuple(items)
            }
            _ => return None,
        };
        Some(match want.nullish() {
            Some(n) => present.opt_with(n),
            None => present,
        })
    }

    /// The argument's union, where each of its members is one of the
    /// declared union's, or holds one's layouts at different ones.
    fn union_override(&mut self, want: &Ty, got: &Ty, depth: u32) -> Option<Ty> {
        let declared = self.a.tagged_members(want)?;
        let held = match got {
            Ty::Sum(_) => self.a.tagged_members(got)?,
            other => vec![other.clone()],
        };
        let container = |t: &Ty| matches!(t, Ty::Array(_) | Ty::Tuple(_) | Ty::Set(_) | Ty::Map(..));
        if depth == 0 && !held.iter().any(container) {
            return None;
        }
        let mut changed = false;
        for member in &held {
            if declared.contains(member) {
                continue;
            }
            // An element held as `unknown` fits a declared one only by being
            // tested where it is read, which a body compiled over it would
            // not do.
            if member.any_part(&mut |t| matches!(t, Ty::Unknown | Ty::Any)) {
                return None;
            }
            if !declared.iter().any(|d| self.layout_override(d, member, depth + 1).is_some()) {
                return None;
            }
            changed = true;
        }
        changed.then(|| got.clone())
    }

    /// One element's override, or the argument's own element where it
    /// already fits the declared one.
    fn element_override(&mut self, want: &Ty, got: &Ty, depth: u32) -> Option<Ty> {
        if got.any_part(&mut |t| matches!(t, Ty::Unknown | Ty::Any)) {
            return None;
        }
        if want == got {
            return Some(want.clone());
        }
        if let Some(t) = self.layout_override(want, got, depth + 1) {
            return Some(t);
        }
        self.compatible(got, want).then(|| got.clone())
    }

    fn record_serves(&mut self, want: u32, held: &Ty) -> bool {
        // A record of anything says nothing of what each property holds, so
        // it is read into the layout where it is handed over, each property
        // asked what it is, rather than the callee being compiled over it.
        if matches!(held, Ty::Any | Ty::Unknown) {
            return false;
        }
        let fields = self.a.shapes[want as usize].fields.clone();
        !fields.is_empty()
            && !self.a.shapes[want as usize].iface
            && fields.iter().all(|f| (f.optional || f.ty.is_opt()) && self.compatible(held, f.ty.inner()))
    }

    fn contains_union(&mut self, got: u32, want: u32) -> bool {
        let (from, to) = (self.a.unions[got as usize].clone(), self.a.unions[want as usize].clone());
        from.tag == to.tag
            && from.numeric == to.numeric
            && !from.members.is_empty()
            && from.members.iter().all(|(literal, member)| {
                let Some(target) = to.member_of(literal) else { return false };
                let (held, declared) = (self.a.member_ty(member), self.a.member_ty(&target));
                held == declared || self.contains_layout(&held, &declared)
            })
    }

    fn contains_layout(&mut self, got: &Ty, want: &Ty) -> bool {
        let Ty::Shape(w) = want.inner() else { return false };
        let wf = match self.a.shapes.get(*w as usize) {
            Some(s) => s.fields.clone(),
            None => return false,
        };
        // A builtin or a class reaching a layout of what it carries, a
        // `Response` handed to `{ headers: { get(name): string | null } }`:
        // the body compiled for the value reads the properties it has,
        // where a layout would have needed them copied out at offsets.
        let required = || wf.iter().filter(|f| !f.ty.is_opt());
        if crate::ty::builtin(got.inner()).is_some() {
            return !wf.is_empty() && required().all(|f| crate::api::property_on(got.inner(), &f.name).is_some());
        }
        if let Ty::Class(c) = got.inner() {
            let Some(ci) = self.a.classes.get(c) else { return false };
            return !wf.is_empty() && required().all(|f| ci.field(&f.name).is_some() || ci.getters.contains_key(&f.name));
        }
        let Ty::Shape(gi) = got.inner() else { return false };
        let gf = match self.a.shapes.get(*gi as usize) {
            Some(s) => s.fields.clone(),
            None => return false,
        };
        // By name rather than by type: specialising is what happens *because*
        // the types differ, so requiring them to agree first would refuse
        // exactly the calls this exists for. `runMain(command)` is the shape,
        // where the parameter is declared `CommandDef<any>` and the argument
        // is one instantiation of it. What the body then makes of the layout
        // is checked when the body is checked, and reported there.
        //
        // A member the parameter declares optional need not be there: `Bin`
        // handed to a `Part` that also declares `name?`. The body is then the
        // one that has to do without it, and says so if it reads it.
        let held = |f: &Field| gf.iter().any(|h| h.name == f.name);
        wf.iter().any(held) && wf.iter().all(|f| held(f) || f.optional || f.ty.is_opt())
    }

    /// What each type parameter is at this call site.
    ///
    /// Written arguments win. What is left is read off the values: a parameter
    /// declared as the type variable itself is whatever was passed, and one
    /// declared as a generic type is matched field by field against what the
    /// argument turned out to be. A parameter nothing settles is an error
    /// naming it, rather than a guess that compiles a body for the wrong type.
    fn type_args_for(
        &mut self,
        c: &'a CallExpression<'a>,
        g: &GenericFn<'a>,
        hint: Option<&Ty>,
    ) -> Option<HashMap<String, Ty>> {
        let written: Vec<&'a TSType<'a>> = match &c.type_arguments {
            Some(a) => a.params.iter().collect(),
            None => Vec::new(),
        };
        self.read_type_args(
            CallSite { span: c.span, node: Some(c.node_id()) },
            &g.name,
            &g.params,
            g.file,
            &written,
            Decl {
                params: &g.decl.params().items,
                rest: g.decl.params().rest.as_ref().and_then(|r| rest_type(r)),
                ret: g.decl.return_type().map(|a| &a.type_annotation),
            },
            &c.arguments,
            hint,
        )
    }

    /// What each type parameter is, from what was written and what was passed.
    ///
    /// One place for a call and for a `new`: a constructor's parameters say
    /// where a class's arguments appear exactly as a function's do, and a
    /// class that reads them differently would be a second rule for the same
    /// question.
    pub(super) fn read_type_args(
        &mut self,
        site: CallSite,
        gname: &str,
        gparams: &[TypeParam<'a>],
        gfile: FileId,
        written: &[&'a TSType<'a>],
        decl: Decl<'a>,
        arguments: &'a [Argument<'a>],
        ctx: Option<&Ty>,
    ) -> Option<HashMap<String, Ty>> {
        let Decl { params: decl_params, rest: decl_rest, ret: decl_ret } = decl;
        let CallSite { span, node: call } = site;
        let mut out: HashMap<String, Ty> = HashMap::default();
        for (p, w) in gparams.iter().zip(written) {
            let t = self.resolve(w);
            out.insert(p.name.clone(), t);
        }
        let g_params = gparams;
        let g_name = gname;
        let g_file = gfile;
        let mut ret_hints: HashMap<String, Ty> = HashMap::default();
        if out.len() < g_params.len()
            && let (Some(ret), Some(want)) = (decl_ret, ctx)
            && !want.refused()
        {
            let names: Vec<String> = g_params.iter().map(|p| p.name.clone()).collect();
            let want = want.inner().clone();
            let quiet = std::mem::replace(&mut self.quiet, true);
            self.unify_decl_ty(g_file, ret, &want, &names, &mut ret_hints);
            self.quiet = quiet;
        }
        // What the check stage inferred for the call: tsc's inference over
        // the same call, the arguments, a function argument's return and the
        // position the call sits in.
        let mut checked_nevers: HashSet<String> = HashSet::default();
        if out.len() < g_params.len()
            && let Some(call) = call
        {
            let callee = self.caller_scope.take().map(|depth| self.type_params.split_off(depth.min(self.type_params.len())));
            let checked = self.checked_type_arguments(span, call);
            if let Some(callee) = callee {
                self.type_params.extend(callee);
            }
            let ret_hint_missing_from_checked = ret_hints.iter().any(|(k, rh)| {
                !rh.refused()
                    && !matches!(rh.inner(), Ty::Unknown | Ty::Any | Ty::Never)
                    && checked
                        .iter()
                        .find(|(ck, _)| ck == k)
                        .is_none_or(|(_, ct)| *ct == Ty::Never || !self.compatible(ct, rh))
            });
            for (name, t) in checked {
                let Some(tp) = g_params.iter().find(|p| p.name == name) else { continue };
                if out.contains_key(&name) {
                    continue;
                }
                if t == Ty::Never {
                    if tp.default.is_none() && !ret_hint_missing_from_checked {
                        checked_nevers.insert(name);
                    }
                    continue;
                }
                // Check whether a bare `param: P` argument disagrees with the
                // checker's inferred type argument:
                // 1) For `dual(n, body)` (intersection return `DataLast & DataFirst`),
                //    prefer the explicitly-annotated callback's own signature over
                //    an overloaded contextual signature picked by the checker.
                // 2) For an unconstrained `P` (e.g. `Result.succeed(e)`), do not
                //    force a structural narrowing `{ _tag: unknown }` onto an
                //    argument infer holds as `{}` / `unknown`.
                let is_bare_param = |param: &FormalParameter<'a>| {
                    param.type_annotation.as_ref().is_some_and(|ann| {
                        matches!(
                            &ann.type_annotation,
                            TSType::TSTypeReference(r)
                                if r.type_arguments.is_none()
                                    && matches!(&r.type_name, TSTypeName::IdentifierReference(id) if id.name.as_str() == name.as_str())
                        )
                    })
                };
                let ret_hint_disagrees = ret_hints.get(&name).is_some_and(|rh| {
                    !rh.refused()
                        && !matches!(rh.inner(), Ty::Unknown | Ty::Any | Ty::Never)
                        && !self.compatible(&t, rh)
                        && !decl_params.iter().enumerate().any(|(idx, param)| {
                            if !is_bare_param(param) {
                                return false;
                            }
                            let Some(arg_expr) = arguments.get(idx).and_then(|a| a.as_expression()) else {
                                return false;
                            };
                            let prev = self.quiet_errors;
                            let quiet = std::mem::replace(&mut self.quiet, true);
                            let arg_ty = self.tc_expr(arg_expr, None);
                            self.quiet = quiet;
                            self.quiet_errors == prev
                                && !arg_ty.refused()
                                && self.compatible(&arg_ty, &t)
                                && !self.compatible(&arg_ty, rh)
                        })
                });
                let skip_checked = ret_hint_disagrees
                    || decl_params.iter().enumerate().any(|(idx, param)| {
                    if !is_bare_param(param) {
                        return false;
                    }
                    let Some(arg_expr) = arguments.get(idx).and_then(|a| a.as_expression()) else {
                        return false;
                    };
                    let inner_arg = arg_expr.without_parentheses();
                    let is_annotated_fn = match inner_arg {
                        Expression::ArrowFunctionExpression(a) => {
                            a.params.items.iter().all(|p| p.type_annotation.is_some())
                                && a.params.rest.as_ref().is_none_or(|r| r.type_annotation.is_some())
                        }
                        Expression::FunctionExpression(f) => {
                            f.params.items.iter().all(|p| p.type_annotation.is_some())
                                && f.params.rest.as_ref().is_none_or(|r| r.type_annotation.is_some())
                        }
                        _ => false,
                    };
                    if is_annotated_fn
                        && matches!(t.inner(), Ty::Fn(_))
                        && matches!(decl_ret, Some(TSType::TSIntersectionType(_)))
                    {
                        let prev = self.quiet_errors;
                        let quiet = std::mem::replace(&mut self.quiet, true);
                        let arg_ty = self.tc_expr(arg_expr, None);
                        self.quiet = quiet;
                        return self.quiet_errors == prev
                            && !arg_ty.refused()
                            && matches!(arg_ty.inner(), Ty::Fn(_))
                            && arg_ty.inner() != t.inner();
                    }
                    if matches!(inner_arg, Expression::ArrayExpression(_))
                        && let Some(rh) = ret_hints.get(&name)
                        && matches!(rh.inner(), Ty::Tuple(_) | Ty::OpenTuple(_))
                        && !self.compatible(&t, rh)
                    {
                        return true;
                    }
                    if tp.constraint.is_none()
                        && matches!(t.inner(), Ty::Shape(_) | Ty::Iface(_))
                        && !matches!(
                            inner_arg,
                            Expression::ObjectExpression(_)
                                | Expression::ArrayExpression(_)
                                | Expression::ArrowFunctionExpression(_)
                                | Expression::FunctionExpression(_)
                        )
                    {
                        let prev = self.quiet_errors;
                        let quiet = std::mem::replace(&mut self.quiet, true);
                        let arg_ty = self.tc_expr(arg_expr, None);
                        self.quiet = quiet;
                        let is_wide = matches!(arg_ty.inner(), Ty::Unknown)
                            || matches!(arg_ty.inner(), Ty::Sum(s) if self.a.sums[*s as usize].members == crate::ty::non_nullish_members());
                        return self.quiet_errors == prev
                            && !arg_ty.refused()
                            && is_wide
                            && !self.compatible(&arg_ty, &t);
                    }
                    false
                });
                if !skip_checked {
                    out.insert(name, t);
                }
            }
        }
        if out.len() < g_params.len() {
            let names: Vec<String> = g_params.iter().map(|p| p.name.clone()).collect();
            // `<const T>` asks that what is read here keeps the literal types
            // the value was written with. It is a property of the parameter
            // rather than of the position, and every parameter of one call is
            // read in one pass, so the whole pass is under it where any
            // parameter still to be settled is `const`.
            let want_const = g_params
                .iter()
                .any(|p| p.is_const && !out.contains_key(&p.name));
            // Quietly: this pass is working out what `T` is, and `tc_sig_call`
            // types every argument again against the parameter it settled on.
            // Reporting from both said the same thing twice.
            let quiet = std::mem::replace(&mut self.quiet, true);
            let saved = std::mem::replace(&mut self.const_ctx, want_const);
            // What a `const` parameter's constraint says each entry is. The
            // value read for it keeps its literal types and takes that layout,
            // which is what makes `{ type: "number" }` both a `"number"` for
            // the mapped type over it and an `ArgDef` for the code that walks
            // the record.
            let mut entry: HashMap<String, Ty> = HashMap::default();
            for p in g_params {
                if !p.is_const || out.contains_key(&p.name) {
                    continue;
                }
                let Some(cst) = p.constraint else { continue };
                let save = self.file;
                self.file = g_file;
                self.in_type_param_constraint += 1;
                let t = self.resolve(cst);
                self.in_type_param_constraint -= 1;
                self.file = save;
                if matches!(t.inner(), Ty::Dict(_)) {
                    entry.insert(p.name.clone(), t.clone());
                }
            }
            let hints = UnifyHints { decl_file: g_file, entry: &entry, ret_hints: &ret_hints, g_params };
            for (i, param) in decl_params.iter().enumerate() {
                let Some(ann) = param.type_annotation.as_ref() else { continue };
                let Some(arg) = arguments.get(i).and_then(|a| a.as_expression()) else {
                    continue;
                };
                self.unify_arg(
                    &ann.type_annotation,
                    arg,
                    &names,
                    &hints,
                    &mut out,
                );
            }
            // `f<A>(...xs: Array<A>)`, where the arguments past the declared
            // ones are the elements. The element type is what names the
            // parameter, and reading only `items` left `rest(1, 2, 3)` as
            // "cannot tell what `A` is" for every variadic generic there is.
            // The first element decides, so a call mixing two types is refused
            // here rather than widened to the union `tsc` infers, which is the
            // direction that never accepts what `tsc` rejects.
            if let Some(elem) = decl_rest.and_then(rest_element) {
                for arg in arguments.iter().skip(decl_params.len()) {
                    let Some(e) = arg.as_expression() else { continue };
                    self.unify_arg(elem, e, &names, &hints, &mut out);
                }
            }
            self.const_ctx = saved;
            self.quiet = quiet;
        }
        // What the position the call sits in says, where the arguments left a
        // parameter unsettled. `none()` takes no argument at all and Effect
        // writes it wherever an `Option<A>` is wanted, so the return type is
        // the only thing that can say what `A` is; without this it fell to the
        // declared default and every `Option<never>` so made was a second
        // union with a layout of its own.
        //
        // After the arguments and before the default, which is the order
        // TypeScript infers in: it makes the same inference at a priority
        // below every other one, so an argument that says something wins and
        // a default is what is left when nothing did.
        if out.len() < g_params.len()
            && let (Some(ret), Some(want)) = (decl_ret, ctx)
            && !want.refused()
        {
            let names: Vec<String> = g_params.iter().map(|p| p.name.clone()).collect();
            let want = want.inner().clone();
            let quiet = std::mem::replace(&mut self.quiet, true);
            self.unify_decl_ty(g_file, ret, &want, &names, &mut out);
            self.quiet = quiet;
        }
        for p in g_params {
            if !out.contains_key(&p.name)
                && p.default.is_none()
                && checked_nevers.contains(&p.name)
            {
                out.insert(p.name.clone(), Ty::Never);
            }
        }
        self.defaulted_args.clear();
        for p in g_params {
            if out.contains_key(&p.name) {
                continue;
            }
            self.defaulted_args.push(p.name.clone());
            // Nothing to read it from, so what the declaration says a use
            // that says nothing means. `TypeParam` has carried this since it
            // was written and no caller asked for it, so
            // `function f<T = void>(a?: number, v?: T)` called as `f(1)` was
            // "cannot tell what `T` is" rather than `void`. That signature is
            // node's own for `timers/promises.setTimeout`, and the default is
            // why `await setTimeout(100)` is a `Promise<void>` there.
            //
            // Ahead of the constraint, which is a bound and not an answer:
            // `<T extends string = "a">` is `"a"` where nothing says otherwise.
            if p.default.is_some() {
                let settled = out.clone();
                let t = self.declared_default(p, g_file, &settled).expect("a default");
                out.insert(p.name.clone(), t);
                continue;
            }
            // A parameter with a constraint and nothing to read it from is the
            // constraint, which is what the declaration says it may be.
            if let Some(cst) = p.constraint {
                let save = self.file;
                self.file = g_file;
                self.in_type_param_constraint += 1;
                let t = self.resolve(cst);
                self.in_type_param_constraint -= 1;
                self.file = save;
                out.insert(p.name.clone(), if t == Ty::Error { Ty::Unknown } else { t });
                continue;
            }
            // Nothing inferred it, the check stage included, which `tsc`
            // reads as `unknown`: an implementation generic in a parameter
            // its public overload does not have, `Effect.gen`'s `Self` where
            // the call passed no `self`, has to hold for every type and so
            // for that one, and what crosses into the instance is converted.
            out.insert(p.name.clone(), Ty::Unknown);
        }
        // What the declaration says the argument may be, against what it turned
        // out to be. A constraint was a bound on the fallback above and nothing
        // else, so `f<T extends string>(x: T)` took a number and `tsc` refuses
        // one: accepting a program `tsc` rejects is the direction that compiles
        // a layout the annotation does not license.
        //
        // `satisfies_bound` and not `compatible`, because the body is
        // monomorphised on the type that arrives: the bound asks for a shape
        // and never for a slot the pointer can be reused in, which is why
        // `string` satisfies `{ length: number }` and cannot be stored in one.
        //
        // Resolved the way `literal_constraint` resolves one: in the declaring
        // file, with what is already settled in scope so that `<K extends
        // keyof T>` can see `T`, and quietly, a constraint this cannot resolve
        // being a question with no answer rather than an error the caller
        // wrote.
        for p in g_params {
            let Some(cst) = p.constraint else { continue };
            let Some(got) = out.get(&p.name).cloned() else { continue };
            let save = self.file;
            self.file = g_file;
            self.type_params.push(out.clone());
            let quiet = std::mem::replace(&mut self.quiet, true);
            self.in_type_param_constraint += 1;
            let want = self.resolve(cst);
            self.in_type_param_constraint -= 1;
            self.quiet = quiet;
            self.type_params.pop();
            self.file = save;
            // A constraint that did not resolve says nothing, and neither does
            // one the parameter took as its own answer above.
            if want == got || matches!(want.inner(), Ty::Error | Ty::Void) {
                continue;
            }
            if !self.satisfies_bound(&got, &want, 0) {
                let (g, w) = (self.a.show(&got), self.a.show(&want));
                self.err(
                    span,
                    format!("`{}` is `{g}` here, and `{g_name}` declares it extends `{w}`", p.name),
                );
                return None;
            }
            // A class's constructor keeps what the bound says of it, so an
            // optional member the class has no static for reads `undefined`
            // in the instance rather than being a member it has not got.
            if let (Ty::Fn(g), Ty::Fn(w)) = (got.inner(), want.inner())
                && crate::infer::expr::class_constructed(g).is_some()
                && g.properties.is_none()
                && w.properties.is_some()
            {
                let mut with = (**g).clone();
                with.properties = w.properties;
                out.insert(p.name.clone(), Ty::Fn(Arc::new(with)));
            }
        }
        Some(out)
    }

    /// `unify_ty` over syntax the declaration wrote, in the file that wrote it.
    ///
    /// A type name is resolved against the file it stands in, so a declared
    /// parameter walked while the caller's file is current looks up the
    /// caller's `Option` and not the declaration's. The argument itself is
    /// typed in the caller's file and so is not inside this.
    fn unify_decl_ty(
        &mut self,
        file: FileId,
        want: &'a TSType<'a>,
        got: &Ty,
        names: &[String],
        out: &mut HashMap<String, Ty>,
    ) {
        let save = self.file;
        self.file = file;
        self.unify_ty(want, got, names, out);
        self.file = save;
    }

    /// A generic alias's arguments, read by unifying what it rewrites to.
    ///
    /// The alias's own parameter names are what its body mentions, so the body
    /// is walked under those and the answers are carried back out through the
    /// syntax the use wrote for each. Two passes rather than a substitution
    /// because the syntax at the use may itself name a parameter being read.
    fn alias_args(
        &mut self,
        target_file: FileId,
        n: &str,
        got: &Ty,
        passed: &[&'a TSType<'a>],
        names: &[String],
        out: &mut HashMap<String, Ty>,
    ) {
        let Some(g) = self.generic_aliases[target_file as usize].get(n).cloned() else {
            return;
        };
        let inner_names: Vec<String> = g.params.iter().map(|p| p.name.clone()).collect();
        let mut inner: HashMap<String, Ty> = HashMap::default();
        let save = self.file;
        self.file = g.file;
        self.unify_ty(g.body, got, &inner_names, &mut inner);
        self.file = save;
        for (w, p) in passed.iter().zip(&g.params) {
            let Some(t) = inner.get(&p.name).cloned() else { continue };
            self.unify_ty(w, &t, names, out);
        }
    }

    /// Reads a type argument off one call argument.
    ///
    /// The declared type is syntax and the argument is an expression, so this
    /// walks the two together rather than comparing two types: an object
    /// literal has no type until its position gives it one, and the position
    /// is what is being worked out.
    fn unify_arg(
        &mut self,
        want: &'a TSType<'a>,
        arg: &'a Expression<'a>,
        names: &[String],
        hints: &UnifyHints<'_, 'a>,
        out: &mut HashMap<String, Ty>,
    ) {
        let decl_file = hints.decl_file;
        let entry = hints.entry;
        let g_params = hints.g_params;
        // `f(x: T)`: `T` is whatever `x` turned out to be. Typing it with no
        // hint is what a value in a position with no expectation gets anyway.
        if let Some(n) = param_named(want, names) {
            if let Some(existing) = out.get(&n).cloned() {
                // When a `T extends string` parameter captured a string literal
                // from an earlier argument and a later argument passes another
                // string literal or a wider `string`, join/widen so calls like
                // `pick("a", "b")` or `pick("a", s)` accept every argument.
                if matches!(existing, Ty::StrLit(_) | Ty::StrSet(_))
                    && g_params
                        .iter()
                        .find(|p| p.name == n)
                        .is_some_and(|p| matches!(p.constraint, Some(TSType::TSStringKeyword(_))))
                {
                    match arg.without_parentheses() {
                        Expression::StringLiteral(sl) => {
                            let s = sl.value.as_str();
                            match existing {
                                Ty::StrLit(prev) if prev != s => {
                                    let mut vs = vec![prev, s.to_string()];
                                    vs.sort();
                                    vs.dedup();
                                    out.insert(n, Ty::StrSet(vs));
                                }
                                Ty::StrSet(mut vs) if !vs.iter().any(|x| x == s) => {
                                    vs.push(s.to_string());
                                    vs.sort();
                                    vs.dedup();
                                    out.insert(n, Ty::StrSet(vs));
                                }
                                _ => {}
                            }
                            return;
                        }
                        _ => {
                            let quiet = std::mem::replace(&mut self.quiet, true);
                            let got = self.tc_expr(arg, None);
                            self.quiet = quiet;
                            if got.inner().widen_lits() == Ty::Str && !self.compatible(&got, &existing) {
                                out.insert(n, Ty::Str);
                            }
                            return;
                        }
                    }
                }
                // In JS modules, a `.d.ts` generic like `assignWithIgnore<T>(target: T, options: T)`
                // may be called with unrelated runtime types (e.g. a `Class` and an options `Iface`)
                // because TypeScript erased `as any`. Keeping `T = Class` forces a doomed runtime
                // downcast on the second argument; widen `T` when strict subtyping disagrees.
                if self.graph.unit(self.file).program.source_type.is_javascript()
                    && !matches!(existing, Ty::Any | Ty::Unknown)
                {
                    let quiet = std::mem::replace(&mut self.quiet, true);
                    let got = self.tc_expr(arg, None);
                    self.quiet = quiet;
                    if !matches!(got, Ty::Undef | Ty::Null | Ty::Error | Ty::Never) {
                        let mut rel = self.type_relation();
                        rel.no_views = true;
                        rel.js_erased = false;
                        if !rel.compatible(&got, &existing) {
                            if rel.compatible(&existing, &got) {
                                out.insert(n, got);
                            } else {
                                out.insert(n, Ty::Any);
                            }
                        }
                    }
                }
                return;
            }
            // A `const T extends Record<string, X>` reads its value at the
            // constraint, so the entries are the record the constraint names
            // and the code that walks them finds a record where it expects
            // one. A layout of the same names would be a run of fields at run
            // time, which is a different thing to release and a different
            // thing to index.
            //
            // Only where the entries are values of the record: a literal of
            // schemas under `Fields extends Record<PropertyKey, Constraint>`
            // has entries that satisfy `Constraint` as a bound and are not
            // assignable to it as a slot, `Constraint` being a subset of each
            // one's layout, and `tsc` reads that literal as its own type. So
            // the literal is read as its own layout first, and the record
            // reading is taken where that layout is a record of the entry.
            if let (Some(x), Expression::ObjectExpression(_)) = (entry.get(&n), arg) {
                let want = x.clone();
                let own = self.tc_expr(arg, None);
                let t = if self.compatible_strict(&own, &want) { self.tc_expr(arg, Some(&want)) } else { own };
                out.insert(n, t);
                return;
            }
            // A parameter constrained to a set of literal types keeps the
            // literal rather than widening: `K extends keyof T` read from
            // `"a"` is `"a"` and not `string`, which is what makes `o[k]`
            // answer one field's type instead of failing to index the layout
            // at all. `tsc` declines to widen here for the same reason.
            //
            // The constraint is resolved with what is settled so far in
            // scope, because `keyof T` says nothing until `T` does, and the
            // parameters are read left to right so `T` is already in `out`.
            // A list under a `const` parameter is read as its own type
            // first: elements of different types make it the tuple of them,
            // which no hint read off an array constraint would say, and a
            // list of one type is the array it always was.
            if self.const_ctx && matches!(arg, Expression::ArrayExpression(_)) {
                let own = self.tc_expr(arg, None);
                if matches!(own.inner(), Ty::Tuple(_)) {
                    out.insert(n, own);
                    return;
                }
            }
            // A function whose parameters say nothing of their types is
            // typed by its position, which `tsc` does before it infers from
            // it: the parameter's constraint is that position. Typed bare,
            // its parameters were `any` and the call held a function of
            // `any` where the constraint names the context.
            if context_sensitive(arg)
                && let Some(bound) = self.settled_constraint(&n, g_params, decl_file, out)
            {
                let t = self.tc_expr(arg, Some(&bound));
                out.insert(n, t);
                return;
            }
            let lit_hint = self.literal_constraint(&n, g_params, decl_file, out);
            let ret_hint = if lit_hint.is_none()
                && matches!(
                    arg.without_parentheses(),
                    Expression::ArrayExpression(_) | Expression::ObjectExpression(_)
                )
            {
                hints
                    .ret_hints
                    .get(&n)
                    .filter(|t| !matches!(t.inner(), Ty::Unknown | Ty::Any | Ty::Never | Ty::Error))
                    .cloned()
            } else {
                None
            };
            let hint = lit_hint.or_else(|| ret_hint.clone());
            let mut t = if hint.is_none()
                && let Expression::StringLiteral(sl) = arg.without_parentheses()
                && g_params
                    .iter()
                    .find(|p| p.name == n)
                    .is_some_and(|p| matches!(p.constraint, Some(TSType::TSStringKeyword(_))))
            {
                Ty::StrLit(sl.value.as_str().to_string())
            } else {
                self.tc_expr(arg, hint.as_ref())
            };
            if ret_hint.is_some() && t.refused() {
                t = self.tc_expr(arg, None);
            }
            if !t.refused() {
                out.insert(n, t);
            }
            return;
        }

        // `f(x: G<T>)` against an object literal: `G`'s own fields say where
        // `T` appears, and the literal's property of that name is what fills
        // it. That is what lets `defineCommand({ args: { ... } })` know its
        // arguments without the literal having a type first.
        if let Expression::ObjectExpression(o) = arg {
            self.unify_literal(want, o, names, hints, out);
            return;
        }
        // A function argument, whose body has no type until its position gives
        // it one and whose position is what is being worked out. What it can
        // still say is whatever it annotated itself: `compose((n: number) =>
        // n + 1, ...)` names `A` at the parameter without the body being
        // typed at all, and `tsc` reads a fully annotated lambda in the same
        // first pass for the same reason.
        //
        // Nothing is read from an unannotated parameter, and the body is never
        // walked here, so this cannot type an expression at a position that is
        // still being decided.
        let lambda = match arg {
            Expression::ArrowFunctionExpression(a) => Some((&a.params, &a.return_type)),
            Expression::FunctionExpression(f) => Some((&f.params, &f.return_type)),
            _ => None,
        };
        if let Some((params, ret)) = lambda {
            // Every parameter annotated means the lambda has a type without
            // its position: the body can be typed on its own, so what it
            // returns is readable too. That is what settles the `B` of
            // `apply<A, B>(f: (a: A) => B, x: A)` from
            // `apply((n: number) => n * 2, 21)`, where the annotation names
            // `A` and only the body names `B`.
            let annotated = (params.rest.is_none()
                && !params.items.is_empty()
                && params.items.iter().all(|p| p.type_annotation.is_some()))
                || (params.items.is_empty()
                    && params.rest.is_none()
                    && !matches!(want, TSType::TSFunctionType(_)));
            if annotated {
                let got = self.tc_expr(arg, None);
                self.unify_decl_ty(decl_file, want, &got, names, out);
                return;
            }
            // A lambda with no annotation of its own still has a type once its
            // position is settled: `box.map(n => ...)` on a `Box<number>`
            // gives `n` the `number` the class already decided, and only then
            // does the body say what `U` is. Typing it at that hint is the
            // second pass `tsc` makes over a context-sensitive argument, and
            // it is what the ordinary call shape needs.
            //
            // Only where every parameter of the wanted type is settled. One
            // that still names a parameter being worked out is the question
            // rather than a hint, and typing the body against it would answer
            // with a guess.
            if let TSType::TSFunctionType(want_fn) = want {
                let save = self.file;
                self.file = decl_file;
                // Under what is settled so far, which is the second pass `tsc`
                // makes over a context-sensitive argument: the parameters are
                // read left to right, so `map(xs, (a) => a.length)` has `A`
                // from `xs` by the time `(a: A) => B` is reached and only `B`
                // is still the question. Bailing on any mention of a parameter
                // at all made every combinator written that way "cannot tell
                // what `B` is", which is the shape a library's `map` has.
                let mut scope = out.clone();
                for (k, v) in hints.ret_hints {
                    if !matches!(v.inner(), Ty::Unknown | Ty::Any | Ty::Never | Ty::Error) {
                        scope.entry(k.clone()).or_insert_with(|| v.clone());
                    }
                }
                self.type_params.push(scope.clone());
                let hint: Option<Vec<Ty>> = want_fn
                    .params
                    .items
                    .iter()
                    .map(|p| {
                        let a = p.type_annotation.as_ref()?;
                        if mentions_unsettled(&a.type_annotation, names, &scope) {
                            return None;
                        }
                        Some(self.resolve(&a.type_annotation))
                    })
                    .collect();
                self.type_params.pop();
                self.file = save;
                if let Some(ps) = hint {
                    // `never` as the hinted return is what says the body
                    // decides: taking a return from the position would give an
                    // unannotated lambda a type no expression of it can have,
                    // and here the return is the whole question.
                    let want_ty = Ty::Fn(Arc::new(crate::ty::FnTy::new(ps, Ty::Never)));
                    let got = self.tc_expr(arg, Some(&want_ty));
                    self.unify_decl_ty(decl_file, want, &got, names, out);
                    return;
                }
            }
            if let TSType::TSFunctionType(want_fn) = want {
                for (wp, ap) in want_fn.params.items.iter().zip(&params.items) {
                    let (Some(wa), Some(aa)) =
                        (wp.type_annotation.as_ref(), ap.type_annotation.as_ref())
                    else {
                        continue;
                    };
                    let got = self.resolve(&aa.type_annotation);
                    self.unify_decl_ty(decl_file, &wa.type_annotation, &got, names, out);
                }
                if let Some(ar) = ret.as_ref() {
                    let got = self.resolve(&ar.type_annotation);
                    self.unify_decl_ty(
                        decl_file,
                        &want_fn.return_type.type_annotation,
                        &got,
                        names,
                        out,
                    );
                }
            }
            return;
        }
        // Anything else: what the value turned out to be is matched against
        // the declared type. When an uninstantiated generic function value
        // (e.g. `identity`) is passed to a function-typed parameter, avoid
        // recording its erased `unknown` return/param onto constrained type
        // parameters so the constraint / other arguments can still infer them.
        let mut inner_want = want;
        while let TSType::TSParenthesizedType(p) = inner_want {
            inner_want = &p.type_annotation;
        }
        if matches!(inner_want, TSType::TSFunctionType(_))
            && self.generic_alias_source(arg, &mut HashSet::default()).is_some()
        {
            let got = self.tc_expr(arg, None);
            let mut probe: HashMap<String, Ty> = HashMap::default();
            self.unify_decl_ty(decl_file, want, &got, names, &mut probe);
            for (k, v) in probe {
                if v == Ty::Unknown
                    && g_params.iter().any(|p| p.name == k && p.constraint.is_some())
                {
                    continue;
                }
                match out.get_mut(&k) {
                    Some(held) if v.is_opt() && *v.inner() == *held => *held = v,
                    Some(_) => {}
                    None => {
                        out.insert(k, v);
                    }
                }
            }
            return;
        }
        if matches!(arg.without_parentheses(), Expression::CallExpression(_))
            && let Some(want_ty) = self.call_arg_fn_hint(
                decl_file,
                inner_want,
                names,
                out,
                hints.ret_hints,
            )
        {
            let got = self.tc_expr(arg, Some(&want_ty));
            self.unify_decl_ty(decl_file, want, &got, names, out);
            return;
        }
        let got = self.tc_expr(arg, None);
        self.unify_decl_ty(decl_file, want, &got, names, out);
    }

    fn bind_alias_hint_scope(
        &mut self,
        target_file: FileId,
        params: &[TypeParam<'a>],
        passed: &[&'a TSType<'a>],
        cur_names: &[String],
        cur_scope: &HashMap<String, Ty>,
    ) -> (Vec<String>, HashMap<String, Ty>) {
        let next_names: Vec<String> = params.iter().map(|p| p.name.clone()).collect();
        let mut next_scope: HashMap<String, Ty> = HashMap::default();
        self.type_params.push(cur_scope.clone());
        for (tp, &arg_ast) in params.iter().zip(passed) {
            if !mentions_unsettled(arg_ast, cur_names, cur_scope) {
                let t = self.resolve(arg_ast);
                if !t.refused() {
                    next_scope.insert(tp.name.clone(), t);
                }
            }
        }
        self.type_params.pop();
        self.file = target_file;
        for tp in params.iter().skip(passed.len()) {
            if let Some(def_ast) = tp.default
                && !mentions_unsettled(def_ast, &next_names, &next_scope)
            {
                self.type_params.push(next_scope.clone());
                let t = self.resolve(def_ast);
                self.type_params.pop();
                if !t.refused() {
                    next_scope.insert(tp.name.clone(), t);
                }
            }
        }
        (next_names, next_scope)
    }

    fn call_arg_fn_hint(
        &mut self,
        decl_file: FileId,
        inner_want: &'a TSType<'a>,
        names: &[String],
        out: &HashMap<String, Ty>,
        ret_hints: &HashMap<String, Ty>,
    ) -> Option<Ty> {
        struct ResolvedFnSig<'x> {
            file: FileId,
            params: &'x FormalParameters<'x>,
            ret: Option<&'x TSType<'x>>,
            names: Vec<String>,
            scope: HashMap<String, Ty>,
        }
        let mut cur_file = decl_file;
        let mut cur_ty = inner_want;
        let mut cur_names: Vec<String> = names.to_vec();
        let mut cur_scope = out.clone();
        for (k, v) in ret_hints {
            if !matches!(v.inner(), Ty::Unknown | Ty::Any | Ty::Never | Ty::Error) {
                cur_scope.entry(k.clone()).or_insert_with(|| v.clone());
            }
        }
        let save_file = self.file;
        let save_quiet = std::mem::replace(&mut self.quiet, true);
        let mut resolved_sig: Option<ResolvedFnSig<'a>> = None;
        for _ in 0..4 {
            while let TSType::TSParenthesizedType(p) = cur_ty {
                cur_ty = &p.type_annotation;
            }
            match cur_ty {
                TSType::TSFunctionType(want_fn) => {
                    if want_fn.params.rest.is_none() {
                        resolved_sig = Some(ResolvedFnSig {
                            file: cur_file,
                            params: &want_fn.params,
                            ret: Some(&want_fn.return_type.type_annotation),
                            names: cur_names,
                            scope: cur_scope,
                        });
                    }
                    break;
                }
                TSType::TSTypeReference(r) => {
                    self.file = cur_file;
                    let Some((target_file, target_name, is_bare)) = self.resolve_unify_target(&r.type_name) else {
                        break;
                    };
                    if is_bare && cur_names.contains(&target_name) {
                        break;
                    }
                    let passed: Vec<&'a TSType<'a>> = r
                        .type_arguments
                        .as_ref()
                        .map(|a| a.params.iter().collect())
                        .unwrap_or_default();
                    if let Some(g) = self.generic_aliases[target_file as usize].get(&target_name).cloned() {
                        let (next_names, next_scope) =
                            self.bind_alias_hint_scope(g.file, &g.params, &passed, &cur_names, &cur_scope);
                        cur_file = g.file;
                        cur_ty = g.body;
                        cur_names = next_names;
                        cur_scope = next_scope;
                        continue;
                    }
                    if r.type_arguments.is_none()
                        && let Some((alias_file, alias_body)) =
                            self.aliases[target_file as usize].get(&target_name).copied()
                    {
                        cur_file = alias_file;
                        cur_ty = alias_body;
                        cur_names.clear();
                        cur_scope.clear();
                        continue;
                    }
                    if let Some((from, d)) = self.generic_shapes[target_file as usize].get(&target_name).copied()
                        && d.body.body.len() == 1
                        && let Some(TSSignature::TSCallSignatureDeclaration(sig)) = d.body.body.first()
                        && sig.params.rest.is_none()
                    {
                        let params = d.type_parameters.as_deref().map(type_params_of).unwrap_or_default();
                        let (next_names, next_scope) =
                            self.bind_alias_hint_scope(from, &params, &passed, &cur_names, &cur_scope);
                        resolved_sig = Some(ResolvedFnSig {
                            file: from,
                            params: &sig.params,
                            ret: sig.return_type.as_ref().map(|r| &r.type_annotation),
                            names: next_names,
                            scope: next_scope,
                        });
                    }
                    break;
                }
                _ => break,
            }
        }
        let result = resolved_sig.and_then(|sig| {
            self.file = sig.file;
            self.type_params.push(sig.scope.clone());
            let ps: Option<Vec<Ty>> = sig
                .params
                .items
                .iter()
                .map(|p| {
                    let a = p.type_annotation.as_ref()?;
                    if mentions_unsettled(&a.type_annotation, &sig.names, &sig.scope) {
                        return None;
                    }
                    let t = self.resolve(&a.type_annotation);
                    (!t.refused()).then_some(t)
                })
                .collect();
            let ret_ty = match sig.ret {
                Some(rt) if !mentions_unsettled(rt, &sig.names, &sig.scope) => {
                    let t = self.resolve(rt);
                    if t.refused() { Ty::Never } else { t }
                }
                _ => Ty::Never,
            };
            self.type_params.pop();
            let ps = ps?;
            (!ps.is_empty() || ret_ty != Ty::Never)
                .then(|| Ty::Fn(Arc::new(crate::ty::FnTy::new(ps, ret_ty))))
        });
        self.quiet = save_quiet;
        self.file = save_file;
        result
    }

    /// The constraint of one type parameter, where it names a set of literal
    /// types and so says a value read for it must not be widened.
    ///
    /// Resolved in the declaring file with what is already settled in scope,
    /// and quietly: this is asking a question about the constraint, and a
    /// constraint that does not resolve yet is an answer of "no hint" rather
    /// than an error the caller wrote.
    fn literal_constraint(
        &mut self,
        name: &str,
        g_params: &[TypeParam<'a>],
        decl_file: FileId,
        out: &HashMap<String, Ty>,
    ) -> Option<Ty> {
        self.settled_constraint(name, g_params, decl_file, out)
            .filter(|t| matches!(t.inner(), Ty::StrLit(_) | Ty::StrSet(_) | Ty::NumSet(_)))
    }

    /// A parameter's constraint under what is settled so far, quietly.
    fn settled_constraint(
        &mut self,
        name: &str,
        g_params: &[TypeParam<'a>],
        decl_file: FileId,
        out: &HashMap<String, Ty>,
    ) -> Option<Ty> {
        let cst = g_params.iter().find(|p| p.name == name)?.constraint?;
        let save = self.file;
        self.file = decl_file;
        self.type_params.push(out.clone());
        let quiet = std::mem::replace(&mut self.quiet, true);
        self.in_type_param_constraint += 1;
        let t = self.resolve(cst);
        self.in_type_param_constraint -= 1;
        self.quiet = quiet;
        self.type_params.pop();
        self.file = save;
        (t != Ty::Error).then_some(t)
    }

    /// `G<T>` against an object literal, field by field.
    fn unify_literal(
        &mut self,
        want: &'a TSType<'a>,
        o: &'a ObjectExpression<'a>,
        names: &[String],
        hints: &UnifyHints<'_, 'a>,
        out: &mut HashMap<String, Ty>,
    ) {
        let decl_file = hints.decl_file;
        match want {
            TSType::TSParenthesizedType(p) => {
                self.unify_literal(&p.type_annotation, o, names, hints, out);
                return;
            }
            TSType::TSUnionType(u) => {
                for arm in &u.types {
                    self.unify_literal(arm, o, names, hints, out);
                }
                return;
            }
            TSType::TSTypeLiteral(lit) => {
                for member in &lit.members {
                    let TSSignature::TSPropertySignature(prop) = member else { continue };
                    let Some(name) = prop_name(&prop.key) else { continue };
                    let Some(ann) = &prop.type_annotation else { continue };
                    let Some(value) = object_property(o, &name) else { continue };
                    self.unify_arg(&ann.type_annotation, value, names, hints, out);
                }
                return;
            }
            TSType::TSTypeReference(_) => {}
            _ => return,
        }
        let TSType::TSTypeReference(r) = want else { return };
        let TSTypeName::IdentifierReference(id) = &r.type_name else { return };
        let n = id.name.as_str();
        // The annotation is syntax from the file the generic was declared in,
        // so the name it uses is resolved there. Looking it up in the caller's
        // file found nothing for every library whose types live beside it
        // rather than in the module the function is in.
        let file = decl_file as usize;
        // The name `G` gives its own parameter in the position this call's
        // parameter occupies. `G<T>` binds `G`'s first parameter to `T`.
        //
        // Written as an `interface` or as a type alias for an object type: the
        // two spell the same thing and a program picks whichever reads better,
        // so reading only the first left `count(t: Tree<T>)` unable to say
        // what `T` was for the alias half of that choice.
        let (inner, members) = match self.generic_shapes[file].get(n).copied() {
            Some((_, d)) => {
                let Some(ps) = &d.type_parameters else { return };
                let names: Vec<String> =
                    ps.params.iter().map(|p| p.name.name.to_string()).collect();
                (names, &d.body.body)
            }
            None => {
                let Some(g) = self.generic_aliases[file].get(n).cloned() else { return };
                let TSType::TSTypeLiteral(l) = g.body else { return };
                (g.params.iter().map(|p| p.name.clone()).collect(), &l.members)
            }
        };
        let passed: Vec<&'a TSType<'a>> = match &r.type_arguments {
            Some(a) => a.params.iter().collect(),
            None => Vec::new(),
        };
        for member in members {
            let TSSignature::TSPropertySignature(prop) = member else { continue };
            let Some(name) = prop_name(&prop.key) else { continue };
            let Some(ann) = &prop.type_annotation else { continue };
            let Some(value) = object_property(o, &name) else { continue };
            if let Some(at) = param_named(&ann.type_annotation, &inner)
                .and_then(|p| inner.iter().position(|q| *q == p))
            {
                let Some(outer) = passed.get(at) else { continue };
                self.unify_arg(outer, value, names, hints, out);
            } else {
                // Nested type parameters inside a generic interface/alias property
                // (e.g. `onUnload?: (item: T, ...args: any[]) => void`, `items: T[]`):
                // unify the property value against `ann` in terms of `inner`, then
                // map each inferred `inner[i]` back through `passed[i]` into `out`.
                let mut inner_out = HashMap::default();
                self.unify_arg(&ann.type_annotation, value, &inner, hints, &mut inner_out);
                for (i, inner_name) in inner.iter().enumerate() {
                    if let Some(bound) = inner_out.get(inner_name)
                        && let Some(outer) = passed.get(i)
                    {
                        self.unify_ty(outer, bound, names, out);
                    }
                }
            }
        }
    }

    /// Reads a type argument off a value's type, against the declared syntax.
    ///
    /// Structural, and deliberately shallow: it walks the shapes a type
    /// argument can appear inside, and a position it does not know about
    /// contributes nothing rather than a guess.
    fn unify_ty(
        &mut self,
        want: &'a TSType<'a>,
        got: &Ty,
        names: &[String],
        out: &mut HashMap<String, Ty>,
    ) {
        match want {
            TSType::TSArrayType(a) => {
                let elem = match got.inner() {
                    Ty::Array(e) => Some((**e).clone()),
                    Ty::ArrayMin(inner, _) => match inner.inner() {
                        Ty::Array(e) => Some((**e).clone()),
                        _ => None,
                    },
                    Ty::OpenTuple(ot) => match ot.array.inner() {
                        Ty::Array(e) => Some((**e).clone()),
                        _ => None,
                    },
                    _ => None,
                };
                if let Some(e) = elem {
                    self.unify_nested += 1;
                    self.unify_ty(&a.element_type, &e, names, out);
                    self.unify_nested -= 1;
                }
            }
            // `readonly` is a promise about writing and says nothing about
            // what the value holds, so it is looked through here as it is
            // where the pattern of a conditional is matched.
            TSType::TSTypeOperatorType(o)
                if o.operator == TSTypeOperatorOperator::Readonly =>
            {
                self.unify_ty(&o.type_annotation, got, names, out);
            }
            // A tuple, position by position, with a rest last taking the array
            // it stands for. There was no arm at all, so
            // `type NonEmpty<A> = readonly [A, ...Array<A>]` had nothing to
            // read `A` off and every call taking one said it could not tell.
            TSType::TSTupleType(t) => match got.inner() {
                Ty::Array(e) => {
                    let e = (**e).clone();
                    for m in &t.element_types {
                        match m {
                            TSTupleElement::TSRestType(r) => {
                                let rest = Ty::Array(Arc::new(e.clone()));
                                self.unify_ty(&r.type_annotation, &rest, names, out);
                            }
                            other => {
                                if let Some(x) = other.as_ts_type() {
                                    self.unify_ty(x, &e, names, out);
                                }
                            }
                        }
                    }
                }
                Ty::ArrayMin(inner, _) => {
                    if let Ty::Array(e) = inner.inner() {
                        let e = (**e).clone();
                        for m in &t.element_types {
                            match m {
                                TSTupleElement::TSRestType(r) => {
                                    let rest = Ty::Array(Arc::new(e.clone()));
                                    self.unify_ty(&r.type_annotation, &rest, names, out);
                                }
                                other => {
                                    if let Some(x) = other.as_ts_type() {
                                        self.unify_ty(x, &e, names, out);
                                    }
                                }
                            }
                        }
                    }
                }
                Ty::OpenTuple(ot) => {
                    let ot = Arc::clone(ot);
                    for (i, m) in t.element_types.iter().enumerate() {
                        match m {
                            TSTupleElement::TSRestType(r) => {
                                let rest = Ty::Array(Arc::new(ot.rest.clone()));
                                self.unify_ty(&r.type_annotation, &rest, names, out);
                            }
                            other => {
                                if let Some(x) = other.as_ts_type() {
                                    let g = ot.head.get(i).unwrap_or(&ot.rest).clone();
                                    self.unify_ty(x, &g, names, out);
                                }
                            }
                        }
                    }
                }
                Ty::Tuple(items) => {
                    let items = items.clone();
                    for (m, g) in t.element_types.iter().zip(items.iter()) {
                        if let Some(x) = m.as_ts_type() {
                            let g = g.clone();
                            self.unify_ty(x, &g, names, out);
                        }
                    }
                }
                _ => {}
            },
            // A callback's own parameters and result, which is where a type
            // parameter appears whenever a generic takes a function.
            TSType::TSFunctionType(f) => {
                let Ty::Fn(got) = got.inner() else { return };
                let ret = got.ret.clone();
                if let Some(tps) = &f.type_parameters {
                    let shadowed: Vec<String> = names
                        .iter()
                        .filter(|n| !tps.params.iter().any(|p| p.name.name.as_str() == n.as_str()))
                        .cloned()
                        .collect();
                    self.unify_fn_params(&f.params, got, &shadowed, out);
                    if ret != Ty::Never {
                        self.unify_ty(&f.return_type.type_annotation, &ret, &shadowed, out);
                    }
                } else {
                    self.unify_fn_params(&f.params, got, names, out);
                    if ret != Ty::Never {
                        self.unify_ty(&f.return_type.type_annotation, &ret, names, out);
                    }
                }
            }
            TSType::TSConstructorType(c) => {
                let Ty::Fn(got) = got.inner() else { return };
                if !got.construct {
                    return;
                }
                self.unify_fn_params(&c.params, got, names, out);
                let ret = got.ret.clone();
                self.unify_ty(&c.return_type.type_annotation, &ret, names, out);
            }
            TSType::TSParenthesizedType(p) => {
                self.unify_ty(&p.type_annotation, got, names, out);
            }
            // An object type written out, a property at a time against the
            // layout the value has: `{ ok: true; value: T }` reads `T` off the
            // `value` of a layout that has one and says nothing of one that
            // does not, which is what lets a union of these written in place,
            // `Result<T>`, settle `T` from the member that carries it.
            TSType::TSTypeLiteral(lit) => {
                let fields = match got.inner() {
                    Ty::Shape(i) | Ty::Iface(i) => match self.a.shapes.get(*i as usize) {
                        Some(shape) => shape.fields.clone(),
                        None => return,
                    },
                    Ty::Fn(f) if let Some(i) = f.properties => match self.a.shapes.get(i as usize) {
                        Some(shape) => shape.fields.clone(),
                        None => return,
                    },
                    Ty::Class(c) => match self.a.classes.get(c) {
                        Some(info) => info.fields.clone(),
                        None => return,
                    },
                    _ => return,
                };
                for member in &lit.members {
                    let TSSignature::TSPropertySignature(prop) = member else { continue };
                    let Some(name) = prop_name(&prop.key) else { continue };
                    let Some(ann) = &prop.type_annotation else { continue };
                    let Some(field) = fields.iter().find(|f| f.name == name) else { continue };
                    let held = field.ty.clone();
                    self.unify_ty(&ann.type_annotation, &held, names, out);
                }
            }
            // `A | B` against a value that turned out to be one of them.
            // Every member syntax is tried against every member the type has,
            // which needs no pairing rule: the arm below reads the layout's
            // own origin and answers nothing for a name that is not it, so
            // `None<A>` against a `Some<number>` inserts nothing and the
            // `None<number>` beside it is what settles `A`.
            TSType::TSUnionType(u) => {
                // `T | undefined`, `T | null`, `T | null | undefined`: strip the
                // matching nullishness and unify the single non-nullish arm
                // against the whole remaining type (so `A | undefined` against
                // `(Span | ExternalSpan) | undefined` binds `A` to the whole
                // union rather than its first member).
                let mut u_null = false;
                let mut u_undef = false;
                let mut non_nullish: Vec<&'a TSType<'a>> = Vec::new();
                for arm in &u.types {
                    let mut inner = arm;
                    while let TSType::TSParenthesizedType(p) = inner {
                        inner = &p.type_annotation;
                    }
                    match inner {
                        TSType::TSNullKeyword(_) => u_null = true,
                        TSType::TSUndefinedKeyword(_) | TSType::TSVoidKeyword(_) => u_undef = true,
                        _ => non_nullish.push(inner),
                    }
                }
                if non_nullish.len() == 1 && (u_null || u_undef) {
                    let stripped = match got {
                        Ty::Opt(inner, n) => {
                            let rem = crate::ty::Nullish {
                                null: n.null && !u_null,
                                undef: n.undef && !u_undef,
                            };
                            if rem.null || rem.undef {
                                Ty::Opt(Arc::clone(inner), rem)
                            } else {
                                (**inner).clone()
                            }
                        }
                        Ty::Null if u_null => return,
                        Ty::Undef | Ty::Void if u_undef => return,
                        other => other.clone(),
                    };
                    self.unify_ty(non_nullish[0], &stripped, names, out);
                    return;
                }
                let members: Vec<Ty> = match got.inner() {
                    Ty::Union(i) => match self.a.unions.get(*i as usize) {
                        Some(info) => {
                            info.members.iter().map(|(_, o)| self.a.member_ty(o)).collect()
                        }
                        None => return,
                    },
                    Ty::Sum(i) => match self.a.sums.get(*i as usize) {
                        Some(sum) => sum.members.clone(),
                        None => return,
                    },
                    other => vec![other.clone()],
                };
                for w in &u.types {
                    for g in &members {
                        self.unify_ty(w, g, names, out);
                    }
                }
            }
            TSType::TSTypeReference(r) => {
                let Some((target_file, target_name, is_bare)) = self.resolve_unify_target(&r.type_name) else {
                    return;
                };
                let n = target_name.as_str();
                if is_bare && names.iter().any(|p| p == n) {
                    // Two arguments may each say what `T` is, one of them with
                    // `undefined` in it, and `T` is then the wider: a cache of
                    // `Promise<View>` beside a loader of `Promise<View |
                    // undefined>` is `T = View | undefined`, as `tsc` infers.
                    // At the top an absence is the parameter's own, `x?: T`;
                    // inside a type argument it is what `T` holds. Use
                    // `peel_opt()` rather than `inner()` so `OpenTuple` and
                    // `ArrayMin` constraints survive top-level unification.
                    let found = if self.unify_nested > 0 { got.clone() } else { got.peel_opt().clone() };
                    if !found.refused() {
                        match out.get_mut(n) {
                            Some(held) if found.is_opt() && *found.peel_opt() == *held => *held = found,
                            Some(held) if *held == Ty::Never && found != Ty::Never => *held = found,
                            Some(_) => {}
                            None => {
                                out.insert(n.to_string(), found);
                            }
                        }
                    }
                    return;
                }
                let passed: Vec<&'a TSType<'a>> = match &r.type_arguments {
                    Some(a) => a.params.iter().collect(),
                    None => return,
                };
                // The built-in containers, matched by name because that is how
                // they are written.
                let inner: Vec<Ty> = match (n, got.inner()) {
                    ("Array" | "ReadonlyArray", Ty::Array(e)) if is_bare => vec![(**e).clone()],
                    ("Array" | "ReadonlyArray", Ty::ArrayMin(inner, _)) if is_bare => match inner.inner() {
                        Ty::Array(e) => vec![(**e).clone()],
                        _ => return,
                    },
                    ("Array" | "ReadonlyArray", Ty::OpenTuple(ot)) if is_bare => match ot.array.inner() {
                        Ty::Array(e) => vec![(**e).clone()],
                        _ => return,
                    },
                    ("Promise", Ty::Promise(e)) if is_bare => vec![(**e).clone()],
                    ("Set" | "ReadonlySet", Ty::Set(e)) if is_bare => vec![(**e).clone()],
                    ("Map" | "ReadonlyMap", Ty::Map(k, v)) if is_bare => {
                        vec![(**k).clone(), (**v).clone()]
                    }
                    ("Record", Ty::Dict(v)) if is_bare => vec![Ty::Str, (**v).clone()],
                    // Every other thing `for...of` walks, against the one
                    // shape `Iterable<T>` resolves to. `take(xs: Iterable<A>)`
                    // handed an array had nothing to read `A` off and said it
                    // could not tell, which is the shape a library's whole
                    // collection surface is written in.
                    (
                        "Iterable" | "IterableIterator" | "Iterator" | "Generator"
                        | "AsyncIterable" | "AsyncIterableIterator" | "AsyncIterator"
                        | "AsyncGenerator",
                        _,
                    ) if is_bare => match self.iterable_elem(got) {
                        Some(e) => vec![e],
                        None => return,
                    },
                    // A layout the checker built for a generic declaration
                    // remembers which one and with what, so `G<T>` against it
                    // is positional.
                    // A layout made some other way has no origin to read, and
                    // the alias's own body is then what says: `Box<T> = {
                    // value: T }` against a `{ value: number }` a literal made.
                    (_, Ty::Shape(i) | Ty::Iface(i)) => match self.a.shape_origin.get(i) {
                        Some((from, args)) if from == n => args.clone(),
                        _ => {
                            if !self.shape_iface_args(target_file, n, *i, &passed, names, out) {
                                self.alias_args(target_file, n, got, &passed, names, out);
                            }
                            return;
                        }
                    },
                    // And the same for a class, which is one per set of
                    // arguments under a name of its own: `unbox(b: Box<A>)`
                    // handed a `Box<number>` has nothing else to read `A` off,
                    // and read as "cannot tell what `A` is".
                    (_, Ty::Class(c)) => match self.a.class_origin.get(c) {
                        Some((from, args)) if from == n => args.clone(),
                        _ => return,
                    },
                    // A generic interface whose members are all call
                    // signatures is a function type and keeps no layout to
                    // remember what it was made with, so the arguments are
                    // read back out of the signature instead:
                    // `negate(p: Predicate<A>)` handed a `(number) => boolean`
                    // has the declaration's own `(a: X): boolean` to match it
                    // against, and `X` is what the written `A` stands in for.
                    // A constructor carrying static properties (like a
                    // `Context.Service` class matched against `Key<I, S>`)
                    // unifies those static properties against the interface.
                    (_, Ty::Fn(f)) if self.generic_shapes[target_file as usize].contains_key(n) || f.properties.is_some() => {
                        if let Some(args) = self.callable_iface_args(target_file, n, got) {
                            args
                        } else if let Some(props) = f.properties {
                            if !self.shape_iface_args(target_file, n, props, &passed, names, out) {
                                self.alias_args(target_file, n, got, &passed, names, out);
                            }
                            return;
                        } else {
                            return;
                        }
                    }
                    // A sum whose members all originate from the same generic
                    // declaration (e.g. `Effect<boolean, never, never> |
                    // Effect<never, PlatformError, never>`) unifies position by
                    // position by joining each position's arguments across the
                    // non-`never` members.
                    (_, Ty::Sum(u)) => {
                        let Some(members) = self.a.sums.get(*u as usize).map(|s| s.members.clone()) else {
                            return;
                        };
                        let mut extracted: Vec<Vec<Ty>> = Vec::new();
                        let mut all_ok = true;
                        for m in &members {
                            if *m == Ty::Never {
                                continue;
                            }
                            let args = match (n, m.inner()) {
                                ("Array" | "ReadonlyArray", Ty::Array(e)) if is_bare => Some(vec![(**e).clone()]),
                                ("Array" | "ReadonlyArray", Ty::ArrayMin(inner, _)) if is_bare => match inner.inner() {
                                    Ty::Array(e) => Some(vec![(**e).clone()]),
                                    _ => None,
                                },
                                ("Array" | "ReadonlyArray", Ty::OpenTuple(ot)) if is_bare => match ot.array.inner() {
                                    Ty::Array(e) => Some(vec![(**e).clone()]),
                                    _ => None,
                                },
                                ("Promise", Ty::Promise(e)) if is_bare => Some(vec![(**e).clone()]),
                                ("Set" | "ReadonlySet", Ty::Set(e)) if is_bare => Some(vec![(**e).clone()]),
                                ("Map" | "ReadonlyMap", Ty::Map(k, v)) if is_bare => {
                                    Some(vec![(**k).clone(), (**v).clone()])
                                }
                                ("Record", Ty::Dict(v)) if is_bare => Some(vec![Ty::Str, (**v).clone()]),
                                (_, Ty::Shape(i) | Ty::Iface(i)) => self
                                    .a
                                    .shape_origin
                                    .get(i)
                                    .and_then(|(from, args)| (from == n).then(|| args.clone())),
                                (_, Ty::Class(c)) => self
                                    .a
                                    .class_origin
                                    .get(c)
                                    .and_then(|(from, args)| (from == n).then(|| args.clone())),
                                _ => None,
                            };
                            let Some(args) = args else {
                                all_ok = false;
                                break;
                            };
                            extracted.push(args);
                        }
                        let k = extracted.first().map_or(0, Vec::len);
                        if !all_ok || k == 0 || !extracted.iter().all(|a| a.len() == k) {
                            self.alias_args(target_file, n, got, &passed, names, out);
                            return;
                        }
                        let mut joined = Vec::with_capacity(k);
                        for pos in 0..k {
                            let mut first: Option<&Ty> = None;
                            let mut same = true;
                            for args in &extracted {
                                let t = &args[pos];
                                if *t == Ty::Never {
                                    continue;
                                }
                                match first {
                                    None => first = Some(t),
                                    Some(f) if f != t => same = false,
                                    Some(_) => {}
                                }
                            }
                            let ty = match first {
                                None => Ty::Never,
                                Some(f) if same => f.clone(),
                                Some(_) => {
                                    let mut parts = super::UnionParts::default();
                                    for args in &extracted {
                                        if args[pos] != Ty::Never {
                                            self.collect_member(args[pos].clone(), &mut parts);
                                        }
                                    }
                                    self.assemble_union(Span::default(), parts)
                                }
                            };
                            joined.push(ty);
                        }
                        joined
                    }
                    // A generic alias is a rewrite and keeps no layout to
                    // remember what it was made with, so none of the origins
                    // above has anything to say about one. What there is is
                    // the body it rewrites to: unifying that against the value
                    // under the alias's own parameter names says what each of
                    // them was, and the syntax written at the use carries the
                    // answer back out. `Option<A>` is the case, and
                    // `type Option<T> = None<T> | Some<T>` is how Effect
                    // writes every one of its unions.
                    //
                    // Last, because an alias to an object type is interned as
                    // a layout and remembers its own arguments: `Tree<T>`
                    // reads them off `shape_origin` above, and expanding the
                    // body instead walks a recursive alias with nothing to
                    // stop it.
                    _ => {
                        self.alias_args(target_file, n, got, &passed, names, out);
                        return;
                    }
                };
                self.unify_nested += 1;
                for (w, g) in passed.iter().zip(&inner) {
                    self.unify_ty(w, g, names, out);
                }
                self.unify_nested -= 1;
            }
            _ => {}
        }
    }

    fn unify_fn_params(
        &mut self,
        params: &'a FormalParameters<'a>,
        got: &crate::ty::FnTy,
        names: &[String],
        out: &mut HashMap<String, Ty>,
    ) {
        let got_args = got.arguments();
        for (i, w) in params.items.iter().enumerate() {
            let Some(wa) = w.type_annotation.as_ref() else { continue };
            let Some(g) = got_args.argument_type(i) else { break };
            self.unify_ty(&wa.type_annotation, g, names, out);
        }
        if let Some(rest_ann) = params.rest.as_deref().and_then(rest_type)
            && !got.any
            && let Some(tail) = self.fn_rest_param_ty(got, params.items.len())
        {
            self.unify_ty(rest_ann, &tail, names, out);
        }
    }

    fn fn_rest_param_ty(&mut self, got: &crate::ty::FnTy, start: usize) -> Option<Ty> {
        if !got.rest {
            return Some(Ty::Tuple(got.parameter_tuple(start)));
        }
        let got_args = got.arguments();
        let fixed = got_args.fixed_count();
        let rest_ty = got_args.rest_type()?;
        if start == fixed {
            return Some(rest_ty.clone());
        }
        if start > fixed {
            let skip = start - fixed;
            return match rest_ty.peel_opt() {
                Ty::Tuple(parts) => Some(Ty::Tuple(if skip >= parts.len() {
                    crate::ty::TupleTy::default()
                } else {
                    parts.slice(skip..parts.len())
                })),
                Ty::OpenTuple(ot) => {
                    let mut builder = crate::infer::decl::TupleBuilder::default();
                    if skip < ot.head.len() {
                        for (i, ty) in ot.head.iter().enumerate().skip(skip) {
                            builder.push(ty.clone(), ot.head.is_optional(i));
                        }
                    }
                    let tail = Ty::Array(Arc::new(ot.rest.clone()));
                    self.spread_into_tuple(&mut builder, &tail).ok()?;
                    self.close_tuple(builder).ok()
                }
                _ => match rest_ty.inner() {
                    Ty::Array(_) => Some(rest_ty.inner().clone()),
                    _ => None,
                },
            };
        }
        let mut builder = crate::infer::decl::TupleBuilder::default();
        for (i, ty) in got.params[..fixed].iter().enumerate().skip(start) {
            let optional = i >= got.min_args;
            builder.push(if optional { ty.clone().opt() } else { ty.clone() }, optional);
        }
        self.spread_into_tuple(&mut builder, rest_ty).ok()?;
        self.close_tuple(builder).ok()
    }

    /// Concrete constructor classes passed to construct-typed parameters of a
    /// generic class factory (e.g. `makeClass(Data.Class, ...)` where
    /// `Data.Class`'s public annotation erases the concrete class to an
    /// interface). Binding these in the instance's scope lets `class extends
    /// Inherited` inherit the real base constructor and `super(...)` chain.
    fn ctor_param_origins(
        &mut self,
        c: &'a CallExpression<'a>,
        g: &GenericFn<'a>,
        args: &HashMap<String, Ty>,
    ) -> Vec<(usize, String)> {
        if self.probing {
            return Vec::new();
        }
        // Only generic class factories that actually declare `class extends ...`
        // inside their body need concrete constructor-class specialization.
        struct HasClassExtends { found: bool }
        impl<'b> oxc_ast_visit::Visit<'b> for HasClassExtends {
            fn visit_class(&mut self, c: &oxc_ast::ast::Class<'b>) {
                if c.heritage.is_some() {
                    self.found = true;
                }
            }
        }
        let mut scan = HasClassExtends { found: false };
        match g.code().1.body() {
            Some(LamBody::Block(b)) => oxc_ast_visit::Visit::visit_function_body(&mut scan, b),
            Some(LamBody::Expr(e)) => oxc_ast_visit::Visit::visit_expression(&mut scan, e),
            None => {}
        }
        if !scan.found {
            return Vec::new();
        }
        let save_file = self.file;
        self.file = g.file;
        self.type_params.push(args.clone());
        let saved_composite = std::mem::replace(&mut self.composite, g.inner.clone());
        let params = self.param_types(g.decl.params());
        self.composite = saved_composite;
        self.type_params.pop();
        self.file = save_file;
        let mut out = Vec::new();
        for (i, want) in params.iter().enumerate() {
            if !matches!(want.inner(), Ty::Fn(sig) if sig.construct && !matches!(sig.ret.inner(), Ty::Class(_))) {
                continue;
            }
            let Some(arg) = c.arguments.get(i).and_then(|a| a.as_expression()) else {
                continue;
            };
            if let Some(cls) = self.resolve_constructor_class(arg)
                && self.a.classes.contains_key(&cls)
            {
                out.push((i, cls));
            }
        }
        out
    }

    /// The body compiled for one set of type arguments, by the name a call to
    /// it emits.
    pub(super) fn instantiate_fn(
        &mut self,
        g: &GenericFn<'a>,
        args: HashMap<String, Ty>,
        over: &[(usize, Ty)],
    ) -> Option<String> {
        self.instantiate_fn_with_ctors(g, args, over, &[])
    }

    fn instantiate_fn_with_ctors(
        &mut self,
        g: &GenericFn<'a>,
        mut args: HashMap<String, Ty>,
        over: &[(usize, Ty)],
        ctor_origins: &[(usize, String)],
    ) -> Option<String> {
        if self.member_read_pending { return None; }
        for p in &g.params {
            if let Some(t) = args.get(&p.name).cloned() {
                let settled = args.clone();
                let t = self.unknown_at_constraint(p, g.file, &settled, t);
                args.insert(p.name.clone(), t);
            }
        }
        for t in args.values_mut() {
            if let Some(collapsed) = self.collapse_recursive_local_ty(g, t) {
                *t = collapsed;
            }
        }
        let over: Vec<(usize, Ty)> = over
            .iter()
            .map(|(i, t)| (*i, self.collapse_recursive_local_ty(g, t).unwrap_or_else(|| t.clone())))
            .collect();
        let ctor_origins: Vec<(usize, String)> = ctor_origins
            .iter()
            .map(|(i, cls)| (*i, self.collapse_recursive_local_class(g, cls).unwrap_or_else(|| cls.clone())))
            .collect();
        // The layout a parameter was handed is part of what picks a body, the
        // same way a type argument is: two call sites passing different
        // layouts to one structural parameter need two bodies.
        let mut key: Vec<Ty> =
            g.params.iter().filter_map(|p| args.get(&p.name).cloned()).collect();
        key.extend(over.iter().map(|(_, t)| t.clone()));
        key.extend(ctor_origins.iter().map(|(_, cls)| Ty::Class(cls.clone())));
        if self.probing
            && key.iter().any(|t| (*t == Ty::Never && !self.unsettled.is_empty()) || t.refused())
        {
            return None;
        }
        let id = (g.file, g.name.clone(), key.clone());
        if let Some(k) = self.fn_instances.get(&id).cloned() {
            if self.resolving_callable_origin > 0
                && !self.a.callable_returns.contains_key(&k)
                && !g.decl.is_generator()
                && self.return_inference_depth < 128
                && self.a.fns.get(&k).is_some_and(|sig| {
                    matches!(&sig.ret, Ty::Unknown | Ty::Any | Ty::Fn(_))
                })
                && let Some((_, _, scope, _)) = self
                    .pending_instances
                    .iter()
                    .find(|(_, _, _, name)| *name == k)
                    .cloned()
            {
                let (body_file, body) = g.code();
                let saved_file = self.file;
                let saved_scope = self.scope;
                self.file = body_file;
                self.scope = scope;
                self.type_params.push(args.clone());
                let saved_composite = std::mem::replace(&mut self.composite, g.inner.clone());
                self.return_inference_depth += 1;
                let sig = self.a.fns[&k].clone();
                let _ = self.infer_body_return(body, &k, &sig);
                self.return_inference_depth -= 1;
                self.composite = saved_composite;
                self.type_params.pop();
                self.file = saved_file;
                self.scope = saved_scope;
            }
            return Some(k);
        }
        // The first set of arguments for a declaration is typed into the
        // program's own maps: with one instantiation it is an ordinary
        // function, and everything downstream, the representation fixpoint and
        // the bounds analysis among them, sees it as one. A second set gets a
        // scope of its own, and its reads fall back to the first. That
        // fallback can only make a value wider, `var_repr` holding nothing but
        // demotions, so an instantiation whose `T` is a `number` is held as a
        // double where either instantiation needs one and never the other way
        // round.
        //
        // Only where the syntax is a generic one, though. `build_functions`
        // skips a declaration that has type parameters and builds it from this
        // list instead, so scope 0 has nothing else in it; a body with no type
        // parameters is built from its own syntax as well, and an overload or
        // a layout specialisation of one then shares scope 0 with it. What
        // collides there is `lambdas`, which is keyed on the scope and the
        // node: the two walks register the same arrow under one key, the
        // second overwrites the first, and both bodies emit a function with
        // the name the survivor holds. That is a redefinition clang rejects,
        // and it is the whole of what a second `test(name, fn)` overload
        // carrying a closure used to produce.
        let seen = self
            .fn_instances
            .keys()
            .filter(|(f, n, _)| *f == g.file && *n == g.name)
            .count();
        // A function whose instance makes a class and hands that class back
        // to the same function, Effect's `makeClass` whose class's `extend`
        // calls `makeClass(this, ...)`, is a new instance per class without
        // end, each class extending the last. The count below stopped it
        // after four thousand, by which time every class carried every one
        // before it: twelve million fields and ten gigabytes to check one
        // program. Sixteen generations is past any hierarchy written by hand.
        let generation = key
            .iter()
            .filter_map(|t| match t {
                Ty::Class(k) => Some(k),
                Ty::Fn(f) => match &f.ret { Ty::Class(k) => Some(k), _ => None },
                _ => None,
            })
            .filter_map(|k| self.class_sources.get(k).map(|(_, scope, _)| *scope))
            .filter_map(|scope| self.instance_generation.get(&scope))
            .filter(|(file, name, _)| *file == g.file && *name == g.name)
            .map(|(_, _, generation)| generation + 1)
            .max()
            .unwrap_or(0);
        if generation > 16 {
            let save_file = std::mem::replace(&mut self.file, g.file);
            self.err(g.decl.span(), format!("`{}` instantiates itself without end", g.name));
            self.file = save_file;
            return None;
        }
        let plain_is_built = g.code().1.type_parameters().is_none()
            || !self.generic_fns[g.file as usize]
                .values()
                .any(|gf| gf.code().1.node_id() == g.code().1.node_id());
        let scope = if seen == 0 && !plain_is_built { 0 } else { self.fresh_scope() };
        if scope != 0 {
            self.instance_generation.insert(scope, (g.file, g.name.clone(), generation));
        }
        if !ctor_origins.is_empty() {
            let (ctor_body_file, ctor_body) = g.code();
            let sym_base = self.graph.unit(ctor_body_file).sym_base;
            for &(i, ref cls) in &ctor_origins {
                if let Some(param) = ctor_body.params().items.get(i)
                    && let BindingPattern::BindingIdentifier(id) = &param.pattern
                    && let Some(local_sym) = id.symbol_id.get()
                {
                    let sym = SymbolId::from_usize(sym_base + local_sym.index());
                    self.param_ctor_origins.insert((scope, sym), cls.clone());
                }
            }
        }
        let mangled = format!(
            "{}${}",
            g.name,
            key.iter().map(|t| sanitise_name(&self.stable_spelling(t))).collect::<Vec<_>>().join(".")
        );
        let name = self.unique(&mangled);
        self.fn_instances.insert(id.clone(), name.clone());
        if self.erased_depth > 0 {
            self.erased_instance_names.insert(name.clone());
        }
        self.instance_args.insert(name.clone(), (g.clone(), args.clone()));

        let save_file = self.file;
        self.file = g.file;
        self.type_params.push(args.clone());
        let saved_composite = std::mem::replace(&mut self.composite, g.inner.clone());
        let mut params = self.param_types(g.decl.params());
        for (i, t) in &over {
            if let Some(slot) = params.get_mut(*i) {
                *slot = t.clone();
            }
        }
        let declared = match g.decl.return_type() {
            Some(annotation) => self.resolve(&annotation.type_annotation),
            None => Ty::Void,
        };
        let predicate = self.predicate_of(g.decl.return_type(), g.decl.params());
        let receiver = self.declared_receiver(g.decl.this_param());
        self.composite = saved_composite;
        self.type_params.pop();
        self.file = save_file;

        // The same question, for a free function. A generator's `ret` is
        // what its `return` hands back and what a caller sees is built from
        // that and `yields`.
        // A generator that did not say what it yields is read for it below,
        // once the instance has the signature its body is typed under.
        let unsaid = g.decl.is_generator() && g.decl.return_type().is_none();
        let (yields, returned, sent) = if unsaid {
            (Ty::Void, Ty::Void, Ty::Unknown)
        } else {
            self.yields_of(&declared, g.decl.is_generator(), g.decl.is_async(), g.decl.span())
        };
        let mut ret = if g.decl.is_generator() {
            returned
        } else {
            super::decl::unwrap_async(declared, g.decl.is_async())
        };
        if self.erased_depth > 0
            && ret == Ty::Never
            && g.decl
                .return_type()
                .is_some_and(|a| !super::decl::is_literal_never(&a.type_annotation))
        {
            ret = Ty::Unknown;
        }
        let n = params.len();
        let args_use = g.code().1.arguments_use();
        self.a.fns.insert(
            name.clone(),
            FnSig {
                function_kind: g.code().1.function_kind(),
                reads_arguments: args_use != super::ArgumentsUse::None,
                arguments_length_only: args_use == super::ArgumentsUse::LengthOnly,
                min_args: super::decl::required_args(g.decl.params()),
                rest: g.decl.params().rest.is_some(),
                is_async: g.decl.is_async(),
                is_generator: g.decl.is_generator(),
                yields,
                sent,
                ll_name: format!("@ts.{name}"),
                params,
                ret,
                param_repr: vec![Repr::Int; n],
                ret_repr: Repr::Int,
                receiver, properties: None, predicate,
            }.with_argument_tail(),
        );
        let (body_file, body) = g.code();
        self.a.instances.push(FnInstance {
            file: body_file,
            node: body.node_id(),
            scope,
            key: name.clone(),
        });
        let infer_return = g.decl.return_type().is_none();
        let constructor = matches!(&self.a.fns[&name].ret, Ty::Fn(sig) if sig.construct)
            || (self.resolving_callable_origin > 0
                && matches!(&self.a.fns[&name].ret, Ty::Unknown | Ty::Any | Ty::Fn(_)));
        if unsaid {
            let saved_file = self.file;
            let saved_scope = self.scope;
            self.file = body_file;
            self.scope = scope;
            self.type_params.push(args.clone());
            let saved_composite = std::mem::replace(&mut self.composite, g.inner.clone());
            let sig = self.a.fns[&name].clone();
            let found = self.infer_body_yield(body, &name, &sig);
            self.composite = saved_composite;
            self.type_params.pop();
            self.file = saved_file;
            self.scope = saved_scope;
            match found {
                Some(ty) => self.a.fns.get_mut(&name).unwrap().yields = ty,
                None => self.err(g.decl.span(), "this generator yields nothing a type can be read from; give it a `Generator<T>` return type"),
            }
        }
        if (infer_return || constructor) && !g.decl.is_generator() {
            if self.return_inference_depth >= 128 {
                self.err(g.decl.span(), "generic return inference expands beyond 128 nested instantiations");
            } else {
                let saved_file = self.file;
                let saved_scope = self.scope;
                self.file = body_file;
                self.scope = scope;
                self.type_params.push(args.clone());
                let saved_composite = std::mem::replace(&mut self.composite, g.inner.clone());
                self.return_inference_depth += 1;
                let sig = self.a.fns[&name].clone();
                let found = self.infer_body_return(body, &name, &sig);
                self.return_inference_depth -= 1;
                self.composite = saved_composite;
                self.type_params.pop();
                self.file = saved_file;
                self.scope = saved_scope;
                if self.probing && infer_return && matches!(found, None | Some(Ty::Error)) {
                    self.fn_instances.remove(&id);
                    self.a.fns.remove(&name);
                    self.instance_args.remove(&name);
                    self.a.callable_returns.remove(&name);
                    self.a.instances.retain(|inst| inst.key != name);
                    return None;
                }
                if infer_return && let Some(ty) = found
                    && !matches!(ty, Ty::Void | Ty::Never | Ty::Error)
                {
                    self.a.fns.get_mut(&name).unwrap().ret = ty;
                }
            }
        }
        self.pending_instances.push((g.clone(), args, scope, name.clone()));
        Some(name)
    }

    /// If `k` is a local class minted by an earlier instantiation of `g` whose
    /// `base` chain already passes through an earlier local class from the same
    /// `(file, node)` declaration, return that earliest local class so
    /// polymorphic recursion (e.g. `makeClass`'s `out.extend` calling
    /// `makeClass(this, ...)`) reaches a cached fixed point.
    fn collapse_recursive_local_class(&self, g: &GenericFn<'a>, k: &str) -> Option<String> {
        if !k.starts_with("local.") {
            return None;
        }
        let &(file, scope, class) = self.class_sources.get(k)?;
        if self
            .instance_generation
            .get(&scope)
            .is_none_or(|(f, name, _)| *f != g.file || *name != g.name)
        {
            return None;
        }
        let node = class.node_id();
        let mut earliest: Option<&str> = None;
        let mut cur = self.a.classes.get(k).and_then(|c| c.base.as_deref());
        let mut depth = 0;
        while let Some(base) = cur {
            if depth >= 64 {
                break;
            }
            depth += 1;
            if let Some(&(bf, _, bclass)) = self.class_sources.get(base)
                && bf == file
                && bclass.node_id() == node
            {
                earliest = Some(base);
            }
            cur = self.a.classes.get(base).and_then(|c| c.base.as_deref());
        }
        earliest.map(str::to_string)
    }

    fn collapse_recursive_local_ty(&self, g: &GenericFn<'a>, ty: &Ty) -> Option<Ty> {
        match ty {
            Ty::Class(k) => self.collapse_recursive_local_class(g, k).map(Ty::Class),
            Ty::Fn(f) => {
                if let Ty::Class(k) = &f.ret
                    && let Some(base) = self.collapse_recursive_local_class(g, k)
                {
                    let mut f2 = (**f).clone();
                    f2.ret = Ty::Class(base);
                    Some(Ty::Fn(Arc::new(f2)))
                } else {
                    None
                }
            }
            Ty::Opt(inner, n) => self.collapse_recursive_local_ty(g, inner).map(|c| c.opt_with(*n)),
            _ => None,
        }
    }

    /// A generic name read as a value, which is the body compiled at the
    /// widest each of its parameters admits.
    ///
    /// A slot holds one closure with one entry, so there is no instantiation
    /// to make per use and nothing to read an argument off: the position holds
    /// the widest the declaration admits, which is the constraint where a
    /// parameter has one and `unknown` where it has none. That is the sentence
    /// `declared_signature` already says for a signature written as a type,
    /// and the two have to agree: `export const fromOption: <A>(self:
    /// Option<A>) => Array<A> = Option.toArray` is the annotation on one side
    /// and the value on the other, and Effect writes 201 of them.
    ///
    /// The precision it costs is the same precision the erasure costs, and it
    /// is why a generic name in a value position is not the call it would be
    /// one character later.
    pub(super) fn generic_as_value(
        &mut self,
        g: &GenericFn<'a>,
        node: NodeId,
        hint: Option<&Ty>,
    ) -> Option<Ty> {
        let save = self.file;
        self.file = g.file;
        let seed: HashMap<String, Ty> =
            g.params.iter().map(|p| (p.name.clone(), Ty::Unknown)).collect();
        let quiet = std::mem::replace(&mut self.quiet, true);
        let once = self.bind_own_params(&g.params, seed, true);
        let mut args = self.bind_own_params(&g.params, once, false);
        // A position that declares a signature says what each parameter is
        // there, and the value is that instantiation: `tsc` infers from the
        // position's parameters to the declaration's, and its result where
        // they left one unsaid.
        if let Some(Ty::Fn(position)) = hint.map(Ty::inner)
            && !position.any
        {
            let names: Vec<String> = g.params.iter().map(|p| p.name.clone()).collect();
            let mut read: HashMap<String, Ty> = HashMap::default();
            if let (Some(declared), Some(receiver)) = (
                g.decl.this_param().and_then(|this| this.type_annotation.as_deref()),
                position.this_param.as_deref(),
            ) {
                let receiver = match receiver {
                    Ty::Iface(layout) => Ty::Shape(*layout),
                    other => other.clone(),
                };
                self.unify_ty(&declared.type_annotation, &receiver, &names, &mut read);
            }
            for (i, declared) in g.decl.params().items.iter().enumerate() {
                let passed = if position.rest {
                    let fixed = position.params.len().saturating_sub(1);
                    if i < fixed {
                        position.params.get(i).cloned()
                    } else {
                        match position.params.last().map(Ty::inner) {
                            Some(Ty::Array(elem)) => Some((**elem).clone()),
                            Some(Ty::Tuple(parts)) => parts.get(i - fixed).cloned(),
                            Some(Ty::Unknown | Ty::Any) => Some(Ty::Unknown),
                            _ => None,
                        }
                    }
                } else {
                    position.params.get(i).cloned()
                };
                if let (Some(annotation), Some(passed)) = (declared.type_annotation.as_deref(), passed) {
                    if !declared.optional {
                        self.unify_nested += 1;
                    }
                    self.unify_ty(&annotation.type_annotation, &passed, &names, &mut read);
                    if !declared.optional {
                        self.unify_nested -= 1;
                    }
                }
            }
            if let Some(annotation) = g.decl.return_type() {
                let mut answered: HashMap<String, Ty> = HashMap::default();
                self.unify_ty(&annotation.type_annotation, &position.ret, &names, &mut answered);
                for (name, ty) in answered {
                    if !matches!(ty, Ty::Error | Ty::Never) {
                        read.entry(name).or_insert(ty);
                    }
                }
            }
            for (name, ty) in read {
                if ty == Ty::Error {
                    continue;
                }
                if matches!(ty, Ty::Never | Ty::Unknown | Ty::Any)
                    && args
                        .get(&name)
                        .is_some_and(|existing| !matches!(existing, Ty::Unknown | Ty::Any))
                {
                    continue;
                }
                args.insert(name, ty);
            }
        }
        self.quiet = quiet;
        self.file = save;
        self.erased_depth += 1;
        let key = self.instantiate_fn(g, args, &[]);
        self.erased_depth -= 1;
        let key = key?;
        self.erased_instance_names.insert(key.clone());
        let sig = self.a.fns.get(&key)?.clone();
        self.a.fn_value.insert((self.scope, node), key);
        Some(Ty::Fn(Arc::new(sig.as_value())))
    }

    /// A scope number nothing else is using, for a body whose types cannot
    /// live in the program's own maps.
    pub(super) fn fresh_scope(&mut self) -> u32 {
        self.scope_n += 1;
        self.scope_n
    }

    /// The class one set of type arguments produces, by the name everything
    /// downstream calls it.
    ///
    /// `Box<number>` and `Box<string>` are two classes: two field lists at two
    /// sets of offsets, two vtables where there is a hierarchy, and two of
    /// every method over them. Nothing is shared and nothing is boxed to fit a
    /// shape it does not have, which is the whole reason a type parameter is
    /// resolved here rather than erased.
    /// An open instance, one a `new` made without pinning an argument but to
    /// `any`, read in a class instance where it met one specific instance
    /// last reading is that instance; one it has not met is filed against the
    /// context it was read in, so a meeting can be recorded.
    pub(super) fn instantiate_class(
        &mut self,
        span: Span,
        g: &GenericClass<'a>,
        mut args: HashMap<String, Ty>,
        open: bool,
    ) -> Option<String> {
        if !open {
            return self.instantiate_class_at(span, g, args);
        }
        let site: super::Site = ((g.file, g.decl.node_id()), self.instance_context());
        if let Some(key) = self.rebound.get(&site) {
            args = g.params.iter().map(|p| p.name.clone()).zip(key.iter().cloned()).collect();
            return self.instantiate_class_at(span, g, args);
        }
        let name = self.instantiate_class_at(span, g, args)?;
        let sites = self.open_sites.entry(name.clone()).or_default();
        if !sites.contains(&site) {
            sites.push(site);
        }
        Some(name)
    }

    fn instantiate_class_at(
        &mut self,
        span: Span,
        g: &GenericClass<'a>,
        args: HashMap<String, Ty>,
    ) -> Option<String> {
        let mut args = args;
        // A class whose own non-static member signatures name itself at
        // `any`/`unknown` (e.g. `FiberImpl<A = any, E = any>` declaring
        // `_parent: FiberImpl<any, any>` and `_children: Set<FiberImpl<any, any>>`)
        // or at its own default/constraint type (e.g. `Union<A extends AST = AST>`
        // declaring `recur(...): Union<AST>`) shares one erased layout across
        // those parameters so `this` and self-typed fields have identical
        // runtime representations.
        let self_erased = self.self_erased_class_params(g.file, g.decl, &g.name, &g.params);
        let force_erased = self.erased_classes.contains(&(g.file, g.decl.node_id()));
        let mut any_self_erased = false;
        for (p, erase) in g.params.iter().zip(self_erased) {
            let erase = if force_erased && matches!(erase, SelfErased::None) {
                SelfErased::Unknown
            } else {
                erase
            };
            match erase {
                SelfErased::None => {}
                SelfErased::Unknown => {
                    if args.contains_key(&p.name) {
                        args.insert(p.name.clone(), Ty::Unknown);
                        any_self_erased = true;
                    }
                }
                SelfErased::Default(def) => {
                    if args.contains_key(&p.name) {
                        let save_file = self.file;
                        let save_params = std::mem::take(&mut self.type_params);
                        self.file = g.file;
                        let canonical = self.resolve(def);
                        self.type_params = save_params;
                        self.file = save_file;
                        args.insert(p.name.clone(), canonical);
                        any_self_erased = true;
                    }
                }
            }
        }
        let key: Vec<Ty> =
            g.params.iter().filter_map(|p| args.get(&p.name).cloned()).collect();
        // A parameter no value reaches picks nothing: every instance at it is
        // one class, typed at the parameter's constraint.
        let phantom = self.phantom_params(g.file, GenericDecl::Class(g.decl), &g.params);
        for (p, unseen) in g.params.iter().zip(phantom) {
            if unseen && args.contains_key(&p.name) {
                args.insert(p.name.clone(), Ty::Unknown);
            }
            // A string literal is a string at run time, and a class is one
            // instance per representation: a parameter that is a string by
            // its constraint takes `string`, rather than every route path
            // Hono writes making a `Context` and a `HonoBase` of its own.
            // Keep the literal where the class declares a `readonly` field
            // typed directly as the parameter (e.g. `declare readonly _tag: Tag`),
            // which is a discriminant rather than a phantom/route parameter.
            let names_param = |ty: &TSType<'_>| -> bool {
                let mut cur = ty;
                while let TSType::TSParenthesizedType(p) = cur {
                    cur = &p.type_annotation;
                }
                matches!(
                    cur,
                    TSType::TSTypeReference(r)
                        if r.type_arguments.is_none()
                            && matches!(&r.type_name, TSTypeName::IdentifierReference(id) if id.name.as_str() == p.name.as_str())
                )
            };
            let is_readonly_tag = g.decl.body.body.iter().any(|el| match el {
                ClassElement::PropertyDefinition(pd) if !pd.r#static && pd.readonly => {
                    pd.type_annotation
                        .as_ref()
                        .is_some_and(|a| names_param(&a.type_annotation))
                }
                ClassElement::MethodDefinition(m) if m.kind == MethodDefinitionKind::Constructor => {
                    m.value.params.items.iter().any(|param| {
                        param.readonly
                            && param
                                .type_annotation
                                .as_ref()
                                .is_some_and(|a| names_param(&a.type_annotation))
                    })
                }
                _ => false,
            });
            if matches!(p.constraint, Some(TSType::TSStringKeyword(_)))
                && !is_readonly_tag
                && args.get(&p.name).is_some_and(|t| matches!(t, Ty::StrLit(_) | Ty::StrSet(_)))
            {
                args.insert(p.name.clone(), Ty::Str);
            }
        }
        for p in &g.params {
            if let Some(t) = args.get(&p.name).cloned() {
                let settled = args.clone();
                let t = self.unknown_at_constraint(p, g.file, &settled, t);
                let t = normalize_any_to_unknown(t);
                args.insert(p.name.clone(), t);
            }
        }
        // Found by what the body is typed under, so an `unknown` argument and
        // the constraint it is read as name one class rather than two with
        // the same body. What was written stays the instance's origin, which
        // is what `class_twins` relates.
        let settled: Vec<Ty> =
            g.params.iter().filter_map(|p| args.get(&p.name).cloned()).collect();
        if key.len() != g.params.len() {
            self.err(span, format!("`{}` needs every type argument here", g.name));
            return None;
        }
        let id = (g.file, g.name.clone(), settled);
        if let Some(k) = self.class_instances.get(&id) {
            return Some(k.clone());
        }
        // A class whose own field mentions itself through a parameter that
        // grows never bottoms out, and each round is a whole layout rather
        // than a lookup. The chain is named rather than searched to the end.
        if self.class_depth > 32 {
            self.err(
                span,
                format!(
                    "`{}` instantiates itself without end: each `{}` asks for one \
                     over a bigger type argument",
                    g.name, g.name
                ),
            );
            return None;
        }
        let mangled = format!(
            "{}${}",
            g.name,
            key.iter()
                .map(|t| sanitise_name(&self.stable_spelling(t)))
                .collect::<Vec<_>>()
                .join(".")
        );
        let name = self.unique(&mangled);
        // Filed before the members are read, so a class holding one of itself
        // finds the name rather than instantiating again.
        self.class_instances.insert(id, name.clone());
        if any_self_erased {
            self.self_erased_classes.insert(name.clone());
        }
        if super::decl::declares_statics(g.decl) {
            let decl = (g.file, g.decl.node_id());
            match self.a.static_home.get(&decl) {
                Some(home) => {
                    let home = home.clone();
                    self.a.static_level.insert(name.clone(), home);
                }
                None => {
                    self.a.static_home.insert(decl, name.clone());
                }
            }
        }
        self.a.class_origin.insert(name.clone(), (g.name.clone(), key.clone()));
        self.a.class_declarations.insert(name.clone(), (g.file, g.decl.node_id(), key));
        self.a.class_order.push(name.clone());
        self.forget_members(&name);
        self.a.classes.insert(name.clone(), super::decl::blank_class(name.clone()));
        // Named here and laid out once the callable whose signatures named it
        // has its type: `HonoBase<...>`'s field `use` is the interface whose
        // `use(...)` answers that class, and laid out now it would hold the
        // reservation rather than the function type it is.
        if self.reading_callables > 0 {
            self.deferred_layouts.push((g.clone(), args, name.clone()));
            return Some(name);
        }
        self.lay_out_instance(g, args, &name);
        Some(name)
    }

    /// The instances `relayouts` holds whose bases have now been read, laid
    /// out again from nothing.
    pub(super) fn relay_out(&mut self) {
        let pending = std::mem::take(&mut self.relayouts);
        for (g, args, name) in pending {
            let mut base = self.a.classes.get(&name).and_then(|ci| ci.base.clone());
            let mut ready = true;
            while let Some(b) = base {
                if !self.defined.contains(&b) {
                    ready = false;
                    break;
                }
                base = self.a.classes.get(&b).and_then(|ci| ci.base.clone());
            }
            if !ready || self.flattened.contains(&name) {
                self.relayouts.push((g, args, name));
                continue;
            }
            self.forget_members(&name);
            self.a.classes.insert(name.clone(), super::decl::blank_class(name.clone()));
            self.define_instance(&g, &args, &name);
        }
    }

    /// The classes named while a callable's signatures were read, laid out
    /// now that nothing is being read.
    pub(super) fn lay_out_deferred(&mut self) {
        while self.reading_callables == 0
            && let Some((g, args, name)) = self.deferred_layouts.pop()
        {
            self.lay_out_instance(&g, args, &name);
        }
    }

    /// One instance's members, under its arguments, in the scope its
    /// declaration was written in.
    fn lay_out_instance(&mut self, g: &GenericClass<'a>, args: HashMap<String, Ty>, name: &str) {
        let name = name.to_string();
        self.define_instance(g, &args, &name);
        // The first instantiation types into the program's own maps, so a
        // class with one of them costs nothing extra and everything
        // downstream sees it as a class the program declared.
        self.registered_instance(g, args, name);
    }

    /// The instance's base and members, read under its arguments.
    fn define_instance(&mut self, g: &GenericClass<'a>, args: &HashMap<String, Ty>, name: &str) {
        let save_file = self.file;
        let save_params = std::mem::take(&mut self.type_params);
        // A class expression's base is what its heritage evaluates to in the
        // scope that wrote it, which is where its node is filed; an instance
        // made from a call elsewhere reads it there.
        let home = self.a.local_class_nodes.keys().find(|(_, n)| *n == g.decl.node_id()).map(|(s, _)| *s);
        let save_scope = self.scope;
        if let Some(home) = home {
            self.scope = home;
        }
        self.file = g.file;
        self.type_params.push(args.clone());
        self.class_depth += 1;
        self.record_base(g.decl, name);
        self.define_class(g.decl, &g.name, name);
        self.apply_base_extras(name);
        self.class_depth -= 1;
        self.type_params.pop();
        self.type_params = save_params;
        self.file = save_file;
        self.scope = save_scope;
        if self.class_depth == 0 && self.reading_callables == 0 && self.expanding.is_empty() {
            self.lay_out_deferred();
        }

        // Where the declarations are still being collected this runs before
        // `resolve_hierarchy` and where a use is being typed it runs long
        // after, so the merge happens here either way and `flattened` is what
        // stops it happening twice. A base not yet read is left to
        // `resolve_hierarchy`, since merging with it now would merge nothing
        // and mark it done.
        let mut base = self.a.classes.get(name).and_then(|ci| ci.base.clone());
        let mut bases_read = true;
        while let Some(b) = base {
            if !self.defined.contains(&b) {
                bases_read = false;
                break;
            }
            base = self.a.classes.get(&b).and_then(|ci| ci.base.clone());
        }
        if bases_read {
            self.flatten_class(name, &mut Vec::new());
        } else {
            self.relayouts.push((g.clone(), args.clone(), name.to_string()));
        }
    }

    fn registered_instance(&mut self, g: &GenericClass<'a>, args: HashMap<String, Ty>, name: String) {
        let seen = self
            .class_instances
            .keys()
            .filter(|(f, n, _)| *f == g.file && *n == g.name)
            .count();
        let scope = if seen <= 1 { 0 } else { self.fresh_scope() };
        // Declaration collection precedes allocation of the instance scope.
        // Publish that scope to the source record used by later inference.
        if let Some(source) = self.class_sources.get_mut(&name) { source.1 = scope; }
        self.a.class_instances.push(ClassInstance {
            file: g.file,
            node: g.decl.node_id(),
            scope,
            key: name.clone(),
        });
        self.class_args.insert(name.clone(), args.clone());
        self.pending_classes.push((g.clone(), args, scope, name.clone()));
        if self.initializers_ready {
            self.bound_method_instances_for(&name);
            self.infer_members_of_class(&name);
        }
    }

    /// The generic class a name reaches, wherever it was declared.
    pub(super) fn generic_class(&self, name: &str) -> Option<GenericClass<'a>> {
        self.generic_class_in(name, self.file)
    }

    /// The same, in a file that is not the one being read. `class_key_in` says
    /// why the file is a parameter here rather than `self.file`.
    pub(super) fn generic_class_in(
        &self,
        name: &str,
        home: FileId,
    ) -> Option<GenericClass<'a>> {
        self.generic_classes[home as usize].get(name).cloned()
    }

    /// The generic class an expression names, for construction or inheritance.
    ///
    /// A class the program declared without parameters is not one of these
    /// and goes through `new_target`, which answers a key rather than a
    /// declaration.
    pub(super) fn generic_class_value(&self, callee: &Expression<'a>) -> Option<GenericClass<'a>> {
        match callee.without_parentheses() {
            Expression::Identifier(id) => {
                if let Some(g) = self.sym_of(id).and_then(|s| self.local_generic_classes.get(&s)) {
                    return Some(g.clone());
                }
                let local = id.name.as_str();
                if self.class_key(local).is_some() {
                    return None;
                }
                self.generic_class(local)
            }
            Expression::StaticMemberExpression(m) => {
                let Dep::File(f) = self.module_of(&m.object)? else { return None };
                let prop = m.property.name.as_str();
                self.exports[f as usize].get(prop)?.generic_class.clone()
            }
            _ => None,
        }
    }

    /// The class `new C<...>(...)` builds, from what was written and what the
    /// constructor was handed.
    pub(super) fn new_class(&mut self, n: &'a NewExpression<'a>) -> Option<Option<String>> {
        let g = self.generic_class_value(&n.callee)?;
        let written: Vec<&'a TSType<'a>> = match &n.type_arguments {
            Some(a) => a.params.iter().collect(),
            None => Vec::new(),
        };
        // A constructor's parameters are where the arguments are read from,
        // exactly as a function's are. A class with none says nothing, so the
        // arguments have to be written or come from a default.
        let ctor = g.decl.body.body.iter().find_map(|el| {
            let ClassElement::MethodDefinition(m) = el else { return None };
            (m.kind == MethodDefinitionKind::Constructor).then(|| {
                (
                    &m.value.params.items,
                    m.value.params.rest.as_ref().and_then(|r| rest_type(r)),
                )
            })
        });
        let empty: &'a [FormalParameter<'a>] = &[];
        let save = self.file;
        let args = self.read_type_args(
            CallSite { span: n.span, node: Some(n.node_id()) },
            &g.name,
            &g.params,
            g.file,
            &written,
            Decl {
                params: ctor.map(|(items, _)| items.as_slice()).unwrap_or(empty),
                rest: ctor.and_then(|(_, rest)| rest),
                ret: None,
            },
            &n.arguments,
            None,
        );
        self.file = save;
        let Some(args) = args else { return Some(None) };
        // Open where what was read says nothing: each argument `any`, written,
        // inferred or the default, or a default that is not, and one at
        // least `any`. `new Context(req, { notFoundHandler })` with a handler
        // of `NotFoundHandler<any>` is one.
        let mut any = false;
        let mut pinned = false;
        for (i, p) in g.params.iter().enumerate() {
            match written.get(i) {
                Some(TSType::TSAnyKeyword(_)) => any = true,
                Some(_) => pinned = true,
                None if self.defaulted_args.contains(&p.name) => {
                    any |= matches!(p.default, Some(TSType::TSAnyKeyword(_)));
                }
                None if args.get(&p.name) == Some(&Ty::Any) => any = true,
                None => pinned = true,
            }
        }
        Some(self.instantiate_class(n.span, &g, args, any && !pinned))
    }

    /// The class instance an open instance is read in: the one being
    /// defined, or the one whose body is being typed.
    fn instance_context(&self) -> Option<String> {
        self.defining_class.clone().or_else(|| self.cur_class.clone())
    }

    /// An open instance of a generic class meeting a specific instance of the
    /// same class, anywhere in the two types: in the context the meeting
    /// happens in, the open one is that instance next reading, and this one
    /// goes on as if it were. A context whose open instance meets two
    /// specific ones keeps neither, and the meeting is refused.
    pub(super) fn rebind_unpinned(&mut self, got: &Ty, want: &Ty) -> bool {
        if self.quiet || self.probing || self.speculative {
            return false;
        }
        let mut pairs = Vec::new();
        class_pairs(got, want, &mut pairs, 0);
        let here = self.instance_context();
        let mut met = false;
        for (a, b) in pairs {
            let same_class = |k: &str| self.a.class_declarations.get(k).map(|(f, node, _)| (*f, *node));
            if same_class(&a).is_none() || same_class(&a) != same_class(&b) {
                continue;
            }
            let (open, specific) = match (self.open_sites.contains_key(&a), self.open_sites.contains_key(&b)) {
                (true, false) => (a, b),
                (false, true) => (b, a),
                _ => continue,
            };
            let Some((_, key)) = self.a.class_origin.get(&specific).cloned() else { continue };
            let all = self.open_sites.get(&open).cloned().unwrap_or_default();
            let sites: Vec<super::Site> = all.iter().filter(|(_, ctx)| *ctx == here).cloned().collect();
            if sites.is_empty() {
                continue;
            }
            for site in sites {
                let entry = self.rebinds.entry(site).or_insert_with(|| Some(key.clone()));
                if entry.as_ref() != Some(&key) {
                    *entry = None;
                    return false;
                }
            }
            met = true;
        }
        met
    }

    /// The arguments each open site takes next reading, leaving out the
    /// sites whose value flowed into two instances.
    pub(super) fn rebinds_found(&self) -> HashMap<super::Site, Vec<Ty>> {
        self.rebinds.iter().filter_map(|(site, key)| Some((site.clone(), key.clone()?))).collect()
    }

    /// Generic class declarations that have both an instantiated erased
    /// specialization (all type args `unknown`/`any`) and an uninstantiated
    /// concrete specialization (e.g. `new HashMapImpl<any, any>(...)` paired
    /// with `self as HashMapImpl<K, V>`). Erasing such declarations to one
    /// canonical `unknown` specialization ensures runtime downcasts match the
    /// constructed instances.
    pub(super) fn erased_classes_found(&self) -> HashSet<(FileId, NodeId)> {
        // Any base class of an instantiated class is itself constructed via
        // `super(...)`, and any specialization extended by a subclass must keep
        // its concrete type parameters (e.g. `Socket extends Duplex<string |
        // Buffer, Buffer>` -> `Readable<string | Buffer>`).
        let mut live_constructed: HashSet<&str> = HashSet::default();
        let mut extended_bases: HashSet<&str> = HashSet::default();
        for info in self.a.classes.values() {
            if let Some(base) = info.base.as_deref() {
                extended_bases.insert(base);
            }
        }
        for cls in &self.a.instantiated {
            let mut cur = Some(cls.as_str());
            while let Some(name) = cur {
                if !live_constructed.insert(name) {
                    break;
                }
                cur = self.a.classes.get(name).and_then(|info| info.base.as_deref());
            }
        }
        let mut by_decl: HashMap<(FileId, NodeId), (bool, bool, bool)> = HashMap::default();
        for (cls, (_, args)) in &self.a.class_origin {
            if args.is_empty() {
                continue;
            }
            let Some(&(file, node, _)) = self.a.class_declarations.get(cls) else {
                continue;
            };
            let all_erased = args.iter().all(|t| matches!(t.inner(), Ty::Unknown | Ty::Any));
            let constructed = live_constructed.contains(cls.as_str());
            let is_base = extended_bases.contains(cls.as_str());
            let entry = by_decl.entry((file, node)).or_insert((false, false, false));
            if all_erased && constructed {
                entry.0 = true;
            } else if !all_erased {
                if constructed || is_base {
                    entry.2 = true;
                } else {
                    entry.1 = true;
                }
            }
        }
        by_decl
            .into_iter()
            .filter_map(|(decl, (has_inst_erased, has_uninst_concrete, has_live_concrete))| {
                (has_inst_erased && has_uninst_concrete && !has_live_concrete).then_some(decl)
            })
            .collect()
    }

    /// `C<A, B>` in a type position.
    pub(super) fn class_ref(
        &mut self,
        span: Span,
        name: &str,
        written: super::decl::TypeArgs<'_, 'a>,
        home: FileId,
    ) -> Option<Ty> {
        let g = self.generic_class_in(name, home)?;
        let args = self.bind_type_args(span, name, g.file, &g.params, written)?;
        Some(Ty::Class(self.instantiate_class(span, &g, args, false)?))
    }

    /// Types every class body an instantiation asked for, and every body those
    /// ask for in turn.
    pub(super) fn drain_class_instances(&mut self) {
        let mut guard = 0;
        while let Some((g, args, scope, name)) = self.pending_classes.pop() {
            if !self.evaluated.contains(&g.file) {
                continue;
            }
            guard += 1;
            if guard > 4096 {
                self.err(g.decl.span, format!("`{}` instantiates itself without end", g.name));
                return;
            }
            let save_file = self.file;
            let save_scope = self.scope;
            let save_params = std::mem::take(&mut self.type_params);
            self.file = g.file;
            self.scope = scope;
            self.type_params.push(args);
            self.tc_class_body(g.decl, &name);
            self.type_params.pop();
            self.type_params = save_params;
            self.scope = save_scope;
            self.file = save_file;
        }
    }

    /// Types every body a call site asked for, and every body those ask for in
    /// turn. A generic function calling another is why this is a queue.
    pub(super) fn drain_instances(&mut self) {
        // Counted per generic: a program the size of Effect drains more than
        // this many instances in all, and a count over all of them refused
        // whichever function happened to come next.
        let mut drained: HashMap<(FileId, String), u32> = HashMap::default();
        while let Some((g, args, scope, name)) = self.pending_instances.pop() {
            let n = drained.entry((g.file, g.name.clone())).or_default();
            *n += 1;
            if *n > 4096 {
                let save_file = std::mem::replace(&mut self.file, g.file);
                self.err(g.decl.span(), format!("`{}` instantiates itself without end", g.name));
                self.file = save_file;
                return;
            }
            let (body_file, body) = g.code();
            if !body.has_body() {
                continue;
            }
            let Some(sig) = self.a.fns.get(&name).cloned() else { continue };
            let save_file = self.file;
            let save_scope = self.scope;
            self.file = body_file;
            self.scope = scope;
            self.type_params.push(args);
            let saved_composite = std::mem::replace(&mut self.composite, g.inner.clone());
            let erased = self.erased_instance_names.contains(&name);
            if erased {
                self.erased_depth += 1;
            }
            self.tc_body_of(body, &name, &sig);
            if erased {
                self.erased_depth -= 1;
            }
            self.composite = saved_composite;
            self.type_params.pop();
            self.scope = save_scope;
            self.file = save_file;
        }
    }
}

/// The value a literal writes for a property, if it writes one.
fn object_property<'x>(
    o: &'x ObjectExpression<'x>,
    name: &str,
) -> Option<&'x Expression<'x>> {
    o.properties.iter().find_map(|p| {
        let ObjectPropertyKind::ObjectProperty(prop) = p else { return None };
        (prop_name(&prop.key).as_deref() == Some(name)).then_some(&prop.value)
    })
}

/// Whether this type mentions a parameter nothing has settled yet, at any
/// depth.
///
/// A hint for a context-sensitive argument is only worth taking where every
/// parameter it is written over is decided. `(a: A) => B` with `A` settled and
/// `B` the question is such a hint for the parameter and not for the return;
/// `(a: Array<A>) => B` with `A` still open is not one at all, and typing the
/// lambda against it would answer with a guess.
fn mentions_unsettled(t: &TSType<'_>, names: &[String], out: &HashMap<String, Ty>) -> bool {
    struct Walk<'w> {
        names: &'w [String],
        out: &'w HashMap<String, Ty>,
        found: bool,
    }
    impl<'x> oxc_ast_visit::Visit<'x> for Walk<'_> {
        fn visit_ts_type_reference(&mut self, r: &TSTypeReference<'x>) {
            if let TSTypeName::IdentifierReference(id) = &r.type_name {
                let n = id.name.as_str();
                if self.names.iter().any(|p| p == n) && !self.out.contains_key(n) {
                    self.found = true;
                }
            }
            oxc_ast_visit::walk::walk_ts_type_reference(self, r);
        }
    }
    let mut w = Walk { names, out, found: false };
    oxc_ast_visit::Visit::visit_ts_type(&mut w, t);
    w.found
}

/// The type a rest parameter declares, if it declares one.
pub(super) fn rest_type<'x>(r: &'x FormalParameterRest<'x>) -> Option<&'x TSType<'x>> {
    Some(&r.type_annotation.as_ref()?.type_annotation)
}

/// What one element of a rest parameter's declared type is.
fn rest_element<'x>(t: &'x TSType<'x>) -> Option<&'x TSType<'x>> {
    match t {
        TSType::TSArrayType(a) => Some(&a.element_type),
        TSType::TSTypeReference(r) => {
            let TSTypeName::IdentifierReference(id) = &r.type_name else { return None };
            if !matches!(id.name.as_str(), "Array" | "ReadonlyArray") {
                return None;
            }
            r.type_arguments.as_ref()?.params.first()
        }
        _ => None,
    }
}

/// The parameter this type names, if it names one of them.
fn param_named(t: &TSType<'_>, names: &[String]) -> Option<String> {
    let TSType::TSTypeReference(r) = t else { return None };
    let TSTypeName::IdentifierReference(id) = &r.type_name else { return None };
    let n = id.name.as_str();
    names.iter().any(|p| p == n).then(|| n.to_string())
}

impl<'a> Infer<'a> {
    /// What a generic interface of call signatures was instantiated with,
    /// read back off the function type it resolved to.
    ///
    /// The declaration's own signature is matched against the value's, in the
    /// interface's own parameter names, and the answers come back in the order
    /// the declaration lists them. That is the same walk a call site makes to
    /// read a type argument off an argument, one level down.
    fn callable_iface_args(&mut self, target_file: FileId, name: &str, got: &Ty) -> Option<Vec<Ty>> {
        let file = target_file as usize;
        let (from, d) = self.generic_shapes[file].get(name).copied()?;
        let params: Vec<crate::infer::TypeParam<'a>> =
            d.type_parameters.as_ref().map(|ps| type_params_of(ps)).unwrap_or_default();
        if params.is_empty() {
            return None;
        }
        // All of them, or the interface is a layout with a callable in it and
        // this is not the question.
        let mut sigs = d.body.body.iter().filter_map(|m| match m {
            TSSignature::TSCallSignatureDeclaration(c) => Some(c),
            _ => None,
        });
        let (Some(sig), None) = (sigs.next(), sigs.next()) else { return None };
        if d.body.body.len() != 1 {
            return None;
        }
        let names: Vec<String> = params.iter().map(|p| p.name.clone()).collect();
        let mut out: HashMap<String, Ty> = HashMap::default();
        let Ty::Fn(f) = got.inner().clone() else { return None };
        let save = self.file;
        self.file = from;
        for (i, p) in sig.params.items.iter().enumerate() {
            let (Some(ann), Some(g)) = (p.type_annotation.as_ref(), f.params.get(i)) else {
                continue;
            };
            let g = g.clone();
            self.unify_ty(&ann.type_annotation, &g, &names, &mut out);
        }
        if let Some(r) = &sig.return_type {
            let ret = f.ret.clone();
            self.unify_ty(&r.type_annotation, &ret, &names, &mut out);
        }
        self.file = save;
        // A position the signature never names contributes nothing, and a
        // caller reading them positionally needs every one, so this answers
        // only where all of them were found.
        names.iter().map(|n| out.get(n).cloned()).collect()
    }

    /// Match a generic interface `name`'s declared properties against a
    /// structural layout `shape_idx` (e.g. a `ServiceClass` constructor's
    /// static `properties` matched against `Context.Key<I, S>`).
    fn shape_iface_args(
        &mut self,
        target_file: FileId,
        name: &str,
        shape_idx: u32,
        passed: &[&'a TSType<'a>],
        names: &[String],
        out: &mut HashMap<String, Ty>,
    ) -> bool {
        if let Some((from, args)) = self.a.shape_origin.get(&shape_idx).cloned()
            && from == name
        {
            self.unify_nested += 1;
            for (w, g) in passed.iter().zip(&args) {
                self.unify_ty(w, g, names, out);
            }
            self.unify_nested -= 1;
            return true;
        }
        let file = target_file as usize;
        let Some((from, d)) = self.generic_shapes[file].get(name).copied() else {
            return false;
        };
        let params: Vec<crate::infer::TypeParam<'a>> =
            d.type_parameters.as_ref().map(|ps| type_params_of(ps)).unwrap_or_default();
        if params.is_empty() {
            return false;
        }
        let Some(fields) = self.a.shapes.get(shape_idx as usize).map(|s| s.fields.clone()) else {
            return false;
        };
        let guard_key = (from, name.to_string(), shape_idx);
        if !self.unifying_shape_ifaces.insert(guard_key.clone()) {
            return false;
        }
        let inner_names: Vec<String> = params.iter().map(|p| p.name.clone()).collect();
        let mut inner: HashMap<String, Ty> = HashMap::default();
        let save = self.file;
        self.file = from;
        for m in &d.body.body {
            let TSSignature::TSPropertySignature(prop) = m else { continue };
            let Some(pname) = prop_name(&prop.key).or_else(|| self.key_name(&prop.key)) else {
                continue;
            };
            let Some(ann) = &prop.type_annotation else { continue };
            let Some(field) = fields.iter().find(|f| f.name == pname) else { continue };
            let held = field.ty.clone();
            self.unify_ty(&ann.type_annotation, &held, &inner_names, &mut inner);
        }
        self.file = save;
        self.unifying_shape_ifaces.remove(&guard_key);
        if inner.is_empty() {
            return false;
        }
        self.unify_nested += 1;
        for (w, p) in passed.iter().zip(&params) {
            let Some(t) = inner.get(&p.name).cloned() else { continue };
            self.unify_ty(w, &t, names, out);
        }
        self.unify_nested -= 1;
        true
    }
}

struct UnifyHints<'b, 'a> {
    decl_file: FileId,
    entry: &'b HashMap<String, Ty>,
    ret_hints: &'b HashMap<String, Ty>,
    g_params: &'b [TypeParam<'a>],
}

/// Whether a parameter's type holds a layout anywhere a call may hand it a
/// different one, or is an iterable a call may hand any of.
fn holds_layout(t: &Ty) -> bool {
    match t.inner() {
        Ty::Shape(_) | Ty::Union(_) | Ty::Gen(..) | Ty::Unknown => true,
        // A union inside a container is a tagged cell per element, which a
        // container of one of its members is not, and a `Function` is every
        // closure at once. At the top a union is a union of containers.
        Ty::Sum(_) => true,
        Ty::Fn(f) if **f == crate::ty::FnTy::any_fn() => true,
        Ty::Array(e) | Ty::Set(e) => holds_layout(e),
        Ty::Map(_, v) => holds_layout(v),
        Ty::Tuple(items) => items.iter().any(holds_layout),
        _ => false,
    }
}

/// Where type arguments are read for: the span a refusal names and the call
/// whose inference the check stage holds, absent for a heritage clause.
#[derive(Clone, Copy)]
pub(super) struct CallSite {
    pub span: Span,
    pub node: Option<NodeId>,
}

/// The pairs of class instances two types hold in the same position: the
/// types themselves, a function's parameters and result, an element.
fn class_pairs(got: &Ty, want: &Ty, out: &mut Vec<(String, String)>, depth: usize) {
    if depth > 8 {
        return;
    }
    match (got.inner(), want.inner()) {
        (Ty::Class(a), Ty::Class(b)) if a != b => out.push((a.clone(), b.clone())),
        (Ty::Fn(f), Ty::Fn(g)) => {
            for (x, y) in f.params.iter().zip(&g.params) {
                class_pairs(x, y, out, depth + 1);
            }
            class_pairs(&f.ret, &g.ret, out, depth + 1);
        }
        (Ty::Array(x), Ty::Array(y))
        | (Ty::Promise(x), Ty::Promise(y))
        | (Ty::Set(x), Ty::Set(y))
        | (Ty::Dict(x), Ty::Dict(y)) => class_pairs(x, y, out, depth + 1),
        (Ty::Tuple(xs), Ty::Tuple(ys)) => {
            for (x, y) in xs.iter().zip(ys.iter()) {
                class_pairs(x, y, out, depth + 1);
            }
        }
        _ => {}
    }
}

/// A generic declaration whose type parameters are asked whether they reach
/// a value.
#[derive(Clone, Copy)]
pub(super) enum GenericDecl<'a> {
    Class(&'a Class<'a>),
    Interface(&'a TSInterfaceDeclaration<'a>),
    Alias(&'a TSType<'a>),
}

impl<'a> GenericDecl<'a> {
    fn node(self) -> NodeId {
        match self {
            GenericDecl::Class(c) => c.node_id(),
            GenericDecl::Interface(d) => d.node_id(),
            GenericDecl::Alias(t) => t.node_id(),
        }
    }

    /// Every reference to a type named `name` in the declaration.
    fn references(self, name: &str) -> Vec<NodeId> {
        struct Finder<'n> {
            name: &'n str,
            found: Vec<NodeId>,
        }
        impl<'b> oxc_ast_visit::Visit<'b> for Finder<'_> {
            fn visit_ts_type_reference(&mut self, it: &TSTypeReference<'b>) {
                if let TSTypeName::IdentifierReference(id) = &it.type_name
                    && id.name == self.name
                {
                    self.found.push(it.node_id());
                }
                oxc_ast_visit::walk::walk_ts_type_reference(self, it);
            }
        }
        let mut f = Finder { name, found: Vec::new() };
        match self {
            GenericDecl::Class(c) => oxc_ast_visit::Visit::visit_class(&mut f, c),
            GenericDecl::Interface(d) => oxc_ast_visit::Visit::visit_ts_interface_declaration(&mut f, d),
            GenericDecl::Alias(t) => oxc_ast_visit::Visit::visit_ts_type(&mut f, t),
        }
        f.found
    }
}

impl<'a> Infer<'a> {
    pub(super) fn self_erased_class_params(
        &mut self,
        file: FileId,
        decl: &'a Class<'a>,
        name: &str,
        params: &[TypeParam<'a>],
    ) -> Vec<SelfErased<'a>> {
        let key = (file, decl.node_id());
        if let Some(known) = self.self_erased.get(&key) {
            return known.clone();
        }
        let mut merged: Option<Vec<TypeParam<'a>>> = None;
        if params.iter().any(|p| p.default.is_none() || p.constraint.is_none())
            && self.constructs_named_decl(file, decl.node_id(), name)
            && let Some((_, iface)) =
                self.generic_shapes.get(file as usize).and_then(|m| m.get(name)).copied()
            && let Some(ps) = &iface.type_parameters
        {
            let mut ps_out = params.to_vec();
            let iface_params = type_params_of(ps);
            for (gp, ip) in ps_out.iter_mut().zip(&iface_params) {
                if gp.default.is_none() {
                    gp.default = ip.default;
                }
                if gp.constraint.is_none() {
                    gp.constraint = ip.constraint;
                }
            }
            merged = Some(ps_out);
        }
        let effective = merged.as_deref().unwrap_or(params);
        let out = self_erased_params(decl, name, effective);
        self.self_erased.insert(key, out.clone());
        out
    }

    pub(super) fn all_params_self_erased(&mut self, g: &GenericClass<'a>) -> bool {
        !g.params.is_empty()
            && self
                .self_erased_class_params(g.file, g.decl, &g.name, &g.params)
                .into_iter()
                .all(|e| !matches!(e, SelfErased::None))
    }

    /// Which of a generic declaration's type parameters reach no value: each
    /// is written only inside type arguments, at positions of other generic
    /// declarations that are themselves of this kind. Hono's `S`, the schema
    /// every `app.get(...)` adds a route to, only ever becomes the `S` of the
    /// `HonoBase` the next call answers, so no field or local holds anything
    /// it decides.
    ///
    /// Such a parameter does not pick a class: every instance at it lays out
    /// alike, and keying them apart made one class per route whose callable
    /// fields named each other and were never read as each other.
    ///
    /// Coinductive, as a declaration's parameter may flow back into itself:
    /// a parameter being decided is taken to be one.
    pub(super) fn phantom_params(&mut self, file: FileId, decl: GenericDecl<'a>, params: &[TypeParam<'a>]) -> Vec<bool> {
        let key = (file, decl.node());
        if let Some(known) = self.phantoms.get(&key) {
            return known.clone();
        }
        self.phantoms.insert(key, vec![true; params.len()]);
        let mut out = Vec::with_capacity(params.len());
        for p in params {
            let occurrences = decl.references(&p.name);
            let phantom = !occurrences.is_empty() && occurrences.into_iter().all(|at| self.inside_phantom_argument(file, at));
            out.push(phantom);
        }
        self.phantoms.insert(key, out.clone());
        out
    }

    /// Whether a type reference sits inside a type argument at a phantom
    /// position of some generic reference around it, before anything that
    /// holds a value.
    fn inside_phantom_argument(&mut self, file: FileId, at: NodeId) -> bool {
        let unit = self.graph.unit(file);
        let Some(local) = unit.local_node_id(at) else { return false };
        let nodes = unit.semantic.nodes();
        let mut child = local;
        let ancestors: Vec<oxc_semantic::NodeId> = nodes.ancestor_ids(local).collect();
        for id in ancestors {
            let kind = nodes.kind(id);
            if let oxc_ast::AstKind::TSTypeParameterInstantiation(inst) = kind {
                let index = inst.params.iter().position(|p| unit.local_node_id(p.node_id()) == Some(child));
                let target = match nodes.kind(nodes.parent_id(id)) {
                    oxc_ast::AstKind::TSTypeReference(r) => match &r.type_name {
                        TSTypeName::IdentifierReference(name) => Some(name.name.to_string()),
                        _ => None,
                    },
                    // `new C<S>(...)`, which is the same instance a type
                    // written `C<S>` is.
                    oxc_ast::AstKind::NewExpression(n) => match n.callee.without_parentheses() {
                        Expression::Identifier(class) => Some(class.name.to_string()),
                        _ => None,
                    },
                    // `class C<S> extends Base<S>`: the base is instantiated
                    // at it, which is a type argument like any other.
                    oxc_ast::AstKind::Class(c) => match c.heritage.as_ref().map(|h| h.expression.without_parentheses()) {
                        Some(Expression::Identifier(base)) => Some(base.name.to_string()),
                        _ => None,
                    },
                    _ => None,
                };
                if let (Some(index), Some(target)) = (index, target)
                    && self.phantom_position(file, &target, index)
                {
                    return true;
                }
            }
            if !format!("{:?}", kind.ty()).starts_with("TS") {
                return false;
            }
            child = id;
        }
        false
    }

    /// Whether the generic declaration a name reaches in `file` takes its
    /// `index`th argument without a value reaching it.
    fn phantom_position(&mut self, file: FileId, name: &str, index: usize) -> bool {
        let f = file as usize;
        if let Some(g) = self.generic_classes[f].get(name).cloned() {
            let params = g.params.clone();
            return self.phantom_params(g.file, GenericDecl::Class(g.decl), &params).get(index).copied().unwrap_or(false);
        }
        if let Some((from, d)) = self.generic_shapes[f].get(name).copied() {
            let params = d.type_parameters.as_deref().map(type_params_of).unwrap_or_default();
            return self.phantom_params(from, GenericDecl::Interface(d), &params).get(index).copied().unwrap_or(false);
        }
        if let Some(g) = self.generic_aliases[f].get(name).cloned() {
            return self.phantom_params(g.file, GenericDecl::Alias(g.body), &g.params).get(index).copied().unwrap_or(false);
        }
        false
    }
}

impl Infer<'_> {
    /// A type spelled for an instance's name the same in every reading: a
    /// union and an anonymous layout by what they hold rather than by the
    /// number this reading gave them, which the next may give another. A name
    /// carried between readings, a type the box describes, then still names
    /// the instance it did.
    pub(super) fn stable_spelling(&self, t: &Ty) -> String {
        if let Ty::Union(u) = t
            && self.a.unions.get(*u as usize).is_some_and(|info| info.members.is_empty())
            && let Some((_, alias)) = self
                .alias_unions
                .iter()
                .filter_map(|((file, name), id)| (*id == *u).then_some((*file, name.as_str())))
                .min()
        {
            return alias.to_string();
        }
        self.stable_spelled(&self.a.show(t).to_string(), 0)
    }

    fn stable_spelled(&self, shown: &str, depth: u32) -> String {
        if depth > 3 {
            return shown.to_string();
        }
        let mut out = String::with_capacity(shown.len());
        let mut rest = shown;
        while let Some(at) = rest.find(['s', 'o']) {
            out.push_str(&rest[..at]);
            rest = &rest[at..];
            let (prefix, numbered) = if let Some(r) = rest.strip_prefix("sum#") {
                ("sum", r)
            } else if let Some(r) = rest.strip_prefix("object#") {
                ("object", r)
            } else {
                out.push_str(&rest[..1]);
                rest = &rest[1..];
                continue;
            };
            let digits = numbered.chars().take_while(char::is_ascii_digit).count();
            let Ok(index) = numbered[..digits].parse::<u32>() else {
                out.push_str(&rest[..1]);
                rest = &rest[1..];
                continue;
            };
            let spelled = match prefix {
                "sum" => self.a.sums.get(index as usize).map(|s| {
                    s.members.iter().map(|m| self.a.show(m).to_string()).collect::<Vec<_>>().join(" | ")
                }),
                _ => self.a.shapes.get(index as usize).map(|sh| {
                    let fields = sh.fields.iter().map(|f| format!("{}: {}", f.name, self.a.show(&f.ty))).collect::<Vec<_>>().join("; ");
                    format!("{{ {fields} }}")
                }),
            };
            match spelled {
                Some(text) => {
                    out.push('(');
                    out.push_str(&self.stable_spelled(&text, depth + 1));
                    out.push(')');
                }
                None => out.push_str(&rest[..prefix.len() + 1 + digits]),
            }
            rest = &numbered[digits..];
        }
        out.push_str(rest);
        out
    }
}

/// A function written with a parameter that says nothing of its type, which
/// takes its types from the position it is written in.
fn context_sensitive(e: &Expression<'_>) -> bool {
    let params = match e.without_parentheses() {
        Expression::ArrowFunctionExpression(f) => &f.params,
        Expression::FunctionExpression(f) => &f.params,
        _ => return false,
    };
    params.items.iter().any(|p| p.type_annotation.is_none())
}

/// How a generic class's type parameter is erased by self-references in its
/// own non-static member signatures.
#[derive(Clone, Copy)]
pub(super) enum SelfErased<'a> {
    None,
    Unknown,
    Default(&'a TSType<'a>),
}

/// Which type parameters of a generic class are erased by self-references in
/// its own non-static member signatures: either defaulted to `any`/`unknown`
/// (e.g. `class FiberImpl<A = any, E = any>` declaring `_parent: FiberImpl<any, any>`,
/// `_children: Set<FiberImpl<any, any>>`, or bare `FiberImpl`), or defaulted to
/// their own constraint type reference (e.g. `class<A extends AST = AST>`
/// declaring `recur(...): Union<AST>` or bare `Union`).
fn self_erased_params<'a>(
    decl: &Class<'_>,
    name: &str,
    params: &[TypeParam<'a>],
) -> Vec<SelfErased<'a>> {
    if params.is_empty() {
        return Vec::new();
    }
    fn unwrap_parens<'r, 't>(mut ty: &'r TSType<'t>) -> &'r TSType<'t> {
        while let TSType::TSParenthesizedType(p) = ty {
            ty = &p.type_annotation;
        }
        ty
    }
    fn is_erased(ty: &TSType<'_>) -> bool {
        matches!(unwrap_parens(ty), TSType::TSAnyKeyword(_) | TSType::TSUnknownKeyword(_))
    }
    fn type_ref_path<'r>(ty: &'r TSType<'_>) -> Option<Vec<&'r str>> {
        let TSType::TSTypeReference(r) = unwrap_parens(ty) else {
            return None;
        };
        if r.type_arguments.is_some() {
            return None;
        }
        let mut parts = Vec::new();
        let mut cur = &r.type_name;
        loop {
            match cur {
                TSTypeName::IdentifierReference(id) => {
                    parts.push(id.name.as_str());
                    break;
                }
                TSTypeName::QualifiedName(q) => {
                    parts.push(q.right.name.as_str());
                    cur = &q.left;
                }
                TSTypeName::ThisExpression(_) => return None,
            }
        }
        parts.reverse();
        Some(parts)
    }

    enum Candidate<'a> {
        None,
        Unknown,
        Default(&'a TSType<'a>, Vec<&'a str>),
    }

    let candidates: Vec<Candidate<'a>> = params
        .iter()
        .map(|p| {
            if p.default.is_some_and(is_erased) {
                Candidate::Unknown
            } else if let (Some(def), Some(con)) = (p.default, p.constraint)
                && let (Some(dp), Some(cp)) = (type_ref_path(def), type_ref_path(con))
                && dp == cp
                && !(dp.len() == 1 && params.iter().any(|tp| tp.name == dp[0]))
            {
                Candidate::Default(def, dp)
            } else {
                Candidate::None
            }
        })
        .collect();

    if candidates.iter().all(|c| matches!(c, Candidate::None)) {
        return vec![SelfErased::None; params.len()];
    }

    struct SelfRefWalk<'s, 'p, 'a> {
        name: &'s str,
        candidates: &'p [Candidate<'a>],
        erased: Vec<SelfErased<'a>>,
    }
    impl<'b> oxc_ast_visit::Visit<'b> for SelfRefWalk<'_, '_, '_> {
        fn visit_ts_type_reference(&mut self, it: &TSTypeReference<'b>) {
            if let TSTypeName::IdentifierReference(id) = &it.type_name
                && id.name == self.name
            {
                match &it.type_arguments {
                    Some(args) => {
                        for (i, slot) in self.erased.iter_mut().enumerate() {
                            match &self.candidates[i] {
                                Candidate::Unknown => {
                                    if args.params.get(i).is_none_or(is_erased) {
                                        *slot = SelfErased::Unknown;
                                    }
                                }
                                Candidate::Default(def, path) => {
                                    if args.params.get(i).is_none_or(|arg| {
                                        type_ref_path(arg).is_some_and(|ap| {
                                            ap.len() == path.len()
                                                && ap.iter().zip(path.iter()).all(|(a, b)| *a == *b)
                                        })
                                    }) {
                                        *slot = SelfErased::Default(def);
                                    }
                                }
                                Candidate::None => {}
                            }
                        }
                    }
                    None => {
                        for (i, slot) in self.erased.iter_mut().enumerate() {
                            match &self.candidates[i] {
                                Candidate::Unknown => *slot = SelfErased::Unknown,
                                Candidate::Default(def, _) => *slot = SelfErased::Default(def),
                                Candidate::None => {}
                            }
                        }
                    }
                }
            }
            oxc_ast_visit::walk::walk_ts_type_reference(self, it);
        }
    }

    let mut walk = SelfRefWalk {
        name,
        candidates: &candidates,
        erased: vec![SelfErased::None; params.len()],
    };
    for el in &decl.body.body {
        match el {
            ClassElement::PropertyDefinition(pd) if !pd.r#static => {
                if let Some(ann) = &pd.type_annotation {
                    oxc_ast_visit::Visit::visit_ts_type(&mut walk, &ann.type_annotation);
                }
            }
            ClassElement::MethodDefinition(m) if !m.r#static => {
                if let Some(this) = &m.value.this_param
                    && let Some(ann) = &this.type_annotation
                {
                    oxc_ast_visit::Visit::visit_ts_type(&mut walk, &ann.type_annotation);
                }
                for param in &m.value.params.items {
                    if let Some(ann) = &param.type_annotation {
                        oxc_ast_visit::Visit::visit_ts_type(&mut walk, &ann.type_annotation);
                    }
                }
                if let Some(rest) = &m.value.params.rest
                    && let Some(ann) = &rest.type_annotation
                {
                    oxc_ast_visit::Visit::visit_ts_type(&mut walk, &ann.type_annotation);
                }
                if let Some(ret) = &m.value.return_type {
                    oxc_ast_visit::Visit::visit_ts_type(&mut walk, &ret.type_annotation);
                }
            }
            _ => {}
        }
    }
    walk.erased
}

/// Normalize `Ty::Any` to `Ty::Unknown` recursively so class instantiations
/// written with `any` and `unknown` arguments settle to one class identity.
fn normalize_any_to_unknown(t: Ty) -> Ty {
    match t {
        Ty::Any => Ty::Unknown,
        Ty::Array(e) => Ty::Array(Arc::new(normalize_any_to_unknown((*e).clone()))),
        Ty::Dict(v) => Ty::Dict(Arc::new(normalize_any_to_unknown((*v).clone()))),
        Ty::Opt(inner, n) => {
            let inner = normalize_any_to_unknown((*inner).clone());
            if inner == Ty::Unknown {
                Ty::Unknown
            } else {
                Ty::Opt(Arc::new(inner), n)
            }
        }
        Ty::Promise(v) => Ty::Promise(Arc::new(normalize_any_to_unknown((*v).clone()))),
        Ty::Tuple(mut items) => {
            for item in items.iter_mut() {
                *item = normalize_any_to_unknown(item.clone());
            }
            Ty::Tuple(items)
        }
        Ty::ArrayMin(inner, min) => {
            Ty::ArrayMin(Arc::new(normalize_any_to_unknown((*inner).clone())), min)
        }
        Ty::OpenTuple(ot) => {
            let mut ot = (*ot).clone();
            ot.array = normalize_any_to_unknown(ot.array);
            for item in ot.head.iter_mut() {
                *item = normalize_any_to_unknown(item.clone());
            }
            ot.rest = normalize_any_to_unknown(ot.rest);
            Ty::OpenTuple(Arc::new(ot))
        }
        Ty::Fn(f) => {
            let mut f = (*f).clone();
            for p in &mut f.params {
                *p = normalize_any_to_unknown(p.clone());
            }
            f.ret = normalize_any_to_unknown(f.ret);
            if let Some(tp) = f.this_param.as_mut() {
                *tp = Arc::new(normalize_any_to_unknown((**tp).clone()));
            }
            Ty::Fn(Arc::new(f))
        }
        other => other,
    }
}
