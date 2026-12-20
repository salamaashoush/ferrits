//! TypeScript's type checker, ported from the Go source
//! (`internal/checker/` in typescript-go) over oxc's syntax.
//!
//! It answers what `tsc` answers and holds nothing of the compiler: no
//! layouts, no runtime, no API table. `docs/design/checker.md` is why it is
//! a crate of its own and how it replaces `crates/ferrits/src/infer/`.
//!
//! Each file follows its Go counterpart closely enough that a rule can be
//! found in both by name: `binder.rs` the symbols `binder.go` makes,
//! `types.rs` `types.go`, `checker.rs` the constructors in `checker.go`,
//! `declared.rs` `getTypeFromTypeNode` and the declared types, `members.rs`
//! `resolveStructuredTypeMembers` and `getTypeOfSymbol`, `instantiate.rs`
//! `instantiateType`, `relater.rs` `relater.go`, `print.rs` `typeToString`.

mod accessibility;
mod arrays;
mod awaited;
mod binder;
mod call;
mod chain;
mod check;
mod checker;
mod conditional;
mod contextual;
mod declared;
mod destructuring;
mod enums;
mod expr;
mod facts;
mod flow;
mod flow_binder;
mod flags;
mod inference;
mod jsnum;
mod generic;
mod instantiate;
mod iteration;
mod libs;
mod mapped;
mod mapper;
pub mod nodes;
mod members;
mod object_literal;
mod ops;
mod print;
mod properties;
mod query;
mod relater;
mod reuse;
mod view;
mod signatures;
mod symbol;
mod template;
mod this_type;
mod types;
mod union_signatures;
mod widening;

pub use binder::SourceFile;
pub use libs::{closure as lib_closure, default_libs, lib, parse_libs, parse_node_types};
pub use checker::{Checker, Diagnostic, Options};
pub use relater::Relation;
pub use symbol::{Decl, FileId, Symbol, SymbolFlags, SymbolId};
pub use types::{ObjectFlags, TypeFlags, TypeId};
pub use view::{ObjectView, PredicateView, PropertyView, SignatureView, TupleElement, TypeView};

#[cfg(test)]
mod tests;
