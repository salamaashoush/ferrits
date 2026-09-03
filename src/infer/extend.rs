//! What a program adds to a surface this compiler laid out.
//!
//! TypeScript's way of saying it is a declaration and an assignment standing
//! next to each other:
//!
//! ```text
//! declare global { interface Array<T> { last(): T | undefined } }
//! Array.prototype.last = function () { return this[this.length - 1] };
//! ```
//!
//! There is no prototype object here to put that function on, so neither half
//! is what it is in an engine. The declaration gives the member its signature
//! and the assignment gives it a body, and together they are one more row the
//! lookup can find: `[1, 2, 3].last()` becomes a direct call to a function
//! whose first parameter is the receiver. The assignment emits nothing.
//!
//! **Both halves are required**, which is stricter than `tsc` and is what the
//! engines do one step later. A `declare global` with nothing beside it is
//! clean under `tsc --strict` and throws
//! `TypeError: [1,2,3].last is not a function` under node and bun alike, so
//! there is no program being refused here that anybody could have run.
//!
//! **The table wins a tie and a tie is an error.** Kotlin and C# both let a
//! member beat an extension, which is the right precedence; whole-program
//! compilation lets this go further, because every extension is visible at
//! once and a name already on the surface is a collision naming both sites
//! rather than a call that silently means one of them.
//!
//! **An extension is in effect wherever the file carrying it is in the
//! graph.** That is what `declare global` means to `tsc` and what a module
//! that has run its patch means to node, so the two agree and this agrees
//! with both. Kotlin and C# scope one to the file that imported it, which is
//! the better rule in the abstract and is not the rule TypeScript has.

use super::*;

/// A member a program declared on a builtin surface, before a receiver has
/// bound the interface's type parameters.
pub(super) struct ExtDecl<'a> {
    pub surface: &'static str,
    pub name: String,
    /// The interface's own type parameters, which the receiver binds.
    pub tp: Vec<String>,
    pub params: &'a FormalParameters<'a>,
    pub ret: Option<&'a TSTypeAnnotation<'a>>,
    pub file: FileId,
    pub span: Span,
    /// Where the same member was already declared, for the collision message.
    pub body: Option<ExtBody<'a>>,
}

#[derive(Clone, Copy)]
pub(super) struct ExtBody<'a> {
    pub file: FileId,
    pub func: &'a Function<'a>,
}

/// `X.prototype.m = <function>` or `X.m = <function>`, as written.
pub struct ExtWrite<'a> {
    pub base: String,
    pub proto: bool,
    pub name: String,
    pub func: &'a Function<'a>,
    pub span: Span,
}

/// The interfaces a file's `declare global { ... }` blocks hold.
///
/// Only there. A top-level `interface Array<T>` inside a module is a type of
/// the program's own and shadows, which is TypeScript's rule as well; the
/// global block is the one place a name means the builtin.
pub(super) fn global_interfaces<'a>(
    body: &'a [Statement<'a>],
) -> Vec<&'a TSInterfaceDeclaration<'a>> {
    let mut out = Vec::new();
    for stmt in crate::loader::top_level(body).iter().filter_map(|t| t.as_stmt()) {
        let Statement::TSGlobalDeclaration(g) = stmt else { continue };
        for inner in &g.body.body {
            match inner {
                Statement::TSInterfaceDeclaration(d) => out.push(&**d),
                Statement::ExportDeclaration(e) => {
                    if let Declaration::TSInterfaceDeclaration(d) = &e.declaration {
                        out.push(&**d);
                    }
                }
                _ => {}
            }
        }
    }
    out
}

/// `declare global { var x: T }`, which is a binding rather than a member.
pub(super) fn global_vars<'a>(
    body: &'a [Statement<'a>],
) -> Vec<(&'a BindingIdentifier<'a>, &'a VariableDeclarator<'a>)> {
    let mut out = Vec::new();
    for stmt in crate::loader::top_level(body).iter().filter_map(|t| t.as_stmt()) {
        let Statement::TSGlobalDeclaration(g) = stmt else { continue };
        for inner in &g.body.body {
            let decl = match inner {
                Statement::VariableDeclaration(v) => &**v,
                Statement::ExportDeclaration(e) => match &e.declaration {
                    Declaration::VariableDeclaration(v) => &**v,
                    _ => continue,
                },
                _ => continue,
            };
            for d in &decl.declarations {
                if let BindingPattern::BindingIdentifier(id) = &d.id {
                    out.push((&**id, d));
                }
            }
        }
    }
    out
}

