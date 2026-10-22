//! How far `crates/checker` is from `tsc`, measured on `tsc`'s own tests.
//!
//! typescript-go records, for every test under the TypeScript repository's
//! `tests/cases/`, the type `tsc` gives every expression and declared name:
//! `testdata/baselines/reference/submodule/**/*.types`. This runs the
//! checker over the same source and asks it the same questions, matching
//! each baseline line to the node it was written for by its text, in order.
//!
//! `cargo gate tscbase <typescript-go checkout> [filter]`, with the
//! `_submodules/TypeScript` submodule checked out. Cases whose options the
//! checker does not model yet are skipped and counted.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use oxc_allocator::Allocator;
use oxc_ast::ast::Program;
use oxc_parser::Parser;
use oxc_semantic::{Semantic, SemanticBuilder};
use oxc_span::{GetSpan, SourceType};

use crate::ctx::Ctx;

struct Entry {
    text: String,
    ty: String,
}

#[derive(Default)]
struct Tally {
    cases: usize,
    clean: usize,
    skipped: BTreeMap<String, usize>,
    entries: usize,
    agree: usize,
    unmatched: usize,
    /// Each case's share of agreeing types, summed, so one generated case
    /// of twenty thousand lines weighs what any other case does.
    case_share: f64,
}

pub fn main(ctx: &Ctx, rest: &[String]) -> bool {
    // A checker walk over a deeply recursive type is deep; `tsc` runs on a
    // JavaScript stack of the same order.
    let root = ctx.root.clone();
    let rest = rest.to_vec();
    std::thread::Builder::new()
        .stack_size(1 << 30)
        .spawn(move || run(&root, &rest))
        .ok()
        .and_then(|h| h.join().ok())
        .unwrap_or(false)
}

fn run(repo: &Path, rest: &[String]) -> bool {
    let Some(root) = rest.first().map(PathBuf::from) else {
        crate::fatal("tscbase needs a typescript-go checkout");
    };
    let filter = rest.get(1).cloned();
    let cases_dir = root.join("_submodules/TypeScript/tests/cases");
    let baselines = root.join("testdata/baselines/reference/submodule");
    if !cases_dir.is_dir() {
        crate::fatal("the checkout's _submodules/TypeScript is not checked out");
    }
    let mut cases = Vec::new();
    for group in ["compiler", "conformance"] {
        collect(&cases_dir.join(group), &mut cases);
    }
    cases.sort();
    let libs = Libs::load();
    let mut tally = Tally::default();
    let mut report = String::new();
    for case in cases {
        let name = case.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
        if filter.as_ref().is_some_and(|f| !name.contains(f.as_str())) {
            continue;
        }
        let group = if case.to_string_lossy().contains("/conformance/") { "conformance" } else { "compiler" };
        let baseline = baselines.join(group).join(format!("{name}.types"));
        let Ok(text) = std::fs::read_to_string(&case) else { continue };
        match skip_reason(&text, &baseline) {
            Some(why) => *tally.skipped.entry(why).or_default() += 1,
            None => {
                let Ok(expected) = std::fs::read_to_string(&baseline) else { continue };
                let opts = options(&text);
                let strict_option = |name: &str| opts.get(name).map_or(opts.get("strict").is_none_or(|v| v != "false"), |v| v == "true");
                let checker_options = checker::Options {
                    no_unchecked_indexed_access: opts.get("nouncheckedindexedaccess").is_some_and(|v| v == "true"),
                    no_implicit_any: strict_option("noimplicitany"),
                    strict_property_initialization: strict_option("strictpropertyinitialization"),
                    assertions_keep_impossible: false,
                    brand_tests_keep_lookalikes: false,
                    string_objects: false,
                    closure_assignments_keep_declared: false,
                };
                let lib_files = libs.for_case(&opts);
                run_case(&lib_files, &name, &text, &expected, checker_options, &mut tally, &mut report);
            }
        }
    }
    let out = repo.join("target/gate/tscbase.txt");
    if let Some(dir) = out.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(&out, &report);
    let pct = |a: usize, b: usize| if b == 0 { 0.0 } else { 100.0 * a as f64 / b as f64 };
    println!(
        "{} cases, {} clean ({:.1}%), {:.1}% per case; {} of {} types agree ({:.1}%), {} sites not found",
        tally.cases,
        tally.clean,
        pct(tally.clean, tally.cases),
        if tally.cases == 0 { 0.0 } else { 100.0 * tally.case_share / tally.cases as f64 },
        tally.agree,
        tally.entries,
        pct(tally.agree, tally.entries),
        tally.unmatched
    );
    for (why, n) in &tally.skipped {
        println!("  skipped {n}: {why}");
    }
    println!("{}", out.display());
    true
}

