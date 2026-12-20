//! The terminal: golden escape streams, grapheme widths, every TERM.
//!
//! node has no `ferrits:tui`, so nothing can compare this surface to an
//! engine and the gate holds the bytes instead: a renderer that draws the
//! right thing while emitting six times as many of them is a regression a
//! screen cannot show you. Each scene runs on a pty of a fixed size through
//! `benchmarks/tui/onpty.py`, which is kept in python because a controlling
//! terminal needs `setsid` and an ioctl.
//!
//! Three builds of every scene, each its own check so they run at once:
//! plain, `--rc-check`, and `--sanitize`. The script this replaces ran the
//! scenes one after another and built the sanitised ones at `--release`,
//! which is 42 seconds a scene and was ten of the gate's thirty minutes.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::build;
use crate::ctx::Ctx;
use crate::proc::{Capture, Output, Stdin, command};
use crate::program::{Program, ts_files};
use crate::sched::{Check, Outcome};

pub const GROUP: &str = "tui";

const COLS: &str = "80";
const ROWS: &str = "24";
const TERM: &str = "xterm-ferrits-golden";

pub fn checks(ctx: &Ctx) -> Vec<Check> {
    let dir = ctx.root.join("benchmarks/tui");
    let mut out = Vec::new();
    let modes: &[(&str, &[&str])] = &[("", &[]), ("--rc-check", &["--rc-check"]), ("--sanitize", &["--sanitize"])];
    for path in ts_files(&dir.join("scenes")) {
        let p = Program::load(&ctx.root, &path);
        for (label, flags) in modes {
            let q = p.clone();
            let name = if label.is_empty() { p.stem() } else { format!("{} {label}", p.stem()) };
            out.push(Check::new(GROUP, name, move |ctx| scene(ctx, &q, flags)));
        }
    }
    out.push(Check::new(GROUP, "a one-row change is one row of bytes", one_row));
    for path in ts_files(&dir) {
        let p = Program::load(&ctx.root, &path);
        out.push(Check::new(GROUP, format!("{} compiles", p.stem()), move |ctx| match build::build(ctx, &p, &[]) {
            Ok(_) => Outcome::Pass(String::new()),
            Err(e) => Outcome::Fail(format!("compile: {}", build::head(&e, 1))),
        }));
    }
    out.push(Check::new(GROUP, "grapheme widths", widths));
    out.push(Check::new(GROUP, "every TERM starts, resolvable or not", every_term));
    out
}

fn python(ctx: &Ctx) -> Result<PathBuf, Outcome> {
    ctx.python.clone().ok_or_else(|| Outcome::Skip("no python3 for the pty".into()))
}

fn pty_command(ctx: &Ctx, py: &Path, term: &str) -> std::process::Command {
    let mut cmd = command(py);
    cmd.current_dir(&ctx.root)
        .arg(ctx.root.join("benchmarks/tui/onpty.py"))
        .arg(COLS)
        .arg(ROWS)
        .arg(term)
        .env_remove("NO_COLOR")
        .env_remove("NODE_DISABLE_COLORS")
        .env_remove("FORCE_COLOR");
    cmd
}

/// Runs a program on the pty, keeping every byte it wrote to the terminal
/// on stdout and anything it wrote to stderr apart.
fn on_pty(ctx: &Ctx, py: &Path, term: &str, exe: &Path, feed: Option<&Path>) -> Output {
    let mut cmd = pty_command(ctx, py, term);
    cmd.arg(exe);
    cmd.env("TUI_FEED", feed.map(|p| p.to_string_lossy().into_owned()).unwrap_or_default());
    ctx.run_for(&mut cmd, Stdin::Null, Capture::Split, Duration::from_secs(90))
}

/// Python's `repr` of the bytes, without the quotes, which is the form the
/// golden files are written in.
fn repr(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        match b {
            b'\\' => s.push_str("\\\\"),
            b'\'' => s.push_str("\\'"),
            b'\n' => s.push_str("\\n"),
            b'\r' => s.push_str("\\r"),
            b'\t' => s.push_str("\\t"),
            0x20..=0x7e => s.push(b as char),
            _ => {
                let _ = write!(s, "\\x{b:02x}");
            }
        }
    }
    s.push('\n');
    s
}

