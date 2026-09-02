//! `tsllvm install` and `tsllvm add`, which are aube's with two injections.
//!
//! This is not a package manager and does not want to be one. Resolution,
//! fetching, the store, the lockfile, `node_modules` and every field of a
//! manifest are `aube`'s, through the `embed` facade it publishes for a host
//! that wants an in-process install, and everything this compiler does not
//! have an opinion about behaves exactly as `aube` does: same lockfile name,
//! same configuration, same defaults, because the host identity handed to it
//! is aube's own.
//!
//! Two things a package manager has no reason to ask, and a compiler must:
//!
//! - **On `add`, which declarations describe this.** A package with none of
//!   its own compiles as far as inference reaches and no further. Where
//!   DefinitelyTyped has them, `@types/<pkg>` belongs in the same `add` rather
//!   than in a second one nobody remembers to run.
//! - **After either, whether what arrived can be read.** A refusal count per
//!   package, from this compiler's own checker, with the commonest reason.
//!   That is the question `install` exists to answer here.
//!
//! Two observations fall out of the second and are reported beside it: a
//! package that ships a build no entry field names, which for `dayjs` is 324
//! refusals against its unadvertised ESM build's 4, and one whose source is on
//! JSR, which types its internals where a published build types its exports.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use aube::embed;
use aube_registry::client::RegistryClient;

/// What a dependency looks like to a compiler that has to read it.
struct Finding {
    name: String,
    /// The declarations it ships, if it ships any.
    types: Option<String>,
    /// Where its declarations are, when they are not its own.
    at_types: AtTypes,
    /// A directory of ES modules, or of TypeScript, that no entry field names.
    unadvertised: Option<(&'static str, PathBuf)>,
    /// The same package on JSR, which ships its source.
    jsr: Option<String>,
    /// What this compiler makes of it.
    reads: Option<Reads>,
}

/// Where a package's declarations are, when they are not its own.
enum AtTypes {
    /// It ships them itself.
    NotNeeded,
    /// The program already depends on the `@types` package.
    Have(String),
    /// DefinitelyTyped has one and the program does not ask for it.
    Available(String),
    /// Nobody has published any, so the only description is the code.
    None,
}

/// What a check of one package answered.
enum Reads {
    /// It compiles. Whatever it ships, this compiler can read all of it.
    Clean,
    /// It does not, and this is how much and the commonest reason.
    Refused { sites: usize, why: String },
    /// The check did not finish, which is a bug here rather than in the
    /// package and is worth saying so rather than blaming the package.
    Crashed,
}

/// aube's own identity, so a project installed through this is a project aube
/// installed: one lockfile name, one configuration namespace, one set of
/// defaults. A second identity here would be a second lockfile.
fn host() -> &'static aube_util::Embedder {
    embed::initialize(&aube_util::AUBE, Vec::new());
    embed::host()
}

fn runtime() -> Result<tokio::runtime::Runtime, String> {
    tokio::runtime::Runtime::new().map_err(|e| format!("no async runtime: {e}"))
}

/// `tsllvm install`: aube installs, then this says what can be read.
pub fn run(args: &[String]) -> i32 {
    let Some(root) = project_dir() else {
        eprintln!("tsllvm install: no `package.json` here or above");
        return 1;
    };
    let rt = match runtime() {
        Ok(r) => r,
        Err(e) => {
            eprintln!("tsllvm install: {e}");
            return 1;
        }
    };
    let _ = host();
    let mut opts = embed::InstallOptions::new(&root);
    opts.force = args.iter().any(|a| a == "--force");
    if let Err(e) = rt.block_on(embed::install(opts)) {
        eprintln!("tsllvm install: {e}");
        return 1;
    }
    println!();
    survey(&rt, &root)
}

/// `tsllvm add`: the declarations that describe a package go in with it.
pub fn add(args: &[String]) -> i32 {
    let dev = args.iter().any(|a| a == "--dev" || a == "-D");
    let no_types = args.iter().any(|a| a == "--no-types");
    let wanted: Vec<String> =
        args.iter().filter(|a| !a.starts_with('-')).cloned().collect();
    if wanted.is_empty() {
        eprintln!("tsllvm add: name a package");
        return 1;
    }
    let Some(root) = project_dir() else {
        eprintln!("tsllvm add: no `package.json` here or above");
        return 1;
    };
    let rt = match runtime() {
        Ok(r) => r,
        Err(e) => {
            eprintln!("tsllvm add: {e}");
            return 1;
        }
    };
    let _ = host();

    // The injection. A name may carry a range, and `@types` is asked about the
    // name rather than the range: DefinitelyTyped versions independently.
    let npm = RegistryClient::new("https://registry.npmjs.org/");
    let mut types: Vec<String> = Vec::new();
    if !no_types {
        for spec in &wanted {
            let name = bare_name(spec);
            let at = at_types_name(&name);
            if rt.block_on(npm.fetch_packument(&at)).is_ok() {
                println!("{name}: `{at}` describes it, adding both");
                types.push(at);
            }
        }
    }

    // Everything from here is aube's, including which section each goes in and
    // what range is written.
    let opts = embed::AddToProjectOptions { save_dev: dev, ..Default::default() };
    if let Err(e) = rt.block_on(embed::add(&root, &wanted, opts)) {
        eprintln!("tsllvm add: {e}");
        return 1;
    }
    if !types.is_empty() {
        // Declarations are a development dependency whatever the package they
        // describe is, which is what every project that has them writes.
        let opts = embed::AddToProjectOptions { save_dev: true, ..Default::default() };
        if let Err(e) = rt.block_on(embed::add(&root, &types, opts)) {
            eprintln!("tsllvm add: {e}");
            return 1;
        }
    }
    println!();
    survey(&rt, &root)
}