fn collect(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            collect(&p, out);
        } else if p.extension().is_some_and(|x| x == "ts") && !p.to_string_lossy().ends_with(".d.ts") {
            out.push(p);
        }
    }
}

/// Why a case is not one the checker models yet, or nothing.
fn skip_reason(text: &str, baseline: &Path) -> Option<String> {
    if !baseline.is_file() {
        return Some("no single baseline (option variants)".into());
    }
    let opts = options(text);
    if opts.contains_key("filename") {
        return Some("several files".into());
    }
    // tsgo's `strict` is on unless a case turns it off, and
    // `strictNullChecks` follows it unless named itself.
    let strict_null_checks = opts.get("strictnullchecks").map_or(opts.get("strict").is_none_or(|v| v != "false"), |v| v == "true");
    if !strict_null_checks {
        return Some("not strict".into());
    }
    for unsupported in ["jsx", "allowjs", "checkjs", "experimentaldecorators", "isolateddeclarations"] {
        if opts.contains_key(unsupported) {
            return Some(format!("@{unsupported}"));
        }
    }
    if opts.get("exactoptionalpropertytypes").is_some_and(|v| v == "true") {
        return Some("@exactOptionalPropertyTypes".into());
    }
    None
}

/// The `// @name: value` lines at the top of a case, names lowercased.
fn options(text: &str) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for line in text.lines() {
        let l = line.trim();
        let Some(rest) = l.strip_prefix("//") else { continue };
        let rest = rest.trim_start();
        let Some(rest) = rest.strip_prefix('@') else { continue };
        let Some((k, v)) = rest.split_once(':') else { continue };
        out.insert(k.trim().to_ascii_lowercase(), v.trim().to_ascii_lowercase());
    }
    out
}

/// The default library files, each parsed once and shared by every case
/// that names it.
struct Libs {
    alloc: &'static Allocator,
    parsed: std::cell::RefCell<std::collections::HashMap<&'static str, (&'static Program<'static>, &'static Semantic<'static>)>>,
}

impl Libs {
    fn load() -> Self {
        Libs { alloc: Box::leak(Box::default()), parsed: std::cell::RefCell::default() }
    }

    /// The files a case is checked against, from its `@target` and `@lib`.
    fn for_case(&self, opts: &BTreeMap<String, String>) -> Vec<(String, &'static Program<'static>, &'static Semantic<'static>)> {
        let libs: Vec<String> = opts
            .get("lib")
            .map(|v| v.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect())
            .unwrap_or_default();
        let target = opts.get("target").map(String::as_str);
        let mut out = Vec::new();
        if opts.get("nolib").is_some_and(|v| v == "true") {
            return out;
        }
        for (name, text) in checker::default_libs(target, &libs) {
            let mut parsed = self.parsed.borrow_mut();
            let (p, s) = *parsed.entry(name).or_insert_with(|| {
                let program = Parser::new(self.alloc, text, SourceType::d_ts()).parse().program;
                let program: &'static Program<'static> = self.alloc.alloc(program);
                let semantic: &'static Semantic<'static> =
                    Box::leak(Box::new(SemanticBuilder::new().with_build_nodes(true).build(program).semantic));
                (program, semantic)
            });
            out.push((format!("lib.{name}.d.ts"), p, s));
        }
        out
    }
}

