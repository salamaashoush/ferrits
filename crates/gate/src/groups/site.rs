//! The site builds to static files with no warnings.
//!
//! It reads `site/src/data/ledger.json`, which the `ledger` group holds to
//! what the compiler answers, so this group's job is the build itself: that
//! every page renders, that no link into the ledger's shape has gone stale,
//! and that Astro says nothing on the way. A warning is a failure here
//! because the ones this build produces are all real: a page that could not
//! resolve, an asset that was not found, a collection that came back empty.
//!
//! It is in `check` because a warm build is under a second, which is cheaper
//! than the round trip of finding out in `ready`.

use std::time::Duration;

use crate::ctx::Ctx;
use crate::proc::{Capture, Stdin, command};
use crate::sched::{Check, Outcome};

pub const GROUP: &str = "site";

pub fn checks(ctx: &Ctx) -> Vec<Check> {
    if !ctx.root.join("site/package.json").exists() {
        return Vec::new();
    }
    vec![Check::new(GROUP, "the site builds to static files with no warnings", |ctx| build(ctx))]
}

fn build(ctx: &Ctx) -> Outcome {
    let site = ctx.root.join("site");
    // The site's dependencies are its own, and a checkout has none until this
    // runs once. Anything already installed makes it a no-op.
    if !site.join("node_modules").exists() {
        let mut cmd = command("bun");
        cmd.current_dir(&site).args(["install", "--frozen-lockfile"]);
        let out = ctx.run_for(&mut cmd, Stdin::Null, Capture::Merged, Duration::from_secs(600));
        if !out.ok() {
            return Outcome::Fail(format!("bun install: exit {}\n{}", out.shell_status(), tail(&out.stdout_str(), 8)));
        }
    }

    let mut cmd = command("bun");
    cmd.current_dir(&site).args(["run", "build"]);
    let out = ctx.run_for(&mut cmd, Stdin::Null, Capture::Merged, Duration::from_secs(600));
    let text = out.stdout_str();
    if out.timed_out {
        return Outcome::Fail(format!("timed out\n{}", tail(&text, 8)));
    }
    if !out.ok() {
        return Outcome::Fail(format!("exit {}\n{}", out.shell_status(), tail(&text, 12)));
    }
    let warned: Vec<&str> = text.lines().filter(|l| l.to_ascii_lowercase().contains("warn")).take(8).collect();
    if !warned.is_empty() {
        return Outcome::Fail(format!("the build warned:\n{}", warned.join("\n")));
    }
    let pages = text
        .lines()
        .find_map(|l| l.split_whitespace().zip(l.split_whitespace().skip(1)).find(|(_, b)| b.starts_with("page(s)")).map(|(a, _)| a.to_string()))
        .unwrap_or_else(|| "?".to_string());
    Outcome::Pass(format!("{pages} pages, no warnings"))
}

fn tail(text: &str, n: usize) -> String {
    let lines: Vec<&str> = text.lines().collect();
    lines[lines.len().saturating_sub(n)..].join("\n")
}
