use crate::config::Config;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug)]
pub struct Package {
    pub config: Config,
    pub enabled: BTreeSet<String>,
    pub active: BTreeSet<String>,
    pub edges: BTreeMap<String, PathBuf>,
    forwarded: BTreeMap<String, BTreeSet<String>>,
}

#[derive(Clone, Debug, Default)]
pub struct Graph {
    pub root: PathBuf,
    pub packages: BTreeMap<PathBuf, Package>,
    pub sources: BTreeMap<PathBuf, String>,
}

impl Package {
    fn new(mut config: Config) -> Result<Self, String> {
        let explicit: BTreeSet<_> = config
            .features
            .values()
            .flatten()
            .filter_map(|s| s.strip_prefix("dep:"))
            .map(str::to_string)
            .collect();
        for (name, dep) in &config.dependencies {
            if dep.optional && !explicit.contains(name) && !config.features.contains_key(name) {
                config
                    .features
                    .insert(name.clone(), vec![format!("dep:{name}")]);
            }
        }
        for (feature, items) in &config.features {
            for item in items {
                if config.features.contains_key(item) {
                    continue;
                }
                if let Some(dep) = item.strip_prefix("dep:") {
                    if !config.dependencies.get(dep).is_some_and(|d| d.optional) {
                        return Err(format!(
                            "feature `{feature}` names `{item}`, which is not an optional dependency"
                        ));
                    }
                } else if let Some((dep, forwarded)) = item.rsplit_once('/') {
                    if forwarded.is_empty()
                        || !config.dependencies.contains_key(dep.trim_end_matches('?'))
                    {
                        return Err(format!(
                            "feature `{feature}` forwards to unknown dependency `{item}`"
                        ));
                    }
                } else if !config.features.contains_key(item) {
                    return Err(format!(
                        "feature `{feature}` enables undeclared feature `{item}`"
                    ));
                }
            }
        }
        Ok(Self {
            config,
            enabled: BTreeSet::new(),
            active: BTreeSet::new(),
            edges: BTreeMap::new(),
            forwarded: BTreeMap::new(),
        })
    }

    fn enable(&mut self, requested: &[String]) -> Result<bool, String> {
        let mut changed = false;
        let mut pending = requested.to_vec();
        while let Some(name) = pending.pop() {
            if let Some(items) = self.config.features.get(&name) {
                if self.enabled.insert(name.clone()) {
                    changed = true;
                    pending.extend(items.iter().cloned());
                }
                continue;
            }
            if let Some(dep) = name.strip_prefix("dep:") {
                if !self
                    .config
                    .dependencies
                    .get(dep)
                    .is_some_and(|d| d.optional)
                {
                    return Err(format!("`{name}` does not name an optional dependency"));
                }
                changed |= self.active.insert(dep.to_string());
            } else if let Some((dep, feature)) = name.rsplit_once('/') {
                let weak = dep.ends_with('?');
                let dep = dep.trim_end_matches('?');
                if feature.is_empty() || !self.config.dependencies.contains_key(dep) {
                    return Err(format!("unknown dependency feature `{name}`"));
                }
                if !weak {
                    changed |= self.active.insert(dep.to_string());
                }
                changed |= self
                    .forwarded
                    .entry(dep.to_string())
                    .or_default()
                    .insert(feature.to_string());
            } else {
                return Err(format!("undeclared feature `{name}`"));
            }
        }
        Ok(changed)
    }
}

