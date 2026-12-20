//! The ledger's two documents: the markdown a person reads in the repository
//! and the JSON the site renders. Separate from the measuring so that changing
//! what the documents say is not a change to what they measure.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use super::editions::edition_label;
use super::verdicts::Verdict;
use super::{Ledger, Row, TargetVerdict, WASM_TARGETS};

/// The rows as JSON, sorted and stable, with the provenance the page prints:
/// the compiler's version and the engines the surface was enumerated from.
/// No timestamp and no commit, so two runs against one compiler write the
/// same bytes.
pub fn json(l: &Ledger) -> String {
    let mut realms = serde_json::Map::new();
    for realm in ["ecmascript", "web", "node", "ferrits"] {
        let counts = l.counts(Some(realm));
        realms.insert(realm.to_string(), counts_json(&counts));
    }
    let rows: Vec<serde_json::Value> = l
        .rows
        .iter()
        .map(|r| {
            let mut o = serde_json::Map::new();
            o.insert("realm".into(), r.realm.into());
            o.insert("group".into(), r.group.as_str().into());
            o.insert("surface".into(), r.surface.as_str().into());
            o.insert("name".into(), r.name.as_str().into());
            o.insert("kind".into(), r.kind.as_str().into());
            o.insert("verdict".into(), r.verdict.word().into());
            if !r.reason.is_empty() {
                o.insert("reason".into(), r.reason.as_str().into());
            }
            if let Some(e) = r.edition {
                o.insert("edition".into(), e.into());
            }
            if let Some(p) = r.proposal {
                o.insert("proposal".into(), p.into());
            }
            if !r.engines.is_empty() {
                o.insert("engines".into(), r.engines.iter().map(|e| serde_json::Value::from(e.as_str())).collect());
            }
            o.insert("source".into(), r.source.into());
            if !r.targets.is_empty() {
                let mut t = serde_json::Map::new();
                for (triple, v) in &r.targets {
                    let text = match v {
                        TargetVerdict::Built => "built".to_string(),
                        TargetVerdict::Refused(why) => format!("refused: {why}"),
                        TargetVerdict::Failed(why) => format!("failed: {why}"),
                    };
                    t.insert((*triple).to_string(), text.into());
                }
                o.insert("targets".into(), serde_json::Value::Object(t));
            }
            serde_json::Value::Object(o)
        })
        .collect();

    let mut editions = serde_json::Map::new();
    for (label, (built, total)) in edition_totals(l) {
        editions.insert(label, serde_json::json!({ "built": built, "total": total }));
    }
    let mut targets = serde_json::Map::new();
    for triple in WASM_TARGETS {
        let (built, refused, failed) = l.target_counts(triple);
        targets.insert(
            triple.to_string(),
            serde_json::json!({ "built": built, "refused": refused, "failed": failed, "probed": built + refused + failed }),
        );
    }

    let doc = serde_json::json!({
        "schema": 2,
        "compiler": { "version": l.compiler_version },
        "engines": l.engines,
        "verdicts": Verdict::ALL.iter().map(|v| serde_json::json!({ "word": v.word(), "label": v.label() })).collect::<Vec<_>>(),
        "counts": { "all": counts_json(&l.counts(None)), "realms": realms, "editions": editions, "targets": targets },
        "rows": rows,
    });
    let mut s = serde_json::to_string_pretty(&doc).unwrap_or_default();
    s.push('\n');
    s
}

fn counts_json(c: &BTreeMap<Verdict, usize>) -> serde_json::Value {
    let mut o = serde_json::Map::new();
    let mut total = 0usize;
    for v in Verdict::ALL {
        let n = c.get(&v).copied().unwrap_or(0);
        total += n;
        o.insert(v.word().to_string(), n.into());
    }
    o.insert("total".into(), total.into());
    serde_json::Value::Object(o)
}

/// Built and total per edition, for the ECMAScript realm. Members no
/// proposal names are `ES2025 and earlier`.
pub fn edition_totals(l: &Ledger) -> BTreeMap<String, (usize, usize)> {
    let mut out: BTreeMap<String, (usize, usize)> = BTreeMap::new();
    for r in l.rows.iter().filter(|r| r.realm == "ecmascript") {
        let e = out.entry(edition_label(r.edition)).or_insert((0, 0));
        e.1 += 1;
        if r.verdict == Verdict::Built {
            e.0 += 1;
        }
    }
    out
}

