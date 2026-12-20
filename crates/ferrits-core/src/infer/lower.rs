//! How a checked type is held.
//!
//! The check stage (`crates/checker`) says what a node is, as `tsc` types it,
//! over the loader's graph. This is where that answer becomes the
//! representation a value of it is held in, through the interning the rest of
//! infer uses, so a type lowered here and the same type spelled in an
//! annotation are one layout. A type with no representation is refused here,
//! by name.

use std::sync::Arc;
use oxc_span::Span;
use oxc_syntax::node::NodeId;

use crate::loader::{Dep, FileId, Graph};
use crate::ty::{FnTy, Nullish, Repr, Ty};

use super::{Field, Infer, UnionParts};

/// The check stage over a program.
pub struct Checked<'a> {
    pub checker: checker::Checker<'a>,
    /// The checker's file for each unit; an ambient module's view has none,
    /// its declarations being read in the file that wrote them.
    pub(super) file_of: Vec<Option<checker::FileId>>,
    /// The unit each checker file is, `None` for a lib declaration file.
    unit_of: Vec<Option<FileId>>,
    /// Types being lowered, outermost first, which is how a type that holds
    /// itself is caught.
    lowering: Vec<checker::TypeId>,
    /// Object types made to stand for a layout the check stage has no type
    /// for, so a narrowing over infer's declared type can carry it and the
    /// lowering hand it back.
    standing: rustc_hash::FxHashMap<Ty, checker::TypeId>,
    standing_for: rustc_hash::FxHashMap<checker::TypeId, Ty>,
    raising: Vec<Ty>,
    /// Every type raised so far, so each is one check-stage type however
    /// often it is handed over: a function type raised anew each time is a
    /// fresh signature and symbols, and a library raised per reference grew
    /// without bound.
    /// With it, whether that raise handed over a stand-in, which a hit says
    /// again through `opaque` as the raise did.
    raised: rustc_hash::FxHashMap<Ty, (checker::TypeId, bool)>,
    /// Whether a raise since this was cleared handed over a stand-in.
    opaque: bool,
    /// Whether a raise since this was cleared hit a pending/unfilled shape
    /// that will gain fields later, so the result must not be cached.
    transient: bool,
    /// Whether `raise_uncached` hit a recursive `Ty::Sum` cycle.
    raise_cycle: bool,
    /// Whether `declare_host` created any round-local stand-in that cannot be
    /// rebound in a later `analyze()` round.
    pub(super) host_standing: bool,
    /// Named API records raised during `declare_host`, rebound to the new
    /// round's interned shape ids when this `Checked` is reused.
    host_records: Vec<(checker::TypeId, String, bool)>,
    /// Whether `host_records` have been rebound for the current `Infer` round.
    host_rebound: bool,
    /// Well-known symbol property names (`"@@iterator"` -> `"__@iterator@<id>"`),
    /// populated lazily from `SymbolConstructor` so anonymous objects raised to
    /// `crates/checker` match symbol-keyed interface members.
    known_symbols: Option<rustc_hash::FxHashMap<String, String>>,
    /// Reverse mapping from infer symbol keys (`"@@..."`) to the checker's
    /// internal property names (`"__@...@<id>"`) recorded during `symbol_key`.
    symbol_key_rev: rustc_hash::FxHashMap<String, String>,
}

/// Whether a `Ty` carries no round-local shape, sum, union, or class ids and
/// therefore denotes the exact same type across `analyze()` rounds.
pub(super) fn is_round_invariant(t: &Ty) -> bool {
    match t {
        Ty::Shape(_) | Ty::Iface(_) | Ty::Sum(_) | Ty::Union(_) => false,
        Ty::Class(c) => matches!(
            c.as_str(),
            "Error"
                | "AggregateError"
                | "CancellationError"
                | "TypeError"
                | "RangeError"
                | "ReferenceError"
                | "SyntaxError"
                | "URIError"
                | "EvalError"
                | "DOMException"
                | "SuppressedError"
                | "ErrnoException"
        ),
        Ty::Opt(inner, _)
        | Ty::Array(inner)
        | Ty::ArrayMin(inner, _)
        | Ty::Dict(inner)
        | Ty::Set(inner)
        | Ty::Promise(inner)
        | Ty::Iter(inner)
        | Ty::AsyncGen(inner)
        | Ty::Group(inner) => is_round_invariant(inner),
        Ty::Indexed { object, value } => is_round_invariant(object) && is_round_invariant(value),
        Ty::Gen(e, r, n) => is_round_invariant(e) && is_round_invariant(r) && is_round_invariant(n),
        Ty::Map(k, v) => is_round_invariant(k) && is_round_invariant(v),
        Ty::Tuple(items) => items.as_slice().iter().all(is_round_invariant),
        Ty::OpenTuple(o) => {
            is_round_invariant(&o.array)
                && o.head.as_slice().iter().all(is_round_invariant)
                && is_round_invariant(&o.rest)
        }
        Ty::Fn(f) => {
            f.properties.is_none()
                && f.params.iter().all(is_round_invariant)
                && is_round_invariant(&f.ret)
                && f.this_param.as_ref().is_none_or(|tp| is_round_invariant(tp))
        }
        _ => true,
    }
}

impl<'a> Checked<'a> {
    pub(super) fn reset_round(&mut self) {
        self.lowering.clear();
        self.standing.retain(|t, _| is_round_invariant(t));
        self.standing_for.retain(|_, t| is_round_invariant(t));
        self.raising.clear();
        self.raised.retain(|t, _| is_round_invariant(t));
        self.opaque = false;
        self.transient = false;
        self.host_rebound = self.host_records.is_empty();
    }

    pub fn new(graph: &'a Graph<'a>, unchecked_index: bool) -> Self {
        let mut files = checker::parse_libs(Some("esnext"), &[]);
        files.extend(checker::parse_node_types());
        let mut unit_of: Vec<Option<FileId>> = vec![None; files.len()];
        let mut file_of = Vec::with_capacity(graph.units.len());
        for (i, unit) in graph.units.iter().enumerate() {
            if unit.ambient.is_some() {
                file_of.push(None);
                continue;
            }
            file_of.push(Some(files.len() as checker::FileId));
            unit_of.push(Some(i as FileId));
            files.push(checker::SourceFile {
                name: unit.path.display().to_string(),
                program: unit.program,
                semantic: &unit.semantic,
                node_base: unit.node_base,
                // Every file a program runs is an ECMAScript module, so its
                // top level is its own; a declaration file may still declare
                // into the global scope.
                force_module: !unit.path.to_string_lossy().ends_with(".d.ts"),
            });
        }
        let mut checker = checker::Checker::new(files);
        checker.options = checker::Options {
            no_unchecked_indexed_access: !unchecked_index,
            no_implicit_any: true,
            strict_property_initialization: true,
            assertions_keep_impossible: true,
            brand_tests_keep_lookalikes: true,
            string_objects: graph.makes_string_objects(),
            closure_assignments_keep_declared: true,
        };
        let mut resolutions = rustc_hash::FxHashMap::default();
        for (unit, from) in graph.units.iter().zip(&file_of) {
            let Some(from) = from else { continue };
            // A module with a file over its table stays the module to the
            // check stage, typed by the declarations that type node's: the
            // file implements node's own surface under node's own names.
            for (spec, dep) in &unit.deps {
                if let Dep::File(to) = dep
                    && let Some(Some(to)) = file_of.get(*to as usize)
                {
                    resolutions.insert((*from, spec.clone()), *to);
                    // node's builtins are CommonJS, so `import net from
                    // "node:net"` is the module where its file has no
                    // default, as `bind_imports` reads it.
                    if crate::api::libs::node_source(spec).is_some() {
                        checker.synthetic_default.insert(*to);
                    }
                }
            }
        }
        checker.set_module_resolutions(resolutions);
        Checked { checker, file_of, unit_of, lowering: Vec::new(), standing: Default::default(), standing_for: Default::default(), raising: Vec::new(), raised: Default::default(), opaque: false, transient: false, raise_cycle: false, host_standing: false, host_records: Vec::new(), host_rebound: true, known_symbols: None, symbol_key_rev: Default::default() }
    }
}

