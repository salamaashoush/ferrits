//! `Object`, the constructor's statics. There is no `Object.prototype` here:
//! a structural object has no methods of its own in this subset.

use std::sync::Arc;
use super::*;

fn same_value_result(r: &mut dyn Ret) -> Result<Ty, String> {
    super::assert::comparison(r)?;
    Ok(Ty::Bool)
}

fn freeze_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    Ok(r.args().first().cloned().unwrap_or(Ty::Undef))
}

/// Why the five Annex B prototype members are not built.
const PROTO_CHAIN: &str = "it reads or writes a prototype chain, and there is none here: a \
                           layout has fixed offsets and a class has a vtable, and neither is \
                           a chain a program may reach into";

members! {
    // The surface every object has, and which this compiler answers structurally
    // rather than through a prototype: there is no `Object.prototype` object
    // here, and a layout carries its own field names. Declared so a program
    // reaching one of these is told which member it is waiting on.
    "Object.prototype" {
        // `Object.hasOwn` is the same question and is built. This is the older
        // spelling, and it is the one a program written against a `Record`
        // reaches for.
        fn hasOwnProperty(Str) -> Bool value crate::build::lower::object::proto_has_own_value =
            Lower::Custom(crate::build::lower::object::proto_has_own);
        fn propertyIsEnumerable(Str) -> Bool value crate::build::lower::object::proto_prop_enumerable_value =
            Lower::Custom(crate::build::lower::object::proto_prop_enumerable);
        fn isPrototypeOf(_) -> Bool = Lower::Refused(PROTO);
        fn toString() -> Str value crate::build::lower::object::proto_to_string_value =
            Lower::Custom(crate::build::lower::object::proto_to_string);
        fn valueOf() -> _ from proto_value_of_ty =
            Lower::Custom(crate::build::lower::object::proto_value_of);
        opt0 constructor(Unknown) -> Any value crate::build::lower::object::object_ctor_value =
            Lower::Custom(crate::build::lower::object::proto_constructor);
        opt0 toLocaleString(_, Opts) -> Str =
            Lower::Custom(crate::build::lower::object::proto_to_string);

        // Annex B, and all five are about a prototype chain this compiler does
        // not have: a layout has fixed offsets and a class has a vtable, and
        // neither is a chain a program may reach into and rewrite. Refused
        // rather than left undeclared because it is a decision.
        fn __defineGetter__(Str, _) -> Void = Lower::Refused(PROTO_CHAIN);
        fn __defineSetter__(Str, _) -> Void = Lower::Refused(PROTO_CHAIN);
        fn __lookupGetter__(Str) -> _ = Lower::Refused(PROTO_CHAIN);
        fn __lookupSetter__(Str) -> _ = Lower::Refused(PROTO_CHAIN);
        prop __proto__() -> _ = Lower::Refused(PROTO_CHAIN);
    }

    // A function is a closure here, which is a value with a code pointer and an
    // environment rather than an object with methods on it. Each of these
    // reaches for the object half.
    "Function.prototype" {
        // `f.call(this, a, b)` and `f.apply(this, args)`, written out at the
        // call as `f(a, b)`. The arity comes from the receiver's own type, so
        // there is nothing dynamic in either: what `apply` needs beyond `call`
        // is that the arguments arrive in one array, which is read out by
        // index because the arity says how many to read.
        //
        // A function that reads a receiver takes it as its first argument,
        // which is what a method read as a value is, and is handed the one
        // written here; any other has none, and the argument is evaluated
        // and dropped.
        fn call(_) -> _ from applied_ty = Lower::Custom(crate::build::lower::function::call);
        fn apply(_, _) -> _ from applied_ty =
            Lower::Custom(crate::build::lower::function::apply);
        // A closure over the function, the receiver where it takes one, and
        // the arguments written after it, which go in front of whatever the
        // bound function is later called with.
        rest bind() -> _ from bind_ty value crate::build::lower::function::proto_bind_value =
            Lower::Custom(crate::build::lower::function::bind);
        fn toString() -> Str = Lower::Refused(
            "it answers the function's own source text, which this compiler does not keep: \
             a body is compiled and the text it came from is not carried into the binary"
        );
    }

    "Object" {
        loose is(_, _) -> Bool from same_value_result value crate::build::lower::assert::same_value_call =
            Lower::Custom(crate::build::lower::assert::same_value);
        // The property order these three agree on is the layout order, which
        // is what `for...in` walks too.
        fn keys(_) -> _ from keys_ty = Lower::Custom(crate::build::lower::object::statik);
        fn values(_) -> _ from values_ty = Lower::Custom(crate::build::lower::object::statik);
        fn entries(_) -> _ from entries_ty = Lower::Custom(crate::build::lower::object::statik);

        fn getOwnPropertyNames(_) -> _ from keys_ty =
            Lower::Custom(crate::build::lower::object::statik);

        // Whether an object has a property of its own. A layout here is fixed
        // and its field list is known, so a name written out is answered at
        // compile time, and a layout that records which of its properties were
        // written answers from the bit the object carries. A record answers
        // from its table, its entries being its properties.
        fn hasOwn(_, _) -> Bool from has_own_ty =
            Lower::Custom(crate::build::lower::object::statik);

        // Two forms, and which of the two it is comes out of the types. Where
        // every source property is already on the target at the same type,
        // node's mutation is what a program can see and this answers the
        // target itself; otherwise the result is the merged layout and the
        // target has to be written at the call, there being nobody else
        // holding it then. Anything else is a compile error saying so.
        rest assign() -> _ from assign_ty =
            Lower::Custom(crate::build::lower::object::assign);

        // Declared and not going to be built, each for the same reason: a
        // layout here is fixed at compile time and carries no per-object flag.
        // `seal` has nothing to record and `isSealed` would have to answer
        // `true` for an object nobody sealed, where node answers `false`.
        fn seal(Str) -> Str = Lower::Refused(SEAL);
        fn isSealed(Str) -> Bool = Lower::Refused(SEAL);
        fn preventExtensions(Str) -> Str = Lower::Refused(SEAL);
        fn isExtensible(_) -> Bool = Lower::Custom(crate::build::lower::object::is_extensible);
        // The same flag, and one more thing it decides: a write to a frozen
        // property throws in a module, and a write here is a store the
        // emitter has already chosen. Making it conditional would be a branch
        // on every field store in every program, for a question almost none of
        // them ask.
        fn freeze(_) -> _ from freeze_ty = Lower::Args(crate::build::lower::object::freeze);
        fn isFrozen(Str) -> Bool = Lower::Refused(FREEZE);
        fn setPrototypeOf(_, _) -> _ from set_prototype_ty = Lower::Custom(crate::build::lower::object::set_prototype);
        fn getPrototypeOf(_) -> Any from get_prototype_of_ty =
            Lower::Custom(crate::build::lower::object::get_prototype_of);
        // `Object.create(null)` is the dictionary a program makes so that a
        // key may be `__proto__`, which a record here always may be; the
        // record carries the flag node prints in front of one.
        opt1 create(_, _) -> _ from create_ty = Lower::Custom(crate::build::lower::object::create);
        // Node's answer is an object with a null prototype, which
        // `console.log` prints as `[Object: null prototype] { ... }`.
        fn groupBy(_, _) -> _ hint group_by_params from object_group_by_ty =
            Lower::Custom(crate::build::lower::object::object_group_by);
        fn getOwnPropertyDescriptor(_, Str) -> _ from get_own_property_descriptor_ty =
            Lower::Custom(crate::build::lower::object::get_own_property_descriptor);
        fn defineProperty(_, _, _) -> _ from define_property_ty = Lower::Custom(crate::build::lower::object::define_property);
        fn defineProperties(_, _) -> _ from define_properties_ty = Lower::Custom(crate::build::lower::object::define_properties);
        // The keys are whatever the array holds, which is not known until the
        // program runs, so the answer is a record and not a layout.
        // The parameter is `_` because the table has no spelling for "an
        // array of pairs whose halves differ": a tuple's two members are what
        // this answers in terms of, and the rule is what reads them.
        fn fromEntries(_) -> _ from from_entries_ty =
            Lower::Custom(crate::build::lower::object::from_entries);
    
        fn getOwnPropertyDescriptors(_) -> _ from get_own_property_descriptors_ty =
            Lower::Custom(crate::build::lower::object::get_own_property_descriptors);
        fn getOwnPropertySymbols(_) -> ([Symbol]) =
            Lower::Custom(crate::build::lower::object::get_own_property_symbols);
}
}

