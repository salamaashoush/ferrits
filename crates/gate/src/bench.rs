//! `gate bench`: the benchmarks, measured and compared.
//!
//! Two numbers per case and engine. The milliseconds the program prints for
//! its own inner loop, which is what the benchmarks have always reported,
//! taken as the median and the minimum over interleaved rounds so a machine
//! that got busy in the middle hurts every engine alike. And, for the
//! binaries this compiler built, instructions retired in user mode from
//! `perf stat`, which is what rustc-perf keys its regressions on: it moves
//! by a tenth of a percent between runs where wall clock moves by ten, so a
//! one percent change is a change in the code and not in the weather.
//!
//! A baseline is the whole table saved under a name. `--against` compares
//! to one and flags every case whose instructions moved more than the
//! threshold; `--with` builds every case with a second compiler and runs
//! the two in the same rounds, which is the comparison a compiler change
//! actually wants.

use std::collections::BTreeMap;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::build;
use crate::cache::hash_file;
use crate::ctx::Ctx;
use crate::proc::{Capture, Output, Stdin, command};
use crate::program::Program;

struct Reference {
    name: String,
    build: Option<String>,
    run: String,
}

struct Suite {
    name: String,
    doc: String,
    files: Vec<PathBuf>,
    flags: Vec<String>,
    args: Vec<String>,
    setup: Vec<String>,
    /// The names a program that times several things prints; empty means
    /// the first timing line is the case.
    cases: Vec<String>,
    reference: Option<Reference>,
    script: Option<String>,
}

fn usage() -> ! {
    eprintln!(
        "gate bench [SUITE|CASE...] [options]

    Measures every case in the suites named, or all of them, against node,
    bun and the suite's reference where it has one, and writes the table.

OPTIONS
    --runs N            rounds per engine (default 5)
    --engines a,b       which columns: ferrits, node, bun, ref (default all)
    --with PATH         a second ferrits to build every case with, in the same rounds;
                        its instructions and the difference are two more columns
    --save NAME         keep this table as a baseline under NAME
    --against NAME      compare to a baseline (default: `last`, when there is one)
    --threshold PCT     flag a case whose instructions moved more than this (default 1)
    --fail              exit 1 when a case regressed past the threshold
    --gate              require a fixed baseline, complete counters and matching results;
                        also fail if native time relative to Bun regresses by over 10%
    --no-perf           milliseconds only
    --list              the suites and what each holds
    --json PATH         write the table as JSON as well
"
    );
    std::process::exit(2)
}

struct Opts {
    wanted: Vec<String>,
    runs: usize,
    engines: Vec<String>,
    with: Option<PathBuf>,
    save: Option<String>,
    against: Option<String>,
    threshold: f64,
    fail: bool,
    gate: bool,
    perf: bool,
    list: bool,
    json: Option<PathBuf>,
}

fn parse(args: &[String]) -> Opts {
    let mut o = Opts {
        wanted: Vec::new(),
        runs: 5,
        engines: vec!["ferrits".into(), "node".into(), "bun".into(), "ref".into()],
        with: None,
        save: None,
        against: None,
        threshold: 1.0,
        fail: false,
        gate: false,
        perf: true,
        list: false,
        json: None,
    };
    let mut it = args.iter();
    let value = |it: &mut std::slice::Iter<'_, String>, flag: &str| -> String {
        it.next().cloned().unwrap_or_else(|| crate::fatal(&format!("{flag} needs a value")))
    };
    while let Some(a) = it.next() {
        match a.as_str() {
            "--runs" => o.runs = value(&mut it, a).parse().unwrap_or_else(|_| crate::fatal("--runs needs a number")),
            "--engines" => o.engines = value(&mut it, a).split(',').map(str::to_string).collect(),
            "--with" => o.with = Some(PathBuf::from(value(&mut it, a))),
            "--save" => o.save = Some(value(&mut it, a)),
            "--against" => o.against = Some(value(&mut it, a)),
            "--threshold" => o.threshold = value(&mut it, a).parse().unwrap_or_else(|_| crate::fatal("--threshold needs a number")),
            "--fail" => o.fail = true,
            "--gate" => { o.gate = true; o.fail = true; }
            "--no-perf" => o.perf = false,
            "--list" => o.list = true,
            "--json" => o.json = Some(PathBuf::from(value(&mut it, a))),
            "-h" | "--help" => usage(),
            s if s.starts_with('-') => crate::fatal(&format!("unknown option {s}; `gate bench --help`")),
            s => o.wanted.push(s.to_string()),
        }
    }
    if o.runs == 0 || !o.threshold.is_finite() || o.threshold < 0.0 {
        crate::fatal("rounds must be positive and the regression threshold must be finite and nonnegative");
    }
    if o.gate && (o.against.is_none() || !o.perf || o.runs < 3 || o.save.is_some()
        || ["ferrits", "node", "bun"].iter().any(|name| !o.engines.iter().any(|e| e == name))) {
        crate::fatal("--gate requires --against, perf, at least three rounds, ferrits/node/bun, and no --save");
    }
    o
}

