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