pub(super) const SEAL: &str = "a layout here is fixed at compile time and carries no \
                   per-object flag, so there is nothing to record and nothing \
                   to answer for an object nobody sealed";
const FREEZE: &str = "a layout here is fixed at compile time and carries no \
                      per-object flag, and a write is a store the emitter has \
                      already chosen rather than a check it could make";
const PROTO: &str = "an object here has no prototype to read, to set, or to \
                     leave off";
const DESCRIPTOR: &str = "every property of a layout here is a writable, \
                          enumerable, configurable data property, so a \
                          descriptor has nothing to say and nothing to change";

fn descriptor_shape(r: &mut dyn Ret) -> Ty {
    let getter = Ty::Fn(Arc::new(crate::ty::FnTy::new(Vec::new(), Ty::Unknown))).opt();
    let setter = Ty::Fn(Arc::new(crate::ty::FnTy::new(vec![Ty::Unknown], Ty::Void))).opt();
    let fields = vec![
        crate::infer::Field { name: "value".into(), ty: Ty::Any, repr: crate::ty::Repr::F64, optional: true },
        crate::infer::Field { name: "writable".into(), ty: Ty::Bool.opt(), repr: crate::ty::Repr::F64, optional: true },
        crate::infer::Field { name: "enumerable".into(), ty: Ty::Bool.opt(), repr: crate::ty::Repr::F64, optional: true },
        crate::infer::Field { name: "configurable".into(), ty: Ty::Bool.opt(), repr: crate::ty::Repr::F64, optional: true },
        crate::infer::Field { name: "get".into(), ty: getter, repr: crate::ty::Repr::F64, optional: true },
        crate::infer::Field { name: "set".into(), ty: setter, repr: crate::ty::Repr::F64, optional: true },
    ];
    Ty::Shape(r.intern_shape(fields))
}

fn prepare_descriptor_target(r: &mut dyn Ret, target: &Ty, what: &str) -> Result<(), String> {
    match target.inner() {
        Ty::Shape(shape) => {
            for field in r.fields_of(*shape) {
                r.compatible(&field.ty, &Ty::Unknown);
            }
        }
        Ty::Dict(v) => {
            r.compatible(v, &Ty::Unknown);
        }
        Ty::Class(name) => {
            let name = name.clone();
            if !r.has_class(&name) {
                return Err(format!("`{what}` needs an object, got `{}`", r.show(target)));
            }
            r.observe_class_properties(&name);
        }
        Ty::Array(e) => {
            r.compatible(e, &Ty::Unknown);
        }
        Ty::Tuple(parts) => {
            for p in parts {
                r.compatible(p, &Ty::Unknown);
            }
        }
        Ty::TypedArray(p) => {
            r.compatible(&p.elem_ty(), &Ty::Unknown);
        }
        Ty::Iface(_)
        | Ty::Fn(_)
        | Ty::Unknown
        | Ty::Sum(_)
        | Ty::Union(_)
        | Ty::Str
        | Ty::StrLit(_)
        | Ty::StrSet(_)
        | Ty::Num
        | Ty::Bool
        | Ty::BigInt
        | Ty::Null
        | Ty::Undef
        | Ty::Void => {}
        other => {
            return Err(format!("`{what}` over `{}` is not built", r.show(other)));
        }
    }
    Ok(())
}

pub(super) fn get_own_property_descriptor_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    let args = r.args().to_vec();
    let Some(target) = args.first() else {
        return Err("`Object.getOwnPropertyDescriptor` needs an object and a property name".into());
    };
    prepare_descriptor_target(r, target, "Object.getOwnPropertyDescriptor")?;
    Ok(descriptor_shape(r).opt())
}

fn get_own_property_descriptors_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    let args = r.args().to_vec();
    let Some(target) = args.first() else {
        return Err("`Object.getOwnPropertyDescriptors` needs an object".into());
    };
    prepare_descriptor_target(r, target, "Object.getOwnPropertyDescriptors")?;
    Ok(Ty::Dict(Arc::new(descriptor_shape(r))))
}

pub(super) fn set_prototype_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    let [target, prototype] = r.args() else { return Err("`Object.setPrototypeOf` needs two arguments".into()) };
    if prototype.is_opt() && *prototype != Ty::Null {
        return Err("a nullable prototype needs null and undefined dispatch".into());
    }
    if !matches!(target.inner(), Ty::Fn(_) | Ty::Iface(_) | Ty::Dict(_) | Ty::Unknown)
        && !matches!(target.inner(), Ty::Shape(shape) if r.uses_view(*shape))
    {
        return Err("setting this object's prototype needs dynamic object storage".into());
    }
    match prototype.inner() {
        Ty::Shape(shape) => {
            for field in r.fields_of(*shape) { r.compatible(&field.ty, &Ty::Unknown); }
        }
        Ty::Dict(value) => { r.compatible(value, &Ty::Unknown); }
        Ty::Fn(_) | Ty::Class(_) | Ty::Null => {}
        Ty::Unknown => r.require_dynamic_prototypes(),
        _ => return Err("this prototype needs a dynamic property lookup adapter".into()),
    }
    if let Ty::Dict(value) = target.inner() {
        r.compatible(value, &Ty::Unknown);
    }
    r.compatible(prototype, &Ty::Unknown);
    r.compatible(target, &Ty::Unknown);
    Ok(Ty::Any)
}

fn is_property_key(r: &dyn Ret, t: &Ty) -> bool {
    if t.is_opt() {
        return false;
    }
    match t.inner() {
        Ty::Str
        | Ty::StrLit(_)
        | Ty::StrSet(_)
        | Ty::Num
        | Ty::NumSet(_)
        | Ty::Symbol
        | Ty::UniqueSym(_)
        | Ty::Unknown
        | Ty::Any
        | Ty::Error => true,
        Ty::Sum(_) => r
            .tagged_members(t.inner())
            .is_some_and(|ms| !ms.is_empty() && ms.iter().all(|m| is_property_key(r, m))),
        _ => false,
    }
}

fn is_descriptor_shape(r: &dyn Ret, t: &Ty) -> bool {
    match t.inner() {
        Ty::Shape(d) | Ty::Iface(d) => {
            let fields = r.fields_of(*d);
            !fields.is_empty()
                && fields.iter().all(|f| {
                    matches!(
                        f.name.as_str(),
                        "value" | "writable" | "enumerable" | "configurable" | "get" | "set"
                    )
                })
        }
        Ty::Dict(_) | Ty::Unknown => true,
        _ => false,
    }
}

