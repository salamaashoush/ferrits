//! What every pass needs: the error sink, the walk over files in dependency
//! order, and the lookups that answer out of `Analysis`.

use super::*;
use super::decl::declared_names;
use oxc_ast::AstKind;

/// How many diagnostics one run reports before it stops collecting.
///
/// Twenty is what a reader wants: past that the tail is uncovered by the head
/// and says nothing. It is the wrong number for measuring how far a package is
/// from compiling, though, because a file at the cap hides what is behind it
/// and the count stops moving while the work does. `FERRITS_MAX_ERRORS` is for
/// that and for nothing a program should depend on.
pub(crate) fn max_errors() -> usize {
    use std::sync::OnceLock;
    static N: OnceLock<usize> = OnceLock::new();
    *N.get_or_init(|| {
        std::env::var("FERRITS_MAX_ERRORS").ok().and_then(|v| v.parse().ok()).unwrap_or(20)
    })
}

impl<'a> Infer<'a> {
    /// `err` for a message worth building only where it is reported: an
    /// overload tried while another is chosen fails quietly, and often.
    #[track_caller]
    pub(super) fn err_with(&mut self, span: Span, msg: impl FnOnce(&Self) -> String) {
        if self.quiet {
            self.quiet_errors += 1;
            return;
        }
        let msg = msg(self);
        self.err(span, msg);
    }

    #[track_caller]
    pub(super) fn err(&mut self, span: Span, msg: impl Into<String>) {
        if self.quiet {
            self.quiet_errors += 1;
            return;
        }
        // A declaration file is read whole and reached in part. What one of its
        // declarations could not resolve is held against that declaration's
        // name and reported where a program asks for it, so a package whose
        // types this compiler cannot follow still gives up the exports it can.
        //
        // TypeScript's own answer to the same problem is `skipLibCheck`, which
        // every large project turns on and which drops these outright. This
        // keeps them and moves them, so a program that does reach the broken
        // declaration is told what is wrong with it and where it asked.
        if let Some(key) = self.deferring_at.clone().or_else(|| self.declaration_around(span)) {
            let msg = msg.into();
            let file = self.file;
            let bucket = self.deferred_errs.entry(key).or_default();
            if bucket.len() < max_errors()
                && !bucket.iter().any(|e| e.file == file && e.span == span && e.msg == msg)
            {
                bucket.push(Error::new(file, span, msg));
            }
            return;
        }
        // A lambda's body is typed once while its call is inferred and again
        // at the answer, and says the same thing both times; `tsc`'s
        // diagnostic collection keeps one of each too.
        let msg = msg.into();
        let file = self.file;
        if self.errors.len() < max_errors() && !self.errors.iter().any(|e| e.file == file && e.span == span && e.msg == msg) {
            self.errors.push(Error::new(file, span, msg));
        }
    }

    /// The declaration of a declaration file that `span` is written in, by
    /// the name a program reaches it under.
    ///
    /// Each walk over a declaration file says which declaration it is in
    /// (`defer_to`), and a walk that does not would report a package's own
    /// trouble to a program that never asked about it: an `import` at the top
    /// of one of `undici-types`' files, for a name `node:stream` does not
    /// export here, refused every program whose `tsconfig.json` lists a
    /// package that reaches it. Where an error is written says which
    /// declaration it is about without anyone having to.
    fn declaration_around(&self, span: Span) -> Option<(FileId, String)> {
        let unit = self.graph.unit(self.file);
        if !unit.declaration && self.evaluated.contains(&self.file) {
            return None;
        }
        Some((self.file, declared_around(&unit.program.body, span)?))
    }

    /// Where each of the three places an error may go stands, for taking back
    /// what a reading said once something else has answered it.
    pub(super) fn error_mark(&self) -> (usize, u64, usize) {
        let held = self.deferring_at.as_ref().and_then(|k| self.deferred_errs.get(k)).map_or(0, Vec::len);
        (self.errors.len(), self.quiet_errors, held)
    }

    pub(super) fn rollback_errors(&mut self, (errors, quiet, held): (usize, u64, usize)) {
        self.errors.truncate(errors);
        self.quiet_errors = quiet;
        if let Some(k) = self.deferring_at.clone()
            && let Some(v) = self.deferred_errs.get_mut(&k)
        {
            v.truncate(held);
        }
    }