fn load_suites(ctx: &Ctx) -> Vec<Suite> {
    let path = ctx.root.join("benchmarks/bench.toml");
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| crate::fatal(&format!("{}: {e}", path.display())));
    let doc: toml::Value = toml::from_str(&text).unwrap_or_else(|e| crate::fatal(&format!("{}: {e}", path.display())));
    let strings = |v: Option<&toml::Value>| -> Vec<String> {
        match v {
            Some(toml::Value::Array(a)) => a.iter().filter_map(|s| s.as_str().map(str::to_string)).collect(),
            Some(toml::Value::String(s)) => vec![s.clone()],
            _ => Vec::new(),
        }
    };
    let mut out = Vec::new();
    for s in doc.get("suite").and_then(|v| v.as_array()).into_iter().flatten() {
        let name = s.get("name").and_then(|v| v.as_str()).unwrap_or("").to_string();
        let skip = strings(s.get("skip"));
        let mut files = Vec::new();
        for spec in strings(s.get("files")) {
            if let Some(dir) = spec.strip_suffix("/*.ts") {
                for f in crate::program::ts_files(&ctx.root.join(dir)) {
                    let stem = f.file_stem().map(|x| x.to_string_lossy().into_owned()).unwrap_or_default();
                    if !skip.contains(&stem) {
                        files.push(f);
                    }
                }
            } else {
                files.push(ctx.root.join(spec));
            }
        }
        let reference = s.get("reference").map(|r| Reference {
            name: r.get("name").and_then(|v| v.as_str()).unwrap_or("ref").to_string(),
            build: r.get("build").and_then(|v| v.as_str()).map(str::to_string),
            run: r.get("run").and_then(|v| v.as_str()).unwrap_or("").to_string(),
        });
        out.push(Suite {
            name,
            doc: s.get("doc").and_then(|v| v.as_str()).unwrap_or("").to_string(),
            files,
            flags: strings(s.get("flags")),
            args: strings(s.get("args")),
            setup: strings(s.get("setup")),
            cases: strings(s.get("cases")),
            reference,
            script: s.get("script").and_then(|v| v.as_str()).map(str::to_string),
        });
    }
    out
}

/// One engine's numbers for one case name over the rounds.
#[derive(Default, Clone)]
struct Sample {
    ms: Vec<f64>,
    instructions: Vec<u64>,
    cycles: Vec<u64>,
    check: Option<String>,
    input: u64,
}

impl Sample {
    fn median_ms(&self) -> Option<f64> {
        if self.ms.is_empty() {
            return None;
        }
        let mut v = self.ms.clone();
        v.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        Some(v[v.len() / 2])
    }
    fn min_ms(&self) -> Option<f64> {
        self.ms.iter().copied().reduce(f64::min)
    }
    fn min_instructions(&self) -> Option<u64> {
        self.instructions.iter().copied().min()
    }
    /// How far the slowest round was above the fastest, which is what the
    /// machine added: a reading with a wide spread is one to take again.
    fn noise(&self) -> String {
        let (Some(min), Some(max)) = (self.min_ms(), self.ms.iter().copied().reduce(f64::max)) else { return "-".into() };
        if min <= 0.0 {
            return "<1ms".into();
        }
        format!("{:.0}%", (max - min) / min * 100.0)
    }
}

/// An engine to run: a name for the column and how to start it.
struct Engine {
    name: String,
    argv: Vec<String>,
    /// Whether `perf stat` is worth wrapping around it.
    counted: bool,
}

/// The timings and the checksum. The first `name:number` line is the
/// case's timing, as it always was; a program that times several things
/// names them in the manifest's `cases`, and each such line is one. The
/// last line is the checksum.
fn parse_output(out: &Output, cases: &[String]) -> (Vec<(String, f64)>, Option<String>) {
    let text = out.stdout_str();
    let mut times = Vec::new();
    for line in text.lines() {
        if let Some((name, ms)) = line.split_once(':')
            && !name.is_empty()
            && name.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
            && let Ok(v) = ms.trim().parse::<f64>()
            && (cases.is_empty() && times.is_empty() || cases.iter().any(|c| c == name))
        {
            times.push((name.to_string(), v));
        }
    }
    let last = text.lines().rev().find(|l| !l.trim().is_empty()).map(str::to_string);
    (times, last)
}

/// How a measurement was placed on the machine, which a baseline has to
/// share. Linux pins it to two CPUs with `taskset`; macOS has no way to pin a
/// process and says so, so its baselines compare only with each other.
fn affinity() -> Option<&'static str> {
    if benchmark_cpu().is_some() {
        Some("two_cpus")
    } else if cfg!(target_os = "macos") {
        Some("unpinned")
    } else {
        None
    }
}

/// The reviewed baseline the gate compares this machine against. Linux's is
/// named by its architecture alone, as it was first; any other system's
/// carries the system too, its counters and its scheduling being its own.
fn gate_baseline() -> String {
    let (os, arch) = (std::env::consts::OS, std::env::consts::ARCH);
    if os == "linux" { format!("benchmarks/core/baseline.{arch}.json") } else { format!("benchmarks/core/baseline.{os}.{arch}.json") }
}

