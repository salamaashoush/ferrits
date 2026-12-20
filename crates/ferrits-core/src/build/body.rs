//! The bodies a program compiles to: its top level, its functions, its classes
//! and the constructors and methods on them.

use std::sync::Arc;
use super::*;

/// One pass over the program that answers the bodies it built.
type Stage<'a> = fn(&mut Builder<'a>) -> R<Vec<Body>>;

/// A top-level `const` / `export const` declaration in a `"sideEffects": false`
/// package whose MIR body is lowered on demand during `settle_live_witnesses`
/// only once live code reads one of its module globals.
struct PendingLazyInit {
    name: String,
    file: FileId,
    stmt_idx: usize,
    globals: Vec<String>,
    body_idx: Option<usize>,
}

#[derive(Default)]
struct PendingLazyState {
    /// For each split `"sideEffects": false` file already processed, the
    /// source-ordered list of init bodies (`ts.init.file.<f>.<k>` and
    /// `ts.init.g.<f>.<idx>`) called by `main` / `worker.N`.
    file_calls: HashMap<FileId, Vec<String>>,
    /// Deferred per-statement initialisers awaiting demand in `settle_live_witnesses`.
    pending: Vec<PendingLazyInit>,
}

fn walk_binding_idents<'b>(pat: &'b BindingPattern<'b>, out: &mut Vec<&'b BindingIdentifier<'b>>) {
    match pat {
        BindingPattern::BindingIdentifier(id) => out.push(id),
        BindingPattern::ObjectPattern(o) => {
            for p in &o.properties {
                walk_binding_idents(&p.value, out);
            }
            if let Some(r) = &o.rest {
                walk_binding_idents(&r.argument, out);
            }
        }
        BindingPattern::ArrayPattern(a) => {
            for el in a.elements.iter().flatten() {
                walk_binding_idents(el, out);
            }
            if let Some(r) = &a.rest {
                walk_binding_idents(&r.argument, out);
            }
        }
        BindingPattern::AssignmentPattern(a) => walk_binding_idents(&a.left, out),
    }
}

fn walk_hoisted_vars_in<'b>(stmts: &'b [Statement<'b>], out: &mut Vec<&'b VariableDeclaration<'b>>) {
    for s in stmts {
        match s {
            Statement::VariableDeclaration(d) if d.kind == VariableDeclarationKind::Var => out.push(d),
            Statement::BlockStatement(b) => walk_hoisted_vars_in(&b.body, out),
            Statement::IfStatement(i) => {
                walk_hoisted_vars_in(std::slice::from_ref(&i.consequent), out);
                if let Some(alt) = &i.alternate {
                    walk_hoisted_vars_in(std::slice::from_ref(alt), out);
                }
            }
            Statement::ForStatement(fs) => {
                if let Some(oxc_ast::ast::ForStatementInit::VariableDeclaration(d)) = &fs.init
                    && d.kind == VariableDeclarationKind::Var
                {
                    out.push(d);
                }
                walk_hoisted_vars_in(std::slice::from_ref(&fs.body), out);
            }
            Statement::ForInStatement(fi) => {
                if let oxc_ast::ast::ForStatementLeft::VariableDeclaration(d) = &fi.left
                    && d.kind == VariableDeclarationKind::Var
                {
                    out.push(d);
                }
                walk_hoisted_vars_in(std::slice::from_ref(&fi.body), out);
            }
            Statement::ForOfStatement(fo) => {
                if let oxc_ast::ast::ForStatementLeft::VariableDeclaration(d) = &fo.left
                    && d.kind == VariableDeclarationKind::Var
                {
                    out.push(d);
                }
                walk_hoisted_vars_in(std::slice::from_ref(&fo.body), out);
            }
            Statement::WhileStatement(w) => walk_hoisted_vars_in(std::slice::from_ref(&w.body), out),
            Statement::DoWhileStatement(dw) => walk_hoisted_vars_in(std::slice::from_ref(&dw.body), out),
            Statement::TryStatement(t) => {
                walk_hoisted_vars_in(&t.block.body, out);
                if let Some(h) = &t.handler {
                    walk_hoisted_vars_in(&h.body.body, out);
                }
                if let Some(fin) = &t.finalizer {
                    walk_hoisted_vars_in(&fin.body, out);
                }
            }
            Statement::SwitchStatement(sw) => {
                for c in &sw.cases {
                    walk_hoisted_vars_in(&c.consequent, out);
                }
            }
            Statement::LabeledStatement(l) => walk_hoisted_vars_in(std::slice::from_ref(&l.body), out),
            _ => {}
        }
    }
}

