//! Blocks, temporaries, locals and the lookups into `Analysis`: what every
//! lowering below needs and none of it is about any particular syntax.

use std::sync::Arc;
use super::*;

impl<'a> Builder<'a> {
    pub fn new(a: &'a Analysis, graph: &'a Graph<'a>) -> Builder<'a> {
        let cached_described_ids = a.described_ids();
        let cached_described_index: HashMap<Ty, i64> = cached_described_ids
            .iter()
            .enumerate()
            .map(|(i, ty)| (ty.clone(), i as i64))
            .collect();
        let described_set: HashSet<Ty> = a.described.iter().cloned().collect();
        let described_has_obj = a.described.iter().any(|t| matches!(t, Ty::Shape(_) | Ty::Class(_)));
        Builder {
            icu: crate::icu::Needs::default(),
            argc: None,
            scope: 0,
            a,
            graph,
            file: 0,
            body: Body::new(String::new(), (Ty::Void, Repr::Int)),
            cur: 0,
            vars: HashMap::default(),
            no_grow: HashSet::default(),
            no_check: HashSet::default(),
            loops: Vec::new(),
            labels: HashMap::default(),
            pending_label: None,
            span: Span::default(),
            no_narrow: false,
            dead: false,
            reachable: HashSet::default(),
            this_local: None,
            static_home: None,
            detached: false,
            absent_args: None,
            guarded: false,
            unwind: Vec::new(),
            unwind_entry: Vec::new(),
            ins_max_array: 100,
            fn_thunks: std::collections::BTreeSet::new(),
            property_getters: HashMap::default(),
            class_static_hooks: HashMap::default(),
            global_resolvers: HashMap::default(),
            layout_readers: HashMap::default(),
            union_readers: HashMap::default(),
            object_readers: HashMap::default(),
            view_unboxers: HashMap::default(),
            fn_unboxers: HashMap::default(),
            fn_unbox_has_foreign: HashMap::default(),
            fn_to_erased_helper: None,
            erased_fn_sources: HashMap::default(),
            erased_fn_all: HashSet::default(),
            deferred_ctor_unboxers: Vec::new(),
            any_method_caller: None,
            any_call_fallback: None,
            any_key_callers: HashMap::default(),
            class_method_callers: HashMap::default(),
            desc_rest_getters: HashMap::default(),
            desc_member_getters: HashMap::default(),
            any_bind_thunks: HashMap::default(),
            desc_class_callers: HashMap::default(),
            pre_eval_args: HashMap::default(),
            shape_declared_setters: HashMap::default(),
            class_declared_setters: HashMap::default(),
            shared_vt_stubs: HashSet::default(),
            shared_vt_values: HashMap::default(),
            shared_vt_walks: HashMap::default(),
            shared_vt_methods: HashMap::default(),
            shared_vt_getters: HashMap::default(),
            shared_vt_undef_getters: HashMap::default(),
            shared_vt_setters: HashMap::default(),
            shared_vt_prop_reads: HashMap::default(),
            shared_vt_present: HashMap::default(),
            shared_vt_delete: HashMap::default(),
            shared_vt_index_writes: HashMap::default(),
            shared_vt_index_deletes: HashMap::default(),
            shared_vt_layouts: HashMap::default(),
            shared_vt_absent_entries: HashMap::default(),
            shared_vt_absent_props: HashMap::default(),
            shared_vt_refusals: HashMap::default(),
            shared_vt_prop_refusals: HashMap::default(),
            unknown_adder: None,
            tagged_numberers: HashMap::default(),
            container_readers: HashMap::default(),
            boxed_fields_readers: HashMap::default(),
            boxed_fields_view_reader: None,
            shape_view_ops_built: false,
            spread_own_layout_helpers: HashMap::default(),
            shape_spread_by_id_helper: None,
            instance_props_reader: None,
            ctor_of_helpers: HashMap::default(),
            ctor_name_helpers: HashMap::default(),
            layout_copiers: HashMap::default(),
            described_readers: HashMap::default(),
            stringing: HashSet::default(),
            tagged_stringers: HashMap::default(),
            tagged_converters: HashMap::default(),
            convert_depth: 0,
            protocol_generators: HashMap::default(),
            js_nullable_narrow: None,
            family: None,
            early_cells: HashMap::default(),
            layout_setters: HashMap::default(),
            rest_openers: HashMap::default(),
            class_setters: HashMap::default(),
            class_rest_openers: HashMap::default(),
            unknown_setter: None,
            unknown_idx_setter: None,
            unknown_idx_num_setter: None,
            json_reviver: None,
            json_reviver_ctx: None,
            described_inspector: None,
            inspect_fn_helper: None,
            unwrap_ifaces_helper: None,
            class_inspectors: HashMap::default(),
            layout_inspectors: HashMap::default(),
            layout_own_inspectors: HashMap::default(),
            value_inspectors: HashMap::default(),
            ins_joins: Vec::new(),
            value_inspecting: None,
            json_described: None,
            refused: None,
            format_writers: HashMap::default(),
            fn_meta: std::collections::BTreeMap::new(),
            fn_meta_used: false,
            boxed_iterators: HashMap::default(),
            array_views: HashMap::default(),
            adapted_array_targets: HashSet::default(),
            view_callbacks: HashMap::default(),
            collection_queries: HashMap::default(),
            prototype_setter: None,
            map_proto_getter_name: None,
            assign_described: None,
            own_symbols_helper: None,
            shape_own_has: HashMap::default(),
            boxed_member_stores: HashMap::default(),
            ctor_of_unknown_helper: None,
            constructor_thunks: std::collections::BTreeSet::new(),
            class_envs: HashMap::default(),
            discard: false,
            discarded_calls: HashSet::default(),
            bound_envs: HashMap::default(),
            bound_thunks: std::collections::BTreeSet::new(),
            method_abis: None,
            method_decls: HashMap::default(),
            detached_wanted: Vec::new(),
            detached_asked: std::collections::BTreeSet::new(),
            fn_adapters: HashMap::default(),
            api_methods: HashMap::default(),
            dynamic_calls: HashMap::default(),
            arguments_local: None,
            lazy_arguments: None,
            witnesses: std::collections::BTreeMap::new(),
            erased_views: std::collections::BTreeSet::new(),
            view_entries: std::collections::BTreeMap::new(),
            view_tables: std::collections::BTreeMap::new(),
            view_properties: std::collections::BTreeMap::new(),
            views: std::collections::BTreeMap::new(),
            defer_witnesses: false,
            cached_described_ids,
            cached_described_index,
            described_set,
            described_has_obj,
            fresh_descs: Vec::new(),
            fresh_desc_index: HashMap::default(),
            deferred_helpers: Vec::new(),
            live_descs_filter: None,
            live_desc_entries: None,
            live_shapes_filter: None,
            live_classes_filter: None,
            live_desc_class_ancestors: HashSet::default(),
            addend_kind_helper: None,
            obj_to_string_helper: None,
            proto_of_unknown_helper: None,
            desc_has_field_helpers: HashMap::default(),
            wanted_views: std::collections::BTreeSet::new(),
            recast_pairs: std::collections::BTreeMap::new(),
            view_flows: std::collections::BTreeSet::new(),
            always_active_flows: std::collections::BTreeSet::new(),
            forgiving_witnesses: HashSet::default(),
            recasts: std::collections::BTreeMap::new(),
            str_index_used: false,
            cleanups: Vec::new(),
            last_using: None,
            strings: Vec::new(),
            string_index: HashMap::default(),
            used_rt: std::collections::BTreeSet::new(),
            globals: HashMap::default(),
            literal_consts: HashMap::default(),
            envs: Vec::new(),
            frames: Vec::new(),
            frame_of: HashMap::default(),
            extra: Vec::new(),
            lifted: HashSet::default(),
            refusals: Vec::new(),
            announce: false,
            par_bodies: Vec::new(),
            param_cells: Vec::new(),
            owned_rest: None,
            param_boxes: Vec::new(),
            param_patterns: Vec::new(),
            taken_globals: HashSet::default(),
            static_globals: std::collections::BTreeMap::new(),
            worker_globals: std::collections::BTreeMap::new(),
            file_inits: HashMap::default(),
            json_compact: false,
            json_key: crate::build::lower::json::JsonKey::Root,
            json_tracking: false,
            json_answering: false,
            json_replacer_body: false,
            json_defining: None,
            json_writers: HashMap::default(),
            json_own_layout_writers: HashMap::default(),
            json_layout_writers: HashMap::default(),
            json_class_writers: HashMap::default(),
            json_value_writers: HashMap::default(),
            json_plainers: HashMap::default(),
            json_walks: [false; 2],
        }
    }

    pub(in crate::build) fn described_ids_slice(&self) -> &[Ty] {
        &self.cached_described_ids
    }

    pub(in crate::build) fn desc_allowed(&self, ty: &Ty) -> bool {
        if let Ty::Shape(s) = ty.inner()
            && let Some(ref shapes) = self.live_shapes_filter
            && !shapes.contains(s)
        {
            return false;
        }
        if let Ty::Class(c) = ty.inner()
            && let Some(ref classes) = self.live_classes_filter
            && !classes.contains(c)
        {
            return false;
        }
        let Some(ref set) = self.live_descs_filter else {
            return true;
        };
        match self.cached_described_index.get(ty).or_else(|| self.fresh_desc_index.get(ty)) {
            Some(id) => set.contains(id),
            None => false,
        }
    }

    pub(in crate::build) fn desc_or_subclass_allowed(&self, ty: &Ty) -> bool {
        if self.desc_allowed(ty) {
            return true;
        }
        if let Ty::Class(base) = ty {
            return self.live_desc_class_ancestors.contains(base);
        }
        false
    }

    pub(in crate::build) fn defer_helper(&mut self, helper: DeferredHelper) {
        self.deferred_helpers.push(helper);
    }


    /// Record what could not be built, for a place that cannot answer `Err`.
    ///
    /// `convert` is the one, and `Builder::refusals` says why. The span is
    /// wherever the builder is standing, which is the statement being lowered.
    #[track_caller]
    pub(in crate::build) fn refuse(&mut self, msg: impl Into<String>) {
        self.record(crate::infer::Error::new(self.file, self.span, msg));
    }

    /// Write a refusal down, once.
    ///
    /// A body is built once per set of type arguments and again where a
    /// caller wants the answer written into storage of its own, and each
    /// building says the same thing about the same line.
    pub(in crate::build) fn record(&mut self, e: Error) {
        if self.full() || self.refusals.iter().any(|r| r.file == e.file && r.span == e.span && r.msg == e.msg) {
            return;
        }
        if self.announce {
            crate::infer::report(self.graph, &e);
        }
        self.refusals.push(e);
    }

    pub(in crate::build) fn full(&self) -> bool {
        self.refusals.len() >= crate::infer::max_errors()
    }

    /// What a body's builder answered, or nothing with its refusal written
    /// down, so the walk over the bodies goes on to the next.
    ///
    /// One refusal used to end the build, which made a program's distance
    /// from compiling a number nobody could read: each fix uncovered the next
    /// refusal and there was no telling how many were behind it. Bodies are
    /// independent of each other, so a refused one costs the rest nothing.
    /// What it leaves behind is the state of a body half built, and the next
    /// one must not inherit a `try` it is not inside or a `this` it does not
    /// have.
    pub(in crate::build) fn kept<T>(&mut self, built: R<T>) -> Option<T> {
        match built {
            Ok(v) => Some(v),
            Err(e) => {
                self.record(e);
                drop(self.swap_out());
                self.unwind_entry.clear();
                self.param_cells.clear();
                self.param_boxes.clear();
                self.param_patterns.clear();
                self.last_using = None;
                self.refused = None;
                None
            }
        }
    }

    pub(in crate::build) fn mark(&self) -> Mark {
        Mark {
            file: self.file,
            scope: self.scope,
            loops: self.loops.len(),
            unwind: self.unwind.len(),
            unwind_entry: self.unwind_entry.len(),
            cleanups: self.cleanups.len(),
        }
    }

    /// Stand where `mark` was taken, in a block of its own.
    ///
    /// The refused statement stopped wherever it was, which may be inside a
    /// block it had already ended or one it opened for an arm. Nothing is
    /// emitted from a build that refused anything, so what the fresh block
    /// buys is only that the statements after it are built as code that runs,
    /// and are held to everything a statement is held to.
    pub(in crate::build) fn rewind(&mut self, m: Mark) {
        self.file = m.file;
        self.scope = m.scope;
        self.loops.truncate(m.loops);
        self.unwind.truncate(m.unwind);
        self.unwind_entry.truncate(m.unwind_entry);
        self.cleanups.truncate(m.cleanups);
        self.last_using = None;
        self.refused = None;
        let b = self.fresh();
        self.start_entry(b);
    }

    pub(in crate::build) fn emit(&mut self, k: StmtKind) {
        // Nothing after a return, a break or a throw can run, so it is not
        // written down. Emitting it anyway leaves statements in a block no edge
        // reaches, which the verifier rejects and the backend would emit for
        // nothing.
        if self.dead {
            return;
        }
        let b = self.cur;
        let span = self.span;
        self.body.block(b).stmts.push(Stmt::new(k, span));
    }

    pub(in crate::build) fn terminate(&mut self, t: Term) {
        if self.dead {
            return;
        }
        let b = self.cur;
        let span = self.span;
        if matches!(self.body.blocks[b as usize].term, Term::Unreachable) {
            // Naming a block as a successor is what makes it reachable, and a
            // block nothing named is one no statement should be written into.
            for succ in t.successors() {
                self.reachable.insert(succ);
            }
            let blk = self.body.block(b);
            blk.term = t;
            blk.span = span;
        }
    }

    pub(in crate::build) fn start(&mut self, b: BlockId) {
        self.cur = b;
        self.dead = !self.reachable.contains(&b);
    }

    /// Begin a body at a block nothing jumps to, because control arrives from
    /// outside the graph.
    pub(in crate::build) fn start_entry(&mut self, b: BlockId) {
        self.reachable.insert(b);
        self.start(b);
    }

    /// Everything from here to the next block start is unreachable.
    pub(in crate::build) fn stop(&mut self) {
        let dead = self.fresh();
        self.start(dead);
        self.dead = true;
    }

    pub(in crate::build) fn fresh(&mut self) -> BlockId {
        self.body.new_block()
    }

    pub(in crate::build) fn temp(&mut self, ty: Ty, repr: Repr) -> LocalId {
        self.body.new_temp(ty, repr)
    }

    pub(in crate::build) fn intern(&mut self, s: &str) -> u32 {
        if let Some(i) = self.string_index.get(s) {
            return *i;
        }
        let i = self.strings.len() as u32;
        self.strings.push(s.to_string());
        self.string_index.insert(s.to_string(), i);
        i
    }

    /// What an expression's type is, under whichever instantiation is being
    /// built.
    ///
    /// A generic function's second set of type arguments types the same
    /// syntax again, so the same `NodeId` means two things and the scope says
    /// which. The fall-back is what the first set found, which is what
    /// everything outside a generic body has.
    pub(in crate::build) fn node_ty(&self, id: NodeId) -> Ty {
        self.node_ty_opt(id).unwrap_or(Ty::Void)
    }

    /// The same question where the absence is the answer: a node nothing
    /// typed is not a node that turned out to be `void`.
    pub(in crate::build) fn node_ty_opt(&self, id: NodeId) -> Option<Ty> {
        if self.scope != 0
            && let Some(t) = self.a.scoped_ty.get(&(self.scope, id))
        {
            return Some(t.clone());
        }
        self.a.ty.get(&id).cloned()
    }

    /// The property a key names, computed or not, where checking settled it.
    ///
    /// A computed key whose type is one literal is that literal's text, and
    /// the answer is read back rather than derived a second time: the layout
    /// reserved its slot under the name checking gave it, and a second
    /// derivation that disagreed would store through the wrong offset.
    pub(in crate::build) fn key_name(&self, key: &PropertyKey<'_>) -> Option<String> {
        if let Some(n) = crate::infer::field_name(key) {
            return Some(n);
        }
        let e = key.as_expression()?;
        self.a.key_name(self.scope, e.node_id()).map(str::to_string)
    }

    /// Resolve a known field and evaluate its index exactly once. A literal
    /// type fixes the offset, but calls that produce that key still run.
    pub(in crate::build) fn evaluated_index_key(&mut self, index: &'a Expression<'a>) -> R<Option<String>> {
        let key = match self.a.index_plan(self.scope, index.node_id()) {
            Some(crate::infer::IndexKey::Named(key)) => Some(key.clone()),
            _ => None,
        };
        if key.is_some() {
            let (rv, ty, repr) = self.expr(index)?;
            self.materialise(rv, ty, repr);
        }
        Ok(key)
    }

    pub(in crate::build) fn node_repr_opt(&self, id: NodeId) -> Option<Repr> {
        if self.scope != 0
            && let Some(r) = self.a.scoped_repr.get(&(self.scope, id))
        {
            return Some(*r);
        }
        self.a.repr.get(&id).copied()
    }

    /// How a variable is held. One place decides, because a caller defaulting
    /// to an integer while a lambda defaults to a double stores i64 into a
    /// slot the other reads as a double.
    ///
    /// The default is Int, which is where the demotion fixpoint starts: a
    /// symbol with no entry was never forced to a double. Defaulting the other
    /// way is not just slower, it stops an integer loop folding to its closed
    /// form and turns a benchmark that finished instantly into a hundred
    /// million float iterations.
    pub(in crate::build) fn var_repr(&self, sym: SymbolId) -> Repr {
        if self.scope != 0
            && let Some(r) = self.a.scoped_var_repr.get(&(self.scope, sym))
        {
            return *r;
        }
        self.a.var_repr.get(&sym).copied().unwrap_or(Repr::Int)
    }

    pub(in crate::build) fn var_ty(&self, sym: SymbolId) -> Ty {
        if self.scope != 0
            && let Some(t) = self.a.scoped_var_ty.get(&(self.scope, sym))
        {
            return t.clone();
        }
        self.a.var_ty.get(&sym).cloned().unwrap_or(Ty::Void)
    }

    pub(in crate::build) fn node_repr(&self, id: NodeId) -> Repr {
        if self.scope != 0
            && let Some(r) = self.a.scoped_repr.get(&(self.scope, id))
        {
            return *r;
        }
        self.a.repr.get(&id).copied().unwrap_or(Repr::Int)
    }

    pub(in crate::build) fn sem(&self) -> &'a Semantic<'a> {
        &self.graph.units[self.file as usize].semantic
    }

    fn global_sym(&self, s: SymbolId) -> SymbolId {
        SymbolId::from_usize(s.index() + self.graph.unit(self.file).sym_base)
    }

    pub(in crate::build) fn sym_of(&self, id: &BindingIdentifier) -> Option<SymbolId> {
        Some(self.global_sym(id.symbol_id.get()?))
    }

    /// The binding a reference names, with an imported one resolved to the
    /// binding it was exported from.
    /// The file a namespace name reaches, as the checker resolved it: an
    /// imported binding, or a global whose surface is a `lib/` module.
    pub(in crate::build) fn namespace_file(&self, ns: &IdentifierReference) -> Option<crate::loader::FileId> {
        let dep = match self.sym_of_ref(ns) {
            Some(s) => self.a.namespaces.get(&s).copied(),
            None => crate::api::libs::global_name(ns.name.as_str())
                .and_then(|_| self.graph.unit(self.file).dep(&crate::api::global_library_key(&ns.name))),
        }?;
        match dep {
            crate::loader::Dep::File(f) => Some(f),
            _ => None,
        }
    }

    pub(in crate::build) fn sym_of_ref(&self, id: &IdentifierReference) -> Option<SymbolId> {
        let resolved = id.reference_id.get()
            .and_then(|rid| self.sem().scoping().get_reference(rid).symbol_id());
        let Some(s) = resolved else { return self.global_value(id.name.as_str()) };
        let g = self.a.aliased(self.global_sym(s));
        if self.a.global_aliases.contains(&g) {
            return self.global_value(id.name.as_str());
        }
        Some(g)
    }

    /// The binding behind a global whose library exports one of its own name,
    /// which the checker resolved the same way.
    fn global_value(&self, name: &str) -> Option<SymbolId> {
        let key = crate::api::global_library_key(name);
        let Some(crate::loader::Dep::File(from)) = self.graph.unit(self.file).dep(&key) else { return None };
        self.a.global_values.get(&(from, name.to_string())).copied()
    }

    /// Whether this write is the body half of an extension, which emits
    /// nothing. The checker asks the same question of the same syntax; this
    /// answers it from `ext_instances`, the store that survives into the
    /// build.
    pub(in crate::build) fn is_ext_write(&self, m: &StaticMemberExpression<'a>) -> bool {
        let name = m.property.name.as_str();
        let (base, proto) = match &m.object {
            Expression::StaticMemberExpression(inner)
                if inner.property.name.as_str() == "prototype" =>
            {
                let Expression::Identifier(b) = &inner.object else { return false };
                (b.name.as_str().to_string(), true)
            }
            Expression::Identifier(b) => (b.name.as_str().to_string(), false),
            _ => return false,
        };
        let iface = if proto { base } else { format!("{base}Constructor") };
        let Some(surface) = crate::api::extended_surface(&iface) else { return false };
        // Asked of the declarations rather than of the instantiations: a
        // write emits nothing whether or not anything calls the member, and a
        // shim compiled on its own has no call at all.
        self.a.ext_members.contains(&(surface.to_string(), name.to_string()))
    }

    /// The slot `globalThis.x` names, where `x` is a global the program
    /// declared.
    pub(in crate::build) fn ext_global_slot(
        &self,
        obj: &'a Expression<'a>,
        prop: &str,
    ) -> Option<crate::infer::ExtGlobal> {
        crate::loader::global_object(obj)?;
        self.a.ext_globals.get(prop).cloned()
    }

    /// A builtin or a library global read as a property of the global object:
    /// `globalThis.navigator`, `(globalThis as { Buffer?: typeof Buffer }).Buffer`.
    pub(in crate::build) fn global_object_member(
        &mut self,
        obj: &'a Expression<'a>,
        prop: &str,
        node: NodeId,
        span: Span,
    ) -> R<Option<(RValue, Ty, Repr)>> {
        let Some((root, cast)) = crate::loader::global_object(obj) else {
            return Ok(None);
        };
        if self.sym_of_ref(root).is_some() {
            return Ok(None);
        }
        if let Some(sym) = self.global_value(prop)
            && let Some((name, ty, repr)) = self.globals.get(&sym).cloned()
        {
            return Ok(Some((RValue::Load(Place::Global(name)), ty, repr)));
        }
        if matches!(self.node_ty(node).inner(), Ty::Fn(_))
            && crate::api::find("globalThis", prop).is_some_and(|m| m.has_value())
        {
            return Ok(None);
        }
        // `globalThis.Array` is the value the bare `Array` is, cast or not.
        if crate::infer::global_module(prop).is_none() {
            if let Some(s) = crate::api::surface_name(prop) {
                return Ok(Some(self.module_word(crate::loader::Dep::Builtin(s))));
            }
            if let Some(ctor) = crate::ty::builtin_ctor_name(prop) {
                return Ok(Some(self.module_word(crate::loader::Dep::Builtin(ctor))));
            }
        }
        if cast.is_none() {
            return Ok(None);
        }
        if let Some(m) = crate::infer::global_module(prop) {
            return Ok(Some(self.module_word(crate::loader::Dep::Builtin(m))));
        }
        if let Some(member) = ["", "globalThis"]
            .iter()
            .filter_map(|surface| crate::api::find(surface, prop))
            .find(|m| m.has_value() && crate::api::typed::value(self.a, m).is_some())
        {
            let (rv, ty, repr) = self.api_as_value(member, span)?;
            let want = self.node_ty(node);
            let wr = self.node_repr(node);
            return Ok(Some(self.convert(rv, ty, repr, &want, wr)));
        }
        Ok(None)
    }

    /// The builder's half of the same question, from the store that survives
    /// into the build.
    pub(in crate::build) fn is_ext_define(&self, c: &CallExpression<'a>) -> bool {
        let Some((surface, name)) = crate::infer::extend::define_property_target(c) else {
            return false;
        };
        self.a.ext_members.contains(&(surface.to_string(), name))
    }

    pub(in crate::build) fn fn_key(&self, name: &str) -> Option<&String> {
        self.a.fn_scope[self.file as usize].get(name)
    }

    pub(in crate::build) fn fn_sig(&self, name: &str) -> Option<&FnSig> {
        self.a.fns.get(self.fn_key(name)?)
    }

    pub(in crate::build) fn class_key(&self, name: &str) -> Option<&String> {
        self.a.class_scope[self.file as usize].get(name)
    }

    /// The enum an expression names.
    pub(in crate::build) fn enum_value(&self, e: &Expression<'_>) -> Option<String> {
        // `ns.E`, as `Infer::enum_value` reads it.
        if let Expression::StaticMemberExpression(m) = e
            && let Expression::Identifier(ns) = &m.object
            && let Some(f) = self.namespace_file(ns)
        {
            return self.a.enum_scope[f as usize].get(m.property.name.as_str()).cloned();
        }
        let Expression::Identifier(id) = e else { return None };
        if self.sym_of_ref(id).is_some_and(|s| self.a.var_ty.contains_key(&s)) {
            return None;
        }
        self.a.enum_scope[self.file as usize].get(id.name.as_str()).cloned()
    }

    /// A member's value as a constant, which is all an enum ever becomes.
    pub(in crate::build) fn enum_const(&mut self, val: &crate::infer::EnumVal) -> (RValue, Ty, Repr) {
        match val {
            crate::infer::EnumVal::Num(x) => {
                if crate::infer::is_integral(*x) {
                    (
                        RValue::Use(Operand::Const(Const::Int(*x as i64))),
                        Ty::Num,
                        Repr::Int,
                    )
                } else {
                    (
                        RValue::Use(Operand::Const(Const::F64(x.to_bits()))),
                        Ty::Num,
                        Repr::F64,
                    )
                }
            }
            crate::infer::EnumVal::Str(t) => {
                let i = self.intern(t);
                (RValue::Use(Operand::Const(Const::Str(i))), Ty::Str, Repr::F64)
            }
        }
    }

    /// The class an expression names, when it is the class itself rather than
    /// an instance of one.
    pub(in crate::build) fn class_value(&self, e: &'a Expression<'a>) -> Option<String> {
        self.a.class_value(e, self.file, |id| self.sym_of_ref(id), |object, name| {
            let file = match object {
                Expression::Identifier(namespace) => self.namespace_file(namespace),
                _ => None,
            }
            .or_else(|| match self.module_of(object) {
                Some(Dep::File(f)) => Some(f),
                Some(Dep::Builtin(m)) => crate::infer::overlay_member(self.a, self.file, m, name),
                _ => None,
            })?;
            let export = self.a.exports[file as usize].get(name)?;
            export.class.clone()
                .or_else(|| self.a.ctor_values.get(&export.var?).cloned())
                .or_else(|| self.a.static_home.get(&export.generic_class?).cloned())
        })
    }

    /// The builtin type the right of an `instanceof` names, where it names one
    /// rather than a class. The checker resolved the same name the same way.
    pub(in crate::build) fn builtin_value(&self, e: &'a Expression<'a>) -> Option<crate::ty::Ty> {
        let e = e.without_parentheses();
        if let Expression::StaticMemberExpression(m) = e
            && let Some((root, _)) = crate::loader::global_object(&m.object)
            && self.sym_of_ref(root).is_none()
        {
            return crate::ty::builtin_named(m.property.name.as_str());
        }
        let Expression::Identifier(id) = e else { return None };
        if self.sym_of_ref(id).is_some_and(|s| self.a.var_ty.contains_key(&s)) || self.class_value(e).is_some() {
            return None;
        }
        crate::ty::builtin_named(id.name.as_str())
    }

    /// Whether this access was proved in range: outright by the checker, or
    /// by the test a slice guard put outside this copy of the loop.
    pub(in crate::build) fn proved_in_range(&self, node: NodeId) -> bool {
        self.a.unchecked.contains(&node) || self.no_check.contains(&node)
    }

    pub(in crate::build) fn module_binding(&self, d: &VariableDeclarator<'_>) -> bool {
        d.init
            .as_ref()
            .and_then(crate::loader::module_specifier)
            .is_some_and(|s| self.graph.unit(self.file).dep(s).is_some())
    }

    /// The files with code in them, in the order their bodies run. A `.d.ts`
    /// has no code, only signatures, so nothing here visits one, and neither
    /// is a file reached only for its types, which node erases before the
    /// program runs and infer typed no body of.
    pub(in crate::build) fn code_files(&self) -> Vec<FileId> {
        let evaluated = self.graph.evaluated();
        self.graph
            .order
            .iter()
            .copied()
            .filter(|f| !self.graph.unit(*f).declaration && evaluated.contains(f))
            .collect()
    }

    /// The files whose top level is this program's start-up, in the order
    /// start-up evaluates them: what the entry reaches for a value over an
    /// edge that is not a worker's.
    ///
    /// A worker's files are still compiled: their functions and classes are
    /// this binary's like any other. What is different is when their top level
    /// runs, which is on the thread the worker is rather than in `main`.
    pub(in crate::build) fn main_files(&self) -> Vec<FileId> {
        self.thread_files(self.graph.entry)
    }

    /// The files with code in them a thread starting at `root` evaluates, in
    /// its own order.
    fn thread_files(&self, root: FileId) -> Vec<FileId> {
        self.graph
            .evaluation_order(root)
            .into_iter()
            .filter(|f| !self.graph.unit(*f).declaration)
            .collect()
    }

    /// Every file a `new Worker(...)` names.
    pub(in crate::build) fn worker_entries(&self) -> Vec<FileId> {
        self.graph.worker_entries()
    }

    /// The files one worker runs, in the order their bodies run in: its own
    /// dependencies first and its entry point last.
    ///
    /// Every file its entry reaches for a value, one start-up evaluates as
    /// well included: a worker has its own instance of each module it
    /// imports, so the file's top level runs here as it ran there, over
    /// bindings that are this thread's.
    pub(in crate::build) fn worker_files(&self, entry: FileId) -> Vec<FileId> {
        self.thread_files(entry)
    }

    /// Runs over every file with code in it, in dependency order, with `file`
    /// set.
    pub(in crate::build) fn each_file<T>(
        &mut self,
        mut pass: impl FnMut(&mut Self, &'a [Statement<'a>]) -> R<Vec<T>>,
    ) -> R<Vec<T>> {
        let mut out = Vec::new();
        for f in self.code_files() {
            self.file = f;
            let body = &self.graph.unit(f).program.body;
            out.extend(pass(self, body)?);
        }
        Ok(out)
    }

