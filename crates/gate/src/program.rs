//! A program under test: its entry file, everything the file reaches, and
//! what its header says about how it is to be checked.
//!
//! What a file says about itself is a `// name: value` line, and the names
//! are a closed set. An unknown hyphenated name is an error rather than a
//! comment, because a misspelt `tsc-diverge:` would otherwise be prose and
//! the file would be held to nothing; rustc's compiletest made the same call
//! for the same reason.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use crate::cache::hash_bytes;

/// Every directive a file may carry, and where it is read.
///
/// - `stdin`: what to feed a program that reads its input, with `printf %b`
///   escapes. Read by every check that runs one.
/// - `exits`: the status a program exits with on purpose.
/// - `engines-only`: a file this compiler declines and the engines run.
/// - `not-in-conformance`: a program no engine can be compared against.
/// - `engine-lacks`: `<engine> <member>`: a member that engine has not
///   shipped, so it is not compared.
/// - `tsc-diverges`: a diagnostic tsc reports that this compiler knowingly
///   does not; the code must still fire.
/// - `ferrits-refuses`: a program this compiler declines, with the message.
/// - `tsc-rejects`: a probe tsc refuses and this compiler must refuse too.
/// - `output-diverges`: exit status compared, output only required non-empty.
/// - `irreconcilable`: a divergent program no flag reconciles.
/// - `bun-diverges`: prose now; a difference measured when the file was
///   written, checked by nothing since bun left the conformance comparison.
/// - `stdin-lines`, `load-body`, `node-comparable`: the benchmarks' own.
pub const DIRECTIVES: &[&str] = &[
    "stdin",
    "exits",
    "engines-only",
    "not-in-conformance",
    "engine-lacks",
    "tsc-diverges",
    "ferrits-refuses",
    "tsc-rejects",
    "output-diverges",
    "irreconcilable",
    "bun-diverges",
    "stdin-lines",
    "load-body",
    "node-comparable",
    "args",
    "turns",
];

#[derive(Clone, Debug, Default)]
pub struct Header {
    pub stdin: Option<Vec<u8>>,
    /// What the program is run with, each a path relative to its own file,
    /// handed to the program and to node alike as an absolute path.
    pub args: Vec<String>,
    pub exits: Option<i32>,
    pub engines_only: Option<String>,
    pub not_in_conformance: Option<String>,
    /// `(engine, what it lacks)`.
    pub engine_lacks: Vec<(String, String)>,
    pub tsc_diverges: BTreeSet<String>,
    pub ferrits_refuses: Option<String>,
    pub tsc_rejects: Option<String>,
    pub output_diverges: bool,
    pub irreconcilable: bool,
    pub node_comparable: bool,
    pub stdin_lines: Option<usize>,
    pub load_body: Option<usize>,
    /// The two turn counts the `leaks` group runs a program at, where the
    /// default 500 and 1,000 cost more than the leak needs to show.
    pub turns: Option<(u64, u64)>,
    /// The first unknown directive, for the error that names it.
    pub unknown: Option<(usize, String)>,
    /// Whether the source declares an `enum`, which a stripping-only node
    /// cannot run.
    pub has_enum: bool,
}