/// Whether `expr` evaluates a `ClassExpression` directly during top-level
/// initialisation (classes inside nested functions/arrows run only when called).
fn expr_contains_class(expr: &Expression<'_>) -> bool {
    use oxc_ast_visit::Visit;
    struct Finder(bool);
    impl<'a> Visit<'a> for Finder {
        fn visit_class(&mut self, _: &Class<'a>) {
            self.0 = true;
        }
        fn visit_function(&mut self, _: &Function<'a>, _: oxc_syntax::scope::ScopeFlags) {}
        fn visit_arrow_function_expression(&mut self, _: &ArrowFunctionExpression<'a>) {}
    }
    let mut f = Finder(false);
    f.visit_expression(expr);
    f.0
}

fn is_noop_top_item(top: &crate::loader::Top<'_>) -> bool {
    if let Some((class, _)) = top.as_class() {
        return class.declare;
    }
    let Some(stmt) = top.as_stmt() else { return true };
    matches!(
        stmt,
        Statement::ImportDeclaration(_)
            | Statement::ExportNamedDeclaration(_)
            | Statement::ExportFromDeclaration(_)
            | Statement::ExportAllDeclaration(_)
            | Statement::ExportDefaultDeclaration(_)
            | Statement::TSTypeAliasDeclaration(_)
            | Statement::TSInterfaceDeclaration(_)
            | Statement::TSEnumDeclaration(_)
            | Statement::TSExternalModuleDeclaration(_)
    ) || matches!(stmt, Statement::TSNamespaceDeclaration(m) if crate::loader::namespace_is_erased(m))
        || matches!(stmt, Statement::TSGlobalDeclaration(g) if g.declare)
}

impl<'a> Builder<'a> {
    /// Build the module's top level as a body named `main`.
    /// A top-level binding that no function reads can live in main's frame,
    /// where it stays in a register. One that a function does read has to be a
    /// module global, because the function has no other way to reach it.
    pub fn declare_globals(&mut self) {
        // The synthesised `Error` constructor stores its own name, and a
        // constructor written out in the emitter cannot intern a literal. So
        // the string is put where every other one goes, here, and the emitter
        // finds it by value.
        if self.a.builtin_error {
            self.intern("Error");
            self.intern("");
            for sub in self.a.synth_errors.clone() {
                self.intern(&sub);
            }
        }
        for f in self.code_files() {
            self.file = f;
            let lazy_pkg = self.is_lazy_side_effect_free_pkg(f);
            let lazy_lib = self.is_pure_node_lib(f) || lazy_pkg;
            let body = &self.graph.unit(f).program.body;
            let register_binding = |me: &mut Self, id: &'a BindingIdentifier<'a>, literal_init: Option<&'a Expression<'a>>| {
                let Some(sym) = me.sym_of(id) else { return };
                let exported = lazy_lib
                    && me.a.exports.get(f as usize).is_some_and(|e| e.values().any(|ex| ex.var == Some(sym)));
                if (!me.a.captured.contains(&sym) && !exported && !lazy_pkg) || me.globals.contains_key(&sym) {
                    return;
                }
                if let Some(init) = literal_init
                    && me.constant_expression(init)
                {
                    me.literal_consts.insert(sym, init);
                }
                let ty = me.var_ty(sym);
                let repr = me.var_repr(sym);
                if ty.ll_repr(repr) == "void" {
                    return;
                }
                let name = me.unique_global(id.name.as_str());
                // A binding in a file a worker evaluates belongs to the
                // thread running it: two workers on one file have two,
                // and one start-up evaluates as well is a third.
                if me.graph.per_thread.contains(&f) {
                    me.worker_globals.insert(name.clone(), (ty.clone(), repr));
                }
                me.globals.insert(sym, (name, ty, repr));
            };
            for stmt in crate::loader::top_level(body) {
                let Some(Statement::VariableDeclaration(decl)) = stmt.as_stmt() else { continue };
                for d in &decl.declarations {
                    if let BindingPattern::BindingIdentifier(id) = &d.id {
                        let lit = (decl.kind == VariableDeclarationKind::Const).then_some(d.init.as_ref()).flatten();
                        register_binding(self, id, lit);
                    } else {
                        let mut idents = Vec::new();
                        walk_binding_idents(&d.id, &mut idents);
                        for id in idents {
                            register_binding(self, id, None);
                        }
                    }
                }
            }
            let mut hoisted = Vec::new();
            walk_hoisted_vars_in(body, &mut hoisted);
            for decl in hoisted {
                for d in &decl.declarations {
                    let mut idents = Vec::new();
                    walk_binding_idents(&d.id, &mut idents);
                    for id in idents {
                        register_binding(self, id, None);
                    }
                }
            }
        }
        // A global the program declared is a property of the global object,
        // and a worker has a global object of its own.
        if !self.graph.per_thread.is_empty() {
            for g in self.a.ext_globals.values() {
                self.worker_globals.insert(g.slot.clone(), (g.ty.clone(), g.repr));
            }
        }
    }

    /// Every static field of a class evaluated once, as a module global. A
    /// static is one variable the class owns, so a subclass reading it reads
    /// the same one. A class evaluated where its function runs keeps its own
    /// on each constructor it makes.
    pub fn declare_statics(&mut self) {
        // Which classes the files a worker evaluates declared, so their
        // statics are per thread for the same reason their module bindings
        // are: each thread running the file wants its own.
        let mut worker_classes: HashSet<String> = HashSet::default();
        for f in self.code_files() {
            if !self.graph.per_thread.contains(&f) {
                continue;
            }
            let body = &self.graph.unit(f).program.body;
            for stmt in crate::loader::top_level(body) {
                if let Some((class, name)) = stmt.as_class()
                    && !class.declare
                    && let Some(key) = self.a.class_scope.get(f as usize).and_then(|scope| scope.get(name))
                {
                    worker_classes.insert(key.clone());
                }
            }
        }
        // An instantiation of a generic one is a class of its own, keyed
        // apart from the declaration: `EventEmitter<Record<string, any>>`'s
        // `errorMonitor` is one slot per thread as `EventEmitter`'s would be.
        for instance in &self.a.class_instances {
            if self.graph.per_thread.contains(&instance.file) {
                worker_classes.insert(instance.key.clone());
            }
        }
        for name in &self.a.class_order {
            let Some(ci) = self.a.classes.get(name) else { continue };
            if let Some(local) = self.a.class_closures.get(name)
                && local.global
            {
                let global = Self::constructor_global(name);
                if self.graph.per_thread.contains(&local.file) {
                    let ty = Ty::Fn(Arc::new(ci.constructor_type()));
                    self.worker_globals.insert(global.clone(), (ty, Repr::F64));
                }
                self.static_globals.insert(global, ("ptr", Ty::Fn(Arc::new(ci.constructor_type()))));
            }
            let on_value = self.a.statics_on_value(name);
            for f in ci.statics.iter().filter(|_| !on_value) {
                let g = Analysis::static_global(name, &f.name);
                if worker_classes.contains(name) {
                    self.worker_globals.insert(g.clone(), (f.ty.clone(), f.repr));
                }
                self.static_globals.insert(g.clone(), (f.ty.ll_repr(f.repr), f.ty.clone()));
            }
            for f in &ci.proto {
                let g = Analysis::proto_global(name, &f.name);
                if worker_classes.contains(name) {
                    self.worker_globals.insert(g.clone(), (f.ty.clone(), f.repr));
                }
                self.static_globals.insert(g.clone(), (f.ty.ll_repr(f.repr), f.ty.clone()));
            }
        }
        for overrides in self.a.proto_method_overrides.values() {
            for (target, mname, slot_ty) in overrides {
                let g = Analysis::proto_global(target, mname);
                if worker_classes.contains(target) {
                    self.worker_globals.insert(g.clone(), (slot_ty.clone(), Repr::F64));
                }
                self.static_globals.insert(g, (slot_ty.ll_repr(Repr::F64), slot_ty.clone()));
            }
        }
        // Direct module-global slots backing constant-key `globalThis[K]`
        // accesses when `globalThis` never escapes dynamically. Each starts
        // as `undefined` (`zeroinitializer` for `Ty::Unknown` `ptr`), is
        // tracked in `static_globals` so `global_types()` / RC counting drops
        // overwritten values cleanly, and is thread-local (and torn down at
        // worker exit) whenever workers exist.
        for slot in self.a.global_const_slots.values() {
            if !self.graph.per_thread.is_empty() {
                self.worker_globals.insert(slot.clone(), (Ty::Unknown, Repr::F64));
            }
            self.static_globals.insert(slot.clone(), ("ptr", Ty::Unknown));
        }
    }

    /// Two files may each have a top-level `count`, and they are two
    /// variables. The first keeps the plain name so a program of one file
    /// names its globals exactly as it always did.
    fn unique_global(&mut self, name: &str) -> String {
        let base = format!("g.{}", sanitise(name));
        if self.taken_globals.insert(base.clone()) {
            return base;
        }
        let mut n = 2;
        loop {
            let k = format!("{base}.{n}");
            if self.taken_globals.insert(k.clone()) {
                return k;
            }
            n += 1;
        }
    }

    /// Every module global, for the emitter to define, and whether each is one
    /// thread's or the program's.
    pub fn global_defs(&self) -> Vec<(String, &'static str, String, bool)> {
        let mut out: Vec<(String, &'static str, String)> = self
            .globals
            .values()
            .map(|(n, t, r)| (n.clone(), t.ll_repr(*r), global_init(t, *r)))
            .collect();
        out.extend(self.static_globals.iter().map(|(n, (t, _))| (n.clone(), *t, zero_init(t))));
        // A global the program declared, which has no symbol in any file's
        // scope and so is not in `globals` above: `declare global` binds a
        // name and nothing else.
        out.extend(
            self.a
                .ext_globals
                .values()
                .map(|g| (g.slot.clone(), g.ty.ll_repr(g.repr), global_init(&g.ty, g.repr))),
        );
        out.sort();
        out.dedup();
        out.into_iter()
            .map(|(n, t, init)| {
                let per_thread = self.worker_globals.contains_key(&n);
                (n, t, init, per_thread)
            })
            .collect()
    }

    /// Every body of the program, or everything it was refused for.
    ///
    /// Each stage is kept going past what it refused, so the answer is the
    /// whole list and not the first of it.
    pub fn build_all(&mut self) -> Result<Vec<Body>, Vec<Error>> {
        self.defer_witnesses = true;
        let early_stages: [(Stage<'a>, &str); 3] = [
            (Self::build_functions, "build_functions"),
            (Self::build_classes, "build_classes"),
            (Self::build_spawners, "build_spawners"),
        ];
        let phase = std::env::var_os("FERRITS_PHASES").is_some();
        let t_build = std::time::Instant::now();
        let mut bodies = Vec::new();
        let mut lazy_state = PendingLazyState::default();
        for (stage, name) in early_stages {
            let built = stage(self);
            let before = bodies.len();
            bodies.extend(self.kept(built).unwrap_or_default());
            if phase {
                eprintln!(
                    "    build_all/{name}: {} ms (+{} bodies, total {}, extra {})",
                    t_build.elapsed().as_millis(),
                    bodies.len() - before,
                    bodies.len(),
                    self.extra.len(),
                );
            }
        }
        {
            let before = bodies.len();
            let built = self.build_main_with(Some(&mut lazy_state)).map(|main| vec![main]);
            bodies.extend(self.kept(built).unwrap_or_default());
            if phase {
                eprintln!(
                    "    build_all/build_main: {} ms (+{} bodies, total {}, extra {}, deferred_inits {})",
                    t_build.elapsed().as_millis(),
                    bodies.len() - before,
                    bodies.len(),
                    self.extra.len(),
                    lazy_state.pending.len(),
                );
            }
        }
        {
            // One per worker entry point, each an entry of its own so the
            // dead-code walk keeps it: nothing in the module names them, the
            // caller being `ts_worker_start` through a pointer.
            let before = bodies.len();
            let built = self.build_workers_with(Some(&mut lazy_state));
            bodies.extend(self.kept(built).unwrap_or_default());
            if phase {
                eprintln!(
                    "    build_all/build_workers: {} ms (+{} bodies, total {}, extra {}, deferred_inits {})",
                    t_build.elapsed().as_millis(),
                    bodies.len() - before,
                    bodies.len(),
                    self.extra.len(),
                    lazy_state.pending.len(),
                );
            }
        }
        // Lambdas and helpers lifted while lowering user bodies.
        bodies.extend(std::mem::take(&mut self.extra));
        if !lazy_state.pending.is_empty() {
            let mut idx_by_name: HashMap<String, usize> = HashMap::default();
            for (i, b) in bodies.iter().enumerate() {
                if b.lazy_init {
                    idx_by_name.insert(b.name.clone(), i);
                }
            }
            for item in &mut lazy_state.pending {
                item.body_idx = idx_by_name.get(&item.name).copied();
            }
        }
        if phase {
            eprintln!("    build_all/pre_settle: {} ms (total {} bodies)", t_build.elapsed().as_millis(), bodies.len());
        }
        // Demand-driven fixpoint: materialize only the lazy inits, views,
        // recasts, witness slots, detached methods, and constructor unboxers
        // reachable from `main` + workers, avoiding building hundreds of
        // thousands of dead bodies before `reach(pre)` discards them.
        self.settle_live_witnesses(&mut bodies, &mut lazy_state);
        if phase {
            eprintln!("    build_all/post_settle: {} ms (total {} bodies)", t_build.elapsed().as_millis(), bodies.len());
            let mut by_prefix: HashMap<&str, (usize, usize)> = HashMap::default();
            for b in &bodies {
                let key = if let Some(rest) = b.name.strip_prefix("ts.") {
                    let end = rest.find('.').map_or(b.name.len(), |i| 3 + i);
                    &b.name[..end]
                } else if let Some(rest) = b.name.strip_prefix("vt.") {
                    let end = rest.find('.').map_or(b.name.len(), |i| 3 + i);
                    &b.name[..end]
                } else if b.name.starts_with("lambda.") {
                    "lambda"
                } else {
                    "other"
                };
                let e = by_prefix.entry(key).or_default();
                e.0 += 1;
                e.1 += b.blocks.len();
            }
            let mut top: Vec<_> = by_prefix.into_iter().collect();
            top.sort_by_key(|(_, (n, _))| std::cmp::Reverse(*n));
            let summary: Vec<String> = top
                .into_iter()
                .take(12)
                .map(|(k, (n, blks))| format!("{k}={n}({blks}b)"))
                .collect();
            eprintln!("    build_all/body_breakdown: {}", summary.join(", "));
        }
        self.defer_witnesses = false;
        self.stub_unbuilt_methods(&mut bodies);
        if self.refusals.is_empty() { Ok(bodies) } else { Err(std::mem::take(&mut self.refusals)) }
    }

    fn settle_live_witnesses(&mut self, bodies: &mut Vec<Body>, lazy_state: &mut PendingLazyState) {
        // Ensure every declared recast / view_flows edge is present in `self.recasts`
        // (with empty arms initially) so `mir::reachable_bodies` recognises
        // `ts.recast.<from>.<to>` symbols and always-active view flows as live demands.
        for &pair in self.recast_pairs.keys() {
            self.view_flows.insert(pair);
        }
        for &pair in &self.view_flows {
            let fb = if self.always_active_flows.contains(&pair) {
                "*".to_string()
            } else {
                String::new()
            };
            let entry = self.recasts.entry(pair).or_insert_with(|| (Vec::new(), fb.clone()));
            if fb == "*" && entry.1.is_empty() {
                entry.1 = fb;
            }
        }

        let mut class_roots: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
        for name in ["Error", "CancellationError"] {
            if self.a.classes.contains_key(name) {
                class_roots.insert(name.to_string());
            }
        }
        class_roots.extend(self.a.synth_errors.iter().cloned());
        let shape_roots: HashSet<u32> = if self.a.napi_addons.is_empty() {
            HashSet::default()
        } else {
            (0..self.a.shapes.len() as u32).collect()
        };
        let mut wasm_roots: Vec<String> = Vec::new();
        for inst in &self.a.wasm {
            for (k, imp) in inst.module.imports.iter().enumerate() {
                if matches!(imp.ty, crate::wasm::ExternTy::Func(_))
                    && let Some(crate::wasm::Bind::Module { file, name }) = inst.binds.get(k)
                    && let Some(key) = self
                        .a
                        .exports
                        .get(*file as usize)
                        .and_then(|e| e.get(name))
                        .and_then(|e| e.func.as_ref())
                {
                    wasm_roots.push(format!("ts.{key}.thunk"));
                }
            }
        }
        let global_tys: HashMap<String, Ty> = self.global_types().into_iter().collect();
        let collect_builtins = |_: &Ty, _: &mut HashSet<Ty>| {};
        let collect_rt_builtins = |_: &str, _: &mut HashSet<Ty>| {};
        let derives = |sub: &str, base: &str| crate::infer::Infer::derives_from(self.a, sub, base);
        let dispatch = |concrete: &str, base: &str, slot: u32| -> Option<String> {
            if !crate::infer::Infer::derives_from(self.a, concrete, base) {
                return None;
            }
            let ci = self.a.classes.get(base)?;
            let m = slot.checked_sub(2).and_then(|i| ci.vslots.get(i as usize))?;
            let sub = self.a.classes.get(concrete)?;
            if sub.abstract_members.contains(m) {
                return None;
            }
            self.a.slot_impl(concrete, m)
        };

        // Precompute `desc_ids` / `desc_classes` using `cached_described_ids`
        // prefix order (matching `RValue::DescId` switch arms and `emit.rs`),
        // appending any builder-only `SumNew` types incrementally as witness
        // adapters and detached bodies are materialized.
        let mut desc_list: Vec<Ty> = self.cached_described_ids.clone();
        let mut desc_seen: HashSet<Ty> = desc_list.iter().cloned().collect();
        let mut desc_ids: HashMap<Ty, i64> = self.cached_described_index.clone();
        self.fresh_descs.clear();
        self.fresh_desc_index.clear();
        let mut desc_classes: HashMap<i64, String> = desc_list
            .iter()
            .enumerate()
            .filter_map(|(i, ty)| match ty {
                Ty::Class(c) => Some((i as i64, c.clone())),
                _ => None,
            })
            .collect();
        let mut desc_roots: HashSet<i64> = HashSet::default();
        let root_tys = [
            Ty::Str,
            Ty::Dict(Arc::new(Ty::Unknown)),
            Ty::Array(Arc::new(Ty::Unknown)),
        ];
        for root_ty in &root_tys {
            if let Some(&id) = desc_ids.get(root_ty) {
                desc_roots.insert(id);
            }
        }
        for c in &class_roots {
            if let Some(&id) = desc_ids.get(&Ty::Class(c.clone())) {
                desc_roots.insert(id);
            }
        }
        let mut scanned_bodies: usize = 0;
        let mut dirty_bodies: Vec<usize> = Vec::new();
        type HelperStamp = (usize, usize, usize, usize, usize, usize, bool);
        let mut materialized_helpers: Vec<(DeferredHelper, usize, HelperStamp)> = Vec::new();
        let mut pure_cache = crate::mir::PureInitCache::default();
        let mut seen_iface_desc_syms: HashSet<String> = HashSet::default();
        let mut seen_iface_widened_shapes: HashSet<u32> = HashSet::default();
        let mut fn_prop_rt_bodies: HashSet<String> = HashSet::default();
        let mut ordinary_fn_tys_by_body: HashMap<String, Vec<Ty>> = HashMap::default();
        let mut synced_fn_prop_bodies: HashSet<String> = HashSet::default();
        let mut live_has_fn_props_rt = false;
        let mut live_desc_order: Vec<i64> = Vec::new();
        let mut live_desc_seen: HashSet<i64> = HashSet::default();
        let mut live_shape_order: Vec<u32> = Vec::new();
        let mut live_shape_seen: HashSet<u32> = HashSet::default();
        let mut live_iface_order: Vec<u32> = Vec::new();
        let mut live_iface_seen: HashSet<u32> = HashSet::default();
        let mut live_class_order: Vec<String> = Vec::new();
        let mut live_class_seen: HashSet<String> = HashSet::default();
        let mut live_fn_desc_order: Vec<i64> = Vec::new();
        let mut live_fn_desc_seen: HashSet<i64> = HashSet::default();
        let proto_object_names: HashSet<String> =
            self.a.proto_objects.values().cloned().collect();
        let mut view_arms_stamp: HashMap<u32, (usize, usize, usize, usize)> = HashMap::default();
        let mut flow_seen: HashMap<(u32, u32), HashSet<String>> = HashMap::default();
        let mut attempted_witness_values: HashSet<String> = HashSet::default();
        let mut attempted_witness_entries: HashSet<(String, u32)> = HashSet::default();
        let mut attempted_witness_props: HashSet<(String, usize)> = HashSet::default();

        let phase = std::env::var_os("FERRITS_PHASES").is_some();
        let mut settle_round: usize = 0;
        loop {
            settle_round += 1;
            if scanned_bodies < bodies.len() || !dirty_bodies.is_empty() {
                let mut fresh_descs: std::collections::BTreeSet<Ty> =
                    std::collections::BTreeSet::new();
                let mut scan_body = |b: &Body, is_dirty: bool| {
                    let bname = b.name.trim_start_matches('@').to_string();
                    if is_dirty {
                        ordinary_fn_tys_by_body.remove(&bname);
                        synced_fn_prop_bodies.remove(&bname);
                    }
                    let mut body_fn_tys: Vec<Ty> = Vec::new();
                    let mut body_has_fn_prop_rt = false;
                    for blk in &b.blocks {
                        for st in &blk.stmts {
                            let rv = match &st.kind {
                                StmtKind::Assign(_, rv) | StmtKind::Eval(rv) => rv,
                                _ => continue,
                            };
                            if let RValue::SumNew { desc: Some(t), .. } = rv
                                && !desc_seen.contains(t)
                            {
                                fresh_descs.insert(t.clone());
                            }
                            if let RValue::Call { func: Callee::Runtime(rt), .. } = rv
                                && rt.starts_with("ts_function_property_")
                            {
                                body_has_fn_prop_rt = true;
                            }
                            if matches!(
                                rv,
                                RValue::Closure {
                                    function_kind: crate::ty::FunctionKind::Ordinary,
                                    ..
                                }
                            ) && let StmtKind::Assign(Place::Local(local), _) = &st.kind
                            {
                                let fty = b.ty_of(*local);
                                if !body_fn_tys.contains(fty) {
                                    body_fn_tys.push(fty.clone());
                                }
                            }
                        }
                        if let Term::Call { func: Callee::Runtime(rt), .. } = &blk.term
                            && rt.starts_with("ts_function_property_")
                        {
                            body_has_fn_prop_rt = true;
                        }
                    }
                    if body_has_fn_prop_rt {
                        fn_prop_rt_bodies.insert(bname.clone());
                    }
                    if !body_fn_tys.is_empty() {
                        ordinary_fn_tys_by_body.insert(bname, body_fn_tys);
                    }
                };
                for b in &bodies[scanned_bodies..] {
                    scan_body(b, false);
                }
                for idx in dirty_bodies.drain(..) {
                    if idx < scanned_bodies
                        && let Some(b) = bodies.get(idx)
                    {
                        scan_body(b, true);
                    }
                }
                scanned_bodies = bodies.len();
                if !fresh_descs.is_empty() {
                    // Strictly append-only across settle rounds: every prior
                    // `fresh_descs[k]` stays at `cached_len + k`, matching
                    // `RValue::DescId` switch arms and `emit::described_types`.
                    for ty in
                        crate::infer::with_descendants(self.a, fresh_descs.into_iter().collect())
                    {
                        if desc_seen.insert(ty.clone()) {
                            let id = desc_list.len() as i64;
                            desc_ids.insert(ty.clone(), id);
                            if let Ty::Class(c) = &ty {
                                desc_classes.insert(id, c.clone());
                                if class_roots.contains(c) {
                                    desc_roots.insert(id);
                                }
                            } else if root_tys.contains(&ty) {
                                desc_roots.insert(id);
                            }
                            desc_list.push(ty.clone());
                            self.fresh_desc_index.insert(ty.clone(), id);
                            self.fresh_descs.push(ty);
                        }
                    }
                }
            }
            for &pair in self.recast_pairs.keys() {
                self.view_flows.insert(pair);
            }
            for &pair in &self.view_flows {
                let fb = if self.always_active_flows.contains(&pair) {
                    "*".to_string()
                } else {
                    String::new()
                };
                let entry = self.recasts.entry(pair).or_insert_with(|| (Vec::new(), fb.clone()));
                if fb == "*" && entry.1.is_empty() {
                    entry.1 = fb;
                }
            }
            let mut roots: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
            for body in bodies.iter() {
                if body.is_entry || body.is_worker {
                    roots.insert(body.name.trim_start_matches('@').to_string());
                }
            }
            for r in &wasm_roots {
                roots.insert(r.clone());
            }
            let mut extra: HashMap<String, Vec<String>> = HashMap::default();
            for name in &self.fn_thunks {
                if let Some(sig) = self.a.fns.get(name) {
                    extra
                        .entry(format!("ts.{name}.thunk"))
                        .or_default()
                        .push(sig.ll_name.trim_start_matches('@').to_string());
                }
            }
            let mut live = {
                let analysis = self.a;
                let envs = &self.envs;
                let frames = &self.frames;
                let field_ty = |owner: &FieldOwner, index: u32| -> Option<&Ty> {
                    let i = index as usize;
                    match owner {
                        FieldOwner::Class(c) => analysis.classes.get(c)?.fields.get(i).map(|f| &f.ty),
                        FieldOwner::Shape(s) | FieldOwner::Tuple(s) => {
                            analysis.shapes.get(*s as usize)?.fields.get(i).map(|f| &f.ty)
                        }
                        FieldOwner::Env(e) => envs.get(*e as usize)?.get(i).map(|s| &s.ty),
                        FieldOwner::Frame(f) => frames.get(*f as usize)?.get(i).map(|s| &s.ty),
                        _ => None,
                    }
                };
                let reach_in = crate::mir::ReachInput {
                    roots: &roots,
                    class_roots: &class_roots,
                    shape_roots: &shape_roots,
                    extra: &extra,
                    witnesses: &self.witnesses,
                    views: &self.views,
                    recasts: &self.recasts,
                    desc_ids: &desc_ids,
                    desc_classes: &desc_classes,
                    desc_roots: &desc_roots,
                    global_tys: &global_tys,
                    dispatch: &dispatch,
                    derives: &derives,
                    collect_builtins: &collect_builtins,
                    field_ty: &field_ty,
                    collect_rt_builtins: &collect_rt_builtins,
                };
                crate::mir::reachable_bodies_cached(bodies, &reach_in, Some(&mut pure_cache))
            };

            // 0. Materialize deferred per-binding lazy initialisers whose global(s)
            //    became live. Lower them with filters cleared (identical to `build_main`)
            //    and immediately restart the round so `reachable_bodies` sees their
            //    transitive globals, shapes, classes, views, and fresh descriptors.
            if !lazy_state.pending.is_empty() {
                let mut ready = Vec::new();
                let mut remaining = Vec::new();
                for item in std::mem::take(&mut lazy_state.pending) {
                    if live.bodies.contains(&item.name)
                        || item.globals.iter().any(|g| live.globals.contains(g))
                    {
                        ready.push(item);
                    } else {
                        remaining.push(item);
                    }
                }
                lazy_state.pending = remaining;
                if !ready.is_empty() {
                    self.live_descs_filter = None;
                    self.live_desc_entries = None;
                    self.live_desc_class_ancestors.clear();
                    self.live_shapes_filter = None;
                    self.live_classes_filter = None;
                    pure_cache.invalidate();
                    let ready_count = ready.len();
                    let extra_before = self.extra.len();
                    for item in ready {
                        match self.build_lazy_stmt_init(&item.name, item.file, item.stmt_idx, &item.globals) {
                            Ok(built) => {
                                if let Some(idx) = item.body_idx {
                                    bodies[idx] = built;
                                    dirty_bodies.push(idx);
                                } else {
                                    bodies.push(built);
                                }
                            }
                            Err(e) => self.record(e),
                        }
                    }
                    let extra_delta = self.extra.len().saturating_sub(extra_before);
                    if !self.extra.is_empty() {
                        bodies.extend(std::mem::take(&mut self.extra));
                    }
                    if phase {
                        eprintln!(
                            "      settle round {settle_round} (lazy_inits): materialized={ready_count} pending={} +extra={extra_delta} bodies={}",
                            lazy_state.pending.len(),
                            bodies.len(),
                        );
                    }
                    continue;
                }
            }

            // Register every descriptor that `emit.rs::ensure_iface_descs()` and
            // `emit.rs::described_types()` (`ts_function_property_*` closures) will
            // need for currently live witness tables and bodies directly into
            // `self.fresh_descs` BEFORE `ViewUnbox` freezes `total_desc_len`, so
            // live classes (like `ExitPrimitive$0`), widened shapes, and closures
            // land inside the O(1) `DescId` switch instead of past `total_desc_len`.
            {
                let mut iface_fresh: std::collections::BTreeSet<Ty> =
                    std::collections::BTreeSet::new();
                if !self.views.is_empty() && !desc_seen.contains(&Ty::Undef) {
                    iface_fresh.insert(Ty::Undef);
                }
                for (sym, table) in &self.witnesses {
                    let bare = sym.trim_start_matches('@');
                    if !live.bodies.contains(bare) || !seen_iface_desc_syms.insert(bare.to_string()) {
                        continue;
                    }
                    if !table.unwrapped {
                        let recv = match table.receiver.inner() {
                            Ty::Any => Ty::Unknown,
                            other => other.clone(),
                        };
                        if !matches!(recv, Ty::Iface(_)) && !desc_seen.contains(&recv) {
                            iface_fresh.insert(recv);
                        }
                        continue;
                    }
                    match table.receiver.inner() {
                        Ty::Class(base) => {
                            let non_native = self
                                .a
                                .classes
                                .get(base.as_str())
                                .is_some_and(|ci| ci.native.is_none())
                                && crate::infer::Infer::native_of(self.a, base.as_str()).is_none();
                            if non_native {
                                let cty = Ty::Class(base.clone());
                                if !desc_seen.contains(&cty) {
                                    iface_fresh.insert(cty);
                                }
                            }
                        }
                        Ty::Shape(s) => {
                            if seen_iface_widened_shapes.insert(*s) {
                                let mut stack = vec![*s];
                                while let Some(cur) = stack.pop() {
                                    let sty = Ty::Shape(cur);
                                    if !desc_seen.contains(&sty) {
                                        iface_fresh.insert(sty);
                                    }
                                    if let Some(ws) = self.a.widened.get(&cur) {
                                        for &w in ws.iter() {
                                            if seen_iface_widened_shapes.insert(w) {
                                                stack.push(w);
                                            }
                                        }
                                    }
                                }
                            }
                        }
                        Ty::Fn(_) => {
                            let fty = table.receiver.inner().clone();
                            if !desc_seen.contains(&fty) {
                                iface_fresh.insert(fty);
                            }
                        }
                        _ => {}
                    }
                }
                if !live_has_fn_props_rt
                    && fn_prop_rt_bodies.iter().any(|n| live.bodies.contains(n))
                {
                    live_has_fn_props_rt = true;
                }
                if live_has_fn_props_rt {
                    for bname in &live.bodies {
                        if let Some(tys) = ordinary_fn_tys_by_body.get(bname)
                            && synced_fn_prop_bodies.insert(bname.clone())
                        {
                            for ty in tys {
                                if !desc_seen.contains(ty) {
                                    iface_fresh.insert(ty.clone());
                                }
                            }
                        }
                    }
                }
                if !iface_fresh.is_empty() {
                    for ty in
                        crate::infer::with_descendants(self.a, iface_fresh.into_iter().collect())
                    {
                        if desc_seen.insert(ty.clone()) {
                            let id = desc_list.len() as i64;
                            desc_ids.insert(ty.clone(), id);
                            if let Ty::Class(c) = &ty {
                                desc_classes.insert(id, c.clone());
                                if class_roots.contains(c) {
                                    desc_roots.insert(id);
                                }
                            } else if root_tys.contains(&ty) {
                                desc_roots.insert(id);
                            }
                            desc_list.push(ty.clone());
                            self.fresh_desc_index.insert(ty.clone(), id);
                            self.fresh_descs.push(ty);
                        }
                    }
                }
            }

            // Build effective `allowed_descs` filter and pre-filtered `live_desc_entries`
            // cache for this round so deferred described-switching helpers only iterate
            // and emit arms for reachable types.
            let allowed_descs: HashSet<i64> = live.descs.clone();
            let mut class_ancestors: HashSet<String> = HashSet::default();
            for &id in &allowed_descs {
                if let Some(Ty::Class(c)) = desc_list.get(id as usize) {
                    let mut cur = Some(c.as_str());
                    while let Some(name) = cur {
                        if !class_ancestors.insert(name.to_string()) {
                            break;
                        }
                        cur = self.a.classes.get(name).and_then(|ci| ci.base.as_deref());
                    }
                }
            }
            let mut entries: Vec<(i64, Ty)> = allowed_descs
                .iter()
                .filter_map(|&id| {
                    let ty = desc_list.get(id as usize)?;
                    if let Ty::Shape(s) = ty.inner()
                        && !live.shapes.contains(s)
                    {
                        return None;
                    }
                    if let Ty::Class(c) = ty.inner()
                        && !live.classes.contains(c)
                    {
                        return None;
                    }
                    Some((id, ty.clone()))
                })
                .collect();
            entries.sort_unstable_by_key(|(id, _)| *id);
            for &(id, ref ty) in &entries {
                if live_desc_seen.insert(id) {
                    live_desc_order.push(id);
                    if matches!(ty, Ty::Fn(_)) && live_fn_desc_seen.insert(id) {
                        live_fn_desc_order.push(id);
                    }
                }
            }
            for &s in &live.shapes {
                if live_shape_seen.insert(s) {
                    live_shape_order.push(s);
                }
            }
            for &i in &live.live_ifaces {
                if live_iface_seen.insert(i) {
                    live_iface_order.push(i);
                }
            }
            for c in &live.classes {
                if live_class_seen.insert(c.clone()) {
                    live_class_order.push(c.clone());
                }
            }
            let filter_lens: HelperStamp = (
                live_desc_order.len(),
                live_shape_order.len(),
                live_class_order.len(),
                live_fn_desc_order.len(),
                0,
                self.fresh_descs.len(),
                live_has_fn_props_rt,
            );
            if self.a.napi_addons.is_empty() {
                self.live_descs_filter = Some(allowed_descs);
                self.live_desc_entries = Some(entries);
                self.live_desc_class_ancestors = class_ancestors;
                self.live_shapes_filter = Some(live.shapes.clone());
                self.live_classes_filter = Some(live.classes.clone());
            } else {
                self.live_descs_filter = None;
                self.live_desc_entries = None;
                self.live_desc_class_ancestors.clear();
                self.live_shapes_filter = None;
                self.live_classes_filter = None;
            }

            let mut changed = false;
            let mut round_extra: usize = 0;
            let mut newly_live_tables: Vec<String> = Vec::new();

            // 1. Materialize view arms only for live views and live shapes/classes/ifaces,
            //    immediately marking newly registered tables live for Steps 2-3 in the same round.
            let wanted_views: Vec<u32> = self.wanted_views.iter().copied().collect();
            for view in wanted_views {
                if !live.bodies.contains(&format!("ts.view.{view}")) {
                    continue;
                }
                let cur_tables = self.view_tables.get(&view).map_or(0, std::collections::BTreeSet::len);
                let prev = view_arms_stamp.get(&view).copied();
                let cur = (live_shape_order.len(), live_iface_order.len(), live_class_order.len(), cur_tables);
                if prev == Some(cur) {
                    continue;
                }
                let (ps, pi, pc, pt) = prev.unwrap_or((0, 0, 0, 0));
                if self.materialize_view_arms(
                    view,
                    prev.is_none(),
                    &live_shape_order[ps..],
                    &live_iface_order[pi..],
                    &live_class_order[pc..],
                    prev.is_none() || cur_tables > pt || ps < cur.0 || pc < cur.2,
                    &live.shapes,
                    &live.classes,
                    &live.live_ifaces,
                    &proto_object_names,
                    &mut newly_live_tables,
                ) {
                    changed = true;
                }
                let after_tables = self.view_tables.get(&view).map_or(0, std::collections::BTreeSet::len);
                view_arms_stamp.insert(view, (cur.0, cur.1, cur.2, after_tables));
            }
            for sym in newly_live_tables.drain(..) {
                live.bodies.insert(sym);
            }

            // 2. Transitive fixpoint over all live `view_flows` (including `recast_pairs`),
            //    propagating every live concrete receiver (and `Ty::Undef` absent witness)
            //    from `from` to `to`, immediately marking newly registered target tables
            //    live for Step 3 in the same round.
            for &pair in self.recast_pairs.keys() {
                self.view_flows.insert(pair);
            }
            let flow_edges: Vec<(u32, u32)> = self.view_flows.iter().copied().collect();
            loop {
                let mut flow_changed = false;
                for &(from, to) in &flow_edges {
                    let always_active = self.always_active_flows.contains(&(from, to));
                    let edge_live = live.bodies.contains(&format!("ts.recast.{from}.{to}"))
                        || (always_active
                            && self
                                .view_tables
                                .get(&from)
                                .is_some_and(|ts| {
                                    ts.iter().any(|s| live.bodies.contains(s.trim_start_matches('@')))
                                }));
                    if edge_live {
                        let seen = flow_seen.entry((from, to)).or_default();
                        if self.materialize_view_flow_arms(
                            from,
                            to,
                            always_active,
                            &live.bodies,
                            seen,
                            &mut newly_live_tables,
                        ) {
                            flow_changed = true;
                            changed = true;
                        }
                    }
                }
                for sym in newly_live_tables.drain(..) {
                    live.bodies.insert(sym);
                }
                if !flow_changed {
                    break;
                }
            }

            // 3. Materialize witness value/entry/property adapters only for live tables & slots.
            if self.materialize_witness_slots(
                &live,
                &mut attempted_witness_values,
                &mut attempted_witness_entries,
                &mut attempted_witness_props,
            ) {
                changed = true;
            }

            // 4a. Materialize targeted/local deferred helpers (excluding
            //     `ViewUnbox`) in the same round alongside Steps 1-3 so
            //     single-slot witness updates never starve them, while letting
            //     non-`ViewUnbox` helpers and their `fresh_descs` additions
            //     settle before `ViewUnbox` freezes `total_desc_len`.
            if !self.deferred_helpers.is_empty() {
                let mut ready = Vec::new();
                let mut pending = Vec::new();
                for h in std::mem::take(&mut self.deferred_helpers) {
                    if h.is_targeted()
                        && !matches!(h, DeferredHelper::ViewUnbox { .. })
                        && live.bodies.contains(h.name())
                    {
                        ready.push(h);
                    } else {
                        pending.push(h);
                    }
                }
                self.deferred_helpers = pending;
                for h in ready {
                    let extra_before = self.extra.len();
                    match self.materialize_deferred_helper(&h) {
                        Ok(body) => {
                            let extra_delta = self.extra.len().saturating_sub(extra_before);
                            if phase && (body.blocks.len() > 2000 || extra_delta > 20) {
                                eprintln!(
                                    "      step5 targeted helper: {} (blocks={}, +extra={})",
                                    h.name(),
                                    body.blocks.len(),
                                    extra_delta,
                                );
                            }
                            let idx = bodies.len();
                            bodies.push(body);
                            materialized_helpers.push((h, idx, filter_lens));
                            changed = true;
                        }
                        Err(e) => self.record(e),
                    }
                }
            }

            // 4b. Materialize detached methods queued by built bodies (including Step 4a).
            if !self.detached_wanted.is_empty() {
                let built = self.build_detached();
                let kept = self.kept(built).unwrap_or_default();
                if !kept.is_empty() {
                    bodies.extend(kept);
                    changed = true;
                }
            }

            if !self.extra.is_empty() {
                round_extra += self.extra.len();
                bodies.extend(std::mem::take(&mut self.extra));
                changed = true;
            }

            // 5. Materialize broad whole-program deferred helpers once Steps 1-4 have
            //    stabilized so `live.shapes`, `live.classes`, and `erased_fn_sources`
            //    already include everything reachable through views, targeted helpers,
            //    and detached methods. Drain non-`ViewUnbox` helpers first so every
            //    descriptor they box enters `self.fresh_descs` before `ViewUnbox`
            //    builds its O(1) `DescId` switch table.
            if !changed && !self.deferred_helpers.is_empty() {
                let mut ready_non_view = Vec::new();
                let mut ready_view = Vec::new();
                let mut pending = Vec::new();
                for h in std::mem::take(&mut self.deferred_helpers) {
                    if live.bodies.contains(h.name()) {
                        if matches!(h, DeferredHelper::ViewUnbox { .. }) {
                            ready_view.push(h);
                        } else {
                            ready_non_view.push(h);
                        }
                    } else {
                        pending.push(h);
                    }
                }
                let ready = if !ready_non_view.is_empty() {
                    pending.extend(ready_view);
                    ready_non_view
                } else {
                    ready_view
                };
                self.deferred_helpers = pending;
                for h in ready {
                    let extra_before = self.extra.len();
                    let mut stamp = filter_lens;
                    if let DeferredHelper::FnToErased { name } = &h {
                        stamp.4 = self.erased_fn_allowed_count(name);
                    }
                    match self.materialize_deferred_helper(&h) {
                        Ok(body) => {
                            let extra_delta = self.extra.len().saturating_sub(extra_before);
                            if phase && (body.blocks.len() > 2000 || extra_delta > 20) {
                                eprintln!(
                                    "      step5 heavy helper: {} (blocks={}, +extra={})",
                                    h.name(),
                                    body.blocks.len(),
                                    extra_delta,
                                );
                            }
                            let idx = bodies.len();
                            bodies.push(body);
                            materialized_helpers.push((h, idx, stamp));
                            changed = true;
                        }
                        Err(e) => self.record(e),
                    }
                }
                if !self.extra.is_empty() {
                    round_extra += self.extra.len();
                    bodies.extend(std::mem::take(&mut self.extra));
                    changed = true;
                }
            }

            // 6. Once this round has no new views/recasts/witnesses/detached/helpers,
            //    re-materialize any previously built helper whose delta slice contains
            //    a newly live descriptor/shape/class/fn that can actually add an arm
            //    (or any `ViewUnbox` whose `total_desc_len` predates later `fresh_descs`).
            if !changed && (self.live_descs_filter.is_some() || !self.fresh_descs.is_empty()) {
                let has_filter = self.live_descs_filter.is_some();
                let mut rebuilt_count = 0usize;
                let step6_extra_before = self.extra.len();
                for (h, idx, prev_lens) in &mut materialized_helpers {
                    if !live.bodies.contains(h.name()) {
                        continue;
                    }
                    let mut next_stamp = filter_lens;
                    let needs_rebuild = if !has_filter {
                        if let DeferredHelper::ViewUnbox { of, shape, .. } = &*h {
                            let has_desc = matches!(of.inner(), Ty::Unknown | Ty::Any)
                                || self
                                    .a
                                    .tagged_members(of.inner())
                                    .is_some_and(|ms| ms.contains(&Ty::Described));
                            let by_name = self.a.shapes[*shape as usize].index_value.is_none();
                            let fn_props_flip = by_name
                                && !prev_lens.6
                                && live_has_fn_props_rt
                                && self.fresh_descs.iter().any(|t| matches!(t, Ty::Fn(_)));
                            has_desc
                                && (fn_props_flip
                                    || (prev_lens.5 < filter_lens.5
                                        && self.fresh_descs[prev_lens.5..filter_lens.5]
                                            .iter()
                                            .any(|t| {
                                                self.view_unbox_delta_may_admit(t, *shape)
                                                    || (by_name
                                                        && match t {
                                                            Ty::Symbol | Ty::UniqueSym(_) => true,
                                                            Ty::Fn(sig) => {
                                                                live_has_fn_props_rt
                                                                    || sig.properties.is_some()
                                                                    || crate::infer::class_constructed(
                                                                        sig,
                                                                    )
                                                                    .is_some()
                                                            }
                                                            _ => false,
                                                        })
                                            })))
                        } else {
                            false
                        }
                    } else {
                        match &*h {
                        DeferredHelper::LayoutReader { document: true, .. } => false,
                        DeferredHelper::DescRestGetter { mode: 0, .. } => {
                            prev_lens.0 < filter_lens.0 || prev_lens.1 < filter_lens.1
                        }
                        DeferredHelper::DescRestGetter { .. } => false,
                        DeferredHelper::DetachableThunk { cls, .. } => {
                            prev_lens.2 < filter_lens.2
                                && live_class_order[prev_lens.2..]
                                    .iter()
                                    .any(|c| crate::infer::Infer::derives_from(self.a, c, cls))
                        }
                        DeferredHelper::TaggedConvert { pair: (from, _, to, _, _, _), .. } => {
                            let needs_shapes = matches!(to.inner(), Ty::Dict(_))
                                && (matches!(from.inner(), Ty::Shape(s) if self.a.widened.contains_key(s))
                                    || self.a.tagged_members(from.inner()).is_some_and(|ms| {
                                        ms.iter().any(|m| {
                                            matches!(m.inner(), Ty::Shape(s) if self.a.widened.contains_key(s))
                                        })
                                    }));
                            needs_shapes && prev_lens.1 < filter_lens.1
                        }
                        DeferredHelper::ViewUnbox { of, shape, .. } => {
                            let has_desc = matches!(of.inner(), Ty::Unknown | Ty::Any)
                                || self
                                    .a
                                    .tagged_members(of.inner())
                                    .is_some_and(|ms| ms.contains(&Ty::Described));
                            let live_delta = has_desc
                                && ((prev_lens.3 == 0 && filter_lens.3 > 0)
                                    || (prev_lens.0 < filter_lens.0
                                        && live_desc_order[prev_lens.0..].iter().any(|&id| {
                                            desc_list
                                                .get(id as usize)
                                                .is_some_and(|t| self.view_unbox_delta_may_admit(t, *shape))
                                        })));
                            let by_name = self.a.shapes[*shape as usize].index_value.is_none();
                            let fn_props_flip = by_name
                                && !prev_lens.6
                                && live_has_fn_props_rt
                                && self.fresh_descs.iter().any(|t| matches!(t, Ty::Fn(_)));
                            let fresh_delta = !live_delta
                                && has_desc
                                && (fn_props_flip
                                    || (prev_lens.5 < filter_lens.5
                                        && self.fresh_descs[prev_lens.5..filter_lens.5]
                                            .iter()
                                            .any(|t| {
                                                self.view_unbox_delta_may_admit(t, *shape)
                                                    || (by_name
                                                        && match t {
                                                            Ty::Symbol | Ty::UniqueSym(_) => true,
                                                            Ty::Fn(sig) => {
                                                                live_has_fn_props_rt
                                                                    || sig.properties.is_some()
                                                                    || crate::infer::class_constructed(
                                                                        sig,
                                                                    )
                                                                    .is_some()
                                                            }
                                                            _ => false,
                                                        })
                                            })));
                            let class_delta = !live_delta
                                && !fresh_delta
                                && has_desc
                                && prev_lens.2 < filter_lens.2
                                && live_class_order[prev_lens.2..].iter().any(|c| {
                                    let cty = Ty::Class(c.clone());
                                    self.known_desc_id(&cty).is_some()
                                        && self.view_unbox_delta_may_admit(&cty, *shape)
                                });
                            live_delta || fresh_delta || class_delta
                        }
                        DeferredHelper::UnknownAsSum { sum, .. } => {
                            let members = &self.a.sums[*sum as usize].members;
                            let fn_count = members
                                .iter()
                                .filter(|m| matches!(m.inner(), Ty::Fn(_)))
                                .count();
                            let has_obj = members
                                .iter()
                                .any(|m| matches!(m.inner(), Ty::Shape(_) | Ty::Iface(_)));
                            let fn_needs = (fn_count > 1 || (fn_count == 1 && has_obj))
                                && prev_lens.3 < filter_lens.3
                                && members.iter().any(|m| {
                                    matches!(
                                        m.inner(),
                                        Ty::Fn(target)
                                            if target.any
                                                || target.construct
                                                || self.fn_unbox_delta_matches(
                                                    target,
                                                    &live_fn_desc_order[prev_lens.3..],
                                                    &desc_list,
                                                )
                                    )
                                });
                            let obj_needs = if has_obj && prev_lens.0 < filter_lens.0 {
                                let layouts: Vec<u32> = members
                                    .iter()
                                    .filter_map(|m| match m {
                                        Ty::Shape(i) if !self.a.shapes[*i as usize].iface => Some(*i),
                                        _ => None,
                                    })
                                    .collect();
                                let views: Vec<u32> = members
                                    .iter()
                                    .filter_map(|m| match m {
                                        Ty::Iface(i) => Some(*i),
                                        _ => None,
                                    })
                                    .collect();
                                live_desc_order[prev_lens.0..].iter().any(|&id| {
                                    let Some(t) = desc_list.get(id as usize) else { return false };
                                    if members.contains(t) {
                                        return false;
                                    }
                                    let layout_hit = !layouts.is_empty()
                                        && matches!(t, Ty::Shape(_) | Ty::Class(_))
                                        && layouts.iter().any(|&i| self.reads_into(t, i));
                                    let view_hit = !views.is_empty()
                                        && (matches!(
                                            t,
                                            Ty::Class(c)
                                                if self.a.classes.get(c).is_some_and(|ci| ci.instance_proto.is_some())
                                        ) || views
                                            .iter()
                                            .any(|&v| self.view_unbox_delta_may_admit(t, v)));
                                    layout_hit || view_hit
                                })
                            } else {
                                false
                            };
                            fn_needs || obj_needs
                        }
                        DeferredHelper::TaggedStringer { ty, .. }
                        | DeferredHelper::TaggedNumberer { ty, .. } => {
                            let has_desc = matches!(ty.inner(), Ty::Unknown | Ty::Any)
                                || self
                                    .a
                                    .tagged_members(ty.inner())
                                    .is_some_and(|ms| ms.contains(&Ty::Described));
                            has_desc && prev_lens.0 < filter_lens.0
                        }
                        DeferredHelper::FnUnbox { name, target, .. } => {
                            prev_lens.3 < filter_lens.3
                                && (target.any
                                    || target.construct
                                    || !self.fn_unbox_has_foreign.get(name.as_str()).copied().unwrap_or(false)
                                    || self.fn_unbox_delta_matches(
                                        target,
                                        &live_fn_desc_order[prev_lens.3..],
                                        &desc_list,
                                    ))
                        }
                        DeferredHelper::FnToErased { name } => {
                            if self.erased_fn_all.contains(name.as_str()) {
                                prev_lens.3 < filter_lens.3
                            } else {
                                let cur = self.erased_fn_allowed_count(name);
                                next_stamp.4 = cur;
                                prev_lens.4 < cur
                            }
                        }
                        DeferredHelper::UnknownFnCall { .. } => {
                            prev_lens.3 < filter_lens.3
                                && live_fn_desc_order[prev_lens.3..].iter().any(|&id| {
                                    matches!(
                                        desc_list.get(id as usize),
                                        Some(Ty::Fn(sig))
                                            if !sig.rest
                                                && !sig.construct
                                                && !sig.abstract_construct
                                                && !sig.this_param.as_deref().is_some_and(|tp| matches!(tp.inner(), Ty::Sum(_)))
                                                && (sig.ret == Ty::Void
                                                    || sig.ret == Ty::Never
                                                    || self.can_widen_to_unknown(&sig.ret))
                                    )
                                })
                        }
                        DeferredHelper::DynamicCall { .. } => prev_lens.3 < filter_lens.3,
                        DeferredHelper::JsonLayoutWriter { .. } => prev_lens.1 < filter_lens.1,
                        DeferredHelper::DescHasField { prop, .. } => {
                            prev_lens.0 < filter_lens.0
                                && live_desc_order[prev_lens.0..].iter().any(|&id| {
                                    match desc_list.get(id as usize) {
                                        Some(t @ Ty::Shape(i)) => {
                                            self.a.member_has_field(t, prop)
                                                || crate::infer::shape_rest_slot(self.a, *i).is_some()
                                        }
                                        Some(t @ Ty::Class(c)) => {
                                            self.a.member_has_field(t, prop)
                                                || crate::infer::class_rest_slot(self.a, c).is_some()
                                                || self.a.classes.get(c.as_str()).is_some_and(|ci| ci.instance_proto.is_some())
                                        }
                                        _ => false,
                                    }
                                })
                        }
                        DeferredHelper::DescMemberGetter { prop, .. } => {
                            (prev_lens.3 == 0 && filter_lens.3 > 0)
                                || (prev_lens.0 < filter_lens.0
                                    && live_desc_order[prev_lens.0..].iter().any(|&id| {
                                        desc_list
                                            .get(id as usize)
                                            .is_some_and(|t| self.described_holds(t, prop))
                                    }))
                        }
                        DeferredHelper::DescClassCall { prop, .. } => {
                            (prev_lens.3 == 0 && filter_lens.3 > 0)
                                || (prev_lens.0 < filter_lens.0
                                    && live_desc_order[prev_lens.0..].iter().any(|&id| {
                                        matches!(
                                            desc_list.get(id as usize),
                                            Some(Ty::Class(cls))
                                                if !self.a.unbuilt_classes.contains(cls)
                                                    && self.a.class_member_visible(cls, prop)
                                                    && self.a.classes.get(cls).is_some_and(|ci| {
                                                        ci.methods.contains_key(prop) && ci.field(prop).is_none()
                                                    })
                                        )
                                    }))
                        }
                        DeferredHelper::OwnSymbols { .. }
                        | DeferredHelper::ShapeSpreadById { .. } => {
                            prev_lens.0 < filter_lens.0 || prev_lens.1 < filter_lens.1
                        }
                        DeferredHelper::AnyKeyCaller { prop, .. } => {
                            (prev_lens.3 == 0 && filter_lens.3 > 0)
                                || (prev_lens.1 < filter_lens.1
                                    && live_shape_order[prev_lens.1..].iter().any(|&s| {
                                        matches!(self.a.shape_ty(s), Ty::Shape(_))
                                            && crate::infer::shape_rest_slot(self.a, s).is_some()
                                    }))
                                || (prev_lens.0 < filter_lens.0
                                    && live_desc_order[prev_lens.0..].iter().any(|&id| {
                                        match desc_list.get(id as usize) {
                                            Some(Ty::Class(cls)) => {
                                                self.a.classes.get(cls).is_some_and(|ci| {
                                                    ci.field(prop).is_some()
                                                        || (!self.a.unbuilt_classes.contains(cls)
                                                            && (ci.getters.contains_key(prop)
                                                                || ci.methods.contains_key(prop)))
                                                        || self.a.proto_slot(cls, prop).is_some()
                                                        || crate::infer::class_rest_slot(self.a, cls)
                                                            .is_some()
                                                        || ci.instance_proto.is_some()
                                                })
                                            }
                                            Some(Ty::Shape(s)) => {
                                                self.a.shapes.get(*s as usize).is_some_and(|shape| {
                                                    shape.field(prop).is_some()
                                                        || shape.fields.iter().any(|f| {
                                                            crate::infer::accessor_half(&f.name)
                                                                == Some((true, prop.as_str()))
                                                        })
                                                        || self.may_hold_rest(*s)
                                                })
                                            }
                                            Some(Ty::Iface(_)) => true,
                                            Some(Ty::Fn(sig)) => {
                                                crate::infer::class_constructed(sig).is_some()
                                                    || sig.properties.is_some()
                                            }
                                            Some(Ty::Gen(..)) => {
                                                matches!(prop.as_str(), "next" | "return" | "throw")
                                            }
                                            Some(Ty::Iter(..)) => prop == "next",
                                            Some(Ty::Module(crate::loader::Dep::Builtin(
                                                "globalThis",
                                            ))) => true,
                                            _ => false,
                                        }
                                    }))
                        }
                        DeferredHelper::MapProtoGetter { .. } => {
                            prev_lens.0 < filter_lens.0 || prev_lens.2 < filter_lens.2
                        }
                        DeferredHelper::LayoutReader { document: false, shape, .. } => {
                            (prev_lens.3 == 0 && filter_lens.3 > 0)
                                || (prev_lens.0 < filter_lens.0
                                    && live_desc_order[prev_lens.0..].iter().any(|&id| {
                                        match desc_list.get(id as usize) {
                                            Some(Ty::Shape(i)) => {
                                                *i != *shape
                                                    && !self.a.same_shape_layout(*i, *shape)
                                            }
                                            Some(t @ Ty::Iface(_)) => {
                                                *t != self.a.shape_ty(*shape)
                                            }
                                            Some(t @ Ty::Class(_)) => {
                                                self.reads_into(t, *shape)
                                                    && self.discriminants_agree(
                                                        t,
                                                        &Ty::Shape(*shape),
                                                    )
                                            }
                                            _ => false,
                                        }
                                    }))
                        }
                        DeferredHelper::PropertyAdapter { prototype, presence, .. } => {
                            let inner = prototype.inner();
                            let class_hit = |c: &str| {
                                prev_lens.2 < filter_lens.2
                                    && live_class_order[prev_lens.2..].iter().any(|k| {
                                        k.as_str() == c
                                            || crate::infer::Infer::derives_from(self.a, k, c)
                                    })
                            };
                            let widened_shape_hit = |s: u32| {
                                prev_lens.1 < filter_lens.1
                                    && self.a.widened.get(&s).is_some_and(|wider| {
                                        live_shape_order[prev_lens.1..]
                                            .iter()
                                            .any(|w| *w != s && wider.contains(w))
                                    })
                            };
                            match inner {
                                Ty::Unknown | Ty::Any => prev_lens.0 < filter_lens.0,
                                Ty::Class(c) => class_hit(c),
                                Ty::Shape(s) => presence.is_some() && widened_shape_hit(*s),
                                Ty::Union(id) => {
                                    presence.is_some()
                                        && self.a.union_arms(*id).iter().any(
                                            |(_, _, member)| match member {
                                                FieldOwner::Class(c) => class_hit(c),
                                                FieldOwner::Shape(s) => widened_shape_hit(*s),
                                                _ => false,
                                            },
                                        )
                                }
                                _ => self.a.tagged_members(inner).is_some_and(|ms| {
                                    (ms.contains(&Ty::Described) && prev_lens.0 < filter_lens.0)
                                        || (presence.is_some()
                                            && ms.iter().any(|m| match m.inner() {
                                                Ty::Class(c) => class_hit(c),
                                                Ty::Shape(s) => widened_shape_hit(*s),
                                                _ => false,
                                            }))
                                }),
                            }
                        }
                        DeferredHelper::ViewOpsGetSym { .. }
                        | DeferredHelper::ViewOpsHasSym { .. } => {
                            prev_lens.0 < filter_lens.0
                                && live_desc_order[prev_lens.0..].iter().any(|&id| {
                                    !matches!(
                                        desc_list.get(id as usize),
                                        Some(Ty::Fn(sig))
                                            if sig.properties.is_none()
                                                && crate::infer::class_constructed(sig).is_none()
                                    )
                                })
                        }
                        DeferredHelper::UnionReader { .. }
                        | DeferredHelper::BoxedRecord { .. }
                        | DeferredHelper::BoxedFieldsView { .. }
                        | DeferredHelper::BoxedInstanceProps { .. }
                        | DeferredHelper::SpreadUnknown { .. }
                        | DeferredHelper::AddendKind { .. }
                        | DeferredHelper::UnknownSetter { .. }
                        | DeferredHelper::UnknownIdxSetter { .. }
                        | DeferredHelper::UnknownIdxNumSetter { .. }
                        | DeferredHelper::UnknownDeleter { .. }
                        | DeferredHelper::DescribedReader { .. }
                        | DeferredHelper::ProtoOfUnknown { .. }
                        | DeferredHelper::ObjToString { .. }
                        | DeferredHelper::InspectDescribed { .. }
                        | DeferredHelper::JsonDescribedWriter { .. }
                        | DeferredHelper::DynamicProtoSetter { .. }
                        | DeferredHelper::AssignDescribed { .. }
                        | DeferredHelper::BoxedIterator { .. }
                        | DeferredHelper::BoxedMemberStore { .. }
                        | DeferredHelper::CtorOfUnknown { .. }
                        | DeferredHelper::AnyMethodCaller { .. }
                        | DeferredHelper::AnyMethodPosCaller { .. }
                        | DeferredHelper::UnwrapIfaces { .. } => prev_lens.0 < filter_lens.0,
                        DeferredHelper::ArrayViewGet { from, to, .. }
                        | DeferredHelper::ArrayViewSet { from, to, .. } => {
                            (matches!(from.inner(), Ty::Unknown | Ty::Any)
                                || matches!(to.inner(), Ty::Unknown | Ty::Any))
                                && prev_lens.0 < filter_lens.0
                        }
                        DeferredHelper::ViewOpsGetStr { .. }
                        | DeferredHelper::ViewOpsHasOwnStr { .. }
                        | DeferredHelper::ViewOpsHasInStr { .. }
                        | DeferredHelper::ViewOpsMaterialize { .. } => false,
                        }
                    };
                    if needs_rebuild {
                        let extra_before = self.extra.len();
                        match self.materialize_deferred_helper(h) {
                            Ok(rebuilt) => {
                                let extra_delta = self.extra.len().saturating_sub(extra_before);
                                if phase && (rebuilt.blocks.len() > 2000 || extra_delta > 20) {
                                    eprintln!(
                                        "      step6 heavy helper: {} (blocks={}, +extra={})",
                                        h.name(),
                                        rebuilt.blocks.len(),
                                        extra_delta,
                                    );
                                }
                                bodies[*idx] = rebuilt;
                                pure_cache.note_replaced(*idx, &bodies[*idx]);
                                *prev_lens = next_stamp;
                                dirty_bodies.push(*idx);
                                rebuilt_count += 1;
                                changed = true;
                            }
                            Err(e) => self.record(e),
                        }
                    } else {
                        *prev_lens = next_stamp;
                    }
                }
                if phase && rebuilt_count > 0 {
                    eprintln!(
                        "      step6 rebuild: rebuilt={} +extra={}",
                        rebuilt_count,
                        self.extra.len().saturating_sub(step6_extra_before),
                    );
                }
                if !self.extra.is_empty() {
                    round_extra += self.extra.len();
                    bodies.extend(std::mem::take(&mut self.extra));
                    changed = true;
                }
            }

            // 7. Once live views/recasts/witnesses/helpers have converged, settle
            //    any live deferred constructor unboxers (which inspect `self.witnesses`).
            if !changed && !self.deferred_ctor_unboxers.is_empty() {
                let mut ready = Vec::new();
                let mut pending = Vec::new();
                for item in std::mem::take(&mut self.deferred_ctor_unboxers) {
                    if live.bodies.contains(&item.0) {
                        ready.push(item);
                    } else {
                        pending.push(item);
                    }
                }
                self.deferred_ctor_unboxers = pending;
                for (name, of, target) in ready {
                    let body = self.build_fn_unbox_body(&name, &of, &target, Repr::F64);
                    let idx = bodies.len();
                    bodies.push(body);
                    materialized_helpers.push((
                        DeferredHelper::FnUnbox { name, of, target, wr: Repr::F64 },
                        idx,
                        filter_lens,
                    ));
                    changed = true;
                }
                if !self.extra.is_empty() {
                    round_extra += self.extra.len();
                    bodies.extend(std::mem::take(&mut self.extra));
                    changed = true;
                }
            }

            if phase {
                eprintln!(
                    "      settle round {settle_round}: bodies={} live_bodies={} live_shapes={} live_classes={} deferred_helpers={} extra={}",
                    bodies.len(),
                    live.bodies.len(),
                    live.shapes.len(),
                    live.classes.len(),
                    self.deferred_helpers.len(),
                    round_extra,
                );
            }
            if !changed {
                break;
            }
        }
        self.live_descs_filter = None;
        self.live_desc_entries = None;
        self.live_desc_class_ancestors.clear();
        self.live_shapes_filter = None;
        self.live_classes_filter = None;
    }

    /// Cheap, sound upper-bound check for whether a newly live described type `t`
    /// can possibly add an arm to a `ViewUnbox` / `UnknownAsSum` interface view.
    fn view_unbox_delta_may_admit(&self, t: &Ty, shape: u32) -> bool {
        if !t.is_ptr() {
            return false;
        }
        let sh = &self.a.shapes[shape as usize];
        if let Ty::Fn(sig) = t
            && !sig.construct
            && !sig.callable_constructor
            && !sig.abstract_construct
            && sig.properties.is_none()
            && crate::infer::class_constructed(sig).is_none()
        {
            return sh.index_value.is_none()
                && sh.fields.iter().all(|f| {
                    f.optional
                        || f.ty.is_opt()
                        || matches!(
                            f.name.as_str(),
                            "name" | "length" | "prototype" | "bind" | "call" | "apply" | "toString"
                        )
                });
        }
        let view = Ty::Iface(shape);
        if let Ty::Class(c) = t {
            let mut cur = Some(c.as_str());
            let mut depth = 0usize;
            while let Some(name) = cur {
                let cty = Ty::Class(name.to_string());
                if self.discriminants_agree(&cty, &view) {
                    let open = crate::infer::class_rest_slot(self.a, name).is_some()
                        || self
                            .a
                            .classes
                            .get(name)
                            .is_none_or(|ci| ci.instance_proto.is_some());
                    if open {
                        return true;
                    }
                    let has_witness = self.view_tables.get(&shape).is_some_and(|syms| {
                        syms.iter()
                            .any(|sym| self.witnesses.get(sym).is_some_and(|w| w.receiver == cty))
                    });
                    if has_witness {
                        return true;
                    }
                    let required_ok = sh.fields.iter().all(|f| {
                        if f.optional
                            || f.ty.is_opt()
                            || matches!(f.ty.inner(), Ty::Unknown | Ty::Any)
                        {
                            return true;
                        }
                        let fname = match crate::infer::accessor_half(&f.name) {
                            Some((_, p)) => p,
                            None => f.name.as_str(),
                        };
                        fname.starts_with("@@")
                            || matches!(
                                fname,
                                "toString" | "valueOf" | "hasOwnProperty" | "constructor"
                            )
                            || self.a.data_member(&cty, fname).is_some()
                            || self.a.data_member(&cty, &f.name).is_some()
                            || (matches!(f.ty.inner(), Ty::Fn(_))
                                && (self.a.bound_method(&cty, fname).is_some()
                                    || self.a.bound_method(&cty, &f.name).is_some()))
                    });
                    if required_ok {
                        return true;
                    }
                }
                depth += 1;
                if depth > 64 {
                    return true;
                }
                cur = self.a.classes.get(name).and_then(|ci| ci.base.as_deref());
            }
            return false;
        }
        if !self.discriminants_agree(t, &view) {
            return false;
        }
        if let Ty::Shape(s) = t
            && crate::infer::shape_rest_slot(self.a, *s).is_none()
        {
            let required_ok = sh.fields.iter().all(|f| {
                if f.optional || f.ty.is_opt() {
                    return true;
                }
                let fname = match crate::infer::accessor_half(&f.name) {
                    Some((_, p)) => p,
                    None => f.name.as_str(),
                };
                fname.starts_with("@@")
                    || matches!(
                        fname,
                        "toString" | "valueOf" | "hasOwnProperty" | "constructor"
                    )
                    || self.a.data_member(t, fname).is_some()
                    || self.a.data_member(t, &f.name).is_some()
            });
            if !required_ok {
                return false;
            }
        }
        true
    }

    fn materialize_deferred_helper(&mut self, helper: &DeferredHelper) -> R<Body> {
        trait IntoHelperBody {
            fn into_helper_body(self) -> R<Body>;
        }
        impl IntoHelperBody for Body {
            fn into_helper_body(self) -> R<Body> {
                Ok(self)
            }
        }
        impl IntoHelperBody for R<Body> {
            fn into_helper_body(self) -> R<Body> {
                self
            }
        }
        match helper {
            DeferredHelper::FnUnbox { name, of, target, wr } => {
                self.build_fn_unbox_body(name, of, target, *wr).into_helper_body()
            }
            DeferredHelper::FnToErased { name } => {
                self.build_fn_to_erased_body(name).into_helper_body()
            }
            DeferredHelper::ViewUnbox { name, of, shape, wr } => {
                self.build_view_unbox_body(name, of, *shape, *wr).into_helper_body()
            }
            DeferredHelper::TaggedConvert { name, pair } => {
                self.build_tagged_converter_body(name, pair).into_helper_body()
            }
            DeferredHelper::UnknownFnCall { name, n_pos } => {
                self.build_unknown_fn_caller_body(name, *n_pos).into_helper_body()
            }
            DeferredHelper::DescClassCall { name, prop } => {
                self.build_desc_class_caller_body(name, prop).into_helper_body()
            }
            DeferredHelper::AnyMethodCaller { name } => {
                self.build_any_method_caller_body(name).into_helper_body()
            }
            DeferredHelper::AnyKeyCaller { name, prop, n_pos } => {
                self.build_any_key_caller_body(name, prop, *n_pos).into_helper_body()
            }
            DeferredHelper::AnyMethodPosCaller { name, n_pos } => {
                self.build_any_method_pos_body(name, *n_pos).into_helper_body()
            }
            DeferredHelper::DescHasField { name, prop, of } => {
                self.build_desc_has_field_body(name, prop, of).into_helper_body()
            }
            DeferredHelper::UnknownAsSum { name, sum } => {
                self.build_unknown_as_sum_body(name, *sum).into_helper_body()
            }
            DeferredHelper::LayoutReader { name, shape, document } => {
                self.build_layout_reader_body(name, *shape, *document).into_helper_body()
            }
            DeferredHelper::UnionReader { name, union_id } => {
                self.build_union_reader_body(name, *union_id).into_helper_body()
            }
            DeferredHelper::BoxedRecord { name, include_instances } => {
                self.build_boxed_record_body(name, *include_instances).into_helper_body()
            }
            DeferredHelper::BoxedFieldsView { name } => {
                self.build_boxed_fields_view_body(name).into_helper_body()
            }
            DeferredHelper::ViewOpsGetStr { name } => {
                self.build_view_ops_get_str_body(name).into_helper_body()
            }
            DeferredHelper::ViewOpsHasOwnStr { name } => {
                self.build_view_ops_has_str_body(name, false).into_helper_body()
            }
            DeferredHelper::ViewOpsHasInStr { name } => {
                self.build_view_ops_has_str_body(name, true).into_helper_body()
            }
            DeferredHelper::ViewOpsGetSym { name } => {
                self.build_view_ops_get_sym_body(name).into_helper_body()
            }
            DeferredHelper::ViewOpsHasSym { name } => {
                self.build_view_ops_has_sym_body(name).into_helper_body()
            }
            DeferredHelper::ViewOpsMaterialize { name } => {
                self.build_view_ops_materialize_body(name).into_helper_body()
            }
            DeferredHelper::BoxedInstanceProps { name } => {
                self.build_boxed_instance_props_body(name).into_helper_body()
            }
            DeferredHelper::SpreadUnknown { name, target } => {
                self.build_spread_unknown_body(name, target).into_helper_body()
            }
            DeferredHelper::ShapeSpreadById { name } => {
                self.build_shape_spread_by_id_body(name).into_helper_body()
            }
            DeferredHelper::TaggedStringer { name, ty } => {
                self.build_tagged_stringer_body(name, ty).into_helper_body()
            }
            DeferredHelper::AddendKind { name } => {
                self.build_addend_kind_body(name).into_helper_body()
            }
            DeferredHelper::UnknownSetter { name } => {
                self.build_unknown_setter_body(name).into_helper_body()
            }
            DeferredHelper::UnknownIdxSetter { name } => {
                self.build_unknown_idx_setter_body(name).into_helper_body()
            }
            DeferredHelper::UnknownIdxNumSetter { name } => {
                self.build_unknown_idx_num_setter_body(name).into_helper_body()
            }
            DeferredHelper::UnknownDeleter { name } => {
                self.build_unknown_deleter_body(name).into_helper_body()
            }
            DeferredHelper::PropertyAdapter { name, prototype, presence } => {
                self.build_property_adapter_body(name, prototype, *presence).into_helper_body()
            }
            DeferredHelper::DescMemberGetter { name, prop, mode, any_rest } => {
                self.build_desc_member_getter_body(name, prop, *mode, *any_rest).into_helper_body()
            }
            DeferredHelper::DescRestGetter { name, mode } => {
                self.build_desc_rest_getter_body(name, *mode).into_helper_body()
            }
            DeferredHelper::DescribedReader { name, presence } => {
                self.build_described_reader_body(name, *presence).into_helper_body()
            }
            DeferredHelper::ProtoOfUnknown { name } => {
                self.build_proto_of_unknown_body(name).into_helper_body()
            }
            DeferredHelper::ObjToString { name } => {
                self.build_obj_to_string_body(name).into_helper_body()
            }
            DeferredHelper::InspectDescribed { name } => {
                self.build_inspect_described_body(name).into_helper_body()
            }
            DeferredHelper::JsonDescribedWriter { name, compact } => {
                self.build_json_described_writer_body(name, *compact).into_helper_body()
            }
            DeferredHelper::JsonLayoutWriter { name, shape, compact } => {
                self.build_json_layout_writer_body(name, *shape, *compact).into_helper_body()
            }
            DeferredHelper::DynamicProtoSetter { name } => {
                self.build_dynamic_prototype_setter_body(name).into_helper_body()
            }
            DeferredHelper::AssignDescribed { name } => {
                self.build_assign_described_body(name).into_helper_body()
            }
            DeferredHelper::OwnSymbols { name } => {
                self.build_own_symbols_body(name).into_helper_body()
            }
            DeferredHelper::TaggedNumberer { name, ty } => {
                self.build_tagged_numberer_body(name, ty).into_helper_body()
            }
            DeferredHelper::BoxedIterator { name, elem } => {
                self.build_boxed_iterator_body(name, elem).into_helper_body()
            }
            DeferredHelper::DynamicCall { name, signature } => {
                self.build_dynamic_call_body(name, signature).into_helper_body()
            }
            DeferredHelper::BoxedMemberStore { name, member } => {
                self.build_boxed_member_store_body(name, member).into_helper_body()
            }
            DeferredHelper::CtorOfUnknown { name } => {
                self.build_ctor_of_unknown_body(name).into_helper_body()
            }
            DeferredHelper::UnwrapIfaces { name } => {
                self.build_unwrap_ifaces_body(name).into_helper_body()
            }
            DeferredHelper::MapProtoGetter { name } => {
                self.build_map_proto_getter_body(name).into_helper_body()
            }
            DeferredHelper::ArrayViewGet { name, from, to } => {
                self.build_array_view_get(name, from, to).into_helper_body()
            }
            DeferredHelper::ArrayViewSet { name, from, to } => {
                self.build_array_view_set(name, from, to).into_helper_body()
            }
            DeferredHelper::DetachableThunk { name, cls, member, sig, env_shape } => {
                self.build_detachable_body(name, cls, member, sig, *env_shape)
                    .into_helper_body()
            }
        }
    }

    /// Emit unreachable stubs for statically referenced methods/functions whose
    /// declarations live only in ambient `.d.ts` files (no AST body — e.g.
    /// generic methods of `unbuilt_classes` referenced in dead branches like
    /// `if (this.parentRenderLayer) this.parentRenderLayer.detach(this)`).
    fn stub_unbuilt_methods(&self, bodies: &mut Vec<Body>) {
        let mut defined: HashSet<String> = bodies.iter().map(|b| b.name.clone()).collect();
        let mut sigs: HashMap<String, (Option<String>, &crate::infer::FnSig)> = HashMap::default();
        for (cname, ci) in &self.a.classes {
            for sig in ci.methods.values().chain(ci.getters.values()).chain(ci.setters.values()) {
                let bare = sig.ll_name.trim_start_matches('@').to_string();
                if !defined.contains(&bare) {
                    sigs.entry(bare).or_insert((Some(cname.clone()), sig));
                }
            }
        }
        for sig in self.a.fns.values() {
            let bare = sig.ll_name.trim_start_matches('@').to_string();
            if bare.starts_with("ts.wasm.") {
                continue;
            }
            if !defined.contains(&bare) {
                sigs.entry(bare).or_insert((None, sig));
            }
        }
        if sigs.is_empty() {
            return;
        }
        let mut needed: Vec<String> = Vec::new();
        let mut note = |sym: &str| {
            let bare = sym.trim_start_matches('@');
            if !defined.contains(bare) && sigs.contains_key(bare) {
                defined.insert(bare.to_string());
                needed.push(bare.to_string());
            }
        };
        for body in bodies.iter() {
            for blk in &body.blocks {
                for st in &blk.stmts {
                    match &st.kind {
                        StmtKind::Assign(_, RValue::Call { func: Callee::Static(s), .. })
                        | StmtKind::Eval(RValue::Call { func: Callee::Static(s), .. }) => note(s),
                        StmtKind::Assign(_, RValue::Closure { func, .. })
                        | StmtKind::Eval(RValue::Closure { func, .. }) => note(func),
                        _ => {}
                    }
                }
                if let Term::Call { func: Callee::Static(s), .. } = &blk.term {
                    note(s);
                }
            }
        }
        for bare in needed {
            let Some((class_opt, sig)) = sigs.get(&bare).cloned() else { continue };
            let ret = if sig.is_async || sig.is_generator {
                (sig.call_result(), Repr::F64)
            } else {
                (sig.ret.clone(), sig.ret_repr)
            };
            let mut body = Body::new(bare, ret);
            body.small = true;
            if let Some(cname) = class_opt {
                body.self_class = Some(cname.clone());
                let this = body.new_local(Ty::Class(cname), Repr::F64, Some("this".into()));
                body.params.push(this);
            }
            for (i, ty) in sig.params.iter().enumerate() {
                let repr = sig.param_repr.get(i).copied().unwrap_or(Repr::F64);
                let l = body.new_local(ty.clone(), repr, None);
                body.params.push(l);
            }
            if sig.takes_argc() {
                let argc = body.new_local(Ty::Num, Repr::Int, Some("argc".into()));
                body.params.push(argc);
                body.argc = Some(argc);
            }
            body.blocks.push(Block {
                stmts: Vec::new(),
                term: Term::Unreachable,
                span: Span::default(),
                catches: false,
                unlikely: true,
            });
            bodies.push(body);
        }
    }

    /// Every module's top level, in dependency order, as one body. A module
    /// that another one imports has to have run before the statement that
    /// reads what it produced, and that order is the only thing that makes a
    /// top-level binding readable across the boundary without a global.
    pub fn build_main(&mut self) -> R<Body> {
        self.build_main_with(None)
    }

    fn build_main_with(&mut self, lazy_state: Option<&mut PendingLazyState>) -> R<Body> {
        let files = self.main_files();
        self.build_top_level("main".into(), &files, lazy_state)
    }

    /// One body per worker entry point, which is the whole of what makes a
    /// worker a thread rather than an isolate: `new Worker("./w.ts")` names a
    /// function this binary already has.
    ///
    /// Shaped exactly like `main` and built by the same walk, because it is
    /// the same thing one rung along: every module body the second thread
    /// runs, in dependency order, as one function. What differs is that the
    /// bindings those bodies write are per thread, which `Builder::is_worker`
    /// decides and `globals_of` writes down.
    pub fn build_workers(&mut self) -> R<Vec<Body>> {
        self.build_workers_with(None)
    }

    fn build_workers_with(&mut self, mut lazy_state: Option<&mut PendingLazyState>) -> R<Vec<Body>> {
        let mut out = Vec::new();
        for entry in self.worker_entries() {
            let files = self.worker_files(entry);
            let name = crate::build::worker_body_name(entry);
            let built = self.build_top_level(name, &files, lazy_state.as_deref_mut());
            out.extend(self.kept(built));
            out.push(self.build_worker_end(entry));
        }
        Ok(out)
    }

    /// What a worker's module bodies bound, let go, as a body of its own.
    ///
    /// A module global is never released in `main` and must not be: it holds
    /// its value for the program and the process ending is what releases it. A
    /// worker's thread ends while the process runs, so one it left holding a
    /// value is a leak that grows with the number of workers started, which
    /// `tests/leaks/workers.ts` is what caught.
    ///
    /// A store rather than a release, because the builder never writes one:
    /// overwriting a counted global is already how the counting pass is told
    /// the old value is finished with.
    ///
    /// Every worker global is cleared rather than only this worker's. The cost
    /// is a store of a null over a null for another worker's file, which on
    /// this thread is the zero it was initialised to, and what it buys is not
    /// having to ask which file a global came from twice.
    fn build_worker_end(&mut self, entry: FileId) -> Body {
        self.body = Body::new(crate::build::worker_end_name(entry), (Ty::Void, Repr::Int));
        self.body.is_worker = true;
        self.body.is_teardown = true;
        let block = self.fresh();
        self.reachable.clear();
        self.start_entry(block);
        for (name, (ty, repr)) in self.worker_globals.clone() {
            let zero = zero_of(&ty, repr);
            self.emit(StmtKind::Assign(Place::Global(name), RValue::Use(zero)));
        }
        self.terminate(Term::Return(None));
        std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int)))
    }

    fn build_top_level(
        &mut self,
        name: String,
        files: &[FileId],
        lazy_state: Option<&mut PendingLazyState>,
    ) -> R<Body> {
        let worker = name != "main";
        // A page cannot wait, and a module's top-level `await` is otherwise a
        // wait: with no coroutine around it, `coro::split` lowers it to
        // `ts_await`, which pumps the loop until the promise settles, and a
        // promise a frame settles never can from inside that pump. So under a
        // browser the top level is a coroutine of its own with no arguments,
        // `main.body`, and `main` is the spawn of it: the body runs to its
        // first `await` inside the spawn, exactly as an async function does,
        // and the rest of it runs from the turns the page drives, which is
        // node's own shape for a module's top level. A worker keeps its own
        // loop and its own thread and needs none of this.
        if !worker && self.a.target.browser {
            let frame = self.frames.len() as u32;
            self.frames.push(Vec::new());
            self.frame_of.insert("main".into(), frame);
            self.body = Body::new("main.body".into(), (Ty::Void, Repr::Int));
            self.body.is_async = true;
            self.body.coroutine = Some(Coroutine { frame, param_lls: Vec::new(), state_slot: None });
            let fr = self.body.new_local(Ty::Undef, Repr::F64, Some("frame".into()));
            self.body.params.push(fr);
            let entry = self.fresh();
            self.reachable.clear();
            self.start_entry(entry);
            self.top_level_statements(files, lazy_state)?;
            self.terminate(Term::Return(None));
            let coroutine = std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int)));
            self.extra.push(coroutine);

            self.body = Body::new(name, (Ty::Void, Repr::Int));
            self.body.is_entry = true;
            let entry = self.fresh();
            self.reachable.clear();
            self.start_entry(entry);
            let fr = self.into_temp(
                RValue::Call {
                    func: Callee::Runtime("ts_alloc"),
                    args: vec![Operand::Const(Const::FrameSize(frame))],
                },
                Ty::Undef,
                Repr::F64,
            );
            self.used_rt.insert("ts_alloc");
            self.used_rt.insert("ts_spawn");
            let call = self.rt_call(
                "ts_spawn",
                vec![
                    Operand::Const(Const::FnRef("main.body".into())),
                    fr,
                    Operand::Const(Const::FnRef(format!("ts.drop.Frame.{frame}"))),
                    Operand::Const(Const::ValueOps(Ty::Void)),
                ],
                Ty::Promise(Arc::new(Ty::Void)),
                Repr::F64,
            );
            let _promise = self.into_temp(call, Ty::Promise(Arc::new(Ty::Void)), Repr::F64);
            self.terminate(Term::Return(None));
            return Ok(std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int))));
        }
        self.body = Body::new(name, (Ty::Void, Repr::Int));
        self.body.is_entry = !worker;
        self.body.is_worker = worker;
        let entry = self.fresh();
        self.reachable.clear();
        self.start_entry(entry);
        self.top_level_statements(files, lazy_state)?;
        self.terminate(Term::Return(None));
        Ok(std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int))))
    }

    /// Whether `f` is an embedded `lib/node/` module whose top level consists
    /// purely of declarations (no bare statements or static blocks), so its
    /// top-level initialisers can be split into a demand-driven `lazy_init`
    /// body and skipped when no live code reads any binding it initialises.
    fn is_pure_node_lib(&self, f: FileId) -> bool {
        let unit = self.graph.unit(f);
        let node_dir = crate::runtime_dir().join("lib/node");
        if !unit.path.starts_with(&node_dir) {
            return false;
        }
        if self.a.wasm.iter().any(|w| w.importer == Some(f)) {
            return false;
        }
        let pure_class = |c: &oxc_ast::ast::Class<'_>| {
            c.body.body.iter().all(|el| !matches!(el, oxc_ast::ast::ClassElement::StaticBlock(_)))
        };
        let pure_var = |v: &oxc_ast::ast::VariableDeclaration<'_>| {
            v.declarations.iter().all(|d| matches!(d.id, BindingPattern::BindingIdentifier(_)))
        };
        for top in crate::loader::top_level(&unit.program.body) {
            if let Some((c, _)) = top.as_class() {
                if !c.declare && !pure_class(c) {
                    return false;
                }
                continue;
            }
            let Some(stmt) = top.as_stmt() else { continue };
            match stmt {
                Statement::ImportDeclaration(_)
                | Statement::ExportNamedDeclaration(_)
                | Statement::ExportFromDeclaration(_)
                | Statement::ExportAllDeclaration(_)
                | Statement::ExportDefaultDeclaration(_)
                | Statement::FunctionDeclaration(_)
                | Statement::TSTypeAliasDeclaration(_)
                | Statement::TSInterfaceDeclaration(_)
                | Statement::TSEnumDeclaration(_)
                | Statement::TSNamespaceDeclaration(_)
                | Statement::TSGlobalDeclaration(_)
                | Statement::TSExternalModuleDeclaration(_) => {}
                Statement::VariableDeclaration(v) if pure_var(v) => {}
                Statement::ClassDeclaration(c) if c.declare || pure_class(c) => {}
                _ => return false,
            }
        }
        true
    }

    /// Whether `f` declares any non-ambient top-level class with a `static { ... }` block.
    fn has_static_block(&self, f: FileId) -> bool {
        let unit = self.graph.unit(f);
        let has_sb = |c: &oxc_ast::ast::Class<'_>| {
            !c.declare && c.body.body.iter().any(|el| matches!(el, oxc_ast::ast::ClassElement::StaticBlock(_)))
        };
        for top in crate::loader::top_level(&unit.program.body) {
            if let Some((c, _)) = top.as_class()
                && has_sb(c)
            {
                return true;
            }
            if let Some(Statement::ClassDeclaration(c)) = top.as_stmt()
                && has_sb(c)
            {
                return true;
            }
        }
        false
    }

    /// Whether `f` belongs to a dependency package whose `package.json`
    /// explicitly marks `f` side-effect-free and is safe to defer as a
    /// demand-driven `lazy_init` body.
    fn is_lazy_side_effect_free_pkg(&self, f: FileId) -> bool {
        !self.a.target.browser
            && self.graph.unit_is_side_effect_free(f)
            && !self.a.wasm.iter().any(|w| w.importer == Some(f))
            && !self.has_static_block(f)
    }

    /// Whether a freshly built module-init body mutates function properties or
    /// prototypes on a global binding that this body itself does not write
    /// (i.e. a class or function imported from another module).
    fn mutates_external_fn_props(body: &Body) -> bool {
        let mut written_globals: HashSet<&str> = HashSet::default();
        let mut def_count: Vec<u32> = vec![0; body.locals.len()];
        let mut def_loc: Vec<Option<(BlockId, usize)>> = vec![None; body.locals.len()];
        for (b, blk) in body.blocks.iter().enumerate() {
            let b = b as BlockId;
            for (i, st) in blk.stmts.iter().enumerate() {
                if let StmtKind::Assign(Place::Global(g), _) = &st.kind {
                    written_globals.insert(g.as_str());
                } else if let StmtKind::Assign(Place::Local(l), _) = &st.kind {
                    def_count[*l as usize] += 1;
                    def_loc[*l as usize] = Some((b, i));
                }
            }
            match &blk.term {
                Term::Call { dest: Some(Place::Global(g)), .. }
                | Term::Await { dest: Some(Place::Global(g)), .. } => {
                    written_globals.insert(g.as_str());
                }
                Term::Call { dest: Some(Place::Local(l)), .. }
                | Term::Await { dest: Some(Place::Local(l)), .. } => {
                    def_count[*l as usize] += 1;
                }
                _ => {}
            }
        }
        let traces_external_global = |start: &Operand| -> bool {
            let mut cur_local = match start {
                Operand::Copy(Place::Global(g)) | Operand::Move(Place::Global(g)) => {
                    return !written_globals.contains(g.as_str());
                }
                Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)) => *l,
                _ => return false,
            };
            let mut seen: HashSet<LocalId> = HashSet::default();
            loop {
                if !seen.insert(cur_local) || def_count[cur_local as usize] != 1 {
                    return false;
                }
                let Some((db, di)) = def_loc[cur_local as usize] else { return false };
                let StmtKind::Assign(Place::Local(_), rv) = &body.blocks[db as usize].stmts[di].kind else {
                    return false;
                };
                match rv {
                    RValue::Load(Place::Global(g))
                    | RValue::Use(Operand::Copy(Place::Global(g)) | Operand::Move(Place::Global(g))) => {
                        return !written_globals.contains(g.as_str());
                    }
                    RValue::Load(Place::Local(src))
                    | RValue::Use(Operand::Copy(Place::Local(src)) | Operand::Move(Place::Local(src))) => {
                        cur_local = *src;
                    }
                    _ => return false,
                }
            }
        };
        let is_fn_prop_mut = |func: &Callee, args: &[Operand]| -> bool {
            matches!(
                func,
                Callee::Runtime("ts_function_property_set" | "ts_function_property_set_prototype")
            ) && args.first().is_some_and(&traces_external_global)
        };
        for blk in &body.blocks {
            for st in &blk.stmts {
                match &st.kind {
                    StmtKind::Assign(_, RValue::Call { func, args })
                    | StmtKind::Eval(RValue::Call { func, args })
                        if is_fn_prop_mut(func, args) =>
                    {
                        return true;
                    }
                    _ => {}
                }
            }
            if let Term::Call { func, args, .. } = &blk.term
                && is_fn_prop_mut(func, args)
            {
                return true;
            }
        }
        false
    }

    /// Emit a single top-level item of `self.file` into `self.body`.
    /// Returns `Ok(false)` when a refused statement aborts the rest of the file.
    fn emit_top_item(&mut self, top: &crate::loader::Top<'a>) -> R<bool> {
        // A class body is evaluated where it is written, and what that
        // runs is its static initialisers.
        if let Some((class, name)) = top.as_class() {
            if class.declare {
                return Ok(true);
            }
            // A generic class runs its static initialisers once, into
            // the instantiation that holds them for every other.
            let f = self.file;
            let home = || {
                let decl = self.a.generic_class_decls.get(f as usize)?.get(name)?;
                self.a.static_home.get(decl).cloned()
            };
            let Some(key) = self.class_key(name).cloned().or_else(home) else { return Ok(true) };
            if self.a.class_closures.get(&key).is_some_and(|local| local.global) {
                let (value, _, _) = self.constructor_definition(&key, class.span)?;
                self.emit(StmtKind::Assign(Place::Global(Self::constructor_global(&key)), value));
            }
            self.static_inits(class, &key, None)?;
            return Ok(true);
        }
        // Declarations are emitted as their own bodies elsewhere.
        let Some(stmt) = top.as_stmt() else { return Ok(true) };
        if is_noop_top_item(top) {
            return Ok(true);
        }
        // A scope is what a `using` disposes at the end of, and the
        // top level of a module is not one this builder walks as a
        // list: the statements come from several files and the
        // declarations among them are emitted as bodies of their own.
        // A block is, and wrapping the declaration in one is what says
        // where the disposal belongs.
        if crate::build::is_using(stmt) {
            return err(
                self.file,
                stmt.span(),
                "`using` at the top level of a module is not built; put it in a \
                 block, whose closing brace is then where it is disposed",
            );
        }
        // A top-level declaration that was refused binds nothing, and
        // the rest of its module reads what it would have bound; the
        // next module is another program's worth of statements.
        let mark = self.mark();
        if let Err(e) = self.stmt(stmt) {
            self.record(e);
            self.rewind(mark);
            return Ok(false);
        }
        Ok(true)
    }

    /// Emit the top-level statements of one file into `self.body`.
    fn emit_file_top_level(&mut self, f: FileId) -> R<()> {
        self.file = f;
        self.instantiate_wasm_at(f)?;
        let body = &self.graph.unit(f).program.body;
        for top in crate::loader::top_level(body) {
            if !self.emit_top_item(&top)? {
                break;
            }
        }
        Ok(())
    }

    /// Whether `f` declares any runtime top-level binding that was not
    /// registered in `self.globals` (for example a `void`-typed binding),
    /// meaning statements in `f` must share one frame instead of being split.
    fn has_unregistered_top_binding(&mut self, f: FileId) -> bool {
        let saved_file = self.file;
        self.file = f;
        let body = &self.graph.unit(f).program.body;
        let mut unregistered = false;
        let check_decl = |me: &Self, decl: &VariableDeclaration<'_>| -> bool {
            if decl.declare || decl.kind == VariableDeclarationKind::Using {
                return false;
            }
            for d in &decl.declarations {
                if me.a.js_enum_decls.contains(&d.node_id())
                    || me.module_binding(d)
                    || matches!(
                        d.init.as_ref().map(Expression::without_parentheses),
                        Some(Expression::ClassExpression(class)) if class.type_parameters.is_some()
                    )
                {
                    continue;
                }
                let mut idents = Vec::new();
                walk_binding_idents(&d.id, &mut idents);
                for id in idents {
                    if let Some(sym) = me.sym_of(id)
                        && !me.globals.contains_key(&sym)
                    {
                        return true;
                    }
                }
            }
            false
        };
        for top in crate::loader::top_level(body) {
            if let Some(Statement::VariableDeclaration(decl)) = top.as_stmt()
                && check_decl(self, decl)
            {
                unregistered = true;
                break;
            }
        }
        if !unregistered {
            let mut hoisted = Vec::new();
            walk_hoisted_vars_in(body, &mut hoisted);
            for decl in hoisted {
                if check_decl(self, decl) {
                    unregistered = true;
                    break;
                }
            }
        }
        self.file = saved_file;
        unregistered
    }

    /// If `top` is a top-level `const` / `export const` declaration whose
    /// bindings are all simple module globals safe to lower on demand, return
    /// the global names it writes. Caller must have `self.file == f`.
    fn eligible_lazy_const_globals(&self, top: &crate::loader::Top<'_>) -> Option<Vec<String>> {
        let Statement::VariableDeclaration(decl) = top.as_stmt()? else { return None };
        if decl.kind != VariableDeclarationKind::Const || decl.declare || decl.declarations.is_empty() {
            return None;
        }
        let mut globals = Vec::with_capacity(decl.declarations.len());
        for d in &decl.declarations {
            if self.a.js_enum_decls.contains(&d.node_id())
                || self.module_binding(d)
                || self.a.proto_objects.contains_key(&d.node_id())
            {
                return None;
            }
            let init = d.init.as_ref()?;
            if expr_contains_class(init) {
                return None;
            }
            let BindingPattern::BindingIdentifier(id) = &d.id else {
                return None;
            };
            let sym = self.sym_of(id)?;
            if self.a.local_instances.contains_key(&(0, sym)) {
                return None;
            }
            let (gname, _, _) = self.globals.get(&sym)?;
            globals.push(gname.clone());
        }
        if globals.is_empty() { None } else { Some(globals) }
    }

    /// Every module global declared in `f` (top-level bindings + class
    /// constructor/static/proto globals), returned as both a lookup set and a
    /// deterministic list.
    fn collect_file_globals(&mut self, f: FileId) -> (HashSet<String>, Vec<String>) {
        let saved_file = self.file;
        self.file = f;
        let mut set: HashSet<String> = HashSet::default();
        let mut list: Vec<String> = Vec::new();
        let mut push = |g: String| {
            if set.insert(g.clone()) {
                list.push(g);
            }
        };
        let body = &self.graph.unit(f).program.body;
        let mut idents = Vec::new();
        for top in crate::loader::top_level(body) {
            if let Some((class, name)) = top.as_class() {
                if class.declare {
                    continue;
                }
                let home = || {
                    let decl = self.a.generic_class_decls.get(f as usize)?.get(name)?;
                    self.a.static_home.get(decl).cloned()
                };
                if let Some(key) = self.class_key(name).cloned().or_else(home) {
                    if self.a.class_closures.get(&key).is_some_and(|local| local.global) {
                        push(Self::constructor_global(&key));
                    }
                    if let Some(ci) = self.a.classes.get(&key) {
                        let on_value = self.a.statics_on_value(&key);
                        for sf in ci.statics.iter().filter(|_| !on_value) {
                            push(Analysis::static_global(&key, &sf.name));
                        }
                        for pf in &ci.proto {
                            push(Analysis::proto_global(&key, &pf.name));
                        }
                    }
                }
                continue;
            }
            if let Some(Statement::VariableDeclaration(decl)) = top.as_stmt() {
                for d in &decl.declarations {
                    walk_binding_idents(&d.id, &mut idents);
                }
            }
        }
        let mut hoisted = Vec::new();
        walk_hoisted_vars_in(body, &mut hoisted);
        for decl in hoisted {
            for d in &decl.declarations {
                walk_binding_idents(&d.id, &mut idents);
            }
        }
        for id in idents {
            if let Some(sym) = self.sym_of(id)
                && let Some((gname, _, _)) = self.globals.get(&sym)
            {
                push(gname.clone());
            }
        }
        self.file = saved_file;
        (set, list)
    }

    /// Split a `"sideEffects": false` package file into demand-driven
    /// per-statement `ts.init.g.<f>.<stmt_idx>` stubs (lowered only when
    /// live code reads one of their globals) interleaved in exact source
    /// order with non-deferred chunks `ts.init.file.<f>.<chunk>`.
    fn emit_lazy_pkg_file(&mut self, f: FileId, lazy_state: &mut PendingLazyState) -> R<Vec<String>> {
        let saved_file = self.file;
        self.file = f;
        let body = &self.graph.unit(f).program.body;
        let tops = crate::loader::top_level(body);
        let (file_globals_set, file_globals_list) = self.collect_file_globals(f);
        let mut calls: Vec<String> = Vec::new();
        let mut pending_chunk: Vec<usize> = Vec::new();
        let mut chunk_seq: usize = 0;

        let flush_chunk = |me: &mut Self,
                           pending_chunk: &mut Vec<usize>,
                           chunk_seq: &mut usize,
                           calls: &mut Vec<String>|
         -> R<()> {
            if pending_chunk.is_empty() {
                return Ok(());
            }
            let chunk_indices = std::mem::take(pending_chunk);
            let chunk_name = format!("ts.init.file.{f}.{}", *chunk_seq);
            *chunk_seq += 1;
            let chunk_has_side_stmt = chunk_indices.iter().any(|&idx| {
                let top = &tops[idx];
                top.as_class().is_none()
                    && !matches!(top.as_stmt(), Some(Statement::VariableDeclaration(_)))
            });
            let saved = me.swap_out();
            me.body = Body::new(chunk_name.clone(), (Ty::Void, Repr::Int));
            me.body.is_module_init = true;
            me.body.lazy_init = true;
            let entry = me.fresh();
            me.start_entry(entry);
            me.file = f;
            let mut res: R<()> = Ok(());
            for idx in chunk_indices {
                match me.emit_top_item(&tops[idx]) {
                    Ok(true) => {}
                    Ok(false) => break,
                    Err(e) => {
                        res = Err(e);
                        break;
                    }
                }
            }
            let empty = me.body.blocks.len() == 1
                && me.body.blocks[0].stmts.is_empty()
                && !me.dead;
            if !me.dead {
                me.terminate(Term::Return(None));
            }
            let mut built = std::mem::replace(&mut me.body, Body::new(String::new(), (Ty::Void, Repr::Int)));
            me.swap_in(saved);
            res?;
            if empty {
                return Ok(());
            }
            if Self::mutates_external_fn_props(&built) {
                built.lazy_init = false;
            } else {
                let (written, read) = crate::mir::body_global_accesses(&built);
                if chunk_has_side_stmt || written.is_empty() {
                    let same_file_reads: Vec<String> = read
                        .into_iter()
                        .filter(|g| file_globals_set.contains(g) && !written.contains(g))
                        .collect();
                    if !same_file_reads.is_empty() {
                        built.lazy_writes = same_file_reads;
                    } else if written.is_empty() {
                        built.lazy_writes = file_globals_list.clone();
                    }
                }
            }
            me.extra.push(built);
            calls.push(chunk_name);
            Ok(())
        };

        for (stmt_idx, top) in tops.iter().enumerate() {
            if is_noop_top_item(top) {
                continue;
            }
            self.file = f;
            if let Some(globals) = self.eligible_lazy_const_globals(top) {
                flush_chunk(self, &mut pending_chunk, &mut chunk_seq, &mut calls)?;
                let name = format!("ts.init.g.{f}.{stmt_idx}");
                let mut stub = Body::new(name.clone(), (Ty::Void, Repr::Int));
                stub.is_module_init = true;
                stub.lazy_init = true;
                stub.lazy_writes = globals.clone();
                stub.blocks.push(Block {
                    stmts: Vec::new(),
                    term: Term::Return(None),
                    span: Span::default(),
                    catches: false,
                    unlikely: false,
                });
                self.extra.push(stub);
                lazy_state.pending.push(PendingLazyInit {
                    name: name.clone(),
                    file: f,
                    stmt_idx,
                    globals,
                    body_idx: None,
                });
                calls.push(name);
            } else {
                pending_chunk.push(stmt_idx);
            }
        }
        flush_chunk(self, &mut pending_chunk, &mut chunk_seq, &mut calls)?;
        self.file = saved_file;
        Ok(calls)
    }

    /// Materialize one deferred per-statement initialiser `ts.init.g.<f>.<stmt_idx>`
    /// on demand during `settle_live_witnesses`.
    fn build_lazy_stmt_init(
        &mut self,
        name: &str,
        f: FileId,
        stmt_idx: usize,
        declared_globals: &[String],
    ) -> R<Body> {
        let saved_file = self.file;
        let saved_scope = self.scope;
        let saved_span = self.span;
        let saved_static_home = self.static_home.take();
        let saved_unwind_entry = std::mem::take(&mut self.unwind_entry);
        let saved_no_narrow = std::mem::replace(&mut self.no_narrow, false);
        let saved_discard = std::mem::replace(&mut self.discard, false);
        let saved_refused = self.refused.take();
        let saved = self.swap_out();

        self.file = f;
        self.scope = 0;
        self.span = Span::default();
        self.body = Body::new(name.to_string(), (Ty::Void, Repr::Int));
        self.body.is_module_init = true;
        self.body.lazy_init = true;
        self.body.lazy_writes = declared_globals.to_vec();
        let entry = self.fresh();
        self.start_entry(entry);

        let body_stmts = &self.graph.unit(f).program.body;
        let tops = crate::loader::top_level(body_stmts);
        let res = if let Some(top) = tops.get(stmt_idx) {
            self.emit_top_item(top).map(|_| ())
        } else {
            Ok(())
        };
        if !self.dead {
            self.terminate(Term::Return(None));
        }
        let mut built = std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int)));

        self.swap_in(saved);
        self.file = saved_file;
        self.scope = saved_scope;
        self.span = saved_span;
        self.static_home = saved_static_home;
        self.unwind_entry = saved_unwind_entry;
        self.no_narrow = saved_no_narrow;
        self.discard = saved_discard;
        self.refused = saved_refused;

        res?;
        if Self::mutates_external_fn_props(&built) {
            built.lazy_init = false;
        }
        Ok(built)
    }

    /// Every module body in `files`, in dependency order, into the body
    /// being built.
    fn top_level_statements(
        &mut self,
        files: &[FileId],
        mut lazy_state: Option<&mut PendingLazyState>,
    ) -> R<()> {
        let split_files = files.len() > 1 && !self.a.target.browser;
        for f in files.iter().copied() {
            let is_node = self.is_pure_node_lib(f);
            let lazy_pkg = !is_node && self.is_lazy_side_effect_free_pkg(f);
            if lazy_pkg
                && let Some(state) = lazy_state.as_deref_mut()
                && !self.has_unregistered_top_binding(f)
            {
                let calls = if let Some(existing) = state.file_calls.get(&f) {
                    existing.clone()
                } else {
                    let built_calls = self.emit_lazy_pkg_file(f, state)?;
                    state.file_calls.insert(f, built_calls.clone());
                    built_calls
                };
                for init_name in calls {
                    let call = self.user_call(init_name, vec![], Ty::Void, Repr::Int);
                    self.emit(StmtKind::Eval(call));
                }
                continue;
            }
            let pure_node = self.body.is_entry && !self.a.target.browser && is_node;
            if split_files || pure_node || lazy_pkg {
                if let Some(existing) = self.file_inits.get(&f) {
                    if let Some(init_name) = existing.clone() {
                        let call = self.user_call(init_name, vec![], Ty::Void, Repr::Int);
                        self.emit(StmtKind::Eval(call));
                    }
                    continue;
                }
                let init_name = if is_node {
                    format!("ts.init.node.{f}")
                } else {
                    format!("ts.init.file.{f}")
                };
                let saved = self.swap_out();
                self.body = Body::new(init_name.clone(), (Ty::Void, Repr::Int));
                self.body.is_module_init = true;
                if is_node {
                    self.body.lazy_init = true;
                    self.body.small = true;
                } else if lazy_pkg {
                    self.body.lazy_init = true;
                }
                let entry = self.fresh();
                self.start_entry(entry);
                let res = self.emit_file_top_level(f);
                let empty = self.body.blocks.len() == 1
                    && self.body.blocks[0].stmts.is_empty()
                    && !self.dead;
                if !self.dead {
                    self.terminate(Term::Return(None));
                }
                let mut built = std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int)));
                self.swap_in(saved);
                res?;
                if lazy_pkg && !empty && Self::mutates_external_fn_props(&built) {
                    built.lazy_init = false;
                }
                if empty {
                    self.file_inits.insert(f, None);
                } else {
                    self.file_inits.insert(f, Some(init_name.clone()));
                    self.extra.push(built);
                    let call = self.user_call(init_name, vec![], Ty::Void, Repr::Int);
                    self.emit(StmtKind::Eval(call));
                }
                continue;
            }
            self.emit_file_top_level(f)?;
        }
        Ok(())
    }

    /// The wasm modules whose instantiation belongs at the head of this
    /// file's top level: those with an import bound to a source module's
    /// export. Each exported memory is handed over first, then the module's
    /// own initialisation runs, and each exported function it calls gets the
    /// value thunk the call goes through.
    fn instantiate_wasm_at(&mut self, f: FileId) -> R<()> {
        for w in 0..self.a.wasm.len() {
            if self.a.wasm[w].importer != Some(f) {
                continue;
            }
            let (init, imports, binds) = {
                let inst = &self.a.wasm[w];
                (inst.init_symbol(), inst.module.imports.clone(), inst.binds.clone())
            };
            let mut mems = 0u32;
            for (k, imp) in imports.iter().enumerate() {
                let index = mems;
                if matches!(imp.ty, crate::wasm::ExternTy::Memory(_)) {
                    mems += 1;
                }
                let Some(crate::wasm::Bind::Module { file, name }) = binds.get(k) else { continue };
                let export = self.a.exports.get(*file as usize).and_then(|e| e.get(name)).cloned().unwrap_or_default();
                match imp.ty {
                    crate::wasm::ExternTy::Func(_) => {
                        if let Some(key) = export.func {
                            self.fn_thunks.insert(key);
                        }
                    }
                    crate::wasm::ExternTy::Memory(_) => {
                        let Some(sym) = export.var else { continue };
                        let Some((g, _, _)) = self.globals.get(&sym).cloned() else { continue };
                        let bind = self.a.wasm[w].bindmem_symbol(index);
                        let rv = RValue::Call {
                            func: Callee::Static(bind),
                            args: vec![Operand::Copy(Place::Global(g))],
                        };
                        self.emit(StmtKind::Eval(rv));
                    }
                    _ => {}
                }
            }
            let rv = RValue::Call { func: Callee::Static(init), args: Vec::new() };
            self.emit(StmtKind::Eval(rv));
        }
        Ok(())
    }

    /// Every function declaration in the module, as its own body. Nested
    /// declarations are reached the same way, since a function body is just
    /// more statements.
    pub fn build_functions(&mut self) -> R<Vec<Body>> {
        let mut out = self.each_file(|me, body| {
            let mut out = Vec::new();
            for f in crate::loader::top_level(body).iter().filter_map(|t| t.as_fn()) {
                let Some(id) = &f.id else { continue };
                // A generic one is built once per set of type arguments a call
                // site asked for, from the list the checker recorded, and not
                // from the declaration.
                if f.type_parameters.is_some() {
                    continue;
                }
                let Some(sig) = me.fn_sig(id.name.as_str()).cloned() else { continue };
                let Some(fbody) = &f.body else { continue };
                if let Some(key) = me.fn_key(id.name.as_str()).cloned() {
                    let kind = Self::fn_kind(f.r#async, f.generator);
                    me.record_fn_meta(&format!("ts.{key}.thunk"), id.name.as_str(), Self::js_length(&f.params), kind, None);
                }
                let built = me.build_one(&sig, &f.params, LamBody::Block(fbody), f.span);
                out.extend(me.kept(built));
            }
            Ok(out)
        })?;
        out.extend(self.build_instances()?);
        out.extend(self.build_method_instances()?);
        out.extend(self.build_extensions()?);
        Ok(out)
    }

    /// One body per instantiation of a member a program added to a builtin
    /// surface.
    ///
    /// Shaped like a method and not like a function: the first parameter is
    /// the receiver, and `this` inside the body is that parameter. What it is
    /// not is a class, so the type of `this` is whatever the receiver was
    /// instantiated for, a `number[]` or a `Map<string, number>` rather than a
    /// `Ty::Class`.
    fn build_extensions(&mut self) -> R<Vec<Body>> {
        let mut out = Vec::new();
        for inst in self.a.ext_bodies.clone() {
            let Some(sig) = self.a.fns.get(&inst.key).cloned() else { continue };
            let save = self.file;
            let save_scope = self.scope;
            self.file = inst.body_file;
            self.scope = inst.scope;
            let body = &self.graph.unit(inst.body_file).program.body;
            let found = crate::infer::extend::ext_writes(body)
                .into_iter()
                .find(|w| w.func.node_id() == inst.body_node);
            if let Some(w) = found
                && let Some(fb) = &w.func.body
            {
                let built = self.build_extension(&inst.recv, &sig, &w.func.params, fb, w.span);
                out.extend(self.kept(built));
            }
            self.scope = save_scope;
            self.file = save;
        }
        Ok(out)
    }

    /// The spawner half of every extension whose body is a coroutine.
    ///
    /// A receiver is an argument like any other and takes slot zero, which is
    /// all a class method's spawner ever needed from it. An extension's is a
    /// `number[]` or a `string` rather than a class, so the two share the
    /// mechanism and differ by one type.
    pub fn build_ext_spawners(&mut self) -> R<Vec<Body>> {
        let mut out = Vec::new();
        for inst in self.a.ext_bodies.clone() {
            let Some(sig) = self.a.fns.get(&inst.key).cloned() else { continue };
            let recv = (inst.recv != Ty::Void).then_some(inst.recv);
            let built = self.spawner_for(&sig, None, recv);
            out.extend(self.kept(built).flatten());
        }
        Ok(out)
    }

    fn build_extension(
        &mut self,
        recv: &Ty,
        sig: &FnSig,
        params: &'a FormalParameters<'a>,
        fbody: &'a FunctionBody<'a>,
        span: Span,
    ) -> R<Body> {
        let name = sig.ll_name.trim_start_matches('@').to_string();
        if sig.is_async || sig.is_generator {
            let this = (*recv != Ty::Void).then(|| recv.clone());
            return self.build_coroutine(sig, &name, params, fbody, span, None, this);
        }
        self.body = Body::new(name, (sig.ret.clone(), sig.ret_repr));
        self.vars.clear();
        self.loops.clear();
        self.labels.clear();
        self.unwind.clear();
        self.unwind_entry.clear();

        // A static extension has no receiver: `Date.epoch()` is a call to a
        // function and `this` inside it is what `this` in a `function` here
        // always is, which is nothing. `Ty::Void` is what the instantiation
        // filed it under and is what says so.
        if *recv != Ty::Void {
            let this = self.body.new_local(recv.clone(), Repr::F64, Some("this".into()));
            self.body.params.push(this);
            self.this_local = Some(this);
        }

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
        self.scoped(&fbody.statements)?;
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
        self.this_local = None;
        let _ = span;
        Ok(std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int))))
    }

    /// One body per instantiation of a method that has type parameters of its
    /// own.
    ///
    /// The class walk cannot reach these: it looks a member up by the name it
    /// was written under and each of these is registered under a mangled one,
    /// so they are recorded where they were made and built from the syntax the
    /// node names, under the scope that keeps two sets of arguments apart.
    fn build_method_instances(&mut self) -> R<Vec<Body>> {
        let mut out = Vec::new();
        for inst in self.a.method_instances.clone() {
            if self.a.unbuilt_classes.contains(&inst.class) {
                continue;
            }
            let Some(sig) =
                self.a.classes.get(&inst.class).and_then(|ci| ci.methods.get(&inst.member))
            else {
                continue;
            };
            let sig = sig.clone();
            let save_file = self.file;
            let save_scope = self.scope;
            self.file = inst.file;
            self.scope = inst.scope;
            let found = self.method_decl(inst.node);
            let built = found.and_then(|m| {
                m.value
                    .body
                    .as_ref()
                    .map(|b| self.build_method(&inst.class, &sig, &m.value.params, b, m.span))
            });
            self.file = save_file;
            self.scope = save_scope;
            if let Some(r) = built {
                out.extend(self.kept(r));
            }
            // The same for a method as for a function: an `async` or generator
            // instance needs its spawner, and `spawners_of` cannot write one.
            // It walks a class's members by the name each was written under
            // and an instance's name is the mangled one, so an `async
            // waitFor<T>` was built and the name its callers reached was
            // never defined.
            if sig.is_async || sig.is_generator {
                let save_file = self.file;
                let save_scope = self.scope;
                self.file = inst.file;
                self.scope = inst.scope;
                let spawner = self.spawner_for(&sig, Some(&inst.class), None);
                self.file = save_file;
                self.scope = save_scope;
                out.extend(self.kept(spawner).flatten());
            }
        }
        Ok(out)
    }

    /// The method declaration a recorded instantiation names.
    fn method_decl(&self, node: NodeId) -> Option<&'a MethodDefinition<'a>> {
        let body = &self.graph.unit(self.file).program.body;
        crate::loader::top_level(body)
            .iter()
            .filter_map(|t| t.as_class())
            .flat_map(|(c, _)| c.body.body.iter())
            .find_map(|el| match el {
                ClassElement::MethodDefinition(m) if m.node_id() == node => Some(&**m),
                _ => None,
            })
    }

    /// One body per instantiation of a generic function.
    ///
    /// The declaration is found by the node the checker recorded, and the
    /// scope is what makes the same syntax mean two things: every type the
    /// builder reads goes through it.
    fn build_instances(&mut self) -> R<Vec<Body>> {
        let mut out = Vec::new();
        // An instance infer made while typing a body nothing evaluates, for
        // the return that body's own type needed, is called from nowhere a
        // program runs: a file is evaluated wherever anything can call into
        // it. Its file's top level is not built either, so the body would
        // read module bindings that have no global.
        let code = self.code_files();
        for inst in self.a.instances.clone() {
            if !code.contains(&inst.file) {
                continue;
            }
            let Some(sig) = self.a.fns.get(&inst.key).cloned() else { continue };
            let save_file = self.file;
            let save_scope = self.scope;
            self.file = inst.file;
            self.scope = inst.scope;
            let found = self.generic_decl(inst.node);
            let built = match found {
                Some(g) => g.body().map(|b| self.build_one(&sig, g.params(), b, g.span())),
                None => None,
            };
            self.file = save_file;
            self.scope = save_scope;
            if let Some(r) = built {
                out.extend(self.kept(r));
            }
            // An `async` or generator instance needs its spawner too, which
            // `spawners_of` cannot write: it walks the declarations by the
            // name they were written under, and an instance's name is the
            // mangled one this pass handed out.
            if sig.is_async || sig.is_generator {
                let save_file = self.file;
                let save_scope = self.scope;
                self.file = inst.file;
                self.scope = inst.scope;
                let spawner = self.spawner_for(&sig, None, sig.receiver.clone());
                self.file = save_file;
                self.scope = save_scope;
                out.extend(self.kept(spawner).flatten());
            }
        }
        Ok(out)
    }

    /// The declaration a recorded instantiation names.
    fn generic_decl(&self, node: NodeId) -> Option<GenericSyntax<'a>> {
        let body = &self.graph.unit(self.file).program.body;
        let top = crate::loader::top_level(body);
        if let Some(f) = top.iter().filter_map(|t| t.as_fn()).find(|f| f.node_id() == node) {
            return Some(GenericSyntax::Fn(f));
        }
        if let Some((a, _)) =
            top.iter().filter_map(|t| t.as_arrow()).find(|(a, _)| a.node_id() == node)
        {
            return Some(GenericSyntax::Arrow(a));
        }
        // An arrow a `const` under a generic annotation hands to an identity,
        // `Struct.lambda((self) => ...)`: the checker read it as the const's
        // body, and the statement it sits in is still a statement here.
        if let Some(a) = top
            .iter()
            .filter_map(|t| t.as_stmt())
            .filter_map(|s| match s {
                Statement::VariableDeclaration(v) => Some(v),
                _ => None,
            })
            .flat_map(|v| v.declarations.iter())
            .filter_map(|d| d.init.as_ref())
            .find_map(|init| arrow_under(init, node))
        {
            return Some(GenericSyntax::Arrow(a));
        }
        // A static method with type parameters of its own is a generic
        // function that happens to be written inside a class, so its body is
        // one of these and is not at the top level to be found there.
        top.iter()
            .filter_map(|t| t.as_class())
            .flat_map(|(c, _)| c.body.body.iter())
            .find_map(|el| match el {
                ClassElement::MethodDefinition(m)
                    if m.r#static && m.value.node_id() == node =>
                {
                    Some(GenericSyntax::Fn(&m.value))
                }
                _ => None,
            })
    }

    /// Constructors and methods, one body each. A method's receiver is its
    /// first local, which is what makes `this` an ordinary place rather than
    /// something the emitter has to special-case.
    pub fn build_classes(&mut self) -> R<Vec<Body>> {
        let mut out = self.each_file(Self::classes_of)?;
        out.extend(self.build_class_instances()?);
        // Prototype-object, prototype-constructor, and synthetic classes do not
        // pass through `classes_of` (no `class` AST node), so emit any
        // prototype mixin accessors/methods installed onto them here.
        let mut built_names: std::collections::HashSet<String> =
            out.iter().map(|b| b.name.clone()).collect();
        let mut extra_mixins: Vec<String> = self
            .a
            .class_mixins
            .iter()
            .filter(|(c, mixins)| {
                !self.a.unbuilt_classes.contains(*c)
                    && self.a.classes.get(*c).is_some_and(|info| {
                        mixins.iter().any(|m| {
                            let sym = crate::infer::symbolic(&m.name);
                            let (sig, raw) = match m.kind {
                                crate::infer::MixinMemberKind::Method => {
                                    (info.methods.get(&m.name), format!("ts.{c}.{sym}"))
                                }
                                crate::infer::MixinMemberKind::Get => {
                                    (info.getters.get(&m.name), format!("ts.{c}.get${sym}"))
                                }
                                crate::infer::MixinMemberKind::Set => {
                                    (info.setters.get(&m.name), format!("ts.{c}.set${sym}"))
                                }
                                crate::infer::MixinMemberKind::Field => return false,
                            };
                            sig.is_some_and(|s| s.ll_name.trim_start_matches('@') == raw)
                                && !built_names.contains(&raw)
                        })
                    })
            })
            .map(|(c, _)| c.clone())
            .collect();
        extra_mixins.sort();
        for cname in extra_mixins {
            for body in self.build_mixin_members(&cname) {
                if built_names.insert(body.name.clone()) {
                    out.push(body);
                }
            }
        }
        if self.a.synth_errors.iter().any(|name| name == "SuppressedError") {
            out.push(self.builtin_suppressed_error()?);
        }
        if self.a.synth_errors.iter().any(|name| name == "DOMException") {
            let saved = self.swap_out();
            self.unwind_entry.clear();
            self.body = Body::new("ts.DOMException.get$code".into(), (Ty::Num, Repr::F64));
            self.body.self_class = Some("DOMException".into());
            let recv = self.body.new_local(Ty::Class("DOMException".into()), Repr::F64, Some("this".into()));
            self.body.params.push(recv);
            let entry = self.fresh();
            self.start_entry(entry);
            let result = self.rt_call("ts_error_dom_code", vec![Operand::Copy(Place::Local(recv))], Ty::Num, Repr::F64);
            let result = self.into_temp(result, Ty::Num, Repr::F64);
            self.terminate(Term::Return(Some(result)));
            out.push(std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int))));

            self.unwind_entry.clear();
            self.body = Body::new("ts.DOMException.get$sym$toStringTag".into(), (Ty::Str, Repr::F64));
            self.body.self_class = Some("DOMException".into());
            let recv = self.body.new_local(Ty::Class("DOMException".into()), Repr::F64, Some("this".into()));
            self.body.params.push(recv);
            let entry = self.fresh();
            self.start_entry(entry);
            let tag = self.intern("DOMException");
            self.terminate(Term::Return(Some(Operand::Const(Const::Str(tag)))));
            out.push(std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int))));

            for &(code_name, value) in crate::infer::decl::DOM_EXCEPTION_CODES {
                let bits = f64::from(value).to_bits();

                self.unwind_entry.clear();
                self.body = Body::new(format!("ts.DOMException.get${code_name}"), (Ty::Num, Repr::F64));
                self.body.self_class = Some("DOMException".into());
                let recv = self.body.new_local(Ty::Class("DOMException".into()), Repr::F64, Some("this".into()));
                self.body.params.push(recv);
                let entry = self.fresh();
                self.start_entry(entry);
                self.terminate(Term::Return(Some(Operand::Const(Const::F64(bits)))));
                out.push(std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int))));

                self.unwind_entry.clear();
                self.body = Body::new(format!("ts.DOMException.static.get${code_name}"), (Ty::Num, Repr::F64));
                let entry = self.fresh();
                self.start_entry(entry);
                self.terminate(Term::Return(Some(Operand::Const(Const::F64(bits)))));
                out.push(std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int))));
            }
            self.swap_in(saved);
        }
        let mut strings: Vec<_> = self.a.error_string_methods.iter().collect();
        strings.sort_by(|a, b| a.0.cmp(b.0));
        for (symbol, class) in strings {
            out.push(self.builtin_error_string(symbol, class)?);
        }
        Ok(out)
    }

    fn builtin_suppressed_error(&mut self) -> R<Body> {
        let saved = self.swap_out();
        self.unwind_entry.clear();
        let class = "SuppressedError";
        self.body = Body::new(format!("ts.{class}.ctor"), (Ty::Void, Repr::Int));
        self.body.self_class = Some(class.into());
        let this = self.body.new_local(Ty::Class(class.into()), Repr::F64, Some("this".into()));
        self.body.params.push(this);
        self.this_local = Some(this);
        let mut args = Vec::new();
        for name in ["error", "suppressed", "message"] {
            let local = self.body.new_local(Ty::Unknown, Repr::F64, Some(name.into()));
            self.body.params.push(local);
            args.push(Operand::Copy(Place::Local(local)));
        }
        self.reserve_argc(true);
        let entry = self.fresh();
        self.start_entry(entry);
        let message = self.to_optional_string(args[2].clone(), &Ty::Unknown, Repr::F64, self.span)?;
        let missing = self.into_temp(
            RValue::Binary(BinOp::Eq, message.clone(), Operand::Const(Const::Undef)),
            Ty::Bool, Repr::Int,
        );
        let absent = self.fresh();
        let present = self.fresh();
        let join = self.fresh();
        self.terminate(Term::If { cond: missing, then: absent, else_: present });
        let field = |name: &str| Place::Field {
            base: this,
            index: self.a.classes[class].field(name).expect("native Error field").0 as u32,
            owner: FieldOwner::Class(class.into()),
        };
        let message_field = field("message");
        let name_field = field("name");
        let error_field = field("error");
        let suppressed_field = field("suppressed");
        self.start(absent);
        let empty = self.intern("");
        self.emit(StmtKind::Assign(message_field.clone(), RValue::Use(Operand::Const(Const::Str(empty)))));
        self.terminate(Term::Goto(join));
        self.start(present);
        self.emit(StmtKind::Assign(message_field, RValue::Use(message)));
        self.terminate(Term::Goto(join));
        self.start(join);
        let name = self.intern(class);
        self.emit(StmtKind::Assign(name_field, RValue::Use(Operand::Const(Const::Str(name)))));
        self.emit(StmtKind::Assign(error_field, RValue::Use(args[0].clone())));
        self.emit(StmtKind::Assign(suppressed_field, RValue::Use(args[1].clone())));
        self.terminate(Term::Return(None));
        let body = std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int)));
        self.swap_in(saved);
        Ok(body)
    }

    /// The builtin participates in ordinary inheritance, virtual dispatch and
    /// method adapters. Formatting stays in the shared runtime implementation.
    fn builtin_error_string(&mut self, symbol: &str, class: &str) -> R<Body> {
        let saved = self.swap_out();
        self.unwind_entry.clear();
        self.body = Body::new(symbol.trim_start_matches('@').into(), (Ty::Str, Repr::F64));
        self.body.self_class = Some(class.to_string());
        let receiver_type = Ty::Class(class.to_string());
        let recv = self.body.new_local(receiver_type.clone(), Repr::F64, Some("this".into()));
        self.body.params.push(recv);
        let receiver = Operand::Copy(Place::Local(recv));
        let entry = self.fresh();
        self.start_entry(entry);
        // A stack the program wrote is what the getter answers, and the header
        // is what it answers of an error nothing wrote one on.
        if symbol == crate::infer::decl::ERROR_STACK_GETTER
            && let Some((rv, ty, repr)) = self.named_field_value(&receiver, &receiver_type, "stack", self.span)?
        {
            let stored = self.materialise(rv, ty.clone(), repr);
            let unwritten = self.is_nullish(stored.clone(), &ty);
            let (header, written) = (self.fresh(), self.fresh());
            self.terminate(Term::If { cond: unwritten, then: header, else_: written });
            self.start(written);
            let (rv, ty, repr) = self.convert(RValue::Use(stored), ty, repr, &Ty::Str, Repr::F64);
            let text = self.materialise(rv, ty, repr);
            self.terminate(Term::Return(Some(text)));
            self.start(header);
        }
        let result = if let Some(getter) = self.a.classes[class].getters.get("name").cloned() {
            let member = crate::infer::VSlot::Get("name".to_string());
            let callee = self.method_callee(class, &member, receiver.clone(), &getter.ll_name);
            let name = self.call_with(callee, vec![receiver.clone()], getter.ret.clone(), getter.ret_repr);
            let name = self.materialise(name, getter.ret.clone(), getter.ret_repr);
            let name = self.to_string_op(name, &getter.ret, getter.ret_repr, self.span)?;
            // Error(message) creates its own message property, which shadows
            // a prototype getter. The name is inherited and must use its getter.
            let (message, ty, repr) = self.named_field_value(&receiver, &receiver_type, "message", self.span)?
                .expect("Error has message storage");
            let message = self.materialise(message, ty, repr);
            self.rt_call("ts_error_format", vec![name, message], Ty::Str, Repr::F64)
        } else {
            self.rt_call("ts_error_to_str", vec![receiver], Ty::Str, Repr::F64)
        };
        let result = self.into_temp(result, Ty::Str, Repr::F64);
        self.terminate(Term::Return(Some(result)));
        let body = std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int)));
        self.swap_in(saved);
        Ok(body)
    }

    fn classes_of(&mut self, body: &'a [Statement<'a>]) -> R<Vec<Body>> {
        let mut out = Vec::new();
        for (class, name) in crate::loader::top_level(body).iter().filter_map(|t| t.as_class()) {
            if class.declare {
                continue;
            }
            let Some(cname) = self.class_key(name).cloned() else { continue };
            let built = self.one_class(class, &cname);
            out.extend(self.kept(built).unwrap_or_default());
        }
        let es5_owned: Vec<String> = self
            .a
            .es5_classes
            .iter()
            .filter(|(_, e)| e.file == self.file)
            .map(|(k, _)| k.clone())
            .collect();
        for cname in es5_owned {
            let built = self.one_es5_class(&cname);
            out.extend(self.kept(built).unwrap_or_default());
        }
        Ok(out)
    }

    fn one_es5_class(&mut self, cname: &str) -> R<Vec<Body>> {
        let Some(es5) = self.a.es5_classes.get(cname).cloned() else { return Ok(Vec::new()) };
        let Some(info) = self.a.classes.get(cname).cloned() else { return Ok(Vec::new()) };
        let unit = self.graph.unit(es5.file);
        let nodes = unit.semantic.nodes();
        let mut out = Vec::new();

        for (mname, fn_node) in &es5.methods {
            let Some(local) = unit.local_node_id(*fn_node) else { continue };
            let oxc_ast::AstKind::Function(f) = nodes.kind(local) else { continue };
            let Some(fbody) = &f.body else { continue };
            let Some(sig) = info.methods.get(mname).cloned() else { continue };
            if sig.ll_name != format!("@ts.{cname}.{mname}") {
                continue;
            }
            let built = self.build_method(cname, &sig, &f.params, fbody, f.span);
            out.extend(self.kept(built));
        }

        if info.has_ctor
            && let Some(local) = unit.local_node_id(es5.ctor_node)
            && let oxc_ast::AstKind::Function(ctor_fn) = nodes.kind(local)
            && let Some(fbody) = &ctor_fn.body
        {
            let built = self.build_es5_ctor(cname, ctor_fn, fbody);
            out.extend(self.kept(built));
        }
        out.extend(self.build_mixin_members(cname));

        Ok(out)
    }

    fn build_es5_ctor(
        &mut self,
        cname: &str,
        ctor_fn: &'a Function<'a>,
        fbody: &'a FunctionBody<'a>,
    ) -> R<Body> {
        let info = self.a.classes[cname].clone();
        self.body = Body::new(format!("ts.{cname}.ctor"), (Ty::Void, Repr::Int));
        self.body.self_class = Some(cname.to_string());
        self.vars.clear();
        self.loops.clear();
        self.labels.clear();
        self.unwind.clear();
        self.unwind_entry.clear();

        let this = self.body.new_local(
            Ty::Class(cname.to_string()),
            Repr::F64,
            Some("this".into()),
        );
        self.body.params.push(this);
        self.this_local = Some(this);

        let params = info.ctor.clone().unwrap_or_default();
        for (i, p) in ctor_fn.params.items.iter().enumerate() {
            let ty = params.get(i).cloned().unwrap_or(Ty::Void);
            let repr = info.ctor_repr.get(i).copied().unwrap_or(Repr::F64);
            self.bind_param(&p.pattern, p.initializer.as_deref(), ty, repr);
        }
        if let Some(rest) = &ctor_fn.params.rest {
            let i = ctor_fn.params.items.len();
            let ty = params.get(i).cloned().unwrap_or(Ty::Void);
            let repr = info.ctor_repr.get(i).copied().unwrap_or(Repr::F64);
            let l = self.bind_param(&rest.rest.argument, None, ty, repr);
            self.own_rest(&rest.rest.argument, l);
        }
        self.reserve_argc(info.ctor_takes_argc());
        let entry = self.fresh();
        self.reachable.clear();
        self.start_entry(entry);
        self.create_param_cells();
        self.flush_param_cells();
        self.unpack_params()?;
        self.parameter_defaults(&ctor_fn.params, &params, &info.ctor_repr)?;
        self.scoped(&fbody.statements)?;
        self.terminate(Term::Return(None));
        self.this_local = None;
        Ok(std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int))))
    }

    /// One body per instantiation of a generic class.
    ///
    /// The declaration is found by the node the checker recorded, and the
    /// scope is what makes the same syntax mean two things, exactly as it does
    /// for a generic function.
    pub fn build_class_instances(&mut self) -> R<Vec<Body>> {
        let mut out = Vec::new();
        for inst in self.a.class_instances.clone() {
            if self.a.unbuilt_classes.contains(&inst.key) {
                continue;
            }
            let save_file = self.file;
            let save_scope = self.scope;
            self.file = inst.file;
            self.scope = inst.scope;
            let found = self.generic_class_decl(inst.node).filter(|c| !c.declare);
            let built = found.map(|c| self.one_class(c, &inst.key));
            if let Some(r) = built {
                out.extend(self.kept(r).unwrap_or_default());
            }
            // An instance's `async` and generator methods need their spawners,
            // which `spawners_of` writes only for the class under the name it
            // was declared with.
            let declared = found.and_then(|c| c.id.as_ref()).and_then(|id| self.class_key(id.name.as_str()).cloned());
            if let Some(class) = found
                && declared.as_deref() != Some(inst.key.as_str())
            {
                out.extend(self.instance_spawners(class, &inst.key));
            }
            self.file = save_file;
            self.scope = save_scope;
        }
        Ok(out)
    }

    fn instance_spawners(&mut self, class: &'a Class<'a>, cname: &str) -> Vec<Body> {
        let mut out = Vec::new();
        let Some(info) = self.a.classes.get(cname).cloned() else { return out };
        for el in &class.body.body {
            let ClassElement::MethodDefinition(m) = el else { continue };
            if m.r#static || m.kind != MethodDefinitionKind::Method || m.value.body.is_none() || m.value.type_parameters.is_some() {
                continue;
            }
            let Some(mname) = crate::infer::member_name(self.a, &m.key) else { continue };
            let Some(sig) = info.methods.get(&mname).cloned() else { continue };
            if !(sig.is_async || sig.is_generator) || sig.ll_name != format!("@ts.{cname}.{}", crate::infer::symbolic(&mname)) {
                continue;
            }
            let built = self.spawner_for(&sig, Some(cname), None);
            out.extend(self.kept(built).flatten());
        }
        out
    }

    /// The class declaration a recorded instantiation names.
    fn generic_class_decl(&self, node: NodeId) -> Option<&'a Class<'a>> {
        self.graph.unit(self.file).class_at(node)
    }

    fn one_class(&mut self, class: &'a Class<'a>, cname: &str) -> R<Vec<Body>> {
        let cname = cname.to_string();
        let mut out = Vec::new();
        {
            let Some(info) = self.a.classes.get(&cname).cloned() else { return Ok(out) };
            // One entry per slot this class keeps for a function an instance
            // may be given under a method's name, inherited slots included:
            // the vtable and a call on this class reach the method through it.
            for field in &info.fields {
                let Some(member) = field.name.strip_prefix("\0own ") else { continue };
                let Some(sig) = info.methods.get(member).cloned() else { continue };
                let built = self.own_entry(&cname, member, &sig, class.span);
                out.extend(self.kept(built));
            }
            for slot in &info.vslots {
                if self.a.needs_slot_thunk(&cname, slot) {
                    let built = self.slot_thunk(&cname, slot, class.span);
                    out.extend(self.kept(built));
                }
            }

            let mut declared_ctor = None;
            for el in &class.body.body {
                let ClassElement::MethodDefinition(m) = el else { continue };
                if m.r#static {
                    continue;
                }
                if m.value.body.is_none() && m.optional && m.kind == MethodDefinitionKind::Method {
                    let Some(mname) = crate::infer::member_name(self.a, &m.key) else { continue };
                    let Some(sig) = info.methods.get(&mname).cloned() else { continue };
                    if !self.a.absent_methods.contains(&sig.ll_name) {
                        continue;
                    }
                    let built = self.absent_method(&cname, &mname, &sig, m.span);
                    out.extend(self.kept(built));
                    continue;
                }
                let Some(fbody) = &m.value.body else { continue };
                match m.kind {
                    MethodDefinitionKind::Constructor => declared_ctor = Some((&**m, &**fbody)),
                    // One with type parameters of its own is built once per
                    // instance, the one at its bounds included, from the list
                    // infer made of them.
                    MethodDefinitionKind::Method if m.value.type_parameters.is_some() => {}
                    MethodDefinitionKind::Method => {
                        let Some(mname) = crate::infer::member_name(self.a, &m.key) else { continue };
                        let Some(sig) = info.methods.get(&mname).cloned() else { continue };
                        // An inherited method belongs to the class that declared
                        // it; only that class emits a body.
                        if sig.ll_name != format!("@ts.{cname}.{}", crate::infer::symbolic(&mname)) {
                            continue;
                        }
                        let built = self.build_method(&cname, &sig, &m.value.params, fbody, m.span);
                        out.extend(self.kept(built));
                        self.method_decls.insert(
                            sig.ll_name.clone(),
                            MethodDecl { file: self.file, scope: self.scope, class: cname.clone(), member: mname.clone(), def: m },
                        );
                    }
                    // An accessor is an ordinary method under a mangled name.
                    // Reading or writing the property becomes a call to it.
                    MethodDefinitionKind::Get | MethodDefinitionKind::Set => {
                        let Some(pname) = crate::infer::member_name(self.a, &m.key) else { continue };
                        let is_get = m.kind == MethodDefinitionKind::Get;
                        let table = if is_get {
                            info.getters.get(&pname).cloned()
                        } else {
                            info.setters.get(&pname).cloned()
                        };
                        let Some(sig) = table else { continue };
                        let want = format!(
                            "@ts.{cname}.{}{}",
                            if is_get { "get$" } else { "set$" },
                            crate::infer::symbolic(&pname),
                        );
                        if sig.ll_name != want {
                            continue;
                        }
                        let built = self.build_method(&cname, &sig, &m.value.params, fbody, m.span);
                        out.extend(self.kept(built));
                    }
                }
            }

            // An instantiation whose statics another holds emits none of its
            // own: every call reaches the home's.
            let statics_here = !self.a.static_level.contains_key(&cname);
            for el in &class.body.body {
                let ClassElement::MethodDefinition(m) = el else { continue };
                if !m.r#static || !statics_here {
                    continue;
                }
                let Some(fbody) = &m.value.body else { continue };
                let Some(mname) = crate::infer::member_name(self.a, &m.key) else { continue };
                let accessor = match m.kind {
                    MethodDefinitionKind::Get => Some(false),
                    MethodDefinitionKind::Set => Some(true),
                    _ => None,
                };
                let sig = match accessor {
                    // Only the class that declared it emits the body.
                    Some(set) => {
                        let table = if set { &info.static_setters } else { &info.static_getters };
                        table.get(&mname).and_then(|key| self.a.fns.get(key)).cloned()
                    }
                    None => self.a.static_method(&cname, &mname),
                };
                let Some(sig) = sig else { continue };
                // A static method is an ordinary function under a name only
                // the class can reach, taking the class as its receiver
                // where its body reads one.
                let home = self.a.statics_on_value(&cname).then(|| cname.clone());
                self.static_home = home.clone();
                let built = self.build_one(&sig, &m.value.params, LamBody::Block(fbody), m.span);
                out.extend(self.kept(built));
                self.static_home = None;
                // The spawner half of a coroutine, which `spawners_of` writes
                // for a module's classes and never sees for one written in
                // a function.
                if home.is_some() && (sig.is_async || sig.is_generator) {
                    let spawner = self.spawner_for(&sig, None, sig.receiver.clone());
                    out.extend(self.kept(spawner).flatten());
                }
            }

            if info.has_ctor {
                let built = self.build_ctor(&cname, class, declared_ctor);
                out.extend(self.kept(built));
            }
            out.extend(self.build_mixin_members(&cname));
        }
        Ok(out)
    }

    /// Emit compiled MIR bodies for all prototype mixin methods, getters, and
    /// setters installed onto `cname`.
    fn build_mixin_members(&mut self, cname: &str) -> Vec<Body> {
        let Some(mixins) = self.a.class_mixins.get(cname).cloned() else { return Vec::new() };
        let Some(info) = self.a.classes.get(cname).cloned() else { return Vec::new() };
        let mut out = Vec::new();
        let save_file = self.file;
        for m in mixins {
            let sig = match m.kind {
                crate::infer::MixinMemberKind::Method => info.methods.get(&m.name),
                crate::infer::MixinMemberKind::Get => info.getters.get(&m.name),
                crate::infer::MixinMemberKind::Set => info.setters.get(&m.name),
                crate::infer::MixinMemberKind::Field => continue,
            }
            .cloned();
            let Some(sig) = sig else { continue };
            let expected = match m.kind {
                crate::infer::MixinMemberKind::Method => format!("@ts.{cname}.{}", crate::infer::symbolic(&m.name)),
                crate::infer::MixinMemberKind::Get => format!("@ts.{cname}.get${}", crate::infer::symbolic(&m.name)),
                crate::infer::MixinMemberKind::Set => format!("@ts.{cname}.set${}", crate::infer::symbolic(&m.name)),
                crate::infer::MixinMemberKind::Field => continue,
            };
            if sig.ll_name != expected {
                continue;
            }
            self.file = m.file;
            let unit = self.graph.unit(m.file);
            let Some(local) = unit.local_node_id(m.node) else { continue };
            let oxc_ast::AstKind::Function(f) = unit.semantic.nodes().kind(local) else { continue };
            let Some(fbody) = &f.body else { continue };
            let built = self.build_method(cname, &sig, &f.params, fbody, f.span);
            out.extend(self.kept(built));
        }
        self.file = save_file;
        out
    }

    fn build_ctor(
        &mut self,
        cname: &str,
        class: &'a Class<'a>,
        declared: Option<(&'a MethodDefinition<'a>, &'a FunctionBody<'a>)>,
    ) -> R<Body> {
        let info = self.a.classes[cname].clone();
        self.body = Body::new(format!("ts.{cname}.ctor"), (Ty::Void, Repr::Int));
        self.body.self_class = Some(cname.to_string());
        self.vars.clear();
        self.loops.clear();
        self.labels.clear();
        self.unwind.clear();
        self.unwind_entry.clear();

        let this = self.body.new_local(
            Ty::Class(cname.to_string()),
            Repr::F64,
            Some("this".into()),
        );
        self.body.params.push(this);
        self.this_local = Some(this);

        if let Some((m, _)) = declared {
            let params = info.ctor.clone().unwrap_or_default();
            if m.value.params.items.is_empty() && m.value.params.rest.is_none() && !params.is_empty() {
                for (i, ty) in params.iter().enumerate() {
                    let repr = info.ctor_repr.get(i).copied().unwrap_or(Repr::F64);
                    let l = self.body.new_local(ty.clone(), repr, Some(format!("arg{i}")));
                    self.body.params.push(l);
                }
            } else {
                for (i, p) in m.value.params.items.iter().enumerate() {
                    let ty = params.get(i).cloned().unwrap_or(Ty::Void);
                    let repr = info.ctor_repr.get(i).copied().unwrap_or(Repr::F64);
                    self.bind_param(&p.pattern, p.initializer.as_deref(), ty, repr);
                }
                if let Some(rest) = &m.value.params.rest {
                    let i = m.value.params.items.len();
                    let ty = params.get(i).cloned().unwrap_or(Ty::Void);
                    let repr = info.ctor_repr.get(i).copied().unwrap_or(Repr::F64);
                    let l = self.bind_param(&rest.rest.argument, None, ty, repr);
                    self.own_rest(&rest.rest.argument, l);
                }
            }
        }

        // A derived class with no constructor of its own gets the implicit
        // `constructor(...args) { super(...args); }`. `ClassInfo::ctor` is
        // inherited from the base, so every call site already passes the
        // base's arguments; without this the body took none of them, dropped
        // them on the floor and never ran the base at all.
        //
        // What decides it is whether the base has a body to run rather than
        // whether it takes parameters. A base whose only constructor is its
        // field initialisers has one and takes none, and asking the second
        // question left those fields at the zero the allocation gave them.
        let base_has_ctor = info
            .base
            .as_ref()
            .and_then(|b| self.a.classes.get(b))
            .is_some_and(|b| b.has_ctor);
        let forwards = declared.is_none() && base_has_ctor;
        let mut forwarded: Vec<LocalId> = Vec::new();
        if forwards {
            let params = info.ctor.clone().unwrap_or_default();
            for (i, ty) in params.iter().enumerate() {
                let repr = info.ctor_repr.get(i).copied().unwrap_or(Repr::F64);
                let l = self.body.new_local(ty.clone(), repr, Some(format!("arg{i}")));
                self.body.params.push(l);
                forwarded.push(l);
            }
            // The trailing count an optional parameter needs travels with them.
            if info.ctor_takes_argc() {
                let argc = self.body.new_local(Ty::Num, Repr::Int, Some("argc".into()));
                self.body.params.push(argc);
                forwarded.push(argc);
            }
        }

        let entry = self.fresh();
        self.reachable.clear();
        self.start_entry(entry);
        self.reserve_argc(info.ctor_takes_argc());
        self.bind_class_environment(cname, this)?;
        // A constructor's parameters can be captured too, and the cells they
        // need are owed here rather than left for whichever body is built
        // next.
        self.create_param_cells();
        self.flush_param_cells();
        self.unpack_params()?;
        if let Some((m, _)) = declared {
            let params = info.ctor.clone().unwrap_or_default();
            self.parameter_defaults(&m.value.params, &params, &info.ctor_repr)?;
        }
        // `super(...)` comes first, so the base has built its half of the
        // object before a field initialiser can read it.
        if forwards {
            let base = info.base.clone().expect("a forwarding ctor has a base");
            let mut args = vec![Operand::Copy(Place::Local(this))];
            args.extend(forwarded.iter().map(|l| Operand::Copy(Place::Local(*l))));
            let rv = self.user_call(format!("ts.{base}.ctor"), args, Ty::Void, Repr::Int);
            self.emit(StmtKind::Eval(rv));
        }
        // A parameter property stores its parameter into the field it
        // declared. It happens after the base constructor and before the
        // initialisers, which is where TypeScript puts it.
        if let Some((m, _)) = declared {
            for prm in &m.value.params.items {
                if !crate::infer::is_param_property(prm) {
                    continue;
                }
                let BindingPattern::BindingIdentifier(id) = &prm.pattern else { continue };
                let Some(sym) = self.sym_of(id) else { continue };
                let Some(&from) = self.vars.get(&sym) else { continue };
                let name = id.name.as_str();
                let Some(index) = info.fields.iter().position(|f| f.name == name) else {
                    continue;
                };
                let f = info.fields[index].clone();
                let (rv, _, _) = self.convert(
                    RValue::Use(Operand::Copy(Place::Local(from))),
                    self.body.ty_of(from).clone(),
                    self.body.repr_of(from),
                    &f.ty,
                    f.repr,
                );
                self.emit(StmtKind::Assign(
                    Place::Field {
                        base: this,
                        index: index as u32,
                        owner: FieldOwner::Class(cname.to_string()),
                    },
                    rv,
                ));
            }
        }

        // Field initialisers run before the constructor body, as they do in
        // JavaScript.
        for el in &class.body.body {
            let ClassElement::PropertyDefinition(pd) = el else { continue };
            if pd.r#static || pd.declare { continue; }
            // `key_name` rather than `prop_name`: a `#private` key is a
            // `PrivateIdentifier` and a computed one is an expression, and
            // `prop_name` answers `None` for both, so the initialiser beside
            // one was skipped without a word. `class C { #v: number = 2 }`
            // read back zero, and assigning the same field in the constructor
            // worked, which is what made it look like a private-field read
            // rather than a field-initialiser bug; `readonly [TypeId] =
            // TypeId` left a null pointer in a slot typed `string` and the
            // read segfaulted. An error rather than a skip for the same
            // reason: checking gave this field a slot, so a name it cannot
            // spell here is the two halves disagreeing.
            let Some(fname) = self.key_name(&pd.key) else {
                return err(self.file, pd.span, "a field whose name the builder cannot spell");
            };
            let Some(index) = info.fields.iter().position(|f| f.name == fname) else {
                continue;
            };
            let f = &info.fields[index];
            // An arrow taking the instance as its receiver makes no closure
            // here: its body is built and the field waits for a read.
            if self.a.receiver_field(cname, &fname).is_some()
                && let Some(init) = &pd.value
            {
                self.expr(init)?;
                let instances = self.a.receiver_field_instances.get(&(cname.to_string(), fname.clone())).cloned();
                if let Expression::ArrowFunctionExpression(arrow) = init.without_parentheses() {
                    for s in instances.unwrap_or_default() {
                        let Some(body) = crate::infer::GenericSyntax::Arrow(arrow).body() else { break };
                        let outer = std::mem::replace(&mut self.scope, s);
                        let built = self.lambda(arrow.node_id(), &arrow.params, body, arrow.span);
                        self.scope = outer;
                        built?;
                    }
                }
                continue;
            }
            let rv = match &pd.value {
                Some(init) => self.expr_as(init, &f.ty.clone(), f.repr)?.0,
                None if f.may_be_absent() => self.convert(
                    RValue::Use(Operand::Const(Const::Undef)), Ty::Undef, Repr::F64, &f.ty, f.repr,
                ).0,
                None => continue,
            };
            self.emit(StmtKind::Assign(
                Place::Field {
                    base: this,
                    index: index as u32,
                    owner: FieldOwner::Class(cname.to_string()),
                },
                rv,
            ));
        }
        // Initialize data fields installed by prototype mixins before running
        // the constructor body (so constructor assignments take precedence).
        if let Some(mixins) = self.a.class_mixins.get(cname).cloned() {
            let save_file = self.file;
            for m in mixins {
                if m.kind != crate::infer::MixinMemberKind::Field {
                    continue;
                }
                let Some(index) = info.fields.iter().position(|f| f.name == m.name) else {
                    continue;
                };
                let f = &info.fields[index];
                self.file = m.file;
                let unit = self.graph.unit(m.file);
                let Some(local) = unit.local_node_id(m.node) else { continue };
                let oxc_ast::AstKind::ObjectProperty(prop) = unit.semantic.nodes().kind(local) else {
                    continue;
                };
                let init_expr = &prop.value;
                let rv = self.expr_as(init_expr, &f.ty.clone(), f.repr)?.0;
                self.emit(StmtKind::Assign(
                    Place::Field {
                        base: this,
                        index: index as u32,
                        owner: FieldOwner::Class(cname.to_string()),
                    },
                    rv,
                ));
            }
            self.file = save_file;
        }
        if let Some((_, fbody)) = declared {
            self.scoped(&fbody.statements)?;
        }
        self.terminate(Term::Return(None));
        self.this_local = None;
        Ok(std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int))))
    }

    pub(in crate::build) fn build_method(
        &mut self,
        cname: &str,
        sig: &FnSig,
        params: &'a FormalParameters<'a>,
        fbody: &'a FunctionBody<'a>,
        span: Span,
    ) -> R<Body> {
        let name = sig.ll_name.trim_start_matches('@').to_string();
        if sig.is_async || sig.is_generator {
            let name = if self.detached { format!("{name}.detached") } else { name };
            return self.build_coroutine(sig, &name, params, fbody, span, Some(cname), None);
        }
        let ret = (sig.ret.clone(), sig.ret_repr);
        let name = if self.detached { format!("{name}.detached") } else { name };
        self.body = Body::new(name, ret);
        self.body.self_class = Some(cname.to_string());
        self.body.is_async = sig.is_async;
        self.vars.clear();
        self.loops.clear();
        self.labels.clear();
        self.unwind.clear();
        self.unwind_entry.clear();

        let this = self.body.new_local(
            Ty::Class(cname.to_string()),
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
        self.dispatch_proto_method_overrides(cname, sig, this)?;
        self.bind_class_environment(cname, this)?;
        if let Some(want_this) = self.a.method_this.get(&sig.ll_name).cloned()
            && want_this != Ty::Class(cname.to_string())
        {
            let (rv, ty, repr) = if matches!(want_this.inner(), Ty::Iface(_) | Ty::Class(_)) {
                self.convert(
                    RValue::Use(Operand::Copy(Place::Local(this))),
                    Ty::Class(cname.to_string()),
                    Repr::F64,
                    &want_this,
                    Repr::F64,
                )
            } else {
                self.checked_narrow(
                    RValue::Use(Operand::Copy(Place::Local(this))),
                    Ty::Class(cname.to_string()),
                    Repr::F64,
                    &want_this,
                )?
            };
            let narrowed = self.body.new_local(ty, repr, Some("this.narrow".into()));
            self.emit(StmtKind::Assign(Place::Local(narrowed), rv));
            self.this_local = Some(narrowed);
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
        self.scoped(&fbody.statements)?;
        if sig.ret == Ty::Void || (sig.is_generator && !sig.is_async) {
            // A generator that runs off its end returns nothing, which the
            // step reporting its end reads as `undefined`.
            self.terminate(Term::Return(None));
        } else if crate::infer::check::voidable_ret(&sig.ret) {
            // A declared return that admits the absence is one a body may
            // fall off the end of, and what it answers there is `undefined`.
            // An `unreachable` was the terminator instead, so the last `if`
            // of such a body ran whichever arm the optimiser folded it into.
            let v = self.into_temp(
                RValue::Use(Operand::Const(Const::Undef)),
                sig.ret.clone(),
                Repr::F64,
            );
            self.terminate(Term::Return(Some(v)));
        } else {
            self.terminate(Term::Unreachable);
        }
        self.this_local = None;
        let _ = span;
        Ok(std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int))))
    }

    /// If any `Object.assign(Target.prototype, { m: fn })` patches this method
    /// (on this class or a subclass inheriting it), check the per-class patch
    /// slot at entry (deepest subclass first) and forward to the closure when set.
    fn dispatch_proto_method_overrides(&mut self, cname: &str, sig: &FnSig, this: LocalId) -> R<()> {
        if self.detached {
            return Ok(());
        }
        let Some(mut targets) = self.a.proto_method_overrides.get(&sig.ll_name).cloned() else {
            return Ok(());
        };
        let depth = |c: &str| -> usize {
            let mut n = 0;
            let mut at = self.a.classes.get(c).and_then(|ci| ci.base.clone());
            while let Some(b) = at {
                n += 1;
                at = self.a.classes.get(&b).and_then(|ci| ci.base.clone());
            }
            n
        };
        targets.sort_by_key(|(c, _, _)| std::cmp::Reverse(depth(c)));
        let param_locals: Vec<LocalId> = self.body.params[1..1 + sig.params.len()].to_vec();
        for (target, mname, slot_ty) in targets {
            let Ty::Fn(fn_ty) = slot_ty.inner().clone() else { continue };
            let next_target = self.fresh();
            if target != cname {
                let is_sub = self.into_temp(
                    RValue::IsInstance {
                        value: Operand::Copy(Place::Local(this)),
                        base: cname.to_string(),
                        class: target.clone(),
                    },
                    Ty::Bool,
                    Repr::Int,
                );
                let check_patch = self.fresh();
                self.terminate(Term::If { cond: is_sub, then: check_patch, else_: next_target });
                self.start(check_patch);
            }
            let g = Analysis::proto_global(&target, &mname);
            let patch = self.into_temp(RValue::Load(Place::Global(g)), slot_ty.clone(), Repr::F64);
            let present = self.into_temp(
                RValue::Binary(BinOp::Ne, patch.clone(), Operand::Const(Const::Undef)),
                Ty::Bool,
                Repr::Int,
            );
            let run_patch = self.fresh();
            self.terminate(Term::If { cond: present, then: run_patch, else_: next_target });
            self.start(run_patch);
            let (fn_rv, fn_t, fn_r) = self.convert(
                RValue::Use(patch),
                slot_ty.clone(),
                Repr::F64,
                slot_ty.inner(),
                Repr::F64,
            );
            let callee = self.materialise(fn_rv, fn_t, fn_r);
            let mut args: Vec<Operand> = Vec::new();
            if let Some(this_ty) = &fn_ty.this_param {
                let (trv, tt, tr) = self.convert(
                    RValue::Use(Operand::Copy(Place::Local(this))),
                    Ty::Class(cname.to_string()),
                    Repr::F64,
                    this_ty,
                    Repr::F64,
                );
                args.push(self.materialise(trv, tt, tr));
            }
            for (idx, pty) in fn_ty.params.iter().enumerate() {
                if let Some(&plocal) = param_locals.get(idx) {
                    let from_ty = sig.params[idx].clone();
                    let from_repr = sig.param_repr.get(idx).copied().unwrap_or(Repr::F64);
                    let (arv, at, ar) = self.convert(
                        RValue::Use(Operand::Copy(Place::Local(plocal))),
                        from_ty,
                        from_repr,
                        pty,
                        Repr::F64,
                    );
                    args.push(self.materialise(arv, at, ar));
                } else {
                    args.push(zero_of(pty, Repr::F64));
                }
            }
            let count = match self.argc {
                Some(argc) => Operand::Copy(Place::Local(argc)),
                None => Operand::Const(Const::Int(sig.params.len() as i64)),
            };
            let call = self.closure_call_n(
                Callee::Closure(callee),
                args,
                count,
                fn_ty.ret.clone(),
                Repr::F64,
            );
            if sig.ret == Ty::Void {
                self.emit(StmtKind::Eval(call));
                self.terminate(Term::Return(None));
            } else {
                let (rrv, rt, rr) = self.convert(call, fn_ty.ret.clone(), Repr::F64, &sig.ret, sig.ret_repr);
                let out = self.materialise(rrv, rt, rr);
                self.terminate(Term::Return(Some(out)));
            }
            self.start(next_target);
        }
        Ok(())
    }

    // Reserve the count before temporary locals: the emitter reads parameters
    // positionally, including parameters whose bindings become captured cells.
    pub(in crate::build) fn reserve_argc(&mut self, needed: bool) {
        self.argc = None;
        self.arguments_local = None;
        self.lazy_arguments = None;
        if !needed {
            return;
        }
        let l = self.body.new_local(Ty::Num, Repr::Int, Some("argc".into()));
        self.body.params.push(l);
        self.argc = Some(l);
        if self.body.env_shape.is_some() {
            self.body.argc = Some(l);
        }
    }

    fn build_one(
        &mut self,
        sig: &FnSig,
        params: &'a FormalParameters<'a>,
        fbody: LamBody<'a>,
        span: Span,
    ) -> R<Body> {
        let name = sig.ll_name.trim_start_matches('@').to_string();
        if sig.is_async || sig.is_generator {
            // A state machine is built from a statement list, and a concise
            // arrow has none. `async <A>(a: A) => e` is the only syntax that
            // reaches here with one, and writing the body in braces is what
            // the reader can do about it.
            let LamBody::Block(fbody) = fbody else {
                return err(
                    self.file,
                    span,
                    "an `async` generic arrow needs a block body: write                      `async <A>(a: A) => { return e }`",
                );
            };
            return self.build_coroutine(sig, &name, params, fbody, span, None, sig.receiver.clone());
        }
        let ret = (sig.ret.clone(), sig.ret_repr);
        self.body = Body::new(name, ret);
        self.body.is_async = sig.is_async;
        self.vars.clear();
        self.loops.clear();
        self.labels.clear();
        self.unwind.clear();
        self.unwind_entry.clear();

        // The receiver a `this` parameter declared, ahead of the parameters
        // as a closure's entry takes it.
        self.this_local = None;
        let mut pending_this = None;
        if let Some(t) = &sig.receiver {
            let (l, pending) = self.receiver_param(t);
            self.this_local = l;
            pending_this = pending.map(|p| (t.clone(), p));
        }

        for (i, p) in params.items.iter().enumerate() {
            let ty = sig.params.get(i).cloned().unwrap_or(Ty::Void);
            let repr = sig.param_repr.get(i).copied().unwrap_or(Repr::F64);
            self.bind_param(&p.pattern, p.initializer.as_deref(), ty, repr);
        }
        // The rest is the last parameter, and the call site already packed it.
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
        if let Some((t, (raw, view))) = pending_this
            && (self.static_home.is_some() || crate::infer::lambda_reads_receiver(&fbody))
        {
            let l = self.receiver_view(&t, raw, view);
            self.this_local = Some(l);
        }
        if let (Some(home), Some(this)) = (self.static_home.take(), self.this_local) {
            self.bind_static_environment(&home, this, span)?;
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
        // A concise arrow answers with its expression, so what would be the
        // fall-off-the-end question below is a `return` here.
        if let LamBody::Expr(e) = fbody {
            if self.adopts_return(e) {
                self.return_adopting(e)?;
            } else if sig.ret == Ty::Void {
                let (rv, ty, repr) = self.expr(e)?;
                if crate::mir::rc_managed(&ty) {
                    let o = self.into_temp(rv, ty, repr);
                    self.emit(StmtKind::Eval(RValue::Use(o)));
                } else {
                    self.emit(StmtKind::Eval(rv));
                }
                self.terminate(Term::Return(None));
            } else {
                let (rv, t, r) = self.expr_as(e, &sig.ret.clone(), sig.ret_repr)?;
                let o = self.materialise(rv, t, r);
                self.terminate(Term::Return(Some(o)));
            }
            self.this_local = None;
            let _ = span;
            return Ok(std::mem::replace(
                &mut self.body,
                Body::new(String::new(), (Ty::Void, Repr::Int)),
            ));
        }
        let LamBody::Block(fbody) = fbody else { unreachable!() };
        self.scoped(&fbody.statements)?;
        // Falling off the end is only legal when nothing was promised.
        if sig.ret == Ty::Void || (sig.is_generator && !sig.is_async) {
            // A generator that runs off its end returns nothing, which the
            // step reporting its end reads as `undefined`.
            self.terminate(Term::Return(None));
        } else if crate::infer::check::voidable_ret(&sig.ret) {
            // A declared return that admits the absence is one a body may
            // fall off the end of, and what it answers there is `undefined`.
            // An `unreachable` was the terminator instead, so the last `if`
            // of such a body ran whichever arm the optimiser folded it into.
            let v = self.into_temp(
                RValue::Use(Operand::Const(Const::Undef)),
                sig.ret.clone(),
                Repr::F64,
            );
            self.terminate(Term::Return(Some(v)));
        } else {
            self.terminate(Term::Unreachable);
        }
        self.this_local = None;
        let _ = span;
        Ok(std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int))))
    }
}

