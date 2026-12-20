//! Declarative `[native]` / `[[native]]` configuration in `ferrits.toml`.
//!
//! Allows any TypeScript package (workspace or `node_modules`) to bundle and
//! compile C, C++, and assembly units directly with `ferrits`'s toolchain,
//! participating in LTO, dead-code stripping, cross-compilation, and
//! `wasm32-browser` host plugins — without arbitrary build scripts.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path, PathBuf};

use crate::target::Description;

/// Preprocessor macro definition value in `defines = { FOO = true, BAR = "1" }`.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum DefineVal {
    /// `KEY = true` -> `-DKEY`
    Flag,
    /// `KEY = "val"` -> `-DKEY=val`
    Value(String),
    /// `KEY = false` -> omitted (lets an override disable a base define)
    Disabled,
}

/// Target/feature gate evaluated against `ferrits`'s compilation context.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NativeCondition {
    pub environment: Vec<String>,
    pub os: Vec<String>,
    pub arch: Vec<String>,
    pub abi: Vec<String>,
    pub threads: Option<bool>,
    pub debug: Option<bool>,
    pub features: Vec<String>,
    pub cpu_features: Vec<String>,
}

/// Browser JS host plugin providing one or more Wasm import namespaces.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BrowserHostSpec {
    pub file: PathBuf,
    pub wasm_modules: Vec<String>,
    pub headed: bool,
}

/// Target- or feature-conditional additive override inside a `[native]` group.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NativeOverride {
    pub when: NativeCondition,
    pub sources: Vec<PathBuf>,
    pub bindings: Vec<PathBuf>,
    pub includes: Vec<PathBuf>,
    pub system_includes: Vec<PathBuf>,
    pub defines: BTreeMap<String, DefineVal>,
    pub cflags: Vec<String>,
    pub cxxflags: Vec<String>,
    pub asflags: Vec<String>,
    pub libs: Vec<String>,
    pub lib_dirs: Vec<PathBuf>,
    pub frameworks: Vec<String>,
    pub pkg_config: Vec<String>,
    pub ldflags: Vec<String>,
    pub capabilities: Vec<String>,
    pub abi_headers: Vec<PathBuf>,
    pub browser_hosts: Vec<BrowserHostSpec>,
    pub unsupported: Option<String>,
}

/// One `[native]` or `[[native]]` group declared in a package's `ferrits.toml`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NativeGroup {
    pub name: String,
    pub links: Option<String>,
    pub symbol_prefix: Option<String>,
    pub when: Option<NativeCondition>,
    pub sources: Vec<PathBuf>,
    pub bindings: Vec<PathBuf>,
    pub includes: Vec<PathBuf>,
    pub system_includes: Vec<PathBuf>,
    pub defines: BTreeMap<String, DefineVal>,
    pub c_std: Option<String>,
    pub cxx_std: Option<String>,
    pub exceptions: bool,
    pub rtti: bool,
    pub unwind: bool,
    pub lto: bool,
    pub sanitize: bool,
    pub visibility: Option<String>,
    pub cflags: Vec<String>,
    pub cxxflags: Vec<String>,
    pub asflags: Vec<String>,
    pub libs: Vec<String>,
    pub lib_dirs: Vec<PathBuf>,
    pub frameworks: Vec<String>,
    pub pkg_config: Vec<String>,
    pub ldflags: Vec<String>,
    pub capabilities: Vec<String>,
    pub abi_headers: Vec<PathBuf>,
    pub browser_hosts: Vec<BrowserHostSpec>,
    pub unsupported: Option<String>,
    pub overrides: Vec<NativeOverride>,
}

impl Default for NativeGroup {
    fn default() -> Self {
        Self {
            name: String::new(),
            links: None,
            symbol_prefix: None,
            when: None,
            sources: Vec::new(),
            bindings: Vec::new(),
            includes: Vec::new(),
            system_includes: Vec::new(),
            defines: BTreeMap::new(),
            c_std: None,
            cxx_std: None,
            exceptions: false,
            rtti: false,
            unwind: false,
            lto: true,
            sanitize: true,
            visibility: None,
            cflags: Vec::new(),
            cxxflags: Vec::new(),
            asflags: Vec::new(),
            libs: Vec::new(),
            lib_dirs: Vec::new(),
            frameworks: Vec::new(),
            pkg_config: Vec::new(),
            ldflags: Vec::new(),
            capabilities: Vec::new(),
            abi_headers: Vec::new(),
            browser_hosts: Vec::new(),
            unsupported: None,
            overrides: Vec::new(),
        }
    }
}

/// Resolved, target-evaluated native build unit group ready for compilation and linking.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedNativeGroup {
    pub package_root: PathBuf,
    pub package_name: String,
    pub name: String,
    pub links: Option<String>,
    pub symbol_prefix: Option<String>,
    pub sources: Vec<PathBuf>,
    pub bindings: Vec<PathBuf>,
    pub includes: Vec<PathBuf>,
    pub system_includes: Vec<PathBuf>,
    pub defines: BTreeMap<String, DefineVal>,
    pub c_std: String,
    pub cxx_std: String,
    pub exceptions: bool,
    pub rtti: bool,
    pub unwind: bool,
    pub lto: bool,
    pub sanitize: bool,
    pub visibility: String,
    pub cflags: Vec<String>,
    pub cxxflags: Vec<String>,
    pub asflags: Vec<String>,
    pub libs: Vec<String>,
    pub lib_dirs: Vec<PathBuf>,
    pub frameworks: Vec<String>,
    pub pkg_config: Vec<String>,
    pub ldflags: Vec<String>,
    pub capabilities: BTreeSet<String>,
    pub abi_headers: Vec<PathBuf>,
    pub browser_hosts: Vec<BrowserHostSpec>,
    pub unsupported: Option<String>,
}

