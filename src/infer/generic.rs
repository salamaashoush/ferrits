//! Generic functions, by monomorphisation.
//!
//! A `function f<T>(...)` has no signature and no body until a call site says
//! what `T` is. What a call site does is work that out, ask for the body
//! compiled for that answer, and then type itself against the signature the
//! answer gives. Two calls that agree share the body; two that do not get one
//! each, so nothing is dispatched at run time and nothing is boxed to fit a
//! shape it does not have.

use super::*;

impl<'a> Infer<'a> {
    /// A call to a generic function: infer the arguments, instantiate, check.
    pub(super) fn tc_generic_call(
        &mut self,
        c: &'a CallExpression<'a>,
        g: &GenericFn<'a>,
    ) -> Ty {
        let Some(args) = self.type_args_for(c, g) else { return Ty::Num };
        let over = self.layout_overrides(c, g, &args);
        let Some(key) = self.instantiate_fn(c.span, g, args, &over) else { return Ty::Num };
        let scope = self.scope;
        self.a.call_target.insert((scope, c.node_id()), key.clone());
        let Some(sig) = self.a.fns.get(&key).cloned() else { return Ty::Num };
        let what = format!("`{}`", g.name);
        self.tc_sig_call(c, &sig, &what)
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
        let declared = self.param_types(&g.decl.params);
        self.type_params.pop();
        self.file = save;

        let mut out = Vec::new();
        for (i, want) in declared.iter().enumerate() {
            let Some(e) = c.arguments.get(i).and_then(|a| a.as_expression()) else { continue };
            // An object literal has no layout until its position gives it
            // one, so the hint builds it at the parameter's and there is
            // nothing to specialise against. Only a value that already has a
            // layout of its own can hand the callee a different one.
            if matches!(e, Expression::ObjectExpression(_)) {
                continue;
            }
            if !matches!(want.inner(), Ty::Shape(_)) {
                continue;
            }
            // Quietly, and at no hint: this is a question about the layout the
            // argument already has, and `tc_sig_call` is what types it for
            // real once the body has been picked. Reporting from here would
            // say what a literal looks like before its hint reached it.
            let quiet = std::mem::replace(&mut self.quiet, true);
            let got = self.tc_expr(e, None);
            self.quiet = quiet;
            if self.compatible(&got, want) || !self.contains_layout(&got, want) {
                continue;
            }
            // The absent case travels with it: a parameter declared optional
            // stays optional at the layout it was given.
            let with = match want.nullish() {
                Some(n) => Ty::Opt(Box::new(got.inner().clone()), n),
                None => got.inner().clone(),
            };
            out.push((i, with));
        }
        out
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
        let (decl, decl_file) = *self.plain_fns.get(&key)?;
        let mut over = Vec::new();
        for (i, want) in sig.params.iter().enumerate() {
            // An argument that was left off says nothing about the layout, and
            // giving up on the whole call for one is what kept `runMain(cmd)`
            // from specialising at all: its second parameter is optional.
            let Some(e) = c.arguments.get(i).and_then(|a| a.as_expression()) else {
                continue;
            };
            // An object literal has no layout until its position gives it
            // one, so the hint builds it at the parameter's and there is
            // nothing to specialise against. Only a value that already has a
            // layout of its own can hand the callee a different one.
            if matches!(e, Expression::ObjectExpression(_)) {
                continue;
            }
            if !matches!(want.inner(), Ty::Shape(_)) {
                continue;
            }
            let quiet = std::mem::replace(&mut self.quiet, true);
            let got = self.tc_expr(e, None);
            self.quiet = quiet;
            if self.compatible(&got, want) || !self.contains_layout(&got, want) {
                continue;
            }
            let with = match want.nullish() {
                Some(n) => Ty::Opt(Box::new(got.inner().clone()), n),
                None => got.inner().clone(),
            };
            over.push((i, with));
        }
        if over.is_empty() {
            return None;
        }
        let g = GenericFn {
            file: decl_file,
            name: key.clone(),
            params: Vec::new(),
            decl,
        };
        self.instantiate_fn(c.span, &g, HashMap::default(), &over)
    }