fn register_descriptor_types(r: &mut dyn Ret, desc: &Ty, dict_val: Option<&Ty>) {
    if let Ty::Shape(d) | Ty::Iface(d) = desc.inner() {
        for f in r.fields_of(*d) {
            if f.name == "value" {
                let _ = r.compatible(&f.ty, &Ty::Unknown);
                if let Some(v) = dict_val {
                    let _ = r.compatible(&f.ty, v);
                }
            } else if f.name == "get"
                && let Ty::Fn(g) = f.ty.inner()
            {
                let _ = r.compatible(&g.ret, &Ty::Unknown);
                if let Some(v) = dict_val {
                    let _ = r.compatible(&g.ret, v);
                }
            }
        }
    }
}

/// `Object.defineProperties(target, descriptors)`: accepts a property descriptor
/// map over objects, dictionaries, classes, or prototypes.
fn define_properties_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    let [target, props] = r.args() else {
        return Err("`Object.defineProperties` takes an object and a property descriptor map".into());
    };
    let (target, props) = (target.clone(), props.clone());
    match target.inner() {
        Ty::Shape(_) | Ty::Iface(_) | Ty::Dict(_) | Ty::Class(_) | Ty::Fn(_) | Ty::Unknown | Ty::Sum(_) | Ty::Array(_) => {}
        other => {
            return Err(format!("`Object.defineProperties` needs an object, got `{}`", r.show(other)));
        }
    }
    let is_empty_dict = matches!(target.inner(), Ty::Dict(v) if **v == Ty::Never);
    let dict_val = match target.inner() {
        Ty::Dict(_) if is_empty_dict => Some(Ty::Unknown),
        Ty::Dict(v) => Some((**v).clone()),
        _ => None,
    };
    match props.inner() {
        Ty::Shape(ps) | Ty::Iface(ps) => {
            for f in r.fields_of(*ps) {
                if !is_descriptor_shape(r, &f.ty) {
                    return Err(format!(
                        "`Object.defineProperties` property `{}` must be a property descriptor, got `{}`",
                        f.name,
                        r.show(&f.ty)
                    ));
                }
                register_descriptor_types(r, &f.ty, dict_val.as_ref());
            }
        }
        Ty::Dict(v) => {
            if !is_descriptor_shape(r, v) {
                return Err(format!(
                    "`Object.defineProperties` values must be property descriptors, got `{}`",
                    r.show(v)
                ));
            }
            register_descriptor_types(r, v, dict_val.as_ref());
        }
        Ty::Unknown => {}
        other => {
            return Err(format!(
                "`Object.defineProperties` needs a descriptor map, got `{}`",
                r.show(other)
            ));
        }
    }
    if is_empty_dict {
        Ok(Ty::Dict(Arc::new(Ty::Unknown)))
    } else {
        Ok(target)
    }
}