fn benchmark_cpu() -> Option<&'static (PathBuf, String)> {
    static CPU: std::sync::OnceLock<Option<(PathBuf, String)>> = std::sync::OnceLock::new();
    CPU.get_or_init(|| {
        let taskset = crate::ctx::which("taskset")?;
        let status = std::fs::read_to_string("/proc/self/status").ok()?;
        let allowed = status.lines().find_map(|line| line.strip_prefix("Cpus_allowed_list:"))?;
        let mut cpus = Vec::new();
        'ranges: for range in allowed.trim().split(',') {
            let (first, last) = range.split_once('-').unwrap_or((range, range));
            for cpu in first.parse::<usize>().ok()?..=last.parse::<usize>().ok()? {
                cpus.push(cpu.to_string());
                if cpus.len() == 2 { break 'ranges; }
            }
        }
        (cpus.len() == 2).then(|| (taskset, cpus.join(",")))
    }).as_ref()
}

/// Runs an engine once, under `perf stat` where asked, and reads its
/// numbers off. perf's own lines are on stderr, which is kept apart.
fn run_once(ctx: &Ctx, engine: &Engine, stdin: Option<&[u8]>, perf: bool) -> (Output, Option<(u64, u64)>) {
    let counting = perf && engine.counted && ctx.perf.is_some();
    let Some((program, rest)) = engine.argv.split_first() else { return (Output::default(), None) };
    let program = if counting { ctx.perf.as_deref().unwrap_or(Path::new("perf")) } else { Path::new(program) };
    let mut cmd = if let Some((taskset, cpu)) = benchmark_cpu() {
        let mut cmd = command(taskset);
        cmd.args(["-c", cpu]).arg(program);
        cmd
    } else { command(program) };
    let time = counting && program.file_name().is_some_and(|n| n == "time");
    if time {
        cmd.arg("-l");
        cmd.args(&engine.argv);
    } else if counting {
        cmd.args(["stat", "-x;", "-e", "instructions:u", "-e", "cycles:u", "--"]);
        cmd.args(&engine.argv);
    } else {
        cmd.args(rest);
    }
    cmd.current_dir(&ctx.root);
    let out = ctx.run_for(&mut cmd, stdin.map_or(Stdin::Null, Stdin::Bytes), Capture::Split, Duration::from_secs(600));
    if !counting {
        return (out, None);
    }
    let mut instructions = None;
    let mut cycles = None;
    if time {
        // `time -l` prints each counter as a number and its name.
        for line in out.stderr_str().lines() {
            let line = line.trim();
            let Some((count, event)) = line.split_once(char::is_whitespace) else { continue };
            let Ok(n) = count.parse::<u64>() else { continue };
            match event.trim() {
                "instructions retired" => instructions = Some(n),
                "cycles elapsed" => cycles = Some(n),
                _ => {}
            }
        }
        return (out, instructions.zip(cycles));
    }
    for line in out.stderr_str().lines() {
        let mut parts = line.split(';');
        let (Some(count), Some(_unit), Some(event)) = (parts.next(), parts.next(), parts.next()) else { continue };
        let Ok(n) = count.trim().parse::<u64>() else { continue };
        if event.starts_with("instructions") {
            instructions = Some(n);
        } else if event.starts_with("cycles") {
            cycles = Some(n);
        }
    }
    (out, instructions.zip(cycles))
}

fn fill(text: &str, work: &Path, case: &str, sqlite_defines: &str) -> String {
    text.replace("{work}", &work.to_string_lossy()).replace("{case}", case).replace("{sqlite_defines}", sqlite_defines)
}

fn sqlite_defines(ctx: &Ctx) -> String {
    let text = std::fs::read_to_string(ctx.root.join("sqlite_defines.rs")).unwrap_or_default();
    let mut v = Vec::new();
    for (pos, _) in text.match_indices("\"-DSQLITE_") {
        let rest = &text[pos + 1..];
        if let Some(end) = rest.find('"') {
            v.push(rest[..end].to_string());
        }
    }
    v.join(" ")
}

fn shell(ctx: &Ctx, line: &str) -> Result<(), String> {
    let mut cmd = command("sh");
    cmd.current_dir(&ctx.root).arg("-c").arg(line);
    let out = ctx.run_for(&mut cmd, Stdin::Null, Capture::Merged, Duration::from_secs(900));
    if out.ok() { Ok(()) } else { Err(format!("{line}\n{}", build::head(&out.stdout_str(), 4))) }
}

/// The input a case declares with `// stdin-lines: N`, the same every time.
fn input_for(p: &Program) -> Option<Vec<u8>> {
    let n = p.header.stdin_lines?;
    let mut s = String::with_capacity(n * 40);
    let alphabet = "abcdefghijklmnopqrst";
    for i in 0..n {
        let k = i % 20;
        let _ = std::fmt::Write::write_fmt(&mut s, format_args!("{i},{}{},{}\n", &alphabet[k..], &alphabet[..k], i * 7));
    }
    Some(s.into_bytes())
}

/// Everything measured, keyed `suite/case` then engine.
type Table = BTreeMap<String, BTreeMap<String, Sample>>;

