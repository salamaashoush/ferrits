use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::process::Stdio;
use std::sync::{Arc, Mutex, OnceLock};

#[derive(Clone, Debug)]
pub struct Config {
    pub target: Option<String>,
    pub flags: Vec<String>,
    requested: Vec<String>,
    info: OnceLock<Result<Info, String>>,
    validated: Arc<Mutex<BTreeMap<String, Result<(), String>>>>,
}

#[derive(Clone, Debug)]
pub struct Info {
    pub cpu: String,
    pub enabled: BTreeSet<String>,
    pub disabled: BTreeSet<String>,
    /// The two attributes as the backend wrote them, ready to append to an
    /// attribute group.
    pub attributes: String,
}

impl Config {
    pub fn resolve(
        opts: &crate::options::Options,
        build: &crate::config::Build,
        target: &crate::target::Description,
    ) -> Result<Self, String> {
        let mut flags = build.cflags.clone();
        if let Some(cpu) = opts.target_cpu.as_ref().or(build.target_cpu.as_ref()) {
            if !identifier(cpu) {
                return Err(format!("invalid target CPU `{cpu}`"));
            }
            flags.push(crate::toolchain::cpu_flag(
                target.triple.as_deref(),
                target.arch,
                cpu,
            ));
        }
        let mut requested = Vec::new();
        for setting in build.target_features.iter().chain(&opts.target_features) {
            let Some(name) = setting
                .strip_prefix('+')
                .or_else(|| setting.strip_prefix('-'))
            else {
                return Err(format!(
                    "target feature `{setting}` requires a + or - prefix"
                ));
            };
            if !identifier(name) {
                return Err(format!("invalid target feature `{name}`"));
            }
            requested.push(name.to_string());
            flags.extend([
                "-Xclang".into(),
                "-target-feature".into(),
                "-Xclang".into(),
                setting.clone(),
            ]);
        }
        flags.extend(opts.cflags.iter().cloned());
        let mut out = Self {
            target: target.triple.clone(),
            flags,
            requested,
            info: OnceLock::new(),
            validated: Arc::default(),
        };
        if out
            .flags
            .iter()
            .any(|f| matches!(f.as_str(), "-march=native" | "-mcpu=native"))
        {
            let info = out.info()?.clone();
            for flag in &mut out.flags {
                if matches!(flag.as_str(), "-march=native" | "-mcpu=native") {
                    *flag = crate::toolchain::cpu_flag(
                        target.triple.as_deref(),
                        target.arch,
                        &info.cpu,
                    );
                }
            }
            for (sign, names) in [("+", &info.enabled), ("-", &info.disabled)] {
                for name in names {
                    out.flags.extend([
                        "-Xclang".into(),
                        "-target-feature".into(),
                        "-Xclang".into(),
                        format!("{sign}{name}"),
                    ]);
                }
            }
            out.info = OnceLock::new();
        }
        Ok(out)
    }

    pub fn identity(&self) -> String {
        use std::hash::Hasher;
        let mut hash = std::collections::hash_map::DefaultHasher::new();
        crate::toolchain::Toolchain::select(self.target.clone()).hash_into(&mut hash);
        format!(
            "{:?};{:?};{:?};{}",
            self.target,
            self.flags,
            self.info.get(),
            hash.finish()
        )
    }

    pub fn info(&self) -> Result<&Info, String> {
        self.info
            .get_or_init(|| {
                for feature in &self.requested {
                    self.validate(feature)?;
                }
                self.probe(None)
            })
            .as_ref()
            .map_err(Clone::clone)
    }