/// `Object.defineProperty(o, key, descriptor)` over properties whose type
/// names one value, a module's namespace: whatever the descriptor defines
/// such a property as, by a value or a getter, it already holds that value,
/// so there is nothing to store and nothing for a getter to compute. That is
/// what a table of lazily loaded modules is. Any other property is one a
/// layout cannot make an accessor of.
pub(super) fn define_property_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    let [target, key_ty, descriptor] = r.args() else {
        return Err("`Object.defineProperty` takes an object, a key and a descriptor".into());
    };
    let (target, key_ty, descriptor) = (target.clone(), key_ty.clone(), descriptor.clone());
    let key_name = r.written_name(1).or_else(|| match key_ty.inner() {
        Ty::StrLit(s) | Ty::UniqueSym(s) => Some(s.clone()),
        _ => None,
    });
    // A getter on a function, where a property is the entry of a table and
    // not a slot: the entry holds the getter and a read of the name calls it,
    // so the function's type gains an accessor of that name.
    if let (Ty::Fn(signature), Ty::Shape(d), Some(key)) = (target.inner(), descriptor.inner(), key_name.clone()) {
        let described = r.fields_of(*d);
        let getter = described.iter().find_map(|f| match (f.name.as_str(), f.ty.inner()) {
            ("get", Ty::Fn(g)) if g.params.is_empty() || g.min_args == 0 => Some(f.ty.clone()),
            _ => None,
        });
        let plain = described.iter().all(|f| matches!(f.name.as_str(), "get" | "set" | "enumerable" | "configurable"));
        if let (Some(getter), true) = (getter, plain) {
            // What the table holds it as, which every read of the name calls.
            r.compatible(&Ty::Fn(Arc::new(crate::ty::FnTy::new(Vec::new(), Ty::Unknown))), &Ty::Unknown);
            let mut fields: Vec<crate::infer::Field> = signature.properties.map(|p| ordered(r, p)).unwrap_or_default();
            let name = crate::infer::accessor_field(true, &key);
            fields.retain(|f| f.name != name && f.name != key);
            fields.push(crate::infer::Field { optional: false, name, ty: getter, repr: crate::ty::Repr::F64 });
            let mut signature = Arc::clone(signature);
            Arc::make_mut(&mut signature).properties = Some(r.intern_shape(fields));
            return Ok(Ty::Fn(signature));
        }
    }
    // `Object.defineProperty(fn, "length" | "name", { value, ... })`:
    // override the function's own non-enumerable `length` or `name` property.
    if let (Ty::Fn(_), Ty::Shape(d), Some(key)) = (target.inner(), descriptor.inner(), key_name.clone())
        && matches!(key.as_str(), "length" | "name")
    {
        let described = r.fields_of(*d);
        let value = described.iter().find(|f| f.name == "value").map(|f| f.ty.clone());
        let plain = described
            .iter()
            .all(|f| matches!(f.name.as_str(), "value" | "writable" | "enumerable" | "configurable"));
        if let (Some(val_ty), true) = (value, plain) {
            let want = if key == "length" { Ty::Num } else { Ty::Str };
            if r.compatible(&val_ty, &want) {
                let _ = r.compatible(&val_ty, &Ty::Unknown);
                return Ok(target);
            }
        }
    }
    // A getter on an interface view (or a shape backed by a view, e.g. a
    // callable interface whose backing receiver is a function behind a
    // witness): store it through the view's property-write slot under the
    // accessor key, leaving single-valued namespace properties to the no-op
    // path below.
    let viewed_target = match target.inner() {
        Ty::Iface(view) => Some(*view),
        Ty::Shape(shape) if r.uses_view(*shape) => Some(*shape),
        _ => None,
    };
    if let (Some(view), Ty::Shape(d), Some(key)) = (viewed_target, descriptor.inner(), key_name.clone()) {
        let single_valued = r
            .fields_of(view)
            .iter()
            .any(|f| f.name == key && crate::ty::single_valued(&f.ty));
        if !single_valued {
            let described = r.fields_of(*d);
            let getter = described.iter().find_map(|f| match (f.name.as_str(), f.ty.inner()) {
                ("get", Ty::Fn(g)) if g.params.is_empty() || g.min_args == 0 => Some(g.ret.clone()),
                _ => None,
            });
            let plain = described.iter().all(|f| matches!(f.name.as_str(), "get" | "set" | "enumerable" | "configurable"));
            if let (Some(ret), true) = (getter, plain) {
                r.compatible(&ret, &Ty::Unknown);
                r.compatible(&Ty::Fn(Arc::new(crate::ty::FnTy::new(Vec::new(), Ty::Unknown))), &Ty::Unknown);
                return Ok(target);
            }
        }
    }
    // A plain data descriptor `{ value, writable: true, enumerable: true,
    // configurable: true }` on a record is an ordinary entry write (supporting
    // string, number, and symbol keys).
    if let (Ty::Dict(v), Ty::Shape(d)) = (target.inner(), descriptor.inner()) {
        let described = r.fields_of(*d);
        let value = described.iter().find(|f| f.name == "value").map(|f| f.ty.clone());
        let plain = described.iter().all(|f| matches!(f.name.as_str(), "value" | "writable" | "enumerable" | "configurable"));
        let all_true = {
            let flag_true = |name: &str| {
                r.written_opt(2, name).as_deref() == Some("true")
                    || described.iter().any(|f| f.name == name && f.ty == Ty::BoolLit(true))
            };
            flag_true("writable") && flag_true("enumerable") && flag_true("configurable")
        };
        if let (Some(val_ty), true, true) = (value, plain, all_true) {
            if !is_property_key(r, &key_ty) {
                return Err(format!(
                    "`Object.defineProperty` on a record needs a string, number, or symbol key, found `{}`",
                    r.show(&key_ty)
                ));
            }
            if !r.compatible(&val_ty, v) {
                return Err(format!(
                    "record holds `{}`, and the descriptor defines it as `{}`",
                    r.show(v),
                    r.show(&val_ty)
                ));
            }
            return Ok(target);
        }
    }
    // A plain writable+enumerable+configurable data descriptor on an open
    // `object` (`Ty::Sum` of `Dict | Array | Described`, or `Ty::Unknown`):
    // dispatches at runtime by the target's tag (`Dict` -> entry write, `Fn`
    // -> `ts_fn_define_prop`, etc.).
    let is_open_target = is_open_object_ty(r, &target)
        || (matches!(target.inner(), Ty::Sum(_))
            && r.tagged_members(target.inner()).is_some_and(|ms| {
                !ms.is_empty()
                    && ms.iter().all(|m| {
                        matches!(
                            m,
                            Ty::Dict(_) | Ty::Fn(_) | Ty::Iface(_) | Ty::Shape(_) | Ty::Described | Ty::Array(_)
                        )
                    })
            }));
    if is_open_target && let Ty::Shape(d) = descriptor.inner() {
        let described = r.fields_of(*d);
        let value = described.iter().find(|f| f.name == "value").map(|f| f.ty.clone());
        let plain = described.iter().all(|f| matches!(f.name.as_str(), "value" | "writable" | "enumerable" | "configurable"));
        let all_true = {
            let flag_true = |name: &str| {
                r.written_opt(2, name).as_deref() == Some("true")
                    || described.iter().any(|f| f.name == name && f.ty == Ty::BoolLit(true))
            };
            flag_true("writable") && flag_true("enumerable") && flag_true("configurable")
        };
        if let (Some(val_ty), true, true) = (value, plain, all_true) {
            if !is_property_key(r, &key_ty) {
                return Err(format!(
                    "`Object.defineProperty` on an object needs a string, number, or symbol key, found `{}`",
                    r.show(&key_ty)
                ));
            }
            let _ = r.compatible(&val_ty, &Ty::Unknown);
            return Ok(target);
        }
    }
    // `Object.defineProperty` with a getter or general `PropertyDescriptor` on
    // a `Dict`, `Array`, open `object`, or `Sum` of `Array | Dict | Shape | ...`
    // (e.g. `Formatter.ts`'s `redactingView`).
    let is_dynamic_target = matches!(target.inner(), Ty::Dict(_) | Ty::Array(_)) || is_open_target;
    if is_dynamic_target && is_descriptor_shape(r, &descriptor) {
        if !is_property_key(r, &key_ty) {
            return Err(format!(
                "`Object.defineProperty` on an object needs a string, number, or symbol key, found `{}`",
                r.show(&key_ty)
            ));
        }
        let dict_val = match target.inner() {
            Ty::Dict(v) => Some((**v).clone()),
            _ => None,
        };
        register_descriptor_types(r, &descriptor, dict_val.as_ref());
        return Ok(target);
    }
    // `Object.defineProperty(this, slot, desc)` where `slot` is a `StrSet` (or
    // `StrLit`) whose every literal is a declared optional field on `this`:
    // lowers via a string-switch field store (accepting both `{ value, ... }`
    // and `PropertyDescriptor` with or without `value`).
    if let (Ty::Shape(i) | Ty::Iface(i), true) = (target.inner(), is_descriptor_shape(r, &descriptor)) {
        let names: Option<Vec<String>> = match key_ty.inner() {
            Ty::StrSet(ns) if !ns.is_empty() => Some(ns.clone()),
            Ty::StrLit(s) => Some(vec![s.clone()]),
            _ => key_name.clone().map(|s| vec![s]),
        };
        if let Some(names) = names {
            let value = match descriptor.inner() {
                Ty::Shape(d) | Ty::Iface(d) => {
                    r.fields_of(*d).into_iter().find(|f| f.name == "value").map(|f| f.ty)
                }
                _ => None,
            };
            let fields = r.fields_of(*i);
            let all_opt_fields = names.iter().all(|name| {
                fields.iter().any(|f| {
                    f.name == *name
                        && f.may_be_absent()
                        && value.as_ref().is_none_or(|vt| r.compatible(vt, &f.ty))
                })
            });
            if all_opt_fields {
                return Ok(target);
            }
        }
    }
    // `Object.defineProperty(err, key, { value })` on a class (including `Error`,
    // which stores extra own properties in the runtime error-property side-table)
    // or a discriminated union of layouts/classes.
    if matches!(target.inner(), Ty::Class(_) | Ty::Union(_))
        && is_descriptor_shape(r, &descriptor)
        && is_property_key(r, &key_ty)
    {
        register_descriptor_types(r, &descriptor, None);
        return Ok(target);
    }
    // `Object.defineProperty(fn, key, { value, ... })`: attach a data property
    // to a function dynamically under an arbitrary property key.
    if let (Ty::Fn(_), Ty::Shape(d) | Ty::Iface(d)) = (target.inner(), descriptor.inner())
        && is_property_key(r, &key_ty)
    {
        let described = r.fields_of(*d);
        let value = described.iter().find(|f| f.name == "value").map(|f| f.ty.clone());
        let plain = described
            .iter()
            .all(|f| matches!(f.name.as_str(), "value" | "writable" | "enumerable" | "configurable"));
        if let (Some(val_ty), true) = (value, plain) {
            let _ = r.compatible(&val_ty, &Ty::Unknown);
            return Ok(target);
        }
    }
    let fields = match target.inner() {
        Ty::Shape(i) | Ty::Iface(i) => r.fields_of(*i),
        _ => return Err(format!("`Object.defineProperty` is declared and not built: {DESCRIPTOR}")),
    };
    let named: Vec<crate::infer::Field> = match key_name {
        Some(key) => fields.into_iter().filter(|f| f.name == key).collect(),
        None => fields,
    };
    if named.is_empty() || !named.iter().all(|f| crate::ty::single_valued(&f.ty)) {
        // A `PropertyDescriptor` (e.g. a cache accessor) defined on a prototype
        // shape object (`ProtoUtc`, etc.): accept and evaluate for side effects.
        if is_descriptor_shape(r, &descriptor) && is_property_key(r, &key_ty) {
            register_descriptor_types(r, &descriptor, None);
            return Ok(target);
        }
        return Err(format!("`Object.defineProperty` is declared and not built: {DESCRIPTOR}"));
    }
    let Ty::Shape(d) = descriptor.inner() else {
        return Err("a property's descriptor is an object written at the call".into());
    };
    let described = r.fields_of(*d);
    let defined = described.iter().find_map(|f| match (f.name.as_str(), f.ty.inner()) {
        ("value", t) => Some(t.clone()),
        ("get", Ty::Fn(g)) => Some(g.ret.clone()),
        _ => None,
    });
    if let Some(t) = defined {
        for f in &named {
            if !r.compatible(&t, &f.ty) {
                return Err(format!("`{}` holds a `{}`, and the descriptor defines it as a `{}`", f.name, r.show(&f.ty), r.show(&t)));
            }
        }
    }
    Ok(target)
}