    /// Hold errors against this declaration from here until `defer_done`.
    ///
    /// Set per iteration rather than around a closure, because the walks these
    /// wrap are long and use `continue`: each iteration replaces it and the
    /// walk clears it when it is finished.
    pub(super) fn defer_to(&mut self, name: &str) {
        let defer = self.graph.unit(self.file).declaration || !self.evaluated.contains(&self.file);
        self.deferring_at = defer.then(|| (self.file, name.to_string()));
    }

    pub(super) fn defer_done(&mut self) {
        self.deferring_at = None;
    }

    /// A program has reached this declaration, so whatever it could not resolve
    /// is that program's problem now.
    ///
    /// Reported at `span`, which is where the program asked rather than where
    /// the package wrote it: the second is in somebody else's `node_modules`
    /// and the first is a line the reader can act on. The package's own
    /// position is in the message.
    pub(super) fn reached(&mut self, home: crate::loader::FileId, name: &str, span: Span) {
        if self.deferred_errs.is_empty() {
            return;
        }
        let Some(held) = self.deferred_errs.remove(&(home, name.to_string())) else { return };
        if self.quiet {
            self.quiet_errors += held.len() as u64;
            return;
        }
        let limit = max_errors();
        let target_key = self.deferring_at.clone().or_else(|| self.declaration_around(span));
        let target_full = |inf: &Self| match &target_key {
            Some(k) => inf.deferred_errs.get(k).is_some_and(|v| v.len() >= limit),
            None => inf.errors.len() >= limit,
        };
        if target_full(self) {
            return;
        }
        let mut display_cache: HashMap<FileId, String> = HashMap::default();
        for e in held {
            if target_full(self) {
                break;
            }
            let unit = self.graph.unit(e.file);
            let bytes = unit.source.as_bytes();
            let at = (e.span.start as usize).min(bytes.len());
            let line = if at == 0 {
                1
            } else {
                let end = if bytes[at - 1] == b'\n' { at - 1 } else { at };
                bytes[..end].iter().filter(|&&b| b == b'\n').count() + 1
            };
            let at_str = display_cache.entry(e.file).or_insert_with(|| unit.display()).clone();
            self.err(span, format!("`{name}` is declared in {at_str}:{line}, where {}", e.msg));
        }
    }

    /// Whether a name that binds nothing is also no global this runtime has,
    /// so that `typeof` of it is `"undefined"` as it is in node: the arms of
    /// `undefined` below that answer something, and the ones that say the
    /// name exists under another spelling, each answer no.
    pub(super) fn no_such_global(&self, name: &str) -> bool {
        name != "arguments"
            && !self.a.ext_globals.contains_key(name)
            && crate::infer::global_module(name).is_none()
            && crate::api::surface_name(name).is_none()
            && !crate::api::has_surface(name)
            && crate::api::find("", name).is_none()
    }

    /// What an unresolved name most likely was, reported where it was written.
    ///
    /// `\`x\` is not defined` is true and is not useful: the name is nearly
    /// always a member of a module nobody imported, a surface this compiler
    /// has under a name the program did not write, or a misspelling, and the
    /// table knows all three. Saying which turns an error a reader has to
    /// investigate into one they can act on.
    ///
    /// It answers `Ty::Error` so that the name does not then produce a second
    /// error at every use. A `number` that is not one is how `serve` reported
    /// four errors of which three were about `number`, and only the first was
    /// real. `Ty::Never` was the answer between those two and absorbs half of
    /// it: nothing is a `never`, so it goes anywhere a value is wanted, and it
    /// is still a type a program writes, so `throw` and `if` and `keyof` each
    /// have something to say about one. Hono's four `throw PATH_ERROR`s
    /// reported six sites that way.
    /// Whether the line above the one `span` starts on is a `// @ts-ignore`
    /// or a `// @ts-expect-error`, which `tsc` reads as taking whatever that
    /// line does.
    pub(super) fn ts_ignored(&self, span: Span) -> bool {
        let source = self.graph.unit(self.file).source;
        let at = (span.start as usize).min(source.len());
        let line_start = source[..at].rfind('\n').map_or(0, |i| i + 1);
        if line_start == 0 {
            return false;
        }
        let above_start = source[..line_start - 1].rfind('\n').map_or(0, |i| i + 1);
        let above = source[above_start..line_start - 1].trim();
        above.starts_with("//") && (above.contains("@ts-ignore") || above.contains("@ts-expect-error"))
    }

