//! Finding, reading and ordering every file a program is made of.
//!
//! Whole-program compilation is what makes the static tier cost nothing. The
//! escape analysis, the representation fixpoint and the devirtualisation all
//! need to see every call site, so a second file is another set of statements
//! in the same MIR module rather than another object to link. This is where an
//! import specifier turns into that set of statements.
//!
//! Two identifier spaces have to become global on the way in. Node ids are
//! renumbered in place: every later pass treats a node id as an opaque key and
//! the semantic tables are consulted only for reference resolution, so one
//! renumbering here makes `Analysis`'s node-keyed maps well defined across
//! files. Symbol ids are offset instead, at the two accessors that read them,
//! because a reference resolves through the file's own scoping table and that
//! table cannot be renumbered.

mod jsdoc;
mod normalize;
pub use normalize::{FORWARDED, forwarded_arity, forwarded_callee};

use rustc_hash::FxHashMap as HashMap;
use rustc_hash::FxHashSet as HashSet;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use oxc_allocator::{Allocator, CloneIn};
use oxc_ast::ast::*;
use oxc_ast_visit::{walk, Visit};
use oxc_parser::Parser;
use oxc_semantic::{Semantic, SemanticBuilder};
use oxc_span::{GetSpan, SourceType, Span};
use oxc_syntax::node::NodeId;
use oxc_syntax::scope::ScopeFlags;
use oxc_syntax::symbol::SymbolId;

use crate::infer::Error;

pub type FileId = u32;

/// A declaration-only dependency supplementing an implemented builtin.
pub(crate) fn builtin_types_key(module: &str) -> String { format!("\0builtin-types:{module}") }

/// What one import specifier names.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Dep {
    File(FileId),
    /// A `node:` module the runtime already implements.
    Builtin(&'static str),
    /// One of node's modules, which one decided as the program runs:
    /// `process.getBuiltinModule(id)` with a specifier that is not written
    /// out. A namespace holds no state, so a value of one is any of them
    /// and goes wherever a particular module is wanted; reading a member
    /// through it needs the module, and is refused.
    AnyBuiltin,
    /// A `.wasm` file, by its index in `Graph::wasm`.
    ///
    /// The bytes are on disk when the compiler runs, so the module's own type
    /// section says what every export is and the functions become code rather
    /// than something an engine reads later. See `src/wasm/`.
    Wasm(u32),
    /// A `.node` file: the addon's index in `Graph::addons`, and the
    /// declaration file its surface is read from.
    ///
    /// A Node-API addon is linked into the program rather than opened at run
    /// time: its registration runs once before the program's first statement.
    /// What the compiler knows about its surface is the `.d.ts`, which napi-rs
    /// generates from the same attributes that generated the addon, so the two
    /// cannot disagree about arity. See `NEXT-NAPI.md`.
    ///
    /// The file is in the variant rather than only on the addon because it is
    /// an ordering edge: its declarations have to be collected before the
    /// import that names them is bound, and `deps_of` is what says so.
    Napi(u32, FileId),
}

/// One Node-API addon the program named.
#[derive(Clone)]
pub struct Addon {
    pub id: u32,
    /// The `.node` file, which is what the linker is handed.
    pub path: PathBuf,
    /// What an error message calls it.
    pub display: String,
    /// The declarations its surface is read from. A normal unit: its types
    /// resolve the way any other declaration file's do, and nothing about it
    /// is special except that the code behind it exists and is this addon's.
    pub dts: FileId,
}

/// Where a load spent its time, and on how much.
///
/// Four costs live under one word here and the wrong one gets blamed:
/// reading is syscalls against the page cache, parsing is the file's own
/// bytes, resolving is a `stat` for every candidate path a specifier could
/// have named, and the order is the graph rather than any file in it.
/// `FERRITS_PHASES` prints the split. `specifiers` counts what was written and
/// `resolved` what reached the resolver, the difference being the ones a file
/// had already asked for.
#[derive(Default)]
pub struct Timing {
    pub read: Duration,
    pub parse: Duration,
    pub semantic: Duration,
    pub renumber: Duration,
    pub scan: Duration,
    pub resolve: Duration,
    pub order: Duration,
    pub bytes: usize,
    pub specifiers: usize,
    pub resolved: usize,
}

impl Timing {
    pub fn total(&self) -> Duration {
        self.read + self.parse + self.semantic + self.renumber + self.scan + self.resolve
            + self.order
    }
}

pub struct Unit<'a> {
    pub bindings: crate::compilation::Bindings,
    pub path: PathBuf,
    pub source: &'a str,
    pub program: &'a Program<'a>,
    pub semantic: Semantic<'a>,
    /// Added to semantic node ids when the AST is numbered across files.
    pub node_base: usize,
    /// Added to every symbol id this file's tables hand back, so one
    /// `SymbolId` means one binding in the whole program.
    pub sym_base: usize,
    /// A `.d.ts`: signatures with no code behind them.
    pub declaration: bool,
    /// A declaration file with no top-level `import` or `export`, which is
    /// TypeScript's own rule for one whose declarations are *global*: it is a
    /// script rather than a module, so what it declares is what a program
    /// writes without importing it. Every `@types` package reached by
    /// `/// <reference />` is one of these.
    pub global_script: bool,
    /// A declaration-module view, retaining its physical source for diagnostics.
    pub ambient: Option<String>,
    pub ambient_parent: Option<FileId>,
    pub ambient_parts: Vec<FileId>,
    /// A `.json`, read at compile time and rewritten as the one constant it
    /// is. Carried so an import of a name node does not export from one can
    /// say which rule refused it rather than that the name is missing.
    pub json: bool,
    /// The declaration this file's types come from, where the file has none of
    /// its own.
    ///
    /// A `.js` carries no annotations, so a package that ships one beside an
    /// `index.d.ts` could be resolved and never called: the parameters had no
    /// types and there was nowhere else to look. They are a pair rather than
    /// alternatives, and this is the other half. `.ts` types itself and leaves
    /// this `None`, which is nearly every file.
    pub types: Option<FileId>,
    /// In the order the specifiers are written, because that is the order a
    /// module's dependencies are evaluated in and a side effect in one of them
    /// is observable.
    pub deps: Vec<(String, Dep)>,
    /// Which of those this file reaches for a *value*.
    ///
    /// `import type { T } from "./t"` reaches for a type: nothing runs on the
    /// way, so the declaration is the whole of what the specifier wanted and
    /// the code behind it need not be read at all. That is what this decides;
    /// what runs before what is `body_deps` below.
    pub value_deps: HashSet<String>,
    /// Which of those this file reads *while its own body runs*.
    ///
    /// An import is an ordering constraint only where it is one. A name read
    /// with no function between it and the module body is read as that body
    /// runs, so the file it came from has to have run first. A name read
    /// inside a method is read when the method is called, which is after every
    /// module body in the program, and a cycle closing through one of those
    /// has an order after all.
    ///
    /// Both halves of this are load-bearing. Hono's `context.ts`,
    /// `request.ts` and `types.ts` each name the next through `import type`
    /// and evaluate nothing on the way; `PlainDate.toZonedDateTime` and
    /// `ZonedDateTime.toPlainDate` name each other for a value and read it
    /// only when called. node and `tsc` accept both and this refused the
    /// second.
    pub body_deps: HashSet<String>,
    /// Which of those the source wrote and reaches only for a type, so the
    /// file behind one is not evaluated on its account: `import type` is
    /// erased before the program runs, and a module nothing else imports
    /// never runs its top level.
    pub type_deps: HashSet<String>,
    /// Which of those a `new Worker(...)` named rather than an `import`, from
    /// what the source wrote to what it resolves as.
    ///
    /// A worker's file is compiled like any other and its top level does not
    /// run like any other: it is the second thread's first statement rather
    /// than part of this program's start-up. So the specifier is in `deps` and
    /// in `value_deps`, because the code half has to be loaded and its types
    /// collected, and it is not in `body_deps`, because nothing in it runs
    /// before the file that names it.
    ///
    /// Two keys because node has two rules and this compiler keeps both.
    /// `new Worker("./w.ts")` is relative to the *working directory*, which is
    /// node's documented rule and is why the value is an absolute path
    /// computed where the specifier was read: there is no working directory
    /// when the program runs, so the only place to apply node's rule is the
    /// one the compiler is standing in.
    /// `new Worker(new URL("./w.ts", import.meta.url))` is relative to the
    /// file, which is node's other rule and the spelling its own documentation
    /// recommends, and the value is then the literal.
    ///
    /// Either value carries `ENTRY_EDGE` in front, so the edge is one of its
    /// own in `deps`: a file may `import` what it also starts as a worker,
    /// and the import is an edge start-up walks where the worker's is not.
    pub worker_specs: HashMap<String, String>,
    /// The same for `audioWorklet.addModule(...)`, whose file is an entry point
    /// of its own run on a context's rendering thread, under the same two
    /// spellings and the same two rules.
    pub worklet_specs: HashMap<String, String>,
    /// Whether an `addModule` reached this file, itself or through the
    /// imports of one it reached: its global object is then an
    /// `AudioWorkletGlobalScope` rather than the page's, and a name it leaves
    /// unresolved is looked up in `WORKLET_SOURCES` first. Decided before the
    /// file is scanned, which is when its globals are.
    pub worklet: bool,
}

impl<'a> Unit<'a> {
    /// Translate program-wide AST ids to this file's semantic node table.
    pub fn local_node_id(&self, node: NodeId) -> Option<NodeId> {
        let local = node.index().checked_sub(self.node_base)?;
        (local < self.semantic.nodes().len()).then(|| NodeId::from_usize(local))
    }

    /// Class syntax by program-wide node id, including classes inside functions.
    pub fn class_at(&self, node: oxc_syntax::node::NodeId) -> Option<&'a Class<'a>> {
        match self.semantic.nodes().kind(self.local_node_id(node)?) {
            oxc_ast::AstKind::Class(class) => Some(class),
            _ => None,
        }
    }

    /// The name to print for this file, relative to where the compiler was
    /// invoked when that is shorter.
    pub fn dep(&self, spec: &str) -> Option<Dep> {
        self.deps.iter().find(|(s, _)| s == spec).map(|(_, d)| *d)
    }

    pub fn display(&self) -> String {
        if let Some(spec) = &self.ambient {
            return format!("ambient module `{spec}` in {}", shortest(&self.path));
        }
        // A file this binary unpacked itself is named by what a program calls
        // it rather than by where the unpacking put it: nothing can be done
        // with `~/.cache/ferrits/runtime/<hash>/lib/temporal/index.ts`, and it
        // is a different path on every machine and after every rebuild.
        if let Ok(rel) = self.path.strip_prefix(crate::runtime_dir()) {
            let rel = rel.to_string_lossy();
            return crate::api::libs::display_name(&rel).unwrap_or_else(|| rel.to_string());
        }
        let cwd = std::env::current_dir().unwrap_or_default();
        match self.path.strip_prefix(&cwd) {
            Ok(p) => p.display().to_string(),
            Err(_) => self.path.display().to_string(),
        }
    }
}

/// The edges cut out of a cycle to give the files an order: each from a file
/// to one it names without reading it as its own body runs.
pub type Cuts = HashSet<(FileId, FileId)>;

pub struct Graph<'a> {
    pub units: Vec<Unit<'a>>,
    /// Dependency-first, which is the order module bodies run in.
    pub order: Vec<FileId>,
    /// Whether an edge had to be cut to get that order, which is to say the
    /// graph has a cycle in it.
    ///
    /// A cycle has no order that puts every file after the ones it reads
    /// declarations from, so the file at the head of one is walked before the
    /// file it imports a function from has been. `infer` collects everything
    /// once quietly first when this is set, and nothing at all when it is not.
    pub cycle: bool,
    /// Every `.wasm` file the program names, in the order they were reached,
    /// which is the order their instantiation runs in.
    pub wasm: Vec<crate::wasm::Instance>,
    /// Every `.node` addon it names, in the order their registration runs in.
    pub addons: Vec<Addon>,
    /// Active resolved native C/C++/asm groups declared via `[native]` in
    /// evaluated packages' `ferrits.toml`, ordered consumer-before-provider.
    pub native_groups: Vec<crate::native_config::ResolvedNativeGroup>,
    /// Maps each loaded native binding `.d.ts` `FileId` to its index in `native_groups`.
    pub native_bindings: HashMap<FileId, usize>,
    /// The file the program starts at, whose top level is `main`'s last.
    pub entry: FileId,
    /// The edges a thread's own order steps over: those cut to break a ring
    /// among the edges a module is evaluated for, which `evaluation_cuts`
    /// finds the way `order` finds its own.
    pub cuts: Cuts,
    /// The files some worker's entry reaches for a value, its own included:
    /// the modules a second thread evaluates.
    ///
    /// Node gives each worker its own instance of every module it imports,
    /// so a binding in one of these is the thread's rather than the
    /// program's, whether or not start-up evaluates the file as well: one
    /// both sides import is two instances, each thread running its top level
    /// and neither seeing what the other wrote. Empty for a program that
    /// starts no worker, which is what makes this cost such a program nothing.
    pub per_thread: std::collections::BTreeSet<FileId>,
    /// `noUncheckedIndexedAccess` as the `tsconfig.json` governing the entry
    /// says, `None` where none does.
    pub no_unchecked_indexed_access: Option<bool>,
    /// Whether some `new Worker(...)` names its file by a value rather than
    /// by one of the two literal spellings, so the file is found while the
    /// program runs, among the ones `worker_table` lists.
    pub workers_by_value: bool,
    /// What `ferrits.toml` said, if the program has one. Read here rather than
    /// in `infer` because the loader is what has the entry's path, and the
    /// file it names is one more thing a compilation depends on.
    pub config: crate::config::Config,
    pub compilation: crate::compilation::Compilation,
    pub timing: Timing,
    /// Per-unit flag indicating that the unit belongs to a dependency package
    /// whose `package.json` explicitly declares `"sideEffects": false` or a
    /// `"sideEffects": [...]` pattern list that does not match this unit's
    /// package-relative path.
    side_effect_free: Vec<bool>,
}

impl<'a> Graph<'a> {
    pub fn evaluator(&self, f: FileId) -> crate::compilation::Eval<'_, 'a> {
        let unit = self.unit(f);
        crate::compilation::Eval { compilation: &self.compilation, file: &unit.path, semantic: &unit.semantic, bindings: &unit.bindings }
    }

    pub fn fold_bool(&self, f: FileId, e: &Expression<'_>) -> Option<bool> {
        self.evaluator(f).boolean(e)
    }

    pub fn unit(&self, f: FileId) -> &Unit<'a> {
        &self.units[f as usize]
    }

    /// Whether `f` is inside a dependency package whose `package.json`
    /// explicitly declares `"sideEffects": false` or a `"sideEffects": [...]`
    /// array with no pattern matching `f`. Returns `false` for the entry file,
    /// user source files in the entry's package, embedded `lib/` files, ambient
    /// declarations, and any package without an explicit `"sideEffects"` field.
    pub fn unit_is_side_effect_free(&self, f: FileId) -> bool {
        self.side_effect_free.get(f as usize).copied().unwrap_or(false)
    }

    /// Every file a `new Worker(...)` names, once each and in a stable order.
    pub fn worker_entries(&self) -> Vec<FileId> {
        let mut out: std::collections::BTreeSet<FileId> = Default::default();
        for u in &self.units {
            for (spec, d) in &u.deps {
                if let (true, Dep::File(f)) = (is_worker_key(u, spec), d) {
                    out.insert(*f);
                }
            }
        }
        out.into_iter().collect()
    }

    /// Every file a `new Worker(...)` could start, under the absolute path a
    /// running program finds it by: what a `file:` URL or a path it computes
    /// comes to. Worklet modules are not among them, a worker never being
    /// started on one.
    pub fn worker_table(&self) -> Vec<(String, FileId)> {
        let mut out: std::collections::BTreeSet<(String, FileId)> = Default::default();
        for u in &self.units {
            for spec in u.worker_specs.values() {
                if let Some(Dep::File(f)) = u.dep(spec) {
                    out.insert((self.units[f as usize].path.to_string_lossy().into_owned(), f));
                }
            }
        }
        out.into_iter().collect()
    }

    /// The files a thread whose first statement is `root`'s evaluates, in the
    /// order it evaluates them: everything `root` reaches for a value over
    /// edges that are not a worker's, each after what it imports, in the
    /// order the imports are written. That is node's order for the thread, and
    /// it is the thread's own: two threads importing the same two modules the
    /// other way round evaluate them the other way round.
    pub fn evaluation_order(&self, root: FileId) -> Vec<FileId> {
        evaluation_order(&self.units, &self.cuts, root)
    }

    /// Every file some thread evaluates. A file outside it is reached only
    /// for its types, `export type { X } from "./client"`, which node erases
    /// before the program runs, so nothing in it can be called.
    /// Whether a file some thread evaluates writes `new String(`, which is
    /// what lets a `string` be an object here. Read off the source, so a
    /// mention in a comment answers yes, and costs only the checks the
    /// answer turns on.
    pub fn makes_string_objects(&self) -> bool {
        self.evaluated().iter().any(|f| self.unit(*f).source.contains("new String("))
    }

    pub fn evaluated(&self) -> HashSet<FileId> {
        let mut out: HashSet<FileId> = self.evaluation_order(self.entry).into_iter().collect();
        out.extend(self.per_thread.iter().copied());
        out
    }

    /// Every file an `audioWorklet.addModule(...)` names, with the key the
    /// running program looks it up by: the literal for the bare spelling,
    /// which the program passes as written, and the file's absolute path for
    /// the `import.meta.url` one, which is what that URL comes to.
    pub fn worklet_modules(&self) -> Vec<(String, FileId)> {
        let mut out: std::collections::BTreeSet<(String, FileId)> = Default::default();
        for u in &self.units {
            for (key, spec) in &u.worklet_specs {
                let Some(f) = u.deps.iter().find_map(|(s, d)| match d {
                    Dep::File(f) if s == spec => Some(*f),
                    _ => None,
                }) else {
                    continue;
                };
                let runtime = match key.strip_prefix('\0') {
                    Some(_) => self.units[f as usize].path.to_string_lossy().into_owned(),
                    None => key.clone(),
                };
                out.insert((runtime, f));
            }
        }
        out.into_iter().collect()
    }

    /// The file `serve({ workers })` in `from` runs on each worker thread,
    /// which is `from` itself.
    pub fn serve_entry(&self, from: FileId) -> Option<FileId> {
        let u = self.unit(from);
        let key = u.worker_specs.get(&worker_key(SELF_ENTRY, true))?;
        u.deps.iter().find_map(|(s, d)| match d {
            Dep::File(f) if s == key => Some(*f),
            _ => None,
        })
    }

    /// The file the `new Worker(...)` written in `from` names.
    pub fn worker_entry(&self, from: FileId, n: &NewExpression<'_>) -> Option<FileId> {
        let u = self.unit(from);
        let (lit, _, relative) = worker_arg_of(n)?;
        let key = u.worker_specs.get(&worker_key(lit, relative))?;
        u.deps.iter().find_map(|(s, d)| match d {
            Dep::File(f) if s == key => Some(*f),
            _ => None,
        })
    }

    /// The source name of a symbol, found by whose numbering it falls in.
    pub fn symbol_name(&self, s: SymbolId) -> &str {
        let i = s.index();
        for u in self.units.iter().rev() {
            if i >= u.sym_base {
                return u.semantic.scoping().symbol_name(SymbolId::from_usize(i - u.sym_base));
            }
        }
        ""
    }
}

/// Node's own modules, so that `import "crypto"` says what is missing rather
/// than that a package could not be found.
// Every name here is one node answers to **bare**, which is not the same list
// as the modules node has. `test`, `sqlite` and `ffi` are each reachable only
// as `node:test`, `node:sqlite` and `node:ffi`: node resolves the bare
// spelling out of `node_modules` and answers `MODULE_NOT_FOUND`, so a bare one
// must fall through to the resolver the way any other package name does. That
// is `api::PREFIX_ONLY`, and claiming a bare name here would take `./sqlite.ts`
// off a program that has one.
const NODE_BUILTINS: &[&str] = &[
    "assert", "async_hooks", "buffer", "child_process", "cluster", "console", "constants",
    "crypto", "dgram", "diagnostics_channel", "dns", "domain", "events", "fs", "http", "http2",
    "https", "inspector", "module", "net", "os", "path", "perf_hooks", "process", "punycode",
    "querystring", "readline", "repl", "stream", "string_decoder", "timers",
    "tls", "trace_events", "tty", "url", "util", "v8", "vm", "wasi", "worker_threads", "zlib",
];

/// Gives `export default <expression>` a name, before anything reads the file.
///
/// A default export is recorded by the name of the thing it exports, because
/// what crosses a module boundary is a binding: `Export::var` is a `SymbolId`
/// and an expression has none. So `export default { s: padStart }` was refused
/// by name, which is two of the four things between this compiler and
/// `dayjs/esm` and is one of the commonest shapes in published ES modules.
///
/// The rewrite is the one the program could have written:
///
/// ```js
/// const <name> = { s: padStart };
/// export default <name>;
/// ```
///
/// Here rather than in a later pass, and this is the whole reason it is cheap:
/// `SemanticBuilder` has not run yet, so it declares a real binding for the
/// name and hands out a real `SymbolId`, and every pass downstream sees an
/// ordinary named default export. Nothing else in the compiler learns a new
/// shape. It is the same move `.json` already makes one level up, where a
/// document becomes `const json = ...; export default json;` as text.
///
/// A function or a class is left alone, and so is an identifier naming one
/// declared in the file: each already names something. An identifier naming
/// a variable is rewritten like any expression, the default export being the
/// value it held at that line.
fn name_default_exports<'a>(program: &mut Program<'a>, alloc: &'a Allocator) {
    use oxc_ast::builder::AstBuilder;
    let ast = AstBuilder::new(alloc);
    // An anonymous `export default function () {}` or `export default class {}`
    // is named `"default"` in ES2015, which is a reserved keyword so it cannot
    // collide with any declared name in the file and matches `fn.name`.
    for stmt in program.body.iter_mut() {
        let Statement::ExportDefaultDeclaration(d) = stmt else { continue };
        match &mut d.declaration {
            ExportDefaultDeclarationKind::FunctionDeclaration(f) if f.id.is_none() => {
                let name = Ident::from_str_in("default", &ast);
                if let BindingPattern::BindingIdentifier(id) =
                    BindingPattern::new_binding_identifier(f.span, name, &ast)
                {
                    f.id = Some(id.unbox());
                }
            }
            ExportDefaultDeclarationKind::ClassDeclaration(c) if c.id.is_none() => {
                let name = Ident::from_str_in("default", &ast);
                if let BindingPattern::BindingIdentifier(id) =
                    BindingPattern::new_binding_identifier(c.span, name, &ast)
                {
                    c.id = Some(id.unbox());
                }
            }
            _ => {}
        }
    }
    // A class or a function declared here is a name already, and a copy of it
    // under another would be a variable holding a constructor rather than the
    // class: `instanceof`, `new` over a generic one and its statics all read
    // the class. A variable is copied, `export default x` being the value `x`
    // held then and not a binding that follows it.
    let mut declared: Vec<&str> = Vec::new();
    for stmt in program.body.iter() {
        let decl = match stmt {
            Statement::ExportDeclaration(e) => Some(&e.declaration),
            other => other.as_declaration(),
        };
        match decl {
            Some(Declaration::ClassDeclaration(c)) => declared.extend(c.id.as_ref().map(|i| i.name.as_str())),
            Some(Declaration::FunctionDeclaration(f)) => declared.extend(f.id.as_ref().map(|i| i.name.as_str())),
            _ => {}
        }
    }
    let unnamed = |d: &ExportDefaultDeclaration<'_>| {
        d.declaration.is_expression()
            && !matches!(&d.declaration, ExportDefaultDeclarationKind::Identifier(i) if declared.contains(&i.name.as_str()))
    };
    let has_expr = program.body.iter().any(|s| {
        matches!(s, Statement::ExportDefaultDeclaration(d) if unnamed(d))
    });
    if !has_expr {
        return;
    }
    let mut out = oxc_allocator::Vec::with_capacity_in(program.body.len() + 1, &ast);
    let mut n = 0usize;
    for stmt in program.body.drain(..) {
        let Statement::ExportDefaultDeclaration(d) = stmt else {
            out.push(stmt);
            continue;
        };
        if !unnamed(&d) {
            out.push(Statement::ExportDefaultDeclaration(d));
            continue;
        }
        let span = d.span;
        let kind = d.unbox().declaration;
        if !kind.is_expression() {
            continue;
        }
        let expr = kind.into_expression();
        // A name no source can collide with by accident, and one that reads as
        // what it is where a diagnostic prints it.
        let text: &'a str = alloc.alloc_str(&format!("default#{n}"));
        let name = Ident::from_str_in(text, &ast);
        n += 1;
        let target = BindingPattern::new_binding_identifier(span, name, &ast);
        let declarator =
            VariableDeclarator::new(span, target, None, Some(expr), false, &ast);
        let mut one = oxc_allocator::Vec::with_capacity_in(1, &ast);
        one.push(declarator);
        out.push(Statement::new_variable_declaration(
            span,
            VariableDeclarationKind::Const,
            one,
            false,
            &ast,
        ));
        let read = Expression::new_identifier(span, name, &ast);
        out.push(Statement::new_export_default_declaration(span, read.into(), &ast));
    }
    program.body = out;
}

/// A file's name with every extension taken off, so that `index.js` and
/// `index.d.ts` are the same name and `router.js` and `index.d.ts` are not.
fn stem(p: &Path) -> String {
    let name = p.file_name().unwrap_or_default().to_string_lossy();
    name.split('.').next().unwrap_or_default().to_string()
}

/// Whether a path is a declaration file, which decides whether TypeScript's
/// own resolution is the right question to ask from it.
fn declaration_file(p: &Path) -> bool {
    let name = p.file_name().unwrap_or_default().to_string_lossy();
    name.ends_with(".d.ts") || name.ends_with(".d.mts") || name.ends_with(".d.cts")
}

/// Extensions this compiler will read as source.
const SOURCE_EXTS: &[&str] = &["ts", "tsx", "mts", "cts", "js", "jsx", "mjs", "cjs"];

/// The one extension that is a module and is not source. A `.wasm` file is
/// parsed by `src/wasm/` and compiled to functions of its own; everything else
/// that is not source is still refused rather than guessed at, which is what
/// the comment on `as_file` about `./data.json` is.
const WASM_EXT: &str = "wasm";

/// A compiled Node-API addon, which is a shared object under another name.
const NODE_EXT: &str = "node";

/// The other one, which is data rather than a module. `src/api/` is the node
/// surface and this is not part of it: a `.json` import is read here, at
/// compile time, and never reaches a parser at run time.
const JSON_EXT: &str = "json";

/// What a `.json` file's text is wrapped in to make it a module. One line and
/// no newline, so every line but the first keeps its number.
const JSON_PREFIX: &str = "const json = ";