    /// An object literal read as a layout whose every entry is an `X`.
    ///
    /// Each value is typed against `X`, so it comes out with that layout and
    /// with whatever literal types `X`'s own fields asked for. The result is a
    /// layout rather than a record, which is what a mapped type over it needs.
    fn entries_at(&mut self, o: &'a ObjectExpression<'a>, x: &Ty) -> Option<Ty> {
        let Ty::Shape(xi) = x.inner() else { return None };
        let xf = self.a.shapes.get(*xi as usize)?.fields.clone();
        let mut fields = Vec::new();
        for p in &o.properties {
            let ObjectPropertyKind::ObjectProperty(pr) = p else { return None };
            if pr.computed {
                return None;
            }
            let name = prop_name(&pr.key)?;
            let Expression::ObjectExpression(inner) = &pr.value else { return None };
            let t = self.narrowed_at(inner, &xf)?;
            fields.push(crate::infer::Field { name, ty: t, repr: Repr::Int });
        }
        Some(Ty::Shape(self.intern_shape(fields)))
    }

    /// One entry, at `X`'s field list and with the types it actually wrote.
    ///
    /// The whole list keeps the layout `X` has, so the code that walks the
    /// record reads the fields it declares; a field the literal wrote takes
    /// the narrower type it wrote, which is what a mapped type over the whole
    /// then reads. Neither alone is enough: `X`'s types lose the literal and
    /// the literal's fields lose the layout.
    fn narrowed_at(
        &mut self,
        o: &'a ObjectExpression<'a>,
        xf: &[crate::infer::Field],
    ) -> Option<Ty> {
        let mut written: HashMap<String, Ty> = HashMap::default();
        for p in &o.properties {
            let ObjectPropertyKind::ObjectProperty(pr) = p else { return None };
            if pr.computed {
                return None;
            }
            let name = prop_name(&pr.key)?;
            let hint = xf.iter().find(|f| f.name == name).map(|f| f.ty.clone());
            let t = self.tc_expr(&pr.value, hint.as_ref());
            written.insert(name, t);
        }
        let fields = xf
            .iter()
            .map(|f| crate::infer::Field {
                name: f.name.clone(),
                // A field the literal left out holds nothing, and saying so
                // is what lets a conditional over it decide: `A['action']`
                // read as the whole of `ArgAction | undefined` distributes
                // over every action and answers with all of their values.
                ty: written.remove(&f.name).unwrap_or_else(|| {
                    if f.ty.is_opt() { Ty::Undef } else { f.ty.clone() }
                }),
                repr: f.repr,
            })
            .collect();
        Some(Ty::Shape(self.intern_shape(fields)))
    }