/// Built and total per group within a realm.
pub fn group_totals<'a>(l: &'a Ledger, realm: &str) -> BTreeMap<&'a str, (usize, usize)> {
    let mut out: BTreeMap<&str, (usize, usize)> = BTreeMap::new();
    for r in l.rows.iter().filter(|r| r.realm == realm) {
        let e = out.entry(r.group.as_str()).or_insert((0, 0));
        e.1 += 1;
        if r.verdict == Verdict::Built {
            e.0 += 1;
        }
    }
    out
}

pub fn markdown(l: &Ledger) -> String {
    let mut s = String::new();
    let w = |s: &mut String, line: &str| {
        s.push_str(line);
        s.push('\n');
    };
    w(&mut s, "# The surface, as this compiler answers for it");
    w(&mut s, "");
    w(&mut s, "Generated by `just ledger`, which is `cargo gate ledger`. Do not edit by hand.");
    w(&mut s, "");
    let _ = writeln!(
        s,
        "Compiler `{}`. The ECMAScript surface is enumerated from {} and unioned, because no one engine is the standard; node's surface is enumerated from node alone.",
        l.compiler_version,
        l.engines.join(" and ")
    );
    w(&mut s, "");
    w(&mut s, "Every member is probed by compiling a program that reaches it, so what is");
    w(&mut s, "counted is what the compiler does rather than what the API table says. The");
    w(&mut s, "`ferrits:` namespace is the exception: node has no oracle for it, so its rows");
    w(&mut s, "are read off the table and the packages under `lib/@ferrits/`.");
    w(&mut s, "");
    let all = l.counts(None);
    for v in Verdict::ALL {
        let _ = writeln!(s, "- **{}** {}", all.get(&v).copied().unwrap_or(0), v.label());
    }
    let _ = writeln!(s, "- {} members in all", l.rows.len());
    w(&mut s, "");
    w(&mut s, "Every bucket but the first is a compile error naming the member, so the");
    w(&mut s, "contract holds across the whole surface: nothing here is silently absent.");
    w(&mut s, "What no probe can see is a member this compiler accepts and gets wrong,");
    w(&mut s, "which is the `conformance` group's question.");
    w(&mut s, "");
    targets_section(&mut s, l);

    // ECMAScript, by edition and proposal.
    w(&mut s, "## ECMAScript");
    w(&mut s, "");
    let mut by_edition: BTreeMap<String, Vec<&Row>> = BTreeMap::new();
    for r in l.rows.iter().filter(|r| r.realm == "ecmascript") {
        by_edition.entry(edition_label(r.edition)).or_default().push(r);
    }
    for (label, rows) in &by_edition {
        let built = rows.iter().filter(|r| r.verdict == Verdict::Built).count();
        let _ = writeln!(s, "### {label}: {built} of {} built", rows.len());
        w(&mut s, "");
        if label == "ES2025 and earlier" {
            // Tallied per intrinsic rather than listed: the members are many
            // and the answer is nearly all one word.
            let mut groups: BTreeMap<&str, Vec<&Row>> = BTreeMap::new();
            for r in rows {
                groups.entry(r.group.as_str()).or_default().push(r);
            }
            for (g, rs) in groups {
                line_for_group(&mut s, g, &rs);
            }
        } else {
            let mut props: BTreeMap<&str, Vec<&Row>> = BTreeMap::new();
            for r in rows {
                props.entry(r.proposal.unwrap_or("")).or_default().push(r);
            }
            for (p, rs) in props {
                let done = rs.iter().filter(|r| r.verdict == Verdict::Built).count();
                let _ = writeln!(s, "**{p}**, {done} of {}.", rs.len());
                if rs.len() > 12 {
                    let tally = tally(&rs);
                    w(&mut s, &tally);
                    for r in rs.iter().filter(|r| r.verdict != Verdict::Built) {
                        row_line(&mut s, r);
                    }
                } else {
                    for r in &rs {
                        row_line(&mut s, r);
                    }
                }
                w(&mut s, "");
            }
        }
        w(&mut s, "");
    }

    for (realm, title) in [("web", "Web APIs"), ("node", "Node"), ("ferrits", "ferrits:")] {
        let _ = writeln!(s, "## {title}");
        w(&mut s, "");
        let mut groups: BTreeMap<&str, Vec<&Row>> = BTreeMap::new();
        for r in l.rows.iter().filter(|r| r.realm == realm) {
            groups.entry(r.group.as_str()).or_default().push(r);
        }
        for (g, rs) in groups {
            line_for_group(&mut s, g, &rs);
        }
        w(&mut s, "");
    }
    s
}

