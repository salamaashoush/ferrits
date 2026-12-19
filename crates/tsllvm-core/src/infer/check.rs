//! Pass A: type every expression, bind variable types, report type errors.
//!
//! Statements and declarations. The expression half is [`super::expr`].

use std::sync::Arc;
use super::*;

struct PendingMember<'a> {
    file: FileId,
    scope: u32,
    class: String,
    name: String,
    body: MemberBody<'a>,
}

/// Whether a method's own body returns a value anywhere, nested functions and
/// classes having returns of their own. One that does not answers `void`
/// whatever any type turns out to be, so it is settled once read.
fn fn_returns_a_value(f: &Function<'_>) -> bool {
    use oxc_ast_visit::Visit;
    struct Returns(bool);
    impl<'a> Visit<'a> for Returns {
        fn visit_return_statement(&mut self, statement: &ReturnStatement<'a>) {
            self.0 |= statement.argument.is_some();
        }
        fn visit_function(&mut self, _: &Function<'a>, _: oxc_syntax::scope::ScopeFlags) {}
        fn visit_arrow_function_expression(&mut self, _: &ArrowFunctionExpression<'a>) {}
        fn visit_class(&mut self, _: &Class<'a>) {}
    }
    let mut found = Returns(false);
    if let Some(body) = &f.body {
        found.visit_function_body(body);
    }
    found.0
}

fn returns_a_value(method: &MethodDefinition<'_>) -> bool {
    fn_returns_a_value(&method.value)
}

/// The mark in a class's settled set that says every member is.
const EVERY_MEMBER: &str = "\0every";

/// What names a member across passes: a method by its symbol, which every
/// view of it shares, and a field by its class and name.
fn member_key(a: &Analysis, class: &str, name: &str, body: &MemberBody<'_>) -> String {
    match body {
        MemberBody::Method(method) => {
            let info = a.classes.get(class);
            let sig = info.and_then(|info| {
                if method.kind == MethodDefinitionKind::Get { info.getters.get(name) } else { info.methods.get(name) }
            });
            sig.map_or_else(|| format!("{class}\0{name}"), |sig| sig.ll_name.clone())
        }
        MemberBody::Es5Method(_, is_get) => {
            let info = a.classes.get(class);
            let sig = info.and_then(|info| {
                if *is_get { info.getters.get(name) } else { info.methods.get(name) }
            });
            sig.map_or_else(|| format!("{class}\0{name}"), |sig| sig.ll_name.clone())
        }
        MemberBody::Static(_, fkey) => format!("static\0{fkey}"),
        MemberBody::Field(_) | MemberBody::JsField(..) | MemberBody::Es5JsField(_) => {
            format!("{class}\0{name}")
        }
        MemberBody::StaticField(_) => format!("{class}\0static\0{name}"),
    }
}

enum MemberBody<'a> {
    Method(&'a MethodDefinition<'a>),
    /// An ES5 prototype method or mixed-in method/getter (`(func, is_get)`).
    Es5Method(&'a Function<'a>, bool),
    Field(&'a Expression<'a>),
    /// An unannotated JS class field inferred from `this.<name> = <rhs>`
    /// assignments inside the class's constructor and methods.
    JsField(&'a Class<'a>, bool),
    /// An unannotated field of an ES5 prototype class inferred from
    /// `this.<name> = <rhs>` inside its constructor and prototype methods.
    Es5JsField(bool),
    /// A static method or getter, whose signature is in `fns` under this key.
    Static(&'a MethodDefinition<'a>, String),
    /// A static field's initialiser, which runs where the class is
    /// evaluated with the class as `this`.
    StaticField(&'a Expression<'a>),
}


struct JsFieldBodyScan {
    rhs_by_field: HashMap<String, Vec<NodeId>>,
    reads_other_target: HashMap<String, HashSet<String>>,
    reads_self: HashSet<String>,
}

#[derive(Default)]
struct JsFieldAcc {
    collected: Vec<Ty>,
    in_ctor: bool,
    saw_unsettled: bool,
    from_unsettled_method: bool,
    reads_self: bool,
    method_read_pending: bool,
    reads_other_target: HashSet<String>,
}

/// Collect all `this.<field> = <rhs>` RHS `NodeId`s for every target field in
/// `targets` in one AST pass over `body` (stopping at nested functions/classes).
fn collect_js_fields_in_body(
    body: &FunctionBody<'_>,
    targets: &HashSet<&str>,
) -> JsFieldBodyScan {
    use oxc_ast_visit::Visit;
    struct RhsThisReads<'b> {
        targets: &'b HashSet<&'b str>,
        field: &'b str,
        reads_self: bool,
        reads_other: Vec<&'b str>,
    }
    impl<'a> Visit<'a> for RhsThisReads<'_> {
        fn visit_static_member_expression(&mut self, expr: &StaticMemberExpression<'a>) {
            if matches!(expr.object.without_parentheses(), Expression::ThisExpression(_)) {
                let prop = expr.property.name.as_str();
                if prop == self.field {
                    self.reads_self = true;
                } else if let Some(&other) = self.targets.get(prop) {
                    self.reads_other.push(other);
                }
            }
            oxc_ast_visit::walk::walk_static_member_expression(self, expr);
        }
        fn visit_function(&mut self, _: &Function<'a>, _: oxc_syntax::scope::ScopeFlags) {}
        fn visit_class(&mut self, _: &Class<'a>) {}
    }
    struct Finder<'b> {
        targets: &'b HashSet<&'b str>,
        scan: JsFieldBodyScan,
    }
    impl<'a> Visit<'a> for Finder<'_> {
        fn visit_assignment_expression(&mut self, expr: &AssignmentExpression<'a>) {
            if matches!(
                expr.operator,
                AssignmentOperator::Assign
                    | AssignmentOperator::LogicalNullish
                    | AssignmentOperator::LogicalOr
            ) && let AssignmentTarget::StaticMemberExpression(sm) = &expr.left
                && matches!(sm.object.without_parentheses(), Expression::ThisExpression(_))
            {
                let prop = sm.property.name.as_str();
                if let Some(&target) = self.targets.get(prop) {
                    self.scan
                        .rhs_by_field
                        .entry(target.to_string())
                        .or_default()
                        .push(expr.right.node_id());
                    if matches!(
                        expr.operator,
                        AssignmentOperator::LogicalNullish | AssignmentOperator::LogicalOr
                    ) {
                        self.scan.reads_self.insert(target.to_string());
                    }
                    let mut rhs_scan = RhsThisReads {
                        targets: self.targets,
                        field: target,
                        reads_self: false,
                        reads_other: Vec::new(),
                    };
                    rhs_scan.visit_expression(&expr.right);
                    if rhs_scan.reads_self {
                        self.scan.reads_self.insert(target.to_string());
                    }
                    if !rhs_scan.reads_other.is_empty() {
                        let entry = self
                            .scan
                            .reads_other_target
                            .entry(target.to_string())
                            .or_default();
                        for other in rhs_scan.reads_other {
                            entry.insert(other.to_string());
                        }
                    }
                }
            }
            oxc_ast_visit::walk::walk_assignment_expression(self, expr);
        }
        fn visit_function(&mut self, _: &Function<'a>, _: oxc_syntax::scope::ScopeFlags) {}
        fn visit_class(&mut self, _: &Class<'a>) {}
    }
    let mut finder = Finder {
        targets,
        scan: JsFieldBodyScan {
            rhs_by_field: HashMap::default(),
            reads_other_target: HashMap::default(),
            reads_self: HashSet::default(),
        },
    };
    finder.visit_function_body(body);
    finder.scan
}

impl<'a> Infer<'a> {
    pub(super) fn enter_arguments(&mut self, args_use: ArgumentsUse, params: &[Ty], rest: bool, span: Span) {
        self.binds_arguments.push(args_use != ArgumentsUse::None);
        if args_use != ArgumentsUse::Full { return; }
        let fixed = params.len() - usize::from(rest);
        for ty in &params[..fixed] { self.check(span, ty, &Ty::Unknown); }
        if rest {
            match params[fixed].inner() {
                Ty::Tuple(items) => {
                    for ty in items { self.check(span, ty, &Ty::Unknown); }
                }
                Ty::Array(elem) => self.check(span, elem, &Ty::Unknown),
                _ => {}
            }
        }
    }

    pub(super) fn type_relation(&self) -> crate::relation::TypeRelation<'_> {
        let boxed = if self.quiet || self.probing || self.speculative {
            &self.scratch_boxed
        } else {
            &self.boxed
        };
        crate::relation::TypeRelation {
            a: &self.a,
            boxed,
            assuming: &self.assuming,
            widened: &self.widened,
            viewed: &self.viewed,
            no_views: false,
            type_level: false,
            js_erased: self.graph.unit(self.file).program.source_type.is_javascript(),
        }
    }

    /// Propagate `polymorphic = true` (and sorted `vslots`) to `abstract`
    /// root instantiations of a generic class whenever another root
    /// instantiation of that generic class is polymorphic (e.g.
    /// `ReasonBase<"Fail">` extended by `Fail<E>` beside `ReasonBase<string>`
    /// used only in a generic constraint). Both then share the exact same
    /// vtable header slot and field offsets.
    pub(super) fn sync_abstract_generic_polymorphic(&mut self) {
        let mut poly_generics: HashSet<String> = HashSet::default();
        for (cls, (generic, _)) in &self.a.class_origin {
            if self.a.classes.get(cls).is_some_and(|ci| ci.polymorphic && ci.base.is_none()) {
                poly_generics.insert(generic.clone());
            }
        }
        if poly_generics.is_empty() {
            return;
        }
        let targets: Vec<String> = self
            .a
            .class_origin
            .iter()
            .filter(|(cls, (generic, _))| {
                poly_generics.contains(generic)
                    && self
                        .a
                        .classes
                        .get(*cls)
                        .is_some_and(|ci| ci.is_abstract && !ci.polymorphic && ci.base.is_none())
            })
            .map(|(cls, _)| cls.clone())
            .collect();
        for cls in targets {
            if let Some(ci) = self.a.classes.get_mut(&cls) {
                ci.polymorphic = true;
                if ci.vslots.is_empty() {
                    let mut slots = Vec::new();
                    let mut names: Vec<&String> = ci.methods.keys().filter(|n| !n.starts_with('#')).collect();
                    names.sort();
                    slots.extend(names.into_iter().map(|n| VSlot::Method(n.clone())));
                    let mut names: Vec<&String> = ci.getters.keys().collect();
                    names.sort();
                    slots.extend(names.into_iter().map(|n| VSlot::Get(n.clone())));
                    let mut names: Vec<&String> = ci.setters.keys().collect();
                    names.sort();
                    slots.extend(names.into_iter().map(|n| VSlot::Set(n.clone())));
                    ci.vslots = slots;
                }
            }
        }
    }

    pub(super) fn typecheck(&mut self, program: &'a Program<'a>) {
        self.mark_top_globals(&program.body);
        let tops = crate::loader::top_level(&program.body);
        for top in &tops {
            match top {
                crate::loader::Top::Fn(f) => {
                    if f.id.as_ref().and_then(|id| self.binding_sym(id)).is_some_and(|s| {
                        self.a.es5_ctor_syms.contains_key(&s) || self.a.null_proto_ctors.contains(&s)
                    }) {
                        continue;
                    }
                    self.tc_function(f);
                }
                crate::loader::Top::Class(c, name) => self.tc_class(c, name),
                // A generic arrow has no body to check here for the reason a
                // generic function has none: each set of type arguments a call
                // wrote is typed separately, from the queue `drain_instances`
                // walks.
                crate::loader::Top::Arrow(..) => {}
                crate::loader::Top::Stmt(other) => self.tc_stmt(other),
            }
        }
        let es5_owned: Vec<String> = self
            .a
            .es5_classes
            .iter()
            .filter(|(_, e)| e.file == self.file)
            .map(|(k, _)| k.clone())
            .collect();
        for cname in es5_owned {
            self.tc_es5_class(&cname);
        }
    }

    /// What a named function answers, where it did not say.
    ///
    /// A lambda has had this since it was written: the position it is written
    /// in names the type, or the first `return` does. A named function had
    /// neither and was `void` whatever it answered, so
    /// `function row(n: number) { return { n, sq: n * n }; }` could not be
    /// used at all. What that made awkward is exactly the thing this compiler
    /// is best at: an object with no interface declared for it and none
    /// needed, which is what every `JSON.stringify` of a result wants.
    ///
    /// The first `return` decides, which is the rule a lambda already follows.
    /// A second one of a different type is caught where the body is checked,
    /// against the type this settled on.
    pub(super) fn infer_returns(&mut self, body: &'a [Statement<'a>]) {
        let fns: Vec<&'a Function<'a>> =
            crate::loader::top_level(body).iter().filter_map(|t| t.as_fn()).collect();
        for f in fns {
            let Some(id) = &f.id else { continue };
            let Some(name) = self.fn_key(id.name.as_str()).cloned() else { continue };
            // A generator answers nothing; what it did not say is what it
            // yields, which its body says the way a body says what it returns.
            if f.generator {
                if f.return_type.is_none()
                    && !self.unsettled.contains(&name)
                    && let Some(sig) = self.a.fns.get(&name).cloned()
                    && matches!(sig.yields, Ty::Void | Ty::Error)
                {
                    match self.infer_body_yield(GenericSyntax::Fn(f), &name, &sig) {
                        Some(t) => {
                            if let Some(e) = self.a.fns.get_mut(&name) {
                                e.yields = t;
                            }
                        }
                        None => self.err(f.span, "this generator yields nothing a type can be read from; give it a `Generator<T>` return type"),
                    }
                }
                if f.return_type.is_none()
                    && !f.r#async
                    && let Some((returned, sent)) = self.checked_generator_parts(f.node_id())
                    && let Some(e) = self.a.fns.get_mut(&name)
                {
                    e.ret = returned;
                    e.sent = sent;
                }
                continue;
            }
            // A body cannot say what it answers until its own parameters have
            // types. The round of `infer_params` that settles them is the one
            // that comes back here.
            if self.unsettled.contains(&name) {
                continue;
            }
            let Some(sig) = self.a.fns.get(&name).cloned() else { continue };
            let callable = matches!(&sig.ret, Ty::Fn(_));
            if f.return_type.is_some() && !callable {
                continue;
            }
            if sig.ret != Ty::Void && !callable {
                continue;
            }
            if !callable && !fn_returns_a_value(f) {
                continue;
            }
            let found = self.infer_body_return(GenericSyntax::Fn(f), &name, &sig);
            if f.return_type.is_some() { continue; }
            match found {
                Some(t) if t != Ty::Void && t != Ty::Never => {
                    if let Some(e) = self.a.fns.get_mut(&name) {
                        e.ret = t;
                    }
                }
                _ => {}
            }
        }
    }

    /// What a generator's body yields, read off it with nothing reported: the
    /// one type every `yield` hands over, or their join where they differ.
    pub(super) fn infer_body_yield(&mut self, body: GenericSyntax<'a>, name: &str, sig: &FnSig) -> Option<Ty> {
        let LamBody::Block(block) = body.body()? else { return None };
        let quiet = std::mem::replace(&mut self.quiet, true);
        self.enter_arguments(sig.arguments_use(), &sig.params, sig.rest, body.span());
        self.bind_params(body.params(), &sig.params);
        let prev = self.cur_fn.replace(FnKey::Free(name.to_string()));
        let prev_async = std::mem::replace(&mut self.in_async, sig.is_async);
        let prev_yield = self.yield_ty.replace(Ty::Unknown);
        let probe = self.yield_probe.replace(Vec::new());
        self.this_sym.extend(sig.receiver.clone());
        self.tc_seq(&block.statements);
        if sig.receiver.is_some() {
            self.this_sym.pop();
        }
        let seen = std::mem::replace(&mut self.yield_probe, probe).unwrap_or_default();
        self.yield_ty = prev_yield;
        self.in_async = prev_async;
        self.cur_fn = prev;
        self.quiet = quiet;
        self.binds_arguments.pop();
        let seen: Vec<Ty> = seen.into_iter().filter(|t| *t != Ty::Error).collect();
        match seen.len() {
            0 => None,
            1 => seen.into_iter().next(),
            _ => Some(Ty::Sum(self.intern_sum(seen))),
        }
    }

    pub(super) fn infer_body_return(&mut self, body: GenericSyntax<'a>, name: &str, sig: &FnSig) -> Option<Ty> {
        let body_syntax = body.body()?;
        let quiet = std::mem::replace(&mut self.quiet, true);
        self.enter_arguments(sig.arguments_use(), &sig.params, sig.rest, body.span());
        self.bind_params(body.params(), &sig.params);
        let prev = self.cur_fn.replace(FnKey::Free(name.to_string()));
        let prev_async = std::mem::replace(&mut self.in_async, sig.is_async);
        let prev_inferring = self.inferring_member.replace(sig.ll_name.clone());
        self.this_sym.extend(sig.receiver.clone());
        let found = match body_syntax {
            LamBody::Block(block) => self.body_return_ty(body.node_id(), &block.statements, None),
            LamBody::Expr(expr) => Some(self.tc_expr(expr, None)),
        };
        self.inferring_member = prev_inferring;
        if let Some(class) = self.callable_return_origin(body) {
            self.a.callable_returns.insert(name.to_string(), class);
        } else {
            self.a.callable_returns.remove(name);
        }
        if sig.receiver.is_some() {
            self.this_sym.pop();
        }
        self.in_async = prev_async;
        self.cur_fn = prev;
        self.quiet = quiet;
        self.binds_arguments.pop();
        found
    }

    /// What each generator method yields, where it did not say, read off its
    /// body once the classes it names have their members.
    fn infer_member_yields(&mut self, only: Option<&str>) {
        let classes: Vec<String> = self.a.class_order.iter()
            .filter(|key| only.is_none_or(|o| o == key.as_str()))
            .filter(|key| self.class_sources.contains_key(*key)).cloned().collect();
        for key in classes {
            let (file, scope, class) = self.class_sources[&key];
            if !self.evaluated.contains(&file) {
                continue;
            }
            for element in &class.body.body {
                let ClassElement::MethodDefinition(method) = element else { continue };
                let f = &method.value;
                if !f.generator || f.return_type.is_some() || f.body.is_none() || method.kind != MethodDefinitionKind::Method {
                    continue;
                }
                let Some(name) = crate::infer::member_name(&self.a, &method.key) else { continue };
                let Some(info) = self.a.classes.get(&key) else { continue };
                let sig = if method.r#static {
                    info.static_methods.get(&name).and_then(|k| self.a.fns.get(k)).cloned()
                } else {
                    info.methods.get(&name).cloned()
                };
                let Some(sig) = sig.filter(|s| s.yields == Ty::Void) else { continue };
                let (outer_file, outer_scope) = (self.file, self.scope);
                let outer_params = std::mem::take(&mut self.type_params);
                self.file = file;
                self.scope = scope;
                if let Some(args) = self.class_args.get(&key) { self.type_params.push(args.clone()); }
                // A static's receiver is its signature's, which
                // `infer_body_yield` binds itself.
                if !method.r#static { self.this_sym.push(Ty::Class(key.clone())); }
                let found = self.infer_body_yield(GenericSyntax::Fn(f), &sig.ll_name, &sig);
                let parts = if f.r#async { None } else { self.checked_generator_parts(f.node_id()) };
                if !method.r#static { self.this_sym.pop(); }
                self.type_params = outer_params;
                self.file = outer_file;
                self.scope = outer_scope;
                let Some(yields) = found else {
                    self.err(method.span, "this generator yields nothing a type can be read from; give it a `Generator<T>` return type");
                    continue;
                };
                // A member is copied into every class that inherits it, so
                // what was read is written wherever the same body is named.
                let ll = sig.ll_name.clone();
                let settle = |held: &mut FnSig| {
                    held.yields = yields.clone();
                    if let Some((returned, sent)) = &parts {
                        held.ret = returned.clone();
                        held.sent = sent.clone();
                    }
                };
                for info in self.a.classes.values_mut() {
                    info.methods.values_mut().filter(|s| s.ll_name == ll).for_each(settle);
                }
                self.a.fns.values_mut().filter(|s| s.ll_name == ll).for_each(settle);
            }
        }
    }

    /// Reading an unfinished field postpones the whole inference attempt,
    /// including a generic call that would otherwise cache its recovery type.
    pub(super) fn inferred_field_type(&mut self, ty: Ty) -> Ty {
        if ty == Ty::Error && self.inferring_members { self.member_read_pending = true; }
        ty
    }

    /// A class made again from blank: whatever was settled about its members
    /// was settled about the class it replaced.
    pub(super) fn forget_members(&mut self, class: &str) {
        self.settled_members.remove(class);
        self.remade_classes.insert(class.to_string());
    }

    /// Infer the type of an unannotated JS class field from all `this.<field> = <rhs>`
    /// writes across the class's constructor, methods, getters, and setters.
    fn infer_js_field_ty(
        &mut self,
        class_key: &str,
        class: &'a Class<'a>,
        field_name: &str,
        optional: bool,
    ) -> Option<Ty> {
        let info = self.a.classes.get(class_key)?.clone();
        let prev_elsewhere = std::mem::replace(&mut self.runs_elsewhere, true);
        let prev_pending = std::mem::replace(&mut self.member_read_pending, false);
        let prev_field = self
            .inferring_js_field
            .replace((class_key.to_string(), field_name.to_string()));
        let mut collected: Vec<Ty> = Vec::new();
        let mut in_ctor = false;
        let mut saw_unsettled = false;
        let mut blocked_by_unsettled_method = false;
        for el in &class.body.body {
            let ClassElement::MethodDefinition(m) = el else { continue };
            if m.r#static {
                continue;
            }
            let Some(body) = &m.value.body else { continue };
            let rhs_ids = crate::infer::decl::collect_js_field_rhs_ids(body, field_name);
            if rhs_ids.is_empty() {
                continue;
            }
            if m.kind == MethodDefinitionKind::Constructor {
                in_ctor = true;
                if self.unsettled.contains(&format!("ctor:{class_key}")) {
                    saw_unsettled = true;
                    blocked_by_unsettled_method = true;
                    break;
                }
            }
            let (params, method_key): (Vec<Ty>, Option<String>) = match m.kind {
                MethodDefinitionKind::Constructor => (info.ctor.clone().unwrap_or_default(), None),
                MethodDefinitionKind::Method => crate::infer::member_name(&self.a, &m.key)
                    .and_then(|n| info.methods.get(&n))
                    .map(|s| (s.params.clone(), Some(s.ll_name.clone())))
                    .unwrap_or_default(),
                MethodDefinitionKind::Get => crate::infer::member_name(&self.a, &m.key)
                    .and_then(|n| info.getters.get(&n))
                    .map(|s| (s.params.clone(), Some(s.ll_name.clone())))
                    .unwrap_or_default(),
                MethodDefinitionKind::Set => crate::infer::member_name(&self.a, &m.key)
                    .and_then(|n| info.setters.get(&n))
                    .map(|s| (s.params.clone(), Some(s.ll_name.clone())))
                    .unwrap_or_default(),
            };
            if method_key.as_ref().is_some_and(|k| self.unsettled.contains(k)) {
                saw_unsettled = true;
                blocked_by_unsettled_method = true;
                break;
            }
            self.bind_params(&m.value.params, &params);
            let prev_async = std::mem::replace(&mut self.in_async, m.value.r#async);
            self.tc_seq(&body.statements);
            self.in_async = prev_async;
            for id in rhs_ids {
                match self.a.ty.get(&id).cloned() {
                    Some(t) if !matches!(t, Ty::Error | Ty::Void | Ty::Never) => {
                        collected.push(t.widen_lits());
                    }
                    Some(Ty::Error | Ty::Void | Ty::Never) | None => {
                        saw_unsettled = true;
                    }
                    _ => {}
                }
            }
        }
        // Also scan any statically mixed-in members (data field initializers
        // and `this.<field> = ...` writes inside mixin methods/accessors).
        if !blocked_by_unsettled_method
            && let Some(mixins) = self.a.class_mixins.get(class_key).cloned()
        {
            let save_file = self.file;
            for m in mixins {
                self.file = m.file;
                let unit = self.graph.unit(m.file);
                let Some(local) = unit.local_node_id(m.node) else { continue };
                match m.kind {
                    crate::infer::MixinMemberKind::Field if m.name == field_name => {
                        if let oxc_ast::AstKind::ObjectProperty(prop) = unit.semantic.nodes().kind(local) {
                            let t = self.tc_expr(&prop.value, None);
                            if !matches!(t, Ty::Error | Ty::Void | Ty::Never) {
                                in_ctor = true;
                                collected.push(t.widen_lits());
                            }
                        }
                    }
                    crate::infer::MixinMemberKind::Method
                    | crate::infer::MixinMemberKind::Get
                    | crate::infer::MixinMemberKind::Set => {
                        let oxc_ast::AstKind::Function(f) = unit.semantic.nodes().kind(local) else {
                            continue;
                        };
                        let Some(body) = &f.body else { continue };
                        let rhs_ids = crate::infer::decl::collect_js_field_rhs_ids(body, field_name);
                        if rhs_ids.is_empty() {
                            continue;
                        }
                        let params = match m.kind {
                            crate::infer::MixinMemberKind::Method => info.methods.get(&m.name),
                            crate::infer::MixinMemberKind::Get => info.getters.get(&m.name),
                            crate::infer::MixinMemberKind::Set => info.setters.get(&m.name),
                            _ => None,
                        }
                        .map(|s| s.params.clone())
                        .unwrap_or_default();
                        self.bind_params(&f.params, &params);
                        let prev_async = std::mem::replace(&mut self.in_async, f.r#async);
                        self.tc_seq(&body.statements);
                        self.in_async = prev_async;
                        for id in rhs_ids {
                            if let Some(t) = self.a.ty.get(&id).cloned()
                                && !matches!(t, Ty::Error | Ty::Void | Ty::Never)
                            {
                                collected.push(t.widen_lits());
                            }
                        }
                    }
                    _ => {}
                }
            }
            self.file = save_file;
        }
        self.inferring_js_field = prev_field;
        // Only defer when a method/ctor writing `field_name` is itself unsettled
        // or one of `field_name`'s own RHS expressions failed to type; unrelated
        // `this.<other_field> = ...` writes in the same constructor must not
        // form a false cycle across sibling fields.
        self.member_read_pending = prev_pending || saw_unsettled;
        self.runs_elsewhere = prev_elsewhere;
        if blocked_by_unsettled_method || collected.is_empty() {
            return None;
        }
        let mut ty = self.join_types(collected)?;
        // An untyped JS class/mixin field whose only visible initializers are
        // `null` or `undefined` (e.g. `label: null` on a prototype mixin) is a
        // nullable placeholder populated externally or via dynamic assignment.
        if matches!(ty, Ty::Null | Ty::Undef) {
            ty = Ty::Any;
        }
        if (optional || !in_ctor) && !matches!(ty, Ty::Undef | Ty::Any | Ty::Unknown) {
            ty = ty.opt_with(Nullish::UNDEF);
        }
        Some(ty)
    }

    fn scan_js_mixins_batch(
        &mut self,
        class_key: &str,
        info: &ClassInfo,
        targets: &HashSet<&str>,
        acc: &mut HashMap<String, JsFieldAcc>,
    ) {
        let Some(mixins) = self.a.class_mixins.get(class_key).cloned() else { return };
        let save_file = self.file;
        for m in mixins {
            self.file = m.file;
            let unit = self.graph.unit(m.file);
            let Some(local) = unit.local_node_id(m.node) else { continue };
            match m.kind {
                crate::infer::MixinMemberKind::Field if targets.contains(m.name.as_str()) => {
                    if acc.get(&m.name).is_some_and(|a| a.from_unsettled_method) {
                        continue;
                    }
                    if let oxc_ast::AstKind::ObjectProperty(prop) = unit.semantic.nodes().kind(local) {
                        let t = self.tc_expr(&prop.value, None);
                        if !matches!(t, Ty::Error | Ty::Void | Ty::Never)
                            && let Some(a) = acc.get_mut(&m.name)
                        {
                            a.in_ctor = true;
                            a.collected.push(t.widen_lits());
                        }
                    }
                }
                crate::infer::MixinMemberKind::Method
                | crate::infer::MixinMemberKind::Get
                | crate::infer::MixinMemberKind::Set => {
                    let oxc_ast::AstKind::Function(f) = unit.semantic.nodes().kind(local) else {
                        continue;
                    };
                    let Some(body) = &f.body else { continue };
                    let scan = collect_js_fields_in_body(body, targets);
                    if scan.rhs_by_field.is_empty() {
                        continue;
                    }
                    if scan
                        .rhs_by_field
                        .keys()
                        .all(|fname| acc.get(fname).is_some_and(|a| a.from_unsettled_method))
                    {
                        continue;
                    }
                    let params = match m.kind {
                        crate::infer::MixinMemberKind::Method => info.methods.get(&m.name),
                        crate::infer::MixinMemberKind::Get => info.getters.get(&m.name),
                        crate::infer::MixinMemberKind::Set => info.setters.get(&m.name),
                        _ => None,
                    }
                    .map(|s| s.params.clone())
                    .unwrap_or_default();
                    self.member_read_pending = false;
                    self.bind_params(&f.params, &params);
                    let prev_async = std::mem::replace(&mut self.in_async, f.r#async);
                    self.tc_seq(&body.statements);
                    self.in_async = prev_async;
                    let body_read_pending = self.member_read_pending;
                    for (fname, rhs_ids) in scan.rhs_by_field {
                        let Some(a) = acc.get_mut(&fname) else { continue };
                        if body_read_pending {
                            a.method_read_pending = true;
                        }
                        if scan.reads_self.contains(&fname) {
                            a.reads_self = true;
                        }
                        if let Some(others) = scan.reads_other_target.get(&fname) {
                            a.reads_other_target.extend(others.iter().cloned());
                        }
                        for id in rhs_ids {
                            if let Some(t) = self.a.ty.get(&id).cloned()
                                && !matches!(t, Ty::Error | Ty::Void | Ty::Never)
                            {
                                a.collected.push(t.widen_lits());
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        self.file = save_file;
    }

    fn finalize_js_fields_batch(
        &mut self,
        class_key: &str,
        class: Option<&'a Class<'a>>,
        fields: &[(String, bool)],
        acc: &HashMap<String, JsFieldAcc>,
    ) -> HashMap<String, (Option<Ty>, bool)> {
        let mut results: HashMap<String, (Option<Ty>, bool)> = HashMap::default();
        for (fname, optional) in fields {
            let Some(a) = acc.get(fname) else { continue };
            if a.from_unsettled_method {
                results.insert(fname.clone(), (None, true));
                continue;
            }
            if a.saw_unsettled && a.reads_self && a.method_read_pending {
                let prev = std::mem::replace(&mut self.member_read_pending, false);
                let found = match class {
                    Some(c) => self.infer_js_field_ty(class_key, c, fname, *optional),
                    None => self.infer_es5_js_field_ty(class_key, fname, *optional),
                };
                let pending_flag = std::mem::replace(&mut self.member_read_pending, prev);
                results.insert(fname.clone(), (found, pending_flag));
                continue;
            }
            let found = if a.collected.is_empty() {
                None
            } else if let Some(mut ty) = self.join_types(a.collected.clone()) {
                if matches!(ty, Ty::Null | Ty::Undef) {
                    ty = Ty::Any;
                }
                if (*optional || !a.in_ctor) && !matches!(ty, Ty::Undef | Ty::Any | Ty::Unknown) {
                    ty = ty.opt_with(Nullish::UNDEF);
                }
                Some(ty)
            } else {
                None
            };
            results.insert(fname.clone(), (found, a.saw_unsettled));
        }
        // If any independent field in this batch is guaranteed to settle right now,
        // defer sibling fields whose RHS read another unsettled target field so
        // they re-evaluate on the very next pass with their sibling's settled type.
        let any_clean_settling = fields.iter().any(|(fname, _)| {
            let is_settling = results.get(fname).is_some_and(|(found, saw_unsettled)| {
                !*saw_unsettled
                    && found.as_ref().is_some_and(|ty| {
                        !matches!(ty, Ty::Error | Ty::Never)
                            && *ty != PENDING
                            && !self.has_refused(ty)
                    })
            });
            is_settling && acc.get(fname).is_none_or(|a| a.reads_other_target.is_empty())
        });
        if any_clean_settling {
            for (fname, _) in fields {
                if acc.get(fname).is_some_and(|a| !a.reads_other_target.is_empty()) {
                    results.insert(fname.clone(), (None, true));
                }
            }
        }
        results
    }

    /// Infer all unsettled JS fields of `class` in a single pass over its
    /// constructor, methods, accessors, and statically mixed-in members.
    fn infer_js_fields_batch(
        &mut self,
        class_key: &str,
        class: &'a Class<'a>,
        fields: &[(String, bool)],
    ) -> HashMap<String, (Option<Ty>, bool)> {
        let Some(info) = self.a.classes.get(class_key).cloned() else {
            return HashMap::default();
        };
        let targets: HashSet<&str> = fields.iter().map(|(n, _)| n.as_str()).collect();
        let mut acc: HashMap<String, JsFieldAcc> = fields
            .iter()
            .map(|(n, _)| (n.clone(), JsFieldAcc::default()))
            .collect();
        let prev_elsewhere = std::mem::replace(&mut self.runs_elsewhere, true);
        let prev_pending = std::mem::replace(&mut self.member_read_pending, false);
        let prev_field = self.inferring_js_field.take();
        let ctor_key = format!("ctor:{class_key}");
        for el in &class.body.body {
            let ClassElement::MethodDefinition(m) = el else { continue };
            if m.r#static {
                continue;
            }
            let Some(body) = &m.value.body else { continue };
            let scan = collect_js_fields_in_body(body, &targets);
            if scan.rhs_by_field.is_empty() {
                continue;
            }
            let is_ctor = m.kind == MethodDefinitionKind::Constructor;
            let (params, method_unsettled): (Vec<Ty>, bool) = match m.kind {
                MethodDefinitionKind::Constructor => (
                    info.ctor.clone().unwrap_or_default(),
                    self.unsettled.contains(&ctor_key),
                ),
                MethodDefinitionKind::Method => crate::infer::member_name(&self.a, &m.key)
                    .and_then(|n| info.methods.get(&n))
                    .map(|s| (s.params.clone(), self.unsettled.contains(&s.ll_name)))
                    .unwrap_or_default(),
                MethodDefinitionKind::Get => crate::infer::member_name(&self.a, &m.key)
                    .and_then(|n| info.getters.get(&n))
                    .map(|s| (s.params.clone(), self.unsettled.contains(&s.ll_name)))
                    .unwrap_or_default(),
                MethodDefinitionKind::Set => crate::infer::member_name(&self.a, &m.key)
                    .and_then(|n| info.setters.get(&n))
                    .map(|s| (s.params.clone(), self.unsettled.contains(&s.ll_name)))
                    .unwrap_or_default(),
            };
            if method_unsettled {
                for fname in scan.rhs_by_field.keys() {
                    if let Some(a) = acc.get_mut(fname) {
                        if is_ctor {
                            a.in_ctor = true;
                        }
                        a.saw_unsettled = true;
                        a.from_unsettled_method = true;
                    }
                }
                continue;
            }
            if scan
                .rhs_by_field
                .keys()
                .all(|fname| acc.get(fname).is_some_and(|a| a.from_unsettled_method))
            {
                continue;
            }
            self.member_read_pending = false;
            self.bind_params(&m.value.params, &params);
            let prev_async = std::mem::replace(&mut self.in_async, m.value.r#async);
            self.tc_seq(&body.statements);
            self.in_async = prev_async;
            let body_read_pending = self.member_read_pending;
            for (fname, rhs_ids) in scan.rhs_by_field {
                let Some(a) = acc.get_mut(&fname) else { continue };
                if is_ctor {
                    a.in_ctor = true;
                }
                if body_read_pending {
                    a.method_read_pending = true;
                }
                if scan.reads_self.contains(&fname) {
                    a.reads_self = true;
                }
                if let Some(others) = scan.reads_other_target.get(&fname) {
                    a.reads_other_target.extend(others.iter().cloned());
                }
                for id in rhs_ids {
                    match self.a.ty.get(&id).cloned() {
                        Some(t) if !matches!(t, Ty::Error | Ty::Void | Ty::Never) => {
                            a.collected.push(t.widen_lits());
                        }
                        Some(Ty::Error | Ty::Void | Ty::Never) | None => {
                            a.saw_unsettled = true;
                        }
                        _ => {}
                    }
                }
            }
        }
        self.scan_js_mixins_batch(class_key, &info, &targets, &mut acc);
        self.inferring_js_field = prev_field;
        self.member_read_pending = prev_pending;
        self.runs_elsewhere = prev_elsewhere;
        self.finalize_js_fields_batch(class_key, Some(class), fields, &acc)
    }

    fn infer_es5_js_field_ty(
        &mut self,
        class_key: &str,
        field_name: &str,
        optional: bool,
    ) -> Option<Ty> {
        let es5 = self.a.es5_classes.get(class_key)?.clone();
        let info = self.a.classes.get(class_key)?.clone();
        let unit = self.graph.unit(es5.file);
        let nodes = unit.semantic.nodes();
        let prev_elsewhere = std::mem::replace(&mut self.runs_elsewhere, true);
        let prev_pending = std::mem::replace(&mut self.member_read_pending, false);
        let prev_field = self
            .inferring_js_field
            .replace((class_key.to_string(), field_name.to_string()));
        let mut collected: Vec<Ty> = Vec::new();
        let mut in_ctor = false;
        let mut saw_unsettled = false;
        let mut blocked_by_unsettled_method = false;
        let mut sources: Vec<(bool, &'a Function<'a>, Vec<Ty>, Option<String>)> = Vec::new();
        if let Some(local) = unit.local_node_id(es5.ctor_node)
            && let oxc_ast::AstKind::Function(f) = nodes.kind(local)
        {
            sources.push((true, f, info.ctor.clone().unwrap_or_default(), Some(format!("ctor:{class_key}"))));
        }
        for (mname, fn_node) in &es5.methods {
            if let Some(local) = unit.local_node_id(*fn_node)
                && let oxc_ast::AstKind::Function(f) = nodes.kind(local)
            {
                let (params, key) = info
                    .methods
                    .get(mname)
                    .map(|s| (s.params.clone(), Some(s.ll_name.clone())))
                    .unwrap_or_default();
                sources.push((false, f, params, key));
            }
        }
        for (is_ctor, f, params, key) in sources {
            let Some(body) = &f.body else { continue };
            let rhs_ids = crate::infer::decl::collect_js_field_rhs_ids(body, field_name);
            if rhs_ids.is_empty() {
                continue;
            }
            if is_ctor {
                in_ctor = true;
            }
            if key.as_ref().is_some_and(|k| self.unsettled.contains(k)) {
                saw_unsettled = true;
                blocked_by_unsettled_method = true;
                break;
            }
            self.bind_params(&f.params, &params);
            let prev_async = std::mem::replace(&mut self.in_async, f.r#async);
            self.tc_seq(&body.statements);
            self.in_async = prev_async;
            for id in rhs_ids {
                match self.a.ty.get(&id).cloned() {
                    Some(t) if !matches!(t, Ty::Error | Ty::Void | Ty::Never) => {
                        collected.push(t.widen_lits());
                    }
                    Some(Ty::Error | Ty::Void | Ty::Never) | None => {
                        saw_unsettled = true;
                    }
                    _ => {}
                }
            }
        }
        // Also scan any statically mixed-in members (data field initializers
        // and `this.<field> = ...` writes inside mixin methods/accessors).
        if !blocked_by_unsettled_method
            && let Some(mixins) = self.a.class_mixins.get(class_key).cloned()
        {
            let save_file = self.file;
            for m in mixins {
                self.file = m.file;
                let unit = self.graph.unit(m.file);
                let Some(local) = unit.local_node_id(m.node) else { continue };
                match m.kind {
                    crate::infer::MixinMemberKind::Field if m.name == field_name => {
                        if let oxc_ast::AstKind::ObjectProperty(prop) = unit.semantic.nodes().kind(local) {
                            let t = self.tc_expr(&prop.value, None);
                            if !matches!(t, Ty::Error | Ty::Void | Ty::Never) {
                                in_ctor = true;
                                collected.push(t.widen_lits());
                            }
                        }
                    }
                    crate::infer::MixinMemberKind::Method
                    | crate::infer::MixinMemberKind::Get
                    | crate::infer::MixinMemberKind::Set => {
                        let oxc_ast::AstKind::Function(f) = unit.semantic.nodes().kind(local) else {
                            continue;
                        };
                        let Some(body) = &f.body else { continue };
                        let rhs_ids = crate::infer::decl::collect_js_field_rhs_ids(body, field_name);
                        if rhs_ids.is_empty() {
                            continue;
                        }
                        let params = match m.kind {
                            crate::infer::MixinMemberKind::Method => info.methods.get(&m.name),
                            crate::infer::MixinMemberKind::Get => info.getters.get(&m.name),
                            crate::infer::MixinMemberKind::Set => info.setters.get(&m.name),
                            _ => None,
                        }
                        .map(|s| s.params.clone())
                        .unwrap_or_default();
                        self.bind_params(&f.params, &params);
                        let prev_async = std::mem::replace(&mut self.in_async, f.r#async);
                        self.tc_seq(&body.statements);
                        self.in_async = prev_async;
                        for id in rhs_ids {
                            if let Some(t) = self.a.ty.get(&id).cloned()
                                && !matches!(t, Ty::Error | Ty::Void | Ty::Never)
                            {
                                collected.push(t.widen_lits());
                            }
                        }
                    }
                    _ => {}
                }
            }
            self.file = save_file;
        }
        self.inferring_js_field = prev_field;
        // Only defer when a method/ctor writing `field_name` is itself unsettled
        // or one of `field_name`'s own RHS expressions failed to type; unrelated
        // `this.<other_field> = ...` writes in the same constructor must not
        // form a false cycle across sibling fields.
        self.member_read_pending = prev_pending || saw_unsettled;
        self.runs_elsewhere = prev_elsewhere;
        if blocked_by_unsettled_method || collected.is_empty() {
            return None;
        }
        let mut ty = self.join_types(collected)?;
        if matches!(ty, Ty::Null | Ty::Undef) {
            ty = Ty::Any;
        }
        if (optional || !in_ctor) && !matches!(ty, Ty::Undef | Ty::Any | Ty::Unknown) {
            ty = ty.opt_with(Nullish::UNDEF);
        }
        Some(ty)
    }

    fn infer_es5_js_fields_batch(
        &mut self,
        class_key: &str,
        fields: &[(String, bool)],
    ) -> HashMap<String, (Option<Ty>, bool)> {
        let Some(es5) = self.a.es5_classes.get(class_key).cloned() else {
            return HashMap::default();
        };
        let Some(info) = self.a.classes.get(class_key).cloned() else {
            return HashMap::default();
        };
        let targets: HashSet<&str> = fields.iter().map(|(n, _)| n.as_str()).collect();
        let mut acc: HashMap<String, JsFieldAcc> = fields
            .iter()
            .map(|(n, _)| (n.clone(), JsFieldAcc::default()))
            .collect();
        let unit = self.graph.unit(es5.file);
        let nodes = unit.semantic.nodes();
        let mut sources: Vec<(bool, &'a Function<'a>, Vec<Ty>, Option<String>)> = Vec::new();
        if let Some(local) = unit.local_node_id(es5.ctor_node)
            && let oxc_ast::AstKind::Function(f) = nodes.kind(local)
        {
            sources.push((true, f, info.ctor.clone().unwrap_or_default(), Some(format!("ctor:{class_key}"))));
        }
        for (mname, fn_node) in &es5.methods {
            if let Some(local) = unit.local_node_id(*fn_node)
                && let oxc_ast::AstKind::Function(f) = nodes.kind(local)
            {
                let (params, key) = info
                    .methods
                    .get(mname)
                    .map(|s| (s.params.clone(), Some(s.ll_name.clone())))
                    .unwrap_or_default();
                sources.push((false, f, params, key));
            }
        }
        let prev_elsewhere = std::mem::replace(&mut self.runs_elsewhere, true);
        let prev_pending = std::mem::replace(&mut self.member_read_pending, false);
        let prev_field = self.inferring_js_field.take();
        for (is_ctor, f, params, key) in sources {
            let Some(body) = &f.body else { continue };
            let scan = collect_js_fields_in_body(body, &targets);
            if scan.rhs_by_field.is_empty() {
                continue;
            }
            if key.as_ref().is_some_and(|k| self.unsettled.contains(k)) {
                for fname in scan.rhs_by_field.keys() {
                    if let Some(a) = acc.get_mut(fname) {
                        if is_ctor {
                            a.in_ctor = true;
                        }
                        a.saw_unsettled = true;
                        a.from_unsettled_method = true;
                    }
                }
                continue;
            }
            if scan
                .rhs_by_field
                .keys()
                .all(|fname| acc.get(fname).is_some_and(|a| a.from_unsettled_method))
            {
                continue;
            }
            self.member_read_pending = false;
            self.bind_params(&f.params, &params);
            let prev_async = std::mem::replace(&mut self.in_async, f.r#async);
            self.tc_seq(&body.statements);
            self.in_async = prev_async;
            let body_read_pending = self.member_read_pending;
            for (fname, rhs_ids) in scan.rhs_by_field {
                let Some(a) = acc.get_mut(&fname) else { continue };
                if is_ctor {
                    a.in_ctor = true;
                }
                if body_read_pending {
                    a.method_read_pending = true;
                }
                if scan.reads_self.contains(&fname) {
                    a.reads_self = true;
                }
                if let Some(others) = scan.reads_other_target.get(&fname) {
                    a.reads_other_target.extend(others.iter().cloned());
                }
                for id in rhs_ids {
                    match self.a.ty.get(&id).cloned() {
                        Some(t) if !matches!(t, Ty::Error | Ty::Void | Ty::Never) => {
                            a.collected.push(t.widen_lits());
                        }
                        Some(Ty::Error | Ty::Void | Ty::Never) | None => {
                            a.saw_unsettled = true;
                        }
                        _ => {}
                    }
                }
            }
        }
        self.scan_js_mixins_batch(class_key, &info, &targets, &mut acc);
        self.inferring_js_field = prev_field;
        self.member_read_pending = prev_pending;
        self.runs_elsewhere = prev_elsewhere;
        self.finalize_js_fields_batch(class_key, None, fields, &acc)
    }

    /// Settle member types before layouts and representation inference consume
    /// them. Each successful step replaces an unresolved type, so termination
    /// depends on progress rather than a limit on dependency-chain length.
    pub(super) fn infer_members(&mut self) {
        self.infer_members_of(None);
    }

    /// The same pass over one class just made, a local class or a generic
    /// instance while bodies are being typed. Every other class had the
    /// whole-program pass, and walking every one of them again for each class
    /// a function body declares was most of the time Effect's programs took
    /// to check: minutes, for the same unchanged members.
    fn has_refused(&self, t: &Ty) -> bool {
        if t.refused() {
            return true;
        }
        match t.inner() {
            Ty::Shape(i) | Ty::Iface(i) => self
                .a
                .shapes
                .get(*i as usize)
                .is_some_and(|s| s.fields.iter().any(|f| f.ty.refused())),
            _ => false,
        }
    }

    pub(super) fn infer_members_of_class(&mut self, class: &str) {
        self.infer_members_of(Some(class));
    }

    fn infer_members_of(&mut self, only: Option<&str>) {
        if self.inferring_members { return; }
        self.inferring_members = true;
        let outer_pending = std::mem::take(&mut self.member_read_pending);
        let file = self.file;
        let scope = self.scope;
        let params = std::mem::take(&mut self.type_params);
        let mut seen = HashSet::default();
        let mut seen_mixins = HashSet::default();
        let mut pending = Vec::new();
        let mut aliases: HashMap<String, Vec<(String, String, bool)>> = HashMap::default();
        let mut field_aliases: HashMap<(String, String), Vec<(String, usize)>> = HashMap::default();
        let mut indexed = HashSet::default();
        // Classes with a member that resolved and may resolve differently on
        // a later pass, which keeps the class from counting as settled.
        let mut retry: HashSet<String> = HashSet::default();
        self.remade_classes.clear();
        let mut break_cycle = false;
        loop {
            // Sources and instantiations are registered in one place for
            // ordinary, namespace, local and generic classes. New classes can
            // appear while an initializer is inferred; enqueue each once.
            let classes: Vec<_> = self.a.class_order.iter()
                .filter(|key| !seen.contains(*key) && self.class_sources.contains_key(*key))
                .filter(|key| only.is_none_or(|o| o == key.as_str()))
                .filter(|key| !self.settled_members.get(*key).is_some_and(|set| set.contains(EVERY_MEMBER)))
                .cloned().collect();
            let mut added = false;
            for key in classes {
                seen.insert(key.clone());
                let (file, scope, class) = self.class_sources[&key];
                if !self.evaluated.contains(&file) {
                    continue;
                }
                self.file = file;
                self.scope = scope;
                self.type_params.clear();
                if let Some(args) = self.class_args.get(&key) { self.type_params.push(args.clone()); }
                let mut local_fields: HashSet<String> = HashSet::default();
                let mut local_statics: HashSet<String> = HashSet::default();
                for element in &class.body.body {
                    let (name, body) = match element {
                        ClassElement::MethodDefinition(method)
                            if !method.r#static && !method.value.generator
                                && method.value.return_type.is_none()
                                && matches!(method.kind, MethodDefinitionKind::Get | MethodDefinitionKind::Method) => {
                            let Some(name) = crate::infer::member_name(&self.a, &method.key) else { continue };
                            (name, MemberBody::Method(method))
                        }
                        // A static method or getter is a function under a key
                        // of the class's, with no receiver to read through.
                        ClassElement::MethodDefinition(method)
                            if method.r#static && !method.value.generator
                                && method.value.return_type.is_none()
                                && matches!(method.kind, MethodDefinitionKind::Get | MethodDefinitionKind::Method) => {
                            let Some(name) = crate::infer::member_name(&self.a, &method.key) else { continue };
                            let info = &self.a.classes[&key];
                            let table = if method.kind == MethodDefinitionKind::Get { &info.static_getters } else { &info.static_methods };
                            let Some(fkey) = table.get(&name).cloned() else { continue };
                            (name, MemberBody::Static(method, fkey))
                        }
                        ClassElement::PropertyDefinition(field) if field.type_annotation.is_none() => {
                            let Some(init) = &field.value else { continue };
                            let generic = match init {
                                Expression::ArrowFunctionExpression(a) => a.type_parameters.is_some(),
                                Expression::FunctionExpression(f) => f.type_parameters.is_some(),
                                _ => false,
                            };
                            if generic { continue; }
                            let Some(name) = self.key_name(&field.key) else { continue };
                            if field.r#static {
                                (name, MemberBody::StaticField(init))
                            } else {
                                (name, MemberBody::Field(init))
                            }
                        }
                        _ => continue,
                    };
                    // Settled by an earlier pass. A method with no return
                    // settles as `void`, which reads exactly like one not yet
                    // inferred, so without this every such method was typed
                    // again on every pass, and a pass runs for every class a
                    // function body declares: Effect's programs spent minutes
                    // and gigabytes typing the same bodies over.
                    if self.settled_members.get(&key).is_some_and(|set| !set.is_empty() && set.contains(&member_key(&self.a, &key, &name, &body))) {
                        continue;
                    }
                    if let MemberBody::Method(method) = body {
                        let info = &self.a.classes[&key];
                        let table = if method.kind == MethodDefinitionKind::Get { &info.getters } else { &info.methods };
                        if let Some(sig) = table.get(&name)
                            && matches!(sig.ret, Ty::Void | Ty::Error)
                        {
                            self.pending_member_returns.insert(sig.ll_name.clone());
                        }
                    }
                    if let MemberBody::Static(_, fkey) = &body
                        && let Some(sig) = self.a.fns.get(fkey)
                        && matches!(sig.ret, Ty::Void | Ty::Error)
                    {
                        self.pending_member_returns.insert(sig.ll_name.clone());
                    }
                    match body {
                        MemberBody::Field(_) => {
                            local_fields.insert(name.clone());
                        }
                        MemberBody::StaticField(_) => {
                            local_statics.insert(name.clone());
                        }
                        _ => {}
                    }
                    pending.push(PendingMember { file, scope, class: key.clone(), name, body });
                    added = true;
                }
                // For untyped JS classes (`.js`/`.mjs`/`.cjs`), enqueue any
                // unresolved (`Ty::Error`) instance or static fields discovered
                // from `.d.ts` `private` declarations, `this.<prop> = ...`
                // writes, or top-level `<Class>.<prop> = ...` assignments.
                if self.graph.unit(file).program.source_type.is_javascript()
                    && let Some(info) = self.a.classes.get(&key).cloned()
                {
                    for field in &info.fields {
                        if !matches!(field.ty, Ty::Error) {
                            continue;
                        }
                        if info.field_origins.get(&field.name).is_some_and(|o| o != &key) {
                            continue;
                        }
                        let body = MemberBody::JsField(class, field.optional);
                        if self.settled_members.get(&key).is_some_and(|set| {
                            !set.is_empty()
                                && set.contains(&member_key(&self.a, &key, &field.name, &body))
                        }) {
                            continue;
                        }
                        if !local_fields.insert(field.name.clone()) {
                            continue;
                        }
                        pending.push(PendingMember {
                            file,
                            scope,
                            class: key.clone(),
                            name: field.name.clone(),
                            body,
                        });
                        added = true;
                    }
                    let prog = &self.graph.unit(file).program;
                    if let Some(local) = crate::infer::decl::js_class_local_name(prog, class) {
                        let writes = crate::infer::decl::collect_js_static_writes(prog, local);
                        for field in &info.statics {
                            if !matches!(field.ty, Ty::Error) {
                                continue;
                            }
                            let Some((_, init)) = writes.iter().find(|(n, _)| n == &field.name) else {
                                continue;
                            };
                            let body = MemberBody::StaticField(init);
                            if self.settled_members.get(&key).is_some_and(|set| {
                                !set.is_empty()
                                    && set.contains(&member_key(&self.a, &key, &field.name, &body))
                            }) {
                                continue;
                            }
                            if !local_statics.insert(field.name.clone()) {
                                continue;
                            }
                            pending.push(PendingMember {
                                file,
                                scope,
                                class: key.clone(),
                                name: field.name.clone(),
                                body,
                            });
                            added = true;
                        }
                    }
                }
            }
            // Enqueue ES5 prototype classes (`function F(...) {}` + `F.prototype.m = fn`)
            // for method return inference, `this.<field>` inference, and static field inference.
            let es5_keys: Vec<_> = self
                .a
                .class_order
                .iter()
                .filter(|key| !seen.contains(*key) && self.a.es5_classes.contains_key(*key))
                .filter(|key| only.is_none_or(|o| o == key.as_str()))
                .filter(|key| !self.settled_members.get(*key).is_some_and(|set| set.contains(EVERY_MEMBER)))
                .cloned()
                .collect();
            for key in es5_keys {
                seen.insert(key.clone());
                let es5 = self.a.es5_classes[&key].clone();
                let file = es5.file;
                if !self.evaluated.contains(&file) {
                    continue;
                }
                self.file = file;
                self.scope = 0;
                self.type_params.clear();
                let unit = self.graph.unit(file);
                let nodes = unit.semantic.nodes();
                let Some(info) = self.a.classes.get(&key).cloned() else { continue };
                for (mname, fn_node) in &es5.methods {
                    let Some(local) = unit.local_node_id(*fn_node) else { continue };
                    let oxc_ast::AstKind::Function(f) = nodes.kind(local) else { continue };
                    if f.return_type.is_some() || f.generator {
                        continue;
                    }
                    let body = MemberBody::Es5Method(f, false);
                    if self.settled_members.get(&key).is_some_and(|set| {
                        !set.is_empty() && set.contains(&member_key(&self.a, &key, mname, &body))
                    }) {
                        continue;
                    }
                    if let Some(sig) = info.methods.get(mname)
                        && matches!(sig.ret, Ty::Void | Ty::Error)
                    {
                        self.pending_member_returns.insert(sig.ll_name.clone());
                    }
                    pending.push(PendingMember {
                        file,
                        scope: 0,
                        class: key.clone(),
                        name: mname.clone(),
                        body,
                    });
                    added = true;
                }
                for field in &info.fields {
                    if !matches!(field.ty, Ty::Error) {
                        continue;
                    }
                    if info.field_origins.get(&field.name).is_some_and(|o| o != &key) {
                        continue;
                    }
                    let body = MemberBody::Es5JsField(field.optional);
                    if self.settled_members.get(&key).is_some_and(|set| {
                        !set.is_empty() && set.contains(&member_key(&self.a, &key, &field.name, &body))
                    }) {
                        continue;
                    }
                    pending.push(PendingMember {
                        file,
                        scope: 0,
                        class: key.clone(),
                        name: field.name.clone(),
                        body,
                    });
                    added = true;
                }
                let writes = crate::infer::decl::collect_js_static_writes(unit.program, &es5.local);
                for field in &info.statics {
                    if !matches!(field.ty, Ty::Error) {
                        continue;
                    }
                    let Some((_, init)) = writes.iter().find(|(n, _)| n == &field.name) else {
                        continue;
                    };
                    let body = MemberBody::StaticField(init);
                    if self.settled_members.get(&key).is_some_and(|set| {
                        !set.is_empty() && set.contains(&member_key(&self.a, &key, &field.name, &body))
                    }) {
                        continue;
                    }
                    pending.push(PendingMember {
                        file,
                        scope: 0,
                        class: key.clone(),
                        name: field.name.clone(),
                        body,
                    });
                    added = true;
                }
            }
            // Enqueue statically mixed-in methods and getters for return inference.
            let mixin_keys: Vec<String> = self
                .a
                .class_mixins
                .keys()
                .filter(|key| !seen_mixins.contains(*key))
                .filter(|key| only.is_none_or(|o| o == key.as_str()))
                .filter(|key| !self.settled_members.get(*key).is_some_and(|set| set.contains(EVERY_MEMBER)))
                .cloned()
                .collect();
            let mut pending_names: HashSet<(String, String)> = if mixin_keys.is_empty() {
                HashSet::default()
            } else {
                pending.iter().map(|p| (p.class.clone(), p.name.clone())).collect()
            };
            for key in mixin_keys {
                seen_mixins.insert(key.clone());
                if self.class_sources.get(&key).is_some_and(|(file, _, _)| !self.evaluated.contains(file))
                    || self.a.es5_classes.get(&key).is_some_and(|es5| !self.evaluated.contains(&es5.file))
                {
                    continue;
                }
                let Some(info) = self.a.classes.get(&key).cloned() else { continue };
                let mixins = self.a.class_mixins[&key].clone();
                for m in mixins {
                    if !self.evaluated.contains(&m.file) {
                        continue;
                    }
                    let is_get = match m.kind {
                        crate::infer::MixinMemberKind::Method => false,
                        crate::infer::MixinMemberKind::Get => true,
                        _ => continue,
                    };
                    let unit = self.graph.unit(m.file);
                    let Some(local) = unit.local_node_id(m.node) else { continue };
                    let oxc_ast::AstKind::Function(f) = unit.semantic.nodes().kind(local) else {
                        continue;
                    };
                    if f.return_type.is_some() || f.generator {
                        continue;
                    }
                    let table = if is_get { &info.getters } else { &info.methods };
                    let Some(sig) = table.get(&m.name) else { continue };
                    if !matches!(sig.ret, Ty::Void | Ty::Error) {
                        continue;
                    }
                    let body = MemberBody::Es5Method(f, is_get);
                    let mkey = member_key(&self.a, &key, &m.name, &body);
                    if self.settled_members.get(&key).is_some_and(|set| !set.is_empty() && set.contains(&mkey)) {
                        continue;
                    }
                    if !pending_names.insert((key.clone(), m.name.clone())) {
                        continue;
                    }
                    self.pending_member_returns.insert(sig.ll_name.clone());
                    pending.push(PendingMember {
                        file: m.file,
                        scope: 0,
                        class: key.clone(),
                        name: m.name.clone(),
                        body,
                    });
                    added = true;
                }
            }
            // Each flattened view names its implementation, including newly
            // registered generic instances.
            let mut index_class = |class: &String, info: &ClassInfo| {
                if !indexed.insert(class.clone()) { return; }
                for (index, field) in info.fields.iter().enumerate() {
                    if matches!(field.ty, Ty::Error) {
                        let owner = info.field_origins.get(&field.name).unwrap_or(class);
                        field_aliases.entry((owner.clone(), field.name.clone())).or_default()
                            .push((class.clone(), index));
                    }
                }
                for (is_get, table) in [(false, &info.methods), (true, &info.getters)] {
                    for (name, sig) in table {
                        if matches!(sig.ret, Ty::Void | Ty::Error) {
                            aliases.entry(sig.ll_name.clone()).or_default()
                                .push((class.clone(), name.clone(), is_get));
                        }
                    }
                }
            };
            if let Some(only_cls) = only {
                if let Some((class, info)) = self.a.classes.get_key_value(only_cls) {
                    index_class(class, info);
                }
            } else {
                for (class, info) in &self.a.classes {
                    index_class(class, info);
                }
            }
            let mut js_field_batches: HashMap<String, Vec<(String, bool)>> = HashMap::default();
            let mut es5_js_field_batches: HashMap<String, Vec<(String, bool)>> = HashMap::default();
            for member in &pending {
                match member.body {
                    MemberBody::JsField(_, optional) => {
                        js_field_batches
                            .entry(member.class.clone())
                            .or_default()
                            .push((member.name.clone(), optional));
                    }
                    MemberBody::Es5JsField(optional) => {
                        es5_js_field_batches
                            .entry(member.class.clone())
                            .or_default()
                            .push((member.name.clone(), optional));
                    }
                    _ => {}
                }
            }
            let mut js_batch_results: HashMap<String, HashMap<String, (Option<Ty>, bool)>> =
                HashMap::default();
            let mut es5_batch_results: HashMap<String, HashMap<String, (Option<Ty>, bool)>> =
                HashMap::default();
            let mut changed = false;
            pending.retain(|member| {
                self.file = member.file;
                self.scope = member.scope;
                self.type_params.clear();
                if let Some(args) = self.class_args.get(&member.class) { self.type_params.push(args.clone()); }
                // Not there yet is not settled: a later pass tries it again.
                let Some(info) = self.a.classes.get(&member.class) else {
                    retry.insert(member.class.clone());
                    return false;
                };
                let signature = match member.body {
                    MemberBody::Method(method) => {
                        let table = if method.kind == MethodDefinitionKind::Get { &info.getters } else { &info.methods };
                        let Some(sig) = table.get(&member.name) else { retry.insert(member.class.clone()); return false };
                        if !matches!(sig.ret, Ty::Void | Ty::Error) { return false; }
                        Some(sig.clone())
                    }
                    MemberBody::Es5Method(_, is_get) => {
                        let table = if is_get { &info.getters } else { &info.methods };
                        let Some(sig) = table.get(&member.name) else { retry.insert(member.class.clone()); return false };
                        if !matches!(sig.ret, Ty::Void | Ty::Error) { return false; }
                        Some(sig.clone())
                    }
                    MemberBody::Field(_) | MemberBody::JsField(..) | MemberBody::Es5JsField(_) => {
                        let Some((_, field)) = info.field(&member.name) else { retry.insert(member.class.clone()); return false };
                        if !matches!(field.ty, Ty::Error) { return false; }
                        None
                    }
                    MemberBody::Static(_, ref fkey) => {
                        let Some(sig) = self.a.fns.get(fkey) else { retry.insert(member.class.clone()); return false };
                        if !matches!(sig.ret, Ty::Void | Ty::Error) { return false; }
                        Some(sig.clone())
                    }
                    MemberBody::StaticField(_) => {
                        let Some(field) = info.r#static(&member.name) else { retry.insert(member.class.clone()); return false };
                        if !matches!(field.ty, Ty::Error) { return false; }
                        None
                    }
                };
                let receiver = match member.body {
                    MemberBody::Static(..) => {
                        signature.as_ref().is_some_and(|sig| sig.receiver.is_some())
                    }
                    _ => true,
                };
                let this = match member.body {
                    MemberBody::Static(..) | MemberBody::StaticField(_) => self.class_this(&member.class),
                    _ => Ty::Class(member.class.clone()),
                };
                if signature.as_ref().is_some_and(|sig| self.unsettled.contains(&sig.ll_name)) {
                    return true;
                }
                let quiet = std::mem::replace(&mut self.quiet, true);
                self.member_read_pending = false;
                if receiver { self.this_sym.push(this); }
                let found = match member.body {
                    MemberBody::Method(method) | MemberBody::Static(method, _) => {
                        let sig = signature.as_ref().expect("method signature");
                        self.bind_params(&method.value.params, &sig.params);
                        let prev_async = std::mem::replace(&mut self.in_async, sig.is_async);
                        let outer = self.inferring_member.replace(sig.ll_name.clone());
                        let found = method.value.body.as_ref()
                            .and_then(|body| self.body_return_ty(method.value.node_id(), &body.statements, None));
                        self.inferring_member = outer;
                        self.in_async = prev_async;
                        found
                    }
                    MemberBody::Es5Method(func, _) => {
                        let sig = signature.as_ref().expect("es5 method signature");
                        self.bind_params(&func.params, &sig.params);
                        let prev_async = std::mem::replace(&mut self.in_async, sig.is_async);
                        let outer = self.inferring_member.replace(sig.ll_name.clone());
                        let found = func.body.as_ref()
                            .and_then(|body| self.body_return_ty(func.node_id(), &body.statements, None));
                        self.inferring_member = outer;
                        self.in_async = prev_async;
                        found
                    }
                    MemberBody::Field(init) => Some(self.in_body_elsewhere(init, None)),
                    MemberBody::JsField(class, optional) => {
                        if !js_batch_results.contains_key(&member.class)
                            && let Some(batch) = js_field_batches.remove(&member.class)
                        {
                            let active: Vec<(String, bool)> = self
                                .a
                                .classes
                                .get(&member.class)
                                .map(|ci| {
                                    batch
                                        .into_iter()
                                        .filter(|(n, _)| {
                                            ci.field(n)
                                                .is_some_and(|(_, f)| matches!(f.ty, Ty::Error))
                                        })
                                        .collect()
                                })
                                .unwrap_or_default();
                            if active.len() > 1 {
                                let res = self.infer_js_fields_batch(&member.class, class, &active);
                                js_batch_results.insert(member.class.clone(), res);
                            }
                        }
                        if let Some(res) = js_batch_results.get_mut(&member.class)
                            && let Some((found, saw_unsettled)) = res.remove(&member.name)
                        {
                            self.member_read_pending = saw_unsettled;
                            found
                        } else {
                            self.infer_js_field_ty(&member.class, class, &member.name, optional)
                        }
                    }
                    MemberBody::Es5JsField(optional) => {
                        if !es5_batch_results.contains_key(&member.class)
                            && let Some(batch) = es5_js_field_batches.remove(&member.class)
                        {
                            let active: Vec<(String, bool)> = self
                                .a
                                .classes
                                .get(&member.class)
                                .map(|ci| {
                                    batch
                                        .into_iter()
                                        .filter(|(n, _)| {
                                            ci.field(n)
                                                .is_some_and(|(_, f)| matches!(f.ty, Ty::Error))
                                        })
                                        .collect()
                                })
                                .unwrap_or_default();
                            if active.len() > 1 {
                                let res = self.infer_es5_js_fields_batch(&member.class, &active);
                                es5_batch_results.insert(member.class.clone(), res);
                            }
                        }
                        if let Some(res) = es5_batch_results.get_mut(&member.class)
                            && let Some((found, saw_unsettled)) = res.remove(&member.name)
                        {
                            self.member_read_pending = saw_unsettled;
                            found
                        } else {
                            self.infer_es5_js_field_ty(&member.class, &member.name, optional)
                        }
                    }
                    MemberBody::StaticField(init) => {
                        let t = self.tc_expr(init, None);
                        if t == Ty::Regex {
                            self.a.ty.insert(init.node_id(), Ty::RegExp);
                            Some(Ty::RegExp)
                        } else {
                            Some(t)
                        }
                    }
                };
                if receiver { self.this_sym.pop(); }
                self.quiet = quiet;
                let read_pending = std::mem::take(&mut self.member_read_pending);
                if read_pending {
                    let is_js_field = matches!(member.body, MemberBody::JsField(..) | MemberBody::Es5JsField(..));
                    let defer_for_params = is_js_field && (self.probing || !self.unsettled.is_empty());
                    let concrete = break_cycle
                        && !defer_for_params
                        && found.as_ref().is_some_and(|ty| {
                            !matches!(ty, Ty::Error | Ty::Never | Ty::Void)
                                && *ty != PENDING
                                && (!is_js_field || !self.has_refused(ty))
                        });
                    if !concrete {
                        return true;
                    }
                }
                let Some(ty) = found else {
                    if let Some(sig) = &signature {
                        changed |= self.pending_member_returns.remove(&sig.ll_name);
                    }
                    // Only where nothing could change it: a body that returns
                    // no value. A join that came back empty is tried again.
                    let no_value_return = match &member.body {
                        MemberBody::Method(method) | MemberBody::Static(method, _) => !returns_a_value(method),
                        MemberBody::Es5Method(func, _) => !fn_returns_a_value(func),
                        _ => false,
                    };
                    if no_value_return {
                        self.settled_members.entry(member.class.clone()).or_default().insert(member_key(&self.a, &member.class, &member.name, &member.body));
                    } else {
                        retry.insert(member.class.clone());
                    }
                    return false;
                };
                let is_js_field = matches!(member.body, MemberBody::JsField(..) | MemberBody::Es5JsField(..));
                if matches!(ty, Ty::Error | Ty::Never)
                    || ty == PENDING
                    || (is_js_field && self.has_refused(&ty))
                {
                    return true;
                }
                let settled_void = ty == Ty::Void;
                if let MemberBody::StaticField(_) = &member.body {
                    if let Some(field) = self
                        .a
                        .classes
                        .get_mut(&member.class)
                        .and_then(|info| info.statics.iter_mut().find(|f| f.name == member.name))
                    {
                        field.ty = ty;
                    }
                } else if let MemberBody::Static(_, fkey) = &member.body {
                    if let Some(sig) = self.a.fns.get_mut(fkey) {
                        self.pending_member_returns.remove(&sig.ll_name);
                        sig.ret = ty;
                    }
                } else if let Some(sig) = signature {
                    self.pending_member_returns.remove(&sig.ll_name);
                    if let Some(views) = aliases.get(&sig.ll_name) {
                        for (class, name, is_get) in views {
                            let Some(info) = self.a.classes.get_mut(class) else { continue };
                            let table = if *is_get { &mut info.getters } else { &mut info.methods };
                            if let Some(view) = table.get_mut(name) {
                                view.ret = ty.clone();
                            }
                        }
                    }
                } else if let Some(views) = field_aliases.get(&(member.class.clone(), member.name.clone())) {
                    for (class, index) in views {
                        if let Some(field) = self.a.classes.get_mut(class).and_then(|info| info.fields.get_mut(*index)) {
                            field.ty = ty.clone();
                        }
                    }
                }
                // A `void` read off returns may be a callee not yet inferred,
                // `return f()`, and is read again; anything else is final.
                if settled_void {
                    retry.insert(member.class.clone());
                } else {
                    self.settled_members.entry(member.class.clone()).or_default().insert(member_key(&self.a, &member.class, &member.name, &member.body));
                }
                changed = true;
                false
            });
            if changed || added {
                break_cycle = false;
            } else if !break_cycle && !pending.is_empty() {
                break_cycle = true;
            } else {
                break;
            }
        }
        // A class nothing of which is left to infer is passed over whole from
        // now on, until it is made again from blank.
        for member in &pending {
            retry.insert(member.class.clone());
        }
        for key in seen {
            if !retry.contains(&key) && !self.remade_classes.contains(&key) {
                self.settled_members.entry(key).or_default().insert(EVERY_MEMBER.to_string());
            }
        }
        // When member inference finishes outside `probing`, any JS static field
        // written only inside static getters/methods (never at top level, e.g.
        // `Ticker._shared`) falls back from `Ty::Error` to `Ty::Any`.
        if !self.probing {
            if let Some(only_cls) = only {
                if let Some(&(f, _, _)) = self.class_sources.get(only_cls)
                    && self.graph.unit(f).program.source_type.is_javascript()
                    && let Some(ci) = self.a.classes.get_mut(only_cls)
                {
                    for sf in &mut ci.statics {
                        if sf.ty == Ty::Error {
                            sf.ty = Ty::Any;
                        }
                    }
                }
            } else {
                for key in self.a.class_order.clone() {
                    if let Some(&(f, _, _)) = self.class_sources.get(&key)
                        && self.graph.unit(f).program.source_type.is_javascript()
                        && let Some(ci) = self.a.classes.get_mut(&key)
                    {
                        for sf in &mut ci.statics {
                            if sf.ty == Ty::Error {
                                sf.ty = Ty::Any;
                            }
                        }
                    }
                }
            }
        }
        self.type_params = params;
        self.scope = scope;
        self.file = file;
        self.inferring_members = false;
        self.infer_member_yields(only);
        self.pending_member_returns.clear();
        self.member_read_pending = outer_pending;
    }

    /// What a parameter is, where it did not say, from the calls that reach it.
    ///
    /// The dual of `infer_returns` above, and it exists for somebody else's
    /// package rather than for anything written here. `tsc` erases every
    /// annotation into the `.js` and re-declares only the exports into the
    /// `.d.ts`, so a published `dist` describes about a quarter of its
    /// functions and the rest are described nowhere but at the calls that hand
    /// them arguments. This being a whole-program compiler, every one of those
    /// is in hand by construction, which is the assumption an ordinary
    /// TypeScript checker cannot make.
    ///
    /// Types travel forward from a boundary that is already known rather than
    /// out of a constraint system: the declaration pins the exported
    /// signatures, and each round settles the helpers reached from whatever
    /// settled last. A call written inside a function whose own parameters are
    /// still unknown says nothing yet, so the round that settles that function
    /// is the round that hears it. That is also why this terminates: a round
    /// either settles a function or the walk stops, and the set of unsettled
    /// functions only ever shrinks.
    ///
    /// Where it cannot settle, for any reason at all, the parameter keeps the
    /// diagnostic it has today. That is what makes the whole thing additive:
    /// nothing here can touch a type that was written down, and a parameter
    /// with no annotation is an error before this runs, so no program that
    /// compiles today reaches any of it.
    pub(super) fn infer_params(&mut self) -> bool {
        if self.pending.is_empty() && self.empty_files.is_empty() {
            return false;
        }
        let quiet = std::mem::replace(&mut self.quiet, true);
        let file = self.file;
        self.probing = true;
        self.rebuild_pending_index();
        self.sync_abstract_generic_polymorphic();
        let mut settled_any = false;
        // Bounded rather than run out, which is what `perry` does to a
        // dynamic-import fold: a chain of helpers deeper than this is refused
        // by name instead of searched for, and the refusal costs nothing
        // because it is the diagnostic that was going to be printed anyway.
        for round in 0..PARAM_DEPTH {
            let pending_empty = self.pending.is_empty();
            // What settled last round can now say what it returns, and that is
            // the type of an argument at this round's call sites. Parameters
            // and returns are mutually recursive, so they settle in one walk
            // rather than in two loops. Infer free-function returns before
            // class members so `this._field = helper()` sees `helper`'s return.
            let return_files = if pending_empty && round > 0 {
                self.empty_files.clone()
            } else {
                self.code.clone()
            };
            for f in return_files {
                self.file = f;
                let body = &self.graph.unit(f).program.body;
                self.infer_returns(body);
            }
            if round > 0 {
                self.infer_members();
            }
            self.empty_unsettled = false;
            if pending_empty {
                // Only empty containers remain: walk ONLY the files that carry
                // unhinted empty containers. On round 0 keep `self.container`
                // directly; if at most one container settled and none failed,
                // no second pass can refine it further. Otherwise iterate over
                // `empty_files` until `self.container` reaches a fixed point.
                let was = if round == 0 {
                    HashMap::default()
                } else {
                    std::mem::take(&mut self.container)
                };
                for f in self.empty_files.clone() {
                    self.file = f;
                    let p = self.graph.unit(f).program;
                    self.typecheck(p);
                }
                if round == 0 {
                    if self.container.is_empty()
                        || (self.container.len() == 1 && !self.empty_unsettled)
                    {
                        break;
                    }
                } else if self.container == was {
                    break;
                }
            } else {
                // Each round starts from nothing rather than adding to the last,
                // because the last was made with less: a call site read before the
                // function it calls had a return type answers `never`, and keeping
                // that beside a later round's real answer would read as two call
                // sites disagreeing. Every settled body is walked every round, so
                // nothing is lost by forgetting.
                for p in &mut self.pending {
                    for s in &mut p.slots {
                        s.seen = None;
                        s.clash = None;
                        s.unresolved = false;
                    }
                }
                // A container settles from the names around its writes, and those
                // are worth what the last round made of them, so this starts over
                // too and the two drive one loop. A round that moves neither has
                // nothing left to read.
                let was = std::mem::take(&mut self.container);
                for f in self.code.clone() {
                    self.file = f;
                    let p = self.graph.unit(f).program;
                    self.typecheck(p);
                }
                let settled = self.settle();
                settled_any |= settled;
                if (!settled && self.container == was)
                    || (self.pending.is_empty() && self.empty_files.is_empty())
                {
                    break;
                }
            }
        }
        self.probing = false;
        self.quiet = quiet;
        self.pending_index.clear();
        let mut js_settled_any = false;
        type MethodSetterMap = HashMap<String, Vec<(String, String, bool)>>;
        let mut method_setter_owners: Option<MethodSetterMap> = None;
        for p in std::mem::take(&mut self.pending) {
            // A file reached only for its types is never evaluated or walked
            // by `infer_params`, so its unannotated internal helpers have no
            // live call sites and must not block the program.
            if !self.code.contains(&p.file) {
                continue;
            }
            // In untyped JavaScript files (`.js`/`.mjs`/`.cjs`), parameters
            // cannot carry TypeScript annotations; fall back to `any` when no
            // call site reached a parameter or heterogeneous call sites clashed
            // (matching `tsc --allowJs`).
            if self.graph.unit(p.file).program.source_type.is_javascript() {
                js_settled_any = true;
                match &p.kind {
                    PendingKind::Fn => {
                        if let Some(sig) = self.a.fns.get_mut(&p.key) {
                            for s in &p.slots {
                                let t = if s.clash.is_some() || s.unresolved { Ty::Any } else { s.seen.clone().unwrap_or(Ty::Any) };
                                let settled = if s.rest { Ty::Array(Arc::new(t)) } else { t };
                                if let Some(slot) = sig.params.get_mut(s.at) {
                                    *slot = settled;
                                }
                            }
                        }
                    }
                    PendingKind::Method => {
                        let owners = method_setter_owners.get_or_insert_with(|| {
                            let mut map: HashMap<String, Vec<(String, String, bool)>> =
                                HashMap::default();
                            for (cname, info) in &self.a.classes {
                                for (mname, sig) in &info.methods {
                                    if self.unsettled.contains(&sig.ll_name) {
                                        map.entry(sig.ll_name.clone())
                                            .or_default()
                                            .push((cname.clone(), mname.clone(), false));
                                    }
                                }
                                for (mname, sig) in &info.setters {
                                    if self.unsettled.contains(&sig.ll_name) {
                                        map.entry(sig.ll_name.clone())
                                            .or_default()
                                            .push((cname.clone(), mname.clone(), true));
                                    }
                                }
                            }
                            map
                        });
                        if let Some(entries) = owners.remove(&p.key) {
                            let mut touched: Vec<String> = Vec::with_capacity(entries.len());
                            for (cname, mname, is_setter) in entries {
                                if let Some(info) = self.a.classes.get_mut(&cname) {
                                    let table = if is_setter { &mut info.setters } else { &mut info.methods };
                                    if let Some(sig) = table.get_mut(&mname)
                                        && sig.ll_name == p.key
                                    {
                                        for s in &p.slots {
                                            let t = if s.clash.is_some() || s.unresolved { Ty::Any } else { s.seen.clone().unwrap_or(Ty::Any) };
                                            let settled = if s.rest { Ty::Array(Arc::new(t)) } else { t };
                                            if let Some(slot) = sig.params.get_mut(s.at) {
                                                *slot = settled;
                                            }
                                        }
                                        touched.push(cname);
                                    }
                                }
                            }
                            for cname in touched {
                                self.forget_members(&cname);
                            }
                        }
                    }
                    PendingKind::Ctor(cname) => {
                        if let Some(info) = self.a.classes.get_mut(cname)
                            && let Some(params) = &mut info.ctor
                        {
                            for s in &p.slots {
                                let t = if s.clash.is_some() || s.unresolved { Ty::Any } else { s.seen.clone().unwrap_or(Ty::Any) };
                                let settled = if s.rest { Ty::Array(Arc::new(t)) } else { t };
                                if let Some(slot) = params.get_mut(s.at) {
                                    *slot = settled;
                                }
                            }
                        }
                        self.forget_members(cname);
                    }
                }
                self.unsettled.remove(&p.key);
                continue;
            }
            self.file = p.file;
            for s in &p.slots {
                match (&s.clash, &s.seen) {
                    (Some((a, b)), _) => {
                        let (a, b) = (self.a.show(a).to_string(), self.a.show(b).to_string());
                        self.err(
                            s.span,
                            format!(
                                "parameter needs a type annotation: its call sites pass `{a}` and `{b}`"
                            ),
                        );
                    }
                    (None, None) => self.err(s.span, "parameter needs a type annotation"),
                    (None, Some(_)) => {}
                }
            }
        }
        if js_settled_any {
            self.infer_members();
            for f in self.code.clone() {
                self.file = f;
                let body = &self.graph.unit(f).program.body;
                self.infer_returns(body);
            }
        }
        self.file = file;
        settled_any || js_settled_any || !self.container.is_empty()
    }

    /// Writes back every function whose parameters now all have one answer,
    /// and says whether any did. Walks `pending` in declaration order, so what
    /// it settles does not depend on how a hash map happens to iterate.
    fn settle(&mut self) -> bool {
        let mut moved = false;
        let mut waiting = Vec::new();
        let mut method_owners: Option<HashMap<String, Vec<(String, String)>>> = None;
        for p in std::mem::take(&mut self.pending) {
            let done = p.slots.iter().all(|s| s.seen.is_some() && s.clash.is_none() && !s.unresolved);
            if !done {
                waiting.push(p);
                continue;
            }
            let is_js = self.graph.unit(p.file).program.source_type.is_javascript();
            match &p.kind {
                PendingKind::Fn => {
                    if let Some(sig) = self.a.fns.get_mut(&p.key) {
                        for s in &p.slots {
                            let Some(mut t) = s.seen.clone() else { continue };
                            if is_js && t == Ty::Null {
                                t = Ty::Any;
                            }
                            let settled = if s.rest { Ty::Array(Arc::new(t)) } else { t };
                            sig.params[s.at] = match sig.params[s.at].nullish() {
                                Some(n) => settled.opt_with(n),
                                None => settled,
                            };
                        }
                    }
                }
                PendingKind::Method => {
                    let owners = method_owners.get_or_insert_with(|| {
                        let mut map: HashMap<String, Vec<(String, String)>> = HashMap::default();
                        for (cname, info) in &self.a.classes {
                            for (mname, sig) in &info.methods {
                                if self.unsettled.contains(&sig.ll_name) {
                                    map.entry(sig.ll_name.clone())
                                        .or_default()
                                        .push((cname.clone(), mname.clone()));
                                }
                            }
                        }
                        map
                    });
                    if let Some(entries) = owners.remove(&p.key) {
                        let mut touched: Vec<String> = Vec::with_capacity(entries.len());
                        for (cname, mname) in entries {
                            if let Some(info) = self.a.classes.get_mut(&cname)
                                && let Some(sig) = info.methods.get_mut(&mname)
                                && sig.ll_name == p.key
                            {
                                for s in &p.slots {
                                    let Some(mut t) = s.seen.clone() else { continue };
                                    if is_js && t == Ty::Null {
                                        t = Ty::Any;
                                    }
                                    let settled = if s.rest { Ty::Array(Arc::new(t)) } else { t };
                                    sig.params[s.at] = match sig.params[s.at].nullish() {
                                        Some(n) => settled.opt_with(n),
                                        None => settled,
                                    };
                                }
                                touched.push(cname);
                            }
                        }
                        for cname in touched {
                            self.forget_members(&cname);
                        }
                    }
                }
                PendingKind::Ctor(cname) => {
                    if let Some(info) = self.a.classes.get_mut(cname)
                        && let Some(params) = &mut info.ctor
                    {
                        for s in &p.slots {
                            let Some(mut t) = s.seen.clone() else { continue };
                            if is_js && t == Ty::Null {
                                t = Ty::Any;
                            }
                            let settled = if s.rest { Ty::Array(Arc::new(t)) } else { t };
                            if let Some(slot) = params.get_mut(s.at) {
                                *slot = match slot.nullish() {
                                    Some(n) => settled.opt_with(n),
                                    None => settled,
                                };
                            }
                        }
                    }
                    self.forget_members(cname);
                }
            }
            self.unsettled.remove(&p.key);
            moved = true;
        }
        self.pending = waiting;
        self.rebuild_pending_index();
        moved
    }

    fn rebuild_pending_index(&mut self) {
        self.pending_index.clear();
        self.pending_index.reserve(self.pending.len());
        for (i, p) in self.pending.iter().enumerate() {
            self.pending_index.insert(p.key.clone(), i);
        }
    }

    fn pending_pos(&mut self, key: &str) -> Option<usize> {
        if !self.unsettled.contains(key) {
            return None;
        }
        if self.pending_index.len() != self.pending.len() {
            self.rebuild_pending_index();
        }
        if let Some(&idx) = self.pending_index.get(key)
            && self.pending.get(idx).is_some_and(|p| p.key == key)
        {
            return Some(idx);
        }
        self.rebuild_pending_index();
        self.pending_index.get(key).copied()
    }

    /// Files a function's parameters as waiting on their call sites.
    pub(super) fn defer_params(&mut self, key: String, missing: Vec<(usize, Span, bool)>) {
        self.defer_pending(key, PendingKind::Fn, missing);
    }

    /// Files an instance method's parameters (keyed by `ll_name`) as waiting on call sites.
    pub(super) fn defer_method_params(&mut self, ll_name: String, missing: Vec<(usize, Span, bool)>) {
        self.defer_pending(ll_name, PendingKind::Method, missing);
    }

    /// Files a class constructor's parameters as waiting on `new` / `super` call sites.
    pub(super) fn defer_ctor_params(&mut self, cname: String, missing: Vec<(usize, Span, bool)>) {
        let key = format!("ctor:{cname}");
        self.defer_pending(key, PendingKind::Ctor(cname), missing);
    }

    fn defer_pending(&mut self, key: String, kind: PendingKind, missing: Vec<(usize, Span, bool)>) {
        if self.unsettled.contains(&key) {
            return;
        }
        let slots = missing
            .into_iter()
            .map(|(at, span, rest)| Slot { at, span, rest, seen: None, clash: None, unresolved: false })
            .collect();
        let idx = self.pending.len();
        self.unsettled.insert(key.clone());
        self.pending_index.insert(key.clone(), idx);
        self.pending.push(Pending { key, kind, file: self.file, slots });
    }

    /// What one call site says the parameters of a function with none are.
    pub(super) fn observe_args(&mut self, key: &str, c: &'a CallExpression<'a>) {
        self.observe_arg_list(key, &c.arguments);
    }

    pub(super) fn observe_arg_list(&mut self, key: &str, args: &'a [Argument<'a>]) {
        let seen: Vec<Option<Ty>> = args
            .iter()
            .map(|a| {
                let e = a.as_expression()?;
                (!empty_container(e)).then(|| self.tc_expr(e, None))
            })
            .collect();
        self.observe_arg_types(key, &seen, None);
    }

    fn observe_slot_ty(&mut self, p_idx: usize, s_idx: usize, is_js: bool, got: Ty) {
        // `never`, `void`, and refused recovery types carry no evidence,
        // and mark the slot unresolved so `settle()` waits for a later
        // round once this call site's argument settles.
        if matches!(got, Ty::Never | Ty::Void) || got.refused() {
            self.pending[p_idx].slots[s_idx].unresolved = true;
            return;
        }
        let got = if matches!(got.inner(), Ty::Any) {
            Ty::Any
        } else {
            got.widen_lits()
        };
        let prev = self.pending[p_idx].slots[s_idx].seen.clone();
        match prev {
            None => self.pending[p_idx].slots[s_idx].seen = Some(got),
            Some(ref prev) if *prev == got => {}
            Some(prev) => {
                let fn_this_mismatch = is_js
                    && matches!(
                        (prev.inner(), got.inner()),
                        (Ty::Fn(a), Ty::Fn(b)) if a.this_param != b.this_param
                    );
                let merged = if prev == Ty::Any || got == Ty::Any {
                    Some(Ty::Any)
                } else if prev == Ty::Null && !matches!(got, Ty::Null | Ty::Undef) {
                    Some(got.clone().opt_with(crate::ty::Nullish::NULL))
                } else if prev == Ty::Undef && !matches!(got, Ty::Null | Ty::Undef) {
                    Some(got.clone().opt_with(crate::ty::Nullish::UNDEF))
                } else if got == Ty::Null {
                    Some(prev.clone().opt_with(crate::ty::Nullish::NULL))
                } else if got == Ty::Undef {
                    Some(prev.clone().opt_with(crate::ty::Nullish::UNDEF))
                } else if !fn_this_mismatch && self.subsumes(&got, &prev) {
                    Some(prev.clone())
                } else if !fn_this_mismatch && self.subsumes(&prev, &got) {
                    Some(got.clone())
                } else {
                    None
                };
                if let Some(m) = merged {
                    self.pending[p_idx].slots[s_idx].seen = Some(m);
                } else if self.pending[p_idx].slots[s_idx].clash.is_none() {
                    self.pending[p_idx].slots[s_idx].clash = Some((prev, got));
                }
            }
        }
    }

    fn observe_arg_types(&mut self, key: &str, seen: &[Option<Ty>], seen_rest: Option<Ty>) {
        let Some(p_idx) = self.pending_pos(key) else { return };
        let is_js = self
            .graph
            .unit(self.pending[p_idx].file)
            .program
            .source_type
            .is_javascript();
        let slot_count = self.pending[p_idx].slots.len();
        for s_idx in 0..slot_count {
            let (at, is_rest) = (
                self.pending[p_idx].slots[s_idx].at,
                self.pending[p_idx].slots[s_idx].rest,
            );
            if is_rest {
                for arg_idx in at..seen.len() {
                    if let Some(Some(t)) = seen.get(arg_idx) {
                        self.observe_slot_ty(p_idx, s_idx, is_js, t.clone());
                    }
                }
                if let Some(ref rt) = seen_rest {
                    self.observe_slot_ty(p_idx, s_idx, is_js, rt.clone());
                }
            } else if let Some(Some(t)) = seen.get(at) {
                self.observe_slot_ty(p_idx, s_idx, is_js, t.clone());
            } else if at >= seen.len()
                && let Some(ref rt) = seen_rest
            {
                self.observe_slot_ty(p_idx, s_idx, is_js, rt.clone());
            }
        }
    }

    /// When a class flows into a structural interface/shape during parameter
    /// probing, calls through that interface's witness table can pass any value
    /// allowed by the interface's method signatures. Feed those signature
    /// parameter types into any unsettled pending method on the class so
    /// `infer_params` does not falsely narrow the method from direct calls alone.
    fn observe_iface_methods(&mut self, got: &Ty, want: &Ty) {
        self.observe_iface_methods_inner(got, want, 0);
    }

    fn observe_iface_methods_inner(&mut self, got: &Ty, want: &Ty, depth: u32) {
        if depth > 4 {
            return;
        }
        match (got.inner(), want.inner()) {
            (Ty::Class(cname), Ty::Iface(sid) | Ty::Shape(sid)) => {
                let Some(info) = self.a.classes.get(cname) else { return };
                let Some(shape) = self.a.shapes.get(*sid as usize) else { return };
                let mut todo: Vec<(String, Vec<Option<Ty>>, Option<Ty>)> = Vec::new();
                for f in &shape.fields {
                    let Ty::Fn(iface_fn) = f.ty.inner() else { continue };
                    let Some(sig) = info.methods.get(&f.name) else { continue };
                    if !self.unsettled.contains(&sig.ll_name) {
                        continue;
                    }
                    let (fixed, rest) = if iface_fn.rest && !iface_fn.params.is_empty() {
                        let rest_el = match iface_fn.params.last().unwrap().inner() {
                            Ty::Array(el) => Some((**el).clone()),
                            other => Some(other.clone()),
                        };
                        (&iface_fn.params[..iface_fn.params.len() - 1], rest_el)
                    } else {
                        (iface_fn.params.as_slice(), None)
                    };
                    let seen: Vec<Option<Ty>> = fixed.iter().cloned().map(Some).collect();
                    todo.push((sig.ll_name.clone(), seen, rest));
                }
                for (ll_name, seen, rest) in todo {
                    self.observe_arg_types(&ll_name, &seen, rest);
                }
            }
            (Ty::Sum(gid), _) => {
                let Some(members) = self.a.sums.get(*gid as usize).map(|s| s.members.clone()) else {
                    return;
                };
                for g in &members {
                    self.observe_iface_methods_inner(g, want, depth + 1);
                }
            }
            (_, Ty::Sum(wid)) => {
                let Some(members) = self.a.sums.get(*wid as usize).map(|s| s.members.clone()) else {
                    return;
                };
                for w in &members {
                    self.observe_iface_methods_inner(got, w, depth + 1);
                }
            }
            (Ty::Array(g), Ty::Array(w)) => {
                self.observe_iface_methods_inner(g, w, depth + 1);
            }
            _ => {}
        }
    }

    /// Whether an `async` body answering `got` where it declares `want`
    /// hands its promise a promise to adopt: one of what it declares.
    pub(super) fn adopted_return(&mut self, got: &Ty, want: &Ty) -> bool {
        if matches!(got, Ty::Promise(settles) if **settles == *want || self.compatible(settles, want)) {
            return true;
        }
        // A promise or a value, each of which the body answers with what it
        // settles to.
        matches!(got.inner(), Ty::Sum(_))
            && self.a.tagged_members(got.inner()).is_some_and(|ms| ms.iter().any(|m| matches!(m, Ty::Promise(_))))
            && !got.is_opt()
            && self.awaited_union(got, oxc_span::Span::default()).is_some_and(|settled| self.compatible(&settled, want))
    }

    fn tc_function(&mut self, f: &'a Function<'a>) {
        let Some(id) = &f.id else { return };
        // A generic one has no signature and no body of its own: each set of
        // type arguments a call site asked for is typed separately, from the
        // queue `drain_instances` walks.
        if f.type_parameters.is_some() {
            return;
        }
        let Some(name) = self.fn_key(id.name.as_str()).cloned() else { return };
        // An overload signature has no body on purpose: what runs is the
        // implementation beside it, which is walked in its own turn.
        if f.body.is_none() && self.a.overloads.contains_key(&name) {
            return;
        }
        // Same rule while parameters are being settled: what this body's calls
        // pass on is only worth hearing once the body's own parameters are
        // decided. It is walked on the round after that.
        if self.probing && self.unsettled.contains(&name) {
            return;
        }
        let sig = self.a.fns[&name].clone();
        self.tc_body_of(GenericSyntax::Fn(f), &name, &sig);
    }

    /// One function body, against the signature it is being compiled for.
    ///
    /// Separate from `tc_function` because an instantiation names a signature
    /// the declaration does not: two of them are the same syntax and two
    /// different sets of types, so what the body is checked against comes from
    /// the caller.
    pub(super) fn tc_body_of(&mut self, f: GenericSyntax<'a>, name: &str, sig: &FnSig) {
        let name = name.to_string();
        let mut sig = sig.clone();
        if self.erased_depth > 0
            && sig.ret == Ty::Never
            && f.return_type()
                .is_some_and(|a| !crate::infer::decl::is_literal_never(&a.type_annotation))
        {
            sig.ret = Ty::Unknown;
            if let Some(entry) = self.a.fns.get_mut(&name) {
                entry.ret = Ty::Unknown;
            }
        }
        let body_is_any = f.return_type().is_some_and(|a| {
            let mut t = &a.type_annotation;
            while let TSType::TSParenthesizedType(p) = t {
                t = &p.type_annotation;
            }
            matches!(t, TSType::TSAnyKeyword(_))
        });
        let saved_ret = if body_is_any && sig.ret != Ty::Any {
            sig.ret = Ty::Any;
            self.a.fns.get_mut(&name).map(|entry| std::mem::replace(&mut entry.ret, Ty::Any))
        } else {
            None
        };
        self.enter_arguments(sig.arguments_use(), &sig.params, sig.rest, f.span());
        self.bind_params(f.params(), &sig.params);
        let prev = self.cur_fn.replace(FnKey::Free(name.clone()));
        let prev_yield = std::mem::replace(
            &mut self.yield_ty,
            sig.is_generator.then(|| sig.yields.clone()),
        );
        let prev_async = std::mem::replace(&mut self.in_async, sig.is_async);
        // What a `this` parameter declared, for the body and for an arrow
        // in it that reads `this`.
        self.this_sym.extend(sig.receiver.clone());
        match f.body() {
            Some(LamBody::Block(body)) => {
                self.tc_seq(&body.statements);
                let answered = self.always_returns(&body.statements);
                if !voidable_ret(&sig.ret) && !answered && !sig.is_generator {
                    self.err(f.span(), "not all code paths return a value");
                }
            }
            // A concise arrow answers with its expression, so there is no path
            // that fails to return and the hint is the declared result.
            Some(LamBody::Expr(e)) => {
                let want = sig.ret.clone();
                if want == Ty::Void {
                    self.tc_expr(e, None);
                } else {
                    let got = self.tc_expr(e, Some(&want));
                    if !(sig.is_async && !sig.is_generator && self.adopted_return(&got, &want)) {
                        self.check_assign(e.span(), &got, &want);
                    }
                }
            }
            None => self.err(f.span(), "function needs a body"),
        }
        if sig.receiver.is_some() {
            self.this_sym.pop();
        }
        if let Some(prev_ret) = saved_ret
            && let Some(entry) = self.a.fns.get_mut(&name)
        {
            entry.ret = prev_ret;
        }
        self.yield_ty = prev_yield;
        self.in_async = prev_async;
        self.cur_fn = prev;
        self.binds_arguments.pop();
    }

    fn tc_class(&mut self, class: &'a Class<'a>, name: &str) {
        // A generic one has no members and no layout of its own: each set of
        // type arguments something wrote is typed separately, from the queue
        // `drain_class_instances` walks.
        if class.type_parameters.is_some() {
            return;
        }
        let Some(cname) = self.class_key(name).cloned() else { return };
        self.tc_class_body(class, &cname);
    }

    fn tc_es5_class(&mut self, cname: &str) {
        let Some(es5) = self.a.es5_classes.get(cname).cloned() else { return };
        let Some(info) = self.a.classes.get(cname).cloned() else { return };
        let unit = self.graph.unit(es5.file);
        let nodes = unit.semantic.nodes();
        if let Some(local) = unit.local_node_id(es5.ctor_node)
            && let oxc_ast::AstKind::Function(ctor_fn) = nodes.kind(local)
            && let Some(body) = &ctor_fn.body
            && !(self.probing && self.unsettled.contains(&format!("ctor:{cname}")))
        {
            let params = info.ctor.clone().unwrap_or_default();
            self.this_sym.push(Ty::Class(cname.to_string()));
            self.cur_class = Some(cname.to_string());
            self.bind_params(&ctor_fn.params, &params);
            let prev = self.cur_fn.replace(FnKey::Ctor(cname.to_string()));
            self.tc_seq(&body.statements);
            self.cur_fn = prev;
            self.cur_class = None;
            self.this_sym.pop();
        }
        for (mname, fn_node) in &es5.methods {
            let Some(local) = unit.local_node_id(*fn_node) else { continue };
            let oxc_ast::AstKind::Function(f) = nodes.kind(local) else { continue };
            let Some(body) = &f.body else { continue };
            let Some(sig) = info.methods.get(mname).cloned() else { continue };
            if self.probing && self.unsettled.contains(&sig.ll_name) {
                continue;
            }
            self.enter_arguments(sig.arguments_use(), &sig.params, sig.rest, f.span());
            self.this_sym.push(Ty::Class(cname.to_string()));
            self.cur_class = Some(cname.to_string());
            self.bind_params(&f.params, &sig.params);
            let prev = self.cur_fn.replace(FnKey::Method(cname.to_string(), mname.clone()));
            let prev_yield = std::mem::replace(
                &mut self.yield_ty,
                sig.is_generator.then(|| sig.yields.clone()),
            );
            let prev_async = std::mem::replace(&mut self.in_async, sig.is_async);
            self.tc_seq(&body.statements);
            let answered = self.always_returns(&body.statements);
            if !voidable_ret(&sig.ret) && !answered && !sig.is_generator {
                self.err(f.span, "not all code paths return a value");
            }
            self.yield_ty = prev_yield;
            self.in_async = prev_async;
            self.cur_fn = prev;
            self.cur_class = None;
            self.this_sym.pop();
            self.binds_arguments.pop();
        }
        self.tc_class_mixins(cname);
    }

    fn tc_class_mixins(&mut self, cname: &str) {
        let Some(mixins) = self.a.class_mixins.get(cname).cloned() else { return };
        let Some(info) = self.a.classes.get(cname).cloned() else { return };
        let save_file = self.file;
        for m in mixins {
            self.file = m.file;
            let unit = self.graph.unit(m.file);
            let Some(local) = unit.local_node_id(m.node) else { continue };
            match m.kind {
                crate::infer::MixinMemberKind::Field => {
                    let oxc_ast::AstKind::ObjectProperty(prop) = unit.semantic.nodes().kind(local) else { continue };
                    let expr = &prop.value;
                    let want = info.field(&m.name).map(|(_, f)| f.ty.clone());
                    self.this_sym.push(Ty::Class(cname.to_string()));
                    let got = self.in_body_elsewhere(expr, want.as_ref());
                    self.this_sym.pop();
                    if let Some(w) = want {
                        self.check(expr.span(), &got, &w);
                    }
                }
                crate::infer::MixinMemberKind::Method
                | crate::infer::MixinMemberKind::Get
                | crate::infer::MixinMemberKind::Set => {
                    let oxc_ast::AstKind::Function(f) = unit.semantic.nodes().kind(local) else {
                        continue;
                    };
                    let Some(body) = &f.body else { continue };
                    let sig = match m.kind {
                        crate::infer::MixinMemberKind::Method => info.methods.get(&m.name),
                        crate::infer::MixinMemberKind::Get => info.getters.get(&m.name),
                        crate::infer::MixinMemberKind::Set => info.setters.get(&m.name),
                        _ => None,
                    }
                    .cloned();
                    let Some(sig) = sig else { continue };
                    if self.probing && self.unsettled.contains(&sig.ll_name) {
                        continue;
                    }
                    self.enter_arguments(sig.arguments_use(), &sig.params, sig.rest, f.span());
                    self.this_sym.push(Ty::Class(cname.to_string()));
                    self.cur_class = Some(cname.to_string());
                    self.bind_params(&f.params, &sig.params);
                    let fn_key = match m.kind {
                        crate::infer::MixinMemberKind::Method => FnKey::Method(cname.to_string(), m.name.clone()),
                        crate::infer::MixinMemberKind::Get => FnKey::Method(cname.to_string(), format!("$get.{}", m.name)),
                        crate::infer::MixinMemberKind::Set => FnKey::Method(cname.to_string(), format!("$set.{}", m.name)),
                        _ => unreachable!(),
                    };
                    let prev = self.cur_fn.replace(fn_key);
                    let prev_yield = std::mem::replace(
                        &mut self.yield_ty,
                        sig.is_generator.then(|| sig.yields.clone()),
                    );
                    let prev_async = std::mem::replace(&mut self.in_async, sig.is_async);
                    self.tc_seq(&body.statements);
                    let answered = self.always_returns(&body.statements);
                    if !voidable_ret(&sig.ret) && !answered && !sig.is_generator {
                        self.err(f.span, "not all code paths return a value");
                    }
                    self.yield_ty = prev_yield;
                    self.in_async = prev_async;
                    self.cur_fn = prev;
                    self.cur_class = None;
                    self.this_sym.pop();
                    self.binds_arguments.pop();
                }
            }
        }
        self.file = save_file;
    }

    /// One class body, against the name its members were read into.
    ///
    /// Separate from `tc_class` because an instantiation names a class the
    /// declaration does not: two of them are one piece of syntax and two sets
    /// of types, so what the bodies are checked against comes from the caller.
    /// One method body, against the signature it is being compiled for.
    ///
    /// Separate from `tc_class_body` for the reason `tc_body_of` is separate
    /// from `tc_function`: an instantiation names a member the declaration
    /// does not, so what the body is checked against comes from the caller.
    fn method_this_ty(&mut self, cname: &str, f: &'a Function<'a>, sig: &FnSig) -> Ty {
        let class_ty = Ty::Class(cname.to_string());
        let Some(tp) = f.this_param.as_deref() else {
            return class_ty;
        };
        let needs_own_params = f.type_parameters.as_deref().is_some_and(|tps| {
            self.type_params.last().is_none_or(|scope| {
                tps.params.iter().any(|p| !scope.contains_key(p.name.name.as_str()))
            })
        });
        let declared = if needs_own_params {
            self.in_own_type_params(f.type_parameters.as_deref(), |me| {
                me.declared_receiver(Some(tp))
            })
        } else {
            self.declared_receiver(Some(tp))
        };
        let Some(declared) = declared else {
            return class_ty;
        };
        if declared == class_ty || declared.refused() {
            return class_ty;
        }
        self.type_relation().narrowing_view(&class_ty, &declared);
        self.a.method_this.insert(sig.ll_name.clone(), declared.clone());
        declared
    }

    pub(super) fn tc_method_body(
        &mut self,
        m: &'a MethodDefinition<'a>,
        cname: &str,
        member: &str,
        sig: &FnSig,
    ) {
        let f = &m.value;
        let Some(b) = &f.body else { return };
        self.enter_arguments(sig.arguments_use(), &sig.params, sig.rest, f.span());
        let this_ty = self.method_this_ty(cname, f, sig);
        self.this_sym.push(this_ty);
        self.cur_class = Some(cname.to_string());
        self.bind_params(&f.params, &sig.params);
        let prev = self
            .cur_fn
            .replace(FnKey::Method(cname.to_string(), member.to_string()));
        let prev_yield = std::mem::replace(
            &mut self.yield_ty,
            sig.is_generator.then(|| sig.yields.clone()),
        );
        let prev_async = std::mem::replace(&mut self.in_async, sig.is_async);
        self.tc_seq(&b.statements);
        let answered = self.always_returns(&b.statements);
        if !voidable_ret(&sig.ret) && !answered && !sig.is_generator {
            self.err(m.span, "not all code paths return a value");
        }
        self.yield_ty = prev_yield;
        self.in_async = prev_async;
        self.cur_fn = prev;
        self.cur_class = None;
        self.this_sym.pop();
        self.binds_arguments.pop();
    }

    pub(super) fn tc_class_body(&mut self, class: &'a Class<'a>, cname: &str) {
        let cname = cname.to_string();
        for el in &class.body.body {
            if let ClassElement::PropertyDefinition(p) = el
                && let Some(v) = &p.value
            {
                let name = self.key_name(&p.key);
                // A static initialiser runs with the class as `this`, not
                // an instance.
                if p.r#static {
                    let want = name
                        .and_then(|n| self.a.static_field(&cname, &n))
                        .map(|(_, f)| f.ty)
                        .filter(|t| *t != Ty::Error);
                    let this = self.class_this(&cname);
                    self.this_sym.push(this);
                    let got = self.tc_expr(v, want.as_ref());
                    self.this_sym.pop();
                    if let Some(w) = want {
                        self.check(v.span(), &got, &w);
                    }
                    continue;
                }
                let want =
                    name.as_ref().and_then(|n| self.a.classes[&cname].field(n).map(|(_, f)| f.ty.clone()));
                self.this_sym.push(Ty::Class(cname.clone()));
                // A field initialiser is written here and runs in the
                // constructor, the way a parameter's default runs in the
                // callee, so a module binding it names is captured by that
                // body. Without the mark `class H { f = X }` left `X` in
                // `main`'s frame and the constructor had no way to reach it.
                let got = self.in_body_elsewhere(v, want.as_ref());
                self.this_sym.pop();
                if let Some(w) = want {
                    if let Some(n) = &name {
                        self.widen_class_field_init_cast_store(&cname, n, v, &w);
                    }
                    self.check(v.span(), &got, &w);
                }
                if let Some(n) = name {
                    self.receiver_field(&cname, &n, v);
                }
            }
        }
        for el in &class.body.body {
            if let ClassElement::StaticBlock(b) = el {
                // A static block sees the class's statics and nothing of an
                // instance: its `this` is the class.
                self.cur_class = Some(cname.clone());
                let this = self.class_this(&cname);
                self.this_sym.push(this);
                self.tc_seq(&b.body);
                self.this_sym.pop();
                self.cur_class = None;
                continue;
            }
            let ClassElement::MethodDefinition(m) = el else { continue };
            self.tc_class_member(m, &cname);
        }
        self.tc_class_mixins(&cname);
    }

    /// An arrow a field holds that closes over nothing but the instance, and
    /// whose name no subclass declares again, takes the instance as its receiver rather than
    /// capturing it. Every instance capturing itself was a cycle, Hono's
    /// `Context` fifteen of them a request, and a call through the field
    /// needs no closure while the field holds nothing else. The closure is
    /// made, bound to the instance, where the field is read as a value
    /// (`Analysis::receiver_fields`).
    fn receiver_field(&mut self, cname: &str, name: &str, value: &'a Expression<'a>) {
        let Expression::ArrowFunctionExpression(arrow) = value.without_parentheses() else { return };
        // Another class of the hierarchy declaring the name has a member of
        // its own there, which a call through this field would not reach,
        // and whose constructor stores into the same slot.
        let declares = |class: &str| self.a.class_own_members.get(class).is_some_and(|own| own.contains(name));
        let mut base = self.a.classes.get(cname).and_then(|ci| ci.base.clone());
        let mut redeclared = false;
        while let Some(b) = base {
            redeclared |= declares(&b);
            base = self.a.classes.get(&b).and_then(|ci| ci.base.clone());
        }
        redeclared |= self.a.classes.keys().any(|sub| sub != cname && Self::derives_from(&self.a, sub, cname) && declares(sub));
        if arrow.r#async || !self.a.classes.contains_key(cname) || redeclared {
            return;
        }
        let Some(lam) = self.a.lambdas.get_mut(&(self.scope, arrow.node_id())) else { return };
        if !lam.captures.is_empty() || lam.captures_arguments || lam.this_param.is_some() {
            return;
        }
        let Some(this) = lam.captures_this.take() else { return };
        lam.this_param = Some(this);
        self.a.receiver_fields.insert((cname.to_string(), name.to_string()), (self.scope, arrow.node_id()));
    }

    fn tc_class_member(&mut self, m: &'a MethodDefinition<'a>, cname: &str) {
        let cname = cname.to_string();
        {
            let f = &m.value;
            if m.r#static {
                let Some(mname) = crate::infer::member_name(&self.a, &m.key) else { return };
                let Some(key) = self.a.static_body_key(&cname, &mname, m.kind) else { return };
                if self.probing && self.unsettled.contains(&key) {
                    return;
                }
                // A generic static has no signature under that key: it is one
                // body per set of type arguments, typed from the instance
                // queue like any other generic function.
                let Some(sig) = self.a.fns.get(&key).cloned() else { return };
                self.enter_arguments(sig.arguments_use(), &sig.params, sig.rest, f.span);
                // Ahead of the parameters, a default being evaluated with
                // the receiver the body has.
                if sig.receiver.is_some() {
                    let this = self.class_this(&cname);
                    self.this_sym.push(this);
                }
                self.bind_params(&f.params, &sig.params);
                let prev = self.cur_fn.replace(FnKey::Free(key));
                let prev_yield = std::mem::replace(
                    &mut self.yield_ty,
                    sig.is_generator.then(|| sig.yields.clone()),
                );
                let prev_async = std::mem::replace(&mut self.in_async, sig.is_async);
                if let Some(b) = &f.body {
                    self.tc_seq(&b.statements);
                    let answered = self.always_returns(&b.statements);
                    if !voidable_ret(&sig.ret) && !answered && !sig.is_generator {
                        self.err(m.span, "not all code paths return a value");
                    }
                }
                if sig.receiver.is_some() {
                    self.this_sym.pop();
                }
                self.yield_ty = prev_yield;
                self.in_async = prev_async;
                self.cur_fn = prev;
                self.binds_arguments.pop();
                return;
            }
            self.this_sym.push(Ty::Class(cname.clone()));
            self.cur_class = Some(cname.clone());
            match m.kind {
                MethodDefinitionKind::Constructor => {
                    if self.probing && self.unsettled.contains(&format!("ctor:{cname}")) {
                        self.cur_class = None;
                        self.this_sym.pop();
                        return;
                    }
                    let params = self.a.classes[&cname].ctor.clone().unwrap_or_default();
                    self.bind_params(&f.params, &params);
                    let prev = self.cur_fn.replace(FnKey::Ctor(cname));
                    if let Some(b) = &f.body {
                        self.tc_seq(&b.statements);
                    }
                    self.cur_fn = prev;
                }
                MethodDefinitionKind::Method => {
                    let Some(mname) = crate::infer::member_name(&self.a, &m.key) else { return };
                    // A method with type parameters of its own has no entry
                    // under the name it was written as, and no body to check
                    // until a call says what the parameters are. Each
                    // instantiation is typed from `drain_methods` instead.
                    let Some(sig) = self.a.classes[&cname].methods.get(&mname).cloned()
                    else {
                        self.cur_class = None;
                        self.this_sym.pop();
                        return;
                    };
                    if self.probing && self.unsettled.contains(&sig.ll_name) {
                        self.cur_class = None;
                        self.this_sym.pop();
                        return;
                    }
                    self.enter_arguments(sig.arguments_use(), &sig.params, sig.rest, f.span);
                    let this_ty = self.method_this_ty(&cname, f, &sig);
                    if let Some(top) = self.this_sym.last_mut() {
                        *top = this_ty;
                    }
                    self.bind_params(&f.params, &sig.params);
                    let prev = self.cur_fn.replace(FnKey::Method(cname, mname));
                    // What a generator member hands over, which is what its
                    // `yield` is checked against. Without it a `yield` in a
                    // method was outside every generator there was.
                    let prev_yield = std::mem::replace(
                        &mut self.yield_ty,
                        sig.is_generator.then(|| sig.yields.clone()),
                    );
                    let prev_async = std::mem::replace(&mut self.in_async, sig.is_async);
                    if let Some(b) = &f.body {
                        self.tc_seq(&b.statements);
                        let answered = self.always_returns(&b.statements);
                        if !voidable_ret(&sig.ret) && !answered && !sig.is_generator {
                            self.err(m.span, "not all code paths return a value");
                        }
                    }
                    self.yield_ty = prev_yield;
                    self.in_async = prev_async;
                    self.cur_fn = prev;
                    self.binds_arguments.pop();
                }
                MethodDefinitionKind::Get | MethodDefinitionKind::Set => {
                    let Some(pname) = crate::infer::member_name(&self.a, &m.key) else {
                        self.cur_class = None;
                        self.this_sym.pop();
                        return;
                    };
                    let table = if m.kind == MethodDefinitionKind::Get {
                        self.a.classes[&cname].getters.get(&pname).cloned()
                    } else {
                        self.a.classes[&cname].setters.get(&pname).cloned()
                    };
                    let Some(sig) = table else {
                        self.cur_class = None;
                        self.this_sym.pop();
                        return;
                    };
                    self.bind_params(&f.params, &sig.params);
                    // A getter and a setter of one name are two functions
                    // with two signatures, so they are two keys: one of them
                    // answers the property's type and the other answers
                    // nothing, and sharing a key gave a setter the getter's
                    // return type. `tsc` accepts a bare `return` in a setter
                    // and this refused it.
                    let prefix = if m.kind == MethodDefinitionKind::Get { "$get" } else { "$set" };
                    let prev = self
                        .cur_fn
                        .replace(FnKey::Method(cname, format!("{prefix}.{pname}")));
                    if let Some(b) = &f.body {
                        self.tc_seq(&b.statements);
                    }
                    self.cur_fn = prev;
                }
            }
            self.cur_class = None;
            self.this_sym.pop();
        }
    }

    pub(super) fn bind_params(&mut self, params: &'a FormalParameters<'a>, tys: &[Ty]) {
        for (p, ty) in params.items.iter().zip(tys) {
            // A default value is an ordinary expression and needs typing, both
            // to check it and so codegen knows its representation.
            //
            // Through `in_body_elsewhere`, which is what marks a module binding
            // the default names as captured: the default runs inside the
            // callee, so `const SIZE = 16` read by `f(n = SIZE)` has to be a
            // module global rather than a slot in `main`'s frame. Two of the
            // three paths that type a default already went through it and this
            // one did not, so a default naming a `const` nothing else read was
            // refused by the MIR builder.
            //
            // Inside the body the default has replaced an absent argument, so
            // the parameter holds what the default may be: an unannotated one
            // takes the default's own type, `undefined` and all where the
            // default may be that, `size = ctx.pool`.
            let own = match (&p.type_annotation, &p.pattern) {
                (None, BindingPattern::BindingIdentifier(id)) => {
                    self.binding_sym(id).and_then(|s| self.param_value.get(&s).cloned())
                }
                _ => None,
            };
            let mut inside = own.unwrap_or_else(|| ty.clone().without_undef());
            if let Some(init) = &p.initializer {
                // Against what the parameter declares. A body compiled for
                // the layout one call handed it holds that layout here, is
                // only entered with the argument, and never runs its
                // default: `options: Options = {}` handed a literal whose
                // members are all required is not asking `{}` to have them.
                let declared = match &p.type_annotation {
                    Some(annotation) if *ty != Ty::Error => {
                        let quiet = std::mem::replace(&mut self.quiet, true);
                        let written = self.resolve(&annotation.type_annotation).without_undef();
                        self.quiet = quiet;
                        (!matches!(written, Ty::Error)).then_some(written)
                    }
                    _ => None,
                };
                let against = declared.unwrap_or_else(|| inside.clone());
                let got = self.in_body_elsewhere(init, Some(&against));
                // A default that may itself be `undefined`, `tracker: T |
                // undefined = undefined`, leaves the parameter what it was
                // declared, which is what `tsc` reads it as inside.
                let absent = |t: &Ty| matches!(t.inner(), Ty::Undef | Ty::Void) || t.nullish().is_some_and(|n| n.undef);
                if absent(&got) && absent(ty) {
                    inside = ty.clone();
                    self.check_assign(init.span(), &got, ty);
                } else {
                    self.check_assign(init.span(), &got, &against);
                }
            }
            let bound = if p.initializer.is_some() { inside } else { ty.clone() };
            self.bind_pattern(&p.pattern, bound, true);
        }
        // The rest is the last type, and it is an ordinary array binding.
        if let (Some(rest), Some(ty)) = (&params.rest, tys.get(params.items.len())) {
            self.bind_pattern(&rest.rest.argument, ty.clone(), true);
        }
    }

    pub(super) fn check(&mut self, span: Span, got: &Ty, want: &Ty) {
        self.check_assign(span, got, want);
    }

    /// An element that disagrees with the one the literal started with.
    ///
    /// Record both the result's type and any field adapters its runtime
    /// representation requires. All generic and overloaded calls share this.
    pub(super) fn record_narrow_result(&mut self, node: NodeId, span: Span, from: &Ty, to: &Ty) {
        // Array identity includes its element storage. Relabelling an erased
        // array changes neither its cells nor the operations that release
        // them; a copied conversion would also break aliases and mutations.
        fn unwrap_array_storage(ty: &Ty) -> Ty {
            match ty {
                Ty::Opt(inner, n) => unwrap_array_storage(inner).opt_with(*n),
                Ty::Array(elem) => Ty::Array(Arc::new(unwrap_array_storage(elem))),
                Ty::ArrayMin(arr, _) => unwrap_array_storage(arr),
                Ty::OpenTuple(o) => unwrap_array_storage(&o.array),
                other => other.clone(),
            }
        }
        if matches!((from.inner(), to.inner()), (Ty::Array(_), Ty::Array(_)))
            && !self.compatible_strict(&unwrap_array_storage(from), &unwrap_array_storage(to))
        {
            self.err(span, "narrowing this generic array result requires a shared view of its element storage");
            return;
        }
        self.type_relation().narrowing_view(from, to);
        self.a.narrow_call.insert((self.scope, node), to.clone());
    }

    /// Structural compatibility. Shapes match when their field lists match,
    /// which is decidable because field order is canonical.
    pub fn compatible(&self, got: &Ty, want: &Ty) -> bool {
        self.type_relation().compatible(got, want) || self.narrows_from_any(got, want)
    }

    /// True subtyping check for type joins (`?:`, `||`, `&&`, inferred return
    /// types): still permits safe structural JS-erased widening (such as
    /// `{ storeOp: string }[] -> PixiColorAttachment[]`), while rejecting
    /// top-level JS-erased downcasts that would collapse a wider arm down to
    /// a narrower arm (`boolean -> true`, `{} -> { req }`, `T | null -> T`,
    /// `Base -> Sub`, `Iface -> Class`).
    pub fn subsumes(&self, sub: &Ty, sup: &Ty) -> bool {
        if self.graph.unit(self.file).program.source_type.is_javascript() {
            if matches!(
                (sub.inner(), sup.inner()),
                (Ty::Bool, Ty::BoolLit(_))
                    | (Ty::Str, Ty::StrLit(_) | Ty::StrSet(_))
                    | (Ty::Num, Ty::NumSet(_))
            ) {
                return false;
            }
            if matches!(sub, Ty::Null | Ty::Undef)
                && !matches!(sup, Ty::Null | Ty::Undef | Ty::Unknown | Ty::Any)
            {
                let covers = sup.nullish().is_some_and(|n| {
                    (*sub == Ty::Null && n.null) || (*sub == Ty::Undef && n.undef)
                });
                if !covers {
                    return false;
                }
            }
            if let Some(sub_n) = sub.nullish() {
                let covers = matches!(sup, Ty::Unknown | Ty::Any)
                    || sup.nullish().is_some_and(|sup_n| sup_n.covers(sub_n));
                if !covers {
                    return false;
                }
            }
            if matches!(sub.inner(), Ty::Dict(_))
                && !matches!(sup.inner(), Ty::Dict(_) | Ty::Unknown | Ty::Any | Ty::Sum(_))
            {
                return false;
            }
            if let (Ty::Class(a), Ty::Class(b)) = (sub.inner(), sup.inner())
                && a != b
                && self.a.descends(b, a)
            {
                return false;
            }
            if matches!(sub.inner(), Ty::Iface(_) | Ty::Shape(_))
                && matches!(sup.inner(), Ty::Class(_))
            {
                return false;
            }
        }
        self.type_relation().compatible_strict_any(sub, sup)
    }

    /// An `unknown` where a type is wanted, which is what `any` lets a
    /// program write everywhere and `tsc` takes without a word. Here it is
    /// the read `x as T` makes: the cell is tested for the member the type
    /// names and the program stops on a value that is not it, so a wrong
    /// answer is never what comes out. A conversion rather than a relation,
    /// which is why it is here and not in `TypeRelation`: a field holding
    /// an `unknown` is not a field holding a `string`, and only a value
    /// crossing into a slot can be tested on the way.
    pub fn narrows_from_any(&self, got: &Ty, want: &Ty) -> bool {
        // An `object` goes where every member a type names may be absent,
        // which is `tsc`'s rule for a type with no required member: what the
        // object has is asked of it a member at a time, as an `unknown`'s is.
        let absent = match (got.nullish(), want.nullish()) {
            (None, _) => true,
            (Some(has), Some(keeps)) => keeps.covers(has),
            (Some(_), None) => false,
        };
        if let (Ty::Sum(_), Ty::Shape(shape)) = (got.inner(), want.inner())
            && absent
            && self.a.tagged_members(got.inner()).is_some_and(|members| crate::api::object::open_object(&members))
            && self.a.shapes.get(*shape as usize).is_some_and(|sh| !sh.iface && sh.fields.iter().all(Field::may_be_absent))
            && self.a.reads_from_unknown(want.inner())
        {
            self.order_reads.borrow_mut().insert(want.inner().clone());
            return true;
        }
        if *got != Ty::Unknown {
            return false;
        }
        let w = want.inner();
        // A JSON document is what an `unknown` is with the described box left
        // out, so `const doc: Json = JSON.parse(text)` is the same read `x as
        // T` makes: the cell as it stands, stopped on the one member a
        // document cannot be.
        if self.a.cell_sum.is_some_and(|cell| *w == Ty::Sum(cell)) {
            return true;
        }
        // And a type of several members is the read `x as T` makes of each:
        // `object`, which is the cell with its primitives left out.
        if matches!(w, Ty::Sum(_)) && self.type_relation().asserted(got, w).is_some() {
            return true;
        }
        // A promise is the read `x as Promise<T>` makes, which is what records
        // the view each boxed promise settles through: one the program boxed
        // as a `Promise<unknown>` settles with a cell, read here as a `T`.
        if let Ty::Promise(_) = w {
            return self.type_relation().asserted(got, w).is_some();
        }
        let reads = !matches!(w, Ty::Sum(_) | Ty::Unknown | Ty::Never | Ty::Void | Ty::Described)
            && (crate::ty::unknown_member_for(w).is_some() || *w == Ty::Undef);
        // Every layout the read builds keeps the order the value it is read
        // out of has, which `settle_key_logs` gives it.
        if reads && matches!(w, Ty::Shape(_) | Ty::Array(_) | Ty::Dict(_) | Ty::Tuple(_) | Ty::Union(_)) {
            self.order_reads.borrow_mut().insert(want.clone());
        }
        if reads && matches!(w, Ty::Fn(_)) {
            self.type_relation().describe_unboxed_fn_params(w);
        }
        reads
    }

    /// `doc as Manifest`, a layout asserted to one it does not go into.
    ///
    /// `tsc` takes the assertion where the asserted type goes into the
    /// value's, which is a narrowing: every member the value's type declares
    /// the asserted one declares too, or the value's type calls optional.
    /// node's assertion changes nothing, so the answer is the same object
    /// read through a view of the asserted type, which is what lets a write
    /// through either name reach the other. A member both declare is read
    /// where it is, as the asserted type's; one only the asserted type
    /// declares is one the object holds past its own type, so the value's
    /// layout becomes one that keeps those, and a member it turns out not to
    /// have stops the read that asks for it and no sooner.
    pub(super) fn asserted_layout(&self, got: &Ty, want: &Ty) -> bool {
        let (Ty::Shape(from), Ty::Shape(to)) = (got.inner(), want.inner()) else { return false };
        let keeps_absence = match (got.nullish(), want.nullish()) {
            (None, _) => true,
            (Some(has), Some(keeps)) => keeps.covers(has),
            (Some(_), None) => false,
        };
        if from == to || !keeps_absence {
            return false;
        }
        let (Some(source), Some(target)) = (self.a.shapes.get(*from as usize), self.a.shapes.get(*to as usize)) else {
            return false;
        };
        // Data members under names of their own, on both sides: a method is
        // a table's entry and an accessor a function behind a name, and
        // neither is a property a document holds.
        let plain = |sh: &Shape| {
            !sh.iface
                && !sh.null_proto
                && sh.brands.is_empty()
                && sh.index_value.is_none()
                && !sh.name.as_deref().is_some_and(|name| name.starts_with("@rec "))
                && sh.fields.iter().all(|f| !matches!(f.ty.inner(), Ty::Fn(_)) && crate::infer::accessor_half(&f.name).is_none())
        };
        if !plain(source) || !plain(target) || target.fields.is_empty() {
            return false;
        }
        let tuple = |i: &u32| self.a.tuple_shape.values().any(|t| t == i);
        let owner = crate::mir::FieldOwner::Shape(*to);
        if tuple(from) || tuple(to) || self.a.unions.iter().any(|u| u.members.iter().any(|(_, m)| *m == owner)) {
            return false;
        }
        let related = |a: &Ty, b: &Ty| a == b || self.compatible_strict(a, b) || self.compatible_strict(b, a);
        let narrows = source.fields.iter().all(|f| match target.field(&f.name) {
            Some((_, g)) => related(&f.ty, &g.ty),
            None => f.may_be_absent(),
        });
        if !narrows {
            return false;
        }
        // A spread of the view copies the object behind it a property at a
        // time, each as the `unknown` it is until the copy's layout says
        // what it holds, so every member either layout declares is one the
        // program boxes.
        let members: Vec<Ty> = source.fields.iter().chain(&target.fields).map(|f| f.ty.clone()).collect();
        for member in &members {
            self.compatible(member, &Ty::Unknown);
        }
        self.viewed.borrow_mut().insert(*to);
        self.asserted_views.borrow_mut().push((*from, *to));
        true
    }

    /// `compatible` without making a view: whether a value goes into the
    /// slot as the pointer it is. What decides a record from a layout at a
    /// `const` parameter is whether the entries *are* the record's type,
    /// and a layout that would need a view over it to be is not.
    pub fn compatible_strict(&self, got: &Ty, want: &Ty) -> bool {
        let mut relation = self.type_relation();
        relation.no_views = true;
        relation.compatible(got, want)
    }

    /// `A extends B` in a conditional type, which is asked of types and not
    /// of a value about to be converted.
    pub fn extends_type(&self, got: &Ty, want: &Ty) -> bool {
        let mut relation = self.type_relation();
        relation.no_views = true;
        relation.type_level = true;
        relation.compatible(got, want)
    }

    /// Structural subtype check for interface `extends` property narrowing:
    /// allows covariant sub-interfaces and optional-to-required narrowing
    /// without mutating `viewed` or `boxed` until a value actually crosses.
    pub fn extends_structural(&self, got: &Ty, want: &Ty) -> bool {
        let viewed = std::cell::RefCell::new(rustc_hash::FxHashSet::default());
        let boxed = std::cell::RefCell::new(std::collections::BTreeSet::new());
        let widened = std::cell::RefCell::new(rustc_hash::FxHashSet::default());
        let relation = crate::relation::TypeRelation {
            boxed: &boxed,
            viewed: &viewed,
            widened: &widened,
            no_views: false,
            type_level: true,
            ..self.type_relation()
        };
        relation.compatible(got, want)
    }

    /// Whether `got as want` is a brand and nothing else: `TypeRelation::rebrand`.
    pub fn rebrand(&self, got: &Ty, want: &Ty) -> bool {
        self.type_relation().rebrand(got, want)
    }

    /// `Analysis::widened`, from the pairs the relation recorded.
    ///
    /// Closed under layouts that are the same layout under another index,
    /// on both sides. Two instantiations of one generic interface are two
    /// indices holding one field list, and a value of either sits in a slot
    /// of the other without the relation recording anything, so a wider
    /// value that reached a narrow slot through one twin is released
    /// through the other: what a narrow slot may be releasing is every twin
    /// of every layout recorded against every twin of its own.
    /// The views, closed over what flows into them by pointer: a viewed
    /// layout's values are witnesses, so every narrower layout the prefix
    /// rule let one of them into holds a witness too, and so does every
    /// layout that is the same field list under another index.
    /// A union of a class and a layout of data members is narrowed to the
    /// layout by a test of a name the class lacks, `"getResponse" in err`
    /// over `Error | HTTPResponseError`: what passes is an object of a class
    /// under it that has the members, which only a view can stand for. So a
    /// layout beside a class some instance of a class under it satisfies is
    /// made one.
    pub(super) fn view_class_members(&self) {
        let relation = self.type_relation();
        let mut instantiated_subclasses: HashMap<&str, Vec<&String>> = HashMap::default();
        let max_hops = self.a.classes.len();
        for class in &self.a.class_order {
            if !self.a.instantiated.contains(class) {
                continue;
            }
            let mut anc = self.a.classes.get(class).and_then(|ci| ci.base.as_deref());
            let mut hops = 0usize;
            while let Some(b) = anc {
                if b == class.as_str() || hops > max_hops {
                    break;
                }
                instantiated_subclasses.entry(b).or_default().push(class);
                hops += 1;
                anc = self.a.classes.get(b).and_then(|ci| ci.base.as_deref());
            }
        }
        let mut seen_base_shape: HashSet<(&str, u32)> = HashSet::default();
        let mut seen_class_shape: HashSet<(&str, u32)> = HashSet::default();
        for sum in &self.a.sums {
            let classes: Vec<&String> = sum.members.iter().filter_map(|m| match m {
                Ty::Class(c) => Some(c),
                _ => None,
            }).collect();
            if classes.is_empty() {
                continue;
            }
            for member in &sum.members {
                let Ty::Shape(shape) = member else { continue };
                for base in &classes {
                    if !seen_base_shape.insert((base.as_str(), *shape)) {
                        continue;
                    }
                    if let Some(subs) = instantiated_subclasses.get(base.as_str()) {
                        for &class in subs {
                            if seen_class_shape.insert((class.as_str(), *shape)) {
                                relation.views(&Ty::Class(class.clone()), *shape, false);
                            }
                        }
                    }
                }
            }
        }
        // A constructible signature whose return type is an all-function
        // structural interface (e.g. `interface System { init?: (o) => void }`
        // written with arrow-function property syntax rather than method
        // syntax) needs a view when boxed class constructors can be unboxed
        // into it; otherwise the function adapter cannot wrap a constructed
        // class instance into the returned interface.
        if self.a.described.iter().any(|t| matches!(t, Ty::Fn(sig) if sig.construct)) {
            let mark_if_fn_interface = |ty: &Ty| {
                let check_shape = |shape: u32| {
                    let Some(sh) = self.a.shapes.get(shape as usize) else { return };
                    if sh.fields.is_empty()
                        || !sh.brands.is_empty()
                        || sh.null_proto
                        || sh.name.as_deref().is_some_and(|n| n.starts_with("@rec "))
                        || self.a.union_shapes.contains(&shape)
                        || !sh.fields.iter().any(|f| matches!(f.ty.inner(), Ty::Fn(_)))
                    {
                        return;
                    }
                    let owner = crate::mir::FieldOwner::Shape(shape);
                    if self.a.unions.iter().any(|u| u.members.iter().any(|(_, m)| *m == owner)) {
                        return;
                    }
                    self.viewed.borrow_mut().insert(shape);
                };
                match ty.inner() {
                    Ty::Shape(shape) => check_shape(*shape),
                    Ty::Sum(id) => {
                        if let Some(sum) = self.a.sums.get(*id as usize) {
                            for m in &sum.members {
                                if let Ty::Shape(shape) = m.inner() {
                                    check_shape(*shape);
                                }
                            }
                        }
                    }
                    _ => {}
                }
            };
            // Collect classes passed as arguments to constructible signatures
            // (e.g. `SystemConstructor`'s `renderer: Renderer` union of classes),
            // as well as positions typed `any`/`unknown` (e.g. `PipeConstructor`'s
            // `adaptor?: any`) that can receive any described class instance.
            let mut ctor_param_classes: Vec<Vec<Ty>> = Vec::new();
            let mut ctor_param_any: Vec<bool> = Vec::new();
            let mut record_ctor_target = |t: &Ty| {
                let Ty::Fn(sig) = t.inner() else { return };
                if !sig.construct {
                    return;
                }
                mark_if_fn_interface(&sig.ret);
                for (i, p) in sig.params.iter().enumerate() {
                    if ctor_param_classes.len() <= i {
                        ctor_param_classes.resize_with(i + 1, Vec::new);
                        ctor_param_any.resize(i + 1, false);
                    }
                    match p.inner() {
                        Ty::Any | Ty::Unknown => {
                            ctor_param_any[i] = true;
                        }
                        Ty::Class(c) => {
                            let cls = Ty::Class(c.clone());
                            if !ctor_param_classes[i].contains(&cls) {
                                ctor_param_classes[i].push(cls);
                            }
                        }
                        Ty::Sum(id) => {
                            if let Some(sum) = self.a.sums.get(*id as usize) {
                                for m in &sum.members {
                                    if let Ty::Class(c) = m.inner() {
                                        let cls = Ty::Class(c.clone());
                                        if !ctor_param_classes[i].contains(&cls) {
                                            ctor_param_classes[i].push(cls);
                                        }
                                    }
                                }
                            }
                        }
                        _ => {}
                    }
                }
            };
            for sh in &self.a.shapes {
                for f in &sh.fields {
                    record_ctor_target(&f.ty);
                }
            }
            for t in self.a.ty.values() {
                record_ctor_target(t);
            }
            for sig in self.a.fns.values() {
                for p in &sig.params {
                    record_ctor_target(p);
                }
                record_ctor_target(&sig.ret);
            }
            for ci in self.a.classes.values() {
                for f in &ci.fields {
                    record_ctor_target(&f.ty);
                }
                for g in ci.getters.values() {
                    record_ctor_target(&g.ret);
                }
                for m in ci.methods.values() {
                    for p in &m.params {
                        record_ctor_target(p);
                    }
                    record_ctor_target(&m.ret);
                }
            }
            let described_ctor_classes: Vec<Ty> = self
                .a
                .described
                .iter()
                .filter_map(|t| {
                    let Ty::Fn(sig) = t else { return None };
                    crate::infer::class_constructed(sig).map(Ty::Class)
                })
                .collect();
            // A boxed class constructor whose parameter is a structural
            // interface satisfied by a class passed through a constructible
            // target (e.g. `GlobalUniformSystem(renderer: GlobalUniformRenderer)`
            // invoked via `SystemConstructor(renderer: Renderer)`, or
            // `GraphicsPipe(renderer, adaptor: GraphicsAdaptor)` invoked via
            // `PipeConstructor(renderer, adaptor?: any)`) needs that parameter
            // shape to be a view so the class can cross into it.
            let has_js = self.graph.units.iter().any(|u| u.program.source_type.is_javascript());
            let mut js_rel = self.type_relation();
            js_rel.js_erased = has_js;
            for t in &self.a.described {
                let Ty::Fn(sig) = t else { continue };
                if !sig.construct {
                    continue;
                }
                for (i, sp) in sig.params.iter().enumerate() {
                    let Ty::Shape(shape) = sp.inner() else { continue };
                    let classes = ctor_param_classes.get(i).map(Vec::as_slice).unwrap_or(&[]);
                    let accepts_any = ctor_param_any.get(i).copied().unwrap_or(false);
                    if classes.is_empty() && !accepts_any {
                        continue;
                    }
                    let Some(sh) = self.a.shapes.get(*shape as usize) else { continue };
                    if sh.fields.is_empty()
                        || !sh.brands.is_empty()
                        || sh.null_proto
                        || sh.name.as_deref().is_some_and(|n| n.starts_with("@rec "))
                        || self.a.union_shapes.contains(shape)
                    {
                        continue;
                    }
                    let owner = crate::mir::FieldOwner::Shape(*shape);
                    if self.a.unions.iter().any(|u| u.members.iter().any(|(_, m)| *m == owner)) {
                        continue;
                    }
                    let mut matched = false;
                    for cls in classes {
                        if relation.views(cls, *shape, false)
                            || (has_js
                                && matches!(cls, Ty::Class(c) if crate::infer::class_rest_slot(&self.a, c).is_some())
                                && js_rel.views(cls, *shape, false))
                        {
                            matched = true;
                            break;
                        }
                    }
                    if !matched && accepts_any {
                        for cls in &described_ctor_classes {
                            if relation.views(cls, *shape, false) {
                                break;
                            }
                        }
                    }
                }
            }
        }
    }

    pub(super) fn viewed_closed(&self, raw_widened: &[(u32, u32)]) -> HashSet<u32> {
        let mut viewed: HashSet<u32> = self.viewed.borrow().clone();
        if viewed.is_empty() {
            return viewed;
        }
        // Not a record: the runtime lays one out and hands it over as the
        // fields themselves, so no value of one is ever a witness, which is
        // why `TypeRelation::views` refuses to make one a view. A type
        // literal spelling a record's fields with one of them optional is its
        // twin under another key, and closing over that pair read the
        // runtime's object as a witness and called through its first field.
        let is_eligible = |i: u32| {
            let shape = &self.a.shapes[i as usize];
            !shape.iface && !shape.name.as_deref().is_some_and(|name| name.starts_with("@rec "))
        };
        let rep = |of: u32| self.a.layout_twins[of as usize].first().copied().unwrap_or(of);
        let mut rev_rep: HashMap<u32, Vec<u32>> = HashMap::default();
        for &(wide, narrow) in raw_widened {
            rev_rep.entry(rep(wide)).or_default().push(rep(narrow));
        }
        let mut seen_rep: HashSet<u32> = HashSet::default();
        let mut widened_rep_done: HashSet<u32> = HashSet::default();
        let mut queue: Vec<u32> = Vec::with_capacity(viewed.len());
        for &v in &viewed {
            let r = rep(v);
            if seen_rep.insert(r) {
                queue.push(r);
            }
        }
        while let Some(r) = queue.pop() {
            for &member in self.a.layout_twins[r as usize].iter() {
                if is_eligible(member) {
                    viewed.insert(member);
                }
            }
            if let Some(narrows) = rev_rep.get(&r) {
                for &n_rep in narrows {
                    if widened_rep_done.insert(n_rep) {
                        for &narrow in self.a.layout_twins[n_rep as usize].iter() {
                            viewed.insert(narrow);
                        }
                        if seen_rep.insert(n_rep) {
                            queue.push(n_rep);
                        }
                    }
                }
            }
        }
        viewed
    }

    pub(super) fn widened_closed(&self) -> HashMap<u32, Arc<[u32]>> {
        let pairs: Vec<(u32, u32)> = self.widened.borrow().iter().copied().collect();
        if pairs.is_empty() {
            return HashMap::default();
        }
        let rep = |of: u32| self.a.layout_twins[of as usize].first().copied().unwrap_or(of);
        // Compute transitive closure on twin-class representatives first so
        // large equivalence classes share one `Arc<Vec<u32>>` instead of
        // duplicating O(|twins|^2) entries.
        let mut rep_out: HashMap<u32, HashSet<u32>> = HashMap::default();
        for (wide, narrow) in pairs {
            rep_out.entry(rep(narrow)).or_default().insert(rep(wide));
        }
        loop {
            let mut grew = false;
            let keys: Vec<u32> = rep_out.keys().copied().collect();
            for a in keys {
                let direct: Vec<u32> = rep_out[&a].iter().copied().collect();
                let mut more: Vec<u32> = Vec::new();
                for w in &direct {
                    if let Some(further) = rep_out.get(w) {
                        for &f in further {
                            if !rep_out[&a].contains(&f) {
                                more.push(f);
                            }
                        }
                    }
                }
                if !more.is_empty() {
                    grew = true;
                    rep_out.get_mut(&a).expect("key").extend(more);
                }
            }
            if !grew {
                break;
            }
        }
        let mut out: HashMap<u32, Arc<[u32]>> = HashMap::default();
        for (a_rep, w_reps) in rep_out {
            let mut expanded: Vec<u32> = Vec::new();
            for w_rep in w_reps {
                expanded.extend(self.a.layout_twins[w_rep as usize].iter().copied());
            }
            expanded.sort_unstable();
            expanded.dedup();
            let shared: Arc<[u32]> = Arc::from(expanded);
            for &a in self.a.layout_twins[a_rep as usize].iter() {
                out.insert(a, Arc::clone(&shared));
            }
        }
        out
    }

    pub(super) fn check_assign(&mut self, span: Span, got: &Ty, want: &Ty) {
        if self.probing && !self.unsettled.is_empty() {
            self.observe_iface_methods(got, want);
        }
        if !self.compatible(got, want) {
            if self.prepare_file_module_view(got, want, span) && self.compatible(got, want) {
                return;
            }
            if let (Ty::Class(a), Ty::Class(b)) = (got.inner(), want.inner())
                && self.a.class_origin.contains_key(a)
                && self.a.class_origin.get(a).map(|(g, _)| g) == self.a.class_origin.get(b).map(|(g, _)| g)
            {
                self.sync_abstract_generic_polymorphic();
                if self.compatible(got, want) {
                    return;
                }
            }
            if self.rebind_unpinned(got, want) {
                return;
            }
            // In untyped JS units (`.js`/`.mjs`/`.cjs`), `null` is routinely
            // written to pointer-typed slots (e.g. `this.parent = null` in
            // `destroy()` or `new ObservablePoint(null)`) where the paired
            // `.d.ts` omits `| null`. Perceus RC and `truthy()` handle NULL
            // pointers safely.
            if self.graph.unit(self.file).program.source_type.is_javascript()
                && *got == Ty::Null
                && want.inner().is_ptr()
            {
                return;
            }
            let (w, g) = (self.a.show(want).to_string(), self.a.show(got).to_string());
            // The same layout under a brand the value was not given, which is
            // what `tsc` says of it: the fields are not what is wrong.
            if self.rebrand(got, want)
                && let Ty::Shape(i) = want.inner()
                && let Some(b) = self.a.shapes[*i as usize].brands.first()
            {
                let b = self.a.show(b).to_string();
                self.err(
                    span,
                    format!("`{g}` provides no match for the signature `new (_: never): {b}` that `{w}` carries"),
                );
                return;
            }
            // Two layouts can render the same and be different: an interface
            // with a type parameter is a layout per instantiation, and both
            // carry the name it was declared with. Saying which field
            // disagrees is the only part of that a reader can act on.
            // A class value where a function type with properties is wanted,
            // naming a static of the class: the one way this is refused that
            // the two rendered types do not show.
            if let (Ty::Fn(g_sig), Ty::Fn(w_sig)) = (got.inner(), want.inner())
                && let Some(props) = w_sig.properties
                && let Some(field) = self.a.shapes[props as usize]
                    .fields
                    .iter()
                    .find(|f| crate::relation::static_named(&self.a, g_sig, &f.name))
            {
                self.err(
                    span,
                    format!(
                        "`{g}` read as `{w}` would answer its static `{}` through a property the \
                         closure does not carry; reading a class's statics through a function \
                         type is not built yet, so read it off the class",
                        field.name
                    ),
                );
                return;
            }
            if w == g
                && let Some(why) = self.first_disagreement(got, want)
            {
                self.err(span, format!("expected `{w}`, found another `{g}`: {why}"));
                return;
            }
            if let (Ty::Union(u), Ty::Union(v)) = (got.inner(), want.inner())
                && let Some(field) = self.held_differently(*u, *v)
            {
                self.err(
                    span,
                    format!(
                        "`{g}` into `{w}` is not built: `{field}` is held one way in a member of the \
                         first and another in the same member of the second, so the value would \
                         have to be copied, and a copy is not the object node hands over"
                    ),
                );
                return;
            }
            // One of node's modules where a structural type is wanted, and a
            // member it does not answer the way the type asks: the member and
            // the reason are what a reader can act on.
            if let (Ty::Module(crate::loader::Dep::Builtin(module)), Ty::Iface(i) | Ty::Shape(i)) =
                (got.inner(), want.inner())
                && let Some(why) = self.a.shapes[*i as usize]
                    .fields
                    .iter()
                    .find_map(|f| self.type_relation().module_lacks(module, *i, f))
            {
                self.err(span, format!("expected `{w}`, found `{g}`: {why}"));
                return;
            }
            if let (Ty::Module(crate::loader::Dep::File(file)), Ty::Iface(i) | Ty::Shape(i)) =
                (got.inner(), want.inner())
                && let Some(why) = self.a.shapes[*i as usize]
                    .fields
                    .iter()
                    .find_map(|f| self.type_relation().file_module_lacks(*file, *i, f))
            {
                self.err(span, format!("expected `{w}`, found `{g}`: {why}"));
                return;
            }
            // Two object types print a few members each and stop, so the one
            // that does not fit is named: it is what a reader can act on.
            if let Some(why) = self.member_out_of_place(got, want) {
                self.err(span, format!("expected `{w}`, found `{g}`: {why}"));
                return;
            }
            self.err(span, format!("expected `{w}`, found `{g}`"));
        }
    }

    /// Resolve exported members of any file module in `got` against the fields
    /// of a target structural shape or interface view in `want`, ensuring const
    /// bindings are typed and generic functions are instantiated for the field's
    /// signature before re-checking assignability.
    fn prepare_file_module_view(&mut self, got: &Ty, want: &Ty, span: Span) -> bool {
        let mut views: Vec<u32> = Vec::new();
        match want.inner() {
            Ty::Shape(v) | Ty::Iface(v) => views.push(*v),
            Ty::Sum(_) => {
                if let Some(members) = self.a.tagged_members(want.inner()) {
                    for m in members {
                        if let Ty::Shape(v) | Ty::Iface(v) = m.inner() {
                            views.push(*v);
                        }
                    }
                }
            }
            _ => {}
        }
        if views.is_empty() {
            return false;
        }
        let mut files: Vec<FileId> = Vec::new();
        match got.inner() {
            Ty::Module(Dep::File(f)) => files.push(*f),
            Ty::Sum(_) => {
                if let Some(members) = self.a.tagged_members(got.inner()) {
                    for m in members {
                        if let Ty::Module(Dep::File(f)) = m.inner() {
                            files.push(*f);
                        }
                    }
                }
            }
            _ => {}
        }
        if files.is_empty() {
            return false;
        }
        let mut changed = false;
        for view in views {
            let Some(fields) = self.a.shapes.get(view as usize).map(|s| s.fields.clone()) else {
                continue;
            };
            for &f in &files {
                for fld in &fields {
                    if self.a.file_module_members.contains_key(&(f, view, fld.name.clone())) {
                        continue;
                    }
                    self.reached(f, &fld.name, span);
                    if let Some((module, member)) = self.builtin_reexport(f, &fld.name) {
                        self.a.file_module_members.insert(
                            (f, view, fld.name.clone()),
                            crate::infer::FileModuleMember::Builtin(module, member),
                        );
                        changed = true;
                        continue;
                    }
                    let e = self.export_of(f, &fld.name);
                    if let Some(v) = e.var {
                        self.ensure_const_type(v);
                        self.a.file_module_members.insert(
                            (f, view, fld.name.clone()),
                            crate::infer::FileModuleMember::Var(v),
                        );
                        changed = true;
                    } else if let Some(k) = e.func {
                        self.a.file_module_members.insert(
                            (f, view, fld.name.clone()),
                            crate::infer::FileModuleMember::Func(k),
                        );
                        changed = true;
                    } else if let Some(g) = e.generic_fn {
                        let sentinel = NodeId::from_usize(0);
                        let prev = self.a.fn_value.remove(&(self.scope, sentinel));
                        let instantiated = self.generic_as_value(&g, sentinel, Some(&fld.ty));
                        let key = self.a.fn_value.remove(&(self.scope, sentinel));
                        if let Some(prev) = prev {
                            self.a.fn_value.insert((self.scope, sentinel), prev);
                        }
                        if instantiated.is_some()
                            && let Some(key) = key
                        {
                            self.a.file_module_members.insert(
                                (f, view, fld.name.clone()),
                                crate::infer::FileModuleMember::Func(key),
                            );
                            changed = true;
                        }
                    }
                }
            }
        }
        changed
    }

    /// The first member of an object type that keeps a value of another
    /// from being one: held at a type the member does not take, or missing
    /// where it is required. A member the target does not declare is no
    /// reason, an object being free to have more than its type names.
    fn member_out_of_place(&self, got: &Ty, want: &Ty) -> Option<String> {
        let (Ty::Shape(gi) | Ty::Iface(gi), Ty::Shape(wi) | Ty::Iface(wi)) = (got.inner(), want.inner()) else {
            return None;
        };
        let held = &self.a.shapes.get(*gi as usize)?.fields;
        let outer_key = (got.clone(), want.clone());
        let inner_key = (got.inner().clone(), want.inner().clone());
        let ins_outer = self.assuming.borrow_mut().insert(outer_key.clone());
        let ins_inner = inner_key != outer_key && self.assuming.borrow_mut().insert(inner_key.clone());
        let mut out = None;
        for member in &self.a.shapes.get(*wi as usize)?.fields {
            match held.iter().find(|h| h.name == member.name) {
                Some(h) if !self.compatible(&h.ty, &member.ty) => {
                    let mut path = vec![format!("`{}`", member.name)];
                    let why = self.why_not(&h.ty, &member.ty, &mut path, 1).unwrap_or_else(|| {
                        format!("is a `{}` where a `{}` is wanted", self.a.show(&h.ty), self.a.show(&member.ty))
                    });
                    out = Some(format!("{} {why}", path.join("")));
                    break;
                }
                None if !member.may_be_absent() && !member.optional => {
                    out = Some(format!("`{}` is missing", member.name));
                    break;
                }
                _ => {}
            }
        }
        if ins_inner {
            self.assuming.borrow_mut().remove(&inner_key);
        }
        if ins_outer {
            self.assuming.borrow_mut().remove(&outer_key);
        }
        out
    }

    /// The field a member of one discriminated union holds at a type the
    /// same member of another takes, and not in the same representation:
    /// `v: undefined` against `v: unknown`, where every other member fits.
    fn held_differently(&self, u: u32, v: u32) -> Option<String> {
        let (from, to) = (self.a.unions.get(u as usize)?, self.a.unions.get(v as usize)?);
        if from.tag != to.tag {
            return None;
        }
        let mut differs = None;
        for (lit, member) in &from.members {
            let target = to.member_of(lit)?;
            if *member == target {
                continue;
            }
            let (FieldOwner::Shape(a), FieldOwner::Shape(b)) = (member, &target) else { return None };
            let (fa, fb) = (&self.a.shapes[*a as usize].fields, &self.a.shapes[*b as usize].fields);
            if fa.len() != fb.len() {
                return None;
            }
            for (x, y) in fa.iter().zip(fb) {
                if x.name != y.name || !self.compatible(&x.ty, &y.ty) {
                    return None;
                }
                if x.ty.widen_lits() != y.ty.widen_lits() && differs.is_none() {
                    differs = Some(x.name.clone());
                }
            }
        }
        differs
    }

    /// The path to the first thing two types disagree about, rendered.
    ///
    /// Two layouts can render the same and be different, an interface with a
    /// type parameter being a layout per instantiation, and the disagreement
    /// is often several fields down. Naming the path is the only part of that
    /// a reader can act on.
    /// Whether a type argument satisfies a type parameter's bound.
    ///
    /// Not `compatible`, and the difference is the whole reason this exists: a
    /// constraint's body is monomorphised on the type that arrives, so the
    /// bound asks for a *shape* and never for a slot the pointer can be reused
    /// in. `string` satisfies `{ length: number }` and no `string` may sit in
    /// a slot declared that way; `("a" | "b")[]` satisfies `string[]` and
    /// assigning one would let a `string` be written into it.
    ///
    /// Deliberately three rules and not a second type checker. Each is a
    /// probe in `tests/types/`: `unknown` asks for nothing, an array's
    /// bound is its element's, and a structural bound is the members the
    /// receiver has, wherever those come from. A receiver whose members are
    /// the table's answers from the table, which is what makes `len("abc")`
    /// work without `string` having a layout at all.
    pub(super) fn satisfies_bound(&mut self, got: &Ty, want: &Ty, d: u32) -> bool {
        if d == 0 && self.probing && !self.unsettled.is_empty() {
            self.observe_iface_methods(got, want);
        }
        // Deep enough is an answer of yes: a bound that recurses further than
        // this is one nothing in the tree writes, and a false rejection is
        // worse than a check that stops.
        if d > 6 || self.compatible(got, want) {
            return true;
        }
        match (got.inner(), want.inner()) {
            // `unknown` and the table's `_` ask for nothing. `Boxed<any>` is
            // what reaches here, `any` being an `unknown` said honestly.
            (_, Ty::Unknown | Ty::Void) => true,
            // An array's bound is its element's, which is TypeScript's own
            // rule for one and is unsound for a slot and not for a bound.
            (Ty::Array(g), Ty::Array(w)) => self.satisfies_bound(g, w, d + 1),
            // A tuple's bound is an array's over each of its positions:
            // `readonly []` is what a schema with no type parameters writes
            // where the bound says `ReadonlyArray<Constraint>`.
            (Ty::Tuple(items), Ty::Array(w)) => items.iter().all(|t| self.satisfies_bound(t, w, d + 1)),
            // A record's bound is its value's, on every field a layout
            // brings: `Fields extends Record<PropertyKey, Constraint>` asks
            // that each schema in the literal have `Constraint`'s members,
            // which as a slot it never could, `Constraint` being a subset of
            // every schema's layout and a prefix of none.
            (Ty::Shape(gi), Ty::Dict(w)) => {
                let Some(sh) = self.a.shapes.get(*gi as usize).cloned() else { return false };
                sh.fields.iter().all(|f| self.satisfies_bound(&f.ty, w, d + 1))
            }
            (Ty::Class(_) | Ty::Iface(_), Ty::Dict(w))
                if matches!(**w, Ty::Any | Ty::Unknown) =>
            {
                true
            }
            (Ty::Dict(g), Ty::Dict(w)) => self.satisfies_bound(g, w, d + 1),
            (Ty::Module(crate::loader::Dep::Builtin(name)), Ty::Fn(b)) if b.construct => {
                let Some(inst) = crate::ty::builtin_ctor_instance(name) else {
                    return false;
                };
                if !self.satisfies_bound(&inst, &b.ret, d + 1) {
                    return false;
                }
                if let Some(props) = b.properties {
                    let fields = self.a.shapes[props as usize].fields.clone();
                    return fields.iter().all(|f| {
                        f.optional
                            || f.ty.is_opt()
                            || f.ty == Ty::Unknown
                            || (f.name == "prototype" && self.satisfies_bound(&inst, &f.ty, d + 1))
                            || crate::api::find(name, &f.name).is_some()
                            || crate::api::property(name, &f.name).is_some()
                    });
                }
                true
            }
            // A union meets a bound where every member does, and a bound that
            // is a union is met by any of its members: `SchemaAST.Union<X>`
            // satisfies `AST` through the `Union<AST>` in it, the two being
            // two instantiations of one interface and neither the other's
            // slot. `tsc`'s rule for both, and unsound only for a slot.
            // A method meets a method's bound where each position does,
            // either way round, which is how `compatible` already reads a
            // method, and where the answer does: two instantiations of one
            // interface disagree about `getParser` only in what `A` is.
            (Ty::Fn(a), Ty::Fn(b)) => {
                // A class meets a bound's properties with its statics, the
                // instance being compiled for exactly this class.
                let statics_meet = match (crate::infer::expr::class_constructed(a), b.properties) {
                    (Some(class), Some(props)) => {
                        let fields = self.a.shapes[props as usize].fields.clone();
                        fields.iter().all(|f| {
                            if a.construct && f.name == "prototype" && self.compatible(&a.ret, &f.ty) {
                                return true;
                            }
                            if a.construct
                                && (crate::api::find(&class, &f.name).is_some()
                                    || crate::api::property(&class, &f.name).is_some())
                            {
                                return true;
                            }
                            let have = match self.a.static_member(&class, &f.name) {
                                Some(crate::infer::StaticMember::Field(_, sf)) => Some(sf.ty),
                                Some(crate::infer::StaticMember::Getter(g)) => Some(g.ret),
                                Some(crate::infer::StaticMember::Method(key)) => {
                                    self.a.fns.get(&key).map(|s| Ty::Fn(Arc::new(s.as_value())))
                                }
                                None => None,
                            };
                            match have {
                                Some(t) => self.satisfies_bound(&t, &f.ty, d + 1),
                                None => f.ty.is_opt() || f.ty == Ty::Unknown,
                            }
                        })
                    }
                    _ => true,
                };
                statics_meet
                    && a.invocation_assignable_to(b)
                    && (0..a.positional_count().max(b.positional_count())).all(|i| {
                        match (a.argument_type(i), b.argument_type(i)) {
                            (Some(x), Some(y)) => {
                                self.satisfies_bound(&x, &y, d + 1) || self.satisfies_bound(&y, &x, d + 1)
                            }
                            _ => true,
                        }
                    })
                    && (b.ret == Ty::Void || self.satisfies_bound(&a.ret, &b.ret, d + 1))
            }
            (Ty::Union(_) | Ty::Sum(_), _) => {
                let Some(members) = self.union_members(got.inner()) else { return false };
                members.iter().all(|m| self.satisfies_bound(m, want, d + 1))
            }
            (_, Ty::Union(_) | Ty::Sum(_)) => {
                let Some(members) = self.union_members(want.inner()) else { return false };
                members.iter().any(|m| self.satisfies_bound(got, m, d + 1))
            }
            // A stream is an async iterable, which is what `for await` over
            // one already is: it goes through the lowering written for an
            // async generator, unchanged, because from the loop's side the two
            // are the same pair. Assignable it is not, and must not be: a slot
            // declared `AsyncIterable<T>` holding a stream would be
            // released through a generator's destructor. A bound has no slot.
            (
                Ty::ReadableStream(g)
                | Ty::Gen(g, ..)
                | Ty::AsyncGen(g),
                Ty::AsyncGen(w),
            ) => self.satisfies_bound(g, w, d + 1),
            // A class or structural type whose `[Symbol.asyncIterator]` hands
            // over `T`s is an `AsyncIterable<T>` to a bound, a `Readable` among
            // them.
            (Ty::Class(_) | Ty::Shape(_) | Ty::Iface(_), Ty::AsyncGen(w)) => {
                if let Ty::Class(c) = got.inner()
                    && let Some((_, e)) = self.a.iterator_method(c, true)
                {
                    return self.satisfies_bound(&e, w, d + 1);
                }
                let Some(iter_ty) = self.a.async_iterator_of(got) else { return false };
                let elem = match iter_ty.inner() {
                    Ty::AsyncGen(e) => Some((**e).clone()),
                    Ty::Class(it) => self.a.protocol_element(it, true),
                    Ty::Shape(i) | Ty::Iface(i) => self
                        .a
                        .shapes
                        .get(*i as usize)
                        .and_then(|s| s.field("next"))
                        .and_then(|(_, f)| match f.ty.inner() {
                            Ty::Fn(f) if f.min_args == 0 => match f.ret.inner() {
                                Ty::Promise(r) | Ty::Awaitable(r) => self.a.iterator_result_value(r),
                                _ => None,
                            },
                            _ => None,
                        }),
                    _ => None,
                };
                elem.is_some_and(|e| self.satisfies_bound(&e, w, d + 1))
            }
            // `Iterable<T>` is what a generator's type is spelled as here, and
            // as a bound it asks only that the value be walked for `T`s:
            // `S extends Iterable<unknown>` handed an array, a `Set` or a
            // string. No slot is declared, so nothing is held as a generator.
            (_, Ty::Gen(w, ..)) => match self.sync_iterable_elem(got) {
                Some(e) => self.satisfies_bound(&e, w, d + 1),
                None => false,
            },
            // Two instantiations of the same generic class (or a subclass of
            // one) satisfy a generic bound when every field of the bound class
            // is satisfied, without requiring matching `polymorphic` flags.
            (Ty::Class(g), Ty::Class(w)) => {
                if let Some((wo, _)) = self.a.class_origin.get(w).cloned() {
                    let same_origin = {
                        let mut cur = Some(g.clone());
                        let mut hit = false;
                        while let Some(c) = cur {
                            if self.a.class_origin.get(&c).is_some_and(|(go, _)| *go == wo) {
                                hit = true;
                                break;
                            }
                            cur = self.a.classes.get(&c).and_then(|ci| ci.base.clone());
                        }
                        hit
                    };
                    if same_origin
                        && let (Some(gi), Some(wi)) =
                            (self.a.classes.get(g).cloned(), self.a.classes.get(w).cloned())
                    {
                        return wi.fields.iter().all(|wf| {
                            gi.field(&wf.name)
                                .is_some_and(|(_, gf)| self.satisfies_bound(&gf.ty, &wf.ty, d + 1))
                        });
                    }
                }
                false
            }
            (_, Ty::Shape(wi) | Ty::Iface(wi)) => {
                let Some(sh) = self.a.shapes.get(*wi as usize).cloned() else { return false };
                sh.fields.iter().all(|f| match self.member_for_bound(got, &f.name) {
                    Some(t) => self.satisfies_bound(&t, &f.ty, d + 1),
                    None => f.ty.is_opt(),
                })
            }
            _ => false,
        }
    }

    /// The members of a discriminated union or a sum, as types.
    pub(super) fn union_members(&self, t: &Ty) -> Option<Vec<Ty>> {
        match t {
            Ty::Union(u) => Some(
                self.a.unions.get(*u as usize)?.members.iter().map(|(_, o)| self.a.member_ty(o)).collect(),
            ),
            other => self.a.tagged_members(other),
        }
    }

    /// The type of one member of a receiver, for a structural bound.
    ///
    /// The same walk a property read makes, which is what makes `string`
    /// satisfy `{ length: number }`: `length` is an arm in `tc_member_of` and
    /// not a row in the table, and a second copy of that rule here is the one
    /// thing this must not be. Quietly, because a bound asking for a member
    /// the receiver has not got is an answer of no rather than an error the
    /// caller wrote.
    fn member_for_bound(&mut self, got: &Ty, name: &str) -> Option<Ty> {
        let quiet = std::mem::replace(&mut self.quiet, true);
        let t = self.tc_member_of(got.clone(), name, Span::default());
        let out = if t != Ty::Error && t != Ty::Void {
            Some(t)
        } else {
            let recv = Self::member_receiver(&self.a, got.inner().widen_lits(), name);
            crate::api::method(&recv, name).map(|m| {
                let mut sig = self.api_signature(m, &recv, Span::default());
                if m.ret_from.is_some() {
                    if sig.ret == Ty::Void {
                        sig.ret = Ty::Unknown;
                    }
                    for p in &mut sig.params {
                        if let Ty::Fn(f) = p
                            && f.ret == Ty::Void
                        {
                            let mut erased = (**f).clone();
                            erased.ret = Ty::Unknown;
                            *p = Ty::Fn(Arc::new(erased));
                        }
                    }
                }
                Ty::Fn(Arc::new(crate::ty::FnTy::with_rest(
                    sig.params,
                    sig.ret,
                    sig.min,
                    false,
                )))
            })
        };
        self.quiet = quiet;
        out
    }

    fn first_disagreement(&self, got: &Ty, want: &Ty) -> Option<String> {
        let mut path = Vec::new();
        let reason = self.why_not(got, want, &mut path, 0)?;
        if path.is_empty() {
            return Some(reason);
        }
        Some(format!("{} {reason}", path.join("")))
    }

    fn why_not(
        &self,
        got: &Ty,
        want: &Ty,
        path: &mut Vec<String>,
        d: u32,
    ) -> Option<String> {
        if d > 6 {
            return None;
        }
        let plain = |me: &Self| {
            let (a, b) = (me.a.show(got), me.a.show(want));
            format!("is a `{a}` where a `{b}` is wanted")
        };
        match (got.inner(), want.inner()) {
            (Ty::Shape(gi) | Ty::Iface(gi), Ty::Shape(wi) | Ty::Iface(wi)) => {
                let gf = self.a.shapes.get(*gi as usize)?.fields.clone();
                let wf = self.a.shapes.get(*wi as usize)?.fields.clone();
                let outer_key = (got.clone(), want.clone());
                let inner_key = (got.inner().clone(), want.inner().clone());
                let ins_outer = self.assuming.borrow_mut().insert(outer_key.clone());
                let ins_inner = inner_key != outer_key && self.assuming.borrow_mut().insert(inner_key.clone());
                let mut out = None;
                for f in &wf {
                    match gf.iter().find(|h| h.name == f.name) {
                        Some(h) if !self.compatible(&h.ty, &f.ty) => {
                            path.push(format!(".{}", f.name));
                            out = Some(
                                self.why_not(&h.ty, &f.ty, path, d + 1)
                                    .unwrap_or_else(|| {
                                        let (a, b) =
                                            (self.a.show(&h.ty), self.a.show(&f.ty));
                                        format!("is a `{a}` where a `{b}` is wanted")
                                    }),
                            );
                            break;
                        }
                        None if !f.ty.is_opt() => {
                            path.push(format!(".{}", f.name));
                            out = Some("is missing".to_string());
                            break;
                        }
                        _ => {}
                    }
                }
                if out.is_none() && !matches!(want.inner(), Ty::Iface(_)) {
                    for h in &gf {
                        if !wf.iter().any(|f| f.name == h.name) {
                            path.push(format!(".{}", h.name));
                            out = Some("is not a property there".to_string());
                            break;
                        }
                    }
                }
                if out.is_none() {
                    let rel = self.type_relation();
                    for f in &wf {
                        if let Some(h) = gf.iter().find(|h| h.name == f.name)
                            && !rel.same_slot(&h.ty, &f.ty)
                        {
                            path.push(format!(".{}", f.name));
                            let (a, b) = (self.a.show(&h.ty), self.a.show(&f.ty));
                            out = Some(format!("holds `{a}` where `{b}` is laid out"));
                            break;
                        }
                    }
                }
                if ins_inner {
                    self.assuming.borrow_mut().remove(&inner_key);
                }
                if ins_outer {
                    self.assuming.borrow_mut().remove(&outer_key);
                }
                out
            }
            (Ty::Fn(a), Ty::Fn(b)) => {
                for (i, (x, y)) in a.params.iter().zip(&b.params).enumerate() {
                    if !self.compatible(x, y) && !self.compatible(y, x) {
                        path.push(format!("'s argument {}", i + 1));
                        return Some(
                            self.why_not(x, y, path, d + 1).unwrap_or_else(|| {
                                let (p, q) = (self.a.show(x), self.a.show(y));
                                format!("is a `{p}` where a `{q}` is wanted")
                            }),
                        );
                    }
                }
                if !self.compatible(&a.ret, &b.ret) {
                    path.push("'s result".to_string());
                    return Some(self.why_not(&a.ret, &b.ret, path, d + 1).unwrap_or_else(
                        || {
                            let (p, q) = (self.a.show(&a.ret), self.a.show(&b.ret));
                            format!("is a `{p}` where a `{q}` is wanted")
                        },
                    ));
                }
                None
            }
            (Ty::Union(gu), Ty::Union(wu)) if gu != wu => {
                let ginfo = self.a.unions.get(*gu as usize)?.clone();
                let winfo = self.a.unions.get(*wu as usize)?.clone();
                for (lit, gm) in &ginfo.members {
                    let gty = self.a.member_ty(gm);
                    match winfo.member_of(lit) {
                        Some(wm) => {
                            let wty = self.a.member_ty(&wm);
                            if !self.compatible(&gty, &wty) {
                                path.push(format!("<{lit}>"));
                                return Some(self.why_not(&gty, &wty, path, d + 1).unwrap_or_else(|| {
                                    let (p, q) = (self.a.show(&gty), self.a.show(&wty));
                                    format!("is a `{p}` where a `{q}` is wanted")
                                }));
                            }
                        }
                        None => {
                            return Some(format!("variant `{lit}` is not in the target union"));
                        }
                    }
                }
                None
            }
            _ if !self.compatible(got, want) => Some(plain(self)),
            _ => None,
        }
    }

    /// A type an exception can carry, which a `catch` binding sees as an
    /// `unknown`.
    ///
    /// Recorded the way a widening is, because it becomes the same box: the
    /// difference is only where it is built. `ts_current_exc_unknown` reads the
    /// id out of the value's counting operations, and a type nobody recorded
    /// has none, so the box would carry -1 and `typeof` would answer for a
    /// type this program never named.
    pub(super) fn throwable(&mut self, ty: &Ty) {
        if self.quiet || self.probing || self.speculative {
            return;
        }
        let t = ty.inner();
        if crate::ty::boxable(t) {
            self.boxed.borrow_mut().insert(t.clone());
        }
    }

    /// Whether the program reads a property of a value under an `unknown` by
    /// a name it only has as it runs.
    pub(super) fn reads_described(&self) -> bool {
        self.a.dynamic_prototypes.load(std::sync::atomic::Ordering::Relaxed) || !self.a.indexed_reads.is_empty() || !self.a.any_reads.is_empty() || !self.a.described_reads.is_empty()
    }

    /// Every type a value under an `unknown` may be, each with what its
    /// properties may be in turn.
    ///
    /// A value under an `unknown` is asked for its properties as the program
    /// runs, by a read of a name its type does not declare or by a walk over
    /// what it has, and each of those answers an `unknown`: so a layout that
    /// is described has properties that are, all the way down. Asked only
    /// where the program makes such a read, because a described type is a
    /// table and the code that reads it, and most programs name every
    /// property they read.
    pub(super) fn boxed_types(&self) -> Vec<Ty> {
        // Always, and not only where a read by name of an `unknown` is in the
        // program: a read of one into a layout goes through the record of a
        // boxed layout's or instance's fields, and each field is then an
        // `unknown` read back at the layout's type.
        let mut wider_by_narrow: HashMap<u32, Vec<u32>> = HashMap::default();
        let mut wider_len = usize::MAX;
        let sync_wider = |map: &mut HashMap<u32, Vec<u32>>, last_len: &mut usize| {
            let w = self.widened.borrow();
            if w.len() != *last_len {
                map.clear();
                for &(wide, narrow) in w.iter() {
                    map.entry(narrow).or_default().push(wide);
                }
                *last_len = w.len();
            }
        };
        {
            let mut visited = std::collections::BTreeSet::new();
            loop {
                let pending: Vec<_> = self.boxed.borrow().difference(&visited).cloned().collect();
                if pending.is_empty() { break; }
                sync_wider(&mut wider_by_narrow, &mut wider_len);
                for ty in pending {
                    if let Ty::Shape(shape) = ty.inner() {
                        // The layout, and each wider one a slot of it may
                        // be holding, whose own properties are the ones a
                        // read by name finds there.
                        sync_wider(&mut wider_by_narrow, &mut wider_len);
                        for layout in std::iter::once(*shape)
                            .chain(wider_by_narrow.get(shape).into_iter().flatten().copied())
                        {
                            for field in &self.a.shapes[layout as usize].fields {
                                self.compatible(&field.ty, &Ty::Unknown);
                            }
                        }
                    }
                    // A class's instance is read by name the same way, its
                    // own fields through the record of them, so what each
                    // field holds is boxed with it.
                    if let Ty::Class(c) = ty.inner() {
                        let fields: Vec<Ty> = self.a.enumerable_fields(ty.inner()).unwrap_or_default().into_iter().map(|f| f.ty).collect();
                        for field in fields {
                            self.compatible(&field, &Ty::Unknown);
                        }
                        if self
                            .class_sources
                            .get(c)
                            .is_some_and(|(f, _, _)| self.graph.unit(*f).program.source_type.is_javascript())
                            && let Some(info) = self.a.classes.get(c)
                        {
                            let getter_rets: Vec<Ty> = info.getters.values().map(|s| s.ret.clone()).collect();
                            for ret in getter_rets {
                                self.compatible(&ret, &Ty::Unknown);
                            }
                            let promise_rets: Vec<Ty> = info
                                .methods
                                .values()
                                .map(|s| s.call_result())
                                .filter(|r| matches!(r.inner(), Ty::Promise(_)))
                                .collect();
                            for ret in promise_rets {
                                self.compatible(&ret, &Ty::Unknown);
                            }
                        }
                    }
                    // A class constructor boxed into `unknown` answers reads of
                    // its static fields and getters, so their types are boxed
                    // with it (e.g. `ext.extension` -> `{ ...metadata }`).
                    if let Ty::Fn(sig) = ty.inner()
                        && let Some(class) = crate::infer::class_constructed(sig)
                    {
                        self.compatible(&Ty::Class(class.clone()), &Ty::Unknown);
                        let mut cur = Some(class);
                        while let Some(c) = cur {
                            let Some(info) = self.a.classes.get(&c) else { break };
                            let static_tys: Vec<Ty> = info
                                .statics
                                .iter()
                                .filter(|f| !f.name.starts_with('#') && !f.name.starts_with("@@"))
                                .map(|f| f.ty.clone())
                                .chain(info.static_getters.values().filter_map(|k| self.a.fns.get(k).map(|s| s.ret.clone())))
                                .collect();
                            let base = info.base.clone();
                            for st in static_tys {
                                self.compatible(&st, &Ty::Unknown);
                            }
                            cur = base;
                        }
                    }
                    visited.insert(ty);
                }
            }
        }
        // A view boxed is its witness erased, and that boxes the value
        // behind it: every layout a value of was written into the view.
        // A wider layout held in a narrower one's slot is behind it the same
        // way, the prefix rule's pairs being (wider, narrower).
        let mut sources_by_to: HashMap<u32, Vec<u32>> = HashMap::default();
        for &(from, to) in self.a.view_sources.read().unwrap().iter() {
            sources_by_to.entry(to).or_default().push(from);
        }
        for &(from, to) in self.asserted_views.borrow().iter() {
            sources_by_to.entry(to).or_default().push(from);
        }
        for &(from, to) in self.widened.borrow().iter() {
            sources_by_to.entry(to).or_default().push(from);
        }
        // A view a boxed layout holds in a field is boxed with it: the
        // layout's copy for a message copies the value behind that view by
        // the walk the box of its type has. Views are laid over the types
        // after this, so one is a layout the relation made a view of.
        fn views_in(t: &Ty, viewed: &HashSet<u32>, out: &mut Vec<u32>) {
            match t.inner() {
                Ty::Iface(v) => out.push(*v),
                Ty::Shape(v) if viewed.contains(v) => out.push(*v),
                Ty::Array(e) | Ty::Dict(e) => views_in(e, viewed, out),
                Ty::Tuple(items) => items.iter().for_each(|i| views_in(i, viewed, out)),
                _ => {}
            }
        }
        fn layouts_in(t: &Ty, out: &mut Vec<u32>) {
            match t.inner() {
                Ty::Shape(i) | Ty::Iface(i) => out.push(*i),
                Ty::Array(e) | Ty::Dict(e) => layouts_in(e, out),
                Ty::Tuple(items) => items.iter().for_each(|i| layouts_in(i, out)),
                _ => {}
            }
        }
        {
            let viewed = self.viewed.borrow();
            let mut cloned_views: Vec<u32> = Vec::new();
            {
                let mut walked: HashSet<u32> = HashSet::default();
                let mut queue: Vec<Ty> = self.cloned.borrow().clone();
                let mut layouts = Vec::new();
                while let Some(t) = queue.pop() {
                    views_in(&t, &viewed, &mut cloned_views);
                    layouts.clear();
                    layouts_in(&t, &mut layouts);
                    for &i in &layouts {
                        if !walked.insert(i) {
                            continue;
                        }
                        queue.extend(self.a.shapes[i as usize].fields.iter().map(|f| f.ty.clone()));
                    }
                }
            }
            let mut boxed = self.boxed.borrow_mut();
            let mut processed: HashSet<u32> = HashSet::default();
            let mut queue: Vec<u32> = Vec::new();
            for t in boxed.iter() {
                if let Ty::Shape(i) | Ty::Iface(i) = t
                    && processed.insert(*i)
                {
                    queue.push(*i);
                }
            }
            for v in cloned_views {
                if !boxed.contains(&Ty::Iface(v)) && !boxed.contains(&Ty::Shape(v)) {
                    boxed.insert(Ty::Iface(v));
                    if !self.a.shapes[v as usize].iface {
                        boxed.insert(Ty::Shape(v));
                    }
                    if processed.insert(v) {
                        queue.push(v);
                    }
                }
            }
            let mut found_views: Vec<u32> = Vec::new();
            while let Some(i) = queue.pop() {
                found_views.clear();
                for f in &self.a.shapes[i as usize].fields {
                    views_in(&f.ty, &viewed, &mut found_views);
                }
                for &v in &found_views {
                    if !boxed.contains(&Ty::Iface(v)) && !boxed.contains(&Ty::Shape(v)) {
                        boxed.insert(Ty::Iface(v));
                        if !self.a.shapes[v as usize].iface {
                            boxed.insert(Ty::Shape(v));
                        }
                        if processed.insert(v) {
                            queue.push(v);
                        }
                    }
                }
                if let Some(froms) = sources_by_to.get(&i) {
                    for &from in froms {
                        boxed.insert(Ty::Shape(from));
                        if processed.insert(from) {
                            queue.push(from);
                        }
                    }
                }
            }
        }
        // And every class an instance of went into a boxed view.
        let classes: Vec<String> = {
            let boxed = self.boxed.borrow();
            self.a.view_classes.read().unwrap().iter()
                .filter(|(_, to)| boxed.contains(&Ty::Shape(*to)) || boxed.contains(&Ty::Iface(*to)))
                .map(|(class, _)| class.clone())
                .collect()
        };
        self.boxed.borrow_mut().extend(classes.into_iter().map(Ty::Class));
        // Close over fields of shapes and classes uncovered behind boxed views
        // so dynamic `view_property_get` / `view_index_get` reads find their
        // nested properties in `Analysis::described`.
        {
            let mut visited = std::collections::BTreeSet::new();
            loop {
                let pending: Vec<_> = self.boxed.borrow().difference(&visited).cloned().collect();
                if pending.is_empty() { break; }
                sync_wider(&mut wider_by_narrow, &mut wider_len);
                for ty in pending {
                    if let Ty::Shape(shape) = ty.inner() {
                        sync_wider(&mut wider_by_narrow, &mut wider_len);
                        for layout in std::iter::once(*shape)
                            .chain(wider_by_narrow.get(shape).into_iter().flatten().copied())
                        {
                            for field in &self.a.shapes[layout as usize].fields {
                                self.compatible(&field.ty, &Ty::Unknown);
                            }
                        }
                    }
                    if let Ty::Class(_) = ty.inner() {
                        let fields: Vec<Ty> = self.a.enumerable_fields(ty.inner()).unwrap_or_default().into_iter().map(|f| f.ty).collect();
                        for field in fields {
                            self.compatible(&field, &Ty::Unknown);
                        }
                    }
                    visited.insert(ty);
                }
            }
        }
        self.boxed.borrow().iter().cloned().collect()
    }

    /// Whether `using` can take a value of this type.
    ///
    /// A class that declares `[Symbol.dispose]()`, or one of the two values the
    /// specification lets through and disposes nothing of. An option of either
    /// is both: the absent case is the second and the present case the first,
    /// which is what `using r = maybeOpen()` is.
    pub(super) fn disposable(&self, ty: &Ty) -> bool {
        match ty.inner() {
            Ty::Null | Ty::Undef | Ty::Error | Ty::Never => true,
            Ty::Class(c) => self
                .a
                .classes
                .get(c)
                .is_some_and(|ci| ci.methods.contains_key(crate::infer::DISPOSE)),
            _ => false,
        }
    }

    pub(super) fn tc_stmt(&mut self, stmt: &'a Statement<'a>) {
        match stmt {
            Statement::VariableDeclaration(decl) => self.tc_var_decl(decl),
            Statement::ExpressionStatement(e) => {
                if crate::loader::side_effect_import(&e.expression) { return; }
                self.tc_expr(&e.expression, None);
            }
            Statement::ReturnStatement(r) => {
                if self.return_collect.as_ref().is_some_and(|(owner, _, _)| *owner == self.cur_fn) {
                    let context = self.return_collect.as_ref().and_then(|(_, _, c)| c.clone());
                    let found = match &r.argument {
                        Some(e) => {
                            let got = self.tc_expr(e, context.as_ref());
                            // A promise returned out of an `async` body is
                            // adopted, so what it settles with is what the
                            // body answers.
                            let got = match &got {
                                Ty::Promise(settles) if self.in_async && self.yield_ty.is_none() => (**settles).clone(),
                                _ if self.in_async && self.yield_ty.is_none() => {
                                    self.awaited_union(&got, e.span()).unwrap_or(got)
                                }
                                _ => got,
                            };
                            (false, got)
                        }
                        None => (true, Ty::Void),
                    };
                    if let Some((_, all, _)) = &mut self.return_collect {
                        all.push(found);
                    }
                    return;
                }
                let want = self.cur_ret();
                match (&r.argument, want) {
                    (None, Ty::Void | Ty::Unknown | Ty::Any) => {}
                    // A declared return that admits the absence is one a bare
                    // `return` answers: `void | Promise<void>` is what a
                    // handler is declared with and returning nothing is how
                    // it leaves early.
                    (None, ref t) if voidable_ret(t) => {}
                    (None, t) => self.err(r.span, format!("expected a `{}` return value", self.a.show(&t))),
                    (Some(e), Ty::Void) => {
                        let got = self.tc_expr(e, None);
                        // `return log(x)` where `log` is itself void is a
                        // statement and an exit, which `tsc` takes: the value
                        // is `undefined` either way. Also accept expressions
                        // whose lowered type is `unknown` (from `any` or an
                        // erased interface generic) when the check stage types
                        // them as `void`, `undefined`, `any`, or `never`.
                        let checked_voidable = matches!(got.inner(), Ty::Unknown)
                            && self.checked_type(e.node_id()).is_some_and(|t| {
                                let Some(checked) = self.checked.as_deref_mut() else {
                                    return false;
                                };
                                let c = &mut checked.checker;
                                let is_void_atom = |v: &checker::TypeView| {
                                    matches!(
                                        v,
                                        checker::TypeView::Void
                                            | checker::TypeView::Undefined
                                            | checker::TypeView::Any
                                            | checker::TypeView::Never
                                    )
                                };
                                match c.view(t) {
                                    checker::TypeView::Union(parts) if !parts.is_empty() => {
                                        parts.into_iter().all(|p| is_void_atom(&c.view(p)))
                                    }
                                    other => is_void_atom(&other),
                                }
                            });
                        if matches!(got.inner(), Ty::Void | Ty::Undef | Ty::Any | Ty::Never | Ty::Error)
                            || checked_voidable
                        {
                        } else if self.yield_ty.is_none() && self.in_async && matches!(&got, Ty::Promise(settles) if matches!(settles.inner(), Ty::Void | Ty::Undef)) {
                            // `return work()` out of an `async` body that
                            // answers nothing: its promise adopts `work`'s.
                        } else if self.yield_ty.is_some() && self.in_async {
                            self.err(
                                r.span,
                                "an async generator's `return` value needs the second type parameter of `AsyncGenerator`, which nothing here carries",
                            );
                        } else {
                            self.err(r.span, "this function returns void");
                        }
                    }
                    (Some(e), t) => {
                        let got = self.tc_expr(e, Some(&t));
                        // `return somePromise` inside an `async` function:
                        // the promise the caller holds adopts it once the
                        // body has left, which `Builder::return_adopting`
                        // builds.
                        if self.in_async && self.yield_ty.is_none() && self.adopted_return(&got, &t) {
                        } else if !(self.ret_hinted && t == Ty::Bool) {
                            // A declared result that holds what is returned at
                            // other layouts is read as what is returned.
                            if !self.in_async
                                && self.yield_ty.is_none()
                                && let Some(annotation) = self.enclosing_return_annotation(r.node_id())
                            {
                                // A tuple written out is typed against the
                                // result, so it is its elements' own types
                                // that say what was returned. Asked of the
                                // check stage rather than typed again: typing
                                // an element a second time without the result
                                // rewrote what it was read as, and a pattern
                                // the result wants as a `RegExp` went back to
                                // being a pattern.
                                // An element its declared position takes as
                                // it is says nothing past the declaration, and
                                // neither does one written out there, which is
                                // made at that position's type.
                                let held = match (e.without_parentheses(), t.inner()) {
                                    (Expression::ArrayExpression(l), Ty::Tuple(declared)) => {
                                        let declared = declared.clone();
                                        let items: Option<Vec<Ty>> = l.elements.iter().enumerate().map(|(i, el)| {
                                            let x = el.as_expression()?;
                                            if written_out(x)
                                                && let Some(want) = declared.get(i)
                                            {
                                                return Some(want.clone());
                                            }
                                            let checked = self.checked_type(x.node_id())?;
                                            let own = self.lower(x.span(), checked).ok()?;
                                            Some(match declared.get(i) {
                                                Some(want) if self.compatible(&own, want) => want.clone(),
                                                _ => own,
                                            })
                                        }).collect();
                                        items.map(Ty::tuple)
                                    }
                                    _ => Some(got.clone()),
                                };
                                if let Some(held) = held
                                    && !self.compatible(&held, &t)
                                {
                                    self.refine_declared(annotation, e, &held, &t);
                                }
                                // A record read as the cell holds one, returned
                                // where a record is declared, is that object.
                                if !self.compatible(&got, &t)
                                    && matches!(t.inner(), Ty::Dict(_))
                                    && self.binding_annotation(e, 0).is_some_and(|b| self.is_opaque(b))
                                {
                                    self.make_opaque(annotation);
                                }
                            }
                            self.check(e.span(), &got, &t);
                        }
                    }
                }
            }
            Statement::BlockStatement(b) => self.tc_seq(&b.body),
            Statement::IfStatement(s) => {
                // An arm a runtime check cannot reach is not checked, because
                // the loader did not read what it imports. The two ask the one
                // function so they cannot disagree: a branch elided there and
                // checked here would be typed against a module that was never
                // loaded, which is the error this used to report.
                if let Some(live) = self.graph.fold_bool(self.file, &s.test) {
                    // The test itself is not checked. What it names are this
                    // compiler's own constants rather than the program's
                    // values, and `globalThis` is not a value here at all, so
                    // checking it would report the very expression the fold
                    // just answered.
                    if live {
                        self.tc_stmt(&s.consequent);
                    } else if let Some(a) = &s.alternate {
                        self.tc_stmt(a);
                    }
                    return;
                }
                self.tc_cond(&s.test);
                if !self.type_params.is_empty()
                    && let Some(Ty::BoolLit(live)) = self.instance_answer(&s.test)
                {
                    self.a.folded_tests.insert((self.scope, s.test.node_id()), live);
                    if live {
                        self.tc_stmt(&s.consequent);
                    } else if let Some(a) = &s.alternate {
                        self.tc_stmt(a);
                    }
                    return;
                }
                let pos_narrow = self.positive_predicate_narrowing(&s.test);
                let cons_narrow = pos_narrow.as_ref().and_then(|(sym, o, n, on_true)| {
                    on_true.then_some((*sym, o, n))
                });
                let alt_narrow = pos_narrow.as_ref().and_then(|(sym, o, n, on_true)| {
                    (!*on_true).then_some((*sym, o, n))
                });
                self.with_var_ty(cons_narrow, |me| me.tc_stmt(&s.consequent));
                if let Some(a) = &s.alternate {
                    self.with_var_ty(alt_narrow, |me| me.tc_stmt(a));
                }
            }
            Statement::WhileStatement(s) => {
                self.tc_cond(&s.test);
                self.tc_stmt(&s.body);
            }
            Statement::DoWhileStatement(s) => {
                self.tc_stmt(&s.body);
                self.tc_cond(&s.test);
            }
            Statement::ForStatement(s) => {
                match &s.init {
                    Some(ForStatementInit::VariableDeclaration(d)) => self.tc_var_decl(d),
                    Some(other) => {
                        if let Some(e) = other.as_expression() {
                            self.tc_expr(e, None);
                        }
                    }
                    None => {}
                }
                if let Some(t) = &s.test {
                    self.tc_cond(t);
                }
                self.tc_stmt(&s.body);
                if let Some(u) = &s.update {
                    self.tc_expr(u, None);
                }
            }
            Statement::ForOfStatement(s) => {
                // `for (using x of xs)` disposes at the end of every turn, and
                // the loop binds its variable directly rather than through a
                // scope this builder opens. Accepting it would compile the
                // binding and drop the disposal, which is the failure the
                // refusal exists to stop; the same loop with the declaration
                // moved into the body is built.
                if let ForStatementLeft::VariableDeclaration(d) = &s.left
                    && matches!(
                        d.kind,
                        VariableDeclarationKind::Using | VariableDeclarationKind::AwaitUsing
                    ) {
                        self.err(
                            d.span,
                            "`using` in a `for...of` head is not built: the turn is where the \
                             disposal belongs and the loop binds its name outside one. Write \
                             `for (const x of xs) { using held = x; ... }`, which is the same \
                             scope said out loud",
                        );
                    }
                // A string constant is its literal, and walks as the string.
                let arr = match self.tc_expr(&s.right, None) {
                    t @ (Ty::StrLit(_) | Ty::StrSet(_)) => t.widen_lits(),
                    t => t,
                };
                // Iterating one of these walks a null pointer, and the match
                // below reads through `inner()`, so without this a nullable
                // array is iterated as an array and the program dies at the
                // first element.
                if arr.nullish().is_some() {
                    self.err(
                        s.right.span(),
                        format!("`{}` may be null; use `!` or narrow it before iterating", self.a.show(&arr)),
                    );
                }
                let elem = match arr.inner() {
                    Ty::Array(e) | Ty::Iter(e) | Ty::Set(e) | Ty::Gen(e, ..) => (**e).clone(),
                    // A typed array's element is a `number` whatever its
                    // width: the width is storage, and the load widens it.
                    Ty::TypedArray(p) => p.elem_ty(),
                    // An async generator hands over one promise per step, so
                    // it is reachable only through `for await`. Without the
                    // `await` the binding would be the step rather than the
                    // value, which is a wrong answer rather than a missing
                    // feature, so it is named here.
                    // A stream steps the same way and for the same reason:
                    // the next chunk is a promise, so the loop has to await it.
                    Ty::AsyncGen(e) | Ty::ReadableStream(e) => {
                        if !s.r#await {
                            self.err(
                                s.right.span(),
                                format!("`for await...of` is what walks an `{arr}`; a plain `for...of` cannot"),
                            );
                        }
                        (**e).clone()
                    }
                    // A readline interface, whose steps are lines and which
                    // waits for each the same way.
                    Ty::Readline => {
                        if !s.r#await {
                            self.err(
                                s.right.span(),
                                format!("`for await...of` is what walks an `{arr}`; a plain `for...of` cannot"),
                            );
                        }
                        Ty::Str
                    }
                    // A directory, whose steps are its entries. `opendir`
                    // exists to be read with this loop, and node's own
                    // documentation opens with it.
                    Ty::Dir => {
                        if !s.r#await {
                            self.err(
                                s.right.span(),
                                format!("`for await...of` is what walks a `{arr}`; a plain `for...of` cannot"),
                            );
                        }
                        Ty::Dirent
                    }
                    Ty::Str => Ty::Str,
                    // A tuple, whose length is fixed and whose positions may
                    // differ. `for...of` binds one type, so this walks the one
                    // whose positions agree: `["long", "short"] as const` is a
                    // tuple of two strings and a loop over it is a loop over
                    // strings. Where they do not agree the loop is refused
                    // naming the two, which is what TypeScript's own union
                    // would have made unusable anyway.
                    Ty::Tuple(items) => {
                        let items = items.clone();
                        self.tuple_walk(&items, s.right.span(), "`for...of`")
                    }
                    // A class of the program's own, iterable because it wrote
                    // `[Symbol.iterator]`. What that member hands over is what
                    // the loop binds, and the loop drives the generator it
                    // answers with exactly as it drives one written as a
                    // `function*`.
                    // `for await` reads `[Symbol.asyncIterator]` where the
                    // class has one and falls back to the sync member
                    // otherwise, awaiting each value it hands over, which is
                    // what node does with a sync iterable in that loop.
                    Ty::Class(c) => {
                        let a = s.r#await.then(|| self.a.iterator_method(c, true)).flatten();
                        match a.or_else(|| self.a.iterator_method(c, false)) {
                            Some((_, elem)) => elem,
                            None => {
                                let ci = self.a.classes.get(c);
                                let has = |n: &str| {
                                    ci.is_some_and(|ci| ci.methods.contains_key(n))
                                };
                                let why = if !s.r#await
                                    && has(crate::infer::ASYNC_ITERATOR)
                                    && !has(crate::infer::ITERATOR)
                                {
                                    "whose only iteration member is \
                                     `[Symbol.asyncIterator]`, which `for await...of` walks \
                                     and a plain `for...of` cannot"
                                } else if has(crate::infer::ITERATOR)
                                    || has(crate::infer::ASYNC_ITERATOR)
                                {
                                    "whose iteration member must be callable without arguments \
                                     and return a supported iterator"
                                } else {
                                    "which has no `[Symbol.iterator]`"
                                };
                                self.err(
                                    s.right.span(),
                                    format!("`for...of` cannot walk a `{c}`, {why}"),
                                );
                                Ty::Error
                            }
                        }
                    }
                    // A statement being walked, which `iterate` answers: the
                    // row it steps to, built where the loop consumes it.
                    Ty::RowIter(row) => (**row).clone(),
                    Ty::Map(k, v) => Ty::tuple(vec![(**k).clone(), (**v).clone()]),
                    // The same pairs a `Map` walks, and for the same reason:
                    // a query is a list of name and value.
                    Ty::SearchParams | Ty::Headers => Ty::tuple(vec![Ty::Str, Ty::Str]),
                    Ty::FormData(value) => Ty::tuple(vec![Ty::Str, Ty::Sum(*value)]),
                    // Segments walk as the records they hold. Which record it
                    // is came from the granularity written at the call, which
                    // is why the type carries it.
                    Ty::Segments(word) => {
                        let name = if *word { "WordSegment" } else { "Segment" };
                        // Interned here rather than looked up: a program that
                        // only walks its segments never reaches `containing`,
                        // so nothing else would have made the shape and the
                        // builder would find none.
                        match crate::api::record::find(name) {
                            Some(rec) => Ty::Shape(self.intern_shape((rec.fields)())),
                            None => Ty::Error,
                        }
                    }
                    // A union of iterables, `shims ?? []` or a table or its
                    // entries, walks whichever it holds: the builder runs the
                    // loop each member's own type gets. A tuple member is
                    // held to the agreement a tuple walked alone is.
                    Ty::Sum(_) if let Some(e) = self.union_iterable_elem(&arr) => {
                        for member in self.a.tagged_members(arr.inner()).unwrap_or_default() {
                            if let Ty::Tuple(items) = member {
                                self.tuple_walk(&items, s.right.span(), "`for...of`");
                            }
                        }
                        self.a.union_walks.insert(s.right.node_id());
                        e
                    }
                    Ty::Unknown => {
                        if matches!(arr, Ty::Any) { Ty::Any } else { Ty::Unknown }
                    }
                    Ty::Shape(_) | Ty::Iface(_) | Ty::Fn(_) if self.a.iterator_of(&arr).is_some() => {
                        self.record_fn_iterator_receiver(&arr);
                        let iterator = self.a.iterator_of(&arr).unwrap();
                        match iterator.inner() {
                            Ty::Gen(e, ..) | Ty::Iter(e) => (**e).clone(),
                            Ty::AsyncGen(e) => {
                                if !s.r#await {
                                    self.err(
                                        s.right.span(),
                                        format!("`for await...of` is what walks an `{arr}`; a plain `for...of` cannot"),
                                    );
                                }
                                (**e).clone()
                            }
                            _ => match self.a.iteration_protocol(&arr).and_then(|p| self.join_types(p.yielded)) {
                                Some(e) => e,
                                None => {
                                    self.err(
                                        s.right.span(),
                                        format!("`for...of` cannot walk `{}`, whose iterator has no `next()` returning a step", self.a.show(&arr)),
                                    );
                                    Ty::Error
                                }
                            },
                        }
                    }
                    other => {
                        self.err(
                            s.right.span(),
                            format!("`for...of` needs an array, typed array, generator, iterator, set or string, got `{}`", self.a.show(other)),
                        );
                        Ty::Error
                    }
                };
                // `for await (const v of xs)` waits on each element, so the
                // binding is what the element resolves to rather than the
                // promise itself.
                let elem = if s.r#await {
                    // A module's top level suspends the same way an async
                    // body does, which is what makes top-level `await` work;
                    // this asked only about a function and so refused the loop
                    // form of the same thing.
                    if !self.in_async && self.cur_fn.is_some() {
                        self.err(s.span, "`for await` outside an async function");
                    }
                    match elem.inner() {
                        Ty::Promise(t) => (**t).clone(),
                        other => other.clone(),
                    }
                } else {
                    elem
                };
                if let ForStatementLeft::VariableDeclaration(d) = &s.left {
                    let mutable = d.kind != VariableDeclarationKind::Const;
                    self.bind_pattern(&d.declarations[0].id, elem, mutable);
                } else {
                    self.err(s.span, "`for...of` needs a `const`/`let` binding");
                }
                self.tc_stmt(&s.body);
            }
            // `for...in` enumerates property names, which for a layout are
            // the ones it declares and for an array are its indices written
            // out as strings. A `Map` keeps its entries somewhere that is not
            // a property, so enumerating one yields nothing at all, and a
            // program that wrote it meant `keys()`.
            Statement::ForInStatement(s) => {
                let obj = self.tc_expr(&s.right, None);
                let is_js = self.graph.unit(self.file).program.source_type.is_javascript();
                match obj.inner() {
                    Ty::Shape(_) | Ty::Iface(_) | Ty::Class(_) | Ty::Array(_) | Ty::Dict(_) | Ty::Never => {}
                    Ty::Unknown if matches!(obj.peel_opt(), Ty::Any) || is_js => {}
                    // A union of records and layouts: each member's names,
                    // which the builder reads by switching on the tag.
                    Ty::Sum(u)
                        if self.a.sums[*u as usize]
                            .members
                            .iter()
                            .all(|m| matches!(m, Ty::Shape(_) | Ty::Iface(_) | Ty::Class(_) | Ty::Dict(_))) => {}
                    Ty::Map(..) | Ty::Set(_) => self.err(
                        s.right.span(),
                        format!("`for...in` enumerates properties, and `{}` keeps its entries elsewhere; iterate `keys()`", obj.inner()),
                    ),
                    other => self.err(
                        s.right.span(),
                        format!("`for...in` needs an object or an array, got `{}`", self.a.show(other)),
                    ),
                }
                match &s.left {
                    ForStatementLeft::VariableDeclaration(d) => {
                        let mutable = d.kind != VariableDeclarationKind::Const;
                        self.bind_pattern(&d.declarations[0].id, Ty::Str, mutable);
                    }
                    ForStatementLeft::AssignmentTargetIdentifier(id) => {
                        let target = self.tc_ident_target(id);
                        self.check_assign(id.span, &Ty::Str, &target);
                    }
                    _ => {
                        self.err(s.span, "`for...in` needs a `const`/`let` binding");
                    }
                }
                self.tc_stmt(&s.body);
            }
            Statement::ThrowStatement(t) => {
                let ty = self.tc_expr(&t.argument, None);
                if !ty.is_ptr() && ty != Ty::Error {
                    let shown = self.a.show(&ty).to_string();
                    self.err(t.span, format!("cannot throw a `{shown}`; throw an object"));
                }
                // A catch binding is an `unknown`, and this is a value that can
                // reach one. It is not a widening: what travels is the value
                // and its counting operations, and the tag is built where it is
                // caught. What the box needs from here is that the type is in
                // the program's set of described ones, so it has an id.
                self.throwable(&ty);
            }
            Statement::TryStatement(t) => {
                self.tc_seq(&t.block.body);
                if let Some(h) = &t.handler {
                    if let Some(param) = &h.param {
                        let BindingPattern::BindingIdentifier(id) = &param.pattern else {
                            self.err(h.span, "destructuring a catch parameter is not supported");
                            return;
                        };
                        // `unknown`, which is what `tsc --strict` types it as
                        // and the only thing that is true: what arrives is
                        // whatever was thrown. It used to be `Error` whatever
                        // that was, so `throw "a string"` could not be observed
                        // as a string at all, and `typeof e === "string"` was a
                        // test the program could write and never pass.
                        //
                        // An annotation is still taken, `catch (e: E)` being a
                        // program saying it knows what reaches here. `tsc`
                        // allows only `any` and `unknown` there.
                        let ty = match &param.type_annotation {
                            Some(a) => self.resolve(&a.type_annotation),
                            None => Ty::Unknown,
                        };
                        if matches!(ty, Ty::Unknown | Ty::Any) {
                            // Every error class the program has, whether or
                            // not a `throw` in it names one. The runtime
                            // raises its own `Error`, and `Promise.any`
                            // rejects with an `AggregateError` the promise
                            // lowering builds: neither is a `throw` the
                            // checker walks, and a class with no id boxes
                            // as -1, which `instanceof` then answers false
                            // for.
                            let errs: Vec<String> = self
                                .a
                                .classes
                                .keys()
                                .filter(|c| Self::derives_from(&self.a, c, "Error"))
                                .cloned()
                                .collect();
                            for c in errs {
                                self.throwable(&Ty::Class(c));
                            }
                        }
                        if let Some(sym) = self.binding_sym(id) {
                            self.set_var_ty(sym, ty);
                            self.a.var_mut.insert(sym, false);
                        }
                    }
                    self.tc_seq(&h.body.body);
                }
                if let Some(f) = &t.finalizer {
                    self.tc_seq(&f.body);
                }
            }
            Statement::SwitchStatement(s) => {
                let d = self.tc_expr(&s.discriminant, None);
                // A switch that names every value its discriminant can take
                // needs no `default`: there is no value left for one to catch,
                // which is what lets a function whose every arm returns end at
                // the switch. The check stage decides it as `tsc` does, an
                // enum's members and a union's literals alike.
                if self.checked_switch_exhaustive(s.node_id()) {
                    self.exhaustive.insert((self.file, s.span.start));
                }
                let typeof_subject = self.switch_typeof_subject(s);
                let all_tested_tags: Vec<&str> = if typeof_subject.is_some() {
                    s.cases
                        .iter()
                        .filter_map(|c| {
                            c.test.as_ref().and_then(|t| match t.without_parentheses() {
                                Expression::StringLiteral(lit) => Some(lit.value.as_str()),
                                _ => None,
                            })
                        })
                        .collect()
                } else {
                    Vec::new()
                };
                let mut pending_tags: Vec<&str> = Vec::new();
                let mut pending_unknown = false;
                let mut pending_default = false;
                for case in &s.cases {
                    if let Some(t) = &case.test {
                        let got = self.tc_expr(t, Some(&d));
                        if !self.compatible(&got, &d) && !self.compatible(&d, &got) {
                            let (g, dd) = (self.a.show(&got), self.a.show(&d));
                            self.err(t.span(), format!("cannot compare `{}` with `{}`", g, dd));
                        }
                        if typeof_subject.is_some() {
                            match t.without_parentheses() {
                                Expression::StringLiteral(lit) => pending_tags.push(lit.value.as_str()),
                                _ => pending_unknown = true,
                            }
                        }
                    } else if typeof_subject.is_some() {
                        pending_default = true;
                    }
                    if case.consequent.is_empty() {
                        continue;
                    }
                    let narrowed = typeof_subject.as_ref().and_then(|(sym, orig_ty)| {
                        let next = if !pending_default && !pending_unknown && !pending_tags.is_empty() {
                            self.narrow_by_typeof(case.span, orig_ty, &pending_tags, false)
                        } else if pending_default
                            && !pending_unknown
                            && pending_tags.is_empty()
                            && !all_tested_tags.is_empty()
                        {
                            self.narrow_by_typeof(case.span, orig_ty, &all_tested_tags, true)
                        } else {
                            return None;
                        };
                        (next != *orig_ty).then_some((*sym, orig_ty.clone(), next))
                    });
                    if let Some((sym, _, next)) = &narrowed {
                        self.set_var_ty(*sym, next.clone());
                    }
                    for st in &case.consequent {
                        self.tc_stmt(st);
                    }
                    if let Some((sym, orig_ty, _)) = narrowed {
                        self.set_var_ty(sym, orig_ty);
                    }
                    let exits = self.always_returns(&case.consequent)
                        || case.consequent.iter().any(|st| {
                            matches!(st, Statement::BreakStatement(_) | Statement::ContinueStatement(_))
                        })
                        || case.consequent.last().is_some_and(stmt_terminates_case);
                    if exits {
                        pending_tags.clear();
                        pending_unknown = false;
                        pending_default = false;
                    }
                }
            }
            Statement::LabeledStatement(l) => self.tc_stmt(&l.body),
            Statement::ClassDeclaration(class) => { self.local_class(class); }
            // Ordinary namespaces containing only types are erased too.
            Statement::TSNamespaceDeclaration(m)
                if crate::loader::namespace_is_erased(m) || self.graph.unit(self.file).declaration => {}
            Statement::TSGlobalDeclaration(g) if g.declare || self.graph.unit(self.file).declaration => {}
            // `declare module "./lib.ts" { interface X { ... } }`, which
            // `apply_augmentations` performed and which runs nothing: the
            // members are types and the merge happened before any body was
            // typed. The half that declares a value is refused where it is
            // declared, by `refuse_augmentations`.
            Statement::TSExternalModuleDeclaration(_) => {}
            Statement::BreakStatement(_)
            | Statement::ContinueStatement(_)
            | Statement::EmptyStatement(_)
            | Statement::TSTypeAliasDeclaration(_)
            | Statement::TSInterfaceDeclaration(_)
            | Statement::TSEnumDeclaration(_)
            | Statement::ImportDeclaration(_)
            | Statement::ExportNamedDeclaration(_)
            | Statement::ExportFromDeclaration(_)
            | Statement::ExportAllDeclaration(_)
            | Statement::ExportDefaultDeclaration(_) => {}
            // A function declared inside a body, typed here unless a use
            // above it already asked.
            Statement::FunctionDeclaration(f) => {
                let hoisted = f.id.as_ref().and_then(|id| self.binding_sym(id));
                if hoisted.is_some_and(|sym| self.hoisted_typed.remove(&(self.scope, sym))) {
                    return;
                }
                self.declare_local_fn(f);
            }
            other => self.err(other.span(), "this statement is outside the supported subset"),
        }
    }

    /// A function declared inside a body: the closure its name is bound to.
    ///
    /// A declaration is hoisted, so the name is good from the top of the body
    /// that declares it. Which functions that body declares is its family,
    /// and one of them naming another, or itself, is not a capture: see
    /// `Analysis::family_refs`. A generic one, one something assigns to and
    /// one a program gave properties are not members. Each of those is a
    /// value of its own, bound where it is written, and naming itself there
    /// is a capture of a binding still being initialised, which is a cell.
    pub(super) fn declare_local_fn(&mut self, f: &'a Function<'a>) {
        let Some(b) = &f.body else {
            self.err(f.span, "a nested function needs a body");
            return;
        };
        let Some(id) = &f.id else {
            self.err(f.span, "a nested function needs a name");
            return;
        };
        let Some(sym) = self.binding_sym(id) else { return };
        if f.type_parameters.is_some() {
            self.local_generics.insert(sym, (self.file, f));
        } else {
            self.local_plain.insert(sym, (self.file, f));
        }
        if !self.a.var_ty.contains_key(&sym) {
            let (params, ret, this_param) = self.in_own_type_params(f.type_parameters.as_deref(), |me| {
                let params = me.param_types(&f.params);
                let ret = match &f.return_type {
                    Some(a) => me.resolve(&a.type_annotation),
                    None => Ty::Void,
                };
                let this_param = me.declared_this(f);
                (params, ret, this_param)
            });
            let mut fn_ty = crate::ty::FnTy::new(params, ret);
            fn_ty.this_param = this_param.map(Arc::new);
            let t = self.with_expando(sym, Ty::Fn(Arc::new(fn_ty)));
            self.a.var_ty.insert(sym, t);
        }
        let family = self.family_of(sym);
        let member = family.is_some();
        let outer = std::mem::replace(&mut self.member_decl, family.map(|members| (f.node_id(), members)));
        if !member {
            self.initializing.push(sym);
        }
        let t = self.in_own_type_params(f.type_parameters.as_deref(), |me| {
            let this_param = me.declared_this(f);
            me.tc_lambda(
                f.node_id(),
                &f.params,
                LamBody::Block(b),
                f.return_type.as_deref(),
                f.r#async,
                None,
                GenericSyntax::Fn(f).function_kind(),
                this_param,
            )
        });
        if !member {
            self.initializing.pop();
        }
        self.member_decl = outer;
        let t = self.with_expando(sym, t);
        self.a.var_ty.insert(sym, t);
    }

    /// Whether a binding is declared after a closure in the function both are
    /// written in, so that the closure is made while the binding has no
    /// value yet.
    pub(super) fn declared_below(&self, sym: SymbolId, closure: NodeId) -> bool {
        use oxc_span::GetSpan;
        let base = self.graph.unit(self.file).sym_base;
        let Some(local) = sym.index().checked_sub(base) else { return false };
        let sem = self.sem();
        let scoping = sem.scoping();
        if local >= scoping.symbols_len() || self.a.is_global.contains(&sym) {
            return false;
        }
        let local = oxc_semantic::SymbolId::from_usize(local);
        let Some(closure) = self.graph.unit(self.file).local_node_id(closure) else { return false };
        let written = sem.nodes().kind(closure).span();
        // A member of a family is bound no later than the first statement
        // that names one of them, so no closure takes one before it exists.
        if self.family_of(sym).is_some() {
            return false;
        }
        if scoping.symbol_span(local).start < written.end {
            return false;
        }
        // The function each is in: the nearest scope that is one, above the
        // scope the binding was declared in and above where the closure sits.
        let function_of = |mut scope: oxc_semantic::ScopeId| loop {
            if scoping.scope_flags(scope).is_function() || scoping.scope_flags(scope).is_top() {
                return scope;
            }
            match scoping.scope_parent_id(scope) {
                Some(parent) => scope = parent,
                None => return scope,
            }
        };
        // Where the closure is written: the scope above its own, where the
        // node is filed under the scope it opens.
        let own = function_of(sem.nodes().get_node(closure).scope_id());
        let around = if scoping.get_node_id(own) == closure { scoping.scope_parent_id(own).unwrap_or(own) } else { own };
        function_of(scoping.symbol_scope_id(local)) == function_of(around)
    }

    /// Where the first statement that names a member of a family from
    /// outside the family starts, which is the latest the family can be made:
    /// a declaration is hoisted, so the name is good there whatever the
    /// members captured. What they captured that is declared further down has
    /// no value yet at that point and is held by its cell.
    pub(super) fn family_first_use(&self, members: &[SymbolId]) -> Option<u32> {
        use oxc_span::GetSpan;
        let base = self.graph.unit(self.file).sym_base;
        let sem = self.sem();
        let scoping = sem.scoping();
        let bodies: Vec<Span> = members.iter().filter_map(|m| self.local_fn_decl(*m)).map(|f| f.span).collect();
        // The list the family is declared in, by the node that holds it: a
        // statement of that list is a node whose parent is this one.
        let list = members.iter().find_map(|m| {
            let local = m.index().checked_sub(base).filter(|at| *at < scoping.symbols_len())?;
            let declared = scoping.symbol_declaration(oxc_semantic::SymbolId::from_usize(local));
            Some(sem.nodes().parent_id(declared))
        })?;
        let mut first: Option<u32> = None;
        for member in members {
            let Some(local) = member.index().checked_sub(base).filter(|at| *at < scoping.symbols_len()) else { continue };
            for reference in scoping.get_resolved_references(oxc_semantic::SymbolId::from_usize(local)) {
                let at = sem.nodes().kind(reference.node_id()).span();
                if bodies.iter().any(|body| body.start <= at.start && at.end <= body.end) {
                    continue;
                }
                // The whole statement, since the family is made ahead of it:
                // what that statement declares has no value yet either.
                let mut node = reference.node_id();
                let statement = loop {
                    let parent = sem.nodes().parent_id(node);
                    if parent == list {
                        break Some(sem.nodes().kind(node).span().start);
                    }
                    if parent == node {
                        break None;
                    }
                    node = parent;
                };
                let Some(start) = statement else { continue };
                first = Some(first.map_or(start, |seen| seen.min(start)));
            }
        }
        first
    }

    /// Whether a member of a family captures this binding before it has a
    /// value: one its own statement list declares below the first statement
    /// that names the family.
    pub(super) fn family_captures_early(&self, members: &[SymbolId], member: SymbolId, captured: SymbolId) -> bool {
        let base = self.graph.unit(self.file).sym_base;
        let scoping = self.sem().scoping();
        let local = |s: SymbolId| {
            s.index().checked_sub(base).filter(|at| *at < scoping.symbols_len()).map(oxc_semantic::SymbolId::from_usize)
        };
        let (Some(of), Some(at)) = (local(member), local(captured)) else { return false };
        if scoping.symbol_scope_id(of) != scoping.symbol_scope_id(at) {
            return false;
        }
        self.family_first_use(members).is_some_and(|first| scoping.symbol_span(at).start >= first)
    }

    /// The declaration a name is bound by, where that is a function declared
    /// in a body of this file.
    pub(super) fn local_fn_decl(&self, sym: SymbolId) -> Option<&'a Function<'a>> {
        let base = self.graph.unit(self.file).sym_base;
        let local = oxc_semantic::SymbolId::from_usize(sym.index().checked_sub(base)?);
        let scoping = self.sem().scoping();
        if local.index() >= scoping.symbols_len() || !scoping.symbol_flags(local).is_function() {
            return None;
        }
        match self.sem().nodes().kind(scoping.symbol_declaration(local)) {
            oxc_ast::AstKind::Function(f) if f.is_declaration() => Some(f),
            _ => None,
        }
    }

    /// Whether a function declared in a body is one of that body's family.
    fn family_member(&self, sym: SymbolId) -> bool {
        !self.a.is_global.contains(&sym)
            && !self.written(sym)
            && !self.expandos.contains_key(&sym)
            && self.local_fn_decl(sym).is_some_and(|f| f.type_parameters.is_none() && f.body.is_some())
    }

    /// The family a function declared in a body belongs to, itself included,
    /// or nothing where it is not a member of one.
    pub(super) fn family_of(&self, sym: SymbolId) -> Option<Vec<SymbolId>> {
        if !self.family_member(sym) {
            return None;
        }
        let base = self.graph.unit(self.file).sym_base;
        let local = oxc_semantic::SymbolId::from_usize(sym.index() - base);
        let scoping = self.sem().scoping();
        let scope = scoping.symbol_scope_id(local);
        let mut members: Vec<SymbolId> = scoping
            .get_bindings(scope)
            .values()
            .map(|s| self.global_sym(*s))
            .filter(|s| self.family_member(*s))
            .collect();
        members.sort_by_key(|s| s.index());
        Some(members)
    }

    /// The type of a function declared in a body below where it is read.
    ///
    /// The name is bound from the top of that body, so the read is good. One
    /// that says what it answers is read by its signature and typed where it
    /// is written; one that does not is typed now, which is when everything
    /// it may touch by the time it can run has been.
    pub(super) fn hoisted_fn(&mut self, sym: SymbolId) -> Option<Ty> {
        let f = self.local_fn_decl(sym)?;
        if !self.family_member(sym) {
            return None;
        }
        if f.return_type.is_some() {
            let mut params = self.param_types(&f.params);
            let args_use = super::GenericSyntax::Fn(f).arguments_use();
            let rest = super::argument_tail(&mut params, f.params.rest.is_some(), args_use);
            let min = super::decl::type_min_args(&f.params, params.len());
            let ret = f.return_type.as_ref().map_or(Ty::Void, |a| self.resolve(&a.type_annotation));
            let ret = match (f.r#async, f.generator) {
                (true, false) if !matches!(ret, Ty::Promise(_)) => Ty::Promise(Arc::new(ret)),
                _ => ret,
            };
            let t = Ty::Fn(Arc::new(crate::ty::FnTy::with_rest(params, ret, min, rest)));
            self.a.var_ty.insert(sym, t.clone());
            self.local_plain.insert(sym, (self.file, f));
            return Some(t);
        }
        if self.hoisted_typed.insert((self.scope, sym)) {
            self.declare_local_fn(f);
        }
        self.var_ty_of(sym).cloned()
    }

    pub(super) fn cur_ret(&self) -> Ty {
        match &self.cur_fn {
            None | Some(FnKey::Ctor(_)) => Ty::Void,
            Some(FnKey::Free(n)) => self.a.fns.get(n).map(|f| f.ret.clone()).unwrap_or(Ty::Void),
            Some(FnKey::Method(c, m)) => {
                let ci = self.a.classes.get(c);
                if let Some(p) = m.strip_prefix("$get.") {
                    return ci
                        .and_then(|ci| ci.getters.get(p))
                        .map(|s| s.ret.clone())
                        .unwrap_or(Ty::Void);
                }
                // A setter answers nothing, whatever the property's type is.
                if m.starts_with("$set.") {
                    return Ty::Void;
                }
                ci.and_then(|c| c.methods.get(m))
                    .map(|s| s.ret.clone())
                    .unwrap_or(Ty::Void)
            }
            Some(FnKey::Lambda(n)) => {
                self.lam(*n).map(|l| l.ret.clone()).unwrap_or(Ty::Void)
            }
        }
    }

    /// What a `yield` in the generator being typed reads of `next(v)`.
    pub(super) fn cur_sent(&self) -> Ty {
        // An async generator's `next` sends nothing here.
        if self.in_async {
            return Ty::Undef;
        }
        match &self.cur_fn {
            None | Some(FnKey::Ctor(_)) => Ty::Unknown,
            Some(FnKey::Free(n)) => self.a.fns.get(n).map(|f| f.sent.clone()).unwrap_or(Ty::Unknown),
            Some(FnKey::Method(c, m)) => self
                .a
                .classes
                .get(c)
                .and_then(|c| c.methods.get(m))
                .map(|s| s.sent.clone())
                .unwrap_or(Ty::Unknown),
            Some(FnKey::Lambda(n)) => self.lam(*n).map(|l| l.sent.clone()).unwrap_or(Ty::Unknown),
        }
    }

    fn predicate_provably_false(&self, arg_ty: &Ty, pred_ty: &Ty) -> bool {
        self.predicate_provably_false_at(arg_ty, pred_ty, 0)
    }

    fn predicate_provably_false_at(&self, arg_ty: &Ty, pred_ty: &Ty, depth: u8) -> bool {
        if depth >= 6 || arg_ty.is_opt() {
            return false;
        }
        let is_prim = |t: &Ty| -> Option<u8> {
            match t {
                Ty::Num | Ty::NumSet(_) => Some(0),
                Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) => Some(1),
                Ty::Bool | Ty::BoolLit(_) => Some(2),
                Ty::BigInt => Some(3),
                Ty::Symbol | Ty::UniqueSym(_) => Some(4),
                Ty::Null => Some(5),
                Ty::Undef | Ty::Void => Some(6),
                _ => None,
            }
        };
        let is_concrete_obj = |t: &Ty| -> bool {
            matches!(
                t,
                Ty::Shape(_)
                    | Ty::Iface(_)
                    | Ty::Class(_)
                    | Ty::Union(_)
                    | Ty::Array(_)
                    | Ty::Tuple(_)
                    | Ty::ArrayMin(..)
                    | Ty::OpenTuple(_)
                    | Ty::Dict(_)
                    | Ty::Indexed { .. }
                    | Ty::Map(..)
                    | Ty::Set(_)
                    | Ty::Fn(_)
                    | Ty::Date
                    | Ty::RegExp
                    | Ty::Regex
                    | Ty::TypedArray(_)
                    | Ty::ArrayBuffer
                    | Ty::Promise(_)
                    | Ty::Gen(..)
                    | Ty::AsyncGen(_)
                    | Ty::Iter(_)
            )
        };
        fn disjoint_from_prim(a: &Analysis, arg: &Ty, prim: u8, target: &Ty) -> bool {
            if let Some(n) = target.nullish() {
                if (n.null && prim == 5) || (n.undef && prim == 6) {
                    return false;
                }
                return disjoint_from_prim(a, arg, prim, target.inner());
            }
            match target {
                Ty::Any | Ty::Unknown | Ty::Error | Ty::Never | Ty::Described => false,
                Ty::Sum(u) => a.sums.get(*u as usize).is_some_and(|s| {
                    !s.members.is_empty() && s.members.iter().all(|m| disjoint_from_prim(a, arg, prim, m))
                }),
                Ty::Num => prim != 0,
                Ty::NumSet(bs) => {
                    prim != 0
                        || matches!(
                            arg,
                            Ty::NumSet(as_)
                                if !as_.is_empty()
                                    && !bs.is_empty()
                                    && as_.iter().all(|n| !bs.contains(n))
                        )
                }
                Ty::Str => prim != 1,
                Ty::StrLit(b) => {
                    prim != 1
                        || match arg {
                            Ty::StrLit(a) => a != b,
                            Ty::StrSet(as_) => !as_.contains(b),
                            _ => false,
                        }
                }
                Ty::StrSet(bs) => {
                    prim != 1
                        || match arg {
                            Ty::StrLit(a) => !bs.contains(a),
                            Ty::StrSet(as_) => {
                                !as_.is_empty()
                                    && !bs.is_empty()
                                    && as_.iter().all(|s| !bs.contains(s))
                            }
                            _ => false,
                        }
                }
                Ty::Bool => prim != 2,
                Ty::BoolLit(b) => prim != 2 || matches!(arg, Ty::BoolLit(a) if a != b),
                Ty::BigInt => prim != 3,
                Ty::Symbol | Ty::UniqueSym(_) => prim != 4,
                Ty::Null => prim != 5,
                Ty::Undef | Ty::Void => prim != 6,
                Ty::Shape(_)
                | Ty::Iface(_)
                | Ty::Class(_)
                | Ty::Union(_)
                | Ty::Array(_)
                | Ty::Tuple(_)
                | Ty::ArrayMin(..)
                | Ty::OpenTuple(_)
                | Ty::Dict(_)
                | Ty::Indexed { .. }
                | Ty::Map(..)
                | Ty::Set(_)
                | Ty::Fn(_)
                | Ty::Date
                | Ty::RegExp
                | Ty::Regex
                | Ty::TypedArray(_)
                | Ty::ArrayBuffer
                | Ty::Promise(_)
                | Ty::Gen(..)
                | Ty::AsyncGen(_)
                | Ty::Iter(_) => true,
                _ => false,
            }
        }
        fn only_primitives(a: &Analysis, target: &Ty) -> bool {
            if target.is_opt() {
                return only_primitives(a, target.inner());
            }
            match target {
                Ty::Num
                | Ty::NumSet(_)
                | Ty::Str
                | Ty::StrLit(_)
                | Ty::StrSet(_)
                | Ty::Bool
                | Ty::BoolLit(_)
                | Ty::BigInt
                | Ty::Symbol
                | Ty::UniqueSym(_)
                | Ty::Null
                | Ty::Undef
                | Ty::Void => true,
                Ty::Sum(u) => a.sums.get(*u as usize).is_some_and(|s| {
                    !s.members.is_empty() && s.members.iter().all(|m| only_primitives(a, m))
                }),
                _ => false,
            }
        }
        fn is_object_proto_prop(name: &str) -> bool {
            matches!(
                name,
                "toString"
                    | "valueOf"
                    | "hasOwnProperty"
                    | "constructor"
                    | "isPrototypeOf"
                    | "propertyIsEnumerable"
                    | "toLocaleString"
            )
        }
        fn same_class_family(a: &Analysis, sub: &str, base: &str) -> bool {
            if sub == base {
                return true;
            }
            let base_decl = a.class_declarations.get(base).map(|(f, n, _)| (*f, *n));
            let mut cur = Some(sub);
            for _ in 0..=a.classes.len() {
                let Some(k) = cur else { break };
                if k == base {
                    return true;
                }
                if let Some(bd) = base_decl
                    && a.class_declarations.get(k).is_some_and(|(f, n, _)| (*f, *n) == bd)
                {
                    return true;
                }
                cur = a.classes.get(k).and_then(|ci| ci.base.as_deref());
            }
            false
        }
        fn builtin_has_prop(a: &Analysis, ty: &Ty, name: &str) -> bool {
            if is_object_proto_prop(name)
                || crate::api::property_on(ty, name).is_some()
                || crate::api::method(ty, name).is_some()
            {
                return true;
            }
            match ty {
                Ty::Array(_) | Ty::Tuple(_) | Ty::ArrayMin(..) | Ty::OpenTuple(_) | Ty::TypedArray(_) => {
                    name == "@@iterator" || name.parse::<usize>().is_ok()
                }
                Ty::Map(..) | Ty::Set(_) | Ty::Gen(..) | Ty::Iter(_) => name == "@@iterator",
                Ty::AsyncGen(_) => name == "@@asyncIterator",
                Ty::Fn(sig) => {
                    matches!(name, "call" | "apply" | "bind" | "length" | "name" | "prototype")
                        || a.fn_property_member(sig, name).is_some()
                }
                _ => false,
            }
        }
        fn class_or_subclass_can_have(a: &Analysis, class: &str, name: &str) -> bool {
            if is_object_proto_prop(name) {
                return true;
            }
            let check_one = |ci: &ClassInfo| {
                ci.open
                    || ci.index_value.is_some()
                    || ci.instance_proto.is_some()
                    || ci.field(name).is_some()
                    || ci.getters.contains_key(name)
                    || ci.methods.contains_key(name)
                    || ci.proto.iter().any(|f| f.name == name)
            };
            let Some(info) = a.classes.get(class) else {
                return true;
            };
            if check_one(info) {
                return true;
            }
            for (sub, sub_info) in &a.classes {
                if sub != class && Infer::derives_from(a, sub, class) && check_one(sub_info) {
                    return true;
                }
            }
            false
        }
        fn union_members(a: &Analysis, u: u32) -> Option<Vec<Ty>> {
            let info = a.unions.get(u as usize)?;
            if info.members.is_empty() {
                return None;
            }
            let mut out = Vec::with_capacity(info.members.len());
            for (_, owner) in &info.members {
                match owner {
                    FieldOwner::Shape(s) => out.push(Ty::Shape(*s)),
                    FieldOwner::Class(c) => out.push(Ty::Class(c.clone())),
                    _ => return None,
                }
            }
            Some(out)
        }

        if let Some(p) = is_prim(arg_ty) {
            return disjoint_from_prim(&self.a, arg_ty, p, pred_ty);
        }
        if let Ty::Sum(u) = arg_ty {
            return self.a.sums.get(*u as usize).is_some_and(|s| {
                !s.members.is_empty()
                    && s.members
                        .iter()
                        .all(|m| self.predicate_provably_false_at(m, pred_ty, depth + 1))
            });
        }
        if let Ty::Union(u) = arg_ty {
            return union_members(&self.a, *u).is_some_and(|ms| {
                ms.iter()
                    .all(|m| self.predicate_provably_false_at(m, pred_ty, depth + 1))
            });
        }
        if is_concrete_obj(arg_ty) && only_primitives(&self.a, pred_ty) {
            return true;
        }

        let pred_inner = pred_ty.inner();
        match pred_inner {
            Ty::Any | Ty::Unknown | Ty::Error | Ty::Never | Ty::Described => return false,
            Ty::Sum(u) => {
                return self.a.sums.get(*u as usize).is_some_and(|s| {
                    !s.members.is_empty()
                        && s.members
                            .iter()
                            .all(|m| self.predicate_provably_false_at(arg_ty, m, depth + 1))
                });
            }
            Ty::Union(u) => {
                return union_members(&self.a, *u).is_some_and(|ms| {
                    ms.iter()
                        .all(|m| self.predicate_provably_false_at(arg_ty, m, depth + 1))
                });
            }
            _ => {}
        }

        // Object-vs-object disjointness.
        match (arg_ty, pred_inner) {
            // Two concrete classes with no inheritance relationship.
            (Ty::Class(a), Ty::Class(b)) => {
                !self.a.shape_classes.contains(a)
                    && !self.a.shape_classes.contains(b)
                    && !same_class_family(&self.a, a, b)
                    && !same_class_family(&self.a, b, a)
            }
            // Builtin non-record container / primitive-like object vs a user class.
            (
                Ty::Array(_)
                | Ty::Tuple(_)
                | Ty::ArrayMin(..)
                | Ty::OpenTuple(_)
                | Ty::TypedArray(_)
                | Ty::ArrayBuffer
                | Ty::Map(..)
                | Ty::Set(_)
                | Ty::Date
                | Ty::RegExp
                | Ty::Regex
                | Ty::Promise(_)
                | Ty::Gen(..)
                | Ty::AsyncGen(_)
                | Ty::Iter(_),
                Ty::Class(c),
            ) => {
                !self.a.shape_classes.contains(c)
                    && Self::native_of(&self.a, c).as_ref() != Some(arg_ty)
            }
            // Builtin container / function vs a shape/interface requiring a property
            // or symbol that the builtin does not have (e.g. `Array` vs `Chunk`).
            (
                Ty::Array(_)
                | Ty::Tuple(_)
                | Ty::ArrayMin(..)
                | Ty::OpenTuple(_)
                | Ty::TypedArray(_)
                | Ty::ArrayBuffer
                | Ty::Map(..)
                | Ty::Set(_)
                | Ty::Date
                | Ty::RegExp
                | Ty::Regex
                | Ty::Promise(_)
                | Ty::Gen(..)
                | Ty::AsyncGen(_)
                | Ty::Iter(_),
                Ty::Shape(p) | Ty::Iface(p),
            ) => self.a.shapes.get(*p as usize).is_some_and(|pred_sh| {
                pred_sh.fields.iter().any(|pf| {
                    !pf.optional
                        && !pf.ty.is_opt()
                        && !builtin_has_prop(&self.a, arg_ty, &pf.name)
                })
            }),
            (Ty::Fn(sig), Ty::Shape(p) | Ty::Iface(p)) if !sig.any && !sig.construct => {
                self.a.shapes.get(*p as usize).is_some_and(|pred_sh| {
                    pred_sh.fields.iter().any(|pf| {
                        !pf.optional
                            && !pf.ty.is_opt()
                            && !builtin_has_prop(&self.a, arg_ty, &pf.name)
                    })
                })
            }
            // Closed class (and all its subclasses) lacking a required property of a
            // shape/interface predicate.
            (Ty::Class(c), Ty::Shape(p) | Ty::Iface(p)) => {
                self.a.shapes.get(*p as usize).is_some_and(|pred_sh| {
                    pred_sh.fields.iter().any(|pf| {
                        !pf.optional
                            && !pf.ty.is_opt()
                            && !class_or_subclass_can_have(&self.a, c, &pf.name)
                    })
                })
            }
            // Shape / interface vs shape / interface: missing properties never
            // prove disjointness in TypeScript because an object may implement
            // both interfaces. Disjointness holds only when both sides require
            // a common property whose types are provably contradictory (e.g.
            // conflicting literal discriminants or disjoint primitives).
            (Ty::Shape(a) | Ty::Iface(a), Ty::Shape(p) | Ty::Iface(p)) => {
                let (Some(arg_sh), Some(pred_sh)) =
                    (self.a.shapes.get(*a as usize), self.a.shapes.get(*p as usize))
                else {
                    return false;
                };
                pred_sh.fields.iter().any(|pf| {
                    !pf.optional
                        && !pf.ty.is_opt()
                        && arg_sh.field(&pf.name).is_some_and(|(_, af)| {
                            !af.optional
                                && !af.ty.is_opt()
                                && self.predicate_provably_false_at(&af.ty, &pf.ty, depth + 1)
                        })
                })
            }
            // Shape / interface vs concrete class: missing properties never
            // prove disjointness because a class or subclass may implement the
            // interface, or an interface value may hold an instance of the
            // class. Disjointness holds only when both sides require a common
            // data field whose types are provably contradictory.
            (Ty::Shape(a) | Ty::Iface(a), Ty::Class(c)) => {
                let (Some(arg_sh), Some(ci)) =
                    (self.a.shapes.get(*a as usize), self.a.classes.get(c))
                else {
                    return false;
                };
                ci.fields.iter().any(|cf| {
                    !cf.optional
                        && !cf.ty.is_opt()
                        && !cf.name.starts_with('#')
                        && arg_sh.field(&cf.name).is_some_and(|(_, af)| {
                            !af.optional
                                && !af.ty.is_opt()
                                && self.predicate_provably_false_at(&af.ty, &cf.ty, depth + 1)
                        })
                })
            }
            _ => false,
        }
    }

    /// What a test typed in a generic instance answers there for certain:
    /// its type where that is a literal, `Array.isArray(x)` where `x` is
    /// an array or a type no array is, `typeof e === "tag"` over a concrete
    /// type, disjoint type-predicate calls, `!expr`, and `false && rhs`.
    pub(super) fn instance_answer(&self, test: &Expression<'a>) -> Option<Ty> {
        let typed = |me: &Self, n: NodeId| if me.scope == 0 {
            me.a.ty.get(&n).cloned()
        } else {
            me.a.scoped_ty.get(&(me.scope, n)).cloned()
        };
        if let Expression::UnaryExpression(u) = test.without_parentheses()
            && u.operator == UnaryOperator::LogicalNot
            && let Some(Ty::BoolLit(b)) = self.instance_answer(&u.argument)
        {
            return Some(Ty::BoolLit(!b));
        }
        if let Expression::LogicalExpression(l) = test.without_parentheses()
            && l.operator == LogicalOperator::And
            && matches!(self.instance_answer(&l.left), Some(Ty::BoolLit(false)))
        {
            return Some(Ty::BoolLit(false));
        }
        if let Expression::CallExpression(c) = test.without_parentheses() {
            if let Expression::StaticMemberExpression(m) = &c.callee
                && m.property.name == "isArray"
                && m.object.is_specific_id("Array")
                && let Some(arg) = c.arguments.first().and_then(|a| a.as_expression())
                && let Some(t) = typed(self, arg.node_id())
            {
                return match t.inner() {
                    Ty::Array(_) | Ty::Tuple(_) | Ty::ArrayMin(..) | Ty::OpenTuple(_) if !t.is_opt() => Some(Ty::BoolLit(true)),
                    Ty::Class(_) | Ty::Gen(..) | Ty::AsyncGen(_) | Ty::Iter(_) | Ty::Str | Ty::Num | Ty::Bool
                    | Ty::TypedArray(_) | Ty::Map(..) | Ty::Set(_) | Ty::Shape(_) => Some(Ty::BoolLit(false)),
                    _ => None,
                };
            }
            if let Some(pred) = self.call_predicates.get(&(self.scope, c.node_id()))
                && !pred.asserts
                && !pred.bare
                && !pred.on_this
                && let Some(arg) = c.arguments.get(pred.param).and_then(|a| a.as_expression())
                && let Some(arg_ty) = typed(self, arg.node_id())
                && self.predicate_provably_false(&arg_ty, &pred.ty)
            {
                return Some(Ty::BoolLit(false));
            }
        }
        // `typeof e === "tag"` / `!== "tag"` (in either operand order) over a
        // concrete type, and two literals compared in a generic instance:
        // `ev === "data"` in the instance whose `ev` is `"error"` is false
        // there, whatever the declaration's `E` allowed.
        if let Expression::BinaryExpression(b) = test.without_parentheses()
            && matches!(b.operator, BinaryOperator::StrictEquality | BinaryOperator::StrictInequality | BinaryOperator::Equality | BinaryOperator::Inequality)
        {
            fn typeof_cmp<'b, 'a>(lhs: &'b Expression<'a>, rhs: &'b Expression<'a>) -> Option<(&'b Expression<'a>, &'b str)> {
                let Expression::UnaryExpression(u) = lhs.without_parentheses() else {
                    return None;
                };
                if u.operator != UnaryOperator::Typeof {
                    return None;
                }
                let Expression::StringLiteral(s) = rhs.without_parentheses() else {
                    return None;
                };
                Some((&u.argument, s.value.as_str()))
            }
            if let Some((arg, tag)) = typeof_cmp(&b.left, &b.right).or_else(|| typeof_cmp(&b.right, &b.left))
                && let Some(arg_ty) = typed(self, arg.node_id())
                && !matches!(arg_ty, Ty::Described)
                && let Some(matched) = typeof_matches(&arg_ty, tag, false)
            {
                let negated = matches!(b.operator, BinaryOperator::StrictInequality | BinaryOperator::Inequality);
                return Some(Ty::BoolLit(matched != negated));
            }
            if let (Some(l), Some(r)) = (typed(self, b.left.node_id()), typed(self, b.right.node_id()))
                && let (Some(ls), Some(rs)) = (literal_values(&l), literal_values(&r))
            {
                let equal = if ls.len() == 1 && ls == rs {
                    Some(true)
                } else if ls.iter().all(|v| !rs.contains(v)) {
                    Some(false)
                } else {
                    None
                };
                let negated = matches!(b.operator, BinaryOperator::StrictInequality | BinaryOperator::Inequality);
                if let Some(equal) = equal {
                    return Some(Ty::BoolLit(equal != negated));
                }
            }
        }
        typed(self, test.node_id())
    }

    pub(super) fn tc_cond(&mut self, e: &'a Expression<'a>) {
        let t = self.tc_expr(e, None);
        if !(t.is_bool() || t.is_num() || t.is_str() || t.is_opt() || t.is_ptr())
            && !matches!(t, Ty::Error | Ty::Never)
        {
            let shown = self.a.show(&t).to_string();
            self.err(e.span(), format!("`{shown}` is not usable as a condition"));
        }
    }

    /// Subject identifier and original type of `switch (typeof x)`, when `x`
    /// has a concrete type and is not reassigned inside the switch.
    fn switch_typeof_subject(&self, s: &'a SwitchStatement<'a>) -> Option<(SymbolId, Ty)> {
        use oxc_span::GetSpan;
        let Expression::UnaryExpression(u) = s.discriminant.without_parentheses() else {
            return None;
        };
        if u.operator != UnaryOperator::Typeof {
            return None;
        }
        let Expression::Identifier(id) = u.argument.without_parentheses() else {
            return None;
        };
        let sym = self.sym_of(id)?;
        let orig_ty = self.var_ty_of(sym)?.clone();
        if matches!(orig_ty, Ty::Unknown | Ty::Any | Ty::Error | Ty::Never) {
            return None;
        }
        let base = self.graph.unit(self.file).sym_base;
        let written_in_switch = sym.index().checked_sub(base).is_some_and(|local| {
            let sem = self.sem();
            let scoping = sem.scoping();
            local < scoping.symbols_len()
                && scoping
                    .get_resolved_references(oxc_semantic::SymbolId::from_usize(local))
                    .any(|r| {
                        r.is_write() && {
                            let sp = sem.nodes().kind(r.node_id()).span();
                            sp.start >= s.span.start && sp.end <= s.span.end
                        }
                    })
        });
        if written_in_switch {
            return None;
        }
        Some((sym, orig_ty))
    }

    /// Intersect (or subtract when `negate`) a concrete type with `typeof` tags
    /// inside a `switch (typeof x)` case.
    fn narrow_by_typeof(&mut self, span: Span, orig: &Ty, tags: &[&str], negate: bool) -> Ty {
        match orig {
            Ty::Error | Ty::Never | Ty::Unknown | Ty::Any => orig.clone(),
            Ty::Opt(inner, n) => {
                let inner_res = self.narrow_by_typeof(span, inner, tags, negate);
                let keep_null = n.null && (tags.contains(&"object") != negate);
                let keep_undef = n.undef && (tags.contains(&"undefined") != negate);
                let mut parts = UnionParts::default();
                if inner_res != Ty::Never {
                    self.collect_member(inner_res, &mut parts);
                }
                parts.n.null |= keep_null;
                parts.n.undef |= keep_undef;
                if parts.members.is_empty() && parts.lits.is_empty() && parts.nums.is_empty() {
                    match (parts.n.null, parts.n.undef) {
                        (false, false) => Ty::Never,
                        (true, false) => Ty::Null,
                        (false, true) => Ty::Undef,
                        (true, true) => Ty::Null.opt_with(crate::ty::Nullish { null: false, undef: true }),
                    }
                } else {
                    self.assemble_union(span, parts)
                }
            }
            Ty::Sum(id) => {
                let members = self.a.sums[*id as usize].members.clone();
                let is_object_sum = members == crate::ty::object_members();
                let mut kept = Vec::new();
                for m in &members {
                    if *m == Ty::Described {
                        if !negate {
                            if !is_object_sum && tags.len() == 1 && tags[0] == "bigint" {
                                kept.push(Ty::BigInt);
                            } else if !is_object_sum && tags.len() == 1 && tags[0] == "symbol" {
                                kept.push(Ty::Symbol);
                            } else if tags.len() == 1 && tags[0] == "function" {
                                kept.push(Ty::Fn(Arc::new(crate::ty::FnTy::any_fn())));
                            } else if tags.iter().any(|t| typeof_matches(&Ty::Described, t, is_object_sum) == Some(true)) {
                                kept.push(Ty::Described);
                            }
                        } else {
                            let covered = if is_object_sum {
                                tags.contains(&"object") && tags.contains(&"function")
                            } else {
                                tags.contains(&"object")
                                    && tags.contains(&"function")
                                    && tags.contains(&"bigint")
                                    && tags.contains(&"symbol")
                            };
                            if !covered {
                                kept.push(Ty::Described);
                            }
                        }
                    } else {
                        let hit = tags.iter().any(|t| typeof_matches(m, t, is_object_sum) == Some(true));
                        if hit != negate {
                            kept.push(m.clone());
                        }
                    }
                }
                if kept.is_empty() {
                    Ty::Never
                } else if kept == members || kept.as_slice() == [Ty::Described] {
                    orig.clone()
                } else {
                    let mut parts = UnionParts::default();
                    for m in kept {
                        self.collect_member(m, &mut parts);
                    }
                    self.assemble_union(span, parts)
                }
            }
            other => {
                let hit = tags.iter().any(|t| typeof_matches(other, t, false) == Some(true));
                if hit != negate {
                    orig.clone()
                } else {
                    Ty::Never
                }
            }
        }
    }

    /// Walks a statement list while tracking `const t = typeof x` aliases and
    /// early-exit nullish / aliased-`typeof` guards so patterns such as
    /// `const selfType = typeof self; if (selfType !== "object" && selfType !== "function") return ...;`
    /// narrow `self` (and `that` across `selfType !== typeof that || ...`) cleanly.
    pub(super) fn tc_seq_checked(&mut self, stmts: &'a [Statement<'a>]) {
        let mut typeof_aliases: HashMap<SymbolId, SymbolId> = HashMap::default();
        let mut non_null: HashSet<SymbolId> = HashSet::default();
        let mut narrowed_object: HashSet<SymbolId> = HashSet::default();
        let mut saved_tys: Vec<(SymbolId, Ty)> = Vec::new();

        for st in stmts {
            match st {
                Statement::VariableDeclaration(d) => {
                    self.tc_stmt(st);
                    if d.kind == VariableDeclarationKind::Const {
                        for decl in &d.declarations {
                            if let BindingPattern::BindingIdentifier(bid) = &decl.id
                                && let Some(init) = &decl.init
                                && let Expression::UnaryExpression(u) = init.without_parentheses()
                                && u.operator == UnaryOperator::Typeof
                                && let Expression::Identifier(src_id) = u.argument.without_parentheses()
                                && let (Some(alias_sym), Some(src_sym)) =
                                    (self.binding_sym(bid), self.sym_of(src_id))
                                && self.symbol_unmutated(src_sym)
                            {
                                typeof_aliases.insert(alias_sym, src_sym);
                            }
                        }
                    }
                }
                Statement::IfStatement(s) => {
                    let folded = self.graph.fold_bool(self.file, &s.test);
                    let uses_alias = folded.is_none()
                        && !typeof_aliases.is_empty()
                        && self.expr_uses_typeof_alias(&s.test, &typeof_aliases);
                    if uses_alias {
                        self.tc_cond_with_aliases(&s.test, &typeof_aliases, &non_null, &narrowed_object);
                        if !self.type_params.is_empty()
                            && let Some(Ty::BoolLit(live)) = self.instance_answer(&s.test)
                        {
                            self.a.folded_tests.insert((self.scope, s.test.node_id()), live);
                            if live {
                                self.tc_stmt(&s.consequent);
                            } else if let Some(a) = &s.alternate {
                                self.tc_stmt(a);
                            }
                            continue;
                        }
                        let pos = self.alias_true_narrowings(&s.test, &typeof_aliases, &non_null, &narrowed_object);
                        let mut pos_saved = Vec::new();
                        for (sym, ty) in pos {
                            self.apply_alias_narrow(sym, ty, &mut pos_saved);
                        }
                        self.tc_stmt(&s.consequent);
                        for (sym, orig) in pos_saved.into_iter().rev() {
                            self.set_var_ty(sym, orig);
                        }
                        if let Some(a) = &s.alternate {
                            let neg = self.alias_false_narrowings(&s.test, &typeof_aliases, &non_null, &narrowed_object);
                            let mut neg_saved = Vec::new();
                            for (sym, ty, _) in neg {
                                self.apply_alias_narrow(sym, ty, &mut neg_saved);
                            }
                            self.tc_stmt(a);
                            for (sym, orig) in neg_saved.into_iter().rev() {
                                self.set_var_ty(sym, orig);
                            }
                        }
                    } else {
                        self.tc_stmt(st);
                    }
                    if folded.is_none() && s.alternate.is_none() && self.stmt_returns(&s.consequent) {
                        self.collect_non_null_disjuncts(&s.test, &mut non_null);
                        if !typeof_aliases.is_empty() {
                            let neg = self.alias_false_narrowings(
                                &s.test,
                                &typeof_aliases,
                                &non_null,
                                &narrowed_object,
                            );
                            for (sym, ty, is_obj) in neg {
                                self.apply_alias_narrow(sym, ty, &mut saved_tys);
                                if is_obj {
                                    narrowed_object.insert(sym);
                                }
                            }
                        }
                    }
                }
                _ => self.tc_stmt(st),
            }
        }

        for (sym, orig) in saved_tys.into_iter().rev() {
            self.set_var_ty(sym, orig);
        }
    }

    pub(super) fn symbol_unmutated(&self, sym: SymbolId) -> bool {
        let base = self.graph.unit(self.file).sym_base;
        sym.index().checked_sub(base).is_some_and(|local| {
            let scoping = self.sem().scoping();
            local < scoping.symbols_len()
                && scoping
                    .get_resolved_references(oxc_semantic::SymbolId::from_usize(local))
                    .all(|r| !r.is_write())
        })
    }

    fn apply_alias_narrow(&mut self, sym: SymbolId, target: Ty, saved: &mut Vec<(SymbolId, Ty)>) {
        if !self.symbol_unmutated(sym) {
            return;
        }
        let Some(cur) = self.var_ty_of(sym).cloned() else { return };
        if cur != target && target != Ty::Never && target != Ty::Error {
            saved.push((sym, cur));
            self.set_var_ty(sym, target);
        }
    }

    fn expr_uses_typeof_alias(
        &self,
        e: &Expression<'a>,
        aliases: &HashMap<SymbolId, SymbolId>,
    ) -> bool {
        match e.without_parentheses() {
            Expression::Identifier(id) => self.sym_of(id).is_some_and(|s| aliases.contains_key(&s)),
            Expression::BinaryExpression(b) => {
                self.expr_uses_typeof_alias(&b.left, aliases)
                    || self.expr_uses_typeof_alias(&b.right, aliases)
            }
            Expression::LogicalExpression(l) => {
                self.expr_uses_typeof_alias(&l.left, aliases)
                    || self.expr_uses_typeof_alias(&l.right, aliases)
            }
            Expression::UnaryExpression(u) => self.expr_uses_typeof_alias(&u.argument, aliases),
            _ => false,
        }
    }

    fn tc_cond_with_aliases(
        &mut self,
        e: &'a Expression<'a>,
        aliases: &HashMap<SymbolId, SymbolId>,
        non_null: &HashSet<SymbolId>,
        narrowed_object: &HashSet<SymbolId>,
    ) -> Ty {
        if let Expression::LogicalExpression(l) = e.without_parentheses()
            && matches!(l.operator, LogicalOperator::Or | LogicalOperator::And)
            && self.expr_uses_typeof_alias(&l.left, aliases)
        {
            let lt = self.tc_cond_with_aliases(&l.left, aliases, non_null, narrowed_object);
            let mut local_saved = Vec::new();
            let mut local_obj = narrowed_object.clone();
            if l.operator == LogicalOperator::Or {
                let neg = self.alias_false_narrowings(&l.left, aliases, non_null, narrowed_object);
                for (sym, ty, is_obj) in neg {
                    self.apply_alias_narrow(sym, ty, &mut local_saved);
                    if is_obj {
                        local_obj.insert(sym);
                    }
                }
            } else {
                let pos = self.alias_true_narrowings(&l.left, aliases, non_null, narrowed_object);
                for (sym, ty) in pos {
                    self.apply_alias_narrow(sym, ty, &mut local_saved);
                }
            }
            let rt = self.tc_cond_with_aliases(&l.right, aliases, non_null, &local_obj);
            for (sym, orig) in local_saved.into_iter().rev() {
                self.set_var_ty(sym, orig);
            }
            let out = if lt == Ty::Bool && rt == Ty::Bool {
                Ty::Bool
            } else {
                self.join_types(vec![lt, rt]).unwrap_or(Ty::Bool)
            };
            return self.set_ty(e.node_id(), out);
        }
        let t = self.tc_expr(e, None);
        if !(t.is_bool() || t.is_num() || t.is_str() || t.is_opt() || t.is_ptr())
            && !matches!(t, Ty::Error | Ty::Never)
        {
            let shown = self.a.show(&t).to_string();
            self.err(e.span(), format!("`{shown}` is not usable as a condition"));
        }
        t
    }

    fn collect_non_null_disjuncts(&self, e: &'a Expression<'a>, non_null: &mut HashSet<SymbolId>) {
        match e.without_parentheses() {
            Expression::LogicalExpression(l) if l.operator == LogicalOperator::Or => {
                self.collect_non_null_disjuncts(&l.left, non_null);
                self.collect_non_null_disjuncts(&l.right, non_null);
            }
            Expression::BinaryExpression(b)
                if matches!(b.operator, BinaryOperator::Equality | BinaryOperator::StrictEquality) =>
            {
                let is_null_or_undef = |expr: &'a Expression<'a>| {
                    matches!(expr.without_parentheses(), Expression::NullLiteral(_))
                        || matches!(
                            expr.without_parentheses(),
                            Expression::Identifier(id) if id.name == "undefined" && self.sym_of(id).is_none()
                        )
                };
                let target = if is_null_or_undef(&b.right) {
                    Some(&b.left)
                } else if is_null_or_undef(&b.left) {
                    Some(&b.right)
                } else {
                    None
                };
                if let Some(t) = target
                    && let Expression::Identifier(id) = t.without_parentheses()
                    && let Some(sym) = self.sym_of(id)
                    && self.symbol_unmutated(sym)
                {
                    let proves_non_null = b.operator == BinaryOperator::Equality
                        || matches!(b.left.without_parentheses(), Expression::NullLiteral(_))
                        || matches!(b.right.without_parentheses(), Expression::NullLiteral(_));
                    if proves_non_null {
                        non_null.insert(sym);
                    }
                }
            }
            _ => {}
        }
    }

    fn alias_typeof_eq(
        &self,
        e: &'a Expression<'a>,
        aliases: &HashMap<SymbolId, SymbolId>,
    ) -> Option<(SymbolId, &'a str, bool)> {
        let Expression::BinaryExpression(b) = e.without_parentheses() else { return None };
        let negated = match b.operator {
            BinaryOperator::StrictEquality | BinaryOperator::Equality => false,
            BinaryOperator::StrictInequality | BinaryOperator::Inequality => true,
            _ => return None,
        };
        let extract = |lhs: &'a Expression<'a>, rhs: &'a Expression<'a>| -> Option<(SymbolId, &'a str)> {
            let Expression::Identifier(id) = lhs.without_parentheses() else { return None };
            let src = *aliases.get(&self.sym_of(id)?)?;
            let Expression::StringLiteral(sl) = rhs.without_parentheses() else { return None };
            Some((src, sl.value.as_str()))
        };
        let (src, tag) = extract(&b.left, &b.right).or_else(|| extract(&b.right, &b.left))?;
        Some((src, tag, negated))
    }

    fn alias_typeof_cmp_other(
        &self,
        e: &'a Expression<'a>,
        aliases: &HashMap<SymbolId, SymbolId>,
    ) -> Option<(SymbolId, SymbolId, bool)> {
        let Expression::BinaryExpression(b) = e.without_parentheses() else { return None };
        let negated = match b.operator {
            BinaryOperator::StrictEquality | BinaryOperator::Equality => false,
            BinaryOperator::StrictInequality | BinaryOperator::Inequality => true,
            _ => return None,
        };
        let extract = |lhs: &'a Expression<'a>, rhs: &'a Expression<'a>| -> Option<(SymbolId, SymbolId)> {
            let Expression::Identifier(aid) = lhs.without_parentheses() else { return None };
            let src = *aliases.get(&self.sym_of(aid)?)?;
            let Expression::UnaryExpression(u) = rhs.without_parentheses() else { return None };
            if u.operator != UnaryOperator::Typeof {
                return None;
            }
            let Expression::Identifier(yid) = u.argument.without_parentheses() else { return None };
            let other = self.sym_of(yid)?;
            Some((src, other))
        };
        let (src, other) = extract(&b.left, &b.right).or_else(|| extract(&b.right, &b.left))?;
        Some((src, other, negated))
    }

    fn narrow_for_alias_tags(
        &mut self,
        sym: SymbolId,
        tags: &[&str],
        non_null: &HashSet<SymbolId>,
    ) -> Option<(Ty, bool)> {
        let orig = self.var_ty_of(sym)?.clone();
        if matches!(orig, Ty::Unknown | Ty::Any) {
            let has_obj = tags.contains(&"object");
            let has_fn = tags.contains(&"function");
            if tags.len() == 1 {
                let ty = match tags[0] {
                    "string" => Ty::Str,
                    "number" => Ty::Num,
                    "boolean" => Ty::Bool,
                    "bigint" => Ty::BigInt,
                    "symbol" => Ty::Symbol,
                    "undefined" => Ty::Undef,
                    "function" => Ty::Fn(Arc::new(crate::ty::FnTy::any_fn())),
                    "object" => {
                        let obj = Ty::Sum(self.intern_sum(crate::ty::object_members()));
                        if non_null.contains(&sym) {
                            return Some((obj, true));
                        }
                        return Some((obj.opt_with(crate::ty::Nullish::NULL), false));
                    }
                    _ => return None,
                };
                return Some((ty, false));
            }
            if has_obj && has_fn && tags.len() == 2 && non_null.contains(&sym) {
                let obj = Ty::Sum(self.intern_sum(crate::ty::object_members()));
                return Some((obj, true));
            }
            return None;
        }
        let narrowed = self.narrow_by_typeof(Span::default(), &orig, tags, false);
        let narrowed = if non_null.contains(&sym) {
            match narrowed {
                Ty::Null => Ty::Never,
                Ty::Opt(t, n) if n.null => {
                    if n.undef {
                        Ty::Opt(t, crate::ty::Nullish::UNDEF)
                    } else {
                        Arc::unwrap_or_clone(t)
                    }
                }
                other => other,
            }
        } else {
            narrowed
        };
        let is_obj = tags.contains(&"object") && non_null.contains(&sym);
        (narrowed != orig && narrowed != Ty::Never).then_some((narrowed, is_obj))
    }

    /// Narrowings guaranteed when `e` evaluates to `false` (e.g. RHS of `||`,
    /// `else` branch, or statements after an exiting `if (e) return ...`).
    fn alias_false_narrowings(
        &mut self,
        e: &'a Expression<'a>,
        aliases: &HashMap<SymbolId, SymbolId>,
        non_null: &HashSet<SymbolId>,
        narrowed_object: &HashSet<SymbolId>,
    ) -> Vec<(SymbolId, Ty, bool)> {
        let mut out = Vec::new();
        let mut disjuncts = Vec::new();
        fn split_or<'x>(e: &'x Expression<'x>, out: &mut Vec<&'x Expression<'x>>) {
            match e.without_parentheses() {
                Expression::LogicalExpression(l) if l.operator == LogicalOperator::Or => {
                    split_or(&l.left, out);
                    split_or(&l.right, out);
                }
                other => out.push(other),
            }
        }
        split_or(e, &mut disjuncts);
        for d in disjuncts {
            // `!d` means every conjunct in `d` cannot all be true.
            // Specifically: `!(t !== "object" && t !== "function")` => `t === "object" || t === "function"`.
            let mut conjuncts = Vec::new();
            fn split_and<'x>(e: &'x Expression<'x>, out: &mut Vec<&'x Expression<'x>>) {
                match e.without_parentheses() {
                    Expression::LogicalExpression(l) if l.operator == LogicalOperator::And => {
                        split_and(&l.left, out);
                        split_and(&l.right, out);
                    }
                    other => out.push(other),
                }
            }
            split_and(d, &mut conjuncts);
            if let Some((src, other, true)) = self.alias_typeof_cmp_other(d, aliases)
                && narrowed_object.contains(&src)
                && non_null.contains(&other)
                && let Some((ty, is_obj)) = self.narrow_for_alias_tags(other, &["object", "function"], non_null)
            {
                out.push((other, ty, is_obj));
                continue;
            }
            let mut target_sym: Option<SymbolId> = None;
            let mut tags: Vec<&str> = Vec::new();
            let mut all_neg_eq = !conjuncts.is_empty();
            for c in &conjuncts {
                if let Some((src, tag, true)) = self.alias_typeof_eq(c, aliases) {
                    if target_sym.is_none() || target_sym == Some(src) {
                        target_sym = Some(src);
                        if !tags.contains(&tag) {
                            tags.push(tag);
                        }
                    } else {
                        all_neg_eq = false;
                        break;
                    }
                } else {
                    all_neg_eq = false;
                    break;
                }
            }
            if all_neg_eq
                && let Some(sym) = target_sym
                && let Some((ty, is_obj)) = self.narrow_for_alias_tags(sym, &tags, non_null)
            {
                out.push((sym, ty, is_obj));
            }
        }
        out
    }

    /// Narrowings guaranteed when `e` evaluates to `true` (e.g. `if (e)` body
    /// or RHS of `&&`).
    fn alias_true_narrowings(
        &mut self,
        e: &'a Expression<'a>,
        aliases: &HashMap<SymbolId, SymbolId>,
        non_null: &HashSet<SymbolId>,
        narrowed_object: &HashSet<SymbolId>,
    ) -> Vec<(SymbolId, Ty)> {
        let mut out = Vec::new();
        let mut conjuncts = Vec::new();
        fn split_and<'x>(e: &'x Expression<'x>, out: &mut Vec<&'x Expression<'x>>) {
            match e.without_parentheses() {
                Expression::LogicalExpression(l) if l.operator == LogicalOperator::And => {
                    split_and(&l.left, out);
                    split_and(&l.right, out);
                }
                other => out.push(other),
            }
        }
        split_and(e, &mut conjuncts);
        for c in conjuncts {
            if let Some((src, other, false)) = self.alias_typeof_cmp_other(c, aliases)
                && narrowed_object.contains(&src)
                && non_null.contains(&other)
                && let Some((ty, _)) = self.narrow_for_alias_tags(other, &["object", "function"], non_null)
            {
                out.push((other, ty));
                continue;
            }
            let mut disjuncts = Vec::new();
            fn split_or<'x>(e: &'x Expression<'x>, out: &mut Vec<&'x Expression<'x>>) {
                match e.without_parentheses() {
                    Expression::LogicalExpression(l) if l.operator == LogicalOperator::Or => {
                        split_or(&l.left, out);
                        split_or(&l.right, out);
                    }
                    other => out.push(other),
                }
            }
            split_or(c, &mut disjuncts);
            let mut target_sym: Option<SymbolId> = None;
            let mut tags: Vec<&str> = Vec::new();
            let mut all_pos_eq = !disjuncts.is_empty();
            for d in &disjuncts {
                if let Some((src, tag, false)) = self.alias_typeof_eq(d, aliases) {
                    if target_sym.is_none() || target_sym == Some(src) {
                        target_sym = Some(src);
                        if !tags.contains(&tag) {
                            tags.push(tag);
                        }
                    } else {
                        all_pos_eq = false;
                        break;
                    }
                } else {
                    all_pos_eq = false;
                    break;
                }
            }
            if all_pos_eq
                && let Some(sym) = target_sym
                && let Some((ty, _)) = self.narrow_for_alias_tags(sym, &tags, non_null)
            {
                out.push((sym, ty));
            }
        }
        out
    }

    /// Binds every name a pattern introduces. Array elements are
    /// `T | undefined` because an array may be shorter than the pattern, which
    /// is what `tsc --noUncheckedIndexedAccess` says too.
    fn bind_pattern(&mut self, pat: &'a BindingPattern<'a>, ty: Ty, mutable: bool) {
        if let BindingPattern::ObjectPattern(p) = pat {
            self.pattern_parents.insert(p.node_id(), ty.clone());
        } else if let BindingPattern::ArrayPattern(p) = pat {
            self.pattern_parents.insert(p.node_id(), ty.clone());
        }
        match pat {
            BindingPattern::BindingIdentifier(id) => {
                if let Some(s) = self.binding_sym(id) {
                    self.set_var_ty(s, ty);
                    self.a.var_mut.insert(s, mutable);
                }
            }
            BindingPattern::AssignmentPattern(ap) => {
                let inner = self.tc_default(ty, &ap.right);
                self.bind_pattern(&ap.left, inner, mutable);
            }
            // `const { join, sep } = builtin.path`: a module's members taken
            // out by name, which is what `import { join, sep }` binds.
            BindingPattern::ObjectPattern(op) if let Ty::Module(m) = ty.inner() && op.rest.is_none() => {
                let m = *m;
                let shown = self.a.show(&ty).to_string();
                for prop in &op.properties {
                    let (Some(name), BindingPattern::BindingIdentifier(id)) = (prop_name(&prop.key), &prop.value) else {
                        self.err(prop.span, format!("a member of `{shown}` is taken out by its name, to a name"));
                        continue;
                    };
                    // Taken out it is an import, which nothing can assign:
                    // a parameter or a `let` is one as long as nothing does.
                    let written = id.symbol_id.get().is_none_or(|s| self.sem().scoping().symbol_is_mutated(s));
                    if mutable && written {
                        self.err(prop.span, format!("`{}` is a member of `{shown}`, and a name it is taken out to is not assigned", id.name));
                        continue;
                    }
                    self.bind_import(m, &name, id.name.as_str(), id, prop.span, false);
                }
            }
            BindingPattern::ObjectPattern(op) => {
                if let Some(rest) = &op.rest {
                    let named: Vec<String> = op.properties.iter().filter_map(|p| prop_name(&p.key)).collect();
                    match self.object_rest_ty(rest.node_id(), &ty, &named) {
                        Some(left) => self.bind_pattern(&rest.argument, left, mutable),
                        None => self.err(rest.span, format!("the rest of a `{}` is not supported", self.a.show(&ty))),
                    }
                }
                for prop in &op.properties {
                    if prop.computed {
                        self.err(prop.span, "computed keys are not supported here");
                        continue;
                    }
                    let Some(name) = prop_name(&prop.key) else { continue };
                    let ft = self.tc_member_of(ty.clone(), &name, prop.span);
                    let ft = self.flow_binding_ty(prop.node_id(), prop.span, &ft).unwrap_or(ft);
                    self.bind_pattern(&prop.value, ft, mutable);
                }
            }
            BindingPattern::ArrayPattern(ap) => {
                if ty == Ty::Any {
                    for binding in ap.elements.iter().flatten() { self.bind_pattern(binding, Ty::Any, mutable); }
                    if let Some(rest) = &ap.rest {
                        self.bind_pattern(&rest.argument, Ty::Array(Arc::new(Ty::Any)), mutable);
                    }
                    return;
                }
                if let Some(rest) = &ap.rest {
                    match self.element_rest(&ty, ap.elements.len()) {
                        Ok(t) => self.bind_pattern(&rest.argument, t, mutable),
                        Err(msg) => self.err(rest.span, msg),
                    }
                }
                let mut refused = false;
                for (i, el) in ap.elements.iter().enumerate() {
                    let Some(el) = el else { continue };
                    let t = match self.element_type(&ty, super::element::At::Pattern(i), false) {
                        Ok(t) => t,
                        Err(msg) => {
                            if !refused {
                                self.err(ap.span, msg);
                                refused = true;
                            }
                            Ty::Error
                        }
                    };
                    self.bind_pattern(el, t, mutable);
                }
            }
        }
    }

    /// Types an initializer with its own binding marked, so that a closure
    /// written inside it captures the name by cell rather than by value.
    fn init_scope<T>(
        &mut self,
        id: &'a oxc_ast::ast::BindingIdentifier<'a>,
        f: impl FnOnce(&mut Self) -> T,
    ) -> T {
        let pushed = self.binding_sym(id);
        if let Some(s) = pushed {
            self.initializing.push(s);
        }
        let out = f(self);
        if pushed.is_some() {
            self.initializing.pop();
        }
        out
    }

    /// Records a binding's type before its initializer is typed, so that a
    /// callback written inside that initializer can name it.
    ///
    /// Only the type: everything else about the declaration, the mutability
    /// and the pattern binding, is decided after as it was, and the same
    /// `set_var_ty` runs again there with the same answer.
    fn pre_bind(
        &mut self,
        id: &'a oxc_ast::ast::BindingIdentifier<'a>,
        ty: &Ty,
        kind: VariableDeclarationKind,
    ) {
        if *ty == Ty::Void {
            return;
        }
        if let Some(s) = self.binding_sym(id) {
            self.set_var_ty(s, ty.clone());
            self.a.var_mut.insert(s, kind != VariableDeclarationKind::Const);
        }
    }

    /// What a call answers, where that is decided by the table rather than by
    /// the arguments.
    ///
    /// A member with a `from` rule reads its arguments, so its answer is not
    /// known until they are typed and this says nothing about it. Everything
    /// else declares its result on the line, and a module function has no
    /// receiver for that result to depend on, so reading it costs nothing and
    /// cannot disagree with what typing the call will conclude.
    fn predicted_ty(&mut self, e: &'a Expression<'a>) -> Option<Ty> {
        let Expression::CallExpression(c) = e.without_parentheses() else { return None };
        // A generic call whose type arguments are all written out and whose
        // declaration names a return type (`const S = Schema.suspend<A, B>(() => ...)`):
        // resolve the return type quietly before checking the initializer so
        // recursive references inside the arguments see the real type.
        if let Some(targs) = c.type_arguments.as_deref() {
            let file = self.file as usize;
            let generic = match c.callee.without_parentheses() {
                Expression::Identifier(id) => self.generic_fns[file].get(id.name.as_str()).cloned(),
                Expression::StaticMemberExpression(m) => match self.module_of(&m.object) {
                    Some(Dep::File(home)) => self.exports[home as usize]
                        .get(m.property.name.as_str())
                        .and_then(|ex| ex.generic_fn.clone()),
                    _ => None,
                },
                _ => None,
            };
            let resolve_ret = |me: &mut Self,
                               target_file: FileId,
                               env: &[HashMap<String, Ty>],
                               params: &[TypeParam<'a>],
                               ret_ty_ast: &'a TSType<'a>|
             -> Option<Ty> {
                if targs.params.len() != params.len() {
                    return None;
                }
                let before_errors = me.errors.len();
                let before_quiet = me.quiet_errors;
                let quiet = std::mem::replace(&mut me.quiet, true);
                let mut bindings: HashMap<String, Ty> = HashMap::default();
                for (p, w) in params.iter().zip(targs.params.iter()) {
                    bindings.insert(p.name.clone(), me.resolve(w));
                }
                let save = me.file;
                let depth = me.type_params.len();
                me.file = target_file;
                me.type_params.extend(env.iter().cloned());
                me.type_params.push(bindings);
                let ty = me.resolve(ret_ty_ast);
                me.type_params.truncate(depth);
                me.file = save;
                me.quiet = quiet;
                let failed = me.errors.len() > before_errors || me.quiet_errors > before_quiet;
                me.errors.truncate(before_errors);
                me.quiet_errors = before_quiet;
                if !failed && !matches!(ty, Ty::Error | Ty::Void | Ty::Num) {
                    Some(ty)
                } else {
                    None
                }
            };
            if let Some(g) = generic
                && let Some(ret) = g.decl.return_type()
                && let Some(ty) = resolve_ret(self, g.file, &[], &g.params, &ret.type_annotation)
            {
                return Some(ty);
            }
            if let Some(sym) = self.value_symbol(&c.callee)
                && let Some(Ty::Fn(ft)) = self.var_ty_of(sym).cloned()
                && let Some(set) = ft.overloads
                && let Some(member) = self.generic_sets.get(&set).and_then(|ms| {
                    ms.iter()
                        .flatten()
                        .find(|m| targs.params.len() == m.params.len() && m.decl.ret.is_some())
                        .cloned()
                })
                && let Some(ret_ty_ast) = member.decl.ret
                && let Some(ty) = resolve_ret(self, member.file, &member.env, &member.params, ret_ty_ast)
            {
                return Some(ty);
            }
            if let Some((g, _)) = self.generic_alias(&c.callee)
                && let Some(ret) = g.decl.return_type()
                && let Some(ty) = resolve_ret(self, g.file, &[], &g.params, &ret.type_annotation)
            {
                return Some(ty);
            }
        }
        let m = match &c.callee {
            // `readFileSync(...)` imported by name, and `setInterval(...)`,
            // which is a global and so has no symbol to look up at all: a name
            // that binds to nothing is one of the free functions, and those are
            // the surface with no name.
            Expression::Identifier(id) => match self.sym_of(id) {
                Some(sym) => {
                    let (module, member) = self.a.imports.get(&sym)?.clone();
                    crate::api::find(&module, &member)?
                }
                None => crate::api::find("", id.name.as_str())?,
            },
            // `fs.readFileSync(...)` through the module object.
            Expression::StaticMemberExpression(m) => {
                let Some(Dep::Builtin(module)) = self.module_of(&m.object) else {
                    return None;
                };
                crate::api::find(module, m.property.name.as_str())?
            }
            _ => return None,
        };
        if m.ret_from.is_some() || m.lower.unbuilt(m.surface, m.name).is_some() {
            return None;
        }
        let t = (m.ret)(&Ty::Void);
        (t != Ty::Void && t != Ty::Num).then_some(t)
    }

    /// The type of a function written out in full, which is known before its
    /// body is read: `const fact = (n: number): number => n * fact(n - 1)`
    /// names itself in that body, and a name with no type yet reads as the
    /// default, which said "`number` is not callable" of a function.
    fn written_signature(&mut self, e: &'a Expression<'a>) -> Option<Ty> {
        let (params, ret, generic) = match e.without_parentheses() {
            Expression::ArrowFunctionExpression(f) => (&f.params, f.return_type.as_deref(), f.type_parameters.is_some()),
            Expression::FunctionExpression(f) => (&f.params, f.return_type.as_deref(), f.type_parameters.is_some()),
            _ => return None,
        };
        let ret = ret?;
        let rest = params.rest.as_ref();
        if generic
            || rest.is_some_and(|r| r.type_annotation.is_none())
            || params.items.iter().any(|p| p.type_annotation.is_none())
        {
            return None;
        }
        let min = super::decl::required_args(params);
        let types = self.param_types(params);
        let ret = self.resolve(&ret.type_annotation);
        // A rest written as a tuple is the lambda's parameters one by one,
        // the shape `FnTy::spread_tuple_rest` gives the type: a once wrapper
        // that takes itself off its list names itself in its own body.
        let sig = crate::ty::FnTy::with_rest(types, ret, min, rest.is_some()).spread_tuple_rest();
        Some(Ty::Fn(Arc::new(sig)))
    }

    /// A binding's annotation, held as possibly absent where the last
    /// reading found it handed a value that may be (`absent_past`).
    fn declared_binding(&mut self, id: &BindingIdentifier<'a>, annotation: &'a TSType<'a>) -> Ty {
        let ty = self.resolve(annotation);
        match self.binding_sym(id) {
            Some(sym) if self.absent_past.contains(&sym) && !ty.is_opt() => ty.opt_with(Nullish::UNDEF),
            _ => ty,
        }
    }

    fn tc_var_decl(&mut self, decl: &'a VariableDeclaration<'a>) {
        // `using` and `await using` are Explicit Resource Management, which is
        // ES2027 and not built. They parsed as an ordinary binding and were
        // compiled as one, so the declaration succeeded and the disposal never
        // ran: a program that closed a handle at scope exit leaked it and was
        // told nothing. That is the divergence this project exists to refuse,
        // so it is refused by name until the disposal is built.
        //
        // `src/api/dispose.rs` carries what is in the way. The scope exit
        // itself is the interesting half: reverse declaration order, on the
        // throwing path as well as the normal one, which is where the release
        // this compiler already emits through its landing pads has to be
        // ordered against a call the program can see.
        if decl.kind == VariableDeclarationKind::AwaitUsing {
            self.err(
                decl.span,
                "`await using` is declared and not built: its disposal is awaited, so a \
                 scope holding one suspends where it exits and every path out of it \
                 becomes a state the coroutine has to carry. `using` is built; a resource \
                 that closes asynchronously wants an explicit `await` for now",
            );
        }
        for d in &decl.declarations {
            if self.a.js_enum_decls.contains(&d.node_id()) {
                continue;
            }
            // A specialized prototype-factory call site (`const exitSucceed = makeExit({...})`)
            // is typed under its own concrete class and scope in `tc_factory_sites` so its
            // methods bind `this` to `C$k` rather than the factory's erased contextual type.
            if let Some(&site_sym) = self.a.factory_site_decls.get(&d.node_id())
                && let Some(site) = self.a.factory_sites.get(&site_sym)
            {
                let fn_ty = self.a.var_ty.get(&site_sym).cloned().unwrap_or_else(|| {
                    Ty::Fn(Arc::new(crate::ty::FnTy::with_rest(
                        site.params.clone(),
                        site.ret_ty.clone(),
                        site.min_args,
                        site.rest,
                    )))
                });
                self.set_var_ty(site_sym, fn_ty.clone());
                if let Some(init) = &d.init {
                    self.set_ty(init.node_id(), fn_ty);
                }
                continue;
            }
            // A declarator that names a module was bound when imports were
            // collected. There is no value to check. Collecting walks the
            // statements a module's top level runs, so one inside a function,
            // `const { f } = await import("./m.ts")`, is bound here.
            if self.module_binding(d) {
                if self.cur_fn.is_some()
                    && let Some(dep) = d.init.as_ref()
                        .and_then(crate::loader::module_specifier)
                        .and_then(|spec| self.dep_of(spec))
                {
                    self.bind_module_pattern(&d.id, dep);
                }
                continue;
            }
            if let BindingPattern::BindingIdentifier(id) = &d.id
                && let Some(Expression::ClassExpression(class)) = d.init.as_ref().map(Expression::without_parentheses)
                && class.type_parameters.is_some()
                && let Some(sym) = self.binding_sym(id)
            {
                self.local_generic_class(class, id.name.as_str(), sym, decl.kind == VariableDeclarationKind::Const);
                continue;
            }
            let mutable = decl.kind != VariableDeclarationKind::Const;
            if !mutable
                && let BindingPattern::BindingIdentifier(id) = &d.id
                && let Some(Expression::TSAsExpression(cast)) = d.init.as_ref().map(Expression::without_parentheses)
                && !super::expr::is_const_assertion(&cast.type_annotation)
                && let Some(sym) = self.binding_sym(id)
            {
                // Read off the check stage rather than typed here: typing the
                // expression ahead of the declaration does it without the hint
                // the declaration gives, and an arrow cast to a signature
                // took its parameters from nothing.
                let from = self
                    .checked_lowered(cast.expression.node_id(), cast.expression.span())
                    .unwrap_or(Ty::Unknown);
                let to = self.resolve(&cast.type_annotation);
                if !from.is_opt()
                    && let Some(base) = Self::downcast_base(&self.a, &from, &to)
                    && self.a.classes.contains_key(&base)
                {
                    self.a.deferred_casts.insert(cast.node_id());
                    self.a.deferred_bindings.insert(sym, base);
                    if let Ty::Class(target) = to.inner() {
                        self.a.deferred_targets.insert(target.clone());
                    }
                }
            }
            if !matches!(d.id, BindingPattern::BindingIdentifier(_)) {
                let ty = match (&d.type_annotation, &d.init) {
                    (Some(a), Some(e)) => {
                        let want = self.resolve(&a.type_annotation);
                        let got = self.tc_expr(e, Some(&want));
                        self.check_assign(e.span(), &got, &want);
                        want
                    }
                    (Some(a), None) => self.resolve(&a.type_annotation),
                    (None, Some(e)) => {
                        if let BindingPattern::ObjectPattern(op) = &d.id
                            && op.rest.is_none()
                            && let Some(left) = empty_fallback(e)
                        {
                            let held = self.tc_expr(left, None);
                            self.a.empty_fallback.insert(e.node_id());
                            let present = held.inner().clone();
                            for prop in &op.properties {
                                let Some(name) = prop_name(&prop.key).filter(|_| !prop.computed) else {
                                    self.err(prop.span, "computed keys are not supported here");
                                    continue;
                                };
                                let ft = self.tc_member_of(present.clone(), &name, prop.span);
                                self.bind_pattern(&prop.value, ft.opt(), mutable);
                            }
                            continue;
                        }
                        let listed = match (&d.id, e.without_parentheses()) {
                            (BindingPattern::ArrayPattern(_), Expression::ArrayExpression(list)) => Some(list.node_id()),
                            _ => None,
                        };
                        let tuple_hint = if matches!(&d.id, BindingPattern::ArrayPattern(_)) && listed.is_none() {
                            self.checked_lowered(e.node_id(), e.span())
                                .filter(|t| matches!(t, Ty::Tuple(_)) && !t.refused())
                        } else {
                            None
                        };
                        let outer = self.tuple_context;
                        self.tuple_context = listed.or(outer);
                        let got = self.tc_expr(e, tuple_hint.as_ref());
                        self.tuple_context = outer;
                        got
                    }
                    (None, None) => {
                        self.err(d.span, "a destructuring declaration needs an initializer");
                        Ty::Error
                    }
                };
                self.bind_pattern(&d.id, ty, mutable);
                continue;
            }
            let BindingPattern::BindingIdentifier(id) = &d.id else { continue };
            // `const k = Symbol.for("s")` is the one symbol it names, and an
            // annotation saying `unique symbol` said no more than that: the
            // initialiser is typed for its own sake and the binding takes
            // the name, which is what `[k]` and `x === k` read. One
            // annotated `symbol` is a symbol like any other, as `tsc` says.
            let unique = (decl.kind == VariableDeclarationKind::Const)
                .then(|| self.unique_symbol_init(d))
                .flatten()
                .filter(|_| match &d.type_annotation {
                    Some(a) => matches!(self.resolve(&a.type_annotation), Ty::UniqueSym(_)),
                    None => true,
                });
            let dts_ty = if d.type_annotation.is_none()
                && self.cur_fn.is_none()
                && self.graph.unit(self.file).types.is_some()
            {
                self.var_typed_by(id.name.as_str(), false)
            } else {
                None
            };
            let ty = match (&d.type_annotation, &d.init) {
                (_, Some(e)) if unique.is_some() => {
                    let u = unique.clone().expect("checked");
                    self.pre_bind(id, &u, decl.kind);
                    self.init_scope(id, |me| me.tc_expr(e, None));
                    self.a.ty.insert(e.node_id(), u.clone());
                    u
                }
                (None, Some(e))
                    if dts_ty.is_some()
                        && !self.binding_sym(id).is_some_and(|s| self.a.proto_ctors.contains_key(&s)) =>
                {
                    let want = dts_ty.expect("checked");
                    self.pre_bind(id, &want, decl.kind);
                    let got = self.init_scope(id, |me| me.tc_expr(e, Some(&want)));
                    self.check(e.span(), &got, &want);
                    want
                }
                (None, None) if dts_ty.is_some() => dts_ty.expect("checked"),
                (Some(_), Some(e))
                    if self.binding_sym(id).is_some_and(|s| self.a.proto_ctors.contains_key(&s)) =>
                {
                    self.init_scope(id, |me| me.tc_expr(e, None))
                }
                (Some(a), Some(e)) => {
                    let want = self.declared_binding(id, &a.type_annotation);
                    let want = match self.binding_sym(id) {
                        Some(s) => self.widen_local_array(s, want),
                        None => want,
                    };
                    // Bound before the initializer is typed, not after.
                    //
                    // `const server = http.createServer((req, res) => { ...
                    // server ... })` is the shape node's own documentation is
                    // written in, and it works there because the callback runs
                    // later: by the time it does, the binding exists. Typing
                    // the initializer first meant the body saw a name with no
                    // type yet and every use of it was an error.
                    //
                    // What makes this sound is that nothing here depends on
                    // the initializer: the annotation already said what the
                    // type is, and the check below still holds the initializer
                    // to it.
                    self.pre_bind(id, &want, decl.kind);
                    let got = self.init_scope(id, |me| me.tc_expr(e, Some(&want)));
                    self.check(e.span(), &got, &want);
                    want
                }
                (Some(a), None) => {
                    let want = self.declared_binding(id, &a.type_annotation);
                    match self.binding_sym(id) {
                        Some(s) => self.widen_local_array(s, want),
                        None => want,
                    }
                }
                // `let aliases = {}` that is only ever assigned records of
                // one type is a record of that type which starts empty.
                // `tsc` types the binding `{}`, which takes any of them and
                // is given back as the record wherever one is wanted; a
                // layout with no properties could hold none of them, so the
                // binding is what it is assigned.
                // `let m = undefined`, which `tsc` types as it types `let m;`:
                // by what is assigned to it, each read at its own point.
                (None, Some(e))
                    if decl.kind != VariableDeclarationKind::Const
                        && (matches!(e.without_parentheses(), Expression::Identifier(u) if u.name == "undefined")
                            || matches!(e.without_parentheses(), Expression::NullLiteral(_)))
                        && let Some(assigned) = self.checked_assigned(id) =>
                {
                    let want = match e.without_parentheses() {
                        Expression::NullLiteral(_) => {
                            let mut parts = UnionParts::default();
                            self.collect_member(assigned, &mut parts);
                            self.collect_member(Ty::Null, &mut parts);
                            self.assemble_union(e.span(), parts)
                        }
                        _ => assigned,
                    };
                    self.pre_bind(id, &want, decl.kind);
                    let got = self.init_scope(id, |me| me.tc_expr(e, Some(&want)));
                    self.check(e.span(), &got, &want);
                    want
                }
                (None, Some(e))
                    if decl.kind == VariableDeclarationKind::Let
                        && matches!(e.without_parentheses(), Expression::ObjectExpression(o) if o.properties.is_empty())
                        && let Some(want) = self
                            .checked_assigned(id)
                            .map(|assigned| assigned.inner().clone())
                            .filter(|assigned| matches!(assigned, Ty::Dict(_))) =>
                {
                    self.pre_bind(id, &want, decl.kind);
                    let got = self.init_scope(id, |me| me.tc_expr(e, Some(&want)));
                    self.check(e.span(), &got, &want);
                    want
                }
                (None, Some(e)) => {
                    // The same, for an initializer whose type can be known
                    // without reading it: a call to a member the table
                    // declares answers what its line says, and that is decided
                    // before any argument is typed. `predicted_ty` is where
                    // the conditions for that are.
                    let mut provisional = None;
                    if let Some(t) = self.predicted_ty(e).or_else(|| self.written_signature(e)) {
                        let t = match self.binding_sym(id) {
                            Some(s) => self.with_expando(s, t),
                            None => t,
                        };
                        self.pre_bind(id, &t, decl.kind);
                    } else if decl.kind == VariableDeclarationKind::Const
                        && let Some(s) = self.binding_sym(id)
                    {
                        provisional = self.init_scope(id, |me| me.self_typed_fn(s, e));
                    }
                    // An empty container looks at what is put into it, and
                    // what is put into it names this binding.
                    let here = self.binding_sym(id).map(|s| (s, None));
                    let outer = std::mem::replace(&mut self.bound_to, here);
                    let got = self.init_scope(id, |me| me.tc_expr(e, None));
                    self.bound_to = outer;
                    let got = if let Some(s) = self.binding_sym(id)
                        && self.local_elem_widened(s).is_some()
                        && matches!(got.inner(), Ty::Array(_))
                    {
                        let widened = self.widen_local_array(s, got.clone());
                        if widened != got {
                            let retyped = self.init_scope(id, |me| me.tc_expr(e, Some(&widened)));
                            self.check(e.span(), &retyped, &widened);
                            widened
                        } else {
                            got
                        }
                    } else {
                        got
                    };
                    if let Some(first) = &provisional {
                        self.self_typed_agrees(first, &got, id.name.as_str(), e.span());
                    }
                    // In JS units, a mutable `let x = null;` that is reassigned
                    // later widens to include its assigned type (or `any`).
                    if decl.kind != VariableDeclarationKind::Const
                        && self.graph.unit(self.file).program.source_type.is_javascript()
                        && got == Ty::Null
                        && self.sem().scoping().symbol_is_mutated(id.symbol_id())
                    {
                        match self.checked_assigned(id) {
                            Some(t) if !matches!(t, Ty::Null | Ty::Error | Ty::Never | Ty::Void) => {
                                let t = if matches!(t.inner(), Ty::Array(e) if **e == Ty::Never) {
                                    match t.nullish() {
                                        Some(n) => Ty::Array(Arc::new(Ty::Any)).opt_with(n),
                                        None => Ty::Array(Arc::new(Ty::Any)),
                                    }
                                } else {
                                    t
                                };
                                let mut parts = UnionParts::default();
                                self.collect_member(Ty::Null, &mut parts);
                                self.collect_member(t, &mut parts);
                                self.assemble_union(d.span, parts)
                            }
                            _ => Ty::Any,
                        }
                    } else if decl.kind != VariableDeclarationKind::Const
                        && self.graph.unit(self.file).program.source_type.is_javascript()
                        && matches!(got.widen_lits(), Ty::Num | Ty::Str | Ty::Bool)
                        && let Some(tsym) = self.binding_sym(id)
                        && self.sem().scoping().symbol_is_mutated(id.symbol_id())
                    {
                        let mut parts = UnionParts::default();
                        self.collect_member(got.widen_lits(), &mut parts);
                        let mut widened = false;
                        for n in self.sem().nodes().iter() {
                            if let oxc_ast::AstKind::AssignmentExpression(a) = n.kind()
                                && a.operator == oxc_syntax::operator::AssignmentOperator::Assign
                                && let AssignmentTarget::AssignmentTargetIdentifier(aid) = &a.left
                                && self.sym_of(aid) == Some(tsym)
                            {
                                let extra = match a.right.without_parentheses() {
                                    Expression::StringLiteral(_) | Expression::TemplateLiteral(_) => Some(Ty::Str),
                                    Expression::BooleanLiteral(_) => Some(Ty::Bool),
                                    Expression::NumericLiteral(_) => Some(Ty::Num),
                                    Expression::NullLiteral(_) => Some(Ty::Null),
                                    _ => None,
                                };
                                if let Some(et) = extra
                                    && et != got.widen_lits()
                                {
                                    self.collect_member(et, &mut parts);
                                    widened = true;
                                }
                            }
                        }
                        if widened {
                            self.assemble_union(d.span, parts)
                        } else {
                            got
                        }
                    } else {
                        got
                    }
                }
                (None, None) => {
                    let js_incremental_dict = self.graph.unit(self.file).program.source_type.is_javascript()
                        && self.binding_sym(id).is_some_and(|tsym| {
                            let mut assigned_keys: Option<Vec<String>> = None;
                            for n in self.sem().nodes().iter() {
                                if let oxc_ast::AstKind::AssignmentExpression(a) = n.kind()
                                    && a.operator == oxc_syntax::operator::AssignmentOperator::Assign
                                    && let AssignmentTarget::AssignmentTargetIdentifier(aid) = &a.left
                                    && self.sym_of(aid) == Some(tsym)
                                    && let Expression::ObjectExpression(o) = a.right.without_parentheses()
                                    && !o.properties.iter().any(|p| matches!(p, ObjectPropertyKind::SpreadProperty(_)))
                                {
                                    let keys: Vec<String> = o
                                        .properties
                                        .iter()
                                        .filter_map(|p| match p {
                                            ObjectPropertyKind::ObjectProperty(pr) => crate::infer::prop_name(&pr.key),
                                            _ => None,
                                        })
                                        .collect();
                                    assigned_keys = Some(keys);
                                    break;
                                }
                            }
                            let Some(initial_keys) = assigned_keys else { return false };
                            self.sem().nodes().iter().any(|n| {
                                let oxc_ast::AstKind::AssignmentExpression(a) = n.kind() else {
                                    return false;
                                };
                                match &a.left {
                                    AssignmentTarget::StaticMemberExpression(sm) => {
                                        matches!(sm.object.without_parentheses(), Expression::Identifier(oid) if self.sym_of(oid) == Some(tsym))
                                            && !initial_keys.iter().any(|k| k == sm.property.name.as_str())
                                    }
                                    AssignmentTarget::ComputedMemberExpression(cm) => {
                                        matches!(cm.object.without_parentheses(), Expression::Identifier(oid) if self.sym_of(oid) == Some(tsym))
                                    }
                                    _ => false,
                                }
                            })
                        });
                    if js_incremental_dict {
                        Ty::Dict(Arc::new(Ty::Any)).opt()
                    } else {
                        match self.checked_assigned(id) {
                            Some(t)
                                if self.graph.unit(self.file).program.source_type.is_javascript()
                                    && matches!(t.inner(), Ty::Array(e) if **e == Ty::Never) =>
                            {
                                match t.nullish() {
                                    Some(n) => Ty::Array(Arc::new(Ty::Any)).opt_with(n),
                                    None => Ty::Array(Arc::new(Ty::Any)),
                                }
                            }
                            Some(t) => t,
                            None if self.graph.unit(self.file).program.source_type.is_javascript() => {
                                let target_sym = self.binding_sym(id);
                                let is_for_in = target_sym.is_some_and(|tsym| {
                                    self.sem().nodes().iter().any(|n| {
                                        matches!(
                                            n.kind(),
                                            oxc_ast::AstKind::ForInStatement(fi)
                                                if matches!(
                                                    &fi.left,
                                                    ForStatementLeft::AssignmentTargetIdentifier(aid)
                                                        if self.sym_of(aid) == Some(tsym)
                                                )
                                        )
                                    })
                                });
                                if is_for_in { Ty::Str } else { Ty::Any }
                            }
                            None => {
                                self.err(d.span, "declaration needs a type or an initializer");
                                Ty::Error
                            }
                        }
                    }
                }
            };
            let mut ty = ty;
            // `const k = "a"` is the literal `"a"`, as `tsc` types a `const`
            // its initialiser cannot widen; a string literal type is held as
            // a string, so it costs nothing and a position wanting the literal
            // takes it.
            if decl.kind == VariableDeclarationKind::Const
                && d.type_annotation.is_none()
                && let Some(Expression::StringLiteral(lit)) = d.init.as_ref().map(|e| e.without_parentheses())
                && ty == Ty::Str
            {
                ty = Ty::StrLit(lit.value.as_str().to_string());
            }
            // A binding that can be reassigned widens a string literal it is
            // handed, `let copy = TypeId`, unless it was written `as const`.
            if decl.kind != VariableDeclarationKind::Const
                && d.type_annotation.is_none()
                && matches!(ty, Ty::StrLit(_) | Ty::StrSet(_))
                && !matches!(d.init.as_ref().map(|e| e.without_parentheses()), Some(Expression::TSAsExpression(a)) if matches!(&a.type_annotation, TSType::TSTypeReference(r) if matches!(&r.type_name, TSTypeName::IdentifierReference(n) if n.name == "const")))
            {
                ty = ty.widen_lits();
            }
            if ty == Ty::Void {
                self.err(d.span, "cannot declare a variable of type void");
            }
            // `const isStr = (v: string | number): v is string => ...`, which
            // is a closure rather than a declaration and so has no `FnSig` to
            // carry its guard. The binding names it, exactly as its type is
            // named by the binding.
            if let Some(s) = self.binding_sym(id) {
                let guard = match d.init.as_ref() {
                    Some(Expression::ArrowFunctionExpression(f)) if f.type_parameters.is_none() => {
                        self.predicate_of(f.return_type.as_deref(), &f.params)
                    }
                    Some(Expression::FunctionExpression(f)) if f.type_parameters.is_none() => {
                        self.predicate_of(f.return_type.as_deref(), &f.params)
                    }
                    _ => None,
                };
                if let Some(g) = guard {
                    self.a.var_predicate.insert(s, g);
                }
            }
            if let Some(s) = self.binding_sym(id) {
                if decl.kind == VariableDeclarationKind::Const
                    && let Some(init) = d.init.as_ref()
                    && let Some(origin) = self.callable_origin(init)
                {
                    self.a.callable_values.insert(s, origin);
                }
                // A name bound to an `Intl` construction carries which one, so
                // a `resolvedOptions()` reached on it finds the options that
                // were written. Only a `const`: a name that can be reassigned
                // is not one construction. Where it is not one, nothing is
                // recorded and the member says so rather than the binding.
                if decl.kind == VariableDeclarationKind::Const
                    && let Some(at) = d
                        .init
                        .as_ref()
                        .and_then(|e| self.a.intl_at.get(&e.node_id()).copied())
                    {
                        self.a.intl_of.insert(s, at);
                    }
                // A pattern has no runtime value, so a name bound to one is
                // the pattern rather than something holding it. Only a `const`:
                // a name that can be reassigned is not one pattern.
                if ty == Ty::Regex {
                    let bound = (decl.kind == VariableDeclarationKind::Const)
                        .then(|| d.init.as_ref().and_then(|e| self.regex_at(e)))
                        .flatten();
                    match bound {
                        // `g` and `y` are the two flags that make a pattern
                        // carry state: both read from `lastIndex` and both
                        // write it back, which is what walks a subject one
                        // match at a time. A compiled pattern has nowhere to
                        // keep that, so `while ((m = re.exec(s)) !== null)`
                        // answered the first match forever and `re.test(s)`
                        // never moved off it. A name bound to one is the object
                        // instead, which does keep it; a literal used where it
                        // is written is a fresh object in node too, so its
                        // `lastIndex` is always zero and it stays compiled.
                        Some(i) if self.a.regexes[i as usize].flags.stateful() => {
                            ty = Ty::RegExp;
                            if let Some(e) = d.init.as_ref() {
                                self.a.ty.insert(e.node_id(), Ty::RegExp);
                            }
                            self.a.regex_object_of.insert(s, i);
                        }
                        Some(i) => {
                            self.a.regex_of.insert(s, i);
                        }
                        // A name that can be assigned holds one pattern and
                        // then another, so it holds the object.
                        None if d.init.as_ref().is_some_and(|e| self.regex_at(e).is_some()) => {
                            ty = Ty::RegExp;
                            if let Some(e) = d.init.as_ref() {
                                self.a.ty.insert(e.node_id(), Ty::RegExp);
                            }
                        }
                        None => self.err(
                            d.span,
                            "a pattern is compiled where it is written, so it has to be a \
                             `const` bound to one written down",
                        ),
                    }
                }
                // `const re = new RegExp("a+", "g")`: an object, over a
                // pattern known here as well as a literal is.
                if ty == Ty::RegExp
                    && decl.kind == VariableDeclarationKind::Const
                    && let Some(i) = d.init.as_ref().and_then(|e| self.regex_at(e))
                {
                    self.a.regex_object_of.insert(s, i);
                }
                // `using r = x` calls `r[Symbol.dispose]()` at scope exit, so
                // the value has to have one. `null` and `undefined` are the
                // two the specification lets through and they dispose nothing,
                // which is how a resource that was not acquired is written.
                if decl.kind == VariableDeclarationKind::Using {
                    self.throwable(&Ty::Class("SuppressedError".into()));
                }
                if decl.kind == VariableDeclarationKind::Using && !self.disposable(&ty) {
                    let shown = self.a.show(&ty).to_string();
                    self.err(
                        d.span,
                        format!(
                            "`using` disposes at scope exit, and a `{shown}` has no \
                             `[Symbol.dispose]()` to call; `null` and `undefined` are the \
                             two values it takes without one"
                        ),
                    );
                }
                let ty = self.with_expando(s, ty);
                self.set_var_ty(s, ty);
                self.a
                    .var_mut
                    .insert(s, decl.kind != VariableDeclarationKind::Const);
            }
        }
    }
}