impl<'a> Infer<'a> {
    pub(super) fn checked(&mut self) -> &mut Checked<'a> {
        if self.checked.is_none() {
            self.checked = Some(Box::new(Checked::new(self.graph, self.unchecked_index)));
            self.declare_host();
            let mut records = Vec::new();
            let mut unreusable = false;
            let entries: Vec<(Ty, checker::TypeId)> = self
                .checked
                .as_ref()
                .expect("made above")
                .standing
                .iter()
                .map(|(t, &tid)| (t.clone(), tid))
                .collect();
            for (t, tid) in entries {
                if is_round_invariant(&t) {
                    continue;
                }
                match &t {
                    Ty::Shape(id) | Ty::Iface(id) => {
                        if let Some(rec) = self
                            .a
                            .shapes
                            .get(*id as usize)
                            .and_then(|s| s.name.as_deref())
                            .and_then(|n| n.strip_prefix("@rec "))
                        {
                            records.push((tid, rec.to_string(), matches!(t, Ty::Iface(_))));
                        } else {
                            unreusable = true;
                        }
                    }
                    _ => {
                        unreusable = true;
                    }
                }
            }
            let c = self.checked.as_mut().expect("made above");
            c.host_records = records;
            c.host_standing = unreusable;
            c.host_rebound = true;
        } else if !self.checked.as_ref().expect("some").host_rebound {
            let records = self.checked.as_ref().expect("some").host_records.clone();
            self.checked.as_mut().expect("some").host_rebound = true;
            for (tid, name, is_iface) in records {
                let quiet = std::mem::replace(&mut self.quiet, true);
                let ty = self.record_ty(&name);
                self.quiet = quiet;
                if let Some(ty) = ty {
                    let bound = match (ty, is_iface) {
                        (Ty::Shape(id), true) => Ty::Iface(id),
                        (other, _) => other,
                    };
                    let c = self.checked.as_mut().expect("some");
                    c.standing.insert(bound.clone(), tid);
                    c.standing_for.insert(tid, bound);
                }
            }
        }
        self.checked.as_mut().expect("made above")
    }

    /// What this compiler declares that no declaration file does, told to
    /// the check stage before it reads a line: the `ferrits:` modules the API
    /// table is, and the builtin types a program names by a name only this
    /// compiler knows, `GPUValue`.
    fn declare_host(&mut self) {
        let graph = self.graph;
        let mut names = std::collections::BTreeSet::new();
        let mut modules = std::collections::BTreeSet::new();
        for unit in graph.units.iter().filter(|u| u.ambient.is_none()) {
            for (spec, dep) in &unit.deps {
                if let Dep::Builtin(m) = dep {
                    modules.insert((spec.clone(), *m));
                }
            }
            for node in unit.semantic.nodes().iter() {
                if let oxc_ast::AstKind::TSTypeReference(r) = node.kind()
                    && r.type_arguments.is_none()
                    && let oxc_ast::ast::TSTypeName::IdentifierReference(id) = &r.type_name
                    && id.reference_id.get().and_then(|rid| unit.semantic.scoping().get_reference(rid).symbol_id()).is_none()
                {
                    names.insert(id.name.to_string());
                }
            }
        }
        for name in names {
            if self.checked().checker.knows_global(&name) {
                continue;
            }
            let quiet = std::mem::replace(&mut self.quiet, true);
            let t = self.builtin_named(Span::default(), &name, &mut super::decl::TypeArgs::Lowered(&[]));
            self.quiet = quiet;
            if let Some(t) = t
                && let Some(raised) = self.raise(&t)
            {
                self.checked().checker.declare_host_type(&name, raised);
            }
        }
        for (spec, m) in modules {
            if self.checked().checker.knows_module(&spec) {
                continue;
            }
            // A table reached under its internal name is typed as the node
            // module it is under, by the declarations that type that one,
            // unless that module is wholly a file: then those declarations
            // are the file's, and the table is a binding typed by itself.
            if spec.starts_with(crate::api::INTERNAL_NS)
                && crate::api::libs::node_source(&format!("node:{m}")).is_none()
            {
                let c = &mut self.checked().checker;
                if c.alias_module(&spec, &format!("node:{m}")) || c.alias_module(&spec, m) {
                    continue;
                }
            }
            let mut exports = Vec::new();
            for member in crate::api::members_of(m) {
                // A result or parameters a rule works out per call have
                // nothing true written in the signature, and say `any`.
                let t = crate::api::property(m, member.name).unwrap_or_else(|| {
                    let sig = member.sig(&Ty::Void);
                    let ret = if member.ret_from.is_some() || member.return_inferred { Ty::Any } else { sig.ret };
                    let params = if member.params_from.is_some() { vec![Ty::Any; sig.params.len()] } else { sig.params };
                    Ty::Fn(Arc::new(FnTy::with_rest(params, ret, sig.min, sig.variadic)))
                });
                // A record the table names is laid out first, so the check
                // stage sees its fields rather than an open object.
                let quiet = std::mem::replace(&mut self.quiet, true);
                let t = self.table_records(&t).unwrap_or(t);
                self.quiet = quiet;
                if let Some(raised) = self.raise(&t) {
                    exports.push((member.name.to_string(), raised));
                }
            }
            self.checked().checker.declare_host_module(&spec, &exports);
        }
    }

    /// What the check stage says `node` of the file being read is.
    pub(super) fn checked_type(&mut self, node: NodeId) -> Option<checker::TypeId> {
        let unit = self.file;
        let c = self.checked();
        let file = (*c.file_of.get(unit as usize)?)?;
        c.checker.type_at_node(file, node)
    }

    /// The type values at these nodes of the file being read share, each
    /// widened the way a declaration without an annotation widens it.
    pub(super) fn checked_widened_union(&mut self, nodes: &[NodeId]) -> Option<checker::TypeId> {
        let types = nodes.iter().map(|n| self.checked_type(*n)).collect::<Option<Vec<_>>>()?;
        let checker = &mut self.checked().checker;
        let widened: Vec<_> = types.into_iter().map(|t| checker.get_widened_literal_type(t)).collect();
        Some(checker.get_union_type(&widened))
    }

    /// What the check stage infers a function's body answers, where its
    /// type has a representation.
    pub(super) fn checked_body_return(&mut self, func: NodeId) -> Option<Ty> {
        let unit = self.file;
        let c = self.checked();
        let file = (*c.file_of.get(unit as usize)?)?;
        let t = c.checker.body_return_type(file, func)?;
        self.lower(Span::default(), t).ok()
    }

    /// What the check stage says a generator function's `return` hands back
    /// and its `yield`s are sent, where each has a representation. A `never`
    /// sent is a generator nobody types a `next(v)` for, and what a driver
    /// that does not know the type sends it is held as `unknown`.
    pub(super) fn checked_generator_parts(&mut self, func: NodeId) -> Option<(Ty, Ty)> {
        let unit = self.file;
        let c = self.checked();
        let file = (*c.file_of.get(unit as usize)?)?;
        let (_, returned, sent) = c.checker.generator_types(file, func)?;
        let returned = self.lower(Span::default(), returned).ok()?;
        let sent = match self.lower(Span::default(), sent).ok()? {
            Ty::Never => Ty::Unknown,
            t => t,
        };
        Some((returned, sent))
    }

    /// The object of a member read narrowed to `never`, which a branch the
    /// narrowing calls unreachable reads when it runs anyway: the binding at
    /// its declared type, so the read answers what node's does. `early.n` in
    /// the arm of `early === undefined ? a : early.n` that `tsc`'s wrong
    /// narrowing of a closure-assigned binding types `never` is the shape.
    pub(super) fn never_object(&mut self, object: &'a oxc_ast::ast::Expression<'a>, obj: Ty) -> Ty {
        if obj != Ty::Never {
            return obj;
        }
        let oxc_ast::ast::Expression::Identifier(id) = object.without_parentheses() else { return obj };
        let Some(sym) = self.sym_of(id) else { return obj };
        match self.var_ty_of(sym).cloned() {
            Some(declared) if declared != Ty::Never => {
                self.set_ty(object.node_id(), declared.clone());
                declared
            }
            _ => obj,
        }
    }

    fn checked_type_is_error(&mut self, t: checker::TypeId) -> bool {
        let c = &mut self.checked().checker;
        if matches!(c.view(t), checker::TypeView::Any | checker::TypeView::Unknown | checker::TypeView::Never) {
            return false;
        }
        let Some(error) = c.global_type_of("Error", Vec::new()) else { return false };
        c.is_type_assignable_to(t, error)
    }

    /// Whether the check stage types the node as a value that is there:
    /// its type, with no error at it, is its own non-nullable type.
    pub(super) fn checked_present(&mut self, node: NodeId) -> bool {
        let Some(t) = self.checked_type(node) else { return false };
        !self.checked_type_is_error(t)
            && self.checked().checker.get_non_nullable_type(t) == t
    }

    /// The same, of a type that says what the value is: `any` and `unknown`
    /// are their own non-nullable types and still hold `undefined`.
    pub(super) fn checked_known_present(&mut self, node: NodeId) -> bool {
        let Some(t) = self.checked_type(node) else { return false };
        if matches!(self.checked().checker.view(t), checker::TypeView::Any | checker::TypeView::Unknown) {
            return false;
        }
        if self.checked_type_is_error(t) {
            return false;
        }
        if !self.type_params.is_empty()
            && self.checked().checker.flags(t).intersects(checker::TypeFlags::INSTANTIABLE)
        {
            return self.checked().checker.is_definitely_present(t);
        }
        self.checked().checker.get_non_nullable_type(t) == t
    }

    /// The object of a read, as the read sees it. One held as possibly absent
    /// is refused unless the check stage types it as present, which is what
    /// `tsc` accepted; then the read asserts it, as `!` would, and node's
    /// `TypeError` is what an absent one answers.
    pub(super) fn read_through(
        &mut self,
        object: &'a oxc_ast::ast::Expression<'a>,
        obj: Ty,
        optional: bool,
        span: Span,
        advice: &str,
    ) -> Ty {
        if !obj.is_opt() || optional {
            return obj;
        }
        let node = object.node_id();
        let is_js = self.graph.unit(self.file).program.source_type.is_javascript();
        let present = !matches!(obj, Ty::Null | Ty::Undef)
            && (self.checked_present(node) || is_js);
        if !present {
            self.err(span, format!("`{}` may be null; use {advice}", self.a.show(&obj)));
            return obj;
        }
        self.a.implied_present.insert(node);
        obj.inner().clone()
    }

    /// Whether an array of objects goes where the check stage wants a
    /// `readonly` array of a layout each element has a view into, which
    /// `Analysis::array_views` records for the build.
    pub(super) fn readonly_array_view(&mut self, value: &'a oxc_ast::ast::Expression<'a>, got: &Ty, want: &Ty) -> bool {
        let (Ty::Array(from), Ty::Array(to)) = (got.inner(), want.inner()) else { return false };
        if from.is_opt() || to.is_opt() || !matches!(to.inner(), Ty::Shape(_)) || from == to {
            return false;
        }
        if !matches!(from.inner(), Ty::Class(_) | Ty::Shape(_) | Ty::Iface(_)) || !self.compatible(from, to) {
            return false;
        }
        let node = value.node_id();
        let unit = self.file;
        let c = self.checked();
        let Some(file) = c.file_of.get(unit as usize).copied().flatten() else { return false };
        let Some(t) = c.checker.get_contextual_type(file, node) else { return false };
        let t = c.checker.get_non_nullable_type(t);
        if !matches!(c.checker.view(t), checker::TypeView::Array { readonly: true, .. }) {
            return false;
        }
        self.a.array_views.insert(node);
        true
    }

    /// Whether the check stage proves the `switch` at `node` exhaustive.
    pub(super) fn checked_switch_exhaustive(&mut self, node: NodeId) -> bool {
        let unit = self.file;
        let c = self.checked();
        let Some(file) = c.file_of.get(unit as usize).copied().flatten() else { return false };
        c.checker.switch_is_exhaustive(file, node)
    }

    /// What the check stage says calling `callee` proves.
    pub(super) fn checked_predicate(&mut self, callee: &oxc_ast::ast::Expression<'a>) -> Option<super::Predicate> {
        let unit = self.file;
        let c = self.checked();
        let file = (*c.file_of.get(unit as usize)?)?;
        let p = c.checker.predicate_at(file, callee.node_id())?;
        let ty = match p.t {
            Some(t) => self.lower(oxc_span::GetSpan::span(callee), t).ok()?,
            None => Ty::Unknown,
        };
        Some(super::Predicate { param: p.parameter.unwrap_or(0), ty, asserts: p.asserts, bare: p.t.is_none(), on_this: p.on_this })
    }

    /// Whether the check stage says what the value at `node` settles with,
    /// awaited, is `any`: a promise of `any` or `any` itself.
    pub(super) fn checked_settles_any(&mut self, node: NodeId) -> bool {
        let Some(t) = self.checked_type(node) else { return false };
        let awaited = self.checked().checker.get_awaited_type(t);
        self.checked_is_any(awaited)
    }

    pub(super) fn checked_is_any(&mut self, t: checker::TypeId) -> bool {
        matches!(self.checked().checker.view(t), checker::TypeView::Any)
    }

    pub(super) fn checked_is_unknown(&mut self, t: checker::TypeId) -> bool {
        matches!(self.checked().checker.view(t), checker::TypeView::Unknown)
    }

    /// The type the check stage resolves a type reference written at `node`
    /// to, lowered: one a function body declares, or a platform one this
    /// compiler names nowhere else.
    pub(super) fn checked_type_reference(&mut self, node: NodeId, span: Span) -> Option<Ty> {
        let unit = self.file;
        let c = self.checked();
        let file = (*c.file_of.get(unit as usize)?)?;
        let t = c.checker.type_of_type_reference(file, node)?;
        // `any` is what an ill-formed reference resolves to, and never a
        // platform type's answer.
        if matches!(c.checker.view(t), checker::TypeView::Any) {
            return None;
        }
        self.lower(span, t).ok()
    }

    /// A type written in the program, as the check stage types it under the
    /// type arguments infer has bound in scope, lowered.
    ///
    /// The bindings are handed over by name, which is how infer's scopes hold
    /// them, and instantiated before the type is read, so a conditional over
    /// `T` is decided at what `T` is here rather than lowered deferred.
    pub(super) fn checked_type_node(&mut self, t: &'a oxc_ast::ast::TSType<'a>) -> Ty {
        use oxc_span::GetSpan;
        let span = t.span();
        let unit = self.file;
        let Some(file) = self.checked().file_of.get(unit as usize).copied().flatten() else {
            self.err(span, "this type is written where the check stage has no file");
            return Ty::Error;
        };
        let cur_depth = self.type_params.len();
        self.any_type_params.retain(|(d, _)| *d <= cur_depth);
        let mut bound: Vec<(String, Ty, bool)> = Vec::new();
        for (idx, scope) in self.type_params.iter().enumerate().rev() {
            let depth = idx + 1;
            for (name, ty) in scope {
                if !bound.iter().any(|(n, _, _)| n == name) {
                    let is_any = *ty == Ty::Unknown
                        && self.any_type_params.iter().any(|(d, n)| *d == depth && n == name);
                    bound.push((name.clone(), ty.clone(), is_any));
                }
            }
        }
        let names: Vec<(String, checker::TypeId)> = bound
            .iter()
            .filter_map(|(n, ty, is_any)| {
                if *is_any {
                    self.checked().checker.intrinsic_type("any").map(|r| (n.clone(), r))
                } else {
                    self.raise(ty).map(|r| (n.clone(), r))
                }
            })
            .collect();
        let ct = if let Some(erased_idx) = self.erased_sig_scope
            && self.instances_open.is_empty()
        {
            let mut concrete_bound: Vec<(String, Ty, bool)> = Vec::new();
            for (idx, scope) in self.type_params.iter().enumerate().rev() {
                if idx == erased_idx {
                    continue;
                }
                let depth = idx + 1;
                for (name, ty) in scope {
                    if !concrete_bound.iter().any(|(n, _, _)| n == name) {
                        let is_any = *ty == Ty::Unknown
                            && self.any_type_params.iter().any(|(d, n)| *d == depth && n == name);
                        concrete_bound.push((name.clone(), ty.clone(), is_any));
                    }
                }
            }
            let concrete_names: Vec<(String, checker::TypeId)> = concrete_bound
                .iter()
                .filter_map(|(n, ty, is_any)| {
                    if *is_any {
                        self.checked().checker.intrinsic_type("any").map(|r| (n.clone(), r))
                    } else {
                        self.raise(ty).map(|r| (n.clone(), r))
                    }
                })
                .collect();
            let raw = self.checked().checker.type_of_type_node_under(file, t, concrete_names);
            if self.checked().checker.flags(raw).intersects(checker::TypeFlags::CONDITIONAL) {
                raw
            } else {
                self.checked().checker.type_of_type_node_under(file, t, names)
            }
        } else {
            self.checked().checker.type_of_type_node_under(file, t, names)
        };
        match self.lower(span, ct) {
            Ok(ty) => ty,
            Err(why) => {
                self.err(span, why);
                Ty::Error
            }
        }
    }

    /// Which overload of its callee the check stage resolves the call at
    /// `call` to, by position.
    pub(super) fn checked_overload(&mut self, call: NodeId) -> Option<usize> {
        let unit = self.file;
        let file = self.checked().file_of.get(unit as usize).copied().flatten()?;
        self.checked().checker.chosen_overload(file, call)
    }

    /// A type the platform declares under a global name, `ResponseInit`, as
    /// the check stage reads it and lowered: what a position that takes one
    /// hints its argument with.
    pub(super) fn platform_type(&mut self, name: &str, span: Span) -> Option<Ty> {
        let t = self.checked().checker.global_type_of(name, Vec::new())?;
        let prev = std::mem::replace(&mut self.platform_lower_depth, 1);
        let res = self.lower(span, t).ok();
        self.platform_lower_depth = prev;
        res
    }

    /// The type the check stage gives the value a `typeof` names, lowered.
    pub(super) fn checked_query(&mut self, name: NodeId, span: Span) -> Option<Ty> {
        let t = self.checked_type(name)?;
        if self.checked_is_any(t) {
            return None;
        }
        self.lower(span, t).ok()
    }

    /// Whether the check stage types the value at `node` as an `Error`.
    /// Whether the check stage types the value at `node` `any` or `unknown`.
    pub(super) fn checked_is_untyped(&mut self, node: NodeId) -> bool {
        let Some(t) = self.checked_type(node) else { return false };
        matches!(self.checked().checker.view(t), checker::TypeView::Any | checker::TypeView::Unknown)
    }

    /// The declaration the one at `node` of `file` merged into, as the check
    /// stage merged them, when that is a declaration of another file.
    pub(super) fn checked_merge_target(&mut self, file: FileId, node: NodeId) -> Option<(FileId, NodeId)> {
        let checked = self.checked();
        let from = checked.file_of.get(file as usize).copied().flatten()?;
        let (target, at) = checked.checker.merged_declarations(from, node).into_iter().next()?;
        let unit = checked.unit_of.get(target as usize).copied().flatten()?;
        (unit != file).then_some((unit, at))
    }

    pub(super) fn checked_is_error(&mut self, node: NodeId) -> bool {
        let Some(t) = self.checked_type(node) else { return false };
        self.checked_type_is_error(t)
    }

    /// The properties of the object at `node` as the check stage types them,
    /// each widened as a declaration widens it and lowered, where it lowers.
    pub(super) fn checked_properties(&mut self, node: NodeId, span: Span) -> Vec<(String, Ty)> {
        let Some(t) = self.checked_type(node) else { return Vec::new() };
        let view = self.checked().checker.object_view(t);
        let mut out = Vec::new();
        for p in view.properties {
            let widened = self.checked().checker.get_widened_literal_type(p.t);
            match self.lower(span, widened) {
                Ok(ty) => {
                    let ty = match ty {
                        Ty::Fn(sig) if p.method => {
                            Ty::Fn(Arc::new(super::decl::method_receiver(Arc::unwrap_or_clone(sig))))
                        }
                        ty => ty,
                    };
                    out.push((self.symbol_key(&p.name), ty));
                }
                Err(_) => {
                    let calls = self.checked().checker.object_view(widened).calls;
                    if p.method || !calls.is_empty() {
                        let sig = if let Some(s) = calls.first() {
                            let mut params = Vec::with_capacity(s.params.len());
                            for (i, &pt) in s.params.iter().enumerate() {
                                let fallback = if s.rest && i + 1 == s.params.len() {
                                    Ty::Array(Arc::new(Ty::Any))
                                } else {
                                    Ty::Any
                                };
                                params.push(self.lower(span, pt).unwrap_or(fallback));
                            }
                            let mut f = FnTy::new(params, Ty::Any);
                            f.min_args = s.min_args;
                            f.rest = s.rest;
                            super::decl::method_receiver(f.spread_tuple_rest())
                        } else {
                            super::decl::method_receiver(FnTy::new(Vec::new(), Ty::Any))
                        };
                        out.push((self.symbol_key(&p.name), Ty::Fn(Arc::new(sig))));
                    }
                }
            }
        }
        out
    }

    /// A property name as this side spells it. The check stage keys a
    /// well-known symbol's property under the name its unique symbol has,
    /// `__@dispose@<id>`; here it is `@@dispose`, which is what an object
    /// literal's `[Symbol.dispose]` and a class's are declared under.
    /// Likewise, a unique symbol initialised via `Symbol.for("k")` is spelled
    /// `@@sym:k`, matching `super::decl::symbol_for_key`.
    fn symbol_key(&mut self, name: &str) -> String {
        if let Some(known) = self.checked().checker.known_symbol_of_property(name) {
            let mapped = format!("@@{known}");
            self.checked()
                .symbol_key_rev
                .entry(mapped.clone())
                .or_insert_with(|| name.to_string());
            return mapped;
        }
        if let Some(rest) = name.strip_prefix("__@")
            && let Some((sym_name, id_str)) = rest.rsplit_once('@')
            && let Ok(sym_idx) = id_str.parse::<usize>()
        {
            let decl = self
                .checked()
                .checker
                .symbols
                .symbols
                .get(sym_idx)
                .filter(|s| s.name == sym_name)
                .and_then(|s| s.value_declaration.or_else(|| s.declarations.first().copied()));
            if let Some(d) = decl {
                let init = match self.checked().checker.sem(d.file).nodes().kind(d.node) {
                    oxc_ast::AstKind::VariableDeclarator(v) => v.init.as_ref(),
                    oxc_ast::AstKind::PropertyDefinition(p) => p.value.as_ref(),
                    _ => None,
                };
                if let Some(mut expr) = init {
                    loop {
                        match expr.without_parentheses() {
                            oxc_ast::ast::Expression::TSAsExpression(a) => expr = &a.expression,
                            oxc_ast::ast::Expression::TSSatisfiesExpression(s) => expr = &s.expression,
                            oxc_ast::ast::Expression::TSTypeAssertion(t) => expr = &t.expression,
                            other => {
                                expr = other;
                                break;
                            }
                        }
                    }
                    if let oxc_ast::ast::Expression::CallExpression(c) = expr
                        && let Some(key) = super::decl::symbol_for_key(c)
                    {
                        self.checked()
                            .symbol_key_rev
                            .entry(key.clone())
                            .or_insert_with(|| name.to_string());
                        return key;
                    }
                }
            }
        }
        name.to_string()
    }

    /// Map an infer field name (`"@@iterator"`, `"@@sym:..."`) back to the
    /// check stage's internal property name (`"__@iterator@<id>"`, etc.).
    fn raise_property_name(&mut self, name: &str) -> String {
        if !name.starts_with("@@") {
            return name.to_string();
        }
        if let Some(mapped) = self.checked().symbol_key_rev.get(name).cloned() {
            return mapped;
        }
        if self.checked().known_symbols.is_none() {
            let mut map = rustc_hash::FxHashMap::default();
            let sym_ctor = self
                .checked()
                .checker
                .global_type_of("SymbolConstructor", Vec::new());
            if let Some(ctor) = sym_ctor {
                let view = self.checked().checker.object_view(ctor);
                for p in view.properties {
                    if let checker::TypeView::UniqueSymbol(sym_name, _) =
                        self.checked().checker.view(p.t)
                    {
                        map.insert(format!("@@{}", p.name), sym_name);
                    }
                }
            }
            self.checked().known_symbols = Some(map);
        }
        if let Some(mapped) = self
            .checked()
            .known_symbols
            .as_ref()
            .and_then(|m| m.get(name))
            .cloned()
        {
            return mapped;
        }
        name.to_string()
    }

    /// The source interface declaration `(file, node, type_args)` behind a
    /// shape index, when it came from a plain or generic `interface`.
    fn shape_declaration(&self, idx: u32) -> Option<(FileId, NodeId, Vec<Ty>)> {
        if let Some(decl) = self.shape_declarations.get(&idx) {
            return Some(decl.clone());
        }
        self.interface_declarations
            .get(&idx)
            .map(|(file, _, d)| (*file, d.node_id(), Vec::new()))
    }

    /// The check stage's type of the value at `node`, lowered.
    pub(super) fn checked_lowered(&mut self, node: NodeId, span: Span) -> Option<Ty> {
        let t = self.checked_type(node)?;
        let widened = self.checked().checker.get_widened_literal_type(t);
        self.lower(span, widened).ok()
    }

    /// The literal type the check stage gives the value at `node`, where it
    /// gives one: a `const` initialised with `1` is `1` there, which a
    /// position wanting that literal takes and infer's widened `number` does
    /// not.
    pub(super) fn checked_literal(&mut self, node: NodeId, span: Span) -> Option<Ty> {
        use checker::TypeView as V;
        let t = self.checked_type(node)?;
        match self.checked().checker.view(t) {
            V::StringLiteral(_) | V::NumberLiteral(_) | V::BooleanLiteral(_) | V::Union(_) => {}
            _ => return None,
        }
        let lowered = self.lower(span, t).ok()?;
        matches!(lowered.inner(), Ty::StrLit(_) | Ty::StrSet(_) | Ty::NumSet(_) | Ty::BoolLit(_)).then_some(lowered)
    }

    /// What a `let x;` holds: every value assigned to it, each at the base
    /// type of its literal as `tsc` widens an assignment to such a binding,
    /// beside the `undefined` it starts as. `tsc` reads
    /// the binding's type off the flow at each reference, which narrows this
    /// one the same way; storage needs the one type all of them fit.
    pub(super) fn checked_assigned(&mut self, id: &oxc_ast::ast::BindingIdentifier<'a>) -> Option<Ty> {
        use oxc_ast::AstKind;
        use oxc_span::GetSpan;
        let local = id.symbol_id.get()?;
        let sem = self.sem();
        let nodes = sem.nodes();
        let mut values: Vec<NodeId> = Vec::new();
        let mut counted = false;
        for &r in sem.scoping().get_resolved_reference_ids(local) {
            let reference = sem.scoping().get_reference(r);
            if !reference.is_write() {
                continue;
            }
            let at = nodes.kind(reference.node_id()).span();
            let written = nodes.ancestor_kinds(reference.node_id()).find_map(|k| match k {
                AstKind::AssignmentExpression(a) if a.left.span() == at => Some(Some(a)),
                AstKind::UpdateExpression(_) => Some(None),
                _ => None,
            })?;
            // A compound assignment stores what the whole expression answers,
            // `s += "b"` a string and `n ??= 0` the union of the two sides.
            match written {
                Some(a) if a.operator == oxc_syntax::operator::AssignmentOperator::Assign => values.push(a.right.node_id()),
                Some(a) => values.push(a.node_id()),
                None => counted = true,
            }
        }
        if values.is_empty() {
            return None;
        }
        let types = values.iter().map(|n| self.checked_type(*n)).collect::<Option<Vec<_>>>()?;
        let checker = &mut self.checked().checker;
        let based: Vec<_> = types.into_iter().map(|t| checker.base_type_of_literal(t)).collect();
        let union = checker.get_union_type(&based);
        let held = self.lower(id.span, union).ok()?;
        if counted && !held.is_num() {
            return None;
        }
        let held = if self.graph.unit(self.file).program.source_type.is_javascript() {
            if matches!(held.inner(), Ty::Array(e) if **e == Ty::Never) {
                match held.nullish() {
                    Some(n) => Ty::Array(Arc::new(Ty::Any)).opt_with(n),
                    None => Ty::Array(Arc::new(Ty::Any)),
                }
            } else if let Ty::Sum(u) = held.inner()
                && self.a.sums[*u as usize].members.iter().any(|m| matches!(m, Ty::Array(e) if **e == Ty::Never))
            {
                let mut parts = super::UnionParts::default();
                for m in self.a.sums[*u as usize].members.clone() {
                    if matches!(&m, Ty::Array(e) if **e == Ty::Never) {
                        self.collect_member(Ty::Array(Arc::new(Ty::Any)), &mut parts);
                    } else {
                        self.collect_member(m, &mut parts);
                    }
                }
                let joined = self.assemble_union(id.span, parts);
                match held.nullish() {
                    Some(n) => joined.opt_with(n),
                    None => joined,
                }
            } else {
                held
            }
        } else {
            held
        };
        Some(held.opt())
    }

    /// The check stage's type of the optional chain a node is the end of.
    pub(super) fn checked_chain_type(&mut self, node: NodeId) -> Option<checker::TypeId> {
        let unit = self.graph.unit(self.file);
        let parent = unit.semantic.nodes().parent_id(unit.local_node_id(node)?);
        let oxc_ast::AstKind::ChainExpression(chain) = unit.semantic.nodes().kind(parent) else { return None };
        self.checked_type(chain.node_id())
    }

    /// The representation a checked type is held in, or why it has none.
    pub(super) fn lower(&mut self, span: Span, t: checker::TypeId) -> Result<Ty, String> {
        if let Some(stood) = self.checked().standing_for.get(&t) {
            return Ok(stood.clone());
        }
        let can_cache = self.platform_lower_depth == 0
            && self.expanding.is_empty()
            && self.instances_open.is_empty()
            && self.active_generic_shapes.is_empty()
            && self.defining.is_empty()
            && self.fresh_instances.is_none()
            && self.reading_callables == 0
            && !self.reading_unused_alias;
        let cache_key = (t, self.erased_depth > 0);
        if can_cache
            && (self.type_params.is_empty()
                || !self.checked().checker.could_contain_type_variables(t))
            && let Some(cached) = self.lowered_types.get(&cache_key)
        {
            return Ok(cached.clone());
        }
        let hits_before = self.lower_cycle_hits;
        let fallbacks_before = self.lower_fallback_hits;
        let tp_before = self.lower_tp_hits;
        let errs_before = self.errors.len() as u64 + self.quiet_errors;
        let outer_unfilled = std::mem::take(&mut self.base_unfilled);
        let outer_unnamed = std::mem::take(&mut self.key_unnamed);
        let res = self.lower_uncached(span, t);
        let provisional = self.base_unfilled || self.key_unnamed;
        self.base_unfilled = outer_unfilled || self.base_unfilled;
        self.key_unnamed = outer_unnamed || self.key_unnamed;
        if can_cache
            && self.type_params.is_empty()
            && let Ok(ref ty) = res
            && !matches!(ty, Ty::Error)
            && self.lower_cycle_hits == hits_before
            && self.lower_fallback_hits == fallbacks_before
            && self.lower_tp_hits == tp_before
            && (self.errors.len() as u64 + self.quiet_errors) == errs_before
            && !provisional
        {
            self.lowered_types.insert(cache_key, ty.clone());
        }
        res
    }

    fn lower_uncached(&mut self, span: Span, t: checker::TypeId) -> Result<Ty, String> {
        // A synthetic stand-in object created by `raise_one` round-trips back
        // to the exact infer type it stood for without walking cyclic fields.
        if let Some(stood) = self.checked().standing_for.get(&t).cloned()
            && self.checked().standing.get(&stood) == Some(&t)
        {
            return Ok(stood);
        }
        // An alias of the program's that holds itself through a container is
        // the sum infer gives every mention of it, `JSONArray` reached through
        // a conditional type and `JSONArray` written being one type. Lowered
        // structurally it was a second representation, or a refusal for
        // holding itself.
        if let Some((name, file)) = self.checked().checker.plain_alias(t)
            && let Some(unit) = self.checked().unit_of.get(file as usize).copied().flatten()
        {
            let key = (unit, name.clone());
            let alias_ty = if let Some(&i) = self.alias_unions.get(&key)
                && (!self.a.unions[i as usize].members.is_empty()
                    || self.deferred_unions.iter().any(|u| u.at == i))
            {
                Some(Ty::Union(i))
            } else if let Some(&i) = self.plain_alias_sums.get(&key)
                && !self.a.sums[i as usize].members.is_empty()
            {
                Some(Ty::Sum(i))
            } else {
                None
            };
            if let Some(ty) = alias_ty {
                return Ok(self.preserve_alias_nullish(t, ty));
            }
            if let Some((from, body)) = self.aliases[unit as usize].get(&name).copied()
                && from == unit
                && let Some(ty) = self.recursive_alias(from, &name, body, span)
            {
                return Ok(ty);
            }
            if self.checked().checker.is_json_cell_type(t) {
                let cell = self.cell_sum();
                self.plain_alias_sums.insert(key, cell);
                let mut has_undef = false;
                if let checker::TypeView::Union(ms) = self.checked().checker.view(t) {
                    for m in ms {
                        if matches!(self.checked().checker.view(m), checker::TypeView::Undefined) {
                            has_undef = true;
                            break;
                        }
                    }
                }
                let ty = Ty::Sum(cell);
                return Ok(if has_undef { ty.opt_with(crate::ty::Nullish::UNDEF) } else { ty });
            }
        }
        if self.checked().checker.is_json_cell_type(t) {
            let cell = self.cell_sum();
            let mut has_undef = false;
            if let checker::TypeView::Union(ms) = self.checked().checker.view(t) {
                for m in ms {
                    if matches!(self.checked().checker.view(m), checker::TypeView::Undefined) {
                        has_undef = true;
                        break;
                    }
                }
            }
            let ty = Ty::Sum(cell);
            return Ok(if has_undef { ty.opt_with(crate::ty::Nullish::UNDEF) } else { ty });
        }
        // An instance of one of the program's generic aliases is what the
        // alias written with those arguments is, so an `any` argument reads
        // as `bind_type_args` reads one, its parameter's constraint. Lowered
        // structurally, `Handler`'s `R = any` answered `any` here and its
        // constraint where it was written, two function types for one.
        if let Some((name, file, args)) = self.checked().checker.generic_alias(t)
            && let Some(unit) = self.checked().unit_of.get(file as usize).copied().flatten()
            && self.generic_aliases[unit as usize].contains_key(&name)
        {
            if self.checked().lowering.contains(&t) {
                self.lower_cycle_hits += 1;
            } else {
                self.checked().lowering.push(t);
                let lowered = self.lower_all(span, &args);
                let r = lowered.map(|lowered| {
                    let quiet = std::mem::replace(&mut self.quiet, true);
                    if !self.type_params.is_empty() {
                        self.lower_tp_hits += 1;
                    }
                    let r = self.instantiate(&name, span, super::decl::TypeArgs::Lowered(&lowered), unit);
                    self.quiet = quiet;
                    r
                });
                self.checked().lowering.pop();
                if let Ok(r) = r
                    && r != Ty::Error
                {
                    return Ok(r);
                }
            }
        }
        if self.checked().lowering.contains(&t) {
            self.lower_cycle_hits += 1;
            let shown = self.checked().checker.type_to_string(t);
            return Err(format!("`{shown}` holds itself, and a layout cannot"));
        }
        // Inside an instance infer has bound type parameters by name, and a
        // type mentioning them is what it comes to under those bindings:
        // `Exclude<R, never>` with `R` bound is resolved by the check stage
        // before it is read, as `T` alone always was.
        // What no instance binds is read at its constraint, as a written
        // generic signature's parameters are (`own_type_params`).
        if self.checked().checker.could_contain_type_variables(t) {
            self.lower_tp_hits += 1;
            if let checker::TypeView::TypeParameter(n) = self.checked().checker.view(t)
                && let Some(bound) = self.type_params.iter().rev().find_map(|s| s.get(&n)).cloned()
            {
                return Ok(bound);
            }
            if self.erased_sig_scope.is_some()
                && self.instances_open.is_empty()
                && self.checked().checker.flags(t).intersects(checker::TypeFlags::CONDITIONAL)
            {
                return self.lower_erased_conditional(span, t);
            }
            if self.erased_depth > 0 && self.in_mapped_constraint == 0 {
                if let Some(target) = self.checked().checker.index_target(t)
                    && let checker::TypeView::TypeParameter(n) = self.checked().checker.view(target)
                    && let Some(bound) = self.type_params.iter().rev().find_map(|s| s.get(&n))
                {
                    let is_erased_obj = matches!(bound, Ty::Unknown)
                        || matches!(
                            bound,
                            Ty::Sum(i)
                                if self.a.sums[*i as usize].members == crate::ty::object_members()
                                    || self.a.sums[*i as usize].members == crate::ty::non_nullish_members()
                        );
                    if is_erased_obj {
                        return Ok(self.property_key_ty(span));
                    }
                }
                let flags = self.checked().checker.flags(t);
                let obj_flags = self.checked().checker.object_flags(t);
                let has_alias = self.checked().checker.plain_alias(t).is_some()
                    || self.checked().checker.generic_alias(t).is_some();
                let recurse_structural = !has_alias
                    && (flags.intersects(checker::TypeFlags::UNION)
                        || (flags.intersects(checker::TypeFlags::OBJECT)
                            && obj_flags.intersects(checker::ObjectFlags::ANONYMOUS)
                            && !obj_flags.intersects(checker::ObjectFlags::MAPPED))
                        || self.checked().checker.is_tuple_type(t)
                        || self.checked().checker.array_element_type(t).is_some());
                if recurse_structural {
                    self.checked().lowering.push(t);
                    let r = self.lower_view(span, t);
                    self.checked().lowering.pop();
                    return r;
                }
            }
            let bound = self.bound_names();
            let at = self.checked().checker.instantiate_by_names(t, &bound);
            let at = self.checked().checker.instantiate_at_constraints(at);
            if self.erased_depth > 0
                && self.in_mapped_constraint == 0
                && self.checked().checker.flags(t).intersects(checker::TypeFlags::INDEX)
                && self.checked().checker.flags(at).intersects(checker::TypeFlags::NEVER)
            {
                return Ok(self.property_key_ty(span));
            }
            if at != t {
                return self.lower(span, at);
            }
        }
        let before_cycles = self.lower_cycle_hits;
        self.checked().lowering.push(t);
        let r = self.lower_view(span, t);
        self.checked().lowering.pop();
        if self.lower_cycle_hits > before_cycles
            && let Some((name, file)) = self.checked().checker.plain_alias(t)
            && let Some(unit) = self.checked().unit_of.get(file as usize).copied().flatten()
            && let Some((from, body)) = self.aliases[unit as usize].get(&name).copied()
            && from == unit
            && {
                if !self.type_params.is_empty() {
                    self.lower_tp_hits += 1;
                }
                true
            }
            && let Some(resolved) = self.resolve_recursive_plain_alias(from, &name, body, span)
        {
            return Ok(self.preserve_alias_nullish(t, resolved));
        }
        r
    }

    fn preserve_alias_nullish(&mut self, t: checker::TypeId, ty: Ty) -> Ty {
        let mut nullish = crate::ty::Nullish::default();
        if let checker::TypeView::Union(ms) = self.checked().checker.view(t) {
            for m in ms {
                match self.checked().checker.view(m) {
                    checker::TypeView::Null => nullish.null = true,
                    checker::TypeView::Undefined => nullish.undef = true,
                    _ => {}
                }
            }
        }
        if let Ty::Sum(i) = ty {
            let members = &self.a.sums[i as usize].members;
            if members.contains(&Ty::Null) {
                nullish.null = false;
            }
            if members.contains(&Ty::Undef) {
                nullish.undef = false;
            }
        }
        if nullish.null || nullish.undef { ty.opt_with(nullish) } else { ty }
    }

    /// Lower a deferred conditional type under an uninstantiated generic
    /// signature (`erased_depth > 0`) without collapsing it against erased
    /// bounds: distributive conditionals narrow through their check
    /// constraint, and non-distributive ones expand to the union of both
    /// branches (`default_constraint_of_conditional_type`), falling back to
    /// `Ty::Unknown` if unrepresentable.
    fn lower_erased_conditional(&mut self, span: Span, t: checker::TypeId) -> Result<Ty, String> {
        if self.checked().lowering.contains(&t) {
            self.lower_cycle_hits += 1;
            return Ok(Ty::Unknown);
        }
        self.checked().lowering.push(t);
        let mark = self.error_mark();
        let quiet = std::mem::replace(&mut self.quiet, true);
        let res = if let Some(c) = self.checked().checker.base_constraint_of_type(t)
            && c != t
        {
            self.lower(span, c)
        } else {
            self.lower_view(span, t)
        };
        let failed = self.error_mark() != mark;
        if failed {
            self.rollback_errors(mark);
        }
        self.quiet = quiet;
        self.checked().lowering.pop();
        match res {
            Ok(ty) if !failed && ty != Ty::Error => Ok(ty),
            _ => Ok(Ty::Unknown),
        }
    }

    /// The type parameters infer has bound where it is typing, raised into
    /// the check stage, the innermost binding of each name; one with no
    /// type the check stage can be handed is left unbound.
    fn bound_names(&mut self) -> Vec<(String, checker::TypeId)> {
        if !self.type_params.is_empty() {
            self.lower_tp_hits += 1;
        }
        let mut names: Vec<(String, Ty)> = Vec::new();
        for scope in self.type_params.iter().rev() {
            for (n, t) in scope {
                if !names.iter().any(|(m, _)| m == n) {
                    names.push((n.clone(), t.clone()));
                }
            }
        }
        let mut out = Vec::with_capacity(names.len());
        for (n, t) in names {
            if let Some(r) = self.raise(&t) {
                out.push((n, r));
            }
        }
        out
    }

    fn lower_view(&mut self, span: Span, t: checker::TypeId) -> Result<Ty, String> {
        use checker::TypeView as V;
        let view = self.checked().checker.view(t);
        Ok(match view {
            V::Any => Ty::Any,
            V::Unknown => Ty::Unknown,
            V::Never => Ty::Never,
            V::Void => Ty::Void,
            V::Undefined => Ty::Undef,
            V::Null => Ty::Null,
            V::String => Ty::Str,
            V::Number => Ty::Num,
            V::BigInt => Ty::BigInt,
            V::Boolean => Ty::Bool,
            V::EsSymbol => Ty::Symbol,
            V::StringLiteral(s) => Ty::StrLit(s),
            V::NumberLiteral(n) if n.fract() == 0.0 && n.abs() < 9.0e15 => Ty::NumSet(vec![n as i64]),
            V::NumberLiteral(_) => Ty::Num,
            V::BooleanLiteral(b) => Ty::BoolLit(b),
            V::Union(members) => {
                let lowered = self.lower_all(span, &members)?;
                // `void | undefined` is `void`, `undefined` being one of the
                // values a `void` may be: what `tsc` infers a callback
                // `() => p?.post()` answers, where `undefined` alone is a type
                // a `void` call does not go into.
                if lowered.iter().all(|t| matches!(t, Ty::Void | Ty::Undef)) && lowered.contains(&Ty::Void) {
                    return Ok(Ty::Void);
                }
                // `never[]` holds nothing, so beside another array it adds
                // nothing: it is what an empty literal infers to where tsc
                // leaves it unwidened, `p.catch(() => [])` and `xs ?? []`.
                let empty = |t: &Ty| matches!(t, Ty::Array(e) if **e == Ty::Never);
                let other_array = lowered.iter().any(|t| matches!(t.peel_opt(), Ty::Array(_)) && !empty(t));
                let mut u = UnionParts::default();
                for t in lowered {
                    if other_array && empty(&t) {
                        continue;
                    }
                    // A `void` beside values is the `undefined` a function
                    // answering nothing leaves: `p.then(f, () => {})`.
                    let t = if t == Ty::Void { Ty::Undef } else { t };
                    self.collect_member(t, &mut u);
                }
                self.assemble_union(span, u)
            }
            V::Array { element, .. } => Ty::Array(Arc::new(self.lower(span, element)?)),
            // Read as a written tuple is: `close_tuple` and `spread_into_tuple`
            // are the one rule for a rest, a spread and the array a rest
            // last leaves.
            V::Tuple { elements, .. } => {
                let mut builder = super::decl::TupleBuilder::default();
                for e in elements {
                    let lowered = self.lower(span, e.t)?;
                    if e.rest || e.variadic {
                        let spread = if e.rest { Ty::Array(Arc::new(lowered)) } else { lowered };
                        self.spread_into_tuple(&mut builder, &spread)?;
                    } else {
                        builder.push(if e.optional { lowered.opt() } else { lowered }, e.optional);
                    }
                }
                self.close_tuple(builder).map_err(|(message, _)| message)?
            }
            V::Reference { name, from_lib: true, args, .. } => {
                let mut lowered = Vec::with_capacity(args.len());
                for a in args {
                    lowered.push(self.lower(span, a)?);
                }
                match self.builtin_named(span, &name, &mut super::decl::TypeArgs::Lowered(&lowered)) {
                    Some(t) => t,
                    // `Intl.*` interfaces live inside `declare namespace Intl` in the
                    // TypeScript lib files, so `TypeView::Reference` carries the bare
                    // interface name with `from_lib: true`.
                    None if lowered.is_empty() && let Some(t) = lower_intl_builtin(&name) => t,
                    // The platform's classes this compiler synthesises,
                    // `AggregateError` among them, are classes here.
                    None if lowered.is_empty() && self.a.classes.contains_key(name.as_str()) => Ty::Class(name.as_str().into()),
                    // A declaration the platform writes that this compiler
                    // holds no type of its own for is the layout of its
                    // members.
                    None => self.lower_object(span, t)?,
                }
            }
            // A program's own class is the one infer laid out for its
            // declaration, instantiated with the lowered arguments where it is
            // generic, by the path a reference written there takes.
            V::Class { name, declaration, args } => {
                let Some(unit) = self.checked().unit_of.get(declaration.file as usize).copied().flatten() else {
                    // A class a declaration file writes, `Dirent` in node's,
                    // is the builtin this compiler holds for that name, with
                    // its type arguments where the builtin takes them.
                    let lowered = self.lower_all(span, &args)?;
                    let quiet = std::mem::replace(&mut self.quiet, true);
                    let builtin = self
                        .builtin_named(span, &name, &mut super::decl::TypeArgs::Lowered(&lowered))
                        .or_else(|| self.builtin_named(span, &name, &mut super::decl::TypeArgs::Lowered(&[])))
                        .or_else(|| lowered.is_empty().then(|| lower_intl_builtin(&name)).flatten());
                    self.quiet = quiet;
                    return builtin.ok_or_else(|| format!("`{name}` is a class this compiler has not laid out"));
                };
                if args.is_empty() {
                    match self.class_key_in(&name, unit).cloned() {
                        Some(k) => Ty::Class(k),
                        None => return Err(format!("`{name}` is a class this compiler has not laid out")),
                    }
                } else {
                    let lowered = self.lower_all(span, &args)?;
                    let quiet = std::mem::replace(&mut self.quiet, true);
                    let r = self.class_ref(span, &name, super::decl::TypeArgs::Lowered(&lowered), unit);
                    self.quiet = quiet;
                    r.ok_or_else(|| format!("`{name}` has no instance for these arguments"))?
                }
            }
            // A program's own interface is the type infer gave its
            // declaration, read by its name where it is declared, as a
            // reference written there would be.
            V::Reference { name, declaration: Some(d), from_lib: false, args }
                if let Some(unit) = self.checked().unit_of.get(d.file as usize).copied().flatten() =>
            {
                let quiet = std::mem::replace(&mut self.quiet, true);
                let erased = self.self_erased_generic_class(
                    span,
                    unit,
                    &name,
                    super::decl::TypeArgs::Written(&[]),
                );
                self.quiet = quiet;
                let r = if let Some(c) = erased {
                    c
                } else {
                    let lowered = self.lower_all(span, &args)?;
                    let quiet = std::mem::replace(&mut self.quiet, true);
                    if !self.type_params.is_empty() {
                        self.lower_tp_hits += 1;
                    }
                    let r = if lowered.is_empty() {
                        self.type_ref_with_params(span, None, &name, unit, false)
                    } else {
                        self.instantiate(&name, span, super::decl::TypeArgs::Lowered(&lowered), unit)
                    };
                    self.quiet = quiet;
                    r
                };
                match r {
                    Ty::Error => {
                        self.lower_fallback_hits += 1;
                        self.lower_object(span, t)?
                    }
                    r => r,
                }
            }
            V::Namespace(file) => match self.checked().unit_of.get(file as usize).copied().flatten() {
                Some(unit) => Ty::Module(crate::loader::Dep::File(unit)),
                None => return Err("a declaration file's namespace is not a value here".to_string()),
            },
            // A class as a value is what infer gives one named as a value.
            V::ClassStatic { name, declaration } => {
                let key = self.checked().unit_of.get(declaration.file as usize).copied().flatten().and_then(|u| self.class_key_in(&name, u).cloned());
                match key {
                    Some(k) => Ty::Fn(Arc::new(self.class_value_type(&k))),
                    None => return Err(format!("`typeof {name}` names a class this compiler has not laid out")),
                }
            }
            // An interface node's declarations write, `Buffer` among them,
            // is the builtin this compiler holds for the name where it holds
            // one, as a class written there is.
            // What a system error carries is laid out on `Error` itself, as
            // `NodeJS.ErrnoException` written in an annotation is
            // (`nodejs_type`); a callback node's declarations type with it
            // hands the same `Error` a written one does.
            V::Reference { name, declaration: Some(d), from_lib: false, .. }
                if name == "ErrnoException"
                    && self.a.builtin_error
                    && self.checked().unit_of.get(d.file as usize).copied().flatten().is_none() =>
            {
                Ty::Class("Error".into())
            }
            V::Reference { name, declaration: Some(d), from_lib: false, args }
                if self.checked().unit_of.get(d.file as usize).copied().flatten().is_none() =>
            {
                let lowered = self.lower_all(span, &args)?;
                let quiet = std::mem::replace(&mut self.quiet, true);
                let builtin = self
                    .builtin_named(span, &name, &mut super::decl::TypeArgs::Lowered(&lowered))
                    .or_else(|| self.builtin_named(span, &name, &mut super::decl::TypeArgs::Lowered(&[])))
                    .or_else(|| lowered.is_empty().then(|| lower_intl_builtin(&name)).flatten());
                self.quiet = quiet;
                match builtin {
                    Some(t) => t,
                    None => self.lower_object(span, t)?,
                }
            }
            V::Reference { .. } | V::Object(_) => self.lower_object(span, t)?,
            V::Enum(_) => return Err("an enum is not lowered yet".into()),
            V::Intersection(parts) => match self.split_in_witness(t) {
                (rest, names) if !names.is_empty() => self.lower(span, rest)?,
                // The parts lowered, and joined by the rule a written `&`
                // is: `intersect` decides what the value is held as.
                _ => {
                    let lowered = self.lower_all(span, &parts)?;
                    let spans = vec![span; lowered.len()];
                    let quiet = std::mem::replace(&mut self.quiet, true);
                    let before = self.quiet_errors;
                    let r = self.intersect(lowered, &spans, span);
                    let failed = self.quiet_errors != before;
                    self.quiet = quiet;
                    if failed || r == Ty::Error {
                        return Err("an intersection with no layout".into());
                    }
                    r
                }
            },
            // A pattern over strings is a string, as a written template
            // literal type with such a hole is.
            V::StringPattern => Ty::Str,
            // A unique symbol is the one its declaration made, which infer
            // keyed when it typed that declaration.
            V::UniqueSymbol(name, declaration) => match declaration.and_then(|d| self.declared_unique_symbol(d)) {
                Some(t) => t,
                None => return Err(format!("`{name}` is a unique symbol no declaration of this program made")),
            },
            V::BigIntLiteral(_) => Ty::BigInt,
            V::NonPrimitive => Ty::Sum(self.intern_sum(crate::ty::object_members())),
            // A type parameter is what the instantiation being typed bound
            // it to.
            // Bound by name where an instance binds it and otherwise read at
            // its constraint above; one the check stage could not hand over
            // is the instance's own binding.
            V::TypeParameter(n) => {
                self.lower_tp_hits += 1;
                match self.type_params.iter().rev().find_map(|s| s.get(&n)) {
                    Some(t) => t.clone(),
                    None if self.erased_depth > 0 => Ty::Unknown,
                    None => return Err(format!("`{n}` is a type parameter with no binding")),
                }
            }
            V::Other(shown) => return Err(format!("`{shown}` has no representation here")),
        })
    }

    /// An object type: a function where it has only call or construct
    /// signatures, a record where it has only an index signature, and a
    /// layout of its properties otherwise.
    /// An object type, read as a type literal written with its members is:
    /// call or construct signatures make a function, its widest where there
    /// are several, carrying any properties beside it; an index signature
    /// alone is a record; anything else is a layout of its properties.
    fn lower_object(&mut self, span: Span, t: checker::TypeId) -> Result<Ty, String> {
        // Bound recursion when lowering large ambient `lib.dom.d.ts` interfaces
        // (`SVGElement -> Document -> Window -> ...`) so we lower the requested
        // interface and its immediate collection/element types in O(1) without
        // walking the entire 500-interface DOM graph.
        if self.platform_lower_depth >= 3 {
            return Ok(Ty::Any);
        }
        let o = self.checked().checker.object_view(t);
        let (sigs, construct) = if o.constructs.is_empty() { (o.calls.clone(), false) } else { (o.constructs.clone(), true) };
        if !sigs.is_empty() {
            let mut fns = Vec::with_capacity(sigs.len());
            if self.platform_lower_depth > 0 && sigs.len() > 1 {
                for s in &sigs {
                    if let Ok(f) = self.lower_signature(span, s) {
                        fns.push(f);
                    }
                }
                if fns.is_empty() {
                    return Ok(Ty::Fn(Arc::new(crate::ty::FnTy::any_fn())));
                }
            } else {
                for s in &sigs {
                    fns.push(self.lower_signature(span, s)?);
                }
            }
            let mut f = match fns.len() {
                1 => fns.remove(0),
                _ => match self.widest_signature(fns.clone()) {
                    Some(w) => w,
                    None if self.platform_lower_depth > 0 => fns.pop().expect("non-empty"),
                    None => return Err("overloads with no widest signature".into()),
                },
            };
            f.construct = construct;
            if !o.properties.is_empty() {
                let fields = self.lower_fields(span, &o.properties)?;
                f.properties = Some(self.intern_shape(fields));
            }
            return Ok(Ty::Fn(Arc::new(f)));
        }
        if o.properties.is_empty()
            && let Some(v) = o.string_index
        {
            return Ok(Ty::Dict(Arc::new(self.lower(span, v)?)));
        }
        // Standard DOM array-like collection interfaces (`HTMLCollection`,
        // `NodeList`, `NodeListOf<T>`) declare a numeric index signature
        // alongside `length` and `item`; lower them as arrays of their element.
        if o.string_index.is_none()
            && let Some(v) = o.number_index
            && o.properties.iter().any(|p| p.name == "length")
            && o.properties.iter().any(|p| p.name == "item")
        {
            return Ok(Ty::Array(Arc::new(self.lower(span, v)?)));
        }
        // An index signature and optional properties that each hold one of
        // its values: `@types/node`'s `IncomingHttpHeaders`, a
        // `NodeJS.Dict<string | string[]>` naming the headers it knows. Every
        // name is a key like any other, so it is the record, and a read of a
        // named one is narrowed to what that name declares.
        if let Some(v) = o.string_index
            && o.properties.iter().all(|p| p.optional && !p.method)
        {
            let whole = self.lower(span, v)?;
            let mut fits = true;
            for p in &o.properties {
                let member = self.lower(span, p.t)?;
                if !self.a.value_within(member.inner(), whole.inner()) {
                    fits = false;
                    break;
                }
            }
            if fits {
                return Ok(Ty::Dict(Arc::new(whole)));
            }
        }
        // `{}` is every value but `null` and `undefined`, which is what
        // `NonNullable<unknown>` is: a string or a number is one. When the
        // checker hands back `NonNullable<unknown>` / `empty_object` from
        // nullish narrowing or `lib.es5.d.ts`, keep it aligned with
        // `decl.rs::non_nullable` (`Ty::Sum(non_nullish_members())`), while
        // keeping user-written empty interfaces/aliases as `Ty::Unknown`.
        if o.properties.is_empty() && o.number_index.is_none() {
            if self.checked().checker.is_non_nullable_empty_object(t) {
                return Ok(Ty::Sum(self.intern_sum(crate::ty::non_nullish_members())));
            }
            return Ok(Ty::Unknown);
        }
        let fields = self.lower_fields(span, &o.properties)?;
        let index_value = match o.string_index {
            Some(v) => Some(self.lower(span, v)?),
            None => None,
        };
        let iface = !o.properties.is_empty() && o.properties.iter().all(|p| p.method);
        let i = self.intern_layout(fields, super::decl::LayoutOptions { iface, index_value, spelled: true, ..Default::default() });
        Ok(self.a.shape_ty(i))
    }

    fn lower_fields(&mut self, span: Span, properties: &[checker::PropertyView]) -> Result<Vec<Field>, String> {
        let prev_depth = self.platform_lower_depth;
        if prev_depth > 0 {
            self.platform_lower_depth = prev_depth + 1;
        }
        let mut fields = Vec::with_capacity(properties.len());
        for p in properties {
            let mut ty = match self.lower(span, p.t) {
                Ok(t) => t,
                Err(_) if prev_depth > 0 => Ty::Any,
                Err(e) => {
                    self.platform_lower_depth = prev_depth;
                    return Err(e);
                }
            };
            if p.method {
                ty = match ty {
                    Ty::Fn(sig) => Ty::Fn(Arc::new(super::decl::method_receiver(Arc::unwrap_or_clone(sig)))),
                    other => other,
                };
            }
            if p.optional {
                ty = ty.opt_with(Nullish::UNDEF);
            }
            let name = self.symbol_key(&p.name);
            fields.push(Field { optional: p.optional, name, ty, repr: Repr::Int });
        }
        self.platform_lower_depth = prev_depth;
        Ok(fields)
    }

    /// A signature, its own type parameters bound to their constraints as a
    /// written one's are (`own_type_params`): a closure has one entry, so a
    /// generic one is read at the widest it admits.
    fn lower_signature(&mut self, span: Span, s: &checker::SignatureView) -> Result<FnTy, String> {
        if !s.type_parameters.is_empty() && self.erased_depth > 0 {
            self.lower_tp_hits += 1;
        }
        let outer_bound = if !s.type_parameters.is_empty() && self.erased_depth == 0 {
            self.bound_names()
        } else {
            Vec::new()
        };
        let mut scope: rustc_hash::FxHashMap<String, Ty> = s.type_parameters.iter().map(|(n, _)| (n.clone(), Ty::Unknown)).collect();
        self.type_params.push(scope.clone());
        for (n, c) in &s.type_parameters {
            if let Some(c) = c
                && let Ok(t) = self.lower(span, *c)
            {
                scope.insert(n.clone(), t);
            }
        }
        if let Some(top) = self.type_params.last_mut() {
            *top = scope;
        }
        if !s.type_parameters.is_empty() {
            self.erased_depth += 1;
        }
        let r = self.lower_signature_in_scope(span, s, &outer_bound);
        if !s.type_parameters.is_empty() {
            self.erased_depth -= 1;
        }
        self.type_params.pop();
        r
    }

    fn lower_signature_in_scope(
        &mut self,
        span: Span,
        s: &checker::SignatureView,
        outer_bound: &[(String, checker::TypeId)],
    ) -> Result<FnTy, String> {
        let mut params = Vec::with_capacity(s.params.len());
        for p in &s.params {
            params.push(self.lower(span, *p)?);
        }
        let ret = if !s.type_parameters.is_empty()
            && self.checked().checker.flags(s.ret).intersects(checker::TypeFlags::CONDITIONAL)
        {
            let at = self.checked().checker.instantiate_by_names(s.ret, outer_bound);
            if self.checked().checker.flags(at).intersects(checker::TypeFlags::CONDITIONAL) {
                self.lower_erased_conditional(span, at)?
            } else {
                self.lower(span, at)?
            }
        } else {
            self.lower(span, s.ret)?
        };
        let mut f = FnTy::new(params, ret);
        f.min_args = s.min_args;
        f.rest = s.rest;
        Ok(f.spread_tuple_rest())
    }
}

