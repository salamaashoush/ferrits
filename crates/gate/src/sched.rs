//! Every check at once, longest first, with what it said collected in name
//! order.
//!
//! A check is a name in a group and a body that answers pass, fail or skip.
//! Nothing here knows what a check does: the groups under `groups/` build
//! them and this runs them on a pool the width of the machine, starting the
//! ones that took longest last time first so the tail of the run is short
//! ones. What it took is kept in the cache for the next run's ordering.

use std::collections::HashMap;
use std::io::Write as _;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use crate::ctx::Ctx;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// With a note the report shows in verbose mode.
    Pass(String),
    /// The first line is the reason; the rest is detail, shown in full.
    Fail(String),
    /// Not asked, with why.
    Skip(String),
}

pub type Body = Box<dyn Fn(&Ctx) -> Outcome + Send + Sync>;

pub struct Check {
    pub group: &'static str,
    pub name: String,
    pub body: Body,
    pub exclusive: bool,
}

impl Check {
    pub fn new(group: &'static str, name: impl Into<String>, body: impl Fn(&Ctx) -> Outcome + Send + Sync + 'static) -> Check {
        Check { group, name: name.into(), body: Box::new(body), exclusive: false }
    }

    pub fn exclusive(mut self) -> Self {
        self.exclusive = true;
        self
    }

    pub fn id(&self) -> String {
        format!("{}/{}", self.group, self.name)
    }
}

#[derive(Clone, Debug)]
pub struct Result {
    pub group: &'static str,
    pub name: String,
    pub outcome: Outcome,
    pub elapsed: Duration,
}