fn measure_suite(ctx: &Ctx, suite: &Suite, o: &Opts, filter: &[String], table: &mut Table, problems: &mut Vec<String>) {
    let work = ctx.scratch.dir(&format!("bench-{}", suite.name));
    let defines = sqlite_defines(ctx);
    for line in &suite.setup {
        if let Err(e) = shell(ctx, &fill(line, &work, "", &defines)) {
            problems.push(format!("{}: setup failed\n{e}", suite.name));
            return;
        }
    }
    if let Some(r) = &suite.reference
        && let Some(b) = &r.build
        && let Err(e) = shell(ctx, &fill(b, &work, "", &defines))
    {
        problems.push(format!("{}: reference {} did not build\n{e}", suite.name, r.name));
    }
    let with_id = o.with.as_deref().and_then(hash_file).map(|h| format!("{h:08x}")[..8].to_string());

    for file in &suite.files {
        let p = Program::load(&ctx.root, file);
        let case_name = format!("{}/{}", suite.name, p.stem());
        if !filter.is_empty() && !filter.iter().any(|f| case_name.contains(f) || suite.name == *f) {
            continue;
        }
        let mut flags: Vec<&str> = vec!["--release"];
        flags.extend(suite.flags.iter().map(String::as_str));
        let args: Vec<String> = suite.args.iter().map(|a| fill(a, &work, &p.stem(), &defines)).collect();
        let stdin = input_for(&p);

        let mut engines: Vec<Engine> = Vec::new();
        if o.engines.iter().any(|e| e == "ferrits") {
            match build::build(ctx, &p, &flags) {
                Ok(art) => {
                    let mut argv = vec![art.exe.to_string_lossy().into_owned()];
                    argv.extend(args.iter().cloned());
                    engines.push(Engine { name: "ferrits".into(), argv, counted: true });
                }
                Err(e) => {
                    problems.push(format!("{case_name}: does not compile\n{}", build::head(&e, 2)));
                    continue;
                }
            }
        }
        if let Some(other) = &o.with {
            let out = ctx.scratch.path("with");
            let mut cmd = command(other);
            cmd.current_dir(&ctx.root).args(&flags).arg(&p.path).arg("-o").arg(&out);
            let r = ctx.run_for(&mut cmd, Stdin::Null, Capture::Merged, Duration::from_secs(600));
            if r.ok() {
                let mut argv = vec![out.to_string_lossy().into_owned()];
                argv.extend(args.iter().cloned());
                engines.push(Engine { name: format!("ferrits@{}", with_id.clone().unwrap_or_default()), argv, counted: true });
            } else {
                problems.push(format!("{case_name}: the second compiler refused it\n{}", build::head(&r.stdout_str(), 2)));
            }
        }
        let engine_file = {
            let mjs = p.path.with_extension("mjs");
            if mjs.is_file() { mjs } else { p.path.clone() }
        };
        if o.engines.iter().any(|e| e == "node") {
            let mut argv = vec![ctx.node.tool.path.to_string_lossy().into_owned()];
            argv.extend(ctx.node.args());
            argv.push(engine_file.to_string_lossy().into_owned());
            argv.extend(args.iter().cloned());
            engines.push(Engine { name: "node".into(), argv, counted: true });
        }
        if o.engines.iter().any(|e| e == "bun")
            && let Some(bun) = &ctx.bun
        {
            // bun's own surface where the case has one, `<stem>.bun.ts`.
            let bun_file = p.path.with_extension("bun.ts");
            let file = if bun_file.is_file() { bun_file } else { engine_file.clone() };
            let mut argv = vec![bun.path.to_string_lossy().into_owned(), file.to_string_lossy().into_owned()];
            argv.extend(args.iter().cloned());
            engines.push(Engine { name: "bun".into(), argv, counted: true });
        }
        if o.engines.iter().any(|e| e == "ref")
            && let Some(r) = &suite.reference
        {
            let line = fill(&r.run, &work, &p.stem(), &defines);
            let argv: Vec<String> = line.split_whitespace().map(str::to_string).collect();
            if !argv.is_empty() {
                engines.push(Engine { name: r.name.clone(), argv, counted: true });
            }
        }

        // A warm-up each, then the rounds, every engine once per round so
        // the machine's mood is shared out.
        for e in &engines {
            let _ = run_once(ctx, e, stdin.as_deref(), false);
        }
        let mut samples: BTreeMap<String, BTreeMap<String, Sample>> = BTreeMap::new();
        for _ in 0..o.runs {
            for e in &engines {
                let (out, counters) = run_once(ctx, e, stdin.as_deref(), o.perf);
                if !out.ok() {
                    problems.push(format!("{case_name}: {} exited {}\n{}", e.name, out.shell_status(), build::head(&out.stderr_str(), 2)));
                    continue;
                }
                let (times, last) = parse_output(&out, &suite.cases);
                if times.is_empty() || last.is_none() || times.iter().any(|(_, ms)| !ms.is_finite() || *ms < 0.0) {
                    problems.push(format!("{case_name}: {} did not report valid timings and a checksum", e.name));
                    continue;
                }
                for (name, ms) in times {
                    let s = samples.entry(name).or_default().entry(e.name.clone()).or_default();
                    if s.check.is_some() && s.check != last {
                        problems.push(format!("{case_name}: {} changed its checksum between rounds", e.name));
                    }
                    s.input = crate::cache::hash_bytes(format!("{:016x}:{flags:?}:{args:?}", p.closure).as_bytes());
                    s.ms.push(ms);
                    // Instructions are the process's, so a program that
                    // times several things gets them on a row of its own.
                    if suite.cases.is_empty()
                        && let Some((i, c)) = counters
                    {
                        s.instructions.push(i);
                        s.cycles.push(c);
                    }
                    s.check = last.clone();
                }
                if !suite.cases.is_empty()
                    && let Some((i, c)) = counters
                {
                    let s = samples.entry(format!("{} (whole program)", p.stem())).or_default().entry(e.name.clone()).or_default();
                    s.instructions.push(i);
                    s.cycles.push(c);
                    s.check = last.clone();
                }
            }
        }
        for (name, by_engine) in samples {
            let key = if suite.cases.is_empty() { case_name.clone() } else { format!("{}/{name}", suite.name) };
            // The checksum: every engine's last line against node's, or
            // against ferrits's where node did not run.
            let anchor = by_engine.get("node").or_else(|| by_engine.get("ferrits")).and_then(|s| s.check.clone());
            for (e, s) in &by_engine {
                if let (Some(a), Some(c)) = (&anchor, &s.check)
                    && a != c
                    && !e.starts_with("serde")
                {
                    problems.push(format!("{key}: {e} answers {c} where node answers {a}"));
                }
            }
            table.insert(key, by_engine);
        }
    }
}

