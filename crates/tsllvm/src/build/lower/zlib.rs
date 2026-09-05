//! `node:zlib`, whose eighteen names are three operations and two constants.
//!
//! Which framing the bytes carry and which direction the transform goes are
//! both in the member's name, so the name is what this reads. `level` is the
//! one option node has that changes the answer and this implements, and it is
//! read out of the object written at the call for the reason every options bag
//! here is: a shape is interned per program and the table has no way to spell
//! one.

use super::super::*;
use super::Cx;

/// Which framing, as `runtime/zlib.c` spells it.
const ZLIB: i64 = 0;
const GZIP: i64 = 1;
const RAW: i64 = 2;
/// `unzip`, which is either of the first two decided by the first bytes.
const ANY: i64 = 3;

/// What the member's name says: the framing, and whether it compresses.
fn shape(name: &str) -> Option<(i64, bool)> {
    let bare = name.trim_end_matches("Sync");
    let bare = bare.strip_prefix("create").map_or(bare, |r| {
        // `createGzip` and `gzip` are the same two answers under different
        // spelling, so the prefix comes off and the first letter with it.
        Box::leak(r.to_string().into_boxed_str())
    });
    let lower = bare.to_ascii_lowercase();
    Some(match lower.as_str() {
        "gzip" => (GZIP, true),
        "gunzip" => (GZIP, false),
        "deflate" => (ZLIB, true),
        "inflate" => (ZLIB, false),
        "deflateraw" => (RAW, true),
        "inflateraw" => (RAW, false),
        "unzip" => (ANY, false),
        _ => return None,
    })
}

/// `level` out of the options object, or the library's own default.
///
/// Node's default is `Z_DEFAULT_COMPRESSION`, which is -1 and means 6. Passing
/// the -1 through rather than the 6 is what keeps the two the same value if
/// zlib ever changes its mind.
fn level<'a>(b: &mut Builder<'a>, cx: &Cx<'a>, at: usize) -> R<Operand> {
    let Some(e) = cx.call.arguments.get(at).and_then(|a| a.as_expression()) else {
        return Ok(Operand::Const(Const::F64((-1f64).to_bits())));
    };
    let Expression::ObjectExpression(o) = e.without_parentheses() else {
        return err(
            b.file,
            cx.span,
            format!("`{}` takes its options written out at the call, as `{{ level: 9 }}`", cx.name()),
        );
    };
    let mut found = None;
    for p in &o.properties {
        let ObjectPropertyKind::ObjectProperty(p) = p else {
            return err(b.file, cx.span, "zlib options are named, not spread");
        };
        let Some(name) = p.key.static_name() else {
            return err(b.file, cx.span, "a zlib option's name has to be written out");
        };
        if name.as_ref() != "level" {
            return err(
                b.file,
                cx.span,
                format!(
                    "`{}` here reads `level`, and this object has a `{name}`",
                    cx.name()
                ),
            );
        }
        found = Some(&p.value);
    }
    match found {
        None => Ok(Operand::Const(Const::F64((-1f64).to_bits()))),
        Some(e) => {
            let (rv, t, r) = b.expr_as(e, &Ty::Num, Repr::F64)?;
            Ok(b.materialise(rv, t, r))
        }
    }
}

fn data<'a>(b: &mut Builder<'a>, cx: &Cx<'a>) -> R<Operand> {
    let Some(e) = cx.call.arguments.first().and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, format!("`{}` needs something to transform", cx.name()));
    };
    let (rv, t, r) = b.expr_as(e, &Ty::TypedArray(crate::ty::Prim::U8), Repr::F64)?;
    Ok(b.materialise(rv, t, r))
}

fn parts<'a>(b: &mut Builder<'a>, cx: &Cx<'a>) -> R<(i64, bool)> {
    match shape(cx.name()) {
        Some(p) => Ok(p),
        None => err(b.file, cx.span, format!("`{}` is not a zlib transform", cx.name())),
    }
}

pub fn sync<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let (wrap, deflating) = parts(b, &cx)?;
    let bytes = data(b, &cx)?;
    let level = level(b, &cx, 1)?;
    let out = Ty::TypedArray(crate::ty::Prim::U8B);
    let rv = b.rt_call(
        "ts_zlib_sync",
        vec![
            bytes,
            Operand::Const(Const::F64((wrap as f64).to_bits())),
            level,
            Operand::Const(Const::Bool(deflating)),
        ],
        out.clone(),
        Repr::F64,
    );
    Ok((rv, out, Repr::F64))
}

pub fn asynchronous<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let (wrap, deflating) = parts(b, &cx)?;
    let bytes = data(b, &cx)?;
    let level = level(b, &cx, 1)?;
    let out = Ty::Promise(Box::new(Ty::TypedArray(crate::ty::Prim::U8B)));
    let rv = b.rt_call(
        "ts_zlib_async",
        vec![
            bytes,
            Operand::Const(Const::F64((wrap as f64).to_bits())),
            level,
            Operand::Const(Const::Bool(deflating)),
        ],
        out.clone(),
        Repr::F64,
    );
    Ok((rv, out, Repr::F64))
}

pub fn make<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let (wrap, deflating) = parts(b, &cx)?;
    let level = level(b, &cx, 0)?;
    let rv = b.rt_call(
        "ts_zlib_new",
        vec![
            Operand::Const(Const::F64((wrap as f64).to_bits())),
            level,
            Operand::Const(Const::Bool(deflating)),
        ],
        Ty::Zlib,
        Repr::F64,
    );
    Ok((rv, Ty::Zlib, Repr::F64))
}
