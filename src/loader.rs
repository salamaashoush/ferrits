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

use rustc_hash::FxHashMap as HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use oxc_allocator::Allocator;
use oxc_ast::ast::*;
use oxc_ast_visit::{walk, Visit};
use oxc_parser::Parser;
use oxc_semantic::{Semantic, SemanticBuilder};
use oxc_span::{GetSpan, SourceType, Span};
use oxc_syntax::node::NodeId;
use oxc_syntax::symbol::SymbolId;

use crate::infer::Error;

pub type FileId = u32;

/// What one import specifier names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dep {
    File(FileId),
    /// A `node:` module the runtime already implements.
    Builtin(&'static str),
    /// A `.wasm` file, by its index in `Graph::wasm`.
    ///
    /// The bytes are on disk when the compiler runs, so the module's own type
    /// section says what every export is and the functions become code rather
    /// than something an engine reads later. See `src/wasm/`.
    Wasm(u32),
}

/// Where a load spent its time, and on how much.
///
/// Four costs live under one word here and the wrong one gets blamed:
/// reading is syscalls against the page cache, parsing is the file's own
/// bytes, resolving is a `stat` for every candidate path a specifier could
/// have named, and the order is the graph rather than any file in it.
/// `TSLLVM_PHASES` prints the split, and `probes` is the count that says
/// whether a resolver cache would buy anything.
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
    pub probes: usize,
}

impl Timing {
    pub fn total(&self) -> Duration {
        self.read + self.parse + self.semantic + self.renumber + self.scan + self.resolve
            + self.order
    }
}

pub struct Unit<'a> {
    pub path: PathBuf,
    pub source: &'a str,
    pub program: &'a Program<'a>,
    pub semantic: Semantic<'a>,
    /// Added to every symbol id this file's tables hand back, so one
    /// `SymbolId` means one binding in the whole program.
    pub sym_base: usize,
    /// A `.d.ts`: signatures with no code behind them.
    pub declaration: bool,
    /// In the order the specifiers are written, because that is the order a
    /// module's dependencies are evaluated in and a side effect in one of them
    /// is observable.
    pub deps: Vec<(String, Dep)>,
}

impl Unit<'_> {
    /// The name to print for this file, relative to where the compiler was
    /// invoked when that is shorter.
    pub fn dep(&self, spec: &str) -> Option<Dep> {
        self.deps.iter().find(|(s, _)| s == spec).map(|(_, d)| *d)
    }

    pub fn display(&self) -> String {
        let cwd = std::env::current_dir().unwrap_or_default();
        match self.path.strip_prefix(&cwd) {
            Ok(p) => p.display().to_string(),
            Err(_) => self.path.display().to_string(),
        }
    }
}

pub struct Graph<'a> {
    pub units: Vec<Unit<'a>>,
    /// Dependency-first, which is the order module bodies run in.
    pub order: Vec<FileId>,
    /// Every `.wasm` file the program names, in the order they were reached,
    /// which is the order their instantiation runs in.
    pub wasm: Vec<crate::wasm::Instance>,
    pub timing: Timing,
}

