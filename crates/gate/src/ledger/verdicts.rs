//! Reading the compiler's answer to a probe.
//!
//! Six verdicts, and the boundaries between them are what the ledger is for.
//!
//! - `Built`: the probe compiled.
//! - `Declared`: the API table names it and has not built it, which is
//!   `Lower::Todo` or `Lower::Refused`, the second carrying its reason.
//! - `Undeclared`: refused, and not in the table at all: the compiler answers
//!   `has no method` or `is not supported` rather than a sentence somebody
//!   wrote for it.
//! - `NoType`: the type it lives on does not exist here, so the member could
//!   not be reached to ask about. `Temporal.Duration.prototype.hours` is not
//!   an undeclared member, it is an absent type, and counting it as the first
//!   puts two hundred entries in the wrong column.
//! - `NoModule`: the node module it lives on is not implemented here, which
//!   is `NoType` one level up and answers for every member of the module.
//! - `Unclear`: the checker knows the member and no probe could call it.
//!
//! The contract says an unsupported construct is a compile error naming it,
//! and every verdict but `Built` is such an error, so the contract holds across
//! the whole surface. What separates `Declared` from `Undeclared` is not
//! whether a program is told but whether anyone decided: a `Todo` carries a
//! promise and a line in `crates/ferrits/src/api/`, and `is not supported` is
//! the compiler answering from the absence of one.
//!
//! What no probe can see is a member the compiler accepts and implements
//! wrongly. That is the `conformance` group's question.

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub enum Verdict {
    Built,
    Declared,
    Unclear,
    NoType,
    NoModule,
    Undeclared,
}

impl Verdict {
    pub const ALL: [Verdict; 6] =
        [Verdict::Built, Verdict::Declared, Verdict::Undeclared, Verdict::NoType, Verdict::NoModule, Verdict::Unclear];

    /// The word the ledger and the site use for it.
    pub fn word(self) -> &'static str {
        match self {
            Verdict::Built => "built",
            Verdict::Declared => "declared",
            Verdict::Undeclared => "undeclared",
            Verdict::NoType => "no-type",
            Verdict::NoModule => "no-module",
            Verdict::Unclear => "unclear",
        }
    }

    /// The sentence the counts table writes beside the number.
    pub fn label(self) -> &'static str {
        match self {
            Verdict::Built => "built",
            Verdict::Declared => "declared and refused by name",
            Verdict::Undeclared => "refused, and not in the API table at all",
            Verdict::NoType => "on a type that does not exist here",
            Verdict::NoModule => "on a module this compiler does not implement",
            Verdict::Unclear => "known to the checker, no probe could call them",
        }
    }

    /// The more informative of two verdicts. `Declared` beats `Undeclared`:
    /// one probe reaching the table's own refusal proves the member is
    /// declared, whatever the others made of their arguments.
    pub fn better(a: Option<Verdict>, b: Verdict) -> Verdict {
        match a {
            None => b,
            Some(a) if a <= b => a,
            Some(_) => b,
        }
    }
}

// The compiler's own words for a member it declares and has not built.
const DECLARED: &[&str] =
    &["is declared and not built", "is declared but not implemented yet", "is declared and not implemented"];

// ...and for one it has never heard of, which is the compiler answering from
// the absence of a line rather than from one somebody wrote.
const UNDECLARED: &[&str] = &[
    "has no method",
    "has no property",
    "has no member",
    "has no static",
    "is not supported",
    "are not supported",
    "is not a member of",
    "is not exported by",
    "is not a class",
];

// ...and for a type that does not exist here at all, which is a different
// question from whether one of its members does.
const NO_TYPE: &[&str] = &["is a type here rather than a value", "is not defined", "unknown class"];

// ...and for a node module this compiler has no table for.
const NO_MODULE: &[&str] = &["is not one of the node modules this compiler implements"];

/// The first `error:` line's message, or the empty string.
pub fn first_error(text: &str) -> String {
    text.lines()
        .find(|l| l.contains("error: "))
        .and_then(|l| l.split("error: ").last())
        .map(|s| s.trim().to_string())
        .unwrap_or_default()
}

/// What the compiler's answer means.
///
/// The first error only. A probe that fails early goes on to report what the
/// failure left behind (`new SuppressedError` is an unknown class, and the two
/// reads after it are then properties of nothing), and scanning the whole
/// output picks up whichever pattern matched first rather than the reason.
pub fn classify(text: &str) -> Verdict {
    let first = first_error(text);
    let text = if first.is_empty() { text } else { first.as_str() };
    if DECLARED.iter().any(|d| text.contains(d)) {
        return Verdict::Declared;
    }
    if UNDECLARED.iter().any(|d| text.contains(d)) {
        return Verdict::Undeclared;
    }
    if NO_MODULE.iter().any(|d| text.contains(d)) {
        return Verdict::NoModule;
    }
    if NO_TYPE.iter().any(|d| text.contains(d)) {
        return Verdict::NoType;
    }
    Verdict::Unclear
}

/// Whether a run-time throw carries the compiler's own refusal sentence,
/// which is how a `lib/` module reports a decision.
pub fn is_declared_throw(text: &str) -> Option<String> {
    text.lines().find(|l| DECLARED.iter().any(|d| l.contains(d))).map(|l| {
        let l = l.trim();
        l.strip_prefix("Error: ").unwrap_or(l).to_string()
    })
}
