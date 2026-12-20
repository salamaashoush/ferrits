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
    /// The member's own, which the call binds. `groupBy<K>` on an `Array<T>`
    /// has one of each and they are read from two different places.
    pub mtp: Vec<super::TypeParam<'a>>,
    /// `None` for a property, which takes none.
    pub params: Option<&'a FormalParameters<'a>>,
    pub ret: Option<&'a TSTypeAnnotation<'a>>,
    pub file: FileId,
    pub span: Span,
    /// Where the same member was already declared, for the collision message.
    pub body: Option<ExtBody<'a>>,
    /// A property rather than a method: read as `v.count` and given its value
    /// by a getter. A layout here has no slot to add, so what a program may
    /// add is a *computed* property, which is Swift's rule in its own words.
    pub prop: bool,
    /// Declared `p?: T`, which for a computed property is a fact about the
    /// *type* and never about a layout: there is no slot whose presence a bit
    /// could record, so what `?` means here is what `tsc` means by it
    /// everywhere, `T | undefined`, and the getter answers one or the other.
    pub optional: bool,
    /// The other half of one, where the program wrote it.
    pub setter: Option<ExtBody<'a>>,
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
    /// `Object.defineProperty(X.prototype, "m", { set(v) { ... } })`, which is
    /// the write half of a computed property.
    pub setter: bool,
    /// Whether it was written as a descriptor rather than as an assignment.
    pub prop: bool,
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
            out.push(ExtWrite {
                base,
                proto,
                name,
                func: f,
                span: m.span,
                setter: false,
                prop: false,
            });
        }
        Expression::CallExpression(c) => define_property(c, out),
        _ => {}
    }
}

