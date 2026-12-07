//! Running a browser build: a page served from beside the module, opened
//! in Chrome, with the program's output and exit status brought back.
//!
//! A page cannot write to a terminal, so the host in `tsllvm.js` posts what
//! the program writes to its standard streams, and the code it exits with,
//! back to the server that served it, and this is that server. It answers
//! the module, the host and the page over HTTP, because a `file:` page may
//! not fetch a module; and it answers `POST /tsllvm/out` by writing the
//! bytes to this process's own stream and `POST /tsllvm/exit` by ending.
//! What comes out of `tsllvm run --target wasm32-browser app.ts` is
//! therefore what would come out of the native build, byte for byte,
//! which is what the gate compares.
//!
//! Chrome is the browser, headless where there is no display or where
//! `TSLLVM_HEADLESS` says so, and with ANGLE over SwiftShader so that a
//! program drawing through WebGL draws the same pixels without a GPU.
//! `TSLLVM_BROWSER=firefox` runs the page in Firefox instead, headless the
//! same way with WebRender's software path. Safari has no headless mode
//! and no build for this machine, so it is a browser a person opens the
//! page in rather than one this runs.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc;

/// How many output posts the page has made, and how many requests the server
/// has answered at all, for the message a page that never exits gets: one
/// that asked for nothing never started, one that asked and posted nothing
/// is a program still running, and one that posted and stopped is its own
/// wait.
static POSTS: AtomicUsize = AtomicUsize::new(0);
static SERVED: AtomicUsize = AtomicUsize::new(0);

use crate::fail;

/// Which browser runs the page.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Chrome,
    Firefox,
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Kind::Chrome => "Chrome",
            Kind::Firefox => "Firefox",
        }
    }
}

/// The browser asked for: Chrome unless `TSLLVM_BROWSER` says `firefox`.
pub fn kind() -> Kind {
    match std::env::var("TSLLVM_BROWSER").ok().as_deref().map(str::to_ascii_lowercase).as_deref() {
        Some("firefox") => Kind::Firefox,
        _ => Kind::Chrome,
    }
}

/// The browser asked for and where it is, or `None` where it is not
/// installed anywhere this looks.
pub fn browser() -> Option<(Kind, PathBuf)> {
    match kind() {
        Kind::Chrome => chrome().map(|p| (Kind::Chrome, p)),
        Kind::Firefox => firefox().map(|p| (Kind::Firefox, p)),
    }
}

/// Where Firefox is, if it is anywhere this looks: `TSLLVM_FIREFOX`, then
/// the names the distributions and Mozilla use, then a release unpacked
/// under `~/.local/share`, then the macOS bundle.
pub fn firefox() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("TSLLVM_FIREFOX") {
        let p = PathBuf::from(p);
        return p.is_file().then_some(p);
    }
    for name in ["firefox", "firefox-developer-edition", "firefox-nightly", "firefox-esr"] {
        if let Some(p) = crate::toolchain::which(Path::new(name)) {
            return Some(p);
        }
    }
    if let Some(home) = std::env::var_os("HOME")
        && let Ok(entries) = std::fs::read_dir(Path::new(&home).join(".local/share"))
    {
        let mut found: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("firefox")))
            .map(|p| p.join("firefox"))
            .filter(|p| p.is_file())
            .collect();
        found.sort();
        if let Some(p) = found.pop() {
            return Some(p);
        }
    }
    let mac = Path::new("/Applications/Firefox.app/Contents/MacOS/firefox");
    mac.is_file().then(|| mac.to_path_buf())
}

/// The profile a headless Firefox runs the page under. Autoplay on, since
/// a run from a terminal gives the page no click; WebGL forced on and
/// WebRender's software path, which is what a machine with no GPU has and
/// what makes the pixels the same on every machine; and the first-run
/// pages off, since nobody is there to close them.
const FIREFOX_PREFS: &str = r#"user_pref("media.autoplay.default", 0);
user_pref("media.autoplay.blocking_policy", 0);
user_pref("webgl.force-enabled", true);
user_pref("gfx.webrender.software", true);
user_pref("javascript.options.wasm_js_promise_integration", true);
user_pref("browser.shell.checkDefaultBrowser", false);
user_pref("browser.startup.homepage_override.mstone", "ignore");
user_pref("browser.aboutwelcome.enabled", false);
user_pref("datareporting.policy.dataSubmissionEnabled", false);
user_pref("toolkit.telemetry.reportingpolicy.firstRun", false);
user_pref("app.update.enabled", false);
"#;

/// Where Chrome is, if it is anywhere this looks: `TSLLVM_CHROME`, then
/// the names the distributions and Google use, then the macOS bundle.
pub fn chrome() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("TSLLVM_CHROME") {
        let p = PathBuf::from(p);
        return p.is_file().then_some(p);
    }
    for name in ["google-chrome-stable", "google-chrome", "chromium", "chromium-browser", "chrome"] {
        if let Some(p) = crate::toolchain::which(Path::new(name)) {
            return Some(p);
        }
    }
    let mac = Path::new("/Applications/Google Chrome.app/Contents/MacOS/Google Chrome");
    mac.is_file().then(|| mac.to_path_buf())
}