/// A container written with nothing in it and nothing said about what it
/// holds, which is a question rather than a type.
fn empty_container(e: &Expression<'_>) -> bool {
    match e {
        Expression::ArrayExpression(a) => a.elements.is_empty(),
        Expression::NewExpression(n) => {
            let Expression::Identifier(id) = &n.callee else { return false };
            n.type_arguments.is_none()
                && n.arguments.is_empty()
                && matches!(id.name.as_str(), "Set" | "Map" | "WeakSet" | "WeakMap")
        }
        _ => false,
    }
}

/// Conservative "every path returns" check: enough to catch the common shapes
/// without building a CFG.
impl Infer<'_> {
    pub(super) fn always_returns(&self, stmts: &[Statement<'_>]) -> bool {
        stmts.iter().any(|s| self.stmt_returns(s))
    }

    pub(super) fn stmt_returns(&self, s: &Statement<'_>) -> bool {
        match s {
            Statement::ReturnStatement(_) | Statement::ThrowStatement(_) => true,
            Statement::ExpressionStatement(es) => {
                matches!(self.ty_at_opt(es.expression.node_id()), Some(Ty::Never))
            }
            Statement::BlockStatement(b) => self.always_returns(&b.body),
            Statement::IfStatement(i) => i
                .alternate
                .as_ref()
                .is_some_and(|a| self.stmt_returns(&i.consequent) && self.stmt_returns(a)),
            Statement::WhileStatement(w) => {
                matches!(&w.test, Expression::BooleanLiteral(b) if b.value) && !has_break(&w.body)
            }
            Statement::ForStatement(f) => f.test.is_none() && !has_break(&f.body),
            Statement::LabeledStatement(l) => self.stmt_returns(&l.body),
            // A `default` catches whatever the arms did not name, and a switch
            // that names every value its discriminant can take leaves nothing for
            // one to catch. Either way no arm may fall out.
            Statement::SwitchStatement(s) => {
                (s.cases.iter().any(|c| c.test.is_none())
                    || self.exhaustive.contains(&(self.file, s.span.start)))
                    && s.cases
                        .iter()
                        .all(|c| c.consequent.is_empty() || self.always_returns(&c.consequent))
            }
            Statement::TryStatement(t) => {
                self.always_returns(&t.block.body)
                    && t.handler.as_ref().is_none_or(|h| self.always_returns(&h.body.body))
            }
            _ => false,
        }
    }
}