/// The arrow with this node under an initialiser, through casts,
/// parentheses and a call handing it to an identity.
fn arrow_under<'a>(e: &'a Expression<'a>, node: NodeId) -> Option<&'a ArrowFunctionExpression<'a>> {
    match e {
        Expression::ArrowFunctionExpression(a) if a.node_id() == node => Some(a),
        Expression::ParenthesizedExpression(p) => arrow_under(&p.expression, node),
        Expression::TSAsExpression(a) => arrow_under(&a.expression, node),
        Expression::TSSatisfiesExpression(a) => arrow_under(&a.expression, node),
        Expression::CallExpression(c) => {
            c.arguments.iter().filter_map(|a| a.as_expression()).find_map(|a| arrow_under(a, node))
        }
        _ => None,
    }
}

/// What a module binding holds before `main` reaches its declaration, which a
/// function called earlier can read: `let n: number | undefined;` is
/// `undefined` there, and an optional number's `undefined` is one of its spare
/// NaNs rather than the zero every other type starts as.
fn global_init(t: &Ty, r: Repr) -> String {
    match t {
        Ty::Opt(inner, n) if inner.is_num() => {
            format!("0x{:016X}", crate::ty::opt_num_absent(*n))
        }
        _ => zero_init(t.ll_repr(r)),
    }
}

