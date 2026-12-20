//! Build options and LTO configuration shared across compiler stages.

use crate::icu::IcuSlice;

/// How the runtime is linked: as objects, or as bitcode the optimiser sees
/// beside the program's own, which is what lets a refcount dup and drop
/// inline into the code the emitter wrote.
///
/// `Fat` is one module and one optimiser pass over the whole of it, which
/// is what ships. `Thin` optimises each module apart with summaries of the
/// others and caches the result per module, so a second build that reaches
/// the same runtime links in a tenth of the time; what it costs is measured
/// in `README.md`: up to 19% more instructions on method-call-heavy code,
/// which is why it is a choice and not the default.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Lto {
    Off,
    Thin,
    Fat,
}

impl std::str::FromStr for Lto {
    type Err = String;
    fn from_str(s: &str) -> Result<Lto, String> {
        match s {
            "off" | "false" => Ok(Lto::Off),
            "thin" => Ok(Lto::Thin),
            "fat" | "true" => Ok(Lto::Fat),
            other => Err(format!("`{other}` is not an LTO mode; it is `off`, `thin` or `fat`")),
        }
    }
}

/// Every flag a build takes, settled before anything is loaded.
///
/// The first four are what `ferrits.toml`'s `[build]` may also say, and a
/// `None` here is what lets the file speak: `link` resolves each against the
/// config and then the default, so a flag on the command line wins over the
/// file and the file over what `--release` implies.
#[derive(Default)]
pub struct Options {
    pub project_entry: Option<std::path::PathBuf>,
    pub testing: bool,
    pub features: Vec<String>,
    pub no_default_features: bool,
    pub all_features: bool,
    pub target_cpu: Option<String>,
    pub target_features: Vec<String>,
    /// Build for shipping, which is `-O3` and fat LTO unless one of the two
    /// below says otherwise.
    pub release: bool,
    /// What the backend is asked for: `-O0` to `-O3` or `-Os`.
    pub opt: Option<String>,
    /// How the runtime is linked, where the command line said.
    pub lto: Option<Lto>,
    /// The linker, by the name `-fuse-ld` takes: `lld`, `gold`, `bfd`, `mold`
    /// or a path.
    pub linker: Option<String>,
    /// Link a position-independent executable where the profile would not.
    pub pie: bool,
    /// Flags for every C and C++ unit the runtime is made of and for the
    /// program's own object, after the ones this compiler chooses.
    pub cflags: Vec<String>,
    /// Flags for the link line, after the ones this compiler chooses.
    pub ldflags: Vec<String>,
    /// Which locales the program carries data for.
    pub icu: IcuSlice,
    pub fast_math: bool,
    pub strict_f64: bool,
    pub unchecked_index: bool,
    pub show_repr: bool,
    pub stats: bool,
    pub rc_check: bool,
    pub sanitize: bool,
    pub tsan: bool,
    /// Keep BoringSSL's module one contiguous image, for a build that goes on
    /// to its delocate step. Off by default because per-function sections are
    /// worth 1,520,176 bytes on a program that only hashes.
    pub fips_module: bool,
    /// The platform this build is for. `None` is the machine it runs on,
    /// which is every build that does not say otherwise.
    pub target: Option<String>,
    /// Read the program as it is on disk and install nothing: a bare
    /// specifier that does not resolve stays an error. For a caller that was
    /// handed a tree to measure, where running its package manager writes a
    /// lockfile and a `node_modules` into something it was only asked to
    /// read. `FERRITS_NO_INSTALL` is the same from outside the process.
    pub read_only: bool,
}