impl<'a> Infer<'a> {
    /// What a reference holds where it is read: the check stage's narrowed
    /// type of it, as the parts of the declared type it still admits. The
    /// declared type keeps its layout; the check stage decides which of its
    /// parts survive the tests and stores on the way to the read.
    pub(super) fn flow_ty(&mut self, reference: &'a oxc_ast::ast::Expression<'a>, declared: &Ty) -> Option<Ty> {
        // A store past a typed array's end is dropped, so a read of an
        // element is never proved present by one: `a[9] = 7` and `a[9]` is
        // still `undefined` on a four-element array.
        if let oxc_ast::ast::Expression::ComputedMemberExpression(m) = reference
            && declared.nullish().is_some()
            && self.checked_type(m.object.node_id()).is_some_and(|o| {
                let c = &mut self.checked().checker;
                matches!(c.view(o), checker::TypeView::Reference { name, from_lib: true, .. } if crate::ty::Prim::from_name(&name).is_some() || name == "Buffer")
            })
        {
            return Some(declared.clone());
        }
        use oxc_span::GetSpan;
        let node = reference.node_id();
        let mut n = self.checked_type(node)?;
        let unit = self.file;
        let file = (*self.checked().file_of.get(unit as usize)?)?;
        if *declared == Ty::Unknown {
            // A declared `unknown` the check stage left `unknown` was not
            // narrowed; a store into one is not a test, and only a union is
            // narrowed by what was assigned to it.
            let c = &mut self.checked().checker;
            if (matches!(c.view(n), checker::TypeView::Unknown)
                && c.declared_type_at(file, node)
                    .is_some_and(|d| matches!(c.view(d), checker::TypeView::Unknown)))
                || (matches!(c.view(n), checker::TypeView::Never)
                    && c.declared_type_at(file, node)
                        .is_some_and(|d| matches!(c.view(d), checker::TypeView::Never)))
            {
                return Some(Ty::Unknown);
            }
            let span = reference.span();
            // A nominal narrowing (`x is MyClass`, `x instanceof MyClass`, or a
            // discriminated union) answers that nominal type directly; running
            // `narrow_unknown` first would degrade it to a `{}` / `Described` sum.
            let lowered = self.lower_narrowed(span, n);
            if let Ok((t, _)) = &lowered
                && matches!(t.inner(), Ty::Class(_) | Ty::Union(_))
            {
                if matches!(t.inner(), Ty::Union(_)) {
                    self.order_reads.borrow_mut().insert(t.clone());
                }
                return Some(t.clone());
            }
            if let Some(t) = self.narrow_unknown(file, node) {
                return Some(t);
            }
            // A test naming a type of its own, `instanceof Error`, answers
            // that type and none of the box's shapes; it is what the value is
            // unboxed to.
            return Some(match lowered {
                Ok((t, _)) if !matches!(t.inner(), Ty::Sum(_) | Ty::Error | Ty::Any | Ty::Unknown) => {
                    // A guard's narrowing is the read `x as T` makes, so the
                    // layout it builds keeps what the document had past its
                    // type, as that read's does.
                    if matches!(t.inner(), Ty::Shape(_) | Ty::Array(_) | Ty::Dict(_) | Ty::Tuple(_)) {
                        self.order_reads.borrow_mut().insert(t.clone());
                    }
                    t
                }
                _ => Ty::Unknown,
            });
        }
        // A name destructured out of a union of layouts is narrowed by a test
        // on its siblings, which reads the parent rather than the name.
        if let Some(pattern) = self.checked().checker.destructured_at(file, node)
            && let Some(parent) = self.pattern_parents.get(&pattern).cloned()
            && let Some(raised) = self.raise(&parent)
            && let Some(t) = self.checked().checker.narrow_destructured(file, node, raised)
        {
            let r = self.narrow_to(reference.span(), declared, t, true);
            if r != *declared {
                return Some(r);
            }
        }
        // The narrowing runs over infer's declared type where it can be
        // handed over whole: that is what the reference holds here, and the
        // check stage's own declaration may lack a part of it, the
        // `undefined` an `isTTY` is off a pipe. Where a layout can only be
        // handed over as an opaque stand-in, the check stage's own reading
        // decides, unless it says nothing at all.
        self.checked().opaque = false;
        let raised = if matches!(declared, Ty::Any) { None } else { self.raise(declared) };
        let whole = !self.checked().opaque;
        // A member of an object a test narrowed: `entry.version` under
        // `entry is Entry & { version: string }`. The member itself was never
        // tested, so nothing narrows it as a reference; what it holds changed
        // because what it is read off did, and the check stage's reading of
        // the member is the one that knows.
        let object_narrowed = match reference {
            oxc_ast::ast::Expression::StaticMemberExpression(m) => {
                let object = m.object.node_id();
                self.checked_type(object).is_some_and(|held| {
                    let c = &mut self.checked().checker;
                    c.declared_type_at(file, object).is_some_and(|d| !c.same_type(d, held))
                })
            }
            _ => false,
        };
        let literals = match raised {
            Some(raised) if whole => {
                let over = self.checked().checker.narrow_reference(file, node, raised);
                let over_differs = !self.checked().checker.same_type(over, raised);
                if over_differs {
                    let narrowed = self.narrow_to(reference.span(), declared, over, true);
                    if narrowed != *declared {
                        return Some(narrowed);
                    }
                    // When synthetic raised objects lack symbol keys needed by a
                    // type predicate (e.g. `Exit.isSuccess`), `over` may fail to
                    // narrow `declared`; fall back to the check stage's own `n`
                    // if the check stage narrowed the reference.
                    let checker_narrowed = {
                        let c = &mut self.checked().checker;
                        c.declared_type_at(file, node).is_some_and(|d| !c.same_type(d, n))
                    };
                    if checker_narrowed {
                        return Some(self.narrow_to(reference.span(), declared, n, true));
                    }
                    return Some(narrowed);
                }
                let c = &mut self.checked().checker;
                if object_narrowed && !c.same_type(n, raised) {
                    true
                } else if c.declared_type_at(file, node).is_some_and(|d| !c.same_type(d, n)) {
                    // A store the check stage reads in its own terms, a
                    // generic `Promise<T>` assigned in the body declaring
                    // `T`, narrows only there.
                    true
                } else {
                    return Some(declared.clone());
                }
            }
            _ => {
                let declared_checked = self.checked().checker.declared_type_at(file, node);
                let says_nothing = |c: &mut checker::Checker<'_>, t: checker::TypeId| matches!(c.view(t), checker::TypeView::Any | checker::TypeView::Unknown);
                let vague = says_nothing(&mut self.checked().checker, n) || declared_checked.is_some_and(|d| says_nothing(&mut self.checked().checker, d));
                match raised {
                    Some(raised) if vague => {
                        let over = self.checked().checker.narrow_reference(file, node, raised);
                        if !self.checked().checker.same_type(over, raised) {
                            let narrowed = self.narrow_to(reference.span(), declared, over, true);
                            if narrowed != *declared || says_nothing(&mut self.checked().checker, n) {
                                return Some(narrowed);
                            }
                            true
                        } else if !says_nothing(&mut self.checked().checker, n) {
                            // Do not overwrite a concrete checker-narrowed `n`
                            // with an unnarrowed synthetic `raised` type.
                            true
                        } else {
                            n = over;
                            false
                        }
                    }
                    _ => {
                        // Nothing narrowed, and the check stage's own type
                        // may hold other parts than infer's: a callback's
                        // `null` where node passes `undefined`.
                        if declared_checked.is_some_and(|d| self.checked().checker.same_type(d, n)) {
                            return Some(declared.clone());
                        }
                        true
                    }
                }
            }
        };
        Some(self.narrow_to(reference.span(), declared, n, literals))
    }

