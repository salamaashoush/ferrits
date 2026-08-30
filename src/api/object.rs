//! `Object`, the constructor's statics. There is no `Object.prototype` here:
//! a structural object has no methods of its own in this subset.

use super::*;

members! {
    "Object" {
        // The property order these three agree on is the layout order, which
        // is what `for...in` walks too.
        fn keys(_) -> _ from keys_ty = Lower::Custom(crate::build::lower::object::statik);
        fn values(_) -> _ from values_ty = Lower::Custom(crate::build::lower::object::statik);
        fn entries(_) -> _ from entries_ty = Lower::Custom(crate::build::lower::object::statik);

        fn assign(Str, Str) -> Str = Lower::Todo;
        fn freeze(Str) -> Str = Lower::Todo;
        fn isFrozen(Str) -> Bool = Lower::Todo;
        fn fromEntries([(Tuple<Str, Str>)]) -> Str = Lower::Todo;
        fn create(Str) -> Str = Lower::Todo;
        fn hasOwn(Str, Str) -> Bool = Lower::Todo;
        fn getPrototypeOf(Str) -> Str = Lower::Todo;
        fn defineProperty(Str, Str, Str) -> Str = Lower::Todo;
    }
}

/// The layout the argument is, or the message saying it is not one.
fn shape_of(r: &dyn Ret, what: &str) -> Result<Vec<crate::infer::Field>, String> {
    let Some(t) = r.args().first() else {
        return Err(format!("`Object.{what}` needs an argument"));
    };
    let Ty::Shape(i) = t.inner() else {
        return Err(format!("`Object.{what}` needs an object, got `{t}`"));
    };
    Ok(r.fields_of(*i))
}

/// The one type every field has, for the two members that answer in terms of
/// the values rather than the names. A layout whose fields disagree has no
/// single element type for the array to hold.
fn one_field_ty(r: &dyn Ret, what: &str) -> Result<Ty, String> {
    let fields = shape_of(r, what)?;
    match fields.first().map(|f| f.ty.clone()) {
        Some(ft) if fields.iter().all(|f| f.ty == ft) => Ok(ft),
        _ => Err(format!("`Object.{what}` needs every property to have the same type")),
    }
}

fn keys_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    shape_of(r, "keys")?;
    Ok(Ty::Array(Box::new(Ty::Str)))
}

fn values_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    Ok(Ty::Array(Box::new(one_field_ty(r, "values")?)))
}

fn entries_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    let ft = one_field_ty(r, "entries")?;
    Ok(Ty::Array(Box::new(Ty::Tuple(vec![Ty::Str, ft]))))
}