impl Graph {
    pub fn resolve(
        config: &Config,
        entry: &Path,
        opts: &crate::options::Options,
        environment: &str,
        mut resolve: impl FnMut(&Path, &str) -> Result<PathBuf, String>,
    ) -> Result<Self, String> {
        let root = config
            .source
            .as_ref()
            .and_then(|(p, _)| p.parent())
            .unwrap_or_else(|| entry.parent().unwrap())
            .to_path_buf();
        let root = root.canonicalize().map_err(|e| e.to_string())?;
        let mut out = Self {
            root: root.clone(),
            ..Self::default()
        };
        let mut root_config = config.clone();
        if opts.testing {
            for (name, dev) in &config.dev_dependencies {
                if !dev.environments.is_empty()
                    && !dev.environments.iter().any(|e| e == environment)
                {
                    continue;
                }
                if root_config.dependencies.get(name).is_some_and(|d| {
                    !d.environments.is_empty() && !d.environments.iter().any(|e| e == environment)
                }) {
                    root_config.dependencies.insert(name.clone(), dev.clone());
                    continue;
                }
                if let Some(normal) = root_config.dependencies.get_mut(name) {
                    normal.features.extend(dev.features.iter().cloned());
                    normal.default_features |= dev.default_features;
                    normal.optional = false;
                    if normal.environments.is_empty() || dev.environments.is_empty() {
                        normal.environments.clear();
                    } else {
                        normal.environments.extend(dev.environments.iter().cloned());
                    }
                } else {
                    root_config.dependencies.insert(name.clone(), dev.clone());
                }
            }
        }
        out.insert(root.clone(), root_config)?;
        let mut requested: Vec<_> = opts
            .features
            .iter()
            .flat_map(|s| s.split_whitespace().map(str::to_owned))
            .collect();
        if opts.all_features {
            requested.extend(out.packages[&root].config.features.keys().cloned());
        }
        if !opts.no_default_features && config.features.contains_key("default") {
            requested.push("default".into());
        }
        out.packages.get_mut(&root).unwrap().enable(&requested)?;
        let mut pending = VecDeque::from([root]);
        while let Some(path) = pending.pop_front() {
            let package = &out.packages[&path];
            let dependencies: Vec<_> = package
                .config
                .dependencies
                .iter()
                .filter(|(name, dep)| {
                    (!dep.optional || package.active.contains(*name))
                        && (dep.environments.is_empty()
                            || dep.environments.iter().any(|e| e == environment))
                })
                .map(|(name, dep)| {
                    let mut features = dep.features.clone();
                    features.extend(package.forwarded.get(name).into_iter().flatten().cloned());
                    (name.clone(), dep.default_features, features)
                })
                .collect();
            for (name, defaults, mut features) in dependencies {
                let cached = out.packages[&path].edges.get(&name).cloned();
                let dependency = match cached {
                    Some(p) => p,
                    None => resolve(&path.join("package.json"), &name)?
                        .canonicalize()
                        .map_err(|e| e.to_string())?,
                };
                let fresh = !out.packages.contains_key(&dependency);
                if fresh {
                    let file = dependency.join("ferrits.toml");
                    let (config, errors) = if file.is_file() {
                        Config::read(&file)
                    } else {
                        (Config::default(), Vec::new())
                    };
                    if !errors.is_empty() {
                        return Err(errors.join("\n"));
                    }
                    out.insert(dependency.clone(), config)?;
                }
                let package = out.packages.get_mut(&dependency).unwrap();
                if defaults && package.config.features.contains_key("default") {
                    features.push("default".into());
                }
                let changed = package
                    .enable(&features)
                    .map_err(|e| format!("dependency `{name}` at {}: {e}", dependency.display()))?;
                if fresh || changed {
                    pending.push_back(dependency.clone());
                }
                out.packages
                    .get_mut(&path)
                    .unwrap()
                    .edges
                    .insert(name, dependency);
            }
        }
        Ok(out)
    }

    fn insert(&mut self, root: PathBuf, config: Config) -> Result<(), String> {
        self.sources.insert(root.join("ferrits.toml"), String::new());
        if let Some((path, text)) = &config.source {
            self.sources.insert(path.clone(), text.clone());
        }
        let manifest = root.join("package.json");
        if let Ok(text) = std::fs::read_to_string(&manifest) {
            self.sources.insert(manifest, text);
        }
        self.packages.insert(root, Package::new(config)?);
        Ok(())
    }

    pub fn package(&self, file: &Path) -> Option<&Package> {
        let (root, package) = self
            .packages
            .iter()
            .filter(|(p, _)| file.starts_with(p))
            .max_by_key(|(p, _)| p.components().count())?;
        if file
            .strip_prefix(root)
            .ok()?
            .components()
            .any(|c| c.as_os_str() == "node_modules")
        {
            return None;
        }
        Some(package)
    }

    pub fn feature(&self, file: &Path, name: &str) -> Result<bool, String> {
        let Some(package) = self.package(file) else {
            return Err(format!(
                "feature `{name}` has no package configuration; declare this package in [dependencies]"
            ));
        };
        if !package.config.features.contains_key(name) {
            return Err(format!("undeclared feature `{name}`"));
        }
        Ok(package.enabled.contains(name))
    }

    pub fn check_import(&self, file: &Path, spec: &str) -> Result<(), String> {
        let Some(package) = self.package(file) else {
            return Ok(());
        };
        for name in package.config.dependencies.keys() {
            if (spec == name || spec.strip_prefix(name).is_some_and(|s| s.starts_with('/')))
                && !package.edges.contains_key(name)
            {
                return Err(format!(
                    "dependency `{name}` is inactive in this configuration"
                ));
            }
        }
        Ok(())
    }
}