impl NativeCondition {
    pub fn matches<F: FnMut(&str) -> bool>(
        &self,
        target: &Description,
        debug: bool,
        pkg_features: &BTreeSet<String>,
        mut has_cpu_feature: F,
    ) -> bool {
        if !self.environment.is_empty() && !self.environment.iter().any(|e| e == target.environment) {
            return false;
        }
        if !self.os.is_empty() && !self.os.iter().any(|o| o == target.os) {
            return false;
        }
        if !self.arch.is_empty() && !self.arch.iter().any(|a| a == target.arch) {
            return false;
        }
        if !self.abi.is_empty() && !self.abi.iter().any(|a| a == target.abi) {
            return false;
        }
        if let Some(t) = self.threads && t != target.threads {
            return false;
        }
        if let Some(d) = self.debug && d != debug {
            return false;
        }
        if !self.features.iter().all(|f| pkg_features.contains(f)) {
            return false;
        }
        if !self.cpu_features.iter().all(|f| has_cpu_feature(f)) {
            return false;
        }
        true
    }
}

impl NativeGroup {
    /// Evaluate this group and its `[[native.override]]` entries for the active target/features.
    /// Returns `None` if the top-level `when` condition does not match.
    pub fn resolve<F: FnMut(&str) -> bool>(
        &self,
        package_root: &Path,
        package_name: &str,
        target: &Description,
        debug: bool,
        pkg_features: &BTreeSet<String>,
        mut has_cpu_feature: F,
    ) -> Option<ResolvedNativeGroup> {
        if let Some(cond) = &self.when
            && !cond.matches(target, debug, pkg_features, &mut has_cpu_feature)
        {
            return None;
        }
        let mut out = ResolvedNativeGroup {
            package_root: package_root.to_path_buf(),
            package_name: package_name.to_string(),
            name: if self.name.is_empty() {
                package_name.to_string()
            } else {
                self.name.clone()
            },
            links: self.links.clone(),
            symbol_prefix: self.symbol_prefix.clone(),
            sources: self.sources.clone(),
            bindings: self.bindings.clone(),
            includes: self.includes.clone(),
            system_includes: self.system_includes.clone(),
            defines: self.defines.clone(),
            c_std: self.c_std.clone().unwrap_or_else(|| "c17".into()),
            cxx_std: self.cxx_std.clone().unwrap_or_else(|| "c++20".into()),
            exceptions: self.exceptions,
            rtti: self.rtti,
            unwind: self.unwind,
            lto: self.lto,
            sanitize: self.sanitize,
            visibility: self.visibility.clone().unwrap_or_else(|| "hidden".into()),
            cflags: self.cflags.clone(),
            cxxflags: self.cxxflags.clone(),
            asflags: self.asflags.clone(),
            libs: self.libs.clone(),
            lib_dirs: self.lib_dirs.clone(),
            frameworks: self.frameworks.clone(),
            pkg_config: self.pkg_config.clone(),
            ldflags: self.ldflags.clone(),
            capabilities: self.capabilities.iter().cloned().collect(),
            abi_headers: self.abi_headers.clone(),
            browser_hosts: self.browser_hosts.clone(),
            unsupported: self.unsupported.clone(),
        };
        for ov in &self.overrides {
            if !ov.when.matches(target, debug, pkg_features, &mut has_cpu_feature) {
                continue;
            }
            out.sources.extend(ov.sources.iter().cloned());
            out.bindings.extend(ov.bindings.iter().cloned());
            out.includes.extend(ov.includes.iter().cloned());
            out.system_includes.extend(ov.system_includes.iter().cloned());
            for (k, v) in &ov.defines {
                out.defines.insert(k.clone(), v.clone());
            }
            out.cflags.extend(ov.cflags.iter().cloned());
            out.cxxflags.extend(ov.cxxflags.iter().cloned());
            out.asflags.extend(ov.asflags.iter().cloned());
            out.libs.extend(ov.libs.iter().cloned());
            out.lib_dirs.extend(ov.lib_dirs.iter().cloned());
            out.frameworks.extend(ov.frameworks.iter().cloned());
            out.pkg_config.extend(ov.pkg_config.iter().cloned());
            out.ldflags.extend(ov.ldflags.iter().cloned());
            out.capabilities.extend(ov.capabilities.iter().cloned());
            out.abi_headers.extend(ov.abi_headers.iter().cloned());
            out.browser_hosts.extend(ov.browser_hosts.iter().cloned());
            if let Some(msg) = &ov.unsupported {
                out.unsupported = Some(msg.clone());
            }
        }
        Some(out)
    }

    /// All feature names referenced by `when.features` across this group and its overrides.
    pub fn referenced_features(&self) -> Vec<&str> {
        let mut out = Vec::new();
        if let Some(w) = &self.when {
            out.extend(w.features.iter().map(String::as_str));
        }
        for ov in &self.overrides {
            out.extend(ov.when.features.iter().map(String::as_str));
        }
        out
    }
}