/// The global type packages a `tsconfig.json` asks for, as declaration entries.
///
/// `types` in `compilerOptions` names packages whose declarations are in scope
/// everywhere, without an import. That is how a program reaches `@types/jest`'s
/// `describe`, or its own ambient declarations, and nothing else brings them
/// in: they are declared rather than exported, so no specifier names them.
///
/// Only where `types` is written. TypeScript's default is every package under
/// `typeRoots`, which for a real `node_modules` is hundreds of declaration
/// files on every compile and a flood of refusals for surfaces nothing asked
/// about. Reading only the explicit list narrows that, and a narrowing here
/// costs a name that stays unknown, which is a refusal rather than a wrong
/// answer.
///
/// The file is parsed as a JavaScript object literal, which is how a `.json`
/// import is read here too, and it is what makes this tolerate the comments
/// and trailing commas a `tsconfig.json` is allowed to have.
/// The type packages this compiler is the implementation of.
///
/// `@types/node` describes node's surface to `tsc`. This compiler *is* that
/// surface: `crates/ferrits/src/api/` is one table holding every module, global
/// and member, and `dep` answers a `node:` specifier from it before it looks
/// at any declaration at all. The package therefore describes something
/// already described, and loading it adds a second description that can only
/// disagree with the first.
///
/// Disagreeing is what it did. Its `index.d.ts` is 85 `/// <reference />`
/// files, and checking them is where every refusal about `undici-types`,
/// `Buffer`'s alias spellings, node's web globals and `class Stream extends
/// EventEmitter` came from: declarations of surfaces this compiler either
/// holds under its own name or has not built, in files no program imports
/// from. Effect's corpus went from 122 refusals to 89 when they stopped being
/// read, all 33 of them in packages it never names, and not one name went
/// unresolved for want of them.
///
/// A program wanting a type only the package has names it, and is told the
/// name is unknown, which is this compiler's answer everywhere else.
fn own_types_package(name: &str) -> bool {
    name == "node"
}

/// What the `tsconfig.json` governing a program says that this compiler reads:
/// the type packages it names, and whether an indexed read may be absent.
struct TsConfig {
    types: Vec<PathBuf>,
    /// `noUncheckedIndexedAccess`, `false` where the file leaves it out as
    /// `tsc` defaults it; `None` where no `tsconfig.json` governs the entry.
    no_unchecked_indexed_access: Option<bool>,
}

fn tsconfig(entry: &Path) -> TsConfig {
    let mut no_unchecked: Option<bool> = None;
    let types = tsconfig_types(entry, &mut no_unchecked);
    TsConfig { types, no_unchecked_indexed_access: no_unchecked }
}

fn tsconfig_types(entry: &Path, no_unchecked: &mut Option<bool>) -> Vec<PathBuf> {
    let mut dir = entry.parent();
    let mut found = None;
    while let Some(d) = dir {
        let c = d.join("tsconfig.json");
        if c.is_file() {
            found = Some(c);
            break;
        }
        dir = d.parent();
    }
    let Some(config) = found else { return Vec::new() };
    let mut unchecked_set: Option<bool> = None;
    let mut names: Vec<String> = Vec::new();
    let mut roots: Vec<PathBuf> = Vec::new();
    let mut at = Some(config.clone());
    // `extends` is a chain and a bounded one, so a config that extends itself
    // stops rather than spinning.
    for _ in 0..8 {
        let Some(path) = at.take() else { break };
        let Ok(text) = std::fs::read_to_string(&path) else { break };
        let Some(base) = path.parent() else { break };
        let alloc = Allocator::default();
        let wrapped = format!("{JSON_PREFIX}{text}\n;\n");
        let parsed = Parser::new(&alloc, &wrapped, SourceType::ts()).parse();
        let Some(obj) = json_object(&parsed.program) else { break };
        if let Some(opts) = json_field(obj, "compilerOptions").and_then(json_as_object) {
            if unchecked_set.is_none()
                && let Some(Expression::BooleanLiteral(b)) = json_field(opts, "noUncheckedIndexedAccess")
            {
                unchecked_set = Some(b.value);
            }
            if names.is_empty() {
                names = json_strings(opts, "types");
            }
            if roots.is_empty() {
                roots = json_strings(opts, "typeRoots")
                    .iter()
                    .map(|r| base.join(r))
                    .collect();
            }
        }
        at = json_field(obj, "extends").and_then(json_as_str).map(|e| {
            if e.starts_with('.') {
                base.join(e)
            } else {
                base.join("node_modules").join(e)
            }
        });
    }
    *no_unchecked = Some(unchecked_set.unwrap_or(false));
    if names.is_empty() {
        return Vec::new();
    }
    if roots.is_empty() {
        let mut d = config.parent();
        while let Some(at) = d {
            roots.push(at.join("node_modules").join("@types"));
            d = at.parent();
        }
    }
    let mut out = Vec::new();
    for name in &names {
        if own_types_package(name) {
            continue;
        }
        for root in &roots {
            let pkg = root.join(name);
            let entry = declaration_entry(&pkg);
            if let Some(e) = entry {
                out.push(e);
                break;
            }
        }
    }
    out
}

/// The marker napi-rs writes at the top of everything it generates.
///
/// It is the one reliable statement of provenance these packages carry, and
/// two decisions rest on it: that a `.js` is a loader to be read rather than
/// code to be compiled, and that a `.d.ts` describes the addon rather than a
/// library over it. `@swc/core` is why the second matters. Its `index.d.ts` is
/// the library's surface and its `binding.d.ts` is the addon's, and pairing the
/// addon with the first would give a program a signature its implementation
/// does not have.
const NAPI_GENERATED: &str = "auto-generated by NAPI-RS";

/// Whether a file is one napi-rs wrote. The marker is in the first few lines
/// of every one, so only those are read.
fn napi_generated(path: &Path) -> bool {
    let Ok(f) = std::fs::File::open(path) else { return false };
    use std::io::Read as _;
    let mut head = [0u8; 512];
    let n = f.take(512).read(&mut head).unwrap_or(0);
    String::from_utf8_lossy(&head[..n]).contains(NAPI_GENERATED)
}

/// The directory of the package a file belongs to, which is the nearest
/// ancestor holding a `package.json`.
fn package_root(file: &Path) -> Option<PathBuf> {
    let mut at = file.parent()?;
    loop {
        if at.join("package.json").is_file() {
            return Some(at.to_path_buf());
        }
        at = at.parent()?;
    }
}

/// `napi.packageName` (or the package's own name) and `napi.binaryName`.
///
/// The family is what the platform packages are named after: `@swc/core`
/// installs `@swc/core-linux-x64-gnu`, and `oxc-parser` installs
/// `@oxc-parser/binding-linux-x64-gnu` because its block says so.
fn napi_block(pkg: &Path) -> Option<(String, String)> {
    let text = std::fs::read_to_string(pkg.join("package.json")).ok()?;
    let alloc = Allocator::default();
    let wrapped = format!("{JSON_PREFIX}{text}\n;\n");
    let parsed = Parser::new(&alloc, &wrapped, SourceType::ts()).parse();
    let obj = json_object(&parsed.program)?;
    let Some(Expression::ObjectExpression(napi)) = json_field(obj, "napi") else {
        return None;
    };
    let binary = json_field(napi, "binaryName").and_then(json_as_str)?.to_string();
    let family = json_field(napi, "packageName")
        .and_then(json_as_str)
        .or_else(|| json_field(obj, "name").and_then(json_as_str))?
        .to_string();
    Some((family, binary))
}

/// What napi-rs calls this target, which is the suffix on every platform
/// package and on the `.node` file inside it.
///
/// node's own `platform` and `arch`, plus the C library on Linux, which is the
/// one place two builds of the same architecture are not interchangeable. It is
/// the host's rather than a `--target`'s: an addon is a compiled object and
/// cross-compiling a program that links one would need that platform's copy,
/// which is a question `NEXT-NAPI.md` leaves open.
fn napi_suffix() -> String {
    let os = if cfg!(target_os = "macos") {
        "darwin"
    } else if cfg!(target_os = "windows") {
        "win32"
    } else {
        "linux"
    };
    let arch = if cfg!(target_arch = "x86_64") {
        "x64"
    } else if cfg!(target_arch = "aarch64") {
        "arm64"
    } else if cfg!(target_arch = "arm") {
        "arm"
    } else {
        "x64"
    };
    if cfg!(target_os = "linux") {
        // The addon this program links has to be built against the C library
        // this program links, and nothing about the file names says which.
        // `ldd --version` is what napi-rs's own loader asks, one way or
        // another, and a musl host answers "musl libc".
        let musl = std::process::Command::new("ldd")
            .arg("--version")
            .output()
            .map(|o| {
                let all = format!(
                    "{}{}",
                    String::from_utf8_lossy(&o.stdout),
                    String::from_utf8_lossy(&o.stderr)
                );
                all.contains("musl")
            })
            .unwrap_or(false);
        let abi = if musl { "musl" } else { "gnu" };
        if arch == "arm" {
            return format!("{os}-{arch}-{abi}eabihf");
        }
        return format!("{os}-{arch}-{abi}");
    }
    if os == "win32" {
        return format!("{os}-{arch}-msvc");
    }
    format!("{os}-{arch}")
}

/// The generated declarations for a napi-rs loader.
///
/// In the order a package is likely to have written them, and every candidate
/// has to carry the marker: `@rspack/binding` ships a hand-written
/// `binding.d.ts` that re-exports the generated `napi-binding.d.ts`, and it is
/// the generated one this wants.
fn napi_declarations(loader: &Path) -> Option<PathBuf> {
    let dir = loader.parent()?;
    let stem = loader.file_stem()?.to_string_lossy().to_string();
    let mut tried = vec![dir.join(format!("{stem}.d.ts")), dir.join("index.d.ts")];
    // Anything else beside it, so a package that named the generated file
    // something of its own is still found. Sorted, so two runs agree.
    if let Ok(entries) = std::fs::read_dir(dir) {
        let mut rest: Vec<PathBuf> = entries
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .filter(|p| p.to_string_lossy().ends_with(".d.ts") && !tried.contains(p))
            .collect();
        rest.sort();
        tried.extend(rest);
    }
    tried.into_iter().find(|p| p.is_file() && napi_generated(p))
}

/// A package's own name, out of its manifest.
fn package_name(pkg: &Path) -> Option<String> {
    let text = std::fs::read_to_string(pkg.join("package.json")).ok()?;
    let alloc = Allocator::default();
    let wrapped = format!("{JSON_PREFIX}{text}\n;\n");
    let parsed = Parser::new(&alloc, &wrapped, SourceType::ts()).parse();
    let obj = json_object(&parsed.program)?;
    Some(json_field(obj, "name").and_then(json_as_str)?.to_string())
}

/// The family a platform package belongs to, which is its own name with the
/// platform suffix taken off.
///
/// `@swc/core-linux-x64-gnu` is `@swc/core`. napi-rs publishes the binary
/// alone in these, so a `.node` named by its path has nothing beside it and
/// its surface is one package away.
fn napi_family(pkg: &Path) -> Option<String> {
    let name = package_name(pkg)?;
    Some(name.strip_suffix(&format!("-{}", napi_suffix()))?.to_string())
}

/// The declaration entry of a type package of this name, from the `@types`
/// directories above a file that named it.
///
/// The same walk `tsconfig_types` does for `types`, so a package named both
/// ways is one file and one `FileId` rather than two trees of the same
/// declarations disagreeing about what they declare.
fn types_package(from: &Path, name: &str) -> Option<PathBuf> {
    let mut dir = from.parent();
    while let Some(at) = dir {
        let pkg = at.join("node_modules").join("@types").join(name);
        if pkg.is_dir()
            && let Some(entry) = declaration_entry(&pkg)
        {
            return Some(entry);
        }
        dir = at.parent();
    }
    None
}

/// A type package's declaration entry: what its manifest says, or `index.d.ts`.
fn declaration_entry(pkg: &Path) -> Option<PathBuf> {
    let manifest = pkg.join("package.json");
    if let Ok(text) = std::fs::read_to_string(&manifest) {
        let alloc = Allocator::default();
        let wrapped = format!("{JSON_PREFIX}{text}\n;\n");
        let parsed = Parser::new(&alloc, &wrapped, SourceType::ts()).parse();
        if let Some(obj) = json_object(&parsed.program) {
            for key in ["types", "typings"] {
                if let Some(rel) = json_field(obj, key).and_then(json_as_str) {
                    let at = pkg.join(rel);
                    if at.is_file() {
                        return Some(at);
                    }
                }
            }
        }
    }
    let at = pkg.join("index.d.ts");
    at.is_file().then_some(at)
}

fn json_object<'p>(program: &'p Program<'p>) -> Option<&'p ObjectExpression<'p>> {
    let Statement::VariableDeclaration(v) = program.body.first()? else { return None };
    match v.declarations.first()?.init.as_ref()? {
        Expression::ObjectExpression(o) => Some(o),
        _ => None,
    }
}

fn json_field<'p>(o: &'p ObjectExpression<'p>, name: &str) -> Option<&'p Expression<'p>> {
    o.properties.iter().find_map(|p| {
        let ObjectPropertyKind::ObjectProperty(prop) = p else { return None };
        (json_key(&prop.key).as_deref() == Some(name)).then_some(&prop.value)
    })
}

/// A JSON key, which is a string literal or a bare name once the text has been
/// read as a JavaScript object literal.
fn json_key(k: &PropertyKey<'_>) -> Option<String> {
    match k {
        PropertyKey::StaticIdentifier(id) => Some(id.name.as_str().to_string()),
        PropertyKey::StringLiteral(s) => Some(s.value.as_str().to_string()),
        _ => None,
    }
}

fn json_as_object<'p>(e: &'p Expression<'p>) -> Option<&'p ObjectExpression<'p>> {
    match e {
        Expression::ObjectExpression(o) => Some(o),
        _ => None,
    }
}

fn json_as_str<'p>(e: &'p Expression<'p>) -> Option<&'p str> {
    match e {
        Expression::StringLiteral(s) => Some(s.value.as_str()),
        _ => None,
    }
}

fn json_strings(o: &ObjectExpression<'_>, name: &str) -> Vec<String> {
    let Some(Expression::ArrayExpression(a)) = json_field(o, name) else { return Vec::new() };
    a.elements
        .iter()
        .filter_map(|e| match e.as_expression() {
            Some(Expression::StringLiteral(s)) => Some(s.value.as_str().to_string()),
            _ => None,
        })
        .collect()
}

/// A package name rather than a path or a builtin, which is the only kind of
/// specifier a package manager could do anything about.
fn bare_specifier(spec: &str) -> bool {
    !spec.starts_with('.')
        && !spec.starts_with('/')
        && !spec.contains(':')
        && !spec.is_empty()
}

/// The nearest directory at or above this file with a `package.json`, which is
/// the project a package manager would be run in.
fn project_root(from: &Path) -> Option<PathBuf> {
    let mut at = from.parent();
    while let Some(d) = at {
        if d.join("package.json").is_file() {
            return Some(d.to_path_buf());
        }
        at = d.parent();
    }
    None
}

/// Which package manager made this `node_modules`, by the lockfile it left.
///
/// The lockfile rather than a preference, because a tree installed by one and
/// topped up by another is a tree with two hoisting rules in it. With none,
/// the first of them on `PATH`, which is what a project with no lockfile yet
/// is about to have.
fn package_manager(root: &Path) -> Option<(String, Option<&'static str>)> {
    for (lock, pm) in [
        ("bun.lock", "bun"),
        ("bun.lockb", "bun"),
        ("pnpm-lock.yaml", "pnpm"),
        ("yarn.lock", "yarn"),
        ("package-lock.json", "npm"),
    ] {
        if root.join(lock).is_file() {
            return Some((pm.to_string(), Some(lock)));
        }
    }
    for pm in ["bun", "pnpm", "npm"] {
        if on_path(pm) {
            return Some((pm.to_string(), None));
        }
    }
    None
}

fn on_path(cmd: &str) -> bool {
    let Some(path) = std::env::var_os("PATH") else { return false };
    std::env::split_paths(&path).any(|d| d.join(cmd).is_file())
}

/// The resolver, built once for a whole load.
///
/// Once, because it carries a cache of what it has asked the filesystem, and a
/// resolver per specifier measured ten times slower than doing it by hand
/// where one for the graph measured twice as fast.
///
/// The conditions are deliberately short. `exports` is an ordered object and
/// the package decides which of its keys wins, so naming more conditions here
/// means claiming to be more things, not preferring them more strongly.
/// `types` is not among them: the type half of a specifier goes through
/// `resolve_dts`, which is TypeScript's own algorithm, and asking for `types`
/// here is what made a declaration arrive where the implementation belonged.
pub fn resolver(browser: bool) -> oxc_resolver::Resolver {
    oxc_resolver::Resolver::new(oxc_resolver::ResolveOptions {
        // The declaration spellings come last, so a file with code in it wins
        // over one that only describes code. `import type { P } from "./p"`
        // where only `p.d.ts` exists still resolves, which is the whole reason
        // they are here; taking one ahead of a `.js` beside it is the bug that
        // made a JavaScript package impossible to call into.
        extensions: SOURCE_EXTS
            .iter()
            .map(|e| format!(".{e}"))
            .chain([".d.ts".into(), ".d.mts".into(), ".d.cts".into()])
            .collect(),
        // `./m.js` means the `./m.ts` it was compiled from, which is what
        // `moduleResolution: nodenext` does and what a published package is
        // written against. The `.js` before the `.d.ts` is the same ordering
        // rule: the implementation, then the description of one.
        extension_alias: vec![
            (
                ".js".into(),
                vec![".ts".into(), ".tsx".into(), ".js".into(), ".d.ts".into()],
            ),
            (".mjs".into(), vec![".mts".into(), ".mjs".into(), ".d.mts".into()]),
            (".cjs".into(), vec![".cts".into(), ".cjs".into(), ".d.cts".into()]),
        ],
        // `source` first, in both, and it is the only one here that is not
        // about which runtime this is.
        //
        // A package that ships its TypeScript alongside its build can say so,
        // and then this compiles the source rather than the `dist`. That is
        // worth more here than to a bundler: `tsc` erases annotations into the
        // `.js` and re-declares only exports into the `.d.ts`, so a published
        // build has types for about a quarter of its functions and none for
        // its internals, where the source has them for everything.
        //
        // It is the name Parcel uses, as a top-level field and as a condition,
        // rather than one invented here. Nothing in a 132-package sample sets
        // it, so this buys nothing today and costs nothing either: a package
        // without the key resolves exactly as before. It is here so that a
        // package that wants to be compiled can opt in, and `clap-ts` is the
        // first that does.
        main_fields: vec!["source".into(), "module".into(), "main".into()],
        // No bundler condition here, and no dead ESM entry field above.
        // Inside an `exports` map node's answer is defined and the map is an
        // ordered object whose first active key wins, so naming `module` would
        // take a file node does not for a package listing both. Outside one,
        // `esnext` and `jsnext:main` are what the intent was spelled before
        // `module` settled: no package in a 127-package sample sets either,
        // and one still carrying a 2016 field is evidence its ESM build is
        // stale rather than that it has one. Preferring a stale build compiles
        // different code quietly, where the CommonJS beside it is refused by
        // name for a `require` this cannot resolve, and a refusal is the
        // better of the two.
        // `ferrits` first: a package may keep an entry written for this
        // compiler beside the one it publishes for node, and this is the one
        // name that says which compiler this is. A package that does not
        // write it resolves exactly as before.
        condition_names: vec![
            "ferrits".into(),
            "source".into(),
            "import".into(),
            if browser { "browser" } else { "node" }.into(),
            "default".into(),
        ],
        // The project's own `node_modules`, walked upward as node does, and
        // then the packages this binary carries: `lib/` in the unpacked tree
        // is laid out the way `node_modules` is, so `@ferrits/tui` installed
        // by the project wins over the embedded copy by the ordinary rule,
        // and a program that installed nothing gets the embedded one.
        modules: vec![
            "node_modules".into(),
            crate::api::libs::embedded_root().to_string_lossy().into_owned(),
        ],
        tsconfig: Some(oxc_resolver::TsconfigDiscovery::Auto),
        ..oxc_resolver::ResolveOptions::default()
    })
}

/// The same resolver asking for the other half of the pair.
///
/// `resolve_dts` walks `condition_names` for an `exports` map exactly as
/// `resolve_file` does, so a resolver configured to find code finds code with
/// both calls: `{"types": "./dist/types/index.d.ts", "import":
/// "./dist/index.js"}` answered the `.js` twice and the declaration was never
/// paired with anything. The crate's own documentation says `"types"` is
/// always added there and no code adds it; the string appears once in the
/// crate, in that sentence.
///
/// Two resolvers rather than one list with `types` in it, because the two
/// calls want opposite answers from the same object, and a single list that
/// prefers `types` is what made a declaration arrive where the implementation
/// belonged. The cache is shared, so this costs a struct and no filesystem
/// work.
fn dts_resolver(code: &oxc_resolver::Resolver) -> oxc_resolver::Resolver {
    code.clone_with_options(oxc_resolver::ResolveOptions {
        extensions: SOURCE_EXTS
            .iter()
            .map(|e| format!(".{e}"))
            .chain([".d.ts".into(), ".d.mts".into(), ".d.cts".into()])
            .collect(),
        extension_alias: vec![
            (".js".into(), vec![".d.ts".into(), ".ts".into(), ".tsx".into(), ".js".into()]),
            (".mjs".into(), vec![".d.mts".into(), ".d.ts".into(), ".mts".into(), ".ts".into(), ".mjs".into()]),
            (".cjs".into(), vec![".d.cts".into(), ".d.ts".into(), ".cts".into(), ".ts".into(), ".cjs".into()]),
        ],
        main_fields: vec!["source".into(), "types".into(), "typings".into(), "module".into()],
        condition_names: std::iter::once("types".into()).chain(code.options().condition_names.iter().filter(|s| s.as_str() != "types").cloned()).collect(),
        tsconfig: Some(oxc_resolver::TsconfigDiscovery::Auto),
        ..oxc_resolver::ResolveOptions::default()
    })
}