fn parse_baseline(text: &str) -> Vec<Entry> {
    let mut out = Vec::new();
    let mut in_file = false;
    for line in text.lines() {
        let line = line.trim_end_matches('\r');
        if line.starts_with("=== ") {
            in_file = true;
            continue;
        }
        if !in_file {
            continue;
        }
        let Some(rest) = line.strip_prefix('>') else { continue };
        let Some((text, ty)) = rest.rsplit_once(" : ") else { continue };
        if text.trim().is_empty() {
            continue;
        }
        out.push(Entry { text: text.to_string(), ty: ty.to_string() });
    }
    out
}

fn run_case(libs: &[(String, &'static Program<'static>, &'static Semantic<'static>)], name: &str, text: &str, expected: &str, opts: checker::Options, tally: &mut Tally, report: &mut String) {
    if std::env::var_os("TSCBASE_TRACE").is_some() {
        eprintln!("{name}");
    }
    let entries = parse_baseline(expected);
    let alloc = Allocator::default();
    let parsed = Parser::new(&alloc, text, SourceType::ts()).parse();
    // A case oxc cannot parse cleanly is tsc's error recovery against
    // oxc's, which no checker change moves.
    if parsed.fatal_error || !parsed.diagnostics.is_empty() {
        *tally.skipped.entry("oxc syntax errors".into()).or_default() += 1;
        return;
    }
    let program = parsed.program;
    let semantic = SemanticBuilder::new().with_build_nodes(true).build(&program).semantic;
    let mut files: Vec<checker::SourceFile<'_>> = libs
        .iter()
        .map(|(n, p, s)| checker::SourceFile { name: n.clone(), program: p, semantic: s, node_base: 0, force_module: false })
        .collect();
    files.push(checker::SourceFile { name: format!("{name}.ts"), program: &program, semantic: &semantic, node_base: 0, force_module: false });
    let me = (files.len() - 1) as u32;
    // Every node by its text, each distinct span once, in oxc's node order,
    // which is pre-order as the baseline's walk is: the k-th line about a
    // text is the k-th span with that text.
    let mut by_text: std::collections::HashMap<String, Vec<(u32, u32, Vec<oxc_syntax::node::NodeId>)>> = std::collections::HashMap::new();
    let nodes = semantic.nodes();
    for n in nodes.iter() {
        // A node in type syntax is not one the baseline asks about
        // (`isPartOfTypeNode`), and would take another's place in the count.
        // A name is judged by `isPartOfTypeNode` itself: a parameter's or a
        // property's name inside a function type or a type literal is
        // written out, the name of a type it references is not.
        let skip = match n.kind() {
            oxc_ast::AstKind::IdentifierName(_)
            | oxc_ast::AstKind::IdentifierReference(_)
            | oxc_ast::AstKind::BindingIdentifier(_)
            | oxc_ast::AstKind::TSIndexSignatureName(_) => {
                is_part_of_type_node(nodes, n.id()) || has_no_value_meaning(nodes, n.id())
            }
            // `isExpressionNode`: a qualified name a type query reads, and
            // a `this` it starts with, are expressions.
            oxc_ast::AstKind::TSQualifiedName(_) | oxc_ast::AstKind::ThisExpression(_) if in_type_query_name(nodes, n.id()) => false,
            // A `this` parameter's name is a declaration's name.
            oxc_ast::AstKind::TSThisParameter(_) => false,
            k => is_type_syntax(k) || is_never_written(k) || nodes.ancestor_kinds(n.id()).any(is_type_syntax),
        };
        if skip {
            continue;
        }
        let span = match n.kind() {
            oxc_ast::AstKind::TSThisParameter(p) => p.this_span,
            k => k.span(),
        };
        let t = text.get(span.start as usize..span.end as usize).unwrap_or("").replace(['\r', '\n'], "");
        let spans = by_text.entry(t).or_default();
        match spans.iter_mut().find(|(s, e, _)| *s == span.start && *e == span.end) {
            Some((_, _, ids)) => ids.push(n.id()),
            None => spans.push((span.start, span.end, vec![n.id()])),
        }
    }
    let mut taken: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    let mut c = checker::Checker::new(files);
    c.options = opts;
    let mut clean = true;
    let mut lines = String::new();
    let mut agreed = 0usize;
    for e in &entries {
        let want = e.text.replace(['\r', '\n'], "");
        tally.entries += 1;
        let k = taken.entry(want.clone()).or_default();
        let Some((_, _, ids)) = by_text.get(&want).and_then(|v| v.get(*k)) else {
            tally.unmatched += 1;
            clean = false;
            let _ = writeln!(lines, "  ? {} : {}", e.text, e.ty);
            continue;
        };
        *k += 1;
        // Several nodes share a span (`x` is an expression and its
        // identifier): any of them answering the type counts.
        let mut got = None;
        for id in ids {
            if let Some(ty) = c.type_at_node(me, *id) {
                let shown = c.type_to_string_at(ty, me, *id);
                if shown == e.ty {
                    got = Some(shown);
                    break;
                }
                got.get_or_insert(shown);
            }
        }
        match got {
            Some(g) if g == e.ty => {
                tally.agree += 1;
                agreed += 1;
            }
            other => {
                clean = false;
                let _ = writeln!(lines, "  ✗ {} : {}  (ours: {})", e.text, e.ty, other.unwrap_or_else(|| "-".into()));
            }
        }
    }
    tally.cases += 1;
    tally.case_share += if entries.is_empty() { 1.0 } else { agreed as f64 / entries.len() as f64 };
    if clean {
        tally.clean += 1;
    } else {
        let _ = writeln!(report, "{name}\n{lines}");
    }
}

