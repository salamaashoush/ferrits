//! The Chrome a page fixture is held to: the current Stable release, as
//! Google builds it.
//!
//! Whatever Chrome is on the path is the wrong answer twice over. A
//! distribution's package lags the release by weeks, and a distribution's
//! Chromium links the system's libopus and OpenH264 rather than the copies
//! Chrome ships, so an encoder held to it is held to neither. Chrome for
//! Testing is Google's build of each release with nothing of the system's in
//! it, so `gate chrome` fetches the current Stable one and every page oracle
//! asks that, and `FERRITS_CHROME` still names another where a question wants
//! a particular version.

use std::path::{Path, PathBuf};

const VERSIONS: &str =
    "https://googlechromelabs.github.io/chrome-for-testing/last-known-good-versions-with-downloads.json";

/// Where the releases live, beside the gate's cache rather than inside it,
/// so `gate cache clear` does not throw away a download of a hundred and
/// fifty megabytes.
pub fn dir() -> PathBuf {
    if let Some(p) = std::env::var_os("FERRITS_GATE_CHROME") {
        return PathBuf::from(p);
    }
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    home.join(".cache").join("ferrits-chrome")
}

/// The name Chrome for Testing gives this machine's build, and where its
/// binary sits inside the archive.
fn platform() -> Option<(&'static str, &'static str)> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("linux", "x86_64") => Some(("linux64", "chrome-linux64/chrome")),
        ("macos", "aarch64") => Some((
            "mac-arm64",
            "chrome-mac-arm64/Google Chrome for Testing.app/Contents/MacOS/Google Chrome for Testing",
        )),
        ("macos", "x86_64") => Some((
            "mac-x64",
            "chrome-mac-x64/Google Chrome for Testing.app/Contents/MacOS/Google Chrome for Testing",
        )),
        _ => None,
    }
}

/// The Stable release `gate chrome` last fetched: its binary and version.
pub fn stable() -> Option<(PathBuf, String)> {
    let version = std::fs::read_to_string(dir().join("stable")).ok()?.trim().to_string();
    let (_, inside) = platform()?;
    let binary = dir().join(&version).join(inside);
    binary.is_file().then_some((binary, version))
}

/// The Chrome the page oracles ask: `FERRITS_CHROME` where it names one, and
/// otherwise the Stable release.
pub fn oracle() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("FERRITS_CHROME") {
        let p = PathBuf::from(p);
        return p.is_file().then_some(p);
    }
    stable().map(|(binary, _)| binary)
}

/// What the gate's header line says the oracle is.
pub fn describe() -> String {
    if let Some(p) = std::env::var_os("FERRITS_CHROME") {
        return format!("chrome {}", PathBuf::from(p).display());
    }
    match stable() {
        Some((_, version)) => format!("chrome {version}"),
        None => "no chrome (`just chrome`)".into(),
    }
}

fn run(program: &str, args: &[&str], cwd: &Path) -> Result<Vec<u8>, String> {
    let out = std::process::Command::new(program)
        .args(args)
        .current_dir(cwd)
        .output()
        .map_err(|e| format!("{program}: {e}"))?;
    if !out.status.success() {
        return Err(format!("{program} {}: {}", args.join(" "), String::from_utf8_lossy(&out.stderr).trim()));
    }
    Ok(out.stdout)
}

/// `gate chrome`: the current Stable release fetched and unpacked, unless it
/// already is, and recorded as the one the oracles ask.
pub fn fetch() -> Result<(String, PathBuf), String> {
    let (name, inside) = platform().ok_or("Chrome for Testing has no build for this machine")?;
    let root = dir();
    std::fs::create_dir_all(&root).map_err(|e| format!("{}: {e}", root.display()))?;
    let listing = run("curl", &["-sSfL", VERSIONS], &root)?;
    let json: serde_json::Value =
        serde_json::from_slice(&listing).map_err(|e| format!("the release listing: {e}"))?;
    let stable = &json["channels"]["Stable"];
    let version = stable["version"].as_str().ok_or("the release listing names no Stable version")?.to_string();
    let url = stable["downloads"]["chrome"]
        .as_array()
        .and_then(|builds| builds.iter().find(|b| b["platform"] == name))
        .and_then(|b| b["url"].as_str())
        .ok_or_else(|| format!("Stable {version} has no {name} build"))?
        .to_string();
    let binary = root.join(&version).join(inside);
    if !binary.is_file() {
        let staging = root.join(format!("{version}.partial"));
        let _ = std::fs::remove_dir_all(&staging);
        std::fs::create_dir_all(&staging).map_err(|e| format!("{}: {e}", staging.display()))?;
        run("curl", &["-sSfL", "-o", "chrome.zip", &url], &staging)?;
        run("unzip", &["-q", "chrome.zip"], &staging)?;
        let _ = std::fs::remove_file(staging.join("chrome.zip"));
        std::fs::rename(&staging, root.join(&version)).map_err(|e| format!("{}: {e}", root.display()))?;
    }
    std::fs::write(root.join("stable"), format!("{version}\n")).map_err(|e| format!("{}: {e}", root.display()))?;
    Ok((version, binary))
}