/// Reads the entry file and everything it reaches. The graph comes back even
/// when something failed, because the errors name files and the caller needs
/// their text to print a line under each one.
pub fn load<'a>(entry: &Path, alloc: &'a Allocator, opts: &crate::options::Options) -> (Graph<'a>, Vec<Error>) {
    let entry = absolute(entry);
    let (config, said) = crate::config::Config::find(&absolute(opts.project_entry.as_deref().unwrap_or(&entry)));
    let target = crate::target::Description::resolve(opts.target.as_deref()).unwrap_or_else(|e| crate::fail(&e));
    let code = resolver(target.layout.browser);
    let dts = dts_resolver(&code);
    let mut l = Loader {
        alloc,
        project_entry: absolute(opts.project_entry.as_deref().unwrap_or(&entry)),
        units: Vec::new(),
        by_path: HashMap::default(),
        wasm: Vec::new(),
        by_wasm: HashMap::default(),
        addons: Vec::new(),
        by_napi: HashMap::default(),
        errors: Vec::new(),
        // Node id 0 belongs to no file. A node the semantic builder never
        // reached keeps it, and a lookup with it finds nothing, which is what
        // an unvisited node did before there was more than one file.
        node_base: 1,
        sym_base: 0,
        timing: Timing::default(),
        installed: opts.read_only,
        resolver: code,
        dts,
        dts_roots: Vec::new(),
        ambient: HashMap::default(),
        ambient_units: HashMap::default(),
        pending_references: Vec::new(),
        entry: None,
        demanded: Vec::new(),
        scanned: Vec::new(),
        demand_queued: Vec::new(),
        has_reexports: Vec::new(),
        reexports: Vec::new(),
        demand_worklist: Vec::new(),
        dep_ranks: Vec::new(),
        needs_dep_sort: Vec::new(),
        dir_pkg_root: HashMap::default(),
        pkg_side_effects: HashMap::default(),
        reached_as_value: Vec::new(),
        value_upgrade_worklist: Vec::new(),
        value_upgrade_queued: Vec::new(),
        deferred_value: Vec::new(),
    };

    let metadata = l.resolver.clone_with_options(oxc_resolver::ResolveOptions {
        exports_fields: Vec::new(),
        ..l.resolver.options().clone()
    });
    let mut compilation = crate::compilation::Compilation::resolve(target, opts, &config, &absolute(opts.project_entry.as_deref().unwrap_or(&entry)), |file, spec| {
        let manifest = format!("{spec}/package.json");
        let mut resolved = metadata.resolve_file(file, &manifest);
        if resolved.is_err() && l.install_once(file) {
            metadata.clear_cache();
            resolved = metadata.resolve_file(file, &manifest);
        }
        let resolution = resolved.map_err(|e| format!("cannot resolve dependency `{spec}` from {}: {e}", file.display()))?;
        resolution.path().parent().map(Path::to_path_buf).ok_or_else(|| format!("dependency `{spec}` has no package directory"))
    }).unwrap_or_else(|e| crate::fail(&e));

    // What this compiler was told about the program, which is a file of this
    // project's own rather than a key in `tsconfig.json`; `src/config.rs` says
    // why. Read before the entry so that a config error is the first thing a
    // program hears, and so that the graph carries it whichever way the load
    // goes.
    // The global type packages before the entry, so that what they declare is
    // in scope for every file: `declare_types` files a global script's names
    // as it reads it, and the order a unit is added in is the order that runs.
    let ts = tsconfig(&entry);
    for t in &ts.types {
        if let Some(f) = l.add(t, None) {
            l.add_demand(f, &Demand::All);
        }
    }
    // Against the entry, at its first character, because a `ferrits.toml` is not
    // a unit and has no `FileId` of its own. The message carries the file and
    // the key it is about, which is where a reader has to look anyway.
    let entry_id = l.units.len() as FileId;
    for msg in said {
        l.errors.push(Error::new(entry_id, Span::new(0, 0), msg));
    }
    // The same file once it is a unit, which is where start-up's own walk
    // begins. `entry_id` above is what that id *will* be and is needed before
    // the unit exists; this is the unit itself.
    let entry_file = l.add(&entry, None);
    let Some(entry_unit) = entry_file else {
        return (
            Graph {
                units: l.units,
                order: Vec::new(),
                cycle: false,
                wasm: l.wasm,
                addons: l.addons,
                native_groups: Vec::new(),
                native_bindings: HashMap::default(),
                entry: 0,
                cuts: Default::default(),
                per_thread: Default::default(),
                no_unchecked_indexed_access: ts.no_unchecked_indexed_access,
                workers_by_value: false,
                config,
                compilation,
                timing: l.timing,
                side_effect_free: Vec::new(),
            },
            l.errors,
        );
    };
    l.entry = Some(entry_unit);
    l.mark_value_reached(entry_unit);
    l.add_demand(entry_unit, &Demand::All);

    let mut next = 0;
    // The files a `new URL("./w.ts", import.meta.url)` names, which are what a
    // worker started with a value may run. They are loaded only where some
    // `new Worker` is handed a value, which is not known until the last file
    // is scanned, so they are filed where the walk would otherwise end and it
    // carries on over what they bring.
    let mut candidates: Vec<(FileId, String, Span, bool)> = Vec::new();
    let mut workers_by_value = false;
    while next < l.units.len() || !l.demand_worklist.is_empty() || !l.value_upgrade_worklist.is_empty() {
        l.resolve_references();
        if next < l.units.len() {
            let id = next as FileId;
            next += 1;
            l.scanned[id as usize] = true;
            let defer_value = !l.units[id as usize].declaration
                && l.units[id as usize].ambient.is_none()
                && !l.reached_as_value[id as usize];
            let t = Instant::now();
            let scan = {
                let u = &l.units[id as usize];
                specifiers(u, &compilation, id, &mut l.errors)
            };
            for (spec, name) in &scan.type_imports {
                let Some(module) = builtin(spec) else { continue };
                if crate::api::module_export(module, name).is_some() { continue; }
                let key = builtin_types_key(module);
                if l.units[id as usize].dep(&key).is_some() { continue; }
                let canonical = format!("node:{module}");
                let declaration = if l.ambient.contains_key(&canonical) { canonical } else { spec.clone() };
                if let Some(view) = l.ambient_unit(&declaration) {
                    l.units[id as usize].deps.push((key, Dep::File(view)));
                }
            }
            let specs = scan.specs;
            let spec_demands = scan.spec_demands;
            let type_spec_demands = scan.type_spec_demands;
            let reexports = scan.reexports;
            if defer_value {
                for name in &scan.type_globals {
                    let key = crate::api::global_library_key(name);
                    if l.units[id as usize].dep(&key).is_some() {
                        continue;
                    }
                    let Some(rel) = crate::api::libs::global_source_in(name, l.units[id as usize].worklet) else { continue };
                    if rel == "lib/global/dom_compat.ts" && !l.units[id as usize].program.source_type.is_javascript() {
                        continue;
                    }
                    let path = crate::runtime_dir().join(rel);
                    if let Some(f) = l.add(&path, None) {
                        l.add_demand(f, &Demand::All);
                        l.units[id as usize].deps.push((key.clone(), Dep::File(f)));
                        l.units[id as usize].type_deps.insert(key);
                    }
                }
                l.timing.scan += t.elapsed();
                l.timing.specifiers += specs.len() + reexports.len();
                let mut deferred_specs = Vec::new();
                for (spec, span, pos) in specs {
                    if let Some(type_demand) = type_spec_demands.get(&spec) {
                        l.dep_ranks[id as usize].entry(spec.clone()).or_insert(1 + pos);
                        l.attach_spec(
                            id,
                            AttachEdge { spec: spec.clone(), span, need_value: false, need_body: false },
                            type_demand,
                            &compilation,
                        );
                        if scan.values.contains(&spec) {
                            deferred_specs.push((spec, span, pos));
                        }
                    } else {
                        deferred_specs.push((spec, span, pos));
                    }
                }
                l.deferred_value[id as usize] = Some(DeferredValueScan {
                    specs: deferred_specs,
                    spec_demands,
                    values: scan.values,
                    body: scan.body,
                    globals: scan.globals,
                    members: scan.members,
                    workers: scan.workers,
                    worklets: scan.worklets,
                    direct: scan.direct,
                    candidates: scan.candidates,
                    by_value: scan.by_value,
                });
                if !reexports.is_empty() {
                    l.has_reexports[id as usize] = true;
                    l.reexports[id as usize] = reexports;
                    l.process_reexports(id, &compilation);
                }
            } else {
                workers_by_value |= scan.by_value;
                candidates.extend(scan.candidates.into_iter().map(|(lit, span, relative)| (id, lit, span, relative)));
                let direct = scan.direct;
                l.units[id as usize].value_deps = scan.values;
                l.units[id as usize].body_deps = scan.body;
                l.units[id as usize].worker_specs = scan.workers;
                l.units[id as usize].worklet_specs = scan.worklets;
                let mut globals: Vec<_> = scan.globals.into_iter().collect();
                for g in scan.members {
                    if !globals.contains(&g) {
                        globals.push(g);
                    }
                }
                // The `lib/` modules this file reaches by naming a global rather than
                // by importing one, and the ones it reaches by naming a *member* the
                // library defines on a surface the table laid out. Each is added here
                // rather than as a specifier because it is not one: no program can
                // write the key these are filed under, and the only ways to the
                // module are the global's name and one of those members'.
                //
                // The body runs, so it is an ordering constraint like any import, and
                // it is added before the written specifiers are walked so that the
                // module is in place by the time anything asks for it.
                for name in globals {
                    let key = crate::api::global_library_key(name);
                    if l.units[id as usize].dep(&key).is_some() {
                        continue;
                    }
                    let Some(rel) = crate::api::libs::global_source_in(name, l.units[id as usize].worklet) else { continue };
                    if rel == "lib/global/dom_compat.ts" && !l.units[id as usize].program.source_type.is_javascript() {
                        continue;
                    }
                    let path = crate::runtime_dir().join(rel);
                    if let Some(f) = l.add(&path, None) {
                        l.mark_value_reached(f);
                        l.add_demand(f, &Demand::All);
                        l.units[id as usize].deps.push((key.clone(), Dep::File(f)));
                        l.units[id as usize].value_deps.insert(key.clone());
                        l.units[id as usize].body_deps.insert(key);
                    }
                }
                l.timing.scan += t.elapsed();
                l.timing.specifiers += specs.len() + reexports.len();
                for (spec, span, pos) in specs {
                    l.dep_ranks[id as usize].entry(spec.clone()).or_insert(1 + pos);
                    let demand = spec_demands.get(&spec).cloned().unwrap_or(Demand::All);
                    let need_value = l.units[id as usize].value_deps.contains(&spec);
                    let need_body = l.units[id as usize].body_deps.contains(&spec);
                    l.attach_spec(
                        id,
                        AttachEdge { spec, span, need_value, need_body },
                        &demand,
                        &compilation,
                    );
                }
                if !reexports.is_empty() {
                    l.has_reexports[id as usize] = true;
                    l.reexports[id as usize] = reexports;
                    l.process_reexports(id, &compilation);
                }
                for (lit, span, relative) in direct {
                    l.entry_candidate(&compilation, id, &lit, relative, span);
                }
            }
        } else if let Some(id) = l.value_upgrade_worklist.pop() {
            l.value_upgrade_queued[id as usize] = false;
            l.upgrade_to_value(id, &compilation, &mut workers_by_value, &mut candidates);
        } else if let Some(id) = l.demand_worklist.pop() {
            l.demand_queued[id as usize] = false;
            l.process_reexports(id, &compilation);
        }
        if next == l.units.len()
            && l.demand_worklist.is_empty()
            && l.value_upgrade_worklist.is_empty()
            && workers_by_value
        {
            for (from, lit, span, relative) in std::mem::take(&mut candidates) {
                l.entry_candidate(&compilation, from, &lit, relative, span);
            }
        }
    }
    for (idx, needs_sort) in l.needs_dep_sort.iter().enumerate() {
        if !*needs_sort {
            continue;
        }
        let ranks = &l.dep_ranks[idx];
        l.units[idx].deps.sort_by_key(|(spec, _)| {
            if let Some(&r) = ranks.get(spec) {
                r
            } else if spec.starts_with(ENTRY_EDGE) {
                usize::MAX
            } else if spec.starts_with('\0') {
                0
            } else {
                usize::MAX - 1
            }
        });
    }

    if !l.errors.is_empty() {
        return (
            Graph {
                units: l.units,
                order: Vec::new(),
                cycle: false,
                wasm: l.wasm,
                addons: l.addons,
                native_groups: Vec::new(),
                native_bindings: HashMap::default(),
                entry: 0,
                cuts: Default::default(),
                per_thread: Default::default(),
                no_unchecked_indexed_access: ts.no_unchecked_indexed_access,
                workers_by_value: false,
                config,
                compilation,
                timing: l.timing,
                side_effect_free: Vec::new(),
            },
            l.errors,
        );
    }
    let t = Instant::now();
    let sorted = order(&l.units);
    l.timing.order = t.elapsed();
    let entry = entry_unit;
    // A module with an import bound to a source file is instantiated at the
    // head of the earliest file that imports it, so that every file its
    // imports name has run and no file that calls it has.
    let sorted = sorted.map(|(order, cuts)| (order, !cuts.is_empty(), evaluation_cuts(&l.units)));
    if let Ok((order, _, cuts)) = &sorted {
        // In the order start-up evaluates files, and past those in the order
        // a worker's are collected, for a module only a worker imports.
        let mut evaluated = evaluation_order(&l.units, cuts, entry);
        evaluated.extend(order.iter().copied().filter(|f| !evaluated.contains(f)).collect::<Vec<_>>());
        for w in 0..l.wasm.len() {
            if !l.wasm[w].binds.iter().any(|b| matches!(b, crate::wasm::Bind::Module { .. })) {
                continue;
            }
            l.wasm[w].importer = evaluated
                .iter()
                .copied()
                .find(|f| l.units[*f as usize].deps.iter().any(|(_, d)| matches!(d, Dep::Wasm(x) if *x as usize == w)));
        }
    }
    let (native_groups, native_bindings, native_errs) = match &sorted {
        Ok((order, _, cuts)) => discover_native_packages(
            &l.units,
            &l.by_path,
            order,
            cuts,
            entry,
            &mut compilation,
        ),
        Err(_) => (Vec::new(), HashMap::default(), Vec::new()),
    };
    if !native_errs.is_empty() {
        let errs = native_errs
            .into_iter()
            .map(|msg| Error::new(entry, Span::new(0, 0), msg))
            .collect();
        return (
            Graph {
                units: l.units,
                order: Vec::new(),
                cycle: false,
                wasm: l.wasm,
                addons: l.addons,
                native_groups,
                native_bindings,
                entry: 0,
                cuts: Default::default(),
                per_thread: Default::default(),
                no_unchecked_indexed_access: ts.no_unchecked_indexed_access,
                workers_by_value: false,
                config,
                compilation,
                timing: l.timing,
                side_effect_free: Vec::new(),
            },
            errs,
        );
    }
    match sorted {
        Ok((order, cycle, cuts)) => {
            let runtime_root = absolute(&crate::runtime_dir());
            let entry_pkg_root = l
                .units
                .get(entry as usize)
                .and_then(|u| u.path.parent())
                .map(Path::to_path_buf)
                .and_then(|p| l.cached_package_root(&p));
            let side_effect_free: Vec<bool> = (0..l.units.len())
                .map(|i| {
                    let fid = i as FileId;
                    if fid == entry {
                        return false;
                    }
                    let u = &l.units[i];
                    if u.ambient.is_some()
                        || u.declaration
                        || u.path.starts_with(&runtime_root)
                        || u.path.extension().is_some_and(|e| e == WASM_EXT || e == NODE_EXT)
                    {
                        return false;
                    }
                    let path = u.path.clone();
                    let Some(parent) = path.parent() else {
                        return false;
                    };
                    let Some(pkg_root) = l.cached_package_root(parent) else {
                        return false;
                    };
                    if entry_pkg_root.as_deref() == Some(pkg_root.as_path()) {
                        return false;
                    }
                    let se = l.cached_side_effects(&pkg_root);
                    !exact_path_has_side_effects_in_pkg(&pkg_root, &path, &se)
                })
                .collect();
            (
                Graph {
                    entry,
                    per_thread: per_thread(&l.units, &cuts),
                    no_unchecked_indexed_access: ts.no_unchecked_indexed_access,
                    workers_by_value,
                    units: l.units,
                    order,
                    cycle,
                    cuts,
                    wasm: l.wasm,
                    addons: l.addons,
                    native_groups,
                    native_bindings,
                    config,
                    compilation,
                    timing: l.timing,
                    side_effect_free,
                },
                Vec::new(),
            )
        }
        Err(e) => (
            Graph {
                units: l.units,
                order: Vec::new(),
                cycle: false,
                wasm: l.wasm,
                addons: l.addons,
                native_groups: Vec::new(),
                native_bindings: HashMap::default(),
                entry: 0,
                cuts: Default::default(),
                per_thread: Default::default(),
                no_unchecked_indexed_access: ts.no_unchecked_indexed_access,
                workers_by_value: false,
                config,
                compilation,
                timing: l.timing,
                side_effect_free: Vec::new(),
            },
            vec![e],
        ),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DependencyUse {
    Value,
    Type,
    Reference,
}

/// Package-level `"sideEffects"` policy parsed from `package.json`.
#[derive(Clone, Debug)]
enum SideEffects {
    /// Absent, `true`, or unrecognized: conservatively treat every file as side-effectful.
    All,
    /// `"sideEffects": false` or `[]`: no file in the package has top-level side effects.
    None,
    /// `"sideEffects": [pattern, ...]`: only files matching a pattern have side effects.
    Patterns(Vec<String>),
}

/// Which exports of a module are demanded by its importers.
#[derive(Clone, Debug)]
enum Demand {
    Names(HashSet<String>),
    All,
}

impl Default for Demand {
    fn default() -> Self {
        Self::Names(HashSet::default())
    }
}

impl Demand {
    /// Merges `other` into `self` and reports whether `self` grew.
    fn merge(&mut self, other: &Demand) -> bool {
        match (&mut *self, other) {
            (Demand::All, _) => false,
            (_, Demand::All) => {
                *self = Demand::All;
                true
            }
            (Demand::Names(dst), Demand::Names(src)) => {
                let before = dst.len();
                dst.extend(src.iter().cloned());
                dst.len() > before
            }
        }
    }

    fn insert_name(&mut self, name: String) -> bool {
        match self {
            Demand::All => false,
            Demand::Names(set) => set.insert(name),
        }
    }

    fn set_all(&mut self) {
        *self = Demand::All;
    }

    fn is_all(&self) -> bool {
        matches!(self, Demand::All)
    }
}

#[derive(Clone, Debug)]
enum ReexportKind {
    /// `export { local as exported, ... } from "./src"` (`(exported, local, is_type)`).
    Named(Vec<(String, String, bool)>),
    /// `export * as alias from "./src"`.
    Namespace(String),
    /// `export * from "./src"` (forwards every export except `"default"`).
    Star,
}

#[derive(Clone, Debug)]
struct ReexportEdge {
    spec: String,
    span: Span,
    type_only: bool,
    written_pos: usize,
    kind: ReexportKind,
    forwarded: Demand,
    activated: bool,
    value_attached: bool,
}

/// Value-only scan results deferred while a non-declaration unit is reached only for types.
struct DeferredValueScan {
    specs: Vec<(String, Span, usize)>,
    spec_demands: HashMap<String, Demand>,
    values: HashSet<String>,
    body: HashSet<String>,
    globals: HashSet<&'static str>,
    members: HashSet<&'static str>,
    workers: HashMap<String, String>,
    worklets: HashMap<String, String>,
    direct: Vec<(String, Span, bool)>,
    candidates: Vec<(String, Span, bool)>,
    by_value: bool,
}

struct AttachEdge {
    spec: String,
    span: Span,
    need_value: bool,
    need_body: bool,
}

struct Loader<'a> {
    alloc: &'a Allocator,
    project_entry: PathBuf,
    units: Vec<Unit<'a>>,
    by_path: HashMap<PathBuf, FileId>,
    wasm: Vec<crate::wasm::Instance>,
    by_wasm: HashMap<PathBuf, u32>,
    addons: Vec<Addon>,
    by_napi: HashMap<PathBuf, u32>,
    errors: Vec<Error>,
    node_base: usize,
    sym_base: usize,
    timing: Timing,
    /// Whether the project's package manager has already been run for this
    /// load. Once, whatever fails afterwards: a second install would answer
    /// the same thing and a build that ran one per unresolved import would be
    /// a build that ran twenty.
    installed: bool,
    resolver: oxc_resolver::Resolver,
    /// The same resolver asking for the declaration half. See `dts_resolver`.
    dts: oxc_resolver::Resolver,
    /// Where a package keeps its code and where it keeps the declarations for
    /// it, when those are two directories rather than one.
    ///
    /// One entry per package that ships a parallel tree, recorded from the
    /// pair its entry resolved to. See `parallel_dts`.
    dts_roots: Vec<(PathBuf, PathBuf)>,
    ambient: HashMap<String, Vec<(FileId, &'a TSExternalModuleDeclaration<'a>)>>,
    ambient_units: HashMap<String, FileId>,
    pending_references: Vec<FileId>,
    entry: Option<FileId>,
    /// Export names demanded from each unit; drives sound `"sideEffects"` barrel pruning.
    demanded: Vec<Demand>,
    scanned: Vec<bool>,
    demand_queued: Vec<bool>,
    has_reexports: Vec<bool>,
    reexports: Vec<Vec<ReexportEdge>>,
    demand_worklist: Vec<FileId>,
    /// First-written specifier ranks per unit, used to preserve ES module evaluation order
    /// when deferred re-exports activate out of order.
    dep_ranks: Vec<HashMap<String, usize>>,
    needs_dep_sort: Vec<bool>,
    /// Cached nearest owning package directory per directory (stops at `node_modules`).
    dir_pkg_root: HashMap<PathBuf, Option<PathBuf>>,
    /// Cached `package.json` `"sideEffects"` policy per package directory.
    pkg_side_effects: HashMap<PathBuf, SideEffects>,
    /// Whether each unit has been reached by at least one runtime (value) edge.
    reached_as_value: Vec<bool>,
    /// Already-scanned type-only units awaiting upgrade after a value edge arrived.
    value_upgrade_worklist: Vec<FileId>,
    value_upgrade_queued: Vec<bool>,
    /// Deferred value-only scan data for units scanned while `!reached_as_value`.
    deferred_value: Vec<Option<DeferredValueScan>>,
}

impl<'a> Loader<'a> {
    /// Marks `target` as reachable at runtime, scheduling an upgrade if it was already
    /// scanned while type-only.
    fn mark_value_reached(&mut self, target: FileId) {
        let idx = target as usize;
        if self.reached_as_value[idx] {
            return;
        }
        self.reached_as_value[idx] = true;
        if self.scanned[idx]
            && !self.units[idx].declaration
            && self.units[idx].ambient.is_none()
            && !self.value_upgrade_queued[idx]
        {
            self.value_upgrade_queued[idx] = true;
            self.value_upgrade_worklist.push(target);
        }
    }

    /// Replays deferred value imports, globals, workers, and re-exports once a type-only
    /// unit becomes reachable at runtime.
    fn upgrade_to_value(
        &mut self,
        id: FileId,
        compilation: &crate::compilation::Compilation,
        workers_by_value: &mut bool,
        candidates: &mut Vec<(FileId, String, Span, bool)>,
    ) {
        if let Some(def) = self.deferred_value[id as usize].take() {
            self.needs_dep_sort[id as usize] = true;
            *workers_by_value |= def.by_value;
            candidates.extend(def.candidates.into_iter().map(|(lit, span, relative)| (id, lit, span, relative)));
            self.units[id as usize].worker_specs = def.workers;
            self.units[id as usize].worklet_specs = def.worklets;
            let mut globals: Vec<_> = def.globals.into_iter().collect();
            for g in def.members {
                if !globals.contains(&g) {
                    globals.push(g);
                }
            }
            for name in globals {
                let key = crate::api::global_library_key(name);
                if let Some(existing) = self.units[id as usize].dep(&key) {
                    self.units[id as usize].type_deps.remove(&key);
                    self.units[id as usize].value_deps.insert(key.clone());
                    self.units[id as usize].body_deps.insert(key);
                    if let Dep::File(f) = existing {
                        self.mark_value_reached(f);
                    }
                    continue;
                }
                let Some(rel) = crate::api::libs::global_source_in(name, self.units[id as usize].worklet) else { continue };
                if rel == "lib/global/dom_compat.ts" && !self.units[id as usize].program.source_type.is_javascript() {
                    continue;
                }
                let path = crate::runtime_dir().join(rel);
                if let Some(f) = self.add(&path, None) {
                    self.mark_value_reached(f);
                    self.add_demand(f, &Demand::All);
                    self.units[id as usize].deps.push((key.clone(), Dep::File(f)));
                    self.units[id as usize].value_deps.insert(key.clone());
                    self.units[id as usize].body_deps.insert(key);
                }
            }
            for (spec, span, pos) in def.specs {
                self.dep_ranks[id as usize].entry(spec.clone()).or_insert(1 + pos);
                let demand = def.spec_demands.get(&spec).cloned().unwrap_or(Demand::All);
                let need_value = def.values.contains(&spec);
                let need_body = def.body.contains(&spec);
                self.attach_spec(
                    id,
                    AttachEdge { spec, span, need_value, need_body },
                    &demand,
                    compilation,
                );
            }
            for (lit, span, relative) in def.direct {
                self.entry_candidate(compilation, id, &lit, relative, span);
            }
        }
        if self.has_reexports[id as usize] {
            self.process_reexports(id, compilation);
        }
    }

    /// Grows the demanded export set of `target`, queuing already-scanned barrels
    /// whose deferred re-exports may now match and mirroring onto paired `.d.ts` files.
    fn add_demand(&mut self, target: FileId, demand: &Demand) {
        let idx = target as usize;
        if self.demanded[idx].merge(demand) {
            if self.scanned[idx] && self.has_reexports[idx] && !self.demand_queued[idx] {
                self.demand_queued[idx] = true;
                self.demand_worklist.push(target);
            }
            if let Some(dts) = self.units[idx].types {
                self.add_demand(dts, demand);
            }
        }
    }

    /// Resolves and attaches a specifier edge to `id`, upgrading a prior type-only edge
    /// when a value edge is now required and propagating `demand` to the target unit.
    fn attach_spec(
        &mut self,
        id: FileId,
        edge: AttachEdge,
        demand: &Demand,
        compilation: &crate::compilation::Compilation,
    ) {
        self.resolve_references();
        let AttachEdge { spec, span, need_value, need_body } = edge;
        if need_value {
            self.units[id as usize].value_deps.insert(spec.clone());
        }
        if need_body && need_value {
            self.units[id as usize].body_deps.insert(spec.clone());
        }
        // Whether this file ever reaches the specifier for a value. If it
        // does not, the declaration is the whole of what it wanted.
        //
        // Every import in a declaration file is one of these, whatever it
        // is written as: a `.d.ts` has no runtime, so `import * as core
        // from "express-serve-static-core"` in one cannot reach a value at
        // run time however much it looks like it does. Reading that as a
        // value import is what pulled `body-parser`'s JavaScript, and
        // `debug`'s under it, into a program that asked for two types.
        let type_only = self.units[id as usize].declaration
            || !self.reached_as_value[id as usize]
            || !self.units[id as usize].value_deps.contains(&spec);

        if let Some(existing) = self.units[id as usize].dep(&spec) {
            let needs_upgrade = !type_only && self.units[id as usize].type_deps.remove(&spec);
            if !needs_upgrade {
                if let Dep::File(f) = existing {
                    if !type_only {
                        self.mark_value_reached(f);
                    }
                    self.add_demand(f, demand);
                }
                return;
            }
            let file = self.units[id as usize].path.clone();
            let written = spec.strip_prefix(ENTRY_EDGE).unwrap_or(&spec);
            if let Some(new_dep) = self.dep(&file, written, id, span, DependencyUse::Value) {
                if let Dep::File(f) = new_dep
                    && (!self.scanned[f as usize] || !self.reached_as_value[f as usize])
                {
                    let worker = is_worker_key(&self.units[id as usize], &spec);
                    let unit = &self.units[id as usize];
                    let worklet = unit.worklet_specs.values().any(|k| *k == spec) || (unit.worklet && !worker);
                    self.units[f as usize].worklet |= worklet;
                }
                if let Dep::Builtin(m) = new_dep
                    && !written.starts_with(crate::api::INTERNAL_NS)
                    && let Some(rel) = crate::api::libs::node_overlay(m)
                {
                    let key = crate::api::libs::overlay_key(m);
                    if self.units[id as usize].dep(&key).is_none()
                        && let Some(f) = self.add(&crate::runtime_dir().join(rel), Some((id, span)))
                    {
                        self.mark_value_reached(f);
                        self.add_demand(f, &Demand::All);
                        let rank = self.dep_ranks[id as usize].get(&spec).copied().unwrap_or(usize::MAX - 1);
                        self.dep_ranks[id as usize].entry(key.clone()).or_insert(rank);
                        self.units[id as usize].deps.push((key.clone(), Dep::File(f)));
                        self.units[id as usize].value_deps.insert(key.clone());
                        self.units[id as usize].body_deps.insert(key);
                    } else if let Some(overlay_dep) = self.units[id as usize].dep(&key) {
                        self.units[id as usize].type_deps.remove(&key);
                        self.units[id as usize].value_deps.insert(key.clone());
                        self.units[id as usize].body_deps.insert(key);
                        if let Dep::File(f) = overlay_dep {
                            self.mark_value_reached(f);
                        }
                    }
                }
                if let Some(slot) = self.units[id as usize].deps.iter_mut().find(|(s, _)| *s == spec) {
                    slot.1 = new_dep;
                }
                if let Dep::File(f) = new_dep {
                    self.mark_value_reached(f);
                    self.add_demand(f, demand);
                    if let Dep::File(old_f) = existing
                        && old_f != f
                    {
                        let old_demand = self.demanded[old_f as usize].clone();
                        self.add_demand(f, &old_demand);
                    }
                }
            }
            return;
        }

        let file = self.units[id as usize].path.clone();
        let worker = is_worker_key(&self.units[id as usize], &spec);
        let before = self.errors.len();
        let usage = if type_only { DependencyUse::Type } else { DependencyUse::Value };
        let written = spec.strip_prefix(ENTRY_EDGE).unwrap_or(&spec);
        if let Err(msg) = compilation.features.check_import(&file, written) {
            self.errors.push(Error::new(id, span, msg));
            return;
        }
        let dep = self.dep(&file, written, id, span, usage);
        // A bare `new Worker("./w.ts")` is relative to the working
        // directory, which is node's rule, so compiling from a directory
        // that is not the file's does not find it. Node fails the same way
        // and at run time; this says which spelling does not care.
        if worker && dep.is_none() && self.errors.len() > before
            && let Some(e) = self.errors.last_mut()
        {
            e.msg.push_str(
                ". A worker's file is relative to the working directory, which is \
                 node's own rule; the `new URL(\"./w.ts\", import.meta.url)` \
                 spelling is node's other one and is relative to the file"
            );
        }
        // The realm follows an import and starts at an `addModule`; a
        // file already scanned keeps the one it was scanned in.
        if let Some(Dep::File(f)) = dep
            && (!self.scanned[f as usize] || !self.reached_as_value[f as usize])
        {
            let unit = &self.units[id as usize];
            let worklet = unit.worklet_specs.values().any(|k| *k == spec) || (unit.worklet && !worker);
            self.units[f as usize].worklet |= worklet;
        }
        if let Some(d) = dep {
            if type_only {
                self.units[id as usize].type_deps.insert(spec.clone());
            }
            // A module with a file over its table brings the file: what
            // the file declares is part of the module, and its body runs
            // before the importer's as an import's does.
            if let Dep::Builtin(m) = d
                && !written.starts_with(crate::api::INTERNAL_NS)
                && let Some(rel) = crate::api::libs::node_overlay(m)
            {
                let key = crate::api::libs::overlay_key(m);
                if self.units[id as usize].dep(&key).is_none()
                    && let Some(f) = self.add(&crate::runtime_dir().join(rel), Some((id, span)))
                {
                    if !type_only {
                        self.mark_value_reached(f);
                    }
                    self.add_demand(f, &Demand::All);
                    let rank = self.dep_ranks[id as usize].get(&spec).copied().unwrap_or(usize::MAX - 1);
                    self.dep_ranks[id as usize].entry(key.clone()).or_insert(rank);
                    self.units[id as usize].deps.push((key.clone(), Dep::File(f)));
                    if !type_only {
                        self.units[id as usize].value_deps.insert(key.clone());
                        self.units[id as usize].body_deps.insert(key);
                    } else {
                        self.units[id as usize].type_deps.insert(key);
                    }
                }
            }
            self.units[id as usize].deps.push((spec, d));
            if let Dep::File(f) = d {
                if !type_only {
                    self.mark_value_reached(f);
                }
                self.add_demand(f, demand);
            }
        }
    }

    /// Evaluates re-export edges of `id` against its current export demand.
    ///
    /// Undemanded re-export targets are deferred only when their owning package's
    /// `package.json` `"sideEffects"` field explicitly declares them side-effect-free.
    fn process_reexports(&mut self, id: FileId, compilation: &crate::compilation::Compilation) {
        let mut edges = std::mem::take(&mut self.reexports[id as usize]);
        if edges.is_empty() {
            return;
        }
        let current = self.demanded[id as usize].clone();
        let unit_is_decl = self.units[id as usize].declaration || self.units[id as usize].ambient.is_some();
        let unit_is_value = self.reached_as_value[id as usize] && !unit_is_decl;
        for edge in &mut edges {
            let mut propagate: Option<Demand> = None;
            let mut need_value = false;

            match &edge.kind {
                ReexportKind::Namespace(alias) => {
                    if !edge.forwarded.is_all() {
                        let demanded = match &current {
                            Demand::All => true,
                            Demand::Names(set) => set.contains(alias),
                        };
                        if demanded {
                            edge.forwarded.set_all();
                            propagate = Some(Demand::All);
                            need_value = !edge.type_only;
                        }
                    } else if unit_is_value && !edge.value_attached && !edge.type_only {
                        propagate = Some(Demand::default());
                        need_value = true;
                    }
                }
                ReexportKind::Named(specs) => {
                    let mut locals = HashSet::default();
                    let mut upgrade_value = false;
                    for (exported, local, is_type) in specs {
                        let demanded = match &current {
                            Demand::All => true,
                            Demand::Names(set) => set.contains(exported),
                        };
                        if demanded && edge.forwarded.insert_name(exported.clone()) {
                            locals.insert(local.clone());
                            if !edge.type_only && !*is_type {
                                need_value = true;
                            }
                        } else if demanded
                            && unit_is_value
                            && !edge.value_attached
                            && !edge.type_only
                            && !*is_type
                        {
                            upgrade_value = true;
                        }
                    }
                    if !locals.is_empty() {
                        propagate = Some(Demand::Names(locals));
                    } else if upgrade_value {
                        propagate = Some(Demand::default());
                        need_value = true;
                    }
                }
                ReexportKind::Star => {
                    if !edge.forwarded.is_all() {
                        match &current {
                            Demand::All => {
                                edge.forwarded.set_all();
                                propagate = Some(Demand::All);
                                need_value = !edge.type_only;
                            }
                            Demand::Names(set) => {
                                let mut fresh = HashSet::default();
                                for name in set {
                                    if name != "default" && edge.forwarded.insert_name(name.clone()) {
                                        fresh.insert(name.clone());
                                    }
                                }
                                if !fresh.is_empty() {
                                    propagate = Some(Demand::Names(fresh));
                                    need_value = !edge.type_only;
                                } else if edge.activated && unit_is_value && !edge.value_attached && !edge.type_only {
                                    propagate = Some(Demand::default());
                                    need_value = true;
                                }
                            }
                        }
                    } else if unit_is_value && !edge.value_attached && !edge.type_only {
                        propagate = Some(Demand::default());
                        need_value = true;
                    }
                }
            }

            if let Some(prop) = propagate {
                if !edge.activated {
                    edge.activated = true;
                    self.needs_dep_sort[id as usize] = true;
                }
                let attach_value = unit_is_value && need_value;
                if attach_value {
                    edge.value_attached = true;
                }
                self.dep_ranks[id as usize].entry(edge.spec.clone()).or_insert(1 + edge.written_pos);
                self.attach_spec(
                    id,
                    AttachEdge {
                        spec: edge.spec.clone(),
                        span: edge.span,
                        need_value: attach_value,
                        need_body: attach_value,
                    },
                    &prop,
                    compilation,
                );
            } else if !edge.activated
                && ((unit_is_value && !edge.type_only) || self.units[id as usize].ambient.is_some())
                && !self.reexport_is_side_effect_free(id, &edge.spec, edge.type_only || unit_is_decl)
            {
                edge.activated = true;
                self.needs_dep_sort[id as usize] = true;
                self.dep_ranks[id as usize].entry(edge.spec.clone()).or_insert(1 + edge.written_pos);
                let val = unit_is_value && !edge.type_only;
                if val {
                    edge.value_attached = true;
                }
                let prop = match &edge.kind {
                    ReexportKind::Named(specs) => {
                        let mut locals = HashSet::default();
                        for (exported, local, _) in specs {
                            if edge.forwarded.insert_name(exported.clone()) {
                                locals.insert(local.clone());
                            }
                        }
                        Demand::Names(locals)
                    }
                    _ => Demand::default(),
                };
                self.attach_spec(
                    id,
                    AttachEdge {
                        spec: edge.spec.clone(),
                        span: edge.span,
                        need_value: val,
                        need_body: val,
                    },
                    &prop,
                    compilation,
                );
            } else if !edge.activated
                && self.units[id as usize].dep(&edge.spec).is_some()
                && let ReexportKind::Named(specs) = &edge.kind
            {
                let mut locals = HashSet::default();
                for (exported, local, _) in specs {
                    if edge.forwarded.insert_name(exported.clone()) {
                        locals.insert(local.clone());
                    }
                }
                if !locals.is_empty() {
                    edge.activated = true;
                    self.attach_spec(
                        id,
                        AttachEdge {
                            spec: edge.spec.clone(),
                            span: edge.span,
                            need_value: false,
                            need_body: false,
                        },
                        &Demand::Names(locals),
                        compilation,
                    );
                }
            }
        }
        self.reexports[id as usize] = edges;
    }

    /// Reports whether skipping an undemanded re-export from `from` to `spec` is
    /// permitted by the target package's `package.json` `"sideEffects"` declaration.
    fn reexport_is_side_effect_free(&mut self, from: FileId, spec: &str, type_only: bool) -> bool {
        if self.entry == Some(from) || self.units[from as usize].ambient.is_some() {
            return false;
        }
        if spec.starts_with(crate::api::INTERNAL_NS)
            || spec.starts_with(crate::api::FERRITS_NS)
            || spec.starts_with("node:")
            || builtin(spec).is_some()
            || crate::api::libs::node_source(spec).is_some()
        {
            return false;
        }
        let from_path = self.units[from as usize].path.clone();
        if spec.starts_with("./") || spec.starts_with("../") {
            let Some(from_dir) = from_path.parent() else { return false };
            let Some(joined) = lexical_join(from_dir, spec) else { return false };
            if joined.extension().is_some_and(|e| e == WASM_EXT || e == NODE_EXT) {
                return false;
            }
            let known_source_ext = joined.extension().is_some_and(|e| {
                let s = e.to_string_lossy();
                SOURCE_EXTS.contains(&s.as_ref()) || s == JSON_EXT
            });
            let nested_pkg_dir = !known_source_ext && joined.join("package.json").is_file();
            if !nested_pkg_dir {
                let Some(target_parent) = joined.parent() else { return false };
                let Some(pkg_root) = self.cached_package_root(target_parent) else { return false };
                let se = self.cached_side_effects(&pkg_root);
                return !path_has_side_effects_in_pkg(&pkg_root, &joined, &se);
            }
        }
        let resolved = if type_only {
            self.dts
                .resolve_dts(&from_path, spec)
                .or_else(|_| self.resolver.resolve_file(&from_path, spec))
        } else {
            self.resolver.resolve_file(&from_path, spec)
        };
        let Ok(res) = resolved else {
            return false;
        };
        let target = absolute(res.path());
        if target.extension().is_some_and(|e| e == WASM_EXT || e == NODE_EXT) {
            return false;
        }
        let Some(target_parent) = target.parent() else { return false };
        let Some(pkg_root) = self.cached_package_root(target_parent) else { return false };
        let se = self.cached_side_effects(&pkg_root);
        !exact_path_has_side_effects_in_pkg(&pkg_root, &target, &se)
    }

    fn cached_package_root(&mut self, dir: &Path) -> Option<PathBuf> {
        if let Some(cached) = self.dir_pkg_root.get(dir) {
            return cached.clone();
        }
        let mut visited: Vec<PathBuf> = Vec::new();
        let mut cur: Option<&Path> = Some(dir);
        let found = loop {
            let Some(d) = cur else { break None };
            if let Some(cached) = self.dir_pkg_root.get(d) {
                break cached.clone();
            }
            if d.file_name().and_then(|n| n.to_str()) == Some("node_modules") {
                break None;
            }
            visited.push(d.to_path_buf());
            if d.join("package.json").is_file() {
                break Some(d.to_path_buf());
            }
            cur = d.parent();
        };
        for d in visited {
            self.dir_pkg_root.insert(d, found.clone());
        }
        found
    }

    fn cached_side_effects(&mut self, pkg_root: &Path) -> SideEffects {
        if let Some(cached) = self.pkg_side_effects.get(pkg_root) {
            return cached.clone();
        }
        let parsed = parse_package_side_effects(pkg_root);
        self.pkg_side_effects.insert(pkg_root.to_path_buf(), parsed.clone());
        parsed
    }
    /// A file a worker may be started on that no `new Worker` imported by
    /// name is written around: one a `new URL("./w.ts", import.meta.url)`
    /// names, which a worker handed a value may run, or one written at a
    /// `new x.Worker(...)`. An entry point of its own either way, filed as a
    /// literal `new Worker` files one.
    ///
    /// One that names no source file is left alone and says nothing: that
    /// spelling of a URL is how a program names a data file beside itself
    /// too, and `x.Worker` may be a class of the program's own.
    fn entry_candidate(
        &mut self,
        compilation: &crate::compilation::Compilation,
        from: FileId,
        lit: &str,
        relative: bool,
        span: Span,
    ) {
        let key = worker_key(lit, relative);
        if self.units[from as usize].worker_specs.contains_key(&key) {
            return;
        }
        if relative && !(lit.starts_with("./") || lit.starts_with("../")) {
            return;
        }
        let spec = if relative { lit.to_string() } else { absolute(Path::new(lit)).to_string_lossy().into_owned() };
        let file = self.units[from as usize].path.clone();
        if compilation.features.check_import(&file, &spec).is_err() {
            return;
        }
        let Ok(found) = self.resolver.resolve_file(&file, &spec) else { return };
        let source = found
            .path()
            .extension()
            .is_some_and(|e| SOURCE_EXTS.contains(&e.to_string_lossy().as_ref()))
            && !declaration_file(found.path());
        if !source {
            return;
        }
        let Some(dep) = self.dep(&file, &spec, from, span, DependencyUse::Value) else { return };
        if let Dep::File(f) = dep {
            self.mark_value_reached(f);
            self.add_demand(f, &Demand::All);
        }
        let edge = format!("{ENTRY_EDGE}{spec}");
        let unit = &mut self.units[from as usize];
        unit.worker_specs.insert(key, edge.clone());
        unit.value_deps.insert(edge.clone());
        unit.deps.push((edge, dep));
    }

    /// `file` is the importer itself rather than its directory, because that
    /// is what carries a `tsconfig.json`: discovery walks up from the file, so
    /// `resolve_file` finds the `paths` map that `resolve` cannot see.
    fn dep(
        &mut self,
        file: &Path,
        spec: &str,
        from: FileId,
        span: Span,
        usage: DependencyUse,
    ) -> Option<Dep> {
        if spec.starts_with(crate::api::INTERNAL_NS) {
            if !file.starts_with(crate::api::libs::embedded_root()) {
                self.err(from, span, format!("`{spec}` is internal to this compiler's library; import the node module it is under"));
                return None;
            }
            let Some(m) = crate::api::internal_binding(spec) else {
                self.err(from, span, format!("`{spec}` names no node module this compiler implements"));
                return None;
            };
            return Some(Dep::Builtin(m));
        }
        // Embedded packages share the application's installed peer packages,
        // not a second class identity under the runtime cache directory.
        let project_entry = self.project_entry.clone();
        let file = if file.starts_with(crate::api::libs::embedded_root())
            && (spec.starts_with(crate::api::libs::PACKAGE_SCOPE)
                || spec.starts_with(crate::api::FERRITS_NS))
        { project_entry.as_path() } else { file };
        // The TypeScript half first, because a name may be in both lists and
        // only one of them can answer it: `timers/promises` is a `lib/` file
        // and is also in `MODULES`, which is what `module.builtinModules` is
        // and what node lists it in. Reading `MODULES` first made the import
        // find a table with no members in it.
        // A node module whose implementation is a file this binary carries,
        // before the table: `timers/promises` is in both, and the table has
        // no members for it.
        // A declaration file naming one of these for its types reads the
        // declarations that type node's module, as it did when the module was
        // a table: the file is code, and a type-only import from a `.d.ts`
        // reaches no code.
        if usage == DependencyUse::Type
            && self.units[from as usize].declaration
            && crate::api::libs::node_source(spec).is_some()
        {
            if self.ambient.contains_key(spec) {
                return self.ambient_unit(spec).map(Dep::File);
            }
            if let Some(m) = builtin(spec) {
                return Some(Dep::Builtin(m));
            }
        }
        if let Some(rel) = crate::api::libs::node_source(spec) {
            let path = crate::runtime_dir().join(rel);
            let id = self.add(&path, Some((from, span)))?;
            return Some(Dep::File(id));
        }
        // This project's own packages, spelled as the package each is and
        // handed to the resolver like any other bare name: `ferrits:tui/widgets`
        // is `@ferrits/tui/widgets`, found in the project's `node_modules` or
        // in the tree this binary unpacked. A name no package answers falls
        // through to the table, which is what `ferrits:parallel` is.
        if let Some(package) = crate::api::libs::package_specifier(spec)
            && let Ok(r) = self.resolver.resolve_file(file, &package)
        {
            let path = absolute(r.path());
            let id = self.add(&path, Some((from, span)))?;
            return Some(Dep::File(id));
        }
        if usage != DependencyUse::Reference && let Some(m) = builtin(spec) {
            return Some(Dep::Builtin(m));
        }
        if usage == DependencyUse::Type && self.ambient.contains_key(spec) {
            return self.ambient_unit(spec).map(Dep::File);
        }
        // A name in this project's own namespace that is not one of them.
        //
        // It cannot fall through to the resolver the way an unknown bare
        // specifier does, because nothing on disk is ever called `ferrits:tui`
        // and the message that came back would be about a package. What is
        // useful here is the list, which is short.
        if spec == "ferrits:native" {
            let p = crate::runtime_dir().join("lib/native.d.ts");
            return self.add(&p, Some((from, span))).map(Dep::File);
        }
        if spec.starts_with(crate::api::FERRITS_NS) {
            let have = crate::api::ferrits_modules().join("`, `");
            self.err(
                from,
                span,
                format!("`{spec}` is not one of this compiler's own surfaces; there is `{have}`"),
            );
            return None;
        }
        let bare = spec.trim_start_matches("node:");
        if usage != DependencyUse::Reference
            && (spec.starts_with("node:") || (NODE_BUILTINS.contains(&bare) && !spec.starts_with('.'))) {
            self.err(from, span, format!("`{spec}` is not one of the node modules this compiler implements"));
            return None;
        }
        // `/// <reference types="node" />` is `undici-types` asking for the
        // surface this compiler already is, so it is answered by the table
        // the same way `tsconfig.json`'s `types` is.
        if usage == DependencyUse::Reference && own_types_package(spec) {
            return None;
        }
        // Any other `types` reference names a type package, and a type
        // package's entry is what its manifest says. Asking the declaration
        // resolver instead answered `@types/node/ts5.6/index.d.ts`: the
        // `typesVersions` ranges are `<=5.6` and `<=5.7`, neither of which
        // this TypeScript is, and the resolver takes the first entry rather
        // than the matching one. Nothing in the package points at that tree,
        // so `@types/node` arrived twice under two entries and `Buffer.of`,
        // `copyBytesFrom` and `allocUnsafeSlow` each read as declared twice.
        //
        // `tsconfig.json`'s `types` already goes through `declaration_entry`,
        // so this is the same rule and the same file, which `by_path` then
        // gives the same `FileId`. A package with no `@types` beside it falls
        // through to the resolution it always had.
        if usage == DependencyUse::Reference
            && bare_specifier(spec)
            && let Some(entry) = types_package(file, spec)
        {
            return self.add(&entry, Some((from, span))).map(Dep::File);
        }
        // `import type { Request } from "express"` wants `@types/express` and
        // nothing else. Resolving it the way a value import is resolved found
        // `express/index.js` and compiled the package: the declaration was
        // beside the point, and what the program got instead was every
        // unresolvable `require` in somebody's JavaScript.
        //
        // Only where the declaration is one. A local `import type { T } from
        // "./t"` answers `./t.ts`, which is not a `.d.ts` and is the file that
        // types itself, so it falls through to the resolution it always had.
        if usage != DependencyUse::Value
            && let Ok(r) = self.dts.resolve_dts(file, spec)
        {
            let p = absolute(r.path());
            if declaration_file(&p) {
                return self.add(&p, Some((from, span))).map(Dep::File);
            }
        }
        let t = Instant::now();
        let mut resolved = self.resolver.resolve_file(file, spec);
        // A declaration file importing another package's declarations is not a
        // node resolution at all: `@types/express` writes
        // `import * as core from "express-serve-static-core"` and means
        // `node_modules/@types/express-serve-static-core`, which node's
        // algorithm answers nothing for. TypeScript's does, and a `.d.ts` is
        // the one place it is the right question, so it is asked only there
        // and only after the ordinary one has failed.
        if resolved.is_err()
            && let Ok(r) = self.dts.resolve_dts(file, spec)
        {
            let p = absolute(r.path());
            if declaration_file(file) || (declaration_file(&p) && is_native_binding_file(&p)) {
                resolved = Ok(r);
            }
        }
        self.timing.resolve += t.elapsed();
        self.timing.resolved += 1;
        // A bare name that will not resolve is usually a dependency nobody
        // has installed yet, which is a thing `cargo build` fixes for you and
        // a compiler has no business making you do by hand. So the project's
        // own package manager runs, once, and the resolution is asked again.
        if resolved.is_err() && bare_specifier(spec) && self.install_once(file) {
            let t = Instant::now();
            resolved = self.resolver.resolve_file(file, spec);
            if resolved.is_err() && declaration_file(file)
                && let Ok(r) = self.dts.resolve_dts(file, spec)
            {
                resolved = Ok(r);
            }
            self.timing.resolve += t.elapsed();
        }
        let mut path = match resolved {
            Ok(r) => r.into_path_buf(),
            Err(e) => {
                self.err(from, span, format!("cannot resolve `{spec}` from {}: {e}", shortest(file)));
                return None;
            }
        };
        // In a dual ESM+CJS package, a `.d.ts` writes extensionless re-exports
        // (`export { default as alphaFrag } from './alpha.frag'`), and
        // `SOURCE_EXTS` tries `.js` (CJS) before `.mjs` (ESM). Prefer the
        // sibling `.mjs` when one sits right beside the resolved `.js`.
        if declaration_file(file)
            && path.extension().is_some_and(|e| e == "js")
            && path.with_extension("mjs").is_file()
        {
            path = path.with_extension("mjs");
        }
        if path.extension().is_some_and(|e| e == WASM_EXT) {
            return self.add_wasm(&path, from, span).map(Dep::Wasm);
        }
        if path.extension().is_some_and(|e| e == NODE_EXT) {
            return self.add_napi(&path, from, span, None).map(|(a, d)| Dep::Napi(a, d));
        }
        // A napi-rs loader, which is JavaScript that asks which platform this
        // is and opens one of a dozen packages. Every one of those questions is
        // answered before the program runs, so the file is read for what it
        // names rather than compiled, and the addon it would have opened is
        // resolved in its place.
        if napi_generated(&path) && path.extension().is_some_and(|e| e != "ts") {
            let dts = napi_declarations(&path);
            if let Some(addon) = self.napi_loader(&path, from, span) {
                let Some(dts) = dts else {
                    self.err(
                        from,
                        span,
                        format!(
                            "`{spec}` is a napi-rs loader and the declarations napi-rs \
                             generates beside it are not there. An addon says nothing \
                             about its own surface, so that file is the only description \
                             of it there is",
                        ),
                    );
                    return None;
                };
                return self
                    .add_napi(&addon, from, span, Some(dts))
                    .map(|(a, d)| Dep::Napi(a, d));
            }
            return None;
        }
        if path.extension().is_some_and(|e| e == JSON_EXT) {
            return self.add_json(&path, from, span).map(Dep::File);
        }
        // A format that resolves and is not source. The resolver answers for
        // node, which reads `./x.json` and a handful of others, so a path
        // arriving here is a file that exists in a format this compiler has
        // not built rather than a specifier that named nothing.
        //
        // Saying which is the whole point. Handing it to the TypeScript parser
        // reports a missing semicolon on line 2 of somebody's `package.json`,
        // which is what pointing this compiler at webpack used to print.
        let name = path.file_name().unwrap_or_default().to_string_lossy().to_string();
        let ext = path.extension().map(|e| e.to_string_lossy().to_string()).unwrap_or_default();
        let source = SOURCE_EXTS.contains(&ext.as_str())
            || name.ends_with(".d.ts")
            || name.ends_with(".d.mts")
            || name.ends_with(".d.cts");
        if !source {
            let what = if ext.is_empty() {
                "a file with no extension".to_string()
            } else {
                format!("a `.{ext}` file")
            };
            self.err(
                from,
                span,
                format!("`{spec}` is {what}, which this compiler does not import yet"),
            );
            return None;
        }
        // A declaration inside a package whose declarations are a tree of
        // their own, where the code is the same path under the other root.
        // `client.d.ts` writes `import { Hono } from "../hono.js"`, which from
        // inside `dist/types` is `dist/types/hono.d.ts` and really is what is
        // next door; the implementation is one tree over, and reading `Hono`
        // as a value out of the declaration is the refusal that says so.
        let path = self.code_for_dts(&path).unwrap_or(path);
        let id = self.add(&path, Some((from, span)))?;
        self.pair_types(id, file, spec, from, span);
        Some(Dep::File(id))
    }

    /// Finds the declaration a JavaScript file is typed by, and loads it.
    ///
    /// `resolve_dts` is TypeScript's own algorithm rather than node's, which
    /// is why it is a second call and not a second look at the first answer:
    /// it walks `node_modules` for declarations and `@types` before it will
    /// take a `.js`, reads `typesVersions`, and honours the `types` condition
    /// of an `exports` map. The two answers together are the pair.
    ///
    /// Only for a file that carries no types of its own. A `.ts` is asked
    /// nothing, which is nearly every import in every program here.
    fn pair_types(&mut self, id: FileId, file: &Path, spec: &str, from: FileId, span: Span) {
        if !untyped(&self.units[id as usize].path) {
            return;
        }
        let t = Instant::now();
        let found = self.dts.resolve_dts(file, spec);
        self.timing.resolve += t.elapsed();
        // What was imported, which is not `file`: that is the importer, and it
        // is what the specifier is resolved *from*.
        let code = self.units[id as usize].path.clone();
        // A declaration, and not this file answering itself. A `.js` resolves
        // to itself through the extension alias, which is the shape a package
        // with no declaration beside its code has and is not the `.ts` the
        // guard was written for.
        let usable = |p: &PathBuf| {
            *p != code && p.extension().is_some_and(|e| e == "ts" || e == "mts" || e == "cts")
        };
        let decl = match found.ok().map(|r| absolute(r.path())).filter(usable) {
            Some(p) => p,
            // TypeScript's algorithm looks beside the file, and a package may
            // keep its declarations somewhere else entirely, or ship a single
            // `Foo.d.ts` beside dual `Foo.mjs` / `Foo.cjs` entry files (where
            // `resolve_dts` only tries `.d.mts` / `.d.cts`). `tsc` never needs
            // that answer, because it reads the entry declaration and never
            // opens the `.js` at all; a compiler that has to compile the `.js`
            // does.
            None => match self.parallel_dts(&code).or_else(|| sibling_dts(&code)) {
                Some(p) => p,
                None => return,
            },
        };
        self.record_dts_root(&code, &decl);
        if let Some(d) = self.add(&decl, Some((from, span))) {
            self.units[id as usize].types = Some(d);
            let existing = self.demanded[id as usize].clone();
            self.add_demand(d, &existing);
        }
    }

    /// Remembers that this package keeps its declarations in a tree of their
    /// own, from the one pair that resolved without help.
    ///
    /// A specifier naming a package reaches its `exports` map, which spells
    /// both halves out, so `hono` answers `dist/index.js` and
    /// `dist/types/index.d.ts` and the two differ by one directory. Every file
    /// inside the package differs by the same one, and nothing inside it is
    /// named by a specifier the map can answer: 9 of the 13 files behind
    /// Hono's published surface are internals it does not export at all.
    ///
    /// Recorded only where the two names match and the directories do not,
    /// which is what makes it a rewrite rather than a guess.
    fn record_dts_root(&mut self, code: &Path, decl: &Path) {
        let (Some(code_dir), Some(decl_dir)) = (code.parent(), decl.parent()) else {
            return;
        };
        if code_dir == decl_dir || !decl_dir.starts_with(code_dir) {
            return;
        }
        if stem(code) != stem(decl) {
            return;
        }
        let pair = (code_dir.to_path_buf(), decl_dir.to_path_buf());
        if !self.dts_roots.contains(&pair) {
            self.dts_roots.push(pair);
        }
    }

    /// The implementation for a declaration in a package whose declarations
    /// are a tree of their own, at the same path under the other root.
    ///
    /// The mirror of `parallel_dts`, and needed for the same reason one level
    /// over: inside `dist/types` every relative specifier lands on another
    /// declaration, so a value read across one of those edges has no code
    /// behind it. Only where the mirror exists, which is what makes this a
    /// package's own layout rather than a guess.
    fn code_for_dts(&self, decl: &Path) -> Option<PathBuf> {
        if !declaration_file(decl) {
            return None;
        }
        for (code_root, decl_root) in &self.dts_roots {
            let Ok(rel) = decl.strip_prefix(decl_root) else { continue };
            let stem = stem(decl);
            let dir = code_root.join(rel).parent()?.to_path_buf();
            for ext in ["js", "mjs", "cjs", "jsx"] {
                let at = dir.join(format!("{stem}.{ext}"));
                if at.is_file() {
                    return Some(at);
                }
            }
        }
        None
    }

    /// The declaration for a file in a package whose declarations are a tree of
    /// their own, at the same path under the other root.
    ///
    /// Only where the file is under a recorded code root and not under the
    /// declaration root beside it, which a `.d.ts` in `dist/types` would
    /// otherwise be, `dist/types` being under `dist`. It fails closed: no file
    /// at the rewritten path is the answer this had before.
    fn parallel_dts(&self, code: &Path) -> Option<PathBuf> {
        let wants: &[&str] = match code.extension()?.to_str()? {
            "js" | "jsx" => &["d.ts"],
            "mjs" => &["d.mts", "d.ts"],
            "cjs" => &["d.cts", "d.ts"],
            _ => return None,
        };
        for (code_root, decl_root) in &self.dts_roots {
            if code.starts_with(decl_root) {
                continue;
            }
            let Ok(rel) = code.strip_prefix(code_root) else { continue };
            let base = decl_root.join(rel).with_extension("");
            for want in wants {
                let at = base.with_extension(want);
                if at.is_file() {
                    return Some(at);
                }
            }
        }
        None
    }

    fn add_wasm(&mut self, path: &Path, from: FileId, span: Span) -> Option<u32> {
        let path = absolute(path);
        if let Some(id) = self.by_wasm.get(&path) {
            return Some(*id);
        }
        let bytes = match std::fs::read(&path) {
            Ok(b) => b,
            Err(e) => {
                self.err(from, span, format!("{}: {e}", path.display()));
                return None;
            }
        };
        let base = self.wasm.len() as u32;
        let display = shortest(&path);
        // A component is several instances, in the order it instantiates
        // them, and the one the `import` sees is whichever its exports
        // reach; a core module is one.
        match crate::wasm::load(&bytes, base) {
            Ok(loaded) => {
                let id = base + loaded.primary as u32;
                self.by_wasm.insert(path.clone(), id);
                for (k, li) in loaded.instances.into_iter().enumerate() {
                    let mut binds = li.binds;
                    if k == loaded.primary {
                        self.bind_module_imports(&path, &display, &mut binds, from, span);
                    }
                    // Tags are numbered across the whole program: the
                    // unwinder carries one number and two modules may each
                    // declare a tag zero.
                    let tag_base = self.wasm.iter().map(|w| w.module.tags.len() as u32).sum();
                    self.wasm.push(crate::wasm::Instance {
                        id: base + k as u32,
                        module: li.module,
                        path: display.clone(),
                        from: (from, span.start, span.end),
                        tag_base,
                        binds,
                        elems_from: li.elems_from,
                        lowers: li.lowers,
                        entry: li.entry,
                        hidden: li.hidden,
                        importer: None,
                    });
                }
                Some(id)
            }
            Err(r) => {
                self.err(from, span, format!("{display}: {r}"));
                None
            }
        }
    }

    /// A module's own imports, resolved the way node's ESM integration
    /// resolves them: the module name is a specifier relative to the `.wasm`,
    /// and what it names is a source file whose export the import is bound
    /// to. That file becomes a dependency of the file that imported the
    /// module, so it has run before the module is instantiated.
    fn bind_module_imports(
        &mut self,
        wasm: &Path,
        display: &str,
        binds: &mut [crate::wasm::Bind],
        from: FileId,
        span: Span,
    ) {
        for bind in binds.iter_mut() {
            let crate::wasm::Bind::Unbound { module, name } = bind else { continue };
            let (module, name) = (module.clone(), name.clone());
            if !(module.starts_with("./") || module.starts_with("../") || module.starts_with('/')) {
                self.err(
                    from,
                    span,
                    format!(
                        "{display}: `{module}.{name}` is imported from a module nothing supplies: node resolves \
                         a module's import names as specifiers relative to the `.wasm`, so `./env.ts` is the \
                         spelling that names a file, and `wasi_snapshot_preview1` the one this runtime answers"
                    ),
                );
                continue;
            }
            let resolved = match self.resolver.resolve_file(wasm, &module) {
                Ok(r) => r.into_path_buf(),
                Err(e) => {
                    self.err(from, span, format!("cannot resolve `{module}` from {display}: {e}"));
                    continue;
                }
            };
            let Some(f) = self.add(&resolved, Some((from, span))) else { continue };
            self.add_demand(f, &Demand::All);
            self.units[from as usize].deps.push((format!("\0wasm:{}:{module}", display), Dep::File(f)));
            *bind = crate::wasm::Bind::Module { file: f, name };
        }
    }

    /// A `.node` file: a Node-API addon, plus the declarations its surface is
    /// read from.
    ///
    /// The addon itself says nothing about what it exports. Everything a
    /// program will name is built by running its registration function, so
    /// there is no type section to read the way there is for a `.wasm`, and
    /// the only honest source is the declaration file its build generated. A
    /// `.node` with none beside it is refused naming both paths that were
    /// tried, because the alternative is discovering the surface at run time.
    /// A napi-rs loader, as the addon it would have opened.
    ///
    /// A published napi-rs package is a loader and a dozen platform packages,
    /// and the loader picks one by asking `process.platform` and catching what
    /// fails. Every one of those questions is answered before the program runs:
    /// which platform, which architecture, which C library. So the loader is
    /// not compiled, it is read for what it names, and the platform package for
    /// this target is resolved in its place.
    ///
    /// Every platform package's `main` *is* its `.node` file, so resolving the
    /// name is the whole of finding the addon. What the manifest supplies is
    /// the family: `napi.packageName`, or the package's own name where it has
    /// none, plus `napi.binaryName` for the local build a developer has beside
    /// the loader rather than installed.
    fn napi_loader(&mut self, loader: &Path, from: FileId, span: Span) -> Option<PathBuf> {
        let pkg = package_root(loader)?;
        let (family, binary) = napi_block(&pkg)?;
        let suffix = napi_suffix();
        // What `napi build` leaves beside the loader, which is what a checkout
        // of the addon's own repository has and no published package does.
        let local = pkg.join(format!("{binary}.{suffix}.node"));
        if local.is_file() {
            return Some(local);
        }
        let name = format!("{family}-{suffix}");
        match self.resolver.resolve_file(loader, &name) {
            Ok(r) => {
                let at = r.into_path_buf();
                if at.extension().is_some_and(|e| e == NODE_EXT) {
                    return Some(at);
                }
                self.err(
                    from,
                    span,
                    format!(
                        "`{name}` is the platform package for this target and its entry \
                         is {}, which is not a `.node` file",
                        shortest(&at)
                    ),
                );
                None
            }
            Err(e) => {
                self.err(
                    from,
                    span,
                    format!(
                        "`{}` is a napi-rs loader and the addon for this target is not \
                         installed: `{name}` did not resolve ({e}). It is an optional \
                         dependency, so a package manager that skipped it leaves the \
                         loader with nothing to load",
                        shortest(loader)
                    ),
                );
                None
            }
        }
    }

    fn add_napi(
        &mut self,
        path: &Path,
        from: FileId,
        span: Span,
        declared: Option<PathBuf>,
    ) -> Option<(u32, FileId)> {
        let path = absolute(path);
        if let Some(id) = self.by_napi.get(&path) {
            return Some((*id, self.addons[*id as usize].dts));
        }
        if !path.exists() {
            self.err(from, span, format!("{}: no such file", shortest(&path)));
            return None;
        }
        // A loader already found the generated ones, which are in the package
        // that owns the loader rather than in the platform package the `.node`
        // came out of: every one of those holds the binary and nothing else.
        if let Some(dts_path) = declared {
            let display = shortest(&path);
            let dts = self.add(&dts_path, Some((from, span)))?;
            self.add_demand(dts, &Demand::All);
            let id = self.addons.len() as u32;
            self.by_napi.insert(path.clone(), id);
            self.addons.push(Addon { id, path, display, dts });
            return Some((id, dts));
        }
        let stem = path.file_stem().unwrap_or_default().to_string_lossy().to_string();
        let dir = path.parent().unwrap_or(Path::new("."));
        // `x.node` beside `x.d.ts` is what a hand-written addon looks like, and
        // `index.d.ts` in the same directory is what a generated one does.
        let beside = dir.join(format!("{stem}.d.ts"));
        let index = dir.join("index.d.ts");
        // The package this addon belongs to, where it is a platform package:
        // napi-rs publishes the binary alone in one of those and generates the
        // `.d.ts` into the family beside the loader, so `@swc/core-linux-x64-gnu`
        // has nothing and `@swc/core` has `binding.d.ts`.
        //
        // The marker is still required there. It is what separates that file
        // from `index.d.ts` in the same directory, which is the library's own
        // surface and describes a different set of functions: pairing the
        // addon with it would give a program a signature its implementation
        // does not have.
        let family = package_root(&path)
            .and_then(|pkg| napi_family(&pkg))
            .and_then(|name| {
                let at = self.resolver.resolve_file(&path, &name).ok()?;
                napi_declarations(&at.into_path_buf())
            });
        let dts_path = if beside.exists() {
            beside
        } else if index.exists() {
            index
        } else if let Some(at) = family {
            at
        } else {
            let family_said = package_root(&path)
                .and_then(|pkg| napi_family(&pkg))
                .map(|n| format!(", and `{n}` has no generated one either"))
                .unwrap_or_default();
            self.err(
                from,
                span,
                format!(
                    "{} is a Node-API addon and its declarations are not beside it: \
                     neither {} nor {} exists{}. An addon says nothing about its own \
                     surface, so the declaration file its build generated is the only \
                     description of it there is",
                    shortest(&path),
                    shortest(&beside),
                    shortest(&index),
                    family_said
                ),
            );
            return None;
        };
        let display = shortest(&path);
        let dts = self.add(&dts_path, Some((from, span)))?;
        self.add_demand(dts, &Demand::All);
        let id = self.addons.len() as u32;
        self.by_napi.insert(path.clone(), id);
        self.addons.push(Addon { id, path, display, dts });
        Some((id, dts))
    }

    /// A `.json` becomes the one constant it is, at compile time.
    ///
    /// The file's text is already an expression: JSON is a subset of what a
    /// JavaScript object literal may say, so wrapping it in a declaration and
    /// a default export gives a module every later pass already understands.
    /// The layout, the field offsets and the constant folding are the ones an
    /// object literal written by hand would get, and nothing parses anything
    /// at run time.
    ///
    /// `source` is the wrapped text rather than the file's, so that every span
    /// in the program means the same thing here as in any other unit. What
    /// that costs is a column on line one of a malformed file, the prefix
    /// being that long and carrying no newline.
    fn add_json(&mut self, path: &Path, from: FileId, span: Span) -> Option<FileId> {
        let path = absolute(path);
        if let Some(id) = self.by_path.get(&path) {
            return Some(*id);
        }
        let text = self.read(&path, Some((from, span)))?;
        self.timing.bytes += text.len();
        // Node exposes a JSON module's value as its default export and nothing
        // else, so this is the whole of the module's surface.
        let wrapped = format!("{JSON_PREFIX}{text}\n;\nexport default json;\n");
        let source: &'a str = self.alloc.alloc_str(&wrapped);

        let id = self.parse_unit(path, source, SourceType::ts().with_module(true), true);
        let program = self.units[id as usize].program;

        // `{"__proto__": x}` is an own property to `JSON.parse` and the
        // prototype to an object literal, which is the one place the two
        // syntaxes read the same text differently. Refusing is what the
        // contract asks for where an approximation would otherwise be silent.
        if let Some(sp) = proto_key(program) {
            self.errors.push(Error::new(
                id,
                sp,
                "a `__proto__` key in an imported JSON file is not built: it is an own \
                      property here and the prototype to an object literal"
                    .to_string(),
            ));
        }

        Some(id)
    }

    /// The file's own text, or the error that reading it produced reported
    /// against whatever asked for it.
    fn read(&mut self, path: &Path, from: Option<(FileId, Span)>) -> Option<String> {
        let t = Instant::now();
        let read = std::fs::read_to_string(path);
        self.timing.read += t.elapsed();
        match read {
            Ok(s) => Some(s),
            Err(e) => {
                match from {
                    Some((f, span)) => self.err(f, span, format!("{}: {e}", path.display())),
                    None => self.errors.push(Error::new(
                        0,
                        Span::default(),
                        format!("{}: {e}", path.display()),
                    )),
                }
                None
            }
        }
    }

    fn add(&mut self, path: &Path, from: Option<(FileId, Span)>) -> Option<FileId> {
        let path = absolute(path);
        if let Some(id) = self.by_path.get(&path) {
            return Some(*id);
        }
        let text = self.read(&path, from)?;
        self.timing.bytes += text.len();
        let source: &'a str = self.alloc.alloc_str(&text);

        let mut source_type = SourceType::from_path(&path).unwrap_or_else(|_| SourceType::ts());
        // A `.js` file is ambiguous between a script and a module. Everything
        // this compiler reads is a module unless the extension says otherwise,
        // and `require` parses either way.
        if !source_type.is_commonjs() {
            source_type = source_type.with_module(true);
        }
        let id = self.parse_unit(path, source, source_type, false);
        self.discover_declarations(id);
        Some(id)
    }

    /// Source modules and generated JSON modules use one parser, semantic
    /// registration and global identifier allocation path.
    fn parse_unit(
        &mut self, path: PathBuf, source: &'a str, source_type: SourceType, json: bool,
    ) -> FileId {
        let t = Instant::now();
        let mut parsed = Parser::new(self.alloc, source, source_type).parse();
        name_default_exports(&mut parsed.program, self.alloc);
        self.timing.parse += t.elapsed();
        let id = self.units.len() as FileId;
        if !parsed.diagnostics.is_empty() {
            for d in &parsed.diagnostics {
                let span = d.labels.first().map_or(Span::default(), |l| {
                    Span::new(l.offset(), l.offset() + l.len())
                });
                self.errors.push(Error::new(id, span, d.message.to_string()));
            }
        }
        self.register_program(path, source, parsed.program, json, None)
    }

    /// Give a program its own lexical scope and disjoint node and symbol ids.
    /// This is independent of how its AST was obtained.
    fn register_program(
        &mut self, path: PathBuf, source: &'a str, mut program: Program<'a>, json: bool,
        ambient: Option<String>,
    ) -> FileId {
        let id = self.units.len() as FileId;
        jsdoc::apply(&mut program, source, self.alloc);
        normalize::assertions(&mut program, self.alloc);
        normalize::callees(&mut program, self.alloc);
        normalize::builtin_values(&mut program, self.alloc);
        let source_type = program.source_type;
        let program: &'a Program<'a> = self.alloc.alloc(program);
        // The node table is what makes the renumbering below possible: without
        // it the builder still hands every node an id but keeps no way to
        // reach them all afterwards.
        let t = Instant::now();
        let built = SemanticBuilder::new().with_build_nodes(true).build(program);
        self.timing.semantic += t.elapsed();
        // What the binder refuses, which is a name declared twice in one
        // scope: a `SyntaxError` in every engine and an error in `tsc`.
        // Dropped, the second `let` shared the first one's local, typed by
        // one declaration and assigned by the other, and the module did not
        // assemble.
        if !json && !source_type.is_typescript_definition() {
            for d in &built.diagnostics {
                let span = d.labels.last().map_or(Span::default(), |l| {
                    Span::new(l.offset(), l.offset() + l.len())
                });
                self.errors.push(Error::new(id, span, d.message.to_string()));
            }
        }
        let semantic = built.semantic;

        // One node id space for the whole program. `AstNode::id` is the number
        // the builder recorded, which our writes do not disturb, so this is a
        // straight relabelling.
        let t = Instant::now();
        let base = self.node_base;
        for (nid, node) in semantic.nodes().iter_enumerated() {
            node.kind().set_node_id(NodeId::from_usize(base + nid.index()));
        }
        self.node_base += semantic.nodes().len();
        self.timing.renumber += t.elapsed();

        let sym_base = self.sym_base;
        self.sym_base += semantic.scoping().symbols_len();

        let declaration = source_type.is_typescript_definition();
        let global_script = declaration && ambient.is_none() && !program.body.iter().any(is_external_module_indicator);
        if ambient.is_none() { self.by_path.insert(path.clone(), id); }
        self.units.push(Unit {
            bindings: crate::compilation::Bindings::new(program, &semantic),
            declaration,
            global_script,
            ambient,
            ambient_parent: None,
            ambient_parts: Vec::new(),
            json,
            types: None,
            path,
            source,
            program,
            semantic,
            node_base: base,
            sym_base,
            deps: Vec::new(),
            value_deps: HashSet::default(),
            body_deps: HashSet::default(),
            type_deps: HashSet::default(),
            worker_specs: HashMap::default(),
            worklet_specs: HashMap::default(),
            worklet: false,
        });
        self.demanded.push(Demand::default());
        self.scanned.push(false);
        self.demand_queued.push(false);
        self.has_reexports.push(false);
        self.reexports.push(Vec::new());
        self.dep_ranks.push(HashMap::default());
        self.needs_dep_sort.push(false);
        self.reached_as_value.push(false);
        self.value_upgrade_queued.push(false);
        self.deferred_value.push(None);
        id
    }

    /// Register named ambient declarations before resolving imports that may
    /// refer to them, including declarations reached through references.
    fn discover_declarations(&mut self, id: FileId) {
        let unit = &self.units[id as usize];
        let program = unit.program;
        if unit.global_script {
            for statement in &program.body {
                if let Statement::TSExternalModuleDeclaration(module) = statement {
                    let name = module.id.value.to_string();
                    self.ambient.entry(name.clone()).or_default().push((id, module));
                    if let Some(owner) = self.ambient_units.get(&name).copied() {
                        self.extend_ambient_unit(&name, owner);
                    }
                }
            }
        }
        self.pending_references.push(id);
    }

    /// Reference closures are discovered with a worklist, so a long chain of
    /// declaration files does not consume the compiler's call stack.
    fn resolve_references(&mut self) {
        while let Some(id) = self.pending_references.pop() {
            let unit = &self.units[id as usize];
            let refs = references(unit.program, unit.source);
            let path = unit.path.clone();
            for (spec, span) in refs {
                let key = format!("\0reference:{spec}");
                if self.units[id as usize].dep(&key).is_some() { continue; }
                if let Some(dep) = self.dep(&path, &spec, id, span, DependencyUse::Reference) {
                    if let Dep::File(f) = dep {
                        self.add_demand(f, &Demand::All);
                    }
                    self.units[id as usize].deps.push((key, dep));
                }
            }
        }
    }

    /// Each declaration part retains its own lexical scope and source. The
    /// module view owns the shared exports and can accept parts discovered later.
    fn ambient_unit(&mut self, spec: &str) -> Option<FileId> {
        if let Some(id) = self.ambient_units.get(spec) { return Some(*id); }
        let &(source_file, declaration) = self.ambient.get(spec)?.first()?;
        let program = self.ambient_program(source_file, declaration.span, None);
        let source = &self.units[source_file as usize];
        let owner = self.register_program(source.path.clone(), source.source, program, false, Some(spec.to_string()));
        self.add_demand(owner, &Demand::All);
        self.ambient_units.insert(spec.to_string(), owner);
        self.extend_ambient_unit(spec, owner);
        Some(owner)
    }

    fn extend_ambient_unit(&mut self, spec: &str, owner: FileId) {
        let start = self.units[owner as usize].ambient_parts.len();
        let parts = self.ambient[spec][start..].to_vec();
        for (source_file, declaration) in parts {
            let program = self.ambient_program(source_file, declaration.span, declaration.body.as_deref());
            let source = &self.units[source_file as usize];
            let part = self.register_program(source.path.clone(), source.source, program, false, Some(spec.to_string()));
            self.add_demand(part, &Demand::All);
            self.units[part as usize].ambient_parent = Some(owner);
            let module = &mut self.units[owner as usize];
            module.ambient_parts.push(part);
            module.deps.push((format!("\0ambient-part:{part}"), Dep::File(part)));
        }
    }

    fn ambient_program(
        &self, source_file: FileId, span: Span, body: Option<&'a TSModuleBlock<'a>>,
    ) -> Program<'a> {
        let source = &self.units[source_file as usize];
        let ast = oxc_ast::builder::AstBuilder::new(self.alloc);
        let mut program = Program::new(
            span, source.program.source_type, source.source,
            oxc_allocator::Vec::new_in(&ast), None,
            oxc_allocator::Vec::new_in(&ast), oxc_allocator::Vec::new_in(&ast), &ast,
        );
        if let Some(body) = body {
            let assigned = body.body.iter().any(|s| matches!(s, Statement::TSExportAssignment(_)));
            for statement in &body.body {
                let statement = statement.clone_in(self.alloc);
                let statement = if !assigned && statement.is_declaration() {
                    Statement::new_export_declaration(statement.span(), statement.into_declaration(), &ast)
                } else { statement };
                program.body.push(statement);
            }
        }
        program
    }

    /// The project's own package manager, run once, because a dependency the
    /// program names and `node_modules` has not got is what one is for.
    ///
    /// **This installs nothing itself, and that is the whole design.**
    /// Resolution, fetching, the store, the lockfile and the `node_modules`
    /// layout are a package manager's job and there are good ones; a compiler
    /// that grew its own would be a second one with a second lockfile. What is
    /// here is the part `cargo build` does for you and this used to make you
    /// do by hand: notice, run the thing, and carry on.
    ///
    /// It costs nothing when everything is installed, which is every build but
    /// the first: it is reached only where a bare specifier has already failed
    /// to resolve.
    ///
    /// Which manager is the project's own comes from its lockfile, because
    /// that is the file that says which one made `node_modules` and mixing two
    /// is how a tree ends up half-hoisted. With no lockfile, the first of them
    /// on `PATH`.
    fn install_once(&mut self, from: &Path) -> bool {
        if self.installed {
            return false;
        }
        self.installed = true;
        let Some(root) = project_root(from) else { return false };
        let Some((pm, lock)) = package_manager(&root) else { return false };
        eprintln!(
            "ferrits: a dependency is not installed; running `{pm} install`{}",
            match lock {
                Some(l) => format!(" ({l} says this project is {pm}'s)"),
                None => " (no lockfile, so this is the first on PATH)".to_string(),
            }
        );
        let ran = std::process::Command::new(&pm)
            .arg("install")
            .current_dir(&root)
            .status();
        match ran {
            Ok(st) if st.success() => {}
            Ok(st) => {
                eprintln!("ferrits: `{pm} install` exited {}", st.code().unwrap_or(-1));
                return false;
            }
            Err(e) => {
                eprintln!("ferrits: `{pm} install` could not be run: {e}");
                return false;
            }
        }
        // Both resolvers cached the tree as it was before the install, so a
        // second question about the same path would answer the same absence.
        self.resolver.clear_cache();
        self.dts.clear_cache();
        self.dir_pkg_root.clear();
        self.pkg_side_effects.clear();
        true
    }

    #[track_caller]
    fn err(&mut self, file: FileId, span: Span, msg: String) {
        self.errors.push(Error::new(file, span, msg));
    }
}

