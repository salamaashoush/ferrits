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
        if prop == "hasOwn" {
            return self.object_has_own(c, ty, repr);
        }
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
            let rv = self.shape_keys(&o, idx, &order, &shape, ty.clone(), c.span)?;
            return Ok((rv, ty, Repr::F64));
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
                let Some(&tshape) = self.a.tuple_shape.get(parts.as_slice()) else {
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
                            RValue::tuple(tshape, vec![Operand::Const(Const::Str(name)), v]),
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
                        RValue::tuple(tshape, vec![Operand::Const(Const::Str(name)), v]),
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

    /// `Object.hasOwn(o, k)`.
    ///
    /// Three answers, and which one depends on what the layout can say. A
    /// record is a table and answers at run time. A layout that records which
    /// of its properties were written answers from that word. Everything else
    /// is decided here: the field list is fixed, so a name written out is a
    /// constant and a name computed is a search of a constant list.
    fn object_has_own(
        &mut self,
        c: &'a CallExpression<'a>,
        ty: Ty,
        repr: Repr,
    ) -> R<(RValue, Ty, Repr)> {
        let (Some(oe), Some(ke)) = (
            c.arguments.first().and_then(|a| a.as_expression()),
            c.arguments.get(1).and_then(|a| a.as_expression()),
        ) else {
            return err(self.file, c.span, "`Object.hasOwn` takes an object and a property name");
        };
        let (rv, at, ar) = self.expr(oe)?;
        let o = self.materialise(rv, at.clone(), ar);
        if let Ty::Dict(_) = at.inner() {
            let (krv, kt, kr) = self.expr_as(ke, &Ty::Str, Repr::F64)?;
            let key = self.materialise(krv, kt, kr);
            let (kn, ks) = self.map_key(key, &Ty::Str);
            let slot = self.into_temp(
                self.rt_call_args("ts_map_slot", vec![o, kn, ks]),
                Ty::Undef,
                Repr::F64,
            );
            self.used_rt.insert("ts_map_slot");
            return Ok((
                RValue::Binary(BinOp::Ne, slot, Operand::Const(Const::Undef)),
                Ty::Bool,
                Repr::Int,
            ));
        }
        let Ty::Shape(idx) = at.inner().clone() else {
            return err(
                self.file,
                c.span,
                format!("`Object.hasOwn` over {at} is not supported yet in the MIR builder"),
            );
        };
        let Some(shape) = self.a.shapes.get(idx as usize).cloned() else {
            return err(self.file, c.span, "unknown object layout");
        };
        let owner = FieldOwner::Shape(idx);
        // A name written out picks the field here, and the only thing left to
        // ask is whether this object was given one.
        if let Expression::StringLiteral(lit) = ke {
            let Some(i) = shape.fields.iter().position(|f| f.name == lit.value.as_str()) else {
                return Ok((
                    RValue::Use(Operand::Const(Const::Bool(false))),
                    Ty::Bool,
                    Repr::Int,
                ));
            };
            let Some(base) = o.local() else {
                return err(self.file, c.span, "this object is not supported yet in the MIR builder");
            };
            return match self.is_present(base, &owner, i as u32) {
                Some(cond) => Ok((RValue::Use(cond), Ty::Bool, Repr::Int)),
                None => Ok((
                    RValue::Use(Operand::Const(Const::Bool(true))),
                    Ty::Bool,
                    Repr::Int,
                )),
            };
        }
        // A computed name is the same question asked of the list `Object.keys`
        // answers, which is where the enumeration order and the presence word
        // are already handled. The object was evaluated once, above, and the
        // list is built from that value rather than from the expression again.
        if shape.key_conflict {
            return err(
                self.file,
                c.span,
                "`Object.hasOwn` needs one property order, and this layout was written with more than one",
            );
        }
        let order: Vec<usize> = shape
            .keys
            .iter()
            .filter_map(|k| shape.fields.iter().position(|f| &f.name == k))
            .collect();
        let list_ty = Ty::Array(Box::new(Ty::Str));
        let list = self.shape_keys(&o, idx, &order, &shape, list_ty.clone(), c.span)?;
        let list = self.materialise(list, list_ty, Repr::F64);
        let (krv, kt, kr) = self.expr_as(ke, &Ty::Str, Repr::F64)?;
        let key = self.materialise(krv, kt, kr);
        let rv = self.rt_call("ts_str_array_has", vec![list, key], Ty::Bool, Repr::Int);
        let _ = (ty, repr);
        Ok((rv, Ty::Bool, Repr::Int))
    }

    /// The names a layout enumerates, in JavaScript's order.
    ///
    /// Where the layout records which properties were written, the answer is
    /// not a constant: `Object.keys({ y: 2 } as { x?: number; y: number })` is
    /// `["y"]`, and only the object knows. Everything else keeps the constant
    /// array, which is most objects.
    fn shape_keys(
        &mut self,
        o: &Operand,
        idx: u32,
        order: &[usize],
        shape: &crate::infer::Shape,
        ty: Ty,
        span: Span,
    ) -> R<RValue> {
        let owner = FieldOwner::Shape(idx);
        if self.presence_of(&owner).is_some() {
            let Some(base) = o.local() else {
                return err(self.file, span, "this object is not supported yet in the MIR builder");
            };
            let arr = self.into_temp(
                RValue::Array { elem: Ty::Str, elem_repr: Repr::F64, items: vec![] },
                ty,
                Repr::F64,
            );
            for &i in order {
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
            return Ok(RValue::Use(arr));
        }
        let mut items = Vec::new();
        for &i in order {
            let s = self.intern(&shape.fields[i].name);
            items.push(Operand::Const(Const::Str(s)));
        }
        Ok(RValue::Array { elem: Ty::Str, elem_repr: Repr::F64, items })
    }

    /// `Object.assign(target, ...sources)`, in whichever of its two forms the
    /// checker settled on.
    ///
    /// The mutating one stores into the object the caller is holding and hands
    /// it back, which is what node does and the only form in which the
    /// identity is observable. The merging one is `{ ...target, ...sources }`
    /// and is allowed only where the target was written at the call, so there
    /// is nobody else holding the object a new one would fail to be.
    fn object_assign(
        &mut self,
        c: &'a CallExpression<'a>,
        ty: Ty,
        span: Span,
    ) -> R<(RValue, Ty, Repr)> {
        let mut args: Vec<&'a Expression<'a>> = Vec::new();
        for a in &c.arguments {
            let Some(e) = a.as_expression() else {
                return err(self.file, span, "`Object.assign` takes objects, and a spread argument is not one");
            };
            args.push(e);
        }
        let Some(first) = args.first().copied() else {
            return err(self.file, span, "`Object.assign` needs a target");
        };
        // Onto a class's prototype: each named property of each source is
        // stored into the class's slot for it, held once per class.
        if let Some((class, names)) = self.a.proto_assigns.get(&(self.scope, c.node_id())).cloned() {
            for source in &args[1..] {
                let (rv, at, ar) = self.expr(source)?;
                let Some(shape) = at.named_shape() else {
                    return err(self.file, span, "a prototype's assigned properties need a declared source layout");
                };
                let value = self.materialise(rv, at.clone(), ar);
                let fields = self.a.shapes[shape as usize].fields.clone();
                for field in &fields {
                    if !names.contains(&field.name) {
                        continue;
                    }
                    let Some((slot_owner, slot)) = self.a.proto_slot(&class, &field.name) else { continue };
                    let g = Analysis::proto_global(&slot_owner, &field.name);
                    let (rv, fty, fr) = self.member_value(value.clone(), &at, &field.name, &field.ty)?;
                    let (rv, _, _) = self.convert(rv, fty, fr, &slot.ty, slot.repr);
                    let v = self.materialise(rv, slot.ty.clone(), slot.repr);
                    self.emit(StmtKind::Assign(Place::Global(g), RValue::Use(v)));
                }
            }
            return Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::Int));
        }
        if let Ty::Dict(value_ty) = self.node_ty(first.node_id()).inner().clone() {
            // Evaluate all arguments before copying any property. Snapshot
            // references that later arguments may reassign, preserving aliases.
            let mut values = Vec::new();
            for (index, expression) in args.iter().enumerate() {
                let (rv, at, ar) = self.expr(expression)?;
                let value = self.materialise(rv, at.clone(), ar);
                let impure = self.rest_impure(args[index + 1..].iter().map(|e| Some(*e)));
                let value = self.snapshot(value, &at, ar, impure);
                values.push((value, at));
            }
            let target = values[0].0.clone();
            self.require_property_receiver(target.clone());
            for (source, source_ty) in values.into_iter().skip(1) {
                if matches!(source_ty.inner(), Ty::Null | Ty::Undef | Ty::Void) { continue; }
                if !matches!(source_ty.inner(), Ty::Dict(value) if **value == *value_ty) {
                    return err(self.file, span, "record assignment requires matching value representations");
                }
                let join = if source_ty.is_opt() {
                    let absent = self.is_nullish(source.clone(), &source_ty);
                    let copy = self.fresh();
                    let join = self.fresh();
                    self.terminate(Term::If { cond: absent, then: join, else_: copy });
                    self.start(copy);
                    Some(join)
                } else { None };
                let copy = self.rt_call("ts_map_extend", vec![target.clone(), source], Ty::Void, Repr::Int);
                self.emit(StmtKind::Eval(copy));
                if let Some(join) = join {
                    self.terminate(Term::Goto(join));
                    self.start(join);
                }
            }
            return Ok((RValue::Use(target), ty, Repr::F64));
        }
        if matches!(self.node_ty(first.node_id()).inner(), Ty::Fn(_)) {
            let (rv, at, ar) = self.expr(first)?;
            let target = self.materialise(rv, at, ar);
            let mut sources = Vec::new();
            for source in &args[1..] {
                let (rv, at, ar) = self.expr(source)?;
                let Some(owner) = self.layout_owner(&at) else {
                    return err(self.file, span, "a function's assigned properties need a declared source layout");
                };
                let value = self.materialise(rv, at, ar);
                sources.push((value, owner));
            }
            for (source, owner) in sources {
                let fields = self.layout_fields(&owner).unwrap_or_default();
                let Some(base) = source.local() else { return err(self.file, span, "an assignment source needs a local"); };
                let order: Vec<usize> = match &owner {
                    FieldOwner::Shape(shape) if !self.a.shapes[*shape as usize].keys.is_empty() => self.a.shapes[*shape as usize].keys.iter().filter_map(|name| fields.iter().position(|field| &field.name == name)).collect(),
                    _ => (0..fields.len()).collect(),
                };
                for index in order {
                    let field = &fields[index];
                    let present = self.is_present(base, &owner, index as u32);
                    let join = if let Some(cond) = present {
                        let copy = self.fresh();
                        let join = self.fresh();
                        self.terminate(Term::If { cond, then: copy, else_: join });
                        self.start(copy);
                        Some(join)
                    } else { None };
                    let value = RValue::Load(Place::Field { base, index: index as u32, owner: owner.clone() });
                    self.function_property_set(target.clone(), &field.name, value, field.ty.clone(), field.repr);
                    if let Some(join) = join {
                        self.terminate(Term::Goto(join));
                        self.start(join);
                    }
                }
            }
            return Ok((RValue::Use(target), ty, Repr::F64));
        }
        let mut lowered: Vec<(Operand, Ty, FieldOwner)> = Vec::new();
        for e in &args {
            let (rv, at, ar) = self.expr(e)?;
            let Some(owner) = self.layout_owner(&at) else {
                return err(self.file, span, format!("`Object.assign` needs an object with a declared layout, got `{at}`"));
            };
            let o = self.materialise(rv, at.clone(), ar);
            if o.local().is_none() {
                return err(self.file, span, "an `Object.assign` argument has to be in a local");
            }
            lowered.push((o, at, owner));
        }
        let (target, tty, towner) = lowered[0].clone();
        if ty.inner() == tty.inner() {
            for (src, _, sowner) in &lowered[1..] {
                self.assign_into(&target, &towner, src, sowner, span)?;
            }
            return Ok((RValue::Use(target), ty, Repr::F64));
        }
        if !matches!(first.without_parentheses(), Expression::ObjectExpression(_)) {
            return err(
                self.file,
                span,
                "`Object.assign` here would answer a new object where node writes into \
                 yours: a source brings a property the target has not got, so the target \
                 has to be an object literal written at the call",
            );
        }
        let Ty::Shape(oi) = ty.inner().clone() else {
            return err(self.file, span, "`Object.assign` should answer a layout");
        };
        let Some(out) = self.a.shapes.get(oi as usize).cloned() else {
            return err(self.file, span, "unknown object layout");
        };
        let mut values: Vec<Option<Operand>> = vec![None; out.fields.len()];
        let mut written: u32 = 0;
        let mut spread: Vec<(Operand, Vec<(u32, u32)>)> = Vec::new();
        for (src, sty, sowner) in &lowered {
            let FieldOwner::Shape(si) = sowner else {
                return err(self.file, span, format!("`Object.assign` cannot merge a `{sty}` into a new object: only a structural layout is spread here"));
            };
            let si = *si;
            let Some(sshape) = self.a.shapes.get(si as usize).cloned() else {
                return err(self.file, span, "unknown object layout");
            };
            let Some(base) = src.local() else {
                return err(self.file, span, "an `Object.assign` source has to be in a local");
            };
            let mut carried: Vec<(u32, u32)> = Vec::new();
            for (j, f) in sshape.fields.iter().enumerate() {
                let Some(at) = out.fields.iter().position(|g| g.name == f.name) else { continue };
                carried.push((j as u32, at as u32));
                let want = out.fields[at].clone();
                let prev = values[at].clone();
                values[at] = Some(self.spread_field(base, si, j as u32, f, &want, prev, span)?);
            }
            match self.presence_of(&FieldOwner::Shape(si)) {
                Some(at) => {
                    let bits = self.into_temp(
                        RValue::Load(Place::Field { base, index: at, owner: FieldOwner::Shape(si) }),
                        Ty::Num,
                        Repr::Int,
                    );
                    spread.push((bits, carried));
                }
                None => {
                    for (_, at) in carried {
                        written |= 1u32 << at;
                    }
                }
            }
        }
        let fields: Vec<Operand> = values
            .into_iter()
            .enumerate()
            .map(|(i, v)| v.unwrap_or_else(|| zero_of(&out.fields[i].ty, out.fields[i].repr)))
            .collect();
        Ok((RValue::Object { shape: oi, fields, present: written, spread }, ty, Repr::F64))
    }

    /// One source written into the target, property by property.
    ///
    /// A property the source records as absent is not an own property there,
    /// so it is not copied and the target keeps what it had; the store itself
    /// is what marks the target's own presence bit, the same way `o.x = v`
    /// does.
    fn assign_into(
        &mut self,
        target: &Operand,
        towner: &FieldOwner,
        src: &Operand,
        sowner: &FieldOwner,
        span: Span,
    ) -> R<()> {
        let (Some(tfields), Some(sfields)) = (self.layout_fields(towner), self.layout_fields(sowner))
        else {
            return err(self.file, span, "unknown object layout");
        };
        let (Some(tbase), Some(sbase)) = (target.local(), src.local()) else {
            return err(self.file, span, "an `Object.assign` argument has to be in a local");
        };
        for (j, f) in sfields.iter().enumerate() {
            let Some(at) = tfields.iter().position(|g| g.name == f.name) else {
                return err(self.file, span, format!("`Object.assign`'s target has no property `{}`", f.name));
            };
            let want = tfields[at].clone();
            let store = |b: &mut Self| -> R<()> {
                let load =
                    RValue::Load(Place::Field { base: sbase, index: j as u32, owner: sowner.clone() });
                let (rv, t, r) = b.convert(load, f.ty.clone(), f.repr, &want.ty, want.repr);
                let v = b.materialise(rv, t, r);
                b.emit(StmtKind::Assign(
                    Place::Field { base: tbase, index: at as u32, owner: towner.clone() },
                    RValue::Use(v),
                ));
                Ok(())
            };
            let optional = f.ty.nullish().is_some_and(|n| n.undef);
            let cond = optional.then(|| self.is_present(sbase, sowner, j as u32)).flatten();
            match cond {
                None => store(self)?,
                Some(cond) => {
                    let there = self.fresh();
                    let join = self.fresh();
                    self.terminate(Term::If { cond, then: there, else_: join });
                    self.start(there);
                    store(self)?;
                    self.terminate(Term::Goto(join));
                    self.start(join);
                }
            }
        }
        Ok(())
    }

    /// Which layout a value has, for the two kinds `Object.assign` writes
    /// into: a structural one and a class's declared one.
    fn layout_owner(&self, t: &Ty) -> Option<FieldOwner> {
        match t.inner() {
            Ty::Shape(i) => Some(FieldOwner::Shape(*i)),
            Ty::Class(c) if self.a.classes.contains_key(c.as_str()) => {
                Some(FieldOwner::Class(c.to_string()))
            }
            _ => None,
        }
    }

    fn layout_fields(&self, owner: &FieldOwner) -> Option<Vec<crate::infer::Field>> {
        match owner {
            FieldOwner::Shape(i) => self.a.shapes.get(*i as usize).map(|sh| sh.fields.clone()),
            FieldOwner::Class(c) => self.a.classes.get(c.as_str()).map(|ci| ci.fields.clone()),
            _ => None,
        }
    }
}