    /// What a reference holds where it is read with only the tests on the
    /// way narrowing it, a store leaving the declared type as it was.
    pub(super) fn tested_flow_ty(&mut self, reference: &'a oxc_ast::ast::Expression<'a>, declared: &Ty) -> Option<Ty> {
        use oxc_span::GetSpan;
        let node = reference.node_id();
        let unit = self.file;
        let file = (*self.checked().file_of.get(unit as usize)?)?;
        self.checked().opaque = false;
        let raised = self.raise(declared)?;
        if self.checked().opaque {
            return None;
        }
        let n = self.checked().checker.narrow_reference_by_tests(file, node, raised);
        if self.checked().checker.same_type(n, raised) {
            return Some(declared.clone());
        }
        Some(self.narrow_to(reference.span(), declared, n, true))
    }

    /// What a property read by a binding pattern holds where the pattern
    /// is: the member's type, narrowed by what the check stage reads on the
    /// way there. `cli.command ??= "install"` above `const { command } =
    /// cli` leaves a `string`, as it does for a read of `cli.command`.
    pub(super) fn flow_binding_ty(&mut self, property: NodeId, span: Span, declared: &Ty) -> Option<Ty> {
        if declared.nullish().is_none() && !matches!(declared.inner(), Ty::Sum(_) | Ty::Union(_)) {
            return None;
        }
        let unit = self.file;
        let file = (*self.checked().file_of.get(unit as usize)?)?;
        self.checked().opaque = false;
        let raised = self.raise(declared)?;
        if self.checked().opaque {
            return None;
        }
        let narrowed = self.checked().checker.narrow_binding_property(file, property, raised);
        if self.checked().checker.same_type(narrowed, raised) {
            return None;
        }
        Some(self.narrow_to(span, declared, narrowed, true))
    }