/// The raw bytes a scene wrote, and whether it wrote to stderr.
fn frame(ctx: &Ctx, p: &Program, flags: &[&str]) -> Result<Vec<u8>, Outcome> {
    let py = python(ctx)?;
    let art = build::build(ctx, p, flags).map_err(|e| Outcome::Fail(format!("compile: {}", build::head(&e, 1))))?;
    let keys = p.path.with_extension("keys");
    let out = on_pty(ctx, &py, TERM, &art.exe, keys.is_file().then_some(keys.as_path()));
    if !out.ok() {
        return Err(Outcome::Fail(format!("run: {}", out.first_line())));
    }
    if !out.stderr.is_empty() {
        return Err(Outcome::Fail(format!("wrote to stderr: {}", out.stderr_str().lines().next().unwrap_or(""))));
    }
    Ok(out.stdout)
}

fn scene(ctx: &Ctx, p: &Program, flags: &[&str]) -> Outcome {
    let raw = match frame(ctx, p, flags) {
        Ok(r) => r,
        Err(o) => return o,
    };
    let got = repr(&raw);
    let want_path = ctx.root.join("benchmarks/tui/golden").join(format!("{}.txt", p.stem()));
    let Ok(want) = std::fs::read_to_string(&want_path) else {
        return Outcome::Fail("has no golden file; run `just tui-update`".into());
    };
    if want != got {
        return Outcome::Fail(format!("differs from its golden file\n{}", build::diff_head(got.as_bytes(), want.as_bytes(), 4)));
    }
    // A scene that is plain node-comparable TypeScript is held to node on
    // the same pty as well.
    let mut note = format!("{} bytes", raw.len());
    if p.header.node_comparable && flags.is_empty() {
        let py = match python(ctx) {
            Ok(p) => p,
            Err(o) => return o,
        };
        let mut cmd = pty_command(ctx, &py, TERM);
        cmd.arg(&ctx.node.tool.path)
            .arg(&p.path)
            .env("TUI_FEED", "");
        let theirs = ctx.run_for(&mut cmd, Stdin::Null, Capture::Split, Duration::from_secs(90));
        if !theirs.ok() || theirs.stdout != raw {
            return Outcome::Fail(format!("differs from node on the same pty\n{}", build::diff_head(&repr(&raw).into_bytes(), &repr(&theirs.stdout).into_bytes(), 6)));
        }
        note.push_str(", identical to node");
    }
    Outcome::Pass(note)
}

/// Writes every scene's current bytes as its golden file: `just tui-update`.
pub fn update(ctx: &Ctx) -> bool {
    let dir = ctx.root.join("benchmarks/tui");
    let mut ok = true;
    for path in ts_files(&dir.join("scenes")) {
        let p = Program::load(&ctx.root, &path);
        match frame(ctx, &p, &[]) {
            Ok(raw) => {
                let want = dir.join("golden").join(format!("{}.txt", p.stem()));
                if let Err(e) = std::fs::write(&want, repr(&raw)) {
                    eprintln!("FAIL  {}: {e}", p.stem());
                    ok = false;
                } else {
                    println!("wrote {}", ctx.rel(&want));
                }
            }
            Err(o) => {
                eprintln!("FAIL  {}: {o:?}", p.stem());
                ok = false;
            }
        }
    }
    ok
}

