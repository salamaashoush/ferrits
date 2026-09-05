//! The surfaces that are TypeScript rather than a table, under `lib/`, which
//! is two different things.
//!
//! `lib/@tsllvm/` holds this project's own packages: `@tsllvm/tui` and
//! `@tsllvm/gfx`, each an npm package with a `package.json` whose `exports`
//! names its entry points. They are packed into this binary beside the
//! runtime and unpacked with it, and `lib/` is laid out the way
//! `node_modules` is so the resolver can be handed it as one more place to
//! look, after the project's own `node_modules`. A program that installed
//! `@tsllvm/tui`, published or linked from a workspace, gets that copy by
//! the ordinary rules; one that installed nothing gets the embedded copy.
//! `tsllvm:<name>` is how a program spells `@tsllvm/<name>`, and that is
//! the whole of the rule: no table says which subpaths exist, the package
//! does, and a name no package answers falls through to the table of
//! C-backed surfaces under the same prefix, `tsllvm:parallel` and
//! `tsllvm:gfx/raw/*`.
//!
//! `lib/node/` and `lib/global/` are not packages. They are the source
//! behind builtins that happen to be written in TypeScript: `node:test`,
//! `node:timers/promises`, `node:stream/consumers` and the `Temporal`
//! global, each a data structure rather than a syscall and so a file rather
//! than a line per method. A `node:` name never reaches the resolver, the
//! same as `node:fs` does not; the registry below says which of them a file
//! implements, the way `MODULES` says which a table implements.

use std::path::Path;
use std::sync::OnceLock;

/// Node's modules whose implementation is a file under `lib/node/`, by the
/// specifier a program writes.
///
/// `test` carries the prefix because node's
/// does: `require("test")` is `MODULE_NOT_FOUND` there, so the bare name
/// stays a program's own. `timers/promises` and `stream/consumers` take the
/// bare spelling as well, because node resolves those without it.
pub static NODE_SOURCES: &[(&str, &str)] = &[
    ("node:test", "lib/node/test/index.ts"),
    ("node:timers/promises", "lib/node/timers/promises.ts"),
    ("timers/promises", "lib/node/timers/promises.ts"),
    ("node:stream/consumers", "lib/node/stream/consumers.ts"),
    ("stream/consumers", "lib/node/stream/consumers.ts"),
];

/// The globals whose implementation is a file under `lib/global/`.
///
/// `Temporal` is ECMAScript's, so it gets no specifier: a `tsllvm:temporal`
/// would claim a name of the standard's under a prefix that means the
/// opposite. A file naming the global gets the module as a dependency it
/// did not write.
pub static GLOBAL_SOURCES: &[(&str, &str)] = &[("Temporal", "lib/global/temporal/index.ts")];

/// The prefix this project's own packages are spelled under.
pub const PACKAGE_SCOPE: &str = "@tsllvm/";

/// Where the embedded packages are, which the resolver searches after the
/// project's own `node_modules`.
pub fn embedded_root() -> std::path::PathBuf {
    crate::runtime_dir().join("lib")
}

/// The file behind a node module, where a file is what implements it.
pub fn node_source(spec: &str) -> Option<&'static str> {
    NODE_SOURCES.iter().find(|(s, _)| *s == spec).map(|(_, f)| *f)
}

/// The file behind a global, where the name is one.
pub fn global_source(name: &str) -> Option<&'static str> {
    GLOBAL_SOURCES.iter().find(|(n, _)| *n == name).map(|(_, f)| *f)
}

/// The package a specifier in this project's namespace names:
/// `tsllvm:tui/widgets` is `@tsllvm/tui/widgets`.
pub fn package_specifier(spec: &str) -> Option<String> {
    let rest = spec.strip_prefix(crate::api::TSLLVM_NS)?;
    if rest.is_empty() {
        return None;
    }
    Some(format!("{PACKAGE_SCOPE}{rest}"))
}