    pub(super) fn undefined(&mut self, span: Span, name: &str) -> Ty {
        // `arguments`, which is not a binding any scope holds: it is the
        // arguments the call passed, materialised from the parameters the body
        // declares and cut to the count the closure ABI carries. Only inside a
        // `function` whose body names it, an arrow taking the enclosing one
        // and having no parameters of its own to build it from.
        if name == "arguments" {
            if self.binds_arguments.last().copied().unwrap_or(false) {
                return Ty::Arguments;
            }
            self.err(
                span,
                "`arguments` is the arguments a `function` was called with, and an arrow                  has none of its own; write the parameters out or use a `function`",
            );
            return Ty::Error;
        }
        // A global the program declared and wrote, which no file's scope holds
        // a symbol for: `declare global { var x: T }` binds a name and nothing
        // else, so the name is what it is looked up by.
        if let Some(g) = self.a.ext_globals.get(name) {
            return g.ty.clone();
        }
        if let Some(m) = crate::infer::global_module(name) {
            return Ty::Module(Dep::Builtin(m));
        }
        // A name the program reads under a `@ts-ignore`, which `tsc` takes
        // and node runs as far as the read, where it throws the
        // `ReferenceError` it throws for any name that binds nothing: Hono's
        // `fire` names a service worker's `addEventListener`. Nothing past the
        // read runs, so the read is a `never`.
        if self.ts_ignored(span) {
            self.a.unbound_reads.insert((self.file, span.start));
            return Ty::Never;
        }
        if let Some(module) = crate::api::exported_by(name) {
            self.err(
                span,
                format!(
                    "`{name}` is not defined. It is `node:{module}`'s: `import {{ {name} }} from \"node:{module}\"`"
                ),
            );
            return Ty::Error;
        }
        // A builtin's static side read as a value, `const B = Buffer`: a
        // namespace, as a module is, whose members are found by name and
        // whose word carries nothing.
        if let Some(surface) = crate::api::surface_name(name) {
            return Ty::Module(Dep::Builtin(surface));
        }
        if crate::api::has_surface(name) {
            self.err(
                span,
                format!(
                    "`{name}` is a type here rather than a value: there is no `{name}` to call or read, only values that are one"
                ),
            );
            return Ty::Error;
        }
        // A misspelling, where something in the table is close enough that
        // naming it is a help rather than a guess. One edit in three
        // characters is the bar; past that the suggestion is noise.
        let bar = 1 + name.len() / 4;
        let near = crate::api::global_names()
            .into_iter()
            .map(|c| (crate::api::near(name, c), c))
            .filter(|(d, _)| *d <= bar)
            .min();
        match near {
            // Distance zero is the name itself, which is not a misspelling and
            // not undefined: the table has it and lowers it where it is
            // called. `decodeURI` is `ts_uri_decode(s, false)`, a helper and a
            // constant the source never wrote, so there is no function to
            // point at. Where the name stands as a value the loader has
            // already written the arrow that calls it, so what reaches here
            // is a place it leaves alone: an operand of a comparison, where
            // two arrows would answer what one function does not, or a name
            // the file binds somewhere as well.
            Some((0, _)) => self.err(
                span,
                format!(
                    "`{name}` is lowered where it is called rather than being a function \
                     value, and is passed as an arrow that calls it everywhere but here: \
                     write `(...args) => {name}(...args)` to compare it or to use it in a \
                     file that also binds the name"
                ),
            ),
            Some((_, c)) => self.err(span, format!("`{name}` is not defined. Did you mean `{c}`?")),
            None => self.err(span, format!("`{name}` is not defined")),
        }
        Ty::Error
    }

    /// Runs a pass over every file in dependency order. `file` is what the
    /// name-keyed scopes and the error reporting read, so it is set here once
    /// per file rather than threaded through the walk.
    pub(super) fn each_file(&mut self, mut pass: impl FnMut(&mut Self, &'a Program<'a>)) {
        for f in self.code.clone() {
            self.file = f;
            let p = self.graph.unit(f).program;
            pass(self, p);
        }
    }

    pub(super) fn sem(&self) -> &'a Semantic<'a> {
        &self.graph.units[self.file as usize].semantic
    }

