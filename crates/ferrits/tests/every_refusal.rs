use std::process::Command;

fn check(track: bool) -> String {
    let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/every-refusal.ts");
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_ferrits"));
    cmd.arg("check").arg(fixture).env_remove("FERRITS_MAX_ERRORS").env_remove("FERRITS_TRACK_DIAGNOSTICS");
    if track {
        cmd.env("FERRITS_TRACK_DIAGNOSTICS", "1");
    }
    let output = cmd.output().unwrap();
    assert_eq!(output.status.code(), Some(1), "{}", String::from_utf8_lossy(&output.stderr));
    String::from_utf8(output.stderr).unwrap()
}

/// The builder used to stop at the first body it refused, so a program's
/// refusals came out one build at a time. Each of these is in a body or a
/// statement of its own: a declaration that ends its function, two statements
/// of one function, a method, a lambda, and two statements of the top level.
#[test]
fn the_builder_reports_every_refusal_in_one_run() {
    let said = check(false);
    let lines: Vec<&str> = said
        .lines()
        .filter_map(|l| l.split_once(": error: spreading").map(|(at, _)| at))
        .filter_map(|at| at.split("every-refusal.ts:").nth(1))
        .filter_map(|at| at.split(':').next())
        .collect();
    assert_eq!(lines, ["9", "14", "16", "22", "28", "33", "35"], "{said}");
}

#[test]
fn a_tracked_refusal_names_the_line_that_raised_it() {
    let said = check(true);
    let raised: Vec<&str> = said.lines().filter(|l| l.starts_with("  raised at ")).collect();
    assert_eq!(raised.len(), 7, "{said}");
    assert!(raised.iter().all(|l| l.contains("src/build/") && l.rsplit(':').next().is_some_and(|n| n.parse::<u32>().is_ok())), "{said}");
}
