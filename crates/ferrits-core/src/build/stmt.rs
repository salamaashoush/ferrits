//! Statements. Control flow, loops and the iteration protocols behind `for..of`,
//! including what a generator and an async generator hand over.

use std::sync::Arc;
use super::*;
use crate::build::lower::collection::{Walk, WalkItem};

#[derive(Clone, Copy)]
pub(in crate::build) enum SyncIterator {
    Generator,
    Iterator,
}

impl SyncIterator {
    fn close(self) -> &'static str {
        match self { Self::Generator => "ts_gen_close", Self::Iterator => "ts_iter_close" }
    }
}

/// The generator a `yield*` is stepping, which a `return()` or a `throw(e)`
/// arriving at its `yield` goes on to. The async one carries the block the
/// `yield*` ends at, which is where an inner `throw(e)` that ends it goes.
pub(in crate::build) enum Delegate {
    Sync(Operand, Ty),
    Async(Operand, Ty, BlockId),
}

/// What receives each key/element in a `for...in` or `for...of` loop: either a
/// fresh `const`/`let` binding pattern or an existing mutable identifier.
#[derive(Clone, Copy)]
enum LoopTarget<'a> {
    Decl(&'a BindingPattern<'a>),
    Assign(&'a IdentifierReference<'a>),
}

impl<'a> Builder<'a> {
    /// One statement, and where it is refused the refusal is written down
    /// and the statement after it is built all the same.
    ///
    /// A declaration is the exception. What it would have bound is bound to
    /// nothing, so every later statement in its list would be refused for
    /// reading a name that is not there, and those refusals are about this
    /// compiler rather than about the program. Its refusal goes up to the
    /// statement that holds the list, which is one the walk can step over.
    pub(in crate::build) fn stmt(&mut self, stmt: &'a Statement<'a>) -> R<()> {
        let mark = self.mark();
        let built = self.stmt_inner(stmt).and_then(|()| match self.refused.take() {
            Some((span, why)) => err(self.file, span, why),
            None => Ok(()),
        });
        let Err(e) = built else { return Ok(()) };
        if self.full() || matches!(stmt, Statement::VariableDeclaration(_) | Statement::ClassDeclaration(_) | Statement::FunctionDeclaration(_)) {
            return Err(e);
        }
        self.record(e);
        self.rewind(mark);
        Ok(())
    }

    fn stmt_inner(&mut self, stmt: &'a Statement<'a>) -> R<()> {
        self.span = stmt.span();
        match stmt {
            Statement::VariableDeclaration(d) => self.var_decl(d),
            Statement::ClassDeclaration(class) => {
                if class.declare {
                    return Ok(());
                }
                let Some(key) = self.a.local_class_nodes.get(&(self.scope, class.node_id())).cloned() else {
                    return err(self.file, class.span, "this class declaration has no layout");
                };
                let (rv, ty, repr) = self.constructor_value(&key, class.span)?;
                let Some(sym) = class.id.as_ref().and_then(|id| self.sym_of(id)) else {
                    return err(self.file, class.span, "a class declaration needs a binding");
                };
                let local = self.body.new_local(ty, repr, class.id.as_ref().map(|id| id.name.to_string()));
                self.vars.insert(sym, local);
                self.emit(StmtKind::StorageLive(local));
                self.emit(StmtKind::Assign(Place::Local(local), rv));
                self.static_inits(class, &key, Some(Operand::Copy(Place::Local(local))))
            }
            // A function declared inside a body: the closure the checker
            // typed, bound to its name here, the same three statements a
            // class declaration is.
            Statement::FunctionDeclaration(f) => {
                let (Some(fb), Some(id)) = (&f.body, &f.id) else {
                    return err(self.file, f.span, "a nested function needs a body and a name");
                };
                let Some(sym) = self.sym_of(id) else {
                    return err(self.file, f.span, "a nested function needs a binding");
                };
                // A member of a family is bound where its family is made:
                // above here, or below where it captured something the list
                // declares further down.
                if self.a.family_refs.contains_key(&(self.scope, f.node_id())) {
                    return Ok(());
                }
                // One that calls itself captures its own binding, which the
                // checker boxed: the cell is made before the closure, the way
                // a `const` whose initialiser captures it is, so the closure
                // takes the cell and the store below fills it.
                let boxed = self.a.boxed.contains(&sym);
                let ty = self.var_ty(sym);
                let repr = self.var_repr(sym);
                let local = self.body.new_local(ty.clone(), repr, Some(id.name.to_string()));
                self.body.locals[local as usize].boxed = boxed;
                self.body.locals[local as usize].cell = boxed;
                self.vars.insert(sym, local);
                self.emit(StmtKind::StorageLive(local));
                if boxed {
                    self.emit(StmtKind::Assign(Place::Local(local), RValue::NewCell(zero_of(&ty, repr))));
                }
                let (rv, t, r) = self.lambda(f.node_id(), &f.params, LamBody::Block(fb), f.span)?;
                let (rv, _, _) = self.convert(rv, t, r, &ty, repr);
                let v = self.materialise(rv, ty, repr);
                let dest = if boxed { Place::Cell(local) } else { Place::Local(local) };
                self.emit(StmtKind::Assign(dest, RValue::Use(v)));
                // A generic one has a body per set of type arguments its calls
                // gave it, each typed under a scope of its own. They capture
                // what the declaration captures, so each is called with the
                // environment of the closure just made rather than a closure
                // of its own: a call inside another closure reaches it through
                // the one binding it captured.
                let instances = self.a.local_instances.get(&(self.scope, sym)).cloned().unwrap_or_default();
                let declared = self.a.lambdas.get(&(self.scope, f.node_id())).map(|l| (l.captures.clone(), l.captures_this.is_some(), l.captures_arguments));
                for s in instances {
                    let instance = self.a.lambdas.get(&(s, f.node_id())).map(|l| (l.captures.clone(), l.captures_this.is_some(), l.captures_arguments));
                    if instance != declared {
                        return err(self.file, f.span, format!(
                            "an instance of `{}` captures what its declaration does not, so it cannot share its environment",
                            id.name
                        ));
                    }
                    let outer = std::mem::replace(&mut self.scope, s);
                    let built = self.lambda(f.node_id(), &f.params, LamBody::Block(fb), f.span);
                    self.scope = outer;
                    built?;
                }
                Ok(())
            }
            Statement::ExpressionStatement(e) => {
                if crate::loader::side_effect_import(&e.expression) { return Ok(()); }
                // `X.prototype.m = function () { ... }` is the definition site
                // of an extension and emits nothing: the body is a function of
                // its own, built once per receiver by `build_extensions`, and
                // there is no prototype object here to store into.
                if let Expression::AssignmentExpression(a) = &e.expression {
                    if self.a.es5_skipped_writes.contains(&a.node_id()) {
                        return Ok(());
                    }
                    if a.operator == AssignmentOperator::Assign
                        && self.a.cjs_units.contains(&self.file)
                        && crate::infer::proto::cjs_export_target(&a.left, |id| self.sym_of_ref(id).is_some())
                    {
                        return Ok(());
                    }
                    if let AssignmentTarget::StaticMemberExpression(m) = &a.left
                        && self.is_ext_write(m)
                    {
                        return Ok(());
                    }
                }
                // An assignment written as a statement answers with what it
                // stored, and nobody reads it. Saying so here is what stops
                // the place being read back: for a counted one that read is a
                // load, a retain and a release, all of them per store.
                self.discard = matches!(&e.expression, Expression::AssignmentExpression(_) | Expression::YieldExpression(_));
                if let Expression::CallExpression(c) = e.expression.without_parentheses() {
                    self.discarded_calls.insert(c.node_id());
                }
                let (rv, ty, repr) = self.expr(&e.expression)?;
                self.discard = false;
                if ty == Ty::Void && matches!(rv, RValue::Use(Operand::Const(Const::Undef))) {
                    return Ok(());
                }
                // A discarded value is still a value, and a counted one has to
                // be released. A call that can unwind is already a terminator
                // with a destination, so it lands in a local and the release
                // pass sees it die; one that cannot unwind stays an rvalue, and
                // evaluating it in place gave the reference it produced nowhere
                // to go. `b.fill(0);` as a statement leaked the array it
                // answers, once per call, and `b.slice(0, 2);` leaked the one
                // it built.
                if crate::mir::rc_managed(&ty) {
                    let o = self.into_temp(rv, ty, repr);
                    self.emit(StmtKind::Eval(RValue::Use(o)));
                } else {
                    self.emit(StmtKind::Eval(rv));
                }
                Ok(())
            }
            Statement::BlockStatement(b) => self.scoped(&b.body),
            // A type declared in a body is the checker's alone.
            Statement::EmptyStatement(_) | Statement::TSTypeAliasDeclaration(_) | Statement::TSInterfaceDeclaration(_) => Ok(()),
            Statement::IfStatement(s) => self.if_stmt(s),
            Statement::WhileStatement(s) => self.while_stmt(s),
            Statement::DoWhileStatement(s) => self.do_while(s),
            Statement::ForStatement(s) => self.for_stmt(s),
            Statement::ReturnStatement(s) => self.return_stmt(s),
            Statement::BreakStatement(s) => self.break_stmt(s),
            Statement::ContinueStatement(s) => self.continue_stmt(s),
            Statement::ThrowStatement(s) => {
                let (rv, ty, repr) = self.expr(&s.argument)?;
                // A view travels as the object behind it. Thrown as itself, a
                // `catch` would find a box of the view where it reads the
                // object's own type.
                let (rv, ty, repr) = if matches!(ty.inner(), Ty::Iface(_)) {
                    self.convert(rv, ty, repr, &Ty::Unknown, Repr::F64)
                } else {
                    (rv, ty, repr)
                };
                let o = self.owned(rv, ty, repr);
                self.used_rt.insert("ts_throw");
                // A throw caught by a `try` in this same function reaches that
                // handler's pad, so it is an edge like any other and liveness
                // follows it. Outside a `try` there is nothing left in this
                // frame to release: everything it owned is dead by the throw
                // and `rc.rs` has already placed those releases above it.
                let unwind = self.catch_target();
                self.terminate(Term::Throw { value: o, unwind });
                self.stop();
                Ok(())
            }
            Statement::TryStatement(s) => self.try_stmt(s),
            Statement::ForOfStatement(s) => self.for_of(s),
            Statement::ForInStatement(s) => self.for_in(s),
            Statement::SwitchStatement(s) => self.switch_stmt(s),
            Statement::LabeledStatement(s) => {
                self.pending_label = Some(s.label.name.to_string());
                self.stmt(&s.body)
            }
            other => err(self.file, 
                other.span(),
                format!("{} is not supported yet in the MIR builder", stmt_kind(other)),
            ),
        }
    }

    /// The bodies a module's `const` arrow was compiled again as, each for
    /// a call that handed it containers it holds differently. Each is called
    /// with the environment of the closure just made, as a body-local
    /// function's instances are.
    fn const_arrow_instances(&mut self, sym: SymbolId, init: &'a Expression<'a>) -> R<()> {
        let Expression::ArrowFunctionExpression(arrow) = init else { return Ok(()) };
        let instances = self.a.local_instances.get(&(0, sym)).cloned().unwrap_or_default();
        if instances.is_empty() {
            return Ok(());
        }
        let declared = self.a.lambdas.get(&(self.scope, arrow.node_id())).map(|l| l.captures.clone());
        for s in instances {
            if self.a.lambdas.get(&(s, arrow.node_id())).map(|l| l.captures.clone()) != declared {
                return err(self.file, arrow.span, "an instance of this arrow captures what its declaration does not, so it cannot share its environment");
            }
            let Some(body) = crate::infer::GenericSyntax::Arrow(arrow).body() else { return Ok(()) };
            let outer = std::mem::replace(&mut self.scope, s);
            let built = self.lambda(arrow.node_id(), &arrow.params, body, arrow.span);
            self.scope = outer;
            built?;
        }
        Ok(())
    }

    fn var_decl(&mut self, decl: &'a VariableDeclaration<'a>) -> R<()> {
        self.var_decl_boxed(decl)?;
        Ok(())
    }

    /// Declares, and reports which of the new bindings live in a heap cell.
    fn var_decl_boxed(&mut self, decl: &'a VariableDeclaration<'a>) -> R<Vec<LocalId>> {
        let mut boxed_locals = Vec::new();
        for d in &decl.declarations {
            if self.a.js_enum_decls.contains(&d.node_id()) {
                continue;
            }
            // A declarator that names a module was resolved at compile time
            // and has nothing to store.
            if self.module_binding(d) {
                continue;
            }
            // A generic class in a body is one class per set of type arguments,
            // each built where a `new` names it, and the binding holds none.
            if matches!(d.init.as_ref().map(Expression::without_parentheses),
                Some(Expression::ClassExpression(class)) if class.type_parameters.is_some())
            {
                continue;
            }
            let BindingPattern::BindingIdentifier(id) = &d.id else {
                // A destructuring binding evaluates its source once and then
                // pulls each name out of it.
                let Some(init) = &d.init else {
                    return err(self.file, d.span, "a destructuring binding needs an initialiser");
                };
                if self.a.empty_fallback.contains(&init.node_id())
                    && let BindingPattern::ObjectPattern(op) = &d.id
                    && let Some(left) = crate::infer::check::empty_fallback(init)
                {
                    self.bind_fallback(op, left)?;
                    continue;
                }
                let (rv, t, r) = self.expr(init)?;
                let src = self.materialise(rv, t.clone(), r);
                let pattern_ty = if self.node_ty(init.node_id()) == Ty::Any { Ty::Any } else { t };
                self.bind_pattern(&d.id, src, &pattern_ty, r)?;
                continue;
            };
            let Some(sym) = self.sym_of(id) else { continue };
            let factory_site = self
                .a
                .factory_site_decls
                .get(&d.node_id())
                .and_then(|s| self.a.factory_sites.get(s))
                .cloned();
            if let Some((name, ty, repr)) = self.globals.get(&sym).cloned() {
                if let Some(site) = factory_site {
                    let (rv, got_ty, got_repr) = self.lower_factory_site(&site)?;
                    let (rv, _, _) = self.convert(rv, got_ty, got_repr, &ty, repr);
                    self.emit(StmtKind::Assign(Place::Global(name), rv));
                    continue;
                }
                if let Some(init) = &d.init {
                    let (rv, _, _) = self.expr_as(init, &ty, repr)?;
                    self.emit(StmtKind::Assign(Place::Global(name.clone()), rv));
                    self.const_arrow_instances(sym, init)?;
                }
                // A prototype `Object.create` makes objects out of: its
                // properties are the slots of the class holding them, here
                // and for a local below.
                if let Some(class) = self.a.proto_objects.get(&d.node_id()).cloned() {
                    let value = self.into_temp(RValue::Use(Operand::Copy(Place::Global(name))), ty.clone(), repr);
                    self.store_proto_slots(&class, &value, &ty, None, d.span)?;
                }
                continue;
            }
            let ty = self.var_ty(sym);
            let repr = self.var_repr(sym);
            let (l, early) = if decl.kind == VariableDeclarationKind::Var
                && let Some(&existing) = self.vars.get(&sym)
            {
                self.early_cells.remove(&sym);
                (existing, true)
            } else {
                self.declared_local(sym, id.name.as_str())
            };
            let boxed = self.body.locals[l as usize].boxed;
            if !early {
                self.emit(StmtKind::StorageLive(l));
            }
            if boxed && !early {
                // The cell before the initialiser, not after.
                //
                // A closure written inside the initialiser captures this
                // local, and what it has to capture is the cell: making the
                // cell afterwards means the closure took the empty slot that
                // was there first and the assignment then replaced it, so the
                // two frames pointed at different things. `const server =
                // createServer(() => server.address())` is the shape that
                // reaches it, and reading the capture was a segmentation
                // fault rather than a wrong answer.
                //
                // The seed is a zero of the type, which nothing observes: a
                // read before the assignment is what JavaScript's temporal
                // dead zone refuses, and the closure that could make one only
                // runs later.
                self.emit(StmtKind::Assign(
                    Place::Local(l),
                    RValue::NewCell(zero_of(&ty, repr)),
                ));
            }
            let init_val = if let Some(site) = factory_site {
                let (rv, got_ty, got_repr) = self.lower_factory_site(&site)?;
                let (rv, t, r) = self.convert(rv, got_ty, got_repr, &ty, repr);
                Some(self.materialise(rv, t, r))
            } else {
                match &d.init {
                    Some(init) => {
                        let (rv, t, r) = self.expr_as(init, &ty, repr)?;
                        Some(self.materialise(rv, t, r))
                    }
                    None => None,
                }
            };
            if let Some(v) = init_val {
                let dest = if boxed { Place::Cell(l) } else { Place::Local(l) };
                self.emit(StmtKind::Assign(dest.clone(), RValue::Use(v)));
                if let Some(init) = &d.init {
                    self.const_arrow_instances(sym, init)?;
                }
                if let Some(class) = self.a.proto_objects.get(&d.node_id()).cloned() {
                    let value = self.into_temp(RValue::Use(Operand::Copy(dest)), ty.clone(), repr);
                    self.store_proto_slots(&class, &value, &ty, None, d.span)?;
                }
            } else if !boxed
                && (ty.nullish().is_some_and(|n| n.undef)
                    || matches!(ty, Ty::Any | Ty::Unknown)
                    || (self.graph.unit(self.file).program.source_type.is_javascript() && ty.is_ptr()))
            {
                // `let x;` holds `undefined`. A counted local is nulled where
                // the function starts only when the RC pass owns it; an unowned
                // or borrowed `any`/`unknown`/optional/JS-pointer local was
                // never written and became LLVM `undef` on paths that skip
                // assignment.
                self.emit(StmtKind::Assign(Place::Local(l), RValue::Use(zero_of(&ty, repr))));
            }
            if boxed {
                boxed_locals.push(l);
            }
            // What `scoped` opens a scope over. A `using` declares one name,
            // the grammar allowing no second declarator after it, so the last
            // one is the one.
            if decl.kind == VariableDeclarationKind::Using {
                self.last_using = Some((l, ty.clone()));
            }
        }
        Ok(boxed_locals)
    }

