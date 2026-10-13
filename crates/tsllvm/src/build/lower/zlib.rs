//! `node:zlib`, whose eighteen names are three operations and two constants.
//!
//! Which framing the bytes carry and which direction the transform goes are
//! both in the member's name, so the name is what this reads. The options are
//! read out of the object written at the call for the reason every options bag
//! here is: a shape is interned per program and the table has no way to spell
//! one.

use super::super::*;
use super::Cx;
use crate::api::zlib::ZlibOption;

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

/// What the object written at the call says, each option as the number the
/// runtime takes it as.
///
/// One that was not written is a NaN, and so is one written as `undefined`,
/// an optional number's absence being one of the spare NaNs. The runtime reads
/// either as node's default, so the defaults and the ranges are in one place
/// there, which is how node's own `checkRangesOrGetDefault` keeps them.
struct Options {
    level: Operand,
    max: Operand,
    /// How the runtime writes a number into an error's message: the helper's
    /// address where an option was written, and nothing where none was.
    ///
    /// Only a written option can hold a number that is not whole, and writing
    /// one of those as JavaScript does is 16,380 bytes of tables. Handing the
    /// helper over from the call that may need it, rather than naming it in
    /// the runtime, keeps them out of a program that only ever inflates.
    text: Operand,
}

/// Which names are options, and of which members, is `api::zlib::option`'s to
/// say and not this function's: the type rule asked it the same question, and
/// an arm here is what its answer is matched against.
fn options<'a>(b: &mut Builder<'a>, cx: &Cx<'a>, at: usize) -> R<Options> {
    let absent = || Operand::Const(Const::F64(f64::NAN.to_bits()));
    let mut out = Options { level: absent(), max: absent(), text: Operand::Const(Const::Undef) };
    let Some(e) = cx.call.arguments.get(at).and_then(|a| a.as_expression()) else {
        return Ok(out);
    };
    let Expression::ObjectExpression(o) = e.without_parentheses() else {
        return err(
            b.file,
            cx.span,
            format!("`{}` takes its options written out at the call, as `{{ level: 9 }}`", cx.name()),
        );
    };
    for p in &o.properties {
        let ObjectPropertyKind::ObjectProperty(p) = p else {
            return err(b.file, cx.span, format!("`{}`'s options are named, not spread", cx.name()));
        };
        let Some(name) = p.key.static_name() else {
            return err(
                b.file,
                cx.span,
                format!("a `{}` option's name has to be written out", cx.name()),
            );
        };
        let slot = match crate::api::zlib::option(cx.name(), name.as_ref()) {
            Ok(ZlibOption::Level) => &mut out.level,
            Ok(ZlibOption::MaxOutputLength) => &mut out.max,
            Err(why) => return err(b.file, cx.span, why),
        };
        let (rv, t, r) = b.expr_as(&p.value, &Ty::Num.opt(), Repr::F64)?;
        *slot = b.materialise(rv, t, r);
        b.used_rt.insert("ts_num_to_str");
        out.text = Operand::Const(Const::Global("ts_num_to_str"));
    }
    Ok(out)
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

/// A whole answer, on the calling thread or on the pool's: the two helpers
/// take the same arguments and differ in what they hand back.
fn one_shot<'a>(b: &mut Builder<'a>, cx: &Cx<'a>, helper: &'static str, out: Ty) -> R<(RValue, Ty, Repr)> {
    let (wrap, deflating) = parts(b, cx)?;
    let bytes = data(b, cx)?;
    let Options { level, max, text } = options(b, cx, 1)?;
    let rv = b.rt_call(
        helper,
        vec![
            bytes,
            Operand::Const(Const::F64((wrap as f64).to_bits())),
            level,
            max,
            Operand::Const(Const::Bool(deflating)),
            text,
        ],
        out.clone(),
        Repr::F64,
    );
    Ok((rv, out, Repr::F64))
}

pub fn sync<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    one_shot(b, &cx, "ts_zlib_sync", Ty::TypedArray(crate::ty::Prim::U8B))
}

pub fn asynchronous<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let out = Ty::Promise(Box::new(Ty::TypedArray(crate::ty::Prim::U8B)));
    one_shot(b, &cx, "ts_zlib_async", out)
}

pub fn make<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let (wrap, deflating) = parts(b, &cx)?;
    let Options { level, text, .. } = options(b, &cx, 0)?;
    let rv = b.rt_call(
        "ts_zlib_new",
        vec![
            Operand::Const(Const::F64((wrap as f64).to_bits())),
            level,
            Operand::Const(Const::Bool(deflating)),
            text,
        ],
        Ty::Zlib,
        Repr::F64,
    );
    Ok((rv, Ty::Zlib, Repr::F64))
}