pub fn statik<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    b.object_static(cx.call, cx.name(), cx.ty, cx.repr)
}

pub fn assign<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    b.object_assign(cx.call, cx.ty, cx.span)
}

/// `Object.fromEntries(entries)`, which builds the same table a record literal
/// does: the keys are the array's and nothing here knows them until it runs.
///
/// A walk rather than a helper. The pairs are tuples, which are a layout this
/// compiler owns and the runtime has never seen, so reading one is two field
/// loads here and would be an ABI there.
pub fn from_entries<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let Some(e) = cx.call.arguments.first().and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, "`Object.fromEntries` needs an array of pairs");
    };
    let Ty::Dict(vty) = cx.ty.inner().clone() else {
        return err(b.file, cx.span, "`Object.fromEntries` should answer a record");
    };
    let vty = *vty;
    let (rv, at, ar) = b.expr(e)?;
    // A `Map<string, V>` is the same runtime object a `Dict` is, so this is
    // the table's own shape copied with a reference taken on every key and
    // value rather than a walk that reinserts each.
    if matches!(at.inner(), Ty::Map(..)) {
        let m = b.materialise(rv, at, ar);
        let out = b.rt_call("ts_dict_from_map", vec![m], cx.ty.clone(), Repr::F64);
        return Ok((out, cx.ty.clone(), Repr::F64));
    }
    let Ty::Array(pair) = at.inner().clone() else {
        return err(b.file, cx.span, format!("`Object.fromEntries` needs an array of pairs, got `{at}`"));
    };
    let Ty::Tuple(parts) = pair.inner().clone() else {
        return err(b.file, cx.span, format!("`Object.fromEntries` needs an array of pairs, got `{at}`"));
    };
    let Some(&ti) = b.a.tuple_shape.get(parts.as_slice()) else {
        return err(b.file, cx.span, "this pair has no layout");
    };
    let pairs = b.materialise(rv, at, ar);
    let Some(base) = pairs.local() else {
        return err(b.file, cx.span, "an `Object.fromEntries` argument has to be in a local");
    };
    let rv = b.dict_new(&vty, cx.ty.clone());
    let d = b.into_temp(rv, cx.ty.clone(), Repr::F64);

    let idx = b.body.new_temp(Ty::Num, Repr::Int);
    b.emit(StmtKind::Assign(Place::Local(idx), RValue::Use(Operand::Const(Const::Int(0)))));
    let head = b.fresh();
    let body = b.fresh();
    let exit = b.fresh();
    b.terminate(Term::Goto(head));

    b.start(head);
    let len = b.into_temp(RValue::Len(pairs), Ty::Num, Repr::Int);
    let more = b.into_temp(
        RValue::Binary(BinOp::Lt, Operand::Copy(Place::Local(idx)), len),
        Ty::Bool,
        Repr::Int,
    );
    b.terminate(Term::If { cond: more, then: body, else_: exit });

    b.start(body);
    let item = b.into_temp(
        RValue::Load(Place::Index { base, index: Box::new(Operand::Copy(Place::Local(idx))) }),
        Ty::Tuple(parts.clone()),
        Repr::F64,
    );
    let Some(pbase) = item.local() else {
        return err(b.file, cx.span, "a pair has to be in a local");
    };
    let key = b.into_temp(
        RValue::Load(Place::Field { base: pbase, index: 0, owner: FieldOwner::Tuple(ti) }),
        Ty::Str,
        Repr::F64,
    );
    let load = RValue::Load(Place::Field { base: pbase, index: 1, owner: FieldOwner::Tuple(ti) });
    let (rv, t, r) = b.convert(load, parts[1].clone(), Repr::F64, &vty, Repr::F64);
    let value = b.materialise(rv, t, r);
    b.dict_set(d.clone(), key, value, &vty);
    let next = b.into_temp(
        RValue::Binary(BinOp::Add, Operand::Copy(Place::Local(idx)), Operand::Const(Const::Int(1))),
        Ty::Num,
        Repr::Int,
    );
    b.emit(StmtKind::Assign(Place::Local(idx), RValue::Use(next)));
    b.terminate(Term::Goto(head));

    b.start(exit);
    Ok((RValue::Use(d), cx.ty, Repr::F64))
}