/// Whether a node is the name a `typeof` reads, or a left part of it.
fn in_type_query_name(nodes: &oxc_semantic::AstNodes<'_>, id: oxc_syntax::node::NodeId) -> bool {
    let mut at = id;
    loop {
        match nodes.parent_kind(at) {
            oxc_ast::AstKind::TSQualifiedName(_) => at = nodes.parent_id(at),
            oxc_ast::AstKind::TSTypeQuery(_) => return true,
            _ => return false,
        }
    }
}

/// `isPartOfTypeNode` for a name.
fn is_part_of_type_node(nodes: &oxc_semantic::AstNodes<'_>, id: oxc_syntax::node::NodeId) -> bool {
    use oxc_ast::AstKind as K;
    let parent = nodes.parent_id(id);
    match nodes.kind(parent) {
        K::TSQualifiedName(q) if q.right.node_id() == id => is_part_of_type_node_in_parent(nodes, parent),
        _ => is_part_of_type_node_in_parent(nodes, id),
    }
}

/// `isPartOfTypeNodeInParent`.
fn is_part_of_type_node_in_parent(nodes: &oxc_semantic::AstNodes<'_>, id: oxc_syntax::node::NodeId) -> bool {
    use oxc_ast::AstKind as K;
    match nodes.parent_kind(id) {
        K::TSTypeQuery(_) => false,
        K::TSImportType(_) => true,
        K::TSInterfaceHeritage(_) | K::TSClassImplements(_) => true,
        k => is_type_syntax(k) && !matches!(k, K::TSTypeAnnotation(_) | K::TSTypeParameterDeclaration(_) | K::TSTypeParameterInstantiation(_)),
    }
}