/// Parse `[native]` (table) or `[[native]]` (array of tables) from `ferrits.toml`.
pub fn parse_native_section(
    toml_name: &str,
    base: &Path,
    value: &toml::Value,
    errs: &mut Vec<String>,
) -> Vec<NativeGroup> {
    let tables: Vec<&toml::Table> = match value {
        toml::Value::Table(t) => vec![t],
        toml::Value::Array(arr) => {
            let mut out = Vec::with_capacity(arr.len());
            for (idx, item) in arr.iter().enumerate() {
                match item.as_table() {
                    Some(t) => out.push(t),
                    None => errs.push(format!("{toml_name}: `native[{idx}]` must be a table")),
                }
            }
            out
        }
        _ => {
            errs.push(format!("{toml_name}: `native` must be a table `[native]` or array `[[native]]`"));
            return Vec::new();
        }
    };
    let mut groups = Vec::with_capacity(tables.len());
    let mut seen_names: BTreeMap<String, usize> = BTreeMap::new();
    for (idx, table) in tables.iter().enumerate() {
        let label = if tables.len() == 1 {
            "native".to_string()
        } else {
            format!("native[{idx}]")
        };
        let group = parse_group(toml_name, &label, base, table, errs);
        if !group.name.is_empty()
            && let Some(first_idx) = seen_names.insert(group.name.clone(), idx)
        {
            errs.push(format!(
                "{toml_name}: duplicate native group `name = \"{}\"` in `{label}` \
                 (first declared in `native[{first_idx}]`); use distinct names or `[[native.override]]`",
                group.name
            ));
        }
        groups.push(group);
    }
    groups
}

fn parse_group(
    toml_name: &str,
    label: &str,
    base: &Path,
    table: &toml::Table,
    errs: &mut Vec<String>,
) -> NativeGroup {
    let errs_before = errs.len();
    let mut g = NativeGroup::default();
    for (key, value) in table {
        match key.as_str() {
            "name" => read_non_empty_ident(toml_name, label, key, value, errs, |s| g.name = s),
            "links" => read_non_empty_ident(toml_name, label, key, value, errs, |s| g.links = Some(s)),
            "symbol-prefix" => read_non_empty_ident(toml_name, label, key, value, errs, |s| g.symbol_prefix = Some(s)),
            "c-std" => read_lang_std(toml_name, label, key, value, errs, |s| g.c_std = Some(s)),
            "cxx-std" => read_lang_std(toml_name, label, key, value, errs, |s| g.cxx_std = Some(s)),
            "visibility" => match value.as_str() {
                Some(s) if matches!(s, "hidden" | "default") => g.visibility = Some(s.to_string()),
                Some(_) => errs.push(format!("{toml_name}: `{label}.visibility` must be `hidden` or `default`")),
                None => errs.push(format!("{toml_name}: `{label}.visibility` must be a string")),
            },
            "unsupported" => read_str(toml_name, label, key, value, errs, |s| g.unsupported = Some(s)),
            "exceptions" => read_bool(toml_name, label, key, value, errs, |b| g.exceptions = b),
            "rtti" => read_bool(toml_name, label, key, value, errs, |b| g.rtti = b),
            "unwind" => read_bool(toml_name, label, key, value, errs, |b| g.unwind = b),
            "lto" => read_bool(toml_name, label, key, value, errs, |b| g.lto = b),
            "sanitize" => read_bool(toml_name, label, key, value, errs, |b| g.sanitize = b),
            "sources" => g.sources = read_glob_paths(toml_name, label, key, base, value, errs),
            "bindings" => g.bindings = read_glob_paths(toml_name, label, key, base, value, errs),
            "includes" => g.includes = read_rel_dirs(toml_name, label, key, base, value, errs),
            "system-includes" => g.system_includes = read_rel_dirs(toml_name, label, key, base, value, errs),
            "lib-dirs" => g.lib_dirs = read_rel_dirs(toml_name, label, key, base, value, errs),
            "abi-header" | "abi-headers" => g.abi_headers.extend(read_rel_files(toml_name, label, key, base, value, errs)),
            "defines" => read_defines(toml_name, label, value, &mut g.defines, errs),
            "cflags" => g.cflags = read_str_list(toml_name, label, key, value, errs),
            "cxxflags" => g.cxxflags = read_str_list(toml_name, label, key, value, errs),
            "asflags" => g.asflags = read_str_list(toml_name, label, key, value, errs),
            "libs" => g.libs = read_libs(toml_name, label, value, errs),
            "frameworks" => g.frameworks = read_str_list(toml_name, label, key, value, errs),
            "pkg-config" => g.pkg_config = read_str_list(toml_name, label, key, value, errs),
            "ldflags" => g.ldflags = read_str_list(toml_name, label, key, value, errs),
            "capabilities" => g.capabilities = read_capabilities(toml_name, label, value, errs),
            "browser-hosts" => g.browser_hosts = read_browser_hosts(toml_name, label, base, value, errs),
            "when" => match value.as_table() {
                Some(t) => g.when = Some(parse_condition(toml_name, &format!("{label}.when"), t, errs)),
                None => errs.push(format!("{toml_name}: `{label}.when` must be a table")),
            },
            "override" => match value.as_array() {
                Some(arr) => {
                    for (oidx, item) in arr.iter().enumerate() {
                        let olabel = format!("{label}.override[{oidx}]");
                        match item.as_table() {
                            Some(t) => g.overrides.push(parse_override(toml_name, &olabel, base, t, errs)),
                            None => errs.push(format!("{toml_name}: `{olabel}` must be a table")),
                        }
                    }
                }
                None => errs.push(format!("{toml_name}: `{label}.override` must be an array of tables `[[{label}.override]]`")),
            },
            other => errs.push(format!("{toml_name}: `{label}` has no key `{other}`")),
        }
    }
    let has_content = !g.sources.is_empty()
        || !g.bindings.is_empty()
        || !g.libs.is_empty()
        || !g.frameworks.is_empty()
        || !g.pkg_config.is_empty()
        || !g.ldflags.is_empty()
        || !g.capabilities.is_empty()
        || !g.browser_hosts.is_empty()
        || g.unsupported.is_some()
        || !g.overrides.is_empty();
    if !has_content && errs.len() == errs_before {
        errs.push(format!(
            "{toml_name}: `{label}` declares no `sources`, `bindings`, link flags, `browser-hosts`, or `override` entries"
        ));
    }
    g
}