/// Parses the `"sideEffects"` field of `pkg_dir/package.json`.
///
/// Conservative by default: any missing, malformed, or unrecognized value
/// returns `SideEffects::All` so nothing is ever pruned unsafely.
fn parse_package_side_effects(pkg_dir: &Path) -> SideEffects {
    let Ok(text) = std::fs::read_to_string(pkg_dir.join("package.json")) else {
        return SideEffects::All;
    };
    let Ok(val) = serde_json::from_str::<serde_json::Value>(&text) else {
        return SideEffects::All;
    };
    let Some(se) = val.get("sideEffects") else {
        return SideEffects::All;
    };
    match se {
        serde_json::Value::Bool(false) => SideEffects::None,
        serde_json::Value::Array(items) => {
            let mut pats = Vec::with_capacity(items.len());
            for item in items {
                let Some(s) = item.as_str() else {
                    return SideEffects::All;
                };
                pats.push(s.to_string());
            }
            if pats.is_empty() {
                SideEffects::None
            } else {
                SideEffects::Patterns(pats)
            }
        }
        _ => SideEffects::All,
    }
}

/// Joins a relative specifier onto `base_dir` lexically without touching the filesystem.
fn lexical_join(base_dir: &Path, rel: &str) -> Option<PathBuf> {
    let mut out = base_dir.to_path_buf();
    for c in Path::new(rel).components() {
        match c {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                if !out.pop() {
                    return None;
                }
            }
            std::path::Component::Normal(part) => out.push(part),
            std::path::Component::RootDir | std::path::Component::Prefix(_) => return None,
        }
    }
    Some(out)
}

