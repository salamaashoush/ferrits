//! Optional chains as `tsc` types them: each access in `a?.b.c` is checked
//! against `a` with its nullish part removed, and carries `optionalType`, a
//! second `undefined`, until the outermost one turns it into the
//! `undefined` the whole chain may be.
//!
//! oxc wraps a chain in a `ChainExpression` and marks each `?.` with
//! `optional`; `tsc`'s `NodeFlagsOptionalChain` is every access from the
//! first `?.` up, which is what `is_optional_chain` computes from the two.

use oxc_ast::ast::*;
use oxc_syntax::node::NodeId;

use crate::checker::Checker;
use crate::symbol::FileId;
use crate::types::*;

impl<'a> Checker<'a> {
    /// `isOptionalChain`.
    pub(crate) fn is_optional_chain(&self, f: FileId, node: NodeId) -> bool {
        self.chain_object(f, node).is_some() && self.is_optional_chain_node(f, node)
    }

    /// `isOptionalChainRoot`: the access written with `?.`.
    fn is_optional_chain_root(&self, f: FileId, node: NodeId) -> bool {
        self.is_chain_root(f, node) && self.is_optional_chain(f, node)
    }

    /// `isOutermostOptionalChain`.
    fn is_outermost_optional_chain(&self, f: FileId, node: NodeId) -> bool {
        let parent = self.sem(f).nodes().parent_id(node);
        !self.is_optional_chain(f, parent) || self.is_optional_chain_root(f, parent) || self.chain_object(f, parent) != Some(node)
    }

    /// `getOptionalExpressionType`: what a chain continues from.
    pub(crate) fn get_optional_expression_type(&mut self, t: TypeId, f: FileId, expr: NodeId) -> TypeId {
        if self.is_expression_of_optional_chain_root(f, expr) {
            return self.get_non_nullable_type(t);
        }
        if self.is_optional_chain(f, expr) {
            return self.remove_optional_type_marker(t);
        }
        t
    }

    /// `propagateOptionalTypeMarker`.
    fn propagate_optional_type_marker(&mut self, t: TypeId, f: FileId, node: NodeId, was_optional: bool) -> TypeId {
        if !was_optional {
            return t;
        }
        if self.is_outermost_optional_chain(f, node) { self.get_optional_type(t) } else { self.add_optional_type_marker(t) }
    }

    pub(crate) fn remove_optional_type_marker(&mut self, t: TypeId) -> TypeId {
        let marker = self.optional_type;
        self.filter_type(t, |_, x| x != marker)
    }

    fn add_optional_type_marker(&mut self, t: TypeId) -> TypeId {
        self.get_union_type(&[t, self.optional_type])
    }

    /// `checkPropertyAccessChain` and its element and private siblings.
    pub(crate) fn check_member_chain(&mut self, f: FileId, object: &'a Expression<'a>, node: NodeId, access: ChainAccess<'a>) -> TypeId {
        let left = self.check_expression(f, object);
        let non_optional = self.get_optional_expression_type(left, f, object.node_id());
        let present = self.check_non_null_type(non_optional);
        let t = match access {
            ChainAccess::Property(name, name_node) => {
                let t = self.check_property_access(f, present, &name, node, false);
                self.record(f, name_node, t);
                t
            }
            ChainAccess::Element(index) => {
                let i = self.check_expression(f, index);
                self.check_element_access(f, present, i, node, false)
            }
        };
        self.propagate_optional_type_marker(t, f, node, non_optional != left)
    }

    /// `checkNonNullChain`.
    pub(crate) fn check_non_null_chain(&mut self, f: FileId, n: &'a TSNonNullExpression<'a>) -> TypeId {
        let left = self.check_expression(f, &n.expression);
        let non_optional = self.get_optional_expression_type(left, f, n.expression.node_id());
        let t = self.get_non_nullable_type(non_optional);
        self.propagate_optional_type_marker(t, f, n.node_id(), non_optional != left)
    }

    /// What a call in a chain returns: its signature's return type with the
    /// marker, or `undefined` at the outermost call (`getOptionalCallSignature`
    /// flags read back by `getReturnTypeOfSignature`).
    pub(crate) fn chain_call_return_type(&mut self, f: FileId, c: &'a CallExpression<'a>, t: TypeId) -> TypeId {
        if !self.is_optional_chain(f, c.node_id()) {
            return t;
        }
        let callee = self.check_expression(f, &c.callee);
        let non_optional = self.get_optional_expression_type(callee, f, c.callee.node_id());
        if non_optional == callee {
            return t;
        }
        if self.is_outermost_optional_chain(f, c.node_id()) { self.get_optional_type(t) } else { self.add_optional_type_marker(t) }
    }
}

/// The accesses a chain checks the same way.
pub(crate) enum ChainAccess<'a> {
    Property(String, NodeId),
    Element(&'a Expression<'a>),
}
