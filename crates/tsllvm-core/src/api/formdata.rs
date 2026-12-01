//! FormData's ordered entries. The receiver carries the interned entry union
//! so signatures, iteration, and runtime ownership use the same type.
use super::*;

fn put_type(r: &mut dyn Ret) -> Result<Ty, String> {
    let value = r.args().get(1).cloned().unwrap_or(Ty::Undef);
    let filename = r.args().len() > 2;
    let want = if filename { Ty::Blob } else { r.intern_sum(vec![Ty::Str, Ty::Blob]) };
    if !r.compatible(&value, &want) && value != Ty::Unknown {
        return Err(if filename {
            "a FormData filename requires a Blob value".into()
        } else {
            "FormData values must be strings or Blobs".into()
        });
    }
    Ok(Ty::Void)
}

members! {
    "FormData.prototype" {
        opt1 append(Str, _, Str) -> Void from put_type = Lower::Custom(crate::build::lower::formdata::put);
        opt1 set(Str, _, Str) -> Void from put_type = Lower::Custom(crate::build::lower::formdata::put);
        fn delete(Str) -> Void = Lower::Custom(crate::build::lower::formdata::query);
        fn has(Str) -> Bool = Lower::Custom(crate::build::lower::formdata::query);
        fn get(Str) -> (Null<Val>) = Lower::Custom(crate::build::lower::formdata::query);
        fn getAll(Str) -> ([Val]) = Lower::Custom(crate::build::lower::formdata::query);
        fn keys() -> (Iter<Str>) = Lower::Custom(crate::build::lower::formdata::iterate);
        fn values() -> (Iter<Val>) = Lower::Custom(crate::build::lower::formdata::iterate);
        fn entries() -> (Iter<(Tuple<Str, Val>)>) = Lower::Custom(crate::build::lower::formdata::iterate);
        fn forEach((Fn(Val, Str, Self) -> Void)) -> Void = Lower::Custom(crate::build::lower::formdata::for_each);
    }
}