    /// A file's own symbol numbering shifted into the program's, which is what
    /// every table in `Analysis` is keyed on.
    pub(super) fn global_sym(&self, s: SymbolId) -> SymbolId {
        SymbolId::from_usize(s.index() + self.graph.unit(self.file).sym_base)
    }

    /// Whether anything in this file assigns to a binding of this file after
    /// it is declared: a `let` that is never written is as settled as a
    /// `const`, and a parameter nobody writes holds its argument for the
    /// whole call.
    pub(super) fn written(&self, sym: SymbolId) -> bool {
        let base = self.graph.unit(self.file).sym_base;
        let Some(local) = sym.index().checked_sub(base) else { return true };
        let scoping = self.sem().scoping();
        if local >= scoping.symbols_len() {
            return true;
        }
        scoping.symbol_is_mutated(SymbolId::from_usize(local))
    }

    /// The bound of the type parameter a name was declared as: `Maker` for
    /// `c` in `function f<C extends Maker>(c: C)`. A body here is compiled
    /// once per type that arrives, so `c` is typed as the class that did;
    /// what `tsc` checks a call through it against is still the bound.
    pub(super) fn declared_bound(&mut self, callee: &Expression<'a>) -> Option<Ty> {
        let Expression::Identifier(id) = callee.without_parentheses() else { return None };
        let rid = id.reference_id.get()?;
        let local = self.sem().scoping().get_reference(rid).symbol_id()?;
        let node = self.sem().scoping().symbol_declaration(local);
        let nodes = self.sem().nodes();
        let annotation = match nodes.get_node(node).kind() {
            AstKind::FormalParameter(p) => p.type_annotation.as_ref(),
            AstKind::VariableDeclarator(d) => d.type_annotation.as_ref(),
            _ => None,
        }?;
        let TSType::TSTypeReference(r) = &annotation.type_annotation else { return None };
        let TSTypeName::IdentifierReference(name) = &r.type_name else { return None };
        let constraint = nodes.ancestor_kinds(node).find_map(|kind| {
            let params = match kind {
                AstKind::Function(f) => f.type_parameters.as_ref(),
                AstKind::ArrowFunctionExpression(f) => f.type_parameters.as_ref(),
                AstKind::Class(c) => c.type_parameters.as_ref(),
                _ => None,
            }?;
            params.params.iter().find(|p| p.name.name == name.name).map(|p| p.constraint.as_ref())
        })??;
        let quiet = std::mem::replace(&mut self.quiet, true);
        let bound = self.resolve(constraint);
        self.quiet = quiet;
        Some(bound)
    }

    /// The `const` declarator a name in this file is bound by, at any depth:
    /// what a reader reaching a binding before its body is typed has to look
    /// at, `const k = Symbol.for("s")` inside a function being one.
    pub(super) fn const_declarator(&self, id: &IdentifierReference<'a>) -> Option<&'a VariableDeclarator<'a>> {
        let rid = id.reference_id.get()?;
        let local = self.sem().scoping().get_reference(rid).symbol_id()?;
        let node = self.sem().scoping().symbol_declaration(local);
        let AstKind::VariableDeclarator(d) = self.sem().nodes().get_node(node).kind() else { return None };
        let parent = self.sem().nodes().parent_node(node);
        let AstKind::VariableDeclaration(v) = parent.kind() else { return None };
        (v.kind == VariableDeclarationKind::Const).then_some(d)
    }

    /// The binding an unresolved name reaches, where it is a global whose
    /// library exports one of its own name. Nothing in this file declares it,
    /// so the reference resolves to no symbol and the exporting file's is
    /// what a read of it means.
    pub(super) fn global_value(&self, name: &str) -> Option<SymbolId> {
        let key = crate::api::global_library_key(name);
        let Some(crate::loader::Dep::File(from)) = self.graph.unit(self.file).dep(&key) else { return None };
        self.a.global_values.get(&(from, name.to_string())).copied()
    }

    /// The file a namespace name reaches, whether the program imported it or
    /// named a global whose surface is a `lib/` module.
    ///
    /// `import * as T from "./m"` binds a symbol and `Temporal` binds nothing,
    /// which is the whole difference: the loader made the module a dependency
    /// of this file because the name is written here, so the second half is
    /// the same lookup against a specifier the program never wrote.
    pub(super) fn namespace_file(&self, ns: &IdentifierReference<'a>) -> Option<crate::loader::FileId> {
        let dep = match self.sym_of(ns) {
            Some(s) => self.a.namespaces.get(&s).copied(),
            None => crate::api::libs::global_name(ns.name.as_str())
                .and_then(|_| self.graph.unit(self.file).dep(&crate::api::global_library_key(&ns.name))),
        }?;
        match dep {
            crate::loader::Dep::File(f) => Some(f),
            _ => None,
        }
    }