fn get_prototype_of_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    if let Some(arg) = r.args().first().cloned()
        && matches!(arg.inner(), Ty::Unknown | Ty::Any | Ty::Sum(_) | Ty::Union(_) | Ty::Iface(_))
    {
        let _ = r.compatible(&arg, &Ty::Unknown);
    }
    Ok(Ty::Any)
}

/// `Object.create(null)`, which `tsc` types as `any`: a record of what the
/// place it is written wants. Also accepts prototype values returned by
/// `Object.getPrototypeOf(x)` or object/class/shape prototypes.
fn create_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    let null_create = matches!(r.args(), [Ty::Null])
        || matches!(r.args(), [Ty::Null, second] if matches!(second.inner(), Ty::Undef | Ty::Void));
    if !null_create {
        if let Some(proto) = r.args().first().cloned()
            && r.args().len() <= 2
            && matches!(
                proto.inner(),
                Ty::Unknown
                    | Ty::Shape(_)
                    | Ty::Iface(_)
                    | Ty::Dict(_)
                    | Ty::Class(_)
                    | Ty::Sum(_)
                    | Ty::Union(_)
                    | Ty::Fn(_)
            )
        {
            let _ = r.compatible(&proto, &Ty::Unknown);
            return Ok(match r.wanted().as_ref().map(Ty::inner) {
                Some(t @ (Ty::Dict(_) | Ty::Class(_) | Ty::Shape(_) | Ty::Iface(_))) => t.clone(),
                _ => Ty::Any,
            });
        }
        return Err(format!("`Object.create` is declared and not built: {PROTO}"));
    }
    // Nothing yet decides what it holds where no place says: an empty
    // record of `never`, which what fills it first decides.
    Ok(match r.wanted().as_ref().map(Ty::inner) {
        Some(t @ Ty::Dict(_)) => t.clone(),
        // Where an `unknown` is wanted, the record the cell holds, which is
        // what an object read back out of one is read as.
        Some(Ty::Unknown) => Ty::Dict(Arc::new(Ty::Unknown)),
        // A union of records, of which an empty table is the record of either.
        Some(t @ Ty::Sum(_)) if let Some(either) = r.record_of_either(t) => either,
        // A layout every field of which may be absent, which an empty object
        // is one of: the same fields made without a prototype, which is the
        // layout's twin interned apart from it.
        Some(Ty::Shape(i)) => {
            let fields = r.fields_of(*i);
            if !fields.iter().all(|f| f.may_be_absent()) {
                return Err(format!(
                    "`Object.create(null)` is an empty object, and a `{}` has fields it must hold",
                    r.show(&Ty::Shape(*i))
                ));
            }
            Ty::Shape(r.intern_row(fields))
        }
        _ => Ty::Dict(Arc::new(Ty::Never)),
    })
}

/// The layout the argument is, or the message saying it is not one.
fn shape_of(r: &dyn Ret, what: &str) -> Result<Vec<crate::infer::Field>, String> {
    let Some(t) = r.args().first() else {
        return Err(format!("`Object.{what}` needs an argument"));
    };
    let Ty::Shape(i) = t.inner() else {
        return Err(format!("`Object.{what}` needs an object, got `{}`", r.show(t)));
    };
    Ok(r.fields_of(*i))
}

/// The value type of a record argument, where the argument is one.
///
/// A record answers all three of these the way an object does, because its
/// entries *are* its properties. That is the whole reason it is not a `Map`:
/// over a map these answer nothing, and a program cannot be given both.
fn dict_value(r: &dyn Ret) -> Option<Ty> {
    match r.args().first().map(Ty::inner) {
        Some(Ty::Dict(v)) => Some((**v).clone()),
        _ => None,
    }
}

/// The one type every field has, for the two members that answer in terms of
/// the values rather than the names. A layout whose fields disagree is `any`,
/// which is `tsc`'s answer for an interface: its declaration has no index
/// signature for the values to be read through.
fn one_field_ty(r: &mut dyn Ret, what: &str) -> Result<Ty, String> {
    if let Some(v) = dict_value(r) {
        return Ok(v);
    }
    if open_arg(r) {
        return Ok(Ty::Unknown);
    }
    match r.args().first().map(Ty::inner) {
        Some(Ty::Unknown) => {
            return Ok(if matches!(r.args().first(), Some(Ty::Any)) { Ty::Any } else { Ty::Unknown });
        }
        // A function's own properties are whatever a program set on it, which is
        // `tsc`'s `any` too. An interface view holds whatever its backing value does.
        Some(Ty::Fn(_) | Ty::Iface(_)) => return Ok(Ty::Any),
        Some(Ty::Array(e)) => return Ok((**e).clone()),
        Some(Ty::Str | Ty::StrLit(_) | Ty::StrSet(_)) => return Ok(Ty::Str),
        Some(Ty::TypedArray(p)) => return Ok(p.elem_ty()),
        Some(Ty::Class(name)) => {
            let name = name.clone();
            if r.has_class(&name) {
                r.observe_class_properties(&name);
                return Ok(Ty::Any);
            }
        }
        Some(t @ (Ty::Sum(_) | Ty::Union(_))) => {
            let t = t.clone();
            if matches!(t, Ty::Sum(_))
                && let Some(members) = r.tagged_members(&t)
            {
                for m in &members {
                    match m {
                        Ty::Class(name) if r.has_class(name) => {
                            r.observe_class_properties(name);
                        }
                        Ty::Shape(idx) => {
                            for f in r.fields_of(*idx) {
                                let _ = r.compatible(&f.ty, &Ty::Any);
                            }
                        }
                        Ty::Dict(v) => {
                            let _ = r.compatible(v, &Ty::Any);
                        }
                        Ty::Array(e) => {
                            let _ = r.compatible(e, &Ty::Any);
                        }
                        Ty::Described => {
                            let _ = r.compatible(&t, &Ty::Unknown);
                        }
                        _ => {}
                    }
                }
            }
            return Ok(Ty::Any);
        }
        _ => {}
    }
    let fields = shape_of(r, what)?;
    match fields.first().map(|f| f.ty.clone()) {
        Some(ft) if fields.iter().all(|f| f.ty == ft) => Ok(ft),
        // Properties of one type of which some may be left out, which is the
        // type with the absence in it: `{ a: number; b?: number }` holds
        // numbers, and an `undefined` wherever `b` was written as one.
        Some(ft) if fields.iter().all(|f| f.ty.inner() == ft.inner()) => Ok(ft.inner().clone().opt()),
        _ => Ok(Ty::Any),
    }
}