/// What this compiler makes of everything the project depends on.
fn survey(rt: &tokio::runtime::Runtime, root: &Path) -> i32 {
    let manifest = root.join("package.json");
    let deps = match embed::PackageJson::from_path(&manifest) {
        Ok(m) => {
            let mut all = m.dependencies.clone();
            all.extend(m.dev_dependencies);
            all
        }
        Err(e) => {
            eprintln!("tsllvm: {}: {e}", manifest.display());
            return 1;
        }
    };
    if deps.is_empty() {
        println!("no dependencies in {}", manifest.display());
        return 0;
    }
    let npm = RegistryClient::new("https://registry.npmjs.org/");
    let jsr = RegistryClient::new(aube_registry::jsr::JSR_DEFAULT_REGISTRY);

    let mut findings = Vec::new();
    for name in deps.keys() {
        let dir = root.join("node_modules").join(name);
        let installed = dir.is_dir();
        let types = installed.then(|| shipped_types(&dir)).flatten();
        let unadvertised = installed.then(|| unadvertised_build(&dir)).flatten();
        let at = at_types_name(name);
        let at_types = if !installed || types.is_some() {
            AtTypes::NotNeeded
        } else if deps.contains_key(&at) {
            AtTypes::Have(at)
        } else if rt.block_on(npm.fetch_packument(&at)).is_ok() {
            AtTypes::Available(at)
        } else {
            AtTypes::None
        };
        let jsr_name = aube_registry::jsr::jsr_to_npm_name(name)
            .filter(|n| rt.block_on(jsr.fetch_packument(n)).is_ok())
            .and_then(|n| aube_registry::jsr::npm_to_jsr_name(&n));
        // A `@types` package is a description and not a module: importing one
        // is not something a program does, so probing it would report on a
        // program nobody writes.
        let reads = (installed && !name.starts_with("@types/"))
            .then(|| probe(root, name))
            .flatten();
        findings.push(Finding {
            name: name.clone(),
            types,
            at_types,
            unadvertised,
            jsr: jsr_name,
            reads,
        });
    }
    report(&findings);
    0
}

/// Runs this compiler over a one-line program that imports the package.
///
/// As a subprocess, and deliberately: a declaration this compiler has not seen
/// the shape of before can take the checker down, and an install that dies on
/// the fourth of twenty packages has told the caller nothing about the other
/// sixteen. A crash is reported as this compiler's rather than the package's.
fn probe(root: &Path, name: &str) -> Option<Reads> {
    let exe = std::env::current_exe().ok()?;
    let dir = root.join("node_modules").join(".tsllvm-probe");
    std::fs::create_dir_all(&dir).ok()?;
    let at = dir.join(format!("{}.ts", name.replace(['/', '@'], "_")));
    std::fs::write(&at, format!("import * as m from \"{name}\";\nconsole.log(typeof m);\n"))
        .ok()?;
    let out = std::process::Command::new(exe)
        .args(["check", "--unchecked-index"])
        .arg(&at)
        .env("TSLLVM_MAX_ERRORS", "100000")
        .output()
        .ok()?;
    let _ = std::fs::remove_file(&at);
    if out.status.success() {
        return Some(Reads::Clean);
    }
    let text = String::from_utf8_lossy(&out.stderr);
    let mut sites: Vec<&str> = text.lines().filter(|l| l.contains(": error: ")).collect();
    sites.sort_unstable();
    sites.dedup();
    if sites.is_empty() {
        return Some(Reads::Crashed);
    }
    let mut kinds: BTreeMap<String, usize> = BTreeMap::new();
    for l in &sites {
        if let Some((_, msg)) = l.split_once(": error: ") {
            *kinds.entry(shape(msg)).or_default() += 1;
        }
    }
    let why = kinds
        .into_iter()
        .max_by_key(|(_, n)| *n)
        .map(|(k, _)| k)
        .unwrap_or_else(|| "refused".into());
    Some(Reads::Refused { sites: sites.len(), why })
}

