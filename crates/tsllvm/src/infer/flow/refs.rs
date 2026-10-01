//! What a reference is, for the purpose of asking what it holds: an access
//! path from a binding, `this` or a global through property names and
//! literal keys, interned once and compared as an integer.
//!
//! `tsc` compares references structurally each time (`isMatchingReference`).
//! Here the path is spelled once per node by `path_key` and interned, and
//! every later question about it is a comparison of two ids. Each id knows
//! its parent, `a.b` for `a.b.c`, so "is this store to something the
//! reference is read through" is a walk up a short chain of integers.

use std::rc::Rc;

use oxc_ast::ast::*;
use rustc_hash::FxHashMap as HashMap;

use crate::infer::Infer;

pub(in crate::infer) type RefId = u32;

#[derive(Default)]
pub(in crate::infer) struct Refs {
    ids: HashMap<Rc<str>, RefId>,
    /// Each id's path with its last segment taken off, or `None` for a root.
    parents: Vec<Option<RefId>>,
    roots: Vec<RefId>,
}

impl Refs {
    pub(in crate::infer) fn intern(&mut self, key: &str) -> RefId {
        if let Some(id) = self.ids.get(key) {
            return *id;
        }
        let parent = key.rfind('.').map(|i| self.intern(&key[..i]));
        let id = self.parents.len() as RefId;
        self.ids.insert(Rc::from(key), id);
        self.parents.push(parent);
        let root = match parent {
            Some(p) => self.roots[p as usize],
            None => id,
        };
        self.roots.push(root);
        id
    }

    pub(in crate::infer) fn root(&self, id: RefId) -> RefId {
        self.roots[id as usize]
    }

    /// Whether `base` is a path `id` is read through: `a` or `a.b` for
    /// `a.b.c`, and not `a.b.c` itself.
    pub(in crate::infer) fn below(&self, id: RefId, base: RefId) -> bool {
        let mut cur = self.parents[id as usize];
        while let Some(p) = cur {
            if p == base {
                return true;
            }
            cur = self.parents[p as usize];
        }
        false
    }
}

impl<'a> Infer<'a> {
    /// The reference an expression reads, where it is one: kept per node
    /// where nothing in the path is computed, an element key depending on
    /// what its object was typed.
    pub(in crate::infer) fn ref_id(&mut self, e: &'a Expression<'a>) -> Option<RefId> {
        let at = (self.file, e.node_id());
        if let Some(id) = self.flow_ref_at.get(&at) {
            return *id;
        }
        let id = self.path_key(e).map(|k| self.flow_refs.intern(&k));
        if !computed_path(e) {
            self.flow_ref_at.insert(at, id);
        }
        id
    }
}

/// Whether a reference's path goes through a computed key anywhere.
fn computed_path(e: &Expression<'_>) -> bool {
    match e {
        Expression::ComputedMemberExpression(_) => true,
        Expression::StaticMemberExpression(m) => computed_path(&m.object),
        Expression::PrivateFieldExpression(m) => computed_path(&m.object),
        Expression::ParenthesizedExpression(p) => computed_path(&p.expression),
        Expression::ChainExpression(c) => match &c.expression {
            ChainElement::StaticMemberExpression(m) => computed_path(&m.object),
            ChainElement::PrivateFieldExpression(m) => computed_path(&m.object),
            _ => true,
        },
        _ => false,
    }
}