/// The assignments that give an extension its body, at the top level of a
/// file.
///
/// Read by the checker to pair each with its declaration and by the builder to
/// find the syntax again, which is the same two-walk shape a `function`
/// declaration already has.
pub fn ext_writes<'a>(body: &'a [Statement<'a>]) -> Vec<ExtWrite<'a>> {
    let mut out = Vec::new();
    for stmt in crate::loader::top_level(body).iter().filter_map(|t| t.as_stmt()) {
        write_in_stmt(stmt, &mut out);
    }
    out
}

/// A write is a definition wherever it is written, guard and all.
///
/// Every polyfill bundle that ships guards its own, either as
/// `"m" in X.prototype || (X.prototype.m = f)` or as the `if` that a minifier
/// turned into it, so a walk that only saw a bare statement found the
/// declaration and none of the bodies. What the guard decides is whether the
/// assignment *runs*, and the assignment emits nothing either way: the body is
/// a function of its own, and the member it defines is the program's from the
/// moment it is written.
fn write_in_stmt<'a>(stmt: &'a Statement<'a>, out: &mut Vec<ExtWrite<'a>>) {
    match stmt {
        Statement::ExpressionStatement(e) => write_in_expr(&e.expression, out),
        Statement::IfStatement(i) => {
            write_in_stmt(&i.consequent, out);
            if let Some(alt) = &i.alternate {
                write_in_stmt(alt, out);
            }
        }
        Statement::BlockStatement(b) => {
            for st in &b.body {
                write_in_stmt(st, out);
            }
        }
        _ => {}
    }
}

fn write_in_expr<'a>(e: &'a Expression<'a>, out: &mut Vec<ExtWrite<'a>>) {
    match e {
        Expression::ParenthesizedExpression(p) => write_in_expr(&p.expression, out),
        Expression::SequenceExpression(sq) => {
            for x in &sq.expressions {
                write_in_expr(x, out);
            }
        }
        Expression::LogicalExpression(l) => {
            write_in_expr(&l.left, out);
            write_in_expr(&l.right, out);
        }
        Expression::ConditionalExpression(c) => {
            write_in_expr(&c.consequent, out);
            write_in_expr(&c.alternate, out);
        }
        Expression::AssignmentExpression(a) => {
            if a.operator != AssignmentOperator::Assign {
                return;
            }
            let AssignmentTarget::StaticMemberExpression(m) = &a.left else { return };
            let Expression::FunctionExpression(f) = &a.right else { return };
            let name = m.property.name.as_str().to_string();
            // `X.prototype.m = f` is the instance half and `X.m = f` the
            // static one, which is the same split `lib.d.ts` writes as `X` and
            // `XConstructor`.
            let (base, proto) = match &m.object {
                Expression::StaticMemberExpression(inner)
                    if inner.property.name.as_str() == "prototype" =>
                {
                    let Expression::Identifier(b) = &inner.object else { return };
                    (b.name.as_str().to_string(), true)
                }
                Expression::Identifier(b) => (b.name.as_str().to_string(), false),
                _ => return,
            };
            out.push(ExtWrite { base, proto, name, func: f, span: m.span });
        }
        _ => {}
    }
}