/// `Object.defineProperty(X.prototype, "m", { get() { ... }, set(v) { ... } })`.
///
/// The one shape JavaScript has for giving a prototype an accessor, so it is
/// the one a program writes to give an extension a *property*. A getter is a
/// body like any other and answers the receiver's; a setter takes the value
/// beside it. Recognised wherever an assignment is, guards and all.
fn define_property<'a>(c: &'a CallExpression<'a>, out: &mut Vec<ExtWrite<'a>>) {
    let Expression::StaticMemberExpression(callee) = &c.callee else { return };
    if callee.property.name.as_str() != "defineProperty" {
        return;
    }
    let Expression::Identifier(o) = &callee.object else { return };
    if o.name.as_str() != "Object" {
        return;
    }
    let mut args = c.arguments.iter().filter_map(|a| a.as_expression());
    let (Some(target), Some(key), Some(desc)) = (args.next(), args.next(), args.next()) else {
        return;
    };
    let Expression::StringLiteral(name) = key else { return };
    let (base, proto) = match target {
        Expression::StaticMemberExpression(inner)
            if inner.property.name.as_str() == "prototype" =>
        {
            let Expression::Identifier(b) = &inner.object else { return };
            (b.name.as_str().to_string(), true)
        }
        Expression::Identifier(b) => (b.name.as_str().to_string(), false),
        _ => return,
    };
    let Expression::ObjectExpression(desc) = desc else { return };
    for prop in &desc.properties {
        let ObjectPropertyKind::ObjectProperty(p) = prop else { continue };
        let half = super::field_name(&p.key);
        let setter = match half.as_deref() {
            Some("get") => false,
            Some("set") => true,
            _ => continue,
        };
        // `{ get() { ... } }` is a method and `{ get: function () { ... } }` a
        // property holding one. Both are what a program writes.
        let Expression::FunctionExpression(f) = &p.value else { continue };
        out.push(ExtWrite {
            base: base.clone(),
            proto,
            name: name.value.as_str().to_string(),
            func: f,
            span: c.span,
            setter,
            prop: true,
        });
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
            if let AssignmentTarget::StaticMemberExpression(m) = &a.left
                && let Expression::Identifier(o) = &m.object
                && matches!(o.name.as_str(), "globalThis" | "global")
            {
                self.0.insert(m.property.name.as_str().to_string());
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

/// The surface and member an `Object.defineProperty` names, where it is one of
/// the two shapes that give a computed property its halves.
pub fn define_property_target(c: &CallExpression<'_>) -> Option<(&'static str, String)> {
    let Expression::StaticMemberExpression(callee) = &c.callee else { return None };
    if callee.property.name.as_str() != "defineProperty" {
        return None;
    }
    let Expression::Identifier(o) = &callee.object else { return None };
    if o.name.as_str() != "Object" {
        return None;
    }
    let mut args = c.arguments.iter().filter_map(|a| a.as_expression());
    let (target, key) = (args.next()?, args.next()?);
    let Expression::StringLiteral(name) = key else { return None };
    let (base, proto) = match target {
        Expression::StaticMemberExpression(inner)
            if inner.property.name.as_str() == "prototype" =>
        {
            let Expression::Identifier(b) = &inner.object else { return None };
            (b.name.as_str().to_string(), true)
        }
        Expression::Identifier(b) => (b.name.as_str().to_string(), false),
        _ => return None,
    };
    let iface = if proto { base } else { format!("{base}Constructor") };
    let surface = crate::api::extended_surface(&iface)?;
    Some((surface, name.value.as_str().to_string()))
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
        | Ty::Gen(e, ..)
        | Ty::AsyncGen(e) => vec![(**e).clone()],
        Ty::Map(k, v) => vec![(**k).clone(), (**v).clone()],
        _ => Vec::new(),
    }
}

/// The name an instantiation is filed under, which is also its symbol.
pub(super) fn instance_key(surface: &str, name: &str, n: usize) -> String {
    // Both halves are sanitised, and the member for the same reason the
    // surface is: a setter's key is `count=`, which is not a symbol.
    let sane = |s: &str| -> String {
        s.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect()
    };
    format!("ext${}${}${n}", sane(surface), sane(name))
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
                    // Unless a declaration file is what declared it, which has
                    // no code in it and so could not have been the write
                    // either. `@types/node` says node has an `AbortController`
                    // and a `FormData`; it is describing the host rather than
                    // adding to it, and sixty-seven of those refused a program
                    // for naming a global it never reads. What this compiler
                    // has answers, and `undefined` names what it has not, at
                    // the line that reads it.
                    if self.graph.unit(f).declaration {
                        continue;
                    }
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

    /// Scan all evaluated non-declaration modules (before `erase_literal_types`)
    /// to identify constant-key `globalThis[K]` / `global[K]` accesses that can
    /// lower directly to cached module-global `Ty::Unknown` slots (`g.gslot.<hash>`)
    /// instead of `ts_global_record` + `ts_map_slot_str` + `ts.unknown.set`.
    ///
    /// Soundness invariant: if an unshadowed `globalThis` / `global` escapes as
    /// a value anywhere, or is dynamically indexed / deleted / tested via `in`,
    /// `global_record_dynamic` is set to `true` and `global_const_slots` stays
    /// empty so direct slots can never desync with `ts_global_record`. Any key
    /// also reached by static dot access, `ext_globals`, `in`, `delete`, update,
    /// call, or destructuring is excluded.
    pub(super) fn collect_global_const_slots(&mut self) {
        enum ConstKey {
            Str(String),
            Symbol,
        }

        fn fnv1a_64(bytes: &[u8]) -> u64 {
            let mut h: u64 = 0xcbf2_9ce4_8422_2325;
            for &b in bytes {
                h ^= u64::from(b);
                h = h.wrapping_mul(0x0100_0000_01b3);
            }
            h
        }

        fn is_reserved_global_key(a: &Analysis, k: &str) -> bool {
            crate::api::global_typeof(k).is_some()
                || crate::api::libs::global_source(k).is_some()
                || crate::api::find("globalThis", k).is_some()
                || crate::api::find("", k).is_some()
                || crate::api::surface_name(k).is_some()
                || crate::api::nested_surface("globalThis", k).is_some()
                || crate::infer::global_module(k).is_some()
                || crate::ty::builtin_ctor_name(k).is_some()
                || crate::ty::builtin_named(k).is_some()
                || a.ext_globals.contains_key(k)
                || a.global_values.keys().any(|(_, name)| name == k)
                || matches!(
                    k,
                    "globalThis"
                        | "global"
                        | "self"
                        | "window"
                        | "undefined"
                        | "NaN"
                        | "Infinity"
                        | "eval"
                        | "isNaN"
                        | "isFinite"
                        | "parseInt"
                        | "parseFloat"
                        | "encodeURI"
                        | "decodeURI"
                        | "encodeURIComponent"
                        | "decodeURIComponent"
                        | "escape"
                        | "unescape"
                        | "__proto__"
                        | "constructor"
                        | "toString"
                        | "valueOf"
                        | "hasOwnProperty"
                        | "isPrototypeOf"
                        | "propertyIsEnumerable"
                        | "toLocaleString"
                        | "prototype"
                        | "__defineGetter__"
                        | "__defineSetter__"
                        | "__lookupGetter__"
                        | "__lookupSetter__"
                )
        }

        struct Walk<'w, 'a> {
            a: &'w Analysis,
            semantic: &'w Semantic<'a>,
            sym_base: usize,
            dynamic: bool,
            in_unsupported_target: bool,
            candidates: HashSet<String>,
            excluded_keys: HashSet<String>,
            key_nodes: HashMap<NodeId, String>,
        }

        impl<'w, 'a> Walk<'w, 'a> {
            fn is_unshadowed_global_ident(&self, id: &IdentifierReference<'_>) -> bool {
                matches!(id.name.as_str(), "globalThis" | "global")
                    && id
                        .reference_id
                        .get()
                        .and_then(|rid| self.semantic.scoping().get_reference(rid).symbol_id())
                        .is_none()
            }

            fn is_global_obj(&self, e: &Expression<'_>) -> bool {
                crate::loader::global_object(e)
                    .is_some_and(|(root, _)| self.is_unshadowed_global_ident(root))
            }

            fn resolve_const_key(&self, expr: &Expression<'_>) -> Option<ConstKey> {
                let mut inner = expr.without_parentheses();
                while let Expression::TSAsExpression(a) = inner {
                    inner = a.expression.without_parentheses();
                }
                match inner {
                    Expression::StringLiteral(s) => {
                        return Some(ConstKey::Str(s.value.as_str().to_string()));
                    }
                    Expression::TemplateLiteral(t) if t.expressions.is_empty() && t.quasis.len() == 1 => {
                        if let Some(cooked) = t.quasis.first().and_then(|q| q.value.cooked) {
                            return Some(ConstKey::Str(cooked.as_str().to_string()));
                        }
                    }
                    _ => {}
                }
                let node = expr.node_id();
                let mut str_lit: Option<String> = None;
                let mut all_sym = true;
                let mut any_ty = false;
                let consider_ty =
                    |t: &Ty, any_ty: &mut bool, all_sym: &mut bool, str_lit: &mut Option<String>| -> bool {
                        *any_ty = true;
                        match t.inner() {
                            Ty::StrLit(s) if !t.is_opt() => {
                                *all_sym = false;
                                match str_lit {
                                    None => {
                                        *str_lit = Some(s.clone());
                                        true
                                    }
                                    Some(prev) => prev.as_str() == s.as_str(),
                                }
                            }
                            Ty::Symbol | Ty::UniqueSym(_) if !t.is_opt() => str_lit.is_none(),
                            _ => {
                                *all_sym = false;
                                false
                            }
                        }
                    };
                let mut ok = true;
                if let Some(t) = self.a.ty.get(&node) {
                    ok = consider_ty(t, &mut any_ty, &mut all_sym, &mut str_lit);
                }
                if ok {
                    for (&(_, nid), t) in &self.a.scoped_ty {
                        if nid == node && !consider_ty(t, &mut any_ty, &mut all_sym, &mut str_lit) {
                            ok = false;
                            break;
                        }
                    }
                }
                if !any_ty
                    && let Expression::Identifier(id) = inner
                    && let Some(local) = id
                        .reference_id
                        .get()
                        .and_then(|rid| self.semantic.scoping().get_reference(rid).symbol_id())
                {
                    let sym = self.a.aliased(SymbolId::from_usize(local.index() + self.sym_base));
                    if let Some(t) = self.a.var_ty.get(&sym) {
                        ok = consider_ty(t, &mut any_ty, &mut all_sym, &mut str_lit);
                    }
                }
                if ok && any_ty {
                    if let Some(s) = str_lit {
                        return Some(ConstKey::Str(s));
                    }
                    if all_sym {
                        return Some(ConstKey::Symbol);
                    }
                }
                if !any_ty || !ok {
                    // Fall back to `index_key` if every recorded scope agrees on one name
                    // and the node is not typed as a symbol.
                    let mut named: Option<&str> = None;
                    let mut idx_ok = true;
                    if let Some(crate::infer::IndexKey::Named(s)) = self.a.index_key.get(&node) {
                        named = Some(s.as_str());
                    }
                    for (&(_, nid), k) in &self.a.scoped_index_key {
                        if nid == node {
                            match k {
                                crate::infer::IndexKey::Named(s) => match named {
                                    None => named = Some(s.as_str()),
                                    Some(prev) if prev == s.as_str() => {}
                                    _ => {
                                        idx_ok = false;
                                        break;
                                    }
                                },
                                _ => {
                                    idx_ok = false;
                                    break;
                                }
                            }
                        }
                    }
                    if idx_ok
                        && let Some(s) = named
                        && !matches!(
                            self.a.ty.get(&node).map(Ty::inner),
                            Some(Ty::Symbol | Ty::UniqueSym(_))
                        )
                    {
                        return Some(ConstKey::Str(s.to_string()));
                    }
                }
                None
            }

            fn record_excluded_computed<'x>(&mut self, m: &ComputedMemberExpression<'x>) {
                let saved = self.in_unsupported_target;
                self.in_unsupported_target = false;
                oxc_ast_visit::Visit::visit_expression(self, &m.expression);
                self.in_unsupported_target = saved;
                match self.resolve_const_key(&m.expression) {
                    Some(ConstKey::Str(k)) => {
                        self.excluded_keys.insert(k);
                    }
                    Some(ConstKey::Symbol) => {}
                    None => {
                        self.dynamic = true;
                    }
                }
            }
        }

        impl<'x> oxc_ast_visit::Visit<'x> for Walk<'_, '_> {
            fn visit_ts_type(&mut self, _: &TSType<'x>) {}
            fn visit_ts_interface_declaration(&mut self, _: &TSInterfaceDeclaration<'x>) {}
            fn visit_ts_type_alias_declaration(&mut self, _: &TSTypeAliasDeclaration<'x>) {}
            fn visit_ts_class_implements(&mut self, _: &TSClassImplements<'x>) {}
            fn visit_ts_global_declaration(&mut self, _: &TSGlobalDeclaration<'x>) {}
            fn visit_ts_external_module_declaration(&mut self, _: &TSExternalModuleDeclaration<'x>) {}

            fn visit_ts_namespace_declaration(&mut self, it: &TSNamespaceDeclaration<'x>) {
                if !it.declare {
                    oxc_ast_visit::walk::walk_ts_namespace_declaration(self, it);
                }
            }

            fn visit_function(
                &mut self,
                it: &Function<'x>,
                flags: oxc_syntax::scope::ScopeFlags,
            ) {
                if !it.declare && it.body.is_some() {
                    oxc_ast_visit::walk::walk_function(self, it, flags);
                }
            }

            fn visit_class(&mut self, it: &Class<'x>) {
                if !it.declare {
                    oxc_ast_visit::walk::walk_class(self, it);
                }
            }

            fn visit_static_member_expression(&mut self, m: &StaticMemberExpression<'x>) {
                if self.is_global_obj(&m.object) {
                    let prop = m.property.name.as_str();
                    if matches!(
                        prop,
                        "globalThis"
                            | "global"
                            | "self"
                            | "window"
                            | "hasOwnProperty"
                            | "propertyIsEnumerable"
                            | "__lookupGetter__"
                            | "__lookupSetter__"
                            | "__defineGetter__"
                            | "__defineSetter__"
                    ) {
                        self.dynamic = true;
                    } else {
                        self.excluded_keys.insert(prop.to_string());
                    }
                    return;
                }
                oxc_ast_visit::walk::walk_static_member_expression(self, m);
            }

            fn visit_computed_member_expression(&mut self, m: &ComputedMemberExpression<'x>) {
                if self.is_global_obj(&m.object) {
                    let saved = self.in_unsupported_target;
                    self.in_unsupported_target = false;
                    oxc_ast_visit::Visit::visit_expression(self, &m.expression);
                    self.in_unsupported_target = saved;
                    match self.resolve_const_key(&m.expression) {
                        Some(ConstKey::Str(k)) => {
                            if self.in_unsupported_target || is_reserved_global_key(self.a, &k) {
                                self.excluded_keys.insert(k);
                            } else {
                                self.candidates.insert(k.clone());
                                self.key_nodes.insert(m.node_id(), k);
                            }
                        }
                        Some(ConstKey::Symbol) => {}
                        None => {
                            self.dynamic = true;
                        }
                    }
                    return;
                }
                oxc_ast_visit::walk::walk_computed_member_expression(self, m);
            }

            fn visit_binary_expression(&mut self, b: &BinaryExpression<'x>) {
                if b.operator == BinaryOperator::In && self.is_global_obj(&b.right) {
                    let saved = self.in_unsupported_target;
                    self.in_unsupported_target = false;
                    oxc_ast_visit::Visit::visit_expression(self, &b.left);
                    self.in_unsupported_target = saved;
                    match self.resolve_const_key(&b.left) {
                        Some(ConstKey::Str(k)) => {
                            self.excluded_keys.insert(k);
                        }
                        Some(ConstKey::Symbol) => {}
                        None => {
                            self.dynamic = true;
                        }
                    }
                    return;
                }
                oxc_ast_visit::walk::walk_binary_expression(self, b);
            }

            fn visit_unary_expression(&mut self, u: &UnaryExpression<'x>) {
                if u.operator == UnaryOperator::Delete
                    && let Expression::ComputedMemberExpression(m) = u.argument.without_parentheses()
                    && self.is_global_obj(&m.object)
                {
                    self.record_excluded_computed(m);
                    return;
                }
                oxc_ast_visit::walk::walk_unary_expression(self, u);
            }

            fn visit_update_expression(&mut self, u: &UpdateExpression<'x>) {
                if let SimpleAssignmentTarget::ComputedMemberExpression(m) = &u.argument
                    && self.is_global_obj(&m.object)
                {
                    self.record_excluded_computed(m);
                    return;
                }
                oxc_ast_visit::walk::walk_update_expression(self, u);
            }

            fn visit_call_expression(&mut self, c: &CallExpression<'x>) {
                if let Expression::ComputedMemberExpression(m) = c.callee.without_parentheses()
                    && self.is_global_obj(&m.object)
                {
                    self.record_excluded_computed(m);
                    for arg in &c.arguments {
                        oxc_ast_visit::Visit::visit_argument(self, arg);
                    }
                    return;
                }
                oxc_ast_visit::walk::walk_call_expression(self, c);
            }

            fn visit_new_expression(&mut self, n: &NewExpression<'x>) {
                if let Expression::ComputedMemberExpression(m) = n.callee.without_parentheses()
                    && self.is_global_obj(&m.object)
                {
                    self.record_excluded_computed(m);
                    for arg in &n.arguments {
                        oxc_ast_visit::Visit::visit_argument(self, arg);
                    }
                    return;
                }
                oxc_ast_visit::walk::walk_new_expression(self, n);
            }

            fn visit_assignment_target_pattern(&mut self, it: &AssignmentTargetPattern<'x>) {
                let saved = self.in_unsupported_target;
                self.in_unsupported_target = true;
                oxc_ast_visit::walk::walk_assignment_target_pattern(self, it);
                self.in_unsupported_target = saved;
            }

            fn visit_assignment_target_with_default(
                &mut self,
                it: &AssignmentTargetWithDefault<'x>,
            ) {
                oxc_ast_visit::Visit::visit_assignment_target(self, &it.binding);
                let saved = self.in_unsupported_target;
                self.in_unsupported_target = false;
                oxc_ast_visit::Visit::visit_expression(self, &it.init);
                self.in_unsupported_target = saved;
            }

            fn visit_for_in_statement(&mut self, it: &ForInStatement<'x>) {
                let saved = self.in_unsupported_target;
                self.in_unsupported_target = true;
                oxc_ast_visit::Visit::visit_for_statement_left(self, &it.left);
                self.in_unsupported_target = false;
                oxc_ast_visit::Visit::visit_expression(self, &it.right);
                oxc_ast_visit::Visit::visit_statement(self, &it.body);
                self.in_unsupported_target = saved;
            }

            fn visit_for_of_statement(&mut self, it: &ForOfStatement<'x>) {
                let saved = self.in_unsupported_target;
                self.in_unsupported_target = true;
                oxc_ast_visit::Visit::visit_for_statement_left(self, &it.left);
                self.in_unsupported_target = false;
                oxc_ast_visit::Visit::visit_expression(self, &it.right);
                oxc_ast_visit::Visit::visit_statement(self, &it.body);
                self.in_unsupported_target = saved;
            }

            fn visit_identifier_reference(&mut self, id: &IdentifierReference<'x>) {
                if self.is_unshadowed_global_ident(id) {
                    self.dynamic = true;
                }
            }
        }

        let evaluated = self.graph.evaluated();
        let mut dynamic = false;
        let mut candidates: HashSet<String> = HashSet::default();
        let mut excluded_keys: HashSet<String> = HashSet::default();
        let mut key_nodes: HashMap<NodeId, String> = HashMap::default();

        for &f in &self.graph.order {
            let unit = self.graph.unit(f);
            if unit.declaration || !evaluated.contains(&f) {
                continue;
            }
            let mut w = Walk {
                a: &self.a,
                semantic: &unit.semantic,
                sym_base: unit.sym_base,
                dynamic: false,
                in_unsupported_target: false,
                candidates: HashSet::default(),
                excluded_keys: HashSet::default(),
                key_nodes: HashMap::default(),
            };
            for st in &unit.program.body {
                oxc_ast_visit::Visit::visit_statement(&mut w, st);
            }
            if w.dynamic {
                dynamic = true;
                break;
            }
            candidates.extend(w.candidates);
            excluded_keys.extend(w.excluded_keys);
            key_nodes.extend(w.key_nodes);
        }

        self.a.global_record_dynamic = dynamic;
        if dynamic {
            self.a.global_const_slots.clear();
            self.a.global_const_key_nodes.clear();
            return;
        }
        let mut keys: Vec<String> = candidates
            .into_iter()
            .filter(|k| !excluded_keys.contains(k) && !is_reserved_global_key(&self.a, k))
            .collect();
        keys.sort();
        let mut used_slots: HashSet<String> = HashSet::default();
        for k in keys {
            let base = format!("g.gslot.{:016x}", fnv1a_64(k.as_bytes()));
            let slot = if used_slots.insert(base.clone()) {
                base
            } else {
                let mut n = 2usize;
                loop {
                    let cand = format!("{base}.{n}");
                    if used_slots.insert(cand.clone()) {
                        break cand;
                    }
                    n += 1;
                }
            };
            self.a.global_const_slots.insert(k, slot);
        }
        key_nodes.retain(|_, k| self.a.global_const_slots.contains_key(k));
        self.a.global_const_key_nodes = key_nodes;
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
                // `count: number` on a builtin surface is a *computed*
                // property, which is the only kind a fixed layout can gain and
                // is the one Swift's extensions allow. Its value comes from a
                // getter, and `Object.defineProperty` is where a program
                // writes one.
                if let TSSignature::TSPropertySignature(p) = member {
                    let Some(name) = super::field_name(&p.key) else { continue };
                    let Some(ann) = &p.type_annotation else {
                        self.err(p.span, format!("`{iface}.{name}` needs a type"));
                        continue;
                    };
                    self.declare_ext_prop(
                        surface,
                        iface,
                        name,
                        &tp,
                        Some(ann),
                        p.optional,
                        p.span,
                    );
                    continue;
                }
                let TSSignature::TSMethodSignature(m) = member else { continue };
                let Some(name) = super::field_name(&m.key) else { continue };
                // `get count(): number` is the same declaration as
                // `count: number` beside it, and a `set` half declares nothing
                // the getter did not.
                if m.kind != TSMethodSignatureKind::Method {
                    if m.kind == TSMethodSignatureKind::Get {
                        self.declare_ext_prop(
                            surface,
                            iface,
                            name,
                            &tp,
                            m.return_type.as_deref(),
                            false,
                            m.span,
                        );
                    }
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
                        prop: false,
                        setter: None,
                        tp: tp.clone(),
                        mtp: match &m.type_parameters {
                            Some(ps) => super::decl::type_params_of(ps),
                            None => Vec::new(),
                        },
                        params: Some(&m.params),
                        ret: m.return_type.as_deref(),
                        optional: false,
                        file: self.file,
                        span: m.span,
                        body: None,
                    },
                );
            }
        }
    }

    /// One computed property on a builtin surface, from either spelling.
    ///
    /// A property signature and a `get` accessor declare the same thing, so
    /// they land here rather than twice. `params` is empty and `ret` is what
    /// the read answers, which is what makes the getter an ordinary body with
    /// no parameters and a receiver.
    fn declare_ext_prop(
        &mut self,
        surface: &'static str,
        iface: &str,
        name: String,
        tp: &[String],
        ret: Option<&'a TSTypeAnnotation<'a>>,
        optional: bool,
        span: Span,
    ) {
        if crate::api::surface_has(surface, &name) == Some(true) {
            return;
        }
        let key = (surface.to_string(), name.clone());
        if let Some(prev) = self.ext_decls.get(&key) {
            let there = self.graph.unit(prev.file).path.display().to_string();
            self.err(
                span,
                format!(
                    "`{surface}.{name}` is declared twice, here and in {there}; every \
                     extension is visible at once here, so two of them under one name have \
                     no read that could tell them apart"
                ),
            );
            return;
        }
        let Some(ret) = ret else {
            self.err(span, format!("`{iface}.{name}` needs a type"));
            return;
        };
        self.ext_decls.insert(
            key,
            ExtDecl {
                surface,
                name,
                prop: true,
                setter: None,
                tp: tp.to_vec(),
                mtp: Vec::new(),
                params: None,
                ret: Some(ret),
                optional,
                file: self.file,
                span,
                body: None,
            },
        );
    }

    fn collect_ext_bodies(&mut self, body: &'a [Statement<'a>]) {
        for w in ext_writes(body) {
            let iface = if w.proto { w.base.clone() } else { format!("{}Constructor", w.base) };
            let Some(surface) = crate::api::extended_surface(&iface) else { continue };
            let key = (surface.to_string(), w.name.clone());
            let Some(decl) = self.ext_decls.get_mut(&key) else { continue };
            // The two halves of a computed property, and the two ways of
            // getting one wrong: a descriptor on a member declared as a
            // method, and an assignment to one declared as a property.
            if decl.prop != w.prop {
                let (a, b) = if w.prop {
                    ("a property", "`Object.defineProperty`")
                } else {
                    ("a method", "an assignment")
                };
                self.err(
                    w.span,
                    format!(
                        "`{surface}.{}` is declared as {a} and written with {b}; a method is \
                         `{surface}.{} = function () {{ ... }}` and a property is \
                         `Object.defineProperty({surface}, \"{}\", {{ get() {{ ... }} }})`",
                        w.name, w.name, w.name
                    ),
                );
                continue;
            }
            if w.setter {
                if decl.setter.is_some() {
                    self.err(
                        w.span,
                        format!("`{surface}.{}` has two setters", w.name),
                    );
                    continue;
                }
                decl.setter = Some(ExtBody { file: self.file, func: w.func });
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
        let lonely: Vec<(Span, FileId, String, String, bool)> = self
            .ext_decls
            .values()
            .filter(|d| d.body.is_none())
            .map(|d| (d.span, d.file, d.surface.to_string(), d.name.clone(), d.prop))
            .collect();
        for (span, file, surface, name, prop) in lonely {
            // A declaration file has no code in it, so it is not where the
            // body was going to be and its declaration is a description of the
            // surface rather than an addition to it. `@types/node` naming the
            // thirty `Buffer` members this compiler has not built is that, and
            // refusing there refused a program that reads none of them. The
            // pair still matches across files, which is what `@types/acme`
            // declaring what `acme` implements needs; what is gone is the
            // refusal of a half that no file with code in it wrote. A member
            // nothing built is then named where it is called, which is the
            // line the program wrote.
            if self.graph.unit(file).declaration {
                continue;
            }
            let base = surface.strip_suffix(".prototype").unwrap_or(&surface);
            let target =
                if surface.ends_with(".prototype") { format!("{base}.prototype") } else { base.into() };
            if prop {
                let save = self.file;
                self.file = file;
                self.err(
                    span,
                    format!(
                        "`{surface}.{name}` is declared and nothing gives it a value. A \
                         computed property is read through a getter, and \
                         `Object.defineProperty({target}, \"{name}\", {{ get() {{ ... }} }})` \
                         is what writes one; a layout here has no slot to add"
                    ),
                );
                self.file = save;
                continue;
            }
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

    /// Which interface each augmentation merges into, as the check stage
    /// merged them, which follows a re-export to the declaration. Only a
    /// plain interface: a generic one or one with a call signature is left
    /// to `apply_augmentations`, which refuses or reports it.
    pub(super) fn index_augmentations(&mut self) {
        for f in self.graph.order.clone() {
            if self.graph.unit(f).declaration {
                continue;
            }
            let body = &self.graph.unit(f).program.body;
            for stmt in crate::loader::top_level(body).iter().filter_map(|t| t.as_stmt()) {
                let Statement::TSExternalModuleDeclaration(m) = stmt else { continue };
                let inner = m.body.as_ref().map(|b| b.body.as_slice()).unwrap_or_default();
                if Self::augments_a_value(inner) {
                    continue;
                }
                for member in inner {
                    let d = match member {
                        Statement::TSInterfaceDeclaration(d) => &**d,
                        Statement::ExportDeclaration(e) => match &e.declaration {
                            Declaration::TSInterfaceDeclaration(d) => &**d,
                            _ => continue,
                        },
                        _ => continue,
                    };
                    if d.type_parameters.is_some() {
                        continue;
                    }
                    let Some((target, at)) = self.checked_merge_target(f, d.node_id()) else { continue };
                    let unit = self.graph.unit(target);
                    let plain = unit.local_node_id(at).is_some_and(|n| {
                        matches!(unit.semantic.nodes().kind(n), oxc_ast::AstKind::TSInterfaceDeclaration(t)
                            if t.type_parameters.is_none()
                                && !t.body.body.iter().any(|s| matches!(s, TSSignature::TSCallSignatureDeclaration(_))))
                    });
                    if plain {
                        self.augmenting.entry(at).or_default().push((f, d));
                    }
                }
            }
        }
    }

    /// The members an augmentation declares, added to the layout `idx`,
    /// resolved in the scope of the file that wrote them.
    pub(super) fn merge_augmentation(&mut self, idx: u32, d: &'a TSInterfaceDeclaration<'a>) {
        // `interface ContextVariableMap extends RequestIdVariables {}` is how
        // a middleware adds its variables: a base's members are the
        // augmentation's as much as its own are.
        let mut fields = self.augmentation_base_fields(&d.extends);
        for f in self.signature_fields_pub(&d.body.body) {
            match fields.iter().position(|b| b.name == f.name) {
                Some(i) => fields[i] = f,
                None => fields.push(f),
            }
        }
        let sh = &mut self.a.shapes[idx as usize];
        for f in fields {
            if sh.fields.iter().any(|x| x.name == f.name) {
                continue;
            }
            sh.keys.push(f.name.clone());
            sh.fields.push(f);
        }
        super::decl::sort_layout(&mut sh.fields);
        self.augmented.insert(d.node_id());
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
                    // A built-in module has no layout here to add to, so an
                    // augmentation of one may only redeclare what this
                    // compiler builds. That is how a program tells tsc about
                    // a member of this compiler's own, `WASI.handle`, which
                    // node's types have not got.
                    Some(crate::loader::Dep::Builtin(_)) => {
                        self.check_builtin_augmentation(spec, inner);
                        continue;
                    }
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
                    if self.augmented.contains(&d.node_id()) {
                        continue;
                    }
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
                    // Declared there, or exported from where it is: a merge
                    // into a name a module re-exports reaches the
                    // declaration, as `tsc`'s does.
                    let declared = self.shape_by_name[target as usize].get(name).copied()
                        .or_else(|| self.exports[target as usize].get(name).and_then(|e| e.shape));
                    let Some(idx) = declared else {
                        self.err(
                            d.span,
                            format!("`{spec}` declares no `{name}` for this to merge into"),
                        );
                        continue;
                    };
                    self.merge_augmentation(idx, d);
                }
            }
        }
    }

    /// `declare module "node:wasi" { interface WASI { handle(...) } }`,
    /// checked: every member named is one the table builds on that
    /// surface, or the augmentation is refused naming the one that is not.
    fn check_builtin_augmentation(&mut self, spec: &str, inner: &'a [Statement<'a>]) {
        for member in inner {
            let d = match member {
                Statement::TSInterfaceDeclaration(d) => &**d,
                Statement::ExportDeclaration(e) => match &e.declaration {
                    Declaration::TSInterfaceDeclaration(d) => &**d,
                    _ => continue,
                },
                _ => continue,
            };
            let name = d.id.name.as_str();
            let surface = format!("{name}.prototype");
            for sig in &d.body.body {
                let (key, span) = match sig {
                    TSSignature::TSMethodSignature(m) => (m.key.static_name(), m.span),
                    TSSignature::TSPropertySignature(p) => (p.key.static_name(), p.span),
                    _ => continue,
                };
                let Some(key) = key else { continue };
                if crate::api::surface_has(&surface, &key) != Some(true) {
                    self.err(
                        span,
                        format!(
                            "`{spec}` is a built-in module, and `{name}.{key}` is not a member this \
                             compiler builds; an augmentation of a built-in module may only redeclare \
                             one that is, which is how tsc is told about a member node's types lack"
                        ),
                    );
                }
            }
        }
    }

    /// Whether this call is the definition site of a computed property the
    /// program declared, which emits nothing.
    pub(super) fn is_ext_define(&self, c: &CallExpression<'a>) -> bool {
        let Some((surface, name)) = define_property_target(c) else { return false };
        self.ext_decls.get(&(surface.to_string(), name)).is_some_and(|d| d.prop)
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
    pub(super) fn extension_for(
        &mut self,
        recv: &Ty,
        name: &str,
        c: &'a CallExpression<'a>,
    ) -> Option<String> {
        let recv = recv.inner().widen_lits();
        for surface in crate::api::surfaces_for(&recv) {
            let key = (surface.to_string(), name.to_string());
            if !self.ext_decls.contains_key(&key) {
                continue;
            }
            return self.instantiate_ext(&key, &recv, Some(c));
        }
        None
    }

    /// The same, for a static surface, whose receiver is the constructor and
    /// so carries no type arguments of its own.
    pub(super) fn static_extension_for(
        &mut self,
        surface: &str,
        name: &str,
        c: &'a CallExpression<'a>,
    ) -> Option<String> {
        let key = (surface.to_string(), name.to_string());
        if !self.ext_decls.contains_key(&key) {
            return None;
        }
        self.instantiate_ext(&key, &Ty::Void, Some(c))
    }

    /// The member's own type arguments, read from the call the way a generic
    /// method's are.
    ///
    /// Two sets of parameters meet here and they come from two places: the
    /// interface's are the receiver's and the member's are the call's. Both
    /// are in scope while the signature is resolved, the receiver's first, so
    /// `pair<U>(a: T, b: U)` reads `T` off the array and `U` off the argument.
    fn member_args(
        &mut self,
        decl_file: FileId,
        name: &str,
        mtp: &[super::TypeParam<'a>],
        params: Option<&'a FormalParameters<'a>>,
        outer: &HashMap<String, Ty>,
        c: &'a CallExpression<'a>,
    ) -> Option<HashMap<String, Ty>> {
        if mtp.is_empty() {
            return Some(HashMap::default());
        }
        let items: &'a [FormalParameter<'a>] = match params {
            Some(p) => &p.items,
            None => &[],
        };
        let written: Vec<&'a TSType<'a>> = match &c.type_arguments {
            Some(a) => a.params.iter().collect(),
            None => Vec::new(),
        };
        let save = self.file;
        self.file = decl_file;
        self.type_params.push(outer.clone());
        let args = self.read_type_args(
            super::generic::CallSite { span: c.span, node: Some(c.node_id()) },
            name,
            mtp,
            decl_file,
            &written,
            Decl { params: items, rest: None, ret: None },
            &c.arguments,
            None,
        );
        self.type_params.pop();
        self.file = save;
        args
    }

    /// One body per receiver type, the way a generic function has one per set
    /// of type arguments, and for the same reason: `T` in the declaration is
    /// the receiver's element type and two receivers are two answers.
    fn instantiate_ext(
        &mut self,
        key: &(String, String),
        recv: &Ty,
        call: Option<&'a CallExpression<'a>>,
    ) -> Option<String> {
        let (surface, name, tp, mtp, params, ret, decl_file, span, body) = {
            let d = self.ext_decls.get(key)?;
            (
                d.surface,
                d.name.clone(),
                d.tp.clone(),
                d.mtp.clone(),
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
        let mut binds: HashMap<String, Ty> = tp.iter().cloned().zip(args).collect();
        // The member's own, read from the call. `groupBy<K>(f)` on an
        // `Array<T>` is one instantiation per `K` as well as per `T`, exactly
        // as a generic method on a class is.
        let margs_map = match call {
            Some(c) => self.member_args(decl_file, &name, &mtp, params, &binds, c)?,
            None if mtp.is_empty() => HashMap::default(),
            None => return None,
        };
        let margs: Vec<Ty> =
            mtp.iter().filter_map(|p| margs_map.get(&p.name).cloned()).collect();
        if margs.len() < mtp.len() {
            return None;
        }
        binds.extend(margs_map);

        let ikey = (surface.to_string(), name.clone(), recv.clone(), margs.clone());
        if let Some(k) = self.a.ext_instances.get(&ikey) {
            let k = k.clone();
            if let Some(c) = call {
                self.a.ext_targets.insert((self.scope, c.node_id()), k.clone());
            }
            return Some(k);
        }

        let n = self.a.ext_instances.len();
        let fkey = instance_key(surface, &name, n);
        let scope = self.fresh_scope();
        let save = self.file;
        self.file = decl_file;
        self.type_params.push(binds);
        let ptypes = params.map(|p| self.param_types(p)).unwrap_or_default();
        let rty = match ret {
            Some(a) => self.resolve(&a.type_annotation),
            None => Ty::Void,
        };
        self.type_params.pop();
        self.file = save;

        // A coroutine body, which the receiver reaches through slot zero of a
        // frame exactly as a class method's does. The declaration says
        // `Promise<T>` and the body answers a `T`, so the return is unwrapped
        // here the way `collect_fns` unwraps a `function`'s.
        let is_async = body.func.r#async;
        let is_generator = body.func.generator;
        let (yields, returned, sent) = match (&rty, is_generator, is_async) {
            (Ty::Gen(t, r, n), true, false) => ((**t).clone(), (**r).clone(), (**n).clone()),
            (Ty::AsyncGen(t), true, true) => ((**t).clone(), Ty::Void, Ty::Unknown),
            (_, true, _) => {
                let save = self.file;
                self.file = decl_file;
                self.err(
                    span,
                    format!(
                        "`{surface}.{name}` has a generator body, so it answers a \
                         `Generator<T>`; the declaration says `{}`",
                        self.a.show(&rty)
                    ),
                );
                self.file = save;
                (Ty::Error, Ty::Void, Ty::Unknown)
            }
            _ => (Ty::Void, Ty::Void, Ty::Unknown),
        };
        let rty = if is_generator { returned } else { super::decl::unwrap_async(rty, is_async) };

        let count = ptypes.len();
        self.a.fns.insert(
            fkey.clone(),
            FnSig {
                function_kind: if is_generator { crate::ty::FunctionKind::Generator } else { crate::ty::FunctionKind::NonConstructor },
                reads_arguments: false,
                arguments_length_only: false,
                min_args: params.map(super::decl::required_args).unwrap_or(0),
                rest: params.is_some_and(|p| p.rest.is_some()),
                is_async,
                is_generator,
                yields,
                sent,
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
                receiver: None, properties: None, predicate: None,
            },
        );
        self.a.ext_instances.insert(ikey, fkey.clone());
        if let Some(c) = call {
            self.a.ext_targets.insert((self.scope, c.node_id()), fkey.clone());
        }
        self.a.ext_bodies.push(crate::infer::ExtInstance {
            key: fkey.clone(),
            surface: surface.to_string(),
            name,
            recv: recv.clone(),
            margs,
            body_file: body.file,
            body_node: body.func.node_id(),
            scope,
        });
        self.pending_ext.push(fkey.clone());
        Some(fkey)
    }

    /// The getter or setter behind a computed property a program added, or
    /// `None` where no program declared one.
    pub(super) fn ext_property_for(
        &mut self,
        recv: &Ty,
        name: &str,
        setter: bool,
    ) -> Option<String> {
        let recv = recv.inner().widen_lits();
        for surface in crate::api::surfaces_for(&recv) {
            let key = (surface.to_string(), name.to_string());
            if !self.ext_decls.get(&key).is_some_and(|d| d.prop) {
                continue;
            }
            return self.instantiate_ext_prop(&key, &recv, setter);
        }
        None
    }

    /// One body per receiver, the way a method's is, with the half named in
    /// the key: a setter takes the value where a getter takes nothing.
    fn instantiate_ext_prop(
        &mut self,
        key: &(String, String),
        recv: &Ty,
        setter: bool,
    ) -> Option<String> {
        let (surface, name, tp, ret, optional, decl_file, span, body) = {
            let d = self.ext_decls.get(key)?;
            let body = if setter { d.setter? } else { d.body? };
            (d.surface, d.name.clone(), d.tp.clone(), d.ret, d.optional, d.file, d.span, body)
        };
        let half = if setter { format!("{name}=") } else { name.clone() };
        let ikey = (surface.to_string(), half.clone(), recv.clone(), Vec::new());
        if let Some(k) = self.a.ext_instances.get(&ikey) {
            return Some(k.clone());
        }
        let args = recv_args(recv);
        if args.len() < tp.len() {
            let save = self.file;
            self.file = decl_file;
            self.err(
                span,
                format!("`{surface}.{name}` binds fewer type parameters than it declares"),
            );
            self.file = save;
            return None;
        }
        let binds: HashMap<String, Ty> = tp.iter().cloned().zip(args).collect();
        let n = self.a.ext_instances.len();
        let fkey = instance_key(surface, &half, n);
        let scope = self.fresh_scope();
        let save = self.file;
        self.file = decl_file;
        self.type_params.push(binds);
        let vty = match ret {
            Some(a) => self.resolve(&a.type_annotation),
            None => Ty::Void,
        };
        // `p?: T` on a computed property is `T | undefined` and nothing else.
        // A stored property's `?` is a presence bit in a layout, which is why
        // this used to be refused; a computed one has no slot, so the question
        // never reaches a layout and the answer is the type `tsc` gives it.
        let vty = if optional { vty.opt() } else { vty };
        self.type_params.pop();
        self.file = save;

        // A setter's body cannot be a coroutine, and that is the write half
        // rather than a leftover: `x.p = v` is a statement, so a promise it
        // answered would have nowhere to go and nothing could await it.
        if setter && (body.func.r#async || body.func.generator) {
            let save = self.file;
            self.file = body.file;
            self.err(
                body.func.span,
                format!(
                    "`{surface}.{name}`'s setter cannot be a coroutine: an assignment is a \
                     statement, so there is nowhere for the promise to go"
                ),
            );
            self.file = save;
            return None;
        }
        // A getter's can. The declaration says `Promise<T>` or `Generator<T>`
        // and the body answers a `T`, exactly as a method's does, and reading
        // the property is the call that makes one: `await x.p` is how a
        // program waits for it, which is ordinary rather than exotic.
        let is_async = body.func.r#async;
        let is_generator = body.func.generator;
        let (yields, returned, sent) = match (&vty, is_generator, is_async) {
            (Ty::Gen(t, r, n), true, false) => ((**t).clone(), (**r).clone(), (**n).clone()),
            (Ty::AsyncGen(t), true, true) => ((**t).clone(), Ty::Void, Ty::Unknown),
            (_, true, _) => {
                let save = self.file;
                self.file = decl_file;
                self.err(
                    span,
                    format!(
                        "`{surface}.{name}` has a generator body, so reading it answers a \
                         `Generator<T>`; the declaration says `{}`",
                        self.a.show(&vty)
                    ),
                );
                self.file = save;
                (Ty::Error, Ty::Void, Ty::Unknown)
            }
            _ => (Ty::Void, Ty::Void, Ty::Unknown),
        };
        let read = if is_generator { returned } else { super::decl::unwrap_async(vty, is_async) };
        let (params, rty) =
            if setter { (vec![read], Ty::Void) } else { (Vec::new(), read) };
        let count = params.len();
        self.a.fns.insert(
            fkey.clone(),
            FnSig {
                function_kind: if is_generator { crate::ty::FunctionKind::Generator } else { crate::ty::FunctionKind::NonConstructor },
                reads_arguments: false,
                arguments_length_only: false,
                min_args: count,
                rest: false,
                is_async,
                is_generator,
                yields,
                sent,
                ll_name: format!("@ts.{fkey}"),
                params,
                ret: rty,
                param_repr: vec![Repr::F64; count],
                ret_repr: Repr::F64,
                receiver: None, properties: None, predicate: None,
            },
        );
        self.a.ext_instances.insert(ikey, fkey.clone());
        self.a.ext_bodies.push(crate::infer::ExtInstance {
            key: fkey.clone(),
            surface: surface.to_string(),
            name: half,
            recv: recv.clone(),
            margs: Vec::new(),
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
            let bare = inst.name.strip_suffix('=').unwrap_or(&inst.name).to_string();
            let key = (inst.surface.clone(), bare);
            let Some(decl) = self.ext_decls.get(&key) else { continue };
            let body = if inst.name.ends_with('=') { decl.setter } else { decl.body };
            let Some(body) = body else { continue };
            let tp = decl.tp.clone();
            let Some(sig) = self.a.fns.get(&fkey).cloned() else { continue };
            let mtp = decl.mtp.clone();
            let mut binds: HashMap<String, Ty> =
                tp.into_iter().zip(recv_args(&inst.recv)).collect();
            binds.extend(
                mtp.iter().map(|p| p.name.clone()).zip(inst.margs.iter().cloned()),
            );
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
            self.tc_body_of(GenericSyntax::Fn(body.func), &fkey, &sig);
            if has_this {
                self.this_sym.pop();
            }
            self.type_params.pop();
            self.scope = save_scope;
            self.file = save;
        }
    }
}

/// What reading a computed property answers, given the signature its getter
/// was built with.
///
/// The signature carries what the *body* answers, which for a coroutine is not
/// what the read is worth: an `async` getter's body answers a `T` and reading
/// the property gives a `Promise<T>`, exactly as calling an `async` method
/// does. One function because the checker and the builder both need the
/// answer, and a disagreement between them is a value read at the wrong type.
pub(crate) fn accessor_result(sig: &crate::infer::FnSig) -> Ty {
    sig.call_result()
}
