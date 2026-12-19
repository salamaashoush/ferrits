//! What a lambda captures and what it answers, which needs the free variables
//! of its body and the type of its first `return`.

use std::sync::Arc;
use rustc_hash::FxHashSet as HashSet;
use super::*;

use oxc_ast_visit::Visit;

/// Collects the symbols a subtree declares and the symbols it references, so
/// the difference is the subtree's free variables.
struct FreeVars<'x, 'a> {
    sem: &'x Semantic<'a>,
    /// This file's symbol numbering shifted into the program's, which is what
    /// every table in `Analysis` is keyed on. Without it a lambda in any file
    /// but the entry looked its captures up under another file's numbers,
    /// found nothing, and took each for a name it could reach directly: an
    /// imported module's closures captured nothing at all.
    base: usize,
    declared: HashSet<SymbolId>,
    referenced: Vec<SymbolId>,
}

impl FreeVars<'_, '_> {
    fn global(&self, s: SymbolId) -> SymbolId {
        SymbolId::from_usize(s.index() + self.base)
    }
}

impl<'a> Visit<'a> for FreeVars<'_, 'a> {
    fn visit_binding_identifier(&mut self, it: &BindingIdentifier<'a>) {
        if let Some(s) = it.symbol_id.get() {
            let g = self.global(s);
            self.declared.insert(g);
        }
    }
    fn visit_identifier_reference(&mut self, it: &IdentifierReference<'a>) {
        if let Some(rid) = it.reference_id.get()
            && let Some(s) = self.sem.scoping().get_reference(rid).symbol_id()
        {
            let g = self.global(s);
            self.referenced.push(g);
        }
    }
}

pub enum LamBody<'a> {
    Block(&'a FunctionBody<'a>),
    Expr(&'a Expression<'a>),
}

/// What the builtin a forwarding arrow calls declares its parameters as,
/// where this parameter is one the loader wrote: `normalize::builtin_values`
/// is the other half, and what it binds is what the builtin takes wherever the
/// position has nothing to say. A position the table says nothing true about,
/// which is `_` there, is `unknown`.
fn forwarded<'a>(params: &FormalParameters<'a>, body: &LamBody<'a>) -> Option<Vec<Ty>> {
    let &LamBody::Expr(e) = body else { return None };
    let (surface, name) = crate::loader::forwarded_callee(params, e)?;
    let declared = crate::api::find(surface, name).map(|m| (m.params)(&Ty::Void)).unwrap_or_default();
    Some(declared.into_iter().map(|t| if t == Ty::Void { Ty::Unknown } else { t }).collect())
}