/// Whether the browser opens a window: only where there is a display,
/// the program draws, and nothing asked for headless.
fn headed(module: &Path) -> bool {
    if std::env::var_os("TSLLVM_HEADLESS").is_some() {
        return false;
    }
    if std::env::var_os("DISPLAY").is_none() && std::env::var_os("WAYLAND_DISPLAY").is_none() {
        return false;
    }
    // Prefer declarative `browser-hosts` metadata (`<stem>.hosts.json`) when present.
    let hosts_json = module.with_extension("hosts.json");
    if let Ok(text) = std::fs::read_to_string(&hosts_json)
        && (text.contains("\"headed\":true") || text.contains("\"headed\": true"))
    {
        return true;
    }
    // Temporary fallback for built-in raylib until Phase 4 moves raylib into `@tsllvm/raylib`.
    let needle: &[u8] = b"glGenTextures";
    std::fs::read(module).is_ok_and(|bytes| bytes.windows(needle.len()).any(|w| w == needle))
}

pub fn run(module: &Path, args: &[String]) -> ! {
    let Some((kind, exe)) = browser() else {
        fail(&format!(
            "running a browser build needs {}, on the path or named by `{}`; \
             the page and the module are written beside each other and any browser can open them from a server",
            match kind() {
                Kind::Chrome => "Chrome or Chromium",
                Kind::Firefox => "Firefox",
            },
            match kind() {
                Kind::Chrome => "TSLLVM_CHROME",
                Kind::Firefox => "TSLLVM_FIREFOX",
            },
        ));
    };
    let dir = module.parent().map(Path::to_path_buf).unwrap_or_else(|| PathBuf::from("."));
    let stem = module.file_stem().and_then(|s| s.to_str()).unwrap_or("app").to_string();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap_or_else(|e| fail(&format!("binding a local port: {e}")));
    let port = listener.local_addr().map(|a| a.port()).unwrap_or(0);
    let (tx, rx) = mpsc::channel::<i32>();
    std::thread::spawn(move || serve(listener, &dir, tx));

    let query: String = args
        .iter()
        .map(|a| format!("arg={}", percent(a)))
        .collect::<Vec<_>>()
        .join("&");
    let trace = std::env::var("TSLLVM_TRACE").map(|t| format!("&trace={t}")).unwrap_or_default();
    let url = format!("http://127.0.0.1:{port}/{stem}.html?{query}{trace}");
    let profile = std::env::temp_dir().join(format!("tsllvm-{}-{}", kind.name().to_ascii_lowercase(), std::process::id()));
    let mut cmd = Command::new(&exe);
    cmd.stdout(Stdio::null()).stderr(Stdio::null());
    match kind {
        Kind::Chrome => {
            cmd.arg(format!("--user-data-dir={}", profile.display()))
                .args(["--no-first-run", "--no-default-browser-check", "--disable-extensions", "--disable-sync"])
                .arg("--disable-dev-shm-usage")
                // A page's audio waits for a click or a key otherwise, which a run
                // from a terminal is not going to give it before the program ends.
                .arg("--autoplay-policy=no-user-gesture-required");
            // A window gets the machine's GPU, which is what a person's browser
            // would give the page; headless gets ANGLE over SwiftShader, the same
            // pixels on every machine and ten frames a second where the GPU gives
            // sixty, which is why the pacing check is held at thirty.
            if headed(module) {
                cmd.arg(format!("--app={url}"));
            } else {
                cmd.args(["--use-angle=swiftshader", "--enable-unsafe-swiftshader", "--ignore-gpu-blocklist"])
                    .args(["--headless=new", "--hide-scrollbars", "--mute-audio"])
                    .arg(&url);
                if std::env::var("TSLLVM_WEBGPU_SOFTWARE").as_deref() == Ok("1") {
                    cmd.args(["--enable-unsafe-webgpu", "--use-webgpu-adapter=swiftshader"]);
                }
            }
        }
        Kind::Firefox => {
            if let Err(e) = std::fs::create_dir_all(&profile).and_then(|()| std::fs::write(profile.join("user.js"), FIREFOX_PREFS)) {
                fail(&format!("writing a Firefox profile at {}: {e}", profile.display()));
            }
            cmd.args(["--no-remote", "--new-instance", "--profile"]).arg(&profile);
            if headed(module) {
                cmd.arg("--new-window").arg(&url);
            } else {
                cmd.args(["--headless", "--window-size=1280,900"]).arg(&url);
            }
        }
    }
    let mut child: Child = cmd.spawn().unwrap_or_else(|e| fail(&format!("could not run {}: {e}", exe.display())));
    let started = std::time::Instant::now();
    let mut said = false;
    let code = loop {
        match rx.recv_timeout(std::time::Duration::from_millis(200)) {
            Ok(code) => break code,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if let Ok(Some(status)) = child.try_wait() {
                    eprintln!("the browser exited before the program did ({status})");
                    break 1;
                }
                if !said && started.elapsed() > std::time::Duration::from_secs(30) {
                    said = true;
                    eprintln!(
                        "tsllvm: the page has not exited after 30 s; {} requests answered, {} output posts received",
                        SERVED.load(Ordering::Relaxed),
                        POSTS.load(Ordering::Relaxed)
                    );
                }
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => break 1,
        }
    };
    let _ = child.kill();
    let _ = child.wait();
    let _ = std::fs::remove_dir_all(&profile);
    let _ = std::io::stdout().flush();
    std::process::exit(code);
}

