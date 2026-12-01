//! `Reflect`, which is `Object`'s statics with the property name as an
//! argument.
//!
//! Two of the five are that literally: `has` and `ownKeys` hand
//! their work to `object_static`, so the enumeration order and the presence
//! word are handled once rather than twice.

use std::sync::Arc;
use super::super::*;
use super::Cx;

impl<'a> Builder<'a> {
    /// The object and the property name every one of these starts with.
    fn reflect_target(
        &mut self,
        cx: &Cx<'a>,
        want_name: bool,
    ) -> R<(Operand, Ty, Option<String>)> {
        let Some(oe) = cx.call.arguments.first().and_then(|a| a.as_expression()) else {
            return err(self.file, cx.span, format!("`Reflect.{}` needs an object", cx.name()));
        };
        let (rv, ot, or_) = self.expr(oe)?;
        let o = self.materialise(rv, ot.clone(), or_);
        if !want_name {
            return Ok((o, ot, None));
        }
        let name = match cx.call.arguments.get(1).and_then(|a| a.as_expression()) {
            Some(Expression::StringLiteral(s)) => Some(s.value.to_string()),
            _ => None,
        };
        Ok((o, ot, name))
    }

    /// Where a named property of a layout lives, and what it holds.
    fn reflect_field(
        &mut self,
        ot: &Ty,
        o: &Operand,
        name: &str,
        span: Span,
    ) -> R<(Place, crate::infer::Field, u32)> {
        let Ty::Shape(i) = ot.inner().clone() else {
            return err(self.file, span, format!("this needs an object with a declared layout, got `{ot}`"));
        };
        let Some(shape) = self.a.shapes.get(i as usize).cloned() else {
            return err(self.file, span, "unknown object layout");
        };
        let Some(at) = shape.fields.iter().position(|f| f.name == name) else {
            return err(self.file, span, format!("this layout has no property `{name}`"));
        };
        let Some(base) = o.local() else {
            return err(self.file, span, "this object is not supported yet in the MIR builder");
        };
        Ok((
            Place::Field { base, index: at as u32, owner: FieldOwner::Shape(i) },
            shape.fields[at].clone(),
            at as u32,
        ))
    }
}

