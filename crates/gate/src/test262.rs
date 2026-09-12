use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use serde_json::{Value, json};

use crate::build::{self, RunSpec};
use crate::ctx::Ctx;
use crate::proc::{Capture, Stdin};
use crate::program::Program;
use crate::sched::{self, Check, Outcome};

const HOST_LIMITATIONS: &[&str] = &[
    "JavaScript entries are parsed as modules; global Script evaluation is unavailable",
    "harness concatenation does not preserve separate script instantiation and directives",
    "module harness bindings are lexical rather than properties of the realm global",
    "print and the $262 realm, agent, GC and buffer-detachment host API are not installed",
    "negative results lack structured compiler phases and exact exception constructor identity",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Variant { Sloppy, Strict, Module, Raw, RawModule }

impl Variant {
    fn name(self) -> &'static str {
        match self {
            Self::Sloppy => "non-strict",
            Self::Strict => "strict",
            Self::Module => "module",
            Self::Raw => "raw",
            Self::RawModule => "raw-module",
        }
    }
}

fn strings(value: &Value, key: &str) -> Vec<String> {
    value[key].as_array().map_or_else(Vec::new, |a| a.iter().filter_map(Value::as_str).map(str::to_owned).collect())
}

fn variants(flags: &[String]) -> Result<Vec<Variant>, String> {
    let has = |s| flags.iter().any(|f| f == s);
    if has("raw") {
        return Ok(vec![if has("module") { Variant::RawModule } else { Variant::Raw }]);
    }
    if has("module") { return Ok(vec![Variant::Module]); }
    if has("onlyStrict") && has("noStrict") { return Err("onlyStrict conflicts with noStrict".into()); }
    if has("onlyStrict") { return Ok(vec![Variant::Strict]); }
    if has("noStrict") { return Ok(vec![Variant::Sloppy]); }
    Ok(vec![Variant::Sloppy, Variant::Strict])
}

fn assemble(root: &Path, source: &str, meta: &Value, variant: Variant) -> Result<String, String> {
    if matches!(variant, Variant::Raw | Variant::RawModule) { return Ok(source.into()); }
    let mut text = if variant == Variant::Strict { "\"use strict\";\n".into() } else { String::new() };
    let mut includes = vec!["assert.js".to_string(), "sta.js".to_string()];
    if strings(meta, "flags").iter().any(|f| f == "async") { includes.push("doneprintHandle.js".into()); }
    includes.extend(strings(meta, "includes"));
    for include in includes {
        let path = Path::new(&include);
        if path.components().any(|c| !matches!(c, std::path::Component::Normal(_))) {
            return Err(format!("invalid harness path {include}"));
        }
        text.push_str(&std::fs::read_to_string(root.join("harness").join(path)).map_err(|e| format!("harness {include}: {e}"))?);
        text.push('\n');
    }
    text.push_str(source);
    Ok(text)
}

fn copy_siblings(from: &Path, to: &Path, entry: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for item in std::fs::read_dir(from)? {
        let item = item?;
        let source = item.path();
        if source == entry { continue; }
        let dest = to.join(item.file_name());
        if item.file_type()?.is_dir() {
            copy_siblings(&source, &dest, entry)?;
        } else {
            std::fs::copy(source, dest)?;
        }
    }
    Ok(())
}

fn execute(ctx: &Ctx, root: &Path, meta: &Value, variant: Variant) -> Outcome {
    match attempt(ctx, root, meta, variant) {
        Ok(message) | Err(message) => Outcome::Fail(message),
    }
}

fn attempt(ctx: &Ctx, root: &Path, meta: &Value, variant: Variant) -> Result<String, String> {
    let relative = meta["path"].as_str().ok_or("metadata-error: missing path")?;
    let original = root.join("test").join(relative);
    let source = std::fs::read_to_string(&original).map_err(|e| format!("source-error: {e}"))?;
    let text = assemble(root, &source, meta, variant).map_err(|e| format!("harness-error: {e}"))?;
    let dir = ctx.scratch.dir("test262");
    let path = dir.join(original.file_name().ok_or("source-error: no filename")?);
    if matches!(variant, Variant::Module | Variant::RawModule) {
        copy_siblings(original.parent().ok_or("source-error: no parent")?, &dir, &original)
            .map_err(|e| format!("fixture-error: {e}"))?;
    }
    std::fs::write(&path, text).map_err(|e| format!("source-error: {e}"))?;
    let program = Program::load(&ctx.root, &path);
    let art = build::build(ctx, &program, &["--strict-f64"])
        .map_err(|e| format!("compile-failure: expected negative {:?}\n{e}", meta["negative"]))?;
    let output = build::run(ctx, &program, &art, &RunSpec { timeout: ctx.timeout, cwd: Some(&dir), ..RunSpec::default() });
    Ok(classify(&output, meta))
}