fn has_own_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    match r.args().first().map(Ty::inner) {
        Some(
            Ty::Shape(_)
            | Ty::Iface(_)
            | Ty::Dict(_)
            | Ty::Fn(_)
            | Ty::Union(_)
            | Ty::Sum(_)
            | Ty::Unknown
            | Ty::Class(_)
            | Ty::Array(_)
            | Ty::Tuple(_)
            | Ty::Str
            | Ty::StrLit(_)
            | Ty::StrSet(_)
            | Ty::TypedArray(_),
        ) => Ok(Ty::Bool),
        // A `Map` is not an object with those keys as properties, and node
        // answers `false` for every one of them. Refusing says so; answering
        // would be the wrong half of a divergence nobody would look for.
        Some(t) => Err(format!("`Object.hasOwn` needs an object, got `{}`", r.show(t))),
        None => Err("`Object.hasOwn` needs an object and a property name".into()),
    }
}

/// What `call` and `apply` answer, which is what the function itself does.
///
/// The arity is the receiver's own, so the lowering writes the call out from
/// it. A signature that is a rest has one parameter and it is the array, which
/// is `Function`'s shape and so `pipe`'s.
fn applied_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    let Ty::Fn(f) = r.recv().inner().clone() else {
        return Err("`call` and `apply` are on a function".into());
    };
    if let (Some(this), Some(given)) = (&f.this_param, r.args().first().cloned())
        && **this == Ty::Any
        && !matches!(given.inner(), Ty::Undef | Ty::Null | Ty::Void)
    {
        let box_ty = if *given.inner() == Ty::Regex { Ty::RegExp } else { given };
        let _ = r.compatible(&box_ty, &Ty::Unknown);
    }
    Ok(f.ret.clone())
}

/// `f.bind(this, ...args)`: `f` less the parameters the written arguments
/// fill, and with no receiver left to take.
fn bind_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    let Ty::Fn(f) = r.recv().inner().clone() else {
        return Err("`bind` is on a function".into());
    };
    let args = r.args().to_vec();
    if let (Some(this), Some(given)) = (&f.this_param, args.first())
        && !matches!(given.inner(), Ty::Undef | Ty::Null | Ty::Void)
        && !r.compatible(given, this)
    {
        return Err(format!("`bind` hands this function a `{given}` as `this`, and it reads a `{this}`"));
    }
    let partial = args.len().saturating_sub(1);
    let fixed = f.params.len() - usize::from(f.rest);
    if partial > fixed {
        return Err("`bind` with arguments that reach a rest parameter is not built".into());
    }
    for (given, want) in args.iter().skip(1).zip(&f.params) {
        if !r.compatible(given, want) {
            return Err(format!("`bind` passes a `{given}` where the function takes a `{want}`"));
        }
    }
    let mut out = crate::ty::FnTy::with_rest(
        f.params[partial..].to_vec(),
        f.ret.clone(),
        f.min_args.saturating_sub(partial),
        f.rest,
    );
    out.this_param = None;
    Ok(Ty::Fn(Arc::new(out)))
}

/// An `unknown` narrowed to an object, or an `object`: a record, an array
/// or a described box, each read as a record of `unknown`, an array's keys
/// being its indices.
pub fn open_object(members: &[Ty]) -> bool {
    !members.is_empty()
        && members.iter().all(|m| {
            matches!(m, Ty::Described) || matches!(m, Ty::Dict(v) | Ty::Array(v) if **v == Ty::Unknown)
        })
}

fn open_arg(r: &dyn Ret) -> bool {
    let Some(t) = r.args().first() else { return false };
    matches!(t.inner(), Ty::Sum(_)) && r.tagged_members(t.inner()).is_some_and(|ms| open_object(&ms))
}

/// A union every member of which has properties: its keys are those of
/// whichever member the value holds.
fn union_of_objects(r: &dyn Ret) -> bool {
    match r.args().first().map(Ty::inner) {
        Some(Ty::Union(_)) => true,
        Some(t @ Ty::Sum(_)) => r.tagged_members(t).is_some_and(|ms| {
            ms.iter().all(|m| matches!(m, Ty::Shape(_) | Ty::Class(_) | Ty::Iface(_) | Ty::Dict(_) | Ty::Fn(_)))
        }),
        _ => false,
    }
}

fn keys_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    if let Some(t) = r.args().first().map(|a| a.inner().clone())
        && matches!(t, Ty::Sum(_))
        && let Some(members) = r.tagged_members(&t)
    {
        for m in &members {
            if let Ty::Class(name) = m
                && r.has_class(name)
            {
                r.observe_class_properties(name);
            }
        }
    }
    if open_arg(r) || union_of_objects(r) {
        return Ok(Ty::Array(Arc::new(Ty::Str)));
    }
    match r.args().first().map(Ty::inner) {
        Some(
            Ty::Unknown
            | Ty::Iface(_)
            | Ty::Fn(_)
            | Ty::Dict(_)
            | Ty::Array(_)
            | Ty::Tuple(_)
            | Ty::TypedArray(_)
            | Ty::Str
            | Ty::StrLit(_)
            | Ty::StrSet(_)
            | Ty::Sum(_),
        ) => {
            return Ok(Ty::Array(Arc::new(Ty::Str)));
        }
        Some(Ty::Class(name)) => {
            let name = name.clone();
            if r.has_class(&name) {
                r.observe_class_properties(&name);
                return Ok(Ty::Array(Arc::new(Ty::Str)));
            }
        }
        _ => {}
    }
    shape_of(r, "keys")?;
    Ok(Ty::Array(Arc::new(Ty::Str)))
}

fn values_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    Ok(Ty::Array(Arc::new(one_field_ty(r, "values")?)))
}

fn entries_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    let ft = one_field_ty(r, "entries")?;
    Ok(Ty::Array(Arc::new(Ty::tuple(vec![Ty::Str, ft]))))
}

fn is_open_object_ty(r: &dyn Ret, t: &Ty) -> bool {
    matches!(t.inner(), Ty::Unknown)
        || (matches!(t.inner(), Ty::Sum(_))
            && r.tagged_members(t.inner()).is_some_and(|ms| open_object(&ms)))
}