impl<'a> Graph<'a> {
    pub fn unit(&self, f: FileId) -> &Unit<'a> {
        &self.units[f as usize]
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
const NODE_BUILTINS: &[&str] = &[
    "assert", "buffer", "child_process", "cluster", "console", "constants", "crypto", "dgram",
    "dns", "domain", "events", "fs", "http", "http2", "https", "module", "net", "os", "path",
    "perf_hooks", "process", "punycode", "querystring", "readline", "repl", "stream",
    "string_decoder", "timers", "tls", "tty", "url", "util", "v8", "vm", "worker_threads", "zlib",
];

/// Extensions this compiler will read as source.
const SOURCE_EXTS: &[&str] = &["ts", "tsx", "mts", "cts", "js", "jsx", "mjs", "cjs"];

/// The one extension that is a module and is not source. A `.wasm` file is
/// parsed by `src/wasm/` and compiled to functions of its own; everything else
/// that is not source is still refused rather than guessed at, which is what
/// the comment on `as_file` about `./data.json` is.
const WASM_EXT: &str = "wasm";

/// Reads the entry file and everything it reaches. The graph comes back even
/// when something failed, because the errors name files and the caller needs
/// their text to print a line under each one.
pub fn load<'a>(entry: &Path, alloc: &'a Allocator) -> (Graph<'a>, Vec<Error>) {
    let mut l = Loader {
        alloc,
        units: Vec::new(),
        by_path: HashMap::default(),
        wasm: Vec::new(),
        by_wasm: HashMap::default(),
        errors: Vec::new(),
        // Node id 0 belongs to no file. A node the semantic builder never
        // reached keeps it, and a lookup with it finds nothing, which is what
        // an unvisited node did before there was more than one file.
        node_base: 1,
        sym_base: 0,
        timing: Timing::default(),
    };

    let entry = absolute(entry);
    if l.add(&entry, None).is_none() {
        return (
            Graph { units: l.units, order: Vec::new(), wasm: l.wasm, timing: l.timing },
            l.errors,
        );
    }

    let mut next = 0;
    while next < l.units.len() {
        let id = next as FileId;
        next += 1;
        let t = Instant::now();
        let specs = {
            let u = &l.units[id as usize];
            specifiers(u.program, &u.semantic, id, &mut l.errors)
        };
        l.timing.scan += t.elapsed();
        l.timing.specifiers += specs.len();
        let dir = l.units[id as usize].path.parent().unwrap_or(Path::new(".")).to_path_buf();
        for (spec, span) in specs {
            if l.units[id as usize].dep(&spec).is_some() {
                continue;
            }
            let dep = l.dep(&dir, &spec, id, span);
            if let Some(d) = dep {
                l.units[id as usize].deps.push((spec, d));
            }
        }
    }

    if !l.errors.is_empty() {
        return (
            Graph { units: l.units, order: Vec::new(), wasm: l.wasm, timing: l.timing },
            l.errors,
        );
    }
    let t = Instant::now();
    let sorted = order(&l.units);
    l.timing.order = t.elapsed();
    match sorted {
        Ok(order) => {
            (Graph { units: l.units, order, wasm: l.wasm, timing: l.timing }, Vec::new())
        }
        Err(e) => (
            Graph { units: l.units, order: Vec::new(), wasm: l.wasm, timing: l.timing },
            vec![e],
        ),
    }
}

struct Loader<'a> {
    alloc: &'a Allocator,
    units: Vec<Unit<'a>>,
    by_path: HashMap<PathBuf, FileId>,
    wasm: Vec<crate::wasm::Instance>,
    by_wasm: HashMap<PathBuf, u32>,
    errors: Vec<Error>,
    node_base: usize,
    sym_base: usize,
    timing: Timing,
}

impl<'a> Loader<'a> {
    fn dep(&mut self, dir: &Path, spec: &str, from: FileId, span: Span) -> Option<Dep> {
        if let Some(m) = builtin(spec) {
            return Some(Dep::Builtin(m));
        }
        let bare = spec.trim_start_matches("node:");
        if spec.starts_with("node:") || (NODE_BUILTINS.contains(&bare) && !spec.starts_with('.')) {
            self.err(from, span, format!("`{spec}` is not one of the node modules this compiler implements"));
            return None;
        }
        let t = Instant::now();
        let resolved = resolve(dir, spec, &mut self.timing.probes);
        self.timing.resolve += t.elapsed();
        let path = match resolved {
            Some(p) => p,
            None => {
                self.err(from, span, format!("cannot resolve `{spec}` from {}", dir.display()));
                return None;
            }
        };
        if path.extension().is_some_and(|e| e == WASM_EXT) {
            return self.add_wasm(&path, from, span).map(Dep::Wasm);
        }
        self.add(&path, Some((from, span))).map(Dep::File)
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
        let id = self.wasm.len() as u32;
        let display = shortest(&path);
        match crate::wasm::parse(&bytes) {
            Ok(module) => {
                self.by_wasm.insert(path, id);
                // Tags are numbered across the whole program: the unwinder
                // carries one number and two modules may each declare a tag
                // zero.
                let tag_base = self.wasm.iter().map(|w| w.module.tags.len() as u32).sum();
                self.wasm.push(crate::wasm::Instance {
                    id,
                    module,
                    path: display,
                    from: (from, span.start, span.end),
                    tag_base,
                });
                Some(id)
            }
            Err(r) => {
                self.err(from, span, format!("{display}: {r}"));
                None
            }
        }
    }