    /// Lower a specialized prototype-factory declaration (`const exitSucceed = makeExit({...})`):
    /// evaluates non-method `argObj` properties once, populates `@@factory_options` (when read),
    /// evaluates pre-`Proto` `const` initializers into hidden static globals, initializes `C$k`'s
    /// static `proto` slots, emits all lifted specialized bodies, and returns the static closure
    /// thunk for the site binding.
    fn lower_factory_site(
        &mut self,
        site: &crate::infer::FactorySite,
    ) -> R<(RValue, Ty, Repr)> {
        let save_file = self.file;
        let save_scope = self.scope;
        let graph = self.graph;

        // 1. Evaluate each non-method property of `argObj` once in source order under `site.scope`.
        self.file = site.site_file;
        self.scope = site.scope;
        let mut eval_props: HashMap<String, (Operand, Ty, Repr)> = HashMap::default();
        if let Some(local) = graph.unit(site.site_file).local_node_id(site.arg_obj)
            && let oxc_ast::AstKind::ObjectExpression(arg_obj) =
                graph.unit(site.site_file).semantic.nodes().kind(local)
        {
            for (prop_name, prop_idx) in &site.site_props {
                if let Some(ObjectPropertyKind::ObjectProperty(pr)) = arg_obj.properties.get(*prop_idx) {
                    let (rv, t, r) = self.expr(&pr.value)?;
                    let op = self.materialise(rv, t.clone(), r);
                    eval_props.insert(prop_name.clone(), (op, t, r));
                }
            }
        }

        // 2. Materialize `@@factory_options` if any pre-`Proto` const or template member reads `options`.
        let mut opt_local: Option<LocalId> = None;
        if let Some(opt_sid) = site.options_shape
            && let Some(shape) = self.a.shapes.get(opt_sid as usize).cloned()
        {
            let mut fields = Vec::with_capacity(shape.fields.len());
            for sf in &shape.fields {
                if let Some((op, t, r)) = eval_props.get(&sf.name) {
                    let (cv, ct, cr) =
                        self.convert(RValue::Use(op.clone()), t.clone(), *r, &sf.ty, sf.repr);
                    fields.push(self.materialise(cv, ct, cr));
                } else {
                    fields.push(zero_of(&sf.ty, sf.repr));
                }
            }
            let opt_ty = Ty::Shape(opt_sid);
            let opt_val = self.into_temp(
                RValue::Object {
                    shape: opt_sid,
                    fields,
                    present: crate::mir::Presence::all(),
                    spread: Vec::new(),
                    on_stack: false,
                },
                opt_ty,
                Repr::F64,
            );
            let g = crate::infer::Analysis::static_global(&site.class, "@@factory_options");
            self.emit(StmtKind::Assign(Place::Global(g), RValue::Use(opt_val.clone())));
            opt_local = opt_val.local();
        }

        // 3. Evaluate pre-`Proto` `const` bindings in declaration order and store into hidden statics.
        let mut pre_locals: Vec<(SymbolId, LocalId)> = Vec::new();
        if !site.pre_consts.is_empty() {
            self.file = site.factory_file;
            self.scope = site.scope;
            let mut saved_vars: Vec<(SymbolId, Option<LocalId>)> = Vec::new();
            if let Some(ol) = opt_local {
                saved_vars.push((site.options_sym, self.vars.insert(site.options_sym, ol)));
            }
            for pre in &site.pre_consts {
                if let Some(local) = graph
                    .unit(site.factory_file)
                    .local_node_id(pre.declarator)
                    && let oxc_ast::AstKind::VariableDeclarator(d) =
                        graph.unit(site.factory_file).semantic.nodes().kind(local)
                    && let Some(init) = &d.init
                {
                    let (rv, _, _) = self.expr_as(init, &pre.ty, Repr::F64)?;
                    let pre_val = self.into_temp(rv, pre.ty.clone(), Repr::F64);
                    let g = crate::infer::Analysis::static_global(&site.class, &pre.static_field);
                    self.emit(StmtKind::Assign(
                        Place::Global(g),
                        RValue::Use(pre_val.clone()),
                    ));
                    if let Some(pl) = pre_val.local() {
                        saved_vars.push((pre.sym, self.vars.insert(pre.sym, pl)));
                        pre_locals.push((pre.sym, pl));
                    }
                }
            }
            for (sym, prev) in saved_vars.into_iter().rev() {
                match prev {
                    Some(l) => {
                        self.vars.insert(sym, l);
                    }
                    None => {
                        self.vars.remove(&sym);
                    }
                }
            }
        }

        // 4. Initialize each static `proto` slot on `site.class`.
        for (slot_name, init_kind) in &site.proto_inits {
            let Some(slot_field) = self
                .a
                .classes
                .get(&site.class)
                .and_then(|ci| ci.proto.iter().find(|f| f.name == *slot_name))
                .cloned()
            else {
                continue;
            };
            let (rv, t, r) = match init_kind {
                crate::infer::FactoryProtoSlotInit::SiteProp(prop_name) => {
                    if let Some((op, t, r)) = eval_props.get(prop_name) {
                        (RValue::Use(op.clone()), t.clone(), *r)
                    } else {
                        (RValue::Use(Operand::Const(Const::Undef)), Ty::Undef, Repr::F64)
                    }
                }
                crate::infer::FactoryProtoSlotInit::TemplateProp { prop_idx, nullish_rhs } => {
                    self.file = site.proto_file;
                    self.scope = site.scope;
                    let mut saved_vars: Vec<(SymbolId, Option<LocalId>)> = Vec::new();
                    if let Some(ol) = opt_local {
                        saved_vars.push((site.options_sym, self.vars.insert(site.options_sym, ol)));
                        if site.proto_options_sym != site.options_sym {
                            saved_vars.push((
                                site.proto_options_sym,
                                self.vars.insert(site.proto_options_sym, ol),
                            ));
                        }
                    }
                    if site.proto_file == site.factory_file {
                        for &(psym, pl) in &pre_locals {
                            saved_vars.push((psym, self.vars.insert(psym, pl)));
                        }
                    }
                    let expr_res = if let Some(local) =
                        graph.unit(site.proto_file).local_node_id(site.proto_obj)
                        && let oxc_ast::AstKind::ObjectExpression(proto_obj) =
                            graph.unit(site.proto_file).semantic.nodes().kind(local)
                        && let Some(ObjectPropertyKind::ObjectProperty(pr)) =
                            proto_obj.properties.get(*prop_idx)
                    {
                        let expr = if *nullish_rhs {
                            if let Expression::LogicalExpression(l) =
                                crate::infer::cast_inner(&pr.value)
                            {
                                &l.right
                            } else {
                                &pr.value
                            }
                        } else {
                            &pr.value
                        };
                        self.expr_as(expr, &slot_field.ty, slot_field.repr)
                    } else {
                        Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Undef, Repr::F64))
                    };
                    for (sym, prev) in saved_vars.into_iter().rev() {
                        match prev {
                            Some(l) => {
                                self.vars.insert(sym, l);
                            }
                            None => {
                                self.vars.remove(&sym);
                            }
                        }
                    }
                    expr_res?
                }
                crate::infer::FactoryProtoSlotInit::Undef => {
                    (RValue::Use(Operand::Const(Const::Undef)), Ty::Undef, Repr::F64)
                }
            };
            let (cv, _, _) = self.convert(rv, t, r, &slot_field.ty, slot_field.repr);
            let g = crate::infer::Analysis::proto_global(&site.class, slot_name);
            self.emit(StmtKind::Assign(Place::Global(g), cv));
        }

        self.scope = save_scope;
        self.file = save_file;

        // 5. Emit all specialized methods/getters/ctor/wrapper/thunk into `self.extra`.
        self.build_factory_site_bodies(site)?;

        // 6. Answer the immortal static closure thunk for the site binding.
        let fn_ty = Ty::Fn(Arc::new(crate::ty::FnTy::with_rest(
            site.params.clone(),
            site.ret_ty.clone(),
            site.min_args,
            site.rest,
        )));
        let rv = self.static_closure(
            site.thunk_fn.clone(),
            crate::ty::FunctionKind::NonConstructor,
        );
        Ok((rv, fn_ty, Repr::F64))
    }

    /// A statement list, with each `using` in it opening a scope over what
    /// follows.
    ///
    /// `{ s; using a = A; t; using b = B; u }` is built as
    /// `{ s; using a = A; { t; using b = B; { u } } }`, one resource per scope.
    /// That is what makes the order fall out rather than being arranged: the
    /// inner scope disposes `b` and the outer one `a`, which is reverse
    /// declaration order, and an error from the inner disposal is already in
    /// flight when the outer one runs, which is what `SuppressedError` is made
    /// out of.
    ///
    /// It also settles which resources are live where a scope is left by
    /// throwing. One per scope means the answer is always "this one": a pad
    /// covering several would have to know how far the body got before the
    /// throw, and a resource whose declaration had not run yet is a local with
    /// nothing in it.
    /// Pre-declares function-scoped `var` bindings in a statement list so
    /// JavaScript's `var` hoisting (including minified `return x = ..., ...; var x;`)
    /// finds every `var` local before its declaration statement runs.
    fn hoist_var_locals(&mut self, stmts: &'a [Statement<'a>]) {
        fn walk_pat<'b>(pat: &'b BindingPattern<'b>, out: &mut Vec<&'b BindingIdentifier<'b>>) {
            match pat {
                BindingPattern::BindingIdentifier(id) => out.push(id),
                BindingPattern::ObjectPattern(o) => {
                    for p in &o.properties { walk_pat(&p.value, out); }
                    if let Some(r) = &o.rest { walk_pat(&r.argument, out); }
                }
                BindingPattern::ArrayPattern(a) => {
                    for el in a.elements.iter().flatten() { walk_pat(el, out); }
                    if let Some(r) = &a.rest { walk_pat(&r.argument, out); }
                }
                BindingPattern::AssignmentPattern(a) => walk_pat(&a.left, out),
            }
        }
        fn walk_vars<'b>(stmts: &'b [Statement<'b>], out: &mut Vec<&'b VariableDeclaration<'b>>) {
            for s in stmts {
                match s {
                    Statement::VariableDeclaration(d) if d.kind == VariableDeclarationKind::Var => out.push(d),
                    Statement::BlockStatement(b) => walk_vars(&b.body, out),
                    Statement::IfStatement(i) => {
                        walk_vars(std::slice::from_ref(&i.consequent), out);
                        if let Some(alt) = &i.alternate { walk_vars(std::slice::from_ref(alt), out); }
                    }
                    Statement::ForStatement(fs) => {
                        if let Some(oxc_ast::ast::ForStatementInit::VariableDeclaration(d)) = &fs.init
                            && d.kind == VariableDeclarationKind::Var
                        {
                            out.push(d);
                        }
                        walk_vars(std::slice::from_ref(&fs.body), out);
                    }
                    Statement::ForInStatement(fi) => {
                        if let oxc_ast::ast::ForStatementLeft::VariableDeclaration(d) = &fi.left
                            && d.kind == VariableDeclarationKind::Var
                        {
                            out.push(d);
                        }
                        walk_vars(std::slice::from_ref(&fi.body), out);
                    }
                    Statement::ForOfStatement(fo) => {
                        if let oxc_ast::ast::ForStatementLeft::VariableDeclaration(d) = &fo.left
                            && d.kind == VariableDeclarationKind::Var
                        {
                            out.push(d);
                        }
                        walk_vars(std::slice::from_ref(&fo.body), out);
                    }
                    Statement::WhileStatement(w) => walk_vars(std::slice::from_ref(&w.body), out),
                    Statement::DoWhileStatement(dw) => walk_vars(std::slice::from_ref(&dw.body), out),
                    Statement::TryStatement(t) => {
                        walk_vars(&t.block.body, out);
                        if let Some(h) = &t.handler { walk_vars(&h.body.body, out); }
                        if let Some(fin) = &t.finalizer { walk_vars(&fin.body, out); }
                    }
                    Statement::SwitchStatement(sw) => {
                        for c in &sw.cases { walk_vars(&c.consequent, out); }
                    }
                    Statement::LabeledStatement(l) => walk_vars(std::slice::from_ref(&l.body), out),
                    _ => {}
                }
            }
        }
        let mut decls = Vec::new();
        walk_vars(stmts, &mut decls);
        for decl in decls {
            for d in &decl.declarations {
                if self.a.js_enum_decls.contains(&d.node_id()) || self.module_binding(d) {
                    continue;
                }
                let mut idents = Vec::new();
                walk_pat(&d.id, &mut idents);
                for id in idents {
                    let Some(sym) = self.sym_of(id) else { continue };
                    if self.globals.contains_key(&sym) || self.vars.contains_key(&sym) {
                        continue;
                    }
                    let ty = self.var_ty(sym);
                    let repr = self.var_repr(sym);
                    let boxed = self.a.boxed.contains(&sym);
                    let l = self.body.new_local(ty.clone(), repr, Some(id.name.to_string()));
                    self.body.locals[l as usize].boxed = boxed;
                    self.body.locals[l as usize].cell = boxed;
                    self.emit(StmtKind::StorageLive(l));
                    if boxed {
                        self.emit(StmtKind::Assign(Place::Local(l), RValue::NewCell(zero_of(&ty, repr))));
                    } else {
                        self.emit(StmtKind::Assign(Place::Local(l), RValue::Use(zero_of(&ty, repr))));
                    }
                    self.vars.insert(sym, l);
                    self.early_cells.insert(sym, l);
                }
            }
        }
    }

    pub(in crate::build) fn scoped(&mut self, stmts: &'a [Statement<'a>]) -> R<()> {
        if self.graph.unit(self.file).program.source_type.is_javascript() {
            self.hoist_var_locals(stmts);
        }
        // Planned once for the list and made as it is walked. A list may be
        // built more than once, a `finally` on each way out of its `try`, and
        // each of those is its own walk making its own closures.
        let families = self.plan_families(stmts)?;
        self.scoped_from(stmts, 0, &families)
    }

    /// The list from `from` on, up to the first `using`, which opens a scope
    /// of its own over the rest.
    fn scoped_from(
        &mut self,
        stmts: &'a [Statement<'a>],
        from: usize,
        families: &[(usize, Vec<&'a Function<'a>>)],
    ) -> R<()> {
        let head = stmts[from..].iter().position(is_using).map(|at| at + from);
        for (at, st) in stmts.iter().enumerate().take(head.unwrap_or(stmts.len())).skip(from) {
            for (_, members) in families.iter().filter(|(made, _)| *made == at) {
                self.found_family(members)?;
            }
            self.stmt(st)?;
        }
        let Some(i) = head else {
            // One whose captures the list's last statement declares is bound
            // by nothing above it, and is made here so that it exists.
            for (_, members) in families.iter().filter(|(made, _)| *made >= stmts.len()) {
                self.found_family(members)?;
            }
            return Ok(());
        };
        for (_, members) in families.iter().filter(|(made, _)| *made == i) {
            self.found_family(members)?;
        }
        let Statement::VariableDeclaration(decl) = &stmts[i] else {
            return err(self.file, stmts[i].span(), "a `using` declaration was expected here");
        };
        self.var_decl(decl)?;
        let Some(resource) = self.last_using.take() else {
            // A declarator that bound nothing, which is a declaration the
            // checker has already reported on.
            return self.scoped_from(stmts, i + 1, families);
        };
        let (local, ty) = resource;

        let body_b = self.fresh();
        let pad_b = self.fresh();
        let end_b = self.fresh();
        // The pad takes the exception rather than passing it on, because what
        // leaves this scope need not be what arrived: a disposal that throws
        // replaces it, and one that throws while an exception is in flight
        // makes a third value out of the two.
        self.body.blocks[pad_b as usize].catches = true;
        self.terminate(Term::Goto(body_b));

        self.start(body_b);
        self.unwind.push(pad_b);
        let depth = self.cleanups.len();
        self.cleanups.push(Cleanup::Dispose { local, ty: ty.clone(), unwind_depth: self.unwind.len() - 1 });
        self.scoped_from(stmts, i + 1, families)?;
        self.cleanups.truncate(depth);
        self.unwind.pop();
        // The way out that ran no cleanups of its own.
        self.dispose_sequence(local, &ty, false)?;
        self.terminate(Term::Goto(end_b));

        self.start(pad_b);
        self.dispose_sequence(local, &ty, true)?;
        // Unreachable: seeded, the sequence always has an error to leave with.
        self.terminate(Term::Goto(end_b));

        self.start(end_b);
        Ok(())
    }

    /// One resource disposed, and what the scope leaves with afterwards.
    ///
    /// `seeded` says an exception is already in flight, which the pad takes
    /// over before anything else can raise. Then a disposal that throws does
    /// not replace it: the two become a `SuppressedError`, whose `error` is the
    /// later of them and whose `suppressed` is the earlier, which is what node
    /// answers and the order this reads them in.
    fn dispose_sequence(&mut self, local: LocalId, ty: &Ty, seeded: bool) -> R<()> {
        let saved = self.temp(Ty::Unknown, Repr::F64);
        if seeded {
            let e = self.rt_call("ts_current_exc_unknown", vec![], Ty::Unknown, Repr::F64);
            self.emit(StmtKind::Assign(Place::Local(saved), e));
        } else {
            self.emit(StmtKind::Assign(
                Place::Local(saved),
                RValue::Use(Operand::Const(Const::Undef)),
            ));
        }
        let pad = self.fresh();
        let clean = self.fresh();
        let raise = self.fresh();
        self.body.blocks[pad as usize].catches = true;
        self.unwind.push(pad);
        let called = self.dispose_call(local, ty)?;
        self.unwind.pop();
        self.terminate(Term::Goto(if seeded { raise } else { clean }));

        self.start(pad);
        if called {
            let now = self.rt_call("ts_current_exc_unknown", vec![], Ty::Unknown, Repr::F64);
            let now = self.into_temp(now, Ty::Unknown, Repr::F64);
            let combined = if seeded {
                self.suppressed_error(now, Operand::Copy(Place::Local(saved)))?
            } else {
                RValue::Use(now)
            };
            self.emit(StmtKind::Assign(Place::Local(saved), combined));
        }
        self.terminate(Term::Goto(raise));

        self.start(raise);
        let v = self.owned(
            RValue::Use(Operand::Copy(Place::Local(saved))),
            Ty::Unknown,
            Repr::F64,
        );
        let unwind = self.catch_target();
        self.terminate(Term::Throw { value: v, unwind });
        self.stop();

        self.start(clean);
        Ok(())
    }

    /// `r[Symbol.dispose]()`, where there is one to call.
    ///
    /// `using r = null` and `using r = undefined` dispose nothing, which the
    /// specification allows and is how a resource that was not acquired is
    /// written. So a value that may be absent is tested first and one that
    /// cannot be is called outright.
    fn dispose_call(&mut self, local: LocalId, ty: &Ty) -> R<bool> {
        let Ty::Class(cname) = ty.inner().clone() else {
            return Ok(false);
        };
        let Some(sig) =
            self.a.classes.get(&cname).and_then(|ci| ci.methods.get(crate::infer::DISPOSE)).cloned()
        else {
            return Ok(false);
        };
        let recv = Operand::Copy(Place::Local(local));
        let (here, join) = if ty.is_opt() {
            let absent = self.is_nullish(recv.clone(), ty);
            let here = self.fresh();
            let join = self.fresh();
            self.terminate(Term::If { cond: absent, then: join, else_: here });
            self.start(here);
            (here, Some(join))
        } else {
            (0, None)
        };
        let _ = here;
        let member = crate::infer::VSlot::Method(crate::infer::DISPOSE.to_string());
        let func = match self.virtual_slot(&cname, &member) {
            Some(slot) => Callee::Virtual { recv: recv.clone(), class: cname.clone(), slot },
            None => Callee::Static(
                self.exact_impl(&cname, &member).unwrap_or_else(|| sig.ll_name.clone()),
            ),
        };
        let rv = self.call_with(func, vec![recv], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(rv));
        if let Some(join) = join {
            self.terminate(Term::Goto(join));
            self.start(join);
        }
        Ok(true)
    }

    /// `for (let i = ...)` gives every iteration its own `i`, so a closure made
    /// in one turn keeps the value it saw rather than following the counter.
    ///
    /// The copy goes after the body and before the update, which is the order
    /// the specification uses. Copying at the top of the body instead would
    /// hand the closure a cell the update then walks on, and three closures
    /// over `i` would read 1, 2, 3 rather than 0, 1, 2.
    fn fresh_iteration_cells(&mut self, cells: &[LocalId]) {
        for &l in cells {
            let ty = self.body.ty_of(l).clone();
            let repr = self.body.repr_of(l);
            let cur = self.into_temp(RValue::Load(Place::Cell(l)), ty, repr);
            self.emit(StmtKind::Assign(Place::Local(l), RValue::NewCell(cur)));
        }
    }

    /// Bind every name in a pattern to the matching part of `src`.
    ///
    /// The source is read once and each name is a field or an index into it,
    /// so `const { x, y } = p` costs two loads rather than two evaluations of
    /// p. Nested patterns recurse, which is what makes `[{ a }, b]` work.
    /// `const { a, b } = x ?? {}`: each name read off `x` where it is there
    /// and `undefined` where it is not, with nothing built for the `{}`.
    fn bind_fallback(&mut self, op: &'a ObjectPattern<'a>, left: &'a Expression<'a>) -> R<()> {
        let (rv, t, r) = self.expr(left)?;
        let held = self.materialise(rv, t.clone(), r);
        let present = t.inner().clone();
        for prop in &op.properties {
            let Some(name) = crate::infer::prop_name(&prop.key) else {
                return err(self.file, op.span, "a computed key is not supported yet in the MIR builder");
            };
            let Some(want) = self.pattern_target_ty(&prop.value) else {
                return err(self.file, prop.span, "this binding has no type");
            };
            let want = want.opt();
            let out = self.temp(want.clone(), Repr::F64);
            let absent = self.is_nullish(held.clone(), &t);
            let none = self.fresh();
            let some = self.fresh();
            let done = self.fresh();
            self.terminate(Term::If { cond: absent, then: none, else_: some });
            self.start(none);
            let (urv, _, _) =
                self.convert(RValue::Use(Operand::Const(Const::Undef)), Ty::Undef, Repr::F64, &want, Repr::F64);
            self.emit(StmtKind::Assign(Place::Local(out), urv));
            self.terminate(Term::Goto(done));
            self.start(some);
            let (inner, _, ir) = self.convert(RValue::Use(held.clone()), t.clone(), r, &present, r);
            let inner = self.materialise(inner, present.clone(), ir);
            let (frv, fty, fr) = self.member_of(inner, &present, &name, prop.span)?;
            let (conv, _, _) = self.convert(frv, fty, fr, &want, Repr::F64);
            self.emit(StmtKind::Assign(Place::Local(out), conv));
            self.terminate(Term::Goto(done));
            self.start(done);
            self.bind_pattern(&prop.value, Operand::Copy(Place::Local(out)), &want, Repr::F64)?;
        }
        Ok(())
    }

    pub(in crate::build) fn bind_pattern(
        &mut self,
        pattern: &'a BindingPattern<'a>,
        src: Operand,
        src_ty: &Ty,
        src_repr: Repr,
    ) -> R<()> {
        if (*src_ty == Ty::Never && !matches!(pattern, BindingPattern::BindingIdentifier(_)))
            || (matches!(src_ty.inner(), Ty::Never | Ty::Void)
                && matches!(pattern, BindingPattern::ObjectPattern(_) | BindingPattern::ArrayPattern(_)))
        {
            return self.bind_pattern_dead(pattern);
        }
        match pattern {
            BindingPattern::BindingIdentifier(id) => {
                let Some(sym) = self.sym_of(id) else { return Ok(()) };
                if let Some((name, ty, repr)) = self.globals.get(&sym).cloned() {
                    let (conv, got, _) =
                        self.convert(RValue::Use(src), src_ty.clone(), src_repr, &ty, repr);
                    let conv = if got == Ty::Void && ty != Ty::Void {
                        RValue::Use(zero_of(&ty, repr))
                    } else {
                        conv
                    };
                    self.emit(StmtKind::Assign(Place::Global(name), conv));
                    return Ok(());
                }
                let ty = self.var_ty(sym);
                let repr = self.var_repr(sym);
                let (l, early) = self.declared_local(sym, id.name.as_str());
                let boxed = self.body.locals[l as usize].boxed;
                let (conv, got, _) =
                    self.convert(RValue::Use(src), src_ty.clone(), src_repr, &ty, repr);
                let conv = if got == Ty::Void && ty != Ty::Void {
                    RValue::Use(zero_of(&ty, repr))
                } else {
                    conv
                };
                if early {
                    let dest = if boxed { Place::Cell(l) } else { Place::Local(l) };
                    self.emit(StmtKind::Assign(dest, conv));
                    return Ok(());
                }
                let rv = if boxed {
                    let v = self.materialise(conv, ty.clone(), repr);
                    RValue::NewCell(v)
                } else {
                    conv
                };
                self.emit(StmtKind::Assign(Place::Local(l), rv));
                Ok(())
            }
            // A module's members taken out by name are imports, which the
            // checker bound as such: nothing is stored.
            BindingPattern::ObjectPattern(_) if matches!(src_ty.inner(), Ty::Module(_)) => Ok(()),
            BindingPattern::ObjectPattern(o) => {
                for prop in &o.properties {
                    let Some(name) = crate::infer::prop_name(&prop.key) else {
                        return err(self.file, o.span, "a computed key is not supported yet in the MIR builder");
                    };
                    let (rv, fty, fr) = match self.pattern_target_ty(&prop.value) {
                        // A union of objects, `IteratorResult` among them, whose
                        // members each hold the field: read through the tag at
                        // the type checking gave the name it is bound to.
                        Some(want) if matches!(src_ty.inner(), Ty::Sum(_) | Ty::Union(_)) => {
                            self.sum_member(src.clone(), src_ty, &name, &want, o.span)?
                        }
                        _ if matches!(src_ty.inner(), Ty::Any | Ty::Unknown) => {
                            self.described_member_read(
                                &src,
                                &Ty::Unknown,
                                &name,
                                prop.node_id(),
                                o.span,
                                crate::build::member::DescribedMiss::Runtime,
                            )?
                        }
                        _ if matches!(src_ty.inner(), Ty::Iface(si) if self.a.shapes[*si as usize].field(&name).is_none()) => {
                            let Ty::Iface(view) = *src_ty.inner() else { unreachable!() };
                            self.view_property_get(src.clone(), view, &name)
                        }
                        _ => self.member_of(src.clone(), src_ty, &name, o.span)?,
                    };
                    let v = self.materialise(rv, fty.clone(), fr);
                    self.bind_pattern(&prop.value, v, &fty, fr)?;
                }
                if let Some(rest) = &o.rest {
                    let BindingPattern::BindingIdentifier(id) = &rest.argument else {
                        return err(self.file, rest.span, "the rest of an object is bound to a name");
                    };
                    let Some(sym) = self.sym_of(id) else { return Ok(()) };
                    let left = self.var_ty(sym);
                    let named: Vec<String> = o.properties.iter().filter_map(|p| crate::infer::prop_name(&p.key)).collect();
                    let value = self.object_rest(rest.node_id(), &src, src_ty, &left, &named, rest.span)?;
                    self.bind_pattern(&rest.argument, value, &left, Repr::F64)?;
                }
                Ok(())
            }
            BindingPattern::ArrayPattern(a) => {
                if matches!(src_ty.inner(), Ty::Str | Ty::StrLit(_) | Ty::StrSet(_)) {
                    let arr_ty = Ty::Array(Arc::new(Ty::Str));
                    let chars = self.rt_call("ts_str_chars", vec![src], arr_ty.clone(), Repr::F64);
                    let chars = self.into_temp(chars, arr_ty.clone(), Repr::F64);
                    return self.bind_pattern(pattern, chars, &arr_ty, Repr::F64);
                }
                if *src_ty == Ty::Any {
                    let iterator = self.boxed_iterator(src)?;
                    return self.bind_iterator_pattern(a, iterator, &Ty::Any, SyncIterator::Iterator);
                }
                match src_ty.inner() {
                    Ty::Gen(elem, ..) => return self.bind_iterator_pattern(a, src, elem, SyncIterator::Generator),
                    Ty::Iter(elem) => return self.bind_iterator_pattern(a, src, elem, SyncIterator::Iterator),
                    _ => {}
                }
                for (i, el) in a.elements.iter().enumerate() {
                    let Some(el) = el else { continue };
                    let (rv, ety, er) = self.element_of(src.clone(), src_ty, i, a.span)?;
                    let v = self.materialise(rv, ety.clone(), er);
                    self.bind_pattern(el, v, &ety, er)?;
                }
                // The rest is what `slice` answers from where the named
                // elements stopped, which is one call rather than a loop.
                if let Some(rest) = &a.rest {
                    // A tuple's rest has a known length, so it is a fixed set
                    // of reads into a tuple of its own rather than a slice:
                    // each element keeps the type it had, which is the whole
                    // reason a tuple is not an array.
                    if let Ty::Tuple(items) = src_ty.inner().clone() {
                        let at = a.elements.len().min(items.len());
                        let parts = items.slice(at..items.len());
                        let Some(&shape) = self.a.tuple_shape.get(parts.as_slice()) else {
                            return err(self.file, rest.span, "unknown tuple layout for a rest binding");
                        };
                        let mut fields = Vec::new();
                        for (k, _) in parts.iter().enumerate() {
                            let (rv, ety, er) =
                                self.element_of(src.clone(), src_ty, at + k, a.span)?;
                            fields.push(self.materialise(rv, ety, er));
                        }
                        let length = self.tuple_length(&src, &items);
                        let length = self.bounded_tail_length(length, at, parts.len());
                        let tup_ty = Ty::Tuple(parts);
                        let rv = RValue::Tuple { shape, items: fields, length, on_stack: false };
                        let v = self.into_temp(rv, tup_ty.clone(), Repr::F64);
                        self.bind_pattern(&rest.argument, v, &tup_ty, Repr::F64)?;
                        return Ok(());
                    }
                    if let Ty::OpenTuple(o) = src_ty.peel_opt().clone()
                        && a.elements.len() >= o.head.len()
                        && let Ty::Array(joined) = o.array.inner().clone()
                        && *joined != o.rest
                    {
                        let rest_ty = o.rest.clone();
                        let rest_repr = self.elem_r(&rest_ty);
                        let arr_ty = Ty::Array(Arc::new(rest_ty.clone()));
                        let out = self.into_temp(
                            RValue::Array { elem: rest_ty.clone(), elem_repr: rest_repr, items: Vec::new(), on_stack: false },
                            arr_ty.clone(),
                            Repr::F64,
                        );
                        let len = self.into_temp(RValue::Len(src.clone()), Ty::Num, Repr::Int);
                        let i = self.temp(Ty::Num, Repr::Int);
                        self.emit(StmtKind::Assign(Place::Local(i), RValue::Use(Operand::Const(Const::Int(a.elements.len() as i64)))));
                        let (head, body_b, done) = (self.fresh(), self.fresh(), self.fresh());
                        self.terminate(Term::Goto(head));
                        self.start(head);
                        let cond = self.into_temp(RValue::Binary(BinOp::Lt, Operand::Copy(Place::Local(i)), len), Ty::Bool, Repr::Int);
                        self.terminate(Term::If { cond, then: body_b, else_: done });
                        self.start(body_b);
                        let Some(base) = src.local() else {
                            return err(self.file, rest.span, "destructuring open tuple rest needs a local");
                        };
                        let load = RValue::Load(Place::Index { base, index: Box::new(Operand::Copy(Place::Local(i))) });
                        let (cv, ct, cr) = self.convert(load, (*joined).clone(), self.elem_r(&joined), &rest_ty, rest_repr);
                        let item = self.materialise(cv, ct, cr);
                        self.push_array(&out, item, &rest_ty, rest_repr);
                        self.emit(StmtKind::Assign(
                            Place::Local(i),
                            RValue::Binary(BinOp::Add, Operand::Copy(Place::Local(i)), Operand::Const(Const::Int(1))),
                        ));
                        self.terminate(Term::Goto(head));
                        self.start(done);
                        self.bind_pattern(&rest.argument, out, &arr_ty, Repr::F64)?;
                        return Ok(());
                    }
                    let Ty::Array(elem) = src_ty.inner().clone() else {
                        return err(self.file, rest.span, format!("a rest element of `{src_ty}` is not supported"));
                    };
                    let from = Operand::Const(Const::F64((a.elements.len() as f64).to_bits()));
                    let arr_ty = Ty::Array(elem);
                    let rv = self.rt_call(
                        "ts_array_slice",
                        vec![src, from, Operand::Const(Const::F64(0f64.to_bits())), Operand::Const(Const::Bool(false))],
                        arr_ty.clone(),
                        Repr::F64,
                    );
                    let v = self.into_temp(rv, arr_ty.clone(), Repr::F64);
                    self.bind_pattern(&rest.argument, v, &arr_ty, Repr::F64)?;
                }
                Ok(())
            }
            BindingPattern::AssignmentPattern(p) => {
                let (v, ty, repr) = self.defaulted(src, src_ty, src_repr, &p.right)?;
                self.bind_pattern(&p.left, v, &ty, repr)
            }
        }
    }

    /// Initialise every name bound by `pattern` to its type's zero value when
    /// the destructured source has no runtime payload (`never` or `void`).
    fn bind_pattern_dead(&mut self, pattern: &'a BindingPattern<'a>) -> R<()> {
        match pattern {
            BindingPattern::BindingIdentifier(id) => {
                let Some(sym) = self.sym_of(id) else { return Ok(()) };
                if let Some((name, ty, repr)) = self.globals.get(&sym).cloned() {
                    self.emit(StmtKind::Assign(Place::Global(name), RValue::Use(zero_of(&ty, repr))));
                    return Ok(());
                }
                let ty = self.var_ty(sym);
                let repr = self.var_repr(sym);
                let (l, early) = self.declared_local(sym, id.name.as_str());
                let boxed = self.body.locals[l as usize].boxed;
                let zero = zero_of(&ty, repr);
                if early {
                    let dest = if boxed { Place::Cell(l) } else { Place::Local(l) };
                    self.emit(StmtKind::Assign(dest, RValue::Use(zero)));
                    return Ok(());
                }
                let rv = if boxed { RValue::NewCell(zero) } else { RValue::Use(zero) };
                self.emit(StmtKind::Assign(Place::Local(l), rv));
                Ok(())
            }
            BindingPattern::ObjectPattern(o) => {
                for prop in &o.properties {
                    self.bind_pattern_dead(&prop.value)?;
                }
                if let Some(rest) = &o.rest {
                    self.bind_pattern_dead(&rest.argument)?;
                }
                Ok(())
            }
            BindingPattern::ArrayPattern(a) => {
                for el in a.elements.iter().flatten() {
                    self.bind_pattern_dead(el)?;
                }
                if let Some(rest) = &a.rest {
                    self.bind_pattern_dead(&rest.argument)?;
                }
                Ok(())
            }
            BindingPattern::AssignmentPattern(p) => self.bind_pattern_dead(&p.left),
        }
    }

    /// The type checking gave the name a pattern binds, where it binds one.
    fn pattern_target_ty(&self, pattern: &BindingPattern<'a>) -> Option<Ty> {
        match pattern {
            BindingPattern::BindingIdentifier(id) => self.sym_of(id).map(|s| self.var_ty(s)),
            BindingPattern::AssignmentPattern(a) => self.pattern_target_ty(&a.left),
            _ => None,
        }
    }

    /// One field of a union every member of which holds it, read through the
    /// tag and converted to `want`.
    pub(in crate::build) fn sum_member(&mut self, src: Operand, src_ty: &Ty, name: &str, want: &Ty, span: Span) -> R<(RValue, Ty, Repr)> {
        let want = want.clone();
        let target = want.clone();
        self.dispatch_members(src, src_ty.inner(), want, Repr::F64, span, move |b, value, member| {
            if !b.described_holds(&member, name)
                && !matches!(member, Ty::Iface(_) | Ty::Dict(_) | Ty::Any | Ty::Unknown | Ty::Described)
                && (target.is_opt() || matches!(target.inner(), Ty::Unknown | Ty::Any | Ty::Undef))
            {
                return Ok(b.convert(
                    RValue::Use(Operand::Const(Const::Undef)),
                    Ty::Undef,
                    Repr::F64,
                    &target,
                    Repr::F64,
                ));
            }
            let held = b.into_temp(RValue::Use(value), member.clone(), Repr::F64);
            let (rv, t, r) = b.member_of(held, &member, name, span)?;
            Ok(b.convert(rv, t, r, &target, Repr::F64))
        })
    }

    /// One named field of a value, for a destructuring binding.
    pub(in crate::build) fn pattern_member(&mut self, src: Operand, src_ty: &Ty, name: &str, span: Span) -> R<(RValue, Ty, Repr)> {
        self.member_of(src, src_ty, name, span)
    }

    fn member_of(
        &mut self,
        src: Operand,
        src_ty: &Ty,
        name: &str,
        span: Span,
    ) -> R<(RValue, Ty, Repr)> {
        let Some(base) = src.local() else {
            return err(self.file, span, "this destructuring source is not supported yet in the MIR builder");
        };
        match src_ty.inner() {
            Ty::Shape(idx) => {
                let Some(shape) = self.a.shapes.get(*idx as usize).cloned() else {
                    return err(self.file, span, "unknown object layout");
                };
                let Some(at) = shape.fields.iter().position(|f| f.name == name) else {
                    if self.graph.unit(self.file).program.source_type.is_javascript() {
                        return Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Undef, Repr::F64));
                    }
                    return err(self.file, span, format!("this object has no field `{name}`"));
                };
                let f = shape.fields[at].clone();
                Ok((
                    RValue::Load(Place::Field {
                        base,
                        index: at as u32,
                        owner: FieldOwner::Shape(*idx),
                    }),
                    f.ty,
                    f.repr,
                ))
            }
            Ty::Class(cname) => {
                let Some(info) = self.a.classes.get(cname).cloned() else {
                    return err(self.file, span, format!("unknown class `{cname}`"));
                };
                if let Some(g) = info.getters.get(name).cloned() {
                    let member = crate::infer::VSlot::Get(name.to_string());
                    let rv = match self.virtual_slot(cname, &member) {
                        Some(slot) => self.call_with(
                            Callee::Virtual { recv: src.clone(), class: cname.clone(), slot },
                            vec![src],
                            g.ret.clone(),
                            g.ret_repr,
                        ),
                        None => {
                            let sym = self.exact_impl(cname, &member).unwrap_or_else(|| g.ll_name.clone());
                            self.user_call(sym, vec![src], g.ret.clone(), g.ret_repr)
                        }
                    };
                    return Ok((rv, g.ret, g.ret_repr));
                }
                let Some(at) = info.fields.iter().position(|f| f.name == name) else {
                    if self.graph.unit(self.file).program.source_type.is_javascript() {
                        return Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Undef, Repr::F64));
                    }
                    return err(self.file, span, format!("`{cname}` has no field `{name}`"));
                };
                let f = info.fields[at].clone();
                Ok((
                    RValue::Load(Place::Field {
                        base,
                        index: at as u32,
                        owner: FieldOwner::Class(cname.clone()),
                    }),
                    f.ty,
                    f.repr,
                ))
            }
            // A record's entry, which is the read `r[name]` is: the value or
            // `undefined`, the name being a key and not a slot.
            Ty::Dict(value) => {
                let value = (**value).clone();
                let held = value.clone().opt();
                let key = Operand::Const(Const::Str(self.intern(name)));
                Ok((self.dict_get(src, key, &value, held.clone(), Repr::F64), held, Repr::F64))
            }
            Ty::Iface(view) => {
                let Some(field) = self.a.shapes.get(*view as usize).and_then(|s| s.field(name)).map(|(_, f)| f.clone()) else {
                    if self.graph.unit(self.file).program.source_type.is_javascript() {
                        return Ok(self.view_property_get(src, *view, name));
                    }
                    return err(self.file, span, format!("this object has no field `{name}`"));
                };
                let inner = src_ty.inner().clone();
                self.member_value(src, &inner, name, &field.ty)
            }
            Ty::Unknown | Ty::Any => {
                let getter = self.property_getter(&Ty::Unknown)?;
                let key = Operand::Const(Const::Str(self.intern(name)));
                let rv = self.user_call(
                    getter,
                    vec![src, key, Operand::Const(Const::Int(1))],
                    Ty::Unknown,
                    Repr::F64,
                );
                Ok((rv, Ty::Unknown, Repr::F64))
            }
            // A builtin's property, read the way `o.name` reads it:
            // `const { port1, port2 } = new MessageChannel()`.
            other if crate::api::property_on(other, name).is_some() => {
                let m = crate::api::property_on(other, name).expect("checked");
                let out = (m.ret)(other);
                let base_ty = other.clone();
                self.builtin_property_value(src, base_ty, m, &out, Repr::F64, span)
            }
            other => err(self.file, 
                span,
                format!("destructuring {other} is not supported yet in the MIR builder"),
            ),
        }
    }

    fn bind_iterator_pattern(
        &mut self, pattern: &'a ArrayPattern<'a>, subject: Operand, elem: &Ty, kind: SyncIterator,
    ) -> R<()> {
        let done = self.temp(Ty::Bool, Repr::Int);
        self.emit(StmtKind::Assign(Place::Local(done), RValue::Use(Operand::Const(Const::Bool(false)))));
        let close_pad = self.fresh();
        self.body.blocks[close_pad as usize].catches = true;
        for binding in &pattern.elements {
            let ty = elem.clone().opt();
            let value = self.temp(ty.clone(), Repr::F64);
            self.emit(StmtKind::Assign(Place::Local(value), RValue::Use(Operand::Const(Const::Undef))));
            let step = self.fresh();
            let yielded = self.fresh();
            let exhausted = self.fresh();
            let join = self.fresh();
            self.terminate(Term::If { cond: Operand::Copy(Place::Local(done)), then: join, else_: step });
            self.start(step);
            let raw = self.sync_iteration_step(subject.clone(), elem, kind, yielded, exhausted)?;
            let (rv, _, _) = self.convert(RValue::Use(raw), elem.clone(), Repr::F64, &ty, Repr::F64);
            self.emit(StmtKind::Assign(Place::Local(value), rv));
            self.terminate(Term::Goto(join));
            self.start(exhausted);
            self.emit(StmtKind::Assign(Place::Local(done), RValue::Use(Operand::Const(Const::Bool(true)))));
            self.terminate(Term::Goto(join));
            self.start(join);
            if let Some(binding) = binding {
                self.unwind.push(close_pad);
                self.bind_pattern(binding, Operand::Copy(Place::Local(value)), &ty, Repr::F64)?;
                self.unwind.pop();
            }
        }
        if let Some(rest) = &pattern.rest {
            let ty = Ty::Array(Arc::new(elem.clone()));
            let repr = self.elem_r(elem);
            let out = self.into_temp(RValue::Array { elem: elem.clone(), elem_repr: repr, items: vec![], on_stack: false }, ty.clone(), Repr::F64);
            let head = self.fresh();
            let yielded = self.fresh();
            let end = self.fresh();
            self.terminate(Term::If { cond: Operand::Copy(Place::Local(done)), then: end, else_: head });
            self.start(head);
            let raw = self.sync_iteration_step(subject.clone(), elem, kind, yielded, end)?;
            let (rv, _, _) = self.convert(RValue::Use(raw), elem.clone(), Repr::F64, elem, repr);
            let value = self.materialise(rv, elem.clone(), repr);
            self.push_array(&out, value, elem, repr);
            self.terminate(Term::Goto(head));
            self.start(end);
            self.bind_pattern(&rest.argument, out, &ty, Repr::F64)?;
        } else {
            let call = self.rt_call(kind.close(), vec![subject.clone()], Ty::Void, Repr::Int);
            self.emit(StmtKind::Eval(call));
        }
        let end = self.fresh();
        self.terminate(Term::Goto(end));
        self.start(close_pad);
        self.close_iterator_on_throw(subject, kind.close())?;
        self.start(end);
        Ok(())
    }

    /// One positional element, for an array or tuple destructuring binding.
    pub(in crate::build) fn element_of(
        &mut self,
        src: Operand,
        src_ty: &Ty,
        at: usize,
        span: Span,
    ) -> R<(RValue, Ty, Repr)> {
        let Some(base) = src.local() else {
            return err(self.file, span, "this destructuring source is not supported yet in the MIR builder");
        };
        // A match result is an array of its groups, each a string or missing.
        let src_ty = &match src_ty.inner() {
            Ty::MatchResult => Ty::Array(Arc::new(Ty::Str.opt())),
            Ty::TemplateStrings => Ty::Array(Arc::new(Ty::Str)),
            other => other.clone(),
        };
        // A union of tuples and arrays reads the position off whichever
        // member it holds, at the joined type checking recorded.
        if matches!(src_ty, Ty::Sum(_) | Ty::Union(_))
            && let Some(want) = self.a.sequence_elements.get(&(src_ty.clone(), at)).cloned()
        {
            let target = want.clone();
            return self.dispatch_members(src, src_ty, want, Repr::F64, span, move |b, value, member| {
                let held = b.into_temp(RValue::Use(value), member.clone(), Repr::F64);
                let (rv, t, r) = b.element_of(held, &member, at, span)?;
                Ok(b.convert(rv, t, r, &target, Repr::F64))
            });
        }
        match src_ty {
            // A tuple has a fixed layout, so each position is a field. One
            // past its end is `undefined`, which is what the pattern was
            // typed as binding there and what its default replaces.
            Ty::Tuple(items) => {
                let Some(ety) = items.get(at).cloned() else {
                    return Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Undef, Repr::F64));
                };
                let Some(&shape) = self.a.tuple_shape.get(items.as_slice()) else {
                    return err(self.file, span, "unknown tuple layout");
                };
                Ok((
                    RValue::Load(Place::Field {
                        base,
                        index: at as u32,
                        owner: FieldOwner::Tuple(shape),
                    }),
                    ety,
                    Repr::F64,
                ))
            }
            Ty::Array(elem) => {
                // Reading past the end gives undefined, as an ordinary index
                // read does.
                let e = (**elem).clone();
                let elem_ty = if e.is_num() { Ty::Num } else { e };
                let want = elem_ty.clone().opt();
                let out = self.temp(want.clone(), Repr::F64);
                let len = self.into_temp(RValue::Len(src), Ty::Num, Repr::Int);
                let in_range = self.into_temp(
                    RValue::Binary(BinOp::Lt, Operand::Const(Const::Int(at as i64)), len),
                    Ty::Bool,
                    Repr::Int,
                );
                let have = self.fresh();
                let miss = self.fresh();
                let join = self.fresh();
                self.terminate(Term::If { cond: in_range, then: have, else_: miss });
                self.start(have);
                let load = RValue::Load(Place::Index {
                    base,
                    index: Box::new(Operand::Const(Const::Int(at as i64))),
                });
                let er = self.elem_r(&elem_ty);
                let (conv, _, _) = self.convert(load, elem_ty, er, &want, Repr::F64);
                self.emit(StmtKind::Assign(Place::Local(out), conv));
                self.terminate(Term::Goto(join));
                self.start(miss);
                self.emit(StmtKind::Assign(
                    Place::Local(out),
                    RValue::Use(Operand::Const(Const::Undef)),
                ));
                self.terminate(Term::Goto(join));
                self.start(join);
                Ok((RValue::Use(Operand::Copy(Place::Local(out))), want, Repr::F64))
            }
            Ty::TypedArray(prim) => {
                let ety = prim.elem_ty();
                let want = ety.opt();
                let out = self.temp(want.clone(), Repr::F64);
                let len = self.into_temp(RValue::Len(src), Ty::Num, Repr::Int);
                let in_range = self.into_temp(
                    RValue::Binary(BinOp::Lt, Operand::Const(Const::Int(at as i64)), len),
                    Ty::Bool,
                    Repr::Int,
                );
                let have = self.fresh();
                let miss = self.fresh();
                let join = self.fresh();
                self.terminate(Term::If { cond: in_range, then: have, else_: miss });
                self.start(have);
                let load = RValue::Load(Place::Index {
                    base,
                    index: Box::new(Operand::Const(Const::Int(at as i64))),
                });
                let (load, elem_ty, er) = self.elem_after_load(*prim, load);
                let (conv, _, _) = self.convert(load, elem_ty, er, &want, Repr::F64);
                self.emit(StmtKind::Assign(Place::Local(out), conv));
                self.terminate(Term::Goto(join));
                self.start(miss);
                self.emit(StmtKind::Assign(
                    Place::Local(out),
                    RValue::Use(Operand::Const(Const::Undef)),
                ));
                self.terminate(Term::Goto(join));
                self.start(join);
                Ok((RValue::Use(Operand::Copy(Place::Local(out))), want, Repr::F64))
            }
            Ty::Unknown | Ty::Any => {
                let getter = self.property_getter(&Ty::Unknown)?;
                let key = Operand::Const(Const::Str(self.intern(&at.to_string())));
                let rv = self.user_call(
                    getter,
                    vec![src, key, Operand::Const(Const::Int(1))],
                    Ty::Unknown,
                    Repr::F64,
                );
                Ok((rv, Ty::Unknown, Repr::F64))
            }
            other => err(self.file, 
                span,
                format!("destructuring {other} is not supported yet in the MIR builder"),
            ),
        }
    }

    /// Every loop and branch tests its condition for truth rather than
    /// branching on the word.
    ///
    /// A condition is any value JavaScript can ask about, so `if (s)` on a
    /// `string | undefined` reaches here with a pointer. Handing that to the
    /// terminator emitted `br i1` on a pointer, which the module refused to
    /// assemble; `truthy` is the same test the ternary and `&&` already used.
    fn if_stmt(&mut self, s: &'a IfStatement<'a>) -> R<()> {
        // The arm a runtime check cannot reach is not built, because the
        // loader never read what it imports and the checker never typed it.
        // All three ask `Graph::fold_bool`, so a branch cannot be alive for
        // one of them and dead for another.
        if let Some(live) = self.graph.fold_bool(self.file, &s.test) {
            if live {
                return self.stmt(&s.consequent);
            }
            return match &s.alternate {
                Some(a) => self.stmt(a),
                None => Ok(()),
            };
        }
        let (rv, ty, repr) = self.expr(&s.test)?;
        let v = self.materialise(rv, ty.clone(), repr);
        if let Some(&live) = self.a.folded_tests.get(&(self.scope, s.test.node_id())) {
            return if live {
                self.stmt(&s.consequent)
            } else {
                match &s.alternate {
                    Some(a) => self.stmt(a),
                    None => Ok(()),
                }
            };
        }
        let cond = self.truthy(v, &ty);
        let then_b = self.fresh();
        let else_b = self.fresh();
        let join = self.fresh();
        self.terminate(Term::If { cond, then: then_b, else_: else_b });

        self.start(then_b);
        self.stmt(&s.consequent)?;
        self.terminate(Term::Goto(join));

        self.start(else_b);
        if let Some(alt) = &s.alternate {
            self.stmt(alt)?;
        }
        self.terminate(Term::Goto(join));

        self.start(join);
        Ok(())
    }

    fn while_stmt(&mut self, s: &'a WhileStatement<'a>) -> R<()> {
        let head = self.fresh();
        let body_b = self.fresh();
        let exit = self.fresh();
        self.terminate(Term::Goto(head));

        self.start(head);
        let (rv, ty, repr) = self.expr(&s.test)?;
        let v = self.materialise(rv, ty.clone(), repr);
        let cond = self.truthy(v, &ty);
        self.terminate(Term::If { cond, then: body_b, else_: exit });

        self.push_loop(head, exit);
        self.start(body_b);
        self.stmt(&s.body)?;
        self.terminate(Term::Goto(head));
        self.pop_loop();

        self.start(exit);
        Ok(())
    }

    fn do_while(&mut self, s: &'a DoWhileStatement<'a>) -> R<()> {
        let body_b = self.fresh();
        let test_b = self.fresh();
        let exit = self.fresh();
        self.terminate(Term::Goto(body_b));

        self.push_loop(test_b, exit);
        self.start(body_b);
        self.stmt(&s.body)?;
        self.terminate(Term::Goto(test_b));
        self.pop_loop();

        self.start(test_b);
        let (rv, ty, repr) = self.expr(&s.test)?;
        let v = self.materialise(rv, ty.clone(), repr);
        let cond = self.truthy(v, &ty);
        self.terminate(Term::If { cond, then: body_b, else_: exit });

        self.start(exit);
        Ok(())
    }

    /// A `for` loop whose stores can be freed from growing their arrays is
    /// emitted twice, once behind a length test and once as it always was.
    ///
    /// `a[i] = v` calls `ts_array_ensure` on every turn. The call is opaque and
    /// it moves the payload, so LLVM reloads the length and the data pointer
    /// after it and can hoist neither out of the loop. Where the index is the
    /// loop's own variable, the store cannot grow an array that is already as
    /// long as the loop's bound, and that is a question one test outside the
    /// loop answers.
    ///
    /// Splitting rather than growing up front is what keeps this exact. Growing
    /// `b` in the preheader would leave it longer than JavaScript would on any
    /// path that breaks, throws, or never runs; the test does not touch it, and
    /// the slow copy is the program as it was.
    fn for_stmt(&mut self, s: &'a ForStatement<'a>) -> R<()> {
        if let Some(g) = self.a.slice_guards.get(&s.node_id()).cloned() {
            return self.for_slice(s, &g);
        }
        let guard = self.a.loop_guards.get(&s.node_id()).cloned();
        let Some(guard) = guard else { return self.for_loop(s, &[], true) };
        let Some(cond) = self.long_enough(&guard)? else { return self.for_loop(s, &[], true) };

        let fast = self.fresh();
        let slow = self.fresh();
        let join = self.fresh();
        self.terminate(Term::If { cond, then: fast, else_: slow });

        self.start(fast);
        self.for_loop(s, &guard.guarded, true)?;
        self.terminate(Term::Goto(join));

        self.start(slow);
        self.for_loop(s, &[], true)?;
        self.terminate(Term::Goto(join));

        self.start(join);
        Ok(())
    }

    /// A `for` loop over a computed range, emitted twice: once behind a test
    /// that the range is inside every array it reads, and once as it was.
    ///
    /// `for (let i = from; i < to; i++) a[i]` is in range exactly when
    /// `from >= 0 && to <= a.length`, which is one test rather than one per
    /// element. What the fast copy gets is the accesses named, so the *type*
    /// of `a[i]` stays what the checker decided once and only the check goes.
    fn for_slice(&mut self, s: &'a ForStatement<'a>, g: &crate::infer::SliceGuard) -> R<()> {
        if g.after_init {
            self.for_init(s)?;
        }
        let with_init = !g.after_init;
        let Some(cond) = self.range_inside(g)? else { return self.for_loop(s, &[], with_init) };

        let fast = self.fresh();
        let slow = self.fresh();
        let join = self.fresh();
        self.terminate(Term::If { cond, then: fast, else_: slow });

        self.start(fast);
        let saved = std::mem::replace(&mut self.no_check, g.accesses.iter().copied().collect());
        let r = self.for_loop(s, &[], with_init);
        self.no_check = saved;
        r?;
        self.terminate(Term::Goto(join));

        self.start(slow);
        self.for_loop(s, &[], with_init)?;
        self.terminate(Term::Goto(join));

        self.start(join);
        Ok(())
    }

    /// `from >= 0 && to <= a.length` for every array the loop reads, or `None`
    /// where one of the three is not a local this frame can name.
    ///
    /// Each comparison is made in the *value's own* representation, and both
    /// ways of not doing that are wrong. Converting a double to an integer
    /// first makes a `NaN` bound poison, and `NaN >= 0` is what has to answer
    /// false so the slow copy runs; converting an integer to a double rounds
    /// above 2^53, and a bound that rounded down onto the length would pass a
    /// test it fails.
    fn range_inside(&mut self, g: &crate::infer::SliceGuard) -> R<Option<Operand>> {
        let (Some((from, fr)), Some((to, tr))) =
            (self.num_by_symbol(g.from), self.num_by_symbol(g.to))
        else {
            return Ok(None);
        };
        let zero = match fr {
            Repr::Int => Operand::Const(Const::Int(0)),
            Repr::F64 => Operand::Const(Const::F64(0f64.to_bits())),
        };
        let mut cond =
            self.into_temp(RValue::Binary(BinOp::Ge, from.clone(), zero), Ty::Bool, Repr::Int);
        // And that the range starts on a whole number, which is what makes
        // every index inside it one: the step is `i++`, so an integral start
        // is an integral counter for the whole loop. `a[1.5]` is not an
        // element, and the fast copy is the one that does not test each one.
        //
        // Only a `Repr::F64` bound can be fractional, so a loop whose ends are
        // integers pays nothing, and this is outside the loop either way.
        if fr == Repr::F64 {
            let whole = self.integral(from, fr);
            cond = self.into_temp(RValue::Binary(BinOp::BitAnd, cond, whole), Ty::Bool, Repr::Int);
        }
        for a in &g.arrays {
            let held = match self.globals.get(a) {
                Some((_, ty, _)) => Some(ty.clone()),
                None => self.vars.get(a).map(|l| self.body.locals[*l as usize].ty.clone()),
            };
            if !matches!(held.as_ref().map(Ty::inner), Some(Ty::Array(_) | Ty::TypedArray(_))) {
                return Ok(None);
            }
            let Some(arr) = self.array_by_symbol(*a) else { return Ok(None) };
            let len = self.into_temp(RValue::Len(arr), Ty::Num, Repr::Int);
            let len = self.coerce(len, Ty::Num, Repr::Int, tr);
            let ok =
                self.into_temp(RValue::Binary(BinOp::Le, to.clone(), len), Ty::Bool, Repr::Int);
            cond = self.into_temp(RValue::Binary(BinOp::BitAnd, cond, ok), Ty::Bool, Repr::Int);
        }
        Ok(Some(cond))
    }

    /// A number-valued variable named by its symbol, and how it is held. The
    /// guard is not written in the program, so there is no expression to lower.
    fn num_by_symbol(&mut self, sym: SymbolId) -> Option<(Operand, Repr)> {
        if let Some((name, ty, repr)) = self.globals.get(&sym).cloned() {
            let v = self.into_temp(RValue::Load(Place::Global(name)), ty, repr);
            return Some((v, repr));
        }
        let l = *self.vars.get(&sym)?;
        let d = &self.body.locals[l as usize];
        if d.boxed {
            return None;
        }
        Some((Operand::Copy(Place::Local(l)), d.repr))
    }

    /// `every guarded array is at least as long as the loop's bound`, or
    /// `None` where one of them is not a local this frame can name.
    fn long_enough(&mut self, guard: &crate::infer::LoopGuard) -> R<Option<Operand>> {
        let Some(bound) = self.array_by_symbol(guard.bound) else { return Ok(None) };
        let bound_len = self.into_temp(RValue::Len(bound), Ty::Num, Repr::Int);
        let mut cond: Option<Operand> = None;
        for g in &guard.guarded {
            let Some(arr) = self.array_by_symbol(*g) else { return Ok(None) };
            let len = self.into_temp(RValue::Len(arr), Ty::Num, Repr::Int);
            let ok = self.into_temp(
                RValue::Binary(BinOp::Ge, len, bound_len.clone()),
                Ty::Bool,
                Repr::Int,
            );
            cond = Some(match cond {
                None => ok,
                Some(prev) => {
                    self.into_temp(RValue::Binary(BinOp::BitAnd, prev, ok), Ty::Bool, Repr::Int)
                }
            });
        }
        Ok(cond)
    }

    /// The value of an array-typed variable, named by its symbol rather than
    /// by an expression, because the loop guard is not written in the program.
    fn array_by_symbol(&mut self, sym: SymbolId) -> Option<Operand> {
        if let Some((name, ty, repr)) = self.globals.get(&sym).cloned() {
            return Some(self.into_temp(RValue::Load(Place::Global(name)), ty, repr));
        }
        let l = *self.vars.get(&sym)?;
        if self.body.locals[l as usize].boxed {
            return None;
        }
        Some(Operand::Copy(Place::Local(l)))
    }

    fn for_loop(&mut self, s: &'a ForStatement<'a>, no_grow: &[SymbolId], with_init: bool) -> R<()> {
        let saved = std::mem::replace(&mut self.no_grow, no_grow.iter().copied().collect());
        let r = self.for_loop_inner(s, with_init);
        self.no_grow = saved;
        r
    }

    /// The initialiser, where it is an expression run once before the loop
    /// rather than a binding each turn gets a copy of.
    fn for_init(&mut self, s: &'a ForStatement<'a>) -> R<()> {
        if let Some(init) = &s.init
            && let Some(ex) = init.as_expression()
        {
            let (rv, _, _) = self.expr(ex)?;
            self.emit(StmtKind::Eval(rv));
        }
        Ok(())
    }

    fn for_loop_inner(&mut self, s: &'a ForStatement<'a>, with_init: bool) -> R<()> {
        let mut per_iter: Vec<LocalId> = Vec::new();
        match &s.init {
            Some(ForStatementInit::VariableDeclaration(d)) => {
                let boxed = self.var_decl_boxed(d)?;
                // Only `let` and `const` are re-bound each turn; `var` has one
                // binding for the whole function.
                if d.kind != VariableDeclarationKind::Var {
                    per_iter = boxed;
                }
            }
            Some(_) if with_init => self.for_init(s)?,
            _ => {}
        }
        // The first iteration gets its own binding too, before the first test.
        self.fresh_iteration_cells(&per_iter);
        let head = self.fresh();
        let body_b = self.fresh();
        let step_b = self.fresh();
        let exit = self.fresh();
        self.terminate(Term::Goto(head));

        self.start(head);
        match &s.test {
            Some(t) => {
                let (rv, ty, repr) = self.expr(t)?;
                let v = self.materialise(rv, ty.clone(), repr);
                let cond = self.truthy(v, &ty);
                self.terminate(Term::If { cond, then: body_b, else_: exit });
            }
            None => self.terminate(Term::Goto(body_b)),
        }

        self.push_loop(step_b, exit);
        self.start(body_b);
        self.stmt(&s.body)?;
        self.terminate(Term::Goto(step_b));
        self.pop_loop();

        self.start(step_b);
        self.fresh_iteration_cells(&per_iter);
        if let Some(u) = &s.update {
            let (rv, _, _) = self.expr(u)?;
            self.emit(StmtKind::Eval(rv));
        }
        self.terminate(Term::Goto(head));

        self.start(exit);
        Ok(())
    }

    /// `try` / `catch` / `finally`.
    ///
    /// The handler block is a landing pad: every call in the body carries an
    /// unwind edge to it, the unwinder walks DWARF CFI to find it, and nothing
    /// at all is written on the way in. A `try` that does not throw therefore
    /// costs exactly what the same code without it costs.
    fn try_stmt(&mut self, t: &'a TryStatement<'a>) -> R<()> {
        // A `finally` runs after a `catch` that throws as well, so the two
        // are a `try`/`catch` inside a `try`/`finally`, which is what makes
        // the throw out of the handler land on the pad that runs it.
        if let (Some(handler), Some(finalizer)) = (&t.handler, &t.finalizer) {
            return self.try_parts(&mut |b| b.try_parts(&mut |b| b.scoped(&t.block.body), Some(handler), None), None, Some(finalizer));
        }
        self.try_parts(&mut |b| b.scoped(&t.block.body), t.handler.as_deref(), t.finalizer.as_deref())
    }

    fn try_parts(
        &mut self,
        block: &mut dyn FnMut(&mut Self) -> R<()>,
        handler: Option<&'a CatchClause<'a>>,
        finalizer: Option<&'a BlockStatement<'a>>,
    ) -> R<()> {
        let body_b = self.fresh();
        let catch_b = self.fresh();
        let end_b = self.fresh();

        // Whether this pad stops the exception is not simply whether this `try`
        // has a `catch`. A bare `finally` nested inside one that does catch is
        // still in a frame that handles the exception, and the unwinder decides
        // per frame, in a first pass, whether to unwind to it at all: a pad
        // that says only `cleanup` is passed over, and the outer `catch` in
        // this same function is then never reached. So the answer is
        // inherited, and it has to be settled before the body is built because
        // a `try` inside that body asks the same question of this one.
        let enclosing_catches = self
            .unwind
            .last()
            .is_some_and(|b| self.body.blocks[*b as usize].catches);
        self.body.blocks[catch_b as usize].catches = handler.is_some() || enclosing_catches;

        self.terminate(Term::Goto(body_b));

        // Inside the block, a call that throws lands in the handler.
        self.start(body_b);
        self.unwind.push(catch_b);
        let depth = self.cleanups.len();
        if let Some(f) = finalizer {
            self.cleanups.push(Cleanup::Finally { block: f, unwind_depth: self.unwind.len() - 1 });
        }
        block(self)?;
        // Falling off the end owes the same work every other exit does.
        self.run_cleanups(depth)?;
        self.cleanups.truncate(depth);
        self.unwind.pop();
        self.terminate(Term::Goto(end_b));

        // Reached with the frame intact, which is what lets the handler read
        // what the body still held.
        self.start(catch_b);
        // A `finally` that suspends while an exception passes through it
        // comes back on another stack, where the unwind that was in progress
        // and the thrown value it left in `tsi_exc` are both gone: anything
        // the loop ran meanwhile may have raised and caught its own. So the
        // pad takes the exception, as a `catch` would, and throws it again
        // once the block has run.
        let rethrow = (handler.is_none() && finalizer.is_some_and(|f| suspends_in(f)))
            .then(|| {
                self.body.blocks[catch_b as usize].catches = true;
                let saved = self.temp(Ty::Unknown, Repr::F64);
                let e = self.rt_call("ts_current_exc_unknown", vec![], Ty::Unknown, Repr::F64);
                self.emit(StmtKind::Assign(Place::Local(saved), e));
                saved
            });
        let catch_depth = self.cleanups.len();
        if let Some(f) = finalizer {
            self.cleanups.push(Cleanup::Finally { block: f, unwind_depth: self.unwind.len() });
        }
        if let Some(handler) = handler {
            if let Some(param) = &handler.param {
                let BindingPattern::BindingIdentifier(id) = &param.pattern else {
                    return err(self.file, handler.span, "a destructured catch binding is not supported yet");
                };
                if let Some(sym) = self.sym_of(id) {
                    let ty = self.var_ty(sym);
                    let repr = self.var_repr(sym);
                    let l = self.body.new_local(ty.clone(), repr, Some(id.name.to_string()));
                    self.vars.insert(sym, l);
                    // An unannotated binding is an `unknown`, and what travels
                    // with an exception is the value and its counting
                    // operations rather than a tag. The tag is built here, out
                    // of those operations; the reference is the same one either
                    // way, so the release pass drops it once whichever shape it
                    // took.
                    let helper = if ty.inner() == &Ty::Unknown {
                        "ts_current_exc_unknown"
                    } else {
                        "ts_current_exc"
                    };
                    let exc = self.rt_call(helper, vec![], ty, repr);
                    self.emit(StmtKind::Assign(Place::Local(l), exc));
                }
            } else {
                // `catch { }` binds nothing, so there is no local for the
                // release pass to drop and the reference `ts_throw` handed
                // over would never come back down. The runtime carries the
                // counting operations for what was thrown, which is what lets
                // this be one call rather than a type the handler never named.
                let rv = self.rt_call("ts_discard_exc", vec![], Ty::Void, Repr::F64);
                self.emit(StmtKind::Eval(rv));
            }
            self.scoped(&handler.body.body)?;
        }
        self.run_cleanups(catch_depth)?;
        self.cleanups.truncate(catch_depth);
        // With no catch clause the exception carries on after the finally has
        // run: to the next handler out in this function where there is one,
        // and out of the frame entirely where there is not.
        if let Some(saved) = rethrow {
            let v = self.owned(RValue::Use(Operand::Copy(Place::Local(saved))), Ty::Unknown, Repr::F64);
            let unwind = self.catch_target();
            self.terminate(Term::Throw { value: v, unwind });
        } else if handler.is_none() {
            match self.unwind.last().copied() {
                Some(outer) => self.terminate(Term::Goto(outer)),
                None => self.terminate(Term::Resume),
            }
        } else {
            self.terminate(Term::Goto(end_b));
        }

        self.start(end_b);
        Ok(())
    }

    /// A runtime call with no arguments that cannot throw.
    pub(in crate::build) fn rt_call_pure(&self, name: &'static str) -> RValue {
        RValue::Call { func: Callee::Runtime(name), args: vec![] }
    }

    /// `for (const x of xs)`. Over an array this is an index loop rather than
    /// an iterator: the length is read once per turn and the element is loaded
    /// directly, which is what lets the bounds check fall away.
    /// `for (const v of gen())`, one `next()` per turn.
    /// The iterator a value of the program's own is walked by, where it
    /// declared one, and what it hands over.
    ///
    /// `for...of` and a spread both come here, so a class is iterable in one
    /// place rather than two. `want_async` picks the member the way the loop
    /// asked for it: `for await` reads `[Symbol.asyncIterator]` where there is
    /// one and the sync member otherwise, awaiting each value as node does.
    /// The result type determines which loop steps it.
    pub(in crate::build) fn iteration_method(
        &mut self,
        subject: &Operand,
        cname: &str,
        want_async: bool,
    ) -> R<Option<(Operand, Ty, Ty)>> {
        let pick = |me: &Self, name: &str, is_async: bool| {
            me.a.iterator_method(cname, is_async)
                .map(|(sig, elem)| (name.to_string(), sig.clone(), elem))
        };
        let found = want_async
            .then(|| pick(self, crate::infer::ASYNC_ITERATOR, true))
            .flatten()
            .or_else(|| pick(self, crate::infer::ITERATOR, false));
        let Some((name, sig, elem)) = found else { return Ok(None) };
        let member = crate::infer::VSlot::Method(name);
        let out = sig.call_result();
        let func = match self.virtual_slot(cname, &member) {
            Some(slot) => Callee::Virtual { recv: subject.clone(), class: cname.to_string(), slot },
            None => Callee::Static(
                self.exact_impl(cname, &member).unwrap_or_else(|| sig.ll_name.clone()),
            ),
        };
        let packed = self.lower_arguments(&[], self.span, &sig.params, &sig.param_repr, sig.rest)?;
        let mut args = self.named_arguments(packed, &sig);
        args.insert(0, subject.clone());
        let rv = self.call_with(func, args, out.clone(), Repr::F64);
        let held = self.materialise(rv, out.clone(), Repr::F64);
        Ok(Some((held, elem, out)))
    }

    /// The async generator an object whose class iterates by hand is, where
    /// an `AsyncIterable<T>` is declared: `async function* (o) { for await
    /// (const v of o) yield v; }` written once for the class, asking the
    /// object for its iterator and handing on each value its `next()`
    /// settles with. Leaving it early is that iterator's `return()`, as a
    /// `for await` leaving the object would be. Answers the function that
    /// starts one, which takes the object.
    pub(in crate::build) fn protocol_generator(&mut self, cname: &str, elem: &Ty) -> R<String> {
        let key = (cname.to_string(), elem.clone());
        if let Some(name) = self.protocol_generators.get(&key) {
            return Ok(name.clone());
        }
        let name = format!(
            "ts.agen.over.{}.{}",
            crate::ty::sanitise_ty(cname),
            crate::ty::sanitise_ty(&format!("{elem}"))
        );
        let ll = format!("@{name}");
        self.protocol_generators.insert(key, ll.clone());
        let sig = FnSig {
            function_kind: crate::ty::FunctionKind::Generator,
            ll_name: ll.clone(),
            reads_arguments: false,
            arguments_length_only: false,
            min_args: 1,
            rest: false,
            is_async: true,
            is_generator: true,
            yields: elem.clone(),
            sent: Ty::Unknown,
            params: vec![Ty::Class(cname.to_string())],
            ret: Ty::Void,
            param_repr: vec![Repr::F64],
            ret_repr: Repr::Int,
            predicate: None,
            properties: None,
            receiver: None,
        };
        let saved = self.swap_out();
        let built = self.protocol_generator_body(&sig, &name, cname, elem);
        let started = match built {
            Ok(body) => {
                self.extra.push(body);
                self.spawner_for(&sig, None, None)
            }
            Err(e) => Err(e),
        };
        self.swap_in(saved);
        if let Some(body) = started? {
            self.extra.push(body);
        }
        Ok(ll)
    }

    fn protocol_generator_body(&mut self, sig: &FnSig, name: &str, cname: &str, elem: &Ty) -> R<Body> {
        let frame = self.frames.len() as u32;
        let object = Ty::Class(cname.to_string());
        let param_lls = vec![object.ll_repr(Repr::F64)];
        self.frames.push(vec![crate::mir::FrameSlot { ll: object.ll_held(Repr::F64), ty: object.clone(), cell: false, env: None }]);
        self.frame_of.insert(name.to_string(), frame);
        self.body = Body::new(format!("{name}.body"), (sig.ret.clone(), sig.ret_repr));
        self.body.is_async = true;
        self.body.is_generator = true;
        self.body.yields = Some(elem.clone());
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
        let read = RValue::Load(Place::Field { base: fr, index: 0, owner: FieldOwner::Frame(frame) });
        let source = self.into_temp(read, object, Repr::F64);
        let Some((iter, _, answered)) = self.iteration_method(&source, cname, true)? else {
            return err(self.file, self.span, format!("`{cname}` has no `[Symbol.asyncIterator]()` to walk it with"));
        };
        let Ty::Class(class) = answered.inner().clone() else {
            return err(self.file, self.span, format!("`{cname}`'s `[Symbol.asyncIterator]()` answers a `{answered}`, which is walked as it is"));
        };
        let (head, body_b, end) = (self.fresh(), self.fresh(), self.fresh());
        self.terminate(Term::Goto(head));
        self.start(head);
        let Some((rv, stepped)) = self.protocol_call(&iter, &class, "next")? else {
            return err(self.file, self.span, format!("`{class}` has no `next()` to step it with"));
        };
        let Ty::Promise(settled) = stepped.inner().clone() else {
            return err(self.file, self.span, format!("`{class}.next()` answers a `{stepped}` rather than a promise"));
        };
        let p = self.into_temp(rv, stepped, Repr::F64);
        let Some(local) = p.local() else {
            return err(self.file, self.span, "an iterator step needs its promise in a local");
        };
        let dest = self.temp(Ty::Num, Repr::Int);
        let next = self.fresh();
        let unwind = self.unwind_target();
        self.terminate(Term::Await { promise: Operand::Copy(Place::Local(local)), dest: Some(Place::Local(dest)), ret: next, unwind });
        self.start(next);
        let result = self.unpack_promise_value(Operand::Copy(Place::Local(local)), Operand::Copy(Place::Local(dest)), &settled, Repr::F64)?;
        let done = self.iterator_result_field(result.clone(), &settled, "done", &Ty::Unknown, Repr::F64)?;
        let done = self.truthy(done, &Ty::Unknown);
        self.terminate(Term::If { cond: done, then: end, else_: body_b });
        self.start(body_b);
        let er = self.elem_r(elem);
        let v = self.iterator_result_field(result, &settled, "value", elem, er)?;
        let depth = self.cleanups.len();
        self.cleanups.push(Cleanup::Return { value: iter.clone(), class: class.clone() });
        self.hand_over(v, elem.clone(), er)?;
        self.cleanups.truncate(depth);
        self.terminate(Term::Goto(head));
        self.start(end);
        self.terminate(Term::Return(None));
        Ok(std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int))))
    }

    /// A method of no arguments called on an iterator the program wrote,
    /// where its class has one: `next()` each turn and `return()` on the way
    /// out.
    fn protocol_call(&mut self, recv: &Operand, class: &str, name: &str) -> R<Option<(RValue, Ty)>> {
        let Some(sig) = self.a.classes.get(class).and_then(|ci| ci.methods.get(name)).cloned() else {
            return Ok(None);
        };
        let member = crate::infer::VSlot::Method(name.to_string());
        let func = match self.virtual_slot(class, &member) {
            Some(slot) => Callee::Virtual { recv: recv.clone(), class: class.to_string(), slot },
            None => Callee::Static(self.exact_impl(class, &member).unwrap_or_else(|| sig.ll_name.clone())),
        };
        let packed = self.lower_arguments(&[], self.span, &sig.params, &sig.param_repr, sig.rest)?;
        let mut args = self.named_arguments(packed, &sig);
        args.insert(0, recv.clone());
        let out = sig.call_result();
        Ok(Some((self.call_with(func, args, out.clone(), Repr::F64), out)))
    }

    /// `return()` on a loop's way out before the iterator said it was done,
    /// with what it answers let go. Not awaited where it is asynchronous,
    /// which is what the loops over an async generator here already do with
    /// the step that abandons one.
    fn protocol_return(&mut self, iter: &Operand, class: &str) -> R<()> {
        if let Some((rv, ty)) = self.protocol_call(iter, class, "return")? {
            let held = self.into_temp(rv, ty.clone(), Repr::F64);
            // An async iterator's `return()` is awaited, which is what
            // `AsyncIteratorClose` does: whatever it does after its first
            // `await` has happened before the loop's code after it runs.
            // Taken at the type it settles with, so the result it hands back is
            // released like any other value nobody reads.
            if self.body.is_async && let Ty::Promise(settled) = ty.inner() {
                let settled = (**settled).clone();
                let repr = self.elem_r(&settled);
                let (rv, t, r) = self.await_value(held, settled, repr)?;
                let _ = self.into_temp(rv, t, r);
            } else {
                self.emit(StmtKind::Eval(RValue::Use(held)));
            }
        }
        Ok(())
    }

    /// An async generator's `return()`, awaited: the generator resumes at
    /// the `yield` it stopped at, runs its `finally` blocks and is done.
    fn generator_return(&mut self, subject: Operand) -> R<()> {
        let pty = Ty::Promise(Arc::new(Ty::Undef));
        let args = vec![
            subject,
            Operand::Const(Const::Int(1)),
            Operand::Const(Const::Int(0)),
            Operand::Const(Const::ValueOps(Ty::Undef)),
        ];
        let rv = self.rt_call("ts_agen_resume", args, pty.clone(), Repr::F64);
        let p = self.into_temp(rv, pty, Repr::F64);
        let (rv, t, r) = self.await_value(p, Ty::Void, Repr::Int)?;
        let _ = self.into_temp(rv, t, r);
        Ok(())
    }

    /// The throw half of the same: the generator is told and awaited, an
    /// error that raises is dropped, and the body's error is what leaves.
    fn close_generator_on_throw(&mut self, subject: Operand) -> R<()> {
        if self.dead {
            return Ok(());
        }
        let call = self.rt_call("ts_current_exc_unknown", vec![], Ty::Unknown, Repr::F64);
        let error = self.into_temp(call, Ty::Unknown, Repr::F64);
        let ignore = self.fresh();
        let rethrow = self.fresh();
        self.body.blocks[ignore as usize].catches = true;
        self.unwind.push(ignore);
        self.generator_return(subject)?;
        self.unwind.pop();
        self.terminate(Term::Goto(rethrow));
        self.start(ignore);
        let call = self.rt_call("ts_discard_exc", vec![], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(call));
        self.terminate(Term::Goto(rethrow));
        self.start(rethrow);
        let error = self.owned(RValue::Use(error), Ty::Unknown, Repr::F64);
        let unwind = self.catch_target();
        self.terminate(Term::Throw { value: error, unwind });
        Ok(())
    }

    /// One field of an `IteratorResult`, whichever of its arms the value is.
    fn iterator_result_field(&mut self, result: Operand, ty: &Ty, field: &str, want: &Ty, repr: Repr) -> R<Operand> {
        let read = |b: &mut Self, value: Operand, member: Ty| -> R<(RValue, Ty, Repr)> {
            let held = match &member {
                Ty::Shape(i) | Ty::Iface(i) => b.a.shapes[*i as usize].field(field).map(|(_, f)| f.ty.clone()),
                _ => None,
            };
            match held {
                Some(held) => b.member_value(value, &member, field, &held),
                None => Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Undef, Repr::F64)),
            }
        };
        let (rv, t, r) = if matches!(ty.inner(), Ty::Union(_) | Ty::Sum(_)) {
            self.dispatch_members(result, ty.inner(), want.clone(), repr, self.span, read)?
        } else {
            read(self, result, ty.inner().clone())?
        };
        let (rv, t, r) = self.convert(rv, t, r, want, repr);
        Ok(self.materialise(rv, t, r))
    }

    /// `for (const x of it)` over an iterator the program wrote, which is
    /// the protocol rather than a state machine: `next()` each turn,
    /// awaited for `for await` where it answers a promise, `done` and
    /// `value` read off what it answered, and `return()` where the loop is
    /// left before the iterator is done. A loop that runs to the end does
    /// not call it, and a throw out of the body calls it and rethrows, as
    /// the specification's `IteratorClose` does.
    fn for_of_protocol(
        &mut self,
        s: &'a ForOfStatement<'a>,
        d: &'a VariableDeclarator<'a>,
        iter: Operand,
        elem: Ty,
        class: &str,
    ) -> R<()> {
        let (head, body_b, exit, end) = (self.fresh(), self.fresh(), self.fresh(), self.fresh());
        self.terminate(Term::Goto(head));
        self.start(head);
        let Some((rv, answered)) = self.protocol_call(&iter, class, "next")? else {
            return err(self.file, s.span, format!("`{class}` has no `next()` to step it with"));
        };
        let (result, result_ty, asynchronous) = match answered.inner().clone() {
            Ty::Promise(settled) => {
                let p = self.into_temp(rv, answered.clone(), Repr::F64);
                let Some(local) = p.local() else {
                    return err(self.file, s.span, "an iterator step needs its promise in a local");
                };
                let dest = self.temp(Ty::Num, Repr::Int);
                let next = self.fresh();
                let unwind = self.unwind_target();
                self.terminate(Term::Await {
                    promise: Operand::Copy(Place::Local(local)),
                    dest: Some(Place::Local(dest)),
                    ret: next,
                    unwind,
                });
                self.start(next);
                let raw = self.unpack_promise_value(
                    Operand::Copy(Place::Local(local)),
                    Operand::Copy(Place::Local(dest)),
                    &settled,
                    Repr::F64,
                )?;
                (raw, (*settled).clone(), true)
            }
            _ => (self.materialise(rv, answered.clone(), Repr::F64), answered, false),
        };
        let done = self.iterator_result_field(result.clone(), &result_ty, "done", &Ty::Unknown, Repr::F64)?;
        let done = self.truthy(done, &Ty::Unknown);
        self.terminate(Term::If { cond: done, then: end, else_: body_b });
        self.start(body_b);
        let er = self.elem_r(&elem);
        let v = self.iterator_result_field(result, &result_ty, "value", &elem, er)?;
        // A synchronous iterator under `for await` hands over values that are
        // awaited, as an array's are.
        let (v, elem, er) = if s.r#await && !asynchronous {
            let (rv, t, r) = self.await_sync_element(v, elem, er)?;
            (self.materialise(rv, t.clone(), r), t, r)
        } else {
            (v, elem, er)
        };
        let close_pad = self.fresh();
        self.body.blocks[close_pad as usize].catches = true;
        self.unwind.push(close_pad);
        self.bind_pattern(&d.id, v, &elem, er)?;
        let cleanup_depth = self.cleanups.len();
        self.cleanups.push(Cleanup::Return { value: iter.clone(), class: class.to_string() });
        self.loops.push(LoopTargets { brk: exit, cont: Some(head), finally_depth: self.cleanups.len() });
        self.stmt(&s.body)?;
        self.loops.pop();
        self.terminate(Term::Goto(head));
        self.unwind.pop();
        self.start(close_pad);
        self.close_protocol_on_throw(iter, class)?;
        self.start(exit);
        self.run_cleanups(cleanup_depth)?;
        self.cleanups.truncate(cleanup_depth);
        self.terminate(Term::Goto(end));
        self.start(end);
        Ok(())
    }

    /// `for...of` over a structural/interface iterator `{ next(): { done, value } }`.
    fn for_of_protocol_value(
        &mut self,
        s: &'a ForOfStatement<'a>,
        d: &'a VariableDeclarator<'a>,
        iter: Operand,
        iter_ty: &Ty,
    ) -> R<()> {
        let elem = self.pattern_target_ty(&d.id).unwrap_or(Ty::Unknown);
        let (head, body_b, end) = (self.fresh(), self.fresh(), self.fresh());
        self.terminate(Term::Goto(head));
        self.start(head);
        let (step, step_ty, _) =
            self.call_protocol_member(iter, iter_ty, "next", Vec::new(), s.span)?;
        let (done, _, _) = self.dispatch_iter_steps(step.clone(), &step_ty, Ty::Bool, Repr::Int, s.span, |b, member, finished| {
            Ok(match finished {
                Some(f) => (RValue::Use(Operand::Const(Const::Bool(f))), Ty::Bool, Repr::Int),
                None => {
                    let (rv, t, r) = b.iter_step_field(member, "done", s.span)?;
                    let held = b.materialise(rv, t.clone(), r);
                    (RValue::Use(b.truthy(held, &t)), Ty::Bool, Repr::Int)
                }
            })
        })?;
        let done = self.into_temp(done, Ty::Bool, Repr::Int);
        self.terminate(Term::If { cond: done, then: end, else_: body_b });
        self.start(body_b);
        let (val, _, _) = self.dispatch_iter_steps(step, &step_ty, elem.clone(), Repr::F64, s.span, |b, member, finished| {
            if finished == Some(true) {
                return Ok((RValue::Use(zero_of(&elem, Repr::F64)), elem.clone(), Repr::F64));
            }
            b.iter_step_field(member, "value", s.span)
        })?;
        let v = self.materialise(val, elem.clone(), Repr::F64);
        let (v, elem, er) = if s.r#await {
            let (rv, t, r) = self.await_sync_element(v, elem, Repr::F64)?;
            (self.materialise(rv, t.clone(), r), t, r)
        } else {
            (v, elem, Repr::F64)
        };
        self.bind_pattern(&d.id, v, &elem, er)?;
        self.loops.push(LoopTargets { brk: end, cont: Some(head), finally_depth: self.cleanups.len() });
        self.stmt(&s.body)?;
        self.loops.pop();
        self.terminate(Term::Goto(head));
        self.start(end);
        Ok(())
    }

    /// The throw half of `IteratorClose`: `return()` runs, an error it
    /// raises is dropped, and the body's error is what leaves.
    fn close_protocol_on_throw(&mut self, iter: Operand, class: &str) -> R<()> {
        if self.dead {
            return Ok(());
        }
        let call = self.rt_call("ts_current_exc_unknown", vec![], Ty::Unknown, Repr::F64);
        let error = self.into_temp(call, Ty::Unknown, Repr::F64);
        let ignore = self.fresh();
        let rethrow = self.fresh();
        self.body.blocks[ignore as usize].catches = true;
        self.unwind.push(ignore);
        self.protocol_return(&iter, class)?;
        self.unwind.pop();
        self.terminate(Term::Goto(rethrow));
        self.start(ignore);
        let call = self.rt_call("ts_discard_exc", vec![], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(call));
        self.terminate(Term::Goto(rethrow));
        self.start(rethrow);
        let error = self.owned(RValue::Use(error), Ty::Unknown, Repr::F64);
        let unwind = self.catch_target();
        self.terminate(Term::Throw { value: error, unwind });
        Ok(())
    }

    /// Advance a synchronous producer, branch on completion, and load the
    /// yielded value only on the successful edge.
    pub(in crate::build) fn sync_iteration_step(
        &mut self, subject: Operand, elem: &Ty, kind: SyncIterator,
        yielded: BlockId, end: BlockId,
    ) -> R<Operand> {
        match kind {
            SyncIterator::Generator => {
                let call = self.rt_call("ts_gen_next", vec![subject.clone()], Ty::Bool, Repr::Int);
                let got = self.into_temp(call, Ty::Bool, Repr::Int);
                self.terminate(Term::If { cond: got, then: yielded, else_: end });
                self.start(yielded);
                let call = self.rt_call("ts_gen_value", vec![subject.clone()], Ty::Num, Repr::Int);
                let bits = self.into_temp(call, Ty::Num, Repr::Int);
                self.unpack_generator_value(subject, bits, elem, Repr::F64)
            }
            SyncIterator::Iterator => {
                let (slot, done) = self.iterator_step(subject, elem);
                self.terminate(Term::If { cond: done, then: end, else_: yielded });
                self.start(yielded);
                Ok(self.into_temp(RValue::Load(Place::Cell(slot)), elem.clone(), Repr::F64))
            }
        }
    }

    fn for_of_sync(
        &mut self,
        s: &'a ForOfStatement<'a>,
        d: &'a VariableDeclarator<'a>,
        subject: Operand,
        elem: Ty,
        kind: SyncIterator,
    ) -> R<()> {
        let head = self.fresh();
        let body_b = self.fresh();
        let end = self.fresh();
        self.terminate(Term::Goto(head));

        self.start(head);
        let raw = self.sync_iteration_step(subject.clone(), &elem, kind, body_b, end)?;
        let er = self.elem_r(&elem);
        let v = self.convert(RValue::Use(raw), elem.clone(), Repr::F64, &elem, er);
        let v = self.materialise(v.0, elem.clone(), er);
        // `for await` over a generator that is not async is the same
        // `CreateAsyncFromSyncIterator` wrapper an array gets, and this used to
        // walk one with no suspension at all.
        let (v, elem, er) = if s.r#await {
            let (rv, t, r) = self.await_sync_element(v, elem, er)?;
            (self.materialise(rv, t.clone(), r), t, r)
        } else {
            (v, elem, er)
        };
        let close_pad = self.fresh();
        self.body.blocks[close_pad as usize].catches = true;
        self.unwind.push(close_pad);
        self.bind_pattern(&d.id, v, &elem, er)?;

        let cleanup_depth = self.cleanups.len();
        self.cleanups.push(Cleanup::Iterator { value: subject.clone(), close: kind.close() });
        self.loops.push(LoopTargets { brk: end, cont: Some(head), finally_depth: self.cleanups.len() });
        self.stmt(&s.body)?;
        self.loops.pop();
        self.terminate(Term::Goto(head));
        self.unwind.pop();
        self.start(close_pad);
        self.close_iterator_on_throw(subject, kind.close())?;

        self.start(end);
        self.run_cleanups(cleanup_depth)?;
        self.cleanups.truncate(cleanup_depth);
        Ok(())
    }

    /// `for...in` over a record walked in place, or over the names a layout
    /// has where `table` is null: `ts_record_walk_key` says which turns visit
    /// a key, which is node's rule for one deleted or added while the loop
    /// runs. Both are locals the loop holds, so a body that stores another
    /// object over the place the subject was read from walks on.
    fn for_in_walk(
        &mut self,
        held: Operand,
        names: Operand,
        binding: LoopTarget<'a>,
        loop_body: &'a Statement<'a>,
    ) -> R<()> {
        let order_ty = Ty::Array(Arc::new(Ty::Num)).opt();
        let open = self.rt_call("ts_record_walk_open", vec![held.clone()], order_ty.clone(), Repr::F64);
        let order = self.into_temp(open, order_ty, Repr::F64);
        let bound = self.rt_call("ts_record_walk_bound", vec![held.clone(), order.clone(), names.clone()], Ty::Num, Repr::Int);
        let bound = self.into_temp(bound, Ty::Num, Repr::Int);
        let idx = self.temp(Ty::Num, Repr::Int);
        self.emit(StmtKind::Assign(Place::Local(idx), RValue::Use(Operand::Const(Const::Int(0)))));
        let (head, turn, visit, step, end) = (self.fresh(), self.fresh(), self.fresh(), self.fresh(), self.fresh());
        self.terminate(Term::Goto(head));

        self.start(head);
        let more = self.into_temp(
            RValue::Binary(BinOp::Lt, Operand::Copy(Place::Local(idx)), bound),
            Ty::Bool,
            Repr::Int,
        );
        self.terminate(Term::If { cond: more, then: turn, else_: end });

        self.start(turn);
        let close_pad = self.fresh();
        self.body.blocks[close_pad as usize].catches = true;
        self.unwind.push(close_pad);
        let depth = self.cleanups.len();
        self.cleanups.push(Cleanup::Iterator { value: held.clone(), close: "ts_record_walk_close" });
        let key = self.rt_call(
            "ts_record_walk_key",
            vec![held.clone(), order, names, Operand::Copy(Place::Local(idx))],
            Ty::Str.opt(),
            Repr::F64,
        );
        let key = self.into_temp(key, Ty::Str.opt(), Repr::F64);
        let absent = self.into_temp(
            RValue::Binary(BinOp::Eq, key.clone(), Operand::Const(Const::Undef)),
            Ty::Bool,
            Repr::Int,
        );
        self.terminate(Term::If { cond: absent, then: step, else_: visit });

        self.start(visit);
        let (name, _, _) = self.convert(RValue::Use(key), Ty::Str.opt(), Repr::F64, &Ty::Str, Repr::F64);
        let name = self.into_temp(name, Ty::Str, Repr::F64);
        match binding {
            LoopTarget::Decl(pat) => self.bind_pattern(pat, name, &Ty::Str, Repr::F64)?,
            LoopTarget::Assign(id) => {
                let (place, vt, vr) = self.ident_place(id)?;
                let (conv, _, _) = self.convert(RValue::Use(name), Ty::Str, Repr::F64, &vt, vr);
                self.emit(StmtKind::Assign(place, conv));
            }
        }
        self.push_loop(step, end);
        self.stmt(loop_body)?;
        self.pop_loop();
        self.terminate(Term::Goto(step));

        self.start(step);
        self.emit(StmtKind::Assign(
            Place::Local(idx),
            RValue::Binary(BinOp::Add, Operand::Copy(Place::Local(idx)), Operand::Const(Const::Int(1))),
        ));
        self.terminate(Term::Goto(head));
        self.unwind.pop();
        self.start(close_pad);
        self.close_iterator_on_throw(held, "ts_record_walk_close")?;

        self.start(end);
        self.run_cleanups(depth)?;
        self.cleanups.truncate(depth);
        Ok(())
    }

    /// `for...of` over a `Map` or a `Set`, or over `keys()`, `values()` or
    /// `entries()` of one: the walk in place, with the binding as its body.
    ///
    /// A pair destructured into two names is bound from the entry's two
    /// fields directly, so `for (const [k, v] of m)` builds nothing per turn;
    /// any other pattern, and a name bound to the pair itself, gets the tuple
    /// node's type promises.
    fn for_of_walk(
        &mut self,
        s: &'a ForOfStatement<'a>,
        d: &'a VariableDeclarator<'a>,
        recv: Operand,
        cty: &Ty,
        walk: Walk,
    ) -> R<()> {
        let span = s.span;
        self.walk_table(recv, cty, walk, span, |b, item, head, end| {
            match (item, &d.id) {
                (WalkItem::Entry { key, kty, val, vty }, BindingPattern::ArrayPattern(a))
                    if a.rest.is_none() && a.elements.len() <= 2 =>
                {
                    if let Some(Some(kp)) = a.elements.first() {
                        let kr = b.operand_repr(&key);
                        b.bind_pattern(kp, key, &kty, kr)?;
                    }
                    if let Some(Some(vp)) = a.elements.get(1) {
                        b.bind_pattern(vp, val, &vty, Repr::F64)?;
                    }
                }
                (item, pattern) => {
                    let (value, ty) = item.element(b, span)?;
                    b.bind_pattern(pattern, value, &ty, Repr::F64)?;
                }
            }
            b.push_loop(head, end);
            b.stmt(&s.body)?;
            b.pop_loop();
            Ok(())
        })
    }

    pub(in crate::build) fn close_iterator_on_throw(&mut self, subject: Operand, close: &'static str) -> R<()> {
        // A pad nothing in the body can reach is written into a dead block,
        // and asking for the rethrow's target would still make the body's
        // fallback pad, which a coroutine then seals with a statement nothing
        // reaches.
        if self.dead {
            return Ok(());
        }
        let call = self.rt_call("ts_current_exc_unknown", vec![], Ty::Unknown, Repr::F64);
        let error = self.into_temp(call, Ty::Unknown, Repr::F64);
        let ignore = self.fresh();
        let rethrow = self.fresh();
        self.body.blocks[ignore as usize].catches = true;
        self.unwind.push(ignore);
        let call = self.rt_call(close, vec![subject], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(call));
        self.unwind.pop();
        self.terminate(Term::Goto(rethrow));
        self.start(ignore);
        let call = self.rt_call("ts_discard_exc", vec![], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(call));
        self.terminate(Term::Goto(rethrow));
        self.start(rethrow);
        let error = self.owned(RValue::Use(error), Ty::Unknown, Repr::F64);
        let unwind = self.catch_target();
        self.terminate(Term::Throw { value: error, unwind });
        Ok(())
    }

    /// `for (const row of stmt.iterate())`, one `sqlite3_step` per turn.
    ///
    /// The reset on the way out is what gives the read transaction back, and
    /// it is on every exit rather than only the end: a `break` leaves the
    /// statement mid-scan otherwise, and the next call on it would carry on
    /// from where this loop stopped.
    fn for_of_rows(
        &mut self,
        s: &'a ForOfStatement<'a>,
        d: &'a VariableDeclarator<'a>,
        subject: Operand,
        row: Ty,
    ) -> R<()> {
        let bigints = crate::build::lower::sqlite::bigint_flag(self, &subject);
        let head = self.fresh();
        let body_b = self.fresh();
        let end = self.fresh();
        let after = self.fresh();
        self.terminate(Term::Goto(head));

        self.start(head);
        let call =
            self.rt_call("ts_sqlite_step", vec![subject.clone()], Ty::Bool, Repr::Int);
        let got = self.into_temp(call, Ty::Bool, Repr::Int);
        self.terminate(Term::If { cond: got, then: body_b, else_: end });

        self.start(body_b);
        let v = crate::build::lower::sqlite::read_row(
            self, "iterate", s.span, &subject, &row, &bigints,
        )?;
        self.bind_pattern(&d.id, v, &row, Repr::F64)?;

        self.loops.push(LoopTargets {
            brk: end,
            cont: Some(head),
            finally_depth: self.cleanups.len(),
        });
        self.stmt(&s.body)?;
        self.loops.pop();
        self.terminate(Term::Goto(head));

        self.start(end);
        let reset =
            self.rt_call("ts_sqlite_reset_keep", vec![subject], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(reset));
        self.terminate(Term::Goto(after));
        self.start(after);
        Ok(())
    }

    /// The pair of helpers that steps this source, and what a step holds.
    ///
    /// From a loop's side an async generator, a stream, a readline interface,
    /// a `Readable` and a directory are one thing: a promise per step and a
    /// question about whether it was the last. `Array.fromAsync` drains all
    /// five through this too, which is what keeps the five surfaces one
    /// mechanism rather than a list per consumer.
    pub(in crate::build) fn async_steps(ty: &Ty) -> Option<(StepPair, Ty)> {
        match ty.inner() {
            Ty::AsyncGen(e) => Some((StepPair::AGEN, (**e).clone())),
            Ty::ReadableStream(e) => Some((StepPair::STREAM, (**e).clone())),
            Ty::Readline => Some((StepPair::READLINE, Ty::Str)),
            Ty::Dir => Some((StepPair::DIR, Ty::Dirent)),
            _ => None,
        }
    }

    /// `for await (const v of asyncGen())`, one step per turn.
    ///
    /// A step is a promise rather than a value, because the body may `await`
    /// between two yields. The `await` is inside the loop, so the enclosing
    /// body parks here like anywhere else and the index, the generator and the
    /// step promise all land in its frame.
    fn for_of_async_generator(
        &mut self,
        s: &'a ForOfStatement<'a>,
        d: &'a VariableDeclarator<'a>,
        subject: Operand,
        elem: Ty,
        step: StepPair,
    ) -> R<()> {
        let head = self.fresh();
        let body_b = self.fresh();
        let end = self.fresh();
        // The lock the specification requires, held for the length of the
        // loop. Two consumers reading alternate chunks is a wrong answer
        // rather than a missing feature, and a second one is refused by name.
        if let Some(lock) = step.lock {
            let rv = self.rt_call_args(lock, vec![subject.clone()]);
            self.emit(StmtKind::Eval(rv));
            self.used_rt.insert(lock);
        }
        self.terminate(Term::Goto(head));

        self.start(head);
        let (p, bits) = self.agen_step(subject.clone(), &elem, s.span, step.next)?;
        let done = self.into_temp(
            self.rt_call_args(step.done, vec![p.clone()]),
            Ty::Bool,
            Repr::Int,
        );
        self.used_rt.insert(step.done);
        // A generator that finished is not told to return: only a loop that
        // leaves it running owes it that.
        let generator = step.next == StepPair::AGEN.next;
        let finished = if generator { self.fresh() } else { end };
        self.terminate(Term::If { cond: done, then: finished, else_: body_b });

        self.start(body_b);
        let er = self.elem_r(&elem);
        let raw = self.unpack_promise_value(p, bits, &elem, Repr::F64)?;
        let v = self.convert(RValue::Use(raw), elem.clone(), Repr::F64, &elem, er);
        let v = self.materialise(v.0, elem.clone(), er);
        // The same two a sync loop keeps for its iterator: a pad for a throw
        // out of the body and a cleanup for every other way out of it.
        let cleanup_depth = self.cleanups.len();
        let close_pad = step.abandon.map(|abandon| {
            let pad = self.fresh();
            self.body.blocks[pad as usize].catches = true;
            self.unwind.push(pad);
            (pad, abandon)
        });
        // An async generator is owed its `return()` on every way out but the
        // end, awaited, which a `break` and a throw both are.
        let generator_pad = generator.then(|| {
            let pad = self.fresh();
            self.body.blocks[pad as usize].catches = true;
            self.unwind.push(pad);
            pad
        });
        self.bind_pattern(&d.id, v, &elem, er)?;
        if let Some((_, abandon)) = close_pad {
            self.cleanups.push(Cleanup::Iterator { value: subject.clone(), close: abandon });
        }
        if generator {
            self.cleanups.push(Cleanup::Generator { value: subject.clone() });
        }

        self.loops.push(LoopTargets {
            brk: end,
            cont: Some(head),
            finally_depth: self.cleanups.len(),
        });
        self.stmt(&s.body)?;
        self.loops.pop();
        self.terminate(Term::Goto(head));
        if let Some(pad) = generator_pad {
            self.unwind.pop();
            self.start(pad);
            self.close_generator_on_throw(subject.clone())?;
        }
        if let Some((pad, abandon)) = close_pad {
            self.unwind.pop();
            self.start(pad);
            self.close_iterator_on_throw(subject.clone(), abandon)?;
        }

        self.start(end);
        self.run_cleanups(cleanup_depth)?;
        self.cleanups.truncate(cleanup_depth);
        if generator {
            let after = self.fresh();
            self.terminate(Term::Goto(after));
            self.start(finished);
            self.terminate(Term::Goto(after));
            self.start(after);
        }
        // Both ways out of the loop land here, which is what makes one pair of
        // calls enough. Unlocking is unconditional; cancelling is not, and it
        // does not have to be tested for: a loop that ran to the end left the
        // stream closed and cancelling one of those does nothing, while a
        // `break` left it open and this is what stops the source.
        if let Some(unlock) = step.unlock {
            let rv = self.rt_call_args(unlock, vec![subject.clone()]);
            self.emit(StmtKind::Eval(rv));
            self.used_rt.insert(unlock);
        }
        if let Some(cancel) = step.cancel {
            let rv = self.rt_call(cancel, vec![subject], Ty::Promise(Arc::new(Ty::Void)), Repr::F64);
            let _ = self.into_temp(rv, Ty::Promise(Arc::new(Ty::Void)), Repr::F64);
            self.used_rt.insert(cancel);
        }
        Ok(())
    }

    /// Ask an async generator for one more value and wait for it.
    ///
    /// Answers with the step promise, still live, and the raw bits the await
    /// produced. The promise is what says whether the step ended the body, so
    /// it is read again after the `await` and stays live across it.
    pub(in crate::build) fn agen_step(
        &mut self,
        subject: Operand,
        elem: &Ty,
        span: Span,
        next: &'static str,
    ) -> R<(Operand, Operand)> {
        let pty = Ty::Promise(Arc::new(elem.clone()));
        let rv = self.rt_call(next, vec![subject], pty.clone(), Repr::F64);
        let p = self.into_temp(rv, pty, Repr::F64);
        self.used_rt.insert(next);
        let Some(p_l) = p.local() else {
            return err(self.file, span, "an async generator step needs its promise in a local");
        };
        let dest = self.temp(Ty::Num, Repr::Int);
        let next = self.fresh();
        let unwind = self.unwind_target();
        self.terminate(Term::Await {
            promise: Operand::Copy(Place::Local(p_l)),
            dest: Some(Place::Local(dest)),
            ret: next,
            unwind,
        });
        self.start(next);
        Ok((Operand::Copy(Place::Local(p_l)), Operand::Copy(Place::Local(dest))))
    }

    /// `yield* inner`: hand over everything `inner` hands over, one at a time,
    /// and answer what it returns once it is done, as `result` where the
    /// value is read.
    ///
    /// A loop around the inner source rather than a transfer of control. What
    /// the enclosing generator is sent at each of its `yield`s goes on to the
    /// inner one's next step, which is the value a transfer would carry.
    pub(in crate::build) fn yield_delegate(
        &mut self, inner: &'a Expression<'a>, span: Span, result: Option<(Ty, Repr)>,
    ) -> R<Option<Operand>> {
        let (rv, ity, ir) = self.expr(inner)?;
        let subject = self.materialise(rv, ity.clone(), ir);
        self.delegate_to(subject, ity, span, result)
    }

    fn delegate_to(&mut self, subject: Operand, ity: Ty, span: Span, result: Option<(Ty, Repr)>) -> R<Option<Operand>> {
        match ity.inner().clone() {
            Ty::Gen(e, returned, _) => {
                self.delegate_sync(subject.clone(), Arc::unwrap_or_clone(e), SyncIterator::Generator)?;
                result.map(|(ty, repr)| self.generator_result(subject, &returned, &ty, repr)).transpose()
            }
            Ty::Iter(e) => {
                self.delegate_sync(subject, Arc::unwrap_or_clone(e), SyncIterator::Iterator)?;
                result.map(|(ty, repr)| self.undefined_as(&ty, repr)).transpose()
            }
            Ty::AsyncGen(e) => {
                self.delegate_async_generator(subject, Arc::unwrap_or_clone(e), span)?;
                result.map(|(ty, repr)| self.undefined_as(&ty, repr)).transpose()
            }
            Ty::Never => Ok(None),
            Ty::Class(_) | Ty::Iface(_) | Ty::Shape(_) | Ty::Fn(_) if self.a.iterator_of(&ity).is_some() => {
                self.delegate_protocol(subject, &ity, span, result)
            }
            Ty::Unknown => {
                let iterator = self.boxed_iterator(subject)?;
                self.delegate_sync(iterator, Ty::Unknown, SyncIterator::Iterator)?;
                result.map(|(ty, repr)| self.undefined_as(&ty, repr)).transpose()
            }
            _ => {
                self.delegate_snapshot(subject, ity, span)?;
                result.map(|(ty, repr)| self.undefined_as(&ty, repr)).transpose()
            }
        }
    }

    /// `yield*` over a value whose iterator is an object of the program's
    /// own: `[Symbol.iterator]()` once, then `next(received)` until a step is
    /// done, handing each step's `value` over and answering the last one's.
    /// `received` is `undefined` the first time and what the enclosing
    /// generator was sent after that, which is the specification's loop.
    fn delegate_protocol(
        &mut self, subject: Operand, ity: &Ty, span: Span, result: Option<(Ty, Repr)>,
    ) -> R<Option<Operand>> {
        if self.a.is_single_shot_iterable(ity) {
            let elem = self.body.yields.clone().unwrap_or(Ty::Unknown);
            let (rv, t, r) = self.convert(RValue::Use(subject), ity.clone(), Repr::F64, &elem, Repr::F64);
            let handed = self.materialise(rv, t, r);
            self.suspend_yield(handed)?;
            if let Some((ty, repr)) = result {
                let takes = self
                    .a
                    .iteration_protocol(ity)
                    .and_then(|p| match (p.next_rest, p.next_params.first()) {
                        (true, Some(Ty::Array(e))) => Some((**e).clone()),
                        (false, Some(t)) => Some(t.clone()),
                        _ => None,
                    })
                    .unwrap_or(Ty::Unknown);
                let sent = self.take_sent(&takes, Repr::F64)?;
                let (rv, _, _) = self.convert(RValue::Use(sent), takes, Repr::F64, &ty, repr);
                return Ok(Some(self.materialise(rv, ty, repr)));
            }
            return Ok(None);
        }
        let (iterator, ity_iter, _) = self.call_protocol_member(subject, ity, crate::infer::ITERATOR, Vec::new(), span)?;
        if matches!(ity_iter.inner(), Ty::Gen(..) | Ty::Iter(_)) {
            return self.delegate_to(iterator, ity_iter, span, result);
        }
        let Some(p) = self.a.iteration_protocol(ity) else {
            return err(self.file, span, format!("`{ity_iter}` has no `next` that `yield*` can step"));
        };
        let takes = match (p.next_rest, p.next_params.first()) {
            (true, Some(Ty::Array(e))) => Some((**e).clone()),
            (false, Some(t)) => Some(t.clone()),
            _ => None,
        };
        let elem = self.body.yields.clone().unwrap_or(Ty::Unknown);
        let out = result.as_ref().map(|(t, r)| self.temp(t.clone(), *r));
        let (test, going, ended) = (self.fresh(), self.fresh(), self.fresh());
        let undefined = match &takes {
            Some(t) => vec![(self.undefined_as(t, Repr::F64)?, t.clone(), Repr::F64)],
            None => Vec::new(),
        };
        let (first, first_ty, first_repr) = self.call_protocol_member(iterator.clone(), &ity_iter, "next", undefined, span)?;
        let step_ty = first_ty;
        let step = self.temp(step_ty.clone(), first_repr);
        self.emit(StmtKind::Assign(Place::Local(step), RValue::Use(first)));
        self.terminate(Term::Goto(test));
        let step = Operand::Copy(Place::Local(step));

        self.start(test);
        let (done, _, _) = self.dispatch_iter_steps(step.clone(), &step_ty, Ty::Bool, Repr::Int, span, |b, member, finished| {
            Ok(match finished {
                Some(f) => (RValue::Use(Operand::Const(Const::Bool(f))), Ty::Bool, Repr::Int),
                None => {
                    let (rv, t, r) = b.iter_step_field(member, "done", span)?;
                    let held = b.materialise(rv, t.clone(), r);
                    (RValue::Use(b.truthy(held, &t)), Ty::Bool, Repr::Int)
                }
            })
        })?;
        let done = self.into_temp(done, Ty::Bool, Repr::Int);
        self.terminate(Term::If { cond: done, then: ended, else_: going });

        self.start(going);
        let (value, _, _) = self.dispatch_iter_steps(step.clone(), &step_ty, elem.clone(), Repr::F64, span, |b, member, finished| {
            if finished == Some(true) {
                return Ok((RValue::Use(zero_of(&elem, Repr::F64)), elem.clone(), Repr::F64));
            }
            b.iter_step_field(member, "value", span)
        })?;
        let value = self.materialise(value, elem.clone(), Repr::F64);
        let handed = self.coerce(value, elem.clone(), Repr::F64, Repr::F64);
        self.suspend_yield(handed)?;
        let args = match &takes {
            Some(t) => vec![(self.take_sent(t, Repr::F64)?, t.clone(), Repr::F64)],
            None => Vec::new(),
        };
        let (next, next_ty, next_repr) = self.call_protocol_member(iterator, &ity_iter, "next", args, span)?;
        let (rv, _, _) = self.convert(RValue::Use(next), next_ty, next_repr, &step_ty, first_repr);
        let Some(held) = step.local() else { return err(self.file, span, "a step is held in a local") };
        self.emit(StmtKind::Assign(Place::Local(held), rv));
        self.terminate(Term::Goto(test));

        self.start(ended);
        if let (Some(out), Some((ty, repr))) = (out, result) {
            let (value, _, _) = self.dispatch_iter_steps(step, &step_ty, ty.clone(), repr, span, |b, member, finished| {
                if finished == Some(false) {
                    return Ok((RValue::Use(zero_of(&ty, repr)), ty.clone(), repr));
                }
                b.iter_step_field(member, "value", span)
            })?;
            self.emit(StmtKind::Assign(Place::Local(out), value));
            return Ok(Some(Operand::Copy(Place::Local(out))));
        }
        Ok(None)
    }

    /// Whatever a `for...of` would walk by index: an array, and the dense
    /// snapshot the runtime builds for the rest.
    fn delegate_snapshot(&mut self, subject: Operand, ity: Ty, span: Span) -> R<()> {
        let (subject, elem) = match ity.inner().clone() {
            Ty::Array(e) => (subject, Arc::unwrap_or_clone(e)),
            Ty::Set(e) => {
                self.runtime_array(&e, "iterating", span)?;
                let arr = Ty::Array(Arc::clone(&e));
                let rv = self.rt_call(crate::build::lower::collection::set_snapshot(&e), vec![subject], arr.clone(), Repr::F64);
                (self.materialise(rv, arr, Repr::F64), Arc::unwrap_or_clone(e))
            }
            Ty::Str => {
                let arr = Ty::Array(Arc::new(Ty::Str));
                let rv = self.rt_call("ts_str_chars", vec![subject], arr.clone(), Repr::F64);
                (self.materialise(rv, arr, Repr::F64), Ty::Str)
            }
            other => {
                return err(self.file, span, format!("`yield* {other}` is not supported yet in the MIR builder"));
            }
        };
        let Some(base) = subject.local() else {
            return err(self.file, span, "`yield*` needs its subject in a local");
        };
        let idx = self.body.new_temp(Ty::Num, Repr::Int);
        self.emit(StmtKind::Assign(Place::Local(idx), RValue::Use(Operand::Const(Const::Int(0)))));

        let head = self.fresh();
        let body_b = self.fresh();
        let exit = self.fresh();
        self.terminate(Term::Goto(head));

        self.start(head);
        let len = self.into_temp(RValue::Len(subject), Ty::Num, Repr::Int);
        let more = self.into_temp(
            RValue::Binary(BinOp::Lt, Operand::Copy(Place::Local(idx)), len),
            Ty::Bool,
            Repr::Int,
        );
        self.terminate(Term::If { cond: more, then: body_b, else_: exit });

        self.start(body_b);
        let er = self.elem_r(&elem);
        let load = RValue::Load(Place::Index {
            base,
            index: Box::new(Operand::Copy(Place::Local(idx))),
        });
        let v = self.into_temp(load, elem.clone(), er);
        self.hand_over(v, elem, er)?;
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
        Ok(())
    }

    fn delegate_sync(&mut self, subject: Operand, elem: Ty, kind: SyncIterator) -> R<()> {
        let head = self.fresh();
        let body_b = self.fresh();
        let exit = self.fresh();
        self.terminate(Term::Goto(head));

        self.start(head);
        let v = self.sync_iteration_step(subject.clone(), &elem, kind, body_b, exit)?;
        let value = self.yield_operand(v, elem.clone(), Repr::F64);
        let delegate = matches!(kind, SyncIterator::Generator).then_some(Delegate::Sync(subject.clone(), elem));
        self.suspend_yield_from(value, delegate)?;
        // What this generator was sent goes on to the one it delegates to.
        if matches!(kind, SyncIterator::Generator) && !self.body.is_async {
            let call = self.rt_call("ts_gen_forward_sent", vec![subject], Ty::Void, Repr::Int);
            self.emit(StmtKind::Eval(call));
        }
        self.terminate(Term::Goto(head));

        self.start(exit);
        Ok(())
    }

    fn delegate_async_generator(&mut self, subject: Operand, elem: Ty, span: Span) -> R<()> {
        let head = self.fresh();
        let body_b = self.fresh();
        let exit = self.fresh();
        self.terminate(Term::Goto(head));

        self.start(head);
        let (p, bits) = self.agen_step(subject.clone(), &elem, span, "ts_agen_step")?;
        let done = self.into_temp(
            self.rt_call_args("ts_agen_step_done", vec![p.clone()]),
            Ty::Bool,
            Repr::Int,
        );
        self.used_rt.insert("ts_agen_step_done");
        self.terminate(Term::If { cond: done, then: exit, else_: body_b });

        self.start(body_b);
        let v = self.unpack_promise_value(p, bits, &elem, Repr::F64)?;
        let value = self.yield_operand(v, elem.clone(), Repr::F64);
        self.suspend_yield_from(value, Some(Delegate::Async(subject, elem, exit)))?;
        self.terminate(Term::Goto(head));

        self.start(exit);
        Ok(())
    }

    /// One `yield` of an already-evaluated value, as the delegation loops need
    /// it. To the type this generator declares it hands over first, an inner
    /// one's element being its own and not necessarily the same: `yield* ["a"]`
    /// in a `Generator<string | Uint8Array>` hands over a member of the sum.
    /// Then to a double, because that is how a generator carries a value.
    fn hand_over(&mut self, v: Operand, ty: Ty, repr: Repr) -> R<()> {
        let value = self.yield_operand(v, ty, repr);
        self.suspend_yield(value)
    }

    fn yield_operand(&mut self, v: Operand, ty: Ty, repr: Repr) -> Operand {
        let (v, ty, repr) = match self.body.yields.clone() {
            Some(w) => {
                let (rv, t, r) = self.convert(RValue::Use(v), ty, repr, &w, Repr::F64);
                let o = self.materialise(rv, t.clone(), r);
                (o, t, r)
            }
            None => (v, ty, repr),
        };
        self.coerce(v, ty, repr, Repr::F64)
    }

    pub(in crate::build) fn suspend_yield(&mut self, value: Operand) -> R<()> {
        self.suspend_yield_from(value, None)
    }

    fn suspend_yield_from(&mut self, value: Operand, delegate: Option<Delegate>) -> R<()> {
        let next = self.fresh();
        self.terminate(Term::Yield { value, ret: next });
        self.start(next);
        let asynchronous = self.body.is_async;
        let (take_close, throwing, throw_pending) = if asynchronous {
            ("ts_agen_take_close", "ts_agen_throwing", "ts_agen_throw_pending")
        } else {
            ("ts_gen_take_close", "ts_gen_throwing", "ts_gen_throw_pending")
        };
        let call = self.rt_call(take_close, vec![], Ty::Bool, Repr::Int);
        let closing = self.into_temp(call, Ty::Bool, Repr::Int);
        let close = self.fresh();
        let resume = self.fresh();
        self.terminate(Term::If { cond: closing, then: close, else_: resume });
        self.start(close);
        match &delegate {
            Some(Delegate::Sync(subject, elem)) => {
                let call = self.rt_call("ts_gen_close", vec![subject.clone()], Ty::Void, Repr::Int);
                self.emit(StmtKind::Eval(call));
                let call = self.rt_call("ts_gen_done", vec![subject.clone()], Ty::Bool, Repr::Int);
                let done = self.into_temp(call, Ty::Bool, Repr::Int);
                let finish = self.fresh();
                let yielded = self.fresh();
                self.terminate(Term::If { cond: done, then: finish, else_: yielded });
                self.start(yielded);
                let call = self.rt_call("ts_gen_value", vec![subject.clone()], Ty::Num, Repr::Int);
                let bits = self.into_temp(call, Ty::Num, Repr::Int);
                let raw = self.unpack_generator_value(subject.clone(), bits, elem, Repr::F64)?;
                let value = self.yield_operand(raw, elem.clone(), Repr::F64);
                self.terminate(Term::Yield { value, ret: next });
                self.start(finish);
            }
            // The inner one's `return()`, awaited. A `yield` its `finally`
            // reaches is this generator's, and resumes at this `yield` again.
            Some(Delegate::Async(subject, elem, _)) => {
                let args = vec![
                    subject.clone(),
                    Operand::Const(Const::Int(1)),
                    Operand::Const(Const::Int(0)),
                    Operand::Const(Const::ValueOps(Ty::Undef)),
                ];
                let finish = self.fresh();
                self.await_inner_step(args, elem, next, finish)?;
                self.start(finish);
            }
            None => {}
        }
        self.run_cleanups(0)?;
        self.terminate(Term::Return(None));
        self.start(resume);
        // A `throw(e)` throws at this `yield`, or goes on to the
        // generator a `yield*` here is stepping.
        let call = self.rt_call(throwing, vec![], Ty::Bool, Repr::Int);
        let throwing = self.into_temp(call, Ty::Bool, Repr::Int);
        let throw = self.fresh();
        let resumed = self.fresh();
        self.terminate(Term::If { cond: throwing, then: throw, else_: resumed });
        self.start(throw);
        match delegate {
            Some(Delegate::Sync(subject, _)) => {
                let forward = if asynchronous { "ts_agen_forward_throw" } else { "ts_gen_forward_throw" };
                let call = self.rt_call(forward, vec![subject], Ty::Void, Repr::Int);
                self.emit(StmtKind::Eval(call));
                self.terminate(Term::Goto(resumed));
            }
            // The inner one's `throw(e)`, awaited. Its end is the end of the
            // `yield*`, and its value, as a `next()`'s would be, is yielded.
            Some(Delegate::Async(subject, elem, exit)) => {
                let call = self.rt_call("ts_agen_forward_throw_async", vec![subject], Ty::Promise(Arc::new(elem.clone())), Repr::F64);
                self.await_step(call, &elem, next, exit)?;
            }
            None => {
                let call = self.rt_call(throw_pending, vec![], Ty::Void, Repr::Int);
                self.emit(StmtKind::Eval(call));
                self.terminate(Term::Unreachable);
            }
        }
        self.start(resumed);
        Ok(())
    }

    /// Await a request made of an async generator a `yield*` here delegates
    /// to: its end goes to `done`, and its value is yielded as this
    /// generator's own, resuming at `resume`.
    fn await_inner_step(&mut self, args: Vec<Operand>, elem: &Ty, resume: BlockId, done: BlockId) -> R<()> {
        let call = self.rt_call("ts_agen_resume", args, Ty::Promise(Arc::new(elem.clone())), Repr::F64);
        self.await_step(call, elem, resume, done)
    }

    fn await_step(&mut self, call: RValue, elem: &Ty, resume: BlockId, done: BlockId) -> R<()> {
        let pty = Ty::Promise(Arc::new(elem.clone()));
        let p = self.into_temp(call, pty, Repr::F64);
        let Some(p_l) = p.local() else {
            return err(self.file, Span::default(), "an async generator step needs its promise in a local");
        };
        let bits = self.temp(Ty::Num, Repr::Int);
        let after = self.fresh();
        let unwind = self.unwind_target();
        self.terminate(Term::Await {
            promise: Operand::Copy(Place::Local(p_l)),
            dest: Some(Place::Local(bits)),
            ret: after,
            unwind,
        });
        self.start(after);
        let ended = self.into_temp(
            self.rt_call_args("ts_agen_step_done", vec![Operand::Copy(Place::Local(p_l))]),
            Ty::Bool,
            Repr::Int,
        );
        self.used_rt.insert("ts_agen_step_done");
        let yielded = self.fresh();
        self.terminate(Term::If { cond: ended, then: done, else_: yielded });
        self.start(yielded);
        let raw = self.unpack_promise_value(Operand::Copy(Place::Local(p_l)), Operand::Copy(Place::Local(bits)), elem, Repr::F64)?;
        let value = self.yield_operand(raw, elem.clone(), Repr::F64);
        self.terminate(Term::Yield { value, ret: resume });
        Ok(())
    }

    fn for_of(&mut self, s: &'a ForOfStatement<'a>) -> R<()> {
        let ForStatementLeft::VariableDeclaration(decl) = &s.left else {
            return err(self.file, s.span, "this for-of binding is not supported yet in the MIR builder");
        };
        let Some(d) = decl.declarations.first() else {
            return err(self.file, s.span, "for-of without a binding");
        };
        // A table walked in place, whether the loop names it or one of the
        // three views over it. `for await` keeps the snapshot: it suspends
        // inside the walk, and a table another turn mutates meanwhile is a
        // different program from the one node runs.
        if !s.r#await
            && let Some((table, walk)) = crate::api::map::walked(&s.right)
            && let Some(cty) = self.node_ty_opt(table.node_id())
            && matches!(cty.inner(), Ty::Map(..) | Ty::Set(_))
        {
            let (rv, ty, r) = self.expr(table)?;
            let recv = self.materialise(rv, ty, r);
            return self.for_of_walk(s, d, recv, &cty, walk);
        }
        let (rv, subject_ty, sr) = self.expr(&s.right)?;
        let subject_ty = match subject_ty {
            t @ (Ty::StrLit(_) | Ty::StrSet(_)) => t.widen_lits(),
            t => t,
        };
        let subject = self.materialise(rv, subject_ty.clone(), sr);
        // A union of iterables runs the loop its member's own type gets, the
        // body built once per member. Reading every member into one array
        // first missed what the body added to a table or an array it walked,
        // and never finished a generator that does not end.
        if self.a.union_walks.contains(&s.right.node_id()) && matches!(subject_ty.inner(), Ty::Sum(_)) {
            self.dispatch_members(subject, subject_ty.inner(), Ty::Void, Repr::Int, s.span, |b, member, ty| {
                if !matches!(ty.inner(), Ty::Array(e) if **e == Ty::Never) {
                    b.for_of_subject(s, d, member, ty)?;
                }
                Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::Int))
            })?;
            return Ok(());
        }
        self.for_of_subject(s, d, subject, subject_ty)
    }

    fn for_of_subject(
        &mut self,
        s: &'a ForOfStatement<'a>,
        d: &'a VariableDeclarator<'a>,
        subject: Operand,
        subject_ty: Ty,
    ) -> R<()> {
        match subject_ty.inner().clone() {
            Ty::Never => return Ok(()),
            Ty::Set(_) if !s.r#await => return self.for_of_walk(s, d, subject, &subject_ty, Walk::Keys),
            Ty::Map(..) if !s.r#await => return self.for_of_walk(s, d, subject, &subject_ty, Walk::Entries),
            Ty::Gen(e, ..) => return self.for_of_sync(s, d, subject, Arc::unwrap_or_clone(e), SyncIterator::Generator),
            Ty::Iter(e) => return self.for_of_sync(s, d, subject, Arc::unwrap_or_clone(e), SyncIterator::Iterator),
            Ty::Unknown => {
                let iterator = self.boxed_iterator(subject)?;
                let elem = if matches!(subject_ty, Ty::Any) { Ty::Any } else { Ty::Unknown };
                return self.for_of_sync(s, d, iterator, elem, SyncIterator::Iterator);
            }
            Ty::Shape(_) | Ty::Iface(_) | Ty::Fn(_) if self.a.iterator_of(&subject_ty).is_some() => {
                let (iterator, ity_iter, _) =
                    self.call_protocol_member(subject, &subject_ty, crate::infer::ITERATOR, Vec::new(), s.span)?;
                return match ity_iter.inner().clone() {
                    Ty::Gen(e, ..) => self.for_of_sync(s, d, iterator, Arc::unwrap_or_clone(e), SyncIterator::Generator),
                    Ty::Iter(e) => self.for_of_sync(s, d, iterator, Arc::unwrap_or_clone(e), SyncIterator::Iterator),
                    Ty::AsyncGen(e) => self.for_of_async_generator(s, d, iterator, Arc::unwrap_or_clone(e), StepPair::AGEN),
                    Ty::Class(it) => {
                        let elem = self.pattern_target_ty(&d.id).unwrap_or(Ty::Unknown);
                        self.for_of_protocol(s, d, iterator, elem, &it)
                    }
                    _ => self.for_of_protocol_value(s, d, iterator, &ity_iter),
                };
            }
            Ty::FormData(value) => {
                let (rv, ty, repr) = self.formdata_iterator(subject, &Ty::Sum(value), 2, s.span)?;
                let iterator = self.materialise(rv, ty, repr);
                return self.for_of_sync(s, d, iterator, Ty::tuple(vec![Ty::Str, Ty::Sum(value)]), SyncIterator::Iterator);
            }
            _ => {}
        }
        if let Some((step, elem)) = Self::async_steps(&subject_ty) {
            return self.for_of_async_generator(s, d, subject, elem, step);
        }
        // A statement being walked, which `iterate` answers. The row is built
        // here rather than by the runtime, exactly as `get` and `all` build
        // theirs, so a written-out column list is stores at known offsets here
        // too; what `iterate` buys over `all` is that a `break` leaves the
        // rest of the result unread.
        if let Ty::RowIter(row) = subject_ty.inner().clone() {
            return self.for_of_rows(s, d, subject, Arc::unwrap_or_clone(row));
        }
        // A class of the program's own, iterable because it declared an
        // iteration member. Calling that member answers the same state machine
        // a `function*` does, so what follows is the loop a generator already
        // gets and iteration stays one mechanism. `for await` reads the async
        // member where there is one and the sync one otherwise, which is the
        // choice the checker made and typed the binding from.
        if let Ty::Class(cname) = subject_ty.inner().clone() {
            let Some((held, elem, iterator)) =
                self.iteration_method(&subject, &cname, s.r#await)?
            else {
                return err(
                    self.file,
                    s.span,
                    format!("`{cname}` has no `[Symbol.iterator]` to walk it with"),
                );
            };
            if let Ty::Class(it) = &iterator {
                return self.for_of_protocol(s, d, held, elem, it);
            }
            return if matches!(iterator, Ty::AsyncGen(_)) {
                self.for_of_async_generator(s, d, held, elem, StepPair::AGEN)
            } else {
                let kind = if matches!(iterator, Ty::Iter(_)) { SyncIterator::Iterator } else { SyncIterator::Generator };
                self.for_of_sync(s, d, held, elem, kind)
            };
        }
        let (subject, subject_ty) = match subject_ty.inner().clone() {
            Ty::Str => {
                let arr_ty = Ty::Array(Arc::new(Ty::Str));
                let rv = self.rt_call("ts_str_chars", vec![subject], arr_ty.clone(), Repr::F64);
                let v = self.materialise(rv, arr_ty.clone(), Repr::F64);
                (v, arr_ty)
            }
            // A tuple is a fixed set of slots rather than a payload, so it is
            // read out into an array and walked as one. The checker has
            // already established that the positions agree about their type,
            // which is what lets the loop bind one.
            Ty::Tuple(items) => {
                let Some(elem) = items.first().cloned() else {
                    return Ok(());
                };
                if elem == Ty::Never {
                    return Ok(());
                }
                let array = self.tuple_array(&subject, &items, &elem)?;
                (array, Ty::Array(Arc::new(elem)))
            }
            // Iterating a Set yields its elements and a Map its entries, which
            // is the same dense snapshot `values()` and `entries()` build.
            Ty::Set(e) => {
                self.runtime_array(&e, "iterating", s.span)?;
                let helper = crate::build::lower::collection::set_snapshot(&e);
                let arr_ty = Ty::Array(e);
                let rv = self.rt_call(helper, vec![subject], arr_ty.clone(), Repr::F64);
                let v = self.materialise(rv, arr_ty.clone(), Repr::F64);
                (v, arr_ty)
            }
            Ty::Map(k, v) => {
                let pair = Ty::tuple(vec![(*k).clone(), (*v).clone()]);
                let arr_ty = Ty::Array(Arc::new(pair));
                let rv = self.map_entries(subject, &k, &v, s.span)?;
                let val = self.materialise(rv, arr_ty.clone(), Repr::F64);
                (val, arr_ty)
            }
            // Segments walk as the records they hold, which is the same
            // dense snapshot a `Set` gets. Which record it is depends on the
            // granularity, so the shape's counting operations travel as an
            // argument rather than being something the runtime knows.
            Ty::Segments(word) => {
                let name = if word { "WordSegment" } else { "Segment" };
                let Some(elem) = crate::api::record::interned(&self.a.shapes, name) else {
                    return crate::build::err(
                        self.file,
                        s.span,
                        "walking a `Segments` needs the segment record, which this \
                         program never interned",
                    );
                };
                // The record's own operations and not the array's. `inner()`
                // takes an option off a type and leaves an array alone, so
                // asking it here handed `ts_elem_array` to a list of records
                // and each one was released as though it were one: allocated
                // as 32 bytes and freed as 24, which is what `--rc-check`
                // trapped on.
                let ops = crate::build::elem_ops_operand(&elem);
                let arr_ty = Ty::Array(Arc::new(elem));
                let rv = self.rt_call(
                    "ts_intl_segments_all",
                    vec![subject, ops],
                    arr_ty.clone(),
                    Repr::F64,
                );
                let v = self.materialise(rv, arr_ty.clone(), Repr::F64);
                (v, arr_ty)
            }
            Ty::Headers | Ty::SearchParams => {
                let pairs = self.name_value_pairs(subject.clone(), &subject_ty, s.span)?;
                pairs.expect("a type with name and value pairs")
            }
            _ => (subject, subject_ty),
        };
        let elem = match subject_ty.inner().clone() {
            Ty::Array(elem) => (*elem).clone(),
            Ty::TypedArray(p) => p.elem_ty(),
            other => {
                return err(self.file, 
                    s.span,
                    format!("iterating {other} is not supported yet in the MIR builder"),
                )
            }
        };
        if elem == Ty::Never {
            return Ok(());
        }
        self.iterate_array(subject, elem, LoopTarget::Decl(&d.id), &s.body, s.span, s.r#await)
    }

    /// `for...in` enumerates property names. A layout's are known at compile
    /// time, so the loop walks a constant array of strings; an array's are its
    /// indices, which JavaScript hands out as strings rather than numbers.
    fn for_in(&mut self, s: &'a ForInStatement<'a>) -> R<()> {
        let target = match &s.left {
            ForStatementLeft::VariableDeclaration(decl) => {
                let Some(d) = decl.declarations.first() else {
                    return err(self.file, s.span, "for-in without a binding");
                };
                LoopTarget::Decl(&d.id)
            }
            ForStatementLeft::AssignmentTargetIdentifier(id) => LoopTarget::Assign(id),
            _ => {
                return err(self.file, s.span, "this for-in binding is not supported yet in the MIR builder");
            }
        };
        let (rv, ot, or_) = self.expr(&s.right)?;
        if *ot.inner() == Ty::Never {
            return Ok(());
        }
        let subject = self.materialise(rv, ot.clone(), or_);

        if let Ty::Array(_) = ot.inner() {
            return self.for_in_array(subject, target, &s.body, s.span);
        }
        // A record's names are the table's keys, read off the table as the
        // loop goes rather than copied out first: a layout knows its
        // properties at compile time and a record does not.
        if matches!(ot.inner(), Ty::Dict(_)) {
            let table = self.into_temp(RValue::Use(subject), ot.clone(), Repr::F64);
            return self.for_in_walk(table, Operand::Const(Const::Undef), target, &s.body);
        }
        // A layout's names are the ones the value has, in the order it
        // defined them, which is `Object.keys`'s answer. The same helper
        // handles interfaces, unions, and boxed `unknown`/`any` values.
        if matches!(ot.inner(), Ty::Shape(_) | Ty::Iface(_) | Ty::Unknown | Ty::Union(_)) {
            let keys = self.own_keys(&subject, &ot, s.span)?;
            return self.iterate_array(keys, Ty::Str, target, &s.body, s.span, false);
        }
        // A union of records and layouts: whichever member the tag says is
        // there, as the table a record is walked in place through or the
        // names a layout has, and then one loop that asks which it was given.
        if let Ty::Sum(u) = ot.inner() {
            let of = ot.inner().clone();
            let members = self.a.sums[*u as usize].members.clone();
            let table_ty = members.iter().find(|m| matches!(m, Ty::Dict(_))).cloned().unwrap_or(Ty::Dict(Arc::new(Ty::Unknown)));
            let names_ty = Ty::Array(Arc::new(Ty::Str)).opt();
            let table = self.temp(table_ty, Repr::F64);
            let names = self.temp(names_ty, Repr::F64);
            self.emit(StmtKind::Assign(Place::Local(table), RValue::Use(Operand::Const(Const::Undef))));
            self.emit(StmtKind::Assign(Place::Local(names), RValue::Use(Operand::Const(Const::Undef))));
            let join = self.fresh();
            let tag = self.into_temp(RValue::SumTag(subject.clone()), Ty::Num, Repr::Int);
            let mut arms: Vec<(Const, BlockId)> = Vec::new();
            let mut plan: Vec<(BlockId, Ty)> = Vec::new();
            for m in &members {
                let Some((_, t)) = self.a.slot_of(&of, m) else { continue };
                let b = self.fresh();
                arms.push((Const::Int(i64::from(t)), b));
                plan.push((b, m.clone()));
            }
            let default = self.fresh();
            self.terminate(Term::Switch { scrutinee: tag, arms, default });
            let arr_ty = Ty::Array(Arc::new(Ty::Str));
            for (b, m) in plan {
                self.start(b);
                let read = self.sum_get(&of, &m, subject.clone());
                let held = self.into_temp(read, m.clone(), Repr::F64);
                match &m {
                    Ty::Dict(_) => self.emit(StmtKind::Assign(Place::Local(table), RValue::Use(held))),
                    Ty::Shape(_) | Ty::Iface(_) => {
                        let list = self.own_keys(&held, &m, s.span)?;
                        self.emit(StmtKind::Assign(Place::Local(names), RValue::Use(list)));
                    }
                    _ => {
                        let written = self.enum_names(&m, s.span)?;
                        let items = written.iter().map(|n| Operand::Const(Const::Str(self.intern(n)))).collect();
                        let rv = RValue::Array { elem: Ty::Str, elem_repr: Repr::F64, items, on_stack: false };
                        let list = self.into_temp(rv, arr_ty.clone(), Repr::F64);
                        self.emit(StmtKind::Assign(Place::Local(names), RValue::Use(list)));
                    }
                }
                self.terminate(Term::Goto(join));
            }
            self.start(default);
            let invalid = self.rt_call("ts_unknown_cast", vec![], Ty::Void, Repr::Int);
            self.emit(StmtKind::Eval(invalid));
            self.terminate(Term::Unreachable);
            self.start(join);
            return self.for_in_walk(
                Operand::Copy(Place::Local(table)),
                Operand::Copy(Place::Local(names)),
                target,
                &s.body,
            );
        }
        let names = self.enum_names(ot.inner(), s.span)?;
        let arr_ty = Ty::Array(Arc::new(Ty::Str));
        let array = |b: &mut Self, names: &[String]| {
            let items = names.iter().map(|n| Operand::Const(Const::Str(b.intern(n)))).collect();
            RValue::Array { elem: Ty::Str, elem_repr: Repr::F64, items, on_stack: false }
        };
        let rv = array(self, &names);
        let keys = self.into_temp(rv, arr_ty, Repr::F64);
        self.iterate_array(keys, Ty::Str, target, &s.body, s.span, false)
    }

    /// The property names of a class's instance, in the order JavaScript
    /// enumerates them, or why that order is not something the class decides.
    fn enum_names(&self, ty: &Ty, span: Span) -> R<Vec<String>> {
        let (fields, keys) = match ty {
            // A class declares its properties once and in one order, and a
            // base class's come first because that is the order the
            // constructors assign them in.
            Ty::Class(c) => {
                let Some(ci) = self.a.classes.get(c) else {
                    return err(self.file, span, format!("unknown class `{c}`"));
                };
                // A `#private` field is not a property, so nothing enumerates
                // it. The mangled name is what keeps the two apart.
                let keys: Vec<String> = ci
                    .fields
                    .iter()
                    .map(|f| f.name.clone())
                    .filter(|n| !n.starts_with('#'))
                    .collect();
                (&ci.fields, keys)
            }
            other => {
                return err(self.file, span, format!("`{other}` has no property names to enumerate"))
            }
        };
        // An optional property is in the layout whether or not it was ever
        // written, and JavaScript only lists the ones that were.
        if !self.graph.unit(self.file).program.source_type.is_javascript()
            && let Some(f) = fields.iter().find(|f| f.ty.nullish().is_some_and(|n| n.undef))
        {
            return err(
                self.file,
                span,
                format!(
                    "`{}` is optional, so whether it is a property is not something the layout records",
                    f.name
                ),
            );
        }
        Ok(keys)
    }

    /// `for (const k in a)` over an array hands out `"0"`, `"1"`, and so on.
    fn for_in_array(
        &mut self,
        subject: Operand,
        binding: LoopTarget<'a>,
        body: &'a Statement<'a>,
        span: Span,
    ) -> R<()> {
        let decl_local = match binding {
            LoopTarget::Decl(BindingPattern::BindingIdentifier(id)) => {
                let Some(sym) = self.sym_of(id) else { return Ok(()) };
                let item = self.body.new_local(Ty::Str, Repr::F64, Some(id.name.to_string()));
                self.vars.insert(sym, item);
                Some(item)
            }
            LoopTarget::Assign(_) => None,
            _ => {
                return err(self.file, span, "this for-in binding is not supported yet in the MIR builder");
            }
        };

        let idx = self.body.new_temp(Ty::Num, Repr::Int);
        self.emit(StmtKind::Assign(
            Place::Local(idx),
            RValue::Use(Operand::Const(Const::Int(0))),
        ));
        let head = self.fresh();
        let body_b = self.fresh();
        let step_b = self.fresh();
        let exit = self.fresh();
        self.terminate(Term::Goto(head));

        self.start(head);
        let len = self.into_temp(RValue::Len(subject), Ty::Num, Repr::Int);
        let more = self.into_temp(
            RValue::Binary(BinOp::Lt, Operand::Copy(Place::Local(idx)), len),
            Ty::Bool,
            Repr::Int,
        );
        self.terminate(Term::If { cond: more, then: body_b, else_: exit });

        self.push_loop(step_b, exit);
        self.start(body_b);
        let text =
            self.to_string_op(Operand::Copy(Place::Local(idx)), &Ty::Num, Repr::Int, span)?;
        if let Some(item) = decl_local {
            self.emit(StmtKind::Assign(Place::Local(item), RValue::Use(text)));
        } else if let LoopTarget::Assign(id) = binding {
            let (place, vt, vr) = self.ident_place(id)?;
            let (conv, _, _) = self.convert(RValue::Use(text), Ty::Str, Repr::F64, &vt, vr);
            self.emit(StmtKind::Assign(place, conv));
        }
        self.stmt(body)?;
        self.terminate(Term::Goto(step_b));
        self.pop_loop();

        self.start(step_b);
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
        Ok(())
    }

    /// The loop both `for...of` and `for...in` reduce to: walk a dense array
    /// by index, binding one element per turn.
    fn iterate_array(
        &mut self,
        subject: Operand,
        elem: Ty,
        binding: LoopTarget<'a>,
        loop_body: &'a Statement<'a>,
        span: Span,
        awaited: bool,
    ) -> R<()> {
        let s_span = span;
        // A plain name is bound once and reassigned each turn; a pattern is
        // taken apart inside the body, where the element it destructures has
        // already been read.
        let bound = match binding {
            LoopTarget::Decl(BindingPattern::BindingIdentifier(id)) => {
                let Some(sym) = self.sym_of(id) else { return Ok(()) };
                let var_ty = match self.var_ty(sym) {
                    Ty::Void => elem.clone(),
                    t => t,
                };
                let var_repr = self.var_repr(sym);
                let l = self.body.new_local(var_ty.clone(), var_repr, Some(id.name.to_string()));
                self.vars.insert(sym, l);
                Some((l, var_ty, var_repr))
            }
            _ => None,
        };

        let idx = self.body.new_temp(Ty::Num, Repr::Int);
        self.emit(StmtKind::Assign(
            Place::Local(idx),
            RValue::Use(Operand::Const(Const::Int(0))),
        ));

        let head = self.fresh();
        let body_b = self.fresh();
        let step_b = self.fresh();
        let exit = self.fresh();
        self.terminate(Term::Goto(head));

        self.start(head);
        let len = self.into_temp(RValue::Len(subject.clone()), Ty::Num, Repr::Int);
        let more = self.into_temp(
            RValue::Binary(BinOp::Lt, Operand::Copy(Place::Local(idx)), len),
            Ty::Bool,
            Repr::Int,
        );
        self.terminate(Term::If { cond: more, then: body_b, else_: exit });

        self.push_loop(step_b, exit);
        self.start(body_b);
        let Some(base) = subject.local() else {
            return err(self.file, s_span, "iterating this expression is not supported yet in the MIR builder");
        };
        let load = RValue::Load(Place::Index {
            base,
            index: Box::new(Operand::Copy(Place::Local(idx))),
        });
        // A typed array's element arrives in the representation its width asks
        // for, whatever the whole program settled on for a `number` element
        // elsewhere. That is an integer for every integer width, a double for
        // the two float ones, and a counted object the load has to build for
        // the `BigInt64Array` pair.
        let (load, got, er) = match self.body.locals[base as usize].ty.inner() {
            Ty::TypedArray(p) => {
                let p = *p;
                self.elem_after_load(p, load)
            }
            _ => {
                let got = if elem.is_num() { Ty::Num } else { elem };
                let er = self.elem_r(&got);
                (load, got, er)
            }
        };
        let (load, got, er) = if awaited {
            // `for await` waits on each element in turn. The suspension is
            // inside the loop, so a body that parks here comes back to the
            // same turn, with the index in the frame like any other local
            // live across an `await`. Handing the element to `ts_await_ready`
            // unwrapped read a double as a promise, so a `number[]` did not
            // verify and a `string[]` walked off a header that was never there.
            let v = self.materialise(load, got.clone(), er);
            self.await_sync_element(v, got, er)?
        } else {
            (load, got, er)
        };
        match &bound {
            Some((item, var_ty, var_repr)) => {
                let (conv, _, _) = self.convert(load, got, er, var_ty, *var_repr);
                self.emit(StmtKind::Assign(Place::Local(*item), conv));
            }
            None => match binding {
                LoopTarget::Decl(pat) => {
                    let v = self.into_temp(load, got.clone(), er);
                    self.bind_pattern(pat, v, &got, er)?;
                }
                LoopTarget::Assign(id) => {
                    let (place, vt, vr) = self.ident_place(id)?;
                    let (conv, _, _) = self.convert(load, got, er, &vt, vr);
                    self.emit(StmtKind::Assign(place, conv));
                }
            },
        }
        self.stmt(loop_body)?;
        self.terminate(Term::Goto(step_b));
        self.pop_loop();

        self.start(step_b);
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
        Ok(())
    }

    /// `switch` falls through, so each clause's body flows into the next
    /// unless it breaks. The tests run first, in source order, and the bodies
    /// are chained afterwards.
    fn switch_stmt(&mut self, s: &'a SwitchStatement<'a>) -> R<()> {
        let (rv, dty, dr) = self.expr(&s.discriminant)?;
        let subject = self.materialise(rv, dty.clone(), dr);

        let exit = self.fresh();
        let bodies: Vec<BlockId> = s.cases.iter().map(|_| self.fresh()).collect();
        let mut default_target = exit;

        // Tests first: a chain of comparisons ending at the default.
        for (i, case) in s.cases.iter().enumerate() {
            let Some(test) = &case.test else {
                default_target = bodies[i];
                continue;
            };
            let (trv, tt, tr) = self.expr_as(test, &dty, dr)?;
            let tv = self.materialise(trv, tt.clone(), tr);
            // A tagged value is a cell, and two cells holding one number are
            // two cells: compared as bits, a `case 0` over a `number | string`
            // never matched. What `===` asks of them is what is asked here.
            let same = if self.a.tagged_members(dty.inner()).is_some() {
                self.sum_eq_call(subject.clone(), &dty, tv, &tt, false)
            } else if dty.inner() == &Ty::Str && tt.inner() == &Ty::Str {
                // Strings by content, as `===` compares them. Compared as
                // pointers, only a subject that was itself a literal ever
                // matched: `switch (s.slice(0, 3))` fell through every case.
                self.rt_call("ts_str_eq", vec![subject.clone(), tv], Ty::Bool, Repr::Int)
            } else {
                RValue::Binary(BinOp::Eq, subject.clone(), tv)
            };
            let hit = self.into_temp(same, Ty::Bool, Repr::Int);
            let next = self.fresh();
            self.terminate(Term::If { cond: hit, then: bodies[i], else_: next });
            self.start(next);
        }
        self.terminate(Term::Goto(default_target));

        // Bodies second, each falling into the one after it.
        self.loops.push(LoopTargets { brk: exit, cont: None, finally_depth: self.cleanups.len() });
        for (i, case) in s.cases.iter().enumerate() {
            self.start(bodies[i]);
            self.scoped(&case.consequent)?;
            let fallthrough = bodies.get(i + 1).copied().unwrap_or(exit);
            self.terminate(Term::Goto(fallthrough));
        }
        self.loops.pop();

        self.start(exit);
        Ok(())
    }

    fn return_stmt(&mut self, s: &'a ReturnStatement<'a>) -> R<()> {
        // The value is computed before the cleanups run, because a finally can
        // see and change the state the expression read.
        let val = match &s.argument {
            // A bare `return` answers `undefined`, which a body that answers
            // something has to hand back as its own type: returning nothing
            // from it left the caller reading a value no path wrote.
            None if self.body.ret.0 != Ty::Void => {
                let (ty, repr) = self.body.ret.clone();
                let (rv, t, r) = self.convert(RValue::Use(Operand::Const(Const::Undef)), Ty::Undef, Repr::F64, &ty, repr);
                Some(self.owned(rv, t, r))
            }
            None => None,
            Some(e) if self.adopts_return(e) => return self.return_adopting(e),
            // `return log(x)` out of a void body: the call runs and the body
            // answers nothing, which is what the checker let through.
            Some(e) if self.body.ret.0 == Ty::Void => {
                let (rv, t, r) = self.expr(e)?;
                let _ = self.into_temp(rv, t, r);
                None
            }
            Some(e) => {
                let (ty, repr) = self.body.ret.clone();
                self.json_answering = self.json_replacer_body;
                let answer = self.expr_as(e, &ty, repr);
                self.json_answering = false;
                let (rv, t, r) = answer?;
                Some(self.owned(rv, t, r))
            }
        };
        self.run_cleanups(0)?;
        self.terminate(Term::Return(val));
        self.stop();
        Ok(())
    }

    /// Whether an `async` body returns a promise here, which the promise its
    /// caller holds adopts.
    pub(in crate::build) fn adopts_return(&self, e: &'a Expression<'a>) -> bool {
        self.body.is_async
            && !self.body.is_generator
            && !matches!(self.body.ret.0.inner(), Ty::Promise(_))
            && match self.node_ty_opt(e.node_id()) {
                Some(Ty::Promise(_)) => true,
                // A promise or a value, `Response | Promise<Response>`, which
                // the tag says which of when it is returned.
                Some(t @ Ty::Sum(_)) => {
                    self.a.tagged_members(&t).is_some_and(|ms| ms.iter().any(|m| matches!(m, Ty::Promise(_))))
                }
                _ => false,
            }
    }

    /// `return promise` out of an `async` body.
    ///
    /// The body is left first, its `finally` blocks run, and only then is
    /// the promise waited on: nothing in the body catches its rejection, and
    /// a `finally` runs before it settles, as in node. Resolving a promise
    /// with a promise costs node a job that calls `then` on it and the
    /// reaction that job registers, so the caller's promise settles a turn
    /// later than a `return await` would settle it.
    pub(in crate::build) fn return_adopting(&mut self, e: &'a Expression<'a>) -> R<()> {
        let (ty, repr) = self.body.ret.clone();
        let (rv, held, r) = self.expr(e)?;
        if let Ty::Sum(_) = held.inner() {
            return self.return_adopting_member(rv, held, r, e.span());
        }
        let Ty::Promise(settles) = held.clone() else {
            return err(self.file, e.span(), "this `return` adopts a promise, and its value is not one");
        };
        let promise = self.owned(rv, held, r);
        self.run_cleanups(0)?;
        let handlers = std::mem::take(&mut self.unwind);
        self.await_turn();
        let bits = self.body.new_temp(Ty::Num, Repr::Int);
        let joined = self.fresh();
        let unwind = self.unwind_target();
        self.terminate(Term::Await { promise: promise.clone(), dest: Some(Place::Local(bits)), ret: joined, unwind });
        self.start(joined);
        let answer = if ty == Ty::Void {
            None
        } else {
            let settled = self.unpack_promise_value(promise, Operand::Copy(Place::Local(bits)), &settles, Repr::F64);
            match settled {
                Ok(value) => {
                    let (rv, t, r) = self.convert(RValue::Use(value), (*settles).clone(), Repr::F64, &ty, repr);
                    Some(self.materialise(rv, t, r))
                }
                Err(error) => {
                    self.unwind = handlers;
                    return Err(error);
                }
            }
        };
        self.unwind = handlers;
        self.terminate(Term::Return(answer));
        self.stop();
        Ok(())
    }

    /// `return x` out of an `async` body where `x` may be a promise or a
    /// value: a promise is waited on after the body has left, as one returned
    /// alone is, and anything else is the answer as it stands.
    fn return_adopting_member(&mut self, rv: RValue, held: Ty, r: Repr, span: Span) -> R<()> {
        let (ty, repr) = self.body.ret.clone();
        let value = self.owned(rv, held.clone(), r);
        self.run_cleanups(0)?;
        let handlers = std::mem::take(&mut self.unwind);
        let of = held.inner().clone();
        let built = self.dispatch_members(value, &of, Ty::Void, Repr::Int, span, |b, member_value, member| {
            let answer = match &member {
                Ty::Promise(settles) => {
                    b.await_turn();
                    let bits = b.body.new_temp(Ty::Num, Repr::Int);
                    let joined = b.fresh();
                    let unwind = b.unwind_target();
                    b.terminate(Term::Await { promise: member_value.clone(), dest: Some(Place::Local(bits)), ret: joined, unwind });
                    b.start(joined);
                    if ty == Ty::Void {
                        None
                    } else {
                        let settled = b.unpack_promise_value(member_value, Operand::Copy(Place::Local(bits)), settles, Repr::F64)?;
                        let (rv, t, r) = b.convert(RValue::Use(settled), (**settles).clone(), Repr::F64, &ty, repr);
                        Some(b.materialise(rv, t, r))
                    }
                }
                other if ty == Ty::Void => {
                    let _ = other;
                    None
                }
                other => {
                    let (rv, t, r) = b.convert(RValue::Use(member_value), other.clone(), Repr::F64, &ty, repr);
                    Some(b.materialise(rv, t, r))
                }
            };
            b.terminate(Term::Return(answer));
            let after = b.fresh();
            b.start(after);
            Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::Int))
        });
        self.unwind = handlers;
        built?;
        self.terminate(Term::Unreachable);
        self.stop();
        Ok(())
    }

    fn break_stmt(&mut self, s: &'a BreakStatement<'a>) -> R<()> {
        let target = match &s.label {
            Some(l) => self.labels.get(l.name.as_str()).cloned(),
            None => self.loops.last().cloned(),
        };
        let Some(t) = target else {
            return err(self.file, s.span, "break outside a loop or switch");
        };
        self.run_cleanups(t.finally_depth)?;
        self.terminate(Term::Goto(t.brk));
        self.stop();
        Ok(())
    }

    fn continue_stmt(&mut self, s: &'a ContinueStatement<'a>) -> R<()> {
        // The innermost loop rather than the innermost target: a `switch` is
        // something to break out of and nothing to continue, so a `continue`
        // in one of its cases is the enclosing loop's.
        let target = match &s.label {
            Some(l) => self.labels.get(l.name.as_str()).cloned(),
            None => self.loops.iter().rev().find(|t| t.cont.is_some()).cloned(),
        };
        let Some(t) = target.and_then(|t| t.cont.map(|c| (c, t.finally_depth))) else {
            return err(self.file, s.span, "continue outside a loop");
        };
        self.run_cleanups(t.1)?;
        self.terminate(Term::Goto(t.0));
        self.stop();
        Ok(())
    }

    /// Run everything owed above `depth`, innermost first.
    pub(in crate::build) fn run_cleanups(&mut self, depth: usize) -> R<()> {
        for i in (depth..self.cleanups.len()).rev() {
            match self.cleanups[i].clone() {
                Cleanup::Finally { block, unwind_depth } => {
                    let pending = self.cleanups.split_off(i);
                    let handlers = self.unwind.split_off(unwind_depth);
                    let built = self.scoped(&block.body);
                    self.unwind.extend(handlers);
                    self.cleanups.extend(pending);
                    built?;
                }
                Cleanup::Iterator { value, close } => {
                    let call = self.rt_call(close, vec![value], Ty::Void, Repr::Int);
                    self.emit(StmtKind::Eval(call));
                }
                Cleanup::Return { value, class } => self.protocol_return(&value, &class)?,
                Cleanup::Generator { value } => self.generator_return(value)?,
                // A `return`, a `break` or a `continue` leaves the scope the
                // same way falling off the end does, so it owes the same
                // disposal. Nothing is in flight on this path, so a disposal
                // that throws is the error the scope leaves with.
                Cleanup::Dispose { local, ty, unwind_depth } => {
                    let handlers = self.unwind.split_off(unwind_depth);
                    let built = self.dispose_sequence(local, &ty, false);
                    self.unwind.extend(handlers);
                    built?;
                }
            }
        }
        Ok(())
    }

    fn push_loop(&mut self, cont: BlockId, brk: BlockId) {
        let t = LoopTargets { brk, cont: Some(cont), finally_depth: self.cleanups.len() };
        if let Some(name) = self.pending_label.take() {
            self.labels.insert(name, t.clone());
        }
        self.loops.push(t);
    }

    fn pop_loop(&mut self) {
        self.loops.pop();
    }
}