    /// The `"target-cpu"` and `"target-features"` the backend gives a C
    /// function compiled with these flags, which is every runtime function.
    ///
    /// The emitted module states the same two on its own functions. A
    /// function without them is compiled for whatever CPU the backend
    /// running it defaults to, and under LTO that is the linker's: ld64 asks
    /// for `cyclone` on arm64 while clang compiles the runtime for `apple-m1`,
    /// so no runtime function had a feature set the caller's included and the
    /// inliner refused every one, `ts_obj_dup` among them. lld is handed the
    /// `-march` CPU by clang and so matched by accident.
    ///
    /// Kept on disk by toolchain and flags: the probe is a compiler run of its
    /// own, and a third of a small build.
    pub fn function_attributes(&self) -> Result<String, String> {
        use std::hash::{Hash, Hasher};
        if self.flags.is_empty()
            && llvm_backend::available()
            && std::env::var_os("FERRITS_USE_CLANG").is_none()
            && let Some(attrs) = default_target_attributes(self.target.as_deref())
        {
            return Ok(attrs.to_string());
        }
        let mut hash = std::collections::hash_map::DefaultHasher::new();
        let tc = crate::toolchain::Toolchain::select(self.target.clone());
        tc.hash_into(&mut hash);
        tc.arch_flags(&self.flags).hash(&mut hash);
        self.flags.hash(&mut hash);
        let dir = crate::cache::cache_root().join("cpu");
        let path = dir.join(format!("{:016x}", hash.finish()));
        if let Ok(attributes) = std::fs::read_to_string(&path) {
            return Ok(attributes);
        }
        let attributes = self.info()?.attributes.clone();
        if std::fs::create_dir_all(&dir).is_ok() {
            let staging = dir.join(format!(".{:016x}.{}", hash.finish(), std::process::id()));
            if std::fs::write(&staging, &attributes).is_ok() {
                let _ = std::fs::rename(&staging, &path);
            }
            crate::cache::bound_count(&dir, 64);
        }
        Ok(attributes)
    }

    pub fn validate_options(&self) -> Result<(), String> {
        if !self.requested.is_empty()
            || self
                .flags
                .iter()
                .any(|f| f.starts_with("-march=") || f.starts_with("-mcpu="))
        {
            self.info()?;
        }
        Ok(())
    }

    pub fn has_feature(&self, name: &str) -> Result<bool, String> {
        if !identifier(name) {
            return Err(format!("invalid target feature `{name}`"));
        }
        let info = self.info()?;
        if info.enabled.contains(name) {
            return Ok(true);
        }
        if !info.disabled.contains(name) {
            self.validate(name)?;
        }
        Ok(false)
    }

    fn validate(&self, name: &str) -> Result<(), String> {
        let mut validated = self.validated.lock().map_err(|e| e.to_string())?;
        if let Some(result) = validated.get(name) {
            return result.clone();
        }
        let result = self.validate_uncached(name);
        validated.insert(name.to_string(), result.clone());
        result
    }

    fn validate_uncached(&self, name: &str) -> Result<(), String> {
        let info = self
            .probe(Some(name))
            .map_err(|e| format!("unknown or unsupported target feature `{name}`: {e}"))?;
        if !info.enabled.contains(name) {
            return Err(format!(
                "target feature `{name}` is not a backend feature name for this target"
            ));
        }
        Ok(())
    }