fn parse_override(
    toml_name: &str,
    label: &str,
    base: &Path,
    table: &toml::Table,
    errs: &mut Vec<String>,
) -> NativeOverride {
    let mut ov = NativeOverride::default();
    let mut saw_when = false;
    for (key, value) in table {
        match key.as_str() {
            "when" => {
                saw_when = true;
                match value.as_table() {
                    Some(t) => ov.when = parse_condition(toml_name, &format!("{label}.when"), t, errs),
                    None => errs.push(format!("{toml_name}: `{label}.when` must be a table")),
                }
            }
            "sources" => ov.sources = read_glob_paths(toml_name, label, key, base, value, errs),
            "bindings" => ov.bindings = read_glob_paths(toml_name, label, key, base, value, errs),
            "includes" => ov.includes = read_rel_dirs(toml_name, label, key, base, value, errs),
            "system-includes" => ov.system_includes = read_rel_dirs(toml_name, label, key, base, value, errs),
            "lib-dirs" => ov.lib_dirs = read_rel_dirs(toml_name, label, key, base, value, errs),
            "abi-header" | "abi-headers" => ov.abi_headers.extend(read_rel_files(toml_name, label, key, base, value, errs)),
            "defines" => read_defines(toml_name, label, value, &mut ov.defines, errs),
            "cflags" => ov.cflags = read_str_list(toml_name, label, key, value, errs),
            "cxxflags" => ov.cxxflags = read_str_list(toml_name, label, key, value, errs),
            "asflags" => ov.asflags = read_str_list(toml_name, label, key, value, errs),
            "libs" => ov.libs = read_libs(toml_name, label, value, errs),
            "frameworks" => ov.frameworks = read_str_list(toml_name, label, key, value, errs),
            "pkg-config" => ov.pkg_config = read_str_list(toml_name, label, key, value, errs),
            "ldflags" => ov.ldflags = read_str_list(toml_name, label, key, value, errs),
            "capabilities" => ov.capabilities = read_capabilities(toml_name, label, value, errs),
            "browser-hosts" => ov.browser_hosts = read_browser_hosts(toml_name, label, base, value, errs),
            "unsupported" => read_str(toml_name, label, key, value, errs, |s| ov.unsupported = Some(s)),
            other => errs.push(format!("{toml_name}: `{label}` has no key `{other}`")),
        }
    }
    if !saw_when {
        errs.push(format!("{toml_name}: `{label}` requires a `when` condition"));
    }
    ov
}

fn parse_condition(
    toml_name: &str,
    label: &str,
    table: &toml::Table,
    errs: &mut Vec<String>,
) -> NativeCondition {
    let mut c = NativeCondition::default();
    for (key, value) in table {
        match key.as_str() {
            "environment" => {
                c.environment = read_str_or_list(toml_name, label, key, value, errs);
                for env in &c.environment {
                    if !matches!(env.as_str(), "native" | "browser" | "wasi") {
                        errs.push(format!("{toml_name}: `{label}.environment` has unknown environment `{env}`"));
                    }
                }
            }
            "os" => {
                c.os = read_str_or_list(toml_name, label, key, value, errs);
                for os in &c.os {
                    if !matches!(os.as_str(), "linux" | "macos" | "wasi" | "none" | "windows") {
                        errs.push(format!("{toml_name}: `{label}.os` has unknown os `{os}`"));
                    }
                }
            }
            "arch" => {
                c.arch = read_str_or_list(toml_name, label, key, value, errs);
                for arch in &c.arch {
                    if !matches!(arch.as_str(), "x86_64" | "aarch64" | "wasm32" | "riscv64") {
                        errs.push(format!("{toml_name}: `{label}.arch` has unknown arch `{arch}`"));
                    }
                }
            }
            "abi" => c.abi = read_str_or_list(toml_name, label, key, value, errs),
            "threads" => read_bool(toml_name, label, key, value, errs, |b| c.threads = Some(b)),
            "debug" => read_bool(toml_name, label, key, value, errs, |b| c.debug = Some(b)),
            "features" => c.features = read_str_or_list(toml_name, label, key, value, errs),
            "cpu-features" => c.cpu_features = read_str_or_list(toml_name, label, key, value, errs),
            other => errs.push(format!("{toml_name}: `{label}` has no key `{other}`")),
        }
    }
    c
}

fn read_str(
    toml_name: &str,
    label: &str,
    key: &str,
    value: &toml::Value,
    errs: &mut Vec<String>,
    set: impl FnOnce(String),
) {
    match value.as_str() {
        Some(s) => set(s.to_string()),
        None => errs.push(format!("{toml_name}: `{label}.{key}` must be a string")),
    }
}