/// A declaration's name with no value meaning (`getMeaningFromDeclaration`):
/// an interface's or a type parameter's.
fn has_no_value_meaning(nodes: &oxc_semantic::AstNodes<'_>, id: oxc_syntax::node::NodeId) -> bool {
    match nodes.parent_kind(id) {
        oxc_ast::AstKind::TSInterfaceDeclaration(_) | oxc_ast::AstKind::TSTypeParameter(_) => true,
        oxc_ast::AstKind::TSNamespaceDeclaration(n) => !namespace_is_instantiated(n),
        _ => false,
    }
}

/// `getModuleInstanceState(...) == ModuleInstanceStateInstantiated`: a
/// namespace holding only types, const enums and namespaces like itself
/// declares no value.
fn namespace_is_instantiated(n: &oxc_ast::ast::TSNamespaceDeclaration<'_>) -> bool {
    use oxc_ast::ast::{Declaration, Statement, TSNamespaceDeclarationBody};
    let statements = match &n.body {
        TSNamespaceDeclarationBody::TSModuleBlock(block) => &block.body,
        TSNamespaceDeclarationBody::TSNamespaceDeclaration(inner) => return namespace_is_instantiated(inner),
    };
    let declaration_is_instantiated = |d: &Declaration<'_>| match d {
        Declaration::TSInterfaceDeclaration(_) | Declaration::TSTypeAliasDeclaration(_) => false,
        Declaration::TSEnumDeclaration(e) => !e.r#const,
        Declaration::TSNamespaceDeclaration(inner) => namespace_is_instantiated(inner),
        _ => true,
    };
    statements.iter().any(|s| match s {
        Statement::ExportDeclaration(e) => declaration_is_instantiated(&e.declaration),
        other => match other.as_declaration() {
            Some(d) => declaration_is_instantiated(d),
            None => !matches!(other, Statement::EmptyStatement(_)),
        },
    })
}

/// A node tsc's type writer never writes, being neither an expression, an
/// identifier nor a declaration's name, whose text could still match one
/// that it does: `var { x } = o` beside `({ x } = o)`.
fn is_never_written(k: oxc_ast::AstKind<'_>) -> bool {
    use oxc_ast::AstKind as K;
    matches!(
        k,
        K::VariableDeclarator(_)
            | K::AssignmentPattern(_)
            | K::BindingProperty(_)
            | K::BindingRestElement(_)
            | K::ObjectPattern(_)
            | K::ArrayPattern(_)
            | K::FormalParameter(_)
            | K::FormalParameterRest(_)
            | K::ObjectProperty(_)
            | K::PropertyDefinition(_)
            | K::MethodDefinition(_)
            | K::AccessorProperty(_)
            | K::TSEnumMember(_)
            | K::ImportSpecifier(_)
            | K::ExportSpecifier(_)
            | K::AssignmentTargetPropertyProperty(_)
            | K::AssignmentTargetPropertyIdentifier(_)
    )
}

fn is_type_syntax(k: oxc_ast::AstKind<'_>) -> bool {
    use oxc_ast::AstKind as K;
    matches!(
        k,
        K::TSTypeAnnotation(_)
            | K::TSTypeLiteral(_)
            | K::TSFunctionType(_)
            | K::TSConstructorType(_)
            | K::TSTupleType(_)
            | K::TSUnionType(_)
            | K::TSIntersectionType(_)
            | K::TSArrayType(_)
            | K::TSTypeReference(_)
            | K::TSTypeQuery(_)
            | K::TSIndexedAccessType(_)
            | K::TSConditionalType(_)
            | K::TSMappedType(_)
            | K::TSTypeOperator(_)
            | K::TSTypeParameterInstantiation(_)
            | K::TSTypeParameterDeclaration(_)
            | K::TSInterfaceHeritage(_)
            | K::TSClassImplements(_)
            | K::TSTypePredicate(_)
            | K::TSLiteralType(_)
            | K::TSTemplateLiteralType(_)
            | K::TSImportType(_)
            | K::TSParenthesizedType(_)
            | K::TSNamedTupleMember(_)
    )
}