    /// An `unknown` is a cell holding one of a few shapes, `unknown_members`
    /// and the described box, and a test narrows it to the shapes that pass.
    /// The check stage narrows its own `unknown` to `object`, which cannot
    /// tell an array from a record, so the shapes are raised into a union
    /// and narrowed as one. Nothing where the reference is not narrowed or a
    /// survivor is none of the shapes.
    fn narrow_unknown(&mut self, file: checker::FileId, node: NodeId) -> Option<Ty> {
        use checker::TypeView as V;
        let parts = self.a.tagged_members(&Ty::Unknown)?;
        let mut raised: Vec<(usize, checker::TypeId)> = Vec::new();
        for (i, p) in parts.iter().enumerate() {
            if *p != Ty::Described {
                raised.push((i, self.raise(p)?));
            }
        }
        // The box's other values are objects the check stage knows nothing
        // more about. Beside the record and the array, `object` would be
        // reduced into them, so it is asked about on its own: whether a
        // non-array object passes the test.
        let object = self.checked().checker.intrinsic_type("object")?;
        let (boxed, mut any_array) = {
            let c = &mut self.checked().checker;
            let o = c.narrow_reference_exact(file, node, object);
            let v = c.view(o);
            let is_any_arr = matches!(v, V::Array { element, .. } if matches!(c.view(element), V::Any));
            let is_pure_record = matches!(
                &v,
                V::Object(obj) if obj.properties.is_empty() && obj.calls.is_empty() && obj.string_index.is_some()
            ) || matches!(
                &v,
                V::Reference { name, from_lib: true, .. } if name == "Record"
            );
            (!matches!(v, V::Never | V::Array { .. } | V::Tuple { .. }) && !is_pure_record, is_any_arr)
        };
        let c = &mut self.checked().checker;
        let mut all: Vec<_> = raised.iter().map(|r| r.1).collect();
        all.push(c.intrinsic_type("undefined")?);
        let union = c.union_of(&all);
        let n = c.narrow_reference_by_tests(file, node, union);
        if c.same_type(n, union) && boxed {
            return None;
        }
        let leaves = match c.view(n) {
            // No shape of the cell passes, `typeof x === "symbol"`: the
            // check stage's own answer is the type the test named.
            V::Never => return None,
            V::Union(ms) => ms,
            _ => vec![n],
        };
        let leaves: Vec<_> = leaves.into_iter().map(|l| self.split_in_witness(l).0).collect();
        let c = &mut self.checked().checker;
        let mut kept = vec![false; parts.len()];
        if boxed && let Some(i) = parts.iter().position(|p| *p == Ty::Described) {
            kept[i] = true;
        }
        let mut undef = false;
        let mut str_lits: Vec<String> = Vec::new();
        let mut has_wide_str = false;
        let position = |t: &Ty| parts.iter().position(|p| p == t);
        for l in leaves {
            let lv = c.view(l);
            if matches!(lv, V::Array { element, .. } if matches!(c.view(element), V::Any)) {
                any_array = true;
            }
            match &lv {
                V::String => has_wide_str = true,
                V::StringLiteral(s) => str_lits.push(s.clone()),
                _ => {}
            }
            if let Some(&(i, _)) = raised.iter().find(|r| c.same_type(r.1, l)) {
                kept[i] = true;
                continue;
            }
            let by_kind = match lv {
                V::Undefined | V::Void => {
                    undef = true;
                    continue;
                }
                V::String | V::StringLiteral(_) => position(&Ty::Str),
                V::Number | V::NumberLiteral(_) => position(&Ty::Num),
                V::Boolean | V::BooleanLiteral(_) => position(&Ty::Bool),
                V::Null => position(&Ty::Null),
                // A test on the box's own `object` answers in the test's
                // terms: `any[]` for `Array.isArray`, the guard's record.
                V::Array { .. } | V::Tuple { .. } => position(&Ty::Array(Arc::new(Ty::Unknown))),
                V::Object(o) if o.properties.is_empty() && o.calls.is_empty() && o.string_index.is_some() => position(&Ty::Dict(Arc::new(Ty::Unknown))),
                V::Reference { name, from_lib: true, .. } if name == "Record" => position(&Ty::Dict(Arc::new(Ty::Unknown))),
                _ => None,
            };
            kept[by_kind?] = true;
        }
        let nullish = Nullish { null: false, undef };
        let left: Vec<Ty> = parts.iter().zip(&kept).filter(|(_, k)| **k).map(|(p, _)| p.clone()).collect();
        if left.len() == parts.len() && undef {
            return Some(Ty::Unknown);
        }
        let base = match left.as_slice() {
            [] if undef => return Some(Ty::Undef),
            [] => return Some(Ty::Never),
            // Only the box's other values pass: the test named a type, an
            // `instanceof Map` or a guard's, and the value is that type
            // whatever the box was given, `Map<any, any>` for a `Map`.
            [Ty::Described] => return None,
            [Ty::Str] if !has_wide_str && !str_lits.is_empty() => {
                str_lits.sort();
                str_lits.dedup();
                if str_lits.len() == 1 {
                    Ty::StrLit(str_lits.remove(0))
                } else {
                    Ty::StrSet(str_lits)
                }
            }
            [one] if any_array && matches!(one, Ty::Array(e) if **e == Ty::Unknown) => {
                Ty::Array(Arc::new(Ty::Any))
            }
            [one] => one.clone(),
            [Ty::Null, one] | [one, Ty::Null] if *one != Ty::Described => one.clone().opt_with(Nullish { null: true, undef }),
            _ => Ty::Sum(self.intern_sum(left)),
        };
        Some(if undef { base.opt_with(nullish) } else { base })
    }