fn read_non_empty_ident(
    toml_name: &str,
    label: &str,
    key: &str,
    value: &toml::Value,
    errs: &mut Vec<String>,
    set: impl FnOnce(String),
) {
    match value.as_str() {
        Some("") => {
            errs.push(format!("{toml_name}: `{label}.{key}` must not be empty"));
        }
        Some(s) if s.chars().any(char::is_whitespace) => {
            errs.push(format!(
                "{toml_name}: `{label}.{key}` value `{s}` must not contain whitespace"
            ));
        }
        Some(s) => set(s.to_string()),
        None => errs.push(format!("{toml_name}: `{label}.{key}` must be a string")),
    }
}

fn read_lang_std(
    toml_name: &str,
    label: &str,
    key: &str,
    value: &toml::Value,
    errs: &mut Vec<String>,
    set: impl FnOnce(String),
) {
    let Some(s) = value.as_str() else {
        errs.push(format!("{toml_name}: `{label}.{key}` must be a string"));
        return;
    };
    if s.is_empty() {
        errs.push(format!("{toml_name}: `{label}.{key}` must not be empty"));
        return;
    }
    if s.starts_with('-') {
        errs.push(format!(
            "{toml_name}: `{label}.{key}` has invalid standard `{s}` (omit `-std=`)"
        ));
        return;
    }
    if !s
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '_' | '.' | ':'))
    {
        errs.push(format!(
            "{toml_name}: `{label}.{key}` has invalid standard `{s}`"
        ));
        return;
    }
    if key == "c-std" && s.contains("++") {
        errs.push(format!(
            "{toml_name}: `{label}.c-std` value `{s}` is a C++ standard; use `cxx-std` instead"
        ));
        return;
    }
    set(s.to_string());
}

fn read_bool(
    toml_name: &str,
    label: &str,
    key: &str,
    value: &toml::Value,
    errs: &mut Vec<String>,
    set: impl FnOnce(bool),
) {
    match value.as_bool() {
        Some(b) => set(b),
        None => errs.push(format!("{toml_name}: `{label}.{key}` must be true or false")),
    }
}

fn read_str_list(
    toml_name: &str,
    label: &str,
    key: &str,
    value: &toml::Value,
    errs: &mut Vec<String>,
) -> Vec<String> {
    let Some(items) = value.as_array() else {
        errs.push(format!("{toml_name}: `{label}.{key}` must be an array of strings"));
        return Vec::new();
    };
    let mut out = Vec::with_capacity(items.len());
    for v in items {
        match v.as_str() {
            Some(s) => out.push(s.to_string()),
            None => errs.push(format!("{toml_name}: every entry of `{label}.{key}` must be a string")),
        }
    }
    out
}

fn read_str_or_list(
    toml_name: &str,
    label: &str,
    key: &str,
    value: &toml::Value,
    errs: &mut Vec<String>,
) -> Vec<String> {
    if let Some(s) = value.as_str() {
        return vec![s.to_string()];
    }
    read_str_list(toml_name, label, key, value, errs)
}

fn check_confined(toml_name: &str, label: &str, key: &str, rel: &str, base: &Path, errs: &mut Vec<String>) -> Option<PathBuf> {
    if rel.is_empty() {
        errs.push(format!("{toml_name}: `{label}.{key}` path must not be empty"));
        return None;
    }
    let p = Path::new(rel);
    if p.is_absolute() {
        errs.push(format!("{toml_name}: `{label}.{key}` path `{rel}` must be relative to the package root"));
        return None;
    }
    let mut depth: isize = 0;
    for c in p.components() {
        match c {
            Component::ParentDir => {
                depth -= 1;
                if depth < 0 {
                    errs.push(format!("{toml_name}: `{label}.{key}` path `{rel}` escapes the package root"));
                    return None;
                }
            }
            Component::Normal(_) => depth += 1,
            Component::CurDir => {}
            _ => {
                errs.push(format!("{toml_name}: `{label}.{key}` path `{rel}` is invalid"));
                return None;
            }
        }
    }
    Some(base.join(p))
}

fn read_glob_paths(
    toml_name: &str,
    label: &str,
    key: &str,
    base: &Path,
    value: &toml::Value,
    errs: &mut Vec<String>,
) -> Vec<PathBuf> {
    let raw = read_str_or_list(toml_name, label, key, value, errs);
    let mut out = Vec::new();
    for entry in raw {
        if entry.contains("**") {
            errs.push(format!(
                "{toml_name}: `{label}.{key}` entry `{entry}` uses recursive `**`; use explicit paths or single-directory `dir/*.ext`"
            ));
            continue;
        }
        if let Some(star) = entry.find('*') {
            // Single-directory wildcard only: `*` must appear in the final path component.
            if entry[star..].contains('/') || entry[star..].contains('\\') {
                errs.push(format!("{toml_name}: `{label}.{key}` wildcard `{entry}` may only match filenames in one directory"));
                continue;
            }
            let p = Path::new(&entry);
            let dir_rel = p.parent().map(|d| d.to_string_lossy().into_owned()).unwrap_or_default();
            let dir = if dir_rel.is_empty() {
                base.to_path_buf()
            } else {
                let Some(d) = check_confined(toml_name, label, key, &dir_rel, base, errs) else { continue };
                d
            };
            let pattern = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
            let (prefix, suffix) = pattern.split_once('*').unwrap_or(("", ""));
            if suffix.contains('*') {
                errs.push(format!("{toml_name}: `{label}.{key}` wildcard `{entry}` may contain at most one `*`"));
                continue;
            }
            let mut matched = Vec::new();
            match std::fs::read_dir(&dir) {
                Ok(rd) => {
                    for e in rd.flatten() {
                        let path = e.path();
                        if !path.is_file() {
                            continue;
                        }
                        let Some(name) = path.file_name().and_then(|n| n.to_str()) else { continue };
                        if name.starts_with(prefix) && name.ends_with(suffix) && name.len() >= prefix.len() + suffix.len() {
                            matched.push(path);
                        }
                    }
                }
                Err(e) => {
                    errs.push(format!("{toml_name}: `{label}.{key}` directory `{}` could not be read: {e}", dir.display()));
                    continue;
                }
            }
            matched.sort();
            if matched.is_empty() {
                errs.push(format!("{toml_name}: `{label}.{key}` pattern `{entry}` matched no files"));
            } else {
                out.extend(matched);
            }
        } else if let Some(full) = check_confined(toml_name, label, key, &entry, base, errs) {
            if !full.is_file() {
                errs.push(format!("{toml_name}: `{label}.{key}` names `{entry}`, which does not exist"));
            } else {
                out.push(full);
            }
        }
    }
    out
}