    fn add(&mut self, path: &Path, from: Option<(FileId, Span)>) -> Option<FileId> {
        let path = absolute(path);
        if let Some(id) = self.by_path.get(&path) {
            return Some(*id);
        }
        let t = Instant::now();
        let read = std::fs::read_to_string(&path);
        self.timing.read += t.elapsed();
        let text = match read {
            Ok(s) => s,
            Err(e) => {
                match from {
                    Some((f, span)) => self.err(f, span, format!("{}: {e}", path.display())),
                    None => self.errors.push(Error {
                        file: 0,
                        span: Span::default(),
                        msg: format!("{}: {e}", path.display()),
                    }),
                }
                return None;
            }
        };
        self.timing.bytes += text.len();
        let source: &'a str = self.alloc.alloc_str(&text);

        let mut source_type = SourceType::from_path(&path).unwrap_or_else(|_| SourceType::ts());
        // A `.js` file is ambiguous between a script and a module. Everything
        // this compiler reads is a module unless the extension says otherwise,
        // and `require` parses either way.
        if !source_type.is_commonjs() {
            source_type = source_type.with_module(true);
        }
        let t = Instant::now();
        let parsed = Parser::new(self.alloc, source, source_type).parse();
        self.timing.parse += t.elapsed();
        let id = self.units.len() as FileId;
        if !parsed.diagnostics.is_empty() {
            for d in &parsed.diagnostics {
                let span = d.labels.first().map_or(Span::default(), |l| {
                    Span::new(l.offset(), l.offset() + l.len())
                });
                self.errors.push(Error { file: id, span, msg: d.message.to_string() });
            }
        }
        let program: &'a Program<'a> = self.alloc.alloc(parsed.program);
        // The node table is what makes the renumbering below possible: without
        // it the builder still hands every node an id but keeps no way to
        // reach them all afterwards.
        let t = Instant::now();
        let semantic = SemanticBuilder::new().with_build_nodes(true).build(program).semantic;
        self.timing.semantic += t.elapsed();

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

        self.by_path.insert(path.clone(), id);
        self.units.push(Unit {
            declaration: source_type.is_typescript_definition(),
            path,
            source,
            program,
            semantic,
            sym_base,
            deps: Vec::new(),
        });
        Some(id)
    }

    fn err(&mut self, file: FileId, span: Span, msg: String) {
        self.errors.push(Error { file, span, msg });
    }
}

/// `node:fs` and `fs` name the same module; anything else is not one we have.
fn builtin(spec: &str) -> Option<&'static str> {
    crate::api::normalise(spec)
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

/// A class declaration always has a name. `export default class {}` is the one
/// that need not, and it has no name to hang a layout on, so it keeps the empty
/// one and the collector reports it.
fn named_class<'a>(c: &'a Class<'a>) -> Top<'a> {
    Top::Class(c, c.id.as_ref().map_or("", |id| id.name.as_str()))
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
                Declaration::VariableDeclaration(v) => match class_binding(v) {
                    Some(top) => out.push(top),
                    None => out.push(Top::Stmt(d.declaration.as_statement())),
                },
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
            Statement::VariableDeclaration(v) => match class_binding(v) {
                Some(top) => out.push(top),
                None => out.push(Top::Stmt(s)),
            },
            other => out.push(Top::Stmt(other)),
        }
    }
    out
}

// --------------------------------------------------------------- specifiers

/// Every module this file names, whether by `import`, by `export ... from`, by
/// `import()` or by `require`.
fn specifiers<'a>(
    program: &'a Program<'a>,
    sem: &'a Semantic<'a>,
    file: FileId,
    errors: &mut Vec<Error>,
) -> Vec<(String, Span)> {
    let mut v = Specs { out: Vec::new(), sem, file, errors };
    v.visit_program(program);
    v.out
}

struct Specs<'a, 'e> {
    out: Vec<(String, Span)>,
    sem: &'a Semantic<'a>,
    file: FileId,
    errors: &'e mut Vec<Error>,
}

impl<'a> Visit<'a> for Specs<'a, '_> {
    fn visit_import_declaration(&mut self, it: &ImportDeclaration<'a>) {
        self.out.push((it.source.value.to_string(), it.source.span));
    }

    fn visit_export_from_declaration(&mut self, it: &ExportFromDeclaration<'a>) {
        self.out.push((it.source.value.to_string(), it.source.span));
    }

    fn visit_export_all_declaration(&mut self, it: &ExportAllDeclaration<'a>) {
        self.out.push((it.source.value.to_string(), it.source.span));
    }