/// Reads the directives out of a source file.
pub fn header(source: &str) -> Header {
    let mut h = Header::default();
    for (i, line) in source.lines().enumerate() {
        let Some(rest) = line.strip_prefix("// ") else { continue };
        // A directive that is a flag may stand alone: `// irreconcilable`.
        let (name, value) = match rest.split_once(':') {
            Some(pair) => pair,
            None if matches!(rest.trim(), "irreconcilable" | "output-diverges" | "node-comparable") => (rest.trim(), ""),
            None => continue,
        };
        if !DIRECTIVES.contains(&name) && !looks_like_directive(name) {
            continue;
        }
        let value = value.trim();
        match name {
            "stdin" => h.stdin = Some(unescape(value)),
            "args" => h.args = value.split_whitespace().map(str::to_string).collect(),
            "exits" => h.exits = value.split_whitespace().next().and_then(|v| v.parse().ok()),
            "engines-only" => h.engines_only = Some(value.to_string()),
            "not-in-conformance" => h.not_in_conformance = Some(value.to_string()),
            "engine-lacks" => {
                if let Some((e, what)) = value.split_once(char::is_whitespace) {
                    h.engine_lacks.push((e.to_string(), what.trim().to_string()));
                }
            }
            "tsc-diverges" => {
                for code in codes_in(value) {
                    h.tsc_diverges.insert(code);
                }
            }
            "ferrits-refuses" => h.ferrits_refuses = Some(value.to_string()),
            "tsc-rejects" => h.tsc_rejects = value.split_whitespace().next().map(str::to_string),
            "output-diverges" => h.output_diverges = true,
            "irreconcilable" => h.irreconcilable = true,
            "bun-diverges" => {}
            "stdin-lines" => h.stdin_lines = value.parse().ok(),
            "load-body" => h.load_body = value.parse().ok(),
            "turns" => {
                let mut n = value.split_whitespace().filter_map(|v| v.parse::<u64>().ok());
                h.turns = n.next().zip(n.next()).filter(|(a, b)| a < b);
            }
            "node-comparable" => h.node_comparable = true,
            _ => {
                if h.unknown.is_none() {
                    h.unknown = Some((i + 1, name.to_string()));
                }
            }
        }
    }
    // `tsc-diverges` was read anywhere in the file by the script this
    // replaces, including mid-line, and some files write it that way.
    for (pos, _) in source.match_indices("tsc-diverges:") {
        let tail = &source[pos + "tsc-diverges:".len()..];
        let line = tail.lines().next().unwrap_or("");
        for code in codes_in(line) {
            h.tsc_diverges.insert(code);
        }
    }
    h.has_enum = has_enum(source);
    h
}

/// A word that looks like a directive and is not one: lowercase and
/// hyphenated. Prose after `//` is left alone, and so is a single word like
/// `note:`.
fn looks_like_directive(name: &str) -> bool {
    !name.is_empty()
        && name.contains('-')
        && name.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        && name.bytes().next().is_some_and(|b| b.is_ascii_lowercase())
}

fn codes_in(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let bytes = text.as_bytes();
    let mut i = 0;
    while i + 2 < bytes.len() {
        if bytes[i] == b'T' && bytes[i + 1] == b'S' && bytes[i + 2].is_ascii_digit() {
            let start = i;
            i += 2;
            while i < bytes.len() && bytes[i].is_ascii_digit() {
                i += 1;
            }
            out.push(text[start..i].to_string());
        } else {
            i += 1;
        }
    }
    out
}

/// `printf %b`: the escapes the `// stdin:` line is written with.
fn unescape(s: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\\' {
            let mut buf = [0u8; 4];
            out.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
            continue;
        }
        match chars.next() {
            Some('n') => out.push(b'\n'),
            Some('t') => out.push(b'\t'),
            Some('r') => out.push(b'\r'),
            Some('0') => out.push(0),
            Some('\\') => out.push(b'\\'),
            Some('x') => {
                let mut v = 0u8;
                for _ in 0..2 {
                    match chars.peek().and_then(|c| c.to_digit(16)) {
                        Some(d) => {
                            v = v * 16 + d as u8;
                            chars.next();
                        }
                        None => break,
                    }
                }
                out.push(v);
            }
            Some(other) => {
                out.push(b'\\');
                let mut buf = [0u8; 4];
                out.extend_from_slice(other.encode_utf8(&mut buf).as_bytes());
            }
            None => out.push(b'\\'),
        }
    }
    out
}

