//! The type this checker gave each expression, in terms coarse enough to hold
//! against `tsc`'s.
//!
//! What `tsc` calls a type and what this checker calls one are not the same
//! kind of thing: `Shape(3)` is a layout, and `{ a: string }` there is a graph
//! node nothing lays out. What both can say is which of JavaScript's kinds of
//! value a slot may hold, and whether `null` and `undefined` are among them,
//! which is the question narrowing, contextual typing and inference all
//! answer first. `cargo gate tsdiff` asks it of both at every read.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use oxc_ast::ast::*;
use oxc_ast_visit::Visit;
use oxc_span::GetSpan;

use super::Analysis;
use crate::loader::{FileId, Graph};
use crate::ty::Ty;

pub struct Site {
    pub file: FileId,
    pub start: u32,
    pub end: u32,
    /// `None` where the checker recorded nothing, or recorded its recovery
    /// type, so there is no answer to compare.
    pub kinds: Option<BTreeSet<&'static str>>,
    pub shown: String,
}

/// A site in the terms `tsc` reports one in: the file's path and offsets in
/// UTF-16 units.
pub struct Typed {
    pub path: PathBuf,
    pub start: u32,
    pub end: u32,
    pub kinds: Option<BTreeSet<&'static str>>,
    pub shown: String,
}

/// Loads and types the program at `entry`, reading on past its errors, and
/// answers every site with how many errors the checker reported.
pub fn program(entry: &Path) -> Result<(Vec<Typed>, usize), String> {
    let alloc = oxc_allocator::Allocator::default();
    let opts = crate::options::Options { read_only: true, ..crate::options::Options::default() };
    let (graph, load_errors) = crate::loader::load(entry, &alloc, &opts);
    if let Some(e) = load_errors.first() {
        return Err(e.msg.clone());
    }
    let opts = super::Options { target: graph.compilation.target.layout, ..super::Options::default() };
    let (a, errors) = super::probe(&graph, opts);
    let mut out = Vec::new();
    let mut units: Vec<Option<Vec<u32>>> = vec![None; graph.units.len()];
    for site in sites(&graph, &a) {
        let unit = graph.unit(site.file);
        let starts = units[site.file as usize].get_or_insert_with(|| utf16_offsets(unit.source));
        let at = |byte: u32| starts.get(byte as usize).copied().unwrap_or(0);
        out.push(Typed {
            path: unit.path.clone(),
            start: at(site.start),
            end: at(site.end),
            kinds: site.kinds,
            shown: site.shown,
        });
    }
    Ok((out, errors.len()))
}

/// The UTF-16 offset of every byte offset in `s`, one past the end included.
fn utf16_offsets(s: &str) -> Vec<u32> {
    let mut out = vec![0; s.len() + 1];
    let mut n = 0u32;
    for (i, c) in s.char_indices() {
        for b in 0..c.len_utf8() {
            out[i + b] = n;
        }
        n += c.len_utf16() as u32;
    }
    out[s.len()] = n;
    out
}

/// Every identifier read and every `a.b` in a file the program compiles.
pub fn sites(graph: &Graph<'_>, a: &Analysis) -> Vec<Site> {
    let mut out = Vec::new();
    for (file, unit) in graph.units.iter().enumerate() {
        if unit.declaration {
            continue;
        }
        let mut walk = Walk { a, file: file as FileId, out: &mut out };
        walk.visit_program(unit.program);
    }
    out
}

struct Walk<'s> {
    a: &'s Analysis,
    file: FileId,
    out: &'s mut Vec<Site>,
}

impl Walk<'_> {
    fn record(&mut self, e: &Expression<'_>) {
        let span = e.span();
        let ty = self.a.ty.get(&e.node_id());
        self.out.push(Site {
            file: self.file,
            start: span.start,
            end: span.end,
            kinds: ty.and_then(|t| kinds(self.a, t)),
            shown: ty.map(|t| self.a.show(t).to_string()).unwrap_or_default(),
        });
    }
}

impl<'b> Visit<'b> for Walk<'_> {
    fn visit_expression(&mut self, e: &Expression<'b>) {
        if matches!(e, Expression::Identifier(_) | Expression::StaticMemberExpression(_)) {
            self.record(e);
        }
        oxc_ast_visit::walk::walk_expression(self, e);
    }

    // A callee is resolved to what it calls rather than typed as a value, so
    // there is nothing recorded at it to compare; what it is read off still is.
    fn visit_call_expression(&mut self, c: &CallExpression<'b>) {
        self.visit_callee(&c.callee);
        for a in &c.arguments {
            self.visit_argument(a);
        }
    }

    fn visit_new_expression(&mut self, n: &NewExpression<'b>) {
        self.visit_callee(&n.callee);
        for a in &n.arguments {
            self.visit_argument(a);
        }
    }
}

impl Walk<'_> {
    fn visit_callee(&mut self, callee: &Expression<'_>) {
        match callee.without_parentheses() {
            Expression::Identifier(_) => {}
            Expression::StaticMemberExpression(m) => self.visit_expression(&m.object),
            other => self.visit_expression(other),
        }
    }
}

/// The kinds of value a type admits, or `None` for a type that says nothing.
pub fn kinds(a: &Analysis, t: &Ty) -> Option<BTreeSet<&'static str>> {
    let mut out = BTreeSet::new();
    add(a, t, &mut out, 0).then_some(out)
}

fn add(a: &Analysis, t: &Ty, out: &mut BTreeSet<&'static str>, depth: u32) -> bool {
    if depth > 16 {
        return false;
    }
    match t {
        Ty::Error => return false,
        Ty::Never => {}
        Ty::Num | Ty::NumSet(_) => {
            out.insert("number");
        }
        Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) => {
            out.insert("string");
        }
        Ty::Bool | Ty::BoolLit(_) => {
            out.insert("boolean");
        }
        Ty::BigInt => {
            out.insert("bigint");
        }
        Ty::Symbol | Ty::UniqueSym(_) => {
            out.insert("symbol");
        }
        Ty::Null => {
            out.insert("null");
        }
        Ty::Undef | Ty::Void => {
            out.insert("undefined");
        }
        Ty::Unknown => {
            out.insert("unknown");
        }
        Ty::Any => {
            out.insert("any");
        }
        Ty::Opt(inner, n) => {
            if n.null {
                out.insert("null");
            }
            if n.undef {
                out.insert("undefined");
            }
            return add(a, inner, out, depth + 1);
        }
        Ty::Sum(i) => {
            let Some(s) = a.sums.get(*i as usize) else { return false };
            for m in &s.members {
                if !add(a, m, out, depth + 1) {
                    return false;
                }
            }
        }
        Ty::Indexed { value, .. } => return add(a, value, out, depth + 1),
        _ => {
            out.insert("object");
        }
    }
    true
}
