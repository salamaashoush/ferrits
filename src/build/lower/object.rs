//! The `Object` statics.

use super::super::*;
use super::Cx;

impl<'a> Builder<'a> {
    /// `Object.keys`, `Object.values` and `Object.entries` over a structural
    /// object are settled at compile time: the layout is fixed, so the answer
    /// is the fields in layout order. Over a Map they are the runtime's
    /// snapshots.
    pub(in crate::build) fn object_static(
        &mut self,
        c: &'a CallExpression<'a>,
        prop: &str,
        ty: Ty,
        repr: Repr,
    ) -> R<(RValue, Ty, Repr)> {
        // The same list under the other name; see the note in `src/api/object.rs`.
        let prop = if prop == "getOwnPropertyNames" { "keys" } else { prop };
        let Some(arg) = c.arguments.first().and_then(|a| a.as_expression()) else {
            return err(self.file, c.span, format!("`Object.{prop}` takes one argument"));
        };
        let (rv, at, ar) = self.expr(arg)?;
        let o = self.materialise(rv, at.clone(), ar);
        // A record's keys, values and pairs are the table's, in insertion
        // order, which is the order a JavaScript object enumerates in too.
        if let Ty::Dict(v) = at.inner() {
            let v = (**v).clone();
            let rv = match prop {
                "keys" | "values" => {
                    let e = match ty.inner() {
                        Ty::Iter(e) | Ty::Array(e) => (**e).clone(),
                        _ => Ty::Void,
                    };
                    self.runtime_array(&e, prop, c.span)?;
                    let helper = if prop == "keys" { "ts_map_keys" } else { "ts_map_values" };
                    self.rt_call(helper, vec![o], ty.clone(), repr)
                }
                "entries" => self.map_entries(o, &Ty::Str, &v, c.span)?,
                other => {
                    return err(
                        self.file,
                        c.span,
                        format!("`Object.{other}` is not supported yet in the MIR builder"),
                    )
                }
            };
            return Ok((rv, ty, repr));
        }
        if let Ty::Map(k, v) = at.inner() {
            let rv = match prop {
                "keys" | "values" => {
                    let e = match ty.inner() {
                        Ty::Iter(e) | Ty::Array(e) => (**e).clone(),
                        _ => Ty::Void,
                    };
                    self.runtime_array(&e, prop, c.span)?;
                    let helper =
                        if prop == "keys" { "ts_map_keys" } else { "ts_map_values" };
                    self.rt_call(helper, vec![o], ty.clone(), repr)
                }
                "entries" => {
                    let (k, v) = ((**k).clone(), (**v).clone());
                    self.map_entries(o, &k, &v, c.span)?
                }
                other => {
                    return err(self.file, 
                        c.span,
                        format!("`Object.{other}` is not supported yet in the MIR builder"),
                    )
                }
            };
            return Ok((rv, ty, repr));
        }
        let Ty::Shape(idx) = at.inner().clone() else {
            return err(self.file, 
                c.span,
                format!("`Object.{prop}` over {at} is not supported yet in the MIR builder"),
            );
        };
        let Some(shape) = self.a.shapes.get(idx as usize).cloned() else {
            return err(self.file, c.span, "unknown object layout");
        };
        // `Object.keys` answers in JavaScript's enumeration order, not in the
        // order the fields are laid out. One layout can only carry one such
        // order, so a program that wrote this object's keys two ways has no
        // single right answer here.
        if shape.key_conflict {
            return err(
                self.file,
                c.span,
                format!(
                    "`Object.{prop}` needs one property order, and this layout was written with more than one"
                ),
            );
        }
        let order: Vec<usize> = shape
            .keys
            .iter()
            .filter_map(|k| shape.fields.iter().position(|f| &f.name == k))
            .collect();
        if prop == "keys" {
            // Where the layout records which properties were written, the
            // answer is not a constant: `Object.keys({ y: 2 } as { x?: number;
            // y: number })` is `["y"]`, and only the object knows. Everything
            // else keeps the constant array, which is most objects.
            let owner = FieldOwner::Shape(idx);
            if self.presence_of(&owner).is_some() {
                let Some(base) = o.local() else {
                    return err(self.file, c.span, "this object is not supported yet in the MIR builder");
                };
                let arr = self.into_temp(
                    RValue::Array { elem: Ty::Str, elem_repr: Repr::F64, items: vec![] },
                    ty.clone(),
                    Repr::F64,
                );
                for &i in &order {
                    let name = self.intern(&shape.fields[i].name);
                    let name = Operand::Const(Const::Str(name));
                    let Some(cond) = self.is_present(base, &owner, i as u32) else { continue };
                    let then_b = self.fresh();
                    let join = self.fresh();
                    self.terminate(Term::If { cond, then: then_b, else_: join });
                    self.start(then_b);
                    self.push_onto(&arr, name, &Ty::Str);
                    self.terminate(Term::Goto(join));
                    self.start(join);
                }
                return Ok((RValue::Use(arr), ty, Repr::F64));
            }
            let mut items = Vec::new();
            for &i in &order {
                let s = self.intern(&shape.fields[i].name);
                items.push(Operand::Const(Const::Str(s)));
            }
            return Ok((
                RValue::Array { elem: Ty::Str, elem_repr: Repr::F64, items },
                ty,
                Repr::F64,
            ));
        }
        let Some(base) = o.local() else {
            return err(self.file, c.span, "this object is not supported yet in the MIR builder");
        };
        let Ty::Array(elem) = ty.inner().clone() else {
            return err(self.file, c.span, format!("`Object.{prop}` should produce an array"));
        };
        let elem = (*elem).clone();
        match prop {
            "values" => {
                // A property the object never had contributes no value, the
                // same way it contributes no key.
                let owner = FieldOwner::Shape(idx);
                if self.presence_of(&owner).is_some() {
                    let arr = self.into_temp(
                        RValue::Array { elem: elem.clone(), elem_repr: Repr::F64, items: vec![] },
                        ty.clone(),
                        Repr::F64,
                    );
                    for &i in &order {
                        let f = shape.fields[i].clone();
                        let Some(cond) = self.is_present(base, &owner, i as u32) else { continue };
                        let then_b = self.fresh();
                        let join = self.fresh();
                        self.terminate(Term::If { cond, then: then_b, else_: join });
                        self.start(then_b);
                        let load = RValue::Load(Place::Field {
                            base,
                            index: i as u32,
                            owner: owner.clone(),
                        });
                        let (conv, _, _) =
                            self.convert(load, f.ty.clone(), f.repr, &elem, Repr::F64);
                        let v = self.materialise(conv, elem.clone(), Repr::F64);
                        self.push_onto(&arr, v, &elem);
                        self.terminate(Term::Goto(join));
                        self.start(join);
                    }
                    return Ok((RValue::Use(arr), ty, Repr::F64));
                }
                let mut items = Vec::new();
                for &i in &order {
                    let f = &shape.fields[i].clone();
                    let load = RValue::Load(Place::Field {
                        base,
                        index: i as u32,
                        owner: FieldOwner::Shape(idx),
                    });
                    let (conv, _, _) =
                        self.convert(load, f.ty.clone(), f.repr, &elem, Repr::F64);
                    items.push(self.materialise(conv, elem.clone(), Repr::F64));
                }
                Ok((RValue::Array { elem, elem_repr: Repr::F64, items }, ty, Repr::F64))
            }
            "entries" => {
                let Ty::Tuple(parts) = elem.inner().clone() else {
                    return err(self.file, c.span, "`Object.entries` should produce pairs");
                };
                let Some(&tshape) = self.a.tuple_shape.get(&parts) else {
                    return err(self.file, c.span, "this tuple type has no layout");
                };
                let vty = parts.get(1).cloned().unwrap_or(Ty::Num);
                // Absent is absent here too, and a pair is built only for a
                // property the object has.
                let owner = FieldOwner::Shape(idx);
                if self.presence_of(&owner).is_some() {
                    let arr = self.into_temp(
                        RValue::Array { elem: elem.clone(), elem_repr: Repr::F64, items: vec![] },
                        ty.clone(),
                        Repr::F64,
                    );
                    for &i in &order {
                        let f = shape.fields[i].clone();
                        let Some(cond) = self.is_present(base, &owner, i as u32) else { continue };
                        let then_b = self.fresh();
                        let join = self.fresh();
                        self.terminate(Term::If { cond, then: then_b, else_: join });
                        self.start(then_b);
                        let name = self.intern(&f.name);
                        let load = RValue::Load(Place::Field {
                            base,
                            index: i as u32,
                            owner: owner.clone(),
                        });
                        let (conv, _, _) =
                            self.convert(load, f.ty.clone(), f.repr, &vty, Repr::F64);
                        let v = self.materialise(conv, vty.clone(), Repr::F64);
                        let pair = self.into_temp(
                            RValue::Tuple {
                                shape: tshape,
                                items: vec![Operand::Const(Const::Str(name)), v],
                            },
                            elem.clone(),
                            Repr::F64,
                        );
                        self.push_onto(&arr, pair, &elem);
                        self.terminate(Term::Goto(join));
                        self.start(join);
                    }
                    return Ok((RValue::Use(arr), ty, Repr::F64));
                }
                let mut items = Vec::new();
                for &i in &order {
                    let f = &shape.fields[i].clone();
                    let name = self.intern(&f.name);
                    let load = RValue::Load(Place::Field {
                        base,
                        index: i as u32,
                        owner: FieldOwner::Shape(idx),
                    });
                    let (conv, _, _) = self.convert(load, f.ty.clone(), f.repr, &vty, Repr::F64);
                    let v = self.materialise(conv, vty.clone(), Repr::F64);
                    let pair = self.into_temp(
                        RValue::Tuple {
                            shape: tshape,
                            items: vec![Operand::Const(Const::Str(name)), v],
                        },
                        elem.clone(),
                        Repr::F64,
                    );
                    items.push(pair);
                }
                Ok((RValue::Array { elem, elem_repr: Repr::F64, items }, ty, Repr::F64))
            }
            other => err(self.file, 
                c.span,
                format!("`Object.{other}` is not supported yet in the MIR builder"),
            ),
        }
    }
}

pub fn statik<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    b.object_static(cx.call, cx.name(), cx.ty, cx.repr)
}