pub(super) fn params_bind_arguments(params: &FormalParameters<'_>) -> bool {
    struct Finder(bool);
    impl<'a> Visit<'a> for Finder {
        fn visit_binding_identifier(&mut self, it: &BindingIdentifier<'a>) {
            self.0 |= it.name == "arguments";
        }
        fn visit_expression(&mut self, _: &Expression<'a>) {}
        fn visit_ts_type(&mut self, _: &TSType<'a>) {}
    }
    let mut f = Finder(false);
    f.visit_formal_parameters(params);
    f.0
}

fn is_arguments_length(m: &StaticMemberExpression<'_>) -> bool {
    !m.optional
        && m.property.name == "length"
        && matches!(&m.object, Expression::Identifier(id) if id.name == "arguments")
}

fn is_arguments_length_expr(e: &Expression<'_>) -> bool {
    match e.without_parentheses() {
        Expression::StaticMemberExpression(m) => is_arguments_length(m),
        Expression::TSAsExpression(a) => is_arguments_length_expr(&a.expression),
        Expression::TSSatisfiesExpression(a) => is_arguments_length_expr(&a.expression),
        Expression::TSNonNullExpression(a) => is_arguments_length_expr(&a.expression),
        Expression::TSTypeAssertion(a) => is_arguments_length_expr(&a.expression),
        _ => false,
    }
}

impl LamBody<'_> {
    pub(super) fn arguments_use(&self) -> super::ArgumentsUse {
        struct UseVisitor {
            saw_length: bool,
            full: bool,
            in_arrow: u32,
            shadow_scopes: Vec<bool>,
        }
        impl UseVisitor {
            fn is_shadowed(&self) -> bool {
                self.shadow_scopes.iter().any(|&s| s)
            }
        }
        impl<'a> Visit<'a> for UseVisitor {
            fn visit_function(&mut self, _: &Function<'a>, _: oxc_syntax::scope::ScopeFlags) {}
            fn visit_class(&mut self, _: &Class<'a>) {}
            fn visit_block_statement(&mut self, it: &BlockStatement<'a>) {
                self.shadow_scopes.push(false);
                oxc_ast_visit::walk::walk_block_statement(self, it);
                self.shadow_scopes.pop();
            }
            fn visit_catch_clause(&mut self, it: &CatchClause<'a>) {
                self.shadow_scopes.push(false);
                oxc_ast_visit::walk::walk_catch_clause(self, it);
                self.shadow_scopes.pop();
            }
            fn visit_for_statement(&mut self, it: &ForStatement<'a>) {
                self.shadow_scopes.push(false);
                oxc_ast_visit::walk::walk_for_statement(self, it);
                self.shadow_scopes.pop();
            }
            fn visit_for_in_statement(&mut self, it: &ForInStatement<'a>) {
                self.shadow_scopes.push(false);
                oxc_ast_visit::walk::walk_for_in_statement(self, it);
                self.shadow_scopes.pop();
            }
            fn visit_for_of_statement(&mut self, it: &ForOfStatement<'a>) {
                self.shadow_scopes.push(false);
                oxc_ast_visit::walk::walk_for_of_statement(self, it);
                self.shadow_scopes.pop();
            }
            fn visit_switch_statement(&mut self, it: &SwitchStatement<'a>) {
                self.shadow_scopes.push(false);
                oxc_ast_visit::walk::walk_switch_statement(self, it);
                self.shadow_scopes.pop();
            }
            fn visit_arrow_function_expression(&mut self, it: &ArrowFunctionExpression<'a>) {
                self.shadow_scopes.push(false);
                self.in_arrow += 1;
                oxc_ast_visit::walk::walk_arrow_function_expression(self, it);
                self.in_arrow -= 1;
                self.shadow_scopes.pop();
            }
            fn visit_variable_declarator(&mut self, it: &VariableDeclarator<'a>) {
                if let Some(init) = &it.init {
                    self.visit_expression(init);
                }
                self.visit_binding_pattern(&it.id);
            }
            fn visit_binding_identifier(&mut self, it: &BindingIdentifier<'a>) {
                if it.name == "arguments"
                    && let Some(top) = self.shadow_scopes.last_mut()
                {
                    *top = true;
                }
            }
            fn visit_assignment_target(&mut self, it: &AssignmentTarget<'a>) {
                let writes_len = match it {
                    AssignmentTarget::StaticMemberExpression(m) => is_arguments_length(m),
                    AssignmentTarget::TSAsExpression(a) => is_arguments_length_expr(&a.expression),
                    AssignmentTarget::TSSatisfiesExpression(a) => is_arguments_length_expr(&a.expression),
                    AssignmentTarget::TSNonNullExpression(a) => is_arguments_length_expr(&a.expression),
                    AssignmentTarget::TSTypeAssertion(a) => is_arguments_length_expr(&a.expression),
                    _ => false,
                };
                if writes_len {
                    if !self.is_shadowed() {
                        self.full = true;
                    }
                    return;
                }
                oxc_ast_visit::walk::walk_assignment_target(self, it);
            }
            fn visit_simple_assignment_target(&mut self, it: &SimpleAssignmentTarget<'a>) {
                let writes_len = match it {
                    SimpleAssignmentTarget::StaticMemberExpression(m) => is_arguments_length(m),
                    SimpleAssignmentTarget::TSAsExpression(a) => is_arguments_length_expr(&a.expression),
                    SimpleAssignmentTarget::TSSatisfiesExpression(a) => is_arguments_length_expr(&a.expression),
                    SimpleAssignmentTarget::TSNonNullExpression(a) => is_arguments_length_expr(&a.expression),
                    SimpleAssignmentTarget::TSTypeAssertion(a) => is_arguments_length_expr(&a.expression),
                    _ => false,
                };
                if writes_len {
                    if !self.is_shadowed() {
                        self.full = true;
                    }
                    return;
                }
                oxc_ast_visit::walk::walk_simple_assignment_target(self, it);
            }
            fn visit_unary_expression(&mut self, it: &UnaryExpression<'a>) {
                if it.operator == UnaryOperator::Delete && is_arguments_length_expr(&it.argument) {
                    if !self.is_shadowed() {
                        self.full = true;
                    }
                    return;
                }
                oxc_ast_visit::walk::walk_unary_expression(self, it);
            }
            fn visit_static_member_expression(&mut self, it: &StaticMemberExpression<'a>) {
                if is_arguments_length(it) {
                    if !self.is_shadowed() {
                        if self.in_arrow > 0 {
                            self.full = true;
                        } else {
                            self.saw_length = true;
                        }
                    }
                    return;
                }
                oxc_ast_visit::walk::walk_static_member_expression(self, it);
            }
            fn visit_identifier_reference(&mut self, id: &IdentifierReference<'a>) {
                if !self.is_shadowed() && id.name == "arguments" {
                    self.full = true;
                }
            }
        }
        let mut v = UseVisitor {
            saw_length: false,
            full: false,
            in_arrow: 0,
            shadow_scopes: vec![false],
        };
        match self {
            Self::Block(body) => v.visit_function_body(body),
            Self::Expr(expression) => v.visit_expression(expression),
        }
        if v.full {
            super::ArgumentsUse::Full
        } else if v.saw_length {
            super::ArgumentsUse::LengthOnly
        } else {
            super::ArgumentsUse::None
        }
    }
}

/// Whether a lambda body mentions `this`.
///
/// A nested arrow inside it counts, because that one takes `this` from here
/// too; a nested `function` does not, having a receiver of its own, and one is
/// a compile error here for other reasons anyway.
/// Whether a body reads its receiver at all, through `this` or `super`.
pub fn lambda_reads_receiver(body: &LamBody<'_>) -> bool {
    match body {
        LamBody::Block(b) => reads_receiver(b),
        LamBody::Expr(_) => reads_this(body),
    }
}

pub fn reads_this(body: &LamBody<'_>) -> bool {
    struct Seen {
        found: bool,
    }
    impl<'b> Visit<'b> for Seen {
        fn visit_this_expression(&mut self, _: &ThisExpression) {
            self.found = true;
        }
    }
    let mut v = Seen { found: false };
    match body {
        LamBody::Block(b) => v.visit_function_body(b),
        LamBody::Expr(e) => v.visit_expression(e),
    }
    v.found
}

/// Whether a method body reads its receiver, through `this` or `super`,
/// in its own body or an arrow inside it.
pub(crate) fn reads_receiver(body: &FunctionBody<'_>) -> bool {
    struct Seen {
        found: bool,
    }
    impl<'b> Visit<'b> for Seen {
        fn visit_this_expression(&mut self, _: &ThisExpression) {
            self.found = true;
        }
        fn visit_super(&mut self, _: &Super) {
            self.found = true;
        }
        fn visit_function(&mut self, _: &Function<'b>, _: oxc_syntax::scope::ScopeFlags) {}
        fn visit_class(&mut self, _: &Class<'b>) {}
    }
    let mut v = Seen { found: false };
    v.visit_function_body(body);
    v.found
}

struct ReadsReceiver {
    found: bool,
}

impl<'b> Visit<'b> for ReadsReceiver {
    fn visit_this_expression(&mut self, _: &ThisExpression) {
        self.found = true;
    }
    fn visit_super(&mut self, _: &Super) {
        self.found = true;
    }
    fn visit_function(&mut self, _: &Function<'b>, _: oxc_syntax::scope::ScopeFlags) {}
    fn visit_class(&mut self, _: &Class<'b>) {}
}

/// The same question about a whole function, a parameter's default being
/// evaluated with the receiver the body is.
pub(crate) fn function_reads_receiver(f: &Function<'_>) -> bool {
    let mut v = ReadsReceiver { found: false };
    v.visit_formal_parameters(&f.params);
    if let Some(body) = &f.body {
        v.visit_function_body(body);
    }
    v.found
}

/// And about a static initialiser or a static block, whose `this` is the
/// class being evaluated.
pub fn static_element_reads_this(el: &ClassElement<'_>) -> bool {
    let mut v = ReadsReceiver { found: false };
    match el {
        ClassElement::StaticBlock(block) => v.visit_static_block(block),
        ClassElement::PropertyDefinition(p) => {
            if let Some(value) = &p.value {
                v.visit_expression(value);
            }
        }
        _ => {}
    }
    v.found
}

impl<'a> Infer<'a> {
    pub(super) fn value_symbol(&self, expression: &Expression<'a>) -> Option<SymbolId> {
        let symbol = match expression.without_parentheses() {
            Expression::Identifier(id) => self.sym_of(id),
            Expression::StaticMemberExpression(member) => match self.module_of(&member.object) {
                Some(Dep::File(file)) => self.exports[file as usize]
                    .get(member.property.name.as_str()).and_then(|export| export.var),
                _ => None,
            },
            _ => None,
        }?;
        Some(self.a.aliased(symbol))
    }

    pub(super) fn resolve_constructor_class(&mut self, expression: &'a Expression<'a>) -> Option<String> {
        self.resolving_callable_origin += 1;
        let out = self.resolve_callable_origin(expression).and_then(CallableOrigin::into_constructor);
        self.resolving_callable_origin -= 1;
        out
    }

    /// Follow returned functions as well as constructors. The body identifies
    /// the concrete layout; a public constructor annotation may hide it.
    fn resolve_callable_origin(&mut self, expression: &'a Expression<'a>) -> Option<CallableOrigin> {
        let expression = expression.without_parentheses();
        match expression {
            Expression::TSAsExpression(cast) => return self.resolve_callable_origin(&cast.expression),
            Expression::TSSatisfiesExpression(cast) => return self.resolve_callable_origin(&cast.expression),
            Expression::TSNonNullExpression(cast) => return self.resolve_callable_origin(&cast.expression),
            Expression::CallExpression(call) => {
                if let Some(origin) = self.callable_origin(expression) {
                    self.a.callable_calls.insert((self.scope, call.node_id()), origin.clone());
                    return Some(origin);
                }
                self.resolve_callable_origin(&call.callee);
                if self.callable_origin(expression).is_none() {
                    self.tc_expr(expression, None);
                }
                let origin = self.callable_origin(expression);
                if let Some(origin) = &origin {
                    self.a.callable_calls.insert((self.scope, call.node_id()), origin.clone());
                }
                return origin;
            }
            _ => {}
        }
        if let Some(class) = self.class_value(expression) {
            return Some(CallableOrigin::Constructor(class));
        }
        if let Some(symbol) = self.value_symbol(expression)
            && self.const_initializers.contains_key(&symbol)
        {
            return self.with_const_initializer(symbol, |me, initializer| {
                let previous = me.resolve_callable_origin(initializer.expression);
                me.type_const_initializer(symbol, initializer);
                let origin = me.callable_origin(initializer.expression).or(previous);
                if let Some(origin) = &origin { me.a.callable_values.insert(symbol, origin.clone()); }
                origin
            });
        }
        self.callable_origin(expression)
    }

    /// A value used during heritage or return inference may precede its
    /// initializer's ordinary checking pass. Resolve immutable values from
    /// their source instead of inventing a numeric type for a missing entry.
    pub(super) fn ensure_const_type(&mut self, symbol: SymbolId) {
        if self.var_ty_of(symbol).is_some() { return; }
        // Before the walk an initialiser is typed only where it reads
        // nothing, `["a", "b"] as const`: `getTypeOfSymbol` is lazy in `tsc`,
        // and `(typeof GROUPS)[number]` in an alias asks before the walk.
        if !self.initializers_ready
            && !self.const_initializers.get(&symbol).is_some_and(|i| reads_nothing(i.expression))
        {
            return;
        }
        self.with_const_initializer(symbol, |me, initializer| {
            me.type_const_initializer(symbol, initializer);
            Some(())
        });
    }

    /// Resolve a module initializer in its own lexical and type scope. Both
    /// constructor values and factory closures use the same recursion guard.
    fn with_const_initializer<T>(
        &mut self, symbol: SymbolId,
        resolve: impl FnOnce(&mut Self, ConstInitializer<'a>) -> Option<T>,
    ) -> Option<T> {
        let initializer = self.const_initializers.get(&symbol).copied()?;
        if !self.resolving_constructors.insert(symbol) { return None; }
        let saved_file = std::mem::replace(&mut self.file, initializer.file);
        let saved_scope = std::mem::replace(&mut self.scope, 0);
        let saved_types = std::mem::take(&mut self.type_params);
        let saved_fn = self.cur_fn.take();
        let saved_class = self.cur_class.take();
        let saved_this = std::mem::take(&mut self.this_sym);
        let result = resolve(self, initializer);
        self.cur_fn = saved_fn;
        self.cur_class = saved_class;
        self.this_sym = saved_this;
        self.file = saved_file;
        self.scope = saved_scope;
        self.type_params = saved_types;
        self.resolving_constructors.remove(&symbol);
        result
    }

    fn type_const_initializer(&mut self, symbol: SymbolId, initializer: ConstInitializer<'a>) {
        // An annotation deferred while interfaces were incomplete must be
        // resolved before the factory is used, rather than replaced by an
        // erased initializer type such as `any`.
        let hint = initializer.annotation.map(|annotation| self.resolve(&annotation.type_annotation))
            .or_else(|| self.var_ty_of(symbol).cloned());
        if let Some(hint) = &hint { self.set_var_ty(symbol, hint.clone()); }
        let provisional = if hint.is_none() { self.self_typed_fn(symbol, initializer.expression) } else { None };
        let actual = self.tc_expr(initializer.expression, hint.as_ref());
        if let Some(first) = &provisional {
            let name = self.sem().scoping().symbol_name(SymbolId::from_usize(symbol.index() - self.graph.unit(self.file).sym_base)).to_string();
            self.self_typed_agrees(first, &actual, &name, initializer.expression.span());
        }
        if let Some(origin) = self.callable_origin(initializer.expression) {
            self.a.callable_values.insert(symbol, origin);
        }
        let ty = self.with_expando(symbol, hint.unwrap_or(actual));
        self.set_var_ty(symbol, ty);
    }

    pub(super) fn constructor_class(&self, expression: &Expression<'a>) -> Option<String> {
        self.callable_origin(expression).and_then(CallableOrigin::into_constructor)
    }

    pub(super) fn callable_origin(&self, expression: &Expression<'a>) -> Option<CallableOrigin> {
        let expression = expression.without_parentheses();
        if let Some(class) = self.class_value(expression) {
            return Some(CallableOrigin::Constructor(class));
        }
        if let Some(symbol) = self.value_symbol(expression)
            && let Some(origin) = self.a.callable_values.get(&symbol)
        {
            return Some(origin.clone());
        }
        match expression {
            Expression::TSAsExpression(cast) => self.callable_origin(&cast.expression),
            Expression::TSSatisfiesExpression(cast) => self.callable_origin(&cast.expression),
            Expression::TSNonNullExpression(cast) => self.callable_origin(&cast.expression),
            Expression::ClassExpression(class) => self.a.local_class_nodes
                .get(&(self.scope, class.node_id())).cloned().map(CallableOrigin::Constructor),
            Expression::ArrowFunctionExpression(_) | Expression::FunctionExpression(_) => {
                self.lam(expression.node_id()).map(|lambda| CallableOrigin::Function(lambda.ll_name.clone()))
            }
            Expression::Identifier(id) => {
                if let Some(key) = self.fn_key(id.name.as_str()) {
                    return Some(CallableOrigin::Function(key.clone()));
                }
                let sym = self.sym_of(id)?;
                if let Some(class) = self
                    .a
                    .local_class_symbols
                    .get(&(self.scope, sym))
                    .or_else(|| self.param_ctor_origins.get(&(self.scope, sym)))
                {
                    return Some(CallableOrigin::Constructor(class.clone()));
                }
                match self.var_ty_of(sym)? {
                    Ty::Fn(sig) if sig.construct => match &sig.ret {
                        Ty::Class(class) => Some(CallableOrigin::Constructor(class.clone())),
                        _ => None,
                    },
                    _ => None,
                }
            }
            Expression::StaticMemberExpression(member) => {
                let Dep::File(file) = self.module_of(&member.object)? else { return None };
                self.exports[file as usize].get(member.property.name.as_str())?.func.clone()
                    .map(CallableOrigin::Function)
            }
            Expression::CallExpression(call) => {
                if let Some(origin) = self.a.callable_calls.get(&(self.scope, call.node_id())) {
                    return Some(origin.clone());
                }
                let key = match self.a.call_target.get(&(self.scope, call.node_id())) {
                    Some(key) => key.clone(),
                    None => match self.callable_origin(&call.callee)? {
                        CallableOrigin::Function(key) => key,
                        CallableOrigin::Constructor(_) => return None,
                    },
                };
                self.a.callable_returns.get(&key).cloned()
            }
            _ => None,
        }
    }

    /// An origin is known only when every return names the same callable.
    /// Nested functions and class methods have their own returns.
    pub(super) fn callable_return_origin(&mut self, body: GenericSyntax<'a>) -> Option<CallableOrigin> {
        self.callable_return_body(&body.body()?)
    }

    pub(super) fn callable_return_body(&mut self, body: &LamBody<'a>) -> Option<CallableOrigin> {
        fn collect_returns<'a>(stmt: &'a Statement<'a>, out: &mut Vec<Option<&'a Expression<'a>>>) {
            match stmt {
                Statement::ReturnStatement(r) => out.push(r.argument.as_ref()),
                Statement::BlockStatement(b) => {
                    for s in &b.body { collect_returns(s, out); }
                }
                Statement::IfStatement(i) => {
                    collect_returns(&i.consequent, out);
                    if let Some(alt) = &i.alternate { collect_returns(alt, out); }
                }
                Statement::SwitchStatement(sw) => {
                    for c in &sw.cases {
                        for s in &c.consequent { collect_returns(s, out); }
                    }
                }
                Statement::TryStatement(t) => {
                    for s in &t.block.body { collect_returns(s, out); }
                    if let Some(h) = &t.handler {
                        for s in &h.body.body { collect_returns(s, out); }
                    }
                    if let Some(f) = &t.finalizer {
                        for s in &f.body { collect_returns(s, out); }
                    }
                }
                Statement::WhileStatement(w) => collect_returns(&w.body, out),
                Statement::DoWhileStatement(w) => collect_returns(&w.body, out),
                Statement::ForStatement(f) => collect_returns(&f.body, out),
                Statement::ForInStatement(f) => collect_returns(&f.body, out),
                Statement::ForOfStatement(f) => collect_returns(&f.body, out),
                Statement::LabeledStatement(l) => collect_returns(&l.body, out),
                _ => {}
            }
        }
        let mut exprs = Vec::new();
        match body {
            LamBody::Block(block) => {
                for s in &block.statements { collect_returns(s, &mut exprs); }
            }
            LamBody::Expr(expression) => exprs.push(Some(expression)),
        }
        let resolve = self.resolving_callable_origin > 0;
        let mut result = None;
        for expr in exprs {
            let expr = expr?;
            let origin = self.callable_origin(expr).or_else(|| {
                if !resolve { return None; }
                let quiet = std::mem::replace(&mut self.quiet, true);
                let out = self.resolve_callable_origin(expr);
                self.quiet = quiet;
                out
            })?;
            if result.as_ref().is_some_and(|previous| previous != &origin) { return None; }
            result = Some(origin);
        }
        result
    }

    /// Free variables of a lambda, in first-reference order so the env layout
    /// is deterministic. Top-level bindings are excluded: they are reachable as
    /// module globals and need no capture.
    pub(super) fn free_vars(&self, params: &'a FormalParameters<'a>, body: &LamBody<'a>) -> Vec<SymbolId> {
        let mut fv = FreeVars {
            sem: self.sem(),
            base: self.graph.unit(self.file).sym_base,
            declared: HashSet::default(),
            referenced: Vec::new(),
        };
        fv.visit_formal_parameters(params);
        match body {
            LamBody::Block(b) => fv.visit_function_body(b),
            LamBody::Expr(e) => fv.visit_expression(e),
        }
        self.finish_free_vars(fv)
    }

    pub(super) fn class_free_vars(&self, class: &'a Class<'a>) -> Vec<SymbolId> {
        let mut fv = FreeVars {
            sem: self.sem(), base: self.graph.unit(self.file).sym_base,
            declared: HashSet::default(), referenced: Vec::new(),
        };
        if let Some(id) = &class.id { fv.visit_binding_identifier(id); }
        fv.visit_class_body(&class.body);
        self.finish_free_vars(fv)
    }

    fn finish_free_vars(&self, fv: FreeVars<'_, 'a>) -> Vec<SymbolId> {
        let mut seen = HashSet::default();
        let mut out = Vec::new();
        let mut push_capture = |sym: SymbolId| {
            if fv.declared.contains(&sym) || self.a.is_global.contains(&sym) {
                return;
            }
            // Under the instantiation being typed, because a parameter of a
            // generic body has its type there and not in the program's own
            // map. Reading the plain one dropped every capture of the second
            // instantiation, and the lifted body then had no local for it.
            if self.var_ty_of(sym).is_none() {
                return; // a function or class name, reachable directly
            }
            if seen.insert(sym) {
                out.push(sym);
            }
        };
        for s in fv.referenced {
            push_capture(s);
            if let Some(&proto_sym) = self.a.proto_ctor_proto_sym.get(&s) {
                push_capture(proto_sym);
            }
        }
        out
    }

    /// What a body answers, where it did not say.
    ///
    /// Quiet throughout, and the statements before the `return` are typed
    /// rather than skipped. Both halves are the same bug: this used to walk
    /// straight to the first `return` and type its expression against a scope
    /// where nothing declared above it existed, so
    /// `const x = m.get(k); return x ? x.id : -1` read `x` as a symbol with no
    /// type, answered `number` for it, and reported that a `number` has no
    /// property `id` from a pass that is not the one that checks the body.
    /// The real check runs afterwards and reports what is actually wrong,
    /// which is why nothing here should speak.
    /// What a body answers, read off it with nothing reported: every
    /// `return` it has, each typed where it is, under whatever the tests
    /// around it narrowed, with the loops' bindings and the cases' in scope,
    /// which is the body typed the way the full pass types it. The answer is
    /// their join, `undefined` joining it where one is bare or a path runs off
    /// the end, which is `tsc`'s.
    ///
    /// `context` is what the position the function was written in says it
    /// answers, which types a `return` the way it types any expression and
    /// imposes nothing: `() => []` where an array is wanted.
    pub(super) fn body_return_ty(&mut self, func: NodeId, stmts: &'a [Statement<'a>], context: Option<&Ty>) -> Option<Ty> {
        let quiet = std::mem::replace(&mut self.quiet, true);
        let outer = self.return_collect.replace((self.cur_fn.clone(), Vec::new(), context.cloned()));
        self.tc_seq(stmts);
        let mut found = std::mem::replace(&mut self.return_collect, outer).map(|(_, all, _)| all).unwrap_or_default();
        self.quiet = quiet;
        // A path off the end answers `undefined` as a bare `return` does.
        let falls_off = !self.always_returns(stmts);
        if !found.is_empty() && falls_off {
            found.push((true, Ty::Void));
        }
        self.join_returns(func, found)
    }

    /// The one type a body's `return`s answer. A bare `return`, a path off the
    /// end, or a `return voidExpr` beside valued returns widens the result with
    /// `undefined`; `never` (including self-recursion placeholders) contributes
    /// nothing unless no valued or void return exists.
    ///
    /// Where two disagree the answer is their union as the check stage forms
    /// it, which widens object literals against each other the way `tsc`
    /// does: `{ a: 1 }` and `{ b: "" }` answer `{ a: number; b?: undefined }`
    /// or the other, so every member has every field a reader may test.
    fn join_returns(&mut self, func: NodeId, found: Vec<(bool, Ty)>) -> Option<Ty> {
        // A body with no `return` that cannot run off its end answers
        // `never`, which the check stage says of a function expression.
        let Some(first) = found.first().map(|(_, t)| t.clone()) else {
            return self.checked_body_return(func).filter(|t| *t == Ty::Never);
        };
        let valued: Vec<Ty> = found
            .iter()
            .filter(|(bare, t)| !bare && !matches!(t, Ty::Error | Ty::Void | Ty::Never))
            .map(|(_, t)| t.clone())
            .collect();
        let has_void = found.iter().any(|(bare, t)| *bare || *t == Ty::Void);
        let Some(mut joined) = valued.first().cloned() else {
            return Some(if has_void { Ty::Void } else { first });
        };
        for t in &valued[1..] {
            if *t == Ty::Any {
                joined = Ty::Any;
                continue;
            }
            if joined == Ty::Any {
                continue;
            }
            if *t == joined || self.compatible(t, &joined) {
                continue;
            }
            if self.compatible(&joined, t) {
                joined = t.clone();
                continue;
            }
            if let Some(checked) = self.checked_body_return(func) {
                return Some(checked);
            }
            joined = self.either(Span::default(), &joined, t);
        }
        if has_void && !joined.nullish().is_some_and(|n| n.undef) {
            joined = joined.opt();
        }
        Some(joined)
    }

    /// A function value's own type parameters, in scope while it is typed.
    ///
    /// A generic arrow that is not a declaration is one closure with one
    /// entry, so its parameters take the widest the declaration admits, which
    /// is the sentence `declared_signature` already says for a signature
    /// written as a type. Without a scope every `<A>` a lambda declared for
    /// itself read as an unknown type, and `dual(2, <A, B>(self, f) => ...)`
    /// is how a library writes the implementation half of a dual signature.
    pub fn in_own_type_params<R>(
        &mut self,
        ps: Option<&'a TSTypeParameterDeclaration<'a>>,
        f: impl FnOnce(&mut Self) -> R,
    ) -> R {
        let Some(ps) = ps else { return f(self) };
        let scope = self.own_type_params(ps);
        self.type_params.push(scope);
        self.erased_depth += 1;
        let out = f(self);
        self.erased_depth -= 1;
        self.type_params.pop();
        out
    }

    pub fn tc_lambda(
        &mut self,
        node: NodeId,
        params: &'a FormalParameters<'a>,
        body: LamBody<'a>,
        ret_ann: Option<&'a TSTypeAnnotation<'a>>,
        is_async: bool,
        hint: Option<&Ty>,
        function_kind: crate::ty::FunctionKind,
        // The receiver the body takes, for a method in an object literal or
        // a `function(this: T)`: what `this` is inside, passed by every call
        // rather than captured from the frame around.
        this_param: Option<Ty>,
    ) -> Ty {
        self.tc_lambda_named(node, params, body, ret_ann, is_async, hint, function_kind, this_param, None)
    }

    #[expect(clippy::too_many_arguments)]
    pub(super) fn tc_lambda_named(
        &mut self,
        node: NodeId,
        params: &'a FormalParameters<'a>,
        body: LamBody<'a>,
        ret_ann: Option<&'a TSTypeAnnotation<'a>>,
        is_async: bool,
        hint: Option<&Ty>,
        function_kind: crate::ty::FunctionKind,
        this_param: Option<Ty>,
        self_sym: Option<SymbolId>,
    ) -> Ty {
        let is_arrow = function_kind == crate::ty::FunctionKind::Arrow;
        let forced = self.forced_params.take();
        // Contextual typing: `xs.map(x => x * 2)` gets `x: number` from the
        // signature of `map`, so the annotation is optional in the common case.
        let hint_fn = match hint.map(|h| h.inner()) {
            Some(Ty::Fn(f)) => Some((**f).clone()),
            // A union with one function member contextually types a lambda
            // the same way that member alone would. Without it the body was
            // typed with nothing to go on and `() => ({ n: 2 })` interned a
            // second layout for a shape the union already names, which then
            // matched no member and went into the cell untagged.
            Some(t @ (Ty::Sum(_) | Ty::Unknown)) => {
                let members = self.a.tagged_members(t).unwrap_or_default();
                let fns: Vec<crate::ty::FnTy> = members
                    .iter()
                    .filter_map(|m| match m {
                        Ty::Fn(f) => Some((**f).clone()),
                        _ => None,
                    })
                    .collect();
                match fns.as_slice() {
                    [f] => Some(f.clone()),
                    // Several whose parameters agree are TypeScript's one
                    // contextual signature, identical but for what each
                    // answers; which member the lambda is, is its body's to
                    // say, so the return is left to be inferred.
                    // So are several whose parameters agree as far as each
                    // goes, `(path) => R | (path, tag) => S`: the signature
                    // `tsc` joins them into takes the longest list.
                    [first, rest @ ..]
                        if rest.iter().all(|f| {
                            f.rest == first.rest
                                && (if f.rest { f.params == first.params } else { f.params.iter().zip(&first.params).all(|(a, b)| a == b) })
                                && f.this_param.is_some() == first.this_param.is_some()
                        }) =>
                    {
                        let mut f = fns.iter().max_by_key(|f| f.params.len()).cloned().unwrap_or_else(|| first.clone());
                        f.ret = Ty::Never;
                        Some(f)
                    }
                    _ => None,
                }
            }
            _ => None,
        };
        let mut ptys: Vec<Ty> = Vec::new();
        // What the body sees, which differs from what the ABI carries only
        // where a parameter has a default. The slot may hold the absence,
        // because that is what the caller pads with and what the test reads;
        // by the time any of the body runs the default has replaced it, so
        // inside the body the parameter is not `undefined`. That is
        // TypeScript's own rule for a default, and `lambda_defaults` in the
        // builder is what makes it true here.
        let mut binds: Vec<Ty> = Vec::new();
        for (i, p) in params.items.iter().enumerate() {
            let mut from_default = false;
            let mut narrow_body: Option<Ty> = None;
            let t = match &p.type_annotation {
                _ if let Some(t) = forced.as_ref().and_then(|f| f.get(i)) => t.clone(),
                // Inside a generic function's instance, the position says
                // what the parameter is more exactly than the annotation
                // does: the annotation is the implementation's bound and the
                // position is what the instance was made for, which for the
                // closure a curried factory returns is the layout the inner
                // call handed over. `GenericFn::inner` is the account of it.
                Some(a) => {
                    let declared = self.resolve(&a.type_annotation);
                    match hint_fn.as_ref().and_then(|f| f.argument_type(i)) {
                        Some(h)
                            if !self.type_params.is_empty()
                                && h != declared
                                && self.satisfies_bound(&h, &declared, 0) =>
                        {
                            if p.initializer.is_none()
                                && !self.type_relation().compatible(&h, &declared)
                                && self.type_relation().asserted(&h, &declared).is_some()
                            {
                                let (from_ty, to_ty) = if p.optional {
                                    (
                                        h.clone().opt_with(Nullish::UNDEF),
                                        declared.clone().opt_with(Nullish::UNDEF),
                                    )
                                } else {
                                    (h.clone(), declared.clone())
                                };
                                narrow_body = Some(declared);
                                self.a.checked_param_narrows.insert(
                                    binding_pattern_node_id(&p.pattern),
                                    (from_ty, to_ty),
                                );
                            }
                            h
                        }
                        // A bare `MessageEvent` is `MessageEvent<any>`, and a
                        // port's listener position says what crossed, which
                        // is the one type `any` could be read as here.
                        Some(h @ Ty::PortEvent(_)) if declared == Ty::MessageEvent => h,
                        _ => declared,
                    }
                }
                None if self.any_callback_nodes.contains(&node) => Ty::Any,
                None => match hint_fn.as_ref().and_then(|f| f.argument_type(i)) {
                    // A view where the check stage has the class: `this` in a
                    // signature is the receiver's type there, which a view
                    // spelled once for the declaring type cannot say.
                    Some(t @ (Ty::Iface(_) | Ty::Shape(_))) => match self.checked_parameter(&p.pattern) {
                        Some(c @ Ty::Class(_)) if self.compatible(&c, &t) => c,
                        _ => t,
                    },
                    Some(erased @ (Ty::Unknown | Ty::Any)) => {
                        if p.initializer.is_none()
                            && let Some(concrete) = self.checked_parameter(&p.pattern)
                            && !matches!(concrete, Ty::Unknown | Ty::Any | Ty::Never | Ty::Error | Ty::Void)
                            && !concrete.refused()
                        {
                            let _ = self.compatible(&concrete, &erased);
                            narrow_body = Some(concrete.clone());
                            self.a.checked_param_narrows.insert(
                                binding_pattern_node_id(&p.pattern),
                                (erased.clone(), concrete),
                            );
                        }
                        erased
                    }
                    Some(t) => t,
                    None => match forwarded(params, &body) {
                        Some(declared) => declared.get(i).cloned().unwrap_or(Ty::Unknown),
                        // `(n = 1) =>` is a `number`, as `function f(n = 1)`
                        // is: the default's type, widened, typed once below.
                        None if p.initializer.is_some() => {
                            from_default = true;
                            Ty::Unknown
                        }
                        // What the check stage reads from the position, a
                        // callable intersection's signature or an overload
                        // tsc picked, where infer found no signature itself.
                        None => match self.checked_parameter(&p.pattern) {
                            Some(t) => t,
                            None if self.graph.unit(self.file).program.source_type.is_javascript() => {
                                // Untyped JS files cannot carry TypeScript parameter
                                // annotations; match `tsc --allowJs` by typing
                                // uncontextualized lambda parameters as `any`.
                                Ty::Any
                            }
                            None => {
                                self.err(p.span, "cannot infer this parameter's type; annotate it");
                                Ty::Error
                            }
                        },
                    },
                },
            };
            let t = match &p.initializer {
                Some(init) => {
                    // The default has to fit the parameter, which nothing
                    // checked: `(n: number = "x") => n` was accepted and the
                    // store went in as a string.
                    //
                    // `in_body_elsewhere`, because the expression is written
                    // outside the body and built inside it: a module-scope
                    // name it reads is read from a lifted body and so needs a
                    // global slot, exactly as a named function's default does.
                    let t = if from_default {
                        self.in_body_elsewhere(init, None).widen_lits()
                    } else {
                        let got = self.in_body_elsewhere(init, Some(&t));
                        self.check_assign(init.span(), &got, &t);
                        t
                    };
                    binds.push(t.clone().without_undef());
                    // And the absence goes into the ABI, which is the half the
                    // comment above promises and only the hint used to supply.
                    // `(n = 5)` got it from the contextual `number | undefined`;
                    // `(n: number = 5)` was the annotation and nothing else, so
                    // the slot could not hold an absence, `is_nullish` folded to
                    // false, the default was never applied and the `0` the call
                    // site padded with was read as a number somebody wrote.
                    t.opt_with(Nullish::UNDEF)
                }
                // `b?: number` is the same promise a default makes about the
                // call site and a different one about the body: the caller may
                // leave it off and the body has to test. Only the annotation
                // was read here, so the slot could not hold an absence and
                // `a + (b ?? 100)` read the `0` the call padded with.
                None if p.optional => {
                    let t = t.opt_with(Nullish::UNDEF);
                    let bind = narrow_body
                        .map(|c| c.opt_with(Nullish::UNDEF))
                        .unwrap_or_else(|| t.clone());
                    binds.push(bind);
                    t
                }
                None => {
                    binds.push(narrow_body.unwrap_or_else(|| t.clone()));
                    t
                }
            };
            if let BindingPattern::BindingIdentifier(id) = &p.pattern
                && let Some(s) = self.binding_sym(id)
                && let Some(bound) = binds.last()
            {
                self.set_var_ty(s, bound.clone());
            }
            ptys.push(t);
        }
        // The rest, which is a field of its own on the parameter list rather
        // than the last of `items`, so a loop over those alone never saw it.
        // The body then read the name against no binding at all and got the
        // `number` an unknown symbol answers: `(a, ...rest: string[]) => rest.length`
        // reported "`number` has no property `length`" where the same
        // parameters on a `function` had always worked. This is `param_types`'
        // rest arm, said for a lambda.
        // How many of the position's parameters an unannotated rest gathers,
        // where the position has no rest of its own to hand it.
        let mut spread: Option<usize> = None;
        if let Some(rest) = &params.rest {
            let t = match &rest.type_annotation {
                Some(a) => self.resolve(&a.type_annotation),
                // The position says what a rest with no annotation holds, as
                // it does for any other parameter: its own rest where it has
                // one at this place, and otherwise every parameter it has left,
                // which is a tuple. `forEach((...args) => ...)` binds three.
                //
                // The function is then the position's own shape and not a rest
                // at all: it takes those parameters one by one, as whoever
                // calls it passes them, and the tuple is built on the way in.
                // A caller here is as often a lowering as a call, and none of
                // them packs an array for a callback that did not ask.
                None => match hint_fn.as_ref() {
                    Some(f) if f.rest && ptys.len() + 1 == f.params.len() => f.params[ptys.len()].clone(),
                    Some(f) if !f.rest => {
                        let parts: Vec<Ty> = f.params.iter().skip(ptys.len()).cloned().collect();
                        let shape = self.tuple_shape(&parts);
                        self.a.tuple_shape.insert(parts.clone(), shape);
                        self.a.tuple_shape_ids.insert(shape);
                        spread = Some(parts.len());
                        Ty::Tuple(crate::ty::TupleTy::required(parts))
                    }
                    _ => match forwarded(params, &body) {
                        Some(declared) => Ty::Array(Arc::new(declared.first().cloned().unwrap_or(Ty::Unknown))),
                        None => {
                            self.err(rest.span, "a rest parameter needs a type annotation");
                            Ty::Array(Arc::new(Ty::Error))
                        }
                    },
                },
            };
            let t = self.rest_param_ty(rest, t);
            // A rest written as a tuple every element of which is required
            // takes those parameters one by one as well, which is the shape
            // `FnTy::spread_tuple_rest` gives the type it is written into.
            if spread.is_none()
                && let Ty::Tuple(parts) = &t
                && parts.required_count() == parts.len()
            {
                let shape = self.tuple_shape(parts);
                self.a.tuple_shape.insert(parts.to_vec(), shape);
                self.a.tuple_shape_ids.insert(shape);
                spread = Some(parts.len());
            }
            binds.push(t.clone());
            match (&t, spread) {
                (Ty::Tuple(parts), Some(_)) => ptys.extend(parts.iter().cloned()),
                _ => ptys.push(t),
            }
        }
        // JavaScript callbacks routinely ignore trailing parameters. The
        // lifted function keeps the full arity so the indirect call site and
        // the callee always agree; the extra parameters are simply unnamed.
        //
        // Not where the position packs a rest and this lambda wrote plain
        // parameters. There the two arities are meant to differ: `(a) => a`
        // in a `(...args: unknown[]) => unknown` slot binds the first element
        // and not the array, which is what node calls it with, and padding to
        // the hint's one parameter made `a` the array. `fn_adapter` is what
        // bridges the two entries.
        //
        // Nor where this lambda wrote a rest of its own, which has already
        // taken every parameter the position had left.
        if let Some(f) = &hint_fn
            && !self.any_callback_nodes.contains(&node)
            && !(f.rest && params.rest.is_none())
            && params.rest.is_none()
        {
            for extra in f.params.iter().skip(ptys.len()) {
                ptys.push(extra.clone());
            }
        }
        self.bind_params(params, &binds);
        // Before the return is read off the body, which reads `this` too.
        if let Some(t) = &this_param {
            self.this_sym.push(t.clone());
        }

        let is_generator = function_kind == crate::ty::FunctionKind::Generator;
        // What a `function*`'s `yield`s hand over: its annotation's, the
        // position's, or failing both what its body yields, read once quietly.
        let declared_gen = if is_generator {
            ret_ann
                .map(|a| self.resolve(&a.type_annotation))
                .or_else(|| hint_fn.as_ref().map(|f| f.ret.clone()))
        } else {
            None
        };
        // What its `return` hands back and what its `yield`s are sent: what
        // it or its position says, or else what the check stage read off it.
        let (gen_ret, sent) = match declared_gen.as_ref().map(Ty::inner) {
            Some(Ty::Gen(_, r, n)) if **r != Ty::Never => ((**r).clone(), match &**n {
                Ty::Never => Ty::Unknown,
                n => n.clone(),
            }),
            _ if is_generator && !is_async => self.checked_generator_parts(node).unwrap_or((Ty::Void, Ty::Unknown)),
            _ => (Ty::Void, Ty::Unknown),
        };
        let yields = if is_generator {
            match declared_gen.as_ref().map(Ty::inner) {
                Some(Ty::Gen(t, ..) | Ty::AsyncGen(t)) => (**t).clone(),
                _ => {
                    let quiet = std::mem::replace(&mut self.quiet, true);
                    let prev_yield = self.yield_ty.replace(Ty::Unknown);
                    let probe = self.yield_probe.replace(Vec::new());
                    let prev_async = std::mem::replace(&mut self.in_async, is_async);
                    if let LamBody::Block(b) = &body {
                        self.tc_seq(&b.statements);
                    }
                    self.in_async = prev_async;
                    let seen = std::mem::replace(&mut self.yield_probe, probe).unwrap_or_default();
                    self.yield_ty = prev_yield;
                    self.quiet = quiet;
                    let seen: Vec<Ty> = seen.into_iter().filter(|t| *t != Ty::Error).collect();
                    match seen.len() {
                        0 => Ty::Undef,
                        1 => seen.into_iter().next().unwrap_or(Ty::Undef),
                        _ => Ty::Sum(self.intern_sum(seen)),
                    }
                }
            }
        } else {
            Ty::Void
        };
        let declared_ret = match ret_ann {
            _ if is_generator => Some(gen_ret),
            // `: unknown` on a closure inside a generic function's instance
            // (typically an unspecialized type parameter) takes the contextual
            // return type when available; an explicit `: any` annotation is
            // preserved so bodies like `(...literals): any => { return ... }`
            // are checked against `any` rather than an opaque branded return
            // type. Under `erased_depth > 0`, a non-literal `never` (from a
            // conditional/indexed type collapsing over erased type params) is
            // lifted to `unknown`.
            Some(a) => {
                let mut resolved = self.resolve(&a.type_annotation);
                if self.erased_depth > 0
                    && resolved == Ty::Never
                    && !super::decl::is_literal_never(&a.type_annotation)
                {
                    resolved = Ty::Unknown;
                }
                match (resolved, hint_fn.as_ref()) {
                    (Ty::Unknown, Some(f))
                        if !self.type_params.is_empty() && f.ret != Ty::Unknown && f.ret != Ty::Never =>
                    {
                        Some(f.ret.clone())
                    }
                    (t, _) => Some(t),
                }
            }
            // `Never` in a hint means the caller wants the return type
            // inferred, which is how `map` gets its element type. So does
            // `Awaitable`, and for the same reason: the position accepts the
            // value or a promise of it, so which one this body answers is the
            // body's to say. Taking the hint literally would give an
            // unannotated handler a type no expression can have.
            None => hint_fn
                .as_ref()
                .map(|f| f.ret.clone())
                .filter(|t| *t != Ty::Never && !matches!(t, Ty::Awaitable(_))),
        };
        // A position that takes the value or a promise of it still says what
        // the value is, which a `return` is typed against without being held
        // to it.
        let context = match hint_fn.as_ref().map(|f| &f.ret) {
            Some(Ty::Awaitable(t)) => Some((**t).clone()),
            _ => None,
        };
        let body_args = if params_bind_arguments(params) {
            super::ArgumentsUse::None
        } else {
            body.arguments_use()
        };
        let names = body_args != super::ArgumentsUse::None;
        let args_use = if is_arrow { super::ArgumentsUse::None } else { body_args };
        let reads_arguments = args_use != super::ArgumentsUse::None;
        let arguments_length_only = args_use == super::ArgumentsUse::LengthOnly;
        let mut min = match (spread, &hint_fn) {
            (Some(_), Some(f)) => f.min_args.max(crate::infer::decl::type_min_args(params, ptys.len())),
            _ => crate::infer::decl::type_min_args(params, ptys.len()),
        };
        // In JS units, untyped functions routinely implement default parameters
        // via body checks (`void 0 === t && (t = 0)`) after transpilation;
        // trailing `any`/optional parameters accept omitted arguments as `undefined`.
        if self.graph.unit(self.file).program.source_type.is_javascript()
            && hint_fn.is_none()
            && spread.is_none()
        {
            while min > 0 {
                let p_ann = params.items.get(min - 1).and_then(|it| it.type_annotation.as_ref());
                let p_ty = ptys.get(min - 1);
                if p_ann.is_none() && p_ty.is_some_and(|t| matches!(t, Ty::Any) || t.is_opt()) {
                    min -= 1;
                } else {
                    break;
                }
            }
        }
        let rest = super::argument_tail(&mut ptys, params.rest.is_some() && spread.is_none(), args_use);
        // A named function expression binds its own name inside its own body.
        // Pre-bind with contextual parameters before `body_return_ty` so
        // recursive calls inside an unannotated body see the function's
        // parameter types and `void` (which `join_returns` ignores).
        if declared_ret.is_none()
            && let Some(sym) = self_sym
        {
            let prelim_outer = match (is_generator, is_async) {
                (true, false) => Ty::Gen(Arc::new(yields.clone()), Arc::new(Ty::Void), Arc::new(sent.clone())),
                (true, true) => Ty::AsyncGen(Arc::new(yields.clone())),
                (false, true) => Ty::Promise(Arc::new(Ty::Void)),
                (false, false) => Ty::Void,
            };
            let mut prelim_fty = crate::ty::FnTy::with_rest(ptys.clone(), prelim_outer, min, rest);
            prelim_fty.this_param = this_param.clone().map(Arc::new);
            self.set_var_ty(sym, Ty::Fn(Arc::new(prelim_fty)));
        }
        let ret = match declared_ret {
            Some(t) => t,
            None => match &body {
                LamBody::Expr(e) => self.tc_expr(e, context.as_ref()),
                LamBody::Block(b) => {
                    let outer = std::mem::replace(&mut self.in_async, is_async);
                    let found = self.body_return_ty(node, &b.statements, context.as_ref());
                    self.in_async = outer;
                    found.unwrap_or(Ty::Void)
                }
            },
        };
        // What the body itself answers, which for an `async` one is what its
        // promise resolves to.
        //
        // The hint is read through whatever wraps it, because the callback
        // types node declares are unions: `void | Promise<void>` is
        // `Promise<void> | undefined` here, and an `async` body written into
        // that position answers `void`. Taking the union literally gave the
        // body a return type of `Promise<Promise<void> | undefined>`, which
        // fits neither signature it was written for.
        // `Promise<string> | string` is what a handler may answer, and an
        // `async` one written there resolves to the `string` either stands
        // for, which is `Awaited<R>`: each promise for what it settles with
        // and every other member as it is.
        let inner_ret = match (is_async, ret.inner()) {
            (true, Ty::Promise(t)) => (**t).clone(),
            (true, Ty::Sum(_)) => self.awaited_union(&ret, Span::default()).unwrap_or(ret),
            _ => ret,
        };
        // An `async` function's declared return type is what it resolves to,
        // and a generator's is the generator.
        let outer_ret = match (is_generator, is_async) {
            (true, false) => Ty::Gen(Arc::new(yields.clone()), Arc::new(inner_ret.clone()), Arc::new(sent.clone())),
            (true, true) => Ty::AsyncGen(Arc::new(yields.clone())),
            (false, true) => Ty::Promise(Arc::new(inner_ret.clone())),
            (false, false) => inner_ret.clone(),
        };
        // Bind (or update) the named function expression's own symbol with its
        // finalized signature before checking its body.
        if let Some(sym) = self_sym {
            let mut self_fty = crate::ty::FnTy::with_rest(ptys.clone(), outer_ret.clone(), min, rest);
            self_fty.this_param = this_param.clone().map(Arc::new);
            self.set_var_ty(sym, Ty::Fn(Arc::new(self_fty)));
        }

        let n = self.lambda_n;
        self.lambda_n += 1;
        let np = ptys.len();
        let scope = self.scope;
        self.a.lambdas.insert(
            (scope, node),
            Lambda {
                function_kind,
                ll_name: format!("@lambda.{n}"),
                params: ptys.clone(),
                param_repr: vec![Repr::F64; np],
                ret: inner_ret.clone(),
                ret_repr: Repr::F64,
                nat_ret: Repr::Int,
                captures: Vec::new(),
                captures_this: None,
                is_async,
                is_generator,
                yields: yields.clone(),
                sent,
                // The same two the type below carries, so the builder reads
                // them rather than working them out from `params` again.
                rest,
                min_args: min,
                // Both set below, once the body is known to name it.
                reads_arguments: false,
                arguments_length_only: false,
                captures_arguments: false,
                this_param: this_param.clone(),
                spread_rest: spread,
            },
        );

        // An arrow has no `arguments` of its own and reads the enclosing
        // function's, so the value rides in a slot after the receiver exactly
        // as `this` does. The chain works one level at a time: an arrow inside
        // an arrow captures from the one around it, which captured from the
        // `function` that built the array.
        let captures_arguments =
            is_arrow && names && self.binds_arguments.last().copied().unwrap_or(false);
        if let Some(l) = self.lam_mut(node) {
            l.captures_arguments = captures_arguments;
        }
        self.enter_arguments(args_use, &ptys, rest, params.span);
        *self.binds_arguments.last_mut().unwrap() |= captures_arguments;
        if let Some(l) = self.lam_mut(node) {
            l.reads_arguments = reads_arguments;
            l.arguments_length_only = arguments_length_only;
        }
        let prev = self.cur_fn.replace(FnKey::Lambda(node));
        let prev_async = std::mem::replace(&mut self.in_async, is_async);
        // A `yield` belongs to the nearest function, so one in an arrow inside
        // a generator is not the generator's.
        let prev_yield = std::mem::replace(&mut self.yield_ty, is_generator.then(|| yields.clone()));
        let prev_hinted =
            std::mem::replace(&mut self.ret_hinted, ret_ann.is_none() && inner_ret == Ty::Bool);
        match &body {
            LamBody::Block(b) => {
                self.tc_seq(&b.statements);
                // The same check a named function gets, run after `tc_seq` so
                // exhaustive switches inside the body have already been recorded.
                let voidable = crate::infer::check::voidable_ret(&inner_ret);
                if !voidable && !is_generator && !self.always_returns(&b.statements) {
                    self.err(
                        b.span,
                        format!("not all code paths return a value; this function has to answer with a `{inner_ret}`"),
                    );
                }
            }
            LamBody::Expr(e) => {
                let got = self.tc_expr(e, Some(&inner_ret));
                let adopted = is_async && !is_generator && self.adopted_return(&got, &inner_ret);
                // A body `tsc` reads as `any`, a call through `Handler<any> |
                // MiddlewareHandler`, is taken as the position's: the value
                // is asked what it is where the answer is converted.
                if inner_ret != Ty::Void && !self.ret_hinted && !adopted && !self.checked_is_untyped(e.node_id()) {
                    self.check(e.span(), &got, &inner_ret);
                }
            }
        }
        let name = self.lam(node).unwrap().ll_name.clone();
        if let Some(class) = self.callable_return_body(&body) {
            self.a.callable_returns.insert(name, class);
        } else {
            self.a.callable_returns.remove(&name);
        }
        if this_param.is_some() {
            self.this_sym.pop();
        }
        self.cur_fn = prev;
        self.binds_arguments.pop();
        self.in_async = prev_async;
        self.yield_ty = prev_yield;
        self.ret_hinted = prev_hinted;

        // `this` inside an arrow is the enclosing method's receiver, which is
        // a value the lifted body cannot otherwise reach. A body with a
        // receiver of its own takes it from the call instead.
        let takes_this =
            self.this_sym.last().cloned().filter(|_| this_param.is_none() && reads_this(&body));
        let mut caps = self.free_vars(params, &body);
        // A member of a family reaches the others, and itself, through the
        // environment they share, so none of them is a capture.
        if let Some((decl, family)) = &self.member_decl
            && *decl == node
        {
            let named: Vec<SymbolId> = caps.iter().copied().filter(|c| family.contains(c)).collect();
            caps.retain(|c| !family.contains(c));
            self.a.family_refs.insert((self.scope, node), named);
        } else if let Some(sym) = self_sym {
            // A self-referential named function expression forms a one-member
            // family so its environment carries the founder slot ahead of its
            // captures; non-self-referential ones stay plain `ClosureKind::Fresh`.
            if caps.contains(&sym) {
                caps.retain(|c| *c != sym);
                self.a.family_refs.insert((self.scope, node), vec![sym]);
            } else {
                self.a.family_refs.remove(&(self.scope, node));
            }
        }
        // A captured variable that is also assigned must be shared, not copied,
        // so it moves into a heap cell that both frames point at. Assigned
        // means written somewhere after its declaration, which a `let` and a
        // parameter often are not: `offset(value)` returning `n => n + value`
        // used to put `value` in a cell for a reader that was two loads deep
        // on every call, and an allocation on every closure made.
        //
        // A variable captured inside its own initializer is the same case
        // arriving differently: the closure is made before the assignment, so
        // copying the value would copy one that is not there yet. That is what
        // `const server = createServer(() => server.address())` is, which is
        // the shape node's own documentation is written in.
        //
        // And one declared below the closure in the function that writes
        // both, which is the same case a third way: the closure is made
        // before the declaration runs. A member of a family is made after
        // everything it captures, so it captures none of them this way.
        let member = self.member_decl.clone().filter(|(decl, _)| *decl == node).map(|(_, family)| family);
        let own = member.as_ref().and_then(|family| {
            family.iter().copied().find(|m| self.local_fn_decl(*m).is_some_and(|f| f.node_id() == node))
        });
        for c in &caps {
            let late = match (&member, own) {
                (Some(family), Some(own)) => self.family_captures_early(family, own, *c),
                (Some(_), None) => false,
                (None, _) => self.declared_below(*c, node),
            };
            if late {
                self.a.late_bound.insert(*c);
            }
            if late || self.written(*c) || self.initializing.contains(c) {
                self.a.boxed.insert(*c);
            }
        }
        if let Some(l) = self.lam_mut(node) {
            l.captures = caps;
            l.captures_this = takes_this;
        }
        // A parameter with a default or a `?` is one a call may leave off, and
        // the count is the only thing that says so: `b?: string` and
        // `b: string | undefined` are one `Ty` and `params` cannot tell them
        // apart. A named function has read this since `collect_fns`; a lambda
        // answered `params.len()`, so `f()` on `(n: number = 5) => n * 2` was
        // refused for taking too few.
        let mut fty = crate::ty::FnTy::with_rest(ptys, outer_ret.clone(), min, rest);
        fty.this_param = this_param.map(Arc::new);
        if self.erased_depth > 0
            && (ret_ann.is_some() || outer_ret == Ty::Void)
            && let Some(local) = self.graph.unit(self.file).local_node_id(node)
        {
            let tps = match self.graph.unit(self.file).semantic.nodes().kind(local) {
                oxc_ast::AstKind::ArrowFunctionExpression(f) => f.type_parameters.as_deref(),
                oxc_ast::AstKind::Function(f) if f.r#type == FunctionType::FunctionExpression => {
                    f.type_parameters.as_deref()
                }
                _ => None,
            };
            if tps.is_some() {
                let own = self.type_params.pop();
                self.attach_generic_signature(
                    &mut fty,
                    tps,
                    params,
                    ret_ann.map(|a| &a.type_annotation),
                );
                if let Some(own) = own {
                    self.type_params.push(own);
                }
            }
        }
        Ty::Fn(Arc::new(fty))
    }
}

impl<'a> Infer<'a> {
    /// A call to a function declared inside a body that hands a structural
    /// parameter a layout merely containing the declared one.
    ///
    /// `specialise_plain` compiles a top-level function again for such a
    /// call; this is the same for one declared in a body, made the way an
    /// instance of a body-local generic is, so it captures what the
    /// declaration captures. `None` where every argument already fits.
    pub(super) fn tc_local_specialised_call(
        &mut self,
        c: &'a CallExpression<'a>,
        sym: SymbolId,
        f: &'a Function<'a>,
    ) -> Option<Ty> {
        let body = f.body.as_ref()?;
        let Some(Ty::Fn(declared)) = self.a.var_ty.get(&sym).cloned() else { return None };
        let over = self.param_overrides(c, &declared.params);
        if over.is_empty() {
            return None;
        }
        let mut params = declared.params.clone();
        for (i, t) in over {
            if let Some(slot) = params.get_mut(i) {
                *slot = t;
            }
        }
        let owner = self.local_generic_owner.get(&(self.scope, sym)).copied().unwrap_or(self.scope);
        let at = (owner, sym, params.clone());
        let (scope, ft) = match self.local_generic_instances.get(&at) {
            Some(known) => known.clone(),
            None => {
                let outer = self.scope;
                let scope = self.fresh_scope();
                self.scope = scope;
                let mut provisional = (*declared).clone();
                provisional.params = params.clone();
                self.local_generic_instances.insert(at.clone(), (scope, provisional));
                self.local_generic_owner.insert((scope, sym), owner);
                self.forced_params = Some(params);
                // An instance of a member is a member: it reaches the others
                // through the environment its declaration's closure holds.
                let family = self.family_of(sym).map(|members| (f.node_id(), members));
                let held = std::mem::replace(&mut self.member_decl, family);
                let t = self.tc_lambda(
                    f.node_id(),
                    &f.params,
                    LamBody::Block(body),
                    f.return_type.as_deref(),
                    f.r#async,
                    None,
                    GenericSyntax::Fn(f).function_kind(),
                    None,
                );
                self.member_decl = held;
                self.forced_params = None;
                self.scope = outer;
                let Ty::Fn(ft) = t else { return Some(Ty::Error) };
                let ft = Arc::unwrap_or_clone(ft);
                self.local_generic_instances.insert(at, (scope, ft.clone()));
                self.a.local_instances.entry((owner, sym)).or_default().push(scope);
                self.local_instance_fns.push((self.file, scope, f));
                (scope, ft)
            }
        };
        self.a.local_calls.insert((self.scope, c.node_id()), super::LocalCall { scope, node: f.node_id(), sig: ft.clone() });
        self.tc_expr(&c.callee, None);
        self.tc_call_args_rest(c, &ft.params, ft.min_args, ft.rest, "this function");
        Some(ft.ret.clone())
    }

    /// The same for a module's `const` bound to an arrow, which is a closure
    /// value rather than a declaration: `escapeToBuffer(r, buf)` hands a
    /// `string[]` to a `(string | Promise<string>)[]` that the body writes
    /// back into, so the body is compiled again over what it was handed
    /// rather than handed a copy whose writes the caller would not see.
    pub(super) fn tc_const_arrow_specialised_call(
        &mut self,
        c: &'a CallExpression<'a>,
        sym: SymbolId,
    ) -> Option<Ty> {
        let ConstInitializer { file, expression, annotation } = self.const_initializers.get(&sym).copied()?;
        let Expression::ArrowFunctionExpression(arrow) = expression else { return None };
        if arrow.type_parameters.is_some() || annotation.is_some() {
            return None;
        }
        let Some(Ty::Fn(declared)) = self.a.var_ty.get(&sym).cloned() else { return None };
        let over = self.param_overrides(c, &declared.params);
        if over.is_empty() {
            return None;
        }
        let mut params = declared.params.clone();
        for (i, t) in over {
            if let Some(slot) = params.get_mut(i) {
                *slot = t;
            }
        }
        // The module's top level is built in the first scope, whichever
        // instance's body the call is in.
        let owner = 0;
        let at = (owner, sym, params.clone());
        let (scope, ft) = match self.local_generic_instances.get(&at) {
            Some(known) => known.clone(),
            None => {
                let (outer, outer_file) = (self.scope, self.file);
                let scope = self.fresh_scope();
                self.scope = scope;
                self.file = file;
                let mut provisional = (*declared).clone();
                provisional.params = params.clone();
                self.local_generic_instances.insert(at.clone(), (scope, provisional));
                self.forced_params = Some(params);
                let body = GenericSyntax::Arrow(arrow).body()?;
                let t = self.tc_lambda(
                    arrow.node_id(),
                    &arrow.params,
                    body,
                    arrow.return_type.as_deref(),
                    arrow.r#async,
                    None,
                    crate::ty::FunctionKind::Arrow,
                    None,
                );
                self.forced_params = None;
                self.scope = outer;
                self.file = outer_file;
                let Ty::Fn(ft) = t else { return Some(Ty::Error) };
                let ft = Arc::unwrap_or_clone(ft);
                self.local_generic_instances.insert(at, (scope, ft.clone()));
                self.a.local_instances.entry((owner, sym)).or_default().push(scope);
                self.local_instance_arrows.push((file, scope, expression));
                (scope, ft)
            }
        };
        self.a.local_calls.insert((self.scope, c.node_id()), super::LocalCall { scope, node: arrow.node_id(), sig: ft.clone() });
        self.tc_expr(&c.callee, None);
        self.tc_call_args_rest(c, &ft.params, ft.min_args, ft.rest, "this function");
        Some(ft.ret.clone())
    }

    /// A call to a generic function declared inside a body.
    ///
    /// `tsc` reads its type parameters off each call. The body here is typed
    /// again per set of them under a scope of its own, as a generic
    /// function's is, and the builder makes a closure per instance where the
    /// function is declared, so what a call answers is the instance's result
    /// rather than the bound its declaration was erased to:
    /// `again(name, () => view(name))` is a `Promise<View>`, not a
    /// `Promise<unknown>`.
    pub(super) fn tc_local_generic_call(
        &mut self,
        c: &'a CallExpression<'a>,
        sym: SymbolId,
        file: FileId,
        f: &'a Function<'a>,
        hint: Option<&Ty>,
    ) -> Ty {
        let (Some(ps), Some(body)) = (f.type_parameters.as_deref(), &f.body) else {
            return self.tc_value_call(c, hint);
        };
        let params = super::decl::type_params_of(ps);
        let written: Vec<&'a TSType<'a>> = match &c.type_arguments {
            Some(a) => a.params.iter().collect(),
            None => Vec::new(),
        };
        let name = f.id.as_ref().map(|i| i.name.to_string()).unwrap_or_default();
        let Some(args) = self.read_type_args(
            super::generic::CallSite { span: c.span, node: Some(c.node_id()) },
            &name,
            &params,
            file,
            &written,
            Decl {
                params: &f.params.items,
                rest: f.params.rest.as_ref().and_then(|r| super::generic::rest_type(r)),
                ret: f.return_type.as_ref().map(|a| &a.type_annotation),
            },
            &c.arguments,
            hint,
        ) else {
            return self.tc_value_call(c, hint);
        };
        let targs: Vec<Ty> = params.iter().map(|p| args.get(&p.name).cloned().unwrap_or(Ty::Unknown)).collect();
        // Keyed by the scope the declaration was typed in: a call from inside
        // one of its own instances is a call to the same set of instances.
        let declared = self.local_generic_owner.get(&(self.scope, sym)).copied().unwrap_or(self.scope);
        let at = (declared, sym, targs);
        let (scope, ft) = match self.local_generic_instances.get(&at) {
            Some(known) => known.clone(),
            None => {
                let outer = self.scope;
                let declared_in = declared;
                let scope = self.fresh_scope();
                self.scope = scope;
                self.type_params.push(args);
                // Registered at what its declaration says before the body is
                // typed, so a call to itself inside it finds this instance
                // rather than making another.
                let declared_sig = {
                    let params = self.param_types(&f.params);
                    let ret = match &f.return_type {
                        Some(a) => self.resolve(&a.type_annotation),
                        None => Ty::Unknown,
                    };
                    crate::ty::FnTy::new(params, ret)
                };
                self.local_generic_instances.insert(at.clone(), (scope, declared_sig));
                self.local_generic_owner.insert((scope, sym), declared_in);
                let t = self.tc_lambda(
                    f.node_id(),
                    &f.params,
                    LamBody::Block(body),
                    f.return_type.as_deref(),
                    f.r#async,
                    None,
                    GenericSyntax::Fn(f).function_kind(),
                    None,
                );
                self.type_params.pop();
                self.scope = outer;
                let Ty::Fn(ft) = t else { return Ty::Error };
                let ft = Arc::unwrap_or_clone(ft);
                self.local_generic_instances.insert(at, (scope, ft.clone()));
                self.a.local_instances.entry((declared_in, sym)).or_default().push(scope);
                self.local_instance_fns.push((self.file, scope, f));
                (scope, ft)
            }
        };
        self.a.local_calls.insert((self.scope, c.node_id()), super::LocalCall { scope, node: f.node_id(), sig: ft.clone() });
        self.tc_expr(&c.callee, None);
        self.tc_call_args_rest(c, &ft.params, ft.min_args, ft.rest, "this function");
        ft.ret.clone()
    }
}

/// Whether an expression is literals all the way down, so typing it needs no
/// other declaration's type.
fn reads_nothing(e: &Expression<'_>) -> bool {
    match e.without_parentheses() {
        Expression::StringLiteral(_)
        | Expression::NumericLiteral(_)
        | Expression::BooleanLiteral(_)
        | Expression::NullLiteral(_) => true,
        Expression::TemplateLiteral(t) => t.expressions.is_empty(),
        Expression::UnaryExpression(u) => {
            u.operator == oxc_syntax::operator::UnaryOperator::UnaryNegation && reads_nothing(&u.argument)
        }
        Expression::ArrayExpression(a) => a.elements.iter().all(|el| el.as_expression().is_some_and(reads_nothing)),
        Expression::ObjectExpression(o) => o.properties.iter().all(|p| match p {
            ObjectPropertyKind::ObjectProperty(p) => {
                !p.computed && !p.method && p.kind == PropertyKind::Init && reads_nothing(&p.value)
            }
            ObjectPropertyKind::SpreadProperty(_) => false,
        }),
        Expression::TSAsExpression(a) => {
            let pure_cast = matches!(
                &a.type_annotation,
                TSType::TSNumberKeyword(_)
                    | TSType::TSStringKeyword(_)
                    | TSType::TSBooleanKeyword(_)
                    | TSType::TSBigIntKeyword(_)
                    | TSType::TSNullKeyword(_)
                    | TSType::TSUndefinedKeyword(_)
                    | TSType::TSUnknownKeyword(_)
                    | TSType::TSAnyKeyword(_)
            ) || matches!(&a.type_annotation, TSType::TSTypeReference(r)
                if matches!(&r.type_name, TSTypeName::IdentifierReference(id) if id.name == "const"));
            pure_cast && reads_nothing(&a.expression)
        }
        Expression::TSSatisfiesExpression(s) => reads_nothing(&s.expression),
        _ => false,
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