/// The specifier a file under the unpacked tree answers to, for a message.
///
/// Nothing can be done with a path into a cache directory, and it is a
/// different path on every machine. `rel` is `lib/@tsllvm/tui/widgets.ts`
/// or `lib/node/test/index.ts`.
pub fn display_name(rel: &str) -> Option<String> {
    if let Some((spec, _)) = NODE_SOURCES.iter().find(|(_, f)| *f == rel) {
        return Some((*spec).to_string());
    }
    if let Some((name, _)) = GLOBAL_SOURCES.iter().find(|(_, f)| *f == rel) {
        return Some(format!("the `{name}` global"));
    }
    for (package, exports) in embedded_packages() {
        for (sub, file) in exports {
            if format!("lib/{package}/{}", file.strip_prefix("./").unwrap_or(file)) == rel {
                let name = package.strip_prefix(PACKAGE_SCOPE).unwrap_or(package);
                return Some(if sub == "." {
                    format!("{}{name}", crate::api::TSLLVM_NS)
                } else {
                    format!("{}{name}/{}", crate::api::TSLLVM_NS, &sub[2..])
                });
            }
        }
    }
    None
}

/// Every specifier the embedded packages export, spelled in this project's
/// namespace, for the error that follows a name none of them answers.
pub fn package_specifiers() -> Vec<String> {
    let mut out = Vec::new();
    for (package, exports) in embedded_packages() {
        let name = package.strip_prefix(PACKAGE_SCOPE).unwrap_or(package);
        for (sub, _) in exports {
            out.push(if sub == "." {
                format!("{}{name}", crate::api::TSLLVM_NS)
            } else {
                format!("{}{name}/{}", crate::api::TSLLVM_NS, &sub[2..])
            });
        }
    }
    out
}

/// A package's name and its exports, each a subpath and the file it names.
type Package = (String, Vec<(String, String)>);

/// The embedded packages and what each exports, read once from the
/// unpacked tree. For names in messages only; resolution is the resolver's.
fn embedded_packages() -> &'static [Package] {
    static ALL: OnceLock<Vec<Package>> = OnceLock::new();
    ALL.get_or_init(|| {
        let scope = embedded_root().join(PACKAGE_SCOPE.trim_end_matches('/'));
        let Ok(entries) = std::fs::read_dir(&scope) else { return Vec::new() };
        let mut names: Vec<String> = entries
            .flatten()
            .filter(|e| e.path().join("package.json").is_file())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
            .into_iter()
            .map(|n| {
                let exports = read_exports(&scope.join(&n));
                (format!("{PACKAGE_SCOPE}{n}"), exports)
            })
            .collect()
    })
}

/// `exports` as the embedded packages write it: a string, or an object of
/// subpath to file. A condition object is refused by name here, because an
/// embedded package has one entry point per subpath; a package a program
/// installed may write whatever it likes, and the resolver reads that.
fn read_exports(dir: &Path) -> Vec<(String, String)> {
    let path = dir.join("package.json");
    let text = match std::fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) => crate::fail(&format!("reading {}: {e}", path.display())),
    };
    let doc: serde_json::Value = match serde_json::from_str(&text) {
        Ok(d) => d,
        Err(e) => crate::fail(&format!("{}: {e}", path.display())),
    };
    match doc.get("exports") {
        Some(serde_json::Value::String(file)) => vec![(".".to_string(), file.clone())],
        Some(serde_json::Value::Object(map)) => map
            .iter()
            .map(|(k, v)| match v {
                serde_json::Value::String(file) => (k.clone(), file.clone()),
                _ => crate::fail(&format!(
                    "{}: export `{k}` is not a file; an embedded package names one file per entry point",
                    path.display()
                )),
            })
            .collect(),
        _ => crate::fail(&format!("{}: a package here needs an `exports` naming its entry points", path.display())),
    }
}

/// A package under this module's own name, for the error a program written
/// against the wrong half of a namespace gets.
///
/// `tsllvm:tui` is the terminal
/// and `tsllvm:tui/widgets` is the widget layer, and every class is in the
/// second.
pub fn library_under(module: &str) -> Option<String> {
    let prefix = format!("{module}/");
    package_specifiers().into_iter().find(|n| n.starts_with(&prefix))
}