/// `Object.assign(target, ...sources)`.
///
/// The mutating form is the one node's semantics are visible in, and it is
/// exactly the one where every source property is already on the target: the
/// stores land in the object the caller is holding and the answer is that same
/// object. Where a source brings a property the target has not got, the answer
/// is the merged layout, and the lowering is what insists the target was
/// written at the call, since a new object where node mutated the caller's is
/// the divergence this pair of forms exists to avoid.
fn assign_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    let args = r.args().to_vec();
    for source in args.iter().skip(1) {
        if let Ty::Class(name) = source.inner() { r.observe_class_properties(name); }
    }
    let Some(target) = args.first() else {
        return Err("`Object.assign` needs a target".into());
    };
    // An empty record nothing has decided the values of yet,
    // `Object.create(null)`, takes the records copied into it. So does `{}`
    // where only records are copied into it, which is `{} & Record<K, V>` to
    // `tsc` and is the record.
    let records = args[1..].iter().all(|s| matches!(s.inner(), Ty::Dict(_) | Ty::Null | Ty::Undef | Ty::Void))
        && args[1..].iter().any(|s| matches!(s.inner(), Ty::Dict(_)));
    let undecided = match target.inner() {
        Ty::Dict(value) => **value == Ty::Never,
        Ty::Shape(si) => records && r.fields_of(*si).is_empty(),
        _ => false,
    };
    if undecided {
        let mut held: Option<Ty> = None;
        for source in &args[1..] {
            match source.inner() {
                Ty::Null | Ty::Undef | Ty::Void => {}
                Ty::Dict(v) if held.as_ref().is_none_or(|h| h == &**v) => held = Some((**v).clone()),
                _ => return Err(format!("`Object.assign` into an empty record takes records holding one type; got `{source}`")),
            }
        }
        return Ok(Ty::Dict(Arc::new(held.unwrap_or(Ty::Never))));
    }
    if let Ty::Dict(value) = target.inner() {
        for source in &args[1..] {
            if let Ty::Indexed { value: sv, .. } = source.peel_opt() {
                if r.compatible(sv, value) {
                    let _ = r.compatible(sv, &Ty::Unknown);
                    continue;
                }
                return Err(format!("`Object.assign` into `{target}` needs records with the same value type, or an object whose properties are values it holds; got `{source}`"));
            }
            match source.inner() {
                Ty::Null | Ty::Undef | Ty::Void => {}
                Ty::Dict(other) if other == value => {}
                // A layout's properties are set on the record one at a time,
                // each converted to what the record holds.
                Ty::Shape(si) if r.fields_of(*si).iter().all(|f| r.compatible(f.ty.inner(), value)) => {}
                _ if is_open_object_ty(r, source) && matches!(value.inner(), Ty::Unknown) => {
                    let _ = r.compatible(source, &Ty::Unknown);
                }
                _ => return Err(format!("`Object.assign` into `{target}` needs records with the same value type, or an object whose properties are values it holds; got `{source}`")),
            }
        }
        return Ok(target.clone());
    }
    if is_open_object_ty(r, target) {
        let _ = r.compatible(target, &Ty::Unknown);
        for source in &args[1..] {
            let _ = r.compatible(source, &Ty::Unknown);
        }
        return Ok(target.clone());
    }
    if let Ty::Indexed { value, .. } = target.peel_opt() {
        let _ = r.compatible(value, &Ty::Unknown);
        for source in &args[1..] {
            if let Ty::Indexed { value: sv, .. } = source.peel_opt() {
                if r.compatible(sv, value) {
                    let _ = r.compatible(sv, &Ty::Unknown);
                    continue;
                }
                return Err(format!("`Object.assign` into `{target}` needs records with the same value type, or an object whose properties are values it holds; got `{source}`"));
            }
            match source.inner() {
                Ty::Null | Ty::Undef | Ty::Void => {}
                Ty::Dict(sv) if r.compatible(sv, value) => {
                    let _ = r.compatible(sv, &Ty::Unknown);
                }
                Ty::Shape(si)
                    if r.fields_of(*si)
                        .iter()
                        .filter(|f| !f.name.starts_with("@@"))
                        .all(|f| r.compatible(f.ty.inner(), value)) =>
                {
                    for f in r.fields_of(*si) {
                        if !f.name.starts_with("@@") {
                            let _ = r.compatible(&f.ty, &Ty::Unknown);
                        }
                    }
                }
                _ if is_open_object_ty(r, source) && matches!(value.inner(), Ty::Unknown | Ty::Any) => {
                    let _ = r.compatible(source, &Ty::Unknown);
                }
                _ => return Err(format!("`Object.assign` into `{target}` needs records with the same value type, or an object whose properties are values it holds; got `{source}`")),
            }
        }
        return Ok(target.clone());
    }
    if matches!(target.inner(), Ty::Shape(si) if r.fields_of(*si).is_empty())
        && args[1..].iter().any(|s| is_open_object_ty(r, s))
    {
        for source in &args[1..] {
            let _ = r.compatible(source, &Ty::Unknown);
        }
        return Ok(Ty::Dict(Arc::new(Ty::Unknown)));
    }
    // A class's layout is declared and cannot grow a property, so the merged
    // form does not arise for one: either every source fits, and this is the
    // mutating form, or the lowering names the property that does not. Its
    // fields are not something a rule can reach for either, `Ret` answering
    // for structural layouts alone.
    if let Ty::Class(cname) = target.inner() {
        let is_error = cname == "Error" || cname.ends_with("Error");
        for source in &args[1..] {
            if is_error && let Ty::Shape(si) | Ty::Iface(si) = source.inner() {
                for field in r.fields_of(*si) {
                    let _ = r.compatible(&field.ty, &Ty::Unknown);
                }
            } else if let Ty::Dict(v) = source.inner() {
                let _ = r.compatible(v, &Ty::Unknown);
            }
        }
        return Ok(target.clone());
    }
    if args[1..].iter().any(|s| matches!(s.inner(), Ty::Class(_))) {
        return Ok(target.clone());
    }
    if let Ty::Array(elem) = target.inner() {
        let mut all_ok = true;
        for source in &args[1..] {
            match source.inner() {
                Ty::Null | Ty::Undef | Ty::Void => {}
                Ty::Dict(sv) if r.compatible(sv, elem) || matches!(elem.inner(), Ty::Any | Ty::Unknown) => {
                    let _ = r.compatible(sv, &Ty::Unknown);
                    let _ = r.compatible(elem, &Ty::Unknown);
                }
                Ty::Array(se) if r.compatible(se, elem) => {}
                s if matches!(elem.inner(), Ty::Any | Ty::Unknown)
                    && (is_open_object_ty(r, s)
                        || matches!(s, Ty::Shape(_) | Ty::Iface(_) | Ty::Sum(_))) =>
                {
                    let _ = r.compatible(source, &Ty::Unknown);
                    let _ = r.compatible(elem, &Ty::Unknown);
                    if let Ty::Shape(si) | Ty::Iface(si) = s {
                        for field in r.fields_of(*si) {
                            if field.name.parse::<u32>().is_ok() {
                                let _ = r.compatible(&field.ty, &Ty::Unknown);
                            }
                        }
                    }
                }
                _ => {
                    all_ok = false;
                    break;
                }
            }
        }
        if all_ok {
            return Ok(target.clone());
        }
    }
    let ti = match target.inner() {
        Ty::Shape(ti) | Ty::Iface(ti) => Some(*ti),
        Ty::Fn(signature) => signature.properties,
        _ => return Err(format!("`Object.assign` needs an object with a declared layout, got `{target}`")),
    };
    let mut sources = Vec::new();
    for (n, s) in args.iter().enumerate().skip(1) {
        let (Ty::Shape(si) | Ty::Iface(si)) = s.inner() else {
            return Err(format!(
                "`Object.assign`'s argument {n} needs an object with a declared layout, got `{s}`"
            ));
        };
        sources.push(*si);
        if matches!(target.inner(), Ty::Fn(_)) {
            for field in r.fields_of(*si) {
                if !r.compatible(&field.ty, &Ty::Unknown) {
                    return Err(format!("function property `{}` cannot yet store `{}`", field.name, field.ty));
                }
            }
        }
    }
    let tfields = ti.map(|ti| r.fields_of(ti)).unwrap_or_default();
    let fits = |r: &dyn Ret, si: u32| {
        r.fields_of(si)
            .iter()
            .all(|f| tfields.iter().any(|g| g.name == f.name && g.ty == f.ty))
    };
    if sources.iter().all(|si| fits(r, *si)) {
        return Ok(target.clone());
    }
    let mut fields: Vec<crate::infer::Field> = Vec::new();
    for sh in ti.into_iter().chain(sources) {
        for f in ordered(r, sh) {
            match fields.iter_mut().find(|g| g.name == f.name) {
                Some(g) => *g = f,
                None => fields.push(f),
            }
        }
    }
    let properties = r.intern_shape(fields);
    if let Ty::Fn(signature) = target.inner() {
        let mut signature = Arc::clone(signature);
        Arc::make_mut(&mut signature).properties = Some(properties);
        Ok(Ty::Fn(signature))
    } else if matches!(target.inner(), Ty::Iface(_)) {
        Ok(Ty::Iface(properties))
    } else {
        Ok(Ty::Shape(properties))
    }
}

