//! `node:module`, whose two built members are questions about the module
//! graph rather than about anything at run time.

use std::sync::Arc;
use super::super::*;
use super::Cx;

/// `module.builtinModules` and `module.isBuiltin(name)`.
///
/// One lowering because both read the same list: the array is built from
/// `api::node_modules`, which is what `import` is resolved against minus this
/// project's own namespace, so a module added there appears in both without
/// anything else being told. Node has never heard of a `ferrits:` surface and
/// neither of these may say it has. `isBuiltin` of a literal folds to a
/// constant and there is no array left at run time.
pub fn is_builtin<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let Some(e) = cx.call.arguments.first().and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, "`isBuiltin` needs a name");
    };
    // The name a program asks about is almost always written out, and node
    // takes it with or without the `node:` prefix.
    if let Expression::StringLiteral(s) = e {
        let written = s.value.as_str();
        let bare = written.trim_start_matches("node:");
        // A module whose only spelling is the prefixed one is a builtin under
        // that spelling and nothing at all under the bare one, which is what
        // node answers for `node:test` and `node:sqlite`.
        let prefixed =
            written.starts_with("node:") && crate::api::PREFIX_ONLY.contains(&bare);
        let known = prefixed || crate::api::node_modules().contains(&bare);
        return Ok((
            RValue::Use(Operand::Const(Const::Bool(known))),
            Ty::Bool,
            Repr::Int,
        ));
    }
    // A name the program computed, which is compared against every spelling
    // node accepts rather than against the bare ones alone: `isBuiltin` of a
    // computed `"node:fs"` is true there and was false here.
    let (rv, t, r) = b.expr_as(e, &Ty::Str, Repr::F64)?;
    let needle = b.materialise(rv, t, r);
    let list = list_of(b, &crate::api::builtin_module_spellings());
    let rv = b.rt_call("ts_str_array_has", vec![list, needle], Ty::Bool, Repr::Int);
    Ok((rv, Ty::Bool, Repr::Int))
}

/// `module.builtinModules`, which is a property and so has no call to read.
pub fn builtin_modules<'a>(
    b: &mut Builder<'a>,
    _recv: Option<(Operand, Ty)>,
    _span: Span,
) -> R<(RValue, Ty, Repr)> {
    let list = list_of(b, &crate::api::builtin_module_names());
    Ok((RValue::Use(list), Ty::Array(Arc::new(Ty::Str)), Repr::F64))
}

/// The module names as an array of interned literals, in the order the caller
/// put them in: node's, which `api::builtin_module_names` is what settles.
pub(super) fn list_of<'a>(b: &mut Builder<'a>, names: &[String]) -> Operand {
    let items: Vec<Operand> =
        names.iter().map(|n| Operand::Const(Const::Str(b.intern(n)))).collect();
    b.into_temp(
        RValue::Array { elem: Ty::Str, elem_repr: Repr::F64, items, on_stack: false },
        Ty::Array(Arc::new(Ty::Str)),
        Repr::F64,
    )
}