    pub(super) fn sym_of(&self, id: &IdentifierReference<'a>) -> Option<SymbolId> {
        let resolved = id.reference_id.get()
            .and_then(|rid| self.sem().scoping().get_reference(rid).symbol_id());
        let Some(s) = resolved else { return self.global_value(id.name.as_str()) };
        let g = self.global_sym(s);
        // An imported binding and the binding it was exported from are one
        // variable, so a read here reaches the same slot the other file wrote.
        let g = self.a.aliased(g);
        if self.a.global_aliases.contains(&g) {
            return self.global_value(id.name.as_str());
        }
        Some(g)
    }

    /// Where a type name is declared: in a function body, which infer does
    /// not scope, by nothing the program wrote, a platform type, or at a
    /// module's top level. The first two are the check stage's to resolve
    /// where infer cannot; a top-level name infer cannot read is wrong in the
    /// program, and stays refused.
    pub(super) fn type_declared_where(&self, name: &TSTypeName<'a>) -> TypeDeclared {
        // A qualified name is declared where its head is: `NodeJS.BufferSource`
        // by nothing the program wrote, `ns.T` wherever `ns` is bound.
        let mut head = name;
        while let TSTypeName::QualifiedName(q) = head {
            head = &q.left;
        }
        let TSTypeName::IdentifierReference(id) = head else { return TypeDeclared::Module };
        let scoping = self.sem().scoping();
        match id.reference_id.get().and_then(|rid| scoping.get_reference(rid).symbol_id()) {
            None => TypeDeclared::Nowhere,
            Some(s) if scoping.symbol_scope_id(s) != scoping.root_scope_id() => TypeDeclared::Body,
            Some(_) => TypeDeclared::Module,
        }
    }

    /// Whether a name refers to a `function` declaration of this file, which
    /// the symbol's own flags say without the declaration having been read.
    pub(super) fn local_is_function(&self, id: &IdentifierReference<'a>) -> bool {
        let Some(rid) = id.reference_id.get() else { return false };
        let Some(s) = self.sem().scoping().get_reference(rid).symbol_id() else { return false };
        self.sem().scoping().symbol_flags(s).is_function()
    }

    pub(super) fn binding_sym(&self, id: &BindingIdentifier<'a>) -> Option<SymbolId> {
        Some(self.global_sym(id.symbol_id.get()?))
    }

    /// A global key for a top-level name. The first file to declare a name
    /// keeps it, so a program of one file names everything as it always did.
    pub(super) fn unique(&mut self, name: &str) -> String {
        if self.taken.insert(name.to_string()) {
            return name.to_string();
        }
        let mut n = 2;
        loop {
            let k = format!("{name}${n}");
            if self.taken.insert(k.clone()) {
                return k;
            }
            n += 1;
        }
    }

    pub(super) fn fn_key(&self, name: &str) -> Option<&String> {
        self.a.fn_scope[self.file as usize].get(name)
    }

    pub(super) fn fn_sig(&self, name: &str) -> Option<&FnSig> {
        self.a.fns.get(self.fn_key(name)?)
    }

    pub(super) fn class_key(&self, name: &str) -> Option<&String> {
        self.class_key_in(name, self.file)
    }

    /// The same, in a file that is not the one being read.
    ///
    /// `errors.$ZodError` is a name in the file the namespace points at while
    /// everything around it, the type arguments most of all, is written here.
    /// Switching `self.file` for the whole lookup resolved those arguments in
    /// the wrong file and indexed its symbol table with this file's ids, which
    /// is a panic rather than a wrong answer.
    pub(super) fn class_key_in(&self, name: &str, home: FileId) -> Option<&String> {
        self.a.class_scope[home as usize].get(name)
    }

    pub(super) fn set_ty(&mut self, node: NodeId, t: Ty) -> Ty {
        let t = self.a.viewed_ty(&t);
        if self.scope == 0 {
            self.a.ty.insert(node, t.clone());
        } else {
            self.a.scoped_ty.insert((self.scope, node), t.clone());
        }
        t
    }