    fn probe(&self, feature: Option<&str>) -> Result<Info, String> {
        let tc = crate::toolchain::Toolchain::select(self.target.clone());
        let file = ProbeFile::new()?;
        let mut cmd = tc.command(false);
        cmd.args(tc.arch_flags(&self.flags))
            .args(&self.flags)
            .args([
                "-Werror=ignored-attributes",
                "-S",
                "-emit-llvm",
                "-x",
                "c",
                "-",
                "-o",
            ])
            .arg(&file.0)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        let mut child = cmd
            .spawn()
            .map_err(|e| format!("cannot query target features: {e}"))?;
        let attribute = feature
            .map(|f| format!("__attribute__((target(\"{f}\"))) "))
            .unwrap_or_default();
        let source = format!("{attribute}int ferrits_target_probe(void) {{ return 0; }}\n");
        child
            .stdin
            .take()
            .ok_or("target probe has no stdin")?
            .write_all(source.as_bytes())
            .map_err(|e| e.to_string())?;
        let output = child.wait_with_output().map_err(|e| e.to_string())?;
        if !output.status.success() {
            return Err(format!(
                "target feature query failed: {}",
                String::from_utf8_lossy(&output.stderr)
            ));
        }
        // x86's front end refuses a feature it does not know; AArch64's lets
        // it through to the backend, which says so on stderr and drops it.
        let stderr = String::from_utf8_lossy(&output.stderr);
        if let Some(line) = stderr.lines().find(|l| l.contains("is not a recognized feature")) {
            return Err(line.trim().to_string());
        }
        let ir = std::fs::read_to_string(&file.0).map_err(|e| e.to_string())?;
        let definition = ir
            .lines()
            .find(|line| line.starts_with("define ") && line.contains("@ferrits_target_probe("))
            .ok_or("backend did not emit the target probe")?;
        let group = definition
            .split_once('#')
            .map(|(_, s)| {
                s.chars()
                    .take_while(char::is_ascii_digit)
                    .collect::<String>()
            })
            .filter(|s| !s.is_empty())
            .ok_or("backend did not report probe attributes")?;
        let prefix = format!("attributes #{group} = ");
        let attributes = ir
            .lines()
            .find_map(|line| line.strip_prefix(&prefix))
            .ok_or("backend did not emit probe attributes")?;
        let attribute = |name| {
            attributes
                .split_once(&format!("\"{name}\"=\""))
                .and_then(|(_, s)| s.split_once('"'))
                .map(|(s, _)| s)
        };
        let cpu = attribute("target-cpu")
            .ok_or("backend did not report target-cpu")?
            .to_string();
        let features = attribute("target-features").unwrap_or_default();
        let attributes = if features.is_empty() {
            format!(" \"target-cpu\"=\"{cpu}\"")
        } else {
            format!(" \"target-cpu\"=\"{cpu}\" \"target-features\"=\"{features}\"")
        };
        let mut enabled = BTreeSet::new();
        let mut disabled = BTreeSet::new();
        for feature in attribute("target-features").unwrap_or_default().split(',') {
            if let Some(name) = feature.strip_prefix('+') {
                enabled.insert(name.to_string());
            }
            if let Some(name) = feature.strip_prefix('-') {
                disabled.insert(name.to_string());
            }
        }
        Ok(Info {
            cpu,
            enabled,
            disabled,
            attributes,
        })
    }
}

fn default_target_attributes(target: Option<&str>) -> Option<&'static str> {
    const X86_64_V2: &str = " \"target-cpu\"=\"x86-64-v2\" \"target-features\"=\"+cmov,+crc32,+cx16,+cx8,+fxsr,+mmx,+popcnt,+sahf,+sse,+sse2,+sse3,+sse4.1,+sse4.2,+ssse3,+x87\"";
    const APPLE_M1: &str = " \"target-cpu\"=\"apple-m1\"";
    match target {
        None if cfg!(all(target_os = "linux", target_arch = "x86_64")) => Some(X86_64_V2),
        None if cfg!(all(target_os = "linux", target_arch = "aarch64")) => {
            Some(" \"target-cpu\"=\"generic\"")
        }
        None if cfg!(all(target_os = "macos", target_arch = "x86_64")) => Some(X86_64_V2),
        None if cfg!(all(target_os = "macos", target_arch = "aarch64")) => Some(APPLE_M1),
        Some(t) if t.starts_with("x86_64-linux-") => Some(X86_64_V2),
        Some(t) if t.starts_with("aarch64-linux-") => Some(" \"target-cpu\"=\"generic\""),
        Some(t) if t.starts_with("x86_64-apple-") || t.starts_with("x86_64-macos") => {
            Some(X86_64_V2)
        }
        Some(t)
            if t.starts_with("aarch64-apple-")
                || t.starts_with("aarch64-macos")
                || t.starts_with("arm64-apple-") =>
        {
            Some(APPLE_M1)
        }
        _ => None,
    }
}

fn identifier(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-' | b'.'))
}

struct ProbeFile(std::path::PathBuf);

impl ProbeFile {
    fn new() -> Result<Self, String> {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(0);
        loop {
            let path = std::env::temp_dir().join(format!(
                "ferrits-target-{}-{}.ll",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            match std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&path)
            {
                Ok(_) => return Ok(Self(path)),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(format!("cannot create target probe: {e}")),
            }
        }
    }
}

impl Drop for ProbeFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}