/// `enum X` outside an identifier, which is what a stripping-only node
/// cannot run.
fn has_enum(source: &str) -> bool {
    for (pos, _) in source.match_indices("enum ") {
        let before = source[..pos].bytes().next_back();
        let after = source.as_bytes().get(pos + 5).copied().unwrap_or(b' ');
        if before.is_none_or(|b| !b.is_ascii_alphanumeric() && b != b'_') && after.is_ascii_alphabetic() {
            return true;
        }
    }
    false
}

/// A program: an entry file and everything a build or an engine reads
/// through it.
#[derive(Clone, Debug)]
pub struct Program {
    /// Absolute.
    pub path: PathBuf,
    /// Relative to the repository, for names and messages.
    pub name: String,
    pub header: Header,
    /// The hash of the entry and everything it reaches, which is what an
    /// engine's answer depends on.
    pub closure: u64,
    /// The `.reference.ts` beside it, where there is one: the same program
    /// written the way an engine can run it.
    pub reference: Option<PathBuf>,
}

impl Program {
    pub fn load(root: &Path, path: &Path) -> Program {
        let source = std::fs::read_to_string(path).unwrap_or_default();
        let header = header(&source);
        let name = path.strip_prefix(root).unwrap_or(path).to_string_lossy().into_owned();
        let closure = closure_hash(path, &source);
        let reference = reference_of(path).filter(|r| r.is_file());
        Program { path: path.to_path_buf(), name, header, closure, reference }
    }

    /// What an engine runs for this program.
    pub fn engine_file(&self) -> &Path {
        self.reference.as_deref().unwrap_or(&self.path)
    }

    pub fn stem(&self) -> String {
        self.path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
    }
}

pub fn reference_of(path: &Path) -> Option<PathBuf> {
    let s = path.to_string_lossy();
    let base = s.strip_suffix(".ts")?;
    if base.ends_with(".reference") {
        return None;
    }
    Some(PathBuf::from(format!("{base}.reference.ts")))
}

/// Everything the entry reaches, hashed: the file, the files its relative
/// imports name, the files its string literals name where one exists beside
/// it, and for a program that is a directory the whole directory. Over-
/// approximating costs a recomputation; under-approximating serves a stale
/// answer, so a directory program hashes every file under it.
pub fn closure_hash(path: &Path, source: &str) -> u64 {
    let mut seen = BTreeSet::new();
    let mut acc: Vec<u64> = Vec::new();
    visit(path, Some(source), &mut seen, &mut acc);
    // A program whose entry is `main.ts` is its directory: every file in it
    // is part of the program, however it is reached.
    if path.file_name().is_some_and(|n| n == "main.ts")
        && let Some(dir) = path.parent()
    {
        hash_tree(dir, &mut seen, &mut acc);
    }
    // `tsconfig.json` and `ferrits.toml` above the file are read by the
    // compiler, and the first is read by tsc.
    if let Some(dir) = path.parent() {
        for cfg in ["tsconfig.json", "ferrits.toml"] {
            let p = dir.join(cfg);
            if p.is_file()
                && seen.insert(p.clone())
                && let Ok(b) = std::fs::read(&p)
            {
                acc.push(hash_bytes(&b));
            }
        }
    }
    let mut bytes = Vec::with_capacity(acc.len() * 8);
    for h in acc {
        bytes.extend_from_slice(&h.to_le_bytes());
    }
    hash_bytes(&bytes)
}