    /// Assign an rvalue into a fresh temporary and return it as an operand.
    /// Reading one member out of a tagged value.
    ///
    /// The slot says how it is held: a pointer member is the word with its tag
    /// masked off, and only a `number` is behind one.
    pub(in crate::build) fn sum_get(&self, of: &Ty, member: &Ty, value: Operand) -> RValue {
        // A described box is read at the type the test proved, which is not
        // one of the seven members and so has no slot of its own to find.
        let slot = self
            .a
            .slot_of(of, member)
            .map(|(s, _)| s)
            .or_else(|| {
                let members = self.a.tagged_members(of).unwrap_or_default();
                (crate::ty::shape_tagged(of, &members) && crate::ty::boxable(member))
                    .then_some(crate::ty::SumSlot::Desc)
            })
            .unwrap_or(crate::ty::SumSlot::Ptr);
        RValue::SumGet { value, ty: member.clone(), slot }
    }

    /// One member read out of a tagged cell, asking a container first.
    ///
    /// For a sum the load is the whole of it: a sum names its members exactly,
    /// so the tag that got here proved the type. An `unknown`'s array tag is
    /// any array and its record tag is any record, so what the tag proved is
    /// the shape; the container is asked what its slots hold before any of
    /// them is read as a tagged word.
    pub(in crate::build) fn tagged_member_read(
        &mut self,
        of: &Ty,
        member: &Ty,
        value: Operand,
        repr: Repr,
    ) -> Operand {
        let guard = if *of == Ty::Unknown {
            match member {
                Ty::Array(_) => Some("ts_unknown_array"),
                Ty::Dict(_) => Some("ts_unknown_record"),
                _ => None,
            }
        } else {
            None
        };
        let rv = match guard {
            Some(h) => self.rt_call(h, vec![value], member.clone(), repr),
            None => self.sum_get(of, member, value),
        };
        self.into_temp(rv, member.clone(), repr)
    }