    /// Whether every field the wanted layout names is in this one, at the same
    /// type. The offsets are not shared, which is the whole reason the callee
    /// is compiled again rather than the value being converted.
    fn contains_layout(&mut self, got: &Ty, want: &Ty) -> bool {
        let (Ty::Shape(w), Ty::Shape(gi)) = (want.inner(), got.inner()) else { return false };
        let wf = match self.a.shapes.get(*w as usize) {
            Some(s) => s.fields.clone(),
            None => return false,
        };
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
        !wf.is_empty() && wf.iter().all(|f| gf.iter().any(|h| h.name == f.name))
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
    ) -> Option<HashMap<String, Ty>> {
        let mut out: HashMap<String, Ty> = HashMap::default();
        let written: Vec<&'a TSType<'a>> = match &c.type_arguments {
            Some(a) => a.params.iter().collect(),
            None => Vec::new(),
        };
        for (p, w) in g.params.iter().zip(&written) {
            let t = self.resolve(w);
            out.insert(p.name.clone(), t);
        }
        if out.len() < g.params.len() {
            let names: Vec<String> = g.params.iter().map(|p| p.name.clone()).collect();
            // `<const T>` asks that what is read here keeps the literal types
            // the value was written with. It is a property of the parameter
            // rather than of the position, and every parameter of one call is
            // read in one pass, so the whole pass is under it where any
            // parameter still to be settled is `const`.
            let want_const = g
                .params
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
            for p in &g.params {
                if !p.is_const || out.contains_key(&p.name) {
                    continue;
                }
                let Some(cst) = p.constraint else { continue };
                let save = self.file;
                self.file = g.file;
                let t = self.resolve(cst);
                self.file = save;
                if matches!(t.inner(), Ty::Dict(_)) {
                    entry.insert(p.name.clone(), t.clone());
                }
            }
            for (i, param) in g.decl.params.items.iter().enumerate() {
                let Some(ann) = param.type_annotation.as_ref() else { continue };
                let Some(arg) = c.arguments.get(i).and_then(|a| a.as_expression()) else {
                    continue;
                };
                self.unify_arg(&ann.type_annotation, arg, &names, g.file, &entry, &mut out);
            }
            self.const_ctx = saved;
            self.quiet = quiet;
        }
        for p in &g.params {
            if out.contains_key(&p.name) {
                continue;
            }
            // A parameter with a constraint and nothing to read it from is the
            // constraint, which is what the declaration says it may be.
            if let Some(cst) = p.constraint {
                let save = self.file;
                self.file = g.file;
                let t = self.resolve(cst);
                self.file = save;
                out.insert(p.name.clone(), t);
                continue;
            }
            self.err(
                c.span,
                format!(
                    "`{}` cannot tell what `{}` is here; write it as `{}<...>(...)`",
                    g.name, p.name, g.name
                ),
            );
            return None;
        }
        Some(out)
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
        decl_file: FileId,
        entry: &HashMap<String, Ty>,
        out: &mut HashMap<String, Ty>,
    ) {
        // `f(x: T)`: `T` is whatever `x` turned out to be. Typing it with no
        // hint is what a value in a position with no expectation gets anyway.
        if let Some(n) = param_named(want, names) {
            if out.contains_key(&n) {
                return;
            }
            // A `const T extends Record<string, X>` reads its value at the
            // constraint, so the entries are the record the constraint names
            // and the code that walks them finds a record where it expects
            // one. A layout of the same names would be a run of fields at run
            // time, which is a different thing to release and a different
            // thing to index.
            if let (Some(x), Expression::ObjectExpression(_)) = (entry.get(&n), arg) {
                let want = x.clone();
                let t = self.tc_expr(arg, Some(&want));
                out.insert(n, t);
                return;
            }
            let t = self.tc_expr(arg, None);
            out.insert(n, t);
            return;
        }

        // `f(x: G<T>)` against an object literal: `G`'s own fields say where
        // `T` appears, and the literal's property of that name is what fills
        // it. That is what lets `defineCommand({ args: { ... } })` know its
        // arguments without the literal having a type first.
        if let Expression::ObjectExpression(o) = arg {
            self.unify_literal(want, o, names, decl_file, entry, out);
            return;
        }
        // A function has no type until its position gives it one, and the
        // position is what is being worked out, so nothing is read from it.
        if matches!(
            arg,
            Expression::ArrowFunctionExpression(_) | Expression::FunctionExpression(_)
        ) {
            return;
        }
        // Anything else: what the value turned out to be is matched against
        // the declared type.
        let got = self.tc_expr(arg, None);
        self.unify_ty(want, &got, names, out);
    }