/// Whether a body may fall off the end.
///
/// `void`, `never`, `unknown`, and `any` are the obvious ones. A union that
/// admits the absence is the rest: `void | Promise<void>` resolves to
/// `Promise<void> | undefined` here, and a handler declared that way answers
/// by returning nothing.
pub fn voidable_ret(ret: &Ty) -> bool {
    matches!(ret, Ty::Void | Ty::Never | Ty::Unknown | Ty::Any)
        || ret.nullish().is_some_and(|n| n.undef)
}

fn typeof_matches(ty: &Ty, tag: &str, is_object_sum: bool) -> Option<bool> {
    match ty {
        Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) => Some(tag == "string"),
        Ty::Num | Ty::NumSet(_) => Some(tag == "number"),
        Ty::Bool | Ty::BoolLit(_) => Some(tag == "boolean"),
        Ty::BigInt => Some(tag == "bigint"),
        Ty::Symbol | Ty::UniqueSym(_) => Some(tag == "symbol"),
        Ty::Undef | Ty::Void => Some(tag == "undefined"),
        Ty::Null => Some(tag == "object"),
        Ty::Fn(_) => Some(tag == "function"),
        Ty::Described => {
            if is_object_sum {
                Some(tag == "object" || tag == "function")
            } else {
                Some(matches!(tag, "object" | "function" | "bigint" | "symbol"))
            }
        }
        Ty::Error | Ty::Any | Ty::Unknown | Ty::Never | Ty::Opt(..) | Ty::Sum(_) => None,
        _ => Some(tag == "object"),
    }
}