/// Runs every check and returns what each said, in the order they were
/// given.
pub fn run_all(ctx: &Ctx, mut checks: Vec<Check>) -> Vec<Result> {
    let history = load_durations(ctx);
    // Longest first, so the last thing to finish is a short one. A check
    // never seen before is put at the front too: it could be anything.
    let mut order: Vec<usize> = (0..checks.len()).collect();
    order.sort_by(|&a, &b| {
        let da = history.get(&checks[a].id()).copied().unwrap_or(f64::MAX);
        let db = history.get(&checks[b].id()).copied().unwrap_or(f64::MAX);
        db.partial_cmp(&da).unwrap_or(std::cmp::Ordering::Equal)
    });

    let total = checks.len();
    let next = AtomicUsize::new(0);
    let done = AtomicUsize::new(0);
    let failed = AtomicUsize::new(0);
    let results: Mutex<Vec<Option<Result>>> = Mutex::new(std::iter::repeat_with(|| None).take(total).collect());
    let progress = Progress::new(total);
    let started = Instant::now();

    // The bodies are moved out so the pool borrows a slice of them.
    let bodies: Vec<(&'static str, String, Body, bool)> =
        checks.drain(..).map(|c| (c.group, c.name, c.body, c.exclusive)).collect();

    let slots = Slots::open(ctx);
    std::thread::scope(|s| {
        for _ in 0..ctx.jobs.max(1) {
            s.spawn(|| {
                loop {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    if i >= total {
                        break;
                    }
                    let idx = order[i];
                    let (group, name, body, exclusive) = &bodies[idx];
                    let slot = if *exclusive { slots.take_all() } else { vec![slots.take()] };
                    let t = Instant::now();
                    let outcome = body(ctx);
                    let elapsed = t.elapsed();
                    drop(slot);
                    let n = done.fetch_add(1, Ordering::Relaxed) + 1;
                    if let Outcome::Fail(_) = outcome {
                        failed.fetch_add(1, Ordering::Relaxed);
                    }
                    let r = Result { group, name: name.clone(), outcome, elapsed };
                    progress.report(ctx, &r, n, failed.load(Ordering::Relaxed));
                    if let Ok(mut v) = results.lock() {
                        v[idx] = Some(r);
                    }
                }
            });
        }
    });
    progress.finish();
    let results: Vec<Result> = results
        .into_inner()
        .unwrap_or_default()
        .into_iter()
        .map(|r| r.unwrap_or_else(|| Result { group: "?", name: String::new(), outcome: Outcome::Skip("lost".into()), elapsed: Duration::ZERO }))
        .collect();
    save_durations(ctx, &results, history);
    if ctx.verbose {
        eprintln!("{} checks in {:.1}s", total, started.elapsed().as_secs_f64());
    }
    results
}

/// The machine's cores as a set of files, one per core, each held with a
/// lock while a check runs on it.
///
/// Two gates in two worktrees used to each start one check per core and
/// spend the run fighting for the machine, so both took twice as long and
/// so did everything else on it. The slots are shared by every gate on the
/// box: a check waits for a free one, and with two runs at once each gets
/// half. The lock is the kernel's, so a killed run frees its slots with its
/// descriptors. `FERRITS_GATE_SLOTS=0` turns it off.
struct Slots {
    files: Vec<std::path::PathBuf>,
}

/// A held slot; dropping the file releases the lock.
struct Slot(#[expect(dead_code, reason = "held for the lock alone")] Option<std::fs::File>);

pub fn exclusively<T>(ctx: &Ctx, body: impl FnOnce() -> T) -> T {
    let _slots = Slots::open(ctx).take_all();
    body()
}

impl Slots {
    fn open(ctx: &Ctx) -> Slots {
        let n = match std::env::var("FERRITS_GATE_SLOTS").ok().and_then(|v| v.parse::<usize>().ok()) {
            Some(n) => n,
            None => std::thread::available_parallelism().map_or(4, std::num::NonZeroUsize::get),
        };
        let dir = ctx.cache.root().join("slots");
        let _ = std::fs::create_dir_all(&dir);
        let files = (0..n).map(|i| dir.join(format!("{i}"))).collect();
        Slots { files }
    }

    fn take(&self) -> Slot {
        if self.files.is_empty() {
            return Slot(None);
        }
        let mut nap = Duration::from_millis(5);
        loop {
            for path in &self.files {
                let Ok(f) = std::fs::File::create(path) else { continue };
                if f.try_lock().is_ok() {
                    return Slot(Some(f));
                }
            }
            std::thread::sleep(nap);
            nap = (nap * 2).min(Duration::from_millis(100));
        }
    }

    fn take_all(&self) -> Vec<Slot> {
        self.files.iter().map(|path| {
            let file = std::fs::File::create(path)
                .unwrap_or_else(|e| crate::fatal(&format!("performance slot {}: {e}", path.display())));
            file.lock().unwrap_or_else(|e| crate::fatal(&format!("performance slot lock: {e}")));
            Slot(Some(file))
        }).collect()
    }
}

/// One line on a terminal that overwrites itself; on a pipe, one line per
/// failure as it happens and nothing else until the summary.
struct Progress {
    tty: bool,
    total: usize,
    last: Mutex<Instant>,
}

impl Progress {
    fn new(total: usize) -> Progress {
        let tty = std::io::IsTerminal::is_terminal(&std::io::stderr());
        Progress { tty, total, last: Mutex::new(Instant::now() - Duration::from_secs(1)) }
    }

    fn report(&self, ctx: &Ctx, r: &Result, n: usize, failed: usize) {
        let mut err = std::io::stderr().lock();
        match &r.outcome {
            Outcome::Fail(msg) => {
                if self.tty {
                    let _ = write!(err, "\r\x1b[2K");
                }
                let st = Style::detect_stderr();
                let _ = writeln!(err, "{} {}", st.red("✖"), st.bold(&format!("{}/{}", r.group, r.name)));
                for line in msg.lines() {
                    let _ = writeln!(err, "    {line}");
                }
            }
            Outcome::Pass(note) if ctx.verbose => {
                if self.tty {
                    let _ = write!(err, "\r\x1b[2K");
                }
                let st = Style::detect_stderr();
                let note = if note.is_empty() { String::new() } else { st.dim(&format!(" ({note})")) };
                let _ = writeln!(err, "{} {}/{}{note} {}", st.green("✔"), r.group, r.name, st.dim(&format!("{:.2}s", r.elapsed.as_secs_f64())));
            }
            Outcome::Skip(why) if ctx.verbose => {
                if self.tty {
                    let _ = write!(err, "\r\x1b[2K");
                }
                let st = Style::detect_stderr();
                let _ = writeln!(err, "{} {}/{} {}", st.dim("﹣"), r.group, r.name, st.dim(&format!("({why})")));
            }
            _ => {}
        }
        if self.tty {
            let mut last = match self.last.lock() {
                Ok(l) => l,
                Err(_) => return,
            };
            if last.elapsed() < Duration::from_millis(80) && n != self.total {
                return;
            }
            *last = Instant::now();
            let fails = if failed > 0 { format!(" · {failed} failed") } else { String::new() };
            let _ = write!(err, "\r\x1b[2K  {n}/{}{fails}  {}/{}", self.total, r.group, r.name);
            let _ = err.flush();
        }
    }

    fn finish(&self) {
        if self.tty {
            let mut err = std::io::stderr().lock();
            let _ = write!(err, "\r\x1b[2K");
            let _ = err.flush();
        }
    }
}

fn durations_path(ctx: &Ctx) -> std::path::PathBuf {
    ctx.cache.root().join("durations.json")
}

fn load_durations(ctx: &Ctx) -> HashMap<String, f64> {
    let Ok(text) = std::fs::read_to_string(durations_path(ctx)) else { return HashMap::new() };
    let Ok(v) = serde_json::from_str::<serde_json::Value>(&text) else { return HashMap::new() };
    let Some(obj) = v.as_object() else { return HashMap::new() };
    obj.iter().filter_map(|(k, v)| v.as_f64().map(|d| (k.clone(), d))).collect()
}

fn save_durations(ctx: &Ctx, results: &[Result], mut history: HashMap<String, f64>) {
    for r in results {
        if !matches!(r.outcome, Outcome::Skip(_)) {
            history.insert(format!("{}/{}", r.group, r.name), r.elapsed.as_secs_f64());
        }
    }
    let map: serde_json::Map<String, serde_json::Value> = history
        .into_iter()
        .filter_map(|(k, v)| serde_json::Number::from_f64(v).map(|n| (k, serde_json::Value::Number(n))))
        .collect();
    let _ = std::fs::write(durations_path(ctx), serde_json::Value::Object(map).to_string());
}

/// Colour where stdout is a terminal and `NO_COLOR` is unset, and the
/// marks node's own reporter uses, so a gate run reads like a test run.
pub struct Style {
    on: bool,
}

impl Style {
    pub fn detect() -> Style {
        let tty = std::io::IsTerminal::is_terminal(&std::io::stdout());
        Style { on: tty && std::env::var_os("NO_COLOR").is_none() }
    }
    pub fn detect_stderr() -> Style {
        let tty = std::io::IsTerminal::is_terminal(&std::io::stderr());
        Style { on: tty && std::env::var_os("NO_COLOR").is_none() }
    }
    fn paint(&self, code: &str, text: &str) -> String {
        if self.on { format!("\x1b[{code}m{text}\x1b[0m") } else { text.to_string() }
    }
    pub fn green(&self, t: &str) -> String {
        self.paint("32", t)
    }
    pub fn red(&self, t: &str) -> String {
        self.paint("31", t)
    }
    pub fn dim(&self, t: &str) -> String {
        self.paint("2", t)
    }
    pub fn bold(&self, t: &str) -> String {
        self.paint("1", t)
    }
    pub fn yellow(&self, t: &str) -> String {
        self.paint("33", t)
    }
}

fn thousands(n: usize) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

fn secs(d: Duration) -> String {
    let s = d.as_secs_f64();
    if s >= 60.0 { format!("{}m{:02.0}s", (s / 60.0).floor(), s % 60.0) } else { format!("{s:.1}s") }
}

/// The summary a run ends with, and the exit status it implies.
pub fn report(ctx: &Ctx, results: &[Result], started: Instant) -> bool {
    let st = Style::detect();
    let mut groups: Vec<&str> = Vec::new();
    for r in results {
        if !groups.contains(&r.group) {
            groups.push(r.group);
        }
    }
    let mut all_ok = true;
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out);
    let _ = writeln!(
        out,
        "  {}",
        st.dim(&format!("{:<14} {:>7} {:>7} {:>7} {:>9} {:>9}", "group", "passed", "failed", "skipped", "work", "longest"))
    );
    for g in &groups {
        let rs: Vec<&Result> = results.iter().filter(|r| r.group == *g).collect();
        let pass = rs.iter().filter(|r| matches!(r.outcome, Outcome::Pass(_))).count();
        let fail = rs.iter().filter(|r| matches!(r.outcome, Outcome::Fail(_))).count();
        let skip = rs.iter().filter(|r| matches!(r.outcome, Outcome::Skip(_))).count();
        let work: Duration = rs.iter().map(|r| r.elapsed).sum();
        let longest = rs.iter().map(|r| r.elapsed).max().unwrap_or_default();
        if fail > 0 {
            all_ok = false;
        }
        let mark = if fail > 0 {
            st.red("✖")
        } else if pass == 0 && skip > 0 {
            st.dim("﹣")
        } else {
            st.green("✔")
        };
        let failed = if fail > 0 { st.red(&format!("{fail:>7}")) } else { st.dim(&format!("{:>7}", "-")) };
        let skipped = if skip > 0 { st.yellow(&format!("{skip:>7}")) } else { st.dim(&format!("{:>7}", "-")) };
        let _ = writeln!(
            out,
            "{mark} {:<14} {:>7} {failed} {skipped} {:>9} {:>9}",
            g,
            if pass > 0 { thousands(pass) } else { "-".to_string() },
            secs(work),
            secs(longest)
        );
    }
    let failures: Vec<&Result> = results.iter().filter(|r| matches!(r.outcome, Outcome::Fail(_))).collect();
    if !failures.is_empty() {
        let _ = writeln!(out);
        for r in &failures {
            let _ = writeln!(out, "{} {}", st.red("✖"), st.bold(&format!("{}/{}", r.group, r.name)));
            if let Outcome::Fail(msg) = &r.outcome {
                for line in msg.lines() {
                    let _ = writeln!(out, "    {line}");
                }
            }
        }
    }
    if ctx.verbose {
        let mut slow: Vec<&Result> = results.iter().collect();
        slow.sort_by_key(|r| std::cmp::Reverse(r.elapsed));
        let _ = writeln!(out);
        let _ = writeln!(out, "{}", st.dim("slowest"));
        for r in slow.iter().take(10) {
            let _ = writeln!(out, "  {:>7}  {}/{}", secs(r.elapsed), r.group, r.name);
        }
    }
    let wall = started.elapsed();
    let work: Duration = results.iter().map(|r| r.elapsed).sum();
    let skips = results.iter().filter(|r| matches!(r.outcome, Outcome::Skip(_))).count();
    let load = std::sync::atomic::Ordering::Relaxed;
    let s = &ctx.stats;
    let cached = s.builds_cached.load(load) + s.runs_cached.load(load) + s.oracles_cached.load(load);
    let fresh = s.builds.load(load) + s.runs.load(load) + s.oracles.load(load);
    let _ = writeln!(out);
    let verdict = if all_ok {
        st.green(&st.bold("all green"))
    } else {
        st.red(&st.bold(&format!("{} failed", failures.len())))
    };
    let _ = writeln!(
        out,
        "{verdict} · {} checks{} · {} wall · {} of work · {} answers from the cache, {} computed",
        thousands(results.len()),
        if skips > 0 { format!(" ({skips} skipped)") } else { String::new() },
        secs(wall),
        secs(work),
        thousands(cached),
        thousands(fresh),
    );
    all_ok
}

/// The whole run as JSON, for a machine: `target/gate/last.json`.
pub fn write_json(ctx: &Ctx, results: &[Result], path: &std::path::Path) {
    let items: Vec<serde_json::Value> = results
        .iter()
        .map(|r| {
            let (status, message) = match &r.outcome {
                Outcome::Pass(n) => ("pass", n.clone()),
                Outcome::Fail(m) => ("fail", m.clone()),
                Outcome::Skip(m) => ("skip", m.clone()),
            };
            serde_json::json!({
                "group": r.group,
                "name": r.name,
                "status": status,
                "message": message,
                "seconds": r.elapsed.as_secs_f64(),
            })
        })
        .collect();
    let doc = serde_json::json!({
        "profile": format!("{:?}", ctx.profile).to_lowercase(),
        "compiler": format!("{:016x}", ctx.compiler_id),
        "node": ctx.node.tool.version,
        "checks": items,
    });
    if let Some(d) = path.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    if let Err(e) = std::fs::write(path, serde_json::to_string_pretty(&doc).unwrap_or_default()) {
        eprintln!("could not write {}: {e}", path.display());
    }
}

/// JUnit, for a CI that reads it.
pub fn write_junit(results: &[Result], path: &std::path::Path) {
    let mut s = String::new();
    use std::fmt::Write as _;
    let fails = results.iter().filter(|r| matches!(r.outcome, Outcome::Fail(_))).count();
    let skips = results.iter().filter(|r| matches!(r.outcome, Outcome::Skip(_))).count();
    let _ = writeln!(s, r#"<?xml version="1.0" encoding="UTF-8"?>"#);
    let _ = writeln!(
        s,
        r#"<testsuites tests="{}" failures="{fails}" skipped="{skips}">"#,
        results.len()
    );
    let mut groups: Vec<&str> = Vec::new();
    for r in results {
        if !groups.contains(&r.group) {
            groups.push(r.group);
        }
    }
    for g in groups {
        let rs: Vec<&Result> = results.iter().filter(|r| r.group == g).collect();
        let _ = writeln!(s, r#"  <testsuite name="{g}" tests="{}">"#, rs.len());
        for r in rs {
            let _ = write!(
                s,
                r#"    <testcase classname="{g}" name="{}" time="{:.3}""#,
                xml(&r.name),
                r.elapsed.as_secs_f64()
            );
            match &r.outcome {
                Outcome::Pass(_) => {
                    let _ = writeln!(s, "/>");
                }
                Outcome::Fail(m) => {
                    let _ = writeln!(s, ">\n      <failure message=\"{}\"/>\n    </testcase>", xml(m.lines().next().unwrap_or("")));
                }
                Outcome::Skip(m) => {
                    let _ = writeln!(s, ">\n      <skipped message=\"{}\"/>\n    </testcase>", xml(m));
                }
            }
        }
        let _ = writeln!(s, "  </testsuite>");
    }
    let _ = writeln!(s, "</testsuites>");
    if let Some(d) = path.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    if let Err(e) = std::fs::write(path, s) {
        eprintln!("could not write {}: {e}", path.display());
    }
}

fn xml(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

#[cfg(test)]
mod tests {
    use super::Slots;
    use std::sync::mpsc;
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    #[test]
    fn exclusive_measurement_waits_for_workers_and_holds_every_slot() {
        let stamp = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let root = std::env::temp_dir().join(format!("ferrits-performance-lock-{}-{stamp}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        let files = vec![root.join("0"), root.join("1")];
        let slots = Slots { files: files.clone() };
        let worker = slots.take();
        let (started_tx, started_rx) = mpsc::channel();
        let (tx, rx) = mpsc::channel();
        let thread = std::thread::spawn(move || {
            started_tx.send(()).unwrap();
            tx.send(slots.take_all()).unwrap();
        });
        started_rx.recv_timeout(Duration::from_secs(10)).unwrap();
        assert!(matches!(rx.recv_timeout(Duration::from_millis(20)), Err(mpsc::RecvTimeoutError::Timeout)));
        drop(worker);
        let held = rx.recv_timeout(Duration::from_secs(10)).unwrap();
        for path in &files {
            let file = std::fs::File::open(path).unwrap();
            assert!(file.try_lock().is_err());
        }
        drop(held);
        thread.join().unwrap();
        for path in files { std::fs::remove_file(path).unwrap(); }
        std::fs::remove_dir(root).unwrap();
    }
}
