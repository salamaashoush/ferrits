//! The default library: which `lib.*.d.ts` files a program is checked
//! against, following each file's `/// <reference lib="..." />` lines from
//! the one its target names, as `tsc` does.

include!(concat!(env!("OUT_DIR"), "/libs.rs"));

/// The text of one library file by its short name, `es2015.promise`.
pub fn lib(name: &str) -> Option<&'static str> {
    LIBS.iter().find(|(n, _)| *n == name).map(|(_, t)| *t)
}

/// Every library file `entry` reaches, each once, references first.
pub fn closure(entry: &str) -> Vec<(&'static str, &'static str)> {
    let mut out = Vec::new();
    let mut seen = Vec::new();
    visit(entry, &mut seen, &mut out);
    out
}

fn visit(name: &str, seen: &mut Vec<String>, out: &mut Vec<(&'static str, &'static str)>) {
    if seen.iter().any(|s| s == name) {
        return;
    }
    seen.push(name.to_string());
    let Some((short, text)) = LIBS.iter().find(|(n, _)| *n == name) else { return };
    for line in text.lines() {
        let line = line.trim_start();
        if let Some(rest) = line.strip_prefix("/// <reference lib=\"")
            && let Some(referenced) = rest.split('"').next()
        {
            visit(referenced, seen, out);
        }
    }
    out.push((short, text));
}

/// The library a program is checked against: each `@lib` named, or the
/// full default of its target (`GetDefaultLibFileName`), ES2025's when it
/// names none.
pub fn default_libs(target: Option<&str>, libs: &[String]) -> Vec<(&'static str, &'static str)> {
    let alias = |n: &str| match n {
        "es6" => "es2015".to_string(),
        "es7" => "es2016".to_string(),
        other => other.to_string(),
    };
    if !libs.is_empty() {
        let mut out: Vec<(&'static str, &'static str)> = Vec::new();
        for l in libs {
            for f in closure(&alias(&l.to_ascii_lowercase())) {
                if !out.iter().any(|(n, _)| *n == f.0) {
                    out.push(f);
                }
            }
        }
        return out;
    }
    let entry = match target.map(str::to_ascii_lowercase).as_deref() {
        Some("es3" | "es5") => "lib".to_string(),
        Some("es6" | "es2015") => "es6".to_string(),
        Some("esnext") => "esnext.full".to_string(),
        Some(t) if t.starts_with("es20") => format!("{t}.full"),
        _ => "es2025.full".to_string(),
    };
    closure(&entry)
}

struct CachedFile {
    name: String,
    program: &'static oxc_ast::ast::Program<'static>,
    semantic: &'static oxc_semantic::Semantic<'static>,
}

impl CachedFile {
    fn to_source(&self) -> crate::SourceFile<'static> {
        crate::SourceFile {
            name: self.name.clone(),
            program: self.program,
            semantic: self.semantic,
            node_base: 0,
            force_module: false,
        }
    }
}

type LibKey = (Option<String>, Vec<String>);

thread_local! {
    static LIB_CACHE: std::cell::RefCell<rustc_hash::FxHashMap<LibKey, Vec<CachedFile>>> =
        std::cell::RefCell::new(rustc_hash::FxHashMap::default());
    static NODE_TYPES_CACHE: std::cell::RefCell<Option<Vec<CachedFile>>> =
        const { std::cell::RefCell::new(None) };
}

/// The library files `default_libs` names, parsed once per thread and cached
/// for the life of the process so repeated analyses never re-parse or re-leak.
pub fn parse_libs(target: Option<&str>, libs: &[String]) -> Vec<crate::SourceFile<'static>> {
    let key = (target.map(str::to_string), libs.to_vec());
    LIB_CACHE.with(|cache| {
        let mut map = cache.borrow_mut();
        let entry = map.entry(key).or_insert_with(|| {
            let mut out = Vec::new();
            for (name, text) in default_libs(target, libs) {
                let alloc: &'static oxc_allocator::Allocator = Box::leak(Box::default());
                let parsed = oxc_parser::Parser::new(alloc, text, oxc_span::SourceType::d_ts()).parse();
                let program: &'static oxc_ast::ast::Program<'static> = alloc.alloc(parsed.program);
                let semantic = oxc_semantic::SemanticBuilder::new().with_build_nodes(true).build(program).semantic;
                let semantic: &'static oxc_semantic::Semantic<'static> = Box::leak(Box::new(semantic));
                out.push(CachedFile { name: format!("lib.{name}.d.ts"), program, semantic });
            }
            out
        });
        entry.iter().map(CachedFile::to_source).collect()
    })
}

/// Where the bundled declarations of node's surface are named from, so a
/// relative import between them resolves among them.
pub const TYPES_ROOT: &str = "/@ferrits/types";

/// Node's declarations, `@types/node` and the `undici-types` it imports.
///
/// Parsed once per thread and cached for the life of the process. Read for
/// types only: the compiler's own table decides how each member is compiled.
pub fn parse_node_types() -> Vec<crate::SourceFile<'static>> {
    NODE_TYPES_CACHE.with(|cache| {
        let mut slot = cache.borrow_mut();
        let files = slot.get_or_insert_with(|| {
            let mut out = Vec::new();
            for (rel, text) in TYPES {
                let alloc: &'static oxc_allocator::Allocator = Box::leak(Box::default());
                let parsed = oxc_parser::Parser::new(alloc, text, oxc_span::SourceType::d_ts()).parse();
                let program: &'static oxc_ast::ast::Program<'static> = alloc.alloc(parsed.program);
                let semantic = oxc_semantic::SemanticBuilder::new().with_build_nodes(true).build(program).semantic;
                let semantic: &'static oxc_semantic::Semantic<'static> = Box::leak(Box::new(semantic));
                out.push(CachedFile { name: format!("{TYPES_ROOT}/{rel}"), program, semantic });
            }
            out
        });
        files.iter().map(CachedFile::to_source).collect()
    })
}
