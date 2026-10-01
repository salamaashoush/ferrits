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
}

pub fn main(ctx: &Ctx, rest: &[String]) -> bool {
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
                run_case(&libs, &name, &text, &expected, &mut tally, &mut report);
            }
        }
    }
    let out = ctx.root.join("target/gate/tscbase.txt");
    if let Some(dir) = out.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(&out, &report);
    let pct = |a: usize, b: usize| if b == 0 { 0.0 } else { 100.0 * a as f64 / b as f64 };
    println!(
        "{} cases, {} clean ({:.1}%); {} of {} types agree ({:.1}%), {} sites not found",
        tally.cases,
        tally.clean,
        pct(tally.clean, tally.cases),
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
    let strict = opts.get("strict").is_some_and(|v| v == "true") || opts.get("strictnullchecks").is_some_and(|v| v == "true");
    if !strict {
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
    if opts.get("strictnullchecks").is_some_and(|v| v == "false") {
        return Some("not strict".into());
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

/// The default library, parsed once and shared by every case.
struct Libs {
    files: Vec<(String, &'static Program<'static>, &'static Semantic<'static>)>,
}

impl Libs {
    fn load() -> Self {
        let alloc: &'static Allocator = Box::leak(Box::default());
        let mut files = Vec::new();
        for (name, text) in checker::lib_closure("es2024") {
            let program = Parser::new(alloc, text, SourceType::d_ts()).parse().program;
            let program: &'static Program<'static> = alloc.alloc(program);
            let semantic: &'static Semantic<'static> =
                Box::leak(Box::new(SemanticBuilder::new().with_build_nodes(true).build(program).semantic));
            files.push((format!("lib.{name}.d.ts"), program, semantic));
        }
        Libs { files }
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

fn run_case(libs: &Libs, name: &str, text: &str, expected: &str, tally: &mut Tally, report: &mut String) {
    let entries = parse_baseline(expected);
    let alloc = Allocator::default();
    let program = Parser::new(&alloc, text, SourceType::ts()).parse().program;
    let semantic = SemanticBuilder::new().with_build_nodes(true).build(&program).semantic;
    let mut files: Vec<checker::SourceFile<'_>> = libs
        .files
        .iter()
        .map(|(n, p, s)| checker::SourceFile { name: n.clone(), program: p, semantic: s })
        .collect();
    files.push(checker::SourceFile { name: format!("{name}.ts"), program: &program, semantic: &semantic });
    let me = (files.len() - 1) as u32;
    // The nodes a baseline line can be about, in source order, by text.
    let mut nodes: Vec<(u32, String, oxc_syntax::node::NodeId)> = semantic
        .nodes()
        .iter()
        .map(|n| {
            let span = n.kind().span();
            let t = text.get(span.start as usize..span.end as usize).unwrap_or("").replace(['\r', '\n'], "");
            (span.start, t, n.id())
        })
        .collect();
    nodes.sort_by_key(|(start, _, _)| *start);
    let mut c = checker::Checker::new(files);
    let mut clean = true;
    let mut lines = String::new();
    let mut cursor = 0usize;
    for e in &entries {
        let want = e.text.replace(['\r', '\n'], "");
        let found = nodes[cursor..].iter().position(|(_, t, _)| *t == want).map(|i| cursor + i);
        tally.entries += 1;
        let Some(at) = found else {
            tally.unmatched += 1;
            clean = false;
            let _ = writeln!(lines, "  ? {} : {}", e.text, e.ty);
            continue;
        };
        // Several nodes share a span (`x` is an expression and its
        // identifier): any of them answering the type counts.
        let start = nodes[at].0;
        let mut got = None;
        for (s, t, id) in &nodes[at..] {
            if *s != start {
                break;
            }
            if *t != want {
                continue;
            }
            if let Some(ty) = c.type_at_node(me, *id) {
                let shown = c.type_to_string(ty);
                if shown == e.ty {
                    got = Some(shown);
                    break;
                }
                got.get_or_insert(shown);
            }
        }
        cursor = at;
        match got {
            Some(g) if g == e.ty => tally.agree += 1,
            other => {
                clean = false;
                let _ = writeln!(lines, "  ✗ {} : {}  (ours: {})", e.text, e.ty, other.unwrap_or_else(|| "-".into()));
            }
        }
    }
    tally.cases += 1;
    if clean {
        tally.clean += 1;
    } else {
        let _ = writeln!(report, "{name}\n{lines}");
    }
}
