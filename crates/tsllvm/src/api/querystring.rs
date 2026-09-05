//! `node:querystring`, which is node's own and not the URL standard's.
//!
//! `URL` and `URLSearchParams` are built and are not this. The two disagree
//! where a program can see it: a name written twice becomes an array here and
//! a list of pairs there, the separator and the equals sign are arguments
//! here, and a parse answers an object made without a prototype, which node
//! prints as `[Object: null prototype] { ... }`. Express and most middleware
//! written before `URL` existed reach for this one.
//!
//! `parse` answers a `Record<unknown>` and that is the honest type rather than
//! a convenience: node gives a name seen once a string and a name seen twice
//! an array of them, which is `string | string[]` and is a union this compiler
//! does not have. An `unknown` holds exactly those two shapes and a program
//! narrows it with `typeof`, which is what a program written against node's
//! own `ParsedUrlQuery` already has to do.
//!
//! The escapes are not written twice. `querystring.escape` is
//! `encodeURIComponent` byte for byte, which was measured against node rather
//! than assumed, so it lowers to the same helper with the same flag;
//! `unescape` is the same decode with node's fallback in front of it, which
//! answers the input unchanged where the strict one would throw.

use super::*;

members! {
    "querystring" {
        opt1 parse(Str, Str, Str) -> (Record<Unknown>) =
            Lower::Rt("ts_qs_parse", &[At(0), AtOr(1, Lit::Undef), AtOr(2, Lit::Undef)]);
        opt1 stringify(_, Str, Str) -> Str from stringify_ty =
            Lower::Custom(crate::build::lower::querystring::stringify);

        // Node's own aliases, and they are the same functions rather than
        // wrappers: `querystring.decode === querystring.parse` is true there.
        opt1 decode(Str, Str, Str) -> (Record<Unknown>) =
            Lower::Rt("ts_qs_parse", &[At(0), AtOr(1, Lit::Undef), AtOr(2, Lit::Undef)]);
        opt1 encode(_, Str, Str) -> Str from stringify_ty =
            Lower::Custom(crate::build::lower::querystring::stringify);

        fn escape(Str) -> Str = Lower::Rt("ts_uri_encode", &[At(0), Const(B(true))]);
        fn unescape(Str) -> Str = Lower::Rt("ts_qs_unescape", &[At(0)]);
    }
}

/// What `stringify` takes: an object written at the call, or a `Record` of
/// what a parse answered.
///
/// The declared parameter is `_` because neither of those is a type the table
/// can spell, and `Opts` would widen the object and check every field against
/// `unknown`'s six shapes, which a `string[]` field is not one of. The rule is
/// what says which shapes are meant, and the lowering, which has the literal
/// in front of it, is what checks the fields.
fn stringify_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    let Some(arg) = r.args().first().cloned() else {
        return Err("`querystring.stringify` needs the object to write".into());
    };
    match arg.inner() {
        Ty::Shape(_) => {}
        Ty::Dict(v) if **v == Ty::Unknown || **v == Ty::Str => {}
        other => {
            return Err(format!(
                "`querystring.stringify` takes an object written at the call or \
                 the `Record` a `parse` answered, and this is a `{other}`"
            ))
        }
    }
    Ok(Ty::Str)
}