/// Every name a program writes through `globalThis` or `global`, at any depth.
///
/// The declaration says what a global holds and this says whether anything
/// gives it one. A write inside a function or behind a guard still counts:
/// what is being asked is whether the program has the binding at all, which is
/// the question node answers with a `ReferenceError`.
pub(super) fn global_writes(body: &[Statement<'_>], out: &mut HashSet<String>) {
    struct Walk<'w>(&'w mut HashSet<String>);
    impl<'x> oxc_ast_visit::Visit<'x> for Walk<'_> {
        fn visit_assignment_expression(&mut self, a: &AssignmentExpression<'x>) {
            if let AssignmentTarget::StaticMemberExpression(m) = &a.left {
                if let Expression::Identifier(o) = &m.object {
                    if matches!(o.name.as_str(), "globalThis" | "global") {
                        self.0.insert(m.property.name.as_str().to_string());
                    }
                }
            }
            oxc_ast_visit::walk::walk_assignment_expression(self, a);
        }
    }
    let mut w = Walk(out);
    for st in body {
        oxc_ast_visit::Visit::visit_statement(&mut w, st);
    }
}

/// A declared global's name as a symbol, which is what its slot is called.
pub(super) fn sanitise_global(name: &str) -> String {
    name.chars().map(|c| if c.is_ascii_alphanumeric() || c == '_' { c } else { '_' }).collect()
}

/// The type arguments a receiver hands the interface that named it.
///
/// `interface Array<T>` over a `number[]` binds `T` to `number`, which is what
/// makes one declaration serve every element type. A receiver carrying nothing
/// binds nothing, and an interface asking for more than the receiver has is
/// refused where it is declared rather than answered with a guess.
pub(super) fn recv_args(recv: &Ty) -> Vec<Ty> {
    match recv.inner() {
        Ty::Array(e)
        | Ty::Set(e)
        | Ty::Promise(e)
        | Ty::Iter(e)
        | Ty::Gen(e)
        | Ty::AsyncGen(e) => vec![(**e).clone()],
        Ty::Map(k, v) => vec![(**k).clone(), (**v).clone()],
        _ => Vec::new(),
    }
}

/// The name an instantiation is filed under, which is also its symbol.
pub(super) fn instance_key(surface: &str, name: &str, n: usize) -> String {
    let surface: String =
        surface.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect();
    format!("ext${surface}${name}${n}")
}

impl<'a> Infer<'a> {
    /// Pairs every `declare global` member with the assignment that gives it a
    /// body, refusing each half that stands alone.
    ///
    /// Runs over the whole graph before any body is checked, because an
    /// extension is in effect everywhere and the file that declares it is
    /// rarely the file that calls it.
    pub(super) fn collect_extensions(&mut self) {
        for f in self.graph.order.clone() {
            self.file = f;
            let body = &self.graph.unit(f).program.body;
            self.collect_ext_decls(body);
        }
        for f in self.graph.order.clone() {
            self.file = f;
            let body = &self.graph.unit(f).program.body;
            self.collect_ext_bodies(body);
        }
        self.refuse_lonely_halves();
        self.a.ext_members = self.ext_decls.keys().cloned().collect();
        self.collect_ext_globals();
    }

    /// `declare global { var x: T }` and the write that gives it a value.
    ///
    /// A binding rather than a member, so it is a module global and not a
    /// function: one slot, written where the program writes it, read by name
    /// and through `globalThis` alike. That is what makes `typeof x` and
    /// `"x" in globalThis` answerable at compile time the way every other
    /// global's already is.
    ///
    /// The write is required for the same reason a method's body is. A
    /// `declare global { var x: string }` with nothing assigning it is clean
    /// under `tsc --strict`, and node answers `undefined` for `globalThis.x`
    /// and throws `ReferenceError` for the bare name.
    fn collect_ext_globals(&mut self) {
        let mut written: HashSet<String> = HashSet::default();
        for f in self.graph.order.clone() {
            global_writes(&self.graph.unit(f).program.body, &mut written);
        }
        for f in self.graph.order.clone() {
            self.file = f;
            let body = &self.graph.unit(f).program.body;
            for (id, d) in global_vars(body) {
                let name = id.name.as_str().to_string();
                let Some(ann) = &d.type_annotation else {
                    self.err(
                        id.span,
                        format!("`{name}` needs a type: a global the program declares is a \
                                 slot, and a slot has to know what it holds"),
                    );
                    continue;
                };
                if crate::api::global_typeof(&name).is_some() {
                    self.err(
                        id.span,
                        format!(
                            "`{name}` is already a global here, so a program cannot declare \
                             it again"
                        ),
                    );
                    continue;
                }
                if !written.contains(&name) {
                    self.err(
                        id.span,
                        format!(
                            "`{name}` is declared and nothing gives it a value. \
                             `globalThis.{name} = ...` is what does; `tsc` accepts the \
                             declaration alone, and node answers `undefined` for \
                             `globalThis.{name}` and throws a `ReferenceError` for the bare \
                             name"
                        ),
                    );
                    continue;
                }
                let ty = self.resolve(&ann.type_annotation);
                if self.a.ext_globals.contains_key(&name) {
                    continue;
                }
                self.a.ext_globals.insert(
                    name.clone(),
                    crate::infer::ExtGlobal {
                        slot: format!("g.ext.{}", crate::infer::extend::sanitise_global(&name)),
                        ty,
                        repr: Repr::F64,
                    },
                );
            }
        }
    }