    /// Whether a layout records which of its properties were written, and the
    /// index of the word it records them in.
    ///
    /// Logical metadata indices follow data fields. Class layout helpers map
    /// them to the shared family prefix; shapes keep their trailing word.
    pub(in crate::build) fn presence_of(&self, owner: &FieldOwner) -> Option<u32> {
        if let FieldOwner::Class(name) = owner {
            let class = self.a.classes.get(name)?;
            return (class.presence_words != 0).then_some(class.fields.len() as u32);
        }
        let FieldOwner::Shape(i) = owner else { return None };
        if !crate::infer::shape_tracks_presence(self.a, *i) {
            return None;
        }
        Some(self.a.shapes.get(*i as usize)?.fields.len() as u32)
    }

    /// Which of its layout's property orders the literal at `node` wrote, for
    /// the word a value of a layout made in more than one order carries.
    pub(in crate::build) fn literal_order(&self, node: NodeId, shape: u32) -> u32 {
        let Some(sh) = self.a.shapes.get(shape as usize) else { return 0 };
        if sh.key_orders.len() <= 1 {
            return 0;
        }
        self.a
            .literal_keys
            .get(&node)
            .and_then(|keys| sh.written_keys.iter().position(|w| w == keys))
            .and_then(|at| sh.written_order.get(at).copied())
            .unwrap_or(0)
    }