fn rel_forward_slash(pkg_root: &Path, target: &Path) -> Option<String> {
    let rel = target.strip_prefix(pkg_root).ok()?;
    let mut parts = Vec::new();
    for c in rel.components() {
        match c {
            std::path::Component::Normal(s) => parts.push(s.to_string_lossy().into_owned()),
            std::path::Component::CurDir => {}
            _ => return None,
        }
    }
    Some(parts.join("/"))
}

fn exact_path_has_side_effects_in_pkg(pkg_root: &Path, target: &Path, se: &SideEffects) -> bool {
    match se {
        SideEffects::All => true,
        SideEffects::None => false,
        SideEffects::Patterns(pats) => {
            let Some(rel) = rel_forward_slash(pkg_root, target) else {
                return true;
            };
            pats.iter().any(|p| side_effects_pattern_matches(p, &rel))
        }
    }
}

fn path_has_side_effects_in_pkg(pkg_root: &Path, joined: &Path, se: &SideEffects) -> bool {
    match se {
        SideEffects::All => true,
        SideEffects::None => false,
        SideEffects::Patterns(pats) => {
            let Some(rel) = rel_forward_slash(pkg_root, joined) else {
                return true;
            };
            let matches_any = |candidate: &str| pats.iter().any(|p| side_effects_pattern_matches(p, candidate));
            if matches_any(&rel) {
                return true;
            }
            if let Some(stem) = rel.strip_suffix(".js") {
                return [".ts", ".tsx", ".d.ts"]
                    .iter()
                    .any(|ext| matches_any(&format!("{stem}{ext}")));
            }
            if let Some(stem) = rel.strip_suffix(".mjs") {
                return [".mts", ".d.mts", ".d.ts"]
                    .iter()
                    .any(|ext| matches_any(&format!("{stem}{ext}")));
            }
            if let Some(stem) = rel.strip_suffix(".cjs") {
                return [".cts", ".d.cts", ".d.ts"]
                    .iter()
                    .any(|ext| matches_any(&format!("{stem}{ext}")));
            }
            if rel.ends_with(".ts")
                || rel.ends_with(".tsx")
                || rel.ends_with(".mts")
                || rel.ends_with(".cts")
                || rel.ends_with(".jsx")
                || rel.ends_with(".json")
            {
                return false;
            }
            const ALL_EXTS: &[&str] = &[
                "ts", "tsx", "mts", "cts", "js", "jsx", "mjs", "cjs", "d.ts", "d.mts", "d.cts", "json",
            ];
            ALL_EXTS.iter().any(|ext| {
                matches_any(&format!("{rel}.{ext}")) || matches_any(&format!("{rel}/index.{ext}"))
            })
        }
    }
}

/// Whether `rel_path` (package-relative, forward-slash separated) matches a
/// `package.json` `"sideEffects"` pattern (Webpack / esbuild / Rollup rules).
fn side_effects_pattern_matches(pattern: &str, rel_path: &str) -> bool {
    let pattern = pattern.trim();
    if pattern.is_empty() {
        return false;
    }
    if !pattern.contains('/') {
        let base = rel_path.rsplit('/').next().unwrap_or(rel_path);
        glob_match(pattern, base)
    } else {
        let pat = pattern
            .strip_prefix("./")
            .or_else(|| pattern.strip_prefix('/'))
            .unwrap_or(pattern);
        glob_match(pat, rel_path)
    }
}

