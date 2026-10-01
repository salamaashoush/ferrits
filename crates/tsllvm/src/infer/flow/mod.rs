//! The control flow graph narrowing is read off, built the way `tsc`'s binder
//! builds it.
//!
//! Every function body, and every file's top level, is a graph of flow nodes:
//! a label where paths join, a loop label where a back edge arrives, an
//! assignment, a condition known true or false, a switch clause, a call that
//! may assert. Every reference is tagged with the node current where it is
//! read, and what a reference holds there is answered by walking the graph
//! backwards from that node. `internal/binder/binder.go` in the TypeScript Go
//! source is the reference, and the names here are its names.

mod bind;
mod facts;
mod join;
mod narrow;
mod query;
mod refs;

pub(in crate::infer) use facts::FileFacts;
pub(in crate::infer) use query::{Flowed, LastWrite, Settled};
pub(in crate::infer) use refs::Refs;

use oxc_ast::ast::*;
use oxc_syntax::node::NodeId;

use rustc_hash::FxHashMap as HashMap;

pub use bind::bind;

pub type FlowId = u32;

/// A label's answer for one reference: the file, the scope node types were
/// read under, the label, the reference and its declared type hashed.
pub type LabelKey = (u32, u32, FlowId, u32, u64);

/// The node every path that cannot be taken ends at.
pub const UNREACHABLE: FlowId = 0;

pub enum Flow<'a> {
    Unreachable,
    /// The start of a function's body, or of a file's top level (`None`).
    Start(Option<NodeId>),
    /// Where paths join.
    Branch(Vec<FlowId>),
    /// Where a loop's back edges join the path into it.
    Loop(Vec<FlowId>),
    Assign { target: Target<'a>, source: Source<'a>, prev: FlowId },
    /// A test, known to have answered `positive`. `optional` says the test
    /// is the base of a `?.` or the left of a `??`, which proves the value
    /// present rather than truthy.
    Cond { test: &'a Expression<'a>, positive: bool, optional: bool, prev: FlowId },
    /// The left of a logical assignment, tested before the store: present
    /// (`??=`) or truthy (`||=`, `&&=`) when `positive`.
    Tested { target: Target<'a>, positive: bool, optional: bool, prev: FlowId },
    /// Clauses `start..end` of a switch were taken; `0..0` is the implicit
    /// `default` of a switch that writes none.
    Switch { stmt: &'a SwitchStatement<'a>, start: usize, end: usize, prev: FlowId },
    /// A call statement through a dotted name, which may be an assertion.
    Call { call: &'a CallExpression<'a>, prev: FlowId },
    /// Past a `finally`: `target`'s antecedents are `antecedents` while the
    /// walk passes through `prev`.
    Reduce { target: FlowId, antecedents: Vec<FlowId>, prev: FlowId },
}

/// What an assignment writes.
#[derive(Clone, Copy)]
pub enum Target<'a> {
    /// `x = ...`, `x++`, `({ x } = ...)`.
    Name(&'a IdentifierReference<'a>),
    /// `let x = ...`, a binding of a destructuring declaration, a loop's
    /// binding.
    Binding(&'a BindingIdentifier<'a>),
    /// `o.k = ...`, `o[k] = ...`, `o.#k = ...`.
    Member(&'a MemberExpression<'a>),
}

/// What an assignment stores.
#[derive(Clone, Copy)]
pub enum Source<'a> {
    /// The whole of a value the program wrote.
    Value(&'a Expression<'a>),
    /// A compound assignment, an update or a logical assignment: what is
    /// stored is computed from what was there.
    Computed,
    /// A part of a destructured value, or an element a loop takes.
    Part,
    /// `delete o.k`, which leaves `undefined`.
    Deleted,
}

#[derive(Default)]
pub struct Graph<'a> {
    pub nodes: Vec<Flow<'a>>,
    /// The node current where each reference is read: an identifier, `this`,
    /// `super`, a member expression, by the reference's own node id.
    pub at: HashMap<NodeId, FlowId>,
    /// The node current where each function was created, which a `const`
    /// it captures is narrowed at.
    pub created: HashMap<NodeId, FlowId>,
    /// The node current at the end of each function body that can reach its
    /// end.
    pub ends: HashMap<NodeId, FlowId>,
    /// The function declarations, made where their block starts and so
    /// before any assignment in it.
    pub hoisted: rustc_hash::FxHashSet<NodeId>,
    /// Each `const` whose initialiser is a test, by the file's own symbol:
    /// a test naming one reads what the initialiser reads.
    pub aliases: HashMap<oxc_syntax::symbol::SymbolId, &'a Expression<'a>>,
}

impl<'a> Graph<'a> {
    pub fn node(&self, f: FlowId) -> &Flow<'a> {
        &self.nodes[f as usize]
    }

    pub fn flow_at(&self, reference: NodeId) -> Option<FlowId> {
        self.at.get(&reference).copied()
    }
}
