//! `node:path`.

use std::sync::Arc;
use super::super::*;
use super::Cx;

/// `join` and `resolve`, which take any number of segments.
///
/// The two are not the same function: `resolve` walks its segments backwards
/// and reaches the working directory when none of them is absolute. One
/// lowering because the argument handling is identical, and the member's own
/// name and arity are what pick the helper.
pub fn segments<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let join = cx.name() == "join";
    // A spread among the segments is as many as it holds, so they are
    // gathered as the program runs and handed over as the list they are.
    if cx.call.arguments.iter().any(|a| matches!(a, Argument::SpreadElement(_))) {
        let list = b.gathered_arguments(cx.call, &Ty::Str, Repr::F64)?;
        let helper = if join { "ts_path_join" } else { "ts_path_resolve" };
        let rv = b.rt_call(helper, vec![list], Ty::Str, cx.repr);
        return Ok((rv, Ty::Str, cx.repr));
    }
    let n = cx.call.arguments.len();
    let params = vec![Ty::Str; n];
    let reprs = vec![Repr::F64; n];
    let args = b.args_as(cx.call, &params, &reprs)?;
    // The arity is known here, so up to three segments go straight to a helper
    // that takes them. Packing them into an array instead was an allocation
    // per call for a result that is a few hundred bytes and does not outlive
    // the statement, which is most of what `join` cost.
    let helper = match (join, n) {
        (true, 1) => "ts_path_join1",
        (true, 2) => "ts_path_join2",
        (true, 3) => "ts_path_join3",
        (true, _) => "ts_path_join",
        (false, 1) => "ts_path_resolve1",
        (false, 2) => "ts_path_resolve2",
        (false, 3) => "ts_path_resolve3",
        (false, _) => "ts_path_resolve",
    };
    let args = if (1..=3).contains(&n) {
        args
    } else {
        vec![b.into_temp(
            RValue::Array { elem: Ty::Str, elem_repr: Repr::F64, items: args, on_stack: false },
            Ty::Array(Arc::new(Ty::Str)),
            Repr::F64,
        )]
    };
    let rv = b.rt_call(helper, args, Ty::Str, cx.repr);
    Ok((rv, Ty::Str, cx.repr))
}

/// `toNamespacedPath`, which on POSIX is what it was given. A helper would be
/// a call and a reference count either side of it for an answer that is the
/// argument, so the lowering is the argument.
pub fn identity<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let Some(e) = cx.call.arguments.first().and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, "`path.toNamespacedPath` needs a path");
    };
    let (rv, t, r) = b.expr(e)?;
    Ok((rv, t, r))
}

/// `format({ dir, root, base, name, ext })`.
///
/// The five members are read off whatever shape was passed and handed over as
/// five arguments, so a literal that names two of them and a whole `parse`
/// result are the same call. A member the object has not got is the null
/// pointer, which is what an absent optional property already is here.
pub fn format<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let Some(e) = cx.call.arguments.first().and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, "`path.format` needs the object to format");
    };
    let (rv, t, r) = b.expr(e)?;
    let obj = b.materialise(rv, t.clone(), r);
    let Ty::Shape(i) = t.inner() else {
        return err(
            b.file,
            cx.span,
            format!("`path.format` takes an object and this is a `{t}`"),
        );
    };
    let owner = FieldOwner::Shape(*i);
    let shape = b.a.shapes[*i as usize].clone();
    let Some(base) = obj.local() else {
        return err(b.file, cx.span, "`path.format` needs the object in a local");
    };
    let mut args = Vec::new();
    for name in ["dir", "root", "base", "name", "ext"] {
        args.push(match shape.fields.iter().position(|f| f.name == name) {
            Some(index) => {
                let place =
                    Place::Field { base, index: index as u32, owner: owner.clone() };
                let f = shape.fields[index].clone();
                b.into_temp(RValue::Load(place), f.ty, Repr::F64)
            }
            // A member the object has not got is the null pointer, which is
            // what an absent optional string already is here, so the runtime
            // has one test rather than two.
            //
            // `Const::Undef` and not `Const::Null`: the second is the `null`
            // *value*, a `TsString` whose `data` is absent, and flattening one
            // walks a null child. What C tests here is the pointer itself.
            None => Operand::Const(Const::Undef),
        });
    }
    let rv = b.rt_call("ts_path_format", args, Ty::Str, cx.repr);
    Ok((rv, Ty::Str, cx.repr))
}