    fn visit_import_expression(&mut self, it: &ImportExpression<'a>) {
        match &it.source {
            Expression::StringLiteral(s) => self.out.push((s.value.to_string(), s.span)),
            other => self.errors.push(Error {
                file: self.file,
                span: other.span(),
                msg: "a computed `import()` cannot be resolved ahead of time".into(),
            }),
        }
        walk::walk_import_expression(self, it);
    }

    fn visit_call_expression(&mut self, it: &CallExpression<'a>) {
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
                        self.out.push((s.value.to_string(), s.span));
                    }
                    Some(other) => self.errors.push(Error {
                        file: self.file,
                        span: other.span(),
                        msg: "a computed `require` cannot be resolved ahead of time".into(),
                    }),
                    None => {}
                }
            }
        }
        walk::walk_call_expression(self, it);
    }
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

// --------------------------------------------------------------- resolution

/// `probes` counts every candidate path this asks the filesystem about, which
/// is the cost of resolution rather than the specifier count: a bare specifier
/// walks a `node_modules` chain and each rung is a directory test.
fn resolve(dir: &Path, spec: &str, probes: &mut usize) -> Option<PathBuf> {
    if spec.starts_with('.') || spec.starts_with('/') {
        let p = if spec.starts_with('/') { PathBuf::from(spec) } else { dir.join(spec) };
        return as_file(&p, probes).or_else(|| as_dir(&p, probes));
    }
    from_node_modules(dir, spec, probes)
}

fn is_file(p: &Path, probes: &mut usize) -> bool {
    *probes += 1;
    p.is_file()
}

/// A specifier that names a file, including the TypeScript rule that `./m.js`
/// means the `./m.ts` it was compiled from.
fn as_file(p: &Path, probes: &mut usize) -> Option<PathBuf> {
    let s = p.to_string_lossy().to_string();
    // A `.wasm` file wins over anything spelled from it. The sidecar
    // `add.wasm.d.ts` that lets `tsc` type the import is a candidate for
    // `./add.wasm` under the same rule that finds `./m.d.ts` for `./m`, and
    // taking it would compile the declarations and none of the module.
    if p.extension().is_some_and(|e| e == WASM_EXT) && is_file(p, probes) {
        return Some(p.to_path_buf());
    }
    let mut cands: Vec<PathBuf> = Vec::new();
    for (from, to) in [
        (".js", ".ts"),
        (".js", ".tsx"),
        (".js", ".d.ts"),
        (".mjs", ".mts"),
        (".mjs", ".d.mts"),
        (".cjs", ".cts"),
        (".cjs", ".d.cts"),
        (".jsx", ".tsx"),
    ] {
        if let Some(stem) = s.strip_suffix(from) {
            cands.push(PathBuf::from(format!("{stem}{to}")));
        }
    }
    // The literal path counts only when it is something we can read as source;
    // otherwise `./data.json` would be parsed as TypeScript.
    //
    // It goes before the extensions are appended and after the rewrites above,
    // which is the whole of what `./m.ts` costs to resolve. Appending first
    // asks for `./m.ts.ts` and the seven after it before asking for the file
    // the specifier actually named, so a specifier carrying its own extension
    // cost nine `stat` calls where it now costs one. The rewrites stay ahead
    // of it because `./m.js` means the `./m.ts` it was compiled from, which is
    // what `moduleResolution: nodenext` does and what a published package is
    // written against.
    let ext = p.extension().map(|e| e.to_string_lossy().to_string()).unwrap_or_default();
    if SOURCE_EXTS.contains(&ext.as_str()) || s.ends_with(".d.ts") {
        cands.push(p.to_path_buf());
    }
    for ext in SOURCE_EXTS {
        cands.push(PathBuf::from(format!("{s}.{ext}")));
    }
    for ext in ["d.ts", "d.mts", "d.cts"] {
        cands.push(PathBuf::from(format!("{s}.{ext}")));
    }
    cands.into_iter().find(|c| is_file(c, probes))
}

fn as_dir(p: &Path, probes: &mut usize) -> Option<PathBuf> {
    if is_file(&p.join("package.json"), probes) {
        if let Some(m) = pkg_entry(p, None, probes) {
            return Some(m);
        }
    }
    as_file(&p.join("index"), probes)
}