// ------------------------------------------------------------- baselines

fn baseline_dir(ctx: &Ctx) -> PathBuf {
    ctx.cache.root().join("bench")
}

fn git_head(ctx: &Ctx) -> String {
    let out = std::process::Command::new("git").current_dir(&ctx.root).args(["rev-parse", "--short=10", "HEAD"]).output();
    out.ok().filter(|o| o.status.success()).map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).unwrap_or_default()
}

fn to_json(ctx: &Ctx, table: &Table) -> serde_json::Value {
    let mut cases = serde_json::Map::new();
    for (case, engines) in table {
        let mut m = serde_json::Map::new();
        for (e, s) in engines {
            m.insert(
                e.clone(),
                serde_json::json!({
                    "ms": s.median_ms(),
                    "min_ms": s.min_ms(),
                    "instructions": s.min_instructions(),
                    "cycles": s.cycles.iter().copied().min(),
                    "samples": s.ms.len(),
                    "counted_samples": s.instructions.len(),
                    "input": format!("{:016x}", s.input),
                    "checksum": s.check,
                }),
            );
        }
        cases.insert(case.clone(), serde_json::Value::Object(m));
    }
    let load = std::fs::read_to_string("/proc/loadavg").ok().and_then(|s| s.split_whitespace().next().and_then(|v| v.parse::<f64>().ok()));
    serde_json::json!({
        "commit": git_head(ctx),
        "architecture": std::env::consts::ARCH,
        "affinity": affinity(),
        "cpu": benchmark_cpu().map(|(_, cpu)| cpu),
        "load": load,
        "compiler": format!("{:016x}", ctx.compiler_id),
        "node": ctx.node.tool.version,
        "bun": ctx.bun.as_ref().map(|b| b.version.clone()),
        "when": std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0),
        "cases": cases,
    })
}

fn save_baseline(ctx: &Ctx, name: &str, doc: &serde_json::Value) {
    let dir = baseline_dir(ctx);
    let _ = std::fs::create_dir_all(&dir);
    let path = dir.join(format!("{name}.json"));
    if let Err(e) = std::fs::write(&path, serde_json::to_string_pretty(doc).unwrap_or_default()) {
        eprintln!("could not write {}: {e}", path.display());
    }
}

fn load_baseline(ctx: &Ctx, name: &str) -> Option<serde_json::Value> {
    let path = if name.ends_with(".json") { ctx.root.join(name) }
        else { baseline_dir(ctx).join(format!("{name}.json")) };
    serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()
}