    /// `literals` says whether the check stage narrowed the reference at
    /// all: a primitive narrows to literals only where a test proved them,
    /// not where a declaration wrote what infer holds as the primitive.
    fn narrow_to(&mut self, span: Span, declared: &Ty, n: checker::TypeId, literals: bool) -> Ty {
        use checker::TypeView as V;
        // A declared type already refused stays refused rather than
        // narrowing to nothing.
        if matches!(declared, Ty::Error) {
            return declared.clone();
        }
        let members = match self.checked().checker.view(n) {
            // A literal tested against itself, `version !== 5` over data
            // read from outside, is a value that is there where the test
            // fails; `tsc` calls the branch `never` and the program reads it.
            V::Never if matches!(declared, Ty::StrLit(_) | Ty::BoolLit(_)) || matches!(declared, Ty::NumSet(v) if v.len() == 1) => return declared.clone(),
            V::Never => return Ty::Never,
            V::Union(ms) => ms,
            _ => vec![n],
        };
        // A distributed type-guard intersection `(A & Candidate) | (B & Candidate)`
        // from `get_narrowed_type_worker`: when every union member is an
        // intersection sharing a common non-primitive object `TypeId`, narrow
        // directly to that shared candidate first.
        if members.len() > 1 {
            let commons: Vec<checker::TypeId> = {
                let c = &mut self.checked().checker;
                let mut part_lists: Vec<Vec<checker::TypeId>> = Vec::with_capacity(members.len());
                let mut all_inter = true;
                for &m in &members {
                    if let V::Intersection(parts) = c.view(m) {
                        part_lists.push(parts);
                    } else {
                        all_inter = false;
                        break;
                    }
                }
                if all_inter && let Some((first, rest)) = part_lists.split_first() {
                    first
                        .iter()
                        .copied()
                        .filter(|&cand| {
                            matches!(c.view(cand), V::Object(_) | V::Reference { .. })
                                && rest
                                    .iter()
                                    .all(|ps| ps.iter().any(|&p| p == cand || c.same_type(p, cand)))
                        })
                        .collect()
                } else {
                    Vec::new()
                }
            };
            for common in commons {
                let narrowed = self.narrow_to(span, declared, common, literals);
                if narrowed != *declared && narrowed != Ty::Never {
                    return narrowed;
                }
            }
        }
        // What the check stage says is left, by kind: nullish parts and
        // literals read off its view, objects lowered only where the
        // declared type has more than one to tell apart.
        let mut left = Left::default();
        // A type parameter met with an object, `NonNullable<W>` being
        // `W & {}`, is whatever the instance's argument is less its absent
        // values. The check stage types the body once for every instance,
        // so the parameter is open there and every present part of the
        // declared type may be what it stands for.
        let mut open = false;
        // What an open parameter is in this instance, where it is objects:
        // the declared parts they are stay.
        let mut instance_objects: Vec<Ty> = Vec::new();
        for m in members {
            // A primitive beside layouts in an `&` is the primitive: a brand
            // declares a field the value never holds.
            let view = match self.checked().checker.view(m) {
                V::Intersection(parts) => {
                    let views: Vec<_> = parts.into_iter().map(|p| self.checked().checker.view(p)).collect();
                    if let Some(v) = views.iter().find(|v| matches!(v, V::String | V::Number | V::BigInt | V::Boolean | V::EsSymbol | V::StringLiteral(_) | V::NumberLiteral(_) | V::BooleanLiteral(_))) {
                        v.clone()
                    } else if views.iter().any(|v| matches!(v, V::Reference { name, from_lib: true, .. } if name == "Function")) {
                        V::Intersection(Vec::new())
                    } else if views.iter().any(|v| matches!(v, V::TypeParameter(_))) {
                        V::TypeParameter(String::new())
                    } else {
                        V::Intersection(Vec::new())
                    }
                }
                v => v,
            };
            // The check stage types a generic body once, so a parameter is
            // open there; this instance knows its argument, and what is left
            // is that argument read as the declared parts it can be.
            if matches!(view, V::TypeParameter(_)) {
                match self.lower(span, m) {
                    Ok(t) if !matches!(t.inner(), Ty::Any | Ty::Unknown | Ty::Error) => {
                        let mut parts = UnionParts::default();
                        self.collect_member(t, &mut parts);
                        left.null |= parts.n.null;
                        left.undef |= parts.n.undef;
                        if !parts.lits.is_empty() {
                            left.kinds |= 1 << 1;
                        }
                        if !parts.nums.is_empty() {
                            left.kinds |= 1 << 2;
                        }
                        for part in parts.members {
                            match value_kind(&part) {
                                6 => {}
                                7 => instance_objects.push(part),
                                k => left.kinds |= 1 << k,
                            }
                        }
                    }
                    _ => open = true,
                }
                continue;
            }
            match view {
                V::Null => left.null = true,
                V::Undefined | V::Void => left.undef = true,
                V::Any | V::Unknown | V::TypeParameter(_) | V::Other(_) => return declared.clone(),
                V::String => left.kinds |= 1 << 1,
                V::StringLiteral(v) => left.strs.push(v),
                V::Number => left.kinds |= 1 << 2,
                V::NumberLiteral(v) if v.fract() == 0.0 && v.abs() < 9.0e15 => left.nums.push(v as i64),
                V::NumberLiteral(_) => left.kinds |= 1 << 2,
                V::Boolean => left.kinds |= 1 << 3,
                V::BooleanLiteral(b) => left.bools.push(b),
                V::BigInt | V::BigIntLiteral(_) => left.kinds |= 1 << 4,
                V::EsSymbol | V::UniqueSymbol(..) => left.kinds |= 1 << 5,
                V::Enum(_) => left.kinds |= (1 << 1) | (1 << 2),
                _ => left.objects.push(m),
            }
        }
        // `unknown` and `any` hold anything, so what is left is the narrowed
        // type itself.
        // A narrowing that leaves an open sum of objects is still the box
        // the value is held in; only a type it can be unboxed to replaces it.
        if matches!(declared.inner(), Ty::Any | Ty::Unknown) {
            return match self.lower(span, n) {
                Ok(t) if !matches!(t.inner(), Ty::Sum(_)) => t,
                Ok(t @ Ty::Sum(i)) if self.a.sums[i as usize].members == crate::ty::non_nullish_members() => t,
                _ => declared.clone(),
            };
        }
        if open {
            return match declared {
                Ty::Opt(present, absent) => {
                    let kept = Nullish { null: absent.null && left.null, undef: absent.undef && left.undef };
                    if kept.null || kept.undef { (**present).clone().opt_with(kept) } else { (**present).clone() }
                }
                other => other.clone(),
            };
        }
        let mut d = UnionParts::default();
        self.collect_member(declared.clone(), &mut d);
        let mut out = UnionParts::default();
        out.n.null = d.n.null && left.null;
        out.n.undef = d.n.undef && left.undef;
        let mut dropped = out.n.null != d.n.null || out.n.undef != d.n.undef;
        let objects: Vec<Ty> = d.members.iter().filter(|m| value_kind(m) == 7).cloned().collect();
        // A union of layouts a field tells apart is narrowed by that field:
        // the tags the check stage's objects still carry. When an intersection
        // is present (e.g. `Die & { readonly defect: Cause.Done<...> }` from a
        // type predicate), also run per-object lowering so property refinements
        // beyond the tag discriminant are preserved rather than discarded.
        let tags = if objects.len() > 1 { self.narrowed_tags(&d.members, &left.objects) } else { None };
        let has_intersection = left
            .objects
            .iter()
            .any(|&o| matches!(self.checked().checker.view(o), V::Intersection(_)));
        // Otherwise each of the check stage's objects is lowered and finds
        // the declared part it is. One the declared parts only admit, a
        // subclass `instanceof` or a guard proved, takes its part's place;
        // one that lowers to nothing recognisable could be any of them.
        let mut kept = vec![false; objects.len()];
        let mut proved: Vec<Ty> = Vec::new();
        let mut opaque = false;
        let mut impossible = false;
        if tags.is_none() || has_intersection {
            for o in left.objects.clone() {
                // `typeof x === "function"` narrows a union/sum with zero
                // function-capable members to `never` (dead branch).
                let is_fn_narrow = {
                    let c = &mut self.checked().checker;
                    match c.view(o) {
                        V::Reference { name, from_lib: true, .. } if name == "Function" => true,
                        V::Intersection(parts) => parts.into_iter().any(|p| {
                            matches!(c.view(p), V::Reference { name, from_lib: true, .. } if name == "Function")
                        }),
                        _ => false,
                    }
                };
                if is_fn_narrow {
                    let mut any_fn = false;
                    for (i, m) in objects.iter().enumerate() {
                        if matches!(m.inner(), Ty::Fn(_) | Ty::Described | Ty::Unknown | Ty::Any) {
                            kept[i] = true;
                            any_fn = true;
                        }
                    }
                    if !any_fn {
                        impossible = true;
                    }
                    continue;
                }
                // `Set<number> & any[]`, an `Array.isArray` over a type no
                // array is, holds no value.
                if self.no_value(span, o) {
                    impossible = true;
                    continue;
                }
                // A part handed over whole comes back as itself.
                if let Some(stood) = self.checked().standing_for.get(&o).cloned()
                    && let Some(i) = objects.iter().position(|m| {
                        *m == stood
                            || (m.named_shape().is_some() && m.named_shape() == stood.named_shape())
                    })
                {
                    kept[i] = true;
                    continue;
                }
                // An array is one of the declared arrays, whatever the test
                // said its elements are: `Array.isArray` answers `any[]`.
                // A tuple stays distinct from an array so length/element guards
                // narrow a union of tuples (`[A] | [B, C]`) by arity and slots.
                // A record is one of the declared records the same way.
                let (array, tuple, record) = {
                    let c = &mut self.checked().checker;
                    match c.view(o) {
                        checker::TypeView::Array { .. } => (true, false, false),
                        checker::TypeView::Tuple { .. } => (false, true, false),
                        checker::TypeView::Object(_) | checker::TypeView::Reference { .. } => {
                            let v = c.object_view(o);
                            (false, false, v.properties.is_empty() && v.calls.is_empty() && v.constructs.is_empty() && v.string_index.is_some())
                        }
                        _ => (false, false, false),
                    }
                };
                // A type predicate or length guard narrowing an array to a
                // non-empty tuple `[T, ...T[]]` (`Ty::ArrayMin`), whether
                // directly (`V::Tuple`) or as an intersection (`T[] & [A, ...A[]]`).
                if let Some(arr) = objects.iter().find(|m| matches!(m.inner(), Ty::Array(_))) {
                    let decl_array = match arr.peel_opt() {
                        Ty::ArrayMin(a, _) => (**a).clone(),
                        other => other.clone(),
                    };
                    let wide_decl = matches!(&decl_array, Ty::Array(e) if matches!(e.inner(), Ty::Unknown | Ty::Any));
                    let direct_min = {
                        let c = &mut self.checked().checker;
                        let from_tuple = |c: &mut checker::Checker<'_>, elements: &[checker::TupleElement]| -> Option<usize> {
                            let last = elements.last()?;
                            if !last.rest {
                                return None;
                            }
                            let prefix = &elements[..elements.len() - 1];
                            if prefix.iter().any(|e| e.rest || e.variadic) {
                                return None;
                            }
                            if !prefix.iter().all(|e| {
                                c.same_type(e.t, last.t)
                                    || matches!(c.view(e.t), V::Any | V::Unknown)
                                    || matches!(c.view(last.t), V::Any | V::Unknown)
                            }) {
                                return None;
                            }
                            let min = prefix.iter().take_while(|e| !e.optional).count();
                            (min > 0).then_some(min)
                        };
                        match c.view(o) {
                            V::Tuple { elements, .. } => from_tuple(c, &elements),
                            V::Intersection(parts) => {
                                let mut min = None;
                                for p in parts {
                                    if let V::Tuple { elements, .. } = c.view(p)
                                        && let Some(m) = from_tuple(c, &elements)
                                    {
                                        min = Some(min.map_or(m, |prev: usize| prev.max(m)));
                                    }
                                }
                                min
                            }
                            _ => None,
                        }
                    };
                    if let Some(min) = direct_min
                        && !wide_decl
                    {
                        proved.push(Ty::ArrayMin(Arc::new(decl_array), min));
                        continue;
                    }
                    if let Ok(t) = self.lower(span, o)
                        && let Ty::ArrayMin(inner, min) = t.peel_opt()
                        && let Ty::Array(narrow_elem) = inner.inner()
                    {
                        let target = if matches!(narrow_elem.inner(), Ty::Unknown | Ty::Any)
                            || *inner.inner() == decl_array
                        {
                            Ty::ArrayMin(Arc::new(decl_array), *min)
                        } else if wide_decl {
                            t.clone()
                        } else {
                            Ty::ArrayMin(Arc::new(decl_array), *min)
                        };
                        proved.push(target);
                        continue;
                    }
                    if let Some(min) = direct_min {
                        proved.push(Ty::ArrayMin(Arc::new(decl_array), min));
                        continue;
                    }
                }
                // An array of `unknown`s a guard says more about, `tuple is
                // BunTuple`, is read as what it said: its cells answer any
                // type, tested where they are read.
                if (array || tuple)
                    && objects.iter().any(|m| *m.inner() == Ty::Array(Arc::new(Ty::Unknown)))
                    && let Ok(t) = self.lower(span, o)
                    && matches!(t.inner(), Ty::Tuple(_) | Ty::Array(_))
                    && !objects.contains(&t)
                    && !matches!(t.inner(), Ty::Array(e) if matches!(**e, Ty::Any | Ty::Unknown))
                {
                    proved.push(t);
                    continue;
                }
                let laid: Vec<usize> = if array {
                    (0..objects.len()).filter(|i| matches!(objects[*i].inner(), Ty::Array(_) | Ty::Tuple(_) | Ty::ArrayMin(..) | Ty::OpenTuple(_))).collect()
                } else if tuple {
                    match self.lower(span, o) {
                        Ok(t) => match t.peel_opt() {
                            Ty::Tuple(narrow_items) => {
                                let elem_ok = |me: &Self, a: &Ty, b: &Ty| {
                                    matches!(a.inner(), Ty::Any | Ty::Unknown)
                                        || matches!(b.inner(), Ty::Any | Ty::Unknown)
                                        || me.extends_type(a, b)
                                        || me.extends_type(b, a)
                                };
                                (0..objects.len())
                                    .filter(|i| match objects[*i].peel_opt() {
                                        Ty::Tuple(decl_items) => {
                                            narrow_items.len() >= decl_items.required_count()
                                                && decl_items.len() >= narrow_items.required_count()
                                                && narrow_items
                                                    .iter()
                                                    .zip(decl_items.iter())
                                                    .all(|(n_el, d_el)| elem_ok(self, n_el, d_el))
                                        }
                                        Ty::OpenTuple(ot) => {
                                            narrow_items.len() >= ot.min_len
                                                && narrow_items.iter().enumerate().all(|(pos, n_el)| {
                                                    let d_el = ot.head.get(pos).unwrap_or(&ot.rest);
                                                    elem_ok(self, n_el, d_el)
                                                })
                                        }
                                        Ty::ArrayMin(arr, min) => {
                                            narrow_items.len() >= *min
                                                && match arr.inner() {
                                                    Ty::Array(d_el) => narrow_items.iter().all(|n_el| elem_ok(self, n_el, d_el.as_ref())),
                                                    _ => true,
                                                }
                                        }
                                        Ty::Array(d_el) => narrow_items.iter().all(|n_el| elem_ok(self, n_el, d_el.as_ref())),
                                        _ => false,
                                    })
                                    .collect()
                            }
                            Ty::ArrayMin(_, min) => {
                                let min = *min;
                                (0..objects.len())
                                    .filter(|i| match objects[*i].peel_opt() {
                                        Ty::Tuple(decl_items) => decl_items.len() >= min,
                                        Ty::Array(_) | Ty::ArrayMin(..) | Ty::OpenTuple(_) => true,
                                        _ => false,
                                    })
                                    .collect()
                            }
                            Ty::OpenTuple(ot) => {
                                let min = ot.min_len;
                                (0..objects.len())
                                    .filter(|i| match objects[*i].peel_opt() {
                                        Ty::Tuple(decl_items) => decl_items.len() >= min,
                                        Ty::Array(_) | Ty::ArrayMin(..) | Ty::OpenTuple(_) => true,
                                        _ => false,
                                    })
                                    .collect()
                            }
                            _ => (0..objects.len())
                                .filter(|i| matches!(objects[*i].inner(), Ty::Array(_) | Ty::Tuple(_) | Ty::ArrayMin(..) | Ty::OpenTuple(_)))
                                .collect(),
                        },
                        Err(_) => (0..objects.len())
                            .filter(|i| matches!(objects[*i].inner(), Ty::Array(_) | Ty::Tuple(_) | Ty::ArrayMin(..) | Ty::OpenTuple(_)))
                            .collect(),
                    }
                } else if record && objects.iter().any(|m| matches!(m.inner(), Ty::Dict(_))) {
                    (0..objects.len()).filter(|i| matches!(objects[*i].inner(), Ty::Dict(_))).collect()
                } else {
                    (0..objects.len()).filter(|i| self.lays_out(o, &objects[*i])).collect()
                };
                if !laid.is_empty() {
                    laid.iter().for_each(|i| kept[*i] = true);
                    continue;
                }
                let Ok((l, rooted)) = self.lower_narrowed(span, o) else {
                    opaque = true;
                    continue;
                };
                if rooted {
                    proved.push(l);
                    continue;
                }
                if let Some(i) = objects.iter().position(|m| {
                    *m == l || (m.named_shape().is_some() && m.named_shape() == l.named_shape())
                }) {
                    kept[i] = true;
                    continue;
                }
                let fits: Vec<usize> = (0..objects.len())
                    .filter(|i| {
                        if matches!(objects[*i].inner(), Ty::Iface(_))
                            && matches!(l.inner(), Ty::Iface(_) | Ty::Shape(_))
                        {
                            self.extends_structural(&l, &objects[*i])
                        } else {
                            self.extends_type(&l, &objects[*i])
                        }
                    })
                    .collect();
                let nominal = !matches!(l.inner(), Ty::Shape(_) | Ty::Iface(_) | Ty::Dict(_) | Ty::Array(_) | Ty::Tuple(_) | Ty::Fn(_) | Ty::Sum(_) | Ty::Union(_));
                let shape_sub = matches!(l.inner(), Ty::Shape(_) | Ty::Iface(_))
                    && (!declared.is_opt() || matches!(l.inner(), Ty::Shape(_)))
                    && (objects.iter().filter(|m| matches!(m.inner(), Ty::Shape(_) | Ty::Iface(_))).count() == 1
                        || fits.len() == 1);
                match fits.as_slice() {
                    // A layout an interface declares is what a class's
                    // instance is erased into, and `instanceof` takes the
                    // instance back out.
                    [] if matches!(l.inner(), Ty::Class(_)) && objects.iter().any(|m| matches!(m.inner(), Ty::Shape(_) | Ty::Iface(_))) => proved.push(l),
                    // In JS units, `sizeOrBuffer instanceof Uint8Array` on an
                    // `ArrayBufferLike` parameter narrows to the typed array.
                    [] if self.graph.unit(self.file).program.source_type.is_javascript()
                        && matches!(l.inner(), Ty::TypedArray(_))
                        && objects.iter().any(|m| matches!(m.inner(), Ty::ArrayBuffer | Ty::SharedArrayBuffer)) =>
                    {
                        proved.push(l);
                    }
                    [] => opaque = true,
                    fs if nominal && !fs.is_empty() && fs.iter().all(|&i| !self.extends_type(&objects[i], &l)) => proved.push(l),
                    fs if shape_sub
                        && !fs.is_empty()
                        && fs.iter().all(|&i| {
                            let reverse = if matches!(objects[i].inner(), Ty::Iface(_))
                                && matches!(l.inner(), Ty::Iface(_) | Ty::Shape(_))
                            {
                                self.extends_structural(&objects[i], &l)
                            } else {
                                self.extends_type(&objects[i], &l)
                            };
                            !reverse
                                && match objects[i].inner() {
                                    Ty::Shape(si) => self.can_demote_shape(*si),
                                    Ty::Iface(_) => true,
                                    Ty::Dict(_) => {
                                        let demotable = match l.inner() {
                                            Ty::Shape(li) => self.can_demote_shape(*li),
                                            Ty::Iface(_) => true,
                                            _ => false,
                                        };
                                        demotable && self.type_relation().asserted(&objects[i], &l).is_some()
                                    }
                                    _ => false,
                                }
                        }) =>
                    {
                        for &i in fs {
                            if let Ty::Shape(si) | Ty::Iface(si) = objects[i].inner() {
                                self.viewed.borrow_mut().insert(*si);
                                let _ = self.compatible(&objects[i], &Ty::Unknown);
                            }
                        }
                        if let Ty::Shape(li) = l.inner()
                            && (objects.len() > 1
                                || fs.iter().any(|&i| matches!(objects[i].inner(), Ty::Dict(_))))
                            && self.can_demote_shape(*li)
                        {
                            self.viewed.borrow_mut().insert(*li);
                        }
                        proved.push(l);
                    }
                    _ => fits.iter().for_each(|i| kept[*i] = true),
                }
            }
        }
        let use_tags = tags.is_some() && (!has_intersection || opaque);
        let mut object = 0;
        for member in d.members {
            match value_kind(&member) {
                7 => {
                    let i = object;
                    object += 1;
                    let refined_by_proved = use_tags
                        && proved
                            .iter()
                            .any(|p| self.extends_type(p, &member) && !self.extends_type(&member, p));
                    let keep = (!refined_by_proved
                        && !left.objects.is_empty()
                        && match &tags {
                            Some(tag_filters) if use_tags => tag_filters.iter().all(|(field, values)| {
                                self.tag_of(&member, field)
                                    .is_none_or(|vs| vs.iter().any(|v| values.contains(v)))
                            }),
                            _ => opaque || kept[i],
                        })
                        || instance_objects.iter().any(|t| *t == member || self.extends_type(t, &member));
                    if keep {
                        self.collect_member(member, &mut out);
                    } else {
                        dropped = true;
                    }
                }
                1 if literals && left.kinds & (1 << 1) == 0 && !left.strs.is_empty() && matches!(member, Ty::Str) => {
                    dropped = true;
                    for v in left.strs.clone() {
                        out.lits.push(v);
                    }
                }
                3 if literals && left.kinds & (1 << 3) == 0 && !left.bools.is_empty() && matches!(member, Ty::Bool) => {
                    dropped = true;
                    for b in left.bools.clone() {
                        self.collect_member(Ty::BoolLit(b), &mut out);
                    }
                }
                2 if literals && left.kinds & (1 << 2) == 0 && !left.nums.is_empty() && matches!(member, Ty::Num) => {
                    dropped = true;
                    out.nums.extend(left.nums.iter().copied());
                }
                k => {
                    let present = left.kinds & (1 << k) != 0
                        || match &member {
                            Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) => !left.strs.is_empty(),
                            Ty::Num | Ty::NumSet(_) => !left.nums.is_empty(),
                            Ty::Bool | Ty::BoolLit(_) => !left.bools.is_empty(),
                            _ => false,
                        };
                    if present {
                        self.collect_member(member, &mut out);
                    } else {
                        dropped = true;
                    }
                }
            }
        }
        let d_had_lits = !d.lits.is_empty();
        let d_had_nums = !d.nums.is_empty();
        for lit in d.lits {
            if left.kinds & (1 << 1) != 0 || left.strs.contains(&lit) {
                out.lits.push(lit);
            } else {
                dropped = true;
            }
        }
        for num in d.nums {
            if left.kinds & (1 << 2) != 0 || left.nums.contains(&num) {
                out.nums.push(num);
            } else {
                dropped = true;
            }
        }
        if !proved.is_empty() {
            dropped = true;
            for p in proved {
                self.collect_member(p, &mut out);
            }
        }
        // Every part survived, so the answer is the declared type as it was
        // laid out rather than a union assembled again from its parts.
        if !dropped {
            return declared.clone();
        }
        // `null | undefined` alone has no layout to hold it apart from the
        // type it was narrowed out of; it is read through that one.
        if out.n.null && out.n.undef && out.members.is_empty() && out.lits.is_empty() && out.nums.is_empty() {
            return declared.clone();
        }
        let r = self.assemble_union(span, out);
        // Where the check stage holds a value infer's declared type has no
        // part for, it typed something infer did not; nothing is proved.
        // A primitive narrowing (`typeof x === "number"`) over a type with no
        // matching primitive member (e.g. a generic `switch (typeof x)` on an
        // object union or another primitive) proves the branch is unreachable.
        let primitive_disjoint = left.objects.is_empty()
            && instance_objects.is_empty()
            && !left.null
            && !left.undef
            && (left.kinds != 0
                || !left.bools.is_empty()
                || (!left.strs.is_empty() && !d_had_lits)
                || (!left.nums.is_empty() && !d_had_nums));
        if r == Ty::Never && !impossible && !primitive_disjoint {
            return declared.clone();
        }
        r
    }
}

impl<'a> Infer<'a> {
    /// Whether marking shape `b` as viewed allows every discriminated union
    /// containing `b` (and any `Sum` holding such a union) to demote cleanly
    /// within the seven-slot limit.
    fn can_demote_shape(&self, b: u32) -> bool {
        if !self.a.union_shapes.contains(&b) {
            return true;
        }
        let already = self.viewed.borrow();
        let mut demoted: Vec<(u32, Vec<Ty>)> = Vec::new();
        for (v, u) in self.a.unions.iter().enumerate() {
            let has_b = u.members.iter().any(|(_, m)| *m == crate::mir::FieldOwner::Shape(b));
            if !has_b {
                continue;
            }
            let mut members: Vec<Ty> = u
                .members
                .iter()
                .map(|(_, m)| match m {
                    crate::mir::FieldOwner::Shape(i) if *i == b || already.contains(i) => Ty::Iface(*i),
                    other => self.a.member_ty(other),
                })
                .collect();
            members.sort();
            members.dedup();
            if crate::ty::sum_slots(&members).is_none() {
                return false;
            }
            demoted.push((v as u32, members));
        }
        for s in &self.a.sums {
            if !s.members.iter().any(|m| matches!(m, Ty::Union(v) if demoted.iter().any(|(dv, _)| dv == v))) {
                continue;
            }
            if crate::ty::sum_slots(&s.members).is_none() {
                continue;
            }
            let (_, _, fits) = super::collapse_demoted_sum(
                &s.members,
                |v| demoted.iter().find(|(dv, _)| *dv == v).map(|(_, dm)| dm.clone()),
                |m| {
                    if let Ty::Shape(i) = m
                        && (*i == b || already.contains(i))
                    {
                        *m = Ty::Iface(*i);
                    }
                },
            );
            if !fits {
                return false;
            }
        }
        true
    }