    fn collect_ext_decls(&mut self, body: &'a [Statement<'a>]) {
        for d in global_interfaces(body) {
            let iface = d.id.name.as_str();
            let Some(surface) = crate::api::extended_surface(iface) else { continue };
            let tp: Vec<String> = match &d.type_parameters {
                Some(ps) => super::decl::type_params_of(ps).into_iter().map(|p| p.name).collect(),
                None => Vec::new(),
            };
            for member in &d.body.body {
                let TSSignature::TSMethodSignature(m) = member else {
                    // A property added to a builtin surface would be a field
                    // in a layout that is already laid out, which is the one
                    // thing an extension cannot be. Swift says the same of its
                    // own: an extension adds a computed property and never a
                    // stored one.
                    if let TSSignature::TSPropertySignature(p) = member {
                        let name = super::field_name(&p.key).unwrap_or_default();
                        self.err(
                            p.span,
                            format!(
                                "`{iface}.{name}` would be a field on a layout that is \
                                 already laid out, which an extension cannot add. A \
                                 method is what a program may add to a builtin surface"
                            ),
                        );
                    }
                    continue;
                };
                let Some(name) = super::field_name(&m.key) else { continue };
                if m.kind != TSMethodSignatureKind::Method {
                    self.err(
                        m.span,
                        format!(
                            "`{iface}.{name}` is an accessor, and what a program may add to a \
                             builtin surface is a method: a getter would be a property read, \
                             which is a field in a layout that is already laid out"
                        ),
                    );
                    continue;
                }
                if m.type_parameters.is_some() {
                    self.err(
                        m.span,
                        format!(
                            "`{iface}.{name}` has type parameters of its own; an extension \
                             is instantiated by the receiver's, so a member's own are not \
                             built yet"
                        ),
                    );
                    continue;
                }
                // A name the table already has is the built member, and this
                // declaration is a redeclaration of it: that is what merging
                // an interface means, and every shipped polyfill's own `.d.ts`
                // does it for the members it patches. Kotlin and C# both let
                // the member win over the extension and so does this. The
                // assignment beside it is refused where it is written, unless
                // its guard folded it away, which is the shape that works.
                if crate::api::surface_has(surface, &name) == Some(true) {
                    continue;
                }
                let key = (surface.to_string(), name.clone());
                if let Some(prev) = self.ext_decls.get(&key) {
                    let there = self.graph.unit(prev.file).path.display().to_string();
                    self.err(
                        m.span,
                        format!(
                            "`{surface}.{name}` is declared twice, here and in {there}; \
                             every extension is visible at once here, so two of them under \
                             one name have no call that could tell them apart"
                        ),
                    );
                    continue;
                }
                self.ext_decls.insert(
                    key,
                    ExtDecl {
                        surface,
                        name,
                        tp: tp.clone(),
                        params: &m.params,
                        ret: m.return_type.as_deref(),
                        file: self.file,
                        span: m.span,
                        body: None,
                    },
                );
            }
        }
    }

    fn collect_ext_bodies(&mut self, body: &'a [Statement<'a>]) {
        for w in ext_writes(body) {
            let iface = if w.proto { w.base.clone() } else { format!("{}Constructor", w.base) };
            let Some(surface) = crate::api::extended_surface(&iface) else { continue };
            let key = (surface.to_string(), w.name.clone());
            let Some(decl) = self.ext_decls.get_mut(&key) else { continue };
            // An `async` or generator body is a coroutine, and a coroutine's
            // arguments travel in a frame that a spawner packs. The spawners
            // that exist are written for a free function and for a class
            // method, and an extension's receiver is neither: it is an
            // arbitrary type in slot zero, so this would be a third spawner
            // rather than a flag. Declared and not built, and named here
            // rather than left to surface as a type error about the `Promise`
            // the declaration wrapped.
            if w.func.r#async || w.func.generator {
                let what = if w.func.generator { "a generator" } else { "an `async` function" };
                self.err(
                    w.span,
                    format!(
                        "`{surface}.{}` is {what}, and an extension body is not built as a \
                         coroutine yet: its receiver travels in slot zero of a frame and the \
                         spawners that pack one are written for a free function and for a \
                         class method. An ordinary body answering a promise it builds itself \
                         is what works today",
                        w.name
                    ),
                );
                continue;
            }
            if let Some(prev) = decl.body {
                let there = self.graph.unit(prev.file).path.display().to_string();
                self.err(
                    w.span,
                    format!(
                        "`{surface}.{}` is written twice, here and in {there}; the \
                         declaration names one member and one member has one body",
                        w.name
                    ),
                );
                continue;
            }
            decl.body = Some(ExtBody { file: self.file, func: w.func });
        }
    }

    /// A declaration with no assignment, and an assignment with no
    /// declaration.
    ///
    /// The first is what `tsc` accepts and both engines throw on, so refusing
    /// it is the program node would have refused. The second keeps
    /// `extension_write`'s message, which already names the file a built
    /// member would go in.
    fn refuse_lonely_halves(&mut self) {
        let lonely: Vec<(Span, FileId, String, String)> = self
            .ext_decls
            .values()
            .filter(|d| d.body.is_none())
            .map(|d| (d.span, d.file, d.surface.to_string(), d.name.clone()))
            .collect();
        for (span, file, surface, name) in lonely {
            let base = surface.strip_suffix(".prototype").unwrap_or(&surface);
            let target =
                if surface.ends_with(".prototype") { format!("{base}.prototype") } else { base.into() };
            let save = self.file;
            self.file = file;
            self.err(
                span,
                format!(
                    "`{surface}.{name}` is declared and nothing gives it a body. \
                     `{target}.{name} = function () {{ ... }}` beside this declaration is \
                     what does; `tsc` accepts the declaration alone and node and bun both \
                     throw `{name} is not a function` on it"
                ),
            );
            self.file = save;
        }
        self.ext_decls.retain(|_, d| d.body.is_some());
    }

    /// `declare module "./lib.ts" { interface Request { user?: string } }`,
    /// performed.
    ///
    /// The members go into the shape the named module registered for that
    /// interface, which is the same merge two `interface Box` declarations in
    /// one file already get: one name is one layout, and a program adding to
    /// an interface it does not own is what TypeScript calls augmentation and
    /// what every middleware package in node is typed with.
    ///
    /// After every file's own types are defined, because the shape being
    /// merged into has to exist and hold its own fields first. The members are
    /// resolved in the augmenting file's scope, which is where their names are
    /// written.
    pub(super) fn apply_augmentations(&mut self) {
        for f in self.graph.order.clone() {
            if self.graph.unit(f).declaration {
                continue;
            }
            self.file = f;
            let body = &self.graph.unit(f).program.body;
            for stmt in crate::loader::top_level(body).iter().filter_map(|t| t.as_stmt()) {
                let Statement::TSExternalModuleDeclaration(m) = stmt else { continue };
                let inner = m.body.as_ref().map(|b| b.body.as_slice()).unwrap_or_default();
                if Self::augments_a_value(inner) {
                    continue;
                }
                let spec = m.id.value.as_str();
                let target = match self.dep_of(spec) {
                    Some(crate::loader::Dep::File(t)) => t,
                    _ => {
                        self.err(
                            m.span,
                            format!(
                                "`{spec}` has no source here to merge into. An augmentation \
                                 adds to a type the named module declares, so the module has \
                                 to be one this program compiles and one this file imports"
                            ),
                        );
                        continue;
                    }
                };
                for member in inner {
                    let d = match member {
                        Statement::TSInterfaceDeclaration(d) => &**d,
                        Statement::ExportDeclaration(e) => {
                            match &e.declaration {
                                Declaration::TSInterfaceDeclaration(d) => &**d,
                                _ => continue,
                            }
                        }
                        _ => continue,
                    };
                    let name = d.id.name.as_str();
                    if d.type_parameters.is_some() {
                        self.err(
                            d.span,
                            format!(
                                "`{name}` takes type parameters, and an augmentation is \
                                 merged into one layout: two sets of arguments are two \
                                 layouts and neither is the one this adds to"
                            ),
                        );
                        continue;
                    }
                    let Some(&idx) = self.shape_by_name[target as usize].get(name) else {
                        self.err(
                            d.span,
                            format!("`{spec}` declares no `{name}` for this to merge into"),
                        );
                        continue;
                    };
                    let fields = self.signature_fields_pub(&d.body.body);
                    let sh = &mut self.a.shapes[idx as usize];
                    for f in fields {
                        if sh.fields.iter().any(|x| x.name == f.name) {
                            continue;
                        }
                        sh.keys.push(f.name.clone());
                        sh.fields.push(f);
                    }
                    super::decl::sort_layout(&mut sh.fields);
                }
            }
        }
    }

    /// Whether a program declared this member on this surface.
    pub(super) fn has_ext_decl(&self, surface: &str, name: &str) -> bool {
        self.ext_decls.contains_key(&(surface.to_string(), name.to_string()))
    }

    /// The extension a receiver's surfaces name, instantiated for this
    /// receiver, or `None` where no program declared one.
    ///
    /// The surfaces are walked in `api::surfaces_for`'s order, which is the
    /// order the table itself is walked in: a member on `Uint8Array.prototype`
    /// before one on `TypedArray.prototype`.
    pub(super) fn extension_for(&mut self, recv: &Ty, name: &str) -> Option<String> {
        let recv = recv.inner().widen_lits();
        for surface in crate::api::surfaces_for(&recv) {
            let key = (surface.to_string(), name.to_string());
            if !self.ext_decls.contains_key(&key) {
                continue;
            }
            return self.instantiate_ext(&key, &recv);
        }
        None
    }

    /// The same, for a static surface, whose receiver is the constructor and
    /// so carries no type arguments at all.
    pub(super) fn static_extension_for(&mut self, surface: &str, name: &str) -> Option<String> {
        let key = (surface.to_string(), name.to_string());
        if !self.ext_decls.contains_key(&key) {
            return None;
        }
        self.instantiate_ext(&key, &Ty::Void)
    }

    /// One body per receiver type, the way a generic function has one per set
    /// of type arguments, and for the same reason: `T` in the declaration is
    /// the receiver's element type and two receivers are two answers.
    fn instantiate_ext(&mut self, key: &(String, String), recv: &Ty) -> Option<String> {
        if let Some(k) = self.a.ext_instances.get(&(key.0.clone(), key.1.clone(), recv.clone())) {
            return Some(k.clone());
        }
        let (surface, name, tp, params, ret, decl_file, span, body) = {
            let d = self.ext_decls.get(key)?;
            (
                d.surface,
                d.name.clone(),
                d.tp.clone(),
                d.params,
                d.ret,
                d.file,
                d.span,
                d.body?,
            )
        };
        let args = recv_args(recv);
        if args.len() < tp.len() {
            let save = self.file;
            self.file = decl_file;
            self.err(
                span,
                format!(
                    "`{surface}.{name}` declares {} type parameter(s) and `{}` binds {}; \
                     an extension's are the receiver's own",
                    tp.len(),
                    self.a.show(recv),
                    args.len()
                ),
            );
            self.file = save;
            return None;
        }
        let binds: HashMap<String, Ty> =
            tp.iter().cloned().zip(args).collect();

        let n = self.a.ext_instances.len();
        let fkey = instance_key(surface, &name, n);
        let scope = self.fresh_scope();
        let save = self.file;
        self.file = decl_file;
        self.type_params.push(binds);
        let mut ptypes = self.param_types(params);
        // `tag(prefix?: string)` declared, `function (prefix = "#")` written:
        // the declaration says the caller may leave it out and the default
        // says the body always has one, so inside the body it is a `string`.
        // That is what an overload signature and its implementation already
        // do, the implementation's own parameter list being what `collect_fns`
        // reads there; here the two lists are in different files and this is
        // the join. What the caller may pass is unchanged, and `min_args`
        // still comes from the declaration.
        for (i, p) in body.func.params.items.iter().enumerate() {
            if p.initializer.is_some() {
                if let Some(t) = ptypes.get_mut(i) {
                    *t = t.inner().clone();
                }
            }
        }
        let ptypes = ptypes;
        let rty = match ret {
            Some(a) => self.resolve(&a.type_annotation),
            None => Ty::Void,
        };
        self.type_params.pop();
        self.file = save;

        let count = ptypes.len();
        self.a.fns.insert(
            fkey.clone(),
            FnSig {
                min_args: super::decl::required_args(params),
                rest: params.rest.is_some(),
                is_async: false,
                is_generator: false,
                yields: Ty::Void,
                ll_name: format!("@ts.{fkey}"),
                params: ptypes,
                ret: rty,
                // A number crosses this boundary as a double, both ways.
                //
                // Everywhere else the representation fixpoint settles a
                // signature, because it can see the body and every call at
                // once. It can see both of these too, and the receiver is what
                // it has no place to put: `this` is not a parameter of the
                // declaration, so there is nothing in the signature for a
                // receiver's representation to be recorded on, and a `number`
                // receiver passed as an `i64` into a body holding it as a
                // `double` is 21 read as 1.04e-322.
                //
                // The closure ABI already makes the same trade for the same
                // reason, and this is the one boundary in the compiler with
                // two halves in two files that no single pass owns. What it
                // costs is a conversion either side of a numeric extension,
                // which is what a callback costs today.
                param_repr: vec![Repr::F64; count],
                ret_repr: Repr::F64,
                predicate: None,
            },
        );
        self.a.ext_instances.insert(
            (surface.to_string(), name.clone(), recv.clone()),
            fkey.clone(),
        );
        self.a.ext_bodies.push(crate::infer::ExtInstance {
            key: fkey.clone(),
            surface: surface.to_string(),
            name,
            recv: recv.clone(),
            body_file: body.file,
            body_node: body.func.node_id(),
            scope,
        });
        self.pending_ext.push(fkey.clone());
        Some(fkey)
    }

    /// Every extension body whose signature has been settled, typed with
    /// `this` bound to the receiver it was instantiated for.
    pub(super) fn drain_extensions(&mut self) {
        while let Some(fkey) = self.pending_ext.pop() {
            let Some(inst) =
                self.a.ext_bodies.iter().find(|i| i.key == fkey).cloned()
            else {
                continue;
            };
            let key = (inst.surface.clone(), inst.name.clone());
            let Some(decl) = self.ext_decls.get(&key) else { continue };
            let Some(body) = decl.body else { continue };
            let tp = decl.tp.clone();
            let Some(sig) = self.a.fns.get(&fkey).cloned() else { continue };
            let binds: HashMap<String, Ty> =
                tp.into_iter().zip(recv_args(&inst.recv)).collect();
            let save = self.file;
            let save_scope = self.scope;
            self.file = body.file;
            self.scope = inst.scope;
            self.type_params.push(binds);
            // A static has no receiver, so `this` inside it stays what it is
            // in any other function here: nothing, and reaching for it is the
            // error it already was.
            let has_this = inst.recv != Ty::Void;
            if has_this {
                self.this_sym.push(inst.recv.clone());
            }
            self.tc_body_of(body.func, &fkey, &sig);
            if has_this {
                self.this_sym.pop();
            }
            self.type_params.pop();
            self.scope = save_scope;
            self.file = save;
        }
    }
}