fn performance_failures(
    current: &serde_json::Value,
    baseline: &serde_json::Value,
    rounds: usize,
    threshold: f64,
) -> Vec<String> {
    let mut failures = Vec::new();
    if current["affinity"].is_null() || current["affinity"] != baseline["affinity"] {
        failures.push("performance measurements require the same CPU affinity policy as the baseline".into());
    }
    if current["architecture"].as_str().is_none()
        || current["architecture"] != baseline["architecture"]
    {
        failures.push("performance baseline architecture does not match".into());
    }
    let (Some(cases), Some(before)) = (current["cases"].as_object(), baseline["cases"].as_object()) else {
        failures.push("performance cases are missing".into());
        return failures;
    };
    if cases.is_empty() { failures.push("no performance cases were measured".into()); }
    for name in before.keys() {
        if !cases.contains_key(name) { failures.push(format!("{name}: baseline case was not measured")); }
    }
    for (name, engines) in cases {
        let Some(previous) = before.get(name) else {
            failures.push(format!("{name}: no reviewed baseline"));
            continue;
        };
        let mine = &engines["ferrits"];
        let old = &previous["ferrits"];
        if mine["input"].as_str().is_none() || mine["input"] != old["input"] {
            failures.push(format!("{name}: benchmark source, dependencies or build arguments changed"));
        }
        for engine in ["ferrits", "node", "bun"] {
            let sample = &engines[engine];
            if sample["samples"].as_u64() != Some(rounds as u64)
                || sample["ms"].as_f64().is_none_or(|v| !v.is_finite() || v <= 0.0)
            {
                failures.push(format!("{name}: incomplete {engine} timing samples"));
            }
            if sample["checksum"].as_str().is_none()
                || sample["checksum"] != engines["node"]["checksum"]
                || sample["checksum"] != old["checksum"]
            {
                failures.push(format!("{name}: {engine} checksum disagrees"));
            }
        }
        let instructions = mine["instructions"].as_u64().filter(|n| *n > 0);
        let old_instructions = old["instructions"].as_u64().filter(|n| *n > 0);
        if mine["counted_samples"].as_u64() != Some(rounds as u64) {
            failures.push(format!("{name}: incomplete native performance counters"));
        }
        match (instructions, old_instructions) {
            (Some(now), Some(was)) if now as f64 > was as f64 * (1.0 + threshold / 100.0) => {
                failures.push(format!("{name}: native instructions {} (limit +{threshold}%)", delta(now as f64, was as f64)));
            }
            (Some(_), Some(_)) => {}
            _ => failures.push(format!("{name}: native instruction baseline or measurement is missing")),
        }
        // Only a pinned run's time is compared. Unpinned, the scheduler puts
        // either engine on a performance or an efficiency core: measured on an
        // M5 with nothing changed, `class_dispatch` moved 13.5% against bun
        // between two runs. The instructions above are the same either way.
        if baseline["affinity"] == "unpinned" {
            continue;
        }
        let ratio = |value: &serde_json::Value| -> Option<f64> {
            let native = value["ferrits"]["ms"].as_f64()?;
            let bun = value["bun"]["ms"].as_f64()?;
            (native.is_finite() && bun.is_finite() && native > 0.0 && bun > 0.0).then_some(native / bun)
        };
        match (ratio(engines), ratio(previous)) {
            (Some(now), Some(was)) if now > was * 1.10 => {
                failures.push(format!("{name}: native time relative to Bun {} (limit +10%)", delta(now, was)));
            }
            (Some(_), Some(_)) => {}
            _ => failures.push(format!("{name}: native/Bun timing baseline or measurement is missing")),
        }
    }
    failures
}

fn fmt_ms(v: Option<f64>) -> String {
    match v {
        Some(x) if x >= 100.0 => format!("{x:.0}"),
        Some(x) => format!("{x:.1}"),
        None => "-".into(),
    }
}

fn fmt_instr(v: Option<u64>) -> String {
    match v {
        Some(n) if n >= 1_000_000_000 => format!("{:.2}G", n as f64 / 1e9),
        Some(n) if n >= 1_000_000 => format!("{:.1}M", n as f64 / 1e6),
        Some(n) => format!("{n}"),
        None => "-".into(),
    }
}

fn delta(now: f64, before: f64) -> String {
    if before <= 0.0 {
        return "-".into();
    }
    let pct = (now - before) / before * 100.0;
    format!("{pct:+.1}%")
}

pub fn checks(_ctx: &Ctx) -> Vec<crate::sched::Check> {
    vec![crate::sched::Check::new("performance", "core", |ctx| {
        let baseline = gate_baseline();
        let args = ["core".to_string(), "--gate".into(), "--against".into(), baseline];
        if main(ctx, &args) {
            crate::sched::Outcome::Pass("core instruction counts and native/Bun timing ratios stayed within their limits".into())
        } else {
            crate::sched::Outcome::Fail("core performance gate failed; see the benchmark report".into())
        }
    }).exclusive()]
}