fn read_rel_dirs(
    toml_name: &str,
    label: &str,
    key: &str,
    base: &Path,
    value: &toml::Value,
    errs: &mut Vec<String>,
) -> Vec<PathBuf> {
    let raw = read_str_or_list(toml_name, label, key, value, errs);
    let mut out = Vec::new();
    for entry in raw {
        if let Some(full) = check_confined(toml_name, label, key, &entry, base, errs) {
            if !full.is_dir() {
                errs.push(format!("{toml_name}: `{label}.{key}` names `{entry}`, which is not a directory"));
            } else {
                out.push(full);
            }
        }
    }
    out
}

fn read_rel_files(
    toml_name: &str,
    label: &str,
    key: &str,
    base: &Path,
    value: &toml::Value,
    errs: &mut Vec<String>,
) -> Vec<PathBuf> {
    let raw = read_str_or_list(toml_name, label, key, value, errs);
    let mut out = Vec::new();
    for entry in raw {
        if let Some(full) = check_confined(toml_name, label, key, &entry, base, errs) {
            if !full.is_file() {
                errs.push(format!("{toml_name}: `{label}.{key}` names `{entry}`, which does not exist"));
            } else {
                out.push(full);
            }
        }
    }
    out
}

fn check_define_name(toml_name: &str, label: &str, name: &str, errs: &mut Vec<String>) -> bool {
    if name.is_empty() {
        errs.push(format!("{toml_name}: `{label}.defines` has an empty macro name"));
        return false;
    }
    if name.starts_with('-') {
        errs.push(format!(
            "{toml_name}: `{label}.defines` has invalid macro name `{name}` (omit `-D`)"
        ));
        return false;
    }
    let mut chars = name.chars();
    let valid = chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_');
    if !valid {
        errs.push(format!(
            "{toml_name}: `{label}.defines` has invalid macro name `{name}`"
        ));
        return false;
    }
    true
}

fn read_defines(
    toml_name: &str,
    label: &str,
    value: &toml::Value,
    out: &mut BTreeMap<String, DefineVal>,
    errs: &mut Vec<String>,
) {
    match value {
        toml::Value::Table(t) => {
            for (k, v) in t {
                if !check_define_name(toml_name, label, k, errs) {
                    continue;
                }
                match v {
                    toml::Value::Boolean(true) => { out.insert(k.clone(), DefineVal::Flag); }
                    toml::Value::Boolean(false) => { out.insert(k.clone(), DefineVal::Disabled); }
                    toml::Value::String(s) => { out.insert(k.clone(), DefineVal::Value(s.clone())); }
                    toml::Value::Integer(n) => { out.insert(k.clone(), DefineVal::Value(n.to_string())); }
                    _ => errs.push(format!("{toml_name}: `{label}.defines.{k}` must be a bool, string, or integer")),
                }
            }
        }
        toml::Value::Array(arr) => {
            for v in arr {
                let Some(s) = v.as_str() else {
                    errs.push(format!("{toml_name}: every entry of `{label}.defines` must be a string"));
                    continue;
                };
                if let Some((k, val)) = s.split_once('=') {
                    if check_define_name(toml_name, label, k, errs) {
                        out.insert(k.to_string(), DefineVal::Value(val.to_string()));
                    }
                } else if check_define_name(toml_name, label, s, errs) {
                    out.insert(s.to_string(), DefineVal::Flag);
                }
            }
        }
        _ => errs.push(format!("{toml_name}: `{label}.defines` must be a table or array of strings")),
    }
}

fn read_libs(
    toml_name: &str,
    label: &str,
    value: &toml::Value,
    errs: &mut Vec<String>,
) -> Vec<String> {
    let list = read_str_list(toml_name, label, "libs", value, errs);
    let mut out = Vec::with_capacity(list.len());
    for lib in list {
        if lib.is_empty()
            || lib.starts_with('-')
            || !lib.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '+' | '.'))
        {
            errs.push(format!("{toml_name}: `{label}.libs` has invalid library name `{lib}` (omit `-l`)"));
        } else {
            out.push(lib);
        }
    }
    out
}