fn glob_match(pattern: &str, text: &str) -> bool {
    glob_match_braces(pattern, text, 0)
}

fn glob_match_braces(pattern: &str, text: &str, depth: u8) -> bool {
    if depth < 4
        && let Some(open) = pattern.find('{')
        && let Some(rel_close) = pattern[open + 1..].find('}')
    {
        let close = open + 1 + rel_close;
        let prefix = &pattern[..open];
        let suffix = &pattern[close + 1..];
        let body = &pattern[open + 1..close];
        if !body.contains('{') {
            return body
                .split(',')
                .any(|alt| glob_match_braces(&format!("{prefix}{alt}{suffix}"), text, depth + 1));
        }
    }
    glob_match_bytes(pattern.as_bytes(), text.as_bytes())
}

fn glob_match_bytes(pat: &[u8], text: &[u8]) -> bool {
    let plen = pat.len();
    let tlen = text.len();
    if plen > 512 || tlen > 512 {
        return true;
    }
    let stride = tlen + 1;
    let mut memo = vec![0u8; (plen + 1) * stride];

    fn rec(pat: &[u8], text: &[u8], pi: usize, ti: usize, stride: usize, memo: &mut [u8]) -> bool {
        let idx = pi * stride + ti;
        match memo[idx] {
            1 => return false,
            2 => return true,
            _ => {}
        }
        let res = if pi == pat.len() {
            ti == text.len()
        } else if pat[pi..].starts_with(b"**/") {
            rec(pat, text, pi + 3, ti, stride, memo)
                || text[ti..]
                    .iter()
                    .position(|&b| b == b'/')
                    .is_some_and(|off| rec(pat, text, pi, ti + off + 1, stride, memo))
        } else if pat[pi..].starts_with(b"**") {
            rec(pat, text, pi + 2, ti, stride, memo)
                || (ti < text.len() && rec(pat, text, pi, ti + 1, stride, memo))
        } else if pat[pi] == b'*' {
            rec(pat, text, pi + 1, ti, stride, memo)
                || (ti < text.len() && text[ti] != b'/' && rec(pat, text, pi, ti + 1, stride, memo))
        } else if pat[pi] == b'?' {
            ti < text.len() && text[ti] != b'/' && rec(pat, text, pi + 1, ti + 1, stride, memo)
        } else {
            ti < text.len() && pat[pi] == text[ti] && rec(pat, text, pi + 1, ti + 1, stride, memo)
        };
        memo[idx] = if res { 2 } else { 1 };
        res
    }

    rec(pat, text, 0, 0, stride, &mut memo)
}

/// `node:fs` and `fs` name the same module; anything else is not one we have.
///
/// The specifier form, so a prefix-only name is answered only when the program
/// wrote the prefix: this is the one place that question is about what was
/// written rather than about a module the compiler already resolved.
fn builtin(spec: &str) -> Option<&'static str> {
    crate::api::normalise_specifier(spec).or_else(|| crate::api::internal_binding(spec))
}

// --------------------------------------------------------------- top level

/// One entry of a file's top level, with `export` seen through.
///
/// `export function f` is an export declaration wrapping a function, and
/// `export default class C` is a third shape again. Every pass wants the
/// function or the class, not the wrapper, so the wrapper is unwrapped once
/// here rather than in each of the nine walks over a module body.
#[derive(Clone, Copy)]
pub enum Top<'a> {
    Stmt(&'a Statement<'a>),
    Fn(&'a Function<'a>),
    /// A class, and the name it is known by. `const C = class {}` has no name
    /// of its own, so the binding it was assigned to is the one.
    Class(&'a Class<'a>, &'a str),
    /// A generic arrow a `const` binds, and that binding's name.
    ///
    /// `const map = <A, B>(xs: Array<A>, f: (a: A) => B) => ...` is a
    /// declaration the compiler can compile again once a call says what `A`
    /// and `B` are, which is the whole of what makes it a function here rather
    /// than a closure with one entry. A plain arrow stays a value.
    ///
    /// The third is the annotation, where the type parameters are written on
    /// it rather than on the arrow: `const f: <T>(x: T) => T = (x) => x`, and
    /// `const TaggedError: { <Self>(id: string): ... } = (id) => ...`, which
    /// is how Effect writes every factory. The signature is the annotation's
    /// and the body is the arrow's, the split a `.d.ts` over a plain body
    /// already is.
    Arrow(&'a ArrowFunctionExpression<'a>, &'a str, Option<&'a TSType<'a>>),
}

impl<'a> Top<'a> {
    pub fn as_fn(self) -> Option<&'a Function<'a>> {
        match self {
            Top::Fn(f) => Some(f),
            _ => None,
        }
    }
    pub fn as_class(self) -> Option<(&'a Class<'a>, &'a str)> {
        match self {
            Top::Class(c, name) => Some((c, name)),
            _ => None,
        }
    }
    pub fn as_arrow(self) -> Option<(&'a ArrowFunctionExpression<'a>, &'a str)> {
        match self {
            Top::Arrow(a, name, _) => Some((a, name)),
            _ => None,
        }
    }
    /// The same, with the annotation that carries the type parameters where
    /// the arrow does not.
    pub fn as_signed_arrow(self) -> Option<(&'a ArrowFunctionExpression<'a>, &'a str, Option<&'a TSType<'a>>)> {
        match self {
            Top::Arrow(a, name, ann) => Some((a, name, ann)),
            _ => None,
        }
    }
    pub fn as_stmt(self) -> Option<&'a Statement<'a>> {
        match self {
            Top::Stmt(s) => Some(s),
            _ => None,
        }
    }
}

impl Unit<'_> {
    /// What `import.meta` answers for this file. Every one of them is known at
    /// compile time, so reading one costs a constant.
    pub fn meta(&self, prop: &str) -> Option<String> {
        let path = self.path.display().to_string();
        match prop {
            "url" => Some(format!("file://{path}")),
            "filename" => Some(path),
            "dirname" => Some(
                self.path.parent().map(|p| p.display().to_string()).unwrap_or_default(),
            ),
            _ => None,
        }
    }
}

/// The global object an expression is, `globalThis` or `global` or a cast
/// of one, `(globalThis as { k?: T })`, with the outermost cast, whose type
/// is what the program reads members of it at.
pub fn global_object<'a>(e: &'a Expression<'a>) -> Option<(&'a IdentifierReference<'a>, Option<&'a TSAsExpression<'a>>)> {
    let mut cast = None;
    let mut at = see_parens(e);
    loop {
        match at {
            Expression::TSAsExpression(a) => {
                cast.get_or_insert(&**a);
                at = see_parens(&a.expression);
            }
            Expression::Identifier(id) if matches!(id.name.as_str(), "globalThis" | "global") => return Some((id, cast)),
            _ => return None,
        }
    }
}

/// The expression under parentheses and `!`, which assert nothing of a
/// module: `globalThis.process!` is `process`.
pub fn see_asserted<'a>(e: &'a Expression<'a>) -> &'a Expression<'a> {
    match e {
        Expression::ParenthesizedExpression(p) => see_asserted(&p.expression),
        Expression::TSNonNullExpression(n) => see_asserted(&n.expression),
        other => other,
    }
}

/// The expression a pair of parentheses is around, however many there are.
pub fn see_parens<'a>(e: &'a Expression<'a>) -> &'a Expression<'a> {
    match e {
        Expression::ParenthesizedExpression(p) => see_parens(&p.expression),
        other => other,
    }
}

/// `require("./m")` or `await import("./m")`: the specifier it names.
///
/// Both are binding forms rather than values here. The module is already
/// linked into this program, so there is nothing to load and nothing to
/// return; what is left is the name on the other side of the `=`.
pub fn module_specifier<'a>(e: &'a Expression<'a>) -> Option<&'a str> {
    match e {
        Expression::CallExpression(c) => {
            let Expression::Identifier(id) = &c.callee else { return None };
            if id.name != "require" || c.arguments.len() != 1 {
                return None;
            }
            match c.arguments.first() {
                Some(Argument::StringLiteral(s)) => Some(s.value.as_str()),
                _ => None,
            }
        }
        Expression::AwaitExpression(a) => match &a.argument {
            Expression::ImportExpression(i) => match &i.source {
                Expression::StringLiteral(s) => Some(s.value.as_str()),
                _ => None,
            },
            _ => None,
        },
        _ => None,
    }
}

pub fn side_effect_import(e: &Expression<'_>) -> bool {
    matches!(e.without_parentheses(), Expression::AwaitExpression(a)
        if matches!(a.argument.without_parentheses(), Expression::ImportExpression(i)
            if matches!(i.source, Expression::StringLiteral(_)) && i.options.is_none()))
}

/// A declaration whose one binding is a class expression, as the class it is.
fn class_binding<'a>(v: &'a VariableDeclaration<'a>) -> Option<Top<'a>> {
    if v.declarations.len() != 1 {
        return None;
    }
    let d = &v.declarations[0];
    let BindingPattern::BindingIdentifier(id) = &d.id else { return None };
    let Some(Expression::ClassExpression(c)) = &d.init else { return None };
    Some(Top::Class(c, id.name.as_str()))
}

/// A declaration whose one binding is a generic arrow, as the function it is.
///
/// `const` only: a name something may reassign is a slot holding a value, and
/// a slot has one entry where this has one per set of type arguments.
fn arrow_binding<'a>(v: &'a VariableDeclaration<'a>) -> Option<Top<'a>> {
    if v.declarations.len() != 1 || v.kind != VariableDeclarationKind::Const {
        return None;
    }
    let d = &v.declarations[0];
    let BindingPattern::BindingIdentifier(id) = &d.id else { return None };
    // A generic annotation over an arrow is the same declaration with the
    // type parameters written on the type: the arrow is the body and the
    // annotation is the signature, and a call says what the parameters are.
    // Any other annotation says what a slot holds, which is a signature
    // written as a type and therefore the one entry `generics.md` erases
    // to; what is a declaration then is the arrow written bare.
    if let Some(ann) = &d.type_annotation {
        let init = d.init.as_ref()?;
        let Expression::ArrowFunctionExpression(a) = unwrap_cast(init) else { return None };
        if !generic_signature(&ann.type_annotation) {
            return None;
        }
        return Some(Top::Arrow(a, id.name.as_str(), Some(&ann.type_annotation)));
    }
    let Some(Expression::ArrowFunctionExpression(a)) = &d.init else { return None };
    a.type_parameters.as_ref()?;
    Some(Top::Arrow(a, id.name.as_str(), None))
}

/// The expression under any `as`, `satisfies` and parentheses around it.
fn unwrap_cast<'a>(e: &'a Expression<'a>) -> &'a Expression<'a> {
    match e {
        Expression::ParenthesizedExpression(p) => unwrap_cast(&p.expression),
        Expression::TSAsExpression(a) => unwrap_cast(&a.expression),
        Expression::TSSatisfiesExpression(a) => unwrap_cast(&a.expression),
        other => other,
    }
}

/// Whether a type is one signature with type parameters of its own: a
/// function type, or an object type whose one member is a call signature.
pub fn generic_signature(t: &TSType<'_>) -> bool {
    match t {
        TSType::TSFunctionType(f) => f.type_parameters.is_some(),
        TSType::TSTypeLiteral(l) => matches!(
            &l.members[..],
            [TSSignature::TSCallSignatureDeclaration(c)] if c.type_parameters.is_some()
        ),
        TSType::TSParenthesizedType(p) => generic_signature(&p.type_annotation),
        _ => false,
    }
}

/// A class declaration always has a name. `export default class {}` is the one
/// that need not, and it has no name to hang a layout on, so it keeps the empty
/// one and the collector reports it.
fn named_class<'a>(c: &'a Class<'a>) -> Top<'a> {
    Top::Class(c, c.id.as_ref().map_or("", |id| id.name.as_str()))
}

/// Whether a namespace contributes only erased TypeScript declarations.
/// Export wrappers and nested/dotted namespaces do not create runtime values
/// when their contents are all erased.
pub fn namespace_is_erased(namespace: &TSNamespaceDeclaration<'_>) -> bool {
    if namespace.declare { return true; }
    match &namespace.body {
        TSNamespaceDeclarationBody::TSNamespaceDeclaration(inner) => namespace_is_erased(inner),
        TSNamespaceDeclarationBody::TSModuleBlock(block) => block.body.iter().all(statement_is_erased),
    }
}

fn statement_is_erased(statement: &Statement<'_>) -> bool {
    match statement {
        Statement::TSTypeAliasDeclaration(_) | Statement::TSInterfaceDeclaration(_)
            | Statement::EmptyStatement(_) => true,
        Statement::TSNamespaceDeclaration(namespace) => namespace_is_erased(namespace),
        Statement::ExportDeclaration(export) => statement_is_erased(export.declaration.as_statement()),
        Statement::ClassDeclaration(class) => class.declare,
        Statement::FunctionDeclaration(function) => function.declare,
        Statement::VariableDeclaration(variable) => variable.declare,
        Statement::TSEnumDeclaration(enumeration) => enumeration.declare,
        _ => false,
    }
}

pub fn top_level<'a>(body: &'a [Statement<'a>]) -> Vec<Top<'a>> {
    let mut out = Vec::with_capacity(body.len());
    for s in body {
        match s {
            Statement::FunctionDeclaration(f) => out.push(Top::Fn(f)),
            Statement::ClassDeclaration(c) => out.push(named_class(c)),
            Statement::ExportDeclaration(d) => match &d.declaration {
                Declaration::FunctionDeclaration(f) => out.push(Top::Fn(f)),
                Declaration::ClassDeclaration(c) => {
                    out.push(named_class(c))
                }
                Declaration::VariableDeclaration(v) => {
                    match class_binding(v).or_else(|| arrow_binding(v)) {
                        Some(top) => out.push(top),
                        None => out.push(Top::Stmt(d.declaration.as_statement())),
                    }
                }
                decl => out.push(Top::Stmt(decl.as_statement())),
            },
            Statement::ExportDefaultDeclaration(d) => match &d.declaration {
                ExportDefaultDeclarationKind::FunctionDeclaration(f) => out.push(Top::Fn(f)),
                ExportDefaultDeclarationKind::ClassDeclaration(c) => {
                    out.push(named_class(c))
                }
                _ => out.push(Top::Stmt(s)),
            },
            // `const C = class { ... }` names the class after the binding,
            // which is the only name a layout can be hung on.
            Statement::VariableDeclaration(v) => {
                match class_binding(v).or_else(|| arrow_binding(v)) {
                    Some(top) => out.push(top),
                    None => out.push(Top::Stmt(s)),
                }
            }
            other => out.push(Top::Stmt(other)),
        }
    }
    out
}

// --------------------------------------------------------------- specifiers

/// Every module this file names, whether by `import`, by `export ... from`, by
/// `import()` or by `require`.
/// The files a `/// <reference />` directive names.
///
/// TypeScript's own way of saying that one declaration needs another, and the
/// only edge a `.d.ts` has that is not an import. `@types/node`'s `index.d.ts`
/// is 85 of these and no imports at all, so a package of 52 files loaded as
/// one and every name in it read as missing. Silently: nothing was refused,
/// which is the failure this compiler is built not to have.
///
/// `path` is a file beside this one and `types` is a package, which the
/// declaration resolver already answers through `@types`. `lib` is a
/// TypeScript standard library and is skipped, because that surface is
/// `src/api/` here and pulling in `lib.esnext.d.ts` would describe a second
/// one.
fn references(program: &Program<'_>, source: &str) -> Vec<(String, Span)> {
    let mut out = Vec::new();
    for c in &program.comments {
        let text = &source[c.span.start as usize..c.span.end as usize];
        let Some(rest) = text.trim_start().strip_prefix("///") else { continue };
        let Some(rest) = rest.trim_start().strip_prefix("<reference") else { continue };
        let Some((key, rest)) = rest.trim_start().split_once('=') else { continue };
        let quote = rest.trim_start();
        let Some(q) = quote.chars().next().filter(|c| *c == '"' || *c == '\'') else {
            continue;
        };
        let Some(value) = quote[1..].split(q).next() else { continue };
        let spec = match key.trim() {
            "path" if value.starts_with('.') || Path::new(value).is_absolute() => value.to_string(),
            "path" => format!("./{value}"),
            "types" => value.to_string(),
            _ => continue,
        };
        out.push((spec, c.span));
    }
    out
}

/// What one scan of a file found: every specifier it names, which of them it
/// reaches for a value, which of them it reads while its own body runs, and
/// which a `new Worker(...)` named.
struct Scan {
    globals: HashSet<&'static str>,
    type_globals: HashSet<&'static str>,
    type_imports: Vec<(String, String)>,
    specs: Vec<(String, Span, usize)>,
    spec_demands: HashMap<String, Demand>,
    type_spec_demands: HashMap<String, Demand>,
    reexports: Vec<ReexportEdge>,
    values: HashSet<String>,
    body: HashSet<String>,
    workers: HashMap<String, String>,
    worklets: HashMap<String, String>,
    /// The global-backed libraries a member name reached for.
    members: HashSet<&'static str>,
    /// Every `new URL("./w.ts", import.meta.url)` no `new Worker` is written
    /// around: the literal, where it is, and whether it is relative to the
    /// file, which these all are.
    candidates: Vec<(String, Span, bool)>,
    /// The same for a file written at a `new x.Worker(...)`, whose class is
    /// known only by the member's name.
    direct: Vec<(String, Span, bool)>,
    /// Whether a `new Worker` here is handed a value for its file.
    by_value: bool,
}

fn specifiers<'a>(
    unit: &Unit<'a>,
    compilation: &crate::compilation::Compilation,
    file: FileId,
    errors: &mut Vec<Error>,
) -> Scan {
    let program = unit.program;
    let sem = &unit.semantic;
    let declaration = unit.declaration;
    let ambient_declarations = unit.global_script;
    let mut v = Specs {
        globals: HashSet::default(),
        type_globals: HashSet::default(),
        eval: crate::compilation::Eval { compilation, file: &unit.path, semantic: sem, bindings: &unit.bindings },
        out: Vec::new(),
        spec_demands: HashMap::default(),
        explicit_type_demands: HashMap::default(),
        import_bindings: Vec::new(),
        reexports: Vec::new(),
        pos: 0,
        type_imports: Vec::new(),
        declaration,
        values: HashSet::default(),
        eager: HashSet::default(),
        bound: Vec::new(),
        read: HashSet::default(),
        type_refs: HashSet::default(),
        local_type_deps: HashMap::default(),
        local_type_specs: HashMap::default(),
        members: HashSet::default(),
        workers: HashMap::default(),
        worklets: HashMap::default(),
        worker_names: HashSet::default(),
        candidates: Vec::new(),
        direct: Vec::new(),
        by_value: false,
        depth: 0,
        types: 0,
        type_pos: 0,
        ambient_declarations,
        sem,
        file,
        errors,
    };
    v.visit_program(program);
    collect_top_level_type_deps(&program.body, &mut v);
    let mut wl: Vec<String> = v.type_refs.iter().cloned().collect();
    while let Some(name) = wl.pop() {
        if let Some(specs) = v.local_type_specs.get(&name) {
            for spec in specs {
                v.explicit_type_demands.entry(spec.clone()).or_default().merge(&Demand::All);
            }
        }
        if let Some(deps) = v.local_type_deps.get(&name) {
            for dep in deps {
                if v.type_refs.insert(dep.clone()) {
                    wl.push(dep.clone());
                }
            }
        }
    }
    let mut type_spec_demands = v.explicit_type_demands;
    for (spec, local, demand) in &v.import_bindings {
        if v.type_refs.contains(local) {
            type_spec_demands.entry(spec.clone()).or_default().merge(demand);
        }
    }
    let mut body = v.eager;
    for (spec, locals) in &v.bound {
        if locals.iter().any(|n| v.read.contains(n)) {
            body.insert(spec.clone());
        }
    }
    body.retain(|s| v.values.contains(s));
    Scan {
        globals: v.globals,
        type_globals: v.type_globals,
        type_imports: v.type_imports,
        specs: v.out,
        spec_demands: v.spec_demands,
        type_spec_demands,
        reexports: v.reexports,
        values: v.values,
        body,
        workers: v.workers,
        worklets: v.worklets,
        members: v.members,
        candidates: v.candidates,
        direct: v.direct,
        by_value: v.by_value,
    }
}

struct Specs<'a, 'e> {
    globals: HashSet<&'static str>,
    type_globals: HashSet<&'static str>,
    eval: crate::compilation::Eval<'e, 'a>,
    type_imports: Vec<(String, String)>,
    declaration: bool,
    ambient_declarations: bool,
    out: Vec<(String, Span, usize)>,
    spec_demands: HashMap<String, Demand>,
    explicit_type_demands: HashMap<String, Demand>,
    import_bindings: Vec<(String, String, Demand)>,
    reexports: Vec<ReexportEdge>,
    pos: usize,
    /// The specifiers this file reaches for a *value*, which is what decides
    /// evaluation order. `import type { T } from "./t"` reaches for a type and
    /// nothing runs on the way, so an edge that is only ever that one is not
    /// an ordering constraint and a cycle made of them is not one either.
    values: HashSet<String>,
    /// The specifiers whose value is reached with no function between, which
    /// is the narrower question `runs_before` asks. A bare `import "./x"` is
    /// one because the side effect is the whole point, and a re-export is one
    /// because the binding it forwards is read wherever it lands.
    eager: HashSet<String>,
    /// What each import declaration binds, so that a name read at body depth
    /// can be traced back to the specifier that introduced it.
    bound: Vec<(String, Vec<String>)>,
    /// Every name read with no function between it and the module body.
    read: HashSet<String>,
    /// Local identifier names referenced in type, heritage, enum, export, or
    /// type-observable initializer positions.
    type_refs: HashSet<String>,
    /// Type-observable identifier references per unexported unannotated local declaration.
    local_type_deps: HashMap<String, Vec<String>>,
    /// Type-observable `require`/`import()` specifiers per unexported unannotated local declaration.
    local_type_specs: HashMap<String, Vec<String>>,
    /// The globals whose library this file reaches by naming a *member* of
    /// theirs rather than the global itself. See `GLOBAL_LIBRARY_MEMBERS`.
    members: HashSet<&'static str>,
    /// The specifiers a `new Worker(...)` named, from what the source wrote to
    /// what it resolves as. See `Unit::worker_specs`.
    workers: HashMap<String, String>,
    /// What this file calls the `Worker` it imported from
    /// `node:worker_threads`, which is nearly always `Worker` and is whatever
    /// an `as` renamed it to.
    ///
    /// Without this a program with a `Worker` class of its own would have the
    /// argument of `new Worker("./x")` resolved and compiled as a second entry
    /// point, which is a file loaded because a name collided.
    worker_names: HashSet<String>,
    /// See `Scan::candidates`, `Scan::direct` and `Scan::by_value`.
    candidates: Vec<(String, Span, bool)>,
    direct: Vec<(String, Span, bool)>,
    by_value: bool,
    /// The specifiers an `audioWorklet.addModule(...)` named.
    worklets: HashMap<String, String>,
    /// Functions between here and the top level. A name read inside one is
    /// read when that function is called, which is after every module body
    /// has run.
    depth: usize,
    /// Type annotations between here and the top level. A name in one is not
    /// read at all.
    types: usize,
    /// Type-level or heritage/signature contexts (separate from `types` so
    /// `read` / `body_deps` evaluation ordering is unaffected).
    type_pos: usize,
    sem: &'a Semantic<'a>,
    file: FileId,
    errors: &'e mut Vec<Error>,
}

/// An import/export makes a declaration file a module rather than a global
/// script. Use the AST's module-declaration family so exported declarations
/// cannot be missed when their spelling differs from an export list.
fn is_external_module_indicator(statement: &Statement<'_>) -> bool {
    statement.as_module_declaration().is_some_and(|declaration| {
        !matches!(declaration, ModuleDeclaration::TSNamespaceExportDeclaration(_))
    }) || matches!(statement, Statement::TSImportEqualsDeclaration(declaration)
        if matches!(declaration.module_reference, TSModuleReference::ExternalModuleReference(_)))
}

/// Whether an `import` reaches only for types: the declaration says so, or
/// every specifier on it does. A bare `import "./x"` is a side effect and is
/// never one of these.
fn import_is_type_only(it: &ImportDeclaration<'_>) -> bool {
    if it.import_kind.is_type() {
        return true;
    }
    let Some(specs) = &it.specifiers else { return false };
    !specs.is_empty()
        && specs.iter().all(|s| match s {
            ImportDeclarationSpecifier::ImportSpecifier(s) => s.import_kind.is_type(),
            _ => false,
        })
}

impl<'a> Visit<'a> for Specs<'a, '_> {
    /// An arm a runtime check cannot reach is not walked, so nothing it
    /// imports is collected, resolved, read or parsed. A cross-runtime program
    /// carries one implementation per runtime and this is what makes the other
    /// ones cost nothing: a branch reaching for `bun:sqlite` is not a module
    /// this compiler has to have, because on this target the branch is gone.
    fn visit_if_statement(&mut self, it: &IfStatement<'a>) {
        self.visit_expression(&it.test);
        match self.eval.boolean(&it.test) {
            Some(true) => self.visit_statement(&it.consequent),
            Some(false) => {
                if let Some(alt) = &it.alternate {
                    self.visit_statement(alt);
                }
            }
            None => {
                self.visit_statement(&it.consequent);
                if let Some(alt) = &it.alternate { self.visit_statement(alt); }
            }
        }
    }

    fn visit_conditional_expression(&mut self, it: &ConditionalExpression<'a>) {
        self.visit_expression(&it.test);
        match self.eval.boolean(&it.test) {
            Some(true) => self.visit_expression(&it.consequent),
            Some(false) => self.visit_expression(&it.alternate),
            None => {
                self.visit_expression(&it.consequent);
                self.visit_expression(&it.alternate);
            }
        }
    }

    /// `isBun && (await import("./bun.ts"))`, and the `||` that pairs with it.
    /// Only the side that can still run is walked.
    fn visit_logical_expression(&mut self, it: &LogicalExpression<'a>) {
        let dead_right = match it.operator {
            LogicalOperator::And => self.eval.boolean(&it.left) == Some(false),
            LogicalOperator::Or => self.eval.boolean(&it.left) == Some(true),
            LogicalOperator::Coalesce => false,
        };
        self.visit_expression(&it.left);
        if !dead_right {
            self.visit_expression(&it.right);
        }
    }

    fn visit_ts_external_module_declaration(&mut self, declaration: &TSExternalModuleDeclaration<'a>) {
        if !self.ambient_declarations {
            // In a module this is an augmentation, which names a module the
            // way a type-only import does: `tsc` resolves it whether or not
            // the file imports it, and the merge needs its types loaded.
            let spec = declaration.id.value.to_string();
            self.explicit_type_demands.entry(spec.clone()).or_default().merge(&Demand::All);
            self.push_spec(spec, declaration.id.span, Demand::All);
            self.type_pos += 1;
            walk::walk_ts_external_module_declaration(self, declaration);
            self.type_pos -= 1;
        }
    }

