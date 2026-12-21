//! Declarations, collected dependency-first so that by the time a file's
//! imports are bound the file they name has had its own collected.
//!
//! Imports,
//! enums, types, classes, functions and exports, in that order.

use std::sync::Arc;
use rustc_hash::{FxHashMap as HashMap, FxHashSet as HashSet};
use oxc_syntax::number::ToJsString;
use super::*;
use super::ALIAS_DEPTH;

#[derive(Default)]
pub(super) struct TupleBuilder {
    pub(super) head: crate::ty::TupleTy,
    pub(super) variadic_elems: Vec<Ty>,
    pub(super) tail: Vec<(Ty, bool)>,
    pub(super) min_len: usize,
    pub(super) open: bool,
}

impl TupleBuilder {
    pub(super) fn push(&mut self, ty: Ty, optional: bool) {
        if self.open {
            if !optional {
                self.min_len += 1;
            }
            self.tail.push((ty, optional));
        } else {
            self.head.push(ty, optional);
        }
    }
}

#[derive(Default)]
pub(super) struct LayoutOptions {
    pub(super) iface: bool,
    pub(super) null_proto: bool,
    pub(super) cells: Vec<crate::infer::Cell>,
    pub(super) brands: Vec<Ty>,
    pub(super) ordered: bool,
    pub(super) index_value: Option<Ty>,
    /// The fields come from a type the program wrote rather than from a value
    /// it made, so their order is a declaration's.
    pub(super) spelled: bool,
}

/// Borrowed property metadata; materialize a type only when a projection keeps it.
enum ProjectionMember<'a> {
    Field(&'a Field),
    Method(&'a FnSig),
    Getter(&'a FnSig),
    Setter(&'a FnSig),
}

impl ProjectionMember<'_> {
    fn type_and_repr(self) -> (Ty, Repr) {
        match self {
            Self::Field(field) => (field.ty.clone(), field.repr),
            Self::Method(sig) => {
                let mut f = sig.as_value();
                for p in &mut f.params {
                    if *p == Ty::Error {
                        *p = Ty::Any;
                    }
                }
                if f.ret == Ty::Error {
                    f.ret = Ty::Any;
                }
                (Ty::Fn(Arc::new(f)), Repr::F64)
            }
            Self::Getter(sig) => (sig.ret.clone(), sig.ret_repr),
            Self::Setter(sig) => (sig.params.first().cloned().unwrap_or(Ty::Undef), Repr::F64),
        }
    }

    fn materialize(self, name: &str) -> Field {
        let optional = matches!(&self, Self::Field(field) if field.optional);
        let (ty, repr) = self.type_and_repr();
        Field { optional, name: name.to_string(), ty, repr }
    }
}

/// Declarations flattened by one namespace walk. Namespace identities are
/// retained even when empty, because an empty inner namespace still shadows.
#[derive(Default)]
struct ScopedDeclarations<'a> {
    types: Vec<(String, &'a Statement<'a>)>,
    classes: Vec<(&'a Class<'a>, String)>,
    namespaces: Vec<String>,
}

/// A numeric literal type's value, where it is a whole number a `double` holds
/// exactly. Anything else is refused where it is written.
pub(super) fn whole(v: f64) -> Option<i64> {
    if v.fract() != 0.0 || !v.is_finite() || v.abs() > 9007199254740992.0 {
        return None;
    }
    Some(v as i64)
}

impl<'a> Infer<'a> {
    /// What a specifier in the file being walked names. The loader already
    /// resolved and reported it, so a miss here is a specifier that failed to
    /// resolve and has an error against it already.
    pub(super) fn dep_of(&self, spec: &str) -> Option<Dep> {
        self.graph.unit(self.file).dep(spec)
    }


    /// Binds every name an `import` brings into this file. A name that comes
    /// from another source file is bound to the exporting file's declaration,
    /// so the two are one thing rather than two that have to agree.
    pub(super) fn collect_imports(&mut self, body: &'a [Statement<'a>]) {
        self.collect_imports_in(body);
        self.bind_globals();
    }

    /// Binds the globals this file reaches whose library exports a binding of
    /// the global's own name.
    ///
    /// The loader made each of those a dependency because the name is
    /// unresolved here, and there is no `import` to hang the binding on. A
    /// global that exports nothing under its name stays a namespace, which is
    /// `Temporal`: `Temporal.Instant` is the module's export and the name
    /// itself is not a value. One that does export it is the value, which is
    /// what the WebGPU globals are, so `GPUBufferUsage.STORAGE` reads a
    /// property of an object and `x instanceof GPUValidationError` names a
    /// class.
    fn bind_globals(&mut self) {
        let globals: Vec<(String, FileId)> = self.graph.unit(self.file).deps.iter()
            .filter_map(|(key, dep)| match (crate::api::global_library_named(key), dep) {
                (Some(name), Dep::File(f)) => Some((name.to_string(), *f)),
                _ => None,
            })
            .collect();
        for (name, from) in globals {
            let e = self.export_of(from, &name);
            if e.is_empty() {
                continue;
            }
            let file = self.file as usize;
            if let Some(k) = &e.func {
                self.a.fn_scope[file].insert(name.clone(), k.clone());
            }
            if let Some(g) = e.generic_fn.clone() {
                self.generic_fns[file].insert(name.clone(), g);
            }
            self.bind_export_type(file, &name, &e);
            if let Some(v) = e.var {
                self.a.global_values.insert((from, name), v);
            }
        }
    }

    /// The same walk, and it goes into blocks.
    ///
    /// `const m = await import("./impl.node.ts")` is the shape a cross-runtime
    /// program uses and it is never at the top level: it sits in the arm of a
    /// runtime check. Binding only the top level left `m` with no module
    /// behind it, which surfaced as the module's type having no property the
    /// program then read off it.
    ///
    /// Nested is safe because a binding is keyed on its `SymbolId`, which is
    /// already scope-correct: two blocks that each declare `m` are two symbols
    /// and get two entries.
    fn collect_imports_in(&mut self, body: &'a [Statement<'a>]) {
        for stmt in crate::loader::top_level(body).iter().filter_map(|t| t.as_stmt()) {
            match stmt {
                Statement::BlockStatement(b) => self.collect_imports_in(&b.body),
                Statement::IfStatement(i) => {
                    if let Statement::BlockStatement(b) = &i.consequent {
                        self.collect_imports_in(&b.body);
                    }
                    if let Some(Statement::BlockStatement(b)) = &i.alternate {
                        self.collect_imports_in(&b.body);
                    }
                    if let Some(alt @ Statement::IfStatement(_)) = &i.alternate {
                        self.collect_imports_in(std::slice::from_ref(alt));
                    }
                }
                Statement::TryStatement(t) => {
                    self.collect_imports_in(&t.block.body);
                    if let Some(h) = &t.handler {
                        self.collect_imports_in(&h.body.body);
                    }
                    if let Some(f) = &t.finalizer {
                        self.collect_imports_in(&f.body);
                    }
                }
                _ => {}
            }
            if let Statement::VariableDeclaration(v) = stmt {
                for d in &v.declarations {
                    let Some(init) = &d.init else { continue };
                    let Some(spec) = crate::loader::module_specifier(init) else { continue };
                    let Some(dep) = self.dep_of(spec) else { continue };
                    self.bind_module_pattern(&d.id, dep);
                }
                continue;
            }
            let Statement::ImportDeclaration(d) = stmt else { continue };
            let spec = d.source.value.as_str();
            let Some(dep) = self.dep_of(spec) else { continue };
            let Some(specs) = &d.specifiers else { continue };
            for sp in specs {
                match sp {
                    ImportDeclarationSpecifier::ImportSpecifier(is) => {
                        let name = export_name(&is.imported);
                        let local = is.local.name.as_str().to_string();
                        self.bind_import(dep, &name, &local, &is.local, is.span,
                            self.graph.unit(self.file).declaration || d.import_kind.is_type() || is.import_kind.is_type());
                    }
                    ImportDeclarationSpecifier::ImportDefaultSpecifier(ds) => {
                        let local = ds.local.name.as_str().to_string();
                        match dep {
                            // A node builtin has no default export; `import fs
                            // from "node:fs"` is what CommonJS interop means
                            // and it names the module itself.
                            Dep::Builtin(_) | Dep::AnyBuiltin => {
                                if let Some(sym) = self.binding_sym(&ds.local) {
                                    self.a.namespaces.insert(sym, dep);
                                }
                            }
                            // The same for one of node's modules that is a
                            // file under `lib/node/`, where the file declares
                            // no default of its own: `import net from
                            // "node:net"` is the module there too.
                            Dep::File(f)
                                if crate::api::libs::node_source(spec).is_some()
                                    && !self.exports[f as usize].contains_key("default") =>
                            {
                                if let Some(sym) = self.binding_sym(&ds.local) {
                                    self.a.namespaces.insert(sym, dep);
                                }
                            }
                            Dep::File(_) => {
                                self.bind_import(dep, "default", &local, &ds.local, ds.span,
                                    self.graph.unit(self.file).declaration || d.import_kind.is_type())
                            }
                            // The WebAssembly ESM integration gives a module
                            // no default export: what it has is its own
                            // exports and nothing else.
                            Dep::Wasm(_) => self
                                .err(ds.span, "a `.wasm` module has no default export"),
                            // node's `require` of an addon answers the exports
                            // object, which is the namespace rather than a
                            // member of it. `import * as m` is that, and
                            // spelling it `default` would give one addon two
                            // names for the same thing.
                            Dep::Napi(..) => self.err(
                                ds.span,
                                "a Node-API addon has no default export; reach its \
                                 surface with `import * as m from ...` or by name",
                            ),
                        }
                    }
                    ImportDeclarationSpecifier::ImportNamespaceSpecifier(ns) => {
                        if let Some(sym) = self.binding_sym(&ns.local) {
                            self.a.namespaces.insert(sym, dep);
                        }
                    }
                }
            }
        }
    }

    /// `const m = require("./m")` names the module; `const { a } = require(...)`
    /// names what it exports. Either way the binding is resolved here rather
    /// than being a value at run time.
    pub(super) fn bind_module_pattern(&mut self, pat: &'a BindingPattern<'a>, dep: Dep) {
        match pat {
            BindingPattern::BindingIdentifier(id) => {
                // `require("./x.json")` is the value, not a namespace over it.
                // A JSON module's whole surface is its default export, so the
                // CommonJS spelling names that rather than a module with one
                // property called `default`.
                if let Dep::File(f) = dep
                    && self.graph.unit(f).json
                {
                    let local = id.name.as_str().to_string();
                    self.bind_import(dep, "default", &local, id, id.span, false);
                    return;
                }
                if let Some(sym) = self.binding_sym(id) {
                    self.a.namespaces.insert(sym, dep);
                }
            }
            BindingPattern::ObjectPattern(o) => {
                if o.rest.is_some() {
                    self.err(o.span, "a rest element cannot name part of a module");
                }
                for p in &o.properties {
                    let Some(name) = prop_name(&p.key) else {
                        self.err(p.span, "a computed key cannot name an export");
                        continue;
                    };
                    let BindingPattern::BindingIdentifier(local) = &p.value else {
                        self.err(p.span, "only a plain name can bind an export here");
                        continue;
                    };
                    let l = local.name.as_str().to_string();
                    self.bind_import(dep, &name, &l, local, p.span, false);
                }
            }
            other => self.err(other.span(), "this form cannot name a module"),
        }
    }

    /// What a file exports under one name, read across the pair.
    ///
    /// A `.js` and the `.d.ts` beside it are one module in two halves: the
    /// code half exports the functions and the classes, and the declaration
    /// half is the only place the types are. An import naming either has to
    /// find it, so the value halves come from the file the specifier resolved
    /// to and the type halves fall back to `Unit::types`. A `.ts` types itself
    /// and has no other half, which is nearly every import in every program
    /// here.
    pub(super) fn export_of(&self, from: FileId, name: &str) -> Export<'a> {
        self.export_through(from, name, 0)
    }

    /// `export_of`, following a re-exported import to the file it came from.
    /// What the origin exports wins over what was copied when the re-export
    /// was recorded; the depth stops a pair of files re-exporting each other.
    fn export_through(&self, from: FileId, name: &str, depth: u32) -> Export<'a> {
        let mut e = self.exports[from as usize].get(name).cloned().unwrap_or_default();
        if let Some((origin, imported)) = e.via.clone()
            && depth < 32
        {
            let o = self.export_through(origin, &imported, depth + 1);
            if !o.is_empty() {
                let via = e.via.take();
                e = Export {
                    type_origin: o.type_origin.or(e.type_origin),
                    func: o.func.or(e.func),
                    class: o.class.or(e.class),
                    shape: o.shape.or(e.shape),
                    alias: o.alias.or(e.alias),
                    generic_alias: o.generic_alias.or(e.generic_alias),
                    generic_shape: o.generic_shape.or(e.generic_shape),
                    generic_fn: o.generic_fn.or(e.generic_fn),
                    generic_class: o.generic_class.or(e.generic_class),
                    type_ns: o.type_ns.or(e.type_ns),
                    var: o.var.or(e.var),
                    enumeration: o.enumeration.or(e.enumeration),
                    module: o.module.or(e.module),
                    via,
                };
            }
        }
        let Some(d) = self.graph.unit(from).types else { return e };
        let Some(t) = self.exports[d as usize].get(name) else { return e };
        if !e.has_type() { e.type_origin = t.type_origin.clone(); }
        e.shape = e.shape.or(t.shape);
        e.alias = e.alias.or(t.alias);
        e.generic_alias = e.generic_alias.or_else(|| t.generic_alias.clone());
        e.generic_shape = e.generic_shape.or(t.generic_shape);
        e.generic_class = e.generic_class.or_else(|| t.generic_class.clone());
        e.type_ns = e.type_ns.or_else(|| t.type_ns.clone());
        e.enumeration = e.enumeration.or_else(|| t.enumeration.clone());
        e
    }

    /// Binds one imported name into the importing file's scopes.
    pub(super) fn bind_import(
        &mut self,
        dep: Dep,
        name: &str,
        local: &str,
        binding: &BindingIdentifier<'a>,
        span: Span,
        type_only: bool,
    ) {
        if let Dep::Builtin(module) = dep
            && let Some(f) = self.overlay_member(module, name)
        {
            return self.bind_import(Dep::File(f), name, local, binding, span, type_only);
        }
        let from = match dep {
            Dep::Builtin(module) => {
                let reader = module == "tty" && name == "ReadStream";
                let resolved = crate::api::module_export(module, name);
                let (name, kind) = resolved.map_or((name, None), |(name, kind)| (name, Some(kind)));
                let is_class = matches!(kind, Some(crate::api::ModuleExport::Class));
                let nested = match kind {
                    Some(crate::api::ModuleExport::Namespace(nested)) => Some(nested),
                    _ => None,
                };
                if kind.is_none() && crate::api::module_type(module, name) {
                    if local != name {
                        let file = self.file as usize;
                        self.imported_type_origins[file].insert(local.to_string(), (self.file, name.to_string()));
                    }
                    return;
                }
                if kind.is_none() {
                    if type_only && let Some(declaration) = self.graph.unit(self.file)
                        .dep(&crate::loader::builtin_types_key(module)) {
                        self.bind_import(declaration, name, local, binding, span, true);
                        return;
                    }
                    // Named the way the program wrote it, which is an import
                    // and not a property read, and pointing at the module that
                    // does have it where one does: `Terminal` is in
                    // `ferrits:tui/widgets` and the raw terminal is
                    // `ferrits:tui`, which is the mistake that message used to
                    // report as "not supported".
                    let spec = |m: &str| {
                        if m.starts_with(crate::api::FERRITS_NS) {
                            m.to_string()
                        } else {
                            format!("node:{m}")
                        }
                    };
                    let elsewhere = crate::api::module_with_class(name)
                        .map(spec)
                        .or_else(|| crate::api::library_under(module));
                    // A class the module does export and this compiler has
                    // no surface for is a gap rather than a mistake in the
                    // program, and saying it is not exported would be a claim
                    // about node that is false: `ReadableStreamBYOBReader` is
                    // there and is not built here.
                    let msg = if crate::api::module_class(module, name) {
                        format!(
                            "`{name}` is exported by `{}` and is not built here",
                            spec(module)
                        )
                    } else {
                        match elsewhere {
                            Some(other) if other != spec(module) => format!(
                                "`{name}` is not exported by `{}`; `{other}` exports it",
                                spec(module)
                            ),
                            _ => format!("`{name}` is not exported by `{}`", spec(module)),
                        }
                    };
                    self.err(span, msg);
                }
                if let Some(nested) = nested {
                    if let Some(sym) = self.binding_sym(binding) {
                        self.a.ns_imports.insert(sym, nested.to_string());
                    }
                    return;
                }
                if is_class {
                    // The binding shadows the global of the same name, and
                    // nothing is bound to it, so a member read through it
                    // would find a symbol with no type. Naming it here is what
                    // sends the lookup to the surface the bare global reaches.
                    if let Some(sym) = self.binding_sym(binding) {
                        self.a.ns_imports.insert(sym, name.to_string());
                        if reader {
                            self.a.tty_readers.insert(sym);
                        }
                        if crate::api::builtin_type(module, name).is_some() {
                            self.a.class_imports.insert(sym, (module.to_string(), name.to_string()));
                        }
                    }
                    return;
                }
                if let Some(sym) = self.binding_sym(binding) {
                    self.a.imports.insert(sym, (module.to_string(), name.to_string()));
                }
                return;
            }
            Dep::Wasm(w) => {
                self.bind_wasm_import(w, name, local, span);
                return;
            }
            // No specifier names it: it is what a call answers.
            Dep::AnyBuiltin => {
                self.err(span, "which of node's modules this is is decided as the program runs, so nothing can be imported from it");
                return;
            }
            Dep::Napi(_, dts) => dts,
            Dep::File(f) => f,
        };
        if let Some((module, member)) = self.builtin_reexport(from, name) {
            return self.bind_import(Dep::Builtin(module), &member, local, binding, span, type_only);
        }
        let mut e = self.export_of(from, name);
        if type_only && e.type_ns.is_some() { e.var = None; }
        if e.is_empty() {
            let what = self.graph.unit(from).display();
            // A JSON module's whole surface is its default export, which is
            // what node gives it; a named import of one is a syntax error
            // there rather than a missing name, so say the rule.
            if self.graph.unit(from).json {
                self.err(
                    span,
                    format!("{what} is JSON, whose only export is the default one"),
                );
                return;
            }
            self.err(span, format!("`{name}` is not exported by {what}"));
            return;
        }
        // A declaration file asserts that something exists; it does not carry
        // the code. Trusting it for layout is how this segfaults on someone
        // else's package, so a value that crosses that boundary is an error
        // naming it rather than a call into nothing.
        //
        // Unless the code does exist and is an addon's. A `.node` file's
        // surface is only ever a declaration file, its build generated that
        // file from the same attributes it generated the addon from, and what
        // crosses is converted by Node-API's ABI rather than read at this
        // compiler's offsets. That is the one boundary where trusting a
        // declaration is trusting the thing that produced it.
        //
        // Or unless the program wrote `import type`, which is erased: a class
        // is a type as well as a value, so `import type { Stream }` from a
        // `.d.ts` was refused for the value half of a name the program had
        // already said it wanted no value of.
        //
        // Or unless the file doing the importing is a declaration file too,
        // which `code_files` skips for having no code in it: a name it binds
        // reaches no call and no layout, so the value never crosses anything.
        // `undici-types` naming `node:stream`'s `Duplex` in a hundred and six
        // signatures is that shape, and refusing there refused a program for
        // the types its dependency's dependency is written in. The boundary is
        // still checked, one file later, where a file with code in it imports
        // the name and something can be done with it.
        if e.is_value()
            && !type_only
            && self.graph.unit(from).declaration
            && !self.graph.unit(self.file).declaration
            && !self.a.napi_dts.contains_key(&from)
            && !self.graph.native_bindings.contains_key(&from)
        {
            let what = self.graph.unit(from).display();
            self.err(
                span,
                format!("`{name}` is declared in {what} but its implementation is not compiled"),
            );
            return;
        }
        // Whatever this declaration could not resolve, if it is one a
        // declaration file held. Reported here, which is the line the program
        // wrote rather than a line in somebody else's `node_modules`.
        self.reached(from, name, span);
        // An addon export whose signature the boundary cannot carry. Reported
        // here rather than where `declare_napi` found it, because this is the
        // line the program wrote and the one a reader can act on.
        if let Some(why) = e.func.as_ref().and_then(|k| self.a.napi_refused.get(k)).cloned() {
            self.err(span, why);
            return;
        }
        let file = self.file as usize;
        if let Some(k) = &e.func {
            self.a.fn_scope[file].insert(local.to_string(), k.clone());
        }
        self.bind_export_type(file, local, &e);
        if let Some(g) = e.generic_fn { self.generic_fns[file].insert(local.to_string(), g); }
        if let Some(m) = e.module
            && let Some(sym) = self.binding_sym(binding)
        {
            self.a.namespaces.insert(sym, m);
        }
        if let Some(v) = e.var
            && let Some(sym) = self.binding_sym(binding)
        {
            self.a.alias.insert(sym, v);
        }
    }

    /// Install a type view of an export for imports and qualified references.
    /// Value bindings are handled separately by the ordinary import path.
    fn bind_export_type(&mut self, file: usize, local: &str, e: &Export<'a>) -> bool {
        if let Some(origin) = &e.type_origin {
            self.imported_type_origins[file].insert(local.to_string(), origin.clone());
        }
        let mut found = false;
        if let Some(k) = &e.class {
            self.a.class_scope[file].insert(local.to_string(), k.clone());
            found = true;
        }
        if let Some(k) = &e.shape {
            self.shape_by_name[file].insert(local.to_string(), *k);
            found = true;
        }
        if let Some(k) = &e.alias {
            self.aliases[file].insert(local.to_string(), *k);
            found = true;
        }
        if let Some(k) = &e.generic_alias {
            self.generic_aliases[file].insert(local.to_string(), k.clone());
            found = true;
        }
        if let Some(k) = &e.generic_shape {
            self.generic_shapes[file].insert(local.to_string(), *k);
            found = true;
        }
        if let Some(k) = &e.generic_class {
            self.a.generic_class_decls[file].insert(local.to_string(), (k.file, k.decl.node_id()));
            self.generic_classes[file].insert(local.to_string(), k.clone());
            found = true;
        }
        if let Some(k) = &e.type_ns {
            self.type_ns[file].insert(local.to_string(), k.clone());
        }
        if let Some(k) = &e.enumeration {
            self.a.enum_scope[file].insert(local.to_string(), k.clone());
            found = true;
        }
        found
    }

    /// The half of `collect_exports` a file can answer before any import is
    /// bound: the names its own declarations introduce, which is every type
    /// name it has.
    ///
    /// A cycle closing through `import type` is allowed, and `order` resolves
    /// it by putting one file of the cycle ahead of a file it takes a type
    /// from. That edge then binds an import against a file nothing has looked
    /// at yet, which read as `X is not exported by Y` on every such pair:
    /// Hono's `context.ts`, `types.ts` and `request.ts` are three of them.
    /// Registering the whole graph's declared names first is what makes the
    /// edge resolvable, and it costs nothing, because none of the three passes
    /// feeding it reads another file.
    ///
    /// Silent by design. A name here whose declaration is a function or a
    /// variable has nothing yet and is not missing; `collect_exports` runs
    /// afterwards over the same statements and reports what is still absent.
    /// A re-export is left to it entirely, that one needing another file.
    pub(super) fn declare_exports(&mut self, body: &'a [Statement<'a>]) {
        for (local, exported, _) in self.declared_export_names(body) {
            let e = self.local_export(&local);
            if !e.is_empty() {
                let home = self.export_home();
                self.exports[home].insert(exported, e);
            }
        }
    }

    /// Export names shared by the declaration prepass and settled binding pass.
    /// An export assignment exposes its target and that target's namespace
    /// members, rather than unrelated declarations beside the target.
    fn declared_export_names(&mut self, body: &'a [Statement<'a>]) -> Vec<(String, String, Span)> {
        let mut out = Vec::new();
        for stmt in body {
            match stmt {
                Statement::ExportDeclaration(d) => {
                    out.extend(declared_names(&d.declaration).into_iter().map(|n| (n.clone(), n, d.span)));
                }
                Statement::ExportNamedDeclaration(d) => {
                    out.extend(d.specifiers.iter().map(|sp| (export_name(&sp.local), export_name(&sp.exported), sp.span)));
                }
                Statement::TSExportAssignment(d) if self.graph.unit(self.file).declaration => {
                    let Expression::Identifier(target) = d.expression.without_parentheses() else {
                        self.err(d.span, "a declaration export assignment needs a named target");
                        continue;
                    };
                    let target = target.name.as_str();
                    out.push((target.to_string(), "default".to_string(), d.span));
                    let prefix = format!("{target}.");
                    let declarations = Self::scoped_declarations(body);
                    let names = declarations.types.into_iter().map(|(name, _)| name)
                        .chain(declarations.classes.into_iter().map(|(_, name)| name))
                        .chain(declarations.namespaces);
                    for name in names {
                        if let Some(exported) = name.strip_prefix(&prefix).filter(|name| !name.contains('.')) {
                            out.push((name.clone(), exported.to_string(), d.span));
                        }
                    }
                }
                _ => {}
            }
        }
        out
    }

    /// Records what this file exports, for the files that import it. Runs
    /// after its own declarations are collected, and after the files it
    /// re-exports from, which dependency-first order guarantees.
    pub(super) fn collect_exports(&mut self, body: &'a [Statement<'a>]) {
        let file = self.export_home();
        for (local, exported, span) in self.declared_export_names(body) {
            // A builtin's member imported and exported again, the barrel
            // shape, is the same re-export `export { a } from "m"` is.
            if let Some(sym) = self.import_binding(&local)
                && let Some((m, member)) = self.a.imports.get(&sym).cloned()
                && let Some(m) = crate::api::MODULES.iter().find(|x| **x == m).copied()
                && crate::api::module_has(m, &member)
            {
                self.builtin_exports_mut(file).insert(exported.clone(), (m, member));
            }
            let e = self.local_export(&local);
            self.record_export(&exported, e, span, None);
        }
        for stmt in body {
            match stmt {
                // `export { a } from "./m"` never binds `a` here.
                Statement::ExportFromDeclaration(d) => {
                    let from = match self.dep_of(d.source.value.as_str()) {
                        Some(Dep::File(f)) => f,
                        Some(Dep::Builtin(m)) => {
                            for sp in &d.specifiers {
                                let local = export_name(&sp.local);
                                if !crate::api::module_has(m, &local) {
                                    self.err(sp.span, format!("`{local}` is not exported by `{m}`"));
                                    continue;
                                }
                                let exported = export_name(&sp.exported);
                                self.builtin_exports_mut(file).insert(exported, (m, local));
                            }
                            continue;
                        }
                        Some(Dep::AnyBuiltin) => {
                            self.err(d.span, "re-exporting a node builtin is not supported");
                            continue;
                        }
                        Some(Dep::Wasm(_)) => {
                            self.err(d.span, "re-exporting a `.wasm` module is not supported");
                            continue;
                        }
                        Some(Dep::Napi(_, dts)) => dts,
                        None => continue,
                    };
                    for sp in &d.specifiers {
                        let local = export_name(&sp.local);
                        let exported = export_name(&sp.exported);
                        let e = self.export_of(from, &local);
                        self.record_export(&exported, e, sp.span, Some(from));
                    }
                }
                Statement::ExportAllDeclaration(d) => {
                    let f = match self.dep_of(d.source.value.as_str()) {
                        Some(Dep::File(f)) => f,
                        Some(Dep::Builtin(m)) => {
                            match &d.exported {
                                Some(n) => {
                                    let name = export_name(n);
                                    let e = Export { module: Some(Dep::Builtin(m)), ..Default::default() };
                                    self.record_export(&name, e, d.span, None);
                                }
                                None => {
                                    if self.a.builtin_stars.len() <= file {
                                        self.a.builtin_stars.resize(file + 1, Vec::new());
                                    }
                                    if !self.a.builtin_stars[file].contains(&m) {
                                        self.a.builtin_stars[file].push(m);
                                    }
                                }
                            }
                            continue;
                        }
                        None => continue,
                        _ => {
                            self.err(d.span, "`export *` from this module is not supported");
                            continue;
                        }
                    };
                    match &d.exported {
                        Some(n) => {
                            let name = export_name(n);
                            let e = Export { module: Some(Dep::File(f)), ..Default::default() };
                            self.record_export(&name, e, d.span, None);
                        }
                        None => {
                            let all = self.exports[f as usize].clone();
                            for (k, v) in all {
                                // `export *` deliberately does not re-export a
                                // default, which is what the specification says.
                                if k != "default" {
                                    self.exports[file].entry(k).or_insert(v);
                                }
                            }
                        }
                    }
                }
                Statement::ExportDefaultDeclaration(d) => {
                    let name = match &d.declaration {
                        ExportDefaultDeclarationKind::FunctionDeclaration(f) => {
                            f.id.as_ref().map(|i| i.name.as_str().to_string())
                        }
                        ExportDefaultDeclarationKind::ClassDeclaration(c) => {
                            c.id.as_ref().map(|i| i.name.as_str().to_string())
                        }
                        ExportDefaultDeclarationKind::Identifier(i) => {
                            Some(i.name.as_str().to_string())
                        }
                        _ => None,
                    };
                    let Some(name) = name else {
                        self.err(
                            d.span,
                            "`export default` needs a name here: declare it and export the name",
                        );
                        continue;
                    };
                    let e = self.local_export(&name);
                    self.record_export("default", e, d.span, None);
                }
                _ => {}
            }
        }
        if self.a.cjs_units.contains(&self.file) {
            self.collect_cjs_exports(body);
        }
    }

    pub(super) fn record_export(&mut self, name: &str, e: Export<'a>, span: Span, from: Option<FileId>) {
        if e.is_empty() {
            match from {
                Some(f) => {
                    let what = self.graph.unit(f).display();
                    self.err(span, format!("`{name}` is not exported by {what}"));
                }
                None => self.err(span, format!("`{name}` is not declared in this file")),
            }
            return;
        }
        let home = self.export_home();
        self.exports[home].insert(name.to_string(), e);
    }

    /// Where a name this file exports is recorded, which is the file itself
    /// for all but one shape. A `declare module "x"` part records into the
    /// view instead, so an import of `x` finds every part's names through the
    /// one specifier; the part keeps its own scope, which is what the export's
    /// `type_origin` still points at.
    fn export_home(&self) -> usize {
        let unit = self.graph.unit(self.file);
        unit.ambient_parent.unwrap_or(self.file) as usize
    }

    /// True when a declarator is `const m = require(...)` or
    /// `const m = await import(...)`, which binds a module rather than a value.
    pub fn module_binding(&self, d: &VariableDeclarator<'_>) -> bool {
        d.init
            .as_ref()
            .and_then(crate::loader::module_specifier)
            .is_some_and(|s| self.dep_of(s).is_some())
    }

    /// What a name in this file names, gathered from every scope it could be
    /// in. A class is both a value and a type, so this is not a first match.
    pub(super) fn local_export(&mut self, name: &str) -> Export<'a> {
        let file = self.file as usize;
        // A variable declared here shadows a class of the same spelling, and
        // the class it shadows is a builtin: every file's scope has `Error`
        // in it, and `export const Error` is what `Schema.Error` is. Reading
        // the class here made `Schema.Error<Self>(id)` the constructor and
        // refused the call for not saying `new`.
        let shadowed = self
            .top_binding(name)
            .is_some_and(|s| !self.a.ctor_values.contains_key(&s));
        let mut e = Export {
            type_origin: None,
            func: self.a.fn_scope[file].get(name).cloned(),
            class: if shadowed { None } else { self.a.class_scope[file].get(name).cloned() },
            shape: self.shape_by_name[file].get(name).copied(),
            alias: self.aliases[file].get(name).copied(),
            generic_alias: self.generic_aliases[file].get(name).cloned(),
            generic_shape: self.generic_shapes[file].get(name).copied(),
            generic_fn: self.generic_fns[file].get(name).cloned(),
            generic_class: self.generic_classes[file].get(name).cloned(),
            type_ns: self.type_ns[file].get(name).cloned(),
            enumeration: self.a.enum_scope[file].get(name).cloned(),
            var: None,
            module: None,
            via: None,
        };
        if !shadowed {
            e.via = self.import_origin(name);
        }
        if e.has_type() {
            e.type_origin = Some(self.imported_type_origins[file].get(name).cloned()
                .unwrap_or_else(|| (self.file, name.to_string())));
        }
        if let Some(sym) = self.top_binding(name).or_else(|| self.import_binding(name)) {
            // Through whatever re-exported it, so a barrel's export names the
            // binding that has a global rather than the one in the middle.
            let sym = self.a.aliased(sym);
            if !self.a.js_enum_syms.contains(&sym) {
                e.var = Some(sym);
                // A binding another file reads has to be a module global; nothing
                // else gives that file a way to reach it.
                self.a.captured.insert(sym);
                self.a.is_global.insert(sym);
            }
        }
        e
    }

    /// The binding an import gave a name in the file being walked.
    ///
    /// `import { X } from "./y.ts"` and then `export { X }` re-exports what
    /// this file imported, which is what a barrel does and what `References.ts`
    /// does forty lines at a time. The name is not a declaration here, so
    /// `top_binding` answers nothing for it and the export read as a name the
    /// file does not declare. `a.alias` already points the local symbol at the
    /// one it was imported from, so the export is that symbol like any other.
    fn import_origin(&self, name: &str) -> Option<(FileId, String)> {
        let unit = self.graph.unit(self.file);
        for stmt in &unit.program.body {
            let Statement::ImportDeclaration(d) = stmt else { continue };
            let Some(specs) = &d.specifiers else { continue };
            for sp in specs {
                let (local, imported) = match sp {
                    ImportDeclarationSpecifier::ImportSpecifier(is) => (&is.local, export_name(&is.imported)),
                    ImportDeclarationSpecifier::ImportDefaultSpecifier(ds) => (&ds.local, "default".to_string()),
                    ImportDeclarationSpecifier::ImportNamespaceSpecifier(_) => continue,
                };
                if local.name != name {
                    continue;
                }
                return match self.dep_of(d.source.value.as_str()) {
                    Some(Dep::File(f)) => Some((f, imported)),
                    _ => None,
                };
            }
        }
        None
    }

    fn import_binding(&self, name: &str) -> Option<SymbolId> {
        let unit = self.graph.unit(self.file);
        for stmt in &unit.program.body {
            let Statement::ImportDeclaration(d) = stmt else { continue };
            let Some(specs) = &d.specifiers else { continue };
            for sp in specs {
                let local = match sp {
                    ImportDeclarationSpecifier::ImportSpecifier(is) => &is.local,
                    ImportDeclarationSpecifier::ImportDefaultSpecifier(ds) => &ds.local,
                    ImportDeclarationSpecifier::ImportNamespaceSpecifier(ns) => &ns.local,
                };
                if local.name == name {
                    return self.binding_sym(local);
                }
            }
        }
        None
    }

    /// The top-level binding a name has in the file being walked.
    fn top_binding(&self, name: &str) -> Option<SymbolId> {
        let unit = self.graph.unit(self.file);
        for stmt in crate::loader::top_level(&unit.program.body) {
            let Some(Statement::VariableDeclaration(d)) = stmt.as_stmt() else { continue };
            for decl in &d.declarations {
                if let BindingPattern::BindingIdentifier(id) = &decl.id
                    && id.name == name
                {
                    return self.binding_sym(id);
                }
            }
        }
        None
    }

    /// The class a `new` names, whether written directly or reached through a
    /// namespace import, which resolves at compile time to the same class.
    pub(super) fn new_target(&mut self, callee: &'a Expression<'a>, span: Span) -> Option<String> {
        match callee.without_parentheses() {
            Expression::Identifier(id) => {
                let local = id.name.as_str();
                if let Some(k) = self.class_key(local) {
                    return Some(k.clone());
                }
                // `import { Blob as B }`, where the class is the name the
                // module exports and the binding is the program's own. Without
                // this an aliased builtin class read as "unknown class `B`",
                // which is a program `tsc` accepts.
                if let Some(sym) = self.sym_of(id)
                    && let Some(exported) = self.a.ns_imports.get(&sym)
                    && crate::api::module_with_class(exported).is_some()
                {
                    return Some(exported.clone());
                }
                Some(local.to_string())
            }
            Expression::StaticMemberExpression(m) => {
                // `new globalThis.Error(...)`, `new globalThis.WebSocket(...)`, etc.
                // `globalThis` and `global` name the global object, so reaching a
                // global constructor through them resolves the bare global name
                // regardless of any local binding shadowing it.
                if let Expression::Identifier(g) = m.object.without_parentheses()
                    && matches!(g.name.as_str(), "globalThis" | "global")
                    && self.sym_of(g).is_none()
                {
                    let prop = m.property.name.as_str();
                    if crate::api::globalthis::NODE_GLOBALS.contains(&prop)
                        || crate::api::libs::global_name(prop).is_some()
                    {
                        return Some(prop.to_string());
                    }
                    self.err(span, format!("`{prop}` is not a class"));
                    return None;
                }
                // `new m.Name(...)` over a builtin module's class, before the
                // dotted lookup below reads `m.Name.prototype` as a surface
                // under that name.
                if let Some(Dep::Builtin(module)) = self.module_of(&m.object)
                    && crate::api::module_class(module, m.property.name.as_str())
                {
                    let name = match (module, m.property.name.as_str()) {
                        ("sqlite", "Statement") => "StatementSync",
                        (_, name) => name,
                    };
                    return Some(name.to_string());
                }
                // `new Intl.NumberFormat(...)` and `new globalThis.Intl.NumberFormat(...)`,
                // where the class is a surface the table holds under a dotted name.
                if let Some(ns) = self.namespace_of(&m.object) {
                    let dotted = format!("{ns}.{}", m.property.name);
                    if crate::api::has_surface(&dotted) && !matches!(self.module_of(&m.object), Some(Dep::File(_))) {
                        return Some(dotted);
                    }
                }
                // `new Intl.NumberFormat(...)`, where the class is a surface
                // the table holds under a dotted name rather than something a
                // module exports. What is not built under one is then the
                // table's own refusal, naming it.
                if let Expression::Identifier(ns) = &m.object {
                    let dotted = format!("{}.{}", ns.name, m.property.name);
                    // A namespace a file is answers with what the file
                    // exports, whatever the table holds under the same
                    // dotted name: `new net.Socket()` over `lib/node/net.ts`.
                    if crate::api::has_surface(&dotted) && !matches!(self.module_of(&m.object), Some(Dep::File(_))) {
                        return Some(dotted);
                    }
                    // Neither a surface the table holds nor a module anything
                    // imported, so there is nothing left to resolve it
                    // against. Said here rather than left to the builder,
                    // which is reached only where the typecheck found nothing
                    // at all: `new` answered `number` for one of these, so
                    // `new Intl.DurationFormat(...).format(d)` was told that a
                    // number has no `format` and never which construction the
                    // number came from.
                    if self.module_of(&m.object).is_none() {
                        self.err(span, crate::infer::call::no_such_class(&dotted));
                        return None;
                    }
                }
                let dep = self.module_of(&m.object)?;
                let prop = m.property.name.as_str().to_string();
                let f = match dep {
                    Dep::File(f) => {
                        if let Some((module, member)) = self.builtin_reexport(f, &prop) {
                            if crate::api::module_class(module, &member) {
                                return Some(member);
                            }
                            self.err(span, format!("`{prop}` is not a class"));
                            return None;
                        }
                        f
                    }
                    Dep::Builtin(module) => match crate::infer::overlay_member(&self.a, self.file, module, &prop) {
                        Some(f) => f,
                        None => {
                            self.err(span, format!("`{prop}` is not a class"));
                            return None;
                        }
                    },
                    _ => {
                        self.err(span, format!("`{prop}` is not a class"));
                        return None;
                    }
                };
                let e = self.exported(f, &prop, span)?;
                match e.class {
                    Some(k) => Some(k),
                    None => {
                        self.err(span, format!("`{prop}` is not a class"));
                        None
                    }
                }
            }
            _ => {
                self.err(span, "`new` needs a class name");
                None
            }
        }
    }

    /// The type of `ns.prop` where `ns` names a whole module. A node builtin
    /// answers from its table; a source file answers from its export list, so
    /// reaching through a namespace costs no more than importing by name.
    pub(super) fn module_member_ty(
        &mut self,
        dep: Dep,
        prop: &str,
        span: Span,
        node: NodeId,
    ) -> Ty {
        match dep {
            Dep::AnyBuiltin => {
                self.err(span, format!("which of node's modules this is is decided as the program runs, so `{prop}` cannot be read through it"));
                Ty::Error
            }
            Dep::Builtin(m) if let Some(f) = self.overlay_member(m, prop) => {
                self.module_member_ty(Dep::File(f), prop, span, node)
            }
            Dep::Builtin(m) => match crate::infer::port_property(&self.a, self.file, m, prop)
                .or_else(|| self.api_property_ty(m, prop))
                .or_else(|| crate::api::find(m, prop).and_then(|member| self.api_value_type(member, span)))
                // A namespace inside the module, held as a value the way the
                // module itself is: `process.report` tested before it is
                // called, or bound to a name, and `process.hrtime` whose
                // callable lowering has no value form while carrying the
                // `process.hrtime` nested surface (`bigint`). `process.memoryUsage`
                // still answers its `Fn` type from `api_value_type` above.
                .or_else(|| {
                    crate::api::nested_surface(m, prop)
                        .map(|ns| Ty::Module(Dep::Builtin(ns)))
                })
            {
                Some(t) => t,
                None => {
                    self.err(span, format!("`{m}.{prop}` is not supported"));
                    Ty::Error
                }
            },
            Dep::Wasm(w) => self.wasm_member_ty(w, prop, span),
            Dep::Napi(_, dts) => self.module_member_ty(Dep::File(dts), prop, span, node),
            Dep::File(f) if let Some((module, member)) = self.builtin_reexport(f, prop) => {
                self.module_member_ty(Dep::Builtin(module), &member, span, node)
            }
            Dep::File(f) => {
                self.reached(f, prop, span);
                let Some(e) = self.exported(f, prop, span) else { return Ty::Error };
                if let Some(v) = e.var {
                    self.ensure_const_type(v);
                    return self.a.var_ty.get(&v).cloned().unwrap_or(Ty::Num);
                }
                if let Some(k) = &e.func {
                    let sig = self.a.fns[k].clone();
                    return Ty::Fn(Arc::new(sig.as_value()));
                }
                // A generic one, which has no key in the export list: its
                // value is the body compiled at the widest each of its
                // parameters admits, the same erasure the annotation beside it
                // already gets. `export const fromOption: <A>(self:
                // Option<A>) => Array<A> = Option.toArray` is the shape.
                if let Some(g) = e.generic_fn.clone()
                    && let Some(t) = self.generic_as_value(&g, node, None)
                {
                    return t;
                }
                self.err(span, format!("`{prop}` has to be imported by name to be used here"));
                Ty::Error
            }
        }
    }

    pub(super) fn tc_module_call(
        &mut self,
        dep: Dep,
        prop: &str,
        c: &'a CallExpression<'a>,
        span: Span,
        hint: Option<&Ty>,
    ) -> Ty {
        if let Dep::File(file) = dep
            && let Some((module, member)) = self.builtin_reexport(file, prop)
        {
            return self.tc_module_call(Dep::Builtin(module), &member, c, span, hint);
        }
        if let Dep::Builtin(m) = dep
            && let Some(f) = self.overlay_member(m, prop)
        {
            return self.tc_module_call(Dep::File(f), prop, c, span, hint);
        }
        // A member whose result the receiver cannot describe answers through a
        // rule, and a module function has no receiver at all. This path read
        // the declared result alone, which is the `_` such a line writes, so
        // `os.cpus()` and `dns.lookup()` through a namespace import each
        // answered `void` where the same member called through a named import
        // answered the record.
        if let Dep::Builtin(m) = dep
            && let Some(entry) = crate::api::find(m, prop)
        {
            // A member the table declares and does not build, which this
            // path never asked about: the signature alone was read, so a
            // refusal reached through `import { x } from "node:y"` said
            // nothing here and only the builder caught it. What a program
            // author runs is `check`.
            if let Some(why) = entry.lower.unbuilt(m, prop) {
                self.err(span, why);
                return (entry.ret)(&Ty::Void);
            }
            if let Some(t) = self.ret_rule(entry, c) {
                return t;
            }
        }
        let (params, ret, min, variadic) = match dep {
            Dep::Napi(_, dts) => {
                return self.tc_module_call(Dep::File(dts), prop, c, span, hint);
            }
            Dep::AnyBuiltin => {
                self.err(span, format!("which of node's modules this is is decided as the program runs, so `{prop}` cannot be called through it"));
                return Ty::Error;
            }
            Dep::Builtin(m) => match self.api_callable(m, prop, span) {
                Some(sg) => (sg.params, sg.ret, sg.min, sg.variadic),
                None => {
                    self.err(span, format!("`{m}.{prop}` is not supported"));
                    return Ty::Error;
                }
            },
            Dep::Wasm(w) => {
                let key = crate::wasm::fn_key(w, prop);
                let Some(sig) = self.a.fns.get(&key).cloned() else {
                    let e = self.wasm_at(w).func_sig(prop).err().unwrap_or_else(|| {
                        format!("`{prop}` is not exported by {}", self.wasm_at(w).path)
                    });
                    self.err(span, e);
                    return Ty::Error;
                };
                (sig.params, sig.ret, sig.min_args, false)
            }
            Dep::File(f) => {
                self.reached(f, prop, span);
                let Some(e) = self.exported(f, prop, span) else { return Ty::Error };
                // A generic one has no signature until this call says what its
                // type parameters are, exactly as it has none when the name is
                // imported directly. Reaching it through a namespace is the
                // idiom a library exporting one module per data structure
                // writes, `import * as Array from "./Array.ts"` and then
                // `Array.map(...)`, and it read as `is not a function` because
                // this path knew only `func`.
                if let Some(g) = e.generic_fn.clone() {
                    return self.tc_generic_call(c, &g, hint);
                }
                let Some(k) = &e.func else {
                    self.err(span, format!("`{prop}` is not a function"));
                    return Ty::Error;
                };
                let key = k.clone();
                let sig = self.a.fns[&key].clone();
                // A structural parameter handed a layout that merely contains
                // it compiles the callee again against that layout, as a call
                // by the function's own name does.
                let sig = match self.specialise_keyed(c, key.clone(), &sig) {
                    Some(specialised_key) if self.a.fns.contains_key(&specialised_key) => {
                        let specialised = self.a.fns[&specialised_key].clone();
                        self.a.call_target.insert((self.scope, c.node_id()), specialised_key);
                        specialised
                    }
                    _ => sig,
                };
                let what = format!("`{prop}`");
                if let Some(picked) = self.matching_overload_set(c, prop, &key, hint) {
                    self.tc_call_args_rest(c, &picked.params, picked.min_args, picked.rest, &what);
                    let abi = crate::ty::ArgumentTypes {
                        params: &sig.params,
                        min_args: sig.min_args,
                        rest: sig.rest,
                    };
                    for (i, arg) in c.arguments.iter().enumerate() {
                        if let Some(arg_expr) = arg.as_expression()
                            && let Some(got) = self.ty_at_opt(arg_expr.node_id())
                            && let Some(expected) = abi.argument_type(i)
                        {
                            self.compatible(&got, expected);
                        }
                    }
                    let ret = self.inferred_call_result(&sig);
                    let narrow = if sig.is_async
                        && !sig.is_generator
                        && !matches!(picked.ret, Ty::Promise(_))
                    {
                        Ty::Promise(Arc::new(picked.ret.clone()))
                    } else {
                        picked.ret.clone()
                    };
                    if narrow != ret {
                        self.record_narrow_result(c.node_id(), c.span, &ret, &narrow);
                    }
                    return narrow;
                }
                return self.tc_sig_call(c, &sig, &what);
            }
        };
        let n = c.arguments.len();
        if n < min || (!variadic && n > params.len()) {
            self.err(c.span, format!("`{prop}` takes {min}..{} argument(s)", params.len()));
        }
        for (i, arg) in c.arguments.iter().enumerate() {
            // A spread stands for however many arguments it holds, which only
            // a variadic function takes, and what it holds is what the
            // repeated last parameter is. Skipping it left its expression
            // untyped, and the builder had nothing to build it at.
            if let Argument::SpreadElement(sp) = arg {
                let want = params.last().cloned().unwrap_or(Ty::Void);
                self.tc_spread_arg(sp, variadic, &want);
                continue;
            }
            let Some(e) = arg.as_expression() else { continue };
            match params.get(i) {
                // A `_` parameter is the table saying it has nothing true to
                // write in that position, which is what a member whose
                // lowering reads the argument's own shape declares: `fetch`'s
                // init is read where it is written. The other three paths
                // already read it this way.
                Some(want) if *want == Ty::Void => {
                    self.tc_expr(e, None);
                }
                Some(_) if matches!(dep, Dep::Builtin(m) if crate::api::find(m, prop).is_some_and(|m| Self::options_as_value(m, i, e))) => {
                    self.tc_expr(e, None);
                }
                Some(want) => {
                    let got = self.tc_expr(e, Some(want));
                    let defaults = matches!(dep, Dep::Builtin(m) if crate::api::find(m, prop).is_some_and(|m| m.defaults_at(i)));
                    let want = if defaults && !want.is_opt() { want.clone().opt() } else { want.clone() };
                    self.check_assign(e.span(), &got, &want);
                }
                // Past the declared parameters, which is where a variadic
                // member's arguments live. They still have to be typed:
                // `build.rs` reads the type of each to decide how to write it,
                // and one nobody typed is a literal with no layout.
                None => {
                    self.tc_expr(e, None);
                }
            }
        }
        ret
    }

    fn builtin_exports_mut(&mut self, file: usize) -> &mut HashMap<String, (&'static str, String)> {
        if self.a.builtin_exports.len() <= file {
            self.a.builtin_exports.resize(file + 1, HashMap::default());
        }
        &mut self.a.builtin_exports[file]
    }

    /// The builtin member a file's export is, where it re-exports one: a name
    /// it declares or re-exports from a file of its own wins over an
    /// `export *` from a builtin.
    /// The overlay file a name read through table module `m` belongs to: the
    /// file over the table, where it declares the name itself. Never the
    /// file asking, which reaches the table under its internal name.
    pub(super) fn overlay_member(&self, m: &str, name: &str) -> Option<FileId> {
        crate::infer::overlay_member(&self.a, self.file, m, name)
    }

    pub(super) fn builtin_reexport(&self, f: FileId, name: &str) -> Option<(&'static str, String)> {
        if let Some(hit) = self.a.builtin_exports.get(f as usize).and_then(|m| m.get(name)) {
            return Some(hit.clone());
        }
        if name == "default" || self.exports[f as usize].contains_key(name) {
            return None;
        }
        let stars = self.a.builtin_stars.get(f as usize)?;
        stars.iter().find(|m| crate::api::module_has(m, name)).map(|m| (*m, name.to_string()))
    }

    fn exported(&mut self, f: FileId, name: &str, span: Span) -> Option<Export<'a>> {
        match self.exports[f as usize].get(name).cloned() {
            Some(e) => Some(e),
            None => {
                let what = self.graph.unit(f).display();
                self.err(span, format!("`{name}` is not exported by {what}"));
                None
            }
        }
    }

    /// `typeof m.member` for a module `m`: the signature the table has for
    /// one of node's, and the export's own value type for a file's.
    ///
    /// `typeof JSON.parse` names a signature rather than writing it out, and
    /// `Parameters<typeof JSON.parse>[1]` is the reviver, which is how a
    /// program says it takes the same one.
    fn module_member_query(&mut self, dep: Dep, member: &str, span: Span, written: Vec<Ty>) -> Option<Ty> {
        match dep {
            Dep::Builtin(module) => {
                if crate::api::numeric_constant(module, member).is_some() {
                    return Some(Ty::Num);
                }
                if let Some(ty) = crate::infer::port_property(&self.a, self.file, module, member) {
                    return Some(ty);
                }
                if let Some(entry) = crate::api::find(module, member) {
                    return Some(self.api_query_type(entry, span));
                }
                self.err(span, format!("`{module}` has no member `{member}`"));
                Some(Ty::Error)
            }
            Dep::File(home) => {
                let (var, func, class, generic_fn) = match self.exports[home as usize].get(member) {
                    Some(e) => (e.var, e.func.clone(), e.class.clone(), e.generic_fn.clone()),
                    None => (None, None, None, None),
                };
                if !written.is_empty()
                    && let Some(g) = generic_fn.as_ref()
                {
                    return Some(self.generic_syntax_query(g.file, g.decl, written));
                }
                if let Some(key) = class {
                    return Some(Ty::Fn(Arc::new(self.class_value_type(&key))));
                }
                if let Some(sym) = var {
                    if let Some(t) = self.a.var_ty.get(&sym) {
                        if matches!(t, Ty::Str)
                            && let Some(lit) = self.unannotated_const_str_lit(sym)
                        {
                            return Some(lit);
                        }
                        return Some(t.clone());
                    }
                    if let Some(t) = self.const_annotation_ty(sym) {
                        return Some(t);
                    }
                    self.ensure_const_type(sym);
                    if let Some(t) = self.a.var_ty.get(&sym) {
                        if matches!(t, Ty::Str)
                            && let Some(lit) = self.unannotated_const_str_lit(sym)
                        {
                            return Some(lit);
                        }
                        return Some(t.clone());
                    }
                    if let Some(lit) = self.unannotated_const_str_lit(sym) {
                        return Some(lit);
                    }
                }
                if let Some(sig) = func.and_then(|key| self.a.fns.get(&key)) {
                    return Some(Ty::Fn(Arc::new(sig.as_value())));
                }
                if let Some(g) = generic_fn {
                    return Some(self.generic_syntax_query(g.file, g.decl, written));
                }
                None
            }
            _ => None,
        }
    }

    fn type_query_module(&self, name: &TSTypeName<'a>) -> Option<Dep> {
        match name {
            TSTypeName::IdentifierReference(id) => {
                if let Some(symbol) = self.sym_of(id) {
                    return self.a.namespaces.get(&symbol).copied();
                }
                if let Some(file) = self.namespace_file(id) { return Some(Dep::File(file)); }
                let name = id.name.as_str();
                if crate::api::MODULES.contains(&name)
                    && !matches!(name, "process" | "crypto" | "performance" | "console")
                {
                    return None;
                }
                crate::api::surface_name(name).or_else(|| crate::api::namespace_root(name)).map(Dep::Builtin)
            }
            TSTypeName::QualifiedName(member) if member.right.name != "prototype" => match self.type_query_module(&member.left)? {
                Dep::Builtin(surface) => {
                    let name = format!("{surface}.{}", member.right.name);
                    crate::api::surface_name(&name).or_else(|| crate::api::namespace_root(&name)).map(Dep::Builtin)
                }
                Dep::File(file) | Dep::Napi(_, file) => self.exports[file as usize]
                    .get(member.right.name.as_str()).and_then(|export| export.module),
                Dep::Wasm(_) | Dep::AnyBuiltin => None,
            },
            _ => None,
        }
    }

    /// The module a member expression is reaching into, if any: either an
    /// imported namespace or the ambient `process` global.
    pub fn module_of(&self, e: &Expression<'_>) -> Option<Dep> {
        // `(await import("./m.ts")).f` and `require("./m.ts").f` name the
        // module where they stand rather than through a binding. Both are
        // already linked, so this is the same lookup a binding would have
        // done, done one expression earlier.
        if let Some(spec) = crate::loader::module_specifier(crate::loader::see_parens(e)) {
            return self.graph.unit(self.file).dep(spec);
        }
        if let Some(m) = self.module_value(crate::loader::see_parens(e)) {
            return Some(m);
        }
        let Expression::Identifier(id) = crate::loader::see_parens(e) else { return None };
        match self.sym_of(id) {
            Some(s) => self.a.namespaces.get(&s).copied(),
            // The two module names that are also globals, which is not every
            // module name: `fs.readFileSync` without an import is a
            // `ReferenceError` in node, and answering it here would accept a
            // program node refuses.
            //
            // `crypto` reaches the whole of `node:crypto` rather than the
            // three members node's `Crypto` object has. The surface may exceed
            // node's and every name it shares behaves the same way, which is
            // the contract; keeping two lists of the same table so that
            // `crypto.createHash` had to be imported would not buy anything a
            // program can see.
            None => match id.name.as_str() {
                "process" => Some(Dep::Builtin("process")),
                "crypto" => Some(Dep::Builtin("crypto")),
                // The Web timing global, which node has under this name as
                // well as inside `node:perf_hooks`. Two clocks and no state,
                // so there is nothing here that an import would set up.
                "performance" => Some(Dep::Builtin("performance")),
                // A global whose surface is a `lib/` module. The loader made
                // it a dependency of this file because the name is written
                // here, so the specifier is one this unit already resolved.
                // A global that is a class of that module is a value and not
                // a namespace: `DOMMatrix.fromMatrix` is the class's static,
                // which `class_value` finds, rather than an export of that
                // name.
                name if self.class_key(name).is_some() => None,
                name => crate::api::libs::global_name(name)
                    .and_then(|_| self.graph.unit(self.file).dep(&crate::api::global_library_key(name))),
            },
        }
    }

    /// A module held as a value, `Ty::Module`: `globalThis.process`, a name
    /// bound to one, or a property declared as one, `builtin.fs` where
    /// `builtin` is `{ fs: typeof import("node:fs") }`.
    pub fn module_value(&self, e: &Expression<'_>) -> Option<Dep> {
        // Exactly a module: one that may be absent is a module only past the
        // test or the `?.` that proved it there.
        let module = |t: &Ty| match t {
            Ty::Module(m) => Some(*m),
            _ => None,
        };
        match e {
            // A binding that may not hold the module is one only where a test
            // proved it does, which is the read's own type once it has one.
            Expression::Identifier(id) => match self.a.ty.get(&e.node_id()) {
                Some(t) => module(t),
                None => self.var_ty_of(self.sym_of(id)?).filter(|t| !t.is_opt()).and_then(module),
            },
            Expression::StaticMemberExpression(m) => {
                let prop = m.property.name.as_str();
                let Expression::Identifier(o) = crate::loader::see_parens(&m.object) else {
                    return self.a.ty.get(&e.node_id()).and_then(module);
                };
                let Some(s) = self.sym_of(o) else {
                    return (o.name == "globalThis").then(|| crate::infer::global_module(prop)).flatten().map(Dep::Builtin);
                };
                let field = match self.var_ty_of(s)?.inner() {
                    Ty::Shape(i) | Ty::Iface(i) => self.a.shapes[*i as usize].field(prop).map(|(_, f)| f.ty.clone()),
                    Ty::Class(c) => self.class_path_member(c, prop),
                    _ => None,
                };
                module(&field?)
            }
            Expression::CallExpression(c) => self.builtin_module_call(c),
            Expression::ChainExpression(ch) => match &ch.expression {
                ChainElement::CallExpression(c) => self.builtin_module_call(c),
                _ => None,
            },
            _ => self.a.ty.get(&e.node_id()).and_then(module),
        }
    }

    /// `process.getBuiltinModule("node:os")`, which is the module written at
    /// the call.
    fn builtin_module_call(&self, c: &CallExpression<'_>) -> Option<Dep> {
        let Expression::StaticMemberExpression(m) = c.callee.without_parentheses() else { return None };
        if m.property.name != "getBuiltinModule" || self.module_value(&m.object) != Some(Dep::Builtin("process")) {
            return None;
        }
        let Some(Expression::StringLiteral(spec)) = c.arguments.first().and_then(|a| a.as_expression()) else {
            return None;
        };
        let spec = spec.value.as_str();
        self.graph
            .unit(self.file)
            .dep(spec)
            .filter(|d| matches!(d, Dep::File(_) | Dep::Builtin(_)))
            .or_else(|| crate::api::normalise_specifier(spec).map(Dep::Builtin))
    }

    /// The surface a chain of names reaches, where the table has one.
    ///
    /// `util.types` and `os.constants.signals` are the same shape of thing:
    /// a namespace inside a module, named for the whole path so that nothing
    /// downstream has to know it is nested. This walks the chain rather than
    /// matching one level, because `os.constants.signals.SIGINT` is three and
    /// the two-level version answered nothing for it.
    /// The surface an expression names, whether it is a module or a namespace
    /// inside one. What a member is looked up on when there is no receiver.
    pub fn surface_target<'e>(&self, e: &'e Expression<'e>) -> Option<&'static str> {
        let e = crate::loader::see_asserted(e);
        match self.module_of(e) {
            Some(Dep::Builtin(m)) => Some(m),
            Some(_) => None,
            None => self.namespace_of(e),
        }
    }

    pub fn namespace_of(&self, e: &Expression<'_>) -> Option<&'static str> {
        if let Some(path) = self.graph.evaluator(self.file).path(e) {
            if path == "Ferrits" { return Some("Ferrits"); }
            if path.starts_with("ferrits:build") {
                return crate::api::surface_name(&path);
            }
        }
        if let Some(surface) = Analysis::global_surface(e, |root| self.sym_of(root).is_none()) { return Some(surface); }
        if let Some(Dep::Builtin(m)) = self.module_of(e) {
            return Some(m);
        }
        // A global namespace that is not a module. The walk above bottoms out
        // on a builtin module, which `crypto.subtle` reaches through
        // `node:crypto`; `Temporal` is not one, so `Temporal.Now.instant()`
        // had no base case and answered that `Temporal` is a type rather than
        // naming the member it was waiting on. Only where the table holds
        // something under the name and nothing at it, so `Math` and `JSON`
        // keep the path they already take.
        if let Expression::Identifier(id) = e {
            // A name the program bound to a variable, function, class, or enum
            // of its own is that binding, which is the rule `class_value` and
            // `builtin_value` follow for the same reason.
            let name = id.name.as_str();
            let file = self.file as usize;
            let local_decl = id
                .reference_id
                .get()
                .and_then(|rid| self.sem().scoping().get_reference(rid).symbol_id())
                .is_some_and(|s| {
                    let flags = self.sem().scoping().symbol_flags(s);
                    flags.is_function() || flags.is_class() || flags.is_enum()
                });
            let shadowed = self.sym_of(id).is_some_and(|s| {
                self.a.var_ty.contains_key(&s) || self.a.ctor_values.contains_key(&s)
            }) || local_decl
                || self.a.fn_scope.get(file).is_some_and(|m| m.contains_key(name))
                || self.generic_fns.get(file).is_some_and(|m| m.contains_key(name))
                || self.a.class_scope.get(file).is_some_and(|m| m.contains_key(name))
                || self.a.generic_class_decls.get(file).is_some_and(|m| m.contains_key(name))
                || self.a.enum_scope.get(file).is_some_and(|m| m.contains_key(name));
            // A global whose surface is a `lib/` module is that module and not
            // a namespace in the table, however much of it the table still
            // names: the file is the answer and the rows under the name are
            // what the library has not reached yet.
            if !shadowed && self.namespace_file(id).is_none()
                && let Some(ns) = crate::api::namespace_root(name)
            {
                return Some(ns);
            }
        }
        let Expression::StaticMemberExpression(m) = e else { return None };
        // A global whose surface is a `lib/` module answers from the module for
        // what it exports and from the table for what it does not. That is the
        // `Todo` contract with a library in place of a lowering: the library is
        // the surface, and a row still in the table is a member somebody
        // decided on and nobody has written yet, which is the answer a program
        // reaching for one should get.
        if let Expression::Identifier(ns) = &m.object {
            if let Some(f) = self.namespace_file(ns) {
                if self.exports[f as usize].contains_key(m.property.name.as_str()) {
                    return None;
                }
                return crate::api::surface_name(&format!("{}.{}", ns.name, m.property.name));
            }
            // `Intl.NumberFormat`, whose object is a surface in its own right
            // *and* a namespace holding others. `Math` has members and nothing
            // under it and `Temporal` has surfaces and nothing at it, so
            // neither reaches here; `Intl` is the first with both.
            //
            // `prototype` is left out on purpose. `Array.prototype` is a
            // surface under `Array` and is not a namespace anything is called
            // on: reading it as one would turn `Array.prototype.slice(x)` from
            // the error it is into a static call with no receiver.
            if m.property.name != "prototype" {
                let dotted = format!("{}.{}", ns.name, m.property.name);
                if let Some(found) = crate::api::surface_name(&dotted) {
                    return Some(found);
                }
            }
        }
        let base = self.namespace_of(&m.object)?;
        crate::api::nested_surface(base, m.property.name.as_str())
    }

    /// Every type declaration a file's top level holds, under the name it is
    /// reachable by.
    ///
    /// A namespace is a prefix and nothing else here. `declare namespace N {
    /// interface I {} }` puts `I` at `N.I`, and a dot is a character no
    /// identifier has, so the tables below need no scope of their own and the
    /// qualified name resolves through the same eight lookups a bare one does.
    /// Nesting composes: `N.M.I` is the name after two prefixes.
    ///
    /// `declare global` carries no prefix, because that is what it means: the
    /// members are the ones a program writes without qualifying them.
    ///
    /// Half of DefinitelyTyped is written this way, and `dayjs`'s own
    /// `index.d.ts` is, which is why it reported `names no module this file
    /// imported as a namespace` eight times.
    fn type_decls(body: &'a [Statement<'a>]) -> Vec<(String, &'a Statement<'a>)> {
        Self::scoped_declarations(body).types
    }

    fn class_decls(body: &'a [Statement<'a>]) -> Vec<(&'a Class<'a>, String)> {
        Self::scoped_declarations(body).classes
    }

    fn scoped_declarations(body: &'a [Statement<'a>]) -> ScopedDeclarations<'a> {
        let mut out = ScopedDeclarations::default();
        Self::collect_scoped_declarations(body, "", &mut out);
        out
    }

    /// Dotted and nested namespace declarations share the same prefix walk.
    fn collect_namespace(
        namespace: &'a TSNamespaceDeclaration<'a>, prefix: &str,
        out: &mut ScopedDeclarations<'a>,
    ) {
        let name = format!("{prefix}{}", namespace.id.name);
        let inside = format!("{name}.");
        out.namespaces.push(name);
        match &namespace.body {
            TSNamespaceDeclarationBody::TSModuleBlock(block) => {
                Self::collect_scoped_declarations(&block.body, &inside, out);
            }
            TSNamespaceDeclarationBody::TSNamespaceDeclaration(inner) => {
                Self::collect_namespace(inner, &inside, out);
            }
        }
    }

    fn collect_scoped_declarations(
        body: &'a [Statement<'a>], prefix: &str, out: &mut ScopedDeclarations<'a>,
    ) {
        for top in crate::loader::top_level(body) {
            if let crate::loader::Top::Class(class, name) = top {
                out.classes.push((class, format!("{prefix}{name}")));
                continue;
            }
            let Some(stmt) = top.as_stmt() else { continue };
            match stmt {
                Statement::TSInterfaceDeclaration(declaration) => {
                    out.types.push((format!("{prefix}{}", declaration.id.name), stmt));
                }
                Statement::TSTypeAliasDeclaration(declaration) => {
                    out.types.push((format!("{prefix}{}", declaration.id.name), stmt));
                }
                Statement::TSNamespaceDeclaration(namespace) => {
                    Self::collect_namespace(namespace, prefix, out);
                }
                Statement::TSGlobalDeclaration(global) => {
                    let mut inner = ScopedDeclarations::default();
                    Self::collect_scoped_declarations(&global.body.body, prefix, &mut inner);
                    // Builtin surface interfaces are handled by extension
                    // collection, not registered as competing object layouts.
                    inner.types.retain(|(name, _)| {
                        let bare = name.rsplit('.').next().unwrap_or(name);
                        crate::api::extended_surface(bare).is_none()
                    });
                    out.types.extend(inner.types);
                    out.classes.extend(inner.classes);
                    out.namespaces.extend(inner.namespaces);
                }
                _ => {}
            }
        }
    }

    /// Whether an augmentation's body declares a value rather than only types.
    ///
    /// The two halves of `declare module` behave differently everywhere else,
    /// so they cannot share one refusal. A body of `interface` and `type` is a
    /// merge into what the module already exports, adds nothing at run time,
    /// and is the program node runs; a body with a `function` or a `const` in
    /// it asks for an export the module does not have, and node refuses the
    /// import.
    pub(super) fn augments_a_value(body: &'a [Statement<'a>]) -> bool {
        body.iter().any(|s| match s {
            Statement::TSInterfaceDeclaration(_) | Statement::TSTypeAliasDeclaration(_) => false,
            Statement::ExportDeclaration(d) => !matches!(
                &d.declaration,
                Declaration::TSInterfaceDeclaration(_) | Declaration::TSTypeAliasDeclaration(_)
            ),
            Statement::EmptyStatement(_) | Statement::ImportDeclaration(_) => false,
            _ => true,
        })
    }

    /// `declare module "x" { ... }`, which is refused, and refused here rather
    /// than where statements are checked.
    ///
    /// It used to reach the `outside the supported subset` arm in `tc_stmt`,
    /// which names nothing, and a program that also imported the augmented
    /// name never saw even that: imports are bound in the pass above this one
    /// and it returns on its first error, so all the program was told was that
    /// the member it had just declared is not exported.
    ///
    /// Two refusals, because the two shapes are two different facts.
    ///
    /// A body declaring a **value** is refused the way an unsupported
    /// construct is, because node and bun refuse it too.
    /// `declare module "node:path" { export function twice(p: string): string }`
    /// is clean under `tsc --strict` and then
    /// `SyntaxError: The requested module 'node:path' does not provide an
    /// export named 'twice'` under node and `Export named 'twice' not found in
    /// module 'node:path'` under bun. There is no behaviour to match.
    ///
    /// A body declaring only **types** is a merge into what the module already
    /// exports, adds nothing at run time, and is the program node runs, so it
    /// is performed rather than refused: `apply_augmentations` is the other
    /// half. What is refused there is an augmentation naming something this
    /// compiler cannot merge into, a module with no source of its own or an
    /// interface it does not export.
    ///
    /// A declaration file is left alone in both cases. `declare module "x"`
    /// there is how a package with no types of its own is described, nothing
    /// in this compiler reads one yet, and refusing it would stop every
    /// `.d.ts` that has one.
    pub(super) fn refuse_augmentations(&mut self, body: &'a [Statement<'a>]) {
        if self.graph.unit(self.file).declaration {
            return;
        }
        for stmt in crate::loader::top_level(body).iter().filter_map(|t| t.as_stmt()) {
            let Statement::TSExternalModuleDeclaration(m) = stmt else { continue };
            let spec = m.id.value.as_str();
            let inner = m.body.as_ref().map(|b| b.body.as_slice()).unwrap_or_default();
            let msg = if Self::augments_a_value(inner) {
                let fix = match crate::api::normalise_specifier(spec) {
                    Some(module) => format!(
                        "`{module}` is one this compiler declares, and the line that would add \
                         a member to it goes in its file under src/api/"
                    ),
                    None => "a module's exports here are the ones its own source exports"
                        .to_string(),
                };
                format!(
                    "a program cannot add an export to `{spec}`; what a module exports is fixed \
                     when the program is compiled, and node and bun both refuse the import this \
                     would describe: {fix}"
                )
            } else {
                // Merged rather than refused; `apply_augmentations` does it
                // and reports what it cannot reach.
                continue;
            };
            self.err(m.span, msg);
        }
    }

    /// Registers every `interface` and `type` name before any body is
    /// resolved, so a type may refer to itself or to one declared later.
    pub(super) fn declare_types(&mut self, body: &'a [Statement<'a>]) {
        let file = self.file as usize;
        let declarations = Self::scoped_declarations(body);
        for name in declarations.namespaces {
            let prefix = format!("{name}.");
            self.type_ns[file].insert(name, (self.file, prefix));
        }
        let cyclic = Self::cyclic_layout_aliases(body);
        let mut decls = declarations.types;
        // `class C {}` beside `interface C {}` is one thing with the members
        // of both, so the interface is not a layout of its own: registering it
        // would put a second `C` in the shape table, and `type_ref` reads that
        // before it reads the class, so every `C` in the program became the
        // empty interface.
        //
        // A class *declaration*. `const AnyOf = class AnyOf ... {}` binds a
        // value and declares no type, so `interface AnyOf` beside it is the
        // type that name means, exactly as `tsc` reads it; merging the two
        // made every `AnyOf` in a type the class, and a union of issues held
        // a class where its declaration wrote an interface.
        let class_names: HashSet<String> = declarations
            .classes
            .iter()
            .filter(|(c, _)| c.r#type == ClassType::ClassDeclaration)
            .map(|(_, name)| name.clone())
            .collect();
        let is_decl = self.graph.unit(self.file).declaration;
        decls.retain(|(n, stmt)| {
            let Statement::TSInterfaceDeclaration(d) = stmt else { return true };
            if !class_names.contains(n) || (!is_decl && d.type_parameters.is_some()) {
                return true;
            }
            self.class_ifaces[file].insert(n.clone(), d);
            false
        });
        let decls = decls;
        // The bare name each namespace member is reachable by from inside its
        // own namespace, where that name means one thing. `ns_bare` says why
        // this is a rewrite rather than a second registration: two names for
        // one interface would be two layouts, and a layout compared by index
        // has to be one.
        let mut seen: HashMap<String, Option<String>> = HashMap::default();
        // Classes take part, because a namespace holds those too and a body
        // inside it names one unqualified exactly as it names an interface.
        let names = decls
            .iter()
            .map(|(n, _)| n.clone())
            .chain(declarations.classes.into_iter().map(|(_, name)| name));
        for name in names {
            let name = &name;
            match name.rsplit_once('.') {
                Some((_, bare)) => {
                    let e = seen.entry(bare.to_string()).or_insert_with(|| Some(name.clone()));
                    if e.as_deref() != Some(name.as_str()) {
                        *e = None;
                    }
                }
                // A top-level name of its own wins the bare spelling outright.
                None => {
                    seen.insert(name.clone(), None);
                }
            }
        }
        for (bare, full) in seen {
            if let Some(full) = full {
                self.ns_bare[file].insert(bare, full);
            }
        }
        // What a global declaration script contributes. `global_types` says
        // why a second script declaring the same name puts `None` there.
        if self.graph.unit(self.file).global_script {
            let here = self.file;
            for (name, _) in &decls {
                let at = (here, name.clone());
                self.global_types
                    .entry(name.clone())
                    .and_modify(|e| {
                        if e.as_ref() != Some(&at) {
                            *e = None;
                        }
                    })
                    .or_insert(Some(at));
            }
        }
        for (name, stmt) in decls {
            self.defer_to(&name);
            match stmt {
                // A generic declaration has no layout and no type of its own:
                // `I<string>` and `I<number>` are two answers, and neither
                // exists until something asks. So it is kept whole and
                // instantiated where it is used.
                Statement::TSInterfaceDeclaration(d) => {
                    if d.type_parameters.is_some() {
                        self.generic_shapes[file].insert(name, (self.file, d));
                        continue;
                    }
                    let idx = self.a.shapes.len() as u32;
                    self.interface_declarations.insert(idx, (self.file, name.clone(), d));
                    self.a.shapes.push(Shape {
                        name: Some(name.clone()),
                        iface: Self::all_methods(&d.body.body),
                        ..Default::default()
                    });
                    self.shape_by_name[file].insert(name, idx);
                }
                Statement::TSTypeAliasDeclaration(d) => {
                    if let Some(ps) = &d.type_parameters {
                        let params = type_params_of(ps);
                        self.generic_aliases[file].insert(
                            name,
                            crate::infer::GenericAlias {
                                file: self.file,
                                params,
                                body: &d.type_annotation,
                            },
                        );
                        continue;
                    }
                    // `type Tree = { v: number; kids: Tree[] }` is the same
                    // declaration as the `interface Tree` beside it, and only
                    // the interface worked: a name is reserved before its body
                    // is read, so the field naming it finds the reservation,
                    // where an alias expanded its own body until the depth
                    // bound stopped it. Reserved here for the same reason and
                    // filled in `define_types`.
                    //
                    // Only where it is in a cycle. An alias that is not is
                    // interned by its fields, so `type A = { x: number }` and
                    // `type B = { x: number }` are one layout and one offset,
                    // which is what makes them assignable to each other.
                    if is_named_layout(&d.type_annotation) && cyclic.contains(&name) {
                        let idx = self.a.shapes.len() as u32;
                        self.a
                            .shapes
                            .push(Shape { name: Some(name.clone()), ..Default::default() });
                        self.shape_by_name[file].insert(name, idx);
                        continue;
                    }
                    self.aliases[file].insert(name, (self.file, &d.type_annotation));
                }
                _ => {}
            }
        }
        self.defer_done();
    }

    /// Which of this file's object-literal aliases name themselves, directly or
    /// through each other.
    ///
    /// A layout that contains itself is reserved before its body is read, the
    /// way an interface always was, and an alias that names itself is the
    /// one-element case of that. A pair that names each other is the same
    /// question and had no answer at all, so `type A = { next: B | null }`
    /// beside `type B = { back: A | null }` was refused where the two
    /// `interface`s spelling it are not, and `tsc` takes both.
    ///
    /// Within a file, and through the literal aliases only. A cycle that
    /// leaves either is the same shape and is not reserved here; the refusal
    /// names the alias as it did before.
    fn cyclic_layout_aliases(body: &'a [Statement<'a>]) -> HashSet<String> {
        let mut names: Vec<String> = Vec::new();
        let mut bodies: Vec<&'a TSType<'a>> = Vec::new();
        for (name, stmt) in Self::type_decls(body) {
            let Statement::TSTypeAliasDeclaration(d) = stmt else { continue };
            if d.type_parameters.is_some() || !is_named_layout(&d.type_annotation) {
                continue;
            }
            names.push(name);
            bodies.push(&d.type_annotation);
        }
        let edges: Vec<Vec<usize>> = bodies
            .iter()
            .map(|b| {
                names
                    .iter()
                    .enumerate()
                    .filter(|(_, n)| mentions_name(b, n))
                    .map(|(i, _)| i)
                    .collect()
            })
            .collect();
        let mut out: HashSet<String> = HashSet::default();
        for start in 0..names.len() {
            let mut seen = vec![false; names.len()];
            let mut stack = edges[start].clone();
            while let Some(i) = stack.pop() {
                if i == start {
                    out.insert(names[start].clone());
                    break;
                }
                if std::mem::replace(&mut seen[i], true) {
                    continue;
                }
                stack.extend(edges[i].iter().copied());
            }
        }
        out
    }

    /// Every alias this file declares, resolved whether or not anything names
    /// it. An alias is otherwise read only where it is used, so `type T =
    /// X["missing"]` with nothing after it compiled here and is TS2339 under
    /// tsc.
    pub(super) fn check_aliases(&mut self, body: &'a [Statement<'a>]) {
        let file = self.file;
        for (name, stmt) in Self::type_decls(body) {
            let Statement::TSTypeAliasDeclaration(d) = stmt else { continue };
            if d.type_parameters.is_some() {
                continue;
            }
            let Some((from, _)) = self.aliases[file as usize].get(&name).copied() else { continue };
            if from != file {
                continue;
            }
            let held = std::mem::replace(&mut self.reading_unused_alias, true);
            let _ = self.resolve(&d.type_annotation);
            self.reading_unused_alias = held;
        }
    }

    pub(super) fn define_types(&mut self, body: &'a [Statement<'a>]) {
        let file = self.file as usize;
        // Which interface extends which, collected while the bodies are read
        // and resolved afterwards: a base may be declared below the interface
        // that extends it, so nothing here can assume an order.
        let mut bases: Vec<(u32, Vec<&'a TSInterfaceHeritage<'a>>, Span)> = Vec::new();
        // The name each of those was declared under, so an `extends` that
        // cannot resolve is held against the interface that wrote it.
        let mut named: Vec<String> = Vec::new();
        // A name two `interface` declarations share is one type built from
        // both, which the merge below does. The record rule cannot take one of
        // those: its answer replaces the layout rather than adding to it.
        let mut seen_names: HashSet<String> = HashSet::default();
        let mut merged: HashSet<String> = HashSet::default();
        let mut visited_shapes: HashSet<u32> = HashSet::default();
        // When `define_types` re-runs on a file in a cyclic pass, its
        // interfaces' inherited fields are stripped until `self.inherit`
        // re-applies them at the end of this function. Mark them not-done
        // until then so intersections/unions referencing them defer cleanly.
        let here = self.file;
        for (&idx, (home, ..)) in &self.interface_declarations {
            if *home == here {
                self.interfaces_done.remove(&idx);
            }
        }
        for (name, stmt) in Self::type_decls(body) {
            let augmented = matches!(stmt, Statement::TSInterfaceDeclaration(d) if self.augmenting.contains_key(&d.node_id()));
            if !seen_names.insert(name.clone()) || augmented {
                merged.insert(name);
            }
        }
        for (name, stmt) in Self::type_decls(body) {
            let name = name.as_str();
            self.defer_to(name);
            // The reservation `declare_types` made for an alias that names
            // itself. It has no `extends` and no merging to do, both of which
            // belong to the interface below.
            if let Statement::TSTypeAliasDeclaration(d) = stmt {
                let TSType::TSTypeLiteral(lit) = &d.type_annotation else { continue };
                if !is_named_layout(&d.type_annotation) {
                    continue;
                }
                let Some(idx) = self.shape_by_name[file].get(name).copied() else { continue };
                let methods = Self::all_methods(&lit.members);
                let outer = self.cur_shape.replace(idx);
                let index_value = self.signature_index(&lit.members);
                self.a.shapes[idx as usize].index_value = index_value.clone();
                let mut fields = self.signature_fields(&lit.members);
                self.cur_shape = outer;
                let keys = js_key_order(fields.iter().map(|f| f.name.clone()).collect());
                fields.sort_by(layout_cmp);
                let sh = &mut self.a.shapes[idx as usize];
                sh.iface = methods;
                sh.fields = fields;
                sh.keys.clear();
                sh.key_orders.clear();
                sh.index_value = index_value;
                record_key_order(sh, keys, false);
                continue;
            }
            let Statement::TSInterfaceDeclaration(d) = stmt else { continue };
            // A generic one has no layout until something asks for it with
            // arguments, and `instantiate` builds it then.
            if d.type_parameters.is_some() {
                continue;
            }
            if let Some(&idx) = self.shape_by_name[file].get(name) {
                self.predeclare_interface_call(idx);
            }
            // The call signature and named members belong to the same value.
            // Keep the reserved member layout so heritage can fill it below.
            let outer_shape = self.cur_shape;
            let outer_defining = self.defining_class.take();
            let outer_class = self.cur_class.take();
            self.cur_shape = self.shape_by_name[file].get(name).copied();
            let callable = self.call_signature(&d.body.body);
            let brands = self.brands_of(&d.body.body);
            self.cur_shape = outer_shape;
            self.defining_class = outer_defining;
            self.cur_class = outer_class;
            if let Some(mut f) = callable {
                if let Some(&idx) = self.shape_by_name[file].get(name)
                    && (f.properties.is_some() || !d.extends.is_empty())
                {
                    if let Some(properties) = f.properties {
                        let members = self.a.shapes[properties as usize].clone();
                        self.a.shapes[idx as usize].fields = members.fields;
                        self.a.shapes[idx as usize].keys = members.keys;
                        self.a.shapes[idx as usize].written_keys = members.written_keys;
                        self.a.shapes[idx as usize].written_order = members.written_order;
                        self.a.shapes[idx as usize].key_orders = members.key_orders;
                        self.a.shapes[idx as usize].declared_keys = members.declared_keys;
                    }
                    f.properties = Some(idx);
                    if !d.extends.is_empty() {
                        bases.push((idx, d.extends.iter().collect::<Vec<_>>(), d.span));
                        named.push(name.to_string());
                    }
                }
                self.call_ifaces[file].insert(name.to_string(), f);
                continue;
            }
            // `NativeHandle` in `ferrits:native` (`lib/native.d.ts`) is the
            // opaque Perceus-counted external handle type (`Ty::NativeHandle`),
            // not a JS object layout.
            if name == "NativeHandle"
                && self.graph.units[file].path == crate::runtime_dir().join("lib/native.d.ts")
            {
                self.iface_alias[file].insert(name.to_string(), Ty::NativeHandle);
                continue;
            }
            if d.extends.is_empty()
                && !merged.contains(name)
                && matches!(d.body.body.as_slice(), [TSSignature::TSIndexSignature(_)])
            {
                let key = (self.file, name.to_string());
                let inserted = self.expanding.insert(key.clone());
                let v = self.index_value(&d.body.body);
                if inserted {
                    self.expanding.remove(&key);
                    self.recursed.remove(&key);
                }
                if let Some(v) = v {
                    self.iface_alias[file].insert(name.to_string(), Ty::Dict(Arc::new(v)));
                    continue;
                }
            }
            let Some(&idx) = self.shape_by_name[file].get(name) else { continue };
            let methods = Self::all_methods(&d.body.body);
            let outer = self.cur_shape.replace(idx);
            let outer_defining = self.defining_class.take();
            let outer_class = self.cur_class.take();
            let index_value = self.signature_index(&d.body.body);
            if index_value.is_some() {
                self.a.shapes[idx as usize].index_value = index_value.clone();
            }
            let existing = if visited_shapes.contains(&idx) {
                self.a.shapes[idx as usize].fields.clone()
            } else {
                Vec::new()
            };
            self.in_progress_fields.push((idx, existing));
            let mut fields = self.signature_fields(&d.body.body);
            self.in_progress_fields.pop();
            self.cur_shape = outer;
            self.defining_class = outer_defining;
            self.cur_class = outer_class;
            let keys = js_key_order(fields.iter().map(|f| f.name.clone()).collect());
            fields.sort_by(layout_cmp);
            let sh = &mut self.a.shapes[idx as usize];
            // Two `interface Box` declarations are one type: TypeScript merges
            // their members, which is how a program adds to an interface it
            // does not own. On the first visit in this pass, replace any stale
            // fields left over from an earlier cycle-discovery pass.
            let first_visit = visited_shapes.insert(idx);
            let keys = if first_visit || sh.fields.is_empty() {
                sh.iface = methods;
                sh.fields = fields;
                sh.keys.clear();
                sh.key_orders.clear();
                sh.index_value = index_value;
                sh.brands = brands;
                keys
            } else {
                sh.iface = sh.iface && methods;
                for f in fields {
                    if !sh.fields.iter().any(|x| x.name == f.name) {
                        sh.fields.push(f);
                    }
                }
                sh.fields.sort_by(layout_cmp);
                if index_value.is_some() { sh.index_value = index_value; }
                sh.brands = merge_brands(std::mem::take(&mut sh.brands), brands);
                let mut merged = sh.keys.clone();
                merged.extend(keys.into_iter().filter(|k| !sh.keys.contains(k)));
                merged
            };
            record_key_order(sh, keys, false);
            if let Some(augmentations) = self.augmenting.get(&d.node_id()).cloned() {
                let here = self.file;
                for (from, aug) in augmentations {
                    self.file = from;
                    self.merge_augmentation(idx, aug);
                }
                self.file = here;
            }
            if d.extends.is_empty() {
                continue;
            }
            // An interface with nothing of its own and one base that is not a
            // layout is a name for that base, which is how a library gives one
            // to an array or a record: `interface JsonArray extends
            // ReadonlyArray<Json> {}` has no member for a layout to hold, so
            // there is nothing to reconcile and the answer is the base. Two
            // bases is an intersection and stays the refusal it was, a record
            // and an array having no one representation.
            if d.body.body.is_empty() && d.extends.len() == 1 {
                let h = &d.extends[0];
                let key = (self.file, name.to_string());
                let inserted = self.expanding.insert(key.clone());
                let quiet = std::mem::replace(&mut self.quiet, true);
                let outer = std::mem::replace(&mut self.ns_scope, ns_prefix(name));
                let built = self.named_ty(h.span, &h.type_name, h.type_arguments.as_deref());
                self.ns_scope = outer;
                self.quiet = quiet;
                if inserted {
                    self.expanding.remove(&key);
                    self.recursed.remove(&key);
                }
                if !matches!(
                    built.inner(),
                    Ty::Shape(_) | Ty::Iface(_) | Ty::Fn(_) | Ty::Error | Ty::Void
                ) {
                    self.iface_alias[file].insert(name.to_string(), built);
                    continue;
                }
            }
            bases.push((idx, d.extends.iter().collect::<Vec<_>>(), d.span));
            named.push(name.to_string());
        }
        for ((idx, clauses, span), name) in bases.iter().zip(&named) {
            let mut seen = vec![*idx];
            let clauses = clauses.clone();
            self.defer_to(name);
            let outer = std::mem::replace(&mut self.ns_scope, ns_prefix(name));
            self.inherit(*idx, &clauses, *span, file, &bases, &mut seen);
            self.ns_scope = outer;
        }
        self.defer_done();
        let here = self.file;
        let whole: Vec<u32> = self
            .interface_declarations
            .iter()
            .filter(|(_, (home, ..))| *home == here)
            .map(|(idx, _)| *idx)
            .collect();
        self.interfaces_done.extend(whole);
        self.fill_deferred_joins(false);
    }

    /// An alias's body read as a union of layouts while an interface among
    /// them is not yet whole: it has no member to tell them apart by, so
    /// settling on the `Sum` that answers here would make the alias one type
    /// now and the discriminated union once the interface is whole. The union
    /// is reserved instead, the alias answers it from here on, and
    /// `fill_deferred_joins` fills it.
    fn union_awaiting_interfaces(&mut self, from: FileId, name: &str, body: &'a TSType<'a>, span: Span, t: Ty) -> Ty {
        let nullish = t.nullish().unwrap_or_default();
        let reserved = self.alias_unions.get(&(from, name.to_string())).copied();
        if let (Some(at), Ty::Union(built)) = (reserved, t.inner()) {
            self.fill_reserved_union(at, *built);
            return opt_if(Ty::Union(at), nullish);
        }
        if !self.awaits_layouts(&t) || !self.tagged_as_written(from, name, body) {
            return t;
        }
        let fresh = !self.alias_unions.contains_key(&(from, name.to_string()));
        let at = self.reserve_union(from, name);
        if fresh {
            let (awaits_ifaces, awaits_classes) = self.pending_layouts_in(&t);
            self.deferred_unions.push(crate::infer::DeferredUnion {
                at,
                from,
                name: name.to_string(),
                body,
                span,
                awaits_ifaces,
                awaits_classes,
            });
        }
        opt_if(Ty::Union(at), nullish)
    }

    /// Whether a union of interfaces or classes names a discriminant as written:
    /// one property every member declares (directly or via one level of
    /// `extends`) with a distinct literal type. Read off the declarations
    /// because the layouts are not whole yet, and only to decide whether
    /// waiting for them can end in a discriminated union at all; one with no
    /// such property is the `Sum` it already is.
    fn tagged_as_written(&self, from: FileId, name: &str, body: &'a TSType<'a>) -> bool {
        let TSType::TSUnionType(u) = body else { return false };
        let written_tag = |t: &TSType<'_>| -> Option<String> {
            let TSType::TSLiteralType(l) = t else { return None };
            match &l.literal {
                TSLiteral::StringLiteral(sl) => Some(sl.value.as_str().to_string()),
                TSLiteral::NumericLiteral(nl) => whole(nl.value).map(|v| v.to_string()),
                TSLiteral::BooleanLiteral(bl) => Some(bl.value.to_string()),
                TSLiteral::UnaryExpression(ue) if ue.operator == UnaryOperator::UnaryNegation => {
                    match &ue.argument {
                        Expression::NumericLiteral(nl) => whole(-nl.value).map(|v| v.to_string()),
                        _ => None,
                    }
                }
                _ => None,
            }
        };
        let scope = ns_prefix(name);
        let mut leaves: Vec<(FileId, Option<String>, &'a TSTypeReference<'a>)> = Vec::new();
        for member in &u.types {
            match member {
                TSType::TSNullKeyword(_) | TSType::TSUndefinedKeyword(_) => continue,
                TSType::TSTypeReference(r) => {
                    let Some(mem_name) = dotted(&r.type_name) else { return false };
                    let alias = self.aliases.get(from as usize).and_then(|m| {
                        scope
                            .as_deref()
                            .and_then(|p| m.get(&format!("{p}{mem_name}")))
                            .or_else(|| m.get(&mem_name))
                    });
                    if let Some(&(af, abody)) = alias
                        && let TSType::TSUnionType(sub) = abody
                    {
                        let sub_scope = if af == from { scope.clone() } else { None };
                        for sm in &sub.types {
                            match sm {
                                TSType::TSNullKeyword(_) | TSType::TSUndefinedKeyword(_) => continue,
                                TSType::TSTypeReference(sr) => leaves.push((af, sub_scope.clone(), sr)),
                                _ => return false,
                            }
                        }
                    } else {
                        leaves.push((from, scope.clone(), r));
                    }
                }
                _ => return false,
            }
        }
        if leaves.len() < 2 {
            return false;
        }
        let lookup_generic = |file: FileId, d_scope: Option<&str>, base_name: &str| {
            let map = self.generic_shapes.get(file as usize)?;
            if let Some(prefix) = d_scope
                && let Some(hit) = map.get(&format!("{prefix}{base_name}"))
            {
                return Some(*hit);
            }
            map.get(base_name).copied()
        };
        let lookup_iface = |file: FileId, d_scope: Option<&str>, base_name: &str| {
            let map = self.shape_by_name.get(file as usize)?;
            if let Some(prefix) = d_scope
                && let Some(&idx) = map.get(&format!("{prefix}{base_name}"))
            {
                return self.interface_declarations.get(&idx).map(|(f, n, d)| (*f, n.as_str(), *d));
            }
            map.get(base_name)
                .and_then(|idx| self.interface_declarations.get(idx))
                .map(|(f, n, d)| (*f, n.as_str(), *d))
        };
        let mut common: Option<Vec<(String, Vec<String>)>> = None;
        for (mem_file, mem_scope, r) in leaves {
            let Some(mem_name) = dotted(&r.type_name) else { return false };
            let iface_hit = self
                .shape_by_name
                .get(mem_file as usize)
                .and_then(|m| {
                    mem_scope
                        .as_deref()
                        .and_then(|p| m.get(&format!("{p}{mem_name}")))
                        .or_else(|| m.get(&mem_name))
                })
                .and_then(|idx| self.interface_declarations.get(idx));
            let literal: Vec<(String, String)> = if let Some((d_file, d_name, d)) = iface_hit {
                let mut literal: Vec<(String, String)> = d
                    .body
                    .body
                    .iter()
                    .filter_map(|sig| match sig {
                        TSSignature::TSPropertySignature(p) => {
                            let v = written_tag(&p.type_annotation.as_ref()?.type_annotation)?;
                            Some((crate::infer::prop_name(&p.key)?, v))
                        }
                        _ => None,
                    })
                    .collect();
                let d_scope = ns_prefix(d_name);
                for h in &d.extends {
                    let Some(base_name) = dotted(&h.type_name) else { continue };
                    if let Some((_, gd)) = lookup_generic(*d_file, d_scope.as_deref(), &base_name) {
                        let params = gd.type_parameters.as_ref().map(|ps| ps.params.as_slice()).unwrap_or(&[]);
                        let args = h.type_arguments.as_ref().map(|a| a.params.as_slice()).unwrap_or(&[]);
                        for sig in &gd.body.body {
                            let TSSignature::TSPropertySignature(p) = sig else { continue };
                            let Some(k) = crate::infer::prop_name(&p.key) else { continue };
                            if literal.iter().any(|(lk, _)| *lk == k) {
                                continue;
                            }
                            let Some(ann) = p.type_annotation.as_ref().map(|a| &a.type_annotation) else { continue };
                            let val = written_tag(ann).or_else(|| {
                                let TSType::TSTypeReference(tr) = ann else { return None };
                                let TSTypeName::IdentifierReference(pid) = &tr.type_name else { return None };
                                let pos = params.iter().position(|tp| tp.name.name == pid.name)?;
                                let arg = args.get(pos).or_else(|| params[pos].default.as_ref())?;
                                written_tag(arg)
                            });
                            if let Some(v) = val {
                                literal.push((k, v));
                            }
                        }
                    } else if let Some((_, _, bd)) = lookup_iface(*d_file, d_scope.as_deref(), &base_name) {
                        for sig in &bd.body.body {
                            let TSSignature::TSPropertySignature(p) = sig else { continue };
                            let Some(k) = crate::infer::prop_name(&p.key) else { continue };
                            if literal.iter().any(|(lk, _)| *lk == k) {
                                continue;
                            }
                            let Some(ann) = p.type_annotation.as_ref().map(|a| &a.type_annotation) else { continue };
                            if let Some(v) = written_tag(ann) {
                                literal.push((k, v));
                            }
                        }
                    }
                }
                literal
            } else if let Some((g_file, gd)) = lookup_generic(mem_file, mem_scope.as_deref(), &mem_name) {
                let params = gd.type_parameters.as_ref().map(|ps| ps.params.as_slice()).unwrap_or(&[]);
                let args = r.type_arguments.as_ref().map(|a| a.params.as_slice()).unwrap_or(&[]);
                let subst_tag = |ann: &TSType<'_>| -> Option<String> {
                    written_tag(ann).or_else(|| {
                        let TSType::TSTypeReference(tr) = ann else { return None };
                        let TSTypeName::IdentifierReference(pid) = &tr.type_name else { return None };
                        let pos = params.iter().position(|tp| tp.name.name == pid.name)?;
                        let arg = args.get(pos).or_else(|| params[pos].default.as_ref())?;
                        written_tag(arg)
                    })
                };
                let mut literal: Vec<(String, String)> = gd
                    .body
                    .body
                    .iter()
                    .filter_map(|sig| match sig {
                        TSSignature::TSPropertySignature(p) => {
                            let v = subst_tag(&p.type_annotation.as_ref()?.type_annotation)?;
                            Some((crate::infer::prop_name(&p.key)?, v))
                        }
                        _ => None,
                    })
                    .collect();
                let g_scope = if g_file == mem_file {
                    mem_scope
                        .as_deref()
                        .and_then(|p| {
                            let full = format!("{p}{mem_name}");
                            if self
                                .generic_shapes
                                .get(mem_file as usize)
                                .is_some_and(|m| m.contains_key(&full))
                            {
                                ns_prefix(&full)
                            } else {
                                None
                            }
                        })
                        .or_else(|| ns_prefix(&mem_name))
                } else {
                    None
                };
                for h in &gd.extends {
                    let Some(base_name) = dotted(&h.type_name) else { continue };
                    if let Some((_, bgd)) = lookup_generic(g_file, g_scope.as_deref(), &base_name) {
                        let bparams = bgd.type_parameters.as_ref().map(|ps| ps.params.as_slice()).unwrap_or(&[]);
                        let bargs = h.type_arguments.as_ref().map(|a| a.params.as_slice()).unwrap_or(&[]);
                        for sig in &bgd.body.body {
                            let TSSignature::TSPropertySignature(p) = sig else { continue };
                            let Some(k) = crate::infer::prop_name(&p.key) else { continue };
                            if literal.iter().any(|(lk, _)| *lk == k) {
                                continue;
                            }
                            let Some(ann) = p.type_annotation.as_ref().map(|a| &a.type_annotation) else { continue };
                            let val = written_tag(ann).or_else(|| {
                                let TSType::TSTypeReference(tr) = ann else { return None };
                                let TSTypeName::IdentifierReference(pid) = &tr.type_name else { return None };
                                let pos = bparams.iter().position(|tp| tp.name.name == pid.name)?;
                                let arg = bargs.get(pos).or_else(|| bparams[pos].default.as_ref())?;
                                subst_tag(arg)
                            });
                            if let Some(v) = val {
                                literal.push((k, v));
                            }
                        }
                    } else if let Some((_, _, bd)) = lookup_iface(g_file, g_scope.as_deref(), &base_name) {
                        for sig in &bd.body.body {
                            let TSSignature::TSPropertySignature(p) = sig else { continue };
                            let Some(k) = crate::infer::prop_name(&p.key) else { continue };
                            if literal.iter().any(|(lk, _)| *lk == k) {
                                continue;
                            }
                            let Some(ann) = p.type_annotation.as_ref().map(|a| &a.type_annotation) else { continue };
                            if let Some(v) = written_tag(ann) {
                                literal.push((k, v));
                            }
                        }
                    }
                }
                literal
            } else if let Some(cls) = self
                .a
                .class_scope
                .get(mem_file as usize)
                .and_then(|m| {
                    mem_scope
                        .as_deref()
                        .and_then(|p| m.get(&format!("{p}{mem_name}")))
                        .or_else(|| m.get(&mem_name))
                })
                .and_then(|class_key| self.a.class_declarations.get(class_key))
                .and_then(|(c_file, c_node, _)| {
                    let local = self.graph.unit(*c_file).local_node_id(*c_node)?;
                    match self.graph.unit(*c_file).semantic.nodes().kind(local) {
                        oxc_ast::AstKind::Class(cls) => Some(cls),
                        _ => None,
                    }
                })
                .or_else(|| {
                    self.generic_classes
                        .get(mem_file as usize)
                        .and_then(|m| {
                            mem_scope
                                .as_deref()
                                .and_then(|p| m.get(&format!("{p}{mem_name}")))
                                .or_else(|| m.get(&mem_name))
                        })
                        .map(|gc| gc.decl)
                })
            {
                let params = cls.type_parameters.as_ref().map(|ps| ps.params.as_slice()).unwrap_or(&[]);
                let args = r.type_arguments.as_ref().map(|a| a.params.as_slice()).unwrap_or(&[]);
                let mut literal: Vec<(String, String)> = Vec::new();
                for el in &cls.body.body {
                    let ClassElement::PropertyDefinition(p) = el else { continue };
                    if p.r#static {
                        continue;
                    }
                    let Some(k) = crate::infer::prop_name(&p.key) else { continue };
                    let tag = p
                        .type_annotation
                        .as_ref()
                        .and_then(|a| {
                            let ann = &a.type_annotation;
                            written_tag(ann).or_else(|| {
                                let TSType::TSTypeReference(tr) = ann else { return None };
                                let TSTypeName::IdentifierReference(pid) = &tr.type_name else { return None };
                                let pos = params.iter().position(|tp| tp.name.name == pid.name)?;
                                let arg = args.get(pos).or_else(|| params[pos].default.as_ref())?;
                                written_tag(arg)
                            })
                        })
                        .or_else(|| {
                            if !p.readonly {
                                return None;
                            }
                            let mut e = p.value.as_ref()?;
                            loop {
                                e = match e {
                                    Expression::ParenthesizedExpression(pe) => &pe.expression,
                                    Expression::TSAsExpression(ae) => &ae.expression,
                                    Expression::TSSatisfiesExpression(se) => &se.expression,
                                    _ => break,
                                };
                            }
                            match e {
                                Expression::StringLiteral(sl) => Some(sl.value.as_str().to_string()),
                                Expression::NumericLiteral(nl) => whole(nl.value).map(|v| v.to_string()),
                                Expression::BooleanLiteral(bl) => Some(bl.value.to_string()),
                                Expression::UnaryExpression(ue) if ue.operator == UnaryOperator::UnaryNegation => {
                                    match &ue.argument {
                                        Expression::NumericLiteral(nl) => whole(-nl.value).map(|v| v.to_string()),
                                        _ => None,
                                    }
                                }
                                _ => None,
                            }
                        });
                    if let Some(v) = tag {
                        literal.push((k, v));
                    }
                }
                literal
            } else {
                return false;
            };
            common = Some(match common {
                None => literal.into_iter().map(|(k, v)| (k, vec![v])).collect(),
                Some(c) => c
                    .into_iter()
                    .filter_map(|(k, mut seen)| {
                        let (_, v) = literal.iter().find(|(lk, _)| *lk == k)?;
                        if seen.contains(v) {
                            return None;
                        }
                        seen.push(v.clone());
                        Some((k, seen))
                    })
                    .collect(),
            });
        }
        common.is_some_and(|c| !c.is_empty())
    }

    /// Whether a type is a union of layouts one of which is an interface
    /// or class not yet whole.
    fn awaits_layouts(&self, t: &Ty) -> bool {
        let Ty::Sum(i) = t.inner() else { return false };
        let members = &self.a.sums[*i as usize].members;
        members.iter().all(|m| matches!(m, Ty::Shape(_) | Ty::Iface(_) | Ty::Class(_)))
            && members.iter().any(|m| match m {
                Ty::Shape(s) | Ty::Iface(s) => self.interface_pending(*s),
                Ty::Class(c) => self.class_pending(c),
                _ => false,
            })
    }

    fn pending_layouts_in(&self, t: &Ty) -> (Vec<u32>, Vec<String>) {
        let Ty::Sum(i) = t.inner() else { return (Vec::new(), Vec::new()) };
        let mut ifaces = Vec::new();
        let mut classes = Vec::new();
        for m in &self.a.sums[*i as usize].members {
            match m {
                Ty::Shape(s) | Ty::Iface(s) if self.interface_pending(*s) => ifaces.push(*s),
                Ty::Class(c) if self.class_pending(c) => classes.push(c.clone()),
                _ => {}
            }
        }
        (ifaces, classes)
    }

    /// `Analysis::shape_ty` guarded against vacuous `Ty::Dict` collapse while a
    /// shape's fields have not been populated yet (e.g. a self-reference inside
    /// `signature_fields` after `index_value` has been recorded).
    fn shape_ty(&self, i: u32) -> Ty {
        let sh = &self.a.shapes[i as usize];
        if let Some(value) = &sh.index_value
            && sh.fields.is_empty()
            && (self.cur_shape == Some(i)
                || self.interface_pending(i)
                || self.active_generic_shapes.iter().any(|(_, _, idx)| *idx == i))
        {
            return Ty::Indexed {
                object: Arc::new(Ty::Iface(i)),
                value: Arc::new(value.clone()),
            };
        }
        self.a.shape_ty(i)
    }

    /// Lazily resolves a pending non-generic interface whose declaration is
    /// either index-signature-only (`Ty::Dict`) or an empty single-base
    /// non-shape alias (e.g. `interface JsonArray extends ReadonlyArray<Json> {}`).
    /// Matches `define_types` so a recursive alias referencing the interface
    /// before `define_types` reaches it gets the container type rather than a
    /// placeholder `Ty::Shape`.
    fn lazy_iface_alias(&mut self, file: usize, name: &str, idx: u32) -> Option<Ty> {
        if !self.interface_pending(idx)
            || !self.a.shapes[idx as usize].fields.is_empty()
            || self.a.shapes[idx as usize].index_value.is_some()
        {
            return None;
        }
        let (d_file, d_name, d) = self.interface_declarations.get(&idx)?.clone();
        if self.augmenting.contains_key(&d.node_id()) {
            return None;
        }
        let index_only = d.extends.is_empty()
            && matches!(d.body.body.as_slice(), [TSSignature::TSIndexSignature(_)]);
        let single_base = d.body.body.is_empty() && d.extends.len() == 1;
        if !index_only && !single_base {
            return None;
        }
        let merged = self
            .interface_declarations
            .values()
            .filter(|(f, nm, _)| *f == d_file && *nm == d_name)
            .count()
            > 1;
        if merged {
            return None;
        }
        let key = (d_file, d_name.clone());
        if !self.expanding.insert(key.clone()) {
            self.recursed.insert(key);
            if index_only {
                return Some(Ty::Dict(Arc::new(Ty::Unknown)));
            }
            let base_name = dotted(&d.extends[0].type_name);
            return match base_name.as_deref() {
                Some("Array" | "ReadonlyArray") => Some(Ty::Array(Arc::new(Ty::Unknown))),
                Some("Record") => Some(Ty::Dict(Arc::new(Ty::Unknown))),
                _ => None,
            };
        }
        let save = self.file;
        let outer_scope = std::mem::replace(&mut self.ns_scope, ns_prefix(&d_name));
        let quiet = std::mem::replace(&mut self.quiet, true);
        self.file = d_file;
        let built = if index_only {
            self.index_value(&d.body.body).map(|v| Ty::Dict(Arc::new(v)))
        } else {
            let h = &d.extends[0];
            let t = self.named_ty(h.span, &h.type_name, h.type_arguments.as_deref());
            if !matches!(
                t.inner(),
                Ty::Shape(_) | Ty::Iface(_) | Ty::Fn(_) | Ty::Error | Ty::Void
            ) {
                Some(t)
            } else {
                None
            }
        };
        self.file = save;
        self.quiet = quiet;
        self.ns_scope = outer_scope;
        self.expanding.remove(&key);
        self.recursed.remove(&key);
        let ty = built?;
        if self.expanding.is_empty() && !self.base_unfilled {
            self.iface_alias[file].insert(name.to_string(), ty.clone());
            if d_file as usize != file {
                self.iface_alias[d_file as usize].insert(d_name, ty.clone());
            }
        }
        Some(ty)
    }

    /// The reservation `at` made the union `built` is, so the two are one.
    fn fill_reserved_union(&mut self, at: u32, built: u32) {
        if built == at || !self.a.unions[at as usize].members.is_empty() {
            return;
        }
        self.a.unions[at as usize] = self.a.unions[built as usize].clone();
        self.a.index_union_shapes(at);
        if built as usize == self.a.unions.len() - 1 {
            self.a.unions.pop();
        }
    }

    pub(super) fn interface_pending(&self, idx: u32) -> bool {
        self.interface_declarations.contains_key(&idx) && !self.interfaces_done.contains(&idx)
    }

    fn class_pending(&self, class: &str) -> bool {
        self.a.classes.get(class).is_some_and(|info| {
            info.fields.is_empty()
                && info.methods.is_empty()
                && info.getters.is_empty()
                && info.setters.is_empty()
                && !info.has_ctor
        })
    }

    fn deferred_part_pending(&self, p: &Ty) -> bool {
        match p.inner() {
            Ty::Shape(i) | Ty::Iface(i) => self.interface_pending(*i),
            Ty::Class(c) => self.class_pending(c),
            Ty::Union(u) => {
                let members = &self.a.unions[*u as usize].members;
                members.is_empty()
                    || members.iter().any(|(_, o)| match o {
                        FieldOwner::Shape(i) => self.interface_pending(*i),
                        FieldOwner::Class(c) => self.class_pending(c),
                        _ => false,
                    })
            }
            Ty::Sum(_) => self.a.tagged_members(p.inner()).is_some_and(|ms| {
                ms.iter().any(|m| match m.inner() {
                    Ty::Shape(i) | Ty::Iface(i) => self.interface_pending(*i),
                    Ty::Class(c) => self.class_pending(c),
                    _ => false,
                })
            }),
            _ => false,
        }
    }

    fn drain_deferred_joins(&mut self, force: bool) {
        let mut pending = std::mem::take(&mut self.deferred_joins);
        loop {
            let (ready, rest): (Vec<_>, Vec<_>) = pending.into_iter().partition(|j| {
                force || !j.parts.iter().any(|p| self.deferred_part_pending(p))
            });
            pending = rest;
            if ready.is_empty() {
                break;
            }
            for j in ready {
                let outer = std::mem::replace(&mut self.file, j.file);
                if force {
                    self.interfaces_done.extend(j.parts.iter().filter_map(|p| match p.inner() {
                        Ty::Shape(i) | Ty::Iface(i) => Some(*i),
                        _ => None,
                    }));
                }
                let joined = match &j.mapped {
                    Some(name) => self.map_fields_inner(j.span, name, j.parts[0].clone(), !force),
                    None => self.join_shapes(&j.parts, &j.written, j.span),
                };
                self.file = outer;
                match joined.inner() {
                    Ty::Shape(k) | Ty::Iface(k) if *k != j.at => {
                        let mut sh = self.a.shapes[*k as usize].clone();
                        sh.name = None;
                        self.a.shapes[j.at as usize] = sh;
                    }
                    Ty::Shape(_) | Ty::Iface(_) => {}
                    _ => self.err(j.span, "this intersection is not a layout once the interfaces it joins are whole"),
                }
            }
        }
        self.deferred_joins.extend(pending);
    }

    /// The joins `join_shapes` reserved, filled now that what they join is
    /// whole. `last` is after every file, where nothing can still be pending.
    pub(super) fn fill_deferred_joins(&mut self, last: bool) {
        if self.reading_callables == 0 && self.class_depth == 0 && self.expanding.is_empty() {
            self.lay_out_deferred();
        }
        self.drain_deferred_joins(false);
        let unions = std::mem::take(&mut self.deferred_unions);
        let mut filled_union = false;
        for mut u in unions {
            if !self.a.unions[u.at as usize].members.is_empty() {
                continue;
            }
            if !last
                && (u.awaits_ifaces.iter().any(|&id| self.interface_pending(id))
                    || u.awaits_classes.iter().any(|c| self.class_pending(c)))
            {
                self.deferred_unions.push(u);
                continue;
            }
            let outer = std::mem::replace(&mut self.file, u.from);
            let scope = std::mem::replace(&mut self.ns_scope, ns_prefix(&u.name));
            self.expanding.insert((u.from, u.name.clone()));
            let t = self.resolve(u.body);
            self.expanding.remove(&(u.from, u.name.clone()));
            self.recursed.remove(&(u.from, u.name.clone()));
            self.ns_scope = scope;
            self.file = outer;
            match t.inner() {
                Ty::Union(built) => {
                    self.fill_reserved_union(u.at, *built);
                    filled_union = true;
                }
                _ if !last && self.awaits_layouts(&t) => {
                    let (ifaces, classes) = self.pending_layouts_in(&t);
                    u.awaits_ifaces = ifaces;
                    u.awaits_classes = classes;
                    self.deferred_unions.push(u);
                }
                _ => self.err(u.span, format!(
                    "`{}` is a union of interfaces with no member that tells them apart once they are whole, and it was read as one before they were",
                    u.name
                )),
            }
        }
        if last || filled_union {
            self.drain_deferred_joins(last);
        }
        if last {
            self.base_unfilled = false;
            self.key_unnamed = false;
        }
    }

    /// The fields the bases contribute, merged in front of the ones the
    /// interface declared itself.
    ///
    /// In front, because that is the order the declaration reads in and the
    /// order `{ ...a, ...b, ...own }` enumerates in. A name the derived
    /// interface declares again is the derived one's: TypeScript requires the
    /// two to be compatible and this requires them to be the same type,
    /// because one layout has one slot for a name.
    ///
    /// Writing a literal of the result in a different order is the refusal a
    /// layout with two orders already gets, `extends` or no `extends`.
    fn inherit(
        &mut self,
        idx: u32,
        clauses: &[&'a TSInterfaceHeritage<'a>],
        span: Span,
        file: usize,
        bases: &[(u32, Vec<&'a TSInterfaceHeritage<'a>>, Span)],
        seen: &mut Vec<u32>,
    ) {
        let mut fields = self.a.shapes[idx as usize].fields.clone();
        let mut index_value = self.a.shapes[idx as usize].index_value.clone();
        let own_keys = self.a.shapes[idx as usize].keys.clone();
        let mut keys: Vec<String> = Vec::new();
        let mut conflicts: Vec<Conflict> = Vec::new();
        // Every name a base holds, so the derived layout can begin with theirs.
        let mut base_names: Vec<String> = Vec::new();
        let mut brands: Vec<Ty> = Vec::new();
        for h in clauses {
            let Some(base) = self.heritage_shape(h) else { continue };
            let name = dotted(&h.type_name).unwrap_or_default();
            if seen.contains(&base) {
                self.err(span, format!("`{name}` extends itself, directly or through another"));
                continue;
            }
            // The base first, so that a chain three deep contributes the whole
            // of itself rather than the half it had reached.
            if let Some((_, base_clauses, base_span)) = bases.iter().find(|(i, ..)| *i == base) {
                seen.push(base);
                let base_clauses = base_clauses.clone();
                self.inherit(base, &base_clauses, *base_span, file, bases, seen);
                seen.pop();
            }
            let mut inherited = self.a.shapes[base as usize].clone();
            let base_this = self.this_origins_of(base);
            if !base_this.is_empty() {
                let target = self.shape_ty(idx);
                let mut memo = HashMap::default();
                for f in &mut inherited.fields {
                    if self.ty_mentions_any_shape(&f.ty, &base_this, &mut HashSet::default()) {
                        f.ty = self.rebind_this_shapes(&f.ty, &base_this, &target, &mut memo);
                    }
                }
                self.shapes_with_this.insert(idx);
            }
            index_value = self.merge_index_value(index_value, inherited.index_value.clone(), span);
            for f in &inherited.fields {
                if !base_names.contains(&f.name) {
                    base_names.push(f.name.clone());
                }
            }
            brands.extend(inherited.brands.iter().cloned());
            Self::merge_base(&mut fields, &mut keys, &inherited, &name, span, &mut conflicts);
        }
        for k in own_keys {
            if !keys.contains(&k) {
                keys.push(k);
            }
        }
        fields = base_first(fields, &base_names);
        let sh = &mut self.a.shapes[idx as usize];
        sh.index_value = index_value;
        sh.fields = fields;
        record_key_order(sh, keys, false);
        // A brand is inherited the way a member is: the derived interface's
        // construct signatures are its own and its bases'.
        sh.brands = merge_brands(std::mem::take(&mut sh.brands), brands);
        // Now that the layout is whole. A member narrowed to the interface
        // being built is the base's member with the same fields at the same
        // offsets, and the walk that decides so has to be able to see them.
        for c in conflicts {
            if (c.own_repr == c.base_repr && self.compatible_strict(&c.own, &c.base))
                || self.extends_structural(&c.own, &c.base)
            {
                continue;
            }
            let (o, b, name) = (c.own, c.base, c.base_name);
            self.err(
                c.span,
                format!(
                    "`{}` is `{o}` here and `{b}` in `{name}`, and one layout has one \
                     slot for a name",
                    c.field
                ),
            );
        }
        if let Some(name) = self.a.shapes[idx as usize].name.clone()
            && !self.call_ifaces[file].contains_key(&name)
            && let Some(mut signature) = self.inherited_signature(clauses, span)
        {
            signature.properties = Some(idx);
            self.call_ifaces[file].insert(name, signature);
        }
    }

    /// An interface remains callable or constructible when it adds members
    /// to a callable base. The added members use the derived member shape.
    fn inherited_signature(
        &mut self,
        clauses: &[&'a TSInterfaceHeritage<'a>],
        span: Span,
    ) -> Option<crate::ty::FnTy> {
        let mut signatures = Vec::new();
        for clause in clauses {
            if let Ty::Fn(signature) = self.named_ty(clause.span, &clause.type_name, clause.type_arguments.as_deref()) {
                signatures.push(Arc::unwrap_or_clone(signature));
            }
        }
        let construct = signatures.first()?.construct;
        if signatures.iter().any(|signature| signature.construct != construct) {
            self.err(span, "an interface inheriting both call and construct signatures needs two runtime entries");
            return None;
        }
        let mut signature = if signatures.len() == 1 {
            signatures.pop()?
        } else {
            self.widest_signature(signatures)?
        };
        signature.construct = construct;
        Some(signature)
    }

    /// Every heritage spelling resolves through the normal lexical type
    /// resolver. Callable bases without named properties add only a header.
    fn heritage_shape(&mut self, heritage: &'a TSInterfaceHeritage<'a>) -> Option<u32> {
        let base = self.named_ty(heritage.span, &heritage.type_name, heritage.type_arguments.as_deref());
        if let Some(shape) = base.named_shape() { return Some(shape); }
        if let Ty::Dict(value) = base.inner() {
            return Some(self.intern_layout(Vec::new(), LayoutOptions { index_value: Some((**value).clone()), ..Default::default() }));
        }
        // A class is an object type, and a program saying so is ordinary:
        // `interface YieldableError extends Error` is what Effect writes for
        // the error protocol every one of its failures joins, and node's own
        // `Error` is a class here rather than a layout. What the interface
        // inherits is the class's data members, which is what a value of it
        // has to carry; the surface's own methods are reached through the
        // receiver as they are on any value of that class.
        // Only once the class has members. A program's own class is reserved
        // blank and filled by `define_classes`, which runs after this file's
        // `define_types`, so taking a blank one here would inherit nothing and
        // say so nowhere. A class declared in a file this one imports is whole
        // by now, and so is every class this compiler declares itself, which
        // is the case Effect needs.
        if let Ty::Class(name) = base.inner()
            && let Some(info) = self.a.classes.get(name)
            && (!info.fields.is_empty() || !info.methods.is_empty() || info.has_ctor)
        {
            let fields = info.fields.clone();
            return Some(self.intern_spelled(fields));
        }
        if crate::ty::builtin(base.inner()).is_some() {
            let surfaces = crate::api::surfaces_for(base.inner());
            let mut fields = Vec::new();
            for surface in surfaces {
                for m in crate::api::all()
                    .filter(|m| m.surface == surface && m.is_property && m.ret_from.is_none())
                {
                    if !fields.iter().any(|f: &Field| f.name == m.name) {
                        let ty = (m.ret)(base.inner());
                        let repr = if ty == Ty::Bool { Repr::Int } else { Repr::F64 };
                        fields.push(Field { optional: false, name: m.name.into(), ty, repr });
                    }
                }
            }
            return Some(self.intern_spelled(fields));
        }
        match base.inner() {
            // `Iterable<A>` declares one member, and it is what a derived
            // interface inherits: `interface Chunk<A> extends Iterable<A>`
            // is a layout with an `@@iterator` answering the elements, and
            // its own body may declare it again.
            Ty::Gen(..) => {
                let entry = crate::ty::FnTy::new(Vec::new(), base.inner().clone());
                let field = Field { optional: false, name: ITERATOR.into(), ty: Ty::Fn(Arc::new(entry)), repr: Repr::Int };
                return Some(self.intern_shape(vec![field]));
            }
            // An index signature says the keys are not known, and a base
            // that is one says nothing a layout can hold: the derived
            // interface is its own members, which is the rule `&` keeps for
            // the same pair, and a key only the signature would have typed
            // is a refusal by name rather than a wrong answer.
            Ty::Dict(_) => return None,
            Ty::Error | Ty::Fn(_) => {}
            _ => self.err(heritage.span, "a base has to name an object type"),
        }
        None
    }

    /// One base's fields and keys folded into what the interface has so far.
    ///
    /// A name in both has to be the same type, because one layout has one slot
    /// for a name; TypeScript asks only that the two be compatible.
    fn merge_base(
        fields: &mut Vec<Field>,
        keys: &mut Vec<String>,
        inherited: &Shape,
        name: &str,
        span: Span,
        conflicts: &mut Vec<Conflict>,
    ) {
        for f in &inherited.fields {
            match fields.iter().find(|own| own.name == f.name) {
                // A derived interface may say something narrower about a name
                // the base already has, which is what `check: "less_than"`
                // over `check: string` is and what TypeScript asks for: the
                // member has to be assignable to the base's. One slot still
                // holds it, so the layout question is whether the two are held
                // the same way, and the answer is the derived type because it
                // is the one every value of this interface has.
                //
                // Recorded rather than decided here. The derived layout is
                // half built at this point, holding what the bases merged so
                // far, and a member that names it back is then a layout with
                // fewer fields than the one it is being compared against.
                // `inherit` asks once the fields are written.
                Some(own) if own.ty != f.ty => conflicts.push(Conflict {
                    field: f.name.clone(),
                    own: own.ty.clone(),
                    own_repr: own.repr,
                    base: f.ty.clone(),
                    base_repr: f.repr,
                    base_name: name.to_string(),
                    span,
                }),
                Some(_) => {}
                None => fields.push(f.clone()),
            }
        }
        for k in &inherited.keys {
            if !keys.contains(k) {
                keys.push(k.clone());
            }
        }
    }

    /// Whether every member of a signature list was written as a method,
    /// which is what makes the type one a value satisfies rather than a layout
    /// a value has.
    fn all_methods(members: &[TSSignature<'_>]) -> bool {
        !members.is_empty()
            && members.iter().all(|m| matches!(m, TSSignature::TSMethodSignature(_)))
    }

    /// The property a key names, computed or not.
    ///
    /// A computed key is a name whenever its expression's type is one
    /// literal, which is what `tsc` calls a late-bound name and reads off the
    /// key's type in exactly this way. `[TypeId]` where `TypeId` is
    /// `"~effect/Cause"` is therefore the property `~effect/Cause`, a name no
    /// identifier can collide with, which is what a brand written that way
    /// exists to be. A key whose type is not a literal has no slot to be at
    /// and stays refused.
    ///
    /// The answer is recorded in `Analysis::key_names` so the builder reads
    /// what checking settled rather than asking again: two answers would put
    /// a value in the slot the layout reserved for another name. `index_key`
    /// is the same arrangement for `o[k]` on the reading side.
    pub(super) fn key_name(&mut self, key: &'a PropertyKey<'a>) -> Option<String> {
        if let Some(n) = field_name(key) {
            return Some(n);
        }
        self.key_name_of(key.as_expression()?)
    }

    /// The same, for an index written as an expression: `o[k]` where `k` is a
    /// name the program wrote. The answer is recorded under the expression's
    /// own node, which is what lets the builder spell the slot the layout
    /// reserved rather than work the name out a second time.
    pub(super) fn key_name_of(&mut self, e: &'a Expression<'a>) -> Option<String> {
        let name = match self.written_key(e) {
            Some(s) => s,
            None => match self.key_literal(e)? {
                Ty::StrLit(v) | Ty::UniqueSym(v) => v,
                Ty::NumSet(vs) if vs.len() == 1 => vs[0].to_string(),
                _ => return None,
            },
        };
        if self.scope != 0 {
            self.a.scoped_key_names.insert((self.scope, e.node_id()), name.clone());
        } else {
            self.a.key_names.insert(e.node_id(), name.clone());
        }
        Some(name)
    }

    /// The type a computed key's expression has, where this pass can see one.
    ///
    /// A name is the one spelling read here, and it is a value whose type is
    /// already settled: an annotated `const` keeps its literal type, which is
    /// the whole reason a program writes the annotation. Nothing else is
    /// typed here, a key being read while the layouts are still being built.
    fn key_literal(&mut self, e: &'a Expression<'a>) -> Option<Ty> {
        match e.without_parentheses() {
            Expression::Identifier(id) => {
                let sym = self.sym_of(id)?;
                self.var_ty_of(sym).cloned()
            }
            Expression::StaticMemberExpression(m) => {
                let obj = self.key_literal(&m.object)?;
                let prop = m.property.name.as_str();
                match obj.inner() {
                    Ty::Shape(i) | Ty::Iface(i) => {
                        self.a.shapes.get(*i as usize)?.field(prop).map(|(_, f)| f.ty.clone())
                    }
                    Ty::Class(c) => self.a.classes.get(c)?.field(prop).map(|(_, f)| f.ty.clone()),
                    _ => None,
                }
            }
            _ => None,
        }
    }

    /// The string literal type of an unannotated `const` bound to a string
    /// expression, even after `ensure_const_type` has cached its widened
    /// `Ty::Str` in `var_ty`.
    fn unannotated_const_str_lit(&self, sym: SymbolId) -> Option<Ty> {
        let s = self.a.const_str.get(&sym)?;
        if self.a.const_num.contains(&sym) {
            return None;
        }
        let init = self.const_initializers.get(&sym)?;
        if init.annotation.is_some() {
            return None;
        }
        if let Expression::TSAsExpression(a) = init.expression.without_parentheses()
            && !crate::infer::expr::is_const_assertion(&a.type_annotation)
        {
            return None;
        }
        Some(Ty::StrLit(s.clone()))
    }

    /// The string an expression names, read rather than typed.
    ///
    /// A string written out and a `const` bound to one are both a name the
    /// program wrote, and neither survives being typed: a string expression
    /// widens to `string`, and so does the `const`. `Symbol.iterator` is the
    /// same idea one step further, and `prop_name` reads that one.
    /// What a value `written_key` reads holds: a `number` where it is a
    /// numeric literal or a name bound to one, and a `string` otherwise.
    fn written_key_ty(&self, e: &Expression<'a>) -> Ty {
        match e.without_parentheses() {
            Expression::NumericLiteral(_) => Ty::Num,
            Expression::SequenceExpression(s) => s.expressions.last().map_or(Ty::Str, |last| self.written_key_ty(last)),
            Expression::TSAsExpression(a) => self.written_key_ty(&a.expression),
            Expression::Identifier(id) if self.sym_of(id).is_some_and(|sym| self.a.const_num.contains(&sym)) => Ty::Num,
            _ => Ty::Str,
        }
    }

    /// The literal type a `readonly` class field holds when initialized from a
    /// `const` string/symbol/literal binding or `as const` expression, before
    /// the statement walk has run. Mutable fields still widen via
    /// `written_key_ty`.
    fn readonly_key_ty(&self, e: &'a Expression<'a>) -> Option<Ty> {
        match e.without_parentheses() {
            Expression::Identifier(id) => {
                let sym = self.sym_of(id)?;
                if let Some(t) = self.var_ty_of(sym) {
                    if matches!(
                        t,
                        Ty::StrLit(_) | Ty::UniqueSym(_) | Ty::NumSet(_) | Ty::BoolLit(_)
                    ) {
                        return Some(t.clone());
                    }
                    if !matches!(t, Ty::Str) {
                        return None;
                    }
                }
                self.unannotated_const_str_lit(sym)
            }
            Expression::StaticMemberExpression(m) => {
                let Expression::Identifier(ns) = &m.object else { return None };
                let file = self.namespace_file(ns)?;
                let sym = self.exports[file as usize].get(m.property.name.as_str())?.var?;
                if let Some(t) = self.var_ty_of(sym) {
                    if matches!(
                        t,
                        Ty::StrLit(_) | Ty::UniqueSym(_) | Ty::NumSet(_) | Ty::BoolLit(_)
                    ) {
                        return Some(t.clone());
                    }
                    if !matches!(t, Ty::Str) {
                        return None;
                    }
                }
                self.unannotated_const_str_lit(sym)
            }
            Expression::TSAsExpression(a)
                if crate::infer::expr::is_const_assertion(&a.type_annotation) =>
            {
                written_literal(&a.expression).or_else(|| {
                    matches!(a.expression.without_parentheses(), Expression::TemplateLiteral(_))
                        .then(|| self.written_key(&a.expression).map(Ty::StrLit))
                        .flatten()
                })
            }
            _ => None,
        }
    }

    pub(super) fn written_key(&self, e: &Expression<'a>) -> Option<String> {
        if let Some(s) = written_string(e) {
            return Some(s);
        }
        if let Some(s) = well_known_symbol_of(e.without_parentheses()) {
            return Some(s.to_string());
        }
        match e.without_parentheses() {
            Expression::NumericLiteral(number) => Some(number.value.to_js_string()),
            Expression::SequenceExpression(sequence) => {
                sequence.expressions.last().and_then(|last| self.written_key(last))
            }
            Expression::CallExpression(c) => symbol_for_key(c),
            Expression::Identifier(id) => {
                let sym = self.sym_of(id)?;
                if let Some(text) = self.a.const_str.get(&sym) {
                    return Some(text.clone());
                }
                // A `const` inside a function, which the module-level pass
                // never saw: its symbol is read off the declarator, the
                // spelling being the declaration's own.
                let d = self.const_declarator(id)?;
                match self.unique_symbol_init(d)? {
                    Ty::UniqueSym(text) => Some(text),
                    _ => None,
                }
            }
            // A template whose every hole is itself a name this reads, which
            // is one step past the empty template `written_string` answers:
            // `const identifier = `${EffectTypeId}/identifier` as const` is
            // how a library builds a brand out of the one it already has, and
            // `[identifier]` beside it is a property with that spelling.
            Expression::TemplateLiteral(t) => {
                let mut out = String::new();
                for (i, q) in t.quasis.iter().enumerate() {
                    out.push_str(q.value.raw.as_str());
                    if let Some(e) = t.expressions.get(i) {
                        out.push_str(&self.written_key(e)?);
                    }
                }
                Some(out)
            }
            Expression::TSAsExpression(a) => self.written_key(&a.expression),
            // `Internal.TypeId`, which is a name in the file the namespace
            // stands for. Answered from the table that file filled when it was
            // declared, which is before this one, its import being what put it
            // in the graph ahead of this.
            Expression::StaticMemberExpression(m) => {
                let Expression::Identifier(ns) = &m.object else { return None };
                let file = self.namespace_file(ns)?;
                let name = m.property.name.as_str().to_string();
                self.a.const_str_at.get(&(file, name)).cloned()
            }
            _ => None,
        }
    }

    /// What a signature's own type parameters stand for, where the signature
    /// is a type rather than a call.
    ///
    /// A closure is one value with one entry, so a signature written as a type
    /// has no instantiation to make and no argument to read one off: what the
    /// position holds is the widest the declaration admits. That is the
    /// constraint where a parameter has one and `unknown` where it has none,
    /// which is the sentence `bind_type_args` already says for a use that
    /// writes no argument.
    ///
    /// The declared default is deliberately not consulted. `<A, B = never>` is
    /// how a signature says a call infers `B`, and `never` is not a type a
    /// value has, so reading it would answer with a parameter nothing fits and
    /// a return nothing can hold. A default is what a *use* writing nothing
    /// means, and a type is not a use.
    ///
    /// In order, each under what the ones before it settled on, so
    /// `<T, K extends keyof T>` sees `T`.
    pub(super) fn own_type_params(
        &mut self,
        ps: &'a TSTypeParameterDeclaration<'a>,
    ) -> HashMap<String, Ty> {
        let params = type_params_of(ps);
        // A name the instance being read was made for keeps that binding:
        // `GenericFn::inner` says why a curried factory's inner signature
        // resolves to the concrete one rather than to its own bounds.
        let params: Vec<crate::infer::TypeParam<'a>> = params
            .into_iter()
            .filter(|p| !self.composite.contains(&p.name))
            .collect();
        // Every name first, because a list may name one of its own later
        // members: `<T extends E, E>` is what `passthroughSupertype` writes,
        // and a type parameter list is one scope rather than a sequence of
        // them. Twice, because the first round reads a forward name as the
        // `unknown` it was seeded with and the second reads what that name
        // settled on: `<T extends B, B extends { kind: string }>` is `B`'s
        // own constraint on both of them, and taking the first round's answer
        // made `T` an `unknown` a value of `B` does not fit.
        let mut out: HashMap<String, Ty> =
            params.iter().map(|p| (p.name.clone(), Ty::Unknown)).collect();
        let depth = self.type_params.len();
        self.any_type_params.retain(|(d, _)| *d <= depth);
        out = self.bind_own_params(&params, out, true);
        self.bind_own_params(&params, out, false)
    }

    /// One round of `own_type_params`, each parameter under what the round
    /// before it settled.
    ///
    /// The first round is quiet: a forward name is the `unknown` it was seeded
    /// with there, and a constraint written over one would report about a type
    /// the second round resolves. The second round says what it cannot.
    pub(super) fn bind_own_params(
        &mut self,
        params: &[crate::infer::TypeParam<'a>],
        seed: HashMap<String, Ty>,
        first: bool,
    ) -> HashMap<String, Ty> {
        let mut out = seed;
        for p in params.iter().cloned() {
            // `<T extends any>` is a declaration declining to constrain
            // itself, and `any` is refused as a value's type, so reading the
            // constraint would report an error about a position no value
            // occupies. `unknown` is what the parameter already is without it.
            let t = match p.constraint {
                None | Some(TSType::TSAnyKeyword(_)) => Ty::Unknown,
                Some(c) => {
                    self.type_params.push(out.clone());
                    self.erased_depth += 1;
                    self.in_type_param_constraint += 1;
                    let hush = self.quiet || first;
                    let quiet = std::mem::replace(&mut self.quiet, hush);
                    let t = self.resolve(c);
                    self.quiet = quiet;
                    self.in_type_param_constraint -= 1;
                    self.erased_depth -= 1;
                    self.type_params.pop();
                    t
                }
            };
            out.insert(p.name, if t == Ty::Error { Ty::Unknown } else { t });
        }
        out
    }

    /// The one entry a signature declaration is, resolved under whatever type
    /// parameters it declares for itself.
    ///
    /// Every syntax that writes a signature reaches this: a method in an
    /// interface, a call signature, and `(a: A) => B` written as a type. What
    /// each of them may carry that a plain function type cannot is type
    /// parameters of its own, and this is the one place those enter scope.
    /// Without it, `m<A>(a: A): A` reported an unknown type once per
    /// occurrence of a name its own declaration binds.
    ///
    /// A `this` parameter is not one of `params`, oxc carrying it beside them,
    /// so a signature that pins a type parameter through its receiver still
    /// has the arity it was written with.
    fn declared_signature(
        &mut self,
        tps: Option<&'a TSTypeParameterDeclaration<'a>>,
        params: &'a FormalParameters<'a>,
        ret: Option<&'a TSType<'a>>,
    ) -> crate::ty::FnTy {
        self.declared_signature_with_this(tps, None, params, ret)
    }

    fn declared_signature_with_this(
        &mut self,
        tps: Option<&'a TSTypeParameterDeclaration<'a>>,
        this_param: Option<&'a TSThisParameter<'a>>,
        params: &'a FormalParameters<'a>,
        ret: Option<&'a TSType<'a>>,
    ) -> crate::ty::FnTy {
        let scope = tps.map(|ps| self.own_type_params(ps));
        let pushed = scope.is_some();
        if let Some(s) = scope {
            self.type_params.push(s);
            self.erased_depth += 1;
        }
        let receiver = self.declared_receiver(this_param);
        let ptys = self.param_types(params);
        let saved_erased_scope = if pushed {
            Some(self.erased_sig_scope.replace(self.type_params.len() - 1))
        } else {
            None
        };
        let r = match ret {
            Some(t) => {
                let resolved = self.resolve(t);
                if self.erased_depth > 0 && resolved == Ty::Never && !is_literal_never(t) {
                    Ty::Unknown
                } else {
                    resolved
                }
            }
            None => Ty::Void,
        };
        if let Some(prev) = saved_erased_scope {
            self.erased_sig_scope = prev;
        }
        if pushed {
            self.erased_depth -= 1;
            self.type_params.pop();
        }
        let min = type_min_args(params, ptys.len());
        let mut sig = crate::ty::FnTy::with_rest(ptys, r, min, params.rest.is_some());
        if let Some(this) = receiver {
            sig.this_param = Some(Arc::new(this));
        }
        sig
    }

    /// Keep the generic declaration beside a callable's erased ABI. Function
    /// types, constructor types and inferred function fields use the same
    /// overload machinery when a call supplies concrete type arguments.
    pub(super) fn attach_generic_signature(
        &mut self,
        sig: &mut crate::ty::FnTy,
        tps: Option<&'a TSTypeParameterDeclaration<'a>>,
        params: &'a FormalParameters<'a>,
        ret: Option<&'a TSType<'a>>,
    ) {
        if let Some(member) = self.generic_member(tps, params, ret)
            && let Some(widest) = self.widest_signature(vec![sig.clone()])
            && let Some(set) = widest.overloads
        {
            sig.overloads = Some(set);
            self.generic_sets.insert(set, vec![Some(member)]);
        }
    }

    /// Close a speculative resolution and forget only instances that read
    /// unfinished declarations, including recursive alias reservations.
    fn discard_provisional_instances(&mut self, outer: Option<Vec<InstantiationKey>>) -> bool {
        let made = std::mem::replace(&mut self.fresh_instances, outer).unwrap_or_default();
        for key in &made {
            self.instantiations.remove(key);
            self.alias_sums.remove(key);
        }
        !made.is_empty()
    }

    /// Discover a callable's header before reading self-referential members.
    /// The reserved shape identifies the original declaration across imports;
    /// it also gives every copy of the signature one shared member layout.
    /// Bases resolved during discovery may capture the temporary reservation,
    /// so the existing provisional-instance log discards those cache entries.
    fn predeclare_interface_call(&mut self, idx: u32) -> Option<crate::ty::FnTy> {
        let (home, name, d) = self.interface_declarations.get(&idx)?.clone();
        let file = home as usize;
        if let Some(signature) = self.call_ifaces[file].get(&name) {
            return Some(signature.clone());
        }
        if let Some(state) = self.interface_headers.get(&idx) {
            if matches!(state, InterfaceHeaderState::Resolving) { self.base_unfilled = true; }
            return None;
        }
        self.interface_headers.insert(idx, InterfaceHeaderState::Resolving);
        let outer_file = std::mem::replace(&mut self.file, home);
        let outer_ns = std::mem::replace(&mut self.ns_scope, ns_prefix(&name));
        let outer_params = std::mem::take(&mut self.type_params);
        let outer_shape = self.cur_shape.replace(idx);
        let outer_quiet = std::mem::replace(&mut self.quiet, true);
        let outer_unfilled = std::mem::take(&mut self.base_unfilled);
        let outer_unnamed = std::mem::take(&mut self.key_unnamed);
        let outer_instances = self.fresh_instances.replace(Vec::new());
        let mut signature = self.call_signature_header(&d.body.body);
        if signature.is_none() && !d.extends.is_empty() {
            signature = self.inherited_signature(&d.extends.iter().collect::<Vec<_>>(), d.span);
        }
        if let Some(mut signature) = signature {
            let has_members = !d.extends.is_empty()
                || d.body.body.iter().any(|m| {
                    !matches!(
                        m,
                        TSSignature::TSCallSignatureDeclaration(_)
                            | TSSignature::TSConstructSignatureDeclaration(_)
                    )
                });
            if has_members {
                signature.properties = Some(idx);
            }
            self.call_ifaces[file].insert(name.to_string(), signature);
        }
        self.discard_provisional_instances(outer_instances);
        self.file = outer_file;
        self.ns_scope = outer_ns;
        self.type_params = outer_params;
        self.cur_shape = outer_shape;
        self.quiet = outer_quiet;
        self.base_unfilled = outer_unfilled;
        self.key_unnamed = outer_unnamed;
        self.interface_headers.insert(idx, InterfaceHeaderState::Resolved);
        self.call_ifaces[file].get(&name).cloned()
    }

    /// The function type a members list is, where call signatures are all of
    /// it: `interface Fmt { (v: number): string }` is a way of writing
    /// `(v: number) => string` and nothing a value has fields at.
    ///
    /// More than one of them is an overload set, and a closure is one value
    /// with one entry, so the type is the widest of them: per position the
    /// union of the parameters, the arity the longest, the minimum the
    /// shortest, the return the union of the returns. Every call any signature
    /// accepts fits that, which is the whole of what makes one entry possible.
    /// The set travels beside it in `Analysis::fn_sets` and is what the call is
    /// checked against, in declaration order, which is `tsc`'s rule and what
    /// stops the widest from accepting a call no signature does.
    ///
    /// A signature carrying type parameters of its own is one of these, under
    /// what `declared_signature` binds them to: a closure has one entry
    /// however the signature was written, so a generic one contributes the
    /// widest it admits the same way a plain one contributes itself.
    fn call_signature(&mut self, members: &'a [TSSignature<'a>]) -> Option<crate::ty::FnTy> {
        let mut sig = self.call_signature_header(members)?;
        let fields = self.signature_fields_inner(members, Some(&sig));
        if !fields.is_empty() { sig.properties = Some(self.intern_shape(fields)); }
        Some(sig)
    }

    fn call_signature_header(&mut self, members: &'a [TSSignature<'a>]) -> Option<crate::ty::FnTy> {
        // Calls and construction share signature resolution and member storage.
        // A value declaring both still needs two entries; the unresolved
        // signature remains a diagnostic in `signature_fields_inner`.
        let construct = !members.iter().any(|m| matches!(m, TSSignature::TSCallSignatureDeclaration(_)));
        let mut sigs: Vec<crate::ty::FnTy> = Vec::new();
        let mut generics: Vec<Option<crate::infer::GenericMember<'a>>> = Vec::new();
        for m in members {
            let sig = match m {
                TSSignature::TSCallSignatureDeclaration(c) if !construct => {
                    generics.push(self.generic_member(
                        c.type_parameters.as_deref(),
                        &c.params,
                        c.return_type.as_ref().map(|a| &a.type_annotation),
                    ));
                    self.declared_signature(
                        c.type_parameters.as_deref(), &c.params,
                        c.return_type.as_ref().map(|a| &a.type_annotation),
                    )
                }
                // A brand is not an entry: nothing can invoke it, so it is
                // not what makes the type callable, and `brands_of` is what
                // reads it.
                TSSignature::TSConstructSignatureDeclaration(c) if construct && !is_brand(c) => {
                    generics.push(None);
                    self.declared_signature(
                        c.type_parameters.as_deref(), &c.params,
                        c.return_type.as_ref().map(|a| &a.type_annotation),
                    )
                }
                _ => continue,
            };
            sigs.push(sig);
        }
        let mut sig = match sigs.len() {
            0 => None,
            1 if generics[0].is_none() => sigs.pop(),
            _ => self.widest_signature(sigs),
        }?;
        sig.construct = construct;
        if generics.iter().any(Option::is_some)
            && let Some(set) = sig.overloads
        {
            self.generic_sets.insert(set, generics);
        }
        Some(sig)
    }

    /// Generic parameters and predicates must be resolved for the selected
    /// signature, rather than lost when overloads share one runtime entry.
    fn generic_member(
        &mut self,
        tps: Option<&'a TSTypeParameterDeclaration<'a>>,
        params: &'a FormalParameters<'a>,
        ret: Option<&'a TSType<'a>>,
    ) -> Option<crate::infer::GenericMember<'a>> {
        let predicate = matches!(ret, Some(TSType::TSTypePredicate(_)));
        let bound = tps.is_none_or(|tps| tps.params.iter().all(|p| self.composite.contains(&p.name.name.to_string())));
        // Under a composite instantiation every parameter here is bound
        // already, and the signature is the concrete one it resolves to.
        if bound && !predicate {
            return None;
        }
        Some(crate::infer::GenericMember {
            file: self.file,
            env: self.type_params.clone(),
            params: if bound { Vec::new() } else { tps.map(type_params_of).unwrap_or_default() },
            formal: params,
            decl: crate::infer::Decl {
                params: &params.items,
                rest: params.rest.as_ref().and_then(|r| crate::infer::generic::rest_type(r)),
                ret,
            },
        })
    }

    /// What the construct signatures nothing can invoke answer, which is the
    /// brand a layout carries: `Shape::brands` says what it is for.
    ///
    /// Resolved in the same scope the members are, so a generic brand's `T`
    /// is the argument the instantiation bound.
    fn brands_of(&mut self, members: &'a [TSSignature<'a>]) -> Vec<Ty> {
        let mut brands: Vec<Ty> = Vec::new();
        for m in members {
            let TSSignature::TSConstructSignatureDeclaration(c) = m else { continue };
            if !is_brand(c) {
                continue;
            }
            let sig = self.declared_signature(
                c.type_parameters.as_deref(),
                &c.params,
                c.return_type.as_ref().map(|a| &a.type_annotation),
            );
            brands.push(sig.ret);
        }
        merge_brands(brands, Vec::new())
    }

    /// A class read as a value: its constructor, carrying its statics.
    ///
    /// A class whose base is an expression carries the base signature's
    /// members as its statics: `Class<Self, S>` declares `Type` and `fields`
    /// beside its `new`, and `(typeof ConnectionError)["Type"]` is how
    /// Effect's `Schema.Union` reads what a member decodes to. The signature
    /// is on record the moment the base resolves, ahead of the hierarchy pass
    /// that hands it to the class; before the base resolves at all there is
    /// nothing to read, and whoever asked is told to ask again.
    pub(super) fn class_value_type(&mut self, key: &str) -> crate::ty::FnTy {
        // A member naming its own class's constructor, `static of(): typeof
        // C`, is read while the class's members still are: the constructor
        // has no parameters yet, so the signature is read again once it has.
        // Likewise, any `typeof C` read before `define_classes` has filled `C`
        // (e.g. during `declare_consts(ConstStage::Types)`) observes an empty
        // placeholder constructor and must not be cached as final.
        if self.defining_class.as_deref() == Some(key) || self.class_pending(key) {
            self.base_unfilled = true;
            self.sig_deferred = true;
        }
        let info = &self.a.classes[key];
        let mut sig = info.constructor_type();
        if sig.properties.is_none() {
            if let Some(surface) = self.a.class_base_signatures.get(key) {
                if info.ctor.is_none() && info.constructor_surface.is_none() {
                    sig = surface.clone();
                    sig.ret = Ty::Class(key.to_string());
                    sig.abstract_construct = info.is_abstract;
                } else {
                    sig.properties = surface.properties;
                }
            } else if self.pending_bases.iter().any(|k| k == key) {
                self.base_unfilled = true;
                self.sig_deferred = true;
            }
        }
        sig
    }

    /// The class as `this` reads it in a static member, a static initialiser
    /// or a static block.
    pub(super) fn class_this(&mut self, key: &str) -> Ty {
        Ty::Fn(Arc::new(self.class_value_type(key)))
    }

    /// What a static member takes as its receiver, where it takes one: the
    /// class as a value. A body that reads `this` does, and so does a static
    /// of a class evaluated where its function runs that names anything of
    /// that evaluation, a capture or the class itself, which it reaches
    /// through the receiver. Any other static stays the plain function it
    /// was.
    ///
    /// The type is the class's own constructor, which is not settled while
    /// its members are still being read, so this answers the constructor of
    /// nothing and `settle_static_receivers` writes the real one.
    fn static_receiver(&self, class: &Class<'a>, key: &str, f: &'a Function<'a>) -> Option<Ty> {
        let local = self.a.local_class_nodes.contains_key(&(self.scope, class.node_id()));
        let reaches = local
            && f.body.as_deref().is_some_and(|body| !self.free_vars(&f.params, &LamBody::Block(body)).is_empty());
        (reaches || super::closure::function_reads_receiver(f)).then(|| {
            let mut sig = crate::ty::FnTy::with_rest(Vec::new(), Ty::Class(key.to_string()), 0, false);
            sig.construct = true;
            Ty::Fn(Arc::new(sig))
        })
    }

    pub(super) fn settle_static_receivers(&mut self, key: &str) {
        let Some(info) = self.a.classes.get(key) else { return };
        let keys: Vec<String> = info
            .static_methods
            .values()
            .chain(info.static_getters.values())
            .chain(info.static_setters.values())
            .filter(|k| self.a.fns.get(*k).is_some_and(|sig| sig.receiver.is_some()))
            .cloned()
            .collect();
        if keys.is_empty() {
            return;
        }
        let this = self.class_this(key);
        for k in keys {
            if let Some(sig) = self.a.fns.get_mut(&k) {
                sig.receiver = Some(this.clone());
            }
        }
    }

    /// The one entry an overload set has, and the set recorded beside it.
    ///
    /// `None` where the widest cannot be built: a rest among them has no
    /// single arity to widen to, and a union of the parameters at some
    /// position may be more members than a cell has tags. Either way the
    /// member stays refused by name, which is the answer it had.
    pub(super) fn widest_signature(&mut self, sigs: Vec<crate::ty::FnTy>) -> Option<crate::ty::FnTy> {
        // One signature is its own widest, rest or no rest; it is here at
        // all so a generic one has a set for its syntax to be filed under.
        if let [only] = &sigs[..] {
            let mut widest = only.clone();
            let idx = self.a.fn_sets.len() as u32;
            self.a.fn_sets.push(vec![crate::infer::Overload {
                predicate: None,
                params: only.params.clone(),
                min_args: only.min_args,
                rest: only.rest,
                ret: only.ret.clone(),
            }]);
            widest.overloads = Some(idx);
            return Some(widest);
        }
        // A rest among them is widened to: the fixed positions are the
        // union per position, reading a rest's element past its fixed ones,
        // and the rest is the union of the rests' elements. `sql` is a
        // template tag `(strings, ...args)` beside `(value: string)`, and one
        // entry packing what is past the fixed positions takes both calls.
        // Unwrap fixed-tuple rests (`...args: []` / `...args: [A, B]`) on a
        // working copy so they widen as fixed positions while preserving the
        // original `sigs` in `overloads`.
        let mut work = sigs.clone();
        for s in &mut work {
            if s.rest
                && let Some(Ty::Tuple(_)) = s.params.last().map(Ty::inner)
            {
                s.rest = false;
                if let Some(last) = s.params.pop()
                    && let Ty::Tuple(tup) = last.inner()
                {
                    s.params.extend(tup.iter().cloned());
                }
            }
        }
        let mut has_rest = work.iter().any(|s| s.rest);
        let arity = work.iter().map(|s| s.params.len() - usize::from(s.rest)).max()?;
        let min = work.iter().map(|s| s.min_args).min()?;
        let mut params: Vec<Ty> = Vec::with_capacity(arity + usize::from(has_rest));
        for i in 0..arity {
            let mut at: Vec<Ty> = Vec::new();
            for s in &work {
                match s.argument_type(i) {
                    Some(p) => at.push(p),
                    // A signature that stops short leaves the position absent,
                    // which is what a caller writing fewer arguments passes.
                    None => {
                        if s.rest
                            && let Some(last) = s.params.last()
                        {
                            let pos = i.saturating_sub(s.params.len() - 1);
                            match last.inner() {
                                Ty::Sum(u) => {
                                    let members = self.a.sums[*u as usize].members.clone();
                                    for m in &members {
                                        match m.inner() {
                                            Ty::Tuple(tup) => {
                                                at.push(tup.get(pos).cloned().unwrap_or(Ty::Undef));
                                            }
                                            Ty::OpenTuple(ot) => {
                                                at.push(
                                                    ot.head
                                                        .get(pos)
                                                        .cloned()
                                                        .unwrap_or_else(|| ot.rest.clone()),
                                                );
                                            }
                                            Ty::Array(e) => at.push((**e).clone()),
                                            Ty::ArrayMin(inner, _) => match inner.inner() {
                                                Ty::Array(e) => at.push((**e).clone()),
                                                _ => at.push(Ty::Undef),
                                            },
                                            _ => at.push(Ty::Undef),
                                        }
                                    }
                                }
                                Ty::OpenTuple(ot) => {
                                    at.push(
                                        ot.head
                                            .get(pos)
                                            .cloned()
                                            .unwrap_or_else(|| ot.rest.clone()),
                                    );
                                }
                                Ty::ArrayMin(inner, _) => match inner.inner() {
                                    Ty::Array(e) => at.push((**e).clone()),
                                    _ => at.push(Ty::Undef),
                                },
                                _ => at.push(Ty::Undef),
                            }
                        } else {
                            at.push(Ty::Undef);
                        }
                    }
                }
            }
            params.push(self.join_types(at)?);
        }
        if has_rest {
            let mut elems: Vec<Ty> = Vec::new();
            let mut saw_empty_tuple_sum = false;
            let push_seq = |ty: &Ty, out: &mut Vec<Ty>, allow_tuple: bool| match ty.inner() {
                Ty::Array(e) => out.push((**e).clone()),
                Ty::ArrayMin(inner, _) => {
                    if let Ty::Array(e) = inner.inner() {
                        out.push((**e).clone());
                    }
                }
                Ty::OpenTuple(ot) => {
                    out.extend(ot.head.iter().cloned());
                    out.push(ot.rest.clone());
                }
                Ty::Tuple(tup) if allow_tuple => {
                    out.extend(tup.iter().cloned());
                }
                _ => {}
            };
            for s in &work {
                if s.rest
                    && let Some(last) = s.params.last()
                {
                    match last.inner() {
                        Ty::Sum(u) => {
                            let members = self.a.sums[*u as usize].members.clone();
                            if !members.is_empty()
                                && members.iter().all(|m| {
                                    matches!(
                                        m.inner(),
                                        Ty::Tuple(_)
                                            | Ty::OpenTuple(_)
                                            | Ty::Array(_)
                                            | Ty::ArrayMin(..)
                                    )
                                })
                            {
                                saw_empty_tuple_sum = true;
                                for m in &members {
                                    push_seq(m, &mut elems, true);
                                }
                            }
                        }
                        _ => push_seq(last, &mut elems, false),
                    }
                }
            }
            // A tuple rest is a fixed arity wearing a rest's syntax and
            // widens to nothing here; the set stays refused by name unless
            // every rest came from empty-tuple sum members.
            if elems.is_empty() {
                if saw_empty_tuple_sum {
                    has_rest = false;
                } else {
                    return None;
                }
            } else {
                let elem = self.join_types(elems)?;
                params.push(Ty::Array(Arc::new(elem)));
            }
        }
        let ret = self.join_types(sigs.iter().map(|s| s.ret.clone()).collect())?;
        let overloads: Vec<crate::infer::Overload> = sigs
            .iter()
            .map(|s| crate::infer::Overload {
                predicate: None,
                params: s.params.clone(),
                min_args: s.min_args,
                rest: s.rest,
                ret: s.ret.clone(),
            })
            .collect();
        let idx = self.a.fn_sets.len() as u32;
        self.a.fn_sets.push(overloads);
        let mut widest = crate::ty::FnTy::with_rest(params, ret, min, has_rest);
        widest.overloads = Some(idx);
        Some(widest)
    }

    /// The one type a set of them widens to, or `None` where there is none a
    /// value can be held as.
    pub(super) fn join_types(&mut self, mut ts: Vec<Ty>) -> Option<Ty> {
        ts.dedup();
        if ts.len() == 1 {
            return ts.pop();
        }
        let first = ts[0].clone();
        if ts.iter().all(|t| *t == first) {
            return Some(first);
        }
        let mut u = UnionParts::default();
        for t in ts {
            self.collect_member(t, &mut u);
        }
        let joined = self.assemble_union(Span::default(), u);
        // A union with no cell to hold it is not a type a parameter can have,
        // and `sum_slots` is what says so: seven tags, and a member that is
        // neither a pointer nor a number has no slot at all. Where every
        // member boxes into `unknown`, widen to `unknown` as `assemble_union`
        // does for oversized unions.
        match joined.inner() {
            Ty::Sum(i) => {
                let ms = self.a.sums[*i as usize].members.clone();
                if crate::ty::sum_slots(&ms).is_some() {
                    Some(joined.clone())
                } else if ms.iter().all(|m| {
                    *m == Ty::Unknown || *m == Ty::Described || self.compatible(m, &Ty::Unknown)
                }) {
                    Some(Ty::Unknown)
                } else {
                    None
                }
            }
            _ => Some(joined),
        }
    }

    /// The same, for `extend.rs`, which builds the fields an augmentation
    /// contributes and has nowhere else to get them from.
    /// The members an augmentation's bases give it, read off the bases'
    /// declarations where `define_types` has not reached them yet: an
    /// augmentation is merged while the module it augments is defined, and
    /// a middleware's variables interface is usually declared in a file
    /// that imports that module, so after it.
    pub(super) fn augmentation_base_fields(&mut self, extends: &'a [TSInterfaceHeritage<'a>]) -> Vec<Field> {
        let mut out: Vec<Field> = Vec::new();
        for h in extends {
            let Some(base) = self.heritage_shape(h) else { continue };
            for f in self.interface_fields_now(base, &mut Vec::new()) {
                match out.iter().position(|b| b.name == f.name) {
                    Some(i) => out[i] = f,
                    None => out.push(f),
                }
            }
        }
        out
    }

    fn interface_fields_now(&mut self, idx: u32, seen: &mut Vec<u32>) -> Vec<Field> {
        let shape = &self.a.shapes[idx as usize];
        if self.interfaces_done.contains(&idx) || !shape.fields.is_empty() || seen.contains(&idx) {
            return shape.fields.clone();
        }
        let Some((file, _, d)) = self.interface_declarations.get(&idx).cloned() else {
            return shape.fields.clone();
        };
        seen.push(idx);
        let here = std::mem::replace(&mut self.file, file);
        let mut fields: Vec<Field> = Vec::new();
        for h in &d.extends {
            let Some(base) = self.heritage_shape(h) else { continue };
            for f in self.interface_fields_now(base, seen) {
                match fields.iter().position(|b| b.name == f.name) {
                    Some(i) => fields[i] = f,
                    None => fields.push(f),
                }
            }
        }
        let outer = self.cur_shape.replace(idx);
        self.in_progress_fields.push((idx, fields.clone()));
        let own = self.signature_fields(&d.body.body);
        self.in_progress_fields.pop();
        self.cur_shape = outer;
        self.file = here;
        for f in own {
            match fields.iter().position(|b| b.name == f.name) {
                Some(i) => fields[i] = f,
                None => fields.push(f),
            }
        }
        fields
    }

    pub(super) fn signature_fields_pub(
        &mut self,
        members: &'a [TSSignature<'a>],
    ) -> Vec<Field> {
        self.signature_fields(members)
    }

    fn signature_fields(&mut self, members: &'a [TSSignature<'a>]) -> Vec<Field> {
        self.signature_fields_inner(members, None)
    }

    fn signature_fields_inner(&mut self, members: &'a [TSSignature<'a>], resolved: Option<&crate::ty::FnTy>) -> Vec<Field> {
        // Method signatures repeating one name are that member's overload set,
        // the same way repeated call signatures are the type's. A layout has
        // one slot for a name, so they are gathered before any is resolved and
        // the slot takes the widest of them; resolving them one at a time gave
        // `Pipeable` twenty fields called `pipe`, and every interface
        // extending it was told the name was two types at once.
        let mut overloads: HashMap<String, Vec<&'a TSMethodSignature<'a>>> =
            HashMap::default();
        for m in members {
            if let TSSignature::TSMethodSignature(m2) = m
                && let Some(name) = self.key_name(&m2.key)
            {
                overloads.entry(name).or_default().push(m2);
            }
        }
        // Resolve property signatures first so method signatures in the same
        // interface can resolve `this["prop"]` / `Self["prop"]` through
        // `in_progress_fields`, while preserving declaration order in `fields`.
        let mut prop_fields: HashMap<usize, Field> = HashMap::default();
        for (idx, m) in members.iter().enumerate() {
            if let TSSignature::TSPropertySignature(p) = m {
                let Some(name) = self.key_name(&p.key) else {
                    // Nothing names it *yet*: a `declare const` in another
                    // file is what a brand's spelling comes from, and a
                    // file read before that one has no answer. The
                    // instantiation around this is provisional, which is
                    // what a base with no members already says.
                    self.key_unnamed = true;
                    self.err(
                        p.span,
                        "a computed property name is a name only where its type is one \
                         literal; this one has no name until the program runs, so there \
                         is no slot for it to be at",
                    );
                    continue;
                };
                let Some(ann) = &p.type_annotation else {
                    self.err(p.span, "property needs a type annotation");
                    continue;
                };
                let mut ty = self.resolve(&ann.type_annotation);
                if p.optional {
                    ty = ty.opt_with(Nullish::UNDEF);
                }
                let field = Field { optional: p.optional, name, ty, repr: Repr::Int };
                if let Some((id, fs)) = self.in_progress_fields.last_mut()
                    && self.cur_shape == Some(*id)
                {
                    match fs.iter().position(|b| b.name == field.name) {
                        Some(i) => fs[i] = field.clone(),
                        None => fs.push(field.clone()),
                    }
                }
                prop_fields.insert(idx, field);
            }
        }
        let mut done: HashSet<String> = HashSet::default();
        let mut fields: Vec<Field> = Vec::new();
        for (idx, m) in members.iter().enumerate() {
            match m {
                TSSignature::TSCallSignatureDeclaration(_) if resolved.is_some_and(|s| !s.construct) => {}
                TSSignature::TSConstructSignatureDeclaration(_) if resolved.is_some_and(|s| s.construct) => {}
                TSSignature::TSPropertySignature(_) => {
                    if let Some(field) = prop_fields.remove(&idx) {
                        fields.push(field);
                    }
                }
                TSSignature::TSMethodSignature(m2) => {
                    let Some(name) = self.key_name(&m2.key) else { continue };
                    if !done.insert(name.clone()) {
                        continue;
                    }
                    let decls = overloads.get(&name).cloned().unwrap_or_default();
                    let mut pairs: Vec<(crate::ty::FnTy, Option<crate::infer::GenericMember<'a>>)> = decls
                        .iter()
                        .map(|d| {
                            let sig = self.declared_signature_with_this(
                                d.type_parameters.as_deref(),
                                d.this_param.as_deref(),
                                &d.params,
                                d.return_type.as_ref().map(|a| &a.type_annotation),
                            );
                            let generic = self.generic_member(
                                d.type_parameters.as_deref(),
                                &d.params,
                                d.return_type.as_ref().map(|a| &a.type_annotation),
                            );
                            (sig, generic)
                        })
                        .collect();
                    // When an interface method has multiple overloads and some
                    // reference unsupported/errored types (e.g. WebGL overloads
                    // beside 2D/WebGPU overloads on `ICanvas.getContext`), drop
                    // the errored overloads so the valid ones remain callable.
                    if pairs.len() > 1 {
                        let valid: Vec<_> = pairs
                            .iter()
                            .filter(|(s, _)| {
                                !self.ty_has_error(&s.ret)
                                    && !s.params.iter().any(|p| self.ty_has_error(p))
                            })
                            .cloned()
                            .collect();
                        if !valid.is_empty() {
                            pairs = valid;
                        }
                    }
                    let (mut sigs, generics): (Vec<_>, Vec<_>) = pairs.into_iter().unzip();
                    let widest = match sigs.len() {
                        0 => None,
                        1 if generics[0].is_none() => sigs.pop(),
                        _ => self.widest_signature(sigs),
                    };
                    let Some(sig) = widest else {
                        self.err(
                            m2.span,
                            format!(
                                "`{name}` is declared as overloads with no one entry                                  to widen to, and a slot holds one closure with one                                  entry"
                            ),
                        );
                        continue;
                    };
                    if generics.iter().any(Option::is_some)
                        && let Some(set) = sig.overloads
                    {
                        self.generic_sets.insert(set, generics);
                    }
                    // `setup?(ctx): void` is optional the same way
                    // `setup?: (ctx) => void` is. Dropping the mark made
                    // every literal that left one out miss a required
                    // property.
                    let mut ty = Ty::Fn(Arc::new(method_receiver(sig)));
                    if m2.optional {
                        ty = ty.opt_with(Nullish::UNDEF);
                    }
                    let field = Field { optional: m2.optional, name, ty, repr: Repr::Int };
                    if let Some((id, fs)) = self.in_progress_fields.last_mut()
                        && self.cur_shape == Some(*id)
                    {
                        match fs.iter().position(|b| b.name == field.name) {
                            Some(i) => fs[i] = field.clone(),
                            None => fs.push(field.clone()),
                        }
                    }
                    fields.push(field);
                }
                TSSignature::TSIndexSignature(_) => {}
                // A brand is not a member: `brands_of` reads it and the layout
                // carries it, and there is no entry for a layout to be missing.
                TSSignature::TSConstructSignatureDeclaration(c) if is_brand(c) => {}
                other => self.err(
                    other.span(),
                    format!("{} is outside the supported subset", member_kind(other)),
                ),
            }
        }
        fields
    }

    pub(super) fn formdata_ty(&mut self) -> Ty {
        Ty::FormData(self.intern_sum(vec![Ty::Str, Ty::File]))
    }

    fn ty_has_error(&self, t: &Ty) -> bool {
        fn walk(a: &Analysis, t: &Ty, depth: usize) -> bool {
            if depth > 16 { return false; }
            if *t == Ty::Error { return true; }
            match t {
                Ty::Sum(u) => a.sums.get(*u as usize).is_some_and(|s| s.members.iter().any(|m| walk(a, m, depth + 1))),
                Ty::Opt(inner, _) | Ty::Array(inner) | Ty::Dict(inner) | Ty::Set(inner) | Ty::Promise(inner) => {
                    walk(a, inner, depth + 1)
                }
                Ty::Map(k, v) => walk(a, k, depth + 1) || walk(a, v, depth + 1),
                Ty::Tuple(ts) => ts.iter().any(|x| walk(a, x, depth + 1)),
                Ty::Fn(sig) => {
                    walk(a, &sig.ret, depth + 1) || sig.params.iter().any(|p| walk(a, p, depth + 1))
                }
                _ => false,
            }
        }
        walk(&self.a, t, 0)
    }

    /// Containers give recursion a finite representation: their element type
    /// can refer to a reserved union without embedding that union's layout.
    fn in_type_container<R>(&mut self, resolve: impl FnOnce(&mut Self) -> R) -> R {
        self.type_container_depth += 1;
        let ty = resolve(self);
        self.type_container_depth -= 1;
        ty
    }

    /// Reserve the same tagged type for every occurrence before resolving its
    /// members. Generic and ordinary aliases share this path and cache.
    fn recursive_container_union(
        &mut self,
        key: InstantiationKey,
        body: &'a TSType<'a>,
        span: Span,
    ) -> Ty {
        if let Some((ty, pending)) = self.alias_sums.get(&key).cloned() {
            if pending.is_some_and(|depth| self.type_container_depth <= depth) {
                self.err(span, format!("`{}` has an unguarded recursive alias", key.1));
                return Ty::Error;
            }
            return ty;
        }
        let index = self.a.sums.len() as u32;
        let reserved = Ty::Sum(index);
        self.a.sums.push(SumInfo { members: Vec::new() });
        self.alias_sums.insert(key.clone(), (reserved.clone(), Some(self.type_container_depth)));
        if let Some(log) = &mut self.fresh_instances {
            log.push(key.clone());
        }
        let built = self.resolve(body);
        let mut members = self.a.tagged_members(built.inner())
            .unwrap_or_else(|| vec![built.inner().clone()]);
        if let Ty::Opt(_, nullish) = &built {
            if nullish.null { members.push(Ty::Null); }
            if nullish.undef { members.push(Ty::Undef); }
        }
        members.sort();
        members.dedup();
        // A string, a number, a boolean, `null`, an array of itself and a
        // record of itself is a JSON document, which is the cell: the same six
        // shapes under the same tags `JSON.parse` builds. Written as one alias
        // it was a sum of its own that nothing `JSON.parse` answered fitted,
        // where the same type spelled as three aliases already was the cell.
        let collapsed = self.collapse_json_document_sum(index, &members);
        self.a.sums[index as usize].members = members;
        self.note_sum(index);
        if let Some(cell) = collapsed {
            self.alias_sums.insert(key, (cell.clone(), None));
            return cell;
        }
        // Absorbing unknown does not require an extra tagged type at uses of
        // the alias. The reservation still describes recursive references.
        let answer = if built == Ty::Unknown { built } else { reserved };
        self.alias_sums.insert(key, (answer.clone(), None));
        answer
    }

    /// The same reservation where the alias is itself the container and what
    /// it holds names it: `type Tree = { [k: string]: string | Tree }`. The
    /// sum reserved is what the container holds, and every occurrence of the
    /// alias is the container over it.
    fn recursive_container_alias(
        &mut self,
        key: InstantiationKey,
        body: &'a TSType<'a>,
        span: Span,
    ) -> Ty {
        if let Some((ty, pending)) = self.alias_sums.get(&key).cloned() {
            if pending.is_some_and(|depth| self.type_container_depth <= depth) {
                self.err(span, format!("`{}` has an unguarded recursive alias", key.1));
                return Ty::Error;
            }
            return ty;
        }
        let index = self.a.sums.len() as u32;
        let held = Box::new(Ty::Sum(index));
        self.a.sums.push(SumInfo { members: Vec::new() });
        let container = match Self::cycle_shape(body) {
            Ty::Array(_) => Ty::Array(Arc::from(held)),
            _ => Ty::Dict(Arc::from(held)),
        };
        self.alias_sums.insert(key.clone(), (container.clone(), Some(self.type_container_depth)));
        if let Some(log) = &mut self.fresh_instances {
            log.push(key.clone());
        }
        let built = self.resolve(body);
        let (Ty::Array(element) | Ty::Dict(element)) = &built else {
            self.err(span, format!("`{}` names itself and does not come to an array or a record of what it holds", key.1));
            return Ty::Error;
        };
        let mut members = self.a.tagged_members(element.inner())
            .unwrap_or_else(|| vec![element.inner().clone()]);
        if let Ty::Opt(_, nullish) = &**element {
            if nullish.null { members.push(Ty::Null); }
            if nullish.undef { members.push(Ty::Undef); }
        }
        members.sort();
        members.dedup();
        self.a.sums[index as usize].members = members;
        self.note_sum(index);
        // What it holds came to `unknown`, which already holds a record and
        // an array of itself, so the alias is the container of that.
        let answer = if **element == Ty::Unknown { built } else { container };
        self.alias_sums.insert(key, (answer.clone(), None));
        answer
    }

    fn signature_index(&mut self, members: &'a [TSSignature<'a>]) -> Option<Ty> {
        let mut value = None;
        for member in members {
            if let TSSignature::TSIndexSignature(ix) = member {
                let key = self.resolve(&ix.parameter.type_annotation.type_annotation);
                let keys = self.property_key_ty(ix.span);
                if !self.compatible(&key, &keys) {
                    self.err(ix.span, format!("an index signature's keys must be strings, numbers or symbols; `{key}` is not"));
                    continue;
                }
                let ty = self.in_type_container(|this| this.resolve(&ix.type_annotation.type_annotation));
                if let Some(previous) = &value {
                    if *previous != ty { self.err(ix.span, "duplicate index signatures disagree about their value type"); }
                } else { value = Some(ty); }
            }
        }
        value
    }

    fn index_value(&mut self, members: &'a [TSSignature<'a>]) -> Option<Ty> {
        if !matches!(members, [TSSignature::TSIndexSignature(_)]) { return None; }
        self.signature_index(members)
    }

    fn merge_index_value(&mut self, own: Option<Ty>, base: Option<Ty>, span: Span) -> Option<Ty> {
        match (own, base) {
            (Some(own), Some(base)) => { self.check(span, &own, &base); Some(own) }
            (own, base) => own.or(base),
        }
    }

    /// Interns an anonymous object layout, so `{x, y}` and `{y, x}` written in
    /// two places are one type with one field order.
    ///
    /// The fields arrive in the order they were written, which is the order
    /// `Object.keys` has to answer in, and are laid out sorted, which is what
    /// makes a field offset well defined for both spellings.
    /// `{ status: "fulfilled"; value: T } | { status: "rejected"; reason: Error }`,
    /// which is what `Promise.allSettled` answers with. An ordinary
    /// discriminated union, built here rather than written by the program.
    pub(super) fn settled_union(&mut self, value: Ty) -> Ty {
        let ok = self.intern_shape(vec![
            Field {
                optional: false,
                name: "status".into(),
                ty: Ty::StrLit("fulfilled".into()),
                repr: Repr::F64,
            },
            Field { optional: false, name: "value".into(), ty: value, repr: Repr::F64 },
        ]);
        let bad = self.intern_shape(vec![
            Field {
                optional: false,
                name: "status".into(),
                ty: Ty::StrLit("rejected".into()),
                repr: Repr::F64,
            },
            Field { optional: false, name: "reason".into(), ty: Ty::Class("Error".into()), repr: Repr::F64 },
        ]);
        self.union_of(
            "status",
            vec![
                ("fulfilled".into(), FieldOwner::Shape(ok)),
                ("rejected".into(), FieldOwner::Shape(bad)),
            ],
        )
            .expect("two members make a union")
    }

    /// The standard result variants are ordinary object types. In particular,
    /// an absent yield discriminator remains absent when the field is read.
    pub(super) fn iterator_result_variant(&mut self, value: Ty, done: bool) -> Ty {
        // `value` before `done`, which is the order the objects a step makes
        // have in node, and so the order printing one shows.
        let discriminator = Ty::BoolLit(done);
        Ty::Shape(self.intern_shape(vec![
            Field { optional: false, name: "value".into(), ty: value, repr: Repr::F64 },
            Field { optional: !done, name: "done".into(), ty: if done { discriminator } else { discriminator.opt() }, repr: Repr::F64 },
        ]))
    }

    pub(super) fn property_key_ty(&mut self, span: Span) -> Ty {
        let mut parts = UnionParts::default();
        for member in [Ty::Str, Ty::Num, Ty::Symbol] {
            self.collect_member(member, &mut parts);
        }
        self.assemble_union(span, parts)
    }

    fn union_ty(&mut self, span: Span, types: &'a [TSType<'a>]) -> Ty {
        let mut u = UnionParts::default();
        for m in types {
            let r = self.resolve(m);
            self.collect_member(r, &mut u);
        }
        self.assemble_union(span, u)
    }

    /// The type a collected set of members makes, once the nullish part and
    /// the string literals have been separated out.
    ///
    /// It is the tail of `union_ty` and it has a second caller: `T[K]` over a
    /// set of keys is the union of what each names, and that union has to be
    /// built the same way or two spellings of one type would not be equal.
    pub(super) fn assemble_union(&mut self, span: Span, u: UnionParts) -> Ty {
        let UnionParts { n, mut lits, mut nums, mut members } = u;
        if members.contains(&Ty::Any) { return Ty::Any; }
        if members.contains(&Ty::Error)
            && self.graph.unit(self.file).program.source_type.is_typescript_definition()
        {
            return Ty::Any;
        }
        Self::normalize_boolean_members(&mut members);
        // A class beside a class it derives from is the base, which is what
        // `either` answers for two arms: an instance of either is laid out as
        // the base and dispatches through its table. Kept as two members, an
        // aliased test narrowing a `Socket` to `Socket | TLSSocket` left a sum
        // with no method on it at all.
        let classes: Vec<String> = members.iter().filter_map(|m| match m {
            Ty::Class(c) => Some(c.clone()),
            _ => None,
        }).collect();
        if classes.len() > 1 {
            members.retain(|m| match m {
                Ty::Class(c) => !classes.iter().any(|b| b != c && crate::infer::Infer::derives_from(&self.a, c, b)),
                _ => true,
            });
        }
        // `symbol` swallows a unique symbol the way `string` swallows a
        // string literal: a symbol beside the type it is one of is that type.
        if members.contains(&Ty::Symbol) {
            members.retain(|m| !matches!(m, Ty::UniqueSym(_)));
        }
        if !lits.is_empty() {
            lits.sort();
            lits.dedup();
            if !members.contains(&Ty::Str) {
                let set = if lits.len() == 1 {
                    Ty::StrLit(lits[0].clone())
                } else {
                    Ty::StrSet(lits)
                };
                members.push(set);
            }
        }
        // The same for the numeric ones, and `number` in the union swallows
        // them for the reason `string` swallows a string literal: a set beside
        // the type it is a set of is that type.
        if !nums.is_empty() {
            nums.sort_unstable();
            nums.dedup();
            if !members.contains(&Ty::Num) {
                members.push(Ty::NumSet(nums));
            }
        }
        // More views than a sum has tags for, node's `NodeJS.ArrayBufferView`
        // naming all thirteen, are held as the layout every view shares, which
        // is `ArrayBufferView` written bare.
        let is_view = |m: &Ty| matches!(m, Ty::TypedArray(_) | Ty::DataView);
        if members.iter().filter(|m| is_view(m)).count() > 1 && crate::ty::sum_slots(&members).is_none() {
            members.retain(|m| !is_view(m));
            let view = self.array_buffer_view_ty(None);
            if !members.contains(&view) {
                members.push(view);
            }
        }
        // A container of string literals beside the same container of
        // strings is that container: `Record<string, "a" | "b">` holds the
        // same words `Record<string, string>` does, so beside it the union says
        // nothing more, and a sum of the two would tag one table two ways.
        let widened = |t: &Ty| {
            let wide = |e: &Ty| matches!(e, Ty::StrLit(_) | Ty::StrSet(_)).then_some(Ty::Str);
            match t {
                Ty::Dict(e) => wide(e).map(|e| Ty::Dict(Arc::new(e))),
                Ty::Array(e) => wide(e).map(|e| Ty::Array(Arc::new(e))),
                _ => None,
            }
        };
        let wider: Vec<Ty> = members.iter().filter_map(widened).filter(|w| members.contains(w)).collect();
        members.retain(|m| widened(m).is_none_or(|w| !wider.contains(&w)));
        // `T[] | [T, ...T[]]` is `T[]`, and multiple minimum-length refinements
        // over the same array collapse to the smallest minimum length.
        let plain_arrays: Vec<Ty> = members
            .iter()
            .filter(|m| matches!(m, Ty::Array(_)))
            .cloned()
            .collect();
        if !plain_arrays.is_empty() {
            members.retain(|m| !matches!(m, Ty::ArrayMin(inner, _) if plain_arrays.contains(inner.as_ref())));
        }
        let mut merged_mins: Vec<Ty> = Vec::with_capacity(members.len());
        for m in members.drain(..) {
            if let Ty::ArrayMin(inner, k) = m {
                if let Some(Ty::ArrayMin(_, prev_k)) = merged_mins
                    .iter_mut()
                    .find(|x| matches!(x, Ty::ArrayMin(prev_inner, _) if prev_inner == &inner))
                {
                    *prev_k = (*prev_k).min(k);
                } else {
                    merged_mins.push(Ty::ArrayMin(inner, k));
                }
            } else {
                merged_mins.push(m);
            }
        }
        members = merged_mins;
        // A union holding `unknown` beside shapes `unknown` already holds is
        // `unknown`: the cell tags every one of them, so there is nothing the
        // union says that the cell does not. It is an ordinary simplification
        // and it is also what closes a cycle of aliases, `JSONValue` naming
        // itself through a record and an array and settling here.
        //
        // Only where every member fits. A member with no tag in that space
        // stays a union of its own, because widening it into the cell is the
        // refusal `describable` already gives.
        // A union that names every shape the tagged cell holds and no others is
        // that cell. Only inside an alias that named itself: written out by
        // hand it is a union of six things and stays one, because the cell
        // admits a seventh, the described box, and answering it would take a
        // `Date` where `tsc` will not.
        //
        // Every member here is a resolved type, the occurrences of the aliases
        // in the cycle included: each of those stood for its own shape rather
        // than for the cell, so a cycle missing one of the six is missing a
        // member here and is refused. `type JsonArray = (JsonPrimitive |
        // JsonArray)[]` is the one that catches, having no record in it.
        //
        // `null` is not in `members` at this point: it is one of the two the
        // nullish part carries, and it is a member of the cell, so it is put
        // back before the two lists are compared.
        let is_cell = !self.recursed.is_empty() && {
            let mut ms = members.clone();
            if let Some(cell) = self.a.cell_sum {
                for m in &mut ms {
                    match m {
                        Ty::Array(e) if **e == Ty::Sum(cell) => {
                            *m = Ty::Array(Arc::new(Ty::Unknown));
                        }
                        Ty::Dict(e) if **e == Ty::Sum(cell) => {
                            *m = Ty::Dict(Arc::new(Ty::Unknown));
                        }
                        _ => {}
                    }
                }
            }
            if n.null {
                ms.push(Ty::Null);
            }
            let mut want = crate::ty::unknown_members();
            ms.sort();
            ms.dedup();
            want.sort();
            ms == want
        };
        // `unknown` beside anything is `unknown`: the cell is the widest type
        // a value here can have, so a union with one in it says nothing the
        // cell does not. That is `tsc`'s own simplification, and without it
        // `string | unknown` was a sum of two whose `unknown` member no plain
        // `unknown` fitted.
        // Each member beside it is then held in one, so each is boxed the way
        // a value going into an `unknown` is: an array read out of a union
        // with one is an array the box has to describe.
        if members.contains(&Ty::Unknown) {
            for m in &members {
                if *m != Ty::Unknown {
                    self.compatible(m, &Ty::Unknown);
                }
            }
            return Ty::Unknown;
        }
        if is_cell {
            // The cell's own member list rather than `unknown`, which is that
            // list plus the described box. The box is why the two cannot be the
            // same type here: `unknown` takes a `Date` and a JSON document does
            // not, and answering `unknown` compiles `const j: JSONValue = new
            // Date()`, which `tsc` rejects.
            //
            // `null` goes back in as a member because a sum holds it at tag
            // zero; wrapping the rest in an option instead would be a second
            // representation of the same set.
            self.cells += 1;
            return Ty::Sum(self.cell_sum());
        }
        // A one-step unfolding of `cell_sum` (`string | number | boolean | null
        // | cell[] | Record<string, cell>`) has the exact same six members as
        // `cell_sum`; keeping `null` outside would create a second
        // representation (`sum#N | null`) of the same set.
        if n.null
            && let Some(cell) = self.a.cell_sum
        {
            let cell_ty = Ty::Sum(cell);
            let has_cell_container = members.iter().any(|m| match m {
                Ty::Array(e) | Ty::Dict(e) => **e == cell_ty,
                _ => false,
            });
            let mut ms: Vec<Ty> = if has_cell_container {
                members
                    .iter()
                    .map(|m| match m {
                        Ty::Array(e) if **e == Ty::Any => Ty::Array(Arc::new(cell_ty.clone())),
                        Ty::Dict(e) if **e == Ty::Any => Ty::Dict(Arc::new(cell_ty.clone())),
                        other => other.clone(),
                    })
                    .collect()
            } else {
                members.clone()
            };
            ms.push(Ty::Null);
            ms.sort();
            ms.dedup();
            if ms == self.a.sums[cell as usize].members {
                return if n.undef { cell_ty.opt_with(Nullish::UNDEF) } else { cell_ty };
            }
        }
        // `object` beside an array or a record of its own holds them as its
        // own: an `unknown[]` and a record of `unknown`s are how the cell
        // holds any array and any record, read through the element operations
        // each carries, so a second array member would be a second tag for one
        // kind of value. Hono's `JSONObject` is `{ [k]: ... | JSONArray |
        // JSONObject | object }`, and a store of `[1, "x"]` into it read back
        // as `undefined` while the two tags disagreed.
        let object = members.contains(&Ty::Described);
        for (kind, cell) in [(0, Ty::Array(Arc::new(Ty::Unknown))), (1, Ty::Dict(Arc::new(Ty::Unknown)))] {
            if !object || !members.contains(&cell) {
                continue;
            }
            let own = |m: &Ty| match (kind, m) {
                (0, Ty::Array(e)) | (1, Ty::Dict(e)) => !matches!(**e, Ty::Unknown | Ty::Any),
                _ => false,
            };
            for m in members.clone().iter().filter(|m| own(m)) {
                self.compatible(m, &Ty::Unknown);
            }
            members.retain(|m| !own(m));
        }
        // Two records of different values have the record of either beside
        // them. A record is a table, and that every value in one is a string
        // or every value an array is a fact about what the program put there,
        // which no table carries: Hono's query parser is one `Record<string,
        // string> | Record<string, string[]>` made empty and filled one way or
        // the other. A table made where the union is wanted is the third, so a
        // store of either value has somewhere to go.
        let records: Vec<Ty> = members.iter().filter_map(|m| match m {
            Ty::Dict(v) if !matches!(**v, Ty::Unknown | Ty::Any) => Some((**v).clone()),
            _ => None,
        }).collect();
        if records.len() >= 2 {
            let mut parts = UnionParts::default();
            for v in records {
                self.collect_member(v, &mut parts);
            }
            let either = Ty::Dict(Arc::new(self.assemble_union(span, parts)));
            if !members.contains(&either) {
                members.push(either);
            }
        }
        // `object` is the box, which holds whatever it describes. Where the
        // members beside it are more than a cell has tags for, each a box can
        // hold goes into it, as it would going into an `unknown`: Hono's
        // `JSONObject` names a function and a symbol beside `object`, eight
        // in all, and with no slot for any of them every store was bare.
        if object && crate::ty::sum_slots(&members).is_none() {
            for m in members.clone().iter().filter(|m| crate::ty::boxable(m)) {
                self.compatible(m, &Ty::Unknown);
            }
            members.retain(|m| !crate::ty::boxable(m));
        }
        match members.len() {
            0 => match (n.null, n.undef) {
                (false, false) => Ty::Never,
                (true, false) => Ty::Null,
                (false, true) => Ty::Undef,
                (true, true) => Ty::Null.opt_with(n),
            },
            1 => opt_if(members.pop().expect("one member"), n),
            _ => {
                // A union of object layouts that a field tells apart needs no
                // cell: the layout is the value and the tag is already in its
                // header. That is the case worth keeping separate, because it
                // is the one that costs nothing.
                //
                // A class is one of those layouts. `type AST = Declaration |
                // Null | ...` is a union of classes wherever an interface
                // stands beside a class of its name, and taking only shapes
                // made twenty-one of Effect's arms a `Sum` with no tag a
                // program could read.
                let is_dts_or_js = self.graph.unit(self.file).program.source_type.is_typescript_definition()
                    || self.graph.unit(self.file).program.source_type.is_javascript();
                let make_sum = |me: &mut Self, members: Vec<Ty>| -> Ty {
                    if is_dts_or_js && crate::ty::sum_slots(&members).is_none() {
                        for m in &members {
                            if *m != Ty::Unknown && *m != Ty::Described {
                                me.compatible(m, &Ty::Unknown);
                            }
                        }
                        return Ty::Unknown;
                    }
                    Ty::Sum(me.intern_sum(members))
                };
                let ty = if members.iter().all(|m| matches!(m, Ty::Shape(_) | Ty::Class(_))) {
                    let with_spans: Vec<(Span, Ty)> =
                        members.iter().map(|m| (span, m.clone())).collect();
                    self.build_union(span, &with_spans)
                        .or_else(|| {
                            let deduped = self.dedup_tagged_union_members(span, &members)?;
                            let ds: Vec<(Span, Ty)> = deduped.into_iter().map(|m| (span, m)).collect();
                            self.build_union(span, &ds)
                        })
                        .unwrap_or_else(|| make_sum(self, members))
                } else {
                    make_sum(self, members)
                };
                if ty == Ty::Unknown {
                    return Ty::Unknown;
                }
                opt_if(ty, n)
            }
        }
    }

    /// One resolved member, sorted into the three things a member can be.
    ///
    /// A nested union flattens rather than nesting: `(A | B) | C` and
    /// `A | (B | C)` are both `A | B | C`, so the tag a value carries does not
    /// depend on how the type was spelled.
    pub(super) fn collect_member(&mut self, r: Ty, u: &mut UnionParts) {
        match r {
            Ty::Null => u.n.null = true,
            Ty::Undef | Ty::Void => u.n.undef = true,
            // A member that cannot happen contributes nothing to the layout.
            Ty::Never => {}
            Ty::StrLit(v) => u.lits.push(v),
            Ty::StrSet(vs) => u.lits.extend(vs),
            Ty::NumSet(vs) => u.nums.extend(vs),
            Ty::Opt(inner, m) => {
                u.n = u.n.union(m);
                self.collect_member(Arc::unwrap_or_clone(inner), u);
            }
            Ty::Sum(i) => {
                for t in self.a.sums[i as usize].members.clone() {
                    self.collect_member(t, u);
                }
            }
            // A union among the members is its members: `Leaf | Composite`
            // where `Composite` is `Pair | Many` is the three, which is what
            // a `&` distributed over it answers one member at a time.
            Ty::Union(i) => {
                let members: Vec<Ty> =
                    self.a.unions[i as usize].members.iter().map(|(_, o)| self.a.member_ty(o)).collect();
                for t in members {
                    self.collect_member(t, u);
                }
            }
            // A promise of one type beside a promise of another is a
            // promise of either: nothing writes into one, so `Promise<A> |
            // Promise<B>` is read as `Promise<A | B>` is, and a member of the
            // one is a member of the other. Kept as two they would be two
            // tags over one runtime object that `then`, `catch` and `await`
            // each had to ask about.
            Ty::Promise(settles) if u.members.iter().any(|m| matches!(m, Ty::Promise(_)) && *m != Ty::Promise(Arc::clone(&settles))) => {
                let at = u.members.iter().position(|m| matches!(m, Ty::Promise(_))).expect("a promise member was found");
                let Ty::Promise(held) = u.members[at].clone() else { unreachable!("the member is a promise") };
                let mut either = UnionParts::default();
                self.collect_member(Arc::unwrap_or_clone(held), &mut either);
                self.collect_member(Arc::unwrap_or_clone(settles), &mut either);
                let joined = self.assemble_union(Span::default(), either);
                u.members[at] = Ty::Promise(Arc::new(joined));
            }
            r => {
                if !u.members.contains(&r) {
                    u.members.push(r);
                }
            }
        }
    }

    fn tuple_index_type(&mut self, span: Span, items: &[Ty], index: i64) -> Ty {
        if let Ok(index) = usize::try_from(index)
            && let Some(ty) = items.get(index)
        {
            return ty.clone();
        }
        self.err(span, format!("a tuple of length {} has no element at index {index}", items.len()));
        Ty::Error
    }

    /// Resolve a member needed before an interface's layout has been filled.
    /// Use the declaration's lexical scope and the normal signature resolver;
    /// inherited `this` projections continue to refer to the derived receiver.
    fn interface_projection(&mut self, shape: u32, receiver: u32, name: &str, span: Span) -> Option<Ty> {
        if let Some((_, field)) = self.a.shapes[shape as usize].field(name) {
            return Some(field.ty.clone());
        }
        let (home, declaration_name, declaration) = self.interface_declarations.get(&shape)?.clone();
        let key = (shape, name.to_string());
        if !self.interface_projections.insert(key.clone()) {
            self.err(span, format!("circular interface member type `{name}`"));
            return Some(Ty::Error);
        }
        let outer_file = std::mem::replace(&mut self.file, home);
        let outer_ns = std::mem::replace(&mut self.ns_scope, ns_prefix(&declaration_name));
        let outer_params = std::mem::take(&mut self.type_params);
        let outer_shape = self.cur_shape.replace(receiver);
        let own = declaration.body.body.iter().find(|signature| {
            let key = match signature {
                TSSignature::TSPropertySignature(property) => &property.key,
                TSSignature::TSMethodSignature(method) => &method.key,
                _ => return false,
            };
            self.key_name(key).as_deref() == Some(name)
        });
        let result = if let Some(signature) = own {
            self.signature_fields(std::slice::from_ref(signature)).into_iter()
                .find(|field| field.name == name).map(|field| field.ty)
        } else {
            let mut result = None;
            for heritage in &declaration.extends {
                if let Some(base) = self.heritage_shape(heritage)
                    && let Some(member) = self.interface_projection(base, receiver, name, span)
                {
                    result = Some(member);
                    break;
                }
            }
            result
        };
        self.file = outer_file;
        self.ns_scope = outer_ns;
        self.type_params = outer_params;
        self.cur_shape = outer_shape;
        self.interface_projections.remove(&key);
        result
    }

    /// `T[K]`, where `K` may name one key or a set of them.
    /// The value type a bare name holds, for `typeof` in a type position:
    /// an import's, a binding's, a class's or a function's. `None` where the
    /// file binds nothing by that name.
    /// The type a function declaration spells, read off the declaration:
    /// `typeof f`, and `typeof f<A, B>` under the arguments written.
    ///
    /// Off the declaration and not the collected signature, because a member
    /// written above the function names it before signatures are collected,
    /// and because written arguments pick one instantiation of it.
    fn generic_syntax_query(&mut self, file: FileId, syntax: GenericSyntax<'a>, written: Vec<Ty>) -> Ty {
        let save = std::mem::replace(&mut self.file, file);
        let ret = syntax.return_type().map(|r| &r.type_annotation);
        let own = syntax.type_parameters();
        let params = syntax.params();
        let scope = own.map(|ps| {
            let mut scope = self.own_type_params(ps);
            for (param, ty) in type_params_of(ps).into_iter().zip(&written) {
                scope.insert(param.name, ty.clone());
            }
            scope
        });
        let pushed = scope.is_some();
        self.type_params.extend(scope);
        let mut sig = self.declared_signature(None, params, ret);
        sig.this_param = self.declared_fn_type_receiver(syntax.this_param()).map(Arc::new);
        if pushed {
            self.type_params.pop();
        }
        // Left generic, a call through the value binds what is left as a
        // call by name would.
        if written.is_empty() {
            self.attach_generic_signature(&mut sig, own, params, ret);
        }
        self.file = save;
        Ty::Fn(Arc::new(sig))
    }

    fn function_query(&mut self, file: FileId, f: &'a Function<'a>, written: Vec<Ty>) -> Ty {
        self.generic_syntax_query(file, GenericSyntax::Fn(f), written)
    }

    fn query_value(&mut self, id: &IdentifierReference<'_>, span: Span, written: Vec<Ty>) -> Option<Ty> {
        let name = id.name.as_str().to_string();
        if let Some(sym) = self.sym_of(id) {
            if let Some((module, member)) = self.a.imports.get(&sym).cloned() {
                if let Some(entry) = crate::api::find(&module, &member)
                    && !entry.is_property
                {
                    return Some(self.api_query_type(entry, span));
                }
                if let Some(t) =
                    crate::infer::port_property(&self.a, self.file, &module, &member)
                {
                    return Some(t);
                }
                if let Some(t) = crate::api::property(&module, &member) {
                    return Some(t);
                }
            }
            self.ensure_const_type(sym);
            if let Some(t) = self.var_ty_of(sym) {
                if matches!(t, Ty::Str)
                    && let Some(lit) = self.unannotated_const_str_lit(sym)
                {
                    return Some(lit);
                }
                return Some(t.clone());
            }
            if let Some(t) = self.param_declared.get(&sym) {
                return Some(t.clone());
            }
            // A `const` bound to a string, read before the walk has
            // typed it. `const_str` holds what it was written with and
            // is filled where the declarations are collected, so a
            // `typeof` in an interface member resolves where the
            // value's own type does not exist yet. Unannotated `const`
            // string bindings keep their literal type (matching `tsc`),
            // while annotated or mutable bindings widen to `string`.
            if self.a.const_str.contains_key(&sym) {
                return Some(if self.a.const_num.contains(&sym) {
                    Ty::Num
                } else if let Some(lit) = self.unannotated_const_str_lit(sym) {
                    lit
                } else {
                    Ty::Str
                });
            }
        }
        if let Some(key) = self.class_key(&name).cloned() {
            return Some(Ty::Fn(Arc::new(self.class_value_type(&key))));
        }
        if let Some(sig) = self.fn_sig(&name) {
            return Some(Ty::Fn(Arc::new(sig.as_value())));
        }
        // A generic function, declared here or bound here as a global a
        // library exports, which is what a worklet's `registerProcessor` is:
        // the type its declaration spells, `<T>(x: T) => T` as a type
        // would, so a call through it binds `T` the same way.
        if let Some(g) = self.generic_fns[self.file as usize].get(&name).cloned() {
            return Some(self.generic_syntax_query(g.file, g.decl, written));
        }
        // A function this file declares further down than the member naming
        // it, whose signature nothing has collected yet. One that says what
        // it answers is what its declaration spells; one that does not is
        // read off its body, which no pass has reached.
        let body = &self.graph.unit(self.file).program.body;
        if let Some(f) = crate::loader::top_level(body)
            .iter()
            .filter_map(|top| top.as_fn())
            .find(|f| f.body.is_some() && f.id.as_ref().is_some_and(|id| id.name == name.as_str()))
            && f.return_type.is_some()
            && self.sym_of(id).is_some()
        {
            return Some(self.function_query(self.file, f, written));
        }
        // A `const` further down the file than the type that names it.
        // `interface Defect extends decodeTo<Unknown, typeof Json>` is
        // written five thousand lines above `const Json: Codec<Json>`,
        // and `declare_consts` read that annotation ahead of the walk
        // and gave it up as provisional, its bases not being filled
        // yet. Read it again here, in the scope it was written in:
        // whatever this instantiates is logged against whoever asked,
        // so an interface built on it is provisional too and is built
        // again where everything it needs exists. The initialiser is
        // the last resort, and only once the walk can type one.
        if let Some(sym) = self.sym_of(id) {
            if let Some(t) = self.const_annotation_ty(sym) {
                return Some(t);
            }
            self.ensure_const_type(sym);
            if let Some(t) = self.var_ty_of(sym) {
                return Some(t.clone());
            }
        }
        None
    }

    /// `typeof a.b.c` over a value rather than a module: the type `a` holds,
    /// then each member's in turn, which is `(typeof a)["b"]["c"]` and is
    /// what a program writes for the type of one property of an object it
    /// has in hand.
    fn query_path(&mut self, name: &TSTypeName<'a>, span: Span) -> Option<Ty> {
        match name {
            TSTypeName::IdentifierReference(id) => self.query_value(id, span, Vec::new()),
            TSTypeName::QualifiedName(qn) => {
                if let Some(dep @ Dep::File(_)) = self.type_query_module(&qn.left) {
                    return self.module_member_query(dep, qn.right.name.as_str(), span, Vec::new());
                }
                let left = self.query_path(&qn.left, span)?;
                Some(self.indexed_access(span, &left, &Ty::StrLit(qn.right.name.to_string())))
            }
            _ => None,
        }
    }

    fn indexed_access(&mut self, span: Span, obj: &Ty, key: &Ty) -> Ty {
        // A refusal absorbs: what was wrong with the object was said where
        // it was, or is deferred with the signature around it.
        if obj.refused() {
            return Ty::Error;
        }
        if *key == Ty::Never { return Ty::Never; }
        if let Ty::Sum(index) = key {
            let mut values = UnionParts::default();
            for key in self.a.sums[*index as usize].members.clone() {
                let value = self.indexed_access(span, obj, &key);
                self.collect_member(value, &mut values);
            }
            return self.assemble_union(span, values);
        }
        if let Ty::Indexed { value, .. } = obj
            && matches!(key.inner(), Ty::Str | Ty::Num | Ty::NumSet(_))
        {
            return (**value).clone();
        }
        if self.erased_depth > 0
            && match obj.inner() {
                Ty::Described => true,
                Ty::Sum(i) => {
                    let ms = &self.a.sums[*i as usize].members;
                    *ms == crate::ty::object_members() || *ms == crate::ty::non_nullish_members()
                }
                _ => false,
            }
        {
            return Ty::Unknown;
        }
        if self.erased_depth > 0
            && let Ty::Shape(i) | Ty::Iface(i) = obj.inner()
            && {
                let sh = &self.a.shapes[*i as usize];
                sh.fields.is_empty() && sh.index_value.is_none()
            }
            && match key.inner() {
                Ty::Str | Ty::Num | Ty::Symbol => true,
                Ty::Sum(s) => {
                    let ms = &self.a.sums[*s as usize].members;
                    !ms.is_empty() && ms.iter().all(|m| matches!(m, Ty::Str | Ty::Num | Ty::Symbol))
                }
                _ => false,
            }
        {
            return Ty::Never;
        }
        // `(A | B)["_tag"]` is `A["_tag"] | B["_tag"]`, as `tsc` distributes
        // an indexed access over the object's members.
        if matches!(obj.inner(), Ty::Union(_) | Ty::Sum(_))
            && let Some(members) = self.union_members(obj.inner())
        {
            let mut values = UnionParts::default();
            for member in members {
                let value = self.indexed_access(span, &member, key);
                self.collect_member(value, &mut values);
            }
            return self.assemble_union(span, values);
        }
        let one = |me: &mut Self, name: &str| -> Ty {
            if let Ty::OpenTuple(ot) = obj.peel_opt()
                && let Ok(i) = name.parse::<usize>()
                && i.to_string() == name
            {
                return ot.head.get(i).cloned().unwrap_or_else(|| ot.rest.clone());
            }
            match obj.inner() {
                Ty::Class(class) => match me.class_projection_member(obj, name) {
                    Some(member) => member.type_and_repr().0,
                    None if let Ty::Indexed { value, .. } = obj => (**value).clone(),
                    // `tsc` answers `unknown` for a member the argument
                    // does not have, the constraint having promised none.
                    None if !me.type_params.is_empty() => Ty::Unknown,
                    // A class whose base is an expression the pass after the
                    // walk resolves has not got the base's members yet:
                    // `Transaction["Service"]` in a signature read while the
                    // file is walked. The signature is read again once it
                    // has, which `sig_deferred` asks for.
                    None if me.pending_bases.iter().any(|k| k == class) => {
                        me.sig_deferred = true;
                        Ty::Error
                    }
                    None => {
                        me.err(span, format!("`{}` has no property `{name}`", me.a.show(obj)));
                        Ty::Never
                    }
                },
                // `(typeof C)["from"]`: a class's constructor, indexed by one
                // of its statics (from `sig.properties`, own statics, or
                // inherited static fields/getters/methods).
                Ty::Fn(sig) if sig.construct => {
                    if let Some(props) = sig.properties {
                        if let Some((_, f)) = me.a.shapes[props as usize].field(name) {
                            return f.ty.clone();
                        }
                        if let Some(ty) = me
                            .in_progress_fields
                            .iter()
                            .rev()
                            .find(|(id, _)| *id == props)
                            .and_then(|(_, fs)| fs.iter().find(|f| f.name == name))
                            .map(|f| f.ty.clone())
                        {
                            return ty;
                        }
                        if let Some(member) = me.interface_projection(props, props, name, span) {
                            return member;
                        }
                    }
                    if let Ty::Class(class) = sig.ret.inner() {
                        if let Some(member) = me.a.static_member(class, name) {
                            match member {
                                StaticMember::Field(_, field) => return field.ty,
                                StaticMember::Getter(sig) => return sig.ret,
                                StaticMember::Method(key) => {
                                    if let Some(method) = me.a.fns.get(&key) {
                                        return Ty::Fn(Arc::new(method.as_value()));
                                    }
                                }
                            }
                        }
                        if let Some(ty) = me.a.fn_property_member(sig, name) {
                            return ty;
                        }
                        if me.pending_bases.iter().any(|k| k == class) {
                            me.base_unfilled = true;
                            me.sig_deferred = true;
                            return Ty::Error;
                        }
                    } else if let Some(ty) = me.a.fn_property_member(sig, name) {
                        return ty;
                    }
                    if !me.type_params.is_empty() {
                        if let Some(props) = sig.properties {
                            if me.a.shapes[props as usize].fields.is_empty() {
                                me.base_unfilled = true;
                            }
                            return Ty::Unknown;
                        }
                        return Ty::Undef;
                    }
                    if let Ty::Class(class) = sig.ret.inner() {
                        me.err(span, format!("`typeof {class}` has no static `{name}`"));
                    } else {
                        me.err(span, format!("`{}` has no property `{name}`", me.a.show(obj)));
                    }
                    Ty::Never
                }
                t if t.named_shape().is_some() => {
                    let s = t.named_shape().unwrap();
                    let found = me.a.shapes[s as usize]
                        .field(name)
                        .map(|(_, f)| f.ty.clone())
                        .or_else(|| {
                            me.in_progress_fields
                                .iter()
                                .rev()
                                .find(|(id, _)| *id == s)
                                .and_then(|(_, fs)| fs.iter().find(|f| f.name == name))
                                .map(|f| f.ty.clone())
                        });
                    match found {
                        Some(ty) => ty,
                        None if let Some(member) = me.interface_projection(s, s, name, span) => member,
                        // An instantiated constraint can declare an optional
                        // property absent from the concrete argument's layout.
                        //
                        // A layout with no fields at all is one `define_types`
                        // has not reached, and what it lacks says nothing that
                        // will still be true later: an annotation read ahead of
                        // the walk instantiated `W<Plain>` with `S["ast"]` read
                        // as `undefined` and kept it. The instantiation around
                        // this is provisional, and `instantiate` logs it so
                        // whoever asked this early can undo it, exactly as an
                        // unfilled base does.
                        None if !me.type_params.is_empty() => {
                            if me.a.shapes[s as usize].fields.is_empty() {
                                me.base_unfilled = true;
                            }
                            Ty::Unknown
                        }
                        None => {
                            me.err(span, format!("`{}` has no property `{name}`", me.a.show(obj)));
                            Ty::Never
                        }
                    }
                }
                Ty::Dict(v) => (**v).clone().opt(),
                // `T["length"]`, which is how a signature's arity is written
                // as a type: `dual` takes a
                // `Parameters<DataFirst>["length"]` and switches on it. A
                // tuple has one, and it is the literal `tsc` answers.
                Ty::Tuple(parts) if name == "length" => {
                    Ty::NumSet((parts.required_count()..=parts.len()).map(|n| n as i64).collect())
                }
                Ty::Tuple(parts) if name.parse::<i64>().is_ok_and(|i| i.to_string() == name) => {
                    me.tuple_index_type(span, parts, name.parse().expect("checked tuple index"))
                }
                Ty::Array(_) | Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) if name == "length" => {
                    Ty::Num
                }
                // `any["k"]` is `any`, which is what a parameter written
                // `any` reaches an indexed access as, and `unknown` is what
                // `any` reads as here. `never["k"]` is `never`.
                Ty::Unknown => Ty::Unknown,
                Ty::Never => Ty::Never,
                other => {
                    me.err(span, format!("`{}` cannot be indexed by a type", me.a.show(other)));
                    Ty::Never
                }
            }
        };
        match key {
            Ty::StrLit(n) | Ty::UniqueSym(n) => one(self, n),
            Ty::StrSet(ns) => {
                let ns = ns.clone();
                let mut u = UnionParts::default();
                for name in &ns {
                    let t = one(self, name);
                    self.collect_member(t, &mut u);
                }
                self.assemble_union(span, u)
            }
            Ty::Str | Ty::Symbol => match obj.inner() {
                Ty::Dict(v) => (**v).clone(),
                Ty::Unknown => Ty::Unknown,
                Ty::Never => Ty::Never,
                other => {
                    self.err(span, format!("`{}` cannot be indexed by `{key}`", self.a.show(other)));
                    Ty::Never
                }
            },
            // `T[number]`, which is how a program names what a list holds
            // without writing the element type twice. `(typeof modes)[number]`
            // over an `as const` array is the idiom this exists for, and it is
            // a type-level read rather than one at an index: what comes out is
            // every element the type admits and never the absent case.
            Ty::NumSet(indices) if matches!(obj.peel_opt(), Ty::OpenTuple(_)) => {
                let Ty::OpenTuple(ot) = obj.peel_opt() else { unreachable!() };
                let mut union = UnionParts::default();
                for &index in indices {
                    let element = if index >= 0 {
                        ot.head.get(index as usize).cloned().unwrap_or_else(|| ot.rest.clone())
                    } else {
                        ot.rest.clone()
                    };
                    self.collect_member(element, &mut union);
                }
                self.assemble_union(span, union)
            }
            Ty::NumSet(indices) if matches!(obj.inner(), Ty::Tuple(_)) => {
                let Ty::Tuple(items) = obj.inner() else { unreachable!() };
                let mut union = UnionParts::default();
                for index in indices {
                    let element = self.tuple_index_type(span, items, *index);
                    if element == Ty::Error { return Ty::Error; }
                    self.collect_member(element, &mut union);
                }
                self.assemble_union(span, union)
            }
            Ty::NumSet(indices) if matches!(obj.inner(), Ty::Shape(_) | Ty::Iface(_) | Ty::Class(_)) => {
                let mut values = UnionParts::default();
                for index in indices {
                    let value = one(self, &index.to_string());
                    self.collect_member(value, &mut values);
                }
                self.assemble_union(span, values)
            }
            Ty::Num | Ty::NumSet(_) => match obj.inner() {
                Ty::Dict(value) => (**value).clone().opt(),
                Ty::Array(e) => (**e).clone(),
                Ty::TypedArray(p) => p.elem_ty(),
                Ty::Unknown => Ty::Unknown,
                Ty::Never => Ty::Never,
                // A tuple's positions have different types, so what it holds
                // at an unknown index is whichever of them a value could be.
                Ty::Tuple(items) => {
                    let items = items.clone();
                    let mut u = UnionParts::default();
                    for t in items {
                        self.collect_member(t, &mut u);
                    }
                    self.assemble_union(span, u)
                }
                other => {
                    self.err(
                        span,
                        format!("`{}` cannot be indexed by `number`", self.a.show(other)),
                    );
                    Ty::Never
                }
            },
            other => {
                if other.refused() {
                    return Ty::Error;
                }
                self.err(span, format!("`{}` is not a set of property names", self.a.show(other)));
                Ty::Never
            }
        }
    }

    /// Whether `a extends b` holds, which is what a conditional type asks.
    ///
    /// It is assignability with one addition the value world has no use for:
    /// `never` extends everything, because a type with no values satisfies
    /// every constraint vacuously.
    /// A question about the types alone: an `unknown` extends nothing but
    /// `unknown`, `any` reading as it does, and a layout that would need a
    /// view to be another is not it. `compatible` answers for a value on
    /// its way into a slot, which is a different question.
    fn extends(&mut self, a: &Ty, b: &Ty) -> bool {
        if *a == Ty::Never {
            return true;
        }
        self.extends_type(a, b)
    }

    /// Resolve a mapped value in the current key scope, applying its modifier
    /// consistently for fields, dictionary entries, and array elements.
    fn mapped_value(&mut self, m: &'a TSMappedType<'a>, preserve_undefined: bool) -> Ty {
        let Some(body) = &m.type_annotation else {
            self.err(m.span, "a mapped type needs a value type");
            return Ty::Error;
        };
        // What a mapped type holds is held by the array, record or layout
        // it comes to, so a type that names itself there has a container
        // between it and itself.
        let ty = self.in_type_container(|this| this.resolve(body));
        match m.optional {
            Some(TSMappedTypeModifierOperator::True | TSMappedTypeModifierOperator::Plus) => ty.opt(),
            // Required properties, index signatures, and required tuple positions
            // keep explicitly allowed undefined when an optional modifier is removed.
            Some(TSMappedTypeModifierOperator::Minus) if !preserve_undefined => ty.without_undef(),
            _ => ty,
        }
    }

    /// Homomorphic maps preserve array and tuple containers. Array keys are
    /// numeric; tuple keys are string positions, retaining optionality. Methods
    /// and length are not mapped. Key remapping instead uses the object path.
    fn mapped_sequence(&mut self, m: &'a TSMappedType<'a>) -> Option<Ty> {
        if m.name_type.is_some() { return None; }
        let TSType::TSTypeOperatorType(op) = &m.constraint else { return None };
        if op.operator != TSTypeOperatorOperator::Keyof { return None; }
        let source = match &op.type_annotation {
            TSType::TSTypeReference(reference) if reference.type_arguments.is_none() => {
                if let TSTypeName::IdentifierReference(id) = &reference.type_name {
                    self.type_params
                        .iter()
                        .rev()
                        .find_map(|scope| scope.get(id.name.as_str()))
                        .cloned()
                        .unwrap_or_else(|| self.resolve(&op.type_annotation))
                } else {
                    self.resolve(&op.type_annotation)
                }
            }
            _ => self.resolve(&op.type_annotation),
        };
        match source.peel_opt() {
            Ty::Array(_) => {
                let mut scope = HashMap::default();
                scope.insert(m.key.name.as_str().to_string(), Ty::Num);
                self.type_params.push(scope);
                let value = self.mapped_value(m, false);
                self.type_params.pop();
                Some(Ty::Array(Arc::new(value)))
            }
            Ty::ArrayMin(_, min) => {
                let min = *min;
                let mut scope = HashMap::default();
                scope.insert(m.key.name.as_str().to_string(), Ty::Num);
                self.type_params.push(scope);
                let value = self.mapped_value(m, false);
                self.type_params.pop();
                Some(if min > 0 {
                    Ty::ArrayMin(Arc::new(Ty::Array(Arc::new(value))), min)
                } else {
                    Ty::Array(Arc::new(value))
                })
            }
            Ty::Tuple(items) => {
                let items = items.clone();
                let mut result = crate::ty::TupleTy::default();
                for i in 0..items.len() {
                    let source_optional = items.is_optional(i);
                    let optional = match m.optional {
                        Some(TSMappedTypeModifierOperator::True | TSMappedTypeModifierOperator::Plus) => true,
                        Some(TSMappedTypeModifierOperator::Minus) => false,
                        None => source_optional,
                    };
                    let mut scope = HashMap::default();
                    scope.insert(m.key.name.as_str().to_string(), Ty::StrLit(i.to_string()));
                    self.type_params.push(scope);
                    let preserve_undefined = !source_optional;
                    let value = self.mapped_value(m, preserve_undefined);
                    self.type_params.pop();
                    result.push(if optional { value.opt() } else { value }, optional);
                }
                Some(Ty::Tuple(result))
            }
            Ty::OpenTuple(ot) => {
                let ot = std::sync::Arc::clone(ot);
                let mut builder = TupleBuilder::default();
                for i in 0..ot.head.len() {
                    let source_optional = ot.head.is_optional(i);
                    let optional = match m.optional {
                        Some(TSMappedTypeModifierOperator::True | TSMappedTypeModifierOperator::Plus) => true,
                        Some(TSMappedTypeModifierOperator::Minus) => false,
                        None => source_optional,
                    };
                    let mut scope = HashMap::default();
                    scope.insert(m.key.name.as_str().to_string(), Ty::StrLit(i.to_string()));
                    self.type_params.push(scope);
                    let preserve_undefined = !source_optional;
                    let value = self.mapped_value(m, preserve_undefined);
                    self.type_params.pop();
                    builder.push(if optional { value.opt() } else { value }, optional);
                }
                let mut scope = HashMap::default();
                scope.insert(m.key.name.as_str().to_string(), Ty::Num);
                self.type_params.push(scope);
                let rest_val = self.mapped_value(m, false);
                self.type_params.pop();
                let extra_min = ot.min_len.saturating_sub(ot.head.required_count());
                let spread = if extra_min > 0 {
                    Ty::ArrayMin(Arc::new(Ty::Array(Arc::new(rest_val))), extra_min)
                } else {
                    Ty::Array(Arc::new(rest_val))
                };
                if self.spread_into_tuple(&mut builder, &spread).is_err() {
                    return None;
                }
                match self.close_tuple(builder) {
                    Ok(ty) => Some(ty),
                    Err((_, fallback)) => Some(Ty::Tuple(fallback)),
                }
            }
            _ => None,
        }
    }

    fn mapped_keys(&self, keys: &Ty) -> Option<Vec<(Option<String>, Ty)>> {
        match keys {
            Ty::Never => Some(Vec::new()),
            Ty::Str | Ty::Num | Ty::Symbol => Some(vec![(None, keys.clone())]),
            Ty::StrLit(name) | Ty::UniqueSym(name) => Some(vec![(Some(name.clone()), keys.clone())]),
            Ty::StrSet(names) => Some(names.iter().map(|name| (Some(name.clone()), Ty::StrLit(name.clone()))).collect()),
            Ty::NumSet(values) => Some(values.iter().map(|value| (Some(value.to_string()), Ty::NumSet(vec![*value]))).collect()),
            Ty::Sum(index) => {
                let mut keys = Vec::new();
                for member in &self.a.sums[*index as usize].members {
                    keys.extend(self.mapped_keys(member)?);
                }
                Some(keys)
            }
            _ => None,
        }
    }

    /// Resolve a mapped type through the shared value evaluator.
    fn mapped_type(&mut self, m: &'a TSMappedType<'a>) -> Ty {
        if let Some(array) = self.mapped_sequence(m) { return array; }
        let source = match &m.constraint {
            TSType::TSTypeOperatorType(op) if op.operator == TSTypeOperatorOperator::Keyof => Some(self.resolve(&op.type_annotation)),
            _ => None,
        };
        self.in_mapped_constraint += 1;
        let mut keys = self.resolve(&m.constraint);
        self.in_mapped_constraint -= 1;
        if keys == Ty::Unknown && self.erased_depth > 0 {
            keys = Ty::Str;
        }
        let Some(keys) = self.mapped_keys(&keys) else {
            self.err(m.span, format!("a mapped type's keys have to be names, got `{}`", self.a.show(&keys)));
            return Ty::Error;
        };
        let param = m.key.name.as_str().to_string();
        let mut fields: Vec<Field> = Vec::new();
        let mut index_value = None;
        for (name, key) in keys {
            let source_optional = source.as_ref().zip(name.as_deref()).is_some_and(|(ty, name)| {
                match ty.inner() {
                    Ty::Shape(id) | Ty::Iface(id) => self.a.shapes[*id as usize].field(name).is_some_and(|(_, field)| field.optional),
                    Ty::Class(class) => self.a.classes.get(class).and_then(|class| class.field(name)).is_some_and(|(_, field)| field.optional),
                    _ => false,
                }
            });
            let optional = match m.optional {
                Some(TSMappedTypeModifierOperator::True | TSMappedTypeModifierOperator::Plus) => true,
                Some(TSMappedTypeModifierOperator::Minus) => false,
                None => source_optional,
            };
            let preserve_undefined = name.is_none() || !source_optional;
            let mut scope = HashMap::default();
            scope.insert(param.clone(), key);
            self.type_params.push(scope);
            // `[K in keyof T as `get${Capitalize<K>}`]`, which renames the key
            // the body is written under. Resolved in the key's own scope, so
            // the clause sees `K` bound to the name being mapped.
            //
            // TypeScript drops a key whose `as` answers `never`, and that is
            // how `Omit`-shaped mapped types are written, so it is the filter
            // rather than an error.
            let names = match &m.name_type {
                None => vec![name],
                Some(nt) => {
                    let remapped = self.resolve(nt);
                    let Some(keys) = self.mapped_keys(&remapped) else {
                        let shown = self.a.show(&remapped).to_string();
                        self.type_params.pop();
                        self.err(
                            nt.span(),
                            format!("a mapped type's `as` needs property keys; `{shown}` is not a key type"),
                        );
                        return Ty::Error;
                    };
                    keys.into_iter().map(|(name, _)| name).collect()
                }
            };
            if names.is_empty() {
                self.type_params.pop();
                continue;
            }
            let ty = self.mapped_value(m, preserve_undefined);
            let ty = if optional { ty.opt() } else { ty };
            self.type_params.pop();
            for name in names {
                if let Some(name) = name {
                    if let Some(index) = fields.iter().position(|field| field.name == name) {
                        let mut values = UnionParts::default();
                        self.collect_member(fields[index].ty.clone(), &mut values);
                        self.collect_member(ty.clone(), &mut values);
                        fields[index].ty = self.assemble_union(m.span, values);
                    } else {
                        fields.push(Field { optional, name, ty: ty.clone(), repr: Repr::Int });
                    }
                } else {
                    if index_value.as_ref().is_some_and(|previous| previous != &ty) {
                        self.err(m.span, "mapped index signatures with different value types need distinct key domains");
                    }
                    index_value = Some(ty.clone());
                }
            }
        }
        if fields.is_empty() && let Some(value) = index_value {
            return Ty::Dict(Arc::new(value));
        }
        Ty::Shape(self.intern_layout(fields, LayoutOptions { index_value, spelled: true, ..Default::default() }))
    }

    /// `X<A, B>`, resolved once per set of arguments.    /// `X<A, B>`, resolved once per set of arguments.
    ///
    /// A generic alias is its body with the parameters bound; a generic
    /// interface is a layout of its own, reserved before its fields are
    /// resolved so that a type mentioning itself finds the slot rather than
    /// instantiating again. That reservation is what makes
    /// `CommandDef<T>` holding a `Record<string, CommandDef<unknown>>`
    /// terminate.
    /// A generic alias or interface, instantiated for the arguments written
    /// at a use.
    ///
    /// The span and the arguments are parameters rather than a type reference,
    /// because an `extends` clause is the other syntax for the same thing and
    /// is not a `TSTypeReference`.
    pub(super) fn instantiate(
        &mut self,
        name: &str,
        span: Span,
        written: TypeArgs<'_, 'a>,
        home: FileId,
    ) -> Ty {
        if self.member_read_pending { return Ty::Error; }
        // The tables are the declaring file's and the arguments are this
        // file's. `bind_type_args` already keeps those apart, resolving a
        // default or a constraint in `g.file` and what was written at the use
        // wherever it was written.
        let file = home as usize;

        if let Some(g) = self.generic_aliases[file].get(name).cloned() {
            let no_written_args = written.count() == 0;
            let Some(args) = self.bind_type_args(span, name, g.file, &g.params, written)
            else {
                return Ty::Error;
            };
            if recursive_container_body(g.body, name) {
                let key = (g.file, name.to_string(),
                    g.params.iter().filter_map(|p| args.get(&p.name).cloned()).collect());
                let save = self.file;
                self.file = g.file;
                let outer = std::mem::replace(&mut self.ns_scope, ns_prefix(name));
                self.type_params.push(args);
                let ty = self.recursive_container_union(key, g.body, span);
                self.type_params.pop();
                self.ns_scope = outer;
                self.file = save;
                return ty;
            }
            // Recursive object aliases reserve their existing shape layout.
            if let TSType::TSTypeLiteral(lit) = g.body
                && mentions_name(g.body, name)
            {
                let key: Vec<Ty> =
                    g.params.iter().filter_map(|p| args.get(&p.name).cloned()).collect();
                let id = (g.file, name.to_string(), key);
                if let Some(ty) = self.instantiations.get(&id) {
                    return match ty {
                        Ty::Shape(i) | Ty::Iface(i) => self.shape_ty(*i),
                        other => other.clone(),
                    };
                }
                let idx = self.a.shapes.len() as u32;
                self.a
                    .shapes
                    .push(Shape { name: Some(name.to_string()), ..Default::default() });
                self.instantiations.insert(id.clone(), self.a.shape_ty(idx));
                self.a.shape_origin.insert(idx, (name.to_string(), id.2.clone()));
                let outer_unfilled = std::mem::take(&mut self.base_unfilled);
                let outer_unnamed = std::mem::take(&mut self.key_unnamed);
                let save = self.file;
                self.file = g.file;
                self.type_params.push(args);
                let built = match self.index_value(&lit.members) {
                    Some(v) => Some(Ty::Dict(Arc::new(v))),
                    None => {
                        let outer = self.cur_shape.replace(idx);
                        let index_value = self.signature_index(&lit.members);
                        self.a.shapes[idx as usize].index_value = index_value.clone();
                        let mut fields = self.signature_fields(&lit.members);
                        self.cur_shape = outer;
                        let keys =
                            js_key_order(fields.iter().map(|f| f.name.clone()).collect());
                        fields.sort_by(layout_cmp);
                        let sh = &mut self.a.shapes[idx as usize];
                        sh.fields = fields;
                        sh.index_value = index_value;
                        record_key_order(sh, keys, false);
                        None
                    }
                };
                self.type_params.pop();
                self.file = save;
                let provisional = self.base_unfilled || self.key_unnamed;
                self.base_unfilled = outer_unfilled || self.base_unfilled;
                self.key_unnamed = outer_unnamed || self.key_unnamed;
                if provisional && let Some(log) = &mut self.fresh_instances {
                    log.push(id.clone());
                }
                let ty = built.unwrap_or_else(|| self.a.shape_ty(idx));
                self.instantiations.insert(id, ty.clone());
                return ty;
            }
            // An alias met again while its own body is being read, under the
            // same arguments. Where the body is an object type the use is a
            // reference to the layout the body will come to, reserved here
            // and filled in when it has: `tsc` reads an object type's members
            // when they are asked for, so `{ self: X<T>; get: Route<T> } & Y`
            // with `Route<T>` answering an `X<T>` is an ordinary type there.
            // Read as a rewrite instead it is its own body once per member
            // per level, and ten members to the depth below is a build that
            // ends when the machine's memory does.
            let id: InstantiationKey = (
                g.file,
                name.to_string(),
                g.params.iter().filter_map(|p| args.get(&p.name).cloned()).collect(),
            );
            if let Some(ty) = self.instantiations.get(&id)
                && !(self.erased_depth > 0 && matches!(ty, Ty::Never))
            {
                return match ty {
                    Ty::Shape(i) | Ty::Iface(i) => {
                        if self.a.shapes[*i as usize].fields.is_empty() {
                            self.base_unfilled = true;
                        }
                        self.shape_ty(*i)
                    }
                    other => other.clone(),
                };
            }
            if self.erased_depth > 0
                && let Some(ty) = self.erased_instantiations.get(&id)
            {
                return match ty {
                    Ty::Shape(i) | Ty::Iface(i) => {
                        if self.a.shapes[*i as usize].fields.is_empty() {
                            self.base_unfilled = true;
                        }
                        self.shape_ty(*i)
                    }
                    other => other.clone(),
                };
            }
            if lays_out(g.body)
                && let Some(reserved) = self.instances_open.get(&id).copied()
            {
                let idx = reserved.unwrap_or_else(|| {
                    let idx = self.a.shapes.len() as u32;
                    self.a.shapes.push(Shape { name: Some(name.to_string()), ..Default::default() });
                    self.a.shape_origin.insert(idx, (name.to_string(), id.2.clone()));
                    idx
                });
                self.instances_open.insert(id, Some(idx));
                return self.shape_ty(idx);
            }
            // The same for a body that is not a layout, a conditional type
            // applied to a type that holds itself: `Parsed<Tree>` comes to a
            // record of `Parsed` of what a `Tree` holds, which names `Tree`
            // again. Met inside something the answer holds, the use is the
            // tagged type the answer will be, reserved here and filled when
            // the reading that began it ends, as a union alias's is.
            if let Some((ty, None)) = self.alias_sums.get(&id) {
                return ty.clone();
            }
            if let Some((began, reserved)) = self.instances_held.get(&id).copied()
                && self.type_container_depth > began
            {
                let index = reserved.unwrap_or_else(|| {
                    self.a.sums.push(SumInfo { members: Vec::new() });
                    self.a.sums.len() as u32 - 1
                });
                self.instances_held.insert(id, (began, Some(index)));
                return Ty::Sum(index);
            }
            if self.alias_depth + 1 >= ALIAS_DEPTH {
                self.err(
                    span,
                    format!(
                        "`{name}` expands into itself: a generic alias is a rewrite \
                         rather than a layout, so one that names itself has no answer \
                         to settle on"
                    ),
                );
                return Ty::Void;
            }
            let outermost = !self.instances_open.contains_key(&id);
            if outermost {
                self.instances_open.insert(id.clone(), None);
                self.instances_held.insert(id.clone(), (self.type_container_depth, None));
            }
            let errs_before = self.errors.len() as u64 + self.quiet_errors;
            let outer_unfilled = std::mem::take(&mut self.base_unfilled);
            let outer_unnamed = std::mem::take(&mut self.key_unnamed);
            let save = self.file;
            self.file = g.file;
            self.type_params.push(args);
            let saved_erased = no_written_args.then(|| std::mem::replace(&mut self.erased_depth, 0));
            let t = self.resolve(g.body);
            if let Some(erased) = saved_erased {
                self.erased_depth = erased;
            }
            self.type_params.pop();
            self.file = save;
            let key_unnamed = self.key_unnamed;
            let provisional = self.base_unfilled || key_unnamed;
            self.base_unfilled = outer_unfilled || self.base_unfilled;
            self.key_unnamed = outer_unnamed || self.key_unnamed;
            let reserved = if outermost { self.instances_open.remove(&id).flatten() } else { None };
            let held = if outermost { self.instances_held.remove(&id).and_then(|(_, sum)| sum) } else { None };
            if let Some(index) = held {
                let mut members = match t.inner() {
                    Ty::Union(u) => self.a.unions[*u as usize]
                        .members
                        .iter()
                        .map(|(_, o)| self.a.member_ty(o))
                        .collect(),
                    inner => self.a.tagged_members(inner).unwrap_or_else(|| vec![inner.clone()]),
                };
                let nullish = t.nullish().unwrap_or_default();
                if nullish.null { members.push(Ty::Null); }
                if nullish.undef { members.push(Ty::Undef); }
                members.sort();
                members.dedup();
                let collapsed = if !nullish.undef {
                    self.collapse_json_document_sum(index, &members)
                } else {
                    None
                };
                self.a.sums[index as usize].members = members;
                self.note_sum(index);
                // A sum is the reservation itself, so the two are one type;
                // anything else is what the reservation holds one of.
                let answer = if let Some(cell) = collapsed {
                    cell
                } else if matches!(t.inner(), Ty::Sum(_)) && !t.is_opt() {
                    Ty::Sum(index)
                } else {
                    t
                };
                if !key_unnamed
                    && !self.member_read_pending
                    && (self.errors.len() as u64 + self.quiet_errors) == errs_before
                    && answer != Ty::Error
                    && self.erased_depth == 0
                {
                    if provisional && let Some(log) = &mut self.fresh_instances {
                        log.push(id.clone());
                    }
                    self.alias_sums.insert(id, (answer.clone(), None));
                }
                return answer;
            }
            let can_cache_base = outermost
                && !provisional
                && !self.member_read_pending
                && (self.errors.len() as u64 + self.quiet_errors) == errs_before
                && t != Ty::Error
                && !self.awaits_layouts(&t)
                && self.instances_held.values().all(|(_, sum)| sum.is_none());
            let can_cache = can_cache_base && self.erased_depth == 0;
            let Some(idx) = reserved else {
                if can_cache {
                    self.instantiations.insert(id, t.clone());
                } else if can_cache_base && self.erased_depth > 0 {
                    self.erased_instantiations.insert(id, t.clone());
                }
                return t;
            };
            return match t.inner() {
                Ty::Shape(built) | Ty::Iface(built) if !t.is_opt() => {
                    let mut filled = self.a.shapes[*built as usize].clone();
                    filled.name = Some(name.to_string());
                    self.a.shapes[idx as usize] = filled;
                    let answer = self.a.shape_ty(idx);
                    if can_cache {
                        self.instantiations.insert(id, answer.clone());
                    }
                    answer
                }
                Ty::Error => t,
                _ => {
                    self.err(
                        span,
                        format!(
                            "`{name}` holds itself and comes to `{}`, which is not a layout a \
                             value of it could point back into",
                            self.a.show(&t)
                        ),
                    );
                    Ty::Error
                }
            };
        }

        let Some((from, d)) = self.generic_shapes[file].get(name).copied() else {
            return Ty::Error;
        };
        let params: Vec<crate::infer::TypeParam<'a>> =
            d.type_parameters.as_ref().map(|ps| type_params_of(ps)).unwrap_or_default();
        let Some(args) = self.bind_type_args(span, name, from, &params, written) else {
            return Ty::Error;
        };
        let key: Vec<Ty> =
            params.iter().filter_map(|p| args.get(&p.name).cloned()).collect();
        // Keyed on the file that declared it, not the one that used it: two
        // files importing one interface and giving it the same arguments name
        // one layout, and a layout compared by index has to be that one.
        let id = (from, name.to_string(), key);
        let reuse_idx = if self.refresh_instantiations.remove(&id) {
            match self.instantiations.get(&id) {
                Some(Ty::Shape(i) | Ty::Iface(i)) => Some(*i),
                _ => None,
            }
        } else {
            None
        };
        if reuse_idx.is_none()
            && let Some(ty) = self.instantiations.get(&id)
        {
            return match ty {
                Ty::Shape(i) | Ty::Iface(i) => {
                    let i = *i;
                    if self.a.shapes[i as usize].fields.is_empty()
                        || self.incomplete_instantiations.contains(&id)
                        || self.refresh_instantiations.contains(&id)
                    {
                        self.base_unfilled = true;
                    }
                    self.shape_ty(i)
                }
                other => other.clone(),
            };
        }
        fn ty_nest_depth(ty: &Ty, limit: u32) -> u32 {
            if limit == 0 {
                return 0;
            }
            match ty {
                Ty::Opt(inner, _)
                | Ty::Array(inner)
                | Ty::Dict(inner)
                | Ty::Set(inner)
                | Ty::Promise(inner)
                | Ty::Iter(inner)
                | Ty::ArrayMin(inner, _) => 1 + ty_nest_depth(inner, limit - 1),
                Ty::OpenTuple(o) => 1 + ty_nest_depth(&o.array, limit - 1),
                Ty::Map(k, v) => 1 + ty_nest_depth(k, limit - 1).max(ty_nest_depth(v, limit - 1)),
                Ty::Tuple(ts) => {
                    1 + ts.iter().map(|t| ty_nest_depth(t, limit - 1)).max().unwrap_or(0)
                }
                _ => 0,
            }
        }
        let same_active: Vec<u32> = self
            .active_generic_shapes
            .iter()
            .filter(|(f, n, _)| *f == from && n == name)
            .map(|(_, _, idx)| *idx)
            .collect();
        let same_depth = same_active.len();
        let expanding_cycle = same_depth >= 1
            && id.2.iter().any(|arg| self.ty_mentions_active_shape(arg, 0));
        let growing_containers = same_depth >= 2 && {
            let cur_depth = id.2.iter().map(|a| ty_nest_depth(a, 16)).max().unwrap_or(0);
            let prev_depths: Vec<u32> = same_active
                .iter()
                .map(|idx| {
                    self.a
                        .shape_origin
                        .get(idx)
                        .map_or(0, |(_, args)| args.iter().map(|a| ty_nest_depth(a, 16)).max().unwrap_or(0))
                })
                .collect();
            prev_depths.last().is_some_and(|&last| cur_depth > last)
                && prev_depths.windows(2).any(|w| w[1] > w[0])
        };
        if self.type_params.len() > 32 || same_depth >= 6 || expanding_cycle || growing_containers {
            self.err(span, format!("`{name}` instantiates itself without end"));
            return Ty::Error;
        }
        let arg_depth = self.type_params.len() + 1;
        let own_any: Vec<(usize, String)> = self
            .any_type_params
            .iter()
            .filter(|(d, _)| *d == arg_depth)
            .map(|(_, n)| (1, n.clone()))
            .collect();
        let idx = if let Some(existing) = reuse_idx {
            existing
        } else {
            let idx = self.a.shapes.len() as u32;
            // Declared as an interface, so it is one however many arguments it
            // was given: a generic interface whose members are all methods is what
            // a value satisfies rather than a layout it has. Reserving it without
            // the flag made `Mapper<number>` a layout, and no class was one.
            self.a.shapes.push(Shape {
                name: Some(name.to_string()),
                iface: Self::all_methods(&d.body.body),
                ..Default::default()
            });
            idx
        };
        self.active_generic_shapes.push((from, name.to_string(), idx));
        self.instantiations.insert(id.clone(), self.a.shape_ty(idx));
        self.a.shape_origin.insert(idx, (name.to_string(), id.2.clone()));
        self.shape_declarations.insert(idx, (from, d.node_id(), id.2.clone()));
        // Reserve before reading signatures or heritage: a base's arguments
        // may name this instantiation recursively. A callable answers its
        // signature once filled, with this reservation holding its members.
        {
            let save = self.file;
            let save_defining = self.defining_class.take();
            let save_class = self.cur_class.take();
            let save_params = std::mem::replace(&mut self.type_params, vec![args.clone()]);
            let save_any = std::mem::replace(&mut self.any_type_params, own_any.clone());
            let save_erased_scope = self.erased_sig_scope.take();
            self.file = from;
            let outer_unfilled = std::mem::take(&mut self.base_unfilled);
            let outer_unnamed = std::mem::take(&mut self.key_unnamed);
            let outer_shape = self.cur_shape.replace(idx);
            // Heritage may instantiate this interface while discovering its
            // inherited header. Publish that header before building members,
            // and discard bases that captured an unfinished reservation.
            let outer_instances = self.fresh_instances.replace(Vec::new());
            self.reading_callables += 1;
            let mut callable = self.call_signature_header(&d.body.body);
            if callable.is_none() && !d.extends.is_empty() {
                let clauses: Vec<_> = d.extends.iter().collect();
                callable = self.inherited_signature(&clauses, d.span);
            }
            self.reading_callables -= 1;
            self.discard_provisional_instances(outer_instances);
            if callable.is_none() {
                self.lay_out_deferred();
            }
            if let Some(signature) = &mut callable {
                signature.properties = Some(idx);
                self.instantiations.insert(id.clone(), Ty::Fn(Arc::new(signature.clone())));
                self.in_progress_fields.push((idx, Vec::new()));
                let fields = self.signature_fields_inner(&d.body.body, Some(signature));
                self.in_progress_fields.pop();
                signature.properties = if fields.is_empty() { None } else { Some(self.intern_shape(fields)) };
            }
            if let Some(f) = &mut callable
                && !d.extends.is_empty()
            {
                let (mut fields, _, _) = self.inherited_fields(&d.extends, idx);
                if let Some(properties) = f.properties {
                    for own in self.a.shapes[properties as usize].fields.clone() {
                        match fields.iter_mut().find(|field| field.name == own.name) {
                            Some(field) => *field = own,
                            None => fields.push(own),
                        }
                    }
                }
                if !fields.is_empty() {
                    f.properties = Some(self.intern_shape(fields));
                }
            }
            self.cur_shape = outer_shape;
            self.cur_class = save_class;
            self.defining_class = save_defining;
            self.erased_sig_scope = save_erased_scope;
            self.any_type_params = save_any;
            self.type_params = save_params;
            self.file = save;
            let provisional = self.base_unfilled || self.key_unnamed;
            self.base_unfilled = outer_unfilled || self.base_unfilled;
            self.key_unnamed = outer_unnamed || self.key_unnamed;
            if let Some(mut f) = callable {
                if let Some(properties) = f.properties {
                    let members = self.a.shapes[properties as usize].clone();
                    self.a.shapes[idx as usize].fields = members.fields;
                    self.a.shapes[idx as usize].keys = members.keys;
                    self.a.shapes[idx as usize].written_keys = members.written_keys;
                    self.a.shapes[idx as usize].written_order = members.written_order;
                    self.a.shapes[idx as usize].key_orders = members.key_orders;
                    self.a.shapes[idx as usize].declared_keys = members.declared_keys;
                    self.a.shapes[idx as usize].iface = false;
                    f.properties = Some(idx);
                }
                if provisional && let Some(log) = &mut self.fresh_instances {
                    log.push(id.clone());
                }
                self.instantiations.insert(id, Ty::Fn(Arc::new(f.clone())));
                self.lay_out_deferred();
                self.active_generic_shapes.pop();
                return Ty::Fn(Arc::new(f));
            }
        }
        // The body names types in its own file's scope, which is not the
        // scope of whoever wrote the arguments.
        let save = self.file;
        let save_defining = self.defining_class.take();
        let save_class = self.cur_class.take();
        let save_params = std::mem::replace(&mut self.type_params, vec![args]);
        let save_any = std::mem::replace(&mut self.any_type_params, own_any);
        let save_erased_scope = self.erased_sig_scope.take();
        self.file = from;
        // The bases, resolved here rather than refused. Inside the scope the
        // arguments were pushed into, because `interface Check<T> extends
        // Base<T>` binds its own `T` into the base, which is the whole reason
        // a generic base could not be read in the declaration pass beside the
        // plain ones: the arguments do not exist until there is a use.
        let outer_unfilled = std::mem::take(&mut self.base_unfilled);
        let outer_unnamed = std::mem::take(&mut self.key_unnamed);
        let (inherited, inherited_brands, inherited_index) = self.inherited_fields(&d.extends, idx);
        let value = if inherited.is_empty() && inherited_index.is_none() { self.index_value(&d.body.body) } else { None };
        let built = match value {
            Some(v) => Some(Ty::Dict(Arc::new(v))),
            None => {
                let outer = self.cur_shape.replace(idx);
                let own_index = self.signature_index(&d.body.body);
                let index_value = self.merge_index_value(own_index, inherited_index, d.span);
                self.a.shapes[idx as usize].index_value = index_value.clone();
                self.in_progress_fields.push((idx, inherited.clone()));
                let own = self.in_type_container(|this| this.signature_fields(&d.body.body));
                self.in_progress_fields.pop();
                let brands = self.brands_of(&d.body.body);
                self.cur_shape = outer;
                // The base first, which is the order the declaration reads in
                // and the order `{ ...base, ...own }` enumerates in. A name
                // the derived interface declares again is the derived one's.
                let base_names: Vec<String> =
                    inherited.iter().map(|f| f.name.clone()).collect();
                let mut fields = inherited;
                for f in own {
                    match fields.iter().position(|b: &Field| b.name == f.name) {
                        Some(i) => fields[i] = f,
                        None => fields.push(f),
                    }
                }
                let keys = js_key_order(fields.iter().map(|f| f.name.clone()).collect());
                fields = base_first(fields, &base_names);
                // Whether a value satisfies it or has it, read off the members
                // the way a plain interface reads it. The reservation says
                // witness so that a cycle through one is not a layout no class
                // is; once the members are known the answer is theirs, and
                // leaving the reservation's guess in place made an
                // instantiation and a plain interface with the same fields two
                // types that no value was both of.
                let methods = Self::all_methods(&d.body.body);
                let sh = &mut self.a.shapes[idx as usize];
                sh.iface = methods;
                sh.fields = fields;
                sh.keys.clear();
                sh.key_orders.clear();
                sh.index_value = index_value;
                record_key_order(sh, keys, false);
                sh.brands = merge_brands(brands, inherited_brands);
                None
            }
        };
        // A base with no members yet, or a member whose computed key nothing
        // could name yet: either way this layout is what was reachable at the
        // moment it was asked for rather than what the declaration says, and
        // whoever asked this early undoes it so the walk builds it again.
        if self.base_unfilled || self.key_unnamed {
            self.incomplete_instantiations.insert(id.clone());
            if let Some(log) = &mut self.fresh_instances {
                log.push(id.clone());
            }
        }
        self.base_unfilled = outer_unfilled || self.base_unfilled;
        self.key_unnamed = outer_unnamed || self.key_unnamed;
        self.erased_sig_scope = save_erased_scope;
        self.any_type_params = save_any;
        self.type_params = save_params;
        self.cur_class = save_class;
        self.defining_class = save_defining;
        self.file = save;
        self.active_generic_shapes.pop();
        let ty = built.unwrap_or_else(|| self.a.shape_ty(idx));
        self.instantiations.insert(id, ty.clone());
        ty
    }

    /// Whether `ty` transitively references a generic interface shape currently
    /// being instantiated on `active_generic_shapes`, signaling a self-expanding
    /// polymorphic type tower (`Foo<T> -> Wrap<Foo<T>> -> Foo<...>`).
    fn ty_mentions_active_shape(&self, ty: &Ty, depth: usize) -> bool {
        if depth >= 6 || self.active_generic_shapes.is_empty() {
            return false;
        }
        match ty {
            Ty::Shape(i) | Ty::Iface(i) => {
                if self.active_generic_shapes.iter().any(|(_, _, s)| s == i) {
                    return true;
                }
                if let Some((_, args)) = self.a.shape_origin.get(i) {
                    return args.iter().any(|a| self.ty_mentions_active_shape(a, depth + 1));
                }
                false
            }
            Ty::Opt(inner, _)
            | Ty::Array(inner)
            | Ty::ArrayMin(inner, _)
            | Ty::Promise(inner)
            | Ty::Set(inner)
            | Ty::Dict(inner)
            | Ty::Iter(inner)
            | Ty::AsyncGen(inner) => self.ty_mentions_active_shape(inner, depth + 1),
            Ty::Gen(a, b, c) => {
                self.ty_mentions_active_shape(a, depth + 1)
                    || self.ty_mentions_active_shape(b, depth + 1)
                    || self.ty_mentions_active_shape(c, depth + 1)
            }
            Ty::Map(k, v) => {
                self.ty_mentions_active_shape(k, depth + 1)
                    || self.ty_mentions_active_shape(v, depth + 1)
            }
            Ty::Tuple(t) => t
                .iter()
                .any(|p| self.ty_mentions_active_shape(p, depth + 1)),
            Ty::OpenTuple(o) => {
                self.ty_mentions_active_shape(&o.array, depth + 1)
                    || o.head.iter().any(|p| self.ty_mentions_active_shape(p, depth + 1))
                    || self.ty_mentions_active_shape(&o.rest, depth + 1)
            }
            Ty::Fn(f) => {
                f.params.iter().any(|p| self.ty_mentions_active_shape(p, depth + 1))
                    || self.ty_mentions_active_shape(&f.ret, depth + 1)
                    || f.properties.is_some_and(|p| self.ty_mentions_active_shape(&Ty::Shape(p), depth + 1))
            }
            Ty::Sum(i) => self
                .a
                .sums
                .get(*i as usize)
                .is_some_and(|s| s.members.iter().any(|m| self.ty_mentions_active_shape(m, depth + 1))),
            _ => false,
        }
    }

    /// The fields an `extends` clause list contributes, in the order written.
    ///
    /// Read as types rather than looked up by name, which is what lets a base
    /// carry arguments and lets one live in another file: `$ZodCheck<T>` and an
    /// imported `$ZodType` are both a type reference and neither is a name in
    /// this file's interface table. A clause that does not resolve to a layout
    /// contributes nothing and says so once.
    fn inherited_fields(
        &mut self,
        extends: &'a [TSInterfaceHeritage<'a>],
        target_idx: u32,
    ) -> (Vec<Field>, Vec<Ty>, Option<Ty>) {
        let mut out: Vec<Field> = Vec::new();
        let mut brands: Vec<Ty> = Vec::new();
        let mut index_value = None;
        for heritage in extends {
            let Some(bi) = self.heritage_shape(heritage) else { continue };
            // A base with no members yet is one `define_types` has not
            // reached, and merging it contributes nothing that will still be
            // true later. The instantiation around this is provisional, and
            // `instantiate` logs it so whoever asked this early can undo it.
            if self.interface_pending(bi)
                || self.active_generic_shapes.iter().any(|(_, _, s)| *s == bi)
                || self.deferred_joins.iter().any(|j| j.at == bi)
                || (self.a.shapes[bi as usize].fields.is_empty() && self.a.shapes[bi as usize].index_value.is_none())
            {
                self.base_unfilled = true;
            }
            index_value = self.merge_index_value(index_value, self.a.shapes[bi as usize].index_value.clone(), heritage.span);
            let mut base_fields = self.a.shapes[bi as usize].fields.clone();
            let base_this = self.this_origins_of(bi);
            if bi != target_idx && !base_this.is_empty() {
                let target = self.shape_ty(target_idx);
                let mut memo = HashMap::default();
                for f in &mut base_fields {
                    if self.ty_mentions_any_shape(&f.ty, &base_this, &mut HashSet::default()) {
                        f.ty = self.rebind_this_shapes(&f.ty, &base_this, &target, &mut memo);
                    }
                }
                self.shapes_with_this.insert(target_idx);
            }
            for f in base_fields {
                match out.iter().position(|b: &Field| b.name == f.name) {
                    Some(i) => out[i] = f,
                    None => out.push(f),
                }
            }
            brands.extend(self.a.shapes[bi as usize].brands.iter().cloned());
        }
        (out, merge_brands(brands, Vec::new()), index_value)
    }

    /// The arguments a use gives a generic declaration, filled out with the
    /// defaults it declared.
    /// An argument held as `unknown` for a constrained parameter, read inside
    /// the class as the constraint, as `any` is: it says nothing more about
    /// the value than the constraint does. `{}` is held as `unknown`, so
    /// `Hono<BlankEnv>` then lays its fields out as `Hono<Env>` does, and the
    /// two are twins rather than two layouts whose `env` fields differ and
    /// which no value can be both of. The instance is still keyed by the
    /// `unknown`, which relates to any argument the other is at.
    pub(super) fn unknown_at_constraint(
        &mut self,
        p: &crate::infer::TypeParam<'a>,
        home: FileId,
        settled: &HashMap<String, Ty>,
        t: Ty,
    ) -> Ty {
        if !matches!(t, Ty::Unknown | Ty::Any | Ty::Error) {
            return t;
        }
        let Some(c) = p.constraint else { return t };
        if matches!(c, TSType::TSAnyKeyword(_) | TSType::TSUnknownKeyword(_)) {
            return t;
        }
        let save = self.file;
        self.file = home;
        self.type_params.push(settled.clone());
        let quiet = std::mem::replace(&mut self.quiet, true);
        let ty = self.resolve(c);
        self.quiet = quiet;
        self.type_params.pop();
        self.file = save;
        if matches!(ty, Ty::Error) { t } else { ty }
    }

    /// The keys every member of a union of object types has: `None` for
    /// every string, where each member is a record, and the sorted names
    /// otherwise. `None` from the outer `Option` where a member is not an
    /// object, whose keys are not a set of names.
    pub(super) fn common_keys(&self, t: &Ty) -> Option<Option<Vec<String>>> {
        let members: Vec<Ty> = match t {
            Ty::Sum(i) => self.a.sums[*i as usize].members.clone(),
            Ty::Union(u) => self.a.unions[*u as usize].members.iter().map(|(_, o)| self.a.member_ty(o)).collect(),
            _ => return None,
        };
        let mut common: Option<Vec<String>> = None;
        for m in &members {
            let keys: Option<Vec<String>> = match m.inner() {
                Ty::Dict(_) => None,
                m if m.named_shape().is_some() || matches!(m, Ty::Class(_)) => {
                    let mut names: Vec<String> = self
                        .projection_members(m)?
                        .into_iter()
                        .map(|(name, _)| name.to_string())
                        .collect();
                    names.sort();
                    names.dedup();
                    Some(names)
                }
                _ => return None,
            };
            common = match (common, keys) {
                (None, k) => k,
                (c, None) => c,
                (Some(c), Some(k)) => Some(c.into_iter().filter(|n| k.contains(n)).collect()),
            };
        }
        Some(common)
    }

    /// What a type parameter is where nothing says: its default, read in
    /// the declaring file over the arguments settled so far, an `any` default
    /// being the constraint, or `unknown` with none; else the constraint.
    /// `None` where the declaration has neither.
    pub(super) fn declared_default(
        &mut self,
        p: &crate::infer::TypeParam<'a>,
        home: FileId,
        settled: &HashMap<String, Ty>,
    ) -> Option<Ty> {
        let t = match (p.default, p.constraint) {
            (Some(TSType::TSAnyKeyword(_)), Some(c)) => c,
            (Some(TSType::TSAnyKeyword(_)), None) => return Some(Ty::Unknown),
            (Some(d), _) => d,
            (None, Some(c)) => c,
            (None, None) => return None,
        };
        let save = self.file;
        self.file = home;
        self.type_params.push(settled.clone());
        let ty = self.resolve(t);
        self.type_params.pop();
        self.file = save;
        Some(ty)
    }

    pub(super) fn bind_type_args(
        &mut self,
        span: Span,
        name: &str,
        home: FileId,
        params: &[crate::infer::TypeParam<'a>],
        written: TypeArgs<'_, 'a>,
    ) -> Option<HashMap<String, Ty>> {
        if written.count() > params.len() {
            self.err(
                span,
                format!(
                    "`{name}` takes {} type argument(s) and was given {}",
                    params.len(),
                    written.count()
                ),
            );
            return None;
        }
        let next_depth = self.type_params.len() + 1;
        self.any_type_params.retain(|(d, _)| *d < next_depth);
        let mut out: HashMap<String, Ty> = HashMap::default();
        for (i, p) in params.iter().enumerate() {
            // A default and a constraint are the declaration's own syntax, so
            // they name types in the declaring file's scope. The arguments
            // written at the use are not: they name types where they were
            // written. `CommandDef` used bare in another file resolved its
            // default `ArgsDef` in that file, which does not import it.
            let in_scope = |me: &mut Self, t: &'a TSType<'a>, out: &HashMap<String, Ty>| {
                let save = me.file;
                me.file = home;
                me.type_params.push(out.clone());
                me.in_type_param_constraint += 1;
                let ty = me.resolve(t);
                me.in_type_param_constraint -= 1;
                me.type_params.pop();
                me.file = save;
                ty
            };
            let any = written.is_any(i);
            let given = i < written.count();
            let t = match (given, p.default, p.constraint) {
                // `CommandDef<any>` says the argument does not matter, and
                // what a constrained parameter is when it does not matter is
                // the constraint: that is the most general type the
                // declaration accepts. Without this the argument would be
                // `unknown`, which satisfies no constraint and makes every use
                // of it inside the body an error about the wrong thing.
                (true, _, Some(c)) if any => {
                    let c_ty = in_scope(self, c, &out);
                    let phantom = matches!(
                        c_ty.inner(),
                        Ty::Shape(s) | Ty::Iface(s)
                            if self.a.shapes.get(*s as usize).is_some_and(|sh| {
                                !sh.fields.is_empty()
                                    && sh.fields.iter().all(|f| f.name.starts_with('~'))
                            })
                    );
                    if phantom {
                        self.any_type_params.push((next_depth, p.name.clone()));
                        Ty::Unknown
                    } else {
                        c_ty
                    }
                }
                // The same sentence for a parameter with nothing to fall back
                // to. What a type argument that does not matter is, when the
                // declaration says nothing about it, is `unknown`: the type
                // the parameter already has where no argument is written at
                // all, and the one the refusal points at. A value that lands
                // in one still cannot be read without a test. Remember that
                // it came from `any` so conditional types like `Entry<any>`'s
                // `[R] extends [Request<infer _A, ...>]` evaluate with `any`.
                (true, _, None) if any => {
                    self.any_type_params.push((next_depth, p.name.clone()));
                    Ty::Unknown
                }
                (true, _, _) => written.get(self, i).unwrap_or(Ty::Error),
                // The same thing said as a default rather than at a use.
                // `E extends Env = any` is a declaration declining to repeat
                // itself, and what it declines to repeat is `Env`: no other
                // type both satisfies the constraint and is more general.
                // Reading it that way only ever refuses more than `tsc`, which
                // lets `any` past every test, so it cannot accept a program
                // `tsc` rejects. 57 of the 58 such defaults Hono reaches are
                // this shape.
                (false, Some(_), _) | (false, None, Some(_)) => {
                    self.declared_default(p, home, &out).expect("a default or a constraint")
                }
                (false, None, None) => {
                    self.err(
                        span,
                        format!("`{name}` needs a type argument for `{}`", p.name),
                    );
                    return None;
                }
            };
            out.insert(p.name.clone(), t);
        }
        Some(out)
    }

    /// A spread in a tuple, `...T`: fixed tuples splice directly before any
    /// variadic spread, and variadic spreads (`T[]`, `ArrayMin`, `OpenTuple`)
    /// are accepted at any position (leading, middle, or trailing).
    pub(super) fn spread_into_tuple(
        &self,
        builder: &mut TupleBuilder,
        spread: &Ty,
    ) -> Result<(), String> {
        match spread.peel_opt() {
            Ty::Tuple(items) => {
                if builder.open {
                    for (idx, item) in items.iter().enumerate() {
                        builder.tail.push((item.clone(), items.is_optional(idx)));
                    }
                    builder.min_len += items.required_count();
                } else {
                    builder.head.extend(items);
                }
                Ok(())
            }
            Ty::OpenTuple(o) => {
                if builder.open {
                    for item in o.head.iter() {
                        builder.variadic_elems.push(item.clone());
                    }
                    builder.variadic_elems.push(o.rest.clone());
                    builder.min_len += o.min_len;
                } else {
                    builder.head.extend(&o.head);
                    builder.variadic_elems.push(o.rest.clone());
                    builder.min_len += o.min_len.saturating_sub(o.head.required_count());
                    builder.open = true;
                }
                Ok(())
            }
            _ => match spread.inner() {
                // `never[]` is always empty, so spreading it into a tuple adds
                // zero elements regardless of position.
                Ty::Array(elem) if **elem == Ty::Never => Ok(()),
                Ty::Array(elem) => {
                    builder.open = true;
                    builder.variadic_elems.push((**elem).clone());
                    builder.min_len += spread.minimum_len();
                    Ok(())
                }
                other => Err(format!(
                    "a tuple spread needs a tuple; `{}` has no length, so the elements after it are at no fixed offset",
                    self.a.show(other)
                )),
            },
        }
    }

    /// A tuple once its elements are read. One left open by a variadic spread
    /// collapses to `Array`/`ArrayMin` when homogeneous (or when `head` is
    /// empty), and otherwise to `OpenTupleTy` keeping per-position `head`
    /// types and the joined rest/tail type.
    pub(super) fn close_tuple(
        &mut self,
        builder: TupleBuilder,
    ) -> Result<Ty, (String, crate::ty::TupleTy)> {
        if !builder.open {
            return Ok(Ty::Tuple(builder.head));
        }
        let minimum = builder.head.required_count() + builder.min_len;
        let mut rest_members: Vec<Ty> = Vec::with_capacity(builder.variadic_elems.len() + builder.tail.len());
        rest_members.extend(builder.variadic_elems.iter().cloned());
        rest_members.extend(builder.tail.iter().map(|(e, _)| e.clone()));
        let first = rest_members[0].clone();
        let rest_homogeneous = rest_members.iter().all(|e| *e == first);
        let rest_ty = if rest_homogeneous {
            first
        } else {
            let mut parts = UnionParts::default();
            for e in &rest_members {
                self.collect_member(e.clone(), &mut parts);
            }
            let assembled = self.assemble_union(Span::default(), parts);
            let joined = match assembled.inner() {
                Ty::Sum(i) => {
                    let ms = self.a.sums[*i as usize].members.clone();
                    if crate::ty::sum_slots(&ms).is_none()
                        && ms.iter().all(|m| {
                            *m == Ty::Unknown || *m == Ty::Described || self.compatible(m, &Ty::Unknown)
                        })
                    {
                        Ty::Unknown
                    } else {
                        assembled
                    }
                }
                _ => assembled,
            };
            for e in &rest_members {
                let _ = self.compatible(e, &joined);
            }
            joined
        };
        if builder.head.iter().all(|e| *e == rest_ty) {
            let array = Ty::Array(Arc::new(rest_ty));
            return Ok(if minimum == 0 { array } else { Ty::ArrayMin(Arc::new(array), minimum) });
        }
        // Variadic heterogeneous tuple `[T0, T1, ...U[]]`: stored at runtime as
        // `Array<union(T0, T1, U)>` while retaining per-position head types and
        // trailing rest type for indexing and destructuring.
        let mut parts = UnionParts::default();
        for e in builder.head.iter() {
            self.collect_member(e.clone(), &mut parts);
        }
        self.collect_member(rest_ty.clone(), &mut parts);
        let assembled = self.assemble_union(Span::default(), parts);
        let joined = match assembled.inner() {
            Ty::Sum(i) => {
                let ms = self.a.sums[*i as usize].members.clone();
                if crate::ty::sum_slots(&ms).is_none()
                    && ms.iter().all(|m| {
                        *m == Ty::Unknown || *m == Ty::Described || self.compatible(m, &Ty::Unknown)
                    })
                {
                    Ty::Unknown
                } else {
                    assembled
                }
            }
            _ => assembled,
        };
        for e in builder.head.iter() {
            let _ = self.compatible(e, &joined);
        }
        let _ = self.compatible(&rest_ty, &joined);
        let joined_array = Ty::Array(Arc::new(joined));
        Ok(Ty::OpenTuple(Arc::new(crate::ty::OpenTupleTy {
            array: joined_array,
            head: builder.head,
            rest: rest_ty,
            min_len: minimum,
        })))
    }

    /// One pattern, reusing an entry when the same pattern was written before.
    ///
    /// Two spellings of one pattern are one matcher, which is what makes a
    /// pattern in a loop cost one function rather than one per use.
    pub(super) fn intern_regex(&mut self, re: crate::regex::Regex) -> u32 {
        if let Some(i) = self
            .a
            .regexes
            .iter()
            .position(|r| r.source == re.source && r.flags == re.flags)
        {
            return i as u32;
        }
        self.a.regexes.push(re);
        self.a.regexes.len() as u32 - 1
    }

    /// The index of a sum with these members, reusing one that already has
    /// them.
    ///
    /// The order is canonical rather than the order they were written, so
    /// `string | number` and `number | string` are one type with one set of
    /// tags. Everything downstream reads the interned order: the tag a value
    /// is built with, the arm a narrowing selects and the switch the drop
    /// emits all index this list.
    /// The tagged cell a recursive alias settles on: `unknown`'s six shapes
    /// with each container holding the cell rather than an `unknown`.
    ///
    /// It is `unknown`'s member list and not `unknown`, because `unknown` is
    /// that list plus the described box: the box takes a `Date` and a JSON
    /// document does not, so answering `unknown` compiles
    /// `const j: JSONValue = new Date()`, which `tsc` rejects.
    ///
    /// The members name the sum itself, which is why it is pushed before they
    /// are built and why the index is kept: `intern_sum` matches on the list,
    /// and a list that mentions its own index cannot be looked up by one that
    /// does not. Nothing walks a member list without a bound, `write_ty`
    /// stopping at three and everything else asking a question of the member
    /// rather than of what is inside it.
    /// What an alias contributes to the cycle it is in, read off its own body.
    ///
    /// An occurrence reached while the alias is already being expanded has no
    /// answer yet, and the shape it will have is the head of its body: a
    /// record for an index signature, an array for `T[]`, and the cell itself
    /// for a union, which is the alias the knot is tied at. That is the whole
    /// of what `assemble_union` needs, because what it asks is which of the six
    /// shapes are present.
    ///
    /// Answering `unknown` for all three was the first attempt and it accepts
    /// too much: `type JsonArray = (JsonPrimitive | JsonArray)[]` has no record
    /// in it, and a union of the primitives beside an `unknown` looked like the
    /// cell, so `const a: JsonArray = [{}]` compiled where `tsc` refuses it.
    fn cycle_shape(body: &TSType<'a>) -> Ty {
        let cell = || Box::new(Ty::Unknown);
        match body {
            TSType::TSArrayType(_) => Ty::Array(Arc::from(cell())),
            TSType::TSTypeLiteral(l)
                if l.members.iter().any(|m| matches!(m, TSSignature::TSIndexSignature(_))) =>
            {
                Ty::Dict(Arc::from(cell()))
            }
            TSType::TSTypeReference(r) => match &r.type_name {
                TSTypeName::IdentifierReference(id)
                    if matches!(id.name.as_str(), "Array" | "ReadonlyArray") =>
                {
                    Ty::Array(Arc::from(cell()))
                }
                TSTypeName::IdentifierReference(id) if id.name == "Record" => Ty::Dict(Arc::from(cell())),
                _ => Ty::Unknown,
            },
            _ => Ty::Unknown,
        }
    }

    /// The alias's body resolved a second time, with a layout reserved for
    /// the alias itself, for a cycle the `unknown` cell did not close.
    ///
    /// `None` where the body is not a union or the second pass did not reach
    /// a discriminated union either, and the caller then refuses the alias the
    /// way it always did. An attempt this early in the pass can fail for a
    /// reason that goes away: a generic arm's own layout is reserved empty
    /// before its fields are resolved, so it carries no discriminant yet and
    /// the union has nothing to tag its members by. The reservation is kept
    /// and the next use tries again against it, which is what makes every
    /// attempt build the same arms; a filled one is answered at the entry and
    /// never reaches here.
    fn reserved_union_pass(
        &mut self,
        from: FileId,
        name: &str,
        body: &'a TSType<'a>,
        span: Span,
    ) -> Option<Ty> {
        let key = (from, name.to_string());
        if !matches!(body, TSType::TSUnionType(_)) {
            return None;
        }
        let existed = self.alias_unions.contains_key(&key);
        let idx = self.reserve_union(from, name);
        self.expanding.insert(key.clone());
        let save = self.file;
        let outer_scope = std::mem::replace(&mut self.ns_scope, ns_prefix(name));
        self.file = from;
        let t = self.resolve(body);
        self.ns_scope = outer_scope;
        self.file = save;
        self.expanding.remove(&key);
        let did_recurse = self.recursed.remove(&key);
        let Ty::Union(built) = *t.inner() else {
            if self.awaits_layouts(&t) && self.tagged_as_written(from, name, body) {
                if !self.deferred_unions.iter().any(|u| u.at == idx) {
                    let (awaits_ifaces, awaits_classes) = self.pending_layouts_in(&t);
                    self.deferred_unions.push(crate::infer::DeferredUnion {
                        at: idx,
                        from,
                        name: name.to_string(),
                        body,
                        span,
                        awaits_ifaces,
                        awaits_classes,
                    });
                }
                return Some(opt_if(Ty::Union(idx), t.nullish().unwrap_or_default()));
            }
            if self.a.unions[idx as usize].members.is_empty() {
                self.alias_unions.remove(&key);
            }
            return None;
        };
        let nullish = t.nullish().unwrap_or_default();
        if built != idx && !existed && !did_recurse {
            if idx as usize + 1 == self.a.unions.len() {
                self.a.unions.pop();
            }
            self.alias_unions.insert(key, built);
            return Some(opt_if(Ty::Union(built), nullish));
        }
        if built != idx {
            self.a.unions[idx as usize] = self.a.unions[built as usize].clone();
            self.a.index_union_shapes(idx);
            if built as usize == self.a.unions.len() - 1 {
                self.a.unions.pop();
            }
        }
        Some(opt_if(Ty::Union(idx), nullish))
    }

    fn collapse_json_document_sum(&mut self, idx: u32, members: &[Ty]) -> Option<Ty> {
        let is_self = |e: &Ty| {
            *e == Ty::Sum(idx)
                || matches!(e, Ty::Opt(inner, n) if **inner == Ty::Sum(idx) && n.null && !n.undef)
        };
        let mut norm: Vec<Ty> = members
            .iter()
            .map(|m| match m {
                Ty::Array(e) if is_self(e) => Ty::Array(Arc::new(Ty::Unknown)),
                Ty::Dict(e) if is_self(e) => Ty::Dict(Arc::new(Ty::Unknown)),
                other => other.clone(),
            })
            .collect();
        norm.sort();
        let mut want = crate::ty::unknown_members();
        want.sort();
        if norm == want {
            let cell = Ty::Sum(self.cell_sum());
            self.cells += 1;
            Some(cell)
        } else {
            None
        }
    }

    fn reserved_sum_pass(
        &mut self,
        from: FileId,
        name: &str,
        body: &'a TSType<'a>,
    ) -> Option<Ty> {
        let key = (from, name.to_string());
        if !matches!(body, TSType::TSUnionType(_)) {
            return None;
        }
        let idx = if let Some(&existing) = self.plain_alias_sums.get(&key) {
            existing
        } else {
            let i = self.a.sums.len() as u32;
            self.a.sums.push(crate::infer::SumInfo { members: Vec::new() });
            self.plain_alias_sums.insert(key.clone(), i);
            i
        };
        self.expanding.insert(key.clone());
        let save = self.file;
        let outer_scope = std::mem::replace(&mut self.ns_scope, ns_prefix(name));
        self.file = from;
        let t = self.resolve(body);
        self.ns_scope = outer_scope;
        self.file = save;
        self.expanding.remove(&key);
        self.recursed.remove(&key);
        let Ty::Sum(built) = *t.inner() else {
            if self.a.sums[idx as usize].members.is_empty() {
                self.plain_alias_sums.remove(&key);
            }
            return None;
        };
        if crate::ty::sum_slots(&self.a.sums[built as usize].members).is_none() {
            self.plain_alias_sums.remove(&key);
            return None;
        }
        let nullish = t.nullish().unwrap_or_default();
        let mut folded = self.a.sums[built as usize].members.clone();
        if nullish.null {
            folded.push(Ty::Null);
            folded.sort();
            folded.dedup();
        }
        if let Some(Ty::Sum(cell)) = self.collapse_json_document_sum(idx, &folded) {
            self.a.sums[idx as usize] = crate::infer::SumInfo { members: folded };
            self.note_sum(idx);
            self.plain_alias_sums.insert(key, cell);
            return Some(if nullish.undef {
                Ty::Sum(cell).opt_with(crate::ty::Nullish::UNDEF)
            } else {
                Ty::Sum(cell)
            });
        }
        if built != idx {
            let members = self.a.sums[built as usize].members.clone();
            self.a.sums[idx as usize] = crate::infer::SumInfo { members };
            self.note_sum(idx);
        }
        Some(opt_if(Ty::Sum(idx), nullish))
    }

    /// The discriminated union an alias that names itself through a union
    /// body answers, reserved empty and filled when the body has resolved.
    ///
    /// One per alias and kept, because two reservations for one name would
    /// make an arm that carries the alias two layouts and the union over them
    /// two types no value is both of.
    fn reserve_union(&mut self, from: FileId, name: &str) -> u32 {
        if let Some(i) = self.alias_unions.get(&(from, name.to_string())) {
            return *i;
        }
        let i = self.a.push_union(UnionInfo {
            tag: String::new(),
            members: Vec::new(),
            numeric: false,
        });
        self.alias_unions.insert((from, name.to_string()), i);
        i
    }

    pub(super) fn cell_sum(&mut self) -> u32 {
        if let Some(i) = self.a.cell_sum {
            return i;
        }
        let i = self.a.sums.len() as u32;
        self.a.sums.push(crate::infer::SumInfo { members: Vec::new() });
        let me = Ty::Sum(i);
        let mut members: Vec<Ty> = crate::ty::unknown_members()
            .into_iter()
            .map(|m| match m {
                Ty::Array(_) => Ty::Array(Arc::new(me.clone())),
                Ty::Dict(_) => Ty::Dict(Arc::new(me.clone())),
                other => other,
            })
            .collect();
        members.sort();
        self.a.sums[i as usize].members = members;
        self.note_sum(i);
        self.a.cell_sum = Some(i);
        i
    }

    fn normalize_boolean_members(members: &mut Vec<Ty>) {
        // `true | false` is `boolean`, and so is `boolean | true`. Both
        // spellings would otherwise want two tags for one slot: a literal
        // boolean is held as the singleton a `boolean` is, and the encoding
        // tells the two apart by which singleton rather than by the tag.
        let has_bool = members.contains(&Ty::Bool)
            || (members.contains(&Ty::BoolLit(true)) && members.contains(&Ty::BoolLit(false)));
        if has_bool {
            members.retain(|m| !matches!(m, Ty::BoolLit(_)));
            if !members.contains(&Ty::Bool) {
                members.push(Ty::Bool);
            }
        }
    }

    pub(super) fn intern_sum(&mut self, mut members: Vec<Ty>) -> u32 {
        Self::normalize_boolean_members(&mut members);
        // The order is the type's own rather than a string built out of it:
        // this runs once per union the program spells, and formatting every
        // member to compare them was an allocation per member per union.
        members.sort();
        if let Some(&i) = self.sum_index.get(&members)
            && self.a.sums[i as usize].members == members
        {
            return i;
        }
        let i = self.a.sums.len() as u32;
        self.a.sums.push(crate::infer::SumInfo { members });
        self.note_sum(i);
        i
    }

    /// `sum_index` told of sum `i`'s members, keeping the first sum that has
    /// them, which is what a scan in order would have found.
    /// An alias that holds itself through a container, resolved in the file
    /// that declares it to the one sum every mention of it shares; `None`
    /// for any other alias.
    pub(super) fn recursive_alias(&mut self, from: FileId, n: &str, body: &'a TSType<'a>, span: Span) -> Option<Ty> {
        let union = recursive_container_body(body, n);
        if !union && !recursive_container_itself(body, n) {
            return None;
        }
        let save = self.file;
        self.file = from;
        let outer = std::mem::replace(&mut self.ns_scope, ns_prefix(n));
        let key = (from, n.to_string(), Vec::new());
        let ty = if union {
            self.recursive_container_union(key, body, span)
        } else {
            self.recursive_container_alias(key, body, span)
        };
        self.ns_scope = outer;
        self.file = save;
        Some(ty)
    }

    /// Close a plain type alias whose resolution hit a cycle back to itself:
    /// settle on the JSON cell sum, a reserved discriminated union, or a
    /// reserved sum. Shared by `resolve` and `lower` so indirectly cyclic
    /// aliases (such as `MutableJson -> MutableJsonArray -> MutableJson`)
    /// settle to the exact same representation regardless of entry path.
    fn close_recursive_plain_alias(
        &mut self,
        from: FileId,
        n: &str,
        body: &'a TSType<'a>,
        span: Span,
        t: Ty,
        cells: u32,
    ) -> Option<Ty> {
        let cell = self.cell_sum();
        let is_cell = |x: &Ty| *x == Ty::Unknown || *x == Ty::Sum(cell);
        let settled = self.cells > cells
            && match &t {
                Ty::Unknown => true,
                Ty::Sum(i) => *i == cell,
                Ty::Array(e) | Ty::Dict(e) => is_cell(e),
                _ => false,
            };
        if settled {
            let out = match t {
                Ty::Unknown => Ty::Sum(cell),
                Ty::Array(e) if *e == Ty::Unknown => Ty::Array(Arc::new(Ty::Sum(cell))),
                Ty::Dict(e) if *e == Ty::Unknown => Ty::Dict(Arc::new(Ty::Sum(cell))),
                other => other,
            };
            if out == Ty::Sum(cell) {
                self.plain_alias_sums.insert((from, n.to_string()), cell);
            }
            return Some(out);
        }
        if let Some(u) = self.reserved_union_pass(from, n, body, span) {
            return Some(u);
        }
        if self.awaits_layouts(&t) && self.tagged_as_written(from, n, body) {
            let nullish = t.nullish().unwrap_or_default();
            let fresh = !self.alias_unions.contains_key(&(from, n.to_string()));
            let at = self.reserve_union(from, n);
            if fresh {
                let (awaits_ifaces, awaits_classes) = self.pending_layouts_in(&t);
                self.deferred_unions.push(crate::infer::DeferredUnion {
                    at,
                    from,
                    name: n.to_string(),
                    body,
                    span,
                    awaits_ifaces,
                    awaits_classes,
                });
            }
            return Some(opt_if(Ty::Union(at), nullish));
        }
        self.reserved_sum_pass(from, n, body)
    }

    /// Resolve a plain type alias that hit a cycle during `lower_view`,
    /// closing it through `decl.rs`'s single recursive-alias settlement path.
    pub(super) fn resolve_recursive_plain_alias(
        &mut self,
        from: FileId,
        n: &str,
        body: &'a TSType<'a>,
        span: Span,
    ) -> Option<Ty> {
        let key = (from, n.to_string());
        if self.expanding.contains(&key) {
            return None;
        }
        let mark = self.error_mark();
        let quiet = std::mem::replace(&mut self.quiet, true);
        let res = if matches!(body, TSType::TSUnionType(_))
            && self.tagged_as_written(from, n, body)
            && let Some(u) = self.reserved_union_pass(from, n, body, span)
        {
            Some(u)
        } else {
            self.expanding.insert(key.clone());
            let save = self.file;
            let cells = self.cells;
            self.file = from;
            let outer = std::mem::replace(&mut self.ns_scope, ns_prefix(n));
            let t = self.resolve(body);
            self.ns_scope = outer;
            self.file = save;
            self.expanding.remove(&key);
            if self.recursed.remove(&key) {
                self.close_recursive_plain_alias(from, n, body, span, t, cells)
            } else {
                None
            }
        };
        if res.is_none() || self.error_mark() != mark {
            self.rollback_errors(mark);
        }
        self.quiet = quiet;
        res
    }

    pub(super) fn note_sum(&mut self, i: u32) {
        let members = self.a.sums[i as usize].members.clone();
        if members.is_empty() {
            return;
        }
        let first = self.sum_index.entry(members).or_insert(i);
        *first = (*first).min(i);
        self.a.index_sum_unions(i);
    }

    /// Whether class `key` is a class expression bound to a `const` declared
    /// as `new (...) => name`.
    fn constructs_named(&self, key: &str, name: &str) -> bool {
        let Some((f, node, _)) = self.a.class_declarations.get(key) else { return false };
        self.constructs_named_decl(*f, *node, name)
    }

    pub(super) fn constructs_named_decl(&self, f: FileId, node: NodeId, name: &str) -> bool {
        let unit = self.graph.unit(f);
        let Some(local) = unit.local_node_id(node) else { return false };
        let nodes = unit.semantic.nodes();
        if !matches!(nodes.kind(local), oxc_ast::AstKind::Class(c) if c.r#type == ClassType::ClassExpression) {
            return false;
        }
        let Some(declarator) = nodes.ancestor_ids(local).find(|&n| !matches!(nodes.kind(n), oxc_ast::AstKind::ParenthesizedExpression(_))) else {
            return false;
        };
        let oxc_ast::AstKind::VariableDeclarator(d) = nodes.kind(declarator) else { return false };
        let Some(annotation) = &d.type_annotation else { return false };
        let TSType::TSConstructorType(ctor) = &annotation.type_annotation else { return false };
        matches!(&ctor.return_type.type_annotation, TSType::TSTypeReference(r)
            if matches!(&r.type_name, TSTypeName::IdentifierReference(id) if id.name == name))
    }

    fn build_union(&mut self, _span: Span, members: &[(Span, Ty)]) -> Option<Ty> {
        let idx: Vec<FieldOwner> = members
            .iter()
            .map(|(_, t)| match t {
                Ty::Shape(i) => FieldOwner::Shape(*i),
                Ty::Class(c) => FieldOwner::Class(c.clone()),
                _ => unreachable!("build_union takes object members only"),
            })
            .collect();

        // What each member declares, read once. A class and a shape are both
        // a field list here, which is the whole of what a discriminant asks
        // about: `type AST = Declaration | Null | ...` is a union of classes
        // wherever an interface stands beside a class of its name, and
        // reading only shapes made twenty-one of those a `Sum`.
        let fields: Vec<&[Field]> = idx.iter().map(|o| self.a.member_fields(o)).collect();
        let field_of = |at: usize, name: &str| -> Option<&Field> {
            fields[at].iter().find(|f| f.name == name)
        };

        // A field is a candidate when every member has it with a literal type.
        // `tsc` allows a member to hold a union of literals here; this wants
        // one literal per member, because the tag has to be a single value.
        let mut candidates: Vec<String> = fields[0]
            .iter()
            .filter(|f| tag_literal(&f.ty).is_some())
            .map(|f| f.name.clone())
            .collect();
        candidates.retain(|name| {
            (0..idx.len())
                .all(|at| field_of(at, name).and_then(|f| tag_literal(&f.ty)).is_some())
        });
        // And the literals it holds must all differ, or the tag does not tell
        // the members apart.
        candidates.retain(|name| {
            let mut seen: Vec<String> = Vec::new();
            for at in 0..idx.len() {
                let Some(f) = field_of(at, name) else { return false };
                let Some(v) = tag_literal(&f.ty) else { return false };
                if seen.contains(&v) {
                    return false;
                }
                seen.push(v);
            }
            true
        });

        // No field tells the members apart: the caller falls back to a `Sum`,
        // which carries its own tag and needs no field to agree on. When more
        // than one field partitions the members 1-to-1 (e.g. `_tag` and `_op`),
        // pick a canonical one (`_tag` if present, else the first in sorted
        // order) so every spelling of the union agrees on one discriminant.
        if candidates.is_empty() {
            return None;
        }
        candidates.sort();
        let tag = if candidates.iter().any(|c| c == "_tag") {
            "_tag".to_string()
        } else {
            candidates.into_iter().next()?
        };

        // Whether the tag is a whole number, taken from the first member: the
        // candidate filter already made every member agree on the kind.
        let numeric =
            field_of(0, &tag).is_some_and(|f| matches!(f.ty, Ty::NumSet(_)));
        let mut list: Vec<(String, FieldOwner)> = Vec::new();
        for (at, o) in idx.iter().enumerate() {
            let Some(f) = field_of(at, &tag) else { continue };
            let Some(v) = tag_literal(&f.ty) else { continue };
            list.push((v, o.clone()));
        }
        // Two spellings of the same union are one type, so the members are put
        // in a canonical order and an existing entry is reused.
        list.sort();
        if let Some(u) = self.a.unions.iter().position(|u| u.tag == tag && u.members == list && u.numeric == numeric) {
            return Some(Ty::Union(u as u32));
        }
        Some(Ty::Union(self.a.push_union(UnionInfo { tag, members: list, numeric })))
    }

    /// Merge duplicate-tag members of a tagged union (such as
    /// `Result<A, never> | Result<never, E>` where both arms contribute a
    /// `"Success"` shape and a `"Failure"` shape) so `build_union` produces a
    /// clean discriminated `Ty::Union` instead of falling back to an inflated
    /// `Ty::Sum`.
    fn dedup_tagged_union_members(&mut self, span: Span, members: &[Ty]) -> Option<Vec<Ty>> {
        if members.len() < 3 {
            return None;
        }
        let owners: Vec<FieldOwner> = members
            .iter()
            .map(|t| match t {
                Ty::Shape(i) => FieldOwner::Shape(*i),
                Ty::Class(c) => FieldOwner::Class(c.clone()),
                _ => unreachable!("dedup_tagged_union_members takes object members only"),
            })
            .collect();
        let fields: Vec<&[Field]> = owners.iter().map(|o| self.a.member_fields(o)).collect();
        let field_of = |at: usize, name: &str| -> Option<&Field> {
            fields[at].iter().find(|f| f.name == name)
        };
        let mut candidates: Vec<String> = fields[0]
            .iter()
            .filter(|f| tag_literal(&f.ty).is_some())
            .map(|f| f.name.clone())
            .collect();
        candidates.retain(|name| {
            let mut distinct: Vec<String> = Vec::new();
            for at in 0..owners.len() {
                let Some(f) = field_of(at, name) else { return false };
                let Some(v) = tag_literal(&f.ty) else { return false };
                if !distinct.contains(&v) {
                    distinct.push(v);
                }
            }
            distinct.len() >= 2 && distinct.len() < owners.len()
        });
        if candidates.is_empty() {
            return None;
        }
        candidates.sort();
        let tag = if candidates.iter().any(|c| c == "_tag") {
            "_tag".to_string()
        } else {
            candidates.into_iter().next()?
        };
        let mut groups: Vec<(String, Vec<Ty>)> = Vec::new();
        for (at, m) in members.iter().enumerate() {
            let v = tag_literal(&field_of(at, &tag)?.ty)?;
            if let Some((_, g)) = groups.iter_mut().find(|(k, _)| *k == v) {
                g.push(m.clone());
            } else {
                groups.push((v, vec![m.clone()]));
            }
        }
        let mut out: Vec<Ty> = Vec::with_capacity(groups.len());
        for (_, group) in groups {
            if group.len() == 1 {
                out.push(group.into_iter().next()?);
                continue;
            }
            let mut shape_ids: Vec<u32> = Vec::with_capacity(group.len());
            for m in &group {
                match m {
                    Ty::Shape(i) | Ty::Iface(i) => shape_ids.push(*i),
                    _ => return None,
                }
            }
            out.push(self.merge_same_tag_shapes(span, &shape_ids, 0)?);
        }
        Some(out)
    }

    fn merge_same_tag_shapes(&mut self, span: Span, shape_ids: &[u32], depth: u8) -> Option<Ty> {
        if depth > 2 || shape_ids.is_empty() {
            return None;
        }
        let first = self.a.shapes.get(shape_ids[0] as usize)?.clone();
        let shapes: Vec<Shape> = shape_ids
            .iter()
            .map(|&i| self.a.shapes.get(i as usize).cloned())
            .collect::<Option<Vec<_>>>()?;
        for s in &shapes[1..] {
            if s.fields.len() != first.fields.len()
                || s.iface != first.iface
                || s.index_value != first.index_value
                || s.brands != first.brands
            {
                return None;
            }
            if !s.fields.iter().zip(&first.fields).all(|(a, b)| a.name == b.name && a.optional == b.optional) {
                return None;
            }
        }
        // If one existing shape already subsumes every other shape in the group
        // (differing only where the others hold `never`), reuse it directly.
        for (wi, winner) in shapes.iter().enumerate() {
            let subsumes = shapes.iter().all(|other| {
                other.fields.iter().zip(&winner.fields).all(|(o, w)| o.ty == w.ty || o.ty == Ty::Never)
            });
            if subsumes {
                return Some(self.a.shape_ty(shape_ids[wi]));
            }
        }
        let mut merged_fields: Vec<Field> = Vec::with_capacity(first.fields.len());
        for k in 0..first.fields.len() {
            let mut tys: Vec<Ty> = Vec::with_capacity(shapes.len());
            for s in &shapes {
                let t = &s.fields[k].ty;
                if !tys.contains(t) {
                    tys.push(t.clone());
                }
            }
            let merged_ty = if tys.len() == 1 {
                tys.pop()?
            } else {
                let non_never: Vec<Ty> = tys.into_iter().filter(|t| *t != Ty::Never).collect();
                if non_never.is_empty() {
                    Ty::Never
                } else if non_never.len() == 1 {
                    non_never.into_iter().next()?
                } else if non_never.iter().all(|t| matches!(t.peel_opt(), Ty::Shape(_) | Ty::Iface(_))) {
                    let mut nullish = crate::ty::Nullish::default();
                    let mut sub_ids: Vec<u32> = Vec::with_capacity(non_never.len());
                    for t in &non_never {
                        if let Some(n) = t.nullish() {
                            nullish = nullish.union(n);
                        }
                        match t.peel_opt() {
                            Ty::Shape(i) | Ty::Iface(i) => sub_ids.push(*i),
                            _ => unreachable!(),
                        }
                    }
                    if let Some(sub) = self.merge_same_tag_shapes(span, &sub_ids, depth + 1) {
                        if nullish.null || nullish.undef {
                            sub.opt_with(nullish)
                        } else {
                            sub
                        }
                    } else {
                        let mut parts = UnionParts::default();
                        for t in non_never {
                            self.collect_member(t, &mut parts);
                        }
                        self.assemble_union(span, parts)
                    }
                } else if non_never.iter().all(|t| matches!(t, Ty::Fn(_))) {
                    let fns: Vec<&crate::ty::FnTy> = non_never
                        .iter()
                        .filter_map(|t| match t {
                            Ty::Fn(f) => Some(f.as_ref()),
                            _ => None,
                        })
                        .collect();
                    let f0 = fns[0];
                    if !fns.iter().all(|f| {
                        f.params.len() == f0.params.len()
                            && f.construct == f0.construct
                            && f.rest == f0.rest
                            && f.min_args == f0.min_args
                            && f.this_param == f0.this_param
                            && f.properties == f0.properties
                    }) {
                        return None;
                    }
                    let mut mparams = Vec::with_capacity(f0.params.len());
                    for pi in 0..f0.params.len() {
                        let mut pts: Vec<Ty> = Vec::new();
                        for f in &fns {
                            let pt = &f.params[pi];
                            if !pts.contains(pt) {
                                pts.push(pt.clone());
                            }
                        }
                        let non_nev: Vec<Ty> = pts.into_iter().filter(|t| *t != Ty::Never).collect();
                        let pty = if non_nev.is_empty() {
                            Ty::Never
                        } else if non_nev.len() == 1 {
                            non_nev.into_iter().next()?
                        } else {
                            return None;
                        };
                        mparams.push(pty);
                    }
                    let mut rets: Vec<Ty> = Vec::new();
                    for f in &fns {
                        if !rets.contains(&f.ret) {
                            rets.push(f.ret.clone());
                        }
                    }
                    let non_nev_rets: Vec<Ty> = rets.into_iter().filter(|t| *t != Ty::Never).collect();
                    let mret = if non_nev_rets.is_empty() {
                        Ty::Never
                    } else if non_nev_rets.len() == 1 {
                        non_nev_rets.into_iter().next()?
                    } else if depth < 2
                        && non_nev_rets.iter().all(|t| matches!(t.peel_opt(), Ty::Shape(_) | Ty::Iface(_)))
                    {
                        let mut nullish = crate::ty::Nullish::default();
                        let mut rids: Vec<u32> = Vec::with_capacity(non_nev_rets.len());
                        for t in &non_nev_rets {
                            if let Some(n) = t.nullish() {
                                nullish = nullish.union(n);
                            }
                            match t.peel_opt() {
                                Ty::Shape(i) | Ty::Iface(i) => rids.push(*i),
                                _ => unreachable!(),
                            }
                        }
                        if let Some(sub) = self.merge_same_tag_shapes(span, &rids, depth + 1) {
                            if nullish.null || nullish.undef {
                                sub.opt_with(nullish)
                            } else {
                                sub
                            }
                        } else {
                            let mut parts = UnionParts::default();
                            for t in non_nev_rets {
                                self.collect_member(t, &mut parts);
                            }
                            self.assemble_union(span, parts)
                        }
                    } else {
                        let mut parts = UnionParts::default();
                        for t in non_nev_rets {
                            self.collect_member(t, &mut parts);
                        }
                        self.assemble_union(span, parts)
                    };
                    let mut mf = f0.clone();
                    mf.params = mparams;
                    mf.ret = mret;
                    Ty::Fn(Arc::new(mf))
                } else {
                    let mut parts = UnionParts::default();
                    for t in non_never {
                        self.collect_member(t, &mut parts);
                    }
                    self.assemble_union(span, parts)
                }
            };
            if merged_ty == Ty::Error {
                return None;
            }
            if let Ty::Sum(si) = &merged_ty
                && crate::ty::sum_slots(&self.a.sums[*si as usize].members).is_none()
            {
                return None;
            }
            let mut mf = first.fields[k].clone();
            mf.ty = merged_ty;
            merged_fields.push(mf);
        }
        let idx = self.intern_layout(
            merged_fields,
            LayoutOptions {
                iface: first.iface,
                index_value: first.index_value,
                brands: first.brands,
                spelled: true,
                ..Default::default()
            },
        );
        if let Some(name) = first.name {
            self.a.shapes[idx as usize].name.get_or_insert(name);
        }
        Some(self.a.shape_ty(idx))
    }

    /// Resolve a `TSConditionalType`, handling `ReadonlyArray<infer A>`,
    /// `Iterable<infer A>`, and `NonEmptyReadonlyArray<any>` directly on
    /// `Ty::ArrayMin`, `Ty::OpenTuple`, and `Ty::Gen`, and guarding erased
    /// generic bounds against spurious collapse to `Ty::Never`.
    fn resolve_conditional_type(&mut self, c: &'a TSConditionalType<'a>, t: &'a TSType<'a>) -> Ty {
        if let Some(direct) = self.try_direct_iterable_conditional(c) {
            return direct;
        }
        if let Some(direct) = self.try_direct_keyof_never_conditional(c) {
            return direct;
        }
        let ty = self.checked_type_node(t);
        if ty == Ty::Never && self.erased_depth > 0 {
            return self.eval_erased_conditional_fallback(c, t);
        }
        ty
    }

    /// Resolve `keyof X extends never ? T : F` and `[keyof X] extends [never] ? T : F`
    /// directly when `X` resolves to `never` or a concrete non-pending,
    /// non-indexed shape/interface layout. Necessary because `raise_one` does not
    /// raise 0-field `Ty::Shape` to `{}` (falling through to a string record whose
    /// `keyof` is `string` instead of `never`).
    fn try_direct_keyof_never_conditional(&mut self, c: &'a TSConditionalType<'a>) -> Option<Ty> {
        fn unwrap_parens<'b>(mut t: &'b TSType<'b>) -> &'b TSType<'b> {
            while let TSType::TSParenthesizedType(p) = t {
                t = &p.type_annotation;
            }
            t
        }
        let (check, ext) = match (unwrap_parens(&c.check_type), unwrap_parens(&c.extends_type)) {
            (TSType::TSTupleType(ct), TSType::TSTupleType(et))
                if ct.element_types.len() == 1 && et.element_types.len() == 1 =>
            {
                (
                    unwrap_parens(ct.element_types[0].as_ts_type()?),
                    unwrap_parens(et.element_types[0].as_ts_type()?),
                )
            }
            pair => pair,
        };
        if !matches!(ext, TSType::TSNeverKeyword(_)) {
            return None;
        }
        let TSType::TSTypeOperatorType(op) = check else { return None };
        if op.operator != TSTypeOperatorOperator::Keyof {
            return None;
        }
        let mark = self.error_mark();
        let quiet = std::mem::replace(&mut self.quiet, true);
        let target_ty = self.resolve(&op.type_annotation);
        let errored = self.error_mark() != mark;
        if errored {
            self.rollback_errors(mark);
        }
        self.quiet = quiet;
        if errored {
            return None;
        }
        let is_empty = match &target_ty {
            Ty::Never => true,
            Ty::Shape(i) | Ty::Iface(i) => {
                let i = *i;
                let pending = self.interface_pending(i)
                    || self.active_generic_shapes.iter().any(|(_, _, idx)| *idx == i)
                    || self.deferred_joins.iter().any(|j| j.at == i);
                if pending {
                    return None;
                }
                let shape = self.a.shapes.get(i as usize)?;
                if shape.index_value.is_some() {
                    return None;
                }
                self.a.member_fields(&crate::mir::FieldOwner::Shape(i)).is_empty()
            }
            _ => return None,
        };
        Some(if is_empty {
            self.resolve(&c.true_type)
        } else {
            self.resolve(&c.false_type)
        })
    }

    fn try_direct_iterable_conditional(&mut self, c: &'a TSConditionalType<'a>) -> Option<Ty> {
        let mut ext = &c.extends_type;
        loop {
            match ext {
                TSType::TSParenthesizedType(p) => ext = &p.type_annotation,
                TSType::TSTypeOperatorType(o) if o.operator == TSTypeOperatorOperator::Readonly => {
                    ext = &o.type_annotation;
                }
                _ => break,
            }
        }
        let TSType::TSTypeReference(r) = ext else { return None };
        let rname = match &r.type_name {
            TSTypeName::IdentifierReference(id) => id.name.as_str(),
            TSTypeName::QualifiedName(q) => q.right.name.as_str(),
            TSTypeName::ThisExpression(_) => return None,
        };
        let args = r.type_arguments.as_ref()?;
        if args.params.len() != 1 {
            return None;
        }
        enum Pattern<'b> {
            ReadonlyArrayInfer(&'b str),
            IterableInfer(&'b str),
            NonEmptyArray,
        }
        let pattern = match (rname, &args.params[0]) {
            ("ReadonlyArray" | "Array", TSType::TSInferType(inf)) if inf.type_parameter.constraint.is_none() => {
                Pattern::ReadonlyArrayInfer(inf.type_parameter.name.name.as_str())
            }
            ("Iterable", TSType::TSInferType(inf)) if inf.type_parameter.constraint.is_none() => {
                Pattern::IterableInfer(inf.type_parameter.name.name.as_str())
            }
            ("NonEmptyReadonlyArray" | "NonEmptyArray", TSType::TSAnyKeyword(_) | TSType::TSUnknownKeyword(_)) => {
                Pattern::NonEmptyArray
            }
            _ => return None,
        };
        let mark = self.error_mark();
        let quiet = std::mem::replace(&mut self.quiet, true);
        let check_ty = self.resolve(&c.check_type);
        let errored = self.error_mark() != mark;
        if errored {
            self.rollback_errors(mark);
        }
        self.quiet = quiet;
        if errored || check_ty.is_opt() || matches!(check_ty, Ty::Never | Ty::Error | Ty::Unknown | Ty::Any | Ty::Sum(_) | Ty::Union(_)) {
            return None;
        }
        let join_elems = |me: &mut Self, elems: &[Ty], extra: Option<&Ty>| -> Ty {
            let mut parts = UnionParts::default();
            for e in elems {
                me.collect_member(e.clone(), &mut parts);
            }
            if let Some(r) = extra {
                me.collect_member(r.clone(), &mut parts);
            }
            me.assemble_union(c.span, parts)
        };
        match pattern {
            Pattern::ReadonlyArrayInfer(infer_name) => {
                let matched = match &check_ty {
                    Ty::Array(e) => Some((**e).clone()),
                    Ty::ArrayMin(inner, _) => match inner.inner() {
                        Ty::Array(e) => Some((**e).clone()),
                        _ => None,
                    },
                    Ty::OpenTuple(ot) => {
                        let head: Vec<Ty> = ot.head.iter().cloned().collect();
                        let rest = ot.rest.clone();
                        Some(join_elems(self, &head, Some(&rest)))
                    }
                    Ty::Tuple(ts) => {
                        let items: Vec<Ty> = ts.iter().cloned().collect();
                        Some(join_elems(self, &items, None))
                    }
                    Ty::TemplateStrings => Some(Ty::Str),
                    Ty::Gen(..) | Ty::Iter(..) | Ty::Set(..) | Ty::Map(..) | Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) | Ty::TypedArray(_) => {
                        return Some(self.resolve(&c.false_type));
                    }
                    _ => return None,
                }?;
                let mut scope = HashMap::default();
                scope.insert(infer_name.to_string(), matched);
                self.type_params.push(scope);
                let out = self.resolve(&c.true_type);
                self.type_params.pop();
                Some(out)
            }
            Pattern::IterableInfer(infer_name) => {
                let matched = match &check_ty {
                    Ty::Array(e) => Some((**e).clone()),
                    Ty::ArrayMin(inner, _) => match inner.inner() {
                        Ty::Array(e) => Some((**e).clone()),
                        _ => None,
                    },
                    Ty::OpenTuple(ot) => {
                        let head: Vec<Ty> = ot.head.iter().cloned().collect();
                        let rest = ot.rest.clone();
                        Some(join_elems(self, &head, Some(&rest)))
                    }
                    Ty::Tuple(ts) => {
                        let items: Vec<Ty> = ts.iter().cloned().collect();
                        Some(join_elems(self, &items, None))
                    }
                    Ty::Gen(e, ..) | Ty::Iter(e) | Ty::Set(e) => Some((**e).clone()),
                    Ty::Map(k, v) => Some(Ty::Tuple(crate::ty::TupleTy::required(vec![(**k).clone(), (**v).clone()]))),
                    Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) | Ty::TemplateStrings => Some(Ty::Str),
                    Ty::TypedArray(p) => Some(if matches!(p, crate::ty::Prim::I64 | crate::ty::Prim::U64) {
                        Ty::BigInt
                    } else {
                        Ty::Num
                    }),
                    _ => return None,
                }?;
                let mut scope = HashMap::default();
                scope.insert(infer_name.to_string(), matched);
                self.type_params.push(scope);
                let out = self.resolve(&c.true_type);
                self.type_params.pop();
                Some(out)
            }
            Pattern::NonEmptyArray => {
                let is_non_empty = match &check_ty {
                    Ty::ArrayMin(_, min) => *min >= 1,
                    Ty::OpenTuple(ot) => ot.min_len >= 1 || ot.head.required_count() >= 1,
                    Ty::Tuple(ts) => ts.required_count() >= 1,
                    Ty::Array(_) | Ty::Gen(..) | Ty::Iter(..) | Ty::Set(_) | Ty::Map(..) => false,
                    _ => return None,
                };
                Some(if is_non_empty {
                    self.resolve(&c.true_type)
                } else {
                    self.resolve(&c.false_type)
                })
            }
        }
    }

    fn eval_erased_conditional_fallback(&mut self, c: &'a TSConditionalType<'a>, t: &'a TSType<'a>) -> Ty {
        // Case 1: non-distributive `[P] extends ...` where `P` is bound to a
        // union constraint (e.g. `Iterable<EffectAny> | Record<PropertyKey, EffectAny>`
        // or `Option<unknown> | LazyArg<unknown>`). Distribute `P` over its
        // union arms so reachable branches are preserved instead of `never`.
        if let TSType::TSTupleType(tup) = &c.check_type
            && tup.element_types.len() == 1
            && let Some(TSType::TSTypeReference(r)) = tup.element_types[0].as_ts_type()
            && r.type_arguments.is_none()
            && let TSTypeName::IdentifierReference(id) = &r.type_name
            && let Some(bound_ty) = self
                .type_params
                .iter()
                .rev()
                .find_map(|sc| sc.get(id.name.as_str()).cloned())
        {
            let mut arms: Vec<Ty> = Vec::new();
            match &bound_ty {
                Ty::Sum(s) => arms.extend(self.a.sums[*s as usize].members.iter().cloned()),
                Ty::Union(u) => {
                    for (_, o) in &self.a.unions[*u as usize].members {
                        arms.push(self.a.member_ty(o));
                    }
                }
                Ty::Opt(inner, n) => {
                    arms.push((**inner).clone());
                    if n.null {
                        arms.push(Ty::Null);
                    }
                    if n.undef {
                        arms.push(Ty::Undef);
                    }
                }
                _ => {}
            }
            if arms.len() >= 2 {
                let mut parts = UnionParts::default();
                let mut any_hit = false;
                for arm in arms {
                    let mut scope = HashMap::default();
                    scope.insert(id.name.as_str().to_string(), arm);
                    self.type_params.push(scope);
                    let mark = self.error_mark();
                    let quiet = std::mem::replace(&mut self.quiet, true);
                    let res = self.checked_type_node(t);
                    let failed = self.error_mark() != mark;
                    if failed {
                        self.rollback_errors(mark);
                    }
                    self.quiet = quiet;
                    self.type_params.pop();
                    if !failed && !matches!(res, Ty::Never | Ty::Error) {
                        any_hit = true;
                        self.collect_member(res, &mut parts);
                    }
                }
                if any_hit {
                    return self.assemble_union(c.span, parts);
                }
            }
        }
        // Case 2: check type is an erased wide type (`unknown` / `any`, or `[unknown]`)
        // or an open structural constraint (`Ty::Shape` / `Ty::Iface`) that failed a
        // narrower `extends` check solely because the parameter was erased to its bound
        // (e.g. `Tags<E>`, `ExtractTag<E, K>`, `Cause.Done.Extract<E>`, `ReasonTags<E>`,
        // `OmitReason<E, T>`).
        let mark = self.error_mark();
        let quiet = std::mem::replace(&mut self.quiet, true);
        let check_ty = self.resolve(&c.check_type);
        let check_failed = self.error_mark() != mark;
        if check_failed {
            self.rollback_errors(mark);
        }
        self.quiet = quiet;
        let is_wide = !check_failed
            && (matches!(check_ty.inner(), Ty::Unknown | Ty::Any)
                || matches!(check_ty.inner(), Ty::Tuple(ts) if ts.len() == 1 && matches!(ts[0].inner(), Ty::Unknown | Ty::Any)));
        if matches!(c.true_type, TSType::TSNeverKeyword(_)) {
            if !matches!(c.false_type, TSType::TSNeverKeyword(_)) {
                let take_false = if is_wide {
                    true
                } else {
                    let emark = self.error_mark();
                    let equiet = std::mem::replace(&mut self.quiet, true);
                    let ext_ty = self.resolve(&c.extends_type);
                    let efailed = self.error_mark() != emark;
                    if efailed {
                        self.rollback_errors(emark);
                    }
                    self.quiet = equiet;
                    !efailed && matches!(ext_ty.inner(), Ty::Unknown | Ty::Any)
                };
                if take_false {
                    let fmark = self.error_mark();
                    let fquiet = std::mem::replace(&mut self.quiet, true);
                    let false_ty = self.resolve(&c.false_type);
                    let ffailed = self.error_mark() != fmark;
                    if ffailed {
                        self.rollback_errors(fmark);
                    }
                    self.quiet = fquiet;
                    return if !ffailed && !matches!(false_ty, Ty::Never | Ty::Error) {
                        false_ty
                    } else {
                        Ty::Unknown
                    };
                }
            }
            return Ty::Never;
        }
        let check_shape = if !check_failed {
            match check_ty.inner() {
                Ty::Shape(s) | Ty::Iface(s) => Some(*s),
                _ => None,
            }
        } else {
            None
        };
        if !is_wide && check_shape.is_none() {
            return Ty::Never;
        }
        let mut infers: Vec<(&'a str, Option<&'a TSType<'a>>)> = Vec::new();
        collect_infer_params(&c.extends_type, &mut infers);
        let mut scope: HashMap<String, Ty> = HashMap::default();
        for (name, cst) in infers {
            let ty = match cst {
                Some(ct) => {
                    let m = self.error_mark();
                    let q = std::mem::replace(&mut self.quiet, true);
                    let r = self.resolve(ct);
                    let err = self.error_mark() != m;
                    if err {
                        self.rollback_errors(m);
                    }
                    self.quiet = q;
                    if err || matches!(r, Ty::Error | Ty::Never) { Ty::Unknown } else { r }
                }
                None => Ty::Unknown,
            };
            scope.entry(name.to_string()).or_insert(ty);
        }
        let check_param_name = if let TSType::TSTypeReference(r) = &c.check_type
            && r.type_arguments.is_none()
            && let TSTypeName::IdentifierReference(id) = &r.type_name
            && self.type_params.iter().rev().any(|s| s.contains_key(id.name.as_str()))
        {
            Some(id.name.as_str())
        } else {
            None
        };
        if check_shape.is_some()
            || (matches!(check_ty.inner(), Ty::Unknown | Ty::Any) && check_param_name.is_some())
        {
            let ext_pushed = !scope.is_empty();
            if ext_pushed {
                self.type_params.push(scope.clone());
            }
            let emark = self.error_mark();
            let equiet = std::mem::replace(&mut self.quiet, true);
            let ext_ty = self.resolve(&c.extends_type);
            let efailed = self.error_mark() != emark;
            if efailed {
                self.rollback_errors(emark);
            }
            self.quiet = equiet;
            if ext_pushed {
                self.type_params.pop();
            }
            if let Some(s) = check_shape {
                let ext_shape = if !efailed {
                    match ext_ty.inner() {
                        Ty::Shape(e) | Ty::Iface(e) => Some(*e),
                        _ => None,
                    }
                } else {
                    None
                };
                let Some(e) = ext_shape else {
                    return Ty::Never;
                };
                let contradicts = {
                    let cs = &self.a.shapes[s as usize];
                    let es = &self.a.shapes[e as usize];
                    cs.fields.iter().any(|cf| {
                        es.fields.iter().any(|ef| {
                            cf.name == ef.name
                                && matches!(
                                    cf.ty.inner().intersect_primitive(ef.ty.inner()),
                                    Some(Ty::Never)
                                )
                        })
                    })
                };
                if contradicts {
                    return Ty::Never;
                }
                if let Some(param) = check_param_name {
                    let imark = self.error_mark();
                    let iquiet = std::mem::replace(&mut self.quiet, true);
                    let merged = self.intersect(
                        vec![check_ty.inner().clone(), ext_ty.inner().clone()],
                        &[c.check_type.span(), c.extends_type.span()],
                        c.span,
                    );
                    let ifailed = self.error_mark() != imark;
                    if ifailed {
                        self.rollback_errors(imark);
                    }
                    self.quiet = iquiet;
                    let bound = if !ifailed && !matches!(merged, Ty::Error | Ty::Never) {
                        merged
                    } else {
                        ext_ty
                    };
                    scope.entry(param.to_string()).or_insert(bound);
                }
            } else if let Some(param) = check_param_name
                && !efailed
                && !matches!(ext_ty, Ty::Error | Ty::Never | Ty::Unknown)
            {
                scope.entry(param.to_string()).or_insert(ext_ty);
            }
        }
        let pushed = !scope.is_empty();
        if pushed {
            self.type_params.push(scope);
        }
        let tmark = self.error_mark();
        let tquiet = std::mem::replace(&mut self.quiet, true);
        let true_ty = self.resolve(&c.true_type);
        let tfailed = self.error_mark() != tmark;
        if tfailed {
            self.rollback_errors(tmark);
        }
        self.quiet = tquiet;
        if pushed {
            self.type_params.pop();
        }
        if !tfailed && !matches!(true_ty, Ty::Never | Ty::Error) {
            true_ty
        } else {
            Ty::Unknown
        }
    }

    /// Remove nullish alternatives using the same union normalization as `|`.
    /// `unknown` must expand to the non-nullish value domain, including boxes
    /// for classes and other described values, rather than remain the top type.
    fn non_nullable(&mut self, span: Span, ty: Ty) -> Ty {
        // TypeScript keeps `void & {}` distinct from `never`, even though
        // undefined is excluded. Do not replace that opaque intersection
        // with an empty union and give conditional types the wrong answer.
        if ty == Ty::Void {
            self.err(span, "a non-nullish void intersection is not represented yet");
            return Ty::Error;
        }
        let mut parts = UnionParts::default();
        self.collect_member(ty, &mut parts);
        if parts.members.contains(&Ty::Unknown) {
            parts = UnionParts::default();
            for member in crate::ty::non_nullish_members() {
                self.collect_member(member, &mut parts);
            }
        }
        parts.n = Nullish::default();
        self.assemble_union(span, parts)
    }

    /// Object utility types and the shared non-nullish value operation.
    /// Field modifiers preserve the existing layout; NonNullable normalizes
    /// the value domain before any field projection is considered.
    fn map_fields(&mut self, span: Span, name: &str, t: Ty) -> Ty {
        self.map_fields_inner(span, name, t, true)
    }

    fn map_fields_inner(&mut self, span: Span, name: &str, t: Ty, allow_defer: bool) -> Ty {
        if name == "NonNullable" {
            return self.non_nullable(span, t);
        }
        if name == "Readonly" {
            return t;
        }
        if name == "Partial"
            && let Some(member_tys) = match t.inner() {
                Ty::Union(u) => {
                    let members = &self.a.unions[*u as usize].members;
                    if members.is_empty() {
                        if allow_defer {
                            let at = self.a.shapes.len() as u32;
                            self.a.shapes.push(Shape::default());
                            self.deferred_joins.push(crate::infer::DeferredJoin {
                                at,
                                parts: vec![t.clone()],
                                written: Vec::new(),
                                span,
                                file: self.file,
                                mapped: Some(name.to_string()),
                            });
                            return Ty::Shape(at);
                        }
                        None
                    } else {
                        Some(members.iter().map(|(_, o)| self.a.member_ty(o)).collect::<Vec<_>>())
                    }
                }
                Ty::Sum(_) => self.a.tagged_members(t.inner()).filter(|ms| {
                    !ms.is_empty()
                        && ms
                            .iter()
                            .all(|m| matches!(m.inner(), Ty::Shape(_) | Ty::Iface(_) | Ty::Class(_)))
                }),
                _ => None,
            }
        {
            let any_pending = member_tys.iter().any(|m| match m.inner() {
                Ty::Shape(i) | Ty::Iface(i) => self.interface_pending(*i),
                Ty::Class(c) => self.class_pending(c),
                _ => false,
            });
            if allow_defer && any_pending {
                let at = self.a.shapes.len() as u32;
                self.a.shapes.push(Shape::default());
                self.deferred_joins.push(crate::infer::DeferredJoin {
                    at,
                    parts: vec![t.clone()],
                    written: Vec::new(),
                    span,
                    file: self.file,
                    mapped: Some(name.to_string()),
                });
                return Ty::Shape(at);
            }
            let mut order: Vec<String> = Vec::new();
            let mut by_name: HashMap<String, Vec<Field>> = HashMap::default();
            for member_ty in &member_tys {
                let Some(members) = self.projection_members(member_ty) else {
                    continue;
                };
                let materialized: Vec<Field> = members
                    .into_iter()
                    .map(|(mname, member)| member.materialize(mname))
                    .collect();
                for f in materialized {
                    if !by_name.contains_key(&f.name) {
                        order.push(f.name.clone());
                    }
                    by_name.entry(f.name.clone()).or_default().push(f);
                }
            }
            let mut fields: Vec<Field> = Vec::with_capacity(order.len());
            for fname in order {
                let group = by_name.remove(&fname).unwrap();
                let tys: Vec<Ty> = group.iter().map(|f| f.ty.clone()).collect();
                let joined = self.join_types(tys).unwrap_or(Ty::Unknown);
                let repr = if group.iter().all(|g| g.repr == group[0].repr && g.ty == joined) {
                    group[0].repr
                } else {
                    Repr::F64
                };
                fields.push(Field {
                    name: fname,
                    ty: joined.opt(),
                    repr,
                    optional: true,
                });
            }
            return Ty::Shape(self.intern_spelled(fields));
        }
        if let Ty::Class(class) = t.inner() {
            if allow_defer && self.class_pending(class) {
                let at = self.a.shapes.len() as u32;
                self.a.shapes.push(Shape::default());
                self.deferred_joins.push(crate::infer::DeferredJoin {
                    at,
                    parts: vec![t.clone()],
                    written: Vec::new(),
                    span,
                    file: self.file,
                    mapped: Some(name.to_string()),
                });
                return Ty::Shape(at);
            }
            let Some(members) = self.projection_members(&t) else {
                return t;
            };
            let fields: Vec<Field> = members
                .into_iter()
                .map(|(mname, member)| {
                    let mut f = member.materialize(mname);
                    if name == "Partial" {
                        f.ty = f.ty.opt();
                        f.optional = true;
                    } else if f.optional {
                        f.ty = f.ty.without_undef();
                        f.optional = false;
                    }
                    f
                })
                .collect();
            return Ty::Shape(self.intern_spelled(fields));
        }
        let (Ty::Shape(i) | Ty::Iface(i)) = t.inner() else {
            // A non-object has no fields to map, and `Partial<string>` is
            // `string` in TypeScript too.
            return t;
        };
        // An interface declared further down has no members yet, and mapping
        // none of them answered `{}` for good: the layout is reserved here
        // and filled where an intersection of such an interface is, once
        // the interface is whole.
        if allow_defer && self.interface_pending(*i) {
            let at = self.a.shapes.len() as u32;
            self.a.shapes.push(Shape::default());
            self.deferred_joins.push(crate::infer::DeferredJoin {
                at,
                parts: vec![t.clone()],
                written: Vec::new(),
                span,
                file: self.file,
                mapped: Some(name.to_string()),
            });
            return Ty::Shape(at);
        }
        let sh = self.a.shapes[*i as usize].clone();
        let fields: Vec<Field> = self
            .ordered_fields(&sh)
            .into_iter()
            .map(|mut f| {
                if name == "Partial" {
                    f.ty = f.ty.opt();
                    f.optional = true;
                } else if f.optional {
                    f.ty = f.ty.without_undef();
                    f.optional = false;
                }
                f
            })
            .collect();
        let _ = span;
        Ty::Shape(self.intern_spelled(fields))
    }

    /// `Uppercase<T>` and the other three, which rewrite a literal type's text
    /// and leave anything wider alone.
    ///
    /// The mapping is ASCII-only on purpose. `tsc` runs the host's
    /// `toUpperCase`, so a locale-sensitive one would make the type of a
    /// program depend on where it was compiled, and the Turkish dotless i is
    /// enough to make that observable.
    fn map_str_case(&mut self, span: Span, name: &str, t: Ty) -> Ty {
        fn one(name: &str, s: &str) -> String {
            let head = |up: bool| match s.chars().next() {
                Some(c) => {
                    let c = if up { c.to_ascii_uppercase() } else { c.to_ascii_lowercase() };
                    let mut out = String::from(c);
                    out.push_str(&s[c.len_utf8()..]);
                    out
                }
                None => String::new(),
            };
            match name {
                "Uppercase" => s.to_ascii_uppercase(),
                "Lowercase" => s.to_ascii_lowercase(),
                "Capitalize" => head(true),
                _ => head(false),
            }
        }
        match t.inner().clone() {
            Ty::StrLit(s) => Ty::StrLit(one(name, &s)),
            // Applied to every member, as TypeScript does. Two members can map
            // onto one, so the result is deduplicated and a set of one is a
            // literal, which is what `StrSet` means everywhere else here.
            Ty::StrSet(ss) => {
                let mut out: Vec<String> = ss.iter().map(|s| one(name, s)).collect();
                out.sort();
                out.dedup();
                match out.len() {
                    1 => Ty::StrLit(out.remove(0)),
                    _ => Ty::StrSet(out),
                }
            }
            Ty::Str => Ty::Str,
            other => {
                let shown = self.a.show(&other).to_string();
                self.err(span, format!("`{name}` needs a string; `{shown}` is not one"));
                Ty::Str
            }
        }
    }

    /// Borrow a class property's metadata without constructing a projected layout.
    /// Visibility belongs to the operation: `keyof` excludes private members,
    /// while TypeScript permits a literal indexed type to name one.
    fn class_projection_member(&self, t: &Ty, name: &str) -> Option<ProjectionMember<'_>> {
        let Ty::Class(class) = t.inner() else { return None };
        self.class_member_up(class, name, 0)
    }

    /// One class's member by name, and its bases' where the class has not
    /// been merged with them yet: a local class reads `Boom["reason"]` in a
    /// method signature before its body is defined and its base flattened.
    /// The extras a base signature declared for it are searched too.
    fn class_member_up(&self, class: &str, name: &str, depth: u32) -> Option<ProjectionMember<'_>> {
        let info = self.a.classes.get(class)?;
        if let Some((_, field)) = info.field(name) {
            return Some(ProjectionMember::Field(field));
        }
        if let Some(sig) = info.methods.get(name) {
            return Some(ProjectionMember::Method(sig));
        }
        if let Some(sig) = info.getters.get(name) {
            return Some(ProjectionMember::Getter(sig));
        }
        if let Some(sig) = info.setters.get(name) {
            return Some(ProjectionMember::Setter(sig));
        }
        if let Some(field) = self.base_extras.get(class).and_then(|fs| fs.iter().find(|f| f.name == name)) {
            return Some(ProjectionMember::Field(field));
        }
        if depth < 32 && !self.flattened.contains(class)
            && let Some(base) = &info.base
        {
            return self.class_member_up(base, name, depth + 1);
        }
        None
    }

    /// Named properties selected by utility types and enumerated by `keyof`.
    /// Call and construct signatures are not properties of their own value.
    fn projection_members(&self, t: &Ty) -> Option<Vec<(&str, ProjectionMember<'_>)>> {
        Some(if let Some(i) = t.named_shape() {
            self.ordered_field_refs(&self.a.shapes[i as usize]).into_iter()
                .map(|f| (f.name.as_str(), ProjectionMember::Field(f))).collect()
        } else if let Ty::Class(class) = t.inner() {
            let info = self.a.classes.get(class)?;
            let mut names: Vec<&str> = info.fields.iter().map(|f| f.name.as_str())
                .chain(info.methods.keys().map(String::as_str))
                .chain(info.getters.keys().map(String::as_str))
                .chain(info.setters.keys().map(String::as_str)).collect();
            names.sort_unstable();
            names.dedup();
            names.into_iter()
                .filter(|name| self.a.public_class_member(class, name))
                .filter_map(|name| self.class_projection_member(t, name).map(|member| (name, member)))
                .collect()
        } else if matches!(t.inner(), Ty::Fn(_)) {
            Vec::new()
        } else {
            return None;
        })
    }

    /// `Pick<T, K>` and `Omit<T, K>`, where `K` is a literal or a set of them.
    fn pick_fields(&mut self, span: Span, name: &str, t: Ty, k: Ty) -> Ty {
        // `string` is every key, which is what `keyof` a record is:
        // `Omit<T, keyof T & keyof U>` over two records is `Omit<T, string>`,
        // nothing of `T`, and `Pick` of it is `T`.
        if matches!(k.inner(), Ty::Str) {
            return if name == "Pick" { t } else { Ty::Shape(self.intern_shape(Vec::new())) };
        }
        if self.erased_depth > 0
            && match k.inner() {
                Ty::Num | Ty::Symbol => true,
                Ty::Sum(s) => {
                    let ms = &self.a.sums[*s as usize].members;
                    !ms.is_empty() && ms.iter().all(|m| matches!(m, Ty::Str | Ty::Num | Ty::Symbol))
                }
                _ => false,
            }
        {
            return t;
        }
        let Some(keys) = k.string_literals() else {
            self.err(span, format!("`{name}` needs literal keys; `{}` is not a set of them", self.a.show(&k)));
            return t;
        };
        let want = name == "Pick";
        if want && keys.is_empty() {
            return Ty::Shape(self.intern_shape(Vec::new()));
        }
        let Some(fields) = self.projection_members(&t) else { return t };
        let missing: Vec<_> = if want {
            keys.iter().filter(|key| !fields.iter().any(|(name, _)| name == key)).collect()
        } else { Vec::new() };
        let mut projected_pending: Vec<String> = Vec::new();
        let fields = fields.into_iter()
            .filter(|(name, _)| keys.iter().any(|k| k == name) == want)
            .map(|(name, member)| {
                if let ProjectionMember::Method(sig) = member
                    && sig.params.contains(&Ty::Error)
                {
                    projected_pending.push(sig.ll_name.clone());
                }
                member.materialize(name)
            })
            .collect();
        for key in projected_pending {
            if let Some(p) = self.pending.iter_mut().find(|p| p.key == key) {
                for s in &mut p.slots {
                    s.unresolved = true;
                }
            }
        }
        for key in missing {
            self.err(span, format!("`{}` has no property `{key}`", self.a.show(&t)));
        }
        Ty::Shape(self.intern_spelled(fields))
    }

    /// `Exclude<A, B>` and `Extract<A, B>` over a set of literals or the
    /// members of a sum, which are the things here that are a set.
    fn set_difference(&mut self, span: Span, name: &str, a: Ty, b: Ty) -> Ty {
        let keep = name == "Extract";
        if let Ty::Opt(inner, n) = a {
            let keep_null = n.null && (self.extends(&Ty::Null, &b) == keep);
            let keep_undef = n.undef && (self.extends(&Ty::Undef, &b) == keep);
            let inner_ty = Arc::unwrap_or_clone(inner);
            let inner_left = if matches!(inner_ty, Ty::Null | Ty::Undef) {
                Ty::Never
            } else {
                self.set_difference(span, name, inner_ty, b)
            };
            let rest_n = Nullish { null: keep_null, undef: keep_undef };
            return match (inner_left, rest_n.null, rest_n.undef) {
                (Ty::Never, false, false) => Ty::Never,
                (Ty::Never, true, false) => Ty::Null,
                (Ty::Never, false, true) => Ty::Undef,
                (Ty::Never, true, true) => Ty::Null.opt_with(rest_n),
                (t, false, false) => t,
                (t, _, _) => t.opt_with(rest_n),
            };
        }
        if let (Some(xs), Some(ys)) = (a.string_literals(), b.string_literals()) {
            let mut left: Vec<String> =
                xs.iter().filter(|x| ys.contains(x) == keep).cloned().collect();
            left.sort();
            left.dedup();
            return match left.len() {
                0 => Ty::Never,
                1 => Ty::StrLit(left.remove(0)),
                _ => Ty::StrSet(left),
            };
        }
        // The numeric sets are the same question, and there is no `NumLit` to
        // fall back to: a set of one already is the literal type.
        let nums = |t: &Ty| -> Option<Vec<i64>> {
            match t {
                Ty::NumSet(vs) => Some(vs.clone()),
                _ => None,
            }
        };
        if let (Some(xs), Some(ys)) = (nums(&a), nums(&b)) {
            let mut left: Vec<i64> =
                xs.into_iter().filter(|x| ys.contains(x) == keep).collect();
            left.sort_unstable();
            left.dedup();
            return if left.is_empty() { Ty::Never } else { Ty::NumSet(left) };
        }
        if let Ty::Sum(u) = a.inner() {
            let members = self.a.sums[*u as usize].members.clone();
            let left: Vec<Ty> = members
                .into_iter()
                .filter(|m| self.extends(m, &b) == keep)
                .collect();
            return match left.len() {
                0 => Ty::Never,
                1 => left.into_iter().next().expect("one member"),
                _ => Ty::Sum(self.intern_sum(left)),
            };
        }
        // A discriminated union is a union too: `Extract<A | B, { kind: "a" }>`
        // keeps the members that fit, which is how a program names one arm of
        // one without writing the arm again.
        if let Ty::Union(u) = a.inner() {
            let info = self.a.unions[*u as usize].clone();
            // Filtered by what the discriminant *is* and not by where it sits.
            // `compatible` between two layouts asks whether one begins with
            // the other, and `{ kind: "a" }` and `{ kind: "b" }` are one slot
            // holding a string either way, so it kept both members.
            let want: Vec<String> = match b.inner() {
                Ty::Shape(i) => self
                    .a
                    .shapes
                    .get(*i as usize)
                    .and_then(|sh| sh.field(&info.tag))
                    .map(|(_, f)| match &f.ty {
                        Ty::StrLit(v) => vec![v.clone()],
                        Ty::StrSet(vs) => vs.clone(),
                        _ => Vec::new(),
                    })
                    .unwrap_or_default(),
                Ty::StrLit(v) => vec![v.clone()],
                Ty::StrSet(vs) => vs.clone(),
                _ => Vec::new(),
            };
            // A filter that names no discriminant is one by what a member
            // has: `Extract<Shape, { h: number }>` is the members with an `h`
            // that is a number, which is `tsc`'s own reading, a member being
            // kept where it is assignable to the filter.
            let fits = |me: &Self, owner: &FieldOwner| -> Option<bool> {
                match b.inner() {
                    Ty::Shape(i) => {
                        let asked = me.a.shapes.get(*i as usize)?.fields.clone();
                        let has = me.a.member_fields(owner);
                        Some(asked.iter().all(|w| {
                            has.iter().any(|f| f.name == w.name && me.compatible(&f.ty, &w.ty)) || w.may_be_absent()
                        }))
                    }
                    _ => {
                        let member = me.a.member_ty(owner);
                        Some(me.extends_type(&member, &b))
                    }
                }
            };
            if want.is_empty() {
                let kept: Option<Vec<(String, FieldOwner)>> = info.members.iter()
                    .map(|(l, o)| fits(self, o).map(|f| (f == keep).then(|| (l.clone(), o.clone()))))
                    .collect::<Option<Vec<_>>>()
                    .map(|v| v.into_iter().flatten().collect());
                let Some(left) = kept else {
                    self.err(
                        span,
                        format!(
                            "`{name}` over a discriminated union filters on its `{}` or on what a member has, and \
                             `{}` is neither",
                            info.tag,
                            self.a.show(&b)
                        ),
                    );
                    return a;
                };
                return match left.len() {
                    0 => Ty::Never,
                    1 => self.a.member_ty(&left[0].1),
                    n if n == info.members.len() => a,
                    _ => self.union_of(&info.tag, left).unwrap_or_else(|| a.clone()),
                };
            }
            let left: Vec<(String, FieldOwner)> = info
                .members
                .iter()
                .filter(|(l, _)| want.contains(l) == keep)
                .cloned()
                .collect();
            return match left.len() {
                0 => Ty::Never,
                1 => self.a.member_ty(&left[0].1),
                n if n == info.members.len() => a,
                _ => self.union_of(&info.tag, left).unwrap_or_else(|| a.clone()),
            };
        }
        // A type that is not a set at all is one member, which is what the
        // conditional these two stand for degenerates to: `Exclude<T, U>` is
        // `T extends U ? never : T`, so a `T` with nothing to distribute over
        // is itself or nothing. That is `tsc`'s own answer and it is what an
        // erased type parameter reaches: `Exclude<unknown, X>` is `unknown`,
        // and Effect writes 296 of those.
        let inside = self.extends(&a, &b);
        if inside == keep { a } else { Ty::Never }
    }

    /// A layout's fields in the order a program enumerates them, which is not
    /// the order they are laid out in.
    ///
    /// Interning sorts fields so two literals written in different orders
    /// share offsets, and it takes the enumeration order from the list it is
    /// handed. So a derived layout has to be handed its fields the way the
    /// original spelled them, or `Object.keys` over the two disagrees.
    fn ordered_fields(&self, sh: &Shape) -> Vec<Field> {
        self.ordered_field_refs(sh).into_iter().cloned().collect()
    }

    fn ordered_field_refs<'s>(&self, sh: &'s Shape) -> Vec<&'s Field> {
        let mut out: Vec<&Field> = Vec::new();
        for k in &sh.keys {
            if let Some((_, f)) = sh.field(k) {
                out.push(f);
            }
        }
        for f in &sh.fields {
            if !out.iter().any(|o| o.name == f.name) {
                out.push(f);
            }
        }
        out
    }

    /// `net.Socket` and the rest: a module the program imported, then a type
    /// that module names.
    ///
    /// The left half has to be a namespace import of a builtin, which is what
    /// makes this decidable: a local variable called `net` shadows nothing
    /// here because a type position never reads one. The surface table is the
    /// only place the pair is looked up, so a module that grows a type gets
    /// this for free and one that does not is an error naming the pair.
    fn nodejs_type(&mut self, span: Span, targs: Option<&'a TSTypeParameterInstantiation<'a>>, name: &str) -> Ty {
        match name {
            // What a system error carries is laid out on `Error` itself.
            "ErrnoException" if self.a.builtin_error => Ty::Class("Error".into()),
            "Timeout" | "Timer" => Ty::Timeout,
            "WriteStream" => Ty::Stdio,
            "Immediate" => Ty::Immediate,
            "ProcessEnv" => crate::api::property("process", "env").unwrap_or(Ty::Error),
            "Signals" | "Platform" | "Architecture" => Ty::Str,
            "Dict" | "ReadOnlyDict" => match targs.and_then(|t| t.params.first()) {
                Some(value) => {
                    let value = self.resolve(value);
                    Ty::Dict(Arc::new(value.opt()))
                }
                None => {
                    self.err(span, format!("`NodeJS.{name}` takes the type of its values"));
                    Ty::Error
                }
            },
            _ => {
                self.err(span, format!("`NodeJS.{name}` is not a type this compiler has"));
                Ty::Error
            }
        }
    }

    fn qualified_builtin(&mut self, ns: &IdentifierReference<'a>, name: &str) -> Option<Ty> {
        let module = self.builtin_namespace(ns)?;
        // A module that is a file under `lib/node/` answers its types from
        // the file, as its values are: `http.ClientRequest` is the class
        // there and not the table's row of the same name. An overlay does
        // the same for the names it declares itself.
        if crate::api::libs::node_source(&format!("node:{module}")).is_some() || self.overlay_member(&module, name).is_some() {
            return None;
        }
        crate::api::builtin_type(&module, name)
    }

    /// The module a namespace names, where it names a builtin one.
    ///
    /// `import net from "node:net"` and `import * as net from "node:net"` both
    /// land here: a builtin has no default export, so the first is CommonJS
    /// interop naming the module itself and both bind a namespace.
    fn builtin_namespace(&mut self, ns: &IdentifierReference<'a>) -> Option<String> {
        let sym = self.sym_of(ns)?;
        match self.a.namespaces.get(&sym).cloned() {
            Some(Dep::Builtin(module)) => Some(module.to_string()),
            _ => None,
        }
    }

    pub(super) fn intern_shape(&mut self, fields: Vec<Field>) -> u32 {
        self.intern_layout(fields, LayoutOptions::default())
    }

    /// The same, for fields a type the program wrote lists.
    pub(super) fn intern_spelled(&mut self, fields: Vec<Field>) -> u32 {
        self.intern_layout(fields, LayoutOptions { spelled: true, ..Default::default() })
    }

    pub(super) fn intern_runtime_record(&mut self, name: &str, mut fields: Vec<Field>) -> u32 {
        let name = format!("@rec {name}");
        if let Some(&index) = self.a.record_shapes.get(&name) {
            return index;
        }
        let keys = js_key_order(fields.iter().map(|field| field.name.clone()).collect());
        fields.sort_by(layout_cmp);
        let index = self.a.shapes.len() as u32;
        // The key `intern_layout` would have used, so that a type literal
        // spelling the record's fields is the record's layout rather than a
        // second one: the two differ in the representation a `number` field
        // carries, which a record pins to `Repr::F64` because the runtime
        // writes a double, and two layouts that disagree about that are two
        // ways to read one slot. The name stays the record's, so two records
        // with one field list and different enumeration orders are still two
        // types: the second finds this key taken and keeps its own shape.
        let key: Vec<(String, Ty, bool)> =
            fields.iter().map(|f| (f.name.clone(), f.ty.clone(), f.optional)).collect();
        // A type literal that spelled these fields first is this record, and
        // takes the record's representations with the name: what the runtime
        // writes into the slot is what every reader of the layout has to
        // agree about.
        if let Some(&existing) = self.shape_intern.get(&key) {
            let shape = &mut self.a.shapes[existing as usize];
            if shape.name.is_none() && shape.brands.is_empty() && !shape.iface && !shape.null_proto {
                shape.name = Some(name.clone());
                shape.fields = fields;
                record_key_order(shape, keys, true);
                self.a.record_shapes.insert(name, existing);
                return existing;
            }
            self.a.shapes.push(Shape { name: Some(name.clone()), fields, keys, ..Default::default() });
            self.a.record_shapes.insert(name, index);
            return index;
        }
        self.a.shapes.push(Shape { name: Some(name.clone()), fields, keys, ..Default::default() });
        self.a.record_shapes.insert(name, index);
        self.shape_intern.insert(key, index);
        index
    }

    pub(super) fn array_buffer_view_ty(&mut self, buffer: Option<Ty>) -> Ty {
        let buffer = buffer.unwrap_or_else(|| Ty::Sum(self.intern_sum(vec![Ty::ArrayBuffer, Ty::SharedArrayBuffer])));
        let fields = [("buffer", buffer), ("byteLength", Ty::Num), ("byteOffset", Ty::Num)]
            .into_iter().map(|(name, ty)| Field { name: name.to_string(), ty, repr: Repr::F64, optional: false }).collect();
        let shape = self.intern_shape(fields);
        self.viewed.borrow_mut().insert(shape);
        Ty::Iface(shape)
    }

    /// The same, for a type literal, which says two more things. Whether
    /// every member was written as a method, which is interned apart from
    /// the layout with the same field types and is what keeps a record of
    /// function-typed properties a record. And the brand it carries, which
    /// `Shape::brands` says is part of the key: `{ new (_: never): T }` has
    /// no field and is not the empty layout.
    pub(super) fn intern_branded(&mut self, fields: Vec<Field>, iface: bool, brands: Vec<Ty>) -> u32 {
        self.intern_layout(fields, LayoutOptions { iface, brands, spelled: true, ..Default::default() })
    }

    /// The same, for a layout whose order is already decided.
    ///
    /// A join every name of which came from one layout is that layout, and
    /// where it cannot answer that layout itself, its brand being a different
    /// set, what it answers has to begin the way the contributor does or a
    /// value of it is not one of the contributor. So the fields arrive in the
    /// contributor's order and are not sorted; the key is the sequence, and a
    /// sorted layout that happens to read the same is the same layout.
    pub(super) fn intern_ordered(&mut self, fields: Vec<Field>, iface: bool, brands: Vec<Ty>) -> u32 {
        self.intern_layout(fields, LayoutOptions { iface, brands, ordered: true, spelled: true, ..Default::default() })
    }

    /// The same, for a layout standing for an object made without a
    /// prototype. Interned apart from the layout with the same field types,
    /// for the reason `intern_iface` is: a `SELECT`'s row and an object
    /// literal that happens to have those fields print differently, and one
    /// layout cannot print two ways.
    pub(super) fn intern_row(&mut self, fields: Vec<Field>) -> u32 {
        self.intern_layout(fields, LayoutOptions { null_proto: true, ..Default::default() })
    }

    /// The same, for a row whose cells sqlite described.
    ///
    /// Which reader a field takes is part of the key rather than beside it: a
    /// `STRICT INTEGER` column and a `STRICT REAL` column are both a `number`
    /// here, and `sqlite3_column_int64` on a float truncates it, so two rows
    /// with the same names and the same types and different readers have to be
    /// two layouts. It is the argument `null_proto` already makes one step
    /// further down.
    pub(super) fn intern_sql_row(
        &mut self,
        fields: Vec<Field>,
        cells: Vec<crate::infer::Cell>,
    ) -> u32 {
        self.intern_layout(fields, LayoutOptions { null_proto: true, cells, ..Default::default() })
    }

    pub(super) fn intern_layout(&mut self, fields: Vec<Field>, options: LayoutOptions) -> u32 {
        let LayoutOptions { iface, null_proto, cells, brands, ordered, index_value, spelled } = options;
        let keys = js_key_order(fields.iter().map(|f| f.name.clone()).collect());
        // The cells travel with the fields through the sort, so what is
        // recorded is in the layout's own order and a statement that writes
        // its columns the other way round reaches the same answer.
        let described = !cells.is_empty() && cells.len() == fields.len();
        let mut pairs: Vec<(Field, crate::infer::Cell)> = if described {
            fields.into_iter().zip(cells).collect()
        } else {
            fields.into_iter().map(|f| (f, crate::infer::Cell::Any)).collect()
        };
        if !ordered {
            pairs.sort_by(|a, b| layout_cmp(&a.0, &b.0));
        }
        let cells: Vec<crate::infer::Cell> = pairs.iter().map(|p| p.1).collect();
        let fields: Vec<Field> = pairs.into_iter().map(|p| p.0).collect();
        let mark = if iface {
            "!"
        } else if null_proto {
            "~"
        } else {
            ""
        };
        let mut key: Vec<(String, Ty, bool)> = fields
            .iter()
            .zip(&cells)
            .map(|(f, c)| (format!("{mark}{}{}", cell_mark(*c), f.name), f.ty.clone(), f.optional))
            .collect();
        // Under a name no property can have, so a brand and a field never
        // read as one key.
        key.extend(brands.iter().map(|b| ("\u{0}new".to_string(), b.clone(), false)));
        if let Some(value) = &index_value { key.push(("\u{0}index".to_string(), value.clone(), false)); }
        if let Some(i) = self.shape_intern.get(&key) {
            record_key_order(&mut self.a.shapes[*i as usize], keys, !spelled);
            return *i;
        }
        let fields = self.widen_fields(&key, fields);
        let idx = self.a.shapes.len() as u32;
        self.a.shapes.push(Shape {
            name: None,
            index_value,
            iface,
            fields,
            size: 0,
            written_keys: if spelled { Vec::new() } else { vec![keys.clone()] },
            written_order: if spelled { Vec::new() } else { vec![0] },
            key_orders: Vec::new(),
            declared_keys: if spelled { keys.clone() } else { Vec::new() },
            keys,
            key_conflict: false,
            null_proto,
            brands,
            ordered: false,
            open: false,
            ..Default::default()
        });
        self.shape_intern.insert(key, idx);
        if described {
            self.a.sql_cells.insert(idx, cells);
        }
        idx
    }

    /// A layout's fields, each holding what the last reading found stored
    /// into it past its declared type. The key stays the declared one, so
    /// every spelling of the type is still this layout.
    fn widen_fields(&mut self, key: &[(String, Ty, bool)], mut fields: Vec<Field>) -> Vec<Field> {
        let Some(per_field) = self.held_past_by_layout.get(key).cloned() else {
            return fields;
        };
        for (field, (name, ..)) in fields.iter_mut().zip(key) {
            if let Some(held) = per_field.get(name) {
                let mut parts = UnionParts::default();
                self.collect_member(field.ty.clone(), &mut parts);
                for t in held {
                    self.collect_member(t.clone(), &mut parts);
                }
                field.ty = self.assemble_union(Span::default(), parts);
            }
            if let Some(held) = per_field.get(&format!("@@elem:{name}"))
                && let Ty::Array(elem) = field.ty.inner()
            {
                let mut parts = UnionParts::default();
                self.collect_member((**elem).clone(), &mut parts);
                for t in held {
                    self.collect_member(t.clone(), &mut parts);
                }
                let widened_elem = self.assemble_union(Span::default(), parts);
                let arr = Ty::Array(Arc::new(widened_elem));
                field.ty = match field.ty.nullish() {
                    Some(n) => arr.opt_with(n),
                    None => arr,
                };
            }
        }
        fields
    }

    fn class_widen_key(cname: &str) -> super::LayoutKey {
        vec![(format!("@@class:{cname}"), Ty::Void, false)]
    }

    fn local_widen_key(sym: SymbolId) -> super::LayoutKey {
        vec![(format!("@@local:{}", sym.index()), Ty::Void, false)]
    }

    fn class_field_owner<'b>(&'b self, cname: &'b str, prop: &str) -> &'b str {
        self.a
            .classes
            .get(cname)
            .and_then(|ci| ci.field_origins.get(prop))
            .map(String::as_str)
            .unwrap_or(cname)
    }

    pub(super) fn class_field_widened(&self, cname: &str, prop: &str) -> Option<&[Ty]> {
        let owner = self.class_field_owner(cname, prop);
        let key = Self::class_widen_key(owner);
        self.held_past_by_layout
            .get(&key)
            .and_then(|m| m.get(prop))
            .map(Vec::as_slice)
    }

    pub(super) fn class_elem_widened(&self, cname: &str, prop: &str) -> Option<&[Ty]> {
        let owner = self.class_field_owner(cname, prop);
        let key = Self::class_widen_key(owner);
        self.held_past_by_layout
            .get(&key)
            .and_then(|m| m.get(&format!("@@elem:{prop}")))
            .map(Vec::as_slice)
    }

    pub(super) fn local_elem_widened(&self, sym: SymbolId) -> Option<&[Ty]> {
        let key = Self::local_widen_key(sym);
        self.held_past_by_layout
            .get(&key)
            .and_then(|m| m.get("@@elem"))
            .map(Vec::as_slice)
    }

    /// Strip sentinel types that were widened into a field or array element via
    /// `v as unknown as T` stores when reading the slot at its declared type.
    pub(super) fn strip_cast_widened(&mut self, ty: Ty, widened: &[Ty]) -> Ty {
        let nullish = ty.nullish();
        let Ty::Sum(u) = ty.inner() else {
            return ty;
        };
        let Some(members) = self.a.sums.get(*u as usize).map(|s| s.members.clone()) else {
            return ty;
        };
        let kept: Vec<Ty> = members
            .into_iter()
            .filter(|m| !widened.contains(m))
            .collect();
        if kept.is_empty() {
            return ty;
        }
        let mut parts = UnionParts::default();
        for m in kept {
            self.collect_member(m, &mut parts);
        }
        let inner = self.assemble_union(Span::default(), parts);
        match nullish {
            Some(n) => inner.opt_with(n),
            None => inner,
        }
    }

    fn widen_class_fields(&mut self, cname: &str, fields: &mut [Field]) {
        let key = Self::class_widen_key(cname);
        let Some(per_field) = self.held_past_by_layout.get(&key).cloned() else {
            return;
        };
        for field in fields.iter_mut() {
            if let Some(held) = per_field.get(&field.name) {
                let mut parts = UnionParts::default();
                self.collect_member(field.ty.clone(), &mut parts);
                for t in held {
                    self.collect_member(t.clone(), &mut parts);
                }
                field.ty = self.assemble_union(Span::default(), parts);
            }
            if let Some(held) = per_field.get(&format!("@@elem:{}", field.name))
                && let Ty::Array(elem) = field.ty.inner()
            {
                let mut parts = UnionParts::default();
                self.collect_member((**elem).clone(), &mut parts);
                for t in held {
                    self.collect_member(t.clone(), &mut parts);
                }
                let widened_elem = self.assemble_union(Span::default(), parts);
                let arr = Ty::Array(Arc::new(widened_elem));
                field.ty = match field.ty.nullish() {
                    Some(n) => arr.opt_with(n),
                    None => arr,
                };
            }
        }
    }

    pub(super) fn widen_local_array(&mut self, sym: SymbolId, ty: Ty) -> Ty {
        let Some(held) = self.local_elem_widened(sym).map(<[Ty]>::to_vec) else {
            return ty;
        };
        let Ty::Array(elem) = ty.inner() else {
            return ty;
        };
        let mut parts = UnionParts::default();
        self.collect_member((**elem).clone(), &mut parts);
        for t in held {
            self.collect_member(t, &mut parts);
        }
        let widened_elem = self.assemble_union(Span::default(), parts);
        let arr = Ty::Array(Arc::new(widened_elem));
        match ty.nullish() {
            Some(n) => arr.opt_with(n),
            None => arr,
        }
    }

    fn record_cast_widening(&mut self, key: super::LayoutKey, field_key: String, got: &Ty) {
        let at = (key, field_key);
        let mut held = self
            .held_found
            .get(&at)
            .or_else(|| self.held_past.get(&at))
            .cloned()
            .unwrap_or_default();
        if !held.contains(got) {
            held.push(got.clone());
        }
        self.held_found.insert(at, held);
    }

    /// `cache.f = value as unknown as T`, where what is stored is not what
    /// the field declares and the assertion says nothing it can test: Hono
    /// keeps a promise of a `FormData` in a field typed `FormData` this way,
    /// and Effect clears class fields with `AbsentValue as unknown as A`.
    /// node stores the value as it is, so the next reading lays the field
    /// out holding both and this one is refused; a field that already holds
    /// it takes the value from under the assertions, which `cast_stores`
    /// tells the builder.
    pub(super) fn widen_cast_store(&mut self, target: &'a StaticMemberExpression<'a>, right: &'a Expression<'a>, field_ty: &Ty) {
        if self.quiet || self.probing || self.speculative {
            return;
        }
        let Expression::TSAsExpression(outer) = right.without_parentheses() else { return };
        let Some(source) = cast_to_any(&outer.expression) else { return };
        let Some(got) = self.ty_at_opt(source.node_id()) else { return };
        if matches!(got.inner(), Ty::Unknown | Ty::Any) {
            return;
        }
        let asserted = self.ty_at_opt(right.node_id()).unwrap_or(Ty::Unknown);
        if self.compatible(&got, &asserted) {
            return;
        }
        if self.compatible(&got, field_ty) {
            self.a.cast_stores.insert(right.node_id());
            return;
        }
        if got.numbered_by_reading() {
            return;
        }
        let name = target.property.name.as_str();
        let Some(obj_ty) = self.ty_at_opt(target.object.node_id()).map(|t| t.inner().clone()) else { return };
        match obj_ty {
            Ty::Shape(shape) => {
                let Some(key) = self.shape_intern.iter().find(|(_, i)| **i == shape).map(|(k, _)| k.clone()) else { return };
                if key.iter().any(|(_, t, _)| t.numbered_by_reading()) {
                    return;
                }
                let Some((at, _)) = self.a.shapes[shape as usize].field(name) else { return };
                let Some((spelled, ..)) = key.get(at) else { return };
                let spelled = spelled.clone();
                self.record_cast_widening(key, spelled, &got);
                self.err(
                    target.span,
                    format!(
                        "`{name}` is declared `{}` and is stored a `{}` here, under assertions through `unknown`",
                        self.a.show(field_ty),
                        self.a.show(&got)
                    ),
                );
            }
            Ty::Class(cname) => {
                if self.a.classes.get(&cname).and_then(|ci| ci.field(name)).is_none() {
                    return;
                }
                let owner = self.class_field_owner(&cname, name).to_string();
                self.record_cast_widening(Self::class_widen_key(&owner), name.to_string(), &got);
                self.err(
                    target.span,
                    format!(
                        "`{name}` is declared `{}` and is stored a `{}` here, under assertions through `unknown`",
                        self.a.show(field_ty),
                        self.a.show(&got)
                    ),
                );
            }
            _ => {}
        }
    }

    /// `value: A = AbsentValue as unknown as A` in a class property initialiser:
    /// widen the class field on the next reading and bypass the runtime cast
    /// once the field admits the underlying value.
    pub(super) fn widen_class_field_init_cast_store(
        &mut self,
        cname: &str,
        fname: &str,
        right: &'a Expression<'a>,
        field_ty: &Ty,
    ) {
        if self.quiet || self.probing || self.speculative {
            return;
        }
        let Expression::TSAsExpression(outer) = right.without_parentheses() else { return };
        let Some(source) = cast_to_any(&outer.expression) else { return };
        let Some(got) = self.ty_at_opt(source.node_id()) else { return };
        if matches!(got.inner(), Ty::Unknown | Ty::Any) {
            return;
        }
        let asserted = self.ty_at_opt(right.node_id()).unwrap_or(Ty::Unknown);
        if self.compatible(&got, &asserted) {
            return;
        }
        if self.compatible(&got, field_ty) {
            self.a.cast_stores.insert(right.node_id());
            return;
        }
        if got.numbered_by_reading() {
            return;
        }
        let owner = self.class_field_owner(cname, fname).to_string();
        self.record_cast_widening(Self::class_widen_key(&owner), fname.to_string(), &got);
        self.err(
            right.span(),
            format!(
                "`{fname}` is declared `{}` and is stored a `{}` here, under assertions through `unknown`",
                self.a.show(field_ty),
                self.a.show(&got)
            ),
        );
    }

    /// `this.values[i] = AbsentValue as unknown as A`: widen the array's element
    /// type on the owning class/shape field or local binding so storing the
    /// sentinel value under assertions through `unknown` does not trap.
    pub(super) fn widen_index_cast_store(
        &mut self,
        target: &'a ComputedMemberExpression<'a>,
        right: &'a Expression<'a>,
        elem_ty: &Ty,
    ) {
        if self.quiet || self.probing || self.speculative {
            return;
        }
        let Expression::TSAsExpression(outer) = right.without_parentheses() else { return };
        let Some(source) = cast_to_any(&outer.expression) else { return };
        let Some(got) = self.ty_at_opt(source.node_id()) else { return };
        if matches!(got.inner(), Ty::Unknown | Ty::Any) {
            return;
        }
        let asserted = self.ty_at_opt(right.node_id()).unwrap_or(Ty::Unknown);
        if self.compatible(&got, &asserted) {
            return;
        }
        if !self
            .ty_at_opt(target.object.node_id())
            .is_some_and(|t| matches!(t.inner(), Ty::Array(_)))
        {
            return;
        }
        if self.compatible(&got, elem_ty) {
            self.a.cast_stores.insert(right.node_id());
            return;
        }
        if got.numbered_by_reading() {
            return;
        }
        match target.object.without_parentheses() {
            Expression::StaticMemberExpression(member) => {
                let prop = member.property.name.as_str();
                let Some(recv) = self.ty_at_opt(member.object.node_id()).map(|t| t.inner().clone()) else {
                    return;
                };
                match recv {
                    Ty::Class(cname) => {
                        if self.a.classes.get(&cname).and_then(|ci| ci.field(prop)).is_none() {
                            return;
                        }
                        let owner = self.class_field_owner(&cname, prop).to_string();
                        self.record_cast_widening(
                            Self::class_widen_key(&owner),
                            format!("@@elem:{prop}"),
                            &got,
                        );
                        self.err(
                            target.span,
                            format!(
                                "`{prop}[]` is declared `{}` and is stored a `{}` here, under assertions through `unknown`",
                                self.a.show(elem_ty),
                                self.a.show(&got)
                            ),
                        );
                    }
                    Ty::Shape(shape) => {
                        let Some(key) = self.shape_intern.iter().find(|(_, i)| **i == shape).map(|(k, _)| k.clone()) else {
                            return;
                        };
                        if key.iter().any(|(_, t, _)| t.numbered_by_reading()) {
                            return;
                        }
                        let Some((at, _)) = self.a.shapes[shape as usize].field(prop) else { return };
                        let Some((spelled, ..)) = key.get(at) else { return };
                        let field_key = format!("@@elem:{spelled}");
                        self.record_cast_widening(key, field_key, &got);
                        self.err(
                            target.span,
                            format!(
                                "`{prop}[]` is declared `{}` and is stored a `{}` here, under assertions through `unknown`",
                                self.a.show(elem_ty),
                                self.a.show(&got)
                            ),
                        );
                    }
                    _ => {}
                }
            }
            Expression::Identifier(id) => {
                let Some(sym) = self.sym_of(id) else { return };
                self.record_cast_widening(Self::local_widen_key(sym), "@@elem".to_string(), &got);
                self.err(
                    target.span,
                    format!(
                        "`{}[]` is declared `{}` and is stored a `{}` here, under assertions through `unknown`",
                        id.name,
                        self.a.show(elem_ty),
                        self.a.show(&got)
                    ),
                );
            }
            _ => {}
        }
    }

    /// `cache[key] = value` where `key` names several of a layout's fields
    /// and `tsc` types the write as `any`, the intersection of fields one of
    /// which is `any`: each field named holds the value whatever it declares,
    /// so the next reading lays it out holding both. This reading is refused,
    /// and the refusal stands only where that reading still disagrees.
    pub(super) fn widen_keyed_store(&mut self, target: &'a ComputedMemberExpression<'a>, got: &Ty) {
        if self.quiet || self.probing || self.speculative {
            return;
        }
        let Some(t) = self.checked_type(target.node_id()) else { return };
        if !self.checked_is_any(t) {
            return;
        }
        let Some(Ty::Shape(shape)) = self.ty_at_opt(target.object.node_id()).map(|t| t.inner().clone()) else { return };
        let Some(names) = self.literal_key_names(&target.expression).filter(|n| n.len() > 1) else { return };
        let Some(key) = self.shape_intern.iter().find(|(_, i)| **i == shape).map(|(k, _)| k.clone()) else { return };
        let members = match got.inner() {
            Ty::Sum(i) => self.a.sums[*i as usize].members.clone(),
            other => vec![other.clone()],
        };
        // What crosses to the next reading has to mean the same there, so a
        // layout or a value whose type names this reading's own tables is
        // not carried, and the store stays refused by the ordinary check.
        if key.iter().any(|(_, t, _)| t.numbered_by_reading()) || members.iter().any(Ty::numbered_by_reading) {
            return;
        }
        for name in names {
            // The layout's fields are in its key's order, so the field's
            // position is its entry there.
            let Some((at, field)) = self.a.shapes[shape as usize].field(&name).map(|(k, f)| (k, f.clone())) else { continue };
            if self.compatible(got, &field.ty) {
                continue;
            }
            let Some((spelled, ..)) = key.get(at) else { continue };
            let at = (key.clone(), spelled.clone());
            let mut held = self
                .held_found
                .get(&at)
                .or_else(|| self.held_past.get(&at))
                .cloned()
                .unwrap_or_default();
            for m in &members {
                if !held.contains(m) {
                    held.push(m.clone());
                }
            }
            self.held_found.insert(at, held);
            self.err(
                target.span,
                format!(
                    "`{name}` is declared `{}` and is stored a `{}` here, through a key `tsc` types as `any`",
                    self.a.show(&field.ty),
                    self.a.show(got)
                ),
            );
        }
    }

    pub(super) fn widenings_found(&self) -> super::Widened {
        self.held_found.clone()
    }

    pub(super) fn refusals_found(&self) -> HashSet<NodeId> {
        self.refused_found.clone()
    }

    pub(super) fn refinements_found(&self) -> super::Refined {
        self.refined_found.iter().filter_map(|(at, found)| Some((*at, found.clone()?.1))).collect()
    }

    /// A value handed to a declaration whose annotation holds the same
    /// layouts at others, the router's `Result<[H, RouterRoute]>` handed to
    /// `HonoRequest`'s `Result<[unknown, RouterRoute]>`: the annotation is read
    /// next reading as what it was handed, which is the class's or the
    /// function's one body compiled over it rather than a copy whose
    /// handlers are boxed. Two values disagreeing leave it as written, and
    /// the store stays refused.
    pub(super) fn refine_declared(&mut self, annotation: &'a TSType<'a>, value: &'a Expression<'a>, got: &Ty, want: &Ty) {
        let at = annotation.node_id();
        if self.quiet || self.probing || self.speculative || self.refused_past.contains(&at) {
            return;
        }
        // A value that does not fit what the annotation was read as last time
        // is a second value, and the annotation goes back to what it says.
        if self.refined_past.contains_key(&at) {
            self.refused_found.insert(at);
            return;
        }
        // Only a container, or a union of them, whose elements are held
        // otherwise: a layout or a class handed where an interface is
        // declared is a view of it already, and one value's class would
        // decide every other's.
        let container = |t: &Ty| matches!(t, Ty::Array(_) | Ty::Tuple(_) | Ty::Dict(_) | Ty::Set(_) | Ty::Map(..));
        let held = self.a.tagged_members(want.inner()).unwrap_or_else(|| vec![want.inner().clone()]);
        if !held.iter().all(|m| container(m) || matches!(m, Ty::Null | Ty::Undef)) || !held.iter().any(container) {
            return;
        }
        if self.layout_override(want, got, 0).is_none() {
            return;
        }
        // A type naming a type parameter is one type per instantiation, and
        // one instantiation's value would decide every other's.
        let Some(file) = self.graph.units.iter().position(|u| u.local_node_id(at).is_some()) else { return };
        if names_type_parameter(&self.graph.units[file].semantic, annotation) {
            return;
        }
        // A parameter handed on is read as whatever its own annotation is,
        // which is how a field assigned from a constructor's parameter follows
        // the parameter.
        // So is a field read, which is how a getter answering the field
        // follows it.
        let field = |me: &Self, object: &Expression<'a>, name: String| -> Option<&'a TSType<'a>> {
            let Some(Ty::Class(class)) = me.a.ty.get(&object.node_id()).map(|t| t.inner().clone()) else { return None };
            me.field_annotation(&class, &name)
        };
        let followed = match value.without_parentheses() {
            Expression::Identifier(id) => self.sym_of(id).and_then(|s| self.param_annotation(s)),
            Expression::PrivateFieldExpression(p) => field(self, &p.object, format!("#{}", p.field.name)),
            Expression::StaticMemberExpression(m) => field(self, &m.object, m.property.name.to_string()),
            _ => None,
        };
        let source = match followed {
            Some(of) if self.refined_past.contains_key(&of.node_id()) => super::Refinement::Annotation(of.node_id()),
            _ => super::Refinement::Expr(self.file, value.without_parentheses().node_id()),
        };
        // One expression read twice is one source, the reading that follows
        // a declaration being the better of the two; two expressions are two
        // values, which have to agree.
        let node = value.without_parentheses().node_id();
        match self.refined_found.get(&at).cloned() {
            None => {
                self.refined_found.insert(at, Some((node, source)));
            }
            Some(Some((seen_node, seen))) if seen_node == node => {
                if matches!(source, super::Refinement::Annotation(_)) && seen != source {
                    self.refined_found.insert(at, Some((node, source)));
                }
            }
            Some(Some((_, seen))) if seen == source => {}
            Some(_) => {
                self.refined_found.insert(at, None);
            }
        }
    }

    /// What a refined annotation reads as in this reading, the source
    /// lowered here, or `None` where it has none.
    fn refined_reading(&mut self, at: NodeId, span: Span, depth: u32) -> Option<Ty> {
        match self.refined_past.get(&at).cloned()? {
            super::Refinement::Annotation(of) if depth < 8 => self.refined_reading(of, span, depth + 1),
            super::Refinement::Annotation(_) | super::Refinement::Opaque => None,
            super::Refinement::Expr(file, node) => {
                let save = std::mem::replace(&mut self.file, file);
                let checked = self.checked_type(node);
                let lowered = checked.and_then(|t| self.lower(span, t).ok());
                self.file = save;
                lowered
            }
        }
    }

    /// The return annotation of the function a node is inside, which is
    /// what a `return` there is checked against.
    pub(super) fn enclosing_return_annotation(&self, node: NodeId) -> Option<&'a TSType<'a>> {
        let unit = self.graph.unit(self.file);
        let local = unit.local_node_id(node)?;
        let nodes = unit.semantic.nodes();
        let mut kinds = nodes.ancestor_kinds(local);
        let own = kinds.find_map(|k| match k {
            oxc_ast::AstKind::Function(f) => Some(f.return_type.as_ref().map(|a| &a.type_annotation)),
            oxc_ast::AstKind::ArrowFunctionExpression(f) => Some(f.return_type.as_ref().map(|a| &a.type_annotation)),
            _ => None,
        })?;
        if own.is_some() {
            return own;
        }
        // An arrow whose result is written on the binding it initialises,
        // `const f: (p: P) => R = (p) => ...`.
        kinds.find_map(|k| match k {
            oxc_ast::AstKind::VariableDeclarator(d) => Some(d),
            oxc_ast::AstKind::ParenthesizedExpression(_)
            | oxc_ast::AstKind::TSAsExpression(_)
            | oxc_ast::AstKind::TSSatisfiesExpression(_) => None,
            _ => None,
        })
        .and_then(|d| match &d.type_annotation.as_ref()?.type_annotation {
            TSType::TSFunctionType(f) => Some(&f.return_type.type_annotation),
            _ => None,
        })
    }

    /// The annotation a binding was declared with: a parameter's, or a
    /// variable's, or where a variable has none, that of the binding it was
    /// initialised from, which is the type it holds.
    pub(super) fn binding_annotation(&self, e: &Expression<'a>, depth: u32) -> Option<&'a TSType<'a>> {
        let Expression::Identifier(id) = e.without_parentheses() else { return None };
        self.identifier_annotation(id, depth)
    }

    pub(super) fn identifier_annotation(&self, id: &IdentifierReference<'a>, depth: u32) -> Option<&'a TSType<'a>> {
        let sym = self.sym_of(id)?;
        if let Some(a) = self.param_annotation(sym) {
            return Some(a);
        }
        let base = self.graph.unit(self.file).sym_base;
        let idx = sym.index().checked_sub(base)?;
        let sem = self.sem();
        if idx >= sem.scoping().symbols_len() {
            return None;
        }
        let local = SymbolId::from_usize(idx);
        let declared = sem.scoping().symbol_declaration(local);
        let nodes = sem.nodes();
        let d = std::iter::once(nodes.kind(declared)).chain(nodes.ancestor_kinds(declared)).find_map(|k| match k {
            oxc_ast::AstKind::VariableDeclarator(d) => Some(d),
            _ => None,
        })?;
        match (&d.type_annotation, &d.init) {
            (Some(a), _) => Some(&a.type_annotation),
            (None, Some(init)) if depth < 4 => self.binding_annotation(init, depth + 1),
            _ => None,
        }
    }

    /// Read a record annotation as a record of `unknown`s from the next
    /// reading on.
    pub(super) fn make_opaque(&mut self, annotation: &'a TSType<'a>) {
        let at = annotation.node_id();
        if self.quiet
            || self.probing
            || self.speculative
            || self.refused_past.contains(&at)
            || self.refined_past.get(&at) == Some(&super::Refinement::Opaque)
        {
            return;
        }
        let Some(file) = self.graph.units.iter().position(|u| u.local_node_id(at).is_some()) else { return };
        if names_type_parameter(&self.graph.units[file].semantic, annotation) {
            return;
        }
        self.refined_found.insert(at, Some((at, super::Refinement::Opaque)));
    }

    /// A record handed to a parameter declaring a record of wider values,
    /// which the callee may store into, `form` handed to Hono's
    /// `handleParsingAllValues`: both annotations are read as records of
    /// `unknown`s, the one representation every alias of it can share.
    pub(super) fn opaque_record_arguments(&mut self, c: &'a CallExpression<'a>, sym: SymbolId) {
        let Some(super::ConstInitializer { expression, annotation: None, .. }) = self.const_initializers.get(&sym).copied() else { return };
        let Expression::ArrowFunctionExpression(arrow) = expression else { return };
        let Some(Ty::Fn(declared)) = self.a.var_ty.get(&sym).cloned() else { return };
        for (i, want) in declared.params.iter().enumerate() {
            let Some(arg) = c.arguments.get(i).and_then(|a| a.as_expression()) else { continue };
            let Some(param) = arrow.params.items.get(i).and_then(|p| p.type_annotation.as_ref()) else { continue };
            let Ty::Dict(wanted) = want.inner() else { continue };
            let quiet = std::mem::replace(&mut self.quiet, true);
            let got = self.tc_expr(arg, None);
            self.quiet = quiet;
            let Ty::Dict(held) = got.inner() else { continue };
            if self.compatible(&got, want) || !self.compatible(held, wanted) {
                continue;
            }
            self.make_opaque(&param.type_annotation);
            if let Some(binding) = self.binding_annotation(arg, 0) {
                self.make_opaque(binding);
            }
        }
    }

    /// Whether this annotation is read as a record of `unknown`s.
    pub(super) fn is_opaque(&self, annotation: &'a TSType<'a>) -> bool {
        self.refined_past.get(&annotation.node_id()) == Some(&super::Refinement::Opaque)
    }

    /// The annotation a parameter's binding was declared with.
    fn param_annotation(&self, sym: SymbolId) -> Option<&'a TSType<'a>> {
        let base = self.graph.unit(self.file).sym_base;
        let idx = sym.index().checked_sub(base)?;
        let sem = self.sem();
        if idx >= sem.scoping().symbols_len() {
            return None;
        }
        let local = SymbolId::from_usize(idx);
        let declared = sem.scoping().symbol_declaration(local);
        let nodes = sem.nodes();
        let param = std::iter::once(nodes.kind(declared)).chain(nodes.ancestor_kinds(declared)).find_map(|k| match k {
            oxc_ast::AstKind::FormalParameter(p) => Some(p),
            _ => None,
        })?;
        param.type_annotation.as_ref().map(|a| &a.type_annotation)
    }

    /// The annotation on the `i`th parameter of a class's own constructor.
    pub(super) fn ctor_param_annotation(&self, cname: &str, i: usize) -> Option<&'a TSType<'a>> {
        let (file, node, _) = self.a.class_declarations.get(cname)?;
        let class = self.graph.unit(*file).class_at(*node)?;
        let ctor = class.body.body.iter().find_map(|el| match el {
            ClassElement::MethodDefinition(m) if m.kind == MethodDefinitionKind::Constructor => Some(m),
            _ => None,
        })?;
        Some(&ctor.value.params.items.get(i)?.type_annotation.as_ref()?.type_annotation)
    }

    /// The annotation on a field a class declares itself.
    pub(super) fn field_annotation(&self, cname: &str, field: &str) -> Option<&'a TSType<'a>> {
        let (file, node, _) = self.a.class_declarations.get(cname)?;
        let class = self.graph.unit(*file).class_at(*node)?;
        class.body.body.iter().find_map(|el| match el {
            ClassElement::PropertyDefinition(p) if !p.r#static && field_name(&p.key).as_deref() == Some(field) => {
                p.type_annotation.as_ref().map(|a| &a.type_annotation)
            }
            _ => None,
        })
    }

    /// Records that a literal spelled this layout's keys in a given order, so
    /// that a second spelling is caught rather than answered wrongly.
    pub(super) fn note_key_order(&mut self, shape: u32, names: Vec<String>) {
        record_key_order(&mut self.a.shapes[shape as usize], js_key_order(names), true);
    }

    /// Records an order a literal writes one of several layouts in, and
    /// answers it as the builder will look it up: a literal spreading a union
    /// writes a layout for each member, so its node has no one order.
    pub(super) fn note_member_keys(&mut self, shape: u32, names: Vec<String>) -> Vec<String> {
        let keys = js_key_order(names);
        record_key_order(&mut self.a.shapes[shape as usize], keys.clone(), true);
        keys
    }

    /// Records the order an object literal wrote, for the builder to find
    /// which of its layout's orders the value is.
    pub(super) fn note_literal_keys(&mut self, node: NodeId, names: Vec<String>) {
        self.a.literal_keys.insert(node, js_key_order(names));
    }

    /// The orders a literal writes when it spreads a value whose layout was
    /// made in more than one: one for each of the source's, as the property
    /// at `.0` of the literal, which is the spread, hands its names over in
    /// that order. A later name already written stays where it first was.
    pub(super) fn spread_variants(
        &mut self,
        o: &'a ObjectExpression<'a>,
        spread_types: &[(usize, Ty)],
    ) -> Option<(usize, Vec<Vec<String>>)> {
        let (at, orders) = spread_types.iter().find_map(|(at, ty)| match ty.inner() {
            Ty::Shape(i) => self.a.shapes.get(*i as usize)
                .filter(|sh| sh.key_orders.len() > 1)
                .map(|sh| (*at, sh.key_orders.clone())),
            _ => None,
        })?;
        // What every other entry writes, which is the same for each order.
        let mut entries: Vec<Vec<String>> = Vec::with_capacity(o.properties.len());
        for (i, prop) in o.properties.iter().enumerate() {
            entries.push(match prop {
                ObjectPropertyKind::SpreadProperty(_) => spread_types.iter()
                    .find(|(j, _)| *j == i)
                    .and_then(|(_, t)| self.a.enumerable_fields(t.inner()))
                    .map(|fields| fields.into_iter().map(|f| f.name).collect())
                    .unwrap_or_default(),
                ObjectPropertyKind::ObjectProperty(p) => self.key_name(&p.key).into_iter().collect(),
            });
        }
        let variants = orders.iter().map(|order| {
            let mut names: Vec<String> = Vec::new();
            for (i, entry) in entries.iter().enumerate() {
                for n in if i == at { order } else { entry } {
                    if !names.contains(n) {
                        names.push(n.clone());
                    }
                }
            }
            js_key_order(names)
        }).collect();
        Some((at, variants))
    }

    /// What is left of a value whose layout was made in more than one order
    /// is in each of them, less the names taken out.
    /// What `{ ...rest }` takes out of a value of `ty` once `named` are
    /// taken: its own properties less those, as a layout of their own, so
    /// `rest` is known as exactly as the value is and is not a table. A
    /// union's is the union of each member's, recorded under the rest's node
    /// for the builder, which switches on the member the value holds.
    pub(super) fn object_rest_ty(&mut self, at: NodeId, ty: &Ty, named: &[String]) -> Option<Ty> {
        let members = match ty.inner() {
            Ty::Dict(v) => return Some(Ty::Dict(Arc::clone(v))),
            Ty::Unknown | Ty::Any if self.graph.unit(self.file).program.source_type.is_javascript() => {
                return Some(Ty::Dict(Arc::new(Ty::Any)));
            }
            t @ Ty::Sum(_) => self.a.tagged_members(t)?,
            Ty::Union(u) => {
                let mut members: Vec<Ty> = Vec::new();
                for (_, _, owner) in self.a.union_arms(*u) {
                    let m = self.a.member_ty(&owner);
                    if !members.contains(&m) {
                        members.push(m);
                    }
                }
                members
            }
            other => return self.member_rest_ty(other, named),
        };
        let mut rests = Vec::with_capacity(members.len());
        for m in members {
            let rest = self.member_rest_ty(&m, named)?;
            rests.push((m, rest));
        }
        let mut distinct: Vec<Ty> = Vec::new();
        for (_, r) in &rests {
            if !distinct.contains(r) {
                distinct.push(r.clone());
            }
        }
        self.a.rest_members.insert(at, rests);
        Some(match distinct.len() {
            1 => distinct.remove(0),
            _ => Ty::Sum(self.intern_sum(distinct)),
        })
    }

    fn member_rest_ty(&mut self, ty: &Ty, named: &[String]) -> Option<Ty> {
        let fields = self.a.enumerable_fields(ty)?;
        let kept = fields.into_iter().filter(|f| !named.contains(&f.name)).collect();
        let rest = self.intern_shape(kept);
        self.note_rest_orders(ty, rest, named);
        Some(Ty::Shape(rest))
    }

    pub(super) fn note_rest_orders(&mut self, source: &Ty, rest: u32, named: &[String]) {
        let Ty::Shape(si) = source else { return };
        self.order_edges.push((*si, rest));
        let orders = self.a.shapes[*si as usize].key_orders.clone();
        for order in orders {
            let left = order.into_iter().filter(|n| !named.contains(n)).collect();
            record_key_order(&mut self.a.shapes[rest as usize], left, true);
        }
    }

    /// Adds a spread's orders to the layout its literal takes, and records
    /// them for the builder, which maps the source's order to the copy's.
    pub(super) fn note_spread_variants(&mut self, node: NodeId, shape: u32, variants: &Option<(usize, Vec<Vec<String>>)>) {
        let Some((at, orders)) = variants else { return };
        for order in orders {
            record_key_order(&mut self.a.shapes[shape as usize], order.clone(), true);
        }
        self.a.spread_orders.insert(node, (*at as u32, orders.clone()));
    }

    /// Walks every type the program mentions and gives each tuple a layout.
    pub(super) fn intern_all_tuples(&mut self) {
        let mut seen: Vec<Ty> = Vec::new();
        let collect = |t: &Ty, out: &mut Vec<Ty>| {
            fn walk(t: &Ty, out: &mut Vec<Ty>) {
                match t {
                    Ty::Tuple(es) => {
                        for e in es {
                            walk(e, out);
                        }
                        out.push(t.clone());
                    }
                    Ty::Array(e) | Ty::Iter(e) | Ty::Set(e) | Ty::Promise(e) | Ty::AsyncGen(e) | Ty::Opt(e, _) => {
                        walk(e, out)
                    }
                    Ty::Gen(e, r, n) => {
                        walk(e, out);
                        walk(r, out);
                        walk(n, out);
                    }
                    // The pair a `Map` walks as, which is a layout nothing
                    // else registers: `entries()` mentions the tuple in its
                    // own type and `for (const [k, v] of m)` does not, so
                    // without this the second was a layout the builder could
                    // not find.
                    Ty::Map(k, v) => {
                        walk(k, out);
                        walk(v, out);
                        out.push(Ty::tuple(vec![(**k).clone(), (**v).clone()]));
                    }
                    // A record's pairs, for the same reason: `Object.entries`
                    // over one answers an array of them and nothing else
                    // registers the layout.
                    Ty::Dict(v) => {
                        walk(v, out);
                        out.push(Ty::tuple(vec![Ty::Str, (**v).clone()]));
                    }
                    // The same for a query, whose pairs are always strings.
                    Ty::SearchParams | Ty::Headers => out.push(Ty::tuple(vec![Ty::Str, Ty::Str])),
                    Ty::FormData(value) => out.push(Ty::tuple(vec![Ty::Str, Ty::Sum(*value)])),
                    Ty::Fn(f) => {
                        for p in &f.params {
                            walk(p, out);
                        }
                        walk(&f.ret, out);
                    }
                    _ => {}
                }
            }
            walk(t, out);
        };
        // In key order rather than in the map's. A layout's number is what the
        // emitter writes as `%T.n`, so walking a hash map here made the same
        // source compile to differently numbered types from one run to the
        // next. Node and symbol ids follow the source, so this numbers them in
        // the order a reader would.
        let mut nodes: Vec<_> = self.a.ty.keys().copied().collect();
        nodes.sort_unstable();
        for n in nodes {
            collect(&self.a.ty[&n].clone(), &mut seen);
        }
        let mut scoped: Vec<_> = self.a.scoped_ty.keys().copied().collect();
        scoped.sort_unstable();
        for at in scoped {
            collect(&self.a.scoped_ty[&at].clone(), &mut seen);
        }
        let mut syms: Vec<_> = self.a.var_ty.keys().copied().collect();
        syms.sort_unstable();
        for s in syms {
            collect(&self.a.var_ty[&s].clone(), &mut seen);
        }
        let mut names: Vec<_> = self.a.fns.keys().cloned().collect();
        names.sort_unstable();
        for n in names {
            let f = self.a.fns[&n].clone();
            for p in &f.params {
                collect(p, &mut seen);
            }
            collect(&f.ret, &mut seen);
            collect(&f.yields, &mut seen);
        }
        for ty in &self.a.described { collect(ty, &mut seen); }
        for (_, from, to) in self.a.value_views.read().unwrap().iter() {
            collect(from, &mut seen);
            collect(to, &mut seen);
        }
        let shape_fields: Vec<Ty> = self
            .a
            .shapes
            .iter()
            .flat_map(|s| s.fields.iter().map(|f| f.ty.clone()))
            .collect();
        for t in &shape_fields {
            collect(t, &mut seen);
        }
        // A class's own slots, which an instance carries whether or not the
        // program ever reads them: `inspect` over an `unknown` walks every
        // field of every class, and a field of `Array<[RegExp, X]>` that only
        // a method ever pushes to had no layout for that walk to read.
        let mut class_names: Vec<_> = self.a.classes.keys().cloned().collect();
        class_names.sort_unstable();
        for c in class_names {
            let info = &self.a.classes[&c];
            let slots: Vec<Ty> = info.fields.iter().chain(&info.statics).chain(&info.proto).map(|f| f.ty.clone()).collect();
            for t in &slots {
                collect(t, &mut seen);
            }
        }
        // A union names its members by id, so `walk` stops at one: a tuple
        // only a union holds, `Record<string, Stamp | boolean>`'s, is found
        // here or nowhere.
        let sum_members: Vec<Ty> = self.a.sums.iter().flat_map(|s| s.members.iter().cloned()).collect();
        for t in &sum_members {
            collect(t, &mut seen);
        }
        for t in seen {
            if let Ty::Tuple(es) = &t
                && !self.a.tuple_shape.contains_key(es.as_slice())
            {
                let idx = self.tuple_shape(es);
                self.a.tuple_shape.insert(es.to_vec(), idx);
                self.a.tuple_shape_ids.insert(idx);
            }
        }
    }

    /// A tuple reuses the structural-layout machinery with positional names,
    /// so field offsets, sizes and `getelementptr` all work unchanged.
    pub fn tuple_shape(&mut self, elems: &[Ty]) -> u32 {
        let fields: Vec<Field> = elems
            .iter()
            .enumerate()
            .map(|(i, t)| Field { optional: false, name: i.to_string(), ty: t.clone(), repr: Repr::F64 })
            .collect();
        self.intern_shape(fields)
    }


    /// Whether a name is one of this file's type declarations.
    ///
    /// Asked before a qualified name is resolved as one, so that a namespace
    /// this file declares wins over the message about a namespace import, and
    /// a name that is neither still gets that message.
    fn knows_type(&self, name: &str, home: FileId) -> bool {
        let file = home as usize;
        self.generic_aliases[file].contains_key(name)
            || self.generic_shapes[file].contains_key(name)
            || self.a.enum_scope[file].contains_key(name)
            || self.call_ifaces[file].contains_key(name)
            || self.shape_by_name[file].contains_key(name)
            || self.iface_alias[file].contains_key(name)
            || self.generic_classes[file].contains_key(name)
            || self.aliases[file].contains_key(name)
            || self.class_key_in(name, home).is_some()
    }

    /// Lazy resolution may run in a different namespace from the source.
    /// Semantic parents retain its lexical home, including dotted namespaces.
    fn type_namespace_at(&mut self, node: NodeId) -> Option<String> {
        let key = (self.file, node);
        if let Some(scope) = self.type_namespace_cache.get(&key) { return scope.clone(); }
        let unit = self.graph.unit(self.file);
        let local = unit.local_node_id(node)?;
        let mut parts = Vec::new();
        for kind in unit.semantic.nodes().ancestor_kinds(local) {
            match kind {
                oxc_ast::AstKind::TSNamespaceDeclaration(namespace) => {
                    parts.push(namespace.id.name.as_str());
                }
                oxc_ast::AstKind::TSGlobalDeclaration(_) => break,
                _ => {}
            }
        }
        parts.reverse();
        let scope = (!parts.is_empty()).then(|| format!("{}.", parts.join(".")));
        self.type_namespace_cache.insert(key, scope.clone());
        scope
    }

    fn namespace_prefixes(&self) -> impl Iterator<Item = &str> {
        std::iter::successors(Some(self.ns_scope.as_deref().unwrap_or("")), |prefix| {
            if prefix.is_empty() { return None; }
            Some(prefix.trim_end_matches('.').rsplit_once('.')
                .map_or("", |(parent, _)| &prefix[..parent.len() + 1]))
        })
    }

    fn lexical_type_name(&self, name: &str) -> Option<String> {
        self.namespace_prefixes().map(|prefix| format!("{prefix}{name}"))
            .find(|candidate| self.knows_type(candidate, self.file))
    }

    /// Resolve the namespace head first. A nearer namespace shadows even
    /// when it does not export the requested member; type parameters occupy
    /// a different name space and do not hide namespace-qualified names.
    fn lexical_namespace(&self, name: &str) -> Option<(FileId, String)> {
        self.namespace_prefixes().find_map(|prefix| {
            self.type_ns[self.file as usize].get(&format!("{prefix}{name}")).cloned()
        })
    }

    /// A type reference resolved against the file that is current.
    ///
    /// The name is a parameter rather than read off the node, because a
    /// qualified name is this same question asked in another file: the tables
    /// below are per file, so switching `self.file` and passing the right half
    /// is the whole of what `errors.$ZodIssue` needs. Written the other way,
    /// as a second lookup beside this one, the two drifted: that one reached
    /// three tables and this reaches eight.
    /// A named type resolved in `home`, through the eight tables a bare name
    /// is looked up in.
    ///
    /// The span and the type arguments rather than the reference node they
    /// came from, because `import("m").N` is the same question asked from a
    /// syntax that is not a `TSTypeReference` at all.
    fn type_ref(
        &mut self, span: Span, targs: Option<&'a TSTypeParameterInstantiation<'a>>,
        name: &str, home: FileId,
    ) -> Ty { self.type_ref_with_params(span, targs, name, home, true) }

    fn declared_type_ref(
        &mut self, span: Span, targs: Option<&'a TSTypeParameterInstantiation<'a>>,
        name: &str, home: FileId,
    ) -> Ty { self.type_ref_with_params(span, targs, name, home, false) }

    /// A generic interface beside a `const` of its name holding a generic class
    /// declared as that interface's constructor whose type parameters are all
    /// self-erased (e.g. `const Union: new <A extends AST = AST>(...) => Union<A> = class ...`):
    /// route to the canonical class instantiation rather than the interface layout.
    /// Non-erased pairs (e.g. `Transformation`, `Filter`, `FilterGroup`) return
    /// `None` so they stay on the normal `Ty::Iface` (`self.instantiate`) path.
    pub(super) fn self_erased_generic_class(
        &mut self,
        span: Span,
        file: FileId,
        name: &str,
        written: TypeArgs<'_, 'a>,
    ) -> Option<Ty> {
        let f = file as usize;
        if !self.generic_shapes[f].contains_key(name) {
            return None;
        }
        let mut gc = self.generic_classes[f].get(name)?.clone();
        if !self.constructs_named_decl(gc.file, gc.decl.node_id(), name) {
            return None;
        }
        if let Some((_, iface)) = self.generic_shapes[f].get(name).copied()
            && let Some(ps) = &iface.type_parameters
        {
            let iface_params = type_params_of(ps);
            for (gp, ip) in gc.params.iter_mut().zip(&iface_params) {
                if gp.default.is_none() {
                    gp.default = ip.default;
                }
                if gp.constraint.is_none() {
                    gp.constraint = ip.constraint;
                }
            }
        }
        if !self.all_params_self_erased(&gc) {
            return None;
        }
        let defer = self.class_depth > 0;
        if defer {
            self.reading_callables += 1;
        }
        let out = self
            .bind_type_args(span, name, gc.file, &gc.params, written)
            .and_then(|args| self.instantiate_class(span, &gc, args, false))
            .map(Ty::Class)
            .unwrap_or(Ty::Error);
        if defer {
            self.reading_callables -= 1;
        }
        Some(out)
    }

    pub(super) fn type_ref_with_params(
        &mut self, span: Span, targs: Option<&'a TSTypeParameterInstantiation<'a>>,
        name: &str, home: FileId, parameters: bool,
    ) -> Ty {
        self.reached(home, name, span);
        let n = name.to_string();
            // A parameter in scope stands for whatever the instantiation
            // bound it to, and it shadows a type of the same name, which
            // is what `T` means inside the declaration that named it.
            if parameters && let Some(t) = self.type_params.iter().rev().find_map(|s| s.get(&n)) {
                return t.clone();
            }
            if let Some((origin, name)) = self.imported_type_origins[home as usize].get(&n).cloned()
                && (origin != home || name != n) {
                return self.declared_type_ref(span, targs, &name, origin);
            }
            let file = home as usize;
            if self.generic_aliases[file].contains_key(&n)
                || self.generic_shapes[file].contains_key(&n)
            {
                let written: Vec<&'a TSType<'a>> = match &targs {
                    Some(a) => a.params.iter().collect(),
                    None => Vec::new(),
                };
                if let Some(t) =
                    self.self_erased_generic_class(span, home, &n, TypeArgs::Written(&written))
                {
                    return t;
                }
                return self.instantiate(&n, span, TypeArgs::Written(&written), home);
            }
            if let Some(k) = self.a.enum_scope[file].get(&n) {
                // An enum holding both kinds is a value that is either, which
                // is the union the two make; a member read is still the one
                // constant it names.
                let info = &self.a.enums[k];
                let mixed = !info.numeric() && info.members.iter().any(|(_, v)| matches!(v, EnumVal::Num(_)));
                return if mixed { Ty::Sum(self.intern_sum(vec![Ty::Num, Ty::Str])) } else { info.ty() };
            }
            if let Some(f) = self.call_ifaces[file].get(&n).cloned() {
                return Ty::Fn(Arc::new(f));
            }
            if let Some(t) = self.iface_alias[file].get(&n).cloned() {
                return t;
            }
            // An interface beside a `const` of its name holding a class and
            // declared as that interface's constructor, `const Unknown: new
            // () => Unknown = class extends Base {}`, which is how a file
            // writes a class without merging the two: the annotation says the
            // values of the type are the class's, as they are where a class
            // and an interface merge. Without it the interface is its own
            // type, and a literal may be one.
            if self.shape_by_name[file].contains_key(&n)
                && let Some(k) = self.class_key_in(&n, home)
                && self.constructs_named(k, &n)
            {
                return Ty::Class(k.clone());
            }
            if let Some(&idx) = self.shape_by_name[file].get(&n) {
                if let Some(ty) = self.lazy_iface_alias(file, &n, idx) {
                    return ty;
                }
                return match self.predeclare_interface_call(idx) {
                    Some(signature) => Ty::Fn(Arc::new(signature)),
                    // A declared method-only interface already determines
                    // the witness representation, even before its members
                    // have been filled by the definition pass.
                    None if self.a.shapes[idx as usize].iface
                        && self.interface_declarations.contains_key(&idx) => Ty::Iface(idx),
                    None => self.shape_ty(idx),
                };
            }
            if let Some(k) = self.class_key_in(&n, home) {
                return Ty::Class(k.clone());
            }
            // `Box<string>`, which is a class of its own: one field list,
            // one vtable and one set of methods per set of arguments.
            if self.generic_classes[file].contains_key(&n) {
                let written: Vec<&'a TSType<'a>> = match &targs {
                    Some(a) => a.params.iter().collect(),
                    None => Vec::new(),
                };
                return self.class_ref(span, &n, TypeArgs::Written(&written), home).unwrap_or(Ty::Error);
            }
            // An alias written in another file names types in that file's
            // scope, so it is resolved there rather than here.
            if let Some((from, body)) = self.aliases[file].get(&n).copied() {
                if let Some(ty) = self.recursive_alias(from, &n, body, span) {
                    return ty;
                }
                // An alias is a rewrite, so one that rewrites into itself
                // has no fixed point. Caught by name, because the depth
                // bound in `resolve` catches it 64 rewrites later and
                // blames whatever type is standing there: Hono's
                // `JSONPrimitive` is `string | boolean | number | null`
                // and was reported four times for the recursion in
                // `JSONArray` beside it.
                // The occurrence stands for the cell and the exit below
                // decides whether the cycle earned one. `unknown` is a set
                // of shapes that already contains an array of itself and a
                // record of itself, so an alias whose expansion is exactly
                // those shapes is that cell and needs no fixed point of its
                // own; anything else is the refusal this used to be here.
                // A filled reservation is the alias's answer, so a later use
                // reaches it rather than expanding the body again. Without the
                // memo the arms are rebuilt against a reservation that is
                // empty the first time and full afterwards, and the same alias
                // reads as two types.
                // A filled reservation is the alias's answer, so a later use
                // reaches it rather than expanding the body again. Without the
                // memo the arms are rebuilt against a reservation that is
                // empty the first time and full afterwards, and the same alias
                // reads as two types.
                let key = (from, n.clone());
                if let Some(&i) = self.alias_unions.get(&key)
                    && (!self.a.unions[i as usize].members.is_empty()
                        || self.deferred_unions.iter().any(|u| u.at == i))
                {
                    let mut nullish = crate::ty::Nullish::default();
                    if let TSType::TSUnionType(u) = body {
                        for m in &u.types {
                            match m {
                                TSType::TSNullKeyword(_) => nullish.null = true,
                                TSType::TSUndefinedKeyword(_) => nullish.undef = true,
                                _ => {}
                            }
                        }
                    }
                    return opt_if(Ty::Union(i), nullish);
                }
                if let Some(i) = self.plain_alias_sums.get(&key)
                    && !self.a.sums[*i as usize].members.is_empty()
                {
                    return Ty::Sum(*i);
                }
                if !self.expanding.contains(&key) {
                    let cached = self
                        .plain_alias_cache
                        .get(&key)
                        .filter(|ty| !(self.erased_depth > 0 && **ty == Ty::Never))
                        .or_else(|| {
                            if self.erased_depth > 0 {
                                self.erased_plain_alias_cache.get(&key)
                            } else {
                                None
                            }
                        })
                        .cloned();
                    if let Some(ty) = cached {
                        return match ty {
                            Ty::Shape(i) | Ty::Iface(i) => {
                                if self.interface_pending(i)
                                    || self.deferred_joins.iter().any(|j| j.at == i)
                                    || self.active_generic_shapes.iter().any(|(_, _, s)| *s == i)
                                    || (self.a.shapes[i as usize].fields.is_empty()
                                        && self.a.shapes[i as usize].index_value.is_none()
                                        && self.a.shapes[i as usize].name.is_some())
                                {
                                    self.base_unfilled = true;
                                }
                                self.shape_ty(i)
                            }
                            other => other,
                        };
                    }
                }
                if !self.expanding.contains(&key)
                    && matches!(body, TSType::TSUnionType(_))
                    && self.tagged_as_written(from, &n, body)
                    && let Some(u) = self.reserved_union_pass(from, &n, body, span)
                {
                    return u;
                }
                if !self.expanding.insert(key.clone()) {
                    self.recursed.insert(key.clone());
                    // The reservation, where `reserved_union_pass` or
                    // `reserved_sum_pass` has opened one. Otherwise the
                    // occurrence stands for the cell, and the exit decides
                    // which of the two the cycle earned.
                    if let Some(i) = self.alias_unions.get(&key) {
                        return Ty::Union(*i);
                    }
                    if let Some(i) = self.plain_alias_sums.get(&key) {
                        return Ty::Sum(*i);
                    }
                    return Self::cycle_shape(body);
                }
                let errs_before = self.errors.len() as u64 + self.quiet_errors;
                let outer_unfilled = std::mem::take(&mut self.base_unfilled);
                let outer_unnamed = std::mem::take(&mut self.key_unnamed);
                let outer_sig_deferred = std::mem::take(&mut self.sig_deferred);
                let outer_params = std::mem::take(&mut self.type_params);
                let outer_any = std::mem::take(&mut self.any_type_params);
                let save = self.file;
                let cells = self.cells;
                self.file = from;
                // An alias inside a namespace names that namespace's members
                // unqualified, which is what its own scope means. `type Check
                // = (input: CheckInput) => ...` inside `namespace JsonSchema`
                // is the shape, and the body is resolved here rather than
                // where it was written, so the scope has to be set from the
                // name it is filed under.
                let outer = std::mem::replace(&mut self.ns_scope, ns_prefix(&n));
                let t = self.resolve(body);
                self.ns_scope = outer;
                self.file = save;
                self.any_type_params = outer_any;
                self.type_params = outer_params;
                let provisional = self.base_unfilled || self.key_unnamed || self.sig_deferred;
                self.base_unfilled = outer_unfilled || self.base_unfilled;
                self.key_unnamed = outer_unnamed || self.key_unnamed;
                self.sig_deferred = outer_sig_deferred || self.sig_deferred;
                self.expanding.remove(&key);
                if !self.recursed.remove(&key) {
                    let res = self.union_awaiting_interfaces(from, &n, body, span, t);
                    if !provisional
                        && !self.member_read_pending
                        && (self.errors.len() as u64 + self.quiet_errors) == errs_before
                        && !matches!(res, Ty::Error)
                        && !self.awaits_layouts(&res)
                        && self.recursed.is_empty()
                        && self.instances_held.values().all(|(_, sum)| sum.is_none())
                        && !self.alias_unions.contains_key(&key)
                        && !self.plain_alias_sums.contains_key(&key)
                        && self.in_mapped_constraint == 0
                    {
                        if self.erased_depth == 0 && self.in_type_param_constraint == 0 {
                            self.plain_alias_cache.insert(key, res.clone());
                        } else if self.erased_depth > 0 {
                            self.erased_plain_alias_cache.insert(key, res.clone());
                        }
                    }
                    return res;
                }
                if let Some(closed) = self.close_recursive_plain_alias(from, &n, body, span, t, cells) {
                    return closed;
                }
                self.err(
                    span,
                    format!(
                        "`{n}` expands into itself: an alias is a rewrite \
                         rather than a layout, so one that names itself has \
                         no answer to settle on"
                    ),
                );
                return Ty::Void;
            }
            // The names this compiler gives types of its own, after every
            // name the program declared: a `type Event = ...` of its own is
            // that type and not the Web platform's, which is the rule
            // TypeScript follows and the rule the value side already
            // followed. Reading these first made `Response`, `Event` and
            // every other builtin name unusable as a name of one's own.
            // A typed array takes no type argument: its element width is
            // the name.
            let written: Vec<&'a TSType<'a>> = targs.map(|a| a.params.iter().collect()).unwrap_or_default();
            if let Some(t) = self.builtin_named(span, &n, &mut TypeArgs::Written(&written)) {
                return t;
            }
            // The namespace this body belongs to, whose own members a bare
            // name reaches before anything outside it does. That is ordinary
            // lexical scope, and it is what `ns_bare` cannot say for a name
            // two namespaces both declare.
            if home == self.file
                && let Some(scoped) = self.lexical_type_name(&n)
                && scoped != n
            {
                return self.type_ref(span, targs, &scoped, home);
            }
            // A namespace member written the way its own namespace writes it,
            // which is unqualified. `ns_bare` carries the rewrite and holds
            // only the names exactly one namespace declares.
            if let Some(full) = self.ns_bare[home as usize].get(&n).cloned() {
                return self.type_ref(span, targs, &full, home);
            }
            // A name a global declaration script declares, which is what a
            // `/// <reference />` reaches and what a program writes without
            // importing it.
            if let Some(Some((at, name))) = self.global_types.get(&n).cloned()
                && at != home
            {
                return self.type_ref(span, targs, &name, at);
            }
            // A file that only re-exports declares no type of its own, and a
            // namespace pointed at one still has to answer.
            // `lib/global/temporal/index.ts` is nine `export { X } from "./y.ts"`
            // lines and nothing else, so `let d: Temporal.PlainDate` lands
            // here: the value half resolved and the type half did not.
            // Registering the name in the file that re-exports it is what
            // makes the answer the declaring file's own, type arguments and
            // all, and it is what an `index.ts` barrel means anywhere else
            // too.
            if let Some(e) = self.exports[home as usize].get(&n).cloned()
                && self.bind_export_type(home as usize, &n, &e) {
                return self.type_ref(span, targs, &n, home);
            }
            // In declaration files (`.d.ts`), resolve standard DOM / Web platform
            // global types (e.g. `WebGL2RenderingContext`, `SVGElement`,
            // `WebGLUniformLocation`) from `crates/checker`'s built-in lib files.
            if targs.is_none()
                && (self.graph.unit(home).program.source_type.is_typescript_definition()
                    || self.graph.unit(self.file).program.source_type.is_typescript_definition())
                && let Some(t) = self.platform_type(&n, span)
            {
                return t;
            }
            self.err(span, format!("unknown type `{n}`"));
            Ty::Error
    }

    /// The type a written name stands for, plain or qualified.
    ///
    /// One place, because a name is written in more than one position: a
    /// type reference, and the `extends` clause of an interface, which is the
    /// same syntax without a `TSTypeReference` around it. Reading a base by
    /// its bare name instead is what made `interface Cron extends
    /// Equal.Equal` a base that had to name an interface.
    fn named_ty(
        &mut self,
        span: Span,
        tn: &'a TSTypeName<'a>,
        targs: Option<&'a TSTypeParameterInstantiation<'a>>,
    ) -> Ty {
        let scope = self.type_namespace_at(tn.node_id());
        let saved = std::mem::replace(&mut self.ns_scope, scope);
        let result = self.named_ty_in_scope(span, tn, targs);
        self.ns_scope = saved;
        result
    }

    /// Qualified module types must cross the same export boundary as named
    /// imports before the ordinary type resolver reads the declaration.
    fn module_type_ref(
        &mut self, span: Span, targs: Option<&'a TSTypeParameterInstantiation<'a>>,
        name: &str, home: FileId,
    ) -> Ty {
        let (head, rest) = name.split_once('.').map_or((name, None), |(head, rest)| (head, Some(rest)));
        let e = self.export_of(home, head);
        if e.is_empty() {
            // A class or a type a builtin module answers for, which the file
            // re-exports with `export * from` the table, `lib/node/fs.ts`'s
            // `Stats` being one: the name is the builtin's, spelled bare.
            if rest.is_none()
                && let Some((module, member)) = self.builtin_reexport(home, head)
            {
                if let Some(t) = crate::api::builtin_type(module, &member) {
                    return t;
                }
                if crate::api::module_class(module, &member) || crate::api::module_type(module, &member) {
                    let here = self.file;
                    return self.type_ref(span, targs, &member, here);
                }
            }
            self.err(span, format!("`{head}` is not exported by {}", self.graph.unit(home).display()));
            return Ty::Error;
        }
        if let Some(rest) = rest {
            if let Some((home, prefix)) = e.type_ns {
                return self.declared_type_ref(span, targs, &format!("{prefix}{rest}"), home);
            }
            if let Some(Dep::File(home)) = e.module {
                return self.module_type_ref(span, targs, rest, home);
            }
        } else {
            if let Some((origin, name)) = e.type_origin {
                return self.declared_type_ref(span, targs, &name, origin);
            }
            if self.bind_export_type(home as usize, head, &e) {
                return self.declared_type_ref(span, targs, head, home);
            }
        }
        self.err(span, format!("`{name}` is not an exported type"));
        Ty::Error
    }

    /// Resolve a `TSTypeName` (bare or qualified, e.g. `Effect.Effect` or
    /// `Context.Key`) to its declaring `(FileId, name, is_bare)` for generic
    /// type-argument unification.
    pub(super) fn resolve_unify_target(&self, tn: &'a TSTypeName<'a>) -> Option<(FileId, String, bool)> {
        match tn {
            TSTypeName::IdentifierReference(id) => Some((self.file, id.name.as_str().to_string(), true)),
            TSTypeName::QualifiedName(_) => {
                let flat = dotted(tn)?;
                if let Some((head, rest)) = flat.split_once('.')
                    && let Some((home, prefix)) = self.lexical_namespace(head)
                {
                    return Some((home, format!("{prefix}{rest}"), false));
                }
                if self.knows_type(&flat, self.file) {
                    return Some((self.file, flat, false));
                }
                let head = leftmost(tn)?;
                let mut home = self.namespace_file(head)?;
                let (_, mut rest) = flat.split_once('.')?;
                loop {
                    let (seg, tail) = rest.split_once('.').map_or((rest, None), |(h, t)| (h, Some(t)));
                    let e = self.export_of(home, seg);
                    if let Some(tail) = tail {
                        if let Some((ns_home, prefix)) = e.type_ns {
                            return Some((ns_home, format!("{prefix}{tail}"), false));
                        }
                        if let Some(Dep::File(next)) = e.module {
                            home = next;
                            rest = tail;
                            continue;
                        }
                        return None;
                    }
                    if let Some((origin, orig_name)) = e.type_origin {
                        return Some((origin, orig_name, false));
                    }
                    return Some((home, seg.to_string(), false));
                }
            }
            TSTypeName::ThisExpression(_) => None,
        }
    }

    fn named_ty_in_scope(
        &mut self, span: Span, tn: &'a TSTypeName<'a>,
        targs: Option<&'a TSTypeParameterInstantiation<'a>>,
    ) -> Ty {
        match tn {
            TSTypeName::IdentifierReference(id) => {
                let name = id.name.as_str();
                // Caller parameters must not capture a declaration's own
                // type name merely because they share a spelling.
                let parameters = id.reference_id.get()
                    .and_then(|reference| self.sem().scoping().get_reference(reference).symbol_id())
                    .is_none_or(|symbol| self.sem().scoping().symbol_flags(symbol).is_type_parameter());
                let parameter = parameters && self.type_params.iter().rev().any(|scope| scope.contains_key(name));
                // `import { Socket } from "node:net"` names `net.Socket`, and
                // the bare `Socket` is `net/promises`' own: the module the
                // name came from is part of the type it names.
                if !parameter
                    && let Some(sym) = self.sym_of(id)
                    && let Some((module, exported)) = self.a.class_imports.get(&sym)
                    && let Some(t) = crate::api::builtin_type(module, exported)
                {
                    return t;
                }
                let n = if parameter { name.to_string() }
                    else { self.lexical_type_name(name).unwrap_or_else(|| name.to_string()) };
                let here = self.file;
                self.type_ref_with_params(span, targs, &n, here, parameters)
            }
            // `net.Socket`, which is how every node program annotates a
            // builtin: the left half names a module the program imported
            // and the right half a type that module exports.
            //
            // `import * as errors from "./errors"` and then
            // `errors.$ZodIssue` is the other shape, and it resolves by
            // switching files and asking the same question. It used to
            // ask a shorter one, three tables out of the eight a bare
            // name is looked up in, so an alias, a generic alias, a call
            // interface and a generic class each read as "qualified type
            // names are not supported here" in a file that had them.
            // zod's core reports that 220 times.
            TSTypeName::QualifiedName(q) => {
                if let Some(flat) = dotted(tn)
                    && let Some((head, rest)) = flat.split_once('.')
                    && let Some((home, prefix)) = self.lexical_namespace(head)
                {
                    return self.type_ref(span, targs, &format!("{prefix}{rest}"), home);
                }
                // `N.M.I`, where a namespace holds a namespace, is the
                // same name with two prefixes. Flattened whole, so the
                // depth is the declaration's rather than this compiler's.
                if let Some(flat) = dotted(tn)
                    && self.knows_type(&flat, self.file)
                {
                    let here = self.file;
                    return self.type_ref(span, targs, &flat, here);
                }
                // A namespace import with a name of any depth behind it,
                // which is the one-level case below with the depth left to
                // the declaration: `Schema.Annotations.Annotations` is the
                // name `Annotations.Annotations` in the file `Schema`
                // stands for, and that file knows it flat. Only past one
                // level, so a builtin namespace, `Intl` and every other
                // question the shallow path asks keeps asking it.
                let TSTypeName::IdentifierReference(ns) = &q.left else {
                    if let Some(head) = leftmost(tn)
                        && let Some(f) = self.namespace_file(head)
                        && let Some(flat) = dotted(tn)
                        && let Some((_, rest)) = flat.split_once('.')
                    {
                        let rest = rest.to_string();
                        return self.module_type_ref(span, targs, &rest, f);
                    }
                    self.err(span, "a qualified type name is one namespace deep here");
                    return Ty::Error;
                };
                if let Some(t) = self.qualified_builtin(ns, &q.right.name) {
                    return t;
                }
                // A builtin whose surface is a bare name is the same type
                // written either way, and a type that carries another type
                // has no row in `ty::BUILTINS` for the qualified lookup
                // above to find: `dc.Channel<Msg>` and
                // `wt.MessagePort` were refused as "names no module this
                // file imported as a namespace" while the bare spelling of
                // each resolved. The program's own declaration wins where
                // it has one, which is what keeps this from claiming a
                // name it does not own.
                // An overlay's own names are the file's, `fs` over its table
                // being one, and every other name the table's.
                if let Some(module) = self.builtin_namespace(ns)
                    && crate::api::libs::node_source(&format!("node:{module}")).is_none()
                {
                    let name = q.right.name.as_str();
                    if let Some(f) = self.overlay_member(&module, name) {
                        return self.module_type_ref(span, targs, name, f);
                    }
                    if !self.knows_type(name, self.file) {
                        let here = self.file;
                        return self.type_ref(span, targs, name, here);
                    }
                }
                // `globalThis.RegExp` is `RegExp`, which is what the prefix
                // means: a program writes it to say it wants the global rather
                // than whatever the enclosing scope calls the name. Guarded on
                // the name being unbound, so a program with a `globalThis` of
                // its own keeps it.
                if ns.name == "globalThis" && self.sym_of(ns).is_none() {
                    let name = q.right.name.as_str();
                    let written: Vec<&'a TSType<'a>> =
                        targs.map(|a| a.params.iter().collect()).unwrap_or_default();
                    if let Some(t) = self.builtin_named(span, name, &mut TypeArgs::Written(&written)) {
                        return t;
                    }
                    // Past a declaration of the module's own under the same
                    // name, which is the case the prefix is written for:
                    // Hono's `ResponseInit<T>` beside the platform's.
                    if self.sem().scoping().get_root_binding(name.into()).is_some()
                        && let Some(global) = self.platform_type(name, span)
                    {
                        return global;
                    }
                    let here = self.file;
                    return self.type_ref(span, targs, name, here);
                }
                // `Intl.NumberFormat` in a type position, which nothing
                // above resolves: the global is not a module, so there is
                // no namespace to look the right half up in. Guarded on
                // the name being unbound, so a program with an `Intl` of
                // its own keeps it.
                // `NodeJS.ErrnoException` and the rest of the namespace
                // `@types/node` declares globally, answered from what this
                // compiler has for each rather than from the declaration file.
                if ns.name == "NodeJS" && self.sym_of(ns).is_none() {
                    return self.nodejs_type(span, targs, q.right.name.as_str());
                }
                if ns.name == "Intl" && self.sym_of(ns).is_none() {
                    if q.right.name == "LocalesArgument" {
                        let single = Ty::Sum(self.intern_sum(vec![Ty::Str, Ty::Locale]));
                        return Ty::Sum(self.intern_sum(vec![
                            Ty::Str,
                            Ty::Locale,
                            Ty::Array(Arc::new(single)),
                        ]))
                        .opt();
                    }
                    if let Some(t) = crate::infer::call::intl_type(&q.right.name) {
                        return t;
                    }
                    let why = crate::infer::call::no_such_intl_type(&q.right.name);
                    self.err(span, why);
                    return Ty::Error;
                }
                let Some(f) = self.namespace_file(ns) else {
                    self.err(
                        span,
                        format!(
                            "`{}` names no module this file imported as a namespace",
                            ns.name
                        ),
                    );
                    return Ty::Error;
                };
                self.module_type_ref(span, targs, q.right.name.as_str(), f)
            }
            _ => {
                self.err(span, "a qualified type name is one namespace deep here");
                Ty::Error
            }
        }
    }

    pub(super) fn resolve(&mut self, t: &'a TSType<'a>) -> Ty {
        // A type that resolves into itself has no answer to settle on, and
        // there is more than one way to write one: a generic alias that names
        // itself, a plain alias that does, an indexed access into either. They
        // all end here, so this is where the bound is rather than at each of
        // them. TypeScript reports TS2589 for the same thing and the depth is
        // its; anything written on purpose is nowhere near it.
        if self.alias_depth >= ALIAS_DEPTH {
            self.err(
                t.span(),
                "this type expands into itself: resolving it does not reach an \
                 answer, so there is nothing here for a value to be",
            );
            return Ty::Void;
        }
        if self.refined_past.contains_key(&t.node_id()) && !self.refused_past.contains(&t.node_id()) {
            if self.refined_past.get(&t.node_id()) == Some(&super::Refinement::Opaque) {
                self.alias_depth += 1;
                let written = self.resolve_inner(t);
                self.alias_depth -= 1;
                if let Some(opaque) = opaque_container(&written) {
                    return opaque;
                }
            } else if let Some(refined) = self.refined_reading(t.node_id(), t.span(), 0) {
                return refined;
            }
        }
        self.alias_depth += 1;
        let answer = self.resolve_inner(t);
        self.alias_depth -= 1;
        self.a.viewed_ty(&answer)
    }

    fn resolve_inner(&mut self, t: &'a TSType<'a>) -> Ty {
        match t {
            TSType::TSNumberKeyword(_) => Ty::Num,
            TSType::TSBigIntKeyword(_) => Ty::BigInt,
            // A value whose whole content is that it is not any other value.
            // `unique symbol` is the arm above and stays a name: it is how a
            // program spells a property key, and a key here is a string.
            TSType::TSSymbolKeyword(_) => Ty::Symbol,
            TSType::TSBooleanKeyword(_) => Ty::Bool,
            TSType::TSStringKeyword(_) => Ty::Str,
            TSType::TSVoidKeyword(_) => Ty::Void,
            TSType::TSNeverKeyword(_) => Ty::Never,
            TSType::TSNullKeyword(_) => Ty::Null,
            TSType::TSUndefinedKeyword(_) => Ty::Undef,
            TSType::TSArrayType(a) => {
                let e = self.in_type_container(|this| this.resolve(&a.element_type));
                Ty::Array(Arc::new(e))
            }
            TSType::TSParenthesizedType(p) => self.resolve(&p.type_annotation),
            TSType::TSTupleType(t) => {
                let mut builder = TupleBuilder::default();
                for m in &t.element_types {
                    match m {
                        TSTupleElement::TSOptionalType(o) => {
                            let e = self.resolve(&o.type_annotation);
                            builder.push(e.opt(), true);
                        }
                        // `[...T, V]`, `[A, ...T]`, `[...T1, ...T2]`: fixed
                        // tuples splice directly, while variadic spreads
                        // (`Array`, `ArrayMin`, `OpenTuple`) at any position
                        // collapse to `Array`/`ArrayMin` when homogeneous (or
                        // when `head` is empty) and to `OpenTuple` otherwise.
                        TSTupleElement::TSRestType(r) => {
                            let e = self.resolve(&r.type_annotation);
                            if let Err(message) = self.spread_into_tuple(&mut builder, &e) {
                                self.err(r.span, message);
                            }
                        }
                        other => match other.as_ts_type() {
                            Some(x) => {
                                let e = self.resolve(x);
                                builder.push(e, matches!(x, TSType::TSNamedTupleMember(m) if m.optional));
                            }
                            None => self.err(t.span, "unsupported tuple element"),
                        },
                    }
                }
                match self.close_tuple(builder) {
                    Ok(t) => t,
                    Err((message, elems)) => {
                        self.err(t.span, message);
                        Ty::Tuple(elems)
                    }
                }
            }
            // `[x: number, y?: string]`. A label is documentation: TypeScript
            // erases it, and two tuples differing only in their labels are one
            // type. What it does carry is the `?`, which the unlabelled form
            // spells as a `TSOptionalType` one level down and this one holds
            // itself.
            TSType::TSNamedTupleMember(m) => {
                let inner = match &m.element_type {
                    TSTupleElement::TSOptionalType(o) => {
                        self.resolve(&o.type_annotation).opt()
                    }
                    other => match other.as_ts_type() {
                        Some(x) => self.resolve(x),
                        // A rest element, which is a variadic tuple and has no
                        // fixed length to lay out. Refused where it is written
                        // rather than silently taking the element type.
                        None => {
                            self.err(m.span, "unsupported tuple element");
                            Ty::Error
                        }
                    },
                };
                if m.optional { inner.opt() } else { inner }
            }
            TSType::TSTypeLiteral(l) => {
                if let Some(f) = self.call_signature(&l.members) {
                    return Ty::Fn(Arc::new(f));
                }
                if let Some(v) = self.index_value(&l.members) {
                    return Ty::Dict(Arc::new(v));
                }
                // `{}` is every value but `null` and `undefined`, as the
                // checker's lowering of it says.
                if l.members.is_empty() {
                    return Ty::Unknown;
                }
                let methods = Self::all_methods(&l.members);
                let index_value = self.signature_index(&l.members);
                let fields = self.signature_fields(&l.members);
                let brands = self.brands_of(&l.members);
                let i = self.intern_layout(fields, LayoutOptions { iface: methods, brands, index_value, spelled: true, ..Default::default() });
                self.a.shape_ty(i)
            }
            TSType::TSConstructorType(c) => {
                let mut sig = self.declared_signature(
                    c.type_parameters.as_deref(),
                    &c.params,
                    Some(&c.return_type.type_annotation),
                );
                sig.construct = true;
                sig.abstract_construct = c.r#abstract;
                // `new <A>(args: A) => T & Readonly<A>`, which is what a
                // tagged-error factory answers and what `class X extends
                // factory("tag")<{ ... }>` supplies the `A` of on the
                // heritage clause: filed the way a generic function type is,
                // so `constructed_base` can read the signature under it.
                self.attach_generic_signature(
                    &mut sig,
                    c.type_parameters.as_deref(),
                    &c.params,
                    Some(&c.return_type.type_annotation),
                );
                Ty::Fn(Arc::new(sig))
            }
            TSType::TSFunctionType(f) => {
                let mut sig = self.declared_signature(
                    f.type_parameters.as_deref(),
                    &f.params,
                    Some(&f.return_type.type_annotation),
                );
                // `<T>(x: T) => T` written as a type is the one-member case
                // of an interface of call signatures, and is filed the same
                // way so a call through it binds `T`.
                self.attach_generic_signature(
                    &mut sig,
                    f.type_parameters.as_deref(),
                    &f.params,
                    Some(&f.return_type.type_annotation),
                );
                // `(...args: any[]) => any` is TypeScript's other spelling of
                // `Function`, and it has to behave like one: `any` in a
                // parameter position is bivariant there, so `tsc` takes a
                // typed function written into it where it refuses the same
                // function written into a hand-spelled `unknown` one. `any`
                // reads as `unknown` here, which loses exactly that, and
                // `dual` is declared over this type: without the flag its
                // result was `(unknown[]) => unknown` and would go into none
                // of the overload sets Effect annotates it with.
                sig.any = all_any(&f.params, &f.return_type.type_annotation);
                // `(this: T, ...) => R` is an entry taking a receiver, as
                // the function written with one is. Without it the slot was
                // a plain closure and the function stored there was called
                // with no object at all.
                sig.this_param = self.declared_fn_type_receiver(f.this_param.as_deref()).map(Arc::new);
                Ty::Fn(Arc::new(sig.spread_tuple_rest()))
            }
            // Every union goes through one place. `T | null`, a set of
            // string literals and a discriminated union of object types each
            // have a representation of their own and keep it; anything else
            // is a `Sum`, which is the general case and the only one that
            // costs an allocation.
            TSType::TSUnionType(u) => self.union_ty(u.span, &u.types),
            TSType::TSTypeReference(r) => {
                if let TSTypeName::IdentifierReference(id) = &r.type_name
                    && let Some(sym) = self.sym_of(id)
                    && let Some(key) = self.a.local_class_symbols.get(&(self.scope, sym))
                {
                    return Ty::Class(key.clone());
                }
                // A type a function body declares, which infer scopes only in
                // part, or a platform type no table here names: the check
                // stage's answer, where infer has none.
                let declared = self.type_declared_where(&r.type_name);
                let mark = self.error_mark();
                let named = self.named_ty(r.span, &r.type_name, r.type_arguments.as_deref());
                if named == Ty::Error
                    && declared != super::util::TypeDeclared::Module
                    && let Some(t) = self.checked_type_reference(r.node_id(), r.span)
                {
                    self.rollback_errors(mark);
                    return t;
                }
                named
            }
            // `typeof f` in a type position: the type of the value that name
            // holds. A function, whether it was declared here, bound to a
            // `const`, or imported from a node module, which is what
            // `Parameters<typeof styleText>` asks about.
            // `this` in a type position, which is what a fluent method
            // returns: `add(k: number): this`. The answer is the class the
            // member belongs to.
            //
            // Monomorphic, so a subclass calling an inherited one gets the
            // class that declared it rather than its own. That refuses a
            // program TypeScript accepts and never answers a wrong one, which
            // is the trade the contract asks for.
            TSType::TSThisType(t) => {
                let of = self.defining_class.clone().or_else(|| self.cur_class.clone());
                match of {
                    Some(c) => Ty::Class(c),
                    // An interface writes `this` for the same reason a class
                    // does, and the layout it stands for is the one being
                    // filled: reserved before its fields, which is what lets a
                    // member name it at all.
                    None => match self.cur_shape {
                        Some(i) => {
                            self.shapes_with_this.insert(i);
                            self.shape_ty(i)
                        }
                        None => {
                            self.err(
                                t.span,
                                "`this` is a type only inside a class or an interface",
                            );
                            Ty::Error
                        }
                    },
                }
            }
            TSType::TSTypeQuery(q) => {
                // `typeof import("./m.ts")` or `typeof import("node:zlib")`:
                // check the loader's resolved dependency first so `NODE_SOURCES`
                // modules resolve to their `Dep::File` rather than a bare table.
                if let TSTypeQueryExprName::TSImportType(it) = &q.expr_name
                    && it.qualifier.is_none()
                    && let Some(dep @ (Dep::File(_) | Dep::Builtin(_))) = self.graph.unit(self.file).dep(it.source.value.as_str())
                {
                    return Ty::Module(dep);
                }
                // `typeof import("node:fs")`, fallback when no dependency edge was recorded.
                if let TSTypeQueryExprName::TSImportType(it) = &q.expr_name
                    && it.qualifier.is_none()
                    && let Some(m) = crate::api::normalise_specifier(it.source.value.as_str())
                {
                    return Ty::Module(Dep::Builtin(m));
                }
                // `typeof ns` for an `import * as ns`.
                if let TSTypeQueryExprName::IdentifierReference(id) = &q.expr_name
                    && let Some(s) = self.sym_of(id)
                    && let Some(dep @ (Dep::File(_) | Dep::Builtin(_))) = self.a.namespaces.get(&s).copied()
                {
                    return Ty::Module(dep);
                }
                // `typeof process`, a module node puts on the global object.
                if let TSTypeQueryExprName::IdentifierReference(id) = &q.expr_name
                    && self.sym_of(id).is_none()
                    && let Some(m) = crate::infer::global_module(id.name.as_str())
                {
                    return Ty::Module(Dep::Builtin(m));
                }
                let TSTypeQueryExprName::IdentifierReference(id) = &q.expr_name else {
                    // `typeof JSON.parse`, which names a signature the table
                    // already has rather than writing it out.
                    // `Parameters<typeof JSON.parse>[1]` is the reviver, and
                    // that is how a program says it takes the same one.
                    // `typeof Internal.missing`, a member of a file the
                    // program imported as a namespace: the export's own
                    // value type, read the way the bare name below is read.
                    // `typeof globalThis.process`: the module node puts on
                    // the global object, under the prefix that says the
                    // global is the one meant.
                    if let TSTypeQueryExprName::QualifiedName(qn) = &q.expr_name
                        && let TSTypeName::IdentifierReference(root) = &qn.left
                        && root.name == "globalThis"
                        && self.sym_of(root).is_none()
                        && let Some(m) = crate::infer::global_module(qn.right.name.as_str())
                    {
                        return Ty::Module(Dep::Builtin(m));
                    }
                    if let TSTypeQueryExprName::QualifiedName(qn) = &q.expr_name
                        && let Some(dep) = self.type_query_module(&qn.left)
                    {
                        let written: Vec<Ty> = match &q.type_arguments {
                            Some(arguments) => arguments.params.iter().map(|t| self.resolve(t)).collect(),
                            None => Vec::new(),
                        };
                        if let Some(t) = self.module_member_query(dep, qn.right.name.as_str(), q.span, written) {
                            return t;
                        }
                    }
                    // `typeof import("node:util").styleText`: the same member,
                    // of a module named where it is asked about rather than
                    // by an `import` of its own.
                    if let TSTypeQueryExprName::TSImportType(it) = &q.expr_name
                        && let Some(TSImportTypeQualifier::Identifier(member)) = &it.qualifier
                    {
                        let spec = it.source.value.as_str();
                        let dep = self
                            .graph
                            .unit(self.file)
                            .dep(spec)
                            .filter(|d| matches!(d, Dep::File(_) | Dep::Builtin(_)))
                            .or_else(|| crate::api::normalise_specifier(spec).map(Dep::Builtin));
                        if let Some(dep) = dep {
                            let written: Vec<Ty> = match &q.type_arguments {
                                Some(arguments) => arguments.params.iter().map(|t| self.resolve(t)).collect(),
                                None => Vec::new(),
                            };
                            if let Some(t) = self.module_member_query(dep, member.name.as_str(), q.span, written) {
                                return t;
                            }
                        }
                    }
                    if let TSTypeQueryExprName::QualifiedName(qn) = &q.expr_name
                        && let Some(left) = self.query_path(&qn.left, q.span)
                    {
                        return self.indexed_access(q.span, &left, &Ty::StrLit(qn.right.name.to_string()));
                    }
                    if let TSTypeQueryExprName::QualifiedName(name) = &q.expr_name {
                        let prefix = dotted(&name.left).unwrap_or_default();
                        self.err(q.span, format!("`typeof {prefix}.{}` needs a resolved namespace or receiver type", name.right.name));
                    } else {
                        self.err(q.span, "this type query does not name a supported value");
                    }
                    return Ty::Error;
                };
                let name = id.name.as_str().to_string();
                let written: Vec<Ty> = match &q.type_arguments {
                    Some(arguments) => arguments.params.iter().map(|t| self.resolve(t)).collect(),
                    None => Vec::new(),
                };
                if let Some(t) = self.query_value(id, q.span, written) {
                    return t;
                }
                // `typeof setTimeout`, a function on the global object, whose
                // type is the line the table declares it with.
                if self.sym_of(id).is_none()
                    && let Some(entry) = crate::api::find("", &name)
                    && !entry.is_property
                {
                    return self.api_query_type_declared(entry, Some(id.node_id()), q.span);
                }
                // `typeof Buffer`, a builtin's static side, which is the
                // namespace reading the name as a value answers.
                if self.sym_of(id).is_none()
                    && let Some(surface) = crate::api::surface_name(&name)
                {
                    return Ty::Module(Dep::Builtin(surface));
                }
                self.err(q.span, format!("`typeof {name}` names nothing this file declares"));
                Ty::Error
            }
            // `readonly` says who may write, not how it is laid out.
            TSType::TSTypeOperatorType(o)
                if o.operator == TSTypeOperatorOperator::Readonly =>
            {
                self.resolve(&o.type_annotation)
            }
            // `unique symbol` is one symbol, known by name: a spelling no
            // identifier and no string a program writes can collide with, the
            // way `@@iterator` and `#private` already are, and one per
            // declaration because that is what `unique` means. `key_literal`
            // reads it off the binding's own type and the layout has a slot
            // at that name; as a value it is a symbol like any other, so
            // `typeof` answers `"symbol"` and `x === k` compares pointers.
            // A `const` initialised from `Symbol.for("s")` takes the
            // registry's name instead, since that is the identity node gives
            // it, which `tc_var_decl` settles.
            TSType::TSTypeOperatorType(o)
                if o.operator == TSTypeOperatorOperator::Unique
                    && matches!(o.type_annotation, TSType::TSSymbolKeyword(_)) =>
            {
                Ty::UniqueSym(format!("@@unique:{}:{}", self.file, o.span.start))
            }
            // `keyof T` is the set of names, which is a set of string literals
            // for a layout and `string` for a record, whose keys are not known
            // until it runs.
            TSType::TSTypeOperatorType(o)
                if o.operator == TSTypeOperatorOperator::Keyof =>
            {
                let mut inner_ann = &o.type_annotation;
                while let TSType::TSParenthesizedType(p) = inner_ann {
                    inner_ann = &p.type_annotation;
                }
                let is_type_param_ref = matches!(
                    inner_ann,
                    TSType::TSTypeReference(r)
                        if r.type_arguments.is_none()
                            && matches!(
                                &r.type_name,
                                TSTypeName::IdentifierReference(id)
                                    if self.type_params.iter().any(|s| s.contains_key(id.name.as_str()))
                            )
                );
                let t = self.resolve(&o.type_annotation);
                if matches!(t, Ty::Indexed { .. }) {
                    let mut members = UnionParts::default();
                    self.collect_member(Ty::Str, &mut members);
                    self.collect_member(Ty::Num, &mut members);
                    let symbols: Vec<_> = self.projection_members(&t).unwrap_or_default().into_iter()
                        .filter_map(|(name, _)| {
                            (name.starts_with("@@") && name != crate::infer::INSTANCE_PROTO_FIELD)
                                .then(|| Ty::UniqueSym(name.to_string()))
                        })
                        .collect();
                    for symbol in symbols { self.collect_member(symbol, &mut members); }
                    return self.assemble_union(o.span, members);
                }
                match t.inner() {
                    t if t.named_shape().is_some() || matches!(t, Ty::Class(_)) => {
                        if let Some(i) = t.named_shape()
                            && (self.interface_pending(i)
                                || self.active_generic_shapes.iter().any(|(_, _, s)| *s == i)
                                || self.deferred_joins.iter().any(|j| j.at == i))
                        {
                            self.base_unfilled = true;
                        } else if let Ty::Class(c) = t
                            && self.class_pending(c)
                        {
                            self.base_unfilled = true;
                        }
                        let mut names: Vec<String> = self.projection_members(t)
                            .unwrap_or_default().into_iter().map(|(name, _)| name.to_string()).collect();
                        names.sort();
                        names.dedup();
                        match names.len() {
                            0 => Ty::Never,
                            1 => Ty::StrLit(names.remove(0)),
                            _ => Ty::StrSet(names),
                        }
                    }
                    Ty::Dict(_) | Ty::Map(..) => Ty::Str,
                    // A tuple's and an array's keys are `number`, every index
                    // as a literal, `"length"`, and the name of every array
                    // method. There is no type here that is all of those, and
                    // answering the indices alone would be wrong where it
                    // matters most: a homomorphic mapped type over a tuple
                    // maps its elements and stays a tuple, and one built from
                    // three field names is a layout instead.
                    Ty::Array(_) | Ty::ArrayMin(..) | Ty::OpenTuple(_)
                        if self.in_type_param_constraint > 0 || self.erased_depth > 0 =>
                    {
                        Ty::Num
                    }
                    other @ (Ty::Tuple(_) | Ty::Array(_) | Ty::TypedArray(_)) => {
                        let shown = self.a.show(other).to_string();
                        self.err(
                            o.span,
                            format!(
                                "`keyof` of `{shown}` is `number`, every index, `length` \
                                 and every array method, which is not one type here; \
                                 `{shown}[number]` is what it holds"
                            ),
                        );
                        Ty::Never
                    }
                    // A construct already refused answers itself, so `keyof`
                    // of one is not a second thing to say about it.
                    Ty::Error => Ty::Error,
                    // `keyof unknown`, `keyof object`, and `keyof {}` are
                    // `never`, which is `tsc`'s own answer: none names a
                    // property. That is what an erased type parameter reaches,
                    // `[K in keyof T]` over one being how a library writes a
                    // mapped type it means to hold nothing.
                    Ty::Unknown
                        if self.erased_depth > 0
                            && self.in_mapped_constraint == 0
                            && is_type_param_ref =>
                    {
                        self.property_key_ty(o.span)
                    }
                    Ty::Unknown | Ty::Never | Ty::Fn(_) => Ty::Never,
                    Ty::Sum(i)
                        if crate::ty::object_members() == self.a.sums[*i as usize].members
                            || crate::ty::non_nullish_members() == self.a.sums[*i as usize].members =>
                    {
                        if self.erased_depth > 0
                            && self.in_mapped_constraint == 0
                            && is_type_param_ref
                        {
                            self.property_key_ty(o.span)
                        } else {
                            Ty::Never
                        }
                    }
                    // `keyof (A | B)` is the keys every member has, which is
                    // `tsc`'s `keyof A & keyof B`: a record's keys are every
                    // string, so beside a layout it is the layout's names.
                    // Hono's `HeaderRecord` is a record of one header, a
                    // record of every named response header and a record of
                    // any string, whose only common key is `Content-Type`.
                    other @ (Ty::Sum(_) | Ty::Union(_)) if let Some(keys) = self.common_keys(other) => match keys {
                        None => Ty::Str,
                        Some(mut names) => match names.len() {
                            0 => Ty::Never,
                            1 => Ty::StrLit(names.remove(0)),
                            _ => Ty::StrSet(names),
                        },
                    },
                    other => {
                        self.err(o.span, format!("`keyof` needs an object, got `{}`", self.a.show(other)));
                        Ty::Error
                    }
                }
            }
            // `T[K]`. A layout answers the field's type, and a set of keys
            // answers the union of what each names, which is what a mapped
            // type over `keyof T` reads.
            TSType::TSIndexedAccessType(ix) => {
                let obj = self.resolve(&ix.object_type);
                let key = self.resolve(&ix.index_type);
                self.indexed_access(ix.span, &obj, &key)
            }
            // A conditional type and a template literal type are the check
            // stage's, decided at the bindings in scope and lowered, with a
            // direct fast-path for `ReadonlyArray`/`Iterable`/`NonEmptyReadonlyArray`
            // and an erased-bound guard when an open generic bound would
            // collapse a conditional to `never`.
            TSType::TSConditionalType(c) => self.resolve_conditional_type(c, t),
            TSType::TSTemplateLiteralType(_) => self.checked_type_node(t),
            // `{ [K in keyof T]: F<T[K]> }`. One field per key, with `K` bound
            // to that key while its type is resolved, so the body may name it.
            TSType::TSMappedType(m) => self.mapped_type(m),
            // `"fulfilled"` and `404` as types. Both are held exactly as the
            // type they are a literal of, so neither costs anything at run
            // time; what they buy is that the set of values is known, which is
            // what makes `100 | 101 | 102` reject `999` the way `tsc` does.
            //
            // Boolean literals retain their value for compatibility and flow
            // analysis. A fractional numeric literal is refused because membership is an equality
            // between doubles and two spellings of the same fraction are not
            // always the same double.
            TSType::TSLiteralType(l) => match &l.literal {
                TSLiteral::StringLiteral(sl) => Ty::StrLit(sl.value.as_str().to_string()),
                TSLiteral::BooleanLiteral(b) => Ty::BoolLit(b.value),
                TSLiteral::NumericLiteral(nl) => match whole(nl.value) {
                    Some(v) => Ty::NumSet(vec![v]),
                    None => {
                        self.err(
                            nl.span,
                            "a numeric literal type here is a whole number: membership \
                             in a set of them is an equality between doubles, and two \
                             spellings of the same fraction are not always the same one",
                        );
                        Ty::Error
                    }
                },
                // `-1` parses as a unary minus over a literal rather than as
                // one, which is the only reason this arm is not the one above.
                TSLiteral::UnaryExpression(ue)
                    if ue.operator == UnaryOperator::UnaryNegation =>
                {
                    match &ue.argument {
                        Expression::NumericLiteral(nl) => match whole(-nl.value) {
                            Some(v) => Ty::NumSet(vec![v]),
                            None => {
                                self.err(
                                    ue.span,
                                    "a numeric literal type here is a whole number",
                                );
                                Ty::Error
                            }
                        },
                        _ => {
                            self.err(ue.span, "this literal type is not supported");
                            Ty::Error
                        }
                    }
                }
                other => {
                    self.err(
                        other.span(),
                        "only a string, boolean or whole-number literal type is \
                         supported here",
                    );
                    Ty::Error
                }
            },
            // `object` says only that a value is not a primitive, which is
            // the cell `unknown` already is with its four primitive tags taken
            // away: an array, a record, and the described box that carries a
            // class, a `Date` or an object literal beside the identity of its
            // type. What releases each of those is reached through that id,
            // which is the question this used to refuse for want of an answer.
            //
            // `unknown` itself is the wrong answer and was tried: it admits a
            // `number`, so `const x: object = 5` compiles where `tsc` rejects
            // it, and accepting a program `tsc` rejects is the one direction
            // the contract forbids.
            TSType::TSObjectKeyword(_) => {
                let ms = crate::ty::object_members();
                Ty::Sum(self.intern_sum(ms))
            }
            TSType::TSUnknownKeyword(_) => Ty::Unknown,
            TSType::TSAnyKeyword(_) => Ty::Any,
            // `A & B`, which is one layout holding both sets of fields: the
            // same merge `interface B extends A` does, and the same rule about
            // a name in both. What it is not is a value that is two types at
            // once, which is what `&` over anything but object types would
            // ask for.
            TSType::TSIntersectionType(i) => {
                // A written `{}` here says "not nullish", which `intersect`
                // reads off the empty layout; on its own it is `unknown`.
                let all: Vec<Ty> = i.types.iter().map(|t| match t {
                    TSType::TSTypeLiteral(l) if l.members.is_empty() => {
                        let empty = self.intern_layout(Vec::new(), LayoutOptions::default());
                        Ty::Shape(empty)
                    }
                    t => self.resolve(t),
                }).collect();
                let spans: Vec<Span> = i.types.iter().map(|t| t.span()).collect();
                self.intersect(all, &spans, i.span)
            }            // `v is string` and `asserts v is string`. What the call answers is
            // a `boolean` and nothing respectively; what it *proves* is read
            // off the same annotation by `predicate_of`, which has the
            // parameter list in hand and so can turn the name into a position.
            TSType::TSTypePredicate(p) => {
                if p.asserts {
                    Ty::Void
                } else {
                    Ty::Bool
                }
            }
            // `import("pkg").Name`, which is how a generated declaration file
            // names a type it did not import at the top: napi-rs writes one for
            // every type that came from another crate's `.d.ts`. The specifier
            // is a dependency the loader recorded, so this is the same lookup
            // `m.Name` does with the file found another way.
            TSType::TSImportType(it) => {
                let Some(q) = &it.qualifier else {
                    self.err(
                        it.span,
                        "`import(\"...\")` with no name after it is the module's own type, \
                         which is not a type a value can have here",
                    );
                    return Ty::Error;
                };
                let TSImportTypeQualifier::Identifier(name) = q else {
                    self.err(it.span, "an `import(\"...\")` type is one name deep here");
                    return Ty::Error;
                };
                let spec = it.source.value.as_str();
                // `import("node:fs").Dirent`, a type a built-in module exports.
                if let Some(m) = crate::api::normalise_specifier(spec) {
                    return match crate::api::builtin_type(m, name.name.as_str()) {
                        Some(t) => t,
                        // A type the module exports under the name every
                        // builtin type is known by, `Dirent` and `Stats`.
                        None => self.type_ref(it.span, it.type_arguments.as_deref(), name.name.as_str(), self.file),
                    };
                }
                let home = match self.dep_of(spec) {
                    Some(Dep::File(f)) => f,
                    Some(Dep::Napi(_, dts)) => dts,
                    _ => {
                        self.err(
                            it.span,
                            format!("`import(\"{spec}\")` names no file this compiler read"),
                        );
                        return Ty::Error;
                    }
                };
                self.type_ref(it.span, it.type_arguments.as_deref(), name.name.as_str(), home)
            }
            TSType::TSInferType(inf) if self.erased_depth > 0 => {
                let name = inf.type_parameter.name.name.as_str();
                if let Some(bound) = self.type_params.iter().rev().find_map(|m| m.get(name)).cloned() {
                    bound
                } else if let Some(c) = &inf.type_parameter.constraint {
                    self.resolve(c)
                } else {
                    Ty::Unknown
                }
            }
            other => {
                self.err(
                    other.span(),
                    format!("{} is outside the supported subset", type_kind(other)),
                );
                Ty::Error
            }
        }
    }

    /// `A & B` once its parts are read, written or lowered from the check
    /// stage: one rule for what an intersection is held as.
    pub(super) fn intersect(&mut self, all: Vec<Ty>, spans: &[Span], span: Span) -> Ty {
        if all.contains(&Ty::Never) { return Ty::Never; }
        if all.contains(&Ty::Any) { return Ty::Any; }
        // `{}` in an intersection says the value is not null and
        // nothing else, so it joins no field to a layout and narrows
        // no primitive. `type CustomHeader = string & {}` is what a
        // library writes to keep a union of literals suggesting them
        // while still accepting any string, and Hono's headers are
        // that; without this it read as `&` over a string.
        //
        // An empty shape with a name is not this: it may be an
        // interface whose body has not been read yet, and dropping
        // that would answer before the answer exists.
        //
        // `unknown` joins nothing for the same reason one level up:
        // it is the top of the lattice, so `unknown & T` is `T` and
        // `tsc` writes exactly that.
        let empty = |me: &Self, t: &Ty| match t {
            Ty::Shape(i) => {
                let sh = &me.a.shapes[*i as usize];
                sh.name.is_none() && sh.fields.is_empty()
            }
            _ => false,
        };
        // `object` beside a type that holds objects says the same and no
        // more: `Task["stream"] & object` is the stream without the
        // `undefined` its property admits. Beside a primitive it is `never`,
        // which the parts below still answer by having nothing in common.
        let object = Ty::Sum(self.intern_sum(crate::ty::object_members()));
        let only_objects = |t: &Ty| matches!(
            t.inner(),
            Ty::Shape(_) | Ty::Iface(_) | Ty::Class(_) | Ty::Union(_) | Ty::Array(_) | Ty::Tuple(_) | Ty::Dict(_) | Ty::Fn(_)
        );
        let beside_objects = all.contains(&object) && all.iter().any(|ty| *ty != object && only_objects(ty));
        let excludes_nullish = beside_objects || all.iter().any(|ty| empty(self, ty));
        let kept: Vec<usize> = (0..all.len())
            .filter(|k| all[*k] != Ty::Unknown && !empty(self, &all[*k]) && !(beside_objects && all[*k] == object)).collect();
        if kept.is_empty() {
            return if excludes_nullish { self.non_nullable(span, Ty::Unknown) } else { Ty::Unknown };
        }
        let parts: Vec<Ty> = kept.iter().map(|k| {
            let ty = all[*k].clone();
            if excludes_nullish { self.non_nullable(span, ty) } else { ty }
        }).collect();
        if parts.len() == 1 { return parts[0].clone(); }
        // Narrowing `ArrayBuffer` via `instanceof Uint8Array` produces
        // `ArrayBuffer & Uint8Array` in `crates/checker`; the typed-array view
        // is the runtime value on that branch.
        if let Some(ta) = parts.iter().find(|p| matches!(p.inner(), Ty::TypedArray(_)))
            && parts.iter().all(|p| matches!(p.inner(), Ty::ArrayBuffer | Ty::SharedArrayBuffer | Ty::TypedArray(_)))
        {
            return ta.clone();
        }
        // Intersecting arrays and non-empty array tuples (`T[] & [T, ...T[]]`,
        // `unknown[] & [T, ...T[]]`, or `[T, ...T[]] & [T, T, ...T[]]`) keeps
        // the narrower element type and the maximum required length.
        if parts.iter().all(|p| !p.is_opt() && matches!(p.inner(), Ty::Array(_))) {
            let mut min_len = 0usize;
            let mut elem: Option<Ty> = None;
            let mut ok = true;
            for p in &parts {
                min_len = min_len.max(p.minimum_len());
                let Ty::Array(e) = p.inner() else { unreachable!() };
                match &elem {
                    None => elem = Some((**e).clone()),
                    Some(cur) if *cur == **e => {}
                    Some(cur) if matches!(cur.inner(), Ty::Any | Ty::Unknown) => {
                        elem = Some((**e).clone());
                    }
                    Some(_) if matches!(e.inner(), Ty::Any | Ty::Unknown) => {}
                    _ => {
                        ok = false;
                        break;
                    }
                }
            }
            if ok && let Some(e) = elem {
                let arr = Ty::Array(Arc::new(e));
                return if min_len > 0 { Ty::ArrayMin(Arc::new(arr), min_len) } else { arr };
            }
        }
        let written: Vec<Span> = kept.iter().map(|k| spans[*k]).collect();
        if let Some(intersection) = parts.iter().skip(1)
            .try_fold(parts[0].clone(), |left, right| left.intersect_primitive(right))
        {
            return intersection;
        }
        // Distribute `A & (B | C)` -> `(A & B) | (A & C)` when one arm is a
        // union/sum of object/shape/class/iface layouts (e.g.
        // `ShaderWithGroupsDescriptor & (GlShaderWith | GpuShaderWith)`).
        if let Some((ui, expanded)) = parts.iter().enumerate().find_map(|(idx, p)| {
            if p.is_opt() {
                return None;
            }
            let ms: Vec<Ty> = match p {
                Ty::Sum(sid) => {
                    let s = self.a.sums.get(*sid as usize)?;
                    if s.members.len() > 16
                        || s.members.is_empty()
                        || crate::api::object::open_object(&s.members)
                    {
                        return None;
                    }
                    s.members.clone()
                }
                Ty::Union(uid) => {
                    let u = self.a.unions.get(*uid as usize)?;
                    if u.members.len() > 16 || u.members.is_empty() {
                        return None;
                    }
                    u.members.iter().map(|(_, owner)| self.a.member_ty(owner)).collect()
                }
                _ => return None,
            };
            ms.iter()
                .all(|m| matches!(m.inner(), Ty::Shape(_) | Ty::Iface(_) | Ty::Class(_) | Ty::Union(_) | Ty::Dict(_)))
                .then_some((idx, ms))
        }) {
            let mut out = UnionParts::default();
            for member in expanded {
                let mut sub = parts.clone();
                sub[ui] = member;
                let part = self.intersect(sub, &written, span);
                if part != Ty::Never {
                    self.collect_member(part, &mut out);
                }
            }
            return self.assemble_union(span, out);
        }
        // One part that is not a layout, beside layouts that hold no
        // fields, is that part. `ContextVariableMap & Record<string,
        // unknown>` is the shape, where the interface is empty and
        // declared so that a program can augment it: `tsc` answers the
        // record, and every field this could have merged in is one the
        // empty side does not have.
        //
        // Only where a part is not a layout, which is the case this is
        // an error in today. A named empty shape is otherwise kept,
        // because it may be an interface this pass has not read the
        // body of, and answering early there would answer wrongly for
        // a program that works.
        let mut outsiders =
            parts.iter().filter(|p| !matches!(p.inner(), Ty::Shape(_)));
        if let (Some(one), None) = (outsiders.next(), outsiders.next()) {
            let one = one.clone();
            let rest_empty = parts.iter().all(|p| match p.inner() {
                Ty::Shape(i) => self.a.shapes[*i as usize].fields.is_empty(),
                _ => true,
            });
            if rest_empty {
                return one;
            }
            // A primitive beside layouts is the primitive: `bigint &
            // Brand<"Size">` is how Effect brands one, and the field
            // the brand declares is never in the value, which is a
            // number at run time and nothing else. A property hung on
            // a primitive is then refused where it is read, by name,
            // rather than the type it was read through.
            //
            // A value the runtime lays out is the same, a program having
            // no way to hang a property on one here: `Response &
            // TypedResponse<T>` is how Hono says what a response carries,
            // to the types alone, and no response holds those fields.
            //
            // A string is the exception where the program makes `String`
            // objects: one of those holds the fields, so what they are is
            // the record such an object's properties are written to.
            if self.a.string_objects && matches!(one.inner(), Ty::Str | Ty::StrLit(_) | Ty::StrSet(_)) {
                let layouts: Vec<u32> = parts.iter().filter_map(|p| match p.inner() {
                    Ty::Shape(i) => Some(*i),
                    _ => None,
                }).collect();
                for layout in layouts {
                    self.note_string_props(layout, span);
                }
            }
            if matches!(
                one.inner(),
                Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) | Ty::Num | Ty::NumSet(_)
                    | Ty::Bool | Ty::BoolLit(_) | Ty::BigInt | Ty::Symbol
            ) || crate::ty::builtin(one.inner()).is_some()
            {
                return one;
            }
        }
        // `{ a } & (B | C)` is `({ a } & B) | ({ a } & C)`, which is
        // TypeScript's own rule and the shape every AST declaration
        // reaches for: `FormalParameter` is `{ decorators? }` joined
        // to a union of four patterns. Without the distribution the
        // union is refused for not being a layout, which is true of
        // the union and false of every member of it.
        self.join_distributed(&parts, &written, span)
    }

    /// The fields of a layout a `string & L` names, added to the record every
    /// `String` object's properties live in: each optional, since a primitive
    /// and an object nothing was written to hold none. A name declared again
    /// at another type takes both, until the record is fixed by a read or a
    /// write, after which it is refused by name.
    fn note_string_props(&mut self, layout: u32, span: Span) {
        let fields = self.a.shapes[layout as usize].fields.clone();
        for f in fields {
            let ty = f.ty.clone().opt_with(Nullish::UNDEF);
            match self.string_prop_fields.iter().position(|g| g.name == f.name) {
                Some(at) if self.string_prop_fields[at].ty == ty => {}
                Some(at) if self.a.string_props.is_none() => {
                    let mut parts = UnionParts::default();
                    self.collect_member(self.string_prop_fields[at].ty.clone(), &mut parts);
                    self.collect_member(ty, &mut parts);
                    self.string_prop_fields[at].ty = self.assemble_union(span, parts);
                }
                None if self.a.string_props.is_none() => {
                    self.string_prop_fields.push(Field { optional: true, name: f.name, ty, repr: Repr::F64 });
                }
                _ => self.err(
                    span,
                    format!(
                        "`{}` is a property of a `string & ...` declared after one was read or written, \
                         and the record a `String` object's properties live in is already laid out",
                        f.name
                    ),
                ),
            }
        }
    }

    /// What a property a `string & L` declares holds, read off the record,
    /// which this fixes.
    pub(super) fn string_prop(&mut self, name: &str) -> Option<Ty> {
        if !self.a.string_objects {
            return None;
        }
        let field = self.string_prop_fields.iter().find(|f| f.name == name)?.clone();
        self.string_props_layout();
        Some(field.ty)
    }

    pub(super) fn string_props_layout(&mut self) -> u32 {
        if let Some(i) = self.a.string_props {
            return i;
        }
        // Spelled, so it prints in the order the brands declare their fields,
        // which is the order a program writes them in.
        let i = self.intern_spelled(self.string_prop_fields.clone());
        self.a.string_props = Some(i);
        i
    }

    /// `&` over parts one of which may be a union, distributed: `{ a } & (B
    /// | C)` is `({ a } & B) | ({ a } & C)`, which is TypeScript's own rule
    /// and the shape every AST declaration reaches for. Recursive, because
    /// a member may be a union itself: `Issue & { input }` where `Issue` is
    /// a union whose members include one.
    fn join_distributed(&mut self, parts: &[Ty], written: &[Span], span: Span) -> Ty {
        // A record of anything beside a layout, `Record<string, unknown> & {
        // pnpm?: P }`, is the same shape as a class beside a record: what
        // the layout names is read as it declares, and any other name is
        // one of the record's.
        let opened = parts.iter().any(|part| matches!(part, Ty::Dict(value) if matches!(**value, Ty::Unknown | Ty::Any)))
            && parts.iter().any(|part| matches!(part, Ty::Shape(_) | Ty::Iface(_)));
        if parts.iter().any(|part| matches!(part, Ty::Indexed { .. }))
            || (parts.iter().any(|part| matches!(part, Ty::Class(_)))
                && parts.iter().any(|part| matches!(part, Ty::Dict(_))))
            || opened
        {
            let mut objects = Vec::new();
            let mut object_syntax = Vec::new();
            let mut indexes = Vec::new();
            let mut index_syntax = Vec::new();
            for (part, syntax) in parts.iter().zip(written) {
                match part {
                    Ty::Indexed { object, value } => {
                        objects.push((**object).clone());
                        object_syntax.push(*syntax);
                        indexes.push(Ty::Dict(Arc::clone(value)));
                        index_syntax.push(*syntax);
                    }
                    Ty::Dict(_) => {
                        indexes.push(part.clone());
                        index_syntax.push(*syntax);
                    }
                    _ => {
                        objects.push(part.clone());
                        object_syntax.push(*syntax);
                    }
                }
            }
            let object = self.join_distributed(&objects, &object_syntax, span);
            let Ty::Dict(value) = self.join_shapes(&indexes, &index_syntax, span) else { return Ty::Error };
            return Ty::Indexed { object: Arc::new(object), value };
        }
        // An intersection of the same type keeps that type's representation,
        // including class identity and private members. Apply this before
        // distribution and again for each distributed branch.
        if let Some(first) = parts.first()
            && parts.iter().all(|part| part == first)
        {
            return first.clone();
        }
        if let Some(part) = parts.iter().find(|part| {
            let Ty::Class(class) = part else { return false };
            parts.iter().all(|other| match other {
                Ty::Class(base) => Self::derives_from(&self.a, class, base),
                Ty::Shape(shape) | Ty::Iface(shape) => {
                    let info = &self.a.shapes[*shape as usize];
                    !info.fields.is_empty() && info.brands.is_empty() && !info.null_proto
                        && info.fields.iter().all(|field| {
                            if self.a.data_member(part, &field.name).as_ref() == Some(&field.ty) {
                                return true;
                            }
                            let Ty::Fn(want) = &field.ty else { return false };
                            let Some(got) = self.a.bound_method(part, &field.name) else { return false };
                            let mut want = (**want).clone();
                            if want.this_param.as_deref() == Some(&Ty::Unknown) {
                                want.this_param = None;
                            }
                            // Bivariant assignment does not prove an intersection redundant.
                            got == want && got.min_args == want.min_args && got.overloads == want.overloads
                                && got.any == want.any && got.this_param == want.this_param
                        })
                }
                _ => false,
            })
        }) {
            return part.clone();
        }
        let union_at = parts.iter().position(|p| matches!(p.inner(), Ty::Sum(_) | Ty::Union(_)));
        let Some(at) = union_at else {
            // Primitives meet as sets of values: `keyof Events & string` is the
            // names that are strings, and `string & symbol` is nothing.
            if let Some((first, rest)) = parts.split_first()
                && let Some(met) = rest.iter().try_fold(first.clone(), |met, part| met.intersect_primitive(part))
            {
                return met;
            }
            return self.join_shapes(parts, written, span);
        };
        let members = match parts[at].inner() {
            Ty::Sum(i) => self.a.sums[*i as usize].members.clone(),
            // A tagged union's members are shapes named by their tag, which
            // is the index each `(tag, shape)` carries.
            Ty::Union(i) => self.a.unions[*i as usize]
                .members
                .clone()
                .iter()
                .map(|(_, o)| self.a.member_ty(o))
                .collect(),
            _ => Vec::new(),
        };
        let mut u = UnionParts::default();
        for m in members {
            let mut with = parts.to_vec();
            with[at] = m;
            let joined = self.join_distributed(&with, written, span);
            if joined == Ty::Error {
                return Ty::Error;
            }
            self.collect_member(joined, &mut u);
        }
        self.assemble_union(span, u)
    }

    /// Every field of every layout in an intersection, in one layout.
    ///
    /// Split out of the `&` arm because the distribution over a union calls it
    /// once per member: the union itself is not a layout and each of its
    /// members is, which is the whole of what `(A | B) & C` means.
    fn join_shapes(&mut self, parts: &[Ty], written: &[Span], span: Span) -> Ty {
        if parts.iter().any(|p| matches!(p.inner(), Ty::Shape(i) | Ty::Iface(i) if self.interface_pending(*i))) {
            let at = self.a.shapes.len() as u32;
            self.a.shapes.push(Shape::default());
            self.deferred_joins.push(crate::infer::DeferredJoin {
                at,
                parts: parts.to_vec(),
                written: written.to_vec(),
                span,
                file: self.file,
                mapped: None,
            });
            return Ty::Shape(at);
        }
        let mut fields: Vec<Field> = Vec::new();
        let mut signatures = Vec::new();
        // The index signatures among the parts, and how many parts named their
        // keys. Read after the loop, because a join of nothing but index
        // signatures is one and a join with a layout in it is the layout.
        let mut indexed: Vec<Ty> = Vec::new();
        // Every brand a part carries, which the join carries too: a value of
        // `A & B` is a value of both, so it has to satisfy what either asks.
        let mut brands: Vec<Ty> = Vec::new();
        let mut named = 0usize;
        // The layouts that contributed a name, so a join that is one of them
        // can answer that one rather than a copy of it under a fresh index.
        let mut contributors: Vec<u32> = Vec::new();
        let mut force_iface = false;
        // A class joined with object types it already has every member of,
        // `AnyOf & { readonly input: unknown }` where `AnyOf` declares
        // `input`: a predicate's narrowing, which adds no member and so no
        // layout. The values are the class's.
        let classes: Vec<&String> = parts.iter().filter_map(|p| match p.inner() {
            Ty::Class(c) => Some(c),
            _ => None,
        }).collect();
        if let [class] = classes.as_slice() {
            let held = Ty::Class((*class).clone());
            // Through the bases as well: what a class inherits is not merged
            // into it until every class is defined, and this is read before.
            let member = |name: &str| -> Option<Ty> {
                let mut at = Some((*class).clone());
                while let Some(c) = at {
                    if let Some(t) = self.a.data_member(&Ty::Class(c.clone()), name) {
                        return Some(t);
                    }
                    at = self.a.classes.get(&c).and_then(|ci| ci.base.clone());
                }
                None
            };
            let covered = parts.iter().all(|p| match p.inner() {
                Ty::Class(_) => true,
                Ty::Shape(i) | Ty::Iface(i) => self.a.shapes[*i as usize].fields.iter()
                    .all(|f| member(&f.name).is_some_and(|t| self.compatible(&t, &f.ty) || self.compatible(&f.ty, &t))),
                _ => false,
            });
            if covered {
                return held;
            }
        }
        for (p, t) in parts.iter().zip(written) {
            let idx = match p.inner() {
                // A view (or a named interface carrying methods, even when
                // expanded out of a discriminated union such as `Exit & { [args] }`)
                // stays a zero-copy view across intersections rather than
                // demoting to a copy-by-value shape layout.
                Ty::Iface(idx) => {
                    force_iface = true;
                    *idx
                }
                Ty::Shape(idx) => *idx,
                // An index signature says the keys are not known and a layout
                // beside it says which of them are, and a type here is one or
                // the other. The layout is what the join answers: a key only
                // the index signature would have typed is then answered by
                // name, which is a refusal rather than a wrong answer, and a
                // value carrying a key the layout has not got is already
                // refused where it is written. `Simplify<{ _tag: T } & Fields>`
                // is how Effect describes every tagged struct and it stopped
                // there, twenty-one sites counting what cascaded off it.
                Ty::Dict(value) => {
                    indexed.push((**value).clone());
                    continue;
                }
                Ty::Fn(signature) => {
                    // Members describe the same closure value, not another
                    // call entry. Merge them with ordinary object members,
                    // and combine only the headers into the overload set.
                    let mut header = (**signature).clone();
                    header.properties = None;
                    signatures.push(header);
                    let Some(idx) = signature.properties else { continue };
                    idx
                }
                Ty::Class(class) => {
                    // Intersecting a class with an extra structural contract
                    // (`Batcher & { _updateMaxTextures(n: number): void }`) builds
                    // a structural interface view combining the class's public
                    // fields, getters, and methods with the extra members.
                    if let Some(info) = self.a.classes.get(class).cloned()
                        && (!info.fields.is_empty()
                            || !info.methods.is_empty()
                            || !info.getters.is_empty()
                            || info.has_ctor)
                    {
                        let mut cfields: Vec<Field> = Vec::new();
                        let mut cur = Some(class.clone());
                        let mut depth = 0;
                        while let Some(cname) = cur {
                            if depth > 64 { break; }
                            depth += 1;
                            let Some(ci) = self.a.classes.get(&cname) else { break };
                            for f in &ci.fields {
                                if !f.name.starts_with('#') && !cfields.iter().any(|x| x.name == f.name) {
                                    cfields.push(f.clone());
                                }
                            }
                            for (gname, gsig) in &ci.getters {
                                if !gname.starts_with('#') && !cfields.iter().any(|x| x.name == *gname) {
                                    cfields.push(Field {
                                        optional: false,
                                        name: gname.clone(),
                                        ty: gsig.ret.clone(),
                                        repr: gsig.ret_repr,
                                    });
                                }
                            }
                            for (mname, msig) in &ci.methods {
                                if !mname.starts_with('#') && !cfields.iter().any(|x| x.name == *mname) {
                                    cfields.push(Field {
                                        optional: false,
                                        name: mname.clone(),
                                        ty: Ty::Fn(Arc::new(msig.as_value())),
                                        repr: Repr::F64,
                                    });
                                }
                            }
                            cur = ci.base.clone();
                        }
                        force_iface = true;
                        self.intern_spelled(cfields)
                    } else {
                        let joined = parts.iter().map(|part| self.a.show(part).to_string()).collect::<Vec<_>>().join(" & ");
                        self.err(*t, format!("`&` joins object types; `{joined}` needs an intersection view that preserves class `{class}`"));
                        return Ty::Error;
                    }
                }
                // What has no representation is refused where a value would
                // need one, and an alias read only to check it holds none:
                // Hono's `StringBuffer & { callbacks }` is declared beside
                // code that never builds one.
                _ if self.reading_unused_alias => return Ty::Error,
                _ => {
                    self.err(*t, format!("`&` joins object types, and `{p}` is not one"));
                    return Ty::Error;
                }
            };
            named += 1;
            let from = self.a.shapes[idx as usize].clone();
            brands.extend(from.brands.iter().cloned());
            // Only a part that brings a name of its own. A brand's layout is
            // empty, so it is not what the join could be answering.
            if !from.fields.is_empty() && !contributors.contains(&idx) {
                contributors.push(idx);
            }
            // In the order the shape enumerates rather than the order it lays
            // out, because that is what the result enumerates in and
            // `intern_shape` reads the order it is given.
            for name in &from.keys {
                let Some((_, f)) = from.field(name) else { continue };
                let f = f.clone();
                if let Some(own) = fields.iter_mut().find(|own| own.name == f.name) {
                    own.optional &= f.optional;
                }
                // A name on both sides takes the narrower of the two, which is
                // what the intersection of the two types is. `@oxc-project/types`
                // is where that stopped being pedantry: `decorators?: []` on one
                // side and `decorators?: Array<Decorator>` on the other is the
                // empty tuple, every `[]` being an array of them.
                match fields.iter().position(|own| own.name == f.name) {
                    Some(k) if fields[k].ty == f.ty => {}
                    // `T & unknown` is `T`, and that is a rule about the two
                    // types rather than about a value of one sitting in a
                    // slot of the other: an array of layouts does not cross
                    // into an `unknown` cell, and it need not, because the
                    // join's field is the array. Effect's `Constraint`
                    // declares `"~type.parameters": any` under every schema
                    // that says which parameters it has.
                    Some(k) if fields[k].ty == Ty::Unknown => {
                        fields[k].ty = f.ty.clone();
                        fields[k].repr = f.repr;
                    }
                    Some(_) if f.ty == Ty::Unknown => {}
                    Some(k) => {
                        // When intersecting a nullable/optional field with a
                        // non-nullish type (or two optional fields with
                        // differing nullish flags), `undefined & NonNull = never`
                        // and `null & NonNull = never`, so only nullish flags
                        // present on both sides survive.
                        let own = fields[k].ty.clone();
                        let strip_opt = |ty: &Ty, other: &Ty| -> Option<Ty> {
                            let Ty::Opt(inner, n1) = ty else { return None };
                            if matches!(other, Ty::Unknown | Ty::Any | Ty::Null | Ty::Undef) {
                                return None;
                            }
                            let n = match other {
                                Ty::Opt(_, n2) => Nullish {
                                    null: n1.null && n2.null,
                                    undef: n1.undef && n2.undef,
                                },
                                _ => Nullish { null: false, undef: false },
                            };
                            Some(if n.null || n.undef {
                                (**inner).clone().opt_with(n)
                            } else {
                                (**inner).clone()
                            })
                        };
                        let preserve_optional_params = |chosen: Ty, other: &Ty| -> Ty {
                            let merge = |c: &crate::ty::FnTy, o: &crate::ty::FnTy| -> Option<Ty> {
                                if !c.rest
                                    && !o.rest
                                    && o.min_args <= c.params.len()
                                    && c.params.len() < o.params.len()
                                {
                                    let mut merged = c.clone();
                                    merged.params.extend_from_slice(&o.params[c.params.len()..]);
                                    Some(Ty::Fn(Arc::new(merged)))
                                } else {
                                    None
                                }
                            };
                            match (&chosen, other) {
                                (Ty::Fn(c), Ty::Fn(o)) => merge(c, o).unwrap_or(chosen),
                                (Ty::Opt(ci, n), Ty::Opt(oi, _)) => match (&**ci, &**oi) {
                                    (Ty::Fn(c), Ty::Fn(o)) => {
                                        let n = *n;
                                        merge(c, o).map_or(chosen, |t| t.opt_with(n))
                                    }
                                    _ => chosen,
                                },
                                _ => chosen,
                            }
                        };
                        let lhs = strip_opt(&own, &f.ty).unwrap_or_else(|| own.clone());
                        let rhs = strip_opt(&f.ty, &own).unwrap_or_else(|| f.ty.clone());
                        if lhs == rhs {
                            fields[k].ty = lhs;
                            if !fields[k].ty.is_opt() {
                                fields[k].repr = f.repr;
                            }
                        } else if narrower(&rhs, &lhs) || self.compatible_strict(&rhs, &lhs) {
                            fields[k].ty = preserve_optional_params(rhs, &lhs);
                            fields[k].repr = f.repr;
                        } else if narrower(&lhs, &rhs) || self.compatible_strict(&lhs, &rhs) {
                            fields[k].ty = preserve_optional_params(lhs, &rhs);
                        } else {
                            self.err(
                                *t,
                                format!(
                                    "`{}` is `{}` on one side of the `&` and `{}` on the \
                                     other, and neither is the other",
                                    f.name, own, f.ty
                                ),
                            );
                        }
                    }
                    None => fields.push(f),
                }
            }
        }
        if named == 0 && !indexed.is_empty() && signatures.is_empty() {
            // Nothing named a key, so there is no layout to answer and the
            // join is the index signature it is made of.
            let mut value = indexed[0].clone();
            for other in &indexed[1..] {
                if narrower(other, &value) {
                    value = other.clone();
                } else if !narrower(&value, other)
                    && !self.compatible_strict(other, &value)
                    && !(matches!(value.inner(), Ty::Dict(_))
                        && matches!(other.inner(), Ty::Shape(_) | Ty::Iface(_))
                        && self.extends_structural(other, &value))
                {
                    self.err(
                        span,
                        format!(
                            "these index signatures answer `{value}` and `{other}`, and \
                             neither is the other, so a read through one has two types"
                        ),
                    );
                    return Ty::Error;
                }
            }
            return Ty::Dict(Arc::new(value));
        }
        // A record of anything beside named members is an object read both
        // ways, by a name it declares and by whatever key the run has:
        // `Record<string, unknown> & { pnpm?: ... }` is how a program asks
        // an object it was handed what else it holds. Every member is a
        // value the index signature already admits, so the two agree, and
        // the join is the layout with that signature over it, which is a
        // view of whatever object goes in.
        if named > 0
            && signatures.is_empty()
            && brands.is_empty()
            && !fields.is_empty()
            && !indexed.is_empty()
            && indexed.iter().all(|value| matches!(value.inner(), Ty::Unknown | Ty::Any))
        {
            let options = LayoutOptions { index_value: Some(Ty::Unknown), spelled: true, ..Default::default() };
            let joined = self.intern_layout(fields, options);
            self.propagate_this_origins(joined, &contributors);
            return self.a.shape_ty(joined);
        }
        if !signatures.is_empty() {
            let construct = signatures[0].construct;
            if signatures.iter().any(|signature| signature.construct != construct) {
                self.err(span, "an intersection of call and construct signatures needs two runtime entries");
                return Ty::Error;
            }
            let abstract_construct = signatures.iter().all(|signature| signature.abstract_construct);
            let signature = if signatures.windows(2).all(|pair| pair[0] == pair[1]) {
                signatures.pop()
            } else {
                self.widest_signature(signatures)
            };
            let Some(mut signature) = signature else {
                self.err(span, "`&` over these function types has no one entry a closure can hold; a rest parameter among them has no arity to widen to");
                return Ty::Error;
            };
            signature.construct = construct;
            signature.abstract_construct = abstract_construct;
            if !fields.is_empty() { signature.properties = Some(self.intern_shape(fields)); }
            return Ty::Fn(Arc::new(signature));
        }
        let brands = merge_brands(brands, Vec::new());
        if fields.is_empty() {
            if !brands.is_empty() {
                return Ty::Shape(self.intern_branded(fields, false, brands));
            }
            self.err(span, "`&` with nothing on either side has no layout");
            return Ty::Error;
        }
        // A join every name of which came from one layout *is* that layout, and
        // answering it keeps the offsets it already has. `Brand<T> & Defect` is
        // the case: a brand contributes no name, so the join is `Defect`, and
        // interning a copy instead gave the members back in the canonical
        // order rather than the one the base laid them out in, which is what
        // stopped the copy being assignable to `Defect`'s own base.
        //
        // Unless the brands differ, which is that same example: the join asks
        // for what `Brand<T>` asks for and `Defect` alone does not, so it is a
        // layout of its own, and one that begins the way `Defect` does.
        if let [only] = contributors[..]
            && self.a.shapes[only as usize].fields.len() == fields.len()
            // By name rather than in order: the join reads each part in the
            // order it enumerates and the layout is in the order it lays out,
            // and having the same names with the same types is what makes the
            // two the same layout.
            && fields.iter().all(|f| {
                self.a.shapes[only as usize]
                    .field(&f.name)
                    .is_some_and(|(_, own)| own.ty == f.ty && own.repr == f.repr)
            })
        {
            let own = &self.a.shapes[only as usize];
            if own.brands == brands {
                if force_iface {
                    self.viewed.borrow_mut().insert(only);
                    return Ty::Iface(only);
                }
                return Ty::Shape(only);
            }
            let (fields, iface) = (own.fields.clone(), own.iface || force_iface);
            let res = self.intern_ordered(fields, iface, brands);
            self.propagate_this_origins(res, &contributors);
            if force_iface {
                self.viewed.borrow_mut().insert(res);
                return Ty::Iface(res);
            }
            return Ty::Shape(res);
        }
        if force_iface {
            let res = self.intern_branded(fields, true, brands);
            self.viewed.borrow_mut().insert(res);
            self.propagate_this_origins(res, &contributors);
            return Ty::Iface(res);
        }
        let res = self.intern_branded(fields, false, brands);
        self.propagate_this_origins(res, &contributors);
        Ty::Shape(res)
    }

    /// What a `true` from this function proves, where its return type says so.
    ///
    /// The name in the annotation is resolved against the parameter list here
    /// and travels as a position, so nothing downstream has to match names
    /// again: a call site has arguments in order and no names at all.
    pub(super) fn predicate_of(
        &mut self,
        ret: Option<&'a TSTypeAnnotation<'a>>,
        params: &'a FormalParameters<'a>,
    ) -> Option<crate::infer::Predicate> {
        self.predicate_type(ret.map(|ret| &ret.type_annotation), params)
    }

    pub(super) fn predicate_type(
        &mut self,
        ret: Option<&'a TSType<'a>>,
        params: &'a FormalParameters<'a>,
    ) -> Option<crate::infer::Predicate> {
        let TSType::TSTypePredicate(p) = ret? else { return None };
        // `this is T` proves something about the receiver, which a method has
        // and a function does not. The narrowing is the same one a parameter
        // guard makes, applied to the object the call was made on.
        let TSTypePredicateName::Identifier(id) = &p.parameter_name else {
            let bare = p.type_annotation.is_none();
            let ty = match &p.type_annotation {
                Some(a) => self.resolve(&a.type_annotation),
                None => Ty::Unknown,
            };
            return Some(crate::infer::Predicate {
                param: 0,
                ty,
                asserts: p.asserts,
                bare,
                on_this: true,
            });
        };
        let at = params.items.iter().position(|it| match &it.pattern {
            BindingPattern::BindingIdentifier(b) => b.name == id.name,
            _ => false,
        });
        let Some(at) = at else {
            self.err(
                p.span,
                format!("`{}` is not a parameter of this function", id.name),
            );
            return None;
        };
        // `asserts v` with no type is a plain assertion that the value is
        // there, which is `v != null` and is what that narrows to.
        let bare = p.type_annotation.is_none();
        let ty = match &p.type_annotation {
            Some(a) => self.resolve(&a.type_annotation),
            None => Ty::Unknown,
        };
        Some(crate::infer::Predicate { param: at, ty, asserts: p.asserts, bare, on_this: false })
    }

    /// A parameter's default, typed.
    ///
    /// The flag is what tells the identifier read that a global it names is
    /// being captured. A default runs inside the callee, so a module-level
    /// `const SIZE = 16` that `f(n = SIZE)` reads has to be a module global
    /// and not a slot in `main`'s frame -- otherwise the function has no way
    /// to reach it and the MIR builder says so. Signatures are resolved before
    /// any body is walked, so `cur_fn` is not set here and cannot stand in.
    pub(super) fn in_body_elsewhere(&mut self, e: &'a Expression<'a>, hint: Option<&Ty>) -> Ty {
        let was = std::mem::replace(&mut self.runs_elsewhere, true);
        let t = self.tc_expr(e, hint);
        self.runs_elsewhere = was;
        t
    }

    /// The type of a function expression that writes its own signature down.
    ///
    /// A class property holding an arrow is how TypeScript writes a method
    /// that keeps its receiver, and half of Hono's `Context` is that shape.
    /// The comment beside `literal_ty` is why an arbitrary initialiser cannot
    /// be typed here: this pass runs before the one that types a body. A
    /// function whose parameters and result are all annotated needs no body
    /// read, so it is not an arbitrary initialiser at all; it is a signature
    /// written in the other syntax, and `TSFunctionType` above resolves the
    /// same three things from the same three places.
    ///
    /// Missing annotations still require body inference. Generic parameters
    /// use the same declaration scope and call metadata as function types.
    fn self_describing_fn(&mut self, e: &'a Expression<'a>) -> Option<Ty> {
        let (params, ret, generic) = match e {
            Expression::ArrowFunctionExpression(a) => {
                (&a.params, &a.return_type, a.type_parameters.as_deref())
            }
            Expression::FunctionExpression(f) => {
                (&f.params, &f.return_type, f.type_parameters.as_deref())
            }
            _ => return None,
        };
        // A rest parameter is declined rather than read. A call through a
        // class field does not pack one, and `all()` on a field holding
        // `(...xs: number[]) => number` segfaults whether the field is
        // annotated or read from here. Reading it would widen that to a shape
        // the program never spelled; the refusal is what the field message
        // already says.
        if params.rest.is_some() {
            return None;
        }
        let ret = ret.as_ref()?;
        let mut sig = self.in_own_type_params(generic, |me| {
            let mut missing = Vec::new();
            let mut ps = me.param_types_where(params, &mut missing);
            if !missing.is_empty() || ps.contains(&PENDING) {
                return None;
            }
            // A default makes the parameter absent-able in the ABI, because that
            // is what the caller pads with and what the body tests before
            // replacing it. `tc_lambda` writes the same thing for the same reason,
            // and the two have to agree or the caller pads a slot the callee reads
            // as a number: `add(1)` over `(a: number, b: number = 10)` answered
            // `1` where node answers `11`.
            for (i, p) in params.items.iter().enumerate() {
                if p.initializer.is_some()
                    && let Some(t) = ps.get_mut(i)
                {
                    *t = t.clone().opt_with(crate::ty::Nullish::UNDEF);
                }
            }
            let ret = me.resolve(&ret.type_annotation);
            let min = required_args(params);
            Some(crate::ty::FnTy::with_rest(ps, ret, min, false))
        })?;
        self.attach_generic_signature(&mut sig, generic, params, Some(&ret.type_annotation));
        Some(Ty::Fn(Arc::new(sig)))
    }

    pub(super) fn param_types(&mut self, params: &'a FormalParameters<'a>) -> Vec<Ty> {
        let mut missing = Vec::new();
        let mut out = self.param_types_where(params, &mut missing);
        for (i, span, is_rest) in missing {
            if is_rest {
                self.err(span, "a rest parameter needs a type annotation");
                out[i] = Ty::Array(Arc::new(Ty::Num));
            } else {
                self.err(span, "parameter needs a type annotation");
                // What the parameter was before there was anywhere else to look.
                out[i] = match out[i].nullish() {
                    Some(n) => Ty::Opt(Arc::new(Ty::Num), n),
                    None => Ty::Num,
                };
            }
        }
        out
    }

    /// The same, leaving the parameters that said nothing for the caller to
    /// answer, with [`PENDING`] standing in each one's place.
    ///
    /// Split out because a JavaScript file carries no annotations at all: what
    /// is missing there is not an authoring mistake to report but a question
    /// the call sites answer, and `infer_params` is what asks them.
    fn param_types_where(
        &mut self,
        params: &'a FormalParameters<'a>,
        missing: &mut Vec<(usize, Span, bool)>,
    ) -> Vec<Ty> {
        let mut out: Vec<Ty> = params
            .items
            .iter()
            .enumerate()
            .map(|(i, p)| {
                let t = match &p.type_annotation {
                    Some(a) => self.resolve(&a.type_annotation),
                    None => match &p.initializer {
                        // `function f(n = 1)` gives `n` the initialiser's type.
                        Some(e) => self.in_body_elsewhere(e, None),
                        None => {
                            missing.push((i, p.span, false));
                            PENDING
                        }
                    },
                };
                // `x?: T` is `T | undefined`, as it is in TypeScript.
                let value = (t != PENDING).then(|| if p.optional { t.clone().opt() } else { t.clone() });
                let t = if p.optional || p.initializer.is_some() { t.opt() } else { t };
                if let BindingPattern::BindingIdentifier(id) = &p.pattern
                    && let Some(s) = self.binding_sym(id)
                {
                    self.param_declared.insert(s, t.clone());
                    if let Some(value) = value {
                        self.param_value.insert(s, value);
                    }
                }
                t
            })
            .collect();
        if let Some(rest) = &params.rest {
            let t = match &rest.type_annotation {
                Some(a) => self.resolve(&a.type_annotation),
                None => {
                    missing.push((out.len(), rest.span, true));
                    Ty::Array(Arc::new(PENDING))
                }
            };
            let t = self.rest_param_ty(rest, t);
            out.push(t);
        }
        out
    }

    /// What a rest parameter binds, from the type it was annotated with.
    ///
    /// An array, or a tuple, which is a fixed arity wearing a rest's syntax:
    /// `(...args: [number, string])` takes exactly two arguments and binds
    /// one tuple. The callee still sees one parameter, so what changes is
    /// only what the call site packs into it, and that is the same tuple a
    /// literal `[1, "s"]` builds. And `...args: any`, which TypeScript reads
    /// as `any[]`, while `...args: unknown` is an error.
    pub(super) fn rest_param_ty(&mut self, rest: &FormalParameterRest<'a>, t: Ty) -> Ty {
        if let Some(a) = &rest.type_annotation
            && matches!(a.type_annotation, TSType::TSAnyKeyword(_))
        {
            return Ty::Array(Arc::new(Ty::Any));
        }
        let ok = match &t {
            Ty::Array(_) | Ty::ArrayMin(..) | Ty::OpenTuple(_) | Ty::Tuple(_) | Ty::Error => true,
            Ty::Sum(u) => {
                let members = &self.a.sums[*u as usize].members;
                !members.is_empty()
                    && members.iter().all(|m| {
                        matches!(
                            m,
                            Ty::Tuple(_) | Ty::OpenTuple(_) | Ty::Array(_) | Ty::ArrayMin(..)
                        )
                    })
            }
            _ => false,
        };
        if !ok {
            let shown = self.a.show(&t).to_string();
            self.err(rest.span, format!("a rest parameter is an array or a tuple, not `{shown}`"));
        }
        t
    }

    /// What a generator member hands over, off the return type it declared.
    ///
    /// `Ty::Void` for anything that is not a generator, which is what a
    /// signature carries when nothing yields: the field is read only where
    /// `is_generator` says to.
    pub(super) fn yields_of(
        &mut self,
        declared: &Ty,
        generator: bool,
        is_async: bool,
        span: Span,
    ) -> (Ty, Ty, Ty) {
        if !generator {
            return (Ty::Void, Ty::Void, Ty::Unknown);
        }
        match (declared, is_async) {
            (Ty::Gen(t, r, n), false) => ((**t).clone(), (**r).clone(), (**n).clone()),
            (Ty::AsyncGen(t), true) => ((**t).clone(), Ty::Void, Ty::Unknown),
            // Not said: `infer_member_yields` reads it off the body.
            (Ty::Void, _) => (Ty::Void, Ty::Void, Ty::Unknown),
            (_, false) => {
                self.err(span, "a generator method needs a `Generator<T>` return type");
                (Ty::Error, Ty::Void, Ty::Unknown)
            }
            (_, true) => {
                self.err(span, "an `async` generator method needs an `AsyncGenerator<T>` return type");
                (Ty::Error, Ty::Void, Ty::Unknown)
            }
        }
    }

    /// `ErrorOptions`, the second thing an `Error` is constructed from:
    /// `{ cause?: unknown }`, which `lib.es2022.error.d.ts` declares and
    /// which is the one layout the synthesised constructor reads.
    pub(super) fn error_options_shape(&mut self) -> u32 {
        self.intern_shape(vec![Field { optional: false, name: "cause".into(), ty: Ty::Unknown, repr: Repr::F64 }])
    }

    pub(super) fn json_reviver_context_shape(&mut self) -> u32 {
        let s = self.intern_shape(vec![Field {
            optional: true,
            name: "source".into(),
            ty: Ty::Str.opt_with(crate::ty::Nullish::UNDEF),
            repr: Repr::F64,
        }]);
        self.a.json_reviver_ctx_shape = Some(s);
        s
    }

    fn event_init_shape(&mut self) -> u32 {
        let flag = |name: &str| Field {
            optional: true,
            name: name.into(),
            ty: Ty::Bool.opt_with(crate::ty::Nullish::UNDEF),
            repr: Repr::F64,
        };
        self.intern_shape(vec![flag("bubbles"), flag("cancelable"), flag("composed")])
    }

    /// `Error` exists unless the program declares one, so `throw new
    /// Error("...")` and `e.message` work without a prelude file.
    pub(super) fn builtin_error(&mut self) {
        let declared = self.graph.units.iter().any(|u| {
            crate::loader::top_level(&u.program.body)
                .iter()
                .filter_map(|t| t.as_class())
                .any(|(_, name)| name == "Error")
        });
        if declared {
            return;
        }
        self.taken.insert("Error".into());
        for s in &mut self.a.class_scope {
            s.insert("Error".into(), "Error".into());
        }
        self.a.class_order.push("Error".into());
        let options = self.error_options_shape();
        self.a.classes.insert(
            "Error".into(),
            ClassInfo {
                presence_words: 0,
                open: false,
                index_value: None,
                field_origins: HashMap::default(),
                constructor_surface: None,
                name: "Error".into(),
                base: None,
                vslots: vec![],
                abstract_members: vec![],
                is_abstract: false,
                polymorphic: false,
                getters: HashMap::default(),
                setters: HashMap::default(),
                statics: vec![],
                proto: vec![],
                instance_proto: None,
                static_methods: HashMap::default(),
                static_getters: HashMap::default(),
                static_setters: HashMap::default(),
                // `name` is what `toString` and an uncaught error print, and
                // what a subclass assigns in its constructor. node reads it
                // off the prototype; there is no prototype here, so it is a
                // field the constructor fills.
                // `cause` is what `new Error(m, { cause })` keeps, node's
                // own since 16.9, and the null pointer where none was
                // given, which is how an `unknown` is absent.
                fields: vec![
                    Field { optional: false, name: "message".into(), ty: Ty::Str, repr: Repr::F64 },
                    Field { optional: false, name: "name".into(), ty: Ty::Str, repr: Repr::F64 },
                    Field { optional: false, name: "cause".into(), ty: Ty::Unknown, repr: Repr::F64 },
                ],
                // None of the three enumerates in node: `JSON.stringify(new
                // Error("x"))` is `{}`, and a spread of one copies nothing.
                hidden: ["message", "name", "cause"].into_iter().map(String::from).collect(),
                methods: HashMap::default(),
                ctor: Some(vec![Ty::Str.opt(), Ty::Shape(options).opt()]),
                has_ctor: true,
                ctor_repr: vec![Repr::F64, Repr::F64],
                ctor_min: 0,
                ctor_rest: false,
                ctor_length: 1,
                size: 24,
                native: None,
            },
        );
        self.a.classes.get_mut("Error").expect("registered Error").methods.insert(
            "toString".into(),
            FnSig {
                function_kind: crate::ty::FunctionKind::NonConstructor,
                reads_arguments: false,
                arguments_length_only: false,
                ll_name: "@ts.Error.toString".into(), min_args: 0, rest: false,
                is_async: false, is_generator: false, yields: Ty::Void, sent: Ty::Unknown,
                params: Vec::new(), ret: Ty::Str, param_repr: Vec::new(),
                ret_repr: Repr::F64, receiver: None, properties: None, predicate: None,
            },
        );
        self.a.error_string_methods.insert("@ts.Error.toString".into(), "Error".into());
        // `stack`, which is the header node writes before an error's frames,
        // and there are no frames here to write after it: what a program
        // prints of it is `name: message`.
        self.a.classes.get_mut("Error").expect("registered Error").getters.insert(
            "stack".into(),
            FnSig {
                function_kind: crate::ty::FunctionKind::NonConstructor,
                reads_arguments: false,
                arguments_length_only: false,
                ll_name: ERROR_STACK_GETTER.into(), min_args: 0, rest: false,
                is_async: false, is_generator: false, yields: Ty::Void, sent: Ty::Unknown,
                params: Vec::new(), ret: Ty::Str, param_repr: Vec::new(),
                ret_repr: Repr::F64, receiver: None, properties: None, predicate: None,
            },
        );
        self.a.error_string_methods.insert(ERROR_STACK_GETTER.into(), "Error".into());
        let error = self.a.classes.get_mut("Error").expect("registered Error");
        let mut signature = error.constructor_type();
        signature.callable_constructor = true;
        error.constructor_surface = Some(signature);
        self.a.builtin_error = true;
        // The runtime is handed this layout and its vtable and fills one in
        // itself, so an `Error` exists whether or not the program writes
        // `new Error`. The same goes for the two it raises on its own.
        for n in ["Error", "AggregateError", "CancellationError"] {
            self.a.instantiated.insert(n.to_string());
        }
    }

    /// `AggregateError`, which is what `Promise.any` rejects with when every
    /// input rejected. An ordinary class extending `Error`, with the reasons in
    /// an `errors` field.
    ///
    /// Synthesised only where the program can reach it. Declaring it makes
    /// `Error` polymorphic, which puts a vtable pointer in front of every
    /// `Error` in the program, and no program should pay that for a class it
    /// never names. The test is textual because it has to run before anything
    /// is collected: a false positive costs one class nothing else refers to.
    pub(super) fn builtin_aggregate_error(&mut self) {
        if !self.a.builtin_error || self.a.classes.contains_key("AggregateError") {
            return;
        }
        let reaches = self.graph.units.iter().any(|u| {
            u.source.contains("AggregateError") || u.source.contains(".any")
        });
        if !reaches {
            return;
        }
        self.taken.insert("AggregateError".into());
        for s in &mut self.a.class_scope {
            s.insert("AggregateError".into(), "AggregateError".into());
        }
        self.a.class_order.push("AggregateError".into());
        // Extending `Error` makes both ends polymorphic. The pass that does
        // this walks the classes the program declares, and a synthesised one
        // is not among them, so it says so here instead. Without it `Error`
        // keeps `message` at offset zero while `AggregateError` has a vtable
        // in front of it, and the two disagree about where the field is.
        if let Some(b) = self.a.classes.get_mut("Error") {
            b.polymorphic = true;
        }
        self.a.classes.insert(
            "AggregateError".into(),
            ClassInfo {
                presence_words: 0,
                open: false,
                index_value: None,
                field_origins: HashMap::default(),
                constructor_surface: None,
                name: "AggregateError".into(),
                base: Some("Error".into()),
                vslots: vec![],
                abstract_members: vec![],
                is_abstract: false,
                polymorphic: true,
                getters: HashMap::default(),
                setters: HashMap::default(),
                statics: vec![],
                proto: vec![],
                instance_proto: None,
                hidden: HashSet::default(),
                static_methods: HashMap::default(),
                static_getters: HashMap::default(),
                static_setters: HashMap::default(),
                // `message` is inherited from `Error` and prepended by the
                // hierarchy pass, so only the new field is named here.
                fields: vec![Field {
                    optional: false,
                    name: "errors".into(),
                    ty: Ty::Array(Arc::new(Ty::Class("Error".into()))),
                    repr: Repr::F64,
                }],
                methods: HashMap::default(),
                ctor: None,
                has_ctor: false,
                ctor_repr: vec![],
                ctor_min: 0,
                ctor_rest: false,
                ctor_length: 2,
                size: 8,
                native: None,
            },
        );
    }

    /// `CancellationError`, which is what a task cancelled with no reason of
    /// its own throws: a group cancelling its children, rather than an
    /// `abort(reason)` that says what to throw.
    ///
    /// Synthesised on the same terms as `AggregateError`, and for the same
    /// reason: extending `Error` makes it polymorphic, which puts a vtable
    /// pointer in front of every `Error` in the program, and no program should
    /// pay that for a class it cannot reach.
    pub(super) fn builtin_cancellation_error(&mut self) {
        if !self.a.builtin_error || self.a.classes.contains_key("CancellationError") {
            return;
        }
        let reaches = self.graph.units.iter().any(|u| {
            u.source.contains("CancellationError")
                || u.source.contains("AbortController")
                || u.source.contains("AbortSignal")
                // A group cancels what it started when a child fails or the
                // body gives up, and a child cancelled that way has no reason
                // of its own, so this is what it throws.
                || u.source.contains("taskGroup")
        });
        if !reaches {
            return;
        }
        self.taken.insert("CancellationError".into());
        for s in &mut self.a.class_scope {
            s.insert("CancellationError".into(), "CancellationError".into());
        }
        self.a.class_order.push("CancellationError".into());
        if let Some(b) = self.a.classes.get_mut("Error") {
            b.polymorphic = true;
        }
        self.a.classes.insert(
            "CancellationError".into(),
            ClassInfo {
                presence_words: 0,
                open: false,
                index_value: None,
                field_origins: HashMap::default(),
                constructor_surface: None,
                name: "CancellationError".into(),
                base: Some("Error".into()),
                vslots: vec![],
                abstract_members: vec![],
                is_abstract: false,
                polymorphic: true,
                getters: HashMap::default(),
                setters: HashMap::default(),
                statics: vec![],
                proto: vec![],
                instance_proto: None,
                hidden: HashSet::default(),
                static_methods: HashMap::default(),
                static_getters: HashMap::default(),
                static_setters: HashMap::default(),
                // `message` is inherited and prepended by the hierarchy pass.
                fields: vec![],
                methods: HashMap::default(),
                ctor: None,
                has_ctor: false,
                ctor_repr: vec![],
                ctor_min: 0,
                ctor_rest: false,
                ctor_length: 0,
                size: 8,
                native: None,
            },
        );
    }

    /// The six error classes ECMAScript names beside `Error`. Each is an
    /// ordinary subclass of it carrying no field of its own, and each is
    /// synthesised on the same terms `AggregateError` is: only where the
    /// program can reach it, because a subclass makes `Error` polymorphic and
    /// puts a vtable pointer in front of every `Error` in the program.
    ///
    /// Each gets a constructor rather than inheriting `Error`'s, because
    /// `new RangeError("x").name` is `"RangeError"` and the inherited one
    /// stores `"Error"`. The emitter writes those out from `synth_errors`.
    pub(super) fn builtin_error_subclasses(&mut self) {
        if !self.a.builtin_error {
            return;
        }
        let options = self.error_options_shape();
        for name in ["TypeError", "RangeError", "SyntaxError", "ReferenceError", "EvalError", "URIError", "SuppressedError", "DOMException", ERRNO_ERROR]
        {
            if self.a.classes.contains_key(name) {
                continue;
            }
            if !self.graph.units.iter().any(|u| u.source.contains(name)
                || (name == "SuppressedError" && u.semantic.nodes().iter().any(|node| {
                    matches!(node.kind(), oxc_ast::AstKind::VariableDeclaration(d)
                        if matches!(d.kind, VariableDeclarationKind::Using | VariableDeclarationKind::AwaitUsing))
                }))
                || (name == ERRNO_ERROR && raises_system_errors(u))) {
                continue;
            }
            self.taken.insert(name.into());
            // A system error is an `Error` to a program, which has no name
            // for the class behind it: only `NodeJS.ErrnoException` reaches it.
            if name != ERRNO_ERROR {
                for s in &mut self.a.class_scope {
                    s.insert(name.into(), name.into());
                }
            }
            self.a.class_order.push(name.into());
            if let Some(b) = self.a.classes.get_mut("Error") {
                b.polymorphic = true;
            }
            self.a.classes.insert(
                name.into(),
                ClassInfo {
                    presence_words: 0,
                    open: false,
                    index_value: None,
                    field_origins: HashMap::default(),
                    constructor_surface: None,
                    name: name.into(),
                    base: Some("Error".into()),
                    vslots: vec![],
                    abstract_members: vec![],
                    is_abstract: false,
                    polymorphic: true,
                    getters: HashMap::default(),
                    setters: HashMap::default(),
                    statics: vec![],
                    proto: vec![],
                    instance_proto: None,
                    hidden: if name == "SuppressedError" {
                        ["error", "suppressed"].into_iter().map(String::from).collect()
                    } else { HashSet::default() },
                    static_methods: HashMap::default(),
                static_getters: HashMap::default(),
                static_setters: HashMap::default(),
                    // `message`, `name` and `cause` are inherited from
                    // `Error` and prepended by the hierarchy pass.
                    fields: if name == "SuppressedError" {
                        ["error", "suppressed"].into_iter().map(|name| Field {
                            optional: false, name: name.into(), ty: Ty::Unknown, repr: Repr::F64,
                        }).collect()
                    } else if name == ERRNO_ERROR {
                        ERRNO_FIELDS.iter().map(|&(name, kind)| Field {
                            optional: true,
                            name: name.into(),
                            ty: kind.ty(),
                            repr: Repr::F64,
                        }).collect()
                    } else { vec![] },
                    methods: HashMap::default(),
                    ctor: Some(if name == "SuppressedError" {
                        vec![Ty::Unknown, Ty::Unknown, Ty::Unknown]
                    } else if name == "DOMException" { vec![Ty::Str.opt(), Ty::Str.opt()] }
                    else { vec![Ty::Str.opt(), Ty::Shape(options).opt()] }),
                    has_ctor: true,
                    ctor_repr: vec![Repr::F64; if name == "SuppressedError" { 3 } else { 2 }],
                    ctor_min: 0,
                    ctor_rest: false,
                    ctor_length: if name == "SuppressedError" { 3 } else if name == "DOMException" { 0 } else { 1 },
                    size: 8,
                    native: None,
                },
            );
            self.a.instantiated.insert(name.to_string());
            self.a.synth_errors.push(name.to_string());
            // A failed `fetch` carries its socket error as an `unknown`
            // `cause`, which is a box the program has to be able to open.
            if name == ERRNO_ERROR && self.graph.units.iter().any(|u| u.source.contains("fetch")) {
                self.boxed.borrow_mut().insert(Ty::Class("Error".into()));
            }
            let error = self.a.classes.get_mut(name).expect("registered native Error");
            let mut signature = error.constructor_type();
            signature.callable_constructor = name != "DOMException" && name != ERRNO_ERROR;
            error.constructor_surface = Some(signature);
            if name == "DOMException" {
                error.getters.insert("code".into(), FnSig {
                    function_kind: crate::ty::FunctionKind::NonConstructor,
                    reads_arguments: false, arguments_length_only: false, ll_name: "@ts.DOMException.get$code".into(),
                    min_args: 0, rest: false, is_async: false, is_generator: false,
                    yields: Ty::Void, sent: Ty::Unknown, params: vec![], ret: Ty::Num, param_repr: vec![],
                    ret_repr: Repr::F64, receiver: None, properties: None, predicate: None,
                });
                error.getters.insert(TO_STRING_TAG.into(), FnSig {
                    function_kind: crate::ty::FunctionKind::NonConstructor,
                    reads_arguments: false, arguments_length_only: false, ll_name: "@ts.DOMException.get$sym$toStringTag".into(),
                    min_args: 0, rest: false, is_async: false, is_generator: false,
                    yields: Ty::Void, sent: Ty::Unknown, params: vec![], ret: Ty::Str, param_repr: vec![],
                    ret_repr: Repr::F64, receiver: None, properties: None, predicate: None,
                });
                for &(code_name, _) in DOM_EXCEPTION_CODES {
                    error.getters.insert(code_name.into(), FnSig {
                        function_kind: crate::ty::FunctionKind::NonConstructor,
                        reads_arguments: false, arguments_length_only: false, ll_name: format!("@ts.DOMException.get${code_name}"),
                        min_args: 0, rest: false, is_async: false, is_generator: false,
                        yields: Ty::Void, sent: Ty::Unknown, params: vec![], ret: Ty::Num, param_repr: vec![],
                        ret_repr: Repr::F64, receiver: None, properties: None, predicate: None,
                    });
                    error.static_getters.insert(
                        code_name.into(),
                        format!("DOMException.static.get${code_name}"),
                    );
                }
                for &(code_name, _) in DOM_EXCEPTION_CODES {
                    self.a.fns.insert(
                        format!("DOMException.static.get${code_name}"),
                        FnSig {
                            function_kind: crate::ty::FunctionKind::NonConstructor,
                            reads_arguments: false,
                            arguments_length_only: false,
                            ll_name: format!("@ts.DOMException.static.get${code_name}"),
                            min_args: 0, rest: false, is_async: false, is_generator: false,
                            yields: Ty::Void, sent: Ty::Unknown, params: vec![], ret: Ty::Num, param_repr: vec![],
                            ret_repr: Repr::F64, receiver: None, properties: None, predicate: None,
                        },
                    );
                }
            }
        }
    }

    /// The properties a program gives an error beyond what `Error` declares,
    /// each an optional field of `Error` itself.
    ///
    /// node's errors carry what any code attached to them, and a program
    /// does that all the time: `Object.assign(new Error(m), { code })`, or
    /// `err.code = "ENOTFOUND"` on one read as `NodeJS.ErrnoException`. The
    /// whole program is here, so the set of such properties is known, and
    /// the check stage says which values are errors and what each property
    /// holds. Laid out on `Error`, a property is absent until something sets
    /// it, enumerates where it is set, and reads as `undefined` where it is
    /// not, which is node's answer for an error nothing attached it to. The
    /// fields node's own system errors carry are among them, so a value read
    /// as `NodeJS.ErrnoException` is an `Error` and no cast to one can fail.
    pub(super) fn error_properties(&mut self) {
        if !self.a.builtin_error || !self.a.classes.contains_key("Error") {
            return;
        }
        let mut found: Vec<(String, Ty)> = Vec::new();
        let mut system = self.a.classes.contains_key(ERRNO_ERROR)
            || self.graph.units.iter().any(|u| u.ambient.is_none() && u.source.contains("ErrnoException"));
        for f in self.code.clone() {
            self.file = f;
            let mut writes: Vec<(NodeId, Span, Vec<NodeId>)> = Vec::new();
            let mut codes: Vec<(NodeId, Option<NodeId>)> = Vec::new();
            let mut stores: Vec<(NodeId, NodeId, Span, String)> = Vec::new();
            for node in self.sem().nodes().iter() {
                match node.kind() {
                    oxc_ast::AstKind::CallExpression(c) => {
                        let Expression::StaticMemberExpression(m) = &c.callee else { continue };
                        let Expression::Identifier(object) = &m.object else { continue };
                        if object.name != "Object" || m.property.name != "assign" || self.sym_of(object).is_some() {
                            continue;
                        }
                        let mut args = c.arguments.iter().filter_map(|a| a.as_expression());
                        let Some(target) = args.next() else { continue };
                        // `C.prototype` is typed as an instance and is the
                        // slots every instance reads, not one error's own.
                        if matches!(target.without_parentheses(), Expression::StaticMemberExpression(p) if p.property.name == "prototype") {
                            continue;
                        }
                        writes.push((target.node_id(), c.span, args.map(|a| a.node_id()).collect()));
                    }
                    oxc_ast::AstKind::AssignmentExpression(a) => {
                        let AssignmentTarget::StaticMemberExpression(m) = &a.left else { continue };
                        stores.push((m.object.node_id(), m.node_id(), m.span, m.property.name.to_string()));
                    }
                    // A `code` read off an error, or off a value of no
                    // known type asserted to something that has one, may be
                    // the one the runtime's own errors carry beside the
                    // system ones' fields: `(e as { code?: string }).code` is
                    // `ERR_INVALID_TUPLE` off one.
                    oxc_ast::AstKind::StaticMemberExpression(m) if m.property.name == "code" => {
                        let asserted = match m.object.without_parentheses() {
                            Expression::TSAsExpression(a) => Some(a.expression.node_id()),
                            Expression::TSTypeAssertion(a) => Some(a.expression.node_id()),
                            _ => None,
                        };
                        codes.push((m.object.node_id(), asserted));
                    }
                    _ => {}
                }
            }
            for (object, asserted) in codes {
                let untyped = asserted.is_some_and(|inner| self.checked_is_untyped(inner));
                if untyped || self.checked_is_error(object) {
                    system = true;
                }
            }
            for (target, span, sources) in writes {
                if !self.checked_is_error(target) {
                    continue;
                }
                for source in sources {
                    found.extend(self.checked_properties(source, span));
                }
            }
            for (object, member, span, name) in stores {
                if self.checked_is_error(object)
                    && let Some(t) = self.checked_lowered(member, span)
                {
                    found.push((name, t));
                }
            }
        }
        if system {
            found.splice(0..0, ERRNO_FIELDS.iter().map(|&(name, kind)| (name.to_string(), kind.ty())));
        }
        let error = self.a.classes.get_mut("Error").expect("registered Error");
        for (name, ty) in found {
            if matches!(name.as_str(), "message" | "name" | "cause") {
                continue;
            }
            // A `stack` a program writes is kept, and one nothing wrote is
            // still the header: the slot holds only what was written, the
            // getter answers either, and it never enumerates. No error
            // carries the slot in a program that writes none.
            if name == "stack" {
                if error.field("stack").is_none() {
                    error.fields.push(Field { optional: false, name, ty: Ty::Str.opt(), repr: Repr::F64 });
                    error.hidden.insert("stack".into());
                }
                continue;
            }
            // Absent is the field's own state, so the type it holds is the
            // value's with `undefined` written either way, and every error a
            // program makes shares the field: a code from one set of
            // literals and a code from another are both strings.
            let ty = ty.inner().widen_lits().opt();
            match error.fields.iter_mut().find(|f| f.name == name) {
                Some(f) if f.ty == ty => {}
                Some(f) => f.ty = Ty::Unknown,
                None => error.fields.push(Field { optional: true, name, ty, repr: Repr::F64 }),
            }
        }
        // Each of a system error's fields is now one every error has.
        if let Some(errno) = self.a.classes.get_mut(ERRNO_ERROR) {
            errno.fields.clear();
        }
    }

    /// Every `enum`, with each member's value worked out. Nothing about an
    /// enum survives to run time: a member read is a constant, and the reverse
    /// lookup is a constant array.
    pub(super) fn collect_enums(&mut self, body: &'a [Statement<'a>]) {
        let file = self.file as usize;
        for stmt in crate::loader::top_level(body).iter().filter_map(|t| t.as_stmt()) {
            let Statement::TSEnumDeclaration(d) = stmt else { continue };
            let local = d.id.name.as_str().to_string();
            let key = self.unique(&local);
            self.a.enum_scope[file].insert(local, key.clone());

            let mut members: Vec<(String, EnumVal)> = Vec::new();
            let mut next = 0f64;
            for m in &d.body.members {
                let name = match &m.id {
                    TSEnumMemberName::Identifier(i) => i.name.as_str().to_string(),
                    TSEnumMemberName::String(sl) | TSEnumMemberName::ComputedString(sl) => {
                        sl.value.as_str().to_string()
                    }
                    TSEnumMemberName::ComputedTemplateString(t) => {
                        self.err(m.span, "a computed enum member name is not supported");
                        let _ = t;
                        continue;
                    }
                };
                let val = match &m.initializer {
                    None => {
                        let v = EnumVal::Num(next);
                        next += 1.0;
                        v
                    }
                    Some(e) => match enum_constant(e, &|of, name| match of {
                        None => members.iter().find(|(n, _)| n == name).map(|(_, v)| v.clone()),
                        Some(other) => self.a.enum_scope[file]
                            .get(other)
                            .and_then(|k| self.a.enums.get(k))
                            .and_then(|info| info.value(name).cloned()),
                    }) {
                        Some(EnumVal::Num(x)) => {
                            next = x + 1.0;
                            EnumVal::Num(x)
                        }
                        Some(other) => other,
                        None => {
                            self.err(
                                m.span,
                                "an enum member needs a constant value: a literal, another member, or arithmetic over them. One computed while the program runs would make the enum an object, and an enum here is its constants",
                            );
                            continue;
                        }
                    },
                };
                members.push((name, val));
            }
            self.a.enums.insert(key, EnumInfo { members });
        }
        // In JS units, recognize TypeScript/esbuild compiled enum IIFEs:
        // `var E = ((E2) => { E2[E2["A"] = 1] = "A"; E2["B"] = "b"; return E2; })(E || {});`
        if self.graph.unit(self.file).program.source_type.is_javascript() {
            for stmt in crate::loader::top_level(body).iter().filter_map(|t| t.as_stmt()) {
                let Statement::VariableDeclaration(vd) = stmt else { continue };
                for decl in &vd.declarations {
                    let BindingPattern::BindingIdentifier(id) = &decl.id else { continue };
                    let Some(init) = &decl.init else { continue };
                    let local = id.name.as_str().to_string();
                    if self.a.enum_scope[file].contains_key(&local) {
                        continue;
                    }
                    let Some(members) = self.extract_js_enum_iife(init, &local) else { continue };
                    let key = self.unique(&local);
                    self.a.enum_scope[file].insert(local, key.clone());
                    self.a.enums.insert(key, EnumInfo { members });
                    self.a.js_enum_decls.insert(decl.node_id());
                    if let Some(sym) = self.binding_sym(id) {
                        self.a.js_enum_syms.insert(sym);
                    }
                }
            }
        }
    }

    /// Recognize a TypeScript/esbuild compiled enum IIFE:
    /// `((E2) => { E2[E2["A"] = 1] = "A"; E2["B"] = "b"; return E2; })(E || {})`
    /// (or `function(E2) { ... }(E || {})`), returning its constant members.
    fn extract_js_enum_iife(
        &self,
        init: &'a Expression<'a>,
        outer_name: &str,
    ) -> Option<Vec<(String, EnumVal)>> {
        let Expression::CallExpression(call) = init.without_parentheses() else { return None };
        if call.arguments.len() != 1 {
            return None;
        }
        // Argument must be `E || {}` (or `{}`).
        let arg = call.arguments[0].as_expression()?.without_parentheses();
        let ok_arg = match arg {
            Expression::LogicalExpression(l) if l.operator == LogicalOperator::Or => {
                matches!(l.left.without_parentheses(), Expression::Identifier(id) if id.name == outer_name)
                    && matches!(l.right.without_parentheses(), Expression::ObjectExpression(o) if o.properties.is_empty())
            }
            Expression::ObjectExpression(o) if o.properties.is_empty() => true,
            _ => false,
        };
        if !ok_arg {
            return None;
        }
        let (param_name, stmts): (&str, &'a [Statement<'a>]) = match call.callee.without_parentheses() {
            Expression::ArrowFunctionExpression(ae) if ae.params.items.len() == 1 && !ae.r#async => {
                let BindingPattern::BindingIdentifier(p) = &ae.params.items[0].pattern else { return None };
                let ArrowFunctionBody::FunctionBody(b) = &ae.body else { return None };
                (p.name.as_str(), &b.statements)
            }
            Expression::FunctionExpression(fe) if fe.params.items.len() == 1 && !fe.r#async && !fe.generator => {
                let BindingPattern::BindingIdentifier(p) = &fe.params.items[0].pattern else { return None };
                let b = fe.body.as_ref()?;
                (p.name.as_str(), &b.statements)
            }
            _ => return None,
        };
        let (last, rest) = stmts.split_last()?;
        // Must end in `return E2;` (esbuild/Rollup) or have all statements be enum assignments (tsc).
        let assign_stmts = match last {
            Statement::ReturnStatement(r)
                if r.argument
                    .as_ref()
                    .is_some_and(|a| matches!(a.without_parentheses(), Expression::Identifier(id) if id.name == param_name)) =>
            {
                rest
            }
            _ => stmts,
        };
        if assign_stmts.is_empty() {
            return None;
        }
        let file = self.file as usize;
        let mut members: Vec<(String, EnumVal)> = Vec::new();
        for st in assign_stmts {
            let Statement::ExpressionStatement(es) = st else { return None };
            let Expression::AssignmentExpression(a) = es.expression.without_parentheses() else { return None };
            if a.operator != AssignmentOperator::Assign {
                return None;
            }
            let AssignmentTarget::ComputedMemberExpression(cm) = &a.left else { return None };
            if !matches!(cm.object.without_parentheses(), Expression::Identifier(id) if id.name == param_name) {
                return None;
            }
            // Case 1: Numeric member `E2[E2["NAME"] = <expr>] = "NAME";`
            if let Expression::AssignmentExpression(inner) = cm.expression.without_parentheses()
                && inner.operator == AssignmentOperator::Assign
                && let AssignmentTarget::ComputedMemberExpression(icm) = &inner.left
                && matches!(icm.object.without_parentheses(), Expression::Identifier(id) if id.name == param_name)
                && let Expression::StringLiteral(name_lit) = icm.expression.without_parentheses()
                && let Expression::StringLiteral(rhs_lit) = a.right.without_parentheses()
                && name_lit.value == rhs_lit.value
            {
                let val = enum_constant(&inner.right, &|of, name| match of {
                    None => members.iter().find(|(n, _)| n == name).map(|(_, v)| v.clone()),
                    Some(other) if other == param_name || other == outer_name => {
                        members.iter().find(|(n, _)| n == name).map(|(_, v)| v.clone())
                    }
                    Some(other) => self.a.enum_scope[file]
                        .get(other)
                        .and_then(|k| self.a.enums.get(k))
                        .and_then(|info| info.value(name).cloned()),
                })?;
                members.push((name_lit.value.as_str().to_string(), val));
                continue;
            }
            // Case 2: String member `E2["NAME"] = "VALUE";`
            if let Expression::StringLiteral(name_lit) = cm.expression.without_parentheses()
                && let Expression::StringLiteral(val_lit) = a.right.without_parentheses()
            {
                members.push((
                    name_lit.value.as_str().to_string(),
                    EnumVal::Str(val_lit.value.as_str().to_string()),
                ));
                continue;
            }
            return None;
        }
        (!members.is_empty()).then_some(members)
    }

    /// Registers every class name. Names come before members everywhere,
    /// because an interface may hold a class and a class may hold an
    /// interface, and neither has to be written first.
    pub(super) fn declare_classes(&mut self, body: &'a [Statement<'a>]) {
        let file = self.file as usize;
        let classes = Self::class_decls(body);
        for (class, local) in &classes {
            if local.is_empty() {
                self.err(class.span, "anonymous classes are not supported");
                continue;
            }
            let local = local.clone();
            // A `.d.ts` paired with a `.js`/`.mjs`/`.cjs` file shares the
            // runtime class key registered by the JS implementation, so a
            // cross-file `import type { Foo } from './Foo'` names the same
            // `Ty::Class` that `new Foo()` constructs rather than a second
            // bodyless declaration shell.
            if self.graph.unit(self.file).declaration
                && self.a.class_scope[file].contains_key(&local)
            {
                continue;
            }
            // A `class C<T>` has no layout and no name at run time: what a
            // program gets is one class per set of arguments it writes, so
            // the declaration is kept whole and nothing is filed under `C`.
            if let Some(ps) = &class.type_parameters {
                self.a.generic_class_decls[file].insert(local.clone(), (self.file, class.node_id()));
                self.generic_classes[file].insert(
                    local.clone(),
                    crate::infer::GenericClass {
                        file: self.file,
                        name: local,
                        params: type_params_of(ps),
                        decl: class,
                    },
                );
                continue;
            }
            let declared_pair = if self.graph.unit(self.file).program.source_type.is_javascript() {
                self.class_typed_by(&local).and_then(|(d, dc)| {
                    dc.id.as_ref().map(|id| (d, id.name.as_str().to_string()))
                })
            } else {
                None
            };
            let preferred = declared_pair
                .as_ref()
                .map(|(_, dn)| dn.as_str())
                .unwrap_or(local.as_str());
            // A builtin class is named by its bare name wherever a file has no
            // class of its own by it, so a program's class of the same name is
            // filed under another: `tzif.ts`'s own `Event` was every other
            // file's `new Event("abort")`.
            if crate::api::has_surface(&format!("{preferred}.prototype")) {
                self.taken.insert(preferred.to_string());
            }
            let name = self.unique(preferred);
            self.a.class_declarations.insert(name.clone(), (self.file, class.node_id(), Vec::new()));
            self.a.class_scope[file].insert(local, name.clone());
            if let Some((d, dn)) = declared_pair {
                let di = d as usize;
                self.a.class_scope[di].insert(dn.clone(), name.clone());
                self.generic_classes[di].remove(&dn);
                self.a.generic_class_decls[di].remove(&dn);
                self.generic_shapes[di].remove(&dn);
                self.shape_by_name[di].remove(&dn);
            }
            self.a.class_order.push(name.clone());
            self.forget_members(&name);
            self.a.classes.insert(name.clone(), blank_class(name));
        }
        // Bundlers (esbuild/Rollup) lower classes with static initialisers as
        // `const _Foo = class _Foo { ... }; _Foo.x = ...; let Foo = _Foo; export { Foo };`.
        // Alias `Foo` to the same runtime class key and record its symbol in
        // `ctor_values` so inheritance, `new`, `instanceof`, statics, and
        // `export { Foo }` resolve to the class instead of an opaque variable.
        for stmt in crate::loader::top_level(body) {
            let Some(Statement::VariableDeclaration(vd)) = stmt.as_stmt() else { continue };
            for decl in &vd.declarations {
                if decl.type_annotation.is_some() {
                    continue;
                }
                let BindingPattern::BindingIdentifier(id) = &decl.id else { continue };
                let Some(init) = &decl.init else { continue };
                let Expression::Identifier(rhs) = init.without_parentheses() else { continue };
                let alias = id.name.as_str();
                let target = rhs.name.as_str();
                if self.a.class_scope[file].contains_key(alias) {
                    continue;
                }
                let Some(key) = self.a.class_scope[file].get(target).cloned() else { continue };
                // Only alias classes declared in this file, and never alias a
                // binding that is reassigned anywhere in the module.
                if !self
                    .a
                    .class_declarations
                    .get(&key)
                    .is_some_and(|(owner, _, _)| *owner == self.file)
                {
                    continue;
                }
                if let Some(local_sym) = id.symbol_id.get()
                    && self
                        .sem()
                        .scoping()
                        .get_resolved_references(local_sym)
                        .any(|r| r.is_write())
                {
                    continue;
                }
                self.a.class_scope[file].insert(alias.to_string(), key.clone());
                if let Some(sym) = self.binding_sym(id) {
                    self.a.ctor_values.insert(sym, key);
                }
            }
        }
    }

    pub(super) fn define_classes(&mut self, body: &'a [Statement<'a>]) {
        let classes = Self::class_decls(body);
        let is_decl = self.graph.unit(self.file).declaration;
        // Bases are recorded before members so a subclass may be declared
        // before the class it extends.
        for (class, local) in &classes {
            let Some(name) = self.class_key(local).cloned() else { continue };
            if is_decl
                && (self
                    .a
                    .class_declarations
                    .get(&name)
                    .is_some_and(|(owner, _, _)| *owner != self.file)
                    || self
                        .a
                        .es5_classes
                        .get(&name)
                        .is_some_and(|e| e.file != self.file))
            {
                continue;
            }
            self.defer_to(local);
            self.record_base(class, &name);
        }
        for (class, local) in &classes {
            let Some(name) = self.class_key(local).cloned() else { continue };
            if is_decl
                && (self
                    .a
                    .class_declarations
                    .get(&name)
                    .is_some_and(|(owner, _, _)| *owner != self.file)
                    || self
                        .a
                        .es5_classes
                        .get(&name)
                        .is_some_and(|e| e.file != self.file))
            {
                continue;
            }
            self.defer_to(local);
            self.define_class(class, local, &name);
        }
        self.defer_done();
        self.relay_out();
        // A generic class with statics is one class in JavaScript, so its
        // statics exist whether or not the program ever instantiates it:
        // `EventEmitter.defaultMaxListeners = 20` constructs nothing. The
        // home is made here, at the parameters' constraints, and is the
        // first instantiation, so its initialisers are typed into the scope
        // the module's top level runs in.
        for (class, local) in &classes {
            if class.type_parameters.is_none() || !declares_statics(class) {
                continue;
            }
            let Some(g) = self.generic_class(local) else { continue };
            if self.a.static_home.contains_key(&(g.file, g.decl.node_id())) {
                continue;
            }
            let args = g.params.iter().map(|p| (p.name.clone(), Ty::Unknown)).collect();
            self.instantiate_class(class.span, &g, args, false);
        }
    }

    /// A static is one variable the class owns, and in JavaScript there is
    /// one class however many type arguments a program writes. A class
    /// written in a function body is one class per evaluation as well, and
    /// its constructor value holds its statics, so there they stay refused
    /// by name; a module's generic class keeps them on one home instance
    /// (`Analysis::static_home`).
    fn refuse_generic_statics(&mut self, class: &'a Class<'a>, local: &str) {
        for el in &class.body.body {
            let what = match el {
                ClassElement::StaticBlock(_) => Some("a static block".to_string()),
                ClassElement::PropertyDefinition(p) if p.r#static => {
                    Some(format!("`{}`", field_name(&p.key).unwrap_or_default()))
                }
                ClassElement::MethodDefinition(m) if m.r#static => {
                    Some(format!("`{}`", prop_name(&m.key).unwrap_or_default()))
                }
                _ => None,
            };
            if let Some(what) = what {
                self.err(
                    el.span(),
                    format!(
                        "{what} is a static on the generic class `{local}`, which is \
                         one class per set of type arguments here and one class in \
                         JavaScript: a static would not be shared the way node's is"
                    ),
                );
            }
        }
    }

    /// `const C = class<T> extends B<T> { ... }` inside a body.
    ///
    /// Here it is one class per set of type arguments, as a module's own
    /// generic class is, and in JavaScript it is one class per evaluation of
    /// the body. The two agree where nothing can tell evaluations apart: the
    /// class reads nothing the body declares, so every evaluation is the same
    /// class, and the binding is only ever constructed, so no class value
    /// reaches an `instanceof` or a comparison that would know. Anything else
    /// is refused by name rather than built as a class a program could see
    /// is shared.
    pub(super) fn local_generic_class(&mut self, class: &'a Class<'a>, local: &str, sym: SymbolId, constant: bool) {
        let Some(ps) = &class.type_parameters else { return };
        if !constant {
            self.err(class.span, format!("the generic class `{local}` is held in a binding that may be reassigned; declare it with `const`"));
            return;
        }
        self.refuse_generic_statics(class, local);
        let mut captures = self.class_free_vars(class);
        if let Some(Expression::Identifier(base)) = class.heritage.as_ref().map(|h| h.expression.without_parentheses())
            && let Some(s) = self.sym_of(base)
            && !self.a.is_global.contains(&s)
            && self.var_ty_of(s).is_some()
        {
            captures.push(s);
        }
        if let Some(read) = captures.first() {
            let name = self.sem().scoping().symbol_name(SymbolId::from_usize(read.index() - self.graph.unit(self.file).sym_base)).to_string();
            self.err(
                class.span,
                format!(
                    "the generic class `{local}` reads `{name}` from the body it is declared in, so \
                     each evaluation of that body is a class of its own in JavaScript, and here it is \
                     one class per set of type arguments; declare it at the module's top level"
                ),
            );
        }
        let scoping = self.sem().scoping();
        let nodes = self.sem().nodes();
        let base = self.graph.unit(self.file).sym_base;
        let own = SymbolId::from_usize(sym.index() - base);
        let mut uses = Vec::new();
        for reference in scoping.get_resolved_references(own) {
            let at = reference.node_id();
            let constructed = matches!(nodes.parent_kind(at), oxc_ast::AstKind::NewExpression(n)
                if n.callee.without_parentheses().span() == nodes.kind(at).span());
            if !constructed {
                uses.push(nodes.kind(at).span());
            }
        }
        for span in uses {
            self.err(
                span,
                format!(
                    "`{local}` is a generic class declared in a body, which is one class per set of \
                     type arguments here and one per evaluation of the body in JavaScript; only \
                     `new {local}<...>(...)` reaches one, and the class as a value is not built"
                ),
            );
        }
        let name = self.unique(local);
        self.local_generic_classes.insert(
            sym,
            crate::infer::GenericClass { file: self.file, name, params: type_params_of(ps), decl: class },
        );
    }

    pub(super) fn local_class(&mut self, class: &'a Class<'a>) -> Ty {
        if class.type_parameters.is_some() {
            self.err(class.span, "local generic classes need constructor instantiation");
            return Ty::Error;
        }
        let node = (self.scope, class.node_id());
        let existing = self.a.local_class_nodes.get(&node).cloned();
        let key = existing.clone().unwrap_or_else(|| {
            format!("local.{}.{}.{}", self.file, self.scope, class.node_id().index())
        });
        // Once `resolve_hierarchy` has finalized class layouts and subclass
        // prefixes, revisiting an already-defined local class during
        // `infer_params` / `typecheck` must not wipe `classes[key]` with
        // `blank_class` (which strips mixin fields and shifts inherited
        // `#constructor$` slots relative to subclasses like `SchemaError`).
        if existing.is_some()
            && self.hierarchy_resolved
            && self.flattened.contains(&key)
            && self.a.classes.contains_key(&key)
            && self.a.class_closures.contains_key(&key)
        {
            if let Some(proto_parent) = self.local_proto_parents.get(&class.node_id()).cloned() {
                if self.a.proto_parents.insert(key.clone(), proto_parent.clone()).as_deref()
                    != Some(proto_parent.as_str())
                {
                    self.forget_members(&key);
                }
                let target_idx = self
                    .graph
                    .unit(self.file)
                    .local_node_id(class.node_id())
                    .and_then(|local| self.enclosing_target_shape(local, false));
                self.align_proto_variance_brands(&key, &proto_parent, target_idx);
            }
            let ty = Ty::Fn(Arc::new(self.a.classes[&key].constructor_type()));
            if let Some(sym) = class.id.as_ref().and_then(|id| self.binding_sym(id)) {
                self.a.local_class_symbols.insert((self.scope, sym), key.clone());
                self.set_var_ty(sym, ty.clone());
            }
            self.settle_static_receivers(&key);
            if self.initializers_ready {
                self.infer_members_of_class(&key);
            }
            let previous = self.cur_class.clone();
            self.tc_class_body(class, &key);
            self.cur_class = previous;
            return ty;
        }
        if self.a.local_class_nodes.insert(node, key.clone()).is_none() {
            self.a.class_order.push(key.clone());
            self.a.class_instances.push(ClassInstance {
                file: self.file, node: class.node_id(), scope: self.scope, key: key.clone(),
            });
        }
        let mut info = blank_class(key.clone());
        self.forget_members(&key);
        // Return inference revisits factories after their subclasses have
        // registered. Their instances still need the base's vtable prefix.
        info.polymorphic = self.a.classes.get(&key).is_some_and(|class| class.polymorphic);
        self.a.classes.insert(key.clone(), info);
        let binding = class.id.as_ref().and_then(|id| self.binding_sym(id));
        if let Some(sym) = binding {
            self.a.local_class_symbols.insert((self.scope, sym), key.clone());
            let sig = self.a.classes[&key].constructor_type();
            self.set_var_ty(sym, Ty::Fn(Arc::new(sig)));
        }
        self.record_base(class, &key);
        if let Some(proto_parent) = self.local_proto_parents.get(&class.node_id()).cloned() {
            self.a.proto_parents.insert(key.clone(), proto_parent.clone());
            let target_idx = self
                .graph
                .unit(self.file)
                .local_node_id(class.node_id())
                .and_then(|local| self.enclosing_target_shape(local, false));
            self.align_proto_variance_brands(&key, &proto_parent, target_idx);
        }
        let local = class.id.as_ref().map_or("", |id| id.name.as_str());
        let deferred = self.deferred_sigs.len();
        self.define_class(class, local, &key);
        // What a member read of its own class while that class had no
        // constructor yet, read again now that it has: the pass that does so
        // for a module's classes ran before this one existed.
        let again = self.deferred_sigs.split_off(deferred.min(self.deferred_sigs.len()));
        let held = std::mem::replace(&mut self.deferred_sigs, again);
        self.resolve_deferred_sigs();
        self.deferred_sigs = held;
        // A local JS class created after `infer_params` has already drained
        // `self.pending` cannot wait for top-level parameter inference: resolve
        // any unannotated `PENDING` parameters to `any` (matching `tsc --allowJs`).
        if self.initializers_ready && self.graph.unit(self.file).program.source_type.is_javascript() {
            let settle_pending = |t: &mut Ty| {
                if *t == PENDING {
                    *t = Ty::Any;
                } else if let Ty::Array(inner) = t
                    && **inner == PENDING
                {
                    *t = Ty::Array(Arc::new(Ty::Any));
                }
            };
            let mut static_keys: Vec<String> = Vec::new();
            if let Some(ci) = self.a.classes.get_mut(&key) {
                if let Some(ctor) = &mut ci.ctor {
                    for p in ctor.iter_mut() { settle_pending(p); }
                }
                for m in ci.methods.values_mut().chain(ci.setters.values_mut()) {
                    for p in m.params.iter_mut() { settle_pending(p); }
                }
                static_keys.extend(ci.static_methods.values().cloned());
                static_keys.extend(ci.static_setters.values().cloned());
            }
            for fk in &static_keys {
                if let Some(sig) = self.a.fns.get_mut(fk) {
                    for p in sig.params.iter_mut() { settle_pending(p); }
                }
            }
            let mut method_keys: HashSet<String> = HashSet::default();
            if let Some(ci) = self.a.classes.get(&key) {
                for m in ci.methods.values().chain(ci.setters.values()) {
                    method_keys.insert(m.ll_name.clone());
                }
            }
            let prefix = format!("{key}.");
            self.pending.retain(|p| {
                let drop = match &p.kind {
                    PendingKind::Ctor(c) => c == &key,
                    PendingKind::Method => {
                        method_keys.contains(&p.key)
                            || p.key.trim_start_matches("@ts.").trim_start_matches("ts.").starts_with(&prefix)
                    }
                    PendingKind::Fn => false,
                };
                if drop { self.unsettled.remove(&p.key); }
                !drop
            });
            self.forget_members(&key);
        }
        let captures = self.class_free_vars(class);
        for sym in &captures {
            if self.written(*sym) || self.initializing.contains(sym) {
                self.a.boxed.insert(*sym);
            }
        }
        self.register_class_closure(&key, captures, binding, false);
        self.invalidate_flattened(&key);
        self.flatten_class(&key, &mut Vec::new());
        let ty = Ty::Fn(Arc::new(self.a.classes[&key].constructor_type()));
        let field_name = self.a.class_closures[&key].constructor_field.clone();
        if let Some(field) = self.a.classes.get_mut(&key).unwrap().fields.iter_mut()
            .find(|field| field.name == field_name)
        {
            field.ty = ty.clone();
        }
        if let Some(sym) = binding { self.set_var_ty(sym, ty.clone()); }
        self.settle_static_receivers(&key);
        // A field whose initialiser has to be typed, `readonly cause =
        // this.reason`, is settled the way a top-level class's is, which
        // ran before this class existed: the same pass, once more, over
        // whatever is still the recovery type. Reported here for the same
        // reason, the report after that pass having been and gone.
        if self.initializers_ready {
            self.infer_members_of_class(&key);
            let held = std::mem::take(&mut self.pending_fields);
            for (class, field, is_static, file, span) in held {
                if class != key {
                    self.pending_fields.push((class, field, is_static, file, span));
                    continue;
                }
                if !self.a.field_settled(&key, &field, is_static) {
                    self.err(
                        span,
                        "a field needs a type annotation, or an initialiser simple enough to \
                         read one from",
                    );
                }
            }
        }
        let previous = self.cur_class.clone();
        self.tc_class_body(class, &key);
        self.cur_class = previous;
        ty
    }

    /// What a class extends, and the two marks that say a vtable is needed.
    ///
    /// A base written `Base<string>` is an instantiation like any other, so
    /// this is also where a generic class first gets built: the arguments are
    /// resolved in whatever scope the `extends` was written in, which for a
    /// `class Sub<T> extends Base<T>` is the instantiation being made.
    pub(super) fn record_base(&mut self, class: &'a Class<'a>, name: &str) {
        self.class_sources.insert(name.to_string(), (self.file, self.scope, class));
        let public = |access| !matches!(access, Some(TSAccessibility::Private | TSAccessibility::Protected));
        let mut visibility = HashMap::default();
        for element in &class.body.body {
            let (key, access, is_static) = match element {
                ClassElement::PropertyDefinition(p) => (&p.key, p.accessibility, p.r#static),
                ClassElement::MethodDefinition(m) => {
                    if m.kind == MethodDefinitionKind::Constructor {
                        for parameter in &m.value.params.items {
                            if is_param_property(parameter)
                                && let BindingPattern::BindingIdentifier(id) = &parameter.pattern
                            {
                                visibility.insert(id.name.to_string(), public(parameter.accessibility));
                            }
                        }
                    }
                    (&m.key, m.accessibility, m.r#static)
                }
                ClassElement::AccessorProperty(p) => (&p.key, p.accessibility, p.r#static),
                _ => continue,
            };
            if !is_static && let Some(field) = field_name(key) {
                visibility.insert(field, public(access) && !matches!(key, PropertyKey::PrivateIdentifier(_)));
            }
        }
        self.a.class_member_visibility.insert(name.to_string(), visibility);
        let Some(h) = &class.heritage else { return };
        // `class X extends EventTarget`, where the name is the global rather
        // than anything the program binds: a value the runtime lays out,
        // which the class's instances are.
        if let Expression::Identifier(id) = h.expression.without_parentheses()
            && self.sym_of(id).is_none()
            && let Some(native) = super::native_class_base(&id.name)
        {
            if h.type_arguments.is_some() {
                self.err(h.expression.span(), format!("`{}` takes no type arguments", id.name));
            }
            if let Some(c) = self.a.classes.get_mut(name) {
                c.native = Some(native);
                c.polymorphic = true;
            }
            return;
        }
        // A local class, or an instance of a generic one, extends whatever
        // its heritage evaluates to, which may be a value made at run time.
        let has_annotated_ctor = matches!(
            h.expression.without_parentheses(),
            Expression::Identifier(id)
                if self.sym_of(id).is_some_and(|s| {
                    self.a.ctor_values.contains_key(&s)
                        && self.const_initializers.get(&s).is_some_and(|ci| ci.annotation.is_some())
                })
        );
        let runtime_base = if (self.a.local_class_nodes.contains_key(&(self.scope, class.node_id())) || self.a.class_origin.contains_key(name))
            && (self.class_value(&h.expression).is_none() || has_annotated_ctor)
            && self.generic_class_value(&h.expression).is_none()
        {
            self.constructed_base(&h.expression, h.type_arguments.as_deref(), name).0
        } else { None };
        // A generic base is instantiated at the arguments the heritage
        // writes, before `class_value`, which answers a generic name with the
        // instantiation holding its statics.
        let generic_base = self.generic_class_value(&h.expression).is_some();
        let base = match runtime_base.or_else(|| (!generic_base).then(|| self.class_value(&h.expression)).flatten()) {
            Some(k) => k,
            None => {
                let Some(g) = self.generic_class_value(&h.expression) else {
                    if self.scope == 0
                        && !self.a.local_class_nodes.contains_key(&(self.scope, class.node_id()))
                    {
                        if !self.pending_bases.iter().any(|key| key == name) {
                            self.pending_bases.push(name.to_string());
                        }
                        return;
                    }
                    if let Expression::Identifier(sup) = h.expression.without_parentheses() {
                        self.err(class.span, format!("unknown base class `{}`", sup.name));
                    } else {
                        self.err(class.span, "a base class must be named directly");
                    }
                    return;
                };
                let local = class.id.as_ref().map_or("", |id| id.name.as_str());
                let (args, _) = match &h.type_arguments {
                    Some(a) => {
                        let written: Vec<&'a TSType<'a>> = a.params.iter().collect();
                        (self.bind_type_args(class.span, &g.name, g.file, &g.params, TypeArgs::Written(&written)), false)
                    }
                    None => {
                        // A `.mjs`/`.js` class erases `extends Base<A, B>`; read the
                        // heritage type arguments from its paired `.d.ts` class when present.
                        let dts_heritage = self.class_typed_by(local).and_then(|(d, dc)| {
                            let ta = dc.heritage.as_ref()?.type_arguments.as_deref()?;
                            Some((d, dc, ta))
                        });
                        if let Some((d, dc, ta)) = dts_heritage {
                            let save = self.file;
                            self.file = d;
                            let own = dc.type_parameters.as_ref().map(|ps| self.own_type_params(ps));
                            let pushed = own.is_some();
                            if let Some(sc) = own {
                                self.type_params.push(sc);
                            }
                            let written: Vec<&'a TSType<'a>> = ta.params.iter().collect();
                            let bound = self.bind_type_args(class.span, &g.name, g.file, &g.params, TypeArgs::Written(&written));
                            if pushed {
                                self.type_params.pop();
                            }
                            self.file = save;
                            (bound, true)
                        } else {
                            (self.bind_type_args(class.span, &g.name, g.file, &g.params, TypeArgs::Written(&[])), false)
                        }
                    }
                };
                let Some(args) = args else {
                    return;
                };
                let Some(k) = self.instantiate_class(class.span, &g, args, false) else { return };
                k
            }
        };
        self.set_base(name, &base);
    }

    /// The class a base expression constructs, and whether typing it failed.
    ///
    /// `class X extends make()` names no class, so what the base is comes from
    /// the value rather than the name, and three sources answer in order. The
    /// factory's own returns are first, `callable_returns` reading them off
    /// its body, because that names the class exactly and survives an
    /// annotation that widened the return to a base of it. The expression
    /// itself is second. The construct signature's own result is last, for a
    /// factory with no body anywhere for either to read:
    /// `declare const make: () => typeof Base` says what it makes, and
    /// `class X extends make()` used to report that it needed a concrete
    /// instance layout with one named two tokens away.
    ///
    /// One function because there are two callers, a local class and a module
    /// one, and they are the two halves this compiler writes by hand and can
    /// let disagree. They did: only one of them recorded the base signature
    /// against the right name.
    fn constructed_base(
        &mut self,
        expression: &'a Expression<'a>,
        type_arguments: Option<&'a TSTypeParameterInstantiation<'a>>,
        key: &str,
    ) -> (Option<String>, bool) {
        let actual = self.resolve_constructor_class(expression);
        let ty = match expression.without_parentheses() {
            Expression::Identifier(id)
                if let Some(sym) = self.sym_of(id)
                    && (self.a.ctor_values.contains_key(&sym)
                        || self.var_ty_of(sym).is_none_or(|t| matches!(t, Ty::Unknown | Ty::Error)))
                    && let Some(ann) = self.const_annotation_ty(sym) =>
            {
                ann
            }
            _ => self.tc_expr(expression, None),
        };
        if matches!(ty, Ty::Error) {
            return (None, true);
        }
        // `extends factory("tag")<{ reason: R }>` writes the construct
        // signature's own arguments on the clause. Read under them, the
        // signature answers the instance the class actually is rather than
        // the one at the bounds.
        let ty = match (&ty, type_arguments) {
            (Ty::Fn(sig), Some(written)) if sig.construct => {
                let members = sig.overloads.and_then(|set| self.generic_sets.get(&set).cloned());
                match members.and_then(|ms| ms.into_iter().flatten().next()) {
                    Some(member) => {
                        let written: Vec<&'a TSType<'a>> = written.params.iter().collect();
                        let depth = self.type_params.len();
                        self.type_params.extend(member.env.iter().cloned());
                        let bound = self.read_type_args(
                            super::generic::CallSite { span: expression.span(), node: None },
                            key,
                            &member.params,
                            member.file,
                            &written,
                            member.decl,
                            &[],
                            None,
                        );
                        let instantiated = bound.map(|args| {
                            let save = self.file;
                            self.file = member.file;
                            self.type_params.push(args);
                            let params = self.param_types(member.formal);
                            let ret = match member.decl.ret {
                                Some(t) => self.resolve(t),
                                None => Ty::Void,
                            };
                            self.type_params.pop();
                            self.file = save;
                            let mut inst = crate::ty::FnTy::with_rest(
                                params,
                                ret,
                                required_args(member.formal),
                                member.formal.rest.is_some(),
                            );
                            inst.construct = true;
                            inst.properties = sig.properties;
                            Ty::Fn(Arc::new(inst))
                        });
                        self.type_params.truncate(depth);
                        instantiated.unwrap_or(ty)
                    }
                    None => ty,
                }
            }
            _ => ty,
        };
        // A branded layout is a base too. `Context.Service<Self, S>()(id)`
        // answers `ServiceClass & { make }`, whose `new (_: never)` can never
        // be called and still says what a class extending it is made of. The
        // signature is the brand's, written back out: one parameter of
        // `never`, so a `new` through the derived class is refused the way
        // `tsc` refuses it, and the members are the whole layout, which for
        // that join is every static the base has and not the half the brand
        // was written on.
        let (sig, properties) = match ty {
            Ty::Fn(sig) => {
                let properties = sig.properties;
                (sig, properties)
            }
            Ty::Shape(idx) | Ty::Iface(idx) => match self.narrowest_brand(idx) {
                Some(ret) => {
                    let mut sig = crate::ty::FnTy::new(vec![Ty::Never], ret);
                    sig.construct = true;
                    sig.properties = Some(idx);
                    (Arc::new(sig), Some(idx))
                }
                None => return (None, false),
            },
            _ => return (None, false),
        };
        if !sig.construct {
            return (None, false);
        }
        self.a.class_base_signatures.insert(key.to_string(), (*sig).clone());
        let ret = sig.ret.inner().clone();
        let found = actual
            .or_else(|| self.constructor_class(expression))
            .or_else(|| match ret.clone() {
                Ty::Class(class) => Some(class),
                // The signature answers a layout with no class carrying it,
                // which is what a factory typed against an interface gives
                // back: `Context.Service<Self, S>()(id)` answers a
                // `ServiceClass` whose `new` is declared to make a
                // `ServiceClass.Shape`, and fourteen of Effect's classes
                // extend one. The layout is named, so a class standing for it
                // is a name for what is already there rather than a guess.
                Ty::Shape(idx) | Ty::Iface(idx) => Some(self.class_for_shape(idx, properties)),
                _ => None,
            });
        // What the signature declares beyond what the class the factory
        // returns carries is the derived class's own: `factory("tag")<{
        // reason: R }>` answers a class the factory built without `reason`,
        // which its constructor assigns onto the instance, and the class
        // extending it is declared to have it. Appended to the derived
        // class's own fields, so its layout is the base's and then these.
        //
        // Kept beside the class rather than written into it: a local class
        // resolves its base before its body is defined, and defining the
        // body writes the field list whole. `apply_base_extras` is where
        // both paths take them.
        //
        // Data the base has under no name at all: a method the signature
        // declares is one the class has as a method, `read()` on a
        // `Readable` the factory's class implements, and a field beside it
        // would be a second slot for the name.
        if let (Some(base), Ty::Shape(idx) | Ty::Iface(idx)) = (&found, &ret) {
            let this_bases = self.this_origins_of(*idx);
            let declared = self.a.shapes[*idx as usize].fields.clone();
            let target = Ty::Class(key.to_string());
            let mut memo = HashMap::default();
            let mut extras: Vec<Field> = Vec::new();
            for mut f in declared {
                let rebind_hit = !this_bases.is_empty()
                    && self.ty_mentions_any_shape(&f.ty, &this_bases, &mut HashSet::default());
                if rebind_hit {
                    f.ty = self.rebind_this_shapes(&f.ty, &this_bases, &target, &mut memo);
                }
                let member_keep = match self.class_member_up(base, &f.name, 0) {
                    None => None,
                    Some(ProjectionMember::Field(bf)) => Some(
                        rebind_hit
                            || (matches!(bf.ty, Ty::Str)
                                && matches!(f.ty, Ty::StrLit(_) | Ty::StrSet(_)))
                            || (matches!(bf.ty, Ty::Num) && matches!(f.ty, Ty::NumSet(_)))
                            || (matches!(bf.ty, Ty::Bool) && matches!(f.ty, Ty::BoolLit(_))),
                    ),
                    Some(_) => Some(false),
                };
                let keep = member_keep.unwrap_or_else(|| !self.class_proto_has_member(base, &f.name));
                if keep {
                    extras.push(f);
                }
            }
            if !extras.is_empty() {
                self.base_extras.insert(key.to_string(), extras);
            }
        }
        (found, false)
    }

    /// Whether `base` or an ancestor prototype already provides `name`.
    ///
    /// Walks `base` along both `ci.base` and `proto_parents` with a cycle guard,
    /// checking populated `ci.proto` / prototype members, per-instance
    /// `instance_proto` declarations, and registered `proto_objects` whose slots
    /// are populated later by `prototype_objects`.
    fn class_proto_has_member(&mut self, base: &str, name: &str) -> bool {
        let mut queue = std::collections::VecDeque::new();
        let mut seen: HashSet<String> = HashSet::default();
        queue.push_back((base.to_string(), false));
        while let Some((k, is_proto)) = queue.pop_front() {
            if !seen.insert(k.clone()) {
                continue;
            }
            let (has_member, next_base, instance_proto, proto_empty) = match self.a.classes.get(&k) {
                Some(ci) => {
                    let has = ci.proto.iter().any(|p| p.name == name)
                        || (is_proto
                            && (ci.methods.contains_key(name)
                                || ci.getters.contains_key(name)
                                || ci.setters.contains_key(name)));
                    (has, ci.base.clone(), ci.instance_proto.clone(), ci.proto.is_empty())
                }
                None => continue,
            };
            if has_member {
                return true;
            }
            if let Some((_, proto_ty)) = instance_proto {
                match proto_ty.inner() {
                    Ty::Shape(idx) | Ty::Iface(idx) => {
                        if self.a.shapes.get(*idx as usize).is_some_and(|s| s.field(name).is_some()) {
                            return true;
                        }
                    }
                    Ty::Class(pc) => {
                        queue.push_back((pc.clone(), true));
                    }
                    _ => {}
                }
                let proto_syms: Vec<SymbolId> = self
                    .a
                    .proto_ctors
                    .iter()
                    .filter_map(|(ctor_sym, (cls, _))| {
                        if *cls == k {
                            self.a.proto_ctor_proto_sym.get(ctor_sym).copied()
                        } else {
                            None
                        }
                    })
                    .collect();
                for proto_sym in proto_syms {
                    if self.proto_sym_has_member(proto_sym, name) {
                        return true;
                    }
                }
            }
            if proto_empty {
                let proto_nodes: Vec<NodeId> = self
                    .a
                    .proto_objects
                    .iter()
                    .filter_map(|(&node, cls)| (*cls == k).then_some(node))
                    .collect();
                for node in proto_nodes {
                    if self.proto_node_has_member(node, name) {
                        return true;
                    }
                }
            }
            if let Some(parent_base) = next_base {
                queue.push_back((parent_base, is_proto));
            }
            if let Some(proto_parent) = self.a.proto_parents.get(&k).cloned() {
                queue.push_back((proto_parent, true));
            }
        }
        false
    }

    fn proto_sym_has_member(&mut self, sym: SymbolId, name: &str) -> bool {
        let i = sym.index();
        let Some((pfile, unit)) = self.graph.units.iter().enumerate().rev().find(|(_, u)| i >= u.sym_base) else {
            return false;
        };
        let local = SymbolId::from_usize(i - unit.sym_base);
        let scoping = unit.semantic.scoping();
        if local.index() >= scoping.symbols_len() {
            return false;
        }
        let decl = scoping.symbol_declaration(local);
        let oxc_ast::AstKind::VariableDeclarator(d) = unit.semantic.nodes().kind(decl) else {
            return false;
        };
        self.proto_declarator_has_member(pfile as FileId, d, name)
    }

    fn proto_node_has_member(&mut self, node: NodeId, name: &str) -> bool {
        let Some((pfile, local)) = self
            .graph
            .units
            .iter()
            .enumerate()
            .find_map(|(i, u)| u.local_node_id(node).map(|l| (i as FileId, l)))
        else {
            return false;
        };
        match self.graph.unit(pfile).semantic.nodes().kind(local) {
            oxc_ast::AstKind::VariableDeclarator(d) => self.proto_declarator_has_member(pfile, d, name),
            oxc_ast::AstKind::AssignmentExpression(a) => self.proto_expr_has_member(pfile, &a.right, name),
            _ => false,
        }
    }

    fn proto_declarator_has_member(
        &mut self,
        file: FileId,
        d: &'a VariableDeclarator<'a>,
        name: &str,
    ) -> bool {
        if let BindingPattern::BindingIdentifier(id) = &d.id
            && self.checked_node_has_member(file, id.node_id(), name)
        {
            return true;
        }
        d.init.as_ref().is_some_and(|init| self.proto_expr_has_member(file, init, name))
    }

    fn proto_expr_has_member(&mut self, file: FileId, expr: &'a Expression<'a>, name: &str) -> bool {
        let inner = crate::infer::cast_inner(expr);
        if self.checked_node_has_member(file, inner.node_id(), name) {
            return true;
        }
        match inner {
            Expression::ObjectExpression(obj) => obj.properties.iter().any(|p| {
                matches!(
                    p,
                    ObjectPropertyKind::ObjectProperty(pr) if prop_name(&pr.key).as_deref() == Some(name)
                )
            }),
            Expression::CallExpression(c) => {
                matches!(
                    c.callee.without_parentheses(),
                    Expression::StaticMemberExpression(m)
                        if matches!(m.object.without_parentheses(), Expression::Identifier(obj) if obj.name == "Object")
                            && m.property.name == "create"
                ) && c
                    .arguments
                    .first()
                    .and_then(|a| a.as_expression())
                    .is_some_and(|arg| self.checked_node_has_member(file, arg.without_parentheses().node_id(), name))
            }
            _ => false,
        }
    }

    fn checked_node_has_member(&mut self, file: FileId, node: NodeId, name: &str) -> bool {
        let saved_file = std::mem::replace(&mut self.file, file);
        let found = self.checked_type(node).is_some_and(|t| {
            let props = self.checked().checker.object_view(t).properties;
            props.iter().any(|p| {
                p.name == name
                    || self
                        .checked()
                        .checker
                        .known_symbol_of_property(&p.name)
                        .is_some_and(|k| name.strip_prefix("@@") == Some(k))
            })
        });
        self.file = saved_file;
        found
    }

    fn this_origins_of(&self, idx: u32) -> Vec<u32> {
        let mut out = Vec::new();
        if self.shapes_with_this.contains(&idx) {
            out.push(idx);
        }
        if let Some(origins) = self.shape_this_origins.get(&idx) {
            for &o in origins {
                if !out.contains(&o) {
                    out.push(o);
                }
            }
        }
        out
    }

    fn propagate_this_origins(&mut self, target: u32, sources: &[u32]) {
        let mut origins = Vec::new();
        for &s in sources {
            for o in self.this_origins_of(s) {
                if o != target && !origins.contains(&o) {
                    origins.push(o);
                }
            }
        }
        if !origins.is_empty() {
            let entry = self.shape_this_origins.entry(target).or_default();
            for o in origins {
                if !entry.contains(&o) {
                    entry.push(o);
                }
            }
        }
    }

    fn ty_mentions_any_shape(&self, ty: &Ty, shapes: &[u32], visited: &mut HashSet<(u8, u32)>) -> bool {
        match ty {
            Ty::Shape(s) | Ty::Iface(s) => {
                if shapes.contains(s) {
                    return true;
                }
                if !visited.insert((0, *s)) {
                    return false;
                }
                let Some(sh) = self.a.shapes.get(*s as usize) else {
                    return false;
                };
                sh.fields
                    .iter()
                    .any(|f| self.ty_mentions_any_shape(&f.ty, shapes, visited))
                    || sh
                        .index_value
                        .as_ref()
                        .is_some_and(|v| self.ty_mentions_any_shape(v, shapes, visited))
                    || sh
                        .brands
                        .iter()
                        .any(|b| self.ty_mentions_any_shape(b, shapes, visited))
            }
            Ty::Opt(inner, _)
            | Ty::Array(inner)
            | Ty::ArrayMin(inner, _)
            | Ty::Dict(inner)
            | Ty::Set(inner)
            | Ty::Promise(inner)
            | Ty::Iter(inner)
            | Ty::AsyncGen(inner)
            | Ty::ReadableStream(inner)
            | Ty::WritableStream(inner)
            | Ty::StreamReader(inner)
            | Ty::StreamWriter(inner)
            | Ty::StreamController(inner)
            | Ty::TransformController(inner)
            | Ty::Group(inner)
            | Ty::Awaitable(inner)
            | Ty::AsyncLocalStorage(inner)
            | Ty::PortEvent(inner)
            | Ty::RowIter(inner)
            | Ty::PgStatement(inner)
            | Ty::Statement(inner) => self.ty_mentions_any_shape(inner, shapes, visited),
            Ty::TransformStream(a, b)
            | Ty::Worker(a, b)
            | Ty::MessagePort(a, b)
            | Ty::MessageChannel(a, b)
            | Ty::Map(a, b) => {
                self.ty_mentions_any_shape(a, shapes, visited)
                    || self.ty_mentions_any_shape(b, shapes, visited)
            }
            Ty::Indexed { object, value } => {
                self.ty_mentions_any_shape(object, shapes, visited)
                    || self.ty_mentions_any_shape(value, shapes, visited)
            }
            Ty::Gen(y, r, s) => {
                self.ty_mentions_any_shape(y, shapes, visited)
                    || self.ty_mentions_any_shape(r, shapes, visited)
                    || self.ty_mentions_any_shape(s, shapes, visited)
            }
            Ty::Fn(f) => {
                f.params
                    .iter()
                    .any(|p| self.ty_mentions_any_shape(p, shapes, visited))
                    || self.ty_mentions_any_shape(&f.ret, shapes, visited)
                    || f.this_param
                        .as_ref()
                        .is_some_and(|tp| self.ty_mentions_any_shape(tp, shapes, visited))
            }
            Ty::Tuple(items) => items
                .iter()
                .any(|e| self.ty_mentions_any_shape(e, shapes, visited)),
            Ty::OpenTuple(o) => {
                self.ty_mentions_any_shape(&o.array, shapes, visited)
                    || o.head
                        .iter()
                        .any(|e| self.ty_mentions_any_shape(e, shapes, visited))
                    || self.ty_mentions_any_shape(&o.rest, shapes, visited)
            }
            Ty::Sum(i) => {
                if !visited.insert((1, *i)) {
                    return false;
                }
                self.a.sums.get(*i as usize).is_some_and(|s| {
                    s.members
                        .iter()
                        .any(|m| self.ty_mentions_any_shape(m, shapes, visited))
                })
            }
            _ => false,
        }
    }

    fn rebind_this_shapes(
        &mut self,
        ty: &Ty,
        from_shapes: &[u32],
        target: &Ty,
        memo: &mut HashMap<u32, u32>,
    ) -> Ty {
        match ty {
            Ty::Opt(inner, n) => {
                let mapped = self.rebind_this_shapes(inner, from_shapes, target, memo);
                if mapped == **inner {
                    ty.clone()
                } else {
                    mapped.opt_with(*n)
                }
            }
            Ty::Shape(s) | Ty::Iface(s) => {
                let s = *s;
                let is_iface = matches!(ty, Ty::Iface(_));
                if from_shapes.contains(&s) {
                    return target.clone();
                }
                if let Some(&mapped) = memo.get(&s) {
                    return if is_iface { Ty::Iface(mapped) } else { Ty::Shape(mapped) };
                }
                if !self.ty_mentions_any_shape(ty, from_shapes, &mut HashSet::default()) {
                    return ty.clone();
                }
                let cloned = self.a.shapes[s as usize].clone();
                let orig_fields = cloned.fields.clone();
                let orig_index = cloned.index_value.clone();
                let orig_brands = cloned.brands.clone();
                let new_idx = self.a.shapes.len() as u32;
                self.a.shapes.push(cloned);
                memo.insert(s, new_idx);
                let new_fields: Vec<Field> = orig_fields
                    .into_iter()
                    .map(|mut f| {
                        f.ty = self.rebind_this_shapes(&f.ty, from_shapes, target, memo);
                        f
                    })
                    .collect();
                let new_index =
                    orig_index.map(|iv| self.rebind_this_shapes(&iv, from_shapes, target, memo));
                let new_brands: Vec<Ty> = orig_brands
                    .iter()
                    .map(|b| self.rebind_this_shapes(b, from_shapes, target, memo))
                    .collect();
                if let Some((origin_name, origin_args)) = self.a.shape_origin.get(&s).cloned() {
                    let new_args: Vec<Ty> = origin_args
                        .iter()
                        .map(|a| self.rebind_this_shapes(a, from_shapes, target, memo))
                        .collect();
                    self.a.shape_origin.insert(new_idx, (origin_name, new_args));
                }
                if let Some((dfile, dnode, dargs)) = self.shape_declarations.get(&s).cloned() {
                    let new_args: Vec<Ty> = dargs
                        .iter()
                        .map(|a| self.rebind_this_shapes(a, from_shapes, target, memo))
                        .collect();
                    self.shape_declarations.insert(new_idx, (dfile, dnode, new_args));
                }
                let sh = &mut self.a.shapes[new_idx as usize];
                sh.fields = new_fields;
                sh.index_value = new_index;
                sh.brands = new_brands;
                if is_iface { Ty::Iface(new_idx) } else { Ty::Shape(new_idx) }
            }
            Ty::Fn(f) => {
                let mut next = (**f).clone();
                let mut changed = false;
                for p in &mut next.params {
                    let m = self.rebind_this_shapes(p, from_shapes, target, memo);
                    if m != *p {
                        *p = m;
                        changed = true;
                    }
                }
                let ret = self.rebind_this_shapes(&next.ret, from_shapes, target, memo);
                if ret != next.ret {
                    next.ret = ret;
                    changed = true;
                }
                if let Some(tp) = &next.this_param {
                    let m = self.rebind_this_shapes(tp, from_shapes, target, memo);
                    if m != **tp {
                        next.this_param = Some(Arc::new(m));
                        changed = true;
                    }
                }
                if changed { Ty::Fn(Arc::new(next)) } else { ty.clone() }
            }
            Ty::Gen(y, r, s) => {
                let ny = self.rebind_this_shapes(y, from_shapes, target, memo);
                let nr = self.rebind_this_shapes(r, from_shapes, target, memo);
                let ns = self.rebind_this_shapes(s, from_shapes, target, memo);
                if ny == **y && nr == **r && ns == **s {
                    ty.clone()
                } else {
                    Ty::Gen(Arc::new(ny), Arc::new(nr), Arc::new(ns))
                }
            }
            Ty::Array(e) => {
                let ne = self.rebind_this_shapes(e, from_shapes, target, memo);
                if ne == **e { ty.clone() } else { Ty::Array(Arc::new(ne)) }
            }
            Ty::Iter(e) => {
                let ne = self.rebind_this_shapes(e, from_shapes, target, memo);
                if ne == **e { ty.clone() } else { Ty::Iter(Arc::new(ne)) }
            }
            Ty::AsyncGen(e) => {
                let ne = self.rebind_this_shapes(e, from_shapes, target, memo);
                if ne == **e { ty.clone() } else { Ty::AsyncGen(Arc::new(ne)) }
            }
            Ty::Promise(e) => {
                let ne = self.rebind_this_shapes(e, from_shapes, target, memo);
                if ne == **e { ty.clone() } else { Ty::Promise(Arc::new(ne)) }
            }
            Ty::Dict(e) => {
                let ne = self.rebind_this_shapes(e, from_shapes, target, memo);
                if ne == **e { ty.clone() } else { Ty::Dict(Arc::new(ne)) }
            }
            Ty::Set(e) => {
                let ne = self.rebind_this_shapes(e, from_shapes, target, memo);
                if ne == **e { ty.clone() } else { Ty::Set(Arc::new(ne)) }
            }
            Ty::Map(k, v) => {
                let nk = self.rebind_this_shapes(k, from_shapes, target, memo);
                let nv = self.rebind_this_shapes(v, from_shapes, target, memo);
                if nk == **k && nv == **v { ty.clone() } else { Ty::Map(Arc::new(nk), Arc::new(nv)) }
            }
            Ty::Indexed { object, value } => {
                let no = self.rebind_this_shapes(object, from_shapes, target, memo);
                let nv = self.rebind_this_shapes(value, from_shapes, target, memo);
                if no == **object && nv == **value {
                    ty.clone()
                } else {
                    Ty::Indexed { object: Arc::new(no), value: Arc::new(nv) }
                }
            }
            Ty::Tuple(items) => {
                let mut next = items.clone();
                let mut changed = false;
                for item in next.iter_mut() {
                    let m = self.rebind_this_shapes(item, from_shapes, target, memo);
                    if m != *item {
                        *item = m;
                        changed = true;
                    }
                }
                if changed { Ty::Tuple(next) } else { ty.clone() }
            }
            Ty::Sum(i) => {
                let i = *i;
                if !self.ty_mentions_any_shape(ty, from_shapes, &mut HashSet::default()) {
                    return ty.clone();
                }
                let sum_key = u32::MAX - i;
                if let Some(&mapped) = memo.get(&sum_key) {
                    return Ty::Sum(mapped);
                }
                let Some(members) = self.a.sums.get(i as usize).map(|s| s.members.clone()) else {
                    return ty.clone();
                };
                let reserved = self.a.sums.len() as u32;
                self.a.sums.push(SumInfo { members: Vec::new() });
                memo.insert(sum_key, reserved);
                let mut changed = false;
                let mut mapped = Vec::with_capacity(members.len());
                for m in &members {
                    let nm = self.rebind_this_shapes(m, from_shapes, target, memo);
                    if nm != *m {
                        changed = true;
                    }
                    mapped.push(nm);
                }
                if changed {
                    self.a.sums[reserved as usize].members = mapped;
                    self.note_sum(reserved);
                    Ty::Sum(reserved)
                } else {
                    memo.insert(sum_key, i);
                    ty.clone()
                }
            }
            _ => ty.clone(),
        }
    }

    /// The fields a class's base signature declared beyond the class it
    /// answers, made the class's own: `constructed_base` says why.
    pub(super) fn apply_base_extras(&mut self, key: &str) {
        let Some(extras) = self.base_extras.remove(key) else { return };
        if let Some(c) = self.a.classes.get_mut(key) {
            for f in extras {
                if !c.fields.iter().any(|d| d.name == f.name)
                    && !c.methods.contains_key(&f.name)
                    && !c.getters.contains_key(&f.name)
                    && !c.setters.contains_key(&f.name)
                {
                    c.fields.push(f);
                }
            }
        }
    }

    /// The annotation a `const` was declared with, resolved where it was
    /// written. `None` where there is none, or where resolving it reported
    /// something: `tc_var_decl` reports that where the file is walked, and a
    /// second copy from here would name the same line twice.
    fn const_annotation_ty(&mut self, sym: SymbolId) -> Option<Ty> {
        let init = self.const_initializers.get(&sym).copied()?;
        let annotation = init.annotation?;
        let saved_file = std::mem::replace(&mut self.file, init.file);
        let saved_types = std::mem::take(&mut self.type_params);
        let before = self.errors.len();
        let t = self.resolve(&annotation.type_annotation);
        let clean = self.errors.len() == before;
        self.errors.truncate(before);
        self.type_params = saved_types;
        self.file = saved_file;
        clean.then_some(t)
    }

    /// The brand that says most about what a layout constructs: the one every
    /// other brand it carries would take. `Opaque<Self, S>` carries its own
    /// `S["Type"] & Brand` and the `{}` it inherits from `Bottom`, and a class
    /// extending one is made of the first.
    fn narrowest_brand(&mut self, idx: u32) -> Option<Ty> {
        let brands = self.a.shapes.get(idx as usize)?.brands.clone();
        let narrowest = brands
            .iter()
            .find(|b| brands.iter().all(|o| o == *b || self.compatible_strict(b, o)))
            .or(brands.first())?;
        Some(narrowest.clone())
    }

    /// A class standing for the layout a construct signature answers.
    ///
    /// One per layout and cached, so two bases over one instance type are one
    /// class: `instanceof` is a comparison against a constant here, and two
    /// would make it two.
    ///
    /// It has no constructor of its own, which is the truth about it: the
    /// value that constructs one is the factory's result, and
    /// `class_base_signatures` is what a `new` through the derived class is
    /// checked against.
    fn class_for_shape(&mut self, idx: u32, properties: Option<u32>) -> String {
        if let Some(name) = self.shape_classes.get(&(idx, properties)) {
            return name.clone();
        }
        let shape = &self.a.shapes[idx as usize];
        let stem = shape.name.clone().unwrap_or_else(|| format!("layout{idx}"));
        let fields = shape.fields.clone();
        // Sanitised whole rather than only the stem: the name reaches the IR,
        // where a `#` is not a character an identifier may start with.
        let name = self.unique(&sanitise_name(&format!("{stem}$instance")));
        self.shape_classes.insert((idx, properties), name.clone());
        let mut info = blank_class(name.clone());
        info.fields = fields;
        // What the constructor value carries beside constructing: a member on
        // the interface that is not its `new` is a static, which is where
        // `Context.Service`'s `key` is and what a derived class reads through
        // its own name. Keyed with the instance layout rather than beside it,
        // because two factories may answer one instance type with different
        // members of their own.
        if let Some(props) = properties {
            info.statics = self.a.shapes[props as usize].fields.clone();
        }
        info.polymorphic = true;
        self.a.class_order.push(name.clone());
        self.a.classes.insert(name.clone(), info);
        self.a.shape_classes.insert(name.clone());
        self.defined.insert(name.clone());
        name
    }

    fn set_base(&mut self, name: &str, base: &str) {
        if let Some(c) = self.a.classes.get_mut(name) {
            c.base = Some(base.to_string());
            c.polymorphic = true;
        }
        // A synthesised class has to mark its base itself: the pass that does
        // it walks the classes the program declares, and an instantiation is
        // not one of those.
        if let Some(b) = self.a.classes.get_mut(base) {
            b.polymorphic = true;
        }
    }

    /// The signatures `collect_fns` read while a class they name had its
    /// base still to resolve, read again now that every base is.
    /// A signature read while some of what it names has no type yet, and
    /// whether it has to be read again once that has one.
    ///
    /// The first reading stands a name with no type at a guess, and what it
    /// reports about the guess is not about the program: `home =
    /// builtin.os.homedir()` over an imported `const builtin = {} as Builtin`
    /// was refused for a `number` having no `os`. The second reading says
    /// whatever is true, so the first one's refusals are taken back.
    fn provisionally<T>(&mut self, read: impl FnOnce(&mut Self) -> T) -> (T, bool) {
        let outer = std::mem::take(&mut self.sig_deferred);
        let mark = self.error_mark();
        let read = read(self);
        let again = std::mem::replace(&mut self.sig_deferred, outer);
        if again {
            self.rollback_errors(mark);
        }
        (read, again)
    }

    pub(super) fn resolve_deferred_sigs(&mut self) {
        let saved_file = self.file;
        for (which, file, f) in std::mem::take(&mut self.deferred_sigs) {
            if !self.evaluated.contains(&file) {
                continue;
            }
            self.file = file;
            let saved_method = match &which {
                DeferredSig::Method(class, _) => {
                    let saved_tparams = self.class_args.get(class).cloned().map(|args| {
                        let prev = self.type_params.len();
                        self.type_params.push(args);
                        prev
                    });
                    let saved_defining = self.defining_class.replace(class.clone());
                    self.this_sym.push(Ty::Class(class.clone()));
                    Some((saved_tparams, saved_defining))
                }
                DeferredSig::Fn(_) => None,
            };
            let params = self.param_types(&f.params);
            let declared = match &f.return_type {
                Some(a) => self.resolve(&a.type_annotation),
                None => Ty::Void,
            };
            if let Some((saved_tparams, saved_defining)) = saved_method {
                self.this_sym.pop();
                self.defining_class = saved_defining;
                if let Some(prev) = saved_tparams {
                    self.type_params.truncate(prev);
                }
            }
            let ret = if f.generator { Ty::Void } else { unwrap_async(declared, f.r#async) };
            let sig = match which {
                DeferredSig::Fn(name) => self.a.fns.get_mut(&name),
                DeferredSig::Method(class, name) => {
                    self.a.classes.get_mut(&class).and_then(|c| c.methods.get_mut(&name))
                }
            };
            if let Some(sig) = sig {
                sig.params = params;
                let args_use = sig.arguments_use();
                sig.rest = super::argument_tail(&mut sig.params, f.params.rest.is_some(), args_use);
                sig.param_repr.resize(sig.params.len(), Repr::Int);
                sig.ret = ret;
            }
        }
        self.file = saved_file;
    }

    pub(super) fn resolve_base_expressions(&mut self) {
        let saved_file = self.file;
        let saved_scope = self.scope;
        for key in std::mem::take(&mut self.pending_bases) {
            let (file, scope, class) = self.class_sources[&key];
            let evaluated = self.evaluated.contains(&file);
            self.file = file;
            self.scope = scope;
            // A class in a file nothing evaluates is a type and never a
            // value, so it has no runtime constructor to hold; still resolve
            // its base expression quietly so `class_base_signatures` and
            // inherited static/instance layout are available to `typeof` and
            // type queries from evaluated files.
            let saved_quiet = (!evaluated).then(|| {
                let prev_quiet = std::mem::replace(&mut self.quiet, true);
                let prev_errors = self.quiet_errors;
                (prev_quiet, prev_errors)
            });
            let heritage = class.heritage.as_ref().unwrap();
            let saved_tparams = self.class_args.get(&key).cloned().map(|args| {
                let prev = self.type_params.len();
                self.type_params.push(args);
                prev
            });
            let (base, refused) =
                self.constructed_base(&heritage.expression, heritage.type_arguments.as_deref(), &key);
            if let Some(prev) = saved_tparams {
                self.type_params.truncate(prev);
            }
            if !refused {
                if let Some(base) = base {
                    self.invalidate_flattened(&key);
                    self.set_base(&key, &base);
                    self.apply_base_extras(&key);
                    if evaluated && !class.declare {
                        self.register_class_closure(&key, Vec::new(), None, true);
                    }
                } else if evaluated && !self.graph.unit(self.file).declaration && !class.declare {
                    // A class a declaration file declares is a type there and
                    // never a layout: its value cannot cross the boundary and an
                    // ambient specifier answers no value import at all, so nothing
                    // constructs one and no offsets are ever read. `@types/node`
                    // writing `class Stream extends EventEmitter` over a surface
                    // this compiler holds in its table rather than as a class is
                    // thirty-three of those, and refusing them stopped programs
                    // that name no stream. What the class does not inherit is
                    // answered where a member is read, by name.
                    self.err(heritage.expression.span(), "this base constructor needs a concrete instance layout");
                }
            }
            if let Some((prev_quiet, prev_errors)) = saved_quiet {
                self.quiet = prev_quiet;
                self.quiet_errors = prev_errors;
            }
        }
        // A directly named subclass still inherits the evaluated constructor
        // of its base. Give the entire derived chain a definition-time value.
        loop {
            let derived: Vec<String> = self.class_sources.iter().filter(|(key, (file, _, class))| {
                self.evaluated.contains(file)
                    && !class.declare
                    && !self.a.class_closures.contains_key(*key)
                    && self.a.classes.get(*key).and_then(|c| c.base.as_ref())
                        .is_some_and(|base| self.a.class_closures.contains_key(base))
            }).map(|(key, _)| key.clone()).collect();
            if derived.is_empty() { break; }
            for key in derived { self.register_class_closure(&key, Vec::new(), None, true); }
        }
        self.file = saved_file;
        self.scope = saved_scope;
    }

    fn register_class_closure(&mut self, key: &str, captures: Vec<SymbolId>, binding: Option<SymbolId>, global: bool) {
        let (file, scope, class) = self.class_sources[key];
        let constructor_field = format!("#constructor${key}");
        let ty = Ty::Fn(Arc::new(self.a.classes[key].constructor_type()));
        self.a.classes.get_mut(key).unwrap().fields.push(Field {
            optional: false,
            name: constructor_field.clone(), ty, repr: Repr::F64,
        });
        self.a.class_closures.insert(key.to_string(), ClassClosure {
            file, scope, node: class.node_id(), global,
            captures, binding, constructor_field,
        });
    }

    /// One class's members, against the name its `ClassInfo` is filed under.
    ///
    /// Separate from `define_classes` because an instantiation names a class
    /// the declaration does not: `Box<string>` and `Box<number>` are one piece
    /// of syntax and two layouts, so what the members are read into comes from
    /// the caller.
    pub(super) fn define_class(&mut self, class: &'a Class<'a>, local: &str, name: &str) {
        let name = name.to_string();
        self.defined.insert(name.clone());
        self.defining.insert(name.clone());
        // Read again, the class holds its own members only, so whatever
        // merged it with its base before has to merge it again.
        self.flattened.remove(&name);
        {
            // A JavaScript class carries no annotations, so where one is
            // declared beside it the members take their types from there. It
            // is `typed_by` for a class, and the reason it exists is that a
            // published `.js` declares its exported classes and describes
            // their members nowhere else.
            let declared = self.class_typed_by(local);
            let mut fields: Vec<Field> = Vec::new();
            let mut hidden: HashSet<String> = HashSet::default();
            let mut methods = HashMap::default();
            let mut getters = HashMap::default();
            let mut setters = HashMap::default();
            let mut ctor = None;
            let mut ctor_fn: Option<&'a Function<'a>> = None;
            let mut ctor_repr = vec![];
            let mut ctor_min = 0usize;
            let mut ctor_rest = false;
            let mut ctor_length = 0usize;
            let mut statics: Vec<Field> = Vec::new();
            let mut static_methods: HashMap<String, String> = HashMap::default();
            let mut static_getters: HashMap<String, String> = HashMap::default();
            let mut static_setters: HashMap<String, String> = HashMap::default();
            let mut class_index_value: Option<Ty> = None;
            // A member with no body: `abstract m(): number;`. There is a
            // signature to type a call against and no symbol to call, so the
            // vtable holds null and only a subclass that writes one makes the
            // class instantiable.
            let mut abstract_members: Vec<VSlot> = Vec::new();
            enum ThisDefaultMember<'a> {
                Ctor { f: &'a Function<'a>, defer_js: bool },
                Method { mname: String, f: &'a Function<'a>, defer_js: bool, already_deferred: bool },
                Setter { pname: String, f: &'a Function<'a> },
            }
            let mut this_default_members: Vec<ThisDefaultMember<'a>> = Vec::new();
            let saved_defining = self.defining_class.replace(name.to_string());
            // A method declared without a body beside one that has a body is
            // an overload signature, not an abstract member: the set says
            // which calls the name accepts and the body is what runs. A class
            // with no body for the name at all is abstract in the usual way.
            let mut implemented: HashSet<String> = HashSet::default();
            let mut implemented_static: HashSet<String> = HashSet::default();
            for el in &class.body.body {
                if let ClassElement::MethodDefinition(m) = el
                    && m.value.body.is_some()
                    && m.r#static
                    && let Some(n) = self.key_name(&m.key)
                {
                    implemented_static.insert(n);
                    continue;
                }
                if let ClassElement::MethodDefinition(m) = el
                    && m.value.body.is_some()
                {
                    // A constructor's overloads are filed under the same rule
                    // and under `constructor`, which no method may be called.
                    if m.kind == MethodDefinitionKind::Constructor {
                        implemented.insert("constructor".to_string());
                    } else if m.kind == MethodDefinitionKind::Method
                        && let Some(n) = self.key_name(&m.key)
                    {
                        implemented.insert(n);
                    }
                }
            }
            for el in &class.body.body {
                match el {
                    ClassElement::PropertyDefinition(p) => {
                        let Some(fname) = self.key_name(&p.key) else {
                            self.err(
                                p.span,
                                "a computed field name is a name only where its type is one \
                                 literal; this one has no name until the program runs, so \
                                 there is no slot for it to be at",
                            );
                            continue;
                        };
                        let mut ty = match (&p.type_annotation, self.declared_field(declared, p)) {
                            (Some(a), _) => self.resolve(&a.type_annotation),
                            (None, Some(t)) => t,
                            // A field written with a literal beside it says
                            // what it holds: `#n = 0` is a `number` and needs
                            // no annotation to say so. Only a literal, because
                            // a layout is settled here and typing an arbitrary
                            // expression would ask about classes and functions
                            // this pass has not reached yet.
                            // What an initialiser says the field holds,
                            // where it says it by being looked at.
                            //
                            // `readonly _tag = "Declaration"` is the literal
                            // and not `string`, which is `tsc`'s rule for a
                            // `readonly` field: nothing may write it, so the
                            // one value it was given is the whole of what it
                            // holds. That is what makes a class a member of a
                            // discriminated union, `_tag` being a literal in
                            // every arm and a different one in each. A field
                            // a program may write widens, the way a `let`
                            // does.
                            //
                            // A name bound to a string is the same answer one
                            // step further, which `readonly [TypeId] = TypeId`
                            // is: the name and the value are one brand.
                            (None, None) => {
                                let v = p.value.as_ref();
                                let lit = v.filter(|_| p.readonly).and_then(|e| written_literal(e));
                                // A `readonly` field initialised from a `const` string
                                // literal preserves its literal type (matching `tsc`),
                                // while mutable fields widen to `string` / `number`.
                                let named = v.and_then(|e| {
                                    if p.readonly
                                        && let Some(t) = self.readonly_key_ty(e)
                                    {
                                        return Some(t);
                                    }
                                    self.written_key(e).map(|_| self.written_key_ty(e))
                                });
                                let read = lit
                                    .or_else(|| v.and_then(|e| literal_ty(e)))
                                    .or(named)
                                    .or_else(|| v.and_then(|e| self.self_describing_fn(e)));
                                match read {
                                    Some(t) => t,
                                    // Held rather than reported. Typing an
                                    // arbitrary initialiser here would ask
                                    // about classes and functions this pass
                                    // has not reached, and by the time every
                                    // file is declared the question is an
                                    // ordinary one; `infer_member_types` asks
                                    // it and whatever is still the recovery
                                    // type is refused after.
                                    None if p.value.is_some() => {
                                        self.pending_fields.push((
                                            name.to_string(),
                                            fname.clone(),
                                            p.r#static,
                                            self.file,
                                            p.span,
                                        ));
                                        Ty::Error
                                    }
                                    None => {
                                        self.err(
                                            p.span,
                                            "a field needs a type annotation, or an \
                                             initialiser simple enough to read one from",
                                        );
                                        Ty::Error
                                    }
                                }
                            }
                        };
                        // `label?: string` on a class is `string | undefined`,
                        // the same as it is on the interface beside it, and
                        // only the interface said so. A field nobody assigns
                        // is `undefined` at run time, so reading one typed
                        // `string` handed `console.log` whatever the slot held
                        // and the program died in the runtime rather than
                        // here. `count?: number` was the quieter half: it read
                        // `0` where node prints `undefined`.
                        //
                        // `label!: string` is the opposite promise, that a
                        // path this compiler cannot see does the assigning,
                        // and it stays what it says.
                        if p.optional && !p.definite {
                            ty = ty.opt_with(Nullish::UNDEF);
                        }
                        // `declare label?: string` defines nothing, so an
                        // object has the property once something writes it
                        // and not before, which only the object can say,
                        // through whatever view enumerates it.
                        if p.declare && p.optional && !p.r#static {
                            self.a.observed_class_properties.insert(name.to_string());
                        }
                        if p.r#static {
                            statics.push(Field { optional: p.optional, name: fname, ty, repr: Repr::Int });
                        } else {
                            fields.push(Field { optional: p.optional, name: fname, ty, repr: Repr::Int });
                        }
                    }
                    // A static accessor is a static function under a name of
                    // its own, the getter taking nothing and the setter the
                    // value; reading or writing the property is a call.
                    ClassElement::MethodDefinition(m)
                        if m.r#static && matches!(m.kind, MethodDefinitionKind::Get | MethodDefinitionKind::Set) =>
                    {
                        let f = &m.value;
                        let Some(pname) = self.key_name(&m.key) else {
                            self.err(m.span, COMPUTED_NAME);
                            continue;
                        };
                        let is_get = m.kind == MethodDefinitionKind::Get;
                        let prefix = if is_get { "get$" } else { "set$" };
                        let (params, ret) = match self.declared_member(declared, &name, m) {
                            Some((p, r, _)) => (p, if is_get { r.unwrap_or(Ty::Void) } else { Ty::Void }),
                            None => {
                                let p = self.param_types(&f.params);
                                // Unannotated, the getter's answer is what its body
                                // returns, which `infer_members` reads as it does an
                                // instance getter's.
                                let r = match (&f.return_type, is_get) {
                                    (Some(a), true) => self.resolve(&a.type_annotation),
                                    _ => Ty::Void,
                                };
                                (p, r)
                            }
                        };
                        let n = params.len();
                        let key = format!("{name}.static.{prefix}{pname}");
                        let ll = format!("@ts.{name}.static.{prefix}{}", symbolic(&pname));
                        if is_get {
                            static_getters.insert(pname.clone(), key.clone());
                        } else {
                            static_setters.insert(pname.clone(), key.clone());
                        }
                        let receiver = self.static_receiver(class, &name, f);
                        let args_use = GenericSyntax::Fn(f).arguments_use();
                        self.a.fns.insert(
                            key,
                            FnSig {
                                function_kind: crate::ty::FunctionKind::NonConstructor,
                                reads_arguments: args_use != super::ArgumentsUse::None,
                                arguments_length_only: args_use == super::ArgumentsUse::LengthOnly,
                                min_args: required_args(&f.params),
                                rest: false,
                                is_async: false,
                                is_generator: false,
                                yields: Ty::Void, sent: Ty::Unknown,
                                ll_name: ll,
                                params,
                                ret,
                                param_repr: vec![Repr::Int; n],
                                ret_repr: Repr::Int,
                                receiver, properties: None, predicate: None,
                            }.with_argument_tail(),
                        );
                    }
                    ClassElement::MethodDefinition(m) if m.r#static => {
                        let f = &m.value;
                        let Some(mname) = self.key_name(&m.key) else {
                            self.err(m.span, COMPUTED_NAME);
                            continue;
                        };
                        // Type parameters of its own make it a generic
                        // function under the key statics are filed by: a
                        // static takes no receiver, so nothing about it needs
                        // a path of its own. Read before the signature,
                        // because `T` means nothing until a call says what it
                        // is and resolving the parameters reported it as an
                        // unknown type.
                        if let Some(ps) = &f.type_parameters {
                            let key = format!("{name}.static.{mname}");
                            static_methods.insert(mname.clone(), key.clone());
                            self.generic_statics.insert(
                                key.clone(),
                                crate::infer::GenericFn {
                                    file: self.file,
                                    name: key,
                                    params: type_params_of(ps),
                                    decl: crate::infer::GenericSyntax::Fn(f),
                                    body: None,
                                    inner: Vec::new(),
                                },
                            );
                            continue;
                        }
                        // An overload signature, recorded as a call shape
                        // the static accepts and not registered: the
                        // implementation is the one with a body to call, and
                        // registering this would have replaced it.
                        if f.body.is_none() && implemented_static.contains(&mname) {
                            let params = self.param_types(&f.params);
                            let ret = match &f.return_type {
                                Some(a) => unwrap_async(self.resolve(&a.type_annotation), f.r#async),
                                None => Ty::Void,
                            };
                            let over = Overload {
                                predicate: self.predicate_of(f.return_type.as_deref(), &f.params),
                                params,
                                min_args: required_args(&f.params),
                                rest: f.params.rest.is_some(),
                                ret,
                            };
                            let key = format!("{name}.static.{mname}");
                            let gm = self.generic_member(
                                f.type_parameters.as_deref(),
                                &f.params,
                                f.return_type.as_deref().map(|r| &r.type_annotation),
                            );
                            self.a
                                .overloads
                                .entry(key.clone())
                                .or_default()
                                .push(over);
                            self.generic_overloads
                                .entry(key)
                                .or_default()
                                .push(gm);
                            continue;
                        }
                        let is_js = self.graph.unit(self.file).program.source_type.is_javascript();
                        let ((params, ret, min_args, missing), again) = self.provisionally(|me| match me.declared_member(declared, &name, m) {
                            Some((p, r, min)) => (p, r.unwrap_or(Ty::Void), min, Vec::new()),
                            None => {
                                let mut missing = Vec::new();
                                let p = if is_js && f.body.is_some() {
                                    me.param_types_where(&f.params, &mut missing)
                                } else {
                                    me.param_types(&f.params)
                                };
                                let r = match &f.return_type {
                                    Some(a) => me.resolve(&a.type_annotation),
                                    None => Ty::Void,
                                };
                                (p, r, required_args(&f.params), missing)
                            }
                        });
                        let n = params.len();
                        // A static and an instance method may share a name, so
                        // the two cannot share a symbol. The signature lives in
                        // `fns` like any other function's, which is what makes
                        // the representation fixpoint reach it.
                        let key = format!("{name}.static.{mname}");
                        if !missing.is_empty() {
                            self.defer_params(key.clone(), missing);
                        }
                        if again {
                            self.deferred_sigs.push((DeferredSig::Fn(key.clone()), self.file, f));
                        }
                        static_methods.insert(mname.clone(), key.clone());
                        let (yields, returned, sent) = self.yields_of(&ret, f.generator, f.r#async, m.span);
                        let ret = if f.generator { returned } else { unwrap_async(ret, f.r#async) };
                        // The key is the name the tables are searched by and
                        // the symbol is what the assembler reads, so a member
                        // a computed key named goes through `symbolic` for the
                        // second and keeps its own spelling for the first.
                        let ll = format!("@ts.{name}.static.{}", symbolic(&mname));
                        let receiver = self.static_receiver(class, &name, f);
                        let args_use = GenericSyntax::Fn(f).arguments_use();
                        self.a.fns.insert(
                            key.clone(),
                            FnSig {
                                function_kind: crate::ty::FunctionKind::NonConstructor,
                                reads_arguments: args_use != super::ArgumentsUse::None,
                                arguments_length_only: args_use == super::ArgumentsUse::LengthOnly,
                                min_args,
                                rest: f.params.rest.is_some(),
                                is_async: f.r#async,
                                is_generator: f.generator,
                                yields,
                                sent,
                                ll_name: ll,
                                params,
                                ret,
                                param_repr: vec![Repr::Int; n],
                                ret_repr: Repr::Int,
                                receiver, properties: None, predicate: None,
                            }.with_argument_tail(),
                        );
                    }
                    ClassElement::MethodDefinition(m) => {
                        let f = &m.value;
                        // A method with type parameters of its own has no
                        // signature until a call site says what they are, so
                        // the declaration is kept and one member per set of
                        // arguments is registered from the call. Nothing is
                        // put in the table under the written name: there is no
                        // one signature for it, and a name in the table is a
                        // member a call may reach.
                        if f.type_parameters.is_some() {
                            // An overload with type parameters is a signature
                            // a call is checked against, not a body: what runs
                            // is the implementation under the same name, and
                            // the overload the call matched narrows what it
                            // answers, as it does for any overload set. Its
                            // type parameters are read at the widest they
                            // admit, as a function's overload's are.
                            if f.body.is_none()
                                && let Some(mname) = self.key_name(&m.key)
                                && implemented.contains(&mname)
                            {
                                let own = f.type_parameters.as_ref().map(|ps| self.own_type_params(ps));
                                let pushed = own.is_some();
                                if let Some(sc) = own {
                                    self.type_params.push(sc);
                                }
                                self.this_sym.push(Ty::Class(name.clone()));
                                let params = self.param_types(&f.params);
                                self.this_sym.pop();
                                let ret = match &f.return_type {
                                    Some(a) => unwrap_async(self.resolve(&a.type_annotation), f.r#async),
                                    None => Ty::Void,
                                };
                                let predicate = self.predicate_of(f.return_type.as_deref(), &f.params);
                                if pushed {
                                    self.type_params.pop();
                                }
                                let over = Overload {
                                    params,
                                    min_args: required_args(&f.params),
                                    rest: f.params.rest.is_some(),
                                    ret,
                                    predicate,
                                };
                                let key = format!("{name}.{mname}");
                                let gm = self.generic_member(
                                    f.type_parameters.as_deref(),
                                    &f.params,
                                    f.return_type.as_deref().map(|r| &r.type_annotation),
                                );
                                self.a.overloads.entry(key.clone()).or_default().push(over);
                                self.generic_overloads.entry(key).or_default().push(gm);
                                continue;
                            }
                            if let Some(mname) = self.key_name(&m.key) {
                                self.generic_methods.insert(
                                    (name.to_string(), mname),
                                    (self.file, &**m),
                                );
                            } else {
                                self.err(m.span, COMPUTED_NAME);
                            }
                            continue;
                        }
                        let is_js = self.graph.unit(self.file).program.source_type.is_javascript();
                        let defer_js = is_js
                            && f.body.is_some()
                            && matches!(m.kind, MethodDefinitionKind::Method | MethodDefinitionKind::Constructor);
                        let ((params, ret_ann, min_args, missing, deferred_this_params), again) =
                            self.provisionally(|me| match me.declared_member(declared, &name, m) {
                                Some((p, r, min)) => (p, r, min, Vec::new(), false),
                                None => {
                                    let mut missing = Vec::new();
                                    let (p, deferred) = if f.body.is_some() && params_need_this_retry(&f.params) {
                                        (
                                            vec![
                                                Ty::Error;
                                                f.params.items.len() + usize::from(f.params.rest.is_some())
                                            ],
                                            true,
                                        )
                                    } else {
                                        me.this_sym.push(Ty::Class(name.clone()));
                                        let p = if defer_js {
                                            me.param_types_where(&f.params, &mut missing)
                                        } else {
                                            me.param_types(&f.params)
                                        };
                                        me.this_sym.pop();
                                        (p, false)
                                    };
                                    let r = f
                                        .return_type
                                        .as_ref()
                                        .map(|a| me.resolve(&a.type_annotation));
                                    (p, r, required_args(&f.params), missing, deferred)
                                }
                            });
                        if again
                            && m.kind == MethodDefinitionKind::Method
                            && let Some(mname) = self.key_name(&m.key)
                        {
                            self.deferred_sigs.push((DeferredSig::Method(name.clone(), mname), self.file, f));
                        }
                        match m.kind {
                            MethodDefinitionKind::Constructor => {
                                // An overload signature beside the
                                // implementation: one of the argument lists
                                // `new X` accepts. Recorded and not built, as
                                // a method's is, since the implementation is
                                // the only one of them with a body to run and
                                // its parameters are what the object's layout
                                // is read from.
                                if f.body.is_none() && implemented.contains("constructor") {
                                    let over = Overload {
                                        params: params.clone(),
                                        min_args: required_args(&f.params),
                                        rest: f.params.rest.is_some(),
                                        ret: Ty::Class(name.to_string()),
                                        predicate: None,
                                    };
                                    let key = format!("{name}.constructor");
                                    self.a
                                        .overloads
                                        .entry(key.clone())
                                        .or_default()
                                        .push(over);
                                    self.generic_overloads
                                        .entry(key)
                                        .or_default()
                                        .push(None);
                                    continue;
                                }
                                // A parameter written `public`, `private`,
                                // `protected` or `readonly` declares a field
                                // and assigns it, which is TypeScript's way of
                                // writing the constructor most classes have.
                                // The field is declared here and the store is
                                // emitted with the initialisers.
                                //
                                // Ahead of the fields the class body declares,
                                // wherever the constructor is written: that is
                                // where `tsc` declares them, so it is the order
                                // `Object.keys` and `JSON.stringify` list them
                                // in. `class L { next = null; constructor(public
                                // id: number) {} }` is `id` and then `next`.
                                let mut ahead = 0;
                                for (i, prm) in f.params.items.iter().enumerate() {
                                    if !is_param_property(prm) {
                                        continue;
                                    }
                                    let BindingPattern::BindingIdentifier(id) = &prm.pattern else {
                                        self.err(
                                            prm.span,
                                            "a parameter property has to be a plain name",
                                        );
                                        continue;
                                    };
                                    let ty = params.get(i).cloned().unwrap_or(Ty::Num);
                                    let ty = if prm.initializer.is_some() { ty.without_undef() } else { ty };
                                    let name = id.name.as_str().to_string();
                                    if !fields.iter().any(|f| f.name == name) {
                                        fields.insert(ahead, Field { optional: false, name, ty, repr: Repr::Int });
                                        ahead += 1;
                                    }
                                }
                                ctor_fn = Some(f);
                                ctor_repr = vec![Repr::Int; params.len()];
                                ctor_min = min_args;
                                ctor_rest = f.params.rest.is_some();
                                ctor_length = f.params.items.iter().take_while(|p| p.initializer.is_none()).count();
                                if !missing.is_empty() {
                                    self.defer_ctor_params(name.clone(), missing);
                                }
                                if deferred_this_params {
                                    this_default_members.push(ThisDefaultMember::Ctor { f, defer_js });
                                }
                                ctor = Some(params);
                            }
                            MethodDefinitionKind::Method => {
                                // `field_name` so a `#private` method is
                                // named. Its symbol cannot carry the `#`, so
                                // that is mangled; the name in the table keeps
                                // it, which is what makes `this.#m()` find it
                                // and an ordinary `m` a different member.
                                let Some(mname) = self.key_name(&m.key) else {
                                    self.err(m.span, COMPUTED_NAME);
                                    continue;
                                };
                                let declared = ret_ann.unwrap_or(Ty::Void);
                                let (yields, returned, sent) = self.yields_of(&declared, f.generator, f.r#async, m.span);
                                // The body returns `T`; callers see
                                // `Promise<T>`, exactly as for a function. A
                                // generator's body returns its `TReturn`, once,
                                // after what it hands over through `yield`.
                                let ret = if f.generator {
                                    returned
                                } else {
                                    unwrap_async(declared, f.r#async)
                                };
                                let n = params.len();
                                if f.body.is_none() {
                                    if implemented.contains(&mname) {
                                        // An overload signature. Recorded as a
                                        // call shape the member accepts; the
                                        // implementation registers the member.
                                        let over = Overload {
                                            predicate: self.predicate_of(f.return_type.as_deref(), &f.params),
                                            params: params.clone(),
                                            min_args: required_args(&f.params),
                                            rest: f.params.rest.is_some(),
                                            ret: ret.clone(),
                                        };
                                        let key = format!("{name}.{mname}");
                                        let gm = self.generic_member(
                                            f.type_parameters.as_deref(),
                                            &f.params,
                                            f.return_type.as_deref().map(|r| &r.type_annotation),
                                        );
                                        self.a
                                            .overloads
                                            .entry(key.clone())
                                            .or_default()
                                            .push(over);
                                        self.generic_overloads
                                            .entry(key)
                                            .or_default()
                                            .push(gm);
                                        continue;
                                    }
                                    if m.optional {
                                        self.a.absent_methods.insert(format!("@ts.{name}.{}", symbolic(&mname)));
                                    } else {
                                        abstract_members.push(VSlot::Method(mname.clone()));
                                    }
                                }
                                if f.body.as_ref().is_some_and(|b| crate::infer::closure::reads_receiver(b))
                                    || params_read_this(&f.params)
                                {
                                    self.a.methods_reading_this.insert(format!("@ts.{name}.{}", symbolic(&mname)));
                                }
                                if returns_this(f) {
                                    self.a.methods_returning_this.insert(format!("@ts.{name}.{}", symbolic(&mname)));
                                }
                                let ll_name = format!("@ts.{name}.{}", symbolic(&mname));
                                if !missing.is_empty() {
                                    self.defer_method_params(ll_name.clone(), missing);
                                }
                                if deferred_this_params {
                                    this_default_members.push(ThisDefaultMember::Method {
                                        mname: mname.clone(),
                                        f,
                                        defer_js,
                                        already_deferred: again,
                                    });
                                }
                                let args_use = GenericSyntax::Fn(f).arguments_use();
                                methods.insert(
                                    mname.clone(),
                                    FnSig {
                                        function_kind: if f.generator { crate::ty::FunctionKind::Generator } else { crate::ty::FunctionKind::NonConstructor },
                                        reads_arguments: args_use != super::ArgumentsUse::None,
                                        arguments_length_only: args_use == super::ArgumentsUse::LengthOnly,
                                        min_args,
                                        rest: f.params.rest.is_some(),
                                        is_async: f.r#async,
                                        is_generator: f.generator,
                                        yields,
                                        sent,
                                        ll_name,
                                        params,
                                        ret,
                                        param_repr: vec![Repr::Int; n],
                                        ret_repr: Repr::Int,
                                        receiver: None, properties: None, predicate: self
                                            .predicate_of(f.return_type.as_deref(), &f.params),
                                    }.with_argument_tail(),
                                );
                            }
                            MethodDefinitionKind::Get | MethodDefinitionKind::Set => {
                                let Some(pname) = self.key_name(&m.key) else { continue };
                                let is_get = m.kind == MethodDefinitionKind::Get;
                                let ret = match ret_ann {
                                    Some(t) => t,
                                    // Held rather than reported: no body has
                                    // been typed yet, and a getter says what
                                    // it answers by returning something.
                                    // `infer_params` fills it and whatever is
                                    // still the recovery type is refused after.
                                    None if is_get => {
                                        self.pending_getters.push((
                                            name.to_string(),
                                            pname.clone(),
                                            self.file,
                                            m.span,
                                        ));
                                        Ty::Error
                                    }
                                    None => Ty::Void,
                                };
                                let n = params.len();
                                if f.body.is_none() {
                                    abstract_members.push(if is_get {
                                        VSlot::Get(pname.clone())
                                    } else {
                                        VSlot::Set(pname.clone())
                                    });
                                }
                                let sig = FnSig {
                                    function_kind: crate::ty::FunctionKind::NonConstructor,
                                    reads_arguments: false,
                                    arguments_length_only: false,
                                    min_args: n,
                                    rest: false,
                                    is_async: false,
                                    is_generator: false,
                                    yields: Ty::Void, sent: Ty::Unknown,
                                    ll_name: format!(
                                        "@ts.{name}.{}{}",
                                        if is_get { "get$" } else { "set$" },
                                        symbolic(&pname),
                                    ),
                                    params,
                                    ret,
                                    param_repr: vec![Repr::F64; n],
                                    ret_repr: Repr::F64,
                                    receiver: None, properties: None, predicate: None,
                                };
                                if is_get {
                                    getters.insert(pname, sig);
                                } else {
                                    if deferred_this_params {
                                        this_default_members.push(ThisDefaultMember::Setter {
                                            pname: pname.clone(),
                                            f,
                                        });
                                    }
                                    setters.insert(pname, sig);
                                }
                            }
                        }
                    }
                    // A static block runs where it is written, with the
                    // static initialisers around it, so it declares nothing
                    // here and is walked by the checker and the builder.
                    ClassElement::StaticBlock(_) => {}
                    ClassElement::TSIndexSignature(ix) => {
                        let key = self.resolve(&ix.parameter.type_annotation.type_annotation);
                        let keys = self.property_key_ty(ix.span);
                        if !self.compatible(&key, &keys) {
                            self.err(
                                ix.span,
                                format!("an index signature's keys must be strings, numbers or symbols; `{key}` is not"),
                            );
                        }
                        let val_ty = self.resolve(&ix.type_annotation.type_annotation);
                        class_index_value = Some(val_ty);
                    }
                    _ => self.err(el.span(), "unsupported class element"),
                }
            }
            self.defining_class = saved_defining;
            // A declared class says what it holds. A `.js` writes its fields
            // in the constructor rather than declaring them, so `this.count`
            // has nothing next to it to carry a type and the declaration's own
            // list is the only one there is.
            if let Some((d, dc)) = declared {
                let save = self.file;
                self.file = d;
                let own_class = dc.type_parameters.as_ref().map(|ps| self.own_erased_dts_type_params(ps));
                let pushed_class = own_class.is_some();
                if let Some(sc) = own_class {
                    self.type_params.push(sc);
                }
                for el in &dc.body.body {
                    if let ClassElement::TSIndexSignature(ix) = el
                        && class_index_value.is_none()
                    {
                        class_index_value = Some(self.resolve(&ix.type_annotation.type_annotation));
                        continue;
                    }
                    // `abstract` methods/accessors declared in `.d.ts` do not exist
                    // in the emitted JS class body; register them as abstract virtual
                    // slots so base class code and subclasses share the vtable.
                    if let ClassElement::MethodDefinition(dm) = el
                        && dm.r#type == oxc_ast::ast::MethodDefinitionType::TSAbstractMethodDefinition
                        && !dm.r#static
                        && let Some(mname) = self.key_name(&dm.key)
                    {
                        let df = &dm.value;
                        match dm.kind {
                            MethodDefinitionKind::Method if !methods.contains_key(&mname) => {
                                let own_m = df.type_parameters.as_ref().map(|ps| self.own_erased_dts_type_params(ps));
                                let pushed_m = own_m.is_some();
                                if let Some(sc) = own_m {
                                    self.type_params.push(sc);
                                }
                                let params = self.param_types(&df.params);
                                let ret = df
                                    .return_type
                                    .as_ref()
                                    .map_or(Ty::Void, |a| unwrap_async(self.resolve(&a.type_annotation), df.r#async));
                                let predicate = self.predicate_of(df.return_type.as_deref(), &df.params);
                                if pushed_m {
                                    self.type_params.pop();
                                }
                                let n = params.len();
                                abstract_members.push(VSlot::Method(mname.clone()));
                                methods.insert(
                                    mname.clone(),
                                    FnSig {
                                        function_kind: crate::ty::FunctionKind::NonConstructor,
                                        reads_arguments: false,
                                        arguments_length_only: false,
                                        min_args: required_args(&df.params),
                                        rest: df.params.rest.is_some(),
                                        is_async: df.r#async,
                                        is_generator: df.generator,
                                        yields: Ty::Void,
                                        sent: Ty::Unknown,
                                        ll_name: format!("@ts.{name}.{}", symbolic(&mname)),
                                        params,
                                        ret,
                                        param_repr: vec![Repr::Int; n],
                                        ret_repr: Repr::Int,
                                        receiver: None,
                                        properties: None,
                                        predicate,
                                    }.with_argument_tail(),
                                );
                            }
                            MethodDefinitionKind::Get if !getters.contains_key(&mname) => {
                                let ret = df
                                    .return_type
                                    .as_ref()
                                    .map_or(Ty::Any, |a| self.resolve(&a.type_annotation));
                                abstract_members.push(VSlot::Get(mname.clone()));
                                getters.insert(
                                    mname.clone(),
                                    FnSig {
                                        function_kind: crate::ty::FunctionKind::NonConstructor,
                                        reads_arguments: false,
                                        arguments_length_only: false,
                                        min_args: 0,
                                        rest: false,
                                        is_async: false,
                                        is_generator: false,
                                        yields: Ty::Void,
                                        sent: Ty::Unknown,
                                        ll_name: format!("@ts.{name}.get${}", symbolic(&mname)),
                                        params: vec![],
                                        ret,
                                        param_repr: vec![],
                                        ret_repr: Repr::F64,
                                        receiver: None,
                                        properties: None,
                                        predicate: None,
                                    },
                                );
                            }
                            MethodDefinitionKind::Set if !setters.contains_key(&mname) => {
                                let params = self.param_types(&df.params);
                                let n = params.len();
                                abstract_members.push(VSlot::Set(mname.clone()));
                                setters.insert(
                                    mname.clone(),
                                    FnSig {
                                        function_kind: crate::ty::FunctionKind::NonConstructor,
                                        reads_arguments: false,
                                        arguments_length_only: false,
                                        min_args: n,
                                        rest: false,
                                        is_async: false,
                                        is_generator: false,
                                        yields: Ty::Void,
                                        sent: Ty::Unknown,
                                        ll_name: format!("@ts.{name}.set${}", symbolic(&mname)),
                                        params,
                                        ret: Ty::Void,
                                        param_repr: vec![Repr::F64; n],
                                        ret_repr: Repr::F64,
                                        receiver: None,
                                        properties: None,
                                        predicate: None,
                                    },
                                );
                            }
                            _ => {}
                        }
                        continue;
                    }
                    let ClassElement::PropertyDefinition(dp) = el else { continue };
                    let Some(fname) = field_name(&dp.key) else { continue };
                    let here = if dp.r#static { &statics } else { &fields };
                    if here.iter().any(|f| f.name == fname) {
                        continue;
                    }
                    // `tsc --declaration` strips private methods into untyped
                    // property stubs (`private _buildDescriptor;`); never let
                    // those shadow an actual JS method or accessor of the class.
                    if dp.type_annotation.is_none() && dp.value.is_none() {
                        let is_method_or_accessor = if dp.r#static {
                            static_methods.contains_key(&fname)
                                || static_getters.contains_key(&fname)
                                || static_setters.contains_key(&fname)
                        } else {
                            methods.contains_key(&fname)
                                || getters.contains_key(&fname)
                                || setters.contains_key(&fname)
                        };
                        if is_method_or_accessor {
                            continue;
                        }
                    }
                    let mut ty = if let Some(a) = &dp.type_annotation {
                        self.resolve(&a.type_annotation)
                    } else if let Some(v) = &dp.value {
                        let lit = dp.readonly.then(|| written_literal(v)).flatten();
                        lit.or_else(|| literal_ty(v)).unwrap_or(Ty::Error)
                    } else {
                        // `tsc --declaration` omits types on `private` fields
                        // (`private _value;`, `private static readonly _temp;`).
                        // Register the slot so `infer_members` fills its type
                        // from the `.mjs`/`.js` assignments.
                        Ty::Error
                    };
                    if dp.optional && !dp.definite && !matches!(ty, Ty::Error) {
                        ty = ty.opt_with(Nullish::UNDEF);
                    }
                    let f = Field { optional: dp.optional, name: fname, ty, repr: Repr::Int };
                    if dp.r#static {
                        statics.push(f);
                    } else {
                        fields.push(f);
                    }
                }
                // Merge a companion `interface C` declared beside `declare class C`
                // in the paired `.d.ts` (including its `extends` heritage clauses
                // such as `WebGPUSystems` or `PixiMixins.Container`), skipping
                // ancestor classes already inherited via `extends` and skipping
                // methods supplied separately by prototypes or mixins.
                if let Some(dn) = dc.id.as_ref().map(|id| id.name.as_str())
                    && let Some(iface) = self.class_ifaces[d as usize].get(dn).copied()
                {
                    let ancestor_has = |a: &Analysis, cls: &str, fname: &str| -> bool {
                        let mut cur = a.classes.get(cls).and_then(|c| c.base.as_deref());
                        let mut depth = 0;
                        while let Some(b) = cur {
                            if depth > 64 {
                                break;
                            }
                            depth += 1;
                            let Some(info) = a.classes.get(b) else { break };
                            if info.fields.iter().any(|f| f.name == fname)
                                || info.methods.contains_key(fname)
                                || info.getters.contains_key(fname)
                                || info.setters.contains_key(fname)
                            {
                                return true;
                            }
                            cur = info.base.as_deref();
                        }
                        false
                    };
                    let is_ancestor = |a: &Analysis, cls: &str, target: &str| -> bool {
                        let mut cur = Some(cls);
                        let mut depth = 0;
                        while let Some(b) = cur {
                            if b == target {
                                return true;
                            }
                            if depth > 64 {
                                break;
                            }
                            depth += 1;
                            cur = a.classes.get(b).and_then(|c| c.base.as_deref());
                        }
                        false
                    };
                    for heritage in &iface.extends {
                        let base = self.named_ty(
                            heritage.span,
                            &heritage.type_name,
                            heritage.type_arguments.as_deref(),
                        );
                        if let Ty::Class(c) = base.inner()
                            && is_ancestor(&self.a, &name, c)
                        {
                            continue;
                        }
                        let Some(bi) = self.heritage_shape(heritage) else { continue };
                        if class_index_value.is_none()
                            && let Some(iv) = self.a.shapes[bi as usize].index_value.clone()
                        {
                            class_index_value = Some(iv);
                        }
                        for f in self.a.shapes[bi as usize].fields.clone() {
                            if matches!(f.ty.inner(), Ty::Fn(_))
                                || fields.iter().any(|x| x.name == f.name)
                                || statics.iter().any(|x| x.name == f.name)
                                || methods.contains_key(&f.name)
                                || getters.contains_key(&f.name)
                                || setters.contains_key(&f.name)
                                || ancestor_has(&self.a, &name, &f.name)
                            {
                                continue;
                            }
                            fields.push(f);
                        }
                    }
                    for member in &iface.body.body {
                        let TSSignature::TSPropertySignature(p) = member else { continue };
                        let Some(fname) = self.key_name(&p.key) else { continue };
                        if fields.iter().any(|x| x.name == fname)
                            || statics.iter().any(|x| x.name == fname)
                            || methods.contains_key(&fname)
                            || getters.contains_key(&fname)
                            || setters.contains_key(&fname)
                            || ancestor_has(&self.a, &name, &fname)
                        {
                            continue;
                        }
                        let Some(ann) = &p.type_annotation else { continue };
                        let mut ty = self.resolve(&ann.type_annotation);
                        if p.optional {
                            ty = ty.opt_with(Nullish::UNDEF);
                        }
                        fields.push(Field { optional: p.optional, name: fname, ty, repr: Repr::Int });
                    }
                }
                if pushed_class {
                    self.type_params.pop();
                }
                self.file = save;
            }
            // The `interface C` beside this `class C`. Its properties are
            // fields of the class, laid out after the class's own and
            // promising nothing about who writes them, which is exactly what
            // `x!: T` already means here. A method it declares has no body:
            // the class is where one would be, so one the class does not have
            // is refused rather than laid out as a slot nothing fills.
            if let Some(iface) = self.class_ifaces[self.file as usize].get(local).copied() {
                let mut extra: Vec<Field> = Vec::new();
                for member in &iface.body.body {
                    match member {
                        TSSignature::TSPropertySignature(p) => {
                            let Some(fname) = self.key_name(&p.key) else { continue };
                            if fields.iter().any(|f| f.name == fname)
                                || statics.iter().any(|f| f.name == fname)
                            {
                                continue;
                            }
                            let Some(ann) = &p.type_annotation else {
                                self.err(p.span, format!("`{name}.{fname}` needs a type"));
                                continue;
                            };
                            let mut ty = self.resolve(&ann.type_annotation);
                            if p.optional {
                                ty = ty.opt_with(Nullish::UNDEF);
                            }
                            extra.push(Field { optional: p.optional, name: fname, ty, repr: Repr::Int });
                        }
                        TSSignature::TSMethodSignature(m) => {
                            let Some(mname) = self.key_name(&m.key) else { continue };
                            if !methods.contains_key(&mname)
                                && !getters.contains_key(&mname)
                                && !setters.contains_key(&mname)
                            {
                                self.pending_iface_methods.push((
                                    name.to_string(),
                                    mname,
                                    self.file,
                                    m.span,
                                ));
                            }
                        }
                        _ => {}
                    }
                }
                fields.extend(extra);
            }
            // `Object.defineProperty(this, k, { value, enumerable: false })` in
            // the constructor declares a field the same way `this.k = value`
            // would, and one that does not enumerate. Run after all class,
            // `.d.ts`, and companion interface fields are collected so a
            // property already declared on the class (or inherited from a base)
            // reuses its declared field type.
            if let (Some(f), Some(params)) = (ctor_fn, ctor.as_deref()) {
                for (fname, ty, enumerable) in self.defined_own_fields(&name, f, params, &fields) {
                    let inherited = matches!(
                        self.class_member_up(&name, &fname, 0),
                        Some(ProjectionMember::Field(_))
                    );
                    if !inherited && !fields.iter().any(|fl| fl.name == fname) {
                        fields.push(Field { optional: false, name: fname.clone(), ty, repr: Repr::Int });
                    }
                    if !enumerable {
                        hidden.insert(fname);
                    }
                }
            }
            // Untyped JS classes (`.js`/`.mjs`/`.cjs`) often initialize fields
            // only via `this.prop = expr` inside the constructor/methods or
            // `ClassName.prop = expr` at module top level (e.g. esbuild static
            // field lowering). Register any such own fields with `Ty::Error` so
            // `infer_members` infers their types from the assignments once all
            // declarations are in place.
            if self.graph.unit(self.file).program.source_type.is_javascript() {
                for (fname, in_ctor) in collect_js_this_writes(class) {
                    if fields.iter().any(|f| f.name == fname)
                        || getters.contains_key(&fname)
                        || setters.contains_key(&fname)
                        || methods.contains_key(&fname)
                    {
                        continue;
                    }
                    fields.push(Field {
                        optional: !in_ctor,
                        name: fname,
                        ty: Ty::Error,
                        repr: Repr::Int,
                    });
                }
                let prog = &self.graph.unit(self.file).program;
                for (sname, _) in collect_js_static_writes(prog, local) {
                    if statics.iter().any(|f| f.name == sname)
                        || static_methods.contains_key(&sname)
                        || static_getters.contains_key(&sname)
                        || static_setters.contains_key(&sname)
                    {
                        continue;
                    }
                    statics.push(Field {
                        optional: false,
                        name: sname,
                        ty: Ty::Error,
                        repr: Repr::Int,
                    });
                }
            }
            let mut own: HashSet<String> = fields.iter().map(|field| field.name.clone())
                .chain(methods.keys().cloned()).chain(getters.keys().cloned())
                .chain(setters.keys().cloned()).collect();
            for element in &class.body.body {
                if let ClassElement::MethodDefinition(method) = element
                    && !method.r#static && method.kind != MethodDefinitionKind::Constructor
                    && let Some(member) = member_name(&self.a, &method.key)
                {
                    own.insert(member);
                }
            }
            self.a.class_own_members.insert(name.clone(), own);
            // A method the class's own body writes over on `this` is an own
            // property of the instance from then on, which a call looks up
            // ahead of the prototype: a slot of its own, out of reach of every
            // lookup by the method's name. Its type is the method's once
            // returns settle, `settle_own_slots`.
            for member in this_writes(class) {
                // Declared here or inherited: a hook a base declares and the
                // constructor of this class fills from its options.
                let inherited = || {
                    let mut at = self.a.classes.get(&name).and_then(|ci| ci.base.clone());
                    while let Some(b) = at {
                        let ci = self.a.classes.get(&b)?;
                        if let Some(sig) = ci.methods.get(&member) {
                            return Some(sig.clone());
                        }
                        if ci.fields.iter().any(|f| f.name == member) || ci.getters.contains_key(&member) {
                            return None;
                        }
                        at = ci.base.clone();
                    }
                    None
                };
                let found = methods.get(&member).cloned().or_else(inherited);
                if let Some(sig) = found.as_ref()
                    && !getters.contains_key(&member)
                    && !setters.contains_key(&member)
                    && !fields.iter().any(|f| f.name == member)
                    && !fields.iter().any(|f| f.name == super::own_slot_field(&member))
                {
                    let slot = super::own_slot_field(&member);
                    hidden.insert(slot.clone());
                    // Called as the method it stands in for, with the
                    // instance as its `this`, which is what node does with a
                    // function an instance holds under a method's name.
                    let mut value = sig.as_value();
                    value.this_param = Some(Arc::new(Ty::Class(name.to_string())));
                    let ty = Ty::Fn(Arc::new(value)).opt_with(Nullish::UNDEF);
                    fields.push(Field { optional: false, name: slot, ty, repr: Repr::F64 });
                }
            }
            self.widen_class_fields(&name, &mut fields);
            let c = self.a.classes.get_mut(&name).unwrap();
            c.statics = statics;
            c.static_methods = static_methods;
            c.static_getters = static_getters;
            c.static_setters = static_setters;
            c.abstract_members = abstract_members;
            c.is_abstract = class.r#abstract;
            c.fields = fields;
            c.hidden = hidden;
            self.apply_base_extras(&name);
            let c = self.a.classes.get_mut(&name).unwrap();
            c.methods = methods;
            c.getters = getters;
            c.setters = setters;
            c.has_ctor = ctor.is_some() || has_field_inits(class);
            c.ctor = ctor;
            c.ctor_repr = ctor_repr;
            c.ctor_min = ctor_min;
            c.ctor_rest = ctor_rest;
            c.ctor_length = ctor_length;
            if let Some(iv) = class_index_value {
                c.index_value = Some(iv);
                c.open = true;
            }
            // Re-resolve parameter lists whose default initialisers reference
            // `this` now that this class's own fields, getters, setters, and
            // methods are committed to `self.a.classes[&name]` (while class
            // type parameters are still in scope).
            if !this_default_members.is_empty() {
                let saved_defining = self.defining_class.replace(name.clone());
                self.this_sym.push(Ty::Class(name.clone()));
                for item in this_default_members {
                    match item {
                        ThisDefaultMember::Ctor { f, defer_js } => {
                            let mut missing = Vec::new();
                            let params = if defer_js {
                                self.param_types_where(&f.params, &mut missing)
                            } else {
                                self.param_types(&f.params)
                            };
                            if !missing.is_empty() {
                                self.defer_ctor_params(name.clone(), missing);
                            }
                            if let Some(c) = self.a.classes.get_mut(&name) {
                                for (i, prm) in f.params.items.iter().enumerate() {
                                    if !is_param_property(prm) {
                                        continue;
                                    }
                                    let BindingPattern::BindingIdentifier(id) = &prm.pattern else {
                                        continue;
                                    };
                                    let ty = params.get(i).cloned().unwrap_or(Ty::Num);
                                    let ty = if prm.initializer.is_some() { ty.without_undef() } else { ty };
                                    if let Some(field) = c.fields.iter_mut().find(|fl| fl.name == id.name.as_str()) {
                                        field.ty = ty;
                                    }
                                }
                                c.ctor_repr = vec![Repr::Int; params.len()];
                                c.ctor = Some(params);
                            }
                        }
                        ThisDefaultMember::Method { mname, f, defer_js, already_deferred } => {
                            let mark = self.error_mark();
                            let ((params, missing), again) = self.provisionally(|me| {
                                let mut missing = Vec::new();
                                let p = if defer_js {
                                    me.param_types_where(&f.params, &mut missing)
                                } else {
                                    me.param_types(&f.params)
                                };
                                (p, missing)
                            });
                            let failed = self.error_mark() != mark;
                            if !again && failed && class.heritage.is_some() && !self.initializers_ready {
                                self.rollback_errors(mark);
                                if !already_deferred {
                                    self.deferred_sigs.push((DeferredSig::Method(name.clone(), mname), self.file, f));
                                }
                                continue;
                            }
                            if again && !already_deferred {
                                self.deferred_sigs.push((DeferredSig::Method(name.clone(), mname.clone()), self.file, f));
                            }
                            let ll_name = if let Some(sig) = self.a.classes.get_mut(&name).and_then(|c| c.methods.get_mut(&mname)) {
                                sig.params = params;
                                let args_use = sig.arguments_use();
                                sig.rest = super::argument_tail(&mut sig.params, f.params.rest.is_some(), args_use);
                                sig.param_repr = vec![Repr::Int; sig.params.len()];
                                Some(sig.ll_name.clone())
                            } else {
                                None
                            };
                            if let Some(ll_name) = ll_name && !missing.is_empty() {
                                self.defer_method_params(ll_name, missing);
                            }
                        }
                        ThisDefaultMember::Setter { pname, f } => {
                            let params = self.param_types(&f.params);
                            if let Some(sig) = self.a.classes.get_mut(&name).and_then(|c| c.setters.get_mut(&pname)) {
                                let n = params.len();
                                sig.params = params;
                                sig.param_repr = vec![Repr::F64; n];
                                sig.min_args = n;
                            }
                        }
                    }
                }
                self.this_sym.pop();
                self.defining_class = saved_defining;
            }
        }
        self.defining.remove(&name);
    }

    /// The type of each slot `define_classes` gave a method an instance
    /// writes over, which is the method's own now its return has settled.
    pub(super) fn settle_own_slots(&mut self) {
        for ci in self.a.classes.values_mut() {
            for at in 0..ci.fields.len() {
                let Some(member) = ci.fields[at].name.strip_prefix("\0own ") else { continue };
                let Some(sig) = ci.methods.get(member) else { continue };
                let receiver = match ci.fields[at].ty.inner() {
                    Ty::Fn(f) => f.this_param.clone(),
                    _ => None,
                };
                let mut value = sig.as_value();
                value.this_param = receiver;
                ci.fields[at].ty = Ty::Fn(Arc::new(value)).opt_with(Nullish::UNDEF);
            }
        }
    }

    /// Remove `root` and every class deriving from it from `self.flattened` so
    /// subclasses re-flatten against updated base fields and preserve exact
    /// prefix layout agreement.
    pub(super) fn invalidate_flattened(&mut self, root: &str) {
        self.flattened.remove(root);
        let derived: Vec<String> = self
            .flattened
            .iter()
            .filter(|c| Infer::derives_from(&self.a, c, root))
            .cloned()
            .collect();
        for c in derived {
            self.flattened.remove(&c);
        }
    }

    /// Flattens each class against its base: fields are laid out base-first so
    /// a `Derived*` is also a valid `Base*`, inherited members become visible,
    /// and every method reachable on the class gets a dispatch slot. An
    /// override keeps the slot its base assigned.
    pub(super) fn resolve_hierarchy(&mut self) {
        let order = self.a.class_order.clone();
        for name in &order {
            self.flatten_class(name, &mut Vec::new());
        }
        for (name, local) in &self.a.class_closures {
            let ty = Ty::Fn(Arc::new(self.a.classes[name].constructor_type()));
            if let Some(field) = self.a.classes.get_mut(name).unwrap().fields.iter_mut()
                .find(|field| field.name == local.constructor_field)
            {
                field.ty = ty;
            }
        }
    }

    /// One class merged with its base.
    ///
    /// The set of classes already done is on `self` rather than local to the
    /// walk above, because an instantiation is flattened where it is made and
    /// that may be before the walk runs at all. Merging one twice would put
    /// the base's fields in front of a list that already begins with them.
    pub(super) fn flatten_class(&mut self, name: &str, chain: &mut Vec<String>) {
        if self.flattened.contains(name) {
            return;
        }
        if chain.iter().any(|c| c == name) {
            let span = Span::default();
            self.err(span, format!("`{name}` inherits from itself"));
            self.flattened.insert(name.to_string());
            return;
        }
        let Some(base) = self.a.classes.get(name).and_then(|c| c.base.clone()) else {
            let vslots: Vec<VSlot> = {
                let c = &self.a.classes[name];
                own_slots(c)
            };
            if let Some(c) = self.a.classes.get_mut(name) {
                c.vslots = vslots;
            }
            self.flattened.insert(name.to_string());
            return;
        };
        // A base whose members are being read right now would merge none of
        // them and mark this class done: `Stream extends EventEmitter`,
        // flattened by an instance the emitter's own members named, lost the
        // emitter's fields under every subclass. It is left to
        // `resolve_hierarchy`, which runs once every class is read.
        if self.defining.contains(&base) {
            return;
        }
        chain.push(name.to_string());
        self.flatten_class(&base, chain);
        chain.pop();

        let b = self.a.classes[&base].clone();
        let own = std::mem::take(&mut self.a.classes.get_mut(name).unwrap().fields);
        // Base fields come first so the prefix layouts agree.
        let mut fields = b.fields.clone();
        let mut field_origins = b.field_origins.clone();
        for field in &b.fields {
            field_origins.entry(field.name.clone()).or_insert_with(|| base.clone());
        }
        for f in own {
            // An inferred-placeholder JS field (`Ty::Error`) discovered from
            // `this.x = ...` in a subclass must not clobber an inherited field
            // or shadow a base accessor/method.
            if matches!(f.ty, Ty::Error)
                && (fields.iter().any(|x| x.name == f.name)
                    || b.getters.contains_key(&f.name)
                    || b.setters.contains_key(&f.name)
                    || b.methods.contains_key(&f.name))
            {
                continue;
            }
            if let Some(existing) = fields.iter_mut().find(|x| x.name == f.name) {
                // Base and derived classes share the same byte slot for an
                // inherited field. Overwriting the slot with a type that has a
                // different runtime layout or drop function (e.g. a raw
                // `Ty::Class` overwriting a base `Ty::Iface` witness,
                // `Ty::Shape`, `Ty::Sum`, or unrelated `Ty::Class`) causes
                // base methods and destructors to misread or mis-free the slot
                // at runtime. Keep the base's slot representation whenever the
                // runtime layouts differ.
                let same_slot_repr = f.ty == existing.ty
                    || (crate::ty::abi_same(&f.ty, &existing.ty, self.a.target)
                        && match (f.ty.inner(), existing.ty.inner()) {
                            (Ty::Class(sub), Ty::Class(base)) => {
                                sub == base || Infer::derives_from(&self.a, sub, base)
                            }
                            (a, b) if a == b => true,
                            (Ty::StrLit(_) | Ty::StrSet(_), Ty::Str | Ty::StrSet(_)) => true,
                            (Ty::NumSet(_), Ty::Num | Ty::NumSet(_)) => true,
                            (Ty::BoolLit(_), Ty::Bool) => true,
                            (Ty::Shape(a), Ty::Shape(b)) => self.type_relation().interchangeable(*a, *b),
                            (Ty::Fn(a), Ty::Fn(b)) => crate::ty::fn_abi_same(a, b, self.a.target),
                            _ => false,
                        });
                if !matches!(existing.ty, Ty::Error) && !same_slot_repr {
                    continue;
                }
                field_origins.remove(&f.name);
                *existing = f;
            } else {
                field_origins.remove(&f.name);
                fields.push(f);
            }
        }
        let c = self.a.classes.get_mut(name).unwrap();
        c.hidden.extend(b.hidden.iter().cloned());
        c.field_origins = field_origins;
        c.fields = fields;
        for (k, v) in &b.methods {
            c.methods.entry(k.clone()).or_insert_with(|| v.clone());
        }
        for (k, v) in &b.getters {
            c.getters.entry(k.clone()).or_insert_with(|| v.clone());
        }
        for (k, v) in &b.setters {
            c.setters.entry(k.clone()).or_insert_with(|| v.clone());
        }
        // A base with a constructor gives one to a derived class that declares
        // none, and a base with field initialisers alone gives it a body to
        // call even though there are no parameters to inherit.
        c.has_ctor = c.has_ctor || b.has_ctor;
        if c.ctor.is_none() {
            c.constructor_surface = if let Some(mut surface) = self.a.class_base_signatures.get(name).cloned() {
                if let Some(base_ctor) = &b.ctor {
                    let mut min = surface.required_count();
                    for (i, p) in surface.params.iter_mut().enumerate() {
                        if *p == Ty::Void
                            && let Some(bp) = base_ctor.get(i)
                            && *bp != Ty::Void
                        {
                            *p = bp.clone();
                        }
                    }
                    if min < b.ctor_min {
                        let all_accept_undef = (min..b.ctor_min).all(|i| {
                            base_ctor.get(i).is_some_and(|bp| {
                                bp.is_opt() || matches!(bp, Ty::Unknown | Ty::Any | Ty::Void | Ty::Undef)
                            })
                        });
                        if !all_accept_undef {
                            min = b.ctor_min;
                        }
                    }
                    surface.min_args = surface.min_args.min(min);
                }
                Some(surface)
            } else {
                b.constructor_surface.clone()
            };
            if let Some(signature) = &mut c.constructor_surface {
                signature.callable_constructor = false;
            }
            c.ctor = b.ctor.clone();
            c.ctor_repr = b.ctor_repr.clone();
            c.ctor_min = b.ctor_min;
            c.ctor_rest = b.ctor_rest;
        }
        // A base's unimplemented member stays unimplemented here unless this
        // class wrote a body for it. The methods above are already merged, so
        // asking whether the name is present answers yes either way; what says
        // it was written here is the symbol still being the base's.
        let sym = |ci: &ClassInfo, m: &VSlot| {
            match m {
                VSlot::Method(n) => ci.methods.get(n),
                VSlot::Get(n) => ci.getters.get(n),
                VSlot::Set(n) => ci.setters.get(n),
            }
            .map(|s| s.ll_name.clone())
        };
        let mut still: Vec<VSlot> = b
            .abstract_members
            .iter()
            .filter(|m| sym(c, m) == sym(&b, m) || c.abstract_members.contains(m))
            .cloned()
            .collect();
        for m in &c.abstract_members {
            if !still.contains(m) {
                still.push(m.clone());
            }
        }
        c.abstract_members = still;
        let mut slots = b.vslots;
        // A slot the base already has keeps the base's index, so a base-typed
        // pointer reads the same entry whatever the object turns out to be.
        let mut extra: Vec<VSlot> =
            own_slots(c).into_iter().filter(|m| !slots.contains(m)).collect();
        slots.append(&mut extra);
        c.vslots = slots;
        c.polymorphic = true;
        if b.open {
            c.open = true;
        }
        if c.index_value.is_none() && b.index_value.is_some() {
            c.index_value = b.index_value.clone();
        }
        // A name accessor changes the root builtin's property read. Its
        // adapter dispatches the getter virtually, so descendants reuse it.
        if c.getters.contains_key("name")
            && let Some(method) = c.methods.get_mut("toString")
            && self.a.error_string_methods.get(&method.ll_name).is_some_and(|owner| owner == "Error")
        {
            method.ll_name = format!("@ts.{name}.toString.builtin");
            self.a.error_string_methods.insert(method.ll_name.clone(), name.to_string());
        }
        self.flattened.insert(name.to_string());
    }

    /// Whether `sub` is `base` or inherits from it.
    /// The runtime value at the root of a class's hierarchy, where its root
    /// extends one rather than nothing.
    pub fn native_of(a: &Analysis, class: &str) -> Option<Ty> {
        let mut cur = Some(class);
        for _ in 0..=a.classes.len() {
            let c = a.classes.get(cur?)?;
            if c.native.is_some() {
                return c.native.clone();
            }
            cur = c.base.as_deref();
        }
        None
    }

    /// A member a class over a runtime value declares under a name the value
    /// already has. A call through the value's own type goes to the runtime
    /// and would never reach the class's version, where JavaScript dispatches
    /// to it, so the declaration is refused by name rather than half obeyed.
    pub(super) fn refuse_native_overrides(&mut self) {
        let saved = self.file;
        let mut keys: Vec<String> = self.class_sources.keys().cloned().collect();
        keys.sort();
        for key in keys {
            let Some(native) = Self::native_of(&self.a, &key) else { continue };
            let (file, _, class) = self.class_sources[&key];
            for element in &class.body.body {
                let (name, span, is_static) = match element {
                    ClassElement::MethodDefinition(m) if m.kind != MethodDefinitionKind::Constructor => {
                        (m.key.static_name(), m.span, m.r#static)
                    }
                    ClassElement::PropertyDefinition(p) => (p.key.static_name(), p.span, p.r#static),
                    ClassElement::AccessorProperty(p) => (p.key.static_name(), p.span, p.r#static),
                    _ => continue,
                };
                let Some(name) = name else { continue };
                if is_static {
                    continue;
                }
                if crate::api::method(&native, &name).is_some()
                    || crate::api::property_on(&native, &name).is_some()
                {
                    self.file = file;
                    self.err(
                        span,
                        format!(
                            "`{key}.{name}` redeclares `{native}.{name}`, and a call through `{native}` \
                             reaches the runtime's own rather than this one; overriding a member of \
                             `{native}` is not supported"
                        ),
                    );
                }
            }
        }
        self.file = saved;
    }

    /// The class in a hierarchy over a runtime value that extends the value
    /// itself, whose layout every class under it begins with.
    pub fn native_root(a: &Analysis, class: &str) -> Option<String> {
        let mut cur = Some(class);
        for _ in 0..=a.classes.len() {
            let name = cur?;
            let c = a.classes.get(name)?;
            if c.native.is_some() {
                return Some(name.to_string());
            }
            cur = c.base.as_deref();
        }
        None
    }

    /// What a member of a class over a runtime value is read on: the class
    /// where it, or a class it extends, declares the name, and the value it
    /// extends otherwise, which is the same pointer under the runtime's own
    /// type. Every other receiver is answered as it came.
    pub fn member_receiver(a: &Analysis, recv: Ty, name: &str) -> Ty {
        let Ty::Class(class) = &recv else { return recv };
        let Some(native) = Self::native_of(a, class) else { return recv };
        let mut cur = Some(class.as_str());
        for _ in 0..=a.classes.len() {
            let Some(c) = cur.and_then(|c| a.classes.get(c)) else { break };
            if c.methods.contains_key(name) || c.field(name).is_some()
                || c.getters.contains_key(name) || c.setters.contains_key(name)
            {
                return recv;
            }
            cur = c.base.as_deref();
        }
        native
    }

    /// The class an `x as D` downcast is tested against, where it is one:
    /// `D` a subclass of the class `x` is, or a class over the runtime value
    /// `x` is. The pointer is the same either way, so what the assertion needs
    /// is the test `instanceof` makes, through the class at the root of the
    /// runtime's hierarchy where there is one.
    pub fn downcast_base(a: &Analysis, got: &Ty, want: &Ty) -> Option<String> {
        let Ty::Class(target) = want.inner() else { return None };
        match got.inner() {
            Ty::Class(base) if base != target && Self::derives_from(a, target, base) => Some(base.clone()),
            other if Self::native_of(a, target).as_ref() == Some(other) => Self::native_root(a, target),
            _ => None,
        }
    }

    pub fn derives_from(a: &Analysis, sub: &str, base: &str) -> bool {
        if sub == base {
            return true;
        }
        if !a.class_subtree.is_empty() {
            return matches!(
                (a.union_class_ids.get(sub), a.class_subtree.get(base)),
                (Some(&id), Some(&(lo, hi))) if id >= lo && id <= hi
            );
        }
        let mut cur = a.classes.get(sub).and_then(|c| c.base.as_deref());
        for _ in 0..=a.classes.len() {
            let Some(n) = cur else { return false };
            if n == base {
                return true;
            }
            cur = a.classes.get(n).and_then(|c| c.base.as_deref());
        }
        false
    }

    /// The classes below `class` that declare `field` themselves rather than
    /// inherit it: what `"field" in x` asks of an `x` whose own class lacks
    /// it. `made` keeps only those the program makes, which is all a test at
    /// run time can meet; the checker asks before it has seen every `new`.
    pub fn field_roots(a: &Analysis, class: &str, field: &str, made: bool) -> Vec<String> {
        a.class_order
            .iter()
            .filter(|k| k.as_str() != class && (!made || a.instantiated.contains(*k)) && Self::derives_from(a, k, class))
            .filter(|k| a.classes.get(*k).is_some_and(|ci| ci.field(field).is_some()))
            .filter(|k| {
                a.classes.get(*k).and_then(|ci| ci.base.as_deref())
                    .is_none_or(|b| a.classes.get(b).is_none_or(|bi| bi.field(field).is_none()))
            })
            .cloned()
            .collect()
    }

    /// Whether any other class in the program inherits from this one.
    ///
    /// A polymorphic class with no descendant carries a vtable because its
    /// base has one, and a value of that exact type still needs no dispatch:
    /// there is one layout it can be and one release that can run.
    /// Whether a `new` of the class calls `ts.<class>.ctor`: one asked for,
    /// of a class that has one to call.
    pub fn runs_ctor(a: &Analysis, class: &str, asked: bool) -> bool {
        asked && a.classes.get(class).is_some_and(|i| i.has_ctor)
    }

    pub fn has_descendant(a: &Analysis, class: &str) -> bool {
        a.class_order
            .iter()
            .any(|n| n != class && Self::derives_from(a, n, class))
    }

    /// The distinct implementations of `method` a receiver of this static type
    /// could reach, as the symbols they lower to.
    ///
    /// One entry means the call is exact however many subclasses there are,
    /// which is the common shape: a hierarchy usually overrides a few of its
    /// methods and inherits the rest. Asking per method rather than per class
    /// is what keeps the inherited ones direct, and a direct call is worth
    /// several times the indirect one because it inlines.
    ///
    /// `methods` is flattened when a class is merged with its base, so a class
    /// that overrides nothing answers its base's symbol here and lands in the
    /// same entry.
    pub fn method_impls(a: &Analysis, class: &str, slot: &VSlot) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for name in &a.class_order {
            if !Self::derives_from(a, name, class) {
                continue;
            }
            // A class nothing constructs cannot be the receiver. Eight levels
            // of overrides whose leaf is the only thing anyone builds is one
            // implementation, not eight, and the call inlines.
            if !a.instantiated.contains(name) {
                continue;
            }
            // A member with no body is not an implementation. It cannot be
            // reached either, the class carrying one being impossible to
            // construct, so leaving it out is what makes the set the real one.
            if a.classes.get(name).is_some_and(|c| c.abstract_members.contains(slot)) {
                continue;
            }
            let Some(symbol) = a.slot_impl(name, slot) else { continue };
            if !out.contains(&symbol) {
                out.push(symbol);
            }
        }
        // Nothing in the hierarchy is constructed, so the call is unreachable.
        // Answering an empty set would make the caller emit a chain with no
        // last arm, so it falls back to what the declarations say.
        if out.is_empty() {
            for name in &a.class_order {
                if !Self::derives_from(a, name, class) {
                    continue;
                }
                if a.classes.get(name).is_some_and(|c| c.abstract_members.contains(slot)) {
                    continue;
                }
                let Some(symbol) = a.slot_impl(name, slot) else { continue };
                if !out.contains(&symbol) {
                    out.push(symbol);
                }
            }
        }
        out
    }

    /// Struct size depends on field representations, so it is recomputed after
    /// the fixpoint settles.
    pub fn finish_layouts(a: &mut Analysis) {
        // A shape a tuple is interned under carries no presence word, so it
        // is asked before the sizes are settled and by index rather than by
        // fields.
        let tuples: HashSet<u32> = a.tuple_shape.values().copied().collect();
        for (i, sh) in a.shapes.iter_mut().enumerate() {
            // Structural types keep a uniform representation: two shapes that
            // compare equal must also have the same machine layout.
            for f in &mut sh.fields {
                f.repr = Repr::F64;
            }
            let mut size = 0u64;
            let mut al = 1u64;
            for f in &sh.fields {
                let (fs, fa) = f.ty.layout(f.repr, a.target);
                size = size.div_ceil(fa) * fa + fs;
                al = al.max(fa);
            }
            let mut words = if tuples.contains(&(i as u32)) { 0 } else { u64::from(crate::infer::presence_words(&sh.fields)) };
            // And the word saying which of its orders a value was made in.
            if sh.key_orders.len() > 1 {
                words += 1;
            }
            if sh.ordered {
                words += u64::from(crate::infer::log_words(sh.fields.len()));
            }
            if words != 0 {
                size = size.div_ceil(4) * 4 + 4 * words;
                al = al.max(4);
            }
            // And the record of what the type does not declare, a pointer
            // after the words.
            if sh.open {
                let (ps, pa) = crate::infer::rest_ty().layout(Repr::F64, a.target);
                size = size.div_ceil(pa) * pa + ps;
                al = al.max(pa);
            }
            sh.size = (size.div_ceil(al) * al).max(1);
        }
        let root_of = |name: &str| {
            let mut root = name.to_string();
            while let Some(base) = a.classes.get(&root).and_then(|c| c.base.as_ref()) {
                root = base.clone();
            }
            root
        };
        let mut presence = HashMap::<String, u32>::default();
        let roots: HashMap<_, _> = a.class_order.iter().map(|name| (name.clone(), root_of(name))).collect();
        let observed = |name: &str| {
            let mut current = Some(name);
            while let Some(class) = current {
                if a.observed_class_properties.contains(class) { return true; }
                current = a.classes.get(class).and_then(|info| info.base.as_deref());
            }
            false
        };
        for name in &a.class_order {
            if !observed(name) { continue; }
            let c = &a.classes[name];
            if let Some(index) = c.fields.iter().rposition(|f| c.enumerable(&f.name) && f.may_be_absent()) {
                let words = (index as u32 + 1).div_ceil(32);
                let entry = presence.entry(roots[name].clone()).or_default();
                *entry = (*entry).max(words);
            }
        }
        for name in &a.class_order {
            if let Some(words) = presence.get_mut(&roots[name]) {
                *words = (*words).max((a.classes[name].fields.len() as u32).div_ceil(32));
            }
        }
        let mut open_roots: HashSet<String> = HashSet::default();
        for name in &a.class_order {
            if a.classes[name].open || a.classes[name].index_value.is_some() {
                open_roots.insert(roots[name].clone());
            }
        }
        for name in a.class_order.clone() {
            let c = a.classes.get_mut(&name).unwrap();
            if open_roots.contains(&roots[&name]) {
                c.open = true;
            }
            c.presence_words = presence.get(&roots[&name]).copied().unwrap_or(0);
            let vtable = if c.polymorphic { a.target.ptr_bytes } else { 0 };
            let mut size: u64 = vtable;
            let mut max_align: u64 = vtable.max(1);
            if c.presence_words != 0 {
                size = size.div_ceil(4) * 4 + u64::from(c.presence_words) * 4;
                max_align = max_align.max(4);
            }
            if c.open {
                let p = a.target.ptr_bytes;
                size = size.div_ceil(p) * p + p;
                max_align = max_align.max(p);
            }
            for f in &c.fields {
                let (s, al) = f.ty.layout(f.repr, a.target);
                size = size.div_ceil(al) * al + s;
                max_align = max_align.max(al);
            }
            c.size = (size.div_ceil(max_align) * max_align).max(1);
        }
    }

    /// The type annotation declared for top-level variable `name` in this file's
    /// paired `.d.ts` (`export declare const name: T`), resolved in the `.d.ts`
    /// file's own scope.
    pub(super) fn var_typed_by(&mut self, name: &str, provisional: bool) -> Option<Ty> {
        let d = self.graph.unit(self.file).types?;
        let body = &self.graph.unit(d).program.body;
        let ann = crate::loader::top_level(body).iter().find_map(|t| {
            let crate::loader::Top::Stmt(Statement::VariableDeclaration(v)) = t else {
                return None;
            };
            v.declarations.iter().find_map(|decl| {
                let BindingPattern::BindingIdentifier(id) = &decl.id else { return None };
                (id.name.as_str() == name)
                    .then_some(decl.type_annotation.as_deref())
                    .flatten()
            })
        })?;
        let save_file = self.file;
        let before = self.errors.len();
        let outer_unfilled = provisional.then(|| std::mem::take(&mut self.base_unfilled));
        let outer_unnamed = provisional.then(|| std::mem::take(&mut self.key_unnamed));
        let outer = provisional.then(|| self.fresh_instances.replace(Vec::new()));
        self.file = d;
        let t = self.resolve(&ann.type_annotation);
        self.file = save_file;
        let discarded = outer.is_some_and(|o| self.discard_provisional_instances(o));
        let hit_provisional = provisional && (self.base_unfilled || self.key_unnamed);
        if let Some(u) = outer_unfilled { self.base_unfilled = u; }
        if let Some(u) = outer_unnamed { self.key_unnamed = u; }
        if self.errors.len() == before && !discarded && !hit_provisional && !t.refused() {
            Some(t)
        } else {
            self.errors.truncate(before);
            None
        }
    }

    /// The declaration of `name` in the file this one is typed by, if there is
    /// one.
    ///
    /// `Unit::types` is set only for a file that carries no annotations of its
    /// own, so this asks nothing of the `.ts` that nearly every import names.
    fn typed_by(&self, name: &str) -> Option<(FileId, &'a Function<'a>)> {
        self.typed_by_in(self.file, name)
    }

    /// All overload declarations of `name` in the file this one is typed by.
    fn typed_by_all(&self, name: &str) -> Option<(FileId, Vec<&'a Function<'a>>)> {
        let d = self.graph.unit(self.file).types?;
        let body = &self.graph.unit(d).program.body;
        let decls: Vec<&'a Function<'a>> = crate::loader::top_level(body)
            .iter()
            .filter_map(|t| {
                let f = t.as_fn()?;
                let id = f.id.as_ref()?;
                (id.name.as_str() == name).then_some(f)
            })
            .collect();
        (!decls.is_empty()).then_some((d, decls))
    }

    /// The same, for a file that is not the one being walked. `specialise_plain`
    /// asks about a callee's own file rather than the caller's.
    pub(super) fn typed_by_in(
        &self,
        file: FileId,
        name: &str,
    ) -> Option<(FileId, &'a Function<'a>)> {
        let d = self.graph.unit(file).types?;
        let body = &self.graph.unit(d).program.body;
        crate::loader::top_level(body).iter().find_map(|t| {
            let f = t.as_fn()?;
            let id = f.id.as_ref()?;
            (id.name.as_str() == name).then_some((d, f))
        })
    }

    /// The class in this file's declaration that describes the one being
    /// defined here.
    ///
    /// `typed_by` above looks at top-level functions, which is what a `.d.ts`
    /// mostly holds, and a class's members are declared exactly as a
    /// function's are. `constructor(message)` in a published `.js` is the case
    /// it missed: `parser.d.ts` says `constructor(message: string)` and
    /// nothing was reading it.
    pub(super) fn class_typed_by(&self, name: &str) -> Option<(FileId, &'a Class<'a>)> {
        let d = self.graph.unit(self.file).types?;
        let body = &self.graph.unit(d).program.body;
        let items = crate::loader::top_level(body);
        items
            .iter()
            .find_map(|t| {
                let (c, n) = t.as_class()?;
                (n == name).then_some((d, c))
            })
            .or_else(|| {
                // Bundlers (esbuild/Rollup) lower classes with static blocks or
                // static initialisers as `const _Foo = class _Foo { ... }; let Foo = _Foo;`.
                let bare = name.strip_prefix('_')?;
                items.iter().find_map(|t| {
                    let (c, n) = t.as_class()?;
                    (n == bare).then_some((d, c))
                })
            })
    }

    /// The fields a constructor body defines with `Object.defineProperty(this,
    /// k, { value, ... })`, each with its type and whether it enumerates.
    ///
    /// The value is read rather than typed, this running before any body is:
    /// a parameter has its declared type, a literal its own, and a field
    /// already declared the class's. Anything else is refused by name, since
    /// a slot has to have a type before an instance is laid out.
    fn defined_own_fields(
        &mut self,
        class_name: &str,
        f: &'a Function<'a>,
        params: &[Ty],
        existing: &[Field],
    ) -> Vec<(String, Ty, bool)> {
        let Some(body) = &f.body else { return Vec::new() };
        let mut calls: Vec<&'a CallExpression<'a>> = Vec::new();
        for st in &body.statements {
            define_property_calls(st, &mut calls);
        }
        let mut out: Vec<(String, Ty, bool)> = Vec::new();
        for c in calls {
            let Some((target, key, descriptor)) = define_property_call(c) else { continue };
            if !matches!(target.without_parentheses(), Expression::ThisExpression(_)) {
                continue;
            }
            let Some(name) = self.key_name_of(key) else {
                self.err(key.span(), "a property defined on `this` needs a key the program wrote: a string, a `const` bound to one, or a unique symbol");
                continue;
            };
            let mut value: Option<&'a Expression<'a>> = None;
            let mut enumerable = false;
            for prop in &descriptor.properties {
                let ObjectPropertyKind::ObjectProperty(pr) = prop else {
                    self.err(prop.span(), "a property descriptor is written out, not spread");
                    continue;
                };
                match prop_name(&pr.key).as_deref() {
                    Some("value") => value = Some(&pr.value),
                    Some("enumerable") => {
                        enumerable = matches!(pr.value.without_parentheses(), Expression::BooleanLiteral(b) if b.value);
                    }
                    Some("writable" | "configurable") => {}
                    Some("get" | "set") => {
                        self.err(pr.span, "an accessor defined on `this` is a getter or setter the class declares; write one");
                    }
                    _ => self.err(pr.span, "a property descriptor has `value`, `writable`, `enumerable` and `configurable`"),
                }
            }
            let Some(value) = value else {
                self.err(descriptor.span, "a property defined on `this` needs a `value`");
                continue;
            };
            let ty = {
                let declared_field = |field: &str| -> Option<Ty> {
                    existing
                        .iter()
                        .find(|fl| fl.name == field)
                        .map(|fl| fl.ty.clone())
                        .or_else(|| match self.class_member_up(class_name, field, 0) {
                            Some(ProjectionMember::Field(fl)) => Some(fl.ty.clone()),
                            _ => None,
                        })
                };
                declared_field(&name).or_else(|| match value.without_parentheses() {
                    Expression::Identifier(id) => f
                        .params
                        .items
                        .iter()
                        .position(|p| matches!(&p.pattern, BindingPattern::BindingIdentifier(b) if b.name == id.name))
                        .and_then(|i| params.get(i).cloned()),
                    Expression::StaticMemberExpression(m)
                        if matches!(m.object, Expression::ThisExpression(_)) =>
                    {
                        out.iter()
                            .find(|(n, _, _)| *n == m.property.name.as_str())
                            .map(|(_, t, _)| t.clone())
                            .or_else(|| {
                                declared_field(m.property.name.as_str())
                                    .filter(|t| !matches!(t, Ty::Error))
                            })
                    }
                    other => literal_ty(other),
                })
            };
            let Some(ty) = ty else {
                self.err(
                    value.span(),
                    "the value of a property defined on `this` needs a type this pass can read before any body is typed: a constructor parameter, a literal, or a field declared above it",
                );
                continue;
            };
            out.push((name, ty, enumerable));
        }
        out
    }

    /// What a declared class says one member takes and answers, resolved in
    /// the declaration's own scope, because a type it names is in scope there
    /// and not here.
    /// Bind type parameters for a `.d.ts` class or method erased onto a single
    /// JS runtime implementation. Type parameters with no default whose constraint
    /// is an empty or all-optional marker shape/interface (optionally with an
    /// `any`/`unknown` index signature, like `PoolItem` or `RendererRenderTarget`)
    /// widen to `any` so concrete subclass properties and constructors remain usable.
    fn own_erased_dts_type_params(&mut self, ps: &'a TSTypeParameterDeclaration<'a>) -> HashMap<String, Ty> {
        let mut map = self.own_type_params(ps);
        let is_open_marker = |t: &Ty| -> bool {
            let (si, ok_idx) = match t.inner() {
                Ty::Dict(v) => return matches!(v.inner(), Ty::Any | Ty::Unknown),
                Ty::Shape(si) | Ty::Iface(si) => (*si, true),
                Ty::Indexed { object, value } => match object.inner() {
                    Ty::Shape(si) | Ty::Iface(si) => {
                        (*si, matches!(value.inner(), Ty::Any | Ty::Unknown))
                    }
                    _ => return false,
                },
                _ => return false,
            };
            ok_idx
                && self.a.shapes.get(si as usize).is_some_and(|sh| {
                    sh.fields.iter().all(|f| f.optional)
                        && sh
                            .index_value
                            .as_ref()
                            .is_none_or(|v| matches!(v.inner(), Ty::Any | Ty::Unknown))
                })
        };
        for tp in &ps.params {
            if (tp.default.is_none() || matches!(tp.default, Some(TSType::TSAnyKeyword(_))))
                && let Some(slot) = map.get_mut(tp.name.name.as_str())
                && is_open_marker(slot)
            {
                *slot = Ty::Any;
            }
        }
        map
    }

    fn declared_member(
        &mut self,
        declared: Option<(FileId, &'a Class<'a>)>,
        class_key: &str,
        m: &'a MethodDefinition<'a>,
    ) -> Option<(Vec<Ty>, Option<Ty>, usize)> {
        let (d, c) = declared?;
        let want = prop_name(&m.key);
        let ctor = m.kind == MethodDefinitionKind::Constructor;
        let decls: Vec<&'a MethodDefinition<'a>> = c
            .body
            .body
            .iter()
            .filter_map(|el| {
                let ClassElement::MethodDefinition(dm) = el else { return None };
                (dm.kind == m.kind
                    && dm.r#static == m.r#static
                    && (ctor || prop_name(&dm.key) == want))
                .then_some(&**dm)
            })
            .collect();
        if decls.is_empty() {
            return None;
        }
        let what = if ctor { "constructor".to_string() } else { want.unwrap_or_default() };
        let forwards_super = ctor
            && m.value.params.items.is_empty()
            && m.value.params.rest.is_none()
            && m.value.body.as_ref().is_some_and(|b| {
                b.statements.iter().any(|st| {
                    matches!(
                        st,
                        Statement::ExpressionStatement(es)
                            if matches!(
                                es.expression.without_parentheses(),
                                Expression::CallExpression(c)
                                    if matches!(&c.callee, Expression::Super(_))
                                        && c.arguments.len() == 1
                                        && matches!(
                                            &c.arguments[0],
                                            Argument::SpreadElement(sp)
                                                if matches!(sp.argument.without_parentheses(), Expression::Identifier(id) if id.name == "arguments")
                                        )
                            )
                    )
                })
            });
        let impl_fixed = if forwards_super {
            decls.iter().map(|dm| dm.value.params.items.len()).max().unwrap_or(0)
        } else {
            m.value.params.items.len()
        };
        let impl_rest = if forwards_super {
            decls.iter().any(|dm| dm.value.params.rest.is_some())
        } else {
            m.value.params.rest.is_some()
        };
        let save = self.file;
        self.file = d;
        // If the `.d.ts` class itself is generic, bind its type parameters to
        // their defaults/constraints (widening open marker constraints to `any`)
        // while reading member signatures.
        let own_class = c.type_parameters.as_ref().map(|ps| self.own_erased_dts_type_params(ps));
        let pushed_class = own_class.is_some();
        if let Some(sc) = own_class {
            self.type_params.push(sc);
        }
        // Record generic `.d.ts` method declarations beside the erased JS
        // implementation so call sites can instantiate them and narrow the
        // return type (e.g. `BigPool.get(BatchableGraphics)` -> `BatchableGraphics`).
        if !ctor && m.kind == MethodDefinitionKind::Method {
            let member_key = if m.r#static {
                format!("{class_key}.static.{what}")
            } else {
                format!("{class_key}.{what}")
            };
            let mut gen_members = Vec::new();
            for dm in &decls {
                if dm.value.type_parameters.is_some()
                    && let Some(gm) = self.generic_member(
                        dm.value.type_parameters.as_deref(),
                        &dm.value.params,
                        dm.value.return_type.as_deref().map(|a| &a.type_annotation),
                    )
                {
                    gen_members.push(gm);
                }
            }
            if !gen_members.is_empty() {
                self.dts_generic_members.insert(member_key, gen_members);
            }
        }
        let result = self.match_declared_overloads(
            m.span,
            &what,
            impl_fixed,
            impl_rest,
            &decls.iter().map(|dm| &*dm.value).collect::<Vec<_>>(),
        );
        if pushed_class {
            self.type_params.pop();
        }
        self.file = save;
        Some(result)
    }

    /// Match an untyped JS function/method implementation against one or more
    /// overload signatures from its paired `.d.ts` file (with `self.file`
    /// already set to the `.d.ts` file).
    fn match_declared_overloads(
        &mut self,
        span: Span,
        what: &str,
        impl_fixed: usize,
        impl_rest: bool,
        decls: &[&'a Function<'a>],
    ) -> (Vec<Ty>, Option<Ty>, usize) {
        let min_args = decls
            .iter()
            .map(|d| required_args(&d.params))
            .min()
            .unwrap_or(0)
            .min(if impl_rest { usize::MAX } else { impl_fixed });
        // Resolve each overload's parameters and return type.
        let mut resolved: Vec<(Vec<Ty>, bool, Option<Ty>)> = Vec::with_capacity(decls.len());
        for decl in decls {
            let own = decl.type_parameters.as_ref().map(|ps| self.own_erased_dts_type_params(ps));
            let pushed = own.is_some();
            if let Some(sc) = own {
                self.type_params.push(sc);
            }
            let p = self.param_types(&decl.params);
            let r = decl.return_type.as_ref().map(|a| self.resolve(&a.type_annotation));
            if pushed {
                self.type_params.pop();
            }
            resolved.push((p, decl.params.rest.is_some(), r));
        }
        // Return type: join non-None return types across overloads.
        let rets: Vec<Ty> = resolved.iter().filter_map(|(_, _, r)| r.clone()).collect();
        let ret = if rets.is_empty() {
            None
        } else {
            self.join_types(rets.clone()).or_else(|| rets.into_iter().next())
        };
        // A JS implementation written `(...args)` dispatching over `.d.ts`
        // overloads accepts any overload's argument tuple via its rest array.
        if impl_rest && impl_fixed == 0 {
            let elem = if resolved.len() == 1 && resolved[0].1 && resolved[0].0.len() == 1 {
                resolved[0].0[0].clone()
            } else {
                Ty::Array(Arc::new(Ty::Unknown))
            };
            return (vec![elem], ret, min_args);
        }
        // Single exact-arity overload with matching rest flag: use directly.
        if resolved.len() == 1 {
            let (ref p, decl_rest, _) = resolved[0];
            let decl_fixed = if decl_rest { p.len().saturating_sub(1) } else { p.len() };
            if decl_fixed == impl_fixed && decl_rest == impl_rest {
                return (p.clone(), ret, min_args);
            }
            // JS implementation ignoring unused trailing parameters.
            if impl_fixed <= decl_fixed && !impl_rest {
                return (p[..impl_fixed].to_vec(), ret, min_args);
            }
            if !decl_rest && !impl_rest && impl_fixed != decl_fixed {
                self.err(
                    span,
                    format!("`{what}` takes {impl_fixed} parameters and its declaration declares {decl_fixed}"),
                );
            }
            return (p.clone(), ret, min_args);
        }
        // Multiple overloads in `.d.ts`: combine parameter types positionally
        // across all overloads up to `impl_fixed`.
        let max_fixed = resolved
            .iter()
            .map(|(p, r, _)| if *r { p.len().saturating_sub(1) } else { p.len() })
            .max()
            .unwrap_or(0);
        let any_rest = resolved.iter().any(|(_, r, _)| *r);
        let mut params = Vec::with_capacity(impl_fixed + usize::from(impl_rest));
        for i in 0..impl_fixed {
            let mut at: Vec<Ty> = Vec::new();
            for (p, r, _) in &resolved {
                let fixed = if *r { p.len().saturating_sub(1) } else { p.len() };
                if i < fixed {
                    at.push(p[i].clone());
                } else if *r && let Some(Ty::Array(el)) = p.last().map(Ty::inner) {
                    at.push((**el).clone());
                } else {
                    at.push(Ty::Undef);
                }
            }
            let ty = self.join_types(at).unwrap_or(Ty::Unknown);
            params.push(ty);
        }
        if impl_rest {
            params.push(Ty::Array(Arc::new(Ty::Unknown)));
        } else if impl_fixed > max_fixed && !any_rest {
            self.err(
                span,
                format!("`{what}` takes {impl_fixed} parameters and its declaration declares at most {max_fixed}"),
            );
        }
        (params, ret, min_args)
    }

    /// The type a declared class gives one field, in the declaration's scope.
    fn declared_field(
        &mut self,
        declared: Option<(FileId, &'a Class<'a>)>,
        p: &'a PropertyDefinition<'a>,
    ) -> Option<Ty> {
        let (d, c) = declared?;
        let want = field_name(&p.key);
        let decl = c.body.body.iter().find_map(|el| {
            let ClassElement::PropertyDefinition(dp) = el else { return None };
            (dp.r#static == p.r#static && field_name(&dp.key) == want).then_some(dp)
        })?;
        let ann = decl.type_annotation.as_ref()?;
        let save = self.file;
        self.file = d;
        let t = self.resolve(&ann.type_annotation);
        self.file = save;
        Some(t)
    }

    /// The types of top-level constants that their own syntax settles, before
    /// any signature is resolved.
    ///
    /// `collect_fns` runs before a single statement is typechecked, because a
    /// call has to know what it is calling before the body around it is read.
    /// A parameter's default is an expression, though, and it is resolved
    /// there: `function f(tint = WHITE)` typed `tint` as `number`, because
    /// `WHITE` had no type yet and an unknown symbol answers one. Every
    /// constant in `lib/@ferrits/raylib/math.ts` is that shape and so is every palette
    /// anybody writes.
    ///
    /// Only what the declaration says on its own face: an annotation, or a
    /// `new X()` naming a class already declared. Anything needing the
    /// expression checker would be the whole of typechecking moved in front of
    /// itself. Recorded only where nothing is recorded yet, so `tc_var_decl`
    /// still has the last word.
    /// A name bound twice at a module's top level, which every engine refuses
    /// with a `SyntaxError` and this accepted.
    ///
    /// `var` is the one binding form that may be repeated, and only against
    /// another `var`. Everything else at a module's top level is lexical,
    /// including a `function`: two of those collide here where in a script
    /// they would not, and a module is what every file here is.
    ///
    /// Reported rather than inferred around, because the program that reaches
    /// it does not run in node at all: accepting one is the divergence.
    pub(super) fn check_redeclared(&mut self, body: &'a [Statement<'a>]) {
        // The name, and whether the binding that took it was a `var`.
        let mut seen: HashMap<String, bool> = HashMap::default();
        let mut take = |me: &mut Self, name: &str, span: Span, is_var: bool| {
            match seen.get(name) {
                Some(prev) if *prev && is_var => {}
                Some(_) => me.err(
                    span,
                    format!("`{name}` has already been declared at the top level of this file"),
                ),
                None => {
                    seen.insert(name.to_string(), is_var);
                }
            }
        };
        for top in crate::loader::top_level(body) {
            match top {
                // A body is what makes a function a binding. An overload set
                // is several declarations of one name and one implementation
                // under it, and the signatures above it are types: node never
                // sees them, so they are not what it refuses.
                crate::loader::Top::Fn(f) if f.body.is_some() => {
                    if let Some(id) = &f.id {
                        take(self, id.name.as_str(), id.span, false);
                    }
                }
                crate::loader::Top::Class(c, name) => take(self, name, c.span, false),
                crate::loader::Top::Stmt(Statement::VariableDeclaration(v)) => {
                    let is_var = v.kind == VariableDeclarationKind::Var;
                    for d in &v.declarations {
                        let mut names = Vec::new();
                        pattern_names(&d.id, &mut names);
                        for (n, span) in names {
                            take(self, &n, span, is_var);
                        }
                    }
                }
                _ => {}
            }
        }
    }

    ///
    /// In two halves, because the second reads types and the first is what
    /// reading a type needs. The names come first: which bindings are the
    /// module's, what each `const` was written with, and the string a
    /// computed key reads. The types come after `define_types` has filled
    /// this file's interfaces, so an annotation naming one instantiates it
    /// whole: read before that, `W<Plain>` was built while `Plain` had no
    /// fields, and where the walk did not undo it the answer stayed.
    pub(super) fn mark_top_globals(&mut self, body: &'a [Statement<'a>]) {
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
        let mut idents = Vec::new();
        for top in crate::loader::top_level(body) {
            if let crate::loader::Top::Stmt(Statement::VariableDeclaration(v)) = top {
                for d in &v.declarations {
                    walk_pat(&d.id, &mut idents);
                }
            }
        }
        let mut hoisted = Vec::new();
        walk_vars(body, &mut hoisted);
        for d in hoisted {
            for decl in &d.declarations {
                walk_pat(&decl.id, &mut idents);
            }
        }
        for id in idents {
            if let Some(s) = self.binding_sym(id) {
                self.a.is_global.insert(s);
            }
        }
    }

    pub(super) fn declare_consts(&mut self, body: &'a [Statement<'a>], stage: ConstStage) {
        if stage != ConstStage::Types {
            self.mark_top_globals(body);
        }
        for top in crate::loader::top_level(body) {
            let crate::loader::Top::Stmt(stmt) = top else { continue };
            let Statement::VariableDeclaration(v) = stmt else { continue };
            for d in &v.declarations {
                let BindingPattern::BindingIdentifier(id) = &d.id else { continue };
                let Some(sym) = self.binding_sym(id) else { continue };
                if stage == ConstStage::Types {
                    self.declare_const_type(sym, id, d);
                    continue;
                }
                // Which bindings are the module's rather than a frame's. It is
                // recorded again when the file is typechecked; here as well,
                // because a parameter default is resolved before that and has
                // to be able to tell a global from a local to know it is
                // capturing one.
                self.a.is_global.insert(sym);
                if (v.kind == VariableDeclarationKind::Const
                    || (!self.written(sym)
                        && d.init.as_ref().is_some_and(|e| {
                            matches!(
                                e.without_parentheses(),
                                Expression::Identifier(_) | Expression::ClassExpression(_)
                            )
                        })))
                    && let Some(init) = &d.init
                {
                    self.const_initializers.insert(sym, ConstInitializer {
                        file: self.file, expression: init, annotation: d.type_annotation.as_deref(),
                    });
                }
                // The string it was written with, kept whatever the value's
                // type widens to. A computed key is read rather than typed,
                // and this is what it reads.
                if let Some(text) = d.init.as_ref().and_then(|e| self.written_key(e)) {
                    if d.init.as_ref().is_some_and(|e| matches!(self.written_key_ty(e), Ty::Num)) {
                        self.a.const_num.insert(sym);
                    }
                    self.a.const_str.insert(sym, text.clone());
                    self.a.const_str_at.insert((self.file, id.name.as_str().to_string()), text);
                }
                // A `const` bound to a symbol made where it is written is
                // that symbol, named: another file's `[Mod.key]` reads the
                // name before this file is walked, and the walk settles the
                // same type again.
                if v.kind == VariableDeclarationKind::Const
                    && !matches!(&d.type_annotation, Some(a) if !matches!(a.type_annotation, TSType::TSTypeOperatorType(_)))
                    && let Some(u) = self.unique_symbol_init(d)
                {
                    if let Ty::UniqueSym(text) = &u {
                        self.a.const_str.insert(sym, text.clone());
                        self.a.const_str_at.insert((self.file, id.name.as_str().to_string()), text.clone());
                    }
                    self.a.var_ty.insert(sym, u);
                }
                // An unannotated `const` initialised from an `as const`
                // string/template literal keeps its literal type before the
                // statement walk runs. Plain `const x = "lit"` stays in
                // `const_str` for `typeof` and `readonly` fields without
                // pinning unannotated default parameters (`file = LINK_HELD`).
                if v.kind == VariableDeclarationKind::Const
                    && d.type_annotation.is_none()
                    && !self.a.var_ty.contains_key(&sym)
                    && let Some(Expression::TSAsExpression(a)) = d.init.as_ref().map(|e| e.without_parentheses())
                    && crate::infer::expr::is_const_assertion(&a.type_annotation)
                    && matches!(
                        a.expression.without_parentheses(),
                        Expression::StringLiteral(_) | Expression::TemplateLiteral(_)
                    )
                    && let Some(text) = self.written_key(&a.expression)
                {
                    self.a.var_ty.insert(sym, Ty::StrLit(text));
                }
                // `declare const TypeId: unique symbol` has no initialiser to
                // read and the annotation is the whole of what it says, and a
                // computed key reads it before this file's types are filled.
                // A literal type instantiates nothing, so it is read here.
                if let Some(a) = &d.type_annotation
                    && matches!(a.type_annotation, TSType::TSTypeOperatorType(_) | TSType::TSLiteralType(_))
                {
                    self.declare_const_type(sym, id, d);
                }
            }
        }
    }

    /// The `unique symbol` a `const` initialised from `Symbol.for("s")` or
    /// `Symbol()` is: the registry's name for the first, since two files
    /// asking for one key get one symbol, and this declaration's own for the
    /// second, which is what `tsc` types `typeof k` as in both cases.
    pub(super) fn unique_symbol_init(&self, d: &VariableDeclarator<'a>) -> Option<Ty> {
        let init = d.init.as_ref()?;
        if let Expression::CallExpression(c) = init
            && let Some(key) = symbol_for_key(c)
        {
            return Some(Ty::UniqueSym(key));
        }
        is_symbol_new(init).then(|| Ty::UniqueSym(format!("@@unique:{}:{}", self.file, d.span.start)))
    }

    /// The second half of `declare_consts`: what one `const` is, from its
    /// annotation or from an initialiser simple enough to be looked at.
    fn declare_const_type(&mut self, sym: SymbolId, id: &BindingIdentifier<'a>, d: &'a VariableDeclarator<'a>) {
                if self.a.var_ty.contains_key(&sym) || self.a.proto_ctors.contains_key(&sym) {
                    return;
                }
                let t = match &d.type_annotation {
                    // Quietly, and only where nothing was reported. This runs
                    // before the file is walked, so an annotation naming
                    // something the file has not reached yet -- `typeof label`
                    // above its own `const label`, an intersection of two
                    // interfaces not yet defined -- resolves to a recovery
                    // type and an error nobody can act on. What it is for is
                    // the ordinary annotation; the rest waits for
                    // `tc_var_decl`, which is where it was always answered.
                    Some(a) => {
                        let before = self.errors.len();
                        // Anything this instantiates is undone: the bases are
                        // filled by `define_types` below, so a layout made
                        // here would be one missing every inherited member and
                        // would be kept for the whole program. The walk builds
                        // it again where everything it needs exists.
                        let outer_unfilled = std::mem::take(&mut self.base_unfilled);
                        let outer_unnamed = std::mem::take(&mut self.key_unnamed);
                        let outer = self.fresh_instances.replace(Vec::new());
                        let t = self.resolve(&a.type_annotation);
                        let discarded = self.discard_provisional_instances(outer);
                        let provisional = discarded || self.base_unfilled || self.key_unnamed;
                        self.base_unfilled = outer_unfilled;
                        self.key_unnamed = outer_unnamed;
                        if self.errors.len() == before && !provisional {
                            Some(t)
                        } else {
                            // Whatever it could not resolve, `tc_var_decl`
                            // will resolve when the file is walked, and will
                            // report it there if it still cannot. Recording
                            // the recovery type here would be a wrong answer
                            // and reporting from here a duplicate.
                            self.errors.truncate(before);
                            None
                        }
                    }
                    // No annotation, so the initialiser answers where it can
                    // do so by being looked at rather than typed. A name
                    // referred to from a body above its own declaration has
                    // only this: without it the reference fell through to the
                    // `number` an unknown symbol answers, and what the reader
                    // was told was "cannot index into `number`" about a
                    // `Float32Array`. Anything needing real inference waits
                    // for `tc_var_decl`, which overwrites whatever is put here.
                    None => self
                        .var_typed_by(id.name.as_str(), true)
                        .or_else(|| d.init.as_ref().and_then(|e| self.const_init_ty(e))),
                };
                // A name whose *type* is one string, which is a name the same
                // way a `const` bound to a string literal is: `declare const
                // TypeId: unique symbol` has no initialiser to read and the
                // annotation is the whole of what it says. Recorded under the
                // file and the name as well, so `Unify.typeSymbol` through a
                // namespace import reaches it the way `Internal.TypeId` does.
                if let Some(Ty::StrLit(text) | Ty::UniqueSym(text)) = &t
                    && !self.a.const_str.contains_key(&sym)
                {
                    self.a.const_str.insert(sym, text.clone());
                    self.a
                        .const_str_at
                        .insert((self.file, id.name.as_str().to_string()), text.clone());
                }
                if let Some(t) = t {
                    self.a.var_ty.insert(sym, t);
                }
    }

    /// The type an initialiser settles on by being looked at, before the file
    /// has been walked.
    ///
    /// Deliberately only what a name decides: a class the program declared, a
    /// typed array whose element width *is* its constructor, a literal, and an
    /// array of literals that agree. Everything else is an expression, and
    /// typing one here is what the annotation half of `declare_consts` already
    /// paid for: it runs before the file is read, so anything it reaches for
    /// may not be there yet.
    /// The layout `{ ... } as const` has, whose fields keep the literal types
    /// the properties were written with.
    ///
    /// Without the assertion an object literal's properties widen, here and in
    /// `tsc` alike: `{ a: "x" }` is `{ a: string }`. With it they do not, which
    /// is the whole reason a program writes one, and
    /// `(typeof t)[keyof typeof t]` over such a table is the union of its
    /// values rather than `string`. Answering the widened shape would take
    /// every string where `tsc` takes 57 of them.
    ///
    /// One helper for both readers: the declaration pass answers a `typeof`
    /// naming a `const` declared below it, and the walk types the same literal
    /// again. Two answers for one table would be a shape that splits.
    pub(super) fn const_object_ty(&mut self, o: &ObjectExpression<'a>) -> Option<Ty> {
        let mut fields: Vec<Field> = Vec::new();
        for p in &o.properties {
            let ObjectPropertyKind::ObjectProperty(prop) = p else { return None };
            if prop.computed || prop.method {
                return None;
            }
            let name = prop_name(&prop.key)?;
            let ty = narrow_literal_ty(&prop.value)?;
            if fields.iter().any(|f: &Field| f.name == name) {
                return None;
            }
            fields.push(Field { optional: false, name, ty, repr: Repr::Int });
        }
        if fields.is_empty() {
            return None;
        }
        Some(Ty::Shape(self.intern_shape(fields)))
    }

    fn const_init_ty(&mut self, e: &'a Expression<'a>) -> Option<Ty> {
        // Builtins with a fixed result already declare that result in the API
        // table. Reading it does not type arguments or instantiate user code;
        // the statement pass still validates the call itself. Respect lexical
        // shadowing, and leave argument-dependent results to normal inference.
        if let Expression::CallExpression(call) = e {
            let member = match &call.callee {
                Expression::Identifier(id) if self.sym_of(id).is_none() => {
                    crate::api::find("", id.name.as_str())
                }
                Expression::StaticMemberExpression(member) => {
                    if let Expression::Identifier(id) = &member.object
                        && self.sym_of(id).is_none()
                    {
                        crate::api::find(id.name.as_str(), member.property.name.as_str())
                    } else {
                        None
                    }
                }
                _ => None,
            };
            if let Some(member) = member
                && !member.is_property
                && member.ret_from.is_none()
            {
                return Some((member.ret)(&Ty::Void));
            }
        }
        if let Expression::NewExpression(n) = e {
            let Expression::Identifier(c) = &n.callee else { return None };
            let name = c.name.as_str();
            // A class of the program's own first, so a program that declares
            // its own `Float32Array` gets that one.
            if let Some(k) = self.class_key(name).cloned() {
                return Some(Ty::Class(k));
            }
            return crate::ty::Prim::ALL
                .iter()
                .find(|p| p.name() == name)
                .map(|p| Ty::TypedArray(*p));
        }
        // An object literal of literals, which is the shape a table of
        // constants has and the one `typeof` is written against:
        // `type BaseMime = (typeof _baseMimes)[keyof typeof _baseMimes]` names
        // a `const` declared below it, and without an answer here that alias,
        // every annotation naming it and every read of the table below came
        // out as the `number` an unknown symbol answers. Nine sites in one
        // file of Hono's.
        //
        // The property types are `literal_ty`'s, which widens: `{ a: "x" }` is
        // `{ a: string }` here and in `tsc`, so the indexed access over it is
        // `string` in both. The walk interns the same field list again and
        // lands on the same shape, so nothing is split by answering early.
        // `{ ... } as const`, whose properties keep their literal types. The
        // walk answers the same shape for the same literal, so a `typeof`
        // resolved here and one resolved there are one type.
        if let Expression::TSAsExpression(a) = e {
            if crate::infer::expr::is_const_assertion(&a.type_annotation)
                && let Expression::ObjectExpression(o) = &a.expression
            {
                return self.const_object_ty(o);
            }
            return None;
        }
        if let Expression::ObjectExpression(o) = e {
            let mut fields: Vec<Field> = Vec::new();
            for p in &o.properties {
                let ObjectPropertyKind::ObjectProperty(prop) = p else { return None };
                if prop.computed || prop.method {
                    return None;
                }
                let name = prop_name(&prop.key)?;
                let ty = literal_ty(&prop.value)?;
                if fields.iter().any(|f: &Field| f.name == name) {
                    return None;
                }
                fields.push(Field { optional: false, name, ty, repr: Repr::Int });
            }
            if fields.is_empty() {
                return None;
            }
            return Some(Ty::Shape(self.intern_shape(fields)));
        }
        if let Expression::ArrayExpression(a) = e {
            let mut elem: Option<Ty> = None;
            for el in &a.elements {
                let t = literal_ty(el.as_expression()?)?;
                match &elem {
                    Some(w) if *w != t => return None,
                    Some(_) => {}
                    None => elem = Some(t),
                }
            }
            return elem.map(|t| Ty::Array(Arc::new(t)));
        }
        literal_ty(e)
    }

    pub(super) fn collect_fns(&mut self, body: &'a [Statement<'a>]) {
        let file = self.file as usize;
        // A `const` bound to a generic arrow is a declaration and not a value.
        // The callee is syntax the compiler can compile again once a call says
        // what the parameters are, which is the whole of what monomorphisation
        // needs; the alternative is a slot with one entry, which is what
        // `generics.md` erases a signature written as a type to and which
        // answers `unknown` at every call.
        //
        // Or to an arrow under a generic annotation, where the signature is
        // the annotation's and the body is the arrow's: the split a `.d.ts`
        // over a plain body already is, and how Effect writes every factory.
        for (a, local, annotation) in
            crate::loader::top_level(body).iter().filter_map(|t| t.as_signed_arrow())
        {
            // The annotation's signature where there is one, and the arrow's
            // own otherwise. An arrow with parameters of its own under a
            // generic annotation, `<Self, Brand = {}>(identifier) => ...`
            // under `{ <Self = never, Brand = {}>(identifier: string): ... }`,
            // is the annotation's where the two name their parameters alike,
            // the body reading the names the instantiation bound; where they
            // differ the arrow's own signature is the declaration and the
            // annotation stays what the value holds.
            let signed = annotation.and_then(signature_syntax);
            let same_names = |ps: &TSTypeParameterDeclaration<'a>, decl: &crate::infer::GenericSyntax<'a>| {
                decl.type_parameters().is_some_and(|dps| {
                    dps.params.len() == ps.params.len()
                        && dps.params.iter().zip(&ps.params).all(|(x, y)| x.name.name == y.name.name)
                })
            };
            let (ps, decl, body) = match (a.type_parameters.as_deref(), signed) {
                (Some(ps), Some(decl)) if same_names(ps, &decl) => {
                    let dps = decl.type_parameters().expect("checked");
                    (dps, decl, Some((self.file, crate::infer::GenericSyntax::Arrow(a))))
                }
                (Some(ps), _) => (ps, crate::infer::GenericSyntax::Arrow(a), None),
                (None, Some(decl)) => match decl.type_parameters() {
                    Some(ps) => (ps, decl, Some((self.file, crate::infer::GenericSyntax::Arrow(a)))),
                    None => continue,
                },
                (None, None) => continue,
            };
            self.defer_to(local);
            self.generic_fns[file].insert(
                local.to_string(),
                crate::infer::GenericFn {
                    file: self.file,
                    name: local.to_string(),
                    params: type_params_of(ps),
                    decl,
                    body,
                    inner: Vec::new(),
                },
            );
        }
        // And to an arrow handed to an identity, under a generic annotation:
        // `export const optional: optionalLambda = Struct_.lambda((self) =>
        // ...)`, where `lambda` is `<L>(f): L => f as any`. The type cannot
        // say the value is the arrow and the callee's body can, so that is
        // what is read: a callee whose whole body is its one parameter. The
        // signature is the annotation's one generic call signature, on a
        // type literal or on an interface, and the arrow is the body. The
        // const stays a value as well, for the uses that take it as one, and
        // a call by name compiles the body for that call.
        for top in crate::loader::top_level(body) {
            let crate::loader::Top::Stmt(Statement::VariableDeclaration(v)) = top else { continue };
            if v.kind != VariableDeclarationKind::Const || v.declarations.len() != 1 {
                continue;
            }
            let d = &v.declarations[0];
            let (BindingPattern::BindingIdentifier(id), Some(ann), Some(init)) =
                (&d.id, &d.type_annotation, &d.init)
            else {
                continue;
            };
            let Some(arrow) = self.identity_argument(init) else { continue };
            let Some(decl) = self.signature_of_annotation(&ann.type_annotation) else { continue };
            let Some(ps) = decl.type_parameters() else { continue };
            if arrow.type_parameters.as_deref().is_some_and(|own| {
                own.params.len() != ps.params.len()
                    || own.params.iter().zip(&ps.params).any(|(x, y)| x.name.name != y.name.name)
            }) {
                continue;
            }
            let local = id.name.as_str().to_string();
            self.generic_fns[file].insert(
                local.clone(),
                crate::infer::GenericFn {
                    file: self.file,
                    name: local,
                    params: type_params_of(ps),
                    decl,
                    body: Some((self.file, crate::infer::GenericSyntax::Arrow(arrow))),
                    inner: Vec::new(),
                },
            );
        }
        let fns: Vec<&'a Function<'a>> =
            crate::loader::top_level(body).iter().filter_map(|t| t.as_fn()).collect();
        // A name with a body among these is an implementation, and any
        // bodyless declaration of it beside it is one of its overload
        // signatures rather than a function missing its body. A `.d.ts` has
        // bodyless declarations too and no implementation next to them, which
        // is what tells the two apart.
        let implemented: HashSet<String> = fns
            .iter()
            .filter(|f| f.body.is_some())
            .filter_map(|f| f.id.as_ref())
            .map(|id| id.name.as_str().to_string())
            .collect();
        // The key an implementation's signatures are filed under is the one
        // the implementation itself is, which is made once and before it,
        // the signatures coming first. Filed under the bare name, the
        // overloads of a generic `write` in one file were every other file's
        // `write`.
        let mut overload_keys: HashMap<String, String> = HashMap::default();
        for f in fns {
            let Some(id) = &f.id else {
                self.err(f.span, "function needs a name");
                continue;
            };
            if let Some(sym) = self.binding_sym(id)
                && (self.a.es5_ctor_syms.contains_key(&sym) || self.a.null_proto_ctors.contains(&sym))
            {
                continue;
            }
            self.defer_to(id.name.as_str());
            let local = id.name.as_str().to_string();
            // An overload signature: recorded as one of the call shapes the
            // name accepts, and deliberately not registered as a function.
            // Registering it would overwrite the implementation, which is the
            // only one of them with a body to call.
            if f.body.is_none() && implemented.contains(&local) {
                // Under its own type parameters, where it declares any. An
                // overload signature is a shape a call may have rather than a
                // body to enter, so what it says about one is the widest it
                // admits, which is what `declared_signature` binds a
                // signature written as a type to.
                let scope = f.type_parameters.as_ref().map(|ps| self.own_type_params(ps));
                let pushed = scope.is_some();
                if let Some(sc) = scope {
                    self.type_params.push(sc);
                }
                let params = self.param_types(&f.params);
                let ret = match &f.return_type {
                    Some(a) => unwrap_async(self.resolve(&a.type_annotation), f.r#async),
                    None => Ty::Void,
                };
                let predicate = self.predicate_of(f.return_type.as_deref(), &f.params);
                if pushed {
                    self.type_params.pop();
                }
                let over = Overload {
                    params,
                    min_args: required_args(&f.params),
                    rest: f.params.rest.is_some(),
                    ret,
                    predicate,
                };
                let key = match self.fn_key(&local).cloned() {
                    Some(key) => key,
                    None => match overload_keys.get(&local) {
                        Some(key) => key.clone(),
                        None => {
                            let key = self.unique(&local);
                            overload_keys.insert(local.clone(), key.clone());
                            key
                        }
                    },
                };
                let gm = self.generic_member(
                    f.type_parameters.as_deref(),
                    &f.params,
                    f.return_type.as_deref().map(|r| &r.type_annotation),
                );
                self.a.overloads.entry(key.clone()).or_default().push(over);
                self.generic_overloads.entry(key).or_default().push(gm);
                continue;
            }
            // A generic function has no signature until a call site says what
            // its parameters are, so what is kept is the declaration and the
            // signature is built once per set of arguments.
            //
            // A `.js` carries no type parameters, `tsc` having erased them
            // along with the rest, so a generic function in a published
            // package looks plain here and `<T extends ArgsDef>` is written
            // down only next door. The declaration is then the signature and
            // the file is still the body.
            let generic = match &f.type_parameters {
                Some(ps) => Some((self.file, f, type_params_of(ps), None)),
                None => self.typed_by(&local).and_then(|(d, decl)| {
                    let ps = decl.type_parameters.as_ref()?;
                    Some((d, decl, type_params_of(ps), Some((self.file, f))))
                }),
            };
            if let Some((sig_file, sig_decl, params, body)) = generic {
                if sig_decl.params.items.len() != f.params.items.len() {
                    self.err(
                        f.span,
                        format!(
                            "`{local}` takes {} parameters and its declaration declares {}",
                            f.params.items.len(),
                            sig_decl.params.items.len()
                        ),
                    );
                }
                self.generic_fns[file].insert(
                    local.clone(),
                    crate::infer::GenericFn {
                        file: sig_file,
                        name: local,
                        params,
                        decl: crate::infer::GenericSyntax::Fn(sig_decl),
                        body: body.map(|(f, d)| (f, crate::infer::GenericSyntax::Fn(d))),
                        inner: Vec::new(),
                    },
                );
                continue;
            }
            let name = match overload_keys.remove(&local) {
                Some(key) => key,
                None => self.unique(&local),
            };
            self.plain_fns.insert(name.clone(), (f, self.file));
            self.a.fn_scope[file].insert(local.clone(), name.clone());
            let receiver = self.declared_receiver(f.this_param.as_deref());
            // A JavaScript file has no annotations, so where one is typed by
            // a declaration the signature comes from there. The types are
            // resolved with `file` set to the declaration's, because a name it
            // uses is in scope there and not here.
            let (params, declared, min_args) = match self.typed_by_all(&local) {
                Some((d, decls)) => {
                    let save = self.file;
                    self.file = d;
                    let (p, r, min) = self.match_declared_overloads(
                        f.span,
                        &local,
                        f.params.items.len(),
                        f.params.rest.is_some(),
                        &decls,
                    );
                    self.file = save;
                    (p, r.unwrap_or(Ty::Void), min)
                }
                // Nothing describes this one but the calls that reach it,
                // which in a whole-program compiler are all in hand.
                // `infer_params` reads them; what it cannot settle keeps the
                // diagnostic the parameter has today.
                None => {
                    let ((p, r), again) = self.provisionally(|me| {
                        let mut missing = Vec::new();
                        let p = me.param_types_where(&f.params, &mut missing);
                        if !missing.is_empty() {
                            me.defer_params(name.clone(), missing);
                        }
                        let r = match &f.return_type {
                            Some(a) => me.resolve(&a.type_annotation),
                            None => Ty::Void,
                        };
                        (p, r)
                    });
                    if again {
                        self.deferred_sigs.push((DeferredSig::Fn(name.clone()), self.file, f));
                    }
                    (p, r, required_args(&f.params))
                }
            };
            // The body returns `T`; callers see `Promise<T>`. A generator's
            // body hands values over through `yield` and its `TReturn` back
            // through `return`, and the declared `Generator<T, TReturn,
            // TNext>` says what each is. An `async function*` is annotated
            // `AsyncGenerator<T>` and is the same state machine, suspending at
            // `await` as well.
            let (yields, returned, sent) = match (&declared, f.generator, f.r#async) {
                (Ty::Gen(t, r, n), true, false) => ((**t).clone(), (**r).clone(), (**n).clone()),
                (Ty::AsyncGen(t), true, true) => ((**t).clone(), Ty::Void, Ty::Unknown),
                // Not said, so read off the body by `infer_returns`, as what a
                // function returns is where that is not said.
                (_, true, _) if f.return_type.is_none() => (Ty::Void, Ty::Void, Ty::Unknown),
                (_, true, false) => {
                    self.err(f.span, "a generator function's return type is a `Generator<T>`");
                    (Ty::Error, Ty::Void, Ty::Unknown)
                }
                (_, true, true) => {
                    self.err(
                        f.span,
                        "an `async function*`'s return type is an `AsyncGenerator<T>`",
                    );
                    (Ty::Error, Ty::Void, Ty::Unknown)
                }
                _ => (Ty::Void, Ty::Void, Ty::Unknown),
            };
            let ret = if f.generator {
                returned
            } else {
                unwrap_async(declared, f.r#async)
            };
            let n = params.len();
            // What a `true` from this call proves, where the return type says
            // so. Read from the same annotation `ret` came from, which is why
            // it is taken here rather than in `resolve`: the parameter list is
            // in hand and the name in the annotation becomes a position.
            let predicate = self.predicate_of(f.return_type.as_deref(), &f.params);
            let args_use = GenericSyntax::Fn(f).arguments_use();
            self.a.fns.insert(
                name.clone(),
                FnSig {
                    function_kind: GenericSyntax::Fn(f).function_kind(),
                    reads_arguments: args_use != super::ArgumentsUse::None,
                    arguments_length_only: args_use == super::ArgumentsUse::LengthOnly,
                    min_args,
                    rest: f.params.rest.is_some(),
                    is_async: f.r#async,
                    is_generator: f.generator,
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
        }
        self.defer_done();
    }
}

/// Every name a binding pattern introduces, with where it was written.
///
/// A destructuring binds as many names as it names, and each of them is a
/// declaration: `const { a } = x` twice is the same collision `const a` twice
/// is.
fn pattern_names(p: &BindingPattern<'_>, out: &mut Vec<(String, Span)>) {
    match p {
        BindingPattern::BindingIdentifier(id) => out.push((id.name.as_str().to_string(), id.span)),
        BindingPattern::ObjectPattern(o) => {
            for prop in &o.properties {
                pattern_names(&prop.value, out);
            }
            if let Some(rest) = &o.rest {
                pattern_names(&rest.argument, out);
            }
        }
        BindingPattern::ArrayPattern(a) => {
            for el in a.elements.iter().flatten() {
                pattern_names(el, out);
            }
            if let Some(rest) = &a.rest {
                pattern_names(&rest.argument, out);
            }
        }
        BindingPattern::AssignmentPattern(a) => pattern_names(&a.left, out),
    }
}

/// A member whose name is not known until the program runs has no slot to be
/// at, so the one computed name this compiler reads is the one whose slot is
/// settled by what it says.
pub(super) const COMPUTED_NAME: &str = "computed method names are not supported, other than \
     `[Symbol.iterator]`, `[Symbol.asyncIterator]`, `[Symbol.dispose]` and \
     `[Symbol.asyncDispose]`";

/// The number an array-index-like key names, if it is one.
pub(super) fn key_index(s: &str) -> Option<u64> {
    if s.is_empty() || s.len() > 19 || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    if s.len() > 1 && s.starts_with('0') {
        return None;
    }
    s.parse::<u64>().ok().filter(|&index| index < u32::MAX as u64)
}

/// Every member of a class that a subclass could replace, in one order.
///
/// Sorted by name within each kind and the kinds in a fixed order, because the
/// index is what a base-typed pointer reads and two runs of the compiler have
/// to agree on it.
fn own_slots(c: &ClassInfo) -> Vec<VSlot> {
    let mut out: Vec<VSlot> = Vec::new();
    // A `#private` member is not reachable from a subclass and cannot be
    // replaced by one, so it is never dispatched through.
    let mut names: Vec<&String> = c.methods.keys().filter(|n| !n.starts_with('#')).collect();
    names.sort();
    out.extend(names.iter().map(|n| VSlot::Method((*n).clone())));
    let mut names: Vec<&String> = c.getters.keys().collect();
    names.sort();
    out.extend(names.iter().map(|n| VSlot::Get((*n).clone())));
    let mut names: Vec<&String> = c.setters.keys().collect();
    names.sort();
    out.extend(names.iter().map(|n| VSlot::Set((*n).clone())));
    out
}

/// A member name as it can appear in a symbol.
///
/// `#` is not a character an unquoted LLVM identifier may hold, and a private
/// member is the only name that has one.
pub fn symbolic(name: &str) -> String {
    let (prefix, rest) = if let Some(r) = name.strip_prefix("@@") {
        ("sym$", r)
    } else if let Some(r) = name.strip_prefix('#') {
        ("priv$", r)
    } else {
        ("", name)
    };
    let plain =
        |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '.';
    if rest.chars().all(plain) {
        return format!("{prefix}{rest}");
    }
    // A member whose name a computed key gave it is a property name and not an
    // identifier: `~effect/Equal` holds two characters an unquoted LLVM name
    // may not. Escaped by code point rather than replaced, because `a/b` and
    // `a.b` are two members and a plain substitution would make them one
    // symbol.
    let escaped: String = rest
        .chars()
        .map(|c| if plain(c) { c.to_string() } else { format!("${:x}$", c as u32) })
        .collect();
    format!("{prefix}{escaped}")
}

/// Whether a constructor parameter also declares a field.
///
/// `constructor(public n: number)` is TypeScript's shorthand for a field, a
/// parameter and the store between them, and it is how most classes are
/// written.
pub fn is_param_property(p: &FormalParameter<'_>) -> bool {
    p.accessibility.is_some() || p.readonly || p.r#override
}

/// The type a literal initialiser says a field holds.
///
/// `None` for anything that is not settled by looking at it, which keeps the
/// answer independent of what this pass has declared so far: a class body is
/// walked to work out a layout, and a layout cannot wait on an expression that
/// names a class whose layout is not known yet.
/// The type a literal has where nothing widens it, which is what `as const`
/// asks for. `literal_ty` beside it is the widened one an ordinary property
/// gets.
pub(super) fn narrow_literal_ty(e: &Expression<'_>) -> Option<Ty> {
    match e {
        Expression::StringLiteral(s) => Some(Ty::StrLit(s.value.as_str().to_string())),
        Expression::BooleanLiteral(_) => Some(Ty::Bool),
        Expression::NumericLiteral(n) => whole(n.value).map(|v| Ty::NumSet(vec![v])),
        Expression::ParenthesizedExpression(p) => narrow_literal_ty(&p.expression),
        Expression::UnaryExpression(u)
            if u.operator == UnaryOperator::UnaryNegation =>
        {
            match &u.argument {
                Expression::NumericLiteral(n) => whole(-n.value).map(|v| Ty::NumSet(vec![v])),
                _ => None,
            }
        }
        _ => None,
    }
}

/// The string an expression was written as, where it was written as one.
///
/// Syntax rather than a type: a string expression widens to `string` and a
/// `const` bound to one widens with it, so what a key needs is the text and
/// not the answer the value world settled on. `string_literal` is the same
/// question without the two spellings a declaration uses.
fn written_string(e: &Expression<'_>) -> Option<String> {
    match e {
        Expression::TemplateLiteral(t) if t.expressions.is_empty() => {
            t.quasis.first().map(|q| q.value.raw.as_str().to_string())
        }
        Expression::TSAsExpression(a) => written_string(&a.expression),
        other => string_literal(other),
    }
}

/// The literal type an initialiser was written with, where a `readonly` field
/// keeps it.
///
/// `literal_ty` widens, which is what a field a program may write has to do.
/// A `readonly` one holds the value it was given and nothing else, so `tsc`
/// answers the literal and so does this.
fn written_literal(e: &Expression<'_>) -> Option<Ty> {
    match e {
        Expression::StringLiteral(s) => Some(Ty::StrLit(s.value.as_str().to_string())),
        Expression::NumericLiteral(n) if is_integral(n.value) => {
            Some(Ty::NumSet(vec![n.value as i64]))
        }
        Expression::ParenthesizedExpression(p) => written_literal(&p.expression),
        _ => None,
    }
}

fn literal_ty(e: &Expression<'_>) -> Option<Ty> {
    match e {
        Expression::NumericLiteral(_) => Some(Ty::Num),
        Expression::StringLiteral(_) => Some(Ty::Str),
        Expression::BooleanLiteral(_) => Some(Ty::Bool),
        Expression::BigIntLiteral(_) => Some(Ty::BigInt),
        Expression::TemplateLiteral(t) if t.expressions.is_empty() => Some(Ty::Str),
        Expression::ParenthesizedExpression(p) => literal_ty(&p.expression),
        // `-1` and `+1`, which are a unary operator over a literal rather than
        // a literal, and are how half the negative constants in any program
        // are written.
        Expression::UnaryExpression(u)
            if matches!(
                u.operator,
                UnaryOperator::UnaryNegation | UnaryOperator::UnaryPlus
            ) =>
        {
            matches!(literal_ty(&u.argument), Some(Ty::Num)).then_some(Ty::Num)
        }
        _ => None,
    }
}

/// One more order for a layout's properties: one a value was made in when
/// `written`, and a declaration's otherwise.
///
/// Only values can disagree. `type T = { b: number; a: number }` makes no
/// object, so `const t: T = { a: 1, b: 2 }` enumerates `a` first as node
/// does. Each value's order is a constraint rather than an answer: `{ f1, tail
/// }` and `{ f40, tail }` of one layout agree about `tail` and say nothing
/// about `f1` against `f40`, and what they leave open the declaration
/// decides. The latest declaration is the one kept, which is what re-reading
/// a layout once its bases are known relies on.
pub(super) fn record_key_order(sh: &mut crate::infer::Shape, keys: Vec<String>, written: bool) {
    // A layout pushed with its order and nothing more is one a value was
    // made in: the runtime's records are.
    if sh.written_keys.is_empty() && sh.declared_keys.is_empty() && !sh.keys.is_empty() {
        sh.written_keys.push(sh.keys.clone());
    }
    if !written {
        sh.declared_keys = keys;
    } else if !sh.written_keys.contains(&keys) {
        sh.written_keys.push(keys);
    }
    // Each order a value was made in joins the first set it agrees with, and
    // one agreeing with none is an order of its own.
    let mut sets: Vec<Vec<Vec<String>>> = Vec::new();
    let mut orders: Vec<Vec<String>> = Vec::new();
    let mut which = Vec::with_capacity(sh.written_keys.len());
    for order in &sh.written_keys {
        let joined = (0..sets.len()).find_map(|at| {
            let mut with = sets[at].clone();
            with.push(order.clone());
            settle_key_order(&sh.declared_keys, &with).map(|settled| (at, settled))
        });
        let at = match joined {
            Some((at, settled)) => {
                sets[at].push(order.clone());
                orders[at] = settled;
                at
            }
            None => {
                let alone = std::slice::from_ref(order);
                orders.push(settle_key_order(&sh.declared_keys, alone).unwrap_or_else(|| order.clone()));
                sets.push(alone.to_vec());
                sets.len() - 1
            }
        };
        which.push(at as u32);
    }
    let first = orders.first().cloned().or_else(|| settle_key_order(&sh.declared_keys, &[]));
    sh.keys = first.unwrap_or_default();
    // Runtime C records (`@rec ...`) are allocated with fixed C `sizeof(TsRec...)`
    // and never carry a trailing order-tag word; adding `key_orders` would grow
    // their emitted layout past what C allocated and mismatch `ts_free`.
    let is_runtime_rec = sh.name.as_deref().is_some_and(|n| n.starts_with("@rec "));
    sh.key_conflict = !is_runtime_rec && orders.len() > 1;
    sh.key_orders = if !is_runtime_rec && orders.len() > 1 { orders } else { Vec::new() };
    sh.written_order = which;
}

/// The one order every written order agrees with, ties going to the
/// declaration and then to whichever order named a key first; `None` where two
/// written orders disagree about a pair of keys both have, which is what makes
/// them two orders of the layout rather than one.
fn settle_key_order(declared: &[String], written: &[Vec<String>]) -> Option<Vec<String>> {
    let mut names: Vec<&String> = declared.iter().collect();
    for order in written {
        for key in order {
            if !names.contains(&key) {
                names.push(key);
            }
        }
    }
    let at = |key: &String| names.iter().position(|n| *n == key).unwrap_or(usize::MAX);
    let mut before: Vec<Vec<usize>> = vec![Vec::new(); names.len()];
    let mut waiting = vec![0usize; names.len()];
    for order in written {
        for pair in order.windows(2) {
            let (from, to) = (at(&pair[0]), at(&pair[1]));
            if !before[from].contains(&to) {
                before[from].push(to);
                waiting[to] += 1;
            }
        }
    }
    let mut out = Vec::with_capacity(names.len());
    let mut done = vec![false; names.len()];
    while out.len() < names.len() {
        let next = (0..names.len()).find(|&i| !done[i] && waiting[i] == 0)?;
        done[next] = true;
        out.push(names[next].clone());
        for &to in &before[next] {
            waiting[to] -= 1;
        }
    }
    Some(js_key_order(out))
}


/// Instance field definitions run even without an explicit constructor.
fn has_field_inits(class: &Class<'_>) -> bool {
    class.body.body.iter().any(|el| {
        matches!(el, ClassElement::PropertyDefinition(pd) if !pd.r#static && !pd.declare)
    })
}

/// Container unions need stable tagged IDs; object-only recursive unions
/// continue to use their discriminated layout reservations.
fn recursive_container_body(body: &TSType<'_>, name: &str) -> bool {
    let TSType::TSUnionType(union) = body else { return false };
    union.types.iter().any(|arm| {
        let container = match arm {
            TSType::TSArrayType(_) => true,
            TSType::TSTypeReference(reference) => matches!(&reference.type_name,
                TSTypeName::IdentifierReference(id)
                    if matches!(id.name.as_str(), "Array" | "ReadonlyArray" | "Record")),
            _ => false,
        };
        container && mentions_name(arm, name)
    })
}


/// An alias whose body is the container, an array or a record written any
/// of the ways one is, and whose own name is somewhere in what it holds.
fn recursive_container_itself(body: &TSType<'_>, name: &str) -> bool {
    let container = match body {
        TSType::TSParenthesizedType(p) => return recursive_container_itself(&p.type_annotation, name),
        TSType::TSTypeOperatorType(o) if o.operator == TSTypeOperatorOperator::Readonly => {
            return recursive_container_itself(&o.type_annotation, name);
        }
        TSType::TSArrayType(_) => true,
        TSType::TSTypeReference(reference) => matches!(&reference.type_name,
            TSTypeName::IdentifierReference(id)
                if matches!(id.name.as_str(), "Array" | "ReadonlyArray" | "Record")),
        TSType::TSTypeLiteral(literal) => {
            matches!(literal.members.as_slice(), [TSSignature::TSIndexSignature(_)])
        }
        _ => false,
    };
    container && mentions_name(body, name)
}

/// Whether this type names `want` anywhere inside it.
///
/// What it decides is whether an alias for an object type has to reserve its
/// layout before resolving its body, generic or not. Deliberately syntactic:
/// a name this does not reach is one more rewrite, which is what the alias
/// already was.
///
/// The walk is the generated visitor rather than a hand-written match, so a
/// type position nobody thought of is covered rather than answered `false`. A
/// method signature and a function type were two it used to miss, and missing
/// one is a depth-bound error at every node the expansion reached by then.
/// Whether a type written this way comes to a layout: an object type, or an
/// intersection with one in it.
fn lays_out(t: &TSType<'_>) -> bool {
    match t {
        TSType::TSTypeLiteral(_) => true,
        TSType::TSParenthesizedType(p) => lays_out(&p.type_annotation),
        TSType::TSIntersectionType(i) => i.types.iter().any(lays_out),
        _ => false,
    }
}

/// A record or an array holding `unknown`s, kept absent where it may be.
fn opaque_container(t: &Ty) -> Option<Ty> {
    let held = match t.inner() {
        Ty::Dict(_) => Ty::Dict(Arc::new(Ty::Unknown)),
        Ty::Array(_) => Ty::Array(Arc::new(Ty::Unknown)),
        _ => return None,
    };
    Some(match t.nullish() {
        Some(n) => held.opt_with(n),
        None => held,
    })
}

/// Whether a type names a type parameter anywhere in it, which makes it one
/// type per instantiation rather than one the program reads once.
fn names_type_parameter(semantic: &oxc_semantic::Semantic<'_>, t: &TSType<'_>) -> bool {
    struct Finder<'s, 'b> {
        semantic: &'s oxc_semantic::Semantic<'b>,
        found: bool,
    }
    impl<'a> oxc_ast_visit::Visit<'a> for Finder<'_, '_> {
        fn visit_ts_type_reference(&mut self, it: &TSTypeReference<'a>) {
            if let TSTypeName::IdentifierReference(id) = &it.type_name
                && let Some(rid) = id.reference_id.get()
                && let Some(sym) = self.semantic.scoping().get_reference(rid).symbol_id()
            {
                let declared = self.semantic.scoping().symbol_declaration(sym);
                if matches!(self.semantic.nodes().kind(declared), oxc_ast::AstKind::TSTypeParameter(_)) {
                    self.found = true;
                }
            }
            oxc_ast_visit::walk::walk_ts_type_reference(self, it);
        }
    }
    let mut f = Finder { semantic, found: false };
    oxc_ast_visit::Visit::visit_ts_type(&mut f, t);
    f.found
}

fn mentions_name(t: &TSType<'_>, want: &str) -> bool {
    struct Finder<'n> {
        want: &'n str,
        found: bool,
    }
    impl<'a> oxc_ast_visit::Visit<'a> for Finder<'_> {
        fn visit_ts_type_reference(&mut self, it: &TSTypeReference<'a>) {
            if let TSTypeName::IdentifierReference(id) = &it.type_name
                && id.name == self.want
            {
                self.found = true;
            }
            oxc_ast_visit::walk::walk_ts_type_reference(self, it);
        }
    }
    let mut f = Finder { want, found: false };
    oxc_ast_visit::Visit::visit_ts_type(&mut f, t);
    f.found
}

/// The names a class's own instance members assign on `this` with `=`. An
/// arrow keeps the member's `this` and is walked; a `function` or a class
/// written inside has a `this` of its own and is not.
fn this_writes(class: &Class<'_>) -> Vec<String> {
    struct Finder {
        found: Vec<String>,
    }
    impl<'a> oxc_ast_visit::Visit<'a> for Finder {
        fn visit_assignment_expression(&mut self, it: &AssignmentExpression<'a>) {
            if it.operator == AssignmentOperator::Assign
                && let AssignmentTarget::StaticMemberExpression(m) = &it.left
                && matches!(m.object, Expression::ThisExpression(_))
                && !self.found.iter().any(|n| n == m.property.name.as_str())
            {
                self.found.push(m.property.name.to_string());
            }
            oxc_ast_visit::walk::walk_assignment_expression(self, it);
        }
        fn visit_function(&mut self, _: &Function<'a>, _: oxc_syntax::scope::ScopeFlags) {}
        fn visit_class(&mut self, _: &Class<'a>) {}
    }
    let mut f = Finder { found: Vec::new() };
    for el in &class.body.body {
        match el {
            ClassElement::MethodDefinition(m) if !m.r#static => {
                if let Some(body) = &m.value.body {
                    oxc_ast_visit::Visit::visit_function_body(&mut f, body);
                }
            }
            ClassElement::PropertyDefinition(p) if !p.r#static => {
                if let Some(value) = &p.value {
                    oxc_ast_visit::Visit::visit_expression(&mut f, value);
                }
            }
            _ => {}
        }
    }
    f.found
}

pub(super) fn js_key_order(names: Vec<String>) -> Vec<String> {
    let mut indices: Vec<String> =
        names.iter().filter(|n| key_index(n).is_some()).cloned().collect();
    indices.sort_by_key(|s| key_index(s).unwrap_or(u64::MAX));
    let rest = names.into_iter().filter(|n| key_index(n).is_none());
    indices.into_iter().chain(rest).collect()
}

/// Layout order, which is canonical rather than written: an integer-like key
/// by its number, everything else alphabetically. Two literals that spell the
/// same properties in different orders therefore share one set of offsets, and
/// a tuple, whose keys are its positions, keeps them in order.
/// A layout's fields in the order the layout rule puts them.
pub(super) fn sort_layout(fields: &mut [Field]) {
    fields.sort_by(layout_cmp);
}

/// How a row's reader is spelled in the interning key.
///
/// Empty for the cell every other layout has, so a shape that has nothing to
/// do with sqlite keys exactly as it always did.
fn cell_mark(c: crate::infer::Cell) -> &'static str {
    match c {
        crate::infer::Cell::Any => "",
        crate::infer::Cell::Int => "i:",
        crate::infer::Cell::Real => "r:",
        crate::infer::Cell::Text => "t:",
        crate::infer::Cell::Blob => "b:",
    }
}

fn layout_cmp(a: &Field, b: &Field) -> std::cmp::Ordering {
    match (key_index(&a.name), key_index(&b.name)) {
        (Some(x), Some(y)) => x.cmp(&y),
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (None, None) => a.name.cmp(&b.name),
    }
}

/// The value of an enum member's initialiser, where it is a literal.
/// What an enum member's initialiser is worth, where it is one of
/// TypeScript's constant enum expressions: a literal, an earlier member or
/// another enum's, and the unary and binary operators over those, with the
/// bitwise ones on thirty-two bits as they are in JavaScript. `member` answers
/// a bare name out of the enum being read and `E.name` out of another.
fn enum_constant(
    e: &Expression<'_>,
    member: &dyn Fn(Option<&str>, &str) -> Option<EnumVal>,
) -> Option<EnumVal> {
    use EnumVal::{Num, Str};
    let int32 = |x: f64| if x.is_finite() { x.trunc().rem_euclid(4_294_967_296.0) as u32 as i32 } else { 0 };
    match e {
        Expression::NumericLiteral(n) => Some(Num(n.value)),
        Expression::StringLiteral(s) => Some(Str(s.value.as_str().to_string())),
        Expression::TemplateLiteral(t) if t.expressions.is_empty() => {
            t.quasis.first().and_then(|q| q.value.cooked).map(|text| Str(text.as_str().to_string()))
        }
        Expression::ParenthesizedExpression(p) => enum_constant(&p.expression, member),
        Expression::Identifier(id) => member(None, id.name.as_str()),
        Expression::StaticMemberExpression(m) => match &m.object {
            Expression::Identifier(of) => member(Some(of.name.as_str()), m.property.name.as_str()),
            _ => None,
        },
        Expression::UnaryExpression(u) => match (u.operator, enum_constant(&u.argument, member)?) {
            (UnaryOperator::UnaryNegation, Num(x)) => Some(Num(-x)),
            (UnaryOperator::UnaryPlus, Num(x)) => Some(Num(x)),
            (UnaryOperator::BitwiseNot, Num(x)) => Some(Num(f64::from(!int32(x)))),
            _ => None,
        },
        Expression::BinaryExpression(b) => {
            use BinaryOperator as B;
            match (enum_constant(&b.left, member)?, b.operator, enum_constant(&b.right, member)?) {
                (Str(l), B::Addition, Str(r)) => Some(Str(l + &r)),
                (Num(l), op, Num(r)) => Some(Num(match op {
                    B::Addition => l + r,
                    B::Subtraction => l - r,
                    B::Multiplication => l * r,
                    B::Division => l / r,
                    B::Remainder => l % r,
                    B::Exponential => l.powf(r),
                    B::BitwiseAnd => f64::from(int32(l) & int32(r)),
                    B::BitwiseOR => f64::from(int32(l) | int32(r)),
                    B::BitwiseXOR => f64::from(int32(l) ^ int32(r)),
                    B::ShiftLeft => f64::from(int32(l).wrapping_shl(int32(r) as u32 & 31)),
                    B::ShiftRight => f64::from(int32(l).wrapping_shr(int32(r) as u32 & 31)),
                    B::ShiftRightZeroFill => f64::from((int32(l) as u32).wrapping_shr(int32(r) as u32 & 31)),
                    _ => return None,
                })),
                _ => None,
            }
        }
        _ => None,
    }
}

/// The text of a string literal, where the expression is one.
pub(super) fn string_literal(e: &Expression<'_>) -> Option<String> {
    match e {
        Expression::StringLiteral(s) => Some(crate::ty::lone_spelled(s.value.as_str(), s.lone_surrogates)),
        Expression::ParenthesizedExpression(p) => string_literal(&p.expression),
        _ => None,
    }
}

pub(super) fn is_import_meta(e: &Expression<'_>) -> bool {
    matches!(e, Expression::ImportMeta(_))
}

/// Whether a type annotation is literally `never` (possibly parenthesized), as
/// opposed to a conditional or indexed type that collapsed to `never` under
/// erased generic parameters.
pub(super) fn is_literal_never(mut t: &TSType<'_>) -> bool {
    while let TSType::TSParenthesizedType(p) = t {
        t = &p.type_annotation;
    }
    matches!(t, TSType::TSNeverKeyword(_))
}

/// One argument of a call after a tuple spread has been written out.
pub(super) enum Flat<'a> {
    Expr(&'a Expression<'a>),
    /// An element of a spread tuple, which has no expression of its own.
    Spread(Span, Ty),
    /// A spread of an array, whose length is not known where the call is
    /// compiled. It stands for however many arguments there turn out to be, so
    /// it is only a call at all where a rest parameter is what receives them.
    Rest(Span, Ty, usize),
}

fn export_name(n: &ModuleExportName<'_>) -> String {
    match n {
        ModuleExportName::IdentifierName(i) => i.name.as_str().to_string(),
        ModuleExportName::IdentifierReference(i) => i.name.as_str().to_string(),
        ModuleExportName::StringLiteral(l) => l.value.as_str().to_string(),
    }
}

/// The names one exported declaration introduces.
/// The names a file exports that it declares or re-exports by name, read off
/// its top level: what an overlay answers for its module, known before any
/// file's exports are collected.
pub(super) fn exported_names(body: &[Statement<'_>]) -> HashSet<String> {
    let mut out = HashSet::default();
    for stmt in body {
        match stmt {
            Statement::ExportDeclaration(d) => out.extend(declared_names(&d.declaration)),
            Statement::ExportNamedDeclaration(d) => out.extend(d.specifiers.iter().map(|sp| export_name(&sp.exported))),
            Statement::ExportFromDeclaration(d) => out.extend(d.specifiers.iter().map(|sp| export_name(&sp.exported))),
            _ => {}
        }
    }
    out
}

pub(super) fn declared_names(d: &Declaration<'_>) -> Vec<String> {
    match d {
        Declaration::FunctionDeclaration(f) => {
            f.id.iter().map(|i| i.name.as_str().to_string()).collect()
        }
        Declaration::ClassDeclaration(c) => {
            c.id.iter().map(|i| i.name.as_str().to_string()).collect()
        }
        Declaration::TSTypeAliasDeclaration(t) => vec![t.id.name.as_str().to_string()],
        Declaration::TSInterfaceDeclaration(t) => vec![t.id.name.as_str().to_string()],
        Declaration::TSEnumDeclaration(t) => vec![t.id.name.as_str().to_string()],
        // A namespace of types is a name a program imports on its own and
        // then writes members under, and reaching it needs the export to say
        // so. `export declare namespace Repeat { interface Options {} }` is
        // Effect's own shape, and `import type { Repeat }` beside it read as
        // "not exported by".
        Declaration::TSNamespaceDeclaration(m) => vec![m.id.name.as_str().to_string()],
        Declaration::VariableDeclaration(v) => v
            .declarations
            .iter()
            .filter_map(|x| match &x.id {
                BindingPattern::BindingIdentifier(i) => Some(i.name.as_str().to_string()),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    }
}

/// Parameters that must be supplied: everything before the first default or
/// optional marker.
/// What the body of a function returns, given what its signature says.
///
/// An `async` function's declared type is what the caller sees, and the body
/// returns what is inside it. Writing `Promise<T>` and returning `T` is the
/// only shape the language allows, so the two differ by exactly this.
pub(super) fn unwrap_async(declared: Ty, is_async: bool) -> Ty {
    match (&declared, is_async) {
        (Ty::Promise(t), true) => (**t).clone(),
        _ => declared,
    }
}

/// The text a discriminant literal is filed under.
///
/// A string tag is its own value and a whole-number tag is its decimal form.
/// What the tag *is* only has to tell the members apart: the word written into
/// the object is the member's position, so one table serves both and nothing
/// downstream has to know which kind it was.
pub(super) fn tag_literal(t: &Ty) -> Option<String> {
    match t {
        Ty::StrLit(v) => Some(v.clone()),
        Ty::NumSet(ns) if ns.len() == 1 => Some(ns[0].to_string()),
        _ => None,
    }
}

pub(super) fn required_args(params: &FormalParameters<'_>) -> usize {
    params
        .items
        .iter()
        .rposition(|p| p.initializer.is_none() && !p.optional)
        .map_or(0, |index| index + 1)
}

/// The fewest arguments a call through a written function *type* may pass.
///
/// The required items and nothing else. A rest collects whatever is left, so
/// it adds nothing to the minimum: `(sep: string, ...parts: string[]) => string`
/// takes one argument and up.
///
/// It used to answer `total` where a rest was written, which counted the rest
/// itself as required, because a function type carried no way to say it had
/// one and a call through it checked argument against parameter by position.
/// `FnTy::rest` is that way, so the minimum is now the ordinary one and
/// `join("-")` compiles.
/// A derived layout begins with its base's, which is the rule a class already
/// keeps: `inherit_class` writes `b.fields` before the class's own and says
/// why. An interface sorted the two together, so whether `interface B extends
/// A` was assignable to `A` came down to whether `A`'s names sort before
/// `B`'s, and `{ z }` with `{ a, z }` shares no prefix.
///
/// Only the names the bases did not give it are sorted. Theirs keep the order
/// the base laid them out in, so the prefix holds at every depth and a read
/// through the base type is at the offset the base has.
fn base_first(fields: Vec<Field>, base_names: &[String]) -> Vec<Field> {
    if base_names.is_empty() {
        let mut fields = fields;
        fields.sort_by(layout_cmp);
        return fields;
    }
    let mut own: Vec<Field> =
        fields.iter().filter(|f| !base_names.contains(&f.name)).cloned().collect();
    own.sort_by(layout_cmp);
    let mut ordered: Vec<Field> = Vec::with_capacity(fields.len());
    for name in base_names {
        if let Some(f) = fields.iter().find(|f| f.name == *name) {
            ordered.push(f.clone());
        }
    }
    ordered.extend(own);
    ordered
}

impl<'a> Infer<'a> {
    /// The arrow an initialiser is, through casts and through a call to an
    /// identity: `f as any` is the whole of `Struct.lambda`'s body, and a
    /// callee whose body is its one parameter answers its argument.
    fn identity_argument(&mut self, init: &'a Expression<'a>) -> Option<&'a ArrowFunctionExpression<'a>> {
        match init.without_parentheses() {
            Expression::ArrowFunctionExpression(a) => Some(a),
            Expression::TSAsExpression(a) => self.identity_argument(&a.expression),
            Expression::TSSatisfiesExpression(a) => self.identity_argument(&a.expression),
            Expression::CallExpression(c) => {
                let arg = self.identity_call(c)?;
                self.identity_argument(arg)
            }
            _ => None,
        }
    }

    /// The argument a call to an identity answers: a callee whose one
    /// parameter is the whole of what it returns, through casts.
    pub(super) fn identity_call(&mut self, c: &'a CallExpression<'a>) -> Option<&'a Expression<'a>> {
        let [arg] = &c.arguments[..] else { return None };
        let arg = arg.as_expression()?;
        // Named directly, and never through a `const` standing for it: a
        // call through one is checked against the binding's initialisation,
        // which a call that is its argument would step over.
        let file = self.file as usize;
        let g = match c.callee.without_parentheses() {
            Expression::Identifier(id) => self.generic_fns[file].get(id.name.as_str()).cloned(),
            Expression::StaticMemberExpression(m) => match self.module_of(&m.object) {
                Some(Dep::File(home)) => self.exports[home as usize]
                    .get(m.property.name.as_str())
                    .and_then(|e| e.generic_fn.clone()),
                _ => None,
            },
            _ => None,
        }?;
        // A `const` parameter reads its argument for the literal types it
        // was written with, and a list of different ones as the tuple of
        // them: that is an answer the argument typed on its own would not
        // give, so the call is the instantiation it would be anyway.
        if g.params.iter().any(|p| p.is_const) {
            return None;
        }
        let (_, code) = g.code();
        let params = code.params();
        let [only] = &params.items[..] else { return None };
        if params.rest.is_some() {
            return None;
        }
        let BindingPattern::BindingIdentifier(param) = &only.pattern else { return None };
        let answers = match code.body()? {
            LamBody::Expr(e) => Some(e),
            LamBody::Block(b) => match &b.statements[..] {
                [Statement::ReturnStatement(r)] => r.argument.as_ref(),
                _ => None,
            },
        }?;
        let mut returned = answers.without_parentheses();
        while let Expression::TSAsExpression(a) = returned {
            returned = a.expression.without_parentheses();
        }
        let Expression::Identifier(name) = returned else { return None };
        (name.name == param.name).then_some(arg)
    }

    /// The one generic call signature an annotation is, written as a type
    /// or as the name of an interface declaring one beside its members.
    fn signature_of_annotation(&mut self, t: &'a TSType<'a>) -> Option<crate::infer::GenericSyntax<'a>> {
        if let Some(decl) = signature_syntax(t) {
            return Some(decl);
        }
        let TSType::TSTypeReference(r) = t else { return None };
        let TSTypeName::IdentifierReference(id) = &r.type_name else { return None };
        let file = self.file as usize;
        let d = self.shape_by_name[file]
            .get(id.name.as_str())
            .and_then(|idx| self.interface_declarations.get(idx))
            .map(|(_, _, d)| *d)
            .or_else(|| self.generic_shapes[file].get(id.name.as_str()).map(|(_, d)| *d))?;
        if d.type_parameters.is_some() {
            return None;
        }
        let mut calls = d.body.body.iter().filter_map(|m| match m {
            TSSignature::TSCallSignatureDeclaration(c) if c.type_parameters.is_some() => Some(c),
            _ => None,
        });
        let (Some(one), None) = (calls.next(), calls.next()) else { return None };
        Some(crate::infer::GenericSyntax::Sig(one))
    }
}

/// The one signature a generic annotation is, as syntax a call can read its
/// type parameters off: `loader::generic_signature` is the test.
fn signature_syntax<'a>(t: &'a TSType<'a>) -> Option<crate::infer::GenericSyntax<'a>> {
    match t {
        TSType::TSFunctionType(f) => Some(crate::infer::GenericSyntax::FnType(f)),
        TSType::TSTypeLiteral(l) => match &l.members[..] {
            [TSSignature::TSCallSignatureDeclaration(c)] => Some(crate::infer::GenericSyntax::Sig(c)),
            _ => None,
        },
        TSType::TSParenthesizedType(p) => signature_syntax(&p.type_annotation),
        _ => None,
    }
}

/// Whether a construct signature is one nothing can invoke: a parameter of
/// `never`, which no value has. TypeScript uses the form as a brand, and
/// `Shape::brands` is where one lands.
///
/// Read off the spelling rather than the resolved type, because the two
/// readers of it walk the members before any is resolved, and one predicate
/// is what keeps them agreeing about which member is a brand.
fn is_brand(c: &TSConstructSignatureDeclaration<'_>) -> bool {
    c.params.items.iter().any(|p| {
        p.type_annotation
            .as_ref()
            .is_some_and(|a| matches!(a.type_annotation, TSType::TSNeverKeyword(_)))
    })
}

/// Two sets of brands as one, sorted and without repeats, so that the order
/// the parts of a join or the clauses of an `extends` were written in does
/// not make two keys of one set.
fn merge_brands(mut own: Vec<Ty>, inherited: Vec<Ty>) -> Vec<Ty> {
    own.extend(inherited);
    own.sort();
    own.dedup();
    own
}

pub(super) fn type_min_args(params: &FormalParameters<'_>, _total: usize) -> usize {
    required_args(params)
}

/// A field's name, including a `#private` one, which is an ordinary field
/// under a name no ordinary property can collide with.
pub fn field_name(key: &PropertyKey<'_>) -> Option<String> {
    match key {
        PropertyKey::PrivateIdentifier(p) => Some(format!("#{}", p.name)),
        other => prop_name(other),
    }
}

pub fn prop_name(key: &PropertyKey<'_>) -> Option<String> {
    match key {
        PropertyKey::StaticIdentifier(id) => Some(id.name.as_str().to_string()),
        PropertyKey::StringLiteral(s) => Some(crate::ty::lone_spelled(s.value.as_str(), s.lone_surrogates)),
        PropertyKey::NumericLiteral(number) => Some(number.value.to_js_string()),
        // The two well-known symbols a loop reads, and only those. A symbol is
        // not a value here, so this is not a computed name being evaluated: it
        // is the spelling the specification gives a member whose slot is
        // known, read off the expression the way `compression_format` reads
        // its own. The names they take are the specification's `@@iterator`
        // and `@@asyncIterator`, which no identifier and no string key can
        // collide with.
        //
        // Every other computed name is refused, and has to be: a member whose
        // name is not known until the program runs has no slot to be at.
        PropertyKey::StaticMemberExpression(m) => well_known_symbol(m).map(str::to_string),
        _ => None,
    }
}

/// The member a `Symbol.x` names, where it names one this compiler reads.
///
/// `*[Symbol.iterator]()` as a declaration and `x[Symbol.iterator]()` as a
/// call are one member spelled twice, and neither evaluates anything: a symbol
/// is not a value here, so the expression is read rather than typed.
/// The same, for an index written as an expression rather than a member.
/// The receiver of an iteration symbol's call, through an `as Iterable<T>` or
/// `as AsyncIterable<T>` around it: the assertion changes no value, and
/// `(x as AsyncIterable<T>)[Symbol.asyncIterator]()` is the call of `x`'s own
/// method, which a class has and the generator the type is spelled as here is
/// not.
pub fn iteration_receiver<'b, 'a>(e: &'b Expression<'a>) -> &'b Expression<'a> {
    let Expression::TSAsExpression(cast) = e.without_parentheses() else { return e };
    let oxc_ast::ast::TSType::TSTypeReference(r) = &cast.type_annotation else { return e };
    let oxc_ast::ast::TSTypeName::IdentifierReference(id) = &r.type_name else { return e };
    match id.name.as_str() {
        "Iterable" | "AsyncIterable" | "IterableIterator" | "AsyncIterableIterator" => &cast.expression,
        _ => e,
    }
}

pub fn well_known_symbol_of(e: &Expression<'_>) -> Option<&'static str> {
    let Expression::StaticMemberExpression(m) = e else { return None };
    well_known_symbol(m)
}

pub fn well_known_symbol(m: &oxc_ast::ast::StaticMemberExpression<'_>) -> Option<&'static str> {
    if !m.object.is_specific_id("Symbol") {
        return None;
    }
    match m.property.name.as_str() {
        "iterator" => Some(ITERATOR),
        "asyncIterator" => Some(ASYNC_ITERATOR),
        "dispose" => Some(DISPOSE),
        "asyncDispose" => Some(ASYNC_DISPOSE),
        "toStringTag" => Some(TO_STRING_TAG),
        _ => None,
    }
}

/// How a well-known symbol's member is written back to the reader, which is
/// the source spelling rather than the name it is filed under.
pub fn symbol_spelling(name: &str) -> String {
    if let Some(key) = name.strip_prefix("@@sym:") {
        return format!("Symbol.for({key:?})");
    }
    format!("Symbol.{}", name.trim_start_matches('@'))
}

/// Every `Object.defineProperty(...)` written as a statement under one,
/// through the blocks a constructor body puts one in.
fn define_property_calls<'a, 'b>(st: &'b Statement<'a>, out: &mut Vec<&'b CallExpression<'a>>) {
    match st {
        Statement::ExpressionStatement(e) => {
            if let Expression::CallExpression(c) = e.expression.without_parentheses()
                && define_property_call(c).is_some()
            {
                out.push(c);
            }
        }
        Statement::BlockStatement(b) => b.body.iter().for_each(|s| define_property_calls(s, out)),
        Statement::IfStatement(i) => {
            define_property_calls(&i.consequent, out);
            if let Some(a) = &i.alternate {
                define_property_calls(a, out);
            }
        }
        Statement::TryStatement(t) => {
            t.block.body.iter().for_each(|s| define_property_calls(s, out));
            if let Some(h) = &t.handler {
                h.body.body.iter().for_each(|s| define_property_calls(s, out));
            }
            if let Some(f) = &t.finalizer {
                f.body.iter().for_each(|s| define_property_calls(s, out));
            }
        }
        _ => {}
    }
}

/// `x as any` and `x as unknown`, answering `x`: the cast tells `tsc` to
/// stop looking and changes nothing about the value, so a read through it
/// is a read of `x`.
pub fn cast_to_any<'a, 'b>(e: &'b Expression<'a>) -> Option<&'b Expression<'a>> {
    match e.without_parentheses() {
        Expression::TSAsExpression(a)
            if matches!(a.type_annotation, TSType::TSAnyKeyword(_) | TSType::TSUnknownKeyword(_)) =>
        {
            Some(&a.expression)
        }
        _ => None,
    }
}

/// `Object.defineProperty(target, key, descriptor)` written with its three
/// arguments, as the three expressions.
pub fn define_property_call<'a, 'b>(
    c: &'b CallExpression<'a>,
) -> Option<(&'b Expression<'a>, &'b Expression<'a>, &'b ObjectExpression<'a>)> {
    let Expression::StaticMemberExpression(m) = &c.callee else { return None };
    if !m.object.is_specific_id("Object") || m.property.name != "defineProperty" || c.arguments.len() != 3 {
        return None;
    }
    let target = c.arguments[0].as_expression()?;
    let key = c.arguments[1].as_expression()?;
    let Expression::ObjectExpression(descriptor) = c.arguments[2].as_expression()?.without_parentheses() else {
        return None;
    };
    Some((target, key, descriptor))
}

/// The name `Symbol.for("s")` keys a property under, where `s` is written out.
///
/// `@@sym:s`, one per registry string, so two files asking the registry for
/// one key name one slot, exactly as node hands them one symbol.
pub fn symbol_for_key(c: &CallExpression<'_>) -> Option<String> {
    let Expression::StaticMemberExpression(m) = &c.callee else { return None };
    if !m.object.is_specific_id("Symbol") || m.property.name != "for" || c.arguments.len() != 1 {
        return None;
    }
    let key = written_string(c.arguments[0].as_expression()?)?;
    Some(format!("@@sym:{key}"))
}

/// Whether an expression is `Symbol()` or `Symbol("d")`.
///
/// A symbol made once where it is written, which a `const` bound to it names
/// under `@@unique:<file>:<offset>`, the spelling a `declare const` takes.
pub fn is_symbol_new(e: &Expression<'_>) -> bool {
    let Expression::CallExpression(c) = e else { return false };
    c.callee.is_specific_id("Symbol") && c.arguments.len() <= 1
}

/// The name `[Symbol.iterator]` is declared and looked up under.
pub const ITERATOR: &str = "@@iterator";

/// The same for `[Symbol.asyncIterator]`, which is what `for await` reaches
/// for first and what a class holding a source rather than a snapshot writes.
pub const ASYNC_ITERATOR: &str = "@@asyncIterator";

/// What `using` calls at scope exit, and what a class writes to say it can be
/// one. The asynchronous half is `await using`'s and is refused by name.
pub const DISPOSE: &str = "@@dispose";
pub const ASYNC_DISPOSE: &str = "@@asyncDispose";
pub const TO_STRING_TAG: &str = "@@toStringTag";

/// What a class writes to say how it converts to a primitive.
pub const TO_PRIMITIVE: &str = "@@toPrimitive";

pub fn is_integral(v: f64) -> bool {
    v.fract() == 0.0 && v.abs() < 9.007_199_254_740_992e15 && v.is_finite()
}

/// `T | null` only when there is a `null` to add.
///
/// `opt_with` takes the nullish it is given, so handing it an empty one wraps
/// a type in an option that admits neither, which is a second spelling of the
/// same type and compares unequal to the first.
fn opt_if(ty: Ty, n: Nullish) -> Ty {
    if n.null || n.undef { ty.opt_with(n) } else { ty }
}

/// The parameters a declaration takes, as the checker reads them.
/// A class with its name and nothing else, for a declaration whose members
/// have not been read yet.
pub(super) fn blank_class(name: String) -> ClassInfo {
    ClassInfo {
        presence_words: 0,
        open: false,
        index_value: None,
        field_origins: HashMap::default(),
        constructor_surface: None,
        name,
        base: None,
        vslots: vec![],
        abstract_members: vec![],
        is_abstract: false,
        polymorphic: false,
        getters: HashMap::default(),
        setters: HashMap::default(),
        statics: vec![],
        proto: vec![],
        instance_proto: None,
        hidden: HashSet::default(),
        static_methods: HashMap::default(),
                static_getters: HashMap::default(),
                static_setters: HashMap::default(),
        fields: vec![],
        methods: HashMap::default(),
        ctor: None,
        has_ctor: false,
        ctor_repr: vec![],
        ctor_min: 0,
        ctor_rest: false,
        ctor_length: 0,
        size: 0,
        native: None,
    }
}

/// Whether a type is a literal whose members are all named, which is the one
/// shape a reserved layout can be filled from.
///
/// A literal that is a call signature is a function type and a literal that is
/// an index signature is a record, and `resolve` answers both before it ever
/// asks for fields. `type JSONObject = { [key: string]: ... }` is the second,
/// and reserving a layout for it turned a record into the error about mixing
/// the two.
fn is_named_layout(t: &TSType<'_>) -> bool {
    let TSType::TSTypeLiteral(l) = t else { return false };
    let mut has_named = false;
    for m in &l.members {
        match m {
            TSSignature::TSPropertySignature(_) | TSSignature::TSMethodSignature(_) => {
                has_named = true;
            }
            TSSignature::TSIndexSignature(_) => {}
            _ => return false,
        }
    }
    has_named
}

/// A name a derived interface and its base disagree about, kept until the
/// derived layout is whole enough to decide it.
struct Conflict {
    field: String,
    own: Ty,
    own_repr: Repr,
    base: Ty,
    base_repr: Repr,
    base_name: String,
    span: Span,
}

pub(super) fn type_params_of<'a>(
    ps: &'a TSTypeParameterDeclaration<'a>,
) -> Vec<crate::infer::TypeParam<'a>> {
    ps.params
        .iter()
        .map(|p| crate::infer::TypeParam {
            name: p.name.name.as_str().to_string(),
            constraint: p.constraint.as_ref(),
            default: p.default.as_ref(),
            is_const: p.r#const,
        })
        .collect()
}

// ------------------------------------------------------------ wasm modules

impl Infer<'_> {
    /// Every exported function of every `.wasm` module the program names.
    ///
    /// The binary's type section says what each takes and answers exactly, so
    /// there is nothing to infer and nothing to defer: the signature goes into
    /// the same table a source file's functions use, and every later pass sees
    /// a direct call to a known symbol.
    pub(super) fn declare_wasm(&mut self) {
        for i in 0..self.a.wasm.len() {
            let inst = self.a.wasm[i].clone();
            // A component's linking modules export what its own module
            // imports, and nothing in the program names them.
            if inst.hidden {
                continue;
            }
            for name in inst.module.exports.iter().map(|e| e.name.clone()).collect::<Vec<_>>() {
                if !inst.is_func(&name) {
                    continue;
                }
                match inst.func_sig(&name) {
                    Ok(s) => {
                        // Several results are a tuple, laid out with the
                        // program's own so the wrapper can build one.
                        if let Ty::Tuple(items) = &s.ret {
                            self.tuple_shape(items.as_slice());
                        }
                        let key = crate::wasm::fn_key(inst.id, &name);
                        self.a.wasm_fns.insert(key.clone());
                        self.a.fns.insert(
                            key,
                            FnSig {
                                function_kind: crate::ty::FunctionKind::NonConstructor,
                                reads_arguments: false,
                                arguments_length_only: false,
                                ll_name: s.ll_name,
                                min_args: s.params.len(),
                                rest: false,
                                is_async: false,
                                is_generator: false,
                                yields: Ty::Void, sent: Ty::Unknown,
                                params: s.params,
                                ret: s.ret,
                                param_repr: s.param_repr,
                                ret_repr: s.ret_repr,
                                receiver: None, properties: None, predicate: None,
                            },
                        );
                    }
                    // A signature with nothing to say in TypeScript is not an
                    // error until something reaches for it, which is what the
                    // lookups below report.
                    Err(_) => continue,
                }
            }
        }
    }

    fn wasm_at(&self, w: u32) -> &crate::wasm::Instance {
        &self.a.wasm[w as usize]
    }

    /// Every import a module binds to a source file's export, held to the
    /// type the module declared for it: a function's parameters and result
    /// cross as node's boundary has them, `i32`, `f32` and `f64` a `number`
    /// and `i64` a `bigint`, and a memory is a `WebAssembly.Memory`. The
    /// error goes on the `import` that reached the module, a `.wasm` having
    /// no lines of its own.
    pub(super) fn check_wasm_imports(&mut self) {
        let keep = self.file;
        for w in 0..self.a.wasm.len() {
            let (file, lo, hi) = self.a.wasm[w].from;
            let path = self.a.wasm[w].path.clone();
            let imports = self.a.wasm[w].module.imports.clone();
            let types = self.a.wasm[w].module.types.clone();
            let binds = self.a.wasm[w].binds.clone();
            self.file = file;
            let span = Span::new(lo, hi);
            for (k, imp) in imports.iter().enumerate() {
                let Some(crate::wasm::Bind::Module { file: dep, name }) = binds.get(k) else { continue };
                let export = self.a.exports.get(*dep as usize).and_then(|e| e.get(name)).cloned();
                let Some(export) = export else {
                    self.err(span, format!("{path} imports `{name}` from `{}`, which exports no such name", imp.module));
                    continue;
                };
                match imp.ty {
                    crate::wasm::ExternTy::Func(t) => {
                        let want = types.get(t as usize).cloned().unwrap_or_default();
                        let Some(sig) = export.func.as_ref().and_then(|k| self.a.fns.get(k)).cloned() else {
                            self.err(
                                span,
                                format!(
                                    "{path} imports `{name}` from `{}` as a function, and that export is not a declared one: \
                                     a module's import is bound to an `export function`, not to a value holding one",
                                    imp.module
                                ),
                            );
                            continue;
                        };
                        if sig.is_async || sig.is_generator {
                            self.err(span, format!("{path} imports `{name}` from `{}`, which is async; a module calls a plain function", imp.module));
                            continue;
                        }
                        if sig.params.len() != want.params.len() || sig.min_args != sig.params.len() || sig.rest {
                            self.err(
                                span,
                                format!(
                                    "{path} imports `{name}` from `{}` taking {} argument(s), and the function declares {}",
                                    imp.module,
                                    want.params.len(),
                                    sig.params.len()
                                ),
                            );
                            continue;
                        }
                        for (i, (wp, tp)) in want.params.iter().zip(&sig.params).enumerate() {
                            if !wasm_crosses_as(*wp, tp) {
                                self.err(
                                    span,
                                    format!(
                                        "{path} imports `{name}` from `{}` with parameter {i} a `{}`, which crosses as a `{}`; the function declares `{}`",
                                        imp.module,
                                        wp.name(),
                                        wasm_ts_name(*wp),
                                        self.a.show(tp)
                                    ),
                                );
                            }
                        }
                        if want.results.len() > 1 {
                            self.err(span, format!("{path} imports `{name}` answering {} values, and this compiler binds an import answering at most one", want.results.len()));
                        } else if let Some(r) = want.results.first()
                            && !wasm_crosses_as(*r, &sig.ret)
                        {
                            self.err(
                                span,
                                format!(
                                    "{path} imports `{name}` from `{}` answering a `{}`, which crosses as a `{}`; the function answers `{}`",
                                    imp.module,
                                    r.name(),
                                    wasm_ts_name(*r),
                                    self.a.show(&sig.ret)
                                ),
                            );
                        }
                    }
                    crate::wasm::ExternTy::Memory(_) => {
                        let ty = export.var.and_then(|s| self.a.var_ty.get(&s)).cloned();
                        if ty.as_ref().map(Ty::inner) != Some(&Ty::WasmMemory) {
                            self.err(span, format!("{path} imports `{name}` from `{}` as its memory, and that export is not a `WebAssembly.Memory`", imp.module));
                        }
                    }
                    _ => {}
                }
            }
        }
        self.file = keep;
    }

    /// `import { add } from "./add.wasm"`.
    fn bind_wasm_import(&mut self, w: u32, name: &str, local: &str, span: Span) {
        let inst = self.wasm_at(w);
        if inst.module.export(name).is_none() {
            let what = inst.path.clone();
            self.err(span, format!("`{name}` is not exported by {what}"));
            return;
        }
        if !inst.is_func(name) {
            let what = inst.path.clone();
            self.err(
                span,
                format!("`{name}` is not a function exported by {what}; reach it through `import * as m from ...` instead"),
            );
            return;
        }
        if let Err(e) = inst.func_sig(name) {
            self.err(span, e);
            return;
        }
        let key = crate::wasm::fn_key(w, name);
        let file = self.file as usize;
        self.a.fn_scope[file].insert(local.to_string(), key);
    }

    /// Which declaration file describes which addon, before any import is
    /// bound.
    ///
    /// The guard in `bind_import` reads this: a value may leave a declaration
    /// file exactly when an addon is what carries the code behind it. Two
    /// addons cannot share one declaration file, because the wrapper an export
    /// gets has to name one registration and there would be no way to say
    /// which.
    pub(super) fn declare_napi_files(&mut self) {
        for a in self.graph.addons.clone() {
            if let Some(first) = self.a.napi_dts.get(&a.dts).copied() {
                let other = self.graph.addons[first as usize].display.clone();
                let (from, span) = (a.dts, Span::default());
                let f = self.file;
                self.file = from;
                self.err(
                    span,
                    format!(
                        "{} and {} both take their surface from this declaration file, \
                         and an export of it can only be one of them",
                        other, a.display
                    ),
                );
                self.file = f;
                continue;
            }
            self.a.napi_dts.insert(a.dts, a.id);
        }
    }

    /// Every exported function of one addon's declaration file.
    ///
    /// The signature is the declaration's and was resolved with everything
    /// else; what this changes is where the body comes from. A declaration
    /// file has none, so the symbol the signature names is one nothing
    /// defines, and this points it at the wrapper `emit` writes instead: the
    /// scope, the conversions the signature decides, the call and the scope
    /// again.
    ///
    /// Called as soon as the file's own exports are collected rather than
    /// after the whole walk, because the declaration file is a dependency of
    /// whatever imports the addon: what a signature this boundary cannot carry
    /// gets is a sentence at the import, and the import is bound next.
    pub(super) fn declare_napi(&mut self, file: FileId) {
        let Some(id) = self.a.napi_dts.get(&file).copied() else { return };
        {
            let a = self.graph.addons[id as usize].clone();
            // `self.exports`, not `self.a.exports`: the analysis's copy is
            // taken at the end of the whole walk, and this runs as soon as
            // this file's own exports are collected, which is before the
            // import that names them is bound.
            let named: Vec<(String, String)> = self.exports[a.dts as usize]
                .iter()
                .filter_map(|(n, e)| e.func.clone().map(|k| (n.clone(), k)))
                .collect();
            // Every class this addon's own declarations export, which is what
            // tells one apart from a class the program wrote under the same
            // name: the first is an object across the boundary and the second
            // is a layout here.
            let own: HashMap<String, u32> = self.exports[a.dts as usize]
                .values()
                .filter_map(|e| e.class.clone().map(|k| (k, a.id)))
                .collect();
            self.a.addon_classes.extend(own.iter().map(|(k, v)| (k.clone(), *v)));
            for (name, key) in named {
                let Some(mut sig) = self.a.fns.get(&key).cloned() else { continue };
                // A class the addon's own declarations named is an object on
                // the other side of the boundary rather than a layout here, so
                // the signature says so before anything reads it.
                for p in sig.params.iter_mut() {
                    *p = addon_ty(p, &own);
                }
                sig.ret = addon_ty(&sig.ret, &own);
                self.a.fns.insert(key.clone(), sig.clone());
                // What the boundary can carry, which the signature decides
                // while compiling. A type it cannot is not an approximation
                // here: the export keeps the body it does not have, and the
                // sentence below is what the import gets.
                if let Some(why) = napi_unbuildable(&sig, &self.a.shapes, &self.a.sums) {
                    self.a.napi_refused.insert(
                        key,
                        format!("`{name}` is exported by {} and {why}", a.display),
                    );
                    continue;
                }
                // Every `number` the addon answers is a double, and the
                // representation fixpoint cannot see a wrapper: it walks
                // bodies, and a wrapper is not one. So the demotions a body
                // would have forced are decided here, from the signature.
                //
                // Missing one is a wrong answer rather than a slow one, which
                // is what `repr::demote_elem` says about the same question:
                // `total([1, 2, 3, 4.5])` answered 10.
                self.napi_demote(&sig);
                if let Some(sig) = self.a.fns.get_mut(&key) {
                    sig.ll_name = format!("@ts.napi.{}.{name}", a.id);
                    if sig.ret.is_num() {
                        sig.ret_repr = Repr::F64;
                    }
                }
                self.a.napi_fns.insert(key, (a.id, name));
            }
        }
    }

    /// Parse every `export declare function` in a `[native].bindings` `.d.ts`
    /// file, extracting its `NativeSig` from transparent `ferrits:native` type
    /// aliases (`i32`, `f32`, `i53`, `cstr`, `f64_slice`, `Throws<T>`, `Pure<T>`,
    /// `Symbol<"...">`, `Refused<"...">`, etc.).
    pub(super) fn declare_native(&mut self, file: FileId) {
        let Some(&group_idx) = self.graph.native_bindings.get(&file) else {
            return;
        };
        let symbol_prefix = self.graph.native_groups[group_idx].symbol_prefix.clone();
        let prev_file = self.file;
        self.file = file;
        let body = &self.graph.unit(file).program.body;
        for stmt in body {
            let func = match stmt {
                Statement::ExportDeclaration(exp) => match &exp.declaration {
                    Declaration::FunctionDeclaration(f) => f,
                    _ => continue,
                },
                Statement::FunctionDeclaration(f) => f,
                _ => continue,
            };
            let Some(id) = &func.id else { continue };
            let ts_name = id.name.as_str().to_string();
            let Some(key) = self.exports[file as usize]
                .get(&ts_name)
                .and_then(|ex| ex.func.clone())
            else {
                continue;
            };
            let mut params = Vec::with_capacity(func.params.items.len());
            let mut ok = true;
            for item in &func.params.items {
                let Some(ann) = &item.type_annotation else {
                    self.err(
                        item.span,
                        format!("native declaration `{ts_name}` requires explicit `ferrits:native` parameter types"),
                    );
                    ok = false;
                    break;
                };
                match parse_native_param(&ann.type_annotation) {
                    Ok(p) => params.push(p),
                    Err(msg) => {
                        self.err(item.span, format!("native declaration `{ts_name}`: {msg}"));
                        ok = false;
                        break;
                    }
                }
            }
            if !ok {
                continue;
            }
            let ret_parsed = match &func.return_type {
                Some(ann) => parse_native_ret(&ann.type_annotation),
                None => Ok((
                    crate::ty::NativeType::Void,
                    crate::ty::NativeFlags::DEFAULT,
                    None,
                    None,
                )),
            };
            let (ret, flags, sym_override, refused) = match ret_parsed {
                Ok(v) => v,
                Err(msg) => {
                    self.err(func.span, format!("native declaration `{ts_name}`: {msg}"));
                    continue;
                }
            };
            let symbol = match (sym_override, &symbol_prefix) {
                (Some(s), _) => s,
                (None, Some(prefix)) => format!("{prefix}{ts_name}"),
                (None, None) => ts_name.clone(),
            };
            let nsig = Arc::new(crate::ty::NativeSig {
                symbol,
                params,
                ret,
                flags,
                refused,
            });
            let ll_name = format!("@ts.native.{file}.{ts_name}");
            if let Some(sig) = self.a.fns.get_mut(&key) {
                sig.ll_name = ll_name.clone();
                sig.params = nsig.params.iter().map(|p| p.ty.ts()).collect();
                sig.param_repr = nsig.params.iter().map(|p| p.ty.repr()).collect();
                sig.ret = nsig.ret.ts();
                sig.ret_repr = nsig.ret.repr();
                sig.min_args = sig.params.len();
                sig.rest = false;
            }
            self.a.native_fns.insert(ll_name, Arc::clone(&nsig));
            self.a.native_decls.push((group_idx, file, func.span, nsig));
        }
        self.file = prev_file;
    }

    /// Every `number` a signature carries across this boundary, demoted.
    ///
    /// An array's payload and a layout's field are both held at whatever the
    /// fixpoint decided, and neither decision saw the addon: what it answers
    /// is a `double` and rounding it is silent. Widening a field costs
    /// nothing in layout, `Repr::Int` and `Repr::F64` being eight bytes
    /// either way, so this is a demotion and never a relayout.
    fn napi_demote(&mut self, sig: &FnSig) {
        let mut seen: Vec<u32> = Vec::new();
        let types: Vec<Ty> = sig.params.iter().chain([&sig.ret]).cloned().collect();
        for t in types {
            self.napi_demote_ty(&t, &mut seen);
        }
    }

    fn napi_demote_ty(&mut self, t: &Ty, seen: &mut Vec<u32>) {
        match t.inner() {
            // What a promise settles with crosses the same way anything else
            // does, one turn of the loop later.
            Ty::Promise(e) => {
                let e = (**e).clone();
                self.napi_demote_ty(&e, seen);
            }
            Ty::Array(e) | Ty::Dict(e) => {
                if e.is_num() {
                    self.a.num_elem = Repr::F64;
                }
                let e = (**e).clone();
                self.napi_demote_ty(&e, seen);
            }
            Ty::Shape(i) => {
                let i = *i;
                if seen.contains(&i) {
                    return;
                }
                seen.push(i);
                let fields = self.a.shapes[i as usize].fields.clone();
                for (k, f) in fields.iter().enumerate() {
                    if f.ty.is_num() {
                        self.a.shapes[i as usize].fields[k].repr = Repr::F64;
                    }
                    self.napi_demote_ty(&f.ty, seen);
                }
            }
            _ => {}
        }
    }

    /// The type of `m.prop` where `m` is a namespace import of a `.wasm` file.
    pub(super) fn wasm_member_ty(&mut self, w: u32, prop: &str, span: Span) -> Ty {
        let inst = self.wasm_at(w).clone();
        if inst.is_func(prop) {
            return match inst.func_sig(prop) {
                Ok(s) => Ty::Fn(Arc::new(crate::ty::FnTy::new(s.params, s.ret))),
                Err(e) => {
                    self.err(span, e);
                    Ty::Error
                }
            };
        }
        match inst.value_ty(prop) {
            Ok((t, _, _)) => t,
            Err(e) => {
                self.err(span, e);
                Ty::Error
            }
        }
    }
}

/// The namespace a flat declaration name belongs to, as its prefix.
fn ns_prefix(name: &str) -> Option<String> {
    let (outer, _) = name.rsplit_once('.')?;
    Some(format!("{outer}."))
}

/// A qualified type name as one dotted string, or nothing where a part of it
/// is not a name. `N.M.I` is what a namespace inside a namespace declares its
/// member under, and a dot is a character no identifier has.
/// The name at the far left of a qualified type name, which is the one a
/// namespace import binds.
fn leftmost<'a>(t: &'a TSTypeName<'a>) -> Option<&'a IdentifierReference<'a>> {
    match t {
        TSTypeName::IdentifierReference(id) => Some(id),
        TSTypeName::QualifiedName(q) => leftmost(&q.left),
        _ => None,
    }
}

fn dotted(t: &TSTypeName<'_>) -> Option<String> {
    match t {
        TSTypeName::IdentifierReference(id) => Some(id.name.as_str().to_string()),
        TSTypeName::QualifiedName(q) => {
            Some(format!("{}.{}", dotted(&q.left)?, q.right.name))
        }
        _ => None,
    }
}

/// Which of two declarations of one field name an intersection keeps, where
/// neither is assignable to the other as a value.
///
/// The one case is the empty tuple against an array: `[]` is a list with no
/// elements, so `[] & Array<T>` is `[]`, and `@oxc-project/types` writes
/// exactly that for a node that can carry no decorators. It is not an
/// assignability claim and deliberately not in `compatible`: a tuple and an
/// array are two layouts here, and calling one the other would be a wrong
/// answer everywhere a value crosses.
fn narrower(a: &Ty, b: &Ty) -> bool {
    fn empty_list(t: &Ty) -> bool {
        matches!(t.inner(), Ty::Tuple(el) if el.is_empty())
    }
    empty_list(a) && matches!(b.inner(), Ty::Array(_))
}

/// A type with every class the addon declared rewritten as an addon object.
///
/// Recursive through the shapes and the containers a signature can name, so a
/// `{ result: ParseResult }` and an `Array<Comment>` both carry one. Only a
/// class declared in *this* addon's own file: a program's own class of the same
/// name is its own layout and nothing to do with the boundary.
pub fn addon_ty(t: &Ty, own: &HashMap<String, u32>) -> Ty {
    match t {
        Ty::Opt(inner, n) => addon_ty(inner, own).opt_with(*n),
        Ty::Array(e) => Ty::Array(Arc::new(addon_ty(e, own))),
        // A promise and a record carry one the same way an array does, and the
        // first is why `oxc.parse` was refused: it answers
        // `Promise<ParseResult>`, and without this the class inside it stayed a
        // layout this side had never laid out.
        Ty::Promise(e) => Ty::Promise(Arc::new(addon_ty(e, own))),
        Ty::Dict(e) => Ty::Dict(Arc::new(addon_ty(e, own))),
        Ty::Class(k) if own.contains_key(k) => Ty::Addon(k.clone()),
        _ => t.clone(),
    }
}

/// Whether an addon export's signature says something this boundary cannot
/// carry yet, and what to tell the program if so.
///
/// Node-API converts by value at every crossing, so what a wrapper can be
/// written for is exactly what `runtime/napi.c` has a conversion pair for.
/// Everything else is a member declared and not built, in the same voice
/// `src/api/` uses for one: the alternative is a wrapper that reads a handle
/// as a shape it is not.
fn napi_unbuildable(
    sig: &crate::infer::FnSig,
    shapes: &[crate::infer::Shape],
    sums: &[crate::infer::SumInfo],
) -> Option<String> {
    /// `fn_ok` is whether a function of the program's is allowed here, which
    /// is on the way in and not on the way out: what an addon answers is its
    /// own function, and there is no closure on this side to make of one.
    fn carries(
        t: &Ty,
        shapes: &[crate::infer::Shape],
        sums: &[crate::infer::SumInfo],
        fn_ok: bool,
    ) -> bool {
        // An optional carries when what it wraps does and is pointer-shaped.
        // `undefined` is the null pointer here and `null` a singleton, so
        // there is a value to test for; an optional `number` is a spare NaN
        // instead, which is a second encoding this boundary does not have a
        // conversion pair for.
        // Every encoding an optional has: a pointer, a boxed value, and the
        // spare NaN a `number` uses. The conversion knows all three.
        if let Ty::Opt(inner, _) = t {
            return carries(inner, shapes, sums, fn_ok);
        }
        match t.inner() {
            Ty::Num | Ty::NumSet(_) | Ty::Bool | Ty::BoolLit(_) | Ty::Str | Ty::StrLit(_)
            | Ty::StrSet(_) => true,
            // A layout crosses field by field, in its own order, so it carries
            // exactly when every field does. Recursion terminates because a
            // shape's index is smaller than any shape holding it: a layout is
            // interned before anything can name it.
            Ty::Shape(i) => shapes
                .get(*i as usize)
                .is_some_and(|s| s.fields.iter().all(|f| carries(&f.ty, shapes, sums, fn_ok))),
            // An array crosses element by element, in a loop the compiler
            // emits, so it carries exactly when its element does.
            Ty::Array(e) => carries(e, shapes, sums, fn_ok),
            // A record, which is a `Map<string, T>` here and an object with
            // those keys there. `rspack` answers one for its assets.
            Ty::Dict(e) => carries(e, shapes, sums, fn_ok),
            // A `Date` and a `bigint`, each of which has a type here already:
            // the first crosses as the milliseconds it holds and the second by
            // its count.
            Ty::Date | Ty::BigInt => true,
            // An `AbortSignal`, which crosses inward only: what the addon is
            // handed is an object carrying the program's own signal, and there
            // is nothing on this side to build out of one an addon answers.
            Ty::Signal => fn_ok,
            // A union, which is a pointer with the member's tag in its low
            // three bits going in and a switch on what arrived coming back.
            // Two members answering one `typeof` would make that second switch
            // ambiguous, so a union naming both an object and a record is
            // refused rather than guessed at.
            Ty::Sum(i) => {
                let Some(info) = sums.get(*i as usize) else { return false };
                let Some(slots) = crate::ty::sum_slots(&info.members) else { return false };
                let mut tags: Vec<i32> = Vec::with_capacity(slots.len());
                for (m, slot, _) in &slots {
                    if matches!(slot, crate::ty::SumSlot::Desc) {
                        return false;
                    }
                    let Some(tag) = crate::ty::napi_value_tag(m) else { return false };
                    if tags.contains(&tag) {
                        return false;
                    }
                    tags.push(tag);
                    // `null` is a member in its own right and carries nothing;
                    // everything else has to cross on its own account.
                    if !matches!(m, Ty::Null) && !carries(m, shapes, sums, fn_ok) {
                        return false;
                    }
                }
                true
            }
            // A function of the program's, which the addon calls back. Every
            // plugin host wants one, and Node-API's own function carries a
            // `void *`, so what crosses is the closure and a callback the
            // emitter wrote for the signature. Neither its parameters nor its
            // answer may be another function: there is one level of this and
            // nothing here asked for two.
            Ty::Fn(f) => {
                fn_ok
                    && !f.rest
                    && f.params.iter().all(|p| carries(p, shapes, sums, false))
                    && (matches!(f.ret.inner(), Ty::Void | Ty::Undef)
                        || carries(&f.ret, shapes, sums, false))
            }
            // Bytes cross without a copy at all: a `Buffer`, a typed array and
            // an `ArrayBuffer` are one `TsArray` on both sides.
            Ty::TypedArray(_) | Ty::ArrayBuffer => true,
            // An object the addon made stays one. Nothing is read off it
            // here; a member is a call at the point the program writes one.
            Ty::Addon(_) => true,
            _ => false,
        }
    }
    if sig.is_async {
        return Some(
            "is declared `async`, and what an addon answers is a promise it made rather \
             than a body this compiler ran: the return type is what says so, and \
             `Promise<T>` is carried"
                .into(),
        );
    }
    if sig.is_generator {
        return Some("is a generator, which Node-API has no protocol for".into());
    }
    if sig.rest {
        return Some("takes a rest parameter, which Node-API has no arity for".into());
    }
    for (i, p) in sig.params.iter().enumerate() {
        if !carries(p, shapes, sums, true) {
            return Some(format!(
                "its parameter {} is `{p}`, and what crosses this boundary is a `number`, \
                 a `boolean`, a `string`, bytes, or an object or array of those",
                i + 1
            ));
        }
    }
    // A promise the addon settles, which is the asynchronous half. Only as the
    // answer: Node-API gives an addon no way to be handed one, so a parameter
    // saying `Promise<T>` falls through to the sentence above.
    if let Ty::Promise(held) = sig.ret.inner() {
        if !matches!(held.inner(), Ty::Void | Ty::Undef) && !carries(held, shapes, sums, false) {
            return Some(format!(
                "it answers `Promise<{held}>`, and what crosses this boundary is a \
                 `number`, a `boolean`, a `string`, bytes, or an object or array of those"
            ));
        }
        return None;
    }
    if !matches!(sig.ret.inner(), Ty::Void | Ty::Undef) && !carries(&sig.ret, shapes, sums, false) {
        return Some(format!(
            "it answers `{}`, and what crosses this boundary is a `number`, a `boolean`, \
             a `string`, bytes, or an object or array of those",
            sig.ret
        ));
    }
    None
}

/// Whether every parameter of a written function type is `any` and so is its
/// return, which is what makes it `Function` by another name.
///
/// Syntactic on purpose: `any` resolves to `unknown` and the two are the same
/// `Ty` afterwards, so the question can only be asked of what was written.
fn all_any(params: &FormalParameters<'_>, ret: &TSType<'_>) -> bool {
    fn is_any(t: &TSType<'_>) -> bool {
        matches!(t, TSType::TSAnyKeyword(_))
    }
    // An array of `any`, which is what a rest of them is written as either
    // way round: `...args: any[]` and `...args: Array<any>`.
    fn any_array(t: &TSType<'_>) -> bool {
        match t {
            TSType::TSArrayType(a) => is_any(&a.element_type),
            TSType::TSTypeReference(r) => {
                let TSTypeName::IdentifierReference(id) = &r.type_name else { return false };
                id.name == "Array"
                    && r.type_arguments.as_ref().is_some_and(|a| {
                        a.params.len() == 1 && a.params.first().is_some_and(is_any)
                    })
            }
            _ => false,
        }
    }
    if !is_any(ret) {
        return false;
    }
    let fixed = params
        .items
        .iter()
        .all(|p| p.type_annotation.as_ref().is_some_and(|a| is_any(&a.type_annotation)));
    let rest = match &params.rest {
        Some(r) => r
            .type_annotation
            .as_ref()
            .is_some_and(|a| any_array(&a.type_annotation)),
        None => true,
    };
    // A signature with nothing in it is `() => any`, which says a call takes
    // no arguments and is not the open door the rest of this is about.
    (params.items.len() + usize::from(params.rest.is_some()) > 0) && fixed && rest
}

/// What a refused member is, so that the refusal names it.
///
/// "An unsupported construct is a compile error naming it" is the contract,
/// and a message reading only that a member is outside the subset names
/// nothing a reader can act on: 19 of Effect's declaration-pass sites and 190
/// of its body sites were one sentence, and which construct each was took a
/// patched compiler to find out.
fn member_kind(m: &TSSignature<'_>) -> &'static str {
    match m {
        TSSignature::TSIndexSignature(_) => "an index signature beside these members",
        TSSignature::TSPropertySignature(_) => "this property",
        TSSignature::TSCallSignatureDeclaration(_) => "a call signature beside these members",
        TSSignature::TSConstructSignatureDeclaration(_) => {
            "a construct signature beside these members"
        }
        TSSignature::TSMethodSignature(_) => "this method",
    }
}

/// The same for a type, which is the other half of the same sentence.
fn type_kind(t: &TSType<'_>) -> &'static str {
    match t {
        TSType::TSConstructorType(_) => "a constructor type",
        TSType::TSMappedType(_) => "this mapped type",
        TSType::TSConditionalType(_) => "this conditional type",
        TSType::TSInferType(_) => "an `infer` in this position",
        TSType::TSTemplateLiteralType(_) => "this template literal type",
        TSType::TSTypeOperatorType(_) => "this type operator",
        TSType::TSTypeQuery(_) => "this `typeof`",
        TSType::TSImportType(_) => "this `import` type",
        TSType::TSIndexedAccessType(_) => "this indexed access",
        TSType::TSTypePredicate(_) => "this type predicate",
        TSType::TSThisType(_) => "`this` as a type here",
        TSType::TSIntersectionType(_) => "this intersection",
        TSType::TSNamedTupleMember(_) => "this named tuple member",
        TSType::TSLiteralType(_) => "this literal type",
        TSType::TSFunctionType(_) => "this function type",
        TSType::TSTypeLiteral(_) => "this type literal",
        _ => "this type",
    }
}

/// Whether a wasm value of this type crosses into TypeScript as the type
/// given, which is node's own boundary: the three numbers are a `number`
/// and `i64` is a `bigint`.
fn wasm_crosses_as(v: crate::wasm::ValTy, t: &Ty) -> bool {
    match v {
        crate::wasm::ValTy::I32 | crate::wasm::ValTy::F32 | crate::wasm::ValTy::F64 => t.inner().is_num(),
        crate::wasm::ValTy::I64 => t.inner() == &Ty::BigInt,
        _ => false,
    }
}

fn wasm_ts_name(v: crate::wasm::ValTy) -> &'static str {
    match v {
        crate::wasm::ValTy::I64 => "bigint",
        _ => "number",
    }
}

/// `Error`'s `stack` getter, which every error class shares: its body is the
/// builder's, and the one that reads the slot a written stack is kept in.
pub const ERROR_STACK_GETTER: &str = "@ts.Error.get$stack";

/// The 25 WebIDL legacy error code constants exposed on both `DOMException`
/// and `DOMException.prototype` (values 1..=25).
pub const DOM_EXCEPTION_CODES: &[(&str, u16)] = &[
    ("INDEX_SIZE_ERR", 1),
    ("DOMSTRING_SIZE_ERR", 2),
    ("HIERARCHY_REQUEST_ERR", 3),
    ("WRONG_DOCUMENT_ERR", 4),
    ("INVALID_CHARACTER_ERR", 5),
    ("NO_DATA_ALLOWED_ERR", 6),
    ("NO_MODIFICATION_ALLOWED_ERR", 7),
    ("NOT_FOUND_ERR", 8),
    ("NOT_SUPPORTED_ERR", 9),
    ("INUSE_ATTRIBUTE_ERR", 10),
    ("INVALID_STATE_ERR", 11),
    ("SYNTAX_ERR", 12),
    ("INVALID_MODIFICATION_ERR", 13),
    ("NAMESPACE_ERR", 14),
    ("INVALID_ACCESS_ERR", 15),
    ("VALIDATION_ERR", 16),
    ("TYPE_MISMATCH_ERR", 17),
    ("SECURITY_ERR", 18),
    ("NETWORK_ERR", 19),
    ("ABORT_ERR", 20),
    ("URL_MISMATCH_ERR", 21),
    ("QUOTA_EXCEEDED_ERR", 22),
    ("TIMEOUT_ERR", 23),
    ("INVALID_NODE_TYPE_ERR", 24),
    ("DATA_CLONE_ERR", 25),
];

/// The class a system error is.
///
/// Node builds one as an `Error` with the failed call's `errno`, `code` and
/// `syscall` on it and whichever of the rest the call had: a path and a
/// destination, an address and a port, a host name, or a process's arguments.
/// In that order, which is the order node sets them in.
pub const ERRNO_ERROR: &str = "ErrnoException";
pub const ERRNO_FIELDS: [(&str, ErrnoField); 9] = [
    ("errno", ErrnoField::Number),
    ("code", ErrnoField::Text),
    ("syscall", ErrnoField::Text),
    ("path", ErrnoField::Text),
    ("dest", ErrnoField::Text),
    ("address", ErrnoField::Text),
    ("port", ErrnoField::Number),
    ("hostname", ErrnoField::Text),
    ("spawnargs", ErrnoField::Texts),
];

#[derive(Clone, Copy)]
pub enum ErrnoField {
    Number,
    Text,
    Texts,
}

impl ErrnoField {
    fn ty(self) -> Ty {
        match self {
            ErrnoField::Number => Ty::Num.opt(),
            ErrnoField::Text => Ty::Str.opt(),
            ErrnoField::Texts => Ty::Array(Arc::new(Ty::Str)).opt(),
        }
    }
}

/// Whether a file reaches something whose failures node reports as system
/// errors: the modules over the file system, sockets, name lookup and child
/// processes, and `process.chdir` and `fetch` beside them. `zlib` is among
/// them because node reports the library's failures the same way, its status
/// as `errno` and its name for it as `code`. `util` is for the `code` alone:
/// `styleText` refuses a format under `ERR_INVALID_ARG_VALUE`, and an error
/// has to have the property for a program to read it there.
/// `monitorEventLoopDelay` is for the `code` too, its histogram refusing a
/// period or a percentile under `ERR_OUT_OF_RANGE`. It is asked for by name
/// because nothing else in `node:perf_hooks` raises one, and most programs
/// importing that module want a clock.
///
/// A module handed over by `process.getBuiltinModule` is reached as much as
/// one imported, and is in no list of the file's dependencies: the call is
/// read where it is written, and one whose specifier is not written out may
/// be any of them.
fn raises_system_errors(u: &crate::loader::Unit<'_>) -> bool {
    const MODULES: [&str; 14] = [
        "fs", "fs/promises", "net", "child_process", "dns", "dns/promises", "dgram", "http", "https",
        "http2", "tls", "readline", "zlib", "util",
    ];
    let raises = |m: &str| MODULES.contains(&m);
    u.deps.iter().any(|(_, d)| matches!(d, crate::loader::Dep::Builtin(m) if raises(m)))
        || u.source.contains("chdir")
        || u.source.contains("fetch")
        || u.source.contains("kill")
        || u.source.contains("monitorEventLoopDelay")
        || (u.source.contains("getBuiltinModule")
            && u.semantic.nodes().iter().any(|node| {
                let oxc_ast::AstKind::CallExpression(c) = node.kind() else { return false };
                let Expression::StaticMemberExpression(m) = c.callee.without_parentheses() else { return false };
                if m.property.name != "getBuiltinModule" {
                    return false;
                }
                match c.arguments.first().and_then(|a| a.as_expression()) {
                    Some(Expression::StringLiteral(spec)) => {
                        crate::api::normalise_specifier(spec.value.as_str()).is_some_and(raises)
                    }
                    _ => true,
                }
            }))
}

/// The type arguments a builtin name is given: as written, or already
/// checked and lowered.
pub(super) enum TypeArgs<'s, 'a> {
    Written(&'s [&'a TSType<'a>]),
    Lowered(&'s [Ty]),
}

impl<'a> TypeArgs<'_, 'a> {
    pub(super) fn count(&self) -> usize {
        match self {
            TypeArgs::Written(w) => w.len(),
            TypeArgs::Lowered(l) => l.len(),
        }
    }

    fn get(&self, me: &mut Infer<'a>, i: usize) -> Option<Ty> {
        match self {
            TypeArgs::Written(w) => w.get(i).map(|t| me.resolve(t)),
            TypeArgs::Lowered(l) => l.get(i).cloned(),
        }
    }

    /// The `i`th argument as the source wrote it, where it was written.
    pub(super) fn syntax(&self, i: usize) -> Option<&'a TSType<'a>> {
        match self {
            TypeArgs::Written(w) => w.get(i).copied(),
            TypeArgs::Lowered(_) => None,
        }
    }

    /// Whether the `i`th argument says it does not matter: `any`, written
    /// or answered.
    fn is_any(&self, i: usize) -> bool {
        match self {
            TypeArgs::Written(w) => matches!(w.get(i), Some(TSType::TSAnyKeyword(_))),
            TypeArgs::Lowered(l) => matches!(l.get(i), Some(Ty::Any)),
        }
    }
}

impl<'a> Infer<'a> {
    fn type_arg(&mut self, span: Span, n: &str, args: &TypeArgs<'_, 'a>, i: usize) -> Ty {
        match args.get(self, i) {
            Some(t) => t,
            None => {
                self.err(span, format!("`{n}` needs a type argument"));
                Ty::Error
            }
        }
    }

    /// A type argument where one is written, else the default the name gives
    /// its parameter. Every stream in `lib.dom` has one, so a bare
    /// `ReadableStream` is a type `tsc` accepts.
    ///
    /// The default is a chunk type rather than `unknown`, which is where this
    /// went wrong once. `unknown` resolves here to a stream no value can be:
    /// the two chunk types a stream carries are `Uint8Array` and `string`, so
    /// the annotation named a type nothing satisfies and the refusal moved a
    /// line later and stopped naming the construct. `Response.body` is a
    /// `ReadableStream<Uint8Array>` and so is what `new Response` takes, so
    /// bytes it is; a stream of strings is written out.
    fn type_arg_or(&mut self, args: &TypeArgs<'_, 'a>, i: usize, or: Ty) -> Ty {
        args.get(self, i).unwrap_or(or)
    }

    /// The types this compiler gives the names the platform declares,
    /// `Promise<T>`, `Map<K, V>`, `Date`, a typed array, by name and type
    /// arguments, or nothing for a name it does not hold this way.
    pub(super) fn builtin_named(&mut self, span: Span, n: &str, args: &mut TypeArgs<'_, 'a>) -> Option<Ty> {
        let n = n.to_string();
        if let Some(p) = crate::ty::Prim::from_name(&n) {
            if !p.built() {
                self.err(
                    span,
                    format!(
                        "`{}` is not built yet; `Uint8Array` is the width this compiler has",
                        p.name()
                    ),
                );
            }
            return Some(Ty::TypedArray(p));
        }
        match n.as_str() {
            "Array" | "ReadonlyArray" => {
                let e = self.in_type_container(|this| this.type_arg(span, &n, args, 0));
                return Some(Ty::Array(Arc::new(e)));
            }
            "ArrayLike" => {
                let e = self.in_type_container(|this| this.type_arg(span, &n, args, 0));
                if e == Ty::Num {
                    let mut parts = UnionParts::default();
                    for m in [
                        Ty::Array(Arc::new(Ty::Num)),
                        Ty::TypedArray(crate::ty::Prim::F32),
                        Ty::TypedArray(crate::ty::Prim::F64),
                        Ty::TypedArray(crate::ty::Prim::I32),
                        Ty::TypedArray(crate::ty::Prim::U32),
                        Ty::TypedArray(crate::ty::Prim::U16),
                        Ty::TypedArray(crate::ty::Prim::U8),
                    ] {
                        self.collect_member(m, &mut parts);
                    }
                    return Some(self.assemble_union(span, parts));
                }
                return Some(Ty::Array(Arc::new(e)));
            }
            // What a template tag is handed: cooked strings plus `.raw`.
            "TemplateStringsArray" => return Some(Ty::TemplateStrings),
            "ErrorOptions" => return Some(Ty::Shape(self.error_options_shape())),
            // What `new Event(type, init)` takes, as a type a program's
            // own event init can extend.
            "EventInit" => return Some(Ty::Shape(self.event_init_shape())),
            // A promise settles with what a promise it is handed settles
            // with, so `Promise<Promise<T> | U>` holds `T | U`: no value
            // of the nested type exists at run time, and holding one would
            // read a settled promise as the promise it adopted.
            "Promise" => {
                let settles = self.type_arg(span, &n, args, 0);
                let settles = match settles.inner() {
                    Ty::Promise(adopted) => {
                        let adopted = (**adopted).clone();
                        match settles.nullish() {
                            Some(n) => {
                                let mut parts = UnionParts::default();
                                self.collect_member(adopted, &mut parts);
                                parts.n = parts.n.union(n);
                                self.assemble_union(span, parts)
                            }
                            None => adopted,
                        }
                    }
                    _ => self.awaited_union(&settles, span).unwrap_or(settles),
                };
                return Some(Ty::Promise(Arc::new(settles)));
            }
            // Nothing here is a thenable that is not a promise: a promise
            // is the one value `await` takes and the one thing a `then`
            // is on, so the set `PromiseLike` names has one member. It
            // refuses a program `tsc` accepts only where that program had
            // a thenable of its own, which nothing here can make.
            "PromiseLike" => return Some(Ty::Promise(Arc::new(self.type_arg(span, &n, args, 0)))),
            "IteratorYieldResult" | "IteratorReturnResult" => {
                let value = self.type_arg(span, &n, args, 0);
                return Some(self.iterator_result_variant(value, n == "IteratorReturnResult"));
            }
            "IteratorResult" => {
                let value = self.type_arg(span, &n, args, 0);
                let returned = self.type_arg_or(args, 1, Ty::Unknown);
                return Some(self.native_step_type(&value, returned));
            }
            // What a stream reader's `read()` settles with, which is the
            // same two variants with nothing in the one that ends.
            "ReadableStreamReadResult" => {
                let value = self.type_arg(span, &n, args, 0);
                return Some(self.native_step_type(&value, Ty::Undef));
            }
            "ReadableStreamReadValueResult" => {
                let value = self.type_arg(span, &n, args, 0);
                return Some(self.iterator_result_variant(value, false));
            }
            "ReadableStreamReadDoneResult" => return Some(self.iterator_result_variant(Ty::Undef, true)),
            // `Generator<T, TReturn, TNext>`, and the three interfaces a
            // generator is: `TReturn` defaults to `any` (held as `unknown` on
            // the read side), while `TNext` is contravariant and defaults to
            // `any` in `lib.es2015.iterable.d.ts` so `Generator<T, R, never>`
            // satisfies `Iterator<T, R>` / `Generator<T, R>`.
            "Generator" => {
                let yields = self.type_arg_or(args, 0, Ty::Unknown);
                let loose = |t: Ty| if t == Ty::Any { Ty::Unknown } else { t };
                let returned = loose(self.type_arg_or(args, 1, Ty::Unknown));
                let sent = self.type_arg_or(args, 2, Ty::Any);
                return Some(Ty::Gen(Arc::new(yields), Arc::new(returned), Arc::new(sent)));
            }
            "IterableIterator" | "Iterable" | "Iterator" => {
                let yields = self.type_arg(span, &n, args, 0);
                let loose = |t: Ty| if t == Ty::Any { Ty::Unknown } else { t };
                let returned = loose(self.type_arg_or(args, 1, Ty::Unknown));
                let sent = self.type_arg_or(args, 2, Ty::Any);
                return Some(Ty::Gen(Arc::new(yields), Arc::new(returned), Arc::new(sent)));
            }
            "AsyncGenerator" => {
                return Some(Ty::AsyncGen(Arc::new(self.type_arg_or(args, 0, Ty::Unknown))));
            }
            "AsyncIterableIterator" | "AsyncIterable" | "AsyncIterator" => {
                return Some(Ty::AsyncGen(Arc::new(self.type_arg(span, &n, args, 0))));
            }
            "AbortController" => return Some(Ty::Controller),
            "AbortSignal" => return Some(Ty::Signal),
            // Both come out of `stat` rather than a constructor, so
            // naming one in an annotation is all a program can do with
            // the name. Which of the two a call answers is whether it
            // wrote `bigint: true`.
            "Stats" => return Some(Ty::Stats),
            "BigIntStats" => return Some(Ty::BigIntStats),
            // The same: `readdir` under `withFileTypes` is where one
            // comes from, so naming it in an annotation is all a
            // program can do with the name.
            "Dirent" => return Some(Ty::Dirent),
            // What `fs.watch` answers, for the same reason.
            "FSWatcher" => return Some(Ty::FsWatcher),
            // The three of node's classes that share one surface here:
            // `entryType` is what tells a mark from a measure, and it is
            // the only thing a program can ask.
            "PerformanceEntry" | "PerformanceMark" | "PerformanceMeasure" => {
                return Some(Ty::PerfEntry)
            }
            // What `monitorEventLoopDelay` answers, so naming it in an
            // annotation is all a program can do with the name.
            "IntervalHistogram" => return Some(Ty::IntervalHistogram),
            "Date" => return Some(Ty::Date),
            "WriteStream" | "ReadStream" => return Some(Ty::Stdio),
            "Console" => return Some(Ty::Console),
            "FileHandle" => return Some(Ty::FileHandle),
            // Both come out of `net/promises`, so naming one in an
            // annotation is all a program can do with the name.
            "Socket" => return Some(Ty::Socket),
            "Listener" => return Some(Ty::Listener),
            "Server" => return Some(Ty::Server),
            "Request" => return Some(Ty::Request),
            "Response" => return Some(Ty::Response),
            "ReadableStream" => return Some(Ty::ReadableStream(Arc::new(self.type_arg_or(args, 0, Ty::TypedArray(crate::ty::Prim::U8))))),
            "ReadableStreamDefaultReader" => {
                return Some(Ty::StreamReader(Arc::new(self.type_arg_or(args, 0, Ty::TypedArray(crate::ty::Prim::U8)))))
            }
            "ReadableStreamDefaultController" => {
                return Some(Ty::StreamController(Arc::new(self.type_arg_or(args, 0, Ty::TypedArray(crate::ty::Prim::U8)))))
            }
            "WritableStream" => return Some(Ty::WritableStream(Arc::new(self.type_arg_or(args, 0, Ty::TypedArray(crate::ty::Prim::U8))))),
            "WritableStreamDefaultWriter" => {
                return Some(Ty::StreamWriter(Arc::new(self.type_arg_or(args, 0, Ty::TypedArray(crate::ty::Prim::U8)))))
            }
            "WritableStreamDefaultController" => return Some(Ty::WritableController),
            "TransformStream" => {
                let i = self.type_arg_or(args, 0, Ty::TypedArray(crate::ty::Prim::U8));
                let o = self.type_arg_or(args, 1, Ty::TypedArray(crate::ty::Prim::U8));
                return Some(Ty::TransformStream(Arc::new(i), Arc::new(o)));
            }
            "TransformStreamDefaultController" => {
                return Some(Ty::TransformController(Arc::new(self.type_arg_or(args, 0, Ty::TypedArray(crate::ty::Prim::U8)))))
            }
            "TextDecoderStream" => return Some(Ty::TextDecoderStream),
            "TextEncoderStream" => return Some(Ty::TextEncoderStream),
            // The one built at run time, because it is the only one
            // of the two that is a value. A pattern written down is
            // `Ty::Regex`, which is a note that the literal is in
            // sight rather than something a slot can hold: read one
            // out of an array and it is already "this pattern is not
            // one written down". So an annotation naming `RegExp` can
            // only mean the object, which is what `new RegExp` builds
            // and what Hono's routers pass around.
            "RegExp" => return Some(Ty::RegExp),
            // What `match` and `exec` answer, under both the names tsc
            // gives it. One type here: the two differ in tsc by whether
            // `index` is optional, and it never is in either answer this
            // builds.
            "RegExpMatchArray" | "RegExpExecArray" => return Some(Ty::MatchResult),
            "URL" => return Some(Ty::Url),
            // `tsc` spells it as an interface with a `rawJSON` property,
            // which is the specification's brand written down. Here the
            // type is the brand, so what a program can do with the name is
            // hold one in an annotation.
            "RawJSON" => return Some(Ty::RawJson),
            "URLSearchParams" => return Some(Ty::SearchParams),
            "FormData" => return Some(self.formdata_ty()),
            "FormDataEntryValue" => return Some(Ty::Sum(self.intern_sum(vec![Ty::Str, Ty::File]))),
            "Headers" => return Some(Ty::Headers),
            // A value the page holds, which is what every `ferrits:dom`
            // call takes and answers: `lib/@ferrits/dom/` writes it in
            // every class it generates, and a program that reaches past
            // those classes names it too.
            "JsValue" => return Some(Ty::JsValue),
            "GPUValue" => return Some(Ty::GpuValue),
            // The same, for what `runtime/canvas.c` holds: a program
            // reaching past `lib/@ferrits/canvas/` names the handle the
            // way that package names it.
            "SkiaValue" => return Some(Ty::SkiaValue),
            // Web Audio's handle, which `lib/@ferrits/audio/` holds in
            // every node, parameter and buffer.
            "AudioValue" => return Some(Ty::AudioValue),
            // The media surfaces', which `lib/@ferrits/webcodecs/` holds
            // in every decoder and encoder.
            "MediaValue" => return Some(Ty::MediaValue),
            "Blob" => return Some(Ty::Blob),
            // A blob with a name and a modification time, which is what
            // `formData` hands back and what a program writing one out
            // names in a parameter.
            "File" => return Some(Ty::File),
            // The types this compiler grew for the network surface.
            // A name that cannot be written in an annotation is a
            // value a program cannot pass to a function of its own,
            // which is what these lines are for.
            "WebSocket" => return Some(Ty::WebSocket),
            // The Web platform's event objects, which a listener
            // written as a named function has to be able to declare
            // its parameter as.
            "Event" => return Some(Ty::Event),
            // A port's carries what crossed, which is the one type
            // argument; a socket's is written bare.
            "MessageEvent" if args.count() > 0 => {
                return Some(Ty::PortEvent(Arc::new(self.type_arg(span, &n, args, 0))))
            }
            "MessageEvent" => return Some(Ty::MessageEvent),
            "CloseEvent" => return Some(Ty::CloseEvent),
            "ErrorEvent" => return Some(Ty::ErrorEvent),
            "CustomEvent" => return Some(Ty::CustomEvent),
            "EventTarget" => return Some(Ty::EventTarget),
            "WebSocketServer" => return Some(Ty::WsServer),
            "StringDecoder" => return Some(Ty::StringDecoder),
            "AsyncResource" => return Some(Ty::AsyncResource),
            "AsyncLocalStorage" => {
                return Some(Ty::AsyncLocalStorage(Arc::new(self.type_arg(span, &n, args, 0))))
            }
            "TextDecoder" => return Some(Ty::TextDecoder),
            "TextEncoder" => return Some(Ty::TextEncoder),
            // The bytes with nothing said about how to read them, and
            // the view that says so one access at a time. Both were
            // buildable and neither was spellable, which meant a
            // function taking what `subtle.digest` answers could not
            // declare its parameter.
            "ArrayBuffer" => return Some(Ty::ArrayBuffer),
            "NativeHandle" => return Some(Ty::NativeHandle),
            // The same bytes, shared. Spellable because a program that
            // hands one to a worker names it in a parameter or a field,
            // which is the shape every parallel program has.
            "SharedArrayBuffer" => return Some(Ty::SharedArrayBuffer),
            "ArrayBufferLike" => {
                return Some(Ty::Sum(self.intern_sum(vec![Ty::ArrayBuffer, Ty::SharedArrayBuffer])));
            }
            "ArrayBufferView" => {
                let buffer = args.get(self, 0);
                if let Some(buffer) = &buffer {
                    let constraint = Ty::Sum(self.intern_sum(vec![Ty::ArrayBuffer, Ty::SharedArrayBuffer]));
                    if !self.compatible(buffer, &constraint) {
                        self.err(span, "`ArrayBufferView` needs an `ArrayBufferLike` type argument");
                    }
                }
                return Some(self.array_buffer_view_ty(buffer));
            }
            "DataView" => return Some(Ty::DataView),
            // A worker and the port back to whoever started it. A program
            // holding several workers keeps them in an array, and that
            // array has to be spellable.
            // A bare `Worker` annotation says nothing about what crosses,
            // so it is the pair a program that never annotates a listener
            // gets: a number each way, which is what a `postMessage`
            // takes until something says otherwise.
            "Worker" => return Some(Ty::worker(Ty::UNPAIRED, Ty::UNPAIRED)),
            "MessagePort" => return Some(Ty::message_port(Ty::UNPAIRED, Ty::UNPAIRED)),
            "CryptoKey" => return Some(Ty::CryptoKey),
            "KeyObject" => return Some(Ty::KeyObject),
            // The pool and one of its connections, both spellable
            // because both are what a program passes around: a server
            // hands its pool to the function that answers a request,
            // and a transaction body written as a named function has to
            // declare the connection it is given.
            "SQL" => return Some(Ty::Sql),
            "SQLConnection" => return Some(Ty::SqlConn),
            // The pair each key API answers, spellable so a program
            // can annotate one. `generateKey` is three overloads in
            // node's own typings and the one answering a pair takes an
            // RSA or EC parameter object, so `Ed25519` resolves there
            // to `CryptoKey | CryptoKeyPair` and a program has to say
            // which it meant. Without the name it could not.
            of @ ("CryptoKeyPair" | "KeyObjectPair" | "AddressInfo" | "RemoteInfo" | "LookupAddress") => {
                let of = of.to_string();
                return Some(match self.record_ty(&of) {
                    Some(t) => t,
                    None => {
                        self.err(span, format!("`{of}` is not a record here"));
                        Ty::Error
                    }
                });
            }
            "SecureContext" => return Some(Ty::SecureContext),
            "Hash" => return Some(Ty::Hash),
            "Hmac" => return Some(Ty::Hmac),
            "Cipher" => return Some(Ty::Cipher),
            "Decipher" => return Some(Ty::Decipher),
            "TaskGroup" => return Some(Ty::Group(Arc::new(self.type_arg(span, &n, args, 0)))),
            // A weak table is a strong one here; `src/api/weak.rs`
            // carries why nothing a program can write tells them
            // apart, and what it costs.
            "Set" | "ReadonlySet" | "WeakSet" => {
                return Some(Ty::Set(Arc::new(self.type_arg(span, &n, args, 0))))
            }
            "WeakMap" => {
                let k = self.type_arg(span, &n, args, 0);
                let v = self.type_arg(span, &n, args, 1);
                return Some(Ty::Map(Arc::new(k), Arc::new(v)));
            }
            "Map" | "ReadonlyMap" => {
                let k = self.type_arg(span, &n, args, 0);
                let v = self.type_arg(span, &n, args, 1);
                return Some(Ty::Map(Arc::new(k), Arc::new(v)));
            }
            "Record" => {
                let k = self.type_arg(span, &n, args, 0);
                let v = self.in_type_container(|this| this.type_arg(span, &n, args, 1));
                let keys = self.property_key_ty(span);
                if !self.compatible(&k, &keys) {
                    self.err(span, format!("`Record` keys must be strings, numbers or symbols; `{k}` is not"));
                }
                // Over a set of literal keys it is the object type with
                // one required property each, which is `tsc`'s mapped
                // type: `R.a` is a `V` and never `undefined`. Any other
                // key type is the open map.
                let literal: Option<Vec<String>> = match k.inner() {
                    Ty::StrLit(_) | Ty::StrSet(_) => k.string_literals().map(<[String]>::to_vec),
                    Ty::UniqueSym(s) => Some(vec![s.clone()]),
                    Ty::NumSet(ns) => Some(ns.iter().map(|n| n.to_string()).collect()),
                    _ => None,
                };
                // Keys an open-constrained type parameter names (e.g. `K extends string`)
                // are built by the generic body a key at a time, `out[key(x)] ??= []` into
                // a `{}`, so the value stays the open map even when instantiated at a
                // literal union. A parameter constrained to a finite literal set
                // (e.g. `S extends contA | contE`) still produces a closed shape.
                if let Some(names) = literal.filter(|names| !names.is_empty()) {
                    let parametric = match args.syntax(0) {
                        Some(TSType::TSTypeReference(r))
                            if matches!(&r.type_name, TSTypeName::IdentifierReference(id)
                                if self.type_params.iter().any(|scope| scope.contains_key(id.name.as_str()))) =>
                        {
                            let TSTypeName::IdentifierReference(id) = &r.type_name else {
                                unreachable!()
                            };
                            self.is_open_key_param(r, id.name.as_str())
                        }
                        _ => false,
                    };
                    if !parametric {
                        let fields = names
                            .into_iter()
                            .map(|name| Field { optional: false, name, ty: v.clone(), repr: Repr::Int })
                            .collect();
                        return Some(Ty::Shape(self.intern_spelled(fields)));
                    }
                }
                return Some(Ty::Dict(Arc::new(v)));
            }
            // The mapped types the standard library ships. Each is a
            // rule over a layout the checker already has, so none of
            // them costs anything: `Partial<T>` has T's fields at T's
            // offsets and differs only in what may be missing.
            "Partial" | "Required" | "Readonly" | "NonNullable" => {
                let t = self.type_arg(span, &n, args, 0);
                return Some(self.map_fields(span, &n, t));
            }
            "Exclude" | "Extract" => {
                let a = self.type_arg(span, &n, args, 0);
                let b = self.type_arg(span, &n, args, 1);
                return Some(self.set_difference(span, &n, a, b));
            }
            "Pick" | "Omit" => {
                let t = self.type_arg(span, &n, args, 0);
                let k = self.type_arg(span, &n, args, 1);
                return Some(self.pick_fields(span, &n, t, k));
            }
            // What a function takes and what it answers, which a
            // program writes as `Parameters<typeof f>[0]` when it
            // wants the type of an argument without naming it twice.
            "Parameters" | "ReturnType" => {
                let t = self.type_arg(span, &n, args, 0);
                // A union of functions answers each member's, joined: both are
                // conditional types, which distribute over a union.
                if n == "ReturnType"
                    && let Some(members) = self.a.tagged_members(t.inner())
                    && members.len() > 1
                    && members.iter().all(|m| matches!(m, Ty::Fn(f) if !f.construct || f.callable_constructor))
                {
                    let mut parts = UnionParts::default();
                    for m in members {
                        let Ty::Fn(f) = m else { unreachable!("every member is a function") };
                        self.collect_member(f.ret.clone(), &mut parts);
                    }
                    return Some(self.assemble_union(span, parts));
                }
                let Ty::Fn(f) = t.inner() else {
                    self.err(span, format!("`{n}` needs a function, got `{}`", self.a.show(&t)));
                    return Some(Ty::Error);
                };
                if f.construct && !f.callable_constructor {
                    self.err(span, format!("`{n}` needs a call signature, not a construct signature"));
                    return Some(Ty::Error);
                }
                return Some(if n == "Parameters" {
                    // A signature that is nothing but a rest has no
                    // positions to name, so its parameters are the array
                    // the rest packs and not a tuple holding it.
                    // `Parameters<(...args: any[]) => any>` is `any[]` to
                    // `tsc`, and `dual` indexes that by `"length"`.
                    match (f.rest, f.params.len()) {
                        (true, 1) => f.params[0].clone(),
                        _ => Ty::Tuple(f.parameter_tuple(0)),
                    }
                } else {
                    f.ret.clone()
                });
            }
            // What `await` answers, which is recursive in TypeScript:
            // a promise of a promise settles to the value at the
            // bottom of the chain, because awaiting one yields the
            // other rather than a promise.
            "Awaited" => {
                let mut t = self.type_arg(span, &n, args, 0);
                while let Ty::Promise(inner) = t.inner() {
                    let next = (**inner).clone();
                    t = next;
                }
                return Some(t);
            }
            // Both utilities read the constructor type itself, whether
            // it came from `typeof C`, an alias, or a generic argument.
            "InstanceType" | "ConstructorParameters" => {
                let t = self.type_arg(span, &n, args, 0);
                if n == "InstanceType"
                    && let Ty::Module(Dep::Builtin(name)) = t.inner()
                    && let Some(inst) = crate::ty::builtin_ctor_instance(name)
                {
                    return Some(inst);
                }
                let Ty::Fn(sig) = t.inner() else {
                    self.err(span, format!("`{n}` needs a construct signature"));
                    return Some(Ty::Error);
                };
                if !sig.construct {
                    self.err(span, format!("`{n}` needs a construct signature"));
                    return Some(Ty::Error);
                }
                return Some(if n == "InstanceType" {
                    sig.ret.clone()
                } else if sig.rest && sig.params.len() == 1 {
                    sig.params[0].clone()
                } else {
                    Ty::Tuple(sig.parameter_tuple(0))
                });
            }
            // The four string intrinsics. `tsc` computes these in the
            // checker rather than reading them off a declaration, and
            // so does this: a literal type is a known string, so its
            // case is known too.
            "Uppercase" | "Lowercase" | "Capitalize" | "Uncapitalize" => {
                let t = self.type_arg(span, &n, args, 0);
                return Some(self.map_str_case(span, &n, t));
            }
            // `NoInfer<T>` is `T` everywhere a type is read. What it
            // changes is where a type argument may be *inferred*
            // from, and `unify_ty` is what honours that by declining
            // to read one out of this position.
            "NoInfer" => return Some(self.type_arg(span, &n, args, 0)),
            _ => {}
        }
        // Three the platform declares and this cannot represent, which
        // "unknown type" said nothing useful about: the name is known,
        // and what it is, is the reason. A refusal naming the
        // construct is the contract, and naming what to write instead
        // is the half that makes it actionable.
        // `Function` is callable with any arguments and answers `any`,
        // and this is the narrowest signature that admits every call
        // through one: everything in and `unknown` out, which a program
        // has to test before it uses. It only ever refuses a call `tsc`
        // takes, never the other way round, and it is what the two
        // `Function`s in `pipe`'s own implementation need.
        if n == "Function" {
            return Some(Ty::Fn(Arc::new(crate::ty::FnTy::any_fn())));
        }
        // `arguments`'s own type, which is a `TsArray` of `unknown` here
        // and not an `unknown[]`: `tsc` takes neither for the other, so
        // answering the array would take both programs it refuses.
        if n == "IArguments" {
            return Some(Ty::Arguments);
        }
        if n == "PropertyKey" {
            return Some(self.property_key_ty(span));
        }
        None
    }

    /// Whether the type parameter named by `r` (`name`) has an open constraint
    /// (`string`, `number`, `PropertyKey`, `any`, `unknown`, etc.) rather than
    /// a finite literal/unique-symbol constraint.
    fn is_open_key_param(&mut self, r: &'a TSTypeReference<'a>, name: &str) -> bool {
        let Some(local) = self.graph.unit(self.file).local_node_id(r.node_id()) else {
            return true;
        };
        let nodes = self.graph.unit(self.file).semantic.nodes();
        let constraint: Option<Option<&'a TSType<'a>>> = nodes.ancestor_ids(local).find_map(|id| {
            let tps: Option<&'a TSTypeParameterDeclaration<'a>> = match nodes.kind(id) {
                oxc_ast::AstKind::Function(f) => f.type_parameters.as_deref(),
                oxc_ast::AstKind::ArrowFunctionExpression(f) => f.type_parameters.as_deref(),
                oxc_ast::AstKind::Class(c) => c.type_parameters.as_deref(),
                oxc_ast::AstKind::TSInterfaceDeclaration(d) => d.type_parameters.as_deref(),
                oxc_ast::AstKind::TSTypeAliasDeclaration(d) => d.type_parameters.as_deref(),
                oxc_ast::AstKind::TSMethodSignature(m) => m.type_parameters.as_deref(),
                oxc_ast::AstKind::TSCallSignatureDeclaration(c) => c.type_parameters.as_deref(),
                oxc_ast::AstKind::TSConstructSignatureDeclaration(c) => c.type_parameters.as_deref(),
                oxc_ast::AstKind::TSFunctionType(f) => f.type_parameters.as_deref(),
                oxc_ast::AstKind::TSConstructorType(f) => f.type_parameters.as_deref(),
                oxc_ast::AstKind::TSMappedType(m) if m.key.name.as_str() == name => {
                    return Some(Some(&m.constraint));
                }
                _ => None,
            };
            tps?.params
                .iter()
                .find(|p| p.name.name.as_str() == name)
                .map(|p| p.constraint.as_ref())
        });
        let Some(Some(c)) = constraint else {
            return true;
        };
        if matches!(
            c,
            TSType::TSAnyKeyword(_)
                | TSType::TSUnknownKeyword(_)
                | TSType::TSStringKeyword(_)
                | TSType::TSNumberKeyword(_)
                | TSType::TSSymbolKeyword(_)
        ) {
            return true;
        }
        let quiet = std::mem::replace(&mut self.quiet, true);
        let ct = self.resolve(c);
        self.quiet = quiet;
        !matches!(
            ct.inner(),
            Ty::StrLit(_) | Ty::StrSet(_) | Ty::NumSet(_) | Ty::UniqueSym(_)
        )
    }
}

/// Whether a class declares any static member, a static block included.
pub(super) fn declares_statics(class: &Class<'_>) -> bool {
    class.body.body.iter().any(|el| match el {
        ClassElement::StaticBlock(_) => true,
        ClassElement::PropertyDefinition(p) => p.r#static,
        ClassElement::MethodDefinition(m) => m.r#static,
        ClassElement::AccessorProperty(a) => a.r#static,
        _ => false,
    })
}

/// Whether a method is declared to answer the `this` type, which an async
/// method or a generator answers inside something else.
pub(super) fn returns_this(f: &Function<'_>) -> bool {
    !f.r#async
        && !f.generator
        && matches!(f.return_type.as_deref().map(|a| &a.type_annotation), Some(TSType::TSThisType(_)))
}

/// A member written as a method takes the object it is called on as `this`,
/// the way `tsc` reads it. The view it reads that through is the type itself,
/// which has no index while its members are being read, so `unknown` stands
/// for it and a call decides from the object it has: `with_receiver` in the
/// builder.
pub(super) fn method_receiver(mut sig: crate::ty::FnTy) -> crate::ty::FnTy {
    if !sig.construct && sig.this_param.is_none() {
        sig.this_param = Some(Arc::new(Ty::Unknown));
    }
    sig
}

fn expr_reads_this(expr: &Expression<'_>) -> bool {
    use oxc_ast_visit::Visit;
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
    let mut seen = Seen { found: false };
    seen.visit_expression(expr);
    seen.found
}

fn params_read_this(params: &FormalParameters<'_>) -> bool {
    params.items.iter().any(|p| p.initializer.as_deref().is_some_and(expr_reads_this))
}

fn params_need_this_retry(params: &FormalParameters<'_>) -> bool {
    params.items.iter().any(|p| {
        p.type_annotation.is_none() && p.initializer.as_deref().is_some_and(expr_reads_this)
    })
}

/// Collect every `this.<prop> = ...` (or `??=` / `||=`) write inside a JS
/// class's non-static methods and constructor, returning `(prop_name, in_ctor)`.
pub(super) fn collect_js_this_writes(class: &Class<'_>) -> Vec<(String, bool)> {
    use oxc_ast_visit::Visit;
    struct Finder {
        in_ctor: bool,
        found: Vec<(String, bool)>,
    }
    impl<'a> Visit<'a> for Finder {
        fn visit_assignment_expression(&mut self, expr: &AssignmentExpression<'a>) {
            if matches!(
                expr.operator,
                AssignmentOperator::Assign
                    | AssignmentOperator::LogicalNullish
                    | AssignmentOperator::LogicalOr
            ) && let AssignmentTarget::StaticMemberExpression(sm) = &expr.left
                && matches!(sm.object.without_parentheses(), Expression::ThisExpression(_))
            {
                let name = sm.property.name.as_str();
                if let Some(existing) = self.found.iter_mut().find(|(n, _)| n == name) {
                    existing.1 |= self.in_ctor;
                } else {
                    self.found.push((name.to_string(), self.in_ctor));
                }
            }
            oxc_ast_visit::walk::walk_assignment_expression(self, expr);
        }
        fn visit_function(&mut self, _: &Function<'a>, _: oxc_syntax::scope::ScopeFlags) {}
        fn visit_class(&mut self, _: &Class<'a>) {}
    }
    let mut finder = Finder { in_ctor: false, found: Vec::new() };
    for el in &class.body.body {
        let ClassElement::MethodDefinition(m) = el else { continue };
        if m.r#static {
            continue;
        }
        let Some(body) = &m.value.body else { continue };
        finder.in_ctor = m.kind == MethodDefinitionKind::Constructor;
        finder.visit_function_body(body);
    }
    finder.found
}

/// Discover `this.<field> = ...` assignments across an arbitrary list of
/// `(body, is_ctor)` function bodies (used by ES5 prototype classes).
pub(super) fn discover_js_fields_in_bodies<'a>(
    bodies: impl IntoIterator<Item = (&'a FunctionBody<'a>, bool)>,
) -> Vec<(String, bool)> {
    use oxc_ast_visit::Visit;
    struct Finder {
        in_ctor: bool,
        found: Vec<(String, bool)>,
    }
    impl<'a> Visit<'a> for Finder {
        fn visit_assignment_expression(&mut self, expr: &AssignmentExpression<'a>) {
            if matches!(
                expr.operator,
                AssignmentOperator::Assign
                    | AssignmentOperator::LogicalNullish
                    | AssignmentOperator::LogicalOr
            ) && let AssignmentTarget::StaticMemberExpression(sm) = &expr.left
                && matches!(sm.object.without_parentheses(), Expression::ThisExpression(_))
            {
                let name = sm.property.name.as_str();
                if let Some(slot) = self.found.iter_mut().find(|(n, _)| n == name) {
                    slot.1 |= self.in_ctor;
                } else {
                    self.found.push((name.to_string(), self.in_ctor));
                }
            }
            oxc_ast_visit::walk::walk_assignment_expression(self, expr);
        }
        fn visit_function(&mut self, _: &Function<'a>, _: oxc_syntax::scope::ScopeFlags) {}
        fn visit_class(&mut self, _: &Class<'a>) {}
    }
    let mut finder = Finder { in_ctor: false, found: Vec::new() };
    for (body, is_ctor) in bodies {
        finder.in_ctor = is_ctor;
        finder.visit_function_body(body);
    }
    finder.found
}

/// Collect the RHS `NodeId`s of every `this.<field_name> = <rhs>` assignment
/// inside a single method/constructor body (stopping at nested functions/classes).
pub(super) fn collect_js_field_rhs_ids(body: &FunctionBody<'_>, field_name: &str) -> Vec<NodeId> {
    use oxc_ast_visit::Visit;
    struct Finder<'b> {
        target: &'b str,
        ids: Vec<NodeId>,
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
                && sm.property.name.as_str() == self.target
            {
                self.ids.push(expr.right.node_id());
            }
            oxc_ast_visit::walk::walk_assignment_expression(self, expr);
        }
        fn visit_function(&mut self, _: &Function<'a>, _: oxc_syntax::scope::ScopeFlags) {}
        fn visit_class(&mut self, _: &Class<'a>) {}
    }
    let mut finder = Finder { target: field_name, ids: Vec::new() };
    finder.visit_function_body(body);
    finder.ids
}

/// Collect top-level `<local>.<prop> = <rhs>` static field assignments emitted
/// by JS bundlers (e.g. esbuild lowering `static x = ...` as `_Color.x = ...`).
pub(super) fn collect_js_static_writes<'a>(
    program: &'a Program<'a>,
    local: &str,
) -> Vec<(String, &'a Expression<'a>)> {
    let bare = local.strip_prefix('_');
    let matches_name = |name: &str| name == local || bare.is_some_and(|b| b == name);
    let mut out: Vec<(String, &'a Expression<'a>)> = Vec::new();
    for stmt in &program.body {
        let Statement::ExpressionStatement(es) = stmt else { continue };
        let Expression::AssignmentExpression(a) = es.expression.without_parentheses() else {
            continue;
        };
        if a.operator != AssignmentOperator::Assign {
            continue;
        }
        let AssignmentTarget::StaticMemberExpression(sm) = &a.left else { continue };
        let Expression::Identifier(id) = sm.object.without_parentheses() else { continue };
        if !matches_name(id.name.as_str()) {
            continue;
        }
        let prop = sm.property.name.as_str();
        if prop == "prototype" {
            continue;
        }
        if !out.iter().any(|(n, _)| n == prop) {
            out.push((prop.to_string(), &a.right));
        }
    }
    out
}

/// Recover the local variable/declaration name bound to a `Class` AST node.
pub(super) fn js_class_local_name<'a>(program: &'a Program<'a>, class: &'a Class<'a>) -> Option<&'a str> {
    if let Some(id) = &class.id {
        return Some(id.name.as_str());
    }
    for top in crate::loader::top_level(&program.body) {
        if let crate::loader::Top::Class(c, name) = top
            && c.span == class.span
        {
            return Some(name);
        }
    }
    None
}

fn ts_type_ref_name<'a>(r: &'a TSTypeReference<'a>) -> Option<&'a str> {
    match &r.type_name {
        TSTypeName::IdentifierReference(id) => Some(id.name.as_str()),
        TSTypeName::QualifiedName(q) => Some(q.right.name.as_str()),
        TSTypeName::ThisExpression(_) => None,
    }
}

fn ts_string_literal_arg(t: &TSType<'_>) -> Option<String> {
    if let TSType::TSLiteralType(lit) = t
        && let TSLiteral::StringLiteral(s) = &lit.literal
    {
        return Some(s.value.to_string());
    }
    None
}

fn parse_native_promise_inner(t: &TSType<'_>) -> Result<crate::ty::NativePromiseInner, String> {
    use crate::ty::{NativePromiseInner as P, NativeType as N};
    match parse_native_type(t)? {
        N::Void => Ok(P::Void),
        N::F64 | N::F32 | N::I32 | N::U32 | N::I53 => Ok(P::Num),
        N::TsStr | N::CStr => Ok(P::Str),
        N::TsTypedArray(p) | N::Slice(p) => Ok(P::TypedArray(p)),
        N::TsStrArray => Ok(P::StrArray),
        N::TsNumArray => Ok(P::NumArray),
        N::TsArrayBuffer => Ok(P::ArrayBuffer),
        N::TsExt => Ok(P::Ext),
        other => Err(format!("`ts_promise<...>` does not support inner native type `{other:?}`")),
    }
}

fn parse_native_type(mut t: &TSType<'_>) -> Result<crate::ty::NativeType, String> {
    use crate::ty::NativeType as N;
    while let TSType::TSParenthesizedType(p) = t {
        t = &p.type_annotation;
    }
    match t {
        TSType::TSVoidKeyword(_) => Ok(N::Void),
        TSType::TSBooleanKeyword(_) => Ok(N::Bool),
        TSType::TSNumberKeyword(_) => Ok(N::F64),
        TSType::TSStringKeyword(_) => Ok(N::TsStr),
        TSType::TSBigIntKeyword(_) => Ok(N::I64),
        TSType::TSArrayType(arr) => match &arr.element_type {
            TSType::TSStringKeyword(_) => Ok(N::TsStrArray),
            TSType::TSNumberKeyword(_) => Ok(N::TsNumArray),
            _ => Err("only `string[]` (`ts_str_array`) and `number[]` (`ts_num_array`) are supported as native arrays".into()),
        },
        TSType::TSTypeReference(r) => {
            let Some(name) = ts_type_ref_name(r) else {
                return Err("unsupported type reference in native declaration".into());
            };
            if matches!(name, "ts_promise" | "Promise") {
                let inner = r
                    .type_arguments
                    .as_ref()
                    .and_then(|a| a.params.first())
                    .ok_or_else(|| format!("`{name}` requires a type argument"))?;
                return Ok(N::TsPromise(parse_native_promise_inner(inner)?));
            }
            N::from_alias(name).ok_or_else(|| {
                format!(
                    "unsupported native ABI type `{name}`; use `ferrits:native` aliases \
                     (`i32`, `u32`, `i53`, `i64`, `f32`, `f64`, `bool`, `cstr`, `raw_ptr`, \
                     `u8_slice`/`f32_slice`/`f64_slice`, `ts_str`, `ts_u8_array`, `ts_ext`, `ts_promise<T>`)"
                )
            })
        }
        _ => Err("unsupported type syntax in native declaration; use `ferrits:native` type aliases".into()),
    }
}

fn parse_native_param(mut t: &TSType<'_>) -> Result<crate::ty::NativeParam, String> {
    let mut nocapture = true;
    let mut readonly = false;
    loop {
        while let TSType::TSParenthesizedType(p) = t {
            t = &p.type_annotation;
        }
        if let TSType::TSTypeReference(r) = t
            && let Some(name) = ts_type_ref_name(r)
            && matches!(name, "Captures" | "Readonly")
        {
            let inner = r
                .type_arguments
                .as_ref()
                .and_then(|a| a.params.first())
                .ok_or_else(|| format!("`{name}<T>` requires one type argument"))?;
            if name == "Captures" {
                nocapture = false;
            } else {
                readonly = true;
            }
            t = inner;
            continue;
        }
        break;
    }
    let ty = parse_native_type(t)?;
    if matches!(ty, crate::ty::NativeType::Void | crate::ty::NativeType::TsPromise(_)) {
        return Err(format!("`{ty:?}` is not valid in parameter position"));
    }
    if matches!(ty, crate::ty::NativeType::CStr) {
        readonly = true;
    }
    Ok(crate::ty::NativeParam { ty, nocapture, readonly })
}

fn parse_native_ret(
    mut t: &TSType<'_>,
) -> Result<(crate::ty::NativeType, crate::ty::NativeFlags, Option<String>, Option<String>), String> {
    use crate::ty::{NativeFlags, NativeType};
    let mut flags = NativeFlags::DEFAULT;
    let mut sym_override: Option<String> = None;
    let mut refused: Option<String> = None;
    loop {
        while let TSType::TSParenthesizedType(p) = t {
            t = &p.type_annotation;
        }
        if let TSType::TSTypeReference(r) = t
            && let Some(name) = ts_type_ref_name(r)
        {
            match name {
                "Symbol" => {
                    let args = r
                        .type_arguments
                        .as_ref()
                        .ok_or("`Symbol<Name, Ret>` requires two type arguments")?;
                    if args.params.len() != 2 {
                        return Err("`Symbol<Name, Ret>` requires two type arguments".into());
                    }
                    let Some(s) = ts_string_literal_arg(&args.params[0]) else {
                        return Err("`Symbol<Name, Ret>` first argument must be a string literal".into());
                    };
                    sym_override = Some(s);
                    t = &args.params[1];
                    continue;
                }
                "Throws" => {
                    let inner = r
                        .type_arguments
                        .as_ref()
                        .and_then(|a| a.params.first())
                        .ok_or("`Throws<Ret>` requires one type argument")?;
                    flags = flags.without(NativeFlags::NOUNWIND);
                    t = inner;
                    continue;
                }
                "Pure" => {
                    let inner = r
                        .type_arguments
                        .as_ref()
                        .and_then(|a| a.params.first())
                        .ok_or("`Pure<Ret>` requires one type argument")?;
                    flags = flags.with(NativeFlags::PURE);
                    t = inner;
                    continue;
                }
                "Readonly" => {
                    let inner = r
                        .type_arguments
                        .as_ref()
                        .and_then(|a| a.params.first())
                        .ok_or("`Readonly<Ret>` requires one type argument")?;
                    flags = flags.with(NativeFlags::READONLY);
                    t = inner;
                    continue;
                }
                "Callbacks" => {
                    let inner = r
                        .type_arguments
                        .as_ref()
                        .and_then(|a| a.params.first())
                        .ok_or("`Callbacks<Ret>` requires one type argument")?;
                    flags = flags
                        .without(NativeFlags::NO_CALLBACKS)
                        .without(NativeFlags::NOUNWIND);
                    t = inner;
                    continue;
                }
                "Refused" => {
                    let arg = r
                        .type_arguments
                        .as_ref()
                        .and_then(|a| a.params.first())
                        .ok_or("`Refused<Reason>` requires a string literal reason")?;
                    let Some(reason) = ts_string_literal_arg(arg) else {
                        return Err("`Refused<Reason>` argument must be a string literal".into());
                    };
                    refused = Some(reason);
                    return Ok((NativeType::Void, flags, sym_override, refused));
                }
                _ => {}
            }
        }
        break;
    }
    let ret = parse_native_type(t)?;
    if matches!(ret, NativeType::Slice(_) | NativeType::CStr) {
        return Err("borrowed slice/`cstr` types are parameter-only; return `ts_str` or `ts_*_array` instead".into());
    }
    if matches!(ret, NativeType::TsPromise(_)) {
        flags = flags.with(NativeFlags::LOOP);
    }
    Ok((ret, flags, sym_override, refused))
}

fn collect_infer_params<'a>(t: &'a TSType<'a>, out: &mut Vec<(&'a str, Option<&'a TSType<'a>>)>) {
    match t {
        TSType::TSInferType(inf) => {
            out.push((inf.type_parameter.name.name.as_str(), inf.type_parameter.constraint.as_ref()));
            if let Some(c) = &inf.type_parameter.constraint {
                collect_infer_params(c, out);
            }
        }
        TSType::TSTypeReference(r) => {
            if let Some(args) = &r.type_arguments {
                for a in &args.params {
                    collect_infer_params(a, out);
                }
            }
        }
        TSType::TSArrayType(a) => collect_infer_params(&a.element_type, out),
        TSType::TSParenthesizedType(p) => collect_infer_params(&p.type_annotation, out),
        TSType::TSTypeOperatorType(o) => collect_infer_params(&o.type_annotation, out),
        TSType::TSUnionType(u) => {
            for m in &u.types {
                collect_infer_params(m, out);
            }
        }
        TSType::TSIntersectionType(i) => {
            for m in &i.types {
                collect_infer_params(m, out);
            }
        }
        TSType::TSTupleType(tup) => {
            for el in &tup.element_types {
                match el {
                    TSTupleElement::TSOptionalType(o) => collect_infer_params(&o.type_annotation, out),
                    TSTupleElement::TSRestType(r) => collect_infer_params(&r.type_annotation, out),
                    TSTupleElement::TSNamedTupleMember(m) => match &m.element_type {
                        TSTupleElement::TSOptionalType(o) => collect_infer_params(&o.type_annotation, out),
                        TSTupleElement::TSRestType(r) => collect_infer_params(&r.type_annotation, out),
                        other => {
                            if let Some(ts) = other.as_ts_type() {
                                collect_infer_params(ts, out);
                            }
                        }
                    },
                    other => {
                        if let Some(ts) = other.as_ts_type() {
                            collect_infer_params(ts, out);
                        }
                    }
                }
            }
        }
        TSType::TSTypeLiteral(lit) => {
            for m in &lit.members {
                match m {
                    TSSignature::TSPropertySignature(p) => {
                        if let Some(a) = &p.type_annotation {
                            collect_infer_params(&a.type_annotation, out);
                        }
                    }
                    TSSignature::TSMethodSignature(ms) => {
                        for p in &ms.params.items {
                            if let Some(a) = &p.type_annotation {
                                collect_infer_params(&a.type_annotation, out);
                            }
                        }
                        if let Some(r) = &ms.return_type {
                            collect_infer_params(&r.type_annotation, out);
                        }
                    }
                    TSSignature::TSCallSignatureDeclaration(cs) => {
                        for p in &cs.params.items {
                            if let Some(a) = &p.type_annotation {
                                collect_infer_params(&a.type_annotation, out);
                            }
                        }
                        if let Some(r) = &cs.return_type {
                            collect_infer_params(&r.type_annotation, out);
                        }
                    }
                    TSSignature::TSConstructSignatureDeclaration(cs) => {
                        for p in &cs.params.items {
                            if let Some(a) = &p.type_annotation {
                                collect_infer_params(&a.type_annotation, out);
                            }
                        }
                        if let Some(r) = &cs.return_type {
                            collect_infer_params(&r.type_annotation, out);
                        }
                    }
                    TSSignature::TSIndexSignature(ix) => {
                        collect_infer_params(&ix.type_annotation.type_annotation, out);
                    }
                }
            }
        }
        TSType::TSFunctionType(f) => {
            for p in &f.params.items {
                if let Some(a) = &p.type_annotation {
                    collect_infer_params(&a.type_annotation, out);
                }
            }
            if let Some(r) = &f.params.rest
                && let Some(a) = &r.type_annotation
            {
                collect_infer_params(&a.type_annotation, out);
            }
            collect_infer_params(&f.return_type.type_annotation, out);
        }
        TSType::TSConstructorType(f) => {
            for p in &f.params.items {
                if let Some(a) = &p.type_annotation {
                    collect_infer_params(&a.type_annotation, out);
                }
            }
            if let Some(r) = &f.params.rest
                && let Some(a) = &r.type_annotation
            {
                collect_infer_params(&a.type_annotation, out);
            }
            collect_infer_params(&f.return_type.type_annotation, out);
        }
        TSType::TSIndexedAccessType(ix) => {
            collect_infer_params(&ix.object_type, out);
            collect_infer_params(&ix.index_type, out);
        }
        TSType::TSMappedType(m) => {
            if let Some(a) = &m.type_annotation {
                collect_infer_params(a, out);
            }
        }
        TSType::TSConditionalType(c) => {
            collect_infer_params(&c.check_type, out);
            collect_infer_params(&c.extends_type, out);
            collect_infer_params(&c.true_type, out);
            collect_infer_params(&c.false_type, out);
        }
        _ => {}
    }
}