/// Splits `@scope/pkg/sub/path` into the package and the subpath.
fn split_pkg(spec: &str) -> (String, Option<String>) {
    let parts: Vec<&str> = spec.splitn(if spec.starts_with('@') { 3 } else { 2 }, '/').collect();
    if spec.starts_with('@') && parts.len() >= 2 {
        let pkg = format!("{}/{}", parts[0], parts[1]);
        let sub = parts.get(2).map(|s| (*s).to_string());
        (pkg, sub)
    } else {
        (parts[0].to_string(), parts.get(1).map(|s| (*s).to_string()))
    }
}

fn from_node_modules(dir: &Path, spec: &str, probes: &mut usize) -> Option<PathBuf> {
    let (pkg, sub) = split_pkg(spec);
    let mut here = Some(dir);
    while let Some(d) = here {
        for prefix in [pkg.clone(), format!("@types/{}", pkg.replace('/', "__"))] {
            let root = d.join("node_modules").join(&prefix);
            *probes += 1;
            if !root.is_dir() {
                continue;
            }
            if let Some(p) = pkg_entry(&root, sub.as_deref(), probes) {
                return Some(p);
            }
            if let Some(s) = &sub {
                if let Some(p) =
                    as_file(&root.join(s), probes).or_else(|| as_dir(&root.join(s), probes))
                {
                    return Some(p);
                }
            } else if let Some(p) = as_file(&root.join("index"), probes) {
                return Some(p);
            }
        }
        here = d.parent();
    }
    None
}

/// What a package's own manifest says its entry point is. `exports` wins where
/// it exists, because a package that publishes one has opted out of having its
/// internals reached any other way.
fn pkg_entry(root: &Path, sub: Option<&str>, probes: &mut usize) -> Option<PathBuf> {
    *probes += 1;
    let text = std::fs::read_to_string(root.join("package.json")).ok()?;
    let json = Json::parse(&text)?;
    let key = match sub {
        None => ".".to_string(),
        Some(s) => format!("./{s}"),
    };
    if let Some(exports) = json.get("exports") {
        if let Some(target) = export_target(exports, &key) {
            if let Some(p) = as_file(&root.join(target.trim_start_matches("./")), probes) {
                return Some(p);
            }
        }
    }
    if sub.is_some() {
        return None;
    }
    // An implementation before a declaration: a `.d.ts` alone has nothing to
    // run, and `main` is where the code is.
    for field in ["module", "main", "types", "typings"] {
        if let Some(Json::Str(v)) = json.get(field) {
            if let Some(p) = as_file(&root.join(v.trim_start_matches("./")), probes)
                .or_else(|| as_dir(&root.join(v), probes))
            {
                return Some(p);
            }
        }
    }
    None
}

/// Walks an `exports` entry down to a path, trying our conditions in the order
/// a type-aware ESM consumer would.
fn export_target(exports: &Json, key: &str) -> Option<String> {
    match exports {
        Json::Str(s) if key == "." => Some(s.clone()),
        Json::Arr(xs) => xs.iter().find_map(|x| export_target(x, key)),
        Json::Obj(fields) => {
            let subpaths = fields.iter().any(|(k, _)| k.starts_with('.'));
            if subpaths {
                let v = fields.iter().find(|(k, _)| k == key)?;
                return conditions(&v.1);
            }
            if key == "." {
                conditions(exports)
            } else {
                None
            }
        }
        _ => None,
    }
}

fn conditions(v: &Json) -> Option<String> {
    match v {
        Json::Str(s) => Some(s.clone()),
        Json::Arr(xs) => xs.iter().find_map(conditions),
        Json::Obj(fields) => {
            for want in ["types", "typescript", "import", "module", "node", "require", "default"] {
                if let Some((_, x)) = fields.iter().find(|(k, _)| k == want) {
                    if let Some(s) = conditions(x) {
                        return Some(s);
                    }
                }
            }
            None
        }
        _ => None,
    }
}

// -------------------------------------------------------------------- order