pub fn statik<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    match cx.name() {
        // The same question and the same answer, so the same lowering: an own
        // property is the only kind there is here, which is what makes
        // `ownKeys` and `Object.keys` one list rather than two.
        "has" => b.object_static(cx.call, "hasOwn", cx.ty, cx.repr),
        "ownKeys" => {
            if cx.call.arguments.first().and_then(|a| a.as_expression())
                .is_some_and(|e| matches!(b.node_ty(e.node_id()).inner(), Ty::Class(_)))
            {
                return err(b.file, cx.span, "Reflect.ownKeys over classes needs complete own-property metadata");
            }
            b.object_static(cx.call, "keys", cx.ty, cx.repr)
        }
        "get" => {
            let (o, ot, name) = b.reflect_target(&cx, true)?;
            if let Ty::Dict(v) = ot.inner().clone() {
                let key = key_of(b, &cx, 1)?;
                let rv = b.dict_get(o, key, &v, cx.ty.clone(), cx.repr);
                return Ok((rv, cx.ty, cx.repr));
            }
            let Some(name) = name else {
                return err(b.file, cx.span, "`Reflect.get` needs its property name written out at the call".to_string());
            };
            let (place, f, index) = b.reflect_field(&ot, &o, &name, cx.span)?;
            let load = RValue::Load(place.clone());
            // A property this object was never given is `undefined`, which is
            // the presence word's answer and not the slot's.
            let Place::Field { base, owner, .. } = &place else {
                return err(b.file, cx.span, "`Reflect.get` needs a field".to_string());
            };
            let (owner, base) = (owner.clone(), *base);
            let Some(cond) = b.is_present(base, &owner, index) else {
                return Ok(b.convert(load, f.ty, f.repr, &cx.ty, cx.repr));
            };
            let out = b.temp(f.ty.clone(), f.repr);
            let there = b.fresh();
            let gone = b.fresh();
            let join = b.fresh();
            b.terminate(Term::If { cond, then: there, else_: gone });
            b.start(there);
            b.emit(StmtKind::Assign(Place::Local(out), load));
            b.terminate(Term::Goto(join));
            b.start(gone);
            b.emit(StmtKind::Assign(
                Place::Local(out),
                RValue::Use(Operand::Const(Const::Undef)),
            ));
            b.terminate(Term::Goto(join));
            b.start(join);
            let got = RValue::Use(Operand::Copy(Place::Local(out)));
            Ok(b.convert(got, f.ty, f.repr, &cx.ty, cx.repr))
        }
        "set" => {
            let (o, ot, name) = b.reflect_target(&cx, true)?;
            let Some(ve) = cx.call.arguments.get(2).and_then(|a| a.as_expression()) else {
                return err(b.file, cx.span, "`Reflect.set` needs a value".to_string());
            };
            if let Ty::Dict(v) = ot.inner().clone() {
                let key = key_of(b, &cx, 1)?;
                let (rv, t, r) = b.expr_as(ve, &v, Repr::F64)?;
                let val = b.materialise(rv, t, r);
                b.dict_set(o, key, val);
                return Ok((RValue::Use(Operand::Const(Const::Bool(true))), Ty::Bool, Repr::Int));
            }
            let Some(name) = name else {
                return err(b.file, cx.span, "`Reflect.set` needs its property name written out at the call".to_string());
            };
            let (place, f, _) = b.reflect_field(&ot, &o, &name, cx.span)?;
            let (rv, t, r) = b.expr_as(ve, &f.ty, f.repr)?;
            let val = b.materialise(rv, t, r);
            b.emit(StmtKind::Assign(place, RValue::Use(val)));
            // Node answers whether the write happened, and here it always did:
            // a layout has no non-writable property and nothing to refuse.
            Ok((RValue::Use(Operand::Const(Const::Bool(true))), Ty::Bool, Repr::Int))
        }
        "deleteProperty" => {
            let (o, ot, name) = b.reflect_target(&cx, true)?;
            if matches!(ot.inner(), Ty::Dict(_)) {
                let key = key_of(b, &cx, 1)?;
                let rv = b.rt_call(
                    "ts_map_delete",
                    vec![o, Operand::Const(Const::F64(0)), key],
                    Ty::Bool,
                    Repr::Int,
                );
                return Ok((rv, Ty::Bool, Repr::Int));
            }
            let Some(name) = name else {
                return err(b.file, cx.span, "`Reflect.deleteProperty` needs its property name written out at the call".to_string());
            };
            let (place, f, index) = b.reflect_field(&ot, &o, &name, cx.span)?;
            let Place::Field { base, owner, .. } = &place else {
                return err(b.file, cx.span, "`Reflect.deleteProperty` needs a field".to_string());
            };
            let (owner, base) = (owner.clone(), *base);
            // A layout does not lose a slot, so what can go is a property that
            // was allowed to be absent in the first place. Anything else would
            // answer `true` to a deletion that did not happen.
            let Some(at) = b.presence_of(&owner).filter(|_| f.may_be_absent())
            else {
                return err(
                    b.file,
                    cx.span,
                    format!(
                        "`{name}` is not an optional property, and a layout here does not \
                         lose a slot: declare it `{name}?` if it is meant to be removable"
                    ),
                );
            };
            let at = at + index / 32;
            let (undef, ut, ur) = b.convert(
                RValue::Use(Operand::Const(Const::Undef)),
                Ty::Undef,
                Repr::F64,
                &f.ty,
                f.repr,
            );
            let _ = (ut, ur);
            b.emit(StmtKind::Assign(place, undef));
            // Storing is what makes a property one, so the bit the store just
            // set has to come back off. `delete o.x` clears the same one.
            let bits = b.into_temp(
                RValue::Load(Place::Field { base, index: at, owner: owner.clone() }),
                Ty::Num,
                Repr::Int,
            );
            let gone = b.into_temp(
                RValue::Binary(BinOp::BitAnd, bits, Operand::Const(Const::Int(!(1i64 << (index % 32))))),
                Ty::Num,
                Repr::Int,
            );
            b.emit(StmtKind::Assign(
                Place::Field { base, index: at, owner },
                RValue::Use(gone),
            ));
            Ok((RValue::Use(Operand::Const(Const::Bool(true))), Ty::Bool, Repr::Int))
        }
        "apply" => {
            let Some(te) = cx.call.arguments.first().and_then(|a| a.as_expression()) else {
                return err(b.file, cx.span, "`Reflect.apply` needs a target function");
            };
            let Some(list) = cx.call.arguments.get(2).and_then(|a| a.as_expression()) else {
                return err(b.file, cx.span, "`Reflect.apply` needs an argument list");
            };
            let (tv, tt, tr) = b.expr(te)?;
            let Ty::Fn(sig) = tt.inner().clone() else {
                return err(b.file, cx.span, format!("`Reflect.apply` needs a function, got `{tt}`"));
            };
            let sig = Arc::unwrap_or_clone(sig);
            let recv = b.materialise(tv, tt, tr);
            let this_arg = cx.call.arguments.get(1).and_then(|a| a.as_expression());
            let receiver = match &sig.this_param {
                Some(this) => {
                    let (held, ty) = b.applied_receiver_expr(this_arg, this)?;
                    Some(if **this == Ty::Unknown { b.receiver_word(held, &ty) } else { held })
                }
                None => {
                    b.applied_this_expr(this_arg)?;
                    None
                }
            };
            b.apply_callee_with(recv, &sig, receiver, list, cx.span)
        }
        "construct" => {
            let Some(te) = cx.call.arguments.first().and_then(|a| a.as_expression()) else {
                return err(b.file, cx.span, "`Reflect.construct` needs a constructor");
            };
            let Some(list) = cx.call.arguments.get(1).and_then(|a| a.as_expression()) else {
                return err(b.file, cx.span, "`Reflect.construct` needs an argument list");
            };
            let (tv, tt, tr) = b.expr(te)?;
            let Ty::Fn(sig) = tt.inner().clone() else {
                return err(b.file, cx.span, format!("`Reflect.construct` needs a constructor, got `{tt}`"));
            };
            let sig = Arc::unwrap_or_clone(sig);
            let recv = b.materialise(tv, tt, tr);
            b.apply_callee_with(recv, &sig, None, list, cx.span)
        }
        "defineProperty" => {
            super::object::define_property(b, cx)?;
            Ok((RValue::Use(Operand::Const(Const::Bool(true))), Ty::Bool, Repr::Int))
        }
        "setPrototypeOf" => {
            super::object::set_prototype(b, cx)?;
            Ok((RValue::Use(Operand::Const(Const::Bool(true))), Ty::Bool, Repr::Int))
        }
        "getOwnPropertyDescriptor" => super::object::get_own_property_descriptor(b, cx),
        other => err(b.file, cx.span, format!("`Reflect.{other}` is not supported yet in the MIR builder")),
    }
}

/// The property name, as the string a record's table is keyed by.
fn key_of<'a>(b: &mut Builder<'a>, cx: &Cx<'a>, n: usize) -> R<Operand> {
    let Some(e) = cx.call.arguments.get(n).and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, format!("`Reflect.{}` needs a property name", cx.name()));
    };
    let (rv, t, r) = b.expr_as(e, &Ty::Str, Repr::F64)?;
    Ok(b.materialise(rv, t, r))
}