    /// Record which field a computed index reaches. See `Analysis::index_key`.
    pub(super) fn set_index_key(&mut self, node: NodeId, key: String) {
        self.record_index_key(node, IndexKey::Named(key));
    }

    pub(super) fn record_index_key(&mut self, node: NodeId, key: IndexKey) {
        if self.scope == 0 {
            self.a.index_key.insert(node, key);
        } else {
            self.a.scoped_index_key.insert((self.scope, node), key);
        }
    }

    pub(super) fn set_repr(&mut self, node: NodeId, r: Repr) -> Repr {
        let r = if self.force_f64 { Repr::F64 } else { r };
        if self.recording {
            if self.scope == 0 {
                self.a.repr.insert(node, r);
            } else {
                self.a.scoped_repr.insert((self.scope, node), r);
            }
        }
        r
    }

    /// What a variable holds, under whichever instantiation is being typed.
    pub(super) fn set_var_ty(&mut self, s: SymbolId, t: Ty) {
        if self.scope == 0 {
            self.a.var_ty.insert(s, t);
        } else {
            self.a.scoped_var_ty.insert((self.scope, s), t);
        }
    }

    /// Whether a call's last argument is the callback node's overloads are
    /// told apart by, which there is `typeof cb === "function"`.
    ///
    /// A function written at the call says so outright and a name says so
    /// through what it was bound to. Nothing else is one, which is what makes
    /// `watchFile(p, { interval: 30 })` the error node throws for rather than
    /// a call with no listener.
    pub(super) fn tail_is_callback(&self, c: &CallExpression<'a>) -> bool {
        let Some(e) = c.arguments.last().and_then(|a| a.as_expression()) else {
            return false;
        };
        match e.without_parentheses() {
            Expression::ArrowFunctionExpression(_) | Expression::FunctionExpression(_) => true,
            Expression::Identifier(id) => self
                .sym_of(id)
                .and_then(|s| self.var_ty_of(s))
                .is_some_and(|t| matches!(t.inner(), Ty::Fn(_))),
            _ => false,
        }
    }

    pub(super) fn var_ty_of(&self, s: SymbolId) -> Option<&Ty> {
        if self.scope != 0
            && let Some(t) = self.a.scoped_var_ty.get(&(self.scope, s))
        {
            return Some(t);
        }
        self.a.var_ty.get(&s)
    }

    /// What an expression turned out to be, under the instantiation being
    /// walked. `Void` where nothing has typed it yet.
    pub(super) fn ty_at(&self, node: NodeId) -> Ty {
        if self.scope != 0
            && let Some(t) = self.a.scoped_ty.get(&(self.scope, node))
        {
            return t.clone();
        }
        self.a.ty.get(&node).cloned().unwrap_or(Ty::Void)
    }

    /// The same question where the absence is the answer: a node nothing
    /// typed is not a node that turned out to be `void`.
    pub(super) fn ty_at_opt(&self, node: NodeId) -> Option<Ty> {
        if self.scope != 0
            && let Some(t) = self.a.scoped_ty.get(&(self.scope, node))
        {
            return Some(t.clone());
        }
        self.a.ty.get(&node).cloned()
    }

    /// The lifted body a lambda has under the instantiation being walked.
    pub(super) fn lam(&self, node: NodeId) -> Option<&Lambda> {
        self.a.lambdas.get(&(self.scope, node))
    }

    pub(super) fn lam_mut(&mut self, node: NodeId) -> Option<&mut Lambda> {
        let scope = self.scope;
        self.a.lambdas.get_mut(&(scope, node))
    }

    /// How a variable's `number` is held, under the instantiation being
    /// walked.
    ///
    /// A symbol declared inside a generic body is a different variable in each
    /// instantiation, and two of them may hold their numbers differently: what
    /// `T` is decides what the body does with them. A module global is one
    /// variable however many instantiations read it, so demoting one demotes
    /// it everywhere.
    pub(super) fn demote_var(&mut self, s: SymbolId) {
        if self.scope != 0 && !self.a.is_global.contains(&s) {
            let key = (self.scope, s);
            if self.a.scoped_var_repr.get(&key) != Some(&Repr::F64) {
                self.a.scoped_var_repr.insert(key, Repr::F64);
                self.changed = true;
            }
            return;
        }
        if self.a.var_repr.get(&s) != Some(&Repr::F64) {
            self.a.var_repr.insert(s, Repr::F64);
            self.changed = true;
        }
    }