/// Dependency-first order, which is the order module bodies run in. A cycle
/// has no such order, and a partial one would run a module's statements before
/// the module it reads from, so it is an error naming the files in it.
fn order(units: &[Unit<'_>]) -> Result<Vec<FileId>, Error> {
    #[derive(Clone, Copy, PartialEq)]
    enum Mark {
        None,
        Open,
        Done,
    }
    let mut mark = vec![Mark::None; units.len()];
    let mut out = Vec::new();
    let mut stack: Vec<(FileId, Vec<FileId>, usize)> = Vec::new();
    let mut path: Vec<FileId> = Vec::new();

    for root in 0..units.len() as FileId {
        if mark[root as usize] != Mark::None {
            continue;
        }
        stack.push((root, deps_of(&units[root as usize]), 0));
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
                        let names: Vec<String> = path[start..]
                            .iter()
                            .chain(std::iter::once(&k))
                            .map(|f| units[*f as usize].display())
                            .collect();
                        let importer = *id;
                        return Err(Error {
                            file: importer,
                            span: Span::default(),
                            msg: format!("import cycle: {}", names.join(" -> ")),
                        });
                    }
                    Mark::None => {
                        mark[k as usize] = Mark::Open;
                        path.push(k);
                        stack.push((k, deps_of(&units[k as usize]), 0));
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
    Ok(out)
}

fn deps_of(u: &Unit<'_>) -> Vec<FileId> {
    let mut v: Vec<FileId> = Vec::new();
    for (_, d) in &u.deps {
        if let Dep::File(f) = d {
            if !v.contains(f) {
                v.push(*f);
            }
        }
    }
    v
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

// --------------------------------------------------------------------- json

/// Just enough JSON to read a `package.json`. Numbers, booleans and null are
/// parsed and thrown away, because no field this reads is one of them.
#[derive(Debug, Clone)]
pub enum Json {
    Null,
    Str(String),
    Arr(Vec<Json>),
    Obj(Vec<(String, Json)>),
}

impl Json {
    pub fn parse(s: &str) -> Option<Json> {
        let b = s.as_bytes();
        let mut i = 0;
        let v = parse_value(b, &mut i)?;
        Some(v)
    }

    fn get(&self, key: &str) -> Option<&Json> {
        match self {
            Json::Obj(fields) => fields.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }
}

fn skip_ws(b: &[u8], i: &mut usize) {
    while *i < b.len() && (b[*i] as char).is_ascii_whitespace() {
        *i += 1;
    }
}

fn parse_value(b: &[u8], i: &mut usize) -> Option<Json> {
    skip_ws(b, i);
    match *b.get(*i)? {
        b'"' => parse_string(b, i).map(Json::Str),
        b'{' => {
            *i += 1;
            let mut fields = Vec::new();
            loop {
                skip_ws(b, i);
                match *b.get(*i)? {
                    b'}' => {
                        *i += 1;
                        return Some(Json::Obj(fields));
                    }
                    b',' => *i += 1,
                    b'"' => {
                        let k = parse_string(b, i)?;
                        skip_ws(b, i);
                        if *b.get(*i)? != b':' {
                            return None;
                        }
                        *i += 1;
                        fields.push((k, parse_value(b, i)?));
                    }
                    _ => return None,
                }
            }
        }
        b'[' => {
            *i += 1;
            let mut items = Vec::new();
            loop {
                skip_ws(b, i);
                match *b.get(*i)? {
                    b']' => {
                        *i += 1;
                        return Some(Json::Arr(items));
                    }
                    b',' => *i += 1,
                    _ => items.push(parse_value(b, i)?),
                }
            }
        }
        _ => {
            let start = *i;
            while *i < b.len() && !matches!(b[*i], b',' | b'}' | b']') {
                *i += 1;
            }
            if *i == start {
                return None;
            }
            Some(Json::Null)
        }
    }
}

fn parse_string(b: &[u8], i: &mut usize) -> Option<String> {
    if *b.get(*i)? != b'"' {
        return None;
    }
    *i += 1;
    let mut out = String::new();
    loop {
        match *b.get(*i)? {
            b'"' => {
                *i += 1;
                return Some(out);
            }
            b'\\' => {
                *i += 1;
                let c = *b.get(*i)?;
                *i += 1;
                out.push(match c {
                    b'n' => '\n',
                    b't' => '\t',
                    b'r' => '\r',
                    b'b' => '\u{8}',
                    b'f' => '\u{c}',
                    b'u' => {
                        let hex = std::str::from_utf8(b.get(*i..*i + 4)?).ok()?;
                        *i += 4;
                        char::from_u32(u32::from_str_radix(hex, 16).ok()?)?
                    }
                    other => other as char,
                });
            }
            _ => {
                let start = *i;
                while *i < b.len() && b[*i] != b'"' && b[*i] != b'\\' {
                    *i += 1;
                }
                out.push_str(std::str::from_utf8(b.get(start..*i)?).ok()?);
            }
        }
    }
}