/// Whether a statement is a `using` declaration, which is the one kind that
/// opens a scope over what follows it.
pub(in crate::build) fn is_using(st: &Statement<'_>) -> bool {
    matches!(st, Statement::VariableDeclaration(d) if d.kind == VariableDeclarationKind::Using)
}

/// Whether a block may suspend as it runs, at an `await`, a `yield` or the
/// steps of a `for await` or an `await using`. A function inside it suspends
/// on its own stack and does not count.
fn suspends_in(block: &BlockStatement<'_>) -> bool {
    use oxc_ast_visit::Visit;
    struct Finder(bool);
    impl<'a> Visit<'a> for Finder {
        fn visit_await_expression(&mut self, _: &AwaitExpression<'a>) {
            self.0 = true;
        }
        fn visit_yield_expression(&mut self, _: &YieldExpression<'a>) {
            self.0 = true;
        }
        fn visit_for_of_statement(&mut self, it: &ForOfStatement<'a>) {
            self.0 |= it.r#await;
            oxc_ast_visit::walk::walk_for_of_statement(self, it);
        }
        fn visit_variable_declaration(&mut self, it: &VariableDeclaration<'a>) {
            self.0 |= it.kind == VariableDeclarationKind::AwaitUsing;
            oxc_ast_visit::walk::walk_variable_declaration(self, it);
        }
        fn visit_function(&mut self, _: &Function<'a>, _: oxc_syntax::scope::ScopeFlags) {}
        fn visit_arrow_function_expression(&mut self, _: &ArrowFunctionExpression<'a>) {}
    }
    let mut f = Finder(false);
    f.visit_block_statement(block);
    f.0
}