    /// `G<T>` against an object literal, field by field.
    fn unify_literal(
        &mut self,
        want: &'a TSType<'a>,
        o: &'a ObjectExpression<'a>,
        names: &[String],
        decl_file: FileId,
        entry: &HashMap<String, Ty>,
        out: &mut HashMap<String, Ty>,
    ) {
        let TSType::TSTypeReference(r) = want else { return };
        let TSTypeName::IdentifierReference(id) = &r.type_name else { return };
        let n = id.name.as_str();
        // The annotation is syntax from the file the generic was declared in,
        // so the name it uses is resolved there. Looking it up in the caller's
        // file found nothing for every library whose types live beside it
        // rather than in the module the function is in.
        let file = decl_file as usize;
        let Some((_, d)) = self.generic_shapes[file].get(n).copied() else { return };
        let Some(ps) = &d.type_parameters else { return };
        // The name `G` gives its own parameter in the position this call's
        // parameter occupies. `G<T>` binds `G`'s first parameter to `T`.
        let inner: Vec<String> =
            ps.params.iter().map(|p| p.name.name.to_string()).collect();
        let passed: Vec<&'a TSType<'a>> = match &r.type_arguments {
            Some(a) => a.params.iter().collect(),
            None => Vec::new(),
        };
        for member in &d.body.body {
            let TSSignature::TSPropertySignature(prop) = member else { continue };
            let Some(name) = prop_name(&prop.key) else { continue };
            let Some(ann) = &prop.type_annotation else { continue };
            let Some(at) = param_named(&ann.type_annotation, &inner)
                .and_then(|p| inner.iter().position(|q| *q == p))
            else {
                continue;
            };
            let Some(outer) = passed.get(at) else { continue };
            let Some(value) = object_property(o, &name) else { continue };
            self.unify_arg(outer, value, names, decl_file, entry, out);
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
                if let Ty::Array(e) = got.inner() {
                    let e = (**e).clone();
                    self.unify_ty(&a.element_type, &e, names, out);
                }
            }
            TSType::TSTypeReference(r) => {
                let TSTypeName::IdentifierReference(id) = &r.type_name else { return };
                let n = id.name.as_str();
                if names.iter().any(|p| p == n) {
                    out.entry(n.to_string()).or_insert_with(|| got.inner().clone());
                    return;
                }
                let passed: Vec<&'a TSType<'a>> = match &r.type_arguments {
                    Some(a) => a.params.iter().collect(),
                    None => return,
                };
                // The built-in containers, matched by name because that is how
                // they are written.
                let inner: Vec<Ty> = match (n, got.inner()) {
                    ("Array" | "ReadonlyArray", Ty::Array(e)) => vec![(**e).clone()],
                    ("Promise", Ty::Promise(e)) => vec![(**e).clone()],
                    ("Set" | "ReadonlySet", Ty::Set(e)) => vec![(**e).clone()],
                    ("Map" | "ReadonlyMap", Ty::Map(k, v)) => {
                        vec![(**k).clone(), (**v).clone()]
                    }
                    ("Record", Ty::Dict(v)) => vec![Ty::Str, (**v).clone()],
                    // A layout the checker built for a generic declaration
                    // remembers which one and with what, so `G<T>` against it
                    // is positional.
                    (_, Ty::Shape(i)) => match self.a.shape_origin.get(i) {
                        Some((from, args)) if from == n => args.clone(),
                        _ => return,
                    },
                    _ => return,
                };
                for (w, g) in passed.iter().zip(&inner) {
                    self.unify_ty(w, g, names, out);
                }
            }
            _ => {}
        }
    }

    /// The body compiled for one set of type arguments, by the name a call to
    /// it emits.
    fn instantiate_fn(
        &mut self,
        span: Span,
        g: &GenericFn<'a>,
        args: HashMap<String, Ty>,
        over: &[(usize, Ty)],
    ) -> Option<String> {
        // The layout a parameter was handed is part of what picks a body, the
        // same way a type argument is: two call sites passing different
        // layouts to one structural parameter need two bodies.
        let mut key: Vec<Ty> =
            g.params.iter().filter_map(|p| args.get(&p.name).cloned()).collect();
        key.extend(over.iter().map(|(_, t)| t.clone()));
        // A type argument decides the layout of everything in the body that
        // mentions it, and a `number` there would decide how a local is held
        // as well, which the representation fixpoint has already answered for
        // the first instantiation. Naming it is the answer until that fixpoint
        // is per instantiation too.
        for (p, t) in g.params.iter().zip(key.iter()) {
            if !t.is_ptr() {
                self.err(
                    span,
                    format!(
                        "`{}` cannot be instantiated with `{t}` for `{}` yet: a type \
                         argument has to be one this compiler holds as a pointer",
                        g.name, p.name
                    ),
                );
                return None;
            }
        }
        let id = (g.file, g.name.clone(), key.clone());
        if let Some(k) = self.fn_instances.get(&id) {
            return Some(k.clone());
        }
        // The first set of arguments for a declaration is typed into the
        // program's own maps: with one instantiation it is an ordinary
        // function, and everything downstream, the representation fixpoint and
        // the bounds analysis among them, sees it as one. A second set gets a
        // scope of its own, and its reads fall back to the first, which is
        // sound because a type argument is a pointer and so cannot change how
        // a number in the body is held.
        let seen = self
            .fn_instances
            .keys()
            .filter(|(f, n, _)| *f == g.file && *n == g.name)
            .count();
        let scope = if seen == 0 { 0 } else { self.a.instances.len() as u32 + 1 };
        let mangled = format!(
            "{}${}",
            g.name,
            key.iter().map(|t| sanitise_name(&format!("{}", self.a.show(t)))).collect::<Vec<_>>().join(".")
        );
        let name = self.unique(&mangled);
        self.fn_instances.insert(id, name.clone());

        let save_file = self.file;
        self.file = g.file;
        self.type_params.push(args.clone());
        let mut params = self.param_types(&g.decl.params);
        for (i, t) in over {
            if let Some(slot) = params.get_mut(*i) {
                *slot = t.clone();
            }
        }
        let declared = match &g.decl.return_type {
            Some(a) => self.resolve(&a.type_annotation),
            None => Ty::Void,
        };
        self.type_params.pop();
        self.file = save_file;

        let ret = super::decl::unwrap_async(declared, g.decl.r#async);
        let n = params.len();
        self.a.fns.insert(
            name.clone(),
            FnSig {
                min_args: super::decl::required_args(&g.decl.params),
                rest: g.decl.params.rest.is_some(),
                is_async: g.decl.r#async,
                is_generator: g.decl.generator,
                yields: Ty::Void,
                ll_name: format!("@ts.{name}"),
                params,
                ret,
                param_repr: vec![Repr::Int; n],
                ret_repr: Repr::Int,
            },
        );
        self.a.instances.push(FnInstance {
            file: g.file,
            node: g.decl.node_id(),
            scope,
            key: name.clone(),
        });
        self.pending_instances.push((g.clone(), args, scope, name.clone()));
        Some(name)
    }

    /// Types every body a call site asked for, and every body those ask for in
    /// turn. A generic function calling another is why this is a queue.
    pub(super) fn drain_instances(&mut self) {
        let mut guard = 0;
        while let Some((g, args, scope, name)) = self.pending_instances.pop() {
            guard += 1;
            if guard > 4096 {
                self.err(g.decl.span, format!("`{}` instantiates itself without end", g.name));
                return;
            }
            if g.decl.body.is_none() {
                continue;
            }
            let Some(sig) = self.a.fns.get(&name).cloned() else { continue };
            let save_file = self.file;
            let save_scope = self.scope;
            self.file = g.file;
            self.scope = scope;
            self.type_params.push(args);
            self.tc_body_of(g.decl, &name, &sig);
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

/// The parameter this type names, if it names one of them.
fn param_named(t: &TSType<'_>, names: &[String]) -> Option<String> {
    let TSType::TSTypeReference(r) = t else { return None };
    let TSTypeName::IdentifierReference(id) = &r.type_name else { return None };
    let n = id.name.as_str();
    names.iter().any(|p| p == n).then(|| n.to_string())
}

impl Infer<'_> {
    /// The representations every instantiation of one declaration shares.
    ///
    /// They are the same body and a type argument has to be pointer-shaped, so
    /// how a number in it is held cannot depend on which instantiation this
    /// is. The fixpoint walks the first; this is what hands its answer to the
    /// others, and what stops a caller of the second reading an `i64` as a
    /// `double`.
    pub(super) fn unify_instance_reprs(&mut self) {
        let mut first: HashMap<NodeId, (Vec<Repr>, Repr)> = HashMap::default();
        for inst in &self.a.instances {
            if inst.scope != 0 {
                continue;
            }
            if let Some(sig) = self.a.fns.get(&inst.key) {
                first.insert(inst.node, (sig.param_repr.clone(), sig.ret_repr));
            }
        }
        let rest: Vec<(String, NodeId)> = self
            .a
            .instances
            .iter()
            .filter(|i| i.scope != 0)
            .map(|i| (i.key.clone(), i.node))
            .collect();
        for (key, node) in rest {
            let Some((params, ret)) = first.get(&node).cloned() else { continue };
            let Some(sig) = self.a.fns.get_mut(&key) else { continue };
            if sig.param_repr != params || sig.ret_repr != ret {
                sig.param_repr = params;
                sig.ret_repr = ret;
                self.changed = true;
            }
        }
    }
}
