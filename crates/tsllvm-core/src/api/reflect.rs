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

        fn apply(_, _, _) -> _ from apply_ty = Lower::Custom(crate::build::lower::reflect::statik);
        opt2 construct(_, _, _) -> _ from construct_ty = Lower::Custom(crate::build::lower::reflect::statik);
        fn defineProperty(_, _, _) -> Bool from define_property_ty =
            Lower::Custom(crate::build::lower::reflect::statik);
        fn getOwnPropertyDescriptor(_, Str) -> _ from get_own_property_descriptor_ty =
            Lower::Custom(crate::build::lower::reflect::statik);
        fn isExtensible(_) -> Bool = Lower::Refused(super::object::SEAL);
        fn preventExtensions(_) -> Bool = Lower::Refused(super::object::SEAL);
        fn setPrototypeOf(_, _) -> Bool from set_prototype_ty =
            Lower::Custom(crate::build::lower::reflect::statik);
}
}

fn apply_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    let args = r.args().to_vec();
    let Some(target) = args.first() else {
        return Err("`Reflect.apply` needs a target function, a `this` value, and an argument list".into());
    };
    let Ty::Fn(f) = target.inner() else {
        return Err(format!("`Reflect.apply` needs a function, got `{}`", r.show(target)));
    };
    if let (Some(this), Some(given)) = (&f.this_param, args.get(1))
        && !matches!(given.inner(), Ty::Undef | Ty::Null | Ty::Void)
        && !r.compatible(given, this)
    {
        return Err(format!(
            "`Reflect.apply` hands this function a `{}` as `this`, and it reads a `{}`",
            r.show(given),
            r.show(this)
        ));
    }
    Ok(f.ret.clone())
}

fn construct_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    let args = r.args().to_vec();
    let Some(target) = args.first() else {
        return Err("`Reflect.construct` needs a constructor and an argument list".into());
    };
    if args.len() > 2 {
        return Err("`Reflect.construct` with a separate `newTarget` prototype is not built".into());
    }
    let Ty::Fn(f) = target.inner() else {
        return Err(format!("`Reflect.construct` needs a constructor, got `{}`", r.show(target)));
    };
    if !f.construct {
        return Err(format!("`Reflect.construct` target `{}` is not a constructor", r.show(target)));
    }
    if f.abstract_construct {
        return Err("`Reflect.construct` cannot instantiate an abstract class".into());
    }
    if let Ty::Class(class) = f.ret.inner() {
        r.constructed(class);
    }
    Ok(f.ret.clone())
}

fn define_property_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    super::object::define_property_ty(r)?;
    Ok(Ty::Bool)
}

fn set_prototype_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    super::object::set_prototype_ty(r)?;
    Ok(Ty::Bool)
}

fn get_own_property_descriptor_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    super::object::get_own_property_descriptor_ty(r)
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