fn classify(output: &crate::proc::Output, meta: &Value) -> String {
    let text = output.stdout_str();
    if output.timed_out { return format!("execution-timeout: {text}"); }
    if output.signal.is_some() { return format!("execution-signal: {:?}\n{text}", output.signal); }
    if !meta["negative"].is_null() {
        return format!("negative-unverified: expected {}; exit {}\n{text}", meta["negative"], output.shell_status());
    }
    if !output.ok() { return format!("runtime-failure: exit {}\n{text}", output.shell_status()); }
    if strings(meta, "flags").iter().any(|f| f == "async") {
        let complete = text.lines().filter(|s| *s == "Test262:AsyncTestComplete").count();
        if complete != 1 || text.lines().any(|s| s.starts_with("Test262:AsyncTestFailure:")) {
            return format!("async-failure: completion count {complete}\n{text}");
        }
    }
    format!("executed-host-incomplete: exit 0; not a conformance pass\n{text}")
}

pub fn run(ctx: &Ctx, args: &[String], filter: Option<&str>, report: &Path, junit: Option<&Path>) -> bool {
    if args.len() != 1 { crate::fatal("test262 needs one local Test262 repository path"); }
    let root = PathBuf::from(&args[0]).canonicalize().unwrap_or_else(|e| crate::fatal(&format!("Test262 path: {e}")));
    if !root.join("test").is_dir() || !root.join("harness").is_dir() { crate::fatal("Test262 path needs test/ and harness/"); }
    let mut git = crate::proc::command("git");
    git.arg("-C").arg(&root).args(["rev-parse", "HEAD"]);
    let revision = ctx.run_for(&mut git, Stdin::Null, Capture::Split, ctx.timeout);
    if !revision.ok() { crate::fatal("cannot identify Test262 revision"); }
    let mut git = crate::proc::command("git");
    git.arg("-C").arg(&root).args(["status", "--porcelain", "--untracked-files=all"]);
    let dirty = ctx.run_for(&mut git, Stdin::Null, Capture::Split, ctx.timeout);
    if !dirty.ok() { crate::fatal("cannot inspect Test262 source status"); }
    let mut python = crate::proc::command("python3");
    python.args(["-B", "-c", include_str!("test262_manifest.py")]).arg(&root);
    let manifest = ctx.run_for(&mut python, Stdin::Null, Capture::Split, std::time::Duration::from_secs(600));
    if !manifest.ok() { crate::fatal(&format!("Test262 metadata: {}", manifest.stderr_str())); }
    let manifest: Value = serde_json::from_slice(&manifest.stdout).unwrap_or_else(|e| crate::fatal(&format!("Test262 metadata JSON: {e}")));
    let tests = manifest["tests"].as_array().unwrap_or_else(|| crate::fatal("Test262 metadata has no tests"));
    let mut checks = Vec::new();
    let mut metadata = BTreeMap::new();
    let mut available = 0;
    let root = Arc::new(root);
    for meta in tests {
        let path = meta["path"].as_str().unwrap_or_else(|| crate::fatal("Test262 metadata has no path"));
        let variants = variants(&strings(meta, "flags")).unwrap_or_else(|e| crate::fatal(&format!("{path}: {e}")));
        for variant in variants {
            available += 1;
            let name = format!("{path} [{}]", variant.name());
            if filter.is_some_and(|f| !format!("test262/{name}").contains(f)) { continue; }
            metadata.insert(name.clone(), meta.clone());
            let meta = meta.clone();
            let root = Arc::clone(&root);
            checks.push(Check::new("test262", name, move |ctx| execute(ctx, &root, &meta, variant)));
        }
    }
    if checks.is_empty() { crate::fatal("Test262: nothing selected"); }
    eprintln!("Test262 {}: {} files, {} available variants, {} selected; diagnostic execution", revision.stdout_str().trim(), tests.len(), available, checks.len());
    let started = Instant::now();
    let results = sched::run_all(ctx, checks);
    let mut counts = BTreeMap::<String, usize>::new();
    let mut items = Vec::new();
    for r in &results {
        let message = match &r.outcome { Outcome::Pass(s) | Outcome::Fail(s) | Outcome::Skip(s) => s };
        let category = message.split_once(':').map_or("runner-error", |(s, _)| s);
        *counts.entry(category.into()).or_default() += 1;
        items.push(json!({"name": r.name, "category": category, "message": message, "seconds": r.elapsed.as_secs_f64(), "metadata": metadata[&r.name]}));
    }
    let doc = json!({
        "mode": "diagnostic", "conformance_passes": 0,
        "compiler": format!("{:016x}", ctx.compiler_id), "profile": format!("{:?}", ctx.profile),
        "corpus": root.display().to_string(), "revision": revision.stdout_str().trim(),
        "source_status": dirty.stdout_str(), "files": tests.len(), "fixture_files": manifest["fixtures"],
        "available_variants": available, "selected_variants": results.len(), "filter": filter,
        "host_limitations": HOST_LIMITATIONS, "counts": counts, "checks": items,
        "seconds": started.elapsed().as_secs_f64(),
    });
    if let Some(parent) = report.parent() { std::fs::create_dir_all(parent).unwrap_or_else(|e| crate::fatal(&format!("Test262 report directory: {e}"))); }
    std::fs::write(report, serde_json::to_vec_pretty(&doc).unwrap()).unwrap_or_else(|e| crate::fatal(&format!("Test262 report: {e}")));
    if let Some(path) = junit { sched::write_junit(&results, path); }
    for (category, count) in counts { eprintln!("{category}: {count}"); }
    eprintln!("Test262: {} variants attempted in {:.1}s; 0 certified passes; {}", results.len(), started.elapsed().as_secs_f64(), report.display());
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strict_raw_and_module_variants_follow_metadata() {
        assert_eq!(variants(&[]).unwrap(), [Variant::Sloppy, Variant::Strict]);
        for (flag, expected) in [("onlyStrict", Variant::Strict), ("noStrict", Variant::Sloppy), ("module", Variant::Module), ("raw", Variant::Raw)] {
            assert_eq!(variants(&[flag.into()]).unwrap(), [expected]);
        }
        assert!(variants(&["onlyStrict".into(), "noStrict".into()]).is_err());
        assert_eq!(variants(&["raw".into(), "module".into()]).unwrap(), [Variant::RawModule]);
    }

    #[test]
    fn raw_source_keeps_bom_directives_and_line_endings() {
        let source = "\u{feff}// test\r\n'use strict'\r\n[0]\r\n";
        assert_eq!(assemble(Path::new("missing"), source, &json!({}), Variant::Raw).unwrap(), source);
    }

    #[test]
    fn negative_failure_is_never_certified_from_exit_or_text() {
        let mut out = crate::proc::Output { status: Some(1), stdout: b"SyntaxError: expected".to_vec(), ..Default::default() };
        let meta = json!({"negative": {"phase": "parse", "type": "SyntaxError"}});
        assert!(classify(&out, &meta).starts_with("negative-unverified:"));
        assert!(classify(&out, &json!({})).starts_with("runtime-failure:"));
        out.status = Some(0);
        assert!(classify(&out, &meta).starts_with("negative-unverified:"));
        assert!(classify(&out, &json!({})).starts_with("executed-host-incomplete:"));
    }

    #[test]
    fn async_requires_one_completion_and_no_failure() {
        let meta = json!({"flags": ["async"]});
        let mut out = crate::proc::Output { status: Some(0), ..Default::default() };
        assert!(classify(&out, &meta).starts_with("async-failure:"));
        out.stdout = b"Test262:AsyncTestComplete\n".to_vec();
        assert!(classify(&out, &meta).starts_with("executed-host-incomplete:"));
        out.stdout.extend_from_slice(b"Test262:AsyncTestFailure:Error\n");
        assert!(classify(&out, &meta).starts_with("async-failure:"));
        out.stdout = b"Test262:AsyncTestComplete\nTest262:AsyncTestComplete\n".to_vec();
        assert!(classify(&out, &meta).starts_with("async-failure:"));
        out.timed_out = true;
        assert!(classify(&out, &meta).starts_with("execution-timeout:"));
    }
}