fn visit(path: &Path, source: Option<&str>, seen: &mut BTreeSet<PathBuf>, acc: &mut Vec<u64>) {
    if !seen.insert(path.to_path_buf()) {
        return;
    }
    let owned;
    let text = match source {
        Some(s) => s,
        None => {
            let Ok(bytes) = std::fs::read(path) else { return };
            acc.push(hash_bytes(&bytes));
            if !is_text_source(path) {
                return;
            }
            owned = String::from_utf8_lossy(&bytes).into_owned();
            &owned
        }
    };
    if source.is_some() {
        acc.push(hash_bytes(text.as_bytes()));
    }
    let Some(dir) = path.parent() else { return };
    for lit in string_literals(text) {
        if lit.is_empty() || lit.contains("://") {
            continue;
        }
        let relative = lit.starts_with("./") || lit.starts_with("../");
        let plain = !lit.contains('/') && lit.contains('.') && !lit.starts_with('.');
        if !relative && !plain {
            continue;
        }
        for candidate in resolve(dir, &lit) {
            if candidate.is_file() {
                visit(&candidate, None, seen, acc);
                break;
            }
        }
    }
}

fn is_text_source(path: &Path) -> bool {
    matches!(
        path.extension().and_then(|e| e.to_str()),
        Some("ts" | "mts" | "cts" | "js" | "mjs" | "cjs" | "json")
    )
}

fn resolve(dir: &Path, lit: &str) -> Vec<PathBuf> {
    let base = dir.join(lit);
    let mut v = vec![base.clone()];
    for ext in [".ts", ".mts", ".js", ".mjs", ".d.ts"] {
        v.push(PathBuf::from(format!("{}{ext}", base.display())));
    }
    v.push(base.join("index.ts"));
    v
}

fn hash_tree(dir: &Path, seen: &mut BTreeSet<PathBuf>, acc: &mut Vec<u64>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    let mut paths: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
    paths.sort();
    for p in paths {
        if p.is_dir() {
            hash_tree(&p, seen, acc);
        } else if seen.insert(p.clone())
            && let Ok(b) = std::fs::read(&p)
        {
            acc.push(hash_bytes(&b));
        }
    }
}

/// Every `"..."`, `'...'` and `` `...` `` in the source, unescaped enough to
/// name a file. A template with an expression in it is skipped.
fn string_literals(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let q = bytes[i];
        if q == b'"' || q == b'\'' || q == b'`' {
            let start = i + 1;
            let mut j = start;
            while j < bytes.len() && bytes[j] != q && bytes[j] != b'\n' {
                if bytes[j] == b'\\' {
                    j += 1;
                }
                j += 1;
            }
            if j < bytes.len() && bytes[j] == q {
                let lit = &text[start..j];
                if !lit.contains("${") && lit.len() < 200 {
                    out.push(lit.to_string());
                }
                i = j + 1;
                continue;
            }
            i = j;
            continue;
        }
        // A comment is not a string, and a `//` inside one would otherwise
        // start reading `http://` literals.
        if q == b'/' && bytes.get(i + 1) == Some(&b'/') {
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if q == b'/' && bytes.get(i + 1) == Some(&b'*') {
            match text[i + 2..].find("*/") {
                Some(end) => i += end + 4,
                None => break,
            }
            continue;
        }
        i += 1;
    }
    out
}

/// The `.ts` files directly under a directory, sorted, minus references.
pub fn ts_files(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    // A declaration file beside the programs describes one of them, the way
    // `benchmarks/micro/wasm.wasm.d.ts` is the module a case imports, and is
    // not a program itself.
    let mut v: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_file() && p.extension().is_some_and(|e| e == "ts"))
        .filter(|p| !p.to_string_lossy().ends_with(".d.ts"))
        .collect();
    v.sort();
    v
}

/// `<dir>/*/main.ts`, sorted: the multi-file programs.
pub fn main_files(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut v: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path().join("main.ts"))
        .filter(|p| p.is_file())
        .collect();
    v.sort();
    v
}

/// Every `.ts` under a directory, recursively, sorted.
pub fn ts_files_recursive(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    let mut paths: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
    paths.sort();
    for p in paths {
        if p.is_dir() {
            if p.file_name().is_some_and(|n| n == "node_modules") {
                continue;
            }
            ts_files_recursive(&p, out);
        } else if p.extension().is_some_and(|e| e == "ts") {
            out.push(p);
        }
    }
}