pub fn main(ctx: &Ctx, args: &[String]) -> bool {
    let o = parse(args);
    if o.gate && (ctx.perf.is_none() || ctx.bun.is_none() || affinity().is_none()) {
        eprintln!("performance gate requires counters (perf, or time on macOS), Bun and, on Linux, taskset with two allowed CPUs; missing measurements cannot pass");
        return false;
    }
    if o.gate && o.against.as_deref().and_then(|name| load_baseline(ctx, name)).is_none() {
        eprintln!("performance gate baseline is missing or invalid; create and review an explicit baseline first");
        return false;
    }
    let suites = load_suites(ctx);
    if o.list {
        for s in &suites {
            let kind = if s.script.is_some() { "script" } else { &format!("{} cases", s.files.len()) };
            println!("{:<10} {kind:<9} {}", s.name, s.doc);
        }
        return true;
    }
    if o.engines.iter().any(|e| e == "ferrits") && o.perf && ctx.perf.is_none() {
        eprintln!("note: no `perf` on PATH, so no instruction counts; milliseconds only");
    }
    let load = std::fs::read_to_string("/proc/loadavg").ok().and_then(|s| s.split_whitespace().next().and_then(|v| v.parse::<f64>().ok()));
    let governor = std::fs::read_to_string("/sys/devices/system/cpu/cpu0/cpufreq/scaling_governor").map(|s| s.trim().to_string()).ok();
    eprintln!(
        "bench · {} rounds · load {} · governor {} · compiler {:016x} · {}",
        o.runs,
        load.map_or("?".to_string(), |l| format!("{l:.1}")),
        governor.as_deref().unwrap_or("?"),
        ctx.compiler_id,
        git_head(ctx)
    );
    if load.is_some_and(|l| l > 2.0) {
        eprintln!("warning: load average {:.1}: milliseconds will measure the machine; instructions will not", load.unwrap_or(0.0));
    }
    // A word that names a suite runs the whole suite; any other word is a
    // case filter over every measured suite.
    let named: Vec<&Suite> = suites.iter().filter(|s| o.wanted.contains(&s.name)).collect();
    let filters: Vec<String> = o.wanted.iter().filter(|w| !suites.iter().any(|s| s.name == **w)).cloned().collect();
    let chosen: Vec<&Suite> = if named.is_empty() && filters.is_empty() {
        suites.iter().filter(|s| s.script.is_none()).collect()
    } else if named.is_empty() {
        suites.iter().filter(|s| s.script.is_none() && s.files.iter().any(|f| filters.iter().any(|w| f.to_string_lossy().contains(w.as_str())))).collect()
    } else {
        named
    };
    if chosen.is_empty() {
        crate::fatal("no suite or case matches; `gate bench --list`");
    }
    let mut ok = true;
    let mut table: Table = BTreeMap::new();
    let mut problems = Vec::new();
    for s in &chosen {
        if let Some(script) = &s.script {
            eprintln!("== {} ({})", s.name, script);
            let mut cmd = command(ctx.root.join(script));
            cmd.current_dir(&ctx.root);
            if !crate::proc::stream(&mut cmd) {
                ok = false;
            }
            continue;
        }
        let filter: Vec<String> = if o.wanted.contains(&s.name) { Vec::new() } else { filters.clone() };
        measure_suite(ctx, s, &o, &filter, &mut table, &mut problems);
    }
    if table.is_empty() {
        for p in &problems {
            eprintln!("{p}");
        }
        return !o.gate && ok && problems.is_empty();
    }

    let against_name = o.against.clone().or_else(|| load_baseline(ctx, "last").map(|_| "last".to_string()));
    let against = against_name.as_deref().and_then(|n| load_baseline(ctx, n));
    let doc = to_json(ctx, &table);
    if o.gate {
        if let Some(baseline) = &against {
            problems.extend(performance_failures(&doc, baseline, o.runs, o.threshold));
        } else {
            problems.push("the performance baseline disappeared during measurement".into());
        }
    }
    let mut regressed = 0;
    let mut improved = 0;

    // The columns: every engine seen, in a fixed order.
    let mut engines: Vec<String> = Vec::new();
    for by in table.values() {
        for e in by.keys() {
            if !engines.contains(e) {
                engines.push(e.clone());
            }
        }
    }
    let order = |e: &String| -> usize {
        if e == "ferrits" { 0 } else if e.starts_with("ferrits@") { 1 } else if e == "node" { 2 } else if e == "bun" { 3 } else { 4 }
    };
    engines.sort_by_key(order);

    let mut out = std::io::stdout().lock();
    let _ = write!(out, "{:<28}", "case");
    for e in &engines {
        let _ = write!(out, " {:>10}", e);
    }
    let compare_bun = engines.iter().any(|e| e == "bun") && engines.iter().any(|e| e == "ferrits");
    if compare_bun { let _ = write!(out, " {:>8}", "bun/ts"); }
    let _ = write!(out, " {:>6}", "noise");
    let has_perf = table.values().any(|by| by.values().any(|s| !s.instructions.is_empty()));
    if has_perf {
        let _ = write!(out, " {:>9}", "instr");
    }
    // The second compiler's instructions and how far they are from this
    // one's, measured in the same rounds. That is the number an experiment
    // with `--with` is after, and the baseline columns cannot answer it:
    // they compare this compiler to a saved run, and two identical binaries
    // read a few thousand instructions apart across runs, from the
    // environment the loader parses on the way to `main`.
    let with_engine = engines.iter().find(|e| e.starts_with("ferrits@")).cloned();
    let mut with_more = 0usize;
    let mut with_fewer = 0usize;
    if has_perf && with_engine.is_some() {
        let _ = write!(out, " {:>9} {:>8}", "instr@", "Δ@");
    }
    if against.is_some() {
        let _ = write!(out, " {:>8} {:>8}", "Δinstr", "Δms");
    }
    let _ = writeln!(out);
    for (case, by) in &table {
        let _ = write!(out, "{case:<28}");
        for e in &engines {
            let _ = write!(out, " {:>10}", fmt_ms(by.get(e).and_then(Sample::median_ms)));
        }
        let mine = by.get("ferrits");
        if compare_bun {
            let ratio = match (mine.and_then(Sample::median_ms), by.get("bun").and_then(Sample::median_ms)) {
                (Some(native), Some(bun)) if native > 0.0 => format!("{:.2}x", bun / native),
                _ => "-".into(),
            };
            let _ = write!(out, " {ratio:>8}");
        }
        let _ = write!(out, " {:>6}", mine.map_or("-".to_string(), Sample::noise));
        if has_perf {
            let _ = write!(out, " {:>9}", fmt_instr(mine.and_then(Sample::min_instructions)));
        }
        if has_perf && let Some(w) = &with_engine {
            let theirs = by.get(w).and_then(Sample::min_instructions);
            let dw = match (theirs, mine.and_then(Sample::min_instructions)) {
                (Some(t), Some(m)) if m > 0 => {
                    let pct = (t as f64 - m as f64) / m as f64 * 100.0;
                    if pct > o.threshold {
                        with_more += 1;
                    } else if pct < -o.threshold {
                        with_fewer += 1;
                    }
                    delta(t as f64, m as f64)
                }
                _ => "-".into(),
            };
            let _ = write!(out, " {:>9} {dw:>8}", fmt_instr(theirs));
        }
        if let Some(b) = &against {
            let before = b.get("cases").and_then(|c| c.get(case)).and_then(|c| c.get("ferrits"));
            let bi = before.and_then(|t| t.get("instructions")).and_then(|v| v.as_u64());
            let bms = before.and_then(|t| t.get("ms")).and_then(|v| v.as_f64());
            let di = match (mine.and_then(Sample::min_instructions), bi) {
                (Some(n), Some(p)) if p > 0 => {
                    let pct = (n as f64 - p as f64) / p as f64 * 100.0;
                    if pct > o.threshold {
                        regressed += 1;
                    } else if pct < -o.threshold {
                        improved += 1;
                    }
                    delta(n as f64, p as f64)
                }
                _ => "-".into(),
            };
            let dm = match (mine.and_then(Sample::median_ms), bms) {
                (Some(n), Some(p)) => delta(n, p),
                _ => "-".into(),
            };
            let _ = write!(out, " {di:>8} {dm:>8}");
        }
        let _ = writeln!(out);
    }
    let _ = writeln!(out);
    let _ = writeln!(
        out,
        "milliseconds are the inner loop's own, the median of {} rounds interleaved across engines; instr is the fewest instructions retired in user mode",
        o.runs
    );
    if let Some(w) = &with_engine {
        let _ = writeln!(
            out,
            "`{w}` against this compiler: {with_more} cases retire more than {}% more instructions and {with_fewer} fewer",
            o.threshold
        );
    }
    if let (Some(name), Some(b)) = (&against_name, &against) {
        let _ = writeln!(
            out,
            "against `{name}` ({}, compiler {}): {regressed} regressed and {improved} improved by more than {}% of instructions",
            b.get("commit").and_then(|v| v.as_str()).unwrap_or("?"),
            b.get("compiler").and_then(|v| v.as_str()).map(|s| &s[..8.min(s.len())]).unwrap_or("?"),
            o.threshold
        );
    }
    for p in &problems {
        let _ = writeln!(out, "PROBLEM  {p}");
    }
    drop(out);

    if !o.gate { save_baseline(ctx, "last", &doc); }
    if let Some(name) = &o.save {
        save_baseline(ctx, name, &doc);
        eprintln!("saved as baseline `{name}` under {}", baseline_dir(ctx).display());
    }
    if let Some(p) = &o.json {
        let _ = std::fs::write(p, serde_json::to_string_pretty(&doc).unwrap_or_default());
    }
    ok && problems.is_empty() && !(o.fail && regressed > 0)
}

