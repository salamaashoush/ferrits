//! The `tsllvm:` realm, read off the compiler rather than probed.
//!
//! Node has no oracle for a surface this project invented, so the surface is
//! enumerated from the API table the gate already links, and the verdict is
//! the table's own: a member whose lowering is `Todo` or `Refused` is
//! declared and not built, with the sentence a program is told, and every
//! other lowering is built. `just abi` is what holds those lowerings to
//! helpers that exist, so the verdict is as good as the table.
//!
//! The half of the namespace that is TypeScript under `lib/@tsllvm/` has no
//! table: a package's `exports` names its entry points and each entry point's
//! `export` declarations are the surface, built by construction since they are
//! compiled with the program that imports them.

use std::path::Path;

use tsllvm::api::{self, Lower, MODULES, MODULE_CLASSES};

use super::verdicts::Verdict;
use super::Row;

pub fn rows(root: &Path) -> Vec<Row> {
    let mut out = Vec::new();
    for module in MODULES.iter().filter(|m| m.starts_with(api::TSLLVM_NS)) {
        push_surface(&mut out, module, module);
        for (m, classes) in MODULE_CLASSES {
            if m != module {
                continue;
            }
            for class in *classes {
                push_surface(&mut out, module, class);
                push_surface(&mut out, module, &format!("{class}.prototype"));
            }
        }
    }
    out.extend(packages(root));
    out
}

fn push_surface(out: &mut Vec<Row>, group: &str, surface: &str) {
    for m in api::members_of(surface) {
        if m.is_setter {
            continue;
        }
        let (verdict, reason) = match &m.lower {
            Lower::Todo => (Verdict::Declared, format!("`{}` is declared and not built yet", qualified(surface, m.name))),
            Lower::Refused(why) => {
                (Verdict::Declared, format!("`{}` is declared and not built: {why}", qualified(surface, m.name)))
            }
            _ => (Verdict::Built, String::new()),
        };
        out.push(Row {
            realm: "tsllvm",
            group: group.to_string(),
            surface: surface.to_string(),
            targets: std::collections::BTreeMap::new(),
            name: m.name.to_string(),
            kind: if m.is_property { "value" } else { "method" }.to_string(),
            verdict,
            reason,
            edition: None,
            proposal: None,
            engines: Vec::new(),
            source: "table",
        });
    }
}

fn qualified(surface: &str, name: &str) -> String {
    let bare = surface.strip_prefix(api::TSLLVM_NS).unwrap_or(surface);
    format!("{bare}.{name}")
}

/// The embedded packages' exports, from `lib/@tsllvm/<name>/package.json` and
/// the `export` declarations of each entry point.
fn packages(root: &Path) -> Vec<Row> {
    let mut out = Vec::new();
    let scope = root.join("lib/@tsllvm");
    let Ok(entries) = std::fs::read_dir(&scope) else { return out };
    let mut names: Vec<String> = entries.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    names.sort();
    for name in names {
        let dir = scope.join(&name);
        let Ok(text) = std::fs::read_to_string(dir.join("package.json")) else { continue };
        let Ok(doc) = serde_json::from_str::<serde_json::Value>(&text) else { continue };
        let exports: Vec<(String, String)> = match doc.get("exports") {
            Some(serde_json::Value::String(f)) => vec![(".".to_string(), f.clone())],
            Some(serde_json::Value::Object(map)) => {
                map.iter().filter_map(|(k, v)| v.as_str().map(|f| (k.clone(), f.to_string()))).collect()
            }
            _ => Vec::new(),
        };
        for (sub, file) in exports {
            let specifier = if sub == "." {
                format!("{}{name}", api::TSLLVM_NS)
            } else {
                format!("{}{name}/{}", api::TSLLVM_NS, sub.trim_start_matches("./"))
            };
            let path = dir.join(file.trim_start_matches("./"));
            let Ok(source) = std::fs::read_to_string(&path) else { continue };
            for (export, kind) in exported_names(&source) {
                out.push(Row {
                    realm: "tsllvm",
                    group: specifier.clone(),
                    surface: specifier.clone(),
                    name: export,
                    kind,
                    verdict: Verdict::Built,
                    reason: String::new(),
                    edition: None,
                    proposal: None,
                    engines: Vec::new(),
                    source: "package",
                    targets: std::collections::BTreeMap::new(),
                });
            }
        }
    }
    out
}

/// Every name a TypeScript file exports, with what kind of thing it is. A
/// line scan rather than a parse: the files are this project's own and are
/// written one declaration per line, and a re-export list is one line too.
fn exported_names(source: &str) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    for line in source.lines() {
        let line = line.trim_start();
        let Some(rest) = line.strip_prefix("export ") else { continue };
        let rest = rest.trim_start();
        if let Some(list) = rest.strip_prefix('{') {
            // `export { a, b as c } from "./x";` or `export { a, b };`
            let Some(end) = list.find('}') else { continue };
            for item in list[..end].split(',') {
                let item = item.trim();
                if item.is_empty() || item.starts_with("type ") {
                    continue;
                }
                let name = item.rsplit(" as ").next().unwrap_or(item).trim();
                if !name.is_empty() {
                    out.push((name.to_string(), "export".to_string()));
                }
            }
            continue;
        }
        let words: Vec<&str> = rest.split_whitespace().collect();
        let (kind, idx) = match words.as_slice() {
            ["default", ..] | ["type", ..] | ["interface", ..] | ["*", ..] => continue,
            ["abstract", "class", ..] => ("class", 2),
            ["async", "function", ..] => ("function", 2),
            ["class", ..] => ("class", 1),
            ["function", ..] => ("function", 1),
            ["const", ..] | ["let", ..] | ["var", ..] => ("value", 1),
            ["enum", ..] => ("enum", 1),
            ["declare", "const", ..] | ["declare", "let", ..] => ("value", 2),
            ["declare", "function", ..] => ("function", 2),
            _ => continue,
        };
        let Some(raw) = words.get(idx) else { continue };
        let name: String = raw.chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '$').collect();
        if name.is_empty() {
            continue;
        }
        if kind == "function" && name.chars().next().is_some_and(|c| c == '*') {
            continue;
        }
        out.push((name, kind.to_string()));
    }
    out.sort();
    out.dedup();
    out
}