    /// The same for a literal that writes one of several layouts, whose node
    /// names no one order: the checker handed over the order it writes this
    /// layout in.
    pub(in crate::build) fn member_order(&self, keys: &[String], shape: u32) -> u32 {
        let Some(sh) = self.a.shapes.get(shape as usize) else { return 0 };
        if sh.key_orders.len() <= 1 {
            return 0;
        }
        sh.written_keys
            .iter()
            .position(|w| w == keys)
            .and_then(|at| sh.written_order.get(at).copied())
            .unwrap_or(0)
    }

    /// Runs `visit` once for each order values of a layout were made in,
    /// under a switch on the word saying which this value was. A layout made
    /// in one order, nearly every one, is one visit and no switch.
    ///
    /// An `ordered` layout's value is walked in the order its list gives,
    /// one property to a visit, and `whole` is false for each of those: the
    /// visit is then one step of a loop and not the object from its start.
    ///
    /// An `open` layout's value may have properties its type does not
    /// declare, and each of those is a visit of its own where the value has
    /// it, with its name and its value as the `unknown` it is.
    pub(in crate::build) fn each_key_order(
        &mut self,
        base: LocalId,
        shape: u32,
        mut visit: impl FnMut(&mut Self, Entry<'_>) -> R<()>,
    ) -> R<()> {
        let Some(sh) = self.a.shapes.get(shape as usize) else {
            return err(self.file, self.span, "unknown object layout");
        };
        if sh.open {
            return self.each_open_key(base, shape, visit);
        }
        if sh.ordered {
            let names: Vec<String> = sh.fields.iter().map(|f| f.name.clone()).collect();
            return self.each_logged_key(base, shape, |b, i| {
                visit(b, Entry::Declared(std::slice::from_ref(&names[i as usize]), false))
            });
        }
        let slot = crate::infer::shape_order_slot(self.a, shape);
        let (Some(slot), orders) = (slot, sh.key_orders.clone()) else {
            let order = crate::build::json_key_order(sh);
            return visit(self, Entry::Declared(&order, true));
        };
        let which = self.into_temp(
            RValue::Load(Place::Field { base, index: slot, owner: FieldOwner::Shape(shape) }),
            Ty::Num,
            Repr::Int,
        );
        let blocks: Vec<BlockId> = orders.iter().map(|_| self.fresh()).collect();
        let join = self.fresh();
        let arms = blocks.iter().enumerate().skip(1).map(|(at, b)| (Const::Int(at as i64), *b)).collect();
        self.terminate(Term::Switch { scrutinee: which, arms, default: blocks[0] });
        for (order, block) in orders.iter().zip(blocks) {
            self.start(block);
            visit(self, Entry::Declared(order, true))?;
            self.terminate(Term::Goto(join));
        }
        self.start(join);
        Ok(())
    }

    /// The walk of an `open` layout's value: its record's names in the order
    /// the record has them where it has a record, and its list otherwise.
    ///
    /// One loop either way, so each property's code is written once. A turn
    /// takes its entry from the record or from the list, and a name the
    /// layout declares is the same switch arm from both.
    fn each_open_key(
        &mut self,
        base: LocalId,
        shape: u32,
        mut visit: impl FnMut(&mut Self, Entry<'_>) -> R<()>,
    ) -> R<()> {
        let (Some((slot, words)), Some(rest_slot)) =
            (crate::infer::shape_log(self.a, shape), crate::infer::shape_rest_slot(self.a, shape))
        else {
            return err(self.file, self.span, "this layout keeps no record of what its type does not declare");
        };
        let names: Vec<String> = self.a.shapes[shape as usize].fields.iter().map(|f| f.name.clone()).collect();
        let table = self.layout_names(shape);
        let owner = FieldOwner::Shape(shape);
        let regs: Vec<LocalId> = (0..words)
            .map(|w| {
                let r = self.temp(Ty::Num, Repr::Int);
                self.emit(StmtKind::Assign(
                    Place::Local(r),
                    RValue::Load(Place::Field { base, index: slot + w, owner: owner.clone() }),
                ));
                r
            })
            .collect();
        let held = crate::infer::rest_ty();
        let record_ty = held.inner().clone();
        let rest = self.borrow_temp(
            RValue::Load(Place::Field { base, index: rest_slot, owner }),
            held.clone(),
            Repr::F64,
            base,
        );
        let order_ty = Ty::Array(Arc::new(Ty::Num)).opt();
        let order = self.temp(order_ty.clone(), Repr::F64);
        self.emit(StmtKind::Assign(Place::Local(order), RValue::Use(Operand::Const(Const::Undef))));
        let at = self.temp(Ty::Num, Repr::Int);
        self.emit(StmtKind::Assign(Place::Local(at), RValue::Use(Operand::Const(Const::Int(0)))));
        let cur = self.temp(Ty::Num, Repr::Int);
        self.emit(StmtKind::Assign(Place::Local(cur), RValue::Use(Operand::Const(Const::Int(0)))));
        let entry = self.temp(Ty::Num, Repr::Int);
        self.emit(StmtKind::Assign(Place::Local(entry), RValue::Use(Operand::Const(Const::Int(0)))));
        let has = self.into_temp(RValue::Binary(BinOp::Ne, rest.clone(), Operand::Const(Const::Undef)), Ty::Bool, Repr::Int);
        let (init, head, done) = (self.fresh(), self.fresh(), self.fresh());
        let (from_record, named, other) = (self.fresh(), self.fresh(), self.fresh());
        let (from_list, listed_entry, dispatch) = (self.fresh(), self.fresh(), self.fresh());
        self.terminate(Term::If { cond: has.clone(), then: init, else_: head });

        self.start(init);
        let (record, _, _) = self.convert(RValue::Use(rest.clone()), held.clone(), Repr::F64, &record_ty, Repr::F64);
        let record = self.borrow_temp(record, record_ty.clone(), Repr::F64, base);
        let opened = self.rt_call("ts_record_order_open", vec![record], order_ty, Repr::F64);
        self.emit(StmtKind::Assign(Place::Local(order), opened));
        self.terminate(Term::Goto(head));

        self.start(head);
        self.terminate(Term::If { cond: has, then: from_record, else_: from_list });

        self.start(from_record);
        let (record, _, _) = self.convert(RValue::Use(rest.clone()), held.clone(), Repr::F64, &record_ty, Repr::F64);
        let record = self.borrow_temp(record, record_ty.clone(), Repr::F64, base);
        let pos = self.rt_call(
            "ts_record_step_next",
            vec![record.clone(), Operand::Copy(Place::Local(order)), Operand::Copy(Place::Local(at))],
            Ty::Num,
            Repr::Int,
        );
        let pos = self.into_temp(pos, Ty::Num, Repr::Int);
        let more = self.into_temp(RValue::Binary(BinOp::Ge, pos.clone(), Operand::Const(Const::Int(0))), Ty::Bool, Repr::Int);
        self.terminate(Term::If { cond: more, then: named, else_: done });
        self.start(named);
        self.emit(StmtKind::Assign(Place::Local(cur), RValue::Use(pos.clone())));
        let next = self.into_temp(RValue::Binary(BinOp::Add, pos.clone(), Operand::Const(Const::Int(1))), Ty::Num, Repr::Int);
        self.emit(StmtKind::Assign(Place::Local(at), RValue::Use(next)));
        let key = self.rt_call(
            "ts_record_step_key",
            vec![record, Operand::Copy(Place::Local(order)), pos],
            Ty::Str,
            Repr::F64,
        );
        let key = self.into_temp(key, Ty::Str, Repr::F64);
        let found = self.rt_call("ts_json_name_index", vec![table, key.clone()], Ty::Num, Repr::Int);
        let found = self.into_temp(found, Ty::Num, Repr::Int);
        self.emit(StmtKind::Assign(Place::Local(entry), RValue::Binary(BinOp::Add, found, Operand::Const(Const::Int(1)))));
        let undeclared = self.into_temp(
            RValue::Binary(BinOp::Eq, Operand::Copy(Place::Local(entry)), Operand::Const(Const::Int(0))),
            Ty::Bool,
            Repr::Int,
        );
        self.terminate(Term::If { cond: undeclared, then: other, else_: dispatch });
        self.start(other);
        let (record, _, _) = self.convert(RValue::Use(rest), held, Repr::F64, &record_ty, Repr::F64);
        let record = self.borrow_temp(record, record_ty, Repr::F64, base);
        let val = self.rt_call(
            "ts_record_step_val",
            vec![record, Operand::Copy(Place::Local(order)), Operand::Copy(Place::Local(cur))],
            Ty::Unknown,
            Repr::F64,
        );
        let value = self.into_temp(val, Ty::Unknown, Repr::F64);
        visit(self, Entry::Other { key, value })?;
        self.terminate(Term::Goto(head));

        self.start(from_list);
        let low = self.into_temp(
            RValue::Binary(BinOp::BitAnd, Operand::Copy(Place::Local(regs[0])), Operand::Const(Const::Int(255))),
            Ty::Num,
            Repr::Int,
        );
        let more = self.into_temp(RValue::Binary(BinOp::Ne, low.clone(), Operand::Const(Const::Int(0))), Ty::Bool, Repr::Int);
        self.terminate(Term::If { cond: more, then: listed_entry, else_: done });
        self.start(listed_entry);
        self.emit(StmtKind::Assign(Place::Local(entry), RValue::Use(low)));
        self.shift_log(&regs);
        self.terminate(Term::Goto(dispatch));

        self.start(dispatch);
        let arms: Vec<(Const, BlockId)> = (0..names.len()).map(|i| (Const::Int(i as i64 + 1), self.fresh())).collect();
        self.terminate(Term::Switch { scrutinee: Operand::Copy(Place::Local(entry)), arms: arms.clone(), default: head });
        for (i, (_, block)) in arms.iter().enumerate() {
            self.start(*block);
            visit(self, Entry::Declared(std::slice::from_ref(&names[i]), false))?;
            self.terminate(Term::Goto(head));
        }
        self.start(done);
        Ok(())
    }

    /// A list held in locals moved down one entry, the low byte of each word
    /// coming from the word after it.
    fn shift_log(&mut self, regs: &[LocalId]) {
        for w in 0..regs.len() {
            let down = self.into_temp(
                RValue::Binary(BinOp::UShr, Operand::Copy(Place::Local(regs[w])), Operand::Const(Const::Int(8))),
                Ty::Num,
                Repr::Int,
            );
            let kept = self.into_temp(RValue::Binary(BinOp::BitAnd, down, Operand::Const(Const::Int(0xFF_FFFF))), Ty::Num, Repr::Int);
            let value = match regs.get(w + 1) {
                Some(up) => {
                    let low = self.into_temp(
                        RValue::Binary(BinOp::BitAnd, Operand::Copy(Place::Local(*up)), Operand::Const(Const::Int(255))),
                        Ty::Num,
                        Repr::Int,
                    );
                    let top = self.into_temp(RValue::Binary(BinOp::Shl, low, Operand::Const(Const::Int(24))), Ty::Num, Repr::Int);
                    RValue::Binary(BinOp::BitOr, kept, top)
                }
                None => RValue::Use(kept),
            };
            self.emit(StmtKind::Assign(Place::Local(regs[w]), value));
        }
    }

    /// The record a value keeps of what its type does not declare, or
    /// `undefined`, read off the layout the value was made at: a slot of a
    /// narrower layout may hold a wider one, whose record is elsewhere in it.
    pub(in crate::build) fn rest_of(&mut self, value: &Operand, shape: u32) -> R<Operand> {
        let held = crate::infer::rest_ty();
        let out = self.temp(held, Repr::F64);
        self.each_widened(value, shape, |b, at, layout| {
            let rv = match (at.local(), crate::infer::shape_rest_slot(b.a, layout)) {
                (Some(base), Some(index)) => RValue::Load(Place::Field { base, index, owner: FieldOwner::Shape(layout) }),
                _ => RValue::Use(Operand::Const(Const::Undef)),
            };
            b.emit(StmtKind::Assign(Place::Local(out), rv));
            Ok(())
        })?;
        Ok(Operand::Copy(Place::Local(out)))
    }

    /// Whether a slot of this layout may hold a value that keeps such a
    /// record: one of its own, or of a wider layout the prefix rule lets in.
    pub(in crate::build) fn may_hold_rest(&self, shape: u32) -> bool {
        let keeps = |i: u32| crate::infer::shape_rest_slot(self.a, i).is_some();
        keeps(shape) || self.a.widened.get(&shape).is_some_and(|wider| wider.iter().any(|w| keeps(*w)))
    }

    /// The record a value keeps, in a local of its own where it has one,
    /// and the block to go on from where it has none. The caller is left in
    /// the block that has it.
    fn rest_record(&mut self, object: &Operand, shape: u32, none: BlockId) -> R<Operand> {
        let held = crate::infer::rest_ty();
        let rest = self.rest_of(object, shape)?;
        let has = self.into_temp(RValue::Binary(BinOp::Ne, rest.clone(), Operand::Const(Const::Undef)), Ty::Bool, Repr::Int);
        let look = self.fresh();
        self.terminate(Term::If { cond: has, then: look, else_: none });
        self.start(look);
        let record_ty = held.inner().clone();
        let (record, _, _) = self.convert(RValue::Use(rest), held, Repr::F64, &record_ty, Repr::F64);
        Ok(self.into_temp(record, record_ty, Repr::F64))
    }

    /// Whether the value has a property under this name that its type does
    /// not declare. Asked only of a name the layout does not declare: the
    /// record names the declared ones too, to say where they stand.
    pub(in crate::build) fn rest_entry(&mut self, object: &Operand, shape: u32, key: Operand) -> R<Operand> {
        let out = self.temp(Ty::Bool, Repr::Int);
        self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(Operand::Const(Const::Bool(false)))));
        let join = self.fresh();
        let record = self.rest_record(object, shape, join)?;
        let slot = self.rt_call_args("ts_map_slot_str", vec![record.clone(), key.clone()]);
        self.used_rt.insert("ts_map_slot_str");
        let slot = self.into_temp(slot, Ty::Undef, Repr::F64);
        let own = self.into_temp(RValue::Binary(BinOp::Ne, slot, Operand::Const(Const::Undef)), Ty::Bool, Repr::Int);
        let (hit, check_proto) = (self.fresh(), self.fresh());
        self.terminate(Term::If { cond: own, then: hit, else_: check_proto });
        self.start(hit);
        self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(Operand::Const(Const::Bool(true)))));
        self.terminate(Term::Goto(join));
        self.start(check_proto);
        let ph = self.rt_call("ts_map_proto_has", vec![record, key], Ty::Num, Repr::Int);
        let ph = self.into_temp(ph, Ty::Num, Repr::Int);
        self.emit(StmtKind::Assign(Place::Local(out), RValue::Binary(BinOp::Eq, ph, Operand::Const(Const::Int(1)))));
        self.terminate(Term::Goto(join));
        self.start(join);
        Ok(Operand::Copy(Place::Local(out)))
    }

    /// That property removed, where the value has it.
    pub(in crate::build) fn rest_delete(&mut self, object: &Operand, shape: u32, key: Operand) -> R<()> {
        let join = self.fresh();
        let record = self.rest_record(object, shape, join)?;
        let rv = self.rt_call("ts_map_delete", vec![record, Operand::Const(Const::F64(0)), key], Ty::Bool, Repr::Int);
        self.emit(StmtKind::Eval(rv));
        self.terminate(Term::Goto(join));
        self.start(join);
        Ok(())
    }

    /// Read `key` out of an overflow rest dict (`Dict<Unknown>`) — checking
    /// own entries and any dynamic prototype attached via `ts_map_set_proto` —
    /// into `out` and branch to `join`.
    pub(in crate::build) fn rest_dict_read_into(
        &mut self,
        dict: Operand,
        key: Operand,
        out: LocalId,
        join: BlockId,
    ) {
        let rv = self.rt_call(
            "ts_map_property_get",
            vec![dict, key, Operand::Const(Const::Int(1))],
            Ty::Unknown,
            Repr::F64,
        );
        self.emit(StmtKind::Assign(Place::Local(out), rv));
        self.terminate(Term::Goto(join));
    }

    /// That property's value as the `unknown` it is, and `undefined` where
    /// the value has none. Asked on the same terms as `rest_entry`.
    pub(in crate::build) fn rest_value(&mut self, object: &Operand, shape: u32, key: Operand) -> R<Operand> {
        let out = self.temp(Ty::Unknown, Repr::F64);
        let (rv_u, _, _) = self.convert(
            RValue::Use(Operand::Const(Const::Undef)),
            Ty::Undef,
            Repr::F64,
            &Ty::Unknown,
            Repr::F64,
        );
        self.emit(StmtKind::Assign(Place::Local(out), rv_u));
        let join = self.fresh();
        let record = self.rest_record(object, shape, join)?;
        self.rest_dict_read_into(record, key, out, join);
        self.start(join);
        Ok(Operand::Copy(Place::Local(out)))
    }

    /// Hands a value the record of what its type does not declare, which is
    /// the value's from here.
    pub(in crate::build) fn set_rest(&mut self, object: &Operand, shape: u32, rest: Operand) {
        let (Some(base), Some(index)) = (object.local(), crate::infer::shape_rest_slot(self.a, shape)) else { return };
        self.emit(StmtKind::Assign(Place::Field { base, index, owner: FieldOwner::Shape(shape) }, RValue::Use(rest)));
    }

    /// Runs `visit` with a layout's value at the layout it was made at.
    ///
    /// The prefix rule lets a slot of one layout hold a value of a wider one,
    /// whose properties past the prefix are still its own, enumerated,
    /// printed and written as JSON. Every object's header says which layout
    /// it is, so this is a switch on that over the layouts `Analysis::widened`
    /// says may be in the slot, and a single visit where there are none.
    pub(in crate::build) fn each_widened(
        &mut self,
        v: &Operand,
        shape: u32,
        mut visit: impl FnMut(&mut Self, Operand, u32) -> R<()>,
    ) -> R<()> {
        let wider: Vec<(u32, u32)> = self
            .a
            .widened
            .get(&shape)
            .iter()
            .flat_map(|v| v.iter())
            .copied()
            .filter(|w| {
                *w != shape
                    && matches!(self.a.shape_ty(*w), Ty::Shape(_))
                    && self.live_shapes_filter.as_ref().is_none_or(|live| live.contains(w))
            })
            .filter_map(|w| self.a.layout_id(&FieldOwner::Shape(w)).map(|lid| (w, lid)))
            .collect();
        let Some(base) = v.local().filter(|_| !wider.is_empty()) else {
            return visit(self, v.clone(), shape);
        };
        let which = self.into_temp(RValue::UnionIndex(v.clone()), Ty::Num, Repr::Int);
        let (join, default) = (self.fresh(), self.fresh());
        let arms: Vec<(Const, BlockId)> = wider.iter().map(|(_, lid)| (Const::Int(i64::from(*lid)), self.fresh())).collect();
        self.terminate(Term::Switch { scrutinee: which, arms: arms.clone(), default });
        for ((w, _), (_, block)) in wider.iter().zip(&arms) {
            self.start(*block);
            let at = self.borrow_temp(RValue::Use(v.clone()), Ty::Shape(*w), Repr::F64, base);
            visit(self, at, *w)?;
            self.terminate(Term::Goto(join));
        }
        self.start(default);
        visit(self, v.clone(), shape)?;
        self.terminate(Term::Goto(join));
        self.start(join);
        Ok(())
    }

    /// A property a wider layout in a slot has past the slot's own that `want`
    /// cannot hold, which is what a walk of the slot's value into a record or
    /// a list of `want`s would have to write.
    pub(in crate::build) fn wider_misfit(&self, slot: u32, layout: u32, want: &Ty) -> Option<(String, Ty)> {
        let boxed = std::cell::RefCell::default();
        let assuming = std::cell::RefCell::default();
        let widened = std::cell::RefCell::default();
        let viewed = std::cell::RefCell::default();
        let relation = crate::relation::TypeRelation {
            a: self.a, boxed: &boxed, assuming: &assuming, widened: &widened, viewed: &viewed, no_views: true, type_level: false, js_erased: true,
        };
        let narrow = &self.a.shapes[slot as usize];
        self.a.shapes[layout as usize]
            .fields
            .iter()
            .find(|f| narrow.field(&f.name).is_none() && !relation.compatible(&f.ty, want))
            .map(|f| (f.name.clone(), f.ty.clone()))
    }

    /// A layout in a slot, wider than the slot's own, with a property a copy
    /// of the slot's value into `into` has no place for, and the property.
    /// node's copy has it, and a copy laid out while compiling cannot.
    pub(in crate::build) fn wider_extra(&self, slot: u32, into: &[crate::infer::Field]) -> Option<(u32, String)> {
        let narrow = &self.a.shapes[slot as usize];
        self.a.widened.get(&slot).iter().flat_map(|v| v.iter()).copied().filter(|w| *w != slot).find_map(|w| {
            self.a.shapes[w as usize]
                .fields
                .iter()
                .find(|f| narrow.field(&f.name).is_none() && !into.iter().any(|g| g.name == f.name))
                .map(|f| (w, f.name.clone()))
        })
    }

    /// The refusal `wider_extra` found, worded for the copy `what` names.
    pub(in crate::build) fn refuse_wider_copy<T>(&self, what: &str, slot: u32, found: (u32, String), span: Span) -> R<T> {
        let (layout, name) = found;
        err(
            self.file,
            span,
            format!(
                "{what} a `{}` here may copy a `{}` held in its place, whose `{name}` the copy has no \
                 property for; node's copy has it, so name the wider type where this reads it",
                self.a.show(&Ty::Shape(slot)),
                self.a.show(&Ty::Shape(layout)),
            ),
        )
    }

    /// Runs `visit` for each property an `ordered` layout's value has, by its
    /// field, in the order the value defined them.
    ///
    /// The list is read into locals a word at a time and shifted down a byte
    /// a turn, so the entry is always the low byte of the first and nothing
    /// indexes the object at a position only the run knows. A property is a
    /// switch arm, and the first nought ends it.
    pub(in crate::build) fn each_logged_key(
        &mut self,
        base: LocalId,
        shape: u32,
        mut visit: impl FnMut(&mut Self, u32) -> R<()>,
    ) -> R<()> {
        let Some((slot, words)) = crate::infer::shape_log(self.a, shape) else {
            return err(self.file, self.span, "this layout keeps no order of its own");
        };
        let fields = self.a.shapes[shape as usize].fields.len();
        let owner = FieldOwner::Shape(shape);
        let regs: Vec<LocalId> = (0..words)
            .map(|w| {
                let r = self.temp(Ty::Num, Repr::Int);
                self.emit(StmtKind::Assign(
                    Place::Local(r),
                    RValue::Load(Place::Field { base, index: slot + w, owner: owner.clone() }),
                ));
                r
            })
            .collect();
        let (head, body, next, done) = (self.fresh(), self.fresh(), self.fresh(), self.fresh());
        self.terminate(Term::Goto(head));
        self.start(head);
        let entry = self.into_temp(
            RValue::Binary(BinOp::BitAnd, Operand::Copy(Place::Local(regs[0])), Operand::Const(Const::Int(255))),
            Ty::Num,
            Repr::Int,
        );
        let more = self.into_temp(RValue::Binary(BinOp::Ne, entry.clone(), Operand::Const(Const::Int(0))), Ty::Bool, Repr::Int);
        self.terminate(Term::If { cond: more, then: body, else_: done });
        self.start(body);
        let arms: Vec<(Const, BlockId)> = (0..fields).map(|i| (Const::Int(i as i64 + 1), self.fresh())).collect();
        self.terminate(Term::Switch { scrutinee: entry, arms: arms.clone(), default: next });
        for (i, (_, block)) in arms.iter().enumerate() {
            self.start(*block);
            visit(self, i as u32)?;
            self.terminate(Term::Goto(next));
        }
        self.start(next);
        self.shift_log(&regs);
        self.terminate(Term::Goto(head));
        self.start(done);
        Ok(())
    }

    /// Whether the property at `index` is present, as a boolean.
    ///
    /// The word is read as an ordinary field, so this is three arithmetic
    /// operations and no machinery of its own.
    pub(in crate::build) fn is_present(
        &mut self,
        base: LocalId,
        owner: &FieldOwner,
        index: u32,
    ) -> Option<Operand> {
        if let FieldOwner::Class(name) = owner
            && !self.a.classes[name].fields[index as usize].may_be_absent()
        {
            return Some(Operand::Const(Const::Bool(true)));
        }
        let at = self.presence_of(owner)? + index / 32;
        let bits = self.into_temp(
            RValue::Load(Place::Field { base, index: at, owner: owner.clone() }),
            Ty::Num,
            Repr::Int,
        );
        let shifted = self.into_temp(
            RValue::Binary(BinOp::Shr, bits, Operand::Const(Const::Int(i64::from(index % 32)))),
            Ty::Num,
            Repr::Int,
        );
        let masked = self.into_temp(
            RValue::Binary(BinOp::BitAnd, shifted, Operand::Const(Const::Int(1))),
            Ty::Num,
            Repr::Int,
        );
        Some(self.into_temp(
            RValue::Binary(BinOp::Ne, masked, Operand::Const(Const::Int(0))),
            Ty::Bool,
            Repr::Int,
        ))
    }

    /// Append one value to an array, through the slot the runtime hands back.
    ///
    /// The three walks that enumerate a layout with an optional property build
    /// their answer rather than writing it out, because how many entries there
    /// are is not known until the object says.
    /// Whether an element of the array this local holds is stored through
    /// the array rather than into its slot: an `unknown[]` in a program
    /// where one may be an array of another element type, which converts
    /// what it is handed or stops (`mir::ask_widened_arrays` reads it).
    pub(in crate::build) fn widened_array(&self, base: LocalId) -> bool {
        self.a.arrays_widened.load(std::sync::atomic::Ordering::Relaxed)
            && matches!(self.body.locals[base as usize].ty.inner(), Ty::Array(e) if matches!(**e, Ty::Unknown | Ty::Any))
    }

    /// A write into the slots of an `unknown[]` that only a container of
    /// `unknown`s takes, `unshift` or `fill`: one of another element type
    /// stops by name rather than be handed words it would misread.
    pub(in crate::build) fn require_unknown_slots(&mut self, array: &Operand) {
        if array.local().is_some_and(|base| self.widened_array(base)) {
            let check = self.rt_call("ts_array_require_unknown_slots", vec![array.clone()], Ty::Void, Repr::Int);
            self.emit(StmtKind::Eval(check));
        }
    }

    pub(in crate::build) fn push_array(&mut self, array: &Operand, value: Operand, elem: &Ty, repr: Repr) {
        if matches!(elem, Ty::Unknown | Ty::Any) && array.local().is_some_and(|base| self.widened_array(base)) {
            let push = self.rt_call("ts_array_push_unknown", vec![array.clone(), value], Ty::Void, Repr::Int);
            self.emit(StmtKind::Eval(push));
            return;
        }
        let slot = self.slot_temp(elem.clone(), repr, array);
        let push = self.rt_call("ts_array_push_slot", vec![array.clone()], elem.clone(), repr);
        self.emit(StmtKind::Assign(Place::Local(slot), push));
        self.emit(StmtKind::Assign(Place::Cell(slot), RValue::Use(value)));
    }

    pub(in crate::build) fn push_onto(&mut self, arr: &Operand, v: Operand, elem: &Ty) {
        self.push_array(arr, v, elem, Repr::F64);
    }

    pub(in crate::build) fn into_temp(&mut self, rv: RValue, ty: Ty, repr: Repr) -> Operand {
        let t = self.temp(ty, repr);
        self.emit(StmtKind::Assign(Place::Local(t), rv));
        Operand::Copy(Place::Local(t))
    }

    /// Every module global and every static, with what it holds. A store into
    /// one replaces a value nothing else is holding, so the release pass needs
    /// the type: without it `Box.last = [..]` in a loop kept every array.
    pub fn global_types(&self) -> Vec<(String, Ty)> {
        self.globals.values().map(|(n, t, _)| (n.clone(), t.clone()))
            .chain(self.static_globals.iter().map(|(n, (_, t))| (n.clone(), t.clone())))
            .collect()
    }

    /// The pad in this function that a `throw` at the current point is caught
    /// by, which is only ever an enclosing `try`.
    pub(in crate::build) fn catch_target(&mut self) -> Option<BlockId> {
        self.unwind.last().copied()
    }

    /// The block a call at the current point unwinds to.
    ///
    /// Inside a `try` that is the handler. Outside one it is this body's
    /// fallback pad, because the frame may still own counted values that an
    /// exception passing through would otherwise strand: that is the whole of
    /// the leak in `tests/leaks/throw_across_frames.ts`. Whether the pad is
    /// worth emitting is decided in `rc.rs` once it is known what actually
    /// dies on the edge, so recording it here costs nothing when the answer is
    /// nothing.
    pub(in crate::build) fn unwind_target(&mut self) -> Option<BlockId> {
        if let Some(b) = self.unwind.last() {
            return Some(*b);
        }
        Some(self.fallback_pad())
    }

    /// This body's fallback pad, made on first use: a `Resume`, a coroutine's
    /// as much as any other body's, since what an exception leaving one does
    /// is `coro::guard`'s to catch.
    fn fallback_pad(&mut self) -> BlockId {
        if let Some(b) = self.body.fallback_pad {
            return b;
        }
        let b = self.body.new_block();
        self.body.blocks[b as usize].term = Term::Resume;
        self.body.fallback_pad = Some(b);
        b
    }


    /// A temporary whose slot holds a pointer to a value rather than the value.
    /// The runtime hands back a slot to write into for push and friends, and
    /// this is how the graph names "the thing that pointer points at".
    fn boxed_temp(&mut self, ty: Ty, repr: Repr) -> LocalId {
        let l = self.body.new_temp(ty, repr);
        self.body.locals[l as usize].boxed = true;
        l
    }

    /// A boxed temporary holding an interior pointer into `base`, which is what
    /// every runtime helper that hands back a slot returns. The container has
    /// to outlive the load or store that goes through it.
    pub(in crate::build) fn slot_temp(&mut self, ty: Ty, repr: Repr, base: &Operand) -> LocalId {
        let l = self.boxed_temp(ty, repr);
        self.body.locals[l as usize].borrows = base.local();
        l
    }


    /// A borrowed value whose uses keep its source alive. Callers must ensure
    /// the source continues to own the value throughout those uses, as in
    /// emitted JSON walks or raw bits passed to a borrowing runtime helper.
    pub(in crate::build) fn borrow_temp(&mut self, rv: RValue, ty: Ty, repr: Repr, from: LocalId) -> Operand {
        let o = self.into_temp(rv, ty, repr);
        if let Some(l) = o.local() {
            self.body.locals[l as usize].borrowed = true;
            self.body.locals[l as usize].borrows = Some(from);
        }
        o
    }

    pub(in crate::build) fn rt_call_args(&self, name: &'static str, args: Vec<Operand>) -> RValue {
        RValue::Call { func: Callee::Runtime(name), args }
    }
}
