//! `tsllvm.toml`: what this compiler is told about a program that the
//! program's own source cannot say.
//!
//! A file of this project's own rather than a key in `tsconfig.json`, and that
//! is the same rule `CLAUDE.md` states for module names one level up: a
//! surface this project invented goes under a name it owns, because claiming
//! one in somebody else's namespace shadows whatever they put there next.
//! Measured, `tsc` 7.0.2 does take a `"tsllvm"` key beside `compilerOptions`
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
//! The `toml` crate is already in the tree. Measured by re-resolving with it
//! added as a direct dependency: 577 crates before and 577 after, because
//! `aube` and `aube-settings` bring it. Writing a TOML subset by hand would
//! have been the cheaper-looking option and is the wrong one: a reader that
//! accepts what TOML rejects is a divergence in a file format, and a
//! divergence is a bug here.
//!
//! **There is no `extends` chain.** `tsconfig.json` has one because its
//! ecosystem layers presets over each other; nothing layers this. The walk
//! goes up from the entry to the first `tsllvm.toml` and stops there, and the
//! paths in it are relative to that file, which is the only reading that
//! survives the file being moved.

use std::path::{Path, PathBuf};

/// What a `tsllvm.toml` said.
#[derive(Default, Clone, Debug)]
pub struct Config {
    /// The schema to check `node:sqlite` statements against, resolved against
    /// the file that named it.
    pub sqlite_schema: Option<PathBuf>,
    /// The same for postgres.
    ///
    /// Two keys and not one, because a schema is written in a dialect: a
    /// `CREATE TABLE` in sqlite's fed to postgres's parser is a compile error
    /// about a program that runs, which is the one failure this whole area
    /// takes the most care to avoid.
    pub postgres_schema: Option<PathBuf>,
}

/// Every key this file may hold, by section, which is what makes a
/// misspelling an error naming it rather than a setting that quietly does
/// nothing. A config that decides whether a program's SQL is checked at all is
/// the last place to accept a key and ignore it.
const KEYS: &[(&str, &[&str])] = &[("sql", &["sqlite", "postgres"])];

impl Config {
    /// The first `tsllvm.toml` at or above the entry, and what it says.
    ///
    /// Answers the messages rather than reporting them, because the loader
    /// owns the error list and this owns the reading.
    pub fn find(entry: &Path) -> (Config, Vec<String>) {
        let mut dir = entry.parent();
        while let Some(d) = dir {
            let path = d.join("tsllvm.toml");
            if path.is_file() {
                return Config::read(&path);
            }
            dir = d.parent();
        }
        (Config::default(), Vec::new())
    }

    fn read(path: &Path) -> (Config, Vec<String>) {
        let name = path.display();
        let Ok(text) = std::fs::read_to_string(path) else {
            return (Config::default(), vec![format!("{name} could not be read")]);
        };
        let table: toml::Table = match text.parse() {
            Ok(t) => t,
            Err(e) => return (Config::default(), vec![format!("{name}: {e}")]),
        };
        let mut out = Config::default();
        let mut errs = Vec::new();
        let base = path.parent().unwrap_or(Path::new("."));
        for (section, value) in &table {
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
                let Some(text) = value.as_str() else {
                    errs.push(format!("{name}: `{section}.{key}` is a path, written as a string"));
                    continue;
                };
                // Relative to the file that named it, which is the only
                // reading that survives the file moving.
                let resolved = base.join(text);
                if !resolved.is_file() {
                    errs.push(format!(
                        "{name}: `{section}.{key}` names `{text}`, which is not a file"
                    ));
                    continue;
                }
                match key.as_str() {
                    "sqlite" => out.sqlite_schema = Some(resolved),
                    "postgres" => out.postgres_schema = Some(resolved),
                    _ => {}
                }
            }
        }
        (out, errs)
    }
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