    /// Whether the check stage's object is a layout's own type: every
    /// literal it holds is the layout's, and each has every field the other
    /// requires. A layout has no type the check stage can be handed, so
    /// this is read off the two field lists rather than related.
    fn lays_out(&mut self, o: checker::TypeId, m: &Ty) -> bool {
        use checker::TypeView as V;
        let owner = match m.inner() {
            Ty::Shape(i) | Ty::Iface(i) => crate::mir::FieldOwner::Shape(*i),
            _ => return false,
        };
        let fields = self.a.member_fields(&owner).to_vec();
        let (o, _) = self.split_in_witness(o);
        let view = {
            let c = &mut self.checked().checker;
            if !matches!(c.view(o), V::Object(_) | V::Reference { .. }) {
                return false;
            }
            c.object_view(o)
        };
        if !view.calls.is_empty() || !view.constructs.is_empty() {
            return false;
        }
        let prop_names: Vec<String> = view.properties.iter().map(|p| self.symbol_key(&p.name)).collect();
        let c = &mut self.checked().checker;
        for (p, pname) in view.properties.iter().zip(prop_names.iter()) {
            let field = fields.iter().find(|f| f.name == *pname);
            let as_literal = |v: V| match v {
                V::StringLiteral(v) => Some(TagVal::Str(v)),
                V::NumberLiteral(n) if n.fract() == 0.0 && n.abs() < 9.0e15 => Some(TagVal::Num(n as i64)),
                V::BooleanLiteral(b) => Some(TagVal::Bool(b)),
                _ => None,
            };
            // `false | undefined` is the literals it may hold too.
            if let V::Union(ms) = c.view(p.t) {
                let mut lits = Vec::new();
                let mut only = true;
                for m in ms {
                    match c.view(m) {
                        V::Undefined | V::Null => {}
                        v => match as_literal(v) {
                            Some(l) => lits.push(l),
                            None => only = false,
                        },
                    }
                }
                if only
                    && let Some(field) = field
                    && let Some(field_lits) = tag_literals(field.ty.inner())
                    && !field_lits.iter().any(|fl| lits.contains(fl))
                    && (!lits.is_empty() || (!field.optional && !field.ty.is_opt()))
                {
                    return false;
                }
            }
            let literal = match c.view(p.t) {
                v @ (V::StringLiteral(_) | V::NumberLiteral(_) | V::BooleanLiteral(_)) => as_literal(v),
                V::Undefined => {
                    if field.is_some_and(|f| !f.optional && !f.ty.is_opt()) {
                        return false;
                    }
                    continue;
                }
                _ => None,
            };
            let Some(field) = field else {
                if p.optional {
                    continue;
                }
                return false;
            };
            if let Some(lit) = literal
                && let Some(field_lits) = tag_literals(field.ty.inner())
                && !field_lits.contains(&lit)
            {
                return false;
            }
        }
        fields.iter().all(|f| f.optional || f.ty.is_opt() || prop_names.contains(&f.name))
    }

    /// A call's type arguments as the check stage inferred them, each that
    /// lowers; those that say nothing, `any`, are left to be read otherwise.
    pub(super) fn checked_type_arguments(&mut self, span: Span, call: NodeId) -> Vec<(String, Ty)> {
        let unit = self.file as usize;
        let Some(file) = self.checked().file_of.get(unit).copied().flatten() else { return Vec::new() };
        let Some(args) = self.checked().checker.inferred_type_arguments(file, call) else { return Vec::new() };
        let mut out = Vec::new();
        for (name, t) in args {
            if matches!(self.checked().checker.view(t), checker::TypeView::Any | checker::TypeView::Unknown) {
                continue;
            }
            // A function whose parameters lowered to `any` is the check
            // stage's reading of a lambda typed by its position, which this
            // compiler types by the same position itself: taken as written
            // here, it would hand that lambda parameters of `any`.
            let erased = |l: &Ty| matches!(l.inner(), Ty::Fn(f) if f.params.iter().any(|p| matches!(p, Ty::Any)));
            if let Ok(l) = self.lower(span, t)
                && !matches!(l, Ty::Error | Ty::Any | Ty::Unknown)
                && !erased(&l)
            {
                out.push((name, l));
            }
        }
        out
    }

    /// The type infer gave the variable a `unique symbol` was declared by.
    fn declared_unique_symbol(&mut self, d: checker::Decl) -> Option<Ty> {
        let unit = self.checked().unit_of.get(d.file as usize).copied().flatten()?;
        let local = match self.checked().checker.sem(d.file).nodes().kind(d.node) {
            oxc_ast::AstKind::VariableDeclarator(v) => match &v.id {
                oxc_ast::ast::BindingPattern::BindingIdentifier(id) => id.symbol_id.get()?,
                _ => return None,
            },
            _ => return None,
        };
        let global = oxc_syntax::symbol::SymbolId::from_usize(local.index() + self.graph.units[unit as usize].sym_base);
        self.a.var_ty.get(&global).cloned().filter(|t| matches!(t, Ty::UniqueSym(_)))
    }

    fn lower_all(&mut self, span: Span, ts: &[checker::TypeId]) -> Result<Vec<Ty>, String> {
        ts.iter().map(|t| self.lower(span, *t)).collect()
    }

    /// A parameter's type as the check stage reads it off its contextual
    /// signature; nothing where that says nothing, `any`, or lowers to no
    /// layout.
    pub(super) fn checked_parameter(&mut self, pattern: &oxc_ast::ast::BindingPattern<'a>) -> Option<Ty> {
        let (node, span) = match pattern {
            oxc_ast::ast::BindingPattern::BindingIdentifier(id) => (id.node_id(), id.span),
            oxc_ast::ast::BindingPattern::ArrayPattern(a) => (a.node_id(), a.span),
            oxc_ast::ast::BindingPattern::ObjectPattern(o) => (o.node_id(), o.span),
            _ => return None,
        };
        let t = self.checked_type(node)?;
        if matches!(self.checked().checker.view(t), checker::TypeView::Any) {
            return None;
        }
        self.lower(span, t).ok().filter(|t| !matches!(t, Ty::Error | Ty::Any))
    }

    /// The binding a program's own guard is about, for the builder to keep
    /// the tag test on: `Analysis::predicate_narrowed`.
    pub(super) fn note_guarded_argument(&mut self, c: &'a oxc_ast::ast::CallExpression<'a>) {
        let unit = self.file as usize;
        let Some(file) = self.checked().file_of.get(unit).copied().flatten() else { return };
        let Some(at) = self.checked().checker.guarded_argument(file, c.node_id()) else { return };
        let target = c.arguments.iter().filter_map(|a| a.as_expression()).find(|e| e.node_id() == at).or_else(|| match &c.callee {
            oxc_ast::ast::Expression::StaticMemberExpression(m) if m.object.node_id() == at => Some(&m.object),
            _ => None,
        });
        if let Some(oxc_ast::ast::Expression::Identifier(id)) = target.map(|e| e.without_parentheses())
            && let Some(sym) = self.sym_of(id)
        {
            self.a.predicate_narrowed.insert(sym);
        }
    }

    /// Whether an intersection is an array and a type no array is.
    fn no_value(&mut self, span: Span, o: checker::TypeId) -> bool {
        use checker::TypeView as V;
        let V::Intersection(parts) = self.checked().checker.view(o) else { return false };
        let mut array = false;
        let mut other = false;
        for p in parts {
            if matches!(self.checked().checker.view(p), V::Array { .. } | V::Tuple { .. }) {
                array = true;
            } else if let Ok(t) = self.lower(span, p)
                && !matches!(t.inner(), Ty::Array(_) | Ty::Tuple(_) | Ty::Any | Ty::Unknown | Ty::Dict(_) | Ty::Shape(_) | Ty::Iface(_) | Ty::Sum(_) | Ty::Union(_))
                && value_kind(&t) == 7
            {
                other = true;
            }
        }
        array && other
    }

    /// A narrowed object lowered, and whether it is a class below the
    /// declared one: a class without a field an `in` test proved holds one
    /// of the classes under it that declares it, a type where one does.
    fn lower_narrowed(&mut self, span: Span, o: checker::TypeId) -> Result<(Ty, bool), String> {
        let (rest, names) = self.split_in_witness(o);
        let l = self.lower(span, rest)?;
        if let (Ty::Class(c), [name]) = (l.inner(), names.as_slice())
            && self.a.classes.get(c).is_some_and(|ci| ci.field(name).is_none())
            && let [root] = Infer::field_roots(&self.a, c, name, false).as_slice()
        {
            return Ok((Ty::Class(root.clone()), true));
        }
        Ok((l, false))
    }

    /// `x` and the names an `in` test proved on it, where the check stage
    /// answered `X & Record<"k", unknown>`: the record says only that the
    /// key is there, which is not a layout.
    fn split_in_witness(&mut self, t: checker::TypeId) -> (checker::TypeId, Vec<String>) {
        use checker::TypeView as V;
        let c = &mut self.checked().checker;
        let V::Intersection(parts) = c.view(t) else { return (t, Vec::new()) };
        let unknown = c.intrinsic_type("unknown");
        let mut rest = Vec::new();
        let mut names = Vec::new();
        for p in parts {
            let witness = matches!(c.view(p), V::Object(_) | V::Reference { .. }) && {
                let o = c.object_view(p);
                !o.properties.is_empty()
                    && o.calls.is_empty()
                    && o.constructs.is_empty()
                    && o.string_index.is_none()
                    && o.number_index.is_none()
                    && o.properties.iter().all(|f| Some(f.t) == unknown)
            };
            if witness {
                names.extend(c.object_view(p).properties.into_iter().map(|f| f.name));
            } else {
                rest.push(p);
            }
        }
        match rest.as_slice() {
            [one] if !names.is_empty() => (*one, names),
            _ => (t, Vec::new()),
        }
    }

    /// The literals a layout's field holds, where it holds literals.
    fn tag_of(&self, member: &Ty, field: &str) -> Option<Vec<TagVal>> {
        let owner = match member.inner() {
            Ty::Shape(i) | Ty::Iface(i) => crate::mir::FieldOwner::Shape(*i),
            Ty::Class(c) => crate::mir::FieldOwner::Class(c.clone()),
            _ => return None,
        };
        let fields = self.a.member_fields(&owner);
        fields.iter().find(|f| f.name == field).and_then(|f| tag_literals(&f.ty))
    }

    /// The discriminant fields of a union of layouts and the literals the
    /// check stage's narrowed objects still hold there. Only fields that hold
    /// literals on every layout, vary across the union (skipping shared
    /// constant tags like `code: "invalid_format"`), and exclude at least one
    /// layout under the narrowed objects are returned; nothing where no such
    /// field narrows the union.
    fn narrowed_tags(&mut self, declared: &[Ty], objects: &[checker::TypeId]) -> Option<Vec<(String, Vec<TagVal>)>> {
        use checker::TypeView as V;
        if objects.is_empty() {
            return None;
        }
        let parts: Vec<&Ty> = declared.iter().filter(|m| value_kind(m) == 7).collect();
        let first = parts.first()?;
        let owner = match first.inner() {
            Ty::Shape(i) | Ty::Iface(i) => crate::mir::FieldOwner::Shape(*i),
            Ty::Class(c) => crate::mir::FieldOwner::Class(c.clone()),
            _ => return None,
        };
        let candidates: Vec<String> = self
            .a
            .member_fields(&owner)
            .iter()
            .filter(|f| tag_literals(&f.ty).is_some())
            .map(|f| f.name.clone())
            .collect();
        let mut active: Vec<(String, Vec<TagVal>)> = Vec::new();
        'field: for field in candidates {
            let mut part_tags = Vec::with_capacity(parts.len());
            for p in &parts {
                let Some(tags) = self.tag_of(p, &field) else { continue 'field };
                part_tags.push(tags);
            }
            let mut values = Vec::new();
            for o in objects {
                let view = self.checked().checker.object_view(*o);
                let Some(p) = view.properties.iter().find(|p| p.name == field) else { continue 'field };
                let leaves = match self.checked().checker.view(p.t) {
                    V::Union(ms) => ms,
                    _ => vec![p.t],
                };
                for l in leaves {
                    match self.checked().checker.view(l) {
                        V::StringLiteral(v) => values.push(TagVal::Str(v)),
                        V::NumberLiteral(n) if n.fract() == 0.0 && n.abs() < 9.0e15 => values.push(TagVal::Num(n as i64)),
                        V::BooleanLiteral(b) => values.push(TagVal::Bool(b)),
                        _ => continue 'field,
                    }
                }
            }
            // Require the field to partition the union: at least one layout is
            // excluded and at least one survives. This skips shared constant
            // fields (e.g. `code: "invalid_format"`) that would mask the real
            // discriminant, and lets `narrow_to` fall through to structural
            // matching when no tag field narrowed the union.
            let keeps_some = part_tags.iter().any(|pt| pt.iter().any(|v| values.contains(v)));
            let excludes_some = part_tags.iter().any(|pt| !pt.iter().any(|v| values.contains(v)));
            if keeps_some && excludes_some {
                active.push((field, values));
            }
        }
        (!active.is_empty()).then_some(active)
    }
}

impl<'a> Infer<'a> {
    /// A held type as the check stage's type, where it has one: what infer
    /// knows that the platform's declarations do not say.
    fn raise(&mut self, t: &Ty) -> Option<checker::TypeId> {
        let checked = self.checked();
        if let Some(&(r, stand_in)) = checked.raised.get(t) {
            checked.opaque |= stand_in;
            return Some(r);
        }
        let before = std::mem::replace(&mut self.checked().opaque, false);
        let before_transient = std::mem::replace(&mut self.checked().transient, false);
        let r = self.raise_uncached(t);
        let checked = self.checked();
        let stand_in = checked.opaque;
        let transient = checked.transient;
        checked.opaque |= before;
        checked.transient |= before_transient;
        let r = r?;
        if !transient {
            checked.raised.insert(t.clone(), (r, stand_in));
        } else {
            checked.raised.remove(t);
        }
        Some(r)
    }

    fn raise_uncached(&mut self, t: &Ty) -> Option<checker::TypeId> {
        if let Ty::Sum(i) = t
            && self.a.cell_sum == Some(*i)
        {
            let tid = self.checked().checker.json_cell_type();
            self.checked().standing.insert(Ty::Sum(*i), tid);
            self.checked().standing_for.insert(tid, Ty::Sum(*i));
            return Some(tid);
        }
        // A union that holds itself, `Json` as an array of `Json`, has no
        // type the check stage can be handed without an alias to name it.
        if matches!(t, Ty::Sum(_) | Ty::Union(_)) {
            if self.checked().raising.contains(t) {
                self.checked().raise_cycle = true;
                return None;
            }
            let prev_cycle = std::mem::replace(&mut self.checked().raise_cycle, false);
            self.checked().raising.push(t.clone());
            let r = self.raise_one(t);
            self.checked().raising.pop();
            let hit_cycle = self.checked().raise_cycle;
            self.checked().raise_cycle = prev_cycle || hit_cycle;
            if r.is_none() && hit_cycle && matches!(t, Ty::Sum(_)) {
                let s = if let Some(s) = self.checked().standing.get(t).copied() {
                    s
                } else {
                    let s = self.checked().checker.new_object();
                    let checked = self.checked();
                    checked.standing.insert(t.clone(), s);
                    checked.standing_for.insert(s, t.clone());
                    s
                };
                self.checked().opaque = true;
                return Some(s);
            }
            return r;
        }
        self.raise_one(t)
    }

