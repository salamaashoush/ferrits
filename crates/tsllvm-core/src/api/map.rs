//! `Map` and `Set`, which share a runtime object and most of a surface.
//!
//! Every lowering here is `Custom`. `set` and `add` take an interior pointer
//! out of the runtime and store through it with the counting either side, and
//! the three views are cursors over the entries in place whose element is
//! built by a callback written per type, a tuple being a layout the runtime
//! knows nothing about. What the table holds is the signature, which is where
//! an arity that disagrees with the lowering used to hide.

use super::*;
use oxc_ast::ast::{CallExpression, Expression};

/// What a walk over a table hands to each turn of the loop.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Walk {
    Keys,
    Values,
    Entries,
}

/// The table a `for...of` written over `m.keys()`, `m.values()` or
/// `m.entries()` walks in place, and which of the three.
///
/// The receiver's type is the caller's to check, because the representation
/// pass and the builder read it from different scopes; both must agree, and
/// this one predicate is what makes them.
pub fn walked<'a>(e: &'a Expression<'a>) -> Option<(&'a Expression<'a>, Walk)> {
    let mut e = e;
    while let Expression::ParenthesizedExpression(p) = e {
        e = &p.expression;
    }
    let Expression::CallExpression(c) = e else { return None };
    walked_call(c)
}

pub fn walked_call<'a>(c: &'a CallExpression<'a>) -> Option<(&'a Expression<'a>, Walk)> {
    if c.optional || !c.arguments.is_empty() {
        return None;
    }
    let Expression::StaticMemberExpression(m) = &c.callee else { return None };
    if m.optional {
        return None;
    }
    let walk = match m.property.name.as_str() {
        "keys" => Walk::Keys,
        "values" => Walk::Values,
        "entries" => Walk::Entries,
        _ => return None,
    };
    Some((&m.object, walk))
}

use super::object::{group_by_params, map_group_by_ty};

members! {
    // The static half, which is one member. `Object.groupBy` is the same walk
    // answering an object and is refused there because an object here has no
    // prototype to give a null one; this answers a `Map`, which has no such
    // problem, so it is a gap rather than a decision.
    "Map" {
        fn groupBy(_, _) -> _ hint group_by_params from map_group_by_ty =
            Lower::Custom(crate::build::lower::object::map_group_by);
    }

    "Map.prototype" {
        fn get(Key) -> (Opt<Val>) = Lower::Custom(crate::build::lower::collection::method);
        // ES2026's upsert pair, which `WeakMap` reaches through this same
        // surface because a weak table is a strong one here. Neither
        // overwrites: a key already there answers what it holds, and only
        // `getOrInsertComputed` leaves its value unbuilt until it knows there
        // is nothing to answer with.
        fn getOrInsert(Key, Val) -> Val =
            Lower::Custom(crate::build::lower::collection::method);
        fn getOrInsertComputed(Key, (Fn(Key) -> Val)) -> Val =
            Lower::Custom(crate::build::lower::collection::method);
        fn set(Key, Val) -> Self = Lower::Custom(crate::build::lower::collection::method);
        fn has(Key) -> Bool = Lower::Custom(crate::build::lower::collection::method);
        fn delete(Key) -> Bool = Lower::Custom(crate::build::lower::collection::method);
        fn clear() -> Void = Lower::Custom(crate::build::lower::collection::method);
        fn keys() -> (Iter<Key>) = Lower::Custom(crate::build::lower::collection::method);
        fn values() -> (Iter<Val>) = Lower::Custom(crate::build::lower::collection::method);
        fn entries() -> (Iter<(Tuple<Key, Val>)>) = Lower::Custom(crate::build::lower::collection::method);
        prop size() -> Num = Lower::Rt("ts_map_size", &[Recv]);
        // The value first and the key second, which is the order every
        // collection's `forEach` uses and the one that surprises a reader who
        // has just written `for (const [k, v] of m)`.
        fn forEach((Fn(Val, Key) -> Void)) -> Void =
            Lower::Custom(crate::build::lower::collection::method);
    
}
}