/// The WebAssembly axis: every probed member the native build has, checked
/// again under each target, with what each target refuses tallied by the
/// group it refuses and any member it neither builds nor refuses by name
/// listed, since that is a bug.
fn targets_section(s: &mut String, l: &Ledger) {
    let _ = writeln!(s, "## Under the WebAssembly targets");
    s.push('\n');
    s.push_str("Every probed member the native build has is checked again under each\n");
    s.push_str("target, with the same probe: `ferrits check --target <triple>`, which reads\n");
    s.push_str("off the module what the target's runtime leaves out and refuses it by the\n");
    s.push_str("surface's name. The `ferrits:` realm is the table's word and is not on this\n");
    s.push_str("axis; `ferrits:raylib` and `ferrits:tui` are refused under every target,\n");
    s.push_str("`ferrits:parallel` except the threaded one, and `ferrits:sql` on preview 1.\n");
    s.push('\n');
    for triple in WASM_TARGETS {
        let (built, refused, failed) = l.target_counts(triple);
        let probed = built + refused + failed;
        if probed == 0 {
            continue;
        }
        let _ = writeln!(s, "### `{triple}`: {built} of {probed} built members compile, {refused} refused by name");
        s.push('\n');
        // Refusals by group, one reason each: a unit's absence refuses a
        // whole surface with one sentence.
        let mut groups: BTreeMap<(&str, &str), (usize, &str)> = BTreeMap::new();
        for r in &l.rows {
            if let Some(TargetVerdict::Refused(why)) = r.targets.get(triple) {
                let e = groups.entry((r.realm, r.group.as_str())).or_insert((0, why.as_str()));
                e.0 += 1;
            }
        }
        for ((_, group), (n, why)) in &groups {
            let _ = writeln!(s, "- `{group}`, {n}: {why}");
        }
        let failures: Vec<&Row> = l.rows.iter().filter(|r| matches!(r.targets.get(triple), Some(TargetVerdict::Failed(_)))).collect();
        if !failures.is_empty() {
            s.push('\n');
            let _ = writeln!(s, "{failed} neither built nor refused by name, which is a bug each:");
            for r in failures {
                if let Some(TargetVerdict::Failed(why)) = r.targets.get(triple) {
                    let _ = writeln!(s, "- `{}.{}`: {why}", r.surface, r.name);
                }
            }
        }
        s.push('\n');
    }
}

fn line_for_group(s: &mut String, group: &str, rows: &[&Row]) {
    let built = rows.iter().filter(|r| r.verdict == Verdict::Built).count();
    let _ = writeln!(s, "### `{group}`: {built} of {} built", rows.len());
    s.push('\n');
    // One reason for the whole group is said once.
    let reasons: std::collections::BTreeSet<&str> = rows.iter().map(|r| r.reason.as_str()).collect();
    let not_built = rows.iter().filter(|r| r.verdict != Verdict::Built).count();
    if not_built == rows.len() && reasons.len() == 1 {
        let _ = writeln!(s, "{} members, one reason: {}\n", rows.len(), reasons.iter().next().unwrap_or(&""));
        return;
    }
    for r in rows.iter().filter(|r| r.verdict != Verdict::Built) {
        row_line(s, r);
    }
    s.push('\n');
}

fn row_line(s: &mut String, r: &Row) {
    let name = if r.surface.is_empty() || r.surface == "globals" || r.surface == "(syntax)" || r.group == r.surface {
        format!("`{}`", if r.name.is_empty() { "(the module itself, called)" } else { &r.name })
    } else {
        format!("`{}.{}`", r.surface, r.name)
    };
    if r.reason.is_empty() {
        let _ = writeln!(s, "- {name} {}", r.verdict.word());
    } else {
        let _ = writeln!(s, "- {name} {}: {}", r.verdict.word(), r.reason);
    }
}

fn tally(rows: &[&Row]) -> String {
    let mut c: BTreeMap<Verdict, usize> = BTreeMap::new();
    for r in rows {
        *c.entry(r.verdict).or_insert(0) += 1;
    }
    let mut parts: Vec<String> = c.iter().map(|(v, n)| format!("{n} {}", v.word())).collect();
    parts.sort();
    parts.join(", ") + "."
}
