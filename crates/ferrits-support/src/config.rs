//! `ferrits.toml`: what this compiler is told about a program that the
//! program's own source cannot say.
//!
//! A file of this project's own rather than a key in `tsconfig.json`, and that
//! is the same rule `AGENTS.md` states for module names one level up: a
//! surface this project invented goes under a name it owns, because claiming
//! one in somebody else's namespace shadows whatever they put there next.
//! Measured, `tsc` 7.0.2 does take a `"ferrits"` key beside `compilerOptions`
//! and exits 0 with nothing to say, so the key was *possible*; it was never
//! ours. `tsconfig.json` stays TypeScript's and is still read for `types` and
//! `typeRoots`, which are.
//!
//! Two things it buys beyond the name. JSON has no comments, and every key
//! here is one whose *reason* matters more than its value: naming a schema
//! file is an assertion about a database this compiler cannot see. And the
//! keys accumulate, so a growing object inside somebody else's file gets worse
//! with each one.
//!
//! The `toml` crate costs six crates of 121, measured by removing it and
//! re-resolving: `toml`, `toml_parser`, `toml_datetime`, `toml_writer`,
//! `serde_spanned` and `winnow`. It cost nothing at all while `aube` was a
//! dependency, which brought it, and `aube` is gone. Writing a TOML subset by
//! hand would have avoided the six and is the wrong trade: a reader that
//! accepts what TOML rejects is a divergence in a file format, and a
//! divergence is a bug here.
//!
//! **There is no `extends` chain.** `tsconfig.json` has one because its
//! ecosystem layers presets over each other; nothing layers this. The walk
//! goes up from the entry to the first `ferrits.toml` and stops there, and the
//! paths in it are relative to that file, which is the only reading that
//! survives the file being moved.

use std::path::{Path, PathBuf};

/// What `[build]` said: the settings a build takes that are the program's
/// rather than one invocation's, the way cargo's profile and `[build]` are.
/// A flag on the command line wins over each of these.
#[derive(Default, Clone, Debug)]
pub struct Build {
    pub target_cpu: Option<String>,
    pub target_features: Vec<String>,
    /// `-O0` to `-O3` or `-Os`, written without the `-O`.
    pub opt: Option<String>,
    /// `off`, `thin` or `fat`.
    pub lto: Option<crate::options::Lto>,
    /// What `-fuse-ld` is handed.
    pub linker: Option<String>,
    /// Whether an ELF executable is position independent. Unset is the
    /// default `driver::link` picks for the profile.
    pub pie: Option<bool>,
    /// After every flag this compiler chooses, for the runtime's units and
    /// the program's own object.
    pub cflags: Vec<String>,
    /// After every flag this compiler chooses, on the link line.
    pub ldflags: Vec<String>,
}

/// What a `ferrits.toml` said.
#[derive(Default, Clone, Debug)]
pub struct Config {
    pub source: Option<(PathBuf, String)>,
    pub features: std::collections::BTreeMap<String, Vec<String>>,
    pub dependencies: std::collections::BTreeMap<String, Dependency>,
    pub dev_dependencies: std::collections::BTreeMap<String, Dependency>,
    pub native: Vec<crate::native_config::NativeGroup>,
    pub build: Build,
    /// The schema to check `node:sqlite` statements against, in the order it
    /// is applied, resolved against the file that named it.
    pub sqlite_schema: Vec<PathBuf>,
    /// The same for postgres.
    ///
    /// Two keys and not one, because a schema is written in a dialect: a
    /// `CREATE TABLE` in sqlite's fed to postgres's parser is a compile error
    /// about a program that runs, which is the one failure this whole area
    /// takes the most care to avoid.
    pub postgres_schema: Vec<PathBuf>,
}

/// Every key this file may hold, by section, which is what makes a
/// misspelling an error naming it rather than a setting that quietly does
/// nothing. A config that decides whether a program's SQL is checked at all is
/// the last place to accept a key and ignore it.
const KEYS: &[(&str, &[&str])] =
    &[("build", &["opt", "lto", "linker", "pie", "cflags", "ldflags", "target-cpu", "target-features"]), ("sql", &["sqlite", "postgres"]), ("features", &[]), ("dependencies", &[]), ("dev-dependencies", &[]), ("native", &[])];