    fn raise_one(&mut self, t: &Ty) -> Option<checker::TypeId> {
        // A plain or generic `interface` raises directly to the check stage's
        // own declaration + type arguments even while its own fields are still
        // being populated (e.g. `Effect<A, E, R>` resolving `[Symbol.iterator]`
        // -> `EffectIterator<Effect<A, E, R>>` -> `Success<Effect<A, E, R>>`),
        // preserving symbol properties, overloaded inherited methods, and
        // nominal/guard identity.
        let decl_shape = match t {
            Ty::Shape(i) | Ty::Iface(i) => Some(*i),
            Ty::Fn(f) => f.properties,
            _ => None,
        };
        if let Some(i) = decl_shape
            && !self.checked().raising.contains(t)
            && let Some((unit, node, args)) = self.shape_declaration(i)
            && let Some(file) = self.checked().file_of.get(unit as usize).copied().flatten()
        {
            self.checked().raising.push(t.clone());
            let raised_args = args.iter().map(|a| self.raise(a)).collect::<Option<Vec<_>>>();
            self.checked().raising.pop();
            if let Some(raised_args) = raised_args
                && let Some(tid) = self.checked().checker.class_instance_type(file, node, raised_args)
            {
                self.checked().standing_for.insert(tid, t.clone());
                return Some(tid);
            }
        }
        let c = &mut self.checked().checker;
        let intrinsic = |c: &checker::Checker<'_>, n: &str| c.intrinsic_type(n);
        Some(match t {
            Ty::Str => intrinsic(c, "string")?,
            Ty::Num => intrinsic(c, "number")?,
            Ty::Bool => intrinsic(c, "boolean")?,
            Ty::BigInt => intrinsic(c, "bigint")?,
            Ty::Symbol => intrinsic(c, "symbol")?,
            Ty::Null => intrinsic(c, "null")?,
            Ty::Undef => intrinsic(c, "undefined")?,
            // `void` and not the `undefined` it holds: a `() => Promise<void>`
            // raised as `Promise<undefined>` lowered back as a second type,
            // and Hono's `Next` was then two handler unions no router held.
            Ty::Void => intrinsic(c, "void")?,
            Ty::Unknown => intrinsic(c, "unknown")?,
            Ty::Any => intrinsic(c, "any")?,
            Ty::Never => intrinsic(c, "never")?,
            Ty::StrLit(v) => c.string_literal_type(v),
            Ty::StrSet(vs) => {
                let ts: Vec<_> = vs.iter().map(|v| c.string_literal_type(v)).collect();
                c.union_of(&ts)
            }
            Ty::NumSet(vs) => {
                let ts: Vec<_> = vs.iter().map(|v| c.number_literal_type(*v as f64)).collect();
                c.union_of(&ts)
            }
            Ty::BoolLit(b) => c.boolean_literal_type(*b),
            Ty::Opt(inner, n) => {
                let inner = self.raise(inner)?;
                let c = &mut self.checked().checker;
                let mut parts = vec![inner];
                if n.null {
                    parts.push(c.intrinsic_type("null")?);
                }
                if n.undef {
                    parts.push(c.intrinsic_type("undefined")?);
                }
                c.union_of(&parts)
            }
            Ty::Sum(i) => {
                let members = self.a.sums[*i as usize].members.clone();
                let mut parts = Vec::with_capacity(members.len());
                for m in &members {
                    parts.push(self.raise(m)?);
                }
                self.checked().checker.union_of(&parts)
            }
            Ty::Fn(f) => {
                let f = Arc::clone(f);
                let mut params = Vec::with_capacity(f.params.len());
                for p in &f.params {
                    let t = match self.raise(p) {
                        Some(t) => t,
                        None => self.checked().checker.intrinsic_type("unknown")?,
                    };
                    params.push(t);
                }
                let ret = match self.raise(&f.ret) {
                    Some(t) => t,
                    None => self.checked().checker.intrinsic_type("unknown")?,
                };
                let fn_tid = self.checked().checker.function_type(&params, f.min_args, f.rest, ret, f.construct);
                if let Some(prop_shape) = f.properties
                    && !self.a.member_fields(&crate::mir::FieldOwner::Shape(prop_shape)).is_empty()
                    && !self.checked().raising.contains(t)
                {
                    self.checked().raising.push(t.clone());
                    let props_tid = self.raise(&Ty::Shape(prop_shape));
                    self.checked().raising.pop();
                    if let Some(props_tid) = props_tid {
                        return Some(self.checked().checker.get_intersection_type(&[fn_tid, props_tid], None));
                    }
                }
                fn_tid
            }
            Ty::Union(u) => {
                if let Some(((unit, name), _)) = self.alias_unions.iter().find(|(_, id)| **id == *u) {
                    let (unit, name) = (*unit, name.clone());
                    let has_nullish = matches!(
                        self.aliases[unit as usize].get(&name),
                        Some((_, oxc_ast::ast::TSType::TSUnionType(ut)))
                            if ut.types.iter().any(|m| matches!(
                                m,
                                oxc_ast::ast::TSType::TSNullKeyword(_)
                                    | oxc_ast::ast::TSType::TSUndefinedKeyword(_)
                            ))
                    );
                    if !has_nullish
                        && let Some(file) = self.checked().file_of.get(unit as usize).copied().flatten()
                        && let Some(node) = find_type_decl_node(&self.graph.unit(unit).program.body, "", &name, true)
                        && let Some(tid) = self.checked().checker.class_instance_type(file, node, Vec::new())
                    {
                        self.checked().standing.insert(Ty::Union(*u), tid);
                        self.checked().standing_for.insert(tid, Ty::Union(*u));
                        return Some(tid);
                    }
                }
                let owners: Vec<crate::mir::FieldOwner> = self.a.unions.get(*u as usize)?.members.iter().map(|(_, o)| o.clone()).collect();
                let mut parts = Vec::with_capacity(owners.len());
                for o in owners {
                    let m = match o {
                        crate::mir::FieldOwner::Shape(i) => Ty::Shape(i),
                        crate::mir::FieldOwner::Class(c) => Ty::Class(c),
                        _ => return None,
                    };
                    parts.push(self.raise(&m)?);
                }
                self.checked().checker.union_of(&parts)
            }
            Ty::Array(e) => {
                let e = self.raise(e)?;
                self.checked().checker.array_of(e)
            }
            Ty::ArrayMin(inner, min) => {
                if *min > 0
                    && let Ty::Array(e) = inner.inner()
                {
                    let elem = self.raise(e)?;
                    let elems = vec![(elem, false); *min];
                    self.checked().checker.open_tuple_of(&elems, elem)
                } else {
                    self.raise(inner)?
                }
            }
            Ty::OpenTuple(ot) => {
                let ot = Arc::clone(ot);
                let mut head = Vec::with_capacity(ot.head.len());
                for (i, h) in ot.head.iter().enumerate() {
                    head.push((self.raise(h)?, ot.head.is_optional(i)));
                }
                if ot.rest == Ty::Never {
                    self.checked().checker.tuple_of(&head)
                } else if head.is_empty() {
                    let rest = self.raise(&ot.rest)?;
                    self.checked().checker.array_of(rest)
                } else {
                    let rest = self.raise(&ot.rest)?;
                    self.checked().checker.open_tuple_of(&head, rest)
                }
            }
            Ty::Dict(v) => {
                let v = self.raise(v)?;
                self.checked().checker.string_record_of(v)
            }
            Ty::TypedArray(p) => c.global_type_of(p.name(), Vec::new())?,
            Ty::ArrayBuffer => c.global_type_of("ArrayBuffer", Vec::new())?,
            Ty::SharedArrayBuffer => c.global_type_of("SharedArrayBuffer", Vec::new())?,
            Ty::DataView => c.global_type_of("DataView", Vec::new())?,
            Ty::Date => c.global_type_of("Date", Vec::new())?,
            Ty::RegExp => c.global_type_of("RegExp", Vec::new())?,
            Ty::TemplateStrings => c.global_type_of("TemplateStringsArray", Vec::new())?,
            Ty::Blob => c.global_type_of("Blob", Vec::new())?,
            Ty::File => c.global_type_of("File", Vec::new())?,
            Ty::Url => c.global_type_of("URL", Vec::new())?,
            Ty::Headers => c.global_type_of("Headers", Vec::new())?,
            Ty::Request => c.global_type_of("Request", Vec::new())?,
            Ty::Response => c.global_type_of("Response", Vec::new())?,
            Ty::Promise(v) => {
                let v = self.raise(v)?;
                self.checked().checker.global_type_of("Promise", vec![v])?
            }
            Ty::Map(k, v) => {
                let k = self.raise(k)?;
                let v = self.raise(v)?;
                self.checked().checker.global_type_of("Map", vec![k, v])?
            }
            Ty::Set(v) => {
                let v = self.raise(v)?;
                self.checked().checker.global_type_of("Set", vec![v])?
            }
            Ty::Gen(v, ..) => {
                let v = self.raise(v)?;
                self.checked()
                    .checker
                    .global_type_of("Generator", vec![v])
                    .or_else(|| self.checked().checker.global_type_of("Iterable", vec![v]))?
            }
            Ty::Iter(v) => {
                let v = self.raise(v)?;
                self.checked()
                    .checker
                    .global_type_of("IterableIterator", vec![v])
                    .or_else(|| self.checked().checker.global_type_of("Iterable", vec![v]))?
            }
            Ty::AsyncGen(v) => {
                let v = self.raise(v)?;
                self.checked().checker.global_type_of("AsyncGenerator", vec![v])?
            }
            // `{}` is the check stage's "anything not nullish", which a
            // layout with no fields is not.
            Ty::Tuple(items) => {
                let items = items.clone();
                let mut elements = Vec::with_capacity(items.len());
                for (i, item) in items.iter().enumerate() {
                    elements.push((self.raise(item)?, items.is_optional(i)));
                }
                self.checked().checker.tuple_of(&elements)
            }
            Ty::Class(key) if let Some((unit, node, args)) = self.a.class_declarations.get(key).cloned() => {
                if self.checked().raising.contains(t) {
                    return None;
                }
                let file = self.checked().file_of.get(unit as usize).copied().flatten()?;
                self.checked().raising.push(t.clone());
                let raised_args = args.iter().map(|a| self.raise(a)).collect::<Option<Vec<_>>>();
                self.checked().raising.pop();
                let raised_args = raised_args?;
                let tid = self
                    .checked()
                    .checker
                    .class_instance_type(file, node, raised_args.clone())
                    .or_else(|| {
                        let companion = self.companion_interface_node(unit, node)?;
                        self.checked().checker.class_instance_type(file, companion, raised_args)
                    })?;
                self.checked().standing.insert(t.clone(), tid);
                self.checked().standing_for.insert(tid, t.clone());
                tid
            }
            Ty::Shape(_) | Ty::Iface(_) | Ty::Indexed { .. }
                if matches!(
                    t.inner(),
                    Ty::Shape(i) | Ty::Iface(i)
                        if !self.a.member_fields(&crate::mir::FieldOwner::Shape(*i)).is_empty()
                ) =>
            {
                let i = match t.inner() {
                    Ty::Shape(i) | Ty::Iface(i) => *i,
                    _ => unreachable!(),
                };
                let pending = self.interface_pending(i)
                    || self.active_generic_shapes.iter().any(|(_, _, idx)| *idx == i)
                    || self.deferred_joins.iter().any(|j| j.at == i);
                if pending {
                    self.checked().transient = true;
                    self.base_unfilled = true;
                }
                if let Some(s) = self.checked().standing.get(t) {
                    return Some(*s);
                }
                // A layout is its fields, so a test on one of them, a tag or
                // an `in`, narrows it as it would the object type spelled.
                let s = self.checked().checker.new_object();
                self.checked().standing.insert(t.clone(), s);
                self.checked().standing_for.insert(s, t.clone());
                let fields = self.a.member_fields(&crate::mir::FieldOwner::Shape(i)).to_vec();
                let mut properties = Vec::with_capacity(fields.len());
                for f in fields {
                    let ft = match self.raise(&f.ty) {
                        Some(ft) => ft,
                        None => self.checked().checker.intrinsic_type("unknown")?,
                    };
                    let pname = self.raise_property_name(&f.name);
                    properties.push((pname, ft, f.optional));
                }
                self.checked().checker.set_object_properties(s, &properties);
                if self.checked().transient {
                    self.checked().standing.remove(t);
                    self.checked().standing_for.remove(&s);
                }
                s
            }
            // A platform type the declarations name, `MessagePort` or a
            // synthesised `Error`, is the one they declare. A program's own
            // class may share a name with one and is not it.
            t if value_kind(t) == 7
                && !matches!(t, Ty::Fn(_) | Ty::Shape(_) | Ty::Iface(_))
                && (!matches!(t, Ty::Class(_)) || matches!(t, Ty::Class(c) if self.a.synth_errors.iter().any(|e| e.as_str() == c.as_str())))
                && let Some(g) = { let name = t.to_string(); self.checked().checker.global_type_of(&name, Vec::new()) } =>
            {
                g
            }
            // A builtin with no declaration of its own is what a library
            // declaring one writes: a brand keyed by a symbol no program can
            // name, beside the members its surface declares. An `in` test
            // then reads it as it would the interface written out:
            // `"identifier" in h` over a `JsValue` and an init dictionary is
            // the dictionary.
            t if crate::ty::builtin(t).is_some() => {
                if let Some(s) = self.checked().standing.get(t) {
                    return Some(*s);
                }
                let unknown = self.checked().checker.intrinsic_type("unknown")?;
                let mut properties: Vec<(String, checker::TypeId, bool)> = vec![(format!("__@{t}@host"), unknown, false)];
                for surface in crate::api::surfaces_for(t) {
                    for m in crate::api::members_of(surface) {
                        if !properties.iter().any(|p| p.0 == m.name) {
                            properties.push((m.name.to_string(), unknown, false));
                        }
                    }
                }
                let checked = self.checked();
                let s = checked.checker.new_object();
                checked.standing.insert(t.clone(), s);
                checked.standing_for.insert(s, t.clone());
                checked.checker.set_object_properties(s, &properties);
                s
            }
            t if value_kind(t) == 7 && !matches!(t, Ty::Fn(_)) => {
                let pending = matches!(
                    t.inner(),
                    Ty::Shape(i) | Ty::Iface(i)
                        if self.interface_pending(*i)
                            || self.active_generic_shapes.iter().any(|(_, _, idx)| idx == i)
                            || self.deferred_joins.iter().any(|j| j.at == *i)
                );
                if pending {
                    self.base_unfilled = true;
                }
                let checked = self.checked();
                checked.opaque = true;
                if pending {
                    checked.transient = true;
                }
                if !pending && let Some(s) = checked.standing.get(t) {
                    return Some(*s);
                }
                // Open to any key, so an `in` test keeps it where the
                // layout's own fields are not something the check stage sees.
                let unknown = checked.checker.intrinsic_type("unknown")?;
                let s = checked.checker.string_record_of(unknown);
                // Do not cache pending unfilled shapes/interfaces in `standing`:
                // they will gain their fields later in declaration collection.
                if !pending {
                    checked.standing.insert(t.clone(), s);
                }
                checked.standing_for.insert(s, t.clone());
                s
            }
            _ => return None,
        })
    }
}

/// A literal value carried by a discriminant or layout field.
#[derive(PartialEq, Eq)]
enum TagVal {
    Str(String),
    Num(i64),
    Bool(bool),
}

fn tag_literals(t: &Ty) -> Option<Vec<TagVal>> {
    match t {
        Ty::StrLit(v) => Some(vec![TagVal::Str(v.clone())]),
        Ty::StrSet(vs) if !vs.is_empty() => Some(vs.iter().cloned().map(TagVal::Str).collect()),
        Ty::NumSet(ns) if !ns.is_empty() => Some(ns.iter().copied().map(TagVal::Num).collect()),
        Ty::BoolLit(b) => Some(vec![TagVal::Bool(*b)]),
        _ => None,
    }
}

/// The parts of a narrowed type, by kind.
#[derive(Default)]
struct Left {
    null: bool,
    undef: bool,
    /// One bit per `value_kind` the check stage left whole.
    kinds: u8,
    strs: Vec<String>,
    nums: Vec<i64>,
    bools: Vec<bool>,
    objects: Vec<checker::TypeId>,
}

/// Builtin `Intl.*` interface names from the TypeScript lib files, where
/// `TypeView::Reference` carries either the bare interface name inside
/// `declare namespace Intl` or the qualified `Intl.*` spelling.
fn lower_intl_builtin(name: &str) -> Option<Ty> {
    let bare = name.strip_prefix("Intl.").unwrap_or(name);
    Some(match bare {
        "DateTimeFormat" => Ty::DateTimeFormat,
        "NumberFormat" => Ty::NumberFormat,
        "Collator" => Ty::Collator,
        "PluralRules" => Ty::PluralRules,
        "ListFormat" => Ty::ListFormat,
        "RelativeTimeFormat" => Ty::RelativeFormat,
        "DisplayNames" => Ty::DisplayNames,
        "DurationFormat" => Ty::DurationFormat,
        "Locale" => Ty::Locale,
        _ => return None,
    })
}

/// The kind of value a part of a type is, which is what narrowing tells
/// parts of one declared type apart by.
fn value_kind(t: &Ty) -> u8 {
    match t {
        Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) => 1,
        Ty::Num | Ty::NumSet(_) => 2,
        Ty::Bool | Ty::BoolLit(_) => 3,
        Ty::BigInt => 4,
        Ty::Symbol | Ty::UniqueSym(_) => 5,
        Ty::Null | Ty::Undef | Ty::Void => 6,
        _ => 7,
    }
}

impl<'a> Infer<'a> {
    /// For a `ClassExpression` bound to `const Name: new (...) => Name = class ...`,
    /// locate the companion `interface Name` declaration in `unit`.
    fn companion_interface_node(&self, unit: FileId, node: NodeId) -> Option<NodeId> {
        let u = self.graph.unit(unit);
        let local = u.local_node_id(node)?;
        let nodes = u.semantic.nodes();
        if !matches!(
            nodes.kind(local),
            oxc_ast::AstKind::Class(c) if c.r#type == oxc_ast::ast::ClassType::ClassExpression
        ) {
            return None;
        }
        let declarator = nodes
            .ancestor_ids(local)
            .find(|&n| !matches!(nodes.kind(n), oxc_ast::AstKind::ParenthesizedExpression(_)))?;
        let oxc_ast::AstKind::VariableDeclarator(d) = nodes.kind(declarator) else {
            return None;
        };
        let annotation = d.type_annotation.as_ref()?;
        let oxc_ast::ast::TSType::TSConstructorType(ctor) = &annotation.type_annotation else {
            return None;
        };
        let oxc_ast::ast::TSType::TSTypeReference(r) = &ctor.return_type.type_annotation else {
            return None;
        };
        let oxc_ast::ast::TSTypeName::IdentifierReference(id) = &r.type_name else {
            return None;
        };
        let name = id.name.as_str();
        if !self.constructs_named_decl(unit, node, name) {
            return None;
        }
        self.class_ifaces[unit as usize]
            .get(name)
            .map(|iface| iface.node_id())
            .or_else(|| find_type_decl_node(&u.program.body, "", name, false))
    }
}

fn find_namespace_decl_node(
    ns: &oxc_ast::ast::TSNamespaceDeclaration<'_>,
    prefix: &str,
    target: &str,
    want_alias: bool,
) -> Option<NodeId> {
    let inside = format!("{prefix}{}.", ns.id.name);
    match &ns.body {
        oxc_ast::ast::TSNamespaceDeclarationBody::TSModuleBlock(block) => {
            find_type_decl_node(&block.body, &inside, target, want_alias)
        }
        oxc_ast::ast::TSNamespaceDeclarationBody::TSNamespaceDeclaration(inner) => {
            find_namespace_decl_node(inner, &inside, target, want_alias)
        }
    }
}

fn find_type_decl_node(
    stmts: &[oxc_ast::ast::Statement<'_>],
    prefix: &str,
    target: &str,
    want_alias: bool,
) -> Option<NodeId> {
    use oxc_ast::ast::{Declaration, ExportDefaultDeclarationKind, Statement};
    for stmt in stmts {
        match stmt {
            Statement::TSTypeAliasDeclaration(d) if want_alias => {
                if format!("{prefix}{}", d.id.name) == target {
                    return Some(d.node_id());
                }
            }
            Statement::TSInterfaceDeclaration(d) if !want_alias => {
                if format!("{prefix}{}", d.id.name) == target {
                    return Some(d.node_id());
                }
            }
            Statement::TSNamespaceDeclaration(ns) => {
                if let Some(id) = find_namespace_decl_node(ns, prefix, target, want_alias) {
                    return Some(id);
                }
            }
            Statement::ExportDeclaration(e) => match &e.declaration {
                Declaration::TSTypeAliasDeclaration(d) if want_alias => {
                    if format!("{prefix}{}", d.id.name) == target {
                        return Some(d.node_id());
                    }
                }
                Declaration::TSInterfaceDeclaration(d) if !want_alias => {
                    if format!("{prefix}{}", d.id.name) == target {
                        return Some(d.node_id());
                    }
                }
                Declaration::TSNamespaceDeclaration(ns) => {
                    if let Some(id) = find_namespace_decl_node(ns, prefix, target, want_alias) {
                        return Some(id);
                    }
                }
                _ => {}
            },
            Statement::ExportDefaultDeclaration(e) if !want_alias => {
                if let ExportDefaultDeclarationKind::TSInterfaceDeclaration(d) = &e.declaration
                    && format!("{prefix}{}", d.id.name) == target
                {
                    return Some(d.node_id());
                }
            }
            _ => {}
        }
    }
    None
}