fn read_capabilities(
    toml_name: &str,
    label: &str,
    value: &toml::Value,
    errs: &mut Vec<String>,
) -> Vec<String> {
    let list = read_str_list(toml_name, label, "capabilities", value, errs);
    let mut out = Vec::with_capacity(list.len());
    for cap in list {
        if !matches!(cap.as_str(), "window") {
            errs.push(format!("{toml_name}: `{label}.capabilities` has unknown host capability `{cap}`; supported: `window`"));
        } else {
            out.push(cap);
        }
    }
    out
}

fn read_browser_hosts(
    toml_name: &str,
    label: &str,
    base: &Path,
    value: &toml::Value,
    errs: &mut Vec<String>,
) -> Vec<BrowserHostSpec> {
    let Some(arr) = value.as_array() else {
        errs.push(format!("{toml_name}: `{label}.browser-hosts` must be an array of tables"));
        return Vec::new();
    };
    let mut out = Vec::with_capacity(arr.len());
    for (idx, item) in arr.iter().enumerate() {
        let hlabel = format!("{label}.browser-hosts[{idx}]");
        let Some(t) = item.as_table() else {
            errs.push(format!("{toml_name}: `{hlabel}` must be a table"));
            continue;
        };
        let mut file: Option<PathBuf> = None;
        let mut wasm_modules = Vec::new();
        let mut headed = false;
        for (k, v) in t {
            match k.as_str() {
                "file" => {
                    if let Some(s) = v.as_str() {
                        if let Some(full) = check_confined(toml_name, &hlabel, "file", s, base, errs) {
                            if !full.is_file() {
                                errs.push(format!("{toml_name}: `{hlabel}.file` names `{s}`, which does not exist"));
                            } else {
                                file = Some(full);
                            }
                        }
                    } else {
                        errs.push(format!("{toml_name}: `{hlabel}.file` must be a string"));
                    }
                }
                "wasm-modules" => {
                    wasm_modules = read_str_or_list(toml_name, &hlabel, k, v, errs);
                    for m in &wasm_modules {
                        if m.is_empty() || m.chars().any(char::is_whitespace) {
                            errs.push(format!(
                                "{toml_name}: `{hlabel}.wasm-modules` has invalid module name `{m}`"
                            ));
                        }
                    }
                }
                "headed" => read_bool(toml_name, &hlabel, k, v, errs, |b| headed = b),
                other => errs.push(format!("{toml_name}: `{hlabel}` has no key `{other}`")),
            }
        }
        let Some(file) = file else {
            errs.push(format!("{toml_name}: `{hlabel}` requires `file`"));
            continue;
        };
        if wasm_modules.is_empty() {
            errs.push(format!("{toml_name}: `{hlabel}` requires non-empty `wasm-modules`"));
            continue;
        }
        out.push(BrowserHostSpec { file, wasm_modules, headed });
    }
    out
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    use super::DefineVal;
    use crate::config::Config;

    static COUNTER: AtomicU64 = AtomicU64::new(0);

    struct TestDir(PathBuf);

    impl TestDir {
        fn new(tag: &str) -> Self {
            let id = COUNTER.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!(
                "ferrits-native-cfg-{tag}-{}-{id}",
                std::process::id()
            ));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        fn write(&self, rel: &str, content: &str) -> PathBuf {
            let p = self.0.join(rel);
            if let Some(parent) = p.parent() {
                std::fs::create_dir_all(parent).unwrap();
            }
            std::fs::write(&p, content).unwrap();
            p
        }

        fn read_manifest(&self, toml: &str) -> (Config, Vec<String>) {
            let path = self.write("ferrits.toml", toml);
            Config::read(&path)
        }
    }

    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn accepts_valid_native_manifests() {
        let dir = TestDir::new("valid");
        dir.write("c/shim.c", "int f(void) { return 1; }\n");
        dir.write("vendor/a.c", "int a(void) { return 2; }\n");
        dir.write("include/abi.h", "int f(void);\n");
        dir.write("src/raw.d.ts", "export declare function f(): number;\n");

        let (cfg, errs) = dir.read_manifest(
            r#"
[[native]]
name = "demo-shim"
links = "demo"
sources = ["c/shim.c"]
bindings = ["src/raw.d.ts"]
includes = ["include"]
abi-headers = ["include/abi.h"]
c-std = "gnu17"
cxx-std = "c++20"
defines = { ENABLED = true, SCALE = "2" }

[[native.override]]
when.os = ["linux"]
libs = ["m", "pthread"]

[[native]]
name = "demo-vendor"
sources = ["vendor/*.c"]
c-std = "c17"
"#,
        );
        assert!(errs.is_empty(), "expected no errors, got: {errs:?}");
        assert_eq!(cfg.native.len(), 2);
        assert_eq!(cfg.native[0].name, "demo-shim");
        assert_eq!(cfg.native[0].defines.get("SCALE"), Some(&DefineVal::Value("2".into())));
        assert_eq!(cfg.native[1].sources.len(), 1);

        // Bindings-only (e.g. Refused<...> stubs) and libs-only groups remain valid.
        let (_, errs_bindings) = dir.read_manifest(
            r#"
[native]
bindings = ["src/raw.d.ts"]
"#,
        );
        assert!(errs_bindings.is_empty(), "got: {errs_bindings:?}");

        let (_, errs_libs) = dir.read_manifest(
            r#"
[native]
libs = ["z"]
"#,
        );
        assert!(errs_libs.is_empty(), "got: {errs_libs:?}");
    }

    #[test]
    fn rejects_duplicate_group_names() {
        let dir = TestDir::new("dup-name");
        dir.write("c/a.c", "int a(void) { return 1; }\n");
        dir.write("c/b.c", "int b(void) { return 2; }\n");

        let (_, errs) = dir.read_manifest(
            r#"
[[native]]
name = "shared"
sources = ["c/a.c"]

[[native]]
name = "shared"
sources = ["c/b.c"]
"#,
        );
        assert!(
            errs.iter().any(|e| e.contains("ferrits.toml")
                && e.contains("duplicate native group")
                && e.contains("shared")),
            "expected duplicate native group diagnostic, got: {errs:?}"
        );
    }

    #[test]
    fn rejects_empty_group_and_invalid_identifiers() {
        let dir = TestDir::new("empty-group");

        let (_, errs) = dir.read_manifest(
            r#"
[native]
c-std = "c17"
"#,
        );
        assert!(
            errs.iter().any(|e| e.contains("ferrits.toml") && e.contains("declares no")),
            "expected empty native group diagnostic, got: {errs:?}"
        );

        let (_, errs2) = dir.read_manifest(
            r#"
[native]
name = ""
links = "bad name"
symbol-prefix = ""
libs = ["z"]
"#,
        );
        assert!(
            errs2.iter().any(|e| e.contains("native.name") && e.contains("must not be empty")),
            "expected empty name diagnostic, got: {errs2:?}"
        );
        assert!(
            errs2.iter().any(|e| e.contains("native.links") && e.contains("whitespace")),
            "expected links whitespace diagnostic, got: {errs2:?}"
        );
        assert!(
            errs2
                .iter()
                .any(|e| e.contains("native.symbol-prefix") && e.contains("must not be empty")),
            "expected symbol-prefix diagnostic, got: {errs2:?}"
        );
    }

    #[test]
    fn rejects_missing_sources_and_abi_headers() {
        let dir = TestDir::new("missing-files");
        dir.write("c/ok.c", "int ok(void) { return 0; }\n");

        let (_, errs_src) = dir.read_manifest(
            r#"
[native]
sources = ["c/missing.c"]
"#,
        );
        assert!(
            errs_src
                .iter()
                .any(|e| e.contains("native.sources") && e.contains("c/missing.c") && e.contains("does not exist")),
            "expected missing source diagnostic, got: {errs_src:?}"
        );
        assert!(
            !errs_src.iter().any(|e| e.contains("declares no")),
            "should not emit redundant empty-group error when sources failed: {errs_src:?}"
        );

        let (_, errs_abi) = dir.read_manifest(
            r#"
[native]
sources = ["c/ok.c"]
abi-headers = ["include/missing.h"]
"#,
        );
        assert!(
            errs_abi
                .iter()
                .any(|e| e.contains("native.abi-headers") && e.contains("include/missing.h") && e.contains("does not exist")),
            "expected missing abi-header diagnostic, got: {errs_abi:?}"
        );

        let (_, errs_glob) = dir.read_manifest(
            r#"
[native]
sources = ["c/*.cpp"]
"#,
        );
        assert!(
            errs_glob.iter().any(|e| e.contains("matched no files")),
            "expected unmatched glob diagnostic, got: {errs_glob:?}"
        );
    }

    #[test]
    fn rejects_invalid_language_standards_and_defines() {
        let dir = TestDir::new("bad-std");
        dir.write("c/ok.c", "int ok(void) { return 0; }\n");

        let (_, errs_flag) = dir.read_manifest(
            r#"
[native]
sources = ["c/ok.c"]
c-std = "-std=c17"
"#,
        );
        assert!(
            errs_flag
                .iter()
                .any(|e| e.contains("native.c-std") && e.contains("omit `-std=`")),
            "expected leading-dash c-std diagnostic, got: {errs_flag:?}"
        );

        let (_, errs_cpp_in_c) = dir.read_manifest(
            r#"
[native]
sources = ["c/ok.c"]
c-std = "c++20"
"#,
        );
        assert!(
            errs_cpp_in_c
                .iter()
                .any(|e| e.contains("native.c-std") && e.contains("cxx-std")),
            "expected c++ in c-std diagnostic, got: {errs_cpp_in_c:?}"
        );

        let (_, errs_ws) = dir.read_manifest(
            r#"
[native]
sources = ["c/ok.c"]
cxx-std = "c++ 20"
defines = { "-DFOO" = true }
"#,
        );
        assert!(
            errs_ws.iter().any(|e| e.contains("native.cxx-std") && e.contains("invalid standard")),
            "expected whitespace cxx-std diagnostic, got: {errs_ws:?}"
        );
        assert!(
            errs_ws.iter().any(|e| e.contains("native.defines") && e.contains("omit `-D`")),
            "expected leading -D defines diagnostic, got: {errs_ws:?}"
        );

        let (_, errs_empty_std) = dir.read_manifest(
            r#"
[native]
sources = ["c/ok.c"]
c-std = ""
defines = ["123BAD=1"]
"#,
        );
        assert!(
            errs_empty_std
                .iter()
                .any(|e| e.contains("native.c-std") && e.contains("must not be empty")),
            "expected empty c-std diagnostic, got: {errs_empty_std:?}"
        );
        assert!(
            errs_empty_std
                .iter()
                .any(|e| e.contains("native.defines") && e.contains("invalid macro name")),
            "expected invalid macro name diagnostic, got: {errs_empty_std:?}"
        );
    }
}
