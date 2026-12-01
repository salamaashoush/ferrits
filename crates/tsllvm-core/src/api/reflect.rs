//! `Reflect`, which here is the same questions `Object`'s statics answer,
//! asked with the property name as an argument rather than as syntax.
//!
//! That is nearly all of what it is in a subset with no proxies and no
//! prototypes: `Reflect.get(o, "x")` is `o.x`, `Reflect.has` is
//! `Object.hasOwn`, and `Reflect.ownKeys` is `Object.keys`, an own property
//! being the only kind there is. What it adds over writing those is that the
//! name is a value, which is why the two that need one written out say so.

use super::*;

members! {
    "Reflect" {
        // The name has to be written at the call, because it is what decides
        // the type: two properties of one layout rarely hold the same thing,
        // and a name arrived at by arithmetic leaves the answer unspellable.
        // A record is the other way round, every entry there holding the same
        // type, so a computed name is fine over one.
        fn get(_, Str) -> _ from get_ty = Lower::Custom(crate::build::lower::reflect::statik);
        fn set(_, Str, _) -> Bool = Lower::Custom(crate::build::lower::reflect::statik);
        // Neither of these needs the name written out: what they answer is a
        // boolean and a list of strings whatever it was.
        fn has(_, Str) -> Bool = Lower::Custom(crate::build::lower::reflect::statik);
        fn ownKeys(_) -> [Str] = Lower::Custom(crate::build::lower::reflect::statik);
        fn deleteProperty(_, Str) -> Bool =
            Lower::Custom(crate::build::lower::reflect::statik);
        // An object here has no prototype to read.
        fn getPrototypeOf(Str) -> Str =
            Lower::Refused("an object here has no prototype to read");
    
        // The seven that reach a property or a shape by a name known only at
        // run time, which is the dynamic tier. `ROADMAP.md` lists that under
        // what is not implemented and `src/api/proxy.rs` says the same of
        // `Proxy`, which is the other half of the same mechanism.
        fn apply(_, _, _) -> _ = Lower::Todo;
        fn construct(_, _) -> _ = Lower::Todo;
        fn defineProperty(_, Str, _) -> Bool = Lower::Todo;
        fn getOwnPropertyDescriptor(_, Str) -> _ = Lower::Todo;
        fn isExtensible(_) -> Bool = Lower::Todo;
        fn preventExtensions(_) -> Bool = Lower::Todo;
        fn setPrototypeOf(_, _) -> Bool = Lower::Todo;
}
}

/// The property `Reflect.get` was asked for, or the message saying why the
/// question cannot be answered.
fn get_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    let args = r.args().to_vec();
    let Some(o) = args.first() else {
        return Err("`Reflect.get` needs an object and a property name".into());
    };
    // Every entry of a record holds the same type, so which one was asked for
    // does not change the answer, and a missing key is `undefined` there the
    // same way an index is.
    if let Ty::Dict(v) = o.inner() {
        return Ok((**v).clone().opt());
    }
    let Ty::Shape(i) = o.inner() else {
        return Err(format!("`Reflect.get` needs an object with a declared layout, got `{o}`"));
    };
    let i = *i;
    let Some(name) = r.written_name(1) else {
        return Err(
            "`Reflect.get` needs its property name written out at the call: which \
             property it is decides what this answers, and a layout's properties \
             rarely hold the same type"
                .into(),
        );
    };
    match r.fields_of(i).into_iter().find(|f| f.name == name) {
        Some(f) => Ok(f.ty),
        None => Err(format!("this layout has no property `{name}`")),
    }
}