fn stmt_terminates_case(s: &Statement<'_>) -> bool {
    match s {
        Statement::BreakStatement(_)
        | Statement::ContinueStatement(_)
        | Statement::ReturnStatement(_)
        | Statement::ThrowStatement(_) => true,
        Statement::BlockStatement(b) => b.body.last().is_some_and(stmt_terminates_case),
        Statement::IfStatement(i) => {
            stmt_terminates_case(&i.consequent)
                && i.alternate.as_ref().is_some_and(stmt_terminates_case)
        }
        Statement::LabeledStatement(l) => stmt_terminates_case(&l.body),
        _ => false,
    }
}

fn has_break(s: &Statement<'_>) -> bool {
    match s {
        Statement::BreakStatement(_) => true,
        Statement::BlockStatement(b) => b.body.iter().any(has_break),
        Statement::IfStatement(i) => {
            has_break(&i.consequent) || i.alternate.as_ref().is_some_and(has_break)
        }
        _ => false,
    }
}

/// Whether a value of `got` *is* a value of `want`, with the same pointer and
/// the same release.
///
/// The subtyping relations this compiler has where nothing is converted: the
/// value that arrives is the value that is stored, and whoever releases the
/// slot runs the same operation either way. Everything else `compatible` knows
/// changes the value on the way through, by building a witness, by copying a
/// layout into a map, or by putting it in a box.
///
/// It lives here rather than in `compatible_inner` because the builder needs
/// the same answer and has no `Infer`. A union member is chosen by it: a value
/// the checker accepted has to find the slot it goes in, and one that goes in
/// untagged reads back as tag zero and is never released. That was a `Buffer`
/// widened into `string | Uint8Array` leaking sixty-seven bytes a turn, with
/// the checker taking the assignment through a rule the builder did not have.
pub fn sub_member(a: &Analysis, got: &Ty, want: &Ty) -> bool {
    match (got.inner(), want.inner()) {
        // A `Buffer` under a `Uint8Array` is not here: it is in
        // `Ty::assignable_to`, which both readers of this ask first. One rule
        // in one place, and this is the second half of it rather than a copy.
        // The four event surfaces are each an `Event`, which is what makes
        // `dispatchEvent(new CustomEvent(...))` compile and what a listener's
        // parameter is declared as. One `TsEvent` carries all five, so which
        // it is, is a field rather than a layout, and the release is one
        // operation. Nothing goes the other way: an `Event` has no `detail`.
        (g, Ty::Event) if crate::ty::event_subtype_test(g).is_some() => true,
        // Fields are laid out base first, so a `Derived*` is a valid `Base*`.
        // Subclassing is what makes a class polymorphic, so the base's release
        // goes through the vtable and runs the derived one; `same_slot` says
        // the same thing where a slot rather than a union is being filled.
        (Ty::Class(x), Ty::Class(y)) => Infer::derives_from(a, x, y),
        _ => false,
    }
}