fn zero_init(ll: &str) -> String {
    if ll == "double" { "0.0" } else { "zeroinitializer" }.to_string()
}

/// A value written out in full, which reads the same wherever it is read.
impl Builder<'_> {
    /// Whether an initialiser is a value fixed while compiling: a literal, or
    /// arithmetic and bitwise operators over numbers and number constants
    /// declared so before it. Such a `const` is its initialiser at every read,
    /// which is what lets a flag a module defines once, `const kReading = 1 <<
    /// 11`, fold into the test that reads it rather than load a global the
    /// start-up wrote.
    fn constant_expression(&self, e: &Expression<'_>) -> bool {
        literal(e) || self.numeric_constant(e)
    }

    fn numeric_constant(&self, e: &Expression<'_>) -> bool {
        match e {
            Expression::NumericLiteral(_) => true,
            Expression::BinaryExpression(b) => {
                use oxc_syntax::operator::BinaryOperator as B;
                matches!(
                    b.operator,
                    B::Addition | B::Subtraction | B::Multiplication | B::Division | B::Remainder
                        | B::ShiftLeft | B::ShiftRight | B::ShiftRightZeroFill
                        | B::BitwiseOR | B::BitwiseAnd | B::BitwiseXOR
                ) && self.numeric_constant(&b.left)
                    && self.numeric_constant(&b.right)
            }
            Expression::UnaryExpression(u) => {
                matches!(u.operator, UnaryOperator::UnaryNegation | UnaryOperator::BitwiseNot)
                    && self.numeric_constant(&u.argument)
            }
            Expression::ParenthesizedExpression(p) => self.numeric_constant(&p.expression),
            Expression::Identifier(id) => self
                .sym_of_ref(id)
                .and_then(|s| self.literal_consts.get(&s).copied())
                .is_some_and(|init| self.numeric_constant(init)),
            _ => false,
        }
    }
}

fn literal(e: &Expression<'_>) -> bool {
    match e {
        Expression::NumericLiteral(_) | Expression::StringLiteral(_) | Expression::BooleanLiteral(_) => true,
        Expression::UnaryExpression(u) => {
            u.operator == UnaryOperator::UnaryNegation && matches!(u.argument, Expression::NumericLiteral(_))
        }
        Expression::ParenthesizedExpression(p) => literal(&p.expression),
        _ => false,
    }
}
