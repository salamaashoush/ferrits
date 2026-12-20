//! Writing the ledger's counts into the roadmap that quotes them.
//!
//! `docs/roadmap.md` carries the numbers, and a number someone typed is a
//! number that goes stale the moment a member is built. So the generator
//! writes them: the document holds one fenced block introduced by the anchor
//! line below, everything between that block's fences is replaced, and the
//! prose around it is left alone. The sentences are someone's and the numbers
//! are the compiler's.

use std::fmt::Write as _;
use std::path::Path;

use super::report::{edition_totals, group_totals};
use super::verdicts::Verdict;
use super::{Ledger, WASM_TARGETS};

/// The line the document puts immediately before the block to rewrite.
pub const ANCHOR: &str = "<!-- ledger:counts -->";
const FENCE: &str = "```";

/// The text between the fences: totals per realm, then the editions, then
/// the node modules and the `ferrits:` modules one line each.
pub fn block(l: &Ledger) -> String {
    let mut s = String::new();
    let _ = writeln!(
        s,
        "compiler {}, surface from {}",
        l.compiler_version,
        l.engines.join(" and ")
    );
    s.push('\n');
    fn realm_title(r: &str) -> &str {
        match r {
            "ecmascript" => "ECMAScript",
            "web" => "Web APIs",
            "node" => "node modules and globals",
            "ferrits" => "ferrits: modules",
            other => other,
        }
    }
    let _ = writeln!(s, "{:<26} {:>6} {:>9} {:>11} {:>8} {:>10} {:>8} {:>6}", "", "built", "declared", "undeclared", "no-type", "no-module", "unclear", "all");
    for realm in ["ecmascript", "web", "node", "ferrits"] {
        let c = l.counts(Some(realm));
        let n = |v: Verdict| c.get(&v).copied().unwrap_or(0);
        let total: usize = c.values().sum();
        let _ = writeln!(
            s,
            "{:<26} {:>6} {:>9} {:>11} {:>8} {:>10} {:>8} {:>6}",
            realm_title(realm),
            n(Verdict::Built),
            n(Verdict::Declared),
            n(Verdict::Undeclared),
            n(Verdict::NoType),
            n(Verdict::NoModule),
            n(Verdict::Unclear),
            total
        );
    }
    s.push('\n');
    for triple in WASM_TARGETS {
        let (built, refused, failed) = l.target_counts(triple);
        let _ = writeln!(s, "{triple:<26} {built:>5} of {} built members compile, {refused} refused by name, {failed} failed", built + refused + failed);
    }
    s.push('\n');
    for (label, (built, total)) in edition_totals(l) {
        let _ = writeln!(s, "{label:<22} {built:>5} of {total} built");
    }
    s.push('\n');
    for (group, (built, total)) in group_totals(l, "node") {
        let _ = writeln!(s, "{group:<26} {built:>5} of {total} built");
    }
    s.push('\n');
    for (group, (built, total)) in group_totals(l, "ferrits") {
        let _ = writeln!(s, "{group:<26} {built:>5} of {total} built");
    }
    s.trim_end().to_string()
}

/// Rewrites the document's block. Answers whether it had one.
///
/// Line by line rather than by a regular expression: a non-greedy match
/// between two fences runs past its own closing fence where the block is
/// empty, and the first version of this deleted 117 lines of prose. The
/// closing fence is the next line that is one.
pub fn into(path: &Path, l: &Ledger) -> Result<bool, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("reading {}: {e}", path.display()))?;
    let mut lines: Vec<String> = text.split('\n').map(String::from).collect();
    let Some(at) = lines.iter().position(|l| l.trim() == ANCHOR) else { return Ok(false) };
    let opening = (at + 1..lines.len())
        .find(|&i| lines[i].trim() == FENCE)
        .ok_or_else(|| format!("{}: `{ANCHOR}` is there and no fenced block follows it", path.display()))?;
    let closing = (opening + 1..lines.len())
        .find(|&i| lines[i].trim() == FENCE)
        .ok_or_else(|| format!("{}: the block after `{ANCHOR}` is never closed", path.display()))?;
    let body: Vec<String> = block(l).split('\n').map(String::from).collect();
    lines.splice(opening + 1..closing, body);
    std::fs::write(path, lines.join("\n")).map_err(|e| format!("writing {}: {e}", path.display()))?;
    Ok(true)
}