impl Config {
    /// The first `ferrits.toml` at or above the entry, and what it says.
    ///
    /// Answers the messages rather than reporting them, because the loader
    /// owns the error list and this owns the reading.
    pub fn find(entry: &Path) -> (Config, Vec<String>) {
        let mut dir = entry.parent();
        while let Some(d) = dir {
            let path = d.join("ferrits.toml");
            if path.is_file() {
                return Config::read(&path);
            }
            dir = d.parent();
        }
        (Config::default(), Vec::new())
    }

    pub fn read(path: &Path) -> (Config, Vec<String>) {
        let name = path.display();
        let Ok(text) = std::fs::read_to_string(path) else {
            return (Config::default(), vec![format!("{name} could not be read")]);
        };
        let table: toml::Table = match text.parse() {
            Ok(t) => t,
            Err(e) => return (Config::default(), vec![format!("{name}: {e}")]),
        };
        let mut out = Config { source: Some((path.to_path_buf(), text)), ..Config::default() };
        let mut errs = Vec::new();
        let base = path.parent().unwrap_or(Path::new("."));
        for (section, value) in &table {
            if section == "dependencies" || section == "dev-dependencies" {
                match value.as_table() {
                    Some(fields) => for (key, value) in fields {
                        match Dependency::read(value) {
                            Ok(dep) => {
                                if section == "dev-dependencies" {
                                    if dep.optional { errs.push(format!("{name}: dev-dependency `{key}` cannot be optional")); }
                                    out.dev_dependencies.insert(key.clone(), dep);
                                } else { out.dependencies.insert(key.clone(), dep); }
                            }
                            Err(e) => errs.push(format!("{name}: dependency `{key}` {e}")),
                        }
                    },
                    None => errs.push(format!("{name}: dependencies must be a section")),
                }
                continue;
            }
            if section == "features" {
                if let Some(fields) = value.as_table() {
                    for (key, value) in fields {
                        if key.is_empty() || !key.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-')) {
                            errs.push(format!("{name}: invalid feature name `{key}`"));
                        }
                        match value.as_array().and_then(|a| a.iter().map(|v| v.as_str().map(str::to_owned)).collect::<Option<Vec<_>>>()) {
                            Some(deps) => { out.features.insert(key.clone(), deps); }
                            None => errs.push(format!("{name}: feature `{key}` requires an array of feature names")),
                        }
                    }
                } else { errs.push(format!("{name}: features must be a section")); }
                continue;
            }
            if section == "native" {
                out.native.extend(crate::native_config::parse_native_section(&name.to_string(), base, value, &mut errs));
                continue;
            }
            let Some((_, keys)) = KEYS.iter().find(|(s, _)| s == section) else {
                errs.push(format!(
                    "{name}: `{section}` is not a section this compiler reads; {}",
                    known()
                ));
                continue;
            };
            let Some(fields) = value.as_table() else {
                errs.push(format!("{name}: `{section}` is a section, written `[{section}]`"));
                continue;
            };
            for (key, value) in fields {
                if !keys.contains(&key.as_str()) {
                    errs.push(format!(
                        "{name}: `{section}` has no key `{key}`; it takes {}",
                        list(keys)
                    ));
                    continue;
                }
                if section == "build" {
                    if let Err(e) = out.build.read(key, value) {
                        errs.push(format!("{name}: `build.{key}` {e}"));
                    }
                    continue;
                }
                let written = match value.as_str() {
                    Some(one) => vec![one.to_string()],
                    None => match value.as_array() {
                        Some(many) => {
                            let mut list = Vec::with_capacity(many.len());
                            for v in many {
                                let Some(one) = v.as_str() else {
                                    errs.push(format!(
                                        "{name}: every entry of `{section}.{key}` is a path, \
                                         written as a string"
                                    ));
                                    continue;
                                };
                                list.push(one.to_string());
                            }
                            list
                        }
                        None => {
                            errs.push(format!(
                                "{name}: `{section}.{key}` is a path, or a list of them in the \
                                 order they are applied"
                            ));
                            continue;
                        }
                    },
                };
                let mut paths = Vec::new();
                for one in &written {
                    // Relative to the file that named it, which is the only
                    // reading that survives the file moving.
                    let resolved = base.join(one);
                    if resolved.is_file() {
                        paths.push(resolved);
                        continue;
                    }
                    if resolved.is_dir() {
                        match sql_in(&resolved) {
                            Ok(files) if files.is_empty() => errs.push(format!(
                                "{name}: `{section}.{key}` names `{one}`, a directory with no \
                                 `.sql` file in it"
                            )),
                            Ok(files) => paths.extend(files),
                            Err(e) => errs.push(format!(
                                "{name}: `{section}.{key}` names `{one}`, which could not be \
                                 read: {e}"
                            )),
                        }
                        continue;
                    }
                    errs.push(format!(
                        "{name}: `{section}.{key}` names `{one}`, which is neither a file nor \
                         a directory"
                    ));
                }
                match key.as_str() {
                    "sqlite" => out.sqlite_schema = paths,
                    "postgres" => out.postgres_schema = paths,
                    _ => {}
                }
            }
        }
        (out, errs)
    }
}