/// `x ?? {}` or `x || {}`, answering `x`.
pub(crate) fn empty_fallback<'b, 'a>(e: &'b Expression<'a>) -> Option<&'b Expression<'a>> {
    let Expression::LogicalExpression(l) = e.without_parentheses() else { return None };
    if !matches!(l.operator, LogicalOperator::Coalesce | LogicalOperator::Or) {
        return None;
    }
    match l.right.without_parentheses() {
        Expression::ObjectExpression(o) if o.properties.is_empty() => Some(&l.left),
        _ => None,
    }
}

/// A value written out where it stands, which the position it is written in
/// makes at its own type.
fn written_out(e: &Expression<'_>) -> bool {
    matches!(
        e.without_parentheses(),
        Expression::ArrayExpression(_)
            | Expression::ObjectExpression(_)
            | Expression::RegExpLiteral(_)
            | Expression::StringLiteral(_)
            | Expression::NumericLiteral(_)
            | Expression::BooleanLiteral(_)
            | Expression::NullLiteral(_)
            | Expression::TemplateLiteral(_)
            | Expression::ArrowFunctionExpression(_)
            | Expression::FunctionExpression(_)
    )
}

/// The values a literal type holds, spelled so two of them compare: a string
/// literal or a set of them, and a literal number or a set of those.
fn literal_values(t: &Ty) -> Option<Vec<String>> {
    match t {
        Ty::StrLit(v) => Some(vec![format!("s{v}")]),
        Ty::StrSet(vs) => Some(vs.iter().map(|v| format!("s{v}")).collect()),
        Ty::NumSet(vs) => Some(vs.iter().map(|v| format!("n{v}")).collect()),
        Ty::BoolLit(b) => Some(vec![format!("b{b}")]),
        _ => None,
    }
}