    pub(super) fn var_r(&self, s: SymbolId) -> Repr {
        if self.force_f64 {
            return Repr::F64;
        }
        // A `number | undefined` is carried as a double with two of its NaNs
        // spoken for, so reading one as an integer truncates the value that is
        // there. That is what the layout is rather than something the fixpoint
        // may decide, and the demotions below all ask `is_num()`, which an
        // optional number is not.
        //
        // It only showed once a width could hold a fraction: every element a
        // `Uint8Array` answers is an integer, so the truncation was invisible
        // until `Float64Array` existed and `t.at(-1)` read back 2 for 2.5.
        if self
            .a
            .var_ty
            .get(&s)
            .is_some_and(|t| matches!(t, Ty::Opt(inner, _) if inner.is_num()))
        {
            return Repr::F64;
        }
        if self.scope != 0
            && let Some(r) = self.a.scoped_var_repr.get(&(self.scope, s))
        {
            return *r;
        }
        self.a.var_repr.get(&s).copied().unwrap_or(Repr::Int)
    }

    pub(super) fn demote_everything(&mut self) {
        self.a.num_elem = Repr::F64;
        // `var_repr` only holds entries for variables that were demoted, and
        // an absent entry reads back as `Int`, so every numeric symbol needs an
        // explicit entry here rather than just rewriting the ones present.
        let nums: Vec<SymbolId> = self
            .a
            .var_ty
            .iter()
            .filter(|(_, t)| t.is_num())
            .map(|(s, _)| *s)
            .collect();
        for s in nums {
            self.a.var_repr.insert(s, Repr::F64);
        }
        for f in self.a.fns.values_mut() {
            f.ret_repr = Repr::F64;
            f.param_repr.iter_mut().for_each(|p| *p = Repr::F64);
        }
        for sh in self.a.shapes.iter_mut() {
            sh.fields.iter_mut().for_each(|f| f.repr = Repr::F64);
        }
        let names: Vec<String> = self.a.class_order.clone();
        for n in names {
            let c = self.a.classes.get_mut(&n).unwrap();
            c.fields.iter_mut().for_each(|f| f.repr = Repr::F64);
            c.statics.iter_mut().for_each(|f| f.repr = Repr::F64);
            c.ctor_repr.iter_mut().for_each(|p| *p = Repr::F64);
            for m in c.methods.values_mut() {
                m.ret_repr = Repr::F64;
                m.param_repr.iter_mut().for_each(|p| *p = Repr::F64);
            }
        }
    }
}

/// Where a type name a program wrote is declared.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum TypeDeclared {
    Body,
    Nowhere,
    Module,
}

/// The name the top-level statement around `span` declares: the binding an
/// `import` makes, what a declaration declares, and for an ambient module the
/// same of the statement inside it.
fn declared_around(body: &[Statement<'_>], span: Span) -> Option<String> {
    let around = |at: Span| at.start <= span.start && span.end <= at.end;
    let stmt = body.iter().find(|s| around(s.span()))?;
    match stmt {
        Statement::ImportDeclaration(d) => {
            let locals: Vec<&BindingIdentifier<'_>> = d
                .specifiers
                .iter()
                .flatten()
                .map(|sp| match sp {
                    ImportDeclarationSpecifier::ImportSpecifier(s) => &s.local,
                    ImportDeclarationSpecifier::ImportDefaultSpecifier(s) => &s.local,
                    ImportDeclarationSpecifier::ImportNamespaceSpecifier(s) => &s.local,
                })
                .collect();
            let written = d.specifiers.iter().flatten().zip(&locals).find(|(sp, _)| around(sp.span())).map(|(_, l)| *l);
            written.or(locals.first().copied()).map(|l| l.name.to_string())
        }
        Statement::TSExternalModuleDeclaration(m) => match &m.body {
            Some(block) => declared_around(&block.body, span),
            None => None,
        },
        Statement::ExportDeclaration(d) => declared_names(&d.declaration).into_iter().next(),
        Statement::ExportDefaultDeclaration(_) => Some("default".to_string()),
        other => other.as_declaration().and_then(|d| declared_names(d).into_iter().next()),
    }
}
