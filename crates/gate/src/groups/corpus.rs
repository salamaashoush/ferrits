//! Real-world corpus regression checks (`just corpus`).
//!
//! Runs `ferrits check --unchecked-index` on the pinned real-world projects
//! under `~/Workspace/vendor` (or `FERRITS_VENDOR_DIR`). Each entry holds a
//! strict error ceiling (0 for `upm`, `std-env`, and `hono-app`; ratcheted
//! down over time for `zod-mini`) so a fix in one project can never silently
//! regress another. Entries whose vendor clone is absent on the current
//! machine skip cleanly, matching `canvas` and `webgpu`.

use std::path::PathBuf;
use std::time::Duration;

use crate::ctx::Ctx;
use crate::proc::{Capture, Stdin, command};
use crate::sched::{Check, Outcome};

pub const GROUP: &str = "corpus";

struct Target {
    name: &'static str,
    rel_entry: &'static str,
    max_errors: usize,
}

const TARGETS: &[Target] = &[
    Target { name: "upm", rel_entry: "upm/src/upm.ts", max_errors: 0 },
    Target { name: "std-env", rel_entry: "std-env/src/index.ts", max_errors: 0 },
    Target { name: "hono-app", rel_entry: "hono-app/hello.ts", max_errors: 0 },
    Target { name: "zod-mini", rel_entry: "zod/packages/zod/src/v4/mini/index.ts", max_errors: 20 },
];

fn vendor_root() -> Option<PathBuf> {
    if let Ok(dir) = std::env::var("FERRITS_VENDOR_DIR") {
        let p = PathBuf::from(dir);
        if p.is_dir() {
            return Some(p);
        }
    }
    let home = std::env::var_os("HOME")?;
    let p = PathBuf::from(home).join("Workspace/vendor");
    p.is_dir().then_some(p)
}

pub fn checks(_ctx: &Ctx) -> Vec<Check> {
    TARGETS
        .iter()
        .map(|t| {
            let name = t.name;
            let rel = t.rel_entry;
            let max_errors = t.max_errors;
            Check::new(GROUP, name, move |ctx| check_target(ctx, rel, max_errors))
        })
        .collect()
}

fn check_target(ctx: &Ctx, rel_entry: &str, max_errors: usize) -> Outcome {
    let Some(root) = vendor_root() else {
        return Outcome::Skip("no ~/Workspace/vendor directory".into());
    };
    let entry = root.join(rel_entry);
    if !entry.is_file() {
        return Outcome::Skip(format!("missing {}", entry.display()));
    }
    let mut cmd = command(&ctx.ferrits);
    cmd.args(["check", "--unchecked-index"])
        .arg(&entry)
        .env("FERRITS_NO_INSTALL", "1");
    let out = ctx.run_for(&mut cmd, Stdin::Null, Capture::Merged, Duration::from_secs(120));
    let text = out.stdout_str();
    if out.timed_out {
        return Outcome::Fail("timed out after 120s".into());
    }
    if text.contains("panicked at") {
        let line = text
            .lines()
            .find(|l| l.contains("panicked at"))
            .unwrap_or("compiler panicked");
        return Outcome::Fail(line.to_string());
    }
    let errors: Vec<&str> = text.lines().filter(|l| l.contains(": error: ")).collect();
    if max_errors == 0 {
        if out.ok() && errors.is_empty() {
            return Outcome::Pass("0 errors".into());
        }
        let sample = errors.iter().take(6).copied().collect::<Vec<_>>().join("\n");
        let detail = if sample.is_empty() {
            text.lines().take(6).collect::<Vec<_>>().join("\n")
        } else {
            sample
        };
        return Outcome::Fail(format!(
            "regressed: {} error(s) (expected 0)\n{detail}",
            errors.len()
        ));
    }
    if errors.len() > max_errors {
        let sample = errors.iter().take(6).copied().collect::<Vec<_>>().join("\n");
        return Outcome::Fail(format!(
            "regressed: {} errors (ratchet ceiling is {max_errors})\n{sample}",
            errors.len()
        ));
    }
    Outcome::Pass(format!("{} errors (ceiling {max_errors})", errors.len()))
}