impl Build {
    fn read(&mut self, key: &str, value: &toml::Value) -> Result<(), String> {
        let one = || value.as_str().ok_or_else(|| "is one string".to_string());
        let many = || -> Result<Vec<String>, String> {
            let Some(items) = value.as_array() else { return Err("is a list of strings".into()) };
            items
                .iter()
                .map(|v| v.as_str().map(str::to_string).ok_or_else(|| "is a list of strings".to_string()))
                .collect()
        };
        match key {
            "target-cpu" => self.target_cpu = Some(one()?.to_string()),
            "target-features" => self.target_features = many()?,
            "opt" => {
                let level = one()?;
                if !matches!(level, "0" | "1" | "2" | "3" | "s") {
                    return Err(format!("is `{level}`; it is 0, 1, 2, 3 or s"));
                }
                self.opt = Some(format!("-O{level}"));
            }
            "lto" => self.lto = Some(one()?.parse()?),
            "linker" => self.linker = Some(one()?.to_string()),
            "pie" => self.pie = Some(value.as_bool().ok_or("is true or false")?),
            "cflags" => self.cflags = many()?,
            "ldflags" => self.ldflags = many()?,
            _ => {}
        }
        Ok(())
    }
}

/// Every `.sql` directly in a directory, in name order.
///
/// **In name order, and every one of them.** A directory of migrations is what
/// this is for and it is the one place here that reads a convention rather
/// than a path, so the convention is stated rather than guessed: the files are
/// applied in the order their names sort in, and a `down` migration beside its
/// `up` is a file this will apply. A project with reversible migrations names
/// the `up` directory, or writes the list out, which is what the array form is
/// for.
///
/// It does not recurse. A directory of directories is a layout this would be
/// guessing at.
fn sql_in(dir: &Path) -> std::io::Result<Vec<PathBuf>> {
    let mut out: Vec<PathBuf> = Vec::new();
    for e in std::fs::read_dir(dir)? {
        let path = e?.path();
        if path.is_file() && path.extension().and_then(|x| x.to_str()) == Some("sql") {
            out.push(path);
        }
    }
    out.sort();
    Ok(out)
}

fn known() -> String {
    let sections: Vec<&str> = KEYS.iter().map(|(s, _)| *s).collect();
    format!("this file takes {}", list(&sections))
}

fn list(names: &[&str]) -> String {
    let quoted: Vec<String> = names.iter().map(|n| format!("`{n}`")).collect();
    match quoted.split_last() {
        Some((last, [])) => last.clone(),
        Some((last, rest)) => format!("{} and {last}", rest.join(", ")),
        None => "nothing".to_string(),
    }
}

#[derive(Clone, Debug)]
pub struct Dependency {
    pub features: Vec<String>,
    pub default_features: bool,
    pub optional: bool,
    pub environments: Vec<String>,
}

impl Dependency {
    fn read(value: &toml::Value) -> Result<Self, String> {
        let fields = value.as_table().ok_or("must be a table")?;
        let mut out = Self { features: Vec::new(), default_features: true, optional: false, environments: Vec::new() };
        for (key, value) in fields {
            match key.as_str() {
                "features" | "environments" => {
                    let values = value.as_array().and_then(|a| a.iter().map(|v| v.as_str().map(str::to_owned)).collect::<Option<Vec<_>>>()).ok_or_else(|| format!("`{key}` must be an array of strings"))?;
                    if key == "features" { out.features = values; }
                    else {
                        for name in &values {
                            if !matches!(name.as_str(), "native" | "browser" | "wasi") { return Err(format!("unknown environment `{name}`")); }
                        }
                        out.environments = values;
                    }
                }
                "optional" => out.optional = value.as_bool().ok_or("`optional` must be a boolean")?,
                "default-features" => out.default_features = value.as_bool().ok_or("`default-features` must be a boolean")?,
                _ => return Err(format!("has no key `{key}`; versions and aliases belong in package.json")),
            }
        }
        Ok(out)
    }
}