/// A message with the names in it taken out, so that twenty refusals about
/// twenty types count as one reason rather than twenty.
fn shape(msg: &str) -> String {
    let mut out = String::new();
    let mut inside = false;
    for c in msg.chars() {
        match c {
            '`' => {
                if !inside {
                    out.push_str("`X`");
                }
                inside = !inside;
            }
            _ if inside => {}
            _ => out.push(c),
        }
    }
    out.trim().to_string()
}

fn report(findings: &[Finding]) {
    let w = findings.iter().map(|f| f.name.len()).max().unwrap_or(4).max(7);
    println!("{:<w$}  {:<12}  types", "package", "compiles", w = w);
    for f in findings {
        let state = match (&f.types, &f.at_types) {
            (Some(t), _) => format!("ships {t}"),
            (_, AtTypes::Have(at)) => format!("none of its own; `{at}` is a dependency"),
            (_, AtTypes::Available(at)) => {
                format!("none; `{at}` has them and is not asked for")
            }
            _ => "none, and none published: inference is the only description".to_string(),
        };
        let reads = match &f.reads {
            Some(Reads::Clean) => "yes".to_string(),
            Some(Reads::Refused { sites, .. }) => format!("{sites} refused"),
            Some(Reads::Crashed) => "compiler bug".to_string(),
            None if f.name.starts_with("@types/") => "types only".to_string(),
            None => "not installed".to_string(),
        };
        println!("{:<w$}  {reads:<12}  {state}", f.name, w = w);
        match &f.reads {
            Some(Reads::Refused { why, .. }) => {
                println!("{:<w$}  {:<12}  mostly: {why}", "", "", w = w);
            }
            Some(Reads::Crashed) => {
                println!(
                    "{:<w$}  {:<12}  the check did not finish; that is this compiler's bug",
                    "", "", w = w
                );
            }
            _ => {}
        }
        if let Some((what, at)) = &f.unadvertised {
            println!(
                "{:<w$}  {:<12}  ships {what} at `{}` that no entry field names",
                "",
                "",
                at.display(),
                w = w
            );
        }
        if let Some(j) = &f.jsr {
            println!("{:<w$}  {:<12}  `{j}` on JSR ships its source", "", "", w = w);
        }
    }
}

/// The nearest directory with a `package.json`, which is what aube calls the
/// project and what every path below is relative to.
fn project_dir() -> Option<PathBuf> {
    let from = std::env::current_dir().ok()?;
    let mut at = Some(from.as_path());
    while let Some(d) = at {
        if d.join("package.json").is_file() {
            return Some(d.to_path_buf());
        }
        at = d.parent();
    }
    None
}

/// A specifier's name without the range `name@range` carries.
fn bare_name(spec: &str) -> String {
    match spec.rsplit_once('@') {
        Some((n, _)) if !n.is_empty() => n.to_string(),
        _ => spec.to_string(),
    }
}

/// The declarations a package ships, by the field that names them.
///
/// Read through aube's `PackageJson`, whose `extra` carries every field it
/// does not model itself, so this is not a second manifest reader.
fn shipped_types(dir: &Path) -> Option<String> {
    let m = embed::PackageJson::from_path(&dir.join("package.json")).ok()?;
    for field in ["types", "typings"] {
        if let Some(v) = m.extra.get(field).and_then(|v| v.as_str()) {
            return Some(v.to_string());
        }
    }
    if m.extra.get("exports").is_some_and(|e| mentions(e, "types")) {
        return Some("an `exports` types condition".into());
    }
    dir.join("index.d.ts").is_file().then(|| "index.d.ts".to_string())
}

/// Whether a key appears anywhere under a value, which is how an `exports` map
/// says it has declarations without saying where.
fn mentions(v: &serde_json::Value, key: &str) -> bool {
    match v {
        serde_json::Value::Object(o) => {
            o.contains_key(key) || o.values().any(|v| mentions(v, key))
        }
        _ => false,
    }
}

/// A directory of ES modules or of TypeScript that no entry field names.
///
/// Only where the manifest points at neither: a package with `module` or an
/// `exports` map has said what it wants read, and this is about the ones that
/// ship a second build and never mention it.
fn unadvertised_build(dir: &Path) -> Option<(&'static str, PathBuf)> {
    let m = embed::PackageJson::from_path(&dir.join("package.json")).ok()?;
    if ["module", "source", "exports"].iter().any(|f| m.extra.contains_key(*f)) {
        return None;
    }
    for (what, name) in [("TypeScript", "src"), ("ES modules", "esm"), ("ES modules", "es")] {
        let at = dir.join(name);
        if at.is_dir() && (at.join("index.js").is_file() || at.join("index.ts").is_file()) {
            return Some((what, PathBuf::from(name)));
        }
    }
    None
}

/// `@types/express`, and `@types/babel__core` for a scoped name, which is the
/// mangling DefinitelyTyped uses because a scope cannot nest.
fn at_types_name(pkg: &str) -> String {
    match pkg.strip_prefix('@') {
        Some(rest) => format!("@types/{}", rest.replacen('/', "__", 1)),
        None => format!("@types/{pkg}"),
    }
}