/// The bytes between two frames that differ in one row: one style run's
/// worth of SGR, one cursor move per run, and the row's text.
fn one_row(ctx: &Ctx) -> Outcome {
    let scenes = ctx.root.join("benchmarks/tui/scenes");
    let one = Program::load(&ctx.root, &scenes.join("one_frame.ts"));
    let two = Program::load(&ctx.root, &scenes.join("two_frames.ts"));
    if !one.path.is_file() || !two.path.is_file() {
        return Outcome::Skip("no one_frame/two_frames scenes".into());
    }
    let a = match frame(ctx, &one, &[]) {
        Ok(r) => r,
        Err(o) => return o,
    };
    let b = match frame(ctx, &two, &[]) {
        Ok(r) => r,
        Err(o) => return o,
    };
    let head = a.iter().zip(b.iter()).take_while(|(x, y)| x == y).count();
    let mut tail = 0;
    while tail < a.len() - head && tail < b.len() - head && a[a.len() - 1 - tail] == b[b.len() - 1 - tail] {
        tail += 1;
    }
    let delta = &b[head..b.len() - tail];
    let (sgr, moves, text) = classify(delta);
    let mut bad = Vec::new();
    if !(1..=4).contains(&sgr) {
        bad.push(format!("a one-row change wrote {sgr} SGR sequences, not one per style run"));
    }
    if !(1..=3).contains(&moves) {
        bad.push(format!("a one-row change wrote {moves} cursor moves, not one per run"));
    }
    if delta.len() > 220 {
        bad.push(format!("a one-row change cost {} bytes; 107 is what a single row is", delta.len()));
    }
    if !["alpha", "beta", "gamma"].iter().any(|w| text.contains(w)) {
        bad.push(format!("a one-row change wrote no row text: {text:?}"));
    }
    if bad.is_empty() {
        Outcome::Pass(format!("{} bytes, {sgr} SGR, {moves} cursor move(s)", delta.len()))
    } else {
        Outcome::Fail(bad.join("\n"))
    }
}

/// Counts `ESC [ ... m` and `ESC [ n ; m H` in a byte run, and returns the
/// text with every escape removed.
fn classify(bytes: &[u8]) -> (usize, usize, String) {
    let mut sgr = 0;
    let mut moves = 0;
    let mut text = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == 0x1b {
            if bytes.get(i + 1) == Some(&b'[') {
                let mut j = i + 2;
                while j < bytes.len() && (bytes[j].is_ascii_digit() || bytes[j] == b';') {
                    j += 1;
                }
                let params = &bytes[i + 2..j];
                match bytes.get(j) {
                    Some(b'm') => sgr += 1,
                    Some(b'H') if params.contains(&b';') && params.first().is_some_and(u8::is_ascii_digit) => moves += 1,
                    _ => {}
                }
                i = j + 1;
                continue;
            }
            if bytes.get(i + 1) == Some(&b'(') {
                i += 3;
                continue;
            }
        }
        text.push(bytes[i]);
        i += 1;
    }
    (sgr, moves, String::from_utf8_lossy(&text).into_owned())
}

fn widths(ctx: &Ctx) -> Outcome {
    let py = match python(ctx) {
        Ok(p) => p,
        Err(o) => return o,
    };
    let exe = ctx.scratch.path("width");
    let mut cc = command(&ctx.clang.path);
    cc.current_dir(&ctx.root)
        .arg("-O2")
        .arg("-I")
        .arg("runtime/vendor/termbox2")
        .arg("-o")
        .arg(&exe)
        .arg("benchmarks/tui/width.c");
    let r = ctx.run_for(&mut cc, Stdin::Null, Capture::Merged, Duration::from_secs(120));
    if !r.ok() {
        return Outcome::Fail(format!("compile: {}", r.first_line()));
    }
    let out = on_pty(ctx, &py, TERM, &exe, None);
    let _ = std::fs::remove_file(&exe);
    if !out.ok() {
        let err = out.stderr_str();
        let mismatches: Vec<&str> = err.lines().filter(|l| l.contains("MISMATCH")).take(5).map(str::trim).collect();
        return Outcome::Fail(mismatches.join("\n"));
    }
    Outcome::Pass(out.stderr_str().lines().last().unwrap_or("").to_string())
}

fn every_term(ctx: &Ctx) -> Outcome {
    let py = match python(ctx) {
        Ok(p) => p,
        Err(o) => return o,
    };
    let one = Program::load(&ctx.root, &ctx.root.join("benchmarks/tui/scenes/one_frame.ts"));
    let art = match build::build(ctx, &one, &[]) {
        Ok(a) => a,
        Err(e) => return Outcome::Fail(format!("compile: {}", build::head(&e, 1))),
    };
    for term in ["xterm-256color", "screen", "linux", "foot-extra", "ancient-vt52", "no-such-term-xyz"] {
        let out = on_pty(ctx, &py, term, &art.exe, None);
        if !out.ok() || !out.stderr.is_empty() {
            return Outcome::Fail(format!("TERM={term}: {}", out.stderr_str().lines().next().unwrap_or("did not start")));
        }
    }
    Outcome::Pass(String::new())
}