/// A layout's fields in the order it enumerates them, which is the order the
/// merged one has to be interned in.
fn ordered(r: &dyn Ret, shape: u32) -> Vec<crate::infer::Field> {
    let fields = r.fields_of(shape);
    let keys = r.keys_of(shape);
    if keys.is_empty() {
        return fields;
    }
    keys.iter().filter_map(|k| fields.iter().find(|f| &f.name == k).cloned()).collect()
}

/// `Object.fromEntries(entries)`, which answers a record and not a layout: the
/// keys are whatever the array holds and nothing knows them until it runs.
fn from_entries_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    let Some(t) = r.args().first() else {
        return Err("`Object.fromEntries` needs an array of pairs".into());
    };
    // A `Map` is what `Object.fromEntries` is most often handed, and a `Dict`
    // is the same runtime object under the other type, so the answer is its
    // value type and the copy is the table's own shape.
    if let Ty::Map(k, v) = t.inner() {
        // A map of anything is one narrowed out of an `unknown`, whose keys
        // are whatever they turn out to be: the names are their string forms,
        // as they are for any key JavaScript is handed.
        if !matches!(k.inner(), Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) | Ty::Unknown | Ty::Any) {
            return Err(format!("`Object.fromEntries` needs string keys, got `{k}`"));
        }
        return Ok(Ty::Dict(Arc::clone(v)));
    }
    // Any other iterable of pairs, read as the array `[...t]` would build.
    let walked = match t.inner() {
        Ty::Headers | Ty::SearchParams => Some(Ty::tuple(vec![Ty::Str, Ty::Str])),
        Ty::FormData(value) => Some(Ty::tuple(vec![Ty::Str, Ty::Sum(*value)])),
        Ty::Iter(e) | Ty::Gen(e, ..) | Ty::Set(e) => Some((**e).clone()),
        _ => None,
    };
    let walked = walked.map(|e| Ty::Array(Arc::new(e)));
    let t = walked.as_ref().unwrap_or(t);
    let Ty::Array(e) = t.inner() else {
        return Err(format!("`Object.fromEntries` needs an array of pairs, got `{}`", r.show(t)));
    };
    // A pair written as an array literal with nothing to say it is a tuple is
    // an array of what its two elements join to, which is what `tsc` reads
    // `.map(([k, v]) => [k.toUpperCase(), v + 1])` as: the name is the first
    // element as a string and the value is the second at that joined type.
    //
    // Where the two halves are of different types that joined type holds
    // the keys as well, and `tsc` reads the call as `any`: the pair is no
    // tuple, so the overload that says what the values are does not match.
    // The answer is then an `any` holding the record, which goes wherever
    // an `any` does and is asked what each value is where one is read.
    if let Ty::Array(both) = e.inner() {
        if matches!(both.inner(), Ty::Sum(_)) {
            return Ok(Ty::Any);
        }
        return Ok(Ty::Dict(Arc::clone(both)));
    }
    let Ty::Tuple(pair) = e.inner() else {
        return Err(format!("`Object.fromEntries` needs an array of pairs, got `{}`", r.show(t)));
    };
    let [k, v] = pair.as_slice() else {
        return Err(format!("`Object.fromEntries` needs an array of pairs, got `{}`", r.show(t)));
    };
    if !matches!(k.inner(), Ty::Str | Ty::StrLit(_) | Ty::StrSet(_)) {
        return Err(format!("`Object.fromEntries` needs string keys, got `{k}`"));
    }
    Ok(Ty::Dict(Arc::new(v.clone())))
}

/// Element type of an iterable handed to `Object.groupBy` / `Map.groupBy`.
pub(super) fn iterable_elem(t: &Ty) -> Option<Ty> {
    Some(match t.inner() {
        Ty::Array(e) | Ty::Set(e) | Ty::Iter(e) | Ty::Gen(e, ..) => (**e).clone(),
        Ty::TypedArray(p) => p.elem_ty(),
        Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) | Ty::MatchResult | Ty::TemplateStrings => Ty::Str,
        Ty::Map(k, v) => Ty::tuple(vec![(**k).clone(), (**v).clone()]),
        Ty::Headers | Ty::SearchParams => Ty::tuple(vec![Ty::Str, Ty::Str]),
        Ty::FormData(value) => Ty::tuple(vec![Ty::Str, Ty::Sum(*value)]),
        Ty::Tuple(items) if !items.is_empty() && items.iter().all(|x| x == &items[0]) => {
            items[0].clone()
        }
        _ => return None,
    })
}

/// Parameter hint for `Object.groupBy` and `Map.groupBy`: infer callback
/// `(item, index)` from the iterable's element type.
pub(super) fn group_by_params(args: &[Ty], _: &[Ty], _: Option<&Ty>) -> Vec<Ty> {
    let elem = args.first().and_then(iterable_elem).unwrap_or(Ty::Unknown);
    vec![
        Ty::Undef,
        Ty::Fn(Arc::new(crate::ty::FnTy::new(vec![elem, Ty::Num], Ty::Never))),
    ]
}

fn object_group_by_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    let Some(first) = r.args().first() else {
        return Err("`Object.groupBy` needs an iterable and a callback".into());
    };
    let Some(elem) = iterable_elem(first) else {
        return Err(format!("`Object.groupBy` needs an iterable, got `{}`", r.show(first)));
    };
    let Some(cb) = r.args().get(1) else {
        return Err("`Object.groupBy` needs a callback".into());
    };
    let Ty::Fn(f) = cb.inner() else {
        return Err(format!("`Object.groupBy` callback must be a function, got `{}`", r.show(cb)));
    };
    if matches!(f.ret.inner(), Ty::Void) {
        return Err("`Object.groupBy` callback must return a property key".into());
    }
    Ok(Ty::Dict(Arc::new(Ty::Array(Arc::new(elem)))))
}

fn proto_value_of_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    Ok(r.recv().clone())
}

pub(super) fn map_group_by_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    let Some(first) = r.args().first() else {
        return Err("`Map.groupBy` needs an iterable and a callback".into());
    };
    let Some(elem) = iterable_elem(first) else {
        return Err(format!("`Map.groupBy` needs an iterable, got `{}`", r.show(first)));
    };
    let Some(cb) = r.args().get(1) else {
        return Err("`Map.groupBy` needs a callback".into());
    };
    let Ty::Fn(f) = cb.inner() else {
        return Err(format!("`Map.groupBy` callback must be a function, got `{}`", r.show(cb)));
    };
    let k = match f.ret.inner() {
        Ty::StrLit(_) | Ty::StrSet(_) => Ty::Str,
        Ty::NumSet(_) => Ty::Num,
        Ty::BoolLit(_) => Ty::Bool,
        _ => f.ret.clone(),
    };
    Ok(Ty::Map(Arc::new(k), Arc::new(Ty::Array(Arc::new(elem)))))
}