    fn visit_import_declaration(&mut self, it: &ImportDeclaration<'a>) {
        let spec = it.source.value.to_string();
        if let Some(specifiers) = &it.specifiers {
            for specifier in specifiers {
                if let ImportDeclarationSpecifier::ImportSpecifier(named) = specifier
                    && (self.declaration || it.import_kind.is_type() || named.import_kind.is_type()) {
                    self.type_imports.push((spec.clone(), named.imported.name().to_string()));
                }
            }
        }

        if !import_is_type_only(it) {
            self.values.insert(spec.clone());
            match &it.specifiers {
                // `import "./x"` binds nothing and is written for the side
                // effect, so there is no name to trace and the edge stands.
                None => {
                    self.eager.insert(spec.clone());
                }
                Some(specs) => {
                    let locals = specs
                        .iter()
                        .filter(|s| match s {
                            ImportDeclarationSpecifier::ImportSpecifier(s) => {
                                !s.import_kind.is_type()
                            }
                            _ => true,
                        })
                        .map(|s| s.local().name.to_string())
                        .collect();
                    self.bound.push((spec.clone(), locals));
                }
            }
        }
        // What this file calls the class whose constructor names a second
        // entry point. `import { Worker as W }` binds it under `W`, and a
        // program with a `Worker` of its own binds nothing here.
        if matches!(spec.as_str(), "worker_threads" | "node:worker_threads")
            && let Some(specs) = &it.specifiers
        {
            for s in specs {
                if let ImportDeclarationSpecifier::ImportSpecifier(s) = s
                    && s.imported.name() == "Worker"
                {
                    self.worker_names.insert(s.local.name.to_string());
                }
            }
        }
        let demand = demand_for_import(it);
        if it.import_kind.is_type() {
            self.explicit_type_demands.entry(spec.clone()).or_default().merge(&demand);
        } else if let Some(specs) = &it.specifiers {
            for s in specs {
                match s {
                    ImportDeclarationSpecifier::ImportSpecifier(named) => {
                        let mut names = HashSet::default();
                        names.insert(named.imported.name().to_string());
                        let d = Demand::Names(names);
                        if named.import_kind.is_type() {
                            self.explicit_type_demands.entry(spec.clone()).or_default().merge(&d);
                        } else {
                            self.import_bindings.push((spec.clone(), named.local.name.to_string(), d));
                        }
                    }
                    ImportDeclarationSpecifier::ImportDefaultSpecifier(def) => {
                        let mut names = HashSet::default();
                        names.insert("default".to_string());
                        self.import_bindings.push((spec.clone(), def.local.name.to_string(), Demand::Names(names)));
                    }
                    ImportDeclarationSpecifier::ImportNamespaceSpecifier(ns) => {
                        self.import_bindings.push((spec.clone(), ns.local.name.to_string(), Demand::All));
                    }
                }
            }
        }
        self.push_spec(spec, it.source.span, demand);
    }

    /// `new Worker("./work.ts")`, which names a file the way an import does.
    ///
    /// The file behind it is compiled into this binary as an entry point of
    /// its own, so it has to be one this scan can find. Written at the `new`,
    /// it is that file. Handed over as a value, `new Worker(entry)`, it is one
    /// of the files some `new URL("./w.ts", import.meta.url)` in the program
    /// names, and which of them is settled while the program runs.
    ///
    /// The class is known here only by how it was imported, so
    /// `new wt.Worker(...)` and `new builtin.workers.Worker(...)`, where the
    /// module is held as a value, and a `Worker` taken out of one by a
    /// binding, are read by the name: a class of the program's own under it
    /// costs a file loaded and never started, and one whose literal names no
    /// file says nothing.
    fn visit_new_expression(&mut self, it: &NewExpression<'a>) {
        let named = matches!(&it.callee, Expression::Identifier(id) if self.worker_names.contains(id.name.as_str()));
        let member = match &it.callee {
            Expression::StaticMemberExpression(m) => m.property.name == "Worker",
            Expression::Identifier(id) => {
                let declared = id.reference_id.get().and_then(|r| self.sem.scoping().get_reference(r).symbol_id());
                id.name == "Worker"
                    && declared.is_some_and(|s| {
                        let flags = self.sem.scoping().symbol_flags(s);
                        !flags.is_class() && !flags.is_import()
                    })
            }
            _ => false,
        };
        if named || member {
            match worker_arg_of(it) {
                Some((lit, span, relative)) if named => self.worker_arg(lit, span, relative),
                Some((lit, span, relative)) => self.direct.push((lit.to_string(), span, relative)),
                None => self.by_value |= !it.arguments.is_empty(),
            }
        } else if let Some((lit, span)) = meta_url_literal(it) {
            self.candidates.push((lit.to_string(), span, true));
        }
        walk::walk_new_expression(self, it);
    }


    /// A member whose signature and body live in a `lib/` module a global
    /// stands for. `new Date(0).toTemporalInstant()` names no global, so
    /// nothing else here would carry `lib/global/temporal/` and the member would be
    /// undeclared in the one program that wanted it.
    ///
    /// Inside the folded walk above, so a member in a branch this target
    /// cannot reach carries nothing, which is the rule every specifier here
    /// already follows.
    fn visit_static_member_expression(&mut self, it: &StaticMemberExpression<'a>) {
        // `X.prototype.m` is the member's definition site and never a reach
        // for it: there is no prototype object here to read one off, so the
        // only thing that shape can be is the write half of an extension. The
        // library defining these writes it, and a file that carried the
        // library because it defined it would be its own dependency.
        let defining = matches!(
            &it.object,
            Expression::StaticMemberExpression(o) if o.property.name.as_str() == "prototype"
        );
        if !defining
            && let Some(g) = crate::api::global_library_member(it.property.name.as_str())
        {
            self.members.insert(g);
        }
        // `globalThis.navigator` names the global as the bare name does.
        if let Some((root, _)) = global_object(&it.object)
            && root.reference_id.get().is_some_and(|r| self.sem.scoping().get_reference(r).symbol_id().is_none())
            && let Some(name) = crate::api::libs::global_name(it.property.name.as_str())
        {
            self.globals.insert(name);
            if self.type_pos > 0 {
                self.type_globals.insert(name);
            }
        }
        walk::walk_static_member_expression(self, it);
    }

    /// A name read with no function between it and the module body is read
    /// while that body runs. Everything else waits for a call, which is after
    /// every module body in the program has run.
    fn visit_identifier_reference(&mut self, it: &IdentifierReference<'a>) {
        if it.reference_id.get().is_some_and(|r| self.sem.scoping().get_reference(r).symbol_id().is_none())
            && let Some(name) = crate::api::libs::global_name(it.name.as_str())
        {
            self.globals.insert(name);
            if self.type_pos > 0 {
                self.type_globals.insert(name);
            }
        }
        if self.type_pos > 0 {
            self.type_refs.insert(it.name.to_string());
        }
        if self.depth == 0 && self.types == 0 {
            self.read.insert(it.name.to_string());
        }
        walk::walk_identifier_reference(self, it);
    }

    fn visit_function(&mut self, it: &Function<'a>, flags: ScopeFlags) {
        self.depth += 1;
        walk::walk_function(self, it, flags);
        self.depth -= 1;
    }

    fn visit_arrow_function_expression(&mut self, it: &ArrowFunctionExpression<'a>) {
        self.depth += 1;
        walk::walk_arrow_function_expression(self, it);
        self.depth -= 1;
    }

    fn visit_ts_type(&mut self, it: &TSType<'a>) {
        self.types += 1;
        self.type_pos += 1;
        walk::walk_ts_type(self, it);
        self.type_pos -= 1;
        self.types -= 1;
    }

    fn visit_ts_interface_declaration(&mut self, it: &TSInterfaceDeclaration<'a>) {
        self.type_pos += 1;
        walk::walk_ts_interface_declaration(self, it);
        self.type_pos -= 1;
    }

    fn visit_ts_type_alias_declaration(&mut self, it: &TSTypeAliasDeclaration<'a>) {
        self.type_pos += 1;
        walk::walk_ts_type_alias_declaration(self, it);
        self.type_pos -= 1;
    }

    fn visit_ts_class_implements(&mut self, it: &TSClassImplements<'a>) {
        self.type_pos += 1;
        walk::walk_ts_class_implements(self, it);
        self.type_pos -= 1;
    }

    fn visit_class_heritage(&mut self, it: &ClassHeritage<'a>) {
        self.type_pos += 1;
        walk::walk_class_heritage(self, it);
        self.type_pos -= 1;
    }

    fn visit_ts_enum_declaration(&mut self, it: &TSEnumDeclaration<'a>) {
        self.type_pos += 1;
        walk::walk_ts_enum_declaration(self, it);
        self.type_pos -= 1;
    }

    fn visit_ts_import_equals_declaration(&mut self, it: &TSImportEqualsDeclaration<'a>) {
        self.type_pos += 1;
        walk::walk_ts_import_equals_declaration(self, it);
        self.type_pos -= 1;
    }

    fn visit_property_definition(&mut self, it: &PropertyDefinition<'a>) {
        if it.computed {
            let mut col = ExprRefCollector::default();
            col.visit_property_key(&it.key);
            self.record_type_collector(col);
        }
        walk::walk_property_definition(self, it);
    }

    fn visit_method_definition(&mut self, it: &MethodDefinition<'a>) {
        if it.computed {
            let mut col = ExprRefCollector::default();
            col.visit_property_key(&it.key);
            self.record_type_collector(col);
        }
        walk::walk_method_definition(self, it);
    }

    fn visit_accessor_property(&mut self, it: &AccessorProperty<'a>) {
        if it.computed {
            let mut col = ExprRefCollector::default();
            col.visit_property_key(&it.key);
            self.record_type_collector(col);
        }
        walk::walk_accessor_property(self, it);
    }

    fn visit_export_from_declaration(&mut self, it: &ExportFromDeclaration<'a>) {
        let spec = it.source.value.to_string();
        let type_only = it.export_kind.is_type()
            || (!it.specifiers.is_empty()
                && it.specifiers.iter().all(|s| s.export_kind.is_type()));
        let specs: Vec<(String, String, bool)> = it
            .specifiers
            .iter()
            .map(|s| {
                (
                    s.exported.name().to_string(),
                    s.local.name().to_string(),
                    it.export_kind.is_type() || s.export_kind.is_type(),
                )
            })
            .collect();
        let written_pos = self.next_pos();
        self.reexports.push(ReexportEdge {
            spec,
            span: it.source.span,
            type_only,
            written_pos,
            kind: ReexportKind::Named(specs),
            forwarded: Demand::default(),
            activated: false,
            value_attached: false,
        });
    }

    /// `export { a, b }` of bindings the module already has is a live binding
    /// to each, read by whoever imports it and not while this body runs, so a
    /// name it re-exports from another file is no ordering constraint on that
    /// file. tsc-ts's checker re-exports `getTypeOfSymbol` from the module
    /// that imports it back, which is a cycle only a read would close.
    fn visit_export_named_declaration(&mut self, it: &ExportNamedDeclaration<'a>) {
        for sp in &it.specifiers {
            self.type_refs.insert(sp.local.name().to_string());
        }
        self.depth += 1;
        walk::walk_export_named_declaration(self, it);
        self.depth -= 1;
    }

    fn visit_export_all_declaration(&mut self, it: &ExportAllDeclaration<'a>) {
        let spec = it.source.value.to_string();
        let type_only = it.export_kind.is_type();
        let kind = match &it.exported {
            Some(alias) => ReexportKind::Namespace(alias.name().to_string()),
            None => ReexportKind::Star,
        };
        let written_pos = self.next_pos();
        self.reexports.push(ReexportEdge {
            spec,
            span: it.source.span,
            type_only,
            written_pos,
            kind,
            forwarded: Demand::default(),
            activated: false,
            value_attached: false,
        });
    }

    /// `import("pkg").Name` in a type position, which is how a generated
    /// declaration file names a type it did not import at the top.
    ///
    /// A type-only edge: nothing runs on the way and nothing is evaluated, so
    /// it is not in `values` and imposes no order on the bodies. It is still a
    /// dependency, because the name on the right is resolved in that file.
    fn visit_ts_import_type(&mut self, it: &TSImportType<'a>) {
        let spec = it.source.value.to_string();
        // `typeof import("node:zlib")` (no qualifier) names the module object
        // itself, e.g. as the type of a `process.getBuiltinModule` cache: if
        // the builtin is a `lib/node/` source file, its body and exports must
        // be compiled so calls through the typed module resolve at link time.
        if it.qualifier.is_none() && crate::api::libs::node_source(&spec).is_some() {
            self.values.insert(spec.clone());
        }
        let demand = match &it.qualifier {
            Some(q) => {
                let mut names = HashSet::default();
                names.insert(import_type_root_name(q).to_string());
                Demand::Names(names)
            }
            None => Demand::All,
        };
        self.explicit_type_demands.entry(spec.clone()).or_default().merge(&demand);
        self.push_spec(spec, it.source.span, demand);
        walk::walk_ts_import_type(self, it);
    }

    fn visit_import_expression(&mut self, it: &ImportExpression<'a>) {
        match &it.source {
            Expression::StringLiteral(s) => {
                self.values.insert(s.value.to_string());
                self.eager.insert(s.value.to_string());
                self.push_spec(s.value.to_string(), s.span, Demand::All);
            }
            other => self.errors.push(Error::new(
                self.file,
                other.span(),
                "a computed `import()` cannot be resolved ahead of time",
            )),
        }
        walk::walk_import_expression(self, it);
    }

    fn visit_call_expression(&mut self, it: &CallExpression<'a>) {
        if is_add_module(it) {
            self.worklet_arg(it);
        }
        // `serve({ workers, ... })` runs this file on each worker thread up
        // to the call, so the file is an entry point of its own as well.
        if serve_with_workers(it) {
            self.worker_arg(SELF_ENTRY, it.span, true);
        }
        if self.eval.member(&it.callee).is_some_and(|m| matches!(m.lower, crate::api::Lower::Query(_)))
            && let Err(msg) = self.eval.query(it)
        {
            self.errors.push(Error::new(self.file, it.span, msg));
        }
        if let Expression::Identifier(id) = &it.callee {
            // A program that declares its own `require` means that one, not
            // the module loader.
            let shadowed = id
                .reference_id
                .get()
                .and_then(|r| self.sem.scoping().get_reference(r).symbol_id())
                .is_some();
            if id.name == "require" && !shadowed && it.arguments.len() == 1 {
                match it.arguments.first() {
                    Some(Argument::StringLiteral(s)) => {
                        self.values.insert(s.value.to_string());
                        self.eager.insert(s.value.to_string());
                        self.push_spec(s.value.to_string(), s.span, Demand::All);
                    }
                    Some(other) => self.errors.push(Error::new(
                        self.file,
                        other.span(),
                        "a computed `require` cannot be resolved ahead of time",
                    )),
                    None => {}
                }
            }
        }
        // `process.getBuiltinModule("node:module")` (including through an alias
        // like `proc.getBuiltinModule("...")`): if the specifier names a
        // builtin backed by a `lib/node/` source or overlay, pull it into
        // `deps` so its exports exist even without a top-level `import`.
        if let Expression::StaticMemberExpression(m) = it.callee.without_parentheses()
            && m.property.name == "getBuiltinModule"
            && let Some(Argument::StringLiteral(s)) = it.arguments.first()
        {
            let spec = s.value.as_str();
            if crate::api::libs::node_source(spec).is_some()
                || crate::api::normalise_specifier(spec)
                    .and_then(crate::api::libs::node_overlay)
                    .is_some()
            {
                self.values.insert(spec.to_string());
                self.eager.insert(spec.to_string());
                self.push_spec(spec.to_string(), s.span, Demand::All);
            }
        }
        walk::walk_call_expression(self, it);
    }
}

impl<'a> Specs<'a, '_> {
    fn next_pos(&mut self) -> usize {
        let p = self.pos;
        self.pos += 1;
        p
    }

    fn push_spec(&mut self, spec: String, span: Span, demand: Demand) {
        let pos = self.next_pos();
        self.spec_demands.entry(spec.clone()).or_default().merge(&demand);
        self.out.push((spec, span, pos));
    }

    fn record_type_collector(&mut self, col: ExprRefCollector) {
        self.type_refs.extend(col.refs);
        for spec in col.specs {
            self.explicit_type_demands.entry(spec).or_default().merge(&Demand::All);
        }
    }
    /// The file `new Worker(...)` names, in either of the two spellings node
    /// resolves.
    ///
    /// `new Worker("./w.ts")` is relative to the **working directory**, which
    /// is node's documented rule for a bare specifier. There is no working
    /// directory when the program runs, so node's rule is applied where the
    /// compiler is standing instead: `ferrits a/main.ts` and `node a/main.ts`
    /// from the same shell resolve the same file, and so do the two run from
    /// `a`. The oddity that two directories compile two programs is node's own
    /// oddity, that two directories *run* two programs, moved to the only
    /// place an ahead-of-time compiler has to put it.
    ///
    /// `new Worker(new URL("./w.ts", import.meta.url))` is relative to the
    /// file, which is node's other rule and the spelling node's own
    /// documentation recommends for a program that has to run from anywhere.
    /// It is the one `tests/modules/worker` uses, and it is why that
    /// example matches node and bun from any directory.
    ///
    /// A file handed over as a value is not read here: see
    /// `visit_new_expression`.
    fn worker_arg(&mut self, lit: &str, span: Span, relative: bool) {
        // Node's two rules, kept apart. The bare one is relative to the
        // working directory, so it is resolved here, where the compiler's own
        // is the only one there is; the `import.meta.url` one is relative to
        // this file and is left as written, which is what every other
        // specifier in this list already means.
        let resolved = if lit == SELF_ENTRY {
            let own = self.eval.file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            format!("./{own}")
        } else if relative {
            lit.to_string()
        } else {
            absolute(Path::new(lit)).to_string_lossy().into_owned()
        };
        let edge = format!("{ENTRY_EDGE}{resolved}");
        self.values.insert(edge.clone());
        self.workers.insert(worker_key(lit, relative), edge.clone());
        self.push_spec(edge, span, Demand::All);
    }

    /// The file `audioWorklet.addModule(...)` names, under the rules a worker's
    /// has: a page resolves one against its document, and what stands for the
    /// document here is where the program is run from, the bare spelling's
    /// rule; the `import.meta.url` spelling is relative to this file.
    fn worklet_arg(&mut self, it: &CallExpression<'a>) {
        let Some((lit, span, relative)) = worklet_arg_of(it) else {
            let at = it.arguments.first().and_then(|a| a.as_expression());
            self.errors.push(Error::new(
                self.file,
                at.map_or(it.span, |e| e.span()),
                "a worklet's module is written as `\"./p.ts\"` or as \
                      `new URL(\"./p.ts\", import.meta.url)`: it is compiled into this \
                      binary as an entry point of its own, so a specifier the program \
                      computes has nothing to compile"
                    ,
            ));
            return;
        };
        let resolved = if relative {
            lit.to_string()
        } else {
            absolute(Path::new(lit)).to_string_lossy().into_owned()
        };
        let edge = format!("{ENTRY_EDGE}{resolved}");
        self.values.insert(edge.clone());
        self.worklets.insert(worker_key(lit, relative), edge.clone());
        self.push_spec(edge, span, Demand::All);
    }
}

fn demand_for_import(it: &ImportDeclaration<'_>) -> Demand {
    let Some(specs) = &it.specifiers else {
        return Demand::All;
    };
    if specs.is_empty() {
        return Demand::All;
    }
    let mut names = HashSet::default();
    for s in specs {
        match s {
            ImportDeclarationSpecifier::ImportNamespaceSpecifier(_) => return Demand::All,
            ImportDeclarationSpecifier::ImportDefaultSpecifier(_) => {
                names.insert("default".to_string());
            }
            ImportDeclarationSpecifier::ImportSpecifier(named) => {
                names.insert(named.imported.name().to_string());
            }
        }
    }
    Demand::Names(names)
}

#[derive(Default)]
struct ExprRefCollector {
    refs: Vec<String>,
    specs: Vec<String>,
}

impl<'a> Visit<'a> for ExprRefCollector {
    fn visit_identifier_reference(&mut self, it: &IdentifierReference<'a>) {
        self.refs.push(it.name.to_string());
    }

    fn visit_import_expression(&mut self, it: &ImportExpression<'a>) {
        if let Expression::StringLiteral(s) = &it.source {
            self.specs.push(s.value.to_string());
        }
        walk::walk_import_expression(self, it);
    }

    fn visit_call_expression(&mut self, it: &CallExpression<'a>) {
        if let Expression::Identifier(id) = &it.callee
            && id.name == "require"
            && it.arguments.len() == 1
            && let Some(Argument::StringLiteral(s)) = it.arguments.first()
        {
            self.specs.push(s.value.to_string());
        }
        walk::walk_call_expression(self, it);
    }
}

fn collect_binding_names(pattern: &BindingPattern<'_>, out: &mut Vec<String>) {
    match pattern {
        BindingPattern::BindingIdentifier(id) => out.push(id.name.to_string()),
        BindingPattern::ObjectPattern(obj) => {
            for prop in &obj.properties {
                collect_binding_names(&prop.value, out);
            }
            if let Some(rest) = &obj.rest {
                collect_binding_names(&rest.argument, out);
            }
        }
        BindingPattern::ArrayPattern(arr) => {
            for elem in arr.elements.iter().flatten() {
                collect_binding_names(elem, out);
            }
            if let Some(rest) = &arr.rest {
                collect_binding_names(&rest.argument, out);
            }
        }
        BindingPattern::AssignmentPattern(assign) => {
            collect_binding_names(&assign.left, out);
        }
    }
}

fn collect_param_default_refs<'a>(params: &FormalParameters<'a>, col: &mut ExprRefCollector) {
    for p in &params.items {
        if p.type_annotation.is_none()
            && let Some(init) = &p.initializer
        {
            collect_expr_type_refs(init, col);
        }
    }
}

fn collect_fn_type_refs<'a>(f: &Function<'a>, col: &mut ExprRefCollector) {
    collect_param_default_refs(&f.params, col);
    if f.return_type.is_none()
        && let Some(body) = &f.body
    {
        col.visit_function_body(body);
    }
}

fn collect_class_type_refs<'a>(c: &Class<'a>, col: &mut ExprRefCollector) {
    for el in &c.body.body {
        match el {
            ClassElement::PropertyDefinition(p) => {
                if p.type_annotation.is_none()
                    && let Some(v) = &p.value
                {
                    collect_expr_type_refs(v, col);
                }
            }
            ClassElement::AccessorProperty(p) => {
                if p.type_annotation.is_none()
                    && let Some(v) = &p.value
                {
                    collect_expr_type_refs(v, col);
                }
            }
            ClassElement::MethodDefinition(m) => {
                collect_param_default_refs(&m.value.params, col);
                if m.kind != MethodDefinitionKind::Constructor
                    && m.kind != MethodDefinitionKind::Set
                    && m.value.return_type.is_none()
                    && let Some(body) = &m.value.body
                {
                    col.visit_function_body(body);
                }
            }
            _ => {}
        }
    }
}

fn is_const_type_ref(ty: &TSType<'_>) -> bool {
    matches!(
        ty,
        TSType::TSTypeReference(r)
            if matches!(&r.type_name, TSTypeName::IdentifierReference(id) if id.name == "const")
                && r.type_arguments.is_none()
    )
}

fn collect_expr_type_refs<'a>(expr: &Expression<'a>, col: &mut ExprRefCollector) {
    match expr.without_parentheses() {
        Expression::TSAsExpression(a) => {
            if is_const_type_ref(&a.type_annotation) {
                collect_expr_type_refs(&a.expression, col);
            }
        }
        Expression::TSTypeAssertion(a) => {
            if is_const_type_ref(&a.type_annotation) {
                collect_expr_type_refs(&a.expression, col);
            }
        }
        Expression::TSSatisfiesExpression(s) => collect_expr_type_refs(&s.expression, col),
        Expression::TSNonNullExpression(n) => collect_expr_type_refs(&n.expression, col),
        Expression::ArrowFunctionExpression(a) => {
            collect_param_default_refs(&a.params, col);
            if a.return_type.is_none() {
                match &a.body {
                    ArrowFunctionBody::FunctionBody(fb) => col.visit_function_body(fb),
                    other => {
                        if let Some(body_expr) = other.as_expression() {
                            collect_expr_type_refs(body_expr, col);
                        }
                    }
                }
            }
        }
        Expression::FunctionExpression(f) => collect_fn_type_refs(f, col),
        Expression::ClassExpression(c) => collect_class_type_refs(c, col),
        other => col.visit_expression(other),
    }
}

fn collect_namespace_type_deps<'a>(ns: &TSNamespaceDeclaration<'a>, v: &mut Specs<'a, '_>) {
    match &ns.body {
        TSNamespaceDeclarationBody::TSModuleBlock(block) => {
            collect_top_level_type_deps(&block.body, v);
        }
        TSNamespaceDeclarationBody::TSNamespaceDeclaration(inner) => {
            collect_namespace_type_deps(inner, v);
        }
    }
}

fn collect_top_level_type_deps<'a>(stmts: &[Statement<'a>], v: &mut Specs<'a, '_>) {
    for stmt in stmts {
        match stmt {
            Statement::ExportDeclaration(e) => match &e.declaration {
                Declaration::VariableDeclaration(vd) => {
                    for d in &vd.declarations {
                        if d.type_annotation.is_none()
                            && let Some(init) = &d.init
                        {
                            let mut col = ExprRefCollector::default();
                            collect_expr_type_refs(init, &mut col);
                            v.record_type_collector(col);
                        }
                    }
                }
                Declaration::FunctionDeclaration(f) => {
                    let mut col = ExprRefCollector::default();
                    collect_fn_type_refs(f, &mut col);
                    v.record_type_collector(col);
                }
                Declaration::ClassDeclaration(c) => {
                    let mut col = ExprRefCollector::default();
                    collect_class_type_refs(c, &mut col);
                    v.record_type_collector(col);
                }
                Declaration::TSNamespaceDeclaration(ns) => {
                    collect_namespace_type_deps(ns, v);
                }
                _ => {}
            },
            Statement::ExportDefaultDeclaration(e) => {
                let mut col = ExprRefCollector::default();
                match &e.declaration {
                    ExportDefaultDeclarationKind::FunctionDeclaration(f) => {
                        collect_fn_type_refs(f, &mut col);
                    }
                    ExportDefaultDeclarationKind::ClassDeclaration(c) => {
                        collect_class_type_refs(c, &mut col);
                    }
                    ExportDefaultDeclarationKind::TSInterfaceDeclaration(_) => {}
                    other => {
                        if let Some(expr) = other.as_expression() {
                            collect_expr_type_refs(expr, &mut col);
                        }
                    }
                }
                v.record_type_collector(col);
            }
            Statement::TSExportAssignment(e) => {
                let mut col = ExprRefCollector::default();
                collect_expr_type_refs(&e.expression, &mut col);
                v.record_type_collector(col);
            }
            Statement::VariableDeclaration(vd) => {
                for d in &vd.declarations {
                    if d.type_annotation.is_none()
                        && let Some(init) = &d.init
                    {
                        let mut names = Vec::new();
                        collect_binding_names(&d.id, &mut names);
                        if names.is_empty() {
                            continue;
                        }
                        let mut col = ExprRefCollector::default();
                        collect_expr_type_refs(init, &mut col);
                        if col.refs.is_empty() && col.specs.is_empty() {
                            continue;
                        }
                        for name in names {
                            if !col.refs.is_empty() {
                                v.local_type_deps.entry(name.clone()).or_default().extend(col.refs.iter().cloned());
                            }
                            if !col.specs.is_empty() {
                                v.local_type_specs.entry(name).or_default().extend(col.specs.iter().cloned());
                            }
                        }
                    }
                }
            }
            Statement::FunctionDeclaration(f) => {
                if let Some(id) = &f.id {
                    let mut col = ExprRefCollector::default();
                    collect_fn_type_refs(f, &mut col);
                    if !col.refs.is_empty() {
                        v.local_type_deps.entry(id.name.to_string()).or_default().extend(col.refs);
                    }
                    if !col.specs.is_empty() {
                        v.local_type_specs.entry(id.name.to_string()).or_default().extend(col.specs);
                    }
                }
            }
            Statement::ClassDeclaration(c) => {
                if let Some(id) = &c.id {
                    let mut col = ExprRefCollector::default();
                    collect_class_type_refs(c, &mut col);
                    if !col.refs.is_empty() {
                        v.local_type_deps.entry(id.name.to_string()).or_default().extend(col.refs);
                    }
                    if !col.specs.is_empty() {
                        v.local_type_specs.entry(id.name.to_string()).or_default().extend(col.specs);
                    }
                }
            }
            Statement::TSNamespaceDeclaration(ns) => {
                collect_namespace_type_deps(ns, v);
            }
            _ => {}
        }
    }
}