#[cfg(test)]
mod tests {
    use super::performance_failures;
    use serde_json::{Value, json};

    fn measured() -> Value {
        let sample = json!({"ms": 12.0, "instructions": 1000000,
            "samples": 5, "counted_samples": 5, "input": "fixture",
            "checksum": "checksum:42"});
        json!({"architecture": "x86_64", "affinity": "two_cpus", "cases": {"core/map": {
            "ferrits": sample, "node": sample, "bun": sample
        }}})
    }

    #[test]
    fn performance_gate_accepts_unchanged_measurements() {
        let baseline = measured();
        assert!(performance_failures(&baseline, &baseline, 5, 1.0).is_empty());
    }

    #[test]
    fn performance_gate_rejects_instruction_and_relative_time_regressions() {
        let baseline = measured();
        let mut current = baseline.clone();
        current["cases"]["core/map"]["ferrits"]["instructions"] = json!(1020000);
        assert!(performance_failures(&current, &baseline, 5, 1.0).iter().any(|s| s.contains("native instructions")));
        current = baseline.clone();
        current["cases"]["core/map"]["ferrits"]["ms"] = json!(15.0);
        assert!(performance_failures(&current, &baseline, 5, 1.0).iter().any(|s| s.contains("relative to Bun")));
    }

    #[test]
    fn performance_gate_rejects_missing_data_and_changed_results() {
        let baseline = measured();
        for field in ["samples", "counted_samples", "instructions", "input", "checksum", "ms"] {
            let mut current = baseline.clone();
            current["cases"]["core/map"]["ferrits"].as_object_mut().unwrap().remove(field);
            assert!(!performance_failures(&current, &baseline, 5, 1.0).is_empty(), "missing {field}");
        }
        let mut current = baseline.clone();
        current["cases"]["core/map"]["bun"]["checksum"] = json!("checksum:41");
        assert!(!performance_failures(&current, &baseline, 5, 1.0).is_empty());
        current = baseline.clone();
        current["cases"] = json!({});
        assert!(!performance_failures(&current, &baseline, 5, 1.0).is_empty());
        assert!(!performance_failures(&baseline, &current, 5, 1.0).is_empty());
        current = baseline.clone();
        current["architecture"] = json!("aarch64");
        assert!(!performance_failures(&current, &baseline, 5, 1.0).is_empty());
        current = baseline.clone();
        current["affinity"] = Value::Null;
        assert!(!performance_failures(&current, &baseline, 5, 1.0).is_empty());
    }
}