fn percent(s: &str) -> String {
    use std::fmt::Write as _;
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
            out.push(b as char);
        } else {
            let _ = write!(out, "%{b:02X}");
        }
    }
    out
}

/// A thread per connection, because a browser opens sockets it does not
/// send anything on.
///
/// This served one connection at a time to begin with, which is all a page
/// loading three files and posting its output in order needs, and it
/// deadlocked on Chrome's speculative connections: a socket opened and never
/// written to left the accept loop blocked in `read`, the page never got its
/// module, and the run timed out having posted nothing. The page's own
/// ordering is what keeps the output in order either way, each post being
/// sent only once the one before it has been answered.
fn serve(listener: TcpListener, dir: &Path, tx: mpsc::Sender<i32>) {
    for stream in listener.incoming() {
        let Ok(mut stream) = stream else { continue };
        let dir = dir.to_path_buf();
        let tx = tx.clone();
        std::thread::spawn(move || {
            // A connection nothing arrives on is given up rather than held:
            // the browser opens one per page load that it may never use.
            let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(30)));
            if let Some(code) = answer(&mut stream, &dir) {
                let _ = tx.send(code);
            }
        });
    }
}

fn answer(stream: &mut TcpStream, dir: &Path) -> Option<i32> {
    let mut buf = Vec::new();
    let head_end;
    let mut chunk = [0u8; 8192];
    loop {
        let n = stream.read(&mut chunk).ok()?;
        if n == 0 {
            return None;
        }
        buf.extend_from_slice(&chunk[..n]);
        if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            head_end = i + 4;
            break;
        }
        if buf.len() > 65536 {
            return None;
        }
    }
    let head = String::from_utf8_lossy(&buf[..head_end]).into_owned();
    let mut lines = head.lines();
    let request = lines.next().unwrap_or("");
    let mut parts = request.split(' ');
    let method = parts.next().unwrap_or("");
    let target = parts.next().unwrap_or("/");
    let length: usize = lines
        .filter_map(|l| l.split_once(':'))
        .find(|(k, _)| k.eq_ignore_ascii_case("content-length"))
        .and_then(|(_, v)| v.trim().parse().ok())
        .unwrap_or(0);
    let mut body = buf[head_end..].to_vec();
    while body.len() < length {
        let n = stream.read(&mut chunk).ok()?;
        if n == 0 {
            break;
        }
        body.extend_from_slice(&chunk[..n]);
    }
    SERVED.fetch_add(1, Ordering::Relaxed);
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    if method == "POST" && path == "/tsllvm/out" {
        POSTS.fetch_add(1, Ordering::Relaxed);
        let fd: u32 = query.strip_prefix("fd=").and_then(|v| v.parse().ok()).unwrap_or(1);
        if fd == 2 {
            let _ = std::io::stderr().write_all(&body);
        } else {
            let _ = std::io::stdout().write_all(&body);
            let _ = std::io::stdout().flush();
        }
        reply(stream, 200, "text/plain", b"");
        return None;
    }
    if method == "POST" && path == "/tsllvm/exit" {
        let code: i32 = query.strip_prefix("code=").and_then(|v| v.parse().ok()).unwrap_or(1);
        reply(stream, 200, "text/plain", b"");
        return Some(code);
    }
    let rel = path.trim_start_matches('/');
    if rel.contains("..") {
        reply(stream, 404, "text/plain", b"not found");
        return None;
    }
    let file = dir.join(if rel.is_empty() { "index.html" } else { rel });
    match std::fs::read(&file) {
        Ok(bytes) => {
            let kind = match file.extension().and_then(|e| e.to_str()) {
                Some("wasm") => "application/wasm",
                Some("js") | Some("mjs") => "text/javascript",
                Some("html") => "text/html; charset=utf-8",
                Some("json") => "application/json",
                Some("css") => "text/css",
                Some("png") => "image/png",
                _ => "application/octet-stream",
            };
            reply(stream, 200, kind, &bytes);
        }
        Err(_) => reply(stream, 404, "text/plain", b"not found"),
    }
    None
}

/// The two isolation headers are what unlock `SharedArrayBuffer`, which a
/// threaded build will want and which cost a single-threaded one nothing.
fn reply(stream: &mut TcpStream, status: u16, kind: &str, body: &[u8]) {
    let reason = if status == 200 { "OK" } else { "Not Found" };
    let head = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\n\
         Cross-Origin-Opener-Policy: same-origin\r\nCross-Origin-Embedder-Policy: require-corp\r\n\
         Cache-Control: no-store\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(head.as_bytes());
    let _ = stream.write_all(body);
    let _ = stream.flush();
}