fn import_type_root_name<'a>(q: &TSImportTypeQualifier<'a>) -> &'a str {
    match q {
        TSImportTypeQualifier::Identifier(id) => id.name.as_str(),
        TSImportTypeQualifier::QualifiedName(n) => import_type_root_name(&n.left),
    }
}

/// The first `__proto__` key anywhere in a parsed JSON module, if there is one.
fn proto_key<'a>(program: &'a Program<'a>) -> Option<Span> {
    struct Proto {
        found: Option<Span>,
    }
    impl<'a> Visit<'a> for Proto {
        fn visit_object_property(&mut self, it: &ObjectProperty<'a>) {
            if self.found.is_none() && it.key.static_name().is_some_and(|n| n == "__proto__") {
                self.found = Some(it.key.span());
            }
            walk::walk_object_property(self, it);
        }
    }
    let mut v = Proto { found: None };
    v.visit_program(program);
    v.found
}

/// A file with no type annotations in it, which is every JavaScript spelling.
fn untyped(p: &Path) -> bool {
    p.extension()
        .is_some_and(|e| matches!(e.to_string_lossy().as_ref(), "js" | "jsx" | "mjs" | "cjs"))
}

/// A sibling declaration file sitting directly beside an untyped `.js`/`.mjs`/`.cjs`
/// file. Dual ESM+CJS packages (e.g. Rollup/esbuild builds) routinely emit
/// `Foo.mjs` + `Foo.js` + `Foo.d.ts`, where `resolve_dts` only probes `.d.mts`
/// for `.mjs`.
fn sibling_dts(code: &Path) -> Option<PathBuf> {
    let wants: &[&str] = match code.extension()?.to_str()? {
        "js" | "jsx" => &["d.ts"],
        "mjs" => &["d.mts", "d.ts"],
        "cjs" => &["d.cts", "d.ts"],
        _ => return None,
    };
    let base = code.with_extension("");
    for want in wants {
        let at = base.with_extension(want);
        if at.is_file() {
            return Some(at);
        }
    }
    None
}

/// A path as short as it can be said, which is relative to where the compiler
/// was invoked when that is shorter.
fn shortest(p: &Path) -> String {
    let cwd = std::env::current_dir().unwrap_or_default();
    match p.strip_prefix(&cwd) {
        Ok(r) => r.display().to_string(),
        Err(_) => p.display().to_string(),
    }
}

// -------------------------------------------------------------------- order

/// Dependency-first order, which is the order module bodies run in. A cycle
/// has no such order, and a partial one would run a module's statements before
/// the module it reads from, so it is an error naming the files in it.
///
/// Not every edge is one of those, though, and `runs_before` is what decides.
/// A cycle carrying one edge nothing waits for is broken by cutting *that*
/// edge and walked again, which is what makes the order the right way round:
/// cutting the edge the walk happened to close on would order the two files by
/// which was reached first.
fn order(units: &[Unit<'_>]) -> Result<(Vec<FileId>, Cuts), Error> {
    let mut cut = Cuts::default();
    loop {
        match walk_order(units, &cut, deps_of)? {
            Walked::Order(out) => return Ok((out, cut)),
            Walked::Cut(from, to) => {
                cut.insert((from, to));
            }
        }
    }
}

/// What one pass of the walk found.
enum Walked {
    /// The order, every file after the ones whose bodies it reads.
    Order(Vec<FileId>),
    /// A cycle, and the edge to cut before going round again.
    Cut(FileId, FileId),
}

/// The edges a thread's walk steps over, found the way `order` finds its
/// own but over the edges a module is evaluated for. A ring `order` broke
/// that runs through a type-only import or a declaration is no ring when the
/// program runs, and cutting one of its value edges put the file behind it
/// after its importer where node runs it first. A ring on which every edge is
/// read as the body runs was already refused by `order`.
fn evaluation_cuts(units: &[Unit<'_>]) -> Cuts {
    let mut cut = Cuts::default();
    while let Ok(Walked::Cut(from, to)) = walk_order(units, &cut, evaluated_edges) {
        cut.insert((from, to));
    }
    cut
}

/// One pass of the walk, over the edges `edges` gives each file.
fn walk_order(units: &[Unit<'_>], cut: &Cuts, edges: fn(&[Unit<'_>], FileId) -> Vec<FileId>) -> Result<Walked, Error> {
    #[derive(Clone, Copy, PartialEq)]
    enum Mark {
        None,
        Open,
        Done,
    }
    let kids_of = |id: FileId| -> Vec<FileId> {
        edges(units, id).into_iter().filter(|k| !cut.contains(&(id, *k))).collect()
    };
    let mut mark = vec![Mark::None; units.len()];
    let mut out = Vec::new();
    let mut stack: Vec<(FileId, Vec<FileId>, usize)> = Vec::new();
    let mut path: Vec<FileId> = Vec::new();

    for root in 0..units.len() as FileId {
        if mark[root as usize] != Mark::None {
            continue;
        }
        stack.push((root, kids_of(root), 0));
        mark[root as usize] = Mark::Open;
        path.push(root);
        while let Some((id, kids, i)) = stack.last_mut() {
            if *i < kids.len() {
                let k = kids[*i];
                *i += 1;
                match mark[k as usize] {
                    Mark::Done => {}
                    Mark::Open => {
                        let start = path.iter().position(|f| *f == k).unwrap_or(0);
                        // A cycle closes through something nothing runs for
                        // when any edge on it is one a module body does not
                        // wait for: a declaration file, a type-only import,
                        // the pairing that gives a `.js` its signatures, or an
                        // import whose names are read only inside a function.
                        // None of those is read while the body runs, so there
                        // is no order for the loop to violate and cutting the
                        // edge leaves one.
                        //
                        // Published packages have them and TypeScript allows
                        // them. `ajv/dist/types` and `ajv/dist/compile` each
                        // name the other, which is what stopped Fastify, and
                        // Hono's `context.ts`, `request.ts` and `types.ts`
                        // close the same way through `import type`. A cycle
                        // among files that read each other as they run has no
                        // such edge on it and is still the error it was.
                        let mut ring: Vec<FileId> = path[start..].to_vec();
                        ring.push(k);
                        let loose = ring.windows(2).find(|e| !runs_before(units, e[0], e[1]));
                        if let Some(e) = loose {
                            return Ok(Walked::Cut(e[0], e[1]));
                        }
                        let names: Vec<String> = path[start..]
                            .iter()
                            .chain(std::iter::once(&k))
                            .map(|f| units[*f as usize].display())
                            .collect();
                        let importer = *id;
                        return Err(Error::new(
                            importer,
                            Span::default(),
                            format!("import cycle: {}", names.join(" -> ")),
                        ));
                    }
                    Mark::None => {
                        mark[k as usize] = Mark::Open;
                        path.push(k);
                        stack.push((k, kids_of(k), 0));
                    }
                }
            } else {
                let id = *id;
                mark[id as usize] = Mark::Done;
                out.push(id);
                path.pop();
                stack.pop();
            }
        }
    }
    Ok(Walked::Order(out))
}

/// Every file some worker or worklet evaluates. See `Graph::per_thread`.
fn per_thread(units: &[Unit<'_>], cuts: &Cuts) -> std::collections::BTreeSet<FileId> {
    let mut out: std::collections::BTreeSet<FileId> = Default::default();
    for u in units {
        for (spec, d) in &u.deps {
            if let (true, Dep::File(f)) = (is_worker_key(u, spec), d)
                && !out.contains(f)
            {
                out.extend(evaluation_order(units, cuts, *f));
            }
        }
    }
    out
}

/// The files a module evaluates before its own body: what it imports, in the
/// order the imports are written, and the declaration beside each.
///
/// An edge counts where the module behind it runs on its account. A worker's
/// edge is another thread's first statement, and one the source reaches only
/// for a type is erased before the program runs: node evaluates neither, so a
/// file reached by nothing else has no top level here.
fn evaluated_edges(units: &[Unit<'_>], id: FileId) -> Vec<FileId> {
    let u = &units[id as usize];
    let mut out: Vec<FileId> = Vec::new();
    let mut push = |f: FileId| {
        if f != id && !out.contains(&f) {
            out.push(f);
        }
    };
    if let Some(t) = u.types {
        push(t);
    }
    for (spec, d) in &u.deps {
        if is_worker_key(u, spec) || u.type_deps.contains(spec) {
            continue;
        }
        let (Dep::File(f) | Dep::Napi(_, f)) = d else { continue };
        push(*f);
    }
    out
}

/// See `Graph::evaluation_order`. An edge `order` cut is stepped over here
/// too, and the file behind it is evaluated straight after the file that
/// imports it, before anything importing that one runs: the cut says only
/// that the importer's body does not read it, and a function the importer
/// exports may, called from the top level of a file further up. Deferring it
/// to the end of the walk ran it after the entry point, so a constant it
/// declares was still unset when the entry called through to it.
fn evaluation_order(units: &[Unit<'_>], cuts: &Cuts, root: FileId) -> Vec<FileId> {
    struct Frame {
        id: FileId,
        kids: Vec<FileId>,
        at: usize,
        deferred: Vec<FileId>,
        done: bool,
    }
    let frame = |id: FileId| Frame { id, kids: evaluated_edges(units, id), at: 0, deferred: Vec::new(), done: false };
    let mut seen = vec![false; units.len()];
    let mut out: Vec<FileId> = Vec::new();
    seen[root as usize] = true;
    let mut stack = vec![frame(root)];
    while let Some(top) = stack.last_mut() {
        if let Some(&kid) = top.kids.get(top.at) {
            top.at += 1;
            if cuts.contains(&(top.id, kid)) {
                top.deferred.push(kid);
            } else if !seen[kid as usize] {
                seen[kid as usize] = true;
                stack.push(frame(kid));
            }
            continue;
        }
        if !top.done {
            top.done = true;
            out.push(top.id);
            top.deferred.reverse();
        }
        match top.deferred.pop() {
            Some(kid) if !seen[kid as usize] => {
                seen[kid as usize] = true;
                stack.push(frame(kid));
            }
            Some(_) => {}
            None => {
                stack.pop();
            }
        }
    }
    out
}

/// How `new Worker(...)` named its file: the literal, where the span is, and
/// whether it is relative to this file rather than to the working directory.
///
/// One reader for the loader, the checker and the builder, so the three cannot
/// disagree about which spelling this is or which file it resolved to.
pub fn worker_arg_of<'a>(n: &'a NewExpression<'a>) -> Option<(&'a str, Span, bool)> {
    entry_arg_of(n.arguments.first().and_then(|a| a.as_expression())?)
}

/// The same reading of `audioWorklet.addModule(...)`'s argument, which names
/// its file in the same two spellings.
pub fn worklet_arg_of<'a>(c: &'a CallExpression<'a>) -> Option<(&'a str, Span, bool)> {
    entry_arg_of(c.arguments.first().and_then(|a| a.as_expression())?)
}

/// Whether a call is `x.audioWorklet.addModule(...)`, which is the spelling a
/// worklet's file is found by before anything is typed.
pub fn is_add_module(c: &CallExpression<'_>) -> bool {
    let Expression::StaticMemberExpression(m) = &c.callee else { return false };
    if m.property.name != "addModule" {
        return false;
    }
    matches!(m.object.without_parentheses(), Expression::StaticMemberExpression(o) if o.property.name == "audioWorklet")
}

fn entry_arg_of<'a>(e: &'a Expression<'a>) -> Option<(&'a str, Span, bool)> {
    match e {
        Expression::StringLiteral(s) => Some((s.value.as_str(), s.span, false)),
        Expression::NewExpression(u) if meta_url_self(u) => Some((SELF_ENTRY, u.span, true)),
        Expression::NewExpression(u) => meta_url_literal(u).map(|(lit, span)| (lit, span, true)),
        _ => None,
    }
}

/// What `new URL(import.meta.url)` names as a worker's file: its own.
///
/// Node's spelling for a program that runs itself on a thread, telling the
/// two apart by `isMainThread`. A NUL, which no specifier holds, resolved as
/// the file's own name where the edge is made.
pub const SELF_ENTRY: &str = "\0self";

/// Whether this is `new URL(import.meta.url)`, the file's own address.
fn meta_url_self(u: &NewExpression<'_>) -> bool {
    let Expression::Identifier(id) = &u.callee else { return false };
    if id.name != "URL" || u.arguments.len() != 1 {
        return false;
    }
    let Some(Expression::StaticMemberExpression(m)) = u.arguments[0].as_expression() else {
        return false;
    };
    m.property.name == "url" && matches!(&m.object, Expression::ImportMeta(_))
}

/// The literal a `new URL("./w.ts", import.meta.url)` names, which is node's
/// spelling for a file beside this one, and where it is written.
fn meta_url_literal<'a>(u: &'a NewExpression<'a>) -> Option<(&'a str, Span)> {
    if !meta_url_relative(u) {
        return None;
    }
    match u.arguments.first().and_then(|a| a.as_expression()) {
        Some(Expression::StringLiteral(s)) => Some((s.value.as_str(), s.span)),
        _ => None,
    }
}

/// What a worker's or a worklet's file is filed under in `Unit::deps`, in
/// front of the specifier it resolves as: an edge of its own beside an
/// `import` of the same file. A NUL, which no specifier holds.
pub const ENTRY_EDGE: &str = "\0entry:";

/// `serve({ ..., workers })`: a call to `serve` whose options name a number
/// of threads to answer on.
pub fn serve_with_workers(c: &CallExpression<'_>) -> bool {
    let named = match &c.callee {
        Expression::Identifier(id) => id.name == "serve",
        Expression::StaticMemberExpression(m) => m.property.name == "serve",
        _ => false,
    };
    named
        && matches!(c.arguments.first().and_then(|a| a.as_expression()).map(Expression::without_parentheses),
            Some(Expression::ObjectExpression(o)) if o.properties.iter().any(|p| matches!(p,
                ObjectPropertyKind::ObjectProperty(p) if p.key.static_name().is_some_and(|n| n == "workers"))))
}

/// What that pair is filed under in `Unit::worker_specs`.
///
/// The two spellings resolve differently, so one file writing both of the same
/// string is two entries rather than one that has to pick. The separator is a
/// NUL, which no specifier holds and nothing prints.
pub fn worker_key(lit: &str, file_relative: bool) -> String {
    if file_relative { format!("\0{lit}") } else { lit.to_string() }
}

/// Whether a `new URL(..., import.meta.url)` is what this expression is, which
/// is node's spelling for a path relative to the file rather than to the
/// working directory.
fn meta_url_relative(u: &NewExpression<'_>) -> bool {
    let Expression::Identifier(id) = &u.callee else { return false };
    if id.name != "URL" || u.arguments.len() != 2 {
        return false;
    }
    let Some(Expression::StaticMemberExpression(m)) = u.arguments[1].as_expression() else {
        return false;
    };
    m.property.name == "url" && matches!(&m.object, Expression::ImportMeta(_))
}

/// Whether a resolved specifier of this file's is one a `new Worker` or an
/// `addModule` named: either is an entry point run on a thread of its own,
/// and neither is an edge start-up walks.
fn is_worker_key(u: &Unit<'_>, spec: &str) -> bool {
    u.worker_specs.values().chain(u.worklet_specs.values()).any(|k| k == spec)
}

/// What one file needs collected before it, which is its dependencies and the
/// declaration standing beside each of them.
///
/// A `.js` and its `.d.ts` are one module read in two halves, and the type
/// half is what a name in a signature is resolved against: `parser.d.ts` says
/// `CommandDef` and means the interface `types.d.ts` exports, reached through
/// a specifier naming `./types.js`. Without these edges the declaration is
/// ordered by its code dependencies alone and lands before the declarations it
/// names, which reads as `unknown type` on a package that is perfectly well
/// typed.
fn deps_of(units: &[Unit<'_>], id: FileId) -> Vec<FileId> {
    let u = &units[id as usize];
    let mut v: Vec<FileId> = Vec::new();
    let push = |v: &mut Vec<FileId>, f: FileId| {
        if f != id && !v.contains(&f) {
            v.push(f);
        }
    };
    // The file's own declaration, because `collect_fns` resolves a signature
    // in the declaration's scope rather than in this file's.
    if let Some(d) = u.types {
        push(&mut v, d);
    }
    for (_, d) in &u.deps {
        // An addon's declarations are an edge like any other: the signatures
        // have to be collected before the import that names them is bound.
        let f = match d {
            Dep::File(f) | Dep::Napi(_, f) => f,
            _ => continue,
        };
        if let Some(t) = units[*f as usize].types {
            push(&mut v, t);
        }
        if !v.contains(f) {
            v.push(*f);
        }
    }
    v
}

/// Whether an edge is something a module body has to wait for.
///
/// Four kinds are not. A declaration file has no statements, so nothing runs
/// in it and nothing can run before it. The edge from a `.js` to the
/// declaration that types it is not an import at all: `deps_of` adds it so a
/// signature resolves in the declaration's scope. And an import is one only
/// where the file reads it as it runs, which `body_deps` decides: a type-only
/// import evaluates nothing on the way, and a class named inside a method is
/// reached when that method is called.
///
/// It matters only for cycles. The order these edges impose is still the order
/// types are collected in, which is why `deps_of` keeps them; what they are
/// not is a reason to refuse a program.
fn runs_before(units: &[Unit<'_>], from: FileId, to: FileId) -> bool {
    let f = &units[from as usize];
    if units[to as usize].declaration {
        return false;
    }
    if f.types == Some(to) {
        return false;
    }
    let named = f
        .deps
        .iter()
        .filter(|(_, d)| matches!(d, Dep::File(x) if *x == to))
        .any(|(spec, _)| f.body_deps.contains(spec));
    // An edge with no specifier of its own is the pairing of a *dependency's*
    // declaration, which `deps_of` adds beside the dependency itself. It is
    // the same kind of thing and is not an ordering constraint either.
    named
}

fn absolute(p: &Path) -> PathBuf {
    std::fs::canonicalize(p).unwrap_or_else(|_| {
        if p.is_absolute() {
            p.to_path_buf()
        } else {
            std::env::current_dir().unwrap_or_default().join(p)
        }
    })
}

/// Nearest enclosing directory containing `ferrits.toml` or `package.json`.
fn nearest_package_root(path: &Path) -> Option<PathBuf> {
    let mut cur = path.parent();
    while let Some(dir) = cur {
        if dir.join("ferrits.toml").is_file() || dir.join("package.json").is_file() {
            return Some(absolute(dir));
        }
        if dir.file_name().and_then(|n| n.to_str()) == Some("node_modules") {
            return None;
        }
        cur = dir.parent();
    }
    None
}

/// True when `dts_path` is listed in its enclosing package's `[native].bindings`.
fn is_native_binding_file(dts_path: &Path) -> bool {
    let Some(root) = nearest_package_root(dts_path) else {
        return false;
    };
    let toml_path = root.join("ferrits.toml");
    if !toml_path.is_file() {
        return false;
    }
    let (cfg, _) = crate::config::Config::read(&toml_path);
    if cfg.native.is_empty() {
        return false;
    }
    let target = absolute(dts_path);
    for g in &cfg.native {
        if g.bindings.iter().any(|b| absolute(b) == target) {
            return true;
        }
        for ov in &g.overrides {
            if ov.bindings.iter().any(|b| absolute(b) == target) {
                return true;
            }
        }
    }
    false
}

/// Read the `"name"` field from `package.json` if present, otherwise use the directory name.
fn package_display_name(root: &Path) -> String {
    if let Ok(text) = std::fs::read_to_string(root.join("package.json"))
        && let Ok(val) = serde_json::from_str::<serde_json::Value>(&text)
        && let Some(name) = val.get("name").and_then(|v| v.as_str())
        && !name.is_empty()
    {
        return name.to_string();
    }
    root.file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("native")
        .to_string()
}

/// Stage A native package discovery: inspects evaluated packages in
/// consumer-before-provider order, resolves `[native]`/`[[native]]` conditions
/// against `compilation`, checks `links` uniqueness, and maps native `.d.ts`
/// binding `FileId`s to their resolved native groups.
fn discover_native_packages(
    units: &[Unit<'_>],
    by_path: &HashMap<PathBuf, FileId>,
    order: &[FileId],
    cuts: &Cuts,
    entry: FileId,
    compilation: &mut crate::compilation::Compilation,
) -> (
    Vec<crate::native_config::ResolvedNativeGroup>,
    HashMap<FileId, usize>,
    Vec<String>,
) {
    let runtime_root = absolute(&crate::runtime_dir());
    // Collect all evaluated files (entry + workers + value-imported native .d.ts).
    let mut evaluated: Vec<FileId> = evaluation_order(units, cuts, entry);
    let mut seen_files: HashSet<FileId> = evaluated.iter().copied().collect();
    for f in per_thread(units, cuts) {
        if seen_files.insert(f) {
            evaluated.push(f);
        }
    }
    // Also include `.d.ts` files directly imported as value dependencies of evaluated files.
    let extra_dts: Vec<FileId> = evaluated
        .iter()
        .flat_map(|&f| {
            let u = &units[f as usize];
            u.deps.iter().filter_map(|(spec, d)| {
                if u.type_deps.contains(spec) {
                    return None;
                }
                match d {
                    Dep::File(target) if units[*target as usize].declaration => Some(*target),
                    _ => None,
                }
            })
        })
        .collect();
    for f in extra_dts {
        if seen_files.insert(f) {
            evaluated.push(f);
        }
    }
    // Order consumer-before-provider (reverse of dependency-first `order`).
    let mut ordered_eval: Vec<FileId> = order
        .iter()
        .rev()
        .copied()
        .filter(|f| seen_files.contains(f))
        .collect();
    for f in evaluated {
        if !ordered_eval.contains(&f) {
            ordered_eval.push(f);
        }
    }

    let mut visited_roots: HashSet<PathBuf> = HashSet::default();
    let mut groups: Vec<crate::native_config::ResolvedNativeGroup> = Vec::new();
    let mut bindings: HashMap<FileId, usize> = HashMap::default();
    let mut links_owners: HashMap<String, PathBuf> = HashMap::default();
    let mut errs: Vec<String> = Vec::new();
    let empty_features = std::collections::BTreeSet::new();

    for fid in ordered_eval {
        let u = &units[fid as usize];
        if u.ambient.is_some() || u.path.starts_with(&runtime_root) {
            continue;
        }
        let Some(pkg_root) = nearest_package_root(&u.path) else {
            continue;
        };
        if !visited_roots.insert(pkg_root.clone()) {
            continue;
        }
        let toml_path = pkg_root.join("ferrits.toml");
        if !toml_path.is_file() {
            continue;
        }
        // Reuse already-parsed Config from `compilation.features.packages` when present.
        let (cfg, pkg_features, in_feature_graph) = if let Some(pkg) = compilation.features.packages.get(&pkg_root) {
            (pkg.config.clone(), pkg.enabled.clone(), true)
        } else {
            let (cfg, read_errs) = crate::config::Config::read(&toml_path);
            if !read_errs.is_empty() {
                errs.extend(read_errs);
                continue;
            }
            if let Some((src_path, text)) = &cfg.source {
                compilation.features.sources.insert(src_path.clone(), text.clone());
            }
            (cfg, empty_features.clone(), false)
        };
        if cfg.native.is_empty() {
            continue;
        }
        let pkg_name = package_display_name(&pkg_root);
        for raw_group in &cfg.native {
            let ref_feats = raw_group.referenced_features();
            if !ref_feats.is_empty() {
                if !in_feature_graph {
                    errs.push(format!(
                        "{}: `[native]` references features {:?}, but package `{pkg_name}` is not declared in `[dependencies]`",
                        toml_path.display(),
                        ref_feats
                    ));
                    continue;
                }
                for rf in ref_feats {
                    if !cfg.features.contains_key(rf) {
                        errs.push(format!(
                            "{}: `[native]` references undeclared feature `{rf}`",
                            toml_path.display()
                        ));
                    }
                }
            }
            let mut cpu_err: Option<String> = None;
            let resolved = raw_group.resolve(
                &pkg_root,
                &pkg_name,
                &compilation.target,
                compilation.debug,
                &pkg_features,
                |feat| match compilation.cpu.has_feature(feat) {
                    Ok(v) => v,
                    Err(e) => {
                        cpu_err = Some(e);
                        false
                    }
                },
            );
            if let Some(e) = cpu_err {
                errs.push(format!("{}: {e}", toml_path.display()));
                continue;
            }
            let Some(resolved) = resolved else {
                continue;
            };
            if let Some(reason) = &resolved.unsupported {
                errs.push(format!(
                    "package `{pkg_name}` ({}) is not supported on target `{}`: {reason}",
                    resolved.name,
                    compilation.target.triple.as_deref().unwrap_or(compilation.target.os)
                ));
                continue;
            }
            if let Some(link_name) = &resolved.links {
                if let Some(prev) = links_owners.get(link_name) {
                    if prev != &pkg_root {
                        errs.push(format!(
                            "duplicate native `links = \"{link_name}\"` claimed by both `{}` and `{}`",
                            prev.display(),
                            pkg_root.display()
                        ));
                        continue;
                    }
                } else {
                    links_owners.insert(link_name.clone(), pkg_root.clone());
                }
            }
            let group_idx = groups.len();
            for bpath in &resolved.bindings {
                let canon = absolute(bpath);
                if let Some(&bfid) = by_path.get(&canon) {
                    bindings.insert(bfid, group_idx);
                }
            }
            groups.push(resolved);
        }
    }

    (groups, bindings, errs)
}
