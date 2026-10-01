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
